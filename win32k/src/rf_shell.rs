//! 1:1 RustyFiles Settings, Floating Toast, Modern Glass Chrome, Floating Dock,
//! Obsidian Start Menu, Spotlight Quick Search, and Control Center (Pics 4 & 5).

use crate::explorer::ExplorerEntry;
use crate::fb::PixelSink;
use crate::gdi::ClipRect;
use crate::rf_explorer::rf_caption_btn_rect;
use crate::rf_gfx::{
    blend_pixel_dst, blend_rect, draw_app_icon, draw_file_icon, draw_hdivider, draw_middot,
    draw_mono_icon, draw_mono_icon_scaled, draw_text_aa_clipped, draw_text_ellipsis,
    draw_text_vcenter, draw_vdivider, drop_shadow_blend, fill_circle_blend, fill_glass_surface,
    fill_rounded_rect_blend, stroke_rounded_rect_blend,
};
use crate::rf_icons::{file_icon_for_name, AppIcon, MonoIcon};
use crate::rf_theme::{
    RfPalette, CARD_RADIUS, DOCK_BOTTOM_MARGIN, DOCK_H, DOCK_RADIUS, RADIUS, RADIUS_SM,
    RF_ACCENT_NAMES, RF_TITLEBAR_H, RF_WALLPAPER_NAMES, SW_H, SW_W, TRAY_H, WIN_RADIUS,
};
use crate::rf_wallpaper::gallery_thumb_pixel;
use crate::startmenu::{StartMenuState, PINNED_APPS};

// ---------------------------------------------------------------------------
// 1. Modern Obsidian Glass Window Chrome (Terminal / Monitor / Notepad / Calc / Settings)
// ---------------------------------------------------------------------------

/// Render a 1:1 RustyFiles obsidian frosted-glass window frame (no legacy 5x7 font or chunky caption boxes).
pub fn draw_rf_window_chrome<S: PixelSink>(
    sink: &mut S,
    win: ClipRect,
    title: &str,
    app_icon: Option<AppIcon>,
    focused: bool,
    caption_hover: i32,
    pal: &RfPalette,
    blur: &[u32],
    bw: i32,
    bh: i32,
    clip: &ClipRect,
    fast_glass: bool,
) {
    let vis = win.intersect(clip);
    if vis.is_empty() || win.w < 120 || win.h < 60 {
        return;
    }
    if fast_glass {
        // Drag fast-path (see ExplorerRenderData::fast_glass).
        fill_rounded_rect_blend(
            sink,
            win,
            WIN_RADIUS,
            pal.window_tint,
            pal.window_alpha as u32,
            &vis,
        );
    } else {
        fill_glass_surface(
            sink,
            win,
            WIN_RADIUS,
            pal.window_tint,
            pal.window_alpha as u32,
            if focused { 42 } else { 24 },
            if focused { 26 } else { 16 },
            blur,
            bw,
            bh,
            &vis,
        );
    }

    let tb = ClipRect {
        x: win.x,
        y: win.y,
        w: win.w,
        h: RF_TITLEBAR_H,
    };
    let mut tx = win.x + 14;
    if let Some(ai) = app_icon {
        draw_app_icon(sink, win.x + 12, win.y + 10, 20, ai, 255, &vis);
        tx = win.x + 40;
    }
    let face13s = ntfont::FontFace::new(ntfont::Weight::Semibold, 13);
    draw_text_vcenter(
        sink,
        tx,
        ClipRect {
            x: tx,
            y: tb.y,
            w: (win.w - 180).max(20),
            h: tb.h,
        },
        title,
        if focused {
            pal.text
        } else {
            pal.text_secondary
        },
        face13s,
        &vis,
    );

    // Minimalist frameless thin-stroke caption controls
    for (kind, icon) in [
        (0usize, MonoIcon::Minimize),
        (1usize, MonoIcon::Maximize),
        (2usize, MonoIcon::Close),
    ] {
        let br = rf_caption_btn_rect(win, kind);
        let hot = caption_hover == kind as i32;
        if hot {
            let bg = if kind == 2 { pal.danger } else { 0x00FF_FFFF };
            let a = if kind == 2 { 235 } else { 22 };
            fill_rounded_rect_blend(sink, br, RADIUS_SM, bg, a, &vis);
        }
        draw_mono_icon_scaled(
            sink,
            br.x + (br.w - 12) / 2,
            br.y + (br.h - 12) / 2,
            12,
            icon,
            if hot && kind == 2 {
                0x00FF_FFFF
            } else if focused {
                pal.text_secondary
            } else {
                pal.text_tertiary
            },
            235,
            &vis,
        );
    }
    draw_hdivider(
        sink,
        win.x + 1,
        win.y + RF_TITLEBAR_H - 1,
        (win.w - 2).max(0),
        pal.divider_alpha as u32,
        &vis,
    );
}

// ---------------------------------------------------------------------------
// 2. RustyFiles Settings Page + Floating Toast Card (1:1 Pic 4!)
// ---------------------------------------------------------------------------

pub struct RfSettingsData<'a> {
    pub wallpaper_idx: usize,
    pub accent_idx: usize,
    pub transparency: u8,
    pub ferry_enabled: bool,
    pub uptime_str: &'a str,
    pub ip_str: &'a str,
    pub mem_str: &'a str,
    pub win_count: usize,
    pub focused: bool,
    pub caption_hover: i32,
}

/// Interactive control rects inside the Settings window (0=glass toggle, 1=wallpaper dropdown, 2=accent dropdown, 3=test toast button).
pub fn rf_settings_control_rect(win: ClipRect, idx: usize) -> ClipRect {
    let top = win.y + RF_TITLEBAR_H;
    let pad = 32;
    let cw = (win.w - pad * 2).min(610).max(260);
    let cx = win.x + pad;
    match idx {
        // Card 0: Liquid Glass toggle switch (right edge)
        0 => ClipRect {
            x: cx + cw - SW_W - 18,
            y: top + 118 + (60 - SW_H) / 2,
            w: SW_W,
            h: SW_H,
        },
        // Card 1: Wallpaper dropdown pill
        1 => ClipRect {
            x: cx + cw - 156 - 16,
            y: top + 188 + 15,
            w: 156,
            h: 30,
        },
        // Card 2: Accent dropdown pill
        2 => ClipRect {
            x: cx + cw - 156 - 16,
            y: top + 258 + 15,
            w: 156,
            h: 30,
        },
        // Device Card 0: "Test speed" / preview toast button
        3 => ClipRect {
            x: cx + cw - 96 - 16,
            y: top + 360 + 15,
            w: 96,
            h: 30,
        },
        _ => ClipRect {
            x: 0,
            y: 0,
            w: 0,
            h: 0,
        },
    }
}

/// Draw a RustyFiles Liquid Glass toggle switch (1:1 Pic 4: vivid orange pill + dark charcoal circular knob!).
pub fn draw_liquid_switch<S: PixelSink>(
    sink: &mut S,
    r: ClipRect,
    on: bool,
    accent: u32,
    clip: &ClipRect,
) {
    let rad = r.h / 2;
    if on {
        fill_rounded_rect_blend(sink, r, rad, accent, 252, clip);
    } else {
        fill_rounded_rect_blend(sink, r, rad, 0x00FF_FFFF, 38, clip);
        stroke_rounded_rect_blend(sink, r, rad, 0x00FF_FFFF, 34, clip);
    }
    let knob_r = ((r.h - 6) / 2).max(5);
    let kx = if on {
        r.x + r.w - knob_r - 3
    } else {
        r.x + knob_r + 3
    };
    let ky = r.y + r.h / 2;
    // Exact Pic 4: sleek dark charcoal knob when active on vivid orange, bright neutral knob when off.
    fill_circle_blend(
        sink,
        kx,
        ky,
        knob_r,
        if on { 0x0018_181A } else { 0x00E4_E4E8 },
        252,
        clip,
    );
}

