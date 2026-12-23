//! Pure `#![no_std]` fixed-point Direct3D 8 software rasterizer.
//!
//! Designed specifically for `+soft-float` bare-metal kernels (zero `f32`/`f64`
//! arithmetic — IEEE 754 bit patterns from guest vertex/matrix buffers are
//! converted directly to Q16.16 `i64` via bit shifts). Backing buffers (color,
//! Z-buffer, texture pool, VB/IB pools) are borrowed as slices so the module
//! allocates nothing and can be host-tested with ordinary `Vec` backing.

pub const WIDTH: usize = 640;
pub const HEIGHT: usize = 480;
pub const MAX_TEXTURES: usize = 4096;
pub const MAX_BUFFERS: usize = 1024;
pub const MAX_PALETTES: usize = 16;

/// D3D8 FVF flags (`d3d8types.h`).
pub const D3DFVF_POSITION_MASK: u32 = 0x00E;
pub const D3DFVF_XYZ: u32 = 0x002;
pub const D3DFVF_XYZRHW: u32 = 0x004;
pub const D3DFVF_NORMAL: u32 = 0x010;
pub const D3DFVF_PSIZE: u32 = 0x020;
pub const D3DFVF_DIFFUSE: u32 = 0x040;
pub const D3DFVF_SPECULAR: u32 = 0x080;
pub const D3DFVF_TEXCOUNT_MASK: u32 = 0xF00;
pub const D3DFVF_TEXCOUNT_SHIFT: u32 = 8;

/// D3D8 primitive types (`d3d8types.h`).
pub const D3DPT_POINTLIST: u32 = 1;
pub const D3DPT_LINELIST: u32 = 2;
pub const D3DPT_LINESTRIP: u32 = 3;
pub const D3DPT_TRIANGLELIST: u32 = 4;
pub const D3DPT_TRIANGLESTRIP: u32 = 5;
pub const D3DPT_TRIANGLEFAN: u32 = 6;

/// D3D8 transform states.
pub const D3DTS_VIEW: u32 = 2;
pub const D3DTS_PROJECTION: u32 = 3;
pub const D3DTS_WORLD: u32 = 256;

/// D3D8 clear flags.
pub const D3DCLEAR_TARGET: u32 = 1;
pub const D3DCLEAR_ZBUFFER: u32 = 2;

/// D3D8 texture formats.
pub const D3DFMT_A8R8G8B8: u32 = 21;
pub const D3DFMT_X8R8G8B8: u32 = 22;
pub const D3DFMT_R5G6B5: u32 = 23;
pub const D3DFMT_X1R5G5B5: u32 = 24;
pub const D3DFMT_A1R5G5B5: u32 = 25;
pub const D3DFMT_A4R4G4B4: u32 = 26;
pub const D3DFMT_P8: u32 = 41;
pub const D3DFMT_DXT1: u32 = 0x3154_5844; // "DXT1"
pub const D3DFMT_DXT3: u32 = 0x3354_5844; // "DXT3"
pub const D3DFMT_DXT5: u32 = 0x3554_5844; // "DXT5"

/// D3D8 render states used by GTA III / RenderWare.
pub const D3DRS_ZENABLE: u32 = 7;
pub const D3DRS_ZWRITEENABLE: u32 = 14;
pub const D3DRS_ALPHATESTENABLE: u32 = 15;
pub const D3DRS_SRCBLEND: u32 = 19;
pub const D3DRS_DESTBLEND: u32 = 20;
pub const D3DRS_CULLMODE: u32 = 22;
pub const D3DRS_ZFUNC: u32 = 23;
pub const D3DRS_ALPHAREF: u32 = 24;
pub const D3DRS_ALPHAFUNC: u32 = 25;
pub const D3DRS_ALPHABLENDENABLE: u32 = 27;
pub const D3DRS_FOGENABLE: u32 = 28;
pub const D3DRS_FOGCOLOR: u32 = 34;
pub const D3DRS_TEXTUREFACTOR: u32 = 60;
/// D3DRS_LIGHTING: enable per-vertex lighting (default off).
pub const D3DRS_LIGHTING: u32 = 130;
/// D3DRS_AMBIENT: ambient light color (0xAARRGGBB, default black).
pub const D3DRS_AMBIENT: u32 = 139;

/// D3DCMPFUNC values.
pub const D3DCMP_NEVER: u32 = 1;
pub const D3DCMP_LESS: u32 = 2;
pub const D3DCMP_EQUAL: u32 = 3;
pub const D3DCMP_LESSEQUAL: u32 = 4;
pub const D3DCMP_GREATER: u32 = 5;
pub const D3DCMP_NOTEQUAL: u32 = 6;
pub const D3DCMP_GREATEREQUAL: u32 = 7;
pub const D3DCMP_ALWAYS: u32 = 8;

/// D3DCULL values.
pub const D3DCULL_NONE: u32 = 1;
pub const D3DCULL_CW: u32 = 2;
pub const D3DCULL_CCW: u32 = 3;

/// D3D8 blend factors.
pub const D3DBLEND_ZERO: u32 = 1;
pub const D3DBLEND_ONE: u32 = 2;
pub const D3DBLEND_SRCCOLOR: u32 = 3;
pub const D3DBLEND_INVSRCCOLOR: u32 = 4;
pub const D3DBLEND_SRCALPHA: u32 = 5;
pub const D3DBLEND_INVSRCALPHA: u32 = 6;
pub const D3DBLEND_DESTALPHA: u32 = 7;
pub const D3DBLEND_INVDESTALPHA: u32 = 8;
pub const D3DBLEND_DESTCOLOR: u32 = 9;
pub const D3DBLEND_INVDESTCOLOR: u32 = 10;

/// D3D8 syscall sub-operations (`SSDT 41`).
pub mod op {
    pub const RESET: u32 = 0;
    pub const CLEAR: u32 = 1;
    pub const PRESENT: u32 = 2;
    pub const CREATE_TEX: u32 = 3;
    pub const UPLOAD_TEX: u32 = 4;
    pub const CREATE_VB: u32 = 5;
    pub const UPLOAD_VB: u32 = 6;
    pub const CREATE_IB: u32 = 7;
    pub const UPLOAD_IB: u32 = 8;
    pub const SET_STREAM: u32 = 9;
    pub const SET_INDICES: u32 = 10;
    pub const SET_FVF: u32 = 11;
    pub const SET_TEX: u32 = 12;
    pub const SET_TRANSFORM: u32 = 13;
    pub const SET_RENDER_STATE: u32 = 14;
    pub const SET_VIEWPORT: u32 = 15;
    pub const DRAW_PRIM: u32 = 16;
    pub const DRAW_INDEXED_PRIM: u32 = 17;
    pub const DRAW_PRIM_UP: u32 = 18;
    pub const DRAW_INDEXED_PRIM_UP: u32 = 19;
    pub const RELEASE_TEX: u32 = 20;
    pub const SET_PALETTE: u32 = 21;
    pub const SET_CURRENT_PALETTE: u32 = 22;
}

const Q16_ONE: i64 = 1 << 16;
const Q16_MAX: i64 = 0x3FFF_FFFF_FFFF; // safe headroom for multiplies

/// Pure-integer IEEE 754 `f32` bit pattern → Q16.16 `i64` (no FP instructions).
#[inline]
pub fn f32_bits_to_q16(bits: u32) -> i64 {
    let sign = (bits >> 31) != 0;
    let exp = ((bits >> 23) & 0xFF) as i32;
    let frac = bits & 0x7F_FFFF;
    if exp == 0 {
        return 0; // zero / tiny subnormal
    }
    if exp == 0xFF {
        return if sign { -Q16_MAX } else { Q16_MAX };
    }
    let mant = (frac | 0x80_0000) as i64; // 1.frac in Q23
                                          // Value = mant * 2^(exp - 127 - 23); Q16 = mant * 2^(exp - 134).
    let shift = exp - 134;
    let val = if shift >= 0 {
        if shift >= 38 {
            Q16_MAX
        } else {
            ((mant as i128) << shift).min(Q16_MAX as i128) as i64
        }
    } else {
        let r = (-shift) as u32;
        if r >= 63 {
            0
        } else {
            mant >> r
        }
    };
    if sign {
        -val
    } else {
        val
    }
}

#[inline]
fn f32_at_q16(bytes: &[u8], off: usize) -> i64 {
    if off + 4 > bytes.len() {
        return 0;
    }
    let bits = u32::from_le_bytes([bytes[off], bytes[off + 1], bytes[off + 2], bytes[off + 3]]);
    f32_bits_to_q16(bits)
}

#[inline]
fn u32_at(bytes: &[u8], off: usize) -> u32 {
    if off + 4 > bytes.len() {
        return 0xFFFF_FFFF;
    }
    u32::from_le_bytes([bytes[off], bytes[off + 1], bytes[off + 2], bytes[off + 3]])
}

#[inline]
fn u16_at(bytes: &[u8], off: usize) -> u16 {
    if off + 2 > bytes.len() {
        return 0;
    }
    u16::from_le_bytes([bytes[off], bytes[off + 1]])
}

/// 4×4 row-major matrix in Q16.16 (D3D8 convention: `v_out = v_in * M`).
#[derive(Clone, Copy)]
pub struct Mat4Q16 {
    pub m: [i64; 16],
}

impl Mat4Q16 {
    pub const fn identity() -> Self {
        let mut m = [0i64; 16];
        m[0] = Q16_ONE;
        m[5] = Q16_ONE;
        m[10] = Q16_ONE;
        m[15] = Q16_ONE;
        Self { m }
    }

    pub fn from_f32_bytes(bytes: &[u8]) -> Self {
        let mut m = [0i64; 16];
        for i in 0..16 {
            m[i] = f32_at_q16(bytes, i * 4);
        }
        Self { m }
    }

    /// Row-major `self * rhs` with `i128` intermediates to prevent overflow.
    pub fn mul(&self, rhs: &Self) -> Self {
        let mut out = [0i64; 16];
        for r in 0..4 {
            for c in 0..4 {
                let mut sum: i128 = 0;
                for k in 0..4 {
                    sum += self.m[r * 4 + k] as i128 * rhs.m[k * 4 + c] as i128;
                }
                let v = sum >> 16;
                out[r * 4 + c] = v.clamp(-Q16_MAX as i128, Q16_MAX as i128) as i64;
            }
        }
        Self { m: out }
    }

    /// Transform `[x, y, z, 1]` as a row vector.
    #[inline]
    pub fn transform_pos(&self, x: i64, y: i64, z: i64) -> [i64; 4] {
        let mut o = [0i64; 4];
        for c in 0..4 {
            let sum = x as i128 * self.m[c] as i128
                + y as i128 * self.m[4 + c] as i128
                + z as i128 * self.m[8 + c] as i128
                + Q16_ONE as i128 * self.m[12 + c] as i128;
            o[c] = (sum >> 16).clamp(-Q16_MAX as i128, Q16_MAX as i128) as i64;
        }
        o
    }
}

#[derive(Clone, Copy)]
struct TexSlot {
    used: bool,
    w: u32,
    h: u32,
    src_w: u32,
    src_h: u32,
    fmt: u32,
    pool_off: usize,
    pool_len: usize,
    has_alpha: bool,
    last_used: u32,
    /// Set when bound or drawn this frame; protected from LRU eviction until
    /// the next CLEAR/PRESENT frame boundary. Prevents cold cutscene
    /// textures from being evicted mid-frame under pool thrash.
    frame_used: bool,
}

impl TexSlot {
    const fn empty() -> Self {
        Self {
            used: false,
            w: 0,
            h: 0,
            src_w: 0,
            src_h: 0,
            fmt: 0,
            pool_off: 0,
            pool_len: 0,
            has_alpha: false,
            last_used: 0,
            frame_used: false,
        }
    }
}

#[derive(Clone, Copy)]
struct BufSlot {
    used: bool,
    fmt: u32,
    pool_off: usize,
    size: usize,
    last_used: u32,
}

impl BufSlot {
    const fn empty() -> Self {
        Self {
            used: false,
            fmt: 0,
            pool_off: 0,
            size: 0,
            last_used: 0,
        }
    }
}

/// Maximum free blocks tracked per pool (texture pixels / VB / IB bytes).
const MAX_FREE_BLOCKS: usize = 1024;

/// First-fit allocation from a free-block list (splitting the remainder
/// back into the list), falling back to bump allocation at `cursor`.
/// Returns `None` only when the pool is genuinely full — callers evict
/// an LRU resident block and retry. Never wraps over live data.
fn pool_try_alloc(
    free: &mut [(usize, usize); MAX_FREE_BLOCKS],
    free_n: &mut usize,
    cursor: &mut usize,
    pool_len: usize,
    need: usize,
) -> Option<usize> {
    if need == 0 {
        return Some(*cursor);
    }
    for i in 0..*free_n {
        if free[i].1 >= need {
            let off = free[i].0;
            free[i].0 += need;
            free[i].1 -= need;
            if free[i].1 == 0 {
                *free_n -= 1;
                free[i] = free[*free_n];
            }
            return Some(off);
        }
    }
    if *cursor + need <= pool_len {
        let off = *cursor;
        *cursor += need;
        return Some(off);
    }
    None
}

