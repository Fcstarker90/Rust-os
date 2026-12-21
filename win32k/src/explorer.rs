//! File Explorer state (post-v1.0 desktop): entry snapshot,
//! selection, keyboard navigation, click hit-testing, and path
//! building. Pure logic over caller-supplied listings — the kernel
//! loads entries through the `fs` layer and renders; this module
//! never touches storage, ports, or the framebuffer directly.
//!
//! Input bytes for `on_key` are the kernel key-ring encoding:
//! printable ASCII (type-ahead), `\r`/`\n` (activate), BS/DEL
//! (go parent), Tab (next), and the `KEY_*` arrow codes below
//! (mapped from PS/2 extended keys by the kernel drain).

use crate::fb::WINDOW_TITLE_H;
use crate::gdi::ClipRect;

/// Arrow/navigation key-ring codes (kernel drain maps PS/2
/// extended make codes onto these; values ≥0x80 never collide
/// with ASCII editor input).
pub const KEY_UP: u8 = 0x80;
pub const KEY_DOWN: u8 = 0x81;
pub const KEY_LEFT: u8 = 0x82;
pub const KEY_RIGHT: u8 = 0x83;
pub const KEY_HOME: u8 = 0x84;
pub const KEY_END: u8 = 0x85;
pub const KEY_PGUP: u8 = 0x86;
pub const KEY_PGDN: u8 = 0x87;

/// Bounded listing snapshot (matches the fs layer's 32-entry cap).
pub const MAX_ENTRIES: usize = 32;
/// Display-path capacity (`\DIR\SUB\...` byte strings).
pub const PATH_CAP: usize = 48;
/// Entry row height in pixels.
pub const ROW_H: i32 = 18;
/// Column-header strip height at the top of the entry list.
pub const HEADER_H: i32 = 16;
/// Status-bar strip height at the bottom of the window client.
pub const STATUS_H: i32 = 20;
/// Width allocated to the sidebar inside the window client.
/// Layout budget for the canonical 640px-wide window (624px of
/// content between the 8px side margins, 8px gaps between panes):
/// sidebar 116 + gap 8 + list 308 + gap 8 + details 184 = 624,
/// keeping the details/preview pane comfortably above its 150px
/// floor. (Previously 104/292, leaving a 212px details pane; the
/// extra 28px is now split between sidebar and list.)
pub const SIDEBAR_W: i32 = 116;
/// Width allocated to the entry list inside the window client
/// in the canonical 640px-wide window. Kept as the 640px-budget
/// reference: [`list_rect`] now derives the list/details split
/// proportionally (details = clamp(avail * 3/8, 184, 320), list =
/// avail - details, where avail is the content width minus the
/// sidebar and gaps), and at 640px that formula yields exactly
/// this 308px (avail 492, details 184). See [`SIDEBAR_W`] for the
/// full 640px layout budget.
pub const LIST_W: i32 = 308;
/// Maximum bytes kept in an [`ExplorerState`] search query.
pub const SEARCH_CAP: usize = 24;
/// Toolbar button count: Back, Up, Refresh, New File.
pub const TOOLBAR_BUTTONS: usize = 4;
/// Win11 command-bar labels, in left-to-right order (indices
/// 0..=5). Laid out in the existing toolbar rect by
/// [`command_rect`]; the legacy [`toolbar_button_rect`] buttons
/// are kept working alongside them for now.
pub const COMMANDS: [&str; 6] = ["New", "Copy", "Move", "Delete", "Refresh", "View"];
/// Command-bar item count (== `COMMANDS.len()`).
pub const COMMAND_COUNT: usize = 6;
/// Sidebar item count: Quick Access, Desktop, C:\ (VirtIO-Blk),
/// RamDisk, Wallpapers.
pub const SIDEBAR_ITEMS: usize = 5;
/// Sidebar item index: Quick Access (root of the C:\ volume).
pub const SIDEBAR_ITEM_QUICK_ACCESS: usize = 0;
/// Sidebar item index: Desktop. Never auto-selected by
/// [`sidebar_selected_item`] (the kernel passes only
/// `on_ram`/`at_root`, with no desktop-source signal yet).
pub const SIDEBAR_ITEM_DESKTOP: usize = 1;
/// Sidebar item index: C:\ (VirtIO-Blk volume, below its root).
pub const SIDEBAR_ITEM_C_DRIVE: usize = 2;
/// Sidebar item index: RamDisk (wins whenever it is the live volume).
pub const SIDEBAR_ITEM_RAMDISK: usize = 3;
/// Sidebar item index: Wallpapers. Never auto-selected by
/// [`sidebar_selected_item`] (see [`SIDEBAR_ITEM_DESKTOP`]).
pub const SIDEBAR_ITEM_WALLPAPERS: usize = 4;
/// Explorer view mode: full details rows.
pub const VIEW_DETAILS: u8 = 0;
/// Explorer view mode: compact rows. Recorded in
/// [`ExplorerState`] only for now — `row_rect`/`ROW_H` are
/// unchanged this round, so the kernel may still render both
/// modes at the details row height.
pub const VIEW_COMPACT: u8 = 1;
/// Maximum characters kept per breadcrumb segment (the segment
/// buffers are `[u8; 13]`, leaving headroom past the visible text).
pub const PATH_SEGMENT_MAX: usize = 12;
/// Distance from the entry list's right edge to the Size column:
/// the Size column is the rightmost 58px of the entry list
/// (`list.x + list.w - 58`).
pub const SIZE_COLUMN_OFFSET: i32 = 58;
/// Height reserved for the details pane's `Details` header strip;
/// the first preview line starts 6px below it (at +24).
pub const DETAILS_HEADER_H: i32 = 18;
/// Offset from the details pane top to its first preview line
/// (18px header + 6px gap; matches the kernel's `dr.y + 24`).
pub const DETAILS_FIRST_LINE_OFFSET: i32 = 24;
/// Pitch (and full slot height) of one details preview line.
pub const DETAILS_LINE_H: i32 = 12;

/// One listed entry (display name + size + kind), converted from
/// the fs layer's `RootEntry` by the kernel.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ExplorerEntry {
    pub name: [u8; 13],
    pub name_len: usize,
    pub size: u32,
    pub is_dir: bool,
    /// Raw FAT modification date word (0 = unset/unknown).
    pub dos_date: u16,
    /// Raw FAT modification time word (0 = unset/unknown).
    pub dos_time: u16,
}

impl ExplorerEntry {
    pub const EMPTY: Self = Self {
        name: [0; 13],
        name_len: 0,
        size: 0,
        is_dir: false,
        dos_date: 0,
        dos_time: 0,
    };

    /// Display name bytes (length clamped to the buffer).
    pub fn name(&self) -> &[u8] {
        &self.name[..self.name_len.min(self.name.len())]
    }
}

/// Single-byte row icon for an entry, drawn in the first column of
/// the entry list. ASCII case-insensitive on the extension (the
/// suffix after the last `.` in `name()`):
///
/// * directory (`is_dir`, wins over any extension) -> `b'D'`
/// * text-like `.TXT` / `.MD` / `.LOG` / `.CSV` -> `b'T'`
/// * binary-like `.BIN` / `.EXE` / `.DLL` / `.IMG` -> `b'B'`
/// * everything else -> `b'F'` (a plain file): unknown extensions,
///   no extension, a trailing dot (`FILE.`), and empty names.
///
/// Multi-dot names classify by their final extension only, e.g.
/// `A.TAR.BIN` -> `b'B'` and `.TXT` -> `b'T'` (suffix after the
/// last dot, with no dotfile special case).
pub fn entry_icon(e: &ExplorerEntry) -> u8 {
    if e.is_dir {
        return b'D';
    }
    let name = e.name();
    let Some(dot) = name.iter().rposition(|&b| b == b'.') else {
        return b'F';
    };
    let ext = &name[dot + 1..];
    let eq = |want: &[u8]| {
        ext.len() == want.len()
            && ext
                .iter()
                .zip(want.iter())
                .all(|(&a, &b)| a.eq_ignore_ascii_case(&b))
    };
    if eq(b"TXT") || eq(b"MD") || eq(b"LOG") || eq(b"CSV") {
        b'T'
    } else if eq(b"BIN") || eq(b"EXE") || eq(b"DLL") || eq(b"IMG") {
        b'B'
    } else {
        b'F'
    }
}

/// Type-column label for an entry:
///
/// * directory (`is_dir`, wins over any extension) -> `"Folder"`
/// * `.BMP` extension (ASCII case-insensitive) -> `"BMP File"`
/// * `.TXT` extension (ASCII case-insensitive) -> `"TXT File"`
/// * everything else -> `"File"`: unknown extensions, no
///   extension, a trailing dot (`FILE.`), and empty names.
///
/// Multi-dot names classify by their final extension only, e.g.
/// `A.TAR.BMP` -> `"BMP File"`.
pub fn entry_type_label(e: &ExplorerEntry) -> &'static str {
    if e.is_dir {
        return "Folder";
    }
    let name = e.name();
    let Some(dot) = name.iter().rposition(|&b| b == b'.') else {
        return "File";
    };
    let ext = &name[dot + 1..];
    let eq = |want: &[u8]| {
        ext.len() == want.len()
            && ext
                .iter()
                .zip(want.iter())
                .all(|(&a, &b)| a.eq_ignore_ascii_case(&b))
    };
    if eq(b"BMP") {
        "BMP File"
    } else if eq(b"TXT") {
        "TXT File"
    } else {
        "File"
    }
}

/// Whether `e`'s display name contains `q` as an ASCII
/// case-insensitive substring. An empty query matches every
/// entry; a query longer than the name never matches.
pub fn entry_matches_query(e: &ExplorerEntry, q: &[u8]) -> bool {
    if q.is_empty() {
        return true;
    }
    let name = e.name();
    if q.len() > name.len() {
        return false;
    }
    name.windows(q.len()).any(|win| {
        win.iter()
            .zip(q.iter())
            .all(|(&a, &b)| a.eq_ignore_ascii_case(&b))
    })
}

/// Outcome of one explorer key / click interaction.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ExplorerAction {
    /// Nothing changed (unhandled key, empty list, already there).
    None,
    /// Selection moved (keyboard, type-ahead, or click).
    SelectionChanged,
    /// Enter on the selected entry (folder: descend; file:
    /// refresh preview — the kernel decides via `selected_entry`).
    Activate,
    /// Backspace: kernel loads the parent path and re-listings.
    GoParent,
}

