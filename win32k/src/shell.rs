//! Interactive shell state machine (M13.3): pointer cursor with
//! saturating/clamped motion, click-to-focus via WM hit-test, and
//! title-bar drag with on-screen clamping. A title-bar grab only
//! engages as a drag once the cursor has moved more than
//! `DRAG_THRESHOLD_PX` px (Manhattan) from the grab point, so a
//! plain click's jitter never shifts the window. Pure logic over
//! `WindowManager` — host-tested; the kernel feeds it decoded PS/2
//! packets (IRQ context only accumulates deltas/buttons; all shell
//! work happens in kernel thread context, never in the handler).
//!
//! Every mutating entry point returns the damaged rect (in
//! framebuffer coordinates, possibly empty) for the caller's
//! `DamageSet`, so repaint stays partial.

use crate::fb::DamageSet;
use crate::gdi::ClipRect;
use crate::window::{Hwnd, Window, WindowManager};

/// One pointer motion+button sample (kernel maps the PS/2
/// `MousePacket` onto this; button is level, edges are derived).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PointerDelta {
    pub dx: i32,
    pub dy: i32,
    pub left: bool,
}

const EMPTY: ClipRect = ClipRect {
    x: 0,
    y: 0,
    w: 0,
    h: 0,
};

/// Manhattan distance (px) the cursor must move from the
/// title-bar grab point before the grab engages as a drag:
/// `|dx| + |dy| > DRAG_THRESHOLD_PX`. Accumulates across samples
/// (it is measured from the grab point, not per-sample deltas),
/// so sub-threshold press jitter is a plain click, not a move.
const DRAG_THRESHOLD_PX: i32 = 3;

/// Maximum tick delta between two title-bar clicks that still
/// counts as a double-click (`tick - last_click_tick <=` this,
/// in caller-supplied tick units). The shell assumes no tick
/// rate of its own: at a nominal 20 Hz caller tick, 40 ticks is
/// ~2 seconds. The kernel chooses the tick scaling when it calls
/// [`Shell::note_title_click`].
pub const DOUBLE_CLICK_MAX_TICKS: u64 = 40;

/// Maximum Manhattan distance (`|dx| + |dy|`, px) between two
/// title-bar clicks that still counts as a double-click.
pub const DOUBLE_CLICK_MAX_DIST: i32 = 6;

pub const fn window_rect(w: &Window) -> ClipRect {
    ClipRect {
        x: w.x,
        y: w.y,
        w: w.w,
        h: w.h,
    }
}

/// Union (bounding box) of two rects; empty acts as identity.
pub fn union_rect(a: ClipRect, b: ClipRect) -> ClipRect {
    if a.is_empty() {
        return b;
    }
    if b.is_empty() {
        return a;
    }
    let x1 = (a.x as i64 + a.w as i64).max(b.x as i64 + b.w as i64);
    let y1 = (a.y as i64 + a.h as i64).max(b.y as i64 + b.h as i64);
    ClipRect {
        x: a.x.min(b.x),
        y: a.y.min(b.y),
        w: (x1 - a.x.min(b.x) as i64) as i32,
        h: (y1 - a.y.min(b.y) as i64) as i32,
    }
}

/// Clamp a cursor position into [0, fb_w)×[0, fb_h) (saturating;
/// degenerate framebuffers clamp to the origin).
pub fn clamp_cursor(x: i64, y: i64, fb_w: i32, fb_h: i32) -> (i32, i32) {
    let max_x = if fb_w > 0 { fb_w - 1 } else { 0 };
    let max_y = if fb_h > 0 { fb_h - 1 } else { 0 };
    (
        x.clamp(0, max_x as i64) as i32,
        y.clamp(0, max_y as i64) as i32,
    )
}

/// Clamp a dragged window's top-left so its title bar stays reachable:
/// x ∈ [32-w, fb_w-32] (≥32px always visible), y ∈ [0, fb_h-8].
/// Degenerate framebuffers clamp everything to the origin.
pub fn clamp_window_pos(px: i64, py: i64, w: i32, fb_w: i32, fb_h: i32) -> (i32, i32) {
    if fb_w <= 0 || fb_h <= 0 {
        return (0, 0);
    }
    let min_x = 32i64 - w as i64;
    let max_x = fb_w as i64 - 32;
    let max_y = (fb_h - 8).max(0) as i64;
    (
        px.clamp(min_x, max_x.max(min_x)) as i32,
        py.clamp(0, max_y) as i32,
    )
}

/// Desktop-bounds variant: keep the *whole window* inside
/// `[0, fb_w) x [0, bottom)` (bottom = desktop area above the
/// taskbar), so dragged windows never slide under the taskbar or
/// off the right edge. Oversized windows fall back to the
/// title-visible clamp. Grab offsets are preserved by the caller.
pub fn clamp_window_pos_in(px: i64, py: i64, w: i32, h: i32, fb_w: i32, bottom: i32) -> (i32, i32) {
    if fb_w <= 0 || bottom <= 0 {
        return (0, 0);
    }
    let (fallback_x, fallback_y) = clamp_window_pos(px, py, w, fb_w, bottom);
    let cx = if w > 0 && w <= fb_w {
        px.clamp(0, (fb_w - w) as i64) as i32
    } else {
        fallback_x
    };
    let cy = if h > 0 && h <= bottom {
        py.clamp(0, (bottom - h) as i64) as i32
    } else {
        fallback_y
    };
    (cx, cy)
}

/// Rect occupied by a maximized window: the full framebuffer
/// width from the top of the screen down to (but not including)
/// the taskbar strip, i.e. `{0, 0, fb_w, fb_h - taskbar_h}`.
///
/// Degenerate inputs yield `EMPTY` (a 0x0 rect at the origin):
/// non-positive `fb_w`/`fb_h`, or a taskbar that consumes the
/// whole height (`taskbar_h >= fb_h`, never a negative height).
/// A negative `taskbar_h` is clamped to 0 (no taskbar), matching
/// the `.max(0)` clamps elsewhere in this module. Height math is
/// done in i64 so extreme inputs cannot overflow.
pub fn maximized_rect(fb_w: i32, fb_h: i32, taskbar_h: i32) -> ClipRect {
    let h = fb_h as i64 - taskbar_h.max(0) as i64;
    if fb_w <= 0 || h <= 0 {
        return EMPTY;
    }
    // h <= fb_h <= i32::MAX here, so the cast cannot truncate.
    ClipRect {
        x: 0,
        y: 0,
        w: fb_w,
        h: h as i32,
    }
}