/// Return a block to the free list, coalescing with adjacent blocks.
fn pool_release(
    free: &mut [(usize, usize); MAX_FREE_BLOCKS],
    free_n: &mut usize,
    mut off: usize,
    mut len: usize,
) {
    if len == 0 {
        return;
    }
    let mut merged = true;
    while merged {
        merged = false;
        for i in 0..*free_n {
            if free[i].0 + free[i].1 == off {
                off = free[i].0;
                len += free[i].1;
                *free_n -= 1;
                free[i] = free[*free_n];
                merged = true;
                break;
            }
            if off + len == free[i].0 {
                len += free[i].1;
                *free_n -= 1;
                free[i] = free[*free_n];
                merged = true;
                break;
            }
        }
    }
    if *free_n < MAX_FREE_BLOCKS {
        free[*free_n] = (off, len);
        *free_n += 1;
    }
}

#[derive(Clone, Copy)]
struct ScreenVert {
    x: i64,     // Q16.16 screen pixels
    y: i64,     // Q16.16 screen pixels
    z: i64,     // 0..=65535
    u: i64,     // Q16.16 normalized texcoord
    v: i64,     // Q16.16 normalized texcoord
    iu: i64,    // Q16.16 u/w (perspective-corrected interpolation)
    iv: i64,    // Q16.16 v/w
    invw: i64,  // Q16.16 1/w
    color: u32, // 0xAARRGGBB vertex diffuse
    nx: i64,    // Q16.16 normal x (for vertex lighting)
    ny: i64,    // Q16.16 normal y
    nz: i64,    // Q16.16 normal z
}

#[derive(Clone, Copy)]
struct FvfLayout {
    is_rhw: bool,
    has_pos: bool,
    normal_off: Option<usize>,
    diffuse_off: Option<usize>,
    uv_off: Option<usize>,
}

fn decode_fvf(fvf: u32) -> FvfLayout {
    let pos = fvf & D3DFVF_POSITION_MASK;
    let is_rhw = pos == D3DFVF_XYZRHW;
    let has_pos = pos == D3DFVF_XYZ || pos == D3DFVF_XYZRHW;
    let mut off = match pos {
        D3DFVF_XYZ => 12,
        D3DFVF_XYZRHW => 16,
        _ => 0,
    };
    let normal_off = if fvf & D3DFVF_NORMAL != 0 {
        let o = off;
        off += 12;
        Some(o)
    } else {
        None
    };
    if fvf & D3DFVF_PSIZE != 0 {
        off += 4;
    }
    let diffuse_off = if fvf & D3DFVF_DIFFUSE != 0 {
        let o = off;
        off += 4;
        Some(o)
    } else {
        None
    };
    if fvf & D3DFVF_SPECULAR != 0 {
        off += 4;
    }
    let tex_count = (fvf & D3DFVF_TEXCOUNT_MASK) >> D3DFVF_TEXCOUNT_SHIFT;
    let uv_off = if tex_count > 0 { Some(off) } else { None };
    FvfLayout {
        is_rhw,
        has_pos,
        normal_off,
        diffuse_off,
        uv_off,
    }
}

/// D3D8 format byte pitch for one row (or 4-row block line for DXT).
pub fn fmt_row_bytes(w: u32, fmt: u32) -> usize {
    match fmt {
        D3DFMT_P8 => w as usize,
        D3DFMT_DXT1 => (((w + 3) / 4) * 8) as usize,
        D3DFMT_DXT3 | D3DFMT_DXT5 => (((w + 3) / 4) * 16) as usize,
        D3DFMT_R5G6B5 | D3DFMT_X1R5G5B5 | D3DFMT_A1R5G5B5 | D3DFMT_A4R4G4B4 => (w * 2) as usize,
        _ => (w * 4) as usize,
    }
}

/// Fast `x / 255` for `x <= 255*255*2` (modulate/blend inner loop):
/// `(x * 257 + 32768) >> 16`, exact at 0 and at full scale.
#[inline]
fn div255(x: u32) -> u32 {
    (x.wrapping_mul(257).wrapping_add(32768)) >> 16
}

/// Barycentric interpolation core: (x0*a0 + x1*a1 + x2*a2) / area in i128.
/// Used once per attribute/axis per triangle to set up incremental steps.
#[inline]
fn interp3(area: i128, x0: i64, x1: i64, x2: i64, a0: i64, a1: i64, a2: i64) -> i64 {
    if area == 0 {
        return 0;
    }
    let v = (x0 as i128 * a0 as i128 + x1 as i128 * a1 as i128 + x2 as i128 * a2 as i128) / area;
    v.clamp(-(1i128 << 50), 1i128 << 50) as i64
}

#[inline]
fn rgb565_to_argb(c: u16) -> u32 {
    let r = (((c >> 11) & 0x1F) as u32 * 255 + 15) / 31;
    let g = (((c >> 5) & 0x3F) as u32 * 255 + 31) / 63;
    let b = ((c & 0x1F) as u32 * 255 + 15) / 31;
    0xFF00_0000 | (r << 16) | (g << 8) | b
}

#[inline]
fn lerp_rgb(c0: u32, c1: u32, num: u32, den: u32) -> u32 {
    let r0 = (c0 >> 16) & 0xFF;
    let g0 = (c0 >> 8) & 0xFF;
    let b0 = c0 & 0xFF;
    let r1 = (c1 >> 16) & 0xFF;
    let g1 = (c1 >> 8) & 0xFF;
    let b1 = c1 & 0xFF;
    let inv = den - num;
    let r = (r0 * inv + r1 * num) / den;
    let g = (g0 * inv + g1 * num) / den;
    let b = (b0 * inv + b1 * num) / den;
    0xFF00_0000 | (r << 16) | (g << 8) | b
}

#[inline]
fn decode_dxt_color_block(block: &[u8], out: &mut [u32; 16], dxt1: bool) {
    let c0_raw = u16_at(block, 0);
    let c1_raw = u16_at(block, 2);
    let mut lut = [0u32; 4];
    lut[0] = rgb565_to_argb(c0_raw);
    lut[1] = rgb565_to_argb(c1_raw);
    if !dxt1 || c0_raw > c1_raw {
        lut[2] = lerp_rgb(lut[0], lut[1], 1, 3);
        lut[3] = lerp_rgb(lut[0], lut[1], 2, 3);
    } else {
        lut[2] = lerp_rgb(lut[0], lut[1], 1, 2);
        lut[3] = 0x0000_0000;
    }
    let idx = u32_at(block, 4);
    for i in 0..16 {
        out[i] = lut[((idx >> (i * 2)) & 3) as usize];
    }
}

/// Core software D3D8 device state (zero heap allocation; metadata lives
/// in the struct, bulk pixel/geometry arenas are passed as `&mut` slices).
pub struct D3d8State {
    textures: [TexSlot; MAX_TEXTURES],
    vbs: [BufSlot; MAX_BUFFERS],
    ibs: [BufSlot; MAX_BUFFERS],
    palettes: [[u32; 256]; MAX_PALETTES],
    cur_palette: usize,
    tex_cursor: usize,
    vb_cursor: usize,
    ib_cursor: usize,
    tex_free: [(usize, usize); MAX_FREE_BLOCKS],
    tex_free_n: usize,
    vb_free: [(usize, usize); MAX_FREE_BLOCKS],
    vb_free_n: usize,
    ib_free: [(usize, usize); MAX_FREE_BLOCKS],
    ib_free_n: usize,
    tick: u32,
    world: Mat4Q16,
    view: Mat4Q16,
    proj: Mat4Q16,
    mvp: Mat4Q16,
    mvp_dirty: bool,
    vp_x: i64,
    vp_y: i64,
    vp_w: i64,
    vp_h: i64,
    cur_fvf: u32,
    cur_vb: usize,
    cur_stride: usize,
    cur_ib: usize,
    cur_base_vert: i32,
    cur_tex: usize,
    z_enable: bool,
    z_write: bool,
    z_func: u32,
    alpha_blend: bool,
    alpha_test: bool,
    alpha_ref: u8,
    alpha_func: u32,
    fog_enable: bool,
    fog_color: u32,
    src_blend: u32,
    dst_blend: u32,
    cull_mode: u32,
    lighting_enabled: bool,
    ambient: u32,
    /// Directional light direction in view space (Q16.16, normalized-ish).
    light_dir: [i64; 3],
    pub present_count: u32,
    pub draw_count: u32,
    pub tri_count: u32,
}

impl D3d8State {
    pub const fn new() -> Self {
        Self {
            textures: [TexSlot::empty(); MAX_TEXTURES],
            vbs: [BufSlot::empty(); MAX_BUFFERS],
            ibs: [BufSlot::empty(); MAX_BUFFERS],
            palettes: [[0xFFFF_FFFF; 256]; MAX_PALETTES],
            cur_palette: 0,
            tex_cursor: 0,
            vb_cursor: 0,
            ib_cursor: 0,
            tex_free: [(0, 0); MAX_FREE_BLOCKS],
            tex_free_n: 0,
            vb_free: [(0, 0); MAX_FREE_BLOCKS],
            vb_free_n: 0,
            ib_free: [(0, 0); MAX_FREE_BLOCKS],
            ib_free_n: 0,
            tick: 0,
            world: Mat4Q16::identity(),
            view: Mat4Q16::identity(),
            proj: Mat4Q16::identity(),
            mvp: Mat4Q16::identity(),
            mvp_dirty: false,
            vp_x: 0,
            vp_y: 0,
            vp_w: WIDTH as i64,
            vp_h: HEIGHT as i64,
            cur_fvf: D3DFVF_XYZRHW | D3DFVF_DIFFUSE | 0x100,
            cur_vb: 0,
            cur_stride: 0,
            cur_ib: 0,
            cur_base_vert: 0,
            cur_tex: 0,
            z_enable: true,
            z_write: true,
            z_func: D3DCMP_LESSEQUAL,
            alpha_blend: false,
            alpha_test: false,
            alpha_ref: 0,
            alpha_func: D3DCMP_GREATEREQUAL,
            fog_enable: false,
            fog_color: 0x0080_90A0,
            src_blend: D3DBLEND_SRCALPHA,
            dst_blend: D3DBLEND_INVSRCALPHA,
            cull_mode: D3DCULL_NONE,
            lighting_enabled: false,
            ambient: 0xFF40_40_40,
            // Default directional light from above-front: (0, -1, -1) normalized-ish in Q16.
            light_dir: [0, -(Q16_ONE / 2), -(Q16_ONE / 2)],
            present_count: 0,
            draw_count: 0,
            tri_count: 0,
        }
    }

    /// Reset per-frame texture usage flags so that only textures bound or
    /// drawn during the current frame are protected from LRU eviction.
    pub fn clear_frame_flags(&mut self) {
        for t in &mut self.textures {
            t.frame_used = false;
        }
    }

    pub fn reset(&mut self) {
        *self = Self::new();
    }

    pub fn clear(
        &mut self,
        color_buf: &mut [u32],
        z_buf: &mut [u16],
        flags: u32,
        color: u32,
        z_f32_bits: u32,
    ) {
        if flags & D3DCLEAR_TARGET != 0 {
            let argb = color & 0x00FF_FFFF;
            for px in color_buf.iter_mut().take(WIDTH * HEIGHT) {
                *px = argb;
            }
        }
        if flags & D3DCLEAR_ZBUFFER != 0 {
            let zq = f32_bits_to_q16(z_f32_bits).clamp(0, Q16_ONE);
            let z16 = ((zq * 65535) >> 16) as u16;
            for z in z_buf.iter_mut().take(WIDTH * HEIGHT) {
                *z = z16;
            }
        }
    }

    #[inline]
    fn touch(&mut self) -> u32 {
        self.tick = self.tick.wrapping_add(1);
        self.tick
    }

    /// Evict the least-recently-used resident texture (never the currently
    /// bound one), returning its pool block to the free list. Returns the
    /// evicted slot index. Actively drawn textures (menu/font/splash are
    /// re-bound and rasterized every frame) stay resident because every
    /// draw touches them; cold world textures are evicted first.
    fn evict_lru_texture(&mut self) -> Option<usize> {
        let cur = self.cur_tex;
        let mut best: Option<usize> = None;
        let mut best_tick = u32::MAX;
        for (i, t) in self.textures.iter().enumerate() {
            // Never evict a texture that is actively bound/drawn this frame
            // (font/splash/menu are re-bound every frame and must stay).
            if t.used
                && t.pool_len > 0
                && (i + 1) as usize != cur
                && !t.frame_used
                && t.last_used < best_tick
            {
                best_tick = t.last_used;
                best = Some(i);
            }
        }
        let idx = best?;
        let (off, len) = (self.textures[idx].pool_off, self.textures[idx].pool_len);
        pool_release(&mut self.tex_free, &mut self.tex_free_n, off, len);
        self.textures[idx] = TexSlot::empty();
        Some(idx)
    }

