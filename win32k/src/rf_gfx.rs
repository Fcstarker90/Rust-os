//! High-precision `#![no_std]` 2D glass & SDF anti-aliased compositor.
//!
//! Unlike the legacy opaque `fill_rect` helpers, every primitive here reads
//! and alpha-blends directly against the destination `PixelSink` backbuffer:
//! - True Q8 SDF anti-aliased rounded fills (`fill_rounded_rect_blend`)
//! - Crisp 1px Q8 SDF anti-aliased rounded borders (`stroke_rounded_rect_blend`)
//! - Liquid Glass specular top-catch rims (`stroke_rounded_rect_specular`)
//! - Bilinear-sampled frosted Gaussian backdrop panels (`fill_glass_surface`)
//! - Multi-layer feathered elevation shadows (`drop_shadow_blend`)
//! - 8-bit monochrome AA icon tinting & full-color RGBA icon blending
//! - Clipped AA TrueType rendering with automatic ellipsis truncation

use crate::fb::PixelSink;
use crate::gdi::ClipRect;
use crate::rf_icons::{
    app_rgba, file_rgba, mono_mask, AppIcon, FileIcon, MonoIcon, APP_ICON_SIZE, FILE_ICON_SIZE,
    MONO_SIZE,
};

/// Fast per-channel alpha blend `(fg * a + dst * (255 - a) + 127) / 255`.
#[inline(always)]
pub fn blend_rgb(fg: u32, dst: u32, alpha: u32) -> u32 {
    if alpha == 0 {
        return dst & 0x00FF_FFFF;
    }
    if alpha >= 255 {
        return fg & 0x00FF_FFFF;
    }
    let inv = 255 - alpha;
    let r = (((fg >> 16) & 0xFF) * alpha + ((dst >> 16) & 0xFF) * inv + 127) / 255;
    let g = (((fg >> 8) & 0xFF) * alpha + ((dst >> 8) & 0xFF) * inv + 127) / 255;
    let b = ((fg & 0xFF) * alpha + (dst & 0xFF) * inv + 127) / 255;
    (r << 16) | (g << 8) | b
}

/// Read-modify-write blend one pixel directly onto `sink`.
#[inline(always)]
pub fn blend_pixel_dst<S: PixelSink>(sink: &mut S, x: i32, y: i32, fg: u32, alpha: u32) {
    if alpha == 0 {
        return;
    }
    if alpha >= 255 {
        let _ = sink.put_pixel(x, y, fg & 0x00FF_FFFF);
        return;
    }
    let dst = sink.get_pixel(x, y).unwrap_or(0x0010_1014);
    let _ = sink.put_pixel(x, y, blend_rgb(fg, dst, alpha));
}

#[inline(always)]
fn isqrt_u64(n: u64) -> u64 {
    if n < 2 {
        return n;
    }
    let bits = 64 - n.leading_zeros();
    let mut x = 1u64 << ((bits + 1) / 2);
    loop {
        let y = (x + n / x) / 2;
        if y >= x {
            return x;
        }
        x = y;
    }
}

/// Signed distance in Q8 pixels (256 = 1px) to a rounded box.
/// Negative = inside, 0 = boundary, positive = outside.
#[inline(always)]
pub fn rounded_sdf_q8(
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
    if qx <= 0 && qy <= 0 {
        return qx.max(qy) - rad_q8;
    }
    if qy <= 0 {
        return qx - rad_q8;
    }
    if qx <= 0 {
        return qy - rad_q8;
    }
    let len_q8 =
        isqrt_u64((qx as u64).saturating_mul(qx as u64) + (qy as u64).saturating_mul(qy as u64))
            as i64;
    len_q8 - rad_q8
}

#[inline(always)]
fn cov_q8(d_q8: i64) -> u32 {
    128i64.saturating_sub(d_q8).clamp(0, 255) as u32
}

/// Translucent axis-aligned rectangle blended directly over the backbuffer.
pub fn blend_rect<S: PixelSink>(
    sink: &mut S,
    r: ClipRect,
    color: u32,
    alpha: u32,
    clip: &ClipRect,
) {
    if r.is_empty() || alpha == 0 {
        return;
    }
    let fb = ClipRect::full(sink.info().width, sink.info().height);
    let vis = r.intersect(clip).intersect(&fb);
    if vis.is_empty() {
        return;
    }
    if alpha >= 255 {
        sink.fill_rect_fast(vis.x, vis.y, vis.w, vis.h, color & 0x00FF_FFFF);
        return;
    }
    for py in vis.y..vis.y + vis.h {
        for px in vis.x..vis.x + vis.w {
            blend_pixel_dst(sink, px, py, color, alpha);
        }
    }
}

/// Draw a 1px horizontal hairline divider blended directly over the backbuffer.
pub fn draw_hdivider<S: PixelSink>(
    sink: &mut S,
    x: i32,
    y: i32,
    w: i32,
    alpha: u32,
    clip: &ClipRect,
) {
    blend_rect(sink, ClipRect { x, y, w, h: 1 }, 0x00FF_FFFF, alpha, clip);
}

/// Draw a 1px vertical hairline divider blended directly over the backbuffer.
pub fn draw_vdivider<S: PixelSink>(
    sink: &mut S,
    x: i32,
    y: i32,
    h: i32,
    alpha: u32,
    clip: &ClipRect,
) {
    blend_rect(sink, ClipRect { x, y, w: 1, h }, 0x00FF_FFFF, alpha, clip);
}