/// Left-half snap rect: `{0, 0, fb_w / 2, fb_h - taskbar_h}`.
/// Odd widths give the extra pixel to the right half (see
/// [`snap_right_rect`]), so the two halves tile the maximized
/// rect exactly with no gap or overlap.
///
/// Degenerate inputs yield `EMPTY`: non-positive `fb_w`/`fb_h`,
/// a taskbar consuming the whole height (`taskbar_h >= fb_h`),
/// or a width so small the left half would be 0px wide
/// (`fb_w == 1`). A negative `taskbar_h` is clamped to 0,
/// matching [`maximized_rect`]. Width/height math is done in
/// i64 so extreme inputs cannot overflow.
pub fn snap_left_rect(fb_w: i32, fb_h: i32, taskbar_h: i32) -> ClipRect {
    let h = fb_h as i64 - taskbar_h.max(0) as i64;
    if fb_w <= 0 || h <= 0 {
        return EMPTY;
    }
    let half_w = fb_w as i64 / 2;
    if half_w <= 0 {
        return EMPTY;
    }
    // half_w <= fb_w and h <= fb_h here, so casts cannot truncate.
    ClipRect {
        x: 0,
        y: 0,
        w: half_w as i32,
        h: h as i32,
    }
}

/// Right-half snap rect: `{fb_w / 2, 0, fb_w - fb_w / 2,
/// fb_h - taskbar_h}` (takes the extra pixel on odd widths).
/// Degenerates and clamps match [`snap_left_rect`].
pub fn snap_right_rect(fb_w: i32, fb_h: i32, taskbar_h: i32) -> ClipRect {
    let h = fb_h as i64 - taskbar_h.max(0) as i64;
    if fb_w <= 0 || h <= 0 {
        return EMPTY;
    }
    let half_w = fb_w as i64 / 2;
    let w = fb_w as i64 - half_w;
    if w <= 0 {
        return EMPTY;
    }
    // half_w + w == fb_w and h <= fb_h, so casts cannot truncate.
    ClipRect {
        x: half_w as i32,
        y: 0,
        w: w as i32,
        h: h as i32,
    }
}

/// Cursor footprint rect at (x,y) (for damage union on move).
/// Padded by 1px on every side: the sprite's black outline pass
/// extends 1px beyond the white arrow on the left/right/bottom,
/// and those outline pixels must be inside the damage rect or
/// they survive as permanent 1px black artifacts along the path.
pub const fn cursor_rect(x: i32, y: i32) -> ClipRect {
    ClipRect {
        x: x - 1,
        y: y - 1,
        w: crate::fb::CURSOR_W + 2,
        h: crate::fb::CURSOR_H + 2,
    }
}

/// Damage needed when the cursor moves from `old` to `new`
/// (bounding union of both footprints; empty when unmoved).
pub fn cursor_damage(old: (i32, i32), new: (i32, i32)) -> ClipRect {
    if old == new {
        return EMPTY;
    }
    union_rect(cursor_rect(old.0, old.1), cursor_rect(new.0, new.1))
}

/// Result of feeding one byte to the line editor.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LineEvent {
    /// Byte consumed, line still being edited.
    Pending,
    /// Enter pressed: `line()` holds the completed line.
    Ready,
    /// Ctrl-C (ETX): line discarded.
    Aborted,
}

/// Fixed-capacity line-buffered console input (M13.5): append-only
/// editing with backspace pop, CR/LF submit, ETX abort. Overflow
/// bytes are dropped (line stays intact, capacity-bounded) —
/// never wraps, never overruns.
#[derive(Clone, Copy, Debug)]
pub struct LineEditor {
    buf: [u8; 64],
    len: usize,
}

impl LineEditor {
    pub const CAPACITY: usize = 64;

    pub const fn new() -> Self {
        Self {
            buf: [0; 64],
            len: 0,
        }
    }

    pub const fn len(&self) -> usize {
        self.len
    }

    pub const fn is_empty(&self) -> bool {
        self.len == 0
    }

    pub fn line(&self) -> &[u8] {
        &self.buf[..self.len]
    }

    pub fn clear(&mut self) {
        self.len = 0;
    }

    /// Feed one input byte. CR and LF both submit (a CRLF pair
    /// submits once on CR; the LF then submits an empty line —
    /// callers that echo should treat empty-ready as re-prompt).
    pub fn feed_byte(&mut self, b: u8) -> LineEvent {
        match b {
            0x03 => {
                // ETX abort
                self.len = 0;
                LineEvent::Aborted
            }
            b'\r' | b'\n' => LineEvent::Ready,
            0x7F | 0x08 => {
                // DEL / BS: pop last byte if any.
                self.len = self.len.saturating_sub(1);
                LineEvent::Pending
            }
            0x20..=0x7E => {
                if self.len < Self::CAPACITY {
                    self.buf[self.len] = b;
                    self.len += 1;
                }
                LineEvent::Pending
            }
            _ => LineEvent::Pending, // control bytes ignored
        }
    }
}

impl Default for LineEditor {
    fn default() -> Self {
        Self::new()
    }
}

/// Active title-bar grab: the window, the cursor's offset into
/// it at press time, and the cursor position at press time.
/// `engaged` latches true once the cursor moves more than
/// `DRAG_THRESHOLD_PX` (Manhattan) from `(grab_cx, grab_cy)`;
/// until then the grab is pending and motion never moves the
/// window (a click). Private: not part of the public API.
#[derive(Clone, Copy, Debug)]
struct DragState {
    hwnd: Hwnd,
    /// Cursor offset within the window at grab time.
    off_x: i32,
    off_y: i32,
    /// Cursor position at grab time (threshold reference).
    grab_cx: i32,
    grab_cy: i32,
    /// True once the drag threshold has been crossed.
    engaged: bool,
}

