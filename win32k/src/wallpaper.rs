//! Procedural Bloom-style desktop wallpaper and a bounded BMP decoder.
//!
//! Everything in this module is `core`-only integer math: no floating
//! point, no allocation, no panics on untrusted input. It is written to
//! be usable both inside the `#[no_std]` `win32k` crate and standalone
//! (`rustc --edition 2021 --test win32k/src/wallpaper.rs`).
//!
//! Pixel format everywhere is `0x00RRGGBB` (top byte always zero).
//!
//! # Bloom renderer
//!
//! [`bloom_color`] evaluates a vertical gradient base plus three
//! flowing diagonal ribbons. Ribbon fields are sine waves of the
//! normalized `(x, y)` position, with a second sine perturbing the
//! phase so the bands curve instead of running straight. Sines come
//! from [`SIN_TABLE`], a 256-entry table (one entry per 1/256 turn,
//! Q8 fixed point, range `[-256, 256]`) generated at compile time by
//! a Taylor-series `const fn` — see `build_sin_table`.
//!
//! Depth post-processing (identical for every theme at a given
//! pixel, integer-only, see [`bloom_color`]): the blended color is
//! first scaled by a radial vignette and then lifted by a soft glow.
//! With normalized coordinates `un, vn ∈ 0..=255`, the vignette
//! factor (Q8) is `256 − 48·d²/130050` (integer division, clamped),
//! where `d² = (2un−255)² + (2vn−255)²` ranges over `0..=130050` —
//! i.e. `256` at the center falling monotonically to `208` at the
//! corners (`232` at edge midpoints). The glow adds, per channel,
//! `30·((R²−g²)/R²)²` (truncating integer division, `0` outside),
//! where `g² = (un−82)² + (vn−71)²` is the squared distance from
//! the focal point `(82, 71)` ≈ `(0.32w, 0.28h)` in normalized
//! coordinates and `R = 128`; the addition is clamped to `255` by
//! channel packing. Both fields vary by <1 unit per adjacent pixel
//! at render sizes, so adjacency continuity is preserved.
//!
//! Ribbon definition (crisper bands, darker gaps): ribbon weights
//! use a *squared* smoothstep with a raised threshold (see
//! [`ribbon_weight`]), so the luminous core of each band is a
//! thinner ribbon than the raw sine lobe — half-weight now sits
//! at `sin ≈ 0.73` instead of `sin ≈ 0.5` — and a narrow crest
//! highlight ([`ribbon_crest_edge`], an extra capped blend toward
//! ribbon 3 along the `s1` crest, where `sin` is near its peak)
//! draws a thin bright edge down the main diagonal ribbon. The
//! edge color is the palette's crest component — ribbon 3 for
//! BloomLight/MidnightAurora/SunsetGlass, and bright cyan
//! `#38BDF8` for BloomDark — so every blend stays a convex
//! combination of palette components, but the cyan crest breaks
//! the old componentwise luminance bound (see below).
//!
//! Palette invariant (mean-luminance ordering): `BloomDark` is
//! now a full-color Windows 11 Dark Bloom — deep midnight-navy
//! base `#060B19` (~10.9) → `#0A1428` (~19.3) with sapphire
//! `#0F52BA` ribbon 1 (~75.3), electric blue `#1E90FF` ribbon 2
//! (~127.8), violet `#6366F1` ribbon 3 (~111.4) and a cyan
//! `#38BDF8` crest (~165.0, luminance `0.2126R + 0.7152G +
//! 0.0722B`) along ribbon 1's crest. The old *pointwise*
//! dark < light invariant CANNOT be retained: cyan's luminance
//! (≈165) sits within ~3 units of BloomLight's dimmest component
//! (≈168.2), a gap far smaller than the sequential-rounding /
//! vignette / 255-clamp losses in the pipeline, so component
//! bounds no longer prove dark < light at every pixel — a
//! cyan-crested dark pixel near the focal glow is not covered by
//! any such proof. The invariant is instead a *mean*-luminance
//! ordering over the rendered image: BloomDark's sampled mean
//! luminance is below BloomLight's sampled mean luminance. That
//! holds with a wide margin because the navy base (luminance
//! ~11–19) dominates the canvas area, the ribbons are sharpened
//! localized bands under strength caps (165/140/115 of 256) and
//! the cyan crest is a thin capped edge (64/256 along the `s1`
//! crest only), while every BloomLight component has luminance
//! >= ~168 before post-processing. The theme-independent
//! vignette/glow post-processing is unchanged and applies
//! identically to both themes at a given pixel, so it introduces
//! no theme bias into the ordering (apart from small 255-clamp
//! losses on bright themes). The ordering is pinned by
//! `bloom_dark_mean_luminance_below_light` over a sampling grid;
//! the former pointwise grid assertion and the sampled dark
//! maximum bound are gone (the latter survives only as a loose
//! sanity ceiling — see `bloom_dark_relaxed_luminance_ceiling_with_glow`).
//!
//! # BMP decoder (bounded subset)
//!
//! [`parse_bmp_header`] accepts only uncompressed (`BI_RGB = 0`)
//! 24- or 32-bpp BMPs with a 40-byte `BITMAPINFOHEADER`, positive
//! width, and either bottom-up (positive height) or top-down
//! (negative height) row order. Row stride includes the BMP-spec
//! padding of each row to a 4-byte boundary. Header validation
//! checks `data_offset` lies within the buffer; pixel access
//! ([`bmp_pixel`], [`decode_bmp_scaled`]) re-checks every byte range
//! so a payload truncated mid-image yields `None`/partial output
//! instead of a panic.
//!
//! `BmpInfo` carries one field beyond the minimal
//! `{width, height, top_down, data_offset, row_stride}` set:
//! `bpp`. It cannot be recovered from `row_stride` alone — for
//! widths 1..=3 the padded 24-bpp stride equals the 32-bpp stride
//! (e.g. width 2: both are 8) — so the parsed bit depth is recorded
//! explicitly. Manually built `BmpInfo`s with `bpp == 0` fall back
//! to stride inference (24-bpp preferred on the ambiguous strides).

/// Wallpaper width in pixels for [`render_bloom`].
pub const WALLPAPER_W: i32 = 1280;
/// Wallpaper height in pixels for [`render_bloom`].
pub const WALLPAPER_H: i32 = 800;

/// Named Bloom wallpaper palettes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WallpaperTheme {
    /// Deep midnight-navy base (top `#060B19`) with full-color
    /// sapphire/electric-blue/violet ribbons and a cyan crest
    /// (Windows 11 Dark Bloom-style).
    BloomDark,
    /// Pale base (top `#DCE9F5`) with soft blue/violet/cyan ribbons.
    BloomLight,
    /// Dark teal base with teal/green/violet aurora ribbons.
    MidnightAurora,
    /// Indigo base with amber/rose/violet sunset ribbons.
    SunsetGlass,
}

/// All wallpaper themes, in declaration order.
pub const WALLPAPER_THEMES: [WallpaperTheme; 4] = [
    WallpaperTheme::BloomDark,
    WallpaperTheme::BloomLight,
    WallpaperTheme::MidnightAurora,
    WallpaperTheme::SunsetGlass,
];

// ---------------------------------------------------------------------
// Fixed-point sine table (256 entries, Q8, generated const)
// ---------------------------------------------------------------------

/// `sin(phase * 2π / 256) * 256` for `phase` in `0..256`, generated
/// at compile time. Only the first quadrant is evaluated (Taylor
/// series); the other quadrants follow by symmetry/sign, so the
/// table is seamless at the quadrant joins.
const SIN_TABLE: [i32; 256] = build_sin_table();

const fn build_sin_table() -> [i32; 256] {
    let mut table = [0i32; 256];
    let mut i = 0usize;
    while i < 256 {
        let quad = i / 64; // 0..=3
        let q = (i % 64) as i64;
        // Step within the quadrant, in units of (π/2)/64; odd
        // quadrants measure back from the far edge so that
        // sin(π − θ) and sin(2π − θ) reuse the same magnitudes.
        let k: i64 = if quad == 1 || quad == 3 { 64 - q } else { q };
        // θ in Q16 radians: k · (π/2)/64 = k · π_Q16 / 128,
        // π_Q16 = 205887 (π · 65536 = 205887.4…, truncated).
        let t: i64 = k * 205_887 / 128;
        // Powers in Q16: t², t³, t⁵, t⁷, t⁹ (dimensionless).
        let t2 = (t * t) >> 16;
        let t3 = (t2 * t) >> 16;
        let t5 = (t3 * t2) >> 16;
        let t7 = (t5 * t2) >> 16;
        let t9 = (t7 * t2) >> 16;
        // sin θ ≈ θ − θ³/3! + θ⁵/5! − θ⁷/7! + θ⁹/9!  (Q16).
        // At θ = π/2 the first omitted term is ~3.6e-6, far below
        // the Q8 output quantum (1/256 ≈ 3.9e-3).
        let s_q16 = t - t3 / 6 + t5 / 120 - t7 / 5_040 + t9 / 362_880;
        // Q16 → Q8 with rounding (s_q16 ≥ 0 here by construction).
        let mag = ((s_q16 + 128) >> 8) as i32;
        table[i] = if quad < 2 { mag } else { -mag };
        i += 1;
    }
    table
}

