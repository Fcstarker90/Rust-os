//! UEFI bootloader — M1 implementation.
//!
//! Flow: parse the System Table → locate GOP (framebuffer) and the ACPI
//! RSDP (configuration-table scan) → load `\ntoskrnl.elf` from the boot
//! volume via SimpleFileSystem → plan the load with the host-tested
//! `bootinfo::elf64_load_plan` → copy segments by delta to allocated
//! pages → rebuild the normalized memory map → `ExitBootServices` →
//! jump to the kernel's physical entry with `*BootInfo` in RDI.
//!
//! All UEFI structure offsets below are from the UEFI specification
//! (System Table §7.1, Boot Services Table §7.2, GOP §12.9, Simple File
//! System §13.1, Loaded Image §10.1). The reference trees on this host
//! contain no UEFI headers (verified by scan, see `STATE.md`), so offsets
//! are spec values, cross-checked during the first QEMU run. Every raw
//! pointer read is confined to this file with `// SAFETY:` notes.
//! Verification status: `BUILT_UNBOOTED` until QEMU boot (see ROADMAP.md).

#![no_std]
#![no_main]

use bootinfo::{
    elf64_load_plan, find_rsdp_in_config_table, gop_framebuffer_from_mode_bytes,
    gop_mode_is_usable, BootInfo, MemoryMapBuilder, MemoryRegionKind,
};
use core::ffi::c_void;
use core::panic::PanicInfo;

// --- UEFI offsets (x86_64, UEFI spec) ---
// EFI_SYSTEM_TABLE begins with a 24-byte EFI_TABLE_HEADER, then:
// FirmwareVendor@24, FirmwareRevision@32, ConsoleInHandle@40, ConIn@48,
// ConsoleOutHandle@56, ConOut@64, StandardErrorHandle@72, ConErr@80,
// RuntimeServices@88, BootServices@96, NumberOfTableEntries@104,
// ConfigurationTable@112.
const ST_BOOT_SERVICES: usize = 96;
const ST_NUM_TABLES: usize = 104;
const ST_CONFIG_TABLE: usize = 112;

// EFI_BOOT_SERVICES function offsets.
const BS_ALLOCATE_PAGES: usize = 40;
const BS_GET_MEMORY_MAP: usize = 56;
const BS_ALLOCATE_POOL: usize = 64;
const BS_FREE_POOL: usize = 72;
const BS_HANDLE_PROTOCOL: usize = 152;
const BS_EXIT_BOOT_SERVICES: usize = 232;
const BS_OPEN_PROTOCOL: usize = 280;
const BS_LOCATE_PROTOCOL: usize = 320;

// EFI_GRAPHICS_OUTPUT_PROTOCOL offsets: QueryMode@0, SetMode@8,
// Blt@16, Mode@24. Mode struct offsets: MaxMode@0, Mode@4, Info@8,
// SizeOfInfo@16, FrameBufferBase@24, FrameBufferSize@32 (UEFI §12.9).
const GOP_QUERY_MODE: usize = 0;
const GOP_SET_MODE: usize = 8;
const GOP_MODE: usize = 24;
const MODE_MAX_MODE: usize = 0;
const MODE_CURRENT_MODE: usize = 4;
const MODE_INFO: usize = 8;
const INFO_H_RES: usize = 4;
const INFO_V_RES: usize = 8;
const INFO_PIXEL_FORMAT: usize = 12;
const INFO_PIXELS_PER_SCANLINE: usize = 32;

// EFI_LOADED_IMAGE.DeviceHandle.
const LOADED_IMAGE_DEVICE_HANDLE: usize = 24;
// EFI_FILE_PROTOCOL function offsets.
const FILE_OPEN: usize = 8;
const FILE_CLOSE: usize = 16;
const FILE_READ: usize = 32;
// EFI_SIMPLE_FILE_SYSTEM_PROTOCOL.OpenVolume.
const SIMPLE_FS_OPEN_VOLUME: usize = 8;

// GUIDs in UEFI wire byte order (first three fields little-endian).
/// Graphics Output Protocol: 9042a9de-23dc-4a38-96fb-7aded080516a
const GOP_GUID: [u8; 16] = [
    0xDE, 0xA9, 0x42, 0x90, 0xDC, 0x23, 0x38, 0x4A, 0x96, 0xFB, 0x7A, 0xDE, 0xD0, 0x80, 0x51, 0x6A,
];
/// Loaded Image Protocol: 5b1b31a1-9562-11d2-8e3f-00a0c969723b
const LOADED_IMAGE_GUID: [u8; 16] = [
    0xA1, 0x31, 0x1B, 0x5B, 0x62, 0x95, 0xD2, 0x11, 0x8E, 0x3F, 0x00, 0xA0, 0xC9, 0x69, 0x72, 0x3B,
];
/// Simple File System Protocol: 964e5b22-6459-11d2-8e39-00a0c969723b
const SIMPLE_FS_GUID: [u8; 16] = [
    0x22, 0x5B, 0x4E, 0x96, 0x59, 0x64, 0xD2, 0x11, 0x8E, 0x39, 0x00, 0xA0, 0xC9, 0x69, 0x72, 0x3B,
];