/// True Q8 SDF anti-aliased rounded rectangle blended directly over the backbuffer.
/// Fast path: middle rows outside the corner bands skip per-pixel SDF evaluation.
pub fn fill_rounded_rect_blend<S: PixelSink>(
    sink: &mut S,
    r: ClipRect,
    radius: i32,
    color: u32,
    alpha: u32,
    clip: &ClipRect,
) {
    if r.is_empty() || alpha == 0 {
        return;
    }
    let fb = ClipRect::full(sink.info().width, sink.info().height);
    let vis = r.intersect(clip).intersect(&fb);
    if vis.is_empty() {
        return;
    }
    let eff_r = radius.clamp(0, r.w.min(r.h) / 2);
    if eff_r <= 0 {
        blend_rect(sink, vis, color, alpha, clip);
        return;
    }
    let rad_q8 = eff_r as i64 * 256;
    let cx_q8 = r.x as i64 * 256 + r.w as i64 * 128;
    let cy_q8 = r.y as i64 * 256 + r.h as i64 * 128;
    let hx_q8 = r.w as i64 * 128;
    let hy_q8 = r.h as i64 * 128;
    let top_end = r.y + eff_r + 1;
    let bot_start = r.y + r.h - eff_r - 1;
    let left_end = r.x + eff_r + 1;
    let right_start = r.x + r.w - eff_r - 1;
    let alpha = alpha.min(255);

    for py in vis.y..vis.y + vis.h {
        let in_y_corner = py < top_end || py >= bot_start;
        if !in_y_corner {
            if alpha == 255 {
                sink.fill_rect_fast(vis.x, py, vis.w, 1, color & 0x00FF_FFFF);
            } else {
                for px in vis.x..vis.x + vis.w {
                    blend_pixel_dst(sink, px, py, color, alpha);
                }
            }
            continue;
        }
        let py_q8 = py as i64 * 256 + 128;
        let x0 = vis.x;
        let x1 = vis.x + vis.w;
        // Left corner band
        let lx1 = x1.min(left_end);
        for px in x0..lx1 {
            let d = rounded_sdf_q8(
                px as i64 * 256 + 128,
                py_q8,
                cx_q8,
                cy_q8,
                hx_q8,
                hy_q8,
                rad_q8,
            );
            let cov = cov_q8(d);
            if cov > 0 {
                let eff = (cov * alpha + 127) / 255;
                blend_pixel_dst(sink, px, py, color, eff);
            }
        }
        // Center full-coverage span
        let mx0 = x0.max(left_end);
        let mx1 = x1.min(right_start);
        if mx1 > mx0 {
            if alpha == 255 {
                sink.fill_rect_fast(mx0, py, mx1 - mx0, 1, color & 0x00FF_FFFF);
            } else {
                for px in mx0..mx1 {
                    blend_pixel_dst(sink, px, py, color, alpha);
                }
            }
        }
        // Right corner band
        let rx0 = x0.max(right_start.max(left_end));
        for px in rx0..x1 {
            let d = rounded_sdf_q8(
                px as i64 * 256 + 128,
                py_q8,
                cx_q8,
                cy_q8,
                hx_q8,
                hy_q8,
                rad_q8,
            );
            let cov = cov_q8(d);
            if cov > 0 {
                let eff = (cov * alpha + 127) / 255;
                blend_pixel_dst(sink, px, py, color, eff);
            }
        }
    }
}

/// Crisp 1px anti-aliased rounded border blended over the backbuffer.
/// Uses exact Q8 SDF shell coverage (`d ∈ [-256, 0]`) on corners and exact 1px spans on straight edges.
pub fn stroke_rounded_rect_blend<S: PixelSink>(
    sink: &mut S,
    r: ClipRect,
    radius: i32,
    color: u32,
    alpha: u32,
    clip: &ClipRect,
) {
    stroke_rounded_rect_specular(sink, r, radius, color, alpha, alpha, alpha, clip);
}

