//! Stage 3A: Streaming, recursive PE32+ DLL loader helpers (`#![no_std]`).
//!
//! Provides:
//! - Windows 10/11 API-Set contract redirection (`api-ms-win-*`, `ext-ms-*`).
//! - Export forwarder parsing (`"NTDLL.RtlAllocateHeap"`, `"B.#42"`).
//! - Recursive export resolution across loaded modules (cycle/depth guarded).
//! - `DIRECTORY_IMPORT` (1) and `DIRECTORY_DELAY_IMPORT` (13) parsing by name
//!   and ordinal.
//! - x64 `.pdata` `RUNTIME_FUNCTION` lookup (`DIRECTORY_EXCEPTION = 3`).
//! - Real Windows x64 `PEB_LDR_DATA`, `LDR_DATA_TABLE_ENTRY`, and `LIST_ENTRY`
//!   `#[repr(C)]` layouts with compile-time assertions.
//! - Topological `DllMain` (`DLL_PROCESS_ATTACH`) init ordering.
//! - `KUSER_SHARED_DATA` (`0x7FFE0000`) offset helpers.

use alloc::string::String;
use alloc::vec::Vec;
use core::mem::{align_of, offset_of, size_of};
use ntabi::{KernelResult, NtStatus};

use crate::pe::{img, parse_pe, rva_to_offset, PeInfo};
use crate::VaMem;

/// Additional PE data directory indices (winnt.h).
pub const DIRECTORY_EXCEPTION: usize = 3;
pub const DIRECTORY_DELAY_IMPORT: usize = 13;

/// `DllMain` reason constants (winnt.h).
pub const DLL_PROCESS_DETACH: u32 = 0;
pub const DLL_PROCESS_ATTACH: u32 = 1;
pub const DLL_THREAD_ATTACH: u32 = 2;
pub const DLL_THREAD_DETACH: u32 = 3;

/// Canonical read-only user-mode VA of `KUSER_SHARED_DATA`.
pub const KUSER_SHARED_DATA_VA: u64 = 0x7FFE_0000;

/// Key field offsets inside the 4 KiB `KUSER_SHARED_DATA` page (ntddk.h / x86_64).
pub mod kusd {
    pub const TICK_COUNT_LOW_DEPRECATED: usize = 0x000;
    pub const TICK_COUNT_MULTIPLIER: usize = 0x004;
    pub const INTERRUPT_TIME: usize = 0x008; // KSYSTEM_TIME (12 B)
    pub const SYSTEM_TIME: usize = 0x014; // KSYSTEM_TIME (12 B)
    pub const TIME_ZONE_BIAS: usize = 0x020; // KSYSTEM_TIME (12 B)
    pub const NT_SYSTEM_ROOT: usize = 0x030; // WCHAR[260] ("C:\Windows")
    pub const LARGE_PAGE_MINIMUM: usize = 0x244;
    pub const NT_PRODUCT_TYPE: usize = 0x264; // 1 = NtProductWinNt
    pub const PRODUCT_TYPE_IS_VALID: usize = 0x268;
    pub const NT_MAJOR_VERSION: usize = 0x26C; // 10
    pub const NT_MINOR_VERSION: usize = 0x270; // 0
    pub const PROCESSOR_FEATURES: usize = 0x274; // [u8; 64]
    pub const NUMBER_OF_PHYSICAL_PAGES: usize = 0x2E8;
    pub const TICK_COUNT: usize = 0x320; // KSYSTEM_TIME (12 B)
    pub const COOKIE: usize = 0x330;
    pub const ACTIVE_PROCESSOR_COUNT: usize = 0x3C0;
    pub const SYSTEM_CALL: usize = 0x308;
    pub const QPC_FREQUENCY: usize = 0x3C8; // i64
}

/// Write a `KSYSTEM_TIME` (`LowPart`, `High1Time`, `High2Time`) at `offset`.
#[inline]
pub fn write_ksystem_time(page: &mut [u8; 4096], offset: usize, value: u64) {
    let lo = value as u32;
    let hi = (value >> 32) as i32;
    page[offset..offset + 4].copy_from_slice(&lo.to_le_bytes());
    page[offset + 4..offset + 8].copy_from_slice(&hi.to_le_bytes());
    page[offset + 8..offset + 12].copy_from_slice(&hi.to_le_bytes());
}

