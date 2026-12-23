//! Multi-surface DWM-style kernel compositor & shared ABI structs (Stage 2 M3).
//!
//! Pure `#![no_std]` logic so it is fully host-tested in `win32k`.
//! Kernel binds physical shared-memory frames to each [`SurfaceSlot`] and
//! calls [`SurfaceCompositor::composite_rect`] to alpha-blend all visible
//! ring-3 surfaces in z-order onto the RAM backbuffer.

use core::mem::{align_of, offset_of, size_of};

/// Maximum concurrent ring-3 compositor surfaces.
pub const MAX_SURFACES: usize = 8;
/// Per-surface input event ring capacity.
pub const INPUT_QUEUE_CAP: usize = 64;
/// Base handle value for compositor surfaces (`0x8000 + slot * 16`).
pub const SURFACE_HANDLE_BASE: u64 = 0x8000;

/// Returned by `NtGdiCreateSurface` / `NtGdiMoveResizeSurface` (SSDT 65/68).
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct NtosSurfaceInfo {
    pub handle: u64,
    pub user_va: u64,
    pub stride: u32,
    pub width: u32,
    pub height: u32,
    pub flags: u32,
}

const _: () = assert!(size_of::<NtosSurfaceInfo>() == 32);
const _: () = assert!(align_of::<NtosSurfaceInfo>() == 8);
const _: () = assert!(offset_of!(NtosSurfaceInfo, user_va) == 8);
const _: () = assert!(offset_of!(NtosSurfaceInfo, stride) == 16);

/// Input event kinds for `NtosInputEvent.kind`.
pub mod input_kind {
    pub const NONE: u32 = 0;
    pub const MOUSE_MOVE: u32 = 1;
    pub const MOUSE_DOWN: u32 = 2;
    pub const MOUSE_UP: u32 = 3;
    pub const MOUSE_WHEEL: u32 = 4;
    pub const KEY_DOWN: u32 = 5;
    pub const KEY_UP: u32 = 6;
    pub const FOCUS: u32 = 7;
    pub const BLUR: u32 = 8;
    pub const CLOSE: u32 = 9;
    pub const HOTKEY: u32 = 10;
}

/// Modifier bitmask for `NtosInputEvent.modifiers`.
pub mod input_mod {
    pub const SHIFT: u32 = 1 << 0;
    pub const CTRL: u32 = 1 << 1;
    pub const ALT: u32 = 1 << 2;
    pub const SUPER: u32 = 1 << 3;
}

/// Shared 32-byte input event delivered via `NtGdiPollInputEvent` (SSDT 70).
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct NtosInputEvent {
    pub kind: u32,
    pub x: i32,
    pub y: i32,
    pub code: u32,
    pub modifiers: u32,
    pub char_u32: u32,
    pub wheel_delta: i32,
    pub timestamp_us: u32,
}

const _: () = assert!(size_of::<NtosInputEvent>() == 32);
const _: () = assert!(align_of::<NtosInputEvent>() == 4);

/// Exact Windows x64 `SYSTEM_PROCESS_INFORMATION` header (256 bytes,
/// matching `winternl.h` and `.ref/hypertask/src/win/sysproc.rs::ProcessEntry`).
#[repr(C)]
#[derive(Clone, Copy, Debug)]
pub struct SystemProcessInfoHeader {
    pub next_entry_offset: u32,
    pub number_of_threads: u32,
    pub working_set_private_size: i64,
    pub hard_fault_count: u32,
    pub number_of_threads_high_watermark: u32,
    pub cycle_time: u64,
    pub create_time: i64,
    pub user_time: i64,
    pub kernel_time: i64,
    pub image_name_length: u16,
    pub image_name_max_length: u16,
    pub _image_name_pad: u32,
    pub image_name_buffer: u64,
    pub base_priority: i32,
    pub _prio_pad: u32,
    pub unique_process_id: u64,
    pub inherited_from_unique_process_id: u64,
    pub handle_count: u32,
    pub session_id: u32,
    pub unique_process_key: u64,
    pub peak_virtual_size: u64,
    pub virtual_size: u64,
    pub page_fault_count: u32,
    pub _pf_pad: u32,
    pub peak_working_set_size: u64,
    pub working_set_size: u64,
    pub quota_peak_paged_pool_usage: u64,
    pub quota_paged_pool_usage: u64,
    pub quota_peak_non_paged_pool_usage: u64,
    pub quota_non_paged_pool_usage: u64,
    pub pagefile_usage: u64,
    pub peak_pagefile_usage: u64,
    pub private_page_count: u64,
    pub read_operation_count: i64,
    pub write_operation_count: i64,
    pub other_operation_count: i64,
    pub read_transfer_count: i64,
    pub write_transfer_count: i64,
    pub other_transfer_count: i64,
}

