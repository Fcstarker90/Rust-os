//! Event Viewer: a filterable viewer over the kernel event log
//! (the `hal::serial` line ring, fed by every serial write).
//! Pure state/logic (host-tested) plus Obsidian Glass rendering.
//! The kernel feeds snapshots of the ring; this module classifies
//! lines into subsystems, filters, selects, and draws.

use crate::fb::{PixelSink, WINDOW_TITLE_H};
use crate::gdi::ClipRect;
use crate::rf_gfx::{
    draw_text_aa_clipped, draw_text_ellipsis, draw_text_vcenter, fill_rounded_rect_blend,
    stroke_rounded_rect_blend,
};
use crate::rf_theme::RfPalette;

/// Maximum entries retained in the viewer snapshot.
pub const MAX_EVENTS: usize = 96;
/// Max text bytes per entry (matches the hal log line cap).
pub const LINE_MAX: usize = 96;

/// Subsystem category derived from the log line prefix.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EvCategory {
    Boot,
    Desktop,
    Gta,
    Kernel,
    Network,
    Storage,
}

impl EvCategory {
    pub const ALL: [EvCategory; 6] = [
        Self::Boot,
        Self::Desktop,
        Self::Gta,
        Self::Kernel,
        Self::Network,
        Self::Storage,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Self::Boot => "Boot",
            Self::Desktop => "Desktop",
            Self::Gta => "GTA III",
            Self::Kernel => "Kernel",
            Self::Network => "Network",
            Self::Storage => "Storage",
        }
    }

    pub fn color(self, pal: &RfPalette) -> u32 {
        match self {
            Self::Boot => pal.accent,
            Self::Desktop => pal.ok_green,
            Self::Gta => pal.ferry_orange,
            Self::Kernel => pal.text_secondary,
            Self::Network => 0x0060_CDFF,
            Self::Storage => 0x00FF_C24D,
        }
    }
}

fn starts_with(line: &[u8], pat: &[u8]) -> bool {
    line.len() >= pat.len() && &line[..pat.len()] == pat
}

fn contains_from(line: &[u8], pat: &[u8]) -> bool {
    if pat.is_empty() || line.len() < pat.len() {
        return false;
    }
    line.windows(pat.len()).any(|w| w == pat)
}

/// Classify one raw log line by its leading subsystem prefix.
/// Order matters (GTA/Desktop before generic fallbacks).
pub fn classify(line: &[u8]) -> EvCategory {
    if starts_with(line, b"GTA") || contains_from(line, b"GTALAUNCH") {
        return EvCategory::Gta;
    }
    if starts_with(line, b"DESKTOP")
        || starts_with(line, b"EXPLORER")
        || starts_with(line, b"NOTEPAD")
        || starts_with(line, b"TASKMGR")
        || starts_with(line, b"DEVMGR")
    {
        return EvCategory::Desktop;
    }
    if starts_with(line, b"NET:") || starts_with(line, b"NET ") {
        return EvCategory::Network;
    }
    if contains_from(line, b"FAT32")
        || contains_from(line, b"VirtIO-Blk")
        || contains_from(line, b"blk sectors")
        || starts_with(line, b"BLK")
    {
        return EvCategory::Storage;
    }
    if starts_with(line, b"NTOS")
        || starts_with(line, b"WOW64")
        || starts_with(line, b"KWOW64")
        || starts_with(line, b"ACPI")
        || starts_with(line, b"WIN32")
        || starts_with(line, b"WINGUI")
        || starts_with(line, b"UEFI")
        || starts_with(line, b"PS2:")
    {
        return EvCategory::Boot;
    }
    EvCategory::Kernel
}

/// One retained event row (classified copy of a hal log line).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct EvEntry {
    pub seq: u64,
    /// Tick stamp (100 Hz ticks since boot, 0 when unstamped).
    pub tick: u64,
    pub category: EvCategory,
    pub text: [u8; LINE_MAX],
    pub len: u8,
}

impl EvEntry {
    pub fn text_bytes(&self) -> &[u8] {
        &self.text[..(self.len as usize).min(LINE_MAX)]
    }
}

