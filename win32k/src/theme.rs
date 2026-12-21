//! Windows 11 dark-theme palette and geometry constants.
//!
//! Colors are `0x00RRGGBB` `u32` values (top byte unused), matching the
//! framebuffer/GDI color convention used throughout `win32k` and the
//! kernel.
//!
//! Some values intentionally alias one another where the design uses the
//! same swatch for two roles:
//!
//! * `ACCENT == SELECTION`
//! * `ACCENT_DEEP == TITLE_FOCUSED`
//! * `TEXT_ON_ACCENT == TITLE_FG_FOCUSED == BORDER_FOCUSED`
//! * `CARD_HOVER == SELECTION_UNFOCUSED`

// -- Wallpaper gradient stops (top -> bottom) --------------------------------

/// Wallpaper gradient top stop.
pub const WALL_TOP: u32 = 0x001E3F63;
/// Wallpaper gradient middle stop.
pub const WALL_MID: u32 = 0x003A6EA5;
/// Wallpaper gradient bottom stop.
pub const WALL_BOT: u32 = 0x00497FB8;

// -- Glass / surface ----------------------------------------------------------

/// Glass panel background.
pub const GLASS_PANEL: u32 = 0x00202E3D;
/// Glass panel border.
pub const GLASS_BORDER: u32 = 0x0046586E;
/// Dark surface (taskbar / menus).
pub const SURFACE_DARK: u32 = 0x001C2733;
/// Card background.
pub const CARD: u32 = 0x002A3442;
/// Card background on hover (same swatch as `SELECTION_UNFOCUSED`).
pub const CARD_HOVER: u32 = 0x0035465E;
/// Focused selection highlight (same swatch as `ACCENT`).
pub const SELECTION: u32 = 0x002F6FDE;
/// Selection highlight when unfocused (same swatch as `CARD_HOVER`).
pub const SELECTION_UNFOCUSED: u32 = 0x0035465E;

// -- Text ---------------------------------------------------------------------

/// Primary text on dark surfaces.
pub const TEXT_PRIMARY: u32 = 0x00E6EDF3;
/// Secondary text on dark surfaces.
pub const TEXT_SECONDARY: u32 = 0x008FA3B8;
/// Muted text on dark surfaces.
pub const TEXT_MUTED: u32 = 0x0062707F;
/// Faint text / placeholders on dark surfaces.
pub const TEXT_FAINT: u32 = 0x00808A94;
/// Text drawn on the accent color (same swatch as `TITLE_FG_FOCUSED`
/// and `BORDER_FOCUSED`).
pub const TEXT_ON_ACCENT: u32 = 0x00FFFFFF;
/// Text drawn on the paper client (`CLIENT_PAPER`).
pub const TEXT_ON_PAPER: u32 = 0x00222222;

// -- Accent / status ----------------------------------------------------------

/// Primary accent (same swatch as `SELECTION`).
pub const ACCENT: u32 = 0x002F6FDE;
/// Deep accent (same swatch as `TITLE_FOCUSED`).
pub const ACCENT_DEEP: u32 = 0x001F4E9E;
/// Deeper accent shading.
pub const ACCENT_DEEPER: u32 = 0x00143A75;
/// "OK" / success green.
pub const OK_GREEN: u32 = 0x007FD37F;
/// Warning amber.
pub const WARN_AMBER: u32 = 0x00FFC857;
/// Drop-shadow color.
pub const SHADOW: u32 = 0x00121A26;

// -- Window clients -----------------------------------------------------------

/// Terminal client background.
pub const CLIENT_TERMINAL: u32 = 0x000B0F14;
/// Dark application client background.
pub const CLIENT_DARK: u32 = 0x00232D3A;
/// Paper (light document) client background.
pub const CLIENT_PAPER: u32 = 0x00F5F1E6;
/// Focused title-bar background (same swatch as `ACCENT_DEEP`).
pub const TITLE_FOCUSED: u32 = 0x001F4E9E;
/// Unfocused title-bar background.
pub const TITLE_UNFOCUSED: u32 = 0x003A4656;
/// Focused title text (same swatch as `TEXT_ON_ACCENT` and
/// `BORDER_FOCUSED`).
pub const TITLE_FG_FOCUSED: u32 = 0x00FFFFFF;
/// Unfocused title text.
pub const TITLE_FG_UNFOCUSED: u32 = 0x00C7D3DE;
/// Focused window border (same swatch as `TEXT_ON_ACCENT` and
/// `TITLE_FG_FOCUSED`).
pub const BORDER_FOCUSED: u32 = 0x00FFFFFF;
/// Unfocused window border.
pub const BORDER_UNFOCUSED: u32 = 0x00536273;

// -- Geometry -----------------------------------------------------------------

