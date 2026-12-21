//! GDI drawing helpers over a [`PixelSink`] (M11): rectangles and
//! text with clip rects. All coordinates are i32 and clipped in i64
//! space; degenerate/overflowing geometry paints nothing (and
//! `text_out` additionally reports failure via `false`).

use crate::fb::{draw_text, fill_rect, Console, PixelSink};

/// A clip rectangle (x,y,w,h), w/h may be zero (empty).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ClipRect {
    pub x: i32,
    pub y: i32,
    pub w: i32,
    pub h: i32,
}

impl ClipRect {
    pub const fn full(info_w: u32, info_h: u32) -> Self {
        Self {
            x: 0,
            y: 0,
            w: info_w as i32,
            h: info_h as i32,
        }
    }

    /// Intersect two rects (i64 math; empty result has w/h ≤ 0).
    pub fn intersect(&self, other: &ClipRect) -> ClipRect {
        let x0 = (self.x as i64).max(other.x as i64);
        let y0 = (self.y as i64).max(other.y as i64);
        let x1 = (self.x as i64 + self.w as i64).min(other.x as i64 + other.w as i64);
        let y1 = (self.y as i64 + self.h as i64).min(other.y as i64 + other.h as i64);
        ClipRect {
            x: x0.clamp(i32::MIN as i64, i32::MAX as i64) as i32,
            y: y0.clamp(i32::MIN as i64, i32::MAX as i64) as i32,
            w: (x1 - x0).clamp(i32::MIN as i64, i32::MAX as i64) as i32,
            h: (y1 - y0).clamp(i32::MIN as i64, i32::MAX as i64) as i32,
        }
    }

    pub const fn is_empty(&self) -> bool {
        self.w <= 0 || self.h <= 0
    }
}

/// Fill `rect` (x1,y1)-(x2,y2) exclusive-extra-edge semantics like
/// Win32 Rectangle (right/bottom excluded from fill interior is
/// GDI's frame rule; our fill covers [x1,x2)×[y1,y2)) clipped to
/// `clip`. Returns pixels written.
pub fn fill_rect_clipped<S: PixelSink>(
    sink: &mut S,
    clip: &ClipRect,
    x1: i32,
    y1: i32,
    x2: i32,
    y2: i32,
    color: u32,
) -> u32 {
    let fb_clip = ClipRect::full(sink.info().width, sink.info().height);
    let effective = clip.intersect(&fb_clip);
    let rect = ClipRect {
        x: x1,
        y: y1,
        w: x2.wrapping_sub(x1),
        h: y2.wrapping_sub(y1),
    };
    let visible = rect.intersect(&effective);
    if visible.is_empty() {
        return 0;
    }
    fill_rect(sink, visible.x, visible.y, visible.w, visible.h, color)
}

/// `Rectangle` outline+fill (fill only in M11 v1 — outline is the
/// same fill inset by the frame loop in the caller; documented).
pub fn rectangle<S: PixelSink>(
    sink: &mut S,
    clip: &ClipRect,
    x1: i32,
    y1: i32,
    x2: i32,
    y2: i32,
    color: u32,
) -> u32 {
    fill_rect_clipped(sink, clip, x1, y1, x2, y2, color)
}

/// Draw text at (x,y) with the 5×7 glyph font (advance 6px/char,
/// exactly as [`crate::fb::draw_text`]), clipped to `clip` at
/// glyph granularity: a glyph is drawn only when its entire 5×7
/// box is fully inside `clip`; a partially-inside glyph is skipped
/// entirely (even its in-clip pixels). This delegates each drawn
/// glyph to `fb::draw_text`, which clips to the framebuffer only,
/// so no pixel outside the glyph box — hence none outside `clip` —
/// is ever written. Returns pixels written.
pub fn draw_text_clipped<S: PixelSink>(
    sink: &mut S,
    x: i32,
    y: i32,
    text: &str,
    fg: u32,
    clip: &ClipRect,
) -> u32 {
    if clip.is_empty() {
        return 0;
    }
    let clip_x0 = clip.x as i64;
    let clip_y0 = clip.y as i64;
    let clip_x1 = clip_x0 + clip.w as i64;
    let clip_y1 = clip_y0 + clip.h as i64;
    let gy0 = y as i64;
    let mut n = 0u32;
    let mut cx = x as i64;
    for &b in text.as_bytes() {
        if cx >= clip_x0
            && gy0 >= clip_y0
            && cx + 5 <= clip_x1
            && gy0 + 7 <= clip_y1
            && cx <= i32::MAX as i64
        {
            // Per-byte delegation, preserving fb::draw_text's
            // per-byte advance: ASCII bytes are valid one-byte
            // UTF-8; a byte >= 0x80 maps to DEL (0x7F), which
            // fb::glyph renders as the same fallback box.
            let buf = [b];
            let single = match core::str::from_utf8(&buf) {
                Ok(s) => s,
                Err(_) => "\u{7f}",
            };
            n += draw_text(sink, cx as i32, y, single, fg);
        }
        cx += 6;
    }
    n
}

/// Fill `r` ∩ each rect in `damage`, in order. `damage` is assumed
/// to be a disjoint union (e.g. window damage regions); overlapping
/// entries may double-fill the same pixels with the same color —
/// harmless visually, but they are counted twice in the return
/// value. Returns pixels written.
pub fn fill_rect_damage<S: PixelSink>(
    sink: &mut S,
    r: ClipRect,
    damage: &[ClipRect],
    color: u32,
) -> u32 {
    if r.is_empty() || damage.is_empty() {
        return 0;
    }
    let fb_clip = ClipRect::full(sink.info().width, sink.info().height);
    let base = r.intersect(&fb_clip);
    if base.is_empty() {
        return 0;
    }
    let mut n = 0u32;
    for d in damage {
        let visible = base.intersect(d);
        if !visible.is_empty() {
            n += fill_rect(sink, visible.x, visible.y, visible.w, visible.h, color);
        }
    }
    n
}

/// Local mirror of the (private) `fb::shade` helper: `pct > 0`
/// mixes toward white, `pct < 0` toward black (percent, clamped
/// to ±100), per `0x00RRGGBB` channel with truncating integer
/// division; the top byte is dropped. Duplicated deliberately
/// because `fb::shade` is private to `fb.rs` — keep the two in
/// sync if either changes.
fn shade(color: u32, pct: i32) -> u32 {
    let p = pct.clamp(-100, 100);
    let mix = |v: u32| -> u32 {
        if p >= 0 {
            v + (255 - v) * p as u32 / 100
        } else {
            v * (100 - (-p) as u32) / 100
        }
    };
    let r = mix((color >> 16) & 0xFF);
    let g = mix((color >> 8) & 0xFF);
    let b = mix(color & 0xFF);
    (r << 16) | (g << 8) | b
}

/// Circular corner coverage `(0..=256)` of `(px, py)` for rect
/// `r` at corner `radius`, or `None` when the pixel is in no
/// `radius × radius` corner box. Mirrors
/// `fb::window_corner_coverage256` (fixed radius 8, window
/// geometry) generalized to any `ClipRect` + radius: coverage
/// comes from the distance (1/8px) from the pixel centre to the
/// arc centre (inset `radius` px from the corner along both
/// axes) — 256 at ≥0.5px inside the arc, 0 at ≥0.5px outside,
/// linear in between. When boxes overlap (radius larger than
/// half the rect) the minimum (most cut) coverage wins.
#[inline]
fn rounded_corner_coverage256(r: &ClipRect, radius: i64, px: i32, py: i32) -> Option<i64> {
    let dx = px as i64 - r.x as i64;
    let dy = py as i64 - r.y as i64;
    let dr = r.x as i64 + r.w as i64 - 1 - px as i64;
    let db = r.y as i64 + r.h as i64 - 1 - py as i64;
    let mut best: Option<i64> = None;
    for (a, b) in [(dx, dy), (dr, dy), (dx, db), (dr, db)] {
        if a >= 0 && a < radius && b >= 0 && b < radius {
            let cx = radius * 8 - (a * 8 + 4);
            let cy = radius * 8 - (b * 8 + 4);
            let dist8 = isqrt_u128((cx * cx + cy * cy) as u128) as i64;
            let cov = ((radius * 8 + 4 - dist8) * 32).clamp(0, 256);
            best = Some(match best {
                Some(cur) => cur.min(cov),
                None => cov,
            });
        }
    }
    best
}