impl SystemProcessInfoHeader {
    pub const fn zeroed() -> Self {
        Self {
            next_entry_offset: 0,
            number_of_threads: 0,
            working_set_private_size: 0,
            hard_fault_count: 0,
            number_of_threads_high_watermark: 0,
            cycle_time: 0,
            create_time: 0,
            user_time: 0,
            kernel_time: 0,
            image_name_length: 0,
            image_name_max_length: 0,
            _image_name_pad: 0,
            image_name_buffer: 0,
            base_priority: 8,
            _prio_pad: 0,
            unique_process_id: 0,
            inherited_from_unique_process_id: 0,
            handle_count: 0,
            session_id: 1,
            unique_process_key: 0,
            peak_virtual_size: 0,
            virtual_size: 0,
            page_fault_count: 0,
            _pf_pad: 0,
            peak_working_set_size: 0,
            working_set_size: 0,
            quota_peak_paged_pool_usage: 0,
            quota_paged_pool_usage: 0,
            quota_peak_non_paged_pool_usage: 0,
            quota_non_paged_pool_usage: 0,
            pagefile_usage: 0,
            peak_pagefile_usage: 0,
            private_page_count: 0,
            read_operation_count: 0,
            write_operation_count: 0,
            other_operation_count: 0,
            read_transfer_count: 0,
            write_transfer_count: 0,
            other_transfer_count: 0,
        }
    }

    pub fn as_bytes(&self) -> &[u8; 256] {
        // SAFETY: repr(C) plain-data struct with explicit padding fields; 256 B asserted below.
        unsafe { &*(self as *const Self as *const [u8; 256]) }
    }
}

const _: () = assert!(size_of::<SystemProcessInfoHeader>() == 256);
const _: () = assert!(align_of::<SystemProcessInfoHeader>() == 8);
const _: () = assert!(offset_of!(SystemProcessInfoHeader, working_set_private_size) == 8);
const _: () = assert!(offset_of!(SystemProcessInfoHeader, create_time) == 32);
const _: () = assert!(offset_of!(SystemProcessInfoHeader, user_time) == 40);
const _: () = assert!(offset_of!(SystemProcessInfoHeader, kernel_time) == 48);
const _: () = assert!(offset_of!(SystemProcessInfoHeader, image_name_length) == 56);
const _: () = assert!(offset_of!(SystemProcessInfoHeader, image_name_buffer) == 64);
const _: () = assert!(offset_of!(SystemProcessInfoHeader, unique_process_id) == 80);
const _: () = assert!(offset_of!(SystemProcessInfoHeader, inherited_from_unique_process_id) == 88);
const _: () = assert!(offset_of!(SystemProcessInfoHeader, handle_count) == 96);
const _: () = assert!(offset_of!(SystemProcessInfoHeader, working_set_size) == 144);
const _: () = assert!(offset_of!(SystemProcessInfoHeader, pagefile_usage) == 184);
const _: () = assert!(offset_of!(SystemProcessInfoHeader, private_page_count) == 200);

/// Windows x64 `SYSTEM_BASIC_INFORMATION` (64 bytes, class 0).
#[repr(C)]
#[derive(Clone, Copy, Debug, Default)]
pub struct SystemBasicInfo {
    pub reserved: u32,
    pub timer_resolution: u32,
    pub page_size: u32,
    pub number_of_physical_pages: u32,
    pub lowest_physical_page_number: u32,
    pub highest_physical_page_number: u32,
    pub allocation_granularity: u32,
    pub _pad0: u32,
    pub minimum_user_mode_address: u64,
    pub maximum_user_mode_address: u64,
    pub active_processors_affinity_mask: u64,
    pub number_of_processors: u8,
    pub _pad1: [u8; 7],
}

const _: () = assert!(size_of::<SystemBasicInfo>() == 64);

/// Per-surface input event ring buffer.
#[derive(Clone, Copy)]
pub struct InputQueue {
    events: [NtosInputEvent; INPUT_QUEUE_CAP],
    head: usize,
    tail: usize,
    count: usize,
}

