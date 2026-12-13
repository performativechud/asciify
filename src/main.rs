//! asciify: turn images and videos into ASCII art.

mod cli;
mod ramp;
mod render;
mod tui;
mod video;

use anyhow::Result;
use clap::Parser;
use std::path::PathBuf;

use crate::ramp::{Ramp, DEFAULT_RAMP};

#[derive(Parser, Debug)]
#[command(
    name = "asciify",
    version,
    about = "Render an image or video as ASCII art. No file opens the TUI."
)]
struct Args {
    /// Image or video to render.
    file: Option<PathBuf>,

    /// Use colors (24-bit ANSI).
    #[arg(short = 'c', long = "color", conflicts_with = "no_color")]
    color: bool,

    /// Do not use colors.
    #[arg(short = 'n', long = "no-color", conflicts_with = "color")]
    no_color: bool,

    /// Output width in columns (default: terminal width).
    #[arg(short = 'w', long)]
    width: Option<usize>,

    /// Glyph ramp, dark to light.
    #[arg(short = 'r', long, default_value = DEFAULT_RAMP)]
    ramp: String,

    /// Invert the ramp for light terminals.
    #[arg(short = 'i', long)]
    invert: bool,

    /// Playback frames per second (default: source rate, max 30).
    #[arg(short = 'f', long)]
    fps: Option<f32>,

    /// Loop video playback.
    #[arg(short = 'l', long = "loop")]
    looping: bool,
}

/// clap shorts are one character; accept `-nc` the way it was asked for.
fn normalize(argv: Vec<String>) -> Vec<String> {
    argv.into_iter()
        .map(|arg| {
            if arg == "-nc" {
                "--no-color".to_string()
            } else {
                arg
            }
        })
        .collect()
}

fn main() -> Result<()> {
    let args = Args::parse_from(normalize(std::env::args().collect()));

    match args.file {
        None => {
            let term = ratatui::init();
            let result = tui::App::new(None).run(term);
            ratatui::restore();
            result
        }
        Some(path) => {
            let colors = if args.color {
                Some(true)
            } else if args.no_color {
                Some(false)
            } else {
                None
            };
            let opts = cli::Options {
                colors: cli::resolve_colors(colors)?,
                width: args.width,
                ramp: Ramp::new(&args.ramp, args.invert),
                fps: args.fps,
                looping: args.looping,
            };
            cli::run(&path, &opts)
        }
    }
}
