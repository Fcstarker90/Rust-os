//! GOP framebuffer validation, clipped drawing, 5×7 text console.
//!
//! Pixel format assumed: 32-bpp BGRX (word 0x00RRGGBB stored LE gives
//! bytes B,G,R,0). `BootInfo` carries base/width/height/pitch/bpp but
//! not the GOP pixel format — the kernel bootloader only hands us
//! BGR/RGB modes it selected; anything else is rejected here by the
//! pitch/bpp sanity checks and tracked S14 for explicit mode info.

use ntabi::{KernelResult, NtStatus};

/// Validated framebuffer geometry.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct FramebufferInfo {
    pub base: u64,
    pub width: u32,
    pub height: u32,
    pub pitch_bytes: u32,
    pub bpp: u32,
    /// Firmware GOP pixel format (`bootinfo::PixelFormat` raw u32):
    /// `0`=Rgb, `1`=Bgr (kernel word `0x00RRGGBB` → bytes B,G,R,0),
    /// `2`=Bitmask, `3`=BltOnly, `4`=Unknown. `0` when undetermined.
    pub pixel_format: u32,
}

impl FramebufferInfo {
    /// Validate geometry (overflow-checked total size).
    pub fn new(
        base: u64,
        width: u32,
        height: u32,
        pitch_bytes: u32,
        bpp: u32,
        pixel_format: u32,
    ) -> KernelResult<Self> {
        if base == 0 || width == 0 || height == 0 || bpp != 32 {
            return Err(NtStatus::INVALID_PARAMETER);
        }
        let min_pitch = width.checked_mul(4).ok_or(NtStatus::INVALID_PARAMETER)?;
        if pitch_bytes < min_pitch || pitch_bytes % 4 != 0 {
            return Err(NtStatus::INVALID_PARAMETER);
        }
        let _total = (pitch_bytes as u64)
            .checked_mul(height as u64)
            .ok_or(NtStatus::INVALID_PARAMETER)?;
        Ok(Self {
            base,
            width,
            height,
            pitch_bytes,
            bpp,
            pixel_format,
        })
    }

    pub const fn contains(&self, x: i32, y: i32) -> bool {
        x >= 0 && y >= 0 && (x as u32) < self.width && (y as u32) < self.height
    }

    /// Byte offset of pixel (x,y) — caller guarantees contains().
    pub const fn offset(&self, x: u32, y: u32) -> usize {
        y as usize * self.pitch_bytes as usize + x as usize * 4
    }

    pub const fn total_bytes(&self) -> u64 {
        self.pitch_bytes as u64 * self.height as u64
    }
}

/// A pixel sink (framebuffer in kernel, test buffer on host).
pub trait PixelSink {
    fn put_pixel(&mut self, x: i32, y: i32, color: u32) -> KernelResult<()>;
    fn info(&self) -> &FramebufferInfo;

    /// Read back the pixel at `(x, y)` (`0x00RRGGBB`), if the sink
    /// supports read-modify-write blending. Default `None` (write-only
    /// sink); [`GopSink`] overrides it. Blending callers (cursor AA)
    /// fall back to a neutral destination when this returns `None`
    /// for an in-bounds pixel.
    fn get_pixel(&self, _x: i32, _y: i32) -> Option<u32> {
        None
    }

    /// Fill a clipped rectangle; returns pixels actually written.
    /// Coordinates may be negative / overflowing — all math in i64.
    ///
    /// Default implementation is the original per-pixel
    /// `put_pixel` loop (clip in i64, count `put_pixel` successes);
    /// sinks with a directly writable backing store (see
    /// [`GopSink`]) override it with a row-chunk fast path that
    /// must return the identical clipped count for in-bounds
    /// rects.
    fn fill_rect_fast(&mut self, x: i32, y: i32, w: i32, h: i32, color: u32) -> u32 {
        let info_w = self.info().width as i64;
        let info_h = self.info().height as i64;
        let x0 = (x as i64).max(0);
        let y0 = (y as i64).max(0);
        let x1 = (x as i64 + w as i64).min(info_w);
        let y1 = (y as i64 + h as i64).min(info_h);
        if x1 <= x0 || y1 <= y0 {
            return 0;
        }
        let mut written: u32 = 0;
        for yy in y0..y1 {
            for xx in x0..x1 {
                if self.put_pixel(xx as i32, yy as i32, color).is_ok() {
                    written += 1;
                }
            }
        }
        written
    }
}

/// Framebuffer over a byte slice (the GOP linear framebuffer).
///
/// # Safety invariants for construction
/// `mem` must be at least `info.total_bytes()` writable bytes mapped
/// for the slice's lifetime (kernel: GOP pages mapped into the
/// kernel window in init_m11), with no other aliasing writers.
pub struct GopSink<'a> {
    info: FramebufferInfo,
    mem: &'a mut [u8],
}

impl<'a> GopSink<'a> {
    pub fn new(info: FramebufferInfo, mem: &'a mut [u8]) -> KernelResult<Self> {
        if (mem.len() as u64) < info.total_bytes() {
            return Err(NtStatus::BUFFER_TOO_SMALL);
        }
        Ok(Self { info, mem })
    }

    /// Borrow the underlying pixel bytes (backbuffer blit path:
    /// after compositing a frame into this sink, the caller copies
    /// damaged rects from these bytes to the real framebuffer).
    pub fn mem(&mut self) -> &mut [u8] {
        self.mem
    }
}

/// Copy one damage rect from a backbuffer (`src`) to the real
/// framebuffer (`dst`) in a single row-wise pass — the flicker-free
/// presentation step: all intermediate compositing happened
/// off-screen, so the visible framebuffer only ever transitions
/// between complete frames. `rect` is clipped to the framebuffer;
/// undersized buffers copy nothing. Returns pixels copied.
///
/// # Panics
/// Never panics: all offsets are derived from the validated
/// `info` geometry and clamped rect, and buffer lengths are
/// checked against `info.total_bytes()` first.
pub fn copy_damage_to_framebuffer(
    dst: &mut [u8],
    src: &[u8],
    info: &FramebufferInfo,
    rect: crate::gdi::ClipRect,
) -> u32 {
    let total = info.total_bytes() as usize;
    if dst.len() < total || src.len() < total {
        return 0;
    }
    let fb = crate::gdi::ClipRect::full(info.width, info.height);
    let vis = rect.intersect(&fb);
    if vis.is_empty() {
        return 0;
    }
    let pitch = info.pitch_bytes as usize;
    let row_bytes = vis.w as usize * 4;
    let mut written = 0u32;
    for row in 0..vis.h as usize {
        let off = vis.y as usize * pitch + vis.x as usize * 4 + row * pitch;
        dst[off..off + row_bytes].copy_from_slice(&src[off..off + row_bytes]);
        written += vis.w as u32;
    }
    written
}

/// Shade a `0x00RRGGBB` color: `pct > 0` mixes toward white,
/// `pct < 0` toward black (percent, clamped to ±100).
fn shade(c: u32, pct: i32) -> u32 {
    let p = pct.clamp(-100, 100);
    let mix = |v: u32| -> u32 {
        if p >= 0 {
            v + (255 - v) * p as u32 / 100
        } else {
            v * (100 - (-p) as u32) / 100
        }
    };
    let r = mix((c >> 16) & 0xFF);
    let g = mix((c >> 8) & 0xFF);
    let b = mix(c & 0xFF);
    (r << 16) | (g << 8) | b
}

impl PixelSink for GopSink<'_> {
    #[inline]
    fn put_pixel(&mut self, x: i32, y: i32, color: u32) -> KernelResult<()> {
        if !self.info.contains(x, y) {
            return Ok(()); // clipped: drawing outside is a no-op
        }
        let off = self.info.offset(x as u32, y as u32);
        // Bounds proven by contains() + validated total size.
        self.mem[off..off + 4].copy_from_slice(&color.to_le_bytes());
        Ok(())
    }
    #[inline]
    fn info(&self) -> &FramebufferInfo {
        &self.info
    }

    /// Read back a pixel (see [`PixelSink::get_pixel`]). Bounds proven
    /// by `info.contains`; the slice length was validated by
    /// `GopSink::new` (re-checked so an undersized slice — impossible
    /// via the constructor — reads `None` instead of panicking).
    fn get_pixel(&self, x: i32, y: i32) -> Option<u32> {
        if !self.info.contains(x, y) {
            return None;
        }
        let off = self.info.offset(x as u32, y as u32);
        if off + 4 > self.mem.len() {
            return None;
        }
        Some(u32::from_le_bytes(self.mem[off..off + 4].try_into().ok()?))
    }

    /// Row-chunk fast path (body formerly in [`fill_rect_gop`]):
    /// same i64 clip and clipped-area count as the default
    /// per-pixel method, but writes each row as slice chunks
    /// directly into `mem`. Pitch padding
    /// (`pitch_bytes > width * 4`) is never touched.
    ///
    /// SAFETY invariants for the direct `mem` writes below:
    /// `GopSink::new` guarantees `mem.len() >= info.total_bytes()`
    /// (re-checked here so an undersized slice — impossible via
    /// the constructor — writes nothing and returns 0 instead of
    /// panicking); the i64 clip then proves every row slice
    /// `mem[yy*pitch + x0*4 .. + row_bytes]` lies within the
    /// validated `pitch * height` total, `row_bytes` is a
    /// multiple of 4 so every chunk is full, and `mem` has no
    /// other aliasing writers for its lifetime (see struct docs).
    fn fill_rect_fast(&mut self, x: i32, y: i32, w: i32, h: i32, color: u32) -> u32 {
        let info = self.info;
        if (self.mem.len() as u64) < info.total_bytes() {
            return 0;
        }
        let info_w = info.width as i64;
        let info_h = info.height as i64;
        let x0 = (x as i64).max(0);
        let y0 = (y as i64).max(0);
        let x1 = (x as i64 + w as i64).min(info_w);
        let y1 = (y as i64 + h as i64).min(info_h);
        if x1 <= x0 || y1 <= y0 {
            return 0;
        }
        let pattern = color.to_le_bytes();
        let pitch = info.pitch_bytes as usize;
        let row_bytes = (x1 - x0) as usize * 4;
        // Bounds proven by the i64 clip above + validated total size:
        // every row slice lies within `pitch * height` bytes of `mem`.
        for yy in y0..y1 {
            let off = yy as usize * pitch + x0 as usize * 4;
            let row = &mut self.mem[off..off + row_bytes];
            // `row_bytes` is a multiple of 4, so every chunk is full.
            for chunk in row.chunks_mut(4) {
                chunk.copy_from_slice(&pattern);
            }
        }
        ((x1 - x0) * (y1 - y0)) as u32
    }
}

/// Fill a clipped rectangle; returns pixels actually written.
/// Coordinates may be negative / overflowing — all math in i64.
///
/// Thin wrapper over [`PixelSink::fill_rect_fast`]: identical
/// semantics and counts (the default trait method is the original
/// per-pixel body; [`GopSink`] overrides it with row-chunk writes
/// returning the same clipped count).
#[inline]
pub fn fill_rect<S: PixelSink>(sink: &mut S, x: i32, y: i32, w: i32, h: i32, color: u32) -> u32 {
    sink.fill_rect_fast(x, y, w, h, color)
}

/// Fast [`GopSink`]-only fill: same clipped region and pixel count
/// as [`fill_rect`], but writes each row as slice chunks (one 4-byte
/// little-endian pattern per pixel) instead of calling
/// `put_pixel` per pixel. Pitch padding (when
/// `pitch_bytes > width * 4`) is never touched. Coordinates may be
/// negative / overflowing — all math in i64. An undersized backing
/// slice (impossible via [`GopSink::new`], checked again in the
/// [`PixelSink::fill_rect_fast`] override it delegates to, so this
/// never panics) writes nothing and returns 0.
pub fn fill_rect_gop(sink: &mut GopSink<'_>, x: i32, y: i32, w: i32, h: i32, color: u32) -> u32 {
    sink.fill_rect_fast(x, y, w, h, color)
}

/// Blit a packed 0x00RRGGBB source (`src_stride` pixels/row) with
/// clipping; returns pixels written. Source reads are bounds-checked
/// against `src.len()`.
pub fn blit_rect<S: PixelSink>(
    sink: &mut S,
    dst_x: i32,
    dst_y: i32,
    src: &[u32],
    src_w: i32,
    src_h: i32,
    src_stride: i32,
) -> u32 {
    if src_w <= 0 || src_h <= 0 || src_stride < src_w {
        return 0;
    }
    let mut written = 0u32;
    for sy in 0..src_h {
        for sx in 0..src_w {
            let idx = sy * src_stride + sx;
            if idx as usize >= src.len() {
                return written; // truncated source: stop, don't read OOB
            }
            let (dx, dy) = (dst_x + sx, dst_y + sy);
            if sink.info().contains(dx, dy) && sink.put_pixel(dx, dy, src[idx as usize]).is_ok() {
                written += 1;
            }
        }
    }
    written
}

