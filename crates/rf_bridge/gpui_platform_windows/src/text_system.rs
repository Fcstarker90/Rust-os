//! `PlatformTextSystem` backed by pure-Rust `swash` shaping/rasterization
//! (no DirectWrite), with `fontdb` for family/weight/style resolution.
//! Embedded OFL Inter (Regular/Medium/SemiBold) + JetBrains Mono are
//! pre-registered; app-supplied font bytes are added via `add_fonts`.

use gpui::{
    Bounds, DevicePixels, Font, FontId, FontMetrics, FontRun, FontStyle,
    GenericFontFamily, GlyphId, LineLayout, MissingGlyphSink, Pixels,
    PlatformTextSystem, RenderGlyphParams, ShapedGlyph, ShapedGlyphs, ShapedRun, Size,
    TextRenderingMode,
};
use std::borrow::Cow;
use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use swash::scale::{Render, ScaleContext, Source};
use swash::FontRef;

static INTER_REGULAR_TTF: &[u8] =
    include_bytes!("../../../../shell_ui/assets/fonts/Inter-Regular.ttf");
static INTER_MEDIUM_TTF: &[u8] =
    include_bytes!("../../../../shell_ui/assets/fonts/Inter-Medium.ttf");
static INTER_SEMIBOLD_TTF: &[u8] =
    include_bytes!("../../../../shell_ui/assets/fonts/Inter-SemiBold.ttf");
static JETBRAINS_MONO_TTF: &[u8] =
    include_bytes!("../../../../shell_ui/assets/fonts/JetBrainsMono-Regular.ttf");

struct FaceData {
    bytes: Arc<[u8]>,
    index: u32,
    family: String,
    weight: u16,
    style: fontdb::Style,
}

pub struct NtosTextSystem {
    db: Mutex<fontdb::Database>,
    faces: Mutex<Vec<FaceData>>,
    scale_ctx: Mutex<ScaleContext>,
    glyph_cache: Mutex<HashMap<(usize, u32, u32, i32, i32), (Size<DevicePixels>, Vec<u8>)>>,
    missing_sink: Mutex<Option<Arc<dyn MissingGlyphSink>>>,
}

impl NtosTextSystem {
    pub fn new() -> Arc<Self> {
        let mut db = fontdb::Database::new();
        db.set_serif_family("Inter");
        db.set_sans_serif_family("Inter");
        db.set_monospace_family("JetBrains Mono");
        db.set_cursive_family("Inter");
        db.set_fantasy_family("Inter");
        let sys = Arc::new(Self {
            db: Mutex::new(db),
            faces: Mutex::new(Vec::new()),
            scale_ctx: Mutex::new(ScaleContext::new()),
            glyph_cache: Mutex::new(HashMap::new()),
            missing_sink: Mutex::new(None),
        });
        for bytes in [
            INTER_REGULAR_TTF,
            INTER_MEDIUM_TTF,
            INTER_SEMIBOLD_TTF,
            JETBRAINS_MONO_TTF,
        ] {
            let _ = sys.add_font_bytes(Arc::from(bytes));
        }
        sys
    }

    fn add_font_bytes(&self, bytes: Arc<[u8]>) -> anyhow::Result<()> {
        let mut db = self.db.lock().unwrap();
        let before = db.len();
        db.load_font_data(bytes.to_vec());
        let mut faces = self.faces.lock().unwrap();
        // load_font_data returns the first new face id; register every
        // face the db gained (collections register multiple indices).
        for info in db.faces().skip(before) {
            // Avoid duplicates from re-registration.
            if faces.iter().any(|f| f.bytes.as_ref() == &bytes[..] && f.index == info.index) {
                continue;
            }
            faces.push(FaceData {
                bytes: Arc::clone(&bytes),
                index: info.index,
                family: info.families.first().map(|f| f.0.clone()).unwrap_or_default(),
                weight: info.weight.0,
                style: info.style,
            });
        }
        Ok(())
    }

    fn face_ref(&self, font_id: FontId) -> Option<(Arc<[u8]>, u32)> {
        let faces = self.faces.lock().unwrap();
        faces
            .get(font_id.0)
            .map(|f| (Arc::clone(&f.bytes), f.index))
    }

