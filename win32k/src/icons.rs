//! 16×16 monochrome bitmap icon set for shell/explorer chrome.
//!
//! Each icon is one `u16` per row, top row first. Bit 15 is the
//! leftmost pixel (column 0), bit 0 is column 15, so a row literal
//! reads left-to-right as the picture. Draw with bit set = stamped
//! pixel (foreground), bit clear = transparent. Shapes are blocky
//! line-art (1–2 px strokes, rects/octagons for circles) so they
//! stay legible at 16 px when stamped in a single colour.
//!
//! A parallel 32×32 set ([`Icon32`], one `u32` per row, bit 31 =
//! leftmost) serves large explorer/shell icons. Most 32 px glyphs
//! are exact 2× nearest-neighbour renderings of their 16 px
//! counterparts (see `scale2`), so both sizes show the same picture;
//! the calculator and image glyphs are drawn natively at 32 px.
//! [`coverage`] gives a soft edge for 32 px stamps: the kernel
//! blends the foreground colour over the background by
//! `coverage / 255`, so mask pixels are solid, concave edge pixels
//! get a half-strength halo, and everything else is transparent.

/// A 16×16 icon: 16 row bitmasks, bit 15 = leftmost pixel per row.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Icon16(pub [u16; 16]);

impl Icon16 {
    /// Row bitmask for `y` (0 = top). Out-of-range rows read as empty.
    pub const fn pixel(&self, x: u32, y: u32) -> bool {
        if x >= 16 || y >= 16 {
            return false;
        }
        (self.0[y as usize] >> (15 - x)) & 1 == 1
    }
}

/// All rows of `icon`, top row first.
pub fn icon_rows(icon: &Icon16) -> &[u16; 16] {
    &icon.0
}

/// Folder silhouette with a tab notch: the tab occupies rows 0–1 at
/// the left, row 2 has the tab (cols 1–5), a clear notch at col 6,
/// then the body top edge (cols 7–14).
pub const ICON_FOLDER: Icon16 = Icon16([
    0b0111_1000_0000_0000,
    0b0111_1100_0000_0000,
    0b0111_1101_1111_1110,
    0b0111_1111_1111_1110,
    0b0011_1111_1111_1100,
    0b0010_0000_0000_0100,
    0b0010_0011_1100_0100,
    0b0010_0000_0000_0100,
    0b0010_0000_0000_0100,
    0b0010_0000_0000_0100,
    0b0010_0000_0000_0100,
    0b0011_1111_1111_1100,
    0b0001_1111_1111_1000,
    0b0000_0000_0000_0000,
    0b0000_0000_0000_0000,
    0b0000_0000_0000_0000,
]);

/// Text document: page outline with a stepped dog-ear at the top
/// right and horizontal text lines inside.
pub const ICON_FILE_TEXT: Icon16 = Icon16([
    0b0000_0000_0000_0000,
    0b0001_1111_1000_0000,
    0b0001_0000_1100_0000,
    0b0001_0000_0110_0000,
    0b0001_0000_0011_0000,
    0b0001_0000_0001_1000,
    0b0001_0000_0000_1000,
    0b0001_0111_1110_1000,
    0b0001_0000_0000_1000,
    0b0001_0111_1100_1000,
    0b0001_0000_0000_1000,
    0b0001_0111_1110_1000,
    0b0001_0000_0000_1000,
    0b0001_0111_1000_1000,
    0b0001_1111_1111_1000,
    0b0000_0000_0000_0000,
]);

/// Binary document: same page/dog-ear outline, but the interior is
/// staggered 2×2 data blocks instead of text lines.
pub const ICON_FILE_BIN: Icon16 = Icon16([
    0b0000_0000_0000_0000,
    0b0001_1111_1000_0000,
    0b0001_0000_1100_0000,
    0b0001_0000_0110_0000,
    0b0001_0000_0011_0000,
    0b0001_0000_0001_1000,
    0b0001_0000_0000_1000,
    0b0001_0110_0110_1000,
    0b0001_0110_0110_1000,
    0b0001_0001_1000_1000,
    0b0001_0001_1000_1000,
    0b0001_0110_0110_1000,
    0b0001_0110_0110_1000,
    0b0001_0000_0000_1000,
    0b0001_1111_1111_1000,
    0b0000_0000_0000_0000,
]);

/// Generic document: a plain blank page outline, nothing inside.
pub const ICON_FILE_GENERIC: Icon16 = Icon16([
    0b0000_0000_0000_0000,
    0b0000_0000_0000_0000,
    0b0000_1111_1111_0000,
    0b0000_1000_0001_0000,
    0b0000_1000_0001_0000,
    0b0000_1000_0001_0000,
    0b0000_1000_0001_0000,
    0b0000_1000_0001_0000,
    0b0000_1000_0001_0000,
    0b0000_1000_0001_0000,
    0b0000_1000_0001_0000,
    0b0000_1000_0001_0000,
    0b0000_1000_0001_0000,
    0b0000_1111_1111_0000,
    0b0000_0000_0000_0000,
    0b0000_0000_0000_0000,
]);

