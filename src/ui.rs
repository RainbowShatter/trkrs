//! Drawing.

use ratatui::Frame;
use ratatui::layout::{Constraint, Layout, Rect};
use ratatui::style::{Color, Modifier, Style};
use ratatui::symbols::Marker;
use ratatui::text::{Line, Span};
use ratatui::widgets::canvas::{Canvas, Line as CanvasLine};
use ratatui::widgets::{Block, Paragraph};

use crate::app::*;
use crate::input::Input;
use crate::model::*;

const DIM: Style = Style::new().fg(Color::DarkGray);
const TITLE: Style = Style::new().fg(Color::Yellow).add_modifier(Modifier::BOLD);
const CURSOR: Style = Style::new().add_modifier(Modifier::REVERSED);
const PLAYING: Style = Style::new().fg(Color::Black).bg(Color::Green);

fn cursor_if(selected: bool, base: Style) -> Style {
    if selected { base.patch(CURSOR) } else { base }
}

/// First visible line of a list of `len` that keeps `cursor` on screen.
fn scroll(cursor: usize, len: usize, height: usize) -> usize {
    cursor
        .saturating_sub(height / 2)
        .min(len.saturating_sub(height))
}

pub fn draw(
    frame: &mut Frame,
    app: &App,
    input: &Input,
    playhead: Option<usize>,
    waves: &[Vec<f32>; CHANNELS],
) {
    let [top, body, status, help] = Layout::vertical([
        Constraint::Length(1),
        Constraint::Min(3),
        Constraint::Length(1),
        Constraint::Length(3),
    ])
    .areas(frame.area());

    let tab = |name, screen| {
        let style = if app.screen == screen {
            TITLE.patch(CURSOR)
        } else {
            DIM
        };
        Span::styled(name, style)
    };
    let title = Line::from(vec![
        Span::styled("trkrs  ", TITLE),
        tab(" SAMPLER ", Screen::Sampler),
        tab(" SEQUENCER ", Screen::Sequencer),
        Span::raw(if app.playing { "  > PLAY" } else { "  . STOP" }),
        Span::raw(if app.dirty() { " *" } else { "" }),
    ]);
    frame.render_widget(title, top);

    match app.screen {
        Screen::Sequencer => {
            // The scopes give up height first on small screens.
            let height = match body.height {
                16.. => 6,
                10..=15 => 4,
                _ => 0,
            };
            let [top, rest] =
                Layout::vertical([Constraint::Length(height), Constraint::Min(0)]).areas(body);
            scopes(frame, app, top, waves);
            sequencer(frame, app, rest, playhead);
        }
        Screen::Sampler => match &app.browser {
            Some(browser) => file_browser(frame, browser, body),
            None => sampler(frame, app, body),
        },
    }

    let mut held = String::new();
    for (on, name) in [
        (input.mods.a, "[X] "),
        (input.mods.b, "[Z] "),
        (input.mods.select, "[TAB] "),
    ] {
        if on {
            held.push_str(name);
        }
    }
    let line = Line::from(vec![
        Span::styled(held, TITLE),
        Span::raw(app.status.as_str()),
    ]);
    frame.render_widget(line, status);

    let keys = if app.browser.is_some() {
        [
            "UP/DOWN pick   X or RIGHT open/load",
            "LEFT parent folder",
            "Z or BACKSPACE cancel",
        ]
    } else {
        let second = match app.screen {
            Screen::Sequencer => "BKSP del/off  Z+X cut  Z+ENTER mute",
            Screen::Sampler => "BKSP reset/unload  Z+LEFT/RIGHT slot",
        };
        let mode = if input.hold {
            "TAB+arrows screen  TAB+ENTER save  Q quit"
        } else {
            "Tap X/Z/TAB to latch.  TAB+ENTER save  Q quit"
        };
        ["X insert  X+arrows change  ENTER play/stop", second, mode]
    };
    let help_lines: Vec<Line> = keys.into_iter().map(|k| Line::styled(k, DIM)).collect();
    frame.render_widget(Paragraph::new(help_lines), help);
}

/// Samples shown across one scope (about 21 ms).
const SPAN: usize = 1024;

/// The lowest and highest value in each of `columns` slices of the newest part
/// of `wave`, starting at a rising edge so that steady tones hold still.
fn trace(wave: &[f32], columns: usize) -> Vec<(f64, f64)> {
    let latest = wave.len().saturating_sub(SPAN);
    let start = (1..=latest)
        .rev()
        .take(SPAN)
        .find(|&i| wave[i - 1] <= 0.0 && wave[i] > 0.0)
        .unwrap_or(latest);
    let shown = &wave[start..(start + SPAN).min(wave.len())];
    if shown.is_empty() {
        return Vec::new();
    }
    (0..columns)
        .map(|column| {
            let from = column * shown.len() / columns;
            let to = ((column + 1) * shown.len() / columns).max(from + 1);
            // One sample of overlap keeps the line unbroken.
            let slice = &shown[from.saturating_sub(1)..to.min(shown.len())];
            slice.iter().fold((1.0f64, -1.0f64), |(low, high), &v| {
                let v = f64::from(v).clamp(-1.0, 1.0);
                (low.min(v), high.max(v))
            })
        })
        .collect()
}

