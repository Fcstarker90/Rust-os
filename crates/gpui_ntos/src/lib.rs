//! `gpui_ntos` — Pure-Rust CPU GPUI platform backend & `Scene` rasterizer for Rust-OS.

pub mod hybrid;
pub mod ntos_sys;
pub mod raster;
pub mod text;

#[cfg(test)]
mod tests {
    use super::*;
    use raster::{Color, CpuCanvas, Rect};
    use text::{FontFace, NtosTextSystem};

    #[test]
    fn cpu_scene_rasterizes_obsidian_card_and_inter_text() {
        let (w, h) = (320, 160);
        let mut buf = vec![0u32; w * h];
        let mut text_sys = NtosTextSystem::new();
        let mut canvas = CpuCanvas::new(&mut buf, w, h);
        canvas.clear(Color::hex(0x0C0C0D, 255));
        canvas.draw_shadow(Rect::new(20.0, 24.0, 280.0, 112.0), 12.0, 10.0, Color::rgba(0, 0, 0, 120));
        canvas.draw_quad(
            Rect::new(20.0, 20.0, 280.0, 112.0),
            12.0,
            Color::hex(0x161618, 235),
            1.0,
            Color::rgba(255, 255, 255, 38),
        );
        let adv = canvas.draw_text(
            &mut text_sys,
            FontFace::InterSemiBold,
            16.0,
            36.0,
            52.0,
            Color::hex(0xF5F5F7, 255),
            "Rust-OS GPUI CPU",
        );
        assert!(adv > 80.0, "expected real Inter glyph advance, got {adv}");
        // Verify non-uniform pixels (card + text rendered).
        let unique = buf.iter().filter(|&&p| p != buf[0]).count();
        assert!(unique > 2000, "expected rendered card+text pixels, got {unique}");
        assert_eq!(hybrid::current_backend(), hybrid::RendererBackend::Cpu);
    }
}
