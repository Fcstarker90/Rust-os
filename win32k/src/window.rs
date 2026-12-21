//! Window manager core (M11): classes, window lifecycle, z-order
//! hit-testing, focus. Pure state (host-tested); message dispatch
//! lives in `queue.rs` + `user32`.

use ntabi::{KernelResult, NtStatus};

/// Window handle (0 = invalid).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Hwnd(pub u32);

impl Hwnd {
    pub const INVALID: Self = Self(0);
    pub const fn get(self) -> u32 {
        self.0
    }
    pub const fn is_valid(self) -> bool {
        self.0 != 0
    }
}

/// Window lifecycle state.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WindowState {
    Created,
    Visible,
    Destroyed,
}

/// One window.
#[derive(Clone, Copy, Debug)]
pub struct Window {
    pub hwnd: Hwnd,
    pub class_name: [u8; 32],
    pub class_len: usize,
    pub title: [u8; 64],
    pub title_len: usize,
    pub x: i32,
    pub y: i32,
    pub w: i32,
    pub h: i32,
    pub style: u32,
    /// WndProc registry index (user32 owns the table).
    pub proc_id: u32,
    pub parent: Hwnd,
    pub state: WindowState,
    /// Maximized flag (chrome state only; geometry is untouched —
    /// the compositor/caller decides how to honor it).
    pub maximized: bool,
}

const MAX_WINDOWS: usize = 64;
const MAX_CLASSES: usize = 16;
/// Coordinate sanity bounds (pixels fit typical displays generously).
const MAX_COORD: i32 = 32768;
const MAX_DIM: i32 = 16384;

fn put_fixed(dst: &mut [u8], s: &str) -> KernelResult<usize> {
    if s.len() > dst.len() {
        return Err(NtStatus::BUFFER_TOO_SMALL);
    }
    dst[..s.len()].copy_from_slice(s.as_bytes());
    Ok(s.len())
}

/// The window manager state.
pub struct WindowManager {
    windows: [Option<Window>; MAX_WINDOWS],
    classes: [[u8; 32]; MAX_CLASSES],
    class_lens: [usize; MAX_CLASSES],
    class_count: usize,
    next_hwnd: u32,
    focused: Hwnd,
}

impl WindowManager {
    pub const fn new() -> Self {
        Self {
            windows: [None; MAX_WINDOWS],
            classes: [[0; 32]; MAX_CLASSES],
            class_lens: [0; MAX_CLASSES],
            class_count: 0,
            next_hwnd: 0x1000,
            focused: Hwnd::INVALID,
        }
    }

    /// Register a window class (duplicate → CONFLICTING_ADDRESSES).
    pub fn register_class(&mut self, name: &str) -> KernelResult<()> {
        if name.is_empty() || name.len() > 32 {
            return Err(NtStatus::INVALID_PARAMETER);
        }
        if self.class_count >= MAX_CLASSES {
            return Err(NtStatus::NO_MEMORY);
        }
        for i in 0..self.class_count {
            if &self.classes[i][..self.class_lens[i]] == name.as_bytes() {
                return Err(NtStatus::CONFLICTING_ADDRESSES);
            }
        }
        let mut buf = [0u8; 32];
        let len = put_fixed(&mut buf, name)?;
        self.classes[self.class_count] = buf;
        self.class_lens[self.class_count] = len;
        self.class_count += 1;
        Ok(())
    }

    fn class_exists(&self, name: &str) -> bool {
        (0..self.class_count).any(|i| &self.classes[i][..self.class_lens[i]] == name.as_bytes())
    }

