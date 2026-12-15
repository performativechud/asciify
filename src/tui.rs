//! TUI: pick a file, tune the settings, preview it live.

use anyhow::Result;
use crossterm::event::{self, Event, KeyCode, KeyEvent, KeyModifiers, MouseEvent};
use crossterm::event::{DisableMouseCapture, EnableMouseCapture};
use crossterm::execute;
use image::DynamicImage;
use ratatui::layout::{Alignment, Constraint, Layout, Rect};
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, BorderType, Borders, Paragraph};
use ratatui::Frame;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use crate::ramp::{Ramp, DEFAULT_RAMP};
use crate::render;

// Palette: sage green accent, cool grays, a teal for success.
const ACCENT: Color = Color::Rgb(0x9c, 0xaf, 0x88);
const TEAL: Color = Color::Rgb(0x4e, 0xc9, 0xb0);
const FG: Color = Color::Rgb(0xd4, 0xd4, 0xd4);
const MUTED: Color = Color::Rgb(0x6e, 0x6e, 0x6e);
const FAINT: Color = Color::Rgb(0x3a, 0x3a, 0x3a);
const PANEL: Color = Color::Rgb(0x28, 0x28, 0x2c);
const ERR: Color = Color::Rgb(0xe5, 0x6b, 0x6b);

/// A transient message shown at the bottom.
struct Toast {
    text: String,
    kind: ToastKind,
    born: Instant,
}

enum ToastKind {
    Info,
    Error,
}

/// Which option chip is focused on the file screen.
#[derive(PartialEq, Clone, Copy)]
enum Focus {
    Color,
    Ramp,
    Width,
}

pub struct App {
    input: String,
    suggestions: Vec<PathBuf>,
    sel: usize,
    file: Option<PathBuf>,
    image: Option<DynamicImage>,
    error: Option<String>,
    colors: bool,
    width: usize,
    invert: bool,
    preview: Vec<Line<'static>>,
    preview_key: (usize, usize, bool, bool),
    preview_off: usize,
    video: bool,
    play_requested: bool,
    focus: Focus,
    toast: Option<Toast>,
    pulse: bool,
    started: Instant,
    fps: Option<f32>,
    quit: bool,
}

impl App {
    pub fn new(initial: Option<String>) -> Self {
        let input = initial.clone().unwrap_or_default();
        let mut app = Self {
            input,
            suggestions: Vec::new(),
            sel: 0,
            file: None,
            image: None,
            error: None,
            colors: true,
            width: 0,
            invert: false,
            preview: Vec::new(),
            preview_key: (0, 0, false, false),
            preview_off: 0,
            video: false,
            play_requested: false,
            focus: Focus::Color,
            toast: None,
            pulse: false,
            started: Instant::now(),
            fps: None,
            quit: false,
        };
        app.refresh_suggestions();
        app
    }

    fn refresh_suggestions(&mut self) {
        self.suggestions = list_matches(&self.input);
        self.sel = 0;
    }

    fn notify(&mut self, text: impl Into<String>, kind: ToastKind) {
        self.toast = Some(Toast {
            text: text.into(),
            kind,
            born: Instant::now(),
        });
    }

    fn load(&mut self, path: PathBuf, cols: usize) {
        if crate::video::is_motion(&path) {
            match crate::video::first_frame_image(&path, cols) {
                Ok((frame, _)) => {
                    self.error = None;
                    self.image = Some(DynamicImage::ImageRgb8(frame));
                    self.file = Some(path.clone());
                    self.input = path.display().to_string();
                    self.video = true;
                    self.preview_key = (0, 0, false, false);
                    self.zoom(0);
                    self.notify("loaded video — press p to play", ToastKind::Info);
                }
                Err(e) => {
                    let msg = format!("cannot open {}: {e}", path.display());
                    self.error = Some(msg.clone());
                    self.notify(msg, ToastKind::Error);
                }
            }
            return;
        }
        match image::open(&path) {
            Ok(img) => {
                self.error = None;
                self.image = Some(img);
                self.file = Some(path.clone());
                self.input = path.display().to_string();
                self.video = false;
                self.preview_key = (0, 0, false, false);
            }
            Err(e) => {
                let msg = format!("cannot open {}: {e}", path.display());
                self.error = Some(msg.clone());
                self.notify(msg, ToastKind::Error);
            }
        }
    }

