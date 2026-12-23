//! M3 ring-3 verification binary (`user_gpui_smoke.exe`):
//! Real Rust `std` + `gpui_ntos` CPU Scene rasterizer + `swash` Inter fonts
//! + shared-memory compositor surface + `NtQuerySystemInformation` +
//! `NtGdiCaptureScreen` + reactive input click + clean teardown (`M3-PASS`).

use gpui_ntos::hybrid::{self, RendererBackend, RendererMode};
use gpui_ntos::ntos_sys::{self, input_kind, NtosInputEvent};
use gpui_ntos::raster::{Color, CpuCanvas, Rect};
use gpui_ntos::text::{FontFace, NtosTextSystem};
use std::time::{Duration, Instant};

fn render_window(
    pixels: &mut [u32],
    w: usize,
    h: usize,
    text_sys: &mut NtosTextSystem,
    proc_count: usize,
    clicks: u32,
) -> Rect {
    let mut canvas = CpuCanvas::new(pixels, w, h);
    canvas.clear(Color::hex(0x0C0C0D, 255));
    // Outer Obsidian Glass card + analytical drop shadow
    let card = Rect::new(28.0, 28.0, (w - 56) as f32, (h - 56) as f32);
    canvas.draw_shadow(
        Rect::new(card.x, card.y + 6.0, card.w, card.h),
        14.0,
        14.0,
        Color::rgba(0, 0, 0, 140),
    );
    canvas.draw_quad(
        card,
        14.0,
        Color::hex(0x141416, 245),
        1.0,
        Color::rgba(255, 255, 255, 36),
    );
    // Title + backend badge
    canvas.draw_text(
        text_sys,
        FontFace::InterSemiBold,
        22.0,
        56.0,
        78.0,
        Color::hex(0xF5F5F7, 255),
        "Rust-OS GPUI (gpui_ntos CPU)",
    );
    let sub = format!(
        "Backend: {} | Processes: {} | Clicks: {}",
        hybrid::current_backend().label(),
        proc_count,
        clicks
    );
    canvas.draw_text(
        text_sys,
        FontFace::InterRegular,
        14.0,
        56.0,
        108.0,
        Color::hex(0xA1A1AA, 255),
        &sub,
    );
    // Sparkline chart card
    let chart = Rect::new(56.0, 136.0, (w - 112) as f32, 160.0);
    canvas.draw_quad(
        chart,
        10.0,
        Color::hex(0x0A0A0C, 255),
        1.0,
        Color::rgba(255, 255, 255, 24),
    );
    let pts = [
        (76.0, 260.0),
        (160.0, 232.0),
        (245.0, 244.0),
        (330.0, 198.0),
        (415.0, 212.0),
        (500.0, 174.0),
        (585.0, 190.0),
        (680.0, 164.0),
    ];
    canvas.draw_polyline(&pts, Color::hex(0xB88CFF, 255));
    // Interactive button
    let btn = Rect::new(56.0, 330.0, 220.0, 44.0);
    let btn_fill = if clicks > 0 {
        Color::hex(0xFF6B1A, 255)
    } else {
        Color::hex(0xB88CFF, 255)
    };
    canvas.draw_quad(btn, 10.0, btn_fill, 0.0, Color::default());
    let label = if clicks > 0 {
        format!("Clicked ({clicks})")
    } else {
        "Interactive Button".to_string()
    };
    canvas.draw_text(
        text_sys,
        FontFace::InterSemiBold,
        14.0,
        btn.x + 28.0,
        btn.y + 27.0,
        Color::hex(0x0C0C0D, 255),
        &label,
    );
    btn
}

fn count_sys_processes() -> usize {
    let mut buf = vec![0u8; 8192];
    match ntos_sys::query_system_information(5, &mut buf) {
        Ok(used) => {
            let mut count = 0usize;
            let mut off = 0usize;
            while off + 256 <= used {
                count += 1;
                let next = u32::from_le_bytes(buf[off..off + 4].try_into().unwrap()) as usize;
                if next == 0 {
                    break;
                }
                off += next;
            }
            count
        }
        Err((st, need)) => {
            println!("M3-SMOKE: NtQuerySystemInformation err=0x{st:08x} need={need}");
            0
        }
    }
}

fn main() {
    hybrid::set_mode(RendererMode::Cpu);
    assert_eq!(hybrid::current_backend(), RendererBackend::Cpu);

    // 1. Live NtQuerySystemInformation(SystemProcessInformation)
    let proc_count = count_sys_processes();
    assert!(proc_count >= 2, "expected PID 0 + PID 4+, got {proc_count}");

    // 2. Create 800x520 shared-memory compositor surface at (160, 120)
    let (w, h) = (800u32, 520u32);
    let info = ntos_sys::create_surface(w, h, 160, 120, 0).expect("NtGdiCreateSurface");
    let pixels = unsafe {
        std::slice::from_raw_parts_mut(info.user_va as *mut u32, (w * h) as usize)
    };

    // 3. Render initial Obsidian Glass scene + Inter text via swash
    let t0 = Instant::now();
    let mut text_sys = NtosTextSystem::new();
    let btn = render_window(pixels, w as usize, h as usize, &mut text_sys, proc_count, 0);
    let render_us = t0.elapsed().as_micros() as u64;
    hybrid::record_frame_us(render_us);
    let st = ntos_sys::present_surface(info.handle, 0, 0, w, h);
    assert_eq!(st, ntos_sys::STATUS_SUCCESS, "NtGdiPresentSurface failed");

    // 4. Screen capture verification over the presented window region
    let mut cap = vec![0u8; 64 * 64 * 4];
    let cap_st = ntos_sys::capture_screen(160 + 56, 120 + 330, 64, 64, &mut cap);
    assert_eq!(cap_st, ntos_sys::STATUS_SUCCESS, "NtGdiCaptureScreen failed");
    let non_black = cap.chunks_exact(4).filter(|px| px[0] != 0 || px[1] != 0 || px[2] != 0).count();
    assert!(non_black > 100, "captured region should show live rendered button, got {non_black}");

    // 5. Simulated input click -> poll -> reactive re-render + present
    let click_ev = NtosInputEvent {
        kind: input_kind::MOUSE_DOWN,
        x: (btn.x + 20.0) as i32,
        y: (btn.y + 20.0) as i32,
        code: 1,
        ..NtosInputEvent::default()
    };
    assert_eq!(ntos_sys::inject_input_event(info.handle, &click_ev), ntos_sys::STATUS_SUCCESS);
    let polled = ntos_sys::poll_input_event(info.handle, 100)
        .expect("NtGdiPollInputEvent")
        .expect("expected injected click event");
    let mut clicks = 0u32;
    if polled.kind == input_kind::MOUSE_DOWN && btn.contains(polled.x as f32, polled.y as f32) {
        clicks += 1;
        render_window(pixels, w as usize, h as usize, &mut text_sys, proc_count, clicks);
        assert_eq!(ntos_sys::present_surface(info.handle, 0, 0, w, h), ntos_sys::STATUS_SUCCESS);
    }
    assert_eq!(clicks, 1, "reactive click handler must fire");

    // 6. Real sleep + clean surface teardown
    std::thread::sleep(Duration::from_millis(2));
    assert_eq!(ntos_sys::destroy_surface(info.handle), ntos_sys::STATUS_SUCCESS);

    println!(
        "M3-SMOKE: procs={} render_us={} cap_nonblack={} clicks={}",
        proc_count, render_us, non_black, clicks
    );
    println!("M3-PASS: gpui_ntos user-space window + input + sysinfo + capture verified");
}