/// Liquid Glass specular 1px rounded border: brighter top catch-light (`top_alpha`)
/// transitioning smoothly down the sides (`side_alpha`) to the bottom (`bot_alpha`).
pub fn stroke_rounded_rect_specular<S: PixelSink>(
    sink: &mut S,
    r: ClipRect,
    radius: i32,
    color: u32,
    top_alpha: u32,
    side_alpha: u32,
    bot_alpha: u32,
    clip: &ClipRect,
) {
    if r.w < 2 || r.h < 2 || (top_alpha == 0 && side_alpha == 0 && bot_alpha == 0) {
        return;
    }
    let fb = ClipRect::full(sink.info().width, sink.info().height);
    let vis = r.intersect(clip).intersect(&fb);
    if vis.is_empty() {
        return;
    }
    let eff_r = radius.clamp(0, r.w.min(r.h) / 2);
    let rad_q8 = eff_r as i64 * 256;
    let cx_q8 = r.x as i64 * 256 + r.w as i64 * 128;
    let cy_q8 = r.y as i64 * 256 + r.h as i64 * 128;
    let hx_q8 = r.w as i64 * 128;
    let hy_q8 = r.h as i64 * 128;

    let top_y = r.y;
    let bot_y = r.y + r.h - 1;
    let left_x = r.x;
    let right_x = r.x + r.w - 1;
    let top_band = r.y + eff_r + 1;
    let bot_band = r.y + r.h - eff_r - 1;
    let left_band = r.x + eff_r + 1;
    let right_band = r.x + r.w - eff_r - 1;

    // Straight top edge (between corners)
    if top_alpha > 0 && top_y >= vis.y && top_y < vis.y + vis.h {
        let sx0 = vis.x.max(left_band);
        let sx1 = (vis.x + vis.w).min(right_band);
        for px in sx0..sx1 {
            blend_pixel_dst(sink, px, top_y, color, top_alpha.min(255));
        }
    }
    // Straight bottom edge
    if bot_alpha > 0 && bot_y >= vis.y && bot_y < vis.y + vis.h && bot_y != top_y {
        let sx0 = vis.x.max(left_band);
        let sx1 = (vis.x + vis.w).min(right_band);
        for px in sx0..sx1 {
            blend_pixel_dst(sink, px, bot_y, color, bot_alpha.min(255));
        }
    }
    // Straight left & right edges
    let sy0 = vis.y.max(top_band);
    let sy1 = (vis.y + vis.h).min(bot_band);
    if side_alpha > 0 && sy1 > sy0 {
        if left_x >= vis.x && left_x < vis.x + vis.w {
            for py in sy0..sy1 {
                blend_pixel_dst(sink, left_x, py, color, side_alpha.min(255));
            }
        }
        if right_x >= vis.x && right_x < vis.x + vis.w && right_x != left_x {
            for py in sy0..sy1 {
                blend_pixel_dst(sink, right_x, py, color, side_alpha.min(255));
            }
        }
    }

    // 4 Corner arcs via exact Q8 SDF 1px ring coverage: outer cov - inner cov (inset 1px).
    let corners = [
        (r.x, r.y, left_band, top_band, top_alpha),
        (right_band, r.y, r.x + r.w, top_band, top_alpha),
        (r.x, bot_band, left_band, r.y + r.h, bot_alpha),
        (right_band, bot_band, r.x + r.w, r.y + r.h, bot_alpha),
    ];
    for (bx0, by0, bx1, by1, corner_a) in corners {
        if corner_a == 0 {
            continue;
        }
        let cx0 = bx0.max(vis.x);
        let cy0 = by0.max(vis.y);
        let cx1 = bx1.min(vis.x + vis.w);
        let cy1 = by1.min(vis.y + vis.h);
        for py in cy0..cy1 {
            let py_q8 = py as i64 * 256 + 128;
            for px in cx0..cx1 {
                let d = rounded_sdf_q8(
                    px as i64 * 256 + 128,
                    py_q8,
                    cx_q8,
                    cy_q8,
                    hx_q8,
                    hy_q8,
                    rad_q8,
                );
                let outer = cov_q8(d);
                if outer == 0 {
                    continue;
                }
                let inner = cov_q8(d + 256); // 1px inward
                let ring = outer.saturating_sub(inner);
                if ring > 0 {
                    let eff = (ring * corner_a.min(255) + 127) / 255;
                    blend_pixel_dst(sink, px, py, color, eff);
                }
            }
        }
    }
}

/// Bilinear sample of a downscaled blurred backdrop (`bw x bh`) mapped onto `fb_w x fb_h`.
/// Eliminates the 4x4 blocky pixel stairs of nearest-neighbor Mica stretching.
#[inline(always)]
pub fn sample_blur_bilinear(
    blur: &[u32],
    bw: i32,
    bh: i32,
    x: i32,
    y: i32,
    fb_w: i32,
    fb_h: i32,
) -> u32 {
    if bw <= 0 || bh <= 0 || fb_w <= 0 || fb_h <= 0 || blur.len() < (bw * bh) as usize {
        return 0x000A_0A0D;
    }
    // Fixed-point Q8 coordinate in blur space.
    let cx = x.clamp(0, fb_w - 1) as i64;
    let cy = y.clamp(0, fb_h - 1) as i64;
    let ux = (cx * (bw as i64 - 1) * 256) / (fb_w as i64 - 1).max(1);
    let uy = (cy * (bh as i64 - 1) * 256) / (fb_h as i64 - 1).max(1);
    bilinear_at_q8(blur, bw, bh, ux, uy)
}

/// Bilinear sample at precomputed Q8 blur-space coordinates
/// (`ux`, `uy` in 1/256 blur pixels). Split out so row-walk
/// callers ([`fill_glass_surface`]) can advance `ux`/`uy`
/// incrementally instead of paying two i64 divisions per pixel
/// (the open/maximize compose hitch under emulation).
#[inline(always)]
fn bilinear_at_q8(blur: &[u32], bw: i32, bh: i32, ux: i64, uy: i64) -> u32 {
    let x0 = (ux >> 8).clamp(0, bw as i64 - 1) as usize;
    let y0 = (uy >> 8).clamp(0, bh as i64 - 1) as usize;
    let x1 = (x0 + 1).min(bw as usize - 1);
    let y1 = (y0 + 1).min(bh as usize - 1);
    let fx = (ux & 0xFF) as u32;
    let fy = (uy & 0xFF) as u32;
    let ifx = 256 - fx;
    let ify = 256 - fy;

    let bw_u = bw as usize;
    let c00 = blur[y0 * bw_u + x0];
    let c10 = blur[y0 * bw_u + x1];
    let c01 = blur[y1 * bw_u + x0];
    let c11 = blur[y1 * bw_u + x1];

    // Separable form: horizontal lerp per row, then vertical —
    // 8 multiplies instead of 12, bit-identical integer result
    // (multiplication distributes exactly over the sums).
    let ch = |shift: u32| -> u32 {
        let top = ((c00 >> shift) & 0xFF) * ifx + ((c10 >> shift) & 0xFF) * fx;
        let bot = ((c01 >> shift) & 0xFF) * ifx + ((c11 >> shift) & 0xFF) * fx;
        ((top * ify + bot * fy + 32768) >> 16).min(255)
    };
    (ch(16) << 16) | (ch(8) << 8) | ch(0)
}