    fn font_ref(&self, font_id: FontId) -> Option<FontRef<'static>> {
        let (bytes, index) = self.face_ref(font_id)?;
        // Safety: bytes are Arc-owned by the registry and never move
        // out from under the returned FontRef (faces are append-only).
        let leaked: &'static [u8] = unsafe { std::mem::transmute::<&[u8], &'static [u8]>(&bytes) };
        FontRef::from_index(leaked, index as usize)
    }

    fn metrics_for(&self, font_id: FontId, size_px: f32) -> Option<(f32, f32, f32, f32, f32, f32)> {
        let font = self.font_ref(font_id)?;
        let m = font.metrics(&[]);
        let upem = m.units_per_em.max(1) as f32;
        let scale = size_px / upem;
        Some((
            m.ascent * scale,
            m.descent * scale,
            m.leading * scale,
            m.underline_offset * scale,
            m.stroke_size * scale,
            upem,
        ))
    }

    fn has_glyph(&self, font_id: FontId, ch: char) -> bool {
        match self.font_ref(font_id) {
            Some(f) => f.charmap().map(ch) != 0,
            None => false,
        }
    }
}

impl PlatformTextSystem for NtosTextSystem {
    fn add_fonts(&self, fonts: Vec<Cow<'static, [u8]>>) -> anyhow::Result<()> {
        for bytes in fonts {
            self.add_font_bytes(Arc::from(bytes.into_owned()))?;
        }
        Ok(())
    }

    fn set_missing_glyph_sink(&self, sink: Option<Arc<dyn MissingGlyphSink>>) {
        *self.missing_sink.lock().unwrap() = sink;
    }

    fn all_font_names(&self) -> Vec<String> {
        let faces = self.faces.lock().unwrap();
        let mut names: Vec<String> = Vec::new();
        for f in faces.iter() {
            if !names.contains(&f.family) {
                names.push(f.family.clone());
            }
        }
        names
    }

    fn font_id(&self, descriptor: &Font) -> anyhow::Result<FontId> {
        // Resolve through fontdb, then map back to our index space.
        let family_name = descriptor.family.as_ref();
        let (family, weight, style) = {
            let db = self.db.lock().unwrap();
            let weight = fontdb::Weight((descriptor.weight.0).clamp(1.0, 1000.0) as u16);
            let style = match descriptor.style {
                FontStyle::Normal => fontdb::Style::Normal,
                FontStyle::Italic => fontdb::Style::Italic,
                FontStyle::Oblique => fontdb::Style::Oblique,
            };
            let families: Vec<fontdb::Family> = vec![
                fontdb::Family::Name(family_name),
                fontdb::Family::SansSerif,
            ];
            let q = fontdb::Query {
                families: &families,
                weight,
                stretch: fontdb::Stretch::Normal,
                style,
            };
            match db.query(&q) {
                Some(id) => {
                    let info = db.face(id).ok_or_else(|| anyhow::anyhow!("font face missing"))?;
                    let family = info.families.first().map(|f| f.0.clone()).unwrap_or_default();
                    (family, info.weight.0, info.style)
                }
                None => return Err(anyhow::anyhow!("font family not found")),
            }
        };
        let _ = weight;
        let faces = self.faces.lock().unwrap();
        faces
            .iter()
            .position(|f| f.family == family && f.style == style)
            .map(FontId)
            .ok_or_else(|| anyhow::anyhow!("font face not registered"))
    }

    fn generic_font_family(&self, family: GenericFontFamily) -> Option<gpui::SharedString> {
        let name = match family {
            GenericFontFamily::Serif => "Inter",
            GenericFontFamily::SansSerif => "Inter",
            GenericFontFamily::Monospace => "JetBrains Mono",
            GenericFontFamily::Cursive => "Inter",
            GenericFontFamily::Fantasy => "Inter",
        };
        Some(gpui::SharedString::from(name))
    }

    fn font_data(&self, font_id: FontId) -> Option<gpui::FontData> {
        let (bytes, index) = self.face_ref(font_id)?;
        Some(gpui::FontData {
            data: Arc::new(bytes),
            index,
        })
    }

    fn fallback_font(&self, font_id: FontId, character: char, excluded: &[FontId]) -> Option<FontId> {
        let count = self.faces.lock().unwrap().len();
        for i in 0..count {
            let id = FontId(i);
            if id != font_id && !excluded.contains(&id) && self.has_glyph(id, character) {
                return Some(id);
            }
        }
        None
    }