/// Window frame geometry/colors for the M13 compositor (single
/// window v1, S14): client area, title bar, 1px border.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct WindowFrame {
    pub x: i32,
    pub y: i32,
    pub w: i32,
    pub h: i32,
    pub border: u32,
    pub title_bar: u32,
    pub client: u32,
    pub title_fg: u32,
}

/// Title-bar height in pixels.
pub const WINDOW_TITLE_H: i32 = 36;

/// Radius (in pixels) of the rounded window corners: the corner
/// boxes are this many pixels square at each window corner, and
/// the cut follows the true circle of this radius centred inset
/// by the radius from each corner.
pub const WINDOW_CORNER_RADIUS: i32 = 8;

/// Circular corner coverage `(0..=256)` of `(px, py)` for window
/// `f`, or `None` outside every 8×8 corner box (fully covered).
/// Inside a box, coverage comes from the distance (in 1/8px) from
/// the pixel centre to the arc centre: `256` at ≥0.5px inside the
/// arc, `0` at ≥0.5px outside it, linear in between — a 1px
/// anti-aliased band following the circle (replacing the old
/// triangular cut + flat −10% band, which read as a diagonal
/// chamfer with a visible step). For minimum-size windows the
/// boxes can abut/overlap, so the minimum (most cut) coverage
/// over the containing corners wins. Derived from window geometry
/// alone — never from the damage clip — so clipped and full
/// repaints paint identical corner pixels.
#[inline]
fn window_corner_coverage256(f: &WindowFrame, px: i32, py: i32) -> Option<i64> {
    let r = WINDOW_CORNER_RADIUS as i64; // 8
    let dx = px as i64 - f.x as i64;
    let dy = py as i64 - f.y as i64;
    let dr = f.x as i64 + f.w as i64 - 1 - px as i64;
    let db = f.y as i64 + f.h as i64 - 1 - py as i64;
    let mut best: Option<i64> = None;
    for (a, b) in [(dx, dy), (dr, dy), (dx, db), (dr, db)] {
        if a >= 0 && a < r && b >= 0 && b < r {
            // Centre offset (1/8px) from pixel centre to arc centre:
            // arc centre sits r px inset along both axes from the
            // corner; the pixel centre is (a+0.5, b+0.5) from it.
            let cx = r * 8 - (a * 8 + 4);
            let cy = r * 8 - (b * 8 + 4);
            let dist8 = isqrt_i64(cx * cx + cy * cy);
            let cov = ((r * 8 + 4 - dist8) * 32).clamp(0, 256);
            best = Some(match best {
                Some(cur) => cur.min(cov),
                None => cov,
            });
        }
    }
    best
}

/// True when `(px, py)` lies fully outside the rounded corner arc
/// of window `f` (coverage 0; never painted).
#[inline]
fn window_corner_cut(f: &WindowFrame, px: i32, py: i32) -> bool {
    match window_corner_coverage256(f, px, py) {
        Some(cov) => cov == 0,
        None => false,
    }
}

/// Color to paint at `(px, py)` for a window fill of `color`, or
/// `None` for a cut pixel (coverage 0, never painted). Partial-
/// coverage pixels in the 1px arc band paint
/// `shade(color, -(1-cov)·45%)` — a coverage-proportional ramp
/// approximating an alpha blend toward any backdrop; full-coverage
/// and outside-box pixels paint `color` exactly. Applies uniformly
/// to every frame fill routed through this helper.
#[inline]
fn window_corner_paint_color(f: &WindowFrame, px: i32, py: i32, color: u32) -> Option<u32> {
    match window_corner_coverage256(f, px, py) {
        None => Some(color),
        Some(0) => None,
        Some(256) => Some(color),
        Some(cov) => Some(shade(color, -(((256 - cov) * 45 / 256) as i32))),
    }
}

/// True when the i64-space rect `[x0,x1) × [y0,y1)` overlaps any
/// [`WINDOW_CORNER_RADIUS`]² corner box of window `f`.
fn rect_intersects_window_corner(f: &WindowFrame, x0: i64, y0: i64, x1: i64, y1: i64) -> bool {
    let r = WINDOW_CORNER_RADIUS as i64;
    let (fx, fy) = (f.x as i64, f.y as i64);
    let (fx1, fy1) = (fx + f.w as i64, fy + f.h as i64);
    let boxes = [
        (fx, fy, fx + r, fy + r),
        (fx1 - r, fy, fx1, fy + r),
        (fx, fy1 - r, fx + r, fy1),
        (fx1 - r, fy1 - r, fx1, fy1),
    ];
    boxes
        .iter()
        .any(|&(bx0, by0, bx1, by1)| x0 < bx1 && bx0 < x1 && y0 < by1 && by0 < y1)
}

/// [`fill_rect`] for window painting: identical clipping and
/// count, except rounded-corner pixels are adjusted by
/// [`window_corner_paint_color`] — cut pixels (circular coverage
/// 0 in an 8×8 corner box) are skipped (and not counted), and
/// partial-coverage arc-band pixels paint a
/// coverage-proportional `shade(color, ..)`. Every window fill (client, title,
/// gradients, borders/pinstripes, button fills/glyphs) goes
/// through here, so corners are respected uniformly. Rects that
/// miss every corner box delegate straight to [`fill_rect`].
///
/// Fast path (wide windows): only pixels inside the 8×8 corner
/// boxes need per-pixel corner math. Rows outside both the top
/// band `[f.y, f.y+r)` and the bottom band `[f.y+f.h-r, f.y+f.h)`
/// paint as one [`PixelSink::fill_rect_fast`] row span; in band
/// rows the left/right corner-box spans paint per-pixel via
/// [`window_corner_paint_color`] (cut/AA semantics and counts
/// preserved exactly) and the span between/outside the boxes
/// paints via `fill_rect_fast`. Counts stay identical: cut
/// pixels are uncounted, AA-band pixels are painted+counted by
/// the per-pixel spans, and exact pixels are counted by
/// `fill_rect_fast` (identical for in-framebuffer spans in both
/// the default and [`GopSink`] implementations). When the
/// horizontal corner boxes overlap or touch
/// (`f.x + r >= f.x + f.w - r`, narrow windows) the whole rect
/// falls back to the original per-pixel loop.
fn fill_rect_window<S: PixelSink>(
    sink: &mut S,
    f: &WindowFrame,
    x: i32,
    y: i32,
    w: i32,
    h: i32,
    color: u32,
) -> u32 {
    let info_w = sink.info().width as i64;
    let info_h = sink.info().height as i64;
    let x0 = (x as i64).max(0);
    let y0 = (y as i64).max(0);
    let x1 = (x as i64 + w as i64).min(info_w);
    let y1 = (y as i64 + h as i64).min(info_h);
    if x1 <= x0 || y1 <= y0 {
        return 0;
    }
    if !rect_intersects_window_corner(f, x0, y0, x1, y1) {
        return fill_rect(sink, x, y, w, h, color);
    }
    let r = WINDOW_CORNER_RADIUS as i64;
    let fx = f.x as i64;
    let fy = f.y as i64;
    let fx1 = fx + f.w as i64;
    let fy1 = fy + f.h as i64;
    // Narrow windows: left/right corner boxes abut or overlap, so
    // there is no well-defined middle span — keep the original
    // whole-rect per-pixel loop (identical pixels and count).
    if fx + r >= fx1 - r {
        let mut written: u32 = 0;
        for yy in y0..y1 {
            for xx in x0..x1 {
                if let Some(c) = window_corner_paint_color(f, xx as i32, yy as i32, color) {
                    if sink.put_pixel(xx as i32, yy as i32, c).is_ok() {
                        written += 1;
                    }
                }
            }
        }
        return written;
    }
    let mut written: u32 = 0;
    for yy in y0..y1 {
        let in_band = (yy >= fy && yy < fy + r) || (yy >= fy1 - r && yy < fy1);
        if !in_band {
            // Outside every corner box in y: whole clipped row is
            // an exact-color span.
            written += sink.fill_rect_fast(x0 as i32, yy as i32, (x1 - x0) as i32, 1, color);
            continue;
        }
        // Band row: partition [x0, x1) into fast spans outside the
        // corner boxes and per-pixel spans inside them. The
        // no-overlap guard above gives lx1 <= fx+r < fx1-r <= rx0,
        // so the spans are ordered and disjoint.
        let lx0 = x0.max(fx);
        let lx1 = x1.min(fx + r);
        let rx0 = x0.max(fx1 - r);
        let rx1 = x1.min(fx1);
        let mut cursor = x0;
        if lx1 > lx0 {
            if lx0 > cursor {
                written +=
                    sink.fill_rect_fast(cursor as i32, yy as i32, (lx0 - cursor) as i32, 1, color);
            }
            for xx in lx0..lx1 {
                if let Some(c) = window_corner_paint_color(f, xx as i32, yy as i32, color) {
                    if sink.put_pixel(xx as i32, yy as i32, c).is_ok() {
                        written += 1;
                    }
                }
            }
            cursor = lx1;
        }
        if rx1 > rx0 {
            if rx0 > cursor {
                written +=
                    sink.fill_rect_fast(cursor as i32, yy as i32, (rx0 - cursor) as i32, 1, color);
            }
            for xx in rx0..rx1 {
                if let Some(c) = window_corner_paint_color(f, xx as i32, yy as i32, color) {
                    if sink.put_pixel(xx as i32, yy as i32, c).is_ok() {
                        written += 1;
                    }
                }
            }
            cursor = rx1;
        }
        if cursor < x1 {
            written +=
                sink.fill_rect_fast(cursor as i32, yy as i32, (x1 - cursor) as i32, 1, color);
        }
    }
    written
}

/// Composite one window frame clipped to the sink; returns pixels
/// written. Degenerate geometry (w < 16 or h < TITLE_H+8) writes
/// nothing. Title glyphs are clipped at the inner title-bar edge.
pub fn draw_window_frame<S: PixelSink>(sink: &mut S, f: &WindowFrame, title: &str) -> u32 {
    let win = crate::gdi::ClipRect {
        x: f.x,
        y: f.y,
        w: f.w,
        h: f.h,
    };
    draw_window_frame_clipped(sink, f, title, &win)
}

