//! Single 1920×1080 display at scale factor 1.0 (the kernel GOP mode).

use gpui::{Bounds, DisplayId, PlatformDisplay, point, size};
use std::time::Duration;
use uuid::Uuid;

#[derive(Debug)]
pub struct NtosDisplay;

impl PlatformDisplay for NtosDisplay {
    fn id(&self) -> DisplayId {
        DisplayId::new(0)
    }

    fn uuid(&self) -> anyhow::Result<Uuid> {
        Ok(Uuid::new_v5(&Uuid::NAMESPACE_DNS, b"rust-os-display-0"))
    }

    fn bounds(&self) -> Bounds<gpui::Pixels> {
        Bounds::new(point(gpui::px(0.0), gpui::px(0.0)), size(gpui::px(1920.0), gpui::px(1080.0)))
    }

    fn refresh_interval(&self) -> Option<Duration> {
        Some(Duration::from_millis(16))
    }
}
