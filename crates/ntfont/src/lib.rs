//! `ntfont` — a clean modern stroke (vector-line) font for UI/debug text.
//!
//! This replaces the old bitmap font for kernel/UI text. Every glyph is
//! defined as line segments on a 5-wide x 7-tall unit grid and is rasterised
//! at draw time with Bresenham's algorithm, so the same glyph data renders
//! crisply at any integer `scale` (1 = one pixel per grid unit).
//!
//! # Coordinate system
//!
//! Segment endpoints are `(x1, y1, x2, y2)` in grid units with inclusive
//! ranges `x in 0..=4`, `y in 0..=6`. The cell origin is its top-left:
//! `x` grows right, `y` grows **down** (framebuffer order). At `scale = 1` a
//! glyph therefore paints pixels `x_fast ..= x_fast + 4`, `y_fast ..= y_fast + 6`.
//! All endpoints in all glyph tables are inside the grid and no segment is
//! degenerate (zero-length); both properties are locked in by unit tests.
//!
//! # Coverage
//!
//! `A-Z`, `a-z`, `0-9`, space, and the punctuation set
//! `. , : ; - _ / \ ( ) [ ] < > = + * # % ! ? ' " | $ & @`
//! (27 punctuation characters). Anything else — unsupported ASCII including
//! control characters (`\n`, `\t`, DEL, `~`, `` ` ``, `{`, `}`, `^`, ...),
//! and any non-ASCII `char` — renders as one fallback glyph: a hollow
//! rectangle occupying the whole cell.
//!
//! # Lowercase: small caps at ~70% height
//!
//! Lowercase letters are defined as smaller-height variants of the uppercase
//! shapes (small caps), **baseline-aligned**: uppercase glyphs span
//! `y = 0..=6`, lowercase glyphs span `y = 2..=6`. On the coarse integer
//! grid that 5-of-7-unit span is the closest available rendering of the
//! nominal 70% cap height, and the baseline (`y = 6`, scaled) coincides, so
//! mixed-case text stays on one line. There are deliberately no descenders:
//! `g`, `j`, `p`, `q` and `y` sit on the baseline as small caps. This keeps
//! a single-line API (`draw_text` draws one line; callers split on `\n`).
//!
//! # Drawing model
//!
//! * `scale <= 0` draws nothing, and [`text_width`] / [`text_height`] return 0.
//! * Character advance is `6 * scale` (5 units of glyph + 1 unit tracking);
//!   [`text_width`] trims the trailing tracking unit of the last character.
//! * `bold` draws every segment a second time offset by `(+scale, 0)` —
//!   one grid unit right, i.e. `(+1, 0)` at scale 1 — thickening strokes
//!   horizontally. Bold output is always a superset of the normal output.
//! * Drawing is sink-based and allocation-free: [`GlyphSink`] is the minimal
//!   interface a framebuffer/kernel adapter must bridge. `draw_text` checks
//!   [`GlyphSink::in_bounds`] before every `pixel` call, so partially or
//!   fully off-screen text is safe (including negative origins). Coordinates
//!   are computed with saturating arithmetic; extreme inputs clamp instead
//!   of overflowing.
//!
//! # Anti-aliased text ([`draw_text_aa`])
//!
//! In addition to the stroke font, real anti-aliased TrueType text is
//! available from pre-rasterized glyph atlases (`assets/*.bin`, generated
//! offline by `gen_atlas.py` with PIL/FreeType and embedded via
//! `include_bytes!`): Inter regular (12/13/14/16/20/24), Inter semibold (12/13/14/16/20)
//! and JetBrains Mono (13/16), ASCII 32..=126 — OFL-licensed fonts
//! vendored in `vendor/` so the atlases are freely redistributable. At runtime there is no TTF
//! parsing and no allocation — glyph alpha masks are blitted through
//! [`BlendSink`]. [`FontFace`] selects weight + nominal size; a missing size
//! falls back to the nearest available atlas size (ties go smaller), and
//! `size <= 0` draws nothing. Unknown/control/non-ASCII chars use the space
//! record. Unlike stroke [`text_width`], [`text_width_aa`] does not trim a
//! trailing advance.

#![no_std]

/// Glyph cell width in grid units (inclusive endpoint range `0..=4`).
pub const GLYPH_WIDTH: i32 = 5;
/// Glyph cell height in grid units (inclusive endpoint range `0..=6`).
pub const GLYPH_HEIGHT: i32 = 7;
/// Per-character advance in grid units (glyph width + 1 unit tracking).
pub const CHAR_ADVANCE: i32 = 6;

/// One stroke segment: `(x1, y1, x2, y2)` grid-unit endpoints.
type Seg = (i32, i32, i32, i32);

/// Minimal raster sink `draw_text` renders into.
///
/// A kernel framebuffer adapter bridges its blit/plot routine to these two
/// methods; unit tests (and any off-screen double buffer) implement the same
/// trait over a plain pixel list. `pixel` is only ever called when
/// `in_bounds` returned `true` for that coordinate.
pub trait GlyphSink {
    /// Plot one pixel at `(x, y)` in absolute sink coordinates.
    fn pixel(&mut self, x: i32, y: i32, color: u32);
    /// Return `true` iff `(x, y)` is inside the sink and may be plotted.
    fn in_bounds(&self, x: i32, y: i32) -> bool;
}

/// Segments for the byte `b`, in 5x7 grid units (see crate docs).
///
/// Supported: `A-Z`, `a-z`, `0-9`, space (empty slice), and
/// `. , : ; - _ / \ ( ) [ ] < > = + * # % ! ? ' " | $ & @`.
/// Every other byte returns the hollow-rectangle fallback box.
#[rustfmt::skip]
pub const fn glyph_segments(b: u8) -> &'static [(i32, i32, i32, i32)] {
    match b {
        b'A' => GLYPH_A,
        b'B' => GLYPH_B,
        b'C' => GLYPH_C,
        b'D' => GLYPH_D,
        b'E' => GLYPH_E,
        b'F' => GLYPH_F,
        b'G' => GLYPH_G,
        b'H' => GLYPH_H,
        b'I' => GLYPH_I,
        b'J' => GLYPH_J,
        b'K' => GLYPH_K,
        b'L' => GLYPH_L,
        b'M' => GLYPH_M,
        b'N' => GLYPH_N,
        b'O' => GLYPH_O,
        b'P' => GLYPH_P,
        b'Q' => GLYPH_Q,
        b'R' => GLYPH_R,
        b'S' => GLYPH_S,
        b'T' => GLYPH_T,
        b'U' => GLYPH_U,
        b'V' => GLYPH_V,
        b'W' => GLYPH_W,
        b'X' => GLYPH_X,
        b'Y' => GLYPH_Y,
        b'Z' => GLYPH_Z,
        b'a' => GLYPH_A_SMALL,
        b'b' => GLYPH_B_SMALL,
        b'c' => GLYPH_C_SMALL,
        b'd' => GLYPH_D_SMALL,
        b'e' => GLYPH_E_SMALL,
        b'f' => GLYPH_F_SMALL,
        b'g' => GLYPH_G_SMALL,
        b'h' => GLYPH_H_SMALL,
        b'i' => GLYPH_I_SMALL,
        b'j' => GLYPH_J_SMALL,
        b'k' => GLYPH_K_SMALL,
        b'l' => GLYPH_L_SMALL,
        b'm' => GLYPH_M_SMALL,
        b'n' => GLYPH_N_SMALL,
        b'o' => GLYPH_O_SMALL,
        b'p' => GLYPH_P_SMALL,
        b'q' => GLYPH_Q_SMALL,
        b'r' => GLYPH_R_SMALL,
        b's' => GLYPH_S_SMALL,
        b't' => GLYPH_T_SMALL,
        b'u' => GLYPH_U_SMALL,
        b'v' => GLYPH_V_SMALL,
        b'w' => GLYPH_W_SMALL,
        b'x' => GLYPH_X_SMALL,
        b'y' => GLYPH_Y_SMALL,
        b'z' => GLYPH_Z_SMALL,
        b'0' => GLYPH_0,
        b'1' => GLYPH_1,
        b'2' => GLYPH_2,
        b'3' => GLYPH_3,
        b'4' => GLYPH_4,
        b'5' => GLYPH_5,
        b'6' => GLYPH_6,
        b'7' => GLYPH_7,
        b'8' => GLYPH_8,
        b'9' => GLYPH_9,
        b' ' => EMPTY,
        b'.' => GLYPH_PERIOD,
        b',' => GLYPH_COMMA,
        b':' => GLYPH_COLON,
        b';' => GLYPH_SEMICOLON,
        b'-' => GLYPH_HYPHEN,
        b'_' => GLYPH_UNDERSCORE,
        b'/' => GLYPH_SLASH,
        b'\\' => GLYPH_BACKSLASH,
        b'(' => GLYPH_LPAREN,
        b')' => GLYPH_RPAREN,
        b'[' => GLYPH_LBRACKET,
        b']' => GLYPH_RBRACKET,
        b'<' => GLYPH_LESS,
        b'>' => GLYPH_GREATER,
        b'=' => GLYPH_EQUALS,
        b'+' => GLYPH_PLUS,
        b'*' => GLYPH_STAR,
        b'#' => GLYPH_HASH,
        b'%' => GLYPH_PERCENT,
        b'!' => GLYPH_EXCLAM,
        b'?' => GLYPH_QUESTION,
        b'\'' => GLYPH_APOSTROPHE,
        b'"' => GLYPH_QUOTE,
        b'|' => GLYPH_PIPE,
        b'$' => GLYPH_DOLLAR,
        b'&' => GLYPH_AMPERSAND,
        b'@' => GLYPH_AT,
        _ => FALLBACK_BOX,
    }
}