/// Explorer view state for one window.
#[derive(Clone, Copy, Debug)]
pub struct ExplorerState {
    entries: [ExplorerEntry; MAX_ENTRIES],
    count: usize,
    selected: Option<usize>,
    path: [u8; PATH_CAP],
    path_len: usize,
    /// View mode: [`VIEW_DETAILS`] (0, default) or
    /// [`VIEW_COMPACT`] (1). Flipped by `toggle_view` (the
    /// command bar's `View` item); `set_listing` preserves it.
    view: u8,
    /// Search/filter query bytes (printable ASCII fed via
    /// `feed_search`); only `search[..search_len]` is live.
    pub search: [u8; SEARCH_CAP],
    /// Live length of `search` (0..=[`SEARCH_CAP`]).
    pub search_len: usize,
}

fn empty_rect() -> ClipRect {
    ClipRect {
        x: 0,
        y: 0,
        w: 0,
        h: 0,
    }
}

/// Address-bar rect inside a window frame (below the title bar).
pub fn path_bar_rect(win: ClipRect) -> ClipRect {
    let w = (win.w - 16).max(0);
    let h = 20.min((win.h - WINDOW_TITLE_H - 8).max(0));
    ClipRect {
        x: win.x + 8,
        y: win.y + WINDOW_TITLE_H + 4,
        w,
        h,
    }
}

fn push_path_segment(
    text: &mut [[u8; 13]],
    lens: &mut [usize],
    count: &mut usize,
    seg: &[u8],
) -> bool {
    if *count >= text.len().min(lens.len()) {
        return false;
    }
    let n = seg.len().min(PATH_SEGMENT_MAX);
    text[*count] = [0; 13];
    text[*count][..n].copy_from_slice(&seg[..n]);
    lens[*count] = n;
    *count += 1;
    true
}

/// Split a display path into breadcrumb segments for the address
/// bar: `\DIR\SUB\FILE.TXT` -> `\`, `DIR`, `SUB`, `FILE.TXT`.
/// Root (`\`, and likewise the empty path — which [`ExplorerState`]
/// also treats as root) yields the single segment `\`. Both `\`
/// and `/` separate components; empty components (trailing or
/// repeated separators) are skipped, and a path not starting with
/// a separator gets no root segment. Each segment is truncated to
/// [`PATH_SEGMENT_MAX`] bytes (the buffer's tail is zeroed);
/// `lens[i]` is the byte length of `text[i]`. At most
/// `min(text.len(), lens.len())` segments are produced; returns
/// the segment count.
pub fn path_segments(path: &[u8], text: &mut [[u8; 13]], lens: &mut [usize]) -> usize {
    if text.is_empty() || lens.is_empty() {
        return 0;
    }
    let mut count = 0usize;
    let rooted = matches!(path.first(), Some(b'\\' | b'/'));
    if path.is_empty() || rooted {
        push_path_segment(text, lens, &mut count, b"\\");
    }
    let mut i = 0usize;
    while i < path.len() {
        while i < path.len() && (path[i] == b'\\' || path[i] == b'/') {
            i += 1;
        }
        if i >= path.len() {
            break;
        }
        let start = i;
        while i < path.len() && path[i] != b'\\' && path[i] != b'/' {
            i += 1;
        }
        if !push_path_segment(text, lens, &mut count, &path[start..i]) {
            break;
        }
    }
    count
}

/// Toolbar rect (below the address bar): Back/Up/Refresh/New File.
pub fn toolbar_rect(win: ClipRect) -> ClipRect {
    let y = win.y + WINDOW_TITLE_H + 28;
    let h = 22.min((win.h - WINDOW_TITLE_H - 8).max(0));
    ClipRect {
        x: win.x + 8,
        y,
        w: (win.w - 16).max(0),
        h,
    }
}

/// One toolbar button rect by index (0=Back, 1=Up, 2=Refresh,
/// 3=New File); widths 54/34/62/70 with 6px gaps, laid out from
/// the toolbar's left edge. Out-of-range indices give an empty rect.
pub fn toolbar_button_rect(win: ClipRect, idx: usize) -> ClipRect {
    const WIDTHS: [i32; TOOLBAR_BUTTONS] = [54, 34, 62, 70];
    if idx >= TOOLBAR_BUTTONS {
        return empty_rect();
    }
    let tr = toolbar_rect(win);
    let mut x = tr.x;
    for &w in &WIDTHS[..idx] {
        x += w + 6;
    }
    ClipRect {
        x,
        y: tr.y,
        w: WIDTHS[idx].min((tr.x + tr.w - x).max(0)),
        h: tr.h,
    }
}

/// Action the kernel should perform for one command-bar item
/// (see [`COMMANDS`]/[`command_action`]). The `View` item only
/// flips explorer state (`ExplorerState::toggle_view`); the rest
/// are kernel-side file operations on the current selection.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CommandAction {
    /// `COMMANDS[0]` ("New"): create a new file in the current path.
    New,
    /// `COMMANDS[1]` ("Copy"): copy the selected entry.
    Copy,
    /// `COMMANDS[2]` ("Move"): move the selected entry.
    Move,
    /// `COMMANDS[3]` ("Delete"): delete the selected entry.
    Delete,
    /// `COMMANDS[4]` ("Refresh"): reload the current listing.
    Refresh,
    /// `COMMANDS[5]` ("View"): toggle Details/Compact view mode.
    ToggleView,
}

/// Action for command-bar index `idx` (same order as
/// [`COMMANDS`]); `None` for `idx >= COMMAND_COUNT`.
pub fn command_action(idx: usize) -> Option<CommandAction> {
    match idx {
        0 => Some(CommandAction::New),
        1 => Some(CommandAction::Copy),
        2 => Some(CommandAction::Move),
        3 => Some(CommandAction::Delete),
        4 => Some(CommandAction::Refresh),
        5 => Some(CommandAction::ToggleView),
        _ => None,
    }
}

/// Width of one command-bar item: 6px per label character plus
/// 16px of padding (`New`=34, `Copy`/`Move`/`View`=40,
/// `Delete`=52, `Refresh`=58).
fn command_width(idx: usize) -> i32 {
    (COMMANDS[idx].len() as i32) * 6 + 16
}

/// One Win11 command-bar item rect by index (0=New, 1=Copy,
/// 2=Move, 3=Delete, 4=Refresh, 5=View), laid out in the
/// existing [`toolbar_rect`] from its left edge: item width is
/// `label_len * 6 + 16` px with 6px gaps (total 294px incl.
/// gaps, well inside a standard 640px window's 624px toolbar).
/// Widths clamp at the toolbar's right edge; out-of-range
/// indices (`idx >= 6`) give an empty rect. Additive alongside
/// [`toolbar_button_rect`], which keeps working unchanged.
pub fn command_rect(win: ClipRect, idx: usize) -> ClipRect {
    if idx >= COMMANDS.len() {
        return empty_rect();
    }
    let tr = toolbar_rect(win);
    let mut x = tr.x;
    for i in 0..idx {
        x = x.saturating_add(command_width(i)).saturating_add(6);
    }
    ClipRect {
        x,
        y: tr.y,
        w: command_width(idx).min((tr.x + tr.w - x).max(0)),
        h: tr.h,
    }
}

/// Command-bar index under pixel (x, y) for window frame `win`,
/// or `None` outside every item (including the 6px gaps and all
/// empty/clamped-away rects). Bounds are half-open: the left/top
/// edge is inside, the right/bottom edge is outside.
pub fn command_at(win: ClipRect, x: i32, y: i32) -> Option<usize> {
    for idx in 0..COMMANDS.len() {
        let r = command_rect(win, idx);
        if r.is_empty() {
            continue;
        }
        if x >= r.x && x < r.x + r.w && y >= r.y && y < r.y + r.h {
            return Some(idx);
        }
    }
    None
}

/// Sidebar rect (left pane below the toolbar, above the status bar).
pub fn sidebar_rect(win: ClipRect) -> ClipRect {
    let y = win.y + WINDOW_TITLE_H + 54;
    let h = (win.y + win.h - 8 - STATUS_H - y).max(0);
    ClipRect {
        x: win.x + 8,
        y,
        w: SIDEBAR_W.min((win.w - 16).max(0)),
        h,
    }
}

/// One sidebar item rect by index (0=Quick Access, 1=Desktop,
/// 2=C:\, 3=RamDisk, 4=Wallpapers); `idx >= SIDEBAR_ITEMS`
/// gives an empty rect. Bounds already key off
/// [`SIDEBAR_ITEMS`], so the new items need no logic change.
pub fn sidebar_item_rect(win: ClipRect, idx: usize) -> ClipRect {
    if idx >= SIDEBAR_ITEMS {
        return empty_rect();
    }
    let sr = sidebar_rect(win);
    ClipRect {
        x: sr.x,
        y: sr.y + 4 + idx as i32 * 24,
        w: sr.w,
        h: 20,
    }
}

/// Sidebar item to highlight: RamDisk (3) whenever the RAM volume
/// is live, else Quick Access (0) at the volume root
/// ([`SIDEBAR_ITEM_QUICK_ACCESS`]) or C:\ (2) below the root
/// ([`SIDEBAR_ITEM_C_DRIVE`]). Pure encoding of the kernel's
/// `on_ram` / `path().len() <= 1` state; always `< SIDEBAR_ITEMS`.
/// Desktop (1, [`SIDEBAR_ITEM_DESKTOP`]) and Wallpapers (4,
/// [`SIDEBAR_ITEM_WALLPAPERS`]) are *never* auto-selected here:
/// the kernel passes only `on_ram`/`at_root`, so there is no
/// signal distinguishing those sources yet — they are highlighted
/// only when the kernel tracks them explicitly.
pub fn sidebar_selected_item(on_ram: bool, at_root: bool) -> usize {
    if on_ram {
        SIDEBAR_ITEM_RAMDISK
    } else if at_root {
        SIDEBAR_ITEM_QUICK_ACCESS
    } else {
        SIDEBAR_ITEM_C_DRIVE
    }
}

/// Entry-list rect (center pane right of the sidebar, below the
/// toolbar, above the status bar).
///
/// The list/details split is proportional: with
/// `avail = (win.w - 16 - SIDEBAR_W - 16).max(0)` (the content
/// width minus the 8px side margins, the sidebar, and the two
/// 8px gaps), the details pane gets
/// `details_w = clamp(avail * 3/8, 184, 320)` and the list gets
/// `avail - details_w`, saturated at 0 for tiny windows. At the
/// canonical 640px width avail is 492, details is 184 (492*3/8
/// floors to 184) and the list is exactly [`LIST_W`] (308); at
/// 1280px avail is 1132, details clamps to 320 and the list is
/// 812. Integer math runs in `i64` so no width can overflow.
/// [`details_rect`] derives from this rect plus the 8px gap, so
/// its right edge still lands at `win.x + win.w - 8`.
pub fn list_rect(win: ClipRect) -> ClipRect {
    let y = win.y + WINDOW_TITLE_H + 54;
    let x = win.x + 8 + SIDEBAR_W + 8;
    let avail = (win.w as i64 - 16 - SIDEBAR_W as i64 - 16).max(0);
    let details_w = (avail * 3 / 8).clamp(184, 320);
    let w64 = (avail - details_w).max(0);
    let w = i32::try_from(w64).unwrap_or(i32::MAX);
    let h = (win.y + win.h - 8 - STATUS_H - y).max(0);
    ClipRect { x, y, w, h }
}

