//! Personalization state: wallpaper, accent color, and glass transparency.
//!
//! Self-contained (core only, no crate dependencies) so the module can be
//! built and tested standalone with `rustc --edition 2021 --test` and can
//! also be included unchanged as a module of the `win32k` crate.
//!
//! Indexing rules:
//!
//! * `wallpaper` and `accent` are indices in `0..4` (see
//!   [`WALLPAPER_NAMES`] / [`ACCENT_COLORS`]). Setters wrap modulo 4, so
//!   any `usize` input is accepted and normalized; because the fields are
//!   public, the cycling methods also normalize defensively before
//!   stepping so an out-of-range field value can never panic or stick.
//! * `transparency` is a glass selector: `0` = off, `1` = low, `2` = high.
//!   Setters clamp to `2`; [`Settings::glass_alpha`] maps the selector to
//!   an alpha value (`0 -> 64`, `1 -> 150`, `2 -> 165`) and treats any
//!   out-of-range stored value as `2`.

/// Accent palette (`0x00RRGGBB`): blue, violet, red, green-ish —
/// Win11-style accent swatches in the order `Settings::accent` indexes.
pub const ACCENT_COLORS: [u32; 4] = [0x002F6FDE, 0x007B5EA7, 0x00D13438, 0x001B7A43];

/// Wallpaper names in the order `Settings::wallpaper` indexes them.
pub const WALLPAPER_NAMES: [&str; 4] = ["Midnight Ribbon", "Bloom Light", "Aurora", "Sunset"];

/// Personalization choices (wallpaper, accent, glass transparency).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Settings {
    /// Index into [`WALLPAPER_NAMES`], `0..4`.
    pub wallpaper: usize,
    /// Index into [`ACCENT_COLORS`], `0..4`.
    pub accent: usize,
    /// Glass selector: `0` = off, `1` = low, `2` = high.
    pub transparency: u8,
}

impl Settings {
    /// Default personalization: wallpaper 0 ("Midnight Ribbon"), accent 0
    /// (blue), transparency high (`2`).
    pub const fn new() -> Self {
        Self {
            wallpaper: 0,
            accent: 0,
            transparency: 2,
        }
    }

    /// Advance to the next wallpaper, wrapping `3 -> 0`, and return the
    /// new index.
    pub fn cycle_wallpaper(&mut self) -> usize {
        // Normalize first (fields are public and may hold any value):
        // `wallpaper % 4` is in `0..4`, so `+ 1` can never overflow.
        self.wallpaper = (self.wallpaper % 4 + 1) % 4;
        self.wallpaper
    }

    /// Set the wallpaper index, wrapping modulo 4 (`4 -> 0`, `5 -> 1`, …).
    pub fn set_wallpaper(&mut self, i: usize) {
        self.wallpaper = i % 4;
    }

    /// Advance to the next accent color, wrapping `3 -> 0`, and return
    /// the new index.
    pub fn cycle_accent(&mut self) -> usize {
        self.accent = (self.accent % 4 + 1) % 4;
        self.accent
    }

    /// Set the accent index, wrapping modulo 4 (`4 -> 0`, `5 -> 1`, …).
    pub fn set_accent(&mut self, i: usize) {
        self.accent = i % 4;
    }

    /// Set the glass transparency selector, clamped to `0..=2`
    /// (any value `> 2` becomes `2`, i.e. high).
    pub fn set_transparency(&mut self, v: u8) {
        self.transparency = if v > 2 { 2 } else { v };
    }

    /// Glass alpha for the current transparency selector:
    /// off (`0`) -> 64, low (`1`) -> 150, high (`2`) -> 165.
    /// An out-of-range stored selector (possible via the public field)
    /// behaves as high (`2` -> 165).
    pub fn glass_alpha(&self) -> u32 {
        match self.transparency {
            0 => 64,
            1 => 150,
            _ => 165,
        }
    }

    /// Accent color (`0x00RRGGBB`) for the current accent index;
    /// the index is normalized modulo 4 defensively.
    pub fn accent_color(&self) -> u32 {
        ACCENT_COLORS[self.accent % 4]
    }
}

impl Default for Settings {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn defaults() {
        let s = Settings::new();
        assert_eq!(s.wallpaper, 0);
        assert_eq!(s.accent, 0);
        assert_eq!(s.transparency, 2);
        assert_eq!(Settings::default(), s);
    }

