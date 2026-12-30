//! The sequencer and sample mixer. The sound output that drives them is cpal,
//! except on Android (Termux), where it is AAudio.

use std::sync::atomic::{AtomicU32, AtomicUsize, Ordering};
use std::sync::mpsc::{self, Sender};
use std::sync::{Arc, Mutex};

use crate::model::{CHANNELS, FULL, Note, Project, Sample};

// cpal needs an Android app context, which a terminal program does not have.
#[cfg_attr(target_os = "android", path = "output_aaudio.rs")]
#[cfg_attr(not(target_os = "android"), path = "output_cpal.rs")]
mod output;

/// Value of the shared playhead while the sequencer is stopped.
pub const STOPPED: usize = usize::MAX;
const PREVIEW: usize = CHANNELS;
const VOICES: usize = CHANNELS + 1;
/// Recent samples kept per channel for the oscilloscopes.
pub const SCOPE: usize = 4096;

/// Lock-free ring buffers: the audio thread writes and the UI reads.
pub struct Scope {
    samples: [[AtomicU32; SCOPE]; CHANNELS],
    next: AtomicUsize,
}

impl Default for Scope {
    fn default() -> Self {
        Self {
            samples: std::array::from_fn(|_| std::array::from_fn(|_| AtomicU32::new(0))),
            next: AtomicUsize::new(0),
        }
    }
}

impl Scope {
    fn push(&self, frame: [f32; CHANNELS]) {
        let at = self.next.load(Ordering::Relaxed);
        for (ring, value) in self.samples.iter().zip(frame) {
            ring[at].store(value.to_bits(), Ordering::Relaxed);
        }
        self.next.store((at + 1) % SCOPE, Ordering::Relaxed);
    }

    /// Each channel's samples, oldest first.
    pub fn snapshot(&self) -> [Vec<f32>; CHANNELS] {
        let next = self.next.load(Ordering::Relaxed);
        std::array::from_fn(|channel| {
            (0..SCOPE)
                .map(|i| {
                    let bits = self.samples[channel][(next + i) % SCOPE].load(Ordering::Relaxed);
                    f32::from_bits(bits)
                })
                .collect()
        })
    }
}

pub enum Msg {
    Project(Arc<Project>),
    Play,
    Stop,
    Preview {
        instrument: u8,
        note: u8,
        channel: usize,
    },
}

struct Voice {
    sample: Arc<Sample>,
    position: f64,
    increment: f64,
    start: f64,
    end: f64,
    looping: bool,
    gain: f32,
    age: u32,
    /// Frames until a release begins; used to limit looped previews.
    hold: Option<u32>,
    release: Option<u32>,
}

impl Voice {
    /// Returns the next output value, or `None` once the voice has finished.
    fn next(&mut self, ramp: u32) -> Option<f32> {
        if self.position >= self.end {
            if !self.looping {
                return None;
            }
            self.position = self.start + (self.position - self.start) % (self.end - self.start);
        }
        let index = self.position as usize;
        let fraction = (self.position - index as f64) as f32;
        let mut following = index + 1;
        if following as f64 >= self.end {
            following = if self.looping {
                self.start as usize
            } else {
                index
            };
        }
        let data = &self.sample.data;
        let a = data[index.min(data.len() - 1)];
        let b = data[following.min(data.len() - 1)];

        // Short ramps at both ends avoid clicks.
        let mut envelope = (self.age as f32 / ramp as f32).min(1.0);
        if !self.looping {
            let left = (self.end - self.position) / self.increment;
            envelope *= (left as f32 / ramp as f32).min(1.0);
        }
        if let Some(hold) = self.hold.as_mut() {
            if *hold == 0 {
                self.release.get_or_insert(ramp);
            } else {
                *hold -= 1;
            }
        }
        if let Some(left) = self.release.as_mut() {
            if *left == 0 {
                return None;
            }
            envelope *= *left as f32 / ramp as f32;
            *left -= 1;
        }
        self.age = self.age.saturating_add(1);
        self.position += self.increment;
        Some((a + (b - a) * fraction) * envelope * self.gain)
    }
}

pub struct Engine {
    project: Arc<Project>,
    rate: f64,
    playing: bool,
    next_step: usize,
    until_step: f64,
    voices: [Option<Voice>; VOICES],
    /// Voices that were replaced and are fading out.
    tails: [Option<Voice>; VOICES],
    playhead: Arc<AtomicUsize>,
    scope: Arc<Scope>,
    preview_channel: usize,
}

impl Engine {
    pub fn new(
        project: Arc<Project>,
        rate: u32,
        playhead: Arc<AtomicUsize>,
        scope: Arc<Scope>,
    ) -> Self {
        Self {
            project,
            rate: f64::from(rate),
            playing: false,
            next_step: 0,
            until_step: 0.0,
            voices: Default::default(),
            tails: Default::default(),
            playhead,
            scope,
            preview_channel: 0,
        }
    }

