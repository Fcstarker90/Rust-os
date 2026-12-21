//! `ntui` — Win11-fluent-lite widget library over `ntgfx` + `ntfont`.
//!
//! Pure, allocation-free widgets (no `alloc`, `#![no_std]`): [`Button`],
//! [`Toggle`], [`ProgressBar`], [`Tabs`], [`ScrollBar`], [`TextInput`].
//! Every `draw` is generic over `S: ntgfx::PixelSink`, so the same widget
//! paints to the GOP framebuffer (kernel) or a test sink (host tests).
//!
//! ## Exterior crate surface
//!
//! Built against the landed `ntgfx`/`ntfont` APIs, isolated in the
//! `px_fill` / `px_fill_rounded` / `draw_bytes` helpers:
//!
//! - `ntgfx::PixelSink`: `put_pixel(x, y, color) -> bool`,
//!   `bounds() -> (i32, i32)`
//! - `ntgfx::fill_rounded_rect(sink, x, y, w, h, radius, color)`
//!   (radius 0 = plain square fill; there is no plain `fill_rect`)
//! - `ntgfx::blend_over(dst, src, alpha)` for derived theme colors
//! - `ntfont::draw_text(sink, x, y, text: &str, fg, scale, bold)` at
//!   scale 1, plus `CHAR_ADVANCE`/`GLYPH_HEIGHT` metrics
//!
//! `ntfont` renders into its own `GlyphSink` trait, which is distinct
//! from `ntgfx::PixelSink`; [`PixelFontSink`] bridges the two so widgets
//! stay generic over `ntgfx::PixelSink` only.
//!
//! Colors are local fluent-lite theme consts (`0x00RRGGBB`), not a
//! dependency on any win32k theme crate.

#![no_std]

// ---------------------------------------------------------------------------
// Theme (local, fluent-lite)
// ---------------------------------------------------------------------------

/// Panel fill 0x202E3D.
pub const COLOR_PANEL: u32 = 0x20_2E3D;
/// Accent blue 0x2F6FDE.
pub const COLOR_ACCENT: u32 = 0x2F_6FDE;
/// Primary text 0xE6EDF3.
pub const COLOR_TEXT: u32 = 0xE6_EDF3;
/// Secondary/dim text.
pub const COLOR_TEXT_DIM: u32 = 0x9F_B0C3;
/// Track fill (progress/scrollbar/toggle-off).
pub const COLOR_TRACK: u32 = 0x14_1E29;
/// Scrollbar thumb.
pub const COLOR_THUMB: u32 = 0x5C_7896;
/// Toggle track when off.
pub const COLOR_TOGGLE_OFF: u32 = 0x3D_5069;
/// Toggle knob.
pub const COLOR_KNOB: u32 = 0xE6_EDF3;
/// Disabled control fill.
pub const COLOR_DISABLED_BG: u32 = 0x1A_2430;
/// Disabled control text.
pub const COLOR_DISABLED_TEXT: u32 = 0x5F_7085;
/// Text-input background (inset panel).
pub const COLOR_INPUT_BG: u32 = 0x14_1F2A;
/// Text caret block.
pub const COLOR_CARET: u32 = COLOR_ACCENT;

/// Panel hover: panel blended 28/255 toward white (`ntgfx::blend_over`).
pub const COLOR_PANEL_HOVER: u32 = ntgfx::blend_over(COLOR_PANEL, 0xFF_FFFF, 28);
/// Panel pressed: panel blended 40/255 toward black.
pub const COLOR_PANEL_PRESSED: u32 = ntgfx::blend_over(COLOR_PANEL, 0x00_0000, 40);

/// Corner radius for buttons / inputs.
pub const CORNER_RADIUS: i32 = 6;
/// Underline thickness for the selected tab.
pub const TAB_UNDERLINE_H: i32 = 3;

/// Glyph advance in pixels at scale 1 (`ntfont::CHAR_ADVANCE`).
pub const TEXT_ADVANCE: i32 = ntfont::CHAR_ADVANCE;
/// Glyph height in pixels at scale 1 (`ntfont::GLYPH_HEIGHT`).
pub const TEXT_HEIGHT: i32 = ntfont::GLYPH_HEIGHT;

/// Clamp `want` to `[0, min(w, h) / 2]` for a rect (0 for empty rects).
const fn radius_for(r: Rect, want: i32) -> i32 {
    let m = if r.w < r.h { r.w } else { r.h };
    if m <= 0 || want <= 0 {
        0
    } else if want < m / 2 {
        want
    } else {
        m / 2
    }
}

// ---------------------------------------------------------------------------
// Geometry
// ---------------------------------------------------------------------------

/// Axis-aligned rectangle (ntui-local; intentionally win32k-independent).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Rect {
    pub x: i32,
    pub y: i32,
    pub w: i32,
    pub h: i32,
}

impl Rect {
    pub const fn new(x: i32, y: i32, w: i32, h: i32) -> Self {
        Self { x, y, w, h }
    }

    /// Exclusive right edge (`x + w`, computed in i64 so it can't wrap).
    pub const fn right(&self) -> i64 {
        self.x as i64 + self.w as i64
    }

    /// Exclusive bottom edge (`y + h`, computed in i64 so it can't wrap).
    pub const fn bottom(&self) -> i64 {
        self.y as i64 + self.h as i64
    }

    /// True when the rect has no interior pixels.
    pub const fn is_empty(&self) -> bool {
        self.w <= 0 || self.h <= 0
    }

    /// Half-open containment: left/top inclusive, right/bottom exclusive.
    /// Empty rects contain nothing.
    pub const fn contains(&self, x: i32, y: i32) -> bool {
        let (x, y) = (x as i64, y as i64);
        x >= self.x as i64 && x < self.right() && y >= self.y as i64 && y < self.bottom()
    }

    /// Center x (`x + w / 2`).
    pub const fn center_x(&self) -> i32 {
        self.x + self.w / 2
    }

    /// Center y (`y + h / 2`).
    pub const fn center_y(&self) -> i32 {
        self.y + self.h / 2
    }
}

// ---------------------------------------------------------------------------
// Drawing helpers — the ONLY ntgfx/ntfont call sites (adapt points)
// ---------------------------------------------------------------------------