    fn evict_lru_buffer(&mut self, ib: bool) -> Option<usize> {
        // Never evict the currently bound stream/index buffer.
        let cur = if ib { self.cur_ib } else { self.cur_vb };
        let slots: &mut [BufSlot; MAX_BUFFERS] = if ib { &mut self.ibs } else { &mut self.vbs };
        let mut best: Option<usize> = None;
        let mut best_tick = u32::MAX;
        for (i, b) in slots.iter().enumerate() {
            if b.used && b.size > 0 && (i + 1) as usize != cur && b.last_used < best_tick {
                best_tick = b.last_used;
                best = Some(i);
            }
        }
        let idx = best?;
        let (off, len) = (slots[idx].pool_off, slots[idx].size);
        if ib {
            pool_release(&mut self.ib_free, &mut self.ib_free_n, off, len);
        } else {
            pool_release(&mut self.vb_free, &mut self.vb_free_n, off, len);
        }
        slots[idx] = BufSlot::empty();
        Some(idx)
    }

    pub fn create_texture(&mut self, tex_pool_len: usize, w: u32, h: u32, fmt: u32) -> u32 {
        if w == 0 || h == 0 {
            return 0;
        }
        // Slot: first unused, else evict the LRU resident texture.
        let idx = match self.textures.iter().position(|t| !t.used) {
            Some(i) => i,
            None => match self.evict_lru_texture() {
                Some(i) => i,
                None => return 0,
            },
        };
        // Adaptive mip cap so UI/font/loading textures stay 256x256 while Liberty City's
        // full world texture set fits inside the 16 MiB pool without thrashing.
        let max_dim = if self.tex_cursor < tex_pool_len / 2 {
            256
        } else if self.tex_cursor < (tex_pool_len * 3) / 4 {
            128
        } else {
            64
        };
        let (mut dw, mut dh) = (w, h);
        while (dw > max_dim || dh > max_dim) && (dw / 2) > 0 && (dh / 2) > 0 {
            dw /= 2;
            dh /= 2;
        }
        let mut need = (dw as usize).saturating_mul(dh as usize);
        // Allocate from the free list / bump cursor; evict LRU residents
        // when full (never wrap the cursor over live texture data), and
        // shrink the mip size as a last resort before failing.
        let off = loop {
            if let Some(off) = pool_try_alloc(
                &mut self.tex_free,
                &mut self.tex_free_n,
                &mut self.tex_cursor,
                tex_pool_len,
                need,
            ) {
                break off;
            }
            if self.evict_lru_texture().is_some() {
                continue;
            }
            // Shrink to a minimal mip before ever failing: a 0 handle makes
            // the guest stub return E_OUTOFMEMORY without writing *ppTex,
            // and RenderWare then dereferences a NULL raster.
            if dw <= 4 || dh <= 4 {
                return 0;
            }
            dw /= 2;
            dh /= 2;
            need = (dw as usize).saturating_mul(dh as usize);
        };
        let tick = self.touch();
        self.textures[idx] = TexSlot {
            used: true,
            w: dw,
            h: dh,
            src_w: w,
            src_h: h,
            fmt,
            pool_off: off,
            pool_len: need,
            has_alpha: matches!(
                fmt,
                D3DFMT_A8R8G8B8 | D3DFMT_A1R5G5B5 | D3DFMT_A4R4G4B4 | D3DFMT_DXT3 | D3DFMT_DXT5
            ),
            last_used: tick,
            frame_used: false,
        };
        (idx + 1) as u32
    }

    pub fn release_texture(&mut self, handle: u32) {
        if handle == 0 || handle as usize > MAX_TEXTURES {
            return;
        }
        let idx = (handle - 1) as usize;
        let t = self.textures[idx];
        if t.used && t.pool_len > 0 {
            pool_release(
                &mut self.tex_free,
                &mut self.tex_free_n,
                t.pool_off,
                t.pool_len,
            );
        }
        self.textures[idx] = TexSlot::empty();
    }

    pub fn tex_upload_info(&self, handle: u32) -> Option<(u32, u32, u32, usize)> {
        if handle == 0 || handle as usize > MAX_TEXTURES {
            return None;
        }
        let t = self.textures[(handle - 1) as usize];
        if !t.used {
            return None;
        }
        Some((t.src_w, t.src_h, t.fmt, fmt_row_bytes(t.src_w, t.fmt)))
    }

    pub fn upload_texture(&mut self, tex_pool: &mut [u32], handle: u32, src: &[u8]) {
        if handle == 0 || handle as usize > MAX_TEXTURES {
            return;
        }
        let t = self.textures[(handle - 1) as usize];
        if !t.used || t.pool_off + t.pool_len > tex_pool.len() {
            return;
        }
        let tick = self.touch();
        self.textures[(handle - 1) as usize].last_used = tick;
        let dst = &mut tex_pool[t.pool_off..t.pool_off + t.pool_len];
        let (sw, sh, dw, dh) = (
            t.src_w as usize,
            t.src_h as usize,
            t.w as usize,
            t.h as usize,
        );
        let pitch = fmt_row_bytes(t.src_w, t.fmt);
        let pal = &self.palettes[self.cur_palette];
        // Exact incremental sx = floor(dx*sw/dw) (and sy likewise): one
        // add + compare per pixel instead of a division.
        let (xstep, xrem) = if dw > 0 { (sw / dw, sw % dw) } else { (0, 0) };
        let (ystep, yrem) = if dh > 0 { (sh / dh, sh % dh) } else { (0, 0) };
        match t.fmt {
            D3DFMT_DXT1 | D3DFMT_DXT3 | D3DFMT_DXT5 => {
                let bw = (sw + 3) / 4;
                let bh = (sh + 3) / 4;
                let bsz = if t.fmt == D3DFMT_DXT1 { 8 } else { 16 };
                let mut tmp = [0u32; 16];
                let mut alphas = [255u32; 16];
                let mut cached_boff = usize::MAX;
                let mut sy = 0usize;
                let mut yfrac = 0usize;
                for dy in 0..dh {
                    let by = (sy / 4).min(bh.saturating_sub(1));
                    let py = sy & 3;
                    let mut sx = 0usize;
                    let mut xfrac = 0usize;
                    for dx in 0..dw {
                        let bx = (sx / 4).min(bw.saturating_sub(1));
                        let px = sx & 3;
                        let boff = (by * bw + bx) * bsz;
                        if boff + bsz <= src.len() {
                            if boff != cached_boff {
                                cached_boff = boff;
                                let block = &src[boff..boff + bsz];
                                if t.fmt == D3DFMT_DXT1 {
                                    decode_dxt_color_block(block, &mut tmp, true);
                                } else if t.fmt == D3DFMT_DXT3 {
                                    decode_dxt_color_block(&block[8..16], &mut tmp, false);
                                    for pi in 0..16 {
                                        let ab = block[pi / 2];
                                        let a4 =
                                            if pi & 1 == 0 { ab & 0xF } else { ab >> 4 } as u32;
                                        alphas[pi] = a4 * 17;
                                    }
                                } else {
                                    decode_dxt_color_block(&block[8..16], &mut tmp, false);
                                    let a0 = block[0] as u32;
                                    let a1 = block[1] as u32;
                                    let mut bits: u64 = 0;
                                    for i in 0..6 {
                                        bits |= (block[2 + i] as u64) << (i * 8);
                                    }
                                    for pi in 0..16 {
                                        let ai = ((bits >> (pi * 3)) & 7) as u32;
                                        alphas[pi] = match ai {
                                            0 => a0,
                                            1 => a1,
                                            _ if a0 > a1 => ((7 - ai) * a0 + (ai - 1) * a1) / 6,
                                            _ if ai <= 5 => ((5 - ai) * a0 + (ai - 1) * a1) / 4,
                                            6 => 0,
                                            _ => 255,
                                        };
                                    }
                                }
                            }
                            let pi = py * 4 + px;
                            dst[dy * dw + dx] = if t.fmt == D3DFMT_DXT1 {
                                tmp[pi]
                            } else {
                                (alphas[pi] << 24) | (tmp[pi] & 0x00FF_FFFF)
                            };
                        }
                        sx += xstep;
                        xfrac += xrem;
                        if xfrac >= dw {
                            xfrac -= dw;
                            sx += 1;
                        }
                    }
                    sy += ystep;
                    yfrac += yrem;
                    if yfrac >= dh {
                        yfrac -= dh;
                        sy += 1;
                    }
                }
            }
            _ => {
                let mut sy = 0usize;
                let mut yfrac = 0usize;
                for dy in 0..dh {
                    let row = sy * pitch;
                    let mut sx = 0usize;
                    let mut xfrac = 0usize;
                    for dx in 0..dw {
                        let px = match t.fmt {
                            D3DFMT_A8R8G8B8 => u32_at(src, row + sx * 4),
                            D3DFMT_X8R8G8B8 => u32_at(src, row + sx * 4) | 0xFF00_0000,
                            D3DFMT_R5G6B5 => rgb565_to_argb(u16_at(src, row + sx * 2)),
                            D3DFMT_X1R5G5B5 => {
                                let c = u16_at(src, row + sx * 2);
                                let r = (((c >> 10) & 0x1F) as u32 * 255 + 15) / 31;
                                let g = (((c >> 5) & 0x1F) as u32 * 255 + 15) / 31;
                                let b = ((c & 0x1F) as u32 * 255 + 15) / 31;
                                0xFF00_0000 | (r << 16) | (g << 8) | b
                            }
                            D3DFMT_A1R5G5B5 => {
                                let c = u16_at(src, row + sx * 2);
                                let a = if c & 0x8000 != 0 { 0xFF } else { 0 };
                                let r = (((c >> 10) & 0x1F) as u32 * 255 + 15) / 31;
                                let g = (((c >> 5) & 0x1F) as u32 * 255 + 15) / 31;
                                let b = ((c & 0x1F) as u32 * 255 + 15) / 31;
                                (a << 24) | (r << 16) | (g << 8) | b
                            }
                            D3DFMT_A4R4G4B4 => {
                                let c = u16_at(src, row + sx * 2);
                                let a = ((c >> 12) & 0xF) as u32 * 17;
                                let r = ((c >> 8) & 0xF) as u32 * 17;
                                let g = ((c >> 4) & 0xF) as u32 * 17;
                                let b = (c & 0xF) as u32 * 17;
                                (a << 24) | (r << 16) | (g << 8) | b
                            }
                            D3DFMT_P8 => {
                                let off = row + sx;
                                if off < src.len() {
                                    pal[src[off] as usize]
                                } else {
                                    0xFFFF_FFFF
                                }
                            }
                            _ => u32_at(src, row + sx * 4) | 0xFF00_0000,
                        };
                        dst[dy * dw + dx] = px;
                        sx += xstep;
                        xfrac += xrem;
                        if xfrac >= dw {
                            xfrac -= dw;
                            sx += 1;
                        }
                    }
                    sy += ystep;
                    yfrac += yrem;
                    if yfrac >= dh {
                        yfrac -= dh;
                        sy += 1;
                    }
                }
            }
        }
    }

    pub fn set_palette(&mut self, idx: usize, entries: &[u8]) {
        if idx >= MAX_PALETTES {
            return;
        }
        for i in 0..256 {
            if i * 4 + 4 <= entries.len() {
                // PALETTEENTRY is R, G, B, flags (or A).
                let r = entries[i * 4] as u32;
                let g = entries[i * 4 + 1] as u32;
                let b = entries[i * 4 + 2] as u32;
                let a = if entries[i * 4 + 3] == 0 {
                    0xFF
                } else {
                    entries[i * 4 + 3] as u32
                };
                self.palettes[idx][i] = (a << 24) | (r << 16) | (g << 8) | b;
            }
        }
    }

    pub fn set_current_palette(&mut self, idx: usize) {
        if idx < MAX_PALETTES {
            self.cur_palette = idx;
        }
    }

    pub fn create_vb(&mut self, vb_pool_len: usize, size: usize) -> u32 {
        if size == 0 || size > vb_pool_len {
            return 0;
        }
        let idx = match self.vbs.iter().position(|b| !b.used) {
            Some(i) => i,
            None => match self.evict_lru_buffer(false) {
                Some(i) => i,
                None => return 0,
            },
        };
        let off = loop {
            if let Some(off) = pool_try_alloc(
                &mut self.vb_free,
                &mut self.vb_free_n,
                &mut self.vb_cursor,
                vb_pool_len,
                size,
            ) {
                break off;
            }
            if self.evict_lru_buffer(false).is_none() {
                return 0;
            }
        };
        let tick = self.touch();
        self.vbs[idx] = BufSlot {
            used: true,
            fmt: 0,
            pool_off: off,
            size,
            last_used: tick,
        };
        (idx + 1) as u32
    }

