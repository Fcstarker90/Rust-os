//! Embedded Inter bitmap font: parses `assets/inter_bitmap.bin`
//! (produced by `gen_assets.py`) into a leaked `&'static BitmapFont`
//! suitable for `Renderer::register_bitmap_font`.
//!
//! Binary layout is documented in `gen_assets.py`. Glyph alpha slices
//! point directly into the `include_bytes!` blob (no copy); the small
//! metadata vectors are leaked once at startup via `alloc` (the kernel
//! heap is online before the shell starts).

use alloc::boxed::Box;
use alloc::vec::Vec;
use i_slint_core::graphics::{BitmapFont, BitmapGlyph, BitmapGlyphs};
use i_slint_core::slice::Slice;

static BLOB: &[u8] = include_bytes!("../assets/inter_bitmap.bin");

fn le_u16(b: &[u8], off: usize) -> Option<u16> {
    Some(u16::from_le_bytes([*b.get(off)?, *b.get(off + 1)?]))
}
fn le_i16(b: &[u8], off: usize) -> Option<i16> {
    Some(i16::from_le_bytes([*b.get(off)?, *b.get(off + 1)?]))
}
fn le_u32(b: &[u8], off: usize) -> Option<u32> {
    Some(u32::from_le_bytes([
        *b.get(off)?,
        *b.get(off + 1)?,
        *b.get(off + 2)?,
        *b.get(off + 3)?,
    ]))
}
fn le_f32(b: &[u8], off: usize) -> Option<f32> {
    Some(f32::from_le_bytes([
        *b.get(off)?,
        *b.get(off + 1)?,
        *b.get(off + 2)?,
        *b.get(off + 3)?,
    ]))
}

/// Parse the embedded blob. Returns `None` on any structural mismatch
/// (bad magic/version/truncation) -- never guesses.
pub(crate) fn load_inter() -> Option<&'static BitmapFont> {
    let b: &[u8] = BLOB;
    if b.get(0..4)? != b"NTFT" {
        return None;
    }
    if le_u32(b, 4)? != 1 {
        return None;
    }
    let units_per_em = le_f32(b, 8)?;
    let ascent = le_f32(b, 12)?;
    let descent = le_f32(b, 16)?;
    let x_height = le_f32(b, 20)?;
    let cap_height = le_f32(b, 24)?;
    let weight = le_u16(b, 28)?;
    let family_len = le_u16(b, 32)? as usize;
    let num_chars = le_u16(b, 34)? as usize;
    let num_sets = le_u16(b, 36)? as usize;

    let mut off = 38usize; // 4 magic + 4 ver + 20 metrics + 10 packed fields
    let family: &'static [u8] = b.get(off..off + family_len)?;
    off += family_len;

    let mut char_map: Vec<char> = Vec::with_capacity(num_chars);
    for _ in 0..num_chars {
        let code = le_u32(b, off)?;
        off += 4;
        char_map.push(char::from_u32(code)?);
    }
    let char_map: &'static [char] = Box::leak(char_map.into_boxed_slice());

    let mut glyphs: Vec<BitmapGlyphs> = Vec::with_capacity(num_sets);
    for _ in 0..num_sets {
        let pixel_size = le_i16(b, off)?;
        off += 4; // pixel_size + reserved
        let mut glyph_data: Vec<BitmapGlyph> = Vec::with_capacity(num_chars);
        for _ in 0..num_chars {
            let x = le_i16(b, off)?;
            let y = le_i16(b, off + 2)?;
            let width = le_i16(b, off + 4)?;
            let height = le_i16(b, off + 6)?;
            let x_advance = le_i16(b, off + 8)?;
            let data_offset = le_u32(b, off + 12)? as usize;
            let data_len = le_u32(b, off + 16)? as usize;
            off += 20;
            let data: &'static [u8] = b.get(data_offset..data_offset + data_len)?;
            glyph_data.push(BitmapGlyph {
                x,
                y,
                width,
                height,
                x_advance,
                data: Slice::from_slice(data),
            });
        }
        let glyph_data: &'static [BitmapGlyph] = Box::leak(glyph_data.into_boxed_slice());
        glyphs.push(BitmapGlyphs {
            pixel_size,
            glyph_data: Slice::from_slice(glyph_data),
        });
    }
    let glyphs: &'static [BitmapGlyphs] = Box::leak(glyphs.into_boxed_slice());

    let font = BitmapFont {
        family_name: Slice::from_slice(family),
        character_map: Slice::from_slice(char_map),
        units_per_em,
        ascent,
        descent,
        x_height,
        cap_height,
        glyphs: Slice::from_slice(glyphs),
        weight,
        italic: false,
        sdf: false,
    };
    Some(Box::leak(Box::new(font)))
}