/// Bridge from `ntgfx::PixelSink` to `ntfont::GlyphSink`: wraps a pixel
/// sink so `ntfont::draw_text` can render into it. `in_bounds` is derived
/// from the sink's `bounds()`; `pixel` forwards and drops the bool.
pub struct PixelFontSink<'a, S: ntgfx::PixelSink> {
    pub sink: &'a mut S,
}

impl<'a, S: ntgfx::PixelSink> PixelFontSink<'a, S> {
    pub const fn new(sink: &'a mut S) -> Self {
        Self { sink }
    }
}

impl<S: ntgfx::PixelSink> ntfont::GlyphSink for PixelFontSink<'_, S> {
    fn pixel(&mut self, x: i32, y: i32, color: u32) {
        let _ = self.sink.put_pixel(x, y, color);
    }

    fn in_bounds(&self, x: i32, y: i32) -> bool {
        let (w, h) = self.sink.bounds();
        x >= 0 && x < w && y >= 0 && y < h
    }
}

fn px_fill<S: ntgfx::PixelSink>(sink: &mut S, r: Rect, color: u32) {
    // ntgfx has no plain fill_rect; radius 0 is a square fill.
    ntgfx::fill_rounded_rect(sink, r.x, r.y, r.w, r.h, 0, color);
}

fn px_fill_rounded<S: ntgfx::PixelSink>(sink: &mut S, r: Rect, radius: i32, color: u32) {
    ntgfx::fill_rounded_rect(sink, r.x, r.y, r.w, r.h, radius_for(r, radius), color);
}

/// Sanitized `&str` view of `bytes` in a stack buffer: printable ASCII is
/// kept, anything else becomes `?` (matching the font's fallback glyph).
fn sanitized(bytes: &[u8]) -> ([u8; 64], usize) {
    let mut buf = [0u8; 64];
    let n = bytes.len().min(64);
    for (i, &b) in bytes[..n].iter().enumerate() {
        buf[i] = if (0x20..=0x7E).contains(&b) { b } else { b'?' };
    }
    (buf, n)
}

fn draw_bytes<S: ntgfx::PixelSink>(sink: &mut S, x: i32, y: i32, bytes: &[u8], fg: u32) {
    let (buf, n) = sanitized(bytes);
    if n == 0 {
        return;
    }
    let s = match core::str::from_utf8(&buf[..n]) {
        Ok(s) => s,
        Err(_) => return, // unreachable: sanitized() emits ASCII only
    };
    // ntfont at scale 1, not bold.
    ntfont::draw_text(&mut PixelFontSink::new(sink), x, y, s, fg, 1, false);
}

/// Pixel width of `bytes` at ntfont scale 1: `n*CHAR_ADVANCE - 1`
/// (matches `ntfont::text_width(.., 1)`: trailing tracking unit trimmed;
/// 0 for empty input).
const fn text_pixel_width(bytes: &[u8]) -> i32 {
    if bytes.is_empty() {
        0
    } else {
        bytes.len() as i32 * TEXT_ADVANCE - 1
    }
}

/// Top-left corner for text horizontally centered in `r` (clamped so the
/// text never starts left of `r`; the sink clips any right overflow).
fn centered_text_x(r: Rect, bytes: &[u8]) -> i32 {
    let cx = r.x + (r.w - text_pixel_width(bytes)) / 2;
    if cx < r.x {
        r.x
    } else {
        cx
    }
}

/// Top y for text vertically centered in `r` (clamped to `r.y`).
fn centered_text_y(r: Rect) -> i32 {
    let cy = r.y + (r.h - TEXT_HEIGHT) / 2;
    if cy < r.y {
        r.y
    } else {
        cy
    }
}

// ---------------------------------------------------------------------------
// Button
// ---------------------------------------------------------------------------

/// Pointer is outside the button (or the button is empty).
pub const BTN_OUTSIDE: u8 = 0;
/// Resting state (inside, pointer not over it / plain `draw`).
pub const BTN_NORMAL: u8 = 1;
/// Pointer is over the button, not pressed.
pub const BTN_HOVER: u8 = 2;
/// Pointer is over the button and pressed.
pub const BTN_PRESSED: u8 = 3;
/// Button is disabled (reported regardless of pointer position).
pub const BTN_DISABLED: u8 = 4;

/// Maximum label bytes kept by [`Button`].
pub const BUTTON_LABEL_MAX: usize = 24;

/// Fluent-lite button: rounded panel + centered label, with
/// normal/hover/pressed/disabled visuals driven by [`Button::state_at`].
pub struct Button {
    pub rect: Rect,
    pub label: [u8; BUTTON_LABEL_MAX],
    pub label_len: usize,
    pub enabled: bool,
}

impl Button {
    /// New enabled button; `label` is truncated to 24 bytes.
    pub fn new(rect: Rect, label: &[u8]) -> Self {
        let mut b = Self {
            rect,
            label: [0; BUTTON_LABEL_MAX],
            label_len: 0,
            enabled: true,
        };
        b.set_label(label);
        b
    }

    /// Replace the label (truncated to 24 bytes).
    pub fn set_label(&mut self, label: &[u8]) {
        let n = label.len().min(BUTTON_LABEL_MAX);
        self.label[..n].copy_from_slice(&label[..n]);
        self.label_len = n;
    }

    /// The label bytes (`label[..label_len]`, defensively capped).
    pub fn label(&self) -> &[u8] {
        &self.label[..self.label_len.min(BUTTON_LABEL_MAX)]
    }

    /// Geometric hit test (ignores `enabled`; see [`Button::state_at`]).
    pub fn contains(&self, x: i32, y: i32) -> bool {
        self.rect.contains(x, y)
    }

    /// Visual state for a pointer at (`x`, `y`): [`BTN_DISABLED`] if
    /// disabled, else [`BTN_OUTSIDE`] / [`BTN_PRESSED`] / [`BTN_HOVER`].
    /// ([`BTN_NORMAL`] is the resting look used by plain `draw`.)
    pub fn state_at(&self, x: i32, y: i32, pressed: bool) -> u8 {
        if !self.enabled {
            return BTN_DISABLED;
        }
        if !self.rect.contains(x, y) {
            return BTN_OUTSIDE;
        }
        if pressed {
            BTN_PRESSED
        } else {
            BTN_HOVER
        }
    }

