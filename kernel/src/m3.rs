//! Stage 2 M3-Core kernel services:
//! - Calibrated RDTSC high-resolution monotonic clock (1 µs QPC / 1 ms tick)
//! - Multi-process table with real per-process CPU/RAM/CreateTime accounting
//! - Windows x64 `NtQuerySystemInformation` (classes 0, 2, 5) formatter
//! - Multi-surface DWM-style kernel compositor state + screen capture

use core::sync::atomic::{AtomicU64, Ordering};
use win32k::surface::{
    blend_surface_onto_backbuffer, capture_backbuffer_region, SurfaceCompositor, SystemBasicInfo,
    SystemProcessInfoHeader, MAX_SURFACES,
};

// ---------------------------------------------------------------------------
// High-resolution monotonic clock (RDTSC calibrated against 100 Hz LAPIC)
// ---------------------------------------------------------------------------

static TSC_BOOT: AtomicU64 = AtomicU64::new(0);
/// TSC cycles per millisecond (default 1 GHz = 1_000_000 cycles/ms until calibrated).
static TSC_PER_MS: AtomicU64 = AtomicU64::new(1_000_000);
static LAST_QPC_US: AtomicU64 = AtomicU64::new(1);

#[inline(always)]
pub fn read_tsc() -> u64 {
    // SAFETY: rdtsc is unprivileged and always available on x86_64.
    unsafe { core::arch::x86_64::_rdtsc() }
}

/// Calibrate TSC against the 100 Hz (10 ms/tick) LAPIC timer.
/// Call once during boot after interrupts are enabled.
pub fn calibrate_tsc(tick_fn: fn() -> u64) {
    let t0 = tick_fn();
    // Wait for a fresh tick edge (bounded so headless/early calls never hang).
    let mut spins = 0u32;
    while tick_fn() == t0 && spins < 20_000_000 {
        core::hint::spin_loop();
        spins += 1;
    }
    let start_tick = tick_fn();
    let tsc_start = read_tsc();
    TSC_BOOT.store(tsc_start, Ordering::Release);

    // Measure across 2 ticks (20 ms).
    spins = 0;
    while tick_fn() < start_tick + 2 && spins < 40_000_000 {
        core::hint::spin_loop();
        spins += 1;
    }
    let elapsed_ticks = tick_fn().saturating_sub(start_tick);
    let tsc_delta = read_tsc().saturating_sub(tsc_start);
    if elapsed_ticks >= 1 && tsc_delta >= 10_000 {
        let per_ms = (tsc_delta / (elapsed_ticks * 10)).clamp(10_000, 10_000_000);
        TSC_PER_MS.store(per_ms, Ordering::Release);
    }
}

/// Monotonic microsecond timestamp (QPC frequency = 1_000_000 Hz).
pub fn qpc_microseconds() -> u64 {
    let boot = TSC_BOOT.load(Ordering::Relaxed);
    let now = read_tsc();
    let delta = now.saturating_sub(boot);
    let per_ms = TSC_PER_MS.load(Ordering::Relaxed).max(1);
    let us = ((delta as u128).saturating_mul(1000) / (per_ms as u128)) as u64;
    let prev = LAST_QPC_US.fetch_max(us, Ordering::Relaxed);
    us.max(prev)
}

/// Monotonic millisecond timestamp (1 ms resolution).
pub fn tick_count_ms_hires(tick_count: u64) -> u64 {
    let from_tsc = qpc_microseconds() / 1000;
    let from_lapic = tick_count.saturating_mul(10);
    from_tsc.max(from_lapic)
}

pub fn tsc_per_ms() -> u64 {
    TSC_PER_MS.load(Ordering::Relaxed)
}

// ---------------------------------------------------------------------------
// Multi-process table & real per-process CPU/memory accounting
// ---------------------------------------------------------------------------

pub const MAX_PROCS: usize = 8;
pub const PROC_HANDLE_BASE: u64 = 0x7000;
pub const PID_BASE: u32 = 100;