    pub fn upload_vb(&mut self, vb_pool: &mut [u8], handle: u32, offset: usize, data: &[u8]) {
        if handle == 0 || handle as usize > MAX_BUFFERS {
            return;
        }
        let b = self.vbs[(handle - 1) as usize];
        if !b.used || offset >= b.size {
            return;
        }
        let tick = self.touch();
        self.vbs[(handle - 1) as usize].last_used = tick;
        let n = data.len().min(b.size - offset);
        if b.pool_off + offset + n <= vb_pool.len() {
            vb_pool[b.pool_off + offset..b.pool_off + offset + n].copy_from_slice(&data[..n]);
        }
    }

    pub fn create_ib(&mut self, ib_pool_len: usize, size: usize, fmt: u32) -> u32 {
        if size == 0 || size > ib_pool_len {
            return 0;
        }
        let idx = match self.ibs.iter().position(|b| !b.used) {
            Some(i) => i,
            None => match self.evict_lru_buffer(true) {
                Some(i) => i,
                None => return 0,
            },
        };
        let off = loop {
            if let Some(off) = pool_try_alloc(
                &mut self.ib_free,
                &mut self.ib_free_n,
                &mut self.ib_cursor,
                ib_pool_len,
                size,
            ) {
                break off;
            }
            if self.evict_lru_buffer(true).is_none() {
                return 0;
            }
        };
        let tick = self.touch();
        self.ibs[idx] = BufSlot {
            used: true,
            fmt,
            pool_off: off,
            size,
            last_used: tick,
        };
        (idx + 1) as u32
    }

    pub fn upload_ib(&mut self, ib_pool: &mut [u8], handle: u32, offset: usize, data: &[u8]) {
        if handle == 0 || handle as usize > MAX_BUFFERS {
            return;
        }
        let b = self.ibs[(handle - 1) as usize];
        if !b.used || offset >= b.size {
            return;
        }
        let tick = self.touch();
        self.ibs[(handle - 1) as usize].last_used = tick;
        let n = data.len().min(b.size - offset);
        if b.pool_off + offset + n <= ib_pool.len() {
            ib_pool[b.pool_off + offset..b.pool_off + offset + n].copy_from_slice(&data[..n]);
        }
    }

    pub fn set_stream(&mut self, stream: u32, vb_handle: u32, stride: u32) {
        if stream == 0 {
            self.cur_vb = vb_handle as usize;
            self.cur_stride = stride as usize;
        }
    }

    pub fn set_indices(&mut self, ib_handle: u32, base_vert: i32) {
        self.cur_ib = ib_handle as usize;
        self.cur_base_vert = base_vert;
    }

    pub fn set_fvf(&mut self, fvf: u32) {
        self.cur_fvf = fvf;
    }

    pub fn set_texture(&mut self, stage: u32, tex_handle: u32) {
        if stage == 0 {
            self.cur_tex = tex_handle as usize;
            if tex_handle > 0 && (tex_handle as usize) <= MAX_TEXTURES {
                let tick = self.touch();
                self.textures[(tex_handle - 1) as usize].last_used = tick;
                self.textures[(tex_handle - 1) as usize].frame_used = true;
            }
        }
    }

    pub fn set_transform(&mut self, state: u32, bytes: &[u8]) {
        let mat = Mat4Q16::from_f32_bytes(bytes);
        match state {
            D3DTS_WORLD => self.world = mat,
            D3DTS_VIEW => self.view = mat,
            D3DTS_PROJECTION => self.proj = mat,
            _ => return,
        }
        self.mvp_dirty = true;
    }

    pub fn set_viewport(&mut self, x: u32, y: u32, w: u32, h: u32) {
        if w > 0 && h > 0 {
            self.vp_x = x as i64;
            self.vp_y = y as i64;
            self.vp_w = w as i64;
            self.vp_h = h as i64;
        }
    }

    pub fn set_render_state(&mut self, state: u32, value: u32) {
        match state {
            D3DRS_ZENABLE => self.z_enable = value != 0,
            D3DRS_ZWRITEENABLE => self.z_write = value != 0,
            D3DRS_ZFUNC => self.z_func = value,
            D3DRS_ALPHATESTENABLE => self.alpha_test = value != 0,
            D3DRS_ALPHAREF => self.alpha_ref = (value & 0xFF) as u8,
            D3DRS_ALPHAFUNC => self.alpha_func = value,
            D3DRS_ALPHABLENDENABLE => self.alpha_blend = value != 0,
            D3DRS_FOGENABLE => self.fog_enable = value != 0,
            D3DRS_FOGCOLOR => self.fog_color = value,
            D3DRS_SRCBLEND => self.src_blend = value,
            D3DRS_DESTBLEND => self.dst_blend = value,
            D3DRS_CULLMODE => self.cull_mode = value,
            D3DRS_LIGHTING => self.lighting_enabled = value != 0,
            D3DRS_AMBIENT => self.ambient = value,
            _ => {}
        }
    }

    #[inline(always)]
    fn cmp_pass(func: u32, a: u32, b: u32) -> bool {
        match func {
            D3DCMP_NEVER => false,
            D3DCMP_LESS => a < b,
            D3DCMP_EQUAL => a == b,
            D3DCMP_LESSEQUAL => a <= b,
            D3DCMP_GREATER => a > b,
            D3DCMP_NOTEQUAL => a != b,
            D3DCMP_GREATEREQUAL => a >= b,
            _ => true,
        }
    }

    /// Fetch a non-RHW 3D vertex into homogeneous clip space for near-plane clipping.
    fn fetch_clip_vertex(
        &self,
        vdata: &[u8],
        stride: usize,
        index: usize,
        lay: FvfLayout,
    ) -> Option<([i64; 4], i64, i64, u32, [i64; 3])> {
        let base = index.checked_mul(stride)?;
        if base + 12 > vdata.len() || !lay.has_pos {
            return None;
        }
        let color = match lay.diffuse_off {
            Some(o) if base + o + 4 <= vdata.len() => u32_at(vdata, base + o),
            _ => 0xFFFF_FFFF,
        };
        let (u, v) = match lay.uv_off {
            Some(o) if base + o + 8 <= vdata.len() => {
                (f32_at_q16(vdata, base + o), f32_at_q16(vdata, base + o + 4))
            }
            _ => (0, 0),
        };
        let normal = match lay.normal_off {
            Some(o) if base + o + 12 <= vdata.len() => [
                f32_at_q16(vdata, base + o),
                f32_at_q16(vdata, base + o + 4),
                f32_at_q16(vdata, base + o + 8),
            ],
            _ => [0, 0, Q16_ONE],
        };
        let x = f32_at_q16(vdata, base);
        let y = f32_at_q16(vdata, base + 4);
        let z = f32_at_q16(vdata, base + 8);
        let clip = self.mvp.transform_pos(x, y, z);
        Some((clip, u, v, color, normal))
    }

    fn project_clip_vertex(
        &self,
        clip: [i64; 4],
        u: i64,
        v: i64,
        color: u32,
        normal: [i64; 3],
    ) -> Option<ScreenVert> {
        if clip[3] <= (Q16_ONE >> 7) {
            return None;
        }
        let half_w = self.vp_w << 15;
        let half_h = self.vp_h << 15;
        let sx = (self.vp_x << 16)
            + half_w
            + ((clip[0] as i128 * half_w as i128) / clip[3] as i128) as i64;
        let sy = (self.vp_y << 16) + half_h
            - ((clip[1] as i128 * half_h as i128) / clip[3] as i128) as i64;
        let sz = (((clip[2] as i128 * 65535) / clip[3] as i128) as i64).clamp(0, 65535);
        let lim_x = (WIDTH as i64) << 20;
        let lim_y = (HEIGHT as i64) << 20;
        if sx < -lim_x
            || sx > lim_x + (self.vp_w << 16)
            || sy < -lim_y
            || sy > lim_y + (self.vp_h << 16)
        {
            return None;
        }
        let invw = (((1i128 << 32) / clip[3] as i128).clamp(1, 1 << 26)) as i64;
        let uc = u.clamp(-(1 << 26), 1 << 26);
        let vc = v.clamp(-(1 << 26), 1 << 26);
        Some(ScreenVert {
            x: sx,
            y: sy,
            z: sz,
            u,
            v,
            iu: (uc as i128 * invw as i128 >> 16) as i64,
            iv: (vc as i128 * invw as i128 >> 16) as i64,
            invw,
            color,
            nx: normal[0],
            ny: normal[1],
            nz: normal[2],
        })
    }

    /// Clip a 3D triangle against the D3D8 near plane (`clip.z >= 0` and
    /// `clip.w >= NEAR_W`) in homogeneous clip space before perspective divide,
    /// emitting 0, 1, or 2 screen triangles. Eliminates missing road/wall holes
    /// and near-plane exploded triangle spikes when driving close to geometry.
    fn clip_and_raster_3d(
        &mut self,
        color_buf: &mut [u32],
        z_buf: &mut [u16],
        tex_pool: &[u32],
        vdata: &[u8],
        stride: usize,
        lay: FvfLayout,
        i0: usize,
        i1: usize,
        i2: usize,
    ) {
        let (Some(cv0), Some(cv1), Some(cv2)) = (
            self.fetch_clip_vertex(vdata, stride, i0, lay),
            self.fetch_clip_vertex(vdata, stride, i1, lay),
            self.fetch_clip_vertex(vdata, stride, i2, lay),
        ) else {
            return;
        };
        const NEAR_W: i64 = Q16_ONE >> 6; // ~0.0156
        // Quick accept: all 3 vertices strictly in front of near plane and inside far plane.
        let in0 = cv0.0[3] >= NEAR_W && cv0.0[2] >= 0;
        let in1 = cv1.0[3] >= NEAR_W && cv1.0[2] >= 0;
        let in2 = cv2.0[3] >= NEAR_W && cv2.0[2] >= 0;
        if !in0 && !in1 && !in2 {
            return;
        }
        // Quick far-plane reject if all 3 vertices have z > w.
        if cv0.0[2] > cv0.0[3] && cv1.0[2] > cv1.0[3] && cv2.0[2] > cv2.0[3] {
            return;
        }
        if in0 && in1 && in2 {
            if let (Some(s0), Some(s1), Some(s2)) = (
                self.project_clip_vertex(cv0.0, cv0.1, cv0.2, cv0.3, cv0.4),
                self.project_clip_vertex(cv1.0, cv1.1, cv1.2, cv1.3, cv1.4),
                self.project_clip_vertex(cv2.0, cv2.1, cv2.2, cv2.3, cv2.4),
            ) {
                self.raster_tri(color_buf, z_buf, tex_pool, s0, s1, s2, false);
            }
            return;
        }
        // Sutherland-Hodgman clip against z >= 0 (D3D near plane) using Q16 t.
        type CV = ([i64; 4], i64, i64, u32, [i64; 3]);
        let lerp_cv = |a: CV, b: CV, da: i64, db: i64| -> CV {
            let denom = (da - db) as i128;
            let t = if denom == 0 {
                0i64
            } else {
                (((da as i128) << 16) / denom).clamp(0, Q16_ONE as i128) as i64
            };
            let lp = |p: i64, q: i64| p + (((q - p) as i128 * t as i128) >> 16) as i64;
            let lc = |c0: u32, c1: u32| -> u32 {
                let mut out = 0u32;
                for sh in [0, 8, 16, 24] {
                    let a0 = ((c0 >> sh) & 0xFF) as i64;
                    let a1 = ((c1 >> sh) & 0xFF) as i64;
                    let v = (a0 + (((a1 - a0) * t) >> 16)).clamp(0, 255) as u32;
                    out |= v << sh;
                }
                out
            };
            (
                [
                    lp(a.0[0], b.0[0]),
                    lp(a.0[1], b.0[1]),
                    lp(a.0[2], b.0[2]).max(0),
                    lp(a.0[3], b.0[3]).max(NEAR_W),
                ],
                lp(a.1, b.1),
                lp(a.2, b.2),
                lc(a.3, b.3),
                [lp(a.4[0], b.4[0]), lp(a.4[1], b.4[1]), lp(a.4[2], b.4[2])],
            )
        };
        let input = [cv0, cv1, cv2];
        let mut poly = [cv0; 4];
        let mut n = 0usize;
        for i in 0..3 {
            let cur = input[i];
            let nxt = input[(i + 1) % 3];
            let d_cur = cur.0[2].min(cur.0[3] - NEAR_W);
            let d_nxt = nxt.0[2].min(nxt.0[3] - NEAR_W);
            let cur_in = d_cur >= 0;
            let nxt_in = d_nxt >= 0;
            if cur_in && n < 4 {
                poly[n] = cur;
                n += 1;
            }
            if cur_in != nxt_in && n < 4 {
                poly[n] = lerp_cv(cur, nxt, d_cur, d_nxt);
                n += 1;
            }
        }
        if n < 3 {
            return;
        }
        let Some(p0) = self.project_clip_vertex(poly[0].0, poly[0].1, poly[0].2, poly[0].3, poly[0].4) else {
            return;
        };
        for k in 1..(n - 1) {
            if let (Some(p1), Some(p2)) = (
                self.project_clip_vertex(poly[k].0, poly[k].1, poly[k].2, poly[k].3, poly[k].4),
                self.project_clip_vertex(poly[k + 1].0, poly[k + 1].1, poly[k + 1].2, poly[k + 1].3, poly[k + 1].4),
            ) {
                self.raster_tri(color_buf, z_buf, tex_pool, p0, p1, p2, false);
            }
        }
    }