/// Draw one line of `text` with its cell-origin top-left at `(x, y)`.
///
/// Each `char` occupies one cell advancing `6 * scale` pixels; non-ASCII
/// characters occupy one cell drawn with the fallback box. `scale <= 0`
/// draws nothing. With `bold`, each segment is drawn twice, the second pass
/// offset by `(+scale, 0)` pixels. Lines are Bresenham-rasterised between
/// scaled endpoints (endpoints inclusive). This function never allocates
/// and honours [`GlyphSink::in_bounds`] for every plotted pixel.
pub fn draw_text<S: GlyphSink>(
    sink: &mut S,
    x: i32,
    y: i32,
    text: &str,
    fg: u32,
    scale: i32,
    bold: bool,
) {
    if scale <= 0 {
        return;
    }
    let advance = scale.saturating_mul(CHAR_ADVANCE);
    let mut cx = x;
    for ch in text.chars() {
        let byte: u8 = if ch.is_ascii() {
            ch as u32 as u8
        } else {
            0 // any unsupported byte selects FALLBACK_BOX in glyph_segments
        };
        for &(x1, y1, x2, y2) in glyph_segments(byte) {
            let ax = cx.saturating_add(x1.saturating_mul(scale));
            let ay = y.saturating_add(y1.saturating_mul(scale));
            let bx = cx.saturating_add(x2.saturating_mul(scale));
            let by = y.saturating_add(y2.saturating_mul(scale));
            plot_line(sink, ax, ay, bx, by, fg);
            if bold {
                // Second pass one grid unit right: (+scale, 0) pixels.
                plot_line(
                    sink,
                    ax.saturating_add(scale),
                    ay,
                    bx.saturating_add(scale),
                    by,
                    fg,
                );
            }
        }
        cx = cx.saturating_add(advance);
    }
}

/// Inclusive Bresenham line between `(x1, y1)` and `(x2, y2)` (all octants).
fn plot_line<S: GlyphSink>(sink: &mut S, x1: i32, y1: i32, x2: i32, y2: i32, color: u32) {
    let mut x = x1;
    let mut y = y1;
    let dx = x2.saturating_sub(x1).abs();
    let sx: i32 = if x1 < x2 { 1 } else { -1 };
    let dy = -y2.saturating_sub(y1).abs();
    let sy: i32 = if y1 < y2 { 1 } else { -1 };
    let mut err = dx.saturating_add(dy);
    loop {
        if sink.in_bounds(x, y) {
            sink.pixel(x, y, color);
        }
        if x == x2 && y == y2 {
            break;
        }
        let e2 = err.saturating_mul(2);
        if e2 >= dy {
            err = err.saturating_add(dy);
            x = x.saturating_add(sx);
        }
        if e2 <= dx {
            err = err.saturating_add(dx);
            y = y.saturating_add(sy);
        }
    }
}

/// Pixel width of `text` at `scale`: `chars * 6 * scale - scale` (the last
/// character's tracking unit is trimmed), `0` for empty text. `scale <= 0`
/// yields `0`. Counts Unicode scalar values (`char`s), matching `draw_text`.
pub const fn text_width(text: &str, scale: i32) -> i32 {
    if scale <= 0 {
        return 0;
    }
    // Count chars in const context: UTF-8 continuation bytes (10xxxxxx)
    // are not char starts, every other byte starts exactly one char.
    let bytes = text.as_bytes();
    let mut count: i32 = 0;
    let mut i: usize = 0;
    while i < bytes.len() {
        if bytes[i] & 0xC0 != 0x80 {
            count = count.saturating_add(1);
        }
        i += 1;
    }
    if count == 0 {
        0
    } else {
        count
            .saturating_mul(CHAR_ADVANCE)
            .saturating_mul(scale)
            .saturating_sub(scale)
    }
}

/// Pixel height of one text line at `scale`: `7 * scale` (`0` if `scale <= 0`).
pub const fn text_height(scale: i32) -> i32 {
    if scale <= 0 {
        0
    } else {
        scale.saturating_mul(GLYPH_HEIGHT)
    }
}

// ---------------------------------------------------------------------------
// Anti-aliased TrueType text (pre-rasterized glyph atlas).
//
// Atlases under `assets/*.bin` are generated offline by `gen_atlas.py`
// (PIL/FreeType from the OFL Inter / JetBrains Mono variable fonts in
// `vendor/`) and embedded with `include_bytes!`.
// Runtime performs zero TTF parsing and zero allocation: glyph records are
// parsed in place from the embedded bytes. Atlas format (little-endian):
// header `ascent u16, descent u16`, then 95 records for ASCII 32..=126, each
// `advance i16, w u8, h u8, xoff i8, yoff i8` followed by `w*h` alpha bytes
// (row-major). Offsets are relative to the line-box top-left at draw time.
// ---------------------------------------------------------------------------

/// Raster sink for anti-aliased text ([`draw_text_aa`]).
///
/// `blend_pixel` is only called for pixels with `alpha > 0`. By default
/// (no [`BlendSink::bounds`] override) it is additionally gated by
/// [`BlendSink::in_bounds`] per pixel; sinks that override `bounds` with a
/// finite size get glyph-rectangle clipping instead, and `blend_pixel` is
/// called directly for the (then guaranteed in-bounds) clipped pixels.
/// `alpha` is the glyph coverage in `1..=255`; blending `fg` over the
/// destination is the sink's job (the crate stays colour-space agnostic).
pub trait BlendSink {
    /// Blend foreground `fg` at `(x, y)` with coverage `alpha` (`1..=255`).
    fn blend_pixel(&mut self, x: i32, y: i32, fg: u32, alpha: u32);
    /// Return `true` iff `(x, y)` is inside the sink and may be blended.
    fn in_bounds(&self, x: i32, y: i32) -> bool;
    /// Sink size `(width, height)` of the rectangular region
    /// `[0, width) x [0, height)` for which [`BlendSink::in_bounds`] is
    /// guaranteed `true`. Queried once per [`draw_text_aa`] call.
    ///
    /// The default `(i32::MAX, i32::MAX)` means "unbounded/unknown":
    /// `draw_text_aa` then keeps its per-pixel `in_bounds` checks, so
    /// existing implementors are unaffected. Override only when
    /// `in_bounds` is exactly (or at least covers) that rectangle from the
    /// origin; a non-rectangular `in_bounds` must keep the default.
    fn bounds(&self) -> (i32, i32) {
        (i32::MAX, i32::MAX)
    }
}

/// Font family/weight for [`draw_text_aa`] atlases.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Weight {
    /// Inter regular (vendored `Inter-Variable.ttf`): sizes 12, 13, 14, 16, 20, 24.
    Regular,
    /// Inter semibold (vendored `Inter-Variable.ttf` SemiBold): sizes 12, 13, 14, 16, 20.
    Semibold,
    /// JetBrains Mono (vendored `JetBrainsMono-Variable.ttf`): sizes 13, 16. Uniform advance per char.
    Mono,
}

/// A font selection for the AA API: a [`Weight`] and a nominal pixel size.
///
/// Size fallback: a positive `size` with no exact atlas uses the nearest
/// available size for that weight (ties resolve to the smaller size);
/// `size <= 0` draws nothing and the metric functions return `0`, mirroring
/// the stroke API's `scale <= 0` behaviour.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct FontFace {
    /// Font family/weight.
    pub weight: Weight,
    /// Nominal size in pixels (atlas selection only; see fallback rule).
    pub size: i32,
}

impl FontFace {
    /// Construct a face from a [`Weight`] and nominal pixel `size`.
    pub const fn new(weight: Weight, size: i32) -> Self {
        FontFace { weight, size }
    }
}

/// Number of glyphs per AA atlas: ASCII `32..=126`.
const AA_GLYPH_COUNT: usize = 95;
/// First codepoint in every AA atlas (space).
const AA_FIRST: u32 = 32;
/// Hardened record lookup: unknown/control/non-ASCII chars use space (index 0).
const AA_SPACE_INDEX: usize = 0;

/// Nearest available atlas size to `size` (positive sizes; ties go smaller).
fn aa_nearest_size(size: i32, available: &[i32]) -> i32 {
    let mut best = available[0];
    let mut best_diff = (best as i64 - size as i64).abs();
    for &cand in &available[1..] {
        let diff = (cand as i64 - size as i64).abs();
        if diff < best_diff {
            best = cand;
            best_diff = diff;
        }
    }
    best
}

/// Embedded atlas bytes for `face` (exact match, else nearest size).
///
/// Callers must reject `face.size <= 0` before calling (see [`FontFace`]).
fn aa_atlas(face: FontFace) -> &'static [u8] {
    match face.weight {
        Weight::Regular => match aa_nearest_size(face.size, &[12, 13, 14, 16, 20, 24]) {
            12 => include_bytes!("../assets/reg12.bin"),
            13 => include_bytes!("../assets/reg13.bin"),
            14 => include_bytes!("../assets/reg14.bin"),
            16 => include_bytes!("../assets/reg16.bin"),
            20 => include_bytes!("../assets/reg20.bin"),
            _ => include_bytes!("../assets/reg24.bin"),
        },
        Weight::Semibold => match aa_nearest_size(face.size, &[12, 13, 14, 16, 20]) {
            12 => include_bytes!("../assets/semi12.bin"),
            13 => include_bytes!("../assets/semi13.bin"),
            14 => include_bytes!("../assets/semi14.bin"),
            16 => include_bytes!("../assets/semi16.bin"),
            _ => include_bytes!("../assets/semi20.bin"),
        },
        Weight::Mono => match aa_nearest_size(face.size, &[13, 16]) {
            13 => include_bytes!("../assets/mono13.bin"),
            _ => include_bytes!("../assets/mono16.bin"),
        },
    }
}

/// `(ascent, descent)` from an atlas header; `(0, 0)` if truncated (never
/// for the embedded assets, which are build-time constants).
fn aa_header(atlas: &[u8]) -> (i32, i32) {
    if atlas.len() < 4 {
        return (0, 0);
    }
    (
        u16::from_le_bytes([atlas[0], atlas[1]]) as i32,
        u16::from_le_bytes([atlas[2], atlas[3]]) as i32,
    )
}