/// Interactive shell state: cursor, button level, active drag.
#[derive(Clone, Copy, Debug)]
pub struct Shell {
    pub cursor_x: i32,
    pub cursor_y: i32,
    pub left_down: bool,
    /// Pending/engaged title-bar grab, if the button is held.
    drag: Option<DragState>,
    fb_w: i32,
    fb_h: i32,
    /// Bottom edge (exclusive) for dragged windows; the cursor
    /// itself keeps the full framebuffer range (taskbar reachable).
    drag_bottom: i32,
    pub last_key: u8,
    pub key_count: u32,
    /// Pending title-bar click for double-click detection (see
    /// `note_title_click`): caller tick, position, and window of
    /// the last noted click. `last_click_hwnd == Hwnd::INVALID`
    /// means no click is pending (fresh shell, or a completed
    /// double-click awaiting the next pair's first click).
    last_click_tick: u64,
    last_click_x: i32,
    last_click_y: i32,
    last_click_hwnd: Hwnd,
}

impl Shell {
    pub const fn new(fb_w: u32, fb_h: u32) -> Self {
        Self {
            cursor_x: if fb_w > 0 { (fb_w / 2) as i32 } else { 0 },
            cursor_y: if fb_h > 0 { (fb_h / 2) as i32 } else { 0 },
            left_down: false,
            drag: None,
            fb_w: fb_w as i32,
            fb_h: fb_h as i32,
            drag_bottom: fb_h as i32,
            last_key: 0,
            key_count: 0,
            last_click_tick: 0,
            last_click_x: 0,
            last_click_y: 0,
            last_click_hwnd: Hwnd::INVALID,
        }
    }

    /// Shell whose dragged windows stay inside `[0, drag_bottom)`
    /// vertically (e.g. above a 36px taskbar at `fb_h - 36`), while
    /// the cursor keeps the full framebuffer range.
    pub const fn with_drag_bounds(fb_w: u32, fb_h: u32, drag_bottom: u32) -> Self {
        Self {
            cursor_x: if fb_w > 0 { (fb_w / 2) as i32 } else { 0 },
            cursor_y: if fb_h > 0 { (fb_h / 2) as i32 } else { 0 },
            left_down: false,
            drag: None,
            fb_w: fb_w as i32,
            fb_h: fb_h as i32,
            drag_bottom: (if drag_bottom < fb_h {
                drag_bottom
            } else {
                fb_h
            }) as i32,
            last_key: 0,
            key_count: 0,
            last_click_tick: 0,
            last_click_x: 0,
            last_click_y: 0,
            last_click_hwnd: Hwnd::INVALID,
        }
    }

    /// True from a title-bar press until release, whether the
    /// grab is still pending (below the engagement threshold)
    /// or engaged as a drag. Unchanged from before the threshold
    /// existed: press → true, release → false.
    pub const fn is_dragging(&self) -> bool {
        self.drag.is_some()
    }

    /// The window currently grabbed/dragged, if any (for fast-path
    /// rendering of the dragged surface during a move).
    pub const fn drag_hwnd(&self) -> Option<Hwnd> {
        match &self.drag {
            Some(d) => Some(d.hwnd),
            None => None,
        }
    }

    /// Note a title-bar press at (`x`, `y`) on `hwnd` and report
    /// whether it completes a double-click (title-bar
    /// maximize/restore should toggle on `true`). The kernel
    /// calls this on title-bar presses. Returns `true` iff a
    /// click is pending for the *same* (valid) `hwnd`, the
    /// Manhattan distance from it is `<= DOUBLE_CLICK_MAX_DIST`,
    /// and the tick delta is `<= DOUBLE_CLICK_MAX_TICKS`. The
    /// first click ever noted (no pending click) returns `false`.
    ///
    /// Tick units are caller-supplied: the shell only compares
    /// deltas, so the caller picks the scaling (40 ticks is ~2s
    /// at a nominal 20 Hz tick). The delta uses `wrapping_sub`,
    /// so a wrapping `u64` tick counter still compares correctly
    /// across the wrap point (and a backwards tick reads as a
    /// huge delta, never a double-click). Distance math is i64,
    /// so extreme coordinates cannot overflow.
    ///
    /// Stored state is updated either way: a click that does not
    /// complete a double-click (wrong window, too far, or too
    /// late) becomes the pending reference for the next click.
    /// The one exception is a *completed* double-click: its
    /// tick/position are stored, but the pending hwnd is cleared
    /// to `Hwnd::INVALID`, so the next click starts a fresh pair
    /// and returns `false` even inside the window of the second
    /// click (a triple-click does not retrigger; a fourth click
    /// within window of the third completes a new double-click).
    pub fn note_title_click(&mut self, hwnd: Hwnd, x: i32, y: i32, tick: u64) -> bool {
        let dist = (x as i64 - self.last_click_x as i64).abs()
            + (y as i64 - self.last_click_y as i64).abs();
        let dt = tick.wrapping_sub(self.last_click_tick);
        let is_double = hwnd.is_valid()
            && self.last_click_hwnd == hwnd
            && dist <= DOUBLE_CLICK_MAX_DIST as i64
            && dt <= DOUBLE_CLICK_MAX_TICKS;
        self.last_click_tick = tick;
        self.last_click_x = x;
        self.last_click_y = y;
        self.last_click_hwnd = if is_double { Hwnd::INVALID } else { hwnd };
        is_double
    }