    fn ensure_mvp(&mut self) {
        if self.mvp_dirty {
            let wv = self.world.mul(&self.view);
            self.mvp = wv.mul(&self.proj);
            self.mvp_dirty = false;
        }
    }

    fn fetch_vertex(
        &self,
        vdata: &[u8],
        stride: usize,
        index: usize,
        lay: FvfLayout,
    ) -> Option<ScreenVert> {
        let base = index.checked_mul(stride)?;
        if base + 12 > vdata.len() || !lay.has_pos {
            return None;
        }
        let color = match lay.diffuse_off {
            Some(o) if base + o + 4 <= vdata.len() => u32_at(vdata, base + o),
            _ => 0xFFFF_FFFF,
        };
        let (u, v) = match lay.uv_off {
            Some(o) if base + o + 8 <= vdata.len() => {
                (f32_at_q16(vdata, base + o), f32_at_q16(vdata, base + o + 4))
            }
            _ => (0, 0),
        };
        // Decode vertex normal (3 Q16 floats) for lighting; default (0,0,1).
        let (nx, ny, nz) = match lay.normal_off {
            Some(o) if base + o + 12 <= vdata.len() => (
                f32_at_q16(vdata, base + o),
                f32_at_q16(vdata, base + o + 4),
                f32_at_q16(vdata, base + o + 8),
            ),
            _ => (0, 0, Q16_ONE),
        };
        if lay.is_rhw {
            let x = f32_at_q16(vdata, base);
            let y = f32_at_q16(vdata, base + 4);
            // Reject wild coordinates (garbage streams): a vertex far
            // off-screen would otherwise become a full-screen triangle.
            let lim_x = (WIDTH as i64) << 20; // 16 * WIDTH in Q16
            let lim_y = (HEIGHT as i64) << 20;
            if x < -lim_x
                || x > lim_x + ((WIDTH as i64) << 16)
                || y < -lim_y
                || y > lim_y + ((HEIGHT as i64) << 16)
            {
                return None;
            }
            let zq = f32_at_q16(vdata, base + 8).clamp(0, Q16_ONE);
            Some(ScreenVert {
                x,
                y,
                z: (zq * 65535) >> 16,
                u,
                v,
                iu: u,
                iv: v,
                invw: Q16_ONE,
                color,
                nx,
                ny,
                nz,
            })
        } else {
            let x = f32_at_q16(vdata, base);
            let y = f32_at_q16(vdata, base + 4);
            let z = f32_at_q16(vdata, base + 8);
            let clip = self.mvp.transform_pos(x, y, z);
            // Simple near-plane reject (avoids divide-by-zero / wrap behind camera).
            if clip[3] <= (Q16_ONE >> 6) {
                return None;
            }
            let half_w = self.vp_w << 15;
            let half_h = self.vp_h << 15;
            let sx = (self.vp_x << 16)
                + half_w
                + ((clip[0] as i128 * half_w as i128) / clip[3] as i128) as i64;
            let sy = (self.vp_y << 16) + half_h
                - ((clip[1] as i128 * half_h as i128) / clip[3] as i128) as i64;
            let sz = ((clip[2] as i128 * 65535) / clip[3] as i128) as i64;
            if sz < 0 || sz > 65535 {
                return None;
            }
            // Reject near-plane spike vertices projecting far off-screen;
            // unclipped, each would rasterize as a clamped full-screen tri.
            let lim_x = (WIDTH as i64) << 20;
            let lim_y = (HEIGHT as i64) << 20;
            if sx < -lim_x
                || sx > lim_x + (self.vp_w << 16)
                || sy < -lim_y
                || sy > lim_y + (self.vp_h << 16)
            {
                return None;
            }
            // Perspective-correct texcoords: interpolate u/w, v/w, 1/w.
            let invw = (((1i128 << 32) / clip[3] as i128).clamp(1, 1 << 26)) as i64;
            let uc = u.clamp(-(1 << 26), 1 << 26);
            let vc = v.clamp(-(1 << 26), 1 << 26);
            Some(ScreenVert {
                x: sx,
                y: sy,
                z: sz,
                u,
                v,
                iu: (uc as i128 * invw as i128 >> 16) as i64,
                iv: (vc as i128 * invw as i128 >> 16) as i64,
                invw,
                color,
                nx,
                ny,
                nz,
            })
        }
    }

    pub fn draw_prim_slice(
        &mut self,
        color_buf: &mut [u32],
        z_buf: &mut [u16],
        tex_pool: &[u32],
        ptype: u32,
        start_vert: u32,
        prim_count: u32,
        vdata: &[u8],
        stride: usize,
    ) {
        if stride < 12 || prim_count == 0 || prim_count > (1 << 18) {
            return;
        }
        self.draw_count = self.draw_count.wrapping_add(1);
        let lay = decode_fvf(self.cur_fvf);
        if !lay.is_rhw {
            self.ensure_mvp();
        }
        let s = start_vert as usize;
        for p in 0..prim_count as usize {
            let (i0, i1, i2) = match ptype {
                D3DPT_TRIANGLELIST => (s + p * 3, s + p * 3 + 1, s + p * 3 + 2),
                D3DPT_TRIANGLESTRIP => {
                    if p & 1 == 0 {
                        (s + p, s + p + 1, s + p + 2)
                    } else {
                        (s + p + 1, s + p, s + p + 2)
                    }
                }
                D3DPT_TRIANGLEFAN => (s, s + p + 1, s + p + 2),
                _ => return,
            };
            if lay.is_rhw {
                if let (Some(v0), Some(v1), Some(v2)) = (
                    self.fetch_vertex(vdata, stride, i0, lay),
                    self.fetch_vertex(vdata, stride, i1, lay),
                    self.fetch_vertex(vdata, stride, i2, lay),
                ) {
                    self.raster_tri(color_buf, z_buf, tex_pool, v0, v1, v2, true);
                }
            } else {
                self.clip_and_raster_3d(color_buf, z_buf, tex_pool, vdata, stride, lay, i0, i1, i2);
            }
        }
    }

    pub fn draw_indexed_prim_slice(
        &mut self,
        color_buf: &mut [u32],
        z_buf: &mut [u16],
        tex_pool: &[u32],
        ptype: u32,
        start_idx: u32,
        prim_count: u32,
        idata: &[u8],
        idx_32: bool,
        base_vert: i32,
        vdata: &[u8],
        stride: usize,
    ) {
        if stride < 12 || prim_count == 0 || prim_count > (1 << 18) {
            return;
        }
        self.draw_count = self.draw_count.wrapping_add(1);
        let lay = decode_fvf(self.cur_fvf);
        if !lay.is_rhw {
            self.ensure_mvp();
        }
        let read_idx = |pos: usize| -> Option<usize> {
            let raw = if idx_32 {
                let off = pos.checked_mul(4)?;
                if off + 4 > idata.len() {
                    return None;
                }
                u32_at(idata, off) as i64
            } else {
                let off = pos.checked_mul(2)?;
                if off + 2 > idata.len() {
                    return None;
                }
                u16_at(idata, off) as i64
            };
            let v = raw + base_vert as i64;
            if v < 0 {
                None
            } else {
                Some(v as usize)
            }
        };
        let s = start_idx as usize;
        for p in 0..prim_count as usize {
            let (p0, p1, p2) = match ptype {
                D3DPT_TRIANGLELIST => (s + p * 3, s + p * 3 + 1, s + p * 3 + 2),
                D3DPT_TRIANGLESTRIP => {
                    if p & 1 == 0 {
                        (s + p, s + p + 1, s + p + 2)
                    } else {
                        (s + p + 1, s + p, s + p + 2)
                    }
                }
                D3DPT_TRIANGLEFAN => (s, s + p + 1, s + p + 2),
                _ => return,
            };
            let (Some(i0), Some(i1), Some(i2)) = (read_idx(p0), read_idx(p1), read_idx(p2)) else {
                continue;
            };
            if i0 == i1 || i1 == i2 || i0 == i2 {
                continue;
            }
            if lay.is_rhw {
                if let (Some(v0), Some(v1), Some(v2)) = (
                    self.fetch_vertex(vdata, stride, i0, lay),
                    self.fetch_vertex(vdata, stride, i1, lay),
                    self.fetch_vertex(vdata, stride, i2, lay),
                ) {
                    self.raster_tri(color_buf, z_buf, tex_pool, v0, v1, v2, true);
                }
            } else {
                self.clip_and_raster_3d(color_buf, z_buf, tex_pool, vdata, stride, lay, i0, i1, i2);
            }
        }
    }

    pub fn draw_vb(
        &mut self,
        color_buf: &mut [u32],
        z_buf: &mut [u16],
        tex_pool: &[u32],
        vb_pool: &[u8],
        ptype: u32,
        start_vert: u32,
        prim_count: u32,
    ) {
        if self.cur_vb == 0 || self.cur_vb > MAX_BUFFERS {
            return;
        }
        let b = self.vbs[self.cur_vb - 1];
        if !b.used || b.pool_off + b.size > vb_pool.len() {
            return;
        }
        let tick = self.touch();
        self.vbs[self.cur_vb - 1].last_used = tick;
        let slice = &vb_pool[b.pool_off..b.pool_off + b.size];
        self.draw_prim_slice(
            color_buf,
            z_buf,
            tex_pool,
            ptype,
            start_vert,
            prim_count,
            slice,
            self.cur_stride,
        );
    }

    pub fn draw_indexed_vb(
        &mut self,
        color_buf: &mut [u32],
        z_buf: &mut [u16],
        tex_pool: &[u32],
        vb_pool: &[u8],
        ib_pool: &[u8],
        ptype: u32,
        start_idx: u32,
        prim_count: u32,
    ) {
        if self.cur_vb == 0
            || self.cur_vb > MAX_BUFFERS
            || self.cur_ib == 0
            || self.cur_ib > MAX_BUFFERS
        {
            return;
        }
        let vb = self.vbs[self.cur_vb - 1];
        let ib = self.ibs[self.cur_ib - 1];
        if !vb.used
            || !ib.used
            || vb.pool_off + vb.size > vb_pool.len()
            || ib.pool_off + ib.size > ib_pool.len()
        {
            return;
        }
        let tick = self.touch();
        self.vbs[self.cur_vb - 1].last_used = tick;
        self.ibs[self.cur_ib - 1].last_used = tick;
        let vslice = &vb_pool[vb.pool_off..vb.pool_off + vb.size];
        let islice = &ib_pool[ib.pool_off..ib.pool_off + ib.size];
        let idx_32 = ib.fmt == 102;
        self.draw_indexed_prim_slice(
            color_buf,
            z_buf,
            tex_pool,
            ptype,
            start_idx,
            prim_count,
            islice,
            idx_32,
            self.cur_base_vert,
            vslice,
            self.cur_stride,
        );
    }