/// Raw snapshot input (mirrors `hal::serial::LogEntry` fields; the
/// kernel converts without win32k depending on hal).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct EvRawEntry {
    pub seq: u64,
    pub tick: u64,
    pub line: [u8; LINE_MAX],
    pub len: u8,
}

/// Event Viewer state: snapshot entries + filter + selection.
#[derive(Clone, Copy, Debug)]
pub struct EventViewerState {
    entries: [EvEntry; MAX_EVENTS],
    count: usize,
    /// None = All categories.
    pub filter: Option<EvCategory>,
    selected_seq: Option<u64>,
    /// First visible filtered index (scroll offset).
    pub scroll: usize,
}

impl Default for EventViewerState {
    fn default() -> Self {
        Self::new()
    }
}

const EMPTY_ENTRY: EvEntry = EvEntry {
    seq: 0,
    tick: 0,
    category: EvCategory::Kernel,
    text: [0; LINE_MAX],
    len: 0,
};

impl EventViewerState {
    pub const fn new() -> Self {
        Self {
            entries: [EMPTY_ENTRY; MAX_EVENTS],
            count: 0,
            filter: None,
            selected_seq: None,
            scroll: 0,
        }
    }

    /// Replace the snapshot (already oldest-first, capped at
    /// MAX_EVENTS most recent by the kernel). Selection follows the
    /// same seq when still present/filtered-visible.
    pub fn set_entries(&mut self, raw: &[EvRawEntry]) {
        let n = raw.len().min(MAX_EVENTS);
        for (i, r) in raw[..n].iter().enumerate() {
            let mut text = [0u8; LINE_MAX];
            text.copy_from_slice(&r.line);
            self.entries[i] = EvEntry {
                seq: r.seq,
                tick: r.tick,
                category: classify(&r.line[..(r.len as usize).min(LINE_MAX)]),
                text,
                len: r.len.min(LINE_MAX as u8),
            };
        }
        self.count = n;
        if let Some(seq) = self.selected_seq {
            if self.filtered_seq_index(seq).is_none() {
                self.selected_seq = self.filtered_at(0).map(|e| e.seq);
            }
        } else {
            // Default selection: newest entry (Win11-like focus on latest).
            self.selected_seq = self
                .filtered_at(self.filtered_count().saturating_sub(1))
                .map(|e| e.seq);
        }
        self.clamp_scroll(usize::MAX);
    }

    pub fn entries(&self) -> &[EvEntry] {
        &self.entries[..self.count]
    }

    pub fn filtered_count(&self) -> usize {
        match self.filter {
            None => self.count,
            Some(c) => self.entries[..self.count]
                .iter()
                .filter(|e| e.category == c)
                .count(),
        }
    }

    pub fn count_for(&self, cat: EvCategory) -> usize {
        self.entries[..self.count]
            .iter()
            .filter(|e| e.category == cat)
            .count()
    }

    /// Filtered entry at visible index `idx` (0 = oldest).
    pub fn filtered_at(&self, idx: usize) -> Option<&EvEntry> {
        let mut seen = 0usize;
        for e in &self.entries[..self.count] {
            if self.filter.is_none() || self.filter == Some(e.category) {
                if seen == idx {
                    return Some(e);
                }
                seen += 1;
            }
        }
        None
    }

    fn filtered_seq_index(&self, seq: u64) -> Option<usize> {
        let mut seen = 0usize;
        for e in &self.entries[..self.count] {
            if self.filter.is_none() || self.filter == Some(e.category) {
                if e.seq == seq {
                    return Some(seen);
                }
                seen += 1;
            }
        }
        None
    }

    pub fn selected(&self) -> Option<&EvEntry> {
        let seq = self.selected_seq?;
        self.entries[..self.count].iter().find(|e| e.seq == seq)
    }

    pub fn selected_index(&self) -> Option<usize> {
        self.filtered_seq_index(self.selected_seq?)
    }

