//! Software Direct3D 9 fixed-function frontend (`d3d9.dll` core) for
//! RenderWare 3.6 (`gta_sa.exe`), reusing `win32k::d3d8_sw`'s optimized
//! pure-integer clipped triangle/Z-buffer/DXT1-5 rasterizer.
//!
//! Fixed-function caps strategy: reports `VertexShaderVersion = 0` and
//! `PixelShaderVersion = 0` with full multitexture, DXT1/3/5, and
//! `D24S8`/`D16` depth format support so RenderWare 3.6 selects its fast
//! fixed-function pipeline cleanly.

#![allow(dead_code)]

use crate::d3d8_sw::D3d8State;

/// Canonical D3D9 format FourCC / enum codes (ref `d3d9types.h`).
pub mod d3d9_fmt {
    pub const UNKNOWN: u32 = 0;
    pub const R8G8B8: u32 = 20;
    pub const A8R8G8B8: u32 = 21;
    pub const X8R8G8B8: u32 = 22;
    pub const R5G6B5: u32 = 23;
    pub const A1R5G5B5: u32 = 25;
    pub const A4R4G4B4: u32 = 26;
    pub const D16: u32 = 80;
    pub const D24S8: u32 = 75;
    pub const DXT1: u32 = u32::from_le_bytes(*b"DXT1");
    pub const DXT3: u32 = u32::from_le_bytes(*b"DXT3");
    pub const DXT5: u32 = u32::from_le_bytes(*b"DXT5");
}

/// D3D9 sampler state indices (ref `D3DSAMPLERSTATETYPE`).
pub mod d3d9_samp {
    pub const ADDRESSU: u32 = 1;
    pub const ADDRESSV: u32 = 2;
    pub const ADDRESSW: u32 = 3;
    pub const MAGFILTER: u32 = 5;
    pub const MINFILTER: u32 = 6;
    pub const MIPFILTER: u32 = 7;
}

/// Fixed-function D3D9 capabilities reported to RenderWare 3.6.
#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct D3d9Caps {
    pub vertex_shader_version: u32,
    pub pixel_shader_version: u32,
    pub max_simultaneous_textures: u32,
    pub max_texture_blend_stages: u32,
    pub max_texture_width: u32,
    pub max_texture_height: u32,
    pub max_primitive_count: u32,
    pub max_vertex_index: u32,
    pub max_active_lights: u32,
    pub supports_dxt1_3_5: bool,
    pub supports_d24s8: bool,
}

impl D3d9Caps {
    pub const fn fixed_function_default() -> Self {
        Self {
            vertex_shader_version: 0,
            pixel_shader_version: 0,
            max_simultaneous_textures: 2,
            max_texture_blend_stages: 2,
            max_texture_width: 1024,
            max_texture_height: 1024,
            max_primitive_count: 65535,
            max_vertex_index: 65535,
            max_active_lights: 8,
            supports_dxt1_3_5: true,
            supports_d24s8: true,
        }
    }

    pub const fn check_device_format(fmt: u32) -> bool {
        matches!(
            fmt,
            d3d9_fmt::A8R8G8B8
                | d3d9_fmt::X8R8G8B8
                | d3d9_fmt::R5G6B5
                | d3d9_fmt::A1R5G5B5
                | d3d9_fmt::A4R4G4B4
                | d3d9_fmt::D16
                | d3d9_fmt::D24S8
                | d3d9_fmt::DXT1
                | d3d9_fmt::DXT3
                | d3d9_fmt::DXT5
        )
    }
}

/// D3D9 vertex declaration slot (`CreateVertexDeclaration` / `SetVertexDeclaration`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct VertexDecl9 {
    pub active: bool,
    pub fvf_equiv: u32,
    pub stride: u32,
}

impl VertexDecl9 {
    pub const fn empty() -> Self {
        Self {
            active: false,
            fvf_equiv: 0,
            stride: 0,
        }
    }
}

pub const MAX_VERTEX_DECLS9: usize = 32;