    fn colors_for(state: u8) -> (u32, u32) {
        match state {
            BTN_HOVER => (COLOR_PANEL_HOVER, COLOR_TEXT),
            BTN_PRESSED => (COLOR_PANEL_PRESSED, COLOR_TEXT),
            BTN_DISABLED => (COLOR_DISABLED_BG, COLOR_DISABLED_TEXT),
            _ => (COLOR_PANEL, COLOR_TEXT),
        }
    }

    /// Paint in an explicit visual state.
    pub fn draw_state<S: ntgfx::PixelSink>(&self, sink: &mut S, state: u8) {
        let (bg, fg) = Self::colors_for(state);
        px_fill_rounded(sink, self.rect, CORNER_RADIUS, bg);
        draw_bytes(
            sink,
            centered_text_x(self.rect, self.label()),
            centered_text_y(self.rect),
            self.label(),
            fg,
        );
    }

    /// Paint in the resting state ([`BTN_NORMAL`], or [`BTN_DISABLED`]
    /// when the button is disabled).
    pub fn draw<S: ntgfx::PixelSink>(&self, sink: &mut S) {
        self.draw_state(
            sink,
            if self.enabled {
                BTN_NORMAL
            } else {
                BTN_DISABLED
            },
        );
    }

    /// Paint for a pointer at (`x`, `y`) with the given press state.
    pub fn draw_at<S: ntgfx::PixelSink>(&self, sink: &mut S, x: i32, y: i32, pressed: bool) {
        let st = self.state_at(x, y, pressed);
        // OUTSIDE renders as the resting NORMAL look.
        self.draw_state(sink, if st == BTN_OUTSIDE { BTN_NORMAL } else { st });
    }
}

// ---------------------------------------------------------------------------
// Toggle
// ---------------------------------------------------------------------------

/// Pill toggle switch: track + sliding knob.
pub struct Toggle {
    pub rect: Rect,
    pub on: bool,
}

impl Toggle {
    pub const fn new(rect: Rect, on: bool) -> Self {
        Self { rect, on }
    }

    /// Flip the switch; returns the new state.
    pub fn toggle(&mut self) -> bool {
        self.on = !self.on;
        self.on
    }

    /// A click at (`x`, `y`): flips and returns true iff inside the track.
    pub fn click_at(&mut self, x: i32, y: i32) -> bool {
        if self.rect.contains(x, y) {
            self.toggle();
            true
        } else {
            false
        }
    }

    /// Knob rect (pure): diameter `h - 4` (also capped by width), inset
    /// 2 px; hugs the left edge when off, the right edge when on.
    pub fn knob_rect(&self) -> Rect {
        let d = (self.rect.h - 4).max(0).min(self.rect.w.max(0));
        let kx = if self.on {
            self.rect.x + self.rect.w - d - 2
        } else {
            self.rect.x + 2
        };
        Rect::new(kx, self.rect.y + 2, d, d)
    }

    pub fn draw<S: ntgfx::PixelSink>(&self, sink: &mut S) {
        let track = if self.on {
            COLOR_ACCENT
        } else {
            COLOR_TOGGLE_OFF
        };
        px_fill_rounded(sink, self.rect, self.rect.h / 2, track);
        let knob = self.knob_rect();
        px_fill_rounded(sink, knob, knob.h / 2, COLOR_KNOB);
    }
}

// ---------------------------------------------------------------------------
// Progress bar
// ---------------------------------------------------------------------------

/// Horizontal progress bar: rounded track + accent fill, `pct` in 0..=100.
pub struct ProgressBar {
    pub rect: Rect,
    /// Kept clamped to 0..=100 by the constructors/setter; `draw`
    /// re-clamps defensively so direct field writes can't break painting.
    pub pct: u32,
}

impl ProgressBar {
    pub fn new(rect: Rect, pct: u32) -> Self {
        Self {
            rect,
            pct: pct.min(100),
        }
    }

    /// Set the percentage, clamped to 0..=100.
    pub fn set_pct(&mut self, pct: u32) {
        self.pct = pct.min(100);
    }

    /// Fill width in pixels for the (clamped) percentage — pure.
    pub fn fill_width(&self) -> i32 {
        let p = self.pct.min(100) as i64;
        ((self.rect.w.max(0) as i64 * p) / 100) as i32
    }

    pub fn draw<S: ntgfx::PixelSink>(&self, sink: &mut S) {
        px_fill_rounded(sink, self.rect, self.rect.h / 2, COLOR_TRACK);
        let fw = self.fill_width();
        if fw > 0 {
            let fill = Rect::new(self.rect.x, self.rect.y, fw, self.rect.h);
            px_fill_rounded(sink, fill, self.rect.h / 2, COLOR_ACCENT);
        }
    }
}

// ---------------------------------------------------------------------------
// Tabs
// ---------------------------------------------------------------------------

/// Maximum number of tabs.
pub const TABS_MAX: usize = 4;
/// Maximum label bytes kept per tab.
pub const TAB_LABEL_MAX: usize = 16;

/// Tab strip: up to 4 tabs, selected tab shown with an accent underline.
pub struct Tabs {
    pub rects: [Rect; TABS_MAX],
    pub labels: [[u8; TAB_LABEL_MAX]; TABS_MAX],
    pub label_lens: [usize; TABS_MAX],
    /// Index of the selected tab (always `< count` unless count is 0).
    pub selected: usize,
    count: usize,
}

impl Tabs {
    /// Empty tab strip (`count == 0`, `selected == 0`).
    pub const fn new() -> Self {
        Self {
            rects: [Rect::new(0, 0, 0, 0); TABS_MAX],
            labels: [[0; TAB_LABEL_MAX]; TABS_MAX],
            label_lens: [0; TABS_MAX],
            selected: 0,
            count: 0,
        }
    }

    /// Build from raw arrays, clamping `count` to 4, label lengths to 16,
    /// and `selected` into range (0 when empty/out of range).
    pub fn with_tabs(
        rects: [Rect; TABS_MAX],
        labels: [[u8; TAB_LABEL_MAX]; TABS_MAX],
        label_lens: [usize; TABS_MAX],
        count: usize,
        selected: usize,
    ) -> Self {
        let count = count.min(TABS_MAX);
        let mut label_lens = label_lens;
        for l in label_lens.iter_mut() {
            *l = (*l).min(TAB_LABEL_MAX);
        }
        Self {
            rects,
            labels,
            label_lens,
            selected: if selected < count { selected } else { 0 },
            count,
        }
    }