/// Render the 1:1 Pic-4 RustyFiles Settings window.
pub fn draw_rf_settings<S: PixelSink>(
    sink: &mut S,
    win: ClipRect,
    pal: &RfPalette,
    data: &RfSettingsData<'_>,
    blur: &[u32],
    bw: i32,
    bh: i32,
    clip: &ClipRect,
) {
    let vis = win.intersect(clip);
    if vis.is_empty() {
        return;
    }
    draw_rf_window_chrome(
        sink,
        win,
        "Settings",
        Some(AppIcon::Settings),
        data.focused,
        data.caption_hover,
        pal,
        blur,
        bw,
        bh,
        &vis,
        false,
    );

    // Seamless warm ambient radial glow from upper-right corner (1:1 Pic 4 — wide radius, zero hard cutoff!)
    let gy0 = win.y + RF_TITLEBAR_H;
    let glow_r: i64 = 420;
    let glow_r2: i64 = glow_r * glow_r;
    let gcx = win.x + win.w - 30;
    let gcy = gy0 + 20;
    let glow_rect = ClipRect {
        x: (gcx - glow_r as i32).max(win.x + 1),
        y: gy0,
        w: (win.x + win.w - 1 - (gcx - glow_r as i32).max(win.x + 1)).max(0),
        h: ((gcy + glow_r as i32) - gy0).min((win.h - RF_TITLEBAR_H - 36).max(0)),
    }
    .intersect(&vis);
    for py in glow_rect.y..glow_rect.y + glow_rect.h {
        let dy = (py - gcy) as i64;
        for px in glow_rect.x..glow_rect.x + glow_rect.w {
            let dx = (px - gcx) as i64;
            let d2 = dx * dx + dy * dy;
            if d2 < glow_r2 {
                // Cubic smooth falloff so glow vanishes smoothly long before rect bounds
                let t = (glow_r2 - d2) * 256 / glow_r2;
                let t3 = (t * t * t) >> 16; // 0..256
                let a = ((t3 * 44) >> 8) as u32;
                if a > 0 {
                    blend_pixel_dst(sink, px, py, pal.ferry_orange, a);
                }
            }
        }
    }

    let top = win.y + RF_TITLEBAR_H;
    let pad = 32;
    let cw = (win.w - pad * 2).min(610).max(260);
    let cx = win.x + pad;
    let face12 = ntfont::FontFace::new(ntfont::Weight::Regular, 12);
    let face13 = ntfont::FontFace::new(ntfont::Weight::Regular, 13);
    let face13s = ntfont::FontFace::new(ntfont::Weight::Semibold, 13);
    let face20s = ntfont::FontFace::new(ntfont::Weight::Semibold, 20);

    // 1. Pill Breadcrumb Header (`Home > Settings > Appearance`, exact Pic 4!)
    let crumb = ClipRect {
        x: cx,
        y: top + 18,
        w: 222,
        h: 34,
    };
    fill_rounded_rect_blend(sink, crumb, RADIUS, 0x00FF_FFFF, 10, &vis);
    stroke_rounded_rect_blend(sink, crumb, RADIUS, 0x00FF_FFFF, 24, &vis);
    draw_mono_icon_scaled(
        sink,
        crumb.x + 12,
        crumb.y + 10,
        14,
        MonoIcon::Home,
        pal.text_secondary,
        225,
        &vis,
    );
    draw_mono_icon_scaled(
        sink,
        crumb.x + 32,
        crumb.y + 11,
        11,
        MonoIcon::ChevronRight,
        pal.text_secondary,
        200,
        &vis,
    );
    let w1 = draw_text_vcenter(
        sink,
        crumb.x + 48,
        crumb,
        "Settings",
        pal.text_secondary,
        face13,
        &vis,
    );
    draw_mono_icon_scaled(
        sink,
        crumb.x + 54 + w1,
        crumb.y + 11,
        11,
        MonoIcon::ChevronRight,
        pal.text_secondary,
        200,
        &vis,
    );
    draw_text_vcenter(
        sink,
        crumb.x + 70 + w1,
        crumb,
        "Appearance",
        pal.text,
        face13,
        &vis,
    );

    // 2. Bold Heading + "Experimental" pill badge (exact Pic 4!)
    let hw = draw_text_aa_clipped(sink, cx, top + 68, "Appearance", pal.text, face20s, &vis);
    let badge = ClipRect {
        x: cx + hw + 12,
        y: top + 72,
        w: 88,
        h: 22,
    };
    fill_rounded_rect_blend(sink, badge, 11, 0x00FF_FFFF, 10, &vis);
    stroke_rounded_rect_blend(sink, badge, 11, 0x00FF_FFFF, 28, &vis);
    let bw_lbl = ntfont::text_width_aa("Experimental", face12);
    draw_text_vcenter(
        sink,
        badge.x + (badge.w - bw_lbl) / 2,
        badge,
        "Experimental",
        pal.text_secondary,
        face12,
        &vis,
    );

    // Helper for rounded setting cards — dynamic subtitle width right up to the right control (ZERO truncation!)
    let draw_card_base = |sink: &mut S,
                          y: i32,
                          icon: MonoIcon,
                          title: &str,
                          subtitle: &str,
                          ctrl_left: i32|
     -> ClipRect {
        let card = ClipRect {
            x: cx,
            y,
            w: cw,
            h: 60,
        };
        fill_rounded_rect_blend(
            sink,
            card,
            CARD_RADIUS,
            0x00FF_FFFF,
            pal.card_fill_alpha as u32,
            &vis,
        );
        stroke_rounded_rect_blend(sink, card, CARD_RADIUS, 0x00FF_FFFF, 22, &vis);
        draw_mono_icon(
            sink,
            card.x + 18,
            card.y + 22,
            icon,
            pal.text_secondary,
            225,
            &vis,
        );
        draw_text_aa_clipped(
            sink,
            card.x + 48,
            card.y + 12,
            title,
            pal.text,
            face13s,
            &vis,
        );
        let sub_max = (ctrl_left - (card.x + 48) - 18).max(120);
        draw_text_ellipsis(
            sink,
            card.x + 48,
            card.y + 33,
            sub_max,
            subtitle,
            pal.text_secondary,
            face12,
            &vis,
        );
        card
    };

    // Card 0: Liquid Glass Toggle (Pic 4 top card with `"On"` label + vivid orange switch!)
    let sw = rf_settings_control_rect(win, 0);
    let _c0 = draw_card_base(
        sink,
        top + 118,
        MonoIcon::Send,
        "Use Liquid Glass",
        "Frosted obsidian blur with specular rims across every window and dock.",
        sw.x - 32,
    );
    let glass_on = data.transparency > 0;
    let on_lbl = if glass_on { "On" } else { "Off" };
    let on_w = ntfont::text_width_aa(on_lbl, face12);
    let on_rect = ClipRect {
        x: sw.x - on_w - 14,
        y: sw.y,
        w: on_w + 6,
        h: sw.h,
    };
    draw_text_vcenter(
        sink,
        on_rect.x,
        on_rect,
        on_lbl,
        pal.text_secondary,
        face12,
        &vis,
    );
    draw_liquid_switch(sink, sw, glass_on, pal.ferry_orange, &vis);

    // Card 1: Wallpaper Theme Dropdown Pill
    let dd1 = rf_settings_control_rect(win, 1);
    let _c1 = draw_card_base(
        sink,
        top + 188,
        MonoIcon::Eye,
        "Desktop Wallpaper",
        "Sculpted 3D obsidian silk folds gleam softly behind glass panels.",
        dd1.x,
    );
    fill_rounded_rect_blend(sink, dd1, 7, 0x00FF_FFFF, 16, &vis);
    stroke_rounded_rect_blend(sink, dd1, 7, 0x00FF_FFFF, 26, &vis);
    draw_text_vcenter(
        sink,
        dd1.x + 12,
        dd1,
        RF_WALLPAPER_NAMES[data.wallpaper_idx % RF_WALLPAPER_NAMES.len()],
        pal.text,
        face12,
        &vis,
    );
    draw_mono_icon_scaled(
        sink,
        dd1.x + dd1.w - 20,
        dd1.y + 10,
        10,
        MonoIcon::ChevronDown,
        pal.text_secondary,
        215,
        &vis,
    );

    // Card 2: System Accent Dropdown Pill (with live colored swatch dot!)
    let dd2 = rf_settings_control_rect(win, 2);
    let _c2 = draw_card_base(
        sink,
        top + 258,
        MonoIcon::Sliders,
        "Accent Color",
        "Tints sidebar icons, selection pills, switches, and sliders live.",
        dd2.x,
    );
    fill_rounded_rect_blend(sink, dd2, 7, 0x00FF_FFFF, 16, &vis);
    stroke_rounded_rect_blend(sink, dd2, 7, 0x00FF_FFFF, 26, &vis);
    fill_circle_blend(
        sink,
        dd2.x + 16,
        dd2.y + dd2.h / 2,
        5,
        pal.accent,
        250,
        &vis,
    );
    draw_text_vcenter(
        sink,
        dd2.x + 28,
        dd2,
        RF_ACCENT_NAMES[data.accent_idx % RF_ACCENT_NAMES.len()],
        pal.text,
        face12,
        &vis,
    );
    draw_mono_icon_scaled(
        sink,
        dd2.x + dd2.w - 20,
        dd2.y + 10,
        10,
        MonoIcon::ChevronDown,
        pal.text_secondary,
        215,
        &vis,
    );

    // 3. Section: "Nearby devices" (Pic 4 lower cards with crisp middot separators!)
    if win.h >= 490 {
        draw_text_aa_clipped(
            sink,
            cx,
            top + 336,
            "Nearby devices",
            pal.text,
            face13s,
            &vis,
        );

        // Card 3: Studio PC card with "Test speed" button
        let tb = rf_settings_control_rect(win, 3);
        let c3 = draw_card_base(
            sink,
            top + 360,
            MonoIcon::ShieldCheck,
            "Studio PC",
            "",
            tb.x,
        );
        // Custom middot-separated metadata line matching Pic 4 (`Rust NT · Trusted · 10.0.2.15 · 3 ms`)
        let my = c3.y + 33;
        let mut mx = c3.x + 48;
        mx += draw_text_aa_clipped(sink, mx, my, "Rust NT", pal.text_secondary, face12, &vis);
        draw_middot(sink, mx + 7, my + 7, pal.text_tertiary, 210, &vis);
        mx += 14;
        mx += draw_text_aa_clipped(sink, mx, my, "Trusted", pal.text_secondary, face12, &vis);
        draw_middot(sink, mx + 7, my + 7, pal.text_tertiary, 210, &vis);
        mx += 14;
        mx += draw_text_aa_clipped(sink, mx, my, data.ip_str, pal.text_secondary, face12, &vis);
        draw_middot(sink, mx + 7, my + 7, pal.text_tertiary, 210, &vis);
        mx += 14;
        draw_text_aa_clipped(sink, mx, my, "3 ms", pal.text_secondary, face12, &vis);

        fill_rounded_rect_blend(sink, tb, 7, 0x00FF_FFFF, 18, &vis);
        stroke_rounded_rect_blend(sink, tb, 7, 0x00FF_FFFF, 28, &vis);
        let tw = ntfont::text_width_aa("Test speed", face12);
        draw_text_vcenter(
            sink,
            tb.x + (tb.w - tw) / 2,
            tb,
            "Test speed",
            pal.text,
            face12,
            &vis,
        );

        if win.h >= 560 {
            let pair_btn = ClipRect {
                x: cx + cw - 58 - 16,
                y: top + 430 + 15,
                w: 58,
                h: 30,
            };
            let test_btn = ClipRect {
                x: pair_btn.x - 96 - 8,
                y: top + 430 + 15,
                w: 96,
                h: 30,
            };
            let c4 = draw_card_base(
                sink,
                top + 430,
                MonoIcon::Monitor,
                "MacBook Pro",
                "",
                test_btn.x,
            );
            let m2y = c4.y + 33;
            if let Some((left, right)) = data.mem_str.split_once(" | ") {
                let mut m2x = c4.x + 48;
                m2x += draw_text_aa_clipped(sink, m2x, m2y, left, pal.text_secondary, face12, &vis);
                draw_middot(sink, m2x + 7, m2y + 7, pal.text_tertiary, 210, &vis);
                draw_text_ellipsis(
                    sink,
                    m2x + 14,
                    m2y,
                    (test_btn.x - (m2x + 14) - 14).max(80),
                    right,
                    pal.text_secondary,
                    face12,
                    &vis,
                );
            } else {
                draw_text_ellipsis(
                    sink,
                    c4.x + 48,
                    m2y,
                    (test_btn.x - (c4.x + 48) - 18).max(80),
                    data.mem_str,
                    pal.text_secondary,
                    face12,
                    &vis,
                );
            }
            fill_rounded_rect_blend(sink, test_btn, 7, 0x00FF_FFFF, 18, &vis);
            stroke_rounded_rect_blend(sink, test_btn, 7, 0x00FF_FFFF, 28, &vis);
            let t2w = ntfont::text_width_aa("Test speed", face12);
            draw_text_vcenter(
                sink,
                test_btn.x + (test_btn.w - t2w) / 2,
                test_btn,
                "Test speed",
                pal.text,
                face12,
                &vis,
            );
            fill_rounded_rect_blend(sink, pair_btn, 7, 0x00FF_FFFF, 18, &vis);
            stroke_rounded_rect_blend(sink, pair_btn, 7, 0x00FF_FFFF, 28, &vis);
            let pw = ntfont::text_width_aa("Pair", face12);
            draw_text_vcenter(
                sink,
                pair_btn.x + (pair_btn.w - pw) / 2,
                pair_btn,
                "Pair",
                pal.text,
                face12,
                &vis,
            );
        }
    }

    // 4. Bottom Progress Status Bar (1:1 Pic 4: `8 items · Receiving with Ferry: Studio PC` + orange bar + bright white `68%` + speed/ETA!)
    let sb = ClipRect {
        x: win.x + 1,
        y: win.y + win.h - 34,
        w: (win.w - 2).max(0),
        h: 33,
    };
    draw_hdivider(sink, sb.x, sb.y, sb.w, pal.divider_alpha as u32, &vis);
    let mid_y = sb.y + sb.h / 2;
    let mut sx = sb.x + 24;
    sx += draw_text_vcenter(sink, sx, sb, "8 items", pal.text_tertiary, face12, &vis);
    draw_middot(sink, sx + 10, mid_y, pal.text_tertiary, 210, &vis);
    sx += 20;
    sx += draw_text_vcenter(
        sink,
        sx,
        sb,
        "Receiving with Ferry: Studio PC",
        pal.text,
        face12,
        &vis,
    );
    let px_bar = sx + 16;
    let pw_bar = 148.min((sb.x + sb.w - px_bar - 180).max(40));
    let bar_r = ClipRect {
        x: px_bar,
        y: mid_y - 3,
        w: pw_bar,
        h: 5,
    };
    fill_rounded_rect_blend(sink, bar_r, 3, 0x00FF_FFFF, 26, &vis);
    fill_rounded_rect_blend(
        sink,
        ClipRect {
            x: bar_r.x,
            y: bar_r.y,
            w: (bar_r.w * 68) / 100,
            h: bar_r.h,
        },
        3,
        pal.ferry_orange,
        250,
        &vis,
    );
    let mut rx = bar_r.x + bar_r.w + 14;
    rx += draw_text_vcenter(sink, rx, sb, "68%", pal.text, face12, &vis);
    rx += 10;
    rx += draw_text_vcenter(sink, rx, sb, "104.1 MB/s", pal.text_secondary, face12, &vis);
    draw_middot(sink, rx + 8, mid_y, pal.text_tertiary, 200, &vis);
    draw_text_vcenter(
        sink,
        rx + 16,
        sb,
        "~12 s left",
        pal.text_tertiary,
        face12,
        &vis,
    );
    let _ = (data.win_count, data.uptime_str);
}