/// Software Direct3D 9 device wrapping the shared `D3d8State` rasterizer core.
pub struct D3d9Device {
    pub inner: Option<D3d8State>,
    pub caps: D3d9Caps,
    pub sampler_addr_u: [u32; 2],
    pub sampler_addr_v: [u32; 2],
    pub vertex_decls: [VertexDecl9; MAX_VERTEX_DECLS9],
    pub active_decl: Option<usize>,
    pub base_vertex_index: i32,
    pub present_count: u64,
}

impl D3d9Device {
    pub const fn new() -> Self {
        Self {
            inner: None,
            caps: D3d9Caps::fixed_function_default(),
            sampler_addr_u: [1, 1], // D3DTADDRESS_WRAP
            sampler_addr_v: [1, 1],
            vertex_decls: [VertexDecl9::empty(); MAX_VERTEX_DECLS9],
            active_decl: None,
            base_vertex_index: 0,
            present_count: 0,
        }
    }

    /// Create a vertex declaration and return its 1-based handle index.
    pub fn create_vertex_declaration(&mut self, fvf_equiv: u32, stride: u32) -> Option<u32> {
        for (i, slot) in self.vertex_decls.iter_mut().enumerate() {
            if !slot.active {
                *slot = VertexDecl9 {
                    active: true,
                    fvf_equiv,
                    stride,
                };
                return Some((i + 1) as u32);
            }
        }
        None
    }

    pub fn set_vertex_declaration(&mut self, handle: u32) -> bool {
        if handle == 0 {
            self.active_decl = None;
            return true;
        }
        let idx = (handle - 1) as usize;
        if idx < MAX_VERTEX_DECLS9 && self.vertex_decls[idx].active {
            self.active_decl = Some(idx);
            true
        } else {
            false
        }
    }

    pub fn set_sampler_state(&mut self, sampler: u32, state: u32, value: u32) {
        let s = sampler as usize;
        if s >= 2 {
            return;
        }
        match state {
            d3d9_samp::ADDRESSU => self.sampler_addr_u[s] = value,
            d3d9_samp::ADDRESSV => self.sampler_addr_v[s] = value,
            _ => {}
        }
    }

    pub fn set_render_state(&mut self, state: u32, value: u32) {
        if let Some(inner) = self.inner.as_mut() {
            inner.set_render_state(state, value);
        }
    }

    pub fn on_present(&mut self) {
        self.present_count = self.present_count.saturating_add(1);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fixed_function_caps_disable_shaders_and_support_dxt() {
        let caps = D3d9Caps::fixed_function_default();
        assert_eq!(caps.vertex_shader_version, 0);
        assert_eq!(caps.pixel_shader_version, 0);
        assert!(caps.supports_dxt1_3_5);
        assert!(caps.supports_d24s8);
        assert!(D3d9Caps::check_device_format(d3d9_fmt::DXT1));
        assert!(D3d9Caps::check_device_format(d3d9_fmt::DXT3));
        assert!(D3d9Caps::check_device_format(d3d9_fmt::DXT5));
        assert!(D3d9Caps::check_device_format(d3d9_fmt::A8R8G8B8));
        assert!(D3d9Caps::check_device_format(d3d9_fmt::D24S8));
        assert!(!D3d9Caps::check_device_format(d3d9_fmt::UNKNOWN));
    }

    #[test]
    fn vertex_declaration_lifecycle_and_sampler_state() {
        let mut dev = D3d9Device::new();
        let h = dev.create_vertex_declaration(0x142, 32).expect("decl slot");
        assert!(dev.set_vertex_declaration(h));
        assert_eq!(dev.active_decl, Some((h - 1) as usize));
        dev.set_sampler_state(0, d3d9_samp::ADDRESSU, 3); // CLAMP
        dev.set_sampler_state(1, d3d9_samp::ADDRESSV, 2); // MIRROR
        assert_eq!(dev.sampler_addr_u[0], 3);
        assert_eq!(dev.sampler_addr_v[1], 2);
        dev.on_present();
        assert_eq!(dev.present_count, 1);
        assert!(dev.set_vertex_declaration(0));
        assert_eq!(dev.active_decl, None);
    }
}