impl InputQueue {
    pub const fn new() -> Self {
        Self {
            events: [NtosInputEvent {
                kind: 0,
                x: 0,
                y: 0,
                code: 0,
                modifiers: 0,
                char_u32: 0,
                wheel_delta: 0,
                timestamp_us: 0,
            }; INPUT_QUEUE_CAP],
            head: 0,
            tail: 0,
            count: 0,
        }
    }

    pub fn push(&mut self, ev: NtosInputEvent) {
        // Coalesce consecutive MOUSE_MOVE events in place so rapid sweeps
        // never flood the queue or starve clicks/keys/scroll.
        if ev.kind == input_kind::MOUSE_MOVE && self.count > 0 {
            let last = (self.tail + INPUT_QUEUE_CAP - 1) % INPUT_QUEUE_CAP;
            if self.events[last].kind == input_kind::MOUSE_MOVE {
                self.events[last] = ev;
                return;
            }
        }
        if self.count == INPUT_QUEUE_CAP {
            // Drop oldest to keep fresh input responsive.
            self.head = (self.head + 1) % INPUT_QUEUE_CAP;
            self.count -= 1;
        }
        self.events[self.tail] = ev;
        self.tail = (self.tail + 1) % INPUT_QUEUE_CAP;
        self.count += 1;
    }

    pub fn pop(&mut self) -> Option<NtosInputEvent> {
        if self.count == 0 {
            return None;
        }
        let ev = self.events[self.head];
        self.head = (self.head + 1) % INPUT_QUEUE_CAP;
        self.count -= 1;
        Some(ev)
    }

    pub fn is_empty(&self) -> bool {
        self.count == 0
    }
}

/// Metadata for one shared-memory ring-3 compositor surface.
#[derive(Clone, Copy)]
pub struct SurfaceMeta {
    pub active: bool,
    pub visible: bool,
    pub owner_pid: u32,
    pub x: i32,
    pub y: i32,
    pub width: u32,
    pub height: u32,
    pub stride: u32,
    pub flags: u32,
    pub z_order: u32,
    pub user_va: u64,
    pub phys_base: u64,
    pub page_count: u64,
    pub queue: InputQueue,
}

impl SurfaceMeta {
    pub const fn empty() -> Self {
        Self {
            active: false,
            visible: false,
            owner_pid: 0,
            x: 0,
            y: 0,
            width: 0,
            height: 0,
            stride: 0,
            flags: 0,
            z_order: 0,
            user_va: 0,
            phys_base: 0,
            page_count: 0,
            queue: InputQueue::new(),
        }
    }
}

/// Pure multi-surface z-order, focus, and alpha-blending compositor manager.
pub struct SurfaceCompositor {
    pub slots: [SurfaceMeta; MAX_SURFACES],
    pub focused: Option<usize>,
    next_z: u32,
}

impl SurfaceCompositor {
    pub const fn new() -> Self {
        Self {
            slots: [SurfaceMeta::empty(); MAX_SURFACES],
            focused: None,
            next_z: 1,
        }
    }

    pub fn handle_to_slot(handle: u64) -> Option<usize> {
        if handle < SURFACE_HANDLE_BASE {
            return None;
        }
        let diff = handle - SURFACE_HANDLE_BASE;
        if diff % 16 != 0 {
            return None;
        }
        let idx = (diff / 16) as usize;
        if idx < MAX_SURFACES {
            Some(idx)
        } else {
            None
        }
    }

    pub fn slot_to_handle(slot: usize) -> u64 {
        SURFACE_HANDLE_BASE + (slot as u64) * 16
    }

    pub fn alloc_slot(&mut self) -> Option<usize> {
        for i in 0..MAX_SURFACES {
            if !self.slots[i].active {
                self.slots[i] = SurfaceMeta::empty();
                self.slots[i].active = true;
                self.slots[i].visible = true;
                self.slots[i].z_order = self.next_z;
                self.next_z = self.next_z.wrapping_add(1).max(1);
                self.focused = Some(i);
                return Some(i);
            }
        }
        None
    }

    pub fn raise_to_top(&mut self, slot: usize) {
        if slot >= MAX_SURFACES || !self.slots[slot].active {
            return;
        }
        if let Some(prev) = self.focused {
            if prev != slot && self.slots[prev].active {
                self.slots[prev].queue.push(NtosInputEvent {
                    kind: input_kind::BLUR,
                    ..NtosInputEvent::default()
                });
            }
        }
        self.slots[slot].z_order = self.next_z;
        self.next_z = self.next_z.wrapping_add(1).max(1);
        self.focused = Some(slot);
        self.slots[slot].queue.push(NtosInputEvent {
            kind: input_kind::FOCUS,
            ..NtosInputEvent::default()
        });
    }