/// Floating elevated notification toast card (1:1 Pic 4 bottom-right card!).
pub fn rf_toast_rect(fb_w: i32, fb_h: i32) -> ClipRect {
    ClipRect {
        x: fb_w - 318 - 118,
        y: fb_h - DOCK_H - DOCK_BOTTOM_MARGIN - 146 - 86,
        w: 318,
        h: 146,
    }
}

pub fn rf_toast_decline_rect(fb_w: i32, fb_h: i32) -> ClipRect {
    let r = rf_toast_rect(fb_w, fb_h);
    ClipRect {
        x: r.x + 16,
        y: r.y + r.h - 46,
        w: (r.w - 42) / 2,
        h: 32,
    }
}

pub fn rf_toast_accept_rect(fb_w: i32, fb_h: i32) -> ClipRect {
    let r = rf_toast_rect(fb_w, fb_h);
    let bw = (r.w - 42) / 2;
    ClipRect {
        x: r.x + 16 + bw + 10,
        y: r.y + r.h - 46,
        w: bw,
        h: 32,
    }
}

pub fn draw_rf_toast<S: PixelSink>(
    sink: &mut S,
    fb_w: i32,
    fb_h: i32,
    title: &str,
    line1: &str,
    line2: &str,
    pal: &RfPalette,
    blur: &[u32],
    bw: i32,
    bh: i32,
    clip: &ClipRect,
) {
    let r = rf_toast_rect(fb_w, fb_h);
    drop_shadow_blend(sink, r, WIN_RADIUS, 6, clip);
    fill_glass_surface(
        sink,
        r,
        WIN_RADIUS,
        pal.popup_tint,
        232,
        46,
        28,
        blur,
        bw,
        bh,
        clip,
    );

    let face12 = ntfont::FontFace::new(ntfont::Weight::Regular, 12);
    let face13s = ntfont::FontFace::new(ntfont::Weight::Semibold, 13);
    let face12s = ntfont::FontFace::new(ntfont::Weight::Semibold, 12);

    draw_mono_icon_scaled(
        sink,
        r.x + 16,
        r.y + 15,
        13,
        MonoIcon::Send,
        pal.ferry_orange,
        245,
        clip,
    );
    draw_text_aa_clipped(
        sink,
        r.x + 34,
        r.y + 14,
        "rustyfiles",
        pal.text_secondary,
        face12,
        clip,
    );
    draw_text_ellipsis(
        sink,
        r.x + 16,
        r.y + 36,
        r.w - 32,
        title,
        pal.text,
        face13s,
        clip,
    );
    if let Some((left, right)) = line1.split_once(" | ") {
        let mut lx = r.x + 16;
        lx += draw_text_aa_clipped(sink, lx, r.y + 58, left, pal.text_secondary, face12, clip);
        draw_middot(sink, lx + 7, r.y + 65, pal.text_tertiary, 210, clip);
        draw_text_ellipsis(
            sink,
            lx + 14,
            r.y + 58,
            (r.x + r.w - 16 - (lx + 14)).max(20),
            right,
            pal.text_secondary,
            face12,
            clip,
        );
    } else {
        draw_text_ellipsis(
            sink,
            r.x + 16,
            r.y + 58,
            r.w - 32,
            line1,
            pal.text_secondary,
            face12,
            clip,
        );
    }
    draw_text_ellipsis(
        sink,
        r.x + 16,
        r.y + 76,
        r.w - 32,
        line2,
        pal.text_tertiary,
        face12,
        clip,
    );

    // Secondary Decline button (1:1 Pic 4: borderless matte charcoal pill!)
    let dbtn = rf_toast_decline_rect(fb_w, fb_h);
    fill_rounded_rect_blend(sink, dbtn, 7, 0x002E_2E32, 232, clip);
    let dw = ntfont::text_width_aa("Decline", face12s);
    draw_text_vcenter(
        sink,
        dbtn.x + (dbtn.w - dw) / 2,
        dbtn,
        "Decline",
        pal.text,
        face12s,
        clip,
    );

    // Primary vivid orange Accept button (exact Pic 4!)
    let abtn = rf_toast_accept_rect(fb_w, fb_h);
    fill_rounded_rect_blend(sink, abtn, 7, pal.ferry_orange, 252, clip);
    let aw = ntfont::text_width_aa("Accept", face12s);
    draw_text_vcenter(
        sink,
        abtn.x + (abtn.w - aw) / 2,
        abtn,
        "Accept",
        0x0010_1012,
        face12s,
        clip,
    );
}

// ---------------------------------------------------------------------------
// 2b. GTA III / Win32 App Launcher dialog (desktop shortcut + Start entry)
// ---------------------------------------------------------------------------

/// Centered launcher-dialog rect (440x196 glass surface).
pub fn rf_gta_dialog_rect(fb_w: i32, fb_h: i32) -> ClipRect {
    let (w, h) = (440, 196);
    ClipRect {
        x: ((fb_w - w) / 2).max(0),
        y: ((fb_h - h) / 2).max(0),
        w,
        h,
    }
}

/// Dialog OK-button rect (bottom-right lavender pill).
pub fn rf_gta_dialog_ok_rect(fb_w: i32, fb_h: i32) -> ClipRect {
    let r = rf_gta_dialog_rect(fb_w, fb_h);
    ClipRect {
        x: r.x + r.w - 16 - 96,
        y: r.y + r.h - 16 - 34,
        w: 96,
        h: 34,
    }
}