/// Corner radius for windows.
pub const CORNER_RADIUS: i32 = 8;
/// Corner radius for small tiles / buttons.
pub const CORNER_RADIUS_SMALL: i32 = 4;
/// Elevation (drop-shadow) horizontal offset.
pub const ELEVATION_DX: i32 = 6;
/// Elevation (drop-shadow) vertical offset.
pub const ELEVATION_DY: i32 = 8;
/// Taskbar height in pixels.
///
/// Intentionally duplicating the kernel's private `TASKBAR_H` const
/// (`kernel/src/main.rs`) so `win32k` layout code and kernel shell
/// layout stays in agreement without a kernel -> theme dependency at
/// the const level. Keep the two values in sync (both 36).
pub const TASKBAR_H: i32 = 36;
/// Start-menu width in pixels (mirrors the kernel's `MENU_W`).
pub const MENU_W: i32 = 340;
/// Start-menu height in pixels (mirrors the kernel's `MENU_H`).
pub const MENU_H: i32 = 264;

// -- Color helpers ------------------------------------------------------------

/// Per-channel linear interpolation between two `0x00RRGGBB` colors.
///
/// `num / den` is the fraction along `a -> b`: `0` yields `a`, `den`
/// yields `b`. `num` is clamped to `0..=den`. If `den <= 0`, `a` is
/// returned unchanged. Channel arithmetic is integer (`i32`) with
/// truncation toward zero, and each result channel is clamped to
/// `0..=255`.
pub const fn lerp_color(a: u32, b: u32, num: i32, den: i32) -> u32 {
    if den <= 0 {
        return a;
    }
    let n = if num < 0 {
        0
    } else if num > den {
        den
    } else {
        num
    };
    let mut result: u32 = 0;
    let mut i: i32 = 0;
    while i < 3 {
        let shift = (16 - i * 8) as u32;
        let ac = ((a >> shift) & 0xFF) as i32;
        let bc = ((b >> shift) & 0xFF) as i32;
        let mut v = ac + (bc - ac) * n / den;
        if v < 0 {
            v = 0;
        } else if v > 255 {
            v = 255;
        }
        result |= (v as u32) << shift;
        i += 1;
    }
    result
}