/// Precompute record offsets by one sequential walk over `atlas` (the stack
/// array the AA drawing/model functions build once per call, instead of
/// rescanning from glyph 32 for every character).
fn aa_build_offsets(atlas: &[u8], offsets: &mut [u16; AA_GLYPH_COUNT]) {
    let mut pos: usize = 4; // skip header
    for slot in offsets.iter_mut() {
        *slot = pos.min(u16::MAX as usize) as u16;
        if pos + 6 > atlas.len() {
            pos = atlas.len();
            continue;
        }
        let w = atlas[pos + 2] as usize;
        let h = atlas[pos + 3] as usize;
        pos = pos.saturating_add(6).saturating_add(w.saturating_mul(h));
    }
}

/// One parsed AA glyph record (borrowed offsets into the atlas).
struct AaGlyph {
    advance: i32,
    w: i32,
    h: i32,
    xoff: i32,
    yoff: i32,
    /// Offset of the first alpha byte in the atlas.
    mask_offset: usize,
}

/// Parse glyph `index` (`0` = ASCII 32) via precomputed `offsets`.
/// Out-of-range/truncated records (impossible for embedded assets) read as
/// a zero-size glyph with zero advance, so callers stay panic-free.
fn aa_glyph(atlas: &[u8], offsets: &[u16; AA_GLYPH_COUNT], index: usize) -> AaGlyph {
    let empty = AaGlyph {
        advance: 0,
        w: 0,
        h: 0,
        xoff: 0,
        yoff: 0,
        mask_offset: atlas.len(),
    };
    let Some(&off) = offsets.get(index) else {
        return empty;
    };
    let off = off as usize;
    if off + 6 > atlas.len() {
        return empty;
    }
    AaGlyph {
        advance: i16::from_le_bytes([atlas[off], atlas[off + 1]]) as i32,
        w: atlas[off + 2] as i32,
        h: atlas[off + 3] as i32,
        xoff: atlas[off + 4] as i8 as i32,
        yoff: atlas[off + 5] as i8 as i32,
        mask_offset: off + 6,
    }
}

/// Atlas index for `ch`: ASCII 32..=126 map directly; everything else
/// (control, DEL, non-ASCII) falls back to the space record.
fn aa_glyph_index(ch: char) -> usize {
    let code = ch as u32;
    if (AA_FIRST..AA_FIRST + AA_GLYPH_COUNT as u32).contains(&code) {
        (code - AA_FIRST) as usize
    } else {
        AA_SPACE_INDEX
    }
}

/// Draw one line of `text` anti-aliased into `sink` and return the total
/// advance in pixels (the sum of glyph advances; see [`text_width_aa`]).
///
/// `(x, y)` is the top-left of the line box: each glyph is blitted at
/// `(cursor + glyph.xoff, y + glyph.yoff)` row by row, skipping
/// `alpha == 0` pixels. If the sink overrides [`BlendSink::bounds`] with a
/// finite size, each glyph's pixel rectangle is clipped against it once
/// per glyph (fully-outside glyphs are skipped whole) and the intersecting
/// sub-rectangle is blended directly, with no per-pixel
/// [`BlendSink::in_bounds`] calls; sinks keeping the default unbounded
/// `bounds` get the per-pixel `in_bounds` gate instead. Unknown/control/
/// non-ASCII chars draw the space record (nothing painted, space advance).
/// `face.size <= 0` draws nothing and returns `0`. All coordinate
/// arithmetic saturates, so negative or extreme origins clip safely
/// instead of overflowing. This function never allocates.
#[inline]
pub fn draw_text_aa<S: BlendSink>(
    sink: &mut S,
    x: i32,
    y: i32,
    text: &str,
    fg: u32,
    face: FontFace,
) -> i32 {
    if face.size <= 0 {
        return 0;
    }
    // Queried ONCE per call (see BlendSink::bounds): the clipped fast path
    // trusts these dimensions for the whole draw.
    let (bw, bh) = sink.bounds();
    let bounded = bw != i32::MAX || bh != i32::MAX;
    let atlas = aa_atlas(face);
    let mut offsets = [0u16; AA_GLYPH_COUNT];
    aa_build_offsets(atlas, &mut offsets);
    let mut cursor = x;
    let mut total: i32 = 0;
    for ch in text.chars() {
        let glyph = aa_glyph(atlas, &offsets, aa_glyph_index(ch));
        if glyph.w > 0 && glyph.h > 0 {
            let origin_x = cursor.saturating_add(glyph.xoff);
            let origin_y = y.saturating_add(glyph.yoff);
            let w = glyph.w as usize;
            if bounded {
                // Intersect [origin, origin+size) with [0,bw) x [0,bh).
                let clip_x0 = origin_x.max(0);
                let clip_y0 = origin_y.max(0);
                let clip_x1 = origin_x.saturating_add(glyph.w).min(bw);
                let clip_y1 = origin_y.saturating_add(glyph.h).min(bh);
                if clip_x1 > clip_x0 && clip_y1 > clip_y0 {
                    // Mask row/col offsets of the clipped corner. i64 math
                    // so extreme origins cannot overflow; a non-empty clip
                    // lies inside the glyph rect, and the range check keeps
                    // even saturating-add corner cases panic-free.
                    let col0 = clip_x0 as i64 - origin_x as i64;
                    let row0 = clip_y0 as i64 - origin_y as i64;
                    let col1 = clip_x1 as i64 - origin_x as i64;
                    let row1 = clip_y1 as i64 - origin_y as i64;
                    if col0 >= 0 && row0 >= 0 && col1 <= glyph.w as i64 && row1 <= glyph.h as i64 {
                        // Clipped pixels satisfy 0 <= px < bw, 0 <= py < bh,
                        // so blend_pixel may be called directly: the sink
                        // guaranteed in_bounds there via bounds().
                        for row in row0 as i32..row1 as i32 {
                            let py = origin_y.saturating_add(row);
                            let row_start = glyph
                                .mask_offset
                                .saturating_add((row as usize).saturating_mul(w));
                            for col in col0 as i32..col1 as i32 {
                                let mask_idx = row_start.saturating_add(col as usize);
                                let Some(&alpha) = atlas.get(mask_idx) else {
                                    continue;
                                };
                                if alpha == 0 {
                                    continue;
                                }
                                let px = origin_x.saturating_add(col);
                                sink.blend_pixel(px, py, fg, alpha as u32);
                            }
                        }
                    }
                }
            } else {
                for row in 0..glyph.h {
                    let py = origin_y.saturating_add(row);
                    let row_start = glyph
                        .mask_offset
                        .saturating_add((row as usize).saturating_mul(w));
                    for col in 0..glyph.w {
                        let mask_idx = row_start.saturating_add(col as usize);
                        let Some(&alpha) = atlas.get(mask_idx) else {
                            continue;
                        };
                        if alpha == 0 {
                            continue;
                        }
                        let px = origin_x.saturating_add(col);
                        if sink.in_bounds(px, py) {
                            sink.blend_pixel(px, py, fg, alpha as u32);
                        }
                    }
                }
            }
        }
        cursor = cursor.saturating_add(glyph.advance);
        total = total.saturating_add(glyph.advance);
    }
    total
}

/// Width of `text` under `face`: the sum of glyph advances.
///
/// Unlike the stroke [`text_width`], there is **no trailing trim**: the
/// returned value is exactly what [`draw_text_aa`] returns and advances
/// past (including a trailing space's advance). Unknown/control/non-ASCII
/// chars count at the space advance. `face.size <= 0` yields `0`.
#[inline]
pub fn text_width_aa(text: &str, face: FontFace) -> i32 {
    if face.size <= 0 {
        return 0;
    }
    let atlas = aa_atlas(face);
    let mut offsets = [0u16; AA_GLYPH_COUNT];
    aa_build_offsets(atlas, &mut offsets);
    let mut total: i32 = 0;
    for ch in text.chars() {
        let glyph = aa_glyph(atlas, &offsets, aa_glyph_index(ch));
        total = total.saturating_add(glyph.advance);
    }
    total
}

/// Line height (ascent + descent from the atlas header) for `face`:
/// the height of the line box [`draw_text_aa`] draws into. Uses the same
/// nearest-size fallback as the atlas selection (see [`FontFace`]);
/// `face.size <= 0` yields `0`.
pub fn line_height_aa(face: FontFace) -> i32 {
    if face.size <= 0 {
        return 0;
    }
    let (ascent, descent) = aa_header(aa_atlas(face));
    ascent.saturating_add(descent)
}

// ---------------------------------------------------------------------------
// Glyph tables. Sans construction on the 5x7 grid: x 0..=4 left-to-right,
// y 0..=6 top-to-bottom. Wide letters use stems at x=0 and x=4; rounded
// bowls are chamfered octagons (the same corner-cutting is reused by
// C/G/O/Q/@/...). Every segment endpoint lies in the grid and no segment
// is zero-length (enforced by tests).
// ---------------------------------------------------------------------------

const EMPTY: &[Seg] = &[];
/// Hollow rectangle filling the whole cell: the unknown-glyph fallback.
const FALLBACK_BOX: &[Seg] = &[(0, 0, 4, 0), (4, 0, 4, 6), (4, 6, 0, 6), (0, 6, 0, 0)];

// Uppercase A-Z (full height y 0..=6).