/// Render the GTA III launcher status dialog (obsidian glass, centered).
/// `found` = kernel FAT32 check located `GTA3.EXE` on the system disk;
/// `attempted` = a compat launch was already tried this session.
#[allow(clippy::too_many_arguments)]
pub fn draw_rf_gta_dialog<S: PixelSink>(
    sink: &mut S,
    fb_w: i32,
    fb_h: i32,
    found: bool,
    attempted: bool,
    pal: &RfPalette,
    blur: &[u32],
    bw: i32,
    bh: i32,
    clip: &ClipRect,
) {
    let r = rf_gta_dialog_rect(fb_w, fb_h);
    drop_shadow_blend(sink, r, WIN_RADIUS, 8, clip);
    fill_glass_surface(
        sink,
        r,
        WIN_RADIUS,
        pal.popup_tint,
        238,
        48,
        30,
        blur,
        bw,
        bh,
        clip,
    );

    let face12 = ntfont::FontFace::new(ntfont::Weight::Regular, 12);
    let face13s = ntfont::FontFace::new(ntfont::Weight::Semibold, 13);
    let face14s = ntfont::FontFace::new(ntfont::Weight::Semibold, 14);

    draw_app_icon(sink, r.x + 20, r.y + 18, 40, AppIcon::Gta3, 255, clip);
    let tw = ntfont::text_width_aa("GTA III", face14s);
    draw_text_aa_clipped(sink, r.x + 76, r.y + 22, "GTA III", pal.text, face14s, clip);
    draw_middot(sink, r.x + 80 + tw, r.y + 32, pal.text_tertiary, 210, clip);
    draw_text_aa_clipped(
        sink,
        r.x + 94 + tw,
        r.y + 22,
        "Win32 App Launcher",
        pal.text_secondary,
        face14s,
        clip,
    );
    draw_hdivider(
        sink,
        r.x + 20,
        r.y + 72,
        r.w - 40,
        pal.border_alpha as u32,
        clip,
    );

    let (l1, l2, l3): (&str, &str, &str) = if found && attempted {
        (
            "gta3.exe found in Desktop\\GTA3 (or C:\\).",
            "Compat launch attempted · returned cleanly (see GTALAUNCH2).",
            "Bring-up continuing step by step · scoreboard 172/172.",
        )
    } else if found {
        (
            "gta3.exe found in Desktop\\GTA3 (or C:\\).",
            "Compat-mode launch from the desktop is ready.",
            "Import scoreboard: 172/172 resolved · see serial log GTALAUNCH.",
        )
    } else {
        (
            "gta3.exe was not found in Desktop\\GTA3 or C:\\.",
            "Stage the game folder under Desktop\\GTA3 (or C:\\ root),",
            "then click this icon again. Scoreboard: 172/172 resolved.",
        )
    };
    draw_text_ellipsis(
        sink,
        r.x + 20,
        r.y + 86,
        r.w - 40,
        l1,
        pal.text,
        face13s,
        clip,
    );
    draw_text_ellipsis(
        sink,
        r.x + 20,
        r.y + 108,
        r.w - 40,
        l2,
        pal.text_secondary,
        face12,
        clip,
    );
    draw_text_ellipsis(
        sink,
        r.x + 20,
        r.y + 128,
        r.w - 40,
        l3,
        pal.text_tertiary,
        face12,
        clip,
    );

    let ok = rf_gta_dialog_ok_rect(fb_w, fb_h);
    fill_rounded_rect_blend(sink, ok, 17, pal.accent, 235, clip);
    let ow = ntfont::text_width_aa("OK", face13s);
    draw_text_vcenter(
        sink,
        ok.x + (ok.w - ow) / 2,
        ok,
        "OK",
        pal.text,
        face13s,
        clip,
    );
}

// ---------------------------------------------------------------------------
// 3. Floating Glass Dock & System Tray Pill (1:1 Pic 5 bottom!)
// ---------------------------------------------------------------------------

/// 8 Dock slots: 0=Start/Apps, 1=Search, 2=Explorer, 3=Terminal, 4=Monitor, 5=Notepad, 6=Calc, 7=Settings.
pub const DOCK_SLOTS: usize = 8;

pub fn rf_dock_rect(fb_w: i32, fb_h: i32) -> ClipRect {
    let w = 16 + DOCK_SLOTS as i32 * 44 + 8; // 376px sleek centered floating dock
    ClipRect {
        x: ((fb_w - w) / 2).max(0),
        y: fb_h - DOCK_H - DOCK_BOTTOM_MARGIN,
        w,
        h: DOCK_H,
    }
}

pub fn rf_dock_slot_rect(fb_w: i32, fb_h: i32, idx: usize) -> ClipRect {
    let d = rf_dock_rect(fb_w, fb_h);
    ClipRect {
        x: d.x + 12 + idx as i32 * 44,
        y: d.y + 3,
        w: 40,
        h: 40,
    }
}

pub fn rf_tray_pill_rect(fb_w: i32, fb_h: i32) -> ClipRect {
    let w = 166;
    ClipRect {
        x: (fb_w - w - 14).max(0),
        y: fb_h - TRAY_H - (DOCK_BOTTOM_MARGIN + 1),
        w,
        h: TRAY_H,
    }
}

/// Draw the 1:1 Pic-5 floating obsidian glass Dock + bottom-right System Tray Pill.
/// `app_states`: `(visible, focused)` for `[Terminal, Monitor, Explorer, Notepad, Calc, Settings]`.
pub fn draw_rf_dock<S: PixelSink>(
    sink: &mut S,
    fb_w: i32,
    fb_h: i32,
    app_states: [(bool, bool); 6],
    hover_slot: i32,
    start_open: bool,
    search_open: bool,
    cc_open: bool,
    net_up: bool,
    time_str: &str,
    date_str: &str,
    pal: &RfPalette,
    blur: &[u32],
    bw: i32,
    bh: i32,
    clip: &ClipRect,
) {
    // 1. Centered Floating Dock
    let dr = rf_dock_rect(fb_w, fb_h);
    drop_shadow_blend(sink, dr, DOCK_RADIUS, 4, clip);
    fill_glass_surface(
        sink,
        dr,
        DOCK_RADIUS,
        pal.dock_tint,
        pal.dock_alpha as u32,
        44,
        24,
        blur,
        bw,
        bh,
        clip,
    );

    // Slot -> (AppIcon, visible, focused)
    // Order matching Pic 5 sleek dock: Start Emblem, Search, Explorer, Terminal, Monitor, Notepad, Calc, Settings
    let slots: [(AppIcon, bool, bool); DOCK_SLOTS] = [
        (AppIcon::Start, start_open, start_open),
        (AppIcon::Search, search_open, search_open),
        (AppIcon::Explorer, app_states[2].0, app_states[2].1),
        (AppIcon::Terminal, app_states[0].0, app_states[0].1),
        (AppIcon::Monitor, app_states[1].0, app_states[1].1),
        (AppIcon::Notepad, app_states[3].0, app_states[3].1),
        (AppIcon::Calculator, app_states[4].0, app_states[4].1),
        (AppIcon::Settings, app_states[5].0, app_states[5].1),
    ];

    for (i, &(icon, visible, focused)) in slots.iter().enumerate() {
        let sr = rf_dock_slot_rect(fb_w, fb_h, i);
        let hot = hover_slot == i as i32;
        if hot || focused {
            fill_rounded_rect_blend(
                sink,
                sr,
                10,
                0x00FF_FFFF,
                if focused { 24 } else { 18 },
                clip,
            );
        }
        draw_app_icon(sink, sr.x + 5, sr.y + 3, 30, icon, 255, clip);

        // Exact RustyFiles `dock/look.rs` running indicator underneath:
        // Focused = 14x3 bright white pill, Running/Visible = 4x4 soft white dot!
        if focused {
            fill_rounded_rect_blend(
                sink,
                ClipRect {
                    x: sr.x + (sr.w - 14) / 2,
                    y: sr.y + sr.h - 4,
                    w: 14,
                    h: 3,
                },
                2,
                0x00FF_FFFF,
                245,
                clip,
            );
        } else if visible {
            fill_rounded_rect_blend(
                sink,
                ClipRect {
                    x: sr.x + (sr.w - 4) / 2,
                    y: sr.y + sr.h - 4,
                    w: 4,
                    h: 3,
                },
                2,
                0x00FF_FFFF,
                165,
                clip,
            );
        }
    }

    // 2. Bottom-right Floating System Tray Pill (1:1 Pic 5!)
    let tr = rf_tray_pill_rect(fb_w, fb_h);
    drop_shadow_blend(sink, tr, 12, 4, clip);
    fill_glass_surface(
        sink,
        tr,
        12,
        pal.dock_tint,
        pal.dock_alpha as u32,
        if cc_open { 64 } else { 40 },
        if cc_open { 38 } else { 22 },
        blur,
        bw,
        bh,
        clip,
    );

    // Quick status icons inside left of tray pill (tight, bright, zero dead space!)
    let ic_y = tr.y + (tr.h - 14) / 2;
    draw_mono_icon_scaled(
        sink,
        tr.x + 12,
        ic_y,
        14,
        MonoIcon::Ethernet,
        if net_up { pal.accent } else { pal.text },
        240,
        clip,
    );
    draw_mono_icon_scaled(
        sink,
        tr.x + 34,
        ic_y,
        14,
        MonoIcon::Volume,
        pal.text,
        235,
        clip,
    );
    draw_mono_icon_scaled(
        sink,
        tr.x + 56,
        ic_y,
        14,
        MonoIcon::Sliders,
        if cc_open { pal.accent } else { pal.text },
        235,
        clip,
    );
    draw_vdivider(sink, tr.x + 78, tr.y + 10, tr.h - 20, 24, clip);

    // Right-aligned HH:MM over DD.MM.YYYY (exact Pic 5!)
    let face12 = ntfont::FontFace::new(ntfont::Weight::Regular, 12);
    let face12s = ntfont::FontFace::new(ntfont::Weight::Semibold, 12);
    if !time_str.is_empty() {
        let tw = ntfont::text_width_aa(time_str, face12s);
        draw_text_aa_clipped(
            sink,
            tr.x + tr.w - tw - 12,
            tr.y + 6,
            time_str,
            pal.text,
            face12s,
            clip,
        );
    }
    if !date_str.is_empty() {
        let dw = ntfont::text_width_aa(date_str, face12);
        draw_text_aa_clipped(
            sink,
            tr.x + tr.w - dw - 12,
            tr.y + 22,
            date_str,
            pal.text_secondary,
            face12,
            clip,
        );
    }
}

// ---------------------------------------------------------------------------
// 4. Obsidian Glass Start Menu (1:1 Pic 5 bottom-left!)
// ---------------------------------------------------------------------------

pub fn rf_start_menu_rect(fb_w: i32, fb_h: i32) -> ClipRect {
    let _ = fb_w;
    let w = 342;
    let h = 416;
    ClipRect {
        x: 16,
        y: (fb_h - DOCK_H - DOCK_BOTTOM_MARGIN - h - 10).max(12),
        w,
        h,
    }
}

pub fn rf_start_settings_rect(fb_w: i32, fb_h: i32) -> ClipRect {
    let r = rf_start_menu_rect(fb_w, fb_h);
    ClipRect {
        x: r.x + r.w - 72,
        y: r.y + 12,
        w: 28,
        h: 28,
    }
}