    /// Topmost visible active surface containing screen point `(mx, my)`.
    pub fn hit_test(&self, mx: i32, my: i32) -> Option<usize> {
        let mut best: Option<(usize, u32)> = None;
        for i in 0..MAX_SURFACES {
            let s = &self.slots[i];
            if !s.active || !s.visible {
                continue;
            }
            if mx >= s.x
                && my >= s.y
                && mx < s.x.saturating_add(s.width as i32)
                && my < s.y.saturating_add(s.height as i32)
            {
                if best.map_or(true, |(_, z)| s.z_order > z) {
                    best = Some((i, s.z_order));
                }
            }
        }
        best.map(|(i, _)| i)
    }

    /// Indices of visible active surfaces sorted back-to-front by `z_order`.
    pub fn z_sorted(&self, out: &mut [usize; MAX_SURFACES]) -> usize {
        let mut n = 0usize;
        for i in 0..MAX_SURFACES {
            if self.slots[i].active && self.slots[i].visible {
                out[n] = i;
                n += 1;
            }
        }
        // Insertion sort (MAX_SURFACES <= 8).
        for i in 1..n {
            let key = out[i];
            let kz = self.slots[key].z_order;
            let mut j = i;
            while j > 0 && self.slots[out[j - 1]].z_order > kz {
                out[j] = out[j - 1];
                j -= 1;
            }
            out[j] = key;
        }
        n
    }

    /// Route a screen-space mouse event to the topmost surface under `(mx, my)`.
    /// Mouse-down also raises and focuses the hit surface. Returns the target slot.
    pub fn route_mouse(
        &mut self,
        kind: u32,
        mx: i32,
        my: i32,
        button_or_wheel: u32,
        modifiers: u32,
        ts_us: u32,
    ) -> Option<usize> {
        let hit = self.hit_test(mx, my)?;
        if kind == input_kind::MOUSE_DOWN && self.focused != Some(hit) {
            self.raise_to_top(hit);
        }
        let s = &mut self.slots[hit];
        s.queue.push(NtosInputEvent {
            kind,
            x: mx - s.x,
            y: my - s.y,
            code: button_or_wheel,
            modifiers,
            char_u32: 0,
            wheel_delta: if kind == input_kind::MOUSE_WHEEL {
                button_or_wheel as i32
            } else {
                0
            },
            timestamp_us: ts_us,
        });
        Some(hit)
    }

    /// Route a keyboard event to the currently focused surface.
    pub fn route_key(
        &mut self,
        kind: u32,
        vk: u32,
        modifiers: u32,
        ch: u32,
        ts_us: u32,
    ) -> Option<usize> {
        let slot = self.focused?;
        if !self.slots[slot].active {
            return None;
        }
        self.slots[slot].queue.push(NtosInputEvent {
            kind,
            x: 0,
            y: 0,
            code: vk,
            modifiers,
            char_u32: ch,
            wheel_delta: 0,
            timestamp_us: ts_us,
        });
        Some(slot)
    }
}