#[derive(Clone, Copy)]
pub struct ProcEntry {
    pub active: bool,
    pub exited: bool,
    pub pid: u32,
    pub parent_pid: u32,
    pub main_tid: u32,
    pub name: [u8; 64],
    pub name_len: usize,
    pub cr3: u64,
    pub peb_va: u64,
    pub create_time_ft: u64,
    pub user_ticks: u64,
    pub kernel_ticks: u64,
    pub private_pages: u64,
    pub working_set_pages: u64,
    pub page_faults: u32,
    pub priority_class: u32,
    pub thread_count: u32,
    pub handle_count: u32,
    pub exit_code: u32,
}

impl ProcEntry {
    pub const fn empty() -> Self {
        Self {
            active: false,
            exited: false,
            pid: 0,
            parent_pid: 4,
            main_tid: 0,
            name: [0; 64],
            name_len: 0,
            cr3: 0,
            peb_va: 0,
            create_time_ft: 0,
            user_ticks: 0,
            kernel_ticks: 0,
            private_pages: 0,
            working_set_pages: 0,
            page_faults: 0,
            priority_class: 0x20, // NORMAL_PRIORITY_CLASS
            thread_count: 1,
            handle_count: 4,
            exit_code: 259, // STILL_ACTIVE
        }
    }

    pub fn name_str(&self) -> &str {
        core::str::from_utf8(&self.name[..self.name_len]).unwrap_or("unknown.exe")
    }
}

pub static mut PROCESS_TABLE: [ProcEntry; MAX_PROCS] = [ProcEntry::empty(); MAX_PROCS];
pub static IDLE_TICKS: AtomicU64 = AtomicU64::new(0);
pub static SYSTEM_TICKS: AtomicU64 = AtomicU64::new(0);
static NEXT_PID_SEQ: AtomicU64 = AtomicU64::new(0);
pub static ACTIVE_PID: AtomicU64 = AtomicU64::new(4);

pub fn proc_handle_to_slot(handle: u64) -> Option<usize> {
    if handle < PROC_HANDLE_BASE {
        return None;
    }
    let diff = handle - PROC_HANDLE_BASE;
    if diff % 16 != 0 {
        return None;
    }
    let idx = (diff / 16) as usize;
    if idx < MAX_PROCS {
        Some(idx)
    } else {
        None
    }
}

pub fn proc_slot_to_handle(slot: usize) -> u64 {
    PROC_HANDLE_BASE + (slot as u64) * 16
}

/// Register a newly spawned user process in `PROCESS_TABLE`.
pub fn register_process(
    name: &str,
    parent_pid: u32,
    cr3: u64,
    peb_va: u64,
    create_time_ft: u64,
    main_tid: u32,
    initial_pages: u64,
) -> Option<(usize, u32)> {
    // SAFETY: single-CPU kernel context.
    unsafe {
        let table = &mut *core::ptr::addr_of_mut!(PROCESS_TABLE);
        for (idx, slot) in table.iter_mut().enumerate() {
            if !slot.active {
                let seq = NEXT_PID_SEQ.fetch_add(1, Ordering::Relaxed) as u32;
                let pid = PID_BASE + seq * 4;
                *slot = ProcEntry::empty();
                slot.active = true;
                slot.pid = pid;
                slot.parent_pid = parent_pid;
                slot.main_tid = main_tid;
                slot.cr3 = cr3;
                slot.peb_va = peb_va;
                slot.create_time_ft = create_time_ft;
                slot.private_pages = initial_pages;
                slot.working_set_pages = initial_pages;
                let bytes = name.as_bytes();
                let n = bytes.len().min(63);
                slot.name[..n].copy_from_slice(&bytes[..n]);
                slot.name_len = n;
                return Some((idx, pid));
            }
        }
    }
    None
}

pub fn find_process_by_pid(pid: u32) -> Option<usize> {
    // SAFETY: single-CPU kernel context.
    unsafe {
        let table = &*core::ptr::addr_of!(PROCESS_TABLE);
        for (idx, slot) in table.iter().enumerate() {
            if slot.active && !slot.exited && slot.pid == pid {
                return Some(idx);
            }
        }
    }
    None
}

pub fn mark_process_exited(pid: u32, exit_code: u32) {
    // SAFETY: single-CPU kernel context.
    unsafe {
        let table = &mut *core::ptr::addr_of_mut!(PROCESS_TABLE);
        for slot in table.iter_mut() {
            if slot.active && slot.pid == pid {
                slot.exited = true;
                slot.exit_code = exit_code;
                slot.active = false;
            }
        }
    }
}