/// Paint a true RustyFiles frosted obsidian glass surface:
/// 1. Bilinear-sampled Gaussian-blurred wallpaper backdrop inside SDF rounded rect
/// 2. Dark obsidian veil (`tint` @ `alpha`) blended cleanly over the blurred backdrop
/// 3. Subtle specular 1px rounded outer border (`top_rim` brighter than sides/bottom)
pub fn fill_glass_surface<S: PixelSink>(
    sink: &mut S,
    r: ClipRect,
    radius: i32,
    tint: u32,
    alpha: u32,
    border_top_alpha: u32,
    border_side_alpha: u32,
    blur: &[u32],
    bw: i32,
    bh: i32,
    clip: &ClipRect,
) {
    if r.is_empty() {
        return;
    }
    let info = *sink.info();
    let fb_w = info.width as i32;
    let fb_h = info.height as i32;
    let fb = ClipRect::full(info.width, info.height);
    let vis = r.intersect(clip).intersect(&fb);
    if vis.is_empty() {
        return;
    }
    let eff_r = radius.clamp(0, r.w.min(r.h) / 2);
    let rad_q8 = eff_r as i64 * 256;
    let cx_q8 = r.x as i64 * 256 + r.w as i64 * 128;
    let cy_q8 = r.y as i64 * 256 + r.h as i64 * 128;
    let hx_q8 = r.w as i64 * 128;
    let hy_q8 = r.h as i64 * 128;
    let top_end = r.y + eff_r + 1;
    let bot_start = r.y + r.h - eff_r - 1;
    let left_end = r.x + eff_r + 1;
    let right_start = r.x + r.w - eff_r - 1;
    let alpha = alpha.min(255);

    // Bilinear backdrop sampling with hoisted divisions: `uy`
    // depends only on the row (one i64 division per row), and
    // `ux` advances by a fixed Q16 step across the row (one
    // division per call + per-row seed). The old per-pixel form
    // paid two i64 divisions per pixel — under TCG emulation that
    // alone cost ~300ms over a maximized/restored glass client
    // (the `slow compose` frames). Walk values differ from the
    // direct form by at most 1 Q8 ulp, invisible under the tint.
    let blur_ok = bw > 0 && bh > 0 && blur.len() >= (bw * bh) as usize;
    let denom_x = (fb_w as i64 - 1).max(1);
    let step16: i64 = if blur_ok {
        ((bw as i64 - 1) * 65536) / denom_x
    } else {
        0
    };
    for py in vis.y..vis.y + vis.h {
        let in_y_corner = py < top_end || py >= bot_start;
        let py_q8 = py as i64 * 256 + 128;
        let uy: i64 = if blur_ok {
            (py as i64 * (bh as i64 - 1) * 256) / (fb_h as i64 - 1).max(1)
        } else {
            0
        };
        let mut ux16: i64 = if blur_ok {
            (vis.x as i64 * (bw as i64 - 1) * 65536) / denom_x
        } else {
            0
        };
        // Source-column runs (upscale case only): the blurred
        // backdrop is sampled once per source column (~4 dest px
        // at 320→1280) with horizontal-nearest / vertical-bilinear
        // sampling, then span-filled. Under the dark glass veil
        // the horizontal interpolation error is ≤ a few LSB —
        // measured invisible in the QA snapshots — while the
        // sampling + blend + write cost drops ~4× (the remaining
        // restore-compose hitch). Corner-band pixels (cov<255)
        // keep exact per-pixel bilinear. Downscale configurations
        // (step ≥ 1 src px/dest px) fall back to per-pixel exact.
        let run_mode = blur_ok && step16 > 0 && step16 <= 65536;
        let mut run_start = vis.x;
        let mut run_sx: i64 = -1;
        let mut run_color: Option<u32> = None;
        for px in vis.x..vis.x + vis.w {
            let cov = if !in_y_corner || (px >= left_end && px < right_start) {
                255
            } else {
                cov_q8(rounded_sdf_q8(
                    px as i64 * 256 + 128,
                    py_q8,
                    cx_q8,
                    cy_q8,
                    hx_q8,
                    hy_q8,
                    rad_q8,
                ))
            };
            let ux_now = ux16;
            ux16 += step16;
            if cov == 0 {
                if let Some(c) = run_color.take() {
                    sink.fill_rect_fast(run_start, py, px - run_start, 1, c);
                    run_sx = -1;
                }
                continue;
            }
            if cov == 255 && run_mode {
                let sx = (ux_now >> 8).clamp(0, bw as i64 - 1);
                if run_color.is_some() && sx == run_sx {
                    continue;
                }
                if let Some(c) = run_color.take() {
                    sink.fill_rect_fast(run_start, py, px - run_start, 1, c);
                }
                let bg = bilinear_at_q8(blur, bw, bh, sx << 8, uy);
                run_color = Some(blend_rgb(tint, bg, alpha));
                run_sx = sx;
                run_start = px;
                continue;
            }
            if let Some(c) = run_color.take() {
                sink.fill_rect_fast(run_start, py, px - run_start, 1, c);
                run_sx = -1;
            }
            let bg = if blur_ok {
                bilinear_at_q8(blur, bw, bh, ux_now >> 8, uy)
            } else {
                0x000A_0A0D
            };
            let glass = blend_rgb(tint, bg, alpha);
            if cov == 255 {
                let _ = sink.put_pixel(px, py, glass);
            } else {
                blend_pixel_dst(sink, px, py, glass, cov);
            }
        }
        if let Some(c) = run_color {
            sink.fill_rect_fast(run_start, py, vis.x + vis.w - run_start, 1, c);
        }
    }

    stroke_rounded_rect_specular(
        sink,
        r,
        eff_r,
        0x00FF_FFFF,
        border_top_alpha,
        border_side_alpha,
        border_side_alpha.saturating_sub(4),
        clip,
    );
}