/// Details/preview pane rect (right of the list).
pub fn details_rect(win: ClipRect) -> ClipRect {
    let lr = list_rect(win);
    let x = lr.x + lr.w + 8;
    let right = win.x + win.w - 8;
    ClipRect {
        x,
        y: lr.y,
        w: (right - x).max(0),
        h: lr.h,
    }
}

/// Preview lines that fully fit in the details pane below its
/// header: the first line slot starts at
/// [`DETAILS_FIRST_LINE_OFFSET`] (header [`DETAILS_HEADER_H`] plus
/// a 6px gap) and each line needs a full [`DETAILS_LINE_H`] slot,
/// so this is `(h - 24) / 12` clamped at 0 — a partially visible
/// bottom slot does not count. Pure height metric; callers still
/// guard on the pane being non-empty. For the standard 640x340
/// window the pane is 240px tall, giving 18 lines.
pub fn details_lines_fit(details: &ClipRect) -> usize {
    ((details.h - DETAILS_FIRST_LINE_OFFSET).max(0) / DETAILS_LINE_H) as usize
}

/// Column-header rect at the top of the entry list.
pub fn header_rect(win: ClipRect) -> ClipRect {
    let lr = list_rect(win);
    if lr.w <= 0 || lr.h <= 0 {
        return empty_rect();
    }
    ClipRect {
        x: lr.x,
        y: lr.y,
        w: lr.w,
        h: HEADER_H.min(lr.h),
    }
}

/// Status-bar rect at the window bottom (item counts).
pub fn status_bar_rect(win: ClipRect) -> ClipRect {
    let w = (win.w - 16).max(0);
    let h = STATUS_H.min((win.h - WINDOW_TITLE_H).max(0));
    ClipRect {
        x: win.x + 8,
        y: win.y + win.h - 8 - h,
        w,
        h,
    }
}

/// Rect of entry row `idx` (0-based from the first visible row,
/// below the column header).
pub fn row_rect(win: ClipRect, idx: usize) -> ClipRect {
    let lr = list_rect(win);
    if lr.w <= 0 || lr.h <= 0 {
        return empty_rect();
    }
    // Saturating arithmetic: a huge `idx` from a buggy caller must
    // not overflow-panic (debug) / wrap onto the window (release);
    // the row simply lands far below the list.
    let row_off = i32::try_from(idx).unwrap_or(i32::MAX).saturating_mul(ROW_H);
    ClipRect {
        x: lr.x,
        y: lr.y.saturating_add(HEADER_H).saturating_add(row_off),
        w: lr.w,
        h: ROW_H,
    }
}

/// X of the Date column: 42% across the proportional entry list
/// (`lr.x + lr.w * 42 / 100`, integer math in `i64` so a huge
/// list width cannot overflow). At the canonical 640px window
/// (list 308px) this is `lr.x + 129`; a 10-char `YYYY-MM-DD`
/// date (60px) ends at `lr.x + 189`, clear of the Type column.
pub fn date_column_x(win: &ClipRect) -> i32 {
    let lr = list_rect(*win);
    column_x_at_percent(&lr, 42)
}

/// X of the Type column: 64% across the proportional entry list
/// (`lr.x + lr.w * 64 / 100`, integer math in `i64` so a huge
/// list width cannot overflow). At the canonical 640px window
/// (list 308px) this is `lr.x + 197`, leaving 53px before the
/// Size column at `lr.x + 250` for type labels (longest used
/// label "BMP File" is 48px at 6px/char).
pub fn type_column_x(win: &ClipRect) -> i32 {
    let lr = list_rect(*win);
    column_x_at_percent(&lr, 64)
}

fn column_x_at_percent(lr: &ClipRect, percent: i64) -> i32 {
    let v = lr.x as i64 + lr.w as i64 * percent / 100;
    v.clamp(i32::MIN as i64, i32::MAX as i64) as i32
}

/// X of the Size column: [`SIZE_COLUMN_OFFSET`] (58px) left of
/// the entry list's right edge (`lr.x + lr.w - 58`). Exact
/// formula even for narrow lists — no clamping, so at the
/// canonical 640px window (list 308px) the Size column starts
/// at `lr.x + 250`.
pub fn size_column_x(win: &ClipRect) -> i32 {
    let lr = list_rect(*win);
    lr.x.saturating_add(lr.w).saturating_sub(SIZE_COLUMN_OFFSET)
}

/// Name-text area of visible row `idx`: the row rect inset by the
/// kernel's 4px text origin at the left and ending where the Size
/// column begins, so entry text never runs under the Size column.
/// Full row height. Empty rect when the list is empty (mirrors
/// [`row_rect`]); huge indices saturate like `row_rect`.
pub fn row_text_rect(win: ClipRect, row_visible_idx: usize) -> ClipRect {
    let rr = row_rect(win, row_visible_idx);
    if rr.is_empty() {
        return empty_rect();
    }
    let x = rr.x.saturating_add(4);
    ClipRect {
        x,
        y: rr.y,
        w: size_column_x(&win).saturating_sub(x).max(0),
        h: rr.h,
    }
}

/// Rows that fit in the list viewport (below the header).
pub fn visible_rows(win: ClipRect) -> usize {
    let lr = list_rect(win);
    ((lr.h - HEADER_H).max(0) / ROW_H) as usize
}

fn wrap_push_line(lines: &mut [[u8; 32]], lens: &mut [usize], count: &mut usize, text: &[u8]) {
    if *count >= lines.len().min(lens.len()) {
        return;
    }
    let n = text.len().min(32);
    lines[*count][..n].copy_from_slice(&text[..n]);
    lens[*count] = n;
    *count += 1;
}

fn wrap_flush_word(
    lines: &mut [[u8; 32]],
    lens: &mut [usize],
    count: &mut usize,
    cur: &mut [u8; 32],
    cur_len: &mut usize,
    word: &[u8],
    width: usize,
) {
    if word.is_empty() || width == 0 {
        return;
    }
    if *cur_len > 0 && *cur_len + 1 + word.len() <= width {
        cur[*cur_len] = b' ';
        *cur_len += 1;
        cur[*cur_len..*cur_len + word.len()].copy_from_slice(word);
        *cur_len += word.len();
        return;
    }
    if *cur_len > 0 {
        wrap_push_line(lines, lens, count, &cur[..*cur_len]);
        *cur_len = 0;
    }
    // Place the word into an empty line, hard-splitting at width.
    let mut off = 0usize;
    while word.len() - off > width {
        cur[..width].copy_from_slice(&word[off..off + width]);
        wrap_push_line(lines, lens, count, &cur[..width]);
        off += width;
        *cur_len = 0;
    }
    let rest = &word[off..];
    cur[..rest.len()].copy_from_slice(rest);
    *cur_len = rest.len();
}

/// Sanitize + word-wrap preview text into fixed lines: printable
/// ASCII kept, tabs become word breaks, other bytes become `.`,
/// CR ignored, LF forces a line break. Words longer than `width`
/// are hard-split at `width` (never mid-word otherwise). At most
/// `lines.len()` lines are produced; returns the line count.
pub fn wrap_text_into(
    data: &[u8],
    width: usize,
    lines: &mut [[u8; 32]],
    lens: &mut [usize],
) -> usize {
    let width = width.min(32);
    if width == 0 || lines.is_empty() || lens.is_empty() {
        return 0;
    }
    let max_lines = lines.len().min(lens.len());
    let mut count = 0usize;
    let mut cur = [0u8; 32];
    let mut cur_len = 0usize;
    let mut word = [0u8; 64];
    let mut word_len = 0usize;
    for &b in data {
        match b {
            b'\n' => {
                wrap_flush_word(
                    lines,
                    lens,
                    &mut count,
                    &mut cur,
                    &mut cur_len,
                    &word[..word_len],
                    width,
                );
                word_len = 0;
                if cur_len > 0 {
                    wrap_push_line(lines, lens, &mut count, &cur[..cur_len]);
                    cur_len = 0;
                }
            }
            b'\r' => {}
            b'\t' | b' ' => {
                wrap_flush_word(
                    lines,
                    lens,
                    &mut count,
                    &mut cur,
                    &mut cur_len,
                    &word[..word_len],
                    width,
                );
                word_len = 0;
            }
            0x21..=0x7E => {
                if word_len >= word.len() {
                    wrap_flush_word(
                        lines,
                        lens,
                        &mut count,
                        &mut cur,
                        &mut cur_len,
                        &word[..word_len],
                        width,
                    );
                    word_len = 0;
                }
                word[word_len] = b;
                word_len += 1;
            }
            _ => {
                if word_len >= word.len() {
                    wrap_flush_word(
                        lines,
                        lens,
                        &mut count,
                        &mut cur,
                        &mut cur_len,
                        &word[..word_len],
                        width,
                    );
                    word_len = 0;
                }
                word[word_len] = b'.';
                word_len += 1;
            }
        }
        if count >= max_lines {
            return count;
        }
    }
    wrap_flush_word(
        lines,
        lens,
        &mut count,
        &mut cur,
        &mut cur_len,
        &word[..word_len],
        width,
    );
    if cur_len > 0 {
        wrap_push_line(lines, lens, &mut count, &cur[..cur_len]);
    }
    count
}

impl ExplorerState {
    /// Root listing state at path `\` with no entries loaded.
    pub const fn new() -> Self {
        let mut path = [0u8; PATH_CAP];
        path[0] = b'\\';
        Self {
            entries: [ExplorerEntry::EMPTY; MAX_ENTRIES],
            count: 0,
            selected: None,
            path,
            path_len: 1,
            view: VIEW_DETAILS,
            search: [0; SEARCH_CAP],
            search_len: 0,
        }
    }

