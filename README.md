# asciify

Turn images and videos into ASCII art in your terminal.

![asciify TUI demo](assets/tui.gif)

```
asciify cat.png
```

## Install

```bash
cargo install asciify-cli   # installs the `asciify` binary
```

Or build from source:

```bash
cargo install --path .
```

Video needs `ffmpeg` and `ffprobe` on PATH.

## CLI

![asciify CLI demo](assets/cli.gif)

```bash
asciify <FILE>              # prompts "Allow colors? [y/N]" when run in a terminal
asciify <FILE> -c           # colors on, no prompt
asciify <FILE> -nc          # colors off, no prompt
asciify <FILE> -w 100       # output width in columns (default: terminal width)
asciify <FILE> -r " .:-=+*#%@"  # glyph ramp, dark to light
asciify <FILE> -i           # invert ramp for light terminals
asciify <FILE> -f 15 -l     # video: fps and loop
asciify                     # open the TUI
```

Non-terminal stdout defaults to no colors, so pipes stay clean:

```bash
asciify cat.png -nc > cat.txt
```

## TUI

`asciify` with no file opens a picker. Type or paste a path, autocomplete
matches as you type (`tab` completes, `enter` loads). Once loaded:

| key | action |
| --- | --- |
| `c` / `y` / `n` | colors on / on / off |
| `r` | invert ramp |
| `[` `]` | narrower / wider |
| `↑` `↓` `pgup` `pgdn` `home` | scroll preview |
| `p` | play video (in the alternate screen) |
| `f` | cycle playback fps (source → 15 → 24 → 30) |
| `esc` | back to picker |
| `q` | quit |

## Formats

Still images: PNG, JPEG, GIF (first frame), WebP, BMP, TIFF, and anything
else `image` decodes. Videos and animated GIF: MP4, MKV, MOV, WebM, AVI, GIF,
and anything `ffmpeg` decodes.

Width comes from the terminal; height follows the source aspect ratio, with
a 2:1 cell correction so circles stay round.