/// EFI_MEMORY_TYPE for loader allocations.
const EFI_LOADER_DATA: u32 = 2;
/// AllocatePages AnyPages.
const ALLOCATE_ANY_PAGES: u32 = 0;
/// EFI_OPEN_PROTOCOL_BY_HANDLE_PROTOCOL.
const OPEN_PROTOCOL_BY_HANDLE: u32 = 0x0000_0001;
/// EFI_FILE_MODE_READ.
const FILE_MODE_READ: u64 = 0x0000_0000_0000_0001;
/// Kernel file buffer cap (debug kernel ≈ 1 MiB; 32 MiB leaves headroom).
const KERNEL_FILE_CAP: usize = 32 * 1024 * 1024;

type EfiStatus = usize;
const EFI_SUCCESS: EfiStatus = 0;

// Function pointer shapes (efiapi = MS x64 on x86_64 UEFI).
type FnGetMemoryMap =
    extern "efiapi" fn(*mut usize, *mut u8, *mut usize, *mut usize, *mut u32) -> EfiStatus;
type FnAllocatePages = extern "efiapi" fn(u32, u32, usize, *mut u64) -> EfiStatus;
type FnAllocatePool = extern "efiapi" fn(u32, usize, *mut *mut u8) -> EfiStatus;
type FnExitBootServices = extern "efiapi" fn(*mut c_void, usize) -> EfiStatus;
type FnLocateProtocol = extern "efiapi" fn(*const u8, *mut c_void, *mut *mut c_void) -> EfiStatus;
type FnHandleProtocol = extern "efiapi" fn(*mut c_void, *const u8, *mut *mut c_void) -> EfiStatus;
type FnOpenProtocol = extern "efiapi" fn(
    *mut c_void,
    *const u8,
    *mut *mut c_void,
    *mut c_void,
    *mut c_void,
    u32,
) -> EfiStatus;
type FnOpenVolume = extern "efiapi" fn(*mut c_void, *mut *mut c_void) -> EfiStatus;
type FnFileOpen =
    extern "efiapi" fn(*mut c_void, *mut *mut c_void, *const u16, u64, u64) -> EfiStatus;
type FnFileClose = extern "efiapi" fn(*mut c_void) -> EfiStatus;
type FnFileRead = extern "efiapi" fn(*mut c_void, *mut usize, *mut u8) -> EfiStatus;
type FnFreePool = extern "efiapi" fn(*mut c_void) -> EfiStatus;
type FnGopQueryMode = extern "efiapi" fn(*mut c_void, u32, *mut usize, *mut *mut u8) -> EfiStatus;
type FnGopSetMode = extern "efiapi" fn(*mut c_void, u32) -> EfiStatus;

/// Size of the handoff block (shared-crate wiring check, M1).
pub const HANDOFF_BLOCK_SIZE: usize = core::mem::size_of::<BootInfo>();

#[repr(C, align(8))]
struct RawMapBuffer([u8; 64 * 1024]);

static mut BOOT_SERVICES: *mut u8 = core::ptr::null_mut();
static mut RAW_MAP: RawMapBuffer = RawMapBuffer([0; 64 * 1024]);
static mut NORMALIZED_MAP: [bootinfo::MemoryRegion; 512] = [bootinfo::MemoryRegion {
    start: 0,
    end: 0,
    kind: MemoryRegionKind::Unknown,
    reserved: 0,
}; 512];
static mut BUILDER: MemoryMapBuilder = MemoryMapBuilder::new();
#[repr(C, align(16))]
struct AlignedBootInfo(BootInfo);
static mut BOOT_INFO: AlignedBootInfo = AlignedBootInfo(BootInfo::new());

// --- Serial output: canonical COM1 driver lives in hal::serial (M2) ---
use hal::serial;

fn die(message: &str) -> ! {
    serial::write_str(message);
    loop {
        core::hint::spin_loop();
    }
}

// --- Raw UEFI reads (all confined here) ---