    fn zoom(&mut self, delta: i32) {
        let base = if self.width == 0 {
            80
        } else {
            self.width as i32
        };
        let next = (base + delta).clamp(8, 400) as usize;
        self.width = next;
        self.preview_key = (0, 0, false, false);
    }

    fn render_preview(&mut self, cols: usize) {
        let Some(img) = &self.image else {
            return;
        };
        let cols = cols.max(1);
        let key = (cols, self.width, self.colors, self.invert);
        if self.preview_key == key && !self.preview.is_empty() {
            return;
        }
        let ramp = Ramp::new(DEFAULT_RAMP, self.invert);
        let grid = render::render(img, cols, &ramp);
        self.preview = grid
            .rows()
            .map(|row| {
                let spans: Vec<Span<'static>> = row
                    .iter()
                    .map(|cell| {
                        let style = if self.colors {
                            Style::default().fg(Color::Rgb(cell.rgb[0], cell.rgb[1], cell.rgb[2]))
                        } else {
                            Style::default().fg(FG)
                        };
                        Span::styled(cell.ch.to_string(), style)
                    })
                    .collect();
                Line::from(spans)
            })
            .collect();
        self.preview_key = key;
    }

    pub fn run(mut self, mut term: ratatui::DefaultTerminal) -> Result<()> {
        execute!(std::io::stdout(), EnableMouseCapture).ok();
        let result = self.run_loop(&mut term);
        execute!(std::io::stdout(), DisableMouseCapture).ok();
        result
    }

    fn run_loop(&mut self, term: &mut ratatui::DefaultTerminal) -> Result<()> {
        while !self.quit {
            term.draw(|f| self.draw(f))?;
            // Expire toasts after a few seconds.
            if let Some(t) = &self.toast {
                if t.born.elapsed() > Duration::from_secs(4) {
                    self.toast = None;
                }
            }
            // Animate the input cursor pulse at ~2Hz.
            let pulse = (self.started.elapsed().as_millis() / 500).is_multiple_of(2);
            if pulse != self.pulse {
                self.pulse = pulse;
            }
            if event::poll(Duration::from_millis(120))? {
                match event::read()? {
                    Event::Key(key) => self.on_key(key),
                    Event::Mouse(ev) => self.on_mouse(ev),
                    _ => {}
                }
            }
            if self.play_requested {
                self.play_requested = false;
                if let Some(path) = self.file.clone() {
                    let opts = crate::cli::Options {
                        colors: self.colors,
                        width: Some(self.width),
                        ramp: Ramp::new(DEFAULT_RAMP, self.invert),
                        fps: self.fps,
                        looping: false,
                    };
                    ratatui::restore();
                    let played = crate::cli::play_video(&path, &opts);
                    *term = ratatui::init();
                    if let Err(e) = played {
                        let msg = format!("playback failed: {e}");
                        self.error = Some(msg.clone());
                        self.notify(msg, ToastKind::Error);
                    }
                }
            }
        }
        Ok(())
    }

    fn on_key(&mut self, key: KeyEvent) {
        if key.code == KeyCode::Char('c') && key.modifiers.contains(KeyModifiers::CONTROL) {
            self.quit = true;
            return;
        }
        if self.file.is_some() {
            self.on_file_key(key);
        } else {
            self.on_input_key(key);
        }
    }

    fn on_mouse(&mut self, ev: MouseEvent) {
        // Wheel scrolls the preview when a file is open.
        if self.file.is_some() {
            match ev.kind {
                crossterm::event::MouseEventKind::ScrollDown => self.scroll(3),
                crossterm::event::MouseEventKind::ScrollUp => self.scroll(-3),
                _ => {}
            }
        }
    }