/// RustyFiles Liquid Glass Pill Lens (exact match for `"Projects"` active sidebar item in Pic 2!):
/// Soft top-to-bottom white translucent gradient (`0.11 -> 0.05`) inside a full pill
/// with a luminous top specular catch-light border.
pub fn fill_glass_pill_lens<S: PixelSink>(sink: &mut S, r: ClipRect, clip: &ClipRect) {
    if r.w < 4 || r.h < 4 {
        return;
    }
    let rad = r.h / 2;
    let fb = ClipRect::full(sink.info().width, sink.info().height);
    let vis = r.intersect(clip).intersect(&fb);
    if vis.is_empty() {
        return;
    }
    let rad_q8 = rad as i64 * 256;
    let cx_q8 = r.x as i64 * 256 + r.w as i64 * 128;
    let cy_q8 = r.y as i64 * 256 + r.h as i64 * 128;
    let hx_q8 = r.w as i64 * 128;
    let hy_q8 = r.h as i64 * 128;
    let h_denom = (r.h - 1).max(1);

    for py in vis.y..vis.y + vis.h {
        let py_q8 = py as i64 * 256 + 128;
        // Pure neutral brushed-glass vertical gloss: 34/255 at top -> 12/255 at bottom (Pic 2!).
        let t = (py - r.y).clamp(0, h_denom);
        let row_a = (34 - (22 * t) / h_denom) as u32;
        for px in vis.x..vis.x + vis.w {
            let d = rounded_sdf_q8(
                px as i64 * 256 + 128,
                py_q8,
                cx_q8,
                cy_q8,
                hx_q8,
                hy_q8,
                rad_q8,
            );
            let cov = cov_q8(d);
            if cov > 0 {
                let eff = (cov * row_a + 127) / 255;
                blend_pixel_dst(sink, px, py, 0x00FF_FFFF, eff);
            }
        }
    }
    stroke_rounded_rect_specular(sink, r, rad, 0x00FF_FFFF, 66, 36, 26, clip);
}

/// Draw a crisp 2x2 centered middot separator (`·`) matching RustyFiles typography.
pub fn draw_middot<S: PixelSink>(
    sink: &mut S,
    cx: i32,
    cy: i32,
    color: u32,
    alpha: u32,
    clip: &ClipRect,
) {
    blend_rect(
        sink,
        ClipRect {
            x: cx - 1,
            y: cy - 1,
            w: 2,
            h: 2,
        },
        color,
        alpha,
        clip,
    );
}

/// Multi-layer feathered pure-black elevation shadow blended directly over the backbuffer.
/// Skips interior pixels of `r` so it is fast even on large windows.
///
/// Single-pass form: the 4 feather layers (expand, alpha) are
/// combined analytically — one SDF evaluation against the base
/// rect per pixel, per-layer coverage from the distance shifted
/// by each layer's expand, combined alpha via
/// `255 − Π(255 − eff_i)` — then one blend per pixel instead of
/// four passes (identical look within rounding; the old 4-pass
/// form cost ~120ms of a restore frame under emulation).
pub fn drop_shadow_blend<S: PixelSink>(
    sink: &mut S,
    r: ClipRect,
    radius: i32,
    dy: i32,
    clip: &ClipRect,
) {
    if r.is_empty() {
        return;
    }
    let fb = ClipRect::full(sink.info().width, sink.info().height);
    // 4 smooth layers (expand px, alpha), outermost to innermost.
    const LAYERS: [(i32, u32); 4] = [(14, 18), (9, 28), (5, 42), (2, 58)];
    let max_expand = LAYERS[0].0;
    // Base rect (shadow caster), shifted down by dy.
    let base = ClipRect {
        x: r.x,
        y: r.y + dy,
        w: r.w,
        h: r.h,
    };
    let outer = ClipRect {
        x: base.x - max_expand,
        y: base.y - max_expand,
        w: base.w + max_expand * 2,
        h: base.h + max_expand * 2,
    };
    let vis = outer.intersect(clip).intersect(&fb);
    if vis.is_empty() {
        return;
    }
    let eff_r = radius.clamp(0, base.w.min(base.h) / 2);
    let rad_q8 = eff_r as i64 * 256;
    let cx_q8 = base.x as i64 * 256 + base.w as i64 * 128;
    let cy_q8 = base.y as i64 * 256 + base.h as i64 * 128;
    let hx_q8 = base.w as i64 * 128;
    let hy_q8 = base.h as i64 * 128;
    // Interior skip zone (inside the base rect, inset by the
    // corner radius): the window body paints over it afterwards.
    let skip_x0 = base.x + eff_r;
    let skip_x1 = base.x + base.w - eff_r;
    let skip_y0 = base.y + eff_r;
    let skip_y1 = base.y + base.h - eff_r;
    for py in vis.y..vis.y + vis.h {
        let py_q8 = py as i64 * 256 + 128;
        let row_skippable = py >= skip_y0 && py < skip_y1;
        for px in vis.x..vis.x + vis.w {
            if row_skippable && px >= skip_x0 && px < skip_x1 {
                continue;
            }
            let d = rounded_sdf_q8(
                px as i64 * 256 + 128,
                py_q8,
                cx_q8,
                cy_q8,
                hx_q8,
                hy_q8,
                rad_q8,
            );
            // Combine layer alphas over a transparent result:
            // keep = Π(255 − eff_i)/255^3-ish accumulated in
            // 255ths with per-layer rounding (matches the old
            // sequential blends within 1 LSB).
            let mut keep: u32 = 255;
            for (expand, alpha) in LAYERS {
                let cov = cov_q8(d - expand as i64 * 256);
                if cov == 0 {
                    continue;
                }
                let eff = (cov * alpha + 127) / 255;
                keep = keep * (255 - eff) / 255;
                if keep == 0 {
                    break;
                }
            }
            let eff = 255 - keep;
            if eff > 0 {
                blend_pixel_dst(sink, px, py, 0x0000_0000, eff);
            }
        }
    }
}

