//! `gdi32.dll` layer (M11): `Rectangle`/`FillRect`/`TextOut` over a
//! caller-provided pixel sink (the process's framebuffer DC).
//!
//! Bounds policy: coordinates beyond ±32768 fail with last-error 87;
//! everything else clips geometrically (never writes out of bounds).
//! Colors are 0x00RRGGBB words matching the GOP BGRX sink.

#![no_std]

#[cfg(test)]
extern crate std;

use kernelbase::{fail_with, FALSE, TRUE};
use ntabi::NtStatus;
use win32k::fb::{Console, PixelSink};
use win32k::gdi::{fill_rect_clipped, text_out as text_out_impl, ClipRect};

const MAX_COORD: i32 = 32768;

fn coords_sane(x1: i32, y1: i32, x2: i32, y2: i32) -> bool {
    x1.abs() <= MAX_COORD && y1.abs() <= MAX_COORD && x2.abs() <= MAX_COORD && y2.abs() <= MAX_COORD
}

/// `Rectangle(hdc, x1,y1,x2,y2)` (filled v1) → BOOL.
pub fn rectangle<S: PixelSink>(
    sink: &mut S,
    clip: &ClipRect,
    x1: i32,
    y1: i32,
    x2: i32,
    y2: i32,
    color: u32,
) -> u32 {
    if !coords_sane(x1, y1, x2, y2) {
        fail_with(NtStatus::INVALID_PARAMETER);
        return FALSE;
    }
    win32k::gdi::rectangle(sink, clip, x1, y1, x2, y2, color);
    TRUE
}

/// `FillRect` via a brush color word → BOOL.
pub fn fill_rect<S: PixelSink>(
    sink: &mut S,
    clip: &ClipRect,
    x1: i32,
    y1: i32,
    x2: i32,
    y2: i32,
    color: u32,
) -> u32 {
    if !coords_sane(x1, y1, x2, y2) {
        fail_with(NtStatus::INVALID_PARAMETER);
        return FALSE;
    }
    fill_rect_clipped(sink, clip, x1, y1, x2, y2, color);
    TRUE
}

/// `TextOut` → BOOL.
pub fn text_out<S: PixelSink>(
    sink: &mut S,
    console: &mut Console,
    x: i32,
    y: i32,
    text: &str,
) -> u32 {
    if text_out_impl(sink, console, x, y, text) {
        TRUE
    } else {
        fail_with(NtStatus::INVALID_PARAMETER);
        FALSE
    }
}

/// Subsystem name.
pub const NAME: &str = "gdi32";

#[cfg(test)]
mod tests {
    use super::*;
    use std::vec::Vec;
    use win32k::fb::FramebufferInfo;

    struct TestSink {
        info: FramebufferInfo,
        mem: Vec<u8>,
    }
    impl TestSink {
        fn new(w: u32, h: u32) -> Self {
            let info = FramebufferInfo::new(0x1000, w, h, w * 4, 32, 1).unwrap();
            let mut mem = Vec::new();
            mem.resize((w * h * 4) as usize, 0);
            Self { info, mem }
        }
    }
    impl PixelSink for TestSink {
        fn put_pixel(&mut self, x: i32, y: i32, c: u32) -> ntabi::KernelResult<()> {
            if self.info.contains(x, y) {
                let o = self.info.offset(x as u32, y as u32);
                self.mem[o..o + 4].copy_from_slice(&c.to_le_bytes());
            }
            Ok(())
        }
        fn info(&self) -> &FramebufferInfo {
            &self.info
        }
    }

    #[test]
    fn gdi_bounds_and_last_error() {
        let mut s = TestSink::new(64, 64);
        let clip = ClipRect::full(64, 64);
        assert_eq!(rectangle(&mut s, &clip, 0, 0, 10, 10, 0xFF0000), TRUE);
        assert_eq!(rectangle(&mut s, &clip, 99999, 0, 10, 10, 0), FALSE);
        assert_eq!(kernelbase::get_last_error(), 87);
        assert_eq!(fill_rect(&mut s, &clip, 5, 5, 8, 8, 0x00FF00), TRUE);
        let mut con = Console::new(s.info());
        assert_eq!(text_out(&mut s, &mut con, 0, 0, "OK"), TRUE);
        assert_eq!(text_out(&mut s, &mut con, -99999, 0, "X"), FALSE);
        assert_eq!(kernelbase::get_last_error(), 87);
    }
}