const GLYPH_A: &[Seg] = &[(0, 6, 2, 0), (2, 0, 4, 6), (1, 4, 3, 4)];
const GLYPH_B: &[Seg] = &[
    (0, 0, 0, 6),
    (0, 0, 3, 0),
    (3, 0, 4, 1),
    (4, 1, 4, 2),
    (4, 2, 3, 3),
    (0, 3, 3, 3),
    (3, 3, 4, 4),
    (4, 4, 4, 5),
    (4, 5, 3, 6),
    (3, 6, 0, 6),
];
const GLYPH_C: &[Seg] = &[
    (1, 0, 3, 0),
    (3, 0, 4, 1),
    (4, 1, 4, 2),
    (4, 4, 4, 5),
    (4, 5, 3, 6),
    (1, 6, 3, 6),
    (0, 5, 1, 6),
    (0, 1, 0, 5),
    (0, 1, 1, 0),
];
const GLYPH_D: &[Seg] = &[
    (0, 0, 0, 6),
    (0, 0, 3, 0),
    (3, 0, 4, 1),
    (4, 1, 4, 5),
    (4, 5, 3, 6),
    (0, 6, 3, 6),
];
const GLYPH_E: &[Seg] = &[(0, 0, 0, 6), (0, 0, 4, 0), (0, 3, 3, 3), (0, 6, 4, 6)];
const GLYPH_F: &[Seg] = &[(0, 0, 0, 6), (0, 0, 4, 0), (0, 3, 3, 3)];
const GLYPH_G: &[Seg] = &[
    (1, 0, 3, 0),
    (3, 0, 4, 1),
    (4, 1, 4, 3),
    (2, 3, 4, 3),
    (4, 3, 4, 5),
    (4, 5, 3, 6),
    (1, 6, 3, 6),
    (0, 5, 1, 6),
    (0, 1, 0, 5),
    (0, 1, 1, 0),
];
const GLYPH_H: &[Seg] = &[(0, 0, 0, 6), (4, 0, 4, 6), (0, 3, 4, 3)];
const GLYPH_I: &[Seg] = &[(1, 0, 3, 0), (2, 0, 2, 6), (1, 6, 3, 6)];
const GLYPH_J: &[Seg] = &[
    (4, 0, 4, 5),
    (4, 5, 3, 6),
    (1, 6, 3, 6),
    (0, 5, 1, 6),
    (0, 4, 0, 5),
];
const GLYPH_K: &[Seg] = &[(0, 0, 0, 6), (4, 0, 1, 3), (0, 3, 1, 3), (1, 3, 4, 6)];
const GLYPH_L: &[Seg] = &[(0, 0, 0, 6), (0, 6, 4, 6)];
const GLYPH_M: &[Seg] = &[(0, 0, 0, 6), (0, 0, 2, 3), (2, 3, 4, 0), (4, 0, 4, 6)];
const GLYPH_N: &[Seg] = &[(0, 0, 0, 6), (0, 0, 4, 6), (4, 0, 4, 6)];
const GLYPH_O: &[Seg] = &[
    (1, 0, 3, 0),
    (3, 0, 4, 1),
    (4, 1, 4, 5),
    (4, 5, 3, 6),
    (1, 6, 3, 6),
    (0, 5, 1, 6),
    (0, 1, 0, 5),
    (0, 1, 1, 0),
];
const GLYPH_P: &[Seg] = &[
    (0, 0, 0, 6),
    (0, 0, 3, 0),
    (3, 0, 4, 1),
    (4, 1, 4, 2),
    (4, 2, 3, 3),
    (0, 3, 3, 3),
];
const GLYPH_Q: &[Seg] = &[
    (1, 0, 3, 0),
    (3, 0, 4, 1),
    (4, 1, 4, 5),
    (4, 5, 3, 6),
    (1, 6, 3, 6),
    (0, 5, 1, 6),
    (0, 1, 0, 5),
    (0, 1, 1, 0),
    (2, 4, 4, 6),
];
const GLYPH_R: &[Seg] = &[
    (0, 0, 0, 6),
    (0, 0, 3, 0),
    (3, 0, 4, 1),
    (4, 1, 4, 2),
    (4, 2, 3, 3),
    (0, 3, 3, 3),
    (2, 3, 4, 6),
];
const GLYPH_S: &[Seg] = &[
    (4, 1, 3, 0),
    (1, 0, 3, 0),
    (0, 1, 1, 0),
    (0, 1, 0, 2),
    (0, 2, 1, 3),
    (1, 3, 3, 3),
    (3, 3, 4, 4),
    (4, 4, 4, 5),
    (4, 5, 3, 6),
    (1, 6, 3, 6),
    (0, 5, 1, 6),
];
const GLYPH_T: &[Seg] = &[(0, 0, 4, 0), (2, 0, 2, 6)];
const GLYPH_U: &[Seg] = &[
    (0, 0, 0, 5),
    (0, 5, 1, 6),
    (1, 6, 3, 6),
    (3, 6, 4, 5),
    (4, 5, 4, 0),
];
const GLYPH_V: &[Seg] = &[(0, 0, 2, 6), (2, 6, 4, 0)];
const GLYPH_W: &[Seg] = &[(0, 0, 1, 6), (1, 6, 2, 3), (2, 3, 3, 6), (3, 6, 4, 0)];
const GLYPH_X: &[Seg] = &[(0, 0, 4, 6), (4, 0, 0, 6)];
const GLYPH_Y: &[Seg] = &[(0, 0, 2, 3), (4, 0, 2, 3), (2, 3, 2, 6)];
const GLYPH_Z: &[Seg] = &[(0, 0, 4, 0), (4, 0, 0, 6), (0, 6, 4, 6)];

// Lowercase a-z: small caps, y 2..=6 (baseline-aligned, see crate docs).

const GLYPH_A_SMALL: &[Seg] = &[(0, 6, 2, 2), (2, 2, 4, 6), (1, 5, 3, 5)];
const GLYPH_B_SMALL: &[Seg] = &[
    (0, 2, 0, 6),
    (0, 2, 3, 2),
    (3, 2, 4, 3),
    (4, 3, 3, 4),
    (0, 4, 3, 4),
    (3, 4, 4, 5),
    (4, 5, 3, 6),
    (0, 6, 3, 6),
];
const GLYPH_C_SMALL: &[Seg] = &[
    (1, 2, 3, 2),
    (3, 2, 4, 3),
    (4, 5, 3, 6),
    (1, 6, 3, 6),
    (0, 5, 1, 6),
    (0, 3, 0, 5),
    (0, 3, 1, 2),
];
const GLYPH_D_SMALL: &[Seg] = &[
    (0, 2, 0, 6),
    (0, 2, 3, 2),
    (3, 2, 4, 3),
    (4, 3, 4, 5),
    (4, 5, 3, 6),
    (0, 6, 3, 6),
];
const GLYPH_E_SMALL: &[Seg] = &[(0, 2, 0, 6), (0, 2, 4, 2), (0, 4, 3, 4), (0, 6, 4, 6)];
const GLYPH_F_SMALL: &[Seg] = &[(0, 2, 0, 6), (0, 2, 4, 2), (0, 4, 3, 4)];
const GLYPH_G_SMALL: &[Seg] = &[
    (1, 2, 3, 2),
    (3, 2, 4, 3),
    (4, 3, 4, 4),
    (2, 4, 4, 4),
    (4, 4, 4, 5),
    (4, 5, 3, 6),
    (1, 6, 3, 6),
    (0, 5, 1, 6),
    (0, 3, 0, 5),
    (0, 3, 1, 2),
];
const GLYPH_H_SMALL: &[Seg] = &[(0, 2, 0, 6), (4, 2, 4, 6), (0, 4, 4, 4)];
const GLYPH_I_SMALL: &[Seg] = &[(1, 2, 3, 2), (2, 2, 2, 6), (1, 6, 3, 6)];
const GLYPH_J_SMALL: &[Seg] = &[
    (4, 2, 4, 5),
    (4, 5, 3, 6),
    (1, 6, 3, 6),
    (0, 5, 1, 6),
    (0, 4, 0, 5),
];
const GLYPH_K_SMALL: &[Seg] = &[(0, 2, 0, 6), (4, 2, 1, 4), (0, 4, 1, 4), (1, 4, 4, 6)];
const GLYPH_L_SMALL: &[Seg] = &[(0, 2, 0, 6), (0, 6, 4, 6)];
const GLYPH_M_SMALL: &[Seg] = &[(0, 2, 0, 6), (0, 2, 2, 4), (2, 4, 4, 2), (4, 2, 4, 6)];
const GLYPH_N_SMALL: &[Seg] = &[(0, 2, 0, 6), (0, 2, 4, 6), (4, 2, 4, 6)];
const GLYPH_O_SMALL: &[Seg] = &[
    (1, 2, 3, 2),
    (3, 2, 4, 3),
    (4, 3, 4, 5),
    (4, 5, 3, 6),
    (1, 6, 3, 6),
    (0, 5, 1, 6),
    (0, 3, 0, 5),
    (0, 3, 1, 2),
];
const GLYPH_P_SMALL: &[Seg] = &[
    (0, 2, 0, 6),
    (0, 2, 3, 2),
    (3, 2, 4, 3),
    (4, 3, 3, 4),
    (0, 4, 3, 4),
];
const GLYPH_Q_SMALL: &[Seg] = &[
    (1, 2, 3, 2),
    (3, 2, 4, 3),
    (4, 3, 4, 5),
    (4, 5, 3, 6),
    (1, 6, 3, 6),
    (0, 5, 1, 6),
    (0, 3, 0, 5),
    (0, 3, 1, 2),
    (2, 5, 4, 6),
];
const GLYPH_R_SMALL: &[Seg] = &[
    (0, 2, 0, 6),
    (0, 2, 3, 2),
    (3, 2, 4, 3),
    (4, 3, 3, 4),
    (0, 4, 3, 4),
    (2, 4, 4, 6),
];
const GLYPH_S_SMALL: &[Seg] = &[
    (4, 3, 3, 2),
    (1, 2, 3, 2),
    (0, 3, 1, 2),
    (0, 3, 1, 4),
    (1, 4, 3, 4),
    (3, 4, 4, 5),
    (4, 5, 3, 6),
    (1, 6, 3, 6),
    (0, 5, 1, 6),
];
const GLYPH_T_SMALL: &[Seg] = &[(0, 2, 4, 2), (2, 2, 2, 6)];
const GLYPH_U_SMALL: &[Seg] = &[
    (0, 2, 0, 5),
    (0, 5, 1, 6),
    (1, 6, 3, 6),
    (3, 6, 4, 5),
    (4, 5, 4, 2),
];
const GLYPH_V_SMALL: &[Seg] = &[(0, 2, 2, 6), (2, 6, 4, 2)];
const GLYPH_W_SMALL: &[Seg] = &[(0, 2, 1, 6), (1, 6, 2, 4), (2, 4, 3, 6), (3, 6, 4, 2)];
const GLYPH_X_SMALL: &[Seg] = &[(0, 2, 4, 6), (4, 2, 0, 6)];
const GLYPH_Y_SMALL: &[Seg] = &[(0, 2, 2, 4), (4, 2, 2, 4), (2, 4, 2, 6)];
const GLYPH_Z_SMALL: &[Seg] = &[(0, 2, 4, 2), (4, 2, 0, 6), (0, 6, 4, 6)];

