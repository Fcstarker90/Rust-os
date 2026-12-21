//! Task Manager: live Processes + Performance tabs for the desktop.
//! Pure state/logic (host-tested) plus Obsidian Glass rendering via
//! `rf_gfx`. The kernel feeds one snapshot per second: scheduler
//! threads (via `ke::Scheduler::snapshot`), desktop windows, frame
//! allocator totals, busy/total tick counters, and uptime ticks.
//! "End Task" resolves to hiding the window (apps) or terminating
//! the scheduler thread (user threads only — system threads with
//! id < 100 are never offered as endable).

use crate::fb::{PixelSink, WINDOW_TITLE_H};
use crate::gdi::ClipRect;
use crate::monitor::Series;
use crate::rf_gfx::{
    draw_app_icon, draw_text_aa_clipped, draw_text_vcenter, drop_shadow_blend, fill_glass_surface,
    fill_rounded_rect_blend, stroke_rounded_rect_blend,
};
use crate::rf_theme::RfPalette;

/// Maximum rows shown (7 app windows + up to 17 threads).
pub const MAX_ROWS: usize = 24;
/// Maximum threads accepted per snapshot.
pub const MAX_THREADS: usize = 16;
/// Maximum windows accepted per snapshot.
pub const MAX_WINDOWS: usize = 8;

/// Scheduler-visible thread state (mirrors `ke::ThreadState` codes:
/// Ready=0, Running=1, Blocked=2, Terminated=3).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TmState {
    Ready,
    Running,
    Blocked,
    Terminated,
}

impl TmState {
    pub fn from_code(code: u8) -> Self {
        match code {
            1 => Self::Running,
            2 => Self::Blocked,
            3 => Self::Terminated,
            _ => Self::Ready,
        }
    }
    pub fn label(self) -> &'static str {
        match self {
            Self::Ready => "Ready",
            Self::Running => "Running",
            Self::Blocked => "Blocked",
            Self::Terminated => "Terminated",
        }
    }
}

/// One scheduler thread as fed by the kernel snapshot.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TmThreadInfo {
    pub id: u32,
    pub priority: u8,
    pub state: TmState,
}

/// One desktop window as fed by the kernel snapshot.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TmWindowInfo {
    pub hwnd: u32,
    pub title: [u8; 24],
    pub title_len: u8,
    pub visible: bool,
}

/// Row identity: a desktop window (hwnd) or a scheduler thread (id).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RowKind {
    Window(u32),
    Thread(u32),
}

/// One display row in the Processes tab.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TmRow {
    pub kind: RowKind,
    pub name: [u8; 24],
    pub name_len: u8,
    pub pid: u32,
    pub status: TmState,
    /// Secondary detail text ("Prio 16" / "Window" / "Hidden").
    pub detail: [u8; 16],
    pub detail_len: u8,
}

impl TmRow {
    pub fn name_text(&self) -> &[u8] {
        &self.name[..self.name_len as usize]
    }
}

/// What "End Task" should do with the selected row.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EndAction {
    /// Nothing selected / not endable (system thread, terminated).
    None,
    /// Hide the desktop window (reopenable from Start/dock).
    HideWindow(u32),
    /// Terminate the scheduler thread (user threads only).
    TerminateThread(u32),
}

/// Task Manager tabs.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TmTab {
    Processes,
    Performance,
}

/// Human name for a scheduler thread id (kernel id conventions).
pub fn thread_name(id: u32) -> &'static str {
    match id {
        1 => "System",
        7 => "Kernel Worker",
        9 => "Hog (demo)",
        11 => "Watcher",
        101 => "User App 1",
        102 => "User App 2",
        _ => "Thread",
    }
}

/// CPU busy percentage between two `(busy,total)` tick counter pairs.
/// Saturating: 0 when the total didn't advance or counters went
/// backwards; clamped to 100. u128 intermediates, never overflows.
pub fn cpu_percent(prev_busy: u64, busy: u64, prev_total: u64, total: u64) -> u32 {
    let dt = total.saturating_sub(prev_total);
    let db = busy.saturating_sub(prev_busy);
    if dt == 0 {
        return 0;
    }
    ((db as u128 * 100) / dt as u128).min(100) as u32
}

/// Memory used percentage from frame totals (see `monitor::memory_pct`).
pub fn mem_percent(used_frames: u64, total_frames: u64) -> u32 {
    if total_frames == 0 {
        return 0;
    }
    ((used_frames.min(total_frames) as u128 * 100) / total_frames as u128).min(100) as u32
}