    /// Replace the listing: path copied (truncated to capacity;
    /// empty means root), entries capped at `MAX_ENTRIES`,
    /// selection resets to the first entry (none when empty).
    pub fn set_listing(&mut self, path: &[u8], entries: &[ExplorerEntry]) {
        if path.is_empty() {
            self.path = [0; PATH_CAP];
            self.path[0] = b'\\';
            self.path_len = 1;
        } else {
            let n = path.len().min(PATH_CAP);
            self.path[..n].copy_from_slice(&path[..n]);
            // Clear the stale tail of a longer previous path so no
            // ghost bytes linger beyond `path_len`.
            self.path[n..].fill(0);
            self.path_len = n;
        }
        self.count = entries.len().min(MAX_ENTRIES);
        self.entries[..self.count].copy_from_slice(&entries[..self.count]);
        self.entries[self.count..].fill(ExplorerEntry::EMPTY);
        self.selected = if self.count > 0 { Some(0) } else { None };
    }

    pub fn entries(&self) -> &[ExplorerEntry] {
        &self.entries[..self.count]
    }

    pub fn count(&self) -> usize {
        self.count
    }

    /// Current display path (`\`, `\DIR`, `\DIR\SUB`, …).
    pub fn path(&self) -> &[u8] {
        &self.path[..self.path_len]
    }

    /// Current view mode: [`VIEW_DETAILS`] (0) or
    /// [`VIEW_COMPACT`] (1).
    pub fn view(&self) -> u8 {
        self.view
    }

    /// Toggle between Details and Compact view modes (the
    /// command bar's `View` item / [`CommandAction::ToggleView`]).
    /// State only this round: `row_rect`/`ROW_H` are unchanged,
    /// so rendering may ignore the mode until the kernel wires
    /// it through. Preserved across `set_listing`.
    pub fn toggle_view(&mut self) {
        self.view = if self.view == VIEW_DETAILS {
            VIEW_COMPACT
        } else {
            VIEW_DETAILS
        };
    }

    pub fn selected_index(&self) -> Option<usize> {
        self.selected
    }

    pub fn selected_entry(&self) -> Option<&ExplorerEntry> {
        // Guard the empty listing explicitly: `count - 1` would
        // underflow. Via the public API `selected` is only `Some`
        // when `count > 0`, but this must never panic regardless.
        let i = self.selected?;
        if self.count == 0 {
            return None;
        }
        Some(&self.entries[i.min(self.count - 1)])
    }

    /// Select `idx` (clamped to the listing). Returns true when
    /// the selection changed.
    pub fn select_index(&mut self, idx: usize) -> bool {
        if self.count == 0 {
            return false;
        }
        let idx = idx.min(self.count - 1);
        if self.selected == Some(idx) {
            return false;
        }
        self.selected = Some(idx);
        true
    }

    /// Move selection by `delta` with wrap-around. Returns true
    /// when the selection changed.
    pub fn move_selection(&mut self, delta: i32) -> bool {
        if self.count == 0 {
            return false;
        }
        let cur = self.selected.unwrap_or(0) as i64;
        let n = self.count as i64;
        let next = (cur + delta as i64).rem_euclid(n) as usize;
        self.select_index(next)
    }

    /// Type-ahead: select the next entry (searching from just
    /// after the current selection, wrapping) whose name starts
    /// with `byte` (ASCII case-insensitive). Returns true on move.
    pub fn select_first_matching(&mut self, byte: u8) -> bool {
        if self.count == 0 || !byte.is_ascii_graphic() {
            return false;
        }
        let want = byte.to_ascii_uppercase();
        let start = self.selected.map(|i| i + 1).unwrap_or(0);
        for step in 0..self.count {
            let idx = (start + step) % self.count;
            let name = self.entries[idx].name();
            if !name.is_empty() && name[0].to_ascii_uppercase() == want {
                return self.select_index(idx);
            }
        }
        false
    }

    /// Live search query bytes (`search[..search_len]`).
    pub fn search_query(&self) -> &[u8] {
        &self.search[..self.search_len.min(self.search.len())]
    }

    /// Whether a non-empty search query is active.
    pub fn has_search(&self) -> bool {
        !self.search_query().is_empty()
    }

    /// Feed one key-ring byte into the search query. Printable
    /// ASCII (`0x20..=0x7E`) appends (dropped, returning false,
    /// at the [`SEARCH_CAP`] cap); `0x08`/`0x7F` pops the last
    /// byte (false when already empty); every other byte is
    /// ignored. Returns whether the query changed.
    pub fn feed_search(&mut self, b: u8) -> bool {
        let cur = self.search_len.min(self.search.len());
        match b {
            0x20..=0x7E => {
                if cur >= SEARCH_CAP {
                    return false;
                }
                self.search[cur] = b;
                self.search_len = cur + 1;
                true
            }
            0x08 | 0x7F => {
                if cur == 0 {
                    self.search_len = 0;
                    return false;
                }
                self.search_len = cur - 1;
                true
            }
            _ => false,
        }
    }

    /// Clear the search query (bytes and length).
    pub fn clear_search(&mut self) {
        self.search = [0; SEARCH_CAP];
        self.search_len = 0;
    }

    /// First visible row for a viewport of `visible_rows` rows:
    /// scrolls just enough to keep the selection on screen.
    pub fn first_visible(&self, visible_rows: usize) -> usize {
        if visible_rows == 0 || self.count == 0 {
            return 0;
        }
        match self.selected {
            Some(sel) if sel >= visible_rows => sel + 1 - visible_rows,
            _ => 0,
        }
    }

    /// Entry under pixel (x, y) for window frame `win`, honoring
    /// the same scroll offset as rendering. None outside the list
    /// or below the last entry.
    pub fn entry_at(&self, win: ClipRect, x: i32, y: i32) -> Option<usize> {
        let lr = list_rect(win);
        if lr.w <= 0 || lr.h <= 0 {
            return None;
        }
        if x < lr.x || x >= lr.x + lr.w || y < lr.y || y >= lr.y + lr.h {
            return None;
        }
        if y < lr.y + HEADER_H {
            return None; // column header is not an entry
        }
        let visible = visible_rows(win);
        let row_off = ((y - lr.y - HEADER_H) / ROW_H) as usize;
        if row_off >= visible {
            return None; // partial strip below the last full row
        }
        let idx = self.first_visible(visible) + row_off;
        if idx < self.count {
            Some(idx)
        } else {
            None
        }
    }

    /// Handle one key-ring byte. Returns what the kernel should do
    /// next (reload a listing, refresh the preview, repaint).
    pub fn on_key(&mut self, key: u8) -> ExplorerAction {
        match key {
            KEY_UP => {
                if self.move_selection(-1) {
                    ExplorerAction::SelectionChanged
                } else {
                    ExplorerAction::None
                }
            }
            KEY_DOWN | b'\t' => {
                if self.move_selection(1) {
                    ExplorerAction::SelectionChanged
                } else {
                    ExplorerAction::None
                }
            }
            KEY_LEFT => {
                if self.move_selection(-1) {
                    ExplorerAction::SelectionChanged
                } else {
                    ExplorerAction::None
                }
            }
            KEY_RIGHT => {
                if self.move_selection(1) {
                    ExplorerAction::SelectionChanged
                } else {
                    ExplorerAction::None
                }
            }
            KEY_HOME => {
                if self.count > 0 && self.select_index(0) {
                    ExplorerAction::SelectionChanged
                } else {
                    ExplorerAction::None
                }
            }
            KEY_END => {
                if self.count > 0 && self.select_index(self.count - 1) {
                    ExplorerAction::SelectionChanged
                } else {
                    ExplorerAction::None
                }
            }
            KEY_PGUP => {
                if self.move_selection(-5) {
                    ExplorerAction::SelectionChanged
                } else {
                    ExplorerAction::None
                }
            }
            KEY_PGDN => {
                if self.move_selection(5) {
                    ExplorerAction::SelectionChanged
                } else {
                    ExplorerAction::None
                }
            }
            b'\r' | b'\n' => {
                if self.selected_entry().is_some() {
                    ExplorerAction::Activate
                } else {
                    ExplorerAction::None
                }
            }
            0x08 | 0x7F => {
                if self.path_len > 1 {
                    ExplorerAction::GoParent
                } else {
                    ExplorerAction::None
                }
            }
            0x20..=0x7E => {
                if self.select_first_matching(key) {
                    ExplorerAction::SelectionChanged
                } else {
                    ExplorerAction::None
                }
            }
            _ => ExplorerAction::None,
        }
    }

    /// Parent of the current path into `out` (bytes written);
    /// root's parent is root. Truncates only at `out` capacity.
    pub fn parent_path_into(&self, out: &mut [u8]) -> usize {
        if out.is_empty() {
            return 0;
        }
        if self.path_len <= 1 {
            out[0] = b'\\';
            return 1;
        }
        let mut cut = 1usize; // root
        let mut found = false;
        for i in 1..self.path_len {
            if self.path[i] == b'\\' {
                cut = i;
                found = true;
            }
        }
        if !found {
            // Single-component (or root-only) path: parent is root.
            // (Canonical `\<name>` paths land here too, with the
            // same result the old `cut = 1` copy produced.)
            out[0] = b'\\';
            return 1;
        }
        let n = cut.min(out.len());
        out[..n].copy_from_slice(&self.path[..n]);
        n
    }

    /// `path + name` for `entry` into `out` (bytes written),
    /// inserting `\` unless at root. Truncation-safe.
    pub fn child_path_into(&self, entry: &ExplorerEntry, out: &mut [u8]) -> usize {
        let mut n = 0usize;
        for &b in self.path() {
            if n >= out.len() {
                return n;
            }
            out[n] = b;
            n += 1;
        }
        if self.path_len > 1 {
            if n >= out.len() {
                return n;
            }
            out[n] = b'\\';
            n += 1;
        }
        for &b in entry.name() {
            if n >= out.len() {
                return n;
            }
            out[n] = b;
            n += 1;
        }
        n
    }
}

impl Default for ExplorerState {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entry(name: &str, size: u32, is_dir: bool) -> ExplorerEntry {
        let mut e = ExplorerEntry::EMPTY;
        let b = name.as_bytes();
        e.name[..b.len()].copy_from_slice(b);
        e.name_len = b.len();
        e.size = size;
        e.is_dir = is_dir;
        e
    }

    fn sample() -> ExplorerEntry {
        entry("HELLO.TXT", 28, false)
    }

    #[test]
    fn listing_selects_first_and_caps() {
        let mut st = ExplorerState::new();
        assert_eq!(st.path(), b"\\");
        assert_eq!(st.selected_index(), None);
        let mut many = [sample(); 40];
        for (i, e) in many.iter_mut().enumerate() {
            e.size = i as u32;
        }
        st.set_listing(b"\\", &many);
        assert_eq!(st.count(), MAX_ENTRIES);
        assert_eq!(st.selected_index(), Some(0));
        assert_eq!(st.selected_entry().unwrap().size, 0);
        // Empty listing: no selection, nav is a no-op.
        st.set_listing(b"\\", &[]);
        assert_eq!(st.selected_index(), None);
        assert!(!st.move_selection(1));
        assert_eq!(st.on_key(b'\r'), ExplorerAction::None);
    }