/// Sine of `phase / 256` of a full turn, Q8 (`[-256, 256]`).
/// Any `i32` phase is accepted; it wraps modulo one turn.
fn sin256(phase: i32) -> i32 {
    SIN_TABLE[phase.rem_euclid(256) as usize]
}

/// Cosine of `phase / 256` of a full turn, Q8.
fn cos256(phase: i32) -> i32 {
    sin256(phase.wrapping_add(64))
}

// ---------------------------------------------------------------------
// Color helpers (all channels i32, clamped to 0..=255 on pack)
// ---------------------------------------------------------------------

fn pack_rgb(r: i32, g: i32, b: i32) -> u32 {
    ((r.clamp(0, 255) as u32) << 16) | ((g.clamp(0, 255) as u32) << 8) | (b.clamp(0, 255) as u32)
}

/// Blend `a → b` by `t` in Q8 (`0` = a, `256` = b), per channel.
fn mix_color(a: u32, b: u32, t: i32) -> u32 {
    let t = t.clamp(0, 256);
    let mix = |x: u32, y: u32| -> i32 { ((x as i32) * (256 - t) + (y as i32) * t + 128) >> 8 };
    pack_rgb(
        mix((a >> 16) & 0xFF, (b >> 16) & 0xFF),
        mix((a >> 8) & 0xFF, (b >> 8) & 0xFF),
        mix(a & 0xFF, b & 0xFF),
    )
}

/// Relative luminance scaled to `0..=255`-ish (Rec. 709 weights,
/// integer). Used by tests and documented invariants only.
#[cfg(test)]
fn luminance(c: u32) -> i32 {
    let r = ((c >> 16) & 0xFF) as i32;
    let g = ((c >> 8) & 0xFF) as i32;
    let b = (c & 0xFF) as i32;
    (2126 * r + 7152 * g + 722 * b) / 10_000
}

/// Ribbon weight (`0..=256`) from a Q8 sine value: zero below the
/// band threshold, rising smoothly to full at the peak, so ribbons
/// are localized flowing bands rather than stripes and neighboring
/// pixels stay close (C0-continuous everywhere).
///
/// Sharpened definition: the threshold is raised (`s <= 64`, i.e.
/// `sin <= 0.25`, contributes nothing) and the smoothstep is
/// *squared*, so the luminous core is a thin ribbon rather than a
/// broad wash — half-weight now sits at `sin ≈ 0.73` (weight
/// `ss²/256 = 128` ⇒ `ss ≈ 181` ⇒ `t ≈ 164` ⇒ `s ≈ 187`), where
/// the plain smoothstep crossed half-weight at `sin = 0.5`. The
/// squaring raises the maximum slope only modestly (≈1.97 vs 1.5
/// in normalized terms, attained near `t ≈ 0.68`), and sine values
/// change by only a few Q8 units per adjacent pixel at render
/// sizes, so the <40/channel adjacency invariant is preserved
/// (pinned by `bloom_continuity_adjacent_pixels`).
fn ribbon_weight(s: i32) -> i32 {
    // Stretch s ∈ [64, 256] onto t ∈ [0, 256], clamped.
    let t = ((s - 64) * 256 / 192).clamp(0, 256);
    // Smoothstep t²(768 − 2t) / 256² in Q8, then squared (Q8 again)
    // to narrow the luminous core and deepen the gaps.
    let ss = ((t * t * (768 - 2 * t)) / 65_536).clamp(0, 256);
    (ss * ss / 256).clamp(0, 256)
}

/// Crest-highlight weight (`0..=256`) for the thin bright edge
/// along a ribbon crest: the ribbon sine `s` must be near its peak
/// (`sin ≈ 1`). Zero for `s <= 224` (`sin <= 0.875`), rising
/// linearly to full at `s = 256`, then squared so the bright core
/// is narrower than the support band (half of full weight at
/// `s ≈ 247`, i.e. within ~11 sine-phase units of the crest —
/// roughly 30 px across at 1280×800, ~8 px at 320×200).
///
/// Used in [`bloom_color`] as an extra capped blend toward the
/// palette crest color along the `s1` (main diagonal) crest,
/// capped at 64/256 so it reads as an edge, not a wash (ribbon 3
/// for every theme except BloomDark, whose crest is cyan
/// `#38BDF8`, luminance ≈165). Because the sine is flat near
/// its peak, even the squared term changes slowly per pixel, so
/// adjacency continuity holds. The cyan crest is precisely why
/// the old pointwise dark < light component bound was replaced
/// by a mean-luminance ordering (module docs).
fn ribbon_crest_edge(s: i32) -> i32 {
    // Stretch s ∈ [224, 256] onto e ∈ [0, 256], clamped, then square.
    let e = ((s - 224) * 256 / 32).clamp(0, 256);
    (e * e / 256).clamp(0, 256)
}

// ---------------------------------------------------------------------
// Depth post-processing: vignette + focal glow (integer-only)
// ---------------------------------------------------------------------

/// Vignette scale factor (Q8) for normalized coordinates
/// `un, vn ∈ 0..=255`: `256` at the center, `232` at edge
/// midpoints, `208` at the corners. `dx = 2un−255` and
/// `dy = 2vn−255` span `−255..=255`, so
/// `d2 = dx² + dy² ∈ 0..=130050` (= `2·255²`, attained only at the
/// corners) and the factor falls linearly in `d2`:
/// `256 − 48·d2/130050` (truncating i64 division, result clamped
/// to `208..=256` defensively — the clamp is inactive in range).
/// Monotonic in radial distance, and it changes by <1 Q8 unit
/// per adjacent pixel at render sizes, so it cannot break the
/// <40/channel adjacency-continuity invariant.
fn vignette_factor_q8(un: i32, vn: i32) -> i32 {
    let dx = 2 * un as i64 - 255;
    let dy = 2 * vn as i64 - 255;
    let d2 = dx * dx + dy * dy; // 0..=130_050 for in-range inputs
    (256 - 48 * d2 / 130_050).clamp(208, 256) as i32
}

/// Soft-glow addition (`0..=30`, same for every channel and every
/// theme) for normalized coordinates `un, vn ∈ 0..=255`: a squared
/// radial falloff around the focal point `(82, 71)` (≈
/// `(0.32w, 0.28h)`), reaching `+30` at the focal point and `0` at
/// normalized distance `>= 128`:
/// `30·((R²−g²)/R²)²` with `R² = 128² = 16384` (truncating i64
/// division; the squared falloff has zero slope at the rim, so
/// the glow edge is seamless and adjacency steps stay <1). The
/// cap was raised 22 → 30 for a stronger focal lift; the glow is
/// identical for every theme at a given pixel, so it does not
/// disturb the themes' mean-luminance ordering except for small
/// 255-clamp losses on bright themes (see module docs).
fn glow_amount(un: i32, vn: i32) -> i32 {
    const R2: i64 = 128 * 128;
    let gx = un as i64 - 82;
    let gy = vn as i64 - 71;
    let g2 = gx * gx + gy * gy;
    if g2 >= R2 {
        0
    } else {
        let rem = R2 - g2;
        (30 * rem * rem / (R2 * R2)) as i32
    }
}

/// Apply the depth post-processing to a blended Bloom color:
/// scale every channel by [`vignette_factor_q8`], then add
/// [`glow_amount`] to every channel (255-clamped by
/// [`pack_rgb`]). Identical for every theme at the same
/// `(un, vn)`, so the depth stage itself introduces no theme
/// bias into the mean-luminance ordering (see module docs).
/// No float, no allocation.
fn apply_bloom_depth(color: u32, un: i32, vn: i32) -> u32 {
    let f = vignette_factor_q8(un, vn);
    let g = glow_amount(un, vn);
    let scale = |ch: u32| ((ch as i32 * f + 128) >> 8) + g;
    pack_rgb(
        scale((color >> 16) & 0xFF),
        scale((color >> 8) & 0xFF),
        scale(color & 0xFF),
    )
}

// ---------------------------------------------------------------------
// Bloom palettes and renderer
// ---------------------------------------------------------------------

struct Palette {
    base_top: u32,
    base_bottom: u32,
    ribbon1: u32,
    ribbon2: u32,
    ribbon3: u32,
    /// Crest/edge highlight color blended along ribbon 1's crest
    /// (ribbon 3 for every theme except BloomDark, whose crest is
    /// bright cyan — see the module docs).
    crest: u32,
}

