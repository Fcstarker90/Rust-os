//! 1:1 RustyFiles File Explorer renderer & hit-test geometry (Pics 2 & 3).
//!
//! Renders the complete RustyFiles File Explorer window over an obsidian
//! frosted-glass surface:
//! - 40px Titlebar: sidebar toggle, rounded active tab pill with icon + close x,
//!   circular '+' new-tab button, minimalist thin-stroke min/max/close controls.
//! - 46px Nav row: standalone Back/Fwd/Up/Refresh buttons, full-pill rounded
//!   Omnibar (`Home > C: > Folder >` + divider + command/search icons), right sliders.
//! - Transparent Left Sidebar (196px): Home, Pinned (with liquid glass pill lens
//!   on active item), Drives (with colored storage progress bars), Tags (colored
//!   ring dots), Recycle Bin, bottom-pinned Settings.
//! - Content-only 42px Command Bar: `+ New v`, monochrome Lucide icon tools
//!   (Cut/Copy/Paste/Rename/Share/Delete/Props/...), right Filter/Sort/View/Details.
//! - Both List View (Pic 2) and Rounded Thumbnail Grid View (Pic 3).
//! - Collapsible Right Details Pane (Pic 3) with rounded top preview card,
//!   2-column metadata table, and outlined `Calculate hash (MD5, SHA...)` button.
//! - Clean 28px bottom status bar.

use crate::explorer::{ExplorerEntry, ExplorerState};
use crate::fb::PixelSink;
use crate::gdi::ClipRect;
use crate::rf_gfx::{
    blend_rect, draw_file_icon, draw_hdivider, draw_middot, draw_mono_icon, draw_mono_icon_scaled,
    draw_text_aa_clipped, draw_text_ellipsis, draw_text_vcenter, draw_vdivider,
    fill_glass_pill_lens, fill_glass_surface, fill_rounded_rect_blend, format_size_human,
    stroke_rounded_rect_blend,
};
use crate::rf_icons::{file_icon_for_name, file_type_label, FileIcon, MonoIcon};
use crate::rf_theme::{
    RfPalette, RADIUS, RADIUS_SM, RF_CMDBAR_H, RF_COLHDR_H, RF_DETAILS_W, RF_NAVBAR_H, RF_ROW_H,
    RF_SIDEBAR_W, RF_STATUS_H, RF_TAG_ITEMS, RF_TITLEBAR_H, WIN_RADIUS,
};
use crate::rf_wallpaper::gallery_thumb_pixel;

pub const VIEW_LIST: u8 = 0;
pub const VIEW_GRID: u8 = 1;

/// Extended UI state for the 1:1 RustyFiles Explorer window.
#[derive(Clone, Copy, Debug)]
pub struct RfExplorerUi {
    pub view_mode: u8,
    pub sidebar_open: bool,
    pub details_open: bool,
    pub sidebar_sel: usize,
    pub tab_count: usize,
    pub active_tab: usize,
    pub search_active: bool,
    pub sort_asc: bool,
    pub hash_buf: [u8; 20],
    pub hash_len: usize,
}

impl RfExplorerUi {
    pub const fn new() -> Self {
        Self {
            view_mode: VIEW_LIST,
            sidebar_open: true,
            details_open: false,
            sidebar_sel: 1, // Pinned -> Projects / Quick Access
            tab_count: 1,
            active_tab: 0,
            search_active: false,
            sort_asc: true,
            hash_buf: [0; 20],
            hash_len: 0,
        }
    }

    pub fn clear_hash(&mut self) {
        self.hash_len = 0;
    }

    /// Compute a deterministic 64-bit FNV-1a hex fingerprint for the Details Pane hash button.
    pub fn compute_hash(&mut self, name: &[u8], size: u32, preview_bytes: &[u8]) {
        let mut h: u64 = 0xcbf2_9ce4_8422_2325;
        for &b in name.iter().chain(preview_bytes.iter()) {
            h ^= b as u64;
            h = h.wrapping_mul(0x0100_0000_01b3);
        }
        h ^= size as u64;
        h = h.wrapping_mul(0x0100_0000_01b3);
        const HEX: &[u8; 16] = b"0123456789abcdef";
        for i in 0..16 {
            self.hash_buf[i] = HEX[((h >> (60 - i * 4)) & 0xF) as usize];
        }
        self.hash_len = 16;
    }
}

impl Default for RfExplorerUi {
    fn default() -> Self {
        Self::new()
    }
}

/// Optional decoded BMP preview buffer passed from the kernel.
pub struct BmpPreview<'a> {
    pub pixels: &'a [u32],
    pub width: usize,
    pub height: usize,
}

/// Text preview lines (from FAT32 file contents) for `.TXT` / text files.
pub struct ExplorerRenderData<'a> {
    pub state: &'a ExplorerState,
    pub ui: &'a RfExplorerUi,
    pub filtered: &'a [usize],
    pub first_visible: usize,
    pub focused: bool,
    pub on_ram: bool,
    pub caption_hover: i32,
    pub bmp: Option<BmpPreview<'a>>,
    pub text_lines: &'a [[u8; 32]],
    pub text_lens: &'a [usize],
    pub text_count: usize,
    /// When true, renders the vibrant Wallpapers gallery preview cards (Pic 3!).
    pub wallpapers_mode: bool,
    /// Drag fast-path: flat-tint glass instead of blur-sampled surface
    /// (set only for the window being dragged; full quality resumes
    /// on release via a full repaint).
    pub fast_glass: bool,
}

// ---------------------------------------------------------------------------
// Shared Exact Layout Geometry (used by both draw and mouse hit-testing)
// ---------------------------------------------------------------------------

pub fn sidebar_toggle_rect(win: ClipRect) -> ClipRect {
    ClipRect {
        x: win.x + 12,
        y: win.y + 6,
        w: 28,
        h: 28,
    }
}

pub fn tab_rect(win: ClipRect, idx: usize) -> ClipRect {
    ClipRect {
        x: win.x + 48 + idx as i32 * 184,
        y: win.y + 6,
        w: 178,
        h: 28,
    }
}

pub fn tab_close_rect(win: ClipRect, idx: usize) -> ClipRect {
    let t = tab_rect(win, idx);
    ClipRect {
        x: t.x + t.w - 24,
        y: t.y + 5,
        w: 18,
        h: 18,
    }
}

pub fn new_tab_rect(win: ClipRect, tab_count: usize) -> ClipRect {
    let last = tab_rect(win, tab_count.saturating_sub(1));
    ClipRect {
        x: last.x + last.w + 8,
        y: win.y + 6,
        w: 28,
        h: 28,
    }
}

/// Minimalist thin-stroke window caption buttons: 0=min, 1=max, 2=close.
pub fn rf_caption_btn_rect(win: ClipRect, kind: usize) -> ClipRect {
    let bw = 42;
    let bh = 32;
    let right = win.x + win.w - 4;
    let x = match kind {
        2 => right - bw,
        1 => right - bw * 2,
        _ => right - bw * 3,
    };
    ClipRect {
        x,
        y: win.y + 4,
        w: bw,
        h: bh,
    }
}

pub fn nav_btn_rect(win: ClipRect, idx: usize) -> ClipRect {
    ClipRect {
        x: win.x + 12 + idx as i32 * 32,
        y: win.y + RF_TITLEBAR_H + 9,
        w: 28,
        h: 28,
    }
}

pub fn omnibar_rect(win: ClipRect) -> ClipRect {
    let x = win.x + 148;
    let w = (win.w - 148 - 48).max(80);
    ClipRect {
        x,
        y: win.y + RF_TITLEBAR_H + 6,
        w,
        h: 34,
    }
}

pub fn omni_search_rect(win: ClipRect) -> ClipRect {
    let ob = omnibar_rect(win);
    ClipRect {
        x: ob.x + ob.w - 32,
        y: ob.y + 4,
        w: 26,
        h: 26,
    }
}

pub fn omni_cmd_rect(win: ClipRect) -> ClipRect {
    let ob = omnibar_rect(win);
    ClipRect {
        x: ob.x + ob.w - 60,
        y: ob.y + 4,
        w: 26,
        h: 26,
    }
}

pub fn sidebar_pane_rect(win: ClipRect, sidebar_open: bool) -> ClipRect {
    let y = win.y + RF_TITLEBAR_H + RF_NAVBAR_H;
    let h = (win.y + win.h - y).max(0);
    let w = if sidebar_open && win.w >= 460 {
        RF_SIDEBAR_W.min(win.w / 3)
    } else {
        0
    };
    ClipRect { x: win.x, y, w, h }
}

pub fn content_column_rect(win: ClipRect, sidebar_open: bool) -> ClipRect {
    let sb = sidebar_pane_rect(win, sidebar_open);
    let x = sb.x + sb.w;
    ClipRect {
        x,
        y: sb.y,
        w: (win.x + win.w - x).max(0),
        h: sb.h,
    }
}