/// Format uptime as `"02:03:04"` (or `"1d 02:03:04"` past a day).
/// Bounded like the monitor helpers: truncated prefix, returns len.
pub fn fmt_uptime_long(secs: u64, out: &mut [u8]) -> usize {
    fn put_dec(mut v: u64, out: &mut [u8], n: &mut usize) {
        let mut tmp = [0u8; 20];
        let mut t = 0usize;
        loop {
            tmp[t] = b'0' + (v % 10) as u8;
            t += 1;
            v /= 10;
            if v == 0 || t >= tmp.len() {
                break;
            }
        }
        while t > 0 && *n < out.len() {
            t -= 1;
            out[*n] = tmp[t];
            *n += 1;
        }
    }
    fn put_2(v: u64, out: &mut [u8], n: &mut usize) {
        if *n < out.len() {
            out[*n] = b'0' + ((v / 10) % 10) as u8;
            *n += 1;
        }
        if *n < out.len() {
            out[*n] = b'0' + (v % 10) as u8;
            *n += 1;
        }
    }
    fn put_byte(b: u8, out: &mut [u8], n: &mut usize) {
        if *n < out.len() {
            out[*n] = b;
            *n += 1;
        }
    }
    let mut n = 0usize;
    let days = secs / 86400;
    if days > 0 {
        put_dec(days, out, &mut n);
        put_byte(b'd', out, &mut n);
        put_byte(b' ', out, &mut n);
    }
    put_2((secs / 3600) % 24, out, &mut n);
    put_byte(b':', out, &mut n);
    put_2((secs / 60) % 60, out, &mut n);
    put_byte(b':', out, &mut n);
    put_2(secs % 60, out, &mut n);
    n
}

/// Whole megabytes in `frames` 4 KiB pages (floor; 256 frames = 1 MiB).
pub fn frames_mb(frames: u64) -> u64 {
    frames / 256
}

fn copy_name(dst: &mut [u8; 24], src: &[u8]) -> u8 {
    let n = src.len().min(24);
    dst[..n].copy_from_slice(&src[..n]);
    n as u8
}

fn make_detail(dst: &mut [u8; 16], text: &str) -> u8 {
    let b = text.as_bytes();
    let n = b.len().min(16);
    dst[..n].copy_from_slice(&b[..n]);
    n as u8
}

/// Live Task Manager state (kernel-owned, refreshed ~1 Hz).
#[derive(Clone, Copy, Debug)]
pub struct TaskMgrState {
    pub tab: TmTab,
    rows: [TmRow; MAX_ROWS],
    pub row_count: usize,
    selected_key: Option<RowKind>,
    threads: [TmThreadInfo; MAX_THREADS],
    thread_count: usize,
    windows: [TmWindowInfo; MAX_WINDOWS],
    window_count: usize,
    pub cpu_pct: u32,
    pub mem_used_frames: u64,
    pub mem_total_frames: u64,
    pub uptime_secs: u64,
    pub cpu_history: Series,
    prev_busy: Option<u64>,
    prev_total: u64,
}

impl Default for TaskMgrState {
    fn default() -> Self {
        Self::new()
    }
}

impl TaskMgrState {
    pub const fn new() -> Self {
        Self {
            tab: TmTab::Processes,
            rows: [TmRow {
                kind: RowKind::Thread(0),
                name: [0; 24],
                name_len: 0,
                pid: 0,
                status: TmState::Terminated,
                detail: [0; 16],
                detail_len: 0,
            }; MAX_ROWS],
            row_count: 0,
            selected_key: None,
            threads: [TmThreadInfo {
                id: 0,
                priority: 0,
                state: TmState::Terminated,
            }; MAX_THREADS],
            thread_count: 0,
            windows: [TmWindowInfo {
                hwnd: 0,
                title: [0; 24],
                title_len: 0,
                visible: false,
            }; MAX_WINDOWS],
            window_count: 0,
            cpu_pct: 0,
            mem_used_frames: 0,
            mem_total_frames: 0,
            uptime_secs: 0,
            cpu_history: Series::new(),
            prev_busy: None,
            prev_total: 0,
        }
    }

    /// Replace the thread side of the snapshot and rebuild rows.
    pub fn set_threads(&mut self, threads: &[TmThreadInfo]) {
        let n = threads.len().min(MAX_THREADS);
        self.threads[..n].copy_from_slice(&threads[..n]);
        self.thread_count = n;
        self.rebuild_rows();
    }

    /// Replace the window side of the snapshot and rebuild rows.
    pub fn set_windows(&mut self, windows: &[TmWindowInfo]) {
        let n = windows.len().min(MAX_WINDOWS);
        self.windows[..n].copy_from_slice(&windows[..n]);
        self.window_count = n;
        self.rebuild_rows();
    }