// Digits 0-9. `0` is a narrower hexagon than the wide octagonal `O` so the
// pair stays distinct.

const GLYPH_0: &[Seg] = &[
    (2, 0, 3, 1),
    (3, 1, 3, 5),
    (3, 5, 2, 6),
    (1, 5, 2, 6),
    (1, 1, 1, 5),
    (1, 1, 2, 0),
];
const GLYPH_1: &[Seg] = &[(1, 2, 2, 0), (2, 0, 2, 6), (1, 6, 3, 6)];
const GLYPH_2: &[Seg] = &[
    (1, 0, 3, 0),
    (3, 0, 4, 1),
    (4, 1, 4, 3),
    (4, 3, 0, 6),
    (0, 6, 4, 6),
];
const GLYPH_3: &[Seg] = &[
    (1, 0, 3, 0),
    (3, 0, 4, 1),
    (4, 1, 4, 2),
    (4, 2, 3, 3),
    (2, 3, 3, 3),
    (3, 3, 4, 4),
    (4, 4, 4, 5),
    (4, 5, 3, 6),
    (1, 6, 3, 6),
];
const GLYPH_4: &[Seg] = &[(3, 0, 3, 6), (0, 4, 3, 2), (0, 4, 4, 4)];
const GLYPH_5: &[Seg] = &[
    (0, 0, 4, 0),
    (0, 0, 0, 3),
    (0, 3, 3, 3),
    (3, 3, 4, 4),
    (4, 4, 4, 5),
    (4, 5, 3, 6),
    (1, 6, 3, 6),
];
const GLYPH_6: &[Seg] = &[
    (4, 1, 3, 0),
    (1, 0, 3, 0),
    (0, 1, 1, 0),
    (0, 1, 0, 5),
    (0, 5, 1, 6),
    (1, 6, 3, 6),
    (3, 6, 4, 5),
    (4, 4, 4, 5),
    (3, 3, 4, 4),
    (0, 3, 3, 3),
];
const GLYPH_7: &[Seg] = &[(0, 0, 4, 0), (4, 0, 2, 6)];
const GLYPH_8: &[Seg] = &[
    (1, 0, 3, 0),
    (3, 0, 4, 1),
    (4, 1, 4, 2),
    (4, 2, 3, 3),
    (1, 3, 3, 3),
    (0, 2, 1, 3),
    (0, 1, 0, 2),
    (0, 1, 1, 0),
    (0, 4, 1, 3),
    (0, 4, 0, 5),
    (0, 5, 1, 6),
    (1, 6, 3, 6),
    (3, 6, 4, 5),
    (4, 4, 4, 5),
    (3, 3, 4, 4),
];
const GLYPH_9: &[Seg] = &[
    (1, 0, 3, 0),
    (3, 0, 4, 1),
    (4, 1, 4, 5),
    (4, 5, 3, 6),
    (1, 6, 3, 6),
    (0, 5, 1, 6),
    (0, 1, 1, 0),
    (0, 1, 0, 2),
    (0, 2, 1, 3),
    (1, 3, 3, 3),
    (3, 3, 4, 4),
];

// Punctuation. Dots (`.`, `!`, `?`, `:` ...) are small diamonds so they stay
// visible at scale 1 and grow into diamonds when scaled.

const GLYPH_PERIOD: &[Seg] = &[(2, 4, 3, 5), (3, 5, 2, 6), (1, 5, 2, 6), (1, 5, 2, 4)];
const GLYPH_COMMA: &[Seg] = &[
    (1, 4, 3, 4),
    (3, 4, 3, 5),
    (1, 5, 3, 5),
    (1, 4, 1, 5),
    (0, 6, 1, 5),
];
const GLYPH_COLON: &[Seg] = &[
    (2, 0, 3, 1),
    (3, 1, 2, 2),
    (1, 1, 2, 2),
    (1, 1, 2, 0),
    (2, 4, 3, 5),
    (3, 5, 2, 6),
    (1, 5, 2, 6),
    (1, 5, 2, 4),
];
const GLYPH_SEMICOLON: &[Seg] = &[
    (2, 0, 3, 1),
    (3, 1, 2, 2),
    (1, 1, 2, 2),
    (1, 1, 2, 0),
    (1, 4, 3, 4),
    (3, 4, 3, 5),
    (1, 5, 3, 5),
    (1, 4, 1, 5),
    (0, 6, 1, 5),
];
const GLYPH_HYPHEN: &[Seg] = &[(1, 3, 3, 3)];
const GLYPH_UNDERSCORE: &[Seg] = &[(0, 6, 4, 6)];
const GLYPH_SLASH: &[Seg] = &[(0, 6, 4, 0)];
const GLYPH_BACKSLASH: &[Seg] = &[(0, 0, 4, 6)];
const GLYPH_LPAREN: &[Seg] = &[
    (3, 0, 1, 1),
    (1, 1, 0, 2),
    (0, 2, 0, 4),
    (0, 4, 1, 5),
    (1, 5, 3, 6),
];
const GLYPH_RPAREN: &[Seg] = &[
    (1, 0, 3, 1),
    (3, 1, 4, 2),
    (4, 2, 4, 4),
    (3, 5, 4, 4),
    (1, 6, 3, 5),
];
const GLYPH_LBRACKET: &[Seg] = &[(3, 0, 1, 0), (1, 0, 1, 6), (1, 6, 3, 6)];
const GLYPH_RBRACKET: &[Seg] = &[(1, 0, 3, 0), (3, 0, 3, 6), (1, 6, 3, 6)];
const GLYPH_LESS: &[Seg] = &[(4, 1, 0, 3), (0, 3, 4, 5)];
const GLYPH_GREATER: &[Seg] = &[(0, 1, 4, 3), (4, 3, 0, 5)];
const GLYPH_EQUALS: &[Seg] = &[(0, 2, 4, 2), (0, 4, 4, 4)];
const GLYPH_PLUS: &[Seg] = &[(2, 1, 2, 5), (1, 3, 3, 3)];
const GLYPH_STAR: &[Seg] = &[(2, 1, 2, 5), (0, 2, 4, 4), (4, 2, 0, 4)];
const GLYPH_HASH: &[Seg] = &[(1, 0, 1, 6), (3, 0, 3, 6), (0, 2, 4, 2), (0, 4, 4, 4)];
const GLYPH_PERCENT: &[Seg] = &[
    (1, 0, 2, 1),
    (2, 1, 1, 2),
    (0, 1, 1, 2),
    (0, 1, 1, 0),
    (3, 4, 4, 5),
    (4, 5, 3, 6),
    (2, 5, 3, 6),
    (2, 5, 3, 4),
    (0, 6, 4, 0),
];
const GLYPH_EXCLAM: &[Seg] = &[
    (2, 0, 2, 4),
    (2, 4, 3, 5),
    (3, 5, 2, 6),
    (1, 5, 2, 6),
    (1, 5, 2, 4),
];
const GLYPH_QUESTION: &[Seg] = &[
    (1, 0, 3, 0),
    (3, 0, 4, 1),
    (4, 1, 4, 2),
    (3, 3, 4, 2),
    (2, 3, 3, 3),
    (2, 3, 2, 4),
    (2, 4, 3, 5),
    (3, 5, 2, 6),
    (1, 5, 2, 6),
    (1, 5, 2, 4),
];
const GLYPH_APOSTROPHE: &[Seg] = &[(3, 0, 2, 2)];
const GLYPH_QUOTE: &[Seg] = &[(1, 0, 0, 2), (3, 0, 2, 2)];
const GLYPH_PIPE: &[Seg] = &[(2, 0, 2, 6)];
const GLYPH_DOLLAR: &[Seg] = &[
    (4, 1, 3, 0),
    (1, 0, 3, 0),
    (0, 1, 1, 0),
    (0, 1, 0, 2),
    (0, 2, 1, 3),
    (1, 3, 3, 3),
    (3, 3, 4, 4),
    (4, 4, 4, 5),
    (4, 5, 3, 6),
    (1, 6, 3, 6),
    (0, 5, 1, 6),
    (2, 0, 2, 6),
];
const GLYPH_AMPERSAND: &[Seg] = &[
    (1, 0, 2, 0),
    (2, 0, 4, 1),
    (4, 1, 4, 2),
    (3, 3, 4, 2),
    (1, 3, 3, 3),
    (0, 2, 1, 3),
    (0, 1, 0, 2),
    (0, 1, 1, 0),
    (0, 4, 2, 3),
    (0, 4, 0, 5),
    (0, 5, 1, 6),
    (1, 6, 3, 6),
    (3, 6, 4, 5),
    (4, 4, 4, 5),
    (3, 3, 4, 4),
    (3, 4, 4, 6),
];
const GLYPH_AT: &[Seg] = &[
    (1, 0, 3, 0),
    (3, 0, 4, 1),
    (4, 1, 4, 5),
    (4, 5, 3, 6),
    (1, 6, 3, 6),
    (0, 5, 1, 6),
    (0, 1, 0, 5),
    (0, 1, 1, 0),
    (2, 1, 3, 2),
    (3, 2, 3, 4),
    (2, 5, 3, 4),
    (1, 4, 2, 5),
    (1, 2, 1, 4),
    (1, 2, 2, 1),
    (3, 4, 4, 6),
];