/// Called from the 100 Hz timer IRQ hook to credit real CPU ticks
/// to the exact ring-3 process matching the interrupted CR3.
pub fn account_tick(current_user_id: u32, cr3: u64) {
    if current_user_id == 0 {
        SYSTEM_TICKS.fetch_add(1, Ordering::Relaxed);
        return;
    }
    // SAFETY: single-CPU IRQ context, plain u64 increment on active slot.
    unsafe {
        let table = &mut *core::ptr::addr_of_mut!(PROCESS_TABLE);
        if cr3 != 0 {
            for slot in table.iter_mut() {
                if slot.active && !slot.exited && slot.cr3 == cr3 {
                    slot.user_ticks = slot.user_ticks.saturating_add(1);
                    return;
                }
            }
        }
        let pid = ACTIVE_PID.load(Ordering::Relaxed) as u32;
        if pid <= 4 {
            SYSTEM_TICKS.fetch_add(1, Ordering::Relaxed);
            return;
        }
        for slot in table.iter_mut() {
            if slot.active && !slot.exited && slot.pid == pid {
                slot.user_ticks = slot.user_ticks.saturating_add(1);
                return;
            }
        }
    }
    IDLE_TICKS.fetch_add(1, Ordering::Relaxed);
}

/// Route a live PS/2 mouse event into the z-ordered ring-3 compositor
/// when any ring-3 surface is open. Returns `true` if consumed.
pub fn route_ps2_mouse(sx: i32, sy: i32, buttons: u8, prev_buttons: u8) -> bool {
    use win32k::surface::{input_kind, NtosInputEvent};
    // SAFETY: single-CPU desktop/syscall loop.
    unsafe {
        let comp = &mut *core::ptr::addr_of_mut!(SURFACE_COMP);
        let Some(slot) = comp.hit_test(sx, sy) else {
            return false;
        };
        let lx = sx - comp.slots[slot].x;
        let ly = sy - comp.slots[slot].y;
        let ts = qpc_microseconds() as u32;
        let down = buttons & !prev_buttons;
        let up = prev_buttons & !buttons;
        if down != 0 {
            comp.focused = Some(slot);
            comp.raise_to_top(slot);
            comp.slots[slot].queue.push(
                NtosInputEvent {
                    kind: input_kind::MOUSE_DOWN,
                    x: lx,
                    y: ly,
                    code: down as u32,
                    timestamp_us: ts,
                    ..NtosInputEvent::default()
                },
            );
        } else if up != 0 {
            comp.slots[slot].queue.push(
                NtosInputEvent {
                    kind: input_kind::MOUSE_UP,
                    x: lx,
                    y: ly,
                    code: up as u32,
                    timestamp_us: ts,
                    ..NtosInputEvent::default()
                },
            );
        } else {
            comp.slots[slot].queue.push(
                NtosInputEvent {
                    kind: input_kind::MOUSE_MOVE,
                    x: lx,
                    y: ly,
                    code: buttons as u32,
                    timestamp_us: ts,
                    ..NtosInputEvent::default()
                },
            );
        }
        true
    }
}

/// Route a PS/2 keyboard event into the focused ring-3 surface, including
/// global `Ctrl+Shift+S` hotkey broadcast (`input_kind::HOTKEY`).
pub fn route_ps2_key(scancode: u8, pressed: bool, modifiers: u32, ch: u32) -> bool {
    use win32k::surface::{input_kind, NtosInputEvent};
    // SAFETY: single-CPU desktop/syscall loop.
    unsafe {
        let comp = &mut *core::ptr::addr_of_mut!(SURFACE_COMP);
        let ts = qpc_microseconds() as u32;
        // Ctrl (1) + Shift (2) + 'S' (scancode 0x1F) -> broadcast HOTKEY to all surfaces.
        if pressed && scancode == 0x1F && (modifiers & 3) == 3 {
            let ev = NtosInputEvent {
                kind: input_kind::HOTKEY,
                code: 0x53, // VK_S
                modifiers,
                timestamp_us: ts,
                ..NtosInputEvent::default()
            };
            for slot in 0..MAX_SURFACES {
                if comp.slots[slot].active {
                    comp.slots[slot].queue.push(ev);
                }
            }
            return true;
        }
        let Some(slot) = comp.focused else {
            return false;
        };
        if !comp.slots[slot].active {
            return false;
        }
        comp.slots[slot].queue.push(
            NtosInputEvent {
                kind: if pressed { input_kind::KEY_DOWN } else { input_kind::KEY_UP },
                code: scancode as u32,
                modifiers,
                char_u32: ch,
                timestamp_us: ts,
                ..NtosInputEvent::default()
            },
        );
        true
    }
}

