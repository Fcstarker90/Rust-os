//! 2D alpha-blending / compositing engine.
//!
//! Semantics are inspired by the Mica/Acrylic material model (translucent
//! surfaces blended over a blurred wallpaper, rounded corners, stepped
//! shadows), but every algorithm here is original, dependency-free
//! `core`-only integer math suitable for a `#![no_std]` kernel/win32k
//! call-site.
//!
//! Color model everywhere: `0x00RRGGBB`, opaque. The top byte of any
//! input color is ignored (masked out); results always have it zero.
//! Alpha is a plain `0..=255` coverage value, not a separate channel
//! stored in the pixel.

#![no_std]

#[cfg(test)]
extern crate std;

/// Minimum sink a drawing routine needs: write one opaque pixel, report size.
///
/// `put_pixel` returns `false` when `(x, y)` is outside the sink (the
/// engine clips anyway, so this is a belt-and-braces check for sinks
/// whose bounds changed, or that were clipped by a parent window).
/// `bounds` returns `(width, height)` in pixels; non-positive values
/// are treated as "empty" by every function in this crate.
pub trait PixelSink {
    fn put_pixel(&mut self, x: i32, y: i32, color: u32) -> bool;
    fn bounds(&self) -> (i32, i32);
}

// ---------------------------------------------------------------------------
// Channel helpers
// ---------------------------------------------------------------------------

const fn red(c: u32) -> u32 {
    (c >> 16) & 0xFF
}

const fn green(c: u32) -> u32 {
    (c >> 8) & 0xFF
}

const fn blue(c: u32) -> u32 {
    c & 0xFF
}

const fn pack(r: u32, g: u32, b: u32) -> u32 {
    ((r & 0xFF) << 16) | ((g & 0xFF) << 8) | (b & 0xFF)
}

const fn blend_channel(dst: u32, src: u32, alpha: u32, inv_alpha: u32) -> u32 {
    // Round to nearest: (src*a + dst*(255-a) + 127) / 255.
    // Max numerator is 255*255 + 127, comfortably inside u32.
    (src * alpha + dst * inv_alpha + 127) / 255
}

/// Blend `src` over `dst` with coverage `alpha` (`0..=255`), per channel.
///
/// Rounding: round-to-nearest via `+127` before the `/255` divide, i.e.
/// `(src*a + dst*(255-a) + 127) / 255` for each of R, G, B. Endpoints are
/// exact: `alpha == 0` returns `dst`, `alpha >= 255` returns `src`
/// (alpha above 255 is clamped to opaque rather than rejected). Both
/// inputs are masked to `0x00RRGGBB`.
pub const fn blend_over(dst: u32, src: u32, alpha: u32) -> u32 {
    if alpha == 0 {
        return dst & 0x00FF_FFFF;
    }
    if alpha >= 255 {
        return src & 0x00FF_FFFF;
    }
    let inv = 255 - alpha;
    pack(
        blend_channel(red(dst), red(src), alpha, inv),
        blend_channel(green(dst), green(src), alpha, inv),
        blend_channel(blue(dst), blue(src), alpha, inv),
    )
}

const fn shade_channel(c: u32, delta: i32) -> u32 {
    let v = c as i32 + delta;
    if v < 0 {
        0
    } else if v > 255 {
        255
    } else {
        v as u32
    }
}

/// Shift every channel of `color` by `delta`, clamping to `0..=255`
/// (saturating, never wrapping). `shade(c, -35)` darkens by 35 per
/// channel; `shade(c, 35)` lightens. The alpha/top byte is masked out.
pub const fn shade(color: u32, delta: i32) -> u32 {
    pack(
        shade_channel(red(color), delta),
        shade_channel(green(color), delta),
        shade_channel(blue(color), delta),
    )
}

// ---------------------------------------------------------------------------
// Clipping
// ---------------------------------------------------------------------------

/// Intersect `[x, x+w) x [y, y+h)` with `[0, bw) x [0, bh)`.
///
/// All arithmetic is `i64` so `x + w` cannot overflow for any `i32`
/// inputs. Returns `(x0, y0, x1, y1)` (exclusive end) or `None` when
/// the intersection is empty (non-positive size or fully off-screen).
fn clip_rect(x: i64, y: i64, w: i64, h: i64, bw: i32, bh: i32) -> Option<(i32, i32, i32, i32)> {
    if w <= 0 || h <= 0 || bw <= 0 || bh <= 0 {
        return None;
    }
    let x0 = x.max(0);
    let y0 = y.max(0);
    let x1 = (x + w).min(bw as i64);
    let y1 = (y + h).min(bh as i64);
    if x1 <= x0 || y1 <= y0 {
        return None;
    }
    Some((x0 as i32, y0 as i32, x1 as i32, y1 as i32))
}

// ---------------------------------------------------------------------------
// Blended rect fill (glass / Acrylic over a backdrop)
// ---------------------------------------------------------------------------