    fn on_input_key(&mut self, key: KeyEvent) {
        match key.code {
            KeyCode::Esc => self.quit = true,
            KeyCode::Enter => {
                let target = self
                    .suggestions
                    .get(self.sel)
                    .cloned()
                    .unwrap_or_else(|| PathBuf::from(expand(&self.input)));
                if target.is_file() {
                    self.load(target, 200);
                } else if target.is_dir() {
                    self.input = format!("{}/", target.display());
                    self.refresh_suggestions();
                }
            }
            KeyCode::Tab => {
                if let Some(first) = self.suggestions.first() {
                    self.input = if first.is_dir() {
                        format!("{}/", first.display())
                    } else {
                        first.display().to_string()
                    };
                    self.refresh_suggestions();
                }
            }
            KeyCode::Up => self.sel = self.sel.saturating_sub(1),
            KeyCode::Down => {
                if self.sel + 1 < self.suggestions.len() {
                    self.sel += 1;
                }
            }
            KeyCode::Backspace => {
                self.input.pop();
                self.refresh_suggestions();
            }
            KeyCode::Char(c) => {
                self.input.push(c);
                self.refresh_suggestions();
            }
            _ => {}
        }
    }

    fn on_file_key(&mut self, key: KeyEvent) {
        match key.code {
            KeyCode::Char('[') => self.zoom(-4),
            KeyCode::Char(']') => self.zoom(4),
            KeyCode::Char('+') | KeyCode::Char('=') => self.zoom(4),
            KeyCode::Char('-') => self.zoom(-4),
            KeyCode::Char('r') => {
                self.invert = !self.invert;
                self.preview_key = (0, 0, false, false);
            }
            KeyCode::Char('q') | KeyCode::Esc => {
                self.file = None;
                self.image = None;
                self.preview.clear();
                self.focus = Focus::Color;
                self.refresh_suggestions();
            }
            KeyCode::Char('c') => self.set_colors(!self.colors),
            KeyCode::Char('y') => self.set_colors(true),
            KeyCode::Char('n') => self.set_colors(false),
            KeyCode::Up => self.scroll(-1),
            KeyCode::Down => self.scroll(1),
            KeyCode::PageUp => self.scroll(-10),
            KeyCode::PageDown => self.scroll(10),
            KeyCode::Home => self.preview_off = 0,
            KeyCode::Tab | KeyCode::Left | KeyCode::Right => self.cycle_focus(key.code),
            KeyCode::Enter | KeyCode::Char(' ') => self.activate_focus(),
            KeyCode::Char('p') if self.video => self.play_requested = true,
            KeyCode::Char('f') if self.video => {
                self.fps = match self.fps {
                    None => Some(15.0),
                    Some(f) if f < 20.0 => Some(24.0),
                    Some(f) if f < 28.0 => Some(30.0),
                    _ => None,
                };
                let label = match self.fps {
                    Some(f) => format!("playback {f:.0}fps"),
                    None => "playback: source fps".to_string(),
                };
                self.notify(label, ToastKind::Info);
            }
            _ => {}
        }
    }

    fn cycle_focus(&mut self, code: KeyCode) {
        let order = [Focus::Color, Focus::Ramp, Focus::Width];
        let idx = order.iter().position(|f| *f == self.focus).unwrap_or(0);
        let next = match code {
            KeyCode::Left => (idx + order.len() - 1) % order.len(),
            _ => (idx + 1) % order.len(),
        };
        self.focus = order[next];
    }

    fn activate_focus(&mut self) {
        match self.focus {
            Focus::Color => self.set_colors(!self.colors),
            Focus::Ramp => {
                self.invert = !self.invert;
                self.preview_key = (0, 0, false, false);
            }
            Focus::Width => self.preview_key = (0, 0, false, false),
        }
    }

    fn scroll(&mut self, delta: i32) {
        let max = self.preview.len().saturating_sub(1) as i32;
        self.preview_off = (self.preview_off as i32 + delta).clamp(0, max) as usize;
    }