/// Like [`draw_window_frame`] but only the intersection with `clip`
/// is painted (damage-tracked repaint, M13.3): client/title/border
/// fills are intersected first, glyph pixels outside the clip are
/// skipped. Pixels outside `clip` are never touched.
///
/// Rounded corners (radius [`WINDOW_CORNER_RADIUS`] = 8): inside
/// each 8×8 corner box, pixels outside the corner arc (coverage
/// 0) are never painted by any fill (the extreme corners show
/// whatever was behind the window), and partial-coverage arc-band
/// pixels paint a coverage-proportional shade instead of the
/// exact fill color (see [`window_corner_paint_color`]); full
/// coverage paints exactly. The rule depends only on the window
/// geometry, so
/// clipped repaints agree with full repaints. All fills —
/// client, title, gradients, borders/pinstripes, button fills
/// and button/text glyphs — go through
/// [`fill_rect_window`]/[`window_corner_paint_color`], so every
/// part of the frame respects the corners uniformly.
pub fn draw_window_frame_clipped<S: PixelSink>(
    sink: &mut S,
    f: &WindowFrame,
    title: &str,
    clip: &crate::gdi::ClipRect,
) -> u32 {
    if f.w < 16 || f.h < WINDOW_TITLE_H + 8 {
        return 0;
    }
    let win = crate::gdi::ClipRect {
        x: f.x,
        y: f.y,
        w: f.w,
        h: f.h,
    };
    let vis = win.intersect(clip);
    if vis.is_empty() {
        return 0;
    }
    let mut n = fill_rect_window(sink, f, vis.x, vis.y, vis.w, vis.h, f.client);
    let title_rect = crate::gdi::ClipRect {
        x: f.x,
        y: f.y,
        w: f.w,
        h: WINDOW_TITLE_H,
    }
    .intersect(&vis);
    if !title_rect.is_empty() {
        n += fill_rect_window(
            sink,
            f,
            title_rect.x,
            title_rect.y,
            title_rect.w,
            title_rect.h,
            f.title_bar,
        );
        // Title gradient inside the inner border: lightened strip
        // below the top border, darkened strip above the bottom
        // border. Frame-relative Y (then intersected with the
        // visible title rect) so clipped repaints agree.
        let top = crate::gdi::ClipRect {
            x: title_rect.x,
            y: f.y + 2,
            w: title_rect.w,
            h: 2,
        }
        .intersect(&title_rect);
        if !top.is_empty() {
            n += fill_rect_window(sink, f, top.x, top.y, top.w, top.h, shade(f.title_bar, 18));
        }
        let bot = crate::gdi::ClipRect {
            x: title_rect.x,
            y: f.y + WINDOW_TITLE_H - 4,
            w: title_rect.w,
            h: 2,
        }
        .intersect(&title_rect);
        if !bot.is_empty() {
            n += fill_rect_window(sink, f, bot.x, bot.y, bot.w, bot.h, shade(f.title_bar, -12));
        }
    }
    // Outer border (f.border) + inner pinstripe (shaded), each
    // intersected with the visible rect so clipped repaints never
    // touch pixels outside the damage clip.
    let inner = shade(f.border, -35);
    let borders = [
        (
            crate::gdi::ClipRect {
                x: f.x,
                y: f.y,
                w: f.w,
                h: 1,
            },
            f.border,
        ),
        (
            crate::gdi::ClipRect {
                x: f.x,
                y: f.y + f.h - 1,
                w: f.w,
                h: 1,
            },
            f.border,
        ),
        (
            crate::gdi::ClipRect {
                x: f.x,
                y: f.y,
                w: 1,
                h: f.h,
            },
            f.border,
        ),
        (
            crate::gdi::ClipRect {
                x: f.x + f.w - 1,
                y: f.y,
                w: 1,
                h: f.h,
            },
            f.border,
        ),
        (
            crate::gdi::ClipRect {
                x: f.x + 1,
                y: f.y + 1,
                w: f.w - 2,
                h: 1,
            },
            inner,
        ),
        (
            crate::gdi::ClipRect {
                x: f.x + 1,
                y: f.y + f.h - 2,
                w: f.w - 2,
                h: 1,
            },
            inner,
        ),
        (
            crate::gdi::ClipRect {
                x: f.x + 1,
                y: f.y + 1,
                w: 1,
                h: f.h - 2,
            },
            inner,
        ),
        (
            crate::gdi::ClipRect {
                x: f.x + f.w - 2,
                y: f.y + 1,
                w: 1,
                h: f.h - 2,
            },
            inner,
        ),
    ];
    for (b, color) in borders {
        let v = b.intersect(&vis);
        if !v.is_empty() {
            n += fill_rect_window(sink, f, v.x, v.y, v.w, v.h, color);
        }
    }
    // Title-bar buttons (minimize + maximize + close) at the
    // right edge, drawn only when the window is wide enough
    // ([`TITLE_BUTTONS_MIN_WIDTH`]) to afford all three. Geometry
    // from the `TITLE_BUTTON_*` consts: close at
    // `x+w-4-44` (right-48), maximize one button+gap left of it
    // (`x+w-98`), minimize one more left (`x+w-148`); all 44×12 at
    // `y+12`. Matches the `window` module's button hit rects.
    let has_buttons = f.w >= TITLE_BUTTONS_MIN_WIDTH;
    if has_buttons && !title_rect.is_empty() {
        let close_x = f.x + f.w - TITLE_BUTTON_EDGE - TITLE_BUTTON_W;
        let max_x = close_x - TITLE_BUTTON_GAP - TITLE_BUTTON_W;
        let min_x = max_x - TITLE_BUTTON_GAP - TITLE_BUTTON_W;
        // kind: 0 = minimize, 1 = maximize, 2 = close.
        let btns = [(min_x, 0u8), (max_x, 1u8), (close_x, 2u8)];
        for (bx, kind) in btns {
            let btn = crate::gdi::ClipRect {
                x: bx,
                y: f.y + TITLE_BUTTON_Y,
                w: TITLE_BUTTON_W,
                h: TITLE_BUTTON_H,
            }
            .intersect(&vis);
            if btn.is_empty() {
                continue;
            }
            n += fill_rect_window(sink, f, btn.x, btn.y, btn.w, btn.h, shade(f.title_bar, -25));
            // Button glyph in title_fg: X for close, centered
            // 10×7 rectangular outline for maximize, bar for
            // minimize (all glyphs anchored to
            // `by = f.y + TITLE_BUTTON_Y`). Glyph fills go
            // through fill_rect_window (or the equivalent
            // corner paint color for the X), so the rounded
            // corners apply uniformly.
            if kind == 2 {
                // Close X: two 1px diagonals corner-to-corner
                // of the 10×6 box `(bx+17, by+3)..=(bx+26, by+8)`
                // (widths 10, height 6). For each column
                // `i = 0..10` the row offset `dy = (i*5+4)/9`
                // (rounded interpolation over the 5-row span)
                // walks the main diagonal `(bx+17+i, by+3+dy)`
                // and the counter-diagonal
                // `(bx+17+i, by+8-dy)`, both 8-connected.
                let by = f.y + TITLE_BUTTON_Y;
                for i in 0..10i32 {
                    let dy = (i * 5 + 4) / 9;
                    for (px, py) in [(bx + 17 + i, by + 3 + dy), (bx + 17 + i, by + 8 - dy)] {
                        if px >= vis.x && px < vis.x + vis.w && py >= vis.y && py < vis.y + vis.h {
                            if let Some(c) = window_corner_paint_color(f, px, py, f.title_fg) {
                                if sink.put_pixel(px, py, c).is_ok() {
                                    n += 1;
                                }
                            }
                        }
                    }
                }
            } else if kind == 1 {
                // Maximize outline: 10×7 box centered in the 44×12
                // button — left offset (44-10)/2 = 17, top offset
                // (12-7)/2 = 2 from the button origin (bx, by).
                // Top/bottom edges are 10px wide starting at bx+17;
                // side edges are the 5 interior rows between them.
                let by = f.y + TITLE_BUTTON_Y;
                let outline = [
                    crate::gdi::ClipRect {
                        x: bx + 17,
                        y: by + 2,
                        w: 10,
                        h: 1,
                    },
                    crate::gdi::ClipRect {
                        x: bx + 17,
                        y: by + 8,
                        w: 10,
                        h: 1,
                    },
                    crate::gdi::ClipRect {
                        x: bx + 17,
                        y: by + 3,
                        w: 1,
                        h: 5,
                    },
                    crate::gdi::ClipRect {
                        x: bx + 26,
                        y: by + 3,
                        w: 1,
                        h: 5,
                    },
                ];
                for edge in outline {
                    let v = edge.intersect(&vis);
                    if !v.is_empty() {
                        n += fill_rect_window(sink, f, v.x, v.y, v.w, v.h, f.title_fg);
                    }
                }
            } else {
                // Minimize bar: (bx+17, by+5) 10×2, vertically
                // centered in the 12px-tall button ((12-2)/2 = 5).
                let bar = crate::gdi::ClipRect {
                    x: bx + 17,
                    y: f.y + TITLE_BUTTON_Y + 5,
                    w: 10,
                    h: 2,
                }
                .intersect(&vis);
                if !bar.is_empty() {
                    n += fill_rect_window(sink, f, bar.x, bar.y, bar.w, bar.h, f.title_fg);
                }
            }
        }
    }
    // Title text with a 1px dark shadow for legibility on the
    // gradient; glyphs stop 4px left of the minimize button
    // (`min_x - 4` = `x+w-148-4` when buttons are present).
    let text_limit = if has_buttons {
        f.x + f.w - TITLE_BUTTON_EDGE - 3 * TITLE_BUTTON_W - 2 * TITLE_BUTTON_GAP - 4
    } else {
        f.x + f.w - 6
    };
    let shadow = shade(f.title_bar, -60);
    let mut cx = f.x + 6;
    for &b in title.as_bytes() {
        if cx + 5 > text_limit {
            break;
        }
        let g = glyph(b);
        for (row, bits) in g.iter().enumerate() {
            for col in 0..5u32 {
                if bits & (0x10 >> col) != 0 {
                    let (px, py) = (cx + col as i32, f.y + 14 + row as i32);
                    if px >= vis.x && px < vis.x + vis.w && py >= vis.y && py < vis.y + vis.h {
                        // Shadow pixel gets its own corner check (it
                        // is the pixel actually painted, at +1/+1):
                        // cut pixels are skipped, anti-alias-band
                        // pixels paint the darkened color.
                        if let Some(c) = window_corner_paint_color(
                            f,
                            px.wrapping_add(1),
                            py.wrapping_add(1),
                            shadow,
                        ) {
                            if sink
                                .put_pixel(px.wrapping_add(1), py.wrapping_add(1), c)
                                .is_ok()
                            {
                                n += 1;
                            }
                        }
                        if let Some(c) = window_corner_paint_color(f, px, py, f.title_fg) {
                            if sink.put_pixel(px, py, c).is_ok() {
                                n += 1;
                            }
                        }
                    }
                }
            }
        }
        cx += 6;
    }
    n
}

/// Title-bar button geometry (shared with `window` hit rects):
/// three 44×12 buttons (minimize, maximize, close), 12px below
/// the title top (centered in the 36px title bar), 4px from the
/// right inner edge for close; maximize sits one button+gap left
/// of close and minimize one button+gap left of maximize
/// (`close_x = x+w-4-44`, `max_x = close_x-6-44`,
/// `min_x = max_x-6-44` = `x+w-148`).
pub const TITLE_BUTTON_W: i32 = 44;
pub const TITLE_BUTTON_H: i32 = 12;
pub const TITLE_BUTTON_Y: i32 = 12;
pub const TITLE_BUTTON_EDGE: i32 = 4;
pub const TITLE_BUTTON_GAP: i32 = 6;

/// Minimum window width that affords all three title buttons
/// (and the 4px text gap left of minimize, with `min_x = x+16`):
/// `EDGE + 3*W + 2*GAP + 16 = 4 + 132 + 12 + 16 = 164`. Below this
/// width no title buttons are drawn.
pub const TITLE_BUTTONS_MIN_WIDTH: i32 = 164;

/// Bounded set of damaged (dirty) rects for partial repaint
/// (M13.3). Rects are clipped to the framebuffer on add, merged
/// when overlapping/touching; capacity overflow collapses to one
/// bounding rect (still correct pixels, just broader).
#[derive(Clone, Copy, Debug)]
pub struct DamageSet {
    rects: [crate::gdi::ClipRect; 8],
    count: usize,
    fb_w: i32,
    fb_h: i32,
}

fn rects_touch(a: &crate::gdi::ClipRect, b: &crate::gdi::ClipRect) -> bool {
    // Overlap or adjacency (touching edges merge — repainting the
    // seam twice is cheaper than tracking exact disjointness here).
    a.x <= b.x.wrapping_add(b.w)
        && b.x <= a.x.wrapping_add(a.w)
        && a.y <= b.y.wrapping_add(b.h)
        && b.y <= a.y.wrapping_add(a.h)
}

fn bounding_rect(a: crate::gdi::ClipRect, b: crate::gdi::ClipRect) -> crate::gdi::ClipRect {
    let x0 = a.x.min(b.x);
    let y0 = a.y.min(b.y);
    let x1 = (a.x as i64 + a.w as i64).max(b.x as i64 + b.w as i64);
    let y1 = (a.y as i64 + a.h as i64).max(b.y as i64 + b.h as i64);
    crate::gdi::ClipRect {
        x: x0,
        y: y0,
        w: (x1 - x0 as i64) as i32,
        h: (y1 - y0 as i64) as i32,
    }
}

impl DamageSet {
    pub const fn new(fb_w: u32, fb_h: u32) -> Self {
        Self {
            rects: [crate::gdi::ClipRect {
                x: 0,
                y: 0,
                w: 0,
                h: 0,
            }; 8],
            count: 0,
            fb_w: fb_w as i32,
            fb_h: fb_h as i32,
        }
    }

    /// Add a damaged rect (clipped to the framebuffer; empty results
    /// are dropped). Overlapping/touching entries merge.
    pub fn add(&mut self, r: crate::gdi::ClipRect) {
        let fb = crate::gdi::ClipRect {
            x: 0,
            y: 0,
            w: self.fb_w,
            h: self.fb_h,
        };
        let mut r = r.intersect(&fb);
        if r.is_empty() {
            return;
        }
        // Merge with every touching rect (repeat until stable — a
        // merge can create new touch relations with later entries).
        loop {
            let mut merged = false;
            for i in 0..self.count {
                if rects_touch(&self.rects[i], &r) {
                    r = bounding_rect(self.rects[i], r);
                    self.rects[i] = self.rects[self.count - 1];
                    self.count -= 1;
                    merged = true;
                    break;
                }
            }
            if !merged {
                break;
            }
        }
        if self.count < self.rects.len() {
            self.rects[self.count] = r;
            self.count += 1;
        } else {
            // Capacity overflow: collapse everything to one bounding
            // rect (correct-but-broader repaint).
            let mut all = r;
            for i in 0..self.count {
                all = bounding_rect(all, self.rects[i]);
            }
            self.rects[0] = all;
            self.count = 1;
        }
    }

    pub const fn is_empty(&self) -> bool {
        self.count == 0
    }

    pub const fn count(&self) -> usize {
        self.count
    }

    pub fn rects(&self) -> &[crate::gdi::ClipRect] {
        &self.rects[..self.count]
    }

    pub fn clear(&mut self) {
        self.count = 0;
    }

    /// Bounding union of all damage (empty rect when none).
    pub fn union_all(&self) -> crate::gdi::ClipRect {
        let mut out = crate::gdi::ClipRect {
            x: 0,
            y: 0,
            w: 0,
            h: 0,
        };
        for r in self.rects() {
            out = if out.is_empty() {
                *r
            } else {
                bounding_rect(out, *r)
            };
        }
        out
    }
}