pub fn rf_start_power_rect(fb_w: i32, fb_h: i32) -> ClipRect {
    let r = rf_start_menu_rect(fb_w, fb_h);
    ClipRect {
        x: r.x + r.w - 40,
        y: r.y + 12,
        w: 28,
        h: 28,
    }
}

pub fn rf_start_tile_rect(fb_w: i32, fb_h: i32, pos: usize) -> ClipRect {
    let r = rf_start_menu_rect(fb_w, fb_h);
    let col = (pos % 5) as i32;
    let row = (pos / 5) as i32;
    ClipRect {
        x: r.x + 12 + col * 64,
        y: r.y + 78 + row * 70,
        w: 58,
        h: 66,
    }
}

pub fn rf_start_rec_rect(fb_w: i32, fb_h: i32, idx: usize) -> ClipRect {
    let r = rf_start_menu_rect(fb_w, fb_h);
    let col = (idx % 2) as i32;
    let row = (idx / 2) as i32;
    ClipRect {
        x: r.x + 14 + col * 158,
        y: r.y + 276 + row * 38,
        w: 152,
        h: 34,
    }
}

/// Pinned-app id -> atlas icon. Ids 0..=5 track the `AppIcon`
/// discriminants; 6 is the GTA III launcher (atlas 9) and 7 is
/// Task Manager (atlas 10).
pub fn pinned_app_icon(app_id: usize) -> AppIcon {
    match app_id {
        6 => AppIcon::Gta3,
        7 => AppIcon::TaskManager,
        8 => AppIcon::EventViewer,
        9 => AppIcon::DeviceManager,
        _ => AppIcon::from_index(app_id),
    }
}

/// Render the 1:1 Pic-5 Obsidian Glass Start Menu.
pub fn draw_rf_start_menu<S: PixelSink>(
    sink: &mut S,
    fb_w: i32,
    fb_h: i32,
    hover: i64,
    state: &StartMenuState,
    recent: &[ExplorerEntry],
    pal: &RfPalette,
    blur: &[u32],
    bw: i32,
    bh: i32,
    clip: &ClipRect,
) {
    let r = rf_start_menu_rect(fb_w, fb_h);
    drop_shadow_blend(sink, r, 14, 6, clip);
    fill_glass_surface(
        sink,
        r,
        14,
        pal.popup_tint,
        pal.popup_alpha as u32,
        44,
        24,
        blur,
        bw,
        bh,
        clip,
    );

    let face12 = ntfont::FontFace::new(ntfont::Weight::Regular, 12);
    let face12s = ntfont::FontFace::new(ntfont::Weight::Semibold, 12);
    let face13s = ntfont::FontFace::new(ntfont::Weight::Semibold, 13);

    // Top bar: User Avatar + Name + Settings & Power icons (exact Pic 5!)
    fill_circle_blend(sink, r.x + 28, r.y + 26, 12, pal.accent, 65, clip);
    stroke_rounded_rect_blend(
        sink,
        ClipRect {
            x: r.x + 16,
            y: r.y + 14,
            w: 24,
            h: 24,
        },
        12,
        0x00FF_FFFF,
        50,
        clip,
    );
    draw_text_aa_clipped(sink, r.x + 24, r.y + 17, "O", pal.text, face12s, clip);
    draw_text_aa_clipped(sink, r.x + 48, r.y + 18, "Osama", pal.text, face13s, clip);

    let sr = rf_start_settings_rect(fb_w, fb_h);
    let pr = rf_start_power_rect(fb_w, fb_h);
    if hover == 5 {
        fill_rounded_rect_blend(sink, sr, 7, 0x00FF_FFFF, 20, clip);
    }
    if hover == 6 {
        fill_rounded_rect_blend(sink, pr, 7, pal.danger, 200, clip);
    }
    draw_mono_icon_scaled(
        sink,
        sr.x + 7,
        sr.y + 7,
        14,
        MonoIcon::Settings,
        pal.text_secondary,
        225,
        clip,
    );
    draw_mono_icon_scaled(
        sink,
        pr.x + 7,
        pr.y + 7,
        14,
        MonoIcon::Power,
        if hover == 6 {
            0x00FF_FFFF
        } else {
            pal.text_secondary
        },
        230,
        clip,
    );

    // Pinned section (4-col grid of clean floating squircle app icons — exact Pic 5!)
    draw_text_aa_clipped(sink, r.x + 18, r.y + 56, "Pinned", pal.text, face12s, clip);
    draw_text_aa_clipped(
        sink,
        r.x + r.w - 44,
        r.y + 56,
        "All >",
        pal.text_tertiary,
        face12,
        clip,
    );

    let matches = state.matches();
    let count = state.match_count();
    let has_query = !state.query_text().is_empty();
    for pos in 0..count.min(PINNED_APPS.len()) {
        let app_id = matches[pos] as usize;
        let tile = rf_start_tile_rect(fb_w, fb_h, pos);
        // Only highlight hovered tile OR keyboard selection during search (never two boxes at rest!)
        let hot = hover == pos as i64 || (has_query && state.selected_app() == Some(matches[pos]));
        if hot {
            fill_rounded_rect_blend(sink, tile, RADIUS, 0x00FF_FFFF, 18, clip);
            stroke_rounded_rect_blend(sink, tile, RADIUS, 0x00FF_FFFF, 24, clip);
        }
        let tile_icon = pinned_app_icon(app_id);
        draw_app_icon(
            sink,
            tile.x + (tile.w - 32) / 2,
            tile.y + 8,
            32,
            tile_icon,
            255,
            clip,
        );
        let lbl = core::str::from_utf8(PINNED_APPS[app_id].label_text()).unwrap_or("");
        let lw = ntfont::text_width_aa(lbl, face12).min(tile.w - 4);
        draw_text_ellipsis(
            sink,
            tile.x + (tile.w - lw) / 2,
            tile.y + 46,
            tile.w - 4,
            lbl,
            pal.text,
            face12,
            clip,
        );
    }

    // Recommended section (2-col recent files with varied relative timestamps, exact Pic 5!)
    const REC_TIMES: [&str; 4] = ["50 min ago", "1 h ago", "2 h ago", "6 h ago"];
    draw_text_aa_clipped(
        sink,
        r.x + 18,
        r.y + 252,
        "Recommended",
        pal.text,
        face12s,
        clip,
    );
    for (idx, e) in recent.iter().take(4).enumerate() {
        let rr = rf_start_rec_rect(fb_w, fb_h, idx);
        let hot = hover == (10 + idx) as i64;
        if hot {
            fill_rounded_rect_blend(sink, rr, RADIUS_SM, 0x00FF_FFFF, 18, clip);
        }
        draw_file_icon(
            sink,
            rr.x + 6,
            rr.y + 7,
            20,
            file_icon_for_name(e.name(), e.is_dir),
            clip,
        );
        let nm = core::str::from_utf8(e.name()).unwrap_or("");
        draw_text_ellipsis(
            sink,
            rr.x + 32,
            rr.y + 2,
            rr.w - 36,
            nm,
            pal.text,
            face12,
            clip,
        );
        draw_text_aa_clipped(
            sink,
            rr.x + 32,
            rr.y + 17,
            REC_TIMES[idx % 4],
            pal.text_tertiary,
            face12,
            clip,
        );
    }

    // Bottom full-pill Search bar inside Start Menu (elevated glass pill matching Pic 5!)
    let sb = ClipRect {
        x: r.x + 14,
        y: r.y + r.h - 44,
        w: r.w - 28,
        h: 30,
    };
    fill_rounded_rect_blend(sink, sb, sb.h / 2, 0x00FF_FFFF, 16, clip);
    stroke_rounded_rect_blend(sink, sb, sb.h / 2, 0x00FF_FFFF, 30, clip);
    draw_mono_icon_scaled(
        sink,
        sb.x + 11,
        sb.y + 8,
        14,
        MonoIcon::Search,
        pal.text_tertiary,
        220,
        clip,
    );
    let q = core::str::from_utf8(state.query_text()).unwrap_or("");
    if q.is_empty() {
        draw_text_vcenter(
            sink,
            sb.x + 32,
            sb,
            "Search",
            pal.text_tertiary,
            face12,
            clip,
        );
    } else {
        let qw = draw_text_vcenter(sink, sb.x + 32, sb, q, pal.text, face12, clip);
        blend_rect(
            sink,
            ClipRect {
                x: sb.x + 34 + qw,
                y: sb.y + 8,
                w: 1,
                h: 14,
            },
            pal.accent,
            235,
            clip,
        );
    }
}

// ---------------------------------------------------------------------------
// 5. Centered Quick Search / Spotlight Overlay (1:1 Pic 5 center!)
// ---------------------------------------------------------------------------

pub fn rf_quick_search_rect(fb_w: i32, fb_h: i32) -> ClipRect {
    let w = 448;
    let h = 324;
    ClipRect {
        x: (fb_w - w) / 2,
        y: (fb_h - h) / 2 - 46,
        w,
        h,
    }
}

pub fn rf_quick_search_row_rect(fb_w: i32, fb_h: i32, row: usize) -> ClipRect {
    let r = rf_quick_search_rect(fb_w, fb_h);
    ClipRect {
        x: r.x + 10,
        y: r.y + 96 + row as i32 * 34,
        w: r.w - 20,
        h: 32,
    }
}