/// Initialize static fields of a `KUSER_SHARED_DATA` page (`0x7FFE0000`).
pub fn init_kuser_shared_data(
    page: &mut [u8; 4096],
    physical_pages: u32,
    active_cpus: u32,
    qpc_freq: i64,
    cookie: u32,
) {
    page.fill(0);
    // TickCountMultiplier = (1 << 24) * 10 = 167772160 (10 ms tick default)
    page[kusd::TICK_COUNT_MULTIPLIER..kusd::TICK_COUNT_MULTIPLIER + 4]
        .copy_from_slice(&((10u32) << 24).to_le_bytes());
    // NtSystemRoot = "C:\Windows\0" in UTF-16LE
    let root = "C:\\Windows";
    for (i, ch) in root.encode_utf16().enumerate() {
        let off = kusd::NT_SYSTEM_ROOT + i * 2;
        page[off..off + 2].copy_from_slice(&ch.to_le_bytes());
    }
    page[kusd::NT_PRODUCT_TYPE..kusd::NT_PRODUCT_TYPE + 4].copy_from_slice(&1u32.to_le_bytes());
    page[kusd::PRODUCT_TYPE_IS_VALID] = 1;
    page[kusd::NT_MAJOR_VERSION..kusd::NT_MAJOR_VERSION + 4].copy_from_slice(&10u32.to_le_bytes());
    page[kusd::NT_MINOR_VERSION..kusd::NT_MINOR_VERSION + 4].copy_from_slice(&0u32.to_le_bytes());
    page[kusd::NUMBER_OF_PHYSICAL_PAGES..kusd::NUMBER_OF_PHYSICAL_PAGES + 4]
        .copy_from_slice(&physical_pages.to_le_bytes());
    page[kusd::COOKIE..kusd::COOKIE + 4].copy_from_slice(&cookie.to_le_bytes());
    page[kusd::ACTIVE_PROCESSOR_COUNT..kusd::ACTIVE_PROCESSOR_COUNT + 4]
        .copy_from_slice(&active_cpus.max(1).to_le_bytes());
    page[kusd::QPC_FREQUENCY..kusd::QPC_FREQUENCY + 8].copy_from_slice(&qpc_freq.to_le_bytes());
    // Basic x64 feature flags (SSE/SSE2/CMPXCHG8B/NX/PAE)
    page[kusd::PROCESSOR_FEATURES + 6] = 1; // PF_XMMI_INSTRUCTIONS_AVAILABLE
    page[kusd::PROCESSOR_FEATURES + 10] = 1; // PF_XMMI64_INSTRUCTIONS_AVAILABLE
    page[kusd::PROCESSOR_FEATURES + 12] = 1; // PF_NX_ENABLED
    page[kusd::PROCESSOR_FEATURES + 9] = 1; // PF_PAE_ENABLED
    page[kusd::PROCESSOR_FEATURES + 14] = 1; // PF_COMPARE_EXCHANGE_DOUBLE
}

/// Update live time fields in `KUSER_SHARED_DATA`.
pub fn update_kuser_shared_data_time(
    page: &mut [u8; 4096],
    tick_ms: u64,
    interrupt_time_100ns: u64,
    system_time_100ns: u64,
) {
    let ticks = tick_ms / 10;
    page[kusd::TICK_COUNT_LOW_DEPRECATED..kusd::TICK_COUNT_LOW_DEPRECATED + 4]
        .copy_from_slice(&(ticks as u32).to_le_bytes());
    write_ksystem_time(page, kusd::INTERRUPT_TIME, interrupt_time_100ns);
    write_ksystem_time(page, kusd::SYSTEM_TIME, system_time_100ns);
    write_ksystem_time(page, kusd::TICK_COUNT, ticks);
}

// ---------------------------------------------------------------------------
// Windows x64 PEB_LDR_DATA & LDR_DATA_TABLE_ENTRY layouts
// ---------------------------------------------------------------------------

/// `LIST_ENTRY` (16 bytes, x86_64).
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ListEntry64 {
    pub flink: u64,
    pub blink: u64,
}

/// `UNICODE_STRING` (16 bytes, x86_64).
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct UnicodeString64 {
    pub length: u16,
    pub maximum_length: u16,
    pub _pad: u32,
    pub buffer: u64,
}

/// Windows x64 `PEB_LDR_DATA` (`winternl.h`, 0x58 bytes).
#[repr(C)]
#[derive(Clone, Copy, Debug, Default)]
pub struct PebLdrData64 {
    pub length: u32,                               // 0x00
    pub initialized: u8,                           // 0x04
    pub _pad0: [u8; 3],                            // 0x05
    pub ss_handle: u64,                            // 0x08
    pub in_load_order_module_list: ListEntry64,    // 0x10
    pub in_memory_order_module_list: ListEntry64,  // 0x20
    pub in_initialization_order_module_list: ListEntry64, // 0x30
    pub entry_in_progress: u64,                    // 0x40
    pub shutdown_in_progress: u8,                  // 0x48
    pub _pad1: [u8; 7],                            // 0x49
    pub shutdown_thread_id: u64,                   // 0x50
}

const _: () = assert!(size_of::<ListEntry64>() == 16);
const _: () = assert!(size_of::<UnicodeString64>() == 16);
const _: () = assert!(size_of::<PebLdrData64>() == 0x58);
const _: () = assert!(align_of::<PebLdrData64>() == 8);
const _: () = assert!(offset_of!(PebLdrData64, in_load_order_module_list) == 0x10);
const _: () = assert!(offset_of!(PebLdrData64, in_memory_order_module_list) == 0x20);
const _: () = assert!(offset_of!(PebLdrData64, in_initialization_order_module_list) == 0x30);

/// Windows x64 `LDR_DATA_TABLE_ENTRY` (prefix through `TlsIndex`, 0x78 bytes).
#[repr(C)]
#[derive(Clone, Copy, Debug, Default)]
pub struct LdrDataTableEntry64 {
    pub in_load_order_links: ListEntry64,           // 0x00
    pub in_memory_order_links: ListEntry64,         // 0x10
    pub in_initialization_order_links: ListEntry64, // 0x20
    pub dll_base: u64,                              // 0x30
    pub entry_point: u64,                           // 0x38
    pub size_of_image: u32,                         // 0x40
    pub _pad0: u32,                                 // 0x44
    pub full_dll_name: UnicodeString64,             // 0x48
    pub base_dll_name: UnicodeString64,             // 0x58
    pub flags: u32,                                 // 0x68
    pub obsolete_load_count: u16,                   // 0x6C
    pub tls_index: u16,                             // 0x6E
    pub hash_links_or_pad: u64,                     // 0x70
}

