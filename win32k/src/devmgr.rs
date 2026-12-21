//! Device Manager: PCI device/driver inventory from a live ECAM
//! scan snapshot (kernel-fed). Pure state/logic (host-tested) plus
//! Obsidian Glass rendering. Enable/Disable toggles are recorded
//! by the kernel (per-BDF disabled set + serial log); devices with
//! no in-kernel driver show "No driver" honestly.

use crate::fb::{PixelSink, WINDOW_TITLE_H};
use crate::gdi::ClipRect;
use crate::rf_gfx::{
    draw_text_aa_clipped, draw_text_ellipsis, draw_text_vcenter, fill_rounded_rect_blend,
    stroke_rounded_rect_blend,
};
use crate::rf_theme::RfPalette;

/// Maximum devices retained per snapshot.
pub const MAX_DEVICES: usize = 32;

/// One PCI function from the kernel ECAM scan.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DmDeviceInfo {
    /// Packed (bus<<16 | device<<8 | function).
    pub bdf: u32,
    pub vendor_id: u16,
    pub device_id: u16,
    pub class: u8,
    pub subclass: u8,
    /// Set when the kernel's disabled-device set contains this BDF.
    pub disabled: bool,
}

impl DmDeviceInfo {
    pub const EMPTY: Self = Self {
        bdf: 0,
        vendor_id: 0,
        device_id: 0,
        class: 0,
        subclass: 0,
        disabled: false,
    };

    /// Display status text.
    pub fn status(&self) -> &'static str {
        if self.disabled {
            "Disabled"
        } else if driver_name(self.vendor_id, self.device_id).is_some() {
            "OK"
        } else {
            "No driver"
        }
    }

    /// Driver label, or the class name when no driver matched.
    pub fn display_name(&self) -> &'static str {
        driver_name(self.vendor_id, self.device_id).unwrap_or_else(|| class_name(self.class))
    }
}

/// Human-readable PCI class name (PCI FW spec class codes).
pub fn class_name(class: u8) -> &'static str {
    match class {
        0x00 => "Unclassified",
        0x01 => "Mass storage",
        0x02 => "Network",
        0x03 => "Display",
        0x04 => "Multimedia",
        0x05 => "Memory",
        0x06 => "Bridge",
        0x07 => "Communication",
        0x08 => "System",
        0x0B => "Processor",
        0x0C => "Serial bus",
        0x0D => "Wireless",
        0x12 => "Processing accel.",
        0xFF => "Unclassified",
        _ => "Other",
    }
}

/// In-kernel driver matched by (vendor, device), if any.
pub fn driver_name(vendor: u16, device: u16) -> Option<&'static str> {
    match (vendor, device) {
        (0x1AF4, 0x1001) | (0x1AF4, 0x1042) => Some("VirtIO Block"),
        (0x1AF4, 0x1000) | (0x1AF4, 0x1041) => Some("VirtIO Net"),
        (0x1AF4, _) => Some("VirtIO (generic)"),
        (0x8086, _) => Some("Intel (generic)"),
        _ => None,
    }
}

fn fmt_hex4(v: u16, out: &mut [u8]) -> usize {
    const HEX: &[u8; 16] = b"0123456789ABCDEF";
    let vals = [
        ((v >> 12) & 0xF) as u8,
        ((v >> 8) & 0xF) as u8,
        ((v >> 4) & 0xF) as u8,
        (v & 0xF) as u8,
    ];
    for (i, d) in vals.iter().enumerate() {
        if i < out.len() {
            out[i] = HEX[*d as usize];
        }
    }
    4.min(out.len())
}

fn fmt_dec(v: u64, out: &mut [u8]) -> usize {
    let mut tmp = [0u8; 20];
    let mut t = 0usize;
    let mut x = v;
    loop {
        tmp[t] = b'0' + (x % 10) as u8;
        t += 1;
        x /= 10;
        if x == 0 {
            break;
        }
    }
    let n = t.min(out.len());
    for i in 0..n {
        out[i] = tmp[t - 1 - i];
    }
    n
}