    fn font_metrics(&self, font_id: FontId) -> FontMetrics {
        match self.metrics_for(font_id, 1.0) {
            Some((ascent, descent, line_gap, underline_position, underline_thickness, upem32)) => {
                let _ = upem32;
                FontMetrics {
                    units_per_em: self
                        .font_ref(font_id)
                        .map(|f| f.metrics(&[]).units_per_em as u32)
                        .unwrap_or(1000),
                    ascent,
                    descent,
                    line_gap,
                    underline_position,
                    underline_thickness,
                    cap_height: 0.7,
                    x_height: 0.5,
                    bounding_box: gpui::Bounds {
                        origin: gpui::point(0.0, 0.0),
                        size: gpui::size(0.0, 0.0),
                    },
                }
            }
            None => FontMetrics {
                units_per_em: 1000,
                ascent: 1025.0,
                descent: -275.0,
                line_gap: 0.0,
                underline_position: -95.0,
                underline_thickness: 60.0,
                cap_height: 698.0,
                x_height: 516.0,
                bounding_box: gpui::Bounds {
                    origin: gpui::point(-260.0, -245.0),
                    size: gpui::size(1501.0, 1364.0),
                },
            },
        }
    }

    fn typographic_bounds(&self, font_id: FontId, glyph_id: GlyphId) -> anyhow::Result<Bounds<f32>> {
        // swash 0.2.11 FontRef exposes no outline-bounds API; report
        // advance-width unit bounds (honest approximation used only
        // for glyph placement hints, not rasterization).
        let Some(font) = self.font_ref(font_id) else {
            return Ok(Bounds {
                origin: gpui::point(0.0, 0.0),
                size: gpui::size(0.0, 0.0),
            });
        };
        let upem = font.metrics(&[]).units_per_em.max(1) as f32;
        let adv = font.glyph_metrics(&[]).advance_width(glyph_id.0 as u16) / upem;
        Ok(Bounds {
            origin: gpui::point(0.0, 0.0),
            size: gpui::size(adv, 1.0),
        })
    }

    fn advance(&self, font_id: FontId, glyph_id: GlyphId) -> anyhow::Result<Size<f32>> {
        let Some(font) = self.font_ref(font_id) else {
            return Ok(gpui::size(0.0, 0.0));
        };
        let upem = font.metrics(&[]).units_per_em.max(1) as f32;
        Ok(gpui::size(
            font.glyph_metrics(&[]).advance_width(glyph_id.0 as u16) / upem,
            0.0,
        ))
    }

    fn glyph_for_char(&self, font_id: FontId, ch: char) -> Option<GlyphId> {
        let font = self.font_ref(font_id)?;
        let gid = font.charmap().map(ch);
        if gid == 0 && ch != '\0' {
            return None;
        }
        Some(GlyphId(gid as u32))
    }

    fn glyph_raster_bounds(&self, params: &RenderGlyphParams) -> anyhow::Result<Bounds<DevicePixels>> {
        let (size, _bytes) = self.rasterize_via_cache(params);
        Ok(self.raster_bounds_for(params, size))
    }

    fn recommended_rendering_mode(&self, _font_id: FontId, _font_size: Pixels) -> TextRenderingMode {
        TextRenderingMode::Grayscale
    }

    fn rasterize_glyph(
        &self,
        params: &RenderGlyphParams,
        raster_bounds: Bounds<DevicePixels>,
    ) -> anyhow::Result<(Size<DevicePixels>, Vec<u8>)> {
        let _ = raster_bounds;
        Ok(self.rasterize_via_cache(params))
    }