pub fn cmdbar_rect(win: ClipRect, sidebar_open: bool) -> ClipRect {
    let cc = content_column_rect(win, sidebar_open);
    ClipRect {
        x: cc.x,
        y: cc.y,
        w: cc.w,
        h: RF_CMDBAR_H.min(cc.h),
    }
}

pub fn statusbar_rect(win: ClipRect, sidebar_open: bool) -> ClipRect {
    let cc = content_column_rect(win, sidebar_open);
    let h = RF_STATUS_H.min(cc.h);
    ClipRect {
        x: cc.x,
        y: cc.y + cc.h - h,
        w: cc.w,
        h,
    }
}

pub fn details_pane_rect(win: ClipRect, sidebar_open: bool, details_open: bool) -> ClipRect {
    let cc = content_column_rect(win, sidebar_open);
    let y = cc.y + RF_CMDBAR_H;
    let h = (cc.h - RF_CMDBAR_H - RF_STATUS_H).max(0);
    if !details_open || cc.w < 460 {
        return ClipRect {
            x: cc.x + cc.w,
            y,
            w: 0,
            h,
        };
    }
    let w = RF_DETAILS_W.min(cc.w / 3);
    ClipRect {
        x: cc.x + cc.w - w,
        y,
        w,
        h,
    }
}

pub fn main_view_rect(win: ClipRect, sidebar_open: bool, details_open: bool) -> ClipRect {
    let cc = content_column_rect(win, sidebar_open);
    let dr = details_pane_rect(win, sidebar_open, details_open);
    let y = cc.y + RF_CMDBAR_H;
    let h = (cc.h - RF_CMDBAR_H - RF_STATUS_H).max(0);
    ClipRect {
        x: cc.x,
        y,
        w: (dr.x - cc.x).max(0),
        h,
    }
}

/// Command bar buttons:
/// Left: 0=`+ New v`, 1=Cut, 2=Copy, 3=Paste, 4=Rename, 5=Share, 6=Delete, 7=Props, 8=More
/// Right: 9=Filter, 10=Sort, 11=ViewToggle (List/Grid), 12=DetailsToggle
pub fn cmd_btn_rect(win: ClipRect, sidebar_open: bool, idx: usize) -> ClipRect {
    let cb = cmdbar_rect(win, sidebar_open);
    let cy = cb.y + (cb.h - 28) / 2;
    match idx {
        0 => ClipRect {
            x: cb.x + 12,
            y: cy,
            w: 76,
            h: 28,
        },
        1..=7 => ClipRect {
            x: cb.x + 98 + (idx as i32 - 1) * 32,
            y: cy,
            w: 28,
            h: 28,
        },
        8 => ClipRect {
            x: cb.x + 98 + 7 * 32,
            y: cy,
            w: 38,
            h: 28,
        },
        // Right-aligned: 12=Details(30), 11=View+v(38), 10=Sort+v(38), 9=Filter(30)
        12 => ClipRect {
            x: cb.x + cb.w - 14 - 30,
            y: cy,
            w: 30,
            h: 28,
        },
        11 => ClipRect {
            x: cb.x + cb.w - 14 - 30 - 6 - 38,
            y: cy,
            w: 38,
            h: 28,
        },
        10 => ClipRect {
            x: cb.x + cb.w - 14 - 30 - 6 - 38 - 4 - 38,
            y: cy,
            w: 38,
            h: 28,
        },
        9 => ClipRect {
            x: cb.x + cb.w - 14 - 30 - 6 - 38 - 4 - 38 - 4 - 30,
            y: cy,
            w: 30,
            h: 28,
        },
        _ => ClipRect {
            x: 0,
            y: 0,
            w: 0,
            h: 0,
        },
    }
}

/// Sidebar item rects:
/// 0 = Home
/// 1 = Quick Access / Projects
/// 2 = Desktop
/// 3 = Documents
/// 4 = Downloads
/// 5 = Wallpapers
/// 6 = Local Disk (C:)
/// 7 = RamDisk (R:)
/// 8 = Recycle Bin
/// 9 = Settings (pinned bottom!)
/// Exact Pic 3 sidebar ordering: Home -> Pinned (1..=5) -> Drives (6,7) -> Tags -> Recycle Bin (8) -> bottom Settings (9).
pub fn sidebar_row_rect(win: ClipRect, sidebar_open: bool, idx: usize) -> ClipRect {
    let sb = sidebar_pane_rect(win, sidebar_open);
    if sb.w <= 0 {
        return ClipRect {
            x: 0,
            y: 0,
            w: 0,
            h: 0,
        };
    }
    let rx = sb.x + 10;
    let rw = (sb.w - 20).max(0);
    let settings_div_y = win.y + win.h - RF_STATUS_H;
    // Tags occupy sb.y+306..sb.y+474 when tall enough; otherwise Recycle Bin sits right below Drives.
    let show_tags = sb.y + 516 <= settings_div_y;
    let y = match idx {
        0 => sb.y + 8,
        1..=5 => sb.y + 58 + (idx as i32 - 1) * 29,
        6 => sb.y + 224,
        7 => sb.y + 262,
        8 => {
            if show_tags {
                sb.y + 476
            } else {
                sb.y + 308
            }
        }
        9 => settings_div_y + 2,
        _ => {
            return ClipRect {
                x: 0,
                y: 0,
                w: 0,
                h: 0,
            }
        }
    };
    let h = if idx == 6 || idx == 7 {
        34
    } else if idx == 9 {
        (RF_STATUS_H - 4).max(26)
    } else {
        28
    };
    if idx != 9 && y + h > settings_div_y - 4 {
        return ClipRect {
            x: 0,
            y: 0,
            w: 0,
            h: 0,
        };
    }
    ClipRect { x: rx, y, w: rw, h }
}

/// List row rect in List View (0-based visible row).
pub fn list_row_rect(
    win: ClipRect,
    sidebar_open: bool,
    details_open: bool,
    row: usize,
) -> ClipRect {
    let mv = main_view_rect(win, sidebar_open, details_open);
    ClipRect {
        x: mv.x + 8,
        y: mv.y + RF_COLHDR_H + 4 + row as i32 * RF_ROW_H,
        w: (mv.w - 16).max(0),
        h: RF_ROW_H,
    }
}

pub fn list_visible_rows(win: ClipRect, sidebar_open: bool, details_open: bool) -> usize {
    let mv = main_view_rect(win, sidebar_open, details_open);
    ((mv.h - RF_COLHDR_H - 8).max(0) / RF_ROW_H) as usize
}

/// Grid card rect in Thumbnail Grid View (Pic 3 airy vertical proportions).
pub fn grid_card_rect(
    win: ClipRect,
    sidebar_open: bool,
    details_open: bool,
    idx: usize,
) -> ClipRect {
    let mv = main_view_rect(win, sidebar_open, details_open);
    let card_w = 152;
    let card_h = 144;
    let gap_x = 16;
    let gap_y = 14;
    let pad = 18;
    let cols = (((mv.w - pad * 2 + gap_x).max(card_w)) / (card_w + gap_x)).max(1) as usize;
    let col = (idx % cols) as i32;
    let row = (idx / cols) as i32;
    ClipRect {
        x: mv.x + pad + col * (card_w + gap_x),
        y: mv.y + pad + row * (card_h + gap_y),
        w: card_w,
        h: card_h,
    }
}

/// `Calculate hash (MD5, SHA...)` button inside the Details Pane (Pic 3).
pub fn details_hash_btn_rect(win: ClipRect, sidebar_open: bool, details_open: bool) -> ClipRect {
    let dr = details_pane_rect(win, sidebar_open, details_open);
    if dr.w < 120 || dr.h < 360 {
        return ClipRect {
            x: 0,
            y: 0,
            w: 0,
            h: 0,
        };
    }
    ClipRect {
        x: dr.x + 14,
        y: dr.y + 356,
        w: dr.w - 28,
        h: 30,
    }
}

// ---------------------------------------------------------------------------
// High-Level Hit-Test Result
// ---------------------------------------------------------------------------

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RfExplorerHit {
    CaptionMin,
    CaptionMax,
    CaptionClose,
    SidebarToggle,
    TabSelect(usize),
    TabClose(usize),
    NewTab,
    NavBack,
    NavForward,
    NavUp,
    NavRefresh,
    OmniSearch,
    OmniCmd,
    SidebarItem(usize),
    CmdNew,
    CmdCut,
    CmdCopy,
    CmdPaste,
    CmdRename,
    CmdShare,
    CmdDelete,
    CmdProps,
    CmdSort,
    CmdViewToggle,
    CmdDetailsToggle,
    DetailsHashBtn,
    EntryItem(usize),
    TitleDrag,
}