/// Read a `u64` at `base + offset` from firmware-owned memory.
///
/// # Safety
/// Caller guarantees the address range is firmware-valid, aligned enough
/// for `read_unaligned`, and remains valid for the call duration (UEFI
/// guarantees System Table / protocol lifetimes until ExitBootServices).
unsafe fn read_u64(base: *const u8, offset: usize) -> u64 {
    // SAFETY: per fn contract; read_unaligned avoids alignment UB.
    unsafe { core::ptr::read_unaligned(base.add(offset) as *const u64) }
}

/// Read a `u32` similarly.
unsafe fn read_u32(base: *const u8, offset: usize) -> u32 {
    // SAFETY: per read_u64 contract.
    unsafe { core::ptr::read_unaligned(base.add(offset) as *const u32) }
}

/// Load a BootServices function-pointer field by byte offset as a raw
/// address; call sites transmute it to the concrete `efiapi` signature
/// for that slot (a generic transmute cannot prove equal sizes).
///
/// # Safety
/// Offset must be a real function-pointer field of EFI_BOOT_SERVICES
/// (constants above, UEFI spec §7.2) and `bs` must point at that table.
unsafe fn bs_raw(bs: *const u8, offset: usize) -> usize {
    // SAFETY: per fn contract.
    unsafe { read_u64(bs, offset) as usize }
}

#[no_mangle]
pub extern "efiapi" fn efi_main(image_handle: *mut c_void, system_table: *mut c_void) -> usize {
    serial::init_com1();
    serial::write_str("NTOS bootloader (M1): starting\n");

    if system_table.is_null() {
        die("NTOS bootloader: null SystemTable\n");
    }
    let st = system_table as *const u8;
    // SAFETY: ST_BOOT_SERVICES points at the firmware BootServices table
    // (UEFI spec §7.1); valid until ExitBootServices.
    let bs = unsafe { read_u64(st, ST_BOOT_SERVICES) } as *mut u8;
    if bs.is_null() {
        die("NTOS bootloader: null BootServices\n");
    }
    serial::write_str("NTOS bootloader: BS=");
    serial::write_u64_hex(bs as u64);
    serial::write_str(" ST=");
    serial::write_u64_hex(system_table as u64);
    serial::write_str("\n");
    // SAFETY: single-CPU UEFI context, this static is ours alone.
    unsafe { BOOT_SERVICES = bs };

    // --- GOP framebuffer ---
    let gop = query_gop(bs);
    let (fb_base, fb_width, fb_height, fb_pitch) =
        (gop.fb_base, gop.width, gop.height, gop.pitch_bytes);
    serial::write_str("NTOS bootloader: GOP framebuffer located\n");

    // --- ACPI RSDP via configuration table ---
    // SAFETY: count/table come straight from the System Table fields and
    // UEFI guarantees the array's lifetime before ExitBootServices.
    let (num_tables, config_table) = unsafe {
        (
            read_u64(st, ST_NUM_TABLES) as usize,
            read_u64(st, ST_CONFIG_TABLE) as *const u8,
        )
    };
    let rsdp_ptr = if config_table.is_null() {
        0
    } else {
        // SAFETY: num_tables entries × 24 bytes, firmware-owned.
        let entries =
            unsafe { core::slice::from_raw_parts(config_table, num_tables.saturating_mul(24)) };
        find_rsdp_in_config_table(entries).unwrap_or(0)
    };
    serial::write_str("NTOS bootloader: ACPI config table scanned\n");

    // --- Load kernel image file ---
    let (kernel_phys, entry_phys, image_span) = load_kernel_file(image_handle, bs);

    // --- Final memory map + BootInfo + ExitBootServices (retry loop) ---
    let mut attempts = 0;
    let mut boot_info_ptr: *const BootInfo = core::ptr::null();
    loop {
        attempts += 1;
        // SAFETY: offsets/functions per UEFI spec; RAW_MAP is our static.
        // build_normalized_map dies internally on failure; None unreachable.
        let (map_key, normalized_count) = unsafe {
            build_normalized_map(bs)
                .unwrap_or_else(|| die("NTOS bootloader: final map build failed\n"))
        };
        // Fill the shared BootInfo static (identity addresses throughout).
        // SAFETY: BOOT_INFO / NORMALIZED_MAP are our statics, single-CPU.
        unsafe {
            let info = &mut (*core::ptr::addr_of_mut!(BOOT_INFO)).0;
            *info = BootInfo::new();
            let map_base = core::ptr::addr_of!(NORMALIZED_MAP) as *const _ as u64;
            info.memory_map_ptr = map_base;
            info.memory_map_len =
                (normalized_count * core::mem::size_of::<bootinfo::MemoryRegion>()) as u64;
            info.framebuffer_ptr = fb_base;
            info.framebuffer_width = fb_width;
            info.framebuffer_height = fb_height;
            info.framebuffer_pitch = fb_pitch;
            info.framebuffer_bpp = 32;
            info.framebuffer_pixel_format = gop.pixel_format;
            info.rsdp_ptr = rsdp_ptr;
            info.uefi_system_table_ptr = system_table as u64;
            info.kernel_load_base = kernel_phys;
            info.kernel_image_size = image_span;
            boot_info_ptr = core::ptr::addr_of!((*core::ptr::addr_of!(BOOT_INFO)).0);
        }
        let exit_fn: FnExitBootServices =
            // SAFETY: documented BootServices slot.
            unsafe { core::mem::transmute::<usize, FnExitBootServices>(bs_raw(bs, BS_EXIT_BOOT_SERVICES)) };
        // SAFETY: efiapi call with our image handle + fresh map key, per
        // UEFI §7.2 ExitBootServices contract. On success never returns.
        let status = unsafe { exit_fn(image_handle, map_key) };
        if status == EFI_SUCCESS {
            // Success: boot services are terminated and control
            // returns here; only the kernel jump remains (no BS calls).
            serial::write_str("NTOS bootloader: ExitBootServices OK, jumping to kernel\n");
            serial::write_str("NTOS bootloader: kernel_phys=");
            serial::write_u64_hex(kernel_phys);
            serial::write_str(" entry_phys=");
            serial::write_u64_hex(entry_phys);
            serial::write_str(" span=");
            serial::write_u64_hex(image_span);
            serial::write_str("\n");
            break;
        }
        if attempts >= 3 {
            die("NTOS bootloader: ExitBootServices failed 3 times\n");
        }
        serial::write_str("NTOS bootloader: retrying ExitBootServices\n");
    }

    let _ = entry_phys; // referenced by the asm below (unreachable-code lint)
                        // Jump to the kernel's physical entry; BootInfo* in RDI is the M1
                        // handoff register (kernel is a SysV-ABI binary, see kernel/main.rs).
                        //
                        // SAFETY: entry_phys is inside the allocated, copied kernel image;
                        // identity mappings remain after ExitBootServices; RDI carries the
                        // documented handoff pointer; stack is the still-valid UEFI stack
                        // (its region is classified BootServices, not reused by the kernel
                        // until the real MM exists in M3).
    unsafe {
        core::arch::asm!(
            "mov rdi, {info}",
            "jmp {entry}",
            info = in(reg) boot_info_ptr as u64,
            entry = in(reg) entry_phys,
            options(noreturn),
        );
    }
}

