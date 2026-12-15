//! Video and animated GIF via an ffmpeg pipe.

use anyhow::{anyhow, bail, Context, Result};
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};

/// Hard ceiling on playback rate.
pub const MAX_FPS: f32 = 30.0;

const MOTION_EXTS: &[&str] = &[
    "mp4", "mkv", "mov", "webm", "avi", "m4v", "gif", "wmv", "flv", "mpg", "mpeg",
];

pub fn is_motion(path: &Path) -> bool {
    path.extension()
        .and_then(|e| e.to_str())
        .map(|e| MOTION_EXTS.contains(&e.to_ascii_lowercase().as_str()))
        .unwrap_or(false)
}

/// One decoded frame as an image, for TUI previews.
pub fn first_frame_image(path: &Path, cols: usize) -> Result<(image::RgbImage, VideoInfo)> {
    let video = Video::open(path)?;
    let (cols, rows) = video.grid_shape(cols.max(2));
    let mut reader = video.frames(cols, rows, video.effective_fps())?;
    let data = reader
        .next_frame()?
        .ok_or_else(|| anyhow!("ffmpeg produced no frames for {}", path.display()))?;
    let frame = image::RgbImage::from_raw(cols as u32, rows as u32, data)
        .ok_or_else(|| anyhow!("short frame buffer"))?;
    Ok((frame, video.info().clone()))
}

#[derive(Clone, Debug)]
pub struct VideoInfo {
    pub fps: f32,
    /// Seconds, when known.
    pub duration: Option<f32>,
    pub width: u32,
    pub height: u32,
}

fn ffprobe(path: &Path) -> Result<VideoInfo> {
    let out = Command::new("ffprobe")
        .args([
            "-v",
            "error",
            "-select_streams",
            "v:0",
            "-show_entries",
            "stream=r_frame_rate,width,height:format=duration",
            "-of",
            "default=noprint_wrappers=1:nokey=0",
        ])
        .arg(path)
        .output()
        .context("ffprobe not available; install ffmpeg")?;
    if !out.status.success() {
        bail!(
            "ffprobe failed: {}",
            String::from_utf8_lossy(&out.stderr).trim()
        );
    }
    let text = String::from_utf8_lossy(&out.stdout);
    let mut fps = 0.0f32;
    let mut width = 0u32;
    let mut height = 0u32;
    let mut duration = None;
    for line in text.lines() {
        let Some((key, val)) = line.split_once('=') else {
            continue;
        };
        match key {
            "r_frame_rate" => {
                if let Some((n, d)) = val.split_once('/') {
                    let n: f32 = n.parse().unwrap_or(0.0);
                    let d: f32 = d.parse().unwrap_or(1.0);
                    if d > 0.0 {
                        fps = n / d;
                    }
                }
            }
            "width" => width = val.parse().unwrap_or(0),
            "height" => height = val.parse().unwrap_or(0),
            "duration" => duration = val.parse::<f32>().ok(),
            _ => {}
        }
    }
    if fps <= 0.0 || !fps.is_finite() {
        fps = 15.0;
    }
    Ok(VideoInfo {
        fps,
        duration,
        width,
        height,
    })
}

pub struct Video {
    info: VideoInfo,
    path: PathBuf,
}

impl Video {
    pub fn open(path: &Path) -> Result<Self> {
        let info = ffprobe(path)?;
        Ok(Self {
            info,
            path: path.to_path_buf(),
        })
    }

    pub fn info(&self) -> &VideoInfo {
        &self.info
    }

    /// Rows for the given column count, same aspect rule as stills.
    pub fn grid_shape(&self, cols: usize) -> (usize, usize) {
        (
            cols.max(1),
            crate::render::fit_rows(cols, self.info.width, self.info.height),
        )
    }

    pub fn effective_fps(&self) -> f32 {
        self.info.fps.clamp(1.0, MAX_FPS)
    }

    /// Start a frame producer. `cols`/`rows` are output cell counts. `fps`
    /// resamples ffmpeg's output so one frame is emitted per playback tick.
    pub fn frames(&self, cols: usize, rows: usize, fps: f32) -> Result<FrameReader> {
        let child = Command::new("ffmpeg")
            .args(["-v", "error", "-i"])
            .arg(&self.path)
            .args(frame_args(cols, rows, fps))
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .context("ffmpeg not available; install ffmpeg")?;
        Ok(FrameReader {
            child,
            frame_len: cols * rows * 3,
        })
    }
}