/// Format a packed BDF as `"BB:DD.F"` (two-digit hex bus/device).
pub fn fmt_bdf(bdf: u32, out: &mut [u8]) -> usize {
    const HEX: &[u8; 16] = b"0123456789ABCDEF";
    let bus = (bdf >> 16) as u8;
    let dev = (bdf >> 8) as u8;
    let fun = (bdf & 0xFF) as u8;
    let chars: [u8; 5] = [
        HEX[(bus >> 4) as usize],
        HEX[(bus & 0xF) as usize],
        b':',
        HEX[(dev >> 4) as usize],
        HEX[(dev & 0xF) as usize],
    ];
    let mut n = 0usize;
    for &c in &chars {
        if n < out.len() {
            out[n] = c;
            n += 1;
        }
    }
    if n < out.len() {
        out[n] = b'.';
        n += 1;
    }
    if n < out.len() {
        out[n] = b'0' + fun.min(9);
        n += 1;
    }
    n
}

/// Device Manager state.
#[derive(Clone, Copy, Debug)]
pub struct DeviceMgrState {
    devices: [DmDeviceInfo; MAX_DEVICES],
    count: usize,
    selected_bdf: Option<u32>,
    pub scroll: usize,
}

impl Default for DeviceMgrState {
    fn default() -> Self {
        Self::new()
    }
}

impl DeviceMgrState {
    pub const fn new() -> Self {
        Self {
            devices: [DmDeviceInfo::EMPTY; MAX_DEVICES],
            count: 0,
            selected_bdf: None,
            scroll: 0,
        }
    }

    /// Replace the inventory; selection follows the same BDF.
    pub fn set_devices(&mut self, devices: &[DmDeviceInfo]) {
        let n = devices.len().min(MAX_DEVICES);
        self.devices[..n].copy_from_slice(&devices[..n]);
        self.count = n;
        if let Some(bdf) = self.selected_bdf {
            if !self.devices[..n].iter().any(|d| d.bdf == bdf) {
                self.selected_bdf = None;
            }
        }
        if self.selected_bdf.is_none() && n > 0 {
            self.selected_bdf = Some(self.devices[0].bdf);
        }
        if self.scroll >= n {
            self.scroll = n.saturating_sub(1);
        }
    }

    pub fn devices(&self) -> &[DmDeviceInfo] {
        &self.devices[..self.count]
    }

    pub fn selected(&self) -> Option<&DmDeviceInfo> {
        let bdf = self.selected_bdf?;
        self.devices[..self.count].iter().find(|d| d.bdf == bdf)
    }

    pub fn selected_index(&self) -> Option<usize> {
        let bdf = self.selected_bdf?;
        self.devices[..self.count].iter().position(|d| d.bdf == bdf)
    }

    pub fn select(&mut self, idx: usize) -> bool {
        if self.count == 0 {
            return false;
        }
        let i = idx.min(self.count - 1);
        let changed = self.selected_bdf != Some(self.devices[i].bdf);
        self.selected_bdf = Some(self.devices[i].bdf);
        changed
    }

    pub fn move_selection(&mut self, delta: i32) -> bool {
        if self.count == 0 {
            return false;
        }
        let cur = self.selected_index().unwrap_or(0) as i32;
        let next = (cur + delta).clamp(0, self.count as i32 - 1) as usize;
        self.select(next)
    }

    pub fn clamp_scroll(&mut self, visible: usize) {
        if self.count == 0 || visible == 0 {
            self.scroll = 0;
            return;
        }
        if let Some(sel) = self.selected_index() {
            if sel < self.scroll {
                self.scroll = sel;
            } else if sel >= self.scroll + visible {
                self.scroll = sel + 1 - visible;
            }
        }
        let max_scroll = self.count.saturating_sub(visible);
        if self.scroll > max_scroll {
            self.scroll = max_scroll;
        }
    }

    /// (bdf, disable?) for the selected device — the kernel applies
    /// it to its disabled set and logs the action.
    pub fn toggle_action(&self) -> Option<(u32, bool)> {
        self.selected().map(|d| (d.bdf, !d.disabled))
    }
}

// --- Geometry ---

pub const ROW_H: i32 = 27;
pub const DETAIL_H: i32 = 86;

fn content_y(win: ClipRect) -> i32 {
    win.y + WINDOW_TITLE_H as i32
}

pub fn list_rect(win: ClipRect) -> ClipRect {
    ClipRect {
        x: win.x + 10,
        y: content_y(win) + 10,
        w: (win.w - 20).max(0),
        // Reserve detail pane + footer button row below the list.
        h: (win.h - WINDOW_TITLE_H as i32 - 20 - DETAIL_H - 42).max(0),
    }
}

pub fn row_rect(win: ClipRect, visible_row: usize) -> ClipRect {
    let l = list_rect(win);
    ClipRect {
        x: l.x + 4,
        y: l.y + 26 + visible_row as i32 * ROW_H,
        w: (l.w - 8).max(0),
        h: ROW_H,
    }
}