    fn set_colors(&mut self, on: bool) {
        self.colors = on;
        self.preview_key = (0, 0, false, false);
    }

    fn draw(&mut self, f: &mut Frame) {
        let area = f.area();
        // Paint a background so panels sit on a base tone.
        f.render_widget(
            Block::new().style(Style::default().bg(Color::Rgb(0x18, 0x18, 0x1c))),
            area,
        );

        // Frame with a 1-cell margin for breathing room.
        let outer = Rect {
            x: area.x + 1,
            y: area.y,
            width: area.width.saturating_sub(2),
            height: area.height,
        };

        let [header, body, footer] = Layout::vertical([
            Constraint::Length(1),
            Constraint::Min(3),
            Constraint::Length(1),
        ])
        .areas(outer);

        self.draw_header(f, header);

        if self.file.is_none() {
            self.draw_input(f, body);
            self.draw_input_footer(f, footer);
        } else {
            self.draw_preview(f, body);
            self.draw_preview_footer(f, footer);
        }
    }

    fn draw_header(&self, f: &mut Frame, area: Rect) {
        let left = Line::from(vec![
            Span::styled("  ", Style::default()),
            Span::styled("◆ ", Style::default().fg(ACCENT)),
            Span::styled(
                "asciify",
                Style::default().fg(ACCENT).add_modifier(Modifier::BOLD),
            ),
            Span::styled("  image → ascii", Style::default().fg(MUTED)),
        ]);
        f.render_widget(Paragraph::new(left), area);
    }

    fn draw_input(&mut self, f: &mut Frame, area: Rect) {
        // Center a narrow column on wide terminals.
        let col_w = area.width.clamp(30, 76);
        let col = Rect {
            x: area.x + (area.width.saturating_sub(col_w)) / 2,
            y: area.y,
            width: col_w,
            height: area.height,
        };

        let [prompt, list] =
            Layout::vertical([Constraint::Length(3), Constraint::Min(1)]).areas(col);

        self.draw_prompt(f, prompt);
        self.draw_suggestions(f, list);
    }

    fn draw_prompt(&mut self, f: &mut Frame, area: Rect) {
        let block = Block::new()
            .borders(Borders::ALL)
            .border_type(BorderType::Rounded)
            .border_style(Style::default().fg(ACCENT))
            .title(Line::from(Span::styled(
                " open ",
                Style::default().fg(ACCENT).add_modifier(Modifier::BOLD),
            )))
            .title_alignment(Alignment::Left);

        let inner = block.inner(area);
        f.render_widget(block, area);

        let cursor = if self.pulse { "▌" } else { " " };
        let line = Line::from(vec![
            Span::styled(" ❯ ", Style::default().fg(TEAL)),
            Span::styled(self.input.clone(), Style::default().fg(FG)),
            Span::styled(cursor, Style::default().fg(ACCENT)),
        ]);
        f.render_widget(Paragraph::new(line), inner);
    }

    fn draw_suggestions(&mut self, f: &mut Frame, area: Rect) {
        if self.suggestions.is_empty() && !self.input.is_empty() {
            return;
        }
        let visible = area.height as usize;
        // Keep the selection in view.
        let start = if self.sel >= visible && visible > 0 {
            self.sel + 1 - visible
        } else {
            0
        };

        let rows: Vec<Line> = self
            .suggestions
            .iter()
            .enumerate()
            .skip(start)
            .take(visible)
            .map(|(i, p)| {
                let name = p
                    .file_name()
                    .map(|n| n.to_string_lossy().to_string())
                    .unwrap_or_else(|| p.display().to_string());
                let is_dir = p.is_dir();
                let selected = i == self.sel;
                let (fg, bg, marker) = if selected {
                    (Color::Rgb(0x0, 0x0, 0x0), ACCENT, "▸ ")
                } else if is_dir {
                    (TEAL, Color::Reset, "  ")
                } else {
                    (MUTED, Color::Reset, "  ")
                };
                let suffix = if is_dir { "/" } else { "" };
                let mut style = Style::default().fg(fg);
                if selected {
                    style = style.bg(bg).add_modifier(Modifier::BOLD);
                }
                Line::from(Span::styled(format!(" {marker}{name}{suffix}"), style))
            })
            .collect();

        f.render_widget(Paragraph::new(rows), area);
    }