    /// Set tab `i` (rect + label truncated to 16 bytes) and grow `count`
    /// past it. Intended to be called in order `0, 1, 2, …`. Returns
    /// false (no change) when `i >= 4`.
    pub fn set_tab(&mut self, i: usize, rect: Rect, label: &[u8]) -> bool {
        if i >= TABS_MAX {
            return false;
        }
        self.rects[i] = rect;
        let n = label.len().min(TAB_LABEL_MAX);
        self.labels[i][..n].copy_from_slice(&label[..n]);
        self.label_lens[i] = n;
        if i >= self.count {
            self.count = i + 1;
        }
        if self.selected >= self.count {
            self.selected = 0;
        }
        true
    }

    /// Number of live tabs (≤ 4).
    pub const fn count(&self) -> usize {
        self.count
    }

    /// Label bytes of tab `i` (empty when out of range).
    pub fn label(&self, i: usize) -> &[u8] {
        if i >= TABS_MAX {
            return &[];
        }
        &self.labels[i][..self.label_lens[i].min(TAB_LABEL_MAX)]
    }

    /// Select tab `i`. Returns false (selection unchanged) when
    /// `i >= count` — including the empty strip.
    pub fn select(&mut self, i: usize) -> bool {
        if i < self.count {
            self.selected = i;
            true
        } else {
            false
        }
    }

    /// Tab index containing (`x`, `y`), or `None`.
    pub fn tab_at(&self, x: i32, y: i32) -> Option<usize> {
        (0..self.count).find(|&i| self.rects[i].contains(x, y))
    }

    pub fn draw<S: ntgfx::PixelSink>(&self, sink: &mut S) {
        for i in 0..self.count {
            let r = self.rects[i];
            let fg = if i == self.selected {
                COLOR_TEXT
            } else {
                COLOR_TEXT_DIM
            };
            draw_bytes(
                sink,
                centered_text_x(r, self.label(i)),
                centered_text_y(r),
                self.label(i),
                fg,
            );
            if i == self.selected && !r.is_empty() {
                let uw = (r.w - 12).max(0);
                let underline = Rect::new(
                    r.x + (r.w - uw) / 2,
                    r.y + r.h - TAB_UNDERLINE_H,
                    uw,
                    TAB_UNDERLINE_H,
                );
                px_fill(sink, underline, COLOR_ACCENT);
            }
        }
    }
}

impl Default for Tabs {
    fn default() -> Self {
        Self::new()
    }
}

// ---------------------------------------------------------------------------
// Scroll bar
// ---------------------------------------------------------------------------

/// Vertical scroll bar (track down the side of a list). `content` is the
/// total number of units (rows), `visible` how many fit on screen, and
/// `offset` the scroll position. All offset math clamps into
/// `0..=content - visible` (0 when everything fits).
pub struct ScrollBar {
    pub track: Rect,
    pub content: usize,
    pub visible: usize,
    pub offset: usize,
}

impl ScrollBar {
    /// New bar; `offset` is clamped into the legal range.
    pub fn new(track: Rect, content: usize, visible: usize, offset: usize) -> Self {
        let mut sb = Self {
            track,
            content,
            visible,
            offset: 0,
        };
        sb.offset = sb.clamped_offset(offset);
        sb
    }

    /// Largest legal offset (0 when `content <= visible`).
    pub fn max_offset(&self) -> usize {
        self.content.saturating_sub(self.visible)
    }

    /// `offset` clamped into `0..=max_offset`.
    pub fn clamped_offset(&self, offset: usize) -> usize {
        offset.min(self.max_offset())
    }

    /// Set the scroll offset, clamped. Returns the stored offset.
    pub fn set_offset(&mut self, offset: usize) -> usize {
        self.offset = self.clamped_offset(offset);
        self.offset
    }

    /// Scroll by `delta` units (negative = up), clamped. Returns true
    /// if the offset changed.
    pub fn scroll_by(&mut self, delta: i32) -> bool {
        let old = self.offset;
        let next = (old as i64 + delta as i64).clamp(0, self.max_offset() as i64);
        self.offset = next as usize;
        self.offset != old
    }

    /// Thumb rect within the track — pure proportional math:
    ///
    /// - `content <= visible` (including empty content) → thumb fills
    ///   the whole track (nothing to scroll).
    /// - otherwise thumb length is `track.h * visible / content`
    ///   (floor, at least 1 px), and its position interpolates the
    ///   clamped offset over `[0, content - visible]` across the
    ///   track's free travel, so max offset puts the thumb flush with
    ///   the bottom.
    pub fn thumb_rect(&self) -> Rect {
        let t = self.track;
        if t.h <= 0 || t.w <= 0 {
            return Rect::new(t.x, t.y, t.w.max(0), t.h.max(0));
        }
        if self.content <= self.visible {
            return t;
        }
        let track_len = t.h as i64;
        let mut thumb_len = track_len * self.visible as i64 / self.content as i64;
        if thumb_len < 1 {
            thumb_len = 1;
        }
        if thumb_len > track_len {
            thumb_len = track_len;
        }
        let max_off = (self.content - self.visible) as i64; // > 0 here
        let off = self.clamped_offset(self.offset) as i64;
        let travel = track_len - thumb_len;
        let y_off = if max_off > 0 {
            travel * off / max_off
        } else {
            0
        };
        Rect::new(t.x, t.y + y_off as i32, t.w, thumb_len as i32)
    }

    pub fn draw<S: ntgfx::PixelSink>(&self, sink: &mut S) {
        px_fill_rounded(sink, self.track, self.track.w / 2, COLOR_TRACK);
        let thumb = self.thumb_rect();
        if !thumb.is_empty() {
            px_fill_rounded(sink, thumb, thumb.w / 2, COLOR_THUMB);
        }
    }
}

// ---------------------------------------------------------------------------
// Text input
// ---------------------------------------------------------------------------

/// Key-ring code: Left arrow (same encoding as `win32k::explorer`).
pub const KEY_LEFT: u8 = 0x82;
/// Key-ring code: Right arrow.
pub const KEY_RIGHT: u8 = 0x83;
/// Key-ring code: Home (move caret to start).
pub const KEY_HOME: u8 = 0x84;
/// Key-ring code: End (move caret to end).
pub const KEY_END: u8 = 0x85;
/// Backspace byte (`0x7F` DEL is accepted identically).
pub const KEY_BACKSPACE: u8 = 0x08;