pub fn visible_rows(win: ClipRect) -> usize {
    let l = list_rect(win);
    ((l.h - 26).max(0) / ROW_H) as usize
}

pub fn detail_rect(win: ClipRect) -> ClipRect {
    let l = list_rect(win);
    ClipRect {
        x: l.x,
        y: l.y + l.h + 8,
        w: l.w,
        h: DETAIL_H,
    }
}

pub fn toggle_rect(win: ClipRect) -> ClipRect {
    ClipRect {
        x: win.x + win.w - 14 - 118,
        y: win.y + win.h - 42,
        w: 118,
        h: 32,
    }
}

pub fn refresh_rect(win: ClipRect) -> ClipRect {
    ClipRect {
        x: win.x + 14,
        y: win.y + win.h - 42,
        w: 96,
        h: 32,
    }
}

/// Draw the Device Manager client area (title bar is caller chrome).
pub fn draw_device_manager<S: PixelSink>(
    sink: &mut S,
    win: ClipRect,
    state: &DeviceMgrState,
    pal: &RfPalette,
    clip: &ClipRect,
) {
    if win.is_empty() {
        return;
    }
    let face12 = ntfont::FontFace::new(ntfont::Weight::Regular, 12);
    let face12s = ntfont::FontFace::new(ntfont::Weight::Semibold, 12);
    let face13 = ntfont::FontFace::new(ntfont::Weight::Regular, 13);
    let face13s = ntfont::FontFace::new(ntfont::Weight::Semibold, 13);
    let l = list_rect(win);
    let name_x = l.x + 10;
    let class_x = l.x + l.w - 330;
    let status_x = l.x + l.w - 140;
    for (x, label) in [(name_x, "Device"), (class_x, "Class"), (status_x, "Status")] {
        draw_text_aa_clipped(sink, x, l.y + 2, label, pal.text_tertiary, face12, clip);
    }
    fill_rounded_rect_blend(
        sink,
        ClipRect {
            x: l.x + 4,
            y: l.y + 23,
            w: (l.w - 8).max(0),
            h: 1,
        },
        0,
        0x00FF_FFFF,
        pal.divider_alpha as u32,
        clip,
    );
    let sel = state.selected_index();
    let vis = visible_rows(win);
    for vr in 0..vis {
        let idx = state.scroll + vr;
        if idx >= state.count {
            break;
        }
        let dev = &state.devices[idx];
        let rr = row_rect(win, vr);
        if Some(idx) == sel {
            fill_rounded_rect_blend(sink, rr, 7, pal.accent, 40, clip);
        }
        let mut bdfbuf = [0u8; 8];
        let bn = fmt_bdf(dev.bdf, &mut bdfbuf);
        let bdf_s = core::str::from_utf8(&bdfbuf[..bn]).unwrap_or("");
        let name = dev.display_name();
        draw_text_vcenter(sink, name_x + 52, rr, name, pal.text, face13, clip);
        draw_text_vcenter(sink, name_x, rr, bdf_s, pal.text_tertiary, face12, clip);
        draw_text_vcenter(
            sink,
            class_x,
            rr,
            class_name(dev.class),
            pal.text_secondary,
            face12,
            clip,
        );
        let (stext, scol) = match dev.status() {
            "OK" => ("OK", pal.ok_green),
            "Disabled" => ("Disabled", pal.danger),
            _ => ("No driver", 0x00FF_C24D),
        };
        draw_text_vcenter(sink, status_x, rr, stext, scol, face12s, clip);
    }
    if state.count == 0 {
        draw_text_aa_clipped(
            sink,
            name_x,
            l.y + 34,
            "No PCI devices found (no MCFG aperture)",
            pal.text_tertiary,
            face12,
            clip,
        );
    }
    // Detail pane.
    let d = detail_rect(win);
    fill_rounded_rect_blend(sink, d, 10, 0x00FF_FFFF, 8, clip);
    stroke_rounded_rect_blend(sink, d, 10, 0x00FF_FFFF, pal.border_alpha as u32, clip);
    match state.selected() {
        Some(dev) => {
            let mut line = [0u8; 96];
            let mut n = 0usize;
            let mut put = |s: &[u8], line: &mut [u8], n: &mut usize| {
                for &b in s {
                    if *n < line.len() {
                        line[*n] = b;
                        *n += 1;
                    }
                }
            };
            put(dev.display_name().as_bytes(), &mut line, &mut n);
            put(b"  |  ", &mut line, &mut n);
            let mut tmp = [0u8; 8];
            let bn = fmt_bdf(dev.bdf, &mut tmp);
            put(&tmp[..bn], &mut line, &mut n);
            put(b"  |  Vendor ", &mut line, &mut n);
            let mut h4 = [0u8; 4];
            let hn = fmt_hex4(dev.vendor_id, &mut h4);
            put(&h4[..hn], &mut line, &mut n);
            put(b" Device ", &mut line, &mut n);
            let hn = fmt_hex4(dev.device_id, &mut h4);
            put(&h4[..hn], &mut line, &mut n);
            if let Ok(s) = core::str::from_utf8(&line[..n]) {
                draw_text_ellipsis(
                    sink,
                    d.x + 12,
                    d.y + 10,
                    (d.w - 24).max(0),
                    s,
                    pal.text,
                    face13,
                    clip,
                );
            }
            let mut line2 = [0u8; 64];
            let mut n2 = 0usize;
            put(b"Class ", &mut line2, &mut n2);
            put(class_name(dev.class).as_bytes(), &mut line2, &mut n2);
            put(b"  |  Status ", &mut line2, &mut n2);
            put(dev.status().as_bytes(), &mut line2, &mut n2);
            if let Ok(s) = core::str::from_utf8(&line2[..n2]) {
                draw_text_aa_clipped(sink, d.x + 12, d.y + 34, s, pal.text_tertiary, face12, clip);
            }
            let drv = driver_name(dev.vendor_id, dev.device_id).unwrap_or("none (generic)");
            let mut line3 = [0u8; 48];
            let mut n3 = 0usize;
            put(b"Driver: ", &mut line3, &mut n3);
            put(drv.as_bytes(), &mut line3, &mut n3);
            if let Ok(s) = core::str::from_utf8(&line3[..n3]) {
                draw_text_aa_clipped(sink, d.x + 12, d.y + 54, s, pal.text_tertiary, face12, clip);
            }
        }
        None => {
            draw_text_aa_clipped(
                sink,
                d.x + 12,
                d.y + 12,
                "Select a device to see details",
                pal.text_tertiary,
                face12,
                clip,
            );
        }
    }
    // Footer: Refresh (left) + Disable/Enable toggle (right).
    let rb = refresh_rect(win);
    fill_rounded_rect_blend(sink, rb, 8, 0x00FF_FFFF, 14, clip);
    draw_text_vcenter(sink, rb.x + 18, rb, "Refresh", pal.text, face13s, clip);
    let tb = toggle_rect(win);
    let (label, active) = match state.toggle_action() {
        Some((_, true)) => ("Disable", true),
        Some((_, false)) => ("Enable", true),
        None => ("Disable", false),
    };
    if active {
        fill_rounded_rect_blend(sink, tb, 8, pal.ferry_orange, 255, clip);
        draw_text_vcenter(sink, tb.x + 24, tb, label, 0x0016_0B02, face13s, clip);
    } else {
        fill_rounded_rect_blend(sink, tb, 8, 0x00FF_FFFF, 14, clip);
        draw_text_vcenter(sink, tb.x + 24, tb, label, pal.text_tertiary, face13s, clip);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn dev(bdf: u32, vendor: u16, device: u16, class: u8, disabled: bool) -> DmDeviceInfo {
        DmDeviceInfo {
            bdf,
            vendor_id: vendor,
            device_id: device,
            class,
            subclass: 0,
            disabled,
        }
    }

    #[test]
    fn class_and_driver_mapping() {
        assert_eq!(class_name(0x01), "Mass storage");
        assert_eq!(class_name(0x02), "Network");
        assert_eq!(class_name(0x03), "Display");
        assert_eq!(class_name(0x06), "Bridge");
        assert_eq!(class_name(0x99), "Other");
        assert_eq!(driver_name(0x1AF4, 0x1042), Some("VirtIO Block"));
        assert_eq!(driver_name(0x1AF4, 0x1041), Some("VirtIO Net"));
        assert_eq!(driver_name(0x1AF4, 0x1000), Some("VirtIO Net"));
        assert_eq!(driver_name(0x1234, 0x5678), None);
        let mut b = [0u8; 8];
        let n = fmt_bdf(0x00031F02, &mut b);
        assert_eq!(&b[..n], b"03:1F.2");
        let n = fmt_bdf(0, &mut b);
        assert_eq!(&b[..n], b"00:00.0");
    }

    #[test]
    fn status_and_toggle_resolution() {
        let mut st = DeviceMgrState::new();
        st.set_devices(&[
            dev(0x00000500, 0x1AF4, 0x1042, 0x01, false),
            dev(0x00000300, 0x8086, 0x100E, 0x02, false),
            dev(0x00000A00, 0x1234, 0x5678, 0x03, true),
        ]);
        assert_eq!(st.devices()[0].status(), "OK");
        assert_eq!(st.devices()[0].display_name(), "VirtIO Block");
        assert_eq!(st.devices()[1].status(), "OK");
        assert_eq!(st.devices()[2].status(), "Disabled");
        assert_eq!(st.devices()[2].display_name(), "Display");
        // Default selection = first row; toggle disables it.
        assert_eq!(st.toggle_action(), Some((0x00000500, true)));
        st.select(2);
        assert_eq!(st.toggle_action(), Some((0x00000A00, false)));
        assert!(st.move_selection(1) == false); // clamped at last
        assert!(st.move_selection(-5));
        assert_eq!(st.selected_index(), Some(0));
        // Selection follows BDF across refresh; drops when gone.
        st.set_devices(&[dev(0x00000500, 0x1AF4, 0x1042, 0x01, false)]);
        assert_eq!(st.selected().map(|d| d.bdf), Some(0x00000500));
        st.set_devices(&[]);
        assert!(st.selected().is_none());
        assert_eq!(st.toggle_action(), None);
    }

    #[test]
    fn geometry_inside_window() {
        let win = ClipRect {
            x: 100,
            y: 50,
            w: 720,
            h: 520,
        };
        let l = list_rect(win);
        assert!(l.x >= win.x && l.x + l.w <= win.x + win.w);
        assert!(visible_rows(win) >= 8);
        assert_eq!(row_rect(win, 1).y - row_rect(win, 0).y, ROW_H);
        let d = detail_rect(win);
        assert!(d.y + d.h <= win.y + win.h);
        let tb = toggle_rect(win);
        assert_eq!(tb.x + tb.w, win.x + win.w - 14);
        assert!(tb.y + tb.h <= win.y + win.h);
        let rb = refresh_rect(win);
        assert!(rb.x >= win.x && rb.x < tb.x);
    }

    #[test]
    fn renders_device_list() {
        use crate::fb::{FramebufferInfo, GopSink};
        use crate::rf_theme::RfPalette;
        let (w, h) = (720usize, 520usize);
        let info = FramebufferInfo::new(0x1000, w as u32, h as u32, (w * 4) as u32, 32, 1).unwrap();
        let mut mem = std::vec![0u8; w * h * 4];
        for px in mem.chunks_exact_mut(4) {
            px.copy_from_slice(&0x000C0C0Du32.to_le_bytes());
        }
        let pal = RfPalette::obsidian(0, 2);
        let win = ClipRect {
            x: 0,
            y: 0,
            w: w as i32,
            h: h as i32,
        };
        let full = ClipRect::full(w as u32, h as u32);
        let mut st = DeviceMgrState::new();
        st.set_devices(&[
            dev(0x00000500, 0x1AF4, 0x1042, 0x01, false),
            dev(0x00000300, 0x8086, 0x24D5, 0x06, false),
            dev(0x00000A00, 0x1234, 0x5678, 0x03, true),
        ]);
        {
            let mut sink = GopSink::new(info, &mut mem).unwrap();
            draw_device_manager(&mut sink, win, &st, &pal, &full);
        }
        let any_orange = mem.chunks_exact(4).any(|p| {
            let c = u32::from_le_bytes(p.try_into().unwrap());
            (c >> 16 & 0xFF) > 200 && (c >> 8 & 0xFF) < 160 && (c & 0xFF) < 90
        });
        assert!(any_orange, "orange toggle button pixels present");
        if let Ok(dir) = std::env::var("RF_RENDER_DIR") {
            let dir = std::path::Path::new(&dir);
            let _ = std::fs::create_dir_all(dir);
            let mut rgb = std::vec::Vec::with_capacity(w * h * 3);
            for px in mem.chunks_exact(4) {
                rgb.push(px[2]);
                rgb.push(px[1]);
                rgb.push(px[0]);
            }
            let mut ppm = std::format!("P6\n{} {}\n255\n", w, h).into_bytes();
            ppm.extend_from_slice(&rgb);
            let _ = std::fs::write(dir.join("scene7_device_manager.ppm"), ppm);
        }
    }
}
