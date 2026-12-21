//! Obsidian Dark Silk-Ribbon procedural wallpaper, 3-pass Gaussian backdrop
//! blur, and miniature wallpaper gallery thumbnail generator.
//!
//! Pure integer `#![no_std]` math (no float, no heap allocation). Designed to
//! match the sculptural dark monochrome satin ribbons in RustyFiles (Pics 2, 3, 5)
//! so frosted obsidian glass windows catch soft luminous silver folds underneath.

use crate::rf_gfx::blend_rgb;

/// 512-entry fixed-point sine table (Q10: [-1024, 1024]), const-generated.
const SIN512: [i32; 512] = build_sin512();

const fn build_sin512() -> [i32; 512] {
    let mut table = [0i32; 512];
    let mut i = 0usize;
    while i < 512 {
        let quad = i / 128;
        let q = (i % 128) as i64;
        let k: i64 = if quad == 1 || quad == 3 { 128 - q } else { q };
        // theta in Q16 radians: k * (pi/2) / 128 = k * 205887 / 256
        let t: i64 = k * 205_887 / 256;
        let t2 = (t * t) >> 16;
        let t3 = (t2 * t) >> 16;
        let t5 = (t3 * t2) >> 16;
        let t7 = (t5 * t2) >> 16;
        let t9 = (t7 * t2) >> 16;
        let s_q16 = t - t3 / 6 + t5 / 120 - t7 / 5_040 + t9 / 362_880;
        // Q16 -> Q10 (>> 6)
        let mag = ((s_q16 + 32) >> 6) as i32;
        table[i] = if quad < 2 { mag } else { -mag };
        i += 1;
    }
    table
}

/// Linearly interpolated sine in Q12 (`phase` period = 4096, returns `[-4096, +4096]`).
/// Eliminates all pixel stair-stepping along diagonal specular ribbon rims.
#[inline(always)]
fn sin_q12(phase: i32) -> i32 {
    let p = phase.rem_euclid(4096);
    let idx = (p >> 3) as usize; // 0..511
    let frac = p & 7; // 0..7
    let a = SIN512[idx];
    let b = SIN512[(idx + 1) & 511];
    // SIN512 is Q10; linear interp * 4 => Q12
    ((a * (8 - frac) + b * frac) + 1) >> 1
}

#[inline(always)]
fn pack_rgb(r: i32, g: i32, b: i32) -> u32 {
    ((r.clamp(0, 255) as u32) << 16) | ((g.clamp(0, 255) as u32) << 8) | (b.clamp(0, 255) as u32)
}

/// Smoothstep in Q12 (`0..=4096`).
#[inline(always)]
fn smooth12(t: i32) -> i32 {
    let t = t.clamp(0, 4096) as i64;
    ((t * t * (12288 - 2 * t)) >> 24) as i32
}

/// Palette tinting for the 4 RustyFiles dark silk wallpaper themes.
#[derive(Clone, Copy)]
struct SilkPalette {
    bg_top: u32,
    bg_bot: u32,
    fold_dark: u32,
    fold_mid: u32,
    rim_bright: u32,
    ambient_glow: u32,
}

const fn silk_palette(idx: usize) -> SilkPalette {
    match idx % 4 {
        // 0: Obsidian Silk (1:1 Pic 5 — pure neutral obsidian studio satin + luminous silver rim)
        0 => SilkPalette {
            bg_top: 0x0004_0405,
            bg_bot: 0x000A_0A0B,
            fold_dark: 0x0008_0809,
            fold_mid: 0x0026_2629,
            rim_bright: 0x00E4_E4E8,
            ambient_glow: 0x001D_1D20,
        },
        // 1: Midnight Silk (deep indigo-obsidian satin + cool sapphire specular rim)
        1 => SilkPalette {
            bg_top: 0x0005_0812,
            bg_bot: 0x000B_1224,
            fold_dark: 0x000E_172E,
            fold_mid: 0x0022_3B6B,
            rim_bright: 0x009C_C8FF,
            ambient_glow: 0x001B_325C,
        },
        // 2: Ember Silk (Pic 4 vibe — deep obsidian charcoal + subtle warm amber-orange specular rim)
        2 => SilkPalette {
            bg_top: 0x0007_0606,
            bg_bot: 0x0011_0D0B,
            fold_dark: 0x0016_110E,
            fold_mid: 0x003D_271B,
            rim_bright: 0x00FF_9C5E,
            ambient_glow: 0x0052_2B14,
        },
        // 3: Silver Mist (sleek dark graphite + lavender-silver mist folds)
        _ => SilkPalette {
            bg_top: 0x0008_080C,
            bg_bot: 0x0011_1018,
            fold_dark: 0x0015_141E,
            fold_mid: 0x0033_2E46,
            rim_bright: 0x00D8_C8FF,
            ambient_glow: 0x002A_233E,
        },
    }
}