const _: () = assert!(size_of::<LdrDataTableEntry64>() == 0x78);
const _: () = assert!(offset_of!(LdrDataTableEntry64, in_memory_order_links) == 0x10);
const _: () = assert!(offset_of!(LdrDataTableEntry64, in_initialization_order_links) == 0x20);
const _: () = assert!(offset_of!(LdrDataTableEntry64, dll_base) == 0x30);
const _: () = assert!(offset_of!(LdrDataTableEntry64, entry_point) == 0x38);
const _: () = assert!(offset_of!(LdrDataTableEntry64, size_of_image) == 0x40);
const _: () = assert!(offset_of!(LdrDataTableEntry64, full_dll_name) == 0x48);
const _: () = assert!(offset_of!(LdrDataTableEntry64, base_dll_name) == 0x58);
const _: () = assert!(offset_of!(LdrDataTableEntry64, tls_index) == 0x6E);

/// Populate `PEB_LDR_DATA` and a contiguous array of `LDR_DATA_TABLE_ENTRY`
/// structures in user memory via [`VaMem`], linking all 3 doubly-linked lists.
///
/// Layout starting at `ldr_va`:
/// - `ldr_va + 0x00`: `PebLdrData64` (0x58 bytes, padded to 0x60)
/// - `ldr_va + 0x60 + i * 0x78`: `LdrDataTableEntry64` for module `i`
/// - After entries: UTF-16LE buffers for `full_dll_name` and `base_dll_name`.
pub struct LdrModuleDesc<'a> {
    pub dll_base: u64,
    pub entry_point: u64,
    pub size_of_image: u32,
    pub tls_index: u16,
    pub full_name: &'a str,
    pub base_name: &'a str,
}