    fn raster_tri(
        &mut self,
        color_buf: &mut [u32],
        z_buf: &mut [u16],
        tex_pool: &[u32],
        v0: ScreenVert,
        v1: ScreenVert,
        v2: ScreenVert,
        is_rhw: bool,
    ) {
        // Snap screen coordinates to integer pixels (Q16 -> px).
        let x0 = v0.x >> 16;
        let y0 = v0.y >> 16;
        let x1 = v1.x >> 16;
        let y1 = v1.y >> 16;
        let x2 = v2.x >> 16;
        let y2 = v2.y >> 16;

        let mut area = (x1 - x0) * (y2 - y0) - (y1 - y0) * (x2 - x0);
        if area == 0 {
            return;
        }
        // Original screen-space winding before reorder: area > 0 = CCW,
        // area < 0 = CW.
        let area_is_ccw = area > 0;
        let (a, b, c) = if area < 0 {
            area = -area;
            (v0, v2, v1)
        } else {
            (v0, v1, v2)
        };

        // Backface culling (D3DRS_CULLMODE): skip triangles facing away
        // from the camera to save fill-rate.
        match self.cull_mode {
            D3DCULL_NONE => {}
            D3DCULL_CW => {
                if !area_is_ccw {
                    return;
                }
            }
            D3DCULL_CCW => {
                if area_is_ccw {
                    return;
                }
            }
            _ => {}
        }

        // Mark the bound texture as frame-used so LRU eviction won't
        // discard a texture that is actively being rasterized this frame,
        // preventing cold cutscene textures from being evicted mid-frame
        // under pool thrash.
        if self.cur_tex > 0 && self.cur_tex <= MAX_TEXTURES {
            self.textures[self.cur_tex - 1].frame_used = true;
        }

        let (ax, ay) = (a.x >> 16, a.y >> 16);
        let (bx, by) = (b.x >> 16, b.y >> 16);
        let (cx, cy) = (c.x >> 16, c.y >> 16);

        // Clamp in signed space first: casting a negative max to usize
        // would wrap to a huge loop bound (a fully off-screen-left
        // triangle hung the rasterizer forever at the first 3D frame).
        let min_x_i = ax.min(bx).min(cx).max(0);
        let max_x_i = ax.max(bx).max(cx).min(WIDTH as i64 - 1);
        let min_y_i = ay.min(by).min(cy).max(0);
        let max_y_i = ay.max(by).max(cy).min(HEIGHT as i64 - 1);
        if min_x_i > max_x_i || min_y_i > max_y_i {
            return;
        }
        let min_x = min_x_i as usize;
        let max_x = max_x_i as usize;
        let min_y = min_y_i as usize;
        let max_y = max_y_i as usize;
        // Reject wildly degenerate huge off-screen triangles from unclipped near-plane spikes.
        if !is_rhw && ((max_x - min_x) > WIDTH && (max_y - min_y) > HEIGHT) {
            return;
        }
        self.tri_count = self.tri_count.wrapping_add(1);

        if self.cur_tex > 0 && self.cur_tex <= MAX_TEXTURES {
            let tick = self.touch();
            self.textures[self.cur_tex - 1].last_used = tick;
        }
        let tex = if self.cur_tex > 0 && self.cur_tex <= MAX_TEXTURES {
            let t = self.textures[self.cur_tex - 1];
            if t.used && t.pool_off + t.pool_len <= tex_pool.len() {
                Some((
                    t.w as i64,
                    t.h as i64,
                    &tex_pool[t.pool_off..t.pool_off + t.pool_len],
                ))
            } else {
                None
            }
        } else {
            None
        };

        let ca = [
            (a.color >> 24) & 0xFF,
            (a.color >> 16) & 0xFF,
            (a.color >> 8) & 0xFF,
            a.color & 0xFF,
        ];
        let cb = [
            (b.color >> 24) & 0xFF,
            (b.color >> 16) & 0xFF,
            (b.color >> 8) & 0xFF,
            b.color & 0xFF,
        ];
        let cc = [
            (c.color >> 24) & 0xFF,
            (c.color >> 16) & 0xFF,
            (c.color >> 8) & 0xFF,
            c.color & 0xFF,
        ];
        // Vertex lighting (D3DRS_LIGHTING): lit = ambient + max(0, N·L) * light,
        // then modulated by the vertex diffuse color. Pure integer; no FP.
        let (la, lb, lc) = if self.lighting_enabled {
            let ambient = [
                ((self.ambient >> 16) & 0xFF) as i64,
                ((self.ambient >> 8) & 0xFF) as i64,
                (self.ambient & 0xFF) as i64,
            ];
            let light_rgb = [255i64, 255, 255]; // default white directional light
            let (ldx, ldy, ldz) = (self.light_dir[0], self.light_dir[1], self.light_dir[2]);
            let dot = |nx: i64, ny: i64, nz: i64| {
                let d = (nx as i128 * ldx as i128
                    + ny as i128 * ldy as i128
                    + nz as i128 * ldz as i128)
                    >> 16;
                d.clamp(0, Q16_ONE as i128) as i64
            };
            let ia = dot(a.nx, a.ny, a.nz);
            let ib = dot(b.nx, b.ny, b.nz);
            let ic = dot(c.nx, c.ny, c.nz);
            // v = [A, R, G, B]: preserve alpha v[0], modulate RGB v[1..4].
            let lit = |v: &[u32; 4], int: i64| -> [u32; 4] {
                [
                    v[0],
                    ((v[1] as i64 * (ambient[0] + int * light_rgb[0] / Q16_ONE)) / 255)
                        .clamp(0, 255) as u32,
                    ((v[2] as i64 * (ambient[1] + int * light_rgb[1] / Q16_ONE)) / 255)
                        .clamp(0, 255) as u32,
                    ((v[3] as i64 * (ambient[2] + int * light_rgb[2] / Q16_ONE)) / 255)
                        .clamp(0, 255) as u32,
                ]
            };
            (lit(&ca, ia), lit(&cb, ib), lit(&cc, ic))
        } else {
            (ca, cb, cc)
        };
        if self.alpha_blend
            && self.src_blend == D3DBLEND_SRCALPHA
            && self.dst_blend == D3DBLEND_INVSRCALPHA
            && ca[0] == 0
            && cb[0] == 0
            && cc[0] == 0
        {
            return;
        }
        let flat_color = a.color == b.color && b.color == c.color;
        let use_z = self.z_enable && !is_rhw;
        let need_z = use_z || (self.z_write && !is_rhw);
        let dw0_dx = cy - by;
        let dw1_dx = ay - cy;
        let dw2_dx = by - ay;
        let dw0_dy = bx - cx;
        let dw1_dy = cx - ax;
        let dw2_dy = ax - bx;
        let x0_px = min_x as i64;
        let y0_px = min_y as i64;
        let mut w0_row = (cx - bx) * (y0_px - by) - (cy - by) * (x0_px - bx);
        let mut w1_row = (ax - cx) * (y0_px - cy) - (ay - cy) * (x0_px - cx);
        let mut w2_row = (bx - ax) * (y0_px - ay) - (by - ay) * (x0_px - ax);
        let (au, av, aw) = (
            a.iu.clamp(-(1i64 << 40), 1i64 << 40),
            a.iv.clamp(-(1i64 << 40), 1i64 << 40),
            a.invw.max(1),
        );
        let (bu, bv, bw) = (
            b.iu.clamp(-(1i64 << 40), 1i64 << 40),
            b.iv.clamp(-(1i64 << 40), 1i64 << 40),
            b.invw.max(1),
        );
        let (cu, cv, cw) = (
            c.iu.clamp(-(1i64 << 40), 1i64 << 40),
            c.iv.clamp(-(1i64 << 40), 1i64 << 40),
            c.invw.max(1),
        );
        // Note: edge step signs follow w(x+1,y) = w(x,y) - (y2-y1) and w(x,y+1) = w(x,y) + (x2-x1).
        let (sw0_dx, sw1_dx, sw2_dx) = (-dw0_dx, -dw1_dx, -dw2_dx);
        let (sw0_dy, sw1_dy, sw2_dy) = (-dw0_dy, -dw1_dy, -dw2_dy);
        // Incremental attribute interpolation: one i128 division per
        // attribute per axis per triangle up front, then per-pixel adds
        // only (replaces 3 barycentric multiplies per attribute per pixel).
        let area_i = area as i128;
        let has_tex = tex.is_some();
        // Perspective-correct: interpolate iu=u/w, iv=v/w, iw=1/w and
        // divide per pixel (skipped for RHW where iw == 1 everywhere).
        let (du_dx, dv_dx, dw_dx, du_dy, dv_dy, dw_dy) = if has_tex {
            (
                interp3(area_i, sw0_dx, sw1_dx, sw2_dx, au, bu, cu),
                interp3(area_i, sw0_dx, sw1_dx, sw2_dx, av, bv, cv),
                interp3(area_i, sw0_dx, sw1_dx, sw2_dx, aw, bw, cw),
                interp3(area_i, sw0_dy, sw1_dy, sw2_dy, au, bu, cu),
                interp3(area_i, sw0_dy, sw1_dy, sw2_dy, av, bv, cv),
                interp3(area_i, sw0_dy, sw1_dy, sw2_dy, aw, bw, cw),
            )
        } else {
            (0, 0, 0, 0, 0, 0)
        };
        let (mut u_row, mut v_row, mut w_row) = if has_tex {
            (
                interp3(area_i, w0_row, w1_row, w2_row, au, bu, cu),
                interp3(area_i, w0_row, w1_row, w2_row, av, bv, cv),
                interp3(area_i, w0_row, w1_row, w2_row, aw, bw, cw),
            )
        } else {
            (0, 0, Q16_ONE)
        };
        // Z in Q16 (z<<16) so slow depth gradients keep sub-texel precision.
        let (za, zb, zc) = ((a.z << 16), (b.z << 16), (c.z << 16));
        let (dz_dx, dz_dy) = if need_z {
            (
                interp3(area_i, sw0_dx, sw1_dx, sw2_dx, za, zb, zc),
                interp3(area_i, sw0_dy, sw1_dy, sw2_dy, za, zb, zc),
            )
        } else {
            (0, 0)
        };
        let mut z_row: i64 = if need_z {
            interp3(area_i, w0_row, w1_row, w2_row, za, zb, zc)
        } else {
            0
        };
        // Vertex color channels in Q16 (chan<<16), skipped when flat.
        let mut col_row = [0i64; 4];
        let mut dcol_dx = [0i64; 4];
        let mut dcol_dy = [0i64; 4];
        if !flat_color {
            for ch in 0..4 {
                let (va, vb_, vc) = (
                    (la[ch] as i64) << 16,
                    (lb[ch] as i64) << 16,
                    (lc[ch] as i64) << 16,
                );
                col_row[ch] = interp3(area_i, w0_row, w1_row, w2_row, va, vb_, vc);
                dcol_dx[ch] = interp3(area_i, sw0_dx, sw1_dx, sw2_dx, va, vb_, vc);
                dcol_dy[ch] = interp3(area_i, sw0_dy, sw1_dy, sw2_dy, va, vb_, vc);
            }
        }
        for py in min_y..=max_y {
            let row_off = py * WIDTH;
            let mut w0 = w0_row;
            let mut w1 = w1_row;
            let mut w2 = w2_row;
            let mut u_cur = u_row;
            let mut v_cur = v_row;
            let mut iw_cur = w_row;
            let mut z_cur = z_row;
            let mut col_cur = col_row;
            for px in min_x..=max_x {
                if (w0 | w1 | w2) >= 0 {
                    let idx = row_off + px;
                    let z16 = if need_z {
                        (z_cur >> 16).clamp(0, 65535) as u16
                    } else {
                        0
                    };
                    if !use_z || Self::cmp_pass(self.z_func, z16 as u32, z_buf[idx] as u32) {
                        let (mut sa, mut sr, mut sg, mut sb) = if flat_color {
                            (la[0], la[1], la[2], la[3])
                        } else {
                            (
                                (col_cur[0] >> 16).clamp(0, 255) as u32,
                                (col_cur[1] >> 16).clamp(0, 255) as u32,
                                (col_cur[2] >> 16).clamp(0, 255) as u32,
                                (col_cur[3] >> 16).clamp(0, 255) as u32,
                            )
                        };
                        if let Some((tw, th, tdata)) = tex {
                            let (uu, vv) = if is_rhw {
                                (u_cur, v_cur)
                            } else {
                                let iw = iw_cur.max(1);
                                let inv_iw = (1i64 << 32) / iw;
                                ((u_cur * inv_iw) >> 16, (v_cur * inv_iw) >> 16)
                            };
                            let tx = (((uu & 0xFFFF) * tw) >> 16) as usize;
                            let ty = (((vv & 0xFFFF) * th) >> 16) as usize;
                            let texel = tdata[ty * tw as usize + tx];
                            sa = div255(sa * ((texel >> 24) & 0xFF));
                            sr = div255(sr * ((texel >> 16) & 0xFF));
                            sg = div255(sg * ((texel >> 8) & 0xFF));
                            sb = div255(sb * (texel & 0xFF));
                        }
                        if !self.alpha_test || Self::cmp_pass(self.alpha_func, sa, self.alpha_ref as u32) {
                            let out_rgb = if self.alpha_blend {
                                let dst = color_buf[idx];
                                let dr = (dst >> 16) & 0xFF;
                                let dg = (dst >> 8) & 0xFF;
                                let db = dst & 0xFF;
                                let (rr, gg, bb) = match (self.src_blend, self.dst_blend) {
                                    (D3DBLEND_ONE, D3DBLEND_ONE) => (
                                        (sr + dr).min(255),
                                        (sg + dg).min(255),
                                        (sb + db).min(255),
                                    ),
                                    (D3DBLEND_SRCALPHA, D3DBLEND_ONE) => (
                                        (div255(sr * sa) + dr).min(255),
                                        (div255(sg * sa) + dg).min(255),
                                        (div255(sb * sa) + db).min(255),
                                    ),
                                    (D3DBLEND_ZERO, D3DBLEND_SRCCOLOR)
                                    | (D3DBLEND_DESTCOLOR, D3DBLEND_ZERO) => (
                                        div255(sr * dr),
                                        div255(sg * dg),
                                        div255(sb * db),
                                    ),
                                    (D3DBLEND_DESTCOLOR, D3DBLEND_SRCCOLOR) => (
                                        (div255(sr * dr) * 2).min(255),
                                        (div255(sg * dg) * 2).min(255),
                                        (div255(sb * db) * 2).min(255),
                                    ),
                                    (D3DBLEND_ONE, D3DBLEND_INVSRCALPHA) => (
                                        (sr + div255(dr * (255 - sa))).min(255),
                                        (sg + div255(dg * (255 - sa))).min(255),
                                        (sb + div255(db * (255 - sa))).min(255),
                                    ),
                                    _ => (
                                        div255(sr * sa + dr * (255 - sa)).min(255),
                                        div255(sg * sa + dg * (255 - sa)).min(255),
                                        div255(sb * sa + db * (255 - sa)).min(255),
                                    ),
                                };
                                (rr << 16) | (gg << 8) | bb
                            } else {
                                (sr << 16) | (sg << 8) | sb
                            };
                            color_buf[idx] = out_rgb;
                            if self.z_write && !is_rhw {
                                z_buf[idx] = z16;
                            }
                        }
                    }
                }
                w0 += sw0_dx;
                w1 += sw1_dx;
                w2 += sw2_dx;
                u_cur += du_dx;
                v_cur += dv_dx;
                iw_cur += dw_dx;
                z_cur += dz_dx;
                if !flat_color {
                    col_cur[0] += dcol_dx[0];
                    col_cur[1] += dcol_dx[1];
                    col_cur[2] += dcol_dx[2];
                    col_cur[3] += dcol_dx[3];
                }
            }
            w0_row += sw0_dy;
            w1_row += sw1_dy;
            w2_row += sw2_dy;
            u_row += du_dy;
            v_row += dv_dy;
            w_row += dw_dy;
            z_row += dz_dy;
            if !flat_color {
                for ch in 0..4 {
                    col_row[ch] += dcol_dy[ch];
                }
            }
        }
    }

