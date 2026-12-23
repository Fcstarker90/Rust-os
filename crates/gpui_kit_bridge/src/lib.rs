//! Minimal `gpui_kit` color bridge allowing upstream `.ref/hypertask/src/procs/heat.rs`
//! to compile untouched against `crates/gpui_ntos`.

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Hsla {
    pub h: f32,
    pub s: f32,
    pub l: f32,
    pub a: f32,
}

pub fn hsla(h: f32, s: f32, l: f32, a: f32) -> Hsla {
    Hsla { h, s, l, a }
}

impl Hsla {
    pub fn to_argb(self) -> u32 {
        let c = (1.0 - (2.0 * self.l - 1.0).abs()) * self.s;
        let h6 = (self.h.rem_euclid(1.0)) * 6.0;
        let x = c * (1.0 - (h6 % 2.0 - 1.0).abs());
        let (r1, g1, b1) = match h6 as i32 {
            0 => (c, x, 0.0),
            1 => (x, c, 0.0),
            2 => (0.0, c, x),
            3 => (0.0, x, c),
            4 => (x, 0.0, c),
            _ => (c, 0.0, x),
        };
        let m = self.l - c * 0.5;
        let r = ((r1 + m).clamp(0.0, 1.0) * 255.0 + 0.5) as u32;
        let g = ((g1 + m).clamp(0.0, 1.0) * 255.0 + 0.5) as u32;
        let b = ((b1 + m).clamp(0.0, 1.0) * 255.0 + 0.5) as u32;
        let a = (self.a.clamp(0.0, 1.0) * 255.0 + 0.5) as u32;
        (a << 24) | (r << 16) | (g << 8) | b
    }
}