/// Fill `r` with rounded corners, clipped to `clip` (and to the
/// framebuffer). Exact coverage rule, generalizing the fixed
/// radius-8 window-corner rule in `fb.rs` to any `radius`: for
/// each pixel in `r ∩ clip ∩ fb`, let `cov` be the circular
/// corner coverage (see [`rounded_corner_coverage256`]), or none
/// when the pixel is in no corner box. Then:
///
/// * no corner box, or `cov == 256` — paint `color` exactly;
/// * `0 < cov < 256` — anti-alias band: paint
///   `shade(color, -(1-cov)·45%)` (coverage-proportional ramp;
///   local mirror of the private `fb::shade`; see [`shade`]);
/// * `cov == 0` — skip (never painted, not counted).
///
/// Corner geometry is derived from the original `r`, never from
/// the clipped visible rect, so clipped and full repaints agree
/// on corner pixels. `radius <= 0` is a plain clipped fill (the
/// same pixels and count as [`fill_rect_clipped`] over `r`).
/// Only `r ∩ clip ∩ fb` is iterated, and rows outside every
/// corner band are batch-filled via `fb::fill_rect`; only
/// corner-band rows go per-pixel. Returns pixels written
/// (skipped corner pixels are not counted).
pub fn fill_rounded_rect_clipped<S: PixelSink>(
    sink: &mut S,
    r: ClipRect,
    radius: i32,
    color: u32,
    clip: &ClipRect,
) -> u32 {
    if r.is_empty() {
        return 0;
    }
    let fb_clip = ClipRect::full(sink.info().width, sink.info().height);
    let visible = r.intersect(clip).intersect(&fb_clip);
    if visible.is_empty() {
        return 0;
    }
    if radius <= 0 {
        return fill_rect(sink, visible.x, visible.y, visible.w, visible.h, color);
    }
    let radius = radius as i64;
    // Vertical corner bands of the original rect: rows in
    // [r.y, r.y + radius) or [r.y + r.h - radius, r.y + r.h)
    // may hit a corner box; all other rows are pure interior.
    let band_top_end = r.y as i64 + radius;
    let band_bot_start = r.y as i64 + r.h as i64 - radius;
    let rect_bot_end = r.y as i64 + r.h as i64;
    let y0 = visible.y as i64;
    let y1 = y0 + visible.h as i64;
    let mut n = 0u32;
    let mut y = y0;
    while y < y1 {
        let in_corner_band =
            (y >= r.y as i64 && y < band_top_end) || (y >= band_bot_start && y < rect_bot_end);
        if !in_corner_band {
            n += fill_rect(sink, visible.x, y as i32, visible.w, 1, color);
            y += 1;
            continue;
        }
        for xx in visible.x as i64..visible.x as i64 + visible.w as i64 {
            let (px, py) = (xx as i32, y as i32);
            let paint = match rounded_corner_coverage256(&r, radius, px, py) {
                Some(0) => None,
                Some(cov) if cov < 256 => Some(shade(color, -(((256 - cov) * 45 / 256) as i32))),
                _ => Some(color),
            };
            if let Some(c) = paint {
                if sink.put_pixel(px, py, c).is_ok() {
                    n += 1;
                }
            }
        }
        y += 1;
    }
    n
}

/// Per-channel glass blend with rounding: for each
/// `0x00RRGGBB` channel, `(src * a + dst * (255 - a) + 127) / 255`
/// in truncating integer division (`a` is clamped to `0..=255`
/// by the caller; the `+127` term rounds to nearest, half an ULP
/// below the exact half). Max intermediate is `255*255 + 127`,
/// well within `u32`. The result's top byte is zero. At the
/// endpoints this yields the masked (`& 0x00FF_FFFF`) source /
/// background channels; [`fill_glass_panel`] special-cases the
/// endpoints to write the original words verbatim instead.
#[inline]
fn glass_blend(tint: u32, dst: u32, alpha: u32) -> u32 {
    let a = alpha.min(255);
    let chan = |src: u32, d: u32| -> u32 { (src * a + d * (255 - a) + 127) / 255 };
    let r = chan((tint >> 16) & 0xFF, (dst >> 16) & 0xFF);
    let g = chan((tint >> 8) & 0xFF, (dst >> 8) & 0xFF);
    let b = chan(tint & 0xFF, dst & 0xFF);
    (r << 16) | (g << 8) | b
}

/// Fill `r` with a translucent glass panel: each pixel in
/// `r ∩ clip ∩ fb` is blended over `bg(x, y)` (the backdrop the
/// caller supplies — typically whatever was composed behind the
/// panel) and written back. Corners are SQUARE: this function
/// does no corner cutting or shading, so a rounded panel is the
/// caller's choice (e.g. pre-applying `r`'s own backdrop via a
/// rounded `clip` is rectangular only — compose by drawing the
/// glass first and letting a rounded fill overpaint/clip, or
/// simply accept square corners for glass).
///
/// `alpha` is clamped to `0..=255`. Exact math (see
/// [`glass_blend`]): for `1..=254`, each channel is
/// `(tint_c * alpha + bg_c * (255 - alpha) + 127) / 255`
/// (truncating division, top byte of the result zero). The
/// endpoints are exact and written verbatim: `alpha == 0`
/// writes `bg(x, y)` unchanged (visually untouched, but still
/// counted in the return value), and `alpha == 255` writes
/// `tint` unchanged via a batch `fb::fill_rect` (the backdrop
/// callback is not invoked). Only `r ∩ clip ∩ fb` is iterated.
/// Returns pixels written.
pub fn fill_glass_panel<S: PixelSink>(
    sink: &mut S,
    r: ClipRect,
    tint: u32,
    alpha: u32,
    bg: &dyn Fn(i32, i32) -> u32,
    clip: &ClipRect,
) -> u32 {
    if r.is_empty() {
        return 0;
    }
    let fb_clip = ClipRect::full(sink.info().width, sink.info().height);
    let visible = r.intersect(clip).intersect(&fb_clip);
    if visible.is_empty() {
        return 0;
    }
    let a = alpha.min(255);
    if a == 255 {
        return fill_rect(sink, visible.x, visible.y, visible.w, visible.h, tint);
    }
    let mut n = 0u32;
    for yy in visible.y as i64..visible.y as i64 + visible.h as i64 {
        for xx in visible.x as i64..visible.x as i64 + visible.w as i64 {
            let (px, py) = (xx as i32, yy as i32);
            let dst = bg(px, py);
            let c = if a == 0 {
                dst
            } else {
                glass_blend(tint, dst, a)
            };
            if sink.put_pixel(px, py, c).is_ok() {
                n += 1;
            }
        }
    }
    n
}

/// Floor square root (`⌊√n⌋`) by integer Newton iteration,
/// starting from a power of two `>= √n` and descending:
/// `y = (x + n / x) / 2` while `y < x`. No floating point.
fn isqrt_u128(n: u128) -> u128 {
    if n < 2 {
        return n;
    }
    // `n < 2^bits`, so `√n < 2^((bits + 1) / 2)` (rounded up): the
    // shift below is an initial guess at or above the true root,
    // which is what Newton descent from above requires.
    let bits = 128 - n.leading_zeros();
    let mut x: u128 = 1u128 << ((bits + 1) / 2);
    loop {
        let y = (x + n / x) / 2;
        if y >= x {
            return x;
        }
        x = y;
    }
}

/// [`isqrt_u128`] restricted to `u64` (the unit tested directly).
#[cfg(test)]
fn isqrt(n: u64) -> u64 {
    isqrt_u128(u128::from(n)) as u64
}