/// Terminal window: header band, a `>` chevron prompt (col 4→6→4,
/// rows 5–9) and an underscore cursor on row 10.
pub const ICON_TERMINAL: Icon16 = Icon16([
    0b0000_0000_0000_0000,
    0b0000_0000_0000_0000,
    0b0111_1111_1111_1110,
    0b0100_0000_0000_0010,
    0b0111_1111_1111_1110,
    0b0100_1000_0000_0010,
    0b0100_0100_0000_0010,
    0b0100_0010_0000_0010,
    0b0100_0100_0000_0010,
    0b0100_1000_0000_0010,
    0b0100_0000_1111_0010,
    0b0100_0000_0000_0010,
    0b0111_1111_1111_1110,
    0b0000_0000_0000_0000,
    0b0000_0000_0000_0000,
    0b0000_0000_0000_0000,
]);

/// Monitor: screen outline with a glare block, centre stand and base.
pub const ICON_MONITOR: Icon16 = Icon16([
    0b0000_0000_0000_0000,
    0b0000_0000_0000_0000,
    0b0111_1111_1111_1110,
    0b0100_0000_0000_0010,
    0b0101_1000_0000_0010,
    0b0101_1000_0000_0010,
    0b0100_0000_0000_0010,
    0b0100_0000_0000_0010,
    0b0100_0000_0000_0010,
    0b0100_0000_0000_0010,
    0b0100_0000_0000_0010,
    0b0111_1111_1111_1110,
    0b0000_0001_1000_0000,
    0b0000_0001_1000_0000,
    0b0000_1111_1111_0000,
    0b0000_0000_0000_0000,
]);

/// File explorer window: title band with a button block, a sidebar
/// (divider at col 6, item blocks at cols 1–4) and list lines.
pub const ICON_EXPLORER: Icon16 = Icon16([
    0b0000_0000_0000_0000,
    0b0000_0000_0000_0000,
    0b0111_1111_1111_1110,
    0b0100_0000_0011_0010,
    0b0111_1111_1111_1110,
    0b0100_0010_0000_0010,
    0b0111_1010_1111_1010,
    0b0100_0010_0000_0010,
    0b0111_0010_1111_0010,
    0b0100_0010_0000_0010,
    0b0111_1010_1110_0010,
    0b0100_0010_0000_0010,
    0b0100_0010_0000_0010,
    0b0111_1111_1111_1110,
    0b0000_0000_0000_0000,
    0b0000_0000_0000_0000,
]);

/// Notepad: spiral-bound page — binding rings above the top edge,
/// a left margin line and ruled text lines.
pub const ICON_NOTEPAD: Icon16 = Icon16([
    0b0000_1001_0010_0100,
    0b0001_1111_1111_1100,
    0b0001_0000_0000_0100,
    0b0001_0100_0000_0100,
    0b0001_0100_0000_0100,
    0b0001_0111_1111_0100,
    0b0001_0100_0000_0100,
    0b0001_0111_1111_0100,
    0b0001_0100_0000_0100,
    0b0001_0111_1111_0100,
    0b0001_0100_0000_0100,
    0b0001_0111_1100_0100,
    0b0001_0100_0000_0100,
    0b0001_0100_0000_0100,
    0b0001_1111_1111_1100,
    0b0000_0000_0000_0000,
]);

/// Settings gear: paired teeth top/bottom, side teeth left/right,
/// octagonal ring around a square centre hole (cols 6–9, rows 6–9).
pub const ICON_GEAR: Icon16 = Icon16([
    0b0000_0110_0110_0000,
    0b0000_0110_0110_0000,
    0b0001_1111_1111_1000,
    0b0011_1111_1111_1100,
    0b0111_1111_1111_1110,
    0b0111_1100_0011_1110,
    0b0001_1100_0011_1000,
    0b0001_1100_0011_1000,
    0b0001_1100_0011_1000,
    0b0001_1100_0011_1000,
    0b0111_1111_1111_1110,
    0b0111_1111_1111_1110,
    0b0011_1111_1111_1100,
    0b0001_1111_1111_1000,
    0b0000_0110_0110_0000,
    0b0000_0110_0110_0000,
]);

/// Power symbol: broken ring with a gap at top-centre (row 0 is
/// entirely clear, centre cols 7–8 included) and a vertical stem
/// (cols 7–8) descending from row 1 into the ring.
pub const ICON_POWER: Icon16 = Icon16([
    0b0000_0000_0000_0000,
    0b0000_0001_1000_0000,
    0b0000_0001_1000_0000,
    0b0000_0111_1110_0000,
    0b0001_1001_1001_1000,
    0b0011_0001_1000_1100,
    0b0110_0000_0000_0110,
    0b0100_0000_0000_0010,
    0b0100_0000_0000_0010,
    0b0100_0000_0000_0010,
    0b0110_0000_0000_0110,
    0b0011_0000_0000_1100,
    0b0001_1000_0001_1000,
    0b0000_1111_1111_0000,
    0b0000_0011_1100_0000,
    0b0000_0000_0000_0000,
]);

/// Wi-Fi: three concentric arc bands over a centre dot (cols 7–8,
/// rows 11–12).
pub const ICON_WIFI: Icon16 = Icon16([
    0b0000_0000_0000_0000,
    0b0000_0000_0000_0000,
    0b0000_1111_1111_0000,
    0b0001_1000_0001_1000,
    0b0011_0000_0000_1100,
    0b0110_0111_1110_0110,
    0b0000_1100_0011_0000,
    0b0001_1000_0001_1000,
    0b0001_1011_1101_1000,
    0b0000_0100_0010_0000,
    0b0000_1100_0011_0000,
    0b0000_0001_1000_0000,
    0b0000_0001_1000_0000,
    0b0000_0000_0000_0000,
    0b0000_0000_0000_0000,
    0b0000_0000_0000_0000,
]);