#[inline]
fn pt_in(r: ClipRect, x: i32, y: i32) -> bool {
    r.w > 0 && r.h > 0 && x >= r.x && x < r.x + r.w && y >= r.y && y < r.y + r.h
}

/// Hit-test a click `(px, py)` inside a RustyFiles Explorer window.
pub fn hit_test_explorer(
    win: ClipRect,
    ui: &RfExplorerUi,
    filtered_len: usize,
    first_visible: usize,
    px: i32,
    py: i32,
) -> Option<RfExplorerHit> {
    if !pt_in(win, px, py) {
        return None;
    }
    // 1. Caption buttons
    if pt_in(rf_caption_btn_rect(win, 2), px, py) {
        return Some(RfExplorerHit::CaptionClose);
    }
    if pt_in(rf_caption_btn_rect(win, 1), px, py) {
        return Some(RfExplorerHit::CaptionMax);
    }
    if pt_in(rf_caption_btn_rect(win, 0), px, py) {
        return Some(RfExplorerHit::CaptionMin);
    }
    // 2. Titlebar controls & tabs
    if pt_in(sidebar_toggle_rect(win), px, py) {
        return Some(RfExplorerHit::SidebarToggle);
    }
    for t in 0..ui.tab_count.min(4) {
        if ui.tab_count > 1 && pt_in(tab_close_rect(win, t), px, py) {
            return Some(RfExplorerHit::TabClose(t));
        }
        if pt_in(tab_rect(win, t), px, py) {
            return Some(RfExplorerHit::TabSelect(t));
        }
    }
    if ui.tab_count < 4 && pt_in(new_tab_rect(win, ui.tab_count), px, py) {
        return Some(RfExplorerHit::NewTab);
    }
    if py < win.y + RF_TITLEBAR_H {
        return Some(RfExplorerHit::TitleDrag);
    }
    // 3. Navbar
    if pt_in(nav_btn_rect(win, 0), px, py) {
        return Some(RfExplorerHit::NavBack);
    }
    if pt_in(nav_btn_rect(win, 1), px, py) {
        return Some(RfExplorerHit::NavForward);
    }
    if pt_in(nav_btn_rect(win, 2), px, py) {
        return Some(RfExplorerHit::NavUp);
    }
    if pt_in(nav_btn_rect(win, 3), px, py) {
        return Some(RfExplorerHit::NavRefresh);
    }
    if pt_in(omni_search_rect(win), px, py) {
        return Some(RfExplorerHit::OmniSearch);
    }
    if pt_in(omni_cmd_rect(win), px, py) {
        return Some(RfExplorerHit::OmniCmd);
    }
    // 4. Sidebar
    if ui.sidebar_open {
        for i in 0..10 {
            if pt_in(sidebar_row_rect(win, ui.sidebar_open, i), px, py) {
                return Some(RfExplorerHit::SidebarItem(i));
            }
        }
    }
    // 5. Command bar
    let cmd_hits = [
        (0, RfExplorerHit::CmdNew),
        (1, RfExplorerHit::CmdCut),
        (2, RfExplorerHit::CmdCopy),
        (3, RfExplorerHit::CmdPaste),
        (4, RfExplorerHit::CmdRename),
        (5, RfExplorerHit::CmdShare),
        (6, RfExplorerHit::CmdDelete),
        (7, RfExplorerHit::CmdProps),
        (10, RfExplorerHit::CmdSort),
        (11, RfExplorerHit::CmdViewToggle),
        (12, RfExplorerHit::CmdDetailsToggle),
    ];
    for (idx, hit) in cmd_hits {
        if pt_in(cmd_btn_rect(win, ui.sidebar_open, idx), px, py) {
            return Some(hit);
        }
    }
    // 6. Details hash button
    if ui.details_open
        && pt_in(
            details_hash_btn_rect(win, ui.sidebar_open, ui.details_open),
            px,
            py,
        )
    {
        return Some(RfExplorerHit::DetailsHashBtn);
    }
    // 7. Entries (List or Grid)
    let mv = main_view_rect(win, ui.sidebar_open, ui.details_open);
    if pt_in(mv, px, py) {
        if ui.view_mode == VIEW_GRID {
            for i in 0..filtered_len.min(24) {
                let r = grid_card_rect(win, ui.sidebar_open, ui.details_open, i);
                if r.y + r.h <= mv.y + mv.h + 24 && pt_in(r, px, py) {
                    return Some(RfExplorerHit::EntryItem(i));
                }
            }
        } else {
            let vis = list_visible_rows(win, ui.sidebar_open, ui.details_open);
            for row in 0..vis {
                let fi = first_visible + row;
                if fi >= filtered_len {
                    break;
                }
                let r = list_row_rect(win, ui.sidebar_open, ui.details_open, row);
                if pt_in(r, px, py) {
                    return Some(RfExplorerHit::EntryItem(fi));
                }
            }
        }
    }
    None
}

// ---------------------------------------------------------------------------
// 1:1 RustyFiles Explorer Renderer
// ---------------------------------------------------------------------------