/// Pointer cursor footprint (damage box, tip at (x,y)): the arrow
/// body is 14×24px; the box also covers the 1px outline feather and
/// the offset soft shadow (drawn extent `[-1,24) × [-1,34)`).
pub const CURSOR_W: i32 = 24;
pub const CURSOR_H: i32 = 34;

/// Arrow polygon vertices in quarter-pixel (SS=4) units relative to
/// the tip: a sleek elongated arrow (14×24px) with the classic
/// notch-and-tail silhouette. Signed-distance coverage at pixel
/// centers gives 1px anti-aliased edges (no blocky sprite runs).
const CURSOR_POLY_SS: [(i64, i64); 7] = [
    (0, 0),   // tip
    (0, 88),  // left edge down
    (22, 62), // inner notch
    (34, 96), // tail tip
    (46, 91), // tail inner
    (34, 58), // waist
    (56, 58), // right shoulder
];

/// Soft-shadow offset in SS units (+2.5px, +4px).
const CURSOR_SHADOW_OFF_SS: (i64, i64) = (10, 16);

/// Integer square root (floor) for `v >= 0` (binary search; inputs
/// here are segment distances ≤ ~200 SS, so at most 8 iterations).
fn isqrt_i64(v: i64) -> i64 {
    if v <= 0 {
        return 0;
    }
    let (mut lo, mut hi) = (0i64, 256i64);
    while lo + 1 < hi {
        let mid = (lo + hi) / 2;
        if mid * mid <= v {
            lo = mid;
        } else {
            hi = mid;
        }
    }
    lo
}

/// Signed distance (SS units, negative inside) from `(px, py)` to
/// polygon `verts`: minimum point-to-segment distance, signed by an
/// even-odd ray-cast. All-integer; deterministic on every target.
fn polygon_sd_ss(verts: &[(i64, i64)], px: i64, py: i64) -> i64 {
    let mut best2 = i64::MAX;
    let mut inside = false;
    let n = verts.len();
    for i in 0..n {
        let (x1, y1) = verts[i];
        let (x2, y2) = verts[(i + 1) % n];
        // Segment distance (projection clamped to [0,1]).
        let ex = x2 - x1;
        let ey = y2 - y1;
        let wx = px - x1;
        let wy = py - y1;
        let len2 = ex * ex + ey * ey;
        let d2 = if len2 == 0 {
            wx * wx + wy * wy
        } else {
            let t_num = (wx * ex + wy * ey).clamp(0, len2);
            // dist² = |w|² - (w·e)²/|e|², evaluated in scaled integers
            // (t_num/len2 is the clamped projection parameter).
            let along2 = t_num * t_num;
            let base = (wx * wx + wy * wy) * len2;
            let num = (base - along2).max(0);
            // Round to nearest SS².
            (num + len2 / 2) / len2
        };
        if d2 < best2 {
            best2 = d2;
        }
        // Even-odd ray cast (+x direction): count edges straddling
        // the horizontal line through py whose intersection lies
        // strictly right of px. Comparison cross-multiplied in i64.
        if (y1 > py) != (y2 > py) {
            let dy = y2 - y1;
            let lhs = (px - x1) * dy;
            let rhs = (py - y1) * (x2 - x1);
            if (dy > 0 && lhs < rhs) || (dy < 0 && lhs > rhs) {
                inside = !inside;
            }
        }
    }
    let d = isqrt_i64(best2);
    if inside {
        -d
    } else {
        d
    }
}

/// Per-channel round-to-nearest blend of `src` over `dst`.
fn blend_px(dst: u32, src: u32, alpha: u32) -> u32 {
    let a = alpha.min(255);
    let inv = 255 - a;
    let mix = |s: u32, d: u32| (s * a + d * inv + 127) / 255;
    (mix((src >> 16) & 0xFF, (dst >> 16) & 0xFF) << 16)
        | (mix((src >> 8) & 0xFF, (dst >> 8) & 0xFF) << 8)
        | mix(src & 0xFF, dst & 0xFF)
}

/// Draw the pointer cursor: a sleek anti-aliased arrow (tip at
/// `(x, y)`) with a feathered dark outline and a soft offset drop
/// shadow, composited over the current scene via
/// [`PixelSink::get_pixel`] read-modify-write. Coverage comes from
/// the polygon signed distance at pixel centers (1px AA bands):
/// shadow alpha ≤ 70 feathering over 3px outside the offset
/// silhouette, outline feathering from 1px outside the edge to full
/// 1px inside, white fill feathering across the edge itself. Pixels
/// outside the sink are skipped (never counted); sinks without
/// `get_pixel` blend over black (fill core stays exact white).
/// Returns pixels written. Cost is one SDF evaluation per box pixel
/// (24×34) — trivial next to a window repaint, and it only runs on
/// frames whose damage already includes the cursor footprint.
pub fn draw_cursor<S: PixelSink>(sink: &mut S, x: i32, y: i32) -> u32 {
    let info_w = sink.info().width as i64;
    let info_h = sink.info().height as i64;
    let mut shadow_poly = [(0i64, 0i64); 7];
    for (i, &(vx, vy)) in CURSOR_POLY_SS.iter().enumerate() {
        shadow_poly[i] = (vx + CURSOR_SHADOW_OFF_SS.0, vy + CURSOR_SHADOW_OFF_SS.1);
    }
    let mut n = 0u32;
    for dy in -1..CURSOR_H - 1 {
        let py = y as i64 + dy as i64;
        if py < 0 || py >= info_h {
            continue;
        }
        for dx in -1..CURSOR_W {
            let px = x as i64 + dx as i64;
            if px < 0 || px >= info_w {
                continue;
            }
            // Pixel center in SS units relative to the tip.
            let cx = dx as i64 * 4 + 2;
            let cy = dy as i64 * 4 + 2;
            let sd = polygon_sd_ss(&CURSOR_POLY_SS, cx, cy);
            let sd_shadow = polygon_sd_ss(&shadow_poly, cx, cy);
            // Shadow: alpha 70 deep inside the offset silhouette,
            // feathering to 0 at 3px (12 SS) outside its edge.
            let sh = ((12 - sd_shadow).clamp(0, 24) * 70 / 24) as u32;
            // Outline: 0 at 1px outside the edge, full 1px inside.
            let ol = ((4 - sd).clamp(0, 8) * 255 / 8) as u32;
            // Fill: 0 at 0.5px outside the edge, full 0.5px inside.
            let fl = ((2 - sd).clamp(0, 4) * 255 / 4) as u32;
            if sh == 0 && ol == 0 {
                continue;
            }
            let dst = sink.get_pixel(px as i32, py as i32).unwrap_or(0x0000_0000);
            let mut out = blend_px(dst, 0x0000_0000, sh);
            out = blend_px(out, 0x0011_1418, ol);
            if fl > 0 {
                out = blend_px(out, 0x00FF_FFFF, fl);
            }
            if sink.put_pixel(px as i32, py as i32, out).is_ok() {
                n += 1;
            }
        }
    }
    n
}

/// Draw ASCII text at pixel (x,y) with the 5×7 glyph font
/// (advance 6px/char), clipped by the sink bounds. Non-ASCII bytes
/// render as the fallback box glyph. Returns pixels written.
///
/// Horizontal runs of set bits within each glyph row are batched
/// into single-row [`PixelSink::fill_rect_fast`] calls. Run spans
/// are clipped in i64 to `[0, info.width) × [0, info.height)`
/// (rows outside the framebuffer paint nothing) and the return
/// count adds `fill_rect_fast`'s result, so the count is exactly
/// the pixels actually written inside the framebuffer — the same
/// pixels and count as the former per-pixel `put_pixel` loop.
pub fn draw_text<S: PixelSink>(sink: &mut S, x: i32, y: i32, text: &str, fg: u32) -> u32 {
    let info_w = sink.info().width as i64;
    let info_h = sink.info().height as i64;
    let mut n = 0u32;
    let mut cx = x;
    for &b in text.as_bytes() {
        let g = glyph(b);
        for (row, bits) in g.iter().enumerate() {
            let py = y as i64 + row as i64;
            if py < 0 || py >= info_h {
                continue;
            }
            // Coalesce contiguous set bits in this glyph row into
            // runs [run_start, col) and flush each as one row fill.
            let mut run_start: Option<u32> = None;
            for col in 0..=5u32 {
                let set = col < 5 && (bits & (0x10 >> col)) != 0;
                if set {
                    if run_start.is_none() {
                        run_start = Some(col);
                    }
                } else if let Some(start) = run_start.take() {
                    let sx = (cx as i64 + start as i64).max(0);
                    let ex = (cx as i64 + col as i64).min(info_w);
                    if ex > sx {
                        n += sink.fill_rect_fast(sx as i32, py as i32, (ex - sx) as i32, 1, fg);
                    }
                }
            }
        }
        cx += 6;
    }
    n
}

// --- 5×7 font (rows top→bottom, bit4 = leftmost pixel) ---
// Subset: A-Z, a-z(alias upper), 0-9, space and common punctuation.
const fn glyph(c: u8) -> [u8; 7] {
    let c = c.to_ascii_uppercase();
    match c {
        b'A' => [0x0E, 0x11, 0x11, 0x1F, 0x11, 0x11, 0x11],
        b'B' => [0x1E, 0x11, 0x11, 0x1E, 0x11, 0x11, 0x1E],
        b'C' => [0x0E, 0x11, 0x10, 0x10, 0x10, 0x11, 0x0E],
        b'D' => [0x1C, 0x12, 0x11, 0x11, 0x11, 0x12, 0x1C],
        b'E' => [0x1F, 0x10, 0x10, 0x1E, 0x10, 0x10, 0x1F],
        b'F' => [0x1F, 0x10, 0x10, 0x1E, 0x10, 0x10, 0x10],
        b'G' => [0x0E, 0x11, 0x10, 0x17, 0x11, 0x11, 0x0F],
        b'H' => [0x11, 0x11, 0x11, 0x1F, 0x11, 0x11, 0x11],
        b'I' => [0x0E, 0x04, 0x04, 0x04, 0x04, 0x04, 0x0E],
        b'J' => [0x07, 0x02, 0x02, 0x02, 0x02, 0x12, 0x0C],
        b'K' => [0x11, 0x12, 0x14, 0x18, 0x14, 0x12, 0x11],
        b'L' => [0x10, 0x10, 0x10, 0x10, 0x10, 0x10, 0x1F],
        b'M' => [0x11, 0x1B, 0x15, 0x15, 0x11, 0x11, 0x11],
        b'N' => [0x11, 0x19, 0x15, 0x13, 0x11, 0x11, 0x11],
        b'O' => [0x0E, 0x11, 0x11, 0x11, 0x11, 0x11, 0x0E],
        b'P' => [0x1E, 0x11, 0x11, 0x1E, 0x10, 0x10, 0x10],
        b'Q' => [0x0E, 0x11, 0x11, 0x11, 0x15, 0x12, 0x0D],
        b'R' => [0x1E, 0x11, 0x11, 0x1E, 0x14, 0x12, 0x11],
        b'S' => [0x0F, 0x10, 0x10, 0x0E, 0x01, 0x01, 0x1E],
        b'T' => [0x1F, 0x04, 0x04, 0x04, 0x04, 0x04, 0x04],
        b'U' => [0x11, 0x11, 0x11, 0x11, 0x11, 0x11, 0x0E],
        b'V' => [0x11, 0x11, 0x11, 0x11, 0x11, 0x0A, 0x04],
        b'W' => [0x11, 0x11, 0x11, 0x15, 0x15, 0x1B, 0x11],
        b'X' => [0x11, 0x0A, 0x04, 0x04, 0x04, 0x0A, 0x11],
        b'Y' => [0x11, 0x0A, 0x04, 0x04, 0x04, 0x04, 0x04],
        b'Z' => [0x1F, 0x01, 0x02, 0x04, 0x08, 0x10, 0x1F],
        b'0' => [0x0E, 0x11, 0x13, 0x15, 0x19, 0x11, 0x0E],
        b'1' => [0x04, 0x0C, 0x04, 0x04, 0x04, 0x04, 0x0E],
        b'2' => [0x0E, 0x11, 0x01, 0x02, 0x04, 0x08, 0x1F],
        b'3' => [0x0E, 0x11, 0x01, 0x06, 0x01, 0x11, 0x0E],
        b'4' => [0x02, 0x06, 0x0A, 0x12, 0x1F, 0x02, 0x02],
        b'5' => [0x1F, 0x10, 0x1E, 0x01, 0x01, 0x11, 0x0E],
        b'6' => [0x06, 0x08, 0x10, 0x1E, 0x11, 0x11, 0x0E],
        b'7' => [0x1F, 0x01, 0x02, 0x04, 0x08, 0x08, 0x08],
        b'8' => [0x0E, 0x11, 0x11, 0x0E, 0x11, 0x11, 0x0E],
        b'9' => [0x0E, 0x11, 0x11, 0x0F, 0x01, 0x02, 0x0C],
        b' ' => [0, 0, 0, 0, 0, 0, 0],
        b'.' => [0, 0, 0, 0, 0, 0x0C, 0x0C],
        b',' => [0, 0, 0, 0, 0x0C, 0x04, 0x08],
        b':' => [0, 0x0C, 0x0C, 0, 0x0C, 0x0C, 0],
        b'-' => [0, 0, 0, 0x1F, 0, 0, 0],
        b'_' => [0, 0, 0, 0, 0, 0, 0x1F],
        b'/' => [0x01, 0x01, 0x02, 0x04, 0x08, 0x10, 0x10],
        b'\\' => [0x10, 0x10, 0x08, 0x04, 0x02, 0x01, 0x01],
        b'(' => [0x02, 0x04, 0x08, 0x08, 0x08, 0x04, 0x02],
        b')' => [0x08, 0x04, 0x02, 0x02, 0x02, 0x04, 0x08],
        b'=' => [0, 0, 0x1F, 0, 0x1F, 0, 0],
        b'+' => [0, 0x04, 0x04, 0x1F, 0x04, 0x04, 0],
        b'!' => [0x04, 0x04, 0x04, 0x04, 0x04, 0, 0x04],
        b'?' => [0x0E, 0x11, 0x01, 0x02, 0x04, 0x00, 0x04],
        b'>' => [0x10, 0x08, 0x04, 0x02, 0x04, 0x08, 0x10],
        b'<' => [0x02, 0x04, 0x08, 0x10, 0x08, 0x04, 0x02],
        _ => [0x1F, 0x11, 0x11, 0x11, 0x11, 0x11, 0x1F], // boxed fallback
    }
}

