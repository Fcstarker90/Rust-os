//! Pure-Rust TrueType font engine (`swash`) loading genuine OFL Inter &
//! JetBrains Mono TTFs (zero DirectWrite / zero C dependencies).

use std::collections::HashMap;
use swash::scale::{Render, ScaleContext, Source};
use swash::FontRef;

static INTER_REGULAR_TTF: &[u8] = include_bytes!("../../../shell_ui/assets/fonts/Inter-Regular.ttf");
static INTER_SEMIBOLD_TTF: &[u8] = include_bytes!("../../../shell_ui/assets/fonts/Inter-SemiBold.ttf");
static JETBRAINS_MONO_TTF: &[u8] = include_bytes!("../../../shell_ui/assets/fonts/JetBrainsMono-Regular.ttf");

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum FontFace {
    InterRegular,
    InterSemiBold,
    JetBrainsMono,
}

#[derive(Clone)]
pub struct RasterGlyph {
    pub width: u32,
    pub height: u32,
    pub left: i32,
    pub top: i32,
    pub advance_x: f32,
    pub alpha: Vec<u8>,
}

pub struct NtosTextSystem {
    scale_ctx: ScaleContext,
    cache: HashMap<(FontFace, u16, char), RasterGlyph>,
}

impl NtosTextSystem {
    pub fn new() -> Self {
        Self {
            scale_ctx: ScaleContext::new(),
            cache: HashMap::with_capacity(512),
        }
    }

    fn font_bytes(face: FontFace) -> &'static [u8] {
        match face {
            FontFace::InterRegular => INTER_REGULAR_TTF,
            FontFace::InterSemiBold => INTER_SEMIBOLD_TTF,
            FontFace::JetBrainsMono => JETBRAINS_MONO_TTF,
        }
    }

    /// Rasterize (or return cached) 8-bit antialiased glyph coverage bitmap.
    pub fn rasterize_glyph(&mut self, face: FontFace, size_px: f32, ch: char) -> &RasterGlyph {
        let size_key = (size_px.clamp(6.0, 128.0) * 2.0) as u16;
        let key = (face, size_key, ch);
        if !self.cache.contains_key(&key) {
            let glyph = self.build_glyph(face, size_px, ch);
            // Bounded atlas cache (max 2048 glyphs).
            if self.cache.len() >= 2048 {
                self.cache.clear();
            }
            self.cache.insert(key, glyph);
        }
        self.cache.get(&key).unwrap()
    }

    fn build_glyph(&mut self, face: FontFace, size_px: f32, ch: char) -> RasterGlyph {
        let Some(font) = FontRef::from_index(Self::font_bytes(face), 0) else {
            return RasterGlyph {
                width: 0,
                height: 0,
                left: 0,
                top: 0,
                advance_x: size_px * 0.5,
                alpha: Vec::new(),
            };
        };
        let gid = font.charmap().map(ch);
        let metrics = font.glyph_metrics(&[]).scale(size_px);
        let advance_x = metrics.advance_width(gid);
        let mut scaler = self
            .scale_ctx
            .builder(font)
            .size(size_px)
            .hint(true)
            .build();
        let Some(img) = Render::new(&[Source::Outline]).render(&mut scaler, gid) else {
            return RasterGlyph {
                width: 0,
                height: 0,
                left: 0,
                top: 0,
                advance_x,
                alpha: Vec::new(),
            };
        };
        RasterGlyph {
            width: img.placement.width,
            height: img.placement.height,
            left: img.placement.left,
            top: img.placement.top,
            advance_x,
            alpha: img.data,
        }
    }

    pub fn measure_text(&mut self, face: FontFace, size_px: f32, text: &str) -> f32 {
        let mut x = 0.0f32;
        for ch in text.chars() {
            x += self.rasterize_glyph(face, size_px, ch).advance_x;
        }
        x
    }
}
