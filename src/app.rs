//! Application state and what each action does on each screen.

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use crate::audio::Msg;
use crate::input::{Action, Dir};
use crate::model::*;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Screen {
    Sampler,
    Sequencer,
}

/// The fields above the pattern.
pub const HEADER_FIELDS: usize = 3;
pub const TEMPO: usize = 0;
pub const LENGTH: usize = 1;
pub const INSTRUMENT: usize = 2;

pub const ROWS: [&str; 7] = ["SLOT", "FILE", "ROOT", "VOLUME", "START", "END", "LOOP"];
pub const SLOT: usize = 0;
pub const FILE: usize = 1;
pub const ROOT: usize = 2;
pub const VOLUME: usize = 3;
pub const START: usize = 4;
pub const END: usize = 5;
pub const LOOP: usize = 6;

pub struct Entry {
    pub name: String,
    pub path: PathBuf,
    pub is_dir: bool,
}

pub struct Browser {
    pub dir: PathBuf,
    pub entries: Vec<Entry>,
    pub cursor: usize,
}

impl Browser {
    pub fn open(dir: &Path) -> std::io::Result<Self> {
        let mut entries = Vec::new();
        for item in fs::read_dir(dir)?.flatten() {
            let path = item.path();
            let name = item.file_name().to_string_lossy().into_owned();
            let is_dir = path.is_dir();
            let is_wav = path
                .extension()
                .is_some_and(|e| e.eq_ignore_ascii_case("wav"));
            if !name.starts_with('.') && (is_dir || is_wav) {
                entries.push(Entry { name, path, is_dir });
            }
        }
        entries.sort_by_key(|e| (!e.is_dir, e.name.to_lowercase()));
        if let Some(parent) = dir.parent() {
            entries.insert(
                0,
                Entry {
                    name: "..".into(),
                    path: parent.into(),
                    is_dir: true,
                },
            );
        }
        Ok(Self {
            dir: dir.into(),
            entries,
            cursor: 0,
        })
    }
}

pub struct App {
    pub project: Project,
    pub screen: Screen,
    /// `None` while the cursor is in the header.
    pub row: Option<usize>,
    pub field: usize,
    /// Two per channel: note, then instrument.
    pub column: usize,
    pub sampler_row: usize,
    pub instrument: u8,
    pub last_note: u8,
    pub browser: Option<Browser>,
    pub browse_dir: PathBuf,
    pub playing: bool,
    pub status: String,
    pub path: PathBuf,
    pub quit: bool,
    dirty: bool,
    quit_armed: bool,
    outbox: Vec<Msg>,
}

fn nudge(value: u8, delta: i32, min: u8, max: u8) -> u8 {
    (i32::from(value) + delta).clamp(i32::from(min), i32::from(max)) as u8
}

/// Left and right step by one; up and down by `big`.
fn delta(dir: Dir, big: i32) -> i32 {
    match dir {
        Dir::Left => -1,
        Dir::Right => 1,
        Dir::Up => big,
        Dir::Down => -big,
    }
}

impl App {
    pub fn new(project: Project, path: PathBuf, browse_dir: PathBuf) -> Self {
        Self {
            project,
            screen: Screen::Sequencer,
            row: Some(0),
            field: TEMPO,
            column: 0,
            sampler_row: SLOT,
            instrument: 0,
            last_note: DEFAULT_ROOT,
            browser: None,
            browse_dir,
            playing: false,
            status: String::new(),
            path,
            quit: false,
            dirty: false,
            quit_armed: false,
            outbox: Vec::new(),
        }
    }

    pub fn dirty(&self) -> bool {
        self.dirty
    }

    /// Messages for the audio engine, in order.
    pub fn take_messages(&mut self) -> Vec<Msg> {
        std::mem::take(&mut self.outbox)
    }

    fn changed(&mut self) {
        self.dirty = true;
        self.sync();
    }

    fn sync(&mut self) {
        self.outbox
            .push(Msg::Project(Arc::new(self.project.clone())));
    }

    fn preview(&mut self, instrument: u8, note: u8) {
        if !self.playing {
            // Shown on the scope of the channel under the cursor.
            let channel = self.column / 2;
            self.outbox.push(Msg::Preview {
                instrument,
                note,
                channel,
            });
        }
    }