    /// Feed one performance sample: busy/total tick counters plus
    /// memory totals and uptime seconds. Pushes the computed CPU%
    /// onto the screen history (first sample only primes prev).
    pub fn sample(
        &mut self,
        busy_ticks: u64,
        total_ticks: u64,
        used_frames: u64,
        total_frames: u64,
        uptime_secs: u64,
    ) {
        if let Some(pb) = self.prev_busy {
            self.cpu_pct = cpu_percent(pb, busy_ticks, self.prev_total, total_ticks);
            self.cpu_history.push(self.cpu_pct);
        }
        self.prev_busy = Some(busy_ticks);
        self.prev_total = total_ticks;
        self.mem_used_frames = used_frames;
        self.mem_total_frames = total_frames;
        self.uptime_secs = uptime_secs;
    }

    fn rebuild_rows(&mut self) {
        let mut n = 0usize;
        // Windows (apps) first, in fed order.
        for w in &self.windows[..self.window_count] {
            if n >= MAX_ROWS {
                break;
            }
            let mut row = TmRow {
                kind: RowKind::Window(w.hwnd),
                name: [0; 24],
                name_len: 0,
                pid: w.hwnd,
                status: if w.visible {
                    TmState::Running
                } else {
                    TmState::Blocked
                },
                detail: [0; 16],
                detail_len: 0,
            };
            row.name_len = copy_name(&mut row.name, &w.title[..(w.title_len as usize).min(24)]);
            if row.name_len == 0 {
                row.name_len = copy_name(&mut row.name, b"Window");
            }
            row.detail_len =
                make_detail(&mut row.detail, if w.visible { "Window" } else { "Hidden" });
            self.rows[n] = row;
            n += 1;
        }
        // Scheduler threads, ascending id.
        let mut sorted = [TmThreadInfo {
            id: 0,
            priority: 0,
            state: TmState::Terminated,
        }; MAX_THREADS];
        sorted[..self.thread_count].copy_from_slice(&self.threads[..self.thread_count]);
        for i in 1..self.thread_count {
            let mut j = i;
            while j > 0 && sorted[j - 1].id > sorted[j].id {
                sorted.swap(j - 1, j);
                j -= 1;
            }
        }
        for t in &sorted[..self.thread_count] {
            if n >= MAX_ROWS {
                break;
            }
            let mut row = TmRow {
                kind: RowKind::Thread(t.id),
                name: [0; 24],
                name_len: 0,
                pid: t.id,
                status: t.state,
                detail: [0; 16],
                detail_len: 0,
            };
            row.name_len = copy_name(&mut row.name, thread_name(t.id).as_bytes());
            let mut dbuf = [0u8; 16];
            let mut dn = 0usize;
            for &c in b"Prio " {
                dbuf[dn] = c;
                dn += 1;
            }
            // (dn currently counts "Prio " = 5)
            let mut v = t.priority as u64;
            let mut digs = [0u8; 3];
            let mut dl = 0usize;
            loop {
                digs[dl] = b'0' + (v % 10) as u8;
                dl += 1;
                v /= 10;
                if v == 0 {
                    break;
                }
            }
            while dl > 0 {
                dl -= 1;
                dbuf[dn] = digs[dl];
                dn += 1;
            }
            row.detail = dbuf;
            row.detail_len = dn as u8;
            self.rows[n] = row;
            n += 1;
        }
        self.row_count = n;
        // Drop a stale selection whose row vanished.
        if let Some(key) = self.selected_key {
            if !self.rows[..n].iter().any(|r| r.kind == key) {
                self.selected_key = None;
            }
        }
    }

    pub fn rows(&self) -> &[TmRow] {
        &self.rows[..self.row_count]
    }

    pub fn set_tab(&mut self, tab: TmTab) {
        self.tab = tab;
    }

    /// Select a row by index (clamped to the valid range).
    pub fn select(&mut self, idx: usize) {
        if self.row_count == 0 {
            self.selected_key = None;
            return;
        }
        let i = idx.min(self.row_count - 1);
        self.selected_key = Some(self.rows[i].kind);
    }

    pub fn selected(&self) -> Option<&TmRow> {
        let key = self.selected_key?;
        self.rows[..self.row_count].iter().find(|r| r.kind == key)
    }

    pub fn selected_index(&self) -> Option<usize> {
        let key = self.selected_key?;
        self.rows[..self.row_count]
            .iter()
            .position(|r| r.kind == key)
    }

    /// Resolve End Task for the selected row. System threads
    /// (id < 100) and terminated threads are never endable.
    pub fn end_task_action(&self) -> EndAction {
        match self.selected() {
            None => EndAction::None,
            Some(row) => match row.kind {
                RowKind::Window(hwnd) => EndAction::HideWindow(hwnd),
                RowKind::Thread(id) => {
                    if id < 100 || row.status == TmState::Terminated {
                        EndAction::None
                    } else {
                        EndAction::TerminateThread(id)
                    }
                }
            },
        }
    }

    pub fn can_end_task(&self) -> bool {
        self.end_task_action() != EndAction::None
    }
}

// --- Geometry (window rect includes the title bar) ---

pub const TAB_H: i32 = 32;
pub const HEADER_H: i32 = 24;
pub const ROW_H: i32 = 27;
pub const FOOTER_H: i32 = 48;