    fn draw_preview(&mut self, f: &mut Frame, area: Rect) {
        let title = self.file.as_ref().map(|p| {
            p.file_name()
                .map(|n| n.to_string_lossy().to_string())
                .unwrap_or_default()
        });
        let block = Block::new()
            .borders(Borders::ALL)
            .border_type(BorderType::Rounded)
            .border_style(Style::default().fg(PANEL))
            .title(Line::from(vec![
                Span::styled(" ", Style::default()),
                Span::styled(
                    title.unwrap_or_default(),
                    Style::default().fg(FG).add_modifier(Modifier::BOLD),
                ),
                Span::styled(" ", Style::default()),
            ]));
        let inner = block.inner(area);
        f.render_widget(block, area);

        if inner.width == 0 || inner.height == 0 {
            return;
        }

        let cols = if self.width == 0 {
            inner.width as usize
        } else {
            self.width.min(inner.width as usize)
        };
        self.render_preview(cols);

        // Fit rows inside the panel, then center the block both ways.
        let rows = inner.height as usize;
        let visible: Vec<Line> = self
            .preview
            .iter()
            .skip(self.preview_off)
            .take(rows)
            .cloned()
            .collect();

        let top_pad = rows.saturating_sub(visible.len()) / 2;
        let mut lines: Vec<Line> = Vec::with_capacity(rows);
        for _ in 0..top_pad {
            lines.push(Line::default());
        }
        lines.extend(visible);

        f.render_widget(Paragraph::new(lines).alignment(Alignment::Center), inner);
    }

    fn draw_input_footer(&self, f: &mut Frame, area: Rect) {
        let left = Line::from(vec![
            key("enter"),
            label("load"),
            sep(),
            key("tab"),
            label("complete"),
            sep(),
            key("↑↓"),
            label("move"),
            sep(),
            key("esc"),
            label("quit"),
        ]);
        f.render_widget(Paragraph::new(left), area);
        if let Some(t) = &self.toast {
            self.draw_toast(f, area, t);
        }
        if self.toast.is_none() && !self.suggestions.is_empty() {
            let hint = format!("{} matches ", self.suggestions.len());
            render_right(f, area, &hint, FAINT);
        }
    }

    fn draw_preview_footer(&self, f: &mut Frame, area: Rect) {
        let color_chip = chip("colors", on_off(self.colors), Focus::Color, self.focus);
        let ramp_chip = chip(
            "ramp",
            if self.invert { "inv" } else { "norm" },
            Focus::Ramp,
            self.focus,
        );
        let width_chip = chip(
            "width",
            &if self.width == 0 {
                "auto".to_string()
            } else {
                self.width.to_string()
            },
            Focus::Width,
            self.focus,
        );

        let mut spans = vec![key(" tab/←→ "), label("focus"), sep()];
        spans.extend(color_chip);
        spans.push(Span::styled(" ", Style::default()));
        spans.extend(ramp_chip);
        spans.push(Span::styled(" ", Style::default()));
        spans.extend(width_chip);
        spans.push(sep());
        spans.push(key("↑↓"));
        spans.push(label("scroll"));
        spans.push(sep());
        spans.push(key("esc"));
        spans.push(label("back"));

        f.render_widget(Paragraph::new(Line::from(spans)), area);

        if self.video && self.toast.is_none() {
            render_right(f, area, "p play ", TEAL);
        } else if let Some(t) = &self.toast {
            self.draw_toast(f, area, t);
        }
    }