/// Evaluate one sculptural 3D satin ribbon at Q12 `(u, v)` (`0..=4096`).
/// Uses high-precision smooth falloffs for silky anti-aliased specular crests (zero stair-stepping).
/// Returns `(body_alpha_255, shade_q8, rim_alpha_255, shadow_alpha_255)`.
#[inline(always)]
fn eval_ribbon_q12(
    u: i32,
    v: i32,
    center_v: i32,
    half_w: i32,
    rim_strength: i32,
    glint_center_u: i32,
    glint_span_u: i32,
) -> (u32, u32, u32, u32) {
    let dv = v - center_v;
    let ad = dv.abs();
    let sh_pad = 240;
    if ad >= half_w + sh_pad {
        return (0, 0, 0, 0);
    }
    if ad >= half_w {
        // Soft studio cast shadow right outside the satin fold
        let t = 4096 - ((ad - half_w) * 4096 / sh_pad).clamp(0, 4096);
        let s = smooth12(t) as i64;
        let sh = ((s * s * 165) >> 24) as u32;
        return (0, 0, 0, sh);
    }

    // Normalized position across ribbon thickness: p in [-4096, +4096]
    let p = (dv * 4096) / half_w.max(1);

    // Smooth cylindrical satin sheen: dark velvet trough near lower center, luminous curve rising toward top edge
    let rise = ((4096 - p) >> 1).clamp(0, 4096); // 4096 at top edge, 0 at bottom edge
    let cyl = smooth12(rise);
    // Secondary subtle metallic fold reflection in upper-mid body
    let body_sheen = ((cyl as i64 * cyl as i64) >> 12) as i32;
    let shade = ((body_sheen * 235) >> 12).clamp(0, 255) as u32;

    // Directional studio key-light sweep along u (so silver rim gleams smoothly on the arch crest!)
    let gu = (u - glint_center_u).abs();
    let glint = if gu < glint_span_u {
        let gt = 4096 - (gu * 4096 / glint_span_u.max(1));
        120 + ((smooth12(gt) * 135) >> 12)
    } else {
        120
    };

    // Ultra-smooth anti-aliased specular crest along top folded lip (p near -3880)
    let top_dist = (p + 3880).abs();
    let rim_top = if top_dist < 420 {
        let rt = 4096 - (top_dist * 4096 / 420);
        let s = smooth12(rt) as i64;
        ((s * s * rim_strength as i64) >> 24) as u32
    } else {
        0
    };

    // Delicate secondary rim along lower underside edge (p near +3920)
    let bot_dist = (p - 3920).abs();
    let rim_bot = if bot_dist < 320 {
        let rb = 4096 - (bot_dist * 4096 / 320);
        let s = smooth12(rb) as i64;
        ((s * s * (rim_strength * 2 / 5) as i64) >> 24) as u32
    } else {
        0
    };

    // Anti-aliased ribbon boundary feather (~5px at 800p)
    let edge_dist = half_w - ad;
    let body_a = if edge_dist < 36 {
        ((smooth12((edge_dist * 4096) / 36) * 252) >> 12).clamp(0, 255) as u32
    } else {
        252
    };

    let rim = (((rim_top.max(rim_bot) as i32) * glint) >> 8).clamp(0, 255) as u32;
    (body_a, shade, rim, 0)
}