fn content_y(win: ClipRect) -> i32 {
    win.y + WINDOW_TITLE_H as i32
}

pub fn tab_rect(win: ClipRect, tab: TmTab) -> ClipRect {
    let (x, w) = match tab {
        TmTab::Processes => (win.x + 14, 104),
        TmTab::Performance => (win.x + 14 + 104 + 8, 118),
    };
    ClipRect {
        x,
        y: content_y(win) + 10,
        w,
        h: TAB_H,
    }
}

pub fn header_rect(win: ClipRect) -> ClipRect {
    ClipRect {
        x: win.x + 14,
        y: content_y(win) + 10 + TAB_H + 12,
        w: (win.w - 28).max(0),
        h: HEADER_H,
    }
}

pub fn row_rect(win: ClipRect, idx: usize) -> ClipRect {
    let start = header_rect(win).y + HEADER_H + 2;
    ClipRect {
        x: win.x + 10,
        y: start + idx as i32 * ROW_H,
        w: (win.w - 20).max(0),
        h: ROW_H,
    }
}

pub fn list_rect(win: ClipRect) -> ClipRect {
    let y = header_rect(win).y + HEADER_H + 2;
    let bottom = (win.y + win.h - FOOTER_H).max(y);
    ClipRect {
        x: win.x + 10,
        y,
        w: (win.w - 20).max(0),
        h: bottom - y,
    }
}

/// Footer-left "Event Viewer" launcher button (opens the viewer).
pub fn events_button_rect(win: ClipRect) -> ClipRect {
    ClipRect {
        x: win.x + 14,
        y: win.y + win.h - FOOTER_H + 8,
        w: 118,
        h: 32,
    }
}

/// Footer-left "Devices" launcher button (opens Device Manager).
pub fn devices_button_rect(win: ClipRect) -> ClipRect {
    ClipRect {
        x: win.x + 14 + 118 + 8,
        y: win.y + win.h - FOOTER_H + 8,
        w: 96,
        h: 32,
    }
}

pub fn end_task_rect(win: ClipRect) -> ClipRect {
    ClipRect {
        x: win.x + win.w - 14 - 118,
        y: win.y + win.h - FOOTER_H + 8,
        w: 118,
        h: 32,
    }
}

pub fn perf_graph_rect(win: ClipRect) -> ClipRect {
    ClipRect {
        x: win.x + 18,
        y: content_y(win) + 128,
        w: (win.w - 36).max(0),
        h: 104,
    }
}

/// Taskbar right-click context menu rect (anchored above the dock).
pub fn context_menu_rect(fb_w: i32, fb_h: i32, click_x: i32) -> ClipRect {
    let w = 228;
    let h = 52;
    let x = click_x.clamp(8, (fb_w - w - 8).max(8));
    let y = (fb_h - 144).max(8);
    ClipRect { x, y, w, h }
}

pub fn context_menu_item_rect(fb_w: i32, fb_h: i32, click_x: i32) -> ClipRect {
    let r = context_menu_rect(fb_w, fb_h, click_x);
    ClipRect {
        x: r.x + 6,
        y: r.y + 6,
        w: r.w - 12,
        h: r.h - 12,
    }
}

// --- Formatting helpers (bounded, monitor-style) ---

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

/// Draw the Task Manager client area (title bar is the caller's chrome).
pub fn draw_task_manager<S: PixelSink>(
    sink: &mut S,
    win: ClipRect,
    state: &TaskMgrState,
    pal: &RfPalette,
    clip: &ClipRect,
    fast_glass: bool,
) {
    if win.is_empty() {
        return;
    }
    let face12 = ntfont::FontFace::new(ntfont::Weight::Regular, 12);
    let face12s = ntfont::FontFace::new(ntfont::Weight::Semibold, 12);
    let face13 = ntfont::FontFace::new(ntfont::Weight::Regular, 13);
    let face13s = ntfont::FontFace::new(ntfont::Weight::Semibold, 13);
    let face20s = ntfont::FontFace::new(ntfont::Weight::Semibold, 20);
    let tabp = tab_rect(win, TmTab::Processes);
    let tabf = tab_rect(win, TmTab::Performance);
    for (rect, label, active) in [
        (tabp, "Processes", state.tab == TmTab::Processes),
        (tabf, "Performance", state.tab == TmTab::Performance),
    ] {
        if active {
            fill_rounded_rect_blend(sink, rect, 8, pal.accent, 52, clip);
        }
        draw_text_vcenter(
            sink,
            rect.x + 12,
            rect,
            label,
            if active { pal.text } else { pal.text_secondary },
            face13s,
            clip,
        );
    }
    match state.tab {
        TmTab::Processes => draw_processes(sink, win, state, pal, clip, face12, face13, face13s),
        TmTab::Performance => {
            draw_performance(sink, win, state, pal, clip, face12, face13s, face20s)
        }
    }
    // Footer-left launchers: Event Viewer + Devices (ghost buttons).
    let evb = events_button_rect(win);
    fill_rounded_rect_blend(sink, evb, 8, 0x00FF_FFFF, 14, clip);
    let dvb = devices_button_rect(win);
    fill_rounded_rect_blend(sink, dvb, 8, 0x00FF_FFFF, 14, clip);
    draw_text_vcenter(sink, dvb.x + 16, dvb, "Devices", pal.text, face13s, clip);
    draw_text_vcenter(
        sink,
        evb.x + 12,
        evb,
        "Event Viewer",
        pal.text,
        face13s,
        clip,
    );
    let _ = fast_glass;
}