    pub fn act(&mut self, action: Action) {
        if action != Action::Quit {
            self.quit_armed = false;
        }
        self.status.clear();
        if self.browser.is_some() && action != Action::Quit {
            self.browse(action);
            return;
        }
        match action {
            Action::Quit => {
                if self.dirty && !self.quit_armed {
                    self.quit_armed = true;
                    self.status = "Unsaved! Q again to quit, TAB+ENTER to save".into();
                } else {
                    self.quit = true;
                }
            }
            Action::Save => match self.project.save(&self.path) {
                Ok(()) => {
                    self.dirty = false;
                    self.status = format!("Saved {}", self.path.display());
                }
                Err(e) => self.status = format!("Save failed: {e}"),
            },
            Action::Screen(Dir::Left) => self.screen = Screen::Sampler,
            Action::Screen(Dir::Right) => self.screen = Screen::Sequencer,
            Action::Screen(_) => {}
            Action::Start if self.playing => {
                self.playing = false;
                self.outbox.push(Msg::Stop);
            }
            _ => match self.screen {
                Screen::Sequencer => self.sequencer(action),
                Screen::Sampler => self.sampler(action),
            },
        }
    }

    fn select_instrument(&mut self, change: i32) {
        self.instrument = nudge(self.instrument, change, 0, INSTRUMENTS as u8 - 1);
    }

    fn sequencer(&mut self, action: Action) {
        match action {
            Action::Start => {
                self.playing = true;
                self.outbox.push(Msg::Play);
            }
            Action::Mute => {
                let channel = self.column / 2;
                self.project.muted[channel] = !self.project.muted[channel];
                self.sync();
            }
            _ => match self.row {
                None => self.header(action),
                Some(row) => self.grid(row, action),
            },
        }
    }

    fn header(&mut self, action: Action) {
        match action {
            Action::Move(Dir::Left) => self.field = self.field.saturating_sub(1),
            Action::Move(Dir::Right) => self.field = (self.field + 1).min(HEADER_FIELDS - 1),
            Action::Move(Dir::Down) | Action::Jump(Dir::Down) => self.row = Some(0),
            Action::Edit(dir) => match self.field {
                TEMPO => {
                    let bpm = i32::from(self.project.bpm) + delta(dir, 10);
                    self.project.bpm = bpm.clamp(MIN_BPM.into(), MAX_BPM.into()) as u16;
                    self.changed();
                }
                LENGTH => {
                    let length = self.project.length as i32 + delta(dir, 16);
                    self.project.length = length.clamp(1, MAX_STEPS as i32) as usize;
                    self.changed();
                }
                INSTRUMENT => {
                    self.select_instrument(delta(dir, 4));
                    self.preview(self.instrument, self.last_note);
                }
                _ => {}
            },
            _ => {}
        }
    }

    fn grid(&mut self, row: usize, action: Action) {
        let channel = self.column / 2;
        let on_instrument = self.column % 2 == 1;
        let length = self.project.length;
        let step = self.project.steps[row][channel];
        match action {
            Action::Move(Dir::Up) => self.row = row.checked_sub(1),
            Action::Move(Dir::Down) => self.row = Some((row + 1) % length),
            Action::Move(Dir::Left) => self.column = self.column.saturating_sub(1),
            Action::Move(Dir::Right) => self.column = (self.column + 1).min(CHANNELS * 2 - 1),
            Action::Jump(Dir::Up) => self.row = Some(row.saturating_sub(4)),
            Action::Jump(Dir::Down) => self.row = Some((row + 4).min(length - 1)),
            Action::Jump(Dir::Left) if channel > 0 => self.column -= 2,
            Action::Jump(Dir::Right) if channel + 1 < CHANNELS => self.column += 2,
            Action::A => match step.note {
                None => self.put(row, channel, self.last_note, self.instrument),
                Some(Note::On(note)) => {
                    (self.last_note, self.instrument) = (note, step.instrument);
                    self.preview(step.instrument, note);
                }
                Some(Note::Off) => {}
            },
            Action::Edit(dir) => match step.note {
                Some(Note::On(note)) if on_instrument => {
                    let new = nudge(step.instrument, delta(dir, 4), 0, INSTRUMENTS as u8 - 1);
                    self.put(row, channel, note, new);
                }
                Some(Note::On(note)) => {
                    let new = nudge(note, delta(dir, 12), 0, MAX_NOTE);
                    self.put(row, channel, new, step.instrument);
                }
                _ => self.put(row, channel, self.last_note, self.instrument),
            },
            Action::Cut => {
                self.project.steps[row][channel] = Step::default();
                self.changed();
            }
            // Clears a filled step; on an empty one, writes a note-off.
            Action::Delete => {
                self.project.steps[row][channel] = match step.note {
                    Some(_) => Step::default(),
                    None => Step {
                        note: Some(Note::Off),
                        instrument: 0,
                    },
                };
                self.changed();
            }
            _ => {}
        }
    }