    pub fn create_window(
        &mut self,
        class: &str,
        title: &str,
        x: i32,
        y: i32,
        w: i32,
        h: i32,
        style: u32,
        proc_id: u32,
        parent: Hwnd,
    ) -> KernelResult<Hwnd> {
        if !self.class_exists(class) {
            return Err(NtStatus::OBJECT_NAME_NOT_FOUND);
        }
        if w <= 0
            || h <= 0
            || w > MAX_DIM
            || h > MAX_DIM
            || x.abs() > MAX_COORD
            || y.abs() > MAX_COORD
        {
            return Err(NtStatus::INVALID_PARAMETER);
        }
        if parent.is_valid() {
            let p = self.get(parent)?;
            if p.state == WindowState::Destroyed {
                return Err(NtStatus::INVALID_PARAMETER);
            }
        }
        let slot = self
            .windows
            .iter()
            .position(|w| w.is_none())
            .ok_or(NtStatus::NO_MEMORY)?;
        let hwnd = Hwnd(self.next_hwnd);
        self.next_hwnd += 4;
        let mut class_buf = [0u8; 32];
        let class_len = put_fixed(&mut class_buf, class)?;
        let mut title_buf = [0u8; 64];
        let title_len = put_fixed(&mut title_buf, title)?;
        self.windows[slot] = Some(Window {
            hwnd,
            class_name: class_buf,
            class_len,
            title: title_buf,
            title_len,
            x,
            y,
            w,
            h,
            style,
            proc_id,
            parent,
            state: WindowState::Created,
            maximized: false,
        });
        Ok(hwnd)
    }

    pub fn get(&self, hwnd: Hwnd) -> KernelResult<&Window> {
        self.windows
            .iter()
            .flatten()
            .find(|w| w.hwnd == hwnd && w.state != WindowState::Destroyed)
            .ok_or(NtStatus::INVALID_HANDLE)
    }

    pub fn get_mut(&mut self, hwnd: Hwnd) -> KernelResult<&mut Window> {
        self.windows
            .iter_mut()
            .flatten()
            .find(|w| w.hwnd == hwnd && w.state != WindowState::Destroyed)
            .ok_or(NtStatus::INVALID_HANDLE)
    }

    /// Destroy a window. Live children block destruction
    /// (deterministic teardown order, like NT's deny-while-referenced).
    pub fn destroy_window(&mut self, hwnd: Hwnd) -> KernelResult<()> {
        {
            let _ = self.get(hwnd)?;
        }
        let has_children = self
            .windows
            .iter()
            .flatten()
            .any(|w| w.parent == hwnd && w.state != WindowState::Destroyed);
        if has_children {
            return Err(NtStatus::CONFLICTING_ADDRESSES);
        }
        if self.focused == hwnd {
            self.focused = Hwnd::INVALID;
        }
        for w in self.windows.iter_mut().flatten() {
            if w.hwnd == hwnd {
                w.state = WindowState::Destroyed;
            }
        }
        Ok(())
    }

    pub fn show_window(&mut self, hwnd: Hwnd, show: bool) -> KernelResult<()> {
        let w = self.get_mut(hwnd)?;
        w.state = if show {
            WindowState::Visible
        } else {
            WindowState::Created
        };
        if show {
            self.focused = hwnd;
        } else if self.focused == hwnd {
            self.focused = Hwnd::INVALID;
        }
        Ok(())
    }

    pub fn move_window(&mut self, hwnd: Hwnd, x: i32, y: i32, w: i32, h: i32) -> KernelResult<()> {
        if w <= 0
            || h <= 0
            || w > MAX_DIM
            || h > MAX_DIM
            || x.abs() > MAX_COORD
            || y.abs() > MAX_COORD
        {
            return Err(NtStatus::INVALID_PARAMETER);
        }
        let win = self.get_mut(hwnd)?;
        win.x = x;
        win.y = y;
        win.w = w;
        win.h = h;
        Ok(())
    }

    /// Set the maximized flag. Destroyed/missing → INVALID_HANDLE
    /// (via `get_mut`).
    pub fn set_maximized(&mut self, hwnd: Hwnd, maximized: bool) -> KernelResult<()> {
        let win = self.get_mut(hwnd)?;
        win.maximized = maximized;
        Ok(())
    }

    /// Flip the maximized flag; returns the new state.
    /// Destroyed/missing → INVALID_HANDLE (via `get_mut`).
    pub fn toggle_maximized(&mut self, hwnd: Hwnd) -> KernelResult<bool> {
        let win = self.get_mut(hwnd)?;
        win.maximized = !win.maximized;
        Ok(win.maximized)
    }

    pub fn focused(&self) -> Hwnd {
        self.focused
    }

    /// Topmost visible window containing (x, y): last-created wins
    /// (creation order is our z-order in v1).
    pub fn hit_test(&self, x: i32, y: i32) -> Option<Hwnd> {
        let mut best: Option<Hwnd> = None;
        for w in self.windows.iter().flatten() {
            if w.state != WindowState::Visible {
                continue;
            }
            if x >= w.x && x < w.x + w.w && y >= w.y && y < w.y + w.h {
                best = Some(w.hwnd); // later entries overwrite = on top
            }
        }
        best
    }