fn status_color(s: TmState, pal: &RfPalette) -> u32 {
    match s {
        TmState::Running => pal.ok_green,
        TmState::Ready => pal.accent,
        TmState::Blocked => pal.text_tertiary,
        TmState::Terminated => pal.danger,
    }
}

#[allow(clippy::too_many_arguments)]
fn draw_processes<S: PixelSink>(
    sink: &mut S,
    win: ClipRect,
    state: &TaskMgrState,
    pal: &RfPalette,
    clip: &ClipRect,
    face12: ntfont::FontFace,
    _face13: ntfont::FontFace,
    face13s: ntfont::FontFace,
) {
    let hdr = header_rect(win);
    let name_x = hdr.x + 8;
    let pid_x = win.x + win.w - 250;
    let status_x = win.x + win.w - 150;
    for (x, label) in [(name_x, "Name"), (pid_x, "PID"), (status_x, "Status")] {
        draw_text_aa_clipped(sink, x, hdr.y + 4, label, pal.text_tertiary, face12, clip);
    }
    // divider under the header
    fill_rounded_rect_blend(
        sink,
        ClipRect {
            x: hdr.x,
            y: hdr.y + HEADER_H - 1,
            w: hdr.w,
            h: 1,
        },
        0,
        0x00FF_FFFF,
        pal.divider_alpha as u32,
        clip,
    );
    let list = list_rect(win);
    let sel = state.selected_index();
    let enabled = state.can_end_task();
    for (i, row) in state.rows().iter().enumerate() {
        let rr = row_rect(win, i);
        if rr.y >= list.y + list.h {
            break;
        }
        if Some(i) == sel {
            fill_rounded_rect_blend(sink, rr, 7, pal.accent, 46, clip);
        }
        let name = core::str::from_utf8(row.name_text()).unwrap_or("");
        draw_text_vcenter(sink, name_x, rr, name, pal.text, face13s, clip);
        let mut pbuf = [0u8; 12];
        let pn = fmt_dec(row.pid as u64, &mut pbuf);
        let pid_s = core::str::from_utf8(&pbuf[..pn]).unwrap_or("");
        draw_text_vcenter(sink, pid_x, rr, pid_s, pal.text_secondary, face12, clip);
        draw_text_vcenter(
            sink,
            status_x,
            rr,
            row.status.label(),
            status_color(row.status, pal),
            face12,
            clip,
        );
    }
    if state.row_count == 0 {
        draw_text_aa_clipped(
            sink,
            name_x,
            list.y + 8,
            "No processes",
            pal.text_tertiary,
            face12,
            clip,
        );
    }
    // Footer: End Task button (bottom-right, Win11-style).
    let btn = end_task_rect(win);
    if enabled {
        fill_rounded_rect_blend(sink, btn, 8, pal.ferry_orange, 255, clip);
        draw_text_vcenter(
            sink,
            btn.x + 22,
            btn,
            "End Task",
            0x0016_0B02,
            face13s,
            clip,
        );
    } else {
        fill_rounded_rect_blend(sink, btn, 8, 0x00FF_FFFF, 14, clip);
        draw_text_vcenter(
            sink,
            btn.x + 22,
            btn,
            "End Task",
            pal.text_tertiary,
            face13s,
            clip,
        );
    }
}