/// Credit a demand-paged frame to the currently active user process.
pub fn account_page_fault(pid: u32) {
    // SAFETY: single-CPU #PF context.
    unsafe {
        let table = &mut *core::ptr::addr_of_mut!(PROCESS_TABLE);
        for slot in table.iter_mut() {
            if slot.active && !slot.exited && slot.pid == pid {
                slot.private_pages = slot.private_pages.saturating_add(1);
                slot.working_set_pages = slot.working_set_pages.saturating_add(1);
                slot.page_faults = slot.page_faults.saturating_add(1);
                return;
            }
        }
    }
}

/// Subtract freed pages when `MEM_RELEASE` unmaps frames back to `FRAME_ALLOCATOR`.
pub fn account_pages_freed_by_cr3(cr3: u64, pages: u64) {
    if cr3 == 0 || pages == 0 {
        return;
    }
    // SAFETY: single-CPU syscall context.
    unsafe {
        let table = &mut *core::ptr::addr_of_mut!(PROCESS_TABLE);
        for slot in table.iter_mut() {
            if slot.active && !slot.exited && slot.cr3 == cr3 {
                slot.private_pages = slot.private_pages.saturating_sub(pages);
                slot.working_set_pages = slot.working_set_pages.saturating_sub(pages);
                return;
            }
        }
    }
}

/// Serialize `SystemBasicInformation` (class 0, 64 bytes).
pub fn format_system_basic_info(total_frames: u64) -> [u8; 64] {
    let info = SystemBasicInfo {
        reserved: 0,
        timer_resolution: 100_000, // 10 ms in 100-ns units
        page_size: 4096,
        number_of_physical_pages: total_frames.min(u32::MAX as u64) as u32,
        lowest_physical_page_number: 1,
        highest_physical_page_number: total_frames.min(u32::MAX as u64) as u32,
        allocation_granularity: 65536,
        _pad0: 0,
        minimum_user_mode_address: 0x0001_0000,
        maximum_user_mode_address: 0x0000_7FFF_FFFF_0000,
        active_processors_affinity_mask: 1,
        number_of_processors: 1,
        _pad1: [0; 7],
    };
    // SAFETY: repr(C) 64-byte plain-data struct.
    unsafe { core::mem::transmute::<SystemBasicInfo, [u8; 64]>(info) }
}

/// Serialize `SystemPerformanceInformation` (class 2, 344 bytes).
pub fn format_system_perf_info(free_frames: u64, total_frames: u64) -> [u8; 344] {
    let mut buf = [0u8; 344];
    // IdleProcessTime @ 0 (100-ns units; 1 tick = 10 ms = 100_000 * 100ns).
    let idle_100ns = IDLE_TICKS.load(Ordering::Relaxed).saturating_mul(100_000);
    buf[0..8].copy_from_slice(&idle_100ns.to_le_bytes());
    // AvailablePages @ 44, TotalCommittedPages @ 48, TotalCommitLimit @ 52
    // (Wine winternl.h SYSTEM_PERFORMANCE_INFORMATION layout).
    let avail = free_frames.min(u32::MAX as u64) as u32;
    let committed = total_frames.saturating_sub(free_frames).min(u32::MAX as u64) as u32;
    let limit = total_frames.min(u32::MAX as u64) as u32;
    buf[44..48].copy_from_slice(&avail.to_le_bytes());
    buf[48..52].copy_from_slice(&committed.to_le_bytes());
    buf[52..56].copy_from_slice(&limit.to_le_bytes());
    buf
}