/// Render a complete 1:1 RustyFiles File Explorer window into `sink`.
pub fn draw_rf_explorer<S: PixelSink>(
    sink: &mut S,
    win: ClipRect,
    pal: &RfPalette,
    data: &ExplorerRenderData<'_>,
    blur: &[u32],
    bw: i32,
    bh: i32,
    clip: &ClipRect,
) {
    let vis = win.intersect(clip);
    if vis.is_empty() || win.w < 240 || win.h < 180 {
        return;
    }
    let ui = data.ui;
    let face12 = ntfont::FontFace::new(ntfont::Weight::Regular, 12);
    let face13 = ntfont::FontFace::new(ntfont::Weight::Regular, 13);
    let face12s = ntfont::FontFace::new(ntfont::Weight::Semibold, 12);
    let face13s = ntfont::FontFace::new(ntfont::Weight::Semibold, 13);
    let face14s = ntfont::FontFace::new(ntfont::Weight::Semibold, 14);

    // 1. Frosted Obsidian Glass Window Shell (12px rounded, bilinear blurred backdrop, 1px specular border)
    if data.fast_glass {
        // Drag fast-path: flat tint (no blur sampling); the release
        // repaint restores the full glass surface.
        fill_rounded_rect_blend(
            sink,
            win,
            WIN_RADIUS,
            pal.window_tint,
            pal.window_alpha as u32,
            &vis,
        );
    } else {
        fill_glass_surface(
            sink,
            win,
            WIN_RADIUS,
            pal.window_tint,
            pal.window_alpha as u32,
            if data.focused { 42 } else { 24 },
            if data.focused { 26 } else { 16 },
            blur,
            bw,
            bh,
            &vis,
        );
    }

    // 2. Titlebar (40px): Sidebar toggle + Tabs + circular '+' + thin-stroke caption controls
    {
        let st = sidebar_toggle_rect(win);
        draw_mono_icon(
            sink,
            st.x + 6,
            st.y + 6,
            MonoIcon::PanelLeft,
            pal.text_secondary,
            220,
            &vis,
        );

        let tab_title = if data.wallpapers_mode {
            "Wallpapers"
        } else if data.on_ram {
            "RamDisk"
        } else {
            match ui.sidebar_sel {
                0 => "Home",
                1 => "Projects",
                2 => "Desktop",
                3 => "Documents",
                4 => "Downloads",
                5 => "Wallpapers",
                6 => "Local Disk (C:)",
                7 => "RamDisk (R:)",
                8 => "Recycle Bin",
                _ => "File Explorer",
            }
        };

        for t in 0..ui.tab_count.min(4) {
            let tr = tab_rect(win, t);
            let active = t == ui.active_tab;
            if active {
                fill_rounded_rect_blend(
                    sink,
                    tr,
                    RADIUS,
                    0x00FF_FFFF,
                    pal.tab_active_alpha as u32,
                    &vis,
                );
                stroke_rounded_rect_blend(
                    sink,
                    tr,
                    RADIUS,
                    0x00FF_FFFF,
                    pal.border_alpha as u32 + 6,
                    &vis,
                );
            } else {
                fill_rounded_rect_blend(sink, tr, RADIUS, 0x00FF_FFFF, 8, &vis);
            }
            draw_mono_icon_scaled(
                sink,
                tr.x + 10,
                tr.y + 7,
                14,
                if data.wallpapers_mode {
                    MonoIcon::Image
                } else {
                    MonoIcon::Folder
                },
                pal.accent,
                235,
                &vis,
            );
            let label = if active { tab_title } else { "New Tab" };
            draw_text_vcenter(
                sink,
                tr.x + 30,
                ClipRect {
                    x: tr.x + 30,
                    y: tr.y,
                    w: (tr.w - 54).max(0),
                    h: tr.h,
                },
                label,
                if active { pal.text } else { pal.text_secondary },
                face13,
                &vis,
            );
            let cr = tab_close_rect(win, t);
            draw_mono_icon_scaled(
                sink,
                cr.x + 3,
                cr.y + 3,
                11,
                MonoIcon::Close,
                pal.text_secondary,
                190,
                &vis,
            );
        }

        // Circular '+' button right next to the tabs (exact Pic 2!)
        if ui.tab_count < 4 {
            let pr = new_tab_rect(win, ui.tab_count);
            fill_rounded_rect_blend(sink, pr, 14, 0x00FF_FFFF, 15, &vis);
            stroke_rounded_rect_blend(sink, pr, 14, 0x00FF_FFFF, 30, &vis);
            draw_mono_icon_scaled(
                sink,
                pr.x + 8,
                pr.y + 8,
                12,
                MonoIcon::Plus,
                pal.text_secondary,
                230,
                &vis,
            );
        }

        // Minimalist thin-stroke window caption buttons (min / max / close)
        for (kind, icon) in [
            (0usize, MonoIcon::Minimize),
            (1usize, MonoIcon::Maximize),
            (2usize, MonoIcon::Close),
        ] {
            let br = rf_caption_btn_rect(win, kind);
            let hot = data.caption_hover == kind as i32;
            if hot {
                let bg = if kind == 2 { pal.danger } else { 0x00FF_FFFF };
                let a = if kind == 2 { 235 } else { 22 };
                fill_rounded_rect_blend(sink, br, RADIUS_SM, bg, a, &vis);
            }
            draw_mono_icon_scaled(
                sink,
                br.x + (br.w - 12) / 2,
                br.y + (br.h - 12) / 2,
                12,
                icon,
                if hot && kind == 2 {
                    0x00FF_FFFF
                } else if data.focused {
                    pal.text_secondary
                } else {
                    pal.text_tertiary
                },
                235,
                &vis,
            );
        }
    }

    // 3. Navigation & Full-Pill Omnibar Row (46px)
    {
        let at_root = data.state.path().len() <= 1;
        let can_up = !at_root || ui.sidebar_sel != 0;
        let navs = [
            (0, MonoIcon::ArrowLeft, !at_root),
            (1, MonoIcon::ArrowRight, false),
            (2, MonoIcon::ArrowUp, can_up),
            (3, MonoIcon::RotateCw, true),
        ];
        for (i, icon, enabled) in navs {
            let r = nav_btn_rect(win, i);
            draw_mono_icon_scaled(
                sink,
                r.x + 7,
                r.y + 7,
                14,
                icon,
                if enabled { pal.text } else { pal.text_tertiary },
                if enabled { 225 } else { 145 },
                &vis,
            );
        }

        // Full-pill rounded Omnibar (`rounded_full()`, dark translucent fill + crisp 1px border)
        let ob = omnibar_rect(win);
        let ob_rad = ob.h / 2;
        fill_rounded_rect_blend(sink, ob, ob_rad, 0x0007_0709, 130, &vis);
        stroke_rounded_rect_blend(
            sink,
            ob,
            ob_rad,
            if ui.search_active {
                pal.accent
            } else {
                0x00FF_FFFF
            },
            if ui.search_active { 165 } else { 26 },
            &vis,
        );

        let text_area = ClipRect {
            x: ob.x + 12,
            y: ob.y,
            w: (ob.w - 86).max(20),
            h: ob.h,
        };
        if ui.search_active || data.state.has_search() {
            draw_mono_icon_scaled(
                sink,
                ob.x + 12,
                ob.y + 10,
                14,
                MonoIcon::Search,
                pal.accent,
                235,
                &vis,
            );
            let q = core::str::from_utf8(data.state.search_query()).unwrap_or("");
            if q.is_empty() {
                draw_text_vcenter(
                    sink,
                    ob.x + 32,
                    text_area,
                    "Search files in folder...",
                    pal.text_tertiary,
                    face13,
                    &vis,
                );
            } else {
                let w = draw_text_vcenter(sink, ob.x + 32, text_area, q, pal.text, face13, &vis);
                blend_rect(
                    sink,
                    ClipRect {
                        x: ob.x + 34 + w,
                        y: ob.y + 9,
                        w: 2,
                        h: 16,
                    },
                    pal.accent,
                    230,
                    &vis,
                );
            }
        } else {
            // Breadcrumbs: HomeIcon > C: > Projects > (exact Pic 2 & Pic 3!)
            let mut bx = ob.x + 13;
            draw_mono_icon_scaled(
                sink,
                bx,
                ob.y + 10,
                14,
                MonoIcon::Home,
                pal.text_secondary,
                215,
                &vis,
            );
            bx += 20;
            draw_mono_icon_scaled(
                sink,
                bx,
                ob.y + 11,
                12,
                MonoIcon::ChevronRight,
                pal.text_tertiary,
                180,
                &vis,
            );
            bx += 18;
            let drive = if data.on_ram { "R:" } else { "C:" };
            let dw =
                draw_text_vcenter(sink, bx, text_area, drive, pal.text_secondary, face13, &vis);
            bx += dw + 8;

            // Active folder / path segments
            let mut segs = [[0u8; 13]; 6];
            let mut slens = [0usize; 6];
            let segn = crate::explorer::path_segments(data.state.path(), &mut segs, &mut slens);
            let leaf_name = if data.wallpapers_mode {
                Some("Wallpapers")
            } else if segn <= 1 {
                Some(match ui.sidebar_sel {
                    1 => "Projects",
                    2 => "Desktop",
                    3 => "Documents",
                    4 => "Downloads",
                    5 => "Wallpapers",
                    _ => "Root",
                })
            } else {
                None
            };
            if let Some(leaf) = leaf_name {
                draw_mono_icon_scaled(
                    sink,
                    bx,
                    ob.y + 11,
                    12,
                    MonoIcon::ChevronRight,
                    pal.text_tertiary,
                    180,
                    &vis,
                );
                bx += 18;
                let lw = draw_text_vcenter(sink, bx, text_area, leaf, pal.text, face13s, &vis);
                bx += lw + 8;
                draw_mono_icon_scaled(
                    sink,
                    bx,
                    ob.y + 11,
                    12,
                    MonoIcon::ChevronRight,
                    pal.text_tertiary,
                    140,
                    &vis,
                );
            } else {
                for i in 1..segn {
                    draw_mono_icon_scaled(
                        sink,
                        bx,
                        ob.y + 11,
                        12,
                        MonoIcon::ChevronRight,
                        pal.text_tertiary,
                        180,
                        &vis,
                    );
                    bx += 18;
                    let s = core::str::from_utf8(&segs[i][..slens[i]]).unwrap_or("");
                    let is_last = i + 1 == segn;
                    let w = draw_text_vcenter(
                        sink,
                        bx,
                        text_area,
                        s,
                        if is_last {
                            pal.text
                        } else {
                            pal.text_secondary
                        },
                        if is_last { face13s } else { face13 },
                        &vis,
                    );
                    bx += w + 8;
                }
            }
        }

        // Inside-right omnibar divider + Command Palette + Search icons
        let cm = omni_cmd_rect(win);
        let sr = omni_search_rect(win);
        draw_vdivider(sink, cm.x - 6, ob.y + 8, ob.h - 16, 24, &vis);
        draw_mono_icon_scaled(
            sink,
            cm.x + 6,
            cm.y + 6,
            14,
            MonoIcon::CmdPalette,
            pal.text_secondary,
            210,
            &vis,
        );
        if ui.search_active {
            fill_rounded_rect_blend(sink, sr, 13, 0x00FF_FFFF, 24, &vis);
        }
        draw_mono_icon_scaled(
            sink,
            sr.x + 6,
            sr.y + 6,
            14,
            MonoIcon::Search,
            if ui.search_active {
                pal.accent
            } else {
                pal.text_secondary
            },
            225,
            &vis,
        );

        // Far-right sliders/status button outside omnibar (exact Pic 2!)
        draw_mono_icon_scaled(
            sink,
            win.x + win.w - 34,
            ob.y + 10,
            15,
            MonoIcon::Sliders,
            pal.text_secondary,
            220,
            &vis,
        );
    }

    // 4. Transparent Left Sidebar (196px, 0% extra opaque fill — pure obsidian glass!)
    let sb = sidebar_pane_rect(win, ui.sidebar_open);
    if sb.w > 0 {
        draw_vdivider(
            sink,
            sb.x + sb.w - 1,
            sb.y,
            sb.h,
            pal.divider_alpha as u32,
            &vis,
        );

        let draw_sb_item = |sink: &mut S,
                            idx: usize,
                            icon: MonoIcon,
                            label: &str,
                            icon_col: u32,
                            drive_pct: Option<i32>| {
            let r = sidebar_row_rect(win, ui.sidebar_open, idx);
            if r.w <= 0 || r.h <= 0 {
                return;
            }
            let active = ui.sidebar_sel == idx;
            if active {
                // Exact RustyFiles Pic 2 Liquid Glass Pill Lens!
                fill_glass_pill_lens(sink, r, &vis);
            }
            let iy = if drive_pct.is_some() {
                r.y + 6
            } else {
                r.y + (r.h - 14) / 2
            };
            draw_mono_icon_scaled(sink, r.x + 12, iy, 14, icon, icon_col, 235, &vis);
            let tr = ClipRect {
                x: r.x + 34,
                y: if drive_pct.is_some() { r.y + 2 } else { r.y },
                w: (r.w - 42).max(0),
                h: if drive_pct.is_some() { 22 } else { r.h },
            };
            draw_text_vcenter(
                sink,
                tr.x,
                tr,
                label,
                if active { pal.text } else { 0x00D6_D8E0 },
                if active { face13s } else { face13 },
                &vis,
            );
            // Full-width drive storage usage bar (exact Pic 3: aligns left with icon!)
            if let Some(pct) = drive_pct {
                let bar_x = r.x + 12;
                let bar_y = r.y + 26;
                let bar_w = (r.w - 24).max(20);
                fill_rounded_rect_blend(
                    sink,
                    ClipRect {
                        x: bar_x,
                        y: bar_y,
                        w: bar_w,
                        h: 3,
                    },
                    2,
                    0x00FF_FFFF,
                    26,
                    &vis,
                );
                let fill_w = (bar_w * pct.clamp(5, 100)) / 100;
                fill_rounded_rect_blend(
                    sink,
                    ClipRect {
                        x: bar_x,
                        y: bar_y,
                        w: fill_w,
                        h: 3,
                    },
                    2,
                    pal.accent,
                    235,
                    &vis,
                );
            }
        };

        // Home
        draw_sb_item(sink, 0, MonoIcon::Home, "Home", pal.accent, None);

        // Pinned section label
        draw_text_aa_clipped(
            sink,
            sb.x + 18,
            sb.y + 41,
            "Pinned",
            pal.text_tertiary,
            face12,
            &vis,
        );
        draw_sb_item(sink, 1, MonoIcon::Folder, "Projects", pal.accent, None);
        draw_sb_item(sink, 2, MonoIcon::Monitor, "Desktop", pal.accent, None);
        draw_sb_item(sink, 3, MonoIcon::FileText, "Documents", pal.accent, None);
        draw_sb_item(sink, 4, MonoIcon::Download, "Downloads", pal.accent, None);
        draw_sb_item(sink, 5, MonoIcon::Image, "Wallpapers", pal.accent, None);

        // Drives section (exact Pic 3!)
        let settings_div_y = win.y + win.h - RF_STATUS_H;
        if sb.y + 300 < settings_div_y {
            draw_text_aa_clipped(
                sink,
                sb.x + 18,
                sb.y + 207,
                "Drives",
                pal.text_tertiary,
                face12,
                &vis,
            );
            draw_sb_item(
                sink,
                6,
                MonoIcon::HardDrive,
                "Local Disk (C:)",
                pal.text_secondary,
                Some(64),
            );
            draw_sb_item(
                sink,
                7,
                MonoIcon::HardDrive,
                "RamDisk (R:)",
                pal.text_secondary,
                Some(28),
            );
        }

        // Single-column angled Tags section (exact Pic 3 order: Drives -> Tags -> Recycle Bin!)
        let show_tags = sb.y + 516 <= settings_div_y;
        if show_tags {
            let tags_top = sb.y + 306;
            draw_text_aa_clipped(
                sink,
                sb.x + 18,
                tags_top,
                "Tags",
                pal.text_tertiary,
                face12,
                &vis,
            );
            for (ti, &(tname, tcol)) in RF_TAG_ITEMS.iter().enumerate() {
                let ty = tags_top + 20 + ti as i32 * 21;
                draw_mono_icon_scaled(
                    sink,
                    sb.x + 21,
                    ty + 2,
                    12,
                    MonoIcon::TagAngled,
                    tcol,
                    235,
                    &vis,
                );
                draw_text_aa_clipped(sink, sb.x + 42, ty, tname, 0x00D2_D4DC, face12, &vis);
            }
        }

        // Recycle Bin cleanly BELOW Tags (exact Pic 3!)
        draw_sb_item(
            sink,
            8,
            MonoIcon::Trash,
            "Recycle Bin",
            pal.text_secondary,
            None,
        );

        // Bottom pinned Settings aligned on the EXACT SAME horizontal hairline as the status bar!
        draw_hdivider(
            sink,
            sb.x + 1,
            settings_div_y,
            sb.w - 2,
            pal.divider_alpha as u32,
            &vis,
        );
        draw_sb_item(
            sink,
            9,
            MonoIcon::Settings,
            "Settings",
            pal.text_secondary,
            None,
        );
    }

    // 5. Right Content Column: Subtle translucent content veil + Command Bar + List/Grid + Details + Status
    let cb = cmdbar_rect(win, ui.sidebar_open);
    let mv = main_view_rect(win, ui.sidebar_open, ui.details_open);
    let dr = details_pane_rect(win, ui.sidebar_open, ui.details_open);
    let stb = statusbar_rect(win, ui.sidebar_open);

    // Subtle calm content dark veil over the glass (keeps ribbon folds softly visible like Pic 2!)
    let content_veil = ClipRect {
        x: mv.x,
        y: mv.y,
        w: mv.w + dr.w,
        h: mv.h,
    };
    blend_rect(
        sink,
        content_veil,
        pal.content_tint,
        pal.content_alpha as u32,
        &vis,
    );

    // 5a. Content-Only Command Bar (42px, Pic 2 & Pic 3!)
    draw_hdivider(sink, cb.x, cb.y, cb.w, pal.divider_alpha as u32, &vis);
    draw_hdivider(
        sink,
        cb.x,
        cb.y + cb.h - 1,
        cb.w,
        pal.divider_alpha as u32,
        &vis,
    );
    {
        let can_create = data.state.path().len() <= 1 || data.wallpapers_mode;
        let has_sel = data.state.selected_entry().is_some();

        // "+ New v" button
        let nr = cmd_btn_rect(win, ui.sidebar_open, 0);
        let new_col = if can_create {
            pal.text
        } else {
            pal.text_tertiary
        };
        draw_mono_icon_scaled(
            sink,
            nr.x + 4,
            nr.y + 6,
            15,
            MonoIcon::PlusCircle,
            new_col,
            235,
            &vis,
        );
        draw_text_vcenter(sink, nr.x + 24, nr, "New", new_col, face13, &vis);
        draw_mono_icon_scaled(
            sink,
            nr.x + 56,
            nr.y + 9,
            10,
            MonoIcon::ChevronDown,
            pal.text_secondary,
            200,
            &vis,
        );

        draw_vdivider(sink, nr.x + nr.w + 4, cb.y + 10, cb.h - 20, 20, &vis);

        // Monochrome thin-stroke icon-only action buttons (1..=8), matching Pic 2 & Pic 3
        let left_tools = [
            (1, MonoIcon::Scissors, has_sel),
            (2, MonoIcon::Copy, has_sel),
            (3, MonoIcon::Clipboard, false),
            (4, MonoIcon::Rename, has_sel),
            (5, MonoIcon::Share, has_sel),
            (6, MonoIcon::Trash, has_sel),
            (7, MonoIcon::Wrench, true),
            (8, MonoIcon::MoreHoriz, true),
        ];
        for (idx, icon, enabled) in left_tools {
            let r = cmd_btn_rect(win, ui.sidebar_open, idx);
            if r.x + r.w > cb.x + cb.w - 178 {
                break;
            }
            draw_mono_icon_scaled(
                sink,
                r.x + 6,
                r.y + 6,
                15,
                icon,
                if enabled { pal.text } else { pal.text_tertiary },
                if enabled { 225 } else { 110 },
                &vis,
            );
            if idx == 8 {
                draw_mono_icon_scaled(
                    sink,
                    r.x + 24,
                    r.y + 9,
                    9,
                    MonoIcon::ChevronDown,
                    pal.text_secondary,
                    195,
                    &vis,
                );
            }
        }

        // Right-aligned Filter | Sort v | View v | Details (exact Pic 2 & Pic 3!)
        let right_tools = [
            (9, MonoIcon::Filter, false, false),
            (10, MonoIcon::Sort, false, true),
            (11, MonoIcon::LayoutGrid, false, true),
            (12, MonoIcon::PanelRight, ui.details_open, false),
        ];
        for (idx, icon, active, has_caret) in right_tools {
            let r = cmd_btn_rect(win, ui.sidebar_open, idx);
            if active {
                fill_rounded_rect_blend(sink, r, RADIUS_SM, 0x00FF_FFFF, 20, &vis);
                stroke_rounded_rect_blend(sink, r, RADIUS_SM, pal.accent, 115, &vis);
            }
            let ix = if has_caret { r.x + 5 } else { r.x + 7 };
            draw_mono_icon_scaled(
                sink,
                ix,
                r.y + 6,
                15,
                icon,
                if active { pal.accent } else { pal.text },
                230,
                &vis,
            );
            if has_caret {
                draw_mono_icon_scaled(
                    sink,
                    r.x + 23,
                    r.y + 9,
                    9,
                    MonoIcon::ChevronDown,
                    pal.text_secondary,
                    195,
                    &vis,
                );
            }
        }
    }

    // 5b. Main Area: List View (Pic 2) OR Thumbnail Grid View (Pic 3)
    if ui.view_mode == VIEW_GRID {
        draw_grid_view(sink, win, pal, data, mv, &vis);
    } else {
        draw_list_view(sink, win, pal, data, mv, &vis);
    }

    // 5c. Right Details Pane (Pic 3!)
    if dr.w > 0 && dr.h > 0 {
        draw_details_pane(sink, win, pal, data, dr, &vis);
    }

    // 5d. Bottom Status Bar (34px, aligned 1:1 with Sidebar Settings divider!)
    draw_hdivider(sink, stb.x, stb.y, stb.w, pal.divider_alpha as u32, &vis);
    {
        let mut sbuf = [0u8; 32];
        let mut sn = put_u64_ascii(&mut sbuf, 0, data.filtered.len() as u64);
        let word = if data.filtered.len() == 1 {
            b" item" as &[u8]
        } else {
            b" items"
        };
        sn = put_bytes(&mut sbuf, sn, word);
        let count_str = core::str::from_utf8(&sbuf[..sn]).unwrap_or("");
        let mut sx = stb.x + 14;
        sx += draw_text_vcenter(sink, sx, stb, count_str, pal.text_secondary, face12, &vis);
        if let Some(e) = data.state.selected_entry() {
            sx += 16;
            sx += draw_text_vcenter(
                sink,
                sx,
                stb,
                "1 item selected",
                pal.text_secondary,
                face12,
                &vis,
            );
            if !e.is_dir {
                draw_middot(
                    sink,
                    sx + 8,
                    stb.y + stb.h / 2,
                    pal.text_tertiary,
                    210,
                    &vis,
                );
                let mut szb = [0u8; 20];
                let szn = format_size_human(e.size as u64, &mut szb);
                let szs = core::str::from_utf8(&szb[..szn]).unwrap_or("");
                draw_text_vcenter(sink, sx + 16, stb, szs, pal.text_secondary, face12, &vis);
            }
        }
    }

    let _ = (face12s, face14s);
}