    #[test]
    fn navigation_wraps_home_end_page() {
        let mut st = ExplorerState::new();
        st.set_listing(
            b"\\",
            &[
                entry("A.TXT", 1, false),
                entry("B.TXT", 2, false),
                entry("C.TXT", 3, false),
            ],
        );
        assert_eq!(st.on_key(KEY_UP), ExplorerAction::SelectionChanged);
        assert_eq!(st.selected_index(), Some(2)); // wrapped to last
        assert_eq!(st.on_key(KEY_DOWN), ExplorerAction::SelectionChanged);
        assert_eq!(st.selected_index(), Some(0)); // wrapped to first
        assert_eq!(st.on_key(KEY_END), ExplorerAction::SelectionChanged);
        assert_eq!(st.selected_index(), Some(2));
        assert_eq!(st.on_key(KEY_HOME), ExplorerAction::SelectionChanged);
        assert_eq!(st.selected_index(), Some(0));
        assert_eq!(st.on_key(KEY_PGDN), ExplorerAction::SelectionChanged);
        assert_eq!(st.selected_index(), Some(2)); // 0+5 mod 3 = 2
        assert_eq!(st.on_key(b'\t'), ExplorerAction::SelectionChanged);
        assert_eq!(st.selected_index(), Some(0));
        // Unhandled keys: no action, selection untouched.
        assert_eq!(st.on_key(0x1B), ExplorerAction::None);
        assert_eq!(st.on_key(0x03), ExplorerAction::None);
        assert_eq!(st.selected_index(), Some(0));
    }

    #[test]
    fn type_ahead_case_insensitive_wraps() {
        let mut st = ExplorerState::new();
        st.set_listing(
            b"\\",
            &[
                entry("APPLE.TXT", 1, false),
                entry("BANANA.TXT", 2, false),
                entry("berry.bin", 3, false),
                entry("CHERRY.TXT", 4, false),
            ],
        );
        // From APPLE, 'b' finds BANANA (next match after current).
        assert_eq!(st.on_key(b'b'), ExplorerAction::SelectionChanged);
        assert_eq!(st.selected_index(), Some(1));
        // Again: next B is berry (case-insensitive on both sides).
        assert_eq!(st.on_key(b'B'), ExplorerAction::SelectionChanged);
        assert_eq!(st.selected_index(), Some(2));
        // Again: wraps back to BANANA.
        assert_eq!(st.on_key(b'b'), ExplorerAction::SelectionChanged);
        assert_eq!(st.selected_index(), Some(1));
        // No match: none, selection stays.
        assert_eq!(st.on_key(b'z'), ExplorerAction::None);
        assert_eq!(st.selected_index(), Some(1));
    }

    #[test]
    fn activate_and_parent_rules() {
        let mut st = ExplorerState::new();
        st.set_listing(b"\\DIR", &[entry("SUB", 0, true), sample()]);
        assert_eq!(st.on_key(b'\r'), ExplorerAction::Activate);
        assert_eq!(st.on_key(0x08), ExplorerAction::GoParent);
        let mut out = [0u8; 48];
        let n = st.parent_path_into(&mut out);
        assert_eq!(&out[..n], b"\\");
        // At root, Backspace is not GoParent.
        st.set_listing(b"\\", &[sample()]);
        assert_eq!(st.on_key(0x08), ExplorerAction::None);
        let n = st.parent_path_into(&mut out);
        assert_eq!(&out[..n], b"\\");
        // Nested parent cuts at the last separator.
        st.set_listing(b"\\DIR\\SUB", &[sample()]);
        let n = st.parent_path_into(&mut out);
        assert_eq!(&out[..n], b"\\DIR");
    }

    #[test]
    fn child_paths_and_truncation() {
        let mut st = ExplorerState::new();
        let hello = sample();
        let mut out = [0u8; 48];
        let n = st.child_path_into(&hello, &mut out);
        assert_eq!(&out[..n], b"\\HELLO.TXT");
        st.set_listing(b"\\DIR", &[hello]);
        let n = st.child_path_into(&hello, &mut out);
        assert_eq!(&out[..n], b"\\DIR\\HELLO.TXT");
        // Tiny out buffer: truncated prefix, no overrun/panic.
        let mut tiny = [0u8; 4];
        let n = st.child_path_into(&hello, &mut tiny);
        assert_eq!(n, 4);
        assert_eq!(&tiny, b"\\DIR");
        let n = st.parent_path_into(&mut tiny);
        assert_eq!(n, 1);
        assert_eq!(&tiny[..1], b"\\");
    }

    #[test]
    fn toolbar_sidebar_layout_geometry() {
        let win = ClipRect {
            x: 48,
            y: 392,
            w: 640,
            h: 340,
        };
        let tr = toolbar_rect(win);
        assert_eq!(tr.y, win.y + WINDOW_TITLE_H + 28);
        assert_eq!(tr.h, 22);
        // Buttons laid out left-to-right inside the toolbar.
        let b0 = toolbar_button_rect(win, 0);
        let b1 = toolbar_button_rect(win, 1);
        let b2 = toolbar_button_rect(win, 2);
        let b3 = toolbar_button_rect(win, 3);
        assert_eq!((b0.w, b1.w, b2.w, b3.w), (54, 34, 62, 70));
        assert!(b0.x < b1.x && b1.x < b2.x && b2.x < b3.x);
        assert!(b3.x + b3.w <= tr.x + tr.w);
        assert!(toolbar_button_rect(win, 4).is_empty());
        // Sidebar left of the list; details right of the list.
        let sr = sidebar_rect(win);
        let lr = list_rect(win);
        let dr = details_rect(win);
        assert!(sr.x + sr.w <= lr.x);
        assert!(lr.x + lr.w <= dr.x);
        assert_eq!(sr.y, lr.y);
        assert_eq!(sr.h, lr.h);
        assert!(dr.w > 100);
        // Intentional layout retune (was SIDEBAR_W=104 / LIST_W=292,
        // details 212px): sidebar and list each grew, and the 640px
        // window's 624px content budget still leaves the details /
        // preview pane at 184px (>= the 150px floor, and wide enough
        // for the 24-char preview wrap at 6px/char + padding).
        assert_eq!(sr.w, SIDEBAR_W);
        assert_eq!(lr.w, LIST_W);
        assert_eq!(dr.w, 184);
        assert!(dr.w >= 150);
        assert_eq!(sr.w + 8 + lr.w + 8 + dr.w, win.w - 16);
        assert_eq!(lr.x, sr.x + sr.w + 8);
        assert_eq!(dr.x, lr.x + lr.w + 8);
        assert_eq!(dr.x + dr.w, win.x + win.w - 8);
        // Path bar above toolbar above content: no overlaps.
        let pb = path_bar_rect(win);
        assert!(pb.y + pb.h <= tr.y);
        assert!(tr.y + tr.h <= sr.y);
        // Sidebar items stack inside the sidebar. Five items now
        // (Quick Access/Desktop/C:\/RamDisk/Wallpapers): item 3
        // (RamDisk) and item 4 (Wallpapers) exist — the old
        // `sidebar_item_rect(win, 3).is_empty()` assertion is
        // stale; the first empty index is SIDEBAR_ITEMS (5).
        let i0 = sidebar_item_rect(win, 0);
        let i2 = sidebar_item_rect(win, 2);
        let i4 = sidebar_item_rect(win, 4);
        assert!(i0.y >= sr.y && i2.y + i2.h <= sr.y + sr.h);
        assert!(i4.y >= sr.y && i4.y + i4.h <= sr.y + sr.h);
        assert!(!sidebar_item_rect(win, 3).is_empty());
        assert!(sidebar_item_rect(win, SIDEBAR_ITEMS).is_empty());
        // Degenerate window: empty rects, no panic.
        let degen = ClipRect {
            x: 0,
            y: 0,
            w: 20,
            h: 20,
        };
        assert!(toolbar_rect(degen).w >= 0);
        assert!(list_rect(degen).is_empty() || list_rect(degen).h == 0);
        assert!(sidebar_item_rect(degen, 0).w <= degen.w);
    }

    #[test]
    fn wrap_text_words_newlines_and_sanitize() {
        let mut lines = [[0u8; 32]; 9];
        let mut lens = [0usize; 9];
        let n = wrap_text_into(b"hello from virtio-blk FAT32", 24, &mut lines, &mut lens);
        assert_eq!(n, 2);
        assert_eq!(&lines[0][..lens[0]], b"hello from virtio-blk");
        assert_eq!(&lines[1][..lens[1]], b"FAT32");
        // Long word hard-splits at width.
        let n = wrap_text_into(b"abcdefghijklmnopqrst", 10, &mut lines, &mut lens);
        assert_eq!(n, 2);
        assert_eq!(&lines[0][..lens[0]], b"abcdefghij");
        assert_eq!(&lines[1][..lens[1]], b"klmnopqrst");
        // Tab = break, control byte = '.', LF = forced break, CR ignored.
        let n = wrap_text_into(b"ab\tcd\x01ef\r\ngh", 24, &mut lines, &mut lens);
        assert_eq!(n, 2);
        assert_eq!(&lines[0][..lens[0]], b"ab cd.ef");
        assert_eq!(&lines[1][..lens[1]], b"gh");
        // Empty / zero-width inputs are safe no-ops.
        assert_eq!(wrap_text_into(b"", 24, &mut lines, &mut lens), 0);
        assert_eq!(wrap_text_into(b"hello", 0, &mut lines, &mut lens), 0);
        // Line cap honored.
        let mut two = [[0u8; 32]; 2];
        let mut two_lens = [0usize; 2];
        let n = wrap_text_into(b"one two three four five six", 5, &mut two, &mut two_lens);
        assert_eq!(n, 2);
    }