/// Maximum characters held by [`TextInput`].
pub const TEXT_INPUT_CAP: usize = 64;

/// Single-line text input with a block caret.
///
/// `feed_byte` consumes the kernel key-ring encoding: printable ASCII
/// (`0x20..=0x7E`) inserts at the caret, `0x08`/`0x7F` deletes left of
/// the caret, [`KEY_LEFT`]/[`KEY_RIGHT`] move the caret, and
/// [`KEY_HOME`]/[`KEY_END`] jump to the ends. CR/LF and all other bytes
/// are ignored (single-line field).
pub struct TextInput {
    pub rect: Rect,
    pub buf: [u8; TEXT_INPUT_CAP],
    pub len: usize,
    pub cursor: usize,
}

impl TextInput {
    pub const fn new(rect: Rect) -> Self {
        Self {
            rect,
            buf: [0; TEXT_INPUT_CAP],
            len: 0,
            cursor: 0,
        }
    }

    /// The text bytes (`buf[..len]`, defensively capped).
    pub fn text(&self) -> &[u8] {
        &self.buf[..self.len.min(TEXT_INPUT_CAP)]
    }

    /// Clear the text and home the caret.
    pub fn clear(&mut self) {
        self.len = 0;
        self.cursor = 0;
        self.buf = [0; TEXT_INPUT_CAP];
    }

    /// Replace the contents with the printable-ASCII bytes of `s`
    /// (truncated at the 64-byte cap); caret ends after the text.
    pub fn set_text(&mut self, s: &[u8]) {
        self.clear();
        for &b in s {
            if (0x20..=0x7E).contains(&b) {
                self.feed_byte(b);
            }
        }
    }

    /// Feed one key-ring byte. Returns true when state changed.
    pub fn feed_byte(&mut self, b: u8) -> bool {
        // Invariant repair (fields are pub): never trust len/cursor.
        if self.len > TEXT_INPUT_CAP {
            self.len = TEXT_INPUT_CAP;
        }
        if self.cursor > self.len {
            self.cursor = self.len;
        }
        match b {
            KEY_LEFT => {
                if self.cursor == 0 {
                    false
                } else {
                    self.cursor -= 1;
                    true
                }
            }
            KEY_RIGHT => {
                if self.cursor >= self.len {
                    false
                } else {
                    self.cursor += 1;
                    true
                }
            }
            KEY_HOME => {
                let changed = self.cursor != 0;
                self.cursor = 0;
                changed
            }
            KEY_END => {
                let changed = self.cursor != self.len;
                self.cursor = self.len;
                changed
            }
            KEY_BACKSPACE | 0x7F => {
                if self.cursor == 0 {
                    false
                } else {
                    self.buf.copy_within(self.cursor..self.len, self.cursor - 1);
                    self.len -= 1;
                    self.buf[self.len] = 0;
                    self.cursor -= 1;
                    true
                }
            }
            0x20..=0x7E => {
                if self.len >= TEXT_INPUT_CAP {
                    false
                } else {
                    self.buf.copy_within(self.cursor..self.len, self.cursor + 1);
                    self.buf[self.cursor] = b;
                    self.len += 1;
                    self.cursor += 1;
                    true
                }
            }
            _ => false,
        }
    }

    /// Pixel x of the caret block (pure): 6 px text inset + advance per
    /// char before the caret.
    pub fn caret_x(&self) -> i32 {
        let cur = self.cursor.min(self.len.min(TEXT_INPUT_CAP));
        self.rect.x + 6 + cur as i32 * TEXT_ADVANCE
    }

    pub fn draw<S: ntgfx::PixelSink>(&self, sink: &mut S) {
        px_fill_rounded(sink, self.rect, CORNER_RADIUS, COLOR_INPUT_BG);
        let tx = self.rect.x + 6;
        let ty = centered_text_y(self.rect);
        draw_bytes(sink, tx, ty, self.text(), COLOR_TEXT);
        // Block caret, 2 px wide, over the glyph cell at the cursor.
        let caret = Rect::new(self.caret_x(), ty, 2, TEXT_HEIGHT);
        if !self.rect.is_empty() {
            px_fill(sink, caret, COLOR_CARET);
        }
    }
}

