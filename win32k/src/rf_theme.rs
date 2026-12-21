//! RustyFiles 1:1 Obsidian Glass design tokens, palette, and layout constants.
//!
//! Directly modeled on `rustyfiles-main/crates/rf-app/src/theme.rs`,
//! `liquid.rs`, and `dock/look.rs` for `#![no_std]` kernel rendering.

/// Exact RustyFiles accent swatches (`0x00RRGGBB`):
/// 0 = RustyFiles Lavender (Pics 2, 3, 5), 1 = RustyFiles Ember Orange (Pic 4),
/// 2 = Fluent Sky Cyan, 3 = Emerald Mint.
pub const RF_ACCENTS: [u32; 4] = [0x00B8_8CFF, 0x00FF_6B1A, 0x0060_CDFF, 0x0034_D399];

pub const RF_ACCENT_NAMES: [&str; 4] = ["Lavender", "Ferry Orange", "Sky Cyan", "Emerald"];

pub const RF_WALLPAPER_NAMES: [&str; 4] = [
    "Obsidian Silk",
    "Midnight Silk",
    "Ember Silk",
    "Silver Mist",
];

/// Tag colors matching Pic 3's sidebar Tags section (single-column angled tags).
pub const RF_TAG_ITEMS: [(&str, u32); 7] = [
    ("Red", 0x00FF_453A),
    ("Orange", 0x00FF_9F0A),
    ("Yellow", 0x00FF_D60A),
    ("Green", 0x0030_D158),
    ("Blue", 0x000A_84FF),
    ("Purple", 0x00BF_5AF2),
    ("Gray", 0x008E_8E93),
];

/// Core obsidian glass palette (all RGB `0x00RRGGBB` + separate 0..=255 alphas).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct RfPalette {
    /// Base window dark glass tint (`#101013` over blurred silk wallpaper).
    pub window_tint: u32,
    /// Window glass opacity (0..=255; ~208 = 81% gives rich obsidian glass while letting silk folds gleam through).
    pub window_alpha: u8,
    /// Content pane dark veil (`#0B0B0D` @ ~112 over window glass).
    pub content_tint: u32,
    pub content_alpha: u8,
    /// Elevated popup/card tint (`#141417` @ ~222 for Start, Search, Control Center, Toasts).
    pub popup_tint: u32,
    pub popup_alpha: u8,
    /// Floating dock tint (`#161619` @ ~196 matching `dock/look.rs` 0x1C1C1E @ 0.72).
    pub dock_tint: u32,
    pub dock_alpha: u8,
    /// Setting card surface fill (white wash alpha over window/page).
    pub card_fill_alpha: u8,
    /// Border hairline alpha (white @ ~22/255 = 8.6%).
    pub border_alpha: u8,
    /// Subtle divider hairline alpha (white @ ~16/255 = 6.3%).
    pub divider_alpha: u8,
    /// Hover surface wash alpha (white @ ~16/255 = 6%).
    pub hover_alpha: u8,
    /// Selected row surface wash alpha (white @ ~22/255 = 8.5%).
    pub selection_alpha: u8,
    /// Active tab fill alpha (white @ ~18/255 = 7%).
    pub tab_active_alpha: u8,
    /// Primary crisp white text (~94% white).
    pub text: u32,
    /// Secondary muted text (~68% white).
    pub text_secondary: u32,
    /// Tertiary subtle metadata text (~45% white).
    pub text_tertiary: u32,
    /// User-selected accent color (sidebar icons, toggles, sliders, active pills).
    pub accent: u32,
    /// Secondary Ferry-style vivid orange highlight (Pic 4 action button / progress bar).
    pub ferry_orange: u32,
    /// Danger red (window close hover, destructive actions).
    pub danger: u32,
    /// Success green.
    pub ok_green: u32,
}

impl RfPalette {
    pub const fn obsidian(accent_idx: usize, transparency: u8) -> Self {
        let accent = RF_ACCENTS[accent_idx % RF_ACCENTS.len()];
        // transparency: 0 = Solid/Matte, 1 = Subtle Glass, 2 = Full RustyFiles Obsidian Glass
        let (window_alpha, popup_alpha, dock_alpha) = match transparency {
            0 => (248, 250, 245),
            1 => (224, 232, 214),
            _ => (198, 218, 186),
        };
        Self {
            window_tint: 0x000C_0C0D,
            window_alpha,
            content_tint: 0x0008_0809,
            content_alpha: 112,
            popup_tint: 0x0010_1012,
            popup_alpha,
            dock_tint: 0x0014_1416,
            dock_alpha,
            card_fill_alpha: 11,
            border_alpha: 26,
            divider_alpha: 18,
            hover_alpha: 16,
            selection_alpha: 24,
            tab_active_alpha: 19,
            text: 0x00F3_F3F5,
            text_secondary: 0x00A4_A6AE,
            text_tertiary: 0x006E_7079,
            accent,
            ferry_orange: 0x00FF_6B1A,
            danger: 0x00C4_2B1C,
            ok_green: 0x0030_D158,
        }
    }
}

/// Geometry constants directly matching `rustyfiles-main/crates/rf-app/src/theme.rs`
/// & `workspace.rs` & `liquid.rs`.
pub const WIN_RADIUS: i32 = 12;
pub const CARD_RADIUS: i32 = 10;
pub const RADIUS: i32 = 8;
pub const RADIUS_SM: i32 = 6;

pub const RF_TITLEBAR_H: i32 = 40;
pub const RF_NAVBAR_H: i32 = 46;
pub const RF_CMDBAR_H: i32 = 42;
pub const RF_COLHDR_H: i32 = 30;
pub const RF_ROW_H: i32 = 32;
pub const RF_STATUS_H: i32 = 34;
pub const RF_SIDEBAR_W: i32 = 196;
pub const RF_DETAILS_W: i32 = 248;

/// Liquid switch geometry (`liquid.rs`: 46x22 capsule track).
pub const SW_W: i32 = 44;
pub const SW_H: i32 = 22;

/// Floating dock geometry (`dock/look.rs` & Pic 5 — Dock & Tray aligned flush at bottom).
pub const DOCK_H: i32 = 46;
pub const DOCK_BOTTOM_MARGIN: i32 = 10;
pub const DOCK_RADIUS: i32 = 13;
pub const TRAY_H: i32 = 44;