/// Text console over a pixel sink (cell 8×16 px: 5×7 glyph + padding).
pub struct Console {
    pub cols: u32,
    pub rows: u32,
    pub cursor_x: u32,
    pub cursor_y: u32,
    pub fg: u32,
    pub bg: u32,
    cells: [u8; 80 * 25],
    cell_count: usize,
}

impl Console {
    pub fn new(info: &FramebufferInfo) -> Self {
        let cols = (info.width / 8).min(80);
        let rows = (info.height / 16).min(25);
        Self {
            cols: cols.max(1),
            rows: rows.max(1),
            cursor_x: 0,
            cursor_y: 0,
            fg: 0x00FF_FFFF,
            bg: 0x0000_0000,
            cells: [b' '; 80 * 25],
            cell_count: (cols.max(1) * rows.max(1)) as usize,
        }
    }

    fn draw_cell<S: PixelSink>(&self, sink: &mut S, cx: u32, cy: u32, ch: u8) {
        let x0 = (cx * 8) as i32;
        let y0 = (cy * 16) as i32;
        fill_rect(sink, x0, y0, 8, 16, self.bg);
        let g = glyph(ch);
        for (row, bits) in g.iter().enumerate() {
            for col in 0..5u32 {
                if bits & (0x10 >> col) != 0 {
                    let _ = sink.put_pixel(x0 + 1 + col as i32, y0 + 4 + row as i32, self.fg);
                }
            }
        }
    }

    fn scroll_up<S: PixelSink>(&mut self, sink: &mut S) {
        let cols = self.cols as usize;
        self.cells.copy_within(cols..self.cell_count, 0);
        for i in (self.cell_count - cols)..self.cell_count {
            self.cells[i] = b' ';
        }
        for cy in 0..self.rows {
            for cx in 0..self.cols {
                let ch = self.cells[(cy * self.cols + cx) as usize];
                self.draw_cell(sink, cx, cy, ch);
            }
        }
    }

    pub fn put_char<S: PixelSink>(&mut self, sink: &mut S, ch: u8) {
        match ch {
            b'\n' => {
                self.cursor_x = 0;
                self.cursor_y += 1;
            }
            b'\r' => self.cursor_x = 0,
            _ => {
                if self.cursor_x >= self.cols {
                    self.cursor_x = 0;
                    self.cursor_y += 1;
                }
                let idx = (self.cursor_y * self.cols + self.cursor_x) as usize;
                if idx < self.cell_count {
                    self.cells[idx] = ch;
                    self.draw_cell(sink, self.cursor_x, self.cursor_y, ch);
                }
                self.cursor_x += 1;
            }
        }
        if self.cursor_y >= self.rows {
            self.cursor_y = self.rows - 1;
            self.scroll_up(sink);
        }
    }

    pub fn write_str<S: PixelSink>(&mut self, sink: &mut S, text: &str) {
        for &b in text.as_bytes() {
            // Non-ASCII bytes render as the fallback box glyph.
            self.put_char(sink, if b.is_ascii() { b } else { b'?' });
        }
    }