    fn ramp(&self) -> u32 {
        (self.rate * 0.002).max(1.0) as u32
    }

    pub fn handle(&mut self, msg: Msg) {
        match msg {
            Msg::Project(project) => {
                self.project = project;
                for channel in 0..CHANNELS {
                    if self.project.muted[channel] {
                        self.cut(channel);
                    }
                }
            }
            Msg::Play => {
                self.playing = true;
                self.next_step = 0;
                self.until_step = 0.0;
                self.cut(PREVIEW);
            }
            Msg::Stop => {
                self.playing = false;
                for voice in 0..VOICES {
                    self.cut(voice);
                }
                self.playhead.store(STOPPED, Ordering::Relaxed);
            }
            Msg::Preview {
                instrument,
                note,
                channel,
            } => {
                self.preview_channel = channel.min(CHANNELS - 1);
                self.trigger(PREVIEW, instrument, note);
                let hold = (self.rate * 0.5) as u32;
                if let Some(v) = self.voices[PREVIEW].as_mut() {
                    v.hold = Some(hold);
                }
            }
        }
    }

    fn cut(&mut self, slot: usize) {
        if let Some(mut voice) = self.voices[slot].take() {
            voice.release.get_or_insert(self.ramp());
            self.tails[slot] = Some(voice);
        }
    }

    fn trigger(&mut self, slot: usize, instrument: u8, note: u8) {
        self.cut(slot);
        let Some(ins) = self.project.instruments.get(usize::from(instrument)) else {
            return;
        };
        let Some(sample) = ins.sample.clone().filter(|s| !s.data.is_empty()) else {
            return;
        };
        let length = sample.data.len() as f64;
        let full = f64::from(FULL);
        let start = (length * f64::from(ins.start) / full).floor();
        let end = (length * f64::from(ins.end) / full)
            .ceil()
            .clamp(start + 1.0, length);
        let semitones = f64::from(note) - f64::from(ins.root);
        let increment = f64::from(sample.rate) / self.rate * (semitones / 12.0).exp2();
        self.voices[slot] = Some(Voice {
            position: start,
            increment,
            start,
            end,
            looping: ins.looping,
            gain: f32::from(ins.volume) / f32::from(FULL),
            age: 0,
            hold: None,
            release: None,
            sample,
        });
    }

    fn play_step(&mut self) {
        let row = self.next_step % self.project.length;
        self.playhead.store(row, Ordering::Relaxed);
        for channel in 0..CHANNELS {
            if self.project.muted[channel] {
                continue;
            }
            let step = self.project.steps[row][channel];
            match step.note {
                Some(Note::On(note)) => self.trigger(channel, step.instrument, note),
                Some(Note::Off) => self.cut(channel),
                None => {}
            }
        }
        self.next_step = (row + 1) % self.project.length;
    }

    /// Produces one mono output frame.
    pub fn next_frame(&mut self) -> f32 {
        if self.playing {
            if self.until_step <= 0.0 {
                self.play_step();
                // Sixteenth notes; the fraction carries over so tempo does not drift.
                self.until_step += self.rate * 60.0 / f64::from(self.project.bpm) / 4.0;
            }
            self.until_step -= 1.0;
        }
        let ramp = self.ramp();
        let mut channels = [0.0; CHANNELS];
        let mut mix = 0.0;
        for voices in [&mut self.voices, &mut self.tails] {
            for (index, slot) in voices.iter_mut().enumerate() {
                let Some(voice) = slot else {
                    continue;
                };
                match voice.next(ramp) {
                    Some(value) => {
                        let channel = if index == PREVIEW {
                            self.preview_channel
                        } else {
                            index
                        };
                        channels[channel] += value;
                        mix += value;
                    }
                    None => *slot = None,
                }
            }
        }
        self.scope.push(channels);
        (mix * 0.5).clamp(-1.0, 1.0)
    }
}

pub struct Audio {
    tx: Sender<Msg>,
    playhead: Arc<AtomicUsize>,
    scope: Arc<Scope>,
    error: Arc<Mutex<Option<String>>>,
    /// Dropping the stream stops the sound, so it lives as long as this does.
    _stream: Option<output::Stream>,
}

impl Audio {
    /// Opens the default output. On failure the program still runs, silently,
    /// and `take_error` explains why.
    pub fn start(project: Arc<Project>) -> Self {
        let (tx, rx) = mpsc::channel();
        let playhead = Arc::new(AtomicUsize::new(STOPPED));
        let error = Arc::new(Mutex::new(None));
        let scope = Arc::new(Scope::default());
        let stream = match output::open(project, rx, playhead.clone(), scope.clone(), error.clone())
        {
            Ok(stream) => Some(stream),
            Err(e) => {
                if let Ok(mut slot) = error.lock() {
                    *slot = Some(format!("NO AUDIO: {e}"));
                }
                None
            }
        };
        Self {
            tx,
            playhead,
            scope,
            error,
            _stream: stream,
        }
    }