    /// Apply one pointer sample: motion (with drag), then button
    /// edge (press→focus+grab, release→drop). A pending grab
    /// moves the window only once motion crosses
    /// `DRAG_THRESHOLD_PX` from the grab point. Returns damaged rect.
    pub fn on_pointer(&mut self, wm: &mut WindowManager, d: PointerDelta) -> ClipRect {
        let mut damage = EMPTY;
        // Motion first so a press+move packet drags from the new pos.
        let (nx, ny) = clamp_cursor(
            self.cursor_x as i64 + d.dx as i64,
            self.cursor_y as i64 + d.dy as i64,
            self.fb_w,
            self.fb_h,
        );
        self.cursor_x = nx;
        self.cursor_y = ny;
        if let Some(mut drag) = self.drag {
            if let Ok(w) = wm.get(drag.hwnd) {
                if !drag.engaged {
                    // Engage only once the cursor has moved more
                    // than the threshold (Manhattan) from the
                    // grab point; below it the press is a click
                    // and the window must not shift. Distance is
                    // from the grab point, so it accumulates over
                    // many small samples. i64 math: no overflow.
                    let dist = (nx as i64 - drag.grab_cx as i64).abs()
                        + (ny as i64 - drag.grab_cy as i64).abs();
                    if dist > DRAG_THRESHOLD_PX as i64 {
                        drag.engaged = true;
                        self.drag = Some(drag);
                    }
                }
                if drag.engaged {
                    let (ww, old) = (w.w, window_rect(w));
                    let (tx, ty) = clamp_window_pos_in(
                        nx as i64 - drag.off_x as i64,
                        ny as i64 - drag.off_y as i64,
                        ww,
                        old.h,
                        self.fb_w,
                        self.drag_bottom,
                    );
                    if tx != old.x || ty != old.y {
                        let _ = wm.move_window(drag.hwnd, tx, ty, ww, old.h);
                        damage = union_rect(
                            damage,
                            union_rect(old, window_rect(wm.get(drag.hwnd).unwrap())),
                        );
                    }
                }
            } else {
                self.drag = None; // window destroyed mid-drag
            }
        }
        // Button edges. Press anywhere focuses; drag grabs only
        // from the title bar (desktop convention, M15). The grab
        // is pending until motion crosses the threshold above.
        if d.left && !self.left_down {
            if let Some(hit) = wm.hit_test(nx, ny) {
                let _ = wm.show_window(hit, true); // focus (z-order v1 unchanged)
                if let Ok(w) = wm.get(hit) {
                    if ny < w.y + crate::fb::WINDOW_TITLE_H {
                        self.drag = Some(DragState {
                            hwnd: hit,
                            off_x: nx - w.x,
                            off_y: ny - w.y,
                            grab_cx: nx,
                            grab_cy: ny,
                            engaged: false,
                        });
                    }
                    damage = union_rect(damage, window_rect(w));
                }
            }
        } else if !d.left && self.left_down {
            if let Some(drag) = self.drag.take() {
                // Engaged drag: final window rect damage, as
                // before. Released while still pending: a plain
                // click — no drag damage beyond the focus rect
                // already returned on press.
                if drag.engaged {
                    if let Ok(w) = wm.get(drag.hwnd) {
                        damage = union_rect(damage, window_rect(w));
                    }
                }
            }
        }
        self.left_down = d.left;
        damage
    }

    /// Keyboard byte from the IRQ ring (counted; echo is the
    /// caller's rendering choice — no damage by itself in v1).
    /// Returns true when the byte requests shell quit (ESC 0x1B).
    pub fn on_key(&mut self, c: u8) -> bool {
        self.last_key = c;
        self.key_count = self.key_count.saturating_add(1);
        c == 0x1B
    }

    /// Sync to an absolute cursor position reported by the IRQ
    /// layer (atomics updated in handler context): converts to a
    /// delta against the shell cursor and applies pointer rules.
    /// Idempotent when already there (no damage).
    pub fn sync_cursor(
        &mut self,
        wm: &mut WindowManager,
        abs_x: i32,
        abs_y: i32,
        left: bool,
    ) -> ClipRect {
        let (cx, cy) = clamp_cursor(abs_x as i64, abs_y as i64, self.fb_w, self.fb_h);
        self.on_pointer(
            wm,
            PointerDelta {
                dx: cx - self.cursor_x,
                dy: cy - self.cursor_y,
                left,
            },
        )
    }