pub fn write_peb_ldr_data(
    mem: &mut dyn VaMem,
    ldr_va: u64,
    modules: &[LdrModuleDesc<'_>],
) -> KernelResult<usize> {
    let entries_base = ldr_va + 0x60;
    let entry_stride = size_of::<LdrDataTableEntry64>() as u64;
    let mut str_cursor = entries_base + (modules.len() as u64) * entry_stride;

    let head_load = ldr_va + offset_of!(PebLdrData64, in_load_order_module_list) as u64;
    let head_mem = ldr_va + offset_of!(PebLdrData64, in_memory_order_module_list) as u64;
    let head_init = ldr_va + offset_of!(PebLdrData64, in_initialization_order_module_list) as u64;

    let n = modules.len();
    let ldr = if n == 0 {
        PebLdrData64 {
            length: size_of::<PebLdrData64>() as u32,
            initialized: 1,
            in_load_order_module_list: ListEntry64 { flink: head_load, blink: head_load },
            in_memory_order_module_list: ListEntry64 { flink: head_mem, blink: head_mem },
            in_initialization_order_module_list: ListEntry64 { flink: head_init, blink: head_init },
            ..PebLdrData64::default()
        }
    } else {
        let first_e = entries_base;
        let last_e = entries_base + ((n - 1) as u64) * entry_stride;
        PebLdrData64 {
            length: size_of::<PebLdrData64>() as u32,
            initialized: 1,
            in_load_order_module_list: ListEntry64 { flink: first_e, blink: last_e },
            in_memory_order_module_list: ListEntry64 {
                flink: first_e + 0x10,
                blink: last_e + 0x10,
            },
            in_initialization_order_module_list: ListEntry64 {
                flink: first_e + 0x20,
                blink: last_e + 0x20,
            },
            ..PebLdrData64::default()
        }
    };
    let ldr_bytes = unsafe {
        core::slice::from_raw_parts(&ldr as *const PebLdrData64 as *const u8, size_of::<PebLdrData64>())
    };
    mem.write(ldr_va, ldr_bytes)?;

    for (i, m) in modules.iter().enumerate() {
        let cur_e = entries_base + (i as u64) * entry_stride;
        let prev_e = if i == 0 { 0 } else { entries_base + ((i - 1) as u64) * entry_stride };
        let next_e = if i + 1 == n { 0 } else { entries_base + ((i + 1) as u64) * entry_stride };

        let full_va = str_cursor;
        let mut full_bytes = Vec::with_capacity((m.full_name.len() + 1) * 2);
        for u in m.full_name.encode_utf16() {
            full_bytes.extend_from_slice(&u.to_le_bytes());
        }
        full_bytes.extend_from_slice(&0u16.to_le_bytes());
        mem.write(full_va, &full_bytes)?;
        str_cursor += full_bytes.len() as u64;

        let base_va = str_cursor;
        let mut base_bytes = Vec::with_capacity((m.base_name.len() + 1) * 2);
        for u in m.base_name.encode_utf16() {
            base_bytes.extend_from_slice(&u.to_le_bytes());
        }
        base_bytes.extend_from_slice(&0u16.to_le_bytes());
        mem.write(base_va, &base_bytes)?;
        str_cursor += base_bytes.len() as u64;

        // Align next string to 2 bytes (already guaranteed) / 8 bytes.
        str_cursor = (str_cursor + 7) & !7;

        let entry = LdrDataTableEntry64 {
            in_load_order_links: ListEntry64 {
                flink: if i + 1 == n { head_load } else { next_e },
                blink: if i == 0 { head_load } else { prev_e },
            },
            in_memory_order_links: ListEntry64 {
                flink: if i + 1 == n { head_mem } else { next_e + 0x10 },
                blink: if i == 0 { head_mem } else { prev_e + 0x10 },
            },
            in_initialization_order_links: ListEntry64 {
                flink: if i + 1 == n { head_init } else { next_e + 0x20 },
                blink: if i == 0 { head_init } else { prev_e + 0x20 },
            },
            dll_base: m.dll_base,
            entry_point: m.entry_point,
            size_of_image: m.size_of_image,
            _pad0: 0,
            full_dll_name: UnicodeString64 {
                length: (full_bytes.len() - 2) as u16,
                maximum_length: full_bytes.len() as u16,
                _pad: 0,
                buffer: full_va,
            },
            base_dll_name: UnicodeString64 {
                length: (base_bytes.len() - 2) as u16,
                maximum_length: base_bytes.len() as u16,
                _pad: 0,
                buffer: base_va,
            },
            flags: 0x0000_0004 | 0x0008_0000, // LDRP_IMAGE_DLL | LDRP_ENTRY_PROCESSED
            obsolete_load_count: 1,
            tls_index: m.tls_index,
            hash_links_or_pad: 0,
        };
        let eb = unsafe {
            core::slice::from_raw_parts(
                &entry as *const LdrDataTableEntry64 as *const u8,
                size_of::<LdrDataTableEntry64>(),
            )
        };
        mem.write(cur_e, eb)?;
    }

    Ok((str_cursor - ldr_va) as usize)
}

// ---------------------------------------------------------------------------
// API-Set Schema redirector (Windows 10/11 + Wine contracts)
// ---------------------------------------------------------------------------

/// Strip directory prefixes and lowercase ASCII for DLL name matching.
pub fn normalize_dll_name(name: &str) -> String {
    let base = name.rsplit(['\\', '/']).next().unwrap_or(name);
    let mut out = String::with_capacity(base.len() + 4);
    for b in base.bytes() {
        out.push(b.to_ascii_lowercase() as char);
    }
    // Append `.dll` only when the name carries no extension at all;
    // names like `winspool.drv` (imported verbatim by Wine comdlg32)
    // must stay extension-exact or the staged `WINSPOOL.DRV` is missed.
    if !out.contains('.') {
        out.push_str(".dll");
    }
    out
}

/// Resolve Windows 10/11 `api-ms-win-*` / `ext-ms-*` virtual DLL contract names
/// to the concrete host DLL in `C:\Windows\System32\`.
pub fn resolve_api_set(name: &str) -> Option<&'static str> {
    let lower = normalize_dll_name(name);
    let s = lower.as_str();
    if s.starts_with("api-ms-win-crt-") {
        return Some("ucrtbase.dll");
    }
    if s.starts_with("api-ms-win-core-com-")
        || s.starts_with("api-ms-win-core-winrt-")
    {
        return Some("combase.dll");
    }
    if s.starts_with("api-ms-win-core-shlwapi-")
        || s.starts_with("api-ms-win-shlwapi-")
    {
        return Some("shlwapi.dll");
    }
    if s.starts_with("api-ms-win-core-registry-")
        || s.starts_with("api-ms-win-security-")
        || s.starts_with("api-ms-win-eventing-")
    {
        return Some("advapi32.dll");
    }
    if s.starts_with("api-ms-win-core-apiquery-")
        || s.starts_with("api-ms-win-core-debug-")
        || s.starts_with("api-ms-win-core-errorhandling-")
        || s.starts_with("api-ms-win-core-file-")
        || s.starts_with("api-ms-win-core-handle-")
        || s.starts_with("api-ms-win-core-heap-")
        || s.starts_with("api-ms-win-core-interlocked-")
        || s.starts_with("api-ms-win-core-libraryloader-")
        || s.starts_with("api-ms-win-core-localization-")
        || s.starts_with("api-ms-win-core-memory-")
        || s.starts_with("api-ms-win-core-namedpipe-")
        || s.starts_with("api-ms-win-core-processenvironment-")
        || s.starts_with("api-ms-win-core-processthreads-")
        || s.starts_with("api-ms-win-core-profile-")
        || s.starts_with("api-ms-win-core-rtlsupport-")
        || s.starts_with("api-ms-win-core-string-")
        || s.starts_with("api-ms-win-core-synch-")
        || s.starts_with("api-ms-win-core-sysinfo-")
        || s.starts_with("api-ms-win-core-timezone-")
        || s.starts_with("api-ms-win-core-util-")
        || s.starts_with("api-ms-win-core-console-")
        || s.starts_with("api-ms-win-core-datetime-")
        || s.starts_with("api-ms-win-core-fibers-")
        || s.starts_with("api-ms-win-core-io-")
        || s.starts_with("api-ms-win-core-path-")
        || s.starts_with("api-ms-win-core-psapi-")
        || s.starts_with("api-ms-win-core-sysinfo")
        || s.starts_with("api-ms-win-core-version-")
        || s.starts_with("api-ms-win-core-wow64-")
        || s.starts_with("api-ms-win-core-xstate-")
        || s.starts_with("api-ms-win-core-kernel32-")
        || s.starts_with("api-ms-win-core-threadpool-")
        || s.starts_with("api-ms-win-core-largeinteger-")
        || s.starts_with("api-ms-win-core-misc-")
        || s.starts_with("api-ms-win-core-processtopology-")
    {
        return Some("kernelbase.dll");
    }
    if s.starts_with("api-ms-win-downlevel-kernel32-") {
        return Some("kernel32.dll");
    }
    if s.starts_with("api-ms-win-ntuser-") || s.starts_with("ext-ms-win-ntuser-") {
        return Some("user32.dll");
    }
    if s.starts_with("api-ms-win-gdi-") || s.starts_with("ext-ms-win-gdi-") {
        return Some("gdi32.dll");
    }
    if s.starts_with("api-ms-win-shell-") || s.starts_with("ext-ms-win-shell-") {
        return Some("shell32.dll");
    }
    if s.starts_with("ext-ms-win-advapi32-") {
        return Some("advapi32.dll");
    }
    if s.starts_with("api-ms-win-core-sidebyside-") || s.starts_with("api-ms-win-core-job-") {
        return Some("kernel32.dll");
    }
    if s.starts_with("api-ms-win-core-quirks-") || s.starts_with("api-ms-win-core-comm-") {
        return Some("kernelbase.dll");
    }
    None
}