/// Result of GOP mode selection: framebuffer geometry plus the firmware
/// pixel format, propagated into `BootInfo.framebuffer_pixel_format`.
#[derive(Clone, Copy, Debug)]
struct GopResult {
    fb_base: u64,
    width: u32,
    height: u32,
    pitch_bytes: u32,
    pixel_format: u32,
}

/// Score a usable GOP mode: 1920x1080 is the primary target and always
/// wins; fallbacks prefer larger area but are capped at WUXGA (1920x1200)
/// so an absurd 8K mode never gets selected over a sane desktop mode.
fn gop_mode_score(width: u32, height: u32) -> u64 {
    let target_bonus = if (width, height) == (1920, 1080) {
        10_000_000u64
    } else {
        0
    };
    let max_area = 1920u64 * 1200;
    let area = (width as u64) * (height as u64);
    let area = if area <= max_area { area } else { 0 };
    target_bonus + area
}

/// Locate GOP, enumerate modes, and select 1920x1080 when available with a
/// clean fallback order (1280x800 -> 1280x720 -> largest usable direct
/// 32-bpp mode). Returns framebuffer geometry + pixel format. Dies on
/// failure: M1 has no fallback display path.
fn query_gop(bs: *mut u8) -> GopResult {
    let locate_addr = unsafe { bs_raw(bs, BS_LOCATE_PROTOCOL) };
    serial::write_str("NTOS bootloader: LocateProtocol fn=");
    serial::write_u64_hex(locate_addr as u64);
    serial::write_str("\n");
    let locate: FnLocateProtocol =
        // SAFETY: documented slot.
        unsafe { core::mem::transmute::<usize, FnLocateProtocol>(locate_addr) };
    let mut gop: *mut c_void = core::ptr::null_mut();
    // SAFETY: efiapi call; GOP_GUID is a valid protocol GUID; out-param
    // receives the interface pointer or an error status.
    let status = unsafe { locate(GOP_GUID.as_ptr(), core::ptr::null_mut(), &mut gop) };
    serial::write_str("NTOS bootloader: LocateProtocol status=");
    serial::write_u64_hex(status as u64);
    serial::write_str(" gop=");
    serial::write_u64_hex(gop as u64);
    serial::write_str("\n");
    if status != EFI_SUCCESS || gop.is_null() {
        die("NTOS bootloader: LocateProtocol(GOP) failed\n");
    }
    let gop_iface = gop;
    let gop = gop_iface as *const u8;
    // SAFETY: QueryMode/SetMode are the first two GOP protocol slots
    // (UEFI §12.9); FreePool is the documented BootServices slot.
    let query_mode: FnGopQueryMode = unsafe {
        core::mem::transmute::<usize, FnGopQueryMode>(read_u64(gop, GOP_QUERY_MODE) as usize)
    };
    let set_mode: FnGopSetMode = unsafe {
        core::mem::transmute::<usize, FnGopSetMode>(read_u64(gop, GOP_SET_MODE) as usize)
    };
    let free_pool: FnFreePool =
        unsafe { core::mem::transmute::<usize, FnFreePool>(bs_raw(bs, BS_FREE_POOL)) };

    // SAFETY: Mode pointer field per UEFI §12.9; firmware-owned while
    // BootServices are active.
    let mut mode_ptr = unsafe { read_u64(gop, GOP_MODE) as *const u8 };
    if mode_ptr.is_null() {
        die("NTOS bootloader: GOP Mode is null\n");
    }
    // SAFETY: MaxMode/Mode are the first two u32 fields of the Mode
    // struct (§12.9).
    let (max_mode, current_mode) = unsafe {
        (
            read_u32(mode_ptr, MODE_MAX_MODE),
            read_u32(mode_ptr, MODE_CURRENT_MODE),
        )
    };
    serial::write_str("NTOS bootloader: GOP max_mode=");
    serial::write_u64_dec(max_mode as u64);
    serial::write_str(" current_mode=");
    serial::write_u64_dec(current_mode as u64);
    serial::write_str("\n");

    // Enumerate every mode and score them; prefer 1920x1080, then the
    // documented fallbacks, then the largest usable mode. QueryMode
    // allocates ModeInfo; every successful query is freed.
    let mut best: Option<(u64, u32, u32, u32, u32)> = None; // (score, mode, w, h, fmt)
    for mode in 0..=max_mode.min(256) {
        let mut size_of_info = 0usize;
        let mut info: *mut u8 = core::ptr::null_mut();
        // SAFETY: efiapi QueryMode on the located GOP interface.
        let qstatus = unsafe { query_mode(gop_iface, mode, &mut size_of_info, &mut info) };
        if qstatus == EFI_SUCCESS && !info.is_null() {
            // SAFETY: ModeInfo is firmware-allocated per §12.9 layouts
            // until freed below; reads are unaligned-safe.
            let (w, h, fmt, pitch_px) = unsafe {
                (
                    read_u32(info, INFO_H_RES),
                    read_u32(info, INFO_V_RES),
                    read_u32(info, INFO_PIXEL_FORMAT),
                    read_u32(info, INFO_PIXELS_PER_SCANLINE),
                )
            };
            if bootinfo::gop_mode_is_usable(fmt, pitch_px, w) {
                let score = gop_mode_score(w, h);
                let better = best
                    .map(|(bs, _, _, _, _)| score > bs)
                    .unwrap_or(true);
                if better {
                    best = Some((score, mode, w, h, fmt));
                    serial::write_str("NTOS bootloader: GOP candidate mode=");
                    serial::write_u64_dec(mode as u64);
                    serial::write_str(" ");
                    serial::write_u64_dec(w as u64);
                    serial::write_str("x");
                    serial::write_u64_dec(h as u64);
                    serial::write_str(" fmt=");
                    serial::write_u64_dec(fmt as u64);
                    serial::write_str(" pitch=");
                    serial::write_u64_dec(pitch_px as u64);
                    serial::write_str(" score=");
                    serial::write_u64_dec(score);
                    serial::write_str("\n");
                }
            }
            // SAFETY: QueryMode's Info is pool memory owned by caller.
            let _ = unsafe { free_pool(info as *mut c_void) };
        }
    }
    let (_, selected_mode, _, _, _) = best.unwrap_or_else(|| {
        die("NTOS bootloader: no usable direct 32-bpp GOP mode found\n");
    });

    if selected_mode != current_mode {
        // SAFETY: efiapi SetMode with a QueryMode-validated index.
        let sstatus = unsafe { set_mode(gop_iface, selected_mode) };
        serial::write_str("NTOS bootloader: GOP SetMode status=");
        serial::write_u64_hex(sstatus as u64);
        serial::write_str(" mode=");
        serial::write_u64_dec(selected_mode as u64);
        serial::write_str("\n");
        if sstatus == EFI_SUCCESS {
            // Mode may be reallocated/updated by SetMode: re-read.
            mode_ptr = unsafe { read_u64(gop, GOP_MODE) as *const u8 };
            if mode_ptr.is_null() {
                die("NTOS bootloader: GOP Mode is null after SetMode\n");
            }
        }
    }

    // FrameBufferBase/Size are fields of the Mode struct pointed to
    // by GOP.Mode — protocol+24 is the Mode *pointer*, not the base.
    // (Reading the base from the protocol object handed the kernel the
    // Mode struct's RAM address and the display never updated.)
    // SAFETY: fixed 40-byte Mode struct is firmware-owned until
    // ExitBootServices.
    let mode_bytes = unsafe { core::slice::from_raw_parts(mode_ptr, 40) };
    let (fb_base, _fb_size) = gop_framebuffer_from_mode_bytes(mode_bytes)
        .unwrap_or_else(|| die("NTOS bootloader: GOP Mode struct truncated\n"));
    // SAFETY: Mode/Info are firmware-owned structs per §12.9 layouts.
    let (width, height, pitch_px, pixel_format, current_after) = unsafe {
        let info = read_u64(mode_ptr, MODE_INFO) as *const u8;
        if info.is_null() {
            die("NTOS bootloader: GOP ModeInfo is null\n");
        }
        (
            read_u32(info, INFO_H_RES),
            read_u32(info, INFO_V_RES),
            read_u32(info, INFO_PIXELS_PER_SCANLINE),
            read_u32(info, INFO_PIXEL_FORMAT),
            read_u32(mode_ptr, MODE_CURRENT_MODE),
        )
    };
    if fb_base == 0 || width == 0 || height == 0 || pitch_px < width {
        die("NTOS bootloader: GOP framebuffer geometry invalid\n");
    }
    serial::write_str("NTOS bootloader: GOP mode=");
    serial::write_u64_dec(current_after as u64);
    serial::write_str(" selected=");
    serial::write_u64_dec(selected_mode as u64);
    serial::write_str(" fb=");
    serial::write_u64_hex(fb_base);
    serial::write_str(" size=");
    serial::write_u64_hex(width as u64 * height as u64 * 4);
    serial::write_str(" fmt=");
    serial::write_u64_dec(pixel_format as u64);
    serial::write_str("\n");
    GopResult {
        fb_base,
        width,
        height,
        pitch_bytes: pitch_px * 4,
        pixel_format,
    }
}