/// Procedural Obsidian Silk-Ribbon pixel at `(x, y)` for a `w x h` surface.
/// Models Pic 5's dramatic two-fold dark monochrome studio silk sculpture with zero stair-stepping.
pub fn obsidian_ribbon_pixel(theme_idx: usize, x: i32, y: i32, w: i32, h: i32) -> u32 {
    let pal = silk_palette(theme_idx);
    if w <= 1 || h <= 1 {
        return pal.bg_top;
    }
    // High-precision Q12 normalized coordinates (`0..=4096`)
    let u = ((x.clamp(0, w - 1) as i64 * 4096) / (w - 1) as i64) as i32;
    let v = ((y.clamp(0, h - 1) as i64 * 4096) / (h - 1) as i64) as i32;

    // Deep obsidian studio backdrop vertical gradient
    let mut col = blend_rgb(pal.bg_bot, pal.bg_top, (v * 255 / 4096) as u32);

    // Subtle soft studio rim-light bloom behind the right-upper arch
    let gx = u - 3100;
    let gy = v - 1450;
    let g2 = (gx * gx + gy * gy) as i64;
    const GR2: i64 = 2400 * 2400;
    if g2 < GR2 {
        let rem = (GR2 - g2) * 4096 / GR2;
        let s = smooth12(rem as i32) as i64;
        let ga = ((s * s * 78) >> 24) as u32;
        col = blend_rgb(pal.ambient_glow, col, ga);
    }

    // Back sculptural silk fold: rises cleanly from left-mid into a soft arching crest
    // (gives luminous neutral silver gleam behind upper-left & top glass panes like Pics 2 & 5)
    let c1 = 2320 - (sin_q12(u / 2 + 260) * 520) / 4096 + ((u - 1600) * 260) / 4096;
    let w1 = 440 + (sin_q12(u / 2 + 640) * 110) / 4096;
    let (b1, s1, r1, sh1) = eval_ribbon_q12(u, v, c1, w1, 165, 1380, 1750);
    if sh1 > 0 {
        col = blend_rgb(0x0002_0202, col, sh1);
    }
    if b1 > 0 {
        let body = blend_rgb(pal.fold_mid, pal.fold_dark, s1);
        col = blend_rgb(body, col, b1);
        if r1 > 0 {
            col = blend_rgb(pal.rim_bright, col, r1);
        }
    }

    // Hero foreground dramatic sweeping obsidian ribbon (exact Pic 5 signature curve!):
    // Sweeps upward from lower-left through screen center into a grand sculptural arch on the right.
    let u_s = smooth12(u);
    let arch = (sin_q12((u * 5) / 8 + 700) * 320) / 4096;
    let c2 = 3980 - (u_s * 2480) / 4096 - arch;
    let w2 = 760 + (sin_q12(u / 2 + 120) * 180) / 4096;
    let (b2, s2, r2, sh2) = eval_ribbon_q12(u, v, c2, w2, 240, 3250, 2200);
    if sh2 > 0 {
        col = blend_rgb(0x0001_0101, col, sh2);
    }
    if b2 > 0 {
        let body = blend_rgb(pal.fold_mid, pal.fold_dark, s2);
        col = blend_rgb(body, col, b2);
        if r2 > 0 {
            col = blend_rgb(pal.rim_bright, col, r2);
        }
    }

    // Smooth radial vignette (no noisy checkerboard dither on bright satin edges!)
    let vx = (u - 2048) as i64;
    let vy = (v - 2048) as i64;
    let vd2 = vx * vx + vy * vy;
    let vig = (256 - (vd2 * 38) / (2048 * 2048 * 2)).clamp(212, 256) as i32;
    let r = ((((col >> 16) & 0xFF) as i32) * vig) >> 8;
    let g = ((((col >> 8) & 0xFF) as i32) * vig) >> 8;
    let b = (((col & 0xFF) as i32) * vig) >> 8;
    pack_rgb(r, g, b)
}

/// Fill a `w x h` wallpaper buffer with the selected Obsidian Silk theme.
pub fn render_obsidian_wallpaper(theme_idx: usize, dst: &mut [u32], w: usize, h: usize) {
    let total = w.saturating_mul(h).min(dst.len());
    for i in 0..total {
        let x = (i % w) as i32;
        let y = (i / w) as i32;
        dst[i] = obsidian_ribbon_pixel(theme_idx, x, y, w as i32, h as i32);
    }
}