    pub fn set_filter(&mut self, filter: Option<EvCategory>) {
        self.filter = filter;
        self.scroll = 0;
        // Keep selection when still visible, else take the newest match.
        let keep = self.selected_seq.and_then(|s| self.filtered_seq_index(s));
        if keep.is_none() {
            let last = self.filtered_count().saturating_sub(1);
            self.selected_seq = self.filtered_at(last).map(|e| e.seq);
        }
        self.clamp_scroll(usize::MAX);
    }

    /// Select the filtered row at `idx` (clamped). Returns true on change.
    pub fn select_visible(&mut self, idx: usize) -> bool {
        let n = self.filtered_count();
        if n == 0 {
            return false;
        }
        let i = idx.min(n - 1);
        let seq = self.filtered_at(i).map(|e| e.seq);
        let changed = seq != self.selected_seq;
        self.selected_seq = seq;
        self.clamp_scroll(usize::MAX);
        changed
    }

    /// Move selection by `delta` filtered rows (clamped, no wrap).
    pub fn move_selection(&mut self, delta: i32) -> bool {
        let n = self.filtered_count();
        if n == 0 {
            return false;
        }
        let cur = self.selected_index().unwrap_or(0) as i32;
        let next = (cur + delta).clamp(0, n as i32 - 1) as usize;
        self.select_visible(next)
    }

    /// Keep scroll_offset such that the selection is visible within
    /// `visible` rows (usize::MAX = unknown, keep current offset sane).
    pub fn clamp_scroll(&mut self, visible: usize) {
        let n = self.filtered_count();
        if n == 0 {
            self.scroll = 0;
            return;
        }
        if visible != usize::MAX && visible > 0 {
            if let Some(sel) = self.selected_index() {
                if sel < self.scroll {
                    self.scroll = sel;
                } else if sel >= self.scroll + visible {
                    self.scroll = sel + 1 - visible;
                }
            }
        }
        let max_scroll = n.saturating_sub(1);
        if self.scroll > max_scroll {
            self.scroll = max_scroll;
        }
    }

    pub fn scroll_by(&mut self, delta: i32, visible: usize) {
        let n = self.filtered_count();
        if n == 0 {
            self.scroll = 0;
            return;
        }
        let v = visible.max(1);
        let max_scroll = n.saturating_sub(v);
        let next = (self.scroll as i32 + delta).clamp(0, max_scroll as i32);
        self.scroll = next as usize;
    }
}

// --- Formatting ---

fn fmt_dec(v: u64, out: &mut [u8]) -> usize {
    let mut tmp = [0u8; 20];
    let mut t = 0usize;
    let mut x = v;
    loop {
        tmp[t] = b'0' + (x % 10) as u8;
        t += 1;
        x /= 10;
        if x == 0 {
            break;
        }
    }
    let n = t.min(out.len());
    for i in 0..n {
        out[i] = tmp[t - 1 - i];
    }
    n
}

/// Format elapsed ticks (100 Hz) as `MM:SS` (or `HH:MM:SS` past an hour).
pub fn fmt_elapsed(tick: u64, out: &mut [u8]) -> usize {
    let secs = tick / 100;
    let mut n = 0usize;
    let mut put2 = |v: u64, out: &mut [u8], n: &mut usize| {
        if *n < out.len() {
            out[*n] = b'0' + ((v / 10) % 10) as u8;
            *n += 1;
        }
        if *n < out.len() {
            out[*n] = b'0' + (v % 10) as u8;
            *n += 1;
        }
    };
    let h = secs / 3600;
    if h > 0 {
        n += fmt_dec(h, &mut out[n..]);
        if n < out.len() {
            out[n] = b':';
            n += 1;
        }
    }
    put2((secs / 60) % 60, out, &mut n);
    if n < out.len() {
        out[n] = b':';
        n += 1;
    }
    put2(secs % 60, out, &mut n);
    n
}

// --- Geometry ---

pub const SIDEBAR_W: i32 = 158;
pub const ROW_H: i32 = 26;
pub const DETAIL_H: i32 = 74;