    #[test]
    fn hit_testing_and_scroll_window() {
        let win = ClipRect {
            x: 48,
            y: 392,
            w: 640,
            h: 340,
        };
        let mut st = ExplorerState::new();
        let mut entries = [sample(); MAX_ENTRIES];
        for (i, e) in entries.iter_mut().enumerate() {
            e.size = i as u32;
        }
        st.set_listing(b"\\", &entries);
        let lr = list_rect(win);
        // Title bar / path bar / details pane are not list hits.
        assert_eq!(st.entry_at(win, lr.x + 1, win.y + 4), None);
        assert_eq!(
            st.entry_at(win, win.x + 8, win.y + WINDOW_TITLE_H + 8),
            None
        );
        let dr = details_rect(win);
        assert_eq!(st.entry_at(win, dr.x + 2, dr.y + 2), None);
        // Column header is not an entry; first data row below it hits.
        assert_eq!(st.entry_at(win, lr.x + 5, lr.y + 2), None);
        assert_eq!(st.entry_at(win, lr.x + 5, lr.y + HEADER_H + 2), Some(0));
        assert_eq!(
            st.entry_at(win, lr.x + 5, lr.y + HEADER_H + ROW_H + 2),
            Some(1)
        );
        // Last full row hits; the partial strip below it does not.
        let vis = visible_rows(win);
        assert_eq!(
            st.entry_at(
                win,
                lr.x + 5,
                lr.y + HEADER_H + (vis as i32 - 1) * ROW_H + 2
            ),
            Some(vis - 1)
        );
        assert_eq!(st.entry_at(win, lr.x + 5, lr.y + lr.h - 1), None);
        // Scroll: selecting the last entry pushes it into view.
        assert!(st.select_index(31));
        let visible = visible_rows(win);
        let first = st.first_visible(visible);
        assert!(first > 0 && first + visible > 31);
        assert_eq!(st.entry_at(win, lr.x + 5, lr.y + HEADER_H + 2), Some(first));
        // Header/status rects: inside the window, non-overlapping.
        let hr = header_rect(win);
        assert_eq!(hr.y, lr.y);
        assert_eq!(hr.h, HEADER_H);
        let sb = status_bar_rect(win);
        assert_eq!(sb.y + sb.h, win.y + win.h - 8);
        assert!(lr.y + lr.h <= sb.y);
        // Row rects are inside the list rect.
        let rr = row_rect(win, 0);
        assert_eq!(rr.x, lr.x);
        assert_eq!(rr.w, lr.w);
        assert_eq!(rr.h, ROW_H);
        // Path bar sits above the list, overlapping neither.
        let pb = path_bar_rect(win);
        assert!(pb.y + pb.h <= lr.y);
        assert!(pb.w > 0 && dr.w > 0);
        // Retuned geometry (see toolbar_sidebar_layout_geometry):
        // the details pane starts right of the widened list and is
        // still >=150px wide in the 640px window, so clicks on it
        // (asserted None above) can never alias list rows.
        assert_eq!(dr.w, win.w - 16 - SIDEBAR_W - 8 - LIST_W - 8);
        assert!(dr.w >= 150);
        assert_eq!(dr.x, lr.x + lr.w + 8);
        // Degenerate window: no hits, no panic.
        let degen = ClipRect {
            x: 0,
            y: 0,
            w: 10,
            h: 10,
        };
        assert_eq!(st.entry_at(degen, 5, 5), None);
        assert!(row_rect(degen, 3).is_empty());
    }

    #[test]
    fn entry_icon_scheme() {
        // Directory wins over any extension.
        assert_eq!(entry_icon(&entry("SUB", 0, true)), b'D');
        assert_eq!(entry_icon(&entry("X.TXT", 0, true)), b'D');
        assert_eq!(entry_icon(&entry("", 0, true)), b'D');
        // Text-like extensions, case-insensitive.
        assert_eq!(entry_icon(&entry("HELLO.TXT", 1, false)), b'T');
        assert_eq!(entry_icon(&entry("readme.txt", 1, false)), b'T');
        assert_eq!(entry_icon(&entry("NOTES.Md", 1, false)), b'T');
        assert_eq!(entry_icon(&entry("A.LOG", 1, false)), b'T');
        assert_eq!(entry_icon(&entry("DATA.CSV", 1, false)), b'T');
        assert_eq!(entry_icon(&entry(".TXT", 1, false)), b'T');
        // Binary-like extensions, case-insensitive.
        assert_eq!(entry_icon(&entry("A.BIN", 1, false)), b'B');
        assert_eq!(entry_icon(&entry("run.exe", 1, false)), b'B');
        assert_eq!(entry_icon(&entry("X.DLL", 1, false)), b'B');
        assert_eq!(entry_icon(&entry("DISK.IMG", 1, false)), b'B');
        // Final extension only for multi-dot names.
        assert_eq!(entry_icon(&entry("A.TAR.BIN", 1, false)), b'B');
        assert_eq!(entry_icon(&entry("A.TAR.TXT", 1, false)), b'T');
        // Plain-file fallback: unknown extension, no extension
        // (either case), trailing dot, empty name.
        assert_eq!(entry_icon(&entry("A.XYZ", 1, false)), b'F');
        assert_eq!(entry_icon(&entry("README", 1, false)), b'F');
        assert_eq!(entry_icon(&entry("readme", 1, false)), b'F');
        assert_eq!(entry_icon(&entry("FILE.", 1, false)), b'F');
        assert_eq!(entry_icon(&entry("", 1, false)), b'F');
    }

    #[test]
    fn robustness_guards() {
        // selected_entry must not underflow-panic on an (invariant-
        // breaking) empty listing with a stale selection.
        let mut st = ExplorerState::new();
        st.count = 0;
        st.selected = Some(3);
        assert_eq!(st.selected_entry(), None);

        // Huge row indices saturate far below the window instead
        // of overflowing (the old `idx as i32 * ROW_H` panicked in
        // debug builds).
        let win = ClipRect {
            x: 48,
            y: 392,
            w: 640,
            h: 340,
        };
        assert!(row_rect(win, usize::MAX).y > win.y + win.h);
        assert!(row_rect(win, 1_000_000).y > win.y + win.h);

        // A shorter replacement path leaves no ghost tail bytes.
        st.set_listing(b"\\LONGNAME", &[sample()]);
        st.set_listing(b"\\AB", &[sample()]);
        assert_eq!(st.path(), b"\\AB");
        assert!(st.path[3..].iter().all(|&b| b == 0));

        // Parent of a separator-less (relative) path is root, not
        // a 1-byte truncation of the name.
        let mut out = [0u8; 48];
        st.set_listing(b"DIR", &[sample()]);
        let n = st.parent_path_into(&mut out);
        assert_eq!(&out[..n], b"\\");
    }

    fn seg<'a>(text: &'a [[u8; 13]], lens: &'a [usize], i: usize) -> &'a [u8] {
        &text[i][..lens[i]]
    }

    #[test]
    fn path_segments_root_one_level_and_nested() {
        let mut text = [[0xFFu8; 13]; 8];
        let mut lens = [99usize; 8];
        // Root: exactly one segment, the single backslash.
        let n = path_segments(b"\\", &mut text, &mut lens);
        assert_eq!(n, 1);
        assert_eq!(seg(&text, &lens, 0), b"\\");
        // Buffers are zero-filled past the segment text.
        assert!(text[0][1..].iter().all(|&b| b == 0));
        // Empty path is root too (as in ExplorerState::set_listing).
        let n = path_segments(b"", &mut text, &mut lens);
        assert_eq!(n, 1);
        assert_eq!(seg(&text, &lens, 0), b"\\");
        // One level below root.
        let n = path_segments(b"\\DIR", &mut text, &mut lens);
        assert_eq!(n, 2);
        assert_eq!(seg(&text, &lens, 0), b"\\");
        assert_eq!(seg(&text, &lens, 1), b"DIR");
        // Nested path keeps the root segment first.
        let n = path_segments(b"\\DIR\\SUB\\FILE.TXT", &mut text, &mut lens);
        assert_eq!(n, 4);
        assert_eq!(seg(&text, &lens, 0), b"\\");
        assert_eq!(seg(&text, &lens, 1), b"DIR");
        assert_eq!(seg(&text, &lens, 2), b"SUB");
        assert_eq!(seg(&text, &lens, 3), b"FILE.TXT");
        // Trailing separator adds no empty segment; repeated
        // separators collapse the same way.
        let n = path_segments(b"\\DIR\\SUB\\", &mut text, &mut lens);
        assert_eq!(n, 3);
        assert_eq!(seg(&text, &lens, 2), b"SUB");
        let n = path_segments(b"\\DIR\\\\SUB", &mut text, &mut lens);
        assert_eq!(n, 3);
        assert_eq!(seg(&text, &lens, 2), b"SUB");
        // Relative path: components only, no root segment.
        let n = path_segments(b"DIR\\SUB", &mut text, &mut lens);
        assert_eq!(n, 2);
        assert_eq!(seg(&text, &lens, 0), b"DIR");
        assert_eq!(seg(&text, &lens, 1), b"SUB");
    }

    #[test]
    fn path_segments_truncation_and_caps() {
        let mut text = [[0xFFu8; 13]; 8];
        let mut lens = [0usize; 8];
        // Long segment truncates to PATH_SEGMENT_MAX (12) bytes.
        let n = path_segments(b"\\VERYLONGDIRECTORYNAME\\F.TXT", &mut text, &mut lens);
        assert_eq!(n, 3);
        assert_eq!(seg(&text, &lens, 1), b"VERYLONGDIRE");
        assert_eq!(lens[1], PATH_SEGMENT_MAX);
        assert_eq!(text[1][PATH_SEGMENT_MAX], 0); // zero-filled tail
        assert_eq!(seg(&text, &lens, 2), b"F.TXT");
        // Exactly-12 segment survives whole; 13th byte drops.
        let n = path_segments(b"\\ABCDEFGHIJKLM", &mut text, &mut lens);
        assert_eq!(n, 2);
        assert_eq!(seg(&text, &lens, 1), b"ABCDEFGHIJKL");
        // Output capacity is min(text, lens); zero capacity is 0.
        let mut small_text = [[0u8; 13]; 2];
        let mut small_lens = [0usize; 2];
        let n = path_segments(b"\\A\\B\\C\\D", &mut small_text, &mut small_lens);
        assert_eq!(n, 2);
        assert_eq!(seg(&small_text, &small_lens, 1), b"A");
        let mut one_lens = [0usize; 1];
        let n = path_segments(b"\\A\\B", &mut small_text, &mut one_lens);
        assert_eq!(n, 1);
        assert_eq!(path_segments(b"\\A", &mut [], &mut []), 0);
    }