    fn draw_toast(&self, f: &mut Frame, area: Rect, t: &Toast) {
        let color = match t.kind {
            ToastKind::Info => TEAL,
            ToastKind::Error => ERR,
        };
        let text = format!(" {} ", t.text);
        let w = (text.chars().count() as u16).min(area.width);
        if area.width <= w {
            return;
        }
        let r = Rect {
            x: area.x + area.width - w,
            y: area.y,
            width: w,
            height: 1,
        };
        f.render_widget(
            Paragraph::new(Line::from(Span::styled(
                text,
                Style::default()
                    .fg(Color::Black)
                    .bg(color)
                    .add_modifier(Modifier::BOLD),
            )))
            .alignment(Alignment::Right),
            r,
        );
    }
}

fn on_off(v: bool) -> &'static str {
    if v {
        "on"
    } else {
        "off"
    }
}

fn chip<'a>(name: &'a str, value: &str, who: Focus, focus: Focus) -> Vec<Span<'a>> {
    let active = who == focus;
    let (bg, fg) = if active {
        (ACCENT, Color::Black)
    } else {
        (PANEL, MUTED)
    };
    vec![
        Span::styled(format!(" {name} "), Style::default().fg(fg).bg(bg)),
        Span::styled(
            format!(" {value} "),
            Style::default()
                .fg(if active { FG } else { FAINT })
                .bg(Color::Rgb(0x20, 0x20, 0x24)),
        ),
    ]
}

