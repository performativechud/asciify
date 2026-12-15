//! Image to glyph grid.

use image::{DynamicImage, GenericImageView, Rgb, RgbImage};
use std::io::Write;

use crate::ramp::Ramp;

/// Terminal cells are about twice as tall as they are wide. Dividing the row
/// count by this keeps the picture's apparent aspect ratio.
pub const CELL_ASPECT: f32 = 2.0;

#[derive(Clone, Copy, Debug)]
pub struct Cell {
    pub ch: char,
    pub rgb: [u8; 3],
}

#[derive(Clone, Debug)]
pub struct Grid {
    pub width: usize,
    pub height: usize,
    pub cells: Vec<Cell>,
}

impl Grid {
    pub fn rows(&self) -> impl Iterator<Item = &[Cell]> {
        self.cells.chunks(self.width.max(1))
    }

    pub fn to_plain(&self) -> String {
        let mut out = String::with_capacity((self.width + 1) * self.height);
        for row in self.rows() {
            out.extend(row.iter().map(|c| c.ch));
            out.push('\n');
        }
        out
    }
}

/// Row count for `cols` columns, preserving aspect ratio.
pub fn fit_rows(cols: usize, src_w: u32, src_h: u32) -> usize {
    if src_w == 0 || src_h == 0 {
        return 1;
    }
    let rows = (cols as f32 * src_h as f32 / src_w as f32 / CELL_ASPECT).round();
    (rows as usize).max(1)
}

/// Flatten to RGB over black, so transparent pixels read as dark.
pub fn flatten(img: &DynamicImage) -> RgbImage {
    if img.color().has_alpha() {
        let rgba = img.to_rgba8();
        RgbImage::from_fn(rgba.width(), rgba.height(), |x, y| {
            let p = rgba.get_pixel(x, y);
            let a = p[3] as u32;
            Rgb([
                (p[0] as u32 * a / 255) as u8,
                (p[1] as u32 * a / 255) as u8,
                (p[2] as u32 * a / 255) as u8,
            ])
        })
    } else {
        img.to_rgb8()
    }
}

/// Downscale to one sample per cell; each sample is the block average.
pub fn render(img: &DynamicImage, cols: usize, ramp: &Ramp) -> Grid {
    let cols = cols.max(1);
    let (src_w, src_h) = img.dimensions();
    let rows = fit_rows(cols, src_w, src_h);
    let small = image::imageops::resize(
        &flatten(img),
        cols as u32,
        rows as u32,
        image::imageops::FilterType::Triangle,
    );
    let cells = small
        .pixels()
        .map(|p| {
            let lum =
                (0.299 * p[0] as f32 + 0.587 * p[1] as f32 + 0.114 * p[2] as f32).round() as u8;
            Cell {
                ch: ramp.glyph(lum),
                rgb: [p[0], p[1], p[2]],
            }
        })
        .collect();
    Grid {
        width: cols,
        height: rows,
        cells,
    }
}

/// Build a grid from raw RGB at the already-decided cell size (video frames).
pub fn from_rgb(data: &[u8], cols: usize, rows: usize, ramp: &Ramp) -> Grid {
    let cells = data
        .as_chunks::<3>()
        .0
        .iter()
        .map(|p| {
            let lum =
                (0.299 * p[0] as f32 + 0.587 * p[1] as f32 + 0.114 * p[2] as f32).round() as u8;
            Cell {
                ch: ramp.glyph(lum),
                rgb: [p[0], p[1], p[2]],
            }
        })
        .collect();
    Grid {
        width: cols,
        height: rows,
        cells,
    }
}

pub fn write_plain<W: Write>(grid: &Grid, mut out: W) -> std::io::Result<()> {
    out.write_all(grid.to_plain().as_bytes())
}

/// Write ANSI when raw mode is off. `crlf` is for alternate-screen playback,
/// where the terminal does not translate `\n` into a carriage return.
pub fn write_ansi<W: Write>(grid: &Grid, mut out: W, crlf: bool) -> std::io::Result<()> {
    let nl = if crlf { "\r\n" } else { "\n" };
    let mut buf = String::with_capacity((grid.width * 20 + 8) * grid.height);
    for row in grid.rows() {
        let mut last = None;
        for cell in row {
            if last != Some(cell.rgb) {
                buf.push_str(&format!(
                    "\x1b[38;2;{};{};{}m",
                    cell.rgb[0], cell.rgb[1], cell.rgb[2]
                ));
                last = Some(cell.rgb);
            }
            buf.push(cell.ch);
        }
        buf.push_str("\x1b[0m");
        buf.push_str(nl);
    }
    out.write_all(buf.as_bytes())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rows_compensate_cell_aspect() {
        assert_eq!(fit_rows(100, 100, 100), 50);
        assert_eq!(fit_rows(100, 200, 100), 25);
    }

    #[test]
    fn rows_never_zero() {
        assert_eq!(fit_rows(1, 1000, 1), 1);
        assert_eq!(fit_rows(4, 0, 0), 1);
    }

    #[test]
    fn grid_shape_matches_request() {
        let img = DynamicImage::new_rgb8(40, 40);
        let grid = render(&img, 20, &Ramp::new(crate::ramp::DEFAULT_RAMP, false));
        assert_eq!(grid.width, 20);
        assert_eq!(grid.height, 10);
        assert_eq!(grid.cells.len(), 200);
    }

    #[test]
    fn plain_output_has_one_line_per_row() {
        let img = DynamicImage::new_rgb8(8, 8);
        let grid = render(&img, 8, &Ramp::new(crate::ramp::DEFAULT_RAMP, false));
        let text = grid.to_plain();
        assert_eq!(text.lines().count(), grid.height);
        assert!(text.lines().all(|l| l.chars().count() == grid.width));
    }

    #[test]
    fn ansi_crlf_for_raw_playback() {
        let img = DynamicImage::new_rgb8(2, 2);
        let grid = render(&img, 2, &Ramp::new(crate::ramp::DEFAULT_RAMP, false));
        let mut plain = Vec::new();
        write_ansi(&grid, &mut plain, false).unwrap();
        let mut raw = Vec::new();
        write_ansi(&grid, &mut raw, true).unwrap();
        assert!(String::from_utf8_lossy(&plain).contains('\n'));
        assert!(!String::from_utf8_lossy(&plain).contains("\r\n"));
        assert_eq!(
            String::from_utf8_lossy(&raw).matches("\r\n").count(),
            grid.height
        );
    }

    #[test]
    fn transparent_pixels_flatten_to_black() {
        let img = DynamicImage::new_rgba8(2, 2).into_rgba8();
        let img = DynamicImage::ImageRgba8(img);
        let flat = flatten(&img);
        assert_eq!(flat.get_pixel(0, 0), &Rgb([0, 0, 0]));
    }
}
