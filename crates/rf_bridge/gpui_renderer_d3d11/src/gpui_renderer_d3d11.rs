//! Rust-OS CPU replacement for rf-gpui's `gpui_renderer_d3d11`.
//!
//! The upstream crate renders through Direct3D 11 (hardware or WARP)
//! and DirectWrite — neither exists on Rust-OS. This stub keeps the
//! exact crate/lib name and the public `hybrid` API surface (mode
//! selection, backend reporting, load snapshot) with honest CPU-only
//! semantics: the backend is always the CPU software rasterizer in
//! the platform crate (`gpui_platform_windows`), never a GPU device.
//! No fake GPU statistics are reported (`gpu_percent: None`).

use std::sync::atomic::{AtomicU32, Ordering};

/// Mirror of upstream `hybrid::RendererMode`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RendererMode {
    Auto,
    Gpu,
    Cpu,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RendererBackend {
    Gpu,
    Cpu,
}

static MODE: AtomicU32 = AtomicU32::new(0); // 0 Auto, 1 Gpu, 2 Cpu
static SWITCHES: AtomicU32 = AtomicU32::new(0);

pub mod hybrid {
    pub use super::{AutoPolicy, RendererBackend, RendererMode};
    use super::*;

    pub fn mode() -> RendererMode {
        match MODE.load(Ordering::Relaxed) {
            1 => RendererMode::Gpu,
            2 => RendererMode::Cpu,
            _ => RendererMode::Auto,
        }
    }

    pub fn set_mode(mode: RendererMode) {
        let v = match mode {
            RendererMode::Auto => 0,
            RendererMode::Gpu => 1,
            RendererMode::Cpu => 2,
        };
        if MODE.swap(v, Ordering::Relaxed) != v {
            SWITCHES.fetch_add(1, Ordering::Relaxed);
        }
    }

    pub fn set_software_rendering(_on: bool) {
        // CPU is the only backend on Rust-OS; the request is a no-op.
    }

    pub fn software_rendering() -> bool {
        true
    }

    pub fn windows_moved() {}

    pub fn switch_count() -> u32 {
        SWITCHES.load(Ordering::Relaxed)
    }

    pub fn current_backend() -> RendererBackend {
        RendererBackend::Cpu
    }

    pub fn current_backend_label() -> &'static str {
        "CPU"
    }

    pub fn set_waker(_waker: std::task::Waker) {}

    pub fn set_fast_start(_on: bool) {}

    pub fn set_auto_policy(_on: bool) {}

    pub fn watch_load(_on: bool) {}

    pub fn gpu_device_ms() -> Option<u32> {
        None
    }

    /// Load-monitor snapshot (upstream shape). GPU percent is always
    /// `None` (no GPU counters on Rust-OS); CPU percent is unavailable
    /// without the platform tick sampler, also `None` — honest empty.
    #[derive(Clone, Copy, Debug, Default)]
    pub struct LoadSnapshot {
        pub gpu_percent: Option<f32>,
        pub cpu_percent: Option<f32>,
        pub last_frame_ms: f32,
    }

    pub fn load_snapshot() -> LoadSnapshot {
        LoadSnapshot::default()
    }
}

/// Auto-switch policy placeholder type (upstream `hybrid::AutoPolicy`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AutoPolicy {
    Balanced,
    PreferGpu,
    PreferCpu,
}

pub fn software_rendering() -> bool {
    true
}

pub fn gpu_device_ms() -> Option<u32> {
    None
}

#[cfg(feature = "headless-renderer")]
pub use headless::D3D11HeadlessRenderer;

#[cfg(feature = "headless-renderer")]
mod headless {
    use gpui::{BgraImage, PlatformAtlas, PlatformHeadlessRenderer, Scene, Size, DevicePixels};
    use std::sync::Arc;

    /// Headless renderer stub: discards scenes (returns a transparent
    /// image of the requested size). Used only by upstream tests/bench
    /// harnesses, never by windowed apps on Rust-OS.
    pub struct D3D11HeadlessRenderer;

    impl D3D11HeadlessRenderer {
        pub fn new() -> anyhow::Result<Self> {
            Ok(Self)
        }
    }

    impl PlatformHeadlessRenderer for D3D11HeadlessRenderer {
        fn render_scene_to_image(
            &mut self,
            _scene: &Scene,
            size: Size<DevicePixels>,
        ) -> anyhow::Result<BgraImage> {
            Ok(BgraImage::new(size.width.0.max(0) as u32, size.height.0.max(0) as u32, vec![
                0;
                (size.width.0.max(0) as usize) * (size.height.0.max(0) as usize) * 4
            ]))
        }

        fn render_scene(&mut self, _scene: &Scene, _size: Size<DevicePixels>) -> anyhow::Result<()> {
            Ok(())
        }

        fn sprite_atlas(&self) -> Arc<dyn PlatformAtlas> {
            Arc::new(crate::headless_atlas::EmptyAtlas)
        }
    }
}

#[cfg(feature = "headless-renderer")]
mod headless_atlas {
    use gpui::{AtlasTextureId, PlatformAtlas, TextureData, AtlasKey};
    use std::sync::Arc;

    pub struct EmptyAtlas;

    impl PlatformAtlas for EmptyAtlas {
        fn get_or_insert_with<F>(
            &self,
            _key: &AtlasKey,
            _insert: F,
        ) -> Option<AtlasTextureId>
        where
            F: FnOnce() -> Option<(SizeUnused, Vec<u8>)>,
        {
            None
        }

        fn remove(&self, _texture_id: AtlasTextureId) {}

        fn texture_bytes(&self, _texture_id: AtlasTextureId) -> Option<Arc<TextureData>> {
            None
        }

        fn take_glyphs_invalidated(&self, _region: gpui::Bounds<gpui::DevicePixels>) -> Vec<AtlasTextureId> {
            Vec::new()
        }

        fn contains(&self, _texture_id: AtlasTextureId) -> bool {
            false
        }
    }

    pub type SizeUnused = gpui::Size<gpui::DevicePixels>;
}