/// Open `\ntoskrnl.elf` on the boot volume, load it by ELF delta plan to
/// allocated pages, and return (load_base_phys, entry_phys, image_span).
fn load_kernel_file(image_handle: *mut c_void, bs: *mut u8) -> (u64, u64, u64) {
    // LoadedImage -> DeviceHandle -> SimpleFileSystem -> root -> file.
    let handle_protocol: FnHandleProtocol =
        // SAFETY: documented slot.
        unsafe { core::mem::transmute::<usize, FnHandleProtocol>(bs_raw(bs, BS_HANDLE_PROTOCOL)) };
    let mut loaded_image: *mut c_void = core::ptr::null_mut();
    // SAFETY: efiapi; our own image handle + LoadedImage GUID.
    let status =
        unsafe { handle_protocol(image_handle, LOADED_IMAGE_GUID.as_ptr(), &mut loaded_image) };
    if status != EFI_SUCCESS || loaded_image.is_null() {
        die("NTOS bootloader: HandleProtocol(LoadedImage) failed\n");
    }
    // SAFETY: DeviceHandle offset per UEFI §10.1.
    let device_handle =
        unsafe { read_u64(loaded_image as *const u8, LOADED_IMAGE_DEVICE_HANDLE) as *mut c_void };
    if device_handle.is_null() {
        die("NTOS bootloader: LoadedImage DeviceHandle is null\n");
    }

    let open_protocol: FnOpenProtocol =
        // SAFETY: documented slot.
        unsafe { core::mem::transmute::<usize, FnOpenProtocol>(bs_raw(bs, BS_OPEN_PROTOCOL)) };
    let mut simple_fs: *mut c_void = core::ptr::null_mut();
    // SAFETY: efiapi BY_HANDLE_PROTOCOL open of SimpleFileSystem on the
    // device handle, agent = our image handle.
    let status = unsafe {
        open_protocol(
            device_handle,
            SIMPLE_FS_GUID.as_ptr(),
            &mut simple_fs,
            image_handle,
            core::ptr::null_mut(),
            OPEN_PROTOCOL_BY_HANDLE,
        )
    };
    if status != EFI_SUCCESS || simple_fs.is_null() {
        die("NTOS bootloader: OpenProtocol(SimpleFileSystem) failed\n");
    }

    let open_volume: FnOpenVolume = {
        // SAFETY: OpenVolume is the second field of the protocol struct.
        let raw = unsafe { read_u64(simple_fs as *const u8, SIMPLE_FS_OPEN_VOLUME) };
        // SAFETY: firmware function pointer for that slot.
        unsafe { core::mem::transmute::<u64, FnOpenVolume>(raw) }
    };
    let mut root: *mut c_void = core::ptr::null_mut();
    // SAFETY: efiapi call per §13.1.
    let status = unsafe { open_volume(simple_fs, &mut root) };
    if status != EFI_SUCCESS || root.is_null() {
        die("NTOS bootloader: SimpleFS OpenVolume failed\n");
    }

    let file_open: FnFileOpen = {
        // SAFETY: Open is the second field of EFI_FILE_PROTOCOL (§13.2).
        let raw = unsafe { read_u64(root as *const u8, FILE_OPEN) };
        // SAFETY: firmware function pointer for that slot.
        unsafe { core::mem::transmute::<u64, FnFileOpen>(raw) }
    };
    let file_read: FnFileRead = {
        let raw = unsafe { read_u64(root as *const u8, FILE_READ) };
        // SAFETY: firmware function pointer for that slot.
        unsafe { core::mem::transmute::<u64, FnFileRead>(raw) }
    };
    let file_close: FnFileClose = {
        let raw = unsafe { read_u64(root as *const u8, FILE_CLOSE) };
        // SAFETY: firmware function pointer for that slot.
        unsafe { core::mem::transmute::<u64, FnFileClose>(raw) }
    };

    const KERNEL_NAME: [u16; 14] = [
        0x5C, 0x6E, 0x74, 0x6F, 0x73, 0x6B, 0x72, 0x6E, 0x6C, 0x2E, 0x65, 0x6C, 0x66, 0x00,
    ];
    let mut file: *mut c_void = core::ptr::null_mut();
    // SAFETY: efiapi File.Open(root, &file, L"\\ntoskrnl.elf", READ, 0).
    let status = unsafe { file_open(root, &mut file, KERNEL_NAME.as_ptr(), FILE_MODE_READ, 0) };
    if status != EFI_SUCCESS || file.is_null() {
        die("NTOS bootloader: cannot open \\ntoskrnl.elf on boot volume\n");
    }

    // Pool buffer for the file contents.
    let allocate_pool: FnAllocatePool =
        // SAFETY: documented slot.
        unsafe { core::mem::transmute::<usize, FnAllocatePool>(bs_raw(bs, BS_ALLOCATE_POOL)) };
    let mut file_buf: *mut u8 = core::ptr::null_mut();
    // SAFETY: efiapi AllocatePool(LoaderData, cap, &ptr).
    let status = unsafe { allocate_pool(EFI_LOADER_DATA, KERNEL_FILE_CAP, &mut file_buf) };
    if status != EFI_SUCCESS || file_buf.is_null() {
        die("NTOS bootloader: AllocatePool for kernel file failed\n");
    }

    // Read until EOF (Read returns success with 0 bytes) or error.
    let mut total: usize = 0;
    loop {
        let mut chunk = KERNEL_FILE_CAP - total;
        // SAFETY: file_buf region is cap bytes; chunk bounded by cap-total.
        let status = unsafe { file_read(file, &mut chunk, file_buf.add(total)) };
        if status != EFI_SUCCESS {
            die("NTOS bootloader: kernel file Read failed\n");
        }
        total += chunk;
        if chunk == 0 {
            break;
        }
        if total >= KERNEL_FILE_CAP {
            break;
        }
    }
    // SAFETY: efiapi Close; ignore result (best effort).
    unsafe {
        let _ = file_close(file);
        let _ = file_close(root);
    }
    serial::write_str("NTOS bootloader: kernel file read\n");

    // SAFETY: file_buf[..total] holds the file (allocation above, reads
    // bounded); the slice never outlives the pool allocation here.
    let image = unsafe { core::slice::from_raw_parts(file_buf, total) };
    let plan = match elf64_load_plan(image) {
        Ok(plan) => plan,
        Err(_) => die("NTOS bootloader: kernel ELF plan rejected\n"),
    };

    // Allocate pages for the whole span.
    let allocate_pages: FnAllocatePages =
        // SAFETY: documented slot.
        unsafe { core::mem::transmute::<usize, FnAllocatePages>(bs_raw(bs, BS_ALLOCATE_PAGES)) };
    let page_count = ((plan.image_span + 4095) / 4096) as usize;
    let mut kernel_phys: u64 = 0;
    // SAFETY: efiapi AllocatePages(AnyPages, LoaderData, count, &addr).
    let status = unsafe {
        allocate_pages(
            ALLOCATE_ANY_PAGES,
            EFI_LOADER_DATA,
            page_count,
            &mut kernel_phys,
        )
    };
    if status != EFI_SUCCESS || kernel_phys == 0 {
        die("NTOS bootloader: AllocatePages for kernel image failed\n");
    }

    // Zero the span (covers .bss and inter-segment gaps), then copy each
    // segment's file bytes to load_base + dest_offset.
    // SAFETY: destinations are inside the just-allocated span; sources
    // are inside the file buffer per the validated ELF plan bounds.
    unsafe {
        core::ptr::write_bytes(kernel_phys as *mut u8, 0, plan.image_span as usize);
        for segment in plan.segments.iter().flatten() {
            core::ptr::copy_nonoverlapping(
                file_buf.add(segment.file_offset as usize),
                (kernel_phys + segment.dest_offset) as *mut u8,
                segment.file_size as usize,
            );
        }
    }
    serial::write_str("NTOS bootloader: kernel image loaded, exiting boot services next\n");
    (
        kernel_phys,
        kernel_phys + plan.entry_offset,
        plan.image_span,
    )
}

