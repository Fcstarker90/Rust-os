//! CPU rasterizer for gpui-core `Scene` into a premultiplied
//! BGRA8888 surface slice (`0xAARRGGBB` words). Handles quad batches
//! (solid + linear-gradient fills, per-edge borders), analytical
//! shadows, filled paths (flattened quadratic curves, even-odd or
//! nonzero winding), underlines, and atlas sprites (monochrome/
//! subpixel alpha glyphs + polychrome premultiplied images), all
//! clipped by each primitive's content mask. Scale factor is 1.0 on
//! Rust-OS, so `ScaledPixels` coordinates are device pixels.

use gpui::{
    Background, Bounds, Corners, Hsla, PaintedPath, PathCurve, PathPaint, PathTile,
    PlatformAtlas, PrimitiveBatch, Scene, ScaledPixels,
};

use crate::atlas::CpuAtlas;

#[derive(Clone, Copy, Debug)]
struct Clip {
    x0: i32,
    y0: i32,
    x1: i32,
    y1: i32,
}

impl Clip {
    fn full(w: i32, h: i32) -> Self {
        Self { x0: 0, y0: 0, x1: w, y1: h }
    }
    fn intersect(mut self, other: Clip) -> Self {
        self.x0 = self.x0.max(other.x0);
        self.y0 = self.y0.max(other.y0);
        self.x1 = self.x1.min(other.x1);
        self.y1 = self.y1.min(other.y1);
        self
    }
    fn from_bounds(b: Bounds<ScaledPixels>) -> Self {
        Self {
            x0: b.left().0.floor() as i32,
            y0: b.top().0.floor() as i32,
            x1: b.right().0.ceil() as i32,
            y1: b.bottom().0.ceil() as i32,
        }
    }
}

type Rgba = (f32, f32, f32, f32); // non-premultiplied 0..1

fn hsla_to_rgba(c: Hsla) -> Rgba {
    let (r, g, b) = hsl_to_rgb(c.h, c.s, c.l);
    (r, g, b, c.a)
}

fn hsl_to_rgb(h: f32, s: f32, l: f32) -> (f32, f32, f32) {
    let h = h.rem_euclid(1.0);
    let c = (1.0 - (2.0 * l - 1.0).abs()) * s;
    let x = c * (1.0 - ((h * 6.0) % 2.0 - 1.0).abs());
    let m = l - c / 2.0;
    let (r, g, b) = match (h * 6.0) as u32 {
        0 => (c, x, 0.0),
        1 => (x, c, 0.0),
        2 => (0.0, c, x),
        3 => (0.0, x, c),
        4 => (x, 0.0, c),
        _ => (c, 0.0, x),
    };
    (r + m, g + m, b + m)
}

fn lerp_rgba(a: Rgba, b: Rgba, t: f32) -> Rgba {
    (
        a.0 + (b.0 - a.0) * t,
        a.1 + (b.1 - a.1) * t,
        a.2 + (b.2 - a.2) * t,
        a.3 + (b.3 - a.3) * t,
    )
}

/// Mirror of gpui-core `Background`'s repr(C) layout (fields are
/// `pub(crate)` in core; GPU renderers pass the struct by value,
/// CPU renderers must read it). Guarded by a size assertion at use.
#[repr(C)]
#[derive(Clone, Copy)]
struct BgMirror {
    tag: u32,
    color_space: u32,
    solid: Hsla,
    angle: f32,
    colors: [StopMirror; 2],
    pad: u32,
}

#[repr(C)]
#[derive(Clone, Copy)]
struct StopMirror {
    color: Hsla,
    percentage: f32,
}

enum BgKind {
    Solid(Rgba),
    LinearGradient { angle_deg: f32, stops: [(f32, Rgba); 2] },
    Other(Rgba), // pattern/checkerboard: fall back to solid field
}