#[allow(clippy::too_many_arguments)]
fn draw_performance<S: PixelSink>(
    sink: &mut S,
    win: ClipRect,
    state: &TaskMgrState,
    pal: &RfPalette,
    clip: &ClipRect,
    face12: ntfont::FontFace,
    face13s: ntfont::FontFace,
    face20s: ntfont::FontFace,
) {
    let x = win.x + 18;
    let mut y = content_y(win) + 58;
    // CPU headline
    let mut cbuf = [0u8; 16];
    let mut cn = 0usize;
    cn += fmt_dec(state.cpu_pct as u64, &mut cbuf[cn..]);
    cbuf[cn] = b'%';
    cn += 1;
    let cpu_s = core::str::from_utf8(&cbuf[..cn]).unwrap_or("");
    draw_text_aa_clipped(sink, x, y, "CPU", pal.text_secondary, face12, clip);
    y += 18;
    draw_text_aa_clipped(sink, x, y, cpu_s, pal.text, face20s, clip);
    draw_text_aa_clipped(
        sink,
        x + 150,
        y + 6,
        "scheduler busy ticks",
        pal.text_tertiary,
        face12,
        clip,
    );
    // Graph (60-sample history, % of 100 scale)
    let g = perf_graph_rect(win);
    fill_rounded_rect_blend(sink, g, 8, 0x00FF_FFFF, 10, clip);
    stroke_rounded_rect_blend(sink, g, 8, 0x00FF_FFFF, pal.border_alpha as u32, clip);
    let mut vals = [0u32; 60];
    let n = state.cpu_history.values(&mut vals);
    if n > 0 && g.w > 8 && g.h > 4 {
        let bw = (g.w - 8) as usize / 60;
        for (i, v) in vals[..n].iter().enumerate() {
            let bh = (*v as i64 * (g.h - 6) as i64 / 100).clamp(1, (g.h - 4) as i64) as i32;
            let bx = g.x + 4 + i as i32 * bw as i32;
            fill_rounded_rect_blend(
                sink,
                ClipRect {
                    x: bx,
                    y: g.y + g.h - 4 - bh,
                    w: (bw as i32 - 2).max(1),
                    h: bh,
                },
                1,
                pal.accent,
                210,
                clip,
            );
        }
    }
    // Memory + uptime block
    let my = g.y + g.h + 18;
    draw_text_aa_clipped(sink, x, my, "Memory", pal.text_secondary, face12, clip);
    let used_mb = frames_mb(state.mem_used_frames);
    let total_mb = frames_mb(state.mem_total_frames);
    let pct = mem_percent(state.mem_used_frames, state.mem_total_frames);
    let mut mbuf = [0u8; 48];
    let mut mn = 0usize;
    mn += fmt_dec(used_mb, &mut mbuf[mn..]);
    for &c in b" / " {
        mbuf[mn] = c;
        mn += 1;
    }
    mn += fmt_dec(total_mb, &mut mbuf[mn..]);
    for &c in b" MB (" {
        mbuf[mn] = c;
        mn += 1;
    }
    mn += fmt_dec(pct as u64, &mut mbuf[mn..]);
    mbuf[mn] = b'%';
    mn += 1;
    mbuf[mn] = b')';
    mn += 1;
    let ms = core::str::from_utf8(&mbuf[..mn]).unwrap_or("");
    draw_text_aa_clipped(sink, x + 72, my, ms, pal.text, face13s, clip);
    let bar = ClipRect {
        x,
        y: my + 22,
        w: (win.w - 36).max(0),
        h: 12,
    };
    fill_rounded_rect_blend(sink, bar, 6, 0x00FF_FFFF, 12, clip);
    let fw = (bar.w as i64 * pct as i64 / 100).max(0) as i32;
    if fw > 0 {
        fill_rounded_rect_blend(sink, ClipRect { w: fw, ..bar }, 6, pal.accent, 220, clip);
    }
    let uy = my + 22 + 14 + 10;
    draw_text_aa_clipped(sink, x, uy, "Uptime", pal.text_secondary, face12, clip);
    let mut ubuf = [0u8; 20];
    let un = fmt_uptime_long(state.uptime_secs, &mut ubuf);
    let us = core::str::from_utf8(&ubuf[..un]).unwrap_or("");
    draw_text_aa_clipped(sink, x + 72, uy, us, pal.text, face13s, clip);
    let ty = uy + 20;
    let mut tbuf = [0u8; 24];
    let mut tn = 0usize;
    for &c in b"Threads " {
        tbuf[tn] = c;
        tn += 1;
    }
    tn += fmt_dec(state.thread_count as u64, &mut tbuf[tn..]);
    for &c in b" | Windows " {
        tbuf[tn] = c;
        tn += 1;
    }
    tn += fmt_dec(state.window_count as u64, &mut tbuf[tn..]);
    let ts = core::str::from_utf8(&tbuf[..tn]).unwrap_or("");
    draw_text_aa_clipped(sink, x, ty, ts, pal.text_tertiary, face12, clip);
}

