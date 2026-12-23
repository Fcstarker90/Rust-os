//! Pure-Rust CPU GPUI `Scene` rasterizer into premultiplied BGRA8888 (`0xAARRGGBB`).
//!
//! Supports:
//! - Rounded-rect `Quad`s (solid fill, SDF antialiased corners, crisp border)
//! - Smooth analytical rounded-rect `Shadow`s (zero boxy seams)
//! - `MonochromeSprite` (8-bit coverage masks for antialiased text & SVG icons)
//! - `PolychromeSprite` (BGRA image blits)
//! - `Underline`s and `Path` polylines (charts/sparklines)
//! - Scissor `ClipRect` clipping on every primitive.

use crate::text::{FontFace, NtosTextSystem};

#[derive(Clone, Copy, Debug, Default)]
pub struct Color {
    pub r: u8,
    pub g: u8,
    pub b: u8,
    pub a: u8,
}

impl Color {
    pub const fn rgba(r: u8, g: u8, b: u8, a: u8) -> Self {
        Self { r, g, b, a }
    }
    pub const fn hex(rgb: u32, a: u8) -> Self {
        Self {
            r: ((rgb >> 16) & 0xFF) as u8,
            g: ((rgb >> 8) & 0xFF) as u8,
            b: (rgb & 0xFF) as u8,
            a,
        }
    }
    pub const fn from_argb(argb: u32) -> Self {
        Self {
            a: ((argb >> 24) & 0xFF) as u8,
            r: ((argb >> 16) & 0xFF) as u8,
            g: ((argb >> 8) & 0xFF) as u8,
            b: (argb & 0xFF) as u8,
        }
    }
}

#[derive(Clone, Copy, Debug)]
pub struct Rect {
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
}

impl Rect {
    pub const fn new(x: f32, y: f32, w: f32, h: f32) -> Self {
        Self { x, y, w, h }
    }
    pub fn contains(&self, px: f32, py: f32) -> bool {
        px >= self.x && py >= self.y && px < self.x + self.w && py < self.y + self.h
    }
}

#[derive(Clone, Copy, Debug)]
pub struct ClipRect {
    pub x0: i32,
    pub y0: i32,
    pub x1: i32,
    pub y1: i32,
}

impl ClipRect {
    pub const fn full(w: usize, h: usize) -> Self {
        Self {
            x0: 0,
            y0: 0,
            x1: w as i32,
            y1: h as i32,
        }
    }
    pub fn intersect(self, other: Self) -> Self {
        Self {
            x0: self.x0.max(other.x0),
            y0: self.y0.max(other.y0),
            x1: self.x1.min(other.x1),
            y1: self.y1.min(other.y1),
        }
    }
}

/// Premultiplied-alpha blend of straight-alpha `(r, g, b, eff_a)` over a
/// premultiplied BGRA8888 (`0xAARRGGBB`) destination pixel.
#[inline(always)]
fn blend_pixel(dst: &mut u32, r: u8, g: u8, b: u8, eff_a: u8) {
    if eff_a == 0 {
        return;
    }
    if eff_a == 255 {
        *dst = 0xFF00_0000 | ((r as u32) << 16) | ((g as u32) << 8) | (b as u32);
        return;
    }
    let a = eff_a as u32;
    let inv = 255 - a;
    let d = *dst;
    let da = (d >> 24) & 0xFF;
    let dr = (d >> 16) & 0xFF;
    let dg = (d >> 8) & 0xFF;
    let db = d & 0xFF;
    let sr = (r as u32 * a + 127) / 255;
    let sg = (g as u32 * a + 127) / 255;
    let sb = (b as u32 * a + 127) / 255;
    let oa = (a + (da * inv + 127) / 255).min(255);
    let or = (sr + (dr * inv + 127) / 255).min(255);
    let og = (sg + (dg * inv + 127) / 255).min(255);
    let ob = (sb + (db * inv + 127) / 255).min(255);
    *dst = (oa << 24) | (or << 16) | (og << 8) | ob;
}

/// Signed distance to a rounded rectangle centered at `(cx, cy)` with half-extents `(hx, hy)` and radius `r`.
#[inline(always)]
fn rounded_rect_sdf(px: f32, py: f32, cx: f32, cy: f32, hx: f32, hy: f32, r: f32) -> f32 {
    let qx = (px - cx).abs() - (hx - r);
    let qy = (py - cy).abs() - (hy - r);
    let ox = qx.max(0.0);
    let oy = qy.max(0.0);
    (ox * ox + oy * oy).sqrt() + qx.max(qy).min(0.0) - r
}

/// CPU framebuffer target for GPUI `Scene` primitives.
pub struct CpuCanvas<'a> {
    pub pixels: &'a mut [u32],
    pub width: usize,
    pub height: usize,
    pub clip: ClipRect,
}

impl<'a> CpuCanvas<'a> {
    pub fn new(pixels: &'a mut [u32], width: usize, height: usize) -> Self {
        Self {
            pixels,
            width,
            height,
            clip: ClipRect::full(width, height),
        }
    }

    pub fn clear(&mut self, color: Color) {
        let a = color.a as u32;
        let r = (color.r as u32 * a + 127) / 255;
        let g = (color.g as u32 * a + 127) / 255;
        let b = (color.b as u32 * a + 127) / 255;
        let px = (a << 24) | (r << 16) | (g << 8) | b;
        self.pixels.fill(px);
    }

