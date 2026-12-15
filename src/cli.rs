//! Command line path: render a still image or play a video.

use anyhow::{bail, Context, Result};
use crossterm::cursor::{Hide, Show};
use crossterm::event::{self, Event, KeyCode, KeyModifiers};
use crossterm::execute;
use crossterm::terminal::{
    self, disable_raw_mode, enable_raw_mode, EnterAlternateScreen, LeaveAlternateScreen,
};
use image::DynamicImage;
use std::io::{IsTerminal, Write};
use std::path::Path;
use std::time::{Duration, Instant};

use crate::ramp::Ramp;
use crate::render;
use crate::video::{frame_to_grid, Video};

pub struct Options {
    pub colors: bool,
    pub width: Option<usize>,
    pub ramp: Ramp,
    pub fps: Option<f32>,
    pub looping: bool,
}

/// Ask before enabling colors when the caller did not decide.
pub fn resolve_colors(flag: Option<bool>) -> Result<bool> {
    if let Some(colors) = flag {
        return Ok(colors);
    }
    if !std::io::stdout().is_terminal() {
        return Ok(false);
    }
    print!("Allow colors? [y/N] ");
    std::io::stdout().flush()?;
    let mut line = String::new();
    std::io::stdin().read_line(&mut line)?;
    Ok(matches!(
        line.trim().to_ascii_lowercase().as_str(),
        "y" | "yes"
    ))
}

pub fn terminal_width() -> usize {
    terminal::size().map(|(w, _)| w as usize).unwrap_or(80)
}

pub fn run(path: &Path, opts: &Options) -> Result<()> {
    if path.is_dir() {
        bail!(
            "{} is a directory; give an image or video file",
            path.display()
        );
    }
    if !path.exists() {
        bail!("no such file: {}", path.display());
    }
    if crate::video::is_motion(path) {
        return play_video(path, opts);
    }
    let img = match image::open(path) {
        Ok(img) => img,
        Err(image_err) => {
            // Unknown still extension: let ffmpeg try before giving up.
            let video = Video::open(path)
                .with_context(|| format!("{} is not an image ({image_err})", path.display()))?;
            drop(video);
            return play_video(path, opts);
        }
    };
    draw_image(&img, opts)
}

fn draw_image(img: &DynamicImage, opts: &Options) -> Result<()> {
    let cols = opts.width.unwrap_or_else(terminal_width);
    let grid = render::render(img, cols, &opts.ramp);
    let stdout = std::io::stdout();
    let mut out = stdout.lock();
    if opts.colors {
        render::write_ansi(&grid, &mut out, false)?;
    } else {
        render::write_plain(&grid, &mut out)?;
    }
    Ok(())
}

/// Animations play in the alternate screen so scrollback stays clean.
pub fn play_video(path: &Path, opts: &Options) -> Result<()> {
    let video = Video::open(path)?;
    let cols = opts.width.unwrap_or_else(terminal_width);
    let (cols, rows) = video.grid_shape(cols);
    let fps = opts
        .fps
        .unwrap_or_else(|| video.effective_fps())
        .clamp(1.0, crate::video::MAX_FPS);
    let frame_time = Duration::from_secs_f32(1.0 / fps);

    enable_raw_mode()?;
    let mut stdout = std::io::stdout();
    execute!(stdout, EnterAlternateScreen, Hide)?;

    let result = playback_loop(&mut stdout, &video, cols, rows, fps, frame_time, opts);

    execute!(stdout, Show, LeaveAlternateScreen)?;
    disable_raw_mode()?;
    result
}

fn playback_loop<W: Write>(
    out: &mut W,
    video: &Video,
    cols: usize,
    rows: usize,
    fps: f32,
    frame_time: Duration,
    opts: &Options,
) -> Result<()> {
    let (_, term_rows) = terminal::size().unwrap_or((80, 24));
    // Pin the status bar to the last terminal row even if the grid is taller.
    let status_row = term_rows.saturating_sub(1);
    let frame_count = video.info().duration.map(|d| (d * fps).max(1.0) as u64);

    'outer: loop {
        let mut reader = video.frames(cols, rows, fps)?;
        let start = Instant::now();
        let mut index = 0u64;
        loop {
            let Some(data) = reader.next_frame()? else {
                break;
            };
            let grid = frame_to_grid(&data, cols, rows, &opts.ramp);
            let mut buf = String::new();
            buf.push_str("\x1b[H");
            if opts.colors {
                let mut body = Vec::new();
                render::write_ansi(&grid, &mut body, true)?;
                buf.push_str(&String::from_utf8_lossy(&body));
            } else {
                for row in grid.rows() {
                    buf.extend(row.iter().map(|c| c.ch));
                    buf.push_str("\r\n");
                }
            }
            let secs = index as f32 / fps;
            let total = match frame_count {
                Some(n) if n > 0 => format!("{:.1}s", n as f32 / fps),
                _ => "?".to_string(),
            };
            buf.push_str(&status_line(status_row, secs, &total, fps));
            out.write_all(buf.as_bytes())?;
            out.flush()?;

            // Wait out the frame budget while watching for a quit key.
            let deadline = start + frame_time * (index as u32 + 1);
            loop {
                let now = Instant::now();
                if now >= deadline {
                    break;
                }
                let wait = (deadline - now).min(Duration::from_millis(10));
                if event::poll(wait)? {
                    if let Event::Key(key) = event::read()? {
                        let quit = matches!(key.code, KeyCode::Char('q') | KeyCode::Esc)
                            || (key.code == KeyCode::Char('c')
                                && key.modifiers.contains(KeyModifiers::CONTROL));
                        if quit {
                            break 'outer;
                        }
                    }
                }
            }
            index += 1;
        }
        if !opts.looping {
            break;
        }
        if event::poll(Duration::from_millis(0))? {
            if let Event::Key(key) = event::read()? {
                if matches!(key.code, KeyCode::Char('q') | KeyCode::Esc) {
                    break;
                }
            }
        }
    }
    Ok(())
}

/// Builds the status bar escape sequence for the given playback position.
fn status_line(status_row: u16, secs: f32, total: &str, fps: f32) -> String {
    format!(
        "\x1b[{};1H\x1b[2K{:.1}s / {}  {:.0}fps  q to stop",
        status_row, secs, total, fps
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn status_line_shows_progress_and_fps() {
        let s = status_line(5, 1.25, "10.0s", 30.0);
        assert!(s.starts_with("\x1b[5;1H\x1b[2K"));
        assert!(s.contains("1.2s / 10.0s"));
        assert!(s.contains("30fps"));
        assert!(s.contains("q to stop"));
    }
}