/// Draw the taskbar right-click context menu (single Task Manager item).
pub fn draw_task_manager_context_menu<S: PixelSink>(
    sink: &mut S,
    fb_w: i32,
    fb_h: i32,
    click_x: i32,
    pal: &RfPalette,
    blur: &[u32],
    bw: i32,
    bh: i32,
    clip: &ClipRect,
) {
    let r = context_menu_rect(fb_w, fb_h, click_x);
    drop_shadow_blend(sink, r, 10, 10, clip);
    fill_glass_surface(
        sink,
        r,
        10,
        pal.popup_tint,
        pal.popup_alpha as u32,
        48,
        28,
        blur,
        bw,
        bh,
        clip,
    );
    let item = context_menu_item_rect(fb_w, fb_h, click_x);
    fill_rounded_rect_blend(sink, item, 7, 0x00FF_FFFF, pal.hover_alpha as u32, clip);
    draw_app_icon(
        sink,
        item.x + 8,
        item.y + (item.h - 22) / 2,
        22,
        crate::rf_icons::AppIcon::TaskManager,
        255,
        clip,
    );
    draw_text_vcenter(
        sink,
        item.x + 40,
        item,
        "Task Manager",
        pal.text,
        ntfont::FontFace::new(ntfont::Weight::Semibold, 13),
        clip,
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    fn thread(id: u32, prio: u8, state: TmState) -> TmThreadInfo {
        TmThreadInfo {
            id,
            priority: prio,
            state,
        }
    }

    fn window(hwnd: u32, title: &[u8], visible: bool) -> TmWindowInfo {
        let mut w = TmWindowInfo {
            hwnd,
            title: [0; 24],
            title_len: 0,
            visible,
        };
        w.title_len = copy_name(&mut w.title, title);
        w
    }

    #[test]
    fn thread_names_and_cpu_math() {
        assert_eq!(thread_name(1), "System");
        assert_eq!(thread_name(101), "User App 1");
        assert_eq!(thread_name(999), "Thread");
        assert_eq!(cpu_percent(0, 0, 0, 100), 0);
        assert_eq!(cpu_percent(0, 50, 0, 100), 50);
        assert_eq!(cpu_percent(10, 10, 100, 200), 0);
        assert_eq!(cpu_percent(0, 200, 0, 100), 100); // clamped
        assert_eq!(cpu_percent(100, 50, 0, 100), 0); // backwards saturates
        assert_eq!(cpu_percent(0, 50, 100, 100), 0); // zero elapsed
        assert_eq!(mem_percent(0, 0), 0);
        assert_eq!(mem_percent(50, 100), 50);
        assert_eq!(mem_percent(200, 100), 100);
        assert_eq!(frames_mb(256), 1);
        assert_eq!(frames_mb(255), 0);
    }

    #[test]
    fn rows_windows_first_then_threads_by_id() {
        let mut st = TaskMgrState::new();
        st.set_windows(&[
            window(0x1004, b"NTOS Terminal", false),
            window(0x1000, b"File Explorer", true),
        ]);
        st.set_threads(&[
            thread(101, 16, TmState::Running),
            thread(1, 8, TmState::Blocked),
            thread(11, 17, TmState::Blocked),
        ]);
        let rows = st.rows();
        assert_eq!(rows.len(), 5);
        assert_eq!(rows[0].kind, RowKind::Window(0x1004));
        assert_eq!(rows[0].name_text(), b"NTOS Terminal");
        assert_eq!(rows[0].status, TmState::Blocked);
        assert_eq!(rows[1].status, TmState::Running);
        assert_eq!(rows[2].kind, RowKind::Thread(1));
        assert_eq!(rows[3].kind, RowKind::Thread(11));
        assert_eq!(rows[4].kind, RowKind::Thread(101));
        assert_eq!(rows[4].name_text(), b"User App 1");
        assert_eq!(&rows[4].detail[..rows[4].detail_len as usize], b"Prio 16");
    }

    #[test]
    fn selection_survives_rebuild_by_key() {
        let mut st = TaskMgrState::new();
        st.set_threads(&[thread(101, 16, TmState::Running)]);
        st.select(0);
        assert_eq!(st.selected().unwrap().kind, RowKind::Thread(101));
        // Rebuild with an extra earlier thread: selection follows key.
        st.set_threads(&[
            thread(101, 16, TmState::Running),
            thread(100, 8, TmState::Ready),
        ]);
        assert_eq!(st.selected_index(), Some(1));
        // Row vanishes -> selection cleared.
        st.set_threads(&[thread(100, 8, TmState::Ready)]);
        assert!(st.selected().is_none());
        assert_eq!(st.end_task_action(), EndAction::None);
    }

    #[test]
    fn end_task_guards() {
        let mut st = TaskMgrState::new();
        st.set_windows(&[window(0x1000, b"File Explorer", true)]);
        st.set_threads(&[
            thread(1, 8, TmState::Running),
            thread(101, 16, TmState::Running),
            thread(102, 16, TmState::Terminated),
        ]);
        // rows: [win, t1, t101, t102]
        st.select(1);
        assert_eq!(st.end_task_action(), EndAction::None, "system thread");
        st.select(2);
        assert_eq!(st.end_task_action(), EndAction::TerminateThread(101));
        st.select(3);
        assert_eq!(st.end_task_action(), EndAction::None, "terminated");
        st.select(0);
        assert_eq!(st.end_task_action(), EndAction::HideWindow(0x1000));
        assert!(st.can_end_task());
    }

    #[test]
    fn sampling_pushes_history_and_uptime_formats() {
        let mut st = TaskMgrState::new();
        st.sample(0, 100, 10, 100, 1);
        assert_eq!(st.cpu_history.len(), 0); // priming sample only
        st.sample(25, 200, 40, 100, 2);
        assert_eq!(st.cpu_pct, 25);
        st.sample(25, 300, 40, 100, 3);
        assert_eq!(st.cpu_pct, 0);
        assert_eq!(st.cpu_history.len(), 2);
        assert_eq!(st.cpu_history.latest(), 0);
        let mut out = [0u8; 20];
        let n = fmt_uptime_long(3661, &mut out);
        assert_eq!(&out[..n], b"01:01:01");
        let n = fmt_uptime_long(90061, &mut out);
        assert_eq!(&out[..n], b"1d 01:01:01");
        let n = fmt_uptime_long(59, &mut out);
        assert_eq!(&out[..n], b"00:00:59");
    }

    #[test]
    fn geometry_inside_window() {
        let win = ClipRect {
            x: 100,
            y: 50,
            w: 720,
            h: 520,
        };
        let tp = tab_rect(win, TmTab::Processes);
        let tf = tab_rect(win, TmTab::Performance);
        assert!(tp.x >= win.x && tf.x + tf.w <= win.x + win.w);
        assert!(tp.y >= win.y && tf.y + tf.h <= win.y + win.h);
        assert_eq!(row_rect(win, 0).y, header_rect(win).y + HEADER_H + 2);
        assert_eq!(row_rect(win, 1).y - row_rect(win, 0).y, ROW_H);
        let btn = end_task_rect(win);
        assert_eq!(btn.x + btn.w, win.x + win.w - 14);
        assert!(btn.y + btn.h <= win.y + win.h);
        let cm = context_menu_rect(1280, 800, 640);
        assert!(cm.x >= 0 && cm.x + cm.w <= 1280 && cm.y + cm.h < 800);
        let item = context_menu_item_rect(1280, 800, 640);
        assert_eq!(item.x, cm.x + 6);
    }

    #[test]
    fn renders_processes_and_performance() {
        use crate::fb::{FramebufferInfo, GopSink};
        use crate::rf_theme::RfPalette;
        let (w, h) = (720usize, 520usize);
        let info = FramebufferInfo::new(0x1000, w as u32, h as u32, (w * 4) as u32, 32, 1).unwrap();
        let mut mem = std::vec![0u8; w * h * 4];
        for px in mem.chunks_exact_mut(4) {
            px.copy_from_slice(&0x000C0C0Du32.to_le_bytes());
        }
        let blur = std::vec![0x000C0C0Du32; 320 * 200];
        let pal = RfPalette::obsidian(0, 2);
        let win = ClipRect {
            x: 0,
            y: 0,
            w: w as i32,
            h: h as i32,
        };
        let full = ClipRect::full(w as u32, h as u32);
        let mut st = TaskMgrState::new();
        st.set_windows(&[window(0x1000, b"File Explorer", true)]);
        st.set_threads(&[
            thread(101, 16, TmState::Running),
            thread(1, 8, TmState::Blocked),
        ]);
        st.select(2); // user thread row -> End Task enabled (orange)
        st.sample(0, 100, 100, 1000, 10);
        st.sample(40, 200, 400, 1000, 65);
        let has = |mem: &[u8], pred: &dyn Fn(u32) -> bool| {
            mem.chunks_exact(4)
                .any(|p| pred(u32::from_le_bytes(p.try_into().unwrap())))
        };
        {
            let mut sink = GopSink::new(info, &mut mem).unwrap();
            draw_task_manager(&mut sink, win, &st, &pal, &full, false);
        }
        // Ferry orange End Task button (enabled: user-thread row selected).
        assert!(
            has(&mem, &|c| (c >> 16 & 0xFF) > 200
                && (c >> 8 & 0xFF) < 160
                && (c & 0xFF) < 90),
            "ferry orange End Task pixels present"
        );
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
            let _ = std::fs::write(dir.join("scene5_processes.ppm"), ppm);
        }
        for px in mem.chunks_exact_mut(4) {
            px.copy_from_slice(&0x000C0C0Du32.to_le_bytes());
        }
        st.set_tab(TmTab::Performance);
        {
            let mut sink = GopSink::new(info, &mut mem).unwrap();
            draw_task_manager(&mut sink, win, &st, &pal, &full, false);
        }
        // Lavender accent (active tab pill / CPU graph bars).
        assert!(
            has(&mem, &|c| (c >> 16 & 0xFF) > 120 && (c & 0xFF) > 180),
            "lavender accent pixels present"
        );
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
            let _ = std::fs::write(dir.join("scene5_task_manager.ppm"), ppm);
        }
    }
}