/// Floppy disk: body outline, shutter window (rows 4–7, hollow
/// interior) and label rectangle (rows 9–12, hollow interior).
pub const ICON_DISK: Icon16 = Icon16([
    0b0000_0000_0000_0000,
    0b0000_0000_0000_0000,
    0b0011_1111_1111_1100,
    0b0010_0000_0000_0100,
    0b0010_0111_1110_0100,
    0b0010_0100_0010_0100,
    0b0010_0100_0010_0100,
    0b0010_0111_1110_0100,
    0b0010_0000_0000_0100,
    0b0010_1111_1111_0100,
    0b0010_1000_0001_0100,
    0b0010_1000_0001_0100,
    0b0010_1111_1111_0100,
    0b0011_1111_1111_1100,
    0b0000_0000_0000_0000,
    0b0000_0000_0000_0000,
]);

/// Start-button glyph: four solid panes (2–6 / 9–13 × 2–6 / 9–13)
/// separated by a clear cross (cols 7–8, rows 7–8).
pub const ICON_STAR: Icon16 = Icon16([
    0b0000_0000_0000_0000,
    0b0000_0000_0000_0000,
    0b0011_1110_0111_1100,
    0b0011_1110_0111_1100,
    0b0011_1110_0111_1100,
    0b0011_1110_0111_1100,
    0b0011_1110_0111_1100,
    0b0000_0000_0000_0000,
    0b0000_0000_0000_0000,
    0b0011_1110_0111_1100,
    0b0011_1110_0111_1100,
    0b0011_1110_0111_1100,
    0b0011_1110_0111_1100,
    0b0011_1110_0111_1100,
    0b0000_0000_0000_0000,
    0b0000_0000_0000_0000,
]);

/// Magnifier: circular lens outline (cols 1–10, rows 1–9) with a
/// thick diagonal handle running to the bottom-right corner.
pub const ICON_SEARCH: Icon16 = Icon16([
    0b0000_0000_0000_0000,
    0b0000_1111_0000_0000,
    0b0011_0000_1100_0000,
    0b0110_0000_0110_0000,
    0b0100_0000_0010_0000,
    0b0100_0000_0010_0000,
    0b0100_0000_0010_0000,
    0b0110_0000_0110_0000,
    0b0011_0000_1100_0000,
    0b0000_1111_0110_0000,
    0b0000_0000_0011_0000,
    0b0000_0000_0001_1000,
    0b0000_0000_0000_1100,
    0b0000_0000_0000_0110,
    0b0000_0000_0000_0000,
    0b0000_0000_0000_0000,
]);

/// A 32×32 icon: 32 row bitmasks, bit 31 = leftmost pixel per row
/// (bit 0 = column 31), top row first — the 32 px analogue of
/// [`Icon16`]. Bit set = stamped pixel (foreground), bit clear =
/// transparent; see [`coverage`] for the soft-edge blend value.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Icon32(pub [u32; 32]);

impl Icon32 {
    /// Row bitmask pixel for `y` (0 = top). Out-of-range reads false.
    pub const fn pixel(&self, x: u32, y: u32) -> bool {
        if x >= 32 || y >= 32 {
            return false;
        }
        (self.0[y as usize] >> (31 - x)) & 1 == 1
    }
}

/// Per-pixel coverage of `icon` at `(x, y)`, for blending the
/// foreground over the background by `coverage / 255`:
///
/// - 255 if the mask pixel itself is set (solid foreground);
/// - 128 if it is clear but at least two of its four orthogonal
///   neighbours are set — a half-strength halo on concave corners
///   and notches, which softens the 2× block edges of the 32 px set;
/// - 0 otherwise (transparent).
///
/// Out-of-bounds coordinates return 0, and out-of-bounds neighbours
/// count as unset (so a lone pixel at a corner does not halo).
pub const fn coverage(icon: &Icon32, x: u32, y: u32) -> u8 {
    if x >= 32 || y >= 32 {
        return 0;
    }
    if icon.pixel(x, y) {
        return 255;
    }
    let mut set_neighbours = 0u32;
    if x > 0 && icon.pixel(x - 1, y) {
        set_neighbours += 1;
    }
    if x < 31 && icon.pixel(x + 1, y) {
        set_neighbours += 1;
    }
    if y > 0 && icon.pixel(x, y - 1) {
        set_neighbours += 1;
    }
    if y < 31 && icon.pixel(x, y + 1) {
        set_neighbours += 1;
    }
    if set_neighbours >= 2 {
        128
    } else {
        0
    }
}