const fn palette(theme: WallpaperTheme) -> Palette {
    match theme {
        WallpaperTheme::BloomDark => Palette {
            // Full-color Windows 11 Dark Bloom: deep midnight-navy
            // base — the two-stop gradient passes through #081021
            // at mid-height — with saturated sapphire / electric
            // blue / violet ribbons and a bright cyan crest.
            // Rec.709 luminances (0.2126R+0.7152G+0.0722B):
            // base #060B19 ≈ 10.9 / #0A1428 ≈ 19.3, ribbon1
            // sapphire #0F52BA ≈ 75.3, ribbon2 electric blue
            // #1E90FF ≈ 127.8, ribbon3 violet #6366F1 ≈ 111.4,
            // crest cyan #38BDF8 ≈ 165.0. The cyan crest sits
            // within ~3 luminance units of BloomLight's dimmest
            // component, so no pointwise dark < light bound is
            // claimed any more — the invariant is the sampled
            // mean-luminance ordering (module docs). Ribbon caps
            // in `bloom_color` are unchanged (165/140/115, crest
            // 64): against the navy base the capped blends read as
            // saturated color bands, and because the crest sits on
            // the sapphire-heavy main (s1) ribbon, even the capped
            // 25% cyan edge is clearly visible as a bright-cyan
            // line down the diagonal.
            base_top: 0x0006_0B19,    // #060B19 deep navy, lum ≈ 10.9
            base_bottom: 0x000A_1428, // #0A1428 navy, lum ≈ 19.3
            ribbon1: 0x000F_52BA,     // sapphire, lum ≈ 75.3
            ribbon2: 0x001E_90FF,     // electric blue, lum ≈ 127.8
            ribbon3: 0x0063_66F1,     // violet, lum ≈ 111.4
            crest: 0x0038_BDF8,       // cyan crest/edge, lum ≈ 165.0
        },
        WallpaperTheme::BloomLight => Palette {
            base_top: 0x00DC_E9F5, // #DCE9F5 pale
            base_bottom: 0x00BF_D7EE,
            ribbon1: 0x0079_B4E6, // soft blue, lum ≈ 171
            ribbon2: 0x00B4_9DF5, // soft violet, lum ≈ 168
            ribbon3: 0x0082_D3EA, // soft cyan, lum ≈ 195
            crest: 0x0082_D3EA,   // = ribbon3 (rendering unchanged)
        },
        WallpaperTheme::MidnightAurora => Palette {
            base_top: 0x0004_231E,    // very dark teal
            base_bottom: 0x0007_1A2E, // dark blue-teal
            ribbon1: 0x000F_A3A3,     // teal
            ribbon2: 0x003E_CF7A,     // green
            ribbon3: 0x008B_5CF6,     // violet
            crest: 0x008B_5CF6,       // = ribbon3 (rendering unchanged)
        },
        WallpaperTheme::SunsetGlass => Palette {
            base_top: 0x0024_124D,    // indigo
            base_bottom: 0x005C_2436, // plum-brown
            ribbon1: 0x00F2_A93B,     // amber
            ribbon2: 0x00F0_6A7E,     // rose
            ribbon3: 0x007C_6CF0,     // violet-indigo
            crest: 0x007C_6CF0,       // = ribbon3 (rendering unchanged)
        },
    }
}

/// Procedural Bloom color at pixel `(x, y)` of a `w`×`h` image.
///
/// Deterministic pure integer math (see module docs): a vertical
/// gradient from the theme base, overlaid with three sine-ribbon
/// bands — a main diagonal (phase `u + 2v`), a counter-diagonal
/// (`2u − v`), and a broad `u + v` sweep — each phase bent by a
/// second sine so the ribbons flow and curve. `u`/`v` are the
/// normalized coordinates scaled to `0..=255`, so the pattern is
/// resolution-independent. Coordinates outside the image are
/// clamped to its edge. The blended color then passes through the
/// theme-independent depth post-processing ([`apply_bloom_depth`]):
/// a radial vignette (Q8 scale 256 at the center → 208 at the
/// corners) followed by a soft focal glow (up to +30 per channel
/// near `(0.32w, 0.28h)`, clamped to 255). Before that, a thin
/// crest highlight ([`ribbon_crest_edge`] on `s1`, capped at
/// 64/256 toward the palette crest color — cyan `#38BDF8` for
/// BloomDark, ribbon 3 for the other themes) draws a bright
/// edge along the main diagonal ribbon's crest.
///
/// Degenerate geometry (`w <= 0` or `h <= 0`) returns the theme's
/// base-top color verbatim (post-processing skipped) and never
/// panics. Output is `0x00RRGGBB` with every channel clamped to
/// `0..=255`.
///
/// Cost: a handful of table lookups and integer ops per pixel; no
/// allocation, no division by image size beyond two normalizations.
pub fn bloom_color(theme: WallpaperTheme, x: i32, y: i32, w: i32, h: i32) -> u32 {
    let pal = palette(theme);
    if w <= 0 || h <= 0 {
        return pal.base_top;
    }
    let cx = x.clamp(0, w - 1);
    let cy = y.clamp(0, h - 1);
    // Normalized coordinates in 0..=255 (i64 intermediates: the
    // products fit i32 for sane sizes but i64 keeps extremes safe).
    let un: i32 = if w > 1 {
        ((cx as i64 * 255) / (w - 1) as i64) as i32
    } else {
        0
    };
    let vn: i32 = if h > 1 {
        ((cy as i64 * 255) / (h - 1) as i64) as i32
    } else {
        0
    };

    // Vertical gradient base: top (vn=0) → bottom (vn=255).
    let mut color = mix_color(pal.base_top, pal.base_bottom, vn * 256 / 255);

    // Ribbon 1: main diagonal sweep, phase bent by a counter-sine.
    let d1 = sin256(un * 2 - vn + 80) * 24 / 256;
    let s1 = sin256(un + vn * 2 + 48 + d1);
    // Ribbon 2: counter-diagonal, phase bent the other way.
    let d2 = sin256(un + vn * 2 + 170) * 20 / 256;
    let s2 = sin256(un * 2 - vn + 160 + d2);
    // Ribbon 3: broad diagonal wash.
    let d3 = cos256(un * 2 + vn) * 16 / 256;
    let s3 = sin256(un + vn + 96 + d3);

    // Sequential blends with per-ribbon strength caps so the base
    // always shows through (the navy base dominating the canvas
    // area is what carries the mean-luminance ordering; docs).
    color = mix_color(color, pal.ribbon1, ribbon_weight(s1) * 165 / 256);
    color = mix_color(color, pal.ribbon2, ribbon_weight(s2) * 140 / 256);
    color = mix_color(color, pal.ribbon3, ribbon_weight(s3) * 115 / 256);

    // Crest highlight: a thin bright edge along the main diagonal
    // ribbon's crest (s1 near its peak), as an extra capped blend
    // toward the palette crest color — ribbon 3 for BloomLight /
    // MidnightAurora / SunsetGlass (rendering unchanged), and
    // bright cyan #38BDF8 (luminance ≈165) for BloomDark, where
    // the s1 crest sits on the sapphire-heavy main ribbon so the
    // 64/256-capped cyan edge is clearly visible. Weight peaks
    // at 64/256 exactly on the crest and falls off quadratically.
    color = mix_color(color, pal.crest, ribbon_crest_edge(s1) * 64 / 256);

    // Depth: vignette scale, then focal glow (identical for every
    // theme at this pixel; see module docs for the invariant).
    apply_bloom_depth(color, un, vn)
}

/// Fill `dst` with the `1280×800` Bloom wallpaper for `theme`.
///
/// `dst` is filled row-major from `(0, 0)`. If `dst` is shorter than
/// `WALLPAPER_W * WALLPAPER_H`, only that prefix (whole pixels from
/// the top-left, no scaling) is written; elements past the full
/// wallpaper size are left untouched. Never panics.
///
/// Cost: `O(min(dst.len(), 1280·800))` ≈ 1.024M `bloom_color`
/// evaluations with no allocation — cheap enough to run once and
/// cache in the kernel, as intended by the desktop compositor.
pub fn render_bloom(theme: WallpaperTheme, dst: &mut [u32]) {
    let total = WALLPAPER_W as usize * WALLPAPER_H as usize;
    let n = dst.len().min(total);
    let w_usize = WALLPAPER_W as usize;
    for i in 0..n {
        let x = (i % w_usize) as i32;
        let y = (i / w_usize) as i32;
        dst[i] = bloom_color(theme, x, y, WALLPAPER_W, WALLPAPER_H);
    }
}

// ---------------------------------------------------------------------
// BMP decoder (BITMAPFILEHEADER + BITMAPINFOHEADER, 24/32-bpp BI_RGB)
// ---------------------------------------------------------------------

/// Parsed BMP header geometry. `height` is always the absolute
/// (positive) row count; `top_down` records the on-disk row order
/// (negative height field in the file). `bpp` is the parsed bit
/// depth (24 or 32); see the module docs for why it is stored
/// explicitly, and for the `bpp == 0` inference fallback accepted
/// by the pixel accessors for manually built values.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct BmpInfo {
    pub width: i32,
    pub height: i32,
    pub top_down: bool,
    pub data_offset: usize,
    pub row_stride: usize,
    pub bpp: u16,
}

fn read_u16_le(data: &[u8], off: usize) -> Option<u16> {
    Some(u16::from_le_bytes([*data.get(off)?, *data.get(off + 1)?]))
}

fn read_u32_le(data: &[u8], off: usize) -> Option<u32> {
    Some(u32::from_le_bytes([
        *data.get(off)?,
        *data.get(off + 1)?,
        *data.get(off + 2)?,
        *data.get(off + 3)?,
    ]))
}

fn read_i32_le(data: &[u8], off: usize) -> Option<i32> {
    read_u32_le(data, off).map(|v| v as i32)
}

