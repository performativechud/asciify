//! Glyph ramp: maps luminance to a character.

pub const DEFAULT_RAMP: &str = " .:-=+*#%@";

#[derive(Clone, Debug)]
pub struct Ramp {
    chars: Vec<char>,
    invert: bool,
}

impl Ramp {
    pub fn new(spec: &str, invert: bool) -> Self {
        let chars: Vec<char> = spec.chars().collect();
        let chars = if chars.is_empty() {
            DEFAULT_RAMP.chars().collect()
        } else {
            chars
        };
        Self { chars, invert }
    }

    pub fn levels(&self) -> usize {
        self.chars.len()
    }

    /// Luminance 0..=255 to a glyph. Dark input uses the first glyph of the
    /// ramp, unless inverted.
    pub fn glyph(&self, lum: u8) -> char {
        let last = self.levels() - 1;
        let idx = (lum as usize * last + 127) / 255;
        let idx = idx.min(last);
        if self.invert {
            self.chars[last - idx]
        } else {
            self.chars[idx]
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_has_ten_levels() {
        assert_eq!(Ramp::new(DEFAULT_RAMP, false).levels(), 10);
    }

    #[test]
    fn dark_maps_to_space() {
        let ramp = Ramp::new(DEFAULT_RAMP, false);
        assert_eq!(ramp.glyph(0), ' ');
        assert_eq!(ramp.glyph(255), '@');
    }

    #[test]
    fn invert_flips_ends() {
        let ramp = Ramp::new(DEFAULT_RAMP, true);
        assert_eq!(ramp.glyph(0), '@');
        assert_eq!(ramp.glyph(255), ' ');
    }

    #[test]
    fn empty_spec_falls_back_to_default() {
        assert_eq!(Ramp::new("", false).levels(), 10);
    }

    #[test]
    fn unicode_glyphs_count_as_one() {
        let ramp = Ramp::new("░▒▓█", false);
        assert_eq!(ramp.levels(), 4);
        assert_eq!(ramp.glyph(255), '█');
    }
}