fn draw_list_view<S: PixelSink>(
    sink: &mut S,
    win: ClipRect,
    pal: &RfPalette,
    data: &ExplorerRenderData<'_>,
    mv: ClipRect,
    vis: &ClipRect,
) {
    let ui = data.ui;
    let face12 = ntfont::FontFace::new(ntfont::Weight::Regular, 12);
    let face13 = ntfont::FontFace::new(ntfont::Weight::Regular, 13);
    let mv_clip = mv.intersect(vis);
    if mv_clip.is_empty() {
        return;
    }

    // Column X coordinates matching Pic 2's generous spacing (all 4 columns visible!)
    let name_x = mv.x + 22;
    let date_x = mv.x + (mv.w * 52 / 100).max(190);
    let type_x = (mv.x + mv.w * 72 / 100).max(date_x + 120);
    let size_right = mv.x + mv.w - 22;

    // Clean transparent column header row (30px, muted labels, hairline bottom rule)
    let hdr = ClipRect {
        x: mv.x,
        y: mv.y,
        w: mv.w,
        h: RF_COLHDR_H,
    };
    draw_text_vcenter(
        sink,
        name_x,
        hdr,
        "Name",
        pal.text_secondary,
        face12,
        &mv_clip,
    );
    draw_mono_icon_scaled(
        sink,
        name_x + ntfont::text_width_aa("Name", face12) + 5,
        hdr.y + 10,
        10,
        if ui.sort_asc {
            MonoIcon::ChevronUp
        } else {
            MonoIcon::ChevronDown
        },
        pal.text_tertiary,
        210,
        &mv_clip,
    );
    if date_x + 80 < mv.x + mv.w {
        draw_text_vcenter(
            sink,
            date_x,
            hdr,
            "Date modified",
            pal.text_secondary,
            face12,
            &mv_clip,
        );
    }
    if type_x + 50 < size_right {
        draw_text_vcenter(
            sink,
            type_x,
            hdr,
            "Type",
            pal.text_secondary,
            face12,
            &mv_clip,
        );
    }
    let sw = ntfont::text_width_aa("Size", face12);
    draw_text_vcenter(
        sink,
        size_right - sw,
        hdr,
        "Size",
        pal.text_secondary,
        face12,
        &mv_clip,
    );
    draw_hdivider(
        sink,
        mv.x + 12,
        mv.y + RF_COLHDR_H - 1,
        (mv.w - 24).max(0),
        20,
        &mv_clip,
    );

    let visible = list_visible_rows(win, ui.sidebar_open, ui.details_open);
    let sel = data.state.selected_index();

    for row in 0..visible {
        let Some(&entry_idx) = data.filtered.get(data.first_visible + row) else {
            break;
        };
        let Some(e) = data.state.entries().get(entry_idx) else {
            break;
        };
        let rr = list_row_rect(win, ui.sidebar_open, ui.details_open, row);
        if rr.y + rr.h > mv.y + mv.h {
            break;
        }
        let is_sel = sel == Some(entry_idx);
        if is_sel {
            fill_rounded_rect_blend(
                sink,
                rr,
                RADIUS_SM,
                0x00FF_FFFF,
                if data.focused {
                    pal.selection_alpha as u32
                } else {
                    14
                },
                &mv_clip,
            );
            // Exact RustyFiles `selection_pill` (3px rounded accent pill on left edge, 8px inset)
            if data.focused {
                fill_rounded_rect_blend(
                    sink,
                    ClipRect {
                        x: rr.x + 3,
                        y: rr.y + 8,
                        w: 3,
                        h: rr.h - 16,
                    },
                    2,
                    pal.accent,
                    245,
                    &mv_clip,
                );
            }
        }

        // Smooth 20x20 full-color file/folder icon
        let ficon = file_icon_for_name(e.name(), e.is_dir);
        draw_file_icon(sink, rr.x + 12, rr.y + (rr.h - 20) / 2, 20, ficon, &mv_clip);

        // Filename
        let name_str = core::str::from_utf8(e.name()).unwrap_or("");
        let name_max_w = (date_x - (rr.x + 42) - 12).max(40);
        let lh13 = ntfont::line_height_aa(face13);
        draw_text_ellipsis(
            sink,
            rr.x + 40,
            rr.y + (rr.h - lh13) / 2,
            name_max_w,
            name_str,
            pal.text,
            face13,
            &mv_clip,
        );

        // Date modified
        if date_x + 80 < mv.x + mv.w {
            let mut dbuf = [0u8; 20];
            let dn = format_dos_date_friendly(e, &mut dbuf);
            let dstr = core::str::from_utf8(&dbuf[..dn]).unwrap_or("--");
            draw_text_vcenter(sink, date_x, rr, dstr, pal.text_secondary, face12, &mv_clip);
        }

        // Type
        if type_x + 50 < size_right {
            let tlabel = file_type_label(e.name(), e.is_dir);
            draw_text_vcenter(
                sink,
                type_x,
                rr,
                tlabel,
                pal.text_secondary,
                face12,
                &mv_clip,
            );
        }

        // Size (right-aligned, human-readable like Pic 2!)
        if e.is_dir {
            let lbl = "Calculate size";
            let w = ntfont::text_width_aa(lbl, face12);
            if size_right - w > type_x + 68 {
                draw_text_vcenter(
                    sink,
                    size_right - w,
                    rr,
                    lbl,
                    pal.text_tertiary,
                    face12,
                    &mv_clip,
                );
            }
        } else {
            let mut sb = [0u8; 20];
            let sn = format_size_human(e.size as u64, &mut sb);
            let sstr = core::str::from_utf8(&sb[..sn]).unwrap_or("");
            let w = ntfont::text_width_aa(sstr, face12);
            draw_text_vcenter(
                sink,
                size_right - w,
                rr,
                sstr,
                pal.text_secondary,
                face12,
                &mv_clip,
            );
        }
    }

    if data.filtered.is_empty() {
        let msg = if data.state.has_search() {
            "No items match your search."
        } else {
            "This folder is empty."
        };
        let w = ntfont::text_width_aa(msg, face13);
        draw_text_aa_clipped(
            sink,
            mv.x + (mv.w - w) / 2,
            mv.y + RF_COLHDR_H + 40,
            msg,
            pal.text_tertiary,
            face13,
            &mv_clip,
        );
    }
}