    #[test]
    fn details_lines_fit_standard_window_and_boundaries() {
        let win = ClipRect {
            x: 48,
            y: 392,
            w: 640,
            h: 340,
        };
        let dr = details_rect(win);
        // Standard 640x340: pane 222px tall (36px title bar), first
        // line at +24, 12px pitch -> (222 - 24) / 12 = 16 fully
        // fitting lines (16th ends at 216, 6px slack; a 17th slot
        // would end at 228 > 222 and not fit).
        assert_eq!(dr.h, 222);
        assert_eq!(DETAILS_FIRST_LINE_OFFSET, DETAILS_HEADER_H + 6);
        assert_eq!(details_lines_fit(&dr), 16);
        let last_top = DETAILS_FIRST_LINE_OFFSET + 15 * DETAILS_LINE_H;
        assert!(last_top + DETAILS_LINE_H <= dr.h);
        // Boundaries: a line counts only with its full 12px slot.
        let at = |h: i32| {
            details_lines_fit(&ClipRect {
                x: 0,
                y: 0,
                w: 184,
                h,
            })
        };
        assert_eq!(at(0), 0);
        assert_eq!(at(-10), 0);
        assert_eq!(at(DETAILS_FIRST_LINE_OFFSET), 0);
        assert_eq!(at(DETAILS_FIRST_LINE_OFFSET + DETAILS_LINE_H - 1), 0);
        assert_eq!(at(DETAILS_FIRST_LINE_OFFSET + DETAILS_LINE_H), 1);
        assert_eq!(at(DETAILS_FIRST_LINE_OFFSET + 2 * DETAILS_LINE_H - 1), 1);
        assert_eq!(at(DETAILS_FIRST_LINE_OFFSET + 2 * DETAILS_LINE_H), 2);
    }

    #[test]
    fn size_column_x_and_row_text_rect_match_kernel() {
        let win = ClipRect {
            x: 48,
            y: 392,
            w: 640,
            h: 340,
        };
        let lr = list_rect(win);
        // Size column: the rightmost 58px of the list.
        assert_eq!(size_column_x(&win), lr.x + lr.w - SIZE_COLUMN_OFFSET);
        assert_eq!(SIZE_COLUMN_OFFSET, 58);
        assert_eq!(size_column_x(&win), 430);
        let rr0 = row_rect(win, 0);
        assert_eq!(size_column_x(&win), rr0.x + rr0.w - 58);
        // Row text: 4px left inset (kernel text origin), full row
        // height, right edge exactly at the Size column.
        let rt0 = row_text_rect(win, 0);
        assert_eq!(rt0.x, rr0.x + 4);
        assert_eq!(rt0.y, rr0.y);
        assert_eq!(rt0.h, ROW_H);
        assert_eq!(rt0.x + rt0.w, size_column_x(&win));
        assert_eq!(rt0.w, lr.w - 4 - SIZE_COLUMN_OFFSET);
        // Next visible row shifts down by exactly one ROW_H.
        let rt1 = row_text_rect(win, 1);
        assert_eq!(rt1.x, rt0.x);
        assert_eq!(rt1.y, rt0.y + ROW_H);
        // Degenerate window: empty, no panic.
        let degen = ClipRect {
            x: 0,
            y: 0,
            w: 10,
            h: 10,
        };
        assert!(row_text_rect(degen, 0).is_empty());
    }

    #[test]
    fn sidebar_selected_item_encoding() {
        // All (on_ram x at_root) combos under the new 5-item
        // mapping: RamDisk wins regardless of depth (3); on C:\,
        // Quick Access at root (0), C:\ below it (2). (Indices
        // shifted from the old 0/1/2 scheme when Desktop took 1.)
        assert_eq!(sidebar_selected_item(true, true), SIDEBAR_ITEM_RAMDISK);
        assert_eq!(sidebar_selected_item(true, true), 3);
        assert_eq!(sidebar_selected_item(true, false), SIDEBAR_ITEM_RAMDISK);
        assert_eq!(sidebar_selected_item(true, false), 3);
        assert_eq!(
            sidebar_selected_item(false, true),
            SIDEBAR_ITEM_QUICK_ACCESS
        );
        assert_eq!(sidebar_selected_item(false, true), 0);
        assert_eq!(sidebar_selected_item(false, false), SIDEBAR_ITEM_C_DRIVE);
        assert_eq!(sidebar_selected_item(false, false), 2);
        // Desktop (1) / Wallpapers (4) are never auto-selected:
        // the helper sees only on_ram/at_root.
        for &(on_ram, at_root) in &[(true, true), (true, false), (false, true), (false, false)] {
            let sel = sidebar_selected_item(on_ram, at_root);
            assert_ne!(sel, SIDEBAR_ITEM_DESKTOP);
            assert_ne!(sel, SIDEBAR_ITEM_WALLPAPERS);
            assert!(sel < SIDEBAR_ITEMS);
        }
        // Indices are the documented 0/1/2/3/4, distinct and in range.
        assert_eq!(
            (
                SIDEBAR_ITEM_QUICK_ACCESS,
                SIDEBAR_ITEM_DESKTOP,
                SIDEBAR_ITEM_C_DRIVE,
                SIDEBAR_ITEM_RAMDISK,
                SIDEBAR_ITEM_WALLPAPERS
            ),
            (0, 1, 2, 3, 4)
        );
        assert_eq!(SIDEBAR_ITEMS, 5);
        assert!(SIDEBAR_ITEM_WALLPAPERS < SIDEBAR_ITEMS);
    }

    #[test]
    fn sidebar_five_items_geometry() {
        let win = ClipRect {
            x: 48,
            y: 392,
            w: 640,
            h: 340,
        };
        let sr = sidebar_rect(win);
        assert_eq!(SIDEBAR_ITEMS, 5);
        let mut prev_bottom = sr.y;
        for idx in 0..SIDEBAR_ITEMS {
            let r = sidebar_item_rect(win, idx);
            assert!(!r.is_empty(), "item {idx} must exist");
            assert_eq!(r.x, sr.x);
            assert_eq!(r.w, sr.w);
            assert_eq!(r.y, sr.y + 4 + idx as i32 * 24);
            assert_eq!(r.h, 20);
            // Inside the sidebar rect, stacked without overlap.
            assert!(r.y >= sr.y && r.y + r.h <= sr.y + sr.h, "item {idx}");
            assert!(r.y >= prev_bottom);
            prev_bottom = r.y + r.h;
        }
        // Item 4 (Wallpapers) explicitly inside; 5+ empty.
        let i4 = sidebar_item_rect(win, 4);
        assert!(i4.y + i4.h <= sr.y + sr.h);
        assert!(sidebar_item_rect(win, 5).is_empty());
        assert!(sidebar_item_rect(win, usize::MAX).is_empty());
    }

    #[test]
    fn command_bar_rects_and_hit_testing() {
        let win = ClipRect {
            x: 48,
            y: 392,
            w: 640,
            h: 340,
        };
        assert_eq!(
            COMMANDS,
            ["New", "Copy", "Move", "Delete", "Refresh", "View"]
        );
        assert_eq!(COMMAND_COUNT, COMMANDS.len());
        assert_eq!(command_action(0), Some(CommandAction::New));
        assert_eq!(command_action(1), Some(CommandAction::Copy));
        assert_eq!(command_action(2), Some(CommandAction::Move));
        assert_eq!(command_action(3), Some(CommandAction::Delete));
        assert_eq!(command_action(4), Some(CommandAction::Refresh));
        assert_eq!(command_action(5), Some(CommandAction::ToggleView));
        assert_eq!(command_action(6), None);
        let tr = toolbar_rect(win);
        // Widths: label_len*6+16 -> New 34, Copy/Move/View 40,
        // Delete 52, Refresh 58 (total 294 incl. 6px gaps).
        let widths: [i32; 6] = [34, 40, 40, 52, 58, 40];
        let mut rects = [empty_rect(); 6];
        for i in 0..6 {
            let r = command_rect(win, i);
            rects[i] = r;
            assert_eq!(r.w, widths[i], "width {i}");
            assert_eq!(r.y, tr.y);
            assert_eq!(r.h, tr.h);
            // Inside the toolbar rect.
            assert!(r.x >= tr.x && r.x + r.w <= tr.x + tr.w, "inside {i}");
            assert!(r.y >= tr.y && r.y + r.h <= tr.y + tr.h);
        }
        assert_eq!(rects[0].x, tr.x);
        for i in 0..5 {
            // Ordered, non-overlapping, exactly 6px gaps.
            assert!(rects[i].x + rects[i].w <= rects[i + 1].x);
            assert_eq!(rects[i + 1].x, rects[i].x + rects[i].w + 6);
        }
        // All six fit comfortably in the standard 640px window.
        assert!(rects[5].x + rects[5].w <= tr.x + tr.w);
        assert_eq!(rects[5].x + rects[5].w, tr.x + 294);
        // Legacy toolbar buttons still work alongside.
        assert_eq!(toolbar_button_rect(win, 3).w, 70);
        // Out-of-range: empty rects, no hit.
        assert!(command_rect(win, 6).is_empty());
        assert!(command_rect(win, usize::MAX).is_empty());
        // Hit-test: centres and last-inside-pixel hit their item.
        for i in 0..6 {
            let r = rects[i];
            assert_eq!(command_at(win, r.x + r.w / 2, r.y + r.h / 2), Some(i));
            assert_eq!(command_at(win, r.x, r.y), Some(i));
            assert_eq!(command_at(win, r.x + r.w - 1, r.y + r.h - 1), Some(i));
            // Half-open right/bottom edges miss this item.
            assert_ne!(command_at(win, r.x + r.w, r.y + 1), Some(i));
        }
        // Misses: the 6px gap, above/below/left of the toolbar,
        // and just past the last item.
        assert_eq!(
            command_at(win, rects[0].x + rects[0].w + 3, rects[0].y + 2),
            None
        );
        assert_eq!(command_at(win, rects[0].x + 2, tr.y - 1), None);
        assert_eq!(command_at(win, rects[0].x + 2, tr.y + tr.h), None);
        assert_eq!(command_at(win, tr.x - 1, tr.y + 2), None);
        assert_eq!(
            command_at(win, rects[5].x + rects[5].w, rects[5].y + 2),
            None
        );
        assert_eq!(command_at(win, tr.x + tr.w - 1, tr.y + 2), None);
        // Degenerate window: no hits, no panic.
        let degen = ClipRect {
            x: 0,
            y: 0,
            w: 10,
            h: 10,
        };
        assert!(command_rect(degen, 0).is_empty());
        assert_eq!(command_at(degen, 0, 0), None);
    }