/// Exact 2× nearest-neighbour rendering of a 16 px icon: each
/// source pixel becomes a 2×2 block and each row is duplicated.
/// Keeps every `ICON32_*` glyph identical in shape to its 16 px
/// counterpart at both sizes.
const fn scale2(icon: &Icon16) -> Icon32 {
    let mut rows = [0u32; 32];
    let mut y = 0usize;
    while y < 16 {
        let src = icon.0[y];
        let mut dst = 0u32;
        let mut x = 0usize;
        while x < 16 {
            if (src >> (15 - x)) & 1 == 1 {
                // Source column `x` maps to columns `2x, 2x+1`
                // (bits 31-2x and 30-2x).
                dst |= 0b11u32 << (30 - 2 * x);
            }
            x += 1;
        }
        rows[2 * y] = dst;
        rows[2 * y + 1] = dst;
        y += 1;
    }
    Icon32(rows)
}

/// Folder silhouette with tab notch, 2× of [`ICON_FOLDER`]: tab at
/// cols 2–9 (rows 0–1), notch row at rows 4–5 with cols 12–13
/// clear between the tab (cols 2–11) and the body edge (cols 14–29).
pub const ICON32_FOLDER: Icon32 = scale2(&ICON_FOLDER);

/// Text document with dog-ear and text lines, 2× of [`ICON_FILE_TEXT`].
pub const ICON32_FILE_TEXT: Icon32 = scale2(&ICON_FILE_TEXT);

/// Binary document with dog-ear and data blocks, 2× of [`ICON_FILE_BIN`].
pub const ICON32_FILE_BIN: Icon32 = scale2(&ICON_FILE_BIN);

/// Blank generic document page, 2× of [`ICON_FILE_GENERIC`].
pub const ICON32_FILE_GENERIC: Icon32 = scale2(&ICON_FILE_GENERIC);

/// Terminal window with `>` prompt and cursor, 2× of [`ICON_TERMINAL`].
pub const ICON32_TERMINAL: Icon32 = scale2(&ICON_TERMINAL);

/// Monitor with stand and base, 2× of [`ICON_MONITOR`].
pub const ICON32_MONITOR: Icon32 = scale2(&ICON_MONITOR);

/// Explorer window with sidebar, 2× of [`ICON_EXPLORER`].
pub const ICON32_EXPLORER: Icon32 = scale2(&ICON_EXPLORER);

/// Spiral-bound notepad with ruled lines, 2× of [`ICON_NOTEPAD`].
pub const ICON32_NOTEPAD: Icon32 = scale2(&ICON_NOTEPAD);

/// Calculator, drawn natively at 32 px: body outline (cols 6–25,
/// rows 2–29), display window (cols 10–21, rows 5–9) holding three
/// digit blocks (cols 12–13, 15–16, 18–19, rows 6–8), and a 3×4
/// grid of solid keys (cols 8–11 / 14–17 / 20–23, rows 12–14,
/// 16–18, 20–22, 24–26) separated by 1–2 px gaps.
pub const ICON32_CALCULATOR: Icon32 = Icon32([
    0b0000_0000_0000_0000_0000_0000_0000_0000,
    0b0000_0000_0000_0000_0000_0000_0000_0000,
    0b0000_0011_1111_1111_1111_1111_1100_0000,
    0b0000_0010_0000_0000_0000_0000_0100_0000,
    0b0000_0010_0000_0000_0000_0000_0100_0000,
    0b0000_0010_0011_1111_1111_1100_0100_0000,
    0b0000_0010_0010_1101_1011_0100_0100_0000,
    0b0000_0010_0010_1101_1011_0100_0100_0000,
    0b0000_0010_0010_1101_1011_0100_0100_0000,
    0b0000_0010_0011_1111_1111_1100_0100_0000,
    0b0000_0010_0000_0000_0000_0000_0100_0000,
    0b0000_0010_0000_0000_0000_0000_0100_0000,
    0b0000_0010_1111_0011_1100_1111_0100_0000,
    0b0000_0010_1111_0011_1100_1111_0100_0000,
    0b0000_0010_1111_0011_1100_1111_0100_0000,
    0b0000_0010_0000_0000_0000_0000_0100_0000,
    0b0000_0010_1111_0011_1100_1111_0100_0000,
    0b0000_0010_1111_0011_1100_1111_0100_0000,
    0b0000_0010_1111_0011_1100_1111_0100_0000,
    0b0000_0010_0000_0000_0000_0000_0100_0000,
    0b0000_0010_1111_0011_1100_1111_0100_0000,
    0b0000_0010_1111_0011_1100_1111_0100_0000,
    0b0000_0010_1111_0011_1100_1111_0100_0000,
    0b0000_0010_0000_0000_0000_0000_0100_0000,
    0b0000_0010_1111_0011_1100_1111_0100_0000,
    0b0000_0010_1111_0011_1100_1111_0100_0000,
    0b0000_0010_1111_0011_1100_1111_0100_0000,
    0b0000_0010_0000_0000_0000_0000_0100_0000,
    0b0000_0010_0000_0000_0000_0000_0100_0000,
    0b0000_0011_1111_1111_1111_1111_1100_0000,
    0b0000_0000_0000_0000_0000_0000_0000_0000,
    0b0000_0000_0000_0000_0000_0000_0000_0000,
]);

/// Settings gear, 2× of [`ICON_GEAR`] (the 16 px gear set).
pub const ICON32_SETTINGS: Icon32 = scale2(&ICON_GEAR);