/// Premultiplied BGRA8888 (little-endian `0xAARRGGBB` word) composite of one
/// surface onto a `0x00RRGGBB` backbuffer clipped to `(clip_x, clip_y, clip_w, clip_h)`.
pub fn blend_surface_onto_backbuffer(
    dst: &mut [u32],
    dst_w: usize,
    dst_h: usize,
    src_bgra: &[u32],
    surf_x: i32,
    surf_y: i32,
    surf_w: usize,
    surf_h: usize,
    clip_x: i32,
    clip_y: i32,
    clip_w: i32,
    clip_h: i32,
) {
    let x0 = surf_x.max(clip_x).max(0);
    let y0 = surf_y.max(clip_y).max(0);
    let x1 = (surf_x + surf_w as i32)
        .min(clip_x + clip_w)
        .min(dst_w as i32);
    let y1 = (surf_y + surf_h as i32)
        .min(clip_y + clip_h)
        .min(dst_h as i32);
    if x0 >= x1 || y0 >= y1 {
        return;
    }
    for py in y0..y1 {
        let sy = (py - surf_y) as usize;
        let dy = py as usize * dst_w;
        let srow = sy * surf_w;
        for px in x0..x1 {
            let sx = (px - surf_x) as usize;
            let spx = src_bgra[srow + sx];
            let a = spx >> 24;
            if a == 0 {
                continue;
            }
            let didx = dy + px as usize;
            if a == 255 {
                dst[didx] = spx & 0x00FF_FFFF;
            } else {
                let inv = 255 - a;
                let dpx = dst[didx];
                let sr = (spx >> 16) & 0xFF;
                let sg = (spx >> 8) & 0xFF;
                let sb = spx & 0xFF;
                let dr = (dpx >> 16) & 0xFF;
                let dg = (dpx >> 8) & 0xFF;
                let db = dpx & 0xFF;
                let or = (sr + ((dr * inv + 127) / 255)).min(255);
                let og = (sg + ((dg * inv + 127) / 255)).min(255);
                let ob = (sb + ((db * inv + 127) / 255)).min(255);
                dst[didx] = (or << 16) | (og << 8) | ob;
            }
        }
    }
}

/// Copy a clipped sub-rectangle `(x, y, w, h)` from a `0x00RRGGBB` backbuffer
/// into a caller BGRA8888 slice (with alpha = `0xFF`). Returns bytes written.
pub fn capture_backbuffer_region(
    src: &[u32],
    src_w: usize,
    src_h: usize,
    x: i32,
    y: i32,
    w: u32,
    h: u32,
    dst_bytes: &mut [u8],
) -> usize {
    let w = w as usize;
    let h = h as usize;
    let need = w.saturating_mul(h).saturating_mul(4);
    if w == 0 || h == 0 || dst_bytes.len() < need {
        return 0;
    }
    for row in 0..h {
        let sy = y + row as i32;
        let dbase = row * w * 4;
        if sy < 0 || sy as usize >= src_h {
            for col in 0..w {
                let o = dbase + col * 4;
                dst_bytes[o..o + 4].copy_from_slice(&[0, 0, 0, 0xFF]);
            }
            continue;
        }
        let srow = sy as usize * src_w;
        for col in 0..w {
            let sx = x + col as i32;
            let px = if sx >= 0 && (sx as usize) < src_w {
                src[srow + sx as usize] | 0xFF00_0000
            } else {
                0xFF00_0000
            };
            let o = dbase + col * 4;
            dst_bytes[o..o + 4].copy_from_slice(&px.to_le_bytes());
        }
    }
    need
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn z_order_and_hit_test_focus() {
        let mut comp = SurfaceCompositor::new();
        let a = comp.alloc_slot().unwrap();
        comp.slots[a].x = 100;
        comp.slots[a].y = 100;
        comp.slots[a].width = 400;
        comp.slots[a].height = 300;

        let b = comp.alloc_slot().unwrap();
        comp.slots[b].x = 200;
        comp.slots[b].y = 150;
        comp.slots[b].width = 400;
        comp.slots[b].height = 300;

        // Overlap hits B (higher z).
        assert_eq!(comp.hit_test(250, 200), Some(b));
        // Clicking A raises A above B.
        assert_eq!(comp.route_mouse(input_kind::MOUSE_DOWN, 120, 120, 1, 0, 10), Some(a));
        assert_eq!(comp.hit_test(250, 200), Some(a));
        assert_eq!(comp.focused, Some(a));
        let mut order = [0usize; MAX_SURFACES];
        assert_eq!(comp.z_sorted(&mut order), 2);
        assert_eq!(&order[..2], &[b, a]);
    }

    #[test]
    fn blend_and_capture_roundtrip() {
        let mut bb = [0x0010_2030u32; 16 * 16];
        let surf = [0xFFAA_BBCCu32; 4 * 4];
        blend_surface_onto_backbuffer(&mut bb, 16, 16, &surf, 2, 2, 4, 4, 0, 0, 16, 16);
        assert_eq!(bb[2 * 16 + 2], 0x00AA_BBCC);
        assert_eq!(bb[0], 0x0010_2030);
        let mut cap = [0u8; 4 * 4 * 4];
        let n = capture_backbuffer_region(&bb, 16, 16, 2, 2, 4, 4, &mut cap);
        assert_eq!(n, 64);
        assert_eq!(u32::from_le_bytes([cap[0], cap[1], cap[2], cap[3]]), 0xFFAA_BBCC);
    }
}