/// Signed distance (Q8: 256 units per px, `i64` throughout) from
/// pixel-center `(px_q8, py_q8)` to a rounded box with center
/// `(cx_q8, cy_q8)`, half-extents `(hx_q8, hy_q8)`, and corner
/// radius `rad_q8` (all Q8), via the standard formulation
/// `q = |p - c| - (half - rad)` componentwise,
/// `sd = length(max(q, 0)) + min(max(qx, qy), 0) - rad`, where
/// `length` is [`isqrt_u128`] of the sum of squares (Q16) back
/// down to Q8. Negative inside, zero on the boundary, positive
/// outside. Callers guarantee `rad_q8 <= hx_q8, hy_q8` and that
/// the Q8 coordinate differences fit `i64` (here they are built
/// from `i32` pixel/rect coordinates scaled by 256, so the
/// differences stay below ~2^40); the squares are summed in
/// `u128` so they cannot overflow in that domain.
fn rounded_box_sdf_q8(
    px_q8: i64,
    py_q8: i64,
    cx_q8: i64,
    cy_q8: i64,
    hx_q8: i64,
    hy_q8: i64,
    rad_q8: i64,
) -> i64 {
    let qx = (px_q8 - cx_q8).abs() - (hx_q8 - rad_q8);
    let qy = (py_q8 - cy_q8).abs() - (hy_q8 - rad_q8);
    // Fast paths (exact): the length term is 0 when both q <= 0,
    // and equals the single positive component when only one is;
    // the integer sqrt is only needed in the corner quadrants
    // (both > 0) — interior/edge pixels skip it entirely.
    if qx <= 0 && qy <= 0 {
        return qx.max(qy) - rad_q8;
    }
    if qy <= 0 {
        return qx - rad_q8;
    }
    if qx <= 0 {
        return qy - rad_q8;
    }
    let ox = qx as u128;
    let oy = qy as u128;
    let len_q8 = isqrt_u128(ox * ox + oy * oy).min(i64::MAX as u128) as i64;
    len_q8 - rad_q8
}

/// Coverage `0..=255` for signed distance `d_q8` (Q8 px): the
/// linear ramp `clamp(0.5 - d, 0, 1)` mapped to 0..255, written
/// in Q8 as `clamp(128 - d_q8, 0, 255)` — full coverage for
/// `d_q8 <= -127` (at least ~0.5px inside), zero for
/// `d_q8 >= 128` (at least 0.5px outside), 128 on the boundary
/// itself. (A `d_q8 >> 1` halving here would instead widen the
/// band to ±1px; the ramp above keeps the slope at 256/px, i.e.
/// the ±0.5px band.)
#[inline]
fn rounded_box_coverage_q8(d_q8: i64) -> u32 {
    128i64.saturating_sub(d_q8).clamp(0, 255) as u32
}

/// Scale a `0..=255` coverage by `scale_permille` (clamped to
/// `0..=1000`) with truncating division: `cov * scale / 1000`.
/// At scale 1000 this is the identity.
#[inline]
fn scaled_coverage_permille(cov255: u32, scale_permille: i32) -> u32 {
    cov255 * scale_permille.clamp(0, 1000) as u32 / 1000
}

/// `r` translated by `(dx, dy)` and grown by `expand` px on
/// every side, with i64 math clamped back into `i32` range.
fn offset_expanded_rect(r: ClipRect, dx: i32, dy: i32, expand: i32) -> ClipRect {
    let clamp_i32 = |v: i64| v.clamp(i32::MIN as i64, i32::MAX as i64) as i32;
    ClipRect {
        x: clamp_i32(r.x as i64 + dx as i64 - expand as i64),
        y: clamp_i32(r.y as i64 + dy as i64 - expand as i64),
        w: clamp_i32(r.w as i64 + 2 * expand as i64),
        h: clamp_i32(r.h as i64 + 2 * expand as i64),
    }
}

/// Internal scaled variant behind [`fill_rounded_rect_aa`] (and
/// the shadow layers): like the public function, but the SDF
/// coverage is multiplied by `alpha_scale_permille / 1000`
/// (truncating, see [`scaled_coverage_permille`]) before
/// blending. Scale 1000 is the public AA fill. Radius `<= 0`
/// with scale 1000 is the exact rect fill; with a smaller
/// scale every pixel of `r ∩ clip ∩ fb` blends at the scaled
/// full coverage.
///
/// `skip_rect` is an optimisation for the shadow layers: pixels
/// inside it are never written, the `bg` callback is not
/// consulted for them, and they are not counted. `None` (the
/// public fills) paints exactly as before.
fn fill_rounded_rect_aa_scaled<S: PixelSink>(
    sink: &mut S,
    r: ClipRect,
    radius: i32,
    color: u32,
    bg: &dyn Fn(i32, i32) -> u32,
    clip: &ClipRect,
    alpha_scale_permille: i32,
    skip_rect: Option<ClipRect>,
) -> u32 {
    if r.is_empty() {
        return 0;
    }
    let fb_clip = ClipRect::full(sink.info().width, sink.info().height);
    let visible = r.intersect(clip).intersect(&fb_clip);
    if visible.is_empty() {
        return 0;
    }
    let scale = alpha_scale_permille.clamp(0, 1000);
    if scale == 0 {
        return 0;
    }
    // Skip bounds in i64 (no overflow from `x + w`); an empty
    // skip rect behaves exactly like `None`.
    let skip_bounds: Option<(i64, i64, i64, i64)> =
        skip_rect.filter(|sr| !sr.is_empty()).map(|sr| {
            (
                sr.x as i64,
                sr.y as i64,
                sr.x as i64 + sr.w as i64,
                sr.y as i64 + sr.h as i64,
            )
        });
    let in_skip = |px: i32, py: i32| -> bool {
        let (px64, py64) = (px as i64, py as i64);
        match skip_bounds {
            Some((sx0, sy0, sx1, sy1)) => px64 >= sx0 && px64 < sx1 && py64 >= sy0 && py64 < sy1,
            None => false,
        }
    };
    if radius <= 0 {
        if scale == 1000 && skip_bounds.is_none() {
            return fill_rect(sink, visible.x, visible.y, visible.w, visible.h, color);
        }
        let eff = scaled_coverage_permille(255, scale);
        if eff == 0 {
            return 0;
        }
        let mut n = 0u32;
        for yy in visible.y as i64..visible.y as i64 + visible.h as i64 {
            for xx in visible.x as i64..visible.x as i64 + visible.w as i64 {
                let (px, py) = (xx as i32, yy as i32);
                if in_skip(px, py) {
                    continue;
                }
                let c = if scale == 1000 {
                    color
                } else {
                    glass_blend(color, bg(px, py), eff)
                };
                if sink.put_pixel(px, py, c).is_ok() {
                    n += 1;
                }
            }
        }
        return n;
    }
    // Clamped radius and Q8 box geometry of the ORIGINAL rect
    // (never of the clipped visible rect, so clipped and full
    // repaints agree).
    let radius_q8 = (radius as i64).min((r.w.min(r.h) / 2) as i64) * 256;
    let cx_q8 = r.x as i64 * 256 + r.w as i64 * 128;
    let cy_q8 = r.y as i64 * 256 + r.h as i64 * 128;
    let hx_q8 = r.w as i64 * 128;
    let hy_q8 = r.h as i64 * 128;
    let x0 = visible.x as i64;
    let x1 = x0 + visible.w as i64;
    let mut n = 0u32;
    for yy in visible.y as i64..visible.y as i64 + visible.h as i64 {
        let py = yy as i32;
        // The batch row-span fill would paint skipped pixels, so
        // a row whose span intersects the skip rect falls back
        // to the per-pixel path below (which skips them).
        let py64 = py as i64;
        let row_in_skip = match skip_bounds {
            Some((sx0, sy0, sx1, sy1)) => py64 >= sy0 && py64 < sy1 && x0 < sx1 && sx0 < x1,
            None => false,
        };
        if scale == 1000 && !row_in_skip {
            // Row-span fast path: for a fixed row the SDF is
            // non-decreasing in `|px - cx|` (qx grows with it
            // while qy is constant, and both `length(max(q, 0))`
            // and `min(max(qx, qy), 0)` are monotone in qx), so
            // the row maximum is attained at a span end. Both
            // ends at full coverage therefore imply the whole
            // row is full coverage and can be batch-filled.
            let d_left = rounded_box_sdf_q8(
                x0 * 256 + 128,
                yy * 256 + 128,
                cx_q8,
                cy_q8,
                hx_q8,
                hy_q8,
                radius_q8,
            );
            let d_right = rounded_box_sdf_q8(
                (x1 - 1) * 256 + 128,
                yy * 256 + 128,
                cx_q8,
                cy_q8,
                hx_q8,
                hy_q8,
                radius_q8,
            );
            if rounded_box_coverage_q8(d_left) == 255 && rounded_box_coverage_q8(d_right) == 255 {
                n += fill_rect(sink, visible.x, py, visible.w, 1, color);
                continue;
            }
        }
        for xx in x0..x1 {
            let px = xx as i32;
            if in_skip(px, py) {
                continue;
            }
            let d = rounded_box_sdf_q8(
                xx * 256 + 128,
                yy * 256 + 128,
                cx_q8,
                cy_q8,
                hx_q8,
                hy_q8,
                radius_q8,
            );
            let cov = scaled_coverage_permille(rounded_box_coverage_q8(d), scale);
            if cov == 0 {
                // Well outside the rounded shape: never write
                // (the sink pixel — and the `bg` callback — are
                // untouched) and never counted.
                continue;
            }
            let c = if cov == 255 {
                color
            } else {
                glass_blend(color, bg(px, py), cov)
            };
            if sink.put_pixel(px, py, c).is_ok() {
                n += 1;
            }
        }
    }
    n
}