/// Smooth Q8 SDF anti-aliased filled circle blended over the backbuffer.
pub fn fill_circle_blend<S: PixelSink>(
    sink: &mut S,
    cx: i32,
    cy: i32,
    r: i32,
    color: u32,
    alpha: u32,
    clip: &ClipRect,
) {
    if r <= 0 || alpha == 0 {
        return;
    }
    let rect = ClipRect {
        x: cx - r,
        y: cy - r,
        w: r * 2,
        h: r * 2,
    };
    fill_rounded_rect_blend(sink, rect, r, color, alpha, clip);
}

/// Smooth Q8 SDF anti-aliased hollow ring (used for Sidebar Tags dots in Pic 3!).
pub fn stroke_circle_blend<S: PixelSink>(
    sink: &mut S,
    cx: i32,
    cy: i32,
    r: i32,
    color: u32,
    alpha: u32,
    clip: &ClipRect,
) {
    if r <= 1 || alpha == 0 {
        return;
    }
    let rect = ClipRect {
        x: cx - r,
        y: cy - r,
        w: r * 2,
        h: r * 2,
    };
    stroke_rounded_rect_blend(sink, rect, r, color, alpha, clip);
}

/// Blend a 16x16 anti-aliased monochrome Lucide icon in `color` @ `alpha` over backbuffer.
pub fn draw_mono_icon<S: PixelSink>(
    sink: &mut S,
    x: i32,
    y: i32,
    icon: MonoIcon,
    color: u32,
    alpha: u32,
    clip: &ClipRect,
) {
    if alpha == 0 {
        return;
    }
    let mask = mono_mask(icon);
    if mask.len() < MONO_SIZE * MONO_SIZE {
        return;
    }
    let fb = ClipRect::full(sink.info().width, sink.info().height);
    let r = ClipRect {
        x,
        y,
        w: MONO_SIZE as i32,
        h: MONO_SIZE as i32,
    };
    let vis = r.intersect(clip).intersect(&fb);
    if vis.is_empty() {
        return;
    }
    let a = alpha.min(255);
    for py in vis.y..vis.y + vis.h {
        let sy = (py - y) as usize;
        let row = sy * MONO_SIZE;
        for px in vis.x..vis.x + vis.w {
            let sx = (px - x) as usize;
            let cov = mask[row + sx] as u32;
            if cov == 0 {
                continue;
            }
            let eff = if a == 255 { cov } else { (cov * a + 127) / 255 };
            blend_pixel_dst(sink, px, py, color, eff);
        }
    }
}

/// Blend a 16x16 monochrome AA icon scaled bilinearly to `size x size` (e.g. 12px or 14px).
pub fn draw_mono_icon_scaled<S: PixelSink>(
    sink: &mut S,
    x: i32,
    y: i32,
    size: i32,
    icon: MonoIcon,
    color: u32,
    alpha: u32,
    clip: &ClipRect,
) {
    if size == MONO_SIZE as i32 {
        draw_mono_icon(sink, x, y, icon, color, alpha, clip);
        return;
    }
    if size <= 0 || alpha == 0 {
        return;
    }
    let mask = mono_mask(icon);
    if mask.len() < MONO_SIZE * MONO_SIZE {
        return;
    }
    let fb = ClipRect::full(sink.info().width, sink.info().height);
    let r = ClipRect {
        x,
        y,
        w: size,
        h: size,
    };
    let vis = r.intersect(clip).intersect(&fb);
    if vis.is_empty() {
        return;
    }
    let a = alpha.min(255);
    for py in vis.y..vis.y + vis.h {
        let dy = py - y;
        let sy_q8 = ((2 * dy + 1) * (MONO_SIZE as i32) * 128) / size - 128;
        let y0 = (sy_q8 >> 8).clamp(0, MONO_SIZE as i32 - 1) as usize;
        let y1 = (y0 + 1).min(MONO_SIZE - 1);
        let fy = (sy_q8 & 0xFF).max(0) as u32;
        let ify = 256 - fy;
        for px in vis.x..vis.x + vis.w {
            let dx = px - x;
            let sx_q8 = ((2 * dx + 1) * (MONO_SIZE as i32) * 128) / size - 128;
            let x0 = (sx_q8 >> 8).clamp(0, MONO_SIZE as i32 - 1) as usize;
            let x1 = (x0 + 1).min(MONO_SIZE - 1);
            let fx = (sx_q8 & 0xFF).max(0) as u32;
            let ifx = 256 - fx;
            let c00 = mask[y0 * MONO_SIZE + x0] as u32;
            let c10 = mask[y0 * MONO_SIZE + x1] as u32;
            let c01 = mask[y1 * MONO_SIZE + x0] as u32;
            let c11 = mask[y1 * MONO_SIZE + x1] as u32;
            let cov = ((c00 * ifx * ify + c10 * fx * ify + c01 * ifx * fy + c11 * fx * fy + 32768)
                >> 16)
                .min(255);
            if cov == 0 {
                continue;
            }
            let eff = if a == 255 { cov } else { (cov * a + 127) / 255 };
            blend_pixel_dst(sink, px, py, color, eff);
        }
    }
}