/// Render the 1:1 Pic-5 Centered Quick Search / Spotlight overlay.
pub fn draw_rf_quick_search<S: PixelSink>(
    sink: &mut S,
    fb_w: i32,
    fb_h: i32,
    state: &StartMenuState,
    pal: &RfPalette,
    blur: &[u32],
    bw: i32,
    bh: i32,
    clip: &ClipRect,
) {
    let r = rf_quick_search_rect(fb_w, fb_h);
    drop_shadow_blend(sink, r, WIN_RADIUS, 10, clip);
    fill_glass_surface(
        sink,
        r,
        WIN_RADIUS,
        pal.popup_tint,
        232,
        48,
        28,
        blur,
        bw,
        bh,
        clip,
    );

    let face12 = ntfont::FontFace::new(ntfont::Weight::Regular, 12);
    let face13 = ntfont::FontFace::new(ntfont::Weight::Regular, 13);
    let face14 = ntfont::FontFace::new(ntfont::Weight::Regular, 14);

    // Search input row
    draw_mono_icon(
        sink,
        r.x + 16,
        r.y + 15,
        MonoIcon::Search,
        pal.text_secondary,
        230,
        clip,
    );
    let q = core::str::from_utf8(state.query_text()).unwrap_or("");
    let input_rect = ClipRect {
        x: r.x + 42,
        y: r.y + 6,
        w: r.w - 58,
        h: 34,
    };
    if q.is_empty() {
        draw_text_vcenter(
            sink,
            r.x + 42,
            input_rect,
            "Search apps, files, and settings...",
            pal.text_tertiary,
            face14,
            clip,
        );
    } else {
        let qw = draw_text_vcenter(sink, r.x + 42, input_rect, q, pal.text, face14, clip);
        blend_rect(
            sink,
            ClipRect {
                x: r.x + 43 + qw,
                y: r.y + 15,
                w: 1,
                h: 16,
            },
            pal.text,
            235,
            clip,
        );
    }
    draw_hdivider(
        sink,
        r.x + 1,
        r.y + 46,
        r.w - 2,
        pal.divider_alpha as u32,
        clip,
    );

    // Subtle status hint line (exact Pic 5!)
    draw_text_aa_clipped(
        sink,
        r.x + 16,
        r.y + 53,
        "The file index is up to date.",
        pal.text_tertiary,
        face12,
        clip,
    );

    // Section: Apps
    draw_text_aa_clipped(
        sink,
        r.x + 16,
        r.y + 73,
        "Apps",
        pal.text_tertiary,
        face12,
        clip,
    );
    let matches = state.matches();
    let mc = state.match_count();
    let rows_shown = mc.min(4);
    for row in 0..rows_shown {
        let app_id = matches[row] as usize;
        let rr = rf_quick_search_row_rect(fb_w, fb_h, row);
        let sel = state.selected_app() == Some(matches[row]);
        if sel {
            // Exact Pic 5: clean borderless glass highlight + crisp 3px left accent indicator!
            fill_rounded_rect_blend(sink, rr, RADIUS_SM, 0x00FF_FFFF, 20, clip);
            fill_rounded_rect_blend(
                sink,
                ClipRect {
                    x: rr.x + 2,
                    y: rr.y + 7,
                    w: 3,
                    h: rr.h - 14,
                },
                2,
                pal.accent,
                245,
                clip,
            );
        }
        draw_app_icon(
            sink,
            rr.x + 12,
            rr.y + 5,
            22,
            pinned_app_icon(app_id),
            255,
            clip,
        );
        let lbl = core::str::from_utf8(PINNED_APPS[app_id].label_text()).unwrap_or("");
        draw_text_vcenter(sink, rr.x + 42, rr, lbl, pal.text, face13, clip);
        if sel {
            let ew = ntfont::text_width_aa("Enter", face12);
            draw_text_vcenter(
                sink,
                rr.x + rr.w - ew - 12,
                rr,
                "Enter",
                pal.text_tertiary,
                face12,
                clip,
            );
        }
    }

    // Section: Web (fills space naturally above footer — exact Pic 5!)
    let web_y = r.y + 94 + rows_shown as i32 * 34 + 10;
    if web_y + 44 < r.y + r.h - 30 {
        draw_text_aa_clipped(
            sink,
            r.x + 16,
            web_y,
            "Web",
            pal.text_tertiary,
            face12,
            clip,
        );
        draw_mono_icon_scaled(
            sink,
            r.x + 22,
            web_y + 23,
            14,
            MonoIcon::Search,
            pal.text_secondary,
            220,
            clip,
        );
        let mut wb = [0u8; 48];
        let mut wn = 0usize;
        let query_show = if q.is_empty() { "rustyfiles" } else { q };
        for part in ["\"", query_show, "\" search the web"] {
            for &b in part.as_bytes() {
                if wn < wb.len() {
                    wb[wn] = b;
                    wn += 1;
                }
            }
        }
        let wtext = core::str::from_utf8(&wb[..wn]).unwrap_or("");
        draw_text_aa_clipped(sink, r.x + 44, web_y + 18, wtext, pal.text, face12, clip);
        draw_text_aa_clipped(
            sink,
            r.x + 44,
            web_y + 34,
            "Web Search",
            pal.text_tertiary,
            face12,
            clip,
        );
    }

    // Bottom shortcut hints footer (exact Pic 5!)
    let foot = ClipRect {
        x: r.x,
        y: r.y + r.h - 28,
        w: r.w,
        h: 28,
    };
    draw_hdivider(
        sink,
        r.x + 1,
        foot.y,
        r.w - 2,
        pal.divider_alpha as u32,
        clip,
    );
    draw_text_vcenter(
        sink,
        r.x + 16,
        foot,
        "Enter: open    Ctrl+Enter: show in folder    Esc: close",
        pal.text_tertiary,
        face12,
        clip,
    );
}

// ---------------------------------------------------------------------------
// 6. Control Center / Quick Settings Panel (1:1 Pic 5 bottom-right!)
// ---------------------------------------------------------------------------

#[derive(Clone, Copy, Debug)]
pub struct RfControlCenterState {
    pub open: bool,
    pub wifi_on: bool,
    pub bt_on: bool,
    pub volume: u8,     // 0..=100
    pub brightness: u8, // 0..=100
    pub media_playing: bool,
}

impl RfControlCenterState {
    pub const fn new() -> Self {
        Self {
            open: false,
            wifi_on: false,
            bt_on: false,
            volume: 74,
            brightness: 62,
            media_playing: true,
        }
    }
}

impl Default for RfControlCenterState {
    fn default() -> Self {
        Self::new()
    }
}

pub fn rf_cc_rect(fb_w: i32, fb_h: i32) -> ClipRect {
    let w = 314;
    let h = 398;
    ClipRect {
        x: (fb_w - w - 14).max(0),
        y: (fb_h - DOCK_H - DOCK_BOTTOM_MARGIN - h - 10).max(12),
        w,
        h,
    }
}

pub fn rf_cc_wifi_rect(fb_w: i32, fb_h: i32) -> ClipRect {
    let r = rf_cc_rect(fb_w, fb_h);
    ClipRect {
        x: r.x + 12,
        y: r.y + 12,
        w: (r.w - 32) / 2,
        h: 52,
    }
}

pub fn rf_cc_bt_rect(fb_w: i32, fb_h: i32) -> ClipRect {
    let r = rf_cc_rect(fb_w, fb_h);
    let w = (r.w - 32) / 2;
    ClipRect {
        x: r.x + 12 + w + 8,
        y: r.y + 12,
        w,
        h: 52,
    }
}

pub fn rf_cc_vol_slider_rect(fb_w: i32, fb_h: i32) -> ClipRect {
    let r = rf_cc_rect(fb_w, fb_h);
    ClipRect {
        x: r.x + 12,
        y: r.y + 220,
        w: r.w - 24,
        h: 54,
    }
}

pub fn rf_cc_bright_slider_rect(fb_w: i32, fb_h: i32) -> ClipRect {
    let r = rf_cc_rect(fb_w, fb_h);
    ClipRect {
        x: r.x + 12,
        y: r.y + 282,
        w: r.w - 24,
        h: 54,
    }
}