    pub fn clear<S: PixelSink>(&mut self, sink: &mut S) {
        for c in self.cells.iter_mut() {
            *c = b' ';
        }
        self.cursor_x = 0;
        self.cursor_y = 0;
        fill_rect(
            sink,
            0,
            0,
            sink.info().width as i32,
            sink.info().height as i32,
            self.bg,
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::vec::Vec;

    struct TestSink {
        info: FramebufferInfo,
        mem: Vec<u8>,
    }
    impl TestSink {
        fn new(w: u32, h: u32) -> Self {
            let info = FramebufferInfo::new(0x1000, w, h, w * 4, 32, 1).unwrap();
            let mut mem = Vec::new();
            mem.resize((w * h * 4) as usize, 0xEE);
            Self { info, mem }
        }
        fn pixel(&self, x: u32, y: u32) -> u32 {
            let o = self.info.offset(x, y);
            u32::from_le_bytes(self.mem[o..o + 4].try_into().unwrap())
        }
    }
    impl PixelSink for TestSink {
        fn put_pixel(&mut self, x: i32, y: i32, c: u32) -> KernelResult<()> {
            if self.info.contains(x, y) {
                let o = self.info.offset(x as u32, y as u32);
                self.mem[o..o + 4].copy_from_slice(&c.to_le_bytes());
            }
            Ok(())
        }
        fn info(&self) -> &FramebufferInfo {
            &self.info
        }
        fn get_pixel(&self, x: i32, y: i32) -> Option<u32> {
            if !self.info.contains(x, y) {
                return None;
            }
            let o = self.info.offset(x as u32, y as u32);
            Some(u32::from_le_bytes(self.mem[o..o + 4].try_into().ok()?))
        }
    }

    #[test]
    fn geometry_validation() {
        assert!(FramebufferInfo::new(0x1000, 800, 600, 3200, 32, 1).is_ok());
        assert!(FramebufferInfo::new(0, 800, 600, 3200, 32, 1).is_err());
        assert!(FramebufferInfo::new(0x1000, 800, 600, 3196, 32, 1).is_err()); // pitch < w*4
        assert!(FramebufferInfo::new(0x1000, 800, 600, 3202, 32, 1).is_err()); // pitch %4
        assert!(FramebufferInfo::new(0x1000, 800, 600, 3200, 24, 1).is_err()); // bpp
        assert!(FramebufferInfo::new(0x1000, u32::MAX, 600, 3200, 32, 1).is_err());
        // overflow
    }

    #[test]
    fn fill_rect_clips_and_counts() {
        let mut s = TestSink::new(16, 16);
        let n = fill_rect(&mut s, -4, -4, 8, 8, 0x00FF_0000);
        assert_eq!(n, 16); // only the 4×4 corner lands
        assert_eq!(s.pixel(0, 0), 0x00FF_0000);
        assert_eq!(s.pixel(15, 15), 0xEEEE_EEEE); // untouched (poison)
        let n = fill_rect(&mut s, 14, 14, 100, 100, 7);
        assert_eq!(n, 4);
        assert_eq!(fill_rect(&mut s, 0, 0, 0, 5, 1), 0);
        assert_eq!(fill_rect(&mut s, 0, 0, -3, 5, 1), 0);
    }

    #[test]
    fn blit_clips_and_bounds() {
        let mut s = TestSink::new(8, 8);
        let src = [1u32, 2, 3, 4, 5, 6];
        let n = blit_rect(&mut s, 6, 6, &src, 3, 2, 3);
        assert_eq!(n, 4); // only 2×2 corner visible
        assert_eq!(s.pixel(6, 6), 1);
        assert_eq!(s.pixel(7, 7), 5);
        // Truncated source stops at buffer end (no OOB read).
        let n = blit_rect(&mut s, 0, 0, &src[..2], 3, 3, 3);
        assert_eq!(n, 2);
    }

    #[test]
    fn console_writes_glyphs_and_wraps() {
        let mut s = TestSink::new(80, 64);
        let mut con = Console::new(s.info());
        con.write_str(&mut s, "AB");
        // 'A' top row (0x0E) at y=4: pixels x=2,3,4 set, x=1 clear(bg).
        assert_eq!(s.pixel(2, 4), con.fg);
        assert_eq!(s.pixel(3, 4), con.fg);
        assert_eq!(s.pixel(1, 4), con.bg);
        assert_eq!((con.cursor_x, con.cursor_y), (2, 0));
        con.write_str(&mut s, "\nC");
        assert_eq!((con.cursor_x, con.cursor_y), (1, 1));
        // Fill a full row + wrap + scroll path (12 cols at 80px/8).
        for _ in 0..200 {
            con.put_char(&mut s, b'x');
        }
        assert!(con.cursor_y < con.rows);
    }

    #[test]
    fn cursor_draws_and_clips() {
        // Background poison 0xEEEEEEEE (channels 0xEE): AA blends land
        // strictly between the poison and the layer colors.
        let mut s = TestSink::new(48, 48);
        let n = draw_cursor(&mut s, 2, 2);
        assert!(n > 200, "cursor AA footprint, got {n}");
        let chan = |p: u32| ((p >> 16) & 0xFF) as i32;
        // Deep interior (rel (2,8)) is exact white.
        assert_eq!(s.pixel(4, 10) & 0x00FF_FFFF, 0x00FF_FFFF);
        // Tip pixel (rel (0,0)) sits on the thin wedge edge: bright
        // blend (fill coverage partial over the dark outline).
        assert!(
            chan(s.pixel(2, 2)) > 0x90,
            "tip bright: {:#x}",
            s.pixel(2, 2)
        );
        // 1px left of the left edge (rel (-1,2)): partial outline
        // blend — darker than the poison, far from pure black.
        let left = chan(s.pixel(1, 4));
        assert!(left < 0xEE && left > 0x60, "outline feather: {left:#x}");
        // Below-right of the tail (rel (14,27)): only the soft shadow
        // lands — darkened vs poison, nowhere near outline-black.
        let sh = chan(s.pixel(16, 29));
        assert!(sh < 0xEE && sh > 0x60, "shadow feather: {sh:#x}");
        // Untouched corner of the sink stays poison.
        assert_eq!(s.pixel(47, 47), 0xEEEE_EEEE);
        // At the sink corner only part lands (clipped, never OOB).
        let n2 = draw_cursor(&mut s, 47, 47);
        assert!((2..=4).contains(&n2), "corner count {n2}");
        assert!(chan(s.pixel(47, 47)) > 0x90, "corner tip bright");
    }

    #[test]
    fn copy_damage_copies_only_clamped_rect() {
        // Pitch wider than width*4 (stride padding must be skipped).
        let info = FramebufferInfo {
            base: 0x1000,
            width: 8,
            height: 4,
            pitch_bytes: 40,
            bpp: 32,
            pixel_format: 1,
        };
        let total = info.total_bytes() as usize;
        assert_eq!(total, 160);
        let mut src = [0u8; 160];
        for (i, b) in src.iter_mut().enumerate() {
            *b = (i % 251) as u8;
        }
        let mut dst = [0xEEu8; 160];
        let n = copy_damage_to_framebuffer(
            &mut dst,
            &src,
            &info,
            crate::gdi::ClipRect {
                x: 2,
                y: 1,
                w: 3,
                h: 2,
            },
        );
        assert_eq!(n, 6);
        for row in 0..4usize {
            for x in 0..8usize {
                let off = row * 40 + x * 4;
                let copied = (1..3).contains(&row) && (2..5).contains(&x);
                if copied {
                    assert_eq!(&dst[off..off + 4], &src[off..off + 4]);
                } else {
                    assert_eq!(&dst[off..off + 4], &[0xEE; 4]);
                }
            }
        }
        // Negative/overflowing rect clamps to the framebuffer.
        let n2 = copy_damage_to_framebuffer(
            &mut dst,
            &src,
            &info,
            crate::gdi::ClipRect {
                x: -4,
                y: -2,
                w: 100,
                h: 100,
            },
        );
        assert_eq!(n2, 32);
        // Visible pixels copied; stride padding stays poisoned.
        for row in 0..4usize {
            assert_eq!(&dst[row * 40..row * 40 + 32], &src[row * 40..row * 40 + 32]);
            assert_eq!(&dst[row * 40 + 32..row * 40 + 40], &[0xEE; 8]);
        }
        // Undersized buffers: copies nothing, no panic.
        let mut tiny = [0xAAu8; 8];
        assert_eq!(
            copy_damage_to_framebuffer(&mut tiny, &src, &info, crate::gdi::ClipRect::full(8, 4)),
            0
        );
        assert_eq!(&tiny, &[0xAA; 8]);
    }

    #[test]
    fn draw_text_glyphs_and_clipping() {
        let mut s = TestSink::new(32, 16);
        // 'A' top row 0x0E → pixels x=1,2,3 at y=0.
        let n = draw_text(&mut s, 0, 0, "A", 0xABCD);
        assert!(n > 0);
        assert_eq!(s.pixel(1, 0), 0xABCD);
        assert_eq!(s.pixel(0, 0), 0xEEEE_EEEE);
        // Advance: second char starts at x=6.
        let mut s2 = TestSink::new(32, 16);
        draw_text(&mut s2, 0, 0, "AA", 0x1234);
        assert_eq!(s2.pixel(7, 0), 0x1234);
        // Clipped at right edge: no panic, partial count.
        let n3 = draw_text(&mut s2, 30, 0, "AAAA", 0x7777);
        assert!(n3 < 40);
    }

    #[test]
    fn window_frame_draws_border_title_client() {
        let mut s = TestSink::new(64, 48);
        let f = WindowFrame {
            x: 4,
            y: 3,
            w: 40,
            h: 44,
            border: 0x1111_1111,
            title_bar: 0x2222_2222,
            client: 0x3333_3333,
            title_fg: 0x4444_4444,
        };
        let n = draw_window_frame(&mut s, &f, "AB");
        assert!(n > 40 * 44 / 2);
        // Rounded-corner circular cut (radius 8): coverage-0 pixels
        // (extreme corners, (1,1) inner-pinstripe corner) stay
        // poison; the 1px arc band paints coverage-proportional
        // shades (cov64: shade(border,-33)=0x0B; cov160: -16%=0x0E;
        // cov224: -5%=0x10); cov256/outside box is exact.
        assert_eq!(s.pixel(4, 3), 0xEEEE_EEEE);
        assert_eq!(s.pixel(43, 46), 0xEEEE_EEEE);
        assert_eq!(s.pixel(5, 4), 0xEEEE_EEEE);
        // Cov0 cut; partial cov is the shaded band; cov256 (or
        // outside the 8x8 box) is exact. Bottom edge is y=46.
        assert_eq!(s.pixel(7, 3), 0xEEEE_EEEE); // top border, dx=3,dy=0 cov0: AA band
        assert_eq!(s.pixel(43, 43), 0xEEEE_EEEE); // right border, dr=0,db=3 cov0: AA band
        assert_eq!(s.pixel(6, 4), 0xEEEE_EEEE); // inner pinstripe, dx=2,dy=1 cov0: AA band
        assert_eq!(s.pixel(8, 3), 0x000B0B0B); // top border, dx=4,dy=0 cov64: AA band
        assert_eq!(s.pixel(9, 3), 0x000E0E0E); // top border, dx=5,dy=0 cov160: AA band
        assert_eq!(s.pixel(11, 3), 0x1111_1111); // top border, dx=7,dy=0 cov256: AA band
        assert_eq!(s.pixel(10, 3), 0x00101010); // top border, dx=6,dy=0 cov224: AA band
        assert_eq!(s.pixel(12, 3), 0x1111_1111); // top border, dx=8: outside 8x8 box: exact
        assert_eq!(s.pixel(16, 3), 0x1111_1111); // top border, dx=12: outside box: exact
        assert_eq!(s.pixel(43, 42), 0x000B0B0B); // right border, dr=0,db=4 cov64: AA band
        assert_eq!(s.pixel(43, 41), 0x000E0E0E); // right border, dr=0,db=5 cov160: AA band
        assert_eq!(s.pixel(43, 39), 0x1111_1111); // right border, dr=0,db=7 cov256: AA band
        assert_eq!(s.pixel(43, 40), 0x00101010); // right border, dr=0,db=6 cov224: AA band
        assert_eq!(s.pixel(43, 34), 0x1111_1111); // right border, dr=0,db=12: outside box: exact
        assert_eq!(s.pixel(20, 5), 0x0049_4949); // gradient light strip (+18%) at f.y+2
        assert_eq!(s.pixel(30, 10), 0x2222_2222); // title bar interior (clear of glyphs)
        assert_eq!(s.pixel(20, 42), 0x3333_3333); // client interior (36px title ends y=38)
        assert_eq!(s.pixel(0, 0), 0xEEEE_EEEE); // outside untouched
                                                // 'A' glyph (0x0E top row) at title origin (x+6=10, y+14=17):
                                                // dy=14 is outside the 8x8 TL box, so glyphs paint exact.
        assert_eq!(s.pixel(11, 17), 0x4444_4444); // dx=7,dy=14: exact glyph
        assert_eq!(s.pixel(13, 17), 0x4444_4444); // dx=9,dy=14: exact glyph
        assert_eq!(s.pixel(10, 17), 0x2222_2222); // title bar exact (outside corner box)
    }

    #[test]
    fn window_frame_draws_title_buttons() {
        let mut s = TestSink::new(220, 64);
        let f = WindowFrame {
            x: 10,
            y: 8,
            w: 180,
            h: 48,
            border: 0x00FF_FFFF,
            title_bar: 0x0020_40A0,
            client: 0x0033_3333,
            title_fg: 0x00FF_FFFF,
        };
        draw_window_frame(&mut s, &f, "T");
        // Three buttons: close_x = x+w-4-44 (right-48), then
        // max_x = close_x-6-44 (right-98), min_x = max_x-6-44
        // (right-148). Buttons are 44x12 at y+TITLE_BUTTON_Y
        // (y=20..31 here, by=20).
        let close_x = (10 + 180 - TITLE_BUTTON_EDGE - TITLE_BUTTON_W) as u32;
        let max_x = close_x - (TITLE_BUTTON_GAP + TITLE_BUTTON_W) as u32;
        let min_x = max_x - (TITLE_BUTTON_GAP + TITLE_BUTTON_W) as u32;
        assert_eq!(close_x, 142);
        assert_eq!(max_x, 92);
        assert_eq!(min_x, 42);
        assert_ne!(
            s.pixel(close_x + 1, (8 + TITLE_BUTTON_Y + 1) as u32),
            0x00FF_FFFF
        );
        // Close X glyph: diagonals of the 10x6 box
        // (bx+17, by+3)..=(bx+26, by+8), by = 20 here, so box
        // (bx+17,23)..=(bx+26,28); i in 0..10, dy=(i*5+4)/9.
        assert_eq!(s.pixel(close_x + 21, 25), 0x00FF_FFFF); // X center (i=4 main: bx+21,by+5)
        assert_eq!(s.pixel(close_x + 17, 23), 0x00FF_FFFF); // X top-left corner (bx+17,by+3)
        assert_eq!(s.pixel(close_x + 18, 24), 0x00FF_FFFF); // X top-left arm (i=1 main: bx+18,by+4)
        assert_eq!(s.pixel(close_x + 26, 23), 0x00FF_FFFF); // X top-right corner (i=9 counter: bx+26,by+3)
        assert_eq!(s.pixel(close_x + 17, 28), 0x00FF_FFFF); // X bottom-left corner (bx+17,by+8)
        assert_eq!(s.pixel(close_x + 26, 28), 0x00FF_FFFF); // X bottom-right corner (bx+26,by+8)
        assert_eq!(s.pixel(close_x + 18, 23), 0x0018_3078); // off-diagonal top row: button fill
                                                            // Maximize glyph: centered 10x7 rectangular outline in
                                                            // title_fg — bx+17..=bx+26, by+2..=by+8 (by = 20).
        assert_eq!(s.pixel(max_x + 17, 22), 0x00FF_FFFF); // top-left corner
        assert_eq!(s.pixel(max_x + 21, 22), 0x00FF_FFFF); // top edge middle
        assert_eq!(s.pixel(max_x + 26, 22), 0x00FF_FFFF); // top-right corner
        assert_eq!(s.pixel(max_x + 17, 25), 0x00FF_FFFF); // left edge middle
        assert_eq!(s.pixel(max_x + 26, 25), 0x00FF_FFFF); // right edge middle
        assert_eq!(s.pixel(max_x + 21, 28), 0x00FF_FFFF); // bottom edge middle
        assert_eq!(s.pixel(max_x + 17, 28), 0x00FF_FFFF); // bottom-left corner
        assert_eq!(s.pixel(max_x + 26, 28), 0x00FF_FFFF); // bottom-right corner
                                                          // Outline interior/exterior stay button fill shade(-25%).
        assert_eq!(s.pixel(max_x + 21, 25), 0x0018_3078); // interior
        assert_eq!(s.pixel(max_x + 16, 22), 0x0018_3078); // just left of outline
        assert_eq!(s.pixel(max_x + 15, 22), 0x0018_3078); // just left of outline
        assert_eq!(s.pixel(max_x + 21, 21), 0x0018_3078); // just above outline (by+1)
                                                          // Minimize button left of maximize: bar (bx+17, by+5)
                                                          // 10x2 => rows by+5..=by+6 = 25..=26, cols bx+17..=bx+26.
        assert_eq!(s.pixel(min_x + 21, 25), 0x00FF_FFFF); // bar top row
        assert_eq!(s.pixel(min_x + 21, 26), 0x00FF_FFFF); // bar bottom row
        assert_eq!(s.pixel(min_x + 17, 25), 0x00FF_FFFF); // bar left end
        assert_eq!(s.pixel(min_x + 26, 26), 0x00FF_FFFF); // bar right end
        assert_eq!(s.pixel(min_x + 21, 27), 0x0018_3078); // just below bar: button fill
        assert_eq!(s.pixel(min_x + 21, 24), 0x0018_3078); // just above bar: button fill
        assert_eq!(s.pixel(min_x + 21, 29), 0x0018_3078); // button fill shade(-25%) (by+9)
    }

    #[test]
    fn window_frame_title_buttons_fit_at_min_width() {
        // w == TITLE_BUTTONS_MIN_WIDTH (164): all three buttons
        // fit — min_x = x+164-148 = x+16, still right of the title
        // text origin (x+6) with its 4px gap.
        let mut s = TestSink::new(200, 64);
        let f = WindowFrame {
            x: 10,
            y: 8,
            w: TITLE_BUTTONS_MIN_WIDTH,
            h: 48,
            border: 0x00FF_FFFF,
            title_bar: 0x0020_40A0,
            client: 0x0033_3333,
            title_fg: 0x00FF_FFFF,
        };
        draw_window_frame(&mut s, &f, "T");
        let close_x = (10 + TITLE_BUTTONS_MIN_WIDTH - TITLE_BUTTON_EDGE - TITLE_BUTTON_W) as u32;
        let max_x = close_x - (TITLE_BUTTON_GAP + TITLE_BUTTON_W) as u32;
        let min_x = max_x - (TITLE_BUTTON_GAP + TITLE_BUTTON_W) as u32;
        assert_eq!(min_x, 10 + 16);
        // by = 8 + TITLE_BUTTON_Y = 20; glyphs at bx+17 offsets.
        assert_eq!(s.pixel(close_x + 21, 25), 0x00FF_FFFF); // close X center (i=4 main: bx+21,by+5)
        assert_eq!(s.pixel(close_x + 17, 23), 0x00FF_FFFF); // close X top-left (bx+17,by+3)
        assert_eq!(s.pixel(max_x + 21, 22), 0x00FF_FFFF); // maximize top edge (bx+17..=bx+26, by+2)
        assert_eq!(s.pixel(max_x + 17, 22), 0x00FF_FFFF); // maximize top-left corner
        assert_eq!(s.pixel(max_x + 16, 22), 0x0018_3078); // just left of maximize outline (fill)
        assert_eq!(s.pixel(max_x + 21, 25), 0x0018_3078); // maximize interior (fill)
        assert_eq!(s.pixel(min_x + 21, 25), 0x00FF_FFFF); // minimize bar top row (by+5)
        assert_eq!(s.pixel(min_x + 21, 26), 0x00FF_FFFF); // minimize bar bottom row (by+6)
        assert_eq!(s.pixel(min_x + 21, 27), 0x0018_3078); // just below minimize bar (fill)
                                                          // One pixel narrower (w=163): no buttons at all — the
                                                          // would-be maximize top-edge pixel keeps the title color.
        let mut narrow = TestSink::new(200, 64);
        let f_below = WindowFrame {
            w: TITLE_BUTTONS_MIN_WIDTH - 1,
            ..f
        };
        draw_window_frame(&mut narrow, &f_below, "");
        assert_ne!(narrow.pixel(max_x - 1 + 17, 22), 0x00FF_FFFF);
    }

    #[test]
    fn window_frame_clips_and_rejects_degenerate() {
        let mut s = TestSink::new(48, 48);
        let base = WindowFrame {
            x: -8,
            y: -4,
            w: 40,
            h: 48,
            border: 1,
            title_bar: 2,
            client: 3,
            title_fg: 4,
        };
        let n = draw_window_frame(&mut s, &base, "HELLO");
        assert!(n > 0);
        // Rounded-corner circular cut (radius 8): bottom-right
        // extreme corner (dr=0,db=0) and its (1,1) inner-pinstripe
        // neighbor (dr=1,db=1, cov0) are never painted. The arc
        // band shades by coverage: shade(client=3,-11) = 2 (cov192),
        // shade(inner=0,-16) = 0 for the (28,42) pinstripe probe.
        // Cov256 paints the exact color.
        // Frame right edge x=31, bottom edge y=43; 36px title ends
        // at y=31, so these probes are in the client area.
        assert_eq!(s.pixel(31, 43), 0xEEEE_EEEE);
        assert_eq!(s.pixel(30, 42), 0xEEEE_EEEE);
        assert_eq!(s.pixel(29, 41), 2); // dr=2,db=2 cov192: AA band shade(client,-11)=2
        assert_eq!(s.pixel(28, 42), 0); // dr=3,db=1 cov160: AA band shade(inner,-16)=0
        assert_eq!(s.pixel(28, 40), 3); // dr=3,db=3 cov256: exact client
        assert_eq!(s.pixel(25, 37), 3); // dr=6,db=6 cov256: exact client
        assert_eq!(s.pixel(31, 47), 0xEEEE_EEEE); // outside frame untouched
        let tiny = WindowFrame { w: 8, ..base };
        assert_eq!(draw_window_frame(&mut s, &tiny, "X"), 0);
        let flat = WindowFrame {
            h: WINDOW_TITLE_H + 4,
            ..base
        };
        assert_eq!(draw_window_frame(&mut s, &flat, "X"), 0);
    }

    #[test]
    fn fill_rect_gop_matches_fill_rect() {
        // Tight pitch (pitch == width*4): byte-for-byte identical to
        // the generic per-pixel fill_rect, same counts, including
        // negative coordinates and i32-overflowing sizes.
        let cases: [(i32, i32, i32, i32); 11] = [
            (2, 3, 5, 4),
            (-4, -4, 8, 8),
            (-3, -2, 6, 5),
            (-100, -100, 101, 101),
            (14, 14, 100, 100),
            (8, 8, i32::MAX, i32::MAX),
            (0, 0, 0, 5),
            (0, 0, -3, 5),
            (16, 0, 4, 4),
            (0, 16, 4, 4),
            (i32::MAX - 4, 2, 100, 3),
        ];
        for (x, y, w, h) in cases {
            let mut expected = TestSink::new(16, 16);
            let n_expected = fill_rect(&mut expected, x, y, w, h, 0x0012_3456);
            let info = FramebufferInfo::new(0x1000, 16, 16, 64, 32, 1).unwrap();
            let mut buf = Vec::new();
            buf.resize((16 * 16 * 4) as usize, 0xEE);
            let mut sink = GopSink::new(info, &mut buf).unwrap();
            let n = fill_rect_gop(&mut sink, x, y, w, h, 0x0012_3456);
            assert_eq!(n, n_expected, "count for ({x},{y},{w},{h})");
            assert_eq!(
                sink.mem(),
                &expected.mem[..],
                "pixels for ({x},{y},{w},{h})"
            );
        }
    }

    #[test]
    fn fill_rect_gop_wider_pitch_preserves_padding() {
        // Pitch wider than width*4: pixel area matches fill_rect on
        // a tight-pitch sink; stride padding stays poison.
        let (w, h, pitch) = (10u32, 8u32, 48u32);
        let info = FramebufferInfo::new(0x1000, w, h, pitch, 32, 1).unwrap();
        let mut buf = Vec::new();
        buf.resize(info.total_bytes() as usize, 0xEE);
        let mut sink = GopSink::new(info, &mut buf).unwrap();
        let n = fill_rect_gop(&mut sink, -4, 2, 10, 4, 0x00AB_CDEF);
        assert_eq!(n, 24); // clipped to x=0..6, y=2..6
        let mut expected = TestSink::new(w, h);
        assert_eq!(fill_rect(&mut expected, -4, 2, 10, 4, 0x00AB_CDEF), 24);
        for yy in 0..h as usize {
            for byte in (w * 4) as usize..pitch as usize {
                assert_eq!(sink.mem()[yy * pitch as usize + byte], 0xEE);
            }
            for xx in 0..w as usize {
                let off = yy * pitch as usize + xx * 4;
                let got: [u8; 4] = sink.mem()[off..off + 4].try_into().unwrap();
                let exp_off = yy * (w * 4) as usize + xx * 4;
                assert_eq!(&got, &expected.mem[exp_off..exp_off + 4]);
            }
        }
        // Fully off-screen rect (incl. overflow-prone coords): no-op.
        assert_eq!(fill_rect_gop(&mut sink, i32::MAX - 2, -50, 100, 100, 1), 0);
        assert_eq!(fill_rect_gop(&mut sink, 0, 0, -1, 4, 1), 0);
    }

    #[test]
    fn window_frame_rounded_corners_cut_triangles() {
        let mut s = TestSink::new(64, 56);
        let f = WindowFrame {
            x: 4,
            y: 3,
            w: 40,
            h: 48,
            border: 0x1111_1111,
            title_bar: 0x2222_2222,
            client: 0x3333_3333,
            title_fg: 0x4444_4444,
        };
        draw_window_frame(&mut s, &f, "AB");
        let poison = 0xEEEE_EEEE;
        let border = 0x1111_1111;
        let inner = 0x000B_0B0B; // shade(border, -35%): 0x11*65/100 = 0x0B
                                 // Exact rule (radius 8, circular coverage256):
                                 // cov0 cut (poison); 0<cov<256 paints
                                 // shade(fill, -(1-cov)*45%) per channel
                                 // (cov64:-33%, cov160:-16%, cov192:-11%,
                                 // cov224:-5%); cov256/outside box exact.
                                 // Frame: right edge x=43, bottom edge y=50; 36px title ends
                                 // y=38, so the bottom 8x8 boxes (y=43..50) are client area.
        let gradient = 0x0049_4949;
        let title = 0x2222_2222;
        // Top-left (4,3): circular cut (coverage 0) in the 8x8 box:
        // (dx,dy) (0,0),(1,0),(2,0),(3,0),(0,1),(1,1),(2,1),(0,2),
        // (1,2),(0,3).
        for (x, y) in [
            (4, 3),
            (5, 3),
            (6, 3),
            (7, 3),
            (4, 4),
            (5, 4),
            (6, 4),
            (4, 5),
            (5, 5),
            (4, 6),
        ] {
            assert_eq!(s.pixel(x, y), poison, "TL cut ({x},{y})");
        }
        // AA band sums 3..=7: final covering fill, darkened by 10%.
        assert_eq!(s.pixel(7, 3), 0xEEEE_EEEE); // dx=3,dy=0 cov0: top border
        assert_eq!(s.pixel(8, 3), 0x000B0B0B); // dx=4,dy=0 cov64: top border
        assert_eq!(s.pixel(6, 4), 0xEEEE_EEEE); // dx=2,dy=1 cov0: inner top
        assert_eq!(s.pixel(7, 4), 0x00090909); // dx=3,dy=1 cov160: inner top
        assert_eq!(s.pixel(6, 5), 0x00404040); // dx=2,dy=2 cov192: gradient strip
        assert_eq!(s.pixel(4, 6), 0xEEEE_EEEE); // dx=0,dy=3 cov0: left border
        assert_eq!(s.pixel(4, 7), 0x000B0B0B); // dx=0,dy=4 cov64: left border
        assert_eq!(s.pixel(9, 3), 0x000E0E0E); // dx=5,dy=0 cov160: top border
        assert_eq!(s.pixel(10, 3), 0x00101010); // dx=6,dy=0 cov224: top border
        assert_eq!(s.pixel(11, 3), border); // dx=7,dy=0 cov256: top border
        assert_eq!(s.pixel(4, 8), 0x000E0E0E); // dx=0,dy=5 cov160: left border
        assert_eq!(s.pixel(4, 9), 0x00101010); // dx=0,dy=6 cov224: left border
        assert_eq!(s.pixel(4, 10), border); // dx=0,dy=7 cov256: left border
        assert_eq!(s.pixel(9, 4), inner); // dx=5,dy=1 cov256: inner top
        assert_eq!(s.pixel(5, 7), inner); // dx=1,dy=4 cov256: inner left
        assert_eq!(s.pixel(5, 9), inner); // dx=1,dy=6 cov256: inner left
        assert_eq!(s.pixel(8, 5), gradient); // dx=4,dy=2 cov256: gradient strip
        assert_eq!(s.pixel(7, 6), gradient); // dx=3,dy=3 cov256: gradient strip
        assert_eq!(s.pixel(9, 5), gradient); // dx=5,dy=2 cov256: gradient strip
        assert_eq!(s.pixel(6, 7), title); // dx=2,dy=4 cov256: title bar
        assert_eq!(s.pixel(7, 7), title); // dx=3,dy=4 cov256: title bar
                                          // Sum >= 8 (inside box) or outside the 8x8 box: exact colors.
        assert_eq!(s.pixel(12, 3), border); // dx=8,dy=0: top border (outside box)
        assert_eq!(s.pixel(4, 11), border); // dx=0,dy=8: left border (outside box)
        assert_eq!(s.pixel(11, 4), inner); // dx=7,dy=1 cov256: exact inner top (inside box)
        assert_eq!(s.pixel(11, 5), gradient); // dx=7,dy=2 cov256: exact gradient (inside box)
        assert_eq!(s.pixel(11, 7), title); // dx=7,dy=4 cov256: exact title (inside box)
                                           // Top-right (43,3): circular cut (coverage 0) — the 10
                                           // (dr,dy) pairs listed at TL, mirrored.
        for (x, y) in [
            (43, 3),
            (42, 3),
            (41, 3),
            (40, 3),
            (43, 4),
            (42, 4),
            (41, 4),
            (43, 5),
            (42, 5),
            (43, 6),
        ] {
            assert_eq!(s.pixel(x, y), poison, "TR cut ({x},{y})");
        }
        assert_eq!(s.pixel(40, 3), 0xEEEE_EEEE); // dr=3,dy=0 cov0: top border AA
        assert_eq!(s.pixel(39, 3), 0x000B0B0B); // dr=4,dy=0 cov64: top border AA
        assert_eq!(s.pixel(41, 4), 0xEEEE_EEEE); // dr=2,dy=1 cov0: inner top AA
        assert_eq!(s.pixel(40, 4), 0x00090909); // dr=3,dy=1 cov160: inner top AA
        assert_eq!(s.pixel(41, 5), 0x00404040); // dr=2,dy=2 cov192: gradient AA
        assert_eq!(s.pixel(43, 6), 0xEEEE_EEEE); // dr=0,dy=3 cov0: right border AA
        assert_eq!(s.pixel(43, 7), 0x000B0B0B); // dr=0,dy=4 cov64: right border AA
        assert_eq!(s.pixel(38, 3), 0x000E0E0E); // dr=5,dy=0 cov160: top border AA
        assert_eq!(s.pixel(37, 3), 0x00101010); // dr=6,dy=0 cov224: top border AA
        assert_eq!(s.pixel(36, 3), border); // dr=7,dy=0 cov256: top border AA
        assert_eq!(s.pixel(43, 8), 0x000E0E0E); // dr=0,dy=5 cov160: right border AA
        assert_eq!(s.pixel(43, 9), 0x00101010); // dr=0,dy=6 cov224: right border AA
        assert_eq!(s.pixel(43, 10), border); // dr=0,dy=7 cov256: right border AA
        assert_eq!(s.pixel(38, 4), inner); // dr=5,dy=1 cov256: inner top AA
        assert_eq!(s.pixel(42, 7), inner); // dr=1,dy=4 cov256: inner right AA
        assert_eq!(s.pixel(42, 9), inner); // dr=1,dy=6 cov256: inner right AA
        assert_eq!(s.pixel(39, 5), gradient); // dr=4,dy=2 cov256: gradient AA
        assert_eq!(s.pixel(40, 6), gradient); // dr=3,dy=3 cov256: gradient AA
        assert_eq!(s.pixel(38, 5), gradient); // dr=5,dy=2 cov256: gradient AA
        assert_eq!(s.pixel(41, 7), title); // dr=2,dy=4 cov256: title bar AA
        assert_eq!(s.pixel(40, 7), title); // dr=3,dy=4 cov256: title bar AA
        assert_eq!(s.pixel(35, 3), border); // dr=8,dy=0: exact top border (outside box)
        assert_eq!(s.pixel(43, 11), border); // dr=0,dy=8: exact right border (outside box)
        assert_eq!(s.pixel(36, 4), inner); // dr=7,dy=1 cov256: exact inner top (inside box)
        assert_eq!(s.pixel(36, 5), gradient); // dr=7,dy=2 cov256: exact gradient (inside box)
        assert_eq!(s.pixel(36, 7), title); // dr=7,dy=4 cov256: exact title (inside box)
                                           // Bottom-left (4,50): circular cut (coverage 0, mirrored set).
        for (x, y) in [
            (4, 50),
            (5, 50),
            (6, 50),
            (7, 50),
            (4, 49),
            (5, 49),
            (6, 49),
            (4, 48),
            (5, 48),
            (4, 47),
        ] {
            assert_eq!(s.pixel(x, y), poison, "BL cut ({x},{y})");
        }
        assert_eq!(s.pixel(7, 50), 0xEEEE_EEEE); // dx=3,db=0 cov0: bottom border AA
        assert_eq!(s.pixel(8, 50), 0x000B0B0B); // dx=4,db=0 cov64: bottom border AA
        assert_eq!(s.pixel(6, 49), 0xEEEE_EEEE); // dx=2,db=1 cov0: inner bottom AA
        assert_eq!(s.pixel(7, 49), 0x00090909); // dx=3,db=1 cov160: inner bottom AA
        assert_eq!(s.pixel(6, 48), 0x002D2D2D); // dx=2,db=2 cov192: client AA
        assert_eq!(s.pixel(4, 47), 0xEEEE_EEEE); // dx=0,db=3 cov0: left border AA
        assert_eq!(s.pixel(4, 46), 0x000B0B0B); // dx=0,db=4 cov64: left border AA
        assert_eq!(s.pixel(9, 50), 0x000E0E0E); // dx=5,db=0 cov160: bottom border AA
        assert_eq!(s.pixel(11, 50), border); // dx=7,db=0 cov256: bottom border AA
        assert_eq!(s.pixel(4, 45), 0x000E0E0E); // dx=0,db=5 cov160: left border AA
        assert_eq!(s.pixel(4, 44), 0x00101010); // dx=0,db=6 cov224: left border AA
        assert_eq!(s.pixel(4, 43), border); // dx=0,db=7 cov256: left border AA
        assert_eq!(s.pixel(9, 49), inner); // dx=5,db=1 cov256: inner bottom AA
        assert_eq!(s.pixel(5, 46), inner); // dx=1,db=4 cov256: inner left AA
        assert_eq!(s.pixel(5, 44), inner); // dx=1,db=6 cov256: inner left AA
        assert_eq!(s.pixel(8, 48), 0x3333_3333); // dx=4,db=2 cov256: client AA
        assert_eq!(s.pixel(7, 47), 0x3333_3333); // dx=3,db=3 cov256: client AA
        assert_eq!(s.pixel(6, 46), 0x3333_3333); // dx=2,db=4 cov256: client AA
        assert_eq!(s.pixel(9, 48), 0x3333_3333); // dx=5,db=2 cov256: client AA
        assert_eq!(s.pixel(12, 50), border); // dx=8,db=0: exact bottom border (outside box)
        assert_eq!(s.pixel(4, 42), border); // dx=0,db=8: exact left border (outside box)
        assert_eq!(s.pixel(11, 49), inner); // dx=7,db=1 cov256: exact inner bottom (inside box)
        assert_eq!(s.pixel(11, 48), 0x3333_3333); // dx=7,db=2 cov256: exact client (inside box)
        assert_eq!(s.pixel(11, 44), 0x3333_3333); // dx=7,db=6 cov256: exact client (inside box)
                                                  // Bottom-right (43,50): circular cut (coverage 0, mirrored set).
        for (x, y) in [
            (43, 50),
            (42, 50),
            (41, 50),
            (40, 50),
            (43, 49),
            (42, 49),
            (41, 49),
            (43, 48),
            (42, 48),
            (43, 47),
        ] {
            assert_eq!(s.pixel(x, y), poison, "BR cut ({x},{y})");
        }
        assert_eq!(s.pixel(40, 50), 0xEEEE_EEEE); // dr=3,db=0 cov0: bottom border AA
        assert_eq!(s.pixel(39, 50), 0x000B0B0B); // dr=4,db=0 cov64: bottom border AA
        assert_eq!(s.pixel(41, 49), 0xEEEE_EEEE); // dr=2,db=1 cov0: inner bottom AA
        assert_eq!(s.pixel(40, 49), 0x00090909); // dr=3,db=1 cov160: inner bottom AA
        assert_eq!(s.pixel(41, 48), 0x002D2D2D); // dr=2,db=2 cov192: client AA
        assert_eq!(s.pixel(43, 47), 0xEEEE_EEEE); // dr=0,db=3 cov0: right border AA
        assert_eq!(s.pixel(43, 46), 0x000B0B0B); // dr=0,db=4 cov64: right border AA
        assert_eq!(s.pixel(38, 50), 0x000E0E0E); // dr=5,db=0 cov160: bottom border AA
        assert_eq!(s.pixel(36, 50), border); // dr=7,db=0 cov256: bottom border AA
        assert_eq!(s.pixel(43, 45), 0x000E0E0E); // dr=0,db=5 cov160: right border AA
        assert_eq!(s.pixel(43, 44), 0x00101010); // dr=0,db=6 cov224: right border AA
        assert_eq!(s.pixel(43, 43), border); // dr=0,db=7 cov256: right border AA
        assert_eq!(s.pixel(38, 49), inner); // dr=5,db=1 cov256: inner bottom AA
        assert_eq!(s.pixel(42, 46), inner); // dr=1,db=4 cov256: inner right AA
        assert_eq!(s.pixel(42, 44), inner); // dr=1,db=6 cov256: inner right AA
        assert_eq!(s.pixel(39, 48), 0x3333_3333); // dr=4,db=2 cov256: client AA
        assert_eq!(s.pixel(40, 47), 0x3333_3333); // dr=3,db=3 cov256: client AA
        assert_eq!(s.pixel(41, 46), 0x3333_3333); // dr=2,db=4 cov256: client AA
        assert_eq!(s.pixel(38, 48), 0x3333_3333); // dr=5,db=2 cov256: client AA
        assert_eq!(s.pixel(35, 50), border); // dr=8,db=0: exact bottom border (outside box)
        assert_eq!(s.pixel(43, 42), border); // dr=0,db=8: exact right border (outside box)
        assert_eq!(s.pixel(36, 49), inner); // dr=7,db=1 cov256: exact inner bottom (inside box)
        assert_eq!(s.pixel(36, 48), 0x3333_3333); // dr=7,db=2 cov256: exact client (inside box)
        assert_eq!(s.pixel(36, 44), 0x3333_3333); // dr=7,db=6 cov256: exact client (inside box)
                                                  // Elsewhere unchanged: gradient strip, title/client interiors.
        assert_eq!(s.pixel(20, 5), 0x0049_4949);
        assert_eq!(s.pixel(30, 10), 0x2222_2222);
        assert_eq!(s.pixel(20, 44), 0x3333_3333);
    }

    #[test]
    fn window_frame_rounded_corners_agree_when_clipped_and_small() {
        let f = WindowFrame {
            x: 4,
            y: 3,
            w: 40,
            h: 48,
            border: 0x1111_1111,
            title_bar: 0x2222_2222,
            client: 0x3333_3333,
            title_fg: 0x4444_4444,
        };
        let mut full = TestSink::new(64, 56);
        draw_window_frame(&mut full, &f, "AB");
        // Clipped repaint covering the TL corner: inside the clip it
        // must match the full repaint pixel-for-pixel (the cut is
        // window-relative, not clip-relative); outside stays poison.
        // Clip height 28 contains the relocated title text (rows
        // y=f.y+14=17..23) plus its +1/+1 shadow (to y=24).
        let mut clipped = TestSink::new(64, 56);
        let clip = crate::gdi::ClipRect {
            x: 0,
            y: 0,
            w: 28,
            h: 28,
        };
        draw_window_frame_clipped(&mut clipped, &f, "AB", &clip);
        for yy in 0..56u32 {
            for xx in 0..64u32 {
                if xx < 28 && yy < 28 {
                    assert_eq!(clipped.pixel(xx, yy), full.pixel(xx, yy), "({xx},{yy})");
                } else {
                    assert_eq!(clipped.pixel(xx, yy), 0xEEEE_EEEE, "outside ({xx},{yy})");
                }
            }
        }
        assert_eq!(clipped.pixel(4, 3), 0xEEEE_EEEE); // TL extreme corner cut
                                                      // Radius 8: sums <3 are cut; band sums 3..=7 are AA-shaded
                                                      // border; sum >=8/outside box is exact. Clipped agrees here too.
        assert_eq!(clipped.pixel(7, 3), 0xEEEE_EEEE); // dx=3,dy=0 cov0: AA band
        assert_eq!(clipped.pixel(11, 3), 0x1111_1111); // dx=7,dy=0 cov256: AA band
        assert_eq!(clipped.pixel(11, 3), full.pixel(11, 3));
        assert_eq!(clipped.pixel(12, 3), 0x1111_1111); // dx=8: outside 8x8 box: exact
        assert_eq!(clipped.pixel(12, 3), full.pixel(12, 3));
        assert_eq!(clipped.pixel(11, 4), 0x000B_0B0B); // dx=7,dy=1 cov256: exact inner (inside box)
        assert_eq!(clipped.pixel(11, 4), full.pixel(11, 4));
        assert_eq!(clipped.pixel(16, 3), 0x1111_1111); // dx=12: outside box: exact
        assert_eq!(clipped.pixel(16, 3), full.pixel(16, 3));
        // BR corner clipped repaint must also agree with full:
        // clip covers the bottom-right 8x8 box (x=36..43,y=43..50)
        // plus margin.
        let mut clipped_br = TestSink::new(64, 56);
        let clip_br = crate::gdi::ClipRect {
            x: 32,
            y: 36,
            w: 16,
            h: 20,
        };
        draw_window_frame_clipped(&mut clipped_br, &f, "AB", &clip_br);
        for yy in 0..56u32 {
            for xx in 0..64u32 {
                if (32..48).contains(&xx) && (36..56).contains(&yy) {
                    assert_eq!(
                        clipped_br.pixel(xx, yy),
                        full.pixel(xx, yy),
                        "BR ({xx},{yy})"
                    );
                } else {
                    assert_eq!(
                        clipped_br.pixel(xx, yy),
                        0xEEEE_EEEE,
                        "BR outside ({xx},{yy})"
                    );
                }
            }
        }
        assert_eq!(clipped_br.pixel(43, 50), 0xEEEE_EEEE); // BR extreme cut
        assert_eq!(clipped_br.pixel(40, 50), 0xEEEE_EEEE); // dr=3,db=0 cov0: AA band
        assert_eq!(clipped_br.pixel(38, 50), 0x000E0E0E); // dr=5,db=0 cov160: AA band
        assert_eq!(clipped_br.pixel(36, 50), 0x1111_1111); // dr=7,db=0 cov256: AA band
        assert_eq!(clipped_br.pixel(35, 50), 0x1111_1111); // dr=8: outside box: exact border
        assert_eq!(clipped_br.pixel(36, 49), 0x000B_0B0B); // dr=7,db=1 cov256: exact inner
        assert_eq!(clipped_br.pixel(37, 44), 0x3333_3333); // dr=6,db=6 cov256: exact client

        // Abutting-boxes window (w=16 == 2*radius, h=TITLE_H+8):
        // with radius 8 the corner boxes abut horizontally and
        // the mid-edges/client still paint.
        let mut s = TestSink::new(32, 48);
        let small = WindowFrame {
            x: 2,
            y: 2,
            w: 16,
            h: WINDOW_TITLE_H + 8,
            border: 0x1111_1111,
            title_bar: 0x2222_2222,
            client: 0x3333_3333,
            title_fg: 0x4444_4444,
        };
        assert!(draw_window_frame(&mut s, &small, "A") > 0);
        let poison = 0xEEEE_EEEE;
        // Extreme corners: (2,2) TL, (17,2) TR, (2,45) BL, (17,45) BR.
        assert_eq!(s.pixel(2, 2), poison);
        assert_eq!(s.pixel(17, 2), poison);
        assert_eq!(s.pixel(2, 45), poison);
        assert_eq!(s.pixel(17, 45), poison);
        // Radius 8: offset sums <3 are cut; sum 3 is in the AA band
        // (shade(border,-10) = 0x000F0F0F), not exact border.
        assert_eq!(s.pixel(4, 2), poison); // dx=2,dy=0 cov0: cut
        assert_eq!(s.pixel(3, 3), poison); // dx=1,dy=1 cov0: cut
        assert_eq!(s.pixel(5, 2), 0xEEEE_EEEE); // dx=3,dy=0 cov0: AA band
        assert_eq!(s.pixel(2, 5), 0xEEEE_EEEE); // dx=0,dy=3 cov0: AA band
        assert_eq!(s.pixel(17, 42), 0xEEEE_EEEE); // dr=0,db=3 cov0: AA band
                                                  // w=16 == 2*radius, so the top row is entirely cut or in
                                                  // the AA band of one side or the other:
        assert_eq!(s.pixel(9, 2), 0x1111_1111); // dx=7,dy=0 cov256: AA border (left box)
        assert_eq!(s.pixel(10, 2), 0x1111_1111); // dr=7,dy=0 cov256: AA border (right box)
                                                 // Mid-edge (dy>=8 and db>=8) paints exact; client below
                                                 // title (8,40) has BL offset sum dx6+db5=11, also exact.
        assert_eq!(s.pixel(2, 14), 0x1111_1111); // left border, dy=12,db=31
        assert_eq!(s.pixel(8, 40), 0x3333_3333); // client below title, sum 11: exact
    }
}