/// Resolve a DLL name through the API-Set redirector, returning the normalized
/// target DLL filename (e.g. `"api-ms-win-crt-stdio-l1-1-0.dll"` → `"ucrtbase.dll"`).
pub fn map_dll_name(name: &str) -> String {
    if let Some(target) = resolve_api_set(name) {
        String::from(target)
    } else {
        normalize_dll_name(name)
    }
}

// ---------------------------------------------------------------------------
// Export forwarder parsing & recursive lookup
// ---------------------------------------------------------------------------

/// Target of a PE export forwarder string (`"DLL.Name"` or `"DLL.#Ordinal"`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ForwardTarget {
    Name { dll: String, symbol: String },
    Ordinal { dll: String, ordinal: u16 },
}

/// Parse a PE export forwarder ASCII string such as `"NTDLL.RtlAllocateHeap"`
/// or `"KERNELBASE.#42"`.
pub fn parse_forwarder(spec: &str) -> Option<ForwardTarget> {
    let dot = spec.find('.')?;
    let dll_part = &spec[..dot];
    let sym_part = &spec[dot + 1..];
    if dll_part.is_empty() || sym_part.is_empty() {
        return None;
    }
    let dll = map_dll_name(dll_part);
    if let Some(ord_str) = sym_part.strip_prefix('#') {
        let ordinal = ord_str.parse::<u16>().ok()?;
        Some(ForwardTarget::Ordinal { dll, ordinal })
    } else {
        Some(ForwardTarget::Name {
            dll,
            symbol: String::from(sym_part),
        })
    }
}

/// Result of looking up an export in a single PE image (either a concrete VA
/// or a forwarder string pointing at another DLL).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ExportLookup {
    Address(u64),
    Forwarded(ForwardTarget),
}

fn read_u16_va(mem: &mut dyn VaMem, va: u64) -> KernelResult<u16> {
    let mut b = [0u8; 2];
    mem.read(va, &mut b)?;
    Ok(u16::from_le_bytes(b))
}

fn read_u32_va(mem: &mut dyn VaMem, va: u64) -> KernelResult<u32> {
    let mut b = [0u8; 4];
    mem.read(va, &mut b)?;
    Ok(u32::from_le_bytes(b))
}

fn read_cstr_va(mem: &mut dyn VaMem, va: u64, max_len: usize) -> KernelResult<String> {
    let mut out = Vec::new();
    let mut cur = va;
    let mut byte = [0u8; 1];
    for _ in 0..max_len {
        mem.read(cur, &mut byte)?;
        if byte[0] == 0 {
            break;
        }
        out.push(byte[0]);
        cur += 1;
    }
    Ok(String::from_utf8_lossy(&out).into_owned())
}

/// Look up an export by name or ordinal in a mapped PE32+ image, detecting
/// forwarded exports (RVA inside `[export_dir.rva, export_dir.rva + export_dir.size)`).
pub fn lookup_export_in_image(
    mem: &mut dyn VaMem,
    base: u64,
    info: &PeInfo,
    symbol: Option<&str>,
    ordinal: Option<u16>,
) -> KernelResult<Option<ExportLookup>> {
    let dir = info.directories[img::DIRECTORY_EXPORT];
    if dir.rva == 0 || dir.size < 40 {
        return Ok(None);
    }
    let exp_va = base + dir.rva as u64;
    let ord_base = read_u32_va(mem, exp_va + 16)?;
    let num_funcs = read_u32_va(mem, exp_va + 20)?;
    let num_names = read_u32_va(mem, exp_va + 24)?;
    let funcs_rva = read_u32_va(mem, exp_va + 28)?;
    let names_rva = read_u32_va(mem, exp_va + 32)?;
    let ords_rva = read_u32_va(mem, exp_va + 36)?;

    let func_idx: Option<u32> = if let Some(target_name) = symbol {
        let mut found = None;
        for i in 0..num_names {
            let name_rva = read_u32_va(mem, base + names_rva as u64 + i as u64 * 4)?;
            let name = read_cstr_va(mem, base + name_rva as u64, 256)?;
            if name == target_name {
                let ord_i = read_u16_va(mem, base + ords_rva as u64 + i as u64 * 2)?;
                found = Some(ord_i as u32);
                break;
            }
        }
        found
    } else if let Some(ord) = ordinal {
        let o = ord as u32;
        if o >= ord_base && o - ord_base < num_funcs {
            Some(o - ord_base)
        } else {
            None
        }
    } else {
        None
    };

    let Some(idx) = func_idx else {
        return Ok(None);
    };
    if idx >= num_funcs {
        return Ok(None);
    }
    let fn_rva = read_u32_va(mem, base + funcs_rva as u64 + idx as u64 * 4)?;
    if fn_rva == 0 {
        return Ok(None);
    }
    // Forwarded export: RVA points to an ASCII string inside the export directory.
    if fn_rva >= dir.rva && fn_rva < dir.rva.saturating_add(dir.size) {
        let fwd_str = read_cstr_va(mem, base + fn_rva as u64, 256)?;
        if let Some(target) = parse_forwarder(&fwd_str) {
            return Ok(Some(ExportLookup::Forwarded(target)));
        }
        return Err(NtStatus::INVALID_IMAGE_FORMAT);
    }
    Ok(Some(ExportLookup::Address(base + fn_rva as u64)))
}