/// Shade a `0x00RRGGBB` color: `pct > 0` mixes toward white,
/// `pct < 0` toward black (percent, clamped to ±100). `shade(c, 100)`
/// is white (`0x00FFFFFF`) and `shade(c, -100)` is black (`0`).
///
/// This intentionally duplicates the private `shade` helper in
/// `fb` (`win32k/src/fb.rs`) as a public API for kernel use
/// (`win32k::theme::shade`); keep the formulas in sync if the `fb`
/// one changes.
pub const fn shade(c: u32, pct: i32) -> u32 {
    let p = if pct < -100 {
        -100
    } else if pct > 100 {
        100
    } else {
        pct
    };
    let mut result: u32 = 0;
    let mut i: i32 = 0;
    while i < 3 {
        let shift = (16 - i * 8) as u32;
        let v = ((c >> shift) & 0xFF) as i32;
        let mixed = if p >= 0 {
            v + (255 - v) * p / 100
        } else {
            v * (100 + p) / 100
        };
        result |= (mixed as u32) << shift;
        i += 1;
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn palette_representative_sample_pairwise_distinct() {
        // One entry per distinct swatch, spanning every group. Known
        // intentional aliases (see module docs) are excluded here and
        // asserted separately in `palette_intentional_aliases_equal`.
        let colors: [u32; 26] = [
            WALL_TOP,
            WALL_MID,
            WALL_BOT,
            GLASS_PANEL,
            GLASS_BORDER,
            SURFACE_DARK,
            CARD,
            CARD_HOVER,
            SELECTION,
            TEXT_PRIMARY,
            TEXT_SECONDARY,
            TEXT_MUTED,
            TEXT_FAINT,
            TEXT_ON_PAPER,
            ACCENT_DEEP,
            ACCENT_DEEPER,
            OK_GREEN,
            WARN_AMBER,
            SHADOW,
            CLIENT_TERMINAL,
            CLIENT_DARK,
            CLIENT_PAPER,
            TITLE_UNFOCUSED,
            TITLE_FG_UNFOCUSED,
            BORDER_UNFOCUSED,
            TEXT_ON_ACCENT,
        ];
        let mut i = 0;
        while i < colors.len() {
            let mut j = i + 1;
            while j < colors.len() {
                assert_ne!(
                    colors[i], colors[j],
                    "palette colors[{i}] and [{j}] must differ"
                );
                j += 1;
            }
            i += 1;
        }
    }

    #[test]
    fn palette_intentional_aliases_equal() {
        assert_eq!(ACCENT, SELECTION);
        assert_eq!(ACCENT_DEEP, TITLE_FOCUSED);
        assert_eq!(TEXT_ON_ACCENT, TITLE_FG_FOCUSED);
        assert_eq!(TEXT_ON_ACCENT, BORDER_FOCUSED);
        assert_eq!(TITLE_FG_FOCUSED, BORDER_FOCUSED);
        assert_eq!(CARD_HOVER, SELECTION_UNFOCUSED);
    }

    #[test]
    fn palette_exact_values_spot_check() {
        assert_eq!(WALL_TOP, 0x001E3F63);
        assert_eq!(WALL_MID, 0x003A6EA5);
        assert_eq!(WALL_BOT, 0x00497FB8);
        assert_eq!(GLASS_PANEL, 0x00202E3D);
        assert_eq!(SURFACE_DARK, 0x001C2733);
        assert_eq!(TEXT_PRIMARY, 0x00E6EDF3);
        assert_eq!(TEXT_FAINT, 0x00808A94);
        assert_eq!(ACCENT, 0x002F6FDE);
        assert_eq!(ACCENT_DEEPER, 0x00143A75);
        assert_eq!(SHADOW, 0x00121A26);
        assert_eq!(CLIENT_TERMINAL, 0x000B0F14);
        assert_eq!(CLIENT_PAPER, 0x00F5F1E6);
        assert_eq!(BORDER_UNFOCUSED, 0x00536273);
    }

    #[test]
    fn geometry_values() {
        assert_eq!(CORNER_RADIUS, 8);
        assert_eq!(CORNER_RADIUS_SMALL, 4);
        assert_eq!(ELEVATION_DX, 6);
        assert_eq!(ELEVATION_DY, 8);
        assert_eq!(TASKBAR_H, 36);
        assert_eq!(MENU_W, 340);
        assert_eq!(MENU_H, 264);
    }

    #[test]
    fn lerp_endpoints_exact() {
        let a = 0x001E3F63;
        let b = 0x00497FB8;
        assert_eq!(lerp_color(a, b, 0, 100), a);
        assert_eq!(lerp_color(a, b, 100, 100), b);
        assert_eq!(lerp_color(a, b, 1, 1), b);
        assert_eq!(lerp_color(0x00000000, 0x00FFFFFF, 0, 2), 0x00000000);
        assert_eq!(lerp_color(0x00000000, 0x00FFFFFF, 2, 2), 0x00FFFFFF);
    }

    #[test]
    fn lerp_midpoint_exact() {
        // 255 * 1/2 = 127 (integer truncation) per channel.
        assert_eq!(lerp_color(0x00000000, 0x00FFFFFF, 1, 2), 0x007F7F7F);
        // R: 30 + (73-30)/2 = 51 (0x33), G: 63 + (127-63)/2 = 95 (0x5F),
        // B: 99 + (184-99)/2 = 141 (0x8D, truncated).
        assert_eq!(lerp_color(WALL_TOP, WALL_BOT, 1, 2), 0x00335F8D);
        // Quarter: 255/4 truncation => 63 per channel.
        assert_eq!(lerp_color(0x00000000, 0x00FFFFFF, 1, 4), 0x003F3F3F);
    }

    #[test]
    fn lerp_nonpositive_den_returns_a() {
        let a = 0x002A3442;
        let b = 0x00FFFFFF;
        assert_eq!(lerp_color(a, b, 0, 0), a);
        assert_eq!(lerp_color(a, b, 1, 0), a);
        assert_eq!(lerp_color(a, b, 1, -3), a);
        assert_eq!(lerp_color(a, b, 100, -100), a);
    }

    #[test]
    fn lerp_clamps_num_to_den_range() {
        let a = 0x001E3F63;
        let b = 0x00497FB8;
        // num > den clamps to b.
        assert_eq!(lerp_color(a, b, 101, 100), b);
        assert_eq!(lerp_color(a, b, 1000, 7), b);
        // num < 0 clamps to a.
        assert_eq!(lerp_color(a, b, -1, 100), a);
        assert_eq!(lerp_color(a, b, -1000, 7), a);
    }

    #[test]
    fn shade_extremes_are_white_and_black() {
        let c = 0x002A3442;
        assert_eq!(shade(c, 100), 0x00FFFFFF);
        assert_eq!(shade(c, -100), 0x00000000);
        assert_eq!(shade(0x00000000, 100), 0x00FFFFFF);
        assert_eq!(shade(0x00FFFFFF, -100), 0x00000000);
        // pct is clamped to ±100.
        assert_eq!(shade(c, 200), 0x00FFFFFF);
        assert_eq!(shade(c, -200), 0x00000000);
    }

    #[test]
    fn shade_zero_and_midpoints_exact() {
        let c = 0x002A3442;
        assert_eq!(shade(c, 0), c);
        // 0 + 255*50/100 = 127 per channel.
        assert_eq!(shade(0x00000000, 50), 0x007F7F7F);
        // 255*50/100 = 127 per channel.
        assert_eq!(shade(0x00FFFFFF, -50), 0x007F7F7F);
        // 128 + (255-128)*50/100 = 128 + 63 = 191 (0xBF).
        assert_eq!(shade(0x00808080, 50), 0x00BFBFBF);
        // 128*50/100 = 64 (0x40).
        assert_eq!(shade(0x00808080, -50), 0x00404040);
    }
}