/// Power symbol with top-centre gap, 2× of [`ICON_POWER`]: row 0
/// (and row 1) are entirely clear, centre cols 15–16 included; the
/// stem (cols 14–17) starts at row 2.
pub const ICON32_POWER: Icon32 = scale2(&ICON_POWER);

/// Wi-Fi arcs over a centre dot, 2× of [`ICON_WIFI`].
pub const ICON32_WIFI: Icon32 = scale2(&ICON_WIFI);

/// Floppy disk with shutter and label, 2× of [`ICON_DISK`].
pub const ICON32_DISK: Icon32 = scale2(&ICON_DISK);

/// Magnifier with a diagonal handle in the bottom-right quadrant,
/// 2× of [`ICON_SEARCH`].
pub const ICON32_SEARCH: Icon32 = scale2(&ICON_SEARCH);

/// Picture/photo, drawn natively at 32 px: 2 px frame (cols 4–27,
/// rows 5–26), a filled sun disc (cols 17–23, rows 8–14) top-right,
/// and a filled mountain silhouette along the bottom with peaks at
/// (9, 15) and cols 20–21 row 17, a valley floor at rows 20+ and
/// the right foot reaching (25, 21).
pub const ICON32_IMAGE: Icon32 = Icon32([
    0b0000_0000_0000_0000_0000_0000_0000_0000,
    0b0000_0000_0000_0000_0000_0000_0000_0000,
    0b0000_0000_0000_0000_0000_0000_0000_0000,
    0b0000_0000_0000_0000_0000_0000_0000_0000,
    0b0000_0000_0000_0000_0000_0000_0000_0000,
    0b0000_1111_1111_1111_1111_1111_1111_0000,
    0b0000_1111_1111_1111_1111_1111_1111_0000,
    0b0000_1100_0000_0000_0000_0000_0011_0000,
    0b0000_1100_0000_0000_0001_1100_0011_0000,
    0b0000_1100_0000_0000_0011_1110_0011_0000,
    0b0000_1100_0000_0000_0111_1111_0011_0000,
    0b0000_1100_0000_0000_0111_1111_0011_0000,
    0b0000_1100_0000_0000_0111_1111_0011_0000,
    0b0000_1100_0000_0000_0011_1110_0011_0000,
    0b0000_1100_0000_0000_0001_1100_0011_0000,
    0b0000_1100_0100_0000_0000_0000_0011_0000,
    0b0000_1100_1110_0000_0000_0000_0011_0000,
    0b0000_1101_1111_0000_0001_1100_0011_0000,
    0b0000_1101_1111_1000_0011_1110_0011_0000,
    0b0000_1111_1111_1100_0111_1111_0011_0000,
    0b0000_1111_1111_1111_1111_1111_1000_1100,
    0b0000_1111_1111_1111_1111_1111_1111_0000,
    0b0000_1111_1111_1111_1111_1111_1111_0000,
    0b0000_1111_1111_1111_1111_1111_1111_0000,
    0b0000_1111_1111_1111_1111_1111_1111_0000,
    0b0000_1111_1111_1111_1111_1111_1111_0000,
    0b0000_1111_1111_1111_1111_1111_1111_0000,
    0b0000_0000_0000_0000_0000_0000_0000_0000,
    0b0000_0000_0000_0000_0000_0000_0000_0000,
    0b0000_0000_0000_0000_0000_0000_0000_0000,
    0b0000_0000_0000_0000_0000_0000_0000_0000,
    0b0000_0000_0000_0000_0000_0000_0000_0000,
]);

#[cfg(test)]
mod tests {
    use super::*;

    const ALL: [(&str, &Icon16); 14] = [
        ("folder", &ICON_FOLDER),
        ("file_text", &ICON_FILE_TEXT),
        ("file_bin", &ICON_FILE_BIN),
        ("file_generic", &ICON_FILE_GENERIC),
        ("terminal", &ICON_TERMINAL),
        ("monitor", &ICON_MONITOR),
        ("explorer", &ICON_EXPLORER),
        ("notepad", &ICON_NOTEPAD),
        ("gear", &ICON_GEAR),
        ("power", &ICON_POWER),
        ("wifi", &ICON_WIFI),
        ("disk", &ICON_DISK),
        ("star", &ICON_STAR),
        ("search", &ICON_SEARCH),
    ];

    #[test]
    fn all_icons_have_16_rows_and_are_non_empty() {
        for (name, icon) in ALL {
            assert_eq!(icon_rows(icon).len(), 16, "{name}: row count");
            assert_eq!(icon.0.len(), 16, "{name}: backing array length");
            assert!(
                icon.0.iter().any(|&row| row != 0),
                "{name}: at least one row must be non-zero"
            );
        }
    }

    #[test]
    fn folder_has_tab_notch_row_pattern() {
        // Tab-only rows at the top-left.
        assert_eq!(ICON_FOLDER.0[0], 0b0111_1000_0000_0000);
        assert!(ICON_FOLDER.pixel(1, 0) && ICON_FOLDER.pixel(4, 0));
        assert!(!ICON_FOLDER.pixel(5, 0) && !ICON_FOLDER.pixel(6, 0));
        // Row 2 is the notch row: tab cols 1–5, clear col 6, body
        // top edge cols 7–14, clear col 15.
        assert_eq!(ICON_FOLDER.0[2], 0b0111_1101_1111_1110);
        assert!(ICON_FOLDER.pixel(5, 2));
        assert!(!ICON_FOLDER.pixel(6, 2), "notch column must be clear");
        assert!(ICON_FOLDER.pixel(7, 2) && ICON_FOLDER.pixel(14, 2));
        assert!(!ICON_FOLDER.pixel(15, 2));
    }