// ---------------------------------------------------------------------------
// Tests
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;

    // TestSink over the real ntgfx::PixelSink (put_pixel -> bool, bounds()).
    struct TestSink {
        w: i32,
        h: i32,
        px: [u32; 128 * 64],
    }

    impl TestSink {
        fn new() -> Self {
            Self {
                w: 128,
                h: 64,
                px: [0xEEEE_EEEE; 128 * 64],
            }
        }
        fn pixel(&self, x: i32, y: i32) -> u32 {
            assert!(x >= 0 && x < self.w && y >= 0 && y < self.h, "pixel oob");
            self.px[y as usize * 128 + x as usize]
        }
        fn count_color(&self, color: u32) -> usize {
            self.px.iter().filter(|&&p| p == color).count()
        }
    }

    impl ntgfx::PixelSink for TestSink {
        fn put_pixel(&mut self, x: i32, y: i32, color: u32) -> bool {
            if x >= 0 && x < self.w && y >= 0 && y < self.h {
                self.px[y as usize * 128 + x as usize] = color;
                true
            } else {
                false
            }
        }
        fn bounds(&self) -> (i32, i32) {
            (self.w, self.h)
        }
    }

    // -- Rect -------------------------------------------------------------

    #[test]
    fn rect_contains_half_open_edges() {
        let r = Rect::new(10, 20, 30, 40);
        assert!(r.contains(10, 20)); // top-left inclusive
        assert!(r.contains(39, 59)); // last interior pixel
        assert!(!r.contains(40, 30)); // right exclusive
        assert!(!r.contains(20, 60)); // bottom exclusive
        assert!(!r.contains(9, 30));
        assert!(!r.contains(20, 19));
        assert!(!Rect::new(0, 0, 0, 10).contains(0, 5)); // empty
        assert!(Rect::new(-5, -5, 10, 10).contains(-1, -1)); // negative origin
        assert_eq!(r.right(), 40);
        assert_eq!(r.bottom(), 60);
        assert_eq!(r.center_x(), 25);
        assert_eq!(r.center_y(), 40);
    }

    // -- Button -----------------------------------------------------------

    #[test]
    fn button_state_at_hover_pressed_outside_disabled() {
        let mut b = Button::new(Rect::new(10, 10, 80, 24), b"OK");
        assert_eq!(b.state_at(10, 10, false), BTN_HOVER);
        assert_eq!(b.state_at(50, 20, false), BTN_HOVER);
        assert_eq!(b.state_at(50, 20, true), BTN_PRESSED);
        assert_eq!(b.state_at(9, 20, true), BTN_OUTSIDE);
        assert_eq!(b.state_at(90, 20, false), BTN_OUTSIDE); // right edge excl.
        assert_eq!(b.state_at(200, 200, true), BTN_OUTSIDE);
        b.enabled = false;
        assert_eq!(b.state_at(50, 20, false), BTN_DISABLED);
        assert_eq!(b.state_at(50, 20, true), BTN_DISABLED);
        assert_eq!(b.state_at(0, 0, false), BTN_DISABLED);
        assert!(b.contains(50, 20)); // geometry unaffected by enabled
    }

    #[test]
    fn button_label_truncates_to_24() {
        let b = Button::new(Rect::new(0, 0, 10, 10), &[b'A'; 30]);
        assert_eq!(b.label_len, 24);
        assert_eq!(b.label().len(), 24);
        let mut b = Button::new(Rect::new(0, 0, 10, 10), b"Hi");
        assert_eq!(b.label(), b"Hi");
        b.set_label(b"Hello, World! This is long");
        assert_eq!(b.label_len, 24);
        assert_eq!(b.label(), b"Hello, World! This is lo");
    }

    #[test]
    fn button_draw_states_change_fill_and_text_appears() {
        let b = Button::new(Rect::new(4, 4, 80, 24), b"OK");
        let (mut s_norm, mut s_hover, mut s_press) =
            (TestSink::new(), TestSink::new(), TestSink::new());
        b.draw(&mut s_norm);
        b.draw_state(&mut s_hover, BTN_HOVER);
        b.draw_at(&mut s_press, 40, 16, true);
        // (44, 6): top-middle interior, clear of the centered glyphs.
        assert_eq!(s_norm.pixel(44, 6), COLOR_PANEL);
        assert_eq!(s_hover.pixel(44, 6), COLOR_PANEL_HOVER);
        assert_eq!(s_press.pixel(44, 6), COLOR_PANEL_PRESSED);
        assert_ne!(COLOR_PANEL, COLOR_PANEL_HOVER);
        assert_ne!(COLOR_PANEL_HOVER, COLOR_PANEL_PRESSED);
        // Glyph pixels in the text color exist in all states.
        assert!(s_norm.count_color(COLOR_TEXT) > 0);
        assert!(s_press.count_color(COLOR_TEXT) > 0);
        // Disabled draw uses dim text and the disabled fill.
        let mut bd = Button::new(Rect::new(4, 4, 80, 24), b"OK");
        bd.enabled = false;
        let mut s_dis = TestSink::new();
        bd.draw(&mut s_dis);
        assert_eq!(s_dis.pixel(44, 6), COLOR_DISABLED_BG);
        assert!(s_dis.count_color(COLOR_DISABLED_TEXT) > 0);
    }

    // -- Toggle -----------------------------------------------------------

    #[test]
    fn toggle_flip_and_knob_math() {
        let mut t = Toggle::new(Rect::new(10, 10, 48, 24), false);
        let off_knob = t.knob_rect();
        assert_eq!(off_knob, Rect::new(12, 12, 20, 20));
        assert!(t.toggle()); // returns new state
        assert!(t.on);
        let on_knob = t.knob_rect();
        assert_eq!(on_knob, Rect::new(36, 12, 20, 20));
        assert_eq!(on_knob.x + on_knob.w, 10 + 48 - 2); // flush minus inset
        assert!(!t.toggle());
        assert_eq!(t.knob_rect(), off_knob);
    }

    #[test]
    fn toggle_click_at_flips_only_inside() {
        let mut t = Toggle::new(Rect::new(10, 10, 48, 24), false);
        assert!(t.click_at(34, 22));
        assert!(t.on);
        assert!(!t.click_at(0, 0));
        assert!(t.on); // unchanged
        assert!(!t.click_at(58, 22)); // right edge exclusive
        assert!(t.on);
    }

    #[test]
    fn toggle_draw_track_and_knob_colors() {
        let on = Toggle::new(Rect::new(10, 10, 48, 24), true);
        let mut s = TestSink::new();
        on.draw(&mut s);
        assert_eq!(s.pixel(14, 22), COLOR_ACCENT); // track, left of knob
        assert_eq!(s.pixel(46, 22), COLOR_KNOB); // knob center
        let off = Toggle::new(Rect::new(10, 10, 48, 24), false);
        let mut s = TestSink::new();
        off.draw(&mut s);
        assert_eq!(s.pixel(52, 22), COLOR_TOGGLE_OFF); // track right of knob
        assert_eq!(s.pixel(22, 22), COLOR_KNOB); // knob center (left)
    }

    // -- ProgressBar ------------------------------------------------------

    #[test]
    fn progress_clamps_and_fill_width_math() {
        assert_eq!(ProgressBar::new(Rect::new(0, 0, 200, 10), 150).pct, 100);
        assert_eq!(
            ProgressBar::new(Rect::new(0, 0, 200, 10), 0).fill_width(),
            0
        );
        assert_eq!(
            ProgressBar::new(Rect::new(0, 0, 200, 10), 100).fill_width(),
            200
        );
        assert_eq!(
            ProgressBar::new(Rect::new(0, 0, 200, 10), 37).fill_width(),
            74
        );
        let mut p = ProgressBar::new(Rect::new(0, 0, 90, 10), 50);
        assert_eq!(p.fill_width(), 45);
        p.set_pct(999);
        assert_eq!(p.pct, 100);
        assert_eq!(p.fill_width(), 90);
        p.set_pct(33);
        assert_eq!(p.fill_width(), 29); // floor(90*33/100)
                                        // Degenerate rect: no panic, no fill.
        assert_eq!(ProgressBar::new(Rect::new(0, 0, 0, 10), 80).fill_width(), 0);
        assert_eq!(
            ProgressBar::new(Rect::new(0, 0, -5, 10), 80).fill_width(),
            0
        );
    }

    #[test]
    fn progress_draw_fill_vs_track() {
        let p = ProgressBar::new(Rect::new(10, 10, 100, 12), 50);
        let mut s = TestSink::new();
        p.draw(&mut s);
        assert_eq!(s.pixel(20, 16), COLOR_ACCENT); // filled half
        assert_eq!(s.pixel(100, 16), COLOR_TRACK); // unfilled half
        let p0 = ProgressBar::new(Rect::new(10, 10, 100, 12), 0);
        let mut s = TestSink::new();
        p0.draw(&mut s);
        assert_eq!(s.count_color(COLOR_ACCENT), 0);
    }

    // -- Tabs -------------------------------------------------------------

    fn sample_tabs() -> Tabs {
        let mut t = Tabs::new();
        assert!(t.set_tab(0, Rect::new(0, 0, 60, 24), b"Home"));
        assert!(t.set_tab(1, Rect::new(60, 0, 60, 24), b"Files"));
        assert!(t.set_tab(2, Rect::new(120, 0, 60, 24), b"SettingsAreLong"));
        t
    }

    #[test]
    fn tabs_select_bounds() {
        let mut t = Tabs::new();
        assert!(!t.select(0)); // empty strip selects nothing
        t = sample_tabs();
        assert_eq!(t.count(), 3);
        assert_eq!(t.selected, 0);
        assert!(t.select(2));
        assert_eq!(t.selected, 2);
        assert!(!t.select(3)); // == count: out of range, unchanged
        assert_eq!(t.selected, 2);
        assert!(!t.select(99));
        assert_eq!(t.selected, 2);
        assert!(t.select(0));
        assert_eq!(t.selected, 0);
        // set_tab beyond the 4-tab cap is rejected.
        assert!(!t.set_tab(4, Rect::new(0, 0, 10, 10), b"X"));
        assert_eq!(t.count(), 3);
    }

    #[test]
    fn tabs_labels_truncate_and_tab_at() {
        let t = sample_tabs();
        assert_eq!(t.label(0), b"Home");
        assert_eq!(t.label(2).len(), 15); // fits under the 16-byte cap
        assert_eq!(t.label(2), b"SettingsAreLong");
        assert_eq!(t.label(3), b"");
        assert_eq!(t.label(99), b"");
        // Labels longer than the 16-byte cap truncate.
        let mut t2 = Tabs::new();
        assert!(t2.set_tab(0, Rect::new(0, 0, 60, 24), b"0123456789ABCDEFGHIJ"));
        assert_eq!(t2.label(0).len(), 16);
        assert_eq!(t2.label(0), b"0123456789ABCDEF");
        assert_eq!(t.tab_at(30, 12), Some(0));
        assert_eq!(t.tab_at(90, 12), Some(1));
        assert_eq!(t.tab_at(179, 23), Some(2));
        assert_eq!(t.tab_at(180, 12), None);
        assert_eq!(t.tab_at(30, 24), None);
        // with_tabs clamps a bogus count/selected.
        let w = Tabs::with_tabs(
            [Rect::new(0, 0, 10, 10); 4],
            [[b'A'; 16]; 4],
            [99; 4],
            99,
            99,
        );
        assert_eq!(w.count(), 4);
        assert_eq!(w.selected, 0);
        assert_eq!(w.label(0).len(), 16);
    }

    #[test]
    fn tabs_draw_underline_on_selected_only() {
        let mut t = sample_tabs();
        assert!(t.select(1));
        let mut s = TestSink::new();
        t.draw(&mut s);
        // Selected tab (1) bottom-center is accent; tab 0's is not.
        let sel_px = s.pixel(90, 22);
        let unsel_px = s.pixel(30, 22);
        assert_eq!(sel_px, COLOR_ACCENT);
        assert_ne!(unsel_px, COLOR_ACCENT);
        assert!(s.count_color(COLOR_TEXT) > 0); // selected label
        assert!(s.count_color(COLOR_TEXT_DIM) > 0); // unselected labels
    }

    // -- ScrollBar --------------------------------------------------------

    #[test]
    fn scrollbar_thumb_proportional_math() {
        // Track 100px, content 100, visible 25 -> thumb 25px.
        let sb = ScrollBar::new(Rect::new(5, 5, 10, 100), 100, 25, 0);
        assert_eq!(sb.thumb_rect(), Rect::new(5, 5, 10, 25));
        let sb = ScrollBar::new(Rect::new(5, 5, 10, 100), 100, 25, 37);
        // travel = 100-25 = 75, offset range 75 -> y = 5 + 37.
        assert_eq!(sb.thumb_rect(), Rect::new(5, 42, 10, 25));
        let sb = ScrollBar::new(Rect::new(5, 5, 10, 100), 100, 25, 75);
        // Max offset: thumb flush with the track bottom.
        assert_eq!(sb.thumb_rect(), Rect::new(5, 80, 10, 25));
        // Offset past the end clamps (constructor + thumb both clamp).
        let sb = ScrollBar::new(Rect::new(5, 5, 10, 100), 100, 25, 9999);
        assert_eq!(sb.offset, 75);
        assert_eq!(sb.thumb_rect().y + sb.thumb_rect().h, 105);
        // Odd sizes floor consistently: 10px track, 3/7 visible.
        let sb = ScrollBar::new(Rect::new(0, 0, 8, 10), 7, 3, 4);
        let th = sb.thumb_rect();
        assert_eq!(th.h, 4); // floor(10*3/7)
        assert_eq!(th.y + th.h, 10); // flush at max offset
    }

    #[test]
    fn scrollbar_full_thumb_when_content_fits() {
        let track = Rect::new(5, 5, 10, 100);
        assert_eq!(ScrollBar::new(track, 25, 25, 0).thumb_rect(), track);
        assert_eq!(ScrollBar::new(track, 10, 25, 0).thumb_rect(), track);
        assert_eq!(ScrollBar::new(track, 0, 25, 0).thumb_rect(), track);
        assert_eq!(ScrollBar::new(track, 0, 0, 0).thumb_rect(), track);
        // Degenerate tracks never panic and stay empty-ish.
        let z = ScrollBar::new(Rect::new(0, 0, 10, 0), 100, 25, 10);
        assert_eq!(z.thumb_rect().h, 0);
        // set_offset / scroll_by clamp at both ends.
        let mut sb = ScrollBar::new(track, 100, 25, 0);
        assert_eq!(sb.set_offset(9999), 75);
        assert_eq!(sb.set_offset(10), 10);
        assert!(sb.scroll_by(-20)); // clamps to 0, changed
        assert_eq!(sb.offset, 0);
        assert!(!sb.scroll_by(-1)); // already at top
        assert!(sb.scroll_by(30));
        assert_eq!(sb.offset, 30);
    }

    #[test]
    fn scrollbar_draw_thumb_over_track() {
        let sb = ScrollBar::new(Rect::new(10, 10, 10, 40), 100, 25, 0);
        let mut s = TestSink::new();
        sb.draw(&mut s);
        assert_eq!(s.pixel(15, 15), COLOR_THUMB); // thumb at top (len 10)
        assert_eq!(s.pixel(15, 45), COLOR_TRACK); // track below thumb
    }

    // -- TextInput --------------------------------------------------------

    #[test]
    fn textinput_append_insert_backspace_cursor() {
        let mut ti = TextInput::new(Rect::new(0, 0, 120, 24));
        for b in b"abc" {
            assert!(ti.feed_byte(*b));
        }
        assert_eq!(ti.text(), b"abc");
        assert_eq!(ti.cursor, 3);
        assert_eq!(ti.caret_x(), 6 + 3 * TEXT_ADVANCE);

        // Move left, insert in the middle.
        assert!(ti.feed_byte(KEY_LEFT));
        assert_eq!(ti.cursor, 2);
        assert!(ti.feed_byte(b'X'));
        assert_eq!(ti.text(), b"abXc");
        assert_eq!(ti.cursor, 3);

        // Backspace deletes left of the caret.
        assert!(ti.feed_byte(0x08));
        assert_eq!(ti.text(), b"abc");
        assert_eq!(ti.cursor, 2);
        assert!(ti.feed_byte(0x7F)); // DEL == backspace
        assert_eq!(ti.text(), b"ac");
        assert_eq!(ti.cursor, 1);

        // Caret clamps at both ends.
        assert!(ti.feed_byte(KEY_LEFT));
        assert!(!ti.feed_byte(KEY_LEFT)); // at 0
        assert_eq!(ti.cursor, 0);
        assert!(!ti.feed_byte(0x08)); // nothing to delete
        assert!(ti.feed_byte(KEY_RIGHT));
        assert!(ti.feed_byte(KEY_RIGHT));
        assert!(!ti.feed_byte(KEY_RIGHT)); // at end
        assert_eq!(ti.cursor, ti.len);
    }

    #[test]
    fn textinput_cap_home_end_ignored_bytes() {
        let mut ti = TextInput::new(Rect::new(0, 0, 120, 24));
        for _ in 0..70 {
            ti.feed_byte(b'a');
        }
        assert_eq!(ti.len, TEXT_INPUT_CAP);
        assert_eq!(ti.cursor, TEXT_INPUT_CAP);
        assert!(!ti.feed_byte(b'b')); // full: insert rejected
        assert_eq!(ti.text().len(), 64);

        // Home/End jump the caret; backspace at home is a no-op.
        assert!(ti.feed_byte(KEY_HOME));
        assert_eq!(ti.cursor, 0);
        assert!(!ti.feed_byte(KEY_HOME)); // already home
        assert!(!ti.feed_byte(0x08));
        assert!(ti.feed_byte(KEY_END));
        assert_eq!(ti.cursor, 64);
        assert!(!ti.feed_byte(KEY_END));

        // One backspace frees a slot; insert works again.
        assert!(ti.feed_byte(0x08));
        assert_eq!(ti.len, 63);
        assert!(ti.feed_byte(b'z'));
        assert_eq!(ti.len, 64);
        assert_eq!(ti.text()[63], b'z');

        // Control/non-ASCII bytes (incl. CR/LF) are ignored.
        for b in [0x00u8, 0x01, 0x09, 0x0B, 0x1B, b'\r', b'\n', 0xFF] {
            assert!(!ti.feed_byte(b), "byte {b:#04X} must be ignored");
        }
        assert_eq!(ti.len, 64);

        ti.set_text(b"hi\x01there\xFF!");
        assert_eq!(ti.text(), b"hithere!");
        assert_eq!(ti.cursor, ti.len);
        ti.clear();
        assert_eq!(ti.len, 0);
        assert_eq!(ti.cursor, 0);
    }

    #[test]
    fn textinput_draw_text_and_caret() {
        let mut ti = TextInput::new(Rect::new(10, 10, 110, 24));
        ti.set_text(b"Hi");
        let mut s = TestSink::new();
        ti.draw(&mut s);
        assert_eq!(s.pixel(65, 11), COLOR_INPUT_BG); // interior, clear of text
        assert!(s.count_color(COLOR_TEXT) > 0); // glyphs drawn
        assert!(s.count_color(COLOR_CARET) > 0); // caret block drawn
                                                 // Caret sits right after the 2 glyphs: x = 10+6+2*7 = 30.
        assert_eq!(ti.caret_x(), 28);
        assert_eq!(s.pixel(28, 18), COLOR_CARET);
    }

    // -- theme sanity -----------------------------------------------------

    #[test]
    fn theme_hover_pressed_differ_from_panel() {
        assert_ne!(COLOR_PANEL_HOVER, COLOR_PANEL);
        assert_ne!(COLOR_PANEL_PRESSED, COLOR_PANEL);
        assert_ne!(COLOR_PANEL_HOVER, COLOR_PANEL_PRESSED);
        // blend_over endpoints are exact, per ntgfx semantics.
        assert_eq!(ntgfx::blend_over(COLOR_PANEL, 0xFF_FFFF, 0), COLOR_PANEL);
        assert_eq!(ntgfx::blend_over(COLOR_PANEL, 0xFF_FFFF, 255), 0xFF_FFFF);
        // ntfont metrics the widgets center text with.
        assert_eq!(TEXT_ADVANCE, 6);
        assert_eq!(TEXT_HEIGHT, 7);
    }
}