    /// Move `hwnd` to the top of the z-order: its slot is rotated
    /// to the end of the occupied range of the creation-order
    /// array, preserving the relative order of every other window.
    /// `hit_test`/`composite` walk the array in order (later paint
    /// over / hit over earlier), so the raised window becomes
    /// topmost. Already-topmost is a no-op success.
    /// Destroyed/missing → INVALID_HANDLE.
    pub fn raise_to_top(&mut self, hwnd: Hwnd) -> KernelResult<()> {
        // Validates existence and non-destroyed state.
        let _ = self.get(hwnd)?;
        let idx = self
            .windows
            .iter()
            .position(|w| matches!(w, Some(win) if win.hwnd == hwnd))
            .ok_or(NtStatus::INVALID_HANDLE)?;
        let last = self
            .windows
            .iter()
            .rposition(|w| w.is_some())
            .ok_or(NtStatus::INVALID_HANDLE)?;
        if idx < last {
            self.windows[idx..=last].rotate_left(1);
        }
        Ok(())
    }

    /// Fill `out` with live (non-destroyed) window handles in
    /// back-to-front z-order; returns the count written.
    pub fn z_order(&self, out: &mut [Hwnd]) -> usize {
        let mut n = 0usize;
        for w in self.windows.iter().flatten() {
            if w.state != WindowState::Destroyed && n < out.len() {
                out[n] = w.hwnd;
                n += 1;
            }
        }
        n
    }

    pub fn window_count(&self) -> usize {
        self.windows
            .iter()
            .flatten()
            .filter(|w| w.state != WindowState::Destroyed)
            .count()
    }
}

/// Close-button rect for `win` (rightmost of the three title-bar
/// buttons; geometry shared with `fb::draw_window_frame_clipped`):
/// x = win.x + win.w - 4 - 16, y = win.y + 3, 16x12.
pub fn close_button_rect(win: &Window) -> crate::gdi::ClipRect {
    crate::gdi::ClipRect {
        x: win.x + win.w - crate::fb::TITLE_BUTTON_EDGE - crate::fb::TITLE_BUTTON_W,
        y: win.y + crate::fb::TITLE_BUTTON_Y,
        w: crate::fb::TITLE_BUTTON_W,
        h: crate::fb::TITLE_BUTTON_H,
    }
}

/// Maximize-button rect for `win` (middle button: one button + gap
/// left of close).
pub fn maximize_button_rect(win: &Window) -> crate::gdi::ClipRect {
    let c = close_button_rect(win);
    crate::gdi::ClipRect {
        x: c.x - crate::fb::TITLE_BUTTON_GAP - crate::fb::TITLE_BUTTON_W,
        y: c.y,
        w: c.w,
        h: c.h,
    }
}

/// Minimize-button rect for `win` (leftmost button: one button +
/// gap left of maximize, i.e. right-60 in the 3-button geometry).
pub fn minimize_button_rect(win: &Window) -> crate::gdi::ClipRect {
    let m = maximize_button_rect(win);
    crate::gdi::ClipRect {
        x: m.x - crate::fb::TITLE_BUTTON_GAP - crate::fb::TITLE_BUTTON_W,
        y: m.y,
        w: m.w,
        h: m.h,
    }
}

impl Default for WindowManager {
    fn default() -> Self {
        Self::new()
    }
}

/// Per-window paint colors supplied by the compositor caller
/// (focused vs unfocused chrome, per-class themes, …).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct WindowColors {
    pub border: u32,
    pub title_bar: u32,
    pub client: u32,
    pub title_fg: u32,
}