fn scopes(frame: &mut Frame, app: &App, area: Rect, waves: &[Vec<f32>; CHANNELS]) {
    if area.height == 0 {
        return;
    }
    let boxes: [Rect; CHANNELS] = Layout::horizontal([Constraint::Fill(1); CHANNELS]).areas(area);
    for (channel, (area, wave)) in boxes.into_iter().zip(waves).enumerate() {
        let muted = app.project.muted[channel];
        let block = Block::bordered()
            .title(format!("CH{}", channel + 1))
            .border_style(DIM);
        // Braille cells are two dots wide.
        let dots = usize::from(block.inner(area).width) * 2;
        let points = trace(wave, dots);
        let color = if muted { Color::DarkGray } else { Color::Green };
        let canvas = Canvas::default()
            .block(block)
            .marker(Marker::Braille)
            .x_bounds([0.0, dots.saturating_sub(1).max(1) as f64])
            .y_bounds([-1.0, 1.0])
            .paint(move |context| {
                for (x, &(low, high)) in points.iter().enumerate() {
                    context.draw(&CanvasLine::new(x as f64, low, x as f64, high, color));
                }
            });
        frame.render_widget(canvas, area);
    }
}

fn sequencer(frame: &mut Frame, app: &App, area: Rect, playhead: Option<usize>) {
    let [main, side] = Layout::horizontal([Constraint::Length(40), Constraint::Min(0)]).areas(area);
    let [header, names, grid] = Layout::vertical([
        Constraint::Length(2),
        Constraint::Length(1),
        Constraint::Min(1),
    ])
    .areas(main);

    let current = &app.project.instruments[usize::from(app.instrument)];
    let fields = [
        ("TEMPO", app.project.bpm.to_string()),
        ("LEN", app.project.length.to_string()),
        ("INST", format!("{:02X} {}", app.instrument, current.name())),
    ];
    let mut spans = Vec::new();
    for (i, (label, value)) in fields.into_iter().enumerate() {
        spans.push(Span::styled(format!("{label} "), DIM));
        let selected = app.row.is_none() && app.field == i;
        spans.push(Span::styled(value, cursor_if(selected, Style::new())));
        spans.push(Span::raw("  "));
    }
    frame.render_widget(Line::from(spans), header);

    let mut spans = vec![Span::raw("   ")];
    for (channel, &muted) in app.project.muted.iter().enumerate() {
        let name = if muted {
            format!("  CH{} M ", channel + 1)
        } else {
            format!("  CH{}   ", channel + 1)
        };
        spans.push(Span::styled(name, if muted { DIM } else { TITLE }));
    }
    frame.render_widget(Line::from(spans), names);

    let height = usize::from(grid.height);
    // Follow the cursor; `scroll` keeps the window inside the pattern.
    let first = scroll(app.row.unwrap_or(0), app.project.length, height);
    let mut lines = Vec::new();
    for row in (first..app.project.length).take(height) {
        let number = if playhead == Some(row) {
            PLAYING
        } else if row % 4 == 0 {
            Style::new().fg(Color::Cyan)
        } else {
            DIM
        };
        let mark = if playhead == Some(row) { '>' } else { ' ' };
        let mut spans = vec![Span::styled(format!("{row:02X}{mark}"), number)];
        for channel in 0..CHANNELS {
            let step = app.project.steps[row][channel];
            let (note, instrument) = match step.note {
                Some(Note::On(n)) => (note_name(n), format!("{:02X}", step.instrument)),
                Some(Note::Off) => ("OFF".into(), "--".into()),
                None => ("---".into(), "--".into()),
            };
            let base = if step.note.is_none() || app.project.muted[channel] {
                DIM
            } else {
                Style::new()
            };
            let at = |column| app.row == Some(row) && app.column == channel * 2 + column;
            spans.push(Span::raw("  "));
            spans.push(Span::styled(note, cursor_if(at(0), base)));
            spans.push(Span::raw(" "));
            spans.push(Span::styled(instrument, cursor_if(at(1), base)));
        }
        lines.push(Line::from(spans));
    }
    frame.render_widget(Paragraph::new(lines), grid);

    let block = Block::bordered().title("INSTRUMENTS");
    let inner = block.inner(side);
    frame.render_widget(block, side);
    let height = usize::from(inner.height);
    let first = scroll(usize::from(app.instrument), INSTRUMENTS, height);
    let list: Vec<Line> = app
        .project
        .instruments
        .iter()
        .enumerate()
        .skip(first)
        .take(height)
        .map(|(i, ins)| {
            let selected = i == usize::from(app.instrument);
            Line::styled(
                format!("{i:02X} {}", ins.name()),
                cursor_if(selected, Style::new()),
            )
        })
        .collect();
    frame.render_widget(Paragraph::new(list), inner);
}

