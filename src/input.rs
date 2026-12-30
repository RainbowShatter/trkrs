//! Turns keys into actions, LSDJ style: X is A, Z is B, Tab is SELECT and
//! Enter is START.
//!
//! Chords need key-release events, which only some terminals send. Where they
//! are available the modifiers are held; elsewhere they latch (tap to engage,
//! tap again to let go).

use ratatui::crossterm::event::{KeyCode, KeyEvent, KeyEventKind, KeyModifiers};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Dir {
    Up,
    Down,
    Left,
    Right,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Action {
    /// Arrows alone.
    Move(Dir),
    /// X + arrows: change the value under the cursor.
    Edit(Dir),
    /// Z + arrows: jump.
    Jump(Dir),
    /// Tab + arrows: change screen.
    Screen(Dir),
    A,
    B,
    /// Z + X.
    Cut,
    Delete,
    Start,
    /// Tab + Enter.
    Save,
    /// Z + Enter.
    Mute,
    Quit,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Mods {
    pub a: bool,
    pub b: bool,
    pub select: bool,
}

pub struct Input {
    pub hold: bool,
    pub mods: Mods,
}

impl Input {
    pub fn new(hold: bool) -> Self {
        Self {
            hold,
            mods: Mods::default(),
        }
    }

    pub fn release_all(&mut self) {
        self.mods = Mods::default();
    }

    /// Called after an action: a latch must not survive a one-shot command.
    pub fn release_latches(&mut self) {
        if !self.hold {
            self.release_all();
        }
    }

    /// `plain` is set in the file browser, where keys do not form chords.
    pub fn handle(&mut self, key: KeyEvent, plain: bool) -> Option<Action> {
        let code = match key.code {
            KeyCode::Char(c) => KeyCode::Char(c.to_ascii_lowercase()),
            KeyCode::BackTab => KeyCode::Tab,
            other => other,
        };
        if key.kind == KeyEventKind::Release {
            if self.hold {
                match code {
                    KeyCode::Char('x') => self.mods.a = false,
                    KeyCode::Char('z') => self.mods.b = false,
                    KeyCode::Tab => self.mods.select = false,
                    _ => {}
                }
            }
            return None;
        }
        let repeat = key.kind == KeyEventKind::Repeat;
        let dir = match code {
            KeyCode::Up => Some(Dir::Up),
            KeyCode::Down => Some(Dir::Down),
            KeyCode::Left => Some(Dir::Left),
            KeyCode::Right => Some(Dir::Right),
            _ => None,
        };
        if let Some(dir) = dir {
            let mods = if plain { Mods::default() } else { self.mods };
            return Some(if mods.select {
                self.release_latches();
                Action::Screen(dir)
            } else if mods.a {
                Action::Edit(dir)
            } else if mods.b {
                Action::Jump(dir)
            } else {
                Action::Move(dir)
            });
        }
        // Only the arrows auto-repeat.
        if repeat {
            return None;
        }
        if key.modifiers.contains(KeyModifiers::CONTROL) {
            return (code == KeyCode::Char('c')).then_some(Action::Quit);
        }
        match code {
            KeyCode::Char('x') if plain => Some(Action::A),
            KeyCode::Char('z') if plain => Some(Action::B),
            KeyCode::Char('x') => {
                if self.mods.b {
                    self.release_latches();
                    Some(Action::Cut)
                } else if !self.hold && self.mods.a {
                    self.mods.a = false;
                    None
                } else {
                    self.mods = Mods {
                        a: true,
                        b: false,
                        select: false,
                    };
                    Some(Action::A)
                }
            }
            KeyCode::Char('z') => {
                if self.hold {
                    self.mods.b = true;
                    self.mods.a.then_some(Action::Cut)
                } else {
                    let engage = !self.mods.b;
                    self.mods = Mods {
                        b: engage,
                        ..Mods::default()
                    };
                    None
                }
            }
            KeyCode::Tab => {
                if self.hold {
                    self.mods.select = true;
                } else {
                    let engage = !self.mods.select;
                    self.mods = Mods {
                        select: engage,
                        ..Mods::default()
                    };
                }
                None
            }
            KeyCode::Enter => {
                let action = if self.mods.select {
                    Action::Save
                } else if self.mods.b {
                    Action::Mute
                } else {
                    Action::Start
                };
                self.release_latches();
                Some(action)
            }
            KeyCode::Backspace => {
                self.release_latches();
                Some(Action::Delete)
            }
            KeyCode::Char('q') => Some(Action::Quit),
            KeyCode::Esc => {
                self.release_all();
                plain.then_some(Action::B)
            }
            _ => None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn press(i: &mut Input, code: KeyCode) -> Option<Action> {
        i.handle(KeyEvent::new(code, KeyModifiers::NONE), false)
    }

    fn release(i: &mut Input, code: KeyCode) {
        i.handle(
            KeyEvent::new_with_kind(code, KeyModifiers::NONE, KeyEventKind::Release),
            false,
        );
    }

    const X: KeyCode = KeyCode::Char('x');
    const Z: KeyCode = KeyCode::Char('z');

    #[test]
    fn held_chords() {
        let mut i = Input::new(true);
        assert_eq!(press(&mut i, X), Some(Action::A));
        assert_eq!(press(&mut i, KeyCode::Up), Some(Action::Edit(Dir::Up)));
        release(&mut i, X);
        assert_eq!(press(&mut i, KeyCode::Up), Some(Action::Move(Dir::Up)));
        press(&mut i, Z);
        assert_eq!(press(&mut i, KeyCode::Down), Some(Action::Jump(Dir::Down)));
        assert_eq!(press(&mut i, X), Some(Action::Cut));
        assert_eq!(press(&mut i, KeyCode::Enter), Some(Action::Mute));
        release(&mut i, Z);
        press(&mut i, KeyCode::Tab);
        assert_eq!(
            press(&mut i, KeyCode::Right),
            Some(Action::Screen(Dir::Right))
        );
        assert_eq!(press(&mut i, KeyCode::Enter), Some(Action::Save));
        release(&mut i, KeyCode::Tab);
        assert_eq!(press(&mut i, KeyCode::Enter), Some(Action::Start));
    }

    #[test]
    fn latched_chords() {
        let mut i = Input::new(false);
        assert_eq!(press(&mut i, X), Some(Action::A));
        assert_eq!(press(&mut i, KeyCode::Up), Some(Action::Edit(Dir::Up)));
        assert_eq!(press(&mut i, X), None);
        assert_eq!(press(&mut i, KeyCode::Up), Some(Action::Move(Dir::Up)));
        press(&mut i, Z);
        assert_eq!(press(&mut i, X), Some(Action::Cut));
        assert_eq!(i.mods, Mods::default());
        press(&mut i, KeyCode::Tab);
        assert_eq!(
            press(&mut i, KeyCode::Right),
            Some(Action::Screen(Dir::Right))
        );
        assert_eq!(
            press(&mut i, KeyCode::Right),
            Some(Action::Move(Dir::Right))
        );
        press(&mut i, KeyCode::Tab);
        assert_eq!(press(&mut i, KeyCode::Enter), Some(Action::Save));
        press(&mut i, Z);
        assert_eq!(press(&mut i, KeyCode::Enter), Some(Action::Mute));
    }
}