/// Serialize `SystemProcessInformation` (class 5) into `out` with
/// `image_name_buffer` pointers rebased to `user_buf_va`.
/// Returns `Ok(bytes_written)` or `Err(required_bytes)` on `INFO_LENGTH_MISMATCH`.
pub fn format_system_process_info(
    user_buf_va: u64,
    out: &mut [u8],
    free_frames: u64,
    total_frames: u64,
    boot_ft: u64,
) -> Result<usize, usize> {
    // Build a flat list of (pid, ppid, name, create_ft, user_100ns, kernel_100ns, ws_bytes, priv_bytes, threads, handles, faults, prio).
    let mut rows: [(u32, u32, [u8; 64], usize, u64, u64, u64, u64, u64, u32, u32, u32, i32); MAX_PROCS + 2] =
        [(0, 0, [0; 64], 0, 0, 0, 0, 0, 0, 0, 0, 0, 0); MAX_PROCS + 2];
    let mut count = 0usize;

    // 1. PID 0: System Idle Process
    {
        let nm = b"System Idle Process";
        let mut nb = [0u8; 64];
        nb[..nm.len()].copy_from_slice(nm);
        let idle_100ns = IDLE_TICKS.load(Ordering::Relaxed).saturating_mul(100_000);
        rows[count] = (0, 0, nb, nm.len(), boot_ft, 0, idle_100ns, 4096, 4096, 1, 0, 0, 0);
        count += 1;
    }
    // 2. PID 4: System (ntoskrnl)
    {
        let nm = b"System";
        let mut nb = [0u8; 64];
        nb[..nm.len()].copy_from_slice(nm);
        let sys_100ns = SYSTEM_TICKS.load(Ordering::Relaxed).saturating_mul(100_000);
        let used_bytes = total_frames.saturating_sub(free_frames).saturating_mul(4096);
        rows[count] = (4, 0, nb, nm.len(), boot_ft, 0, sys_100ns, used_bytes, used_bytes, 2, 16, 0, 8);
        count += 1;
    }
    // 3. Active user processes
    // SAFETY: single-CPU syscall context.
    unsafe {
        let table = &*core::ptr::addr_of!(PROCESS_TABLE);
        for slot in table.iter() {
            if slot.active && !slot.exited {
                let u_100ns = slot.user_ticks.saturating_mul(100_000);
                let k_100ns = slot.kernel_ticks.saturating_mul(100_000);
                let ws_bytes = slot.working_set_pages.saturating_mul(4096);
                let priv_bytes = slot.private_pages.saturating_mul(4096);
                rows[count] = (
                    slot.pid,
                    slot.parent_pid,
                    slot.name,
                    slot.name_len,
                    slot.create_time_ft,
                    u_100ns,
                    k_100ns,
                    ws_bytes,
                    priv_bytes,
                    slot.thread_count,
                    slot.handle_count,
                    slot.page_faults,
                    8,
                );
                count += 1;
            }
        }
    }

    // Compute exact required byte size first (each entry: 256 B header + aligned UTF-16LE name + NUL).
    let mut total_size = 0usize;
    for i in 0..count {
        let name_bytes = (rows[i].3 + 1) * 2;
        let entry_size = (256 + name_bytes + 7) & !7;
        total_size += entry_size;
    }
    if out.len() < total_size {
        return Err(total_size);
    }

    // Emit linked entries.
    let mut off = 0usize;
    for i in 0..count {
        let (pid, ppid, nb, nlen, cft, ut, kt, ws, priv_b, threads, handles, faults, prio) = rows[i];
        let name_bytes_no_nul = nlen * 2;
        let name_bytes_with_nul = (nlen + 1) * 2;
        let entry_size = (256 + name_bytes_with_nul + 7) & !7;

        let mut hdr = SystemProcessInfoHeader::zeroed();
        hdr.next_entry_offset = if i + 1 < count { entry_size as u32 } else { 0 };
        hdr.number_of_threads = threads;
        hdr.working_set_private_size = priv_b as i64;
        hdr.create_time = cft as i64;
        hdr.user_time = ut as i64;
        hdr.kernel_time = kt as i64;
        hdr.image_name_length = name_bytes_no_nul as u16;
        hdr.image_name_max_length = name_bytes_with_nul as u16;
        hdr.image_name_buffer = user_buf_va + (off + 256) as u64;
        hdr.base_priority = prio;
        hdr.unique_process_id = pid as u64;
        hdr.inherited_from_unique_process_id = ppid as u64;
        hdr.handle_count = handles;
        hdr.working_set_size = ws;
        hdr.peak_working_set_size = ws;
        hdr.pagefile_usage = priv_b;
        hdr.peak_pagefile_usage = priv_b;
        hdr.private_page_count = priv_b;
        hdr.page_fault_count = faults;

        out[off..off + 256].copy_from_slice(hdr.as_bytes());
        // Write UTF-16LE name + NUL terminator.
        let mut wpos = off + 256;
        for &b in &nb[..nlen] {
            out[wpos] = b;
            out[wpos + 1] = 0;
            wpos += 2;
        }
        out[wpos] = 0;
        out[wpos + 1] = 0;
        wpos += 2;
        while wpos < off + entry_size {
            out[wpos] = 0;
            wpos += 1;
        }
        off += entry_size;
    }
    Ok(total_size)
}