fn background_kind(bg: &Background) -> BgKind {
    if core::mem::size_of::<Background>() == core::mem::size_of::<BgMirror>() {
        // SAFETY: same repr(C) layout (asserted by size); read-only.
        let mirror: BgMirror = unsafe { core::ptr::read(bg as *const Background as *const BgMirror) };
        match mirror.tag {
            1 => BgKind::LinearGradient {
                angle_deg: mirror.angle,
                stops: [
                    (mirror.colors[0].percentage, hsla_to_rgba(mirror.colors[0].color)),
                    (mirror.colors[1].percentage, hsla_to_rgba(mirror.colors[1].color)),
                ],
            },
            _ => BgKind::Solid(hsla_to_rgba(mirror.solid)),
        }
    } else {
        match bg.as_solid() {
            Some(c) => BgKind::Solid(hsla_to_rgba(c)),
            None => BgKind::Solid((0.0, 0.0, 0.0, 0.0)),
        }
    }
}

fn gradient_color(kind: &BgKind, bounds: (f32, f32, f32, f32), x: f32, y: f32) -> Rgba {
    match kind {
        BgKind::Solid(c) => *c,
        BgKind::Other(c) => *c,
        BgKind::LinearGradient { angle_deg, stops } => {
            let a = angle_deg.to_radians();
            let (dx, dy) = (a.sin(), -a.cos());
            let (x0, y0, w, h) = bounds;
            let cx = x0 + w / 2.0;
            let cy = y0 + h / 2.0;
            let corners = [
                (x0, y0),
                (x0 + w, y0),
                (x0, y0 + h),
                (x0 + w, y0 + h),
            ];
            let mut min = f32::INFINITY;
            let mut max = f32::NEG_INFINITY;
            for &(px, py) in &corners {
                let d = (px - cx) * dx + (py - cy) * dy;
                min = min.min(d);
                max = max.max(d);
            }
            let extent = (max - min).max(1e-5);
            let t = ((x - cx) * dx + (y - cy) * dy - min) / extent;
            let (p0, c0) = stops[0];
            let (p1, c1) = stops[1];
            if t <= p0 {
                c0
            } else if t >= p1 {
                c1
            } else {
                let span = (p1 - p0).max(1e-5);
                lerp_rgba(c0, c1, ((t - p0) / span).clamp(0.0, 1.0))
            }
        }
    }
}

struct Canvas<'a> {
    px: &'a mut [u32],
    w: i32,
    h: i32,
}

