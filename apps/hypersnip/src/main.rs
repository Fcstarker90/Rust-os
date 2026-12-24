//! Real HyperSnip (MIT, upstream `.ref/hypersnip`) running natively in ring-3
//! on Rust-OS via `crates/gpui_ntos` + `NtGdiCaptureScreen` (SSDT 71).
//!
//! Compiles the real upstream `.ref/hypersnip/src/rect.rs`,
//! `.ref/hypersnip/src/snip/frame.rs`, and `.ref/hypersnip/src/snip/encode.rs`
//! (real `image::codecs::png::PngEncoder` + `CF_DIB`), captures the live
//! composited HyperTask window from the kernel backbuffer, encodes a genuine
//! PNG, writes `C:\SNIP_M4.PNG`, and displays a brief HyperSnip preview card.

use gpui_ntos::ntos_sys;
use gpui_ntos::raster::{Color, CpuCanvas, Rect as UiRect};
use gpui_ntos::text::{FontFace, NtosTextSystem};

#[allow(dead_code)]
pub mod settings {
    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    pub enum Format {
        Png,
        Jpeg,
        Webp,
    }
}

#[path = "../../../.ref/hypersnip/src/rect.rs"]
#[allow(dead_code)]
pub mod rect;

pub mod snip {
    #[path = "../../../../.ref/hypersnip/src/snip/frame.rs"]
    #[allow(dead_code)]
    pub mod frame;

    #[path = "../../../../.ref/hypersnip/src/snip/encode.rs"]
    #[allow(dead_code)]
    pub mod encode;
}

fn main() {
    // Capture a 320x200 region covering the live HyperTask window at (80, 70).
    let (cx, cy, cw, ch) = (80i32, 70i32, 320u32, 200u32);
    let mut bgra = vec![0u8; (cw * ch * 4) as usize];
    let st = ntos_sys::capture_screen(cx, cy, cw, ch, &mut bgra);
    assert_eq!(st, ntos_sys::STATUS_SUCCESS, "HyperSnip NtGdiCaptureScreen failed");

    // Ensure opaque alpha (matching upstream capture.rs).
    for px in bgra.chunks_exact_mut(4) {
        px[3] = 255;
    }
    let non_black = bgra
        .chunks_exact(4)
        .filter(|px| px[0] > 4 || px[1] > 4 || px[2] > 4)
        .count();
    assert!(
        non_black > 500,
        "HyperSnip capture should contain live HyperTask pixels, got {non_black}"
    );

    let frame = snip::frame::Frame {
        width: cw,
        height: ch,
        bgra,
    };
    assert!(frame.is_consistent());

    // Encode real PNG using upstream `.ref/hypersnip/src/snip/encode.rs`!
    let png = snip::encode::png(&frame);
    assert!(png.len() > 256 && &png[..8] == b"\x89PNG\r\n\x1a\n");

    std::fs::write("C:\\SNIP_M4.PNG", &png).expect("write C:\\SNIP_M4.PNG");

    // Present HyperSnip confirmation toast surface next to HyperTask
    if let Ok(info) = ntos_sys::create_surface(340, 88, 1100, 70, 0) {
        let pixels = unsafe {
            std::slice::from_raw_parts_mut(info.user_va as *mut u32, (340 * 88) as usize)
        };
        let mut c = CpuCanvas::new(pixels, 340, 88);
        c.clear(Color::from_argb(0xFF101013));
        c.draw_quad(
            UiRect::new(0.0, 0.0, 340.0, 88.0),
            12.0,
            Color::from_argb(0xF2121216),
            1.0,
            Color::from_argb(0x66B88CFF),
        );
        let mut text_sys = NtosTextSystem::new();
        c.draw_text(&mut text_sys, FontFace::InterSemiBold, 14.0, 16.0, 30.0, Color::from_argb(0xFFF4F4F6), "Snipping Tool · Captured");
        c.draw_text(
            &mut text_sys,
            FontFace::JetBrainsMono,
            11.0,
            16.0,
            58.0,
            Color::from_argb(0xFFB88CFF),
            &format!("C:\\SNIP_M4.PNG ({}x{}, {} B)", cw, ch, png.len()),
        );
        let _ = ntos_sys::present_surface(info.handle, 0, 0, 340, 88);
        std::thread::sleep(std::time::Duration::from_millis(120));
        let _ = ntos_sys::destroy_surface(info.handle);
    }

    println!(
        "HYPERSNIP: captured {}x{} non_black={} saved C:\\SNIP_M4.PNG ({} bytes)",
        cw,
        ch,
        non_black,
        png.len()
    );
}