    #[test]
    fn power_has_gap_at_top_centre_row0() {
        // Row 0 is entirely clear, centre cols 7–8 (bits 8 and 7) too.
        assert_eq!(ICON_POWER.0[0], 0);
        assert_eq!(ICON_POWER.0[0] & 0b0000_0001_1000_0000, 0);
        assert!(!ICON_POWER.pixel(7, 0) && !ICON_POWER.pixel(8, 0));
        // The stem starts one row down at the centre.
        assert!(ICON_POWER.pixel(7, 1) && ICON_POWER.pixel(8, 1));
        assert!(ICON_POWER.pixel(7, 4) && ICON_POWER.pixel(8, 4));
    }

    #[test]
    fn search_handle_runs_diagonally_in_bottom_right() {
        // Handle pixels step one column right per row, all inside
        // the bottom-right quadrant (x >= 8, y >= 8).
        for (x, y) in [(9u32, 9u32), (10, 10), (11, 11), (12, 12), (13, 13)] {
            assert!(x >= 8 && y >= 8);
            assert!(ICON_SEARCH.pixel(x, y), "handle pixel ({x},{y})");
        }
        // Handle is two pixels thick across the diagonal.
        assert!(ICON_SEARCH.pixel(10, 9) && ICON_SEARCH.pixel(11, 10));
        assert!(ICON_SEARCH.pixel(13, 12) && ICON_SEARCH.pixel(14, 13));
        // Lens outline: top edge set, interior hollow.
        assert!(ICON_SEARCH.pixel(5, 1));
        assert!(!ICON_SEARCH.pixel(5, 5));
    }

    #[test]
    fn star_is_four_panes_with_clear_cross() {
        for y in 0..16u32 {
            assert!(!ICON_STAR.pixel(7, y), "vertical gap col 7, row {y}");
            assert!(!ICON_STAR.pixel(8, y), "vertical gap col 8, row {y}");
        }
        assert_eq!(ICON_STAR.0[7], 0);
        assert_eq!(ICON_STAR.0[8], 0);
        assert!(ICON_STAR.pixel(4, 4), "top-left pane");
        assert!(ICON_STAR.pixel(11, 4), "top-right pane");
        assert!(ICON_STAR.pixel(4, 11), "bottom-left pane");
        assert!(ICON_STAR.pixel(11, 11), "bottom-right pane");
    }

    #[test]
    fn gear_has_centre_hole_and_teeth() {
        assert!(!ICON_GEAR.pixel(7, 7) && !ICON_GEAR.pixel(8, 7));
        assert!(!ICON_GEAR.pixel(7, 8) && !ICON_GEAR.pixel(8, 8));
        // Paired top teeth with a centre gap, mirrored bottom teeth.
        assert!(ICON_GEAR.pixel(5, 0) && ICON_GEAR.pixel(10, 0));
        assert!(!ICON_GEAR.pixel(7, 0) && !ICON_GEAR.pixel(8, 0));
        assert!(ICON_GEAR.pixel(5, 15) && ICON_GEAR.pixel(10, 15));
        // Side teeth protrude beyond the ring body.
        assert!(ICON_GEAR.pixel(1, 5) && ICON_GEAR.pixel(14, 5));
        assert!(!ICON_GEAR.pixel(1, 7) && !ICON_GEAR.pixel(14, 7));
    }

    #[test]
    fn file_variants_are_distinguishable() {
        // Text: row 7 is one long line, cols 5–10 all set.
        for x in 5..=10u32 {
            assert!(ICON_FILE_TEXT.pixel(x, 7), "text line col {x}");
        }
        // Binary: row 7 is two 2-wide blocks with a gap at cols 7–8.
        assert!(ICON_FILE_BIN.pixel(5, 7) && ICON_FILE_BIN.pixel(6, 7));
        assert!(!ICON_FILE_BIN.pixel(7, 7) && !ICON_FILE_BIN.pixel(8, 7));
        assert!(ICON_FILE_BIN.pixel(9, 7) && ICON_FILE_BIN.pixel(10, 7));
        // Generic: blank interior, page walls present.
        assert!(!ICON_FILE_GENERIC.pixel(7, 7));
        assert!(ICON_FILE_GENERIC.pixel(4, 7) && ICON_FILE_GENERIC.pixel(11, 7));
    }

    #[test]
    fn terminal_has_prompt_chevron_and_cursor() {
        assert!(ICON_TERMINAL.pixel(4, 5));
        assert!(ICON_TERMINAL.pixel(5, 6));
        assert!(ICON_TERMINAL.pixel(6, 7));
        assert!(ICON_TERMINAL.pixel(5, 8));
        assert!(ICON_TERMINAL.pixel(4, 9));
        // Underscore cursor on row 10, cols 8–11.
        for x in 8..=11u32 {
            assert!(ICON_TERMINAL.pixel(x, 10), "cursor col {x}");
        }
        // Header band separates rows 2–4 from the prompt area.
        assert_eq!(ICON_TERMINAL.0[4], ICON_TERMINAL.0[2]);
    }