    pub fn send(&self, msg: Msg) {
        // Fails only when there is no stream, which was already reported.
        let _ = self.tx.send(msg);
    }

    pub fn playhead(&self) -> Option<usize> {
        Some(self.playhead.load(Ordering::Relaxed)).filter(|&s| s != STOPPED)
    }

    pub fn waves(&self) -> [Vec<f32>; CHANNELS] {
        self.scope.snapshot()
    }

    pub fn take_error(&self) -> Option<String> {
        self.error.lock().ok()?.take()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::Step;

    fn engine(project: Project) -> (Engine, Arc<AtomicUsize>) {
        let playhead = Arc::new(AtomicUsize::new(STOPPED));
        let scope = Arc::default();
        (
            Engine::new(Arc::new(project), 48_000, playhead.clone(), scope),
            playhead,
        )
    }

    fn peak(engine: &mut Engine, frames: usize) -> f32 {
        (0..frames)
            .map(|_| engine.next_frame().abs())
            .fold(0.0, f32::max)
    }

    fn with_note(instrument: u8) -> Project {
        let mut p = Project::default();
        p.steps[0][0] = Step {
            note: Some(Note::On(48)),
            instrument,
        };
        p
    }

    #[test]
    fn silent_until_play_then_sounds_then_stops() {
        let (mut e, head) = engine(with_note(0));
        assert_eq!(peak(&mut e, 1000), 0.0);
        e.handle(Msg::Play);
        assert!(peak(&mut e, 1000) > 0.1);
        assert_eq!(head.load(Ordering::Relaxed), 0);
        e.handle(Msg::Stop);
        peak(&mut e, 200);
        assert_eq!(peak(&mut e, 1000), 0.0);
        assert_eq!(head.load(Ordering::Relaxed), STOPPED);
    }

    #[test]
    fn steps_are_sixteenths_and_the_pattern_loops() {
        let (mut e, head) = engine(Project::default());
        e.handle(Msg::Play);
        // 120 BPM at 48 kHz is 6000 frames per step.
        for step in 0..40 {
            e.next_frame();
            assert_eq!(head.load(Ordering::Relaxed), step % 16);
            for _ in 1..6000 {
                e.next_frame();
            }
        }
    }

    #[test]
    fn looped_note_sustains_until_off() {
        let mut p = with_note(3);
        p.steps[8][0] = Step {
            note: Some(Note::Off),
            instrument: 0,
        };
        let (mut e, _) = engine(p);
        e.handle(Msg::Play);
        peak(&mut e, 6000 * 7);
        assert!(peak(&mut e, 6000) > 0.1);
        peak(&mut e, 200);
        assert_eq!(peak(&mut e, 6000), 0.0);
    }

    #[test]
    fn muted_and_empty_instruments_are_silent() {
        let mut p = with_note(0);
        p.muted[0] = true;
        let (mut e, _) = engine(p);
        e.handle(Msg::Play);
        assert_eq!(peak(&mut e, 2000), 0.0);
        let (mut e, _) = engine(with_note(15));
        e.handle(Msg::Play);
        assert_eq!(peak(&mut e, 2000), 0.0);
    }

    #[test]
    fn scopes_show_each_channel_separately() {
        let mut p = with_note(3);
        p.steps[0][2] = p.steps[0][0];
        p.muted[2] = true;
        let (mut e, _) = engine(p);
        e.handle(Msg::Play);
        peak(&mut e, SCOPE + 100);
        let waves = e.scope.snapshot();
        let loud = |c: usize| waves[c].iter().any(|v| v.abs() > 0.1);
        assert_eq!(
            [loud(0), loud(1), loud(2), loud(3)],
            [true, false, false, false]
        );
    }

    #[test]
    fn looped_preview_ends_by_itself() {
        let (mut e, _) = engine(Project::default());
        e.handle(Msg::Preview {
            instrument: 4,
            note: 48,
            channel: 0,
        });
        assert!(peak(&mut e, 1000) > 0.1);
        peak(&mut e, 48_000);
        assert_eq!(peak(&mut e, 1000), 0.0);
    }

    #[test]
    fn extreme_regions_and_pitches_stay_in_bounds() {
        for looping in [false, true] {
            for (start, end, note) in [(0, 1, 107), (254, 255, 107), (254, 255, 0), (0, 255, 107)] {
                let mut p = Project::default();
                let ins = &mut p.instruments[3];
                (ins.start, ins.end, ins.looping, ins.root) = (start, end, looping, 0);
                let (mut e, _) = engine(p);
                e.handle(Msg::Preview {
                    instrument: 3,
                    note,
                    channel: 0,
                });
                for _ in 0..30_000 {
                    assert!(e.next_frame().is_finite());
                }
            }
        }
    }
}