    fn put(&mut self, row: usize, channel: usize, note: u8, instrument: u8) {
        self.project.steps[row][channel] = Step {
            note: Some(Note::On(note)),
            instrument,
        };
        (self.last_note, self.instrument) = (note, instrument);
        self.changed();
        self.preview(instrument, note);
    }

    fn sampler(&mut self, action: Action) {
        let slot = usize::from(self.instrument);
        match action {
            Action::Move(Dir::Up) => self.sampler_row = self.sampler_row.saturating_sub(1),
            Action::Move(Dir::Down) => {
                self.sampler_row = (self.sampler_row + 1).min(ROWS.len() - 1)
            }
            Action::Jump(Dir::Left) => self.select_instrument(-1),
            Action::Jump(Dir::Right) => self.select_instrument(1),
            Action::Start => self.preview(self.instrument, self.project.instruments[slot].root),
            Action::A if self.sampler_row == FILE => match Browser::open(&self.browse_dir) {
                Ok(browser) => self.browser = Some(browser),
                Err(e) => self.status = format!("Cannot open folder: {e}"),
            },
            Action::A if self.sampler_row == LOOP => {
                let ins = &mut self.project.instruments[slot];
                ins.looping = !ins.looping;
                self.changed();
            }
            Action::Edit(dir) => {
                if self.sampler_row == SLOT {
                    self.select_instrument(delta(dir, 4));
                    return;
                }
                let ins = &mut self.project.instruments[slot];
                match self.sampler_row {
                    ROOT => ins.root = nudge(ins.root, delta(dir, 12), 0, MAX_NOTE),
                    VOLUME => ins.volume = nudge(ins.volume, delta(dir, 16), 0, FULL),
                    START => ins.start = nudge(ins.start, delta(dir, 16), 0, ins.end - 1),
                    END => ins.end = nudge(ins.end, delta(dir, 16), ins.start + 1, FULL),
                    LOOP => ins.looping = matches!(dir, Dir::Up | Dir::Right),
                    _ => return,
                }
                self.changed();
            }
            Action::Delete | Action::Cut => {
                let ins = &mut self.project.instruments[slot];
                match self.sampler_row {
                    FILE => *ins = Instrument::default(),
                    ROOT => ins.root = DEFAULT_ROOT,
                    VOLUME => ins.volume = DEFAULT_VOLUME,
                    START => ins.start = 0,
                    END => ins.end = FULL,
                    LOOP => ins.looping = false,
                    _ => return,
                }
                self.changed();
            }
            _ => {}
        }
    }

    fn browse(&mut self, action: Action) {
        let Some(browser) = self.browser.as_mut() else {
            return;
        };
        let last = browser.entries.len().saturating_sub(1);
        match action {
            Action::Move(Dir::Up) => browser.cursor = browser.cursor.saturating_sub(1),
            Action::Move(Dir::Down) => browser.cursor = (browser.cursor + 1).min(last),
            Action::B | Action::Delete => self.browser = None,
            Action::Move(Dir::Left) => {
                if let Some(parent) = browser.dir.parent().map(Path::to_path_buf) {
                    self.enter(&parent);
                }
            }
            Action::A | Action::Move(Dir::Right) => {
                let Some(entry) = browser.entries.get(browser.cursor) else {
                    return;
                };
                let path = entry.path.clone();
                if entry.is_dir {
                    self.enter(&path);
                } else {
                    self.load_sample(path);
                }
            }
            _ => {}
        }
    }