#[cfg(test)]
mod tests {
    use super::*;

    /// Every byte with a dedicated glyph: A-Z, a-z, 0-9, space, punctuation.
    const SUPPORTED: &[u8] =
        b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789 .,:;-_/\\()[]<>=+*#!?'\"|%$&@";

    const CAPACITY: usize = 4096;

    struct TestSink {
        pixels: [(i32, i32); CAPACITY],
        len: usize,
        oob_calls: usize,
        width: i32,
        height: i32,
    }

    impl TestSink {
        fn new(width: i32, height: i32) -> Self {
            TestSink {
                pixels: [(0, 0); CAPACITY],
                len: 0,
                oob_calls: 0,
                width,
                height,
            }
        }
        fn has(&self, x: i32, y: i32) -> bool {
            self.pixels[..self.len].contains(&(x, y))
        }
        fn is_empty(&self) -> bool {
            self.len == 0
        }
        fn max_x(&self) -> i32 {
            let mut m = i32::MIN;
            for &(x, _) in &self.pixels[..self.len] {
                if x > m {
                    m = x;
                }
            }
            m
        }
        fn max_y(&self) -> i32 {
            let mut m = i32::MIN;
            for &(_, y) in &self.pixels[..self.len] {
                if y > m {
                    m = y;
                }
            }
            m
        }
        fn min_y(&self) -> i32 {
            let mut m = i32::MAX;
            for &(_, y) in &self.pixels[..self.len] {
                if y < m {
                    m = y;
                }
            }
            m
        }
    }

    impl GlyphSink for TestSink {
        fn pixel(&mut self, x: i32, y: i32, _color: u32) {
            if !self.in_bounds(x, y) {
                self.oob_calls += 1;
                return;
            }
            assert!(self.len < CAPACITY, "test sink overflow");
            self.pixels[self.len] = (x, y);
            self.len += 1;
        }
        fn in_bounds(&self, x: i32, y: i32) -> bool {
            x >= 0 && x < self.width && y >= 0 && y < self.height
        }
    }

    fn y_range(segs: &[(i32, i32, i32, i32)]) -> (i32, i32) {
        let mut lo = i32::MAX;
        let mut hi = i32::MIN;
        for &(_, y1, _, y2) in segs {
            if y1 < lo {
                lo = y1;
            }
            if y2 < lo {
                lo = y2;
            }
            if y1 > hi {
                hi = y1;
            }
            if y2 > hi {
                hi = y2;
            }
        }
        (lo, hi)
    }

    #[test]
    fn supported_set_is_90_bytes() {
        assert_eq!(SUPPORTED.len(), 90);
    }

    #[test]
    fn every_supported_byte_has_valid_segments_except_space() {
        for &b in SUPPORTED {
            let segs = glyph_segments(b);
            if b == b' ' {
                assert!(segs.is_empty(), "space must be empty");
                continue;
            }
            assert!(!segs.is_empty(), "byte {} ({:#04x}) has no segments", b, b);
            for &(x1, y1, x2, y2) in segs {
                // GLYPH_WIDTH=5 / GLYPH_HEIGHT=7 are cell sizes, so the
                // inclusive endpoint ranges are 0..=4 and 0..=6.
                assert!(
                    (0..GLYPH_WIDTH).contains(&x1) && (0..GLYPH_WIDTH).contains(&x2),
                    "byte {} x out of grid: ({x1},{y1})-({x2},{y2})",
                    b
                );
                assert!(
                    (0..GLYPH_HEIGHT).contains(&y1) && (0..GLYPH_HEIGHT).contains(&y2),
                    "byte {} y out of grid: ({x1},{y1})-({x2},{y2})",
                    b
                );
                assert!(
                    x1 != x2 || y1 != y2,
                    "byte {} has degenerate segment ({x1},{y1})-({x2},{y2})",
                    b
                );
            }
        }
    }

    #[test]
    fn unsupported_bytes_fall_back_to_box() {
        for b in [
            0u8, 1, 9, 10, 13, 0x1F, 0x7F, b'~', b'`', b'{', b'}', b'^', 0x80, 0xFF,
        ] {
            assert_eq!(
                glyph_segments(b),
                FALLBACK_BOX,
                "byte {b:#04x} must fall back"
            );
        }
    }

    #[test]
    fn all_supported_glyphs_are_pairwise_distinct() {
        for (i, &a) in SUPPORTED.iter().enumerate() {
            for &b in &SUPPORTED[i + 1..] {
                assert_ne!(
                    glyph_segments(a),
                    glyph_segments(b),
                    "bytes {a} and {b} must differ"
                );
            }
        }
        assert_ne!(glyph_segments(b'A'), glyph_segments(b'B'));
        assert_ne!(glyph_segments(b'O'), glyph_segments(b'0'));
    }

    #[test]
    fn lowercase_is_small_caps_on_uppercase_baseline() {
        for up in b'A'..=b'Z' {
            let lo = up + (b'a' - b'A');
            let (ulo, uhi) = y_range(glyph_segments(up));
            let (llo, lhi) = y_range(glyph_segments(lo));
            assert_eq!(
                (ulo, uhi),
                (0, 6),
                "uppercase {} spans full height",
                up as char
            );
            // 5 of 7 units tall (~70% nominal on the integer grid), same baseline.
            assert_eq!((llo, lhi), (2, 6), "lowercase {} spans y 2..=6", lo as char);
            assert_eq!(
                lhi, uhi,
                "letter {} baseline must match uppercase",
                lo as char
            );
            assert_ne!(glyph_segments(lo), glyph_segments(up));
        }
    }

    #[test]
    fn text_width_math() {
        // Const-context evaluation is part of the contract.
        // Cell 5 wide, advance 6: width = chars * 6 * scale - scale.
        const W: i32 = text_width("ABC", 2);
        assert_eq!(W, 34);
        assert_eq!(text_width("", 1), 0);
        assert_eq!(text_width("", 5), 0);
        assert_eq!(text_width("A", 1), 5);
        assert_eq!(text_width("AB", 1), 11);
        assert_eq!(text_width("ABC", 1), 17);
        assert_eq!(text_width("ABC", 3), 51);
        assert_eq!(text_width("A", 0), 0);
        assert_eq!(text_width("ABC", -2), 0);
        // Non-ASCII counts as one char (one fallback cell), not two bytes.
        assert_eq!(text_width("\u{00e9}\u{00e9}", 1), 11);
    }

    #[test]
    fn text_height_math() {
        const H: i32 = text_height(2);
        assert_eq!(H, 14);
        assert_eq!(text_height(1), 7);
        assert_eq!(text_height(3), 21);
        assert_eq!(text_height(0), 0);
        assert_eq!(text_height(-1), 0);
    }

    #[test]
    fn draw_a_has_apex_both_legs_and_crossbar() {
        let mut sink = TestSink::new(32, 32);
        draw_text(&mut sink, 0, 0, "A", 0xFFFF_FFFF, 1, false);
        assert!(sink.has(2, 0), "apex pixel missing");
        assert_eq!(sink.min_y(), 0, "pixels in top row required");
        assert!(sink.has(0, 6), "left leg foot missing");
        assert!(sink.has(4, 6), "right leg foot missing");
        assert!(sink.has(2, 4), "crossbar pixel missing");
        assert_eq!(sink.max_x(), 4);
        assert_eq!(sink.max_y(), 6);
        assert_eq!(sink.oob_calls, 0);
    }

    #[test]
    fn draw_scale2_doubles_coordinates() {
        let mut sink = TestSink::new(64, 64);
        draw_text(&mut sink, 5, 7, "A", 1, 2, false);
        assert!(sink.has(5 + 4, 7), "scaled apex (2*2) missing");
        assert!(sink.has(5, 7 + 12), "scaled left foot missing");
        assert!(sink.has(5 + 8, 7 + 12), "scaled right foot missing");
        assert_eq!(sink.max_x(), 5 + 8);
        assert_eq!(sink.max_y(), 7 + 12);
    }

    #[test]
    fn bold_is_superset_and_shifts_by_one_unit() {
        let mut normal = TestSink::new(64, 64);
        draw_text(&mut normal, 0, 0, "AB", 1, 1, false);
        let mut bold = TestSink::new(64, 64);
        draw_text(&mut bold, 0, 0, "AB", 1, 1, true);
        for &(x, y) in &normal.pixels[..normal.len] {
            assert!(bold.has(x, y), "bold must contain normal pixel ({x},{y})");
        }
        assert!(bold.len > normal.len, "bold must add pixels");

        // '-' segment (1,3)-(3,3): bold twin ends one unit further right.
        let mut n = TestSink::new(32, 32);
        draw_text(&mut n, 0, 0, "-", 1, 1, false);
        let mut b = TestSink::new(32, 32);
        draw_text(&mut b, 0, 0, "-", 1, 1, true);
        assert!(b.has(4, 3) && !n.has(4, 3), "+1 bold-only pixel at scale 1");

        let mut b2 = TestSink::new(64, 64);
        draw_text(&mut b2, 0, 0, "-", 1, 2, false);
        let mut b2b = TestSink::new(64, 64);
        draw_text(&mut b2b, 0, 0, "-", 1, 2, true);
        assert!(
            b2b.has(8, 6) && !b2.has(8, 6),
            "+scale bold-only pixel at scale 2"
        );
    }

