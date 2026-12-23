#![cfg_attr(not(test), no_std)]
//! Slint 1.19 Fluent-look desktop shell for NTOS (Phase 3 spike).
//!
//! Owns a `MinimalSoftwareWindow` + the generated `MainWindow`
//! component and renders into an owned premultiplied-RGBA buffer with
//! `RepaintBufferType::ReusedBuffer` (dirty-region partial rendering).
//! The kernel composites dirty rects over the wallpaper-primed
//! backbuffer (`composite_dirty`) and flushes only those rects to GOP.
//! Text uses genuine OFL Inter TTFs embedded by `slint-build`
//! (`EmbedForSoftwareRenderer`, standard alpha bitmaps); icons are
//! embedded PNGs (`ui/main.slint` `@image-url`).

extern crate alloc;

use alloc::boxed::Box;
use alloc::rc::Rc;
use alloc::vec::Vec;
use slint::platform::software_renderer::{
    MinimalSoftwareWindow, PremultipliedRgbaColor, RepaintBufferType,
};
use slint::platform::{Platform, PlatformError, PointerEventButton, WindowAdapter, WindowEvent};
use slint::{ComponentHandle, LogicalPosition, PhysicalSize};

slint::include_modules!();

/// One dirty rectangle in physical pixels (x, y, w, h).
pub type PxRect = (i32, i32, u32, u32);

const MAX_DIRTY: usize = 8;

/// Result of one `Shell::render`: up to `MAX_DIRTY` rects; if the
/// renderer reports more, they are merged into the bounding box.
#[derive(Clone, Copy, Debug)]
pub struct RenderOutcome {
    pub rects: [PxRect; MAX_DIRTY],
    pub count: usize,
}

/// Monotonic milliseconds fed by the kernel tick (10 ms units);
/// `Platform::duration_since_start` reads it. Host tests leave it 0.
static TIME_MS: core::sync::atomic::AtomicU64 = core::sync::atomic::AtomicU64::new(0);

/// Feed the platform clock (call every kernel loop iteration).
pub fn set_time_ms(ms: u64) {
    TIME_MS.store(ms, core::sync::atomic::Ordering::Relaxed);
}

struct ShellPlatform(Rc<MinimalSoftwareWindow>);

impl Platform for ShellPlatform {
    fn create_window_adapter(&self) -> Result<Rc<dyn WindowAdapter>, PlatformError> {
        Ok(self.0.clone())
    }
    fn duration_since_start(&self) -> core::time::Duration {
        core::time::Duration::from_millis(TIME_MS.load(core::sync::atomic::Ordering::Relaxed))
    }
}

/// The Slint desktop shell: platform window + component + pixel buffer.
pub struct Shell {
    window: Rc<MinimalSoftwareWindow>,
    app: MainWindow,
    buffer: Vec<PremultipliedRgbaColor>,
    width: u32,
    height: u32,
}