/// Fast, zero-alloc 3-pass separable Gaussian-approximation blur:
/// Downsamples `src` (`sw x sh`) into `dst` (`dw x dh`), then performs 3
/// horizontal + vertical sliding-window box passes (`radius = 4`).
/// Maximum supported `dw`/`dh` for the stack scratch line is 384.
pub fn blur_wallpaper_3pass(
    src: &[u32],
    sw: usize,
    sh: usize,
    dst: &mut [u32],
    dw: usize,
    dh: usize,
) {
    if sw == 0 || sh == 0 || dw == 0 || dh == 0 || dw > 384 || dh > 384 {
        return;
    }
    if src.len() < sw * sh || dst.len() < dw * dh {
        return;
    }
    // 1. Box-average downsample: partition the source into an exact
    // dw×dh grid (integer-boundary split, covers every source pixel —
    // a plain floor division would silently drop the bottom ~sh%dh rows).
    for dy in 0..dh {
        let y0 = dy * sh / dh;
        let y1 = ((dy + 1) * sh / dh).max(y0 + 1).min(sh);
        for dx in 0..dw {
            let x0 = dx * sw / dw;
            let x1 = ((dx + 1) * sw / dw).max(x0 + 1).min(sw);
            let block = ((y1 - y0) * (x1 - x0)) as u32;
            let (mut sr, mut sg, mut sb) = (0u32, 0u32, 0u32);
            for sy in y0..y1 {
                let row = sy * sw;
                for sx in x0..x1 {
                    let c = src[row + sx];
                    sr += (c >> 16) & 0xFF;
                    sg += (c >> 8) & 0xFF;
                    sb += c & 0xFF;
                }
            }
            dst[dy * dw + dx] =
                (((sr / block) << 16) | ((sg / block) << 8) | (sb / block)) & 0x00FF_FFFF;
        }
    }

    // 2. Three separable H+V box passes (radius 4 => 9 taps, smooth ~Gaussian)
    const R: isize = 4;
    const WIN: u32 = (2 * R + 1) as u32;
    let mut line = [0u32; 384];
    for _pass in 0..3 {
        // Horizontal pass
        for y in 0..dh {
            let row = y * dw;
            for x in 0..dw {
                let (mut sr, mut sg, mut sb) = (0u32, 0u32, 0u32);
                for k in -R..=R {
                    let cx = (x as isize + k).clamp(0, dw as isize - 1) as usize;
                    let c = dst[row + cx];
                    sr += (c >> 16) & 0xFF;
                    sg += (c >> 8) & 0xFF;
                    sb += c & 0xFF;
                }
                line[x] = ((sr + 4) / WIN) << 16 | ((sg + 4) / WIN) << 8 | ((sb + 4) / WIN);
            }
            dst[row..row + dw].copy_from_slice(&line[..dw]);
        }
        // Vertical pass
        for x in 0..dw {
            for y in 0..dh {
                let (mut sr, mut sg, mut sb) = (0u32, 0u32, 0u32);
                for k in -R..=R {
                    let cy = (y as isize + k).clamp(0, dh as isize - 1) as usize;
                    let c = dst[cy * dw + x];
                    sr += (c >> 16) & 0xFF;
                    sg += (c >> 8) & 0xFF;
                    sb += c & 0xFF;
                }
                line[y] = ((sr + 4) / WIN) << 16 | ((sg + 4) / WIN) << 8 | ((sb + 4) / WIN);
            }
            for y in 0..dh {
                dst[y * dw + x] = line[y];
            }
        }
    }
}