fn key(s: &'static str) -> Span<'static> {
    Span::styled(format!(" {s} "), Style::default().fg(ACCENT))
}

fn label(s: &'static str) -> Span<'static> {
    Span::styled(s, Style::default().fg(MUTED))
}

fn sep() -> Span<'static> {
    Span::styled(" · ", Style::default().fg(FAINT))
}

fn render_right(f: &mut Frame, area: Rect, text: &str, color: Color) {
    let w = text.chars().count() as u16;
    if area.width <= w {
        return;
    }
    let r = Rect {
        x: area.x + area.width - w,
        y: area.y,
        width: w,
        height: 1,
    };
    f.render_widget(
        Paragraph::new(Line::from(Span::styled(
            text.to_string(),
            Style::default().fg(color),
        )))
        .alignment(Alignment::Right),
        r,
    );
}

pub fn expand(input: &str) -> String {
    if let Some(rest) = input.strip_prefix("~/") {
        if let Some(home) = std::env::var_os("HOME") {
            return Path::new(&home).join(rest).display().to_string();
        }
    }
    input.to_string()
}

/// Files and directories matching the last path segment, directories first.
pub fn list_matches(input: &str) -> Vec<PathBuf> {
    let expanded = expand(input);
    let (dir, prefix) = match expanded.rfind('/') {
        Some(i) => (
            PathBuf::from(&expanded[..=i]),
            expanded[i + 1..].to_string(),
        ),
        None => (PathBuf::from("."), expanded.clone()),
    };
    let Ok(entries) = std::fs::read_dir(&dir) else {
        return Vec::new();
    };
    let mut dirs = Vec::new();
    let mut files = Vec::new();
    for entry in entries.flatten() {
        let name = entry.file_name().to_string_lossy().to_string();
        if name.starts_with('.') && !prefix.starts_with('.') {
            continue;
        }
        if !name.to_lowercase().starts_with(&prefix.to_lowercase()) {
            continue;
        }
        let path = dir.join(&name);
        if path.is_dir() {
            dirs.push(path);
        } else {
            files.push(path);
        }
    }
    dirs.sort();
    files.sort();
    dirs.extend(files);
    dirs.truncate(200);
    dirs
}

#[cfg(test)]
mod tests {
    use super::*;
    use ratatui::backend::TestBackend;
    use ratatui::Terminal;

    fn fixture(name: &str, w: u32, h: u32) -> PathBuf {
        let path = std::env::temp_dir().join(name);
        let img = image::RgbImage::from_fn(w, h, |x, y| {
            image::Rgb([(x % 255) as u8, (y % 255) as u8, 128])
        });
        img.save(&path).unwrap();
        path
    }

    fn screen(app: &mut App, w: u16, h: u16) -> String {
        let mut term = Terminal::new(TestBackend::new(w, h)).unwrap();
        term.draw(|f| app.draw(f)).unwrap();
        let buf = term.backend().buffer().clone();
        let mut out = String::new();
        for y in 0..h {
            for x in 0..w {
                out.push_str(buf[(x, y)].symbol());
            }
            out.push('\n');
        }
        out
    }

    fn key(app: &mut App, code: KeyCode) {
        app.on_key(KeyEvent::new(code, KeyModifiers::NONE));
    }

    #[test]
    fn loads_fixture_and_previews() {
        let path = fixture("asciify_tui_test.png", 64, 48);
        let mut app = App::new(Some(path.display().to_string()));
        key(&mut app, KeyCode::Enter);
        assert!(app.file.is_some(), "file should load: {:?}", app.error);
        let text = screen(&mut app, 80, 24);
        assert!(text.contains("colors"));
        assert!(text.contains("asciify"));
        assert!(!app.preview.is_empty());
        let cols = app.preview.first().map(|l| l.spans.len()).unwrap_or(0);
        assert!(cols > 40, "preview should fill the panel, got {cols} cols");
        let _ = std::fs::remove_file(path);
    }

    #[test]
    fn c_toggles_colors() {
        let path = fixture("asciify_tui_test2.png", 32, 32);
        let mut app = App::new(Some(path.display().to_string()));
        key(&mut app, KeyCode::Enter);
        let before = app.colors;
        key(&mut app, KeyCode::Char('c'));
        assert_ne!(before, app.colors);
        let _ = std::fs::remove_file(path);
    }

    #[test]
    fn gif_loads_as_video_still() {
        if std::process::Command::new("ffmpeg")
            .arg("-version")
            .output()
            .is_err()
        {
            return;
        }
        let path = std::env::temp_dir().join("asciify_tui_test.gif");
        let ok = std::process::Command::new("ffmpeg")
            .args([
                "-v",
                "error",
                "-y",
                "-f",
                "lavfi",
                "-i",
                "testsrc2=size=32x32:duration=1",
            ])
            .arg(&path)
            .status()
            .map(|s| s.success())
            .unwrap_or(false);
        if !ok {
            return;
        }
        let mut app = App::new(Some(path.display().to_string()));
        key(&mut app, KeyCode::Enter);
        assert!(
            app.video,
            "gif should route through ffmpeg: {:?}",
            app.error
        );
        screen(&mut app, 80, 24);
        assert!(!app.preview.is_empty());
        let _ = std::fs::remove_file(path);
    }

    #[test]
    fn missing_file_shows_error() {
        let mut app = App::new(Some("/nope/missing.png".into()));
        key(&mut app, KeyCode::Enter);
        assert!(app.file.is_none());
        let text = screen(&mut app, 80, 24);
        assert!(text.contains("open"));
    }

    #[test]
    fn scroll_changes_offset() {
        let mut app = App::new(None);
        app.preview = vec![Line::from("x"); 30];
        key(&mut app, KeyCode::Down);
        // input screen has no scroll key; guard on file state
        assert_eq!(app.preview_off, 0);
        app.file = Some(PathBuf::from("/tmp/none.png"));
        key(&mut app, KeyCode::Down);
        assert_eq!(app.preview_off, 1);
        key(&mut app, KeyCode::Home);
        assert_eq!(app.preview_off, 0);
    }

    #[test]
    fn tilde_expands() {
        if std::env::var_os("HOME").is_some() {
            assert!(!expand("~/x").starts_with('~'));
        }
    }

    #[test]
    fn matches_filter_by_prefix() {
        let all = list_matches("/tmp/");
        assert!(all.iter().all(|p| p.starts_with("/tmp")));
    }

    #[test]
    fn stale_dir_yields_nothing() {
        assert!(list_matches("/definitely/not/here/zzz").is_empty());
    }
}