impl Shell {
    /// Create the shell at `width`x`height` physical pixels (scale 1.0).
    /// Installs the platform and registers the embedded Inter font.
    /// Fails (never guesses) if the font blob is malformed or Slint
    /// rejects the platform/component.
    pub fn new(width: u32, height: u32) -> Result<Shell, &'static str> {
        if width == 0 || height == 0 {
            return Err("shell size must be non-zero");
        }
        let window = MinimalSoftwareWindow::new(RepaintBufferType::ReusedBuffer);
        slint::platform::set_platform(Box::new(ShellPlatform(window.clone())))
            .map_err(|_| "slint platform already installed")?;
        window.set_size(PhysicalSize::new(width, height));
        // Fonts are genuine Inter TTFs embedded by slint-build
        // (EmbedForSoftwareRenderer, standard pre-rasterized alpha
        // bitmaps -- no SDF); see ui/main.slint imports.
        let app = MainWindow::new().map_err(|_| "MainWindow construction failed")?;
        app.show().map_err(|_| "MainWindow show failed")?;
        Ok(Shell {
            window,
            app,
            buffer: alloc::vec![PremultipliedRgbaColor::default(); (width * height) as usize],
            width,
            height,
        })
    }

    pub fn width(&self) -> u32 {
        self.width
    }
    pub fn height(&self) -> u32 {
        self.height
    }

    /// Raw premultiplied-RGBA pixels (row-major, stride == width).
    pub fn buffer(&self) -> &[PremultipliedRgbaColor] {
        &self.buffer
    }

    /// Register the app-activated callback (tile/taskbar clicks).
    pub fn on_app_activated<F: Fn(slint::SharedString) + 'static>(&self, f: F) {
        self.app.on_app_activated(f);
    }

    pub fn set_clock_text(&self, text: &str) {
        self.app.set_clock_text(text.into());
    }

    pub fn set_clock_date(&self, text: &str) {
        self.app.set_clock_date(text.into());
    }

    pub fn set_status_text(&self, text: &str) {
        self.app.set_status_text(text.into());
    }

    pub fn start_open(&self) -> bool {
        self.app.get_start_open()
    }

    // -- App-window data properties (Phase 4) --
    pub fn set_files(&self, files: Vec<FileEntry>) {
        self.app
            .set_files(slint::ModelRc::new(slint::VecModel::from(files)));
    }
    pub fn set_exp_path(&self, s: &str) {
        self.app.set_exp_path(s.into());
    }
    pub fn set_files2(&self, files: Vec<FileEntry>) {
        self.app
            .set_files2(slint::ModelRc::new(slint::VecModel::from(files)));
    }
    pub fn set_exp_path2(&self, s: &str) {
        self.app.set_exp_path2(s.into());
    }
    pub fn set_exp_status(&self, s: &str) {
        self.app.set_exp_status(s.into());
    }
    pub fn set_term_status(&self, s: &str) {
        self.app.set_term_status(s.into());
    }
    pub fn set_term_output(&self, s: &str) {
        self.app.set_term_output(s.into());
    }
    pub fn set_notepad_text(&self, s: &str) {
        self.app.set_notepad_text(s.into());
    }
    pub fn set_notepad_status(&self, s: &str) {
        self.app.set_notepad_status(s.into());
    }
    pub fn set_mon_processes(&self, s: &str) {
        self.app.set_mon_processes(s.into());
    }
    pub fn set_mon_uptime(&self, s: &str) {
        self.app.set_mon_uptime(s.into());
    }
    pub fn set_mon_heap_text(&self, s: &str) {
        self.app.set_mon_heap_text(s.into());
    }
    pub fn set_mon_frames_text(&self, s: &str) {
        self.app.set_mon_frames_text(s.into());
    }
    pub fn set_mon_net(&self, s: &str) {
        self.app.set_mon_net(s.into());
    }
    pub fn set_mon_tab(&self, n: i32) {
        self.app.set_mon_tab(n);
    }
    pub fn set_mon_heap_pct(&self, pct: i32) {
        self.app.set_mon_heap_pct(pct);
    }
    pub fn set_mon_frames_pct(&self, pct: i32) {
        self.app.set_mon_frames_pct(pct);
    }
    pub fn set_display_text(&self, s: &str) {
        self.app.set_display_text(s.into());
    }
    pub fn set_net_text(&self, s: &str) {
        self.app.set_net_text(s.into());
    }

    // -- Window state owned by the kernel (single source of truth) --
    pub fn set_active_win(&self, n: i32) {
        self.app.set_active_win(n);
    }
    pub fn set_explorer_open(&self, open: bool) {
        self.app.set_explorer_open(open);
    }
    pub fn set_explorer_min(&self, m: bool) {
        self.app.set_explorer_min(m);
    }
    pub fn set_terminal_open(&self, open: bool) {
        self.app.set_terminal_open(open);
    }
    pub fn set_terminal_min(&self, m: bool) {
        self.app.set_terminal_min(m);
    }
    pub fn set_monitor_open(&self, open: bool) {
        self.app.set_monitor_open(open);
    }
    pub fn set_monitor_min(&self, m: bool) {
        self.app.set_monitor_min(m);
    }
    pub fn set_notepad_open(&self, open: bool) {
        self.app.set_notepad_open(open);
    }
    pub fn set_notepad_min(&self, m: bool) {
        self.app.set_notepad_min(m);
    }
    pub fn set_about_open(&self, open: bool) {
        self.app.set_about_open(open);
    }
    pub fn set_about_min(&self, m: bool) {
        self.app.set_about_min(m);
    }
    pub fn set_settings_open(&self, open: bool) {
        self.app.set_settings_open(open);
    }
    pub fn set_settings_min(&self, m: bool) {
        self.app.set_settings_min(m);
    }
    pub fn set_downloads_open(&self, open: bool) {
        self.app.set_downloads_open(open);
    }
    pub fn set_downloads_min(&self, m: bool) {
        self.app.set_downloads_min(m);
    }
    /// ThemeConfig: preset 0 Obsidian Glass, 1 Fluent Dark,
    /// 2 Frosted Light (light-theme is derived from this).
    pub fn set_theme_preset(&self, preset: i32) {
        self.app.set_theme_preset(preset);
    }
    pub fn set_accent_idx(&self, idx: i32) {
        self.app.set_accent_idx(idx);
    }
    pub fn set_mica_idx(&self, idx: i32) {
        self.app.set_mica_idx(idx);
    }
    pub fn set_dock_size(&self, size: i32) {
        self.app.set_dock_size(size);
    }
    pub fn set_dock_style(&self, style: i32) {
        self.app.set_dock_style(style);
    }
    pub fn set_clock_24h(&self, on: bool) {
        self.app.set_clock_24h(on);
    }
    pub fn set_show_search(&self, on: bool) {
        self.app.set_show_search(on);
    }
    pub fn set_wallpaper_idx(&self, idx: i32) {
        self.app.set_wallpaper_idx(idx);
    }
    pub fn set_quicklook_open(&self, open: bool) {
        self.app.set_quicklook_open(open);
    }
    pub fn set_quicklook_title(&self, s: &str) {
        self.app.set_quicklook_title(s.into());
    }
    pub fn set_quicklook_text(&self, s: &str) {
        self.app.set_quicklook_text(s.into());
    }
    pub fn set_quicklook_info(&self, s: &str) {
        self.app.set_quicklook_info(s.into());
    }
    pub fn on_quicklook_req<F: Fn() + 'static>(&self, f: F) {
        self.app.on_quicklook_req(move || f());
    }
    /// Push the latest kernel snapshot's process rows (real
    /// scheduler state; CPU/Memory stay "N/A" until accounting
    /// lands).
    pub fn set_processes_model(&self, rows: Vec<ProcessRow>) {
        self.app
            .set_processes(slint::ModelRc::new(slint::VecModel::from(rows)));
    }
    pub fn set_mon_pass_text(&self, s: &str) {
        self.app.set_mon_pass_text(s.into());
    }
    pub fn set_mon_stale(&self, stale: bool) {
        self.app.set_mon_stale(stale);
    }
    fn heat_color(argb: u32) -> slint::Color {
        slint::Color::from_argb_f32(
            ((argb >> 24) & 0xFF) as f32 / 255.0,
            ((argb >> 16) & 0xFF) as f32 / 255.0,
            ((argb >> 8) & 0xFF) as f32 / 255.0,
            (argb & 0xFF) as f32 / 255.0,
        )
    }
    pub fn set_mon_heat_heap(&self, argb: u32) {
        self.app.set_mon_heat_heap(Self::heat_color(argb));
    }
    pub fn set_mon_heat_frames(&self, argb: u32) {
        self.app.set_mon_heat_frames(Self::heat_color(argb));
    }

    pub fn on_term_exec<F: Fn(slint::SharedString) + 'static>(&self, f: F) {
        self.app.on_term_exec(f);
    }

    fn dispatch(&self, event: WindowEvent) {
        self.window.dispatch_event(event);
    }

    pub fn pointer_moved(&self, x: i32, y: i32) {
        self.dispatch(WindowEvent::PointerMoved {
            position: LogicalPosition::new(x as f32, y as f32),
        });
    }

    pub fn pointer_pressed(&self, x: i32, y: i32) {
        self.dispatch(WindowEvent::PointerPressed {
            position: LogicalPosition::new(x as f32, y as f32),
            button: PointerEventButton::Left,
        });
    }

    pub fn pointer_released(&self, x: i32, y: i32) {
        self.dispatch(WindowEvent::PointerReleased {
            position: LogicalPosition::new(x as f32, y as f32),
            button: PointerEventButton::Left,
        });
    }

    /// Dispatch one typed character / named key to the focused item
    /// (e.g. the Start search box). `text` is the Slint key text.
    pub fn key_pressed(&self, text: &str) {
        self.dispatch(WindowEvent::KeyPressed { text: text.into() });
    }

    pub fn key_released(&self, text: &str) {
        self.dispatch(WindowEvent::KeyReleased { text: text.into() });
    }

    /// Mark the window needing redraw (call after property changes
    /// made outside Slint event dispatch).
    pub fn request_redraw(&self) {
        self.window.request_redraw();
    }

    /// Render into the owned buffer if a redraw was requested.
    /// Returns the dirty rects (empty when nothing was redrawn).
    pub fn render(&mut self) -> RenderOutcome {
        let mut outcome = RenderOutcome {
            rects: [(0, 0, 0, 0); MAX_DIRTY],
            count: 0,
        };
        let width = self.width as usize;
        let buffer = &mut self.buffer;
        let drawn = self.window.draw_if_needed(|renderer| {
            let region = renderer.render(&mut buffer[..], width);
            let bb_origin = region.bounding_box_origin();
            let bb_size = region.bounding_box_size();
            let mut n = 0usize;
            for (pos, size) in region.iter() {
                if n < MAX_DIRTY {
                    outcome.rects[n] = (pos.x as i32, pos.y as i32, size.width, size.height);
                    n += 1;
                } else {
                    // More rects than we track: collapse to bounding box.
                    outcome.rects = [(
                        bb_origin.x as i32,
                        bb_origin.y as i32,
                        bb_size.width,
                        bb_size.height,
                    ); MAX_DIRTY];
                    n = 1;
                    break;
                }
            }
            outcome.count = n;
        });
        if !drawn {
            outcome.count = 0;
        }
        outcome
    }
}