    fn enter(&mut self, dir: &Path) {
        match Browser::open(dir) {
            Ok(browser) => {
                self.browse_dir = dir.into();
                self.browser = Some(browser);
            }
            Err(e) => self.status = format!("Cannot open folder: {e}"),
        }
    }

    fn load_sample(&mut self, path: PathBuf) {
        match load_wav(&path) {
            Ok(sample) => {
                let ins = &mut self.project.instruments[usize::from(self.instrument)];
                *ins = Instrument {
                    source: Source::File(path),
                    sample: Some(Arc::new(sample)),
                    ..Instrument::default()
                };
                let root = ins.root;
                self.browser = None;
                self.changed();
                self.preview(self.instrument, root);
            }
            Err(e) => self.status = format!("Cannot load: {e}"),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn app() -> App {
        App::new(
            Project::default(),
            "unused.trk".into(),
            std::env::temp_dir(),
        )
    }

    #[test]
    fn insert_edit_delete() {
        let mut a = app();
        a.act(Action::A);
        a.act(Action::Edit(Dir::Right));
        a.act(Action::Edit(Dir::Up));
        assert_eq!(a.project.steps[0][0].note, Some(Note::On(61)));
        a.act(Action::Move(Dir::Right));
        a.act(Action::Edit(Dir::Right));
        assert_eq!(a.project.steps[0][0].instrument, 1);
        a.act(Action::Delete);
        assert_eq!(a.project.steps[0][0].note, None);
        a.act(Action::Delete);
        assert_eq!(a.project.steps[0][0].note, Some(Note::Off));
        a.act(Action::Cut);
        assert_eq!(a.project.steps[0][0], Step::default());
    }

    #[test]
    fn cursor_stays_in_range() {
        let mut a = app();
        for _ in 0..20 {
            a.act(Action::Move(Dir::Right));
        }
        assert_eq!(a.column, 7);
        a.act(Action::Move(Dir::Up));
        assert_eq!(a.row, None);
        // Shortening the pattern from the header keeps the cursor valid.
        a.field = LENGTH;
        for _ in 0..9 {
            a.act(Action::Edit(Dir::Down));
        }
        assert_eq!(a.project.length, 1);
        a.act(Action::Move(Dir::Down));
        a.act(Action::Move(Dir::Down));
        a.act(Action::Jump(Dir::Down));
        assert_eq!(a.row, Some(0));
    }

    #[test]
    fn start_end_never_cross() {
        let mut a = app();
        a.act(Action::Screen(Dir::Left));
        a.sampler_row = START;
        for _ in 0..30 {
            a.act(Action::Edit(Dir::Up));
        }
        assert_eq!(a.project.instruments[0].start, 0xFE);
        a.sampler_row = END;
        for _ in 0..30 {
            a.act(Action::Edit(Dir::Down));
        }
        assert_eq!(a.project.instruments[0].end, 0xFF);
    }

    #[test]
    fn quitting_with_changes_needs_two_presses() {
        let mut a = app();
        a.act(Action::A);
        a.act(Action::Quit);
        assert!(!a.quit);
        a.act(Action::Quit);
        assert!(a.quit);
    }

    #[test]
    fn browser_loads_a_wav_and_rejects_junk() {
        let dir = std::env::temp_dir().join(format!("trkrs-browser-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        fs::write(dir.join("a_bad.wav"), b"junk").unwrap();
        let spec = hound::WavSpec {
            channels: 1,
            sample_rate: 8000,
            bits_per_sample: 16,
            sample_format: hound::SampleFormat::Int,
        };
        let mut w = hound::WavWriter::create(dir.join("b_good.wav"), spec).unwrap();
        w.write_sample(1000i16).unwrap();
        w.finalize().unwrap();

        let mut a = App::new(Project::default(), "unused.trk".into(), dir.clone());
        a.act(Action::Screen(Dir::Left));
        a.sampler_row = FILE;
        a.act(Action::A);
        a.act(Action::Move(Dir::Down));
        a.act(Action::A);
        assert!(a.status.starts_with("Cannot load"));
        assert!(a.browser.is_some());
        a.act(Action::Move(Dir::Down));
        a.act(Action::A);
        assert!(a.browser.is_none());
        assert_eq!(a.project.instruments[0].name(), "b_good");
        fs::remove_dir_all(dir).unwrap();
    }
}
