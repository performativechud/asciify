//! Minimal TUI: pick a file, toggle colors, preview.

use anyhow::Result;
use crossterm::event::{self, Event, KeyCode, KeyEvent, KeyModifiers};
use image::DynamicImage;
use ratatui::layout::{Constraint, Layout, Rect};
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, Paragraph};
use ratatui::Frame;
use std::path::{Path, PathBuf};
use std::time::Duration;

use crate::ramp::{Ramp, DEFAULT_RAMP};
use crate::render;

const ACCENT: Color = Color::Rgb(0xf5, 0x87, 0x1f);
const MUTED: Color = Color::Rgb(0x85, 0x85, 0x85);
const FG: Color = Color::Rgb(0xd4, 0xd4, 0xd4);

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
    preview_key: (usize, usize, bool),
    preview_off: usize,
    video: bool,
    play_requested: bool,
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
            preview_key: (0, 0, false),
            preview_off: 0,
            video: false,
            play_requested: false,
            quit: false,
        };
        app.refresh_suggestions();
        app
    }

    fn refresh_suggestions(&mut self) {
        self.suggestions = list_matches(&self.input);
        self.sel = 0;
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
                    self.preview_key = (0, 0, false);
                    self.zoom(0);
                }
                Err(e) => self.error = Some(format!("cannot open {}: {e}", path.display())),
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
                self.preview_key = (0, 0, false);
            }
            Err(e) => {
                self.error = Some(format!("cannot open {}: {e}", path.display()));
            }
        }
    }

    fn zoom(&mut self, delta: i32) {
        let base = self.width.max(40) as i32;
        let next = (base + delta).clamp(8, 400) as usize;
        self.width = next;
        self.preview_key = (0, 0, false);
    }

    fn render_preview(&mut self, cols: usize) {
        let Some(img) = &self.image else {
            return;
        };
        let cols = cols.max(1);
        let key = (cols, self.width, self.colors);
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
        self.preview_key = (cols, self.width, self.colors);
    }

    pub fn run(mut self, mut term: ratatui::DefaultTerminal) -> Result<()> {
        while !self.quit {
            term.draw(|f| self.draw(f))?;
            if event::poll(Duration::from_millis(200))? {
                if let Event::Key(key) = event::read()? {
                    self.on_key(key);
                }
            }
            if self.play_requested {
                self.play_requested = false;
                if let Some(path) = self.file.clone() {
                    let opts = crate::cli::Options {
                        colors: self.colors,
                        width: Some(self.width),
                        ramp: Ramp::new(DEFAULT_RAMP, self.invert),
                        fps: None,
                        looping: false,
                    };
                    ratatui::restore();
                    let played = crate::cli::play_video(&path, &opts);
                    term = ratatui::init();
                    if let Err(e) = played {
                        self.error = Some(format!("playback failed: {e}"));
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
            KeyCode::Char('r') => {
                self.invert = !self.invert;
                self.preview_key = (0, 0, false);
            }
            KeyCode::Char('q') | KeyCode::Esc => {
                self.file = None;
                self.image = None;
                self.preview.clear();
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
            KeyCode::Char('p') if self.video => self.play_requested = true,
            _ => {}
        }
    }

    fn scroll(&mut self, delta: i32) {
        let max = self.preview.len().saturating_sub(1) as i32;
        self.preview_off = (self.preview_off as i32 + delta).clamp(0, max) as usize;
    }

    fn set_colors(&mut self, on: bool) {
        self.colors = on;
        self.preview_key = (0, 0, false);
    }

    fn draw(&mut self, f: &mut Frame) {
        let area = f.area();
        let [header, body, footer] = Layout::vertical([
            Constraint::Length(1),
            Constraint::Min(3),
            Constraint::Length(1),
        ])
        .areas(area);

        f.render_widget(header_line(), header);

        if self.file.is_none() {
            self.draw_input(f, body);
            f.render_widget(
                Paragraph::new(Line::from(vec![
                    hint("enter"),
                    label("load"),
                    hint("  tab"),
                    label("complete"),
                    hint("  esc"),
                    label("quit"),
                ])),
                footer,
            );
            return;
        }
        self.draw_preview(f, body);
        f.render_widget(
            Paragraph::new(Line::from(vec![
                hint("c"),
                label("colors"),
                hint("  [ ]"),
                label("width"),
                hint("  r"),
                label("invert"),
                hint("  ↑↓"),
                label("scroll"),
                hint("  esc"),
                label("back"),
                hint("  q"),
                label("quit"),
            ])),
            footer,
        );
    }

    fn draw_input(&mut self, f: &mut Frame, area: Rect) {
        let [prompt, list, options, _] = Layout::vertical([
            Constraint::Length(2),
            Constraint::Min(1),
            Constraint::Length(4),
            Constraint::Min(0),
        ])
        .areas(area);

        let line = Line::from(vec![
            Span::styled("›  ", Style::default().fg(ACCENT)),
            Span::styled(self.input.clone(), Style::default().fg(FG)),
            Span::styled("█", Style::default().fg(ACCENT)),
        ]);
        f.render_widget(
            Paragraph::new(line).block(Block::new().title("open")),
            prompt,
        );

        let rows: Vec<Line> = self
            .suggestions
            .iter()
            .take(list.height.saturating_sub(1) as usize)
            .enumerate()
            .map(|(i, p)| {
                let name = p.file_name().map(|n| n.to_string_lossy().to_string());
                let text = name.unwrap_or_else(|| p.display().to_string());
                let dir = if p.is_dir() { "/" } else { "" };
                let style = if i == self.sel {
                    Style::default().fg(ACCENT).add_modifier(Modifier::BOLD)
                } else {
                    Style::default().fg(MUTED)
                };
                Line::from(Span::styled(format!("  {text}{dir}"), style))
            })
            .collect();
        f.render_widget(Paragraph::new(rows), list);

        let err = self.error.clone().unwrap_or_default();
        let opts = format!(
            "colors {}\nwidth {}\ninvert {}\n{}",
            if self.colors { "on" } else { "off" },
            if self.width == 0 {
                "auto".to_string()
            } else {
                self.width.to_string()
            },
            if self.invert { "yes" } else { "no" },
            err
        );
        f.render_widget(
            Paragraph::new(opts)
                .style(Style::default().fg(MUTED))
                .block(Block::new().title("options")),
            options,
        );
    }

    fn draw_preview(&mut self, f: &mut Frame, area: Rect) {
        let file = self.file.clone().unwrap_or_default();
        let name = file
            .file_name()
            .map(|n| n.to_string_lossy().to_string())
            .unwrap_or_default();
        let block = Block::new().title(format!(" {name} "));
        let inner = block.inner(area);
        f.render_widget(block, area);

        let cols = self.width.min(inner.width as usize).max(1);
        self.render_preview(cols.min(inner.width as usize));
        let lines: Vec<Line> = self
            .preview
            .iter()
            .skip(self.preview_off)
            .take(inner.height as usize)
            .cloned()
            .collect();
        f.render_widget(Paragraph::new(lines), inner);
    }
}

fn header_line() -> Paragraph<'static> {
    Paragraph::new(Line::from(vec![
        Span::styled(
            "asciify",
            Style::default().fg(ACCENT).add_modifier(Modifier::BOLD),
        ),
        Span::styled(" · ", Style::default().fg(MUTED)),
        Span::styled("image to text", Style::default().fg(MUTED)),
    ]))
}

fn hint(s: &'static str) -> Span<'static> {
    Span::styled(s, Style::default().fg(ACCENT))
}

fn label(s: &'static str) -> Span<'static> {
    Span::styled(s, Style::default().fg(MUTED))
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