/// Blend an RGBA8888 sprite (`sw x sh`) scaled smoothly to `dw x dh` over backbuffer.
pub fn draw_rgba_scaled<S: PixelSink>(
    sink: &mut S,
    x: i32,
    y: i32,
    dw: i32,
    dh: i32,
    rgba: &[u8],
    sw: usize,
    sh: usize,
    alpha_mul: u32,
    clip: &ClipRect,
) {
    if dw <= 0 || dh <= 0 || sw == 0 || sh == 0 || alpha_mul == 0 || rgba.len() < sw * sh * 4 {
        return;
    }
    let fb = ClipRect::full(sink.info().width, sink.info().height);
    let r = ClipRect { x, y, w: dw, h: dh };
    let vis = r.intersect(clip).intersect(&fb);
    if vis.is_empty() {
        return;
    }
    let am = alpha_mul.min(255);
    if dw == sw as i32 && dh == sh as i32 {
        for py in vis.y..vis.y + vis.h {
            let sy = (py - y) as usize;
            for px in vis.x..vis.x + vis.w {
                let sx = (px - x) as usize;
                let off = (sy * sw + sx) * 4;
                let a = rgba[off + 3] as u32;
                if a == 0 {
                    continue;
                }
                let eff = if am == 255 { a } else { (a * am + 127) / 255 };
                let col = ((rgba[off] as u32) << 16)
                    | ((rgba[off + 1] as u32) << 8)
                    | (rgba[off + 2] as u32);
                blend_pixel_dst(sink, px, py, col, eff);
            }
        }
        return;
    }
    for py in vis.y..vis.y + vis.h {
        let dy = py - y;
        let sy_q8 = ((2 * dy + 1) * (sh as i32) * 128) / dh - 128;
        let y0 = (sy_q8 >> 8).clamp(0, sh as i32 - 1) as usize;
        let y1 = (y0 + 1).min(sh - 1);
        let fy = (sy_q8 & 0xFF).max(0) as u32;
        let ify = 256 - fy;
        for px in vis.x..vis.x + vis.w {
            let dx = px - x;
            let sx_q8 = ((2 * dx + 1) * (sw as i32) * 128) / dw - 128;
            let x0 = (sx_q8 >> 8).clamp(0, sw as i32 - 1) as usize;
            let x1 = (x0 + 1).min(sw - 1);
            let fx = (sx_q8 & 0xFF).max(0) as u32;
            let ifx = 256 - fx;
            let w00 = ifx * ify;
            let w10 = fx * ify;
            let w01 = ifx * fy;
            let w11 = fx * fy;
            let o00 = (y0 * sw + x0) * 4;
            let o10 = (y0 * sw + x1) * 4;
            let o01 = (y1 * sw + x0) * 4;
            let o11 = (y1 * sw + x1) * 4;
            let a = (rgba[o00 + 3] as u32 * w00
                + rgba[o10 + 3] as u32 * w10
                + rgba[o01 + 3] as u32 * w01
                + rgba[o11 + 3] as u32 * w11
                + 32768)
                >> 16;
            if a == 0 {
                continue;
            }
            let ch = |c: usize| -> u32 {
                ((rgba[o00 + c] as u32 * w00
                    + rgba[o10 + c] as u32 * w10
                    + rgba[o01 + c] as u32 * w01
                    + rgba[o11 + c] as u32 * w11
                    + 32768)
                    >> 16)
                    .min(255)
            };
            let eff = if am == 255 {
                a.min(255)
            } else {
                (a.min(255) * am + 127) / 255
            };
            let col = (ch(0) << 16) | (ch(1) << 8) | ch(2);
            blend_pixel_dst(sink, px, py, col, eff);
        }
    }
}

pub fn draw_file_icon<S: PixelSink>(
    sink: &mut S,
    x: i32,
    y: i32,
    size: i32,
    icon: FileIcon,
    clip: &ClipRect,
) {
    draw_rgba_scaled(
        sink,
        x,
        y,
        size,
        size,
        file_rgba(icon),
        FILE_ICON_SIZE,
        FILE_ICON_SIZE,
        255,
        clip,
    );
}

pub fn draw_app_icon<S: PixelSink>(
    sink: &mut S,
    x: i32,
    y: i32,
    size: i32,
    icon: AppIcon,
    alpha: u32,
    clip: &ClipRect,
) {
    draw_rgba_scaled(
        sink,
        x,
        y,
        size,
        size,
        app_rgba(icon),
        APP_ICON_SIZE,
        APP_ICON_SIZE,
        alpha,
        clip,
    );
}

/// Clipped `ntfont::BlendSink` adapter directly onto any `win32k::PixelSink`.
struct ClippedFontSink<'a, S: PixelSink> {
    sink: &'a mut S,
    clip: ClipRect,
}

impl<S: PixelSink> ntfont::BlendSink for ClippedFontSink<'_, S> {
    #[inline(always)]
    fn blend_pixel(&mut self, x: i32, y: i32, fg: u32, alpha: u32) {
        if x < self.clip.x
            || y < self.clip.y
            || x >= self.clip.x + self.clip.w
            || y >= self.clip.y + self.clip.h
        {
            return;
        }
        blend_pixel_dst(self.sink, x, y, fg, alpha);
    }

    #[inline(always)]
    fn in_bounds(&self, x: i32, y: i32) -> bool {
        x >= self.clip.x
            && y >= self.clip.y
            && x < self.clip.x + self.clip.w
            && y < self.clip.y + self.clip.h
    }
}

/// Draw anti-aliased Segoe UI / Consolas text strictly clipped to `clip`.
pub fn draw_text_aa_clipped<S: PixelSink>(
    sink: &mut S,
    x: i32,
    y: i32,
    text: &str,
    fg: u32,
    face: ntfont::FontFace,
    clip: &ClipRect,
) -> i32 {
    if text.is_empty() || clip.is_empty() {
        return 0;
    }
    let fb = ClipRect::full(sink.info().width, sink.info().height);
    let vis = clip.intersect(&fb);
    if vis.is_empty() {
        return 0;
    }
    // Off-clip early-out: shaping/rasterizing glyphs that cannot land
    // any pixel is the dominant cost of small-damage repaints (cursor
    // moves over a window re-walked every row's text). The advance
    // return value is preserved for layout callers.
    let advance = ntfont::text_width_aa(text, face);
    let lh = ntfont::line_height_aa(face);
    if x + advance <= vis.x || x >= vis.x + vis.w || y + lh <= vis.y || y >= vis.y + vis.h {
        return advance;
    }
    let mut fs = ClippedFontSink { sink, clip: vis };
    ntfont::draw_text_aa(&mut fs, x, y, text, fg, face)
}