    /// Return `(cur_fvf, cur_tex, src_w, src_h, fmt, alpha_blend, alpha_test, alpha_ref, src_blend, dst_blend)` for diagnostics.
    pub fn debug_state(&self) -> (u32, usize, u32, u32, u32, bool, bool, u8, u32, u32) {
        let (sw, sh, fmt) = if self.cur_tex > 0 && self.cur_tex <= MAX_TEXTURES {
            let t = self.textures[self.cur_tex - 1];
            (t.src_w, t.src_h, t.fmt)
        } else {
            (0, 0, 0)
        };
        (
            self.cur_fvf,
            self.cur_tex,
            sw,
            sh,
            fmt,
            self.alpha_blend,
            self.alpha_test,
            self.alpha_ref,
            self.src_blend,
            self.dst_blend,
        )
    }

    /// Inspect current VB first 4 vertices (hex raw u32s) and bound texture alpha/sample stats.
    pub fn debug_vb_and_tex(
        &self,
        vb_pool: &[u8],
        tex_pool: &[u32],
        start_vert: u32,
    ) -> ([u32; 7], usize, u32) {
        let mut v = [0u32; 7];
        if self.cur_vb > 0 && self.cur_vb <= MAX_BUFFERS {
            let b = self.vbs[self.cur_vb - 1];
            let base = b.pool_off + start_vert as usize * self.cur_stride;
            if b.used && base + 28 <= vb_pool.len() {
                for i in 0..7 {
                    v[i] = u32_at(vb_pool, base + i * 4);
                }
            }
        }
        let mut nz_a = 0usize;
        let mut sample = 0u32;
        if self.cur_tex > 0 && self.cur_tex <= MAX_TEXTURES {
            let t = self.textures[self.cur_tex - 1];
            if t.used && t.pool_off + t.pool_len <= tex_pool.len() {
                let s = &tex_pool[t.pool_off..t.pool_off + t.pool_len];
                for &px in s {
                    if (px >> 24) != 0 {
                        if sample == 0 {
                            sample = px;
                        }
                        nz_a += 1;
                    }
                }
            }
        }
        (v, nz_a, sample)
    }