    #[test]
    fn new_is_const_fn() {
        const S: Settings = Settings::new();
        assert_eq!(S.wallpaper, 0);
        assert_eq!(S.accent, 0);
        assert_eq!(S.transparency, 2);
        assert_eq!(S.glass_alpha(), 165);
    }

    #[test]
    fn cycle_wallpaper_wraps() {
        let mut s = Settings::new();
        assert_eq!(s.cycle_wallpaper(), 1);
        assert_eq!(s.cycle_wallpaper(), 2);
        assert_eq!(s.cycle_wallpaper(), 3);
        // Wrap 3 -> 0.
        assert_eq!(s.cycle_wallpaper(), 0);
        assert_eq!(s.wallpaper, 0);
    }

    #[test]
    fn cycle_accent_wraps() {
        let mut s = Settings::new();
        assert_eq!(s.cycle_accent(), 1);
        assert_eq!(s.cycle_accent(), 2);
        assert_eq!(s.cycle_accent(), 3);
        assert_eq!(s.cycle_accent(), 0);
        assert_eq!(s.accent, 0);
    }

    #[test]
    fn set_wallpaper_wraps_modulo_four() {
        let mut s = Settings::new();
        s.set_wallpaper(2);
        assert_eq!(s.wallpaper, 2);
        s.set_wallpaper(4);
        assert_eq!(s.wallpaper, 0);
        s.set_wallpaper(5);
        assert_eq!(s.wallpaper, 1);
        s.set_wallpaper(9);
        assert_eq!(s.wallpaper, 1);
        s.set_wallpaper(usize::MAX);
        assert_eq!(s.wallpaper, 3);
    }

    #[test]
    fn set_accent_wraps_modulo_four() {
        let mut s = Settings::new();
        s.set_accent(3);
        assert_eq!(s.accent, 3);
        s.set_accent(4);
        assert_eq!(s.accent, 0);
        s.set_accent(7);
        assert_eq!(s.accent, 3);
    }

    #[test]
    fn cycle_normalizes_out_of_range_field() {
        // Fields are public; a stale/corrupt value must not stick or panic.
        let mut s = Settings {
            wallpaper: 7,
            accent: 6,
            transparency: 2,
        };
        assert_eq!(s.cycle_wallpaper(), 0); // (7 % 4 + 1) % 4 == 0
        assert_eq!(s.cycle_accent(), 3); // (6 % 4 + 1) % 4 == 3
        assert_eq!(s.accent_color(), 0x001B7A43);
    }

    #[test]
    fn transparency_clamps_above_two() {
        let mut s = Settings::new();
        s.set_transparency(0);
        assert_eq!(s.transparency, 0);
        s.set_transparency(1);
        assert_eq!(s.transparency, 1);
        s.set_transparency(2);
        assert_eq!(s.transparency, 2);
        s.set_transparency(3);
        assert_eq!(s.transparency, 2);
        s.set_transparency(u8::MAX);
        assert_eq!(s.transparency, 2);
    }

    #[test]
    fn glass_alpha_mapping() {
        let mut s = Settings::new();
        s.set_transparency(0);
        assert_eq!(s.glass_alpha(), 64);
        s.set_transparency(1);
        assert_eq!(s.glass_alpha(), 150);
        s.set_transparency(2);
        assert_eq!(s.glass_alpha(), 165);
        // Out-of-range stored selector behaves as high.
        s.transparency = 255;
        assert_eq!(s.glass_alpha(), 165);
    }

    #[test]
    fn constants_exact() {
        assert_eq!(
            ACCENT_COLORS,
            [0x002F6FDE, 0x007B5EA7, 0x00D13438, 0x001B7A43]
        );
        assert_eq!(
            WALLPAPER_NAMES,
            ["Midnight Ribbon", "Bloom Light", "Aurora", "Sunset"]
        );
        // Every index 0..4 names a distinct wallpaper and accent.
        for i in 0..4 {
            for j in (i + 1)..4 {
                assert_ne!(WALLPAPER_NAMES[i], WALLPAPER_NAMES[j]);
                assert_ne!(ACCENT_COLORS[i], ACCENT_COLORS[j]);
            }
        }
    }

    #[test]
    fn accent_color_tracks_index() {
        let mut s = Settings::new();
        for (i, &color) in ACCENT_COLORS.iter().enumerate() {
            s.set_accent(i);
            assert_eq!(s.accent_color(), color);
        }
    }
}
