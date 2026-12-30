//! Song data: instruments, the pattern, and the text save format.

use std::f32::consts::TAU;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::Arc;

pub const CHANNELS: usize = 4;
pub const MAX_STEPS: usize = 64;
pub const INSTRUMENTS: usize = 16;
/// Notes run from C-0 (0) to B-8 (107).
pub const MAX_NOTE: u8 = 107;
pub const MIN_BPM: u16 = 40;
pub const MAX_BPM: u16 = 300;
/// Largest WAV accepted, in frames (about 3.8 minutes at 44.1 kHz).
const MAX_FRAMES: usize = 10_000_000;

pub fn note_name(note: u8) -> String {
    const NAMES: [&str; 12] = [
        "C-", "C#", "D-", "D#", "E-", "F-", "F#", "G-", "G#", "A-", "A#", "B-",
    ];
    format!("{}{}", NAMES[usize::from(note % 12)], note / 12)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Note {
    On(u8),
    Off,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Step {
    pub note: Option<Note>,
    pub instrument: u8,
}

/// Mono audio data.
#[derive(Debug, PartialEq)]
pub struct Sample {
    pub data: Vec<f32>,
    pub rate: u32,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Builtin {
    Kick,
    Snare,
    Hat,
    Bass,
    Lead,
}

impl Builtin {
    const ALL: [Builtin; 5] = [Self::Kick, Self::Snare, Self::Hat, Self::Bass, Self::Lead];

    pub fn name(self) -> &'static str {
        match self {
            Self::Kick => "kick",
            Self::Snare => "snare",
            Self::Hat => "hat",
            Self::Bass => "bass",
            Self::Lead => "lead",
        }
    }

    fn looping(self) -> bool {
        matches!(self, Self::Bass | Self::Lead)
    }

    /// Synthesises the sample so that the program makes sound with no files.
    fn render(self) -> Sample {
        const RATE: u32 = 44_100;
        let mut seed: u32 = 0x1234_5678;
        let mut noise = move || {
            seed ^= seed << 13;
            seed ^= seed >> 17;
            seed ^= seed << 5;
            (seed as f32 / u32::MAX as f32) * 2.0 - 1.0
        };
        let time = |i: usize| i as f32 / RATE as f32;
        let frames = |seconds: f32| (seconds * RATE as f32) as usize;
        let (data, rate) = match self {
            Self::Kick => {
                let mut phase = 0.0f32;
                let data = (0..frames(0.3))
                    .map(|i| {
                        phase += (45.0 + 110.0 * (-time(i) * 30.0).exp()) / RATE as f32;
                        (phase * TAU).sin() * (-time(i) * 11.0).exp()
                    })
                    .collect();
                (data, RATE)
            }
            Self::Snare => {
                let data = (0..frames(0.2))
                    .map(|i| {
                        let tone = (time(i) * 185.0 * TAU).sin() * 0.4;
                        (noise() * 0.6 + tone) * (-time(i) * 22.0).exp()
                    })
                    .collect();
                (data, RATE)
            }
            Self::Hat => {
                let mut last = 0.0;
                let data = (0..frames(0.08))
                    .map(|i| {
                        let n = noise();
                        let high = (n - last) * 0.5;
                        last = n;
                        high * (-time(i) * 55.0).exp()
                    })
                    .collect();
                (data, RATE)
            }
            // One 128-frame cycle; this rate puts it exactly on C-4 (261.6 Hz).
            Self::Bass => (
                (0..128).map(|i| if i < 64 { 0.5 } else { -0.5 }).collect(),
                33_488,
            ),
            Self::Lead => (
                (0..128).map(|i| (i as f32 / 64.0 - 1.0) * 0.5).collect(),
                33_488,
            ),
        };
        Sample { data, rate }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum Source {
    Empty,
    Builtin(Builtin),
    File(PathBuf),
}

#[derive(Clone, Debug, PartialEq)]
pub struct Instrument {
    pub source: Source,
    /// `None` when the slot is empty or its file could not be read.
    pub sample: Option<Arc<Sample>>,
    /// The note at which the sample plays at its original speed.
    pub root: u8,
    /// 00 to FF.
    pub volume: u8,
    /// Playback region: 00 is the beginning of the sample, FF its end.
    pub start: u8,
    pub end: u8,
    pub looping: bool,
}

pub const DEFAULT_ROOT: u8 = 48;
pub const DEFAULT_VOLUME: u8 = 0xCC;
pub const FULL: u8 = 0xFF;

impl Default for Instrument {
    fn default() -> Self {
        Self {
            source: Source::Empty,
            sample: None,
            root: DEFAULT_ROOT,
            volume: DEFAULT_VOLUME,
            start: 0,
            end: FULL,
            looping: false,
        }
    }
}

impl Instrument {
    pub fn builtin(kind: Builtin) -> Self {
        Self {
            source: Source::Builtin(kind),
            sample: Some(Arc::new(kind.render())),
            looping: kind.looping(),
            ..Self::default()
        }
    }

    pub fn name(&self) -> String {
        match &self.source {
            Source::Empty => "---".into(),
            Source::Builtin(b) => format!("*{}", b.name()),
            Source::File(path) => {
                let name = path
                    .file_stem()
                    .map_or_else(|| "?".into(), |s| s.to_string_lossy().into_owned());
                if self.sample.is_some() {
                    name
                } else {
                    format!("!{name}")
                }
            }
        }
    }
}

pub fn load_wav(path: &Path) -> Result<Sample, String> {
    let mut reader = hound::WavReader::open(path).map_err(|e| e.to_string())?;
    let spec = reader.spec();
    let channels = usize::from(spec.channels);
    if channels == 0 || spec.sample_rate == 0 {
        return Err("invalid WAV header".into());
    }
    if reader.duration() as usize > MAX_FRAMES {
        return Err("sample is too long".into());
    }
    let raw: Vec<f32> = match spec.sample_format {
        hound::SampleFormat::Float => reader
            .samples::<f32>()
            .map(|s| {
                s.map(|v| {
                    if v.is_finite() {
                        v.clamp(-1.0, 1.0)
                    } else {
                        0.0
                    }
                })
            })
            .collect::<Result<_, _>>(),
        hound::SampleFormat::Int => {
            let scale = (1u64 << (spec.bits_per_sample.clamp(1, 32) - 1)) as f32;
            reader
                .samples::<i32>()
                .map(|s| s.map(|v| v as f32 / scale))
                .collect::<Result<_, _>>()
        }
    }
    .map_err(|e| e.to_string())?;
    let data: Vec<f32> = raw
        .chunks_exact(channels)
        .map(|frame| frame.iter().sum::<f32>() / channels as f32)
        .collect();
    if data.is_empty() {
        return Err("sample is empty".into());
    }
    Ok(Sample {
        data,
        rate: spec.sample_rate,
    })
}

#[derive(Clone, Debug, PartialEq)]
pub struct Project {
    pub bpm: u16,
    pub length: usize,
    pub steps: [[Step; CHANNELS]; MAX_STEPS],
    pub instruments: Vec<Instrument>,
    /// Not saved.
    pub muted: [bool; CHANNELS],
}

impl Default for Project {
    fn default() -> Self {
        let mut instruments = vec![Instrument::default(); INSTRUMENTS];
        for (slot, kind) in instruments.iter_mut().zip(Builtin::ALL) {
            *slot = Instrument::builtin(kind);
        }
        Self {
            bpm: 120,
            length: 16,
            steps: [[Step::default(); CHANNELS]; MAX_STEPS],
            instruments,
            muted: [false; CHANNELS],
        }
    }
}

fn bad(line: usize, what: &str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, format!("line {line}: {what}"))
}

fn number(text: Option<&str>, max: usize, line: usize) -> io::Result<usize> {
    text.and_then(|t| t.parse::<usize>().ok())
        .filter(|&v| v <= max)
        .ok_or_else(|| bad(line, "bad or out-of-range number"))
}

impl Project {
    pub fn to_text(&self) -> io::Result<String> {
        let mut out = format!("trkrs 2\nbpm {}\nlength {}\n", self.bpm, self.length);
        for (i, ins) in self.instruments.iter().enumerate() {
            let source = match &ins.source {
                Source::Empty => "empty".to_string(),
                Source::Builtin(b) => format!("builtin:{}", b.name()),
                Source::File(path) => {
                    let path = path
                        .to_str()
                        .filter(|p| !p.contains(['\n', '\r']))
                        .ok_or_else(|| {
                            io::Error::new(
                                io::ErrorKind::InvalidData,
                                "unsupported sample file name",
                            )
                        })?;
                    format!("file:{path}")
                }
            };
            // The source goes last because paths may contain spaces.
            out += &format!(
                "inst {i} {} {} {} {} {} {source}\n",
                ins.root,
                ins.volume,
                ins.start,
                ins.end,
                u8::from(ins.looping)
            );
        }
        // Every step is kept, including those past the current length.
        for (row, steps) in self.steps.iter().enumerate() {
            for (channel, step) in steps.iter().enumerate() {
                let note = match step.note {
                    None => continue,
                    Some(Note::Off) => "off".to_string(),
                    Some(Note::On(n)) => n.to_string(),
                };
                out += &format!("step {row} {channel} {note} {}\n", step.instrument);
            }
        }
        Ok(out)
    }

    /// Parses a saved song. Sample files that cannot be read are reported in
    /// the returned list and keep their path, so saving does not lose them.
    pub fn from_text(text: &str) -> io::Result<(Self, Vec<String>)> {
        let mut project = Self::default();
        let mut warnings = Vec::new();
        let mut lines = text.lines().enumerate().map(|(i, l)| (i + 1, l));
        // Version 1 stored volume, start and end as percentages.
        let percent = match lines.next().map(|(_, l)| l) {
            Some("trkrs 1") => true,
            Some("trkrs 2") => false,
            _ => return Err(bad(1, "not a trkrs song")),
        };
        let max = if percent { 100 } else { usize::from(FULL) };
        let scale = |v: usize| {
            if percent {
                ((v * usize::from(FULL) + 50) / 100) as u8
            } else {
                v as u8
            }
        };
        for (n, line) in lines {
            let (key, rest) = line.split_once(' ').unwrap_or((line, ""));
            match key {
                "" => {}
                "bpm" => {
                    let bpm = number(Some(rest), usize::from(MAX_BPM), n)? as u16;
                    project.bpm = bpm.max(MIN_BPM);
                }
                "length" => project.length = number(Some(rest), MAX_STEPS, n)?.max(1),
                "inst" => {
                    let mut f = rest.splitn(7, ' ');
                    let slot = number(f.next(), INSTRUMENTS - 1, n)?;
                    let root = number(f.next(), usize::from(MAX_NOTE), n)? as u8;
                    let volume = scale(number(f.next(), max, n)?);
                    let start = scale(number(f.next(), max, n)?);
                    let end = scale(number(f.next(), max, n)?);
                    let looping = number(f.next(), 1, n)? == 1;
                    if start >= end {
                        return Err(bad(n, "start must be before end"));
                    }
                    let source = f.next().ok_or_else(|| bad(n, "missing sample source"))?;
                    let mut ins = if source == "empty" {
                        Instrument::default()
                    } else if let Some(name) = source.strip_prefix("builtin:") {
                        let kind = Builtin::ALL
                            .into_iter()
                            .find(|b| b.name() == name)
                            .ok_or_else(|| bad(n, "unknown built-in sample"))?;
                        Instrument::builtin(kind)
                    } else if let Some(path) = source.strip_prefix("file:") {
                        let path = PathBuf::from(path);
                        let sample = match load_wav(&path) {
                            Ok(s) => Some(Arc::new(s)),
                            Err(e) => {
                                warnings.push(format!("{}: {e}", path.display()));
                                None
                            }
                        };
                        Instrument {
                            source: Source::File(path),
                            sample,
                            ..Instrument::default()
                        }
                    } else {
                        return Err(bad(n, "unknown sample source"));
                    };
                    (ins.root, ins.volume, ins.start, ins.end, ins.looping) =
                        (root, volume, start, end, looping);
                    project.instruments[slot] = ins;
                }
                "step" => {
                    let mut f = rest.split(' ');
                    let row = number(f.next(), MAX_STEPS - 1, n)?;
                    let channel = number(f.next(), CHANNELS - 1, n)?;
                    let note = match f.next() {
                        Some("off") => Note::Off,
                        other => Note::On(number(other, usize::from(MAX_NOTE), n)? as u8),
                    };
                    let instrument = number(f.next(), INSTRUMENTS - 1, n)? as u8;
                    project.steps[row][channel] = Step {
                        note: Some(note),
                        instrument,
                    };
                }
                _ => return Err(bad(n, "unknown entry")),
            }
        }
        Ok((project, warnings))
    }

    /// Writes to a temporary file first so a failed save keeps the old song.
    pub fn save(&self, path: &Path) -> io::Result<()> {
        let text = self.to_text()?;
        let mut tmp = path.as_os_str().to_owned();
        tmp.push(".tmp");
        fs::write(&tmp, text)?;
        fs::rename(&tmp, path)
    }

    pub fn load(path: &Path) -> io::Result<(Self, Vec<String>)> {
        Self::from_text(&fs::read_to_string(path)?)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn note_names() {
        assert_eq!(note_name(0), "C-0");
        assert_eq!(note_name(49), "C#4");
        assert_eq!(note_name(MAX_NOTE), "B-8");
    }

    #[test]
    fn save_and_load_round_trip() {
        let mut p = Project {
            bpm: 97,
            length: 32,
            ..Project::default()
        };
        p.steps[0][0] = Step {
            note: Some(Note::On(48)),
            instrument: 2,
        };
        p.steps[63][3] = Step {
            note: Some(Note::Off),
            instrument: 0,
        };
        p.instruments[1].volume = 33;
        p.instruments[9].source = Source::File("/no such dir/my kick.wav".into());
        let (back, warnings) = Project::from_text(&p.to_text().unwrap()).unwrap();
        assert_eq!(back, p);
        assert_eq!(warnings.len(), 1);
    }

    #[test]
    fn converts_percentages_from_old_songs() {
        let (p, _) = Project::from_text("trkrs 1\ninst 0 48 80 25 100 0 builtin:kick").unwrap();
        let ins = &p.instruments[0];
        assert_eq!((ins.volume, ins.start, ins.end), (0xCC, 0x40, 0xFF));
        assert!(p.to_text().unwrap().starts_with("trkrs 2\n"));
    }

    #[test]
    fn rejects_damaged_files() {
        for text in [
            "",
            "hello",
            "trkrs 1\nstep 64 0 1 0",
            "trkrs 1\nstep 0 4 1 0",
            "trkrs 1\nstep 0 0 200 0",
            "trkrs 1\ninst 16 48 80 0 100 0 empty",
            "trkrs 1\ninst 0 48 80 50 50 0 empty",
            "trkrs 1\ninst 0 48 101 0 100 0 empty",
            "trkrs 2\ninst 0 48 256 0 255 0 empty",
            "trkrs 1\nnonsense",
        ] {
            assert!(Project::from_text(text).is_err(), "{text:?}");
        }
    }

    #[test]
    fn loads_stereo_and_float_wavs() {
        for (bits, format) in [
            (16, hound::SampleFormat::Int),
            (24, hound::SampleFormat::Int),
            (32, hound::SampleFormat::Float),
        ] {
            let path =
                std::env::temp_dir().join(format!("trkrs-{}-{bits}.wav", std::process::id()));
            let spec = hound::WavSpec {
                channels: 2,
                sample_rate: 22_050,
                bits_per_sample: bits,
                sample_format: format,
            };
            let mut w = hound::WavWriter::create(&path, spec).unwrap();
            for _ in 0..10 {
                for v in [0.5f32, 0.25] {
                    if format == hound::SampleFormat::Float {
                        w.write_sample(v).unwrap();
                    } else {
                        w.write_sample((v * (1i32 << (bits - 1)) as f32) as i32)
                            .unwrap();
                    }
                }
            }
            w.finalize().unwrap();
            let s = load_wav(&path).unwrap();
            fs::remove_file(path).unwrap();
            assert_eq!((s.data.len(), s.rate), (10, 22_050));
            assert!((s.data[0] - 0.375).abs() < 0.001, "{bits}");
        }
    }
}