/// Fill a rect by blending `color` at coverage `alpha` over a backdrop
/// supplied per pixel by `bg(x, y)`.
///
/// This is the Acrylic pattern: the caller supplies the already-blurred
/// wallpaper color behind the glass (constant closure for a flat
/// backdrop, or a lookup into a blurred image for the real thing) and
/// each visible pixel becomes `blend_over(bg(x, y), color, alpha)`.
/// `bg` is only consulted for pixels inside both the rect and the sink.
///
/// The rect is clipped to the sink bounds with `i64` math, so extreme
/// coordinates/sizes cannot overflow. Returns the number of pixels
/// actually written (0 for an empty/off-screen rect).
#[allow(clippy::too_many_arguments)]
pub fn fill_rect_blend<S: PixelSink>(
    sink: &mut S,
    x: i32,
    y: i32,
    w: i32,
    h: i32,
    color: u32,
    alpha: u32,
    bg: &dyn Fn(i32, i32) -> u32,
) -> u32 {
    let (bw, bh) = sink.bounds();
    let Some((x0, y0, x1, y1)) = clip_rect(x as i64, y as i64, w as i64, h as i64, bw, bh) else {
        return 0;
    };
    let mut written: u32 = 0;
    for py in y0..y1 {
        for px in x0..x1 {
            let blended = blend_over(bg(px, py), color, alpha);
            if sink.put_pixel(px, py, blended) {
                written += 1;
            }
        }
    }
    written
}

// ---------------------------------------------------------------------------
// Rounded rect fill
// ---------------------------------------------------------------------------

/// Fill a rounded rect with solid `color`, with a one-band darker edge
/// at the corners as a cheap anti-aliasing hint.
///
/// Exact rule (all distances measured in whole pixels from the nearest
/// edge of the *unclipped* rect, so a partially off-screen rect keeps
/// its shape):
///
/// * `radius <= 0`, or a rect too small to hold the radius
///   (`radius` is clamped to `min(w, h) / 2`, which can clamp it to 0):
///   plain square fill, every pixel gets `color`.
/// * Outside the four `r x r` corner squares: `color`.
/// * Inside a corner square, let `ox`/`oy` be the pixel's offsets from
///   the two edges meeting at that corner and `s = ox + oy` (the
///   "offset sum" — a diagonal falloff across the corner square):
///   * `s < max(1, r / 3)` (integer division): cut — nothing is painted;
///   * `max(1, r / 3) <= s < r`: band pixel, painted `shade(color, -18)`;
///   * `s >= r`: fully inside, painted `color`.
///
/// So for `r = 8` the extreme corner triangle (`s < 2`) is cut, the
/// next diagonal band (`2 <= s < 8`) is darkened, and the rest of the
/// corner square is solid. The rect is clipped to the sink bounds.
pub fn fill_rounded_rect<S: PixelSink>(
    sink: &mut S,
    x: i32,
    y: i32,
    w: i32,
    h: i32,
    radius: i32,
    color: u32,
) {
    let (bw, bh) = sink.bounds();
    let Some((x0, y0, x1, y1)) = clip_rect(x as i64, y as i64, w as i64, h as i64, bw, bh) else {
        return;
    };

    // Effective radius: clamp into the rect so corner squares never overlap.
    let r: i64 = if radius <= 0 {
        0
    } else {
        (radius as i64).min((w as i64) / 2).min((h as i64) / 2)
    };

    let band = shade(color, -18);
    let cut_below: i64 = (r / 3).max(1);

    // Original (unclipped) edges, exclusive far edges are x+w / y+h.
    let left_edge = x as i64;
    let top_edge = y as i64;
    let right_edge = x as i64 + w as i64 - 1;
    let bottom_edge = y as i64 + h as i64 - 1;

    for py in y0..y1 {
        for px in x0..x1 {
            if r <= 0 {
                sink.put_pixel(px, py, color);
                continue;
            }
            let from_left = px as i64 - left_edge;
            let from_right = right_edge - px as i64;
            let from_top = py as i64 - top_edge;
            let from_bottom = bottom_edge - py as i64;

            // Offsets within a corner square, if this pixel is in one.
            let corner: Option<(i64, i64)> = if from_left < r && from_top < r {
                Some((from_left, from_top))
            } else if from_right < r && from_top < r {
                Some((from_right, from_top))
            } else if from_left < r && from_bottom < r {
                Some((from_left, from_bottom))
            } else if from_right < r && from_bottom < r {
                Some((from_right, from_bottom))
            } else {
                None
            };

            match corner {
                None => {
                    sink.put_pixel(px, py, color);
                }
                Some((ox, oy)) => {
                    let s = ox + oy;
                    if s < cut_below {
                        // Cut corner: paint nothing.
                    } else if s < r {
                        sink.put_pixel(px, py, band);
                    } else {
                        sink.put_pixel(px, py, color);
                    }
                }
            }
        }
    }
}