/// Composite the shell's dirty rects from premultiplied RGBA over a
/// `0x00RRGGBB`-byte backbuffer (the kernel's wallpaper-primed
/// `GopSink` memory, `pitch_bytes` stride). Transparent pixels leave
/// the wallpaper untouched; opaque pixels overwrite; partial alpha
/// blends. Returns pixels written. All coordinates clipped;
/// out-of-range pixels are skipped (never panics).
///
/// `mica` (when `Some`) is a blurred+tinted backdrop sampled at
/// the pixel's absolute screen coordinates: translucent pixels
/// blend over the Mica sample instead of over `dst`, so taskbar /
/// Start / flyout surfaces show the blurred wallpaper glow under
/// their alpha while opaque pixels still overwrite. Dirty-rect
/// only -- no per-frame blur ever runs.
///
/// `mica_clip` (when `Some`) restricts Mica sampling strictly
/// inside the given rect (the inner rounded frame of a window /
/// Start / dock pill): translucent pixels outside the clip blend
/// over `dst` (the sharp wallpaper) instead. With the PNG shadow
/// slices deleted (Step 0), no translucent pixels exist outside
/// frame bounds, so the kernel passes the dirty rect itself.
///
/// Audit (2026-12-22 text-noise bug): `src` channels are ALREADY
/// premultiplied (`PremultipliedRgbaColor` fields), so the blend is
/// `out = src + dst*(255-a)/255` with NO second multiply by alpha;
/// all math is widened to `u32` (max term 255 + 255, no `u8`
/// wraparound); destination byte order is B,G,R,0 (LE word
/// `0x00RRGGBB`), matching `win32k::GopSink`.
pub fn composite_dirty(
    src: &[PremultipliedRgbaColor],
    src_stride_px: u32,
    src_w: u32,
    src_h: u32,
    dst: &mut [u8],
    pitch_bytes: usize,
    rects: &[PxRect],
    mica: Option<(&[u32], u32, u32)>,
    mica_clip: Option<PxRect>,
) -> u32 {
    let mut written: u32 = 0;
    let pitch_px = pitch_bytes / 4;
    if pitch_bytes % 4 != 0 || pitch_px < src_w as usize {
        return 0;
    }
    for &(x, y, w, h) in rects {
        if w == 0 || h == 0 {
            continue;
        }
        let x0 = x.max(0) as i64;
        let y0 = y.max(0) as i64;
        let x1 = (x as i64 + w as i64).min(src_w as i64).max(x0);
        let y1 = (y as i64 + h as i64).min(src_h as i64).max(y0);
        for yy in y0..y1 {
            let src_row = yy as usize * src_stride_px as usize;
            let dst_row = yy as usize * pitch_bytes;
            for xx in x0..x1 {
                let Some(px) = src.get(src_row + xx as usize) else {
                    continue;
                };
                let off = dst_row + xx as usize * 4;
                if off + 4 > dst.len() {
                    continue;
                }
                let a = px.alpha as u32;
                if a == 0 {
                    continue;
                }
                if a == 255 {
                    dst[off] = px.blue;
                    dst[off + 1] = px.green;
                    dst[off + 2] = px.red;
                    dst[off + 3] = 0;
                } else {
                    let inv = 255 - a;
                    let in_mica_clip = match mica_clip {
                        Some((cx, cy, cw, ch)) => {
                            xx >= cx as i64
                                && xx < cx as i64 + cw as i64
                                && yy >= cy as i64
                                && yy < cy as i64 + ch as i64
                        }
                        None => true,
                    };
                    if in_mica_clip {
                        if let Some((mica_buf, mw, mh)) = mica {
                        let mx = (xx as u64 * mw as u64 / src_w as u64) as usize;
                        let my = (yy as u64 * mh as u64 / src_h as u64) as usize;
                        if let Some(&mp) = mica_buf.get(my * mw as usize + mx) {
                            let blend =
                                |s: u8, m: u8| -> u8 { (s as u32 + m as u32 * inv / 255) as u8 };
                            dst[off] = blend(px.blue, (mp & 0xFF) as u8);
                            dst[off + 1] = blend(px.green, ((mp >> 8) & 0xFF) as u8);
                            dst[off + 2] = blend(px.red, ((mp >> 16) & 0xFF) as u8);
                            dst[off + 3] = 0;
                            written += 1;
                            continue;
                        }
                        }
                    }
                    let blend = |s: u8, d: u8| -> u8 { (s as u32 + d as u32 * inv / 255) as u8 };
                    dst[off] = blend(px.blue, dst[off]);
                    dst[off + 1] = blend(px.green, dst[off + 1]);
                    dst[off + 2] = blend(px.red, dst[off + 2]);
                    dst[off + 3] = 0;
                }
                written += 1;
            }
        }
    }
    written
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn composite_dirty_blends_over_wallpaper() {
        // dst word 0x00102030 (bytes B=0x30,G=0x20,R=0x10) = wallpaper.
        let mut dst = vec![0u8; 4 * 4 * 4];
        for px_ in dst.chunks_exact_mut(4) {
            px_.copy_from_slice(&[0x30, 0x20, 0x10, 0]);
        }
        let src = [
            PremultipliedRgbaColor {
                red: 0,
                green: 0,
                blue: 0,
                alpha: 0,
            },
            PremultipliedRgbaColor {
                red: 255,
                green: 0,
                blue: 0,
                alpha: 255,
            },
            PremultipliedRgbaColor {
                red: 100,
                green: 0,
                blue: 0,
                alpha: 128,
            },
        ];
        let n = composite_dirty(&src, 3, 3, 1, &mut dst, 16, &[(0, 0, 3, 1)], None, None);
        assert_eq!(n, 2, "transparent pixel must not count/write");
        assert_eq!(dst[0..4], [0x30, 0x20, 0x10, 0]);
        assert_eq!(dst[4..8], [0, 0, 255, 0]);
        // blend: R = 100 + 0x10*(255-128)/255 = 100 + 7 = 107
        assert_eq!(dst[10], 107);
        // Ghost-restore sequence (kernel protocol): hover paint gone ->
        // restore clean wallpaper bytes for the rect, then composite the
        // cleared (alpha=0) frame -> dst must equal the original exactly.
        let mut dst2 = vec![0u8; 4 * 4 * 4];
        for px_ in dst2.chunks_exact_mut(4) {
            px_.copy_from_slice(&[0x30, 0x20, 0x10, 0]);
        }
        let orig = dst2.clone();
        let mut hover = [PremultipliedRgbaColor::default(); 4];
        hover[1] = PremultipliedRgbaColor {
            red: 40,
            green: 40,
            blue: 44,
            alpha: 217,
        };
        composite_dirty(&hover, 4, 4, 4, &mut dst2, 16, &[(1, 0, 1, 1)], None, None);
        assert_ne!(dst2[4..8], orig[4..8], "hover must paint");
        dst2[4..8].copy_from_slice(&orig[4..8]); // wallpaper restore
        let cleared = [PremultipliedRgbaColor::default(); 4];
        composite_dirty(&cleared, 4, 4, 4, &mut dst2, 16, &[(1, 0, 1, 1)], None, None);
        assert_eq!(dst2, orig, "unhover must restore exact wallpaper");
        // dst holding only the transparent first pixel: nothing written
        let mut tiny = vec![0u8; 4];
        assert_eq!(
            composite_dirty(&src, 3, 3, 1, &mut tiny, 16, &[(0, 0, 3, 1)], None, None),
            0
        );
        let _ = dst;
    }

    #[test]
    fn composite_dirty_mica_backdrop() {
        // Translucent pixel must blend over the Mica sample (not over
        // the dst wallpaper), at the pixel's absolute coordinates.
        let mut dst = vec![0u8; 4 * 2 * 4];
        for px_ in dst.chunks_exact_mut(4) {
            px_.copy_from_slice(&[0x30, 0x20, 0x10, 0]); // sharp wallpaper
        }
        // 2x1 mica cache: left 0x00102030 (dim), right 0x00C0C8D0 (bright).
        let mica: [u32; 2] = [0x0010_2030, 0x00C0_C8D0];
        let src = [PremultipliedRgbaColor {
            red: 0,
            green: 0,
            blue: 0,
            alpha: 128,
        }; 4];
        let n = composite_dirty(
            &src,
            4,
            4,
            1,
            &mut dst,
            16,
            &[(0, 0, 4, 1)],
            Some((&mica, 2, 1)),
            Some((0, 0, 4, 1)),
        );
        assert_eq!(n, 4);
        // x=0,1 sample mica[0] (B=0x30,G=0x20,R=0x10): blend = 0 + m*127/255
        assert_eq!(dst[0], (0x30u32 * 127 / 255) as u8);
        assert_eq!(dst[2], (0x10u32 * 127 / 255) as u8);
        // x=2,3 sample mica[1] (B=0xD0,G=0xC8,R=0xC0)
        assert_eq!(dst[8], (0xD0u32 * 127 / 255) as u8);
        assert_eq!(dst[10], (0xC0u32 * 127 / 255) as u8);
    }

    #[test]
    fn mica_clip_keeps_outside_pixels_on_wallpaper() {
        // Step 0 regression: with a pure black WALLPAPER_SHARP and a
        // #202020 MICA_TINTED_SLINT, a translucent pixel strictly
        // outside the mica clip (the inner rounded frame) must stay
        // RGB (0,0,0); a pixel inside the clip blends over Mica.
        let mut dst = vec![0u8; 4 * 4 * 4]; // 4x4, all black
        let mica: [u32; 1] = [0x0020_2020]; // #202020
        // Translucent black glass (alpha 128) over all 4x4 pixels.
        let src = [PremultipliedRgbaColor {
            red: 0,
            green: 0,
            blue: 0,
            alpha: 128,
        }; 16];
        let n = composite_dirty(
            &src,
            4,
            4,
            4,
            &mut dst,
            16,
            &[(0, 0, 4, 4)],
            Some((&mica, 1, 1)),
            Some((1, 1, 2, 2)), // inner frame only
        );
        assert_eq!(n, 16);
        // Outside the clip: blend over black wallpaper -> stays black.
        for (x, y) in [(0usize, 0usize), (3, 0), (0, 3), (3, 3), (1, 0)] {
            let off = (y * 4 + x) * 4;
            assert_eq!(
                &dst[off..off + 3],
                &[0, 0, 0],
                "pixel ({x},{y}) outside mica clip must stay black"
            );
        }
        // Inside the clip: blend over #202020 -> (32*127/255) = 15.
        let off = (1 * 4 + 1) * 4;
        assert_eq!(dst[off], 15, "inside pixel must blend over Mica");
        assert_eq!(dst[off + 1], 15);
        assert_eq!(dst[off + 2], 15);
    }

    #[test]
    fn shell_renders_taskbar_and_upright_text() {
        let mut shell = Shell::new(640, 480).expect("shell");
        shell.set_clock_text("12:34");
        shell.on_app_activated(|name| {
            // Recorded below via start_open side effects only; keep handler trivial.
            let _ = name;
        });
        shell.request_redraw();
        let out = shell.render();
        assert!(out.count >= 1, "first frame must be dirty");
        let buf = shell.buffer();
        // Left dock island background (270, 418): rustyfiles
        // glass fill #1C1C1E @ 0.72 -> premultiplied alpha 184.
        let c = buf[418 * 640 + 270];
        assert_eq!(c.alpha, 184, "dock island alpha {}", c.alpha);
        assert!(
            c.red < 60 && c.green < 60 && c.blue < 70,
            "taskbar dark glass: {c:?}"
        );
        // Desktop corner stays transparent (wallpaper shows through).
        let corner = buf[5 * 640 + 5];
        assert_eq!(corner.alpha, 0, "corner must be transparent: {corner:?}");
        if let Ok(path) = std::env::var("SHELL_UI_DUMP_PPM") {
            let mut ppm: Vec<u8> = Vec::new();
            ppm.extend_from_slice(b"P6\n640 480\n255\n");
            for p in buf.iter() {
                let a = p.alpha as u32;
                let inv = 255 - a;
                let bg = [12u32, 12, 16];
                ppm.push((p.red as u32 + bg[0] * inv / 255) as u8);
                ppm.push((p.green as u32 + bg[1] * inv / 255) as u8);
                ppm.push((p.blue as u32 + bg[2] * inv / 255) as u8);
            }
            std::fs::write(&path, ppm).expect("ppm dump");
        }
        // Clock-text uprightness guard (right dock island,
        // Inter-Regular 13px; y-band straddles the baseline).
        // Flipped glyphs would ink the band below the baseline instead.
        let clock_bright = |y0: usize, y1: usize| -> usize {
            let mut n = 0;
            for y in y0..y1 {
                for x in 270..630usize {
                    let p = buf[y * 640 + x];
                    if p.alpha > 200 && p.red > 200 && p.green > 200 && p.blue > 200 {
                        n += 1;
                    }
                }
            }
            n
        };
        // Time line ink sits at 428..446 (13px, explicit layout);
        // below the baseline (448+) only the dim date line lives,
        // which falls under the >200 bright threshold.
        let upper = clock_bright(426, 448);
        let lower = clock_bright(448, 462);
        assert!(
            upper > 20,
            "clock ink missing above baseline: upper={upper}"
        );
        assert!(
            upper > lower * 2,
            "text looks vertically flipped: upper={upper} lower={lower}"
        );
        // Glyph-shape guard (regression for the 2026-12-22 text-noise
        // bug): the "Explorer" desktop label must segment into exactly
        // 8 letter clusters separated by empty columns, with clean
        // margins above/below. Corrupted glyph alpha fills the glyph
        // boxes with speckle and breaks these properties.
        {
            // Premultiplied threshold ~170 composited: thin 12px strokes
            // core at alpha ~170-200; >200 splits letters like 'x'.
            let bright_at = |x: usize, y: usize| {
                let p = buf[y * 640 + x];
                p.red > 160 && p.green > 160 && p.blue > 160
            };
            // Label band only (y 74..96): the desktop icon above
            // it is legitimately bright and must not merge letter
            // columns into one cluster.
            let (bx0, by0, bx1, by1) = (8usize, 74usize, 128usize, 96usize);
            let mut cols = [false; 120];
            let mut rows = [false; 22];
            for y in by0..by1 {
                for x in bx0..bx1 {
                    if bright_at(x, y) {
                        cols[x - bx0] = true;
                        rows[y - by0] = true;
                    }
                }
            }
            let mut clusters = 0usize;
            let mut in_run = false;
            for &c in &cols {
                if c && !in_run {
                    clusters += 1;
                }
                in_run = c;
            }
            assert_eq!(clusters, 8, "'Explorer' must segment into 8 letters");
            assert!(rows.iter().filter(|&&r| r).count() >= 5, "label rows");
            // Clean 2px margins directly above/below the ink band.
            let top = rows.iter().position(|&r| r).unwrap() + by0;
            let bottom = rows.iter().rposition(|&r| r).unwrap() + by0;
            for y in (top - 2)..top {
                for x in bx0..bx1 {
                    assert!(!bright_at(x, y), "speckle above label at y={y}");
                }
            }
            for y in (bottom + 1)..=(bottom + 2) {
                for x in bx0..bx1 {
                    assert!(!bright_at(x, y), "speckle below label at y={y}");
                }
            }
        }
        // Optional PPM dump for text-only pixel analysis scripts
        // (template correlation vs PIL/FreeType renders; never viewed).
        if let Ok(path) = std::env::var("SHELL_UI_DUMP_PPM") {
            let mut ppm: Vec<u8> = Vec::new();
            ppm.extend_from_slice(b"P6\n640 480\n255\n");
            for p in buf.iter() {
                let a = p.alpha as u32;
                let inv = 255 - a;
                let bg = [12u32, 12, 16];
                ppm.push((p.red as u32 + bg[0] * inv / 255) as u8);
                ppm.push((p.green as u32 + bg[1] * inv / 255) as u8);
                ppm.push((p.blue as u32 + bg[2] * inv / 255) as u8);
            }
            std::fs::write(&path, ppm).expect("ppm dump");
        }
        // Dirty-scope diagnostics (Step 0): empty moves must not redraw
        // at all; hover must dirty only the hovered element's rect.
        {
            let area = |o: &RenderOutcome| -> u64 {
                o.rects[..o.count]
                    .iter()
                    .map(|r| r.2 as u64 * r.3 as u64)
                    .sum()
            };
            shell.pointer_moved(300, 100);
            let o = shell.render();
            assert_eq!(
                o.count,
                0,
                "empty-wallpaper move must not redraw: {:?}",
                &o.rects[..o.count]
            );
            shell.pointer_moved(68, 64); // DesktopIcon 1 hover
            let o = shell.render();
            assert!(
                o.count >= 1 && area(&o) <= 20_000,
                "icon hover dirty too large: {:?} area={}",
                &o.rects[..o.count],
                area(&o)
            );
            shell.pointer_moved(70, 66); // move within same icon
            let o = shell.render();
            assert_eq!(
                o.count,
                0,
                "move within hovered icon must not redraw: {:?}",
                &o.rects[..o.count]
            );
            shell.pointer_moved(400, 60); // unhover to empty wallpaper
            let o = shell.render();
            assert!(
                o.count >= 1 && area(&o) <= 20_000,
                "unhover dirty too large: {:?} area={}",
                &o.rects[..o.count],
                area(&o)
            );
            shell.pointer_moved(420, 60);
            let o = shell.render();
            assert_eq!(
                o.count,
                0,
                "empty move after unhover must not redraw: {:?}",
                &o.rects[..o.count]
            );
        }
        // Idle render: nothing redraws without new events.
        let idle = shell.render();
        assert_eq!(idle.count, 0, "idle frame must not redraw");
    }
}