fn draw_grid_view<S: PixelSink>(
    sink: &mut S,
    win: ClipRect,
    pal: &RfPalette,
    data: &ExplorerRenderData<'_>,
    mv: ClipRect,
    vis: &ClipRect,
) {
    let ui = data.ui;
    let face12 = ntfont::FontFace::new(ntfont::Weight::Regular, 12);
    let mv_clip = mv.intersect(vis);
    if mv_clip.is_empty() {
        return;
    }
    let sel = data.state.selected_index();

    for (fi, &entry_idx) in data.filtered.iter().enumerate().take(24) {
        let Some(e) = data.state.entries().get(entry_idx) else {
            break;
        };
        let card = grid_card_rect(win, ui.sidebar_open, ui.details_open, fi);
        if card.y >= mv.y + mv.h {
            break;
        }
        let is_sel = sel == Some(entry_idx);
        if is_sel {
            // Exact Pic 3 selected thumbnail card: airy tall box with subtle muted lavender-grey frame!
            fill_rounded_rect_blend(sink, card, RADIUS, 0x00FF_FFFF, 14, &mv_clip);
            stroke_rounded_rect_blend(sink, card, RADIUS, 0x00B4_A4C8, 135, &mv_clip);
        }

        // Rounded thumbnail frame inside top of card with generous Pic 3 vertical breathing room
        let thumb = ClipRect {
            x: card.x + 8,
            y: card.y + 18,
            w: card.w - 16,
            h: 82,
        };
        let ficon = file_icon_for_name(e.name(), e.is_dir);
        if data.wallpapers_mode || ficon == FileIcon::Image {
            // Render rich rounded artwork thumbnail (exact Pic 3 Wallpapers grid look!)
            let tvis = thumb.intersect(&mv_clip);
            let rad = 5i32;
            let variant = fi;
            for py in tvis.y..tvis.y + tvis.h {
                for px in tvis.x..tvis.x + tvis.w {
                    // Quick corner mask
                    let dx = (px - thumb.x).min(thumb.x + thumb.w - 1 - px);
                    let dy = (py - thumb.y).min(thumb.y + thumb.h - 1 - py);
                    if dx < rad && dy < rad {
                        let ox = rad - dx;
                        let oy = rad - dy;
                        if ox * ox + oy * oy > rad * rad {
                            continue;
                        }
                    }
                    let c = if let Some(bmp) = &data.bmp {
                        if !data.wallpapers_mode && bmp.width > 0 && bmp.height > 0 {
                            let sx = ((px - thumb.x) as usize * bmp.width
                                / thumb.w.max(1) as usize)
                                .min(bmp.width - 1);
                            let sy = ((py - thumb.y) as usize * bmp.height
                                / thumb.h.max(1) as usize)
                                .min(bmp.height - 1);
                            bmp.pixels[sy * bmp.width + sx]
                        } else {
                            gallery_thumb_pixel(
                                variant,
                                px - thumb.x,
                                py - thumb.y,
                                thumb.w,
                                thumb.h,
                            )
                        }
                    } else {
                        gallery_thumb_pixel(variant, px - thumb.x, py - thumb.y, thumb.w, thumb.h)
                    };
                    let _ = sink.put_pixel(px, py, c);
                }
            }
            stroke_rounded_rect_blend(sink, thumb, 5, 0x00FF_FFFF, 22, &mv_clip);
        } else {
            fill_rounded_rect_blend(sink, thumb, RADIUS_SM, 0x00FF_FFFF, 10, &mv_clip);
            stroke_rounded_rect_blend(sink, thumb, RADIUS_SM, 0x00FF_FFFF, 18, &mv_clip);
            draw_file_icon(
                sink,
                thumb.x + (thumb.w - 40) / 2,
                thumb.y + (thumb.h - 40) / 2,
                40,
                ficon,
                &mv_clip,
            );
        }

        // Centered friendly filename under thumbnail
        let raw_name = core::str::from_utf8(e.name()).unwrap_or("");
        let name_str = if data.wallpapers_mode {
            wallpaper_display_name(entry_idx, raw_name)
        } else {
            raw_name
        };
        let nw = ntfont::text_width_aa(name_str, face12).min(card.w - 12);
        let nx = card.x + (card.w - nw) / 2;
        draw_text_ellipsis(
            sink,
            nx,
            card.y + 114,
            card.w - 12,
            name_str,
            if is_sel { pal.text } else { 0x00D8_DAE2 },
            face12,
            &mv_clip,
        );
    }
}