/// Parse a BMP header from `data`.
///
/// Supported subset (anything else returns `None`): magic `"BM"`,
/// 14-byte `BITMAPFILEHEADER` + 40-byte `BITMAPINFOHEADER`
/// (`biSize == 40`), `biPlanes == 1`, 24- or 32-bpp, uncompressed
/// (`biCompression == BI_RGB == 0`), `width > 0`, `height != 0`
/// (negative ⇒ top-down), and `54 <= biOffBits <= data.len()`.
/// Row stride is computed per spec: each row padded up to a
/// 4-byte (32-bit) boundary.
///
/// This validates the header only; a pixel array truncated in
/// `data` parses successfully but [`bmp_pixel`] returns `None`
/// for pixels past the end and [`decode_bmp_scaled`] writes only
/// the pixels that are present. Never panics on any input.
pub fn parse_bmp_header(data: &[u8]) -> Option<BmpInfo> {
    if data.len() < 54 {
        return None;
    }
    if data[0] != b'B' || data[1] != b'M' {
        return None;
    }
    let data_offset = read_u32_le(data, 10)? as usize;
    if read_u32_le(data, 14)? != 40 {
        return None; // BITMAPINFOHEADER only
    }
    let width = read_i32_le(data, 18)?;
    if width <= 0 {
        return None;
    }
    let height_raw = read_i32_le(data, 22)?;
    if height_raw == 0 || height_raw == i32::MIN {
        return None; // MIN has no representable absolute value
    }
    let top_down = height_raw < 0;
    let height = height_raw.checked_abs()?;
    if read_u16_le(data, 26)? != 1 {
        return None; // planes
    }
    let bpp = read_u16_le(data, 28)?;
    if bpp != 24 && bpp != 32 {
        return None;
    }
    if read_u32_le(data, 30)? != 0 {
        return None; // compression must be BI_RGB
    }
    if data_offset < 54 || data_offset > data.len() {
        return None;
    }
    // Row stride: ((width * bpp + 31) / 32) * 4, overflow-checked.
    let row_bits = (width as u64).checked_mul(bpp as u64)?;
    let stride = ((row_bits + 31) / 32).checked_mul(4)?;
    if stride > usize::MAX as u64 || stride == 0 {
        return None;
    }
    Some(BmpInfo {
        width,
        height,
        top_down,
        data_offset,
        row_stride: stride as usize,
        bpp,
    })
}

/// Effective bytes-per-pixel source depth for pixel access:
/// the stored `bpp` when it is 24/32, stride inference when it is
/// 0 (manually built info), `None` otherwise.
fn effective_bpp(info: &BmpInfo) -> Option<u16> {
    match info.bpp {
        24 | 32 => Some(info.bpp),
        0 => {
            if info.width <= 0 || info.row_stride == 0 {
                return None;
            }
            let w = info.width as u64;
            let stride = info.row_stride as u64;
            let stride24 = ((w * 24 + 31) / 32) * 4;
            let stride32 = w * 4;
            // Ambiguous strides (widths 1..=3) prefer 24-bpp; the
            // parsed values never reach this fallback anyway.
            if stride == stride24 {
                Some(24)
            } else if stride == stride32 {
                Some(32)
            } else {
                None
            }
        }
        _ => None,
    }
}

/// Pixel `(x, y)` in display (top-left-origin) coordinates as
/// `0x00RRGGBB`, or `None` when out of bounds or past the end of
/// `data`. Bottom-up images are row-flipped; the 32-bpp alpha byte
/// is ignored. Never panics, including for hand-built `BmpInfo`
/// values with absurd geometry.
pub fn bmp_pixel(data: &[u8], info: &BmpInfo, x: i32, y: i32) -> Option<u32> {
    if info.width <= 0 || info.height <= 0 {
        return None;
    }
    if x < 0 || y < 0 || x >= info.width || y >= info.height {
        return None;
    }
    let bpp = effective_bpp(info)?;
    let bytes_per_pixel = (bpp / 8) as usize; // 3 or 4
                                              // Row stride must at least cover the row's pixels.
    let min_stride = (info.width as usize).checked_mul(bytes_per_pixel)?;
    if info.row_stride < min_stride {
        return None;
    }
    let src_y = if info.top_down {
        y
    } else {
        info.height - 1 - y
    };
    let off = info
        .data_offset
        .checked_add((src_y as usize).checked_mul(info.row_stride)?)?
        .checked_add((x as usize).checked_mul(bytes_per_pixel)?)?;
    let end = off.checked_add(bytes_per_pixel)?;
    let px = data.get(off..end)?;
    // BMP byte order is B, G, R[, A].
    Some(pack_rgb(px[2] as i32, px[1] as i32, px[0] as i32))
}

/// Nearest-neighbor scale of the BMP image into `dst`
/// (`dw`×`dh`, row-major, top-left origin). Writes until `dst` is
/// full (a short `dst` receives the top-left prefix of the scaled
/// image, unscaled/cropped — no stretching to fit), leaves any
/// remainder untouched, and returns the number of pixels actually
/// written. Source pixels missing from a truncated `data` are
/// skipped (their `dst` slots keep their previous values and are
/// not counted). Degenerate dimensions or geometry yield 0.
/// Never panics on any input.
pub fn decode_bmp_scaled(data: &[u8], info: &BmpInfo, dst: &mut [u32], dw: i32, dh: i32) -> usize {
    if dw <= 0 || dh <= 0 || info.width <= 0 || info.height <= 0 {
        return 0;
    }
    let mut written = 0usize;
    for dy in 0..dh {
        // Nearest neighbor via floor mapping in i64 (products of
        // two i32s fit i64 comfortably).
        let sy = ((dy as i64 * info.height as i64) / dh as i64) as i32;
        for dx in 0..dw {
            let idx = dy as i64 * dw as i64 + dx as i64;
            if idx >= dst.len() as i64 {
                return written;
            }
            let sx = ((dx as i64 * info.width as i64) / dw as i64) as i32;
            if let Some(c) = bmp_pixel(data, info, sx, sy) {
                dst[idx as usize] = c;
                written += 1;
            }
        }
    }
    written
}