    #[test]
    fn view_toggle_default_and_roundtrip() {
        assert_eq!(VIEW_DETAILS, 0);
        assert_eq!(VIEW_COMPACT, 1);
        let mut st = ExplorerState::new();
        // Default is Details; Default::default() agrees.
        assert_eq!(st.view(), VIEW_DETAILS);
        assert_eq!(ExplorerState::default().view(), VIEW_DETAILS);
        st.toggle_view();
        assert_eq!(st.view(), VIEW_COMPACT);
        // Toggling twice returns to Details.
        st.toggle_view();
        assert_eq!(st.view(), VIEW_DETAILS);
        st.toggle_view();
        assert_eq!(st.view(), VIEW_COMPACT);
        // Listing replacement preserves the view mode.
        st.set_listing(b"\\", &[sample()]);
        assert_eq!(st.view(), VIEW_COMPACT);
        assert_eq!(st.count(), 1);
        // Row geometry is (deliberately) unaffected this round:
        // row_rect still uses ROW_H in both modes (the kernel
        // may ignore `view()` until it wires compact heights).
        let win = ClipRect {
            x: 48,
            y: 392,
            w: 640,
            h: 340,
        };
        assert_eq!(row_rect(win, 0).h, ROW_H);
        assert_eq!(row_rect(win, 1).y, row_rect(win, 0).y + ROW_H);
    }

    #[test]
    fn proportional_list_details_widths_640_1280_and_tiny() {
        // Canonical 640px window: unchanged exact budget —
        // sidebar 116 / list 308 / details 184. avail = 492,
        // details = clamp(492*3/8 = 184, 184, 320) = 184,
        // list = 492 - 184 = 308 == LIST_W.
        let win640 = ClipRect {
            x: 48,
            y: 392,
            w: 640,
            h: 340,
        };
        let sr = sidebar_rect(win640);
        let lr = list_rect(win640);
        let dr = details_rect(win640);
        assert_eq!(sr.w, 116);
        assert_eq!(lr.w, 308);
        assert_eq!(lr.w, LIST_W);
        assert_eq!(dr.w, 184);
        assert_eq!(dr.x + dr.w, win640.x + win640.w - 8);

        // Maximized 1280px window: avail = 1132,
        // details = clamp(1132*3/8 = 424, 184, 320) = 320,
        // list = 1132 - 320 = 812.
        let win1280 = ClipRect {
            x: 0,
            y: 0,
            w: 1280,
            h: 800,
        };
        let sr = sidebar_rect(win1280);
        let lr = list_rect(win1280);
        let dr = details_rect(win1280);
        assert_eq!(sr.w, SIDEBAR_W);
        assert_eq!(lr.w, 812);
        assert_eq!(dr.w, 320);
        assert_eq!(lr.x, win1280.x + 8 + SIDEBAR_W + 8);
        assert_eq!(dr.x, lr.x + lr.w + 8);
        assert_eq!(dr.x + dr.w, win1280.x + win1280.w - 8);
        assert_eq!(sr.w + 8 + lr.w + 8 + dr.w, win1280.w - 16);

        // Tiny widths: saturating, no panic, no negative width.
        for w in [0, 8, 40] {
            let tiny = ClipRect {
                x: 0,
                y: 0,
                w,
                h: 100,
            };
            assert!(sidebar_rect(tiny).w >= 0, "sidebar w={w}");
            assert!(list_rect(tiny).w >= 0, "list w={w}");
            assert!(details_rect(tiny).w >= 0, "details w={w}");
            assert_eq!(list_rect(tiny).w, 0, "list w={w}");
            // Column helpers must not panic either.
            let _ = date_column_x(&tiny);
            let _ = type_column_x(&tiny);
            let _ = size_column_x(&tiny);
        }
    }

    #[test]
    fn column_helpers_monotonic_inside_list() {
        let wins = [
            ClipRect {
                x: 48,
                y: 392,
                w: 640,
                h: 340,
            },
            ClipRect {
                x: 0,
                y: 0,
                w: 1280,
                h: 800,
            },
        ];
        for win in wins {
            let lr = list_rect(win);
            let date = date_column_x(&win);
            let typ = type_column_x(&win);
            let size = size_column_x(&win);
            assert_eq!(date, lr.x + lr.w * 42 / 100, "date w={}", win.w);
            assert_eq!(typ, lr.x + lr.w * 64 / 100, "type w={}", win.w);
            assert_eq!(size, lr.x + lr.w - 58, "size w={}", win.w);
            // Name (list left edge) < Date < Type < Size < right edge.
            assert!(lr.x < date && date < typ && typ < size, "w={}", win.w);
            assert!(size < lr.x + lr.w, "w={}", win.w);
            for col in [date, typ, size] {
                assert!(col >= lr.x && col < lr.x + lr.w, "w={} col={col}", win.w);
            }
        }
        // Exact offsets at 640px (list 308): date +129 (10-char
        // YYYY-MM-DD = 60px ends +189, clear of Type), type +197
        // (53px of type labels before Size), size +250.
        let win640 = wins[0];
        let lr = list_rect(win640);
        assert_eq!(date_column_x(&win640), lr.x + 129);
        assert_eq!(type_column_x(&win640), lr.x + 197);
        assert_eq!(size_column_x(&win640), lr.x + 250);
        assert_eq!(size_column_x(&win640) - type_column_x(&win640), 53);
        // Exact offsets at 1280px (list 812): date +341, type +519,
        // size +754.
        let win1280 = wins[1];
        let lr = list_rect(win1280);
        assert_eq!(date_column_x(&win1280), lr.x + 341);
        assert_eq!(type_column_x(&win1280), lr.x + 519);
        assert_eq!(size_column_x(&win1280), lr.x + 754);
    }

    #[test]
    fn entry_type_label_scheme() {
        // Directory wins over any extension.
        assert_eq!(entry_type_label(&entry("SUB", 0, true)), "Folder");
        assert_eq!(entry_type_label(&entry("X.TXT", 0, true)), "Folder");
        assert_eq!(entry_type_label(&entry("X.BMP", 0, true)), "Folder");
        // BMP / TXT, case-insensitive.
        assert_eq!(entry_type_label(&entry("A.BMP", 1, false)), "BMP File");
        assert_eq!(entry_type_label(&entry("a.bmp", 1, false)), "BMP File");
        assert_eq!(entry_type_label(&entry("A.Bmp", 1, false)), "BMP File");
        assert_eq!(entry_type_label(&entry("HELLO.TXT", 1, false)), "TXT File");
        assert_eq!(entry_type_label(&entry("readme.txt", 1, false)), "TXT File");
        assert_eq!(entry_type_label(&entry("A.Txt", 1, false)), "TXT File");
        // Final extension only for multi-dot names.
        assert_eq!(entry_type_label(&entry("A.TAR.BMP", 1, false)), "BMP File");
        assert_eq!(entry_type_label(&entry("A.BMP.TXT", 1, false)), "TXT File");
        // Plain-file fallback: unknown/no extension, trailing dot, empty.
        assert_eq!(entry_type_label(&entry("A.XYZ", 1, false)), "File");
        assert_eq!(entry_type_label(&entry("README", 1, false)), "File");
        assert_eq!(entry_type_label(&entry("FILE.", 1, false)), "File");
        assert_eq!(entry_type_label(&entry("", 1, false)), "File");
    }

    #[test]
    fn search_feed_pop_cap_control_and_clear() {
        let mut st = ExplorerState::new();
        assert_eq!(SEARCH_CAP, 24);
        assert_eq!(st.search_len, 0);
        assert_eq!(st.search_query(), b"");
        assert!(!st.has_search());
        assert_eq!(ExplorerState::default().search_len, 0);
        assert!(!ExplorerState::default().has_search());

        // Printable appends report the change.
        assert!(st.feed_search(b'h'));
        assert!(st.feed_search(b'i'));
        assert!(st.feed_search(b' '));
        assert_eq!(st.search_query(), b"hi ");
        assert!(st.has_search());

        // Control / non-printable bytes are ignored (unchanged).
        for b in [0x00u8, 0x03, 0x1B, b'\r', b'\n', b'\t', 0x80, 0xFF] {
            assert!(!st.feed_search(b), "byte {b:#04x}");
        }
        assert_eq!(st.search_query(), b"hi ");

        // Backspace and DEL both pop; popping an empty query is false.
        assert!(st.feed_search(0x08));
        assert_eq!(st.search_query(), b"hi");
        assert!(st.feed_search(0x7F));
        assert!(st.feed_search(0x7F));
        assert_eq!(st.search_query(), b"");
        assert!(!st.has_search());
        assert!(!st.feed_search(0x08));
        assert!(!st.feed_search(0x7F));

        // Cap: the 25th printable byte is dropped (false).
        for _ in 0..SEARCH_CAP {
            assert!(st.feed_search(b'a'));
        }
        assert_eq!(st.search_len, SEARCH_CAP);
        assert_eq!(st.search_query().len(), SEARCH_CAP);
        assert!(!st.feed_search(b'b'));
        assert_eq!(st.search_len, SEARCH_CAP);
        assert_eq!(st.search_query()[SEARCH_CAP - 1], b'a');
        // Pop frees a slot again.
        assert!(st.feed_search(0x08));
        assert!(st.feed_search(b'b'));
        assert_eq!(st.search_query()[SEARCH_CAP - 1], b'b');

        // Clear resets bytes and length.
        st.clear_search();
        assert_eq!(st.search_len, 0);
        assert_eq!(st.search_query(), b"");
        assert!(!st.has_search());
        assert!(st.search.iter().all(|&b| b == 0));
        // Clearing an already-empty query is a harmless no-op.
        st.clear_search();
        assert!(!st.has_search());
    }

    #[test]
    fn entry_matches_query_substring_cases() {
        let e = entry("HELLO.TXT", 1, false);
        // Empty query matches everything.
        assert!(entry_matches_query(&e, b""));
        // Substring mid-name, and case-insensitive on both sides.
        assert!(entry_matches_query(&e, b"ELL"));
        assert!(entry_matches_query(&e, b"llo.t"));
        assert!(entry_matches_query(&e, b"hello.txt"));
        assert!(entry_matches_query(&e, b"HELLO.TXT"));
        assert!(entry_matches_query(&e, b"o.T"));
        // No match.
        assert!(!entry_matches_query(&e, b"XYZ"));
        assert!(!entry_matches_query(&e, b"HELLOX"));
        // Query longer than the name never matches.
        assert!(!entry_matches_query(&e, b"HELLO.TXTX"));
        assert!(!entry_matches_query(&e, b"HELLO.TXTT"));
        // Empty name: only the empty query matches.
        let empty = entry("", 0, false);
        assert!(entry_matches_query(&empty, b""));
        assert!(!entry_matches_query(&empty, b"A"));
        // Works against a live search_query().
        let mut st = ExplorerState::new();
        for b in b"ell" {
            assert!(st.feed_search(*b));
        }
        assert!(entry_matches_query(&e, st.search_query()));
    }
}