// ---------------------------------------------------------------------------
// Vertical 3-stop gradient
// ---------------------------------------------------------------------------

const fn lerp_channel(a: u32, b: u32, t: u32, denom: u32) -> u32 {
    // Round to nearest: (a*(d-t) + b*t + d/2) / d. denom > 0 guaranteed
    // by callers (endpoint guards handle denom == 0).
    (a * (denom - t) + b * t + denom / 2) / denom
}

const fn lerp_color(a: u32, b: u32, t: u32, denom: u32) -> u32 {
    if denom == 0 || t == 0 {
        return a & 0x00FF_FFFF;
    }
    if t >= denom {
        return b & 0x00FF_FFFF;
    }
    pack(
        lerp_channel(red(a), red(b), t, denom),
        lerp_channel(green(a), green(b), t, denom),
        lerp_channel(blue(a), blue(b), t, denom),
    )
}

/// Fill a rect with a vertical 3-stop gradient: `top` at the first row,
/// `mid` at row `h / 2` (integer division), `bot` at the last row.
///
/// Each row is a per-channel linear interpolation with round-to-nearest
/// (`(a*(d-t) + b*t + d/2) / d` over the segment length `d`), written
/// pixel-by-pixel through the sink. Row indices are measured from the
/// *unclipped* rect, so clipping the top off shows the correct slice
/// of the gradient. Special cases: `h == 1` paints the single row
/// `top`; for `h == 2` the rows are `top` then `mid` (`bot` is the
/// unreachable extrapolation past the midpoint stop). Endpoints are
/// exact: the first row is `top`, row `h/2` is `mid`, and (for
/// `h >= 3`) the last row is `bot`.
#[allow(clippy::too_many_arguments)]
pub fn fill_vertical_gradient<S: PixelSink>(
    sink: &mut S,
    x: i32,
    y: i32,
    w: i32,
    h: i32,
    top: u32,
    mid: u32,
    bot: u32,
) {
    let (bw, bh) = sink.bounds();
    let Some((x0, y0, x1, y1)) = clip_rect(x as i64, y as i64, w as i64, h as i64, bw, bh) else {
        return;
    };
    let mid_idx: i64 = (h as i64) / 2;

    for py in y0..y1 {
        let row: i64 = py as i64 - y as i64;
        let color = if h <= 1 {
            top & 0x00FF_FFFF
        } else if row < mid_idx {
            lerp_color(top, mid, row as u32, mid_idx as u32)
        } else if row == mid_idx {
            mid & 0x00FF_FFFF
        } else {
            let denom = (h as i64 - 1 - mid_idx) as u32;
            lerp_color(mid, bot, (row - mid_idx) as u32, denom)
        };
        for px in x0..x1 {
            sink.put_pixel(px, py, color);
        }
    }
}

// ---------------------------------------------------------------------------
// Downscale + separable box blur (wallpaper preparation for Acrylic)
// ---------------------------------------------------------------------------

/// Average of the `fx * fy` source block backing downscaled pixel
/// `(dx, dy)`, per channel, round-to-nearest. Caller guarantees the
/// block is inside `src` (true whenever `fx = sw / dw`, `fy = sh / dh`
/// with positive sizes, since `dw * fx <= sw`).
fn downsampled_at(src: &[u32], sw: i32, fx: i32, fy: i32, dx: i32, dy: i32) -> u32 {
    let mut sum = [0u64; 3];
    let ox = dx * fx;
    let oy = dy * fy;
    for sy in oy..oy + fy {
        let row = (sy * sw) as usize;
        for sx in ox..ox + fx {
            let c = src[row + sx as usize];
            sum[0] += red(c) as u64;
            sum[1] += green(c) as u64;
            sum[2] += blue(c) as u64;
        }
    }
    let count = (fx as u64) * (fy as u64);
    let half = count / 2;
    pack(
        ((sum[0] + half) / count) as u32,
        ((sum[1] + half) / count) as u32,
        ((sum[2] + half) / count) as u32,
    )
}

/// Horizontal radius-2 box blur of the downscaled image at `(dx, dy)`:
/// average of the 5 downscaled taps `dx-2..=dx+2` with coordinates
/// clamped to the edge (replicate). Round-to-nearest.
fn horizontal_blur_at(src: &[u32], sw: i32, fx: i32, fy: i32, dw: i32, dx: i32, dy: i32) -> u32 {
    let mut sum = [0u64; 3];
    for k in -2i32..=2 {
        let cx = (dx + k).clamp(0, dw - 1);
        let c = downsampled_at(src, sw, fx, fy, cx, dy);
        sum[0] += red(c) as u64;
        sum[1] += green(c) as u64;
        sum[2] += blue(c) as u64;
    }
    pack(
        ((sum[0] + 2) / 5) as u32,
        ((sum[1] + 2) / 5) as u32,
        ((sum[2] + 2) / 5) as u32,
    )
}