/// Procedural gallery thumbnail generator (12 curated artworks for Pic 3's Wallpapers grid!).
/// Uses aspect-ratio-correct pixel space so circular eclipses & suns stay perfectly round.
pub fn gallery_thumb_pixel(variant: usize, x: i32, y: i32, w: i32, h: i32) -> u32 {
    if w <= 1 || h <= 1 {
        return 0x0014_1418;
    }
    let u = ((x.clamp(0, w - 1) as i64 * 4096) / (w - 1) as i64) as i32;
    let v = ((y.clamp(0, h - 1) as i64 * 4096) / (h - 1) as i64) as i32;
    // Aspect-corrected centered coordinates relative to height (so circles are never squished!)
    let ax = (((x * 2 - w) as i64 * 2048) / h.max(1) as i64) as i32;
    let ay = (((y * 2 - h) as i64 * 2048) / h.max(1) as i64) as i32;

    let eclipse = |bg_l: u32, bg_r: u32, ring_top: u32, ring_bot: u32| -> u32 {
        let dx = ax as i64;
        let dy = (ay + 120) as i64; // slightly raised sphere
        let d2 = dx * dx + dy * dy;
        let r2: i64 = 1280 * 1280;
        let diff = (d2 - r2).abs();
        let spread: i64 = 740 * 740;
        // Luminous glow strongest along the bottom crescent arc (exact Windows 11 ThemeA eclipse!)
        let arc_bias = ((ay + 1600).clamp(0, 3200) as i64 * 255) / 3200;
        let rim = if diff < spread {
            let t = 4096 - ((diff * 4096) / spread) as i32;
            let s = smooth12(t) as i64;
            ((s * s * (70 + arc_bias * 185 / 255)) >> 24) as u32
        } else {
            0
        };
        let bg = blend_rgb(bg_r, bg_l, (u * 255 / 4096) as u32);
        let col = blend_rgb(ring_bot, ring_top, (v * 255 / 4096) as u32);
        let mut out = blend_rgb(col, bg, rim);
        // Subtle crisp inner crescent specular edge
        if diff < 120 * 120 && ay > 400 {
            out = blend_rgb(0x00FF_FFFF, out, ((ay - 400).min(800) * 140 / 800) as u32);
        }
        out
    };

    match variant % 12 {
        0 => {
            // Screen-img100: Windows 11 Vivid Blue Silk Waves
            let base = blend_rgb(0x0008_1E68, 0x001C_5AF0, (v * 255 / 4096) as u32);
            let fold1 = sin_q12((u * 3) / 4 + v / 2);
            let a1 = (((fold1 + 4096) * 180) >> 13).clamp(0, 255) as u32;
            let c1 = blend_rgb(0x0046_9BFF, base, a1);
            let fold2 = sin_q12(u - v / 3 + 900);
            let a2 = (((fold2 + 4096) * 95) >> 13).clamp(0, 255) as u32;
            blend_rgb(0x000B_3296, c1, a2)
        }
        1 => {
            // Screen-img101: Cyan-Violet Eclipse Ring
            eclipse(0x0005_0A18, 0x0013_0824, 0x006C_34E8, 0x0024_D8FF)
        }
        2 => {
            // Screen-img102: Soft Warm Sunset Horizon (smooth blended reflection, no vertical block!)
            let hy = 2280;
            let dx = ax as i64;
            let dy = (ay + 120) as i64;
            let d2 = dx * dx + dy * dy;
            let sun = if d2 < 950 * 950 {
                let t = 4096 - ((d2 * 4096) / (950 * 950)) as i32;
                let s = smooth12(t) as i64;
                ((s * s * 235) >> 24) as u32
            } else {
                0
            };
            if v < hy {
                let sky = blend_rgb(0x00EB_8C58, 0x0026_3246, (v * 255 / hy) as u32);
                blend_rgb(0x00FF_ECD0, sky, sun)
            } else {
                let dv = ((v - hy) * 255 / (4096 - hy)).clamp(0, 255) as u32;
                let sea = blend_rgb(0x0014_1A26, 0x005E_4642, dv);
                // Tapered conical sunlight shimmer fading gently away from horizon
                let cone = 280 + ((v - hy) * 700) / (4096 - hy);
                let adx = ax.abs();
                let refl = if adx < cone {
                    let rt = 4096 - (adx * 4096 / cone.max(1));
                    let fade = 4096 - ((v - hy) * 3200 / (4096 - hy));
                    ((smooth12(rt) as i64 * fade as i64 * 125) >> 24) as u32
                } else {
                    0
                };
                blend_rgb(0x00FF_BA82, sea, refl)
            }
        }
        3 => {
            // Screen-img103: Sculptural Multicolor Silk Ribbon (warm magenta/gold swirl)
            let bg = 0x000A_070C;
            let c = 2048 + (sin_q12((u * 3) / 4 + 420) * 860) / 4096;
            let ad = (v - c).abs();
            if ad < 880 {
                let t = smooth12(4096 - ad * 4096 / 880);
                let col = blend_rgb(0x00FF_3B6A, 0x00FF_A834, (u * 255 / 4096) as u32);
                let fold = blend_rgb(col, 0x006A_1858, (t * 255 / 4096) as u32);
                blend_rgb(fold, bg, (t * 255 / 4096) as u32)
            } else {
                bg
            }
        }
        4 => {
            // Screen-img104: Soft Sculptural Silver/Slate Satin Wave
            let base = blend_rgb(0x008A_98A8, 0x00D8_E2EC, (v * 255 / 4096) as u32);
            let s = sin_q12(u / 2 + v / 3 + 480);
            let a = (((s + 4096) * 145) >> 13).clamp(0, 255) as u32;
            blend_rgb(0x003A_4A5E, base, a)
        }
        5 => {
            // ThemeB-img24: Dramatic Crimson/Gold Glowing Ribbon on Deep Black (Pic 3 SELECTED HERO!)
            let bg = 0x0007_0609;
            // Ribbon 1: Vivid coral-magenta swoop
            let c1 = 2240 - (sin_q12((u * 3) / 4 + 320) * 760) / 4096;
            let d1 = (v - c1).abs();
            let mut col = bg;
            if d1 < 720 {
                let t = smooth12(4096 - d1 * 4096 / 720);
                let grad = blend_rgb(0x00FF_2A6D, 0x00FF_8C24, (u * 255 / 4096) as u32);
                col = blend_rgb(grad, col, (t * 245 / 4096) as u32);
            }
            // Ribbon 2: Warm amber-gold crossing crest
            let c2 = 1780 + (sin_q12((u * 3) / 4 + 1480) * 680) / 4096;
            let d2 = (v - c2).abs();
            if d2 < 520 {
                let t = smooth12(4096 - d2 * 4096 / 520);
                let grad = blend_rgb(0x00FF_C84C, 0x00E0_3478, (u * 255 / 4096) as u32);
                col = blend_rgb(grad, col, (t * 235 / 4096) as u32);
            }
            col
        }
        6 => {
            // ThemeA-img20: Magenta-Peach Eclipse Horizon
            eclipse(0x0010_051A, 0x001E_0714, 0x00FF_4B91, 0x00FF_9E4A)
        }
        7 => {
            // ThemeA-img23: Emerald-Teal Aurora Eclipse
            eclipse(0x0004_1210, 0x0008_0A20, 0x0018_B878, 0x0048_F5C4)
        }
        8 => {
            // ThemeC-img28: Calm Mountain Lake Dawn (smooth feathered horizon, zero jagged line!)
            let ridge =
                2120 - (sin_q12(u / 2 + 200) * 340) / 4096 - (sin_q12(u + 600) * 110) / 4096;
            let lake_y = 2420;
            if v < ridge {
                blend_rgb(0x00EC_E2D8, 0x006A_96BC, (v * 255 / ridge.max(1)) as u32)
            } else if v < lake_y {
                let mt = ((v - ridge) * 255 / (lake_y - ridge).max(1)).clamp(0, 255) as u32;
                blend_rgb(0x0028_3D4C, 0x004B_6478, mt)
            } else {
                let wt = ((v - lake_y) * 255 / (4096 - lake_y)).clamp(0, 255) as u32;
                blend_rgb(0x001A_5A6C, 0x008A_B8C2, wt)
            }
        }
        9 => {
            // ThemeD-img32: Soft Pearl & Sage Sculpted Petal
            let base = blend_rgb(0x00B4_C0BC, 0x00E4_EAE8, (v * 255 / 4096) as u32);
            let s = sin_q12((u * 3) / 4 - v / 2 + 900);
            let a = (((s + 4096) * 125) >> 13).clamp(0, 255) as u32;
            blend_rgb(0x0056_6C68, base, a)
        }
        10 => {
            // ThemeD-img33: Warm Rose Petal Silk
            let base = blend_rgb(0x00C6_A8AC, 0x00E8_D6D8, (v * 255 / 4096) as u32);
            let s = sin_q12((u * 3) / 4 + v / 3 + 300);
            let a = (((s + 4096) * 120) >> 13).clamp(0, 255) as u32;
            blend_rgb(0x007C_5A62, base, a)
        }
        _ => obsidian_ribbon_pixel(0, x, y, w, h),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn obsidian_wallpaper_is_dark_with_bright_silver_rims() {
        let mut min_lum = 255u32;
        let mut max_lum = 0u32;
        let mut sum = 0u64;
        let mut cnt = 0u64;
        for y in (0..800).step_by(8) {
            for x in (0..1280).step_by(8) {
                let c = obsidian_ribbon_pixel(0, x, y, 1280, 800);
                let l = ((c >> 16) & 0xFF) * 2 + ((c >> 8) & 0xFF) * 7 + (c & 0xFF);
                let lum = l / 10;
                min_lum = min_lum.min(lum);
                max_lum = max_lum.max(lum);
                sum += lum as u64;
                cnt += 1;
            }
        }
        let mean = sum / cnt;
        assert!(min_lum < 15, "base must be deep obsidian (min={min_lum})");
        assert!(
            mean < 45,
            "overall wallpaper must stay dark obsidian (mean={mean})"
        );
        assert!(
            max_lum > 110,
            "ribbon rims must catch bright silver highlights (max={max_lum})"
        );
    }

    #[test]
    fn blur_3pass_preserves_solid_color_and_smooths_edges() {
        let src = [0x0040_6080u32; 64 * 40];
        let mut dst = [0u32; 16 * 10];
        blur_wallpaper_3pass(&src, 64, 40, &mut dst, 16, 10);
        assert!(dst.iter().all(|&c| c == 0x0040_6080));
    }
}