/// Fill `r` with a true anti-aliased rounded rect: coverage is
/// the signed distance to the rounded box in Q8 fixed point
/// (integers only; see [`rounded_box_sdf_q8`] and
/// [`rounded_box_coverage_q8`] for the exact formulas), evaluated
/// at each pixel center `(x + 0.5, y + 0.5)` of
/// `r ∩ clip ∩ fb` — pixels outside `r` are never considered,
/// even within the 0.5px AA band outside the shape edge.
///
/// Blending reuses [`glass_blend`] (the same
/// `(color * cov + bg * (255 - cov) + 127) / 255` per channel
/// rounding as [`fill_glass_panel`], top byte of partial blends
/// zero): coverage 255 writes `color` verbatim (the `bg`
/// callback is not invoked), coverage 0 writes nothing and is
/// not counted, and intermediate coverage blends over
/// `bg(x, y)`. `radius` is clamped to `min(w, h) / 2`; radius
/// `<= 0` delegates to an exact clipped rect fill (same pixels
/// and count as [`fill_rect_clipped`] over `r`). Rows whose
/// span ends both have full coverage are batch-filled (for a
/// fixed row the SDF is maximal at a span end, so the whole
/// row is then full coverage); all other rows go per-pixel.
/// Returns pixels written (coverage > 0).
pub fn fill_rounded_rect_aa<S: PixelSink>(
    sink: &mut S,
    r: ClipRect,
    radius: i32,
    color: u32,
    bg: &dyn Fn(i32, i32) -> u32,
    clip: &ClipRect,
) -> u32 {
    fill_rounded_rect_aa_scaled(sink, r, radius, color, bg, clip, 1000, None)
}

/// Frosted-glass rounded rect (Mica/Acrylic): `tint` at `alpha`
/// (0..=255, clamped) over `bg`, with SDF anti-aliased edges —
/// effective alpha is `alpha * coverage`, so corners feather
/// smoothly into the backdrop (no chamfer cut). Interior pixels
/// blend at full `alpha`; outside pixels are untouched.
/// Returns pixels written (effective coverage > 0).
pub fn fill_glass_rounded_aa<S: PixelSink>(
    sink: &mut S,
    r: ClipRect,
    radius: i32,
    tint: u32,
    alpha: u32,
    bg: &dyn Fn(i32, i32) -> u32,
    clip: &ClipRect,
) -> u32 {
    let scale = ((alpha.min(255) as i64 * 1000) / 255) as i32;
    fill_rounded_rect_aa_scaled(sink, r, radius, tint, bg, clip, scale, None)
}

/// Soft drop shadow for `r`: three feathered black layers behind
/// the rect at offset `(0, +4)` (Win11-style: shadow centered
/// horizontally, dropped 4px down), painted outermost first —
///
/// | expand (px) | alpha scale (permille) |
/// |---|---|
/// | 10 | 110 |
/// | 6 | 190 |
/// | 3 | 300 |
///
/// Each layer is `(r offset by (0, +4)) grown by expand px`,
/// filled black with [`fill_rounded_rect_aa_scaled`] at that
/// layer's alpha scale (layer corner radius `8 + expand`, then
/// clamped to half the layer's smaller side as usual; caller
/// paints `r` itself over the shadow afterwards). Every layer
/// blends over the caller-supplied `bg(x, y)` backdrop, so at
/// an overlap the last (smallest, strongest) layer covering a
/// pixel determines its final value rather than a cumulative
/// product of the layers — nearer the rect is nevertheless
/// monotonically darker in three steps, which is the feather.
///
/// Pixels inside the offset window rect `(r.x + 0, r.y + 4, r.w,
/// r.h)` are skipped in every layer: never written, the `bg`
/// callback is not consulted for them, and they are not counted
/// in the return value. That is the region the caller covers
/// when it paints the window afterwards, so the visual result
/// is identical wherever the caller paints the window — but
/// callers MUST paint `r` over the shadow afterwards, as
/// before this optimisation (this function alone leaves the
/// skipped rect unpainted).
///
/// Returns the SUM of the per-layer pixels written, excluding
/// skipped interior pixels; overlaps outside the skip rect are
/// still double/triple-counted (documented, not deduplicated).
pub fn drop_shadow_aa<S: PixelSink>(
    sink: &mut S,
    r: ClipRect,
    bg: &dyn Fn(i32, i32) -> u32,
    clip: &ClipRect,
) -> u32 {
    if r.is_empty() {
        return 0;
    }
    // (grow px, alpha permille), outermost/faintest first so the
    // strongest innermost layer paints last.
    const LAYERS: [(i32, i32); 3] = [(10, 110), (6, 190), (3, 300)];
    let skip_rect = ClipRect {
        x: r.x.saturating_add(0),
        y: r.y.saturating_add(4),
        w: r.w,
        h: r.h,
    };
    let mut total = 0u32;
    for (expand, scale) in LAYERS {
        let layer = offset_expanded_rect(r, 0, 4, expand);
        total = total.saturating_add(fill_rounded_rect_aa_scaled(
            sink,
            layer,
            8 + expand,
            0x0000_0000,
            bg,
            clip,
            scale,
            Some(skip_rect),
        ));
    }
    total
}