/// ffmpeg output args (everything after the input path). `-r` makes ffmpeg
/// drop/duplicate frames to `fps`, so playback matches wall-clock time.
fn frame_args(cols: usize, rows: usize, fps: f32) -> Vec<String> {
    vec![
        "-vf".into(),
        format!("scale={cols}x{rows}:flags=area"),
        "-r".into(),
        format!("{fps}"),
        "-f".into(),
        "rawvideo".into(),
        "-pix_fmt".into(),
        "rgb24".into(),
        "-".into(),
    ]
}

pub struct FrameReader {
    child: Child,
    frame_len: usize,
}

impl FrameReader {
    /// Next frame as RGB bytes, `None` at end of stream.
    pub fn next_frame(&mut self) -> Result<Option<Vec<u8>>> {
        let stdout = self
            .child
            .stdout
            .as_mut()
            .ok_or_else(|| anyhow!("ffmpeg stdout missing"))?;
        let mut buf = vec![0u8; self.frame_len];
        match read_full(stdout, &mut buf) {
            Ok(0) => Ok(None),
            Ok(n) if n < self.frame_len => Ok(None),
            Ok(_) => Ok(Some(buf)),
            Err(e) => Err(e.into()),
        }
    }
}

impl Drop for FrameReader {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

fn read_full<R: Read>(reader: &mut R, buf: &mut [u8]) -> std::io::Result<usize> {
    let mut read = 0;
    while read < buf.len() {
        match reader.read(&mut buf[read..]) {
            Ok(0) => break,
            Ok(n) => read += n,
            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
            Err(e) => return Err(e),
        }
    }
    Ok(read)
}

/// RGB bytes to a glyph grid, reusing the still-image sampler.
pub fn frame_to_grid(
    data: &[u8],
    cols: usize,
    rows: usize,
    ramp: &crate::ramp::Ramp,
) -> crate::render::Grid {
    crate::render::from_rgb(data, cols, rows, ramp)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fps_is_clamped() {
        let v = Video {
            info: VideoInfo {
                fps: 120.0,
                duration: None,
                width: 10,
                height: 10,
            },
            path: PathBuf::new(),
        };
        assert_eq!(v.effective_fps(), MAX_FPS);
    }

    #[test]
    fn frame_args_request_fps_resample() {
        let args = frame_args(80, 40, 15.0);
        let r = args.iter().position(|a| a == "-r").expect("-r present");
        assert_eq!(args[r + 1], "15");
        assert!(args.contains(&"scale=80x40:flags=area".to_string()));
    }

    #[test]
    fn frame_grid_has_requested_shape() {
        let data = vec![128u8; 4 * 2 * 3];
        let grid = frame_to_grid(
            &data,
            4,
            2,
            &crate::ramp::Ramp::new(crate::ramp::DEFAULT_RAMP, false),
        );
        assert_eq!((grid.width, grid.height), (4, 2));
    }
}

#[cfg(test)]
mod ffmpeg_tests {
    use super::*;

    #[test]
    fn first_frame_decodes_real_video() {
        if Command::new("ffmpeg").arg("-version").output().is_err() {
            return;
        }
        let path = std::env::temp_dir().join("asciify_frame_test.mp4");
        let ok = Command::new("ffmpeg")
            .args([
                "-v",
                "error",
                "-y",
                "-f",
                "lavfi",
                "-i",
                "testsrc2=size=64x64:duration=1",
            ])
            .args(["-c:v", "libx264", "-pix_fmt", "yuv420p"])
            .arg(&path)
            .status()
            .map(|s| s.success())
            .unwrap_or(false);
        if !ok {
            return;
        }
        let (frame, info) = first_frame_image(&path, 20).unwrap();
        assert_eq!(frame.width(), 20);
        assert!(frame.height() >= 1);
        assert!(info.fps > 0.0);
        let _ = std::fs::remove_file(path);
    }
}