/// Composite every Visible window bottom-to-top (creation order =
/// z-order, matching `hit_test`: later windows paint over earlier
/// ones) onto `sink`. Hidden/destroyed windows are skipped;
/// degenerate or fully-clipped windows draw nothing. Returns
/// (pixels written, windows drawn with ≥1 pixel).
pub fn composite<S: crate::fb::PixelSink>(
    sink: &mut S,
    wm: &WindowManager,
    colors: &dyn Fn(&Window) -> WindowColors,
) -> (u32, u32) {
    let mut pixels = 0u32;
    let mut drawn = 0u32;
    for w in wm.windows.iter().flatten() {
        if w.state != WindowState::Visible {
            continue;
        }
        let c = colors(w);
        let frame = crate::fb::WindowFrame {
            x: w.x,
            y: w.y,
            w: w.w,
            h: w.h,
            border: c.border,
            title_bar: c.title_bar,
            client: c.client,
            title_fg: c.title_fg,
        };
        let title = core::str::from_utf8(&w.title[..w.title_len]).unwrap_or("");
        let n = crate::fb::draw_window_frame(sink, &frame, title);
        if n > 0 {
            drawn += 1;
            pixels += n;
        }
    }
    (pixels, drawn)
}

/// Damage-tracked repaint (M13.3): for each damage rect (already
/// FB-clipped by `DamageSet`), repaint every Visible window's
/// intersection in z-order. Pixels outside all damage rects are
/// never touched. Returns (pixels written, windows touched).
pub fn composite_damage<S: crate::fb::PixelSink>(
    sink: &mut S,
    wm: &WindowManager,
    colors: &dyn Fn(&Window) -> WindowColors,
    damage: &[crate::gdi::ClipRect],
) -> (u32, u32) {
    let mut pixels = 0u32;
    let mut touched = 0u32;
    for w in wm.windows.iter().flatten() {
        if w.state != WindowState::Visible {
            continue;
        }
        let c = colors(w);
        let frame = crate::fb::WindowFrame {
            x: w.x,
            y: w.y,
            w: w.w,
            h: w.h,
            border: c.border,
            title_bar: c.title_bar,
            client: c.client,
            title_fg: c.title_fg,
        };
        let title = core::str::from_utf8(&w.title[..w.title_len]).unwrap_or("");
        let mut hit = false;
        for d in damage {
            let n = crate::fb::draw_window_frame_clipped(sink, &frame, title, d);
            if n > 0 {
                hit = true;
                pixels += n;
            }
        }
        if hit {
            touched += 1;
        }
    }
    (pixels, touched)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn title_button_rects_match_frame_geometry() {
        let mut wm = WindowManager::new();
        wm.register_class("C").unwrap();
        let h = wm
            .create_window("C", "T", 48, 392, 640, 340, 0, 0, Hwnd::INVALID)
            .unwrap();
        let w = wm.get(h).unwrap();
        let close = close_button_rect(w);
        assert_eq!(
            close,
            crate::gdi::ClipRect {
                x: 48 + 640 - 4 - 44,
                y: 392 + 12,
                w: 44,
                h: 12,
            }
        );
        let max = maximize_button_rect(w);
        assert_eq!(
            max,
            crate::gdi::ClipRect {
                x: 48 + 640 - 4 - 44 - 6 - 44,
                y: 392 + 12,
                w: 44,
                h: 12,
            }
        );
        assert_eq!(max.x, close.x - 6 - 44);
        let min = minimize_button_rect(w);
        // 3-button geometry: minimize is two buttons+gaps left of
        // close (past maximize), i.e. right-148.
        assert_eq!(min.x, 48 + 640 - 148);
        assert_eq!(min.x, close.x - 6 - 44 - 6 - 44);
        assert_eq!(min.x, max.x - 6 - 44);
        assert_eq!(min.y, close.y);
        assert_eq!((min.w, min.h), (44, 12));
        // All three inside the title bar, close flush to the right edge.
        assert_eq!(close.x + close.w, 48 + 640 - 4);
        assert!(close.y + close.h <= 392 + crate::fb::WINDOW_TITLE_H);
    }

    #[test]
    fn maximized_set_toggle_and_errors() {
        let mut wm = WindowManager::new();
        wm.register_class("C").unwrap();
        let h = wm
            .create_window("C", "T", 0, 0, 100, 80, 0, 0, Hwnd::INVALID)
            .unwrap();
        assert!(!wm.get(h).unwrap().maximized); // default false
        wm.set_maximized(h, true).unwrap();
        assert!(wm.get(h).unwrap().maximized);
        wm.set_maximized(h, true).unwrap(); // idempotent
        assert!(wm.get(h).unwrap().maximized);
        assert_eq!(wm.toggle_maximized(h).unwrap(), false); // returns new state
        assert!(!wm.get(h).unwrap().maximized);
        assert_eq!(wm.toggle_maximized(h).unwrap(), true);
        assert!(wm.get(h).unwrap().maximized);
        wm.set_maximized(h, false).unwrap();
        assert!(!wm.get(h).unwrap().maximized);
        // Missing / invalid handles.
        assert_eq!(
            wm.set_maximized(Hwnd(0xDEAD), true).unwrap_err(),
            NtStatus::INVALID_HANDLE
        );
        assert_eq!(
            wm.toggle_maximized(Hwnd(0xDEAD)).unwrap_err(),
            NtStatus::INVALID_HANDLE
        );
        assert_eq!(
            wm.set_maximized(Hwnd::INVALID, true).unwrap_err(),
            NtStatus::INVALID_HANDLE
        );
        assert!(wm.toggle_maximized(Hwnd::INVALID).is_err());
        // Destroyed window.
        let d = wm
            .create_window("C", "D", 0, 0, 10, 10, 0, 0, Hwnd::INVALID)
            .unwrap();
        wm.destroy_window(d).unwrap();
        assert_eq!(
            wm.set_maximized(d, true).unwrap_err(),
            NtStatus::INVALID_HANDLE
        );
        assert_eq!(
            wm.toggle_maximized(d).unwrap_err(),
            NtStatus::INVALID_HANDLE
        );
    }

    #[test]
    fn raise_to_top_hit_test_and_composite() {
        let mut wm = WindowManager::new();
        wm.register_class("C").unwrap();
        let a = wm
            .create_window("C", "A", 4, 3, 40, 48, 0, 0, Hwnd::INVALID)
            .unwrap();
        let b = wm
            .create_window("C", "B", 20, 10, 30, 48, 0, 0, Hwnd::INVALID)
            .unwrap();
        wm.show_window(a, true).unwrap();
        wm.show_window(b, true).unwrap();
        let colors = |w: &Window| {
            let tag = w.title[0];
            WindowColors {
                border: 0xFF00_0000,
                title_bar: if tag == b'A' {
                    0xA000_0000
                } else {
                    0xB000_0000
                },
                client: if tag == b'A' {
                    0xA111_1111
                } else {
                    0xB222_2222
                },
                title_fg: 0xFFFF_FFFF,
            }
        };
        // Before raise: B (created later) is on top in hit-test + paint.
        // (30,34) is in both clients, clear of borders/pinstripes.
        assert_eq!(wm.hit_test(30, 46), Some(b));
        let mut sink = TestSink::new(64, 48);
        composite(&mut sink, &wm, &colors);
        assert_eq!(sink.pixel(30, 46), 0xB222_2222);
        // Raise A: now topmost in hit-test, and composite paints it last.
        wm.raise_to_top(a).unwrap();
        assert_eq!(wm.hit_test(30, 46), Some(a));
        let mut sink = TestSink::new(64, 48);
        let (_pixels, drawn) = composite(&mut sink, &wm, &colors);
        assert_eq!(drawn, 2);
        assert_eq!(sink.pixel(30, 46), 0xA111_1111);
        // Raising the already-topmost window is a no-op success.
        wm.raise_to_top(a).unwrap();
        assert_eq!(wm.hit_test(30, 46), Some(a));
    }

    #[test]
    fn raise_to_top_preserves_other_order() {
        let mut wm = WindowManager::new();
        wm.register_class("C").unwrap();
        let a = wm
            .create_window("C", "A", 0, 0, 100, 100, 0, 0, Hwnd::INVALID)
            .unwrap();
        let b = wm
            .create_window("C", "B", 10, 10, 100, 100, 0, 0, Hwnd::INVALID)
            .unwrap();
        let c = wm
            .create_window("C", "C", 20, 20, 100, 100, 0, 0, Hwnd::INVALID)
            .unwrap();
        for h in [a, b, c] {
            wm.show_window(h, true).unwrap();
        }
        assert_eq!(wm.hit_test(30, 30), Some(c)); // triple overlap: last wins
        wm.raise_to_top(a).unwrap();
        assert_eq!(wm.hit_test(30, 30), Some(a)); // raised window now top
                                                  // B/C relative order preserved by rotation (swap-with-last
                                                  // would put B above C here): (105,25) is in B and C, not A.
        assert_eq!(wm.hit_test(105, 25), Some(c));
    }

    #[test]
    fn raise_to_top_errors_destroyed_and_missing() {
        let mut wm = WindowManager::new();
        wm.register_class("C").unwrap();
        assert_eq!(
            wm.raise_to_top(Hwnd::INVALID).unwrap_err(),
            NtStatus::INVALID_HANDLE
        );
        assert_eq!(
            wm.raise_to_top(Hwnd(0xDEAD)).unwrap_err(),
            NtStatus::INVALID_HANDLE
        );
        let h = wm
            .create_window("C", "T", 0, 0, 10, 10, 0, 0, Hwnd::INVALID)
            .unwrap();
        wm.destroy_window(h).unwrap();
        assert_eq!(wm.raise_to_top(h).unwrap_err(), NtStatus::INVALID_HANDLE);
    }

    #[test]
    fn class_and_window_lifecycle() {
        let mut wm = WindowManager::new();
        assert!(wm
            .create_window("Nope", "t", 0, 0, 10, 10, 0, 0, Hwnd::INVALID)
            .is_err()); // unregistered class
        wm.register_class("NTOSWindow").unwrap();
        assert!(wm.register_class("NTOSWindow").is_err()); // duplicate
        assert_eq!(
            wm.create_window("NTOSWindow", "bad", 0, 0, 0, 10, 0, 0, Hwnd::INVALID)
                .unwrap_err(),
            NtStatus::INVALID_PARAMETER
        );
        let parent = wm
            .create_window("NTOSWindow", "parent", 0, 0, 200, 100, 0, 1, Hwnd::INVALID)
            .unwrap();
        let child = wm
            .create_window("NTOSWindow", "child", 10, 10, 50, 50, 0, 2, parent)
            .unwrap();
        assert!(parent.is_valid() && child.is_valid() && parent != child);
        // Parent blocked while child lives.
        assert!(wm.destroy_window(parent).is_err());
        wm.show_window(child, true).unwrap();
        assert_eq!(wm.focused(), child);
        assert_eq!(wm.hit_test(20, 20), Some(child));
        assert_eq!(wm.hit_test(5, 5), None); // parent not visible yet
        wm.show_window(parent, true).unwrap();
        assert_eq!(wm.hit_test(5, 5), Some(parent));
        assert_eq!(wm.hit_test(20, 20), Some(child)); // child on top (later)
        assert_eq!(wm.hit_test(500, 500), None);
        wm.destroy_window(child).unwrap();
        assert!(wm.get(child).is_err());
        wm.destroy_window(parent).unwrap();
        assert_eq!(wm.window_count(), 0);
        assert_eq!(wm.focused(), Hwnd::INVALID); // focus cleared on destroy parent? child held it, cleared at child destroy
    }

    #[test]
    fn move_bounds() {
        let mut wm = WindowManager::new();
        wm.register_class("C").unwrap();
        let h = wm
            .create_window("C", "t", 0, 0, 10, 10, 0, 0, Hwnd::INVALID)
            .unwrap();
        assert!(wm.move_window(h, 0, 0, -5, 10).is_err());
        assert!(wm.move_window(h, 99999, 0, 10, 10).is_err());
        wm.move_window(h, -20, 30, 100, 100).unwrap(); // partial offscreen ok
        let w = wm.get(h).unwrap();
        assert_eq!((w.x, w.y, w.w, w.h), (-20, 30, 100, 100));
        assert!(wm.get(Hwnd(0xDEAD)).is_err());
    }

    struct TestSink {
        info: crate::fb::FramebufferInfo,
        mem: std::vec::Vec<u8>,
    }
    impl TestSink {
        fn new(w: u32, h: u32) -> Self {
            let info = crate::fb::FramebufferInfo::new(0x1000, w, h, w * 4, 32, 1).unwrap();
            Self {
                info,
                mem: std::vec![0xEEu8; (w * h * 4) as usize],
            }
        }
        fn pixel(&self, x: u32, y: u32) -> u32 {
            let o = self.info.offset(x, y);
            u32::from_le_bytes(self.mem[o..o + 4].try_into().unwrap())
        }
    }
    impl crate::fb::PixelSink for TestSink {
        fn put_pixel(&mut self, x: i32, y: i32, c: u32) -> ntabi::KernelResult<()> {
            if self.info.contains(x, y) {
                let o = self.info.offset(x as u32, y as u32);
                self.mem[o..o + 4].copy_from_slice(&c.to_le_bytes());
            }
            Ok(())
        }
        fn info(&self) -> &crate::fb::FramebufferInfo {
            &self.info
        }
    }

    #[test]
    fn composite_zorder_top_wins_and_skips_hidden() {
        let mut wm = WindowManager::new();
        wm.register_class("C").unwrap();
        let a = wm
            .create_window("C", "A", 4, 3, 40, 48, 0, 0, Hwnd::INVALID)
            .unwrap();
        let b = wm
            .create_window("C", "B", 20, 10, 30, 48, 0, 0, Hwnd::INVALID)
            .unwrap();
        let hidden = wm
            .create_window("C", "H", 50, 38, 12, 8, 0, 0, Hwnd::INVALID)
            .unwrap();
        let tiny = wm
            .create_window("C", "T", 0, 40, 8, 30, 0, 0, Hwnd::INVALID)
            .unwrap();
        wm.show_window(a, true).unwrap();
        wm.show_window(b, true).unwrap();
        wm.show_window(tiny, true).unwrap();
        let _ = hidden; // never shown → must not paint
        let mut sink = TestSink::new(64, 48);
        let colors = |w: &Window| {
            let tag = w.title[0];
            WindowColors {
                border: 0xFF00_0000,
                title_bar: if tag == b'A' {
                    0xA000_0000
                } else {
                    0xB000_0000
                },
                client: if tag == b'A' {
                    0xA111_1111
                } else {
                    0xB222_2222
                },
                title_fg: 0xFFFF_FFFF,
            }
        };
        let (pixels, drawn) = composite(&mut sink, &wm, &colors);
        assert_eq!(drawn, 2); // A + B (tiny is degenerate, hidden skipped)
        assert!(pixels > 0);
        // Overlap of both clients (x 20..44, y 39..43): B (later) wins.
        assert_eq!(sink.pixel(30, 46), 0xB222_2222);
        // A-only title zone (clear of the 'A' glyph, inner pinstripe
        // at x=42, and B's frame below y=15).
        assert_eq!(sink.pixel(35, 8), 0xA000_0000);
        // Hidden window area untouched (poison).
        assert_eq!(sink.pixel(55, 42), 0xEEEE_EEEE);
        // Degenerate tiny window area untouched.
        assert_eq!(sink.pixel(2, 45), 0xEEEE_EEEE);
        // Hit-test agrees with paint order.
        assert_eq!(wm.hit_test(30, 46), Some(b));
    }

    #[test]
    fn composite_damage_paints_only_damage() {
        let mut wm = WindowManager::new();
        wm.register_class("C").unwrap();
        let a = wm
            .create_window("C", "A", 4, 3, 40, 48, 0, 0, Hwnd::INVALID)
            .unwrap();
        let b = wm
            .create_window("C", "B", 20, 10, 30, 48, 0, 0, Hwnd::INVALID)
            .unwrap();
        wm.show_window(a, true).unwrap();
        wm.show_window(b, true).unwrap();
        let mut sink = TestSink::new(64, 48);
        let colors = |_w: &Window| WindowColors {
            border: 0xFF00_0000,
            title_bar: 0x2222_2222,
            client: 0x3333_3333,
            title_fg: 0xFFFF_FFFF,
        };
        // Damage only B's client corner region (30..40, 45..48):
        // A is under it there; B (top) must win inside damage.
        let damage = [crate::gdi::ClipRect {
            x: 30,
            y: 45,
            w: 10,
            h: 3,
        }];
        let (pixels, touched) = composite_damage(&mut sink, &wm, &colors, &damage);
        assert_eq!(touched, 2); // both A and B intersect the damage
        assert!(pixels > 0 && pixels <= 2 * 10 * 5);
        assert_eq!(sink.pixel(35, 46), 0x3333_3333); // B client (top) inside damage
        assert_eq!(sink.pixel(5, 5), 0xEEEE_EEEE); // A title area outside damage untouched
        assert_eq!(sink.pixel(45, 40), 0xEEEE_EEEE); // outside damage untouched
    }
}