    /// Analytical rounded-rectangle drop shadow (smooth Gaussian-like falloff).
    pub fn draw_shadow(&mut self, rect: Rect, radius: f32, blur: f32, color: Color) {
        let blur = blur.max(1.0);
        let pad = blur * 1.5;
        let x0 = ((rect.x - pad).floor() as i32).max(self.clip.x0);
        let y0 = ((rect.y - pad).floor() as i32).max(self.clip.y0);
        let x1 = ((rect.x + rect.w + pad).ceil() as i32).min(self.clip.x1);
        let y1 = ((rect.y + rect.h + pad).ceil() as i32).min(self.clip.y1);
        if x0 >= x1 || y0 >= y1 {
            return;
        }
        let hx = rect.w * 0.5;
        let hy = rect.h * 0.5;
        let cx = rect.x + hx;
        let cy = rect.y + hy;
        let r = radius.min(hx).min(hy).max(0.0);
        for py in y0..y1 {
            let row = py as usize * self.width;
            let fy = py as f32 + 0.5;
            for px in x0..x1 {
                let d = rounded_rect_sdf(px as f32 + 0.5, fy, cx, cy, hx, hy, r);
                if d >= pad {
                    continue;
                }
                let t = if d <= 0.0 { 1.0 } else { (1.0 - d / pad).powi(2) };
                let a = ((color.a as f32) * t).clamp(0.0, 255.0) as u8;
                blend_pixel(&mut self.pixels[row + px as usize], color.r, color.g, color.b, a);
            }
        }
    }

    /// SDF antialiased rounded-rectangle quad with optional crisp border.
    pub fn draw_quad(
        &mut self,
        rect: Rect,
        radius: f32,
        fill: Color,
        border_w: f32,
        border: Color,
    ) {
        let x0 = (rect.x.floor() as i32).max(self.clip.x0);
        let y0 = (rect.y.floor() as i32).max(self.clip.y0);
        let x1 = ((rect.x + rect.w).ceil() as i32).min(self.clip.x1);
        let y1 = ((rect.y + rect.h).ceil() as i32).min(self.clip.y1);
        if x0 >= x1 || y0 >= y1 {
            return;
        }
        let hx = rect.w * 0.5;
        let hy = rect.h * 0.5;
        let cx = rect.x + hx;
        let cy = rect.y + hy;
        let r = radius.min(hx).min(hy).max(0.0);
        for py in y0..y1 {
            let row = py as usize * self.width;
            let fy = py as f32 + 0.5;
            for px in x0..x1 {
                let d = rounded_rect_sdf(px as f32 + 0.5, fy, cx, cy, hx, hy, r);
                if d >= 0.75 {
                    continue;
                }
                let outer_cov = (0.5 - d).clamp(0.0, 1.0);
                let dst = &mut self.pixels[row + px as usize];
                if fill.a > 0 {
                    let fa = ((fill.a as f32) * outer_cov) as u8;
                    blend_pixel(dst, fill.r, fill.g, fill.b, fa);
                }
                if border_w > 0.0 && border.a > 0 && d > -border_w - 0.5 {
                    let inner_cov = (d + border_w + 0.5).clamp(0.0, 1.0);
                    let ba = ((border.a as f32) * outer_cov * inner_cov) as u8;
                    blend_pixel(dst, border.r, border.g, border.b, ba);
                }
            }
        }
    }

    /// Draw antialiased text using `NtosTextSystem` (`MonochromeSprite` path).
    pub fn draw_text(
        &mut self,
        text_sys: &mut NtosTextSystem,
        face: FontFace,
        size_px: f32,
        x: f32,
        baseline_y: f32,
        color: Color,
        text: &str,
    ) -> f32 {
        let mut cursor_x = x;
        for ch in text.chars() {
            let g = text_sys.rasterize_glyph(face, size_px, ch).clone();
            if g.width > 0 && g.height > 0 {
                let gx0 = cursor_x.round() as i32 + g.left;
                let gy0 = baseline_y.round() as i32 - g.top;
                for row in 0..g.height as i32 {
                    let py = gy0 + row;
                    if py < self.clip.y0 || py >= self.clip.y1 {
                        continue;
                    }
                    let drow = py as usize * self.width;
                    let srow = row as usize * g.width as usize;
                    for col in 0..g.width as i32 {
                        let px = gx0 + col;
                        if px < self.clip.x0 || px >= self.clip.x1 {
                            continue;
                        }
                        let cov = g.alpha[srow + col as usize];
                        if cov == 0 {
                            continue;
                        }
                        let eff_a = ((cov as u32 * color.a as u32 + 127) / 255) as u8;
                        blend_pixel(&mut self.pixels[drow + px as usize], color.r, color.g, color.b, eff_a);
                    }
                }
            }
            cursor_x += g.advance_x;
        }
        cursor_x - x
    }

    /// Draw a polyline sparkline/path (e.g. HyperTask CPU graph).
    pub fn draw_polyline(&mut self, pts: &[(f32, f32)], color: Color) {
        for pair in pts.windows(2) {
            let (x0, y0) = pair[0];
            let (x1, y1) = pair[1];
            let dx = x1 - x0;
            let dy = y1 - y0;
            let steps = dx.abs().max(dy.abs()).ceil() as i32;
            if steps <= 0 {
                continue;
            }
            for i in 0..=steps {
                let t = i as f32 / steps as f32;
                let px = (x0 + dx * t).round() as i32;
                let py = (y0 + dy * t).round() as i32;
                if px >= self.clip.x0 && px < self.clip.x1 && py >= self.clip.y0 && py < self.clip.y1 {
                    let idx = py as usize * self.width + px as usize;
                    blend_pixel(&mut self.pixels[idx], color.r, color.g, color.b, color.a);
                }
            }
        }
    }
}