    /// Convenience: feed a damage into a set if non-empty.
    pub fn add_damage(set: &mut DamageSet, r: ClipRect) {
        if !r.is_empty() {
            set.add(r);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn wm_with_two() -> (WindowManager, Hwnd, Hwnd) {
        let mut wm = WindowManager::new();
        wm.register_class("C").unwrap();
        let a = wm
            .create_window("C", "A", 48, 48, 360, 220, 0, 0, Hwnd::INVALID)
            .unwrap();
        let b = wm
            .create_window("C", "B", 180, 140, 320, 190, 0, 0, Hwnd::INVALID)
            .unwrap();
        wm.show_window(a, true).unwrap();
        wm.show_window(b, true).unwrap();
        (wm, a, b)
    }

    #[test]
    fn cursor_clamps_saturating() {
        let mut sh = Shell::new(1280, 800);
        assert_eq!((sh.cursor_x, sh.cursor_y), (640, 400));
        let (mut wm, _, _) = wm_with_two();
        let d = sh.on_pointer(
            &mut wm,
            PointerDelta {
                dx: i32::MAX,
                dy: i32::MIN,
                left: false,
            },
        );
        assert!(d.is_empty());
        assert_eq!((sh.cursor_x, sh.cursor_y), (1279, 0));
    }

    #[test]
    fn drag_clamps_inside_desktop_bounds() {
        // Direct clamp helper: whole window inside [0,1280) x [0,764).
        assert_eq!(
            clamp_window_pos_in(5000, 5000, 200, 100, 1280, 764),
            (1080, 664)
        );
        assert_eq!(clamp_window_pos_in(-50, -50, 200, 100, 1280, 764), (0, 0));
        assert_eq!(
            clamp_window_pos_in(300, 300, 200, 100, 1280, 764),
            (300, 300)
        );
        // Oversized window falls back to title-visible clamping.
        let (x, y) = clamp_window_pos_in(5000, 5000, 2000, 900, 1280, 764);
        assert_eq!(x, 1280 - 32);
        assert_eq!(y, 764 - 8);
        // Shell-level: grab offset preserved, stops at taskbar edge.
        let mut wm = WindowManager::new();
        wm.register_class("C").unwrap();
        let a = wm
            .create_window("C", "A", 100, 600, 200, 100, 0, 0, Hwnd::INVALID)
            .unwrap();
        wm.show_window(a, true).unwrap();
        let mut sh = Shell::with_drag_bounds(1280, 800, 764);
        // Press title bar at (150,610): grab offset (50,10).
        let _ = sh.sync_cursor(&mut wm, 150, 610, true);
        assert!(sh.is_dragging());
        // Drag far down-right: window stops at (1080, 664).
        let _ = sh.sync_cursor(&mut wm, 1200, 790, true);
        let w = wm.get(a).unwrap();
        assert_eq!((w.x, w.y), (1080, 664));
        // Cursor itself still reaches the taskbar strip.
        assert_eq!((sh.cursor_x, sh.cursor_y), (1200, 790));
        let _ = sh.sync_cursor(&mut wm, 1200, 790, false);
        assert!(!sh.is_dragging());
    }

    #[test]
    fn press_focuses_top_and_drags_with_clamp() {
        let (mut wm, a, b) = wm_with_two();
        let mut sh = Shell::new(1280, 800);
        // Move into B's title bar (340,150): hit-test top = B.
        sh.on_pointer(
            &mut wm,
            PointerDelta {
                dx: -300,
                dy: -250,
                left: false,
            },
        );
        assert_eq!((sh.cursor_x, sh.cursor_y), (340, 150));
        let dmg = sh.on_pointer(
            &mut wm,
            PointerDelta {
                dx: 0,
                dy: 0,
                left: true,
            },
        );
        assert_eq!(wm.focused(), b);
        assert!(sh.is_dragging());
        assert_eq!(dmg, window_rect(wm.get(b).unwrap()));
        // Drag by (+40,+30): B moves to (220,170); damage = union.
        let dmg = sh.on_pointer(
            &mut wm,
            PointerDelta {
                dx: 40,
                dy: 30,
                left: true,
            },
        );
        let bw = wm.get(b).unwrap();
        assert_eq!((bw.x, bw.y), (220, 170));
        assert_eq!(
            dmg,
            ClipRect {
                x: 180,
                y: 140,
                w: 360,
                h: 220
            }
        );
        // Wild drag: cursor clamps to (0,0); window keeps fully
        // on-screen (desktop-bounds clamp; grab offset was 160,80).
        let _ = sh.on_pointer(
            &mut wm,
            PointerDelta {
                dx: -1000,
                dy: -1000,
                left: true,
            },
        );
        let bw = wm.get(b).unwrap();
        assert_eq!((bw.x, bw.y), (0, 0)); // fully-on-screen clamp both axes
        assert_eq!(wm.get(a).unwrap().x, 48); // A unmoved
                                              // Release: drag ends; further motion does not move B.
        let _ = sh.on_pointer(
            &mut wm,
            PointerDelta {
                dx: 0,
                dy: 0,
                left: false,
            },
        );
        assert!(!sh.is_dragging());
        let _ = sh.on_pointer(
            &mut wm,
            PointerDelta {
                dx: 50,
                dy: 50,
                left: false,
            },
        );
        assert_eq!(wm.get(b).unwrap().x, 0);
    }

    #[test]
    fn press_outside_windows_is_noop() {
        let (mut wm, _a, b) = wm_with_two();
        let mut sh = Shell::new(1280, 800);
        sh.on_pointer(
            &mut wm,
            PointerDelta {
                dx: 600,
                dy: 350,
                left: false,
            },
        ); // (1240,750) empty desktop
        let dmg = sh.on_pointer(
            &mut wm,
            PointerDelta {
                dx: 0,
                dy: 0,
                left: true,
            },
        );
        assert!(dmg.is_empty());
        assert!(!sh.is_dragging());
        assert_eq!(wm.focused(), b); // unchanged (still B from setup)
        let _ = sh.on_pointer(
            &mut wm,
            PointerDelta {
                dx: 0,
                dy: 0,
                left: false,
            },
        );
    }

    #[test]
    fn sync_cursor_idempotent_and_drags() {
        let (mut wm, _a, b) = wm_with_two();
        let mut sh = Shell::new(1280, 800);
        // Sync to B's title bar (340,150) without button: no damage,
        // cursor matches absolute report.
        let d = sh.sync_cursor(&mut wm, 340, 150, false);
        assert!(d.is_empty());
        assert_eq!((sh.cursor_x, sh.cursor_y), (340, 150));
        // Re-sync to same spot: still no damage (idempotent).
        assert!(sh.sync_cursor(&mut wm, 340, 150, false).is_empty());
        // Press via sync (title bar), then sync-drag + release.
        let _ = sh.sync_cursor(&mut wm, 340, 150, true);
        assert!(sh.is_dragging());
        let _ = sh.sync_cursor(&mut wm, 380, 180, true);
        assert_eq!((wm.get(b).unwrap().x, wm.get(b).unwrap().y), (220, 170));
        let _ = sh.sync_cursor(&mut wm, 380, 180, false);
        assert!(!sh.is_dragging());
        // Out-of-range absolute reports clamp, never panic/wrap.
        let _ = sh.sync_cursor(&mut wm, i32::MAX, i32::MIN, false);
        assert_eq!((sh.cursor_x, sh.cursor_y), (1279, 0));
    }

    #[test]
    fn cursor_damage_and_key_quit() {
        assert!(cursor_damage((10, 10), (10, 10)).is_empty());
        let d = cursor_damage((10, 10), (30, 25));
        assert_eq!(
            d,
            ClipRect {
                x: 9,
                y: 9,
                w: 46,
                h: 51
            }
        );
        let mut sh = Shell::new(800, 600);
        assert!(!sh.on_key(b'a'));
        assert!(sh.on_key(0x1B)); // ESC requests quit
        assert_eq!(sh.key_count, 2);
        assert_eq!(sh.last_key, 0x1B);
    }

    #[test]
    fn line_editor_editing_rules() {
        let mut ed = LineEditor::new();
        for &b in b"HELLO" {
            assert_eq!(ed.feed_byte(b), LineEvent::Pending);
        }
        assert_eq!(ed.line(), b"HELLO");
        // Backspace (DEL and BS) pops; empty backspace is a no-op.
        assert_eq!(ed.feed_byte(0x7F), LineEvent::Pending);
        assert_eq!(ed.line(), b"HELL");
        assert_eq!(ed.feed_byte(b'P'), LineEvent::Pending);
        assert_eq!(ed.line(), b"HELLP");
        assert_eq!(ed.feed_byte(b'\r'), LineEvent::Ready);
        assert_eq!(ed.line(), b"HELLP");
        ed.clear();
        assert!(ed.is_empty());
        assert_eq!(ed.feed_byte(0x08), LineEvent::Pending); // BS on empty
        assert!(ed.is_empty());
        // LF also submits (empty line is a ready empty line).
        assert_eq!(ed.feed_byte(b'\n'), LineEvent::Ready);
        assert!(ed.is_empty());
        // ETX aborts and clears.
        for &b in b"junk" {
            let _ = ed.feed_byte(b);
        }
        assert_eq!(ed.feed_byte(0x03), LineEvent::Aborted);
        assert!(ed.is_empty());
        // Control bytes are ignored.
        assert_eq!(ed.feed_byte(0x01), LineEvent::Pending);
        assert!(ed.is_empty());
    }

    #[test]
    fn line_editor_overflow_is_bounded() {
        let mut ed = LineEditor::new();
        for _ in 0..200 {
            ed.feed_byte(b'x');
        }
        assert_eq!(ed.len(), LineEditor::CAPACITY);
        assert!(ed.line().iter().all(|&b| b == b'x'));
        // Backspace frees exactly one slot; next char fills it.
        ed.feed_byte(0x7F);
        ed.feed_byte(b'y');
        assert_eq!(ed.len(), LineEditor::CAPACITY);
        assert_eq!(*ed.line().last().unwrap(), b'y');
    }

    #[test]
    fn hold_drag_via_sync_and_button_bounce() {
        let (mut wm, a, b) = wm_with_two();
        let mut sh = Shell::new(1280, 800);
        // Press on A's title bar (100,60): focus A, grab (52,12).
        let _ = sh.sync_cursor(&mut wm, 100, 60, true);
        assert_eq!(wm.focused(), a);
        assert!(sh.is_dragging());
        // Hold + move: A follows (offset preserved).
        let _ = sh.sync_cursor(&mut wm, 150, 130, true);
        assert_eq!((wm.get(a).unwrap().x, wm.get(a).unwrap().y), (98, 118));
        // Release observed via statics sync: drag ends, A stays.
        let _ = sh.sync_cursor(&mut wm, 150, 130, false);
        assert!(!sh.is_dragging());
        let _ = sh.sync_cursor(&mut wm, 300, 300, false);
        assert_eq!(wm.get(a).unwrap().x, 98);
        // Bounce: press on B's title bar (300,150) → focus B, grab.
        let _ = sh.sync_cursor(&mut wm, 300, 150, true);
        assert_eq!(wm.focused(), b);
        assert!(sh.is_dragging());
        let _ = sh.sync_cursor(&mut wm, 320, 170, true);
        assert_eq!((wm.get(b).unwrap().x, wm.get(b).unwrap().y), (200, 160));
        // Dropped release mid-drag then sync with left=false ends it.
        let _ = sh.sync_cursor(&mut wm, 320, 170, false);
        assert!(!sh.is_dragging());
    }

    // Drag-threshold tests. The pre-existing drag tests above all
    // move tens of px from the grab point, far past the >3px
    // engagement threshold, so their expectations are unchanged
    // by the threshold; the tests below pin the new boundary.
    #[test]
    fn drag_subthreshold_moves_do_not_shift_window() {
        let (mut wm, _a, b) = wm_with_two();
        let mut sh = Shell::new(1280, 800);
        // Press B's title bar at (340,150): focus + pending grab,
        // grab offset (160,10). Press damage is the focus rect.
        let _ = sh.sync_cursor(&mut wm, 340, 150, false);
        let dmg = sh.sync_cursor(&mut wm, 340, 150, true);
        assert_eq!(wm.focused(), b);
        assert!(sh.is_dragging()); // pending grab: press→true (unchanged API)
        assert_eq!(dmg, window_rect(wm.get(b).unwrap()));
        // (+2,+1) is Manhattan 3 from the grab point: the rule is
        // >3 engages, so still pending — no move, no damage.
        let dmg = sh.on_pointer(
            &mut wm,
            PointerDelta {
                dx: 2,
                dy: 1,
                left: true,
            },
        );
        assert_eq!((wm.get(b).unwrap().x, wm.get(b).unwrap().y), (180, 140));
        assert!(dmg.is_empty());
        // Drifting back within the threshold also moves nothing.
        let _ = sh.sync_cursor(&mut wm, 341, 150, true);
        assert_eq!((wm.get(b).unwrap().x, wm.get(b).unwrap().y), (180, 140));
        // Release before crossing = plain click: no move, no drag
        // damage beyond the focus rect returned on press, grab gone.
        let dmg = sh.sync_cursor(&mut wm, 341, 150, false);
        assert!(dmg.is_empty());
        assert!(!sh.is_dragging());
        assert_eq!((wm.get(b).unwrap().x, wm.get(b).unwrap().y), (180, 140));
        // Later unpressed motion does not drag either.
        let _ = sh.sync_cursor(&mut wm, 500, 300, false);
        assert_eq!((wm.get(b).unwrap().x, wm.get(b).unwrap().y), (180, 140));
    }

    #[test]
    fn drag_crossing_threshold_moves_with_grab_offset_preserved() {
        let (mut wm, _a, b) = wm_with_two();
        let mut sh = Shell::new(1280, 800);
        let _ = sh.sync_cursor(&mut wm, 340, 150, false);
        let _ = sh.sync_cursor(&mut wm, 340, 150, true); // grab B, offset (160,10)
                                                         // 1px steps accumulate from the grab point (not per-sample
                                                         // deltas): 3px total is still pending, window unmoved.
        for _ in 0..3 {
            let _ = sh.on_pointer(
                &mut wm,
                PointerDelta {
                    dx: 1,
                    dy: 0,
                    left: true,
                },
            );
        }
        assert_eq!((wm.get(b).unwrap().x, wm.get(b).unwrap().y), (180, 140));
        // The 4th px crosses >3: the window jumps by the full
        // accumulated 4px with the grab offset preserved exactly.
        let dmg = sh.on_pointer(
            &mut wm,
            PointerDelta {
                dx: 1,
                dy: 0,
                left: true,
            },
        );
        assert_eq!((sh.cursor_x, sh.cursor_y), (344, 150));
        let bw = wm.get(b).unwrap();
        assert_eq!((bw.x, bw.y), (184, 140));
        assert_eq!((sh.cursor_x - bw.x, sh.cursor_y - bw.y), (160, 10));
        assert_eq!(
            dmg,
            ClipRect {
                x: 180,
                y: 140,
                w: 324,
                h: 190
            }
        );
        // Engagement latches: moving back to within 3px of the
        // grab point drags the window back following the cursor
        // instead of freezing/re-pending.
        let _ = sh.sync_cursor(&mut wm, 341, 150, true);
        assert_eq!((wm.get(b).unwrap().x, wm.get(b).unwrap().y), (181, 140));
        // Large move: offset still preserved exactly.
        let _ = sh.sync_cursor(&mut wm, 500, 300, true);
        assert_eq!((wm.get(b).unwrap().x, wm.get(b).unwrap().y), (340, 290));
        // Release after crossing: engaged-release damage is the
        // final window rect (as before), grab cleared.
        let dmg = sh.sync_cursor(&mut wm, 500, 300, false);
        assert_eq!(dmg, window_rect(wm.get(b).unwrap()));
        assert!(!sh.is_dragging());
        // Motion after that release does not drag.
        let _ = sh.sync_cursor(&mut wm, 600, 400, false);
        assert_eq!((wm.get(b).unwrap().x, wm.get(b).unwrap().y), (340, 290));
    }

    #[test]
    fn maximized_rect_geometry_and_degenerates() {
        // Normal: full width, height ends above the taskbar.
        assert_eq!(
            maximized_rect(1280, 800, 36),
            ClipRect {
                x: 0,
                y: 0,
                w: 1280,
                h: 764
            }
        );
        assert!(!maximized_rect(1280, 800, 36).is_empty());
        // Zero taskbar = whole framebuffer.
        assert_eq!(
            maximized_rect(800, 600, 0),
            ClipRect {
                x: 0,
                y: 0,
                w: 800,
                h: 600
            }
        );
        // Negative taskbar clamps to 0 (the defined guard), and
        // extreme inputs cannot overflow the i64 height math.
        assert_eq!(
            maximized_rect(1280, 800, -36),
            ClipRect {
                x: 0,
                y: 0,
                w: 1280,
                h: 800
            }
        );
        assert_eq!(
            maximized_rect(1280, 800, i32::MIN),
            ClipRect {
                x: 0,
                y: 0,
                w: 1280,
                h: 800
            }
        );
        assert_eq!(maximized_rect(1280, 800, i32::MAX), EMPTY);
        // Degenerate framebuffers → 0x0 rect at the origin.
        assert_eq!(maximized_rect(0, 800, 36), EMPTY);
        assert_eq!(maximized_rect(-1280, 800, 36), EMPTY);
        assert_eq!(maximized_rect(1280, 0, 36), EMPTY);
        assert_eq!(maximized_rect(1280, -800, 36), EMPTY);
        assert!(maximized_rect(0, 0, 0).is_empty());
        // Taskbar consuming the whole height (or more) → empty,
        // never a negative size.
        assert_eq!(maximized_rect(1280, 800, 800), EMPTY);
        assert_eq!(maximized_rect(1280, 800, 801), EMPTY);
        assert_eq!(maximized_rect(1280, 36, 36), EMPTY);
    }

    #[test]
    fn double_click_same_hwnd_within_window() {
        assert_eq!(DOUBLE_CLICK_MAX_TICKS, 40);
        assert_eq!(DOUBLE_CLICK_MAX_DIST, 6);
        let (_wm, a, _b) = wm_with_two();
        let mut sh = Shell::new(1280, 800);
        // First click only records the pending click.
        assert!(!sh.note_title_click(a, 100, 50, 10));
        // Same hwnd, Manhattan 3 (<= 6), delta 10 (<= 40): double.
        assert!(sh.note_title_click(a, 102, 51, 20));
        // via with_drag_bounds the pending state defaults the same
        // way (first click false, no stale pending from tick 0).
        let mut sh2 = Shell::with_drag_bounds(1280, 800, 764);
        assert!(!sh2.note_title_click(a, 100, 50, 0));
        assert!(sh2.note_title_click(a, 100, 50, 40));
    }

    #[test]
    fn double_click_different_hwnd_starts_new_pair() {
        let (_wm, a, b) = wm_with_two();
        let mut sh = Shell::new(1280, 800);
        assert!(!sh.note_title_click(a, 100, 50, 10));
        // Same spot/tick window but a different window: no double;
        // this click becomes B's pending reference instead.
        assert!(!sh.note_title_click(b, 100, 50, 20));
        assert!(sh.note_title_click(b, 101, 50, 30));
        // INVALID never completes a double-click, even back-to-back
        // at the same spot and tick.
        assert!(!sh.note_title_click(Hwnd::INVALID, 100, 50, 35));
        assert!(!sh.note_title_click(Hwnd::INVALID, 100, 50, 36));
    }

    #[test]
    fn double_click_distance_edge() {
        let (_wm, a, _b) = wm_with_two();
        // Manhattan exactly 6 (3+3) is still a double-click.
        let mut sh = Shell::new(1280, 800);
        assert!(!sh.note_title_click(a, 100, 50, 10));
        assert!(sh.note_title_click(a, 103, 53, 20));
        // Manhattan 7 (4+3) is not — and the failed click becomes
        // the new reference, so an identical follow-up completes.
        let mut sh = Shell::new(1280, 800);
        assert!(!sh.note_title_click(a, 100, 50, 10));
        assert!(!sh.note_title_click(a, 104, 53, 20));
        assert!(sh.note_title_click(a, 104, 53, 30));
        // Extreme coordinates: i64 distance math, no overflow/panic.
        let mut sh = Shell::new(1280, 800);
        assert!(!sh.note_title_click(a, i32::MIN, i32::MAX, 10));
        assert!(!sh.note_title_click(a, i32::MAX, i32::MIN, 20));
    }

    #[test]
    fn double_click_tick_edge() {
        let (_wm, a, _b) = wm_with_two();
        // Delta exactly 40 is still a double-click.
        let mut sh = Shell::new(1280, 800);
        assert!(!sh.note_title_click(a, 100, 50, 100));
        assert!(sh.note_title_click(a, 100, 50, 140));
        // Delta 41 is not — and that click becomes the new
        // reference, so a click 9 ticks after it completes.
        let mut sh = Shell::new(1280, 800);
        assert!(!sh.note_title_click(a, 100, 50, 100));
        assert!(!sh.note_title_click(a, 100, 50, 141));
        assert!(sh.note_title_click(a, 100, 50, 150));
    }

    #[test]
    fn double_click_triple_starts_new_pair() {
        let (_wm, a, _b) = wm_with_two();
        let mut sh = Shell::new(1280, 800);
        // Pair 1: first click false, second completes the double.
        assert!(!sh.note_title_click(a, 100, 50, 10));
        assert!(sh.note_title_click(a, 100, 50, 20));
        // Third click is inside the window/distance of the second,
        // but the completed pair was consumed: it starts a new
        // pair and returns false. The fourth completes pair 2.
        assert!(!sh.note_title_click(a, 100, 50, 30));
        assert!(sh.note_title_click(a, 100, 50, 40));
    }

    #[test]
    fn snap_rects_exact_even_and_odd() {
        // 1280x800 with a 36px taskbar: halves are 640x764.
        assert_eq!(
            snap_left_rect(1280, 800, 36),
            ClipRect {
                x: 0,
                y: 0,
                w: 640,
                h: 764
            }
        );
        assert_eq!(
            snap_right_rect(1280, 800, 36),
            ClipRect {
                x: 640,
                y: 0,
                w: 640,
                h: 764
            }
        );
        // Odd width 1281: left 640, right 641 starting at 640 —
        // the halves tile the full width with no gap/overlap.
        let left = snap_left_rect(1281, 800, 36);
        let right = snap_right_rect(1281, 800, 36);
        assert_eq!(
            left,
            ClipRect {
                x: 0,
                y: 0,
                w: 640,
                h: 764
            }
        );
        assert_eq!(
            right,
            ClipRect {
                x: 640,
                y: 0,
                w: 641,
                h: 764
            }
        );
        assert_eq!(left.w + right.w, 1281);
        assert_eq!(right.x, left.w);
        // No taskbar: halves span the whole framebuffer height.
        assert_eq!(
            snap_left_rect(800, 600, 0),
            ClipRect {
                x: 0,
                y: 0,
                w: 400,
                h: 600
            }
        );
        assert_eq!(
            snap_right_rect(800, 600, 0),
            ClipRect {
                x: 400,
                y: 0,
                w: 400,
                h: 600
            }
        );
    }

    #[test]
    fn snap_rects_degenerates() {
        // Non-positive framebuffer dimensions → EMPTY (both halves).
        for &(w, h) in &[(0, 800), (-1280, 800), (1280, 0), (1280, -800), (0, 0)] {
            assert_eq!(snap_left_rect(w, h, 36), EMPTY);
            assert_eq!(snap_right_rect(w, h, 36), EMPTY);
            assert!(snap_left_rect(w, h, 36).is_empty());
            assert!(snap_right_rect(w, h, 36).is_empty());
        }
        // Taskbar consuming the whole height (or more) → EMPTY,
        // never a negative height; extreme taskbar cannot overflow.
        assert_eq!(snap_left_rect(1280, 800, 800), EMPTY);
        assert_eq!(snap_right_rect(1280, 800, 800), EMPTY);
        assert_eq!(snap_left_rect(1280, 800, 801), EMPTY);
        assert_eq!(snap_right_rect(1280, 800, i32::MAX), EMPTY);
        // Negative taskbar clamps to 0 (as in maximized_rect).
        assert_eq!(
            snap_left_rect(1280, 800, -36),
            ClipRect {
                x: 0,
                y: 0,
                w: 640,
                h: 800
            }
        );
        assert_eq!(
            snap_right_rect(1280, 800, i32::MIN),
            ClipRect {
                x: 640,
                y: 0,
                w: 640,
                h: 800
            }
        );
        // 1px-wide framebuffer: left half would be 0px → EMPTY;
        // the right half owns the single column.
        assert_eq!(snap_left_rect(1, 800, 36), EMPTY);
        assert_eq!(
            snap_right_rect(1, 800, 36),
            ClipRect {
                x: 0,
                y: 0,
                w: 1,
                h: 764
            }
        );
    }

    #[test]
    fn damage_set_merges_clips_and_caps() {
        let mut ds = DamageSet::new(100, 100);
        ds.add(ClipRect {
            x: -10,
            y: -10,
            w: 30,
            h: 30,
        }); // clips to (0,0,20,20)
        assert_eq!(ds.count(), 1);
        assert_eq!(ds.rects()[0].w, 20);
        ds.add(ClipRect {
            x: 15,
            y: 15,
            w: 20,
            h: 20,
        }); // overlaps → merge to (0,0,35,35)
        assert_eq!(ds.count(), 1);
        assert_eq!(
            ds.rects()[0],
            ClipRect {
                x: 0,
                y: 0,
                w: 35,
                h: 35
            }
        );
        ds.add(ClipRect {
            x: 80,
            y: 80,
            w: 10,
            h: 10,
        }); // disjoint
        assert_eq!(ds.count(), 2);
        ds.add(ClipRect {
            x: 200,
            y: 200,
            w: 10,
            h: 10,
        }); // fully outside → dropped
        assert_eq!(ds.count(), 2);
        assert_eq!(
            ds.union_all(),
            ClipRect {
                x: 0,
                y: 0,
                w: 90,
                h: 90
            }
        );
        // Overflow: >8 disjoint entries stay bounded (collapse +
        // refill never exceeds capacity) and the union covers all.
        let mut big = DamageSet::new(1000, 1000);
        for i in 0..12 {
            big.add(ClipRect {
                x: i * 80,
                y: 0,
                w: 10,
                h: 10,
            });
            assert!(big.count() <= 8);
        }
        assert_eq!(big.union_all().w, 890); // 0..880+10
    }
}