    #[test]
    fn wifi_has_centre_dot_and_arc_bands() {
        assert!(ICON_WIFI.pixel(7, 11) && ICON_WIFI.pixel(8, 11));
        assert!(ICON_WIFI.pixel(7, 12) && ICON_WIFI.pixel(8, 12));
        // Outer arc top and its stepped sides.
        assert!(ICON_WIFI.pixel(7, 2));
        assert!(ICON_WIFI.pixel(3, 3) && ICON_WIFI.pixel(12, 3));
        assert!(ICON_WIFI.pixel(1, 5) && ICON_WIFI.pixel(14, 5));
        // Gap row between the outer and middle arc tops.
        assert!(!ICON_WIFI.pixel(7, 4));
    }

    #[test]
    fn disk_has_shutter_and_label() {
        // Shutter: solid top/bottom edges, hollow centre.
        assert!(ICON_DISK.pixel(7, 4) && ICON_DISK.pixel(7, 7));
        assert!(!ICON_DISK.pixel(7, 5) && !ICON_DISK.pixel(8, 6));
        // Label: solid top/bottom edges, hollow centre.
        assert!(ICON_DISK.pixel(7, 9) && ICON_DISK.pixel(7, 12));
        assert!(!ICON_DISK.pixel(7, 10) && !ICON_DISK.pixel(8, 11));
    }

    #[test]
    fn monitor_and_explorer_and_notepad_shapes() {
        // Monitor: stand and base below the screen bottom (row 11).
        assert!(ICON_MONITOR.pixel(7, 12) && ICON_MONITOR.pixel(8, 13));
        assert!(ICON_MONITOR.pixel(4, 14) && ICON_MONITOR.pixel(11, 14));
        assert!(!ICON_MONITOR.pixel(7, 15));
        // Explorer: sidebar divider at col 6, list area clear of it.
        assert!(ICON_EXPLORER.pixel(6, 8));
        assert!(ICON_EXPLORER.pixel(9, 8));
        assert!(ICON_EXPLORER.pixel(6, 6));
        assert!(ICON_EXPLORER.pixel(2, 6), "sidebar item block");
        // Notepad: spiral rings on row 0 and ruled lines inside.
        assert!(ICON_NOTEPAD.pixel(4, 0) && ICON_NOTEPAD.pixel(13, 0));
        assert!(ICON_NOTEPAD.pixel(8, 5) && ICON_NOTEPAD.pixel(8, 9));
        assert!(!ICON_NOTEPAD.pixel(8, 6), "ruled lines have gaps");
    }

    const ALL32: [(&str, &Icon32); 15] = [
        ("folder", &ICON32_FOLDER),
        ("file_text", &ICON32_FILE_TEXT),
        ("file_bin", &ICON32_FILE_BIN),
        ("file_generic", &ICON32_FILE_GENERIC),
        ("terminal", &ICON32_TERMINAL),
        ("monitor", &ICON32_MONITOR),
        ("explorer", &ICON32_EXPLORER),
        ("notepad", &ICON32_NOTEPAD),
        ("calculator", &ICON32_CALCULATOR),
        ("settings", &ICON32_SETTINGS),
        ("power", &ICON32_POWER),
        ("wifi", &ICON32_WIFI),
        ("disk", &ICON32_DISK),
        ("search", &ICON32_SEARCH),
        ("image", &ICON32_IMAGE),
    ];

    #[test]
    fn all32_icons_have_32_rows_and_are_non_empty() {
        for (name, icon) in ALL32 {
            assert_eq!(icon.0.len(), 32, "{name}: row count");
            assert!(
                icon.0.iter().any(|&row| row != 0),
                "{name}: at least one row must be non-zero"
            );
        }
    }

    #[test]
    fn folder32_has_tab_notch() {
        // Tab-only top rows: cols 2–9 set, cols 0–1 and 10+ clear.
        assert_eq!(
            ICON32_FOLDER.0[0],
            0b0011_1111_1100_0000_0000_0000_0000_0000
        );
        assert!(ICON32_FOLDER.pixel(2, 0) && ICON32_FOLDER.pixel(9, 0));
        assert!(!ICON32_FOLDER.pixel(1, 0) && !ICON32_FOLDER.pixel(10, 0));
        // Notch rows 4–5: tab cols 2–11, clear notch cols 12–13,
        // body top edge cols 14–29.
        assert_eq!(
            ICON32_FOLDER.0[4],
            0b0011_1111_1111_0011_1111_1111_1111_1100
        );
        assert!(ICON32_FOLDER.pixel(11, 4));
        assert!(!ICON32_FOLDER.pixel(12, 4), "notch must be clear");
        assert!(!ICON32_FOLDER.pixel(13, 4), "notch must be clear");
        assert!(ICON32_FOLDER.pixel(14, 4) && ICON32_FOLDER.pixel(29, 4));
        assert!(!ICON32_FOLDER.pixel(30, 4));
    }