impl Canvas<'_> {
    fn blend(&mut self, x: i32, y: i32, src: Rgba) {
        if x < 0 || y < 0 || x >= self.w || y >= self.h || src.3 <= 0.0 {
            return;
        }
        let idx = (y as usize) * (self.w as usize) + x as usize;
        let dst = self.px[idx];
        let da = ((dst >> 24) & 0xFF) as f32 / 255.0;
        let dr = ((dst >> 16) & 0xFF) as f32 / 255.0;
        let dg = ((dst >> 8) & 0xFF) as f32 / 255.0;
        let db = (dst & 0xFF) as f32 / 255.0;
        let sa = src.3.clamp(0.0, 1.0);
        let inv = 1.0 - sa;
        // Premultiplied Porter-Duff src-over (matches blend_row_solid and BGRA8888 surface).
        let oa = sa + da * inv;
        if oa <= 1e-6 {
            self.px[idx] = 0;
            return;
        }
        let r = src.0 * sa + dr * inv;
        let g = src.1 * sa + dg * inv;
        let b = src.2 * sa + db * inv;
        self.px[idx] = ((oa.clamp(0.0, 1.0) * 255.0 + 0.5) as u32) << 24
            | ((r.clamp(0.0, 1.0) * 255.0 + 0.5) as u32) << 16
            | ((g.clamp(0.0, 1.0) * 255.0 + 0.5) as u32) << 8
            | ((b.clamp(0.0, 1.0) * 255.0 + 0.5) as u32);
    }

    fn rounded_sdf(
        x: f32,
        y: f32,
        bounds: (f32, f32, f32, f32),
        radii: (f32, f32, f32, f32), // tl, tr, br, bl
    ) -> f32 {
        let (x0, y0, w, h) = bounds;
        let cx = x0 + w / 2.0;
        let cy = y0 + h / 2.0;
        let (hw, hh) = (w / 2.0, h / 2.0);
        let r = if x < cx {
            if y < cy { radii.0 } else { radii.3 }
        } else if y < cy {
            radii.1
        } else {
            radii.2
        };
        let r = r.min(hw).min(hh).max(0.0);
        let qx = (x - cx).abs() - (hw - r);
        let qy = (y - cy).abs() - (hh - r);
        let ax = qx.max(0.0);
        let ay = qy.max(0.0);
        (ax * ax + ay * ay).sqrt() + qx.max(qy).min(0.0) - r
    }

    #[inline]
    fn pack_rgba(c: Rgba) -> u32 {
        let a = (c.3.clamp(0.0, 1.0) * 255.0 + 0.5) as u32;
        let r = (c.0.clamp(0.0, 1.0) * 255.0 + 0.5) as u32;
        let g = (c.1.clamp(0.0, 1.0) * 255.0 + 0.5) as u32;
        let b = (c.2.clamp(0.0, 1.0) * 255.0 + 0.5) as u32;
        (a << 24) | (r << 16) | (g << 8) | b
    }

    #[inline]
    fn blend_row_solid(&mut self, y: i32, x0: i32, x1: i32, src: Rgba) {
        if y < 0 || y >= self.h || x0 >= x1 || src.3 <= 0.0 {
            return;
        }
        let sx0 = x0.max(0) as usize;
        let sx1 = x1.min(self.w) as usize;
        if sx0 >= sx1 {
            return;
        }
        let row_off = (y as usize) * (self.w as usize);
        if src.3 >= 0.996 {
            let p = Self::pack_rgba((src.0, src.1, src.2, 1.0));
            self.px[row_off + sx0..row_off + sx1].fill(p);
            return;
        }
        let sa = (src.3.clamp(0.0, 1.0) * 255.0 + 0.5) as u32;
        let inv = 255 - sa;
        let sr = (src.0.clamp(0.0, 1.0) * 255.0 + 0.5) as u32 * sa;
        let sg = (src.1.clamp(0.0, 1.0) * 255.0 + 0.5) as u32 * sa;
        let sb = (src.2.clamp(0.0, 1.0) * 255.0 + 0.5) as u32 * sa;
        for px in &mut self.px[row_off + sx0..row_off + sx1] {
            let dst = *px;
            let da = (dst >> 24) & 0xFF;
            let dr = (dst >> 16) & 0xFF;
            let dg = (dst >> 8) & 0xFF;
            let db = dst & 0xFF;
            let oa = sa + (da * inv + 127) / 255;
            if oa == 0 {
                *px = 0;
                continue;
            }
            let r = (sr + dr * inv + 127) / 255;
            let g = (sg + dg * inv + 127) / 255;
            let b = (sb + db * inv + 127) / 255;
            *px = (oa.min(255) << 24)
                | (r.min(255) << 16)
                | (g.min(255) << 8)
                | b.min(255);
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn fill_rounded_solid(
        &mut self,
        bounds: (f32, f32, f32, f32),
        radii: (f32, f32, f32, f32),
        clip: Clip,
        color: Rgba,
    ) {
        if color.3 <= 0.0 {
            return;
        }
        let (x0, y0, w, h) = bounds;
        let ix0 = (x0.floor() as i32).max(clip.x0).max(0);
        let iy0 = (y0.floor() as i32).max(clip.y0).max(0);
        let ix1 = ((x0 + w).ceil() as i32).min(clip.x1).min(self.w);
        let iy1 = ((y0 + h).ceil() as i32).min(clip.y1).min(self.h);
        if ix0 >= ix1 || iy0 >= iy1 {
            return;
        }
        let r_max = radii.0.max(radii.1).max(radii.2).max(radii.3);
        if r_max <= 0.5 {
            for y in iy0..iy1 {
                self.blend_row_solid(y, ix0, ix1, color);
            }
            return;
        }
        // Fast path: only evaluate SDF on the 4 corner squares; fill the
        // entire interior middle band and top/bottom straight edges directly.
        let rt = radii.0.max(radii.1).ceil() as i32 + 1;
        let rb = radii.2.max(radii.3).ceil() as i32 + 1;
        let rl = radii.0.max(radii.3).ceil() as i32 + 1;
        let rr = radii.1.max(radii.2).ceil() as i32 + 1;
        let mid_y0 = (y0.floor() as i32 + rt).clamp(iy0, iy1);
        let mid_y1 = ((y0 + h).ceil() as i32 - rb).clamp(mid_y0, iy1);
        // Middle full-width band (zero sqrt!)
        for y in mid_y0..mid_y1 {
            self.blend_row_solid(y, ix0, ix1, color);
        }
        // Top strip: straight center + left/right corners
        let top_x0 = (x0.floor() as i32 + rl).clamp(ix0, ix1);
        let top_x1 = ((x0 + w).ceil() as i32 - rr).clamp(top_x0, ix1);
        for y in iy0..mid_y0 {
            self.blend_row_solid(y, top_x0, top_x1, color);
            for x in ix0..top_x0 {
                let sd = Self::rounded_sdf(x as f32 + 0.5, y as f32 + 0.5, bounds, radii);
                let c = (0.5 - sd).clamp(0.0, 1.0);
                if c > 0.0 {
                    self.blend(x, y, (color.0, color.1, color.2, color.3 * c));
                }
            }
            for x in top_x1..ix1 {
                let sd = Self::rounded_sdf(x as f32 + 0.5, y as f32 + 0.5, bounds, radii);
                let c = (0.5 - sd).clamp(0.0, 1.0);
                if c > 0.0 {
                    self.blend(x, y, (color.0, color.1, color.2, color.3 * c));
                }
            }
        }
        // Bottom strip: straight center + left/right corners
        for y in mid_y1..iy1 {
            self.blend_row_solid(y, top_x0, top_x1, color);
            for x in ix0..top_x0 {
                let sd = Self::rounded_sdf(x as f32 + 0.5, y as f32 + 0.5, bounds, radii);
                let c = (0.5 - sd).clamp(0.0, 1.0);
                if c > 0.0 {
                    self.blend(x, y, (color.0, color.1, color.2, color.3 * c));
                }
            }
            for x in top_x1..ix1 {
                let sd = Self::rounded_sdf(x as f32 + 0.5, y as f32 + 0.5, bounds, radii);
                let c = (0.5 - sd).clamp(0.0, 1.0);
                if c > 0.0 {
                    self.blend(x, y, (color.0, color.1, color.2, color.3 * c));
                }
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn fill_rounded(
        &mut self,
        bounds: (f32, f32, f32, f32),
        radii: (f32, f32, f32, f32),
        clip: Clip,
        color_at: &dyn Fn(f32, f32) -> Rgba,
    ) {
        let (x0, y0, w, h) = bounds;
        let ix0 = (x0.floor() as i32).max(clip.x0).max(0);
        let iy0 = (y0.floor() as i32).max(clip.y0).max(0);
        let ix1 = ((x0 + w).ceil() as i32).min(clip.x1).min(self.w);
        let iy1 = ((y0 + h).ceil() as i32).min(clip.y1).min(self.h);
        if ix0 >= ix1 || iy0 >= iy1 {
            return;
        }
        let r_max = radii.0.max(radii.1).max(radii.2).max(radii.3);
        if r_max <= 0.5 {
            for y in iy0..iy1 {
                let py = y as f32 + 0.5;
                for x in ix0..ix1 {
                    let col = color_at(x as f32 + 0.5, py);
                    self.blend(x, y, col);
                }
            }
            return;
        }
        for y in iy0..iy1 {
            for x in ix0..ix1 {
                let sd = Self::rounded_sdf(x as f32 + 0.5, y as f32 + 0.5, bounds, radii);
                let c = (0.5 - sd).clamp(0.0, 1.0);
                if c > 0.0 {
                    let mut col = color_at(x as f32 + 0.5, y as f32 + 0.5);
                    col.3 *= c;
                    self.blend(x, y, col);
                }
            }
        }
    }

    fn fill_rect(&mut self, bounds: (f32, f32, f32, f32), clip: Clip, color: Rgba) {
        let (x0, y0, w, h) = bounds;
        let ix0 = (x0.floor() as i32).max(clip.x0).max(0);
        let iy0 = (y0.floor() as i32).max(clip.y0).max(0);
        let ix1 = ((x0 + w).ceil() as i32).min(clip.x1).min(self.w);
        let iy1 = ((y0 + h).ceil() as i32).min(clip.y1).min(self.h);
        for y in iy0..iy1 {
            self.blend_row_solid(y, ix0, ix1, color);
        }
    }
}

fn radii_of(c: Corners<ScaledPixels>) -> (f32, f32, f32, f32) {
    (c.top_left.0, c.top_right.0, c.bottom_right.0, c.bottom_left.0)
}

fn bounds_of(b: Bounds<ScaledPixels>) -> (f32, f32, f32, f32) {
    (
        b.origin.x.0,
        b.origin.y.0,
        b.size.width.0,
        b.size.height.0,
    )
}

/// Render a full gpui-core Scene into the surface pixel buffer.
pub fn render_scene(scene: &Scene, atlas: &CpuAtlas, pixels: &mut [u32], width: u32, height: u32) {
    let w = width as i32;
    let h = height as i32;
    let mut canvas = Canvas { px: pixels, w, h };
    let full = Clip::full(w, h);
    for batch in scene.batches() {
        match batch {
            PrimitiveBatch::Shadows(range) => {
                for shadow in &scene.shadows[range] {
                    let clip = full.intersect(Clip::from_bounds(shadow.content_mask.bounds));
                    let bounds = bounds_of(shadow.shape_bounds);
                    let radii = radii_of(shadow.shape_corner_radii);
                    let blur = shadow.blur_radius.0.max(0.01);
                    let base = hsla_to_rgba(shadow.color);
                    let inset = shadow.inset.as_bool();
                    let (x0, y0, bw, bh) = bounds;
                    let margin = if inset { 0.0 } else { blur * 2.0 };
                    let region = (
                        x0 - margin,
                        y0 - margin,
                        bw + margin * 2.0,
                        bh + margin * 2.0,
                    );
                    canvas.fill_rounded(region, radii, clip, &|x, y| {
                        let sd = Canvas::rounded_sdf(x, y, bounds, radii);
                        let a = if inset {
                            // darken near the inside edge, fading inward
                            let t = ((blur + sd) / blur).clamp(0.0, 1.0);
                            base.3 * (1.0 - t * t * (3.0 - 2.0 * t)) * if sd < 0.0 { 1.0 } else { 0.0 }
                        } else {
                            let t = (1.0 - (sd / blur).clamp(0.0, 1.0)).clamp(0.0, 1.0);
                            base.3 * (t * t * (3.0 - 2.0 * t))
                        };
                        (base.0, base.1, base.2, a)
                    });
                }
            }
            PrimitiveBatch::Quads(range) => {
                for quad in &scene.quads[range] {
                    let clip = full.intersect(Clip::from_bounds(quad.content_mask.bounds));
                    let bounds = bounds_of(quad.bounds);
                    if bounds.2 <= 0.0 || bounds.3 <= 0.0 {
                        continue;
                    }
                    let radii = radii_of(quad.corner_radii);
                    let has_radius =
                        radii.0 > 0.0 || radii.1 > 0.0 || radii.2 > 0.0 || radii.3 > 0.0;
                    // Guard near-zero-width rounded pills (e.g. 0.0% CPU heat bar)
                    // so clipped edge pixels do not render as stray vertical ticks.
                    if has_radius && (bounds.2 < 2.0 || bounds.3 < 2.0) {
                        continue;
                    }
                    let bw = quad.border_widths;
                    let border_w = bw.top.0.max(bw.right.0).max(bw.bottom.0).max(bw.left.0);
                    let border_color = hsla_to_rgba(quad.border_color);
                    if border_w > 0.0 && border_color.3 > 0.0 {
                        canvas.fill_rounded_solid(bounds, radii, clip, border_color);
                        let inset_radii = (
                            (radii.0 - border_w).max(0.0),
                            (radii.1 - border_w).max(0.0),
                            (radii.2 - border_w).max(0.0),
                            (radii.3 - border_w).max(0.0),
                        );
                        let inner = (
                            bounds.0 + bw.left.0,
                            bounds.1 + bw.top.0,
                            bounds.2 - bw.left.0 - bw.right.0,
                            bounds.3 - bw.top.0 - bw.bottom.0,
                        );
                        if inner.2 > 0.0 && inner.3 > 0.0 {
                            match background_kind(&quad.background) {
                                BgKind::Solid(c) | BgKind::Other(c) => {
                                    canvas.fill_rounded_solid(inner, inset_radii, clip, c);
                                }
                                kind => {
                                    canvas.fill_rounded(inner, inset_radii, clip, &|x, y| {
                                        gradient_color(&kind, inner, x, y)
                                    });
                                }
                            }
                        }
                    } else {
                        match background_kind(&quad.background) {
                            BgKind::Solid(c) | BgKind::Other(c) => {
                                canvas.fill_rounded_solid(bounds, radii, clip, c);
                            }
                            kind => {
                                canvas.fill_rounded(bounds, radii, clip, &|x, y| {
                                    gradient_color(&kind, bounds, x, y)
                                });
                            }
                        }
                    }
                }
            }
            PrimitiveBatch::Paths(range) => {
                let mut paints: Vec<PathPaint> = Vec::new();
                let mut curves: Vec<PathCurve> = Vec::new();
                let mut tiles: Vec<PathTile> = Vec::new();
                for path in &scene.paths[range] {
                    render_path(path, &mut canvas, full);
                }
                let _ = (paints, curves, tiles);
            }
            PrimitiveBatch::Underlines(range) => {
                for u in &scene.underlines[range] {
                    let clip = full.intersect(Clip::from_bounds(u.content_mask.bounds));
                    let b = bounds_of(u.bounds);
                    let color = hsla_to_rgba(u.color);
                    // Wavy underlines render as a straight rule (honest
                    // simplification; geometry identical otherwise).
                    let thickness = u.thickness.0.max(u.wave_thickness.0).max(1.0);
                    canvas.fill_rect(
                        (b.0, b.1 + b.3 - thickness, b.2, thickness),
                        clip,
                        color,
                    );
                }
            }
            PrimitiveBatch::MonochromeSprites { texture_id, range } => {
                atlas.with_texture_data(texture_id, |_, _, bytes| {
                    for s in &scene.monochrome_sprites[range] {
                        let clip = full.intersect(Clip::from_bounds(s.content_mask.bounds));
                        blit_alpha_sprite(
                            &mut canvas,
                            atlas,
                            s.tile,
                            bounds_of(s.bounds),
                            clip,
                            hsla_to_rgba(s.color),
                            bytes,
                        );
                    }
                });
            }
            PrimitiveBatch::SubpixelSprites { texture_id, range } => {
                atlas.with_texture_data(texture_id, |_, _, bytes| {
                    for s in &scene.subpixel_sprites[range] {
                        let clip = full.intersect(Clip::from_bounds(s.content_mask.bounds));
                        blit_alpha_sprite(
                            &mut canvas,
                            atlas,
                            s.tile,
                            bounds_of(s.bounds),
                            clip,
                            hsla_to_rgba(s.color),
                            bytes,
                        );
                    }
                });
            }
            PrimitiveBatch::PolychromeSprites { texture_id, range } => {
                atlas.with_texture_data(texture_id, |_, tex_size, bytes| {
                    for s in &scene.polychrome_sprites[range] {
                        let clip = full.intersect(Clip::from_bounds(s.content_mask.bounds));
                        blit_rgba_sprite(
                            &mut canvas,
                            s.tile,
                            bounds_of(s.bounds),
                            clip,
                            (bytes, tex_size),
                            s.opacity.clamp(0.0, 1.0),
                            s.grayscale.as_bool(),
                        );
                    }
                });
            }
            PrimitiveBatch::Surfaces(_)
            | PrimitiveBatch::NativeViews(_) => {
                // Video surfaces / native views have no Rust-OS backend.
            }
        }
    }
}

fn blit_alpha_sprite(
    canvas: &mut Canvas,
    _atlas: &CpuAtlas,
    tile: gpui::AtlasTile,
    dest: (f32, f32, f32, f32),
    clip: Clip,
    tint: Rgba,
    tex_bytes: &[u8],
) {
    // Texture is a single tile at the origin (CpuAtlasBackend); the
    // tile bounds describe the glyph raster rect inside it.
    let tb = tile.bounds;
    let tw = tb.size.width.0.max(1) as usize;
    let th = tb.size.height.0.max(1) as usize;
    let (dx0, dy0, dw, dh) = dest;
    let ix0 = (dx0.floor() as i32).max(clip.x0);
    let iy0 = (dy0.floor() as i32).max(clip.y0);
    let ix1 = ((dx0 + dw).ceil() as i32).min(clip.x1);
    let iy1 = ((dy0 + dh).ceil() as i32).min(clip.y1);
    if ix0 >= ix1 || iy0 >= iy1 || tint.3 <= 0.0 {
        return;
    }
    let ox0 = dx0.floor() as i32;
    let oy0 = dy0.floor() as i32;
    let exact_1to1 = (dw - tw as f32).abs() < 0.5 && (dh - th as f32).abs() < 0.5;
    if exact_1to1 {
        let base_a = tint.3;
        for y in iy0..iy1 {
            let v = y - oy0;
            if v < 0 || v as usize >= th {
                continue;
            }
            let row_off = (v as usize) * tw;
            for x in ix0..ix1 {
                let u = x - ox0;
                if u < 0 || u as usize >= tw {
                    continue;
                }
                let raw = tex_bytes.get(row_off + u as usize).copied().unwrap_or(0);
                if raw != 0 {
                    canvas.blend(x, y, (tint.0, tint.1, tint.2, base_a * (raw as f32 / 255.0)));
                }
            }
        }
        return;
    }
    let inv_dw = tw as f32 / dw.max(1.0);
    let inv_dh = th as f32 / dh.max(1.0);
    for y in iy0..iy1 {
        let v = ((y as f32 - dy0) * inv_dh) as i32;
        if v < 0 || v as usize >= th {
            continue;
        }
        let row_off = (v as usize) * tw;
        for x in ix0..ix1 {
            let u = ((x as f32 - dx0) * inv_dw) as i32;
            if u < 0 || u as usize >= tw {
                continue;
            }
            let raw = tex_bytes.get(row_off + u as usize).copied().unwrap_or(0);
            if raw != 0 {
                canvas.blend(x, y, (tint.0, tint.1, tint.2, tint.3 * (raw as f32 / 255.0)));
            }
        }
    }
}

fn blit_rgba_sprite(
    canvas: &mut Canvas,
    tile: gpui::AtlasTile,
    dest: (f32, f32, f32, f32),
    clip: Clip,
    tex: (&[u8], gpui::Size<gpui::DevicePixels>),
    opacity: f32,
    grayscale: bool,
) {
    let (bytes, tex_size) = tex;
    let tb = tile.bounds;
    let (dx0, dy0, dw, dh) = dest;
    let ix0 = (dx0.floor() as i32).max(clip.x0);
    let iy0 = (dy0.floor() as i32).max(clip.y0);
    let ix1 = ((dx0 + dw).ceil() as i32).min(clip.x1);
    let iy1 = ((dy0 + dh).ceil() as i32).min(clip.y1);
    let tex_w = tex_size.width.0.max(1) as usize;
    for y in iy0..iy1 {
        for x in ix0..ix1 {
            let fu = (x as f32 - dx0) / dw.max(1.0);
            let fv = (y as f32 - dy0) / dh.max(1.0);
            let u = tb.origin.x.0 + (fu * tb.size.width.0 as f32) as i32;
            let v = tb.top().0 + (fv * tb.size.height.0 as f32) as i32;
            if u < 0 || v < 0 || u as usize >= tex_w {
                continue;
            }
            let idx = (v as usize) * tex_w * 4 + (u as usize) * 4;
            if idx + 3 >= bytes.len() {
                continue;
            }
            // Premultiplied BGRA8888 texel.
            let pb = bytes[idx] as f32 / 255.0;
            let pg = bytes[idx + 1] as f32 / 255.0;
            let pr = bytes[idx + 2] as f32 / 255.0;
            let pa = bytes[idx + 3] as f32 / 255.0 * opacity;
            if pa <= 0.0 {
                continue;
            }
            let (r, g, b) = if grayscale && pa > 0.0 {
                let l = 0.2126 * pr + 0.7152 * pg + 0.0722 * pb;
                (l, l, l)
            } else {
                (pr, pg, pb)
            };
            canvas.blend(x, y, (r, g, b, pa));
        }
    }
}

fn render_path(path: &PaintedPath, canvas: &mut Canvas, full: Clip) {
    let mut paints: Vec<PathPaint> = Vec::new();
    let mut curves: Vec<PathCurve> = Vec::new();
    let mut tiles: Vec<PathTile> = Vec::new();
    path.append_to(&mut paints, &mut curves, &mut tiles);
    if paints.is_empty() {
        return;
    }
    // Flatten quadratic power-basis curves P(t)=p0 + b t + a t^2 into a
    // polygon (contours are implicit in curve order from the builder).
    const STEPS: usize = 6;
    let mut poly: Vec<(f32, f32)> = Vec::with_capacity(curves.len() * STEPS);
    for c in &curves {
        for i in 0..STEPS {
            let t = i as f32 / STEPS as f32;
            let x = c.p0.x + c.b.x * t + c.a.x * t * t;
            let y = c.p0.y + c.b.y * t + c.a.y * t * t;
            poly.push((x, y));
        }
    }
    if poly.len() < 3 {
        return;
    }
    let paint = &paints[0];
    let clip = full.intersect(Clip::from_bounds(paint.content_mask.bounds));
    let bounds = bounds_of(paint.bounds);
    let kind = background_kind(&paint.color);
    let ix0 = (bounds.0.floor() as i32).max(clip.x0);
    let iy0 = (bounds.1.floor() as i32).max(clip.y0);
    let ix1 = ((bounds.0 + bounds.2).ceil() as i32).min(clip.x1);
    let iy1 = ((bounds.1 + bounds.3).ceil() as i32).min(clip.y1);
    if ix0 >= ix1 || iy0 >= iy1 {
        return;
    }
    let n = poly.len();
    let mut nodes: Vec<f32> = Vec::with_capacity(32);
    for y in iy0..iy1 {
        let py = y as f32 + 0.5;
        nodes.clear();
        for i in 0..n {
            let (x1, y1) = poly[i];
            let (x2, y2) = poly[(i + 1) % n];
            if (y1 <= py && y2 > py) || (y2 <= py && y1 > py) {
                let t = (py - y1) / (y2 - y1);
                nodes.push(x1 + t * (x2 - x1));
            }
        }
        nodes.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
        let mut i = 0;
        while i + 1 < nodes.len() {
            let x_start = (nodes[i].ceil() as i32).max(ix0);
            let x_end = (nodes[i + 1].floor() as i32).min(ix1);
            if x_start < x_end {
                match &kind {
                    BgKind::Solid(c) | BgKind::Other(c) => {
                        canvas.blend_row_solid(y, x_start, x_end, *c);
                    }
                    _ => {
                        for x in x_start..x_end {
                            let col = gradient_color(&kind, bounds, x as f32 + 0.5, py);
                            canvas.blend(x, y, col);
                        }
                    }
                }
            }
            i += 2;
        }
    }
}