fn content_y(win: ClipRect) -> i32 {
    win.y + WINDOW_TITLE_H as i32
}

pub fn sidebar_rect(win: ClipRect) -> ClipRect {
    ClipRect {
        x: win.x + 10,
        y: content_y(win) + 10,
        w: SIDEBAR_W,
        h: (win.h - WINDOW_TITLE_H as i32 - 20).max(0),
    }
}

/// idx 0 = All, 1..=6 = EvCategory::ALL order.
pub fn category_rect(win: ClipRect, idx: usize) -> ClipRect {
    let s = sidebar_rect(win);
    ClipRect {
        x: s.x + 6,
        y: s.y + 8 + idx as i32 * 30,
        w: s.w - 12,
        h: 26,
    }
}

pub fn list_rect(win: ClipRect) -> ClipRect {
    let x = win.x + 10 + SIDEBAR_W + 10;
    ClipRect {
        x,
        y: content_y(win) + 10,
        w: (win.x + win.w - 10 - x).max(0),
        h: (win.h - WINDOW_TITLE_H as i32 - 20 - DETAIL_H - 8).max(0),
    }
}

pub fn row_rect(win: ClipRect, visible_row: usize) -> ClipRect {
    let l = list_rect(win);
    ClipRect {
        x: l.x + 4,
        y: l.y + 26 + visible_row as i32 * ROW_H,
        w: (l.w - 8).max(0),
        h: ROW_H,
    }
}

pub fn visible_rows(win: ClipRect) -> usize {
    let l = list_rect(win);
    ((l.h - 26).max(0) / ROW_H) as usize
}

pub fn detail_rect(win: ClipRect) -> ClipRect {
    let l = list_rect(win);
    ClipRect {
        x: l.x,
        y: l.y + l.h + 8,
        w: l.w,
        h: DETAIL_H,
    }
}

pub fn scroll_up_rect(win: ClipRect) -> ClipRect {
    let l = list_rect(win);
    ClipRect {
        x: l.x + l.w - 64,
        y: l.y + 2,
        w: 28,
        h: 22,
    }
}

pub fn scroll_down_rect(win: ClipRect) -> ClipRect {
    let l = list_rect(win);
    ClipRect {
        x: l.x + l.w - 32,
        y: l.y + 2,
        w: 28,
        h: 22,
    }
}

pub fn refresh_rect(win: ClipRect) -> ClipRect {
    ClipRect {
        x: win.x + win.w - 14 - 96,
        y: win.y + win.h - 42,
        w: 96,
        h: 30,
    }
}