/// Resolve an export recursively across loaded modules, following forwarders up
/// to `max_depth` hops (cycle-safe).
pub fn resolve_export_recursive<F>(
    start_dll: &str,
    symbol: Option<&str>,
    ordinal: Option<u16>,
    max_depth: usize,
    mut lookup_single: F,
) -> Option<u64>
where
    F: FnMut(&str, Option<&str>, Option<u16>) -> Option<ExportLookup>,
{
    let mut cur_dll = map_dll_name(start_dll);
    let mut cur_sym = symbol.map(String::from);
    let mut cur_ord = ordinal;
    for _ in 0..=max_depth {
        match lookup_single(&cur_dll, cur_sym.as_deref(), cur_ord)? {
            ExportLookup::Address(va) => return Some(va),
            ExportLookup::Forwarded(ForwardTarget::Name { dll, symbol }) => {
                cur_dll = dll;
                cur_sym = Some(symbol);
                cur_ord = None;
            }
            ExportLookup::Forwarded(ForwardTarget::Ordinal { dll, ordinal }) => {
                cur_dll = dll;
                cur_sym = None;
                cur_ord = Some(ordinal);
            }
        }
    }
    None
}

// ---------------------------------------------------------------------------
// Import & Delay-Load Import descriptor parsing
// ---------------------------------------------------------------------------

/// Parsed import module dependency (regular or delay-load).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ImportedModule {
    pub dll_name: String,
    pub delay_load: bool,
    pub entries: Vec<ImportEntry>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ImportEntry {
    ByName { iat_rva: u32, hint: u16, name: String },
    ByOrdinal { iat_rva: u32, ordinal: u16 },
}

fn read_u64_va(mem: &mut dyn VaMem, va: u64) -> KernelResult<u64> {
    let mut b = [0u8; 8];
    mem.read(va, &mut b)?;
    Ok(u64::from_le_bytes(b))
}

/// Collect all PE32+ imports (both `DIRECTORY_IMPORT` and `DIRECTORY_DELAY_IMPORT`)
/// from a mapped image.
pub fn collect_imports(
    mem: &mut dyn VaMem,
    base: u64,
    info: &PeInfo,
) -> KernelResult<Vec<ImportedModule>> {
    let mut out = Vec::new();
    let imp_dir = info.directories[img::DIRECTORY_IMPORT];
    if imp_dir.rva != 0 && imp_dir.size >= 20 {
        let mut off = 0u32;
        while off + 20 <= imp_dir.size {
            let desc_va = base + imp_dir.rva as u64 + off as u64;
            let oft = read_u32_va(mem, desc_va)?;
            let name_rva = read_u32_va(mem, desc_va + 12)?;
            let ft = read_u32_va(mem, desc_va + 16)?;
            if oft == 0 && name_rva == 0 && ft == 0 {
                break;
            }
            let dll_name = read_cstr_va(mem, base + name_rva as u64, 256)?;
            let lookup_rva = if oft != 0 { oft } else { ft };
            let mut entries = Vec::new();
            let mut idx = 0u32;
            loop {
                let thunk = read_u64_va(mem, base + lookup_rva as u64 + idx as u64 * 8)?;
                if thunk == 0 {
                    break;
                }
                let iat_rva = ft + idx * 8;
                if (thunk & (1u64 << 63)) != 0 {
                    entries.push(ImportEntry::ByOrdinal {
                        iat_rva,
                        ordinal: (thunk & 0xFFFF) as u16,
                    });
                } else {
                    let hn_rva = (thunk & 0x7FFF_FFFF) as u32;
                    let hint = read_u16_va(mem, base + hn_rva as u64)?;
                    let name = read_cstr_va(mem, base + hn_rva as u64 + 2, 256)?;
                    entries.push(ImportEntry::ByName { iat_rva, hint, name });
                }
                idx += 1;
            }
            out.push(ImportedModule {
                dll_name,
                delay_load: false,
                entries,
            });
            off += 20;
        }
    }

    // Delay-load imports (IMAGE_DELAYLOAD_DESCRIPTOR = 32 bytes).
    let dly_dir = info.directories[DIRECTORY_DELAY_IMPORT];
    if dly_dir.rva != 0 && dly_dir.size >= 32 {
        let mut off = 0u32;
        while off + 32 <= dly_dir.size {
            let desc_va = base + dly_dir.rva as u64 + off as u64;
            let attrs = read_u32_va(mem, desc_va)?;
            let name_rva = read_u32_va(mem, desc_va + 4)?;
            let iat_rva_base = read_u32_va(mem, desc_va + 12)?;
            let int_rva_base = read_u32_va(mem, desc_va + 16)?;
            if name_rva == 0 {
                break;
            }
            // Only handle RVA-based delay descriptors (attrs & 1 != 0), standard on PE32+.
            if (attrs & 1) != 0 && int_rva_base != 0 && iat_rva_base != 0 {
                let dll_name = read_cstr_va(mem, base + name_rva as u64, 256)?;
                let mut entries = Vec::new();
                let mut idx = 0u32;
                loop {
                    let thunk = read_u64_va(mem, base + int_rva_base as u64 + idx as u64 * 8)?;
                    if thunk == 0 {
                        break;
                    }
                    let iat_rva = iat_rva_base + idx * 8;
                    if (thunk & (1u64 << 63)) != 0 {
                        entries.push(ImportEntry::ByOrdinal {
                            iat_rva,
                            ordinal: (thunk & 0xFFFF) as u16,
                        });
                    } else {
                        let hn_rva = (thunk & 0x7FFF_FFFF) as u32;
                        let hint = read_u16_va(mem, base + hn_rva as u64)?;
                        let name = read_cstr_va(mem, base + hn_rva as u64 + 2, 256)?;
                        entries.push(ImportEntry::ByName { iat_rva, hint, name });
                    }
                    idx += 1;
                }
                out.push(ImportedModule {
                    dll_name,
                    delay_load: true,
                    entries,
                });
            }
            off += 32;
        }
    }
    Ok(out)
}