/// Downsample-average `src` (`sw x sh`) into `dst` (`dw x dh`), then
/// apply one separable box blur of radius 2 (5-tap horizontal pass,
/// then 5-tap vertical pass, each round-to-nearest, edge-clamped)
/// to the small image.
///
/// Downsampling uses the integer factor `fx = sw / dw`, `fy = sh / dh`:
/// each output pixel averages its reading-only `fx * fy` source block
/// (any remainder columns/rows when `sw`/`sh` are not multiples of the
/// factor are ignored). This is the cheap "blur the wallpaper down,
/// then tint it" preparation an Acrylic surface samples.
///
/// Implementation note: the separable passes are evaluated on the fly
/// from the source — a horizontal-blur tap is recomputed from `src`
/// instead of materialising a second small buffer. The result is
/// identical to blur-in-place on the downscaled buffer (including the
/// intermediate rounding between passes), but needs no allocation,
/// which matters in a `no_std` kernel. Cost is
/// `O(dw * dh * 25 * fx * fy)` source reads — fine for wallpaper-sized
/// sources shrunk to thumbnail size, wasteful if `dw * dh` approaches
/// `sw * sh`.
///
/// Defensive contract (never panics, leaves `dst` untouched):
/// any non-positive dimension, an upscale request (`dw > sw` or
/// `dh > sh`), a `src` shorter than `sw * sh`, or a `dst` shorter
/// than `dw * dh` makes the call a no-op. On success only the first
/// `dw * dh` entries of `dst` are written; any tail is preserved.
pub fn box_blur_downscaled(src: &[u32], sw: i32, sh: i32, dst: &mut [u32], dw: i32, dh: i32) {
    if sw <= 0 || sh <= 0 || dw <= 0 || dh <= 0 || dw > sw || dh > sh {
        return;
    }
    let src_needed = (sw as i64) * (sh as i64);
    let dst_needed = (dw as i64) * (dh as i64);
    let (Ok(src_needed), Ok(dst_needed)) =
        (usize::try_from(src_needed), usize::try_from(dst_needed))
    else {
        return;
    };
    if src.len() < src_needed || dst.len() < dst_needed {
        return;
    }

    let fx = sw / dw;
    let fy = sh / dh;

    for dy in 0..dh {
        for dx in 0..dw {
            // Vertical pass over horizontal-blur taps (recomputed).
            let mut sum = [0u64; 3];
            for k in -2i32..=2 {
                let cy = (dy + k).clamp(0, dh - 1);
                let c = horizontal_blur_at(src, sw, fx, fy, dw, dx, cy);
                sum[0] += red(c) as u64;
                sum[1] += green(c) as u64;
                sum[2] += blue(c) as u64;
            }
            let idx = (dy * dw + dx) as usize;
            dst[idx] = pack(
                ((sum[0] + 2) / 5) as u32,
                ((sum[1] + 2) / 5) as u32,
                ((sum[2] + 2) / 5) as u32,
            );
        }
    }
}

// ---------------------------------------------------------------------------
// Stepped drop shadow
// ---------------------------------------------------------------------------

/// Darkest shadow step, adjacent to the shadowed rect.
pub const SHADOW_DARK: u32 = 0x0012_1A26;
/// Middle shadow step.
pub const SHADOW_MID: u32 = 0x0027_3242;
/// Lightest (outermost) shadow step.
pub const SHADOW_LIGHT: u32 = 0x003D_4A5E;

/// Paint a stepped soft-shadow approximation for the rect
/// `(x, y, w, h)`.
///
/// A true blurred shadow needs to blend over the existing backdrop,
/// which [`PixelSink`] cannot read back. Instead this paints three
/// solid offset rects in expanding steps: the rect is first offset by
/// `(dx, dy) = (6, 8)` (down-right, the usual light direction), then
/// expanded by 6 px in [`SHADOW_LIGHT`], by 4 px in [`SHADOW_MID`],
/// and by 2 px in [`SHADOW_DARK`] (outermost painted first, so inner
/// steps overwrite). The hard three-step falloff reads as a soft
/// shadow once the window body itself is drawn over it.
///
/// Pixels inside the original rect are never painted (the window body
/// covers them anyway), which also makes the visible result purely a
/// halo around the rect. Everything is clipped to the sink bounds;
/// a non-positive `w`/`h` paints nothing.
pub fn drop_shadow<S: PixelSink>(sink: &mut S, x: i32, y: i32, w: i32, h: i32) {
    if w <= 0 || h <= 0 {
        return;
    }
    let (bw, bh) = sink.bounds();
    if bw <= 0 || bh <= 0 {
        return;
    }

    // Shadow anchor: the window rect shifted down-right.
    let sx = x as i64 + 6;
    let sy = y as i64 + 8;

    // Original rect (exclusive far edges) — never painted.
    let ox0 = x as i64;
    let oy0 = y as i64;
    let ox1 = x as i64 + w as i64;
    let oy1 = y as i64 + h as i64;

    // Outermost (lightest) first so inner steps overwrite it.
    let layers: [(i64, u32); 3] = [(6, SHADOW_LIGHT), (4, SHADOW_MID), (2, SHADOW_DARK)];
    for (expand, color) in layers {
        let Some((x0, y0, x1, y1)) = clip_rect(
            sx - expand,
            sy - expand,
            w as i64 + 2 * expand,
            h as i64 + 2 * expand,
            bw,
            bh,
        ) else {
            continue;
        };
        for py in y0..y1 {
            for px in x0..x1 {
                let inside = (px as i64) >= ox0
                    && (px as i64) < ox1
                    && (py as i64) >= oy0
                    && (py as i64) < oy1;
                if !inside {
                    sink.put_pixel(px, py, color);
                }
            }
        }
    }
}

