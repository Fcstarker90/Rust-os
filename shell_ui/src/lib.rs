#![cfg_attr(not(test), no_std)]
//! Slint 1.19 Fluent-look desktop shell for NTOS (Phase 3 spike).
//!
//! Owns a `MinimalSoftwareWindow` + the generated `MainWindow`
//! component and renders into an owned premultiplied-RGBA buffer with
//! `RepaintBufferType::ReusedBuffer` (dirty-region partial rendering).
//! The kernel composites dirty rects over the wallpaper-primed
//! backbuffer (`composite_dirty`) and flushes only those rects to GOP.
//! Text uses the embedded Inter bitmap font (`font.rs`, OFL); icons
//! are embedded PNGs (`ui/main.slint` `@image-url`).

extern crate alloc;

mod font;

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
        let font = font::load_inter().ok_or("embedded Inter font blob malformed")?;
        let window = MinimalSoftwareWindow::new(RepaintBufferType::ReusedBuffer);
        slint::platform::set_platform(Box::new(ShellPlatform(window.clone())))
            .map_err(|_| "slint platform already installed")?;
        window.set_size(PhysicalSize::new(width, height));
        // SAFETY of registration: `font` is a leaked 'static built from
        // the include_bytes blob; the renderer keeps it in a thread-local
        // (single-threaded feature) registry for the session lifetime.
        window.renderer().register_bitmap_font(font);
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

    pub fn set_status_text(&self, text: &str) {
        self.app.set_status_text(text.into());
    }

    pub fn start_open(&self) -> bool {
        self.app.get_start_open()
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
pub fn composite_dirty(
    src: &[PremultipliedRgbaColor],
    src_stride_px: u32,
    src_w: u32,
    src_h: u32,
    dst: &mut [u8],
    pitch_bytes: usize,
    rects: &[PxRect],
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
    fn inter_font_blob_parses_with_sane_metrics() {
        let font = font::load_inter().expect("font blob");
        assert_eq!(&font.family_name[..], b"Inter");
        assert_eq!(font.weight, 400);
        assert_eq!(font.units_per_em, 2048.0);
        assert!(font.ascent > 0.0 && font.descent < 0.0);
        assert!(font.cap_height > font.x_height && font.x_height > 0.0);
        let map = font.character_map.as_slice();
        assert!(map.windows(2).all(|w| w[0] < w[1]), "char map sorted");
        for c in ['A', 'g', ' ', '·', '0'] {
            assert!(map.contains(&c), "missing {c:?}");
        }
        assert_eq!(font.glyphs.len(), 8);
        // Glyph-set at 13px: 'A' sits on the baseline (ymin == 0),
        // 'g' descends below it (ymin < 0), space has no ink.
        let set = &font.glyphs[2]; // SIZES = [10,12,13,...]
        assert_eq!(set.pixel_size, 13);
        let idx = |c: char| map.iter().position(|&m| m == c).unwrap();
        let a = &set.glyph_data[idx('A')];
        assert_eq!(a.y, 0, "'A' ymin must be 0");
        assert!(a.width > 0 && a.height > 0);
        assert_eq!(a.data.len() as i16, a.width * a.height);
        assert!(a.x_advance > 0);
        let g = &set.glyph_data[idx('g')];
        assert!(g.y < 0, "'g' ymin must be negative, got {}", g.y);
        let sp = &set.glyph_data[idx(' ')];
        assert!(sp.data.is_empty());
        assert!(sp.x_advance > 0);
    }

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
        let n = composite_dirty(&src, 3, 3, 1, &mut dst, 16, &[(0, 0, 3, 1)]);
        assert_eq!(n, 2, "transparent pixel must not count/write");
        assert_eq!(dst[0..4], [0x30, 0x20, 0x10, 0]);
        assert_eq!(dst[4..8], [0, 0, 255, 0]);
        // blend: R = 100 + 0x10*(255-128)/255 = 100 + 7 = 107
        assert_eq!(dst[10], 107);
        // dst holding only the transparent first pixel: nothing written
        let mut tiny = vec![0u8; 4];
        assert_eq!(
            composite_dirty(&src, 3, 3, 1, &mut tiny, 16, &[(0, 0, 3, 1)]),
            0
        );
        let _ = dst;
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
        // Taskbar center (320, 480-68+28=440): dark glass, mostly opaque.
        let c = buf[440 * 640 + 320];
        assert!(c.alpha > 200, "taskbar alpha {}", c.alpha);
        assert!(
            c.red < 60 && c.green < 60 && c.blue < 70,
            "taskbar dark glass: {c:?}"
        );
        // Desktop corner stays transparent (wallpaper shows through).
        let corner = buf[5 * 640 + 5];
        assert_eq!(corner.alpha, 0, "corner must be transparent: {corner:?}");
        // 'NTOS' title ink: bright pixels in the text band. Card at
        // (220,140), padding 28 -> text top ~168, baseline ~191.
        // Flipped glyphs would ink the band below the baseline instead.
        let bright = |y0: usize, y1: usize| -> usize {
            let mut n = 0;
            for y in y0..y1 {
                for x in 248..340usize {
                    let p = buf[y * 640 + x];
                    if p.alpha > 200 && p.red > 200 && p.green > 200 && p.blue > 200 {
                        n += 1;
                    }
                }
            }
            n
        };
        let upper = bright(165, 190);
        let lower = bright(193, 225);
        assert!(
            upper > 20,
            "title ink missing above baseline: upper={upper}"
        );
        assert!(
            upper > lower * 2,
            "text looks vertically flipped: upper={upper} lower={lower}"
        );
        // Idle render: nothing redraws without new events.
        let idle = shell.render();
        assert_eq!(idle.count, 0, "idle frame must not redraw");
    }
}