/// Render the 1:1 Pic-5 Control Center / Quick Settings obsidian glass panel.
pub fn draw_rf_control_center<S: PixelSink>(
    sink: &mut S,
    fb_w: i32,
    fb_h: i32,
    cc: &RfControlCenterState,
    net_up: bool,
    ip_str: &str,
    pal: &RfPalette,
    blur: &[u32],
    bw: i32,
    bh: i32,
    clip: &ClipRect,
) {
    let r = rf_cc_rect(fb_w, fb_h);
    drop_shadow_blend(sink, r, 14, 8, clip);
    fill_glass_surface(
        sink,
        r,
        14,
        pal.popup_tint,
        pal.popup_alpha as u32,
        46,
        26,
        blur,
        bw,
        bh,
        clip,
    );

    let face12 = ntfont::FontFace::new(ntfont::Weight::Regular, 12);
    let face12s = ntfont::FontFace::new(ntfont::Weight::Semibold, 12);

    let draw_tile =
        |sink: &mut S, tr: ClipRect, icon: MonoIcon, title: &str, status: &str, active: bool| {
            fill_rounded_rect_blend(
                sink,
                tr,
                CARD_RADIUS,
                0x00FF_FFFF,
                if active { 20 } else { 11 },
                clip,
            );
            stroke_rounded_rect_blend(
                sink,
                tr,
                CARD_RADIUS,
                0x00FF_FFFF,
                if active { 34 } else { 20 },
                clip,
            );
            fill_circle_blend(
                sink,
                tr.x + 24,
                tr.y + tr.h / 2,
                14,
                if active { pal.accent } else { 0x00FF_FFFF },
                if active { 240 } else { 22 },
                clip,
            );
            draw_mono_icon_scaled(
                sink,
                tr.x + 17,
                tr.y + tr.h / 2 - 7,
                14,
                icon,
                if active { 0x0010_1014 } else { pal.text },
                245,
                clip,
            );
            draw_text_aa_clipped(sink, tr.x + 46, tr.y + 10, title, pal.text, face12s, clip);
            draw_text_ellipsis(
                sink,
                tr.x + 46,
                tr.y + 27,
                (tr.w - 66).max(20),
                status,
                pal.text_secondary,
                face12,
                clip,
            );
            draw_mono_icon_scaled(
                sink,
                tr.x + tr.w - 18,
                tr.y + tr.h / 2 - 5,
                10,
                MonoIcon::ChevronDown,
                pal.text_secondary,
                220,
                clip,
            );
        };

    // Row 1: Wi-Fi & Bluetooth
    draw_tile(
        sink,
        rf_cc_wifi_rect(fb_w, fb_h),
        MonoIcon::Wifi,
        "Wi-Fi",
        if cc.wifi_on { "Connected" } else { "Off" },
        cc.wifi_on,
    );
    draw_tile(
        sink,
        rf_cc_bt_rect(fb_w, fb_h),
        MonoIcon::Bluetooth,
        "Bluetooth",
        if cc.bt_on { "On" } else { "Off" },
        cc.bt_on,
    );

    // Row 2: Ethernet full-width tile
    let eth = ClipRect {
        x: r.x + 12,
        y: r.y + 72,
        w: r.w - 24,
        h: 52,
    };
    draw_tile(
        sink,
        eth,
        MonoIcon::Ethernet,
        "Ethernet",
        if net_up { ip_str } else { "Disconnected" },
        net_up,
    );

    // Row 3: Media Player Card with playback progress bar + timestamps (exact Pic 5!)
    let med = ClipRect {
        x: r.x + 12,
        y: r.y + 132,
        w: r.w - 24,
        h: 80,
    };
    fill_rounded_rect_blend(sink, med, CARD_RADIUS, 0x00FF_FFFF, 12, clip);
    stroke_rounded_rect_blend(sink, med, CARD_RADIUS, 0x00FF_FFFF, 22, clip);
    let art = ClipRect {
        x: med.x + 10,
        y: med.y + 12,
        w: 46,
        h: 46,
    };
    let avis = art.intersect(clip);
    for py in avis.y..avis.y + avis.h {
        for px in avis.x..avis.x + avis.w {
            let c = gallery_thumb_pixel(5, px - art.x, py - art.y, art.w, art.h);
            let _ = sink.put_pixel(px, py, c);
        }
    }
    stroke_rounded_rect_blend(sink, art, 6, 0x00FF_FFFF, 30, clip);
    draw_text_aa_clipped(
        sink,
        med.x + 66,
        med.y + 10,
        "NTOS Audio",
        pal.text_tertiary,
        face12,
        clip,
    );
    draw_text_aa_clipped(
        sink,
        med.x + 66,
        med.y + 25,
        "Obsidian Wave",
        pal.text,
        face12s,
        clip,
    );
    draw_text_aa_clipped(
        sink,
        med.x + 66,
        med.y + 41,
        "Rust Synth",
        pal.text_secondary,
        face12,
        clip,
    );
    draw_text_aa_clipped(
        sink,
        med.x + 148,
        med.y + 41,
        "1:03 / 3:20",
        pal.text_tertiary,
        face12,
        clip,
    );
    // Uniformly sized crisp transport controls
    draw_mono_icon_scaled(
        sink,
        med.x + med.w - 70,
        med.y + 24,
        14,
        MonoIcon::SkipBack,
        pal.text_secondary,
        225,
        clip,
    );
    draw_mono_icon_scaled(
        sink,
        med.x + med.w - 46,
        med.y + 24,
        14,
        MonoIcon::Play,
        pal.text,
        245,
        clip,
    );
    draw_mono_icon_scaled(
        sink,
        med.x + med.w - 22,
        med.y + 24,
        14,
        MonoIcon::SkipFwd,
        pal.text_secondary,
        225,
        clip,
    );
    // Thin progress bar along bottom of media card
    let mbar = ClipRect {
        x: med.x + 10,
        y: med.y + med.h - 10,
        w: med.w - 20,
        h: 3,
    };
    fill_rounded_rect_blend(sink, mbar, 2, 0x00FF_FFFF, 28, clip);
    fill_rounded_rect_blend(
        sink,
        ClipRect {
            x: mbar.x,
            y: mbar.y,
            w: (mbar.w * 34) / 100,
            h: mbar.h,
        },
        2,
        pal.accent,
        235,
        clip,
    );

    // Row 4 & 5: Labeled Volume & Brightness Sliders with sleek circular white knob (1:1 Pic 5!)
    let draw_slider =
        |sink: &mut S, sr: ClipRect, icon: MonoIcon, pct: u8, label: &str, right_mic: bool| {
            fill_rounded_rect_blend(sink, sr, CARD_RADIUS, 0x00FF_FFFF, 11, clip);
            stroke_rounded_rect_blend(sink, sr, CARD_RADIUS, 0x00FF_FFFF, 20, clip);
            let row_cy = sr.y + 19;
            fill_circle_blend(
                sink,
                sr.x + 21,
                row_cy,
                11,
                pal.accent,
                if right_mic { 45 } else { 225 },
                clip,
            );
            draw_mono_icon_scaled(
                sink,
                sr.x + 15,
                row_cy - 6,
                12,
                icon,
                if right_mic { pal.text } else { 0x0010_1014 },
                240,
                clip,
            );
            let right_pad = if right_mic { 58 } else { 34 };
            let track = ClipRect {
                x: sr.x + 40,
                y: row_cy - 2,
                w: (sr.w - 40 - right_pad).max(40),
                h: 4,
            };
            fill_rounded_rect_blend(sink, track, 2, 0x00FF_FFFF, 30, clip);
            let fill_w = (track.w * pct.min(100) as i32) / 100;
            fill_rounded_rect_blend(
                sink,
                ClipRect {
                    x: track.x,
                    y: track.y,
                    w: fill_w.max(6),
                    h: track.h,
                },
                2,
                pal.accent,
                245,
                clip,
            );
            // Sleek 11px circular white knob (exact Pic 5!)
            let kx = (track.x + fill_w).clamp(track.x + 6, track.x + track.w - 6);
            fill_circle_blend(sink, kx, row_cy, 6, 0x00FF_FFFF, 255, clip);

            // Right quick icons matching Pic 5
            if right_mic {
                fill_circle_blend(sink, sr.x + sr.w - 40, row_cy, 10, 0x00FF_FFFF, 18, clip);
                draw_mono_icon_scaled(
                    sink,
                    sr.x + sr.w - 46,
                    row_cy - 6,
                    12,
                    MonoIcon::Mic,
                    pal.text_secondary,
                    225,
                    clip,
                );
                fill_circle_blend(sink, sr.x + sr.w - 18, row_cy, 10, 0x00FF_FFFF, 18, clip);
                draw_mono_icon_scaled(
                    sink,
                    sr.x + sr.w - 24,
                    row_cy - 6,
                    12,
                    MonoIcon::Sliders,
                    pal.text_secondary,
                    225,
                    clip,
                );
            } else {
                fill_circle_blend(sink, sr.x + sr.w - 18, row_cy, 10, 0x00FF_FFFF, 18, clip);
                draw_text_vcenter(
                    sink,
                    sr.x + sr.w - 21,
                    ClipRect {
                        x: sr.x + sr.w - 28,
                        y: row_cy - 8,
                        w: 20,
                        h: 16,
                    },
                    "2",
                    pal.text_secondary,
                    face12,
                    clip,
                );
            }

            // Bottom descriptive subtitle inside slider card (exact Pic 5!)
            draw_text_aa_clipped(
                sink,
                sr.x + 14,
                sr.y + 34,
                label,
                pal.text_secondary,
                face12,
                clip,
            );
        };
    draw_slider(
        sink,
        rf_cc_vol_slider_rect(fb_w, fb_h),
        MonoIcon::Volume,
        cc.volume,
        "NTOS Audio Out",
        true,
    );
    draw_slider(
        sink,
        rf_cc_bright_slider_rect(fb_w, fb_h),
        MonoIcon::Sun,
        cc.brightness,
        "Brightness",
        false,
    );

    // Full-Width Bottom Quick Action Strip (7 evenly distributed circular glass buttons — zero right void!)
    let strip_y = r.y + r.h - 46;
    draw_hdivider(
        sink,
        r.x + 12,
        strip_y,
        r.w - 24,
        pal.divider_alpha as u32,
        clip,
    );
    let qicons = [
        (MonoIcon::Moon, true),
        (MonoIcon::Wifi, cc.wifi_on),
        (MonoIcon::Bluetooth, cc.bt_on),
        (MonoIcon::Sliders, false),
        (MonoIcon::Lock, false),
        (MonoIcon::Settings, false),
        (MonoIcon::Power, false),
    ];
    let step = (r.w - 52) / (qicons.len() as i32 - 1);
    for (i, &(ic, lit)) in qicons.iter().enumerate() {
        let cx = r.x + 26 + i as i32 * step;
        let cy = strip_y + 23;
        fill_circle_blend(
            sink,
            cx,
            cy,
            13,
            if lit { pal.accent } else { 0x00FF_FFFF },
            if lit { 235 } else { 18 },
            clip,
        );
        draw_mono_icon_scaled(
            sink,
            cx - 7,
            cy - 7,
            14,
            ic,
            if lit { 0x0010_1014 } else { pal.text_secondary },
            235,
            clip,
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::explorer::{ExplorerEntry, ExplorerState};
    use crate::fb::{FramebufferInfo, GopSink};
    use crate::rf_explorer::{
        draw_rf_explorer, ExplorerRenderData, RfExplorerUi, VIEW_GRID, VIEW_LIST,
    };
    use crate::rf_theme::RfPalette;
    use crate::rf_wallpaper::{blur_wallpaper_3pass, render_obsidian_wallpaper};
    use crate::startmenu::StartMenuState;

    fn mk_entry(name: &[u8], size: u32, is_dir: bool) -> ExplorerEntry {
        let mut e = ExplorerEntry::EMPTY;
        let n = name.len().min(13);
        e.name[..n].copy_from_slice(&name[..n]);
        e.name_len = n;
        e.size = size;
        e.is_dir = is_dir;
        e.dos_date = ((2026 - 1980) << 9) | (12 << 5) | 15;
        e.dos_time = (9 << 11) | (41 << 5);
        e
    }

    fn copy_wp(mem: &mut [u8], wp: &[u32], w: usize, h: usize) {
        for i in 0..w * h {
            let b = wp[i].to_le_bytes();
            mem[i * 4..i * 4 + 4].copy_from_slice(&b);
        }
    }

    fn write_ppm(path: &std::path::Path, mem: &[u8], w: usize, h: usize) {
        use std::io::Write;
        let mut f = std::fs::File::create(path).expect("create ppm");
        write!(f, "P6\n{} {}\n255\n", w, h).expect("ppm hdr");
        let mut rgb = std::vec::Vec::with_capacity(w * h * 3);
        for px in mem.chunks_exact(4) {
            // GopSink stores 0x00RRGGBB in LE => [B, G, R, 0]
            rgb.push(px[2]);
            rgb.push(px[1]);
            rgb.push(px[0]);
        }
        f.write_all(&rgb).expect("ppm pixels");
    }

    #[test]
    fn rf_visual_snapshots_render_cleanly() {
        let Ok(out_dir) = std::env::var("RF_RENDER_DIR") else {
            // Fast unit smoke when not generating PNGs: verify key rects stay inside 1280x800.
            let d = rf_dock_rect(1280, 800);
            let t = rf_tray_pill_rect(1280, 800);
            assert!(d.x > 0 && d.y + d.h < 800);
            assert!(t.x > d.x + d.w && t.x + t.w < 1280);
            return;
        };
        let dir = std::path::Path::new(&out_dir);
        std::fs::create_dir_all(dir).expect("mkdir");
        const W: usize = 1280;
        const H: usize = 800;
        const BW: usize = 320;
        const BH: usize = 200;

        let mut wp = std::vec![0u32; W * H];
        let mut blur = std::vec![0u32; BW * BH];
        render_obsidian_wallpaper(0, &mut wp, W, H);
        blur_wallpaper_3pass(&wp, W, H, &mut blur, BW, BH);

        let info = FramebufferInfo::new(0x1000, W as u32, H as u32, (W * 4) as u32, 32, 1).unwrap();
        let full = ClipRect::full(W as u32, H as u32);
        let pal = RfPalette::obsidian(0, 2);
        let mut mem = std::vec![0u8; W * H * 4];

        // --- Scene 1: 1:1 Pic 2 (File Explorer List View + Floating Dock) ---
        copy_wp(&mut mem, &wp, W, H);
        {
            let mut sink = GopSink::new(info, &mut mem).unwrap();
            let mut exp = ExplorerState::new();
            let entries = [
                mk_entry(b"archive", 0, true),
                mk_entry(b"brand assets", 0, true),
                mk_entry(b"invoices", 0, true),
                mk_entry(b"rustyfiles", 0, true),
                mk_entry(b"website", 0, true),
                mk_entry(b"budget.xlsx", 82_022, false),
                mk_entry(b"cover.psd", 21_600_665, false),
                mk_entry(b"trailer.mp4", 46_137_344, false),
                mk_entry(b"deck.pdf", 2_998_927, false),
                mk_entry(b"roadmap.md", 6_246, false),
            ];
            exp.set_listing(b"\\", &entries);
            let _ = exp.select_index(3);
            let ui = RfExplorerUi {
                view_mode: VIEW_LIST,
                sidebar_open: true,
                details_open: false,
                sidebar_sel: 1,
                ..RfExplorerUi::new()
            };
            let filt: [usize; 10] = [0, 1, 2, 3, 4, 5, 6, 7, 8, 9];
            let win = ClipRect {
                x: 96,
                y: 34,
                w: 1088,
                h: 676,
            };
            drop_shadow_blend(&mut sink, win, WIN_RADIUS, 6, &full);
            let edata = ExplorerRenderData {
                state: &exp,
                ui: &ui,
                filtered: &filt,
                first_visible: 0,
                focused: true,
                on_ram: false,
                caption_hover: -1,
                bmp: None,
                text_lines: &[],
                text_lens: &[],
                text_count: 0,
                wallpapers_mode: false,
                fast_glass: false,
            };
            draw_rf_explorer(
                &mut sink, win, &pal, &edata, &blur, BW as i32, BH as i32, &full,
            );
            draw_rf_dock(
                &mut sink,
                W as i32,
                H as i32,
                [
                    (false, false),
                    (false, false),
                    (true, true),
                    (false, false),
                    (false, false),
                    (false, false),
                ],
                -1,
                false,
                false,
                false,
                true,
                "10:34",
                "15.12.2026",
                &pal,
                &blur,
                BW as i32,
                BH as i32,
                &full,
            );
        }
        write_ppm(&dir.join("scene1_explorer_list.ppm"), &mem, W, H);

        // --- Scene 2: 1:1 Pic 3 (12-Item Wallpapers Thumbnail Grid + Details Pane + Drives + Angled Tags) ---
        copy_wp(&mut mem, &wp, W, H);
        {
            let mut sink = GopSink::new(info, &mut mem).unwrap();
            let mut exp = ExplorerState::new();
            let entries = [
                mk_entry(b"IMG100.JPG", 1_150_784, false),
                mk_entry(b"IMG101.JPG", 984_320, false),
                mk_entry(b"IMG102.JPG", 1_420_112, false),
                mk_entry(b"IMG103.JPG", 1_240_064, false),
                mk_entry(b"IMG104.JPG", 876_544, false),
                mk_entry(b"THEMEB24.JPG", 1_150_784, false),
                mk_entry(b"THEMEA20.JPG", 1_048_576, false),
                mk_entry(b"THEMEA23.JPG", 1_012_480, false),
                mk_entry(b"THEMEC28.JPG", 1_310_720, false),
                mk_entry(b"THEMED32.JPG", 912_384, false),
                mk_entry(b"THEMED33.JPG", 894_976, false),
                mk_entry(b"OBSIDIAN.JPG", 921_600, false),
            ];
            exp.set_listing(b"\\Wallpapers", &entries);
            let _ = exp.select_index(5); // Highlight ThemeB-img24.jpg like Pic 3!
            let ui = RfExplorerUi {
                view_mode: VIEW_GRID,
                sidebar_open: true,
                details_open: true,
                sidebar_sel: 5,
                ..RfExplorerUi::new()
            };
            let filt: [usize; 12] = [0, 1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11];
            let win = ClipRect {
                x: 48,
                y: 20,
                w: 1184,
                h: 704,
            };
            drop_shadow_blend(&mut sink, win, WIN_RADIUS, 6, &full);
            let edata = ExplorerRenderData {
                state: &exp,
                ui: &ui,
                filtered: &filt,
                first_visible: 0,
                focused: true,
                on_ram: false,
                caption_hover: -1,
                bmp: None,
                text_lines: &[],
                text_lens: &[],
                text_count: 0,
                wallpapers_mode: true,
                fast_glass: false,
            };
            draw_rf_explorer(
                &mut sink, win, &pal, &edata, &blur, BW as i32, BH as i32, &full,
            );
            draw_rf_dock(
                &mut sink,
                W as i32,
                H as i32,
                [
                    (false, false),
                    (false, false),
                    (true, true),
                    (false, false),
                    (false, false),
                    (false, false),
                ],
                -1,
                false,
                false,
                false,
                true,
                "10:34",
                "15.12.2026",
                &pal,
                &blur,
                BW as i32,
                BH as i32,
                &full,
            );
        }
        write_ppm(&dir.join("scene2_explorer_grid.ppm"), &mem, W, H);

        // --- Scene 3: 1:1 Pic 4 (Settings Cards + Orange Toggle + Floating Toast cleanly inside bottom-right) ---
        copy_wp(&mut mem, &wp, W, H);
        {
            let mut sink = GopSink::new(info, &mut mem).unwrap();
            let win = ClipRect {
                x: 96,
                y: 34,
                w: 1088,
                h: 676,
            };
            drop_shadow_blend(&mut sink, win, WIN_RADIUS, 6, &full);
            let sdata = RfSettingsData {
                wallpaper_idx: 0,
                accent_idx: 0,
                transparency: 2,
                ferry_enabled: true,
                uptime_str: "00:12:48",
                ip_str: "10.0.2.15",
                mem_str: "macOS | ~95.6 MB/s (Wi-Fi)",
                win_count: 2,
                focused: true,
                caption_hover: -1,
            };
            draw_rf_settings(
                &mut sink, win, &pal, &sdata, &blur, BW as i32, BH as i32, &full,
            );
            draw_rf_toast(
                &mut sink,
                W as i32,
                H as i32,
                "MacBook Pro wants to send you files",
                "Holiday photos and 2 items | 1.4 GB",
                "Unpaired device: its name can't be verified",
                &pal,
                &blur,
                BW as i32,
                BH as i32,
                &full,
            );
            draw_rf_dock(
                &mut sink,
                W as i32,
                H as i32,
                [
                    (false, false),
                    (false, false),
                    (false, false),
                    (false, false),
                    (false, false),
                    (true, true),
                ],
                -1,
                false,
                false,
                false,
                true,
                "10:34",
                "15.12.2026",
                &pal,
                &blur,
                BW as i32,
                BH as i32,
                &full,
            );
        }
        write_ppm(&dir.join("scene3_settings_toast.ppm"), &mem, W, H);

        // --- Scene 4: 1:1 Pic 5 (Desktop Shell: Clean Floating Start Menu + Spotlight + Control Center + Dock) ---
        copy_wp(&mut mem, &wp, W, H);
        {
            let mut sink = GopSink::new(info, &mut mem).unwrap();
            let mut sm_start = StartMenuState::new();
            let recent = [
                mk_entry(b"HELLO.TXT", 28, false),
                mk_entry(b"BLOOM1.BMP", 48_054, false),
                mk_entry(b"ROADMAP.MD", 6_246, false),
                mk_entry(b"WRITTEN.TXT", 128, false),
            ];
            draw_rf_start_menu(
                &mut sink, W as i32, H as i32, -1, &sm_start, &recent, &pal, &blur, BW as i32,
                BH as i32, &full,
            );
            let _ = sm_start.on_key(b'e');
            draw_rf_quick_search(
                &mut sink, W as i32, H as i32, &sm_start, &pal, &blur, BW as i32, BH as i32, &full,
            );
            let cc = RfControlCenterState {
                open: true,
                ..RfControlCenterState::new()
            };
            draw_rf_control_center(
                &mut sink,
                W as i32,
                H as i32,
                &cc,
                true,
                "Connected",
                &pal,
                &blur,
                BW as i32,
                BH as i32,
                &full,
            );
            draw_rf_dock(
                &mut sink,
                W as i32,
                H as i32,
                [
                    (true, false),
                    (false, false),
                    (true, false),
                    (true, false),
                    (false, false),
                    (false, false),
                ],
                -1,
                false,
                false,
                true,
                true,
                "10:34",
                "15.12.2026",
                &pal,
                &blur,
                BW as i32,
                BH as i32,
                &full,
            );
        }
        write_ppm(&dir.join("scene4_desktop_shell.ppm"), &mem, W, H);
    }
}