    #[test]
    fn unknown_char_draws_fallback_box_border() {
        let mut sink = TestSink::new(32, 32);
        draw_text(&mut sink, 2, 3, "~", 1, 1, false); // '~' is unsupported
        for &(x, y) in &[
            (2, 3),
            (6, 3),
            (6, 9),
            (2, 9),
            (4, 3),
            (6, 6),
            (4, 9),
            (2, 6),
        ] {
            assert!(sink.has(x, y), "box border pixel ({x},{y}) missing");
        }
        // Non-ASCII char: exactly one fallback cell.
        let mut sink2 = TestSink::new(32, 32);
        draw_text(&mut sink2, 0, 0, "\u{00e9}", 1, 1, false);
        assert!(sink2.has(0, 0) && sink2.has(4, 0) && sink2.has(4, 6) && sink2.has(0, 6));
        assert_eq!(sink2.max_x(), 4);
    }

    #[test]
    fn scale_zero_or_negative_draws_nothing() {
        for scale in [0, -1, -5] {
            let mut sink = TestSink::new(32, 32);
            draw_text(&mut sink, 0, 0, "ABC abc 123", 1, scale, true);
            assert!(sink.is_empty(), "scale {scale} must draw nothing");
        }
    }

    #[test]
    fn advance_positions_second_char_and_space_is_blank() {
        let mut sink = TestSink::new(64, 32);
        draw_text(&mut sink, 0, 0, "AA", 1, 1, false);
        assert!(sink.has(2, 0), "first apex");
        assert!(sink.has(6 + 2, 0), "second apex after 6-unit advance");
        assert!(sink.has(6 + 4, 6), "second right foot");
        assert_eq!(sink.max_x(), 10);

        let mut spaced = TestSink::new(64, 32);
        draw_text(&mut spaced, 0, 0, "A A", 1, 1, false);
        assert!(spaced.has(12 + 2, 0), "apex after blank space cell");
        for x in 6..=11 {
            assert!(
                !spaced.has(x, 0),
                "space cell column {x} must be blank at top"
            );
        }
    }

    #[test]
    fn drawing_is_clipped_by_in_bounds() {
        // Tiny sink: only the top-left 4x4 corner may receive pixels.
        let mut sink = TestSink::new(4, 4);
        draw_text(&mut sink, 0, 0, "AB", 1, 1, false);
        assert_eq!(
            sink.oob_calls, 0,
            "draw_text must gate pixel() with in_bounds()"
        );
        for &(x, y) in &sink.pixels[..sink.len] {
            assert!((0..4).contains(&x) && (0..4).contains(&y));
        }
        assert!(!sink.is_empty(), "in-bounds corner pixels should be drawn");

        // Negative origin must not panic and must still draw the visible part.
        let mut neg = TestSink::new(32, 32);
        draw_text(&mut neg, -2, -1, "A", 1, 1, false);
        assert_eq!(neg.oob_calls, 0);
        assert!(!neg.is_empty());
        assert!(neg.has(0, 0), "left-leg pixel at (0,0) expected");
    }

    #[test]
    fn lowercase_draws_shorter_than_uppercase_same_baseline() {
        let mut upper = TestSink::new(32, 32);
        draw_text(&mut upper, 0, 0, "A", 1, 2, false);
        let mut lower = TestSink::new(32, 32);
        draw_text(&mut lower, 0, 0, "a", 1, 2, false);
        assert_eq!(upper.min_y(), 0);
        assert_eq!(lower.min_y(), 4); // 2 grid units * scale 2
        assert_eq!(upper.max_y(), 12);
        assert_eq!(lower.max_y(), 12, "baselines coincide");
    }

    // -- Anti-aliased atlas API tests -------------------------------------

    const BLEND_CAPACITY: usize = 4096;

    /// Fixed-buffer [`BlendSink`] (no HashMap, no allocation).
    struct TestBlendSink {
        pixels: [(i32, i32, u32); BLEND_CAPACITY], // (x, y, alpha)
        len: usize,
        oob_calls: usize,
        width: i32,
        height: i32,
    }

    impl TestBlendSink {
        fn new(width: i32, height: i32) -> Self {
            TestBlendSink {
                pixels: [(0, 0, 0); BLEND_CAPACITY],
                len: 0,
                oob_calls: 0,
                width,
                height,
            }
        }
        fn is_empty(&self) -> bool {
            self.len == 0
        }
        fn min_y(&self) -> i32 {
            let mut m = i32::MAX;
            for &(_, y, _) in &self.pixels[..self.len] {
                if y < m {
                    m = y;
                }
            }
            m
        }
        fn any_alpha_positive_with_y_lt(&self, limit: i32) -> bool {
            self.pixels[..self.len]
                .iter()
                .any(|&(_, y, a)| a > 0 && y < limit)
        }
    }

    impl BlendSink for TestBlendSink {
        fn blend_pixel(&mut self, x: i32, y: i32, _fg: u32, alpha: u32) {
            if !self.in_bounds(x, y) {
                self.oob_calls += 1;
                return;
            }
            assert!(self.len < BLEND_CAPACITY, "test blend sink overflow");
            self.pixels[self.len] = (x, y, alpha);
            self.len += 1;
        }
        fn in_bounds(&self, x: i32, y: i32) -> bool {
            x >= 0 && x < self.width && y >= 0 && y < self.height
        }
        // Finite bounds: existing AA tests now exercise the clipped
        // fast path in draw_text_aa (no per-pixel in_bounds calls).
        fn bounds(&self) -> (i32, i32) {
            (self.width, self.height)
        }
    }

    #[test]
    fn aa_a_produces_alpha_pixels_in_upper_rows_and_width_matches() {
        let face = FontFace::new(Weight::Regular, 16);
        let mut sink = TestBlendSink::new(64, 64);
        let drawn = draw_text_aa(&mut sink, 0, 0, "A", 0xFFFF_FFFF, face);
        assert!(drawn > 0, "advance must be positive");
        assert_eq!(drawn, text_width_aa("A", face));
        assert!(!sink.is_empty(), "'A' must paint pixels");
        assert_eq!(
            sink.oob_calls, 0,
            "draw must only blend in-bounds pixels (bounds clip / in_bounds gate)"
        );
        for &(_, _, alpha) in &sink.pixels[..sink.len] {
            assert!((1..=255).contains(&alpha), "recorded alpha must be 1..=255");
        }
        let line = line_height_aa(face);
        assert!(
            sink.any_alpha_positive_with_y_lt(line / 2),
            "'A' must have alpha>0 pixels in upper rows (min_y={}, line={})",
            sink.min_y(),
            line
        );
    }

    #[test]
    fn aa_draw_return_equals_text_width_aa() {
        let face = FontFace::new(Weight::Regular, 16);
        let mut sink = TestBlendSink::new(256, 64);
        let drawn = draw_text_aa(&mut sink, 3, 5, "Hello, World!", 1, face);
        assert_eq!(drawn, text_width_aa("Hello, World!", face));
        assert!(drawn > 0);
        assert!(!sink.is_empty());
        assert_eq!(sink.oob_calls, 0);
        // No trailing trim: a trailing space still counts its advance.
        assert!(text_width_aa("A ", face) > text_width_aa("A", face));
        assert_eq!(text_width_aa("", face), 0);
    }

    #[test]
    fn aa_mono_advance_is_uniform_per_char() {
        for size in [13, 16] {
            let face = FontFace::new(Weight::Mono, size);
            assert_eq!(
                text_width_aa("iii", face),
                text_width_aa("WWW", face),
                "mono size {size}: advance must not depend on the glyph"
            );
            assert_eq!(text_width_aa("i", face), text_width_aa("W", face));
            assert_eq!(text_width_aa("iii", face), 3 * text_width_aa("i", face));
        }
    }

    #[test]
    fn aa_semibold_a_pixel_count_at_least_regular() {
        let mut regular = TestBlendSink::new(64, 64);
        draw_text_aa(
            &mut regular,
            0,
            0,
            "A",
            1,
            FontFace::new(Weight::Regular, 16),
        );
        let mut semibold = TestBlendSink::new(64, 64);
        draw_text_aa(
            &mut semibold,
            0,
            0,
            "A",
            1,
            FontFace::new(Weight::Semibold, 16),
        );
        assert!(!regular.is_empty() && !semibold.is_empty());
        assert!(
            semibold.len >= regular.len,
            "semibold 'A' ({} px) must have >= regular 'A' ({} px)",
            semibold.len,
            regular.len
        );
    }

    #[test]
    fn aa_unknown_char_draws_nothing_extra_like_space() {
        let face = FontFace::new(Weight::Regular, 16);
        let mut unknown = TestBlendSink::new(64, 64);
        let w_unknown = draw_text_aa(&mut unknown, 0, 0, "\u{3A9}", 1, face);
        let mut space = TestBlendSink::new(64, 64);
        let w_space = draw_text_aa(&mut space, 0, 0, " ", 1, face);
        assert!(unknown.is_empty(), "unknown char must paint nothing");
        assert!(space.is_empty());
        assert_eq!(w_unknown, w_space);
        assert_eq!(w_unknown, text_width_aa("\u{3A9}", face));

        // Embedded between letters it behaves exactly like a space.
        let mut a_omega_a = TestBlendSink::new(128, 64);
        let w1 = draw_text_aa(&mut a_omega_a, 0, 0, "A\u{3A9}A", 1, face);
        let mut a_space_a = TestBlendSink::new(128, 64);
        let w2 = draw_text_aa(&mut a_space_a, 0, 0, "A A", 1, face);
        assert_eq!(w1, w2);
        assert_eq!(a_omega_a.len, a_space_a.len);
        assert_eq!(
            &a_omega_a.pixels[..a_omega_a.len],
            &a_space_a.pixels[..a_space_a.len]
        );
    }

    #[test]
    fn aa_line_height_positive_and_at_least_size_minus_2_for_16() {
        for weight in [Weight::Regular, Weight::Semibold, Weight::Mono] {
            let face = FontFace::new(weight, 16);
            let line = line_height_aa(face);
            assert!(line > 0, "{weight:?} 16 line height must be positive");
            assert!(
                line >= 16 - 2,
                "{weight:?} 16 line height {line} must be >= size-2"
            );
        }
    }