/// Extract list of imported DLL names from raw PE header + file slice (or
/// mapped image) without resolving IAT slots yet.
pub fn parse_pe_header_streaming(header_bytes: &[u8]) -> KernelResult<PeInfo> {
    parse_pe(header_bytes)
}

/// Helper to read a file-backed byte range using `PeInfo` section table.
pub fn rva_to_file_offset(info: &PeInfo, rva: u32) -> Option<u32> {
    rva_to_offset(info, rva.into()).ok().map(|v| v as u32)
}

// ---------------------------------------------------------------------------
// x64 .pdata RUNTIME_FUNCTION lookup
// ---------------------------------------------------------------------------

/// `RUNTIME_FUNCTION` (12 bytes, winnt.h).
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct RuntimeFunction {
    pub begin_address: u32,
    pub end_address: u32,
    pub unwind_info_address: u32,
}

const _: () = assert!(size_of::<RuntimeFunction>() == 12);

/// Binary-search a module's `.pdata` table for the `RUNTIME_FUNCTION` covering `rva`.
pub fn lookup_runtime_function(
    mem: &mut dyn VaMem,
    base: u64,
    info: &PeInfo,
    control_pc: u64,
) -> Option<RuntimeFunction> {
    if control_pc < base || control_pc >= base + info.size_of_image as u64 {
        return None;
    }
    let dir = info.directories[DIRECTORY_EXCEPTION];
    if dir.rva == 0 || dir.size < 12 {
        return None;
    }
    let rva = (control_pc - base) as u32;
    let count = (dir.size / 12) as usize;
    let mut lo = 0usize;
    let mut hi = count;
    while lo < hi {
        let mid = lo + (hi - lo) / 2;
        let off = base + dir.rva as u64 + (mid as u64) * 12;
        let begin = read_u32_va(mem, off).ok()?;
        let end = read_u32_va(mem, off + 4).ok()?;
        if rva < begin {
            hi = mid;
        } else if rva >= end {
            lo = mid + 1;
        } else {
            let unwind = read_u32_va(mem, off + 8).ok()?;
            return Some(RuntimeFunction {
                begin_address: begin,
                end_address: end,
                unwind_info_address: unwind,
            });
        }
    }
    None
}

// ---------------------------------------------------------------------------
// Topological DllMain initialization order (leaves first, root last)
// ---------------------------------------------------------------------------

/// Compute cycle-safe topological initialization order for a dependency graph.
/// `deps[i]` lists indices of modules that module `i` depends on.
/// Output puts leaves first and the root module (`0`) last.
pub fn topological_init_order(deps: &[Vec<usize>]) -> Vec<usize> {
    let n = deps.len();
    let mut state = alloc::vec![0u8; n]; // 0=unvisited, 1=visiting, 2=done
    let mut order = Vec::with_capacity(n);

    fn dfs(i: usize, deps: &[Vec<usize>], state: &mut [u8], order: &mut Vec<usize>) {
        if state[i] != 0 {
            return;
        }
        state[i] = 1;
        for &d in &deps[i] {
            if d < deps.len() {
                dfs(d, deps, state, order);
            }
        }
        state[i] = 2;
        order.push(i);
    }

    for i in 0..n {
        dfs(i, deps, &mut state, &mut order);
    }
    order
}

#[cfg(test)]
mod tests {
    use super::*;

    struct FlatMem {
        base: u64,
        data: Vec<u8>,
    }

    impl VaMem for FlatMem {
        fn read(&mut self, va: u64, buf: &mut [u8]) -> KernelResult<()> {
            let off = (va - self.base) as usize;
            if off + buf.len() > self.data.len() {
                return Err(NtStatus::ACCESS_VIOLATION);
            }
            buf.copy_from_slice(&self.data[off..off + buf.len()]);
            Ok(())
        }
        fn write(&mut self, va: u64, data: &[u8]) -> KernelResult<()> {
            let off = (va - self.base) as usize;
            if off + data.len() > self.data.len() {
                return Err(NtStatus::ACCESS_VIOLATION);
            }
            self.data[off..off + data.len()].copy_from_slice(data);
            Ok(())
        }
    }

    #[test]
    fn api_set_redirection() {
        assert_eq!(
            resolve_api_set("api-ms-win-crt-runtime-l1-1-0.dll"),
            Some("ucrtbase.dll")
        );
        assert_eq!(
            resolve_api_set("API-MS-WIN-CORE-HEAP-L1-1-0.DLL"),
            Some("kernelbase.dll")
        );
        assert_eq!(
            resolve_api_set("api-ms-win-security-base-l1-1-0.dll"),
            Some("advapi32.dll")
        );
        assert_eq!(
            resolve_api_set("api-ms-win-core-com-l1-1-0.dll"),
            Some("combase.dll")
        );
        assert_eq!(resolve_api_set("kernel32.dll"), None);
        assert_eq!(map_dll_name("api-ms-win-crt-stdio-l1-1-0"), "ucrtbase.dll");
        // Extension-carrying names stay verbatim (Wine comdlg32 imports
        // `winspool.drv`, staged as WINSPOOL.DRV; appending `.dll` missed it).
        assert_eq!(map_dll_name("winspool.drv"), "winspool.drv");
        assert_eq!(map_dll_name("WINSPOOL.DRV"), "winspool.drv");
        assert_eq!(map_dll_name("NTDLL"), "ntdll.dll");
    }