fn draw_details_pane<S: PixelSink>(
    sink: &mut S,
    win: ClipRect,
    pal: &RfPalette,
    data: &ExplorerRenderData<'_>,
    dr: ClipRect,
    vis: &ClipRect,
) {
    let ui = data.ui;
    let dclip = dr.intersect(vis);
    if dclip.is_empty() {
        return;
    }
    draw_vdivider(sink, dr.x, dr.y, dr.h, pal.divider_alpha as u32, &dclip);

    let face12 = ntfont::FontFace::new(ntfont::Weight::Regular, 12);
    let face14s = ntfont::FontFace::new(ntfont::Weight::Semibold, 14);
    let Some(e) = data.state.selected_entry() else {
        draw_text_aa_clipped(
            sink,
            dr.x + 16,
            dr.y + 24,
            "Select an item to preview",
            pal.text_tertiary,
            face12,
            &dclip,
        );
        return;
    };

    // 1. Large padded dark preview container with letterboxed artwork (exact Pic 3 Details Pane!)
    let prev = ClipRect {
        x: dr.x + 14,
        y: dr.y + 12,
        w: (dr.w - 28).max(40),
        h: 138,
    };
    fill_rounded_rect_blend(sink, prev, RADIUS, 0x00FF_FFFF, 12, &dclip);
    let ficon = file_icon_for_name(e.name(), e.is_dir);
    if data.wallpapers_mode || (ficon == FileIcon::Image && data.bmp.is_some()) {
        // Subtle 14px top/bottom dark letterbox padding inside the preview frame (exact Pic 3!)
        let img_r = ClipRect {
            x: prev.x,
            y: prev.y + 14,
            w: prev.w,
            h: (prev.h - 28).max(20),
        };
        let pvis = img_r.intersect(&dclip);
        let variant = data.state.selected_index().unwrap_or(0);
        for py in pvis.y..pvis.y + pvis.h {
            for px in pvis.x..pvis.x + pvis.w {
                let c = if !data.wallpapers_mode {
                    if let Some(bmp) = &data.bmp {
                        let sx = ((px - img_r.x) as usize * bmp.width / img_r.w.max(1) as usize)
                            .min(bmp.width.saturating_sub(1));
                        let sy = ((py - img_r.y) as usize * bmp.height / img_r.h.max(1) as usize)
                            .min(bmp.height.saturating_sub(1));
                        bmp.pixels[sy * bmp.width + sx]
                    } else {
                        gallery_thumb_pixel(variant, px - img_r.x, py - img_r.y, img_r.w, img_r.h)
                    }
                } else {
                    gallery_thumb_pixel(variant, px - img_r.x, py - img_r.y, img_r.w, img_r.h)
                };
                let _ = sink.put_pixel(px, py, c);
            }
        }
    } else if ficon == FileIcon::Text && data.text_count > 0 {
        // Show clean text content snippet inside the dark preview card
        let mono = ntfont::FontFace::new(ntfont::Weight::Mono, 13);
        let mut drawn_lines = 0;
        for i in 0..data.text_count.min(data.text_lines.len()) {
            let line = core::str::from_utf8(&data.text_lines[i][..data.text_lens[i]]).unwrap_or("");
            if line.starts_with("Type:")
                || line.starts_with("Size:")
                || line.starts_with("Path:")
                || line.starts_with("Modified:")
                || line.starts_with("---")
            {
                continue;
            }
            let ly = prev.y + 12 + drawn_lines * 16;
            if ly + 14 > prev.y + prev.h - 6 {
                break;
            }
            draw_text_ellipsis(
                sink,
                prev.x + 12,
                ly,
                prev.w - 24,
                line,
                pal.text_secondary,
                mono,
                &dclip,
            );
            drawn_lines += 1;
        }
        if drawn_lines == 0 {
            draw_file_icon(
                sink,
                prev.x + (prev.w - 52) / 2,
                prev.y + (prev.h - 52) / 2,
                52,
                ficon,
                &dclip,
            );
        }
    } else {
        draw_file_icon(
            sink,
            prev.x + (prev.w - 52) / 2,
            prev.y + (prev.h - 52) / 2,
            52,
            ficon,
            &dclip,
        );
    }
    stroke_rounded_rect_blend(sink, prev, RADIUS, 0x00FF_FFFF, 24, &dclip);

    // 2. Bold filename heading
    let raw_name = core::str::from_utf8(e.name()).unwrap_or("");
    let name_str = if data.wallpapers_mode {
        wallpaper_display_name(data.state.selected_index().unwrap_or(0), raw_name)
    } else {
        raw_name
    };
    draw_text_ellipsis(
        sink,
        dr.x + 14,
        prev.y + prev.h + 12,
        dr.w - 28,
        name_str,
        pal.text,
        face14s,
        &dclip,
    );

    // 3. Clean 2-column metadata table (exact Pic 3 fields!)
    let mut szb = [0u8; 40];
    let szn = if e.is_dir {
        put_bytes(&mut szb, 0, b"Folder")
    } else {
        let mut hb = [0u8; 20];
        let hn = format_size_human(e.size as u64, &mut hb);
        let mut n = put_bytes(&mut szb, 0, &hb[..hn]);
        n = put_bytes(&mut szb, n, b" (");
        n = put_u64_commas(&mut szb, n, e.size as u64);
        put_bytes(&mut szb, n, b" bytes)")
    };
    let size_val = core::str::from_utf8(&szb[..szn]).unwrap_or("");
    let mut dtb = [0u8; 20];
    let dtn = format_dos_date_friendly(e, &mut dtb);
    let mod_val = core::str::from_utf8(&dtb[..dtn]).unwrap_or("--");
    let loc_val = if data.wallpapers_mode {
        "C:\\Wallpapers"
    } else if data.on_ram {
        "R:\\"
    } else {
        "C:\\Projects"
    };
    let dim_val = if data.wallpapers_mode {
        "3840 x 2400"
    } else if data.bmp.is_some() {
        "160 x 100"
    } else {
        "--"
    };
    let depth_val = if data.wallpapers_mode || data.bmp.is_some() {
        "24"
    } else {
        "--"
    };
    let created_val = if data.wallpapers_mode {
        "1 min ago"
    } else {
        mod_val
    };

    let rows = [
        ("Type", file_type_label(e.name(), e.is_dir)),
        ("Size", size_val),
        ("Dimensions", dim_val),
        ("Bit depth", depth_val),
        ("Modified", mod_val),
        ("Created", created_val),
        ("Location", loc_val),
    ];
    let mut ry = prev.y + prev.h + 44;
    for (k, v) in rows {
        draw_text_aa_clipped(sink, dr.x + 14, ry, k, pal.text_tertiary, face12, &dclip);
        draw_text_ellipsis(
            sink,
            dr.x + 92,
            ry,
            (dr.w - 106).max(20),
            v,
            pal.text,
            face12,
            &dclip,
        );
        ry += 21;
    }

    // 4. Outlined `Calculate hash (MD5, SHA...)` button (exact Pic 3!)
    let hb = details_hash_btn_rect(win, ui.sidebar_open, ui.details_open);
    if hb.w > 0 && hb.h > 0 {
        fill_rounded_rect_blend(sink, hb, RADIUS_SM, 0x00FF_FFFF, 12, &dclip);
        stroke_rounded_rect_blend(sink, hb, RADIUS_SM, 0x00FF_FFFF, 30, &dclip);
        if ui.hash_len > 0 {
            let hstr = core::str::from_utf8(&ui.hash_buf[..ui.hash_len]).unwrap_or("");
            draw_text_vcenter(sink, hb.x + 10, hb, hstr, pal.accent, face12, &dclip);
        } else {
            draw_text_vcenter(
                sink,
                hb.x + 12,
                hb,
                "Calculate hash (MD5, SHA...)",
                pal.text_secondary,
                face12,
                &dclip,
            );
        }
    }
}