/// Draw the Event Viewer client area (title bar is caller chrome).
pub fn draw_event_viewer<S: PixelSink>(
    sink: &mut S,
    win: ClipRect,
    state: &EventViewerState,
    pal: &RfPalette,
    clip: &ClipRect,
) {
    if win.is_empty() {
        return;
    }
    let face12 = ntfont::FontFace::new(ntfont::Weight::Regular, 12);
    let face12s = ntfont::FontFace::new(ntfont::Weight::Semibold, 12);
    let face13 = ntfont::FontFace::new(ntfont::Weight::Regular, 13);
    let face13s = ntfont::FontFace::new(ntfont::Weight::Semibold, 13);
    // Sidebar: category filter list with counts.
    let sb = sidebar_rect(win);
    fill_rounded_rect_blend(sink, sb, 10, 0x00FF_FFFF, 8, clip);
    let mut labels: [(&str, usize); 7] = [("", 0); 7];
    labels[0] = ("All Events", state.count);
    for (i, c) in EvCategory::ALL.iter().enumerate() {
        labels[i + 1] = (c.label(), state.count_for(*c));
    }
    for (idx, (label, count)) in labels.iter().enumerate() {
        let r = category_rect(win, idx);
        let active = (idx == 0 && state.filter.is_none())
            || (idx > 0 && state.filter == Some(EvCategory::ALL[idx - 1]));
        if active {
            fill_rounded_rect_blend(sink, r, 7, pal.accent, 46, clip);
        }
        draw_text_vcenter(
            sink,
            r.x + 10,
            r,
            label,
            if active { pal.text } else { pal.text_secondary },
            face12s,
            clip,
        );
        let mut cbuf = [0u8; 8];
        let cn = fmt_dec(*count as u64, &mut cbuf);
        if let Ok(cs) = core::str::from_utf8(&cbuf[..cn]) {
            let cw = ntfont::text_width_aa(cs, face12);
            draw_text_vcenter(
                sink,
                r.x + r.w - cw - 10,
                r,
                cs,
                pal.text_tertiary,
                face12,
                clip,
            );
        }
    }
    // Event list.
    let l = list_rect(win);
    let time_x = l.x + 10;
    let cat_x = time_x + 74;
    let msg_x = cat_x + 92;
    draw_text_aa_clipped(
        sink,
        time_x,
        l.y + 2,
        "Time",
        pal.text_tertiary,
        face12,
        clip,
    );
    draw_text_aa_clipped(
        sink,
        cat_x,
        l.y + 2,
        "Level",
        pal.text_tertiary,
        face12,
        clip,
    );
    draw_text_aa_clipped(
        sink,
        msg_x,
        l.y + 2,
        "Event",
        pal.text_tertiary,
        face12,
        clip,
    );
    fill_rounded_rect_blend(
        sink,
        ClipRect {
            x: l.x + 4,
            y: l.y + 23,
            w: (l.w - 8).max(0),
            h: 1,
        },
        0,
        0x00FF_FFFF,
        pal.divider_alpha as u32,
        clip,
    );
    let vis = visible_rows(win);
    let sel = state.selected_index();
    for vr in 0..vis {
        let idx = state.scroll + vr;
        let Some(e) = state.filtered_at(idx) else {
            break;
        };
        let rr = row_rect(win, vr);
        if Some(idx) == sel {
            fill_rounded_rect_blend(sink, rr, 7, pal.accent, 40, clip);
        }
        let mut tbuf = [0u8; 12];
        let tn = fmt_elapsed(e.tick, &mut tbuf);
        let ts = core::str::from_utf8(&tbuf[..tn]).unwrap_or("");
        draw_text_vcenter(sink, time_x, rr, ts, pal.text_tertiary, face12, clip);
        draw_text_vcenter(
            sink,
            cat_x,
            rr,
            e.category.label(),
            e.category.color(pal),
            face12s,
            clip,
        );
        let msg = core::str::from_utf8(e.text_bytes()).unwrap_or("");
        draw_text_ellipsis(
            sink,
            msg_x,
            rr.y + 5,
            (rr.x + rr.w - msg_x - 8).max(0),
            msg,
            pal.text,
            face12,
            clip,
        );
    }
    if state.filtered_count() == 0 {
        draw_text_aa_clipped(
            sink,
            msg_x,
            l.y + 34,
            "No events in this category",
            pal.text_tertiary,
            face12,
            clip,
        );
    }
    // Scroll chevron buttons (top-right of the list).
    for (rect, up) in [(scroll_up_rect(win), true), (scroll_down_rect(win), false)] {
        fill_rounded_rect_blend(sink, rect, 7, 0x00FF_FFFF, 14, clip);
        let glyph = if up { "^" } else { "v" };
        let gw = ntfont::text_width_aa(glyph, face13s);
        draw_text_vcenter(
            sink,
            rect.x + (rect.w - gw) / 2,
            rect,
            glyph,
            pal.text_secondary,
            face13s,
            clip,
        );
    }
    // Detail pane: full selected line + seq/category meta.
    let d = detail_rect(win);
    fill_rounded_rect_blend(sink, d, 10, 0x00FF_FFFF, 8, clip);
    stroke_rounded_rect_blend(sink, d, 10, 0x00FF_FFFF, pal.border_alpha as u32, clip);
    match state.selected() {
        Some(e) => {
            let msg = core::str::from_utf8(e.text_bytes()).unwrap_or("");
            draw_text_ellipsis(
                sink,
                d.x + 12,
                d.y + 8,
                (d.w - 24).max(0),
                msg,
                pal.text,
                face13,
                clip,
            );
            let mut mbuf = [0u8; 48];
            let mut mn = 0usize;
            for &c in b"Event #" {
                mbuf[mn] = c;
                mn += 1;
            }
            mn += fmt_dec(e.seq, &mut mbuf[mn..]);
            for &c in b" | " {
                mbuf[mn] = c;
                mn += 1;
            }
            let lbl = e.category.label().as_bytes();
            mbuf[mn..mn + lbl.len()].copy_from_slice(lbl);
            mn += lbl.len();
            let ms = core::str::from_utf8(&mbuf[..mn]).unwrap_or("");
            draw_text_aa_clipped(
                sink,
                d.x + 12,
                d.y + 32,
                ms,
                pal.text_tertiary,
                face12,
                clip,
            );
        }
        None => {
            draw_text_aa_clipped(
                sink,
                d.x + 12,
                d.y + 12,
                "Select an event to see details",
                pal.text_tertiary,
                face12,
                clip,
            );
        }
    }
    // Refresh button (bottom-right).
    let rb = refresh_rect(win);
    fill_rounded_rect_blend(sink, rb, 8, 0x00FF_FFFF, 14, clip);
    draw_text_vcenter(sink, rb.x + 20, rb, "Refresh", pal.text, face13s, clip);
}

