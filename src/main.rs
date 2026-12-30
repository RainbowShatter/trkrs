//! trkrs: a very small four-channel sample tracker for the terminal.

mod app;
mod audio;
mod input;
mod model;
mod ui;

use std::io::{self, stdout};
use std::path::PathBuf;
use std::process::ExitCode;
use std::sync::Arc;
use std::time::Duration;

use ratatui::DefaultTerminal;
use ratatui::crossterm::event::{
    self, DisableFocusChange, EnableFocusChange, Event, KeyboardEnhancementFlags,
    PopKeyboardEnhancementFlags, PushKeyboardEnhancementFlags,
};
use ratatui::crossterm::{execute, terminal};

use app::App;
use audio::Audio;
use input::Input;
use model::Project;

const USAGE: &str = "usage: trkrs [--latch] [SONG.trk]

  --latch   tap X/Z/TAB to latch them instead of holding (for terminals
            that claim to report key releases but do not)";

fn main() -> ExitCode {
    let mut path = PathBuf::from("song.trk");
    let mut latch = false;
    for arg in std::env::args_os().skip(1) {
        match arg.to_str() {
            Some("-h" | "--help") => {
                println!("{USAGE}");
                return ExitCode::SUCCESS;
            }
            Some("--latch") => latch = true,
            Some(flag) if flag.starts_with('-') => {
                eprintln!("unknown option {flag}\n{USAGE}");
                return ExitCode::FAILURE;
            }
            _ => path = arg.into(),
        }
    }
    match run(path, latch) {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("trkrs: {e}");
            ExitCode::FAILURE
        }
    }
}

fn run(path: PathBuf, latch: bool) -> io::Result<()> {
    // A song that exists but cannot be read stops here, so it is never
    // overwritten by an empty one.
    let (project, warnings) = if path.try_exists()? {
        Project::load(&path)
            .map_err(|e| io::Error::new(e.kind(), format!("{}: {e}", path.display())))?
    } else {
        (Project::default(), Vec::new())
    };
    let audio = Audio::start(Arc::new(project.clone()));
    let mut app = App::new(project, path, std::env::current_dir()?);
    if let Some(first) = warnings.first() {
        app.status = format!("Missing sample: {first}");
    }

    let mut terminal = ratatui::try_init()?;
    // Windows always reports releases; elsewhere the terminal has to opt in.
    let enhanced = !latch && matches!(terminal::supports_keyboard_enhancement(), Ok(true));
    let hold = !latch && (cfg!(windows) || enhanced);
    let result = setup(enhanced)
        .and_then(|()| event_loop(&mut terminal, &mut app, &audio, &mut Input::new(hold)));
    cleanup(enhanced);
    ratatui::restore();
    result
}

fn setup(enhanced: bool) -> io::Result<()> {
    execute!(stdout(), EnableFocusChange)?;
    if enhanced {
        // Undo the keyboard mode if the program panics.
        let previous = std::panic::take_hook();
        std::panic::set_hook(Box::new(move |info| {
            cleanup(true);
            previous(info);
        }));
        execute!(
            stdout(),
            PushKeyboardEnhancementFlags(
                KeyboardEnhancementFlags::DISAMBIGUATE_ESCAPE_CODES
                    | KeyboardEnhancementFlags::REPORT_EVENT_TYPES
                    | KeyboardEnhancementFlags::REPORT_ALL_KEYS_AS_ESCAPE_CODES
            )
        )?;
    }
    Ok(())
}

fn cleanup(enhanced: bool) {
    // Best effort: there is nothing useful to do if the terminal is gone.
    if enhanced {
        let _ = execute!(stdout(), PopKeyboardEnhancementFlags);
    }
    let _ = execute!(stdout(), DisableFocusChange);
}

fn event_loop(
    terminal: &mut DefaultTerminal,
    app: &mut App,
    audio: &Audio,
    input: &mut Input,
) -> io::Result<()> {
    while !app.quit {
        if let Some(error) = audio.take_error() {
            app.status = error;
        }
        let waves = audio.waves();
        terminal.draw(|frame| ui::draw(frame, app, input, audio.playhead(), &waves))?;
        // The timeout keeps the playhead moving.
        if !event::poll(Duration::from_millis(16))? {
            continue;
        }
        match event::read()? {
            Event::Key(key) => {
                let browsing = app.browser.is_some();
                if let Some(action) = input.handle(key, browsing) {
                    let row = (app.screen, app.sampler_row);
                    app.act(action);
                    // Opening the browser or toggling LOOP ends a latched X.
                    let one_shot = app.screen == app::Screen::Sampler
                        && matches!(row.1, app::FILE | app::LOOP)
                        && action == input::Action::A;
                    if app.browser.is_some() != browsing {
                        input.release_all();
                    } else if one_shot {
                        input.release_latches();
                    }
                }
                for msg in app.take_messages() {
                    audio.send(msg);
                }
            }
            // A release can be missed while another window has focus.
            Event::FocusLost => input.release_all(),
            _ => {}
        }
    }
    Ok(())
}