    #[test]
    fn aa_size_fallback_uses_nearest_atlas_without_panic() {
        // Size 15 has no Regular atlas: must resolve to 14 or 16.
        let f15 = FontFace::new(Weight::Regular, 15);
        let w15 = text_width_aa("A", f15);
        assert!(
            w15 == text_width_aa("A", FontFace::new(Weight::Regular, 14))
                || w15 == text_width_aa("A", FontFace::new(Weight::Regular, 16)),
            "size 15 width {w15} must come from the 14 or 16 atlas"
        );
        let h15 = line_height_aa(f15);
        assert!(
            h15 == line_height_aa(FontFace::new(Weight::Regular, 14))
                || h15 == line_height_aa(FontFace::new(Weight::Regular, 16))
        );
        let mut sink = TestBlendSink::new(64, 64);
        assert_eq!(draw_text_aa(&mut sink, 0, 0, "A", 1, f15), w15);
        assert!(!sink.is_empty());

        // Out-of-range positive sizes clamp to the closest available size.
        assert_eq!(
            text_width_aa("A", FontFace::new(Weight::Regular, 1000)),
            text_width_aa("A", FontFace::new(Weight::Regular, 24))
        );
        assert_eq!(
            text_width_aa("A", FontFace::new(Weight::Regular, 1)),
            text_width_aa("A", FontFace::new(Weight::Regular, 12))
        );
        assert_eq!(
            text_width_aa("A", FontFace::new(Weight::Mono, 1000)),
            text_width_aa("A", FontFace::new(Weight::Mono, 16))
        );
    }

    #[test]
    fn aa_size_zero_or_negative_draws_nothing() {
        for size in [0, -1, -16] {
            let face = FontFace::new(Weight::Regular, size);
            let mut sink = TestBlendSink::new(64, 64);
            assert_eq!(draw_text_aa(&mut sink, 0, 0, "ABC", 1, face), 0);
            assert!(sink.is_empty(), "size {size} must draw nothing");
            assert_eq!(text_width_aa("ABC", face), 0);
            assert_eq!(line_height_aa(face), 0);
        }
    }

    #[test]
    fn aa_negative_origin_clipping_no_panic() {
        let face = FontFace::new(Weight::Regular, 16);
        let mut sink = TestBlendSink::new(64, 64);
        let w = draw_text_aa(&mut sink, -5, -5, "A", 1, face);
        assert_eq!(w, text_width_aa("A", face));
        assert_eq!(
            sink.oob_calls, 0,
            "blend_pixel must only receive in-bounds pixels (bounds clip / in_bounds gate)"
        );
        for &(x, y, _) in &sink.pixels[..sink.len] {
            assert!((0..64).contains(&x) && (0..64).contains(&y));
        }
        assert!(!sink.is_empty(), "visible part of 'A' should still draw");

        // Extreme origin: saturating math, nothing drawn, no panic.
        let mut far = TestBlendSink::new(64, 64);
        assert_eq!(
            draw_text_aa(&mut far, i32::MIN, i32::MIN, "A", 1, face),
            text_width_aa("A", face)
        );
        assert!(far.is_empty());
        assert_eq!(far.oob_calls, 0);
    }

    // -- Bounded fast-path / default-bounds fallback tests ------------------

    /// [`BlendSink`] WITHOUT a `bounds()` override: exercises the default
    /// `(i32::MAX, i32::MAX)` per-pixel `in_bounds` fallback in
    /// [`draw_text_aa`].
    struct TestBlendSinkNoBounds {
        pixels: [(i32, i32, u32); BLEND_CAPACITY],
        len: usize,
        oob_calls: usize,
        width: i32,
        height: i32,
    }

    impl TestBlendSinkNoBounds {
        fn new(width: i32, height: i32) -> Self {
            TestBlendSinkNoBounds {
                pixels: [(0, 0, 0); BLEND_CAPACITY],
                len: 0,
                oob_calls: 0,
                width,
                height,
            }
        }
        fn is_empty(&self) -> bool {
            self.len == 0
        }
    }

    impl BlendSink for TestBlendSinkNoBounds {
        fn blend_pixel(&mut self, x: i32, y: i32, _fg: u32, alpha: u32) {
            if !self.in_bounds(x, y) {
                self.oob_calls += 1;
                return;
            }
            assert!(self.len < BLEND_CAPACITY, "test blend sink overflow");
            self.pixels[self.len] = (x, y, alpha);
            self.len += 1;
        }
        fn in_bounds(&self, x: i32, y: i32) -> bool {
            x >= 0 && x < self.width && y >= 0 && y < self.height
        }
        // Deliberately no bounds() override: default (MAX, MAX) fallback.
    }

    #[test]
    fn aa_bounded_partially_outside_right_edge_clips_at_edge() {
        let face = FontFace::new(Weight::Regular, 16);
        let mut full = TestBlendSink::new(64, 64);
        assert_eq!(
            draw_text_aa(&mut full, 0, 0, "A", 1, face),
            text_width_aa("A", face)
        );
        assert!(!full.is_empty());
        // Cut exactly one column off the right edge of the painted glyph.
        let mut max_x = i32::MIN;
        for &(x, _, _) in &full.pixels[..full.len] {
            if x > max_x {
                max_x = x;
            }
        }
        assert!(max_x > 0);
        let mut narrow = TestBlendSink::new(max_x, 64);
        assert_eq!(
            draw_text_aa(&mut narrow, 0, 0, "A", 1, face),
            text_width_aa("A", face)
        );
        assert_eq!(narrow.oob_calls, 0);
        // Edge count: exactly the fully-drawn pixels with x < max_x survive,
        // in the same row-major order; the max_x column is clipped away.
        let mut expected = 0usize;
        for &(x, y, a) in &full.pixels[..full.len] {
            if x < max_x {
                assert_eq!(narrow.pixels[expected], (x, y, a));
                expected += 1;
            }
        }
        assert_eq!(narrow.len, expected);
        assert!(narrow.len < full.len, "edge column must be clipped off");
        for &(x, _, _) in &narrow.pixels[..narrow.len] {
            assert!(x < max_x, "no pixel may land at/beyond the edge");
        }
    }

    #[test]
    fn aa_bounded_fully_outside_draws_nothing() {
        let face = FontFace::new(Weight::Regular, 16);
        for &(ox, oy) in &[(200, 0), (0, 200), (1000, 1000), (-200, 0), (0, -200)] {
            let mut sink = TestBlendSink::new(64, 64);
            assert_eq!(
                draw_text_aa(&mut sink, ox, oy, "A", 1, face),
                text_width_aa("A", face),
                "advance at ({ox},{oy}) must be unaffected by clipping"
            );
            assert!(
                sink.is_empty(),
                "fully outside at ({ox},{oy}) draws nothing"
            );
            assert_eq!(sink.oob_calls, 0);
        }
        // Zero-size bounds reject every glyph whole, advance unchanged.
        let mut zero = TestBlendSink::new(0, 0);
        assert_eq!(
            draw_text_aa(&mut zero, 0, 0, "A", 1, face),
            text_width_aa("A", face)
        );
        assert!(zero.is_empty());
        assert_eq!(zero.oob_calls, 0);
    }

    #[test]
    fn aa_bounded_negative_origin_clips_without_panic() {
        let face = FontFace::new(Weight::Regular, 16);
        let mut full = TestBlendSink::new(64, 64);
        draw_text_aa(&mut full, 10, 10, "A", 1, face);
        assert!(!full.is_empty());
        // Same glyph shifted by (-14, -13): pixels landing < 0 are clipped
        // by the bounds pre-clip, the rest must match the shifted original.
        let mut clipped = TestBlendSink::new(64, 64);
        assert_eq!(
            draw_text_aa(&mut clipped, -4, -3, "A", 1, face),
            text_width_aa("A", face)
        );
        assert_eq!(clipped.oob_calls, 0);
        assert!(!clipped.is_empty(), "visible part of 'A' should still draw");
        let mut expected = 0usize;
        for &(x, y, a) in &full.pixels[..full.len] {
            let (sx, sy) = (x - 14, y - 13);
            if sx >= 0 && sy >= 0 {
                assert_eq!(clipped.pixels[expected], (sx, sy, a));
                expected += 1;
            }
        }
        assert_eq!(clipped.len, expected);
        for &(x, y, _) in &clipped.pixels[..clipped.len] {
            assert!((0..64).contains(&x) && (0..64).contains(&y));
        }
        // Opposite extreme: saturating clip, nothing drawn, no panic.
        let mut far = TestBlendSink::new(64, 64);
        assert_eq!(
            draw_text_aa(&mut far, i32::MAX, i32::MAX, "A", 1, face),
            text_width_aa("A", face)
        );
        assert!(far.is_empty());
        assert_eq!(far.oob_calls, 0);
    }

    #[test]
    fn aa_default_bounds_sink_still_draws_via_fallback() {
        let face = FontFace::new(Weight::Regular, 16);
        // Negative origin included so the fallback in_bounds gate (not just
        // the bounded pre-clip) is what keeps pixels in range.
        let mut bounded = TestBlendSink::new(128, 64);
        let w_bounded = draw_text_aa(&mut bounded, -3, 2, "Hello", 1, face);
        let mut fallback = TestBlendSinkNoBounds::new(128, 64);
        let w_fallback = draw_text_aa(&mut fallback, -3, 2, "Hello", 1, face);
        assert_eq!(w_fallback, w_bounded);
        assert_eq!(w_fallback, text_width_aa("Hello", face));
        assert!(!fallback.is_empty(), "bounds-less sink must still draw");
        assert_eq!(fallback.oob_calls, 0);
        assert_eq!(fallback.len, bounded.len);
        assert_eq!(
            &fallback.pixels[..fallback.len],
            &bounded.pixels[..bounded.len],
            "fallback path must produce identical pixels to the bounded path"
        );
    }
}
