//! Rust-OS platform backend for rf-gpui (`gpui_platform_windows`
//! crate replacement): shared-memory surfaces via SSDT 65-72, CPU
//! `Scene` rasterizer, `swash` text system. No D3D11/WARP/DirectWrite/
//! COM/accesskit — those surfaces do not exist on Rust-OS.

#![cfg(target_os = "windows")]
#![allow(dead_code)]

mod atlas;
mod dispatcher;
mod display;
mod platform;
mod scene_render;
mod text_system;
mod window;

pub use platform::WindowsPlatform;
pub use window::{KEEP_ACTIVE_LOOK, SMOOTH_SCROLL};

/// Re-export of the CPU stub renderer's hybrid API (upstream path:
/// `gpui_platform_windows::hybrid` when the `d3d11` feature is on).
pub use gpui_renderer_d3d11::hybrid;

pub mod dnd_hint {
    pub const NONE: u32 = 0;
    pub const COPY: u32 = 1;
    pub const MOVE: u32 = 2;
    pub const LINK: u32 = 4;
    pub fn set(_effect: u32) {}
    pub fn get() -> u32 {
        NONE
    }
    pub fn take() -> u32 {
        NONE
    }
    pub fn allowed() -> u32 {
        COPY | MOVE | LINK
    }
    pub fn set_virtual_reader<F>(_f: F) {}
    pub fn set_drop_keeper<F>(_f: F) {}
    pub fn right_button() -> bool {
        false
    }
}

pub fn set_frame_dark(_dark: Option<bool>) {
    // No system backdrop on Rust-OS; apps own their chrome colors.
}

pub fn set_software_rendering(_on: bool) {
    // CPU rasterizer is the only backend.
}

pub fn software_rendering() -> bool {
    true
}

pub fn gpu_device_ms() -> Option<u32> {
    None
}

#[cfg(all(feature = "d3d11", feature = "headless-renderer"))]
pub use gpui_renderer_d3d11::D3D11HeadlessRenderer;

/// Returns a standalone text system (upstream parity for tests/tools).
pub fn text_system() -> anyhow::Result<std::sync::Arc<dyn gpui::PlatformTextSystem>> {
    Ok(text_system::NtosTextSystem::new())
}