/// Call GetMemoryMap into the static buffer, normalize into the static
/// array, and return (map_key, normalized_region_count).
/// Caller must handle the `?` die-path: on map failure this never returns
/// an error it can't fix — it dies with a serial message. The `Option`
/// return exists only so the retry loop in `efi_main` reads linearly;
/// `None` is unreachable.
///
/// # Safety
/// `bs` must be a live EFI_BOOT_SERVICES table.
unsafe fn build_normalized_map(bs: *mut u8) -> Option<(usize, usize)> {
    let get_memory_map: FnGetMemoryMap =
        unsafe { core::mem::transmute::<usize, FnGetMemoryMap>(bs_raw(bs, BS_GET_MEMORY_MAP)) };
    let raw_map_ptr = core::ptr::addr_of_mut!(RAW_MAP) as *mut u8;
    let mut map_size: usize = 64 * 1024;
    let mut map_key: usize = 0;
    let mut desc_size: usize = 0;
    let mut desc_version: u32 = 0;
    // SAFETY: efiapi GetMemoryMap with our 64 KiB static buffer; firmware
    // writes at most map_size bytes and reports the real size in map_size.
    let status = unsafe {
        get_memory_map(
            &mut map_size,
            raw_map_ptr,
            &mut map_key,
            &mut desc_size,
            &mut desc_version,
        )
    };
    if status != EFI_SUCCESS || desc_size == 0 || map_size > 64 * 1024 {
        die("NTOS bootloader: GetMemoryMap failed or buffer too small\n");
    }

    // SAFETY: builder is our static; single-CPU UEFI context.
    let builder = unsafe { &mut *core::ptr::addr_of_mut!(BUILDER) };
    *builder = MemoryMapBuilder::new();
    let mut offset = 0usize;
    while offset + 40 <= map_size {
        // SAFETY: descriptor i lies inside the firmware-written map bytes;
        // raw_map_ptr is 8-aligned (RawMapBuffer) and read_unaligned is
        // used regardless. Fields: Type@0 u32, Phys@8 u64, Pages@24 u64.
        let (efi_type, phys, pages) = unsafe {
            (
                read_u32(raw_map_ptr.add(offset), 0),
                read_u64(raw_map_ptr.add(offset), 8),
                read_u64(raw_map_ptr.add(offset), 24),
            )
        };
        if builder.push_efi(efi_type, phys, pages).is_err() {
            die("NTOS bootloader: normalized memory map overflow\n");
        }
        offset += desc_size;
    }
    builder.finalize();
    let regions = builder.regions();

    // SAFETY: NORMALIZED_MAP is our static with 512 slots ≥ builder count.
    unsafe {
        let out = &mut *core::ptr::addr_of_mut!(NORMALIZED_MAP);
        out[..regions.len()].copy_from_slice(regions);
    }
    Some((map_key, regions.len()))
}

#[panic_handler]
fn panic(_info: &PanicInfo) -> ! {
    // Best effort: UEFI identity mappings still live pre-kernel-jump.
    serial::write_str("\nNTOS bootloader: PANIC\n");
    loop {
        core::hint::spin_loop();
    }
}
