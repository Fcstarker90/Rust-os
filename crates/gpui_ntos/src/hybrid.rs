//! Hybrid GPU/CPU rendering control matching `.ref/gpui-pre-windows/src/hybrid.rs`.
//!
//! Preserves the `RendererBackend` / `RendererMode` API surface so future
//! hardware iGPU drivers plug cleanly into the same hand-off contract while
//! running pure-Rust CPU rasterization on Rust-OS today.

use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, AtomicU8, Ordering};

#[derive(Copy, Clone, Debug, Eq, PartialEq)]
#[repr(u8)]
pub enum RendererBackend {
    Gpu = 1,
    Cpu = 2,
}

impl RendererBackend {
    pub fn label(self) -> &'static str {
        match self {
            Self::Gpu => "GPU",
            Self::Cpu => "CPU",
        }
    }
}

#[derive(Copy, Clone, Debug, Eq, PartialEq)]
#[repr(u8)]
pub enum RendererMode {
    Auto = 0,
    Gpu = 1,
    Cpu = 2,
}

impl RendererMode {
    pub fn parse(s: &str) -> Option<Self> {
        match s.trim().to_ascii_lowercase().as_str() {
            "auto" => Some(Self::Auto),
            "gpu" | "hardware" | "hw" => Some(Self::Gpu),
            "cpu" | "warp" | "software" | "sw" => Some(Self::Cpu),
            _ => None,
        }
    }
}

static CURRENT_BACKEND: AtomicU8 = AtomicU8::new(RendererBackend::Cpu as u8);
static MODE: AtomicU8 = AtomicU8::new(RendererMode::Cpu as u8);
static HW_AVAILABLE: AtomicBool = AtomicBool::new(false);
static SWITCH_COUNT: AtomicU32 = AtomicU32::new(0);
static LAST_FRAME_US: AtomicU64 = AtomicU64::new(0);

pub fn current_backend() -> RendererBackend {
    match CURRENT_BACKEND.load(Ordering::Relaxed) {
        1 => RendererBackend::Gpu,
        _ => RendererBackend::Cpu,
    }
}

pub fn mode() -> RendererMode {
    match MODE.load(Ordering::Relaxed) {
        1 => RendererMode::Gpu,
        2 => RendererMode::Cpu,
        _ => RendererMode::Auto,
    }
}

pub fn set_mode(m: RendererMode) {
    MODE.store(m as u8, Ordering::Relaxed);
    if m == RendererMode::Cpu || !HW_AVAILABLE.load(Ordering::Relaxed) {
        CURRENT_BACKEND.store(RendererBackend::Cpu as u8, Ordering::Relaxed);
    }
}

pub fn hw_available() -> bool {
    HW_AVAILABLE.load(Ordering::Relaxed)
}

pub fn switch_count() -> u32 {
    SWITCH_COUNT.load(Ordering::Relaxed)
}

pub fn record_frame_us(us: u64) {
    LAST_FRAME_US.store(us, Ordering::Relaxed);
}

pub fn last_frame_us() -> u64 {
    LAST_FRAME_US.load(Ordering::Relaxed)
}