#[cfg(test)]
mod tests {
    use super::*;

    fn raw(seq: u64, tick: u64, line: &[u8]) -> EvRawEntry {
        let mut l = [0u8; LINE_MAX];
        l[..line.len().min(LINE_MAX)].copy_from_slice(&line[..line.len().min(LINE_MAX)]);
        EvRawEntry {
            seq,
            tick,
            line: l,
            len: line.len().min(LINE_MAX) as u8,
        }
    }

    #[test]
    fn classify_prefixes() {
        assert_eq!(classify(b"GTALAUNCH2: start"), EvCategory::Gta);
        assert_eq!(classify(b"DESKTOP: slow compose"), EvCategory::Desktop);
        assert_eq!(classify(b"EXPLORER: listing"), EvCategory::Desktop);
        assert_eq!(classify(b"TASKMGR: end task"), EvCategory::Desktop);
        assert_eq!(
            classify(b"NET: DHCP lease ip=10.0.2.15"),
            EvCategory::Network
        );
        assert_eq!(classify(b"FAT32 mounted"), EvCategory::Storage);
        assert_eq!(classify(b"HAL: GDT installed"), EvCategory::Kernel);
        assert_eq!(classify(b"MM: pools ready"), EvCategory::Kernel);
        assert_eq!(classify(b"NTOS boot complete"), EvCategory::Boot);
        assert_eq!(classify(b"WOW64: spike start"), EvCategory::Boot);
        assert_eq!(classify(b"WIN32-GUI-OK"), EvCategory::Boot);
        assert_eq!(classify(b"M13.6: phase done"), EvCategory::Kernel);
        assert_eq!(classify(b"random line"), EvCategory::Kernel);
    }

    #[test]
    fn filter_select_and_scroll() {
        let mut st = EventViewerState::new();
        st.set_entries(&[
            raw(1, 100, b"NTOS boot complete"),
            raw(2, 200, b"DESKTOP: entering session"),
            raw(3, 300, b"GTALAUNCH2: start"),
            raw(4, 400, b"DESKTOP: slow compose"),
            raw(5, 500, b"NET: DHCP lease"),
        ]);
        assert_eq!(st.filtered_count(), 5);
        assert_eq!(st.count_for(EvCategory::Desktop), 2);
        assert_eq!(st.selected().map(|e| e.seq), Some(5)); // newest default
        st.set_filter(Some(EvCategory::Desktop));
        assert_eq!(st.filtered_count(), 2);
        assert_eq!(st.selected().map(|e| e.seq), Some(4)); // newest desktop
        assert!(st.move_selection(-1));
        assert_eq!(st.selected().map(|e| e.seq), Some(2));
        assert!(!st.move_selection(-1)); // clamped at oldest
        assert!(st.move_selection(1));
        assert_eq!(st.selected().map(|e| e.seq), Some(4));
        // Selection preserved across refresh when still visible.
        st.set_entries(&[
            raw(4, 400, b"DESKTOP: slow compose"),
            raw(6, 600, b"DESKTOP: new event"),
        ]);
        assert_eq!(st.selected().map(|e| e.seq), Some(4));
        // Filter to a category with no entries -> no selection.
        st.set_filter(Some(EvCategory::Storage));
        assert_eq!(st.filtered_count(), 0);
        assert!(st.selected().is_none());
        let mut out = [0u8; 12];
        let n = fmt_elapsed(372300, &mut out);
        assert_eq!(&out[..n], b"1:02:03");
        let n = fmt_elapsed(6500, &mut out);
        assert_eq!(&out[..n], b"01:05");
    }