// ---------------------------------------------------------------------------
// Multi-surface DWM-style kernel compositor state
// ---------------------------------------------------------------------------

pub static mut SURFACE_COMP: SurfaceCompositor = SurfaceCompositor::new();
pub static DESKTOP_SURFACE_MODE: core::sync::atomic::AtomicBool =
    core::sync::atomic::AtomicBool::new(false);
pub static SURFACE_DIRTY: core::sync::atomic::AtomicBool =
    core::sync::atomic::AtomicBool::new(false);
pub static mut DESKTOP_DAMAGE: win32k::surface::DamageQueue =
    win32k::surface::DamageQueue::new();

#[inline]
pub fn push_desktop_damage(x: i32, y: i32, w: u32, h: u32) {
    if w == 0 || h == 0 {
        return;
    }
    // SAFETY: single-CPU desktop/syscall loop.
    unsafe {
        (*core::ptr::addr_of_mut!(DESKTOP_DAMAGE))
            .push(win32k::surface::DamageRect::new(x, y, w, h));
    }
    SURFACE_DIRTY.store(true, Ordering::Release);
}

#[inline]
pub fn drain_desktop_damage(
    out: &mut [win32k::surface::DamageRect; win32k::surface::DAMAGE_QUEUE_CAP],
) -> usize {
    // SAFETY: single-CPU desktop loop.
    unsafe { (*core::ptr::addr_of_mut!(DESKTOP_DAMAGE)).drain_into(out) }
}
static BB_PTR: AtomicU64 = AtomicU64::new(0);
static GOP_PTR: AtomicU64 = AtomicU64::new(0);
static GOP_PITCH: AtomicU64 = AtomicU64::new(0);
static FB_W: AtomicU64 = AtomicU64::new(0);
static FB_H: AtomicU64 = AtomicU64::new(0);

/// Bind the live RAM backbuffer & GOP framebuffer to the M3 surface compositor.
pub fn bind_compositor_buffers(bb_ptr: *mut u32, gop_ptr: *mut u32, gop_pitch_bytes: usize, w: usize, h: usize) {
    BB_PTR.store(bb_ptr as u64, Ordering::Release);
    GOP_PTR.store(gop_ptr as u64, Ordering::Release);
    GOP_PITCH.store(gop_pitch_bytes as u64, Ordering::Release);
    FB_W.store(w as u64, Ordering::Release);
    FB_H.store(h as u64, Ordering::Release);
}

pub fn fb_dimensions() -> (usize, usize) {
    (
        FB_W.load(Ordering::Relaxed) as usize,
        FB_H.load(Ordering::Relaxed) as usize,
    )
}