    fn layout_line(&self, text: &str, font_size: Pixels, runs: &[FontRun]) -> LineLayout {
        let size_px = font_size.as_f32().max(0.01);
        let mut shaped_runs: Vec<ShapedRun> = Vec::new();
        let mut x: f32 = 0.0;
        let mut ascent = 0.0f32;
        let mut descent = 0.0f32;
        let mut byte_pos = 0usize;
        for run in runs {
            let end = (byte_pos + run.len).min(text.len());
            let slice = &text[byte_pos..end];
            let fid = if run.font_id.0 < self.faces.lock().unwrap().len() {
                run.font_id
            } else {
                FontId(0)
            };
            if let Some((a, d, _, _, _, _)) = self.metrics_for(fid, size_px) {
                ascent = ascent.max(a);
                descent = descent.max(d);
            }
            let mut glyphs: Vec<ShapedGlyph> = Vec::new();
            if let Some(font) = self.font_ref(fid) {
                let mut fallback_used = false;
                let _ = fallback_used;
                for (char_index, ch) in slice.char_indices() {
                    let gid = font.charmap().map(ch);
                    let adv = font
                        .glyph_metrics(&[])
                        .scale(size_px)
                        .advance_width(gid);
                    glyphs.push(ShapedGlyph {
                        id: GlyphId(gid as u32),
                        position: gpui::point(gpui::px(x), gpui::px(0.0)),
                        index: byte_pos + char_index,
                        is_emoji: false,
                    });
                    x += adv;
                }
            }
            shaped_runs.push(ShapedRun {
                font_id: fid,
                glyphs: ShapedGlyphs::from_vec(glyphs),
            });
            byte_pos = end;
            if end >= text.len() {
                break;
            }
        }
        LineLayout {
            font_size,
            width: gpui::px(x),
            ascent: gpui::px(ascent),
            descent: gpui::px(descent),
            runs: shaped_runs,
            len: text.len(),
        }
    }
}

impl NtosTextSystem {
    fn rasterize_via_cache(
        &self,
        params: &RenderGlyphParams,
    ) -> (Size<DevicePixels>, Vec<u8>) {
        let size_key = ((params.font_size.as_f32() * params.scale_factor) * 64.0) as i32;
        let key = (
            params.font_id.0,
            params.glyph_id.0,
            params.subpixel_variant.x as u32,
            size_key,
            params.subpixel_variant.y as i32,
        );
        if let Some(hit) = self.glyph_cache.lock().unwrap().get(&key) {
            return hit.clone();
        }
        let result = self.rasterize_uncached(params);
        let mut cache = self.glyph_cache.lock().unwrap();
        if cache.len() >= 4096 {
            cache.clear();
        }
        cache.insert(key, result.clone());
        result
    }

    fn rasterize_uncached(
        &self,
        params: &RenderGlyphParams,
    ) -> (Size<DevicePixels>, Vec<u8>) {
        let Some(font) = self.font_ref(params.font_id) else {
            return (gpui::size(gpui::DevicePixels(0), gpui::DevicePixels(0)), Vec::new());
        };
        let size_px = (params.font_size.as_f32() * params.scale_factor).max(1.0);
        let mut ctx = self.scale_ctx.lock().unwrap();
        let mut scaler = ctx.builder(font).size(size_px).hint(true).build();
        match Render::new(&[Source::Outline]).render(&mut scaler, params.glyph_id.0 as u16) {
            Some(img) => (
                gpui::size(
                    gpui::DevicePixels(img.placement.width as i32),
                    gpui::DevicePixels(img.placement.height as i32),
                ),
                img.data,
            ),
            None => (gpui::size(gpui::DevicePixels(0), gpui::DevicePixels(0)), Vec::new()),
        }
    }

    fn raster_bounds_for(
        &self,
        params: &RenderGlyphParams,
        size: Size<DevicePixels>,
    ) -> Bounds<DevicePixels> {
        // Recompute placement like swash render: origin is offset by the
        // glyph's left bearing / top from outline bounds at this size.
        let Some(font) = self.font_ref(params.font_id) else {
            return Bounds {
                origin: gpui::point(gpui::DevicePixels(0), gpui::DevicePixels(0)),
                size,
            };
        };
        let size_px = (params.font_size.as_f32() * params.scale_factor).max(1.0);
        let mut ctx = self.scale_ctx.lock().unwrap();
        let mut scaler = ctx.builder(font).size(size_px).hint(true).build();
        let placement = Render::new(&[Source::Outline])
            .render(&mut scaler, params.glyph_id.0 as u16)
            .map(|img| img.placement);
        match placement {
            Some(p) => Bounds {
                origin: gpui::point(gpui::DevicePixels(p.left), gpui::DevicePixels(-p.top)),
                size: gpui::size(
                    gpui::DevicePixels(p.width as i32),
                    gpui::DevicePixels(p.height as i32),
                ),
            },
            None => Bounds {
                origin: gpui::point(gpui::DevicePixels(0), gpui::DevicePixels(0)),
                size,
            },
        }
    }
}