    #[test]
    fn forwarder_parsing_and_recursive_resolution() {
        assert_eq!(
            parse_forwarder("NTDLL.RtlAllocateHeap"),
            Some(ForwardTarget::Name {
                dll: String::from("ntdll.dll"),
                symbol: String::from("RtlAllocateHeap"),
            })
        );
        assert_eq!(
            parse_forwarder("KERNELBASE.#42"),
            Some(ForwardTarget::Ordinal {
                dll: String::from("kernelbase.dll"),
                ordinal: 42,
            })
        );
        // Simulate kernel32!HeapAlloc -> ntdll.RtlAllocateHeap -> 0x7FF6_0000_1234
        let addr = resolve_export_recursive("kernel32.dll", Some("HeapAlloc"), None, 8, |dll, sym, ord| {
            match (dll, sym, ord) {
                ("kernel32.dll", Some("HeapAlloc"), None) => Some(ExportLookup::Forwarded(
                    parse_forwarder("NTDLL.RtlAllocateHeap").unwrap(),
                )),
                ("ntdll.dll", Some("RtlAllocateHeap"), None) => {
                    Some(ExportLookup::Address(0x7FF6_0000_1234))
                }
                _ => None,
            }
        });
        assert_eq!(addr, Some(0x7FF6_0000_1234));

        // Cycle protection
        let cyc = resolve_export_recursive("a.dll", Some("Loop"), None, 4, |dll, sym, _| {
            match (dll, sym) {
                ("a.dll", Some("Loop")) => Some(ExportLookup::Forwarded(parse_forwarder("b.Loop").unwrap())),
                ("b.dll", Some("Loop")) => Some(ExportLookup::Forwarded(parse_forwarder("a.Loop").unwrap())),
                _ => None,
            }
        });
        assert_eq!(cyc, None);
    }

    #[test]
    fn peb_ldr_doubly_linked_list_integrity() {
        let mut mem = FlatMem { base: 0x10_0000, data: alloc::vec![0u8; 0x1000] };
        let mods = [
            LdrModuleDesc {
                dll_base: 0x1_4000_0000,
                entry_point: 0x1_4000_1000,
                size_of_image: 0x5000,
                tls_index: 0,
                full_name: "C:\\app.exe",
                base_name: "app.exe",
            },
            LdrModuleDesc {
                dll_base: 0x7FF6_0000_0000,
                entry_point: 0x7FF6_0000_1000,
                size_of_image: 0x20000,
                tls_index: 1,
                full_name: "C:\\Windows\\System32\\ntdll.dll",
                base_name: "ntdll.dll",
            },
        ];
        let used = write_peb_ldr_data(&mut mem, 0x10_0000, &mods).unwrap();
        assert!(used > 0x100);
        // Walk InLoadOrderModuleList forward and count == 2
        let head = 0x10_0010u64;
        let mut cur = read_u64_va(&mut mem, head).unwrap();
        let mut seen = Vec::new();
        while cur != head {
            let base = read_u64_va(&mut mem, cur + 0x30).unwrap();
            seen.push(base);
            cur = read_u64_va(&mut mem, cur).unwrap();
        }
        assert_eq!(seen, alloc::vec![0x1_4000_0000, 0x7FF6_0000_0000]);
        // Walk backward
        let mut cur_b = read_u64_va(&mut mem, head + 8).unwrap();
        let mut seen_b = Vec::new();
        while cur_b != head {
            seen_b.push(read_u64_va(&mut mem, cur_b + 0x30).unwrap());
            cur_b = read_u64_va(&mut mem, cur_b + 8).unwrap();
        }
        assert_eq!(seen_b, alloc::vec![0x7FF6_0000_0000, 0x1_4000_0000]);
    }

    #[test]
    fn topological_init_order_leaves_first_and_cycle_safe() {
        // 0=app.exe -> [1=a.dll, 2=ntdll.dll]; 1=a.dll -> [3=b.dll, 2=ntdll.dll]; 3=b.dll -> [2]
        let deps = alloc::vec![
            alloc::vec![1, 2],
            alloc::vec![3, 2],
            alloc::vec![],
            alloc::vec![2],
        ];
        let order = topological_init_order(&deps);
        assert_eq!(order, alloc::vec![2, 3, 1, 0]);
        // Cycle: 0 -> [1], 1 -> [0]
        let cyc = topological_init_order(&alloc::vec![alloc::vec![1], alloc::vec![0]]);
        assert_eq!(cyc.len(), 2);
    }

    #[test]
    fn kuser_shared_data_init_and_update() {
        let mut page = [0u8; 4096];
        init_kuser_shared_data(&mut page, 65536, 1, 10_000_000, 0x1234_5678);
        assert_eq!(page[kusd::NT_MAJOR_VERSION], 10);
        assert_eq!(page[kusd::PRODUCT_TYPE_IS_VALID], 1);
        update_kuser_shared_data_time(&mut page, 5000, 50_000_000, 133_000_000_000_000_000);
        let tick_lo = u32::from_le_bytes(page[kusd::TICK_COUNT..kusd::TICK_COUNT + 4].try_into().unwrap());
        assert_eq!(tick_lo, 500);
    }
}