/// Composite all visible ring-3 surfaces in z-order onto the RAM backbuffer
/// for the given dirty rect, then flush that rect to GOP.
pub fn composite_and_present_dirty(
    phys_to_va: fn(u64) -> u64,
    dirty_x: i32,
    dirty_y: i32,
    dirty_w: u32,
    dirty_h: u32,
) {
    if DESKTOP_SURFACE_MODE.load(Ordering::Acquire) {
        // Unified desktop compositor owns wallpaper/Slint/surface/cursor z-order.
        push_desktop_damage(dirty_x, dirty_y, dirty_w, dirty_h);
        return;
    }
    let bb_raw = BB_PTR.load(Ordering::Acquire);
    let gop_raw = GOP_PTR.load(Ordering::Acquire);
    let w = FB_W.load(Ordering::Acquire) as usize;
    let h = FB_H.load(Ordering::Acquire) as usize;
    let pitch = GOP_PITCH.load(Ordering::Acquire) as usize;
    if bb_raw == 0 || w == 0 || h == 0 {
        return;
    }
    let dx = dirty_x.max(0);
    let dy = dirty_y.max(0);
    let dw = (dirty_w as i32).min(w as i32 - dx).max(0);
    let dh = (dirty_h as i32).min(h as i32 - dy).max(0);
    if dw == 0 || dh == 0 {
        return;
    }
    // SAFETY: buffers bound by kernel_main_higher; single-CPU compositor path.
    unsafe {
        let bb = core::slice::from_raw_parts_mut(bb_raw as *mut u32, w * h);
        // Clear dirty rect to obsidian dark backdrop (#0C0C0D) before blending z-ordered surfaces.
        for row in dy..(dy + dh) {
            let rstart = row as usize * w + dx as usize;
            for col in 0..(dw as usize) {
                bb[rstart + col] = 0x000C_0C0D;
            }
        }
        let comp = &*core::ptr::addr_of!(SURFACE_COMP);
        let mut order = [0usize; MAX_SURFACES];
        let n = comp.z_sorted(&mut order);
        for &slot_idx in &order[..n] {
            let s = &comp.slots[slot_idx];
            if s.phys_base == 0 || s.width == 0 || s.height == 0 {
                continue;
            }
            let src = core::slice::from_raw_parts(
                phys_to_va(s.phys_base) as *const u32,
                (s.width as usize) * (s.height as usize),
            );
            blend_surface_onto_backbuffer(
                bb,
                w,
                h,
                src,
                s.x,
                s.y,
                s.width as usize,
                s.height as usize,
                dx,
                dy,
                dw,
                dh,
            );
        }
        // Flush dirty rect to GOP framebuffer if mapped.
        if gop_raw != 0 && pitch >= w * 4 {
            let stride_u32 = pitch / 4;
            for row in dy..(dy + dh) {
                let src_row = (bb_raw as *const u32).add(row as usize * w + dx as usize);
                let dst_row = (gop_raw as *mut u32).add(row as usize * stride_u32 + dx as usize);
                core::ptr::copy_nonoverlapping(src_row, dst_row, dw as usize);
            }
        }
    }
}

/// Safe `sti; hlt; cli` from syscall context: reloads kernel data segments
/// (DS/ES/SS) so a timer IRQ's `iretq` back to CPL0 never #GPs on DPL3 SS.
#[inline]
pub unsafe fn syscall_idle_hlt() {
    core::arch::asm!(
        "mov ax, {kdata}",
        "mov ds, ax",
        "mov es, ax",
        "mov ss, ax",
        "sti",
        "hlt",
        "cli",
        kdata = const hal::tables::SELECTOR_KERNEL_DATA as u16,
        out("ax") _,
        options(nomem, nostack, preserves_flags),
    );
}

/// Capture a region from the live composited RAM backbuffer (cursor-free).
pub fn capture_screen_region(x: i32, y: i32, w: u32, h: u32, dst: &mut [u8]) -> usize {
    let bb_raw = BB_PTR.load(Ordering::Acquire);
    let fb_w = FB_W.load(Ordering::Acquire) as usize;
    let fb_h = FB_H.load(Ordering::Acquire) as usize;
    if bb_raw == 0 || fb_w == 0 || fb_h == 0 {
        return 0;
    }
    // SAFETY: backbuffer bound by kernel_main_higher.
    unsafe {
        let bb = core::slice::from_raw_parts(bb_raw as *const u32, fb_w * fb_h);
        win32k::surface::capture_backbuffer_region(bb, fb_w, fb_h, x, y, w, h, dst)
    }
}