fn sampler(frame: &mut Frame, app: &App, area: Rect) {
    let ins = &app.project.instruments[usize::from(app.instrument)];
    let block = Block::bordered().title("SAMPLER");
    let inner = block.inner(area);
    frame.render_widget(block, area);
    let values = [
        format!("{:02X}", app.instrument),
        ins.name(),
        note_name(ins.root),
        format!("{:02X}", ins.volume),
        format!("{:02X}", ins.start),
        format!("{:02X}", ins.end),
        if ins.looping { "ON" } else { "OFF" }.into(),
    ];
    let height = usize::from(inner.height);
    let first = scroll(app.sampler_row, ROWS.len(), height);
    let mut lines: Vec<Line> = ROWS
        .iter()
        .zip(values)
        .enumerate()
        .skip(first)
        .map(|(i, (label, value))| {
            Line::from(vec![
                Span::styled(format!(" {label:<8}"), DIM),
                Span::styled(value, cursor_if(i == app.sampler_row, Style::new())),
            ])
        })
        .collect();
    let note = match &ins.source {
        Source::File(path) if ins.sample.is_none() => format!("Missing: {}", path.display()),
        Source::File(path) => path.display().to_string(),
        Source::Builtin(_) => "Built-in sound".into(),
        Source::Empty => "Empty: press X on FILE to load a WAV".into(),
    };
    lines.push(Line::raw(""));
    lines.push(Line::styled(format!(" {note}"), DIM));
    lines.push(Line::styled(" ENTER auditions", DIM));
    frame.render_widget(Paragraph::new(lines), inner);
}

fn file_browser(frame: &mut Frame, browser: &Browser, area: Rect) {
    let block = Block::bordered().title(format!("LOAD WAV: {}", browser.dir.display()));
    let inner = block.inner(area);
    frame.render_widget(block, area);
    let height = usize::from(inner.height);
    let first = scroll(browser.cursor, browser.entries.len(), height);
    let lines: Vec<Line> = browser
        .entries
        .iter()
        .enumerate()
        .skip(first)
        .take(height)
        .map(|(i, entry)| {
            let slash = if entry.is_dir { "/" } else { "" };
            let style = cursor_if(i == browser.cursor, Style::new());
            Line::styled(format!("{}{slash}", entry.name), style)
        })
        .collect();
    frame.render_widget(Paragraph::new(lines), inner);
}

#[cfg(test)]
mod tests {
    use super::*;
    use ratatui::Terminal;
    use ratatui::backend::TestBackend;

    #[test]
    fn trace_is_stable_and_bounded() {
        let wave = |shift: usize| -> Vec<f32> {
            (0..4096)
                .map(|i| if (i + shift) % 128 < 64 { 2.0 } else { -2.0 })
                .collect()
        };
        // The trigger makes the picture independent of where the buffer starts.
        assert_eq!(trace(&wave(0), 20), trace(&wave(37), 20));
        assert!(
            trace(&wave(0), 20)
                .iter()
                .all(|&(l, h)| l >= -1.0 && h <= 1.0)
        );
        assert_eq!(trace(&[0.0; 4096], 8), vec![(0.0, 0.0); 8]);
        assert!(trace(&[], 8).is_empty());
    }

    #[test]
    fn draws_every_view_at_any_size() {
        let mut app = App::new(Project::default(), "x.trk".into(), std::env::temp_dir());
        let input = Input::new(false);
        app.project.length = MAX_STEPS;
        app.row = Some(MAX_STEPS - 1);
        for (w, h) in [(1, 1), (20, 6), (60, 20), (80, 24), (200, 90)] {
            let mut terminal = Terminal::new(TestBackend::new(w, h)).unwrap();
            let waves =
                std::array::from_fn(|_| (0..4096).map(|i| (i as f32 * 0.05).sin()).collect());
            for view in 0..3 {
                app.screen = if view == 0 {
                    Screen::Sequencer
                } else {
                    Screen::Sampler
                };
                app.browser = (view == 2).then(|| Browser::open(&std::env::temp_dir()).unwrap());
                terminal
                    .draw(|f| draw(f, &app, &input, Some(3), &waves))
                    .unwrap();
            }
        }
    }
}