// ---------------------------------------------------------------------------
// Tests
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;
    use std::vec::Vec;

    const SENTINEL: u32 = 0x00EE_EE11;

    struct TestSink {
        w: i32,
        h: i32,
        pixels: Vec<u32>,
    }

    impl TestSink {
        fn new(w: i32, h: i32, fill: u32) -> Self {
            TestSink {
                w,
                h,
                pixels: std::vec![fill; (w * h) as usize],
            }
        }

        fn at(&self, x: i32, y: i32) -> u32 {
            self.pixels[(y * self.w + x) as usize]
        }
    }

    impl PixelSink for TestSink {
        fn put_pixel(&mut self, x: i32, y: i32, color: u32) -> bool {
            if x < 0 || y < 0 || x >= self.w || y >= self.h {
                return false;
            }
            self.pixels[(y * self.w + x) as usize] = color & 0x00FF_FFFF;
            true
        }

        fn bounds(&self) -> (i32, i32) {
            (self.w, self.h)
        }
    }

    // -- blend_over --------------------------------------------------------

    #[test]
    fn blend_endpoints_are_exact() {
        assert_eq!(blend_over(0x0010_2030, 0x00A0_B0C0, 0), 0x0010_2030);
        assert_eq!(blend_over(0x0010_2030, 0x00A0_B0C0, 255), 0x00A0_B0C0);
        // Alpha above 255 clamps to opaque, per the documented contract.
        assert_eq!(blend_over(0x0010_2030, 0x00A0_B0C0, 256), 0x00A0_B0C0);
        assert_eq!(blend_over(0x0010_2030, 0x00A0_B0C0, u32::MAX), 0x00A0_B0C0);
        // Top byte of inputs is masked out.
        assert_eq!(blend_over(0xFF10_2030, 0xFFA0_B0C0, 0), 0x0010_2030);
        assert_eq!(blend_over(0xFF10_2030, 0xFFA0_B0C0, 255), 0x00A0_B0C0);
    }

    #[test]
    fn blend_midpoint_exact_values() {
        // Half coverage black -> white rounds to exactly 128 per channel:
        // (255*128 + 0*127 + 127)/255 = 128.
        assert_eq!(blend_over(0x0000_0000, 0x00FF_FFFF, 128), 0x0080_8080);
        // dst (16,32,48), src (160,176,192) at a=128:
        // R (160*128+16*127+127)/255 = 88, G = 104, B = 120.
        assert_eq!(blend_over(0x0010_2030, 0x00A0_B0C0, 128), 0x0058_6878);
        // Quarter coverage: (255*64 + 127)/255 = 64 per channel.
        assert_eq!(blend_over(0x0000_0000, 0x00FF_FFFF, 64), 0x0040_4040);
    }

    #[test]
    fn shade_clamps_each_channel() {
        assert_eq!(shade(0x00A0_B0C0, -35), 0x007D_8D9D);
        assert_eq!(shade(0x000A_141E, -35), 0x0000_0000);
        assert_eq!(shade(0x00F0_F0F0, 35), 0x00FF_FFFF);
        assert_eq!(shade(0xFFA0_B0C0, 0), 0x00A0_B0C0);
    }

    // -- fill_rect_blend ---------------------------------------------------

    #[test]
    fn fill_rect_blend_constant_bg_counts_and_values() {
        let mut sink = TestSink::new(16, 16, SENTINEL);
        let bg = |_: i32, _: i32| 0x0010_2030u32;
        let n = fill_rect_blend(&mut sink, 2, 3, 4, 3, 0x00A0_B0C0, 128, &bg);
        assert_eq!(n, 12);
        for py in 3..6 {
            for px in 2..6 {
                assert_eq!(sink.at(px, py), 0x0058_6878, "pixel ({px},{py})");
            }
        }
        // Outside the rect: untouched.
        assert_eq!(sink.at(1, 3), SENTINEL);
        assert_eq!(sink.at(6, 5), SENTINEL);
        assert_eq!(sink.at(2, 2), SENTINEL);
        assert_eq!(sink.at(5, 6), SENTINEL);
    }

    #[test]
    fn fill_rect_blend_clips_to_bounds() {
        let mut sink = TestSink::new(8, 8, SENTINEL);
        let bg = |x: i32, y: i32| {
            if (x + y) % 2 == 0 {
                0x0000_0000
            } else {
                0x00FF_FFFF
            }
        };
        // Rect spans x=-2..2, y=-1..3; visible part is 2 wide, 3 tall.
        // Alpha 255 => result is the fill color regardless of bg.
        let n = fill_rect_blend(&mut sink, -2, -1, 4, 4, 0x0011_2233, 255, &bg);
        assert_eq!(n, 6);
        assert_eq!(sink.at(0, 0), 0x0011_2233);
        assert_eq!(sink.at(1, 2), 0x0011_2233);
        assert_eq!(sink.at(2, 0), SENTINEL);
        assert_eq!(sink.at(0, 3), SENTINEL);
    }

    #[test]
    fn fill_rect_blend_alpha_zero_and_extreme_coords() {
        let mut sink = TestSink::new(4, 4, SENTINEL);
        let bg = |_: i32, _: i32| 0x0042_4242u32;
        // Alpha 0: pixels become the backdrop color itself.
        let n = fill_rect_blend(&mut sink, 1, 1, 2, 2, 0x00FF_0000, 0, &bg);
        assert_eq!(n, 4);
        assert_eq!(sink.at(1, 1), 0x0042_4242);
        // Extreme coordinates must not overflow (i64 clip math).
        let n = fill_rect_blend(&mut sink, i32::MAX - 1, 0, 10, 10, 0x00FF_0000, 255, &bg);
        assert_eq!(n, 0);
        let n = fill_rect_blend(
            &mut sink,
            i32::MIN,
            i32::MIN,
            i32::MAX,
            i32::MAX,
            0x00FF_0000,
            255,
            &bg,
        );
        // x=-2^31 w=2^31-1 clips to ... x+w=-1 <0, so still nothing visible.
        assert_eq!(n, 0);
        // Zero/negative sizes are no-ops.
        assert_eq!(fill_rect_blend(&mut sink, 0, 0, 0, 4, 0, 255, &bg), 0);
        assert_eq!(fill_rect_blend(&mut sink, 0, 0, 4, -3, 0, 255, &bg), 0);
    }

    // -- fill_rounded_rect ---------------------------------------------------

    #[test]
    fn rounded_rect_cuts_corners_shades_band_fills_interior() {
        let mut sink = TestSink::new(24, 24, SENTINEL);
        let color = 0x00A0_B0C0u32;
        // Rect (2,2,16,16), radius 8: cut s<max(1,8/3)=2, band
        // 2<=s<8, full s>=8. Band is shade(color,-18) = 0x008E9EAE.
        fill_rounded_rect(&mut sink, 2, 2, 16, 16, 8, color);
        // Extreme corner cut.
        assert_eq!(sink.at(2, 2), SENTINEL);
        assert_eq!(sink.at(3, 2), SENTINEL); // s=1
                                             // Band: s=2, s=4 and s=7 get shade(color,-18).
        assert_eq!(sink.at(4, 2), 0x008E_9EAE); // ox2+oy0=2
        assert_eq!(sink.at(3, 5), 0x008E_9EAE); // ox1+oy3=4
        assert_eq!(sink.at(5, 6), 0x008E_9EAE); // ox3+oy4=7
                                                // Just inside the band: s=8 is full color.
        assert_eq!(sink.at(6, 6), color);
        // Interior is full color. With r = w/2 the corner squares span
        // the full top/left edges, so those edge pixels are band pixels:
        // (10,2) has from_right=7, from_top=0, s=7 -> band.
        assert_eq!(sink.at(10, 10), color);
        assert_eq!(sink.at(10, 2), 0x008E_9EAE);
        assert_eq!(sink.at(2, 10), 0x008E_9EAE);
        // Edge pixels outside every corner square (smaller radius) are full.
        let mut sink2 = TestSink::new(28, 20, SENTINEL);
        fill_rounded_rect(&mut sink2, 2, 2, 20, 16, 4, color);
        assert_eq!(sink2.at(11, 2), color); // top edge, non-corner
        assert_eq!(sink2.at(2, 9), color); // left edge, non-corner
                                           // Bottom-right corner is cut symmetrically.
        assert_eq!(sink.at(17, 17), SENTINEL);
        assert_eq!(sink.at(14, 15), 0x008E_9EAE); // from right 3 + bottom 2 = 5
                                                  // Outside the rect entirely.
        assert_eq!(sink.at(1, 10), SENTINEL);
        assert_eq!(sink.at(18, 10), SENTINEL);
    }

    #[test]
    fn rounded_rect_nonpositive_radius_is_square() {
        let mut sink = TestSink::new(10, 10, SENTINEL);
        fill_rounded_rect(&mut sink, 2, 2, 5, 5, 0, 0x0012_3456);
        assert_eq!(sink.at(2, 2), 0x0012_3456);
        assert_eq!(sink.at(6, 6), 0x0012_3456);
        let mut sink = TestSink::new(10, 10, SENTINEL);
        fill_rounded_rect(&mut sink, 2, 2, 5, 5, -7, 0x0012_3456);
        assert_eq!(sink.at(2, 2), 0x0012_3456);
        assert_eq!(sink.at(6, 2), 0x0012_3456);
    }

    #[test]
    fn rounded_rect_radius_clamped_and_clipped() {
        let mut sink = TestSink::new(20, 20, SENTINEL);
        // Radius 100 clamps to min(16,16)/2 = 8. Rect hangs off the
        // top-left; shape follows the unclipped geometry.
        fill_rounded_rect(&mut sink, -4, -4, 16, 16, 100, 0x00A0_B0C0);
        // (0,0): ox=4, oy=4, s=8 >= r -> full.
        assert_eq!(sink.at(0, 0), 0x00A0_B0C0);
        // (11,11) is the rect's bottom-right corner pixel: s=0 -> cut.
        assert_eq!(sink.at(11, 11), SENTINEL);
        // (11,4): from_right=0, from_bottom=7, s=7 -> band.
        assert_eq!(sink.at(11, 4), 0x008E_9EAE);
        // Centre full.
        assert_eq!(sink.at(4, 4), 0x00A0_B0C0);
        // No panic for empty rects.
        fill_rounded_rect(&mut sink, 0, 0, 0, 5, 4, 0x00FF_0000);
        fill_rounded_rect(&mut sink, 0, 0, 5, 0, 4, 0x00FF_0000);
    }

    // -- fill_vertical_gradient ----------------------------------------------

    #[test]
    fn gradient_three_stop_rows_exact() {
        let mut sink = TestSink::new(6, 8, SENTINEL);
        // h=5, mid at row 2. Rows: top, halfway, mid, halfway, bot.
        fill_vertical_gradient(&mut sink, 1, 1, 4, 5, 0x0010_2030, 0x00A0_B0C0, 0x0020_3040);
        assert_eq!(sink.at(1, 1), 0x0010_2030); // row 0: top
        assert_eq!(sink.at(4, 2), 0x0058_6878); // row 1: (top+mid)/2 rounded
        assert_eq!(sink.at(2, 3), 0x00A0_B0C0); // row 2: mid
        assert_eq!(sink.at(3, 4), 0x0060_7080); // row 3: (mid+bot)/2 rounded
        assert_eq!(sink.at(1, 5), 0x0020_3040); // row 4: bot
                                                // Row is uniform across x; outside untouched.
        assert_eq!(sink.at(4, 1), 0x0010_2030);
        assert_eq!(sink.at(0, 1), SENTINEL);
        assert_eq!(sink.at(1, 6), SENTINEL);
    }

    #[test]
    fn gradient_single_row_is_top_and_clip_keeps_phase() {
        let mut sink = TestSink::new(4, 4, SENTINEL);
        fill_vertical_gradient(&mut sink, 0, 0, 4, 1, 0x0011_2233, 0x00AA_BBCC, 0x00FF_FFFF);
        assert_eq!(sink.at(0, 0), 0x0011_2233);
        assert_eq!(sink.at(3, 0), 0x0011_2233);

        // h=3, mid_idx=1. Rect starts at y=-1: visible rows are the
        // mid row (y=0) and bottom row (y=1).
        let mut sink = TestSink::new(4, 4, SENTINEL);
        fill_vertical_gradient(
            &mut sink,
            0,
            -1,
            2,
            3,
            0x0000_0000,
            0x0080_8080,
            0x00FF_FFFF,
        );
        assert_eq!(sink.at(0, 0), 0x0080_8080);
        assert_eq!(sink.at(1, 1), 0x00FF_FFFF);
        assert_eq!(sink.at(0, 2), SENTINEL);
    }

    // -- box_blur_downscaled ---------------------------------------------------

    #[test]
    fn blur_downscale_solid_color_stays_solid() {
        let src = std::vec![0x0030_5070u32; 64]; // 8x8
        let mut dst = std::vec![SENTINEL; 16]; // 4x4
        box_blur_downscaled(&src, 8, 8, &mut dst, 4, 4);
        assert!(dst.iter().all(|&p| p == 0x0030_5070), "dst={dst:08X?}");
    }

    #[test]
    fn blur_gradient_smoothing_exact_samples() {
        // src(x,y) = gray(x*16): 0,16,32,...,112 per column.
        let mut src = Vec::new();
        for _y in 0..8 {
            for x in 0..8u32 {
                let v = x * 16;
                src.push((v << 16) | (v << 8) | v);
            }
        }
        // Downscaled (fx=2) columns: 8, 40, 72, 104.
        // H-blur (r=2, edge clamp): 27, 46, 66, 85. Rows identical,
        // so the V pass preserves them.
        let mut dst = std::vec![SENTINEL; 16];
        box_blur_downscaled(&src, 8, 8, &mut dst, 4, 4);
        let expected_row = [27u32, 46, 66, 85];
        for row in 0..4 {
            for (col, &v) in expected_row.iter().enumerate() {
                let want = (v << 16) | (v << 8) | v;
                assert_eq!(dst[row * 4 + col], want, "dst({col},{row})");
            }
        }
        // Smoothing smoke check: blurred spread (85-27) is strictly
        // inside the downscaled spread (104-8), and monotonic.
        assert!(expected_row[0] > 8 && expected_row[3] < 104);
    }

    #[test]
    fn blur_defensive_mismatched_sizes_do_nothing() {
        let src = std::vec![0x0030_5070u32; 64];
        // dst too small: untouched.
        let mut dst = std::vec![SENTINEL; 3];
        box_blur_downscaled(&src, 8, 8, &mut dst, 4, 4);
        assert!(dst.iter().all(|&p| p == SENTINEL));
        // Upscale request: untouched.
        let mut dst = std::vec![SENTINEL; 256];
        box_blur_downscaled(&src, 8, 8, &mut dst, 16, 16);
        assert!(dst.iter().all(|&p| p == SENTINEL));
        // Short src: untouched.
        let short = std::vec![0u32; 10];
        let mut dst = std::vec![SENTINEL; 16];
        box_blur_downscaled(&short, 8, 8, &mut dst, 4, 4);
        assert!(dst.iter().all(|&p| p == SENTINEL));
        // Non-positive dims: no panic, untouched.
        box_blur_downscaled(&src, 0, 8, &mut dst, 4, 4);
        box_blur_downscaled(&src, 8, 8, &mut dst, 4, -1);
        assert!(dst.iter().all(|&p| p == SENTINEL));
        // Success with an over-long dst: tail preserved.
        let mut dst = std::vec![SENTINEL; 20];
        box_blur_downscaled(&src, 8, 8, &mut dst, 4, 4);
        assert!(dst[..16].iter().all(|&p| p == 0x0030_5070));
        assert!(dst[16..].iter().all(|&p| p == SENTINEL));
    }

    // -- drop_shadow -----------------------------------------------------------

    #[test]
    fn shadow_paints_only_outside_rect_in_steps() {
        let mut sink = TestSink::new(40, 40, SENTINEL);
        // Rect (10,10,16,16); shadow anchor offset (6,8) -> (16,18).
        // Layers: expand6 light (10,12,28x28), expand4 mid (12,14,24x24),
        // expand2 dark (14,16,20x20). Interior of rect never painted.
        drop_shadow(&mut sink, 10, 10, 16, 16);
        // Inside the rect: untouched everywhere.
        assert_eq!(sink.at(18, 18), SENTINEL);
        assert_eq!(sink.at(11, 11), SENTINEL);
        assert_eq!(sink.at(25, 25), SENTINEL);
        // Just right of the rect, within all layers: darkest step.
        assert_eq!(sink.at(26, 18), SHADOW_DARK);
        // Further right: mid step, then light step, then nothing.
        assert_eq!(sink.at(35, 20), SHADOW_MID);
        assert_eq!(sink.at(37, 20), SHADOW_LIGHT);
        assert_eq!(sink.at(38, 20), SENTINEL);
        // Below the rect: mid at y=37, light at y=38..39.
        assert_eq!(sink.at(20, 37), SHADOW_MID);
        assert_eq!(sink.at(20, 38), SHADOW_LIGHT);
        // Above/left of the rect: no shadow (offset pushes it down-right).
        assert_eq!(sink.at(20, 9), SENTINEL);
        assert_eq!(sink.at(9, 20), SENTINEL);
    }

    #[test]
    fn shadow_clipped_and_empty_rects_do_not_panic() {
        let mut sink = TestSink::new(12, 12, SENTINEL);
        // Partially off-screen rect: right/bottom shadow still clipped in.
        drop_shadow(&mut sink, -4, -4, 12, 12);
        assert_eq!(sink.at(0, 0), SENTINEL); // inside original rect
                                             // Empty sizes paint nothing.
        let mut sink = TestSink::new(12, 12, SENTINEL);
        drop_shadow(&mut sink, 2, 2, 0, 8);
        drop_shadow(&mut sink, 2, 2, 8, -1);
        assert!(sink.pixels.iter().all(|&p| p == SENTINEL));
    }
}