    #[test]
    fn power32_has_gap_at_top_centre_row0() {
        // Row 0 is entirely clear; centre cols 15–16 (bits 16, 15)
        // are clear in the mask too — the power gap.
        assert_eq!(ICON32_POWER.0[0], 0);
        assert_eq!(
            ICON32_POWER.0[0] & 0b0000_0000_0000_0011_0000_0000_0000_0000,
            0
        );
        assert!(!ICON32_POWER.pixel(15, 0) && !ICON32_POWER.pixel(16, 0));
        assert!(!ICON32_POWER.pixel(15, 1) && !ICON32_POWER.pixel(16, 1));
        // The stem (cols 14–17) starts at row 2.
        assert!(ICON32_POWER.pixel(15, 2) && ICON32_POWER.pixel(16, 2));
        assert!(ICON32_POWER.pixel(14, 3) && ICON32_POWER.pixel(17, 3));
    }

    #[test]
    fn search32_handle_runs_diagonally_in_bottom_right() {
        // Handle blocks step (+2, +2) per source pixel, all inside
        // the bottom-right quadrant (x >= 16, y >= 16).
        for (x, y) in [(18u32, 18u32), (20, 20), (22, 22), (24, 24), (26, 26)] {
            assert!(x >= 16 && y >= 16);
            assert!(ICON32_SEARCH.pixel(x, y), "handle pixel ({x},{y})");
        }
        // Handle tip reaches cols 28–29, rows 26–27.
        assert!(ICON32_SEARCH.pixel(28, 26) && ICON32_SEARCH.pixel(29, 27));
        // Lens outline: interior stays hollow.
        assert!(ICON32_SEARCH.pixel(2, 10), "lens left edge");
        assert!(!ICON32_SEARCH.pixel(10, 10) && !ICON32_SEARCH.pixel(11, 11));
    }

    #[test]
    fn coverage_interior_halo_empty_and_bounds() {
        // Interior/mask pixel: solid 255.
        assert!(ICON32_FOLDER.pixel(4, 1));
        assert_eq!(coverage(&ICON32_FOLDER, 4, 1), 255);
        assert_eq!(coverage(&ICON32_CALCULATOR, 9, 13), 255, "key centre");
        // Concave notch corners of the folder: clear pixels with
        // exactly two set neighbours (tab/body on two sides) halo
        // at 128.
        assert!(!ICON32_FOLDER.pixel(12, 5));
        assert_eq!(coverage(&ICON32_FOLDER, 12, 5), 128);
        assert_eq!(coverage(&ICON32_FOLDER, 13, 5), 128);
        // A clear pixel touching the mask on only one side (just
        // left of the tab) gets no halo.
        assert_eq!(coverage(&ICON32_FOLDER, 1, 0), 0);
        // Far empty area: 0.
        assert_eq!(coverage(&ICON32_FOLDER, 0, 31), 0);
        assert_eq!(coverage(&ICON32_FOLDER, 31, 31), 0);
        assert_eq!(coverage(&ICON32_IMAGE, 31, 0), 0);
        // Out of bounds: 0, never a panic or wraparound read.
        assert_eq!(coverage(&ICON32_FOLDER, 32, 0), 0);
        assert_eq!(coverage(&ICON32_FOLDER, 0, 32), 0);
        assert_eq!(coverage(&ICON32_FOLDER, u32::MAX, u32::MAX), 0);
    }

    #[test]
    fn calculator32_and_image32_shapes() {
        // Calculator body corners and display window.
        assert!(ICON32_CALCULATOR.pixel(6, 2) && ICON32_CALCULATOR.pixel(25, 29));
        assert!(ICON32_CALCULATOR.pixel(14, 5), "display top edge");
        assert!(!ICON32_CALCULATOR.pixel(14, 6), "display interior gap");
        assert!(ICON32_CALCULATOR.pixel(12, 6), "digit block in display");
        // Keys: solid block, 2-col gap between keys, 1-row gap
        // between key rows.
        assert!(ICON32_CALCULATOR.pixel(9, 13));
        assert!(!ICON32_CALCULATOR.pixel(13, 13), "gap between keys");
        assert!(!ICON32_CALCULATOR.pixel(9, 15), "gap between key rows");
        assert!(!ICON32_CALCULATOR.pixel(5, 2), "outside body");
        // Image frame corners, sun disc and mountain silhouette.
        assert!(ICON32_IMAGE.pixel(4, 5) && ICON32_IMAGE.pixel(27, 26));
        assert!(ICON32_IMAGE.pixel(20, 11), "sun centre");
        assert!(!ICON32_IMAGE.pixel(8, 10), "sky left of the sun");
        assert!(ICON32_IMAGE.pixel(9, 15), "left mountain peak");
        assert!(!ICON32_IMAGE.pixel(15, 15), "valley is below row 15");
        assert!(ICON32_IMAGE.pixel(15, 20), "valley floor filled by row 20");
        assert!(!ICON32_IMAGE.pixel(25, 20), "right slope starts at row 21");
        assert!(ICON32_IMAGE.pixel(24, 20));
        // Icon32::pixel is false out of bounds.
        assert!(!ICON32_IMAGE.pixel(32, 0) && !ICON32_IMAGE.pixel(0, 32));
    }

    #[test]
    fn pixel_is_false_out_of_bounds() {
        assert!(!ICON_FOLDER.pixel(16, 0));
        assert!(!ICON_FOLDER.pixel(0, 16));
        assert!(!ICON_FOLDER.pixel(u32::MAX, u32::MAX));
    }
}