    #[test]
    fn geometry_inside_window() {
        let win = ClipRect {
            x: 100,
            y: 50,
            w: 760,
            h: 540,
        };
        let sb = sidebar_rect(win);
        assert!(sb.x >= win.x && sb.x + sb.w < win.x + win.w);
        let c0 = category_rect(win, 0);
        let c6 = category_rect(win, 6);
        assert!(c0.y >= sb.y && c6.y + c6.h <= sb.y + sb.h);
        let l = list_rect(win);
        assert!(l.x > sb.x + sb.w && l.x + l.w <= win.x + win.w);
        assert!(visible_rows(win) >= 8);
        assert_eq!(row_rect(win, 1).y - row_rect(win, 0).y, ROW_H);
        let d = detail_rect(win);
        assert!(d.y + d.h <= win.y + win.h);
        let rb = refresh_rect(win);
        assert_eq!(rb.x + rb.w, win.x + win.w - 14);
    }

    #[test]
    fn renders_event_viewer() {
        use crate::fb::{FramebufferInfo, GopSink};
        use crate::rf_theme::RfPalette;
        let (w, h) = (760usize, 540usize);
        let info = FramebufferInfo::new(0x1000, w as u32, h as u32, (w * 4) as u32, 32, 1).unwrap();
        let mut mem = std::vec![0u8; w * h * 4];
        for px in mem.chunks_exact_mut(4) {
            px.copy_from_slice(&0x000C0C0Du32.to_le_bytes());
        }
        let pal = RfPalette::obsidian(0, 2);
        let win = ClipRect {
            x: 0,
            y: 0,
            w: w as i32,
            h: h as i32,
        };
        let full = ClipRect::full(w as u32, h as u32);
        let mut st = EventViewerState::new();
        st.set_entries(&[
            raw(1, 100, b"NTOS boot complete"),
            raw(2, 250, b"DESKTOP: entering graphical session"),
            raw(3, 900, b"NET: DHCP lease ip=10.0.2.15"),
            raw(4, 1500, b"GTALAUNCH2: entering compat mode"),
        ]);
        st.set_filter(Some(EvCategory::Desktop));
        {
            let mut sink = GopSink::new(info, &mut mem).unwrap();
            draw_event_viewer(&mut sink, win, &st, &pal, &full);
        }
        let any_text = mem
            .chunks_exact(4)
            .any(|p| u32::from_le_bytes(p.try_into().unwrap()) > 0x00404040);
        assert!(any_text, "viewer drew light text/pixels");
        if let Ok(dir) = std::env::var("RF_RENDER_DIR") {
            let dir = std::path::Path::new(&dir);
            let _ = std::fs::create_dir_all(dir);
            let mut rgb = std::vec::Vec::with_capacity(w * h * 3);
            for px in mem.chunks_exact(4) {
                rgb.push(px[2]);
                rgb.push(px[1]);
                rgb.push(px[0]);
            }
            let mut ppm = std::format!("P6\n{} {}\n255\n", w, h).into_bytes();
            ppm.extend_from_slice(&rgb);
            let _ = std::fs::write(dir.join("scene6_event_viewer.ppm"), ppm);
        }
    }
}