/// `TextOut`: draw ASCII text starting at (x,y) using the console
/// glyph renderer cell (8×16). Returns false if the anchor is
/// wildly out of range (|coord| > 32768, the same sanity bound as
/// window creation) — partial off-screen text still draws clipped.
pub fn text_out<S: PixelSink>(
    sink: &mut S,
    console: &mut Console,
    x: i32,
    y: i32,
    text: &str,
) -> bool {
    if x.abs() > 32768 || y.abs() > 32768 {
        return false;
    }
    // Reuse the console's glyph drawing by parking the cursor:
    // Console cell coordinates are derived from the anchor.
    let saved = (console.cursor_x, console.cursor_y);
    console.cursor_x = (x.max(0) / 8) as u32;
    console.cursor_y = (y.max(0) / 16) as u32;
    console.write_str(sink, text);
    console.cursor_x = saved.0;
    console.cursor_y = saved.1;
    true
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fb::draw_text;
    use crate::fb::FramebufferInfo;
    use std::vec::Vec;

    struct TestSink {
        info: FramebufferInfo,
        mem: Vec<u8>,
    }
    impl TestSink {
        fn new(w: u32, h: u32) -> Self {
            let info = FramebufferInfo::new(0x1000, w, h, w * 4, 32, 1).unwrap();
            let mut mem = Vec::new();
            mem.resize((w * h * 4) as usize, 0);
            Self { info, mem }
        }
        /// Sink pre-filled with 0xEE bytes (pixel 0xEEEE_EEEE), so
        /// untouched pixels are distinguishable from painted ones.
        fn poisoned(w: u32, h: u32) -> Self {
            let mut s = Self::new(w, h);
            for b in &mut s.mem {
                *b = 0xEE;
            }
            s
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
    }
    use ntabi::KernelResult;
    use ntabi::NtStatus;

    #[test]
    fn clip_intersection() {
        let a = ClipRect {
            x: -10,
            y: -10,
            w: 30,
            h: 30,
        };
        let b = ClipRect {
            x: 0,
            y: 0,
            w: 100,
            h: 100,
        };
        let i = a.intersect(&b);
        assert_eq!((i.x, i.y, i.w, i.h), (0, 0, 20, 20));
        let disjoint = ClipRect {
            x: 50,
            y: 50,
            w: 10,
            h: 10,
        };
        assert!(a.intersect(&disjoint).is_empty());
    }

    #[test]
    fn rectangle_respects_clip() {
        let mut s = TestSink::new(64, 64);
        let clip = ClipRect {
            x: 10,
            y: 10,
            w: 20,
            h: 20,
        };
        let n = rectangle(&mut s, &clip, 0, 0, 64, 64, 0xFF);
        assert_eq!(n, 400); // 20×20 clip
        assert_eq!(s.pixel(10, 10), 0xFF);
        assert_eq!(s.pixel(29, 29), 0xFF);
        assert_eq!(s.pixel(30, 30), 0); // outside clip untouched
                                        // Reversed coords paint nothing.
        assert_eq!(rectangle(&mut s, &clip, 20, 20, 10, 10, 1), 0);
    }

    #[test]
    fn text_out_bounds_and_draw() {
        let mut s = TestSink::new(80, 64);
        let mut con = Console::new(s.info());
        let full = ClipRect::full(80, 64);
        let _ = full;
        assert!(text_out(&mut s, &mut con, 0, 0, "HI"));
        assert!(!text_out(&mut s, &mut con, 99999, 0, "X"));
        assert!(!text_out(&mut s, &mut con, 0, -99999, "X"));
        // 'H' left column x=1 (glyph offset) should have fg pixels.
        assert_eq!(s.pixel(1, 4), con.fg);
    }

    #[test]
    fn draw_text_clipped_fully_inside_matches_draw_text() {
        let fg = 0x00AB_CDEF;
        let mut expected = TestSink::poisoned(64, 32);
        let want = draw_text(&mut expected, 2, 3, "HI!", fg);
        assert!(want > 0);
        let mut got_sink = TestSink::poisoned(64, 32);
        let full = ClipRect::full(64, 32);
        let got = draw_text_clipped(&mut got_sink, 2, 3, "HI!", fg, &full);
        assert_eq!(got, want);
        assert_eq!(got_sink.mem, expected.mem);
    }

    #[test]
    fn draw_text_clipped_straddling_glyph_skipped() {
        let fg = 0x1234;
        let poison = 0xEEEE_EEEE;
        // Clip [0,3)x[0,7): the first 'A' box [0,5)x[0,7) straddles
        // the right edge, the second is fully outside — both skipped.
        let mut s = TestSink::poisoned(64, 32);
        let clip = ClipRect {
            x: 0,
            y: 0,
            w: 3,
            h: 7,
        };
        assert_eq!(draw_text_clipped(&mut s, 0, 0, "AA", fg, &clip), 0);
        // In-clip glyph pixels are absent (glyph-granular clipping):
        // 'A' top row (0x0E) would paint x=1,2 at y=0.
        assert_eq!(s.pixel(1, 0), poison);
        assert_eq!(s.pixel(2, 0), poison);
        // Out-of-clip glyph pixels are untouched too:
        // x=3 (top row, col 3) and x=7 (second 'A' top row, col 1).
        assert_eq!(s.pixel(3, 0), poison);
        assert_eq!(s.pixel(7, 0), poison);
        assert!(s.mem.iter().all(|&b| b == 0xEE));

        // Clip [0,9)x[0,7): first glyph fully inside (drawn), second
        // glyph box [6,11)x[0,7) straddles the right edge (skipped).
        let mut s2 = TestSink::poisoned(64, 32);
        let clip2 = ClipRect {
            x: 0,
            y: 0,
            w: 9,
            h: 7,
        };
        let n = draw_text_clipped(&mut s2, 0, 0, "AA", fg, &clip2);
        let mut first_only = TestSink::poisoned(64, 32);
        let want = draw_text(&mut first_only, 0, 0, "A", fg);
        assert_eq!(n, want);
        assert_eq!(s2.mem, first_only.mem);
        assert_eq!(s2.pixel(1, 0), fg); // first glyph drawn
        assert_eq!(s2.pixel(7, 0), poison); // 2nd glyph in-clip px absent
        assert_eq!(s2.pixel(8, 0), poison); // 2nd glyph in-clip px absent
        assert_eq!(s2.pixel(9, 0), poison); // 2nd glyph out-of-clip px
    }

    #[test]
    fn draw_text_clipped_empty_clip_returns_zero() {
        let mut s = TestSink::poisoned(64, 32);
        for clip in [
            ClipRect {
                x: 0,
                y: 0,
                w: 0,
                h: 7,
            },
            ClipRect {
                x: 0,
                y: 0,
                w: 5,
                h: 0,
            },
            ClipRect {
                x: 0,
                y: 0,
                w: -1,
                h: 7,
            },
        ] {
            assert_eq!(draw_text_clipped(&mut s, 0, 0, "HI", 0x1234, &clip), 0);
        }
        assert!(s.mem.iter().all(|&b| b == 0xEE));
    }

    #[test]
    fn fill_rect_damage_two_disjoint_rects_fills_intersections_only() {
        let color = 0xABCD;
        let poison = 0xEEEE_EEEE;
        let mut s = TestSink::poisoned(64, 64);
        let r = ClipRect {
            x: 0,
            y: 0,
            w: 20,
            h: 20,
        };
        // Disjoint damages: [0,10)x[0,10) and [10,30)x[10,30).
        // Intersections with r are 10x10 and 10x10 = 200 pixels.
        let damage = [
            ClipRect {
                x: 0,
                y: 0,
                w: 10,
                h: 10,
            },
            ClipRect {
                x: 10,
                y: 10,
                w: 20,
                h: 20,
            },
        ];
        assert_eq!(fill_rect_damage(&mut s, r, &damage, color), 200);
        assert_eq!(s.pixel(0, 0), color);
        assert_eq!(s.pixel(9, 9), color);
        assert_eq!(s.pixel(10, 10), color);
        assert_eq!(s.pixel(19, 19), color);
        // Inside r but in neither damage rect: untouched.
        assert_eq!(s.pixel(10, 0), poison);
        assert_eq!(s.pixel(0, 10), poison);
        assert_eq!(s.pixel(15, 5), poison);
        assert_eq!(s.pixel(5, 15), poison);
        // Inside second damage rect but outside r: untouched.
        assert_eq!(s.pixel(20, 20), poison);
        assert_eq!(s.pixel(29, 29), poison);
    }

    #[test]
    fn fill_rect_damage_empty_damage_returns_zero() {
        let mut s = TestSink::poisoned(64, 64);
        let r = ClipRect {
            x: 0,
            y: 0,
            w: 20,
            h: 20,
        };
        assert_eq!(fill_rect_damage(&mut s, r, &[], 0xABCD), 0);
        assert!(s.mem.iter().all(|&b| b == 0xEE));
    }

    #[test]
    fn fill_rounded_rect_corners_skipped_band_and_full() {
        // r = [10,50)x[10,50), radius 8: circular coverage — cov0
        // skipped, band paints shade(color, -(1-cov)*45%), cov256
        // exact. For red 0xFF: cov64 -> -33% -> 0xAA; cov160 -> -16%
        // -> 0xD6; cov224 -> -5% -> 0xF2.
        let color = 0x00FF_0000;
        let band64 = 0x00AA_0000;
        let poison = 0xEEEE_EEEE;
        let mut s = TestSink::poisoned(64, 64);
        let r = ClipRect {
            x: 10,
            y: 10,
            w: 40,
            h: 40,
        };
        let full = ClipRect::full(64, 64);
        // 40*40 = 1600 minus 10 skipped/corner (cov0 pairs:
        // 4+3+2+1) x 4 disjoint corners = 1560.
        assert_eq!(fill_rounded_rect_clipped(&mut s, r, 8, color, &full), 1560);
        // Top-left corner (dx = px-10, dy = py-10).
        assert_eq!(s.pixel(10, 10), poison); // cov0: skipped
        assert_eq!(s.pixel(11, 10), poison); // cov0: skipped
        assert_eq!(s.pixel(12, 10), poison); // dx=2,dy=0 cov0: skipped
        assert_eq!(s.pixel(13, 10), poison); // dx=3,dy=0 cov0: skipped
        assert_eq!(s.pixel(10, 13), poison); // dx=0,dy=3 cov0: skipped
        assert_eq!(s.pixel(14, 10), band64); // dx=4,dy=0 cov64: band
        assert_eq!(s.pixel(17, 10), color); // dx=7,dy=0 cov256: exact
        assert_eq!(s.pixel(10, 14), band64); // dx=0,dy=4 cov64: band
        assert_eq!(s.pixel(18, 10), color); // dx=8 outside box: exact
        assert_eq!(s.pixel(10, 18), color); // dy=8 outside box: exact
                                            // Top-right corner (dr = 49-px).
        assert_eq!(s.pixel(49, 10), poison); // cov0: skipped
        assert_eq!(s.pixel(45, 10), band64); // dr=4,dy=0 cov64: band
        assert_eq!(s.pixel(42, 10), color); // dr=7,dy=0 cov256: exact
        assert_eq!(s.pixel(41, 10), color); // dr=8 outside box: exact
                                            // Bottom-left corner (db = 49-py).
        assert_eq!(s.pixel(10, 49), poison); // cov0: skipped
        assert_eq!(s.pixel(10, 45), band64); // dx=0,db=4 cov64: band
        assert_eq!(s.pixel(10, 42), color); // dx=0,db=7 cov256: exact
        assert_eq!(s.pixel(10, 41), color); // db=8 outside box: exact
                                            // Bottom-right corner.
        assert_eq!(s.pixel(49, 49), poison); // cov0: skipped
        assert_eq!(s.pixel(46, 46), color); // dr=3,db=3 cov256: exact
        assert_eq!(s.pixel(49, 45), band64); // dr=0,db=4 cov64: band
        assert_eq!(s.pixel(45, 49), band64); // dr=4,db=0 cov64: band
        assert_eq!(s.pixel(41, 49), color); // dr=8 outside box: exact
        assert_eq!(s.pixel(49, 41), color); // db=8 outside box: exact
                                            // Interior and edge middles are exact; outside r untouched.
        assert_eq!(s.pixel(30, 30), color);
        assert_eq!(s.pixel(25, 10), color);
        assert_eq!(s.pixel(9, 10), poison);
        assert_eq!(s.pixel(10, 9), poison);
        assert_eq!(s.pixel(50, 30), poison);
    }

    #[test]
    fn fill_rounded_rect_radius_zero_matches_fill_rect_clipped() {
        let color = 0x0012_3456;
        // r partially offscreen left; clip cuts it further:
        // visible = [0,20)x[10,25) = 20*15 = 300 pixels.
        let r = ClipRect {
            x: -5,
            y: 8,
            w: 30,
            h: 20,
        };
        let clip = ClipRect {
            x: 0,
            y: 10,
            w: 20,
            h: 15,
        };
        let mut got_sink = TestSink::poisoned(64, 48);
        assert_eq!(
            fill_rounded_rect_clipped(&mut got_sink, r, 0, color, &clip),
            300
        );
        let mut want_sink = TestSink::poisoned(64, 48);
        assert_eq!(
            fill_rect_clipped(&mut want_sink, &clip, r.x, r.y, r.x + r.w, r.y + r.h, color),
            300
        );
        assert_eq!(got_sink.mem, want_sink.mem);
        // Negative radius is the same plain fill.
        let mut neg_sink = TestSink::poisoned(64, 48);
        assert_eq!(
            fill_rounded_rect_clipped(&mut neg_sink, r, -4, color, &clip),
            300
        );
        assert_eq!(neg_sink.mem, want_sink.mem);
    }

    #[test]
    fn fill_rounded_rect_respects_clip() {
        let color = 0x00FF_0000;
        let band64 = 0x00AA_0000; // cov64: shade(red,-33)
        let poison = 0xEEEE_EEEE;
        let mut s = TestSink::poisoned(64, 64);
        let r = ClipRect {
            x: 10,
            y: 10,
            w: 40,
            h: 40,
        };
        // Clip [0,16)x[0,16): visible part of r is the 6x6 block
        // [10,16)x[10,16); its 10 skipped corner pixels (cov0:
        // 4+3+2+1) leave 36 - 10 = 26 painted.
        let clip = ClipRect {
            x: 0,
            y: 0,
            w: 16,
            h: 16,
        };
        assert_eq!(fill_rounded_rect_clipped(&mut s, r, 8, color, &clip), 26);
        assert_eq!(s.pixel(10, 10), poison); // skipped corner, in clip
        assert_eq!(s.pixel(14, 10), band64); // dx=4 cov64 band, in clip
        assert_eq!(s.pixel(15, 15), color); // s=10: exact, in clip
                                            // In r (some would be band/exact unclipped) but out of clip:
        assert_eq!(s.pixel(16, 10), poison);
        assert_eq!(s.pixel(10, 16), poison);
        assert_eq!(s.pixel(30, 30), poison);
        // Empty clip paints nothing.
        let empty = ClipRect {
            x: 0,
            y: 0,
            w: 0,
            h: 64,
        };
        assert_eq!(fill_rounded_rect_clipped(&mut s, r, 8, color, &empty), 0);
    }

    #[test]
    fn fill_glass_panel_alpha_zero_is_bg_and_counts_area() {
        let poison = 0xEEEE_EEEE;
        let mut s = TestSink::poisoned(32, 32);
        let r = ClipRect {
            x: 5,
            y: 5,
            w: 10,
            h: 10,
        };
        let full = ClipRect::full(32, 32);
        let bg = |x: i32, y: i32| -> u32 { ((x as u32) << 8) | (y as u32) };
        // Count is the full area even though every pixel equals bg.
        assert_eq!(fill_glass_panel(&mut s, r, 0x0011_2233, 0, &bg, &full), 100);
        for py in 5..15u32 {
            for px in 5..15u32 {
                assert_eq!(s.pixel(px, py), bg(px as i32, py as i32));
            }
        }
        assert_eq!(s.pixel(4, 5), poison);
        assert_eq!(s.pixel(15, 5), poison);
        assert_eq!(s.pixel(5, 15), poison);
    }

    #[test]
    fn fill_glass_panel_alpha_255_and_clamped_is_tint() {
        let tint = 0x0011_2233;
        let poison = 0xEEEE_EEEE;
        let r = ClipRect {
            x: 5,
            y: 5,
            w: 10,
            h: 10,
        };
        let full = ClipRect::full(32, 32);
        let bg = |_: i32, _: i32| -> u32 { 0x00AB_CDEF };
        let mut s = TestSink::poisoned(32, 32);
        assert_eq!(fill_glass_panel(&mut s, r, tint, 255, &bg, &full), 100);
        assert_eq!(s.pixel(5, 5), tint);
        assert_eq!(s.pixel(14, 14), tint);
        assert_eq!(s.pixel(4, 5), poison);
        // Alpha above 255 clamps to opaque tint.
        let mut s2 = TestSink::poisoned(32, 32);
        assert_eq!(fill_glass_panel(&mut s2, r, tint, 999, &bg, &full), 100);
        assert_eq!(s2.mem, s.mem);
    }

    #[test]
    fn fill_glass_panel_alpha_128_exact_blend() {
        // Per channel: (src*128 + dst*127 + 127) / 255.
        // Red tint over green bg:
        //   R = (255*128 + 0*127 + 127)/255 = 128 = 0x80
        //   G = (0*128 + 255*127 + 127)/255 = 127 = 0x7F
        //   B = 0
        let mut s = TestSink::poisoned(32, 32);
        let r = ClipRect {
            x: 4,
            y: 4,
            w: 8,
            h: 8,
        };
        let full = ClipRect::full(32, 32);
        let bg = |_: i32, _: i32| -> u32 { 0x0000_FF00 };
        assert_eq!(
            fill_glass_panel(&mut s, r, 0x00FF_0000, 128, &bg, &full),
            64
        );
        assert_eq!(s.pixel(4, 4), 0x0080_7F00);
        assert_eq!(s.pixel(11, 11), 0x0080_7F00);
        // White over black midpoint is symmetric:
        // (255*128 + 127)/255 = 128 per channel -> 0x00808080.
        let mut s2 = TestSink::poisoned(32, 32);
        let black = |_: i32, _: i32| -> u32 { 0 };
        let r2 = ClipRect {
            x: 0,
            y: 0,
            w: 4,
            h: 4,
        };
        assert_eq!(
            fill_glass_panel(&mut s2, r2, 0x00FF_FFFF, 128, &black, &full),
            16
        );
        assert_eq!(s2.pixel(0, 0), 0x0080_8080);
        assert_eq!(s2.pixel(3, 3), 0x0080_8080);
    }

    #[test]
    fn fill_glass_panel_respects_clip() {
        let poison = 0xEEEE_EEEE;
        let mut s = TestSink::poisoned(32, 32);
        let r = ClipRect {
            x: 0,
            y: 0,
            w: 20,
            h: 20,
        };
        let clip = ClipRect {
            x: 5,
            y: 5,
            w: 10,
            h: 10,
        };
        let bg = |_: i32, _: i32| -> u32 { 0 };
        // White at alpha 128 over black = 0x00808080 (see above);
        // only the 10x10 clip intersection is painted/counted.
        assert_eq!(
            fill_glass_panel(&mut s, r, 0x00FF_FFFF, 128, &bg, &clip),
            100
        );
        assert_eq!(s.pixel(5, 5), 0x0080_8080);
        assert_eq!(s.pixel(14, 14), 0x0080_8080);
        assert_eq!(s.pixel(4, 5), poison);
        assert_eq!(s.pixel(15, 5), poison);
        assert_eq!(s.pixel(5, 15), poison);
        assert_eq!(s.pixel(0, 0), poison);
        assert_eq!(s.pixel(19, 19), poison);
    }

    #[test]
    fn isqrt_floor_values() {
        assert_eq!(isqrt(0), 0);
        assert_eq!(isqrt(1), 1);
        assert_eq!(isqrt(2), 1);
        assert_eq!(isqrt(15), 3);
        assert_eq!(isqrt(16), 4);
        assert_eq!(isqrt(17), 4);
        assert_eq!(isqrt(1_000_000), 1000);
    }

    #[test]
    fn rounded_box_coverage_q8_thresholds() {
        // Ramp clamp(128 - d_q8, 0, 255): full ~0.5px inside,
        // zero ~0.5px outside, 128 on the boundary.
        assert_eq!(rounded_box_coverage_q8(-1000), 255);
        assert_eq!(rounded_box_coverage_q8(-128), 255);
        assert_eq!(rounded_box_coverage_q8(-127), 255);
        assert_eq!(rounded_box_coverage_q8(0), 128);
        assert_eq!(rounded_box_coverage_q8(127), 1);
        assert_eq!(rounded_box_coverage_q8(128), 0);
        assert_eq!(rounded_box_coverage_q8(1000), 0);
    }

    #[test]
    fn rounded_box_sdf_q8_known_points() {
        // Box 40x30 (half 20x15 px), radius 8 px, all in Q8.
        let (cx, cy) = (20 * 256, 15 * 256);
        let (hx, hy) = (20 * 256, 15 * 256);
        let rad = 8 * 256;
        let sd = |px: i64, py: i64| rounded_box_sdf_q8(px, py, cx, cy, hx, hy, rad);
        // Center: distance to the nearest (top/bottom) edge.
        assert_eq!(sd(cx, cy), -15 * 256);
        // On the right-edge midpoint, and 1px outside it.
        assert_eq!(sd(cx + hx, cy), 0);
        assert_eq!(sd(cx + hx + 256, cy), 256);
        // Past the inner-box corner by q = (256, 256) Q8:
        // length = isqrt(2 * 256^2) = 362 (362^2 = 131044 <=
        // 131072 < 363^2), so sd = 362 - rad.
        assert_eq!(sd(cx + (hx - rad) + 256, cy + (hy - rad) + 256), 362 - rad);
    }

    #[test]
    fn fill_glass_rounded_aa_interior_blends_and_corners_feather() {
        let mut s = TestSink::poisoned(64, 48);
        let bg = |_: i32, _: i32| 0x0010_2030u32;
        let n = fill_glass_rounded_aa(
            &mut s,
            ClipRect {
                x: 10,
                y: 10,
                w: 40,
                h: 30,
            },
            8,
            0x0020_2020,
            128,
            &bg,
            &ClipRect::full(64, 48),
        );
        assert!(n > 0);
        // Interior: tint #202020 at alpha ~128 over bg #102030.
        assert_eq!(s.pixel(30, 25), 0x0018_2028);
        // Far corner outside the radius: untouched poison.
        assert_eq!(s.pixel(10, 10), 0xEEEE_EEEE);
        // Diagonal edge pixel: feathered between bg and interior.
        let edge = s.pixel(12, 12);
        assert_ne!(edge, 0x0018_2028);
        assert_ne!(edge, 0xEEEE_EEEE);
    }

    #[test]
    fn fill_rounded_rect_aa_interior_corner_and_diagonal_edge() {
        let fg = 0x00FF_0000;
        let bgv = 0x0010_2030;
        let poison = 0xEEEE_EEEE;
        let mut s = TestSink::poisoned(64, 64);
        let r = ClipRect {
            x: 10,
            y: 10,
            w: 40,
            h: 30,
        };
        let full = ClipRect::full(64, 64);
        let bg = |_: i32, _: i32| -> u32 { bgv };
        // Radius 8 arc center (top-left) at (18, 18).
        let n = fill_rounded_rect_aa(&mut s, r, 8, fg, &bg, &full);
        assert!(n > 0 && n < 40 * 30);
        // Interior and straight top edge (center 0.5px inside,
        // d_q8 = -128) are exact fg; so is (13, 13), whose center
        // is ~1.64px inside the arc.
        assert_eq!(s.pixel(30, 25), fg);
        assert_eq!(s.pixel(30, 10), fg);
        assert_eq!(s.pixel(13, 13), fg);
        // Corner pixels well outside the arc (d > +0.5px) have
        // coverage 0: the poisoned sink is untouched there.
        assert_eq!(s.pixel(10, 10), poison);
        assert_eq!(s.pixel(11, 11), poison);
        // Diagonal edge pixel (12, 12): center (12.5, 12.5) gives
        // q = (1408, 1408) Q8, length 1991, d_q8 = 1991 - 2048 =
        // -57, coverage 185. Blend (fg*185 + bg*70 + 127)/255:
        //   R = (255*185 + 0x10*70 + 127)/255 = 189 = 0xBD
        //   G = (0         + 0x20*70 + 127)/255 =   9 = 0x09
        //   B = (0         + 0x30*70 + 127)/255 =  13 = 0x0D
        let edge = s.pixel(12, 12);
        assert_eq!(edge, 0x00BD_090D);
        assert_ne!(edge, fg);
        assert_ne!(edge, bgv);
        // Per channel strictly between fg and bg.
        for shift in [16, 8, 0] {
            let e = (edge >> shift) & 0xFF;
            let f = (fg >> shift) & 0xFF;
            let b = (bgv >> shift) & 0xFF;
            assert!(
                e > f.min(b) && e < f.max(b),
                "channel shift {shift}: {e} not strictly between {f} and {b}"
            );
        }
        // Outside r entirely: untouched.
        assert_eq!(s.pixel(9, 25), poison);
        assert_eq!(s.pixel(50, 25), poison);
        assert_eq!(s.pixel(30, 9), poison);
        assert_eq!(s.pixel(30, 40), poison);
    }

    #[test]
    fn fill_rounded_rect_aa_radius_zero_matches_fill_rect_clipped() {
        let color = 0x0012_3456;
        let r = ClipRect {
            x: -5,
            y: 8,
            w: 30,
            h: 20,
        };
        let clip = ClipRect {
            x: 0,
            y: 10,
            w: 20,
            h: 15,
        };
        let bg = |_: i32, _: i32| -> u32 { 0x00AB_CDEF };
        let mut got_sink = TestSink::poisoned(64, 48);
        assert_eq!(
            fill_rounded_rect_aa(&mut got_sink, r, 0, color, &bg, &clip),
            300
        );
        let mut want_sink = TestSink::poisoned(64, 48);
        assert_eq!(
            fill_rect_clipped(&mut want_sink, &clip, r.x, r.y, r.x + r.w, r.y + r.h, color),
            300
        );
        assert_eq!(got_sink.mem, want_sink.mem);
        // Negative radius is the same exact fill.
        let mut neg_sink = TestSink::poisoned(64, 48);
        assert_eq!(
            fill_rounded_rect_aa(&mut neg_sink, r, -4, color, &bg, &clip),
            300
        );
        assert_eq!(neg_sink.mem, want_sink.mem);
    }

    #[test]
    fn fill_rounded_rect_aa_respects_clip() {
        let fg = 0x00FF_0000;
        let poison = 0xEEEE_EEEE;
        let mut s = TestSink::poisoned(64, 64);
        let r = ClipRect {
            x: 10,
            y: 10,
            w: 40,
            h: 30,
        };
        // Clip [0,20)x[0,20): visible part of r is [10,20)x[10,20).
        let clip = ClipRect {
            x: 0,
            y: 0,
            w: 20,
            h: 20,
        };
        let bg = |_: i32, _: i32| -> u32 { 0x0010_2030 };
        let n = fill_rounded_rect_aa(&mut s, r, 8, fg, &bg, &clip);
        // In-clip corner pixels have cov 0, so n < 100.
        assert!(n > 0 && n < 100);
        // Deep inside (in clip), diagonal AA blend, cov-0 corner.
        assert_eq!(s.pixel(19, 19), fg);
        assert_eq!(s.pixel(12, 12), 0x00BD_090D);
        assert_eq!(s.pixel(10, 10), poison);
        // Pixels in r but out of clip below:
        assert_eq!(s.pixel(20, 15), poison);
        assert_eq!(s.pixel(15, 20), poison);
        assert_eq!(s.pixel(30, 25), poison);
        // Empty clip paints nothing.
        let mut s2 = TestSink::poisoned(64, 64);
        let empty = ClipRect {
            x: 0,
            y: 0,
            w: 0,
            h: 64,
        };
        assert_eq!(fill_rounded_rect_aa(&mut s2, r, 8, fg, &bg, &empty), 0);
        assert!(s2.mem.iter().all(|&b| b == 0xEE));
    }

    #[test]
    fn fill_rounded_rect_aa_radius_clamped_to_half_min_side() {
        // min(40, 30) / 2 = 15: radius 999 must behave as 15.
        let fg = 0x00FF_0000;
        let r = ClipRect {
            x: 10,
            y: 10,
            w: 40,
            h: 30,
        };
        let full = ClipRect::full(64, 64);
        let bg = |_: i32, _: i32| -> u32 { 0x0010_2030 };
        let mut clamped = TestSink::poisoned(64, 64);
        let n_clamped = fill_rounded_rect_aa(&mut clamped, r, 15, fg, &bg, &full);
        let mut huge = TestSink::poisoned(64, 64);
        let n_huge = fill_rounded_rect_aa(&mut huge, r, 999, fg, &bg, &full);
        assert_eq!(n_huge, n_clamped);
        assert_eq!(huge.mem, clamped.mem);
    }

    #[test]
    fn drop_shadow_aa_layers_darken_monotonically_far_untouched() {
        // Uniform gray backdrop 200/channel; layers paint black
        // at effective alphas inner 76 / mid 48 / outer 28 (cov
        // 255 * 300/190/110 permille, truncating), giving grays
        // (200*(255-a)+127)/255 = 140 / 162 / 178.
        let bgv = 0x00C8_C8C8;
        let poison = 0xEEEE_EEEE;
        let mut s = TestSink::poisoned(96, 80);
        let r = ClipRect {
            x: 20,
            y: 20,
            w: 40,
            h: 30,
        };
        let full = ClipRect::full(96, 80);
        let bg = |_: i32, _: i32| -> u32 { bgv };
        // Layers (offset 0,+4): outer (10,14,60,50),
        // mid (14,18,52,42), inner (17,21,46,36). So the
        // shadow extends 10px left/right of r ([20,60)), 6px
        // above its top (y=20) and 14px below its bottom
        // (y=50, exclusive). Skip rect (20,24,40,30) =
        // [20,60) x [24,54): cx=40, cy=35, right=60, bottom=50.
        let n = drop_shadow_aa(&mut s, r, &bg, &full);
        assert!(n > 0);
        // South side (the +y offset side), column x=40: the
        // nearest painted probe is y=55 (below r's bottom 50,
        // just south of the skip rect ending at y=54, still
        // deep in all layers) -> inner value; y=58
        // (r_bottom+8) is past the inner layer (ends 57) but
        // deep in mid -> mid value; y=62 is past mid (ends
        // 60) but deep in outer (ends 64) -> outer value.
        let near = s.pixel(40, 55);
        let mid = s.pixel(40, 58);
        let outer = s.pixel(40, 62);
        assert_eq!(near, 0x008C_8C8C);
        assert_eq!(mid, 0x00A2_A2A2);
        assert_eq!(outer, 0x00B2_B2B2);
        let gray = |c: u32| (c >> 16) & 0xFF;
        assert!(gray(near) < gray(mid) && gray(mid) < gray(outer) && gray(outer) < 200);
        // East side (centered now), row y=35: x=62 is just
        // east of r, deep in the inner layer (ends 63) ->
        // inner tier; x=68 (r_right+8) is past mid (ends 66)
        // but deep in outer (ends 70) -> outer tier.
        assert_eq!(s.pixel(62, 35), 0x008C_8C8C);
        assert_eq!(s.pixel(68, 35), 0x00B2_B2B2);
        // West side is symmetric (0 x-offset), row y=35:
        // x=18 is deep in the inner layer (starts 17) ->
        // inner tier; x=12 is past mid (starts 14) but deep
        // in outer (starts 10) -> outer tier.
        assert_eq!(s.pixel(18, 35), 0x008C_8C8C);
        assert_eq!(s.pixel(12, 35), 0x00B2_B2B2);
        // North side, column x=40: y=19 is just above r's
        // top, deep in mid (starts 18, inner starts 21) ->
        // mid tier; y=15 is past mid but deep in outer
        // (starts 14) -> outer tier.
        assert_eq!(s.pixel(40, 19), 0x00A2_A2A2);
        assert_eq!(s.pixel(40, 15), 0x00B2_B2B2);
        // Deep inside r (the centre) lies inside the skipped
        // offset rect: untouched poison, left for the caller
        // to paint the window over. (59, 35) is inside the
        // skip rect too (its last column, x < 60).
        assert_eq!(s.pixel(40, 35), poison);
        assert_eq!(s.pixel(59, 35), poison);
        // Far pixels (past every layer on each side: south
        // of outer's bottom 64, east of its right edge 70,
        // west of its left edge 10, north of its top 14 —
        // incl. (40,12) = r_top-8, beyond the 6px north
        // extension) are untouched poison.
        assert_eq!(s.pixel(80, 35), poison);
        assert_eq!(s.pixel(40, 65), poison);
        assert_eq!(s.pixel(71, 35), poison);
        assert_eq!(s.pixel(9, 35), poison);
        assert_eq!(s.pixel(40, 12), poison);
        assert_eq!(s.pixel(5, 5), poison);
    }

    #[test]
    fn drop_shadow_aa_respects_clip() {
        let bgv = 0x00C8_C8C8;
        let poison = 0xEEEE_EEEE;
        let mut s = TestSink::poisoned(96, 80);
        let r = ClipRect {
            x: 20,
            y: 20,
            w: 40,
            h: 30,
        };
        // Clip cuts the shadow at x=63: the skipped offset
        // rect ends at x=60 and the inner layer ends at
        // x=63, so inner-tier x=62 paints; mid-tier x=64
        // (inner ends 63, mid ends 66) and outer-tier x=68
        // (r_right+8, mid ends 66, outer ends 70) are outside
        // the clip and stay poison.
        let clip = ClipRect {
            x: 0,
            y: 0,
            w: 63,
            h: 80,
        };
        let bg = |_: i32, _: i32| -> u32 { bgv };
        assert!(drop_shadow_aa(&mut s, r, &bg, &clip) > 0);
        assert_eq!(s.pixel(62, 35), 0x008C_8C8C);
        // Centre of r is inside the clip but inside the skip
        // rect: still untouched.
        assert_eq!(s.pixel(40, 35), poison);
        assert_eq!(s.pixel(64, 35), poison);
        assert_eq!(s.pixel(68, 35), poison);
    }
}