    /// Blit the `640×480` color buffer centered at 4:3 (`1066×800`) into a
    /// `32bpp` GOP framebuffer (nearest-neighbor, integer-only, zero alloc),
    /// clearing letterbox margins to black.
    pub fn present_to_gop(
        &mut self,
        color_buf: &[u32],
        fb: &mut [u8],
        fb_w: usize,
        fb_h: usize,
        fb_pitch: usize,
    ) {
        self.present_count = self.present_count.wrapping_add(1);
        if fb_w == 0 || fb_h == 0 || color_buf.len() < WIDTH * HEIGHT {
            return;
        }
        // Preserve 4:3 aspect ratio fitted inside (fb_w, fb_h).
        let (dst_w, dst_h) = if fb_w * HEIGHT > fb_h * WIDTH {
            ((fb_h * WIDTH) / HEIGHT, fb_h)
        } else {
            (fb_w, (fb_w * HEIGHT) / WIDTH)
        };
        let ox = (fb_w - dst_w) / 2;
        let oy = (fb_h - dst_h) / 2;
        let clear_margins = self.present_count <= 2 || self.present_count % 60 == 0;
        if clear_margins {
            for y in 0..fb_h {
                let row_off = y * fb_pitch;
                if row_off + fb_w * 4 > fb.len() {
                    break;
                }
                let row = unsafe {
                    // SAFETY: row_off is 4-byte aligned (pitch % 4 == 0) and bounded above.
                    core::slice::from_raw_parts_mut(fb.as_mut_ptr().add(row_off) as *mut u32, fb_w)
                };
                if y < oy || y >= oy + dst_h {
                    row.fill(0);
                } else {
                    row[..ox].fill(0);
                    if ox + dst_w < fb_w {
                        row[ox + dst_w..fb_w].fill(0);
                    }
                }
            }
        }
        // Precompute x-mapping once per present (supports up to 1920px wide GOP).
        let mut x_map = [0u16; 1920];
        let max_dw = dst_w.min(x_map.len());
        for dx in 0..max_dw {
            x_map[dx] = ((dx * WIDTH) / dst_w) as u16;
        }
        for dy in 0..dst_h {
            let sy = (dy * HEIGHT) / dst_h;
            let src_row = &color_buf[sy * WIDTH..sy * WIDTH + WIDTH];
            let dst_off = (oy + dy) * fb_pitch + ox * 4;
            if dst_off + max_dw * 4 > fb.len() {
                break;
            }
            let dst_u32 = unsafe {
                // SAFETY: dst_off is 4-byte aligned (ox*4 and pitch % 4 == 0
                // validated at FramebufferInfo creation) and bounded above.
                core::slice::from_raw_parts_mut(fb.as_mut_ptr().add(dst_off) as *mut u32, max_dw)
            };
            for dx in 0..max_dw {
                dst_u32[dx] = src_row[x_map[dx] as usize];
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::vec;

    #[test]
    fn f32_bits_decode_accuracy() {
        assert_eq!(f32_bits_to_q16(0.0f32.to_bits()), 0);
        assert_eq!(f32_bits_to_q16(1.0f32.to_bits()), Q16_ONE);
        assert_eq!(f32_bits_to_q16((-2.5f32).to_bits()), -(Q16_ONE * 5 / 2));
        assert_eq!(f32_bits_to_q16(640.0f32.to_bits()), 640 * Q16_ONE);
        assert_eq!(f32_bits_to_q16(0.5f32.to_bits()), Q16_ONE / 2);
    }

    #[test]
    fn draw_2d_textured_quad_and_alpha_blend() {
        let mut st = D3d8State::new();
        let mut color = vec![0u32; WIDTH * HEIGHT];
        let mut z = vec![0u16; WIDTH * HEIGHT];
        let mut tex_pool = vec![0u32; 64];
        st.clear(
            &mut color,
            &mut z,
            D3DCLEAR_TARGET | D3DCLEAR_ZBUFFER,
            0x0010_2030,
            1.0f32.to_bits(),
        );
        assert_eq!(color[0], 0x0010_2030);
        assert_eq!(z[0], 65535);

        let tid = st.create_texture(tex_pool.len(), 2, 2, D3DFMT_A8R8G8B8);
        assert_eq!(tid, 1);
        let mut tbytes = vec![0u8; 16];
        for px in 0..4 {
            tbytes[px * 4..px * 4 + 4].copy_from_slice(&0xFFFF_0000u32.to_le_bytes());
        }
        st.upload_texture(&mut tex_pool, tid, &tbytes);
        st.set_texture(0, tid);
        st.set_fvf(D3DFVF_XYZRHW | D3DFVF_DIFFUSE | 0x100);

        let verts = [
            (
                10.0f32,
                10.0f32,
                0.5f32,
                1.0f32,
                0xFFFF_FFFFu32,
                0.0f32,
                0.0f32,
            ),
            (50.0, 10.0, 0.5, 1.0, 0xFFFF_FFFF, 1.0, 0.0),
            (50.0, 50.0, 0.5, 1.0, 0xFFFF_FFFF, 1.0, 1.0),
            (10.0, 50.0, 0.5, 1.0, 0xFFFF_FFFF, 0.0, 1.0),
        ];
        let mut vb = vec![0u8; 4 * 28];
        for (i, v) in verts.iter().enumerate() {
            let o = i * 28;
            vb[o..o + 4].copy_from_slice(&v.0.to_le_bytes());
            vb[o + 4..o + 8].copy_from_slice(&v.1.to_le_bytes());
            vb[o + 8..o + 12].copy_from_slice(&v.2.to_le_bytes());
            vb[o + 12..o + 16].copy_from_slice(&v.3.to_le_bytes());
            vb[o + 16..o + 20].copy_from_slice(&v.4.to_le_bytes());
            vb[o + 20..o + 24].copy_from_slice(&v.5.to_le_bytes());
            vb[o + 24..o + 28].copy_from_slice(&v.6.to_le_bytes());
        }
        st.draw_prim_slice(
            &mut color,
            &mut z,
            &tex_pool,
            D3DPT_TRIANGLEFAN,
            0,
            2,
            &vb,
            28,
        );
        assert_eq!(color[25 * WIDTH + 25], 0x00FF_0000);
        assert_eq!(color[0], 0x0010_2030);
    }

    #[test]
    fn draw_3d_zbuffer_orders_triangles() {
        let mut st = D3d8State::new();
        let mut color = vec![0u32; WIDTH * HEIGHT];
        let mut z = vec![0u16; WIDTH * HEIGHT];
        let tex_pool = vec![0u32; 4];
        st.clear(
            &mut color,
            &mut z,
            D3DCLEAR_TARGET | D3DCLEAR_ZBUFFER,
            0,
            1.0f32.to_bits(),
        );
        st.set_fvf(D3DFVF_XYZ | D3DFVF_DIFFUSE);
        // Identity MVP maps [-1..1] directly to screen.
        let mut vb = vec![0u8; 6 * 16];
        let tris = [
            // Near green triangle (z = 0.2)
            (-0.5f32, -0.5f32, 0.2f32, 0xFF00_FF00u32),
            (0.5, -0.5, 0.2, 0xFF00_FF00),
            (0.0, 0.5, 0.2, 0xFF00_FF00),
            // Far red triangle (z = 0.8) drawn AFTER green; must lose Z-test.
            (-0.5, -0.5, 0.8, 0xFFFF_0000),
            (0.5, -0.5, 0.8, 0xFFFF_0000),
            (0.0, 0.5, 0.8, 0xFFFF_0000),
        ];
        for (i, t) in tris.iter().enumerate() {
            let o = i * 16;
            vb[o..o + 4].copy_from_slice(&t.0.to_le_bytes());
            vb[o + 4..o + 8].copy_from_slice(&t.1.to_le_bytes());
            vb[o + 8..o + 12].copy_from_slice(&t.2.to_le_bytes());
            vb[o + 12..o + 16].copy_from_slice(&t.3.to_le_bytes());
        }
        st.draw_prim_slice(
            &mut color,
            &mut z,
            &tex_pool,
            D3DPT_TRIANGLELIST,
            0,
            2,
            &vb,
            16,
        );
        assert_eq!(color[240 * WIDTH + 320], 0x0000_FF00);
    }

    #[test]
    fn dxt1_decode_block() {
        let block = [0x00, 0xF8, 0x1F, 0x00, 0x00, 0x00, 0x00, 0x00]; // c0=red, c1=blue, all idx 0
        let mut out = [0u32; 16];
        decode_dxt_color_block(&block, &mut out, true);
        assert_eq!(out[0], 0xFFFF_0000);
    }

    fn solid_tex_bytes(w: usize, h: usize, argb: u32) -> vec::Vec<u8> {
        let mut b = vec![0u8; w * h * 4];
        for px in b.chunks_exact_mut(4) {
            px.copy_from_slice(&argb.to_le_bytes());
        }
        b
    }

    fn quad_vb() -> vec::Vec<u8> {
        let verts = [
            (
                10.0f32,
                10.0f32,
                0.5f32,
                1.0f32,
                0xFFFF_FFFFu32,
                0.0f32,
                0.0f32,
            ),
            (50.0, 10.0, 0.5, 1.0, 0xFFFF_FFFF, 1.0, 0.0),
            (50.0, 50.0, 0.5, 1.0, 0xFFFF_FFFF, 1.0, 1.0),
            (10.0, 50.0, 0.5, 1.0, 0xFFFF_FFFF, 0.0, 1.0),
        ];
        let mut vb = vec![0u8; 4 * 28];
        for (i, v) in verts.iter().enumerate() {
            let o = i * 28;
            vb[o..o + 4].copy_from_slice(&v.0.to_le_bytes());
            vb[o + 4..o + 8].copy_from_slice(&v.1.to_le_bytes());
            vb[o + 8..o + 12].copy_from_slice(&v.2.to_le_bytes());
            vb[o + 12..o + 16].copy_from_slice(&v.3.to_le_bytes());
            vb[o + 16..o + 20].copy_from_slice(&v.4.to_le_bytes());
            vb[o + 20..o + 24].copy_from_slice(&v.5.to_le_bytes());
            vb[o + 24..o + 28].copy_from_slice(&v.6.to_le_bytes());
        }
        vb
    }

    #[test]
    fn texture_pool_never_wraps_over_actively_drawn_texture() {
        // Regression: the old bump allocator reset tex_cursor to 0 when the
        // pool filled, silently overwriting live early textures (splash /
        // font) with later world textures. The free-list allocator evicts
        // cold textures instead; a texture drawn every round stays intact.
        let mut st = D3d8State::new();
        let mut color = vec![0u32; WIDTH * HEIGHT];
        let mut z = vec![0u16; WIDTH * HEIGHT];
        let mut tex_pool = vec![0u32; 16384];
        let vb = quad_vb();
        st.set_fvf(D3DFVF_XYZRHW | D3DFVF_DIFFUSE | 0x100);

        let a = st.create_texture(tex_pool.len(), 64, 64, D3DFMT_A8R8G8B8);
        assert_ne!(a, 0);
        st.upload_texture(&mut tex_pool, a, &solid_tex_bytes(64, 64, 0xFFFF_0000));

        for i in 0..200u32 {
            let t = st.create_texture(tex_pool.len(), 64, 64, D3DFMT_A8R8G8B8);
            assert_ne!(t, 0, "texture {i} must succeed via LRU eviction");
            st.upload_texture(&mut tex_pool, t, &solid_tex_bytes(64, 64, 0xFF00_0000 | i));
            // Keep A hot, as the loading splash / font do each frame.
            st.set_texture(0, a);
            st.draw_prim_slice(
                &mut color,
                &mut z,
                &tex_pool,
                D3DPT_TRIANGLEFAN,
                0,
                2,
                &vb,
                28,
            );
        }

        st.clear(&mut color, &mut z, D3DCLEAR_TARGET, 0, 1.0f32.to_bits());
        st.set_texture(0, a);
        st.draw_prim_slice(
            &mut color,
            &mut z,
            &tex_pool,
            D3DPT_TRIANGLEFAN,
            0,
            2,
            &vb,
            28,
        );
        assert_eq!(
            color[25 * WIDTH + 25],
            0x00FF_0000,
            "hot texture A corrupted by pool reuse"
        );
    }

    #[test]
    fn perspective_correct_uv_beats_affine() {
        // Projection w=z: near edge AB (w=2) vs far apex C (w=4). At screen
        // (320,240) barycentric (0.25, 0.25, 0.5): affine u=0.75 (texel 3,
        // white) but perspective u=0.667 (texel 2, green) must win.
        let mut st = D3d8State::new();
        let mut color = vec![0u32; WIDTH * HEIGHT];
        let mut z = vec![0u16; WIDTH * HEIGHT];
        let mut tex_pool = vec![0u32; 16];
        let tid = st.create_texture(tex_pool.len(), 4, 1, D3DFMT_A8R8G8B8);
        assert_ne!(tid, 0);
        let texels = [0xFF00_0000u32, 0xFFFF_0000, 0xFF00_FF00, 0xFFFF_FFFF];
        let mut tb = vec![0u8; 16];
        for (i, t) in texels.iter().enumerate() {
            tb[i * 4..i * 4 + 4].copy_from_slice(&t.to_le_bytes());
        }
        st.upload_texture(&mut tex_pool, tid, &tb);
        st.set_texture(0, tid);
        st.set_fvf(D3DFVF_XYZ | 0x100);
        let mut proj = [0f32; 16];
        proj[0] = 1.0;
        proj[5] = 1.0;
        proj[10] = 1.0;
        proj[11] = 1.0; // w = z
        let mut pb = vec![0u8; 64];
        for (i, f) in proj.iter().enumerate() {
            pb[i * 4..i * 4 + 4].copy_from_slice(&f.to_le_bytes());
        }
        st.set_transform(D3DTS_PROJECTION, &pb);
        // stride 20: xyz + uv
        let verts: [(f32, f32, f32, f32, f32); 3] = [
            (-2.0f32, -2.0, 2.0, 0.0f32, 0.0),
            (2.0, -2.0, 2.0, 1.0, 0.0),
            (0.0, 4.0, 4.0, 1.0, 1.0),
        ];
        let mut vb = vec![0u8; 3 * 20];
        for (i, v) in verts.iter().enumerate() {
            let o = i * 20;
            vb[o..o + 4].copy_from_slice(&v.0.to_le_bytes());
            vb[o + 4..o + 8].copy_from_slice(&v.1.to_le_bytes());
            vb[o + 8..o + 12].copy_from_slice(&v.2.to_le_bytes());
            vb[o + 12..o + 16].copy_from_slice(&v.3.to_le_bytes());
            vb[o + 16..o + 20].copy_from_slice(&v.4.to_le_bytes());
        }
        st.clear(&mut color, &mut z, D3DCLEAR_ZBUFFER, 0, 1.0f32.to_bits());
        st.draw_prim_slice(
            &mut color,
            &mut z,
            &tex_pool,
            D3DPT_TRIANGLELIST,
            0,
            1,
            &vb,
            20,
        );
        assert_eq!(
            color[240 * WIDTH + 320],
            0x0000_FF00,
            "perspective-correct texel 2 (green)"
        );
    }

    #[test]
    fn fully_offscreen_triangles_are_rejected_not_hung() {
        // Regression: negative max_x/max_y cast to usize wrapped the pixel
        // loop bound to ~2^64, hanging on the first 3D gameplay frame.
        let mut st = D3d8State::new();
        let mut color = vec![0x0011_2233u32; WIDTH * HEIGHT];
        let mut z = vec![0u16; WIDTH * HEIGHT];
        let tex_pool = vec![0u32; 4];
        st.set_fvf(D3DFVF_XYZRHW | D3DFVF_DIFFUSE);
        // Entirely left of screen and entirely above screen.
        let mut vb = vec![0u8; 6 * 20];
        let tris = [
            (-100.0f32, 10.0f32, 0.5f32, 1.0f32, 0xFFFF_0000u32),
            (-10.0, 10.0, 0.5, 1.0, 0xFFFF_0000),
            (-50.0, 100.0, 0.5, 1.0, 0xFFFF_0000),
            (10.0, -100.0, 0.5, 1.0, 0xFF00_FF00),
            (100.0, -10.0, 0.5, 1.0, 0xFF00_FF00),
            (50.0, -50.0, 0.5, 1.0, 0xFF00_FF00),
        ];
        for (i, t) in tris.iter().enumerate() {
            let o = i * 20; // XYZRHW + diffuse = 5 floats/dwords
            vb[o..o + 4].copy_from_slice(&t.0.to_le_bytes());
            vb[o + 4..o + 8].copy_from_slice(&t.1.to_le_bytes());
            vb[o + 8..o + 12].copy_from_slice(&t.2.to_le_bytes());
            vb[o + 12..o + 16].copy_from_slice(&t.3.to_le_bytes());
            vb[o + 16..o + 20].copy_from_slice(&t.4.to_le_bytes());
        }
        st.draw_prim_slice(
            &mut color,
            &mut z,
            &tex_pool,
            D3DPT_TRIANGLELIST,
            0,
            2,
            &vb,
            20,
        );
        assert!(
            color.iter().all(|&p| p == 0x0011_2233),
            "off-screen tris must not draw"
        );
        // Partially off-screen triangle still draws its visible part.
        let mut vb2 = vec![0u8; 3 * 20];
        let tri2 = [
            (-50.0f32, 100.0f32, 0.5f32, 1.0f32, 0xFFFF_FFFFu32),
            (100.0, 100.0, 0.5, 1.0, 0xFFFF_FFFF),
            (25.0, 200.0, 0.5, 1.0, 0xFFFF_FFFF),
        ];
        for (i, t) in tri2.iter().enumerate() {
            let o = i * 20;
            vb2[o..o + 4].copy_from_slice(&t.0.to_le_bytes());
            vb2[o + 4..o + 8].copy_from_slice(&t.1.to_le_bytes());
            vb2[o + 8..o + 12].copy_from_slice(&t.2.to_le_bytes());
            vb2[o + 12..o + 16].copy_from_slice(&t.3.to_le_bytes());
            vb2[o + 16..o + 20].copy_from_slice(&t.4.to_le_bytes());
        }
        st.set_texture(0, 0);
        st.draw_prim_slice(
            &mut color,
            &mut z,
            &tex_pool,
            D3DPT_TRIANGLELIST,
            0,
            1,
            &vb2,
            20,
        );
        assert_eq!(
            color[120 * WIDTH + 25],
            0x00FF_FFFF,
            "visible part must draw"
        );
    }

    #[test]
    fn upload_downscale_mapping_is_exact_nearest() {
        // 512x2 source caps to 256x1; incremental sx must equal floor(dx*sw/dw).
        let mut st = D3d8State::new();
        let mut tex_pool = vec![0u32; 4096];
        let tid = st.create_texture(tex_pool.len(), 512, 2, D3DFMT_A8R8G8B8);
        assert_ne!(tid, 0);
        let mut src = vec![0u8; 512 * 2 * 4];
        for y in 0..2usize {
            for x in 0..512usize {
                let v = 0xFF00_0000u32 | ((y * 512 + x) as u32);
                src[(y * 512 + x) * 4..(y * 512 + x) * 4 + 4].copy_from_slice(&v.to_le_bytes());
            }
        }
        st.upload_texture(&mut tex_pool, tid, &src);
        let slot = st.textures[(tid - 1) as usize];
        assert_eq!((slot.w, slot.h), (256, 1));
        let base = slot.pool_off;
        for dx in [0u32, 1, 2, 127, 255] {
            let expect = 0xFF00_0000 | (dx * 2);
            assert_eq!(tex_pool[base + dx as usize], expect, "dx={dx}");
        }
    }

    #[test]
    fn create_texture_never_fails_under_pressure() {
        // Regression: returning handle 0 under streaming pressure made the
        // guest CreateTexture stub fail without writing *ppTex; RenderWare
        // then dereferenced a NULL raster (#PF NULL+0xd at 0x5abd80).
        let mut st = D3d8State::new();
        let tex_pool = vec![0u32; 4096];
        for i in 0..600 {
            let t = st.create_texture(tex_pool.len(), 64, 64, D3DFMT_A8R8G8B8);
            assert_ne!(t, 0, "create {i} must succeed via eviction/shrink");
        }
    }

    #[test]
    fn bound_vb_is_never_evicted() {
        let mut st = D3d8State::new();
        let mut vb_pool = vec![0u8; 256];
        let a = st.create_vb(vb_pool.len(), 64);
        assert_ne!(a, 0);
        st.upload_vb(&mut vb_pool, a, 0, &[0xAA; 64]);
        st.set_stream(0, a, 20);
        for _ in 0..50 {
            let t = st.create_vb(vb_pool.len(), 64);
            assert_ne!(t, 0);
            st.upload_vb(&mut vb_pool, t, 0, &[0xBB; 64]);
        }
        let slot = st.vbs[(a - 1) as usize];
        assert!(slot.used, "bound VB must survive eviction pressure");
        assert!(vb_pool[slot.pool_off..slot.pool_off + 64]
            .iter()
            .all(|&b| b == 0xAA));
    }

    #[test]
    fn vb_pool_reuses_evicted_blocks_without_wrap() {
        let mut st = D3d8State::new();
        let mut vb_pool = vec![0u8; 256];
        let a = st.create_vb(vb_pool.len(), 64);
        assert_ne!(a, 0);
        st.upload_vb(&mut vb_pool, a, 0, &[0xAA; 64]);
        for _ in 0..100 {
            let t = st.create_vb(vb_pool.len(), 64);
            assert_ne!(t, 0);
            st.upload_vb(&mut vb_pool, t, 0, &[0xBB; 64]);
            st.upload_vb(&mut vb_pool, a, 0, &[0xAA; 64]); // keep A hot
        }
        let slot = st.vbs[(a - 1) as usize];
        assert!(slot.used);
        assert!(vb_pool[slot.pool_off..slot.pool_off + 64]
            .iter()
            .all(|&b| b == 0xAA));
    }
}