// ---------------------------------------------------------------------
// Tests (self-contained; run with `rustc --edition 2021 --test`)
// ---------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;

    fn channels(c: u32) -> (i32, i32, i32) {
        (
            ((c >> 16) & 0xFF) as i32,
            ((c >> 8) & 0xFF) as i32,
            (c & 0xFF) as i32,
        )
    }

    fn chan_diff(a: u32, b: u32) -> (i32, i32, i32) {
        let (r1, g1, b1) = channels(a);
        let (r2, g2, b2) = channels(b);
        ((r1 - r2).abs(), (g1 - g2).abs(), (b1 - b2).abs())
    }

    const RED: u32 = 0x00FF_0000;
    const GREEN: u32 = 0x0000_FF00;
    const BLUE: u32 = 0x0000_00FF;
    const WHITE: u32 = 0x00FF_FFFF;

    // ---------------- Bloom: basics ----------------

    #[test]
    fn wallpaper_constants_and_theme_list() {
        assert_eq!(WALLPAPER_W, 1280);
        assert_eq!(WALLPAPER_H, 800);
        assert_eq!(WALLPAPER_THEMES.len(), 4);
        assert_eq!(
            WALLPAPER_THEMES,
            [
                WallpaperTheme::BloomDark,
                WallpaperTheme::BloomLight,
                WallpaperTheme::MidnightAurora,
                WallpaperTheme::SunsetGlass,
            ]
        );
    }

    #[test]
    fn sin_table_sanity() {
        assert_eq!(SIN_TABLE[0], 0);
        assert_eq!(SIN_TABLE[64], 256);
        assert_eq!(SIN_TABLE[128], 0);
        assert_eq!(SIN_TABLE[192], -256);
        for &v in SIN_TABLE.iter() {
            assert!((-256..=256).contains(&v));
        }
        // Wrap-around and cosine identities.
        assert_eq!(sin256(-1), sin256(255));
        assert_eq!(sin256(256 + 65), sin256(65));
        assert_eq!(cos256(0), 256);
        assert_eq!(cos256(128), -256);
        assert_eq!(sin256(i32::MIN), sin256(i32::MIN.rem_euclid(256)));
    }

    #[test]
    fn bloom_corners_center_stay_wellformed() {
        let points = [
            (0, 0),
            (WALLPAPER_W - 1, 0),
            (0, WALLPAPER_H - 1),
            (WALLPAPER_W - 1, WALLPAPER_H - 1),
            (WALLPAPER_W / 2, WALLPAPER_H / 2),
        ];
        for &(x, y) in points.iter() {
            let dark = bloom_color(WallpaperTheme::BloomDark, x, y, WALLPAPER_W, WALLPAPER_H);
            let light = bloom_color(WallpaperTheme::BloomLight, x, y, WALLPAPER_W, WALLPAPER_H);
            // Light floor retained: every BloomLight component has
            // luminance >= ~168 pre-post, and the vignette pulls
            // corners down to ~208/256 · 168 ≈ 136 (glow only
            // adds), so >= 130 is a safe absolute floor.
            assert!(luminance(light) >= 130, "light {:?} at ({x},{y})", light);
            // Deliberately NO pointwise dark < light and NO dark
            // <= 120 assertion any more: BloomDark's cyan crest
            // (#38BDF8, luminance ≈165) is within ~3 units of
            // BloomLight's dimmest component, so component bounds
            // cannot prove a pointwise ordering (module docs).
            // The replacement invariant is mean-based and is
            // pinned by `bloom_dark_mean_luminance_below_light`.
            // Output format: top byte always zero.
            assert_eq!(dark & 0xFF00_0000, 0);
            assert_eq!(light & 0xFF00_0000, 0);
        }
    }

    #[test]
    fn bloom_dark_mean_luminance_below_light() {
        // Mean-luminance ordering invariant (replaces the old
        // pointwise dark < light grid assertion, which the cyan
        // crest invalidates — see module docs): sampled over a
        // coarse grid, BloomDark's mean luminance must stay below
        // BloomLight's. The margin is wide by construction: the
        // navy base (luminance ~11–19) dominates the canvas area
        // and the saturated ribbons/crest are localized capped
        // bands, while every BloomLight component is >= ~168
        // before the (theme-identical) vignette/glow stage.
        let mut dark_sum: i64 = 0;
        let mut light_sum: i64 = 0;
        let mut n: i64 = 0;
        let mut y = 0;
        while y < WALLPAPER_H {
            let mut x = 0;
            while x < WALLPAPER_W {
                let d = bloom_color(WallpaperTheme::BloomDark, x, y, WALLPAPER_W, WALLPAPER_H);
                let l = bloom_color(WallpaperTheme::BloomLight, x, y, WALLPAPER_W, WALLPAPER_H);
                dark_sum += luminance(d) as i64;
                light_sum += luminance(l) as i64;
                n += 1;
                x += 17;
            }
            y += 19;
        }
        assert!(n > 0);
        let dark_mean = dark_sum / n;
        let light_mean = light_sum / n;
        assert!(
            dark_mean < light_mean,
            "mean luminance dark {dark_mean} !< light {light_mean} (n={n})"
        );
    }

    #[test]
    fn bloom_continuity_adjacent_pixels() {
        // Horizontal neighbors across several full rows.
        for &y in [0, 1, 200, 400, WALLPAPER_H - 2, WALLPAPER_H - 1].iter() {
            let mut prev = bloom_color(WallpaperTheme::BloomDark, 0, y, WALLPAPER_W, WALLPAPER_H);
            for x in 1..WALLPAPER_W {
                let c = bloom_color(WallpaperTheme::BloomDark, x, y, WALLPAPER_W, WALLPAPER_H);
                let (dr, dg, db) = chan_diff(prev, c);
                assert!(
                    dr < 40 && dg < 40 && db < 40,
                    "h ({x},{y}) d=({dr},{dg},{db})"
                );
                prev = c;
            }
        }
        // Vertical neighbors across several full columns.
        for &x in [0, 320, 640, WALLPAPER_W - 1].iter() {
            let mut prev = bloom_color(WallpaperTheme::SunsetGlass, x, 0, WALLPAPER_W, WALLPAPER_H);
            for y in 1..WALLPAPER_H {
                let c = bloom_color(WallpaperTheme::SunsetGlass, x, y, WALLPAPER_W, WALLPAPER_H);
                let (dr, dg, db) = chan_diff(prev, c);
                assert!(
                    dr < 40 && dg < 40 && db < 40,
                    "v ({x},{y}) d=({dr},{dg},{db})"
                );
                prev = c;
            }
        }
        // Also smooth at a smaller render size (320x200).
        for theme in WALLPAPER_THEMES {
            let mut prev = bloom_color(theme, 0, 100, 320, 200);
            for x in 1..320 {
                let c = bloom_color(theme, x, 100, 320, 200);
                let (dr, dg, db) = chan_diff(prev, c);
                assert!(dr < 40 && dg < 40 && db < 40, "small ({x}) theme {theme:?}");
                prev = c;
            }
        }
    }

    #[test]
    fn bloom_dark_relaxed_luminance_ceiling_with_glow() {
        // Relaxed sanity ceiling (NOT the ordering invariant —
        // that is the mean-luminance test above). The old sampled
        // bound `<= 160` rested on the monochrome palette's
        // component cap (~132); with the cyan crest (luminance
        // ≈165) that proof is gone, so the bound is relaxed to
        // 180 and kept only as a coarse guard: the sequential
        // capped blends in `bloom_color` still cap any pixel's
        // pre-post luminance at roughly 118 (navy base through
        // sapphire/electric/violet caps plus the 64/256 cyan
        // crest), the vignette only lowers it, and the focal
        // glow adds at most +30 luminance units (its per-channel
        // weights sum to 1), leaving ~150 plus a few units of
        // rounding — 180 sits comfortably above that while still
        // catching a palette that accidentally goes bright.
        let mut y = 0;
        while y < WALLPAPER_H {
            let mut x = 0;
            while x < WALLPAPER_W {
                let d = bloom_color(WallpaperTheme::BloomDark, x, y, WALLPAPER_W, WALLPAPER_H);
                assert!(
                    luminance(d) <= 180,
                    "dark ceiling ({x},{y}) {:?} lum {}",
                    d,
                    luminance(d)
                );
                x += 17;
            }
            y += 19;
        }
        // The focal point itself (normalized ~(82, 71)).
        let fx = 82 * (WALLPAPER_W - 1) / 255;
        let fy = 71 * (WALLPAPER_H - 1) / 255;
        let d = bloom_color(WallpaperTheme::BloomDark, fx, fy, WALLPAPER_W, WALLPAPER_H);
        assert!(luminance(d) <= 180, "dark focal lum {}", luminance(d));
    }

    #[test]
    fn bloom_ribbon_weight_is_sharpened() {
        // Squared smoothstep with raised threshold (s <= 64 off):
        // full at the peak, zero at/below the threshold, and much
        // narrower than the old plain smoothstep, which was at
        // half weight (128) already at s = 128.
        assert_eq!(ribbon_weight(256), 256);
        assert_eq!(ribbon_weight(64), 0);
        assert_eq!(ribbon_weight(0), 0);
        assert_eq!(ribbon_weight(-256), 0);
        // s=128: t=85, ss=65, ss²/256=16 (old weight was 128).
        assert_eq!(ribbon_weight(128), 16);
        // s=160: t=128, ss=128, ss²/256=64.
        assert_eq!(ribbon_weight(160), 64);
        // s=192: t=170, ss=188, ss²/256=138.
        assert_eq!(ribbon_weight(192), 138);
        // Half weight now sits near s=187 (sin ≈ 0.73), as documented.
        let half = ribbon_weight(187);
        assert!((120..=132).contains(&half), "half-weight {half} at s=187");
        // Monotonic non-decreasing over the sine range.
        let mut prev = 0;
        for s in (64..=256).step_by(8) {
            let w = ribbon_weight(s);
            assert!(w >= prev, "weight fell at s={s}: {prev} -> {w}");
            prev = w;
        }
    }

    #[test]
    fn bloom_crest_edge_is_narrow_and_bounded() {
        // Zero away from the crest, full exactly at sin = 1, and
        // quadratic (narrow bright core): s=240 -> raw 128 -> 64,
        // s=248 -> raw 192 -> 144.
        assert_eq!(ribbon_crest_edge(256), 256);
        assert_eq!(ribbon_crest_edge(248), 144);
        assert_eq!(ribbon_crest_edge(240), 64);
        assert_eq!(ribbon_crest_edge(224), 0);
        assert_eq!(ribbon_crest_edge(128), 0);
        assert_eq!(ribbon_crest_edge(0), 0);
        assert_eq!(ribbon_crest_edge(-256), 0);
        // Monotonic non-decreasing approaching the crest, and the
        // applied blend never exceeds its 64/256 cap.
        let mut prev = 0;
        for s in (224..=256).step_by(4) {
            let e = ribbon_crest_edge(s);
            assert!(e >= prev, "edge fell at s={s}: {prev} -> {e}");
            assert!(e * 64 / 256 <= 64);
            prev = e;
        }
    }

    #[test]
    fn bloom_dark_contrast_definition_pinned() {
        // Definition/contrast guard: with the sharpened (squared,
        // raised-threshold) ribbon weights, the darker base bottom,
        // the crest highlight and the +30 focal glow, the dark
        // theme must span a wide luminance range over the frame —
        // dark gaps and near-black base at one end, luminous
        // crested ribbons at the other — rather than the washed-out
        // mid-grey blobs of the plain-smoothstep version. Sample a
        // fine grid (step 11×13) and pin the statistics with
        // margin (wide range; stddev >= 27): the full-color
        // navy/saturated-ribbon/cyan-crest palette spans from
        // near-black navy gaps to luminous crested ribbons, so
        // both thresholds hold with headroom rather than pinning
        // one palette's exact measured values.
        let mut min_lum = i32::MAX;
        let mut max_lum = i32::MIN;
        let mut sum: i64 = 0;
        let mut sumsq: i64 = 0;
        let mut n: i64 = 0;
        let mut y = 0;
        while y < WALLPAPER_H {
            let mut x = 0;
            while x < WALLPAPER_W {
                let l = luminance(bloom_color(
                    WallpaperTheme::BloomDark,
                    x,
                    y,
                    WALLPAPER_W,
                    WALLPAPER_H,
                )) as i64;
                if l < min_lum as i64 {
                    min_lum = l as i32;
                }
                if l > max_lum as i64 {
                    max_lum = l as i32;
                }
                sum += l;
                sumsq += l * l;
                n += 1;
                x += 11;
            }
            y += 13;
        }
        let range = max_lum - min_lum;
        // Population variance without floats: E[x²] − E[x]² (i64,
        // truncating); asserted against 27² so stddev >= 27.
        let mean = sum / n;
        let var = sumsq / n - mean * mean;
        assert!(
            range >= 100,
            "dark contrast range {range} (min {min_lum}, max {max_lum}) too low"
        );
        assert!(
            var >= 729,
            "dark contrast variance {var} (stddev < 27; range {range}, \
             min {min_lum}, max {max_lum}, mean {mean}) too low"
        );
        // The top of the range is a luminous ribbon crest, still
        // inside the relaxed sampled ceiling (180 — see
        // `bloom_dark_relaxed_luminance_ceiling_with_glow`; the
        // old monochrome-palette bound of 160 is gone with the
        // cyan crest), and the bottom is a genuinely dark navy gap.
        assert!(max_lum <= 180, "dark max {max_lum}");
        assert!(min_lum <= 15, "dark min {min_lum}");
    }

    #[test]
    fn bloom_dark_full_color_palette() {
        let pal = palette(WallpaperTheme::BloomDark);
        // Exact full-color Dark Bloom constants: deep midnight-navy
        // base, sapphire/electric-blue/violet ribbons, cyan crest.
        assert_eq!(pal.base_top, 0x0006_0B19); // #060B19
        assert_eq!(pal.base_bottom, 0x000A_1428); // #0A1428
        assert_eq!(pal.ribbon1, 0x000F_52BA); // #0F52BA sapphire
        assert_eq!(pal.ribbon2, 0x001E_90FF); // #1E90FF electric blue
        assert_eq!(pal.ribbon3, 0x0063_66F1); // #6366F1 violet
        assert_eq!(pal.crest, 0x0038_BDF8); // #38BDF8 cyan crest
                                            // Component luminances (the integer `luminance()` truncates
                                            // the Rec.709 value): base 10 / 19, ribbons 75 / 127 / 111,
                                            // crest 164. The crest's ~165 is within ~3 units of
                                            // BloomLight's dimmest component (~168), which is exactly
                                            // why the old pointwise dark < light component bound is
                                            // replaced by the mean-luminance ordering (module docs) —
                                            // no `<= 132`-style cap is asserted here any more.
        let components = [
            pal.base_top,
            pal.base_bottom,
            pal.ribbon1,
            pal.ribbon2,
            pal.ribbon3,
            pal.crest,
        ];
        let expected_lum = [10, 19, 75, 127, 111, 164];
        for (k, &c) in components.iter().enumerate() {
            assert_eq!(
                luminance(c),
                expected_lum[k],
                "component {c:#08X} lum {}",
                luminance(c)
            );
        }
        // The base stays deep navy (dark, blue-dominant) ...
        let (r, g, b) = channels(pal.base_bottom);
        let bb = pal.base_bottom;
        assert!(b > g && g > r, "base_bottom {bb:#08X} not navy");
        assert!(luminance(pal.base_bottom) <= 20);
        // ... while every ribbon and the crest are genuinely
        // full-color saturated hues (wide channel spread), unlike
        // the old monochrome silver ramp.
        for &c in [pal.ribbon1, pal.ribbon2, pal.ribbon3, pal.crest].iter() {
            let (r, g, b) = channels(c);
            let spread = b.max(g).max(r) - b.min(g).min(r);
            assert!(
                spread >= 50,
                "component {c:#08X} not saturated (spread {spread})"
            );
        }
        // The two-stop vertical gradient passes through the
        // intended mid tone #081021 at mid-height (t = 128 in Q8).
        assert_eq!(mix_color(pal.base_top, pal.base_bottom, 128), 0x0008_1021);
    }

    #[test]
    fn bloom_depth_vignette_and_glow_factors() {
        // Vignette: 256 at the center, 232 at edge midpoints,
        // 208 at every corner.
        assert_eq!(vignette_factor_q8(127, 127), 256);
        assert_eq!(vignette_factor_q8(128, 128), 256);
        assert_eq!(vignette_factor_q8(0, 127), 232);
        assert_eq!(vignette_factor_q8(255, 127), 232);
        assert_eq!(vignette_factor_q8(127, 0), 232);
        assert_eq!(vignette_factor_q8(127, 255), 232);
        for &(cx, cy) in [(0i32, 0i32), (255, 0), (0, 255), (255, 255)].iter() {
            assert_eq!(vignette_factor_q8(cx, cy), 208, "corner ({cx},{cy})");
        }
        // Monotonically non-increasing from center to corner.
        let mut prev = 256;
        for k in 0..=127 {
            let f = vignette_factor_q8(127 - k, 127 - k);
            assert!(f <= prev, "vignette rose at step {k}: {prev} -> {f}");
            prev = f;
        }
        assert_eq!(prev, 208);
        // Glow: +30 at the focal point, strictly decreasing along
        // a ray away from it, 0 at the far corners / outside R.
        assert_eq!(glow_amount(82, 71), 30);
        assert!(glow_amount(82, 71) > glow_amount(120, 100));
        assert!(glow_amount(120, 100) > glow_amount(160, 140));
        assert!(glow_amount(160, 140) > glow_amount(200, 180));
        assert_eq!(glow_amount(200, 180), 0);
        assert_eq!(glow_amount(255, 255), 0);
        assert_eq!(glow_amount(255, 0), 0);
        assert_eq!(glow_amount(0, 255), 0);
    }

    #[test]
    fn bloom_depth_postprocess_flat_color() {
        // Isolating the post-process on a flat grey input removes
        // gradient/ribbon variation: the same pre-post color must
        // come out darkest at a corner, brighter at an edge
        // midpoint, brighter still at the center, and brightest
        // at the focal glow peak. Exact channel values pin the
        // documented formulas (vignette Q8 + glow, rounded scale).
        let flat = 0x0080_8080u32; // 128 per channel
        let corner = apply_bloom_depth(flat, 0, 0);
        let edge_mid = apply_bloom_depth(flat, 0, 127);
        let center = apply_bloom_depth(flat, 127, 127);
        let focal = apply_bloom_depth(flat, 82, 71);
        assert_eq!(corner, 0x006A_6A6A); // 208/256·128 + 2 glow = 106
        assert_eq!(edge_mid, 0x0078_7878); // 232/256·128 + 4 glow = 120
        assert_eq!(center, 0x008E_8E8E); // 128 + 14 glow = 142
        assert_eq!(focal, 0x009B_9B9B); // 249/256·128 + 30 glow = 155
        assert!(luminance(corner) < luminance(edge_mid));
        assert!(luminance(edge_mid) < luminance(center));
        assert!(luminance(center) < luminance(focal));
        // Glow addition clamps at 255 (white stays white, and the
        // top byte stays zero).
        assert_eq!(apply_bloom_depth(0x00FF_FFFF, 82, 71), 0x00FF_FFFF);
        assert_eq!(apply_bloom_depth(flat, 255, 255) & 0xFF00_0000, 0);
    }

    #[test]
    fn bloom_themes_have_distinct_palettes() {
        let points = [
            (0, 0),
            (WALLPAPER_W - 1, 0),
            (0, WALLPAPER_H - 1),
            (WALLPAPER_W - 1, WALLPAPER_H - 1),
            (WALLPAPER_W / 2, WALLPAPER_H / 2),
            (320, 200),
            (960, 600),
            (640, 0),
            (0, 400),
            (123, 456),
            (1000, 123),
        ];
        // Every pair of themes differs at (at least) one point.
        for i in 0..WALLPAPER_THEMES.len() {
            for j in (i + 1)..WALLPAPER_THEMES.len() {
                let differs = points.iter().any(|&(x, y)| {
                    bloom_color(WALLPAPER_THEMES[i], x, y, WALLPAPER_W, WALLPAPER_H)
                        != bloom_color(WALLPAPER_THEMES[j], x, y, WALLPAPER_W, WALLPAPER_H)
                });
                assert!(differs, "themes {i} and {j} indistinguishable at samples");
            }
        }
        // And the four center colors are pairwise distinct.
        let mut center = [0u32; 4];
        for (k, &t) in WALLPAPER_THEMES.iter().enumerate() {
            center[k] = bloom_color(
                t,
                WALLPAPER_W / 2,
                WALLPAPER_H / 2,
                WALLPAPER_W,
                WALLPAPER_H,
            );
        }
        for i in 0..4 {
            for j in (i + 1)..4 {
                assert_ne!(center[i], center[j], "center collision {i} vs {j}");
            }
        }
    }

    #[test]
    fn bloom_degenerate_dims_and_extreme_coords() {
        let base_tops = [0x0006_0B19u32, 0x00DC_E9F5, 0x0004_231E, 0x0024_124D];
        for (k, &t) in WALLPAPER_THEMES.iter().enumerate() {
            assert_eq!(bloom_color(t, 0, 0, 0, WALLPAPER_H), base_tops[k]);
            assert_eq!(bloom_color(t, 10, 10, WALLPAPER_W, 0), base_tops[k]);
            assert_eq!(bloom_color(t, -5, -5, -1, -1), base_tops[k]);
            assert_eq!(bloom_color(t, i32::MIN, i32::MAX, 0, 0), base_tops[k]);
        }
        // Extreme coordinates with valid dims clamp to the edge
        // pixel (no panic, same value as the clamped corner).
        let c = bloom_color(
            WallpaperTheme::BloomDark,
            i32::MAX,
            i32::MIN,
            WALLPAPER_W,
            WALLPAPER_H,
        );
        assert_eq!(
            c,
            bloom_color(
                WallpaperTheme::BloomDark,
                WALLPAPER_W - 1,
                0,
                WALLPAPER_W,
                WALLPAPER_H
            )
        );
        assert_eq!(c & 0xFF00_0000, 0);
        // 1x1 image is well-defined (= the top-left pattern point).
        let _ = bloom_color(WallpaperTheme::MidnightAurora, 0, 0, 1, 1);
        let _ = bloom_color(WallpaperTheme::MidnightAurora, 999, -999, 1, 1);
    }

    #[test]
    fn render_bloom_matches_bloom_color_prefix() {
        // Small dst: filled row-major from the top-left corner.
        let mut dst = [0xFFFF_FFFFu32; 32];
        render_bloom(WallpaperTheme::BloomDark, &mut dst[..16]);
        for x in 0..16 {
            assert_eq!(
                dst[x as usize],
                bloom_color(WallpaperTheme::BloomDark, x, 0, WALLPAPER_W, WALLPAPER_H)
            );
        }
        // Untouched past the filled prefix.
        assert_eq!(dst[16], 0xFFFF_FFFF);
        assert_eq!(dst[31], 0xFFFF_FFFF);
        // Empty dst: no-op, no panic.
        let mut empty: [u32; 0] = [];
        render_bloom(WallpaperTheme::BloomLight, &mut empty);
        // Full first rows of a second theme spot-checked.
        let mut dst2 = [0u32; WALLPAPER_W as usize + 5];
        render_bloom(WallpaperTheme::MidnightAurora, &mut dst2);
        assert_eq!(
            dst2[0],
            bloom_color(
                WallpaperTheme::MidnightAurora,
                0,
                0,
                WALLPAPER_W,
                WALLPAPER_H
            )
        );
        assert_eq!(
            dst2[(WALLPAPER_W - 1) as usize],
            bloom_color(
                WallpaperTheme::MidnightAurora,
                WALLPAPER_W - 1,
                0,
                WALLPAPER_W,
                WALLPAPER_H
            )
        );
        assert_eq!(
            dst2[WALLPAPER_W as usize],
            bloom_color(
                WallpaperTheme::MidnightAurora,
                0,
                1,
                WALLPAPER_W,
                WALLPAPER_H
            )
        );
    }

    // ---------------- BMP helpers ----------------

    fn put_u16(buf: &mut [u8], off: usize, v: u16) {
        buf[off..off + 2].copy_from_slice(&v.to_le_bytes());
    }
    fn put_u32(buf: &mut [u8], off: usize, v: u32) {
        buf[off..off + 4].copy_from_slice(&v.to_le_bytes());
    }
    fn put_i32(buf: &mut [u8], off: usize, v: i32) {
        put_u32(buf, off, v as u32);
    }

    fn make_header(buf: &mut [u8], width: i32, height_raw: i32, bpp: u16, compression: u32) {
        buf[0] = b'B';
        buf[1] = b'M';
        put_u32(buf, 2, buf.len() as u32); // file size (informational)
        put_u32(buf, 10, 54); // data offset
        put_u32(buf, 14, 40); // BITMAPINFOHEADER
        put_i32(buf, 18, width);
        put_i32(buf, 22, height_raw);
        put_u16(buf, 26, 1); // planes
        put_u16(buf, 28, bpp);
        put_u32(buf, 30, compression);
    }

    /// 2×2 24-bpp logical image: TL=red, TR=green, BL=blue, BR=white.
    /// `top_down` selects the on-disk row order.
    fn build_2x2_24(top_down: bool) -> [u8; 70] {
        // rows of 8 bytes: 2 px * 3 B + 2 B padding (poisoned 0xEE
        // so a parser reading padding as pixels fails loudly).
        let mut b = [0u8; 70];
        make_header(&mut b, 2, if top_down { -2 } else { 2 }, 24, 0);
        let red = [0u8, 0, 255]; // B,G,R
        let green = [0u8, 255, 0];
        let blue = [255u8, 0, 0];
        let white = [255u8, 255, 255];
        let (first, second) = if top_down {
            ([red, green], [blue, white]) // top row first
        } else {
            ([blue, white], [red, green]) // bottom row first
        };
        for (row, px) in [first, second].iter().enumerate() {
            let off = 54 + row * 8;
            b[off..off + 3].copy_from_slice(&px[0]);
            b[off + 3..off + 6].copy_from_slice(&px[1]);
            b[off + 6] = 0xEE;
            b[off + 7] = 0xEE;
        }
        b
    }

    fn expect_2x2(data: &[u8], info: &BmpInfo) {
        assert_eq!(bmp_pixel(data, info, 0, 0), Some(RED));
        assert_eq!(bmp_pixel(data, info, 1, 0), Some(GREEN));
        assert_eq!(bmp_pixel(data, info, 0, 1), Some(BLUE));
        assert_eq!(bmp_pixel(data, info, 1, 1), Some(WHITE));
        assert_eq!(bmp_pixel(data, info, -1, 0), None);
        assert_eq!(bmp_pixel(data, info, 0, -1), None);
        assert_eq!(bmp_pixel(data, info, 2, 0), None);
        assert_eq!(bmp_pixel(data, info, 0, 2), None);
        assert_eq!(bmp_pixel(data, info, 2, 2), None);
        assert_eq!(bmp_pixel(data, info, i32::MIN, i32::MAX), None);
    }

    // ---------------- BMP: parse + pixels ----------------

    #[test]
    fn bmp_parse_24_bottom_up_fields_and_pixels() {
        let data = build_2x2_24(false);
        let info = parse_bmp_header(&data).expect("valid 24bpp bottom-up BMP");
        assert_eq!(info.width, 2);
        assert_eq!(info.height, 2);
        assert!(!info.top_down);
        assert_eq!(info.data_offset, 54);
        assert_eq!(info.row_stride, 8); // 2*3 = 6 → padded to 8
        assert_eq!(info.bpp, 24);
        expect_2x2(&data, &info);
    }

    #[test]
    fn bmp_parse_24_top_down_fields_and_pixels() {
        let data = build_2x2_24(true);
        let info = parse_bmp_header(&data).expect("valid 24bpp top-down BMP");
        assert_eq!(info.width, 2);
        assert_eq!(info.height, 2);
        assert!(info.top_down);
        assert_eq!(info.data_offset, 54);
        assert_eq!(info.row_stride, 8);
        expect_2x2(&data, &info);
    }

    #[test]
    fn bmp_row_padding_widths() {
        // Width 3, 24bpp: 9 bytes/row → stride 12.
        let mut b3 = [0u8; 54 + 12];
        make_header(&mut b3, 3, 1, 24, 0);
        // Single row, bottom-up with height 1 = the only row.
        b3[54..57].copy_from_slice(&[0x56, 0x34, 0x12]); // B,G,R
        b3[57..60].copy_from_slice(&[0x00, 0x00, 0xFF]);
        b3[60..63].copy_from_slice(&[0xFF, 0x80, 0x00]);
        b3[63..66].copy_from_slice(&[0xEE, 0xEE, 0xEE]); // padding poison
        let i3 = parse_bmp_header(&b3).expect("3x1 24bpp");
        assert_eq!(i3.row_stride, 12);
        assert_eq!(bmp_pixel(&b3, &i3, 0, 0), Some(0x0012_3456));
        assert_eq!(bmp_pixel(&b3, &i3, 1, 0), Some(0x00FF_0000));
        assert_eq!(bmp_pixel(&b3, &i3, 2, 0), Some(0x0000_80FF));
        // Width 1, 24bpp: 3 bytes/row → stride 4.
        let mut b1 = [0u8; 54 + 4];
        make_header(&mut b1, 1, 1, 24, 0);
        b1[54..57].copy_from_slice(&[0x30, 0x20, 0x10]);
        b1[57] = 0xEE;
        let i1 = parse_bmp_header(&b1).expect("1x1 24bpp");
        assert_eq!(i1.row_stride, 4);
        assert_eq!(bmp_pixel(&b1, &i1, 0, 0), Some(0x0010_2030));
    }

    #[test]
    fn bmp_32bpp_path_ignores_alpha() {
        // Same logical 2x2 image as 32-bpp BI_RGB (BGRA, junk alpha).
        // Note row_stride (8) is identical to the 24-bpp case, which
        // is exactly why BmpInfo stores bpp explicitly.
        let mut b = [0u8; 70];
        make_header(&mut b, 2, 2, 32, 0);
        let blue = [255u8, 0, 0, 0x80];
        let white = [255u8, 255, 255, 0xFF];
        let red = [0u8, 0, 255, 0x00];
        let green = [0u8, 255, 0, 0x7F];
        b[54..58].copy_from_slice(&blue);
        b[58..62].copy_from_slice(&white);
        b[62..66].copy_from_slice(&red);
        b[66..70].copy_from_slice(&green);
        let info = parse_bmp_header(&b).expect("valid 32bpp BMP");
        assert_eq!(info.bpp, 32);
        assert_eq!(info.row_stride, 8);
        expect_2x2(&b, &info);
    }

    // ---------------- BMP: scaled decode ----------------

    #[test]
    fn bmp_scaled_decode_2x2_to_4x4_nearest() {
        let data = build_2x2_24(false);
        let info = parse_bmp_header(&data).unwrap();
        let mut dst = [0xFFFF_FFFFu32; 16];
        let n = decode_bmp_scaled(&data, &info, &mut dst, 4, 4);
        assert_eq!(n, 16);
        let expected = [
            RED, RED, GREEN, GREEN, //
            RED, RED, GREEN, GREEN, //
            BLUE, BLUE, WHITE, WHITE, //
            BLUE, BLUE, WHITE, WHITE,
        ];
        assert_eq!(dst, expected);
        // Identity scale.
        let mut dst2 = [0u32; 4];
        assert_eq!(decode_bmp_scaled(&data, &info, &mut dst2, 2, 2), 4);
        assert_eq!(dst2, [RED, GREEN, BLUE, WHITE]);
    }

    #[test]
    fn bmp_scaled_decode_dst_bounds_and_degenerate() {
        let data = build_2x2_24(false);
        let info = parse_bmp_header(&data).unwrap();
        // dst smaller than dw*dh: top-left prefix only.
        let mut small = [0xFFFF_FFFFu32; 6];
        assert_eq!(decode_bmp_scaled(&data, &info, &mut small, 4, 4), 6);
        assert_eq!(small, [RED, RED, GREEN, GREEN, RED, RED]);
        // dst larger than dw*dh: tail untouched.
        let mut big = [0xFFFF_FFFFu32; 20];
        assert_eq!(decode_bmp_scaled(&data, &info, &mut big, 2, 2), 4);
        assert_eq!(big[4], 0xFFFF_FFFF);
        assert_eq!(big[19], 0xFFFF_FFFF);
        // Degenerate target dims: 0 written, dst untouched.
        let mut dst = [7u32; 4];
        for &(dw, dh) in [(0, 4), (4, 0), (-1, 4), (4, -2), (0, 0)].iter() {
            assert_eq!(decode_bmp_scaled(&data, &info, &mut dst, dw, dh), 0);
        }
        assert_eq!(dst, [7; 4]);
        // Empty dst.
        let mut none: [u32; 0] = [];
        assert_eq!(decode_bmp_scaled(&data, &info, &mut none, 4, 4), 0);
    }

    // ---------------- BMP: rejection / panic-freedom ----------------

    #[test]
    fn bmp_rejects_garbage_and_bad_headers() {
        assert_eq!(parse_bmp_header(&[]), None);
        assert_eq!(parse_bmp_header(&[0u8; 10]), None);
        assert_eq!(parse_bmp_header(&[0u8; 128]), None); // bad magic

        let good = build_2x2_24(false);
        // Truncated header.
        assert_eq!(parse_bmp_header(&good[..20]), None);
        assert_eq!(parse_bmp_header(&good[..53]), None);

        let mut bad = good;
        bad[0] = b'Z';
        assert_eq!(parse_bmp_header(&bad), None); // magic

        let mut bad = good;
        put_u32(&mut bad, 14, 12);
        assert_eq!(parse_bmp_header(&bad), None); // DIB size != 40

        let mut bad = good;
        put_u16(&mut bad, 26, 2);
        assert_eq!(parse_bmp_header(&bad), None); // planes

        let mut bad = good;
        put_u16(&mut bad, 28, 8);
        assert_eq!(parse_bmp_header(&bad), None); // bpp 8 unsupported

        let mut bad = good;
        put_u16(&mut bad, 28, 16);
        assert_eq!(parse_bmp_header(&bad), None); // bpp 16 unsupported

        let mut bad = good;
        put_u32(&mut bad, 30, 1);
        assert_eq!(parse_bmp_header(&bad), None); // BI_RLE8 compression

        let mut bad = good;
        put_i32(&mut bad, 18, 0);
        assert_eq!(parse_bmp_header(&bad), None); // width 0

        let mut bad = good;
        put_i32(&mut bad, 18, -2);
        assert_eq!(parse_bmp_header(&bad), None); // negative width

        let mut bad = good;
        put_i32(&mut bad, 22, 0);
        assert_eq!(parse_bmp_header(&bad), None); // height 0

        let mut bad = good;
        put_i32(&mut bad, 22, i32::MIN);
        assert_eq!(parse_bmp_header(&bad), None); // unrepresentable height

        let mut bad = good;
        put_u32(&mut bad, 10, 9999);
        assert_eq!(parse_bmp_header(&bad), None); // offset beyond data

        let mut bad = good;
        put_u32(&mut bad, 10, 10);
        assert_eq!(parse_bmp_header(&bad), None); // offset inside header
    }

    #[test]
    fn bmp_truncated_pixels_no_panic() {
        let good = build_2x2_24(false); // bottom-up: row0=blue/white
                                        // Header-only buffer: parses (header is complete), but no
                                        // pixel is reachable.
        let head = &good[..54];
        let info = parse_bmp_header(head).expect("complete header parses");
        assert_eq!(bmp_pixel(head, &info, 0, 0), None);
        let mut dst = [0xFFFF_FFFFu32; 4];
        assert_eq!(decode_bmp_scaled(head, &info, &mut dst, 2, 2), 0);
        assert_eq!(dst, [0xFFFF_FFFF; 4]);

        // One stored row present (54 + 8): only display row y=1
        // (blue/white) is reachable; the top row stays untouched.
        let one_row = &good[..62];
        let info = parse_bmp_header(one_row).unwrap();
        assert_eq!(bmp_pixel(one_row, &info, 0, 1), Some(BLUE));
        assert_eq!(bmp_pixel(one_row, &info, 1, 1), Some(WHITE));
        assert_eq!(bmp_pixel(one_row, &info, 0, 0), None);
        assert_eq!(bmp_pixel(one_row, &info, 1, 0), None);
        let mut dst = [0xFFFF_FFFFu32; 4];
        assert_eq!(decode_bmp_scaled(one_row, &info, &mut dst, 2, 2), 2);
        assert_eq!(dst, [0xFFFF_FFFF, 0xFFFF_FFFF, BLUE, WHITE]);
    }

    #[test]
    fn bmp_garbage_info_and_byte_mutations_no_panic() {
        let data = build_2x2_24(false);
        // Hand-built nonsense geometry.
        let infos = [
            BmpInfo {
                width: -1,
                height: 2,
                top_down: false,
                data_offset: 54,
                row_stride: 8,
                bpp: 24,
            },
            BmpInfo {
                width: 2,
                height: 0,
                top_down: false,
                data_offset: 54,
                row_stride: 8,
                bpp: 24,
            },
            BmpInfo {
                width: 2,
                height: 2,
                top_down: false,
                data_offset: usize::MAX,
                row_stride: 8,
                bpp: 24,
            },
            BmpInfo {
                width: 2,
                height: 2,
                top_down: true,
                data_offset: 54,
                row_stride: 0,
                bpp: 24,
            },
            BmpInfo {
                width: i32::MAX,
                height: i32::MAX,
                top_down: false,
                data_offset: 54,
                row_stride: usize::MAX,
                bpp: 32,
            },
            BmpInfo {
                width: 2,
                height: 2,
                top_down: false,
                data_offset: 54,
                row_stride: 8,
                bpp: 8,
            },
            BmpInfo {
                width: 2,
                height: 2,
                top_down: false,
                data_offset: 0,
                row_stride: 1,
                bpp: 0,
            },
        ];
        for info in infos.iter() {
            let _ = bmp_pixel(&data, info, 0, 0);
            let _ = bmp_pixel(&data, info, 1, 1);
            let mut dst = [0u32; 16];
            let _ = decode_bmp_scaled(&data, info, &mut dst, 4, 4);
            let _ = decode_bmp_scaled(&[], info, &mut dst, 4, 4);
            let _ = decode_bmp_scaled(&data, info, &mut dst, i32::MAX, i32::MAX);
        }
        // Single-byte corruption at every offset: parse may succeed
        // or fail, but pixel access / decode must never panic.
        for i in 0..data.len() {
            let mut copy = data;
            copy[i] = 0xFF;
            if let Some(info) = parse_bmp_header(&copy) {
                let _ = bmp_pixel(&copy, &info, 0, 0);
                let _ = bmp_pixel(&copy, &info, 1, 1);
                let _ = bmp_pixel(&copy, &info, 100, 100);
                let mut dst = [0u32; 16];
                let _ = decode_bmp_scaled(&copy, &info, &mut dst, 4, 4);
                let _ = decode_bmp_scaled(&copy, &info, &mut dst, 7, 3);
            }
        }
        // Every truncated prefix length: no panic anywhere.
        for len in 0..=data.len() {
            let slice = &data[..len];
            if let Some(info) = parse_bmp_header(slice) {
                let _ = bmp_pixel(slice, &info, 0, 0);
                let mut dst = [0u32; 4];
                let _ = decode_bmp_scaled(slice, &info, &mut dst, 2, 2);
            }
        }
    }
}