/// Draw text vertically centered inside `rect` at `x`, clipped to `rect ∩ clip`.
pub fn draw_text_vcenter<S: PixelSink>(
    sink: &mut S,
    x: i32,
    rect: ClipRect,
    text: &str,
    fg: u32,
    face: ntfont::FontFace,
    clip: &ClipRect,
) -> i32 {
    let lh = ntfont::line_height_aa(face);
    let y = rect.y + (rect.h - lh) / 2;
    let c = rect.intersect(clip);
    draw_text_aa_clipped(sink, x, y, text, fg, face, &c)
}

/// Draw text truncated with `"..."` if wider than `max_w` pixels.
pub fn draw_text_ellipsis<S: PixelSink>(
    sink: &mut S,
    x: i32,
    y: i32,
    max_w: i32,
    text: &str,
    fg: u32,
    face: ntfont::FontFace,
    clip: &ClipRect,
) -> i32 {
    if max_w <= 0 || text.is_empty() {
        return 0;
    }
    if ntfont::text_width_aa(text, face) <= max_w {
        return draw_text_aa_clipped(sink, x, y, text, fg, face, clip);
    }
    let dots = "...";
    let dw = ntfont::text_width_aa(dots, face);
    let mut buf = [0u8; 64];
    let mut n = 0usize;
    let mut cur_w = 0i32;
    for b in text.bytes() {
        if n + 3 >= buf.len() {
            break;
        }
        let s = [b];
        let cw = ntfont::text_width_aa(core::str::from_utf8(&s).unwrap_or(" "), face);
        if cur_w + cw + dw > max_w {
            break;
        }
        buf[n] = b;
        n += 1;
        cur_w += cw;
    }
    if max_w >= dw && n + 3 <= buf.len() {
        buf[n..n + 3].copy_from_slice(b"...");
        n += 3;
    }
    let out = core::str::from_utf8(&buf[..n]).unwrap_or("");
    draw_text_aa_clipped(sink, x, y, out, fg, face, clip)
}

/// Format byte size into human-readable RustyFiles string (`28 B`, `46.9 KB`, `20.6 MB`, `1.4 GB`).
pub fn format_size_human(bytes: u64, out: &mut [u8; 20]) -> usize {
    fn put_u64(buf: &mut [u8], mut n: usize, mut v: u64) -> usize {
        if v == 0 {
            if n < buf.len() {
                buf[n] = b'0';
                n += 1;
            }
            return n;
        }
        let mut tmp = [0u8; 20];
        let mut t = 0usize;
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
    fn put_str(buf: &mut [u8], mut n: usize, s: &[u8]) -> usize {
        for &c in s {
            if n >= buf.len() {
                break;
            }
            buf[n] = c;
            n += 1;
        }
        n
    }
    if bytes < 1024 {
        let n = put_u64(out, 0, bytes);
        return put_str(out, n, b" B");
    }
    let (unit, denom): (&[u8], u64) = if bytes < 1024 * 1024 {
        (b" KB", 1024)
    } else if bytes < 1024 * 1024 * 1024 {
        (b" MB", 1024 * 1024)
    } else {
        (b" GB", 1024 * 1024 * 1024)
    };
    let tenths = (bytes * 10 + denom / 2) / denom;
    let whole = tenths / 10;
    let frac = tenths % 10;
    let mut n = put_u64(out, 0, whole);
    if whole < 100 {
        n = put_str(out, n, b".");
        n = put_u64(out, n, frac);
    }
    put_str(out, n, unit)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fb::{FramebufferInfo, GopSink};

    #[test]
    fn format_size_human_matches_rustyfiles_style() {
        let mut b = [0u8; 20];
        let n = format_size_human(28, &mut b);
        assert_eq!(&b[..n], b"28 B");
        let n = format_size_human(48_054, &mut b);
        assert_eq!(&b[..n], b"46.9 KB");
        let n = format_size_human(21_600_665, &mut b);
        assert_eq!(&b[..n], b"20.6 MB");
    }

    #[test]
    fn rounded_rect_and_border_blend_cleanly_over_backbuffer() {
        let info = FramebufferInfo::new(0x1000, 64, 64, 64 * 4, 32, 1).unwrap();
        let mut mem = [0u8; 64 * 64 * 4];
        let mut sink = GopSink::new(info, &mut mem).unwrap();
        let full = ClipRect::full(64, 64);
        sink.fill_rect_fast(0, 0, 64, 64, 0x0010_1014);
        let r = ClipRect {
            x: 8,
            y: 8,
            w: 48,
            h: 32,
        };
        fill_rounded_rect_blend(&mut sink, r, 10, 0x00FF_FFFF, 30, &full);
        stroke_rounded_rect_specular(&mut sink, r, 10, 0x00FF_FFFF, 60, 30, 20, &full);
        // Center is brighter than base #101014
        let mid = sink.get_pixel(32, 24).unwrap();
        assert!((mid & 0xFF) > 0x14);
        // Outer corner (8,8) is cut and stays untouched base
        assert_eq!(sink.get_pixel(8, 8).unwrap(), 0x0010_1014);
        // Top border center is brighter than interior
        let top_edge = sink.get_pixel(32, 8).unwrap();
        assert!((top_edge & 0xFF) > (mid & 0xFF));
    }
}