fn wallpaper_display_name(idx: usize, fallback: &str) -> &str {
    const NAMES: [&str; 12] = [
        "Screen-img100.jpg",
        "Screen-img101.jpg",
        "Screen-img102.jpg",
        "Screen-img103.jpg",
        "Screen-img104.jpg",
        "ThemeB-img24.jpg",
        "ThemeA-img20.jpg",
        "ThemeA-img23.jpg",
        "ThemeC-img28.jpg",
        "ThemeD-img32.jpg",
        "ThemeD-img33.jpg",
        "Obsidian-silk.jpg",
    ];
    NAMES.get(idx).copied().unwrap_or(fallback)
}

fn put_u64_commas(buf: &mut [u8], mut n: usize, mut v: u64) -> usize {
    if v == 0 {
        return put_bytes(buf, n, b"0");
    }
    let mut digits = [0u8; 20];
    let mut d = 0usize;
    while v > 0 {
        digits[d] = b'0' + (v % 10) as u8;
        v /= 10;
        d += 1;
    }
    for i in (0..d).rev() {
        if n >= buf.len() {
            break;
        }
        buf[n] = digits[i];
        n += 1;
        if i > 0 && i % 3 == 0 && n < buf.len() {
            buf[n] = b',';
            n += 1;
        }
    }
    n
}

fn format_dos_date_friendly(e: &ExplorerEntry, out: &mut [u8; 20]) -> usize {
    if e.dos_date == 0 && e.dos_time == 0 {
        out[..2].copy_from_slice(b"--");
        return 2;
    }
    let yr = 1980 + ((e.dos_date >> 9) & 0x7F) as u64;
    let mo = ((e.dos_date >> 5) & 0x0F) as u64;
    let dy = (e.dos_date & 0x1F) as u64;
    let hh = ((e.dos_time >> 11) & 0x1F) as u64;
    let mm = ((e.dos_time >> 5) & 0x3F) as u64;
    let mut n = 0;
    n = put_2(out, n, dy);
    n = put_bytes(out, n, b".");
    n = put_2(out, n, mo);
    n = put_bytes(out, n, b".");
    n = put_u64_ascii(out, n, yr);
    n = put_bytes(out, n, b" ");
    n = put_2(out, n, hh);
    n = put_bytes(out, n, b":");
    put_2(out, n, mm)
}

fn put_2(buf: &mut [u8], mut n: usize, v: u64) -> usize {
    if n + 2 <= buf.len() {
        buf[n] = b'0' + ((v / 10) % 10) as u8;
        buf[n + 1] = b'0' + (v % 10) as u8;
        n += 2;
    }
    n
}

fn put_u64_ascii(buf: &mut [u8], mut n: usize, mut v: u64) -> usize {
    if v == 0 {
        return put_bytes(buf, n, b"0");
    }
    let mut tmp = [0u8; 20];
    let mut t = 0;
    while v > 0 {
        tmp[t] = b'0' + (v % 10) as u8;
        v /= 10;
        t += 1;
    }
    while t > 0 && n < buf.len() {
        t -= 1;
        buf[n] = tmp[t];
        n += 1;
    }
    n
}

fn put_bytes(buf: &mut [u8], mut n: usize, s: &[u8]) -> usize {
    for &c in s {
        if n >= buf.len() {
            break;
        }
        buf[n] = c;
        n += 1;
    }
    n
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn explorer_hit_test_covers_key_controls() {
        let win = ClipRect {
            x: 100,
            y: 40,
            w: 1060,
            h: 660,
        };
        let mut ui = RfExplorerUi::new();
        ui.details_open = true;

        let st = sidebar_toggle_rect(win);
        assert_eq!(
            hit_test_explorer(win, &ui, 4, 0, st.x + 10, st.y + 10),
            Some(RfExplorerHit::SidebarToggle)
        );
        let nt = new_tab_rect(win, 1);
        assert_eq!(
            hit_test_explorer(win, &ui, 4, 0, nt.x + 10, nt.y + 10),
            Some(RfExplorerHit::NewTab)
        );
        let vt = cmd_btn_rect(win, true, 11);
        assert_eq!(
            hit_test_explorer(win, &ui, 4, 0, vt.x + 10, vt.y + 10),
            Some(RfExplorerHit::CmdViewToggle)
        );
        let hb = details_hash_btn_rect(win, true, true);
        assert_eq!(
            hit_test_explorer(win, &ui, 4, 0, hb.x + 20, hb.y + 10),
            Some(RfExplorerHit::DetailsHashBtn)
        );
        let r0 = list_row_rect(win, true, true, 0);
        assert_eq!(
            hit_test_explorer(win, &ui, 4, 0, r0.x + 40, r0.y + 10),
            Some(RfExplorerHit::EntryItem(0))
        );
    }
}
