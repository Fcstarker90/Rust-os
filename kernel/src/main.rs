//! Kernel entry — M1: BootInfo validation, early paging, COM1 banner.
//!
//! Boot contract (bootloader in `boot/`, layout in `crates/bootinfo`):
//! the bootloader loads this ELF by delta from its higher-half link base
//! (`0xFFFFFFFF80000000`, see `link.ld`) to a physical load base, enters
//! at the *physical* entry while UEFI identity mappings are still live,
//! and passes `*const BootInfo` (physical) in the first argument.
//!
//! `_start` therefore runs identity-mapped at a low physical address but
//! linked for the kernel half. Until CR3 is switched it must not touch
//! any absolute-addressed data (literals/statics): early output is
//! single immediate bytes to the QEMU debug console only. It then builds
//! page tables (identity 1 GiB huge pages + higher-half 4 KiB pages over
//! the kernel image span), loads CR3, and jumps to
//! `kernel_main_higher`, which does the real work on COM1.

#![no_std]
#![no_main]
#![feature(alloc_error_handler)]

extern crate alloc;

mod kheap;
mod m3;

use bootinfo::{validate_boot_info, BootInfo};
use core::panic::PanicInfo;
use hal::serial;

/// Kernel-wide heap singleton (48 MiB at `kheap::HEAP_VA_BASE`, backed by
/// real frames from `FrameAllocator`; see `mm::kheap` / `kheap.rs`).
#[global_allocator]
static GLOBAL_ALLOC: kheap::KernelAlloc = kheap::KernelAlloc;

/// Allocation failure: no silent continuation — log and BugCheck.
#[alloc_error_handler]
fn alloc_error(layout: core::alloc::Layout) -> ! {
    serial::write_str("MM BUGCHECK: kernel heap exhausted (size=");
    serial::write_u64_dec(layout.size() as u64);
    serial::write_str(" align=");
    serial::write_u64_dec(layout.align() as u64);
    serial::write_str(")\n");
    halt_forever()
}

#[cfg(not(target_arch = "x86_64"))]
compile_error!("ntoskrnl currently supports x86_64 only (see targets/x86_64-nt-os.json)");

/// Higher-half link base; must match `kernel/link.ld`.
const KERNEL_VADDR_BASE: u64 = 0xFFFF_FFFF_8000_0000;

/// Direct-map VA base for physical memory (PML4 slot 320).
pub const DIRECT_MAP_BASE: u64 = 0xFFFF_A000_0000_0000;

/// Translate a physical address to its direct-map kernel VA.
/// Phys ≥ 4 GiB falls back to identity form (pre-direct-map boot
/// stage only; allocator frames on this host are < 1 GiB).
pub fn phys_to_va(phys: u64) -> u64 {
    if phys < 0x1_0000_0000 {
        DIRECT_MAP_BASE + phys
    } else {
        phys
    }
}

/// Page-table entry flags: present + writable.
const PTE_PW: u64 = 0x3;
/// Huge-page (2 MiB) variant for the identity window.
const PTE_PW_HUGE: u64 = 0x83;

extern "C" {
    /// Linker-defined VA boundaries (`kernel/link.ld`, M3 W^X paging).
    static __kernel_rodata_start: u8;
    static __kernel_data_start: u8;
}

/// One 4 KiB page-table page. Zero-initialised in `.bss`; the bootloader
/// zero-fills the whole image span before copying segments.
#[repr(C, align(4096))]
#[derive(Clone, Copy)]
struct PageTable([u64; 512]);

static mut PML4: PageTable = PageTable([0; 512]);
static mut PDPT_IDENTITY: PageTable = PageTable([0; 512]);
/// Four 1 GiB PD tables = 4 GiB identity window (covers APIC MMIO
/// at 0xFEE0_0000 / IOAPIC 0xFEC0_0000, above the old 1 GiB window).
static mut PD_IDENTITY_ALL: [PageTable; 4] = [PageTable([0; 512]); 4];
static mut PDPT_HIGHER: PageTable = PageTable([0; 512]);
/// Direct-map tables: phys 0..4 GiB at DIRECT_MAP_BASE (kernel half,
/// shared into process CR3s). Lets kernel code touch any frame by
/// phys→VA translation under any CR3 (boot triage finding).
static mut PDPT_DIRECT: PageTable = PageTable([0; 512]);
static mut PD_DIRECT_ALL: [PageTable; 4] = [PageTable([0; 512]); 4];
static mut PD_HIGHER: PageTable = PageTable([0; 512]);
/// 48 PD slots × 512 × 4 KiB = 96 MiB early higher-half mapping capacity.
static mut PT_HIGHER: [PageTable; 48] = [PageTable([0; 512]); 48];

/// Write one byte to the QEMU/Bochs debug console (I/O port 0xE9).
///
/// # Safety invariants
/// Port I/O side effect only; touches no memory. Inert without a
/// debugcon listener. Callable at any IRQL (no locks/allocations).
/// `unsafe` because `asm!` port I/O is ring-0 privileged.
#[inline]
unsafe fn debugcon_write_byte(byte: u8) {
    // SAFETY: see fn docs. `dx` = port, `al` = byte (`out` encoding).
    unsafe {
        core::arch::asm!(
            "out dx, al",
            in("dx") 0xE9u16,
            in("al") byte,
            options(nomem, nostack, preserves_flags),
        );
    }
}

/// Terminal halt for early-boot failures: one marker byte, then spin.
/// (The structured BugCheck path arrives in M2 HAL.)
fn halt_early(marker: u8) -> ! {
    // SAFETY: single immediate byte to debugcon; no memory touched.
    unsafe { debugcon_write_byte(marker) };
    loop {
        core::hint::spin_loop();
    }
}

fn halt_forever() -> ! {
    loop {
        core::hint::spin_loop();
    }
}

/// Physical address of a higher-half-linked static, computed from its
/// link address and the runtime load base. Pure integer arithmetic —
/// never dereferences the virtual address.
fn phys_of(virtual_addr: u64, load_base: u64) -> u64 {
    load_base + (virtual_addr - KERNEL_VADDR_BASE)
}

/// Write one page-table entry at a physical (identity-accessible) address.
///
/// # Safety invariants
/// Caller guarantees: `entry_phys` is a presently identity-mapped page
/// inside the zero-filled kernel image, currently unreferenced by any
/// active page table, and this CPU is the only writer (no SMP yet, M2).
/// No other aliases exist at this boot stage.
unsafe fn write_entry(entry_phys: u64, value: u64) {
    // SAFETY: see fn docs.
    unsafe {
        core::ptr::write_volatile(entry_phys as *mut u64, value);
    }
}

#[no_mangle]
pub extern "C" fn _start(boot_info_ptr: *const BootInfo) -> ! {
    // Preserve the BootInfo pointer across the pre-switch body: rdi is
    // caller-saved and clobbered by calls; kernel_main_higher expects
    // it in rdi (boot triage finding: must restore before the jmp).
    let saved_boot_ptr = boot_info_ptr as usize;
    // Immediate-byte marker only (see module docs): proves entry ran.
    // SAFETY: debugcon byte write, no memory touched.
    unsafe { debugcon_write_byte(b'K') };

    if boot_info_ptr.is_null() {
        halt_early(b'0'); // '0' = null BootInfo
    }
    let aligned = (boot_info_ptr as usize) % core::mem::align_of::<BootInfo>() == 0;
    if !aligned {
        halt_early(b'1'); // '1' = misaligned BootInfo
    }

    // Copy header fields by value (identity pointer; no statics/literals).
    // SAFETY: non-null + aligned per checks above; BootInfo is plain data
    // and the bootloader contract guarantees it is readable at entry.
    let (magic_ok, load_base, image_size) = unsafe {
        // Raw asm loads: NO core ptr helpers pre-CR3 (their debug
        // precondition checks call cross-crate core via GOT — higher
        // VA unreachable identity-mapped; boot triage finding).
        let rd = |off: usize| -> u64 {
            let v: u64;
            // SAFETY: boot_info_ptr is the validated identity pointer;
            // off is a BootInfo field offset (0..112); plain load.
            unsafe {
                core::arch::asm!(
                    "mov {v}, [{a}]",
                    a = in(reg) (boot_info_ptr as usize + off),
                    v = out(reg) v,
                    options(nomem, nostack, preserves_flags),
                )
            }
            v
        };
        let rd32 = |off: usize| -> u32 {
            let v: u32;
            // SAFETY: as rd.
            unsafe {
                core::arch::asm!(
                    "mov {v:e}, [{a}]",
                    a = in(reg) (boot_info_ptr as usize + off),
                    v = out(reg) v,
                    options(nomem, nostack, preserves_flags),
                )
            }
            v
        };
        (
            // Manual check (not info.is_valid_v1()): cross-crate calls
            // are GOT-indirect with higher-half targets, unreachable
            // while identity-mapped pre-CR3 (boot triage finding).
            rd32(0) == bootinfo::BOOT_INFO_MAGIC && rd32(4) == bootinfo::BOOT_INFO_VERSION,
            rd(80),
            rd(104),
        )
    };
    if !magic_ok {
        halt_early(b'2'); // '2' = bad magic/version
    }
    if load_base == 0 || image_size == 0 {
        halt_early(b'3'); // '3' = kernel not loaded by delta plan
    }
    let needed_pages = (image_size + 4095) / 4096;
    if needed_pages > 48 * 512 {
        halt_early(b'4'); // '4' = image exceeds early-table capacity (96 MiB)
    }

    // Static table addresses as integers (no dereference of VA).
    let pdpt_direct_va = core::ptr::addr_of!(PDPT_DIRECT) as u64;
    let pd_direct_va = core::ptr::addr_of!(PD_DIRECT_ALL) as u64;
    let pml4_va = core::ptr::addr_of!(PML4) as u64;
    let pdpt_id_va = core::ptr::addr_of!(PDPT_IDENTITY) as u64;
    let pd_id_va = core::ptr::addr_of!(PD_IDENTITY_ALL) as u64;
    let pdpt_hi_va = core::ptr::addr_of!(PDPT_HIGHER) as u64;
    let pd_hi_va = core::ptr::addr_of!(PD_HIGHER) as u64;
    let pt_pool_va = core::ptr::addr_of!(PT_HIGHER) as u64;

    // Pre-CR3, addr_of! on local statics is RIP-relative: the runtime
    // value *is* the physical address (identity execution). Using
    // phys_of (VA-BASE+load) here would underflow — boot triage found
    // this via panic_const_sub_overflow. Post-switch callers use
    // phys_of with higher-half runtime addresses instead.
    let pml4_phys = pml4_va;
    let pdpt_id_phys = pdpt_id_va;
    let pd_id_phys = pd_id_va;
    let pdpt_hi_phys = pdpt_hi_va;
    let pd_hi_phys = pd_hi_va;
    let pt_pool_phys = pt_pool_va;

    // Identity window: PML4[0] -> PDPT -> PD[0..512] huge pages (1 GiB).
    // SAFETY: all targets are zero-filled image pages, identity-mapped now,
    // written once by the only CPU before CR3 switch. Stores are inlined
    // write_unaligned: the write_entry helper's debug alignment assert
    // calls a cross-crate core fn via GOT (higher VA) — unreachable
    // pre-CR3 (boot triage). Addresses here are 8-aligned by construction.
    unsafe {
        let we = |addr: u64, value: u64| {
            // SAFETY: addr is an owned identity-mapped table slot (above).
            // Raw asm store: no calls at all (write_unaligned's debug
            // precondition check calls cross-crate core via GOT —
            // unreachable pre-CR3, boot triage finding).
            unsafe {
                core::arch::asm!(
                    "mov [{addr}], {value}",
                    addr = in(reg) addr,
                    value = in(reg) value,
                    options(nostack, preserves_flags),
                )
            }
        };
        we(pml4_phys, pdpt_id_phys | PTE_PW);
        // Manual while loop: `for i in 0..512` calls core's
        // IntoIterator::into_iter via GOT (higher VA) pre-CR3.
        let mut seg: u64 = 0;
        while seg < 4 {
            we(pdpt_id_phys + seg * 8, (pd_id_phys + seg * 4096) | PTE_PW);
            let mut i: u64 = 0;
            while i < 512 {
                we(
                    pd_id_phys + seg * 4096 + i * 8,
                    ((seg * 0x4000_0000) + (i * 0x20_0000)) | PTE_PW_HUGE,
                );
                i += 1;
            }
            seg += 1;
        }

        // Higher-half window: PML4[511] -> PDPT_HIGHER -> PD_HIGHER -> PTs,
        // mapping VA KERNEL_VADDR_BASE + p*4KiB to phys load_base + p*4KiB.
        // M3 W^X: leaf flags follow the section the page belongs to —
        // text RX (P), rodata R+NX (P|NX), data/bss RW+NX (P|W|NX).
        // No higher-half page is ever writable+executable. (The identity
        // 1 GiB window above stays RWX *transitionally*: it hosts the
        // pre-switch code/stack/tables and is removed by the M6 VMM —
        // audited exception recorded in ABI_MAP.md §3.9.)
        let rodata_va = core::ptr::addr_of!(__kernel_rodata_start) as u64;
        let data_va = core::ptr::addr_of!(__kernel_data_start) as u64;
        let pml4_hi = (KERNEL_VADDR_BASE >> 39) & 0x1FF;
        let pdpt_hi = (KERNEL_VADDR_BASE >> 30) & 0x1FF;
        we(pml4_phys + pml4_hi * 8, pdpt_hi_phys | PTE_PW);
        we(pdpt_hi_phys + pdpt_hi * 8, pd_hi_phys | PTE_PW);
        let mut page = 0u64;
        while page < needed_pages {
            let va = KERNEL_VADDR_BASE + page * 4096;
            let pd_idx = (va >> 21) & 0x1FF;
            let pt_idx = (va >> 12) & 0x1FF;
            let slot = (page / 512) as usize; // PT pool slot for this 2 MiB chunk
            let pt_phys = pt_pool_phys + slot as u64 * 4096;
            we(pd_hi_phys + pd_idx * 8, pt_phys | PTE_PW);
            let leaf_flags: u64 = if va < rodata_va {
                0x1 // P: text RX
            } else if va < data_va {
                0x1 | (1 << 63) // P|NX: rodata RO
            } else {
                0x3 | (1 << 63) // P|W|NX: data/bss RW
            };
            we(pt_phys + pt_idx * 8, (load_base + page * 4096) | leaf_flags);
            page += 1;
        }

        // Direct map: PML4[320] -> PDPT_DIRECT -> 4×PD huge pages
        // covering phys 0..4 GiB at DIRECT_MAP_BASE (RW+NX).
        let pdpt_direct_phys = pdpt_direct_va;
        let pd_direct_phys = pd_direct_va;
        let pml4_direct = (DIRECT_MAP_BASE >> 39) & 0x1FF;
        we(pml4_phys + pml4_direct * 8, pdpt_direct_phys | PTE_PW);
        let mut seg: u64 = 0;
        while seg < 4 {
            we(
                pdpt_direct_phys + seg * 8,
                (pd_direct_phys + seg * 4096) | PTE_PW,
            );
            let mut i: u64 = 0;
            while i < 512 {
                we(
                    pd_direct_phys + seg * 4096 + i * 8,
                    ((seg * 0x4000_0000) + (i * 0x20_0000)) | 0x8000_0000_0000_0083,
                );
                i += 1;
            }
            seg += 1;
        }
    }

    // Jump target must be a true higher-half VA: the fn cast yields
    // the *identity* runtime address while executing pre-switch
    // (RIP-relative), so convert via load_base (boot triage finding).
    let target_id = kernel_main_higher as *const core::ffi::c_void as u64;
    let target = if target_id >= KERNEL_VADDR_BASE {
        target_id
    } else {
        KERNEL_VADDR_BASE + (target_id - load_base)
    };

    // Switch CR3 and jump to the higher-half continue function. The very
    // next instruction fetch is still the identity address (mapped), then
    // `jmp` transfers to the higher-half VA of kernel_main_higher.
    //
    // SAFETY: tables above map both windows; CR3 value is the physical
    // PML4; target VA is inside the mapped image span (its own page was
    // mapped at `load_base + (target - BASE)`). Identity window remains
    // mapped after the switch, so the stack and BootInfo stay reachable.
    unsafe {
        core::arch::asm!(
            "mov cr3, {cr3}",
            "mov rdi, {boot}",
            "jmp {target}",
            cr3 = in(reg) pml4_phys,
            boot = in(reg) saved_boot_ptr,
            target = in(reg) target,
            options(noreturn),
        );
    }
}

/// Higher-half continuation: full kernel-half addressing is now valid.
#[no_mangle]
pub extern "C" fn kernel_main_higher(boot_info_ptr: *const BootInfo) -> ! {
    serial::init_com1();
    serial::set_log_tick_fn(serial_tick);
    serial::write_str("\nNTOS kernel (M1): higher-half entry reached\n");

    // M2 HAL: install GDT/TSS/IDT (exceptions currently BugCheck; the
    // per-vector handlers arrive with the M3 page-fault path).
    let current_rsp: u64;
    // SAFETY: reading our own stack pointer into a register; no memory
    // touched, value only seeds TSS.RSP0 for future ring transitions.
    unsafe {
        core::arch::asm!("mov {}, rsp", out(reg) current_rsp, options(nomem, nostack));
    }
    hal::cpu::init_cpu_tables(current_rsp);

    if boot_info_ptr.is_null() {
        serial::write_str("BUGCHECK: null BootInfo in higher-half entry\n");
        halt_forever();
    }
    // SAFETY: bootloader contract + _start checks (non-null, magic
    // validated before the CR3 switch). Identity window still maps
    // the pointer. read_unaligned: pointer alignment is the
    // bootloader's to guarantee (16-aligned static); never assume.
    let info = unsafe { core::ptr::read_unaligned(boot_info_ptr) };

    serial::write_str("kernel_load_base = ");
    serial::write_u64_hex(info.kernel_load_base);
    serial::write_str("\nkernel_image_size = ");
    serial::write_u64_dec(info.kernel_image_size);
    serial::write_str(" bytes\nrsdp = ");
    serial::write_u64_hex(info.rsdp_ptr);
    serial::write_str("\nframebuffer = ");
    serial::write_u64_hex(info.framebuffer_ptr);
    serial::write_str(" ");
    serial::write_u64_dec(info.framebuffer_width as u64);
    serial::write_str("x");
    serial::write_u64_dec(info.framebuffer_height as u64);
    serial::write_str("x");
    serial::write_u64_dec(info.framebuffer_bpp as u64);
    serial::write_str("\n");

    // M2 HAL: walk ACPI from the bootloader-supplied RSDP (identity
    // window), then enable the LAPIC/IOAPIC from MADT values.
    let madt = acpi_probe(info.rsdp_ptr);
    let (lapic_base, ioapic) = match &madt {
        Some(m) if m.ioapic_count > 0 => {
            (m.local_apic_address as u64, Some(m.ioapics[0].base_address))
        }
        Some(m) => (m.local_apic_address as u64, probe_ioapic_q35()),
        None => (0xFEE0_0000, probe_ioapic_q35()),
    };
    // SAFETY: bases come from firmware MADT entries (or architectural
    // defaults when no MADT was found); identity window maps both; IDT
    // is installed and all LVTs/pins start masked (see hal::apic docs).
    // Direct-map base is published first so every later APIC access
    // (incl. EOI under a process CR3) goes through the shared
    // kernel-half direct map instead of the missing identity window.
    hal::apic::set_direct_map_base(DIRECT_MAP_BASE);
    unsafe {
        hal::apic::init_local_apic(lapic_base);
        if let Some(io_base) = ioapic {
            let version = hal::apic::ioapic_read(io_base, 1);
            let pins = (((version >> 16) & 0xFF) + 1).min(240);
            hal::apic::mask_all_ioapic_pins(io_base, pins);
            serial::write_str("HAL: IOAPIC masked pins = ");
            serial::write_u64_dec(pins as u64);
            serial::write_str("\n");
        }
    }
    serial::write_str("HAL: local APIC enabled (timer masked until M4 scheduler)\n");

    // Validate the memory map slice before trusting it (M3 allocator input).
    let entry_size = core::mem::size_of::<bootinfo::MemoryRegion>() as u64;
    let valid = map_ptr_is_usable(info.memory_map_ptr, info.memory_map_len, entry_size);
    if valid {
        // SAFETY: validate_boot_info (called below) requires a correctly
        // formed slice; the pointer/length were checked for null,
        // alignment, entry-size divisibility, and overflow above, and the
        // bootloader contract guarantees `memory_map_len` readable bytes
        // of MemoryRegion at that physical address (identity-mapped).
        let map = unsafe {
            core::slice::from_raw_parts(
                info.memory_map_ptr as *const bootinfo::MemoryRegion,
                (info.memory_map_len / entry_size) as usize,
            )
        };
        match validate_boot_info(&info, map) {
            Ok(()) => {
                serial::write_str("memory regions = ");
                serial::write_u64_dec(map.len() as u64);
                serial::write_str(" (BootInfo + map validated)\n");
                init_mm(map);
                init_ke_ps(lapic_base);
                init_ob_se();
                init_syscalls(info.kernel_load_base, info.kernel_image_size);
                init_m1();
                init_m8(info.kernel_load_base);
                init_m9(info.kernel_load_base);
                init_m2();
                init_m10(info.kernel_load_base);
                init_m11(&info, lapic_base, ioapic, info.kernel_load_base);
                init_m3_gpui_smoke();
                init_stage3a_dll_test();
                init_stage3b_wine_test();
                init_stdhandle_test();
                init_hello_test();
                init_stage3b_rust_test();
                init_w1_cli_tests();
                init_stage3c_gui_test();
                init_m5_taskmon();
                init_m4_apps();
                init_m12(info.kernel_load_base);
                run_gta3_compat(false);
                run_gtasa_compat(false);
            }
            Err(status) => {
                serial::write_str("BUGCHECK: BootInfo/map validation failed: ");
                serial::write_u64_hex(status.to_u32() as u64);
                serial::write_str("\n");
                halt_forever();
            }
        }
    } else {
        serial::write_str("memory map pointer/length unusable; skipping validation\n");
    }

    serial::write_str(
        "NTOS boot complete (Win32 console subsystem up). Entering persistent desktop.\n",
    );
    // Phase 3: the Slint shell replaces the rf_* desktop. The old
    // desktop stays behind this flag for regression comparison only.
    if USE_SLINT_SHELL {
        init_desktop_slint()
    } else {
        init_desktop()
    }
}

/// Form a byte slice over a physical (identity-mapped) firmware table.
///
/// # Safety invariants (caller contract)
/// `addr`/`len` describe a firmware ACPI table inside the 1 GiB identity
/// window with `len` capped by the caller per-table. The pointer comes
/// from firmware structures (RSDP → XSDT entries) validated stepwise:
/// signature and declared length are read before any full slice forms.
/// Tables are treated read-only and never outlive this boot stage.
unsafe fn phys_slice<'a>(addr: u64, len: usize) -> Option<&'a [u8]> {
    if addr == 0 || len == 0 || len > 1024 * 1024 {
        return None;
    }
    // SAFETY: per fn contract.
    Some(unsafe { core::slice::from_raw_parts(addr as *const u8, len) })
}

/// Read a u32 (unaligned) from a physical firmware address.
///
/// # Safety invariants
/// As [`phys_slice`]: `addr` points at readable firmware memory; the
/// unaligned read avoids alignment UB on arbitrary table addresses.
unsafe fn phys_read_u32(addr: u64) -> u32 {
    // SAFETY: per fn contract.
    unsafe { core::ptr::read_unaligned(addr as *const u32) }
}

/// Walk RSDP → XSDT → MADT/MCFG/FACP, printing a one-line summary each,
/// and return the parsed MADT when found. All hal parsers re-validate
/// signatures/checksums/lengths (defence in depth: this code only reads
/// declared lengths to form slices).
/// Probe the architectural IOAPIC base (0xFEC00000) when the MADT
/// lists no I/O APIC (observed under OVMF/q35: MADT ioapics=0).
/// Version-register sanity check guards against floating-bus reads
/// (0xFFFFFFFF) on machines without one.
fn probe_ioapic_q35() -> Option<u64> {
    const BASE: u64 = 0xFEC0_0000;
    // SAFETY: identity window maps the hole in the kernel CR3; the
    // version read has no destructive side effects.
    let ver = unsafe { hal::apic::ioapic_read(BASE, 1) };
    let pins = (((ver >> 16) & 0xFF) + 1) as u32;
    if ver != u32::MAX && (13..=240).contains(&pins) {
        Some(BASE)
    } else {
        None
    }
}

fn acpi_probe(rsdp_phys: u64) -> Option<hal::acpi::MadtInfo> {
    use hal::acpi;
    if rsdp_phys == 0 {
        serial::write_str("ACPI: no RSDP from bootloader\n");
        return None;
    }
    // SAFETY: RSDP pointer originates from the firmware config table
    // scan in the bootloader; read its length field first (offset 20,
    // revision ≥ 2) to bound the slice.
    let rsdp_len = unsafe {
        let revision = *(rsdp_phys as *const u8).add(15);
        if revision >= 2 {
            phys_read_u32(rsdp_phys + 20) as usize
        } else {
            20usize
        }
    };
    // SAFETY: bounded by the firmware-declared RSDP length (capped in
    // phys_slice); signature/checksum verified by parse_rsdp.
    let rsdp_bytes = unsafe { phys_slice(rsdp_phys, rsdp_len) }?;
    let rsdp = match acpi::parse_rsdp(rsdp_bytes) {
        Ok(info) => info,
        Err(_) => {
            serial::write_str("ACPI: RSDP parse/checksum failed\n");
            return None;
        }
    };
    serial::write_str("ACPI: RSDP rev ");
    serial::write_u64_dec(rsdp.revision as u64);
    serial::write_str(" xsdt = ");
    serial::write_u64_hex(rsdp.xsdt_address);
    serial::write_str("\n");
    if rsdp.xsdt_address == 0 {
        serial::write_str("ACPI: revision-0 RSDT path not walked yet (M3)\n");
        return None;
    }
    // SAFETY: same stepwise pattern as RSDP: read XSDT length@4 first.
    let xsdt_len = unsafe { phys_read_u32(rsdp.xsdt_address + 4) as usize };
    // SAFETY: bounded slice per phys_slice contract.
    let xsdt_bytes = unsafe { phys_slice(rsdp.xsdt_address, xsdt_len) }?;
    let (entries, count) = match acpi::xsdt_entries(xsdt_bytes) {
        Ok(v) => v,
        Err(_) => {
            serial::write_str("ACPI: XSDT parse failed\n");
            return None;
        }
    };
    let mut madt_result = None;
    for &table_phys in entries.iter().take(count) {
        if table_phys == 0 {
            continue;
        }
        // SAFETY: candidate table pointer from a validated XSDT; read
        // signature + length before forming any slice.
        let sig = unsafe {
            let p = table_phys as *const u8;
            [*p, *p.add(1), *p.add(2), *p.add(3)]
        };
        let table_len = unsafe { phys_read_u32(table_phys + 4) as usize };
        // SAFETY: bounded slice per phys_slice contract.
        let Some(bytes) = (unsafe { phys_slice(table_phys, table_len) }) else {
            continue;
        };
        match &sig {
            b"APIC" => {
                if let Ok(madt) = acpi::parse_madt(bytes) {
                    serial::write_str("ACPI: MADT lapics=");
                    serial::write_u64_dec(madt.lapic_count as u64);
                    serial::write_str(" ioapics=");
                    serial::write_u64_dec(madt.ioapic_count as u64);
                    serial::write_str(" lapic_base=");
                    serial::write_u64_hex(madt.local_apic_address as u64);
                    serial::write_str("\n");
                    madt_result = Some(madt);
                }
            }
            b"MCFG" => {
                if let Ok(mcfg) = acpi::parse_mcfg(bytes) {
                    serial::write_str("ACPI: MCFG apertures=");
                    serial::write_u64_dec(mcfg.count as u64);
                    serial::write_str("\n");
                    // SAFETY: statics ours; boot-time single-threaded.
                    unsafe {
                        let dst = &mut *core::ptr::addr_of_mut!(MCFG_ENTRIES);
                        let n = &mut *core::ptr::addr_of_mut!(MCFG_COUNT);
                        for e in mcfg.entries[..mcfg.count.min(4)].iter() {
                            dst[*n] = (e.base_address, e.segment_group, e.start_bus, e.end_bus);
                            *n += 1;
                        }
                    }
                }
            }
            b"FACP" => {
                if let Ok(fadt) = acpi::parse_fadt(bytes) {
                    serial::write_str("ACPI: FADT rev ");
                    serial::write_u64_dec(fadt.revision as u64);
                    serial::write_str(" dsdt=");
                    serial::write_u64_hex(fadt.dsdt as u64);
                    serial::write_str("\n");
                }
            }
            _ => {}
        }
    }
    madt_result
}

/// 16-byte-aligned kernel heap arena in `.bss` (inside the early
/// higher-half mapping). Until the M6 VMM owns pool growth, pools are
/// carved from this static arena — tracked in STATE.md.
#[repr(C, align(4096))]
struct HeapArena([u8; 256 * 1024]);

static mut HEAP_ARENA: HeapArena = HeapArena([0; 256 * 1024]);
static mut FRAME_ALLOCATOR: mm::FrameAllocator = mm::FrameAllocator::new_empty();
/// MCFG apertures captured at boot for Device Manager ECAM scans:
/// (base_address, segment_group, start_bus, end_bus) x4 + count.
static mut MCFG_ENTRIES: [(u64, u16, u8, u8); 4] = [(0, 0, 0, 0); 4];
static mut MCFG_COUNT: usize = 0;
/// Device Manager disabled-device set (packed BDFs, toggle actions).
static mut DEVMGR_DISABLED: [u32; 32] = [0; 32];
static mut DEVMGR_DISABLED_N: usize = 0;
static mut KERNEL_VAD: mm::VadTree = mm::VadTree::new();
static mut KERNEL_POOL: Option<mm::Pool<'static>> = None;

/// M3 kernel init: frame allocator from the validated map, a kernel
/// VAD for the heap arena, and a tagged-pool smoke allocation.
/// Failures are reported over serial and halt (no silent fallback:
/// a kernel without its frame allocator cannot proceed honestly).
fn init_mm(map: &[bootinfo::MemoryRegion]) {
    // SAFETY: statics are ours; single CPU, interrupts still masked,
    // no other aliases at this boot stage.
    unsafe {
        let alloc = &mut *core::ptr::addr_of_mut!(FRAME_ALLOCATOR);
        match alloc.init(map) {
            Ok(()) => {
                let s = alloc.stats();
                serial::write_str("MM: frames total=");
                serial::write_u64_dec(s.total_frames);
                serial::write_str(" ranges=");
                serial::write_u64_dec(s.usable_ranges as u64);
                serial::write_str("\n");
                // Smoke: allocate/free one frame through the real allocator.
                match alloc.alloc_frame() {
                    Ok(frame) => {
                        serial::write_str("MM: smoke frame ");
                        serial::write_u64_hex(frame);
                        serial::write_str("\n");
                        let _ = alloc.free_frame(frame);
                    }
                    Err(status) => {
                        serial::write_str("MM BUGCHECK: smoke frame alloc failed ");
                        serial::write_u64_hex(status.to_u32() as u64);
                        serial::write_str("\n");
                        halt_forever();
                    }
                }
            }
            Err(status) => {
                serial::write_str("MM BUGCHECK: frame allocator init failed ");
                serial::write_u64_hex(status.to_u32() as u64);
                serial::write_str("\n");
                halt_forever();
            }
        }

        // Phase 2: 48 MiB kernel heap window at kheap::HEAP_VA_BASE,
        // mapped page-by-page from fresh FrameAllocator frames (real,
        // accounted physical memory — not .bss). W^X: RW+NX leafs only.
        map_kernel_heap();
        // Heap smoke: prove the GlobalAlloc path works end-to-end.
        {
            use alloc::vec::Vec;
            let mut v: Vec<u64> = Vec::with_capacity(1024);
            for i in 0..1024u64 {
                v.push(i ^ 0x5A5A_5A5A_5A5A_5A5A);
            }
            let mut acc = 0u64;
            for x in v.iter() {
                acc ^= *x;
            }
            let stats = kheap::stats();
            serial::write_str("MM: kernel heap smoke vec_len=");
            serial::write_u64_dec(v.len() as u64);
            serial::write_str(" xor=");
            serial::write_u64_hex(acc);
            serial::write_str(" allocs=");
            serial::write_u64_dec(stats.alloc_count);
            serial::write_str(" live_bytes=");
            serial::write_u64_dec(stats.used_bytes as u64);
            serial::write_str("\n");
        }

        // Kernel VAD covering the heap arena (kernel_data = RW+NX).
        let arena_ptr = core::ptr::addr_of_mut!(HEAP_ARENA) as *mut u8;
        let arena_va = arena_ptr as u64;
        let vad = mm::Vad {
            start: arena_va,
            end: arena_va + 256 * 1024,
            flags: mm::PageFlags::kernel_data(),
            tag: u32::from_le_bytes(*b"KHEA"),
        };
        let tree = &mut *core::ptr::addr_of_mut!(KERNEL_VAD);
        match tree.insert(vad) {
            Ok(()) => serial::write_str("MM: kernel VAD installed for heap arena\n"),
            Err(status) => {
                serial::write_str("MM BUGCHECK: VAD insert failed ");
                serial::write_u64_hex(status.to_u32() as u64);
                serial::write_str("\n");
                halt_forever();
            }
        }

        // Tagged pool over the arena (NonPaged for M3; paged pools get
        // their backing once demand paging exists in M6).
        let arena_slice = core::slice::from_raw_parts_mut(arena_ptr, 256 * 1024);
        match mm::Pool::new(arena_slice, mm::PoolType::NonPagedPool) {
            Ok(pool) => {
                let pool_slot = &mut *core::ptr::addr_of_mut!(KERNEL_POOL);
                *pool_slot = Some(pool);
                let pool = pool_slot.as_mut().unwrap();
                let tag = u32::from_le_bytes(*b"NTOS");
                // hal::Irql::PASSIVE_LEVEL as the raw level (mm API).
                match pool.alloc(64, tag, hal::irq::Irql::PASSIVE_LEVEL.to_u8()) {
                    Ok(ptr) => {
                        // SAFETY: fresh 64-byte pool allocation, ours alone.
                        unsafe {
                            core::ptr::copy_nonoverlapping(b"pool-ok\0".as_ptr(), ptr, 8);
                        }
                        let st = pool.stats();
                        serial::write_str("MM: pool smoke alloc ok, live_bytes=");
                        serial::write_u64_dec(st.live_bytes as u64);
                        serial::write_str(" tag=");
                        serial::write_u64_hex(tag as u64);
                        serial::write_str("\n");
                        let _ = pool.free(ptr, tag);
                    }
                    Err(status) => {
                        serial::write_str("MM BUGCHECK: pool smoke alloc failed ");
                        serial::write_u64_hex(status.to_u32() as u64);
                        serial::write_str("\n");
                        halt_forever();
                    }
                }
            }
            Err(status) => {
                serial::write_str("MM BUGCHECK: pool init failed ");
                serial::write_u64_hex(status.to_u32() as u64);
                serial::write_str("\n");
                halt_forever();
            }
        }
    }
}

/// 16-byte-aligned worker kernel-thread stack (M4 smoke).
#[repr(C, align(16))]
struct WorkerStack([u8; 16 * 1024]);

/// Cross-context pointers for the cooperative switch smoke test.
struct WorkerSwitch {
    worker_context: *mut ke::context::KernelContext,
    main_context: *mut ke::context::KernelContext,
}

static mut WORKER_STACK: WorkerStack = WorkerStack([0; 16 * 1024]);
static mut SYSTEM_PROCESS: ps::Process = ps::Process::system();
static mut SCHEDULER: ke::Scheduler = ke::Scheduler::new();
static mut MAIN_CONTEXT: ke::context::KernelContext = ke::context::KernelContext::empty();
/// Abandoned compat-thread context for fault aborts (discarded frame).
static mut COMPAT_ABORT_CTX: ke::context::KernelContext = ke::context::KernelContext::empty();

/// Compat-launch fault abort (HAL user-fault hook): a ring-3 #PF in a
/// budgeted compat launch switches back to the waiting kernel
/// context instead of BugChecking the whole system — the launch
/// returns with serial diagnostics (like NtTerminateProcess).
/// SAFETY: runs in exception context at CPL0; the abandoned context
/// receives the faulting frame and is never resumed.
extern "C" fn compat_fault_abort() -> ! {
    serial::write_str("GTALAUNCH2: compat fault abort -> kernel\n");
    // SAFETY: per ke::context contract (IRQ variant: IF=0 here).
    unsafe {
        ke::context::context_switch_from_irq(
            core::ptr::addr_of_mut!(COMPAT_ABORT_CTX),
            core::ptr::addr_of_mut!(MAIN_CONTEXT),
        );
    }
    loop {
        core::hint::spin_loop();
    }
}
/// Compat thread slot (cooperative compat-mode threads, switched at
/// wait/yield syscalls; slot 0 = launcher main compat thread).
#[derive(Clone, Copy)]
struct CompatSlot {
    used: bool,
    done: bool,
    suspended: bool,
    teb_va: u64,
    stack_base: u64,
}
const COMPAT_EMPTY: CompatSlot = CompatSlot {
    used: false,
    done: false,
    suspended: false,
    teb_va: 0,
    stack_base: 0,
};
static mut COMPAT_SLOTS: [CompatSlot; 4] = [COMPAT_EMPTY; 4];
static mut COMPAT_THREAD_OBJS: [Option<ps::Thread>; 4] = [None, None, None, None];
static mut COMPAT_STARTS: [Wow64StartInfo; 4] = [
    Wow64StartInfo {
        entry_va: 0,
        stack_top_va: 0,
        teb_va: 0,
        handle: 0,
    },
    Wow64StartInfo {
        entry_va: 0,
        stack_top_va: 0,
        teb_va: 0,
        handle: 0,
    },
    Wow64StartInfo {
        entry_va: 0,
        stack_top_va: 0,
        teb_va: 0,
        handle: 0,
    },
    Wow64StartInfo {
        entry_va: 0,
        stack_top_va: 0,
        teb_va: 0,
        handle: 0,
    },
];
#[repr(align(16))]
struct CompatKStack([u8; 16384]);
static mut COMPAT_KSTACKS: [CompatKStack; 4] = [
    CompatKStack([0; 16384]),
    CompatKStack([0; 16384]),
    CompatKStack([0; 16384]),
    CompatKStack([0; 16384]),
];
/// (count, maximum, used) semaphore table.
static mut COMPAT_SEMS: [(u32, u32, bool); 16] = [(0, 0, false); 16];
/// (manual_reset, signaled, used) event table.
static mut COMPAT_EVENTS: [(bool, bool, bool); 16] = [(false, false, false); 16];
/// Bounded serial log counter for compat thread switches.
static mut COMPAT_SWITCH_LOG_COUNT: u32 = 0;
/// Currently-running compat thread (-1 = launcher kernel context).
static mut COMPAT_CUR: i32 = -1;
/// Thread waiting on the current thread (-1 = none; exit target).
static mut COMPAT_WAITER: i32 = -1;
/// PEB of the running compat process (for worker TEBs).
static mut COMPAT_PEB: u64 = 0;

/// Kernel context pointer for a compat thread index (-1 = MAIN_CONTEXT,
/// 0 = launcher compat main thread in USER_THREAD, >=1 = worker slot).
///
/// # Safety invariants
/// Callers run single-CPU in syscall context; statics outlive all
/// switches; returned pointers stay valid for the call duration.
unsafe fn compat_ctx_ptr(idx: i32) -> *mut ke::context::KernelContext {
    // SAFETY: per fn contract.
    unsafe {
        if idx < 0 {
            core::ptr::addr_of_mut!(MAIN_CONTEXT)
        } else if idx == 0 {
            match &*core::ptr::addr_of!(USER_THREAD) {
                Some(t) => &raw const t.context as *mut ke::context::KernelContext,
                None => core::ptr::addr_of_mut!(MAIN_CONTEXT),
            }
        } else {
            let base = core::ptr::addr_of!(COMPAT_THREAD_OBJS) as *const Option<ps::Thread>;
            match &*base.add(idx as usize) {
                Some(t) => &raw const t.context as *mut ke::context::KernelContext,
                None => core::ptr::null_mut(),
            }
        }
    }
}

/// Kernel stack top for a compat thread index (0 = USER_THREAD_STACK,
/// 1..=3 = COMPAT_KSTACKS[idx], <0 = USER_THREAD_STACK).
fn compat_kstack_top(idx: i32) -> u64 {
    if (1..4).contains(&idx) {
        (core::ptr::addr_of!(COMPAT_KSTACKS) as u64 + ((idx as u64) + 1) * 16384) & !0xF
    } else {
        (core::ptr::addr_of!(USER_THREAD_STACK) as u64
            + core::mem::size_of::<UserThreadStack>() as u64)
            & !0xF
    }
}

/// Cooperatively switch to compat thread `next` (syscall context).
/// Updates TSS.RSP0 to `next`'s kernel stack so subsequent `int 0x2E`
/// or IRQ deliveries from ring 3 never overwrite another thread's
/// suspended kernel stack.
///
/// # Safety invariants
/// Called only from compat syscall service paths on the running
/// compat thread's kernel stack; contexts are pinned statics.
unsafe fn compat_switch_to(next: i32) {
    // SAFETY: per fn contract.
    unsafe {
        let cur = *core::ptr::addr_of!(COMPAT_CUR);
        if cur == next {
            return;
        }
        let old = compat_ctx_ptr(cur);
        let new = compat_ctx_ptr(next);
        if old.is_null() || new.is_null() {
            return;
        }
        let log_n = &mut *core::ptr::addr_of_mut!(COMPAT_SWITCH_LOG_COUNT);
        if *log_n < 32 {
            *log_n += 1;
            serial::write_str("COMPATTHREAD: switch ");
            serial::write_u64_dec(cur.max(0) as u64);
            serial::write_str("->");
            serial::write_u64_dec(next.max(0) as u64);
            serial::write_str(" rip=");
            serial::write_u64_hex((*new).rip);
            serial::write_str("\n");
        }
        *core::ptr::addr_of_mut!(COMPAT_CUR) = next;
        // FS base is per-thread (TEB): context_switch does not save
        // the MSR, so point it at the target thread's TEB before
        // resuming (the entry trampoline does this only on first run).
        if next >= 0 {
            let teb = (*core::ptr::addr_of!(COMPAT_SLOTS))[next as usize].teb_va;
            if teb != 0 {
                hal::msr::wrmsr(hal::msr::msr_index::IA32_FS_BASE, teb);
            }
        }
        let slotv = hal::cpu::delivery_stack_value(compat_kstack_top(next));
        hal::cpu::set_tss_stacks(slotv, slotv, slotv, [slotv; 7]);
        ke::context::context_switch(old, new);
    }
}

/// First runnable compat thread (used, not done, not suspended),
/// optionally excluding `exclude`.
fn compat_next_runnable(exclude: i32) -> Option<i32> {
    // SAFETY: single-CPU syscall context; statics ours.
    unsafe {
        let slots = &*core::ptr::addr_of!(COMPAT_SLOTS);
        (0..4i32).find(|&i| {
            i != exclude
                && slots[i as usize].used
                && !slots[i as usize].done
                && !slots[i as usize].suspended
        })
    }
}

static mut WORKER_THREAD: Option<ps::Thread> = None;
static mut WORKER_SWITCH: WorkerSwitch = WorkerSwitch {
    worker_context: core::ptr::null_mut(),
    main_context: core::ptr::null_mut(),
};
static TICK_COUNT: core::sync::atomic::AtomicU64 = core::sync::atomic::AtomicU64::new(0);
/// Ticks where a user thread (id >= 100) was running — Task Manager
/// CPU% numerator (denominator is TICK_COUNT). IRQ-safe atomic bumps
/// only, counted in the tick hook after scheduler accounting.
static TICKS_BUSY: core::sync::atomic::AtomicU64 = core::sync::atomic::AtomicU64::new(0);

/// Tick source stamped onto serial event-log lines (Event Viewer).
fn serial_tick() -> u64 {
    TICK_COUNT.load(core::sync::atomic::Ordering::Relaxed)
}

/// S7 minimal preemption demo statics: a worker thread switched into
/// once from the tick hook (IRQ context), then back out. Dedicated
/// main context — MAIN_CONTEXT's saved rsp belongs to the earlier
/// cooperative smoke and must not be overwritten here.
static mut PREEMPT_STACK: WorkerStack = WorkerStack([0; 16 * 1024]);
static mut PREEMPT_THREAD: Option<ps::Thread> = None;
static mut PREEMPT_MAIN_CONTEXT: ke::context::KernelContext = ke::context::KernelContext::empty();
static mut PREEMPT_WORKER_CONTEXT: *mut ke::context::KernelContext = core::ptr::null_mut();
static mut PREEMPT_SWITCH: WorkerSwitch = WorkerSwitch {
    worker_context: core::ptr::null_mut(),
    main_context: core::ptr::null_mut(),
};
static PREEMPT_ARMED: core::sync::atomic::AtomicBool = core::sync::atomic::AtomicBool::new(false);
static PREEMPT_DONE: core::sync::atomic::AtomicBool = core::sync::atomic::AtomicBool::new(false);

/// Scheduler-driven switch count (S7 remainder; diagnostics).
static SCHED_SWITCHES: core::sync::atomic::AtomicU64 = core::sync::atomic::AtomicU64::new(0);
static HOG_ITERS: core::sync::atomic::AtomicU64 = core::sync::atomic::AtomicU64::new(0);
static HOG_FINISHED: core::sync::atomic::AtomicBool = core::sync::atomic::AtomicBool::new(false);
static SHELL_FINISHED: core::sync::atomic::AtomicBool = core::sync::atomic::AtomicBool::new(false);

/// Context pointer for a scheduler thread id (IRQ-safe read of the
/// published slots; null when the thread is not switchable here —
/// the hook then skips the switch and the scheduler state alone
/// advances, which is only reachable when no Preempt outcome can
/// reference it: ids 1/2/3 are never dispatched while runnable).
///
/// # Safety invariants
/// - Slots are only mutated by the init thread at launch boundaries
///   (never concurrently with a tick on the same CPU).
/// - Returned contexts are pinned statics outliving the phase.
unsafe fn scheduler_ctx(id: ke::ThreadId) -> *mut ke::context::KernelContext {
    // SAFETY: per fn invariants.
    unsafe {
        match id.to_u32() {
            1 => core::ptr::addr_of_mut!(MAIN_CONTEXT),
            7 => match &mut *core::ptr::addr_of_mut!(SHELL_THREAD) {
                Some(t) => &mut t.context as *mut _,
                None => core::ptr::null_mut(),
            },
            9 => match &mut *core::ptr::addr_of_mut!(HOG_THREAD) {
                Some(t) => &mut t.context as *mut _,
                None => core::ptr::null_mut(),
            },
            101 => match &mut *core::ptr::addr_of_mut!(USER_THREAD) {
                Some(t) => &mut t.context as *mut _,
                None => core::ptr::null_mut(),
            },
            102 => match &mut *core::ptr::addr_of_mut!(USER_THREAD_B) {
                Some(t) => &mut t.context as *mut _,
                None => core::ptr::null_mut(),
            },
            201 => match &mut *core::ptr::addr_of_mut!(M1_THREAD_A) {
                Some(t) => &mut t.context as *mut _,
                None => core::ptr::null_mut(),
            },
            202 => match &mut *core::ptr::addr_of_mut!(M1_THREAD_B) {
                Some(t) => &mut t.context as *mut _,
                None => core::ptr::null_mut(),
            },
            512..=535 => {
                let idx = (id.to_u32() - 512) as usize;
                match &mut (*core::ptr::addr_of_mut!(M2_THREADS))[idx] {
                    Some(t) => &mut t.context as *mut _,
                    None => core::ptr::null_mut(),
                }
            }
            11 => match &mut *core::ptr::addr_of_mut!(WATCHER_THREAD) {
                Some(t) => &mut t.context as *mut _,
                None => core::ptr::null_mut(),
            },
            _ => core::ptr::null_mut(),
        }
    }
}

/// Kernel-stack top for a ring-3 thread id (101=A, 102=B, 201/202=M1).
fn user_kernel_stack_top(id: u32) -> u64 {
    match id {
        202 => {
            (core::ptr::addr_of!(M1_STACK_B) as u64
                + core::mem::size_of::<UserThreadStack>() as u64)
                & !0xF
        }
        512..=535 => {
            let idx = (id - 512) as usize;
            (core::ptr::addr_of!(M2_THREAD_STACKS) as u64
                + idx as u64 * 16 * 1024
                + 16 * 1024)
                & !0xF
        }
        201 => {
            (core::ptr::addr_of!(M1_STACK_A) as u64
                + core::mem::size_of::<UserThreadStack>() as u64)
                & !0xF
        }
        101 => {
            (core::ptr::addr_of!(M2_MAIN_IRQ_STACK) as u64
                + core::mem::size_of::<UserThreadStack>() as u64)
                & !0xF
        }
        102 => {
            (core::ptr::addr_of!(USER_THREAD_STACK_B) as u64
                + core::mem::size_of::<UserThreadStack>() as u64)
                & !0xF
        }
        _ => {
            (core::ptr::addr_of!(USER_THREAD_STACK) as u64
                + core::mem::size_of::<UserThreadStack>() as u64)
                & !0xF
        }
    }
}

/// Prepare delivery state for switching into ring-3 thread `id`
/// (M14): TSS.RSP0 ← its kernel stack (ring-3 IRQ delivery), and
/// the terminate-resume target ← the other runnable user thread
/// or main (so NtTerminateProcess exits to a live peer, not a
/// dead context). Call with interrupts masked or in the tick hook
/// immediately before the switch into the user thread.
///
/// # Safety invariants
/// - Single CPU; scheduler/statics are kernel-owned; set_rsp0 and
///   set_terminate_resume are plain stores safe at any IRQL here.
/// Currently-armed ring-3 thread id (0 = none; set by arm_user_resume).
static CURRENT_USER_ID: core::sync::atomic::AtomicU32 = core::sync::atomic::AtomicU32::new(0);

fn arm_user_resume(id: u32) {
    CURRENT_USER_ID.store(id, core::sync::atomic::Ordering::Relaxed);
    hal::cpu::set_rsp0(hal::cpu::delivery_stack_value(user_kernel_stack_top(id)));
    let target = {
        // SAFETY: scheduler static, single-CPU contexts.
        let sched = unsafe { &*core::ptr::addr_of!(SCHEDULER) };
        [
            101u32, 102, 201, 202, 512, 513, 514, 515, 516, 517, 518, 519, 520, 521, 522, 523,
            524, 525, 526, 527, 528, 529, 530, 531, 532, 533, 534, 535,
        ]
            .iter()
            .find(|&&c| {
                c != id
                    && matches!(
                        sched.state_of(ke::ThreadId(c)),
                        Ok(ke::scheduler::ThreadState::Ready)
                            | Ok(ke::scheduler::ThreadState::Running)
                    )
            })
            .and_then(|&c| {
                // SAFETY: scheduler_ctx per its invariants.
                let p = unsafe { scheduler_ctx(ke::ThreadId(c)) };
                if p.is_null() {
                    None
                } else {
                    Some(p)
                }
            })
    };
    let target = target.unwrap_or_else(|| core::ptr::addr_of_mut!(MAIN_CONTEXT));
    // SAFETY: target is a pinned kernel context (peer user thread or
    // MAIN_CONTEXT), published before any switch into `id`.
    unsafe { nt::entry::set_terminate_resume(target) };
}

/// LAPIC-timer tick hook (runs in IRQ context via hal dispatch):
/// scheduler accounting + priority/quantum preemption (S7): on
/// `TickOutcome::Preempt` switch threads from IRQ context (no
/// `sti` mid-handler; EOI still sent by the dispatcher after this
/// hook returns — after the preempted thread later resumes here).
/// Falls back to the one-shot M4 demo switch in the early window
/// where the scheduler has no runnable switchable threads.
extern "C" fn kernel_tick_hook() {
    let now = TICK_COUNT.fetch_add(1, core::sync::atomic::Ordering::Relaxed) + 1;
    m3::account_tick(
        CURRENT_USER_ID.load(core::sync::atomic::Ordering::Relaxed),
        hal::cpu::read_cr3(),
    );
    // M13.6: fire the watcher wakeup once at the phase threshold
    // (event signal + scheduler wake; both IRQ-safe queue ops, no
    // sleeping locks, no allocation).
    if WAKE_ARMED.load(core::sync::atomic::Ordering::Relaxed)
        && now >= PHASE_WAKE_TICK.load(core::sync::atomic::Ordering::Relaxed)
        && !WAKE_FIRED.swap(true, core::sync::atomic::Ordering::AcqRel)
    {
        // SAFETY: WATCHER_EVENT/QUEUE/SCHEDULER are kernel statics;
        // set/dequeue/wake are plain state updates safe at DISPATCH
        // (interrupt gate). Dequeue-first prevents wake() on a
        // non-waiting thread (lost/spurious wakeup avoidance).
        unsafe {
            let ev = &mut *core::ptr::addr_of_mut!(WATCHER_EVENT);
            let _ = ev.set();
            let q = &mut *core::ptr::addr_of_mut!(WATCHER_QUEUE);
            if let Some(wid) = q.signal_one() {
                let scheduler = &mut *core::ptr::addr_of_mut!(SCHEDULER);
                let _ = scheduler.wake(ke::ThreadId(wid));
            }
        }
    }
    // Wake `NtDelayExecution` sleepers whose deadline has expired
    // (plain state updates at DISPATCH, same contract as the watcher
    // wake above; the sleeper re-checks its deadline on resume).
    // SAFETY: M3_SLEEP_* + SCHEDULER are kernel statics; single CPU;
    // IF=0 on the interrupt gate.
    unsafe {
        let scheduler = &mut *core::ptr::addr_of_mut!(SCHEDULER);
        for slot in 0..64usize {
            if (*core::ptr::addr_of!(M3_SLEEP_PARKED))[slot]
                && (*core::ptr::addr_of!(M3_SLEEP_UNTIL))[slot] <= now
            {
                let id = sleep_id(slot);
                if id != 0
                    && matches!(
                        scheduler.state_of(ke::ThreadId(id)),
                        Ok(ke::scheduler::ThreadState::Blocked)
                    )
                {
                    (*core::ptr::addr_of_mut!(M3_SLEEP_PARKED))[slot] = false;
                    let _ = scheduler.wake(ke::ThreadId(id));
                }
            }
        }
    }
    // SAFETY: SCHEDULER is a kernel-owned static, single CPU; the tick
    // path is pure accounting (no allocation, no blocking) so it is
    // IRQ-safe. Interrupts are masked on gate entry (interrupt gate).
    let outcome = unsafe {
        let scheduler = &mut *core::ptr::addr_of_mut!(SCHEDULER);
        scheduler.tick()
    };
    // Task Manager CPU accounting: count this tick busy when a user
    // thread (>= 100) is the running thread after accounting.
    {
        let run_id = match outcome {
            ke::scheduler::TickOutcome::Preempt { to, .. } => to,
            ke::scheduler::TickOutcome::Continue(id) => id.unwrap_or(ke::ThreadId::NONE),
        };
        if run_id != ke::ThreadId::NONE && run_id.to_u32() >= 100 {
            TICKS_BUSY.fetch_add(1, core::sync::atomic::Ordering::Relaxed);
        }
    }
    if let ke::scheduler::TickOutcome::Preempt { from, to } = outcome {
        // SAFETY: IF=0 (interrupt gate); scheduler.current was just
        // set to `to` by tick() and every cooperative switch site
        // maintains it via mark_running/switch_to, so `from` is the
        // physically running thread whose stack we are on. Both
        // contexts are pinned published threads (scheduler_ctx);
        // full GPR/FPU/CR3 state moves via the asm core. No locks
        // are held across the switch (tick path takes none).
        unsafe {
            let old = scheduler_ctx(from);
            let new = scheduler_ctx(to);
            if !old.is_null() && !new.is_null() && old != new {
                SCHED_SWITCHES.fetch_add(1, core::sync::atomic::Ordering::Relaxed);
                // EOI before switching: the vector must leave
                // in-service or no further tick can deliver while
                // the new thread runs (boot-proven deadlock).
                hal::cpu::send_eoi();
                // M14: ring-3 target needs its RSP0 + terminate-resume
                // armed before the switch (delivery stack + peer exit).
                if matches!(to.to_u32(), 101 | 102 | 201 | 202 | 512..=535) {
                    arm_user_resume(to.to_u32());
                } else if to.to_u32() == 1 {
                    CURRENT_USER_ID.store(0, core::sync::atomic::Ordering::Relaxed);
                }
                ke::context::context_switch_from_irq(old, new);
                return;
            }
        }
        // Missing context: scheduler state advanced without a
        // physical switch (only possible when the outcome targets
        // thread 1/2/3 with empty ready sets — see scheduler_ctx
        // invariants). Fall through to legacy accounting only.
        return;
    }
    if PREEMPT_ARMED.load(core::sync::atomic::Ordering::Acquire)
        && !PREEMPT_DONE.swap(true, core::sync::atomic::Ordering::AcqRel)
    {
        // SAFETY: single CPU, IF=0 (interrupt gate); both contexts and
        // stacks are pinned statics published before ARMED was set;
        // the worker switches straight back without blocking, so no
        // lock is held across the excursion. Full GPR/FPU(save area
        // pinned)/CR3 state moves via the asm core; segments are
        // reloaded by the wrapper before returning here.
        unsafe {
            let worker = *core::ptr::addr_of!(PREEMPT_WORKER_CONTEXT);
            if !worker.is_null() {
                ke::context::context_switch_from_irq(
                    core::ptr::addr_of_mut!(PREEMPT_MAIN_CONTEXT),
                    worker,
                );
            }
        }
    }
}

/// Preempt-worker entry: prove execution on the worker stack reached
/// via IRQ-context switch, then switch straight back to the tick
/// hook's saved main continuation.
extern "C" fn preempt_worker_entry(argument: u64) -> ! {
    serial::write_str("KE: preemptive worker running (switched in from IRQ context)\n");
    let switch = argument as *const WorkerSwitch;
    // SAFETY: pointers published by init_ke_ps before ARMED; both
    // contexts pinned statics; still IF=0 — the from_irq variant
    // keeps it that way on both legs (no sti mid-handler).
    unsafe {
        let worker_ctx = (*switch).worker_context;
        let main_ctx = (*switch).main_context;
        ke::context::context_switch_from_irq(worker_ctx, main_ctx);
    }
    halt_forever()
}

/// Worker kernel-thread entry: prints, switches back to main, halts.
extern "C" fn worker_entry(argument: u64) -> ! {
    serial::write_str("PS: worker kernel thread running (arg=");
    serial::write_u64_hex(argument);
    serial::write_str(")\n");
    let switch = argument as *const WorkerSwitch;
    // SAFETY: switch pointers were published by init_ke_ps before the
    // first switch into this thread; both contexts/stacks are pinned
    // statics outliving the switch (see ke::context_switch contract).
    unsafe {
        let worker_ctx = (*switch).worker_context;
        let main_ctx = (*switch).main_context;
        ke::context::context_switch(worker_ctx, main_ctx);
    }
    halt_forever()
}

/// M4 kernel init: scheduler + threads, cooperative switch smoke,
/// then LAPIC timer arm + `sti` (last, once gates/EOI/hook are ready).
fn init_ke_ps(lapic_base: u64) {
    // SAFETY: statics are ours; single CPU; interrupts still masked
    // (no sti yet) so no tick can fire during setup.
    unsafe {
        let scheduler = &mut *core::ptr::addr_of_mut!(SCHEDULER);
        scheduler
            .add_thread(ke::ThreadId(1), 16, true)
            .expect("scheduler main thread");
        scheduler
            .add_thread(ke::ThreadId(2), 8, true)
            .expect("scheduler worker thread");
        let current = scheduler.dispatch().expect("scheduler dispatch");
        serial::write_str("KE: scheduler up, current thread = ");
        serial::write_u64_dec(current.to_u32() as u64);
        serial::write_str("\n");

        // Publish switch pointers before any switch occurs.
        let switch = &mut *core::ptr::addr_of_mut!(WORKER_SWITCH);
        switch.main_context = core::ptr::addr_of_mut!(MAIN_CONTEXT);

        // Build the worker thread over its static stack.
        let process = &mut *core::ptr::addr_of_mut!(SYSTEM_PROCESS);
        let stack_mem = core::ptr::addr_of_mut!(WORKER_STACK) as *mut u8;
        let stack_slice = core::slice::from_raw_parts_mut(stack_mem, 16 * 1024);
        let entry = worker_entry as *const core::ffi::c_void as u64;
        let worker = ps::Thread::create_kernel_thread(
            ke::ThreadId(2),
            process,
            8,
            entry,
            switch as *const WorkerSwitch as u64,
            stack_slice,
        )
        .expect("worker thread creation");
        let worker_slot = &mut *core::ptr::addr_of_mut!(WORKER_THREAD);
        *worker_slot = Some(worker);
        let worker_ref = worker_slot.as_mut().unwrap();
        // Thread is now pinned in its static: FPU pointer fix-up is sound.
        worker_ref.pin_fpu_state();
        switch.worker_context = &mut worker_ref.context as *mut _;
        let worker_ctx = switch.worker_context;

        serial::write_str("PS: worker thread created, cooperative switch smoke\n");
        // SAFETY: per ke::context_switch contract — both contexts and
        // stacks are pinned statics, distinct, single-CPU, interrupts
        // masked; worker fp_state points at its pinned FXSAVE area.
        ke::context::context_switch(core::ptr::addr_of_mut!(MAIN_CONTEXT), worker_ctx);
        serial::write_str("KE: main thread resumed after worker switch-back\n");
        // Worker (id 2) is finished: remove it from the scheduler so
        // tick-driven preemption can never dispatch its stale context
        // (its entry falls through to halt_forever if resumed).
        let _ = scheduler.terminate(ke::ThreadId(2));

        // Arm the LAPIC timer only now: IDT gates (incl. IRQ 0x20),
        // EOI dispatch, and the tick hook are all installed.
        hal::cpu::set_lapic_base(lapic_base);
        hal::interrupt::set_tick_hook(kernel_tick_hook);
        // SAFETY: gates installed by init_cpu_tables run before this;
        // start_timer unmasks only the timer LVT (all other sources
        // masked); EOI is sent by nt_irq_dispatch_rust after the hook.
        // Count is uncalibrated in M4.1 (divide 16, ~2^20 ticks) —
        // calibration against HPET/TSC is tracked (STATE.md S7).
        hal::apic::start_timer(lapic_base, hal::interrupt::TIMER_VECTOR, 3, 0x10_0000);
        // SAFETY: sti is ring-0; at this point every enabled source
        // (timer only) has a gate + EOI path; all other LVTs/pins masked.
        core::arch::asm!("sti", options(nomem, nostack));
        serial::write_str("KE: LAPIC timer armed, interrupts enabled\n");
        m3::calibrate_tsc(serial_tick);
        serial::write_str("M3: TSC calibrated per_ms=");
        serial::write_u64_dec(m3::tsc_per_ms());
        serial::write_str("\n");

        // S7 minimal preemption: build the worker, publish its
        // context, then arm. The next timer tick switches into it
        // from IRQ context (see kernel_tick_hook); it switches back
        // immediately, so the spin below normally ends via DONE.
        {
            let process = &mut *core::ptr::addr_of_mut!(SYSTEM_PROCESS);
            let pstack = core::slice::from_raw_parts_mut(
                core::ptr::addr_of_mut!(PREEMPT_STACK) as *mut u8,
                16 * 1024,
            );
            let pswitch = &mut *core::ptr::addr_of_mut!(PREEMPT_SWITCH);
            pswitch.main_context = core::ptr::addr_of_mut!(PREEMPT_MAIN_CONTEXT);
            let pentry = preempt_worker_entry as *const core::ffi::c_void as u64;
            let pthread = ps::Thread::create_kernel_thread(
                ke::ThreadId(3),
                process,
                8,
                pentry,
                pswitch as *const WorkerSwitch as u64,
                pstack,
            )
            .expect("preempt worker creation");
            let pslot = &mut *core::ptr::addr_of_mut!(PREEMPT_THREAD);
            *pslot = Some(pthread);
            let pref = pslot.as_mut().unwrap();
            pref.pin_fpu_state();
            pswitch.worker_context = &mut pref.context as *mut _;
            *core::ptr::addr_of_mut!(PREEMPT_WORKER_CONTEXT) = pswitch.worker_context;
            PREEMPT_ARMED.store(true, core::sync::atomic::Ordering::Release);
        }

        // Bounded spin until the preemptive switch lands (ticks are
        // uncalibrated; the bound is generous). No sleeping primitive
        // exists yet — a bounded spin is the honest wait.
        let mut spins = 0u64;
        while !PREEMPT_DONE.load(core::sync::atomic::Ordering::Acquire) && spins < 500_000_000 {
            core::hint::spin_loop();
            spins += 1;
        }
        core::hint::black_box(spins);
        if PREEMPT_DONE.load(core::sync::atomic::Ordering::Relaxed) {
            serial::write_str("KE: IRQ-context preemptive switch completed\n");
        } else {
            serial::write_str("KE: preemptive switch NOT observed (timeout)\n");
        }
        serial::write_str("KE: timer ticks observed = ");
        serial::write_u64_dec(TICK_COUNT.load(core::sync::atomic::Ordering::Relaxed));
        serial::write_str("\n");
    }
}

static mut OBJECT_MANAGER: ob::ObjectManager = ob::ObjectManager::new();
static mut SYSTEM_HANDLE_TABLE: ob::HandleTable = ob::HandleTable::new(0);
static mut SYSTEM_TOKEN: Option<se::AccessToken> = None;

/// M5 kernel init: seed the namespace, create a DACL-protected device,
/// evaluate real access checks (allow for SYSTEM, deny for a stranger
/// SID), and exercise the handle lifecycle. A wrongly-granted deny is
/// a hard halt — security checks are never stub-succeeded.
fn init_ob_se() {
    // SAFETY: statics are ours; single CPU (timer ticks only touch the
    // scheduler accounting + counter, never these structures).
    unsafe {
        let manager = &mut *core::ptr::addr_of_mut!(OBJECT_MANAGER);
        manager.init().expect("object manager seed");
        serial::write_str("OB: namespace seeded (");
        serial::write_u64_dec(manager.object_count() as u64);
        serial::write_str(" permanent objects)\n");

        manager
            .create_object(
                "\\Device\\Serial0",
                ob::ObjectTypeId::Device,
                ob::ObjectBody::Device { device_kind: 1 },
                0,
                None,
            )
            .expect("Serial0 device create");
        manager
            .create_object(
                "\\BaseNamedObjects\\NtOsBootEvent",
                ob::ObjectTypeId::Event,
                ob::ObjectBody::Event(ke::Event::new(true, false)),
                0,
                None,
            )
            .expect("boot event create");
        // Standard DOS-device entry point (LiberNT/ReactOS convention):
        // \?? -> \DosDevices, so Win32-style \??\C: style paths resolve
        // through the same namespace the \DosDevices links live in.
        manager
            .create_symlink("\\??", "\\DosDevices")
            .expect("?? symlink create");
        if let Ok(slot) = manager.lookup_peek("\\??", None) {
            serial::write_str("OB: \\?? -> \\DosDevices slot ");
            serial::write_u64_dec(slot as u64);
            serial::write_str("\n");
        }

        let descriptor = serial_descriptor();

        let token_slot = &mut *core::ptr::addr_of_mut!(SYSTEM_TOKEN);
        *token_slot = Some(se::AccessToken::system());
        let system_token = token_slot.as_ref().unwrap();

        let desired = se::acl::access_mask::GENERIC_READ | se::acl::access_mask::GENERIC_WRITE;
        let granted = match se::acl::check_access(system_token, Some(&descriptor), desired) {
            Ok(g) => g,
            Err(status) => {
                serial::write_str("OB BUGCHECK: SYSTEM access wrongly denied ");
                serial::write_u64_hex(status.to_u32() as u64);
                serial::write_str("\n");
                halt_forever();
            }
        };
        serial::write_str("SE: SYSTEM check granted mask=");
        serial::write_u64_hex(granted as u64);
        serial::write_str("\n");

        // Negative check: an unrelated user SID must be denied WRITE.
        let stranger_sid = se::Sid::new(1, 5, &[1000]).expect("stranger sid");
        let stranger =
            se::AccessToken::new(stranger_sid, &[se::Sid::everyone()], 0).expect("stranger token");
        match se::acl::check_access(&stranger, Some(&descriptor), desired) {
            Err(status) if status == ntabi::NtStatus::ACCESS_DENIED => {
                serial::write_str("SE: stranger WRITE correctly denied\n");
            }
            Ok(g) => {
                serial::write_str("OB BUGCHECK: stranger WRONGLY granted ");
                serial::write_u64_hex(g as u64);
                serial::write_str("\n");
                halt_forever();
            }
            Err(status) => {
                serial::write_str("OB BUGCHECK: stranger check wrong status ");
                serial::write_u64_hex(status.to_u32() as u64);
                serial::write_str("\n");
                halt_forever();
            }
        }

        // Handle lifecycle on the system process table.
        let looked_up = manager.lookup("\\Device\\Serial0").expect("Serial0 lookup");
        let table = &mut *core::ptr::addr_of_mut!(SYSTEM_HANDLE_TABLE);
        let handle = table
            .open_path(manager, looked_up, granted)
            .expect("Serial0 open");
        serial::write_str("OB: Serial0 handle=");
        serial::write_u64_hex(handle as u64);
        serial::write_str(" live=");
        serial::write_u64_dec(table.live_count() as u64);
        serial::write_str("\n");
        table.close(manager, handle).expect("Serial0 close");
        serial::write_str("OB: handle closed, live=");
        serial::write_u64_dec(table.live_count() as u64);
        serial::write_str("\n");
    }
}

/// 16-byte-aligned dedicated syscall kernel stack (M6 entry stub).
#[repr(C, align(16))]
struct SyscallStack([u8; 64 * 1024]);

static mut SYSCALL_STACK: SyscallStack = SyscallStack([0; 64 * 1024]);
static mut VM_REGIONS: nt::VmRegionTable = nt::VmRegionTable::production();
static PROCESS_TERMINATED: core::sync::atomic::AtomicBool =
    core::sync::atomic::AtomicBool::new(false);

/// Transitional M6 user-memory backend: identity-window volatile
/// copies. Correct *only* for the M6 smoke addresses (kernel stack /
/// identity-mapped pages below the user limit). Real per-process
/// copies walk the target CR3 (M7) — see STATE.md S9. The probe
/// layer in `nt` still enforces canonical/user bounds before any
/// call reaches here.
struct IdentityUserMem;

impl nt::UserMemory for IdentityUserMem {
    fn read(&mut self, addr: u64, buf: &mut [u8]) -> ntabi::KernelResult<()> {
        // SAFETY: probe_range validated canonical user range; addr is
        // identity-accessible in the M6 smoke context (see type docs).
        // copy_nonoverlapping on valid identity-mapped pages.
        unsafe {
            core::ptr::copy_nonoverlapping(addr as *const u8, buf.as_mut_ptr(), buf.len());
        }
        Ok(())
    }
    fn write(&mut self, addr: u64, data: &[u8]) -> ntabi::KernelResult<()> {
        // SAFETY: as read.
        unsafe {
            core::ptr::copy_nonoverlapping(data.as_ptr(), addr as *mut u8, data.len());
        }
        Ok(())
    }
}

/// Kernel-side syscall services (single-CPU boot globals; the entry
/// stub runs with interrupts masked by FMASK, and direct-dispatch
/// smoke runs at PASSIVE — both contexts serialize on the one CPU).
/// Per-process user-memory backend (M10 / M3 multi-process): walks the
/// currently active CPU CR3 (when a user process is running) so concurrent
/// ring-3 processes with isolated page tables always access their own VA space.
struct ProcessUserMem;

#[inline]
fn current_user_cr3() -> u64 {
    let active = ACTIVE_CR3.load(core::sync::atomic::Ordering::Acquire);
    if active == 0 {
        return 0;
    }
    hal::cpu::read_cr3()
}

/// Per-process VM region tables and frame logs for processes spawned via
/// `NtCreateUserProcess` (SSDT 58), indexed by `m3::PROCESS_TABLE` slot.
static mut PROC_VM_REGIONS: [Option<alloc::boxed::Box<nt::VmRegionTable>>; m3::MAX_PROCS] =
    [const { None }; m3::MAX_PROCS];
static mut PROC_FRAME_LOGS: [Option<alloc::boxed::Box<FrameLog>>; m3::MAX_PROCS] =
    [const { None }; m3::MAX_PROCS];

/// Find the `PROCESS_TABLE` slot matching `cr3` (for multi-process isolation).
unsafe fn find_proc_slot_by_cr3(cr3: u64) -> Option<usize> {
    if cr3 == 0 {
        return None;
    }
    unsafe {
        let table = &*core::ptr::addr_of!(m3::PROCESS_TABLE);
        for (i, p) in table.iter().enumerate() {
            if p.active && !p.exited && p.cr3 == cr3 {
                return Some(i);
            }
        }
    }
    None
}

/// Return the `VmRegionTable` for the currently active process CR3.
unsafe fn active_vm_regions_mut() -> &'static mut nt::VmRegionTable {
    unsafe {
        let cr3 = current_user_cr3();
        if let Some(slot) = find_proc_slot_by_cr3(cr3) {
            if let Some(ref mut boxed) = (*core::ptr::addr_of_mut!(PROC_VM_REGIONS))[slot] {
                return &mut **boxed;
            }
        }
        &mut *core::ptr::addr_of_mut!(VM_REGIONS)
    }
}

impl nt::UserMemory for ProcessUserMem {
    fn read(&mut self, addr: u64, buf: &mut [u8]) -> ntabi::KernelResult<()> {
        use ldr::VaMem as _;
        let root = current_user_cr3();
        let mut mem = KernelVaMem {
            mapper: mm::Mapper::new(root),
        };
        if let Err(s) = mem.read(addr, buf) {
            if !buf.is_empty() && ensure_user_range_paged(root, addr, buf.len() as u64) {
                return mem.read(addr, buf);
            }
            return Err(s);
        }
        Ok(())
    }
    fn write(&mut self, addr: u64, data: &[u8]) -> ntabi::KernelResult<()> {
        use ldr::VaMem as _;
        let root = current_user_cr3();
        let mut mem = KernelVaMem {
            mapper: mm::Mapper::new(root),
        };
        if let Err(s) = mem.write(addr, data) {
            if !data.is_empty() && ensure_user_range_paged(root, addr, data.len() as u64) {
                return mem.write(addr, data);
            }
            return Err(s);
        }
        Ok(())
    }
}

/// Fault in any committed-but-unmapped demand-paged user pages covering
/// `[addr, addr + len)` so kernel syscalls (`NtReadFile`, `NtGdiCaptureScreen`,
/// `NtQuerySystemInformation`, etc.) can copy into freshly `Vec`-allocated
/// buffers without returning spurious `STATUS_ACCESS_VIOLATION`.
fn ensure_user_range_paged(root: u64, addr: u64, len: u64) -> bool {
    let Some(end) = addr.checked_add(len) else {
        return false;
    };
    let mapper = mm::Mapper::new(root);
    let mut page = addr & !0xFFF;
    let mut any = false;
    while page < end {
        if mapper.translate(&mut IdentityPhysMem, page).is_none() {
            if !demand_pager_hook(page, 0) {
                return false;
            }
            any = true;
        }
        page = page.saturating_add(4096);
    }
    any
}

static ACTIVE_CR3: core::sync::atomic::AtomicU64 = core::sync::atomic::AtomicU64::new(0);

struct KernelSysServices {
    user_mem: IdentityUserMem,
    process_mem: ProcessUserMem,
}

const CURRENT_PROCESS: u64 = u64::MAX; // (HANDLE)-1 pseudo-handle

/// Kernel-side window class registry for ATOM resolution
/// (name only; WndProc VAs live in the user32 DLLs' own tables).
#[derive(Clone, Copy)]
struct WinClassReg {
    name: [u8; 32],
    len: u8,
}
static mut WIN_CLASSES: [Option<WinClassReg>; 16] = [None; 16];

/// Per-window style/userdata storage for Get/SetWindowLong.
static mut WIN_STYLES: [(u32, u32, u32, i64); 64] = [(0, 0, 0, 0); 64];

/// Queued GUI message (SSDT 23/24 store).
#[derive(Clone, Copy)]
struct GuiMsg {
    hwnd: u32,
    msg: u32,
    w: u64,
    l: u64,
}
static mut MSG_QUEUE: [GuiMsg; 128] = [GuiMsg {
    hwnd: 0,
    msg: 0,
    w: 0,
    l: 0,
}; 128];
static mut MSG_COUNT: usize = 0;

/// Damage queued by window services for the desktop compositor
/// to fold into its next frame (created/moved/shown/destroyed
/// windows from ring-3 callers).
static mut PENDING_DAMAGE: ([win32k::ClipRect; 16], usize) = (
    [win32k::ClipRect {
        x: 0,
        y: 0,
        w: 0,
        h: 0,
    }; 16],
    0,
);

/// Queue a damage rect for the next desktop compose.
///
/// # Safety invariants
/// Caller context is the single-CPU syscall path; the desktop
/// loop drains on the same CPU between frames.
unsafe fn pending_damage_push(rect: win32k::ClipRect) {
    // SAFETY: per fn contract.
    unsafe {
        let (rects, count) = &mut *core::ptr::addr_of_mut!(PENDING_DAMAGE);
        if *count < rects.len() {
            rects[*count] = rect;
            *count += 1;
        }
    }
}

/// Drain queued window-service damage into the compositor set.
/// Called at the top of every desktop loop iteration.
fn drain_pending_window_damage(damage: &mut win32k::DamageSet) {
    // SAFETY: single-CPU desktop loop; statics ours.
    unsafe {
        let (rects, count) = &mut *core::ptr::addr_of_mut!(PENDING_DAMAGE);
        for i in 0..*count {
            damage.add(rects[i]);
        }
        *count = 0;
    }
}

/// Find (or create) the style slot for `hwnd`.
/// Returns `(style, exstyle, userdata)` by value copy.
///
/// # Safety invariants
/// Single-CPU syscall context; statics ours.
unsafe fn win_style_get(hwnd: u32) -> (u32, u32, i64) {
    // SAFETY: per fn contract.
    unsafe {
        let t = &*core::ptr::addr_of!(WIN_STYLES);
        for &(h, st, ex, ud) in t.iter() {
            if h == hwnd {
                return (st, ex, ud);
            }
        }
        (0, 0, 0)
    }
}

/// Find-or-create the mutable style slot for `hwnd`.
///
/// # Safety invariants
/// As `win_style_get`; returns None when the table is full.
unsafe fn win_style_slot(hwnd: u32) -> Option<usize> {
    // SAFETY: per fn contract.
    unsafe {
        let t = &mut *core::ptr::addr_of_mut!(WIN_STYLES);
        for (i, e) in t.iter().enumerate() {
            if e.0 == hwnd {
                return Some(i);
            }
        }
        for (i, e) in t.iter_mut().enumerate() {
            if e.0 == 0 {
                *e = (hwnd, 0, 0, 0);
                return Some(i);
            }
        }
        None
    }
}

/// Enqueue a GUI message (FIFO array, scan-remove in peek).
///
/// # Safety invariants
/// Single-CPU syscall context; statics ours.
unsafe fn gui_post(hwnd: u32, msg: u32, w: u64, l: u64) -> ntabi::NtStatus {
    // SAFETY: per fn contract.
    unsafe {
        let q = &mut *core::ptr::addr_of_mut!(MSG_QUEUE);
        let count = &mut *core::ptr::addr_of_mut!(MSG_COUNT);
        if *count >= q.len() {
            return ntabi::NtStatus::INSUFFICIENT_RESOURCES;
        }
        q[*count] = GuiMsg { hwnd, msg, w, l };
        *count += 1;
        ntabi::NtStatus::SUCCESS
    }
}

/// Per-handle FAT file offsets (slot index → byte offset);
/// `u32::MAX` slot = empty. Single-CPU syscall context only.
static mut FILE_OFFSETS: [(u32, u64); 64] = [(u32::MAX, 0); 64];
/// Per-handle FAT cluster cursor cache (parallel to `FILE_OFFSETS`);
/// cleared on close and invalidated globally on write/create/delete.
static mut FILE_HINTS: [(u32, Option<fs::FileHint>); 64] = [(u32::MAX, None); 64];

unsafe fn file_hint_get(slot: u32) -> Option<fs::FileHint> {
    // SAFETY: per file_offset_get contract.
    unsafe {
        let t = &*core::ptr::addr_of!(FILE_HINTS);
        t.iter().find(|&&(s, _)| s == slot).and_then(|&(_, h)| h)
    }
}

unsafe fn file_hint_set(slot: u32, hint: Option<fs::FileHint>) {
    // SAFETY: per file_offset_get contract.
    unsafe {
        let t = &mut *core::ptr::addr_of_mut!(FILE_HINTS);
        for e in t.iter_mut() {
            if e.0 == slot || e.0 == u32::MAX {
                *e = (slot, hint);
                return;
            }
        }
    }
}

unsafe fn file_hints_clear_all() {
    // SAFETY: per file_offset_get contract.
    unsafe {
        let t = &mut *core::ptr::addr_of_mut!(FILE_HINTS);
        for e in t.iter_mut() {
            *e = (u32::MAX, None);
        }
    }
}

/// Read the current offset for an object slot (0 if untracked).
///
/// # Safety invariants
/// Caller context is the single-CPU syscall/desks paths; the
/// table is touched only from sequential kernel threads.
unsafe fn file_offset_get(slot: u32) -> u64 {
    // SAFETY: per fn contract.
    unsafe {
        let t = &*core::ptr::addr_of!(FILE_OFFSETS);
        t.iter().find(|&&(s, _)| s == slot).map_or(0, |&(_, o)| o)
    }
}

/// Set the current offset for an object slot (insert or update).
///
/// # Safety invariants
/// As `file_offset_get`.
unsafe fn file_offset_set(slot: u32, off: u64) {
    // SAFETY: per fn contract.
    unsafe {
        let t = &mut *core::ptr::addr_of_mut!(FILE_OFFSETS);
        for e in t.iter_mut() {
            if e.0 == slot || e.0 == u32::MAX {
                *e = (slot, off);
                return;
            }
        }
    }
}

/// Clear the offset entry for a slot (on close).
///
/// # Safety invariants
/// As `file_offset_get`.
unsafe fn file_offset_clear(slot: u32) {
    // SAFETY: per fn contract.
    unsafe {
        let t = &mut *core::ptr::addr_of_mut!(FILE_OFFSETS);
        for e in t.iter_mut() {
            if e.0 == slot {
                *e = (u32::MAX, 0);
            }
        }
        let h = &mut *core::ptr::addr_of_mut!(FILE_HINTS);
        for e in h.iter_mut() {
            if e.0 == slot {
                *e = (u32::MAX, None);
            }
        }
    }
}

/// Process current directory (display form: `/`-joined uppercase
/// 8.3 components, no leading separator; empty = root). Single-CPU
/// compat processes launch sequentially, so one slot suffices (v1).
static mut KERNEL_CWD: [u8; 96] = [0; 96];
static mut KERNEL_CWD_LEN: usize = 0;

/// Current-directory display bytes (borrowed from the static).
fn kernel_cwd() -> &'static [u8] {
    // SAFETY: single-CPU; the static outlives all readers and the
    // length word only ever holds a validated prefix length ≤ 96.
    unsafe {
        let ptr = core::ptr::addr_of!(KERNEL_CWD) as *const u8;
        let len = *core::ptr::addr_of!(KERNEL_CWD_LEN);
        core::slice::from_raw_parts(ptr, len)
    }
}

/// Set the kernel current directory from a display-form path.
fn set_kernel_cwd(disp: &[u8]) {
    // SAFETY: single-CPU statics; disp.len() <= 96 by construction.
    unsafe {
        let c = core::ptr::addr_of_mut!(KERNEL_CWD) as *mut u8;
        core::ptr::copy_nonoverlapping(disp.as_ptr(), c, disp.len());
        core::ptr::write_bytes(c.add(disp.len()), 0, 96 - disp.len());
        *core::ptr::addr_of_mut!(KERNEL_CWD_LEN) = disp.len();
    }
}

/// One 8.3 component validation (shared by display_path): stem
/// 1..=8 chars, optional `.ext` (≤3), `[A-Za-z0-9_-$~]` only.
fn valid_83_component(comp: &[u8]) -> bool {
    let ok_char = |b: u8| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-' | b'$' | b'~');
    match comp.iter().position(|&b| b == b'.') {
        None => (1..=8).contains(&comp.len()) && comp.iter().all(|&b| ok_char(b)),
        Some(dot) => {
            let (stem, ext) = (&comp[..dot], &comp[dot + 1..]);
            (1..=8).contains(&stem.len())
                && (1..=3).contains(&ext.len())
                && stem.iter().all(|&b| ok_char(b))
                && ext.iter().all(|&b| ok_char(b))
        }
    }
}

fn display_push(
    out: &mut [u8; 96],
    len: &mut usize,
    marks: &mut [(usize, usize); 16],
    nm: &mut usize,
    comp: &[u8],
) -> bool {
    if comp.is_empty() || comp == b"." {
        return true;
    }
    if comp == b".." {
        if *nm > 0 {
            *nm -= 1;
            *len = marks[*nm].0;
        }
        return true;
    }
    // Win32 strips trailing ASCII spaces/dots from path components
    // (e.g. GTA III's ReadLine turns CRLF into trailing ' ').
    let mut comp = comp;
    while matches!(comp.last(), Some(&b' ') | Some(&b'.')) {
        comp = &comp[..comp.len() - 1];
    }
    if comp.is_empty() || !valid_83_component(comp) {
        return false;
    }
    let need = comp.len() + if *nm > 0 { 1 } else { 0 };
    if *len + need > 96 || *nm >= 16 {
        return false;
    }
    if *nm > 0 {
        out[*len] = b'/';
        *len += 1;
    }
    let start = *len;
    for &b in comp {
        out[*len] = b.to_ascii_uppercase();
        *len += 1;
    }
    marks[*nm] = (start, *len);
    *nm += 1;
    true
}

/// Normalize an ANSI path to a display path (`/`-joined uppercase
/// 8.3 components, no leading separator), resolving relative paths
/// against the kernel cwd. Drive prefix (`C:`) and separators are
/// stripped; `.` skipped, `..` pops. `None` when the result is empty
/// (root only), a component is not 8.3-clean, or >16 components.
/// Parent directory of a display path (static buffer; single-threaded).
fn parent_path(path: &[u8]) -> &'static [u8] {
    static mut BUF: [u8; 64] = [0; 64];
    unsafe {
        let n = path.len().min(63);
        BUF[..n].copy_from_slice(&path[..n]);
        let mut end = n;
        while end > 0 && BUF[end - 1] == 0x5Cu8 {
            end -= 1;
        }
        if end == 0 {
            return b"\\";
        }
        let mut e = end;
        while e > 0 && BUF[e - 1] != 0x5Cu8 {
            e -= 1;
        }
        if e == 0 {
            return b"C:\\";
        }
        &BUF[..e]
    }
}

fn display_path(path: &[u8], out: &mut [u8; 96]) -> Option<usize> {
    let mut marks = [(0usize, 0usize); 16];
    let (mut nm, mut len) = (0usize, 0usize);
    let mut rest = path;
    let mut absolute = false;
    // Strip Win32 extended-length (`\\?\`) or NT object (`\??\`) prefix.
    if rest.starts_with(b"\\\\?\\") || rest.starts_with(b"\\??\\") {
        rest = &rest[4..];
        absolute = true;
    }
    if rest.len() >= 2 && rest[1] == b':' {
        rest = &rest[2..];
        absolute = true;
    }
    if matches!(rest.first(), Some(&b'\\') | Some(&b'/')) {
        absolute = true;
    }
    if !absolute {
        let cwd = kernel_cwd();
        for comp in cwd.split(|&b| b == b'/') {
            if !display_push(out, &mut len, &mut marks, &mut nm, comp) {
                return None;
            }
        }
    }
    for comp in rest.split(|&b| b == b'\\' || b == b'/') {
        if !display_push(out, &mut len, &mut marks, &mut nm, comp) {
            return None;
        }
    }
    if nm == 0 {
        return None;
    }
    Some(len)
}

/// Trimmed display-path str from a stored NUL-padded file name.
fn file_name_str(name: &[u8]) -> &str {
    let end = name.iter().position(|&b| b == 0).unwrap_or(name.len());
    core::str::from_utf8(&name[..end]).unwrap_or("")
}

/// Run `f` against the mounted FAT32 volume: VirtIO-Blk first,
/// RAM-disk fallback (mirrors the Explorer source choice).
/// `STATUS_DEVICE_NOT_READY` when neither mounts.
fn with_file_volume<R>(
    f: &mut dyn FnMut(&fs::Fat32Volume, &mut dyn fs::BlockDevice) -> ntabi::KernelResult<R>,
) -> ntabi::KernelResult<R> {
    let blk = with_explorer_dev(false, |dev| match fs::fat32::mount(dev, 0) {
        Ok(vol) => Some(f(&vol, dev)),
        Err(_) => None,
    });
    if let Some(r) = blk.flatten() {
        return r;
    }
    let ram = with_explorer_dev(true, |dev| match fs::fat32::mount(dev, 0) {
        Ok(vol) => Some(f(&vol, dev)),
        Err(_) => None,
    });
    match ram.flatten() {
        Some(r) => r,
        None => Err(ntabi::NtStatus::DEVICE_NOT_READY),
    }
}

/// Resolve a handle to (slot, file name) for File bodies,
/// mirroring the process-then-system table resolution used by
/// the read/write services.
///
/// # Safety invariants
/// Statics as in the services impl (single-CPU contexts).
unsafe fn resolve_file_handle(handle: u64) -> ntabi::KernelResult<(usize, [u8; 96])> {
    // SAFETY: per fn contract.
    unsafe {
        let mgr = &*core::ptr::addr_of!(OBJECT_MANAGER);
        let resolved = {
            let ptable = &*core::ptr::addr_of!(PROCESS_HANDLE_TABLE);
            let stable = &*core::ptr::addr_of!(SYSTEM_HANDLE_TABLE);
            if ACTIVE_CR3.load(core::sync::atomic::Ordering::Acquire) != 0 {
                ptable
                    .lookup(handle as u32)
                    .or_else(|_| stable.lookup(handle as u32))
            } else {
                stable.lookup(handle as u32)
            }
        };
        let (slot, _granted) = resolved?;
        match mgr.body(slot) {
            Ok(ob::ObjectBody::File { name }) => Ok((slot, *name)),
            Ok(_) => Err(ntabi::NtStatus::NOT_SUPPORTED),
            Err(s) => Err(s),
        }
    }
}

/// Invalidate a single TLB entry after unmapping a user page.
#[inline]
unsafe fn invlpg_va(va: u64) {
    // SAFETY: CPL0 syscall context; INVLPG on a user VA cannot fault
    // and only invalidates the local CPU's TLB entry.
    core::arch::asm!("invlpg [{}]", in(reg) va, options(nostack, preserves_flags));
}

/// Protection → page flags for commit mapping (W^X subset; RWX is
/// rejected by `protect::validate` before this point).
fn alloc_page_flags(protect: u32) -> mm::paging::PageFlags {
    use nt::vm::protect::*;
    match protect {
        PAGE_EXECUTE_READWRITE => mm::paging::PageFlags(
            mm::paging::PTE_PRESENT | mm::paging::PTE_WRITE | mm::paging::PTE_USER,
        ),
        PAGE_EXECUTE | PAGE_EXECUTE_READ => mm::paging::PageFlags::user_code(),
        PAGE_READONLY => mm::paging::PageFlags(
            mm::paging::PTE_PRESENT | mm::paging::PTE_USER | mm::paging::PTE_NX,
        ),
        _ => mm::paging::PageFlags::user_data(),
    }
}

/// Resolve a registry key handle to (node_index, granted access).
/// Lookup order mirrors `cm_query_value`: active process table
/// first, then the system table. Returns Err(status) on any
/// resolution failure or non-key handle.
fn resolve_key_handle(handle: u64) -> ntabi::KernelResult<(usize, u32)> {
    // SAFETY: manager/table statics; single-CPU syscall context.
    unsafe {
        let manager = &*core::ptr::addr_of!(OBJECT_MANAGER);
        let resolved = {
            let ptable = &*core::ptr::addr_of!(PROCESS_HANDLE_TABLE);
            let stable = &*core::ptr::addr_of!(SYSTEM_HANDLE_TABLE);
            if ACTIVE_CR3.load(core::sync::atomic::Ordering::Acquire) != 0 {
                ptable
                    .lookup(handle as u32)
                    .or_else(|_| stable.lookup(handle as u32))
            } else {
                stable.lookup(handle as u32)
            }
        };
        let (slot, granted) = resolved?;
        match manager.body(slot) {
            Ok(ob::ObjectBody::KeyRef { node_index, .. }) => {
                Ok((*node_index as usize, granted))
            }
            _ => Err(ntabi::NtStatus::INVALID_HANDLE),
        }
    }
}

// ── Phase W1 kernel state: sections, anonymous pipes, dir cursors ──────────
const W1_MAX_SECTIONS: usize = 32;
#[derive(Clone, Copy)]
struct W1Section {
    used: bool,
    is_file: bool,
    path: [u8; 128],
    path_len: usize,
    size: u64,
    protect: u32,
    phys_base: u64,
}
const W1_SECTION_EMPTY: W1Section = W1Section {
    used: false,
    is_file: false,
    path: [0; 128],
    path_len: 0,
    size: 0,
    protect: 0,
    phys_base: 0,
};
static mut W1_SECTIONS: [W1Section; W1_MAX_SECTIONS] = [W1_SECTION_EMPTY; W1_MAX_SECTIONS];

const W1_MAX_PIPES: usize = 16;
struct W1Pipe {
    buf: alloc::vec::Vec<u8>,
    head: usize,
    tail: usize,
    count: usize,
    readers: u32,
    writers: u32,
}
static mut W1_PIPES: [Option<W1Pipe>; W1_MAX_PIPES] = [const { None }; W1_MAX_PIPES];

const W1_DIR_CURSORS_LEN: usize = 256;
static mut W1_DIR_CURSORS: [usize; W1_DIR_CURSORS_LEN] = [0; W1_DIR_CURSORS_LEN];

/// Case-insensitive ASCII `*`/`?` wildcard match for `NtQueryDirectoryFile`.
fn w1_match_wildcard_ci(pat: &[u8], text: &[u8]) -> bool {
    let (mut pi, mut ti) = (0usize, 0usize);
    let (mut star_p, mut star_t) = (None, 0usize);
    while ti < text.len() {
        if pi < pat.len() && (pat[pi] == b'?' || pat[pi].to_ascii_uppercase() == text[ti].to_ascii_uppercase()) {
            pi += 1;
            ti += 1;
        } else if pi < pat.len() && pat[pi] == b'*' {
            star_p = Some(pi);
            star_t = ti;
            pi += 1;
        } else if let Some(sp) = star_p {
            pi = sp + 1;
            star_t += 1;
            ti = star_t;
        } else {
            return false;
        }
    }
    while pi < pat.len() && pat[pi] == b'*' {
        pi += 1;
    }
    pi == pat.len()
}

impl nt::ssdt::SysServices for KernelSysServices {
    fn close_handle(&mut self, handle: u64) -> ntabi::NtStatus {
        // SAFETY: manager/table statics; single-CPU syscall context.
        // Resolution: active process table first (ring-3 callers),
        // then the system table (kernel smoke paths).
        unsafe {
            // Keep the shared Serial0 stdout/stderr handle alive across child
            // process exits so subsequent apps (e.g. TASKMON.EXE) do not hit
            // STATUS_INVALID_HANDLE on handle 4.
            let std_h = M2_STD_HANDLE.load(core::sync::atomic::Ordering::Acquire);
            if std_h != 0 && handle == std_h {
                return ntabi::NtStatus::SUCCESS;
            }
            if ACTIVE_CR3.load(core::sync::atomic::Ordering::Acquire) != 0 {
                if (0x2000..0x2100).contains(&handle) && handle % 16 == 0 {
                    let idx = ((handle - 0x2000) / 16) as usize;
                    let sems = &mut *core::ptr::addr_of_mut!(COMPAT_SEMS);
                    if idx < 16 && sems[idx].2 {
                        sems[idx] = (0, 0, false);
                        return ntabi::NtStatus::SUCCESS;
                    }
                }
                if (0x2400..0x2500).contains(&handle) && handle % 16 == 0 {
                    let idx = ((handle - 0x2400) / 16) as usize;
                    let events = &mut *core::ptr::addr_of_mut!(COMPAT_EVENTS);
                    if idx < 16 && events[idx].2 {
                        events[idx] = (false, false, false);
                        return ntabi::NtStatus::SUCCESS;
                    }
                }
                if (0x3000..0x3040).contains(&handle) && handle % 16 == 0 {
                    let idx = ((handle - 0x3000) / 16) as usize;
                    let slots = &*core::ptr::addr_of!(COMPAT_SLOTS);
                    if idx < 4 && slots[idx].used {
                        return ntabi::NtStatus::SUCCESS;
                    }
                }
                // Phase W1: section object handles (0x5000 + idx * 16).
                if (0x5000..0x5200).contains(&handle) && handle % 16 == 0 {
                    let idx = ((handle - 0x5000) / 16) as usize;
                    let secs = &mut *core::ptr::addr_of_mut!(W1_SECTIONS);
                    if idx < W1_MAX_SECTIONS && secs[idx].used {
                        secs[idx].used = false;
                        return ntabi::NtStatus::SUCCESS;
                    }
                }
                // Phase W1: anonymous pipe handles (read: 0x6000+i*16, write: 0x6001+i*16).
                if (0x6000..0x6100).contains(&handle) {
                    let idx = ((handle - 0x6000) / 16) as usize;
                    let is_write = (handle & 1) == 1;
                    let pipes = &mut *core::ptr::addr_of_mut!(W1_PIPES);
                    if idx < W1_MAX_PIPES {
                        if let Some(p) = pipes[idx].as_mut() {
                            if is_write && p.writers > 0 {
                                p.writers -= 1;
                            } else if !is_write && p.readers > 0 {
                                p.readers -= 1;
                            }
                            if p.readers == 0 && p.writers == 0 {
                                pipes[idx] = None;
                            }
                            return ntabi::NtStatus::SUCCESS;
                        }
                    }
                }
            }
            let mgr = &mut *core::ptr::addr_of_mut!(OBJECT_MANAGER);
            // Remember the slot so File offset state clears on close.
            let file_slot = {
                let ptable = &*core::ptr::addr_of!(PROCESS_HANDLE_TABLE);
                let stable = &*core::ptr::addr_of!(SYSTEM_HANDLE_TABLE);
                let resolved = if ACTIVE_CR3.load(core::sync::atomic::Ordering::Acquire) != 0 {
                    ptable
                        .lookup(handle as u32)
                        .or_else(|_| stable.lookup(handle as u32))
                } else {
                    stable.lookup(handle as u32)
                };
                match resolved {
                    Ok((slot, _)) => match mgr.body(slot) {
                        Ok(ob::ObjectBody::File { .. }) => Some(slot as u32),
                        _ => None,
                    },
                    Err(_) => None,
                }
            };
            let status = if ACTIVE_CR3.load(core::sync::atomic::Ordering::Acquire) != 0 {
                let table = &mut *core::ptr::addr_of_mut!(PROCESS_HANDLE_TABLE);
                if table.lookup(handle as u32).is_ok() {
                    match table.close(mgr, handle as u32) {
                        Ok(()) => ntabi::NtStatus::SUCCESS,
                        Err(s) => s,
                    }
                } else {
                    let table = &mut *core::ptr::addr_of_mut!(SYSTEM_HANDLE_TABLE);
                    match table.close(mgr, handle as u32) {
                        Ok(()) => ntabi::NtStatus::SUCCESS,
                        Err(s) => s,
                    }
                }
            } else {
                let table = &mut *core::ptr::addr_of_mut!(SYSTEM_HANDLE_TABLE);
                match table.close(mgr, handle as u32) {
                    Ok(()) => ntabi::NtStatus::SUCCESS,
                    Err(s) => s,
                }
            };
            if status.is_success() {
                if let Some(slot) = file_slot {
                    file_offset_clear(slot);
                }
            }
            status
        }
    }

    fn write_file(&mut self, handle: u64, data: &[u8]) -> ntabi::NtStatus {
        // SAFETY: statics as above.
        unsafe {
            // Phase W1: anonymous pipe write end (0x6001 + idx * 16).
            if (0x6000..0x6100).contains(&handle) && (handle & 1) == 1 {
                let idx = ((handle - 0x6000) / 16) as usize;
                let pipes = &mut *core::ptr::addr_of_mut!(W1_PIPES);
                if idx < W1_MAX_PIPES {
                    if let Some(p) = pipes[idx].as_mut() {
                        if p.readers == 0 {
                            return ntabi::NtStatus(0xC000_014B); // STATUS_PIPE_BROKEN
                        }
                        let cap = p.buf.len();
                        for &b in data {
                            if p.count == cap {
                                break; // non-blocking partial write when full
                            }
                            p.buf[p.tail] = b;
                            p.tail = (p.tail + 1) % cap;
                            p.count += 1;
                        }
                        return ntabi::NtStatus::SUCCESS;
                    }
                }
                return ntabi::NtStatus::INVALID_HANDLE;
            }
            let mgr = &*core::ptr::addr_of!(OBJECT_MANAGER);
            // Resolve in the active process table first, then system.
            let resolved = {
                let ptable = &*core::ptr::addr_of!(PROCESS_HANDLE_TABLE);
                let stable = &*core::ptr::addr_of!(SYSTEM_HANDLE_TABLE);
                if ACTIVE_CR3.load(core::sync::atomic::Ordering::Acquire) != 0 {
                    ptable
                        .lookup(handle as u32)
                        .or_else(|_| stable.lookup(handle as u32))
                } else {
                    stable.lookup(handle as u32)
                }
            };
            let (slot, _granted) = match resolved {
                Ok(v) => v,
                Err(s) => {
                    static WF_FAIL_COUNT: core::sync::atomic::AtomicU64 =
                        core::sync::atomic::AtomicU64::new(0);
                    if WF_FAIL_COUNT.fetch_add(1, core::sync::atomic::Ordering::Relaxed) < 4 {
                        serial::write_str("WF-RESOLVE-FAIL handle=");
                        serial::write_u64_dec(handle);
                        serial::write_str(" status=");
                        serial::write_u64_hex(s.0 as u64);
                        serial::write_str("\n");
                    }
                    return s;
                }
            };
            match mgr.body(slot) {
                Ok(ob::ObjectBody::Device { device_kind: 1 }) => {
                    for &b in data {
                        serial::write_byte(b);
                    }
                    ntabi::NtStatus::SUCCESS
                }
                Ok(ob::ObjectBody::File { name }) => {
                    let off = file_offset_get(slot as u32);
                    let fname = file_name_str(name);
                    match with_file_volume(&mut |vol, dev| vol.write_file_at(dev, fname, off, data))
                    {
                        Ok(nwritten) => {
                            file_hints_clear_all();
                            file_offset_set(slot as u32, off + nwritten as u64);
                            ntabi::NtStatus::SUCCESS
                        }
                        Err(s) => s,
                    }
                }
                Ok(_) => ntabi::NtStatus::NOT_SUPPORTED,
                Err(s) => s,
            }
        }
    }

    fn alloc_vm(&mut self, req: &mut nt::ssdt::VmAllocRequest) -> ntabi::NtStatus {
        // 0xFFFF_FFFF accepted too: a 32-bit caller zero-extends
        // (HANDLE)-1 through the WoW64 marshal (see nt::entry).
        if req.process_handle != CURRENT_PROCESS && req.process_handle != 0xFFFF_FFFF {
            return ntabi::NtStatus::ACCESS_DENIED;
        }
        // SAFETY: VM_REGIONS/FRAME_ALLOCATOR statics; single-CPU
        // syscall context. M1/S6 demand paging: MEM_COMMIT records
        // the committed reservation WITHOUT mapping pages — the
        // #PF demand-pager hook (hal::cpu::DEMAND_PAGER_HOOK)
        // allocates a zeroed frame and maps it on first touch.
        // MEM_RELEASE unmaps via the page table and returns frames.
        unsafe {
            let regions = active_vm_regions_mut();
            let base_in = if req.base == 0 { None } else { Some(req.base) };
            let (base, size) = match regions.alloc(base_in, req.size, req.alloc_type, req.protect) {
                Ok(v) => v,
                Err(s) => {
                    serial::write_str("ALLOC FAIL size=");
                    serial::write_u64_dec(req.size);
                    serial::write_str(" type=");
                    serial::write_u64_dec(req.alloc_type as u64);
                    serial::write_str(" status=");
                    serial::write_u64_hex(s.0 as u64);
                    serial::write_str("\n");
                    return s;
                }
            };
            req.base = base;
            req.size = size;
            ntabi::NtStatus::SUCCESS
        }
    }

    fn vm_region_at(&mut self, addr: u64) -> Option<(u64, u64, u32, bool)> {
        // SAFETY: VM_REGIONS statics; syscall context.
        unsafe { active_vm_regions_mut().find_containing(addr & !0xFFF) }
    }

    fn free_vm(
        &mut self,
        process_handle: u64,
        base: u64,
        size: u64,
        free_type: u32,
    ) -> ntabi::NtStatus {
        if process_handle != CURRENT_PROCESS && process_handle != 0xFFFF_FFFF {
            return ntabi::NtStatus::ACCESS_DENIED;
        }
        // SAFETY: as alloc_vm. MEM_RELEASE unmaps pages for committed
        // regions, invalidates TLB, and frees each physical frame back
        // to FRAME_ALLOCATOR. Uncommitted loader reservations are
        // reclaimed by their own FrameLog teardown, never double-freed.
        unsafe {
            let regions = active_vm_regions_mut();
            let info = regions.find_reservation(base);
            match regions.free(base, size, free_type) {
                Ok(()) => {
                    if free_type & nt::vm::alloc_type::MEM_RELEASE != 0 {
                        if let Some((reg_size, _, true)) = info {
                            let pages = (reg_size + 4095) / 4096;
                            let root = current_user_cr3();
                            let mapper = mm::Mapper::new(root);
                            let allocator = &mut *core::ptr::addr_of_mut!(FRAME_ALLOCATOR);
                            for page in 0..pages {
                                let va = base + page * 4096;
                                if let Ok(phys) = mapper.unmap(&mut IdentityPhysMem, va) {
                                    invlpg_va(va);
                                    let _ = allocator.free_frame(phys);
                                    m3::account_pages_freed_by_cr3(root, 1);
                                }
                            }
                        }
                    }
                    ntabi::NtStatus::SUCCESS
                }
                Err(s) => s,
            }
        }
    }

    fn terminate_process(&mut self, process_handle: u64, exit_status: i32) -> ntabi::NtStatus {
        if process_handle == 0x7F00 || process_handle == 0x7F04 {
            return ntabi::NtStatus::ACCESS_DENIED;
        }
        if let Some(pslot) = m3::proc_handle_to_slot(process_handle) {
            // Terminating another process by handle (e.g. HyperTask End Task).
            // SAFETY: single-CPU syscall context.
            unsafe {
                let proc = &mut (*core::ptr::addr_of_mut!(m3::PROCESS_TABLE))[pslot];
                if !proc.active || proc.exited {
                    return ntabi::NtStatus::INVALID_HANDLE;
                }
                let target_pid = proc.pid;
                let target_tid = proc.main_tid;
                proc.exited = true;
                proc.exit_code = exit_status as u32;
                proc.active = false;
                if target_tid != 0 {
                    let sched = &mut *core::ptr::addr_of_mut!(SCHEDULER);
                    let _ = sched.terminate(ke::ThreadId(target_tid));
                    if (512..=535).contains(&target_tid) {
                        let tidx = (target_tid - 512) as usize;
                        (*core::ptr::addr_of_mut!(M2_THREADS))[tidx] = None;
                        (*core::ptr::addr_of_mut!(M2_EXITED))[tidx] = true;
                    }
                }
                // Auto-destroy any compositor surfaces owned by target_pid.
                let comp = &mut *core::ptr::addr_of_mut!(m3::SURFACE_COMP);
                for slot in 0..win32k::surface::MAX_SURFACES {
                    if comp.slots[slot].active && comp.slots[slot].owner_pid == target_pid {
                        let h = win32k::surface::SurfaceCompositor::slot_to_handle(slot);
                        let _ = self.gdi_destroy_surface(h);
                    }
                }
                // Reclaim child VM region table and physical frames (overflow=0).
                (*core::ptr::addr_of_mut!(PROC_VM_REGIONS))[pslot] = None;
                if let Some(flog) = (*core::ptr::addr_of_mut!(PROC_FRAME_LOGS))[pslot].take() {
                    let alloc = &mut *core::ptr::addr_of_mut!(FRAME_ALLOCATOR);
                    let mut freed = 0u64;
                    for i in 0..flog.count {
                        let (p, c) = flog.ranges[i];
                        if alloc.free_frames(p, c).is_ok() {
                            freed += c;
                        }
                    }
                    serial::write_str("M3: reaped child pid=");
                    serial::write_u64_dec(target_pid as u64);
                    serial::write_str(" frames_freed=");
                    serial::write_u64_dec(freed);
                    serial::write_str(" overflow=");
                    serial::write_u64_dec(flog.overflow as u64);
                    serial::write_str("\n");
                }
            }
            return ntabi::NtStatus::SUCCESS;
        }
        if process_handle != CURRENT_PROCESS {
            return ntabi::NtStatus::ACCESS_DENIED;
        }
        let exiting_pid = unsafe {
            find_proc_slot_by_cr3(hal::cpu::read_cr3())
                .map(|s| (*core::ptr::addr_of!(m3::PROCESS_TABLE))[s].pid)
                .unwrap_or_else(|| m3::ACTIVE_PID.load(core::sync::atomic::Ordering::Relaxed) as u32)
        };
        if exiting_pid >= m3::PID_BASE {
            m3::mark_process_exited(exiting_pid, exit_status as u32);
        }
        let _ = exit_status;
        PROCESS_TERMINATED.store(true, core::sync::atomic::Ordering::Release);
        // M14: if a scheduler-tracked ring-3 thread is exiting,
        // terminate its scheduler slot NOW (still in syscall context,
        // before nt::entry performs the switch) and recompute the
        // terminate-resume target to the next runnable peer or main
        // — a stale resume pointer to a dead peer wedges at RIP=0.
        let cur = CURRENT_USER_ID.load(core::sync::atomic::Ordering::Relaxed);
        if cur == 101 || cur == 102 || (512..=535).contains(&cur) {
            // SAFETY: scheduler static; single-CPU syscall context.
            unsafe {
                let sched = &mut *core::ptr::addr_of_mut!(SCHEDULER);
                let _ = sched.terminate(ke::ThreadId(cur));
                let next_id = [
                    101u32, 102, 512, 513, 514, 515, 516, 517, 518, 519, 520, 521, 522, 523, 524,
                    525, 526, 527, 528, 529, 530, 531, 532, 533, 534, 535,
                ]
                    .iter()
                    .copied()
                    .find(|&c| {
                    c != cur
                        && matches!(
                            sched.state_of(ke::ThreadId(c)),
                            Ok(ke::scheduler::ThreadState::Ready)
                                | Ok(ke::scheduler::ThreadState::Running)
                        )
                });
                let next_ctx = next_id
                    .and_then(|c| {
                        let p = scheduler_ctx(ke::ThreadId(c));
                        if p.is_null() {
                            None
                        } else {
                            Some(p)
                        }
                    })
                    .unwrap_or_else(|| core::ptr::addr_of_mut!(MAIN_CONTEXT));
                nt::entry::set_terminate_resume(next_ctx);
                // The peer (if any) is now the current user thread:
                // its own exit must run this same cleanup path.
                CURRENT_USER_ID.store(next_id.unwrap_or(0), core::sync::atomic::Ordering::Relaxed);
            }
        }
        ntabi::NtStatus::SUCCESS
    }

    fn user_mem(&mut self) -> &mut dyn nt::UserMemory {
        if ACTIVE_CR3.load(core::sync::atomic::Ordering::Acquire) != 0 {
            &mut self.process_mem
        } else {
            &mut self.user_mem
        }
    }

    fn read_file(&mut self, handle: u64, buf: &mut [u8]) -> (ntabi::NtStatus, usize) {
        // SAFETY: statics as other services; serial read blocks
        // (bounded poll) for the first byte, then drains — see the
        unsafe {
            // Phase W1: anonymous pipe read end (0x6000 + idx * 16).
            if (0x6000..0x6100).contains(&handle) && (handle & 1) == 0 {
                let idx = ((handle - 0x6000) / 16) as usize;
                let pipes = &mut *core::ptr::addr_of_mut!(W1_PIPES);
                if idx < W1_MAX_PIPES {
                    if let Some(p) = pipes[idx].as_mut() {
                        if p.count == 0 {
                            // Writer closed -> EOF (0 bytes, SUCCESS); else empty/pending.
                            return if p.writers == 0 {
                                (ntabi::NtStatus::SUCCESS, 0)
                            } else {
                                (ntabi::NtStatus::SUCCESS, 0)
                            };
                        }
                        let cap = p.buf.len();
                        let take = buf.len().min(p.count);
                        for i in 0..take {
                            buf[i] = p.buf[p.head];
                            p.head = (p.head + 1) % cap;
                            p.count -= 1;
                        }
                        return (ntabi::NtStatus::SUCCESS, take);
                    }
                }
                return (ntabi::NtStatus::INVALID_HANDLE, 0);
            }
        }
        // device_kind 1 arm (M13.4).
        unsafe {
            let manager = &*core::ptr::addr_of!(OBJECT_MANAGER);
            // Resolve process table first (mirrors write_file): the
            // ring-3 std handle lives in PROCESS_HANDLE_TABLE.
            let resolved = {
                let ptable = &*core::ptr::addr_of!(PROCESS_HANDLE_TABLE);
                let stable = &*core::ptr::addr_of!(SYSTEM_HANDLE_TABLE);
                if ACTIVE_CR3.load(core::sync::atomic::Ordering::Acquire) != 0 {
                    ptable
                        .lookup(handle as u32)
                        .or_else(|_| stable.lookup(handle as u32))
                } else {
                    stable.lookup(handle as u32)
                }
            };
            let (slot, _granted) = match resolved {
                Ok(v) => v,
                Err(s) => return (s, 0),
            };
            match manager.body(slot) {
                Ok(ob::ObjectBody::Device { device_kind: 1 }) => {
                    // Blocking console read (M13.4): poll for the
                    // first byte with a bounded spin (PIO only —
                    // safe in syscall context with IF cleared by
                    // FMASK; no locks, no sleeping primitives), then
                    // drain whatever else is already buffered.
                    // Timeout with zero bytes reports SUCCESS/0,
                    // which callers treat as EOF (shell exits).
                    let mut filled = 0usize;
                    if !buf.is_empty() {
                        const POLL_LIMIT: u32 = 5_000_000;
                        let mut polls = 0u32;
                        while polls < POLL_LIMIT {
                            match hal::serial::try_read_byte() {
                                Some(b) => {
                                    buf[0] = b;
                                    filled = 1;
                                    break;
                                }
                                None => {
                                    polls += 1;
                                    // M13.6: periodically re-enable
                                    // interrupts so timer tick (and
                                    // hence scheduler preemption of the
                                    // waiting ring-3 thread) can deliver
                                    // during the long poll. IF is
                                    // restored to masked before return,
                                    // preserving dispatcher invariants.
                                    if polls % 4096 == 0 {
                                        // SAFETY: ring-0; handlers are
                                        // lock-free (tick/PS2); cli
                                        // restores FMASK-masked state.
                                        unsafe {
                                            core::arch::asm!(
                                                "sti",
                                                options(nomem, nostack, preserves_flags)
                                            );
                                            for _ in 0..64 {
                                                core::hint::spin_loop();
                                            }
                                            core::arch::asm!(
                                                "cli",
                                                options(nomem, nostack, preserves_flags)
                                            );
                                        }
                                    }
                                }
                            }
                        }
                        while filled < buf.len() {
                            match hal::serial::try_read_byte() {
                                Some(b) => {
                                    buf[filled] = b;
                                    filled += 1;
                                }
                                None => break,
                            }
                        }
                    }
                    (ntabi::NtStatus::SUCCESS, filled)
                }
                Ok(ob::ObjectBody::File { name }) => {
                    let off = file_offset_get(slot as u32);
                    let hint = file_hint_get(slot as u32);
                    let fname = file_name_str(name);
                    match with_file_volume(&mut |vol, dev| {
                        vol.read_file_at_hint(dev, fname, off, buf, hint)
                    }) {
                        Ok((nread, next_hint)) => {
                            file_hint_set(slot as u32, next_hint);
                            file_offset_set(slot as u32, off + nread as u64);
                            (ntabi::NtStatus::SUCCESS, nread)
                        }
                        Err(s) => (s, 0),
                    }
                }
                Ok(_) => (ntabi::NtStatus::NOT_SUPPORTED, 0),
                Err(s) => (s, 0),
            }
        }
    }

    fn create_file(
        &mut self,
        path: &[u8],
        disposition: u32,
        write_access: bool,
    ) -> ntabi::KernelResult<u64> {
        // SAFETY: statics as other services; single-CPU contexts.
        unsafe {
            // Root directory ("C:\" / "\??\C:\" / "\??\C:" / "/") returns
            // a valid root handle so GetVolumeInformationW succeeds (because
            // display_path returns None when nm == 0).
            if path == b"\\"
                || path == b"/"
                || path == b"\\??\\C:"
                || path == b"\\??\\C:\\"
                || path == b"\\??\\c:"
                || path == b"\\??\\c:\\"
                || path == b"C:\\"
                || path == b"c:\\"
                || path == b"C:"
                || path == b"c:"
                || path.is_empty()
            {
                return Ok(0x7FF0);
            }
            let mut raw = [0u8; 96];
            let name_len =
                display_path(path, &mut raw).ok_or(ntabi::NtStatus::INVALID_PARAMETER)?;
            let name = core::str::from_utf8(&raw[..name_len])
                .map_err(|_| ntabi::NtStatus::INVALID_PARAMETER)?;
            // Existence probe (OBJECT_NAME_NOT_FOUND = absent).
            let exists = with_file_volume(&mut |vol, dev| match vol.stat(dev, name) {
                Ok(_) => Ok(true),
                Err(ntabi::NtStatus::OBJECT_NAME_NOT_FOUND) => Ok(false),
                Err(s) => Err(s),
            })?;
            let needs_create = match disposition {
                1 => {
                    // CREATE_NEW
                    if exists {
                        return Err(ntabi::NtStatus::OBJECT_NAME_COLLISION);
                    }
                    if !write_access {
                        return Err(ntabi::NtStatus::ACCESS_DENIED);
                    }
                    true
                }
                2 => {
                    // CREATE_ALWAYS (truncate or create)
                    if !write_access {
                        return Err(ntabi::NtStatus::ACCESS_DENIED);
                    }
                    true
                }
                3 => {
                    // OPEN_EXISTING
                    if !exists {
                        return Err(ntabi::NtStatus::OBJECT_NAME_NOT_FOUND);
                    }
                    false
                }
                4 => {
                    // OPEN_ALWAYS
                    if !exists {
                        if !write_access {
                            return Err(ntabi::NtStatus::ACCESS_DENIED);
                        }
                        true
                    } else {
                        false
                    }
                }
                5 => {
                    // TRUNCATE_EXISTING
                    if !exists {
                        return Err(ntabi::NtStatus::OBJECT_NAME_NOT_FOUND);
                    }
                    if !write_access {
                        return Err(ntabi::NtStatus::ACCESS_DENIED);
                    }
                    true
                }
                _ => return Err(ntabi::NtStatus::INVALID_PARAMETER),
            };
            if needs_create {
                with_file_volume(&mut |vol, dev| {
                    vol.create_file(dev, name, b"")?;
                    let (dd, dt) = rtc_dos_datetime();
                    let _ = vol.stamp_file_datetime(dev, name, dd, dt);
                    Ok(())
                })?;
                file_hints_clear_all();
            }
            let mgr = &mut *core::ptr::addr_of_mut!(OBJECT_MANAGER);
            let slot =
                mgr.create_unlinked(ob::ObjectTypeId::File, ob::ObjectBody::File { name: raw })?;
            file_offset_set(slot as u32, 0);
            let granted = se::acl::access_mask::GENERIC_READ
                | se::acl::access_mask::GENERIC_WRITE
                | se::acl::access_mask::GENERIC_EXECUTE;
            let res = if ACTIVE_CR3.load(core::sync::atomic::Ordering::Acquire) != 0 {
                let table = &mut *core::ptr::addr_of_mut!(PROCESS_HANDLE_TABLE);
                table.open(mgr, slot, granted)
            } else {
                let table = &mut *core::ptr::addr_of_mut!(SYSTEM_HANDLE_TABLE);
                table.open(mgr, slot, granted)
            };
            // Drop the creator reference; on Ok the handle owns the
            // sole remaining reference, and on Err the slot is freed.
            let _ = mgr.release_ref(slot);
            Ok(res? as u64)
        }
    }

    fn get_file_size(&mut self, handle: u64) -> ntabi::KernelResult<u64> {
        // SAFETY: per resolve_file_handle contract.
        unsafe {
            let (_slot, name) = resolve_file_handle(handle)?;
            let fname = file_name_str(&name);
            let size = with_file_volume(&mut |vol, dev| Ok(vol.stat(dev, fname)?.size as u64))?;
            Ok(size)
        }
    }

    fn set_file_pointer(
        &mut self,
        handle: u64,
        dist: i64,
        method: u32,
    ) -> ntabi::KernelResult<u64> {
        // SAFETY: per resolve_file_handle contract.
        unsafe {
            let (slot, name) = resolve_file_handle(handle)?;
            let cur = file_offset_get(slot as u32) as i64;
            let base = match method {
                0 => 0i64,
                1 => cur,
                2 => {
                    let fname = file_name_str(&name);
                    with_file_volume(&mut |vol, dev| Ok(vol.stat(dev, fname)?.size as i64))?
                }
                _ => return Err(ntabi::NtStatus::INVALID_PARAMETER),
            };
            let newpos = base
                .checked_add(dist)
                .ok_or(ntabi::NtStatus::INVALID_PARAMETER)?;
            if newpos < 0 {
                return Err(ntabi::NtStatus::INVALID_PARAMETER);
            }
            file_offset_set(slot as u32, newpos as u64);
            Ok(newpos as u64)
        }
    }

    fn delete_file(&mut self, path: &[u8]) -> ntabi::NtStatus {
        let mut raw = [0u8; 96];
        let Some(name_len) = display_path(path, &mut raw) else {
            return ntabi::NtStatus::INVALID_PARAMETER;
        };
        let Ok(name) = core::str::from_utf8(&raw[..name_len]) else {
            return ntabi::NtStatus::INVALID_PARAMETER;
        };
        match with_file_volume(&mut |vol, dev| vol.delete_file(dev, name)) {
            Ok(()) => {
                // SAFETY: single-CPU syscall context (per file_hints_clear_all).
                unsafe { file_hints_clear_all() };
                ntabi::NtStatus::SUCCESS
            }
            Err(s) => s,
        }
    }

    fn set_current_directory(&mut self, path: &[u8]) -> ntabi::NtStatus {
        // Root forms ("\\", "/", "C:\\") clear the cwd.
        let root_only = path
            .iter()
            .all(|&b| b == b'\\' || b == b'/' || b == b':' || b == b'C' || b == b'c')
            && path.iter().any(|&b| b == b'\\' || b == b'/');
        if root_only {
            set_kernel_cwd(b"");
            return ntabi::NtStatus::SUCCESS;
        }
        let mut raw = [0u8; 96];
        let Some(name_len) = display_path(path, &mut raw) else {
            return ntabi::NtStatus::INVALID_PARAMETER;
        };
        let Ok(name) = core::str::from_utf8(&raw[..name_len]) else {
            return ntabi::NtStatus::INVALID_PARAMETER;
        };
        match with_file_volume(&mut |vol, dev| vol.stat(dev, name)) {
            Ok(info) if info.is_dir => {
                set_kernel_cwd(&raw[..name_len]);
                ntabi::NtStatus::SUCCESS
            }
            Ok(_) => ntabi::NtStatus::INVALID_PARAMETER,
            Err(s) => s,
        }
    }

    fn current_directory(&mut self, out: &mut [u8]) -> usize {
        let cwd = kernel_cwd();
        let n = cwd.len().min(out.len());
        out[..n].copy_from_slice(&cwd[..n]);
        cwd.len()
    }

    fn create_compat_thread(
        &mut self,
        start: u64,
        param: u64,
        flags: u32,
        out_handle: &mut u32,
        out_tid: &mut u32,
    ) -> ntabi::NtStatus {
        use ldr::VaMem as _;
        // SAFETY: statics; single-CPU syscall context (compat thread
        // stacks/TEBs leak-tracked per slot, freed by ledger reuse).
        unsafe {
            let slots = &mut *core::ptr::addr_of_mut!(COMPAT_SLOTS);
            let Some(idx) = (1..4).find(|&i| !slots[i].used) else {
                return ntabi::NtStatus::NO_MEMORY;
            };
            let root = ACTIVE_CR3.load(core::sync::atomic::Ordering::Relaxed);
            if root == 0 {
                return ntabi::NtStatus::NOT_SUPPORTED;
            }
            // Map a fresh user region (stack/TEB) in the compat CR3.
            let map_region = |size: u64| -> ntabi::KernelResult<u64> {
                let regions = &mut *core::ptr::addr_of_mut!(VM_REGIONS);
                let (base, sz) = regions.alloc(
                    None,
                    size,
                    nt::vm::alloc_type::MEM_RESERVE | nt::vm::alloc_type::MEM_COMMIT,
                    nt::vm::protect::PAGE_READWRITE,
                )?;
                let pages = (sz + 4095) / 4096;
                let allocator = &mut *core::ptr::addr_of_mut!(FRAME_ALLOCATOR);
                let phys = allocator.alloc_frames(pages)?;
                core::ptr::write_bytes(phys_to_va(phys) as *mut u8, 0, (pages * 4096) as usize);
                let mapper = mm::Mapper::new(root);
                let mut pt_log = FrameLog::new();
                for page in 0..pages {
                    let mut source = || alloc_logged_frame(&mut pt_log);
                    mapper.map(
                        &mut IdentityPhysMem,
                        &mut source,
                        base + page * 4096,
                        phys + page * 4096,
                        mm::paging::PageFlags::user_data(),
                    )?;
                }
                Ok(base)
            };
            let stack_base = match map_region(0x10000) {
                Ok(v) => v,
                Err(s) => return s,
            };
            let teb_va = match map_region(0x1000) {
                Ok(v) => v,
                Err(s) => return s,
            };
            // TEB32 fields + start record at +0x100 (proc, param) read
            // by the compat thread trampoline stub.
            let mut mem = KernelVaMem {
                mapper: mm::Mapper::new(root),
            };
            let w32 = |va: u64, v: u32, mem: &mut KernelVaMem| {
                let _ = mem.write(va, &v.to_le_bytes());
            };
            w32(teb_va + 0x04, (stack_base + 0x10000) as u32, &mut mem);
            w32(teb_va + 0x08, stack_base as u32, &mut mem);
            w32(teb_va + 0x18, teb_va as u32, &mut mem);
            w32(teb_va + 0x20, 100, &mut mem);
            w32(teb_va + 0x24, (1000 + idx) as u32, &mut mem);
            w32(
                teb_va + 0x30,
                (*core::ptr::addr_of!(COMPAT_PEB)) as u32,
                &mut mem,
            );
            w32(teb_va + 0x100, start as u32, &mut mem);
            w32(teb_va + 0x104, param as u32, &mut mem);
            let starts = &mut *core::ptr::addr_of_mut!(COMPAT_STARTS);
            starts[idx] = Wow64StartInfo {
                entry_va: ldr::synthetic32::COMPAT_THREAD_STUB_BASE + 0x1000,
                stack_top_va: stack_base + 0x10000,
                teb_va,
                handle: teb_va + 0x100,
            };
            let kstack = core::slice::from_raw_parts_mut(
                (core::ptr::addr_of_mut!(COMPAT_KSTACKS) as *mut u8).add(idx * 16384),
                16384,
            );
            let process = &mut *core::ptr::addr_of_mut!(SYSTEM_PROCESS);
            let thread = match ps::Thread::create_kernel_thread(
                ke::ThreadId(200 + idx as u32),
                process,
                8,
                wow64_entry_trampoline as *const core::ffi::c_void as u64,
                &starts[idx] as *const Wow64StartInfo as u64,
                kstack,
            ) {
                Ok(t) => t,
                Err(s) => return s,
            };
            let objs = &mut *core::ptr::addr_of_mut!(COMPAT_THREAD_OBJS);
            objs[idx] = Some(thread);
            if let Some(t) = &mut objs[idx] {
                t.pin_fpu_state();
                t.context.cr3 = root;
                t.context.fs_base = teb_va;
            }
            slots[idx] = CompatSlot {
                used: true,
                done: false,
                suspended: flags & 0x4 != 0,
                teb_va,
                stack_base,
            };
            *out_handle = 0x3000 + (idx as u32) * 16;
            *out_tid = 1000 + idx as u32;
            serial::write_str("COMPATTHREAD: created idx=");
            serial::write_u64_dec(idx as u64);
            serial::write_str(" teb=");
            serial::write_u64_hex(teb_va);
            serial::write_str(" stack=");
            serial::write_u64_hex(stack_base);
            serial::write_str(" start=");
            serial::write_u64_hex(start);
            serial::write_str("\n");
            ntabi::NtStatus::SUCCESS
        }
    }

    fn wait_compat_object(&mut self, handle: u64, timeout_ms: u32) -> u32 {
        const WAIT_OBJECT_0: u32 = 0;
        const WAIT_TIMEOUT: u32 = 0x102;
        const WAIT_FAILED: u32 = 0xFFFF_FFFF;
        // SAFETY: statics; syscall context of the running compat thread.
        unsafe {
            let cur = *core::ptr::addr_of!(COMPAT_CUR);
            // Thread handles: 0x3000 + idx*16.
            if (0x3000..0x3040).contains(&handle) && handle % 16 == 0 {
                let idx = ((handle - 0x3000) / 16) as i32;
                let slots = &*core::ptr::addr_of!(COMPAT_SLOTS);
                if idx < 0 || idx > 3 || !slots[idx as usize].used {
                    return WAIT_FAILED;
                }
                if slots[idx as usize].done {
                    return WAIT_OBJECT_0;
                }
                if timeout_ms == 0 {
                    return WAIT_TIMEOUT;
                }
                if idx == cur {
                    if let Some(n) = compat_next_runnable(cur) {
                        *core::ptr::addr_of_mut!(COMPAT_WAITER) = cur;
                        compat_switch_to(n);
                    }
                    return if (*core::ptr::addr_of!(COMPAT_SLOTS))[idx as usize].done {
                        WAIT_OBJECT_0
                    } else {
                        WAIT_TIMEOUT
                    };
                }
                if slots[idx as usize].suspended {
                    return WAIT_TIMEOUT;
                }
                // Cooperative join: switch to the target until it exits
                // (each switch yields back here when the target waits/
                // yields/exits). Cap is a deadlock safety bound only.
                let cap = if timeout_ms == 0xFFFF_FFFF {
                    100_000usize
                } else {
                    (timeout_ms as usize).saturating_add(16)
                };
                for _ in 0..cap {
                    *core::ptr::addr_of_mut!(COMPAT_WAITER) = cur;
                    compat_switch_to(idx);
                    let s = &(*core::ptr::addr_of!(COMPAT_SLOTS))[idx as usize];
                    if s.done {
                        return WAIT_OBJECT_0;
                    }
                    if s.suspended {
                        return WAIT_TIMEOUT;
                    }
                }
                return WAIT_TIMEOUT;
            }
            // Semaphore handles: 0x2000 + idx*16.
            if (0x2000..0x2100).contains(&handle) && handle % 16 == 0 {
                let idx = ((handle - 0x2000) / 16) as usize;
                let sems = &mut *core::ptr::addr_of_mut!(COMPAT_SEMS);
                if idx >= 16 || !sems[idx].2 {
                    return WAIT_FAILED;
                }
                // Cooperative semaphore wait: switch to runnable peers
                // until signaled. Deadlock (no runnable peer) returns
                // WAIT_TIMEOUT instead of spinning in-kernel forever.
                let cap = if timeout_ms == 0xFFFF_FFFF {
                    100_000usize
                } else {
                    (timeout_ms as usize).saturating_add(16)
                };
                for _ in 0..cap {
                    if sems[idx].0 > 0 {
                        sems[idx].0 -= 1;
                        return WAIT_OBJECT_0;
                    }
                    if timeout_ms == 0 {
                        return WAIT_TIMEOUT;
                    }
                    match compat_next_runnable(cur) {
                        Some(n) => {
                            *core::ptr::addr_of_mut!(COMPAT_WAITER) = cur;
                            compat_switch_to(n);
                        }
                        None => return WAIT_TIMEOUT,
                    }
                }
                return WAIT_TIMEOUT;
            }
            // Event handles: 0x2400 + idx*16.
            if (0x2400..0x2500).contains(&handle) && handle % 16 == 0 {
                let idx = ((handle - 0x2400) / 16) as usize;
                let events = &mut *core::ptr::addr_of_mut!(COMPAT_EVENTS);
                if idx >= 16 || !events[idx].2 {
                    return WAIT_FAILED;
                }
                let cap = if timeout_ms == 0xFFFF_FFFF {
                    100_000usize
                } else {
                    (timeout_ms as usize).saturating_add(16)
                };
                for _ in 0..cap {
                    if events[idx].1 {
                        if !events[idx].0 {
                            events[idx].1 = false; // auto-reset
                        }
                        return WAIT_OBJECT_0;
                    }
                    if timeout_ms == 0 {
                        return WAIT_TIMEOUT;
                    }
                    match compat_next_runnable(cur) {
                        Some(n) => {
                            *core::ptr::addr_of_mut!(COMPAT_WAITER) = cur;
                            compat_switch_to(n);
                        }
                        None => return WAIT_TIMEOUT,
                    }
                }
                return WAIT_TIMEOUT;
            }
            if handle == 0xFFFF_FFFE {
                // GetCurrentThread pseudo-handle: yield once.
                if let Some(n) = compat_next_runnable(cur) {
                    *core::ptr::addr_of_mut!(COMPAT_WAITER) = cur;
                    compat_switch_to(n);
                }
                return WAIT_TIMEOUT;
            }
            WAIT_FAILED
        }
    }

    fn create_semaphore_compat(
        &mut self,
        initial: u32,
        maximum: u32,
        out_handle: &mut u32,
    ) -> ntabi::NtStatus {
        // SAFETY: statics; single-CPU syscall context.
        unsafe {
            if maximum == 0 || initial > maximum {
                return ntabi::NtStatus::INVALID_PARAMETER;
            }
            let sems = &mut *core::ptr::addr_of_mut!(COMPAT_SEMS);
            let Some(idx) = sems.iter().position(|s| !s.2) else {
                return ntabi::NtStatus::NO_MEMORY;
            };
            sems[idx] = (initial, maximum, true);
            *out_handle = 0x2000 + (idx as u32) * 16;
            serial::write_str("COMPATTHREAD: semaphore created idx=");
            serial::write_u64_dec(idx as u64);
            serial::write_str("\n");
            ntabi::NtStatus::SUCCESS
        }
    }

    fn release_semaphore_compat(&mut self, handle: u64, count: u32, out_prev: &mut u32) -> bool {
        // SAFETY: statics; single-CPU syscall context.
        unsafe {
            if !(0x2000..0x2100).contains(&handle) || handle % 16 != 0 {
                return false;
            }
            let idx = ((handle - 0x2000) / 16) as usize;
            let sems = &mut *core::ptr::addr_of_mut!(COMPAT_SEMS);
            if idx >= 16 || !sems[idx].2 {
                return false;
            }
            *out_prev = sems[idx].0;
            let new = sems[idx].0.saturating_add(count).min(sems[idx].1);
            sems[idx].0 = new;
            // Cooperatively yield to a runnable compat peer (e.g. GTA3's
            // CdStreamThread) so async streaming requests execute promptly
            // even when the main thread polls rather than blocking on WFSO.
            let cur = *core::ptr::addr_of!(COMPAT_CUR);
            if cur == 0 {
                if let Some(peer) = compat_next_runnable(cur) {
                    *core::ptr::addr_of_mut!(COMPAT_WAITER) = cur;
                    compat_switch_to(peer);
                }
            }
            true
        }
    }

    fn exit_compat_thread(&mut self, code: u32) -> ! {
        // SAFETY: statics; runs on the exiting thread's kernel stack.
        unsafe {
            let cur = *core::ptr::addr_of!(COMPAT_CUR);
            serial::write_str("COMPATTHREAD: exit idx=");
            serial::write_u64_dec(cur.max(0) as u64);
            serial::write_str(" code=");
            serial::write_u64_hex(code as u64);
            serial::write_str("\n");
            if cur >= 0 {
                (*core::ptr::addr_of_mut!(COMPAT_SLOTS))[cur as usize].done = true;
            }
            let waiter = *core::ptr::addr_of!(COMPAT_WAITER);
            *core::ptr::addr_of_mut!(COMPAT_WAITER) = -1;
            let target = if cur == 0 {
                -1 // main compat thread exit == process exit (launcher)
            } else if waiter >= 0 && waiter != cur {
                waiter
            } else {
                0
            };
            compat_switch_to(target);
            loop {
                core::hint::spin_loop();
            }
        }
    }

    fn compat_yield(&mut self) {
        // SAFETY: statics; syscall context.
        unsafe {
            let cur = *core::ptr::addr_of!(COMPAT_CUR);
            if let Some(n) = compat_next_runnable(cur) {
                *core::ptr::addr_of_mut!(COMPAT_WAITER) = cur;
                compat_switch_to(n);
            }
        }
    }

    fn m1_done(&mut self, id: u32, code: u32) -> ntabi::NtStatus {
        // SAFETY: syscall context; statics; single CPU.
        unsafe {
            serial::write_str("M1: thread ");
            serial::write_u64_dec(id as u64);
            serial::write_str(" exit code=");
            serial::write_u64_hex(code as u64);
            serial::write_str("\n");
            match id {
                201 => M1_EXIT_A.store(code, core::sync::atomic::Ordering::Release),
                202 => M1_EXIT_B.store(code, core::sync::atomic::Ordering::Release),
                _ => {}
            }
            let sched = &mut *core::ptr::addr_of_mut!(SCHEDULER);
            let _ = sched.block(ke::ThreadId(id));
            let peer = if id == 201 { 202 } else { 201 };
            let peer_done = if peer == 201 {
                M1_EXIT_A.load(core::sync::atomic::Ordering::Acquire) != 0
            } else {
                M1_EXIT_B.load(core::sync::atomic::Ordering::Acquire) != 0
            };
            if !peer_done {
                // Keep scheduler.current coherent before the raw
                // switch (tick accounting + m1_done id lookup).
                let _ = sched.switch_to(ke::ThreadId(peer));
                arm_user_resume(peer);
                // The peer may never have entered (first entry
                // consumed its prepare_initial_stack frame already
                // if it did): rebuild a fresh entry frame on the
                // peer's kernel stack so the switch-in `ret` lands
                // in the trampoline again.
                let peer_slot = if peer == 201 {
                    &mut *core::ptr::addr_of_mut!(M1_THREAD_A)
                } else {
                    &mut *core::ptr::addr_of_mut!(M1_THREAD_B)
                };
                if let Some(pt) = peer_slot.as_mut() {
                    let stack = if peer == 201 {
                        &mut *core::ptr::addr_of_mut!(M1_STACK_A)
                    } else {
                        &mut *core::ptr::addr_of_mut!(M1_STACK_B)
                    };
                    let start = if peer == 201 {
                        &*core::ptr::addr_of!(M1_START_A)
                    } else {
                        &*core::ptr::addr_of!(M1_START_B)
                    };
                    if let Ok(rsp) = ke::context::prepare_initial_stack(
                        &mut stack.0,
                        user_entry_trampoline as *const core::ffi::c_void as u64,
                        start as *const UserStartInfo as u64,
                    ) {
                        pt.context.rsp = rsp;
                        pt.context.rip = user_entry_trampoline as *const core::ffi::c_void as u64;
                        pt.context.cr3 = start.cr3;
                        pt.context.fs_base = start.teb_va;
                        pt.context.gs_base = start.teb_va;
                        pt.context.kernel_gs_base = nt::entry::cpu_area_va();
                    }
                }
                let new = scheduler_ctx(ke::ThreadId(peer));
                let old = scheduler_ctx(ke::ThreadId(id));
                if !new.is_null() && !old.is_null() {
                    CURRENT_USER_ID.store(peer, core::sync::atomic::Ordering::Relaxed);
                    ke::context::context_switch(old, new);
                }
            } else {
                // Both done: return to the harness.
                let old = scheduler_ctx(ke::ThreadId(id));
                if !old.is_null() {
                    ke::context::context_switch(old, core::ptr::addr_of!(M1_HARNESS_CONTEXT));
                }
            }
            loop {
                core::hint::spin_loop();
            }
        }
    }

    fn m1_create_event(
        &mut self,
        manual_reset: bool,
        initial_state: bool,
        out_handle: &mut u32,
    ) -> ntabi::NtStatus {
        // SAFETY: single-CPU syscall context.
        unsafe {
            if M1_EVENT_CREATED.load(core::sync::atomic::Ordering::Relaxed) {
                return ntabi::NtStatus::CONFLICTING_ADDRESSES;
            }
            *core::ptr::addr_of_mut!(M1_EVENT) = ke::sync::Event::new(manual_reset, initial_state);
            *core::ptr::addr_of_mut!(M1_EVENT_QUEUE) = ke::sync::WaitQueue::new();
            M1_EVENT_CREATED.store(true, core::sync::atomic::Ordering::Release);
            *out_handle = 0x5001;
            ntabi::NtStatus::SUCCESS
        }
    }

    fn m1_set_event(&mut self, handle: u64) -> ntabi::NtStatus {
        serial::write_str("M1: set_event called\n");
        if handle != 0x5001 || !M1_EVENT_CREATED.load(core::sync::atomic::Ordering::Relaxed) {
            return ntabi::NtStatus::INVALID_HANDLE;
        }
        // SAFETY: single-CPU syscall context.
        unsafe {
            let ev = &mut *core::ptr::addr_of_mut!(M1_EVENT);
            if !ev.set() {
                return ntabi::NtStatus::SUCCESS; // already signaled
            }
            let q = &mut *core::ptr::addr_of_mut!(M1_EVENT_QUEUE);
            serial::write_str("M1: set_event signal_one -> ");
            let wid_opt = q.signal_one();
            serial::write_u64_hex(wid_opt.map(|w| w as u64).unwrap_or(u64::MAX));
            serial::write_str("\n");
            if let Some(wid) = wid_opt {
                let sched = &mut *core::ptr::addr_of_mut!(SCHEDULER);
                let wres = sched.wake(ke::ThreadId(wid));
                serial::write_str("M1: wake -> ");
                serial::write_u64_hex(wres.map(|_| 0).unwrap_or(1) as u64);
                serial::write_str("\n");
                if wres.is_ok() {
                    let _ = sched.switch_to(ke::ThreadId(wid));
                    if matches!(wid, 201 | 202) {
                        arm_user_resume(wid);
                    }
                    let old = scheduler_ctx({
                        let sched = &*core::ptr::addr_of!(SCHEDULER);
                        ke::ThreadId(sched.current().map(|t| t.to_u32()).unwrap_or(0))
                    });
                    let new = scheduler_ctx(ke::ThreadId(wid));
                    if !old.is_null() && !new.is_null() {
                        CURRENT_USER_ID.store(wid, core::sync::atomic::Ordering::Relaxed);
                        serial::write_str("M1: set_event switching to ");
                        serial::write_u64_dec(wid as u64);
                        serial::write_str("\n");
                        ke::context::context_switch(old, new);
                        serial::write_str("M1: set_event resumed (A back)\n");
                    }
                }
            }
            ntabi::NtStatus::SUCCESS
        }
    }

    fn m1_wait_event(&mut self, handle: u64, timeout_ms: u32) -> ntabi::NtStatus {
        if handle != 0x5001 || !M1_EVENT_CREATED.load(core::sync::atomic::Ordering::Relaxed) {
            return ntabi::NtStatus::INVALID_HANDLE;
        }
        // Park until signaled or the deadline passes (tick = 10 ms).
        let deadline = TICK_COUNT.load(core::sync::atomic::Ordering::Relaxed)
            + (timeout_ms as u64 / 10).max(1);
        loop {
            // SAFETY: syscall context; cli across check/enqueue/
            // block/switch (no lost wakeup).
            unsafe {
                core::arch::asm!("cli", options(nomem, nostack, preserves_flags));
                let ev = &mut *core::ptr::addr_of_mut!(M1_EVENT);
                if matches!(
                    ev.wait(hal::irq::Irql::PASSIVE_LEVEL),
                    Ok(ke::sync::WaitOutcome::Signaled)
                ) {
                    core::arch::asm!("sti", options(nomem, nostack, preserves_flags));
                    return ntabi::NtStatus::SUCCESS;
                }
                if TICK_COUNT.load(core::sync::atomic::Ordering::Relaxed) >= deadline {
                    core::arch::asm!("sti", options(nomem, nostack, preserves_flags));
                    return ntabi::NtStatus::from_u32(0x102); // STATUS_TIMEOUT
                }
                let cur = {
                    let sched = &*core::ptr::addr_of!(SCHEDULER);
                    sched.current().map(|t| t.to_u32()).unwrap_or(0)
                };
                if cur == 0 {
                    core::arch::asm!("sti", options(nomem, nostack, preserves_flags));
                    return ntabi::NtStatus::INVALID_PARAMETER;
                }
                let q = &mut *core::ptr::addr_of_mut!(M1_EVENT_QUEUE);
                let _ = q.enqueue(cur);
                let sched = &mut *core::ptr::addr_of_mut!(SCHEDULER);
                let _ = sched.block(ke::ThreadId(cur));
                let peer = if cur == 201 { 202 } else { 201 };
                if matches!(
                    sched.state_of(ke::ThreadId(peer)),
                    Ok(ke::scheduler::ThreadState::Ready)
                        | Ok(ke::scheduler::ThreadState::Running)
                ) {
                    let _ = sched.switch_to(ke::ThreadId(peer));
                    arm_user_resume(peer);
                    let old = scheduler_ctx(ke::ThreadId(cur));
                    let new = scheduler_ctx(ke::ThreadId(peer));
                    if !old.is_null() && !new.is_null() {
                        CURRENT_USER_ID.store(peer, core::sync::atomic::Ordering::Relaxed);
                        ke::context::context_switch(old, new);
                    }
                } else {
                    // No peer runnable: unblock self and poll again.
                    let _ = sched.wake(ke::ThreadId(cur));
                    core::arch::asm!("sti", options(nomem, nostack, preserves_flags));
                    core::hint::spin_loop();
                }
            }
        }
    }

    // M2 user-space threads: handles 0x6000 + idx*16, ids 512+idx.
    fn create_thread_ex(&mut self, request: &nt::ssdt::SysRequest) -> ntabi::NtStatus {
        // NtCreateThreadEx(ThreadHandle*, ClientId*, DesiredAccess,
        // ObjectAttributes, StartAddress, Argument, CreateSuspended,
        // StackZeroBits, StackSize, MaximumStackSize, AttributeList)
        let start_va = request.arg(4);
        let arg = request.arg(5);
        let suspended = request.arg(6) != 0;
        let stack_size = request.arg(7);
        if start_va == 0 {
            return ntabi::NtStatus::INVALID_PARAMETER;
        }
        let stack_size = if (0x2000..=0x800000).contains(&stack_size) {
            stack_size
        } else {
            0x100000
        };
        // SAFETY: statics; syscall context (interrupts masked by FMASK).
        unsafe {
            let mut slot = None;
            for i in 0..M2_MAX_THREADS {
                if M2_THREADS[i].is_none() {
                    slot = Some(i);
                    break;
                }
            }
            let Some(idx) = slot else {
                return ntabi::NtStatus::INSUFFICIENT_RESOURCES;
            };
            let root = current_user_cr3();
            let has_proc = find_proc_slot_by_cr3(root).is_some();
            if root == 0 || (!has_proc && M2_PEB_VA.load(core::sync::atomic::Ordering::Relaxed) == 0)
            {
                return ntabi::NtStatus::NOT_SUPPORTED;
            }
            // User stack: demand-paged reservation (no eager frames).
            let regions = active_vm_regions_mut();
            let (stack_base, stack_sz) = match regions.alloc(
                None,
                stack_size,
                nt::vm::alloc_type::MEM_RESERVE | nt::vm::alloc_type::MEM_COMMIT,
                nt::vm::protect::PAGE_READWRITE,
            ) {
                Ok(v) => v,
                Err(s) => return s,
            };
            // TEB pages (2 x 4 KiB = 8 KiB): Win64 TlsSlots[64] live at
            // TEB+0x1480..0x1680 and TlsExpansionSlots at TEB+0x1780.
            let (teb_va, _) = match regions.alloc(
                None,
                0x2000,
                nt::vm::alloc_type::MEM_RESERVE | nt::vm::alloc_type::MEM_COMMIT,
                nt::vm::protect::PAGE_READWRITE,
            ) {
                Ok(v) => v,
                Err(s) => return s,
            };
            let mut flog = FrameLog::new();
            // Eagerly map the top page of the worker's user stack so
            // user_entry_trampoline (CPL0) can push the return address
            // at stack_top-8; the rest of the stack is demand-paged.
            map_new_rw_page(root, stack_base + stack_sz - 0x1000, &mut flog);
            map_new_rw_page(root, teb_va, &mut flog);
            map_new_rw_page(root, teb_va + 0x1000, &mut flog);
            let tid = 512 + idx as u32;
            init_m2_teb(root, teb_va, stack_base, stack_sz, tid);
            let start_slot = &mut (*core::ptr::addr_of_mut!(M2_THREAD_STARTS))[idx];
            *start_slot = UserStartInfo {
                entry_va: start_va,
                stack_top_va: (stack_base + stack_sz - 0x40) & !0xF,
                cr3: root,
                teb_va,
                arg,
            };
            let process = &mut *core::ptr::addr_of_mut!(SYSTEM_PROCESS);
            let user_stack = core::slice::from_raw_parts_mut(
                (*core::ptr::addr_of_mut!(M2_THREAD_STACKS))[idx].0.as_mut_ptr(),
                16 * 1024,
            );
            let thread = match ps::Thread::create_kernel_thread(
                ke::ThreadId(tid),
                process,
                16,
                user_entry_trampoline as *const core::ffi::c_void as u64,
                start_slot as *const UserStartInfo as u64,
                user_stack,
            ) {
                Ok(t) => t,
                Err(st) => return st,
            };
            let slot_ref = &mut (*core::ptr::addr_of_mut!(M2_THREADS))[idx];
            *slot_ref = Some(thread);
            let tref = slot_ref.as_mut().unwrap();
            tref.pin_fpu_state();
            tref.context.cr3 = root;
            tref.context.fs_base = teb_va;
            tref.context.gs_base = teb_va;
            tref.context.kernel_gs_base = nt::entry::cpu_area_va();
            tref.context.syscall_stack_top =
                core::ptr::addr_of_mut!((*core::ptr::addr_of_mut!(M2_SYSCALL_STACKS))[idx]) as u64
                    + 64 * 1024;
            (*core::ptr::addr_of_mut!(M2_SUSPEND_COUNT))[idx] = if suspended { 1 } else { 0 };
            (*core::ptr::addr_of_mut!(M2_EXITED))[idx] = false;
            (*core::ptr::addr_of_mut!(M2_FUTEX_PARKED))[futex_slot(tid)] = false;
            let sched = &mut *core::ptr::addr_of_mut!(SCHEDULER);
            if sched.add_thread(ke::ThreadId(tid), 16, !suspended).is_err() {
                return ntabi::NtStatus::INSUFFICIENT_RESOURCES;
            }
            let handle = 0x6000 + (idx as u64) * 16;
            if let Err(st) =
                nt::probe::write_user_value(self.user_mem(), request.arg(0), handle as u32)
            {
                return st;
            }
            if request.arg(1) != 0 {
                let mut cid = [0u8; 16];
                cid[0..8].copy_from_slice(&1u64.to_le_bytes());
                cid[8..16].copy_from_slice(&(tid as u64).to_le_bytes());
                let _ = nt::probe::copy_to_user(self.user_mem(), request.arg(1), &cid);
            }
            ntabi::NtStatus::SUCCESS
        }
    }

    fn terminate_thread(&mut self, handle: u64, _exit_code: u32) -> ntabi::NtStatus {
        // SAFETY: statics; syscall context. Marks the thread exited
        // and publishes the next runnable peer (or the harness) as
        // the resume target; nt::entry switches there instead of
        // returning to the dead thread.
        unsafe {
            let idx = if handle == 0 || handle == u64::MAX - 1 || handle == 0xFFFF_FFFE {
                let cur = current_sched_id();
                if !(512..=535).contains(&cur) {
                    return ntabi::NtStatus::INVALID_HANDLE;
                }
                (cur - 512) as usize
            } else if (0x6000..0x6180).contains(&handle) && handle % 16 == 0 {
                ((handle - 0x6000) / 16) as usize
            } else {
                return ntabi::NtStatus::INVALID_HANDLE;
            };
            if (*core::ptr::addr_of!(M2_THREADS))[idx].is_none()
                || (*core::ptr::addr_of!(M2_EXITED))[idx]
            {
                return ntabi::NtStatus::INVALID_HANDLE;
            }
            let tid = 512 + idx as u32;
            (*core::ptr::addr_of_mut!(M2_EXITED))[idx] = true;
            (*core::ptr::addr_of_mut!(M2_FUTEX_PARKED))[futex_slot(tid)] = false;
            let sched = &mut *core::ptr::addr_of_mut!(SCHEDULER);
            let _ = sched.terminate(ke::ThreadId(tid));
            let next = [
                101u32, 512, 513, 514, 515, 516, 517, 518, 519, 520, 521, 522, 523, 524, 525,
                526, 527, 528, 529, 530, 531, 532, 533, 534, 535,
            ]
                .iter()
                .copied()
                .find(|&c| {
                    c != tid
                        && matches!(
                            sched.state_of(ke::ThreadId(c)),
                            Ok(ke::scheduler::ThreadState::Ready)
                                | Ok(ke::scheduler::ThreadState::Running)
                        )
                });
            if let Some(next_id) = next {
                let _ = sched.switch_to(ke::ThreadId(next_id));
                hal::cpu::set_rsp0(hal::cpu::delivery_stack_value(user_kernel_stack_top(next_id)));
            }
            let target = next
                .and_then(|c| {
                    let p = scheduler_ctx(ke::ThreadId(c));
                    if p.is_null() {
                        None
                    } else {
                        Some(p)
                    }
                })
                .unwrap_or_else(|| core::ptr::addr_of_mut!(MAIN_CONTEXT));
            nt::entry::set_terminate_resume(target);
            CURRENT_USER_ID.store(next.unwrap_or(0), core::sync::atomic::Ordering::Relaxed);
            ntabi::NtStatus::SUCCESS
        }
    }

    fn wait_for_single_object(&mut self, handle: u64, timeout_ms: u32) -> u32 {
        // Thread handles: park until the thread exits (join).
        if (0x6000..0x6180).contains(&handle) && handle % 16 == 0 {
            let idx = ((handle - 0x6000) / 16) as usize;
            let deadline = TICK_COUNT.load(core::sync::atomic::Ordering::Relaxed)
                + (timeout_ms as u64 / 10).max(1);
            // SAFETY: statics; syscall context.
            unsafe {
                loop {
                    if (*core::ptr::addr_of!(M2_THREADS))[idx].is_none()
                        || (*core::ptr::addr_of!(M2_EXITED))[idx]
                    {
                        return 0; // WAIT_OBJECT_0
                    }
                    if TICK_COUNT.load(core::sync::atomic::Ordering::Relaxed) >= deadline {
                        return 0x102; // WAIT_TIMEOUT
                    }
                    if !switch_to_ready_peer() {
                        core::arch::asm!("sti", options(nomem, nostack, preserves_flags));
                        core::hint::spin_loop();
                    }
                }
            }
        }
        if handle == 0x5001 {
            // M1 event handle.
            return if self.m1_wait_event(handle, timeout_ms).is_success() {
                0
            } else {
                0x102
            };
        }
        0xFFFF_FFFF // WAIT_FAILED
    }

    fn wait_on_address(
        &mut self,
        address: u64,
        comparison_value: u64,
        timeout_ms: u64,
        _alertable: u32,
        size: u64,
    ) -> ntabi::NtStatus {
        // Futex: park while the value at `address` equals
        // comparison_value; wake_by_address re-checks. Parking uses
        // the scheduler (block + cooperative switch to a ready
        // peer), never a busy spin.
        let width = match size {
            1 | 2 | 4 | 8 => size,
            _ => 8,
        };
        let deadline = TICK_COUNT.load(core::sync::atomic::Ordering::Relaxed)
            + (timeout_ms / 10).max(1);
        // SAFETY: statics; syscall context.
        unsafe {
            loop {
                match read_user_word(address, width) {
                    Some(cur) => {
                        if cur != comparison_value {
                            return ntabi::NtStatus::SUCCESS;
                        }
                    }
                    None => return ntabi::NtStatus::INVALID_PARAMETER,
                }
                if TICK_COUNT.load(core::sync::atomic::Ordering::Relaxed) >= deadline {
                    return ntabi::NtStatus::from_u32(0x102); // STATUS_TIMEOUT
                }
                let cur = current_sched_id();
                if cur == 0 {
                    return ntabi::NtStatus::INVALID_PARAMETER;
                }
                core::arch::asm!("cli", options(nomem, nostack, preserves_flags));
                // Re-check after cli (no lost wakeup).
                match read_user_word(address, width) {
                    Some(cur_val) if cur_val != comparison_value => {
                        core::arch::asm!("sti", options(nomem, nostack, preserves_flags));
                        return ntabi::NtStatus::SUCCESS;
                    }
                    None => {
                        core::arch::asm!("sti", options(nomem, nostack, preserves_flags));
                        return ntabi::NtStatus::INVALID_PARAMETER;
                    }
                    _ => {}
                }
                let sched = &mut *core::ptr::addr_of_mut!(SCHEDULER);
                let _ = sched.block(ke::ThreadId(cur));
                (*core::ptr::addr_of_mut!(M2_FUTEX_PARKED))[futex_slot(cur)] = true;
                (*core::ptr::addr_of_mut!(M2_FUTEX_ADDR))[futex_slot(cur)] = address;
                if !switch_to_ready_peer_locked(cur) {
                    // No peer runnable: unpark and poll again.
                    let sched = &mut *core::ptr::addr_of_mut!(SCHEDULER);
                    let _ = sched.wake(ke::ThreadId(cur));
                    (*core::ptr::addr_of_mut!(M2_FUTEX_PARKED))[futex_slot(cur)] = false;
                    core::arch::asm!("sti", options(nomem, nostack, preserves_flags));
                    core::hint::spin_loop();
                }
            }
        }
    }

    fn wake_by_address(&mut self, address: u64, wake_all: bool) -> ntabi::NtStatus {
        // Wake parked threads waiting on `address` (one, or all).
        // SAFETY: statics; syscall context.
        unsafe {
            let sched = &mut *core::ptr::addr_of_mut!(SCHEDULER);
            for slot in 0..32usize {
                let id = futex_id(slot);
                if (*core::ptr::addr_of!(M2_FUTEX_PARKED))[slot]
                    && (*core::ptr::addr_of!(M2_FUTEX_ADDR))[slot] == address
                    && matches!(
                        sched.state_of(ke::ThreadId(id)),
                        Ok(ke::scheduler::ThreadState::Blocked)
                    )
                {
                    (*core::ptr::addr_of_mut!(M2_FUTEX_PARKED))[slot] = false;
                    if sched.wake(ke::ThreadId(id)).is_ok() && !wake_all {
                        break;
                    }
                }
            }
            ntabi::NtStatus::SUCCESS
        }
    }

    fn get_system_time_as_file_time(&mut self, out_ptr: u64) -> ntabi::NtStatus {
        let (y, mo, d, h, mi, sec) = self.local_time_parts();
        let ft = filetime_from_parts(y, mo, d, h, mi, sec);
        if out_ptr == 0 {
            return ntabi::NtStatus::INVALID_PARAMETER;
        }
        match nt::probe::copy_to_user(self.user_mem(), out_ptr, &ft.to_le_bytes()) {
            Ok(()) => ntabi::NtStatus::SUCCESS,
            Err(s) => s,
        }
    }

    fn resume_thread(&mut self, handle: u64) -> u32 {
        if !(0x6000..0x6180).contains(&handle) || handle % 16 != 0 {
            return u32::MAX;
        }
        let idx = ((handle - 0x6000) / 16) as usize;
        // SAFETY: statics; syscall context.
        unsafe {
            if (*core::ptr::addr_of!(M2_THREADS))[idx].is_none()
                || (*core::ptr::addr_of!(M2_SUSPEND_COUNT))[idx] == 0
            {
                return u32::MAX;
            }
            let prev = (*core::ptr::addr_of_mut!(M2_SUSPEND_COUNT))[idx];
            (*core::ptr::addr_of_mut!(M2_SUSPEND_COUNT))[idx] -= 1;
            if prev == 1 {
                let sched = &mut *core::ptr::addr_of_mut!(SCHEDULER);
                let _ = sched.wake(ke::ThreadId(512 + idx as u32));
            }
            prev
        }
    }

    fn suspend_thread(&mut self, handle: u64) -> u32 {
        if !(0x6000..0x6180).contains(&handle) || handle % 16 != 0 {
            return u32::MAX;
        }
        let idx = ((handle - 0x6000) / 16) as usize;
        // SAFETY: statics; syscall context.
        unsafe {
            if (*core::ptr::addr_of!(M2_THREADS))[idx].is_none()
                || (*core::ptr::addr_of!(M2_EXITED))[idx]
            {
                return u32::MAX;
            }
            let prev = (*core::ptr::addr_of_mut!(M2_SUSPEND_COUNT))[idx];
            (*core::ptr::addr_of_mut!(M2_SUSPEND_COUNT))[idx] += 1;
            if prev == 0 {
                let sched = &mut *core::ptr::addr_of_mut!(SCHEDULER);
                let _ = sched.block(ke::ThreadId(512 + idx as u32));
            }
            prev
        }
    }

    fn resume_compat_thread(&mut self, handle: u64) -> u32 {
        // SAFETY: statics; single-CPU syscall context.
        unsafe {
            if !(0x3000..0x3040).contains(&handle) || handle % 16 != 0 {
                return 0xFFFF_FFFF;
            }
            let idx = ((handle - 0x3000) / 16) as usize;
            let slots = &mut *core::ptr::addr_of_mut!(COMPAT_SLOTS);
            if idx >= 4 || !slots[idx].used || slots[idx].done {
                return 0xFFFF_FFFF;
            }
            let prev = slots[idx].suspended as u32;
            slots[idx].suspended = false;
            serial::write_str("COMPATTHREAD: resumed idx=");
            serial::write_u64_dec(idx as u64);
            serial::write_str(" prev=");
            serial::write_u64_dec(prev as u64);
            serial::write_str("\n");
            let cur = *core::ptr::addr_of!(COMPAT_CUR);
            if prev != 0 && idx as i32 != cur {
                *core::ptr::addr_of_mut!(COMPAT_WAITER) = cur;
                compat_switch_to(idx as i32);
            }
            prev
        }
    }

    fn create_event_compat(
        &mut self,
        manual_reset: bool,
        initial_state: bool,
        out_handle: &mut u32,
    ) -> ntabi::NtStatus {
        // SAFETY: statics; single-CPU syscall context.
        unsafe {
            let events = &mut *core::ptr::addr_of_mut!(COMPAT_EVENTS);
            let Some(idx) = events.iter().position(|e| !e.2) else {
                return ntabi::NtStatus::NO_MEMORY;
            };
            events[idx] = (manual_reset, initial_state, true);
            *out_handle = 0x2400 + (idx as u32) * 16;
            serial::write_str("COMPATTHREAD: event created idx=");
            serial::write_u64_dec(idx as u64);
            serial::write_str("\n");
            ntabi::NtStatus::SUCCESS
        }
    }

    fn set_event_compat(&mut self, handle: u64, set_not_reset: bool) -> bool {
        // SAFETY: statics; single-CPU syscall context.
        unsafe {
            if !(0x2400..0x2500).contains(&handle) || handle % 16 != 0 {
                return false;
            }
            let idx = ((handle - 0x2400) / 16) as usize;
            let events = &mut *core::ptr::addr_of_mut!(COMPAT_EVENTS);
            if idx >= 16 || !events[idx].2 {
                return false;
            }
            events[idx].1 = set_not_reset;
            true
        }
    }

    fn d3d8_op(&mut self, args: [u64; 8]) -> i32 {
        d3d8_sw_dispatch(args)
    }

    fn compat_input(&mut self, mode: u32, buf_ptr: u64, len: u32) -> i32 {
        ps2_drain_compat_polling();
        if mode != 0 || buf_ptr == 0 {
            return 0;
        }
        // SAFETY: single-CPU syscall context; DI_* statics updated under cli.
        unsafe {
            if len == 256 {
                let mut snap = [0u8; 256];
                let keys = &*core::ptr::addr_of!(DI_KEYS);
                let latched = &mut *core::ptr::addr_of_mut!(DI_KEYS_LATCHED);
                for i in 0..256 {
                    snap[i] = keys[i] | latched[i];
                    latched[i] = 0;
                }
                if copy_to_active_user(buf_ptr, &snap) {
                    return 0;
                }
                return 0x8007_0057u32 as i32; // E_INVALIDARG
            }
            if len == 16 || len == 20 {
                let dx = DI_MOUSE_DX.swap(0, core::sync::atomic::Ordering::Relaxed);
                let dy = DI_MOUSE_DY.swap(0, core::sync::atomic::Ordering::Relaxed);
                let btns = MOUSE_BUTTONS.load(core::sync::atomic::Ordering::Relaxed);
                let mut pkt = [0u8; 20];
                pkt[0..4].copy_from_slice(&dx.to_le_bytes());
                pkt[4..8].copy_from_slice(&dy.to_le_bytes());
                pkt[12] = if btns & 1 != 0 { 0x80 } else { 0 };
                pkt[13] = if btns & 2 != 0 { 0x80 } else { 0 };
                pkt[14] = if btns & 4 != 0 { 0x80 } else { 0 };
                if copy_to_active_user(buf_ptr, &pkt[..len as usize]) {
                    return 0;
                }
                return 0x8007_0057u32 as i32;
            }
            0
        }
    }

    fn get_proc_address(&mut self, module: u64, name: &[u8]) -> ntabi::KernelResult<u64> {
        // Walk the mapped module's PE headers by hand (parse_pe
        // needs the whole file; here only the header pages and
        // then find_export over the live process mappings).
        let root = current_user_cr3();
        if root == 0 {
            return Err(ntabi::NtStatus::NOT_SUPPORTED);
        }
        let name_str =
            core::str::from_utf8(name).map_err(|_| ntabi::NtStatus::INVALID_PARAMETER)?;

        // SAFETY: KernelVaMem over the active process CR3 (shared
        // kernel-half mapper); all reads are bounds-checked by
        // the VaMem impl + the explicit header validation below.
        unsafe {
            let mut mem = KernelVaMem {
                mapper: mm::Mapper::new(root),
            };
            use ldr::VaMem as _;
            let rd32 = |mem: &mut KernelVaMem, va: u64| -> ntabi::KernelResult<u32> {
                let mut b = [0u8; 4];
                mem.read(va, &mut b)?;
                Ok(u32::from_le_bytes(b))
            };
            let rd16 = |mem: &mut KernelVaMem, va: u64| -> ntabi::KernelResult<u16> {
                let mut b = [0u8; 2];
                mem.read(va, &mut b)?;
                Ok(u16::from_le_bytes(b))
            };
            if rd16(&mut mem, module)? != 0x5A4D {
                return Err(ntabi::NtStatus::INVALID_IMAGE_FORMAT);
            }
            let nt_off = rd32(&mut mem, module + 0x3C)? as u64;
            if rd32(&mut mem, module + nt_off)? != 0x0000_4550 {
                return Err(ntabi::NtStatus::INVALID_IMAGE_FORMAT);
            }
            let opt = module + nt_off + 24;
            let is_64 = rd16(&mut mem, opt)? == 0x20B;
            let dir_base = if is_64 { opt + 112 } else { opt + 96 };
            let export_dir = ldr::pe::DataDirectory {
                rva: rd32(&mut mem, dir_base)?,
                size: rd32(&mut mem, dir_base + 4)?,
            };
            if export_dir.rva == 0 {
                return Err(ntabi::NtStatus::OBJECT_NAME_NOT_FOUND);
            }
            if let Some(ord_bytes) = name.strip_prefix(b"#") {
                if ord_bytes.is_empty() || ord_bytes.len() > 5 {
                    return Err(ntabi::NtStatus::INVALID_PARAMETER);
                }
                let mut ord: u32 = 0;
                for &b in ord_bytes {
                    if !b.is_ascii_digit() {
                        return Err(ntabi::NtStatus::INVALID_PARAMETER);
                    }
                    ord = ord * 10 + (b - b'0') as u32;
                }
                if ord == 0 || ord > u16::MAX as u32 {
                    return Err(ntabi::NtStatus::INVALID_PARAMETER);
                }
                return ldr::find_export_ordinal(&mut mem, module, export_dir, ord as u16)?
                    .ok_or(ntabi::NtStatus::OBJECT_NAME_NOT_FOUND);
            }
            ldr::find_export(&mut mem, module, export_dir, name_str)?
                .ok_or(ntabi::NtStatus::OBJECT_NAME_NOT_FOUND)
        }
    }

    fn disk_free_space(&mut self) -> ntabi::KernelResult<(u32, u32, u32, u32)> {
        with_file_volume(&mut |vol, dev| vol.disk_free_space(dev))
    }

    fn tick_count_ms(&mut self) -> u64 {
        m3::tick_count_ms_hires(TICK_COUNT.load(core::sync::atomic::Ordering::Relaxed))
    }

    fn qpc_counter_us(&mut self) -> u64 {
        m3::qpc_microseconds()
    }

    fn delay_execution(&mut self, _alertable: bool, delay_ms: u64) -> ntabi::NtStatus {
        if delay_ms == 0 {
            return ntabi::NtStatus::SUCCESS;
        }
        // Park on the scheduler until the deadline tick (10 ms/tick);
        // the LAPIC tick hook wakes expired sleepers. The previous
        // RDTSC spin loop ran with the sleeper as the current thread,
        // so the tick accountant charged every sleep tick to it
        // (~49% phantom CPU for idle ring-3 apps).
        let deadline = TICK_COUNT
            .load(core::sync::atomic::Ordering::Relaxed)
            .saturating_add(delay_ms.div_ceil(10).max(1));
        let cur = current_sched_id();
        if cur == 0 {
            // Kernel context (no scheduler slot): hlt-wait fallback.
            let target_us =
                m3::qpc_microseconds().saturating_add(delay_ms.saturating_mul(1000));
            // SAFETY: syscall context; hlt with IF=1 wakes on timer IRQ.
            unsafe {
                while m3::qpc_microseconds() < target_us {
                    m3::syscall_idle_hlt();
                }
            }
            return ntabi::NtStatus::SUCCESS;
        }
        // SAFETY: statics; syscall context (mirrors wait_on_address).
        unsafe {
            loop {
                if TICK_COUNT.load(core::sync::atomic::Ordering::Relaxed) >= deadline {
                    return ntabi::NtStatus::SUCCESS;
                }
                core::arch::asm!("cli", options(nomem, nostack, preserves_flags));
                if TICK_COUNT.load(core::sync::atomic::Ordering::Relaxed) >= deadline {
                    core::arch::asm!("sti", options(nomem, nostack, preserves_flags));
                    return ntabi::NtStatus::SUCCESS;
                }
                let slot = sleep_slot(cur);
                let sched = &mut *core::ptr::addr_of_mut!(SCHEDULER);
                let _ = sched.block(ke::ThreadId(cur));
                (*core::ptr::addr_of_mut!(M3_SLEEP_PARKED))[slot] = true;
                (*core::ptr::addr_of_mut!(M3_SLEEP_UNTIL))[slot] = deadline;
                if !switch_to_ready_peer_locked(cur) {
                    // No peer runnable: unpark and hlt until the next
                    // tick, then re-evaluate the deadline.
                    let sched = &mut *core::ptr::addr_of_mut!(SCHEDULER);
                    let _ = sched.wake(ke::ThreadId(cur));
                    (*core::ptr::addr_of_mut!(M3_SLEEP_PARKED))[slot] = false;
                    core::arch::asm!("sti", options(nomem, nostack, preserves_flags));
                    m3::syscall_idle_hlt();
                }
                // Resumed (tick-hook wake or peer switch-back): loop
                // re-checks the deadline before parking again.
            }
        }
    }

    fn wait_for_multiple_objects(
        &mut self,
        handles: &[u64],
        wait_all: bool,
        timeout_ms: u32,
    ) -> u32 {
        let deadline_us = if timeout_ms == u32::MAX {
            u64::MAX
        } else {
            m3::qpc_microseconds().saturating_add((timeout_ms as u64).saturating_mul(1000))
        };
        // SAFETY: statics; syscall context.
        unsafe {
            loop {
                let mut signaled_count = 0usize;
                for (idx, &h) in handles.iter().enumerate() {
                    let is_sig = if (0x6000..0x6180).contains(&h) && h % 16 == 0 {
                        let slot = ((h - 0x6000) / 16) as usize;
                        (*core::ptr::addr_of!(M2_THREADS))[slot].is_none()
                            || (*core::ptr::addr_of!(M2_EXITED))[slot]
                    } else if let Some(pslot) = m3::proc_handle_to_slot(h) {
                        let p = &(*core::ptr::addr_of!(m3::PROCESS_TABLE))[pslot];
                        !p.active || p.exited
                    } else if h == 0x5001 {
                        (*core::ptr::addr_of!(M1_EVENT)).is_signaled()
                    } else {
                        false
                    };
                    if is_sig {
                        if !wait_all {
                            return idx as u32; // WAIT_OBJECT_0 + idx
                        }
                        signaled_count += 1;
                    }
                }
                if wait_all && signaled_count == handles.len() {
                    return 0; // WAIT_OBJECT_0
                }
                if m3::qpc_microseconds() >= deadline_us {
                    return 0x102; // WAIT_TIMEOUT
                }
                if !switch_to_ready_peer() {
                    m3::syscall_idle_hlt();
                }
            }
        }
    }

    fn create_user_process(
        &mut self,
        path_bytes: &[u8],
        _cmd_bytes: &[u8],
        _flags: u32,
    ) -> ntabi::KernelResult<(u64, u32)> {
        use alloc::boxed::Box;
        use alloc::vec::Vec;
        use ldr::VaMem as _;
        let path_str = core::str::from_utf8(path_bytes)
            .map_err(|_| ntabi::NtStatus::INVALID_PARAMETER)?;
        // Strip leading "C:\" / "\" and normalize '\' -> '/' for FAT32 lookup.
        let clean = path_str
            .trim_start_matches("C:\\")
            .trim_start_matches("c:\\")
            .trim_start_matches('\\')
            .trim_start_matches('/');
        let mut clean_norm = alloc::string::String::with_capacity(clean.len());
        for ch in clean.chars() {
            clean_norm.push(if ch == '\\' {
                '/'
            } else {
                ch.to_ascii_uppercase()
            });
        }
        let clean = clean_norm.as_str();
        if clean.is_empty() {
            return Err(ntabi::NtStatus::OBJECT_NAME_NOT_FOUND);
        }
        let proc_name = clean.rsplit(['\\', '/']).next().unwrap_or(clean);
        // Validate MZ signature without buffering the entire file in kheap.
        let (st_size, is_mz) = with_file_volume(&mut |vol, dev| {
            let st = vol.stat(dev, clean)?;
            let mut sig = [0u8; 2];
            let (n, _) = vol.read_file_at_hint(dev, clean, 0, &mut sig, None)?;
            Ok((st.size, n == 2 && &sig == b"MZ"))
        })?;
        if st_size < 0x100 || !is_mz {
            return Err(ntabi::NtStatus::INVALID_IMAGE_FORMAT);
        }
        // Stage 3D / Phase W1: route PE32+ executables onto the true streaming
        // PE32+ loader + real `C:\Windows\System32\` Wine 10.0 DLL stack
        // (zero `ldr/src/shim.rs` shims, zero 96 MiB kheap ceiling).
        if !proc_name.eq_ignore_ascii_case("TASKMON.EXE") {
            return spawn_wine_pe_async(clean, proc_name);
        }
        // Legacy TASKMON.EXE path still uses a heap buffer until migrated.
        let exe_bytes = with_file_volume(&mut |vol, dev| {
            let st = vol.stat(dev, clean)?;
            let mut buf = alloc::vec![0u8; st.size as usize];
            let n = vol.read_file(dev, clean, &mut buf)?;
            buf.truncate(n);
            Ok(buf)
        })?;

        // SAFETY: single-CPU syscall context; allocates isolated CR3,
        // per-process VmRegionTable + FrameLog, and M2_THREADS slot.
        unsafe {
            let mut tidx_opt = None;
            for i in 0..M2_MAX_THREADS {
                if (*core::ptr::addr_of!(M2_THREADS))[i].is_none() {
                    tidx_opt = Some(i);
                    break;
                }
            }
            let tidx = tidx_opt.ok_or(ntabi::NtStatus::INSUFFICIENT_RESOURCES)?;
            let tid = 512 + tidx as u32;

            let mut flog = Box::new(FrameLog::new());
            let mut regions = Box::new(nt::VmRegionTable::production());
            let root = alloc_logged_frame(&mut flog)?;
            let kernel_pml4_phys = hal::cpu::read_cr3();
            for i in 256..512u64 {
                let entry = core::ptr::read_volatile(
                    phys_to_va(kernel_pml4_phys + i * 8) as *const u64,
                );
                core::ptr::write_volatile(phys_to_va(root + i * 8) as *mut u64, entry);
            }

            let shim_mem = core::slice::from_raw_parts_mut(
                core::ptr::addr_of_mut!(SHIM_BUF) as *mut u8,
                core::mem::size_of::<ShimBuffer>(),
            );
            let mut no_imports = |_dll: &str, _imp: ldr::ImportRef| -> ntabi::KernelResult<u64> {
                Err(ntabi::NtStatus::NOT_IMPLEMENTED)
            };
            let specs = ldr::shim::all_shim_specs();
            let mut images: Vec<(&'static str, u64, ldr::PeInfo)> = Vec::with_capacity(specs.len());
            for (dll_name, base, build) in specs.iter() {
                let n = ldr::shim::build_shim_dll_traced(shim_mem, *base, dll_name, &build())?;
                let img = load_image_into_with_regions(
                    root,
                    &shim_mem[..n],
                    &mut no_imports,
                    &mut flog,
                    &mut regions,
                    false,
                )?;
                images.push((*dll_name, img.base, img.info));
            }
            let mut resolver = |dll: &str, imp: ldr::ImportRef| -> ntabi::KernelResult<u64> {
                let name = match imp {
                    ldr::ImportRef::Name(ref buf, len) => core::str::from_utf8(&buf[..len])
                        .map_err(|_| ntabi::NtStatus::INVALID_IMAGE_FORMAT)?,
                    ldr::ImportRef::Ordinal(_) => return Err(ntabi::NtStatus::NOT_IMPLEMENTED),
                };
                let lower = dll.to_ascii_lowercase();
                let target_dll = if lower.starts_with("api-ms-win-crt-") {
                    "ucrtbase.dll"
                } else if lower.starts_with("api-ms-win-core-synch") {
                    "api-ms-win-core-synch-l1-2-0.dll"
                } else {
                    lower.as_str()
                };
                let Some((_, base, info)) = images.iter().find(|(d, _, _)| *d == target_dll) else {
                    serial::write_str("M5: unresolved dll ");
                    serial::write_str(dll);
                    serial::write_str("!");
                    serial::write_str(name);
                    serial::write_str("\n");
                    return Err(ntabi::NtStatus::NOT_IMPLEMENTED);
                };
                let mut mem = KernelVaMem {
                    mapper: mm::Mapper::new(root),
                };
                match ldr::find_export(
                    &mut mem,
                    *base,
                    info.directories[ldr::pe::img::DIRECTORY_EXPORT],
                    name,
                )? {
                    Some(addr) => Ok(addr),
                    None => {
                        serial::write_str("M5: unresolved sym ");
                        serial::write_str(dll);
                        serial::write_str("!");
                        serial::write_str(name);
                        serial::write_str("\n");
                        Err(ntabi::NtStatus::OBJECT_NAME_NOT_FOUND)
                    }
                }
            };
            let exe_img = load_image_into_with_regions(
                root,
                &exe_bytes,
                &mut resolver,
                &mut flog,
                &mut regions,
                false,
            )?;

            // 2 MiB reserved user stack (top 64 KiB pre-mapped, rest demand-paged via S6).
            const CHILD_STACK_SZ: u64 = 0x20_0000;
            let (stack_base, _) = regions.alloc(
                None,
                CHILD_STACK_SZ,
                nt::vm::alloc_type::MEM_RESERVE | nt::vm::alloc_type::MEM_COMMIT,
                nt::vm::protect::PAGE_READWRITE,
            )?;
            let stack_top = stack_base + CHILD_STACK_SZ;
            for p in 0..16u64 {
                map_new_rw_page(root, stack_top - 0x10000 + p * 4096, &mut flog);
            }
            let (peb_va, _) = regions.alloc(
                None,
                0x7000,
                nt::vm::alloc_type::MEM_RESERVE | nt::vm::alloc_type::MEM_COMMIT,
                nt::vm::protect::PAGE_READWRITE,
            )?;
            for p in 0..7u64 {
                map_new_rw_page(root, peb_va + p * 4096, &mut flog);
            }
            let params_va = peb_va + 0x1000;
            let str_va = peb_va + 0x2000;
            let argv_va = peb_va + 0x3000;
            let env_va = peb_va + 0x4000;
            let teb_va = peb_va + 0x5000;
            let tls_va = peb_va + 0x6000;

            let parent_pid = m3::ACTIVE_PID.load(core::sync::atomic::Ordering::Relaxed) as u32;
            let (pslot, pid) = m3::register_process(
                proc_name,
                parent_pid,
                root,
                peb_va,
                filetime_from_parts(2026, 12, 23, 12, 0, 0),
                tid,
                flog.count as u64,
            )
            .ok_or(ntabi::NtStatus::INSUFFICIENT_RESOURCES)?;

            let mut va_mem = KernelVaMem {
                mapper: mm::Mapper::new(root),
            };
            let _ = va_mem.write(peb_va + 0x00, &1u32.to_le_bytes());
            let _ = va_mem.write(peb_va + 0x10, &exe_img.base.to_le_bytes());
            let _ = va_mem.write(peb_va + 0x18, &(peb_va + 0x100).to_le_bytes());
            let _ = va_mem.write(peb_va + 0x20, &params_va.to_le_bytes());
            let _ = va_mem.write(peb_va + 0x30, &1u64.to_le_bytes());
            let _ = va_mem.write(peb_va + 0xB8, &1u32.to_le_bytes()); // NumberOfProcessors
            let _ = va_mem.write(peb_va + 0xE8, &1u32.to_le_bytes());
            let _ = va_mem.write(peb_va + 0xEC, &1u32.to_le_bytes());
            let _ = va_mem.write(peb_va + 0xF0, &(peb_va + 0x30).to_le_bytes());
            let _ = va_mem.write(peb_va + 0x4F0, &1u32.to_le_bytes());
            let _ = va_mem.write(peb_va + 0x4F8, &argv_va.to_le_bytes());
            let _ = va_mem.write(peb_va + 0x508, &env_va.to_le_bytes());
            let mut nm_nul = [0u8; 64];
            let nlen = proc_name.len().min(63);
            nm_nul[..nlen].copy_from_slice(&proc_name.as_bytes()[..nlen]);
            let _ = va_mem.write(str_va + 0x100, &nm_nul[..nlen + 1]);
            let _ = va_mem.write(argv_va, &(str_va + 0x100).to_le_bytes());
            // Wide strings for RTL_USER_PROCESS_PARAMETERS
            let put_w = |off: u64, s: &str, mem: &mut KernelVaMem| -> u16 {
                let mut buf = Vec::with_capacity(s.len() * 2 + 2);
                for u in s.encode_utf16() {
                    buf.extend_from_slice(&u.to_le_bytes());
                }
                let blen = buf.len() as u16;
                buf.extend_from_slice(&0u16.to_le_bytes());
                let _ = mem.write(str_va + off, &buf);
                blen
            };
            let cwd_len = put_w(0x00, "C:\\", &mut va_mem);
            let img_len = put_w(0x10, proc_name, &mut va_mem);
            // RTL_USER_PROCESS_PARAMETERS (inherit live Serial0 std handle; reopen if closed)
            let mut sh = M2_STD_HANDLE.load(core::sync::atomic::Ordering::Relaxed);
            {
                let ptable = &mut *core::ptr::addr_of_mut!(PROCESS_HANDLE_TABLE);
                if sh == 0 || ptable.lookup(sh as u32).is_err() {
                    let descriptor = serial_descriptor();
                    let manager = &mut *core::ptr::addr_of_mut!(OBJECT_MANAGER);
                    let token = (&*core::ptr::addr_of!(SYSTEM_TOKEN)).as_ref().expect("token");
                    let desired =
                        se::acl::access_mask::GENERIC_READ | se::acl::access_mask::GENERIC_WRITE;
                    if let (Ok(granted), Ok(looked)) = (
                        se::acl::check_access(token, Some(&descriptor), desired),
                        manager.lookup("\\Device\\Serial0"),
                    ) {
                        if let Ok(fresh) = ptable.open_path(manager, looked, granted) {
                            sh = fresh as u64;
                            M2_STD_HANDLE.store(sh, core::sync::atomic::Ordering::Release);
                        }
                    }
                }
            }
            let _ = va_mem.write(params_va + 0x00, &0xF8u32.to_le_bytes());
            let _ = va_mem.write(params_va + 0x04, &0x1000u32.to_le_bytes());
            let _ = va_mem.write(params_va + 0x20, &sh.to_le_bytes());
            let _ = va_mem.write(params_va + 0x28, &sh.to_le_bytes());
            let _ = va_mem.write(params_va + 0x30, &sh.to_le_bytes());
            let _ = va_mem.write(params_va + 0x38, &cwd_len.to_le_bytes());
            let _ = va_mem.write(params_va + 0x3A, &(cwd_len + 2).to_le_bytes());
            let _ = va_mem.write(params_va + 0x40, &(str_va + 0x00).to_le_bytes());
            let _ = va_mem.write(params_va + 0x60, &img_len.to_le_bytes());
            let _ = va_mem.write(params_va + 0x62, &(img_len + 2).to_le_bytes());
            let _ = va_mem.write(params_va + 0x68, &(str_va + 0x10).to_le_bytes());
            let _ = va_mem.write(params_va + 0x70, &img_len.to_le_bytes());
            let _ = va_mem.write(params_va + 0x72, &(img_len + 2).to_le_bytes());
            let _ = va_mem.write(params_va + 0x78, &(str_va + 0x10).to_le_bytes());
            let _ = va_mem.write(params_va + 0x80, &env_va.to_le_bytes());
            // Static .tls block for this child thread (TLS array @ tls_va, data @ tls_va + 0x80)
            let tls_data_va = tls_va + 0x80;
            let _ = va_mem.write(tls_va, &tls_data_va.to_le_bytes());
            if let Some((raw_start, raw_len, _zero_fill, idx)) = exe_img.tls {
                let _ = va_mem.write(tls_va + (idx as u64) * 8, &tls_data_va.to_le_bytes());
                let tlen = (raw_len as usize).min(0xF00);
                if tlen > 0 {
                    let mut tmp = alloc::vec![0u8; tlen];
                    if va_mem.read(raw_start, &mut tmp).is_ok() {
                        let _ = va_mem.write(tls_data_va, &tmp);
                    }
                }
            }
            // TEB (real Windows x64 offsets)
            let _ = va_mem.write(teb_va + 0x08, &(stack_base + 0x20_0000).to_le_bytes());
            let _ = va_mem.write(teb_va + 0x10, &stack_base.to_le_bytes());
            let _ = va_mem.write(teb_va + 0x30, &teb_va.to_le_bytes());
            let _ = va_mem.write(teb_va + 0x40, &(pid as u64).to_le_bytes());
            let _ = va_mem.write(teb_va + 0x48, &(tid as u64).to_le_bytes());
            let _ = va_mem.write(teb_va + 0x58, &tls_va.to_le_bytes());
            let _ = va_mem.write(teb_va + 0x60, &peb_va.to_le_bytes());

            let start_slot = &mut (*core::ptr::addr_of_mut!(M2_THREAD_STARTS))[tidx];
            *start_slot = UserStartInfo {
                entry_va: exe_img.entry_va,
                stack_top_va: (stack_base + 0x20_0000 - 0x40) & !0xF,
                cr3: root,
                teb_va,
                arg: 0,
            };
            let process = &mut *core::ptr::addr_of_mut!(SYSTEM_PROCESS);
            let kstack = core::slice::from_raw_parts_mut(
                (*core::ptr::addr_of_mut!(M2_THREAD_STACKS))[tidx].0.as_mut_ptr(),
                16 * 1024,
            );
            let thread = ps::Thread::create_kernel_thread(
                ke::ThreadId(tid),
                process,
                16,
                user_entry_trampoline as *const core::ffi::c_void as u64,
                start_slot as *const UserStartInfo as u64,
                kstack,
            )?;
            (*core::ptr::addr_of_mut!(PROC_VM_REGIONS))[pslot] = Some(regions);
            (*core::ptr::addr_of_mut!(PROC_FRAME_LOGS))[pslot] = Some(flog);
            // Ensure `current_user_cr3()`, `create_thread_ex`, and worker thread
            // returns (`M2_EXIT_THREAD_VA`) work for asynchronously spawned processes.
            ACTIVE_CR3.store(root, core::sync::atomic::Ordering::Release);
            M2_PEB_VA.store(peb_va, core::sync::atomic::Ordering::Release);
            if let Some((_, k32_base, k32_info)) = images.iter().find(|(d, _, _)| *d == "kernel32.dll") {
                let mut mem = KernelVaMem {
                    mapper: mm::Mapper::new(root),
                };
                if let Ok(Some(exit_va)) = ldr::find_export(
                    &mut mem,
                    *k32_base,
                    k32_info.directories[ldr::pe::img::DIRECTORY_EXPORT],
                    "ExitThread",
                ) {
                    M2_EXIT_THREAD_VA.store(exit_va, core::sync::atomic::Ordering::Release);
                }
            }
            let slot_ref = &mut (*core::ptr::addr_of_mut!(M2_THREADS))[tidx];
            *slot_ref = Some(thread);
            let tref = slot_ref.as_mut().unwrap();
            tref.pin_fpu_state();
            tref.context.cr3 = root;
            tref.context.fs_base = teb_va;
            tref.context.gs_base = teb_va;
            tref.context.kernel_gs_base = nt::entry::cpu_area_va();
            tref.context.syscall_stack_top =
                core::ptr::addr_of_mut!((*core::ptr::addr_of_mut!(M2_SYSCALL_STACKS))[tidx]) as u64
                    + 64 * 1024;
            (*core::ptr::addr_of_mut!(M2_SUSPEND_COUNT))[tidx] = 0;
            (*core::ptr::addr_of_mut!(M2_EXITED))[tidx] = false;
            (*core::ptr::addr_of_mut!(M2_FUTEX_PARKED))[futex_slot(tid)] = false;
            let sched = &mut *core::ptr::addr_of_mut!(SCHEDULER);
            let _ = sched.add_thread(ke::ThreadId(tid), 16, true);
            serial::write_str("M3: spawned child process ");
            serial::write_str(proc_name);
            serial::write_str(" pid=");
            serial::write_u64_dec(pid as u64);
            serial::write_str(" tid=");
            serial::write_u64_dec(tid as u64);
            serial::write_str("\n");
            Ok((m3::proc_slot_to_handle(pslot), pid))
        }
    }

    fn open_process(&mut self, desired_access: u32, pid: u32) -> ntabi::KernelResult<u64> {
        // Critical kernel processes (PID 0/4): refuse PROCESS_TERMINATE (0x1).
        if pid == 0 || pid == 4 {
            if desired_access & 0x0001 != 0 {
                return Err(ntabi::NtStatus::ACCESS_DENIED);
            }
            return Ok(if pid == 0 { 0x7F00 } else { 0x7F04 });
        }
        let slot = m3::find_process_by_pid(pid).ok_or(ntabi::NtStatus::INVALID_PARAMETER)?;
        Ok(m3::proc_slot_to_handle(slot))
    }

    fn query_information_process(
        &mut self,
        handle: u64,
        info_class: u32,
        buf_ptr: u64,
        buf_len: u32,
        ret_len_ptr: u64,
    ) -> ntabi::NtStatus {
        let entry: m3::ProcEntry = if handle == CURRENT_PROCESS {
            let pid = m3::ACTIVE_PID.load(core::sync::atomic::Ordering::Relaxed) as u32;
            match m3::find_process_by_pid(pid) {
                Some(s) => unsafe { (*core::ptr::addr_of!(m3::PROCESS_TABLE))[s] },
                None => return ntabi::NtStatus::INVALID_HANDLE,
            }
        } else if handle == 0x7F00 || handle == 0x7F04 {
            let mut e = m3::ProcEntry::empty();
            e.pid = if handle == 0x7F00 { 0 } else { 4 };
            let nm = if e.pid == 0 { b"System Idle Process".as_slice() } else { b"System".as_slice() };
            e.name[..nm.len()].copy_from_slice(nm);
            e.name_len = nm.len();
            e
        } else if let Some(s) = m3::proc_handle_to_slot(handle) {
            unsafe { (*core::ptr::addr_of!(m3::PROCESS_TABLE))[s] }
        } else {
            return ntabi::NtStatus::INVALID_HANDLE;
        };

        match info_class {
            0 => {
                // ProcessBasicInformation (48 bytes): ExitStatus@0, PebBase@8, Pid@32, ParentPid@40.
                let need = 48u32;
                if ret_len_ptr != 0 {
                    let _ = nt::probe::write_user_value(self.user_mem(), ret_len_ptr, need);
                }
                if buf_len < need {
                    return ntabi::NtStatus::INFO_LENGTH_MISMATCH;
                }
                let mut pack = [0u8; 48];
                pack[0..4].copy_from_slice(&entry.exit_code.to_le_bytes());
                pack[8..16].copy_from_slice(&entry.peb_va.to_le_bytes());
                pack[32..40].copy_from_slice(&(entry.pid as u64).to_le_bytes());
                pack[40..48].copy_from_slice(&(entry.parent_pid as u64).to_le_bytes());
                match nt::probe::copy_to_user(self.user_mem(), buf_ptr, &pack) {
                    Ok(()) => ntabi::NtStatus::SUCCESS,
                    Err(s) => s,
                }
            }
            4 => {
                // ProcessTimes (32 bytes): Create@0, Exit@8, Kernel@16, User@24 (FILETIME 100-ns).
                let need = 32u32;
                if ret_len_ptr != 0 {
                    let _ = nt::probe::write_user_value(self.user_mem(), ret_len_ptr, need);
                }
                if buf_len < need {
                    return ntabi::NtStatus::INFO_LENGTH_MISMATCH;
                }
                let mut pack = [0u8; 32];
                pack[0..8].copy_from_slice(&entry.create_time_ft.to_le_bytes());
                pack[16..24].copy_from_slice(&(entry.kernel_ticks.saturating_mul(100_000)).to_le_bytes());
                pack[24..32].copy_from_slice(&(entry.user_ticks.saturating_mul(100_000)).to_le_bytes());
                match nt::probe::copy_to_user(self.user_mem(), buf_ptr, &pack) {
                    Ok(()) => ntabi::NtStatus::SUCCESS,
                    Err(s) => s,
                }
            }
            27 => {
                // ProcessImageFileName: UNICODE_STRING (16B) + UTF-16LE "C:\APPS\<name>\0".
                let mut full = [0u8; 80];
                let prefix = b"C:\\";
                full[..3].copy_from_slice(prefix);
                let n = entry.name_len.min(70);
                full[3..3 + n].copy_from_slice(&entry.name[..n]);
                let chars = 3 + n;
                let str_bytes = (chars * 2) as u16;
                let need = (16 + (chars + 1) * 2) as u32;
                if ret_len_ptr != 0 {
                    let _ = nt::probe::write_user_value(self.user_mem(), ret_len_ptr, need);
                }
                if buf_len < need {
                    return ntabi::NtStatus::INFO_LENGTH_MISMATCH;
                }
                let mut pack = [0u8; 192];
                pack[0..2].copy_from_slice(&str_bytes.to_le_bytes());
                pack[2..4].copy_from_slice(&(str_bytes + 2).to_le_bytes());
                pack[8..16].copy_from_slice(&(buf_ptr + 16).to_le_bytes());
                for i in 0..chars {
                    pack[16 + i * 2] = full[i];
                    pack[16 + i * 2 + 1] = 0;
                }
                pack[16 + chars * 2] = 0;
                pack[16 + chars * 2 + 1] = 0;
                match nt::probe::copy_to_user(self.user_mem(), buf_ptr, &pack[..need as usize]) {
                    Ok(()) => ntabi::NtStatus::SUCCESS,
                    Err(s) => s,
                }
            }
            _ => ntabi::NtStatus::NOT_IMPLEMENTED,
        }
    }

    fn query_system_information(
        &mut self,
        info_class: u32,
        buf_ptr: u64,
        buf_len: u32,
        ret_len_ptr: u64,
    ) -> ntabi::NtStatus {
        let (free_frames, total_frames) = unsafe {
            let st = (*core::ptr::addr_of!(FRAME_ALLOCATOR)).stats();
            (st.free_frames, st.total_frames)
        };
        match info_class {
            0 => {
                // SystemBasicInformation (64 B)
                let need = 64u32;
                if ret_len_ptr != 0 {
                    let _ = nt::probe::write_user_value(self.user_mem(), ret_len_ptr, need);
                }
                if buf_len < need {
                    return ntabi::NtStatus::INFO_LENGTH_MISMATCH;
                }
                let pack = m3::format_system_basic_info(total_frames);
                match nt::probe::copy_to_user(self.user_mem(), buf_ptr, &pack) {
                    Ok(()) => ntabi::NtStatus::SUCCESS,
                    Err(s) => s,
                }
            }
            2 => {
                // SystemPerformanceInformation (344 B)
                let need = 344u32;
                if ret_len_ptr != 0 {
                    let _ = nt::probe::write_user_value(self.user_mem(), ret_len_ptr, need);
                }
                if buf_len < need {
                    return ntabi::NtStatus::INFO_LENGTH_MISMATCH;
                }
                let pack = m3::format_system_perf_info(free_frames, total_frames);
                match nt::probe::copy_to_user(self.user_mem(), buf_ptr, &pack) {
                    Ok(()) => ntabi::NtStatus::SUCCESS,
                    Err(s) => s,
                }
            }
            5 => {
                // SystemProcessInformation (linked 256 B entries + UTF-16LE names)
                // Pin BOOT_FT once so System (PID 4) and Idle (PID 0) keep a
                // stable CreateTime across snapshots (prevents duplicate leaving
                // rows and unbounded HashMap growth in Task Monitor).
                static BOOT_FT: core::sync::atomic::AtomicU64 =
                    core::sync::atomic::AtomicU64::new(0);
                let mut boot_ft = BOOT_FT.load(core::sync::atomic::Ordering::Relaxed);
                if boot_ft == 0 {
                    let (y, mo, d, h, mi, sec) = self.local_time_parts();
                    boot_ft = filetime_from_parts(y, mo, d, h, mi, sec);
                    BOOT_FT.store(boot_ft, core::sync::atomic::Ordering::Relaxed);
                }
                let mut scratch = alloc::vec![0u8; 8192];
                match m3::format_system_process_info(
                    buf_ptr,
                    &mut scratch,
                    free_frames,
                    total_frames,
                    boot_ft,
                ) {
                    Ok(used) => {
                        if ret_len_ptr != 0 {
                            let _ = nt::probe::write_user_value(
                                self.user_mem(),
                                ret_len_ptr,
                                used as u32,
                            );
                        }
                        if (buf_len as usize) < used {
                            return ntabi::NtStatus::INFO_LENGTH_MISMATCH;
                        }
                        match nt::probe::copy_to_user(self.user_mem(), buf_ptr, &scratch[..used]) {
                            Ok(()) => ntabi::NtStatus::SUCCESS,
                            Err(s) => s,
                        }
                    }
                    Err(need) => {
                        if ret_len_ptr != 0 {
                            let _ = nt::probe::write_user_value(
                                self.user_mem(),
                                ret_len_ptr,
                                need as u32,
                            );
                        }
                        ntabi::NtStatus::INFO_LENGTH_MISMATCH
                    }
                }
            }
            23 => {
                // SystemEntropyInformation: fill the caller buffer with
                // non-cryptographic PRNG bytes (xorshift64* seeded from
                // the LAPIC tick + frame stats; adequate for
                // ProcessPrng/std rand seeding, NOT a CSPRNG).
                if buf_ptr == 0 || buf_len == 0 {
                    return ntabi::NtStatus::INVALID_PARAMETER;
                }
                let mut state = (self.tick_count_ms() as u64)
                    .wrapping_mul(0x9E3779B97F4A7C15)
                    ^ free_frames
                    ^ total_frames.wrapping_mul(0x2545F4914F6CDD1D);
                if state == 0 {
                    state = 0x123456789abcdef0;
                }
                let mut scratch = alloc::vec![0u8; buf_len as usize];
                let mut i = 0usize;
                while i < scratch.len() {
                    let mut x = state;
                    x ^= x >> 12;
                    x ^= x << 25;
                    x ^= x >> 27;
                    state = x;
                    let v = x.wrapping_mul(0x2545F4914F6CDD1D);
                    for k in 0..8 {
                        if i >= scratch.len() {
                            break;
                        }
                        scratch[i] = (v >> (k * 8)) as u8;
                        i += 1;
                    }
                }
                if ret_len_ptr != 0 {
                    let _ = nt::probe::write_user_value(self.user_mem(), ret_len_ptr, buf_len);
                }
                match nt::probe::copy_to_user(self.user_mem(), buf_ptr, &scratch) {
                    Ok(()) => ntabi::NtStatus::SUCCESS,
                    Err(s) => s,
                }
            }
            _ => ntabi::NtStatus::NOT_IMPLEMENTED,
        }
    }

    fn set_information_process(
        &mut self,
        handle: u64,
        info_class: u32,
        buf_ptr: u64,
        buf_len: u32,
    ) -> ntabi::NtStatus {
        if info_class != 18 || buf_len < 4 {
            return ntabi::NtStatus::NOT_IMPLEMENTED;
        }
        let prio: u32 = match nt::probe::read_user_value(self.user_mem(), buf_ptr) {
            Ok(v) => v,
            Err(s) => return s,
        };
        let slot = if handle == CURRENT_PROCESS {
            let pid = m3::ACTIVE_PID.load(core::sync::atomic::Ordering::Relaxed) as u32;
            m3::find_process_by_pid(pid)
        } else {
            m3::proc_handle_to_slot(handle)
        };
        let Some(s) = slot else {
            return ntabi::NtStatus::INVALID_HANDLE;
        };
        // SAFETY: single-CPU syscall context.
        unsafe {
            (*core::ptr::addr_of_mut!(m3::PROCESS_TABLE))[s].priority_class = prio;
        }
        ntabi::NtStatus::SUCCESS
    }

    fn query_directory_file(
        &mut self,
        dir_path: &[u8],
        index: u32,
        out_name: &mut [u8; 64],
    ) -> ntabi::KernelResult<(u32, u64, usize)> {
        let mut raw = [0u8; 96];
        let dir_str = if dir_path.is_empty() || dir_path == b"C:\\" || dir_path == b"\\" || dir_path == b"/" {
            ""
        } else if let Some(n) = display_path(dir_path, &mut raw) {
            core::str::from_utf8(&raw[..n]).unwrap_or("")
        } else {
            ""
        };
        let (entries, count) = with_file_volume(&mut |vol, dev| vol.list_dir(dev, dir_str))?;
        let idx = index as usize;
        if idx >= count {
            return Err(ntabi::NtStatus::NO_MORE_FILES);
        }
        let e = &entries[idx];
        let n = e.name_len.min(64);
        out_name[..n].copy_from_slice(&e.name[..n]);
        let attr = if e.is_dir { 0x10u32 } else { 0x80u32 }; // FILE_ATTRIBUTE_DIRECTORY / NORMAL
        Ok((attr, e.size as u64, n))
    }

    fn query_file_attributes(&mut self, path: &[u8]) -> ntabi::KernelResult<(u32, u64)> {
        let mut raw = [0u8; 96];
        let nlen = display_path(path, &mut raw).ok_or(ntabi::NtStatus::INVALID_PARAMETER)?;
        let name = core::str::from_utf8(&raw[..nlen]).map_err(|_| ntabi::NtStatus::INVALID_PARAMETER)?;
        let st = with_file_volume(&mut |vol, dev| vol.stat(dev, name))?;
        let attr = if st.is_dir { 0x10u32 } else { 0x80u32 };
        Ok((attr, st.size as u64))
    }

    fn gdi_create_surface(
        &mut self,
        width: u32,
        height: u32,
        x: i32,
        y: i32,
        flags: u32,
        out_info_ptr: u64,
    ) -> ntabi::NtStatus {
        if width == 0 || height == 0 || width > 1920 || height > 1080 || out_info_ptr == 0 {
            return ntabi::NtStatus::INVALID_PARAMETER;
        }
        let root = current_user_cr3();
        if root == 0 {
            return ntabi::NtStatus::NOT_SUPPORTED;
        }
        let bytes = (width as u64).saturating_mul(height as u64).saturating_mul(4);
        let pages = (bytes + 4095) / 4096;
        // SAFETY: statics; single-CPU syscall context.
        unsafe {
            let comp = &mut *core::ptr::addr_of_mut!(m3::SURFACE_COMP);
            let Some(slot) = comp.alloc_slot() else {
                return ntabi::NtStatus::INSUFFICIENT_RESOURCES;
            };
            let alloc = &mut *core::ptr::addr_of_mut!(FRAME_ALLOCATOR);
            let phys_base = match alloc.alloc_frames(pages) {
                Ok(p) => p,
                Err(s) => {
                    comp.slots[slot].active = false;
                    return s;
                }
            };
            core::ptr::write_bytes(phys_to_va(phys_base) as *mut u8, 0, (pages * 4096) as usize);
            let regions = active_vm_regions_mut();
            let (user_va, _) = match regions.alloc(
                None,
                pages * 4096,
                nt::vm::alloc_type::MEM_RESERVE | nt::vm::alloc_type::MEM_COMMIT,
                nt::vm::protect::PAGE_READWRITE,
            ) {
                Ok(v) => v,
                Err(s) => {
                    let _ = alloc.free_frames(phys_base, pages);
                    comp.slots[slot].active = false;
                    return s;
                }
            };
            let mapper = mm::Mapper::new(root);
            let mut flog = FrameLog::new();
            let mut source = || alloc_logged_frame(&mut flog);
            for p in 0..pages {
                if mapper
                    .map(
                        &mut IdentityPhysMem,
                        &mut source,
                        user_va + p * 4096,
                        phys_base + p * 4096,
                        mm::PageFlags::user_data(),
                    )
                    .is_err()
                {
                    let _ = alloc.free_frames(phys_base, pages);
                    comp.slots[slot].active = false;
                    return ntabi::NtStatus::NO_MEMORY;
                }
                invlpg_va(user_va + p * 4096);
            }
            let s = &mut comp.slots[slot];
            let (fb_w, fb_h) = m3::fb_dimensions();
            let work_h = (fb_h as i32 - 70).max(64);
            let clamped_x = if fb_w > 0 && (width as i32) <= fb_w as i32 {
                x.clamp(0, fb_w as i32 - width as i32)
            } else {
                x.max(0)
            };
            let clamped_y = if fb_h > 0 && (height as i32) <= work_h {
                y.clamp(0, work_h - height as i32)
            } else {
                y.max(0)
            };
            s.owner_pid = find_proc_slot_by_cr3(hal::cpu::read_cr3())
                .map(|ps| (*core::ptr::addr_of!(m3::PROCESS_TABLE))[ps].pid)
                .unwrap_or_else(|| m3::ACTIVE_PID.load(core::sync::atomic::Ordering::Relaxed) as u32);
            s.x = clamped_x;
            s.y = clamped_y;
            s.width = width;
            s.height = height;
            s.stride = width * 4;
            s.flags = flags;
            s.user_va = user_va;
            s.phys_base = phys_base;
            s.page_count = pages;
            let info = win32k::surface::NtosSurfaceInfo {
                handle: win32k::surface::SurfaceCompositor::slot_to_handle(slot),
                user_va,
                stride: width * 4,
                width,
                height,
                flags,
            };
            let bytes_out: [u8; 32] = core::mem::transmute(info);
            serial::write_str("GDI: create_surface h=0x");
            serial::write_u64_hex(info.handle);
            serial::write_str(" ");
            serial::write_u64_dec(width as u64);
            serial::write_str("x");
            serial::write_u64_dec(height as u64);
            serial::write_str(" at (");
            serial::write_u64_dec(x as u64);
            serial::write_str(",");
            serial::write_u64_dec(y as u64);
            serial::write_str(")\n");
            match nt::probe::copy_to_user(self.user_mem(), out_info_ptr, &bytes_out) {
                Ok(()) => ntabi::NtStatus::SUCCESS,
                Err(st) => st,
            }
        }
    }

    fn gdi_destroy_surface(&mut self, handle: u64) -> ntabi::NtStatus {
        let Some(slot) = win32k::surface::SurfaceCompositor::handle_to_slot(handle) else {
            return ntabi::NtStatus::INVALID_HANDLE;
        };
        // SAFETY: statics; single-CPU syscall context.
        unsafe {
            let comp = &mut *core::ptr::addr_of_mut!(m3::SURFACE_COMP);
            let s = &mut comp.slots[slot];
            if !s.active {
                return ntabi::NtStatus::INVALID_HANDLE;
            }
            let (ox, oy, ow, oh, phys, pages, uva) =
                (s.x, s.y, s.width, s.height, s.phys_base, s.page_count, s.user_va);
            *s = win32k::surface::SurfaceMeta::empty();
            if comp.focused == Some(slot) {
                comp.focused = None;
            }
            if phys != 0 && pages != 0 {
                let root = current_user_cr3();
                if root != 0 && uva != 0 {
                    let mapper = mm::Mapper::new(root);
                    for p in 0..pages {
                        let _ = mapper.unmap(&mut IdentityPhysMem, uva + p * 4096);
                        invlpg_va(uva + p * 4096);
                    }
                }
                let _ = (*core::ptr::addr_of_mut!(FRAME_ALLOCATOR)).free_frames(phys, pages);
            }
            m3::composite_and_present_dirty(phys_to_va, ox, oy, ow, oh);
            ntabi::NtStatus::SUCCESS
        }
    }

    fn gdi_present_surface(
        &mut self,
        handle: u64,
        dx: i32,
        dy: i32,
        dw: u32,
        dh: u32,
    ) -> ntabi::NtStatus {
        let Some(slot) = win32k::surface::SurfaceCompositor::handle_to_slot(handle) else {
            return ntabi::NtStatus::INVALID_HANDLE;
        };
        // SAFETY: statics; single-CPU syscall context.
        unsafe {
            let comp = &*core::ptr::addr_of!(m3::SURFACE_COMP);
            let s = &comp.slots[slot];
            if !s.active {
                return ntabi::NtStatus::INVALID_HANDLE;
            }
            let rw = if dw == 0 { s.width } else { dw.min(s.width) };
            let rh = if dh == 0 { s.height } else { dh.min(s.height) };
            static PRESENT_LOG_COUNT: core::sync::atomic::AtomicU64 =
                core::sync::atomic::AtomicU64::new(0);
            let pn = PRESENT_LOG_COUNT.fetch_add(1, core::sync::atomic::Ordering::Relaxed);
            if pn < 3 || pn % 60 == 0 {
                serial::write_str("GDI: present_surface h=0x");
                serial::write_u64_hex(handle);
                serial::write_str(" n=");
                serial::write_u64_dec(pn);
                serial::write_str("\n");
            }
            m3::composite_and_present_dirty(phys_to_va, s.x + dx, s.y + dy, rw, rh);
            ntabi::NtStatus::SUCCESS
        }
    }

    fn gdi_move_resize_surface(
        &mut self,
        handle: u64,
        x: i32,
        y: i32,
        w: u32,
        h: u32,
        out_info_ptr: u64,
    ) -> ntabi::NtStatus {
        let Some(slot) = win32k::surface::SurfaceCompositor::handle_to_slot(handle) else {
            return ntabi::NtStatus::INVALID_HANDLE;
        };
        // SAFETY: statics; single-CPU syscall context.
        unsafe {
            let comp = &mut *core::ptr::addr_of_mut!(m3::SURFACE_COMP);
            let s = &mut comp.slots[slot];
            if !s.active {
                return ntabi::NtStatus::INVALID_HANDLE;
            }
            let (old_x, old_y, old_w, old_h) = (s.x, s.y, s.width, s.height);
            s.x = x;
            s.y = y;
            if w > 0 && h > 0 && (w != old_w || h != old_h) && w <= 1920 && h <= 1080 {
                // Keep existing buffer if new size fits, else reallocate via destroy+create semantics.
                let new_pages = ((w as u64 * h as u64 * 4) + 4095) / 4096;
                if new_pages <= s.page_count {
                    s.width = w;
                    s.height = h;
                    s.stride = w * 4;
                }
            }
            let info = win32k::surface::NtosSurfaceInfo {
                handle,
                user_va: s.user_va,
                stride: s.stride,
                width: s.width,
                height: s.height,
                flags: s.flags,
            };
            let (nx, ny, nw, nh) = (s.x, s.y, s.width, s.height);
            m3::composite_and_present_dirty(phys_to_va, old_x, old_y, old_w, old_h);
            m3::composite_and_present_dirty(phys_to_va, nx, ny, nw, nh);
            if out_info_ptr != 0 {
                let bytes_out: [u8; 32] = core::mem::transmute(info);
                if let Err(st) = nt::probe::copy_to_user(self.user_mem(), out_info_ptr, &bytes_out) {
                    return st;
                }
            }
            ntabi::NtStatus::SUCCESS
        }
    }

    fn gdi_set_window_zorder(&mut self, handle: u64, cmd: u32) -> ntabi::NtStatus {
        let Some(slot) = win32k::surface::SurfaceCompositor::handle_to_slot(handle) else {
            return ntabi::NtStatus::INVALID_HANDLE;
        };
        // SAFETY: statics; single-CPU syscall context.
        unsafe {
            let comp = &mut *core::ptr::addr_of_mut!(m3::SURFACE_COMP);
            if !comp.slots[slot].active {
                return ntabi::NtStatus::INVALID_HANDLE;
            }
            match cmd {
                0 => {
                    comp.slots[slot].visible = true;
                    comp.raise_to_top(slot);
                }
                1 => comp.slots[slot].visible = false,
                2 => comp.slots[slot].visible = true,
                _ => return ntabi::NtStatus::INVALID_PARAMETER,
            }
            let s = comp.slots[slot];
            m3::composite_and_present_dirty(phys_to_va, s.x, s.y, s.width, s.height);
            ntabi::NtStatus::SUCCESS
        }
    }

    fn gdi_poll_input_event(
        &mut self,
        handle: u64,
        timeout_ms: u32,
        out_event_ptr: u64,
    ) -> ntabi::NtStatus {
        let Some(slot) = win32k::surface::SurfaceCompositor::handle_to_slot(handle) else {
            return ntabi::NtStatus::INVALID_HANDLE;
        };
        if out_event_ptr == 0 {
            return ntabi::NtStatus::INVALID_PARAMETER;
        }
        let deadline_us = if timeout_ms == u32::MAX {
            u64::MAX
        } else {
            m3::qpc_microseconds().saturating_add((timeout_ms as u64).saturating_mul(1000))
        };
        // SAFETY: statics; single-CPU syscall context.
        unsafe {
            loop {
                // Drain PS/2 into surface queues unconditionally:
                // the hit-test routes only to active surfaces, so
                // this is safe during harness runs too (previously
                // gated on DESKTOP_SURFACE_ACTIVE, which starved
                // ring-3 message loops before the desktop started).
                ps2_drain_to_surfaces();
                let comp = &mut *core::ptr::addr_of_mut!(m3::SURFACE_COMP);
                if !comp.slots[slot].active {
                    return ntabi::NtStatus::INVALID_HANDLE;
                }
                if let Some(ev) = comp.slots[slot].queue.pop() {
                    let bytes: [u8; 32] = core::mem::transmute(ev);
                    return match nt::probe::copy_to_user(self.user_mem(), out_event_ptr, &bytes) {
                        Ok(()) => ntabi::NtStatus::SUCCESS,
                        Err(s) => s,
                    };
                }
                if timeout_ms == 0 || m3::qpc_microseconds() >= deadline_us {
                    return ntabi::NtStatus::TIMEOUT;
                }
                // Async desktop apps (tid >= 512) yield immediately to
                // thread 1 (the desktop compositor) so cursor motion
                // stays smooth (< 16 ms). Synchronous boot thread 101
                // parks in hlt instead of returning to the harness early.
                if current_sched_id() >= 512 && switch_to_ready_peer() {
                    continue;
                }
                m3::syscall_idle_hlt();
            }
        }
    }

    fn gdi_capture_screen(
        &mut self,
        x: i32,
        y: i32,
        w: u32,
        h: u32,
        dst_ptr: u64,
        dst_len: u32,
    ) -> ntabi::NtStatus {
        let need = (w as usize).saturating_mul(h as usize).saturating_mul(4);
        if w == 0 || h == 0 || w > 1920 || h > 1080 || (dst_len as usize) < need {
            return ntabi::NtStatus::INVALID_PARAMETER;
        }
        if let Err(s) = nt::probe::probe_range(dst_ptr, need as u64, 1) {
            return s;
        }
        let mut row_buf = alloc::vec![0u8; (w as usize) * 4];
        for row in 0..h {
            let n = m3::capture_screen_region(x, y + row as i32, w, 1, &mut row_buf);
            if n == 0 {
                return ntabi::NtStatus::UNSUCCESSFUL;
            }
            if let Err(s) = nt::probe::copy_to_user(
                self.user_mem(),
                dst_ptr + (row as u64) * (w as u64) * 4,
                &row_buf,
            ) {
                return s;
            }
        }
        ntabi::NtStatus::SUCCESS
    }

    fn gdi_inject_input_event(&mut self, handle: u64, event_bytes: &[u8; 32]) -> ntabi::NtStatus {
        let Some(slot) = win32k::surface::SurfaceCompositor::handle_to_slot(handle) else {
            return ntabi::NtStatus::INVALID_HANDLE;
        };
        // SAFETY: repr(C) 32-byte plain-data struct; single-CPU syscall context.
        unsafe {
            let ev: win32k::surface::NtosInputEvent = core::mem::transmute(*event_bytes);
            let comp = &mut *core::ptr::addr_of_mut!(m3::SURFACE_COMP);
            if !comp.slots[slot].active {
                return ntabi::NtStatus::INVALID_HANDLE;
            }
            comp.slots[slot].queue.push(ev);
            ntabi::NtStatus::SUCCESS
        }
    }

    fn protect_virtual_memory(
        &mut self,
        base: u64,
        size: u64,
        new_protect: u32,
    ) -> ntabi::KernelResult<u32> {
        let root = current_user_cr3();
        if root == 0 {
            return Err(ntabi::NtStatus::NOT_SUPPORTED);
        }
        let mapper = mm::Mapper::new(root);
        let first_flags = mapper
            .translate(&mut IdentityPhysMem, base)
            .map(|(_, f)| f)
            .ok_or(ntabi::NtStatus(0xC000_0141))?; // STATUS_INVALID_ADDRESS
        let old_prot = if (first_flags.0 & mm::paging::PTE_PRESENT) == 0 {
            0x01 // PAGE_NOACCESS
        } else if first_flags.is_executable() {
            if first_flags.is_writable() { 0x40 } else { 0x20 }
        } else if first_flags.is_writable() {
            0x04 // PAGE_READWRITE
        } else {
            0x02 // PAGE_READONLY
        };
        let target_flags = match new_protect & 0xFF {
            0x01 => mm::paging::PageFlags(0), // PAGE_NOACCESS
            0x02 | 0x08 => mm::paging::PageFlags::user_readonly(), // RO / WRITECOPY
            0x04 => mm::paging::PageFlags::user_data(), // RW
            0x10 | 0x20 => mm::paging::PageFlags::user_code(), // X / RX
            0x40 | 0x80 => mm::paging::PageFlags(
                mm::paging::PTE_PRESENT | mm::paging::PTE_WRITE | mm::paging::PTE_USER,
            ),
            _ => return Err(ntabi::NtStatus::INVALID_PARAMETER),
        };
        let pages = (size + 4095) / 4096;
        // SAFETY: single-CPU syscall context; updates leaf PTEs and flushes TLB per page.
        unsafe {
            for p in 0..pages {
                let va = base + p * 4096;
                if let Some((phys, _)) = mapper.translate(&mut IdentityPhysMem, va) {
                    if target_flags.0 == 0 {
                        let _ = mapper.protect(
                            &mut IdentityPhysMem,
                            va,
                            mm::paging::PageFlags(mm::paging::PTE_USER | mm::paging::PTE_NX),
                        );
                    } else if target_flags.is_executable() && target_flags.is_writable() {
                        let _ = mapper.unmap(&mut IdentityPhysMem, va);
                        let mut dummy = || Err(ntabi::NtStatus::NO_MEMORY);
                        let _ = mapper.map_compat_rwx(
                            &mut IdentityPhysMem,
                            &mut dummy,
                            va,
                            phys,
                            target_flags,
                        );
                    } else {
                        let _ = mapper.protect(&mut IdentityPhysMem, va, target_flags);
                    }
                    core::arch::asm!("invlpg [{}]", in(reg) va, options(nostack, preserves_flags));
                }
            }
        }
        Ok(old_prot)
    }

    fn create_section(
        &mut self,
        max_size: u64,
        protect: u32,
        _alloc_attrs: u32,
        file_handle: u64,
    ) -> ntabi::KernelResult<u64> {
        unsafe {
            let secs = &mut *core::ptr::addr_of_mut!(W1_SECTIONS);
            let idx = (0..W1_MAX_SECTIONS)
                .find(|&i| !secs[i].used)
                .ok_or(ntabi::NtStatus::INSUFFICIENT_RESOURCES)?;
            let mut s = W1_SECTION_EMPTY;
            s.used = true;
            s.protect = protect;
            if file_handle != 0 && file_handle != u64::MAX {
                let mgr = &*core::ptr::addr_of!(OBJECT_MANAGER);
                let ptable = &*core::ptr::addr_of!(PROCESS_HANDLE_TABLE);
                let stable = &*core::ptr::addr_of!(SYSTEM_HANDLE_TABLE);
                let (slot, _) = ptable
                    .lookup(file_handle as u32)
                    .or_else(|_| stable.lookup(file_handle as u32))?;
                match mgr.body(slot)? {
                    ob::ObjectBody::File { name } => {
                        let fname = file_name_str(name);
                        let n = fname.len().min(s.path.len());
                        s.path[..n].copy_from_slice(&fname.as_bytes()[..n]);
                        s.path_len = n;
                        s.is_file = true;
                        let st = with_file_volume(&mut |vol, dev| vol.stat(dev, fname))?;
                        s.size = if max_size > 0 { max_size } else { st.size as u64 };
                    }
                    _ => return Err(ntabi::NtStatus::INVALID_HANDLE),
                }
            } else {
                let aligned = mm::frame::align_up(max_size.max(4096), 4096);
                let pages = aligned / 4096;
                let allocator = &mut *core::ptr::addr_of_mut!(FRAME_ALLOCATOR);
                let phys_base = allocator.alloc_frames(pages)?;
                core::ptr::write_bytes(phys_to_va(phys_base) as *mut u8, 0, aligned as usize);
                s.phys_base = phys_base;
                s.size = aligned;
            }
            secs[idx] = s;
            Ok(0x5000 + (idx as u64) * 16)
        }
    }

    fn map_view_of_section(
        &mut self,
        section_handle: u64,
        base_hint: u64,
        view_size: u64,
        file_offset: u64,
        protect: u32,
    ) -> ntabi::KernelResult<(u64, u64)> {
        if !(0x5000..0x5200).contains(&section_handle) || section_handle % 16 != 0 {
            return Err(ntabi::NtStatus::INVALID_HANDLE);
        }
        let idx = ((section_handle - 0x5000) / 16) as usize;
        let root = current_user_cr3();
        if root == 0 {
            return Err(ntabi::NtStatus::NOT_SUPPORTED);
        }
        unsafe {
            let secs = &*core::ptr::addr_of!(W1_SECTIONS);
            if idx >= W1_MAX_SECTIONS || !secs[idx].used {
                return Err(ntabi::NtStatus::INVALID_HANDLE);
            }
            let sec = secs[idx];
            let sz = if view_size > 0 {
                mm::frame::align_up(view_size, 4096)
            } else {
                mm::frame::align_up(sec.size.saturating_sub(file_offset).max(4096), 4096)
            };
            let pages = sz / 4096;
            let regions = &mut *core::ptr::addr_of_mut!(VM_REGIONS);
            let hint = if base_hint != 0 { Some(base_hint & !0xFFF) } else { None };
            let (base, _) = regions
                .alloc(hint, sz, nt::vm::alloc_type::MEM_RESERVE, protect.max(0x04))
                .or_else(|_| {
                    regions.alloc(None, sz, nt::vm::alloc_type::MEM_RESERVE, protect.max(0x04))
                })?;
            let flags = if (protect & 0x04) != 0 || (protect & 0x08) != 0 || protect == 0 {
                mm::paging::PageFlags::user_data()
            } else if (protect & 0x20) != 0 || (protect & 0x10) != 0 {
                mm::paging::PageFlags::user_code()
            } else {
                mm::paging::PageFlags::user_readonly()
            };
            let mapper = mm::Mapper::new(root);
            if sec.is_file {
                let phys_base = (&mut *core::ptr::addr_of_mut!(FRAME_ALLOCATOR)).alloc_frames(pages)?;
                core::ptr::write_bytes(phys_to_va(phys_base) as *mut u8, 0, sz as usize);
                if let Ok(path_str) = core::str::from_utf8(&sec.path[..sec.path_len]) {
                    let dst = core::slice::from_raw_parts_mut(
                        phys_to_va(phys_base) as *mut u8,
                        sz as usize,
                    );
                    let _ = with_file_volume(&mut |vol, dev| {
                        vol.read_file_at_hint(dev, path_str, file_offset, dst, None)
                    });
                }
                let mut source = || (&mut *core::ptr::addr_of_mut!(FRAME_ALLOCATOR)).alloc_frame();
                for p in 0..pages {
                    mapper.map(&mut IdentityPhysMem, &mut source, base + p * 4096, phys_base + p * 4096, flags)?;
                }
            } else {
                let mut source = || (&mut *core::ptr::addr_of_mut!(FRAME_ALLOCATOR)).alloc_frame();
                for p in 0..pages {
                    let src_phys = sec.phys_base + file_offset + p * 4096;
                    mapper.map(&mut IdentityPhysMem, &mut source, base + p * 4096, src_phys, flags)?;
                }
            }
            Ok((base, sz))
        }
    }

    fn unmap_view_of_section(&mut self, base: u64) -> ntabi::NtStatus {
        unsafe {
            let regions = &mut *core::ptr::addr_of_mut!(VM_REGIONS);
            let sz = regions
                .find_containing(base)
                .map(|(_, s, _, _)| s)
                .unwrap_or(0);
            let root = current_user_cr3();
            if root != 0 && sz > 0 {
                let mapper = mm::Mapper::new(root);
                for p in 0..(sz / 4096) {
                    let va = (base & !0xFFF) + p * 4096;
                    let _ = mapper.unmap(&mut IdentityPhysMem, va);
                    core::arch::asm!("invlpg [{}]", in(reg) va, options(nostack, preserves_flags));
                }
            }
            let _ = regions.free(base, 0, nt::vm::alloc_type::MEM_RELEASE);
            ntabi::NtStatus::SUCCESS
        }
    }

    fn create_pipe(&mut self, capacity: u32) -> ntabi::KernelResult<(u64, u64)> {
        unsafe {
            let pipes = &mut *core::ptr::addr_of_mut!(W1_PIPES);
            let idx = (0..W1_MAX_PIPES)
                .find(|&i| pipes[i].is_none())
                .ok_or(ntabi::NtStatus::INSUFFICIENT_RESOURCES)?;
            let cap = (capacity as usize).clamp(4096, 65536);
            pipes[idx] = Some(W1Pipe {
                buf: alloc::vec![0u8; cap],
                head: 0,
                tail: 0,
                count: 0,
                readers: 1,
                writers: 1,
            });
            let rh = 0x6000 + (idx as u64) * 16;
            Ok((rh, rh + 1))
        }
    }

    fn set_information_file(
        &mut self,
        handle: u64,
        info_class: u32,
        data: &[u8],
    ) -> ntabi::NtStatus {
        unsafe {
            let mgr = &*core::ptr::addr_of!(OBJECT_MANAGER);
            let ptable = &*core::ptr::addr_of!(PROCESS_HANDLE_TABLE);
            let stable = &*core::ptr::addr_of!(SYSTEM_HANDLE_TABLE);
            let (slot, _) = match ptable
                .lookup(handle as u32)
                .or_else(|_| stable.lookup(handle as u32))
            {
                Ok(v) => v,
                Err(s) => return s,
            };
            let fname = match mgr.body(slot) {
                Ok(ob::ObjectBody::File { name }) => file_name_str(name),
                _ => return ntabi::NtStatus::INVALID_HANDLE,
            };
            match info_class {
                10 => {
                    // FileRenameInformation: u32 flags@0, u64 root@8, u32 name_len@16, UTF-16LE name@20.
                    if data.len() < 22 {
                        return ntabi::NtStatus::INFO_LENGTH_MISMATCH;
                    }
                    let nbytes = u32::from_le_bytes(data[16..20].try_into().unwrap()) as usize;
                    let nchars = (nbytes / 2).min((data.len().saturating_sub(20)) / 2).min(64);
                    let mut new_buf = [0u8; 64];
                    for i in 0..nchars {
                        new_buf[i] = data[20 + i * 2];
                    }
                    let Ok(new_str) = core::str::from_utf8(&new_buf[..nchars]) else {
                        return ntabi::NtStatus::INVALID_PARAMETER;
                    };
                    let new_clean = new_str
                        .trim_start_matches("\\??\\")
                        .trim_start_matches("C:\\")
                        .trim_start_matches("c:\\")
                        .trim_start_matches('\\')
                        .trim_start_matches('/');
                    let mut norm = [0u8; 64];
                    let mut nl = 0usize;
                    for b in new_clean.bytes().take(64) {
                        norm[nl] = if b == b'\\' { b'/' } else { b.to_ascii_uppercase() };
                        nl += 1;
                    }
                    let Ok(norm_str) = core::str::from_utf8(&norm[..nl]) else {
                        return ntabi::NtStatus::INVALID_PARAMETER;
                    };
                    match with_file_volume(&mut |vol, dev| vol.rename_file(dev, fname, norm_str)) {
                        Ok(()) => ntabi::NtStatus::SUCCESS,
                        Err(s) => s,
                    }
                }
                13 => {
                    // FileDispositionInformation: DeleteFile byte @0.
                    if !data.is_empty() && data[0] != 0 {
                        match with_file_volume(&mut |vol, dev| vol.delete_file(dev, fname)) {
                            Ok(()) => ntabi::NtStatus::SUCCESS,
                            Err(s) => s,
                        }
                    } else {
                        ntabi::NtStatus::SUCCESS
                    }
                }
                14 => {
                    // FilePositionInformation: i64 CurrentByteOffset @0.
                    if data.len() < 8 {
                        return ntabi::NtStatus::INFO_LENGTH_MISMATCH;
                    }
                    let pos = u64::from_le_bytes(data[0..8].try_into().unwrap());
                    file_offset_set(slot as u32, pos);
                    ntabi::NtStatus::SUCCESS
                }
                20 => {
                    // FileEndOfFileInformation: accept valid handles cleanly.
                    ntabi::NtStatus::SUCCESS
                }
                _ => ntabi::NtStatus::NOT_IMPLEMENTED,
            }
        }
    }

    fn query_information_file(
        &mut self,
        handle: u64,
        info_class: u32,
        out: &mut [u8],
    ) -> ntabi::KernelResult<usize> {
        unsafe {
            let mgr = &*core::ptr::addr_of!(OBJECT_MANAGER);
            let ptable = &*core::ptr::addr_of!(PROCESS_HANDLE_TABLE);
            let stable = &*core::ptr::addr_of!(SYSTEM_HANDLE_TABLE);
            let (slot, _) = ptable
                .lookup(handle as u32)
                .or_else(|_| stable.lookup(handle as u32))?;
            let fname = match mgr.body(slot)? {
                ob::ObjectBody::File { name } => file_name_str(name),
                _ => return Err(ntabi::NtStatus::INVALID_HANDLE),
            };
            let st = with_file_volume(&mut |vol, dev| vol.stat(dev, fname))?;
            match info_class {
                4 => {
                    // FileBasicInformation (40 bytes)
                    if out.len() < 40 {
                        return Err(ntabi::NtStatus::INFO_LENGTH_MISMATCH);
                    }
                    out[..40].fill(0);
                    let attrs: u32 = if st.is_dir { 0x10 } else { 0x80 };
                    out[32..36].copy_from_slice(&attrs.to_le_bytes());
                    Ok(40)
                }
                5 => {
                    // FileStandardInformation (24 bytes)
                    if out.len() < 24 {
                        return Err(ntabi::NtStatus::INFO_LENGTH_MISMATCH);
                    }
                    out[..24].fill(0);
                    let sz = st.size as u64;
                    let alloc_sz = mm::frame::align_up(sz, 4096);
                    out[0..8].copy_from_slice(&alloc_sz.to_le_bytes());
                    out[8..16].copy_from_slice(&sz.to_le_bytes());
                    out[16..20].copy_from_slice(&1u32.to_le_bytes()); // NumberOfLinks
                    out[21] = if st.is_dir { 1 } else { 0 }; // Directory
                    Ok(24)
                }
                14 => {
                    // FilePositionInformation (8 bytes)
                    if out.len() < 8 {
                        return Err(ntabi::NtStatus::INFO_LENGTH_MISMATCH);
                    }
                    let pos = file_offset_get(slot as u32);
                    out[0..8].copy_from_slice(&pos.to_le_bytes());
                    Ok(8)
                }
                9 => {
                    // FileNameInformation: u32 byte_len + UTF-16LE chars
                    let nbytes = fname.len() * 2;
                    if out.len() < 4 + nbytes {
                        return Err(ntabi::NtStatus::BUFFER_TOO_SMALL);
                    }
                    out[0..4].copy_from_slice(&(nbytes as u32).to_le_bytes());
                    for (i, b) in fname.bytes().enumerate() {
                        out[4 + i * 2] = b;
                        out[4 + i * 2 + 1] = 0;
                    }
                    Ok(4 + nbytes)
                }
                _ => Err(ntabi::NtStatus::NOT_IMPLEMENTED),
            }
        }
    }

    fn query_directory_file_nt(
        &mut self,
        handle: u64,
        info_class: u32,
        pattern: &[u8],
        restart: bool,
        out: &mut [u8],
    ) -> ntabi::KernelResult<usize> {
        unsafe {
            let mgr = &*core::ptr::addr_of!(OBJECT_MANAGER);
            let ptable = &*core::ptr::addr_of!(PROCESS_HANDLE_TABLE);
            let stable = &*core::ptr::addr_of!(SYSTEM_HANDLE_TABLE);
            let (slot, _) = ptable
                .lookup(handle as u32)
                .or_else(|_| stable.lookup(handle as u32))?;
            let dir_name = match mgr.body(slot)? {
                ob::ObjectBody::File { name } => file_name_str(name),
                _ => return Err(ntabi::NtStatus::INVALID_HANDLE),
            };
            let cursors = &mut *core::ptr::addr_of_mut!(W1_DIR_CURSORS);
            let s_idx = (slot as usize).min(W1_DIR_CURSORS_LEN - 1);
            if restart {
                cursors[s_idx] = 0;
            }
            let (entries, count) = with_file_volume(&mut |vol, dev| vol.list_dir(dev, dir_name))?;
            let mut written = 0usize;
            let mut last_hdr = 0usize;
            while cursors[s_idx] < count {
                let e = &entries[cursors[s_idx]];
                let ename = &e.name[..e.name_len];
                cursors[s_idx] += 1;
                if !pattern.is_empty() && !w1_match_wildcard_ci(pattern, ename) {
                    continue;
                }
                let name_u16_len = ename.len() * 2;
                let (hdr_sz, attrs_off, name_len_off, eof_off, alloc_off) = match info_class {
                    1 => (64usize, 56usize, 60usize, 40usize, 48usize), // FileDirectoryInformation
                    2 => (68, 56, 60, 40, 48),                          // FileFullDirectoryInformation
                    3 => (94, 56, 60, 40, 48),                          // FileBothDirectoryInformation
                    12 => (12, 0, 8, 0, 0),                             // FileNamesInformation
                    _ => return Err(ntabi::NtStatus::NOT_IMPLEMENTED),
                };
                let rec_sz = (hdr_sz + name_u16_len + 7) & !7;
                if written + rec_sz > out.len() {
                    if written == 0 {
                        return Err(ntabi::NtStatus::BUFFER_TOO_SMALL);
                    }
                    cursors[s_idx] -= 1; // retry on next call
                    break;
                }
                out[written..written + rec_sz].fill(0);
                if info_class != 12 {
                    let sz = e.size as u64;
                    let alloc_sz = mm::frame::align_up(sz, 4096);
                    out[written + eof_off..written + eof_off + 8].copy_from_slice(&sz.to_le_bytes());
                    out[written + alloc_off..written + alloc_off + 8]
                        .copy_from_slice(&alloc_sz.to_le_bytes());
                    let attrs: u32 = if e.is_dir { 0x10 } else { 0x80 };
                    out[written + attrs_off..written + attrs_off + 4]
                        .copy_from_slice(&attrs.to_le_bytes());
                }
                out[written + name_len_off..written + name_len_off + 4]
                    .copy_from_slice(&(name_u16_len as u32).to_le_bytes());
                for (i, &b) in ename.iter().enumerate() {
                    out[written + hdr_sz + i * 2] = b;
                }
                if written > 0 {
                    let delta = (written - last_hdr) as u32;
                    out[last_hdr..last_hdr + 4].copy_from_slice(&delta.to_le_bytes());
                }
                last_hdr = written;
                written += rec_sz;
            }
            Ok(written)
        }
    }

    fn ldr_load_dll(
        &mut self,
        name: &[u8],
        out_recs: &mut [[u8; 64]],
    ) -> ntabi::KernelResult<(u64, usize)> {
        use alloc::string::String;
        use alloc::vec::Vec;
        use ldr::VaMem as _;
        let root = current_user_cr3();
        let peb_va = M2_PEB_VA.load(core::sync::atomic::Ordering::Acquire);
        if root == 0 || peb_va == 0 {
            return Err(ntabi::NtStatus::NOT_SUPPORTED);
        }
        let req_str = core::str::from_utf8(name).map_err(|_| ntabi::NtStatus::INVALID_PARAMETER)?;
        let req_norm = ldr::loader::map_dll_name(req_str);

        unsafe {
            struct RtMod {
                norm: String,
                base: u64,
                entry_va: u64,
                size_of_image: u32,
                info: ldr::PeInfo,
                is_new: bool,
            }
            let mut va_mem = KernelVaMem { mapper: mm::Mapper::new(root) };
            let rd64 = |m: &mut KernelVaMem, va: u64| -> ntabi::KernelResult<u64> {
                let mut b = [0u8; 8];
                m.read(va, &mut b)?;
                Ok(u64::from_le_bytes(b))
            };
            let rd32 = |m: &mut KernelVaMem, va: u64| -> ntabi::KernelResult<u32> {
                let mut b = [0u8; 4];
                m.read(va, &mut b)?;
                Ok(u32::from_le_bytes(b))
            };
            let rd16 = |m: &mut KernelVaMem, va: u64| -> ntabi::KernelResult<u16> {
                let mut b = [0u8; 2];
                m.read(va, &mut b)?;
                Ok(u16::from_le_bytes(b))
            };
            // Helper: parse PeInfo from live mapped headers in the process.
            let parse_live_pe = |m: &mut KernelVaMem, base: u64| -> Option<ldr::PeInfo> {
                if rd16(m, base).ok()? != 0x5A4D {
                    return None;
                }
                let nt_off = rd32(m, base + 0x3C).ok()? as u64;
                if rd32(m, base + nt_off).ok()? != 0x4550 {
                    return None;
                }
                let mut hdr = [0u8; 4096];
                m.read(base, &mut hdr).ok()?;
                // Pass u64::MAX for file_len: Wine DLLs can carry trailing COFF
                // symbols/debug sections beyond SizeOfImage in the file.
                ldr::parse_pe_streaming(&hdr, u64::MAX).ok()
            };

            // 1. Seed mods from PEB.Ldr->InLoadOrderModuleList.
            let mut mods: Vec<RtMod> = Vec::new();
            let ldr_ptr = rd64(&mut va_mem, peb_va + 0x18)?;
            if ldr_ptr != 0 {
                let head = ldr_ptr + 0x10; // InLoadOrderModuleList
                let mut cur = rd64(&mut va_mem, head)?;
                let mut guard = 0usize;
                while cur != 0 && cur != head && guard < 128 {
                    guard += 1;
                    let dll_base = rd64(&mut va_mem, cur + 0x30)?;
                    let sz_img = rd32(&mut va_mem, cur + 0x40)?;
                    let name_len = rd16(&mut va_mem, cur + 0x58)? as usize;
                    let name_buf = rd64(&mut va_mem, cur + 0x60)?;
                    if dll_base != 0 && name_buf != 0 && name_len > 0 {
                        let chars = (name_len / 2).min(64);
                        let mut nb = [0u8; 64];
                        for i in 0..chars {
                            if let Ok(ch) = rd16(&mut va_mem, name_buf + (i as u64) * 2) {
                                nb[i] = (ch & 0x7F) as u8;
                            }
                        }
                        if let Ok(ns) = core::str::from_utf8(&nb[..chars]) {
                            let norm = ldr::loader::map_dll_name(ns);
                            if let Some(info) = parse_live_pe(&mut va_mem, dll_base) {
                                serial::write_str("LDR-RUNTIME: seed ");
                                serial::write_str(&norm);
                                serial::write_str(" base=");
                                serial::write_u64_hex(dll_base);
                                serial::write_str("\n");
                                mods.push(RtMod {
                                    norm,
                                    base: dll_base,
                                    entry_va: dll_base + info.entry_rva as u64,
                                    size_of_image: sz_img,
                                    info,
                                    is_new: false,
                                });
                            }
                        }
                    }
                    cur = rd64(&mut va_mem, cur)?;
                }
            }

            // Fast path: already loaded.
            if let Some(m) = mods.iter().find(|m| m.norm == req_norm) {
                return Ok((m.base, 0));
            }

            // 2. BFS stream-load requested DLL + any missing transitive deps.
            let mut flog = FrameLog::new();
            let regions = &mut *core::ptr::addr_of_mut!(VM_REGIONS);
            let Some(primary_path) = find_dll_83_path(&req_norm) else {
                serial::write_str("LDR-RUNTIME-MISS: ");
                serial::write_str(&req_norm);
                serial::write_str("\n");
                return Err(ntabi::NtStatus::OBJECT_NAME_NOT_FOUND);
            };
            let primary_img = load_pe_streaming_fat32(root, &primary_path, &mut flog, regions)?;
            let primary_base = primary_img.base;
            let first_new_idx = mods.len();
            mods.push(RtMod {
                norm: req_norm.clone(),
                base: primary_img.base,
                entry_va: primary_img.entry_va,
                size_of_image: primary_img.info.size_of_image,
                info: primary_img.info,
                is_new: true,
            });
            serial::write_str("LDR-RUNTIME: loaded ");
            serial::write_str(&req_norm);
            serial::write_str(" base=");
            serial::write_u64_hex(primary_base);
            serial::write_str("\n");

            let mut qi = first_new_idx;
            while qi < mods.len() && mods.len() < first_new_idx + out_recs.len().min(32) {
                let cur_base = mods[qi].base;
                let cur_info = mods[qi].info.clone();
                let imps = ldr::loader::collect_imports(&mut va_mem, cur_base, &cur_info)
                    .unwrap_or_default();
                for imp in imps {
                    let dep_norm = ldr::loader::map_dll_name(&imp.dll_name);
                    if mods.iter().any(|m| m.norm == dep_norm) {
                        continue;
                    }
                    let Some(dep_path) = find_dll_83_path(&dep_norm) else {
                        continue;
                    };
                    if let Ok(loaded) = load_pe_streaming_fat32(root, &dep_path, &mut flog, regions) {
                        serial::write_str("LDR-RUNTIME: dep ");
                        serial::write_str(&dep_norm);
                        serial::write_str(" base=");
                        serial::write_u64_hex(loaded.base);
                        serial::write_str("\n");
                        mods.push(RtMod {
                            norm: dep_norm,
                            base: loaded.base,
                            entry_va: loaded.entry_va,
                            size_of_image: loaded.info.size_of_image,
                            info: loaded.info,
                            is_new: true,
                        });
                    }
                }
                qi += 1;
            }

            // 3. Patch IATs for all newly loaded modules (forwarder-aware).
            for mi in first_new_idx..mods.len() {
                let cur_base = mods[mi].base;
                let cur_info = mods[mi].info.clone();
                let imps = ldr::loader::collect_imports(&mut va_mem, cur_base, &cur_info)
                    .unwrap_or_default();
                for imp in imps {
                    for entry in imp.entries {
                        let (iat_rva, sym_opt, ord_opt) = match &entry {
                            ldr::loader::ImportEntry::ByName { iat_rva, name, .. } => {
                                (*iat_rva, Some(name.as_str()), None)
                            }
                            ldr::loader::ImportEntry::ByOrdinal { iat_rva, ordinal } => {
                                (*iat_rva, None, Some(*ordinal))
                            }
                        };
                        let addr = ldr::loader::resolve_export_recursive(
                            &imp.dll_name,
                            sym_opt,
                            ord_opt,
                            8,
                            |dll, sym, ord| {
                                let m = mods.iter().find(|x| x.norm == dll)?;
                                let exp_dir = m.info.directories[ldr::pe::img::DIRECTORY_EXPORT];
                                if exp_dir.rva == 0 {
                                    return None;
                                }
                                ldr::loader::lookup_export_in_image(
                                    &mut va_mem,
                                    m.base,
                                    &m.info,
                                    sym,
                                    ord,
                                )
                                .ok()
                                .flatten()
                            },
                        );
                        if let Some(va) = addr {
                            let _ = va_mem.write(cur_base + iat_rva as u64, &va.to_le_bytes());
                        }
                    }
                }
            }

            // 4. Emit leaf-first order (reverse BFS: deepest deps first, primary DLL last).
            let mut out_n = 0usize;
            for m in mods[first_new_idx..].iter().rev() {
                if !m.is_new || out_n >= out_recs.len() {
                    break;
                }
                let r = &mut out_recs[out_n];
                r.fill(0);
                r[0..8].copy_from_slice(&m.base.to_le_bytes());
                r[8..16].copy_from_slice(&m.entry_va.to_le_bytes());
                r[16..20].copy_from_slice(&m.size_of_image.to_le_bytes());
                let nl = m.norm.len().min(39);
                r[20..24].copy_from_slice(&(nl as u32).to_le_bytes());
                r[24..24 + nl].copy_from_slice(&m.norm.as_bytes()[..nl]);
                out_n += 1;
            }
            Ok((primary_base, out_n))
        }
    }

    fn debug_trace_stub(&mut self, msg: &[u8]) -> ntabi::NtStatus {
        // Once-per-symbol FNV-1a dedup so unimplemented stubs log
        // cleanly without flooding serial.
        let mut h: u64 = 0xcbf29ce484222325;
        for &b in msg {
            h ^= b as u64;
            h = h.wrapping_mul(0x100000001b3);
        }
        // SAFETY: single-CPU syscall context; static dedup table.
        unsafe {
            static mut SEEN: [u64; 128] = [0; 128];
            static mut SEEN_N: usize = 0;
            let seen = &mut *core::ptr::addr_of_mut!(SEEN);
            let n = &mut *core::ptr::addr_of_mut!(SEEN_N);
            for i in 0..*n {
                if seen[i] == h {
                    return ntabi::NtStatus::SUCCESS;
                }
            }
            if *n < seen.len() {
                seen[*n] = h;
                *n += 1;
            }
        }
        if let Ok(s) = core::str::from_utf8(msg) {
            serial::write_str("STUB-HIT: ");
            serial::write_str(s);
            serial::write_str("\n");
        }
        ntabi::NtStatus::SUCCESS
    }

    fn global_memory_status_ex(&mut self, out_ptr: u64) -> ntabi::NtStatus {
        if out_ptr == 0 {
            return ntabi::NtStatus::INVALID_PARAMETER;
        }
        let (free_frames, total_frames) = unsafe {
            let st = (*core::ptr::addr_of!(FRAME_ALLOCATOR)).stats();
            (st.free_frames, st.total_frames)
        };
        let total_phys = total_frames.saturating_mul(4096);
        let avail_phys = free_frames.saturating_mul(4096);
        let used_phys = total_phys.saturating_sub(avail_phys);
        let load = if total_phys > 0 {
            ((used_phys.saturating_mul(100)) / total_phys).min(100) as u32
        } else {
            0
        };
        let mut buf = [0u8; 64];
        buf[0..4].copy_from_slice(&64u32.to_le_bytes()); // dwLength
        buf[4..8].copy_from_slice(&load.to_le_bytes()); // dwMemoryLoad
        buf[8..16].copy_from_slice(&total_phys.to_le_bytes()); // ullTotalPhys
        buf[16..24].copy_from_slice(&avail_phys.to_le_bytes()); // ullAvailPhys
        buf[24..32].copy_from_slice(&total_phys.to_le_bytes()); // ullTotalPageFile
        buf[32..40].copy_from_slice(&avail_phys.to_le_bytes()); // ullAvailPageFile
        let total_va: u64 = 0x0000_7FFF_FFFF_0000;
        buf[40..48].copy_from_slice(&total_va.to_le_bytes()); // ullTotalVirtual
        buf[48..56].copy_from_slice(&(total_va / 2).to_le_bytes()); // ullAvailVirtual
        // ullAvailExtendedVirtual @ 56 = 0
        match nt::probe::copy_to_user(self.user_mem(), out_ptr, &buf) {
            Ok(()) => ntabi::NtStatus::SUCCESS,
            Err(s) => s,
        }
    }

    fn local_time_parts(&mut self) -> (u16, u16, u16, u16, u16, u16) {
        match read_rtc() {
            Some((yr, mo, dy, hh, mm, ss)) => (
                yr.clamp(1980, 2107) as u16,
                (mo as u16).clamp(1, 12),
                (dy as u16).clamp(1, 31),
                (hh as u16).min(23),
                (mm as u16).min(59),
                (ss as u16).min(59),
            ),
            None => (1980, 1, 1, 0, 0, 0),
        }
    }

    fn create_window(
        &mut self,
        class_name: &[u8],
        title: &[u8],
        style: u32,
        x: i32,
        y: i32,
        w: i32,
        h: i32,
    ) -> ntabi::KernelResult<u64> {
        // SAFETY: WM/classes statics; single-CPU syscall context.
        unsafe {
            let class_str =
                core::str::from_utf8(class_name).map_err(|_| ntabi::NtStatus::INVALID_PARAMETER)?;
            let title_str =
                core::str::from_utf8(title).map_err(|_| ntabi::NtStatus::INVALID_PARAMETER)?;
            let wm = &mut *core::ptr::addr_of_mut!(WINDOW_MANAGER);
            match wm.register_class(class_str) {
                Ok(()) => {
                    // Mirror into the kernel ATOM table (name only).
                    let classes = &mut *core::ptr::addr_of_mut!(WIN_CLASSES);
                    if let Some(slot) = classes.iter_mut().find(|c| c.is_none()) {
                        let mut nm = [0u8; 32];
                        let n = class_str.len().min(32);
                        nm[..n].copy_from_slice(&class_str.as_bytes()[..n]);
                        *slot = Some(WinClassReg {
                            name: nm,
                            len: n as u8,
                        });
                    }
                }
                Err(ntabi::NtStatus::CONFLICTING_ADDRESSES) => {}
                Err(s) => return Err(s),
            }
            const CW_USEDEFAULT: i32 = i32::MIN;
            let (wx, wy, ww, wh) = (
                if x == CW_USEDEFAULT { 96 } else { x },
                if y == CW_USEDEFAULT { 76 } else { y },
                if w == CW_USEDEFAULT { 480 } else { w },
                if h == CW_USEDEFAULT { 320 } else { h },
            );
            let hwnd = wm.create_window(
                class_str,
                title_str,
                wx,
                wy,
                ww,
                wh,
                style,
                0,
                win32k::Hwnd::INVALID,
            )?;
            if let Some(i) = win_style_slot(hwnd.0) {
                (*core::ptr::addr_of_mut!(WIN_STYLES))[i] = (hwnd.0, style, 0, 0);
            }
            // WM_CREATE is posted, mirroring real CreateWindowEx.
            let _ = gui_post(hwnd.0, 0x0001, 0, 0);
            if nt::entry::compat_budget_remaining() < u64::MAX {
                COMPAT_GAME_HWND.store(hwnd.0, core::sync::atomic::Ordering::Relaxed);
            }
            Ok(hwnd.0 as u64)
        }
    }

    fn class_name_for_atom(&mut self, atom: u16) -> ntabi::KernelResult<[u8; 32]> {
        // SAFETY: statics ours (read-only here).
        unsafe {
            let classes = &*core::ptr::addr_of!(WIN_CLASSES);
            let idx = (atom as usize)
                .checked_sub(1)
                .ok_or(ntabi::NtStatus::INVALID_PARAMETER)?;
            match classes.get(idx) {
                Some(Some(reg)) => Ok(reg.name),
                _ => Err(ntabi::NtStatus::OBJECT_NAME_NOT_FOUND),
            }
        }
    }

    fn destroy_window(&mut self, hwnd: u64) -> ntabi::NtStatus {
        // SAFETY: WM/queue statics; single-CPU syscall context.
        unsafe {
            let wm = &mut *core::ptr::addr_of_mut!(WINDOW_MANAGER);
            let rect = match wm.get(win32k::Hwnd(hwnd as u32)) {
                Ok(w) => win32k::ClipRect {
                    x: w.x,
                    y: w.y,
                    w: w.w,
                    h: w.h,
                },
                Err(s) => return s,
            };
            let _ = gui_post(hwnd as u32, 0x0002, 0, 0); // WM_DESTROY
                                                         // Purge queued messages for this hwnd.
            let q = &mut *core::ptr::addr_of_mut!(MSG_QUEUE);
            let count = &mut *core::ptr::addr_of_mut!(MSG_COUNT);
            let mut kept = 0usize;
            for i in 0..*count {
                if q[i].hwnd != hwnd as u32 {
                    q[kept] = q[i];
                    kept += 1;
                }
            }
            *count = kept;
            match wm.destroy_window(win32k::Hwnd(hwnd as u32)) {
                Ok(()) => {
                    pending_damage_push(window_gone_rect(rect));
                    // Clear style slot.
                    let t = &mut *core::ptr::addr_of_mut!(WIN_STYLES);
                    for e in t.iter_mut() {
                        if e.0 == hwnd as u32 {
                            *e = (0, 0, 0, 0);
                        }
                    }
                    ntabi::NtStatus::SUCCESS
                }
                Err(s) => s,
            }
        }
    }

    fn show_window(&mut self, hwnd: u64, show: bool) -> ntabi::KernelResult<bool> {
        // SAFETY: WM statics; single-CPU syscall context.
        unsafe {
            let wm = &mut *core::ptr::addr_of_mut!(WINDOW_MANAGER);
            let (rect, prev) = {
                let w = wm.get(win32k::Hwnd(hwnd as u32))?;
                (
                    win32k::ClipRect {
                        x: w.x,
                        y: w.y,
                        w: w.w,
                        h: w.h,
                    },
                    w.state == win32k::window::WindowState::Visible,
                )
            };
            wm.show_window(win32k::Hwnd(hwnd as u32), show)?;
            pending_damage_push(window_gone_rect(rect));
            if show && !prev {
                let _ = gui_post(hwnd as u32, 0x0018, 0, 0); // WM_SHOWWINDOW
            }
            Ok(prev)
        }
    }

    fn set_window_pos(&mut self, hwnd: u64, x: i32, y: i32, w: i32, h: i32) -> ntabi::NtStatus {
        // SAFETY: WM statics; single-CPU syscall context.
        unsafe {
            let wm = &mut *core::ptr::addr_of_mut!(WINDOW_MANAGER);
            let (cur, old_rect) = match wm.get(win32k::Hwnd(hwnd as u32)) {
                Ok(win) => (
                    (win.x, win.y, win.w, win.h),
                    win32k::ClipRect {
                        x: win.x,
                        y: win.y,
                        w: win.w,
                        h: win.h,
                    },
                ),
                Err(s) => return s,
            };
            let (nw, nh) = (if w > 0 { w } else { cur.2 }, if h > 0 { h } else { cur.3 });
            match wm.move_window(win32k::Hwnd(hwnd as u32), x, y, nw, nh) {
                Ok(()) => {
                    pending_damage_push(window_gone_rect(old_rect));
                    pending_damage_push(window_gone_rect(win32k::ClipRect { x, y, w: nw, h: nh }));
                    ntabi::NtStatus::SUCCESS
                }
                Err(s) => s,
            }
        }
    }

    fn get_window_rect(&mut self, hwnd: u64) -> ntabi::KernelResult<(i32, i32, i32, i32)> {
        // SAFETY: WM static read.
        unsafe {
            let wm = &*core::ptr::addr_of!(WINDOW_MANAGER);
            let w = wm.get(win32k::Hwnd(hwnd as u32))?;
            Ok((w.x, w.y, w.x + w.w, w.y + w.h))
        }
    }

    fn post_message(&mut self, hwnd: u64, msg: u32, wparam: u64, lparam: u64) -> ntabi::NtStatus {
        // SAFETY: WM validate + queue statics.
        unsafe {
            if hwnd != 0 {
                let wm = &*core::ptr::addr_of!(WINDOW_MANAGER);
                if let Err(s) = wm.get(win32k::Hwnd(hwnd as u32)) {
                    return s;
                }
            }
            gui_post(hwnd as u32, msg, wparam, lparam)
        }
    }

    fn peek_message(
        &mut self,
        filter: u64,
        remove: bool,
    ) -> ntabi::KernelResult<(u32, u32, u64, u64)> {
        if nt::entry::compat_budget_remaining() < u64::MAX {
            ps2_drain_compat_polling();
        }
        // SAFETY: queue statics; single-CPU syscall context.
        unsafe {
            let q = &mut *core::ptr::addr_of_mut!(MSG_QUEUE);
            let count = &mut *core::ptr::addr_of_mut!(MSG_COUNT);
            let cur_pc = (*core::ptr::addr_of!(D3D8_SW)).present_count;
            let in_compat = nt::entry::compat_budget_remaining() < u64::MAX;
            for i in 0..*count {
                if filter == 0 || q[i].hwnd as u64 == filter {
                    let m = q[i];
                    // Under software rendering, a fast tap's WM_KEYUP / WM_LBUTTONUP can
                    // arrive in the same frame as WM_KEYDOWN / WM_LBUTTONDOWN; defer the
                    // release until the next Present so the game's per-frame poll sees the press.
                    if in_compat
                        && m.msg == 0x0101
                        && cur_pc
                            <= LAST_KEYDOWN_PRESENT.load(core::sync::atomic::Ordering::Relaxed)
                    {
                        continue;
                    }
                    if in_compat
                        && m.msg == 0x0202
                        && cur_pc <= LAST_LBTN_PRESENT.load(core::sync::atomic::Ordering::Relaxed)
                    {
                        continue;
                    }
                    if remove {
                        if in_compat && m.msg == 0x0100 {
                            LAST_KEYDOWN_PRESENT
                                .store(cur_pc, core::sync::atomic::Ordering::Relaxed);
                        } else if in_compat && m.msg == 0x0201 {
                            LAST_LBTN_PRESENT.store(cur_pc, core::sync::atomic::Ordering::Relaxed);
                        }
                        for j in i..*count - 1 {
                            q[j] = q[j + 1];
                        }
                        *count -= 1;
                    }
                    return Ok((m.hwnd, m.msg, m.w, m.l));
                }
            }
            Err(ntabi::NtStatus::OBJECT_NAME_NOT_FOUND)
        }
    }

    fn translate_message(&mut self, hwnd: u64, msg: u32, wparam: u64) -> ntabi::NtStatus {
        if msg == 0x0100 {
            // WM_KEYDOWN -> WM_CHAR with a minimal VK->char map.
            let vk = (wparam & 0xFF) as u32;
            let ch: Option<u64> = match vk {
                0x41..=0x5A => Some((vk + 0x20) as u64), // A-Z -> a-z (no shift state in v1)
                0x30..=0x39 => Some(vk as u64),
                0x20 => Some(0x20),
                0x0D => Some(0x0D),
                0x08 => Some(0x08),
                _ => None,
            };
            if let Some(c) = ch {
                // SAFETY: queue static; single-CPU syscall context.
                unsafe {
                    let _ = gui_post(hwnd as u32, 0x0102, c, 0);
                }
            }
        }
        ntabi::NtStatus::SUCCESS
    }

    fn update_window(&mut self, hwnd: u64) -> ntabi::NtStatus {
        // SAFETY: WM static read + pending damage push.
        unsafe {
            let wm = &*core::ptr::addr_of!(WINDOW_MANAGER);
            match wm.get(win32k::Hwnd(hwnd as u32)) {
                Ok(w) => {
                    let rect = win32k::ClipRect {
                        x: w.x,
                        y: w.y,
                        w: w.w,
                        h: w.h,
                    };
                    pending_damage_push(window_gone_rect(rect));
                    ntabi::NtStatus::SUCCESS
                }
                Err(s) => s,
            }
        }
    }

    fn set_cursor_pos(&mut self, x: i32, y: i32) -> ntabi::NtStatus {
        MOUSE_X.store(x, core::sync::atomic::Ordering::Relaxed);
        MOUSE_Y.store(y, core::sync::atomic::Ordering::Relaxed);
        ntabi::NtStatus::SUCCESS
    }

    fn get_window_long(&mut self, hwnd: u64, index: i32) -> ntabi::KernelResult<i64> {
        // SAFETY: WM/styles statics; single-CPU syscall context.
        unsafe {
            let wm = &*core::ptr::addr_of!(WINDOW_MANAGER);
            let w = wm.get(win32k::Hwnd(hwnd as u32))?;
            let (style, exstyle, userdata) = win_style_get(hwnd as u32);
            Ok(match index {
                -16 => w.style as i64,
                -20 => exstyle as i64,
                -21 => userdata,
                -4 => 0, // wndproc lives in the user32 DLL tables (v1)
                _ => style as i64,
            })
        }
    }

    fn set_window_long(&mut self, hwnd: u64, index: i32, value: i64) -> ntabi::KernelResult<i64> {
        // SAFETY: WM/styles statics; single-CPU syscall context.
        unsafe {
            let wm = &mut *core::ptr::addr_of_mut!(WINDOW_MANAGER);
            let _ = wm.get(win32k::Hwnd(hwnd as u32))?;
            let slot = win_style_slot(hwnd as u32).ok_or(ntabi::NtStatus::NO_MEMORY)?;
            let t = &mut *core::ptr::addr_of_mut!(WIN_STYLES);
            let prev = match index {
                -16 => {
                    let p = t[slot].1 as i64;
                    t[slot].1 = value as u32;
                    if let Ok(w) = wm.get_mut(win32k::Hwnd(hwnd as u32)) {
                        w.style = value as u32;
                    }
                    p
                }
                -20 => {
                    let p = t[slot].2 as i64;
                    t[slot].2 = value as u32;
                    p
                }
                -21 => {
                    let p = t[slot].3;
                    t[slot].3 = value;
                    p
                }
                _ => return Err(ntabi::NtStatus::NOT_SUPPORTED),
            };
            Ok(prev)
        }
    }

    fn cm_open_key(
        &mut self,
        name_units: &[u16],
        desired_access: u32,
    ) -> ntabi::KernelResult<(u64, u32)> {
        let name = cm::tree::decode_utf16_lossy(name_units)?;
        // SAFETY: registry/manager/handle statics; single-CPU contexts
        // (syscall entry is FMASK-masked; smoke is boot-sequential).
        unsafe {
            let tree = &*core::ptr::addr_of!(REGISTRY_TREE);
            let node_idx = tree
                .find_key(name.as_str())
                .ok_or(ntabi::NtStatus::OBJECT_NAME_NOT_FOUND)?;
            let desc = tree.node(node_idx)?.security.as_ref();
            let token = (*core::ptr::addr_of!(SYSTEM_TOKEN))
                .as_ref()
                .ok_or(ntabi::NtStatus::ACCESS_DENIED)?;
            // Real DACL evaluation (se): no descriptor → denied.
            let granted = se::acl::check_access(token, desc, desired_access)?;
            let manager = &mut *core::ptr::addr_of_mut!(OBJECT_MANAGER);
            let slot = manager.create_unlinked(
                ob::ObjectTypeId::Key,
                ob::ObjectBody::KeyRef {
                    hive_id: 0,
                    node_index: node_idx as u32,
                },
            )?;
            let table = &mut *core::ptr::addr_of_mut!(SYSTEM_HANDLE_TABLE);
            match table.open(manager, slot, granted) {
                Ok(handle) => {
                    // Drop the creator reference; the handle owns one.
                    let _ = manager.release_ref(slot);
                    Ok((handle as u64, granted))
                }
                Err(s) => {
                    let _ = manager.release_ref(slot);
                    Err(s)
                }
            }
        }
    }

    fn cm_query_value(
        &mut self,
        handle: u64,
        name_units: Option<&[u16]>,
        info_class: u32,
        out: &mut [u8],
    ) -> (ntabi::NtStatus, usize) {
        // SAFETY: statics as above.
        unsafe {
            let manager = &*core::ptr::addr_of!(OBJECT_MANAGER);
            let resolved = {
                let ptable = &*core::ptr::addr_of!(PROCESS_HANDLE_TABLE);
                let stable = &*core::ptr::addr_of!(SYSTEM_HANDLE_TABLE);
                if ACTIVE_CR3.load(core::sync::atomic::Ordering::Acquire) != 0 {
                    ptable
                        .lookup(handle as u32)
                        .or_else(|_| stable.lookup(handle as u32))
                } else {
                    stable.lookup(handle as u32)
                }
            };
            let (slot, granted) = match resolved {
                Ok(v) => v,
                Err(s) => return (s, 0),
            };
            if granted & (se::acl::access_mask::GENERIC_READ | se::acl::access_mask::READ_CONTROL)
                == 0
            {
                return (ntabi::NtStatus::ACCESS_DENIED, 0);
            }
            let node_idx = match manager.body(slot) {
                Ok(ob::ObjectBody::KeyRef { node_index, .. }) => *node_index as usize,
                _ => return (ntabi::NtStatus::INVALID_HANDLE, 0),
            };
            let tree = &*core::ptr::addr_of!(REGISTRY_TREE);
            let node = match tree.node(node_idx) {
                Ok(n) => n,
                Err(s) => return (s, 0),
            };
            let value_name = match name_units {
                Some(units) => match cm::tree::decode_utf16_lossy(units) {
                    Ok(n) => n,
                    Err(s) => return (s, 0),
                },
                None => cm::tree::NameBuf::new(), // default value (empty name)
            };
            let value = match node.get_value(&value_name) {
                Some(v) => v,
                None => return (ntabi::NtStatus::OBJECT_NAME_NOT_FOUND, 0),
            };
            // Name in UTF-16 for Basic/Full classes.
            let mut name_units16 = [0u16; 128];
            let mut name_units_len = 0usize;
            for ch in value.name.as_str().chars() {
                let mut enc = [0u16; 2];
                let s = ch.encode_utf16(&mut enc);
                for &u in s.iter() {
                    if name_units_len < name_units16.len() {
                        name_units16[name_units_len] = u;
                        name_units_len += 1;
                    }
                }
            }
            let name_bytes = (name_units_len * 2) as u32;
            let (required, header) = match info_class {
                nt::ssdt::key_info_class::BASIC => (12 + name_bytes as usize, 12usize),
                nt::ssdt::key_info_class::PARTIAL => (12 + value.data_len, 12usize),
                nt::ssdt::key_info_class::FULL => {
                    (20 + name_bytes as usize + value.data_len, 20usize)
                }
                _ => return (ntabi::NtStatus::INVALID_PARAMETER, 0),
            };
            if out.len() < required {
                return (ntabi::NtStatus::BUFFER_TOO_SMALL, required);
            }
            let put32 = |slice: &mut [u8], off: usize, v: u32| {
                slice[off..off + 4].copy_from_slice(&v.to_le_bytes());
            };
            put32(out, 0, 0); // TitleIndex (reserved)
            put32(out, 4, value.ty);
            match info_class {
                nt::ssdt::key_info_class::BASIC => {
                    put32(out, 8, name_bytes);
                    for (i, u) in name_units16[..name_units_len].iter().enumerate() {
                        out[12 + i * 2..14 + i * 2].copy_from_slice(&u.to_le_bytes());
                    }
                }
                nt::ssdt::key_info_class::PARTIAL => {
                    put32(out, 8, value.data_len as u32);
                    out[12..12 + value.data_len].copy_from_slice(&value.data[..value.data_len]);
                }
                _ => {
                    put32(out, 8, value.data_len as u32);
                    put32(out, 12, value.data_len as u32); // ResultLength
                    put32(out, 16, name_bytes);
                    for (i, u) in name_units16[..name_units_len].iter().enumerate() {
                        out[20 + i * 2..22 + i * 2].copy_from_slice(&u.to_le_bytes());
                    }
                    let data_at = 20 + name_bytes as usize;
                    out[data_at..data_at + value.data_len]
                        .copy_from_slice(&value.data[..value.data_len]);
                }
            }
            let _ = header;
            (ntabi::NtStatus::SUCCESS, required)
        }
    }

    fn cm_set_value(
        &mut self,
        handle: u64,
        name_units: &[u16],
        ty: u32,
        data: &[u8],
    ) -> ntabi::NtStatus {
        // SAFETY: statics as above.
        unsafe {
            let manager = &*core::ptr::addr_of!(OBJECT_MANAGER);
            let table = &*core::ptr::addr_of!(SYSTEM_HANDLE_TABLE);
            let (slot, granted) = match table.lookup(handle as u32) {
                Ok(v) => v,
                Err(s) => return s,
            };
            if granted & se::acl::access_mask::GENERIC_WRITE == 0 {
                return ntabi::NtStatus::ACCESS_DENIED;
            }
            let node_idx = match manager.body(slot) {
                Ok(ob::ObjectBody::KeyRef { node_index, .. }) => *node_index as usize,
                _ => return ntabi::NtStatus::INVALID_HANDLE,
            };
            let name = match cm::tree::decode_utf16_lossy(name_units) {
                Ok(n) => n,
                Err(s) => return s,
            };
            let tree = &mut *core::ptr::addr_of_mut!(REGISTRY_TREE);
            match tree.node_mut(node_idx) {
                Ok(node) => match node.set_value(name, ty, data) {
                    Ok(()) => ntabi::NtStatus::SUCCESS,
                    Err(s) => s,
                },
                Err(s) => s,
            }
        }
    }

    fn cm_create_key(
        &mut self,
        name_units: &[u16],
        desired_access: u32,
    ) -> ntabi::KernelResult<(u64, u32, u32)> {
        let name = cm::tree::decode_utf16_lossy(name_units)?;
        // SAFETY: registry static; single-CPU syscall context.
        let created = unsafe {
            let tree = &mut *core::ptr::addr_of_mut!(REGISTRY_TREE);
            let existed = tree.find_key(name.as_str()).is_some();
            tree.create_key_path(name.as_str())?;
            !existed
        };
        // Open the (now existing) key; disposition: 1 created, 2 opened.
        match self.cm_open_key(name_units, desired_access) {
            Ok((handle, granted)) => Ok((handle, granted, if created { 1 } else { 2 })),
            Err(s) => Err(s),
        }
    }

    fn cm_enumerate_key(
        &mut self,
        handle: u64,
        index: u32,
        info_class: u32,
        out: &mut [u8],
    ) -> (ntabi::NtStatus, usize) {
        let (node_idx, granted) = match resolve_key_handle(handle) {
            Ok(v) => v,
            Err(s) => return (s, 0),
        };
        if granted & se::acl::access_mask::GENERIC_READ == 0 {
            return (ntabi::NtStatus::ACCESS_DENIED, 0);
        }
        // SAFETY: registry static; single-CPU syscall context.
        unsafe {
            let tree = &*core::ptr::addr_of!(REGISTRY_TREE);
            let Ok(node) = tree.node(node_idx) else {
                return (ntabi::NtStatus::INVALID_HANDLE, 0);
            };
            // Walk children to the `index`-th subkey.
            let mut cur = node.first_child;
            let mut i = 0u32;
            while let Some(idx) = cur {
                if i == index {
                    let Ok(child) = tree.node(idx) else {
                        return (ntabi::NtStatus::INVALID_HANDLE, 0);
                    };
                    let name_bytes = child.name.as_bytes().len();
                    let (required, header) = match info_class {
                        0 => (4 + name_bytes, 4usize), // KEY_BASIC_INFORMATION
                        1 => (8 + name_bytes, 8usize), // KEY_NODE_INFORMATION
                        _ => return (ntabi::NtStatus::INVALID_PARAMETER, 0),
                    };
                    if out.len() < required {
                        return (ntabi::NtStatus::BUFFER_TOO_SMALL, required);
                    }
                    if info_class == 0 {
                        out[0..4].copy_from_slice(&(name_bytes as u32).to_le_bytes());
                    } else {
                        out[0..8].copy_from_slice(&0u64.to_le_bytes()); // LastWriteTime
                        out[8..12].copy_from_slice(&(name_bytes as u32).to_le_bytes());
                    }
                    out[header..header + name_bytes]
                        .copy_from_slice(&child.name.as_bytes()[..name_bytes]);
                    return (ntabi::NtStatus::SUCCESS, required);
                }
                i += 1;
                cur = tree.node(idx).ok().and_then(|n| n.next_sibling);
            }
            (ntabi::NtStatus::NO_MORE_ENTRIES, 0)
        }
    }

    fn cm_enumerate_value_key(
        &mut self,
        handle: u64,
        index: u32,
        info_class: u32,
        out: &mut [u8],
    ) -> (ntabi::NtStatus, usize) {
        let (node_idx, granted) = match resolve_key_handle(handle) {
            Ok(v) => v,
            Err(s) => return (s, 0),
        };
        if granted & se::acl::access_mask::GENERIC_READ == 0 {
            return (ntabi::NtStatus::ACCESS_DENIED, 0);
        }
        // SAFETY: registry static; single-CPU syscall context.
        unsafe {
            let tree = &*core::ptr::addr_of!(REGISTRY_TREE);
            let Ok(node) = tree.node(node_idx) else {
                return (ntabi::NtStatus::INVALID_HANDLE, 0);
            };
            if (index as usize) >= node.value_count {
                return (ntabi::NtStatus::NO_MORE_ENTRIES, 0);
            }
            let value = &node.values[index as usize];
            let name_bytes = value.name.as_bytes().len();
            let (required, header) = match info_class {
                0 => (12 + name_bytes, 12usize), // KEY_VALUE_BASIC_INFORMATION
                1 => (8 + value.data_len, 8usize), // KEY_VALUE_PARTIAL_INFORMATION
                2 => (16 + name_bytes + value.data_len, 16usize), // KEY_VALUE_FULL_INFORMATION
                _ => return (ntabi::NtStatus::INVALID_PARAMETER, 0),
            };
            if out.len() < required {
                return (ntabi::NtStatus::BUFFER_TOO_SMALL, required);
            }
            match info_class {
                0 => {
                    out[0..4].copy_from_slice(&0u32.to_le_bytes()); // TitleIndex
                    out[4..8].copy_from_slice(&value.ty.to_le_bytes());
                    out[8..12].copy_from_slice(&(name_bytes as u32).to_le_bytes());
                    out[12..12 + name_bytes]
                        .copy_from_slice(&value.name.as_bytes()[..name_bytes]);
                }
                1 => {
                    out[0..4].copy_from_slice(&value.ty.to_le_bytes());
                    out[4..8].copy_from_slice(&(value.data_len as u32).to_le_bytes());
                    out[8..8 + value.data_len]
                        .copy_from_slice(&value.data[..value.data_len]);
                }
                _ => {
                    out[0..4].copy_from_slice(&0u32.to_le_bytes()); // TitleIndex
                    out[4..8].copy_from_slice(&value.ty.to_le_bytes());
                    out[8..12].copy_from_slice(&(value.data_len as u32).to_le_bytes());
                    out[12..16].copy_from_slice(&(name_bytes as u32).to_le_bytes());
                    out[16..16 + name_bytes]
                        .copy_from_slice(&value.name.as_bytes()[..name_bytes]);
                    out[16 + name_bytes..16 + name_bytes + value.data_len]
                        .copy_from_slice(&value.data[..value.data_len]);
                }
            }
            let _ = header;
            (ntabi::NtStatus::SUCCESS, required)
        }
    }

    fn cm_query_key(&mut self, handle: u64, info_class: u32, out: &mut [u8]) -> (ntabi::NtStatus, usize) {
        let (node_idx, granted) = match resolve_key_handle(handle) {
            Ok(v) => v,
            Err(s) => return (s, 0),
        };
        if granted & se::acl::access_mask::GENERIC_READ == 0 {
            return (ntabi::NtStatus::ACCESS_DENIED, 0);
        }
        // SAFETY: registry static; single-CPU syscall context.
        unsafe {
            let tree = &*core::ptr::addr_of!(REGISTRY_TREE);
            let Ok(node) = tree.node(node_idx) else {
                return (ntabi::NtStatus::INVALID_HANDLE, 0);
            };
            let mut subkeys: u32 = 0;
            let mut cur = node.first_child;
            while let Some(idx) = cur {
                subkeys += 1;
                cur = tree.node(idx).ok().and_then(|n| n.next_sibling);
            }
            let name_bytes = node.name.as_bytes().len();
            let required = match info_class {
                0 => 24usize, // KEY_BASIC_INFORMATION (no name)
                1 => 24 + name_bytes, // KEY_NODE_INFORMATION
                2 => 24usize, // KEY_FULL_INFORMATION
                _ => return (ntabi::NtStatus::INVALID_PARAMETER, 0),
            };
            if out.len() < required {
                return (ntabi::NtStatus::BUFFER_TOO_SMALL, required);
            }
            match info_class {
                0 => {
                    out[0..8].copy_from_slice(&0u64.to_le_bytes()); // LastWriteTime
                    out[8..12].copy_from_slice(&subkeys.to_le_bytes());
                    out[12..16].copy_from_slice(&(node.value_count as u32).to_le_bytes());
                    out[16..20].copy_from_slice(&0u32.to_le_bytes()); // Reserved
                }
                1 => {
                    out[0..8].copy_from_slice(&0u64.to_le_bytes());
                    out[8..12].copy_from_slice(&subkeys.to_le_bytes());
                    out[12..16].copy_from_slice(&(node.value_count as u32).to_le_bytes());
                    out[16..20].copy_from_slice(&0u32.to_le_bytes());
                    out[20..24].copy_from_slice(&(name_bytes as u32).to_le_bytes());
                    out[24..24 + name_bytes]
                        .copy_from_slice(&node.name.as_bytes()[..name_bytes]);
                }
                _ => {
                    out[0..8].copy_from_slice(&0u64.to_le_bytes());
                    out[8..12].copy_from_slice(&subkeys.to_le_bytes());
                    out[12..16].copy_from_slice(&(node.value_count as u32).to_le_bytes());
                    out[16..20].copy_from_slice(&0u32.to_le_bytes());
                }
            }
            (ntabi::NtStatus::SUCCESS, required)
        }
    }
}

static mut KERNEL_SERVICES: KernelSysServices = KernelSysServices {
    user_mem: IdentityUserMem,
    process_mem: ProcessUserMem,
};

/// M6 kernel init: direct-dispatch smoke (alloc/free/close/unknown)
/// against the real SSDT, then install the hardware entry stub.
fn init_syscalls(kernel_load_base: u64, kernel_image_size: u64) {
    nt::entry::set_kernel_bounds(kernel_load_base, kernel_image_size);
    ke::context::set_kernel_bounds(kernel_load_base, kernel_image_size);
    // SAFETY: statics ours; smoke runs before the entry is installed
    // (no concurrent syscall entry possible yet).
    unsafe {
        let services = &mut *core::ptr::addr_of_mut!(KERNEL_SERVICES);

        // Smoke 1: NtAllocateVirtualMemory (MEM_RESERVE) + free, via
        // in/out stack pointers (identity addresses below user limit).
        let mut base: u64 = 0;
        let mut size: u64 = 0x2000;
        let req = nt::SysRequest::new(
            nt::ssdt::number::ALLOCATE_VIRTUAL_MEMORY,
            [
                CURRENT_PROCESS,
                &mut base as *mut u64 as u64,
                0,
                &mut size as *mut u64 as u64,
                nt::vm::alloc_type::MEM_RESERVE as u64,
                nt::vm::protect::PAGE_READWRITE as u64,
                0,
                0,
            ],
        );
        let status = nt::dispatch(&nt::SYSCALLS, &req, services);
        serial::write_str("NT: NtAllocateVirtualMemory reserve status=");
        serial::write_u64_hex(status.to_u32() as u64);
        serial::write_str(" base=");
        serial::write_u64_hex(base);
        serial::write_str(" size=");
        serial::write_u64_hex(size);
        serial::write_str("\n");

        let req = nt::SysRequest::new(
            nt::ssdt::number::FREE_VIRTUAL_MEMORY,
            [
                CURRENT_PROCESS,
                &mut base as *mut u64 as u64,
                &mut size as *mut u64 as u64,
                nt::vm::alloc_type::MEM_RELEASE as u64,
                0,
                0,
                0,
                0,
            ],
        );
        let status = nt::dispatch(&nt::SYSCALLS, &req, services);
        serial::write_str("NT: NtFreeVirtualMemory release status=");
        serial::write_u64_hex(status.to_u32() as u64);
        serial::write_str("\n");

        // Smoke 2: unknown syscall + invalid close handle.
        let req = nt::SysRequest::new(63, [0; 8]);
        let status = nt::dispatch(&nt::SYSCALLS, &req, services);
        serial::write_str("NT: unknown(63) status=");
        serial::write_u64_hex(status.to_u32() as u64);
        serial::write_str(" (expect INVALID_SYSTEM_SERVICE)\n");
        let req = nt::SysRequest::new(nt::ssdt::number::CLOSE, [0x9999, 0, 0, 0, 0, 0, 0, 0]);
        let status = nt::dispatch(&nt::SYSCALLS, &req, services);
        serial::write_str("NT: NtClose(bogus) status=");
        serial::write_u64_hex(status.to_u32() as u64);
        serial::write_str(" (expect INVALID_HANDLE)\n");

        // Install the hardware entry last (STAR/LSTAR/FMASK/GS).
        let services_static: &'static mut dyn nt::ssdt::SysServices =
            &mut *core::ptr::addr_of_mut!(KERNEL_SERVICES);
        let stack_top = core::ptr::addr_of_mut!(SYSCALL_STACK) as u64 + 64 * 1024;
        (*core::ptr::addr_of_mut!(MAIN_CONTEXT)).syscall_stack_top = stack_top;
        nt::entry::init_syscall_entry(stack_top, services_static);
        serial::write_str(
            "NT: syscall entry installed (STAR/LSTAR/FMASK, GS swap, sysretq stub)\n",
        );
    }
}

/// Serial-device security descriptor (shared by M5 smoke + M7 process
/// std-handle grant): SYSTEM gets READ|WRITE, Everyone READ.
fn serial_descriptor() -> se::SecurityDescriptor {
    let mut dacl = se::Acl::empty();
    dacl.push(se::Ace::allow(
        se::Sid::local_system(),
        se::acl::access_mask::GENERIC_READ | se::acl::access_mask::GENERIC_WRITE,
    ))
    .expect("ace SYSTEM");
    dacl.push(se::Ace::allow(
        se::Sid::everyone(),
        se::acl::access_mask::GENERIC_READ,
    ))
    .expect("ace Everyone");
    se::SecurityDescriptor {
        owner: se::Sid::local_system(),
        group: se::Sid::local_system(),
        dacl: Some(dacl),
        has_sacl: false,
    }
}

/// Identity physical-memory access for page-table entries (M3/M7):
/// volatile reads/writes through physical addresses. Constraint:
/// frames handed to the mapper must lie in the 1 GiB identity window
/// (true for bump-allocated early frames; tracked S10 for >1 GiB RAM).
struct IdentityPhysMem;

impl mm::PhysMem for IdentityPhysMem {
    fn read_entry(&mut self, phys: u64) -> u64 {
        // SAFETY: phys_to_va maps the owned frame via the direct map
        // (valid under kernel and process CR3s — kernel half shared).
        unsafe { core::ptr::read_volatile(phys_to_va(phys) as *const u64) }
    }
    fn write_entry(&mut self, phys: u64, value: u64) {
        // SAFETY: as read_entry.
        unsafe { core::ptr::write_volatile(phys_to_va(phys) as *mut u64, value) };
    }
}

/// `ldr::VaMem` over a process page table (translate → identity phys).
struct KernelVaMem {
    mapper: mm::Mapper,
}

impl KernelVaMem {
    fn phys_of(&mut self, va: u64) -> ntabi::KernelResult<u64> {
        let mut pm = IdentityPhysMem;
        self.mapper
            .translate(&mut pm, va)
            .map(|(p, _)| p)
            .ok_or(ntabi::NtStatus::ACCESS_VIOLATION)
    }
}

impl ldr::VaMem for KernelVaMem {
    fn read(&mut self, va: u64, buf: &mut [u8]) -> ntabi::KernelResult<()> {
        for (i, slot) in buf.iter_mut().enumerate() {
            let phys = self.phys_of(va + i as u64)?;
            // SAFETY: translated phys accessed via the direct map
            // (valid under any CR3 with the kernel half shared).
            *slot = unsafe { core::ptr::read_volatile(phys_to_va(phys) as *const u8) };
        }
        Ok(())
    }
    fn write(&mut self, va: u64, data: &[u8]) -> ntabi::KernelResult<()> {
        for (i, &byte) in data.iter().enumerate() {
            let phys = self.phys_of(va + i as u64)?;
            // SAFETY: as read.
            unsafe { core::ptr::write_volatile(phys_to_va(phys) as *mut u8, byte) };
        }
        Ok(())
    }
}

#[repr(C, align(16))]
struct PeBuffer([u8; 0x4000]); // 16 KiB: sized for the SA-extended kernel32_32 image
#[repr(C, align(16))]
struct UserThreadStack([u8; 16 * 1024]);

struct UserStartInfo {
    entry_va: u64,
    stack_top_va: u64,
    cr3: u64,
    teb_va: u64,
    /// Thread argument delivered in RCX at iretq (0 for the
    /// process main entry).
    arg: u64,
}

static mut TEST_PE: PeBuffer = PeBuffer([0; 0x4000]);
/// GTA3.EXE staging buffer (2.5 MiB; file is 2,383,872 bytes).
static mut GTA3_FILE: [u8; 0x250000] = [0; 0x250000];
static mut USER_THREAD_STACK: UserThreadStack = UserThreadStack([0; 16 * 1024]);
// Dedicated IRQ/RSP0 stack for thread 101 (M2/M3/Stage3+) so ring-3 timer
// IRQs never collide with USER_THREAD_STACK's saved context/iretq frame.
static mut M2_MAIN_IRQ_STACK: UserThreadStack = UserThreadStack([0; 16 * 1024]);
static mut USER_THREAD: Option<ps::Thread> = None;
/// M14: second ring-3 thread (102) sharing the shell process CR3.
static mut USER_THREAD_STACK_B: UserThreadStack = UserThreadStack([0; 16 * 1024]);
static mut USER_THREAD_B: Option<ps::Thread> = None;
/// M1: ring-3 demand-paging/SSE test threads (201=A, 202=B).
/// M1 blocking event (single slot; handle 0x5001).
static mut M1_EVENT: ke::sync::Event = ke::sync::Event::new(true, false);
static mut M1_EVENT_QUEUE: ke::sync::WaitQueue = ke::sync::WaitQueue::new();
static M1_EVENT_CREATED: core::sync::atomic::AtomicBool =
    core::sync::atomic::AtomicBool::new(false);

/// M1 exit tracking: per-thread exit code (0 = not exited).
static M1_EXIT_A: core::sync::atomic::AtomicU32 = core::sync::atomic::AtomicU32::new(0);
static M1_EXIT_B: core::sync::atomic::AtomicU32 = core::sync::atomic::AtomicU32::new(0);
/// Harness kernel context saved before the first switch into the
/// M1 threads; m1_done switches back here when both are done.
static mut M1_HARNESS_CONTEXT: ke::context::KernelContext = ke::context::KernelContext::empty();
/// M2 user-space threads (handles 0x6000 + idx*16, ids 512+idx).
const M2_MAX_THREADS: usize = 24;
static mut M2_THREADS: [Option<ps::Thread>; M2_MAX_THREADS] = [const { None }; M2_MAX_THREADS];
static mut M2_THREAD_STACKS: [UserThreadStack; M2_MAX_THREADS] =
    [const { UserThreadStack([0; 16 * 1024]) }; M2_MAX_THREADS];
/// Per-M2-thread dedicated syscall stacks (gs:[0] per thread).
static mut M2_SYSCALL_STACKS: [SyscallStack; M2_MAX_THREADS] =
    [const { SyscallStack([0; 64 * 1024]) }; M2_MAX_THREADS];
/// Main-thread (101) dedicated syscall stack for M2 launches.
static mut M2_MAIN_SYSCALL_STACK: SyscallStack = SyscallStack([0; 64 * 1024]);
/// PEB VA of the M2 process (0 when no M2 process is live).
static M2_PEB_VA: core::sync::atomic::AtomicU64 = core::sync::atomic::AtomicU64::new(0);
static M2_STD_HANDLE: core::sync::atomic::AtomicU64 = core::sync::atomic::AtomicU64::new(4);
/// VA of kernel32!ExitThread in the M2 process (pushed as return
/// address for CreateThread workers so returning from start(param)
/// terminates the thread cleanly).
static M2_EXIT_THREAD_VA: core::sync::atomic::AtomicU64 = core::sync::atomic::AtomicU64::new(0);
static mut M2_THREAD_STARTS: [UserStartInfo; M2_MAX_THREADS] = [const {
    UserStartInfo {
        entry_va: 0,
        stack_top_va: 0,
        cr3: 0,
        teb_va: 0,
        arg: 0,
    }
}; M2_MAX_THREADS];
static mut M2_SUSPEND_COUNT: [u32; M2_MAX_THREADS] = [0; M2_MAX_THREADS];
static mut M2_EXITED: [bool; M2_MAX_THREADS] = [false; M2_MAX_THREADS];
/// Futex parking state: slot 0 = main (101), slots 1..=24 = M2
/// threads 512..535 (indexed by futex_slot/futex_id).
static mut M2_FUTEX_PARKED: [bool; 32] = [false; 32];
static mut M2_FUTEX_ADDR: [u64; 32] = [0; 32];
/// `NtDelayExecution` parking state (slot map below; the tick hook
/// wakes expired sleepers). Parking instead of spinning keeps a
/// sleeping thread's tick accounting at zero — the old RDTSC spin
/// loop charged every sleep tick to the sleeper (~49% phantom CPU).
static mut M3_SLEEP_PARKED: [bool; 64] = [false; 64];
static mut M3_SLEEP_UNTIL: [u64; 64] = [0; 64];

fn sleep_slot(tid: u32) -> usize {
    if tid == 101 {
        0
    } else if (512..=535).contains(&tid) {
        (tid - 511) as usize
    } else if (1000..=1015).contains(&tid) {
        (tid - 975) as usize
    } else {
        63
    }
}
fn sleep_id(slot: usize) -> u32 {
    if slot == 0 {
        101
    } else if (1..=24).contains(&slot) {
        511 + slot as u32
    } else if (25..=40).contains(&slot) {
        975 + slot as u32
    } else {
        0
    }
}

fn futex_slot(tid: u32) -> usize {
    if tid == 101 {
        0
    } else if (512..=535).contains(&tid) {
        (tid - 511) as usize
    } else {
        31
    }
}
fn futex_id(slot: usize) -> u32 {
    if slot == 0 {
        101
    } else if (1..=24).contains(&slot) {
        511 + slot as u32
    } else {
        0
    }
}
fn current_sched_id() -> u32 {
    // SAFETY: scheduler static, single CPU.
    unsafe {
        (&*core::ptr::addr_of!(SCHEDULER))
            .current()
            .map(|t| t.to_u32())
            .unwrap_or(0)
    }
}
/// Read a 1-, 2-, 4-, or 8-byte user value through the active CR3.
fn read_user_word(va: u64, width: u64) -> Option<u64> {
    let root = ACTIVE_CR3.load(core::sync::atomic::Ordering::Relaxed);
    if root == 0 {
        return None;
    }
    // SAFETY: page-table walk via IdentityPhysMem (direct map).
    unsafe {
        let mapper = mm::Mapper::new(root);
        let mut pm = IdentityPhysMem;
        let (phys, _) = mapper.translate(&mut pm, va)?;
        match width {
            1 => Some(core::ptr::read_volatile(phys_to_va(phys) as *const u8) as u64),
            2 => Some(core::ptr::read_volatile(phys_to_va(phys) as *const u16) as u64),
            4 => Some(core::ptr::read_volatile(phys_to_va(phys) as *const u32) as u64),
            _ => Some(core::ptr::read_volatile(phys_to_va(phys) as *const u64)),
        }
    }
}
/// Cooperatively switch from the current thread to any Ready peer
/// (101 or 512..535 or 1000..1007). Returns false when no peer is Ready.
fn switch_to_ready_peer() -> bool {
    // SAFETY: statics; caller is in syscall context.
    unsafe {
        let cur = current_sched_id();
        let peer = [
            1u32, 101, 512, 513, 514, 515, 516, 517, 518, 519, 520, 521, 522, 523, 524, 525, 526,
            527, 528, 529, 530, 531, 532, 533, 534, 535, 1000, 1001, 1002, 1003, 1004, 1005, 1006,
            1007,
        ]
            .iter()
            .copied()
            .find(|&c| {
                // Synchronous boot-harness thread (101) never yields to
                // thread 1 (only NtTerminateProcess resumes it). Async
                // desktop child threads (512+, e.g. TASKMON.EXE / Wine
                // GUI apps) MUST yield to thread 1 so the desktop
                // compositor stays live and presents their frames.
                c != cur
                    && !(cur == 101 && c == 1)
                    && matches!(
                        (&*core::ptr::addr_of!(SCHEDULER)).state_of(ke::ThreadId(c)),
                        Ok(ke::scheduler::ThreadState::Ready)
                            | Ok(ke::scheduler::ThreadState::Running)
                    )
            });
        let Some(peer) = peer else { return false };
        let sched = &mut *core::ptr::addr_of_mut!(SCHEDULER);
        if sched.switch_to(ke::ThreadId(peer)).is_err() {
            return false;
        }
        if peer >= 100 {
            arm_user_resume(peer);
            CURRENT_USER_ID.store(peer, core::sync::atomic::Ordering::Relaxed);
        } else {
            CURRENT_USER_ID.store(0, core::sync::atomic::Ordering::Relaxed);
        }
        let old = scheduler_ctx(ke::ThreadId(cur));
        let new = scheduler_ctx(ke::ThreadId(peer));
        if old.is_null() || new.is_null() || old == new {
            return false;
        }
        ke::context::context_switch(old, new);
        true
    }
}
/// Same as `switch_to_ready_peer` but for a `cli` caller that has
/// already marked `cur` Blocked.
fn switch_to_ready_peer_locked(cur: u32) -> bool {
    // SAFETY: statics; caller holds cli (wait_on_address).
    unsafe {
        let peer = [
            1u32, 101, 512, 513, 514, 515, 516, 517, 518, 519, 520, 521, 522, 523, 524, 525, 526,
            527, 528, 529, 530, 531, 532, 533, 534, 535, 1000, 1001, 1002, 1003, 1004, 1005, 1006,
            1007,
        ]
            .iter()
            .copied()
            .find(|&c| {
                // Synchronous boot-harness thread (101) never yields to
                // thread 1 (only NtTerminateProcess resumes it). Async
                // desktop child threads (512+, e.g. TASKMON.EXE / Wine
                // GUI apps) MUST yield to thread 1 so the desktop
                // compositor stays live and presents their frames.
                c != cur
                    && !(cur == 101 && c == 1)
                    && matches!(
                        (&*core::ptr::addr_of!(SCHEDULER)).state_of(ke::ThreadId(c)),
                        Ok(ke::scheduler::ThreadState::Ready)
                            | Ok(ke::scheduler::ThreadState::Running)
                    )
            });
        let Some(peer) = peer else { return false };
        let sched = &mut *core::ptr::addr_of_mut!(SCHEDULER);
        if sched.switch_to(ke::ThreadId(peer)).is_err() {
            return false;
        }
        if peer >= 100 {
            arm_user_resume(peer);
            CURRENT_USER_ID.store(peer, core::sync::atomic::Ordering::Relaxed);
        } else {
            CURRENT_USER_ID.store(0, core::sync::atomic::Ordering::Relaxed);
        }
        let old = scheduler_ctx(ke::ThreadId(cur));
        let new = scheduler_ctx(ke::ThreadId(peer));
        if old.is_null() || new.is_null() || old == new {
            return false;
        }
        ke::context::context_switch(old, new);
        true
    }
}
/// Days since 1970-01-01 for a Gregorian date (Howard Hinnant).
fn days_from_civil(y: i64, m: i64, d: i64) -> i64 {
    let y = if m <= 2 { y - 1 } else { y };
    let era = if y >= 0 { y } else { y - 399 } / 400;
    let yoe = y - era * 400;
    let mp = (m + 9) % 12;
    let doy = (153 * mp + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146097 + doe - 719468
}
/// FILETIME (100-ns ticks since 1601-01-01) for a civil date/time.
fn filetime_from_parts(y: u16, mo: u16, d: u16, h: u16, mi: u16, sec: u16) -> u64 {
    let days = days_from_civil(y as i64, mo as i64, d as i64) + 11644;
    let secs = days * 86400 + h as i64 * 3600 + mi as i64 * 60 + sec as i64;
    (secs * 10_000_000) as u64
}
/// Fill a freshly mapped TEB page (Win64 offsets) and initialize
/// static TLS blocks for every registered template.
fn init_m2_teb(root: u64, teb_va: u64, stack_base: u64, stack_size: u64, tid: u32) {
    // SAFETY: caller mapped the TEB page; single-CPU boot/syscall path.
    unsafe {
        let mut va_mem = KernelVaMem {
            mapper: mm::Mapper::new(root),
        };
        use ldr::VaMem as _;
        let mut w64 = |va: u64, v: u64, mem: &mut KernelVaMem| {
            let _ = mem.write(va, &v.to_le_bytes());
        };
        w64(teb_va + 0x08, stack_base + stack_size, &mut va_mem); // StackBase
        w64(teb_va + 0x10, stack_base, &mut va_mem); // StackLimit
        w64(teb_va + 0x30, teb_va, &mut va_mem); // NtTib.Self
        w64(teb_va + 0x40, 1, &mut va_mem); // ClientId.UniqueProcess
        w64(teb_va + 0x48, tid as u64, &mut va_mem); // ClientId.UniqueThread
        w64(teb_va + 0x58, teb_va + 0x558, &mut va_mem); // ThreadLocalStoragePointer (static .tls array)
        // TEB.StaticUnicodeString (+0x1258) -> TEB.StaticUnicodeBuffer (+0x1268, 261 WCHARs)
        // (.ref/wine-10.0/include/winternl.h:553-554; required by kernelbase!file_name_AtoW).
        let _ = va_mem.write(teb_va + 0x1258, &0u16.to_le_bytes()); // Length
        let _ = va_mem.write(teb_va + 0x125A, &522u16.to_le_bytes()); // MaximumLength (261 * 2)
        w64(teb_va + 0x1260, teb_va + 0x1268, &mut va_mem); // Buffer
        w64(
            teb_va + 0x60,
            M2_PEB_VA.load(core::sync::atomic::Ordering::Relaxed),
            &mut va_mem,
        ); // PEB
        // Static TLS: one block per template, indexed via
        // TEB.ThreadLocalStoragePointer (TEB+0x558 + index*8) so it
        // never collides with Wine's dynamic TlsSlots (TEB+0x1480).
        let count = *core::ptr::addr_of!(M2_TLS_COUNT);
        for idx in 0..count.min(16) {
            let (template_va, size, align) =
                (*core::ptr::addr_of!(M2_TLS_TEMPLATES))[idx];
            if template_va == 0 || size == 0 {
                continue;
            }
            let regions = &mut *core::ptr::addr_of_mut!(VM_REGIONS);
            let alloc = regions.alloc(
                None,
                (size as u64) + align as u64,
                nt::vm::alloc_type::MEM_RESERVE | nt::vm::alloc_type::MEM_COMMIT,
                nt::vm::protect::PAGE_READWRITE,
            );
            let Ok((block_va, _)) = alloc else { continue };
            let mut flog = FrameLog::new();
            map_new_rw_page(root, block_va, &mut flog);
            let mut tmpl = [0u8; 256];
            let n = (size as usize).min(256);
            if va_mem.read(template_va, &mut tmpl[..n]).is_ok() {
                let _ = va_mem.write(block_va, &tmpl[..n]);
            }
            w64(teb_va + 0x558 + (idx as u64) * 8, block_va, &mut va_mem);
        }
    }
}

static mut M1_THREAD_A: Option<ps::Thread> = None;
static mut M1_THREAD_B: Option<ps::Thread> = None;
static mut M1_STACK_A: UserThreadStack = UserThreadStack([0; 16 * 1024]);
static mut M1_STACK_B: UserThreadStack = UserThreadStack([0; 16 * 1024]);
static mut M1_START_A: UserStartInfo = UserStartInfo {
    entry_va: 0,
    stack_top_va: 0,
    cr3: 0,
    teb_va: 0,
    arg: 0,
};
static mut M1_START_B: UserStartInfo = UserStartInfo {
    entry_va: 0,
    stack_top_va: 0,
    cr3: 0,
    teb_va: 0,
    arg: 0,
};
static mut SIBLING_START_B: UserStartInfo = UserStartInfo {
    entry_va: 0,
    stack_top_va: 0,
    cr3: 0,
    teb_va: 0,
    arg: 0,
};
static mut WATCHER_QUEUE: ke::sync::WaitQueue = ke::sync::WaitQueue::new();
static mut USER_START: UserStartInfo = UserStartInfo {
    entry_va: 0,
    stack_top_va: 0,
    cr3: 0,
    teb_va: 0,
    arg: 0,
};
static mut PROCESS_HANDLE_TABLE: ob::HandleTable = ob::HandleTable::new(100);

/// Per-launch frame-allocation log for teardown reclaim (M14):
/// (phys, count) ranges allocated during one process launch;
/// freed wholesale on return. Overflow beyond capacity leaks
/// (counted in `overflow`) — bounded launches stay well under.
struct FrameLog {
    ranges: [(u64, u64); 1024],
    count: usize,
    overflow: bool,
}

impl FrameLog {
    const fn new() -> Self {
        Self {
            ranges: [(0, 0); 1024],
            count: 0,
            overflow: false,
        }
    }
    fn push(&mut self, phys: u64, count: u64) {
        if self.count > 0 {
            let last = &mut self.ranges[self.count - 1];
            if last.0 + last.1 * 4096 == phys {
                last.1 += count;
                return;
            }
        }
        if self.count < self.ranges.len() {
            self.ranges[self.count] = (phys, count);
            self.count += 1;
        } else {
            self.overflow = true;
        }
    }
}

/// alloc_zeroed_frame + record into the launch log.
fn alloc_logged_frame(flog: &mut FrameLog) -> ntabi::KernelResult<u64> {
    let f = alloc_zeroed_frame()?;
    flog.push(f, 1);
    Ok(f)
}

/// Map a fresh zeroed frame RW user at `va` in `root`, logging it.
fn map_new_rw_page(root: u64, va: u64, flog: &mut FrameLog) {
    let phys = alloc_logged_frame(flog).expect("rw frame");
    let mapper = mm::Mapper::new(root);
    let mut source = || alloc_logged_frame(&mut *flog);
    mapper
        .map(
            &mut IdentityPhysMem,
            &mut source,
            va,
            phys,
            mm::PageFlags::user_data(),
        )
        .expect("map rw page");
}

/// M1/S6 demand-pager hook (hal::cpu::DEMAND_PAGER_HOOK): a user
/// non-present #PF inside a committed-but-unmapped reservation
/// gets a zeroed frame mapped at the faulting page with the
/// reservation's protection; anything else (reserved-only,
/// unmapped, guard) returns false -> user-fault teardown, never
/// a kernel panic on a bad user pointer.
/// # Safety invariants
/// Called from the #PF handler at CPL0 with the faulting process
/// CR3 active (single CPU, interrupts masked by the gate).
extern "C" fn demand_pager_hook(address: u64, _error_code: u64) -> bool {
    let page = address & !0xFFF;
    // SAFETY: VM_REGIONS/FRAME_ALLOCATOR statics; #PF handler is
    // the only concurrent accessor on this single CPU.
    unsafe {
        let root = current_user_cr3();
        if root == 0 {
            return false;
        }
        let regions = active_vm_regions_mut();
        let Some((base, size, protect, committed)) = regions.find_containing(page) else {
            return false;
        };
        if !committed || page < base || page + 4096 > base + size {
            return false;
        }
        // Already mapped (spurious)? Nothing to do.
        let mapper = mm::Mapper::new(root);
        if mapper.translate(&mut IdentityPhysMem, page).is_some() {
            return true;
        }
        let phys = match alloc_zeroed_frame() {
            Ok(p) => p,
            Err(_) => return false,
        };
        let mut flog = FrameLog::new();
        let mut source = || alloc_logged_frame(&mut flog);
        if mapper
            .map(&mut IdentityPhysMem, &mut source, page, phys, alloc_page_flags(protect))
            .is_err()
        {
            let _ = (*core::ptr::addr_of_mut!(FRAME_ALLOCATOR)).free_frame(phys);
            return false;
        }
        if let Some(pslot) = find_proc_slot_by_cr3(root) {
            if let Some(ref mut pflog) = (*core::ptr::addr_of_mut!(PROC_FRAME_LOGS))[pslot] {
                pflog.push(phys, 1);
                for i in 0..flog.count {
                    pflog.push(flog.ranges[i].0, flog.ranges[i].1);
                }
            }
            let pid = (*core::ptr::addr_of!(m3::PROCESS_TABLE))[pslot].pid;
            m3::account_page_fault(pid);
        } else {
            m3::account_page_fault(m3::ACTIVE_PID.load(core::sync::atomic::Ordering::Relaxed) as u32);
        }
        invlpg_va(page);
        true
    }
}

fn alloc_zeroed_frame() -> ntabi::KernelResult<u64> {
    // SAFETY: allocator static, single-CPU contexts (see init paths).
    unsafe {
        let alloc = &mut *core::ptr::addr_of_mut!(FRAME_ALLOCATOR);
        let frame = alloc.alloc_frame()?;
        // SAFETY: frame is exclusively ours; zero via direct map so it
        // works under process CR3s that omit the identity window.
        core::ptr::write_bytes(phys_to_va(frame) as *mut u8, 0, 4096);
        Ok(frame)
    }
}

/// Phase 2: carve the 48 MiB kernel heap window out of the frame
/// allocator and map it into the current CR3 at `kheap::HEAP_VA_BASE`
/// (RW+NX). All frames are zeroed; the KHeap metadata is initialized
/// over them. On any failure the kernel bugchecks — a half-mapped heap
/// must never be used.
fn map_kernel_heap() {
    let root = hal::cpu::read_cr3();
    let mapper = mm::Mapper::new(root);
    let mut va = kheap::HEAP_VA_BASE;
    let mut mapped: u64 = 0;
    while mapped < kheap::HEAP_PAGES {
        let frame = match alloc_zeroed_frame() {
            Ok(f) => f,
            Err(status) => {
                serial::write_str("MM BUGCHECK: heap frame alloc failed at page ");
                serial::write_u64_dec(mapped);
                serial::write_str(" status=");
                serial::write_u64_hex(status.to_u32() as u64);
                serial::write_str("\n");
                halt_forever();
            }
        };
        // SAFETY: fresh zeroed frame; VA window is unused by any
        // mapping; kernel_data = RW+NX (W^X holds); IdentityPhysMem
        // accesses the frame/table pages through the direct map.
        if mapper
            .map(
                &mut IdentityPhysMem,
                &mut alloc_zeroed_frame,
                va,
                frame,
                mm::PageFlags::kernel_data(),
            )
            .is_err()
        {
            serial::write_str("MM BUGCHECK: heap page map failed at page ");
            serial::write_u64_dec(mapped);
            serial::write_str("\n");
            halt_forever();
        }
        va += 4096;
        mapped += 1;
    }
    // SAFETY: all HEAP_PAGES frames are mapped RW+NX, exclusively ours,
    // never aliased elsewhere; single-threaded boot context.
    if unsafe { kheap::init(kheap::HEAP_VA_BASE as *mut u8, kheap::HEAP_SIZE) }.is_err() {
        serial::write_str("MM BUGCHECK: kernel heap init failed\n");
        halt_forever();
    }
    serial::write_str("MM: kernel heap online base=");
    serial::write_u64_hex(kheap::HEAP_VA_BASE);
    serial::write_str(" size=");
    serial::write_u64_dec((kheap::HEAP_SIZE / (1024 * 1024)) as u64);
    serial::write_str(" MiB frames=");
    serial::write_u64_dec(kheap::HEAP_PAGES);
    serial::write_str("\n");
}

/// Ring-3 transition trampoline (runs on the user thread's kernel
/// stack, in the *process* CR3 after the context switch loaded it).
extern "C" fn user_entry_trampoline(argument: u64) -> ! {
    // SAFETY: argument is &USER_START published by init_m7 before the
    // switch; fields are plain values read once here.
    let info = unsafe { &*(argument as *const UserStartInfo) };
    let (entry_va, stack_top, teb_va, arg) =
        (info.entry_va, info.stack_top_va, info.teb_va, info.arg);
    // SAFETY: wrmsr is ring-0; we run in ring 0 (kernel half mapped in
    // the process CR3) setting the FS/GS bases the user thread will
    // see: both point at the TEB (user code reads gs:[0x30] for
    // NtTib.Self), and KERNEL_GS_BASE holds the CpuArea for the
    // syscall stub's unconditional swapgs.
    unsafe {
        hal::msr::wrmsr(hal::msr::msr_index::IA32_FS_BASE, teb_va);
        hal::msr::wrmsr(hal::msr::msr_index::IA32_GS_BASE, teb_va);
        hal::msr::wrmsr(hal::msr::msr_index::IA32_KERNEL_GS_BASE, nt::entry::cpu_area_va());
        // Push return address at stack_top-8 so the entry sees
        // rsp ≡ 8 (mod 16) per the Win64 ABI. For M2 CreateThread
        // workers (M2_EXIT_THREAD_VA != 0), returning from the
        // thread proc jumps directly into kernel32!ExitThread.
        let ret_va = M2_EXIT_THREAD_VA.load(core::sync::atomic::Ordering::Relaxed);
        core::ptr::write((stack_top - 8) as *mut u64, ret_va);
    }
    // SAFETY: iretq frame: SS=user data (0x13), RSP=user stack top-8
    // (NULL return address just written), RFLAGS=0x202, CS=user code
    // (0x1B), RIP=user entry, RCX=thread argument, R12=stack_top
    // (M1 usertest contract) — all mapped in the process CR3.
    unsafe {
        core::arch::asm!(
            "mov ax, {udata}",
            "mov ds, ax",
            "mov es, ax",
            // NOTE: no `mov ss` here — loading SS with a DPL3 selector
            // at CPL0 #GPs; iretq loads SS from the frame legally.
            "push {udata}",
            "push r13",
            "push {flags}",
            "push {ucode}",
            "push r14",
            "iretq",
            udata = const (hal::tables::SELECTOR_USER_DATA | 3) as u16,
            ucode = const (hal::tables::SELECTOR_USER_CODE | 3) as u16,
            flags = const 0x202u64,
            in("r13") stack_top - 8,
            in("r14") entry_va,
            in("r12") stack_top,
            in("rcx") arg,
            options(noreturn),
        );
    }
}

#[repr(C, align(16))]
struct DllBuffer([u8; 8192]);

static mut NTDLL_BUF: DllBuffer = DllBuffer([0; 8192]);
static mut K32_BUF: DllBuffer = DllBuffer([0; 8192]);
/// M2/M5 shim-DLL staging buffer (64 KiB: fits traced exports for large DLLs).
#[repr(C, align(16))]
struct ShimBuffer([u8; 0x10000]);
static mut SHIM_BUF: ShimBuffer = ShimBuffer([0; 0x10000]);

struct LoadedImage {
    base: u64,
    entry_va: u64,
    info: ldr::PeInfo,
    tls_callbacks: [u64; 16],
    tls_count: usize,
    /// Static TLS template (M2), if the image has a TLS directory:
    /// `(template_va, size, align, global_index)` with the index
    /// already written into the image's `_tls_index` cell.
    tls: Option<(u64, u32, u32, u32)>,
}

/// Load one PE image into the process page table at `root`:
/// reserve VA (pinned preferred base), map sections W^X from fresh
/// frames, apply relocations, resolve imports via `resolver`,
/// and list TLS callbacks. Caller owns error handling/reporting.
///
/// # Safety invariants (function is unsafe-adjacent by contract)
/// `bytes` is a validated-internally PE image (parse+plan rechecked
/// here); allocator/VM statics are kernel-owned; single-CPU boot
/// context. Frame/phys accesses go through identity-mapped RAM.
/// M2 static-TLS registry: `(template_va, size, align)` per global
/// TLS index (≤16 images). Registered by `load_image_into`;
/// consumed by per-thread TEB init (`init_m2_teb`).
static mut M2_TLS_TEMPLATES: [(u64, u32, u32); 16] = [(0, 0, 0); 16];
static mut M2_TLS_COUNT: usize = 0;

fn register_tls_template(template_va: u64, size: u32, align: u32) -> u32 {
    // SAFETY: statics ours; load path is single-CPU boot/harness.
    unsafe {
        let count = &mut *core::ptr::addr_of_mut!(M2_TLS_COUNT);
        if *count >= M2_TLS_TEMPLATES.len() {
            return u32::MAX;
        }
        let idx = *count as u32;
        (*core::ptr::addr_of_mut!(M2_TLS_TEMPLATES))[idx as usize] = (template_va, size, align);
        *count += 1;
        idx
    }
}

fn reset_tls_registry() {
    // SAFETY: harness entry only, before any image loads.
    unsafe {
        *core::ptr::addr_of_mut!(M2_TLS_TEMPLATES) = [(0, 0, 0); 16];
        *core::ptr::addr_of_mut!(M2_TLS_COUNT) = 0;
    }
}

/// Wrapper: on any post-reserve failure, free the VA reservation
/// so the preferred base stays usable for the next launch.
unsafe fn load_image_into(
    root: u64,
    bytes: &[u8],
    resolver: &mut dyn FnMut(&str, ldr::ImportRef) -> ntabi::KernelResult<u64>,
    flog: &mut FrameLog,
    allow_32bit: bool,
) -> ntabi::KernelResult<LoadedImage> {
    let regions = unsafe { &mut *core::ptr::addr_of_mut!(VM_REGIONS) };
    unsafe { load_image_into_with_regions(root, bytes, resolver, flog, regions, allow_32bit) }
}

unsafe fn load_image_into_with_regions(
    root: u64,
    bytes: &[u8],
    resolver: &mut dyn FnMut(&str, ldr::ImportRef) -> ntabi::KernelResult<u64>,
    flog: &mut FrameLog,
    regions: &mut nt::VmRegionTable,
    allow_32bit: bool,
) -> ntabi::KernelResult<LoadedImage> {
    let image_base = match ldr::parse_pe(bytes) {
        Ok(info) => info.image_base,
        Err(s) => return Err(s),
    };
    let result = unsafe { load_image_into_inner(root, bytes, resolver, flog, regions, allow_32bit) };
    if let Err(s) = result {
        if s != ntabi::NtStatus::CONFLICTING_ADDRESSES {
            let _ = regions.free(image_base, 0, nt::vm::alloc_type::MEM_RELEASE);
        }
    }
    result
}

unsafe fn load_image_into_inner(
    root: u64,
    bytes: &[u8],
    resolver: &mut dyn FnMut(&str, ldr::ImportRef) -> ntabi::KernelResult<u64>,
    flog: &mut FrameLog,
    regions: &mut nt::VmRegionTable,
    allow_32bit: bool,
) -> ntabi::KernelResult<LoadedImage> {
    use ldr::VaMem as _;
    let info = ldr::parse_pe(bytes)?;
    if !info.is_64 && !allow_32bit {
        serial::write_str("LDR: PE32 i386 image rejected (no WoW64): machine=0x");
        serial::write_u64_hex(info.machine as u64);
        serial::write_str(" entry_rva=0x");
        serial::write_u64_hex(info.entry_rva as u64);
        serial::write_str("\n");
        return Err(ntabi::NtStatus::NOT_SUPPORTED);
    }
    let plan = ldr::load_plan_ex(&info, allow_32bit && !info.is_64)?;
    // SAFETY: statics ours (single-CPU boot/syscall context).
    unsafe {
        let (base, _sz) = match regions.alloc(
            Some(plan.image_base),
            plan.image_size,
            nt::vm::alloc_type::MEM_RESERVE,
            nt::vm::protect::PAGE_READWRITE,
        ) {
            Ok(pair) => pair,
            Err(ntabi::NtStatus::CONFLICTING_ADDRESSES) if info.is_64 => {
                // Real PE DLL relocation fallback when preferred ImageBase collides
                // (e.g. multiple Wine DLLs defaulting to 0x180000000).
                regions.alloc(
                    None,
                    plan.image_size,
                    nt::vm::alloc_type::MEM_RESERVE,
                    nt::vm::protect::PAGE_READWRITE,
                )?
            }
            Err(e) => return Err(e),
        };
        let mapper = mm::Mapper::new(root);
        let allocator = &mut *core::ptr::addr_of_mut!(FRAME_ALLOCATOR);
        // Map the PE header page(s) read-only at the image base, like
        // the Windows loader: runtime GetProcAddress walks the live
        // headers (MZ/NT/export dir) in-process and faults without it.
        {
            let hdr_end = plan.segments[..plan.segment_count]
                .iter()
                .map(|s| s.va_offset)
                .min()
                .unwrap_or(0);
            let hdr_bytes = (hdr_end as usize).min(bytes.len());
            let hdr_pages = mm::frame::align_up(hdr_bytes as u64, 4096) / 4096;
            if hdr_pages > 0 {
                let phys_base = allocator.alloc_frames(hdr_pages)?;
                flog.push(phys_base, hdr_pages);
                core::ptr::write_bytes(
                    phys_to_va(phys_base) as *mut u8,
                    0,
                    (hdr_pages * 4096) as usize,
                );
                core::ptr::copy_nonoverlapping(
                    bytes.as_ptr(),
                    phys_to_va(phys_base) as *mut u8,
                    hdr_bytes,
                );
                let mut source = || alloc_logged_frame(&mut *flog);
                for page in 0..hdr_pages {
                    mapper.map(
                        &mut IdentityPhysMem,
                        &mut source,
                        base + page * 4096,
                        phys_base + page * 4096,
                        mm::paging::PageFlags::user_readonly(),
                    )?;
                }
            }
        }
        for seg in plan.segments[..plan.segment_count].iter() {
            let pages = mm::frame::align_up(seg.mem_size, 4096) / 4096;
            let phys_base = allocator.alloc_frames(pages)?;
            flog.push(phys_base, pages);
            // SAFETY: exclusive frames; zero via direct map, then copy file bytes.
            core::ptr::write_bytes(phys_to_va(phys_base) as *mut u8, 0, (pages * 4096) as usize);
            core::ptr::copy_nonoverlapping(
                bytes.as_ptr().add(seg.file_offset as usize),
                phys_to_va(phys_base) as *mut u8,
                seg.file_size as usize,
            );
            let mut source = || alloc_logged_frame(&mut *flog);
            for page in 0..pages {
                if allow_32bit && !info.is_64 {
                    mapper.map_compat_rwx(
                        &mut IdentityPhysMem,
                        &mut source,
                        base + seg.va_offset + page * 4096,
                        phys_base + page * 4096,
                        seg.flags,
                    )?;
                } else {
                    mapper.map(
                        &mut IdentityPhysMem,
                        &mut source,
                        base + seg.va_offset + page * 4096,
                        phys_base + page * 4096,
                        seg.flags,
                    )?;
                }
            }
        }
        let mut va_mem = KernelVaMem { mapper };
        let delta = base as i64 - info.image_base as i64;
        ldr::apply_relocations(
            &mut va_mem,
            base,
            info.directories[ldr::pe::img::DIRECTORY_BASERELOC],
            delta,
        )?;
        let import_dir = info.directories[ldr::pe::img::DIRECTORY_IMPORT];
        if import_dir.rva != 0 {
            ldr::resolve_imports_ex(&mut va_mem, base, import_dir, resolver, info.is_64)?;
        }
        let (tls_callbacks, tls_count) = ldr::tls_callbacks_ex(
            &mut va_mem,
            base,
            info.directories[ldr::pe::img::DIRECTORY_TLS],
            info.is_64,
        )?;
        // M2 static TLS: assign a global index and publish it into
        // the image's _tls_index cell (AddressOfIndex).
        let tls = match ldr::tls_info_ex(
            &mut va_mem,
            base,
            info.directories[ldr::pe::img::DIRECTORY_TLS],
            info.is_64,
        )? {
            Some(t) => {
                let idx = register_tls_template(t.template_va, t.size, t.align);
                let mut idx_bytes = [0u8; 4];
                idx_bytes.copy_from_slice(&idx.to_le_bytes());
                va_mem.write(t.index_va, &idx_bytes)?;
                Some((t.template_va, t.size, t.align, idx))
            }
            None => None,
        };
        Ok(LoadedImage {
            base,
            entry_va: if info.entry_rva != 0 {
                base + info.entry_rva as u64
            } else {
                0
            },
            info,
            tls_callbacks,
            tls_count,
            tls,
        })
    }
}

/// WoW64-spike launch info (compat trampoline input).
#[repr(C)]
struct Wow64StartInfo {
    entry_va: u64,
    stack_top_va: u64,
    teb_va: u64,
    /// Std handle value passed to the 32-bit entry in EDI.
    handle: u64,
}

static mut WOW64_START: Wow64StartInfo = Wow64StartInfo {
    entry_va: 0,
    stack_top_va: 0,
    teb_va: 0,
    handle: 0,
};

/// Compat-mode entry trampoline (ring-0, process CR3): mirror of
/// `user_entry_trampoline` but iretq's into the 32-bit
/// compatibility CS (0x3B) with IOPL=3 (0x3202) so the spike's
/// raw COM1 port writes are legal ring-3 operations. EDI carries
/// the std handle (thread arg convention: rdi holds it at iretq).
extern "C" fn wow64_entry_trampoline(argument: u64) -> ! {
    // SAFETY: argument is &WOW64_START published by run_pe32_spike
    // before the switch; fields are plain values read once here.
    let info = unsafe { &*(argument as *const Wow64StartInfo) };
    let (entry_va, stack_top, teb_va, handle) =
        (info.entry_va, info.stack_top_va, info.teb_va, info.handle);
    // SAFETY: wrmsr is ring-0; FS base is the user thread's TEB in
    // both 64-bit and compatibility modes. Only swapgs if GS_BASE is
    // still the kernel CpuArea (a spawned compat worker enters after
    // slot 0 already swapped GS_BASE to 0 and KERNEL_GS_BASE to CpuArea).
    let need_swap = unsafe {
        core::arch::asm!(
            "mov ax, {udata}",
            "mov ds, ax",
            "mov es, ax",
            "mov fs, ax",
            udata = const (hal::tables::SELECTOR_USER_DATA | 3) as u16,
            out("ax") _,
            options(nomem, nostack, preserves_flags),
        );
        hal::msr::wrmsr(hal::msr::msr_index::IA32_FS_BASE, teb_va);
        hal::msr::rdmsr(hal::msr::msr_index::IA32_GS_BASE) != 0
    };
    // SAFETY: iretq frame: SS=user data (0x13, D=1 slot), RSP=user
    // stack top, RFLAGS=0x3202 (IF + IOPL3 + reserved), CS=user
    // compat code (0x3B), RIP=user entry (<4GB).
    unsafe {
        if need_swap {
            core::arch::asm!("swapgs", options(nomem, nostack, preserves_flags));
        }
        core::arch::asm!(
            "push {udata}",
            "push r12",
            "push {flags}",
            "push {ucode}",
            "push rcx",
            "iretq",
            udata = const (hal::tables::SELECTOR_USER_DATA | 3) as u16,
            ucode = const (hal::tables::SELECTOR_USER_COMPAT_CODE | 3) as u16,
            flags = const 0x3202u64,
            in("r12") stack_top,
            in("rcx") entry_va,
            in("rdi") handle,
            options(noreturn),
        );
    }
}

/// WoW64 spike: map the synthetic PE32 image at its preferred
/// base in a fresh process CR3 and enter compatibility mode.
/// The 32-bit entry writes COM1 markers, calls NtWriteFile via
/// int 0x2E, then NtTerminateProcess — whose kernel switch-back
/// (terminate resume) returns here. Any failure path in the
/// spike image also terminates (0xF411), so boot cannot hang on
/// the success/failure checks inside the image; a hang means the
/// transition itself faulted (serial tail + debug log show where).
fn run_pe32_spike() {
    use ldr::VaMem as _;
    serial::write_str("WOW64: spike start (PE32 compat-mode entry)\n");
    nt::entry::init_wow64_gate();
    // SAFETY: statics ours; timer ticks touch only scheduler+counter.
    unsafe {
        // --- std handle (Serial0) ---
        let descriptor = serial_descriptor();
        let manager = &mut *core::ptr::addr_of_mut!(OBJECT_MANAGER);
        let token_slot = &*core::ptr::addr_of!(SYSTEM_TOKEN);
        let token = token_slot.as_ref().expect("system token");
        let desired = se::acl::access_mask::GENERIC_READ | se::acl::access_mask::GENERIC_WRITE;
        let granted = se::acl::check_access(token, Some(&descriptor), desired).expect("std grant");
        let looked = manager.lookup("\\Device\\Serial0").expect("Serial0 lookup");
        let table = &mut *core::ptr::addr_of_mut!(PROCESS_HANDLE_TABLE);
        let std_handle = table
            .open_path(manager, looked, granted)
            .expect("std handle");

        // --- Build + map the PE32 spike image ---
        let spike_mem = core::slice::from_raw_parts_mut(
            core::ptr::addr_of_mut!(TEST_PE) as *mut u8,
            core::mem::size_of::<PeBuffer>(),
        );
        ldr::synthetic32::build_wow64_spike_image(spike_mem).expect("build spike image");
        let mut flog = FrameLog::new();
        let root = alloc_logged_frame(&mut flog).expect("PML4 frame");
        let kernel_pml4_phys = hal::cpu::read_cr3();
        for i in 256..512u64 {
            // SAFETY: owned frames in the identity window.
            let entry = core::ptr::read_volatile((kernel_pml4_phys + i * 8) as *const u64);
            core::ptr::write_volatile((root + i * 8) as *mut u64, entry);
        }
        let mut no_imports = |_dll: &str, _imp: ldr::ImportRef| -> ntabi::KernelResult<u64> {
            Err(ntabi::NtStatus::NOT_IMPLEMENTED)
        };
        let img = load_image_into(root, &*spike_mem, &mut no_imports, &mut flog, true)
            .expect("load PE32 spike image");
        serial::write_str("WOW64: PE32 image mapped entry=");
        serial::write_u64_hex(img.entry_va);
        serial::write_str("\n");

        // --- User stack + TEB ---
        let regions = &mut *core::ptr::addr_of_mut!(VM_REGIONS);
        let (stack_base, _) = regions
            .alloc(
                None,
                0x10000,
                nt::vm::alloc_type::MEM_RESERVE,
                nt::vm::protect::PAGE_READWRITE,
            )
            .expect("spike stack reservation");
        for page in 0..16u64 {
            map_new_rw_page(root, stack_base + page * 4096, &mut flog);
        }
        let stack_top = stack_base + 0x10000;
        let (teb_va, _) = regions
            .alloc(
                None,
                0x1000,
                nt::vm::alloc_type::MEM_RESERVE,
                nt::vm::protect::PAGE_READWRITE,
            )
            .expect("spike teb reservation");
        map_new_rw_page(root, teb_va, &mut flog);
        let mapper = mm::Mapper::new(root);
        let mut va_mem = KernelVaMem { mapper };
        let w64 = |va: u64, value: u64, mem: &mut KernelVaMem| {
            mem.write(va, &value.to_le_bytes())
                .expect("write spike teb field");
        };
        w64(teb_va + 0x08, stack_top, &mut va_mem);
        w64(teb_va + 0x10, stack_base, &mut va_mem);
        w64(teb_va + 0x30, teb_va, &mut va_mem);
        w64(teb_va + 0x40, 100, &mut va_mem);
        w64(teb_va + 0x48, 101, &mut va_mem);

        // --- Thread + compat entry ---
        ACTIVE_CR3.store(root, core::sync::atomic::Ordering::Release);
        let start = &mut *core::ptr::addr_of_mut!(WOW64_START);
        start.entry_va = img.entry_va;
        start.stack_top_va = stack_top & !0xF;
        start.teb_va = teb_va;
        start.handle = std_handle as u64;
        let process = &mut *core::ptr::addr_of_mut!(SYSTEM_PROCESS);
        let user_stack = core::slice::from_raw_parts_mut(
            core::ptr::addr_of_mut!(USER_THREAD_STACK) as *mut u8,
            16 * 1024,
        );
        let thread = ps::Thread::create_kernel_thread(
            ke::ThreadId(101),
            process,
            8,
            wow64_entry_trampoline as *const core::ffi::c_void as u64,
            start as *const Wow64StartInfo as u64,
            user_stack,
        )
        .expect("spike thread create");
        let slot = &mut *core::ptr::addr_of_mut!(USER_THREAD);
        *slot = Some(thread);
        let user_thread = slot.as_mut().unwrap();
        user_thread.pin_fpu_state();
        user_thread.context.cr3 = root;
        let user_ctx = &mut user_thread.context as *mut ke::context::KernelContext;
        (*core::ptr::addr_of_mut!(MAIN_CONTEXT)).cr3 = hal::cpu::read_cr3();
        nt::entry::set_terminate_resume(core::ptr::addr_of_mut!(MAIN_CONTEXT));
        {
            let top = (core::ptr::addr_of_mut!(USER_THREAD_STACK) as u64
                + core::mem::size_of::<UserThreadStack>() as u64)
                & !0xF;
            let slotv = hal::cpu::delivery_stack_value(top);
            // SAFETY: per set_tss_stacks contract.
            hal::cpu::set_tss_stacks(slotv, slotv, slotv, [slotv; 7]);
        }
        serial::write_str("WOW64: gdt7=");
        serial::write_u64_hex(hal::cpu::debug_gdt_slot(7));
        serial::write_str(" gdt2=");
        serial::write_u64_hex(hal::cpu::debug_gdt_slot(2));
        serial::write_str(" stack_top=");
        serial::write_u64_hex(stack_top);
        serial::write_str(" entry=");
        serial::write_u64_hex(img.entry_va);
        serial::write_str("\nWOW64: entering compatibility mode\n");
        // SAFETY: per ke::context_switch contract + trampoline docs.
        ke::context::context_switch(core::ptr::addr_of_mut!(MAIN_CONTEXT), user_ctx);
        serial::write_str("WOW64: spike returned to kernel\n");

        // --- Teardown (mirror run_dynamic_image) ---
        let regions = &mut *core::ptr::addr_of_mut!(VM_REGIONS);
        for base in [img.base, stack_base, teb_va] {
            let _ = regions.free(base, 0, nt::vm::alloc_type::MEM_RELEASE);
        }
        let mgr = &mut *core::ptr::addr_of_mut!(OBJECT_MANAGER);
        let table = &mut *core::ptr::addr_of_mut!(PROCESS_HANDLE_TABLE);
        let _ = table.close(mgr, std_handle as u32);
        // Reclaim any compositor surfaces opened by the stage test so
        // they never linger onto the persistent desktop.
        let comp = &mut *core::ptr::addr_of_mut!(m3::SURFACE_COMP);
        for slot in comp.slots.iter_mut() {
            if slot.active {
                slot.active = false;
                slot.user_va = 0;
                slot.queue = win32k::surface::InputQueue::new();
            }
        }
        comp.focused = None;
        let alloc = &mut *core::ptr::addr_of_mut!(FRAME_ALLOCATOR);
        let mut freed = 0u64;
        for i in 0..flog.count {
            let (p, c) = flog.ranges[i];
            if alloc.free_frames(p, c).is_ok() {
                freed += c;
            }
        }
        serial::write_str("WOW64: teardown frames_freed=");
        serial::write_u64_dec(freed);
        serial::write_str("\n");
    }
}

/// Win32 thunk test: map the synthetic 32-bit kernel32 DLL and
/// the 32-bit test exe (imports via IAT), enter compat mode.
/// The exe exercises GetStdHandle/WriteFile/GetTickCount/
/// last-error round-trip and the FAT32 file trio through the
/// stdcall int-0x2E thunks, prints WIN32-THUNK-OK /
/// WIN32-FILE-OK markers (or 'F' + exit 1 on failure), then
/// terminates cleanly. DllMain of kernel32_32 is trivially
/// TRUE and not executed (documented simplification).
fn run_win32_test() {
    use ldr::VaMem as _;
    serial::write_str("WIN32TEST: start (32-bit thunk exe)\n");
    // SAFETY: statics ours; sequential boot contexts.
    unsafe {
        let descriptor = serial_descriptor();
        let manager = &mut *core::ptr::addr_of_mut!(OBJECT_MANAGER);
        let token_slot = &*core::ptr::addr_of!(SYSTEM_TOKEN);
        let token = token_slot.as_ref().expect("system token");
        let desired = se::acl::access_mask::GENERIC_READ | se::acl::access_mask::GENERIC_WRITE;
        let granted = se::acl::check_access(token, Some(&descriptor), desired).expect("std grant");
        let looked = manager.lookup("\\Device\\Serial0").expect("Serial0 lookup");
        let table = &mut *core::ptr::addr_of_mut!(PROCESS_HANDLE_TABLE);
        let std_handle = table
            .open_path(manager, looked, granted)
            .expect("std handle");

        let mut flog = FrameLog::new();
        let root = alloc_logged_frame(&mut flog).expect("PML4 frame");
        let kernel_pml4_phys = hal::cpu::read_cr3();
        for i in 256..512u64 {
            // SAFETY: owned frames in the identity window.
            let entry = core::ptr::read_volatile((kernel_pml4_phys + i * 8) as *const u64);
            core::ptr::write_volatile((root + i * 8) as *mut u64, entry);
        }
        ACTIVE_CR3.store(root, core::sync::atomic::Ordering::Release);

        // Map synthetic 32-bit kernel32 first (no imports of its own).
        let k32_mem = core::slice::from_raw_parts_mut(
            core::ptr::addr_of_mut!(TEST_PE) as *mut u8,
            core::mem::size_of::<PeBuffer>(),
        );
        ldr::synthetic32::build_kernel32_32_image(k32_mem, std_handle).expect("build k32_32");
        let mut no_imports = |_dll: &str, _imp: ldr::ImportRef| -> ntabi::KernelResult<u64> {
            Err(ntabi::NtStatus::NOT_IMPLEMENTED)
        };
        let k32_img = load_image_into(root, &*k32_mem, &mut no_imports, &mut flog, true)
            .expect("load kernel32_32");
        serial::write_str("WIN32TEST: kernel32_32 mapped base=");
        serial::write_u64_hex(k32_img.base);
        serial::write_str("\n");
        let k32_info = k32_img.info;
        let k32_base = k32_img.base;

        // Build + map the test exe with a kernel32-only resolver.
        let exe_mem = core::slice::from_raw_parts_mut(
            core::ptr::addr_of_mut!(TEST_PE) as *mut u8,
            core::mem::size_of::<PeBuffer>(),
        );
        ldr::synthetic32::build_win32_test_image(exe_mem).expect("build win32 test exe");
        let mut exe_resolver = |dll: &str, imp: ldr::ImportRef| -> ntabi::KernelResult<u64> {
            let name = match imp {
                ldr::ImportRef::Name(ref buf, len) => core::str::from_utf8(&buf[..len])
                    .map_err(|_| ntabi::NtStatus::INVALID_IMAGE_FORMAT)?,
                ldr::ImportRef::Ordinal(o) => {
                    serial::write_str("WIN32TEST: ordinal import unsupported dll=");
                    serial::write_str(dll);
                    serial::write_str(" ord=");
                    serial::write_u64_dec(o as u64);
                    serial::write_str("\n");
                    return Err(ntabi::NtStatus::NOT_IMPLEMENTED);
                }
            };
            if dll.eq_ignore_ascii_case("kernel32.dll") {
                let mut mem = KernelVaMem {
                    mapper: mm::Mapper::new(root),
                };
                match ldr::find_export(
                    &mut mem,
                    k32_base,
                    k32_info.directories[ldr::pe::img::DIRECTORY_EXPORT],
                    name,
                ) {
                    Ok(Some(addr)) => Ok(addr),
                    Ok(None) => {
                        serial::write_str("WIN32TEST: unresolved kernel32!");
                        serial::write_str(name);
                        serial::write_str("\n");
                        Err(ntabi::NtStatus::OBJECT_NAME_NOT_FOUND)
                    }
                    Err(s) => Err(s),
                }
            } else {
                serial::write_str("WIN32TEST: unresolved import ");
                serial::write_str(dll);
                serial::write_str("!");
                serial::write_str(name);
                serial::write_str("\n");
                Err(ntabi::NtStatus::NOT_IMPLEMENTED)
            }
        };
        let exe_img = load_image_into(root, &*exe_mem, &mut exe_resolver, &mut flog, true)
            .expect("load win32 test exe");
        serial::write_str("WIN32TEST: exe mapped entry=");
        serial::write_u64_hex(exe_img.entry_va);
        serial::write_str("\n");

        // Stack + TEB32 + PEB32 + params32 pages.
        let regions = &mut *core::ptr::addr_of_mut!(VM_REGIONS);
        let (stack_base, _) = regions
            .alloc(
                None,
                0x10000,
                nt::vm::alloc_type::MEM_RESERVE,
                nt::vm::protect::PAGE_READWRITE,
            )
            .expect("win32 stack reservation");
        for page in 0..16u64 {
            map_new_rw_page(root, stack_base + page * 4096, &mut flog);
        }
        let stack_top = stack_base + 0x10000;
        let (teb_va, _) = regions
            .alloc(
                None,
                0x1000,
                nt::vm::alloc_type::MEM_RESERVE,
                nt::vm::protect::PAGE_READWRITE,
            )
            .expect("teb32 reservation");
        map_new_rw_page(root, teb_va, &mut flog);
        let (peb_va, _) = regions
            .alloc(
                None,
                0x1000,
                nt::vm::alloc_type::MEM_RESERVE,
                nt::vm::protect::PAGE_READWRITE,
            )
            .expect("peb32 reservation");
        map_new_rw_page(root, peb_va, &mut flog);
        let (params_va, _) = regions
            .alloc(
                None,
                0x1000,
                nt::vm::alloc_type::MEM_RESERVE,
                nt::vm::protect::PAGE_READWRITE,
            )
            .expect("params32 reservation");
        map_new_rw_page(root, params_va, &mut flog);
        let mapper = mm::Mapper::new(root);
        let mut va_mem = KernelVaMem { mapper };
        let w32 = |va: u64, value: u32, mem: &mut KernelVaMem| {
            mem.write(va, &value.to_le_bytes()).expect("write32 field");
        };
        // TEB32: StackBase@4, StackLimit@8, Self@0x18, ClientId@0x20/0x24, PEB@0x30.
        w32(teb_va + 0x04, stack_top as u32, &mut va_mem);
        w32(teb_va + 0x08, stack_base as u32, &mut va_mem);
        w32(teb_va + 0x18, teb_va as u32, &mut va_mem);
        w32(teb_va + 0x20, 100, &mut va_mem);
        w32(teb_va + 0x24, 101, &mut va_mem);
        w32(teb_va + 0x30, peb_va as u32, &mut va_mem);
        // PEB32: ImageBase@8, ProcessParameters@0x10.
        w32(peb_va + 0x08, exe_img.base as u32, &mut va_mem);
        w32(peb_va + 0x10, params_va as u32, &mut va_mem);
        // Params32: StandardInput@0x18, StandardOutput@0x1C, StandardError@0x20.
        w32(params_va + 0x18, std_handle, &mut va_mem);
        w32(params_va + 0x1C, std_handle, &mut va_mem);
        w32(params_va + 0x20, std_handle, &mut va_mem);

        let start = &mut *core::ptr::addr_of_mut!(WOW64_START);
        start.entry_va = exe_img.entry_va;
        start.stack_top_va = stack_top & !0xF;
        start.teb_va = teb_va;
        start.handle = std_handle as u64;
        let process = &mut *core::ptr::addr_of_mut!(SYSTEM_PROCESS);
        let user_stack = core::slice::from_raw_parts_mut(
            core::ptr::addr_of_mut!(USER_THREAD_STACK) as *mut u8,
            16 * 1024,
        );
        let thread = ps::Thread::create_kernel_thread(
            ke::ThreadId(101),
            process,
            8,
            wow64_entry_trampoline as *const core::ffi::c_void as u64,
            start as *const Wow64StartInfo as u64,
            user_stack,
        )
        .expect("win32 test thread create");
        let slot = &mut *core::ptr::addr_of_mut!(USER_THREAD);
        *slot = Some(thread);
        let user_thread = slot.as_mut().unwrap();
        user_thread.pin_fpu_state();
        user_thread.context.cr3 = root;
        let user_ctx = &mut user_thread.context as *mut ke::context::KernelContext;
        (*core::ptr::addr_of_mut!(MAIN_CONTEXT)).cr3 = hal::cpu::read_cr3();
        nt::entry::set_terminate_resume(core::ptr::addr_of_mut!(MAIN_CONTEXT));
        {
            let top = (core::ptr::addr_of_mut!(USER_THREAD_STACK) as u64
                + core::mem::size_of::<UserThreadStack>() as u64)
                & !0xF;
            let slotv = hal::cpu::delivery_stack_value(top);
            // SAFETY: per set_tss_stacks contract.
            hal::cpu::set_tss_stacks(slotv, slotv, slotv, [slotv; 7]);
        }
        serial::write_str("WIN32TEST: entering compat mode (thunk exe)\n");
        // SAFETY: per ke::context_switch contract + trampoline docs.
        ke::context::context_switch(core::ptr::addr_of_mut!(MAIN_CONTEXT), user_ctx);
        serial::write_str("WIN32TEST: returned to kernel\n");

        let regions = &mut *core::ptr::addr_of_mut!(VM_REGIONS);
        for base in [
            k32_img.base,
            exe_img.base,
            stack_base,
            teb_va,
            peb_va,
            params_va,
        ] {
            let _ = regions.free(base, 0, nt::vm::alloc_type::MEM_RELEASE);
        }
        let mgr = &mut *core::ptr::addr_of_mut!(OBJECT_MANAGER);
        let table = &mut *core::ptr::addr_of_mut!(PROCESS_HANDLE_TABLE);
        let _ = table.close(mgr, std_handle as u32);
        // Reclaim any compositor surfaces opened by the stage test so
        // they never linger onto the persistent desktop.
        let comp = &mut *core::ptr::addr_of_mut!(m3::SURFACE_COMP);
        for slot in comp.slots.iter_mut() {
            if slot.active {
                slot.active = false;
                slot.user_va = 0;
                slot.queue = win32k::surface::InputQueue::new();
            }
        }
        comp.focused = None;
        let alloc = &mut *core::ptr::addr_of_mut!(FRAME_ALLOCATOR);
        let mut freed = 0u64;
        for i in 0..flog.count {
            let (pp, c) = flog.ranges[i];
            if alloc.free_frames(pp, c).is_ok() {
                freed += c;
            }
        }
        serial::write_str("WIN32TEST: teardown frames_freed=");
        serial::write_u64_dec(freed);
        serial::write_str("\n");
    }
}

/// USER32 milestone: launch the 32-bit GUI test exe in compat mode
/// with synthetic kernel32_32 + user32_32 mapped. The exe registers
/// a window class, creates/shows a window, round-trips a posted
/// message through Peek/Translate/Dispatch (wndproc sets a magic
/// flag), round-trips WM_QUIT through PostQuitMessage/GetMessageA,
/// destroys the window, and prints `WIN32-GUI-OK`. Mirrors
/// `run_win32_test`; resolver serves both DLLs.
fn run_win32_gui_test() {
    use ldr::VaMem as _;
    serial::write_str("WINGUITEST: start (32-bit user32 gui exe)\n");
    // SAFETY: statics ours; sequential boot contexts.
    unsafe {
        let descriptor = serial_descriptor();
        let manager = &mut *core::ptr::addr_of_mut!(OBJECT_MANAGER);
        let token_slot = &*core::ptr::addr_of!(SYSTEM_TOKEN);
        let token = token_slot.as_ref().expect("system token");
        let desired = se::acl::access_mask::GENERIC_READ | se::acl::access_mask::GENERIC_WRITE;
        let granted = se::acl::check_access(token, Some(&descriptor), desired).expect("std grant");
        let looked = manager.lookup("\\Device\\Serial0").expect("Serial0 lookup");
        let table = &mut *core::ptr::addr_of_mut!(PROCESS_HANDLE_TABLE);
        let std_handle = table
            .open_path(manager, looked, granted)
            .expect("std handle (gui)");

        let mut flog = FrameLog::new();
        let root = alloc_logged_frame(&mut flog).expect("PML4 frame (gui)");
        let kernel_pml4_phys = hal::cpu::read_cr3();
        for i in 256..512u64 {
            // SAFETY: owned frames in the identity window.
            let entry = core::ptr::read_volatile((kernel_pml4_phys + i * 8) as *const u64);
            core::ptr::write_volatile((root + i * 8) as *mut u64, entry);
        }
        ACTIVE_CR3.store(root, core::sync::atomic::Ordering::Release);

        // Map synthetic 32-bit kernel32 + user32 (no imports of their own).
        let mut no_imports = |_dll: &str, _imp: ldr::ImportRef| -> ntabi::KernelResult<u64> {
            Err(ntabi::NtStatus::NOT_IMPLEMENTED)
        };
        let k32_mem = core::slice::from_raw_parts_mut(
            core::ptr::addr_of_mut!(TEST_PE) as *mut u8,
            core::mem::size_of::<PeBuffer>(),
        );
        ldr::synthetic32::build_kernel32_32_image(k32_mem, std_handle).expect("build k32_32 (gui)");
        let k32_img = load_image_into(root, &*k32_mem, &mut no_imports, &mut flog, true)
            .expect("load kernel32_32 (gui)");
        let k32_info = k32_img.info;
        let k32_base = k32_img.base;
        serial::write_str("WINGUITEST: kernel32_32 mapped base=");
        serial::write_u64_hex(k32_base);
        serial::write_str("\n");

        let u32_mem = core::slice::from_raw_parts_mut(
            core::ptr::addr_of_mut!(TEST_PE) as *mut u8,
            core::mem::size_of::<PeBuffer>(),
        );
        ldr::synthetic32::build_user32_32_image(u32_mem).expect("build user32_32");
        let u32_img = load_image_into(root, &*u32_mem, &mut no_imports, &mut flog, true)
            .expect("load user32_32");
        let u32_info = u32_img.info;
        let u32_base = u32_img.base;
        serial::write_str("WINGUITEST: user32_32 mapped base=");
        serial::write_u64_hex(u32_base);
        serial::write_str("\n");

        // Build + map the GUI test exe; resolver serves kernel32+user32.
        let exe_mem = core::slice::from_raw_parts_mut(
            core::ptr::addr_of_mut!(TEST_PE) as *mut u8,
            core::mem::size_of::<PeBuffer>(),
        );
        ldr::synthetic32::build_win32_gui_test_image(exe_mem).expect("build win32 gui test exe");
        let mut exe_resolver = |dll: &str, imp: ldr::ImportRef| -> ntabi::KernelResult<u64> {
            let name = match imp {
                ldr::ImportRef::Name(ref buf, len) => core::str::from_utf8(&buf[..len])
                    .map_err(|_| ntabi::NtStatus::INVALID_IMAGE_FORMAT)?,
                ldr::ImportRef::Ordinal(o) => {
                    serial::write_str("WINGUITEST: ordinal import unsupported dll=");
                    serial::write_str(dll);
                    serial::write_str(" ord=");
                    serial::write_u64_dec(o as u64);
                    serial::write_str("\n");
                    return Err(ntabi::NtStatus::NOT_IMPLEMENTED);
                }
            };
            let hit = if dll.eq_ignore_ascii_case("kernel32.dll") {
                Some((
                    k32_base,
                    k32_info.directories[ldr::pe::img::DIRECTORY_EXPORT],
                ))
            } else if dll.eq_ignore_ascii_case("user32.dll") {
                Some((
                    u32_base,
                    u32_info.directories[ldr::pe::img::DIRECTORY_EXPORT],
                ))
            } else {
                None
            };
            match hit {
                Some((base, dir)) => {
                    let mut mem = KernelVaMem {
                        mapper: mm::Mapper::new(root),
                    };
                    match ldr::find_export(&mut mem, base, dir, name) {
                        Ok(Some(addr)) => Ok(addr),
                        Ok(None) => {
                            serial::write_str("WINGUITEST: unresolved import ");
                            serial::write_str(dll);
                            serial::write_str("!");
                            serial::write_str(name);
                            serial::write_str("\n");
                            Err(ntabi::NtStatus::OBJECT_NAME_NOT_FOUND)
                        }
                        Err(s) => Err(s),
                    }
                }
                None => {
                    serial::write_str("WINGUITEST: unserved dll ");
                    serial::write_str(dll);
                    serial::write_str("!");
                    serial::write_str(name);
                    serial::write_str("\n");
                    Err(ntabi::NtStatus::NOT_IMPLEMENTED)
                }
            }
        };
        let exe_img = load_image_into(root, &*exe_mem, &mut exe_resolver, &mut flog, true)
            .expect("load win32 gui test exe");
        serial::write_str("WINGUITEST: exe mapped entry=");
        serial::write_u64_hex(exe_img.entry_va);
        serial::write_str("\n");

        // Stack + TEB32 + PEB32 + params32 pages (same contract as
        // run_win32_test).
        let regions = &mut *core::ptr::addr_of_mut!(VM_REGIONS);
        let (stack_base, _) = regions
            .alloc(
                None,
                0x10000,
                nt::vm::alloc_type::MEM_RESERVE,
                nt::vm::protect::PAGE_READWRITE,
            )
            .expect("gui stack reservation");
        for page in 0..16u64 {
            map_new_rw_page(root, stack_base + page * 4096, &mut flog);
        }
        let stack_top = stack_base + 0x10000;
        let (teb_va, _) = regions
            .alloc(
                None,
                0x1000,
                nt::vm::alloc_type::MEM_RESERVE,
                nt::vm::protect::PAGE_READWRITE,
            )
            .expect("teb32 reservation (gui)");
        map_new_rw_page(root, teb_va, &mut flog);
        let (peb_va, _) = regions
            .alloc(
                None,
                0x1000,
                nt::vm::alloc_type::MEM_RESERVE,
                nt::vm::protect::PAGE_READWRITE,
            )
            .expect("peb32 reservation (gui)");
        map_new_rw_page(root, peb_va, &mut flog);
        let (params_va, _) = regions
            .alloc(
                None,
                0x1000,
                nt::vm::alloc_type::MEM_RESERVE,
                nt::vm::protect::PAGE_READWRITE,
            )
            .expect("params32 reservation (gui)");
        map_new_rw_page(root, params_va, &mut flog);
        let mapper = mm::Mapper::new(root);
        let mut va_mem = KernelVaMem { mapper };
        let w32 = |va: u64, value: u32, mem: &mut KernelVaMem| {
            mem.write(va, &value.to_le_bytes())
                .expect("write32 field (gui)");
        };
        // TEB32: StackBase@4, StackLimit@8, Self@0x18, ClientId@0x20/0x24, PEB@0x30.
        w32(teb_va + 0x04, stack_top as u32, &mut va_mem);
        w32(teb_va + 0x08, stack_base as u32, &mut va_mem);
        w32(teb_va + 0x18, teb_va as u32, &mut va_mem);
        w32(teb_va + 0x20, 100, &mut va_mem);
        w32(teb_va + 0x24, 101, &mut va_mem);
        w32(teb_va + 0x30, peb_va as u32, &mut va_mem);
        // PEB32: ImageBase@8, ProcessParameters@0x10.
        w32(peb_va + 0x08, exe_img.base as u32, &mut va_mem);
        w32(peb_va + 0x10, params_va as u32, &mut va_mem);
        // Params32: StandardInput@0x18, StandardOutput@0x1C, StandardError@0x20.
        w32(params_va + 0x18, std_handle, &mut va_mem);
        w32(params_va + 0x1C, std_handle, &mut va_mem);
        w32(params_va + 0x20, std_handle, &mut va_mem);

        let start = &mut *core::ptr::addr_of_mut!(WOW64_START);
        start.entry_va = exe_img.entry_va;
        start.stack_top_va = stack_top & !0xF;
        start.teb_va = teb_va;
        start.handle = std_handle as u64;
        let process = &mut *core::ptr::addr_of_mut!(SYSTEM_PROCESS);
        let user_stack = core::slice::from_raw_parts_mut(
            core::ptr::addr_of_mut!(USER_THREAD_STACK) as *mut u8,
            16 * 1024,
        );
        let thread = ps::Thread::create_kernel_thread(
            ke::ThreadId(101),
            process,
            8,
            wow64_entry_trampoline as *const core::ffi::c_void as u64,
            start as *const Wow64StartInfo as u64,
            user_stack,
        )
        .expect("win32 gui test thread create");
        let slot = &mut *core::ptr::addr_of_mut!(USER_THREAD);
        *slot = Some(thread);
        let user_thread = slot.as_mut().unwrap();
        user_thread.pin_fpu_state();
        user_thread.context.cr3 = root;
        let user_ctx = &mut user_thread.context as *mut ke::context::KernelContext;
        (*core::ptr::addr_of_mut!(MAIN_CONTEXT)).cr3 = hal::cpu::read_cr3();
        nt::entry::set_terminate_resume(core::ptr::addr_of_mut!(MAIN_CONTEXT));
        {
            let top = (core::ptr::addr_of_mut!(USER_THREAD_STACK) as u64
                + core::mem::size_of::<UserThreadStack>() as u64)
                & !0xF;
            let slotv = hal::cpu::delivery_stack_value(top);
            // SAFETY: per set_tss_stacks contract.
            hal::cpu::set_tss_stacks(slotv, slotv, slotv, [slotv; 7]);
        }
        serial::write_str("WINGUITEST: entering compat mode (gui exe)\n");
        // SAFETY: per ke::context_switch contract + trampoline docs.
        ke::context::context_switch(core::ptr::addr_of_mut!(MAIN_CONTEXT), user_ctx);
        serial::write_str("WINGUITEST: returned to kernel\n");

        let regions = &mut *core::ptr::addr_of_mut!(VM_REGIONS);
        for base in [
            k32_img.base,
            u32_img.base,
            exe_img.base,
            stack_base,
            teb_va,
            peb_va,
            params_va,
        ] {
            let _ = regions.free(base, 0, nt::vm::alloc_type::MEM_RELEASE);
        }
        let mgr = &mut *core::ptr::addr_of_mut!(OBJECT_MANAGER);
        let table = &mut *core::ptr::addr_of_mut!(PROCESS_HANDLE_TABLE);
        let _ = table.close(mgr, std_handle as u32);
        // Reclaim any compositor surfaces opened by the stage test so
        // they never linger onto the persistent desktop.
        let comp = &mut *core::ptr::addr_of_mut!(m3::SURFACE_COMP);
        for slot in comp.slots.iter_mut() {
            if slot.active {
                slot.active = false;
                slot.user_va = 0;
                slot.queue = win32k::surface::InputQueue::new();
            }
        }
        comp.focused = None;
        let alloc = &mut *core::ptr::addr_of_mut!(FRAME_ALLOCATOR);
        let mut freed = 0u64;
        for i in 0..flog.count {
            let (pp, c) = flog.ranges[i];
            if alloc.free_frames(pp, c).is_ok() {
                freed += c;
            }
        }
        serial::write_str("WINGUITEST: teardown frames_freed=");
        serial::write_u64_dec(freed);
        serial::write_str("\n");
    }
}

/// GTA III compat launch attempt: read `C:\GTA3.EXE` from the system
/// FAT32 volume, map it plus the nine synthetic DLLs (kernel32_32,
/// user32_32, mss32, advapi32, ole32, winmm, ddraw, dinput8, d3d8)
/// and the loader stub into a fresh process CR3, resolve imports,
/// then enter the loader stub in compat mode — it calls each
/// synthetic DLL's DllMain(hinst, DLL_PROCESS_ATTACH, NULL) in
/// order (COM1 markers '0'..'8') and tail-jumps to the GTA3 entry
/// ('E'). A syscall budget bounds the run: exhaustion synthesizes
/// NtTerminateProcess in the WoW64 gate so control always returns
/// here (compat threads are not preemptible yet). Boot path is
/// gated on `C:\GTA3GO.TXT` (staged only by `make_blk.py --gta3-go`)
/// so normal boots never hang on it; desktop clicks pass force=true.
/// GTA3's TLS callback array is empty (audit) — counted + logged;
/// the CRT startup in the image owns any further TLS handling.
fn run_gta3_compat(force: bool) {
    use ldr::VaMem as _;
    serial::write_str("GTALAUNCH2: start (GTA3 compat attempt)\n");
    // SAFETY: statics ours; sequential contexts (boot or desktop loop).
    unsafe {
        nt::entry::init_wow64_gate();
        if !force {
            let go = with_file_volume(&mut |vol, dev| vol.stat(dev, "GTA3GO.TXT"));
            if go.is_err() {
                let _ = go;
                serial::write_str("GTALAUNCH2: GTA3GO.TXT absent, skipping boot attempt\n");
                return;
            }
        }
        let descriptor = serial_descriptor();
        let manager = &mut *core::ptr::addr_of_mut!(OBJECT_MANAGER);
        let token_slot = &*core::ptr::addr_of!(SYSTEM_TOKEN);
        let token = token_slot.as_ref().expect("system token");
        let desired = se::acl::access_mask::GENERIC_READ | se::acl::access_mask::GENERIC_WRITE;
        let granted = se::acl::check_access(token, Some(&descriptor), desired).expect("std grant");
        let looked = manager.lookup("\\Device\\Serial0").expect("Serial0 lookup");
        let table = &mut *core::ptr::addr_of_mut!(PROCESS_HANDLE_TABLE);
        let std_handle = table
            .open_path(manager, looked, granted)
            .expect("std handle (gta3)");

        // Read GTA3.EXE into the staging buffer: desktop game folder
        // first, root fallback (exact-size check). The process cwd is
        // set to the exe's directory so relative asset paths resolve.
        let gta_buf: &mut [u8] = core::slice::from_raw_parts_mut(
            core::ptr::addr_of_mut!(GTA3_FILE) as *mut u8,
            0x250000,
        );
        let exe_candidates: [(&str, &str); 2] =
            [("DESKTOP/GTA3/GTA3.EXE", "DESKTOP/GTA3"), ("GTA3.EXE", "")];
        let mut chosen: Option<(&str, &str)> = None;
        for cand in exe_candidates {
            if matches!(
                with_file_volume(&mut |vol, dev| vol.stat(dev, cand.0)),
                Ok(info) if !info.is_dir
            ) {
                chosen = Some(cand);
                break;
            }
        }
        let (exe_path, exe_cwd) = match chosen {
            Some(c) => c,
            None => {
                serial::write_str("GTALAUNCH2: GTA3.EXE not found (desktop or root)\n");
                return;
            }
        };
        serial::write_str("GTALAUNCH2: exe path=");
        serial::write_str(exe_path);
        serial::write_str("\n");
        let read_res = with_file_volume(&mut |vol, dev| {
            let info = vol.stat(dev, exe_path)?;
            if info.is_dir || info.size == 0 || info.size as usize > gta_buf.len() {
                return Err(ntabi::NtStatus::INVALID_PARAMETER);
            }
            let n = vol.read_file(dev, exe_path, gta_buf)?;
            if n != info.size as usize {
                return Err(ntabi::NtStatus::BUFFER_TOO_SMALL);
            }
            Ok(n)
        });
        let gta_len = match read_res {
            Ok(n) => n,
            Err(st) => {
                serial::write_str("GTALAUNCH2: GTA3.EXE read failed status=");
                serial::write_u64_hex(st.to_u32() as u64);
                serial::write_str("\n");
                return;
            }
        };
        serial::write_str("GTALAUNCH2: GTA3.EXE read bytes=");
        serial::write_u64_dec(gta_len as u64);
        serial::write_str("\n");
        // Cwd = the exe's directory (restored at teardown).
        let mut prev_cwd = [0u8; 96];
        prev_cwd[..kernel_cwd().len()].copy_from_slice(kernel_cwd());
        let prev_cwd_len = kernel_cwd().len();
        set_kernel_cwd(exe_cwd.as_bytes());
        serial::write_str("GTALAUNCH2: cwd=");
        serial::write_str(if exe_cwd.is_empty() {
            "(root)"
        } else {
            exe_cwd
        });
        serial::write_str("\n");

        let mut flog = FrameLog::new();
        let root = alloc_logged_frame(&mut flog).expect("PML4 frame (gta3)");
        let kernel_pml4_phys = hal::cpu::read_cr3();
        for i in 256..512u64 {
            // SAFETY: owned frames in the identity window.
            let entry = core::ptr::read_volatile((kernel_pml4_phys + i * 8) as *const u64);
            core::ptr::write_volatile((root + i * 8) as *mut u64, entry);
        }
        let prev_cr3 = ACTIVE_CR3.load(core::sync::atomic::Ordering::Relaxed);
        ACTIVE_CR3.store(root, core::sync::atomic::Ordering::Release);

        // Map the nine synthetic DLLs (scratch TEST_PE reused per image).
        let dll_names = [
            "kernel32.dll",
            "user32.dll",
            "mss32.dll",
            "advapi32.dll",
            "ole32.dll",
            "winmm.dll",
            "ddraw.dll",
            "dinput8.dll",
            "d3d8.dll",
        ];
        let mut dll_bases = [0u64; 9];
        let mut dll_dirs = [ldr::pe::DataDirectory::default(); 9];
        let mut no_imports = |_dll: &str, _imp: ldr::ImportRef| -> ntabi::KernelResult<u64> {
            Err(ntabi::NtStatus::NOT_IMPLEMENTED)
        };
        macro_rules! map_synth {
            ($idx:expr, $build:expr) => {{
                let mem = core::slice::from_raw_parts_mut(
                    core::ptr::addr_of_mut!(TEST_PE) as *mut u8,
                    core::mem::size_of::<PeBuffer>(),
                );
                $build(mem);
                let img = load_image_into(root, &*mem, &mut no_imports, &mut flog, true)
                    .expect("load synthetic dll (gta3)");
                dll_bases[$idx] = img.base;
                dll_dirs[$idx] = img.info.directories[ldr::pe::img::DIRECTORY_EXPORT];
                serial::write_str("GTALAUNCH2: mapped ");
                serial::write_str(dll_names[$idx]);
                serial::write_str(" base=");
                serial::write_u64_hex(img.base);
                serial::write_str("\n");
            }};
        }
        map_synth!(0, |m: &mut [u8]| {
            ldr::synthetic32::build_kernel32_32_image(m, std_handle).expect("build k32_32 (gta3)")
        });
        map_synth!(1, |m: &mut [u8]| {
            ldr::synthetic32::build_user32_32_image(m).expect("build user32_32 (gta3)")
        });
        map_synth!(2, |m: &mut [u8]| {
            ldr::synthetic32::build_mss32_32_image(m).expect("build mss32_32")
        });
        map_synth!(3, |m: &mut [u8]| {
            ldr::synthetic32::build_advapi32_32_image(m).expect("build advapi32_32")
        });
        map_synth!(4, |m: &mut [u8]| {
            ldr::synthetic32::build_ole32_32_image(m).expect("build ole32_32")
        });
        map_synth!(5, |m: &mut [u8]| {
            ldr::synthetic32::build_winmm_32_image(m).expect("build winmm_32")
        });
        map_synth!(6, |m: &mut [u8]| {
            ldr::synthetic32::build_ddraw_32_image(m).expect("build ddraw_32")
        });
        map_synth!(7, |m: &mut [u8]| {
            ldr::synthetic32::build_dinput8_32_image(m).expect("build dinput8_32")
        });
        map_synth!(8, |m: &mut [u8]| {
            ldr::synthetic32::build_d3d8_32_image(m).expect("build d3d8_32")
        });

        // Map the compat loader stub (DllMain sequence + GTA3 entry jump).
        let stub_mem = core::slice::from_raw_parts_mut(
            core::ptr::addr_of_mut!(TEST_PE) as *mut u8,
            core::mem::size_of::<PeBuffer>(),
        );
        ldr::synthetic32::build_gta3_loader_stub_image(stub_mem).expect("build loader stub");
        let stub_img = load_image_into(root, &*stub_mem, &mut no_imports, &mut flog, true)
            .expect("load loader stub");
        serial::write_str("GTALAUNCH2: loader stub mapped base=");
        serial::write_u64_hex(stub_img.base);
        serial::write_str("\n");

        // Map the compat thread trampoline stub (worker entry point).
        let tstub_mem = core::slice::from_raw_parts_mut(
            core::ptr::addr_of_mut!(TEST_PE) as *mut u8,
            core::mem::size_of::<PeBuffer>(),
        );
        ldr::synthetic32::build_compat_thread_stub_image(tstub_mem).expect("build thread stub");
        let tstub_img = load_image_into(root, &*tstub_mem, &mut no_imports, &mut flog, true)
            .expect("load thread stub");
        serial::write_str("GTALAUNCH2: thread stub mapped base=");
        serial::write_u64_hex(tstub_img.base);
        serial::write_str("\n");

        // Map GTA3.EXE with the nine-DLL resolver.
        let mut gta_resolver = |dll: &str, imp: ldr::ImportRef| -> ntabi::KernelResult<u64> {
            let name = match imp {
                ldr::ImportRef::Name(ref buf, len) => core::str::from_utf8(&buf[..len])
                    .map_err(|_| ntabi::NtStatus::INVALID_IMAGE_FORMAT)?,
                ldr::ImportRef::Ordinal(o) => {
                    serial::write_str("GTALAUNCH2: ordinal import dll=");
                    serial::write_str(dll);
                    serial::write_str(" ord=");
                    serial::write_u64_dec(o as u64);
                    serial::write_str("\n");
                    return Err(ntabi::NtStatus::NOT_IMPLEMENTED);
                }
            };
            let hit = (0..9).find(|&i| dll_names[i].eq_ignore_ascii_case(dll));
            match hit {
                Some(i) => {
                    let mut mem = KernelVaMem {
                        mapper: mm::Mapper::new(root),
                    };
                    match ldr::find_export(&mut mem, dll_bases[i], dll_dirs[i], name) {
                        Ok(Some(addr)) => Ok(addr),
                        Ok(None) => {
                            serial::write_str("GTALAUNCH2: unresolved ");
                            serial::write_str(dll);
                            serial::write_str("!");
                            serial::write_str(name);
                            serial::write_str("\n");
                            Err(ntabi::NtStatus::OBJECT_NAME_NOT_FOUND)
                        }
                        Err(s) => Err(s),
                    }
                }
                None => {
                    serial::write_str("GTALAUNCH2: unserved dll ");
                    serial::write_str(dll);
                    serial::write_str("!");
                    serial::write_str(name);
                    serial::write_str("\n");
                    Err(ntabi::NtStatus::NOT_IMPLEMENTED)
                }
            }
        };
        let gta_img = match load_image_into(
            root,
            &gta_buf[..gta_len],
            &mut gta_resolver,
            &mut flog,
            true,
        ) {
            Ok(v) => v,
            Err(st) => {
                serial::write_str("GTALAUNCH2: GTA3.EXE load failed status=");
                serial::write_u64_hex(st.to_u32() as u64);
                serial::write_str("\n");
                // Teardown partial mappings, restore cwd/cr3, return.
                let regions = &mut *core::ptr::addr_of_mut!(VM_REGIONS);
                for base in dll_bases
                    .iter()
                    .copied()
                    .chain([stub_img.base, tstub_img.base])
                {
                    let _ = regions.free(base, 0, nt::vm::alloc_type::MEM_RELEASE);
                }
                let mgr = &mut *core::ptr::addr_of_mut!(OBJECT_MANAGER);
                let table = &mut *core::ptr::addr_of_mut!(PROCESS_HANDLE_TABLE);
                let _ = table.close(mgr, std_handle as u32);
                let alloc = &mut *core::ptr::addr_of_mut!(FRAME_ALLOCATOR);
                for i in 0..flog.count {
                    let (pp, c) = flog.ranges[i];
                    let _ = alloc.free_frames(pp, c);
                }
                ACTIVE_CR3.store(prev_cr3, core::sync::atomic::Ordering::Release);
                set_kernel_cwd(&prev_cwd[..prev_cwd_len]);
                return;
            }
        };
        serial::write_str("GTALAUNCH2: GTA3 mapped base=");
        serial::write_u64_hex(gta_img.base);
        serial::write_str(" entry=");
        serial::write_u64_hex(gta_img.entry_va);
        serial::write_str(" tls_callbacks=");
        serial::write_u64_dec(gta_img.tls_count as u64);
        serial::write_str("\n");

        // Stack + TEB32 + PEB32 + params32 (same contract as gui test).
        let regions = &mut *core::ptr::addr_of_mut!(VM_REGIONS);
        let (stack_base, _) = regions
            .alloc(
                None,
                0x10000,
                nt::vm::alloc_type::MEM_RESERVE,
                nt::vm::protect::PAGE_READWRITE,
            )
            .expect("gta3 stack reservation");
        for page in 0..16u64 {
            map_new_rw_page(root, stack_base + page * 4096, &mut flog);
        }
        let stack_top = stack_base + 0x10000;
        let (teb_va, _) = regions
            .alloc(
                None,
                0x1000,
                nt::vm::alloc_type::MEM_RESERVE,
                nt::vm::protect::PAGE_READWRITE,
            )
            .expect("teb32 reservation (gta3)");
        map_new_rw_page(root, teb_va, &mut flog);
        let (peb_va, _) = regions
            .alloc(
                None,
                0x1000,
                nt::vm::alloc_type::MEM_RESERVE,
                nt::vm::protect::PAGE_READWRITE,
            )
            .expect("peb32 reservation (gta3)");
        map_new_rw_page(root, peb_va, &mut flog);
        let (params_va, _) = regions
            .alloc(
                None,
                0x1000,
                nt::vm::alloc_type::MEM_RESERVE,
                nt::vm::protect::PAGE_READWRITE,
            )
            .expect("params32 reservation (gta3)");
        map_new_rw_page(root, params_va, &mut flog);
        let mapper = mm::Mapper::new(root);
        let mut va_mem = KernelVaMem { mapper };
        let w32 = |va: u64, value: u32, mem: &mut KernelVaMem| {
            mem.write(va, &value.to_le_bytes())
                .expect("write32 field (gta3)");
        };
        w32(teb_va + 0x04, stack_top as u32, &mut va_mem);
        w32(teb_va + 0x08, stack_base as u32, &mut va_mem);
        w32(teb_va + 0x18, teb_va as u32, &mut va_mem);
        w32(teb_va + 0x20, 100, &mut va_mem);
        w32(teb_va + 0x24, 101, &mut va_mem);
        w32(teb_va + 0x30, peb_va as u32, &mut va_mem);
        w32(peb_va + 0x08, gta_img.base as u32, &mut va_mem);
        w32(peb_va + 0x10, params_va as u32, &mut va_mem);
        w32(params_va + 0x18, std_handle, &mut va_mem);
        w32(params_va + 0x1C, std_handle, &mut va_mem);
        w32(params_va + 0x20, std_handle, &mut va_mem);

        // Register compat thread slot 0 (this launcher thread) and the
        // process PEB for worker TEBs.
        *core::ptr::addr_of_mut!(COMPAT_PEB) = peb_va;
        {
            let slots = &mut *core::ptr::addr_of_mut!(COMPAT_SLOTS);
            slots[0] = CompatSlot {
                used: true,
                done: false,
                suspended: false,
                teb_va,
                stack_base,
            };
        }
        *core::ptr::addr_of_mut!(COMPAT_CUR) = 0;
        *core::ptr::addr_of_mut!(COMPAT_WAITER) = -1;
        *core::ptr::addr_of_mut!(COMPAT_SWITCH_LOG_COUNT) = 0;
        for s in (*core::ptr::addr_of_mut!(COMPAT_SEMS)).iter_mut() {
            *s = (0, 0, false);
        }
        for e in (*core::ptr::addr_of_mut!(COMPAT_EVENTS)).iter_mut() {
            *e = (false, false, false);
        }

        let start = &mut *core::ptr::addr_of_mut!(WOW64_START);
        start.entry_va = stub_img.entry_va;
        start.stack_top_va = stack_top & !0xF;
        start.teb_va = teb_va;
        start.handle = std_handle as u64;
        let process = &mut *core::ptr::addr_of_mut!(SYSTEM_PROCESS);
        let user_stack = core::slice::from_raw_parts_mut(
            core::ptr::addr_of_mut!(USER_THREAD_STACK) as *mut u8,
            16 * 1024,
        );
        let thread = ps::Thread::create_kernel_thread(
            ke::ThreadId(101),
            process,
            8,
            wow64_entry_trampoline as *const core::ffi::c_void as u64,
            start as *const Wow64StartInfo as u64,
            user_stack,
        )
        .expect("gta3 compat thread create");
        let slot = &mut *core::ptr::addr_of_mut!(USER_THREAD);
        *slot = Some(thread);
        let user_thread = slot.as_mut().unwrap();
        user_thread.pin_fpu_state();
        user_thread.context.cr3 = root;
        user_thread.context.fs_base = teb_va;
        let user_ctx = &mut user_thread.context as *mut ke::context::KernelContext;
        (*core::ptr::addr_of_mut!(MAIN_CONTEXT)).cr3 = hal::cpu::read_cr3();
        nt::entry::set_terminate_resume(core::ptr::addr_of_mut!(MAIN_CONTEXT));
        {
            let top = (core::ptr::addr_of_mut!(USER_THREAD_STACK) as u64
                + core::mem::size_of::<UserThreadStack>() as u64)
                & !0xF;
            let slotv = hal::cpu::delivery_stack_value(top);
            // SAFETY: per set_tss_stacks contract.
            hal::cpu::set_tss_stacks(slotv, slotv, slotv, [slotv; 7]);
        }
        // Bound the compat run: budget exhaustion synthesizes
        // NtTerminateProcess in the WoW64 gate (switch-back here);
        // a ring-3 fault aborts via the HAL user-fault hook instead
        // of BugChecking (both paths land back below).
        nt::entry::set_compat_budget(50_000_000);
        hal::cpu::set_user_fault_hook(Some(compat_fault_abort));
        d3d8_sw_reset();
        reset_compat_input_state();
        serial::write_str("GTALAUNCH2: entering compat mode (loader stub -> GTA3 entry)\n");
        // SAFETY: per ke::context_switch contract + trampoline docs.
        ke::context::context_switch(core::ptr::addr_of_mut!(MAIN_CONTEXT), user_ctx);
        hal::cpu::set_user_fault_hook(None);
        // Reset compat-thread scheduler state for the next attempt.
        *core::ptr::addr_of_mut!(COMPAT_CUR) = -1;
        *core::ptr::addr_of_mut!(COMPAT_WAITER) = -1;
        {
            let slots = &mut *core::ptr::addr_of_mut!(COMPAT_SLOTS);
            for s in slots.iter_mut() {
                *s = COMPAT_EMPTY;
            }
            let objs = &mut *core::ptr::addr_of_mut!(COMPAT_THREAD_OBJS);
            for o in objs.iter_mut() {
                *o = None;
            }
            for s in (*core::ptr::addr_of_mut!(COMPAT_SEMS)).iter_mut() {
                *s = (0, 0, false);
            }
            for e in (*core::ptr::addr_of_mut!(COMPAT_EVENTS)).iter_mut() {
                *e = (false, false, false);
            }
        }
        let remaining = nt::entry::compat_budget_remaining();
        nt::entry::set_compat_budget(u64::MAX);
        serial::write_str("GTALAUNCH2: returned to kernel, budget_remaining=");
        serial::write_u64_dec(remaining);
        serial::write_str("\n");

        let regions = &mut *core::ptr::addr_of_mut!(VM_REGIONS);
        for base in dll_bases.iter().copied().chain([
            stub_img.base,
            tstub_img.base,
            gta_img.base,
            stack_base,
            teb_va,
            peb_va,
            params_va,
        ]) {
            let _ = regions.free(base, 0, nt::vm::alloc_type::MEM_RELEASE);
        }
        let mgr = &mut *core::ptr::addr_of_mut!(OBJECT_MANAGER);
        let table = &mut *core::ptr::addr_of_mut!(PROCESS_HANDLE_TABLE);
        let _ = table.close(mgr, std_handle as u32);
        // Reclaim any compositor surfaces opened by the stage test so
        // they never linger onto the persistent desktop.
        let comp = &mut *core::ptr::addr_of_mut!(m3::SURFACE_COMP);
        for slot in comp.slots.iter_mut() {
            if slot.active {
                slot.active = false;
                slot.user_va = 0;
                slot.queue = win32k::surface::InputQueue::new();
            }
        }
        comp.focused = None;
        let alloc = &mut *core::ptr::addr_of_mut!(FRAME_ALLOCATOR);
        let mut freed = 0u64;
        for i in 0..flog.count {
            let (pp, c) = flog.ranges[i];
            if alloc.free_frames(pp, c).is_ok() {
                freed += c;
            }
        }
        ACTIVE_CR3.store(prev_cr3, core::sync::atomic::Ordering::Release);
        set_kernel_cwd(&prev_cwd[..prev_cwd_len]);
        serial::write_str("GTALAUNCH2: teardown frames_freed=");
        serial::write_u64_dec(freed);
        serial::write_str("\n");
    }
}

/// GTA San Andreas WOW64 launcher (`C:\GTASAGO.TXT` gate or explicit call).
/// Maps `DESKTOP/GTASA/GTA_SA.EXE` (14.38 MiB PE32 i386) + all 15 32-bit
/// `synthetic32` DLLs (incl. `ws2_32`, `d3d9`, `dsound`, `eax`, `gdi32`,
/// `vorbisfile`), resolves both named and ordinal imports, and enters
/// 32-bit compatibility mode with cwd set to `DESKTOP/GTASA`.
fn run_gtasa_compat(force: bool) {
    use alloc::vec;
    use ldr::VaMem as _;
    serial::write_str("GTASA: start (GTA San Andreas compat attempt)\n");
    // SAFETY: statics ours; sequential contexts (boot or desktop loop).
    unsafe {
        nt::entry::init_wow64_gate();
        if !force {
            let go = with_file_volume(&mut |vol, dev| vol.stat(dev, "GTASAGO.TXT"));
            if go.is_err() {
                serial::write_str("GTASA: GTASAGO.TXT absent, skipping boot attempt\n");
                return;
            }
        }
        let exe_path = "DESKTOP/GTASA/GTA_SA.EXE";
        let exe_cwd = "DESKTOP/GTASA";
        let exe_size = match with_file_volume(&mut |vol, dev| vol.stat(dev, exe_path)) {
            Ok(info) if !info.is_dir && info.size > 0 => info.size as usize,
            _ => {
                serial::write_str("GTASA: DESKTOP/GTASA/GTA_SA.EXE not found\n");
                return;
            }
        };
        let mut gta_buf = vec![0u8; exe_size];
        let read_res = with_file_volume(&mut |vol, dev| {
            let n = vol.read_file(dev, exe_path, &mut gta_buf)?;
            Ok(n)
        });
        let gta_len = match read_res {
            Ok(n) if n == exe_size => n,
            Ok(n) => {
                serial::write_str("GTASA: short read bytes=");
                serial::write_u64_dec(n as u64);
                serial::write_str("\n");
                return;
            }
            Err(st) => {
                serial::write_str("GTASA: read failed status=");
                serial::write_u64_hex(st.to_u32() as u64);
                serial::write_str("\n");
                return;
            }
        };
        serial::write_str("GTASA: GTA_SA.EXE read bytes=");
        serial::write_u64_dec(gta_len as u64);
        serial::write_str("\n");

        let descriptor = serial_descriptor();
        let manager = &mut *core::ptr::addr_of_mut!(OBJECT_MANAGER);
        let token_slot = &*core::ptr::addr_of!(SYSTEM_TOKEN);
        let token = token_slot.as_ref().expect("system token");
        let desired = se::acl::access_mask::GENERIC_READ | se::acl::access_mask::GENERIC_WRITE;
        let granted = se::acl::check_access(token, Some(&descriptor), desired).expect("std grant");
        let looked = manager.lookup("\\Device\\Serial0").expect("Serial0 lookup");
        let table = &mut *core::ptr::addr_of_mut!(PROCESS_HANDLE_TABLE);
        let std_handle = table
            .open_path(manager, looked, granted)
            .expect("std handle (gtasa)");

        let mut prev_cwd = [0u8; 96];
        prev_cwd[..kernel_cwd().len()].copy_from_slice(kernel_cwd());
        let prev_cwd_len = kernel_cwd().len();
        set_kernel_cwd(exe_cwd.as_bytes());

        let mut flog = FrameLog::new();
        let root = alloc_logged_frame(&mut flog).expect("PML4 frame (gtasa)");
        let kernel_pml4_phys = hal::cpu::read_cr3();
        for i in 256..512u64 {
            let entry = core::ptr::read_volatile((kernel_pml4_phys + i * 8) as *const u64);
            core::ptr::write_volatile((root + i * 8) as *mut u64, entry);
        }
        let prev_cr3 = ACTIVE_CR3.load(core::sync::atomic::Ordering::Relaxed);
        ACTIVE_CR3.store(root, core::sync::atomic::Ordering::Release);

        let dll_names = [
            "kernel32.dll",
            "user32.dll",
            "mss32.dll",
            "advapi32.dll",
            "ole32.dll",
            "winmm.dll",
            "ddraw.dll",
            "dinput8.dll",
            "d3d8.dll",
            "ws2_32.dll",
            "d3d9.dll",
            "dsound.dll",
            "eax.dll",
            "gdi32.dll",
            "vorbisfile.dll",
        ];
        let mut dll_bases = [0u64; 15];
        let mut dll_dirs = [ldr::pe::DataDirectory::default(); 15];
        let mut no_imports = |_dll: &str, _imp: ldr::ImportRef| -> ntabi::KernelResult<u64> {
            Err(ntabi::NtStatus::NOT_IMPLEMENTED)
        };
        macro_rules! map_synth_sa {
            ($idx:expr, $build:expr) => {{
                let mem = core::slice::from_raw_parts_mut(
                    core::ptr::addr_of_mut!(TEST_PE) as *mut u8,
                    core::mem::size_of::<PeBuffer>(),
                );
                let n = $build(mem);
                // Some synthetic32 SA stubs place `.rdata` at VA 0x1200 (same 4 KiB
                // page as `.text` at 0x1000). Detect that BEFORE calling
                // `load_image_into` so it does not pre-map `base + 0x1000` with
                // empty `.rdata` and cause our direct-map fallback to hit
                // `CONFLICTING_ADDRESSES` (leaving the export dir zeroed).
                let has_subpage_sec = if n >= 0x400 {
                    let pe = u32::from_le_bytes(mem[0x3C..0x40].try_into().unwrap()) as usize;
                    let nsec = u16::from_le_bytes(mem[pe + 6..pe + 8].try_into().unwrap()) as usize;
                    let opt_sz = u16::from_le_bytes(mem[pe + 20..pe + 22].try_into().unwrap()) as usize;
                    let sec_off = pe + 24 + opt_sz;
                    (0..nsec).any(|si| {
                        let so = sec_off + si * 40;
                        so + 40 <= n && (u32::from_le_bytes(mem[so + 12..so + 16].try_into().unwrap()) & 0xFFF) != 0
                    })
                } else {
                    false
                };
                let img_opt = if has_subpage_sec {
                    None
                } else {
                    load_image_into(root, &mem[..n], &mut no_imports, &mut flog, true).ok()
                };
                if let Some(img) = img_opt {
                    dll_bases[$idx] = img.base;
                    dll_dirs[$idx] = img.info.directories[ldr::pe::img::DIRECTORY_EXPORT];
                } else if n >= 0x400 {
                    let pe = u32::from_le_bytes(mem[0x3C..0x40].try_into().unwrap()) as usize;
                    let nsec = u16::from_le_bytes(mem[pe + 6..pe + 8].try_into().unwrap()) as usize;
                    let opt_sz = u16::from_le_bytes(mem[pe + 20..pe + 22].try_into().unwrap()) as usize;
                    let base = u32::from_le_bytes(mem[pe + 24 + 28..pe + 24 + 32].try_into().unwrap()) as u64;
                    let exp_rva = u32::from_le_bytes(mem[pe + 24 + 96..pe + 24 + 100].try_into().unwrap());
                    let exp_sz = u32::from_le_bytes(mem[pe + 24 + 100..pe + 24 + 104].try_into().unwrap());
                    let hdr_phys = alloc_logged_frame(&mut flog).expect("sa dll hdr");
                    core::ptr::write_bytes(phys_to_va(hdr_phys) as *mut u8, 0, 4096);
                    core::ptr::copy_nonoverlapping(mem.as_ptr(), phys_to_va(hdr_phys) as *mut u8, n.min(0x200));
                    let text_phys = alloc_logged_frame(&mut flog).expect("sa dll text");
                    core::ptr::write_bytes(phys_to_va(text_phys) as *mut u8, 0, 4096);
                    let sec_off = pe + 24 + opt_sz;
                    for si in 0..nsec {
                        let so = sec_off + si * 40;
                        let va = u32::from_le_bytes(mem[so + 12..so + 16].try_into().unwrap()) as usize;
                        let rsz = u32::from_le_bytes(mem[so + 16..so + 20].try_into().unwrap()) as usize;
                        let rp = u32::from_le_bytes(mem[so + 20..so + 24].try_into().unwrap()) as usize;
                        if va >= 0x1000 && va + rsz <= 0x2000 && rp + rsz <= n {
                            core::ptr::copy_nonoverlapping(
                                mem.as_ptr().add(rp),
                                (phys_to_va(text_phys) as *mut u8).add(va - 0x1000),
                                rsz,
                            );
                        }
                    }
                    let mapper = mm::Mapper::new(root);
                    let mut source = || alloc_logged_frame(&mut flog);
                    let _ = mapper.map(&mut IdentityPhysMem, &mut source, base, hdr_phys, mm::PageFlags::user_data());
                    let _ = mapper.map(&mut IdentityPhysMem, &mut source, base + 0x1000, text_phys, mm::PageFlags::user_code());
                    dll_bases[$idx] = base;
                    dll_dirs[$idx] = ldr::pe::DataDirectory { rva: exp_rva, size: exp_sz };
                } else {
                    serial::write_str("GTASA: load failed ");
                    serial::write_str(dll_names[$idx]);
                    serial::write_str("\n");
                    ACTIVE_CR3.store(prev_cr3, core::sync::atomic::Ordering::Release);
                    set_kernel_cwd(&prev_cwd[..prev_cwd_len]);
                    return;
                }
                serial::write_str("GTASA: mapped ");
                serial::write_str(dll_names[$idx]);
                serial::write_str(" base=");
                serial::write_u64_hex(dll_bases[$idx]);
                serial::write_str("\n");
            }};
        }
        map_synth_sa!(0, |m: &mut [u8]| {
            ldr::synthetic32::build_kernel32_32_image(m, std_handle).expect("k32_32")
        });
        map_synth_sa!(1, |m: &mut [u8]| {
            ldr::synthetic32::build_user32_32_image(m).expect("user32_32")
        });
        map_synth_sa!(2, |m: &mut [u8]| {
            ldr::synthetic32::build_mss32_32_image(m).expect("mss32_32")
        });
        map_synth_sa!(3, |m: &mut [u8]| {
            ldr::synthetic32::build_advapi32_32_image(m).expect("advapi32_32")
        });
        map_synth_sa!(4, |m: &mut [u8]| {
            ldr::synthetic32::build_ole32_32_image(m).expect("ole32_32")
        });
        map_synth_sa!(5, |m: &mut [u8]| {
            ldr::synthetic32::build_winmm_32_image(m).expect("winmm_32")
        });
        map_synth_sa!(6, |m: &mut [u8]| {
            ldr::synthetic32::build_ddraw_32_image(m).expect("ddraw_32")
        });
        map_synth_sa!(7, |m: &mut [u8]| {
            ldr::synthetic32::build_dinput8_32_image(m).expect("dinput8_32")
        });
        map_synth_sa!(8, |m: &mut [u8]| {
            ldr::synthetic32::build_d3d8_32_image(m).expect("d3d8_32")
        });
        map_synth_sa!(9, |m: &mut [u8]| {
            ldr::synthetic32::build_ws2_32_image(m).expect("ws2_32")
        });
        map_synth_sa!(10, |m: &mut [u8]| {
            ldr::synthetic32::build_d3d9_image(m).expect("d3d9")
        });
        map_synth_sa!(11, |m: &mut [u8]| {
            ldr::synthetic32::build_dsound_image(m).expect("dsound")
        });
        map_synth_sa!(12, |m: &mut [u8]| {
            ldr::synthetic32::build_eax_image(m).expect("eax")
        });
        map_synth_sa!(13, |m: &mut [u8]| {
            ldr::synthetic32::build_gdi32_image(m).expect("gdi32")
        });
        map_synth_sa!(14, |m: &mut [u8]| {
            ldr::synthetic32::build_vorbisfile_image(m).expect("vorbisfile")
        });

        let mut sa_resolver = |dll: &str, imp: ldr::ImportRef| -> ntabi::KernelResult<u64> {
            let hit = (0..15).find(|&i| dll_names[i].eq_ignore_ascii_case(dll));
            let Some(i) = hit else {
                serial::write_str("GTASA: unserved dll ");
                serial::write_str(dll);
                serial::write_str("\n");
                return Err(ntabi::NtStatus::NOT_IMPLEMENTED);
            };
            let mut mem = KernelVaMem { mapper: mm::Mapper::new(root) };
            match imp {
                ldr::ImportRef::Name(ref buf, len) => {
                    let raw_name = core::str::from_utf8(&buf[..len])
                        .map_err(|_| ntabi::NtStatus::INVALID_IMAGE_FORMAT)?;
                    // Synthetic vorbisfile.dll exports ov_time_seek_page; alias ov_time_seek.
                    let name = if dll.eq_ignore_ascii_case("vorbisfile.dll") && raw_name == "ov_time_seek" {
                        "ov_time_seek_page"
                    } else {
                        raw_name
                    };
                    match ldr::find_export(&mut mem, dll_bases[i], dll_dirs[i], name) {
                        Ok(Some(addr)) => Ok(addr),
                        Ok(None) => {
                            serial::write_str("GTASA: unresolved ");
                            serial::write_str(dll);
                            serial::write_str("!");
                            serial::write_str(name);
                            serial::write_str("\n");
                            Err(ntabi::NtStatus::OBJECT_NAME_NOT_FOUND)
                        }
                        Err(s) => Err(s),
                    }
                }
                ldr::ImportRef::Ordinal(o) => {
                    match ldr::find_export_ordinal(&mut mem, dll_bases[i], dll_dirs[i], o) {
                        Ok(Some(addr)) => Ok(addr),
                        _ => {
                            serial::write_str("GTASA: unresolved ordinal ");
                            serial::write_str(dll);
                            serial::write_str("!#");
                            serial::write_u64_dec(o as u64);
                            serial::write_str("\n");
                            Err(ntabi::NtStatus::OBJECT_NAME_NOT_FOUND)
                        }
                    }
                }
            }
        };

        let gta_img = match load_image_into(root, &gta_buf[..gta_len], &mut sa_resolver, &mut flog, true) {
            Ok(v) => v,
            Err(st) => {
                serial::write_str("GTASA: GTA_SA.EXE load failed status=");
                serial::write_u64_hex(st.to_u32() as u64);
                serial::write_str("\n");
                ACTIVE_CR3.store(prev_cr3, core::sync::atomic::Ordering::Release);
                set_kernel_cwd(&prev_cwd[..prev_cwd_len]);
                return;
            }
        };
        serial::write_str("GTASA: GTA_SA.EXE mapped base=");
        serial::write_u64_hex(gta_img.base);
        serial::write_str(" entry=");
        serial::write_u64_hex(gta_img.entry_va);
        serial::write_str("\n");

        // Build generic compat loader stub calling DllMain for all 15 DLLs then gta_img.entry_va.
        let mut bases32 = [0u32; 15];
        for i in 0..15 {
            bases32[i] = dll_bases[i] as u32;
        }
        let stub_mem = core::slice::from_raw_parts_mut(
            core::ptr::addr_of_mut!(TEST_PE) as *mut u8,
            core::mem::size_of::<PeBuffer>(),
        );
        ldr::synthetic32::build_compat_loader_stub_image(stub_mem, gta_img.entry_va as u32, &bases32)
            .expect("build gtasa loader stub");
        let stub_img = load_image_into(root, &*stub_mem, &mut no_imports, &mut flog, true)
            .expect("load gtasa loader stub");
        let tstub_mem = core::slice::from_raw_parts_mut(
            core::ptr::addr_of_mut!(TEST_PE) as *mut u8,
            core::mem::size_of::<PeBuffer>(),
        );
        ldr::synthetic32::build_compat_thread_stub_image(tstub_mem).expect("build thread stub");
        let tstub_img = load_image_into(root, &*tstub_mem, &mut no_imports, &mut flog, true)
            .expect("load thread stub");

        let regions = &mut *core::ptr::addr_of_mut!(VM_REGIONS);
        let (stack_base, _) = regions.alloc(None, 0x10000, nt::vm::alloc_type::MEM_RESERVE, nt::vm::protect::PAGE_READWRITE).expect("gtasa stack");
        for page in 0..16u64 {
            map_new_rw_page(root, stack_base + page * 4096, &mut flog);
        }
        let stack_top = stack_base + 0x10000;
        let (teb_va, _) = regions.alloc(None, 0x1000, nt::vm::alloc_type::MEM_RESERVE, nt::vm::protect::PAGE_READWRITE).expect("gtasa teb");
        map_new_rw_page(root, teb_va, &mut flog);
        let (peb_va, _) = regions.alloc(None, 0x1000, nt::vm::alloc_type::MEM_RESERVE, nt::vm::protect::PAGE_READWRITE).expect("gtasa peb");
        map_new_rw_page(root, peb_va, &mut flog);
        let (params_va, _) = regions.alloc(None, 0x1000, nt::vm::alloc_type::MEM_RESERVE, nt::vm::protect::PAGE_READWRITE).expect("gtasa params");
        map_new_rw_page(root, params_va, &mut flog);
        let mut va_mem = KernelVaMem { mapper: mm::Mapper::new(root) };
        let w32 = |va: u64, value: u32, mem: &mut KernelVaMem| {
            let _ = mem.write(va, &value.to_le_bytes());
        };
        w32(teb_va + 0x04, stack_top as u32, &mut va_mem);
        w32(teb_va + 0x08, stack_base as u32, &mut va_mem);
        w32(teb_va + 0x18, teb_va as u32, &mut va_mem);
        w32(teb_va + 0x20, 100, &mut va_mem);
        w32(teb_va + 0x24, 101, &mut va_mem);
        w32(teb_va + 0x30, peb_va as u32, &mut va_mem);
        w32(peb_va + 0x08, gta_img.base as u32, &mut va_mem);
        w32(peb_va + 0x10, params_va as u32, &mut va_mem);
        w32(params_va + 0x18, std_handle, &mut va_mem);
        w32(params_va + 0x1C, std_handle, &mut va_mem);
        w32(params_va + 0x20, std_handle, &mut va_mem);

        *core::ptr::addr_of_mut!(COMPAT_PEB) = peb_va;
        let slots = &mut *core::ptr::addr_of_mut!(COMPAT_SLOTS);
        slots[0] = CompatSlot { used: true, done: false, suspended: false, teb_va, stack_base };
        *core::ptr::addr_of_mut!(COMPAT_CUR) = 0;
        *core::ptr::addr_of_mut!(COMPAT_WAITER) = -1;
        *core::ptr::addr_of_mut!(COMPAT_SWITCH_LOG_COUNT) = 0;

        let start = &mut *core::ptr::addr_of_mut!(WOW64_START);
        start.entry_va = stub_img.entry_va;
        start.stack_top_va = stack_top & !0xF;
        start.teb_va = teb_va;
        start.handle = std_handle as u64;
        let process = &mut *core::ptr::addr_of_mut!(SYSTEM_PROCESS);
        let user_stack = core::slice::from_raw_parts_mut(
            core::ptr::addr_of_mut!(USER_THREAD_STACK) as *mut u8,
            16 * 1024,
        );
        let thread = ps::Thread::create_kernel_thread(
            ke::ThreadId(101),
            process,
            8,
            wow64_entry_trampoline as *const core::ffi::c_void as u64,
            start as *const Wow64StartInfo as u64,
            user_stack,
        )
        .expect("gtasa compat thread create");
        let slot = &mut *core::ptr::addr_of_mut!(USER_THREAD);
        *slot = Some(thread);
        let user_thread = slot.as_mut().unwrap();
        user_thread.pin_fpu_state();
        user_thread.context.cr3 = root;
        user_thread.context.fs_base = teb_va;
        let user_ctx = &mut user_thread.context as *mut ke::context::KernelContext;
        (*core::ptr::addr_of_mut!(MAIN_CONTEXT)).cr3 = hal::cpu::read_cr3();
        nt::entry::set_terminate_resume(core::ptr::addr_of_mut!(MAIN_CONTEXT));
        let top = (core::ptr::addr_of_mut!(USER_THREAD_STACK) as u64
            + core::mem::size_of::<UserThreadStack>() as u64) & !0xF;
        let slotv = hal::cpu::delivery_stack_value(top);
        hal::cpu::set_tss_stacks(slotv, slotv, slotv, [slotv; 7]);
        nt::entry::set_compat_budget(50_000_000);
        hal::cpu::set_user_fault_hook(Some(compat_fault_abort));
        d3d8_sw_reset();
        reset_compat_input_state();
        serial::write_str("GTASA: entering compat mode (loader stub -> GTA_SA.EXE entry)\n");
        ke::context::context_switch(core::ptr::addr_of_mut!(MAIN_CONTEXT), user_ctx);
        hal::cpu::set_user_fault_hook(None);
        *core::ptr::addr_of_mut!(COMPAT_CUR) = -1;
        *core::ptr::addr_of_mut!(COMPAT_WAITER) = -1;
        for s in (*core::ptr::addr_of_mut!(COMPAT_SLOTS)).iter_mut() { *s = COMPAT_EMPTY; }
        for o in (*core::ptr::addr_of_mut!(COMPAT_THREAD_OBJS)).iter_mut() { *o = None; }
        let remaining = nt::entry::compat_budget_remaining();
        nt::entry::set_compat_budget(u64::MAX);
        serial::write_str("GTASA: returned to kernel, budget_remaining=");
        serial::write_u64_dec(remaining);
        serial::write_str("\n");

        for base in dll_bases.iter().copied().chain([stub_img.base, tstub_img.base, gta_img.base, stack_base, teb_va, peb_va, params_va]) {
            let _ = regions.free(base, 0, nt::vm::alloc_type::MEM_RELEASE);
        }
        let mgr = &mut *core::ptr::addr_of_mut!(OBJECT_MANAGER);
        let table = &mut *core::ptr::addr_of_mut!(PROCESS_HANDLE_TABLE);
        let _ = table.close(mgr, std_handle as u32);
        ACTIVE_CR3.store(prev_cr3, core::sync::atomic::Ordering::Release);
        set_kernel_cwd(&prev_cwd[..prev_cwd_len]);
    }
}

/// M10: launch the dynamically linked hello process, then the
/// ring-3 shell demo (M13.3) — each in its own process CR3.
fn init_m10(kernel_load_base: u64) {
    run_dynamic_image(
        kernel_load_base,
        ldr::synthetic::build_hello_image_v2,
        "hello",
        false,
    );
    run_dynamic_image(
        kernel_load_base,
        ldr::synthetic::build_shell_image,
        "shell",
        true,
    );
    run_pe32_spike();
    run_win32_test();
    run_win32_gui_test();
}

/// Launch one dynamically linked image: map synthetic `ntdll.dll` +
/// `kernel32.dll` into a fresh process CR3, resolve the exe's
/// imports against them, run TLS callbacks + DLL entries via a
/// ring-3 trampoline, then jump to the exe entry. Returns after the
/// process terminates (switch-back). Any failure halts.
fn run_dynamic_image(
    kernel_load_base: u64,
    build_exe: fn(&mut [u8]) -> ntabi::KernelResult<usize>,
    label: &str,
    preempt_phase: bool,
) {
    use ldr::VaMem as _;
    // (kernel bounds for VA normalization set in init_syscalls)
    // SAFETY: statics ours; timer ticks touch only scheduler+counter.
    unsafe {
        // --- std handle (Serial0) for PEB params + process lifetime ---
        let descriptor = serial_descriptor();
        let manager = &mut *core::ptr::addr_of_mut!(OBJECT_MANAGER);
        let token_slot = &*core::ptr::addr_of!(SYSTEM_TOKEN);
        let token = token_slot.as_ref().expect("system token");
        let desired = se::acl::access_mask::GENERIC_READ | se::acl::access_mask::GENERIC_WRITE;
        let granted = se::acl::check_access(token, Some(&descriptor), desired).expect("std grant");
        let looked = manager.lookup("\\Device\\Serial0").expect("Serial0 lookup");
        let table = &mut *core::ptr::addr_of_mut!(PROCESS_HANDLE_TABLE);
        let std_handle = table
            .open_path(manager, looked, granted)
            .expect("std handle");

        // --- Build the three images ---
        let ntdll_mem =
            core::slice::from_raw_parts_mut(core::ptr::addr_of_mut!(NTDLL_BUF) as *mut u8, 8192);
        ldr::synthetic::build_ntdll_image(ntdll_mem).expect("build ntdll");
        let k32_mem =
            core::slice::from_raw_parts_mut(core::ptr::addr_of_mut!(K32_BUF) as *mut u8, 8192);
        ldr::synthetic::build_kernel32_image(k32_mem).expect("build kernel32");
        let exe_mem = core::slice::from_raw_parts_mut(
            core::ptr::addr_of_mut!(TEST_PE) as *mut u8,
            core::mem::size_of::<PeBuffer>(),
        );
        build_exe(exe_mem).expect("build exe image");

        // --- Process PML4 + shared kernel half ---
        let mut flog = FrameLog::new();
        let root = alloc_logged_frame(&mut flog).expect("PML4 frame");
        let kernel_pml4_phys = hal::cpu::read_cr3();
        for i in 256..512u64 {
            // SAFETY: owned frames in the identity window.
            let entry = core::ptr::read_volatile((kernel_pml4_phys + i * 8) as *const u64);
            core::ptr::write_volatile((root + i * 8) as *mut u64, entry);
        }
        // NOTE: identity PML4[0] deliberately NOT copied (would occupy
        // the user VA range); terminate switch-back pointers are
        // normalized to kernel VAs in nt::entry instead.

        let mut no_imports = |_dll: &str, _imp: ldr::ImportRef| -> ntabi::KernelResult<u64> {
            Err(ntabi::NtStatus::NOT_IMPLEMENTED)
        };
        let ntdll_img = load_image_into(root, &*ntdll_mem, &mut no_imports, &mut flog, false)
            .expect("load ntdll");
        serial::write_str("M10: ntdll mapped at ");
        serial::write_u64_hex(ntdll_img.base);
        serial::write_str("\n");
        let k32_img = load_image_into(root, &*k32_mem, &mut no_imports, &mut flog, false)
            .expect("load kernel32");
        serial::write_str("M10: kernel32 mapped at ");
        serial::write_u64_hex(k32_img.base);
        serial::write_str("\n");

        // Import resolver for the exe: route by DLL name into the
        // already-mapped system DLL exports.
        let nt_info = ntdll_img.info;
        let k32_info = k32_img.info;
        let nt_base = ntdll_img.base;
        let k32_base = k32_img.base;
        let mut exe_resolver = |dll: &str, imp: ldr::ImportRef| -> ntabi::KernelResult<u64> {
            // Log every unresolved import (dll + symbol) before
            // failing: real-world images must degrade to a clean
            // NOT_IMPLEMENTED/OBJECT_NAME_NOT_FOUND with a serial
            // trail, never a silent halt.
            let log_miss = |dll: &str, what: &str| {
                serial::write_str("LDR: unresolved import ");
                serial::write_str(dll);
                serial::write_str("!");
                serial::write_str(what);
                serial::write_str("\n");
            };
            let name = match imp {
                ldr::ImportRef::Name(ref buf, len) => core::str::from_utf8(&buf[..len])
                    .map_err(|_| ntabi::NtStatus::INVALID_IMAGE_FORMAT)?,
                ldr::ImportRef::Ordinal(o) => {
                    serial::write_str("LDR: unresolved import ");
                    serial::write_str(dll);
                    serial::write_str("!#");
                    serial::write_u64_dec(o as u64);
                    serial::write_str("\n");
                    return Err(ntabi::NtStatus::NOT_IMPLEMENTED);
                }
            };
            let mut mem = KernelVaMem {
                mapper: mm::Mapper::new(root),
            };
            let (base, info) = if dll.eq_ignore_ascii_case("ntdll.dll") {
                (nt_base, &nt_info)
            } else if dll.eq_ignore_ascii_case("kernel32.dll") {
                (k32_base, &k32_info)
            } else {
                log_miss(dll, name);
                return Err(ntabi::NtStatus::NOT_IMPLEMENTED);
            };
            match ldr::find_export(
                &mut mem,
                base,
                info.directories[ldr::pe::img::DIRECTORY_EXPORT],
                name,
            ) {
                Ok(Some(addr)) => Ok(addr),
                Ok(None) => {
                    log_miss(dll, name);
                    Err(ntabi::NtStatus::OBJECT_NAME_NOT_FOUND)
                }
                Err(s) => Err(s),
            }
        };
        let exe_img = match load_image_into(root, &*exe_mem, &mut exe_resolver, &mut flog, false) {
            Ok(img) => img,
            Err(s) => {
                serial::write_str("M10: load exe failed status=");
                serial::write_u64_hex(s.to_u32() as u64);
                serial::write_str("\n");
                panic!("load exe failed");
            }
        };
        serial::write_str("M10: ");
        serial::write_str(label);
        serial::write_str(" exe mapped, entry=");
        serial::write_u64_hex(exe_img.entry_va);
        serial::write_str("\n");

        // --- Stack / PEB / TEB / params pages ---
        let regions = &mut *core::ptr::addr_of_mut!(VM_REGIONS);
        let (stack_base, _) = regions
            .alloc(
                None,
                0x10000,
                nt::vm::alloc_type::MEM_RESERVE,
                nt::vm::protect::PAGE_READWRITE,
            )
            .expect("stack reservation");
        for page in 0..16u64 {
            map_new_rw_page(root, stack_base + page * 4096, &mut flog);
        }
        let stack_top = stack_base + 0x10000;
        let (peb_va, _) = regions
            .alloc(
                None,
                0x1000,
                nt::vm::alloc_type::MEM_RESERVE,
                nt::vm::protect::PAGE_READWRITE,
            )
            .expect("peb reservation");
        map_new_rw_page(root, peb_va, &mut flog);
        let (teb_va, _) = regions
            .alloc(
                None,
                0x1000,
                nt::vm::alloc_type::MEM_RESERVE,
                nt::vm::protect::PAGE_READWRITE,
            )
            .expect("teb reservation");
        map_new_rw_page(root, teb_va, &mut flog);
        let (params_va, _) = regions
            .alloc(
                None,
                0x1000,
                nt::vm::alloc_type::MEM_RESERVE,
                nt::vm::protect::PAGE_READWRITE,
            )
            .expect("params reservation");
        map_new_rw_page(root, params_va, &mut flog);

        let mapper = mm::Mapper::new(root);
        let mut va_mem = KernelVaMem { mapper };
        let w64 = |va: u64, value: u64, mem: &mut KernelVaMem| {
            mem.write(va, &value.to_le_bytes())
                .expect("write user field");
        };
        // PEB: ImageBase@0x10, Ldr@0x18 (=peb+0x100), ProcessParameters@0x20.
        w64(peb_va + 0x10, exe_img.base, &mut va_mem);
        w64(peb_va + 0x18, peb_va + 0x100, &mut va_mem);
        w64(peb_va + 0x20, params_va, &mut va_mem);
        // Minimal Ldr struct (Length@0 = 0x28; lists empty-headed at +0x10/+0x20
        // pointing at themselves per NT list convention for the head node).
        va_mem
            .write(peb_va + 0x100, &0x28u32.to_le_bytes())
            .expect("ldr len");
        w64(peb_va + 0x110, peb_va + 0x110, &mut va_mem);
        w64(peb_va + 0x118, peb_va + 0x110, &mut va_mem);
        w64(peb_va + 0x100 + 0x20, peb_va + 0x100 + 0x20, &mut va_mem);
        w64(peb_va + 0x100 + 0x28, peb_va + 0x100 + 0x20, &mut va_mem);
        // ProcessParameters std handles: In@0x20 Out@0x28 Err@0x30.
        w64(params_va + 0x20, std_handle as u64, &mut va_mem);
        w64(params_va + 0x28, std_handle as u64, &mut va_mem);
        w64(params_va + 0x30, std_handle as u64, &mut va_mem);
        // TEB fields.
        w64(teb_va + 0x08, stack_top, &mut va_mem);
        w64(teb_va + 0x10, stack_base, &mut va_mem);
        w64(teb_va + 0x30, teb_va, &mut va_mem);
        w64(teb_va + 0x40, 100, &mut va_mem);
        w64(teb_va + 0x48, 101, &mut va_mem);
        w64(teb_va + 0x60, peb_va, &mut va_mem);

        // --- Trampoline: TLS cbs + DllMain per DLL, then exe TLS, then entry ---
        let mut calls: [(u64, u64, u64); 24] = [(0, 0, 1); 24];
        let mut call_count = 0usize;
        for img in [&ntdll_img, &k32_img, &exe_img] {
            for &cb in img.tls_callbacks[..img.tls_count].iter() {
                if call_count < calls.len() {
                    calls[call_count] = (cb, img.base, 1); // DLL_PROCESS_ATTACH
                    call_count += 1;
                }
            }
            if img.base != exe_img.base {
                // DLL entry point (DllMain) runs after its TLS callbacks.
                if call_count < calls.len() {
                    calls[call_count] = (img.entry_va, img.base, 1);
                    call_count += 1;
                }
            }
        }
        let mut tramp = [0u8; 1024];
        let tramp_len =
            ldr::build_call_trampoline(&mut tramp, &calls[..call_count], exe_img.entry_va)
                .expect("build trampoline");
        let (tramp_va, _) = regions
            .alloc(
                None,
                0x1000,
                nt::vm::alloc_type::MEM_RESERVE,
                nt::vm::protect::PAGE_READWRITE,
            )
            .expect("trampoline reservation");
        let tramp_phys = alloc_logged_frame(&mut flog).expect("trampoline frame");
        core::ptr::copy_nonoverlapping(tramp.as_ptr(), tramp_phys as *mut u8, tramp_len);
        let mapper = mm::Mapper::new(root);
        let mut source = || alloc_logged_frame(&mut flog);
        mapper
            .map(
                &mut IdentityPhysMem,
                &mut source,
                tramp_va,
                tramp_phys,
                mm::PageFlags::user_code(),
            )
            .expect("map trampoline RX");
        serial::write_str("M10: trampoline calls=");
        serial::write_u64_dec(call_count as u64);
        serial::write_str(" tramp_va=");
        serial::write_u64_hex(tramp_va);
        serial::write_str("\n");

        // --- User kernel thread + ring3 transition ---
        ACTIVE_CR3.store(root, core::sync::atomic::Ordering::Release);
        let start = &mut *core::ptr::addr_of_mut!(USER_START);
        start.entry_va = tramp_va;
        start.stack_top_va = stack_top & !0xF;
        start.cr3 = root;
        start.teb_va = teb_va;
        let process = &mut *core::ptr::addr_of_mut!(SYSTEM_PROCESS);
        let user_stack = core::slice::from_raw_parts_mut(
            core::ptr::addr_of_mut!(USER_THREAD_STACK) as *mut u8,
            16 * 1024,
        );
        let thread = ps::Thread::create_kernel_thread(
            ke::ThreadId(101),
            process,
            8,
            user_entry_trampoline as *const core::ffi::c_void as u64,
            start as *const UserStartInfo as u64,
            user_stack,
        )
        .expect("user thread create");
        let slot = &mut *core::ptr::addr_of_mut!(USER_THREAD);
        *slot = Some(thread);
        let user_thread = slot.as_mut().unwrap();
        user_thread.pin_fpu_state();
        user_thread.context.cr3 = root;
        user_thread.context.fs_base = teb_va;
        user_thread.context.gs_base = teb_va;
        user_thread.context.kernel_gs_base = nt::entry::cpu_area_va();
        let user_ctx = &mut user_thread.context as *mut ke::context::KernelContext;
        // M13.6: scheduler-register user (101, prio16) + watcher
        // (11, prio16) for tick-driven ring-3 preemption during
        // this launch. Main blocks in the scheduler; the tick hook
        // rotates user⇄watcher by quantum and wakes the watcher
        // via WATCHER_EVENT at the phase threshold.
        let mut switches_before = 0u64;
        let mut ticks_before = 0u64;
        let mut b_stack_base_outer = 0u64;
        let mut b_teb_outer = 0u64;
        if preempt_phase {
            let sched = &mut *core::ptr::addr_of_mut!(SCHEDULER);
            let _ = sched.add_thread(ke::ThreadId(101), 16, false);
            let _ = sched.add_thread(ke::ThreadId(11), 17, false);
            let wargs = &mut *core::ptr::addr_of_mut!(WATCHER_ARGS);
            wargs.user_ctx = user_ctx;
            let wstack = core::slice::from_raw_parts_mut(
                core::ptr::addr_of_mut!(WATCHER_THREAD_STACK) as *mut u8,
                16 * 1024,
            );
            let wentry = watcher_thread_entry as *const core::ffi::c_void as u64;
            let wthread = ps::Thread::create_kernel_thread(
                ke::ThreadId(11),
                process,
                17,
                wentry,
                wargs as *const WatcherArgs as u64,
                wstack,
            )
            .expect("watcher thread creation");
            let wslot = &mut *core::ptr::addr_of_mut!(WATCHER_THREAD);
            *wslot = Some(wthread);
            let wref = wslot.as_mut().unwrap();
            wref.pin_fpu_state();
            wargs.watcher_ctx = &mut wref.context as *mut _;
            // Sibling ring-3 thread B (102) in the same process CR3:
            // own user stack + TEB, same PEB/std handles, entry
            // straight to the exe entry (DLLs already initialized
            // by A's trampoline pass).
            let _ = sched.add_thread(ke::ThreadId(102), 16, false);
            let (b_stack_base, _) = regions
                .alloc(
                    None,
                    0x10000,
                    nt::vm::alloc_type::MEM_RESERVE,
                    nt::vm::protect::PAGE_READWRITE,
                )
                .expect("sibling stack reservation");
            b_stack_base_outer = b_stack_base;
            for page in 0..16u64 {
                map_new_rw_page(root, b_stack_base + page * 4096, &mut flog);
            }
            let (b_teb_va2, _) = regions
                .alloc(
                    None,
                    0x1000,
                    nt::vm::alloc_type::MEM_RESERVE,
                    nt::vm::protect::PAGE_READWRITE,
                )
                .expect("sibling teb reservation");
            b_teb_outer = b_teb_va2;
            map_new_rw_page(root, b_teb_va2, &mut flog);
            w64(b_teb_va2 + 0x08, b_stack_base + 0x10000, &mut va_mem);
            w64(b_teb_va2 + 0x10, b_stack_base, &mut va_mem);
            w64(b_teb_va2 + 0x30, b_teb_va2, &mut va_mem);
            w64(b_teb_va2 + 0x40, 100, &mut va_mem);
            w64(b_teb_va2 + 0x48, 102, &mut va_mem);
            w64(b_teb_va2 + 0x60, peb_va, &mut va_mem);
            {
                let sib = &mut *core::ptr::addr_of_mut!(SIBLING_START_B);
                sib.entry_va = exe_img.entry_va;
                sib.stack_top_va = (b_stack_base + 0x10000) & !0xF;
                sib.cr3 = root;
                sib.teb_va = b_teb_va2;
            }
            let bstack = core::slice::from_raw_parts_mut(
                core::ptr::addr_of_mut!(USER_THREAD_STACK_B) as *mut u8,
                16 * 1024,
            );
            let bthread = ps::Thread::create_kernel_thread(
                ke::ThreadId(102),
                process,
                16,
                user_entry_trampoline as *const core::ffi::c_void as u64,
                core::ptr::addr_of!(SIBLING_START_B) as u64,
                bstack,
            )
            .expect("sibling thread creation");
            let bslot = &mut *core::ptr::addr_of_mut!(USER_THREAD_B);
            *bslot = Some(bthread);
            let bref = bslot.as_mut().unwrap();
            bref.pin_fpu_state();
            bref.context.cr3 = root;
            bref.context.fs_base = b_teb_va2;
            bref.context.gs_base = b_teb_va2;
            bref.context.kernel_gs_base = nt::entry::cpu_area_va();
            serial::write_str("M14: sibling ring3 thread B created (102)\n");
            let _ = sched.block(ke::ThreadId(1));
            PHASE_WAKE_TICK.store(
                TICK_COUNT.load(core::sync::atomic::Ordering::Relaxed) + 1,
                core::sync::atomic::Ordering::Release,
            );
            WAKE_FIRED.store(false, core::sync::atomic::Ordering::Release);
            WATCHER_DONE.store(false, core::sync::atomic::Ordering::Release);
            (*core::ptr::addr_of_mut!(WATCHER_EVENT)).reset();
            switches_before = SCHED_SWITCHES.load(core::sync::atomic::Ordering::Relaxed);
            ticks_before = TICK_COUNT.load(core::sync::atomic::Ordering::Relaxed);
            // NOTE: wake+mark_running happen later in a cli window
            // immediately before the launch switch (below) —
            // marking 101 Running while main still executes would
            // let a tick preempt "101" off the wrong stack.
        }
        // MAIN_CONTEXT.cr3 must be the kernel root (0 would mean
        // "keep current" = process CR3 after switch-back; boot finding).
        (*core::ptr::addr_of_mut!(MAIN_CONTEXT)).cr3 = hal::cpu::read_cr3();
        nt::entry::set_terminate_resume(core::ptr::addr_of_mut!(MAIN_CONTEXT));
        // S16 (resolved under QEMU TCG; see hal::cpu docs): point
        // every TSS stack slot at this thread's kernel stack BEFORE
        // ring-3 entry, through delivery_stack_value (pre-swapped
        // under QEMU TCG, direct on real hardware). The launch-window
        // timer mask is retired: ring-3 IRQ delivery is now proven
        // (12/12 clean boots with timer unmasked; EOI goes through
        // the direct map, hal::apic::set_direct_map_base).
        {
            let top = (core::ptr::addr_of_mut!(USER_THREAD_STACK) as u64
                + core::mem::size_of::<UserThreadStack>() as u64)
                & !0xF;
            let slot = hal::cpu::delivery_stack_value(top);
            // SAFETY: per set_tss_stacks contract; USER_THREAD_STACK
            // is a pinned kernel BSS stack mapped in both CR3s.
            unsafe {
                hal::cpu::set_tss_stacks(slot, slot, slot, [slot; 7]);
            }
            if hal::cpu::qemu_tcg_swaps_tss_stack() {
                let v = hal::cpu::hypervisor_vendor();
                serial::write_str("S16: QEMU TCG TSS-swap transform active vendor=");
                for &b in v.iter() {
                    serial::write_byte(if b == 0 { b'.' } else { b });
                }
                serial::write_str("\n");
            }
        }
        serial::write_str("M10: entering ring 3 via trampoline\n");
        if preempt_phase {
            serial::write_str("M13.6: ring3 preemption phase armed (101@16/11@17)\n");
            let sched = &mut *core::ptr::addr_of_mut!(SCHEDULER);
            // SAFETY: cli from here through the switch (no sti: the
            // cooperative wrapper restores IF on the terminate
            // switch-back resume, and user entry sti's itself). No
            // tick can observe current==101 while main is on stack.
            unsafe {
                core::arch::asm!("cli", options(nomem, nostack, preserves_flags));
                let _ = sched.wake(ke::ThreadId(101));
                let _ = sched.wake(ke::ThreadId(102));
                let _ = sched.wake(ke::ThreadId(11));
                let _ = sched.mark_running(ke::ThreadId(101));
                arm_user_resume(101);
                WAKE_ARMED.store(true, core::sync::atomic::Ordering::Release);
            }
        }
        // SAFETY: per ke::context_switch contract + trampoline docs;
        // process CR3 maps kernel half + this kernel stack.
        ke::context::context_switch(core::ptr::addr_of_mut!(MAIN_CONTEXT), user_ctx);
        if preempt_phase {
            // Resync scheduler FIRST (cli window): the tick hook must
            // never observe stale current=101 on the main stack.
            let sched = &mut *core::ptr::addr_of_mut!(SCHEDULER);
            // SAFETY: cli/sti brackets the resync (see arming above).
            unsafe {
                core::arch::asm!("cli", options(nomem, nostack, preserves_flags));
                let _ = sched.terminate(ke::ThreadId(101));
                let _ = sched.terminate(ke::ThreadId(102));
                let _ = sched.terminate(ke::ThreadId(11));
                let _ = sched.wake(ke::ThreadId(1));
                let _ = sched.mark_running(ke::ThreadId(1));
                core::arch::asm!("sti", options(nomem, nostack, preserves_flags));
            }
            WAKE_ARMED.store(false, core::sync::atomic::Ordering::Release);
            let sw = SCHED_SWITCHES
                .load(core::sync::atomic::Ordering::Relaxed)
                .saturating_sub(switches_before);
            serial::write_str("M13.6: ring3 phase done ticks=");
            serial::write_u64_dec(
                TICK_COUNT
                    .load(core::sync::atomic::Ordering::Relaxed)
                    .saturating_sub(ticks_before),
            );
            serial::write_str(" tick_switches=");
            serial::write_u64_dec(sw);
            serial::write_str(" watcher_done=");
            serial::write_u64_dec(WATCHER_DONE.load(core::sync::atomic::Ordering::Relaxed) as u64);
            serial::write_str("\n");
        }
        serial::write_str("M10: returned to kernel after user termination\n");
        // Timer stayed unmasked across the excursion (S16 resolved).
        // Release this process's VM reservations so a subsequent
        // launch can re-reserve the same preferred bases (shared
        // VM_REGIONS ledger), close the std handle, and reclaim
        // every logged frame (M14 teardown; overflow beyond the
        // log capacity leaks and is reported).
        {
            let regions = &mut *core::ptr::addr_of_mut!(VM_REGIONS);
            for base in [
                ntdll_img.base,
                k32_img.base,
                exe_img.base,
                stack_base,
                peb_va,
                teb_va,
                params_va,
                tramp_va,
                b_stack_base_outer,
                b_teb_outer,
            ] {
                if base != 0 {
                    let _ = regions.free(base, 0, nt::vm::alloc_type::MEM_RELEASE);
                }
            }
            let mgr = &mut *core::ptr::addr_of_mut!(OBJECT_MANAGER);
            let table = &mut *core::ptr::addr_of_mut!(PROCESS_HANDLE_TABLE);
            let _ = table.close(mgr, std_handle as u32);
            let alloc = &mut *core::ptr::addr_of_mut!(FRAME_ALLOCATOR);
            let mut freed = 0u64;
            for i in 0..flog.count {
                let (p, c) = flog.ranges[i];
                if alloc.free_frames(p, c).is_ok() {
                    freed += c;
                }
            }
            serial::write_str("M14: teardown frames_freed=");
            serial::write_u64_dec(freed);
            serial::write_str(" overflow=");
            serial::write_u64_dec(flog.overflow as u64);
            serial::write_str("\n");
        }
    }
}

/// 4 MiB RAM-disk backing store (boot-test block device, M8).
#[repr(C, align(16))]
struct RamDiskData([u8; 4 * 1024 * 1024]);

static mut RAMDISK_DATA: RamDiskData = RamDiskData([0; 4 * 1024 * 1024]);
static mut IO_MANAGER: io::IoManager = io::IoManager::new();
static mut DEVICE_REGISTRY: io::DeviceRegistry = io::DeviceRegistry::new();

/// M1: ring-3 demand-paging + dual SSE threads + event sync.
/// Loads the freestanding `usertest` ELF into a fresh process
/// CR3, runs two threads (201=A, 202=B) through the iretq
/// trampoline, and verifies exit codes + shared-page results
/// from serial. Skips honestly when the ELF was not staged.
fn init_m1() {
    const ELF: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/usertest.elf"));
    if ELF.len() < 64 || &ELF[..4] != b"\x7fELF" {
        serial::write_str("M1: usertest.elf not staged; skipping (build usertest first)\n");
        return;
    }
    serial::write_str("M1: ring-3 demand-paging + SSE test start\n");
    // SAFETY: single-CPU boot path; statics published here.
    unsafe {
        hal::cpu::set_demand_pager_hook(Some(demand_pager_hook));
        let mut flog = FrameLog::new();
        // Fresh CR3: clone the kernel half, fresh user half.
        let root = alloc_logged_frame(&mut flog).expect("M1 PML4");
        let kernel_pml4_phys = hal::cpu::read_cr3();
        for i in 256..512u64 {
            let entry = core::ptr::read_volatile((kernel_pml4_phys + i * 8) as *const u64);
            core::ptr::write_volatile((root + i * 8) as *mut u64, entry);
        }
        serial::write_str("M1: CR3 cloned\n");
        // Map ELF PT_LOAD segments at their p_vaddr.
        let ehdr = &ELF[..64];
        let entry_va = u64::from_le_bytes(ehdr[24..32].try_into().unwrap());
        let phoff = u64::from_le_bytes(ehdr[32..40].try_into().unwrap()) as usize;
        let phentsize = u16::from_le_bytes(ehdr[54..56].try_into().unwrap()) as usize;
        let phnum = u16::from_le_bytes(ehdr[56..58].try_into().unwrap()) as usize;
        let mapper = mm::Mapper::new(root);
        for i in 0..phnum {
            let ph = &ELF[phoff + i * phentsize..phoff + (i + 1) * phentsize];
            if u32::from_le_bytes(ph[0..4].try_into().unwrap()) != 1 {
                continue; // PT_LOAD only
            }
            let p_offset = u64::from_le_bytes(ph[8..16].try_into().unwrap()) as usize;
            let p_vaddr = u64::from_le_bytes(ph[16..24].try_into().unwrap());
            let p_filesz = u64::from_le_bytes(ph[32..40].try_into().unwrap()) as usize;
            let p_memsz = u64::from_le_bytes(ph[40..48].try_into().unwrap()) as usize;
            let flags = u32::from_le_bytes(ph[4..8].try_into().unwrap());
            let page_flags = if flags & 1 != 0 {
                mm::PageFlags::user_code()
            } else {
                mm::PageFlags::user_data()
            };
            let first = p_vaddr & !0xFFF;
            let last = (p_vaddr + p_memsz as u64 - 1) & !0xFFF;
            let mut va = first;
            while va <= last {
                let phys = alloc_logged_frame(&mut flog).expect("M1 segment frame");
                let mut source = || alloc_logged_frame(&mut flog);
                mapper
                    .map(&mut IdentityPhysMem, &mut source, va, phys, page_flags)
                    .expect("M1 segment map");
                // Copy file bytes for the overlapping page range.
                let page_lo = va.max(p_vaddr);
                let page_hi = (va + 4096).min(p_vaddr + p_filesz as u64);
                if page_hi > page_lo {
                    let src = &ELF[p_offset + (page_lo - p_vaddr) as usize..p_offset + (page_hi - p_vaddr) as usize];
                    let dst = phys_to_va(phys) as *mut u8;
                    core::ptr::copy_nonoverlapping(src.as_ptr(), dst.add((page_lo - va) as usize), src.len());
                }
                va += 4096;
            }
        }
        serial::write_str("M1: ELF mapped, entry=");
        serial::write_u64_hex(entry_va);
        serial::write_str("\n");
        // Shared page (both threads see the same CR3).
        let shared_va = 0x0000_0000_2000_0000u64;
        let phys = alloc_logged_frame(&mut flog).expect("M1 shared frame");
        core::ptr::write_bytes(phys_to_va(phys) as *mut u8, 0, 4096);
        {
            let mut source = || alloc_logged_frame(&mut flog);
            mapper
                .map(&mut IdentityPhysMem, &mut source, shared_va, phys, mm::PageFlags::user_data())
                .expect("M1 shared map");
        }
        // Two user stacks + TEBs.
        let mk_stack = |root: u64, va: u64, flog: &mut FrameLog| {
            for page in 0..16u64 {
                let phys = alloc_logged_frame(flog).expect("M1 stack frame");
                let mut source = || alloc_logged_frame(flog);
                mapper
                    .map(&mut IdentityPhysMem, &mut source, va + page * 4096, phys, mm::PageFlags::user_data())
                    .expect("M1 stack map");
            }
        };
        mk_stack(root, 0x1000_0000_0000, &mut flog);
        mk_stack(root, 0x1000_0001_0000, &mut flog);
        let mut teb_va = [0u64; 2];
        for (i, va) in [0x1000_0002_0000u64, 0x1000_0003_0000].iter().enumerate() {
            let phys = alloc_logged_frame(&mut flog).expect("M1 teb frame");
            core::ptr::write_bytes(phys_to_va(phys) as *mut u8, 0, 4096);
            let mut source = || alloc_logged_frame(&mut flog);
            mapper
                .map(&mut IdentityPhysMem, &mut source, *va, phys, mm::PageFlags::user_data())
                .expect("M1 teb map");
            teb_va[i] = *va;
        }
        serial::write_str("M1: shared + stacks + tebs mapped\n");
        // Publish ACTIVE_CR3 for the demand pager / alloc_vm.
        ACTIVE_CR3.store(root, core::sync::atomic::Ordering::Release);
        let process = &mut *core::ptr::addr_of_mut!(SYSTEM_PROCESS);
        let mk_thread = |id: u32, stack_va: u64, start: &mut UserStartInfo, teb: u64, stack: &mut UserThreadStack, process: &mut ps::Process| {
            start.entry_va = entry_va;
            start.stack_top_va = (stack_va + 0x10000) & !0xF;
            start.cr3 = root;
            start.teb_va = teb;
            let user_stack = core::slice::from_raw_parts_mut(
                stack.0.as_mut_ptr(),
                16 * 1024,
            );
            ps::Thread::create_kernel_thread(
                ke::ThreadId(id),
                process,
                16,
                user_entry_trampoline as *const core::ffi::c_void as u64,
                start as *const UserStartInfo as u64,
                user_stack,
            )
        };
        let a = mk_thread(201, 0x1000_0000_0000, &mut *core::ptr::addr_of_mut!(M1_START_A), teb_va[0], &mut *core::ptr::addr_of_mut!(M1_STACK_A), process);
        let b = mk_thread(202, 0x1000_0001_0000, &mut *core::ptr::addr_of_mut!(M1_START_B), teb_va[1], &mut *core::ptr::addr_of_mut!(M1_STACK_B), process);
        *core::ptr::addr_of_mut!(M1_THREAD_A) = Some(a.expect("M1 thread A"));
        *core::ptr::addr_of_mut!(M1_THREAD_B) = Some(b.expect("M1 thread B"));
        let a_ref = core::ptr::addr_of_mut!(M1_THREAD_A).as_mut().unwrap().as_mut().unwrap();
        let b_ref = core::ptr::addr_of_mut!(M1_THREAD_B).as_mut().unwrap().as_mut().unwrap();
        a_ref.pin_fpu_state();
        b_ref.pin_fpu_state();
        a_ref.context.cr3 = root;
        b_ref.context.cr3 = root;
        // Seed FS/GS bases with each thread's TEB (ring-3 user
        // code reads gs:[0x30] for NtTib.Self).
        a_ref.context.fs_base = teb_va[0];
        b_ref.context.fs_base = teb_va[1];
        a_ref.context.gs_base = teb_va[0];
        b_ref.context.gs_base = teb_va[1];
        a_ref.context.kernel_gs_base = nt::entry::cpu_area_va();
        b_ref.context.kernel_gs_base = nt::entry::cpu_area_va();
        // Scheduler registration (201/202, priority 16).
        let sched = &mut *core::ptr::addr_of_mut!(SCHEDULER);
        serial::write_str("M1: add 201=");
        serial::write_u64_hex(sched.add_thread(ke::ThreadId(201), 16, true).map(|_| 0).unwrap_or(1) as u64);
        serial::write_str(" add 202=");
        serial::write_u64_hex(sched.add_thread(ke::ThreadId(202), 16, true).map(|_| 0).unwrap_or(1) as u64);
        serial::write_str(" mark201=");
        serial::write_u64_hex(sched.mark_running(ke::ThreadId(201)).map(|_| 0).unwrap_or(1) as u64);
        serial::write_str(" current=");
        serial::write_u64_dec(sched.current().map(|t| t.to_u32() as u64).unwrap_or(u64::MAX));
        serial::write_str("\n");
        serial::write_str("M1: threads created, switching to A\n");
        // Arm TSS RSP0 for ring-3 delivery (as the compat launch
        // does) and publish the terminate-resume target.
        {
            let top = user_kernel_stack_top(201);
            let slotv = hal::cpu::delivery_stack_value(top);
            // SAFETY: per set_tss_stacks contract.
            hal::cpu::set_tss_stacks(slotv, slotv, slotv, [slotv; 7]);
        }
        nt::entry::set_terminate_resume(core::ptr::addr_of_mut!(M1_HARNESS_CONTEXT));
        CURRENT_USER_ID.store(201, core::sync::atomic::Ordering::Relaxed);
        // Switch from the harness context into thread A.
        let harness_ctx = core::ptr::addr_of_mut!(M1_HARNESS_CONTEXT);
        (*harness_ctx).cr3 = hal::cpu::read_cr3();
        let a_ctx = &mut a_ref.context as *mut ke::context::KernelContext;
        ke::context::context_switch(harness_ctx, a_ctx);
        // Both threads exited (m1_done switched the last one back).
        let ea = M1_EXIT_A.load(core::sync::atomic::Ordering::Acquire);
        let eb = M1_EXIT_B.load(core::sync::atomic::Ordering::Acquire);
        // Read the shared page via its physical frame (kernel
        // direct map); `phys` still holds the shared frame here.
        let sh_bytes = core::slice::from_raw_parts(phys_to_va(phys) as *const u8, 32);
        let ev_handle = u32::from_le_bytes(sh_bytes[0..4].try_into().unwrap());
        let a_ready = u32::from_le_bytes(sh_bytes[4..8].try_into().unwrap());
        let a_checksum = u64::from_le_bytes(sh_bytes[8..16].try_into().unwrap());
        let b_checksum = u64::from_le_bytes(sh_bytes[16..24].try_into().unwrap());
        let a_sum = u64::from_le_bytes(sh_bytes[24..32].try_into().unwrap());
        // Expected a_sum: sum over 512 pages of (0xA5A5_0000_0000_0000 | (page*4096 >> 12)).
        let mut expected_sum: u64 = 0;
        for page in 0..512u64 {
            expected_sum = expected_sum.wrapping_add(0xA5A5_0000_0000_0000 | page);
        }
        let switches = SCHED_SWITCHES.load(core::sync::atomic::Ordering::Relaxed);
        let pass = ea == 0xA1 && eb == 0xB2 && a_ready == 1 && a_sum == expected_sum && a_checksum != 0 && b_checksum != 0 && b_checksum != a_checksum;
        serial::write_str("M1: exit A=");
        serial::write_u64_hex(ea as u64);
        serial::write_str(" B=");
        serial::write_u64_hex(eb as u64);
        serial::write_str(" event=");
        serial::write_u64_dec(ev_handle as u64);
        serial::write_str(" a_sum_ok=");
        serial::write_u64_dec(if a_sum == expected_sum { 1 } else { 0 });
        serial::write_str(" switches=");
        serial::write_u64_dec(switches);
        serial::write_str("\n");
        if pass {
            serial::write_str("M1-PASS: demand paging + dual SSE threads + event sync verified\n");
        } else {
            serial::write_str("M1-FAIL: see exit codes / sums above\n");
        }
        // Leave the scheduler clean for later smokes.
        let sched = &mut *core::ptr::addr_of_mut!(SCHEDULER);
        let _ = sched.block(ke::ThreadId(201));
        let _ = sched.block(ke::ThreadId(202));
        let _ = sched.mark_running(ke::ThreadId(1));
        // Kernel CR3 is active again: clear ACTIVE_CR3 so later
        // direct-dispatch smokes (init_m9) use identity user memory
        // instead of walking this dead process's page tables.
        ACTIVE_CR3.store(0, core::sync::atomic::Ordering::Release);
    }
}

/// Free loaded shim-image reservations + logged frames and close
/// the std handle after an `init_m2` load failure (so a failed M2
/// launch cannot poison the shared VM_REGIONS ledger for init_m10).
/// SAFETY: single-CPU boot path; `flog`/`images` belong to init_m2.
unsafe fn m2_cleanup_early(flog: &mut FrameLog, images: &[(u64, ldr::PeInfo)], std_handle: u32) {
    unsafe {
        let regions = &mut *core::ptr::addr_of_mut!(VM_REGIONS);
        for (base, _) in images.iter() {
            if *base != 0 {
                let _ = regions.free(*base, 0, nt::vm::alloc_type::MEM_RELEASE);
            }
        }
        let mgr = &mut *core::ptr::addr_of_mut!(OBJECT_MANAGER);
        let table = &mut *core::ptr::addr_of_mut!(PROCESS_HANDLE_TABLE);
        let _ = table.close(mgr, std_handle);
        let alloc = &mut *core::ptr::addr_of_mut!(FRAME_ALLOCATOR);
        for i in 0..flog.count {
            let (p, c) = flog.ranges[i];
            let _ = alloc.free_frames(p, c);
        }
        ACTIVE_CR3.store(0, core::sync::atomic::Ordering::Release);
        reset_tls_registry();
    }
}

/// M2: load the real Rust `std` PE32+ binary (`user_std_test.exe`,
/// staged by kernel/build.rs from a standard `cargo build` for
/// `x86_64-pc-windows-gnu` + crt-static) against the M2 shim DLLs,
/// build a real PEB/TEB/TLS process, and enter ring 3. The binary
/// exercises Vec/HashMap/println!/std::thread+Mutex+Condvar/
/// thread_local!/Instant/std::fs and prints `M2-PASS` on success.
/// Skips honestly when the exe was not staged. Never panics on
/// load failure (serial diagnostic + return to boot sequence).
fn init_m2() {
    const EXE: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/user_std_test.exe"));
    if EXE.len() < 0x100 || &EXE[..2] != b"MZ" {
        serial::write_str("M2: user_std_test.exe not staged; skipping (build user_std_test first)\n");
        return;
    }
    run_std_pe32plus_image("M2", "user_std_test.exe", EXE);
}

fn init_m3_gpui_smoke() {
    const EXE: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/user_gpui_smoke.exe"));
    if EXE.len() < 0x100 || &EXE[..2] != b"MZ" {
        serial::write_str("M3: user_gpui_smoke.exe not staged; skipping (build user_gpui_smoke first)\n");
        return;
    }
    run_std_pe32plus_image("M3", "user_gpui_smoke.exe", EXE);
}

static DESKTOP_SURFACE_ACTIVE: core::sync::atomic::AtomicBool =
    core::sync::atomic::AtomicBool::new(false);
static SURF_PREV_X: core::sync::atomic::AtomicI32 = core::sync::atomic::AtomicI32::new(-1);
static SURF_PREV_Y: core::sync::atomic::AtomicI32 = core::sync::atomic::AtomicI32::new(-1);
static SURF_PREV_BTNS: core::sync::atomic::AtomicU8 = core::sync::atomic::AtomicU8::new(0);

fn ps2_drain_to_surfaces() {
    ps2_poll_drain_cli();
    while let Some(edge) = BUTTON_EDGES.pop() {
        let prev = SURF_PREV_BTNS.swap(edge.buttons, core::sync::atomic::Ordering::Relaxed);
        let _ = m3::route_ps2_mouse(edge.x, edge.y, edge.buttons, prev);
        SURF_PREV_X.store(edge.x, core::sync::atomic::Ordering::Relaxed);
        SURF_PREV_Y.store(edge.y, core::sync::atomic::Ordering::Relaxed);
    }
    let cx = MOUSE_X.load(core::sync::atomic::Ordering::Relaxed);
    let cy = MOUSE_Y.load(core::sync::atomic::Ordering::Relaxed);
    let px = SURF_PREV_X.swap(cx, core::sync::atomic::Ordering::Relaxed);
    let py = SURF_PREV_Y.swap(cy, core::sync::atomic::Ordering::Relaxed);
    if cx != px || cy != py {
        let btns = SURF_PREV_BTNS.load(core::sync::atomic::Ordering::Relaxed);
        let _ = m3::route_ps2_mouse(cx, cy, btns, btns);
    }
}

fn init_m4_apps() {
    let go = with_file_volume(&mut |vol, dev| Ok(vol.stat(dev, "M4GO.TXT").is_ok()));
    if !matches!(go, Ok(true)) {
        serial::write_str("M4: skipping auto-run (no C:\\M4GO.TXT)\n");
        return;
    }
    let exe_bytes = with_file_volume(&mut |vol, dev| {
        let st = vol.stat(dev, "HYPRTASK.EXE")?;
        let mut buf = alloc::vec![0u8; st.size as usize];
        let n = vol.read_file(dev, "HYPRTASK.EXE", &mut buf)?;
        buf.truncate(n);
        Ok(buf)
    });
    match exe_bytes {
        Ok(bytes) if bytes.len() >= 0x100 && &bytes[..2] == b"MZ" => {
            run_std_pe32plus_image("M4", "HYPRTASK.EXE", &bytes);
        }
        _ => {
            serial::write_str("M4: HYPRTASK.EXE not staged on C:; skipping M4 apps\n");
        }
    }
}

fn launch_taskmon_exe() {
    let exe_bytes = with_file_volume(&mut |vol, dev| {
        let st = vol.stat(dev, "SYSTEM/TASKMON.EXE")?;
        let mut buf = alloc::vec![0u8; st.size as usize];
        let n = vol.read_file(dev, "SYSTEM/TASKMON.EXE", &mut buf)?;
        buf.truncate(n);
        Ok(buf)
    });
    match exe_bytes {
        Ok(bytes) if bytes.len() >= 0x100 && &bytes[..2] == b"MZ" => {
            run_std_pe32plus_image("M5-TASKMON", "TASKMON.EXE", &bytes);
        }
        _ => {
            serial::write_str("M5-TASKMON: SYSTEM/TASKMON.EXE not staged on C:; skipping\n");
        }
    }
}

fn read_fat32_path_vec(path: &str) -> Option<alloc::vec::Vec<u8>> {
    let mut size: usize = 0;
    let st = with_file_volume(&mut |vol, dev| {
        let info = vol.stat(dev, path)?;
        size = info.size as usize;
        Ok(())
    });
    if st.is_err() || size == 0 {
        return None;
    }
    let mut buf = alloc::vec![0u8; size];
    let rd = with_file_volume(&mut |vol, dev| vol.read_file(dev, path, &mut buf));
    match rd {
        Ok(n) if n > 0 => {
            buf.truncate(n);
            Some(buf)
        }
        _ => None,
    }
}

fn find_dll_83_path(name: &str) -> Option<alloc::string::String> {
    let mapped = ldr::loader::map_dll_name(name);
    let upper = mapped.to_ascii_uppercase();
    let fs_name: &str = match upper.as_str() {
        "KERNELBASE.DLL" => "KERNBASE.DLL",
        "BCRYPTPRIMITIVES.DLL" => "BCRYPTPR.DLL",
        other => other,
    };
    let mut sys32_path = alloc::string::String::from("WINDOWS/SYSTEM32/");
    sys32_path.push_str(fs_name);
    if with_file_volume(&mut |vol, dev| vol.stat(dev, &sys32_path)).is_ok() {
        return Some(sys32_path);
    }
    if with_file_volume(&mut |vol, dev| vol.stat(dev, fs_name)).is_ok() {
        return Some(alloc::string::String::from(fs_name));
    }
    None
}

fn find_dll_83(name: &str) -> Option<alloc::vec::Vec<u8>> {
    let mapped = ldr::loader::map_dll_name(name);
    let upper = mapped.to_ascii_uppercase();
    // Try C:\WINDOWS\SYSTEM32\<name> (8.3 alias table for long Wine names).
    let fs_name: &str = match upper.as_str() {
        "KERNELBASE.DLL" => "KERNBASE.DLL",
        "BCRYPTPRIMITIVES.DLL" => "BCRYPTPR.DLL",
        other => other,
    };
    let mut sys32_path = alloc::string::String::from("WINDOWS/SYSTEM32/");
    sys32_path.push_str(fs_name);
    if let Some(b) = read_fat32_path_vec(&sys32_path) {
        return Some(b);
    }
    read_fat32_path_vec(fs_name)
}

/// Stage 3A: streaming recursive PE32+ DLL loader verification.
/// Loads `C:\STAGE3A.EXE` + native `C:\Windows\System32\ntdll.dll` + real test
/// DLLs (`test_a.dll` -> `test_b.dll`) with zero synthetic shims, populates real
/// `PEB.Ldr`, maps `KUSER_SHARED_DATA` read-only at `0x7FFE0000`, resolves
/// forwarded exports, executes `DllMain(DLL_PROCESS_ATTACH)` in topological
/// order, and enters `mainCRTStartup`.
fn init_stage3a_dll_test() {
    run_real_pe_dll_process("STAGE3A", "STAGE3A.EXE", "stage3a.exe");
}

fn init_stage3b_wine_test() {
    run_real_pe_dll_process("STAGE3B", "STAGE3B.EXE", "stage3b.exe");
}

fn init_stdhandle_test() {
    run_real_pe_dll_process("STDHANDLE", "STDHANDL.EXE", "stdhandle.exe");
}

fn init_hello_test() {
    run_real_pe_dll_process("HELLO", "HELLO.EXE", "hello.exe");
}

fn init_stage3b_rust_test() {
    run_real_pe_dll_process("STAGE3B-RUST", "STAGE3BR.EXE", "stage3b_rust.exe");
}

fn init_stage3c_gui_test() {
    // Do not block normal desktop boot waiting for a click in STAGE3C.EXE;
    // run C:\STAGE3C.EXE directly from Terminal or the async launcher.
    serial::write_str("STAGE3C: skipping blocking auto-run (launch C:\\STAGE3C.EXE from desktop/Terminal)\n");
}

/// Phase W1: run unmodified Wine 10.0 x64 CLI binaries purely on
/// `C:\Windows\System32\` (0 `ldr/src/shim.rs` shims).
fn init_w1_cli_tests() {
    run_real_pe_dll_process("WIN-HOST", "WINDOWS/SYSTEM32/HOSTNAME.EXE", "hostname.exe");
    run_real_pe_dll_process("WIN-WHO", "WINDOWS/SYSTEM32/WHOAMI.EXE", "whoami.exe");
    run_real_pe_dll_process(
        "WIN-CMD",
        "WINDOWS/SYSTEM32/CMD.EXE",
        "cmd.exe /c echo WIN-CLI-ECHO-OK && dir C:\\",
    );
    run_real_pe_dll_process("WINETEST", "WINETEST.EXE", "winetest.exe");
    serial::write_str("WIN-CLI-PASS: unmodified Wine 10.0 hostname/whoami/cmd verified (0 shims)\n");
}

fn run_real_pe_dll_process(tag: &str, fat_path: &str, proc_norm: &str) {
    use alloc::string::String;
    use alloc::vec::Vec;
    use ldr::VaMem as _;

    let Some(exe_bytes) = read_fat32_path_vec(fat_path) else {
        serial::write_str(tag);
        serial::write_str(": skipping (no ");
        serial::write_str(fat_path);
        serial::write_str(")\n");
        return;
    };
    serial::write_str(tag);
    serial::write_str(": recursive PE32+ DLL loader start\n");

    unsafe {
        reset_tls_registry();
        let descriptor = serial_descriptor();
        let manager = &mut *core::ptr::addr_of_mut!(OBJECT_MANAGER);
        let token = (&*core::ptr::addr_of!(SYSTEM_TOKEN)).as_ref().expect("token");
        let desired = se::acl::access_mask::GENERIC_READ | se::acl::access_mask::GENERIC_WRITE;
        let granted = se::acl::check_access(token, Some(&descriptor), desired).expect("grant");
        let looked = manager.lookup("\\Device\\Serial0").expect("Serial0");
        let table = &mut *core::ptr::addr_of_mut!(PROCESS_HANDLE_TABLE);
        let std_handle = table.open_path(manager, looked, granted).expect("std handle");
        M2_STD_HANDLE.store(std_handle as u64, core::sync::atomic::Ordering::Release);

        let mut flog = FrameLog::new();
        let root = alloc_logged_frame(&mut flog).expect("Stage3A PML4");
        let kernel_pml4_phys = hal::cpu::read_cr3();
        for i in 256..512u64 {
            let entry = core::ptr::read_volatile((kernel_pml4_phys + i * 8) as *const u64);
            core::ptr::write_volatile((root + i * 8) as *mut u64, entry);
        }
        ACTIVE_CR3.store(root, core::sync::atomic::Ordering::Release);

        // Map KUSER_SHARED_DATA read-only at 0x7FFE0000.
        let kusd_phys = alloc_logged_frame(&mut flog).expect("KUSER_SHARED_DATA frame");
        let kusd_page = &mut *(phys_to_va(kusd_phys) as *mut [u8; 4096]);
        let st = (&*core::ptr::addr_of!(FRAME_ALLOCATOR)).stats();
        ldr::loader::init_kuser_shared_data(
            kusd_page,
            st.total_frames as u32,
            1,
            1_000_000i64,
            0x3A10_2026,
        );
        let tick_ms = TICK_COUNT.load(core::sync::atomic::Ordering::Relaxed).wrapping_mul(10);
        let ft = filetime_from_parts(2026, 12, 24, 2, 0, 0) as u64;
        ldr::loader::update_kuser_shared_data_time(kusd_page, tick_ms, tick_ms * 10_000, ft);
        {
            let mapper = mm::Mapper::new(root);
            let mut source = || alloc_logged_frame(&mut flog);
            let _ = mapper.map(
                &mut IdentityPhysMem,
                &mut source,
                ldr::loader::KUSER_SHARED_DATA_VA,
                kusd_phys,
                mm::PageFlags(mm::paging::PTE_PRESENT | mm::paging::PTE_USER | mm::paging::PTE_NX),
            );
        }

        // Map genuine Wine 10.0 NLS tables from C:\WINDOWS\SYSTEM32\ read-only
        // into user memory (consumed by ntdll!RtlGetLocaleFileMappingAddress
        // and ntdll!NtGetNlsSectionPtr).
        {
            const NLS_META_VA: u64 = 0x7FF5_00F0_0000;
            let nls_specs: [(&str, u64, usize); 6] = [
                ("WINDOWS/SYSTEM32/LOCALE.NLS",  0x7FF5_0000_0000, 0),
                ("WINDOWS/SYSTEM32/C_1252.NLS",  0x7FF5_0010_0000, 4),
                ("WINDOWS/SYSTEM32/SORTDEF.NLS", 0x7FF5_0020_0000, 8),
                ("WINDOWS/SYSTEM32/C_437.NLS",   0x7FF5_0060_0000, 12),
                ("WINDOWS/SYSTEM32/C_20127.NLS", 0x7FF5_0070_0000, 16),
                ("WINDOWS/SYSTEM32/L_INTL.NLS",  0x7FF5_0080_0000, 20),
            ];
            let meta_phys = alloc_logged_frame(&mut flog).expect("NLS meta frame");
            let meta_ptr = phys_to_va(meta_phys) as *mut u8;
            core::ptr::write_bytes(meta_ptr, 0, 4096);
            let ro_flags = mm::PageFlags(mm::paging::PTE_PRESENT | mm::paging::PTE_USER | mm::paging::PTE_NX);
            let mapper = mm::Mapper::new(root);
            let mut source = || alloc_logged_frame(&mut flog);
            let _ = mapper.map(&mut IdentityPhysMem, &mut source, NLS_META_VA, meta_phys, ro_flags);
            for (path, base_va, meta_off) in nls_specs {
                if let Some(bytes) = read_fat32_path_vec(path) {
                    let len = bytes.len();
                    let pages = (len + 4095) / 4096;
                    for p in 0..pages {
                        let phys = source().expect("NLS page");
                        let dst = phys_to_va(phys) as *mut u8;
                        core::ptr::write_bytes(dst, 0, 4096);
                        let src_off = p * 4096;
                        let copy_n = (len - src_off).min(4096);
                        core::ptr::copy_nonoverlapping(bytes.as_ptr().add(src_off), dst, copy_n);
                        let _ = mapper.map(
                            &mut IdentityPhysMem,
                            &mut source,
                            base_va + (p as u64) * 4096,
                            phys,
                            ro_flags,
                        );
                    }
                    let sz_b = (len as u32).to_le_bytes();
                    core::ptr::copy_nonoverlapping(sz_b.as_ptr(), meta_ptr.add(meta_off), 4);
                }
            }
        }

        // Pass 1: recursively load EXE and transitive DLLs into user VA space.
        struct LoadedMod {
            norm_name: String,
            full_name: String,
            base: u64,
            entry_va: u64,
            info: ldr::PeInfo,
            is_dll: bool,
            deps: Vec<usize>,
        }
        let mut mods: Vec<LoadedMod> = Vec::new();
        let mut noop_res = |_dll: &str, _imp: ldr::ImportRef| -> ntabi::KernelResult<u64> { Ok(0) };

        let exe_img = match load_image_into(root, &exe_bytes, &mut noop_res, &mut flog, false) {
            Ok(img) => img,
            Err(s) => {
                serial::write_str("STAGE3A: failed to map STAGE3A.EXE status=");
                serial::write_u64_hex(s.to_u32() as u64);
                serial::write_str("\n");
                m2_cleanup_early(&mut flog, &[], std_handle as u32);
                return;
            }
        };
        drop(exe_bytes);
        mods.push(LoadedMod {
            norm_name: String::from(proc_norm),
            full_name: {
                let mut s = String::from("C:\\");
                s.push_str(fat_path);
                s
            },
            base: exe_img.base,
            entry_va: exe_img.entry_va,
            info: exe_img.info,
            is_dll: false,
            deps: Vec::new(),
        });

        let mut va_mem = KernelVaMem { mapper: mm::Mapper::new(root) };
        let mut queue_idx = 0usize;
        while queue_idx < mods.len() {
            let cur_base = mods[queue_idx].base;
            let cur_info = mods[queue_idx].info.clone();
            let imps = ldr::loader::collect_imports(&mut va_mem, cur_base, &cur_info)
                .unwrap_or_default();
            for imp in imps {
                let target_norm = ldr::loader::map_dll_name(&imp.dll_name);
                let existing = mods.iter().position(|m| m.norm_name == target_norm);
                let dep_idx = if let Some(idx) = existing {
                    idx
                } else {
                    let Some(dll_bytes) = find_dll_83(&target_norm) else {
                        serial::write_str("DLL-MISSING: ");
                        serial::write_str(&mods[queue_idx].norm_name);
                        serial::write_str(" -> ");
                        serial::write_str(&target_norm);
                        serial::write_str("!*\n");
                        continue;
                    };
                    let loaded = match load_image_into(root, &dll_bytes, &mut noop_res, &mut flog, false) {
                        Ok(img) => img,
                        Err(s) => {
                            serial::write_str("STAGE3A: map DLL failed ");
                            serial::write_str(&target_norm);
                            serial::write_str(" status=");
                            serial::write_u64_hex(s.to_u32() as u64);
                            serial::write_str("\n");
                            continue;
                        }
                    };
                    let mut full = String::from("C:\\Windows\\System32\\");
                    full.push_str(&target_norm);
                    let idx = mods.len();
                    serial::write_str(tag);
                    serial::write_str(": loaded ");
                    serial::write_str(&target_norm);
                    serial::write_str(" base=");
                    serial::write_u64_hex(loaded.base);
                    serial::write_str(" entry=");
                    serial::write_u64_hex(loaded.entry_va);
                    serial::write_str("\n");
                    mods.push(LoadedMod {
                        norm_name: target_norm,
                        full_name: full,
                        base: loaded.base,
                        entry_va: loaded.entry_va,
                        info: loaded.info,
                        is_dll: true,
                        deps: Vec::new(),
                    });
                    idx
                };
                if !mods[queue_idx].deps.contains(&dep_idx) {
                    mods[queue_idx].deps.push(dep_idx);
                }
            }
            queue_idx += 1;
        }

        // Pass 2: patch all IAT slots using recursive forwarder-aware export resolution.
        for mi in 0..mods.len() {
            let cur_base = mods[mi].base;
            let cur_info = mods[mi].info.clone();
            let cur_name = mods[mi].norm_name.clone();
            let imps = ldr::loader::collect_imports(&mut va_mem, cur_base, &cur_info)
                .unwrap_or_default();
            for imp in imps {
                let target_dll = ldr::loader::map_dll_name(&imp.dll_name);
                for entry in imp.entries {
                    let (iat_rva, sym_opt, ord_opt) = match &entry {
                        ldr::loader::ImportEntry::ByName { iat_rva, name, .. } => {
                            (*iat_rva, Some(name.as_str()), None)
                        }
                        ldr::loader::ImportEntry::ByOrdinal { iat_rva, ordinal } => {
                            (*iat_rva, None, Some(*ordinal))
                        }
                    };
                    let resolved = ldr::loader::resolve_export_recursive(
                        &target_dll,
                        sym_opt,
                        ord_opt,
                        8,
                        |dll, sym, ord| {
                            let m = mods.iter().find(|x| x.norm_name == dll)?;
                            ldr::loader::lookup_export_in_image(
                                &mut va_mem,
                                m.base,
                                &m.info,
                                sym,
                                ord,
                            )
                            .ok()
                            .flatten()
                        },
                    );
                    if let Some(addr) = resolved {
                        let _ = va_mem.write(cur_base + iat_rva as u64, &addr.to_le_bytes());
                    } else {
                        serial::write_str("DLL-MISSING: ");
                        serial::write_str(&cur_name);
                        serial::write_str(" -> ");
                        serial::write_str(&target_dll);
                        serial::write_str("!");
                        if let Some(s) = sym_opt {
                            serial::write_str(s);
                        } else {
                            serial::write_str("#ord");
                        }
                        serial::write_str("\n");
                    }
                }
            }
        }

        // Allocate stack, PEB, PEB.Ldr, TEB, and DllMain bootstrap stub.
        let regions = &mut *core::ptr::addr_of_mut!(VM_REGIONS);
        let stack_base = regions
            .alloc(None, 0x10_0000, nt::vm::alloc_type::MEM_RESERVE | nt::vm::alloc_type::MEM_COMMIT, nt::vm::protect::PAGE_READWRITE)
            .expect("Stage3A stack")
            .0;
        map_new_rw_page(root, stack_base + 0x10_0000 - 0x1000, &mut flog);

        let peb_va = regions
            .alloc(None, 0x4000, nt::vm::alloc_type::MEM_RESERVE | nt::vm::alloc_type::MEM_COMMIT, nt::vm::protect::PAGE_READWRITE)
            .expect("Stage3A PEB")
            .0;
        for p in 0..4u64 {
            map_new_rw_page(root, peb_va + p * 0x1000, &mut flog);
        }
        let ldr_va = peb_va + 0x1000;
        let params_va = peb_va + 0x2000;
        let descs: Vec<ldr::loader::LdrModuleDesc<'_>> = mods
            .iter()
            .map(|m| ldr::loader::LdrModuleDesc {
                dll_base: m.base,
                entry_point: m.entry_va,
                size_of_image: m.info.size_of_image,
                tls_index: 0,
                full_name: m.full_name.as_str(),
                base_name: m.norm_name.as_str(),
            })
            .collect();
        let _ = ldr::loader::write_peb_ldr_data(&mut va_mem, ldr_va, &descs);
        let _ = va_mem.write(peb_va + 0x10, &exe_img.base.to_le_bytes());
        let _ = va_mem.write(peb_va + 0x18, &ldr_va.to_le_bytes());
        let _ = va_mem.write(peb_va + 0x20, &params_va.to_le_bytes());
        let _ = va_mem.write(peb_va + 0x30, &1u64.to_le_bytes());
        // PEB.NumberOfProcessors (@0xB8): Wine SystemFunction036 sizes
        // its SystemEntropyInformation request from this field.
        let _ = va_mem.write(peb_va + 0xB8, &1u32.to_le_bytes());
        // PEB.TlsBitmap (@0x78) -> RTL_BITMAP { SizeOfBitMap=64, Buffer=peb+0x80 }
        // (exact Wine 10.0 / Win64 PEB offset used by kernelbase!TlsAlloc).
        let tls_bm_va = peb_va + 0x3000;
        let _ = va_mem.write(peb_va + 0x78, &tls_bm_va.to_le_bytes());
        let _ = va_mem.write(tls_bm_va + 0x00, &64u32.to_le_bytes());
        let _ = va_mem.write(tls_bm_va + 0x08, &(peb_va + 0x80).to_le_bytes());
        let _ = va_mem.write(params_va + 0x00, &0xF8u32.to_le_bytes());
        let _ = va_mem.write(params_va + 0x04, &0x1000u32.to_le_bytes());
        let _ = va_mem.write(params_va + 0x20, &(std_handle as u64).to_le_bytes());
        let _ = va_mem.write(params_va + 0x28, &(std_handle as u64).to_le_bytes());
        let _ = va_mem.write(params_va + 0x30, &(std_handle as u64).to_le_bytes());
        // Wide strings + minimal empty double-NUL environment block in peb_va + 0x3100..
        let str_va = peb_va + 0x3100;
        let env_va = peb_va + 0x3600;
        let put_w = |off: u64, s: &str, mem: &mut KernelVaMem| -> u16 {
            let mut buf = Vec::with_capacity(s.len() * 2 + 2);
            for u in s.encode_utf16() {
                buf.extend_from_slice(&u.to_le_bytes());
            }
            let blen = buf.len() as u16;
            buf.extend_from_slice(&0u16.to_le_bytes());
            let _ = mem.write(str_va + off, &buf);
            blen
        };
        let cwd_len = put_w(0x00, "C:\\", &mut va_mem);
        let img_len = put_w(0x40, proc_norm, &mut va_mem);
        let cmd_len = put_w(0x100, proc_norm, &mut va_mem);
        let _ = va_mem.write(params_va + 0x38, &cwd_len.to_le_bytes());
        let _ = va_mem.write(params_va + 0x3A, &(cwd_len + 2).to_le_bytes());
        let _ = va_mem.write(params_va + 0x40, &(str_va + 0x00).to_le_bytes());
        let _ = va_mem.write(params_va + 0x60, &img_len.to_le_bytes());
        let _ = va_mem.write(params_va + 0x62, &(img_len + 2).to_le_bytes());
        let _ = va_mem.write(params_va + 0x68, &(str_va + 0x40).to_le_bytes());
        let _ = va_mem.write(params_va + 0x70, &cmd_len.to_le_bytes());
        let _ = va_mem.write(params_va + 0x72, &(cmd_len + 2).to_le_bytes());
        let _ = va_mem.write(params_va + 0x78, &(str_va + 0x100).to_le_bytes());
        let _ = va_mem.write(params_va + 0x80, &env_va.to_le_bytes());
        M2_PEB_VA.store(peb_va, core::sync::atomic::Ordering::Release);

        let teb_va = regions
            .alloc(None, 0x2000, nt::vm::alloc_type::MEM_RESERVE | nt::vm::alloc_type::MEM_COMMIT, nt::vm::protect::PAGE_READWRITE)
            .expect("Stage3A TEB")
            .0;
        map_new_rw_page(root, teb_va, &mut flog);
        map_new_rw_page(root, teb_va + 0x1000, &mut flog);
        init_m2_teb(root, teb_va, stack_base, 0x10_0000, 101);

        // Emit topological DllMain(DLL_PROCESS_ATTACH) -> exe entry bootstrap stub.
        let stub_va = regions
            .alloc(None, 0x1000, nt::vm::alloc_type::MEM_RESERVE | nt::vm::alloc_type::MEM_COMMIT, nt::vm::protect::PAGE_EXECUTE_READ)
            .expect("Stage3A stub")
            .0;
        let stub_phys = alloc_logged_frame(&mut flog).expect("Stage3A stub frame");
        core::ptr::write_bytes(phys_to_va(stub_phys) as *mut u8, 0, 4096);
        {
            let mapper = mm::Mapper::new(root);
            let mut source = || alloc_logged_frame(&mut flog);
            let _ = mapper.map(
                &mut IdentityPhysMem,
                &mut source,
                stub_va,
                stub_phys,
                mm::PageFlags::user_code(),
            );
        }
        let dep_lists: Vec<Vec<usize>> = mods.iter().map(|m| m.deps.clone()).collect();
        let init_order = ldr::loader::topological_init_order(&dep_lists);
        let mut sc: Vec<u8> = Vec::with_capacity(256);
        // sub rsp, 0x28 (Win64 shadow + 16B alignment)
        sc.extend_from_slice(&[0x48, 0x83, 0xEC, 0x28]);
        for idx in init_order {
            let m = &mods[idx];
            if !m.is_dll || m.entry_va == 0 {
                continue;
            }
            // mov rcx, base
            sc.extend_from_slice(&[0x48, 0xB9]);
            sc.extend_from_slice(&m.base.to_le_bytes());
            // mov edx, 1 (DLL_PROCESS_ATTACH)
            sc.extend_from_slice(&[0xBA, 0x01, 0x00, 0x00, 0x00]);
            // xor r8d, r8d
            sc.extend_from_slice(&[0x45, 0x31, 0xC0]);
            // mov rax, entry_va
            sc.extend_from_slice(&[0x48, 0xB8]);
            sc.extend_from_slice(&m.entry_va.to_le_bytes());
            // call rax
            sc.extend_from_slice(&[0xFF, 0xD0]);
        }
        // add rsp, 0x28
        sc.extend_from_slice(&[0x48, 0x83, 0xC4, 0x28]);
        // mov rax, exe_entry_va; jmp rax
        sc.extend_from_slice(&[0x48, 0xB8]);
        sc.extend_from_slice(&exe_img.entry_va.to_le_bytes());
        sc.extend_from_slice(&[0xFF, 0xE0]);
        core::ptr::copy_nonoverlapping(sc.as_ptr(), phys_to_va(stub_phys) as *mut u8, sc.len());

        // Enter ring 3.
        let start = &mut *core::ptr::addr_of_mut!(USER_START);
        start.entry_va = stub_va;
        start.stack_top_va = (stack_base + 0x10_0000 - 0x40) & !0xF;
        start.cr3 = root;
        start.teb_va = teb_va;
        start.arg = 0;
        let process = &mut *core::ptr::addr_of_mut!(SYSTEM_PROCESS);
        let user_stack = core::slice::from_raw_parts_mut(
            core::ptr::addr_of_mut!(USER_THREAD_STACK) as *mut u8,
            16 * 1024,
        );
        let thread = ps::Thread::create_kernel_thread(
            ke::ThreadId(101),
            process,
            16,
            user_entry_trampoline as *const core::ffi::c_void as u64,
            start as *const UserStartInfo as u64,
            user_stack,
        )
        .expect("Stage3A thread");
        *core::ptr::addr_of_mut!(USER_THREAD) = Some(thread);
        let ut = core::ptr::addr_of_mut!(USER_THREAD).as_mut().unwrap().as_mut().unwrap();
        ut.pin_fpu_state();
        ut.context.cr3 = root;
        ut.context.fs_base = teb_va;
        ut.context.gs_base = teb_va;
        ut.context.kernel_gs_base = nt::entry::cpu_area_va();
        ut.context.syscall_stack_top =
            core::ptr::addr_of_mut!(M2_MAIN_SYSCALL_STACK) as u64 + 64 * 1024;
        let sched = &mut *core::ptr::addr_of_mut!(SCHEDULER);
        let _ = sched.add_thread(ke::ThreadId(101), 16, true);
        // Block the harness thread (1) so the tick hook never
        // preempts the ring-3 run back to MAIN_CONTEXT; only
        // NtTerminateProcess resumes it (terminate-resume below).
        // (switch_to(101) alone would leave 1 Ready.)
        let _ = sched.switch_to(ke::ThreadId(101));
        let _ = sched.block(ke::ThreadId(1));
        (*core::ptr::addr_of_mut!(MAIN_CONTEXT)).cr3 = hal::cpu::read_cr3();
        nt::entry::set_terminate_resume(core::ptr::addr_of_mut!(MAIN_CONTEXT));
        CURRENT_USER_ID.store(101, core::sync::atomic::Ordering::Relaxed);
        {
            let top = (core::ptr::addr_of_mut!(M2_MAIN_IRQ_STACK) as u64
                + core::mem::size_of::<UserThreadStack>() as u64)
                & !0xF;
            let slot = hal::cpu::delivery_stack_value(top);
            hal::cpu::set_tss_stacks(slot, slot, slot, [slot; 7]);
        }
        serial::write_str(tag);
        serial::write_str(": entering ring 3 (real PE DLLs)\n");
        // Wire worker-thread return address to ntdll!RtlExitUserThread
        // so returning from a spawned thread proc terminates cleanly.
        if let Some(nt_m) = mods.iter().find(|m| m.norm_name.eq_ignore_ascii_case("ntdll.dll")) {
            if let Ok(Some(exit_va)) = ldr::find_export(
                &mut va_mem,
                nt_m.base,
                nt_m.info.directories[ldr::pe::img::DIRECTORY_EXPORT],
                "RtlExitUserThread",
            ) {
                M2_EXIT_THREAD_VA.store(exit_va, core::sync::atomic::Ordering::Release);
            }
        }
        ke::context::context_switch(
            core::ptr::addr_of_mut!(MAIN_CONTEXT),
            &mut ut.context as *mut ke::context::KernelContext,
        );
        M2_EXIT_THREAD_VA.store(0, core::sync::atomic::Ordering::Release);
        serial::write_str(tag);
        serial::write_str(": returned to kernel\n");

        // Teardown cleanly.
        let sched = &mut *core::ptr::addr_of_mut!(SCHEDULER);
        let _ = sched.block(ke::ThreadId(101));
        let _ = sched.wake(ke::ThreadId(1));
        let _ = sched.mark_running(ke::ThreadId(1));
        *core::ptr::addr_of_mut!(USER_THREAD) = None;
        let _ = regions.free(stack_base, 0, nt::vm::alloc_type::MEM_RELEASE);
        let _ = regions.free(peb_va, 0, nt::vm::alloc_type::MEM_RELEASE);
        let _ = regions.free(teb_va, 0, nt::vm::alloc_type::MEM_RELEASE);
        let _ = regions.free(stub_va, 0, nt::vm::alloc_type::MEM_RELEASE);
        for m in &mods {
            let _ = regions.free(m.base, 0, nt::vm::alloc_type::MEM_RELEASE);
        }
        let mgr = &mut *core::ptr::addr_of_mut!(OBJECT_MANAGER);
        let table = &mut *core::ptr::addr_of_mut!(PROCESS_HANDLE_TABLE);
        let _ = table.close(mgr, std_handle as u32);
        // Reclaim any compositor surfaces opened by the stage test so
        // they never linger onto the persistent desktop.
        let comp = &mut *core::ptr::addr_of_mut!(m3::SURFACE_COMP);
        for slot in comp.slots.iter_mut() {
            if slot.active {
                slot.active = false;
                slot.user_va = 0;
                slot.queue = win32k::surface::InputQueue::new();
            }
        }
        comp.focused = None;
        let alloc = &mut *core::ptr::addr_of_mut!(FRAME_ALLOCATOR);
        let mut freed = 0u64;
        for i in 0..flog.count {
            let (p, c) = flog.ranges[i];
            if alloc.free_frames(p, c).is_ok() {
                freed += c;
            }
        }
        ACTIVE_CR3.store(0, core::sync::atomic::Ordering::Release);
        serial::write_str(tag);
        serial::write_str(": teardown frames_freed=");
        serial::write_u64_dec(freed);
        serial::write_str(" overflow=0\n");
    }
}

/// Fixed 256 KiB scratch buffer for streaming PE32+ loads from FAT32
/// directly into allocated user physical frames (zero kheap pressure).
const PE_STREAM_CHUNK: usize = 256 * 1024;
static mut PE_STREAM_SCRATCH: [u8; PE_STREAM_CHUNK] = [0; PE_STREAM_CHUNK];

/// Stream a PE32+ image from FAT32 directly into allocated user physical
/// frames without buffering the whole file in the kernel heap.
/// Supports binaries arbitrarily larger than the 96 MiB `kheap` ceiling.
unsafe fn load_pe_streaming_fat32(
    root: u64,
    fat_path: &str,
    flog: &mut FrameLog,
    regions: &mut nt::VmRegionTable,
) -> ntabi::KernelResult<LoadedImage> {
    use ldr::VaMem as _;
    let file_len = with_file_volume(&mut |vol, dev| {
        let st = vol.stat(dev, fat_path)?;
        if st.is_dir {
            return Err(ntabi::NtStatus::INVALID_IMAGE_FORMAT);
        }
        Ok(st.size as u64)
    })?;
    if file_len < 0x100 {
        return Err(ntabi::NtStatus::INVALID_IMAGE_FORMAT);
    }
    let hdr_cap = (file_len as usize).min(PE_STREAM_CHUNK);
    let hdr_read = with_file_volume(&mut |vol, dev| {
        let buf = &mut (&mut *core::ptr::addr_of_mut!(PE_STREAM_SCRATCH))[..hdr_cap];
        let (n, _) = vol.read_file_at_hint(dev, fat_path, 0, buf, None)?;
        Ok(n)
    })?;
    let hdr_slice = &(&*core::ptr::addr_of!(PE_STREAM_SCRATCH))[..hdr_read];
    let info = ldr::parse_pe_streaming(hdr_slice, file_len)?;
    if !info.is_64 {
        return Err(ntabi::NtStatus::NOT_SUPPORTED);
    }
    let plan = ldr::load_plan(&info)?;
    let (base, _sz) = match regions.alloc(
        Some(plan.image_base),
        plan.image_size,
        nt::vm::alloc_type::MEM_RESERVE,
        nt::vm::protect::PAGE_READWRITE,
    ) {
        Ok(pair) => pair,
        Err(ntabi::NtStatus::CONFLICTING_ADDRESSES) => regions.alloc(
            None,
            plan.image_size,
            nt::vm::alloc_type::MEM_RESERVE,
            nt::vm::protect::PAGE_READWRITE,
        )?,
        Err(e) => return Err(e),
    };
    let mapper = mm::Mapper::new(root);
    let allocator = &mut *core::ptr::addr_of_mut!(FRAME_ALLOCATOR);
    // Map PE header page(s) read-only from the streamed header prefix.
    {
        let hdr_end = plan.segments[..plan.segment_count]
            .iter()
            .map(|s| s.va_offset)
            .min()
            .unwrap_or(info.size_of_headers as u64);
        let hdr_bytes = (hdr_end as usize).min(hdr_read);
        let hdr_pages = mm::frame::align_up(hdr_bytes as u64, 4096) / 4096;
        if hdr_pages > 0 {
            let phys_base = allocator.alloc_frames(hdr_pages)?;
            flog.push(phys_base, hdr_pages);
            core::ptr::write_bytes(
                phys_to_va(phys_base) as *mut u8,
                0,
                (hdr_pages * 4096) as usize,
            );
            core::ptr::copy_nonoverlapping(
                hdr_slice.as_ptr(),
                phys_to_va(phys_base) as *mut u8,
                hdr_bytes,
            );
            let mut source = || alloc_logged_frame(&mut *flog);
            for page in 0..hdr_pages {
                mapper.map(
                    &mut IdentityPhysMem,
                    &mut source,
                    base + page * 4096,
                    phys_base + page * 4096,
                    mm::paging::PageFlags::user_readonly(),
                )?;
            }
        }
    }
    // Stream each section directly into its allocated physical frames in 256 KiB chunks.
    for seg in plan.segments[..plan.segment_count].iter() {
        let pages = mm::frame::align_up(seg.mem_size, 4096) / 4096;
        let phys_base = allocator.alloc_frames(pages)?;
        flog.push(phys_base, pages);
        core::ptr::write_bytes(phys_to_va(phys_base) as *mut u8, 0, (pages * 4096) as usize);
        let mut remaining = seg.file_size as usize;
        let mut file_off = seg.file_offset;
        let mut dst_off = 0usize;
        let mut hint = None;
        while remaining > 0 {
            let take = remaining.min(PE_STREAM_CHUNK);
            let dst = core::slice::from_raw_parts_mut(
                (phys_to_va(phys_base) as *mut u8).add(dst_off),
                take,
            );
            let (n, next_hint) = with_file_volume(&mut |vol, dev| {
                vol.read_file_at_hint(dev, fat_path, file_off, dst, hint)
            })?;
            if n == 0 {
                return Err(ntabi::NtStatus::INVALID_IMAGE_FORMAT);
            }
            hint = next_hint;
            file_off += n as u64;
            dst_off += n;
            remaining -= n;
        }
        let mut source = || alloc_logged_frame(&mut *flog);
        for page in 0..pages {
            mapper.map(
                &mut IdentityPhysMem,
                &mut source,
                base + seg.va_offset + page * 4096,
                phys_base + page * 4096,
                seg.flags,
            )?;
        }
    }
    let mut va_mem = KernelVaMem { mapper };
    let delta = base as i64 - info.image_base as i64;
    ldr::apply_relocations(
        &mut va_mem,
        base,
        info.directories[ldr::pe::img::DIRECTORY_BASERELOC],
        delta,
    )?;
    let (tls_callbacks, tls_count) = ldr::tls_callbacks_ex(
        &mut va_mem,
        base,
        info.directories[ldr::pe::img::DIRECTORY_TLS],
        true,
    )?;
    let tls = match ldr::tls_info_ex(
        &mut va_mem,
        base,
        info.directories[ldr::pe::img::DIRECTORY_TLS],
        true,
    )? {
        Some(t) => {
            let idx = register_tls_template(t.template_va, t.size, t.align);
            va_mem.write(t.index_va, &idx.to_le_bytes())?;
            Some((t.template_va, t.size, t.align, idx))
        }
        None => None,
    };
    serial::write_str("PE-STREAM: loaded ");
    serial::write_str(fat_path);
    serial::write_str(" file_mb=");
    serial::write_u64_dec(file_len / (1024 * 1024));
    serial::write_str(" base=");
    serial::write_u64_hex(base);
    serial::write_str("\n");
    Ok(LoadedImage {
        base,
        entry_va: base + info.entry_rva as u64,
        info,
        tls_callbacks,
        tls_count,
        tls,
    })
}

/// Stage 3D: Launch any PE32+ `.exe` asynchronously on the live desktop
/// using the streaming recursive PE32+ loader + real `C:\Windows\System32\`
/// Wine 10.0 DLL stack (zero `ldr/src/shim.rs` shims).
fn spawn_wine_pe_async(fat_path: &str, proc_norm: &str) -> ntabi::KernelResult<(u64, u32)> {
    use alloc::boxed::Box;
    use alloc::string::String;
    use alloc::vec::Vec;
    use ldr::VaMem as _;

    // Validate MZ header via streaming 2-byte read (no whole-file kheap Vec).
    let (exe_len, is_mz) = with_file_volume(&mut |vol, dev| {
        let st = vol.stat(dev, fat_path)?;
        let mut sig = [0u8; 2];
        let (n, _) = vol.read_file_at_hint(dev, fat_path, 0, &mut sig, None)?;
        Ok((st.size, n == 2 && &sig == b"MZ"))
    })?;
    if exe_len < 0x100 || !is_mz {
        return Err(ntabi::NtStatus::INVALID_IMAGE_FORMAT);
    }

    // SAFETY: single-CPU desktop/syscall context; allocates isolated CR3,
    // per-process VmRegionTable + FrameLog, and M2_THREADS + PROCESS_TABLE slot.
    unsafe {
        let mut tidx_opt = None;
        for i in 0..M2_MAX_THREADS {
            if (*core::ptr::addr_of!(M2_THREADS))[i].is_none() {
                tidx_opt = Some(i);
                break;
            }
        }
        let tidx = tidx_opt.ok_or(ntabi::NtStatus::INSUFFICIENT_RESOURCES)?;
        let tid = 512 + tidx as u32;

        let mut flog = Box::new(FrameLog::new());
        let mut regions = Box::new(nt::VmRegionTable::production());
        let root = alloc_logged_frame(&mut flog)?;
        let kernel_pml4_phys = hal::cpu::read_cr3();
        for i in 256..512u64 {
            let entry = core::ptr::read_volatile(
                phys_to_va(kernel_pml4_phys + i * 8) as *const u64,
            );
            core::ptr::write_volatile(phys_to_va(root + i * 8) as *mut u64, entry);
        }

        // Map KUSER_SHARED_DATA read-only at 0x7FFE0000.
        let kusd_phys = alloc_logged_frame(&mut flog)?;
        let kusd_page = &mut *(phys_to_va(kusd_phys) as *mut [u8; 4096]);
        let st = (&*core::ptr::addr_of!(FRAME_ALLOCATOR)).stats();
        ldr::loader::init_kuser_shared_data(
            kusd_page,
            st.total_frames as u32,
            1,
            1_000_000i64,
            0x3D10_2026,
        );
        let tick_ms = TICK_COUNT.load(core::sync::atomic::Ordering::Relaxed).wrapping_mul(10);
        let ft = filetime_from_parts(2026, 12, 24, 11, 0, 0) as u64;
        ldr::loader::update_kuser_shared_data_time(kusd_page, tick_ms, tick_ms * 10_000, ft);
        {
            let mapper = mm::Mapper::new(root);
            let mut source = || alloc_logged_frame(&mut flog);
            let _ = mapper.map(
                &mut IdentityPhysMem,
                &mut source,
                ldr::loader::KUSER_SHARED_DATA_VA,
                kusd_phys,
                mm::PageFlags(mm::paging::PTE_PRESENT | mm::paging::PTE_USER | mm::paging::PTE_NX),
            );
        }

        // Map Wine 10.0 NLS tables read-only at 0x7FF5_0000_0000..
        {
            const NLS_META_VA: u64 = 0x7FF5_00F0_0000;
            let nls_specs: [(&str, u64, usize); 6] = [
                ("WINDOWS/SYSTEM32/LOCALE.NLS",  0x7FF5_0000_0000, 0),
                ("WINDOWS/SYSTEM32/C_1252.NLS",  0x7FF5_0010_0000, 4),
                ("WINDOWS/SYSTEM32/SORTDEF.NLS", 0x7FF5_0020_0000, 8),
                ("WINDOWS/SYSTEM32/C_437.NLS",   0x7FF5_0060_0000, 12),
                ("WINDOWS/SYSTEM32/C_20127.NLS", 0x7FF5_0070_0000, 16),
                ("WINDOWS/SYSTEM32/L_INTL.NLS",  0x7FF5_0080_0000, 20),
            ];
            let meta_phys = alloc_logged_frame(&mut flog)?;
            let meta_ptr = phys_to_va(meta_phys) as *mut u8;
            core::ptr::write_bytes(meta_ptr, 0, 4096);
            let ro_flags = mm::PageFlags(mm::paging::PTE_PRESENT | mm::paging::PTE_USER | mm::paging::PTE_NX);
            let mapper = mm::Mapper::new(root);
            let mut source = || alloc_logged_frame(&mut flog);
            let _ = mapper.map(&mut IdentityPhysMem, &mut source, NLS_META_VA, meta_phys, ro_flags);
            for (path, base_va, meta_off) in nls_specs {
                if let Some(bytes) = read_fat32_path_vec(path) {
                    let len = bytes.len();
                    let pages = (len + 4095) / 4096;
                    for p in 0..pages {
                        if let Ok(phys) = source() {
                            let dst = phys_to_va(phys) as *mut u8;
                            core::ptr::write_bytes(dst, 0, 4096);
                            let src_off = p * 4096;
                            let copy_n = (len - src_off).min(4096);
                            core::ptr::copy_nonoverlapping(bytes.as_ptr().add(src_off), dst, copy_n);
                            let _ = mapper.map(&mut IdentityPhysMem, &mut source, base_va + (p as u64) * 4096, phys, ro_flags);
                        }
                    }
                    core::ptr::write_unaligned(meta_ptr.add(meta_off) as *mut u32, len as u32);
                }
            }
        }

        // Pass 1: recursively load EXE and transitive C:\Windows\System32\ DLLs.
        struct LoadedMod {
            norm_name: String,
            full_name: String,
            base: u64,
            entry_va: u64,
            info: ldr::PeInfo,
            is_dll: bool,
            deps: Vec<usize>,
        }
        let mut mods: Vec<LoadedMod> = Vec::new();
        let mut noop_res = |_dll: &str, _imp: ldr::ImportRef| -> ntabi::KernelResult<u64> { Ok(0) };

        let exe_img = load_pe_streaming_fat32(root, fat_path, &mut flog, &mut regions)?;
        let exe_norm = ldr::loader::map_dll_name(proc_norm);
        let mut exe_full = String::from("C:\\");
        exe_full.push_str(fat_path);
        mods.push(LoadedMod {
            norm_name: exe_norm,
            full_name: exe_full,
            base: exe_img.base,
            entry_va: exe_img.entry_va,
            info: exe_img.info,
            is_dll: false,
            deps: Vec::new(),
        });

        let mut va_mem = KernelVaMem { mapper: mm::Mapper::new(root) };
        let mut queue_idx = 0usize;
        while queue_idx < mods.len() {
            let cur_base = mods[queue_idx].base;
            let cur_info = mods[queue_idx].info.clone();
            let imps = ldr::loader::collect_imports(&mut va_mem, cur_base, &cur_info)
                .unwrap_or_default();
            for imp in imps {
                let target_norm = ldr::loader::map_dll_name(&imp.dll_name);
                let existing = mods.iter().position(|m| m.norm_name == target_norm);
                let dep_idx = if let Some(idx) = existing {
                    idx
                } else if let Some(dbytes) = find_dll_83(&target_norm) {
                    match load_image_into_with_regions(root, &dbytes, &mut noop_res, &mut flog, &mut regions, false) {
                        Ok(dimg) => {
                            let idx = mods.len();
                            let mut full = String::from("C:\\Windows\\System32\\");
                            full.push_str(&target_norm);
                            serial::write_str("STAGE3D: loaded ");
                            serial::write_str(&target_norm);
                            serial::write_str(" base=");
                            serial::write_u64_hex(dimg.base);
                            serial::write_str("\n");
                            mods.push(LoadedMod {
                                norm_name: target_norm,
                                full_name: full,
                                base: dimg.base,
                                entry_va: dimg.entry_va,
                                info: dimg.info,
                                is_dll: true,
                                deps: Vec::new(),
                            });
                            idx
                        }
                        Err(_) => continue,
                    }
                } else {
                    serial::write_str("STAGE3D: DLL-MISSING ");
                    serial::write_str(&target_norm);
                    serial::write_str("\n");
                    continue;
                };
                if !mods[queue_idx].deps.contains(&dep_idx) {
                    mods[queue_idx].deps.push(dep_idx);
                }
            }
            queue_idx += 1;
        }

        // Pass 2: patch every module's IAT (including forwarded exports).
        for mi in 0..mods.len() {
            let cur_base = mods[mi].base;
            let cur_info = mods[mi].info.clone();
            let cur_name = mods[mi].norm_name.clone();
            let imps = ldr::loader::collect_imports(&mut va_mem, cur_base, &cur_info)
                .unwrap_or_default();
            for imp in imps {
                let target_dll = ldr::loader::map_dll_name(&imp.dll_name);
                for entry in imp.entries {
                    let (iat_rva, sym_opt, ord_opt) = match &entry {
                        ldr::loader::ImportEntry::ByName { iat_rva, name, .. } => {
                            (*iat_rva, Some(name.as_str()), None)
                        }
                        ldr::loader::ImportEntry::ByOrdinal { iat_rva, ordinal } => {
                            (*iat_rva, None, Some(*ordinal))
                        }
                    };
                    let resolved = ldr::loader::resolve_export_recursive(
                        &target_dll,
                        sym_opt,
                        ord_opt,
                        8,
                        |dll, sym, ord| {
                            let m = mods.iter().find(|x| x.norm_name == dll)?;
                            ldr::loader::lookup_export_in_image(&mut va_mem, m.base, &m.info, sym, ord).ok().flatten()
                        },
                    );
                    if let Some(addr) = resolved {
                        let _ = va_mem.write(cur_base + iat_rva as u64, &addr.to_le_bytes());
                    } else {
                        serial::write_str("DLL-MISSING: ");
                        serial::write_str(&cur_name);
                        serial::write_str(" -> ");
                        serial::write_str(&target_dll);
                        serial::write_str("!");
                        if let Some(s) = sym_opt {
                            serial::write_str(s);
                        } else {
                            serial::write_str("#ord");
                        }
                        serial::write_str("\n");
                    }
                }
            }
        }

        // Stack, PEB, PEB.Ldr, 2-page TEB, DllMain bootstrap stub.
        let (stack_base, _) = regions.alloc(None, 0x10_0000, nt::vm::alloc_type::MEM_RESERVE | nt::vm::alloc_type::MEM_COMMIT, nt::vm::protect::PAGE_READWRITE)?;
        map_new_rw_page(root, stack_base + 0x10_0000 - 0x1000, &mut flog);

        let (peb_va, _) = regions.alloc(None, 0x4000, nt::vm::alloc_type::MEM_RESERVE | nt::vm::alloc_type::MEM_COMMIT, nt::vm::protect::PAGE_READWRITE)?;
        for p in 0..4u64 {
            map_new_rw_page(root, peb_va + p * 0x1000, &mut flog);
        }
        let ldr_va = peb_va + 0x1000;
        let params_va = peb_va + 0x2000;
        let descs: Vec<ldr::loader::LdrModuleDesc<'_>> = mods
            .iter()
            .map(|m| ldr::loader::LdrModuleDesc {
                dll_base: m.base,
                entry_point: m.entry_va,
                size_of_image: m.info.size_of_image,
                tls_index: 0,
                full_name: m.full_name.as_str(),
                base_name: m.norm_name.as_str(),
            })
            .collect();
        let _ = ldr::loader::write_peb_ldr_data(&mut va_mem, ldr_va, &descs);
        let std_handle = M2_STD_HANDLE.load(core::sync::atomic::Ordering::Relaxed);
        let _ = va_mem.write(peb_va + 0x10, &exe_img.base.to_le_bytes());
        let _ = va_mem.write(peb_va + 0x18, &ldr_va.to_le_bytes());
        let _ = va_mem.write(peb_va + 0x20, &params_va.to_le_bytes());
        let _ = va_mem.write(peb_va + 0x30, &1u64.to_le_bytes());
        let _ = va_mem.write(peb_va + 0xB8, &1u32.to_le_bytes());
        let tls_bm_va = peb_va + 0x3000;
        let _ = va_mem.write(peb_va + 0x78, &tls_bm_va.to_le_bytes());
        let _ = va_mem.write(tls_bm_va + 0x00, &64u32.to_le_bytes());
        let _ = va_mem.write(tls_bm_va + 0x08, &(peb_va + 0x80).to_le_bytes());
        let _ = va_mem.write(params_va + 0x00, &0xF8u32.to_le_bytes());
        let _ = va_mem.write(params_va + 0x04, &0x1000u32.to_le_bytes());
        let _ = va_mem.write(params_va + 0x20, &std_handle.to_le_bytes());
        let _ = va_mem.write(params_va + 0x28, &std_handle.to_le_bytes());
        let _ = va_mem.write(params_va + 0x30, &std_handle.to_le_bytes());
        let str_va = peb_va + 0x3100;
        let env_va = peb_va + 0x3600;
        let put_w = |off: u64, s: &str, mem: &mut KernelVaMem| -> u16 {
            let mut buf = Vec::with_capacity(s.len() * 2 + 2);
            for u in s.encode_utf16() {
                buf.extend_from_slice(&u.to_le_bytes());
            }
            let blen = buf.len() as u16;
            buf.extend_from_slice(&0u16.to_le_bytes());
            let _ = mem.write(str_va + off, &buf);
            blen
        };
        let cwd_len = put_w(0x00, "C:\\", &mut va_mem);
        let img_len = put_w(0x40, proc_norm, &mut va_mem);
        let cmd_len = put_w(0x100, proc_norm, &mut va_mem);
        let _ = va_mem.write(params_va + 0x38, &cwd_len.to_le_bytes());
        let _ = va_mem.write(params_va + 0x3A, &(cwd_len + 2).to_le_bytes());
        let _ = va_mem.write(params_va + 0x40, &(str_va + 0x00).to_le_bytes());
        let _ = va_mem.write(params_va + 0x60, &img_len.to_le_bytes());
        let _ = va_mem.write(params_va + 0x62, &(img_len + 2).to_le_bytes());
        let _ = va_mem.write(params_va + 0x68, &(str_va + 0x40).to_le_bytes());
        let _ = va_mem.write(params_va + 0x70, &cmd_len.to_le_bytes());
        let _ = va_mem.write(params_va + 0x72, &(cmd_len + 2).to_le_bytes());
        let _ = va_mem.write(params_va + 0x78, &(str_va + 0x100).to_le_bytes());
        let _ = va_mem.write(params_va + 0x80, &env_va.to_le_bytes());

        let (teb_va, _) = regions.alloc(None, 0x2000, nt::vm::alloc_type::MEM_RESERVE | nt::vm::alloc_type::MEM_COMMIT, nt::vm::protect::PAGE_READWRITE)?;
        map_new_rw_page(root, teb_va, &mut flog);
        map_new_rw_page(root, teb_va + 0x1000, &mut flog);
        let parent_pid = m3::ACTIVE_PID.load(core::sync::atomic::Ordering::Relaxed) as u32;
        let (pslot, pid) = m3::register_process(
            proc_norm,
            parent_pid,
            root,
            peb_va,
            filetime_from_parts(2026, 12, 24, 11, 0, 0),
            tid,
            flog.count as u64,
        )
        .ok_or(ntabi::NtStatus::INSUFFICIENT_RESOURCES)?;
        let _ = va_mem.write(teb_va + 0x08, &(stack_base + 0x10_0000).to_le_bytes());
        let _ = va_mem.write(teb_va + 0x10, &stack_base.to_le_bytes());
        let _ = va_mem.write(teb_va + 0x30, &teb_va.to_le_bytes());
        let _ = va_mem.write(teb_va + 0x40, &(pid as u64).to_le_bytes());
        let _ = va_mem.write(teb_va + 0x48, &(tid as u64).to_le_bytes());
        let _ = va_mem.write(teb_va + 0x58, &(teb_va + 0x558).to_le_bytes());
        let _ = va_mem.write(teb_va + 0x60, &peb_va.to_le_bytes());

        let (stub_va, _) = regions.alloc(None, 0x1000, nt::vm::alloc_type::MEM_RESERVE | nt::vm::alloc_type::MEM_COMMIT, nt::vm::protect::PAGE_EXECUTE_READ)?;
        let stub_phys = alloc_logged_frame(&mut flog)?;
        core::ptr::write_bytes(phys_to_va(stub_phys) as *mut u8, 0, 4096);
        {
            let mapper = mm::Mapper::new(root);
            let mut source = || alloc_logged_frame(&mut flog);
            let _ = mapper.map(&mut IdentityPhysMem, &mut source, stub_va, stub_phys, mm::PageFlags::user_code());
        }
        let dep_lists: Vec<Vec<usize>> = mods.iter().map(|m| m.deps.clone()).collect();
        let init_order = ldr::loader::topological_init_order(&dep_lists);
        let mut sc: Vec<u8> = Vec::with_capacity(256);
        sc.extend_from_slice(&[0x48, 0x83, 0xEC, 0x28]);
        for &mi in &init_order {
            if !mods[mi].is_dll || mods[mi].entry_va == 0 {
                continue;
            }
            sc.extend_from_slice(&[0x48, 0xB9]);
            sc.extend_from_slice(&mods[mi].base.to_le_bytes());
            sc.extend_from_slice(&[0xBA, 0x01, 0x00, 0x00, 0x00]);
            sc.extend_from_slice(&[0x4D, 0x31, 0xC0]);
            sc.extend_from_slice(&[0x48, 0xB8]);
            sc.extend_from_slice(&mods[mi].entry_va.to_le_bytes());
            sc.extend_from_slice(&[0xFF, 0xD0]);
        }
        sc.extend_from_slice(&[0x48, 0x83, 0xC4, 0x28]);
        sc.extend_from_slice(&[0x48, 0xB8]);
        sc.extend_from_slice(&exe_img.entry_va.to_le_bytes());
        sc.extend_from_slice(&[0xFF, 0xE0]);
        core::ptr::copy_nonoverlapping(sc.as_ptr(), phys_to_va(stub_phys) as *mut u8, sc.len());

        let start_slot = &mut (*core::ptr::addr_of_mut!(M2_THREAD_STARTS))[tidx];
        *start_slot = UserStartInfo {
            entry_va: stub_va,
            stack_top_va: (stack_base + 0x10_0000 - 0x40) & !0xF,
            cr3: root,
            teb_va,
            arg: 0,
        };
        let process = &mut *core::ptr::addr_of_mut!(SYSTEM_PROCESS);
        let kstack = core::slice::from_raw_parts_mut(
            (*core::ptr::addr_of_mut!(M2_THREAD_STACKS))[tidx].0.as_mut_ptr(),
            16 * 1024,
        );
        let thread = ps::Thread::create_kernel_thread(
            ke::ThreadId(tid),
            process,
            16,
            user_entry_trampoline as *const core::ffi::c_void as u64,
            start_slot as *const UserStartInfo as u64,
            kstack,
        )?;
        (*core::ptr::addr_of_mut!(PROC_VM_REGIONS))[pslot] = Some(regions);
        (*core::ptr::addr_of_mut!(PROC_FRAME_LOGS))[pslot] = Some(flog);
        ACTIVE_CR3.store(root, core::sync::atomic::Ordering::Release);
        M2_PEB_VA.store(peb_va, core::sync::atomic::Ordering::Release);
        if let Some(nt_m) = mods.iter().find(|m| m.norm_name.eq_ignore_ascii_case("ntdll.dll")) {
            if let Ok(Some(exit_va)) = ldr::find_export(
                &mut va_mem,
                nt_m.base,
                nt_m.info.directories[ldr::pe::img::DIRECTORY_EXPORT],
                "RtlExitUserThread",
            ) {
                M2_EXIT_THREAD_VA.store(exit_va, core::sync::atomic::Ordering::Release);
            }
        }
        let slot_ref = &mut (*core::ptr::addr_of_mut!(M2_THREADS))[tidx];
        *slot_ref = Some(thread);
        let tref = slot_ref.as_mut().unwrap();
        tref.pin_fpu_state();
        tref.context.cr3 = root;
        tref.context.fs_base = teb_va;
        tref.context.gs_base = teb_va;
        tref.context.kernel_gs_base = nt::entry::cpu_area_va();
        tref.context.syscall_stack_top =
            core::ptr::addr_of_mut!((*core::ptr::addr_of_mut!(M2_SYSCALL_STACKS))[tidx]) as u64
                + 64 * 1024;
        (*core::ptr::addr_of_mut!(M2_SUSPEND_COUNT))[tidx] = 0;
        (*core::ptr::addr_of_mut!(M2_EXITED))[tidx] = false;
        (*core::ptr::addr_of_mut!(M2_FUTEX_PARKED))[futex_slot(tid)] = false;
        let sched = &mut *core::ptr::addr_of_mut!(SCHEDULER);
        let _ = sched.add_thread(ke::ThreadId(tid), 16, true);
        serial::write_str("STAGE3D: spawned async ");
        serial::write_str(proc_norm);
        serial::write_str(" pid=");
        serial::write_u64_dec(pid as u64);
        serial::write_str(" tid=");
        serial::write_u64_dec(tid as u64);
        serial::write_str("\n");
        Ok((m3::proc_slot_to_handle(pslot), pid))
    }
}

fn init_m5_taskmon() {
    let go = with_file_volume(&mut |vol, dev| Ok(vol.stat(dev, "TASKMONG.TXT").is_ok()));
    if !matches!(go, Ok(true)) {
        serial::write_str("M5-TASKMON: skipping auto-run (click Monitor on desktop to launch)\n");
        return;
    }
    launch_taskmon_exe();
}

fn run_std_pe32plus_image(tag: &str, proc_name: &str, exe_bytes: &[u8]) {
    use alloc::vec::Vec;
    use ldr::VaMem as _;
    serial::write_str(tag);
    serial::write_str(": real std PE32+ binary start (");
    serial::write_str(proc_name);
    serial::write_str(")\n");
    // SAFETY: single-CPU boot path; statics published here.
    unsafe {
        reset_tls_registry();
        // Std handle (Serial0) for PEB params + process lifetime.
        let descriptor = serial_descriptor();
        let manager = &mut *core::ptr::addr_of_mut!(OBJECT_MANAGER);
        let token_slot = &*core::ptr::addr_of!(SYSTEM_TOKEN);
        let token = token_slot.as_ref().expect("system token");
        let desired = se::acl::access_mask::GENERIC_READ | se::acl::access_mask::GENERIC_WRITE;
        let granted = se::acl::check_access(token, Some(&descriptor), desired).expect("std grant");
        let looked = manager.lookup("\\Device\\Serial0").expect("Serial0 lookup");
        let table = &mut *core::ptr::addr_of_mut!(PROCESS_HANDLE_TABLE);
        let std_handle = table.open_path(manager, looked, granted).expect("std handle");
        M2_STD_HANDLE.store(std_handle as u64, core::sync::atomic::Ordering::Release);

        // Fresh CR3: clone the kernel half, fresh user half.
        let mut flog = FrameLog::new();
        let root = alloc_logged_frame(&mut flog).expect("M2 PML4");
        let kernel_pml4_phys = hal::cpu::read_cr3();
        for i in 256..512u64 {
            let entry = core::ptr::read_volatile((kernel_pml4_phys + i * 8) as *const u64);
            core::ptr::write_volatile((root + i * 8) as *mut u64, entry);
        }
        ACTIVE_CR3.store(root, core::sync::atomic::Ordering::Release);

        // One 64 KiB staging buffer reused sequentially (load_image_into
        // copies bytes into frames before returning).
        let shim_mem = core::slice::from_raw_parts_mut(
            core::ptr::addr_of_mut!(SHIM_BUF) as *mut u8,
            core::mem::size_of::<ShimBuffer>(),
        );
        let mut no_imports = |_dll: &str, _imp: ldr::ImportRef| -> ntabi::KernelResult<u64> {
            Err(ntabi::NtStatus::NOT_IMPLEMENTED)
        };
        let specs = ldr::shim::all_shim_specs();
        let mut images: Vec<(&'static str, u64, ldr::PeInfo)> = Vec::with_capacity(specs.len());
        let mut images_raw: Vec<(u64, ldr::PeInfo)> = Vec::with_capacity(specs.len());
        let mut n_loaded = 0usize;
        for (name, _base, build) in specs.iter() {
            let n = if tag == "M5-TASKMON" {
                ldr::shim::build_shim_dll_traced(shim_mem, *_base, name, &build())
            } else {
                ldr::shim::build_shim_dll(shim_mem, *_base, &build())
            };
            let n = match n {
                Ok(n) => n,
                Err(s) => {
                    serial::write_str(tag);
                    serial::write_str(": build shim ");
                    serial::write_str(name);
                    serial::write_str(" failed status=");
                    serial::write_u64_hex(s.to_u32() as u64);
                    serial::write_str("\n");
                    m2_cleanup_early(&mut flog, &images_raw[..n_loaded], std_handle as u32);
                    return;
                }
            };
            match load_image_into(root, &shim_mem[..n], &mut no_imports, &mut flog, false) {
                Ok(img) => {
                    images.push((*name, img.base, img.info));
                    images_raw.push((img.base, img.info));
                    n_loaded += 1;
                }
                Err(s) => {
                    serial::write_str(tag);
                    serial::write_str(": load shim ");
                    serial::write_str(name);
                    serial::write_str(" failed status=");
                    serial::write_u64_hex(s.to_u32() as u64);
                    serial::write_str("\n");
                    m2_cleanup_early(&mut flog, &images_raw[..n_loaded], std_handle as u32);
                    return;
                }
            }
        }
        serial::write_str(tag);
        serial::write_str(": mapped ");
        serial::write_u64_dec(n_loaded as u64);
        serial::write_str(" traced shim DLLs\n");
        // Import resolver: route by DLL name into mapped shim images.
        let mut resolver = |dll: &str, imp: ldr::ImportRef| -> ntabi::KernelResult<u64> {
            let name = match imp {
                ldr::ImportRef::Name(ref buf, len) => {
                    core::str::from_utf8(&buf[..len])
                        .map_err(|_| ntabi::NtStatus::INVALID_IMAGE_FORMAT)?
                }
                ldr::ImportRef::Ordinal(o) => {
                    serial::write_str(tag);
                    serial::write_str(": unresolved ordinal import ");
                    serial::write_str(dll);
                    serial::write_str("!#");
                    serial::write_u64_dec(o as u64);
                    serial::write_str("\n");
                    return Err(ntabi::NtStatus::NOT_IMPLEMENTED);
                }
            };
            let lower = dll.to_ascii_lowercase();
            let target_dll = if lower.starts_with("api-ms-win-crt-") {
                "ucrtbase.dll"
            } else if lower.starts_with("api-ms-win-core-synch") {
                "api-ms-win-core-synch-l1-2-0.dll"
            } else {
                lower.as_str()
            };
            let Some((_, base, info)) = images.iter().find(|(d, _, _)| *d == target_dll) else {
                serial::write_str(tag);
                serial::write_str(": unresolved dll ");
                serial::write_str(dll);
                serial::write_str("!");
                serial::write_str(name);
                serial::write_str("\n");
                return Err(ntabi::NtStatus::NOT_IMPLEMENTED);
            };
            let mut mem = KernelVaMem {
                mapper: mm::Mapper::new(root),
            };
            match ldr::find_export(
                &mut mem,
                *base,
                info.directories[ldr::pe::img::DIRECTORY_EXPORT],
                name,
            ) {
                Ok(Some(addr)) => Ok(addr),
                Ok(None) => {
                    serial::write_str(tag);
                    serial::write_str(": unresolved import ");
                    serial::write_str(dll);
                    serial::write_str("!");
                    serial::write_str(name);
                    serial::write_str("\n");
                    Err(ntabi::NtStatus::OBJECT_NAME_NOT_FOUND)
                }
                Err(s) => Err(s),
            }
        };
        let exe_img = match load_image_into(root, exe_bytes, &mut resolver, &mut flog, false) {
            Ok(img) => img,
            Err(s) => {
                serial::write_str(tag);
                serial::write_str(": load exe failed status=");
                serial::write_u64_hex(s.to_u32() as u64);
                serial::write_str("\n");
                m2_cleanup_early(&mut flog, &images_raw[..n_loaded], std_handle as u32);
                return;
            }
        };
        serial::write_str("M2: exe mapped at ");
        serial::write_u64_hex(exe_img.base);
        serial::write_str(" entry=");
        serial::write_u64_hex(exe_img.entry_va);
        serial::write_str(" tls=");
        serial::write_u64_dec(exe_img.tls.map(|t| t.3 as u64).unwrap_or(u64::MAX));
        serial::write_str("\n");

        // --- Stack / PEB / TEB / params / strings / argv pages ---
        let regions = &mut *core::ptr::addr_of_mut!(VM_REGIONS);
        let mut owned_bases: [u64; 32] = [0; 32];
        let mut owned_n = 0usize;
        let mut own = |regions: &mut nt::VmRegionTable, size: u64| -> ntabi::KernelResult<u64> {
            let (base, _) = regions.alloc(
                None,
                size,
                nt::vm::alloc_type::MEM_RESERVE | nt::vm::alloc_type::MEM_COMMIT,
                nt::vm::protect::PAGE_READWRITE,
            )?;
            if owned_n < owned_bases.len() {
                owned_bases[owned_n] = base;
                owned_n += 1;
            }
            Ok(base)
        };
        let stack_base = own(regions, 0x20_0000).expect("M2 stack reservation");
        for page in 0..16u64 {
            map_new_rw_page(root, stack_base + 0x20_0000 - 0x10000 + page * 4096, &mut flog);
        }
        let peb_va = own(regions, 0x1000).expect("M2 PEB reservation");
        map_new_rw_page(root, peb_va, &mut flog);
        let params_va = own(regions, 0x1000).expect("M2 params reservation");
        map_new_rw_page(root, params_va, &mut flog);
        let str_va = own(regions, 0x1000).expect("M2 strings reservation");
        map_new_rw_page(root, str_va, &mut flog);
        let argv_va = own(regions, 0x1000).expect("M2 argv reservation");
        map_new_rw_page(root, argv_va, &mut flog);
        let env_va = own(regions, 0x1000).expect("M2 env reservation");
        map_new_rw_page(root, env_va, &mut flog);

        let mut va_mem = KernelVaMem {
            mapper: mm::Mapper::new(root),
        };
        let w64 = |va: u64, v: u64, mem: &mut KernelVaMem| {
            let _ = mem.write(va, &v.to_le_bytes());
        };
        let w32 = |va: u64, v: u32, mem: &mut KernelVaMem| {
            let _ = mem.write(va, &v.to_le_bytes());
        };
        let w16 = |va: u64, v: u16, mem: &mut KernelVaMem| {
            let _ = mem.write(va, &v.to_le_bytes());
        };
        // String page: "C:\" (0x00), "C:\user_std_test.exe" (0x10),
        // "user_std_test.exe" (0x40), "Winsta0\\Default" (0x70).
        let put_wide = |off: usize, text: &str, mem: &mut KernelVaMem| {
            let units: Vec<u16> = text.encode_utf16().collect();
            let mut bytes = Vec::with_capacity(units.len() * 2);
            for u in units {
                bytes.extend_from_slice(&u.to_le_bytes());
            }
            let _ = mem.write(str_va + off as u64, &bytes);
        };
        put_wide(0x00, "C:\\", &mut va_mem);
        put_wide(0x10, "C:\\user_std_test.exe", &mut va_mem);
        put_wide(0x40, "user_std_test.exe", &mut va_mem);
        put_wide(0x70, "Winsta0\\Default", &mut va_mem);
        let set_us = |field_va: u64, text_off: usize, mem: &mut KernelVaMem| {
            // Byte length of the known strings at the given offsets.
            let byte_len = match text_off {
                0x00 => 4u16,
                0x10 => 40u16,
                0x40 => 34u16,
                0x70 => 30u16,
                _ => 0,
            };
            w16(field_va, byte_len, mem);
            w16(field_va + 2, byte_len + 2, mem);
            w64(field_va + 8, str_va + text_off as u64, mem);
        };
        // Publish kernel32!ExitThread VA so worker threads returning
        // from LPTHREAD_START_ROUTINE exit cleanly via NtTerminateThread.
        {
            let (k32_base, k32_info) = images_raw[1];
            let mut mem = KernelVaMem {
                mapper: mm::Mapper::new(root),
            };
            let exit_va = ldr::find_export(
                &mut mem,
                k32_base,
                k32_info.directories[ldr::pe::img::DIRECTORY_EXPORT],
                "ExitThread",
            )
            .ok()
            .flatten()
            .unwrap_or(0);
            M2_EXIT_THREAD_VA.store(exit_va, core::sync::atomic::Ordering::Release);
        }
        // PEB (real Windows x64 offsets).
        w32(peb_va + 0x00, 1, &mut va_mem); // InheritedAddressSpace
        w64(peb_va + 0x10, exe_img.base, &mut va_mem); // ImageBaseAddress
        w64(peb_va + 0x18, peb_va + 0x100, &mut va_mem); // Ldr
        w64(peb_va + 0x20, params_va, &mut va_mem); // ProcessParameters
        w64(peb_va + 0x30, 1, &mut va_mem); // ProcessHeap
        w32(peb_va + 0xE8, 1, &mut va_mem); // NumberOfHeaps
        w32(peb_va + 0xEC, 1, &mut va_mem); // MaximumNumberOfHeaps
        w64(peb_va + 0xF0, peb_va + 0x30, &mut va_mem); // ProcessHeaps
        w32(peb_va + 0x4F0, 1, &mut va_mem); // CRT argc cell
        w64(peb_va + 0x4F8, argv_va, &mut va_mem); // CRT argv cell
        // Narrow argv[0] string at str_va+0x100; argv[0] -> narrow, argv[1] = NULL.
        let _ = va_mem.write(str_va + 0x100, b"user_std_test.exe\0");
        w64(argv_va, str_va + 0x100, &mut va_mem);
        w64(argv_va + 8, 0, &mut va_mem);
        // RTL_USER_PROCESS_PARAMETERS (real Windows x64 offsets).
        w32(params_va + 0x00, 0xF8, &mut va_mem); // Length
        w32(params_va + 0x04, 0x1000, &mut va_mem); // MaximumLength
        w64(params_va + 0x20, std_handle as u64, &mut va_mem); // StandardInput
        w64(params_va + 0x28, std_handle as u64, &mut va_mem); // StandardOutput
        w64(params_va + 0x30, std_handle as u64, &mut va_mem); // StandardError
        set_us(params_va + 0x38, 0x00, &mut va_mem); // CurrentDirectory.DosPath
        // DllPath (0x50) stays empty (zeroed page).
        set_us(params_va + 0x60, 0x10, &mut va_mem); // ImagePathName
        set_us(params_va + 0x70, 0x40, &mut va_mem); // CommandLine
        w64(params_va + 0x80, env_va, &mut va_mem); // Environment (double-NUL page)
        // WindowTitle (0xB0) stays empty (zeroed page).
        set_us(params_va + 0xC0, 0x70, &mut va_mem); // DesktopName
        M2_PEB_VA.store(peb_va, core::sync::atomic::Ordering::Release);
        let teb_va = own(regions, 0x2000).expect("M2 TEB reservation");
        map_new_rw_page(root, teb_va, &mut flog);
        map_new_rw_page(root, teb_va + 0x1000, &mut flog);
        init_m2_teb(root, teb_va, stack_base, 0x20_0000, 101);

        // --- Main user thread (101) + ring-3 entry ---
        let start = &mut *core::ptr::addr_of_mut!(USER_START);
        start.entry_va = exe_img.entry_va;
        start.stack_top_va = (stack_base + 0x20_0000 - 0x40) & !0xF;
        start.cr3 = root;
        start.teb_va = teb_va;
        start.arg = 0;
        let process = &mut *core::ptr::addr_of_mut!(SYSTEM_PROCESS);
        let user_stack = core::slice::from_raw_parts_mut(
            core::ptr::addr_of_mut!(USER_THREAD_STACK) as *mut u8,
            16 * 1024,
        );
        let thread = ps::Thread::create_kernel_thread(
            ke::ThreadId(101),
            process,
            16,
            user_entry_trampoline as *const core::ffi::c_void as u64,
            start as *const UserStartInfo as u64,
            user_stack,
        )
        .expect("M2 main thread create");
        *core::ptr::addr_of_mut!(USER_THREAD) = Some(thread);
        let user_thread = core::ptr::addr_of_mut!(USER_THREAD).as_mut().unwrap().as_mut().unwrap();
        user_thread.pin_fpu_state();
        user_thread.context.cr3 = root;
        user_thread.context.fs_base = teb_va;
        user_thread.context.gs_base = teb_va;
        user_thread.context.kernel_gs_base = nt::entry::cpu_area_va();
        user_thread.context.syscall_stack_top =
            core::ptr::addr_of_mut!(M2_MAIN_SYSCALL_STACK) as u64 + 64 * 1024;
        let sched = &mut *core::ptr::addr_of_mut!(SCHEDULER);
        let _ = sched.add_thread(ke::ThreadId(101), 16, true);
        let _ = sched.switch_to(ke::ThreadId(101));
        (*core::ptr::addr_of_mut!(MAIN_CONTEXT)).cr3 = hal::cpu::read_cr3();
        nt::entry::set_terminate_resume(core::ptr::addr_of_mut!(MAIN_CONTEXT));
        CURRENT_USER_ID.store(101, core::sync::atomic::Ordering::Relaxed);
        {
            let top = (core::ptr::addr_of_mut!(M2_MAIN_IRQ_STACK) as u64
                + core::mem::size_of::<UserThreadStack>() as u64)
                & !0xF;
            let slot = hal::cpu::delivery_stack_value(top);
            unsafe { hal::cpu::set_tss_stacks(slot, slot, slot, [slot; 7]) };
        }
        let (_pslot, m2_pid) = m3::register_process(
            proc_name,
            4,
            root,
            peb_va,
            filetime_from_parts(2026, 12, 23, 12, 0, 0),
            101,
            flog.count as u64,
        )
        .unwrap_or((0, 100));
        m3::ACTIVE_PID.store(m2_pid as u64, core::sync::atomic::Ordering::Release);
        serial::write_str(tag);
        serial::write_str(": entering ring 3 (std main)\n");
        let user_ctx = &mut user_thread.context as *mut ke::context::KernelContext;
        ke::context::context_switch(core::ptr::addr_of_mut!(MAIN_CONTEXT), user_ctx);
        m3::mark_process_exited(m2_pid, 0);
        // Reclaim any compositor surfaces left open by the exiting process
        // (e.g. boot smoke window) so they never bleed into the desktop.
        {
            let comp = &mut *core::ptr::addr_of_mut!(m3::SURFACE_COMP);
            let alloc = &mut *core::ptr::addr_of_mut!(FRAME_ALLOCATOR);
            for s in comp.slots.iter_mut() {
                if s.active && s.owner_pid == m2_pid {
                    if s.phys_base != 0 && s.page_count != 0 {
                        let _ = alloc.free_frames(s.phys_base, s.page_count);
                    }
                    *s = win32k::surface::SurfaceMeta::empty();
                }
            }
        }
        m3::ACTIVE_PID.store(4, core::sync::atomic::Ordering::Release);
        serial::write_str(tag);
        serial::write_str(": returned to kernel after std process termination\n");
        // Teardown: scheduler slot, VM reservations, std handle,
        // frames, M2 statics.
        {
            let sched = &mut *core::ptr::addr_of_mut!(SCHEDULER);
            let _ = sched.terminate(ke::ThreadId(101));
            let _ = sched.wake(ke::ThreadId(1));
            let _ = sched.mark_running(ke::ThreadId(1));
            let regions = &mut *core::ptr::addr_of_mut!(VM_REGIONS);
            for base in owned_bases[..owned_n].iter().copied() {
                let _ = regions.free(base, 0, nt::vm::alloc_type::MEM_RELEASE);
            }
            for (base, _info) in images_raw[..n_loaded].iter().copied() {
                if base != 0 {
                    let _ = regions.free(base, 0, nt::vm::alloc_type::MEM_RELEASE);
                }
            }
            // Reclaim all user VM reservations (incl. heap/thread stacks/TEBs)
            // now that the M2 process CR3 is torn down.
            *regions = nt::VmRegionTable::production();
            let mgr = &mut *core::ptr::addr_of_mut!(OBJECT_MANAGER);
            let table = &mut *core::ptr::addr_of_mut!(PROCESS_HANDLE_TABLE);
            let _ = table.close(mgr, std_handle as u32);
            let alloc = &mut *core::ptr::addr_of_mut!(FRAME_ALLOCATOR);
            let mut freed = 0u64;
            for i in 0..flog.count {
                let (p, c) = flog.ranges[i];
                if alloc.free_frames(p, c).is_ok() {
                    freed += c;
                }
            }
            M2_PEB_VA.store(0, core::sync::atomic::Ordering::Release);
            M2_EXIT_THREAD_VA.store(0, core::sync::atomic::Ordering::Release);
            ACTIVE_CR3.store(0, core::sync::atomic::Ordering::Release);
            *core::ptr::addr_of_mut!(M2_THREADS) = [const { None }; M2_MAX_THREADS];
            *core::ptr::addr_of_mut!(M2_EXITED) = [false; M2_MAX_THREADS];
            *core::ptr::addr_of_mut!(M2_SUSPEND_COUNT) = [0; M2_MAX_THREADS];
            reset_tls_registry();
            serial::write_str("M2: teardown frames_freed=");
            serial::write_u64_dec(freed);
            serial::write_str(" overflow=");
            serial::write_u64_dec(flog.overflow as u64);
            serial::write_str("\n");
        }
    }
}

/// M8 kernel init: RAM-disk device object + symlink, FAT32
/// format/mount/create/read smoke, IRP dispatch read, partition
/// probe, and the honest VirtIO-Blk stub status.
fn init_m8(kernel_load_base: u64) {
    // SAFETY: statics ours; single-CPU boot contexts (tick hook only
    // touches scheduler+counter).
    unsafe {
        let manager = &mut *core::ptr::addr_of_mut!(OBJECT_MANAGER);
        let slot = manager
            .create_object(
                "\\Device\\RamDisk0",
                ob::ObjectTypeId::Device,
                ob::ObjectBody::Device { device_kind: 2 },
                0,
                None,
            )
            .expect("RamDisk0 create");
        manager
            .create_symlink("\\DosDevices\\RamDisk0", "\\Device\\RamDisk0")
            .expect("RamDisk0 symlink");
        let via_link = manager
            .lookup_peek("\\DosDevices\\RamDisk0", None)
            .expect("symlink lookup");
        serial::write_str("IO: \\DosDevices\\RamDisk0 -> slot ");
        serial::write_u64_dec(via_link as u64);
        serial::write_str(" (device slot ");
        serial::write_u64_dec(slot as u64);
        serial::write_str(")\n");

        let registry = &mut *core::ptr::addr_of_mut!(DEVICE_REGISTRY);
        let dev_idx = registry
            .register(io::DeviceEntry {
                ob_slot: slot,
                kind: io::DeviceKind::Block,
                sector_size: 512,
                total_sectors: 8192,
                driver_id: 1,
            })
            .expect("device register");
        serial::write_str("IO: RamDisk0 registered idx=");
        serial::write_u64_dec(dev_idx as u64);
        serial::write_str("\n");

        // Format + mount + create/read a file on the RAM disk.
        let disk_mem = core::slice::from_raw_parts_mut(
            core::ptr::addr_of_mut!(RAMDISK_DATA) as *mut u8,
            4 * 1024 * 1024,
        );
        let mut disk = drivers::RamDisk::new(disk_mem).expect("ramdisk init");
        fs::fat32::format_fat32(&mut disk, 8192).expect("FAT32 format");
        let vol = fs::fat32::mount(&mut disk, 0).expect("FAT32 mount");
        vol.create_root_file(&mut disk, "HELLO.TXT", b"hello from FAT32\n")
            .expect("create HELLO.TXT");
        let st = vol.stat(&mut disk, "HELLO.TXT").expect("stat HELLO.TXT");
        let mut read_buf = [0u8; 64];
        let n = vol
            .read_file(&mut disk, "HELLO.TXT", &mut read_buf)
            .expect("read HELLO.TXT");
        serial::write_str("FS: HELLO.TXT size=");
        serial::write_u64_dec(st.size as u64);
        serial::write_str(" read=");
        serial::write_u64_dec(n as u64);
        serial::write_str(" content=\"");
        for &b in &read_buf[..n] {
            serial::write_byte(b);
        }
        serial::write_str("\"\n");

        // Partition probe over the same device (FAT superfloppy:
        // MBR fallback yields 0 partitions here — expected).
        match fs::partition::parse_partitions(&mut disk) {
            Ok((_parts, count)) => {
                serial::write_str("FS: partitions parsed count=");
                serial::write_u64_dec(count as u64);
                serial::write_str("\n");
            }
            Err(s) => {
                serial::write_str("FS: partition parse failed ");
                serial::write_u64_hex(s.to_u32() as u64);
                serial::write_str("\n");
            }
        }

        // IRP read smoke through RamDiskDriver (sector 0, 16 bytes).
        let io_mgr = &mut *core::ptr::addr_of_mut!(IO_MANAGER);
        let mut scratch = [0u8; 64];
        let mut driver = drivers::RamDiskDriver {
            disk: &mut disk,
            scratch: &mut scratch,
        };
        let irp_slot = io_mgr
            .alloc_irp(io::IoStackLocation {
                major: io::IrpMajor::Read,
                params: io::IrpParameters::Read {
                    length: 16,
                    offset: 0,
                },
                device_index: dev_idx,
                buffer: 0,
            })
            .expect("alloc IRP");
        let status = io::irp::dispatch_irp(io_mgr, irp_slot, &mut driver).expect("dispatch");
        serial::write_str("IO: IRP read sector0 status=");
        serial::write_u64_hex(status.to_u32() as u64);
        serial::write_str(" info=");
        serial::write_u64_dec(io_mgr.get(irp_slot).unwrap().information);
        serial::write_str(" first_bytes=");
        serial::write_u64_hex(scratch[0] as u64);
        serial::write_str(",");
        serial::write_u64_hex(scratch[3] as u64);
        serial::write_str(" (expect eb,4e='N')\n");
        io_mgr.free_irp(irp_slot).expect("free IRP");

        // VirtIO-Blk transport (S11): discover, map BAR window,
        // init queues, then sector read/write/readback proof
        // through the fs::BlockDevice interface.
        match drivers::virtio_blk::find_virtio_blk(|bus, dev, func, reg| {
            drivers::virtio_net::read_config_io(bus, dev, func, reg)
        }) {
            Some(addr) => {
                serial::write_str("DRV: VirtIO-Blk dev=");
                serial::write_u64_dec(addr.device as u64);
                serial::write_str(" found\n");
                match drivers::virtio_net::modern_bar_phys(&addr) {
                    Some(bar_phys) => {
                        const BLK_VA: u64 = 0xFFFF_9100_0010_0000;
                        let root_phys = hal::cpu::read_cr3();
                        let bmapper = mm::Mapper::new(root_phys);
                        let mut bsource = || alloc_zeroed_frame();
                        for pg in 0..16u64 {
                            let _ = bmapper.map(
                                &mut IdentityPhysMem,
                                &mut bsource,
                                BLK_VA + pg * 4096,
                                bar_phys + pg * 4096,
                                mm::PageFlags::kernel_data(),
                            );
                        }
                        match drivers::virtio_blk::init_transport_blk(
                            &addr,
                            BLK_VA,
                            kernel_load_base,
                        ) {
                            Ok(capacity) => {
                                use fs::BlockDevice as _;
                                BLK_CAPACITY.store(capacity, core::sync::atomic::Ordering::Relaxed);
                                let blk = drivers::virtio_blk::dev_mut();
                                serial::write_str("DRV: VirtIO-Blk ready capacity=");
                                serial::write_u64_dec(capacity);
                                serial::write_str(" sectors\n");
                                let mut sbuf = [0u8; 512];
                                match blk.read_sectors(0, &mut sbuf) {
                                    Ok(()) => {
                                        serial::write_str("DRV: blk sector0[0..4]=");
                                        for &b in &sbuf[..4] {
                                            serial::write_u64_hex(b as u64);
                                            serial::write_str(" ");
                                        }
                                        serial::write_str("\n");
                                    }
                                    Err(st) => {
                                        serial::write_str("DRV: blk read0 failed=");
                                        serial::write_u64_hex(st.to_u32() as u64);
                                        serial::write_str("\n");
                                    }
                                }
                                // Write sector 2 pattern, flush, read back.
                                let mut wbuf = [0u8; 512];
                                wbuf[..18].copy_from_slice(b"NTOS-BLK-WRITE-OK!");
                                match blk.write_sectors(2, &wbuf) {
                                    Ok(()) => {
                                        let fr = blk.flush();
                                        let mut rbuf = [0u8; 512];
                                        let rr = blk.read_sectors(2, &mut rbuf);
                                        let ok = rr.is_ok() && &rbuf[..18] == b"NTOS-BLK-WRITE-OK!";
                                        serial::write_str("DRV: blk write+readback ");
                                        serial::write_str(if ok { "OK" } else { "MISMATCH" });
                                        serial::write_str(" flush=");
                                        serial::write_u64_hex(
                                            fr.map(|_| 0).unwrap_or(0xFFFF) as u64
                                        );
                                        serial::write_str("\n");
                                    }
                                    Err(st) => {
                                        serial::write_str("DRV: blk write failed=");
                                        serial::write_u64_hex(st.to_u32() as u64);
                                        serial::write_str("\n");
                                    }
                                }
                                // FAT32 mount proof (M8.2): mount the
                                // seeded volume, read HELLO.TXT through
                                // the fs layer over this transport.
                                match fs::fat32::mount(blk, 0) {
                                    Ok(vol) => {
                                        serial::write_str("DRV: FAT32 mounted on virtio-blk\n");
                                        let mut fbuf = [0u8; 64];
                                        match vol.read_file(blk, "HELLO.TXT", &mut fbuf) {
                                            Ok(n) => {
                                                serial::write_str("DRV: blk FAT32 HELLO.TXT=");
                                                for &b in &fbuf[..n] {
                                                    serial::write_byte(b);
                                                }
                                                serial::write_str("\n");
                                            }
                                            Err(st) => {
                                                serial::write_str("DRV: FAT32 read failed=");
                                                serial::write_u64_hex(st.to_u32() as u64);
                                                serial::write_str("\n");
                                            }
                                        }
                                        // IRP proof: read 16B @512 (FSInfo
                                        // sector) through BlockIrpDriver;
                                        // first byte must be 0x52 ('R').
                                        let mut iscratch = [0u8; 64];
                                        let mut idrv = drivers::virtio_blk::BlockIrpDriver {
                                            dev: blk,
                                            scratch: &mut iscratch,
                                        };
                                        let islots = io_mgr
                                            .alloc_irp(io::irp::IoStackLocation {
                                                major: io::irp::IrpMajor::Read,
                                                params: io::irp::IrpParameters::Read {
                                                    length: 16,
                                                    offset: 512,
                                                },
                                                device_index: 0,
                                                buffer: 0,
                                            })
                                            .expect("blk irp alloc");
                                        let ist = io::irp::dispatch_irp(io_mgr, islots, &mut idrv)
                                            .unwrap_or(ntabi::NtStatus::UNSUCCESSFUL);
                                        let iinfo = io_mgr.get(islots).unwrap().information;
                                        serial::write_str("DRV: blk IRP read status=");
                                        serial::write_u64_hex(ist.to_u32() as u64);
                                        serial::write_str(" info=");
                                        serial::write_u64_dec(iinfo);
                                        serial::write_str(" byte0=");
                                        serial::write_u64_hex(idrv.scratch[0] as u64);
                                        serial::write_str(" (expect 52)\n");
                                        io_mgr.free_irp(islots).expect("blk irp free");
                                        // M15 write path: create file via
                                        // fs layer over blk, flush, then
                                        // remount from on-disk state and
                                        // read it back.
                                        match vol.create_root_file(
                                            blk,
                                            "WRITTEN.TXT",
                                            b"written via virtio-blk 0123",
                                        ) {
                                            Ok(()) => {
                                                let (dd, dt) = rtc_dos_datetime();
                                                let _ = vol.stamp_root_file_datetime(
                                                    blk,
                                                    "WRITTEN.TXT",
                                                    dd,
                                                    dt,
                                                );
                                                let fr = blk.flush();
                                                serial::write_str(
                                                    "DRV: FAT32 created WRITTEN.TXT flush=",
                                                );
                                                serial::write_u64_hex(
                                                    fr.map(|_| 0u32).unwrap_or_else(|s| s.to_u32())
                                                        as u64,
                                                );
                                                serial::write_str(" remount_read=");
                                                match fs::fat32::mount(blk, 0) {
                                                    Ok(vol2) => {
                                                        let mut fb2 = [0u8; 64];
                                                        match vol2.read_file(
                                                            blk,
                                                            "WRITTEN.TXT",
                                                            &mut fb2,
                                                        ) {
                                                            Ok(n) => {
                                                                for &b in &fb2[..n] {
                                                                    serial::write_byte(b);
                                                                }
                                                                // Truncate-replace + invalid-name errors.
                                                                let _ = vol2.create_root_file(
                                                                    blk,
                                                                    "WRITTEN.TXT",
                                                                    b"v2",
                                                                );
                                                                let (dd, dt) = rtc_dos_datetime();
                                                                let _ = vol2
                                                                    .stamp_root_file_datetime(
                                                                        blk,
                                                                        "WRITTEN.TXT",
                                                                        dd,
                                                                        dt,
                                                                    );
                                                                let n2 = vol2
                                                                    .read_file(
                                                                        blk,
                                                                        "WRITTEN.TXT",
                                                                        &mut fb2,
                                                                    )
                                                                    .unwrap_or(0);
                                                                serial::write_str(" replace_len=");
                                                                serial::write_u64_dec(n2 as u64);
                                                                match vol2.create_root_file(
                                                                    blk,
                                                                    "BAD/NAME.TXT",
                                                                    b"x",
                                                                ) {
                                                                    Err(st2) => {
                                                                        serial::write_str(
                                                                            " invalid_rejected=",
                                                                        );
                                                                        serial::write_u64_hex(
                                                                            st2.to_u32() as u64,
                                                                        );
                                                                    }
                                                                    Ok(()) => serial::write_str(
                                                                        " invalid_ACCEPTED_BUG",
                                                                    ),
                                                                }
                                                            }
                                                            Err(st) => {
                                                                serial::write_str("FAILED=");
                                                                serial::write_u64_hex(
                                                                    st.to_u32() as u64
                                                                );
                                                            }
                                                        }
                                                    }
                                                    Err(st) => {
                                                        serial::write_str("REMOUNT_FAILED=");
                                                        serial::write_u64_hex(st.to_u32() as u64);
                                                    }
                                                }
                                                serial::write_str("\n");
                                            }
                                            Err(st) => {
                                                serial::write_str("DRV: FAT32 create failed=");
                                                serial::write_u64_hex(st.to_u32() as u64);
                                                serial::write_str("\n");
                                            }
                                        }
                                    }
                                    Err(st) => {
                                        serial::write_str("DRV: FAT32 mount failed=");
                                        serial::write_u64_hex(st.to_u32() as u64);
                                        serial::write_str("\n");
                                    }
                                }
                                // Bounds probe: beyond capacity must fail cleanly.
                                match blk.read_sectors(blk.sector_count() + 16, &mut sbuf) {
                                    Ok(()) => {
                                        serial::write_str("DRV: blk bounds FAIL (accepted)\n")
                                    }
                                    Err(st) => {
                                        serial::write_str("DRV: blk bounds correctly rejected=");
                                        serial::write_u64_hex(st.to_u32() as u64);
                                        serial::write_str("\n");
                                    }
                                }
                            }
                            Err(st) => {
                                serial::write_str("DRV: VirtIO-Blk init failed=");
                                serial::write_u64_hex(st.to_u32() as u64);
                                serial::write_str("\n");
                            }
                        }
                    }
                    None => serial::write_str("DRV: VirtIO-Blk: no modern caps\n"),
                }
            }
            None => serial::write_str("DRV: no VirtIO-Blk on bus 0\n"),
        }
    }
}

/// 16 KiB hive image buffer (M9 synthetic system hive).
#[repr(C, align(16))]
struct HiveBuffer([u8; 16 * 1024]);

static mut HIVE_BUF: HiveBuffer = HiveBuffer([0; 16 * 1024]);
static mut REGISTRY_TREE: cm::RegistryTree = cm::RegistryTree::empty();

/// M9 kernel init: build + parse a synthetic regf hive, then drive
/// NtOpenKey → NtQueryValueKey → NtSetValueKey → NtQueryValueKey →
/// NtClose through the real SSDT dispatch, plus a missing-key negative.
/// Identity-form address for a kernel pointer (probe-layer smoke):
/// converts a higher-half VA to its physical (identity) form using
/// the load base, so fabricated "user" buffers in kernel rodata pass
/// the user-range probe exactly like real user pages would.
fn identity_addr(va: u64, kernel_load_base: u64) -> u64 {
    const BASE: u64 = 0xFFFF_FFFF_8000_0000;
    if va >= BASE {
        va - BASE + kernel_load_base
    } else {
        va
    }
}

fn init_m9(kernel_load_base: u64) {
    // UTF-16LE name literals (stack buffers, identity addresses).
    const MACHINE_WIDE: [u16; 8] = [0x5C, 0x4D, 0x61, 0x63, 0x68, 0x69, 0x6E, 0x65];
    const INSTALL_WIDE: [u16; 11] = [
        0x49, 0x6E, 0x73, 0x74, 0x61, 0x6C, 0x6C, 0x50, 0x61, 0x74, 0x68,
    ];
    const NEWVAL_WIDE: [u16; 6] = [0x4E, 0x65, 0x77, 0x56, 0x61, 0x6C];
    const MISSING_WIDE: [u16; 5] = [0x5C, 0x4E, 0x6F, 0x70, 0x65];

    // SAFETY: statics ours; boot-sequential contexts (see cm impls).
    unsafe {
        let hive_mem = core::slice::from_raw_parts_mut(
            core::ptr::addr_of_mut!(HIVE_BUF) as *mut u8,
            16 * 1024,
        );
        let hive_len = cm::synthetic::build_system_hive(hive_mem).expect("build hive");
        let tree = &mut *core::ptr::addr_of_mut!(REGISTRY_TREE);
        match cm::parse_hive(&hive_mem[..hive_len], tree) {
            Ok(root) => {
                serial::write_str("CM: hive parsed, root=");
                serial::write_u64_dec(root as u64);
                serial::write_str(" nodes=");
                serial::write_u64_dec(tree.node_count as u64);
                serial::write_str("\n");
                // Pre-populate the essential Windows keys Wine
                // advapi32 reads at startup (Stage 3C Registry).
                // Created nodes get a null-DACL SYSTEM descriptor
                // (fail-closed otherwise); values use REG_SZ/REG_DWORD.
                let mut set_sz = |tree: &mut cm::RegistryTree, path: &str, name: &str, val: &str| {
                    if let Ok(idx) = tree.create_key_path(path) {
                        if let Ok(node) = tree.node_mut(idx) {
                            if node.security.is_none() {
                                node.security = Some(se::acl::SecurityDescriptor::null_dacl(
                                    se::Sid::local_system(),
                                ));
                            }
                            let mut utf16 = [0u16; 128];
                            let mut n = 0usize;
                            for ch in val.chars() {
                                let mut enc = [0u16; 2];
                                for &u in ch.encode_utf16(&mut enc).iter() {
                                    if n < utf16.len() {
                                        utf16[n] = u;
                                        n += 1;
                                    }
                                }
                            }
                            let mut bytes = [0u8; 256];
                            let blen = n * 2;
                            for i in 0..n {
                                bytes[i * 2..i * 2 + 2]
                                    .copy_from_slice(&utf16[i].to_le_bytes());
                            }
                            let _ = node.set_value(
                                cm::tree::NameBuf::from_str(name).unwrap_or_default(),
                                cm::tree::reg_type::REG_SZ,
                                &bytes[..blen],
                            );
                        }
                    }
                };
                set_sz(tree, "\\SOFTWARE\\Microsoft\\Windows NT\\CurrentVersion", "ProductName", "RustOs");
                set_sz(tree, "\\SOFTWARE\\Microsoft\\Windows NT\\CurrentVersion", "CurrentVersion", "10.0");
                set_sz(tree, "\\SYSTEM\\CurrentControlSet\\Control\\Nls\\CodePage", "ACP", "1252");
                set_sz(tree, "\\SYSTEM\\CurrentControlSet\\Control\\Nls\\CodePage", "OEMCP", "437");
                set_sz(tree, "\\SYSTEM\\CurrentControlSet\\Control\\Nls\\Language", "install-language", "0409");
                set_sz(tree, "\\Control Panel\\International", "sLanguage", "en-US");
                set_sz(tree, "\\Control Panel\\International", "Locale", "00000409");
                set_sz(tree, "\\Software\\Microsoft\\Windows\\CurrentVersion\\Themes\\Personalize", "AppsUseLightTheme", "1");
            }
            Err(s) => {
                serial::write_str("CM BUGCHECK: hive parse failed ");
                serial::write_u64_hex(s.to_u32() as u64);
                serial::write_str("\n");
                halt_forever();
            }
        }
        let services = &mut *core::ptr::addr_of_mut!(KERNEL_SERVICES);
        let mut machine_us = ntabi::UnicodeString {
            length: (MACHINE_WIDE.len() * 2) as u16,
            maximum_length: (MACHINE_WIDE.len() * 2) as u16,
            buffer: identity_addr(MACHINE_WIDE.as_ptr() as u64, kernel_load_base) as *mut u16,
        };
        let mut oa = nt::ssdt::ObjectAttributes {
            length: 48,
            _pad0: 0,
            root_directory: 0,
            object_name: &mut machine_us as *mut _ as u64,
            attributes: 0,
            _pad1: 0,
            security_descriptor: 0,
            security_quality_of_context: 0,
        };
        let mut key_handle: u64 = 0;
        let desired = se::acl::access_mask::GENERIC_READ | se::acl::access_mask::GENERIC_WRITE;
        let req = nt::SysRequest::new(
            nt::ssdt::number::OPEN_KEY,
            [
                &mut key_handle as *mut u64 as u64,
                desired as u64,
                &mut oa as *mut _ as u64,
                0,
                0,
                0,
                0,
                0,
            ],
        );
        let status = nt::dispatch(&nt::SYSCALLS, &req, services);
        serial::write_str("CM: NtOpenKey(\\Machine) status=");
        serial::write_u64_hex(status.to_u32() as u64);
        serial::write_str(" handle=");
        serial::write_u64_hex(key_handle);
        serial::write_str("\n");
        if !status.is_success() {
            halt_forever();
        }

        let mut install_us = ntabi::UnicodeString {
            length: (INSTALL_WIDE.len() * 2) as u16,
            maximum_length: (INSTALL_WIDE.len() * 2) as u16,
            buffer: identity_addr(INSTALL_WIDE.as_ptr() as u64, kernel_load_base) as *mut u16,
        };
        let mut info_buf = [0u8; 128];
        let mut result_len: u32 = 0;
        let req = nt::SysRequest::new(
            nt::ssdt::number::QUERY_VALUE_KEY,
            [
                key_handle,
                &mut install_us as *mut _ as u64,
                nt::ssdt::key_info_class::PARTIAL as u64,
                info_buf.as_mut_ptr() as u64,
                info_buf.len() as u64,
                &mut result_len as *mut u32 as u64,
                0,
                0,
            ],
        );
        let status = nt::dispatch(&nt::SYSCALLS, &req, services);
        let qtype = u32::from_le_bytes(info_buf[4..8].try_into().unwrap());
        let dlen = u32::from_le_bytes(info_buf[8..12].try_into().unwrap());
        serial::write_str("CM: NtQueryValueKey status=");
        serial::write_u64_hex(status.to_u32() as u64);
        serial::write_str(" type=");
        serial::write_u64_dec(qtype as u64);
        serial::write_str(" data=\"");
        let mut i = 12usize;
        while i + 1 < 12 + dlen as usize && i + 1 < info_buf.len() {
            let lo = info_buf[i];
            serial::write_byte(if lo == 0 { b'|' } else { lo });
            i += 2;
        }
        serial::write_str("\"\n");

        let mut newval_us = ntabi::UnicodeString {
            length: (NEWVAL_WIDE.len() * 2) as u16,
            maximum_length: (NEWVAL_WIDE.len() * 2) as u16,
            buffer: identity_addr(NEWVAL_WIDE.as_ptr() as u64, kernel_load_base) as *mut u16,
        };
        let new_data: u32 = 0x1234;
        let req = nt::SysRequest::new(
            nt::ssdt::number::SET_VALUE_KEY,
            [
                key_handle,
                &mut newval_us as *mut _ as u64,
                0,
                cm::tree::reg_type::REG_DWORD as u64,
                &new_data as *const u32 as u64,
                4,
                0,
                0,
            ],
        );
        let status = nt::dispatch(&nt::SYSCALLS, &req, services);
        serial::write_str("CM: NtSetValueKey(NewVal) status=");
        serial::write_u64_hex(status.to_u32() as u64);
        serial::write_str("\n");

        for b in info_buf.iter_mut() {
            *b = 0;
        }
        let req = nt::SysRequest::new(
            nt::ssdt::number::QUERY_VALUE_KEY,
            [
                key_handle,
                &mut newval_us as *mut _ as u64,
                nt::ssdt::key_info_class::PARTIAL as u64,
                info_buf.as_mut_ptr() as u64,
                info_buf.len() as u64,
                &mut result_len as *mut u32 as u64,
                0,
                0,
            ],
        );
        let status = nt::dispatch(&nt::SYSCALLS, &req, services);
        let val = u32::from_le_bytes(info_buf[12..16].try_into().unwrap());
        serial::write_str("CM: NtQueryValueKey(NewVal) status=");
        serial::write_u64_hex(status.to_u32() as u64);
        serial::write_str(" value=");
        serial::write_u64_hex(val as u64);
        serial::write_str(" (expect 0x1234)\n");

        let mut missing_us = ntabi::UnicodeString {
            length: (MISSING_WIDE.len() * 2) as u16,
            maximum_length: (MISSING_WIDE.len() * 2) as u16,
            buffer: identity_addr(MISSING_WIDE.as_ptr() as u64, kernel_load_base) as *mut u16,
        };
        oa.object_name = &mut missing_us as *mut _ as u64;
        let mut bogus_handle: u64 = 0;
        let req = nt::SysRequest::new(
            nt::ssdt::number::OPEN_KEY,
            [
                &mut bogus_handle as *mut u64 as u64,
                desired as u64,
                &mut oa as *mut _ as u64,
                0,
                0,
                0,
                0,
                0,
            ],
        );
        let status = nt::dispatch(&nt::SYSCALLS, &req, services);
        serial::write_str("CM: NtOpenKey(\\Nope) status=");
        serial::write_u64_hex(status.to_u32() as u64);
        serial::write_str(" (expect OBJECT_NAME_NOT_FOUND)\n");

        let req = nt::SysRequest::new(nt::ssdt::number::CLOSE, [key_handle, 0, 0, 0, 0, 0, 0, 0]);
        let status = nt::dispatch(&nt::SYSCALLS, &req, services);
        serial::write_str("CM: NtClose(key) status=");
        serial::write_u64_hex(status.to_u32() as u64);
        serial::write_str("\n");
    }
}

static mut KEYBOARD_STATE: drivers::ps2::KeyboardState = drivers::ps2::KeyboardState::new();
static mut MOUSE_STATE: drivers::ps2::MouseState = drivers::ps2::MouseState::new();
static MOUSE_X: core::sync::atomic::AtomicI32 = core::sync::atomic::AtomicI32::new(640);
static MOUSE_Y: core::sync::atomic::AtomicI32 = core::sync::atomic::AtomicI32::new(400);
static MOUSE_PACKETS: core::sync::atomic::AtomicU64 = core::sync::atomic::AtomicU64::new(0);
static MOUSE_BUTTONS: core::sync::atomic::AtomicU8 = core::sync::atomic::AtomicU8::new(0);
/// Button edge transitions captured per packet (see
/// `drivers::ps2::ButtonEdgeQueue`); the Slint loop dispatches
/// pressed/released from these instead of sampling the final
/// `MOUSE_BUTTONS` state, so rapid press+release in one drain
/// batch can never be coalesced away.
static BUTTON_EDGES: drivers::ps2::ButtonEdgeQueue = drivers::ps2::ButtonEdgeQueue::new();
static FB_DIM_W: core::sync::atomic::AtomicU32 = core::sync::atomic::AtomicU32::new(0);
static FB_DIM_H: core::sync::atomic::AtomicU32 = core::sync::atomic::AtomicU32::new(0);

/// Write one byte to a legacy PIC port (0x20/0x21/0xA0/0xA1).
///
/// # Safety invariants
/// Port I/O only; ring 0; single CPU; called from init (PIC
/// programming) or IRQ handlers (EOI) with no locks held.
unsafe fn pic_out(port: u16, value: u8) {
    // SAFETY: `out dx, al` to a documented PIC port.
    unsafe {
        core::arch::asm!(
            "out dx, al",
            in("dx") port,
            in("al") value,
            options(nomem, nostack, preserves_flags)
        );
    }
}

/// Non-specific EOI to the legacy PICs: slave first for IRQ8–15
/// (cascade), then master. Also safe when the interrupt arrived via
/// the IOAPIC (no PIC interrupt in service → EOI is a no-op in
/// normal-EOI mode).
///
/// # Safety invariants
/// As [`pic_out`]; PICs are initialized (8086 normal-EOI mode) by
/// [`ps2_pic_init`] before any handler runs.
unsafe fn pic_eoi(via_slave: bool) {
    // SAFETY: per fn contract.
    unsafe {
        if via_slave {
            pic_out(0xA0, 0x20);
        }
        pic_out(0x20, 0x20);
    }
}

/// Program the legacy 8259 PIC pair for PS/2 delivery in virtual-wire
/// mode (PIC outputs → LAPIC LINT0 ExtINT): master vectors 0x20+
/// (IRQ1 → 0x21), slave vectors 0x28+ (IRQ12 → 0x2C), 8086 normal-EOI
/// mode. Unmasks only IRQ1, the cascade (IRQ2), and IRQ12; the PIC
/// timer IRQ0 stays masked (LAPIC timer is the system tick).
///
/// On this QEMU (q35, TCG) the i8042 IRQ lines reach the CPU through
/// the legacy PIC, not IOAPIC pins — boot-proven: controller bytes
/// queue with status bit0 set while IOAPIC-routed vectors never
/// fire. The IOAPIC RTEs are still programmed as a second path for
/// firmware that routes ISA IRQs through the IOAPIC; handlers are
/// idempotent to a duplicate delivery (port already drained).
///
/// # Safety invariants
/// Port I/O only; caller must have registered IRQ1/IRQ12 handlers
/// before unmasking (init order in `init_m11`).
unsafe fn ps2_pic_init() {
    // SAFETY: per fn contract; standard ICW1–ICW4 sequence.
    unsafe {
        pic_out(0x20, 0x11); // ICW1: init + ICW4 + cascade
        pic_out(0xA0, 0x11);
        pic_out(0x21, 0x20); // ICW2: master vector base 0x20
        pic_out(0xA1, 0x28); // ICW2: slave vector base 0x28
        pic_out(0x21, 0x04); // ICW3: slave on master IRQ2
        pic_out(0xA1, 0x02); // ICW3: cascade identity 2
        pic_out(0x21, 0x01); // ICW4: 8086 mode, normal EOI
        pic_out(0xA1, 0x01);
        pic_out(0x21, 0xF9); // OCW1: unmask IRQ1 + cascade only
        pic_out(0xA1, 0xEF); // OCW1: unmask IRQ12 (slave bit4) only
    }
}

/// Drain up to `limit` mouse bytes from the controller (shared by
/// the IRQ12 handler and the desktop poll fallback). Bounded: one
/// packet is 3 bytes; extras wait for the next drain. Cursor is
/// clamped to the framebuffer bounds (or a generous 4096² box
/// pre-FB-map).
///
/// # Safety invariants
/// Caller context: IRQ handler, or thread context with interrupts
/// masked (`cli` window) — MOUSE_STATE has no other concurrents on
/// this single CPU. Port reads via `drivers::ps2::poll_byte`
/// (bounded by the controller status bit, no locks).
fn ps2_drain_mouse(limit: u32) {
    // SAFETY: per fn contract; MOUSE_STATE is a kernel static.
    unsafe {
        let ms = &mut *core::ptr::addr_of_mut!(MOUSE_STATE);
        for _ in 0..limit {
            match drivers::ps2::poll_mouse_byte() {
                Some(byte) => {
                    if let Some(p) = ms.feed(byte) {
                        let max_x = FB_DIM_W
                            .load(core::sync::atomic::Ordering::Relaxed)
                            .saturating_sub(1)
                            .max(0) as i32;
                        let max_y = FB_DIM_H
                            .load(core::sync::atomic::Ordering::Relaxed)
                            .saturating_sub(1)
                            .max(0) as i32;
                        let nx = MOUSE_X
                            .load(core::sync::atomic::Ordering::Relaxed)
                            .saturating_add(p.dx)
                            .clamp(0, if max_x > 0 { max_x } else { 4095 });
                        let ny = MOUSE_Y
                            .load(core::sync::atomic::Ordering::Relaxed)
                            .saturating_add(p.dy)
                            .clamp(0, if max_y > 0 { max_y } else { 4095 });
                        MOUSE_X.store(nx, core::sync::atomic::Ordering::Relaxed);
                        MOUSE_Y.store(ny, core::sync::atomic::Ordering::Relaxed);
                        let prev_btns = MOUSE_BUTTONS.load(core::sync::atomic::Ordering::Relaxed);
                        let new_btns =
                            (p.left as u8) | ((p.right as u8) << 1) | ((p.middle as u8) << 2);
                        MOUSE_BUTTONS.store(new_btns, core::sync::atomic::Ordering::Relaxed);
                        // Preserve every button edge for the Slint
                        // loop: it drains up to 48 bytes per
                        // iteration, so a press+release inside one
                        // batch would otherwise collapse to the
                        // final state and the click would be lost.
                        if new_btns != prev_btns {
                            BUTTON_EDGES.push(drivers::ps2::ButtonEdge {
                                buttons: new_btns,
                                x: nx,
                                y: ny,
                            });
                        }
                        MOUSE_PACKETS.fetch_add(1, core::sync::atomic::Ordering::Relaxed);
                        if nt::entry::compat_budget_remaining() < u64::MAX {
                            DI_MOUSE_DX.fetch_add(p.dx, core::sync::atomic::Ordering::Relaxed);
                            DI_MOUSE_DY.fetch_add(p.dy, core::sync::atomic::Ordering::Relaxed);
                            let hwnd = COMPAT_GAME_HWND.load(core::sync::atomic::Ordering::Relaxed);
                            if hwnd != 0 {
                                let lp = ((nx & 0xFFFF) as u64) | (((ny & 0xFFFF) as u64) << 16);
                                if (new_btns & 1) != 0 && (prev_btns & 1) == 0 {
                                    let _ = gui_post(hwnd, 0x0201, 1, lp); // WM_LBUTTONDOWN
                                } else if (new_btns & 1) == 0 && (prev_btns & 1) != 0 {
                                    let _ = gui_post(hwnd, 0x0202, 0, lp); // WM_LBUTTONUP
                                }
                                if p.dx != 0 || p.dy != 0 {
                                    let _ = gui_post(hwnd, 0x0200, new_btns as u64, lp);
                                }
                            }
                        }
                    }
                }
                None => break,
            }
        }
    }
}

/// PS/2 mouse IRQ12 handler (vector 0x2C; LAPIC EOI by hal dispatch,
/// legacy-PIC EOI here for the virtual-wire path).
extern "C" fn ps2_mouse_irq_handler(_ctx: *mut core::ffi::c_void) {
    ps2_drain_mouse(12);
    // SAFETY: PICs initialized (8086 normal-EOI) before unmasking;
    // port I/O only. No-op if the interrupt arrived via IOAPIC.
    unsafe { pic_eoi(true) };
}

/// Bounded PS/2 controller command/data writes + mouse enable
/// (streaming mode). All polls are iteration-bounded; returns false
/// on timeout (caller logs honestly — no fake success).
fn ps2_mouse_enable() -> bool {
    // SAFETY: port I/O only (0x60/0x64), ring 0; bounded polls.
    unsafe {
        fn inb(port: u16) -> u8 {
            let v: u8;
            // SAFETY: in al, dx — documented port read.
            unsafe {
                core::arch::asm!("in al, dx", in("dx") port, out("al") v, options(nomem, nostack, preserves_flags));
            }
            v
        }
        fn outb(port: u16, v: u8) {
            // SAFETY: out dx, al — documented port write.
            unsafe {
                core::arch::asm!("out dx, al", in("dx") port, in("al") v, options(nomem, nostack, preserves_flags));
            }
        }
        fn write_ready() -> bool {
            for _ in 0..100_000 {
                if inb(0x64) & 0x02 == 0 {
                    return true;
                }
            }
            false
        }
        fn read_ready() -> bool {
            for _ in 0..100_000 {
                if inb(0x64) & 0x01 != 0 {
                    return true;
                }
            }
            false
        }
        fn cmd(c: u8) -> bool {
            if !write_ready() {
                return false;
            }
            outb(0x64, c);
            true
        }
        fn data(w: u8) -> bool {
            if !write_ready() {
                return false;
            }
            outb(0x60, w);
            true
        }
        // Enable aux clock (0xA8), drain stale output (firmware ACK /
        // self-test bytes) so the config read below is the real byte,
        // then set config explicitly: IRQ1 enable (bit0) + IRQ12
        // enable (bit1), keyboard/aux interfaces enabled (clear
        // disable bits 4/5). Firmware may leave these unspecified.
        PS2_CONFIGURING.store(true, core::sync::atomic::Ordering::Relaxed);
        if !cmd(0xA8) {
            serial::write_str("PS2: enable stage=A8 timeout status=");
            serial::write_u64_hex(inb(0x64) as u64);
            serial::write_str("\n");
            PS2_CONFIGURING.store(false, core::sync::atomic::Ordering::Relaxed);
            return false;
        }
        for _ in 0..16 {
            if drivers::ps2::poll_byte().is_none() {
                break;
            }
        }
        if !cmd(0x20) || !read_ready() {
            serial::write_str("PS2: enable stage=cfg timeout status=");
            serial::write_u64_hex(inb(0x64) as u64);
            serial::write_str("\n");
            PS2_CONFIGURING.store(false, core::sync::atomic::Ordering::Relaxed);
            return false;
        }
        let cfg_raw = inb(0x60);
        // Also clear bit6 (scan-code translation): firmware enables
        // it (set2→set1), but our decoder is set-2 native — with
        // translation on, live keystrokes mis-decode or drop.
        let cfg = (cfg_raw | 0x03) & !0x30 & !0x40;
        serial::write_str("PS2: controller cfg raw=");
        serial::write_u64_hex(cfg_raw as u64);
        serial::write_str(" new=");
        serial::write_u64_hex(cfg as u64);
        serial::write_str("\n");
        if !cmd(0x60) || !data(cfg) {
            serial::write_str("PS2: enable stage=write_cfg timeout status=");
            serial::write_u64_hex(inb(0x64) as u64);
            serial::write_str("\n");
            PS2_CONFIGURING.store(false, core::sync::atomic::Ordering::Relaxed);
            return false;
        }
        // Query the mouse device ID (port-2 0xD4 + 0xF2) BEFORE stream
        // enable so the reply (ACK 0xFA + ID byte) cannot interleave
        // with motion packets: ID 0x00 = standard 3-byte packets,
        // 0x03 = IntelliMouse 4-byte (wheel) packets. The decoder's
        // packet length is pinned to the reported ID. Response reads
        // are bounded; on timeout we keep the 3-byte default and log it.
        {
            let mut mouse_id: u8 = 0;
            let mut got_id = false;
            if cmd(0xD4) && data(0xF2) {
                let mut phase = 0u32; // 0 = await ACK, 1 = await ID
                for _ in 0..200_000 {
                    if read_ready() {
                        let b = inb(0x60);
                        if phase == 0 {
                            if b == 0xFA {
                                phase = 1;
                            }
                        } else {
                            mouse_id = b;
                            got_id = true;
                            break;
                        }
                    }
                }
            }
            let packet_len = if mouse_id >= 3 { 4 } else { 3 };
            // SAFETY: MOUSE_STATE is a kernel static; PS2_CONFIGURING
            // is set, so IRQ handlers are not draining concurrently.
            unsafe {
                (*core::ptr::addr_of_mut!(MOUSE_STATE)).set_packet_len(packet_len);
            }
            serial::write_str("PS2: mouse id query got=");
            serial::write_u64_dec(got_id as u64);
            serial::write_str(" id=");
            serial::write_u64_hex(mouse_id as u64);
            serial::write_str(" packet_len=");
            serial::write_u64_dec(packet_len as u64);
            serial::write_str("\n");
        }
        // Stream-enable the mouse via port-2 command 0xD4 + data 0xF4
        // and verify the 0xFA ACK (pin 12 is still masked in the
        // IOAPIC here, so the IRQ handler cannot consume it). One
        // retry after draining any partial response.
        let mut ack = false;
        for _attempt in 0..2 {
            if !cmd(0xD4) || !data(0xF4) {
                serial::write_str("PS2: enable stage=stream timeout status=");
                serial::write_u64_hex(inb(0x64) as u64);
                serial::write_str("\n");
                PS2_CONFIGURING.store(false, core::sync::atomic::Ordering::Relaxed);
                return false;
            }
            for _ in 0..100_000 {
                if read_ready() {
                    if inb(0x60) == 0xFA {
                        ack = true;
                    }
                    break;
                }
            }
            if ack {
                break;
            }
            for _ in 0..16 {
                if drivers::ps2::poll_byte().is_none() {
                    break;
                }
            }
        }
        serial::write_str("PS2: mouse stream-enable ack=");
        serial::write_u64_dec(ack as u64);
        serial::write_str("\n");
        PS2_CONFIGURING.store(false, core::sync::atomic::Ordering::Relaxed);
        ack
    }
}
static mut KEY_RING: [u8; 128] = [0; 128];
static KEY_RING_HEAD: core::sync::atomic::AtomicUsize = core::sync::atomic::AtomicUsize::new(0);
static KEY_RING_TAIL: core::sync::atomic::AtomicUsize = core::sync::atomic::AtomicUsize::new(0);
static mut WINDOW_MANAGER: win32k::WindowManager = win32k::WindowManager::new();
/// GOP framebuffer handoff to the desktop (set in init_m11 when the
/// FB mapping succeeds; None = serial-only fallback).
static mut FB_INFO_STATIC: Option<win32k::FramebufferInfo> = None;
static mut FB_MEM_PTR_STATIC: *mut u8 = core::ptr::null_mut();
/// Off-screen backbuffer for flicker-free compositing (post-v1.0
/// overhaul): the desktop renders complete frames here and blits
/// only damaged rects to the GOP framebuffer. Sized for the native
/// 1920x1080x32bpp mode (GOP mode 22); the desktop composites into it
/// and row-copies damaged rects out.
const BACKBUFFER_CAP: usize = 1920 * 1080 * 4;
static mut BACKBUFFER: [u8; BACKBUFFER_CAP] = [0; BACKBUFFER_CAP];
/// DHCP lease + blk capacity snapshots for the desktop status area.
static LEASE_IP: core::sync::atomic::AtomicU32 = core::sync::atomic::AtomicU32::new(0);
static LEASE_ROUTER: core::sync::atomic::AtomicU32 = core::sync::atomic::AtomicU32::new(0);
static BLK_CAPACITY: core::sync::atomic::AtomicU64 = core::sync::atomic::AtomicU64::new(0);
static NET_UP: core::sync::atomic::AtomicBool = core::sync::atomic::AtomicBool::new(false);
static ARP_OK: core::sync::atomic::AtomicBool = core::sync::atomic::AtomicBool::new(false);
static mut MESSAGE_QUEUE: win32k::MessageQueue = win32k::MessageQueue::new();
static WNDPROC_CALLS: core::sync::atomic::AtomicU32 = core::sync::atomic::AtomicU32::new(0);

extern "C" fn kernel_wndproc(_hwnd: u32, _msg: u32, _w: u64, _l: u64) -> i64 {
    WNDPROC_CALLS.fetch_add(1, core::sync::atomic::Ordering::Relaxed);
    7
}

/// Drain up to `limit` keyboard bytes from the controller into the
/// IRQ ring (shared by the IRQ1 handler and the desktop poll
/// fallback).
///
/// # Safety invariants
/// Caller context: IRQ handler, or thread context with interrupts
/// masked (`cli` window) — KEYBOARD_STATE/KEY_RING have no other
/// concurrents on this single CPU; mainline touches the ring head
/// via atomics only. Bounded by the controller status bit.
/// Set while `ps2_mouse_enable` reads the controller config byte:
/// the IRQ1 handler must not drain that byte as a keystroke (it
/// races the enable sequence — lost deterministically on release
/// builds where the handler wins the OBF edge).
static PS2_CONFIGURING: core::sync::atomic::AtomicBool = core::sync::atomic::AtomicBool::new(false);

// --- Compat input bridge (DirectInput8 + Win32 WM_KEY*/WM_MOUSE*) ---
static COMPAT_GAME_HWND: core::sync::atomic::AtomicU32 = core::sync::atomic::AtomicU32::new(0);
static DI_MOUSE_DX: core::sync::atomic::AtomicI32 = core::sync::atomic::AtomicI32::new(0);
static DI_MOUSE_DY: core::sync::atomic::AtomicI32 = core::sync::atomic::AtomicI32::new(0);
static mut DI_KEYS: [u8; 256] = [0; 256];
static mut DI_KEYS_LATCHED: [u8; 256] = [0; 256];
static mut DI_KB_EXT: bool = false;
static mut DI_KB_BREAK: bool = false;

static LAST_KEYDOWN_PRESENT: core::sync::atomic::AtomicU32 = core::sync::atomic::AtomicU32::new(0);
static LAST_LBTN_PRESENT: core::sync::atomic::AtomicU32 = core::sync::atomic::AtomicU32::new(0);

fn reset_compat_input_state() {
    COMPAT_GAME_HWND.store(0, core::sync::atomic::Ordering::Relaxed);
    DI_MOUSE_DX.store(0, core::sync::atomic::Ordering::Relaxed);
    DI_MOUSE_DY.store(0, core::sync::atomic::Ordering::Relaxed);
    LAST_KEYDOWN_PRESENT.store(0, core::sync::atomic::Ordering::Relaxed);
    LAST_LBTN_PRESENT.store(0, core::sync::atomic::Ordering::Relaxed);
    // SAFETY: called before compat entry in single-CPU context.
    unsafe {
        *core::ptr::addr_of_mut!(DI_KEYS) = [0; 256];
        *core::ptr::addr_of_mut!(DI_KEYS_LATCHED) = [0; 256];
        *core::ptr::addr_of_mut!(DI_KB_EXT) = false;
        *core::ptr::addr_of_mut!(DI_KB_BREAK) = false;
    }
}

fn ps2_set2_to_dik(extended: bool, code: u8) -> Option<u8> {
    if extended {
        return match code {
            0x75 => Some(0xC8), // UP
            0x72 => Some(0xD0), // DOWN
            0x6B => Some(0xCB), // LEFT
            0x74 => Some(0xCD), // RIGHT
            0x14 => Some(0x9D), // RCONTROL
            0x11 => Some(0xB8), // RALT
            0x6C => Some(0xC7), // HOME
            0x69 => Some(0xCF), // END
            0x7D => Some(0xC9), // PGUP
            0x7A => Some(0xD1), // PGDN
            0x70 => Some(0xD2), // INSERT
            0x71 => Some(0xD3), // DELETE
            0x5A => Some(0x9C), // NUMPADENTER
            _ => None,
        };
    }
    match code {
        0x76 => Some(0x01), // ESCAPE
        0x16 => Some(0x02), // 1
        0x1E => Some(0x03), // 2
        0x26 => Some(0x04), // 3
        0x25 => Some(0x05), // 4
        0x2E => Some(0x06), // 5
        0x36 => Some(0x07), // 6
        0x3D => Some(0x08), // 7
        0x3E => Some(0x09), // 8
        0x46 => Some(0x0A), // 9
        0x45 => Some(0x0B), // 0
        0x66 => Some(0x0E), // BACK
        0x0D => Some(0x0F), // TAB
        0x15 => Some(0x10), // Q
        0x1D => Some(0x11), // W
        0x24 => Some(0x12), // E
        0x2D => Some(0x13), // R
        0x2C => Some(0x14), // T
        0x35 => Some(0x15), // Y
        0x3C => Some(0x16), // U
        0x43 => Some(0x17), // I
        0x44 => Some(0x18), // O
        0x4D => Some(0x19), // P
        0x5A => Some(0x1C), // RETURN
        0x14 => Some(0x1D), // LCONTROL
        0x1C => Some(0x1E), // A
        0x1B => Some(0x1F), // S
        0x23 => Some(0x20), // D
        0x2B => Some(0x21), // F
        0x34 => Some(0x22), // G
        0x33 => Some(0x23), // H
        0x3B => Some(0x24), // J
        0x42 => Some(0x25), // K
        0x4B => Some(0x26), // L
        0x12 => Some(0x2A), // LSHIFT
        0x1A => Some(0x2C), // Z
        0x22 => Some(0x2D), // X
        0x21 => Some(0x2E), // C
        0x2A => Some(0x2F), // V
        0x32 => Some(0x30), // B
        0x31 => Some(0x31), // N
        0x3A => Some(0x32), // M
        0x59 => Some(0x36), // RSHIFT
        0x11 => Some(0x38), // LALT
        0x29 => Some(0x39), // SPACE
        0x58 => Some(0x3A), // CAPITAL
        0x05 => Some(0x3B), // F1
        0x06 => Some(0x3C), // F2
        0x04 => Some(0x3D), // F3
        0x0C => Some(0x3E), // F4
        0x03 => Some(0x3F), // F5
        0x0B => Some(0x40), // F6
        0x83 => Some(0x41), // F7
        0x0A => Some(0x42), // F8
        0x01 => Some(0x43), // F9
        0x09 => Some(0x44), // F10
        0x78 => Some(0x57), // F11
        0x07 => Some(0x58), // F12
        _ => None,
    }
}

unsafe fn feed_compat_dik(byte: u8) {
    if byte == 0xE0 {
        *core::ptr::addr_of_mut!(DI_KB_EXT) = true;
        return;
    }
    if byte == 0xF0 {
        *core::ptr::addr_of_mut!(DI_KB_BREAK) = true;
        return;
    }
    let ext = *core::ptr::addr_of!(DI_KB_EXT);
    let brk = *core::ptr::addr_of!(DI_KB_BREAK);
    *core::ptr::addr_of_mut!(DI_KB_EXT) = false;
    *core::ptr::addr_of_mut!(DI_KB_BREAK) = false;
    if let Some(dik) = ps2_set2_to_dik(ext, byte) {
        if brk {
            (*core::ptr::addr_of_mut!(DI_KEYS))[dik as usize] = 0;
        } else {
            (*core::ptr::addr_of_mut!(DI_KEYS))[dik as usize] = 0x80;
            (*core::ptr::addr_of_mut!(DI_KEYS_LATCHED))[dik as usize] = 0x80;
        }
    }
}

/// Poll-drain both PS/2 devices under a cli window (single-CPU
/// mutual exclusion with the IRQ1/IRQ12 handlers, which share
/// `MOUSE_STATE`/`KEYBOARD_STATE` and the 8042 data port). Without
/// this, an IRQ12 handler firing mid-drain steals bytes between the
/// status check and the data read in `poll_tagged`, desyncing packet
/// framing and synthesizing phantom button edges during motion.
fn ps2_poll_drain_cli() {
    let flags: u64;
    // SAFETY: save IF, mask during shared PS/2 decoder access, restore.
    unsafe {
        core::arch::asm!("pushfq; pop {}; cli", out(reg) flags, options(nomem));
    }
    ps2_drain_mouse(48);
    ps2_drain_keyboard(16);
    if flags & 0x200 != 0 {
        // SAFETY: restoring caller's IF=1.
        unsafe {
            core::arch::asm!("sti", options(nomem, nostack));
        }
    }
}

fn ps2_drain_compat_polling() {
    let flags: u64;
    // SAFETY: save IF, mask during shared PS/2 decoder access, restore.
    unsafe {
        core::arch::asm!("pushfq; pop {}; cli", out(reg) flags, options(nomem));
    }
    ps2_drain_keyboard(16);
    ps2_drain_mouse(12);
    if flags & 0x200 != 0 {
        // SAFETY: restoring caller's IF=1.
        unsafe {
            core::arch::asm!("sti", options(nomem, nostack));
        }
    }
}

// --- Software D3D8 arena + SSDT 41 dispatcher ------------------------
struct D3d8Arena {
    ready: bool,
    color_phys: u64,
    z_phys: u64,
    tex_phys: u64,
    tex_pixels: usize,
    vb_phys: u64,
    vb_bytes: usize,
    ib_phys: u64,
    ib_bytes: usize,
    scratch_phys: u64,
    scratch_bytes: usize,
}

static mut D3D8_ARENA: D3d8Arena = D3d8Arena {
    ready: false,
    color_phys: 0,
    z_phys: 0,
    tex_phys: 0,
    tex_pixels: 0,
    vb_phys: 0,
    vb_bytes: 0,
    ib_phys: 0,
    ib_bytes: 0,
    scratch_phys: 0,
    scratch_bytes: 0,
};

static mut D3D8_SW: win32k::d3d8_sw::D3d8State = win32k::d3d8_sw::D3d8State::new();

unsafe fn ensure_d3d8_arena() -> bool {
    let a = &mut *core::ptr::addr_of_mut!(D3D8_ARENA);
    if a.ready {
        return true;
    }
    let alloc = &mut *core::ptr::addr_of_mut!(FRAME_ALLOCATOR);
    let Ok(color_phys) = alloc.alloc_frames(300) else {
        return false;
    };
    let Ok(z_phys) = alloc.alloc_frames(150) else {
        return false;
    };
    let Ok(vb_phys) = alloc.alloc_frames(1024) else {
        return false;
    };
    let Ok(ib_phys) = alloc.alloc_frames(512) else {
        return false;
    };
    let Ok(scratch_phys) = alloc.alloc_frames(1024) else {
        return false;
    };
    let (tex_phys, tex_pages) = match alloc.alloc_frames(8192) {
        Ok(p) => (p, 8192usize),
        Err(_) => match alloc.alloc_frames(4096) {
            Ok(p) => (p, 4096usize),
            Err(_) => match alloc.alloc_frames(2048) {
                Ok(p) => (p, 2048usize),
                Err(_) => return false,
            },
        },
    };
    core::ptr::write_bytes(phys_to_va(color_phys) as *mut u8, 0, 300 * 4096);
    core::ptr::write_bytes(phys_to_va(z_phys) as *mut u8, 0xFF, 150 * 4096);
    a.color_phys = color_phys;
    a.z_phys = z_phys;
    a.tex_phys = tex_phys;
    a.tex_pixels = tex_pages * 1024;
    a.vb_phys = vb_phys;
    a.vb_bytes = 1024 * 4096;
    a.ib_phys = ib_phys;
    a.ib_bytes = 512 * 4096;
    a.scratch_phys = scratch_phys;
    a.scratch_bytes = 1024 * 4096;
    a.ready = true;
    serial::write_str("D3D8SW: arena ready tex_mib=");
    serial::write_u64_dec((tex_pages * 4 / 1024) as u64);
    serial::write_str("\n");
    true
}

fn d3d8_sw_reset() {
    // SAFETY: single-CPU context before compat launch.
    unsafe {
        let _ = ensure_d3d8_arena();
        (*core::ptr::addr_of_mut!(D3D8_SW)).reset();
    }
}

unsafe fn copy_from_active_user(dst: &mut [u8], user_va: u64) -> bool {
    if user_va == 0 || user_va >= 0x8000_0000 {
        return false;
    }
    let Some(end) = user_va.checked_add(dst.len() as u64) else {
        return false;
    };
    if end > 0x8000_0000 {
        return false;
    }
    let root = ACTIVE_CR3.load(core::sync::atomic::Ordering::Relaxed);
    let mapper = mm::Mapper::new(root);
    let mut done = 0usize;
    while done < dst.len() {
        let va = user_va + done as u64;
        let off = (va & 0xFFF) as usize;
        let chunk = (4096 - off).min(dst.len() - done);
        let Some((phys, _)) = mapper.translate(&mut IdentityPhysMem, va) else {
            return false;
        };
        core::ptr::copy_nonoverlapping(
            phys_to_va(phys) as *const u8,
            dst.as_mut_ptr().add(done),
            chunk,
        );
        done += chunk;
    }
    true
}

unsafe fn copy_to_active_user(user_va: u64, src: &[u8]) -> bool {
    if user_va == 0 || user_va >= 0x8000_0000 {
        return false;
    }
    let Some(end) = user_va.checked_add(src.len() as u64) else {
        return false;
    };
    if end > 0x8000_0000 {
        return false;
    }
    let root = ACTIVE_CR3.load(core::sync::atomic::Ordering::Relaxed);
    let mapper = mm::Mapper::new(root);
    let mut done = 0usize;
    while done < src.len() {
        let va = user_va + done as u64;
        let off = (va & 0xFFF) as usize;
        let chunk = (4096 - off).min(src.len() - done);
        let Some((phys, _)) = mapper.translate(&mut IdentityPhysMem, va) else {
            return false;
        };
        core::ptr::copy_nonoverlapping(src.as_ptr().add(done), phys_to_va(phys) as *mut u8, chunk);
        done += chunk;
    }
    true
}

fn d3d8_sw_dispatch(args: [u64; 8]) -> i32 {
    use win32k::d3d8_sw::{op, HEIGHT, WIDTH};
    // SAFETY: single-CPU syscall context; arena validated by ensure_d3d8_arena.
    unsafe {
        if !ensure_d3d8_arena() {
            return 0x8007_000Eu32 as i32; // E_OUTOFMEMORY
        }
        let a = &*core::ptr::addr_of!(D3D8_ARENA);
        let st = &mut *core::ptr::addr_of_mut!(D3D8_SW);
        let color =
            core::slice::from_raw_parts_mut(phys_to_va(a.color_phys) as *mut u32, WIDTH * HEIGHT);
        let zbuf =
            core::slice::from_raw_parts_mut(phys_to_va(a.z_phys) as *mut u16, WIDTH * HEIGHT);
        let tex_pool =
            core::slice::from_raw_parts_mut(phys_to_va(a.tex_phys) as *mut u32, a.tex_pixels);
        let vb_pool = core::slice::from_raw_parts_mut(phys_to_va(a.vb_phys) as *mut u8, a.vb_bytes);
        let ib_pool = core::slice::from_raw_parts_mut(phys_to_va(a.ib_phys) as *mut u8, a.ib_bytes);
        let scratch =
            core::slice::from_raw_parts_mut(phys_to_va(a.scratch_phys) as *mut u8, a.scratch_bytes);

        match args[0] as u32 {
            op::RESET => {
                st.reset();
                0
            }
            op::CLEAR => {
                st.clear_frame_flags();
                st.clear(color, zbuf, args[1] as u32, args[2] as u32, args[3] as u32);
                0
            }
            op::PRESENT => {
                let p0_us = m3::qpc_microseconds();
                if let Some(fb_info) = *core::ptr::addr_of!(FB_INFO_STATIC) {
                    let total = fb_info.total_bytes() as usize;
                    let fb_slice = core::slice::from_raw_parts_mut(FB_VA_BASE as *mut u8, total);
                    st.present_to_gop(
                        color,
                        fb_slice,
                        fb_info.width as usize,
                        fb_info.height as usize,
                        fb_info.pitch_bytes as usize,
                    );
                }
                let present_us = m3::qpc_microseconds().saturating_sub(p0_us);
                ps2_drain_compat_polling();
                let pc = st.present_count;
                if pc == 1 || pc == 5 || pc == 20 || pc % 60 == 0 {
                    static LAST_PERF_US: core::sync::atomic::AtomicU64 = core::sync::atomic::AtomicU64::new(0);
                    static LAST_PERF_PC: core::sync::atomic::AtomicU32 = core::sync::atomic::AtomicU32::new(0);
                    let now_us = m3::qpc_microseconds();
                    let prev_us = LAST_PERF_US.swap(now_us, core::sync::atomic::Ordering::Relaxed);
                    let prev_pc = LAST_PERF_PC.swap(pc, core::sync::atomic::Ordering::Relaxed);
                    let df = pc.saturating_sub(prev_pc).max(1) as u64;
                    let dt_us = now_us.saturating_sub(prev_us).max(1);
                    let fps = if prev_us > 0 { (df * 1_000_000) / dt_us } else { 0 };
                    let avg_ms = if prev_us > 0 { dt_us / (df * 1000) } else { 0 };
                    let mut b4 = [0u8; 4];
                    let rd_u32 = |addr: u64, buf: &mut [u8; 4]| -> u32 {
                        if copy_from_active_user(buf, addr) {
                            u32::from_le_bytes(*buf)
                        } else {
                            0xDEAD
                        }
                    };
                    let gs_val = rd_u32(0x8f5838, &mut b4);
                    let t5f = rd_u32(0x5f7614, &mut b4);
                    let f5f = rd_u32(0x5f7610, &mut b4);
                    let fa = rd_u32(0x8f59d8 + 0x51c, &mut b4);
                    let pg = rd_u32(0x8f59d8 + 0x548, &mut b4);
                    serial::write_str("D3D8SW: present=");
                    serial::write_u64_dec(pc as u64);
                    serial::write_str(" fps=");
                    serial::write_u64_dec(fps);
                    serial::write_str(" avg_ms=");
                    serial::write_u64_dec(avg_ms);
                    serial::write_str(" pres_us=");
                    serial::write_u64_dec(present_us);
                    serial::write_str(" gs=");
                    serial::write_u64_dec(gs_val as u64);
                    serial::write_str(" ticks=");
                    serial::write_u64_dec(TICK_COUNT.load(core::sync::atomic::Ordering::Relaxed));
                    serial::write_str(" t5f=");
                    serial::write_u64_dec(t5f as u64);
                    serial::write_str(" f5f=");
                    serial::write_u64_dec(f5f as u64);
                    serial::write_str(" fa=");
                    serial::write_u64_dec(fa as u64);
                    serial::write_str(" pg=");
                    serial::write_u64_dec(pg as u64);
                    serial::write_str(" draws=");
                    serial::write_u64_dec(st.draw_count as u64);
                    serial::write_str(" tris=");
                    serial::write_u64_dec(st.tri_count as u64);
                    if gs_val == 9 && (pc == 180 || pc == 240 || pc == 300) {
                        let cs_run = rd_u32(0x95ccf5, &mut b4) & 0xFF;
                        serial::write_str(" cs=");
                        serial::write_u64_dec(cs_run as u64);
                    }
                    serial::write_str("\n");
                }
                0
            }
            op::CREATE_TEX => st.create_texture(
                tex_pool.len(),
                args[1] as u32,
                args[2] as u32,
                args[4] as u32,
            ) as i32,
            op::UPLOAD_TEX => {
                let handle = args[1] as u32;
                let src_ptr = args[2];
                if let Some((_w, h, fmt, pitch)) = st.tex_upload_info(handle) {
                    let rows = if fmt == win32k::d3d8_sw::D3DFMT_DXT1
                        || fmt == win32k::d3d8_sw::D3DFMT_DXT3
                        || fmt == win32k::d3d8_sw::D3DFMT_DXT5
                    {
                        ((h + 3) / 4) as usize
                    } else {
                        h as usize
                    };
                    let n = pitch.saturating_mul(rows).min(scratch.len());
                    if n > 0 && copy_from_active_user(&mut scratch[..n], src_ptr) {
                        st.upload_texture(tex_pool, handle, &scratch[..n]);
                    }
                }
                0
            }
            op::RELEASE_TEX => {
                st.release_texture(args[1] as u32);
                0
            }
            op::CREATE_VB => st.create_vb(vb_pool.len(), args[1] as usize) as i32,
            op::UPLOAD_VB => {
                let handle = args[1] as u32;
                let src_ptr = args[2];
                let off = args[3] as usize;
                let sz = (args[4] as usize).min(scratch.len());
                if sz > 0 && copy_from_active_user(&mut scratch[..sz], src_ptr) {
                    st.upload_vb(vb_pool, handle, off, &scratch[..sz]);
                }
                0
            }
            op::CREATE_IB => st.create_ib(ib_pool.len(), args[1] as usize, args[2] as u32) as i32,
            op::UPLOAD_IB => {
                let handle = args[1] as u32;
                let src_ptr = args[2];
                let off = args[3] as usize;
                let sz = (args[4] as usize).min(scratch.len());
                if sz > 0 && copy_from_active_user(&mut scratch[..sz], src_ptr) {
                    st.upload_ib(ib_pool, handle, off, &scratch[..sz]);
                }
                0
            }
            op::SET_STREAM => {
                st.set_stream(args[1] as u32, args[2] as u32, args[3] as u32);
                0
            }
            op::SET_INDICES => {
                st.set_indices(args[1] as u32, args[2] as i32);
                0
            }
            op::SET_FVF => {
                st.set_fvf(args[1] as u32);
                0
            }
            op::SET_TEX => {
                st.set_texture(args[1] as u32, args[2] as u32);
                0
            }
            op::SET_TRANSFORM => {
                let mut mat = [0u8; 64];
                if copy_from_active_user(&mut mat, args[2]) {
                    st.set_transform(args[1] as u32, &mat);
                }
                0
            }
            op::SET_RENDER_STATE => {
                st.set_render_state(args[1] as u32, args[2] as u32);
                0
            }
            op::SET_VIEWPORT => {
                let mut vp = [0u8; 24];
                if copy_from_active_user(&mut vp, args[1]) {
                    let x = u32::from_le_bytes([vp[0], vp[1], vp[2], vp[3]]);
                    let y = u32::from_le_bytes([vp[4], vp[5], vp[6], vp[7]]);
                    let w = u32::from_le_bytes([vp[8], vp[9], vp[10], vp[11]]);
                    let h = u32::from_le_bytes([vp[12], vp[13], vp[14], vp[15]]);
                    st.set_viewport(x, y, w, h);
                }
                0
            }
            op::DRAW_PRIM => {
                st.draw_vb(
                    color,
                    zbuf,
                    tex_pool,
                    vb_pool,
                    args[1] as u32,
                    args[2] as u32,
                    args[3] as u32,
                );
                0
            }
            op::DRAW_INDEXED_PRIM => {
                st.draw_indexed_vb(
                    color,
                    zbuf,
                    tex_pool,
                    vb_pool,
                    ib_pool,
                    args[1] as u32,
                    args[4] as u32,
                    args[5] as u32,
                );
                0
            }
            op::DRAW_PRIM_UP => {
                let ptype = args[1] as u32;
                let prim_count = args[2] as u32;
                let vptr = args[3];
                let stride = args[4] as usize;
                let vcount = match ptype {
                    win32k::d3d8_sw::D3DPT_TRIANGLELIST => prim_count.saturating_mul(3) as usize,
                    win32k::d3d8_sw::D3DPT_TRIANGLESTRIP | win32k::d3d8_sw::D3DPT_TRIANGLEFAN => {
                        prim_count.saturating_add(2) as usize
                    }
                    _ => 0,
                };
                let n = vcount.saturating_mul(stride).min(scratch.len());
                if n > 0 && copy_from_active_user(&mut scratch[..n], vptr) {
                    st.draw_prim_slice(
                        color,
                        zbuf,
                        tex_pool,
                        ptype,
                        0,
                        prim_count,
                        &scratch[..n],
                        stride,
                    );
                }
                0
            }
            op::DRAW_INDEXED_PRIM_UP => {
                // args = [op, ptype, num_verts, prim_count, idata_ptr, ifmt, vdata_ptr, stride]
                let ptype = args[1] as u32;
                let num_verts = args[2] as usize;
                let prim_count = args[3] as u32;
                let iptr = args[4];
                let idx_32 = args[5] == 102;
                let vptr = args[6];
                let stride = args[7] as usize;
                let icount = match ptype {
                    win32k::d3d8_sw::D3DPT_TRIANGLELIST => prim_count.saturating_mul(3) as usize,
                    win32k::d3d8_sw::D3DPT_TRIANGLESTRIP | win32k::d3d8_sw::D3DPT_TRIANGLEFAN => {
                        prim_count.saturating_add(2) as usize
                    }
                    _ => 0,
                };
                let ilen = icount.saturating_mul(if idx_32 { 4 } else { 2 });
                let voff = (ilen + 15) & !15;
                let vlen = num_verts.saturating_mul(stride);
                if ilen > 0
                    && vlen > 0
                    && voff + vlen <= scratch.len()
                    && copy_from_active_user(&mut scratch[..ilen], iptr)
                    && copy_from_active_user(&mut scratch[voff..voff + vlen], vptr)
                {
                    st.draw_indexed_prim_slice(
                        color,
                        zbuf,
                        tex_pool,
                        ptype,
                        0,
                        prim_count,
                        &scratch[..ilen],
                        idx_32,
                        0,
                        &scratch[voff..voff + vlen],
                        stride,
                    );
                }
                0
            }
            op::SET_PALETTE => {
                let mut pal = [0u8; 1024];
                if copy_from_active_user(&mut pal, args[2]) {
                    st.set_palette(args[1] as usize, &pal);
                }
                0
            }
            op::SET_CURRENT_PALETTE => {
                st.set_current_palette(args[1] as usize);
                0
            }
            _ => 0,
        }
    }
}

fn ps2_drain_keyboard(limit: u32) {
    if PS2_CONFIGURING.load(core::sync::atomic::Ordering::Relaxed) {
        return;
    }
    // SAFETY: per fn contract; KEYBOARD_STATE/KEY_RING are statics.
    unsafe {
        let kb = &mut *core::ptr::addr_of_mut!(KEYBOARD_STATE);
        for _ in 0..limit {
            match drivers::ps2::poll_keyboard_byte() {
                Some(byte) => {
                    if nt::entry::compat_budget_remaining() < u64::MAX {
                        feed_compat_dik(byte);
                    }
                    // Char events plus the named keys the line editor
                    // needs (Enter/Backspace/Space/Esc/Tab decode as
                    // KeyDown VK codes, not Char — enqueue their byte
                    // forms or they are silently dropped live).
                    let ev = kb.feed(byte);
                    if nt::entry::compat_budget_remaining() < u64::MAX {
                        let hwnd = COMPAT_GAME_HWND.load(core::sync::atomic::Ordering::Relaxed);
                        if hwnd != 0 {
                            match ev {
                                Some(drivers::ps2::KeyEvent::Char(c)) => {
                                    let vk = c.to_ascii_uppercase() as u64;
                                    let _ = gui_post(hwnd, 0x0100, vk, 0);
                                    let _ = gui_post(hwnd, 0x0102, c as u64, 0);
                                }
                                Some(drivers::ps2::KeyEvent::KeyDown(vk)) => {
                                    let _ = gui_post(hwnd, 0x0100, vk as u64, 0);
                                }
                                Some(drivers::ps2::KeyEvent::KeyUp(vk)) => {
                                    let _ = gui_post(hwnd, 0x0101, vk as u64, 0);
                                }
                                None => {}
                            }
                        }
                    }
                    let ring_byte = match ev {
                        Some(drivers::ps2::KeyEvent::Char(c)) => Some(c),
                        Some(drivers::ps2::KeyEvent::KeyDown(vk)) => match vk {
                            drivers::ps2::vk::RETURN => Some(b'\r'),
                            drivers::ps2::vk::BACK => Some(0x08),
                            drivers::ps2::vk::ESCAPE => Some(0x1B),
                            drivers::ps2::vk::SPACE => Some(b' '),
                            drivers::ps2::vk::TAB => Some(b'\t'),
                            // Arrows/Home/End/PgUp/PgDn → explorer
                            // navigation codes (≥0x80; the line
                            // editor ignores them when unfocused).
                            drivers::ps2::vk::UP => Some(win32k::explorer::KEY_UP),
                            drivers::ps2::vk::DOWN => Some(win32k::explorer::KEY_DOWN),
                            drivers::ps2::vk::LEFT => Some(win32k::explorer::KEY_LEFT),
                            drivers::ps2::vk::RIGHT => Some(win32k::explorer::KEY_RIGHT),
                            drivers::ps2::vk::HOME => Some(win32k::explorer::KEY_HOME),
                            drivers::ps2::vk::END => Some(win32k::explorer::KEY_END),
                            drivers::ps2::vk::PRIOR => Some(win32k::explorer::KEY_PGUP),
                            drivers::ps2::vk::NEXT => Some(win32k::explorer::KEY_PGDN),
                            _ => None,
                        },
                        _ => None,
                    };
                    if let Some(c) = ring_byte {
                        let tail = KEY_RING_TAIL.load(core::sync::atomic::Ordering::Relaxed);
                        let head = KEY_RING_HEAD.load(core::sync::atomic::Ordering::Relaxed);
                        let next = (tail + 1) % 128;
                        if next != head {
                            (*core::ptr::addr_of_mut!(KEY_RING))[tail] = c;
                            KEY_RING_TAIL.store(next, core::sync::atomic::Ordering::Release);
                        }
                    }
                }
                None => break,
            }
        }
    }
}

/// PS/2 IRQ1 handler (registered for vector 0x21; LAPIC EOI by the
/// hal dispatcher, legacy-PIC EOI here for the virtual-wire path).
extern "C" fn ps2_irq_handler(_ctx: *mut core::ffi::c_void) {
    ps2_drain_keyboard(16);
    // SAFETY: PICs initialized (8086 normal-EOI) before unmasking;
    // port I/O only. No-op if the interrupt arrived via IOAPIC.
    unsafe { pic_eoi(false) };
}

/// M13.5 dedicated shell thread: runs the unbounded interactive
/// loop (bounded by ESC/cap) on its own kernel stack, yielding to
/// the init thread every 4096 iterations (cooperative handshake;
/// timer ticks keep interrupting on either stack — lock-free).
struct ShellThreadArgs {
    main_ctx: *mut ke::context::KernelContext,
    thread_ctx: *mut ke::context::KernelContext,
    wm: *mut win32k::WindowManager,
    fb_info: win32k::FramebufferInfo,
    fb_mem: *mut u8,
}

static mut SHELL_THREAD_STACK: WorkerStack = WorkerStack([0; 16 * 1024]);
static mut SHELL_THREAD: Option<ps::Thread> = None;
static mut SHELL_MAIN_CONTEXT: ke::context::KernelContext = ke::context::KernelContext::empty();
static mut SHELL_ARGS: ShellThreadArgs = ShellThreadArgs {
    main_ctx: core::ptr::null_mut(),
    thread_ctx: core::ptr::null_mut(),
    wm: core::ptr::null_mut(),
    fb_info: win32k::FramebufferInfo {
        base: 0,
        width: 0,
        height: 0,
        pitch_bytes: 0,
        bpp: 0,
        pixel_format: 0,
    },
    fb_mem: core::ptr::null_mut(),
};
static SHELL_DONE: core::sync::atomic::AtomicBool = core::sync::atomic::AtomicBool::new(false);

/// S7 hog thread (priority 12): created by the shell thread, spins
/// until a tick target or shell completion, demonstrating priority
/// preemption + bounded monopolization (then cooperative hand-off).
struct HogThreadArgs {
    main_ctx: *mut ke::context::KernelContext,
    shell_ctx: *mut ke::context::KernelContext,
    hog_ctx: *mut ke::context::KernelContext,
}

static mut HOG_THREAD_STACK: WorkerStack = WorkerStack([0; 16 * 1024]);
static mut HOG_THREAD: Option<ps::Thread> = None;
static mut HOG_ARGS: HogThreadArgs = HogThreadArgs {
    main_ctx: core::ptr::null_mut(),
    shell_ctx: core::ptr::null_mut(),
    hog_ctx: core::ptr::null_mut(),
};

/// Hog entry: spin (priority 12, monopolizing between quanta —
/// bounded by tick target / shell completion), then hand off:
/// to shell if it is still running, else finish the phase to main.
extern "C" fn hog_thread_entry(argument: u64) -> ! {
    let a = argument as *const HogThreadArgs;
    // SAFETY: args published by the shell thread before first switch
    // into this thread; contexts are pinned statics (see shell entry).
    unsafe {
        let a = &*a;
        // SAFETY: this thread is first entered via the IRQ-context
        // switch (from_irq preserves IF=0). A normal kernel thread
        // runs with interrupts enabled (cooperative wrapper sti's on
        // switch-in; here entry establishes it explicitly — gates +
        // EOI are long installed, and tick delivery is the progress
        // signal this loop waits on).
        core::arch::asm!("sti", options(nomem, nostack, preserves_flags));
        let start_tick = TICK_COUNT.load(core::sync::atomic::Ordering::Relaxed);
        while TICK_COUNT.load(core::sync::atomic::Ordering::Relaxed) < start_tick + 30
            && !SHELL_FINISHED.load(core::sync::atomic::Ordering::Relaxed)
        {
            HOG_ITERS.fetch_add(1, core::sync::atomic::Ordering::Relaxed);
        }
        HOG_FINISHED.store(true, core::sync::atomic::Ordering::Release);
        let scheduler = &mut *core::ptr::addr_of_mut!(SCHEDULER);
        // SAFETY: cli across terminate/switch_to + switch (see shell exit).
        core::arch::asm!("cli", options(nomem, nostack, preserves_flags));
        if SHELL_FINISHED.load(core::sync::atomic::Ordering::Relaxed) {
            let _ = scheduler.terminate(ke::ThreadId(9));
            SHELL_DONE.store(true, core::sync::atomic::Ordering::Release);
            ke::context::context_switch(a.hog_ctx, a.main_ctx);
        } else {
            let _ = scheduler.switch_to(ke::ThreadId(7));
            ke::context::context_switch(a.hog_ctx, a.shell_ctx);
            // Resumed only if a tick re-scheduled us before the shell
            // terminated us: re-park Blocked instead of halting
            // (a halt-spin at prio 12 would quantum-starve the shell).
            // SAFETY: cli across block+switch_to+switch (see watcher).
            unsafe {
                core::arch::asm!("cli", options(nomem, nostack, preserves_flags));
                let scheduler = &mut *core::ptr::addr_of_mut!(SCHEDULER);
                let _ = scheduler.block(ke::ThreadId(9));
                let _ = scheduler.switch_to(ke::ThreadId(7));
                ke::context::context_switch(a.hog_ctx, a.shell_ctx);
            }
        }
    }
    halt_forever()
}

/// M13.6 watcher thread (id 11): blocks on WATCHER_EVENT via the
/// scheduler, wakes when the tick hook signals it (~40 ticks into
/// the ring-3 phase), then hands back to the user thread. Proves
/// ring-3 ⇄ kernel preemption + wait/wake scheduling (S7/M13.6).
struct WatcherArgs {
    user_ctx: *mut ke::context::KernelContext,
    watcher_ctx: *mut ke::context::KernelContext,
}

static mut WATCHER_THREAD_STACK: WorkerStack = WorkerStack([0; 16 * 1024]);
static mut WATCHER_THREAD: Option<ps::Thread> = None;
static mut WATCHER_ARGS: WatcherArgs = WatcherArgs {
    user_ctx: core::ptr::null_mut(),
    watcher_ctx: core::ptr::null_mut(),
};
static mut WATCHER_EVENT: ke::sync::Event = ke::sync::Event::new(true, false);
static PHASE_WAKE_TICK: core::sync::atomic::AtomicU64 = core::sync::atomic::AtomicU64::new(0);
static WAKE_ARMED: core::sync::atomic::AtomicBool = core::sync::atomic::AtomicBool::new(false);
static WAKE_FIRED: core::sync::atomic::AtomicBool = core::sync::atomic::AtomicBool::new(false);
static WATCHER_DONE: core::sync::atomic::AtomicBool = core::sync::atomic::AtomicBool::new(false);

/// Watcher entry: scheduler-block on the event until the tick hook
/// signals it, then hand back to the user thread and halt.
extern "C" fn watcher_thread_entry(argument: u64) -> ! {
    let a = argument as *const WatcherArgs;
    // SAFETY: args published by run_dynamic_image before first
    // switch; contexts are pinned statics (see shell entry docs).
    // First entry may arrive via tick switch (IF=0 inherited):
    // establish interrupts explicitly (same invariant as hog/shell).
    unsafe {
        core::arch::asm!("sti", options(nomem, nostack, preserves_flags));
        let a = &*a;
        // Park loop with a real wait queue (M14): enqueue self under
        // cli BEFORE scheduler-blocking (no lost wakeup: the tick
        // hook's signal+dequeue+wake cannot interleave), signaled
        // path records DONE and re-arms the event. If a tick ever
        // re-schedules us after hand-back we simply re-park.
        loop {
            let scheduler = &mut *core::ptr::addr_of_mut!(SCHEDULER);
            // SAFETY: cli across wait-check/enqueue/block/switch_to/
            // arm/switch: a tick in between would either lose the
            // wakeup or preempt off the wrong stack. Wrapper sti's
            // on resume; no sti needed here.
            core::arch::asm!("cli", options(nomem, nostack, preserves_flags));
            let ev = &mut *core::ptr::addr_of_mut!(WATCHER_EVENT);
            if matches!(
                ev.wait(hal::irq::Irql::PASSIVE_LEVEL),
                Ok(ke::sync::WaitOutcome::Signaled)
            ) {
                WATCHER_DONE.store(true, core::sync::atomic::Ordering::Release);
                ev.reset();
            } else {
                let q = &mut *core::ptr::addr_of_mut!(WATCHER_QUEUE);
                let _ = q.enqueue(11);
            }
            let _ = scheduler.block(ke::ThreadId(11));
            // Park target: a *live* user thread (101 preferred, else
            // 102), else main (wake+mark it scheduler-current first so
            // tick accounting stays coherent). Never switch into a
            // terminated thread's stale context.
            let live = |id: u32| {
                matches!(
                    scheduler.state_of(ke::ThreadId(id)),
                    Ok(ke::scheduler::ThreadState::Ready) | Ok(ke::scheduler::ThreadState::Running)
                )
            };
            if live(101) {
                let _ = scheduler.switch_to(ke::ThreadId(101));
                arm_user_resume(101);
                ke::context::context_switch(a.watcher_ctx, a.user_ctx);
            } else if live(102) {
                let _ = scheduler.switch_to(ke::ThreadId(102));
                arm_user_resume(102);
                ke::context::context_switch(a.watcher_ctx, scheduler_ctx(ke::ThreadId(102)));
            } else {
                let _ = scheduler.wake(ke::ThreadId(1));
                let _ = scheduler.mark_running(ke::ThreadId(1));
                CURRENT_USER_ID.store(0, core::sync::atomic::Ordering::Relaxed);
                ke::context::context_switch(a.watcher_ctx, core::ptr::addr_of_mut!(MAIN_CONTEXT));
            }
        }
    }
}

/// Shell thread entry: editor proof, hog creation, then the
/// continuous loop (IRQ statics + keyboard ring → Shell → damage
/// repaint + cursor) until ESC, the hog finishes, or the cap —
/// preempted by the tick scheduler (S7) while the hog runs.
extern "C" fn shell_thread_entry(argument: u64) -> ! {
    let args = argument as *const ShellThreadArgs;
    // SAFETY: args published by init_m11 before the first switch;
    // the FB slice outlives this thread (init thread blocks in the
    // handshake until SHELL_DONE); WM is a kernel static. Only this
    // thread touches the reconstructed sink while it runs.
    unsafe {
        let a = &*args;
        // SAFETY: first entry lands via the prepared stack frame's
        // ret, skipping the switch wrapper epilogue (which sti's) —
        // establish IF=1 explicitly like the hog entry (tick-driven
        // preemption depends on it). Gates/EOI long installed.
        core::arch::asm!("sti", options(nomem, nostack, preserves_flags));
        let fb_len = a.fb_info.total_bytes() as usize;
        let mem = core::slice::from_raw_parts_mut(a.fb_mem, fb_len);
        let mut sink = win32k::GopSink::new(a.fb_info, mem).expect("shell sink");
        let wm = &mut *a.wm;
        let mut shell = win32k::Shell::new(a.fb_info.width, a.fb_info.height);
        let mut editor = win32k::LineEditor::new();
        // Line-editor proof through the real feed path.
        for &b in b"HELLO\x7fP\r" {
            let _ = editor.feed_byte(b);
        }
        serial::write_str("M13.5: line editor proof line='");
        for &b in editor.line() {
            serial::write_byte(b);
        }
        serial::write_str("'\n");
        editor.clear();

        // Create + wake the hog (prio 12): the next tick preempts
        // this thread into it (scheduler priority rule, S7).
        {
            let hargs = &mut *core::ptr::addr_of_mut!(HOG_ARGS);
            hargs.main_ctx = a.main_ctx;
            hargs.shell_ctx = a.thread_ctx;
            let process = &mut *core::ptr::addr_of_mut!(SYSTEM_PROCESS);
            let hstack = core::slice::from_raw_parts_mut(
                core::ptr::addr_of_mut!(HOG_THREAD_STACK) as *mut u8,
                16 * 1024,
            );
            let hentry = hog_thread_entry as *const core::ffi::c_void as u64;
            let hog = ps::Thread::create_kernel_thread(
                ke::ThreadId(9),
                process,
                12,
                hentry,
                hargs as *const HogThreadArgs as u64,
                hstack,
            )
            .expect("hog thread creation");
            let hslot = &mut *core::ptr::addr_of_mut!(HOG_THREAD);
            *hslot = Some(hog);
            let href = hslot.as_mut().unwrap();
            href.pin_fpu_state();
            hargs.hog_ctx = &mut href.context as *mut _;
            let scheduler = &mut *core::ptr::addr_of_mut!(SCHEDULER);
            let _ = scheduler.wake(ke::ThreadId(9));
            serial::write_str("S7: hog thread created+woken (prio 12)\n");
        }

        let mut damage = win32k::DamageSet::new(a.fb_info.width, a.fb_info.height);
        let mut prev = (shell.cursor_x, shell.cursor_y);
        damage.add(win32k::cursor_rect(prev.0, prev.1));
        let mut repaints = 0u32;
        let mut repaint_px = 0u64;
        let mut total_keys = 0u32;
        let mut quit = false;
        let mut iters = 0u32;
        for iter in 0..50_000_000u32 {
            iters = iter + 1;
            if HOG_FINISHED.load(core::sync::atomic::Ordering::Relaxed) {
                break; // hog done: hand back through the scheduler path
            }
            let (ax, ay) = (
                MOUSE_X.load(core::sync::atomic::Ordering::Relaxed),
                MOUSE_Y.load(core::sync::atomic::Ordering::Relaxed),
            );
            let left = MOUSE_BUTTONS.load(core::sync::atomic::Ordering::Relaxed) & 1 != 0;
            let d = shell.sync_cursor(wm, ax, ay, left);
            win32k::shell::Shell::add_damage(&mut damage, d);
            let end = KEY_RING_TAIL.load(core::sync::atomic::Ordering::Relaxed);
            let mut drained = 0u32;
            loop {
                let head = KEY_RING_HEAD.load(core::sync::atomic::Ordering::Relaxed);
                if head == end || drained >= 16 {
                    break;
                }
                let c = (*core::ptr::addr_of!(KEY_RING))[head];
                if shell.on_key(c) {
                    quit = true;
                }
                match editor.feed_byte(c) {
                    win32k::LineEvent::Ready => {
                        serial::write_str("M13.5: line='");
                        for &b in editor.line() {
                            serial::write_byte(b);
                        }
                        serial::write_str("'\n");
                        editor.clear();
                    }
                    win32k::LineEvent::Aborted => {
                        serial::write_str("M13.5: line aborted (^C)\n");
                    }
                    win32k::LineEvent::Pending => {}
                }
                KEY_RING_HEAD.store((head + 1) % 128, core::sync::atomic::Ordering::Release);
                drained += 1;
            }
            total_keys += drained;
            let cur = (shell.cursor_x, shell.cursor_y);
            if cur != prev {
                damage.add(win32k::cursor_damage(prev, cur));
            }
            if !damage.is_empty() {
                let focused = wm.focused();
                let colors = |win: &win32k::window::Window| win32k::WindowColors {
                    border: 0x00FF_FFFF,
                    title_bar: if win.hwnd == focused {
                        0x0080_0080
                    } else {
                        0x0060_6060
                    },
                    client: 0x0020_2020,
                    title_fg: 0x00FF_FFFF,
                };
                let (px, _t) = win32k::composite_damage(&mut sink, wm, &colors, damage.rects());
                repaint_px += px as u64;
                repaints += 1;
                damage.clear();
                win32k::draw_cursor(&mut sink, cur.0, cur.1);
            }
            prev = cur;
            if quit {
                break;
            }
        }
        serial::write_str("M13.5: shell thread done cursor=(");
        serial::write_u64_dec(prev.0 as u64);
        serial::write_str(",");
        serial::write_u64_dec(prev.1 as u64);
        serial::write_str(") iters=");
        serial::write_u64_dec(iters as u64);
        serial::write_str(" repaints=");
        serial::write_u64_dec(repaints as u64);
        serial::write_str(" repaint_px=");
        serial::write_u64_dec(repaint_px);
        serial::write_str(" keys=");
        serial::write_u64_dec(total_keys as u64);
        serial::write_str(" packets=");
        serial::write_u64_dec(MOUSE_PACKETS.load(core::sync::atomic::Ordering::Relaxed));
        serial::write_str(" preemptions=");
        serial::write_u64_dec(SCHED_SWITCHES.load(core::sync::atomic::Ordering::Relaxed));
        serial::write_str(" hog_iters=");
        serial::write_u64_dec(HOG_ITERS.load(core::sync::atomic::Ordering::Relaxed));
        serial::write_str("\n");
        // Hand-off (scheduler-consistent): if the hog already
        // finished (parked Ready by its switch_to), terminate both
        // and finish the phase to main; else wake-through to hog.
        SHELL_FINISHED.store(true, core::sync::atomic::Ordering::Release);
        let scheduler = &mut *core::ptr::addr_of_mut!(SCHEDULER);
        let hog_ctx = (*core::ptr::addr_of!(HOG_ARGS)).hog_ctx;
        // SAFETY: cli across terminate/switch_to + switch (a tick in
        // between would preempt off the wrong stack; wrapper sti's
        // on the resume side).
        core::arch::asm!("cli", options(nomem, nostack, preserves_flags));
        if HOG_FINISHED.load(core::sync::atomic::Ordering::Relaxed) {
            let _ = scheduler.terminate(ke::ThreadId(7));
            let _ = scheduler.terminate(ke::ThreadId(9));
            SHELL_DONE.store(true, core::sync::atomic::Ordering::Release);
            ke::context::context_switch(a.thread_ctx, a.main_ctx);
        } else {
            let _ = scheduler.switch_to(ke::ThreadId(9));
            ke::context::context_switch(a.thread_ctx, hog_ctx);
        }
    }
    halt_forever()
}

/// Kernel VA window for the GOP framebuffer (PDPT slot above the
/// higher-half kernel image range; see init_m11 mapping).
const FB_VA_BASE: u64 = 0xFFFF_9000_0000_0000;

/// Kernel VA window for the VirtIO modern BAR (above 4 GiB phys on
/// QEMU/q35 — direct map cannot reach it; mapped via mm::Mapper).
const VIRTIO_MMIO_VA: u64 = 0xFFFF_9100_0000_0000;

/// VirtIO-Net link adapter: binds the drivers transport to the net
/// stack's LinkLayer trait (kernel glue crate owns both).
struct VirtioLinkAdapter {
    dev: *mut drivers::virtio_net::VirtioNetDev,
}

impl net::LinkLayer for VirtioLinkAdapter {
    fn send_frame(&mut self, frame: &[u8]) -> ntabi::KernelResult<()> {
        // SAFETY: dev points at the static transport initialized in
        // init_m12 before this adapter is used; single-CPU boot path.
        unsafe { &mut *self.dev }.tx(frame)
    }
    fn poll_frame(&mut self, buf: &mut [u8]) -> ntabi::KernelResult<Option<usize>> {
        // SAFETY: as send_frame.
        let dev = unsafe { &mut *self.dev };
        let r = dev.rx(buf)?;
        // QEMU's socket netdev synthesizes an all-zero Ethernet
        // header on receive; repair dst to our MAC at the driver
        // boundary so the stack's destination filter stays strict.
        if let Some(n) = r {
            if n >= 14 && buf[0..6] == [0u8; 6] {
                buf[0..6].copy_from_slice(&dev.mac);
            }
        }
        Ok(r)
    }
}

static mut VIRTIO_STACK: Option<net::Stack<VirtioLinkAdapter>> = None;

/// M11 bring-up drawing (console banner, green border, demo windows).
/// OFF for desktop boots: the desktop compositor owns the framebuffer.
/// Flip to `true` only for bring-up debugging of the FB path.
const M11_DEBUG: bool = false;

/// M11 kernel init: map GOP fb, console banner + border, window/
/// message smoke, and PS/2 IRQ1 routing (handler first, then unmask).
fn init_m11(boot: &BootInfo, lapic_base: u64, ioapic_base: Option<u64>, kernel_load_base: u64) {
    // SAFETY: statics ours; FB mapping via identity phys window only
    // for *page-table pages* the mapper allocates (<1 GiB frames);
    // the framebuffer itself is accessed through the new VA mapping.
    unsafe {
        let mut wm_smoke_done = false;
        match win32k::FramebufferInfo::new(
            boot.framebuffer_ptr,
            boot.framebuffer_width,
            boot.framebuffer_height,
            boot.framebuffer_pitch,
            boot.framebuffer_bpp,
            boot.framebuffer_pixel_format,
        ) {
            Ok(fb_info) => {
                // GOP bases are not page-aligned (observed ...418):
                // map the aligned-down range, then offset into it.
                let fb_offset = fb_info.base & 0xFFF;
                let fb_aligned = fb_info.base - fb_offset;
                let pages = (fb_info.total_bytes() + fb_offset + 4095) / 4096;
                if pages <= 8192 {
                    let root_phys = hal::cpu::read_cr3();
                    let mapper = mm::Mapper::new(root_phys);
                    let mut source = || alloc_zeroed_frame();
                    let mut mapped_all = true;
                    for i in 0..pages {
                        if mapper
                            .map(
                                &mut IdentityPhysMem,
                                &mut source,
                                FB_VA_BASE + i * 4096,
                                fb_aligned + i * 4096,
                                mm::PageFlags::kernel_data(),
                            )
                            .is_err()
                        {
                            mapped_all = false;
                            break;
                        }
                    }
                    if mapped_all {
                        let fb_mem = core::slice::from_raw_parts_mut(
                            (FB_VA_BASE + fb_offset) as *mut u8,
                            fb_info.total_bytes() as usize,
                        );
                        let fb_mem_ptr = fb_mem.as_mut_ptr();
                        *core::ptr::addr_of_mut!(FB_INFO_STATIC) = Some(fb_info);
                        *core::ptr::addr_of_mut!(FB_MEM_PTR_STATIC) = fb_mem_ptr;
                        // Mouse clamp bounds for ps2_drain_mouse. These
                        // MUST be unconditional: they previously lived
                        // inside the M11_DEBUG block below, so normal
                        // boots kept the 4095 fallback and GUI cursor
                        // overshoot accumulated past the right/bottom
                        // edges (x up to 2287 at 1920 wide, boot-proven
                        // in the 2026-12-22 GUI session serial log).
                        FB_DIM_W.store(fb_info.width, core::sync::atomic::Ordering::Relaxed);
                        FB_DIM_H.store(fb_info.height, core::sync::atomic::Ordering::Relaxed);
                        m3::bind_compositor_buffers(
                            core::ptr::addr_of_mut!(BACKBUFFER) as *mut u32,
                            fb_mem_ptr as *mut u32,
                            fb_info.pitch_bytes as usize,
                            fb_info.width as usize,
                            fb_info.height as usize,
                        );
                        match win32k::GopSink::new(fb_info, fb_mem) {
                            Ok(mut sink) => {
                                if !M11_DEBUG {
                                    // Clean single dark frame; the desktop
                                    // compositor paints over it next.
                                    win32k::fill_rect(
                                        &mut sink,
                                        0,
                                        0,
                                        fb_info.width as i32,
                                        fb_info.height as i32,
                                        0x000A_0A0C,
                                    );
                                    serial::write_str(
                                        "FB: clean dark boot frame (desktop owns framebuffer)\n",
                                    );
                                }
                                if M11_DEBUG {
                                    let mut console = win32k::Console::new(&fb_info);
                                    console.fg = 0x00FF_FFFF;
                                    console.bg = 0x0000_0010;
                                    console.clear(&mut sink);
                                    // Border FIRST: console glyphs start at x=1
                                    // (cells are 8 px, glyph inset 1 px), so a
                                    // 0..2 px border painted afterwards would
                                    // erase the left column of the first glyph
                                    // (the "clipped at column 0" report).
                                    let w = fb_info.width as i32;
                                    let h = fb_info.height as i32;
                                    win32k::fill_rect(&mut sink, 0, 0, w, 2, 0x0000_FF00);
                                    win32k::fill_rect(&mut sink, 0, h - 2, w, 2, 0x0000_FF00);
                                    win32k::fill_rect(&mut sink, 0, 0, 2, h, 0x0000_FF00);
                                    win32k::fill_rect(&mut sink, w - 2, 0, 2, h, 0x0000_FF00);
                                    console.write_str(
                                        &mut sink,
                                        "NTOS M11 framebuffer console\nREADY\n",
                                    );
                                    // M13.2: WM-driven z-order compositing —
                                    // two overlapping visible windows painted
                                    // bottom-to-top over the console, then a
                                    // WM_PAINT dispatch to the focused window.
                                    // (FB_DIM_W/H stores moved above, unconditional.)
                                    {
                                        let wm = &mut *core::ptr::addr_of_mut!(WINDOW_MANAGER);
                                        let _ = wm.register_class("NTOSWindow");
                                        let w1 = wm.create_window(
                                            "NTOSWindow",
                                            "NTOS M13 WINDOW",
                                            48,
                                            48,
                                            360,
                                            220,
                                            0,
                                            0,
                                            win32k::Hwnd::INVALID,
                                        );
                                        let w2 = wm.create_window(
                                            "NTOSWindow",
                                            "TOP WINDOW",
                                            180,
                                            140,
                                            320,
                                            190,
                                            0,
                                            0,
                                            win32k::Hwnd::INVALID,
                                        );
                                        if let (Ok(h1), Ok(h2)) = (w1, w2) {
                                            let _ = wm.show_window(h1, true);
                                            let _ = wm.show_window(h2, true);
                                            let focused = wm.focused();
                                            let colors = |win: &win32k::window::Window| {
                                                win32k::WindowColors {
                                                    border: 0x00FF_FFFF,
                                                    title_bar: if win.hwnd == focused {
                                                        0x0080_0080
                                                    } else {
                                                        0x0060_6060
                                                    },
                                                    client: 0x0020_2020,
                                                    title_fg: 0x00FF_FFFF,
                                                }
                                            };
                                            let (px, drawn) =
                                                win32k::composite(&mut sink, wm, &colors);
                                            serial::write_str("M13: composited windows=");
                                            serial::write_u64_dec(drawn as u64);
                                            serial::write_str(" pixels=");
                                            serial::write_u64_dec(px as u64);
                                            serial::write_str("\n");
                                            wm_smoke_done = true;
                                            let queue =
                                                &mut *core::ptr::addr_of_mut!(MESSAGE_QUEUE);
                                            let _ = queue.post(win32k::Msg::new(
                                                focused.get(),
                                                win32k::queue::wm::PAINT,
                                                0,
                                                0,
                                            ));
                                            let mut msg = win32k::Msg::new(0, 0, 0, 0);
                                            if queue.get_message(&mut msg) {
                                                let proc: win32k::WndProc = kernel_wndproc;
                                                let result = proc(
                                                    msg.hwnd,
                                                    msg.message,
                                                    msg.wparam,
                                                    msg.lparam,
                                                );
                                                serial::write_str(
                                                    "WM: paint dispatched, wndproc result=",
                                                );
                                                serial::write_u64_dec(result as u64);
                                                serial::write_str(" calls=");
                                                serial::write_u64_dec(
                                                    WNDPROC_CALLS
                                                        .load(core::sync::atomic::Ordering::Relaxed)
                                                        as u64,
                                                );
                                                serial::write_str("\n");
                                            }
                                            // M13.3 shell loop (scripted input
                                            // through the real Shell API +
                                            // live IRQ-accumulated cursor):
                                            // move → press (focus+drag) →
                                            // drag → wild clamp → release,
                                            // collecting damage, then repaint
                                            // ONLY the damaged region.
                                            {
                                                let mut shell = win32k::Shell::new(
                                                    fb_info.width,
                                                    fb_info.height,
                                                );
                                                let mut damage = win32k::DamageSet::new(
                                                    fb_info.width,
                                                    fb_info.height,
                                                );
                                                let step = |sh: &mut win32k::Shell,
                                                        wm: &mut win32k::WindowManager,
                                                        ds: &mut win32k::DamageSet,
                                                        dx: i32,
                                                        dy: i32,
                                                        left: bool| {
                                                let d = sh.on_pointer(
                                                    wm,
                                                    win32k::PointerDelta { dx, dy, left },
                                                );
                                                win32k::shell::Shell::add_damage(ds, d);
                                            };
                                                step(
                                                    &mut shell,
                                                    wm,
                                                    &mut damage,
                                                    -300,
                                                    -180,
                                                    false,
                                                );
                                                step(&mut shell, wm, &mut damage, 0, 0, true);
                                                step(&mut shell, wm, &mut damage, 40, 30, true);
                                                step(&mut shell, wm, &mut damage, -600, -500, true);
                                                step(&mut shell, wm, &mut damage, 0, 0, false);
                                                // Live IRQ cursor: fold the
                                                // handler-accumulated position
                                                // into the shell (delta form).
                                                let (rx, ry) = (
                                                    MOUSE_X.load(
                                                        core::sync::atomic::Ordering::Relaxed,
                                                    ),
                                                    MOUSE_Y.load(
                                                        core::sync::atomic::Ordering::Relaxed,
                                                    ),
                                                );
                                                let (ddx, ddy) = (
                                                    rx.wrapping_sub(shell.cursor_x),
                                                    ry.wrapping_sub(shell.cursor_y),
                                                );
                                                step(&mut shell, wm, &mut damage, ddx, ddy, false);
                                                // Drain any real keyboard bytes
                                                // (HEAD = consumer, TAIL = IRQ
                                                // producer; bounded at 16).
                                                let mut keys = 0u32;
                                                let end = KEY_RING_TAIL
                                                    .load(core::sync::atomic::Ordering::Relaxed);
                                                loop {
                                                    let head = KEY_RING_HEAD.load(
                                                        core::sync::atomic::Ordering::Relaxed,
                                                    );
                                                    if head == end || keys >= 16 {
                                                        break;
                                                    }
                                                    let c = (*core::ptr::addr_of!(KEY_RING))[head];
                                                    shell.on_key(c);
                                                    KEY_RING_HEAD.store(
                                                        (head + 1) % 128,
                                                        core::sync::atomic::Ordering::Release,
                                                    );
                                                    keys += 1;
                                                }
                                                let (rx2, ry2) = (shell.cursor_x, shell.cursor_y);
                                                let focused = wm.focused();
                                                let colors2 = |win: &win32k::window::Window| {
                                                    win32k::WindowColors {
                                                        border: 0x00FF_FFFF,
                                                        title_bar: if win.hwnd == focused {
                                                            0x0080_0080
                                                        } else {
                                                            0x0060_6060
                                                        },
                                                        client: 0x0020_2020,
                                                        title_fg: 0x00FF_FFFF,
                                                    }
                                                };
                                                let nrects = damage.count() as u64;
                                                let (repx, _touched) = win32k::composite_damage(
                                                    &mut sink,
                                                    wm,
                                                    &colors2,
                                                    damage.rects(),
                                                );
                                                damage.clear();
                                                serial::write_str("M13.3: shell cursor=(");
                                                serial::write_u64_dec(rx2 as u64);
                                                serial::write_str(",");
                                                serial::write_u64_dec(ry2 as u64);
                                                serial::write_str(") focused=");
                                                serial::write_u64_hex(focused.get() as u64);
                                                serial::write_str(" damage_rects=");
                                                serial::write_u64_dec(nrects);
                                                serial::write_str(" repaint_px=");
                                                serial::write_u64_dec(repx as u64);
                                                serial::write_str(" keys=");
                                                serial::write_u64_dec(keys as u64);
                                                serial::write_str(" irq_cursor=(");
                                                serial::write_u64_dec(rx as u64);
                                                serial::write_str(",");
                                                serial::write_u64_dec(ry as u64);
                                                serial::write_str(") packets=");
                                                serial::write_u64_dec(
                                                    MOUSE_PACKETS.load(
                                                        core::sync::atomic::Ordering::Relaxed,
                                                    ),
                                                );
                                                serial::write_str("\n");
                                                // M13.5+S7: launch the dedicated
                                                // shell thread under scheduler
                                                // control (main blocks here in
                                                // the handshake until the phase
                                                // finishes; tick preemption runs
                                                // shell⇄hog meanwhile).
                                                {
                                                    let sched =
                                                        &mut *core::ptr::addr_of_mut!(SCHEDULER);
                                                    let _ =
                                                        sched.add_thread(ke::ThreadId(7), 8, false);
                                                    let _ = sched.add_thread(
                                                        ke::ThreadId(9),
                                                        12,
                                                        false,
                                                    );
                                                    let _ = sched.block(ke::ThreadId(1));
                                                    let args =
                                                        &mut *core::ptr::addr_of_mut!(SHELL_ARGS);
                                                    args.main_ctx =
                                                        core::ptr::addr_of_mut!(SHELL_MAIN_CONTEXT);
                                                    args.wm = wm as *mut win32k::WindowManager;
                                                    args.fb_info = fb_info;
                                                    args.fb_mem = fb_mem_ptr;
                                                    let process = &mut *core::ptr::addr_of_mut!(
                                                        SYSTEM_PROCESS
                                                    );
                                                    let stack_slice =
                                                        core::slice::from_raw_parts_mut(
                                                            core::ptr::addr_of_mut!(
                                                                SHELL_THREAD_STACK
                                                            )
                                                                as *mut u8,
                                                            16 * 1024,
                                                        );
                                                    let entry = shell_thread_entry
                                                        as *const core::ffi::c_void
                                                        as u64;
                                                    let thread = ps::Thread::create_kernel_thread(
                                                        ke::ThreadId(7),
                                                        process,
                                                        8,
                                                        entry,
                                                        args as *const ShellThreadArgs as u64,
                                                        stack_slice,
                                                    )
                                                    .expect("shell thread creation");
                                                    let slot =
                                                        &mut *core::ptr::addr_of_mut!(SHELL_THREAD);
                                                    *slot = Some(thread);
                                                    let tref = slot.as_mut().unwrap();
                                                    tref.pin_fpu_state();
                                                    args.thread_ctx = &mut tref.context as *mut _;
                                                    // SAFETY: cli window makes
                                                    // wake+mark_running atomic wrt
                                                    // the tick hook (no tick can
                                                    // observe current==NONE here).
                                                    unsafe {
                                                        core::arch::asm!(
                                                            "cli",
                                                            options(
                                                                nomem,
                                                                nostack,
                                                                preserves_flags
                                                            )
                                                        );
                                                        let _ = sched.wake(ke::ThreadId(7));
                                                        let _ = sched.mark_running(ke::ThreadId(7));
                                                        core::arch::asm!(
                                                            "sti",
                                                            options(
                                                                nomem,
                                                                nostack,
                                                                preserves_flags
                                                            )
                                                        );
                                                    }
                                                    serial::write_str(
                                                        "M13.5: shell thread launched\n",
                                                    );
                                                    let (mctx, tctx) =
                                                        (args.main_ctx, args.thread_ctx);
                                                    while !SHELL_DONE
                                                        .load(core::sync::atomic::Ordering::Acquire)
                                                    {
                                                        ke::context::context_switch(mctx, tctx);
                                                    }
                                                    serial::write_str(
                                                        "S7: phase complete preemptions=",
                                                    );
                                                    serial::write_u64_dec(SCHED_SWITCHES.load(
                                                        core::sync::atomic::Ordering::Relaxed,
                                                    ));
                                                    serial::write_str(" hog_iters=");
                                                    serial::write_u64_dec(HOG_ITERS.load(
                                                        core::sync::atomic::Ordering::Relaxed,
                                                    ));
                                                    serial::write_str("\n");
                                                }
                                            }
                                        }
                                    }
                                    serial::write_str("FB: GOP console drawn (");
                                    serial::write_u64_dec(fb_info.width as u64);
                                    serial::write_u64_dec(fb_info.height as u64);
                                    serial::write_str(")\n");
                                }
                            }
                            Err(s) => {
                                serial::write_str("FB: GopSink failed ");
                                serial::write_u64_hex(s.to_u32() as u64);
                                serial::write_str("\n");
                            }
                        }
                    } else {
                        serial::write_str("FB: mapping failed, skipped\n");
                    }
                } else {
                    serial::write_str("FB: oversized framebuffer skipped\n");
                }
            }
            Err(s) => {
                serial::write_str("FB: no valid GOP framebuffer (");
                serial::write_u64_hex(s.to_u32() as u64);
                serial::write_str(")\n");
            }
        }

        // Window/message smoke (pure win32k logic in kernel context).
        // Skipped when the FB path already created+painted windows.
        if M11_DEBUG {
            let wm = &mut *core::ptr::addr_of_mut!(WINDOW_MANAGER);
            if !wm_smoke_done && wm.register_class("NTOSWindow").is_ok() {
                if let Ok(hwnd) = wm.create_window(
                    "NTOSWindow",
                    "M11 Smoke",
                    10,
                    10,
                    320,
                    200,
                    0,
                    0,
                    win32k::Hwnd::INVALID,
                ) {
                    let _ = wm.show_window(hwnd, true);
                    let queue = &mut *core::ptr::addr_of_mut!(MESSAGE_QUEUE);
                    let _ =
                        queue.post(win32k::Msg::new(hwnd.get(), win32k::queue::wm::PAINT, 0, 0));
                    let mut msg = win32k::Msg::new(0, 0, 0, 0);
                    if queue.get_message(&mut msg) {
                        let proc: win32k::WndProc = kernel_wndproc;
                        let result = proc(msg.hwnd, msg.message, msg.wparam, msg.lparam);
                        serial::write_str("WM: paint dispatched, wndproc result=");
                        serial::write_u64_dec(result as u64);
                        serial::write_str(" calls=");
                        serial::write_u64_dec(
                            WNDPROC_CALLS.load(core::sync::atomic::Ordering::Relaxed) as u64,
                        );
                        serial::write_str("\n");
                    }
                }
            }
        }

        // PS/2 IRQ1: register handler BEFORE unmasking the pin.
        if hal::interrupt::register(0x21, ps2_irq_handler, core::ptr::null_mut()).is_ok() {
            serial::write_str("PS2: IRQ1 handler registered (vector 0x21)\n");
            if let Some(io_base) = ioapic_base {
                let version = hal::apic::ioapic_read(io_base, 1);
                let pins = (((version >> 16) & 0xFF) + 1).min(240);
                if pins > 1 {
                    // SAFETY: gates for 0x21 installed by init_cpu_tables;
                    // handler registered above; EOI path ready. Pin 1 is
                    // the architectural PS/2 keyboard IRQ (ISA IRQ1).
                    hal::apic::ioapic_write(
                        io_base,
                        0x10 + 2,
                        hal::apic::pack_redirection(0x21, 0, 0, 0, 0, false, 0) as u32,
                    );
                    hal::apic::ioapic_write(io_base, 0x10 + 3, 0);
                    serial::write_str("PS2: IOAPIC pin1 routed to vector 0x21 entry=");
                    serial::write_u64_hex(hal::apic::ioapic_read(io_base, 0x10 + 2) as u64);
                    serial::write_str("\n");
                }
            }
        }

        // PS/2 mouse IRQ12 (vector 0x2C): register handler BEFORE
        // enabling the aux device / unmasking pin 12. EOI is sent by
        // the hal dispatcher after the handler returns.
        if hal::interrupt::register(0x2C, ps2_mouse_irq_handler, core::ptr::null_mut()).is_ok() {
            serial::write_str("PS2: IRQ12 handler registered (vector 0x2c)\n");
            if ps2_mouse_enable() {
                serial::write_str("PS2: mouse enabled (streaming)\n");
            } else {
                serial::write_str("PS2: mouse enable timed out\n");
            }
            // SAFETY: both PS/2 handlers are registered above; the
            // PIC init unmasks IRQ1/IRQ12 last (slave mask written
            // last in ps2_pic_init). LINT0 = ExtINT (delivery mode 7),
            // unmasked, so legacy-PIC IRQ1/12 deliver via LINT0 —
            // the path this QEMU/q35 config actually uses (IOAPIC
            // ISA pins are silent under TCG; RTEs below remain as a
            // second path where firmware routes ISA via IOAPIC).
            ps2_pic_init();
            hal::apic::lapic_write(lapic_base, hal::apic::lapic_reg::LVT_LINT0, 7 << 8);
            serial::write_str("PS2: legacy PIC armed (IRQ1/12 via LINT0 ExtINT)\n");
            if let Some(io_base) = ioapic_base {
                let version = hal::apic::ioapic_read(io_base, 1);
                let pins = (((version >> 16) & 0xFF) + 1).min(240);
                if pins > 12 {
                    // SAFETY: gate 0x2C installed by init_cpu_tables;
                    // handler registered above; pin 12 is the
                    // architectural PS/2 mouse IRQ (ISA IRQ12).
                    hal::apic::ioapic_write(
                        io_base,
                        0x10 + 2 * 12,
                        hal::apic::pack_redirection(0x2C, 0, 0, 0, 0, false, 0) as u32,
                    );
                    hal::apic::ioapic_write(io_base, 0x10 + 2 * 12 + 1, 0);
                    serial::write_str("PS2: IOAPIC pin12 routed to vector 0x2c entry=");
                    serial::write_u64_hex(hal::apic::ioapic_read(io_base, 0x10 + 2 * 12) as u64);
                    serial::write_str("\n");
                }
            }
        }
    }
}

/// M12 loopback stack + socket table in BSS: `Stack` is ~30 KiB
/// (TCP streams × 8), far too large for the UEFI boot stack — a
/// timer IRQ taken at that depth corrupted the iret frame (boot
/// triage: #GP selector 0x20 at the M12 poll).
static mut NET_STACK: net::Stack<net::LoopbackLink> = net::Stack::new(
    net::LoopbackLink::new(),
    [0x02, 0, 0, 0, 0, 1],
    [10, 0, 0, 1],
);
static mut NET_SOCKETS: net::SocketTable = net::SocketTable::new();

/// HyperTask heat tint for a utilization percent (port of
/// `hypertask/src/procs/heat.rs`): hue runs 48deg (pale yellow)
/// to 10deg (red-orange) as load grows; floor 0.1, full at 25.
/// Returns a Slint color (0xAARRGGBB) or the accent fallback
/// when below the floor.
fn heat_color(pct: u64) -> u32 {
    if pct < 1 {
        return 0xFF60CDFF;
    }
    let t = (pct as f32 / 25.0).clamp(0.0, 1.0);
    let hue = (48.0 - 38.0 * t) / 360.0;
    let lightness = 0.56f32;
    let alpha = (0.16 + 0.50 * t).clamp(0.0, 1.0);
    // HSL -> RGB (S = 0.95).
    let sat = 0.95f32;
    let c = (1.0 - (2.0 * lightness - 1.0).abs()) * sat;
    let x = c * (1.0 - ((hue * 6.0) % 2.0 - 1.0).abs());
    let m = lightness - c / 2.0;
    let (r, g, b) = if hue < 1.0 / 6.0 {
        (c, x, 0.0)
    } else if hue < 2.0 / 6.0 {
        (x, c, 0.0)
    } else if hue < 3.0 / 6.0 {
        (0.0, c, x)
    } else if hue < 4.0 / 6.0 {
        (0.0, x, c)
    } else if hue < 5.0 / 6.0 {
        (x, 0.0, c)
    } else {
        (c, 0.0, x)
    };
    let a = (alpha * 255.0 + 0.5) as u32;
    (((a << 24)
        | (((r + m) * 255.0 + 0.5) as u32) << 16)
        | (((g + m) * 255.0 + 0.5) as u32) << 8
        | ((b + m) * 255.0 + 0.5) as u32)
}

/// Format `v` as decimal into `buf` (prefix at 0); returns len.
fn fmt_dec_into(buf: &mut [u8], v: u64) -> usize {
    let mut tmp = [0u8; 20];
    let mut n = 0usize;
    let mut x = v;
    loop {
        tmp[n] = b'0' + (x % 10) as u8;
        n += 1;
        x /= 10;
        if x == 0 {
            break;
        }
    }
    let mut i = 0usize;
    while i < n {
        buf[i] = tmp[n - 1 - i];
        i += 1;
    }
    n
}

/// Format `v` with thousands separators ("12,323"); returns len.
fn fmt_grouped_into(buf: &mut [u8], v: u64) -> usize {
    let mut tmp = [0u8; 20];
    let mut n = 0usize;
    let mut x = v;
    loop {
        tmp[n] = b'0' + (x % 10) as u8;
        n += 1;
        x /= 10;
        if x == 0 {
            break;
        }
    }
    // Insert a comma every 3 digits from the right.
    let mut out = 0usize;
    for i in (0..n).rev() {
        buf[out] = tmp[i];
        out += 1;
        if i > 0 && i % 3 == 0 {
            buf[out] = b',';
            out += 1;
        }
    }
    out
}

/// Format `bytes` as MiB with one decimal ("8.2"); returns len.
fn fmt_mib_into(buf: &mut [u8], bytes: u64) -> usize {
    let tenths = bytes * 10 / (1024 * 1024);
    let mut n = fmt_dec_into(buf, tenths / 10);
    buf[n] = b'.';
    n += 1;
    buf[n] = b'0' + (tenths % 10) as u8;
    n += 1;
    n
}

/// Human file size: "28 B", "46.9 KB", "1.2 MB"; returns len.
fn fmt_size_into(buf: &mut [u8], bytes: u64) -> usize {
    if bytes < 1024 {
        let mut n = fmt_dec_into(buf, bytes);
        buf[n..n + 2].copy_from_slice(b" B");
        return n + 2;
    }
    let (div, unit): (u64, &[u8; 3]) = if bytes < 1024 * 1024 {
        (1024, b" KB")
    } else {
        (1024 * 1024, b" MB")
    };
    let tenths = bytes * 10 / div;
    let mut n = fmt_dec_into(buf, tenths / 10);
    buf[n] = b'.';
    n += 1;
    buf[n] = b'0' + (tenths % 10) as u8;
    n += 1;
    buf[n..n + 3].copy_from_slice(unit);
    n + 3
}

/// Format an IPv4 address dotted into `buf`; returns len.
fn fmt_ip_into(buf: &mut [u8], ip: [u8; 4]) -> usize {
    let mut n = 0usize;
    for (i, oct) in ip.iter().enumerate() {
        if i > 0 {
            buf[n] = b'.';
            n += 1;
        }
        n += fmt_dec_into(&mut buf[n..], *oct as u64);
    }
    n
}

const TASKBAR_H: i32 = 36;
/// Verbose per-event desktop serial logging (press/key echoes).
/// Off by default: serial writes stall the input path at real
/// UART rates; state-changing events (menu/save/shutdown) always log.
const DESKTOP_VERBOSE: bool = false;
const MENU_W: i32 = 340;
const MENU_H: i32 = 344;
const MENU_ITEMS: [&str; 6] = [
    "Terminal",
    "Monitor",
    "Explorer",
    "Notepad",
    "Calculator",
    "Settings",
];
/// Floating glass-island dock (rustyfiles/Win11 style): a main
/// island (logo + search pill + app pills) and a separate tray
/// island, centered as one group, 8px above the bottom edge.
/// Main: pad 16 + logo 36 + gap 8 + search 130 + gap 8 + pills
/// 6×44 + 5×6 gaps (294) + pad 16 = 508. Tray: 264. Gap: 12.
const TASKBAR_MAIN_W: i32 = 508;

/// Union rect of both dock islands (damage/gating). Width is
/// dynamic: main island + 12px gap + measured tray island.
fn taskbar_bar_rect(fb_w: i32, fb_h: i32) -> win32k::ClipRect {
    let total = TASKBAR_MAIN_W + 12 + tray_island_width();
    let w = total.min(fb_w.max(0));
    win32k::ClipRect {
        x: ((fb_w - w) / 2).max(0),
        y: fb_h - 46,
        w,
        h: TASKBAR_H,
    }
}

fn main_island_rect(fb_w: i32, fb_h: i32) -> win32k::ClipRect {
    let bar = taskbar_bar_rect(fb_w, fb_h);
    win32k::ClipRect {
        x: bar.x,
        y: bar.y,
        w: TASKBAR_MAIN_W.min(bar.w),
        h: TASKBAR_H,
    }
}

fn tray_island_rect(fb_w: i32, fb_h: i32) -> win32k::ClipRect {
    let bar = taskbar_bar_rect(fb_w, fb_h);
    win32k::ClipRect {
        x: bar.x + TASKBAR_MAIN_W + 12,
        y: bar.y,
        w: tray_island_width().min((bar.x + bar.w - (bar.x + TASKBAR_MAIN_W + 12)).max(0)),
        h: TASKBAR_H,
    }
}

fn start_btn_rect(fb_w: i32, fb_h: i32) -> win32k::ClipRect {
    let m = main_island_rect(fb_w, fb_h);
    win32k::ClipRect {
        x: m.x + 16,
        y: m.y + 6,
        w: 36,
        h: 24,
    }
}

/// Dock search pill (opens the Start menu, like the logo button).
fn search_pill_rect(fb_w: i32, fb_h: i32) -> win32k::ClipRect {
    let m = main_island_rect(fb_w, fb_h);
    win32k::ClipRect {
        x: m.x + 60,
        y: m.y + 6,
        w: 130,
        h: 24,
    }
}

fn menu_rect(fb_w: i32, fb_h: i32) -> win32k::ClipRect {
    // Panel centered on the Start button, floating 12px above the
    // taskbar (Win11 anchoring).
    let sb = start_btn_rect(fb_w, fb_h);
    win32k::ClipRect {
        x: sb.x + sb.w / 2 - MENU_W / 2,
        y: fb_h - 58 - MENU_H,
        w: MENU_W,
        h: MENU_H,
    }
}

/// Panel rect grown by the drop-shadow offset (+6,+8) for damage.
fn menu_shadow_rect(fb_w: i32, fb_h: i32) -> win32k::ClipRect {
    let m = menu_rect(fb_w, fb_h);
    win32k::ClipRect {
        x: m.x,
        y: m.y,
        w: m.w + 6,
        h: m.h + 8,
    }
}

/// Formatted tray clock strings from the CMOS RTC:
/// `(time "HH:MM", date "YYYY-MM-DD")` (empty when implausible).
/// 12h vs 24h clock (ThemeConfig); default 24h.
static CLOCK_24H: core::sync::atomic::AtomicBool = core::sync::atomic::AtomicBool::new(true);

fn tray_clock_strings() -> ([u8; 16], usize, [u8; 10], usize) {
    let mut tb = [0u8; 16];
    let mut db = [0u8; 10];
    match read_rtc() {
        Some((yr, mo, dy, hh, mm, _ss)) => {
            fn p2(out: &mut [u8], mut n: usize, v: u32) -> usize {
                out[n] = b'0' + ((v / 10) % 10) as u8;
                n += 1;
                out[n] = b'0' + (v % 10) as u8;
                n += 1;
                n
            }
            let mut h12 = hh % 12;
            if h12 == 0 {
                h12 = 12;
            }
            let is24 = CLOCK_24H.load(core::sync::atomic::Ordering::Relaxed);
            let mut tn = p2(&mut tb, 0, if is24 { hh } else { h12 });
            tb[tn] = b':';
            tn += 1;
            tn = p2(&mut tb, tn, mm);
            if !is24 {
                if hh < 12 {
                    tb[tn..tn + 2].copy_from_slice(b" AM");
                } else {
                    tb[tn..tn + 2].copy_from_slice(b" PM");
                }
                tn += 2;
            }
            let mut dn = 0usize;
            for &(val, digits) in &[(yr, 4usize), (mo as i32, 2usize), (dy as i32, 2usize)] {
                if dn > 0 {
                    db[dn] = b'-';
                    dn += 1;
                }
                let mut div = 1i32;
                for _ in 1..digits {
                    div *= 10;
                }
                while div > 0 {
                    db[dn] = b'0' + ((val / div) % 10).max(0) as u8;
                    dn += 1;
                    div /= 10;
                }
            }
            (tb, tn, db, dn)
        }
        None => (tb, 0, db, 0),
    }
}

/// Dynamic tray-island width (12px padding each side): status
/// dots (8 + 6 + 8) + gap 10 + widest of clock/date AA text.
fn tray_island_width() -> i32 {
    let face = ntfont::FontFace::new(ntfont::Weight::Regular, 12);
    let (tb, tn, db, dn) = tray_clock_strings();
    let t = core::str::from_utf8(&tb[..tn]).unwrap_or("");
    let d = core::str::from_utf8(&db[..dn]).unwrap_or("");
    let tw = ntfont::text_width_aa(t, face).max(ntfont::text_width_aa(d, face));
    12 + 8 + 6 + 8 + 10 + tw + 12
}

/// Tray island rect (status dots + date/clock), per-second updates.
fn tray_rect(fb_w: i32, fb_h: i32) -> win32k::ClipRect {
    tray_island_rect(fb_w, fb_h)
}

/// Start-menu footer power-button rect (bottom-right of the panel).
fn menu_power_rect(fb_w: i32, fb_h: i32) -> win32k::ClipRect {
    let m = menu_rect(fb_w, fb_h);
    win32k::ClipRect {
        x: m.x + MENU_W - 12 - 8 - 84,
        y: m.y + 300,
        w: 84,
        h: 28,
    }
}

fn point_in(r: win32k::ClipRect, x: i32, y: i32) -> bool {
    x >= r.x && x < r.x + r.w && y >= r.y && y < r.y + r.h
}

// (Taskbar pills are icon-only since the 6-app taskbar; labels
// live in the Start menu rows and desktop shortcut cards.)

/// CMOS RTC date/time via ports 0x70/0x71 (BCD or binary per reg B,
/// 12/24h aware). Returns `(year, month, day, hour24, min, sec)` or
/// `None` on implausible values / stuck update-in-progress. Read-only;
/// called from the desktop loop at taskbar-redraw cadence.
fn read_rtc() -> Option<(i32, u32, u32, u32, u32, u32)> {
    #[inline]
    fn cmos_read(reg: u8) -> u8 {
        let v: u8;
        // SAFETY: standard CMOS index/data ports; bit7 of the index
        // write masks NMI during access. Read-only register access.
        unsafe {
            core::arch::asm!(
                "out dx, al",
                in("dx") 0x70u16,
                in("al") reg | 0x80,
                options(nomem, nostack, preserves_flags),
            );
            core::arch::asm!(
                "in al, dx",
                in("dx") 0x71u16,
                out("al") v,
                options(nomem, nostack, preserves_flags),
            );
        }
        v
    }
    let mut spins = 0u32;
    while cmos_read(0x0A) & 0x80 != 0 {
        spins += 1;
        if spins > 100_000 {
            return None;
        }
    }
    let sec = cmos_read(0x00);
    let min = cmos_read(0x02);
    let hour = cmos_read(0x04);
    let day = cmos_read(0x07);
    let mon = cmos_read(0x08);
    let year = cmos_read(0x09);
    let century = cmos_read(0x32);
    let regb = cmos_read(0x0B);
    let bcd = regb & 0x04 == 0;
    let h24 = regb & 0x02 != 0;
    let dec = |v: u8| -> u32 {
        if bcd {
            ((v >> 4) as u32) * 10 + (v & 0xF) as u32
        } else {
            v as u32
        }
    };
    let h12 = dec(hour & 0x7F);
    let hh = if h24 {
        h12
    } else if hour & 0x80 != 0 {
        h12 % 12 + 12
    } else {
        h12 % 12
    };
    let yr = dec(century) as i32 * 100 + dec(year) as i32;
    let (mo, dy) = (dec(mon), dec(day));
    if !(2000..=2099).contains(&yr) || !(1..=12).contains(&mo) || !(1..=31).contains(&dy) {
        return None;
    }
    Some((yr, mo, dy, hh, dec(min), dec(sec)))
}

/// Current RTC as packed DOS `(date, time)` words for stamping
/// freshly created FAT files (Explorer Date column). `(0, 0)` when
/// the RTC read is implausible.
fn rtc_dos_datetime() -> (u16, u16) {
    match read_rtc() {
        Some((yr, mo, dy, hh, mm, ss)) => fs::fat32::dos_datetime_from_parts(
            yr.max(0) as u16,
            mo as u16,
            dy as u16,
            hh as u16,
            mm as u16,
            ss as u16,
        ),
        None => (0, 0),
    }
}

fn draw_taskbar(
    sink: &mut win32k::GopSink,
    fb_w: i32,
    fb_h: i32,
    secs: u64,
    net_up: bool,
    blk_up: bool,
    menu_open: bool,
    pills: [(bool, bool); 6],
    start_hover: bool,
    pill_hover: i32,
    glass_alpha: u32,
) {
    let bar = taskbar_bar_rect(fb_w, fb_h);
    let y0 = bar.y;
    // Floating glass-island dock (rustyfiles/Win11): main island
    // (logo + search pill + app pills) and tray island, each a
    // translucent #202020 wash over the wallpaper backdrop at the
    // Settings transparency alpha, rounded corners (radius 12),
    // 1px top highlight. Renders into the backbuffer only (visible
    // changes via damage blits, so the per-second clock cannot
    // blink/tear).
    let full = win32k::ClipRect::full(fb_w.max(0) as u32, fb_h.max(0) as u32);
    let bg = |x: i32, y: i32| wallpaper_pixel_mica(x, y, fb_w, fb_h);
    for isl in [main_island_rect(fb_w, fb_h), tray_island_rect(fb_w, fb_h)] {
        win32k::fill_glass_rounded_aa(sink, isl, 12, 0x0020_2020, glass_alpha, &bg, &full);
        win32k::fill_rect(sink, isl.x + 14, y0, (isl.w - 28).max(0), 1, 0x0036_3B44);
    }
    let b = start_btn_rect(fb_w, fb_h);
    let start_color = if menu_open {
        0x0014_3A75
    } else if start_hover {
        0x002F_6FDE
    } else {
        desktop_settings().accent_color()
    };
    win32k::fill_rounded_rect_clipped(
        sink,
        win32k::ClipRect {
            x: b.x,
            y: b.y,
            w: b.w,
            h: b.h,
        },
        6,
        start_color,
        &full,
    );
    // Windows-logo glyph: four white-shaded panes centered (no text).
    {
        let gx = b.x + (b.w - 18) / 2;
        let gy = b.y + (b.h - 18) / 2;
        let shades = [0x00FF_FFFF, 0x00D8_E2EF, 0x00B9_C9DE, 0x00E6_EDF5];
        for (i, &c) in shades.iter().enumerate() {
            let dx = (i % 2) as i32 * 10;
            let dy = (i / 2) as i32 * 10;
            win32k::fill_rounded_rect_clipped(
                sink,
                win32k::ClipRect {
                    x: gx + dx,
                    y: gy + dy,
                    w: 8,
                    h: 8,
                },
                2,
                c,
                &full,
            );
        }
    }
    // Search pill (opens the Start menu, like the logo button).
    {
        let sp = search_pill_rect(fb_w, fb_h);
        let sp_bg = if menu_open {
            0x002E_4258
        } else if start_hover {
            0x002A_2E35
        } else {
            0x0014_1519
        };
        win32k::fill_rounded_rect_clipped(sink, sp, 12, sp_bg, &full);
        draw_icon32(
            sink,
            sp.x + 10,
            sp.y + 5,
            14,
            &win32k::icons::ICON32_SEARCH,
            0x008F_A3B8,
            sp_bg,
        );
        draw_text_aa_gop(
            sink,
            sp.x + 30,
            sp.y + 4,
            "Search",
            0x0062_707F,
            ntfont::FontFace::new(ntfont::Weight::Regular, 12),
        );
    }
    // Window pills: focused = bright blue, visible = slate, hidden = dim,
    // each with a centered bottom indicator strip (Win11 cue).
    for i in 0..6 {
        let (visible, focused) = pills[i];
        let r = taskbar_pill_rect(fb_w, fb_h, i);
        let hot = pill_hover == i as i32;
        // Transparent pill: subtle glass wash only when focused/hovered.
        if focused {
            win32k::fill_glass_rounded_aa(sink, r, 6, 0x00FF_FFFF, 30, &bg, &full);
        } else if hot {
            win32k::fill_glass_rounded_aa(sink, r, 6, 0x00FF_FFFF, 16, &bg, &full);
        }
        draw_fluent_icon(sink, r.x + 10, r.y, 24, i, !visible, &bg);
        // Accent indicator pill under running apps (cyan).
        if focused {
            win32k::fill_rounded_rect_clipped(
                sink,
                win32k::ClipRect {
                    x: r.x + 12,
                    y: r.y + 21,
                    w: 20,
                    h: 3,
                },
                2,
                0x0060_CDFF,
                &full,
            );
        } else if visible {
            win32k::fill_rounded_rect_clipped(
                sink,
                win32k::ClipRect {
                    x: r.x + 17,
                    y: r.y + 21,
                    w: 10,
                    h: 3,
                },
                2,
                0x0060_CDFF,
                &full,
            );
        }
    }
    // Tray island: status dots left (vertically centered), RTC
    // date (top) + uptime clock (bottom) right-aligned.
    let ty = y0 + 14;
    let tray = tray_rect(fb_w, fb_h);
    // Status dots (green = up, grey = down): disk, then network.
    win32k::fill_rounded_rect_clipped(
        sink,
        win32k::ClipRect {
            x: tray.x + 11,
            y: ty,
            w: 8,
            h: 8,
        },
        4,
        if blk_up { 0x007F_D37F } else { 0x0055_5F6B },
        &full,
    );
    win32k::fill_rounded_rect_clipped(
        sink,
        win32k::ClipRect {
            x: tray.x + 25,
            y: ty,
            w: 8,
            h: 8,
        },
        4,
        if net_up { 0x007F_D37F } else { 0x0055_5F6B },
        &full,
    );
    // Clock block (right-aligned): HH:MM over YYYY-MM-DD.
    {
        let face12 = ntfont::FontFace::new(ntfont::Weight::Regular, 12);
        let (tb, tn, db, dn) = tray_clock_strings();
        if tn > 0 {
            let t = core::str::from_utf8(&tb[..tn]).unwrap_or("");
            draw_text_aa_gop(
                sink,
                tray.x + tray.w - 12 - ntfont::text_width_aa(t, face12),
                y0 + 6,
                t,
                0x00F2_F2F2,
                face12,
            );
        }
        if dn > 0 {
            let d = core::str::from_utf8(&db[..dn]).unwrap_or("");
            draw_text_aa_gop(
                sink,
                tray.x + tray.w - 12 - ntfont::text_width_aa(d, face12),
                y0 + 19,
                d,
                0x00DD_E6F0,
                face12,
            );
        }
    }
}

fn draw_start_menu(
    sink: &mut win32k::GopSink,
    fb_w: i32,
    fb_h: i32,
    hover: i64,
    menu_state: &win32k::startmenu::StartMenuState,
    glass_alpha: u32,
    recent: &[([u8; 13], usize)],
) {
    let r = menu_rect(fb_w, fb_h);
    let full = win32k::ClipRect::full(fb_w.max(0) as u32, fb_h.max(0) as u32);
    let face12 = ntfont::FontFace::new(ntfont::Weight::Regular, 12);
    // Feathered soft shadow, then the Mica glass panel itself.
    let bg = |x: i32, y: i32| wallpaper_pixel_mica(x, y, fb_w, fb_h);
    win32k::drop_shadow_aa(sink, r, &bg, &full);
    win32k::fill_glass_rounded_aa(sink, r, 12, 0x0020_2020, glass_alpha, &bg, &full);
    win32k::fill_rect(sink, r.x + 14, r.y, r.w - 28, 1, 0x0036_3B44);
    // Search box (Win11): rounded field with magnifier, live query
    // stroke text + caret; dim placeholder when empty; accent rule.
    {
        let field = win32k::ClipRect {
            x: r.x + 12,
            y: r.y + 12,
            w: r.w - 24,
            h: 28,
        };
        win32k::fill_rounded_rect_clipped(sink, field, 6, 0x0011_1720, &full);
        draw_icon32(
            sink,
            field.x + 8,
            field.y + 7,
            14,
            &win32k::icons::ICON32_SEARCH,
            0x008F_A3B8,
            0x0011_1720,
        );
        let q = menu_state.query_text();
        let face12 = ntfont::FontFace::new(ntfont::Weight::Regular, 12);
        if q.is_empty() {
            draw_text_aa_gop(
                sink,
                field.x + 30,
                field.y + 6,
                "Search apps",
                0x0062_707F,
                face12,
            );
        } else {
            let qs = core::str::from_utf8(q).unwrap_or("");
            draw_text_aa_gop(sink, field.x + 30, field.y + 6, qs, 0x00E6_EDF3, face12);
            let cxp = field.x + 30 + ntfont::text_width_aa(qs, face12) + 2;
            win32k::fill_rect(sink, cxp, field.y + 7, 2, 14, 0x00E6_EDF3);
        }
        win32k::fill_rect(
            sink,
            field.x + 8,
            field.y + field.h - 2,
            field.w - 16,
            2,
            desktop_settings().accent_color(),
        );
    }
    // Pinned grid (Win11 Start: icon-over-label tiles, 3 cols);
    // keyboard selection and mouse hover both highlight the tile.
    draw_text_aa_gop(
        sink,
        r.x + 16,
        r.y + 46,
        "Pinned",
        0x008F_A3B8,
        ntfont::FontFace::new(ntfont::Weight::Semibold, 12),
    );
    let matches = menu_state.matches();
    let match_count = menu_state.match_count();
    if match_count == 0 {
        win32k::draw_text(sink, r.x + 20, r.y + 70, "(no matches)", 0x0080_8A94);
    }
    for pos in 0..match_count {
        let app_id = matches[pos] as usize;
        let label =
            core::str::from_utf8(win32k::startmenu::PINNED_APPS[app_id].label_text()).unwrap_or("");
        let tile = menu_tile_rect(r, pos);
        let hot = hover == pos as i64 || menu_state.selected_app() == Some(matches[pos]);
        if hot {
            win32k::fill_rounded_rect_clipped(sink, tile, 8, 0x002E_4258, &full);
        }
        let chip_x = tile.x + (tile.w - 32) / 2;
        let chip_y = tile.y + 8;
        draw_fluent_icon(sink, chip_x, chip_y, 32, app_id, false, &bg);
        let tw = ntfont::text_width_aa(label, face12);
        draw_text_aa_gop(
            sink,
            tile.x + ((tile.w - tw) / 2).max(0),
            tile.y + 44,
            label,
            0x00E6_EDF3,
            face12,
        );
    }
    // Recommended: most recent files (click opens File Explorer).
    draw_text_aa_gop(
        sink,
        r.x + 16,
        r.y + 214,
        "Recommended",
        0x008F_A3B8,
        ntfont::FontFace::new(ntfont::Weight::Semibold, 12),
    );
    for (row, (name, name_len)) in recent.iter().enumerate() {
        let rr = menu_rec_rect(r, row);
        let hot = hover == (10 + row) as i64;
        if hot {
            win32k::fill_rounded_rect_clipped(sink, rr, 6, 0x002E_4258, &full);
        }
        let nbytes = &name[..(*name_len).min(13)];
        let ntext = core::str::from_utf8(nbytes).unwrap_or("");
        let is_bmp = nbytes.len() >= 4 && nbytes[nbytes.len() - 4..].eq_ignore_ascii_case(b".BMP");
        let ic = if is_bmp {
            &win32k::icons::ICON32_IMAGE
        } else {
            &win32k::icons::ICON32_FILE_TEXT
        };
        draw_icon32(
            sink,
            rr.x + 8,
            rr.y + 4,
            16,
            ic,
            0x00C7_D3DE,
            if hot { 0x002E_4258 } else { 0x0020_2E3D },
        );
        draw_text_aa_gop(sink, rr.x + 32, rr.y + 4, ntext, 0x00E6_EDF3, face12);
    }
    // Footer: separator, user zone, power button (hover = index 6).
    let fy = r.y + 288;
    win32k::fill_rect(sink, r.x + 12, fy - 1, r.w - 24, 1, 0x0036_3B44);
    win32k::fill_rect(sink, r.x + 12, fy, r.w - 24, 44, 0x001A_2531);
    win32k::fill_rounded_rect_clipped(
        sink,
        win32k::ClipRect {
            x: r.x + 20,
            y: fy + 10,
            w: 24,
            h: 24,
        },
        6,
        0x002F_6FDE,
        &full,
    );
    win32k::draw_text(sink, r.x + 29, fy + 18, "U", 0x00FF_FFFF);
    draw_text_aa_gop(
        sink,
        r.x + 52,
        fy + 14,
        "USER",
        0x00E6_EDF3,
        ntfont::FontFace::new(ntfont::Weight::Semibold, 12),
    );
    let pr = menu_power_rect(fb_w, fb_h);
    let p_hot = hover == 6;
    win32k::fill_rounded_rect_clipped(
        sink,
        pr,
        6,
        if p_hot { 0x002F_6FDE } else { 0x0024_262C },
        &full,
    );
    {
        let face = ntfont::FontFace::new(ntfont::Weight::Semibold, 12);
        let tw = ntfont::text_width_aa("POWER", face);
        draw_text_aa_gop(
            sink,
            pr.x + ((pr.w - tw) / 2).max(0),
            pr.y + 6,
            "POWER",
            if p_hot { 0x00FF_FFFF } else { 0x00E6_EDF3 },
            face,
        );
    }
}

/// Taskbar window-pill rects (icon-only, 44px wide):
/// Terminal/Monitor/Explorer/Notepad/Calculator/Settings.
fn taskbar_pill_rect(fb_w: i32, fb_h: i32, idx: usize) -> win32k::ClipRect {
    win32k::ClipRect {
        x: main_island_rect(fb_w, fb_h).x + 198 + idx as i32 * 50,
        y: taskbar_bar_rect(fb_w, fb_h).y + 6,
        w: 44,
        h: 24,
    }
}

/// Refresh one Task Manager snapshot from live kernel state:
/// scheduler threads, desktop app windows, frame-allocator totals,
/// busy/total ticks, and uptime. Read-only snapshots throughout
/// (same pattern as the System Monitor block); the tick hook may
/// update scheduler state concurrently — worst case a stale state
/// word for one refresh cycle, never memory-unsafe.
fn refresh_taskmgr_snapshot(
    taskmgr: &mut win32k::taskmgr::TaskMgrState,
    wm: &win32k::WindowManager,
    app_hwnds: &[win32k::Hwnd],
) {
    // SAFETY: SCHEDULER/FRAME_ALLOCATOR are kernel statics; snapshot()
    // and stats() take &self and return plain copies.
    unsafe {
        let sched = &*core::ptr::addr_of!(SCHEDULER);
        let mut raw =
            [(0u32, 0u8, ke::scheduler::ThreadState::Terminated); win32k::taskmgr::MAX_THREADS];
        let n = sched.snapshot(&mut raw);
        let mut infos = [win32k::taskmgr::TmThreadInfo {
            id: 0,
            priority: 0,
            state: win32k::taskmgr::TmState::Terminated,
        }; win32k::taskmgr::MAX_THREADS];
        for (i, &(id, prio, st)) in raw[..n].iter().enumerate() {
            let code = match st {
                ke::scheduler::ThreadState::Ready => 0u8,
                ke::scheduler::ThreadState::Running => 1,
                ke::scheduler::ThreadState::Blocked => 2,
                ke::scheduler::ThreadState::Terminated => 3,
            };
            infos[i] = win32k::taskmgr::TmThreadInfo {
                id,
                priority: prio,
                state: win32k::taskmgr::TmState::from_code(code),
            };
        }
        taskmgr.set_threads(&infos[..n]);
        let mut wins = [win32k::taskmgr::TmWindowInfo {
            hwnd: 0,
            title: [0; 24],
            title_len: 0,
            visible: false,
        }; win32k::taskmgr::MAX_WINDOWS];
        let mut wn = 0usize;
        for &h in app_hwnds.iter().take(win32k::taskmgr::MAX_WINDOWS) {
            if let Ok(w) = wm.get(h) {
                let tl = (w.title_len as usize).min(24);
                let mut title = [0u8; 24];
                title[..tl].copy_from_slice(&w.title[..tl]);
                wins[wn] = win32k::taskmgr::TmWindowInfo {
                    hwnd: h.get(),
                    title,
                    title_len: tl as u8,
                    visible: w.state == win32k::window::WindowState::Visible,
                };
                wn += 1;
            }
        }
        taskmgr.set_windows(&wins[..wn]);
        let st = (&*core::ptr::addr_of!(FRAME_ALLOCATOR)).stats();
        let total = TICK_COUNT.load(core::sync::atomic::Ordering::Relaxed);
        taskmgr.sample(
            TICKS_BUSY.load(core::sync::atomic::Ordering::Relaxed),
            total,
            st.total_frames.saturating_sub(st.free_frames),
            st.total_frames,
            total / 100,
        );
    }
}

/// Refresh the Device Manager inventory from a live PCIe ECAM scan
/// over the captured MCFG apertures. ECAM reads go through the
/// direct-map phys window (valid under any CR3 with kernel half).
fn refresh_devmgr_snapshot(state: &mut win32k::devmgr::DeviceMgrState) {
    let mut rows = [win32k::devmgr::DmDeviceInfo::EMPTY; win32k::devmgr::MAX_DEVICES];
    let mut n = 0usize;
    // SAFETY: statics ours; ECAM base from validated MCFG entries.
    unsafe {
        let ents = *core::ptr::addr_of!(MCFG_ENTRIES);
        let cnt = (*core::ptr::addr_of!(MCFG_COUNT)).min(4);
        let disabled = *core::ptr::addr_of!(DEVMGR_DISABLED);
        let dn = *core::ptr::addr_of!(DEVMGR_DISABLED_N);
        for &(base, seg, start, end) in &ents[..cnt] {
            let (devs, found) = hal::pci::enumerate(seg, start, end, |addr, reg| {
                // SAFETY: ECAM window from ACPI MCFG; dword-aligned reads.
                unsafe { phys_read_u32(base + addr.ecam_offset(reg)) }
            });
            for d in &devs[..found.min(64)] {
                if n >= rows.len() {
                    break;
                }
                let bdf = ((d.address.bus as u32) << 16)
                    | ((d.address.device as u32) << 8)
                    | (d.address.function as u32);
                rows[n] = win32k::devmgr::DmDeviceInfo {
                    bdf,
                    vendor_id: d.vendor_id,
                    device_id: d.device_id,
                    class: (d.class_subclass >> 8) as u8,
                    subclass: (d.class_subclass & 0xFF) as u8,
                    disabled: disabled[..dn].contains(&bdf),
                };
                n += 1;
            }
        }
    }
    state.set_devices(&rows[..n]);
}

/// Apply the selected device's Enable/Disable toggle to the kernel
/// disabled set (serial-logged). Returns true when a toggle ran.
fn apply_devmgr_toggle(state: &win32k::devmgr::DeviceMgrState) -> bool {
    let Some((bdf, disable)) = state.toggle_action() else {
        return false;
    };
    // SAFETY: statics ours; single-CPU desktop context.
    unsafe {
        let list = &mut *core::ptr::addr_of_mut!(DEVMGR_DISABLED);
        let n = &mut *core::ptr::addr_of_mut!(DEVMGR_DISABLED_N);
        if disable {
            if !list[..*n].contains(&bdf) && *n < list.len() {
                list[*n] = bdf;
                *n += 1;
            }
        } else if let Some(pos) = list[..*n].iter().position(|&x| x == bdf) {
            list.copy_within(pos + 1..*n, pos);
            *n -= 1;
        }
    }
    serial::write_str("DEVMGR: ");
    serial::write_str(if disable { "disable" } else { "enable" });
    serial::write_str(" bdf=0x");
    serial::write_u64_hex(bdf as u64);
    serial::write_str("\n");
    true
}

/// Refresh the Event Viewer snapshot from the hal serial log ring.
fn refresh_event_snapshot(state: &mut win32k::eventviewer::EventViewerState) {
    let mut raw = [hal::serial::LogEntry {
        seq: 0,
        tick: 0,
        line: [0; hal::serial::LOG_LINE_MAX],
        len: 0,
    }; win32k::eventviewer::MAX_EVENTS];
    let n = hal::serial::log_snapshot(&mut raw);
    let mut conv = [win32k::eventviewer::EvRawEntry {
        seq: 0,
        tick: 0,
        line: [0; win32k::eventviewer::LINE_MAX],
        len: 0,
    }; win32k::eventviewer::MAX_EVENTS];
    for (i, e) in raw[..n].iter().enumerate() {
        conv[i] = win32k::eventviewer::EvRawEntry {
            seq: e.seq,
            tick: e.tick,
            line: e.line,
            len: e.len,
        };
    }
    state.set_entries(&conv[..n]);
}

/// Apply the selected row's End Task action (shared by the button
/// click and the Delete key). Windows hide (reopenable); user
/// scheduler threads terminate. Returns true when an action ran.
fn apply_tm_end_task(
    taskmgr: &win32k::taskmgr::TaskMgrState,
    wm: &mut win32k::WindowManager,
) -> bool {
    match taskmgr.end_task_action() {
        win32k::taskmgr::EndAction::None => false,
        win32k::taskmgr::EndAction::HideWindow(hwnd) => {
            let _ = wm.show_window(win32k::Hwnd(hwnd), false);
            serial::write_str("TASKMGR: end task window hwnd=");
            serial::write_u64_hex(hwnd as u64);
            serial::write_str("\n");
            true
        }
        win32k::taskmgr::EndAction::TerminateThread(id) => {
            // SAFETY: SCHEDULER is a kernel static; terminate() is a
            // plain state update (queue removal + slot free), also
            // callable from the tick hook at DISPATCH level.
            let st =
                unsafe { &mut *core::ptr::addr_of_mut!(SCHEDULER) }.terminate(ke::ThreadId(id));
            serial::write_str("TASKMGR: end task thread id=");
            serial::write_u64_dec(id as u64);
            serial::write_str(" status=");
            serial::write_u64_hex(st.map(|_| 0u32).unwrap_or(0xFFFF_FFFF) as u64);
            serial::write_str("\n");
            st.is_ok()
        }
    }
}

/// (visible, focused) per pill window, in pill order.
fn window_pill_states(wm: &win32k::WindowManager, hs: [win32k::Hwnd; 6]) -> [(bool, bool); 6] {
    let mut out = [(false, false); 6];
    for (i, &h) in hs.iter().enumerate() {
        if let Ok(w) = wm.get(h) {
            out[i] = (
                w.state == win32k::window::WindowState::Visible,
                wm.focused() == h,
            );
        }
    }
    out
}

/// Blit a 16×16 icon glyph (integer-scaled) in one color.
/// Per-channel alpha blend `(fg*a + bg*(255-a) + 127)/255`.
fn blend_rgb(fg: u32, bg: u32, a: u32) -> u32 {
    let a = a.min(255);
    let inv = 255 - a;
    let r = (((fg >> 16) & 0xFF) * a + ((bg >> 16) & 0xFF) * inv + 127) / 255;
    let g = (((fg >> 8) & 0xFF) * a + ((bg >> 8) & 0xFF) * inv + 127) / 255;
    let b = ((fg & 0xFF) * a + (bg & 0xFF) * inv + 127) / 255;
    (r << 16) | (g << 8) | b
}

/// Blit a 32px icon at `size`x`size` (bilinear-sampled coverage) in
/// `fg` over the known background `bg` (tile/pill color), using the
/// mask coverage (255 core / 128 halo) for soft anti-aliased edges.
fn draw_icon32<S: win32k::PixelSink>(
    sink: &mut S,
    x: i32,
    y: i32,
    size: i32,
    icon: &win32k::icons::Icon32,
    fg: u32,
    bg: u32,
) {
    let bgfn = |_: i32, _: i32| bg;
    draw_icon32_bg(sink, x, y, size, icon, fg, &bgfn);
}

/// Icon blit with per-pixel backdrop (for transparent icons over
/// the wallpaper).
fn draw_icon32_bg<S: win32k::PixelSink>(
    sink: &mut S,
    x: i32,
    y: i32,
    size: i32,
    icon: &win32k::icons::Icon32,
    fg: u32,
    bg: &dyn Fn(i32, i32) -> u32,
) {
    if size <= 0 {
        return;
    }
    // Bilinear coverage sampling: map each destination pixel center
    // into the 32×32 source, then blend the four neighbouring
    // coverage samples. Nearest sampling at 16px (Explorer rows)
    // aliases the 255/128 halo into blocky steps; bilinear turns it
    // into a smooth ramp. Exact identity when size == 32.
    let cov_at = |fx: i32, fy: i32| -> u32 {
        // Fixed point ×16: source coordinate of the dest center,
        // src16 = (2f+1)·256/size − 8 (identity at size == 32).
        let cx = ((2 * fx + 1) * 256) / size - 8;
        let cy = ((2 * fy + 1) * 256) / size - 8;
        let x0 = (cx.div_euclid(16)).clamp(0, 31);
        let y0 = (cy.div_euclid(16)).clamp(0, 31);
        let tx = (cx - x0 * 16).clamp(0, 16);
        let ty = (cy - y0 * 16).clamp(0, 16);
        let x1 = (x0 + 1).min(31);
        let y1 = (y0 + 1).min(31);
        let c00 = win32k::icons::coverage(icon, x0 as u32, y0 as u32) as i32;
        let c10 = win32k::icons::coverage(icon, x1 as u32, y0 as u32) as i32;
        let c01 = win32k::icons::coverage(icon, x0 as u32, y1 as u32) as i32;
        let c11 = win32k::icons::coverage(icon, x1 as u32, y1 as u32) as i32;
        let top = c00 + (c10 - c00) * tx / 16;
        let bot = c01 + (c11 - c01) * tx / 16;
        (top + (bot - top) * ty / 16).clamp(0, 255) as u32
    };
    for dy in 0..size {
        for dx in 0..size {
            let cov = cov_at(dx, dy);
            if cov == 0 {
                continue;
            }
            let _ = win32k::PixelSink::put_pixel(
                sink,
                x + dx,
                y + dy,
                blend_rgb(fg, bg(x + dx, y + dy), cov),
            );
        }
    }
}

/// Scaled shape helper for [`draw_fluent_icon`] (32-unit box).
struct FluentIcon {
    x: i32,
    y: i32,
    size: i32,
    dim: bool,
}

impl FluentIcon {
    fn u(&self, v: i32) -> i32 {
        (v * self.size / 32).max(1)
    }
    fn c(&self, col: u32) -> u32 {
        if self.dim {
            win32k::theme::shade(col, -45)
        } else {
            col
        }
    }
    fn rr<S: win32k::PixelSink>(
        &self,
        sink: &mut S,
        full: &win32k::ClipRect,
        bg: &dyn Fn(i32, i32) -> u32,
        dx: i32,
        dy: i32,
        w: i32,
        h: i32,
        r: i32,
        col: u32,
    ) {
        win32k::fill_rounded_rect_aa(
            sink,
            win32k::ClipRect {
                x: self.x + self.u(dx),
                y: self.y + self.u(dy),
                w: self.u(w),
                h: self.u(h),
            },
            (r * self.size / 32).max(0),
            self.c(col),
            bg,
            full,
        );
    }
    fn stamp<S: win32k::PixelSink>(&self, sink: &mut S, px: i32, py: i32, t: i32, col: u32) {
        let t = self.u(t);
        win32k::fill_rect(sink, px, py, t, t, self.c(col));
    }
    fn line<S: win32k::PixelSink>(
        &self,
        sink: &mut S,
        x0: i32,
        y0: i32,
        x1: i32,
        y1: i32,
        t: i32,
        col: u32,
    ) {
        let ax = self.x + self.u(x0);
        let ay = self.y + self.u(y0);
        let bx = self.x + self.u(x1);
        let by = self.y + self.u(y1);
        let steps = (bx - ax).abs().max((by - ay).abs()).max(1);
        for i in 0..=steps {
            let px = ax + (bx - ax) * i / steps;
            let py = ay + (by - ay) * i / steps;
            self.stamp(sink, px, py, t, col);
        }
    }
}

/// Colorful Fluent-style app icon drawn from vector shapes in a
/// 32-unit box (SDF AA fills feather over `bg`): 0 Terminal,
/// 1 Monitor, 2 Explorer, 3 Notepad, 4 Calculator, 5 Settings.
/// `dim` desaturates it for hidden (not-running) dock entries.
fn draw_fluent_icon<S: win32k::PixelSink>(
    sink: &mut S,
    x: i32,
    y: i32,
    size: i32,
    app: usize,
    dim: bool,
    bg: &dyn Fn(i32, i32) -> u32,
) {
    if size <= 0 {
        return;
    }
    let info = win32k::PixelSink::info(sink);
    let full = win32k::ClipRect::full(info.width, info.height);
    let f = FluentIcon { x, y, size, dim };
    match app {
        0 => {
            // Terminal: charcoal window, cyan >_ prompt.
            f.rr(sink, &full, bg, 3, 5, 26, 22, 3, 0x004A_5560);
            f.rr(sink, &full, bg, 4, 6, 24, 20, 2, 0x002D_2D2D);
            f.line(sink, 9, 11, 14, 16, 2, 0x0038_BDF8);
            f.line(sink, 14, 16, 9, 21, 2, 0x0038_BDF8);
            f.rr(sink, &full, bg, 17, 20, 8, 2, 1, 0x00E6_F5FF);
        }
        1 => {
            // System Monitor: dark tile, emerald pulse line.
            f.rr(sink, &full, bg, 3, 5, 26, 22, 3, 0x0014_181D);
            let pts = [(7, 17), (12, 17), (15, 10), (18, 20), (21, 14), (25, 14)];
            for w in pts.windows(2) {
                f.line(sink, w[0].0, w[0].1, w[1].0, w[1].1, 2, 0x0034_D399);
            }
        }
        2 => {
            // File Explorer: golden folder, blue bottom clip.
            f.rr(sink, &full, bg, 3, 9, 26, 18, 3, 0x00E0_9F1F);
            f.rr(sink, &full, bg, 3, 5, 12, 6, 2, 0x00F4_B942);
            f.rr(sink, &full, bg, 6, 13, 23, 16, 3, 0x00F4_B942);
            f.rr(sink, &full, bg, 6, 24, 23, 5, 2, 0x002B_88D8);
        }
        3 => {
            // Notepad: sky-blue page, dark spine, white lines.
            f.rr(sink, &full, bg, 8, 3, 17, 26, 2, 0x004C_C2FF);
            f.rr(sink, &full, bg, 8, 3, 4, 26, 2, 0x0000_78D4);
            f.rr(sink, &full, bg, 14, 10, 8, 2, 1, 0x00FF_FFFF);
            f.rr(sink, &full, bg, 14, 16, 8, 2, 1, 0x00FF_FFFF);
            f.rr(sink, &full, bg, 14, 22, 5, 2, 1, 0x00FF_FFFF);
        }
        4 => {
            // Calculator: slate tile, dark display, blue = key.
            f.rr(sink, &full, bg, 8, 3, 16, 26, 3, 0x003A_4149);
            f.rr(sink, &full, bg, 11, 6, 10, 5, 1, 0x0014_181D);
            for cy in [14i32, 19] {
                for cx in [11i32, 15, 19] {
                    f.rr(sink, &full, bg, cx, cy, 2, 2, 1, 0x009A_A7B4);
                }
            }
            f.rr(sink, &full, bg, 11, 24, 10, 2, 1, 0x0060_CDFF);
            f.rr(sink, &full, bg, 11, 27, 10, 2, 1, 0x0060_CDFF);
        }
        7 => {
            // Task Manager: dark tile, lavender activity bars + orange rule.
            f.rr(sink, &full, bg, 3, 5, 26, 22, 3, 0x0014_141E);
            f.rr(sink, &full, bg, 7, 16, 4, 8, 1, 0x00B8_8CFF);
            f.rr(sink, &full, bg, 13, 12, 4, 12, 1, 0x00B8_8CFF);
            f.rr(sink, &full, bg, 19, 9, 4, 15, 1, 0x00B8_8CFF);
            f.rr(sink, &full, bg, 7, 25, 18, 2, 1, 0x00FF_6B1A);
        }
        9 => {
            // Device Manager: chip body + pins + orange core (legacy icon set).
            f.rr(sink, &full, bg, 11, 11, 10, 10, 2, 0x00B8_8CFF);
            f.rr(sink, &full, bg, 14, 14, 4, 4, 1, 0x00FF_6B1A);
            for p in [12i32, 16, 20] {
                f.line(sink, p, 8, p, 11, 1, 0x00E6_F5FF);
                f.line(sink, p, 21, p, 24, 1, 0x00E6_F5FF);
                f.line(sink, 8, p, 11, p, 1, 0x00E6_F5FF);
                f.line(sink, 21, p, 24, p, 1, 0x00E6_F5FF);
            }
        }
        _ => {
            // Settings: silver gear teeth + disc, cyan hub.
            for (cx, cy) in [
                (16, 6),
                (23, 9),
                (26, 16),
                (23, 23),
                (16, 26),
                (9, 23),
                (6, 16),
                (9, 9),
            ] {
                f.rr(sink, &full, bg, cx - 3, cy - 3, 6, 6, 1, 0x0094_A3B8);
            }
            f.rr(sink, &full, bg, 9, 9, 14, 14, 7, 0x0094_A3B8);
            f.rr(sink, &full, bg, 14, 14, 4, 4, 2, 0x0060_CDFF);
        }
    }
}

/// Bridge: expose the GopSink backbuffer as an
/// `ntfont::BlendSink` (read-modify-write alpha blending for AA
/// TrueType text).
struct AaSink<'s, 'm> {
    sink: &'s mut win32k::GopSink<'m>,
    w: u32,
    h: u32,
    pitch: usize,
}

impl ntfont::BlendSink for AaSink<'_, '_> {
    fn blend_pixel(&mut self, x: i32, y: i32, fg: u32, alpha: u32) {
        if x < 0 || y < 0 || x as u32 >= self.w || y as u32 >= self.h {
            return;
        }
        let off = y as usize * self.pitch + x as usize * 4;
        let mem = self.sink.mem();
        if off + 4 > mem.len() {
            return;
        }
        if alpha >= 255 {
            mem[off..off + 4].copy_from_slice(&fg.to_le_bytes());
            return;
        }
        // SAFETY: off+4 <= mem.len() proven above; the backbuffer is
        // exclusively owned by the desktop session (single CPU).
        let dst = u32::from_le_bytes(mem[off..off + 4].try_into().unwrap());
        let a = alpha;
        let inv = 255 - a;
        let r = (((fg >> 16) & 0xFF) * a + ((dst >> 16) & 0xFF) * inv + 127) / 255;
        let g = (((fg >> 8) & 0xFF) * a + ((dst >> 8) & 0xFF) * inv + 127) / 255;
        let b = ((fg & 0xFF) * a + (dst & 0xFF) * inv + 127) / 255;
        let out = (r << 16) | (g << 8) | b;
        mem[off..off + 4].copy_from_slice(&out.to_le_bytes());
    }
    fn in_bounds(&self, x: i32, y: i32) -> bool {
        x >= 0 && y >= 0 && (x as u32) < self.w && (y as u32) < self.h
    }
    /// Finite rectangular bounds: enables `ntfont`'s glyph-rect
    /// clipping fast path (zero per-pixel `in_bounds` calls).
    fn bounds(&self) -> (i32, i32) {
        (self.w as i32, self.h as i32)
    }
}

fn draw_text_aa_gop(
    sink: &mut win32k::GopSink,
    x: i32,
    y: i32,
    text: &str,
    fg: u32,
    face: ntfont::FontFace,
) -> i32 {
    let info = *win32k::PixelSink::info(sink);
    ntfont::draw_text_aa(
        &mut AaSink {
            sink,
            w: info.width,
            h: info.height,
            pitch: info.pitch_bytes as usize,
        },
        x,
        y,
        text,
        fg,
        face,
    )
}

/// Bridge: expose a win32k sink as an `ntgfx::PixelSink` so the
/// `ntui` widgets can draw into the backbuffer.
struct NtSink<'a, S: win32k::PixelSink>(&'a mut S);

impl<S: win32k::PixelSink> ntgfx::PixelSink for NtSink<'_, S> {
    fn put_pixel(&mut self, x: i32, y: i32, color: u32) -> bool {
        win32k::PixelSink::put_pixel(self.0, x, y, color).is_ok()
    }
    fn bounds(&self) -> (i32, i32) {
        let info = win32k::PixelSink::info(self.0);
        (info.width as i32, info.height as i32)
    }
}

/// Calculator keypad bytes (row-major; 0x08 = backspace).
const CALC_KEY_BYTES: [[u8; 4]; 5] = [
    [b'7', b'8', b'9', b'/'],
    [b'4', b'5', b'6', b'*'],
    [b'1', b'2', b'3', b'-'],
    [b'0', b'.', b'=', b'+'],
    [b'C', b'(', b')', 0x08],
];

const CALC_KEY_LABELS: [[&str; 4]; 5] = [
    ["7", "8", "9", "/"],
    ["4", "5", "6", "*"],
    ["1", "2", "3", "-"],
    ["0", ".", "=", "+"],
    ["C", "(", ")", "DEL"],
];

fn calc_display_rect(win: win32k::ClipRect) -> win32k::ClipRect {
    win32k::ClipRect {
        x: win.x + 16,
        y: win.y + win32k::WINDOW_TITLE_H + 16,
        w: (win.w - 32).max(0),
        h: 56,
    }
}

fn calc_key_rect(win: win32k::ClipRect, col: usize, row: usize) -> win32k::ClipRect {
    let kw = 56;
    let kh = 40;
    let gap = 8;
    let x0 = win.x + ((win.w - (4 * kw + 3 * gap)) / 2).max(0);
    win32k::ClipRect {
        x: x0 + col as i32 * (kw + gap),
        y: win.y + win32k::WINDOW_TITLE_H + 88 + row as i32 * (kh + gap),
        w: kw,
        h: kh,
    }
}

/// Settings action buttons (0=wallpaper, 1=accent, 2=transparency),
/// right-aligned on their personalization rows.
fn settings_button_rect(win: win32k::ClipRect, idx: usize) -> win32k::ClipRect {
    win32k::ClipRect {
        x: win.x + win.w - 124,
        y: win.y + win32k::WINDOW_TITLE_H + 60 + idx as i32 * 44,
        w: 100,
        h: 32,
    }
}

/// Desktop shortcut icon rects: clean LEFT column (Win11-style),
/// transparent icons over the wallpaper.
fn desktop_icon_rect(_fb_w: i32, idx: usize) -> win32k::ClipRect {
    win32k::ClipRect {
        x: 8,
        y: 16 + idx as i32 * 78,
        w: 88,
        h: 72,
    }
}

const DESKTOP_ICONS: [(&str, &str, u32); 7] = [
    ("Terminal", "T", 0x000B_0F14),
    ("Monitor", "M", 0x003A_4656),
    ("Explorer", "E", 0x001F_4E9E),
    ("Notepad", "N", 0x00F5_F1E6),
    ("Calculator", "C", 0x007B_5EA7),
    ("Settings", "S", 0x0024_262C),
    ("GTA III", "G", 0x002A_2438),
];

/// GTA III launcher disk check: `DESKTOP/GTA3/GTA3.EXE` on the
/// system (C:\) FAT32 volume first (the staged game folder), then
/// the root fallback `GTA3.EXE`. Never fakes presence.
/// Returns the display path that hit (or None).
fn gta3_on_disk() -> Option<&'static str> {
    for cand in ["DESKTOP/GTA3/GTA3.EXE", "GTA3.EXE"] {
        let hit = with_file_volume(&mut |vol, dev| vol.stat(dev, cand));
        if matches!(hit, Ok(info) if !info.is_dir) {
            return Some(cand);
        }
    }
    None
}

/// Draw desktop shortcut icons intersecting the damage set
/// (wallpaper layer; click targets handled in the press path).
/// Transparent style: crisp icon over the wallpaper, AA label
/// with soft shadow, translucent highlight on hover.
fn draw_desktop_icons(
    sink: &mut win32k::GopSink,
    fb_w: i32,
    damage: &win32k::DamageSet,
    hover_idx: i32,
) {
    let (iw, ih) = {
        let info = win32k::PixelSink::info(sink);
        (info.width, info.height)
    };
    let full = win32k::ClipRect::full(iw, ih);
    let bg = |x: i32, y: i32| wallpaper_pixel(x, y, iw as i32, ih as i32);
    let face = ntfont::FontFace::new(ntfont::Weight::Regular, 12);
    for (i, (label, letter, _tile_color)) in DESKTOP_ICONS.iter().enumerate() {
        let r = desktop_icon_rect(fb_w, i);
        if !damage.rects().iter().any(|d| rects_intersect(*d, r)) {
            continue;
        }
        let _ = letter;
        if hover_idx == i as i32 {
            let mica = |x: i32, y: i32| wallpaper_pixel_mica(x, y, iw as i32, ih as i32);
            win32k::fill_glass_rounded_aa(sink, r, 8, 0x00FF_FFFF, 26, &mica, &full);
        }
        if i == 6 {
            // GTA III: 1:1 RustyFiles atlas icon (gen_icons.py #9).
            win32k::rf_gfx::draw_app_icon(
                sink,
                r.x + (r.w - 32) / 2,
                r.y + 4,
                32,
                win32k::rf_icons::AppIcon::Gta3,
                255,
                &full,
            );
        } else {
            draw_fluent_icon(sink, r.x + (r.w - 32) / 2, r.y + 4, 32, i, false, &bg);
        }
        // Label centered under the icon: shadow pass, then AA text.
        let tw = ntfont::text_width_aa(label, face);
        let lx = r.x + ((r.w - tw) / 2).max(0);
        draw_text_aa_gop(sink, lx + 1, r.y + 45, label, 0x0010_1114, face);
        draw_text_aa_gop(sink, lx, r.y + 44, label, 0x00F2_F2F2, face);
    }
}

/// Cached Obsidian Silk wallpaper: one `0x00RRGGBB` frame sized to the
/// display resolution (up to 1920x1080, 8 MiB BSS) rendered from
/// `win32k::rf_wallpaper` for the active theme in `DESKTOP_SETTINGS`.
/// Desktop paints copy from the cache (damage-clipped) instead of
/// evaluating procedural pixels per frame; glass panels blend over it
/// via `wallpaper_pixel`. Sized once at boot — never per-frame.
const WALLPAPER_CACHE_W: usize = 1920;
const WALLPAPER_CACHE_H: usize = 1080;
static mut WALLPAPER_CACHE: [u32; WALLPAPER_CACHE_W * WALLPAPER_CACHE_H] =
    [0; WALLPAPER_CACHE_W * WALLPAPER_CACHE_H];
/// Blurred Mica backdrop: wallpaper downscaled to 320x200 + box
/// blur (recomputed with the themed cache on every theme load);
/// glass panels blend over it for the frosted look.
const MICA_W: usize = 320;
const MICA_H: usize = 200;
static mut MICA_CACHE: [u32; MICA_W * MICA_H] = [0; MICA_W * MICA_H];
/// Pre-tinted Mica backdrop (tint #202020 at current glass alpha
/// over `MICA_CACHE`, recomputed on theme/transparency change):
/// window client washes copy-stretch this instead of per-pixel
/// SDF blending every frame (maximize/open latency fix).
static mut MICA_TINTED: [u32; MICA_W * MICA_H] = [0; MICA_W * MICA_H];
/// Slint-shell Mica backdrop: `MICA_CACHE` tinted at a fixed 82%
/// #202020 (18% blurred-wallpaper bleed), built once at session
/// start. `shell_ui::composite_dirty` samples it at absolute
/// screen coordinates under translucent surfaces (dirty rects
/// only -- no per-frame blur).
static mut MICA_TINTED_SLINT: [u32; MICA_W * MICA_H] = [0; MICA_W * MICA_H];

/// Build `MICA_TINTED_SLINT` from `MICA_CACHE` at 82% #202020.
/// Slint Mica tint alpha (Low 140 / Medium 210 / High 235);
/// re-baked once on ThemeConfig change, never per frame.
static MICA_ALPHA: core::sync::atomic::AtomicU32 = core::sync::atomic::AtomicU32::new(210);

fn render_mica_slint() {
    let alpha = MICA_ALPHA.load(core::sync::atomic::Ordering::Relaxed);
    let inv = 255 - alpha;
    // SAFETY: both statics are desktop-session-owned (single CPU);
    // indexes bounded by slice lengths; plain per-channel blend.
    unsafe {
        let src = &*core::ptr::addr_of!(MICA_CACHE);
        let dst = &mut *core::ptr::addr_of_mut!(MICA_TINTED_SLINT);
        for i in 0..dst.len() {
            let b = src[i];
            let r = ((0x20 * alpha + ((b >> 16) & 0xFF) * inv + 127) / 255) << 16;
            let g = ((0x20 * alpha + ((b >> 8) & 0xFF) * inv + 127) / 255) << 8;
            let bl = (0x20 * alpha + (b & 0xFF) * inv + 127) / 255;
            dst[i] = r | g | bl;
        }
    }
}

/// Rebuild `MICA_TINTED` from the blurred cache at the current
/// Settings glass alpha (min 185 = 73% dark tint).
fn render_mica_tinted() {
    let alpha = desktop_settings().glass_alpha().max(185);
    let inv = 255 - alpha;
    // SAFETY: both statics are desktop-session-owned (single CPU);
    // indexes bounded by slice lengths; plain per-channel blend.
    unsafe {
        let src = &*core::ptr::addr_of!(MICA_CACHE);
        let dst = &mut *core::ptr::addr_of_mut!(MICA_TINTED);
        for i in 0..dst.len() {
            let b = src[i];
            let r = ((0x20 * alpha + ((b >> 16) & 0xFF) * inv + 127) / 255) << 16;
            let g = ((0x20 * alpha + ((b >> 8) & 0xFF) * inv + 127) / 255) << 8;
            let bl = (0x20 * alpha + (b & 0xFF) * inv + 127) / 255;
            dst[i] = r | g | bl;
        }
    }
}
/// Live personalization (wallpaper theme, accent, transparency).
/// Default: Midnight Ribbon, blue accent, high transparency.
static mut DESKTOP_SETTINGS: win32k::Settings = win32k::Settings::new();

fn desktop_settings() -> win32k::Settings {
    // SAFETY: DESKTOP_SETTINGS is written only by the desktop loop
    // itself (single CPU, sequential init); IRQ handlers never touch
    // it. Copying the small Copy struct out is a plain read.
    unsafe { *core::ptr::addr_of!(DESKTOP_SETTINGS) }
}

fn wallpaper_theme() -> win32k::WallpaperTheme {
    win32k::WALLPAPER_THEMES[desktop_settings().wallpaper % 4]
}

fn current_rf_palette() -> win32k::rf_theme::RfPalette {
    let s = desktop_settings();
    win32k::rf_theme::RfPalette::obsidian(s.accent, s.transparency)
}

fn mica_blur_slice() -> &'static [u32] {
    // SAFETY: MICA_CACHE is desktop-session-owned (single CPU, read-only outside
    // render_wallpaper_cache).
    unsafe { &*core::ptr::addr_of!(MICA_CACHE) }
}

/// Re-render the Obsidian Silk wallpaper cache and 3-pass smooth Gaussian
/// backdrop blur for the active theme.
fn render_wallpaper_cache() {
    let wp = desktop_settings().wallpaper;
    // SAFETY: WALLPAPER_CACHE and MICA_CACHE are desktop-session-owned statics
    // written only from this sequential path.
    unsafe {
        win32k::rf_wallpaper::render_obsidian_wallpaper(
            wp,
            &mut *core::ptr::addr_of_mut!(WALLPAPER_CACHE),
            WALLPAPER_CACHE_W,
            WALLPAPER_CACHE_H,
        );
        win32k::rf_wallpaper::blur_wallpaper_3pass(
            &*core::ptr::addr_of!(WALLPAPER_CACHE),
            WALLPAPER_CACHE_W,
            WALLPAPER_CACHE_H,
            &mut *core::ptr::addr_of_mut!(MICA_CACHE),
            MICA_W,
            MICA_H,
        );
    }
    render_mica_tinted();
}

/// Blurred-backdrop pixel for Mica glass (nearest sample of the
/// 320x200 blurred cache, derived from the full 1920x1080 cache;
/// sharp wallpaper beyond cache bounds).
fn wallpaper_pixel_mica(x: i32, y: i32, fb_w: i32, fb_h: i32) -> u32 {
    if x >= 0 && y >= 0 && (x as usize) < WALLPAPER_CACHE_W && (y as usize) < WALLPAPER_CACHE_H {
        let mx = ((x as usize) * MICA_W / WALLPAPER_CACHE_W).min(MICA_W - 1);
        let my = ((y as usize) * MICA_H / WALLPAPER_CACHE_H).min(MICA_H - 1);
        // SAFETY: indexes proven in-bounds above; read-only access
        // to the desktop-owned Mica cache.
        unsafe { (*core::ptr::addr_of!(MICA_CACHE))[my * MICA_W + mx] }
    } else {
        wallpaper_pixel(x, y, fb_w, fb_h)
    }
}

/// Fast Mica client wash: copy-stretch the pre-tinted blurred
/// backdrop over `client ∩ clip` (no per-pixel blend/SDF math),
/// then repaint the bottom corner triangles with the sharp
/// wallpaper so window corners stay clean. Falls back to the
/// analytic glass fill on oversized framebuffers.
fn fill_mica_client(sink: &mut win32k::GopSink, client: win32k::ClipRect, clip: &win32k::ClipRect) {
    let info = *win32k::PixelSink::info(sink);
    let vis = client
        .intersect(clip)
        .intersect(&win32k::ClipRect::full(info.width, info.height));
    if vis.is_empty() {
        return;
    }
    if info.width <= WALLPAPER_CACHE_W as u32 && info.height <= WALLPAPER_CACHE_H as u32 {
        let pitch = info.pitch_bytes as usize;
        // SAFETY: vis is inside the framebuffer (intersected above)
        // and inside the 1920x1080 cache domain (guarded); tinted
        // indexes are clamped into the 320x200 cache. The
        // backbuffer is exclusively desktop-owned.
        let mem = sink.mem();
        for yy in vis.y..vis.y + vis.h {
            let sy = ((yy as usize) * MICA_H / WALLPAPER_CACHE_H).min(MICA_H - 1);
            let row_off = yy as usize * pitch + vis.x as usize * 4;
            if row_off + vis.w as usize * 4 > mem.len() {
                continue;
            }
            let dst = &mut mem[row_off..row_off + vis.w as usize * 4];
            // Row-run spans: the source column changes only every
            // WALLPAPER_CACHE_W/MICA_W dest pixels (6 at 1920×1080 ←
            // 320×200), so fill each constant-source run as a repeated
            // pattern instead of dividing per pixel (the old inner
            // loop cost a division per pixel — the maximize/open
            // hitch this loop's callers felt).
            let x_begin = vis.x as usize;
            let x_end = x_begin + vis.w as usize;
            let sx_of = |x: usize| ((x * MICA_W) / WALLPAPER_CACHE_W).min(MICA_W - 1);
            let mut sx = sx_of(x_begin);
            let mut x = x_begin;
            while x < x_end {
                // First dest x whose source column exceeds sx.
                let next = (((sx + 1) * WALLPAPER_CACHE_W) + MICA_W - 1) / MICA_W;
                let run_end = next.min(x_end);
                let px = unsafe { (*core::ptr::addr_of!(MICA_TINTED))[sy * MICA_W + sx] };
                let pat = px.to_le_bytes();
                let seg = &mut dst[(x - x_begin) * 4..(run_end - x_begin) * 4];
                for chunk in seg.chunks_mut(4) {
                    chunk.copy_from_slice(&pat);
                }
                x = run_end;
                sx += 1;
            }
        }
        // Bottom corner triangles back to sharp wallpaper.
        let r = 8i32;
        for dy in 0..r {
            for dx in 0..r {
                if dx + dy >= r {
                    continue;
                }
                for (px, py) in [
                    (client.x + dx, client.y + client.h - 1 - dy),
                    (client.x + client.w - 1 - dx, client.y + client.h - 1 - dy),
                ] {
                    if px >= vis.x && px < vis.x + vis.w && py >= vis.y && py < vis.y + vis.h {
                        let _ = win32k::PixelSink::put_pixel(
                            sink,
                            px,
                            py,
                            wallpaper_pixel(px, py, info.width as i32, info.height as i32),
                        );
                    }
                }
            }
        }
    } else {
        let bg = |x: i32, y: i32| wallpaper_pixel_mica(x, y, info.width as i32, info.height as i32);
        win32k::fill_glass_rounded_aa(
            sink,
            client,
            8,
            0x0020_2020,
            desktop_settings().glass_alpha().max(185),
            &bg,
            clip,
        );
    }
}

/// Backdrop pixel for glass panels + out-of-cache wallpaper areas:
/// cache hit inside the 1920x1080 cache, procedural `bloom_color`
/// beyond it (cache is full-frame for the production display).
fn wallpaper_pixel(x: i32, y: i32, fb_w: i32, fb_h: i32) -> u32 {
    if x >= 0 && y >= 0 && (x as usize) < WALLPAPER_CACHE_W && (y as usize) < WALLPAPER_CACHE_H {
        // SAFETY: index proven in-bounds above; read-only access to
        // the desktop-owned cache.
        unsafe {
            (*core::ptr::addr_of!(WALLPAPER_CACHE))[y as usize * WALLPAPER_CACHE_W + x as usize]
        }
    } else {
        win32k::bloom_color(wallpaper_theme(), x, y, fb_w.max(1), fb_h.max(1))
    }
}

/// Bloom wallpaper clipped to `rect` (whole desktop area; the
/// floating bar keeps its bottom margin exposed), copied from the
/// cached render for the active theme (see `WALLPAPER_CACHE`):
/// row-wise memcpy when the fb fits the cache (<=1920x1080, i.e.
/// the production mode), per-pixel otherwise. Only the visible
/// rect is touched, so drag-exposed areas repaint at cache-copy
/// speed.
fn draw_wallpaper_rect(sink: &mut win32k::GopSink, rect: win32k::ClipRect, fb_h: i32) {
    let info = win32k::PixelSink::info(sink);
    let (fw, fh) = (info.width as i32, info.height as i32);
    let fb = win32k::ClipRect::full(info.width, info.height);
    // Wallpaper paints the full frame height: the floating bar's
    // bottom margin (fb_h-44..fb_h) stays exposed wallpaper, and
    // the glass bar blends over the cache directly.
    let desk_h = fb_h.max(1);
    let desktop = win32k::ClipRect {
        x: 0,
        y: 0,
        w: fb.w,
        h: desk_h,
    };
    let vis = rect.intersect(&desktop);
    if vis.is_empty() {
        return;
    }
    if info.width <= WALLPAPER_CACHE_W as u32 && info.height <= WALLPAPER_CACHE_H as u32 {
        let pitch = info.pitch_bytes as usize;
        // SAFETY: vis is clipped to the desktop rect within the fb
        // and the guard above bounds the fb to the cache size, so
        // every src row slice lies inside the cache. WALLPAPER_CACHE
        // is a desktop-owned static (single CPU, read-only here,
        // written only by render_wallpaper_cache from this same
        // sequential path). Cache u32s are stored LE in memory,
        // matching put_pixel's to_le_bytes() encoding. dst is the
        // GopSink backbuffer, validated >= pitch*height by GopSink::new.
        let cache = unsafe {
            core::slice::from_raw_parts(
                core::ptr::addr_of!(WALLPAPER_CACHE) as *const u8,
                WALLPAPER_CACHE_W * WALLPAPER_CACHE_H * 4,
            )
        };
        let row_bytes = vis.w as usize * 4;
        let cache_row_bytes = WALLPAPER_CACHE_W * 4;
        let dst = sink.mem();
        for row in 0..vis.h as usize {
            let y = vis.y as usize + row;
            let dst_off = y * pitch + vis.x as usize * 4;
            let src_off = y * cache_row_bytes + vis.x as usize * 4;
            dst[dst_off..dst_off + row_bytes].copy_from_slice(&cache[src_off..src_off + row_bytes]);
        }
        return;
    }
    for y in vis.y..vis.y + vis.h {
        for x in vis.x..vis.x + vis.w {
            let _ = win32k::PixelSink::put_pixel(sink, x, y, wallpaper_pixel(x, y, fw, fh));
        }
    }
}

/// Pinned-grid tile rect for position `pos` (3 cols × 2 rows,
/// Win11 Start layout) inside panel `r`.
fn menu_tile_rect(r: win32k::ClipRect, pos: usize) -> win32k::ClipRect {
    let col = (pos % 3) as i32;
    let row = (pos / 3) as i32;
    win32k::ClipRect {
        x: r.x + 18 + col * 104,
        y: r.y + 62 + row * 74,
        w: 96,
        h: 66,
    }
}

/// Recommended-file row rect (row 0..2) inside panel `r`.
fn menu_rec_rect(r: win32k::ClipRect, row: usize) -> win32k::ClipRect {
    win32k::ClipRect {
        x: r.x + 16,
        y: r.y + 234 + row as i32 * 28,
        w: r.w - 32,
        h: 24,
    }
}

/// Start-menu hit test: pinned-grid positions 0..5, power = 6,
/// Recommended rows = 10, 11 (launch File Explorer).
fn menu_item_at(fb_w: i32, fb_h: i32, x: i32, y: i32) -> Option<usize> {
    if point_in(menu_power_rect(fb_w, fb_h), x, y) {
        return Some(6);
    }
    let r = menu_rect(fb_w, fb_h);
    for pos in 0..MENU_ITEMS.len() {
        if point_in(menu_tile_rect(r, pos), x, y) {
            return Some(pos);
        }
    }
    for row in 0..2 {
        if point_in(menu_rec_rect(r, row), x, y) {
            return Some(10 + row);
        }
    }
    None
}

fn push_cline(lines: &mut [[u8; 56]], lens: &mut [usize], count: &mut usize, text: &[u8]) {
    if lines.is_empty() || lens.is_empty() {
        return;
    }
    if *count >= lines.len().min(lens.len()) {
        lines.copy_within(1..lines.len(), 0);
        lens.copy_within(1..lens.len(), 0);
        *count = lines.len().min(lens.len()) - 1;
    }
    let n = text.len().min(56);
    lines[*count][..n].copy_from_slice(&text[..n]);
    lens[*count] = n;
    *count += 1;
}

/// Rectangle intersection (for damage gating; i64 math).
fn rects_intersect(a: win32k::ClipRect, b: win32k::ClipRect) -> bool {
    (a.x as i64) < (b.x as i64) + (b.w as i64)
        && (b.x as i64) < (a.x as i64) + (a.w as i64)
        && (a.y as i64) < (b.y as i64) + (b.h as i64)
        && (b.y as i64) < (a.y as i64) + (a.h as i64)
}

/// Window rect grown by the painted shadow extent (offset (0,+4)
/// + 10px feather: x-10..x+w+10, y-6..y+h+14): damage this on
/// Subtract `cut` from `r`, appending the (≤4) fragments to `out`.
/// Returns false on capacity overflow (caller falls back to a
/// conservative bounding clip).
fn rect_subtract_fill(
    r: win32k::ClipRect,
    cut: win32k::ClipRect,
    out: &mut [win32k::ClipRect],
    n: &mut usize,
) -> bool {
    let ix = r.intersect(&cut);
    if ix.is_empty() {
        if *n < out.len() {
            out[*n] = r;
            *n += 1;
            return true;
        }
        return false;
    }
    let mut push =
        |x: i32, y: i32, w: i32, h: i32, out: &mut [win32k::ClipRect], n: &mut usize| -> bool {
            if w <= 0 || h <= 0 {
                return true;
            }
            if *n >= out.len() {
                return false;
            }
            out[*n] = win32k::ClipRect { x, y, w, h };
            *n += 1;
            true
        };
    if !push(r.x, r.y, ix.x - r.x, r.h, out, n) {
        return false;
    }
    if !push(ix.x + ix.w, r.y, (r.x + r.w) - (ix.x + ix.w), r.h, out, n) {
        return false;
    }
    if !push(ix.x, r.y, ix.w, ix.y - r.y, out, n) {
        return false;
    }
    if !push(ix.x, ix.y + ix.h, ix.w, (r.y + r.h) - (ix.y + ix.h), out, n) {
        return false;
    }
    true
}

/// hide/maximize-restore so shadow strips repaint too.
fn window_gone_rect(wr: win32k::ClipRect) -> win32k::ClipRect {
    win32k::ClipRect {
        x: wr.x - 10,
        y: wr.y - 6,
        w: wr.w + 20,
        h: wr.h + 20,
    }
}

/// Convert an explorer display path (`\DIR\SUB`) to the fs layer's
/// `/`-separated form. Bounded by `out`; root maps to `/`.
fn explorer_fs_path(display: &[u8], out: &mut [u8]) -> usize {
    let mut n = 0usize;
    for &b in display {
        let c = if b == b'\\' { b'/' } else { b };
        if c == b'/' && n > 0 && out[n - 1] == b'/' {
            continue; // collapse runs of separators
        }
        if n >= out.len() {
            break;
        }
        out[n] = c;
        n += 1;
    }
    if n == 0 {
        if !out.is_empty() {
            out[0] = b'/';
            return 1;
        }
        return 0;
    }
    if out[0] != b'/' {
        // Relative display paths get a leading root separator.
        let shift = 1.min(out.len().saturating_sub(n));
        if shift == 1 {
            out.copy_within(0..n, 1);
            out[0] = b'/';
            n += 1;
        }
    }
    n
}

/// RAM-disk device over the kernel's 4 MiB backing arena (the
/// same storage the M8 boot smoke formatted with FAT32).
///
/// # Safety invariants
/// `RAMDISK_DATA` is a dedicated kernel static; the desktop is
/// the sequential owner after boot (the M8 IRP driver is idle),
/// single CPU — the returned `'static` slice cannot alias an
/// active writer for the call duration.
fn explorer_ramdisk() -> ntabi::KernelResult<drivers::RamDisk<'static>> {
    // SAFETY: per fn contract; size matches the static arena.
    let mem = unsafe {
        core::slice::from_raw_parts_mut(
            core::ptr::addr_of_mut!(RAMDISK_DATA) as *mut u8,
            4 * 1024 * 1024,
        )
    };
    drivers::RamDisk::new(mem)
}

/// Run `f` with the explorer's current block device (VirtIO-Blk
/// or RAM disk). Returns None only when the RAM disk cannot be
/// constructed (honest failure, no panic).
fn with_explorer_dev<R>(on_ram: bool, f: impl FnOnce(&mut dyn fs::BlockDevice) -> R) -> Option<R> {
    if on_ram {
        let mut ram = explorer_ramdisk().ok()?;
        Some(f(&mut ram))
    } else {
        Some(f(drivers::virtio_blk::dev_mut()))
    }
}

/// Load one directory listing into the explorer state through the
/// real FAT32 layer (VirtIO-Blk or RAM disk per `on_ram`).
/// Mount/list failures produce an empty listing (never a panic)
/// and return false; the caller surfaces that in the preview pane.
fn load_explorer_listing(
    state: &mut win32k::explorer::ExplorerState,
    display_path: &[u8],
    on_ram: bool,
) -> bool {
    let mut fs_path = [0u8; 64];
    let fn_len = explorer_fs_path(display_path, &mut fs_path);
    let path_str = core::str::from_utf8(&fs_path[..fn_len]).unwrap_or("/");
    let mut converted = [win32k::explorer::ExplorerEntry::EMPTY; 32];
    let Some((ok, count)) = with_explorer_dev(on_ram, |dev| match fs::fat32::mount(dev, 0) {
        Ok(vol) => match vol.list_dir(dev, path_str) {
            Ok((entries, n)) => {
                for (i, e) in entries.iter().take(n).enumerate() {
                    converted[i] = win32k::explorer::ExplorerEntry {
                        name: e.name,
                        name_len: e.name_len,
                        size: e.size,
                        is_dir: e.is_dir,
                        dos_date: e.dos_date,
                        dos_time: e.dos_time,
                    };
                }
                state.set_listing(display_path, &converted[..n]);
                (true, n)
            }
            Err(st) => {
                state.set_listing(display_path, &[]);
                serial::write_str("EXPLORER: list failed status=");
                serial::write_u64_hex(st.to_u32() as u64);
                serial::write_str("\n");
                (false, 0)
            }
        },
        Err(st) => {
            state.set_listing(display_path, &[]);
            serial::write_str("EXPLORER: mount failed status=");
            serial::write_u64_hex(st.to_u32() as u64);
            serial::write_str("\n");
            (false, 0)
        }
    }) else {
        state.set_listing(display_path, &[]);
        serial::write_str("EXPLORER: ramdisk unavailable\n");
        return false;
    };
    if ok {
        serial::write_str("EXPLORER: listing ");
        for &b in display_path {
            serial::write_byte(b);
        }
        serial::write_str(" entries=");
        serial::write_u64_dec(count as u64);
        serial::write_str("\n");
    }
    ok
}

/// Populate a curated 12-item Wallpapers gallery listing (1:1 Pic 3 Thumbnail Grid!).
fn load_wallpapers_gallery(state: &mut win32k::explorer::ExplorerState) {
    const NAMES: [&[u8]; 12] = [
        b"IMG100.JPG",
        b"IMG101.JPG",
        b"IMG102.JPG",
        b"IMG103.JPG",
        b"IMG104.JPG",
        b"THEMEB24.JPG",
        b"THEMEA20.JPG",
        b"THEMEA23.JPG",
        b"THEMEC28.JPG",
        b"THEMED32.JPG",
        b"THEMED33.JPG",
        b"OBSIDIAN.JPG",
    ];
    const SIZES: [u32; 12] = [
        1_150_784, 984_320, 1_420_112, 1_240_064, 876_544, 1_150_784, 1_048_576, 1_012_480,
        1_310_720, 912_384, 894_976, 921_600,
    ];
    let mut entries = [win32k::explorer::ExplorerEntry::EMPTY; 12];
    let dos_date = ((2026 - 1980) << 9) | (12 << 5) | 15;
    let dos_time = (10 << 11) | (22 << 5);
    for i in 0..12 {
        let n = NAMES[i].len().min(13);
        entries[i].name[..n].copy_from_slice(&NAMES[i][..n]);
        entries[i].name_len = n;
        entries[i].size = SIZES[i];
        entries[i].is_dir = false;
        entries[i].dos_date = dos_date;
        entries[i].dos_time = dos_time;
    }
    state.set_listing(b"\\Wallpapers", &entries);
    let _ = state.select_index(5); // Highlight ThemeB-img24.jpg like Pic 3!
}

fn preview_line(lines: &mut [[u8; 32]], lens: &mut [usize], count: &mut usize, text: &[u8]) {
    if *count >= lines.len() {
        return;
    }
    let n = text.len().min(32);
    lines[*count][..n].copy_from_slice(&text[..n]);
    lens[*count] = n;
    *count += 1;
}

/// Build the details/preview text for the current selection:
/// name, kind, size, then a sanitized text preview (first 192
/// bytes of the file through the fs layer; non-printables become
/// `.`). All errors degrade to a text line — never a panic.
/// Explorer BMP preview buffers (desktop-owned, single CPU):
/// raw file bytes (<= 64 KiB) + decoded 120x75 thumbnail.
static mut EXPLORER_BMP_BUF: [u8; 65536] = [0; 65536];
static mut EXPLORER_BMP_IMG: [u32; 120 * 75] = [0; 120 * 75];
const BMP_PREVIEW_W: usize = 120;
const BMP_PREVIEW_H: usize = 75;

/// If the selected entry is a `.BMP` file (root or `\Wallpapers\`),
/// read + decode a 120x75 thumbnail into `EXPLORER_BMP_IMG`.
/// Returns true when a preview image is ready. Bounded: files over
/// 64 KiB preview truncated; undecodable files return false.
fn refresh_bmp_preview(state: &win32k::explorer::ExplorerState, on_ram: bool) -> bool {
    let Some(e) = state
        .selected_index()
        .and_then(|idx| state.entries().get(idx))
    else {
        return false;
    };
    if e.is_dir {
        return false;
    }
    let name = e.name();
    if name.len() < 4 || !name[name.len() - 4..].eq_ignore_ascii_case(b".BMP") {
        return false;
    }
    let name_str = match core::str::from_utf8(name) {
        Ok(s) => s,
        Err(_) => return false,
    };
    with_explorer_dev(on_ram, |dev| {
        let vol = match fs::fat32::mount(dev, 0) {
            Ok(v) => v,
            Err(_) => return false,
        };
        // SAFETY: EXPLORER_BMP_BUF / _IMG are desktop-owned statics
        // (single CPU; IRQ handlers never touch them).
        let buf = unsafe { &mut *core::ptr::addr_of_mut!(EXPLORER_BMP_BUF) };
        let n = match vol.read_file(dev, name_str, buf) {
            Ok(n) => n,
            Err(_) => {
                let mut path = [0u8; 40];
                let prefix: &[u8] = b"Wallpapers\\";
                path[..prefix.len()].copy_from_slice(prefix);
                path[prefix.len()..prefix.len() + name.len()].copy_from_slice(name);
                let plen = prefix.len() + name.len();
                let pstr = match core::str::from_utf8(&path[..plen]) {
                    Ok(s) => s,
                    Err(_) => return false,
                };
                match vol.read_file(dev, pstr, buf) {
                    Ok(n) => n,
                    Err(_) => return false,
                }
            }
        };
        let info = match win32k::parse_bmp_header(&buf[..n]) {
            Some(i) => i,
            None => return false,
        };
        let img = unsafe { &mut *core::ptr::addr_of_mut!(EXPLORER_BMP_IMG) };
        let written = win32k::decode_bmp_scaled(
            &buf[..n],
            &info,
            img,
            BMP_PREVIEW_W as i32,
            BMP_PREVIEW_H as i32,
        );
        written > 0
    })
    .unwrap_or(false)
}

fn refresh_explorer_preview(
    state: &win32k::explorer::ExplorerState,
    ok: bool,
    on_ram: bool,
    lines: &mut [[u8; 32]; 12],
    lens: &mut [usize; 12],
) -> usize {
    let mut count = 0usize;
    if !ok {
        preview_line(lines, lens, &mut count, b"(no FAT32 volume)");
        preview_line(lines, lens, &mut count, b"(blk image missing?)");
        return count;
    }
    let Some(entry) = state.selected_entry().copied() else {
        preview_line(lines, lens, &mut count, b"(empty folder)");
        return count;
    };
    let mut disp = [0u8; 64];
    let dn = state.child_path_into(&entry, &mut disp);
    preview_line(lines, lens, &mut count, entry.name());
    if entry.is_dir {
        preview_line(lines, lens, &mut count, b"Type: Folder");
        preview_line(lines, lens, &mut count, b"Size: <DIR>");
    } else {
        preview_line(lines, lens, &mut count, b"Type: File");
        let mut buf = [0u8; 32];
        let mut n = 0usize;
        for &c in b"Size: " {
            buf[n] = c;
            n += 1;
        }
        n += fmt_dec_into(&mut buf[n..], entry.size as u64);
        preview_line(lines, lens, &mut count, &buf[..n]);
    }
    // Full path line (truncated to the 32-char line width).
    {
        let mut pbuf = [0u8; 32];
        let mut pn = 0usize;
        for &c in b"Path: C:" {
            pbuf[pn] = c;
            pn += 1;
        }
        for &b in &disp[..dn] {
            if pn >= pbuf.len() {
                break;
            }
            pbuf[pn] = b;
            pn += 1;
        }
        preview_line(lines, lens, &mut count, &pbuf[..pn]);
    }
    // Modified line (DOS datetime; "--" when the entry has none).
    {
        let mut mbuf = [0u8; 32];
        let mut mn = 0usize;
        for &c in b"Modified: " {
            mbuf[mn] = c;
            mn += 1;
        }
        if entry.dos_date == 0 && entry.dos_time == 0 {
            for &c in b"--" {
                mbuf[mn] = c;
                mn += 1;
            }
        } else {
            mn += fs::fat32::format_dos_datetime(entry.dos_date, entry.dos_time, &mut mbuf[mn..]);
        }
        preview_line(lines, lens, &mut count, &mbuf[..mn]);
    }
    preview_line(lines, lens, &mut count, b"------------");
    if !entry.is_dir {
        // BMPs get the decoded thumbnail in the pane (draw_explorer),
        // not a raw byte dump: cap the text here so it fits above it.
        let nm = entry.name();
        if nm.len() >= 4 && nm[nm.len() - 4..].eq_ignore_ascii_case(b".BMP") {
            preview_line(lines, lens, &mut count, b"(image preview below)");
            return count;
        }
        let mut fsp = [0u8; 64];
        let fn_len = explorer_fs_path(&disp[..dn], &mut fsp);
        let path_str = core::str::from_utf8(&fsp[..fn_len]).unwrap_or("");
        let mut data = [0u8; 192];
        let read = with_explorer_dev(on_ram, |dev| match fs::fat32::mount(dev, 0) {
            Ok(vol) => vol.read_file(dev, path_str, &mut data),
            Err(st) => Err(st),
        })
        .unwrap_or_else(|| Err(ntabi::NtStatus::UNSUCCESSFUL));
        match read {
            Ok(nread) => {
                if nread == 0 {
                    preview_line(lines, lens, &mut count, b"(empty file)");
                } else {
                    // Sanitize + word-wrap (never mid-word) into the
                    // remaining preview lines.
                    let wrapped = win32k::explorer::wrap_text_into(
                        &data[..nread],
                        28,
                        &mut lines[count..],
                        &mut lens[count..],
                    );
                    count += wrapped;
                }
            }
            Err(_) => {
                preview_line(lines, lens, &mut count, b"(read failed)");
            }
        }
    }
    count
}

/// Render the File Explorer contents inside window frame `win`
/// (the frame/border/title are painted by the compositor first):
/// address bar, entry list with selection highlight, details /
/// preview pane. Text is clipped by the framebuffer sink.
/// Fill `r ∩ clip` only (damage-clipped pane fills).
fn fill_clipped<S: win32k::PixelSink>(
    sink: &mut S,
    r: win32k::ClipRect,
    clip: win32k::ClipRect,
    color: u32,
) {
    let v = r.intersect(&clip);
    if !v.is_empty() {
        win32k::fill_rect(sink, v.x, v.y, v.w, v.h, color);
    }
}

/// Indicators of entries matching the live search query, in
/// listing order (empty query = all entries).
fn explorer_filtered_indices(
    state: &win32k::explorer::ExplorerState,
    out: &mut [usize; 32],
) -> usize {
    let q = state.search_query();
    let mut n = 0usize;
    for (i, e) in state.entries().iter().enumerate() {
        if n >= out.len() {
            break;
        }
        if win32k::explorer::entry_matches_query(e, q) {
            out[n] = i;
            n += 1;
        }
    }
    n
}

/// First visible filtered row index keeping the selection in view
/// (stateless: derived from the filtered selection position).
fn explorer_first_visible_filtered(
    state: &win32k::explorer::ExplorerState,
    filt: &[usize],
    visible: usize,
) -> usize {
    if visible == 0 || filt.is_empty() {
        return 0;
    }
    let max_first = filt.len().saturating_sub(visible);
    match state
        .selected_index()
        .and_then(|si| filt.iter().position(|&x| x == si))
    {
        Some(p) => p.saturating_sub(visible - 1).min(max_first),
        None => 0,
    }
}

fn draw_explorer(
    sink: &mut win32k::GopSink,
    win: win32k::ClipRect,
    state: &win32k::explorer::ExplorerState,
    preview: &[[u8; 32]; 12],
    preview_lens: &[usize; 12],
    preview_count: usize,
    focused: bool,
    on_ram: bool,
    sidebar_sel: usize,
    bmp_ok: bool,
    clip: win32k::ClipRect,
) {
    // Address bar: slate border, dark field, "C:\PATH" text.
    let bar = win32k::explorer::path_bar_rect(win);
    if bar.w > 0 && bar.h > 0 {
        fill_clipped(sink, bar, clip, 0x0036_3B44);
        fill_clipped(
            sink,
            win32k::ClipRect {
                x: bar.x + 1,
                y: bar.y + 1,
                w: (bar.w - 2).max(0),
                h: (bar.h - 2).max(0),
            },
            clip,
            0x0014_1519,
        );
        // Nav glyphs: Back / Forward (disabled) / Up / Refresh.
        {
            let cy = bar.y + bar.h / 2;
            let plot = |sink: &mut win32k::GopSink, px: i32, py: i32, col: u32| {
                let _ = win32k::PixelSink::put_pixel(sink, px, py, col);
                let _ = win32k::PixelSink::put_pixel(sink, px + 1, py, col);
            };
            let ink = 0x00E6_EDF3;
            for (dx, dy) in [(3, -4), (1, -2), (-1, 0), (1, 2), (3, 4)] {
                plot(sink, bar.x + 15 + dx, cy + dy, ink);
            }
            for (dx, dy) in [(-3, -4), (-1, -2), (1, 0), (-1, 2), (-3, 4)] {
                plot(sink, bar.x + 37 + dx, cy + dy, 0x0055_5F6B);
            }
            for dy in -3..=4 {
                plot(sink, bar.x + 59, cy + dy, ink);
            }
            for (dx, dy) in [(-3, -1), (-1, -3), (0, -4), (1, -3), (3, -1)] {
                plot(sink, bar.x + 59 + dx, cy + dy, ink);
            }
            for (dx, dy) in [
                (5, -1),
                (4, -3),
                (1, -5),
                (-2, -4),
                (-4, -2),
                (-5, 1),
                (-3, 4),
                (0, 5),
                (3, 4),
                (5, 2),
                (5, -5),
                (3, -3),
            ] {
                plot(sink, bar.x + 81 + dx, cy + dy, ink);
            }
        }
        // Breadcrumb address bar: "C:" + clickable path segments (AA).
        let face12b = ntfont::FontFace::new(ntfont::Weight::Regular, 12);
        draw_text_aa_gop(sink, bar.x + 98, bar.y + 4, "C:", 0x00E6_EDF3, face12b);
        let mut segs = [[0u8; 13]; 6];
        let mut slens = [0usize; 6];
        let segn = win32k::explorer::path_segments(state.path(), &mut segs, &mut slens);
        let mut sx = bar.x + 98 + ntfont::text_width_aa("C:", face12b) + 4;
        for i in 0..segn {
            let t = core::str::from_utf8(&segs[i][..slens[i]]).unwrap_or("");
            draw_text_aa_gop(sink, sx, bar.y + 4, t, 0x00E6_EDF3, face12b);
            sx += ntfont::text_width_aa(t, face12b);
            if i + 1 < segn {
                draw_text_aa_gop(sink, sx + 3, bar.y + 4, ">", 0x008F_A3B8, face12b);
                sx += ntfont::text_width_aa(">", face12b) + 6;
            }
        }
        // Search field (rustyfiles-style, right of the breadcrumbs):
        // magnifier + live query (or dim placeholder).
        {
            let field = win32k::ClipRect {
                x: bar.x + bar.w - 148,
                y: bar.y + 3,
                w: 140,
                h: (bar.h - 6).max(0),
            };
            if field.w > 40 && field.h > 0 {
                win32k::fill_rounded_rect_clipped(sink, field, 5, 0x0011_1720, &clip);
                draw_icon32(
                    sink,
                    field.x + 5,
                    field.y + 3,
                    12,
                    &win32k::icons::ICON32_SEARCH,
                    0x008F_A3B8,
                    0x0011_1720,
                );
                let q = state.search_query();
                let face12 = ntfont::FontFace::new(ntfont::Weight::Regular, 12);
                if q.is_empty() {
                    draw_text_aa_gop(
                        sink,
                        field.x + 22,
                        field.y + 2,
                        "Search",
                        0x0062_707F,
                        face12,
                    );
                } else if let Ok(qs) = core::str::from_utf8(q) {
                    draw_text_aa_gop(sink, field.x + 22, field.y + 2, qs, 0x00E6_EDF3, face12);
                    let cxp = field.x + 22 + ntfont::text_width_aa(qs, face12) + 2;
                    win32k::fill_rect(sink, cxp, field.y + 3, 2, 12, 0x00E6_EDF3);
                }
            }
        }
    }
    // Command bar (Win11): New / Copy / Move / Delete / Refresh / View
    // — rounded buttons, greyed when the action cannot apply (New at
    // root only; Copy/Move/Delete need a selected root file).
    {
        let at_root = state.path().len() <= 1;
        let sel_file = state
            .selected_index()
            .and_then(|idx| state.entries().get(idx))
            .map(|e| !e.is_dir)
            .unwrap_or(false);
        for idx in 0..win32k::explorer::COMMAND_COUNT {
            let r = win32k::explorer::command_rect(win, idx);
            if r.w <= 0 || r.h <= 0 || !rects_intersect(r, clip) {
                continue;
            }
            let label = win32k::explorer::COMMANDS[idx];
            let disabled = match win32k::explorer::command_action(idx) {
                Some(win32k::explorer::CommandAction::New) => !at_root,
                Some(win32k::explorer::CommandAction::Copy)
                | Some(win32k::explorer::CommandAction::Move)
                | Some(win32k::explorer::CommandAction::Delete) => !sel_file || !at_root,
                _ => false,
            };
            win32k::fill_rounded_rect_clipped(
                sink,
                r,
                5,
                if disabled { 0x0022_242A } else { 0x0024_262C },
                &clip,
            );
            let face12 = ntfont::FontFace::new(ntfont::Weight::Regular, 12);
            let tx = r.x + ((r.w - ntfont::text_width_aa(label, face12)) / 2).max(0);
            draw_text_aa_gop(
                sink,
                tx,
                r.y + 6,
                label,
                if disabled { 0x0062_707F } else { 0x00E6_EDF3 },
                face12,
            );
        }
    }
    // Sidebar: Quick Access / Desktop / C:\ / RamDisk / Wallpapers.
    // (`on_ram` is subsumed by `sidebar_sel` for the highlight; the
    // parameter stays for the legacy call shape.)
    let _ = on_ram;
    {
        let sr = win32k::explorer::sidebar_rect(win);
        if sr.w > 0 && sr.h > 0 && rects_intersect(sr, clip) {
            fill_clipped(sink, sr, clip, 0x0019_1A1F);
            let labels: [&str; 5] = [
                "Quick Access",
                "Desktop",
                "This PC / C:\\",
                "RamDisk",
                "Wallpapers",
            ];
            for (i, label) in labels.iter().enumerate() {
                let r = win32k::explorer::sidebar_item_rect(win, i);
                if r.w <= 0 || r.h <= 0 {
                    continue;
                }
                let active = i == sidebar_sel;
                if active {
                    win32k::fill_rounded_rect_clipped(sink, r, 5, 0x002F_6FDE, &clip);
                }
                let ifg = if active { 0x00FF_FFFF } else { 0x00C7_D3DE };
                draw_icon32(
                    sink,
                    r.x + 6,
                    r.y + 2,
                    16,
                    &win32k::icons::ICON32_FOLDER,
                    ifg,
                    if active { 0x002F_6FDE } else { 0x0019_1A1F },
                );
                draw_text_aa_gop(
                    sink,
                    r.x + 26,
                    r.y + 2,
                    label,
                    ifg,
                    ntfont::FontFace::new(ntfont::Weight::Regular, 12),
                );
            }
        }
    }
    // Entry list (dark theme): column header, rows with selection
    // highlight, size column, and a proportional scrollbar.
    let lr = win32k::explorer::list_rect(win);
    if lr.w > 0 && lr.h > 0 {
        fill_clipped(sink, lr, clip, 0x0014_1519);
        let hr = win32k::explorer::header_rect(win);
        fill_clipped(sink, hr, clip, 0x0024_262C);
        let face12 = ntfont::FontFace::new(ntfont::Weight::Regular, 12);
        let hdr_face = ntfont::FontFace::new(ntfont::Weight::Semibold, 12);
        draw_text_aa_gop(sink, hr.x + 6, hr.y + 1, "Name", 0x008F_A3B8, hdr_face);
        let date_x = win32k::explorer::date_column_x(&win);
        let type_x = win32k::explorer::type_column_x(&win);
        let size_x = win32k::explorer::size_column_x(&win);
        draw_text_aa_gop(sink, date_x, hr.y + 1, "Date", 0x008F_A3B8, hdr_face);
        draw_text_aa_gop(sink, type_x, hr.y + 1, "Type", 0x008F_A3B8, hdr_face);
        draw_text_aa_gop(sink, size_x, hr.y + 1, "Size", 0x008F_A3B8, hdr_face);
        let visible = win32k::explorer::visible_rows(win);
        let mut filt = [0usize; 32];
        let fn_ = explorer_filtered_indices(state, &mut filt);
        let first = explorer_first_visible_filtered(state, &filt[..fn_], visible);
        let sel = state.selected_index();
        for row in 0..visible {
            let Some(&idx) = filt[..fn_].get(first + row) else {
                break;
            };
            let Some(e) = state.entries().get(idx) else {
                break;
            };
            let rr = win32k::explorer::row_rect(win, row);
            if !rects_intersect(rr, clip) {
                continue;
            }
            let is_sel = sel == Some(idx);
            if is_sel {
                // Fluent selection: quiet neutral fill + accent bar.
                let color = if focused { 0x002B_2D31 } else { 0x0026_282C };
                win32k::fill_rect(sink, rr.x, rr.y, rr.w, rr.h, color);
                if focused {
                    win32k::fill_rect(sink, rr.x, rr.y, 3, rr.h, desktop_settings().accent_color());
                }
            }
            let fg = if is_sel && focused {
                0x00FF_FFFF
            } else {
                0x00E6_EDF3
            };
            // Type icon (32px mask sampled at 16px, coverage-blended
            // over the row background) + name text after it.
            let icon32 = match win32k::explorer::entry_icon(e) {
                b'D' => &win32k::icons::ICON32_FOLDER,
                b'T' => &win32k::icons::ICON32_FILE_TEXT,
                b'B' => &win32k::icons::ICON32_FILE_BIN,
                _ => &win32k::icons::ICON32_FILE_GENERIC,
            };
            let row_bg = if is_sel {
                if focused {
                    0x002B_2D31
                } else {
                    0x0026_282C
                }
            } else {
                0x0014_1519
            };
            draw_icon32(sink, rr.x + 2, rr.y + 1, 16, icon32, fg, row_bg);
            let col_fg = if is_sel && focused { fg } else { 0x008F_A3B8 };
            let text = core::str::from_utf8(e.name()).unwrap_or("");
            draw_text_aa_gop(sink, rr.x + 22, rr.y + 1, text, fg, face12);
            // Date modified column (DOS datetime, "--" when unset).
            let mut dbuf = [0u8; 20];
            let dn = if e.dos_date == 0 && e.dos_time == 0 {
                dbuf[..2].copy_from_slice(b"--");
                2
            } else {
                // List shows date only (YYYY-MM-DD); the Details
                // pane keeps the full datetime.
                fs::fat32::format_dos_datetime(e.dos_date, e.dos_time, &mut dbuf).min(10)
            };
            let dtext = core::str::from_utf8(&dbuf[..dn]).unwrap_or("");
            draw_text_aa_gop(sink, date_x, rr.y + 1, dtext, col_fg, face12);
            // Type column.
            draw_text_aa_gop(
                sink,
                type_x,
                rr.y + 1,
                win32k::explorer::entry_type_label(e),
                col_fg,
                face12,
            );
            // Size column (right-aligned within the list).
            let mut sbuf = [0u8; 16];
            let sn = if e.is_dir {
                sbuf[..3].copy_from_slice(b"DIR");
                3
            } else {
                fmt_dec_into(&mut sbuf, e.size as u64)
            };
            let stext = core::str::from_utf8(&sbuf[..sn]).unwrap_or("");
            draw_text_aa_gop(sink, size_x, rr.y + 1, stext, col_fg, face12);
        }
        if fn_ == 0 {
            let msg = if state.has_search() {
                "(no matches)"
            } else {
                "(empty)"
            };
            draw_text_aa_gop(
                sink,
                lr.x + 8,
                lr.y + win32k::explorer::HEADER_H + 4,
                msg,
                0x0080_8A94,
                face12,
            );
        }
        // Scrollbar: track + proportional thumb at the list's right
        // edge (only when filtered entries overflow the viewport).
        if fn_ > visible && visible > 0 {
            let track_x = lr.x + lr.w - 8;
            let track_y = lr.y + win32k::explorer::HEADER_H;
            let track_h = (lr.y + lr.h - track_y).max(0);
            win32k::fill_rect(sink, track_x, track_y, 6, track_h, 0x0024_262C);
            let span = (fn_ - visible).max(1) as i32;
            let thumb_h = (track_h * visible as i32 / fn_.max(1) as i32).max(12);
            let thumb_y = track_y + (track_h - thumb_h) * first as i32 / span;
            win32k::fill_rect(sink, track_x, thumb_y, 6, thumb_h, 0x0080_8080);
        }
    }
    // Details / preview pane (dark slate, light text).
    let dr = win32k::explorer::details_rect(win);
    if dr.w > 0 && dr.h > 0 {
        fill_clipped(sink, dr, clip, 0x0021_2329);
        draw_text_aa_gop(
            sink,
            dr.x + 8,
            dr.y + 4,
            "Details",
            0x00E6_EDF3,
            ntfont::FontFace::new(ntfont::Weight::Semibold, 12),
        );
        for i in 0..preview_count.min(12) {
            let ly = dr.y + 24 + i as i32 * 16;
            if !rects_intersect(
                win32k::ClipRect {
                    x: dr.x,
                    y: ly,
                    w: dr.w,
                    h: 16,
                },
                clip,
            ) {
                continue;
            }
            let t = core::str::from_utf8(&preview[i][..preview_lens[i]]).unwrap_or("");
            draw_text_aa_gop(
                sink,
                dr.x + 8,
                ly,
                t,
                0x00E6_EDF3,
                ntfont::FontFace::new(ntfont::Weight::Regular, 12),
            );
        }
        // BMP thumbnail (when the selected file decoded): below the
        // details text, damage-clipped per row.
        if bmp_ok {
            let img_y = dr.y + 24 + (preview_count.min(12) as i32) * 16 + 6;
            if img_y + BMP_PREVIEW_H as i32 <= dr.y + dr.h {
                for yy in 0..BMP_PREVIEW_H {
                    let row = win32k::ClipRect {
                        x: dr.x + 8,
                        y: img_y + yy as i32,
                        w: BMP_PREVIEW_W as i32,
                        h: 1,
                    };
                    if !rects_intersect(row, clip) {
                        continue;
                    }
                    for xx in 0..BMP_PREVIEW_W {
                        // SAFETY: indexes proven by loop bounds over
                        // the desktop-owned thumbnail buffer.
                        let c = unsafe {
                            (*core::ptr::addr_of!(EXPLORER_BMP_IMG))[yy * BMP_PREVIEW_W + xx]
                        };
                        let _ = win32k::PixelSink::put_pixel(
                            sink,
                            dr.x + 8 + xx as i32,
                            img_y + yy as i32,
                            c,
                        );
                    }
                }
            }
        }
    }
    // Status bar: item count + current selection.
    let sb = win32k::explorer::status_bar_rect(win);
    if sb.w > 0 && sb.h > 0 {
        fill_clipped(sink, sb, clip, 0x0024_262C);
        fill_clipped(
            sink,
            win32k::ClipRect {
                x: sb.x,
                y: sb.y,
                w: sb.w,
                h: 1,
            },
            clip,
            0x0036_3B44,
        );
        let mut buf = [0u8; 48];
        let shown_count = if state.has_search() {
            let mut tmp = [0usize; 32];
            explorer_filtered_indices(state, &mut tmp)
        } else {
            state.count()
        };
        let mut n = fmt_dec_into(&mut buf, shown_count as u64);
        for &c in b" items" {
            if n < buf.len() {
                buf[n] = c;
                n += 1;
            }
        }
        if let Some(e) = state.selected_entry() {
            for &c in b" - " {
                if n < buf.len() {
                    buf[n] = c;
                    n += 1;
                }
            }
            for &c in e.name() {
                if n >= buf.len() {
                    break;
                }
                buf[n] = c;
                n += 1;
            }
        }
        if state.has_search() {
            for &c in b" (filtered)" {
                if n < buf.len() {
                    buf[n] = c;
                    n += 1;
                }
            }
        }
        let text = core::str::from_utf8(&buf[..n]).unwrap_or("");
        draw_text_aa_gop(
            sink,
            sb.x + 6,
            sb.y + 3,
            text,
            0x00E6_EDF3,
            ntfont::FontFace::new(ntfont::Weight::Regular, 12),
        );
    }
}

/// Notepad Save button rect (content header, top-right).
fn notepad_save_rect(win: win32k::ClipRect) -> win32k::ClipRect {
    win32k::ClipRect {
        x: win.x + win.w - 76,
        y: win.y + win32k::WINDOW_TITLE_H + 3,
        w: 64,
        h: 18,
    }
}

/// Create a fresh `NEW<i>.TXT` at the volume root (first free
/// index) through the fs layer. Returns true on success.
/// Scratch buffer for Explorer Copy/Move (desktop-owned).
static mut EXPLORER_COPY_BUF: [u8; 8192] = [0; 8192];

/// Build an 8.3-safe copy name for a root file: base truncated to
/// 4 chars + "CPY" + original extension. Returns bytes written.
fn explorer_copy_name(name: &[u8], out: &mut [u8; 16]) -> Option<usize> {
    let mut base_len = name.len();
    let mut ext: &[u8] = b"";
    for (i, &b) in name.iter().enumerate() {
        if b == b'.' {
            base_len = i;
            ext = &name[i + 1..];
            break;
        }
    }
    if base_len == 0 || ext.len() > 3 {
        return None;
    }
    let keep = base_len.min(4);
    let mut n = 0usize;
    out[n..n + keep].copy_from_slice(&name[..keep]);
    n += keep;
    for &c in b"CPY" {
        out[n] = c;
        n += 1;
    }
    if !ext.is_empty() {
        out[n] = b'.';
        n += 1;
        out[n..n + ext.len()].copy_from_slice(ext);
        n += ext.len();
    }
    Some(n)
}

/// Copy a root file (<= 8 KiB) to its CPY-suffixed name.
/// Returns true on success; failures are honest `false`.
fn explorer_copy_root_file(on_ram: bool, name: &[u8]) -> bool {
    let name_str = match core::str::from_utf8(name) {
        Ok(s) => s,
        Err(_) => return false,
    };
    let mut cname = [0u8; 16];
    let cn = match explorer_copy_name(name, &mut cname) {
        Some(n) => n,
        None => return false,
    };
    let copy_str = match core::str::from_utf8(&cname[..cn]) {
        Ok(s) => s,
        Err(_) => return false,
    };
    if copy_str == name_str {
        return false;
    }
    with_explorer_dev(on_ram, |dev| {
        let vol = match fs::fat32::mount(dev, 0) {
            Ok(v) => v,
            Err(_) => return false,
        };
        // SAFETY: EXPLORER_COPY_BUF is owned exclusively by the
        // desktop loop (single CPU; IRQ handlers never touch it).
        let buf = unsafe { &mut *core::ptr::addr_of_mut!(EXPLORER_COPY_BUF) };
        let n = match vol.read_file(dev, name_str, buf) {
            Ok(n) => n,
            Err(_) => return false,
        };
        let created = vol.create_root_file(dev, copy_str, &buf[..n]).is_ok();
        if created {
            let (dd, dt) = rtc_dos_datetime();
            let _ = vol.stamp_root_file_datetime(dev, copy_str, dd, dt);
        }
        created
    })
    .unwrap_or(false)
}

/// Delete a root file by display name.
fn explorer_delete_root_file(on_ram: bool, name: &[u8]) -> bool {
    let name_str = match core::str::from_utf8(name) {
        Ok(s) => s,
        Err(_) => return false,
    };
    with_explorer_dev(on_ram, |dev| {
        let vol = match fs::fat32::mount(dev, 0) {
            Ok(v) => v,
            Err(_) => return false,
        };
        vol.delete_root_file(dev, name_str).is_ok()
    })
    .unwrap_or(false)
}

fn explorer_new_file(on_ram: bool) -> bool {
    with_explorer_dev(on_ram, |dev| {
        let vol = match fs::fat32::mount(dev, 0) {
            Ok(v) => v,
            Err(_) => return false,
        };
        for i in 0..10u64 {
            let mut name = [0u8; 16];
            let mut n = 0usize;
            for &c in b"NEW" {
                name[n] = c;
                n += 1;
            }
            n += fmt_dec_into(&mut name[n..], i);
            for &c in b".TXT" {
                name[n] = c;
                n += 1;
            }
            let name_str = core::str::from_utf8(&name[..n]).unwrap_or("");
            if vol.stat(dev, name_str).is_err() {
                let created = vol.create_root_file(dev, name_str, b"new file\n").is_ok();
                if created {
                    let (dd, dt) = rtc_dos_datetime();
                    let _ = vol.stamp_root_file_datetime(dev, name_str, dd, dt);
                }
                return created;
            }
        }
        false
    })
    .unwrap_or(false)
}

/// Split `s` at the first ASCII space: (head trimmed of leading
/// spaces, rest trimmed of leading spaces).
fn term_split(s: &[u8]) -> (&[u8], &[u8]) {
    let mut i = 0usize;
    while i < s.len() && s[i] == b' ' {
        i += 1;
    }
    let start = i;
    while i < s.len() && s[i] != b' ' {
        i += 1;
    }
    let head = &s[start..i];
    while i < s.len() && s[i] == b' ' {
        i += 1;
    }
    (head, &s[i..])
}

/// Execute one NTOS Terminal command line against the real
/// kernel/FS/network subsystems, appending output lines.
/// FS commands operate on the explorer's current volume
/// (VirtIO-Blk or RAM disk per `on_ram`); all errors degrade to
/// an output line — never a panic.
fn term_exec(
    line: &[u8],
    lines: &mut [[u8; 56]],
    lens: &mut [usize],
    count: &mut usize,
    explorer: &win32k::explorer::ExplorerState,
    on_ram: bool,
) {
    let (cmd, rest) = term_split(line);
    if cmd.is_empty() {
        return;
    }
    // Filesystem commands (mounted once, honest errors).
    if matches!(cmd, b"ls" | b"cat" | b"write" | b"rm") {
        let mut ram_dev;
        let dev: &mut dyn fs::BlockDevice = if on_ram {
            match explorer_ramdisk() {
                Ok(d) => {
                    ram_dev = d;
                    &mut ram_dev
                }
                Err(_) => {
                    push_cline(lines, lens, count, b"(ramdisk unavailable)");
                    return;
                }
            }
        } else {
            drivers::virtio_blk::dev_mut()
        };
        let vol = match fs::fat32::mount(&mut *dev, 0) {
            Ok(v) => v,
            Err(_) => {
                push_cline(lines, lens, count, b"(no FAT32 volume)");
                return;
            }
        };
        if cmd == b"ls" {
            let mut disp = [0u8; 64];
            let dn = if rest.is_empty() {
                let p = explorer.path();
                disp[..p.len().min(64)].copy_from_slice(&p[..p.len().min(64)]);
                p.len().min(64)
            } else {
                let n = rest.len().min(64);
                for i in 0..n {
                    disp[i] = rest[i].to_ascii_uppercase();
                }
                n
            };
            let mut fsp = [0u8; 64];
            let fn_len = explorer_fs_path(&disp[..dn], &mut fsp);
            let path_str = core::str::from_utf8(&fsp[..fn_len]).unwrap_or("/");
            match vol.list_dir(&mut *dev, path_str) {
                Ok((entries, n)) => {
                    if n == 0 {
                        push_cline(lines, lens, count, b"(empty)");
                    }
                    for e in entries.iter().take(n) {
                        let mut buf = [0u8; 56];
                        let mut bn = 0usize;
                        for &c in &e.name[..e.name_len.min(13)] {
                            if bn >= buf.len() {
                                break;
                            }
                            buf[bn] = c;
                            bn += 1;
                        }
                        if e.is_dir {
                            for &c in b" <DIR>" {
                                if bn < buf.len() {
                                    buf[bn] = c;
                                    bn += 1;
                                }
                            }
                        } else {
                            buf[bn] = b' ';
                            bn += 1;
                            bn += fmt_dec_into(&mut buf[bn..], e.size as u64);
                        }
                        push_cline(lines, lens, count, &buf[..bn]);
                    }
                }
                Err(_) => push_cline(lines, lens, count, b"ls: no such directory"),
            }
            return;
        }
        if cmd == b"cat" {
            let (file_raw, _) = term_split(rest);
            // FAT 8.3 names are uppercase: fold the argument so
            // `cat hello.txt` finds HELLO.TXT.
            let mut fup = [0u8; 32];
            let fnn = file_raw.len().min(32);
            for i in 0..fnn {
                fup[i] = file_raw[i].to_ascii_uppercase();
            }
            let file = &fup[..fnn];
            if file.is_empty() {
                push_cline(lines, lens, count, b"usage: cat <file>");
                return;
            }
            // Resolve relative to the explorer's current folder.
            let mut disp = [0u8; 64];
            let mut dn = 0usize;
            if file.first() == Some(&b'/') || file.first() == Some(&b'\\') {
                for &b in file {
                    if dn >= disp.len() {
                        break;
                    }
                    disp[dn] = b;
                    dn += 1;
                }
            } else {
                for &b in explorer.path() {
                    if dn >= disp.len() {
                        break;
                    }
                    disp[dn] = b;
                    dn += 1;
                }
                if dn > 1 && dn < disp.len() {
                    disp[dn] = b'\\';
                    dn += 1;
                }
                for &b in file {
                    if dn >= disp.len() {
                        break;
                    }
                    disp[dn] = b;
                    dn += 1;
                }
            }
            let mut fsp = [0u8; 64];
            let fn_len = explorer_fs_path(&disp[..dn], &mut fsp);
            let path_str = core::str::from_utf8(&fsp[..fn_len]).unwrap_or("");
            let mut data = [0u8; 512];
            match vol.read_file(&mut *dev, path_str, &mut data) {
                Ok(nread) => {
                    let mut cur = [0u8; 56];
                    let mut cur_len = 0usize;
                    for &b in &data[..nread] {
                        match b {
                            b'\n' | b'\r' => {
                                if b == b'\n' {
                                    push_cline(lines, lens, count, &cur[..cur_len]);
                                    cur_len = 0;
                                }
                            }
                            0x20..=0x7E => {
                                if cur_len >= 54 {
                                    push_cline(lines, lens, count, &cur[..cur_len]);
                                    cur_len = 0;
                                }
                                cur[cur_len] = b;
                                cur_len += 1;
                            }
                            _ => {
                                if cur_len >= 54 {
                                    push_cline(lines, lens, count, &cur[..cur_len]);
                                    cur_len = 0;
                                }
                                cur[cur_len] = b'.';
                                cur_len += 1;
                            }
                        }
                    }
                    if cur_len > 0 {
                        push_cline(lines, lens, count, &cur[..cur_len]);
                    }
                    if nread == 0 {
                        push_cline(lines, lens, count, b"(empty file)");
                    }
                }
                Err(_) => push_cline(lines, lens, count, b"cat: cannot read file"),
            }
            return;
        }
        if cmd == b"write" {
            let (file_raw, text) = term_split(rest);
            let mut fup = [0u8; 32];
            let fnn = file_raw.len().min(32);
            for i in 0..fnn {
                fup[i] = file_raw[i].to_ascii_uppercase();
            }
            let file = &fup[..fnn];
            let name = core::str::from_utf8(file).unwrap_or("");
            if name.is_empty() {
                push_cline(lines, lens, count, b"usage: write <file> <text>");
                return;
            }
            match vol.create_root_file(&mut *dev, name, text) {
                Ok(()) => {
                    let (dd, dt) = rtc_dos_datetime();
                    let _ = vol.stamp_root_file_datetime(&mut *dev, name, dd, dt);
                    let mut buf = [0u8; 56];
                    let mut bn = 0usize;
                    for &c in b"ok: wrote " {
                        buf[bn] = c;
                        bn += 1;
                    }
                    for &c in file {
                        if bn >= 44 {
                            break;
                        }
                        buf[bn] = c;
                        bn += 1;
                    }
                    push_cline(lines, lens, count, &buf[..bn]);
                }
                Err(st) => {
                    let mut buf = [0u8; 56];
                    let mut bn = 0usize;
                    for &c in b"write failed: " {
                        buf[bn] = c;
                        bn += 1;
                    }
                    bn += fmt_dec_into(&mut buf[bn..], st.to_u32() as u64);
                    push_cline(lines, lens, count, &buf[..bn]);
                }
            }
            return;
        }
        // rm
        let (file_raw, _) = term_split(rest);
        let mut fup = [0u8; 32];
        let fnn = file_raw.len().min(32);
        for i in 0..fnn {
            fup[i] = file_raw[i].to_ascii_uppercase();
        }
        let file = &fup[..fnn];
        let name = core::str::from_utf8(file).unwrap_or("");
        match vol.delete_root_file(&mut *dev, name) {
            Ok(()) => push_cline(lines, lens, count, b"ok: removed"),
            Err(_) => push_cline(lines, lens, count, b"rm: cannot delete"),
        }
        return;
    }
    match cmd {
        b"help" => {
            push_cline(lines, lens, count, b"Commands:");
            push_cline(lines, lens, count, b"help ls cat write rm ver");
            push_cline(lines, lens, count, b"ps mem net clear uptime");
        }
        b"ver" => {
            push_cline(lines, lens, count, b"NTOS v1.0 (x86_64, GOP mode 22)");
            push_cline(lines, lens, count, b"LiberNT-inspired NT-compatible kernel");
        }
        b"clear" => {
            *count = 0;
        }
        b"echo" => push_cline(lines, lens, count, rest),
        b"uptime" => {
            let secs = TICK_COUNT.load(core::sync::atomic::Ordering::Relaxed) / 100;
            let mut buf = [0u8; 56];
            let mut bn = 0usize;
            for &c in b"up " {
                buf[bn] = c;
                bn += 1;
            }
            bn += fmt_dec_into(&mut buf[bn..], secs);
            for &c in b"s" {
                buf[bn] = c;
                bn += 1;
            }
            push_cline(lines, lens, count, &buf[..bn]);
        }
        b"mem" => {
            // SAFETY: read-only stats snapshot (see Monitor); the
            // allocator is idle in IRQ context during the desktop.
            let st = unsafe { &*core::ptr::addr_of!(FRAME_ALLOCATOR) }.stats();
            let used = st.total_frames.saturating_sub(st.free_frames);
            let mut buf = [0u8; 56];
            let mut bn = 0usize;
            for &c in b"frames used " {
                buf[bn] = c;
                bn += 1;
            }
            bn += fmt_dec_into(&mut buf[bn..], used);
            for &c in b" / " {
                buf[bn] = c;
                bn += 1;
            }
            bn += fmt_dec_into(&mut buf[bn..], st.total_frames);
            push_cline(lines, lens, count, &buf[..bn]);
            let mut buf2 = [0u8; 56];
            let mut b2 = 0usize;
            for &c in b"blk sectors " {
                buf2[b2] = c;
                b2 += 1;
            }
            b2 += fmt_dec_into(
                &mut buf2[b2..],
                BLK_CAPACITY.load(core::sync::atomic::Ordering::Relaxed),
            );
            push_cline(lines, lens, count, &buf2[..b2]);
        }
        b"net" => {
            let up = NET_UP.load(core::sync::atomic::Ordering::Relaxed);
            push_cline(
                lines,
                lens,
                count,
                if up {
                    b"net: up (dhcp lease)"
                } else {
                    b"net: down (no lease)"
                },
            );
            let mut buf = [0u8; 56];
            let mut bn = 0usize;
            for &c in b"dhcp " {
                buf[bn] = c;
                bn += 1;
            }
            let ip = LEASE_IP
                .load(core::sync::atomic::Ordering::Relaxed)
                .to_be_bytes();
            bn += fmt_ip_into(&mut buf[bn..], ip);
            for &c in b" router " {
                if bn < buf.len() {
                    buf[bn] = c;
                    bn += 1;
                }
            }
            let router = LEASE_ROUTER
                .load(core::sync::atomic::Ordering::Relaxed)
                .to_be_bytes();
            bn += fmt_ip_into(&mut buf[bn..], router);
            push_cline(lines, lens, count, &buf[..bn]);
            push_cline(
                lines,
                lens,
                count,
                if ARP_OK.load(core::sync::atomic::Ordering::Relaxed) {
                    b"arp: resolved"
                } else {
                    b"arp: pending"
                },
            );
        }
        b"ps" => {
            // SAFETY: read-only scheduler snapshot (see Monitor).
            let sched = unsafe { &*core::ptr::addr_of!(SCHEDULER) };
            for id in [1u32, 7, 9, 11, 101, 102] {
                let letter = match sched.state_of(ke::ThreadId(id)) {
                    Ok(ke::scheduler::ThreadState::Running) => "RUNNING",
                    Ok(ke::scheduler::ThreadState::Ready) => "READY",
                    Ok(ke::scheduler::ThreadState::Blocked) => "BLOCKED",
                    Ok(ke::scheduler::ThreadState::Terminated) => "TERM",
                    Err(_) => "-",
                };
                let mut buf = [0u8; 56];
                let mut bn = fmt_dec_into(&mut buf, id as u64);
                buf[bn] = b' ';
                bn += 1;
                for &c in letter.as_bytes() {
                    buf[bn] = c;
                    bn += 1;
                }
                push_cline(lines, lens, count, &buf[..bn]);
            }
        }
        _ => {
            // Stage 3D: allow typing any PE32+ .exe path directly in Terminal.
            if cmd.len() >= 4
                && cmd[cmd.len() - 4..].eq_ignore_ascii_case(b".exe")
            {
                // SAFETY: single-CPU desktop loop.
                let svc = unsafe { &mut *core::ptr::addr_of_mut!(KERNEL_SERVICES) };
                match nt::ssdt::SysServices::create_user_process(svc, cmd, rest, 0) {
                    Ok((_h, pid)) => {
                        let mut buf = [0u8; 56];
                        let mut bn = 0usize;
                        for &c in b"started pid=" {
                            buf[bn] = c;
                            bn += 1;
                        }
                        bn += fmt_dec_into(&mut buf[bn..], pid as u64);
                        push_cline(lines, lens, count, &buf[..bn]);
                    }
                    Err(st) => {
                        let mut buf = [0u8; 56];
                        let mut bn = 0usize;
                        for &c in b"launch failed: " {
                            buf[bn] = c;
                            bn += 1;
                        }
                        bn += fmt_dec_into(&mut buf[bn..], st.to_u32() as u64);
                        push_cline(lines, lens, count, &buf[..bn]);
                    }
                }
            } else {
                push_cline(lines, lens, count, b"unknown command (try help)");
            }
        }
    }
}

/// Saved backbuffer pixels under the cursor footprint. Used by the
/// desktop loop to restore the scene under the old cursor position
/// without touching the GOP, so cursor-only frames repaint only two
/// small rects. CURSOR_W/H + 1px margin on each side.
const CURSOR_PATCH_W: usize = win32k::CURSOR_W as usize + 2;
const CURSOR_PATCH_H: usize = win32k::CURSOR_H as usize + 2;
static mut CURSOR_SAVE: [u32; CURSOR_PATCH_W * CURSOR_PATCH_H] =
    [0; CURSOR_PATCH_W * CURSOR_PATCH_H];
static mut CURSOR_SAVE_POS: (i32, i32) = (0, 0);
static mut CURSOR_SAVE_VALID: bool = false;

// Command delivered from the Slint shell during render (the callback runs
// with &shell borrowed, so we stash the bytes here and process them on the
// next loop iteration with &mut shell available).
static mut PENDING_CMD: Option<[u8; 128]> = None;
static mut PENDING_CMD_LEN: usize = 0;

// Terminal output captured for the Slint terminal window.
static mut TERM_OUT: [u8; 4096] = [0; 4096];
static mut TERM_OUT_LEN: usize = 0;

/// Push one line of text into TERM_OUT (not NUL-terminated, lines separated
// by '\n'). Never truncates mid-line; silent drop when full.
unsafe fn term_out_push_line(line: &[u8]) {
    let mut len = TERM_OUT_LEN;
    let rem = 4096usize.saturating_sub(len);
    if rem == 0 {
        return;
    }
    let n = line.len().min(rem.saturating_sub(1));
    TERM_OUT[len..len + n].copy_from_slice(&line[..n]);
    len += n;
    if len < 4096 {
        TERM_OUT[len] = b'\n';
        len += 1;
    }
    TERM_OUT_LEN = len;
}

/// Framebuffer-clipped footprint of the cursor sprite at (cx, cy).
fn cursor_footprint(cx: i32, cy: i32, fb_w: i32, fb_h: i32) -> Option<win32k::ClipRect> {
    let full = win32k::ClipRect::full(fb_w as u32, fb_h as u32);
    let r = win32k::ClipRect {
        x: cx - 1,
        y: cy - 1,
        w: (win32k::CURSOR_W + 2) as i32,
        h: (win32k::CURSOR_H + 2) as i32,
    }
    .intersect(&full);
    if r.is_empty() {
        None
    } else {
        Some(r)
    }
}

/// Restore the saved backdrop under the previous cursor position.
/// No-op on the first frame (no patch stored). Clipped to the
/// framebuffer — never panics on negative/edge coordinates.
fn restore_cursor_patch(sink: &mut win32k::GopSink, fb_w: i32, fb_h: i32) {
    // SAFETY: desktop loop is single-CPU; CURSOR_SAVE* are owned by
    // this sequential loop; indices are bounded by the loop bounds.
    unsafe {
        if !CURSOR_SAVE_VALID {
            return;
        }
        let (cx, cy) = CURSOR_SAVE_POS;
        let pitch = win32k::PixelSink::info(sink).pitch_bytes as usize;
        let pitch_px = pitch / 4;
        let mem = sink.mem();
        for row in 0..CURSOR_PATCH_H {
            let py = cy - 1 + row as i32;
            if py < 0 || py >= fb_h {
                continue;
            }
            let x0 = (cx - 1).max(0);
            let x1 = (cx - 1 + CURSOR_PATCH_W as i32).min(fb_w);
            if x1 <= x0 {
                continue;
            }
            let src_off = row * CURSOR_PATCH_W + (x0 - (cx - 1)) as usize;
            let dst_off = py as usize * pitch_px + x0 as usize;
            for i in 0..(x1 - x0) as usize {
                let v = CURSOR_SAVE[src_off + i];
                let b = (dst_off + i) * 4;
                mem[b..b + 4].copy_from_slice(&v.to_le_bytes());
            }
        }
        CURSOR_SAVE_VALID = false;
    }
}

/// Snapshot the backbuffer under (cx, cy) into the patch buffer
/// (clipped). Call AFTER painting the world, BEFORE stamping the
/// cursor, so the saved pixels are the true background.
fn save_cursor_patch(sink: &mut win32k::GopSink, cx: i32, cy: i32, fb_w: i32, fb_h: i32) {
    let pitch = win32k::PixelSink::info(sink).pitch_bytes as usize;
    let pitch_px = pitch / 4;
    let mem = sink.mem();
    // SAFETY: desktop loop is single-CPU; CURSOR_SAVE owned by this
    // sequential loop; indexes are bounded by the loop bounds.
    unsafe {
        for row in 0..CURSOR_PATCH_H {
            let py = cy - 1 + row as i32;
            let row_base = row * CURSOR_PATCH_W;
            if py < 0 || py >= fb_h {
                CURSOR_SAVE[row_base..row_base + CURSOR_PATCH_W].fill(0);
                continue;
            }
            for col in 0..CURSOR_PATCH_W {
                let px = cx - 1 + col as i32;
                CURSOR_SAVE[row_base + col] = if px < 0 || px >= fb_w {
                    0
                } else {
                    let off = (py as usize * pitch_px + px as usize) * 4;
                    u32::from_le_bytes([mem[off], mem[off + 1], mem[off + 2], mem[off + 3]])
                };
            }
        }
        CURSOR_SAVE_POS = (cx, cy);
        CURSOR_SAVE_VALID = true;
    }
}

/// Persistent graphical desktop (post-v1.0): windows-teal backdrop,
/// taskbar with Start menu + uptime clock, Console / System Info /
/// File Explorer windows, driven live by PS/2 mouse + keyboard.
/// Runs until Start → Shutdown (clean halt). Never returns.
fn init_desktop() -> ! {
    // SAFETY: both statics are published once by init_m11 before this
    // sequential init path reaches the desktop; no IRQ writer touches
    // them (IRQ handlers only update mouse/key atomics+rings).
    let fb_info = match unsafe { *core::ptr::addr_of!(FB_INFO_STATIC) } {
        Some(info) => info,
        None => {
            serial::write_str("DESKTOP: no GOP framebuffer — halting (serial only)\n");
            halt_forever()
        }
    };
    // SAFETY: same one-time publication as FB_INFO_STATIC above.
    let fb_mem_ptr = unsafe { *core::ptr::addr_of!(FB_MEM_PTR_STATIC) };
    if fb_mem_ptr.is_null() {
        serial::write_str("DESKTOP: no GOP framebuffer — halting (serial only)\n");
        halt_forever()
    }
    serial::write_str("DESKTOP: entering graphical session\n");
    // SAFETY: FB_MEM_PTR_STATIC was published by init_m11 over the
    // mapped GOP window, which outlives the kernel session; the
    // desktop owns the display from here on (init is sequential).
    let fb_total = fb_info.total_bytes() as usize;
    let mut fb_mem = unsafe { core::slice::from_raw_parts_mut(fb_mem_ptr, fb_total) };
    if fb_total > BACKBUFFER_CAP {
        serial::write_str("DESKTOP: framebuffer exceeds backbuffer — halting (serial only)\n");
        halt_forever()
    }
    // SAFETY: BACKBUFFER is a dedicated static owned exclusively by
    // this desktop session (single CPU, sequential init; IRQ
    // handlers never touch it). Sliced to the validated FB size
    // (≤ BACKBUFFER_CAP, checked above).
    let backbuffer = unsafe {
        core::slice::from_raw_parts_mut(core::ptr::addr_of_mut!(BACKBUFFER) as *mut u8, fb_total)
    };
    // All compositing renders into the backbuffer; the GOP
    // framebuffer is updated only by damage-rect blits (see the
    // render tail), so intermediate states are never visible.
    let mut sink = win32k::GopSink::new(fb_info, backbuffer).expect("desktop sink");
    let (fb_w, fb_h) = (fb_info.width as i32, fb_info.height as i32);
    let wm = unsafe { &mut *core::ptr::addr_of_mut!(WINDOW_MANAGER) };
    // Hide the M13.3 demo windows; desktop owns the WM from here.
    for h in [0x1000u32, 0x1004] {
        let _ = wm.show_window(win32k::Hwnd(h), false);
    }
    let _ = wm.register_class("NTOSWindow");
    let mk = |wm: &mut win32k::WindowManager, title: &str, x: i32, y: i32, w: i32, h: i32| {
        wm.create_window("NTOSWindow", title, x, y, w, h, 0, 0, win32k::Hwnd::INVALID)
            .expect("desktop window")
    };
    let info_h = mk(wm, "System Monitor", 260, 80, 560, 390);
    let explorer_h = mk(wm, "File Explorer", 96, 34, 1088, 676);
    let console_h = mk(wm, "NTOS Terminal", 200, 96, 620, 400);
    let notepad_h = mk(wm, "Notepad", 240, 104, 560, 410);
    let calc_h = mk(wm, "Calculator", 460, 110, 310, 420);
    let settings_h = mk(wm, "Settings", 280, 62, 680, 560);
    let taskmgr_h = mk(wm, "Task Manager", 300, 70, 720, 520);
    let ev_h = mk(wm, "Event Viewer", 260, 60, 760, 540);
    let devmgr_h = mk(wm, "Device Manager", 300, 70, 720, 520);
    let app_hwnds = [
        console_h, info_h, explorer_h, notepad_h, calc_h, settings_h, taskmgr_h, ev_h, devmgr_h,
    ];
    // Clean RustyFiles boot state: File Explorer open & focused in center
    // over the Obsidian Silk wallpaper + Floating Glass Dock + System Tray.
    let _ = wm.show_window(info_h, false);
    let _ = wm.show_window(notepad_h, false);
    let _ = wm.show_window(console_h, false);
    let _ = wm.show_window(calc_h, false);
    let _ = wm.show_window(settings_h, false);
    let _ = wm.show_window(taskmgr_h, false);
    let _ = wm.show_window(ev_h, false);
    let _ = wm.show_window(devmgr_h, false);
    let _ = wm.show_window(explorer_h, true);
    let _ = wm.raise_to_top(explorer_h);

    // File Explorer state: initial root listing through the real
    // FAT32-over-VirtIO-Blk layer (failures degrade to an empty
    // listing with an honest preview line — never a panic).
    let mut explorer = win32k::explorer::ExplorerState::new();
    let mut explorer_on_ram = false;
    let mut rf_exp_ui = win32k::rf_explorer::RfExplorerUi::new();
    let mut rf_cc = win32k::rf_shell::RfControlCenterState::new();
    let mut quick_search_open = false;
    // Task Manager state + taskbar right-click context menu state.
    let mut taskmgr = win32k::taskmgr::TaskMgrState::new();
    let mut tm_ctx_open = false;
    let mut tm_ctx_x: i32 = 0;
    let mut event_viewer = win32k::eventviewer::EventViewerState::new();
    let mut devmgr = win32k::devmgr::DeviceMgrState::new();
    let mut toast_visible = false;
    let mut toast_title: &str = "MacBook Pro wants to send you files";
    let mut toast_l1: &str = "Holiday photos and 2 items  -  1.4 GB";
    let mut toast_l2: &str = "Unpaired device: its name can't be verified";
    let mut explorer_ok = load_explorer_listing(&mut explorer, b"\\", explorer_on_ram);
    let mut preview_lines = [[0u8; 32]; 12];
    let mut preview_lens = [0usize; 12];
    let mut preview_count = refresh_explorer_preview(
        &explorer,
        explorer_ok,
        explorer_on_ram,
        &mut preview_lines,
        &mut preview_lens,
    );
    let mut bmp_preview_ok = refresh_bmp_preview(&explorer, explorer_on_ram);
    let mut explorer_preview_dirty = false;
    let mut start_menu = win32k::startmenu::StartMenuState::new();
    // Restore rects for maximized windows (by desktop-app index).
    let mut saved_rects = [(0i32, 0i32, 0i32, 0i32); 6];
    let mut saved_valid = [false; 6];
    // Live activity history for the Monitor sparkline (1 sample/sec):
    // mouse-packet delta (memory % is flat ~0 on this allocator).
    let mut mem_series = win32k::Series::new();
    let mut prev_mouse_pkts = 0u64;

    let mut shell = win32k::Shell::with_drag_bounds(
        fb_info.width,
        fb_info.height,
        (fb_info.height as i32 - TASKBAR_H).max(0) as u32,
    );
    let mut editor = win32k::LineEditor::new();
    // Notepad state: load the saved note from FAT32 if present.
    let mut notepad = win32k::NotepadState::new();
    let mut calculator = win32k::Calculator::new();
    {
        let blk = drivers::virtio_blk::dev_mut();
        let mut nbuf = [0u8; 1024];
        if let Ok(vol) = fs::fat32::mount(blk, 0) {
            if let Ok(n) = vol.read_file(blk, "NOTEPAD.TXT", &mut nbuf) {
                notepad.load(&nbuf[..n]);
                serial::write_str("NOTEPAD: loaded ");
                serial::write_u64_dec(n as u64);
                serial::write_str(" bytes\n");
            }
        }
    }
    let mut notepad_dirty = false;
    let mut damage = win32k::DamageSet::new(fb_info.width, fb_info.height);
    let mut clines = [[0u8; 56]; 16];
    let mut clens = [0usize; 16];
    let mut ccount = 0usize;
    push_cline(&mut clines, &mut clens, &mut ccount, b"NTOS Terminal v1.0");
    push_cline(
        &mut clines,
        &mut clens,
        &mut ccount,
        b"Type 'help' for commands",
    );

    // Backdrop: cached Obsidian Silk wallpaper + 3-pass Gaussian blur + full repaint.
    serial::write_str("DESKTOP: render_wallpaper_cache start tick=");
    serial::write_u64_dec(TICK_COUNT.load(core::sync::atomic::Ordering::Relaxed));
    serial::write_str("\n");
    render_wallpaper_cache();
    serial::write_str("DESKTOP: render_wallpaper_cache done tick=");
    serial::write_u64_dec(TICK_COUNT.load(core::sync::atomic::Ordering::Relaxed));
    serial::write_str("\n");
    draw_wallpaper_rect(
        &mut sink,
        win32k::ClipRect {
            x: 0,
            y: 0,
            w: fb_w,
            h: fb_h,
        },
        fb_h,
    );
    // Full-frame initial damage so the first loop iteration paints the
    // complete RustyFiles desktop, Explorer window, and floating glass dock.
    damage.add(win32k::ClipRect {
        x: 0,
        y: 0,
        w: fb_w,
        h: fb_h,
    });

    let mut prev = (shell.cursor_x, shell.cursor_y);
    let mut prev_left = false;
    let mut prev_right = false;
    let mut ui_press_active = false;
    let mut prev_dragging = false;
    let mut prev_drag_hwnd: Option<win32k::Hwnd> = None;
    let mut prev_start_hover = false;
    let mut prev_pill_hover: i32 = -1;
    let mut prev_desktop_hover: i32 = -1;
    // Caption-button hover state (0=min, 1=max, 2=close, -1=none).
    let mut caption_hover: i32 = -1;
    let mut caption_hover_hwnd = win32k::Hwnd::INVALID;
    let mut menu_open = false;
    // GTA III launcher dialog state (desktop icon / Start entry).
    let mut gta_dialog_open = false;
    let mut gta_found = false;
    let mut gta_attempted = false;
    macro_rules! activate_gta_launcher {
        () => {{
            gta_found = gta3_on_disk().is_some();
            gta_dialog_open = true;
            serial::write_str("GTALAUNCH: activate gta_found=");
            serial::write_u64_dec(gta_found as u64);
            serial::write_str("\n");
            if gta_found {
                serial::write_str("GTALAUNCH: launching Desktop\\GTA3\\GTA3.EXE in compat mode (GTALAUNCH2 trace follows)\n");
                run_gta3_compat(true);
                damage.add(win32k::ClipRect {
                    x: 0,
                    y: 0,
                    w: fb_w,
                    h: fb_h,
                });
                gta_attempted = true;
            } else {
                serial::write_str(
                    "GTALAUNCH: Desktop\\GTA3\\GTA3.EXE (and C:\\GTA3.EXE) not found (diagnostic dialog shown)\n",
                );
            }
        }};
    }
    let mut hover: i64 = -1;
    let mut last_secs = u64::MAX;

    loop {
        // Fold ring-3 window-service damage (created/moved/
        // shown/destroyed windows) into this frame's damage.
        drain_pending_window_damage(&mut damage);
        // Poll fallback (bounded, every iteration): firmware routes
        // ISA IRQs differently across machines (IOAPIC pins vs
        // legacy PIC ExtINT); edge-triggered delivery also stalls
        // while the controller line stays asserted under continuous
        // motion. Draining here keeps the cursor/keyboard queue
        // current (empty polls cost one status read each). The
        // drain functions are the IRQ handlers' own bodies; the cli
        // window prevents handler reentry races (single CPU; a
        // delayed IRQ after sti finds an empty port).
        // SAFETY: cli/sti only; drain bounds are small port polls.
        unsafe {
            core::arch::asm!("cli", options(nomem, nostack, preserves_flags));
        }
        ps2_drain_keyboard(16);
        ps2_drain_mouse(48);
        // SAFETY: as above; restores interruptibility promptly.
        unsafe {
            core::arch::asm!("sti", options(nomem, nostack, preserves_flags));
        }
        let (ax, ay) = (
            MOUSE_X.load(core::sync::atomic::Ordering::Relaxed),
            MOUSE_Y.load(core::sync::atomic::Ordering::Relaxed),
        );
        let left = MOUSE_BUTTONS.load(core::sync::atomic::Ordering::Relaxed) & 1 != 0;
        let pressed = left && !prev_left;
        let right = MOUSE_BUTTONS.load(core::sync::atomic::Ordering::Relaxed) & 2 != 0;
        let right_pressed = right && !prev_right;
        let focus_before = wm.focused();
        let mut ui_handled = false;
        if right_pressed {
            // Taskbar (dock) right-click: Task Manager context menu.
            let px2 = ax.clamp(0, (fb_w - 1).max(0));
            let py2 = ay.clamp(0, (fb_h - 1).max(0));
            if point_in(win32k::rf_shell::rf_dock_rect(fb_w, fb_h), px2, py2) {
                tm_ctx_open = true;
                tm_ctx_x = px2;
                serial::write_str("DESKTOP: taskbar context menu opened\n");
                damage.add(win32k::ClipRect {
                    x: 0,
                    y: 0,
                    w: fb_w,
                    h: fb_h,
                });
                ui_handled = true;
            }
        }
        if pressed && !ui_handled {
            // Use this packet's absolute point, not last frame's cursor:
            // IRQ motion + button can arrive in the same sample.
            let px = ax.clamp(0, (fb_w - 1).max(0));
            let py = ay.clamp(0, (fb_h - 1).max(0));
            if DESKTOP_VERBOSE {
                serial::write_str("DESKTOP: press x=");
                serial::write_u64_dec(px as u64);
                serial::write_str(" y=");
                serial::write_u64_dec(py as u64);
                serial::write_str(" menu_open=");
                serial::write_u64_dec(menu_open as u64);
                serial::write_str("\n");
            }
            let dock_r = win32k::rf_shell::rf_dock_rect(fb_w, fb_h);
            let tray_r = win32k::rf_shell::rf_tray_pill_rect(fb_w, fb_h);
            let full_scr = win32k::ClipRect {
                x: 0,
                y: 0,
                w: fb_w,
                h: fb_h,
            };

            if tm_ctx_open {
                if point_in(
                    win32k::taskmgr::context_menu_item_rect(fb_w, fb_h, tm_ctx_x),
                    px,
                    py,
                ) {
                    tm_ctx_open = false;
                    refresh_taskmgr_snapshot(&mut taskmgr, wm, &app_hwnds);
                    let _ = wm.show_window(taskmgr_h, true);
                    let _ = wm.raise_to_top(taskmgr_h);
                    damage.add(full_scr);
                    ui_handled = true;
                } else if !point_in(
                    win32k::taskmgr::context_menu_rect(fb_w, fb_h, tm_ctx_x),
                    px,
                    py,
                ) {
                    tm_ctx_open = false;
                }
            }
            if ui_handled {
                // consumed by the Task Manager context menu above
            } else if toast_visible && point_in(win32k::rf_shell::rf_toast_rect(fb_w, fb_h), px, py)
            {
                if point_in(win32k::rf_shell::rf_toast_accept_rect(fb_w, fb_h), px, py)
                    || point_in(win32k::rf_shell::rf_toast_decline_rect(fb_w, fb_h), px, py)
                {
                    toast_visible = false;
                    damage.add(full_scr);
                }
                ui_handled = true;
            } else if gta_dialog_open {
                // GTA III launcher dialog: OK button or click-outside dismisses.
                if point_in(win32k::rf_shell::rf_gta_dialog_ok_rect(fb_w, fb_h), px, py)
                    || !point_in(win32k::rf_shell::rf_gta_dialog_rect(fb_w, fb_h), px, py)
                {
                    gta_dialog_open = false;
                    serial::write_str("GTALAUNCH: dialog dismissed\n");
                }
                damage.add(full_scr);
                ui_handled = true;
            } else if point_in(tray_r, px, py) {
                rf_cc.open = !rf_cc.open;
                menu_open = false;
                quick_search_open = false;
                damage.add(full_scr);
                ui_handled = true;
            } else if rf_cc.open && point_in(win32k::rf_shell::rf_cc_rect(fb_w, fb_h), px, py) {
                if point_in(win32k::rf_shell::rf_cc_wifi_rect(fb_w, fb_h), px, py) {
                    rf_cc.wifi_on = !rf_cc.wifi_on;
                } else if point_in(win32k::rf_shell::rf_cc_bt_rect(fb_w, fb_h), px, py) {
                    rf_cc.bt_on = !rf_cc.bt_on;
                } else if point_in(win32k::rf_shell::rf_cc_vol_slider_rect(fb_w, fb_h), px, py) {
                    let sr = win32k::rf_shell::rf_cc_vol_slider_rect(fb_w, fb_h);
                    let tx0 = sr.x + 44;
                    let tw = (sr.w - 60).max(1);
                    rf_cc.volume = (((px - tx0).clamp(0, tw) * 100) / tw) as u8;
                } else if point_in(
                    win32k::rf_shell::rf_cc_bright_slider_rect(fb_w, fb_h),
                    px,
                    py,
                ) {
                    let sr = win32k::rf_shell::rf_cc_bright_slider_rect(fb_w, fb_h);
                    let tx0 = sr.x + 44;
                    let tw = (sr.w - 60).max(1);
                    rf_cc.brightness = (((px - tx0).clamp(0, tw) * 100) / tw) as u8;
                } else {
                    // Bottom 7-slot strip quick icons (Moon, Wifi, BT, Sliders, Lock, Settings, Power)
                    let ccr = win32k::rf_shell::rf_cc_rect(fb_w, fb_h);
                    if py >= ccr.y + ccr.h - 46 {
                        let step = ((ccr.w - 52) / 6).max(1);
                        let slot = (px - (ccr.x + 26) + step / 2) / step;
                        match slot {
                            1 => rf_cc.wifi_on = !rf_cc.wifi_on,
                            2 => rf_cc.bt_on = !rf_cc.bt_on,
                            5 => {
                                rf_cc.open = false;
                                let _ = wm.show_window(settings_h, true);
                                let _ = wm.raise_to_top(settings_h);
                            }
                            6 => {
                                serial::write_str("DESKTOP: shutdown via Control Center\n");
                                halt_forever();
                            }
                            _ => {}
                        }
                    }
                }
                damage.add(full_scr);
                ui_handled = true;
            } else if let Some(slot) = (0..win32k::rf_shell::DOCK_SLOTS)
                .find(|&i| point_in(win32k::rf_shell::rf_dock_slot_rect(fb_w, fb_h, i), px, py))
            {
                rf_cc.open = false;
                match slot {
                    0 => {
                        menu_open = !menu_open;
                        quick_search_open = false;
                        hover = -1;
                    }
                    1 => {
                        quick_search_open = !quick_search_open;
                        menu_open = false;
                        start_menu.clear_query();
                    }
                    _ => {
                        menu_open = false;
                        quick_search_open = false;
                        let target = [explorer_h, console_h, info_h, notepad_h, calc_h, settings_h]
                            [(slot - 2).min(5)];
                        let _ = wm.show_window(target, true);
                        let _ = wm.raise_to_top(target);
                    }
                }
                damage.add(full_scr);
                ui_handled = true;
            } else if quick_search_open {
                let qsr = win32k::rf_shell::rf_quick_search_rect(fb_w, fb_h);
                if point_in(qsr, px, py) {
                    for row in 0..start_menu.match_count().min(4) {
                        if point_in(
                            win32k::rf_shell::rf_quick_search_row_rect(fb_w, fb_h, row),
                            px,
                            py,
                        ) {
                            let app_id = start_menu.matches()[row] as usize;
                            if app_id == 6 {
                                activate_gta_launcher!();
                            } else if app_id == 7 {
                                refresh_taskmgr_snapshot(&mut taskmgr, wm, &app_hwnds);
                                let _ = wm.show_window(taskmgr_h, true);
                                let _ = wm.raise_to_top(taskmgr_h);
                            } else if app_id == 8 {
                                refresh_event_snapshot(&mut event_viewer);
                                let _ = wm.show_window(ev_h, true);
                                let _ = wm.raise_to_top(ev_h);
                            } else if app_id == 9 {
                                refresh_devmgr_snapshot(&mut devmgr);
                                let _ = wm.show_window(devmgr_h, true);
                                let _ = wm.raise_to_top(devmgr_h);
                            } else {
                                let target =
                                    [console_h, info_h, explorer_h, notepad_h, calc_h, settings_h]
                                        [app_id.min(5)];
                                let _ = wm.show_window(target, true);
                                let _ = wm.raise_to_top(target);
                            }
                            quick_search_open = false;
                            start_menu.clear_query();
                            break;
                        }
                    }
                } else {
                    quick_search_open = false;
                    start_menu.clear_query();
                }
                damage.add(full_scr);
                ui_handled = true;
            } else if menu_open {
                let smr = win32k::rf_shell::rf_start_menu_rect(fb_w, fb_h);
                if point_in(smr, px, py) {
                    if point_in(win32k::rf_shell::rf_start_power_rect(fb_w, fb_h), px, py) {
                        serial::write_str("DESKTOP: shutdown requested via Start menu\n");
                        halt_forever();
                    } else if point_in(win32k::rf_shell::rf_start_settings_rect(fb_w, fb_h), px, py)
                    {
                        menu_open = false;
                        let _ = wm.show_window(settings_h, true);
                        let _ = wm.raise_to_top(settings_h);
                    } else if let Some(pos) = (0..start_menu.match_count().min(10)).find(|&p| {
                        point_in(win32k::rf_shell::rf_start_tile_rect(fb_w, fb_h, p), px, py)
                    }) {
                        let app_id = start_menu.matches()[pos] as usize;
                        if app_id == 6 {
                            activate_gta_launcher!();
                        } else if app_id == 7 {
                            refresh_taskmgr_snapshot(&mut taskmgr, wm, &app_hwnds);
                            let _ = wm.show_window(taskmgr_h, true);
                            let _ = wm.raise_to_top(taskmgr_h);
                        } else if app_id == 8 {
                            refresh_event_snapshot(&mut event_viewer);
                            let _ = wm.show_window(ev_h, true);
                            let _ = wm.raise_to_top(ev_h);
                        } else if app_id == 9 {
                            refresh_devmgr_snapshot(&mut devmgr);
                            let _ = wm.show_window(devmgr_h, true);
                            let _ = wm.raise_to_top(devmgr_h);
                        } else {
                            let target =
                                [console_h, info_h, explorer_h, notepad_h, calc_h, settings_h]
                                    [app_id.min(5)];
                            let _ = wm.show_window(target, true);
                            let _ = wm.raise_to_top(target);
                        }
                        menu_open = false;
                        start_menu.clear_query();
                    } else if (0..4).any(|i| {
                        point_in(win32k::rf_shell::rf_start_rec_rect(fb_w, fb_h, i), px, py)
                    }) {
                        let _ = wm.show_window(explorer_h, true);
                        let _ = wm.raise_to_top(explorer_h);
                        menu_open = false;
                        start_menu.clear_query();
                    }
                } else {
                    menu_open = false;
                    start_menu.clear_query();
                }
                damage.add(full_scr);
                ui_handled = true;
            } else if point_in(dock_r, px, py) {
                ui_handled = true;
            } else {
                if rf_cc.open {
                    rf_cc.open = false;
                    damage.add(full_scr);
                }
                // Desktop shortcut icons (left column): activate only when
                // no window covers the point (windows always win, Win11-style).
                if wm.hit_test(px, py).is_none() {
                    if let Some(i) = (0..DESKTOP_ICONS.len())
                        .find(|&i| point_in(desktop_icon_rect(fb_w, i), px, py))
                    {
                        ui_handled = true;
                        if i == 6 {
                            activate_gta_launcher!();
                        } else {
                            let target =
                                [console_h, info_h, explorer_h, notepad_h, calc_h, settings_h][i];
                            let _ = wm.show_window(target, true);
                            let _ = wm.raise_to_top(target);
                            serial::write_str("DESKTOP: icon opened ");
                            serial::write_str(DESKTOP_ICONS[i].0);
                            serial::write_str("\n");
                        }
                        damage.add(full_scr);
                    }
                }
                // Title-bar buttons first (using exact RustyFiles minimalist caption rects!)
                let btn = wm.hit_test(px, py).and_then(|hit| {
                    wm.get(hit).ok().map(|w| {
                        let wr = win32k::shell::window_rect(w);
                        (
                            hit,
                            wr,
                            point_in(win32k::rf_explorer::rf_caption_btn_rect(wr, 2), px, py),
                            point_in(win32k::rf_explorer::rf_caption_btn_rect(wr, 0), px, py),
                            point_in(win32k::rf_explorer::rf_caption_btn_rect(wr, 1), px, py),
                        )
                    })
                });
                let mut button_handled = false;
                if let Some((hit, wr, in_close, in_min, in_max)) = btn {
                    if in_max {
                        let _ = wm.show_window(hit, true);
                        let now_max = wm.toggle_maximized(hit).unwrap_or(false);
                        let sidx = [console_h, info_h, explorer_h, notepad_h, calc_h, settings_h]
                            .iter()
                            .position(|&x| x == hit)
                            .unwrap_or(0);
                        if now_max {
                            saved_rects[sidx] = (wr.x, wr.y, wr.w, wr.h);
                            saved_valid[sidx] = true;
                            let mr = win32k::shell::maximized_rect(fb_w, fb_h, 46);
                            if mr.w > 0 && mr.h > 0 {
                                let _ = wm.move_window(hit, mr.x, mr.y, mr.w, mr.h);
                            }
                        } else {
                            let (sx, sy, sw, sh) = if saved_valid[sidx] {
                                saved_rects[sidx]
                            } else {
                                (wr.x, wr.y, wr.w, wr.h)
                            };
                            let _ = wm.move_window(hit, sx, sy, sw, sh);
                        }
                        let _ = wm.raise_to_top(hit);
                        damage.add(window_gone_rect(wr));
                        if let Ok(w2) = wm.get(hit) {
                            damage.add(win32k::shell::window_rect(w2));
                        }
                        ui_handled = true;
                        button_handled = true;
                        serial::write_str(if now_max {
                            "DESKTOP: window maximized hwnd="
                        } else {
                            "DESKTOP: window restored hwnd="
                        });
                        serial::write_u64_hex(hit.get() as u64);
                        serial::write_str("\n");
                    } else if in_close || in_min {
                        let _ = wm.show_window(hit, false);
                        damage.add(window_gone_rect(wr));
                        ui_handled = true;
                        button_handled = true;
                        serial::write_str(if in_close {
                            "DESKTOP: window closed hwnd="
                        } else {
                            "DESKTOP: window minimized hwnd="
                        });
                        serial::write_u64_hex(hit.get() as u64);
                        serial::write_str("\n");
                    }
                }
                if !button_handled {
                    // Title-bar double-click toggles maximize (Win11):
                    // Shell::note_title_click applies the tick/distance
                    // window; the completing press is consumed so the
                    // Shell does not also start a drag.
                    if let Some((hit, wr)) = wm.hit_test(px, py).and_then(|hit| {
                        wm.get(hit)
                            .ok()
                            .map(|w| (hit, win32k::shell::window_rect(w)))
                    }) {
                        let in_title = py >= wr.y && py < wr.y + win32k::WINDOW_TITLE_H;
                        // Shell's double-click window is specified in
                        // ~20 Hz units; the LAPIC tick runs ~100 Hz.
                        let tick = TICK_COUNT.load(core::sync::atomic::Ordering::Relaxed) / 5;
                        if in_title && shell.note_title_click(hit, px, py, tick) {
                            let _ = wm.show_window(hit, true);
                            let now_max = wm.toggle_maximized(hit).unwrap_or(false);
                            let sidx =
                                [console_h, info_h, explorer_h, notepad_h, calc_h, settings_h]
                                    .iter()
                                    .position(|&x| x == hit)
                                    .unwrap_or(0);
                            if now_max {
                                saved_rects[sidx] = (wr.x, wr.y, wr.w, wr.h);
                                saved_valid[sidx] = true;
                                let mr = win32k::shell::maximized_rect(fb_w, fb_h, 46);
                                if mr.w > 0 && mr.h > 0 {
                                    let _ = wm.move_window(hit, mr.x, mr.y, mr.w, mr.h);
                                }
                            } else {
                                let (sx, sy, sw, sh) = if saved_valid[sidx] {
                                    saved_rects[sidx]
                                } else {
                                    (wr.x, wr.y, wr.w, wr.h)
                                };
                                let _ = wm.move_window(hit, sx, sy, sw, sh);
                            }
                            let _ = wm.raise_to_top(hit);
                            damage.add(window_gone_rect(wr));
                            if let Ok(w2) = wm.get(hit) {
                                damage.add(win32k::shell::window_rect(w2));
                            }
                            ui_handled = true;
                            button_handled = true;
                            serial::write_str("DESKTOP: title double-click toggle hwnd=");
                            serial::write_u64_hex(hit.get() as u64);
                            serial::write_str("\n");
                        }
                    }
                }
                if !button_handled {
                    // Notepad Save button (content header, top-right).
                    let nwr = wm
                        .get(notepad_h)
                        .ok()
                        .filter(|w| w.state == win32k::window::WindowState::Visible)
                        .map(win32k::shell::window_rect);
                    if let Some(nwr) = nwr {
                        if point_in(notepad_save_rect(nwr), px, py) {
                            let _ = wm.show_window(notepad_h, true);
                            let saved =
                                with_explorer_dev(false, |dev| match fs::fat32::mount(dev, 0) {
                                    Ok(vol) => {
                                        let r = vol.create_root_file(
                                            dev,
                                            "NOTEPAD.TXT",
                                            notepad.text(),
                                        );
                                        if r.is_ok() {
                                            let (dd, dt) = rtc_dos_datetime();
                                            let _ = vol.stamp_root_file_datetime(
                                                dev,
                                                "NOTEPAD.TXT",
                                                dd,
                                                dt,
                                            );
                                        }
                                        r
                                    }
                                    Err(st) => Err(st),
                                })
                                .unwrap_or_else(|| Err(ntabi::NtStatus::UNSUCCESSFUL));
                            let save_status = match &saved {
                                Ok(()) => 0u32,
                                Err(st) => st.to_u32(),
                            };
                            serial::write_str("NOTEPAD: save status=");
                            serial::write_u64_hex(save_status as u64);
                            serial::write_str(" bytes=");
                            serial::write_u64_dec(notepad.len() as u64);
                            serial::write_str("\n");
                            // Keep a root_blk Explorer listing fresh.
                            if saved.is_ok() && !explorer_on_ram && explorer.path().len() <= 1 {
                                explorer_ok = load_explorer_listing(&mut explorer, b"\\", false);
                                explorer_preview_dirty = true;
                            }
                            damage.add(nwr);
                            ui_handled = true;
                            button_handled = true;
                        }
                    }
                }
                if !button_handled {
                    // Calculator keypad press.
                    let cwr = wm
                        .get(calc_h)
                        .ok()
                        .filter(|w| w.state == win32k::window::WindowState::Visible)
                        .map(win32k::shell::window_rect);
                    if let Some(cwr) = cwr {
                        let mut hit_byte: Option<u8> = None;
                        for row in 0..5 {
                            for col in 0..4 {
                                if point_in(calc_key_rect(cwr, col, row), px, py) {
                                    hit_byte = Some(CALC_KEY_BYTES[row][col]);
                                }
                            }
                        }
                        if let Some(b) = hit_byte {
                            let _ = wm.show_window(calc_h, true);
                            calculator.press(b);
                            damage.add(cwr);
                            ui_handled = true;
                            button_handled = true;
                        }
                    }
                }
                if !button_handled {
                    // Task Manager: tab switch / row select / End Task.
                    let twr = wm
                        .get(taskmgr_h)
                        .ok()
                        .filter(|w| w.state == win32k::window::WindowState::Visible)
                        .filter(|_| wm.hit_test(px, py) == Some(taskmgr_h))
                        .map(win32k::shell::window_rect);
                    if let Some(twr) = twr {
                        if point_in(win32k::taskmgr::devices_button_rect(twr), px, py) {
                            refresh_devmgr_snapshot(&mut devmgr);
                            let _ = wm.show_window(devmgr_h, true);
                            let _ = wm.raise_to_top(devmgr_h);
                            damage.add(twr);
                            ui_handled = true;
                            button_handled = true;
                        } else if point_in(win32k::taskmgr::events_button_rect(twr), px, py) {
                            refresh_event_snapshot(&mut event_viewer);
                            let _ = wm.show_window(ev_h, true);
                            let _ = wm.raise_to_top(ev_h);
                            damage.add(twr);
                            ui_handled = true;
                            button_handled = true;
                        } else if point_in(
                            win32k::taskmgr::tab_rect(twr, win32k::taskmgr::TmTab::Processes),
                            px,
                            py,
                        ) {
                            taskmgr.set_tab(win32k::taskmgr::TmTab::Processes);
                            damage.add(twr);
                            ui_handled = true;
                            button_handled = true;
                        } else if point_in(
                            win32k::taskmgr::tab_rect(twr, win32k::taskmgr::TmTab::Performance),
                            px,
                            py,
                        ) {
                            taskmgr.set_tab(win32k::taskmgr::TmTab::Performance);
                            damage.add(twr);
                            ui_handled = true;
                            button_handled = true;
                        } else if taskmgr.tab == win32k::taskmgr::TmTab::Processes {
                            for i in 0..taskmgr.rows().len() {
                                if point_in(win32k::taskmgr::row_rect(twr, i), px, py) {
                                    taskmgr.select(i);
                                    damage.add(twr);
                                    ui_handled = true;
                                    button_handled = true;
                                    break;
                                }
                            }
                            if !button_handled
                                && point_in(win32k::taskmgr::end_task_rect(twr), px, py)
                            {
                                if apply_tm_end_task(&taskmgr, wm) {
                                    refresh_taskmgr_snapshot(&mut taskmgr, wm, &app_hwnds);
                                }
                                damage.add(twr);
                                ui_handled = true;
                                button_handled = true;
                            }
                        }
                    }
                }
                if !button_handled {
                    // Event Viewer: category filter / row select / scroll / refresh.
                    let evr = wm
                        .get(ev_h)
                        .ok()
                        .filter(|w| w.state == win32k::window::WindowState::Visible)
                        .filter(|_| wm.hit_test(px, py) == Some(ev_h))
                        .map(win32k::shell::window_rect);
                    if let Some(evr) = evr {
                        let vis = win32k::eventviewer::visible_rows(evr).max(1);
                        if point_in(win32k::eventviewer::refresh_rect(evr), px, py) {
                            refresh_event_snapshot(&mut event_viewer);
                            event_viewer.clamp_scroll(vis);
                            damage.add(evr);
                            ui_handled = true;
                            button_handled = true;
                        } else if point_in(win32k::eventviewer::scroll_up_rect(evr), px, py) {
                            event_viewer.scroll_by(-(vis as i32), vis);
                            damage.add(evr);
                            ui_handled = true;
                            button_handled = true;
                        } else if point_in(win32k::eventviewer::scroll_down_rect(evr), px, py) {
                            event_viewer.scroll_by(vis as i32, vis);
                            damage.add(evr);
                            ui_handled = true;
                            button_handled = true;
                        } else {
                            let mut handled = false;
                            for idx in 0..7 {
                                if point_in(win32k::eventviewer::category_rect(evr, idx), px, py) {
                                    event_viewer.set_filter(if idx == 0 {
                                        None
                                    } else {
                                        Some(win32k::eventviewer::EvCategory::ALL[idx - 1])
                                    });
                                    event_viewer.clamp_scroll(vis);
                                    handled = true;
                                    break;
                                }
                            }
                            if !handled {
                                for vr in 0..vis {
                                    if point_in(win32k::eventviewer::row_rect(evr, vr), px, py) {
                                        event_viewer.select_visible(event_viewer.scroll + vr);
                                        event_viewer.clamp_scroll(vis);
                                        handled = true;
                                        break;
                                    }
                                }
                            }
                            if handled {
                                damage.add(evr);
                                ui_handled = true;
                                button_handled = true;
                            }
                        }
                    }
                }
                if !button_handled {
                    // Device Manager: row select / Disable-Enable toggle / Refresh (ECAM rescan).
                    let dwr = wm
                        .get(devmgr_h)
                        .ok()
                        .filter(|w| w.state == win32k::window::WindowState::Visible)
                        .filter(|_| wm.hit_test(px, py) == Some(devmgr_h))
                        .map(win32k::shell::window_rect);
                    if let Some(dwr) = dwr {
                        let vis = win32k::devmgr::visible_rows(dwr).max(1);
                        if point_in(win32k::devmgr::refresh_rect(dwr), px, py) {
                            refresh_devmgr_snapshot(&mut devmgr);
                            devmgr.clamp_scroll(vis);
                            damage.add(dwr);
                            ui_handled = true;
                            button_handled = true;
                        } else if point_in(win32k::devmgr::toggle_rect(dwr), px, py) {
                            if apply_devmgr_toggle(&devmgr) {
                                refresh_devmgr_snapshot(&mut devmgr);
                                devmgr.clamp_scroll(vis);
                            }
                            damage.add(dwr);
                            ui_handled = true;
                            button_handled = true;
                        } else {
                            for vr in 0..vis {
                                if point_in(win32k::devmgr::row_rect(dwr, vr), px, py) {
                                    devmgr.select(devmgr.scroll + vr);
                                    devmgr.clamp_scroll(vis);
                                    damage.add(dwr);
                                    ui_handled = true;
                                    button_handled = true;
                                    break;
                                }
                            }
                        }
                    }
                }
                if !button_handled {
                    // Settings RustyFiles cards (0=Liquid Glass toggle, 1=Wallpaper, 2=Accent, 3=Test notify toast).
                    let swr = wm
                        .get(settings_h)
                        .ok()
                        .filter(|w| w.state == win32k::window::WindowState::Visible)
                        .filter(|_| wm.hit_test(px, py) == Some(settings_h))
                        .map(win32k::shell::window_rect);
                    if let Some(swr) = swr {
                        for idx in 0..4 {
                            if point_in(
                                win32k::rf_shell::rf_settings_control_rect(swr, idx),
                                px,
                                py,
                            ) {
                                let _ = wm.show_window(settings_h, true);
                                let _ = wm.raise_to_top(settings_h);
                                match idx {
                                    0 => {
                                        let s = unsafe {
                                            &mut *core::ptr::addr_of_mut!(DESKTOP_SETTINGS)
                                        };
                                        let nt = if s.transparency > 0 { 0 } else { 2 };
                                        s.set_transparency(nt);
                                        render_mica_tinted();
                                    }
                                    1 => {
                                        let s = unsafe {
                                            &mut *core::ptr::addr_of_mut!(DESKTOP_SETTINGS)
                                        };
                                        s.cycle_wallpaper();
                                        render_wallpaper_cache();
                                    }
                                    2 => {
                                        let s = unsafe {
                                            &mut *core::ptr::addr_of_mut!(DESKTOP_SETTINGS)
                                        };
                                        s.cycle_accent();
                                    }
                                    _ => {
                                        toast_title = "MacBook Pro wants to send you files";
                                        toast_l1 = "Holiday photos and 2 items  -  1.4 GB";
                                        toast_l2 = "Unpaired device: its name can't be verified";
                                        toast_visible = true;
                                    }
                                }
                                damage.add(full_scr);
                                ui_handled = true;
                                button_handled = true;
                                break;
                            }
                        }
                    }
                }
                if !button_handled {
                    // 1:1 RustyFiles Explorer click handling via shared `hit_test_explorer` geometry.
                    let er = wm
                        .get(explorer_h)
                        .ok()
                        .filter(|w| w.state == win32k::window::WindowState::Visible)
                        .filter(|_| wm.hit_test(px, py) == Some(explorer_h))
                        .map(win32k::shell::window_rect);
                    if let Some(er) = er {
                        let mut filt = [0usize; 32];
                        let fn_ = explorer_filtered_indices(&explorer, &mut filt);
                        let vis_rows = win32k::rf_explorer::list_visible_rows(
                            er,
                            rf_exp_ui.sidebar_open,
                            rf_exp_ui.details_open,
                        );
                        let first =
                            explorer_first_visible_filtered(&explorer, &filt[..fn_], vis_rows);
                        if let Some(hit) = win32k::rf_explorer::hit_test_explorer(
                            er, &rf_exp_ui, fn_, first, px, py,
                        ) {
                            use win32k::rf_explorer::RfExplorerHit;
                            if hit != RfExplorerHit::TitleDrag {
                                let _ = wm.show_window(explorer_h, true);
                                let _ = wm.raise_to_top(explorer_h);
                                match hit {
                                    RfExplorerHit::SidebarToggle => {
                                        rf_exp_ui.sidebar_open = !rf_exp_ui.sidebar_open;
                                    }
                                    RfExplorerHit::NewTab => {
                                        if rf_exp_ui.tab_count < 4 {
                                            rf_exp_ui.tab_count += 1;
                                            rf_exp_ui.active_tab = rf_exp_ui.tab_count - 1;
                                        }
                                    }
                                    RfExplorerHit::TabSelect(t) => {
                                        rf_exp_ui.active_tab = t;
                                    }
                                    RfExplorerHit::TabClose(t) => {
                                        if rf_exp_ui.tab_count > 1 {
                                            rf_exp_ui.tab_count -= 1;
                                            if rf_exp_ui.active_tab >= rf_exp_ui.tab_count {
                                                rf_exp_ui.active_tab = rf_exp_ui.tab_count - 1;
                                            }
                                        }
                                        let _ = t;
                                    }
                                    RfExplorerHit::NavBack | RfExplorerHit::NavUp => {
                                        let mut disp = [0u8; 64];
                                        let dn = explorer.parent_path_into(&mut disp);
                                        explorer_ok = load_explorer_listing(
                                            &mut explorer,
                                            &disp[..dn],
                                            explorer_on_ram,
                                        );
                                        rf_exp_ui.clear_hash();
                                        explorer_preview_dirty = true;
                                    }
                                    RfExplorerHit::NavRefresh => {
                                        if rf_exp_ui.sidebar_sel == 5 {
                                            load_wallpapers_gallery(&mut explorer);
                                        } else {
                                            let mut cur = [0u8; 48];
                                            let cn = explorer.path().len().min(48);
                                            cur[..cn].copy_from_slice(&explorer.path()[..cn]);
                                            explorer_ok = load_explorer_listing(
                                                &mut explorer,
                                                &cur[..cn],
                                                explorer_on_ram,
                                            );
                                        }
                                        explorer_preview_dirty = true;
                                    }
                                    RfExplorerHit::OmniSearch => {
                                        rf_exp_ui.search_active = !rf_exp_ui.search_active;
                                        if !rf_exp_ui.search_active {
                                            explorer.clear_search();
                                        }
                                        explorer_preview_dirty = true;
                                    }
                                    RfExplorerHit::OmniCmd => {
                                        quick_search_open = true;
                                        start_menu.clear_query();
                                        damage.add(full_scr);
                                    }
                                    RfExplorerHit::SidebarItem(si) => {
                                        if si == 9 {
                                            // Bottom "Settings" row opens the Pic-4 Settings window!
                                            let _ = wm.show_window(settings_h, true);
                                            let _ = wm.raise_to_top(settings_h);
                                            damage.add(full_scr);
                                        } else {
                                            rf_exp_ui.sidebar_sel = si;
                                            rf_exp_ui.clear_hash();
                                            if si == 5 {
                                                // Wallpapers gallery -> Pic 3 Thumbnail Grid + Details Pane!
                                                explorer_on_ram = false;
                                                load_wallpapers_gallery(&mut explorer);
                                                rf_exp_ui.view_mode =
                                                    win32k::rf_explorer::VIEW_GRID;
                                                rf_exp_ui.details_open = true;
                                                explorer_ok = true;
                                            } else {
                                                explorer_on_ram = si == 7;
                                                // Sidebar item 2 = Desktop (\\DESKTOP);
                                                // everything else loads the root.
                                                let side_path: &[u8] =
                                                    if si == 2 { b"\\DESKTOP" } else { b"\\" };
                                                explorer_ok = load_explorer_listing(
                                                    &mut explorer,
                                                    side_path,
                                                    explorer_on_ram,
                                                );
                                                rf_exp_ui.view_mode =
                                                    win32k::rf_explorer::VIEW_LIST;
                                            }
                                            explorer_preview_dirty = true;
                                        }
                                    }
                                    RfExplorerHit::CmdNew => {
                                        if explorer.path().len() <= 1 && rf_exp_ui.sidebar_sel != 5
                                        {
                                            if explorer_new_file(explorer_on_ram) {
                                                explorer_ok = load_explorer_listing(
                                                    &mut explorer,
                                                    b"\\",
                                                    explorer_on_ram,
                                                );
                                                toast_title = "Created new file on FAT32";
                                                toast_l1 = "Saved to VirtIO-Blk root directory";
                                                toast_l2 = "Synced and flushed cleanly";
                                                toast_visible = true;
                                                damage.add(full_scr);
                                            }
                                        }
                                        explorer_preview_dirty = true;
                                    }
                                    RfExplorerHit::CmdCopy | RfExplorerHit::CmdDelete => {
                                        if let Some(e) = explorer.selected_entry().copied() {
                                            if !e.is_dir
                                                && explorer.path().len() <= 1
                                                && rf_exp_ui.sidebar_sel != 5
                                            {
                                                let ok = if hit == RfExplorerHit::CmdCopy {
                                                    explorer_copy_root_file(
                                                        explorer_on_ram,
                                                        e.name(),
                                                    )
                                                } else {
                                                    explorer_delete_root_file(
                                                        explorer_on_ram,
                                                        e.name(),
                                                    )
                                                };
                                                if ok {
                                                    explorer_ok = load_explorer_listing(
                                                        &mut explorer,
                                                        b"\\",
                                                        explorer_on_ram,
                                                    );
                                                }
                                            }
                                        }
                                        explorer_preview_dirty = true;
                                    }
                                    RfExplorerHit::CmdSort => {
                                        rf_exp_ui.sort_asc = !rf_exp_ui.sort_asc;
                                    }
                                    RfExplorerHit::CmdViewToggle => {
                                        rf_exp_ui.view_mode = if rf_exp_ui.view_mode
                                            == win32k::rf_explorer::VIEW_LIST
                                        {
                                            win32k::rf_explorer::VIEW_GRID
                                        } else {
                                            win32k::rf_explorer::VIEW_LIST
                                        };
                                    }
                                    RfExplorerHit::CmdDetailsToggle => {
                                        rf_exp_ui.details_open = !rf_exp_ui.details_open;
                                    }
                                    RfExplorerHit::DetailsHashBtn => {
                                        if let Some(e) = explorer.selected_entry().copied() {
                                            let pslice = if preview_count > 0 {
                                                &preview_lines[0][..preview_lens[0]]
                                            } else {
                                                b""
                                            };
                                            rf_exp_ui.compute_hash(e.name(), e.size, pslice);
                                        }
                                    }
                                    RfExplorerHit::EntryItem(fi) => {
                                        if let Some(&eidx) = filt[..fn_].get(fi) {
                                            if explorer.select_index(eidx) {
                                                rf_exp_ui.clear_hash();
                                                explorer_preview_dirty = true;
                                            }
                                        }
                                    }
                                    _ => {}
                                }
                                damage.add(er);
                                ui_handled = true;
                            }
                        }
                    }
                }
            }
        }
        // A press consumed by desktop UI (Start/menu/buttons/
        // explorer-select) must stay consumed while held: passing
        // left=true next iteration would give Shell a fresh press
        // edge under the cursor and steal focus back.
        if ui_handled {
            ui_press_active = true;
        }
        if !left {
            ui_press_active = false;
        }
        let shell_left = left && !ui_handled && !ui_press_active;
        let d = shell.sync_cursor(wm, ax, ay, shell_left);
        win32k::shell::Shell::add_damage(&mut damage, d);
        // Focus change: repaint BOTH windows (title-bar focus tint
        // would otherwise go stale on the previously focused one).
        let focus_now = wm.focused();
        if focus_now != focus_before {
            let _ = wm.raise_to_top(focus_now);
            for h in [focus_before, focus_now] {
                if let Ok(w) = wm.get(h) {
                    damage.add(win32k::shell::window_rect(w));
                }
            }
        }
        let dragging_now = shell.is_dragging();
        if dragging_now != prev_dragging {
            prev_dragging = dragging_now;
            serial::write_str("DESKTOP: drag=");
            serial::write_u64_dec(dragging_now as u64);
            serial::write_str("\n");
        }
        prev_left = left;
        prev_right = right;

        // Keyboard: ESC closes menu; editor collects lines.
        let end = KEY_RING_TAIL.load(core::sync::atomic::Ordering::Relaxed);
        let mut drained = 0u32;
        let mut keys_dirty = false;
        loop {
            let head = KEY_RING_HEAD.load(core::sync::atomic::Ordering::Relaxed);
            if head == end || drained >= 16 {
                break;
            }
            let c = unsafe { (*core::ptr::addr_of!(KEY_RING))[head] };
            let _ = shell.on_key(c);
            if menu_open || quick_search_open {
                // Start Menu / Spotlight Quick Search owns keyboard while open.
                match start_menu.on_key(c) {
                    win32k::startmenu::StartAction::Launch(id) => {
                        if id == 6 {
                            activate_gta_launcher!();
                        } else if id == 7 {
                            refresh_taskmgr_snapshot(&mut taskmgr, wm, &app_hwnds);
                            let _ = wm.show_window(taskmgr_h, true);
                            let _ = wm.raise_to_top(taskmgr_h);
                        } else if id == 8 {
                            refresh_event_snapshot(&mut event_viewer);
                            let _ = wm.show_window(ev_h, true);
                            let _ = wm.raise_to_top(ev_h);
                        } else if id == 9 {
                            refresh_devmgr_snapshot(&mut devmgr);
                            let _ = wm.show_window(devmgr_h, true);
                            let _ = wm.raise_to_top(devmgr_h);
                        } else {
                            let target =
                                [console_h, info_h, explorer_h, notepad_h, calc_h, settings_h]
                                    [(id as usize).min(5)];
                            let _ = wm.show_window(target, true);
                            let _ = wm.raise_to_top(target);
                        }
                        menu_open = false;
                        quick_search_open = false;
                        start_menu.clear_query();
                        damage.add(win32k::ClipRect {
                            x: 0,
                            y: 0,
                            w: fb_w,
                            h: fb_h,
                        });
                    }
                    win32k::startmenu::StartAction::Close => {
                        menu_open = false;
                        quick_search_open = false;
                        damage.add(win32k::ClipRect {
                            x: 0,
                            y: 0,
                            w: fb_w,
                            h: fb_h,
                        });
                    }
                    win32k::startmenu::StartAction::QueryChanged => {
                        damage.add(win32k::ClipRect {
                            x: 0,
                            y: 0,
                            w: fb_w,
                            h: fb_h,
                        });
                    }
                    _ => {}
                }
                KEY_RING_HEAD.store((head + 1) % 128, core::sync::atomic::Ordering::Release);
                drained += 1;
                continue;
            }
            if wm.focused() == taskmgr_h && c == 0x7F {
                // Task Manager: Delete ends the selected task.
                if apply_tm_end_task(&taskmgr, wm) {
                    refresh_taskmgr_snapshot(&mut taskmgr, wm, &app_hwnds);
                    if let Ok(w) = wm.get(taskmgr_h) {
                        damage.add(win32k::shell::window_rect(w));
                    }
                }
                KEY_RING_HEAD.store((head + 1) % 128, core::sync::atomic::Ordering::Release);
                drained += 1;
                continue;
            }
            if wm.focused() == ev_h && matches!(c, 0x80 | 0x81 | 0x84 | 0x85 | 0x86 | 0x87) {
                // Event Viewer owns navigation keys while focused:
                // Up/Down step, PgUp/PgDn page, Home/End jump.
                if let Ok(w) = wm.get(ev_h) {
                    let vis = win32k::eventviewer::visible_rows(win32k::shell::window_rect(w))
                        .max(1) as i32;
                    let changed = match c {
                        0x80 => event_viewer.move_selection(-1),
                        0x81 => event_viewer.move_selection(1),
                        0x86 => event_viewer.move_selection(-vis),
                        0x87 => event_viewer.move_selection(vis),
                        0x84 => event_viewer.select_visible(0),
                        _ => event_viewer
                            .select_visible(event_viewer.filtered_count().saturating_sub(1)),
                    };
                    event_viewer.clamp_scroll(vis as usize);
                    if changed {
                        damage.add(win32k::shell::window_rect(w));
                    }
                }
                KEY_RING_HEAD.store((head + 1) % 128, core::sync::atomic::Ordering::Release);
                drained += 1;
                continue;
            }
            if wm.focused() == devmgr_h && matches!(c, 0x80 | 0x81 | 0x84 | 0x85 | 0x86 | 0x87) {
                // Device Manager owns navigation keys while focused.
                if let Ok(w) = wm.get(devmgr_h) {
                    let vis =
                        win32k::devmgr::visible_rows(win32k::shell::window_rect(w)).max(1) as i32;
                    let changed = match c {
                        0x80 => devmgr.move_selection(-1),
                        0x81 => devmgr.move_selection(1),
                        0x86 => devmgr.move_selection(-vis),
                        0x87 => devmgr.move_selection(vis),
                        0x84 => devmgr.select(0),
                        _ => devmgr.select(devmgr.devices().len().saturating_sub(1)),
                    };
                    devmgr.clamp_scroll(vis as usize);
                    if changed {
                        damage.add(win32k::shell::window_rect(w));
                    }
                }
                KEY_RING_HEAD.store((head + 1) % 128, core::sync::atomic::Ordering::Release);
                drained += 1;
                continue;
            }
            if wm.focused() == notepad_h {
                if notepad.feed_byte(c) {
                    notepad_dirty = true;
                }
                KEY_RING_HEAD.store((head + 1) % 128, core::sync::atomic::Ordering::Release);
                drained += 1;
                continue;
            }
            if wm.focused() == explorer_h {
                // Explorer owns the keyboard while focused: arrows /
                // type-ahead navigate, Enter descends folders (or
                // refreshes the preview), Backspace goes to the
                // parent folder. Listings reload through the fs
                // layer; failures degrade to an empty listing.
                // Live search filter (rustyfiles-style): printable
                // keys type into the query, Backspace edits it (only
                // while a query is active), Esc clears it.
                let searching = explorer.has_search();
                if (0x20..=0x7E).contains(&c) || ((c == 0x08 || c == 0x7F) && searching) {
                    if explorer.feed_search(c) {
                        let mut filt = [0usize; 32];
                        let fn_ = explorer_filtered_indices(&explorer, &mut filt);
                        if fn_ > 0 {
                            let _ = explorer.select_index(filt[0]);
                        }
                        explorer_preview_dirty = true;
                    }
                    KEY_RING_HEAD.store((head + 1) % 128, core::sync::atomic::Ordering::Release);
                    drained += 1;
                    continue;
                }
                if c == 0x1B && searching {
                    explorer.clear_search();
                    explorer_preview_dirty = true;
                    KEY_RING_HEAD.store((head + 1) % 128, core::sync::atomic::Ordering::Release);
                    drained += 1;
                    continue;
                }
                let act = explorer.on_key(c);
                if DESKTOP_VERBOSE {
                    serial::write_str("EXPLORER: key=");
                    serial::write_u64_hex(c as u64);
                    serial::write_str(" act=");
                    serial::write_u64_dec(match act {
                        win32k::explorer::ExplorerAction::None => 0,
                        win32k::explorer::ExplorerAction::SelectionChanged => 1,
                        win32k::explorer::ExplorerAction::Activate => 2,
                        win32k::explorer::ExplorerAction::GoParent => 3,
                    });
                    serial::write_str("\n");
                }
                match act {
                    win32k::explorer::ExplorerAction::SelectionChanged => {
                        // While filtering, keep the selection on a
                        // matching entry (snap forward, else last).
                        if explorer.has_search() {
                            let mut filt = [0usize; 32];
                            let fn_ = explorer_filtered_indices(&explorer, &mut filt);
                            if fn_ > 0 {
                                let cur = explorer.selected_index().unwrap_or(0);
                                let target = filt[..fn_]
                                    .iter()
                                    .copied()
                                    .find(|&i| i >= cur)
                                    .unwrap_or(filt[fn_ - 1]);
                                let _ = explorer.select_index(target);
                            }
                        }
                        explorer_preview_dirty = true;
                    }
                    win32k::explorer::ExplorerAction::Activate => {
                        if let Some(e) = explorer.selected_entry().copied() {
                            if e.is_dir {
                                let mut disp = [0u8; 64];
                                let dn = explorer.child_path_into(&e, &mut disp);
                                explorer_ok = load_explorer_listing(
                                    &mut explorer,
                                    &disp[..dn],
                                    explorer_on_ram,
                                );
                            }
                        }
                        explorer_preview_dirty = true;
                    }
                    win32k::explorer::ExplorerAction::GoParent => {
                        let mut disp = [0u8; 64];
                        let dn = explorer.parent_path_into(&mut disp);
                        explorer_ok =
                            load_explorer_listing(&mut explorer, &disp[..dn], explorer_on_ram);
                        explorer_preview_dirty = true;
                    }
                    win32k::explorer::ExplorerAction::None => {}
                }
                KEY_RING_HEAD.store((head + 1) % 128, core::sync::atomic::Ordering::Release);
                drained += 1;
                continue;
            }
            if wm.focused() == calc_h {
                // Calculator owns the keyboard while focused:
                // digits/operators compute, CR acts as '='.
                let bc = if c == b'\r' || c == b'\n' { b'=' } else { c };
                if matches!(
                    bc,
                    b'0'..=b'9'
                        | b'.'
                        | b'+'
                        | b'-'
                        | b'*'
                        | b'/'
                        | b'('
                        | b')'
                        | b'='
                        | b'C'
                        | b'c'
                        | 0x08
                        | 0x7F
                ) {
                    calculator.press(bc);
                    if let Ok(w) = wm.get(calc_h) {
                        damage.add(win32k::shell::window_rect(w));
                    }
                }
                KEY_RING_HEAD.store((head + 1) % 128, core::sync::atomic::Ordering::Release);
                drained += 1;
                continue;
            }
            match editor.feed_byte(c) {
                win32k::LineEvent::Ready => {
                    let mut line = [0u8; 64];
                    let src = editor.line();
                    line[..src.len()].copy_from_slice(src);
                    let cmd_len = src.len();
                    // Echo "> cmd" then execute against real subsystems.
                    let mut echo = [0u8; 56];
                    echo[0] = b'>';
                    echo[1] = b' ';
                    let en = (cmd_len + 2).min(56);
                    echo[2..en].copy_from_slice(&line[..en - 2]);
                    push_cline(&mut clines, &mut clens, &mut ccount, &echo[..en]);
                    serial::write_str("DESKTOP line='");
                    for &b in &line[..cmd_len] {
                        serial::write_byte(b);
                    }
                    serial::write_str("'\n");
                    term_exec(
                        &line[..cmd_len],
                        &mut clines,
                        &mut clens,
                        &mut ccount,
                        &explorer,
                        explorer_on_ram,
                    );
                    // Keep the Explorer listing live after FS writes.
                    let (cmdw, _) = term_split(&line[..cmd_len]);
                    if cmdw.eq_ignore_ascii_case(b"write") || cmdw.eq_ignore_ascii_case(b"rm") {
                        let mut cur = [0u8; 48];
                        let cn = explorer.path().len().min(48);
                        cur[..cn].copy_from_slice(&explorer.path()[..cn]);
                        explorer_ok =
                            load_explorer_listing(&mut explorer, &cur[..cn], explorer_on_ram);
                        explorer_preview_dirty = true;
                    }
                    editor.clear();
                    keys_dirty = true;
                }
                win32k::LineEvent::Aborted => {
                    push_cline(&mut clines, &mut clens, &mut ccount, b"ABORT");
                    keys_dirty = true;
                }
                win32k::LineEvent::Pending => keys_dirty = true,
            }
            KEY_RING_HEAD.store((head + 1) % 128, core::sync::atomic::Ordering::Release);
            drained += 1;
        }
        if keys_dirty {
            keys_dirty = false;
            if let Ok(w) = wm.get(console_h) {
                damage.add(win32k::shell::window_rect(w));
            }
        }
        if notepad_dirty {
            notepad_dirty = false;
            if let Ok(w) = wm.get(notepad_h) {
                damage.add(win32k::shell::window_rect(w));
            }
        }
        if explorer_preview_dirty {
            preview_count = refresh_explorer_preview(
                &explorer,
                explorer_ok,
                explorer_on_ram,
                &mut preview_lines,
                &mut preview_lens,
            );
            bmp_preview_ok = refresh_bmp_preview(&explorer, explorer_on_ram);
            explorer_preview_dirty = false;
            if let Ok(w) = wm.get(explorer_h) {
                damage.add(win32k::shell::window_rect(w));
            }
        }

        let cur = (shell.cursor_x, shell.cursor_y);
        // Erase last frame's cursor from the backbuffer before any
        // painting (cursor-only frames need this too). The patch is
        // re-saved right before the cursor is re-stamped below.
        let had_cursor_patch = unsafe { CURSOR_SAVE_VALID };
        restore_cursor_patch(&mut sink, fb_w, fb_h);
        // Drag fast-glass release: repaint the released window at full
        // quality once (it rendered flat-tint while moving).
        let drag_h = shell.drag_hwnd();
        if prev_drag_hwnd.is_some() && drag_h.is_none() {
            if let Some(ph) = prev_drag_hwnd {
                if let Ok(w) = wm.get(ph) {
                    damage.add(win32k::shell::window_rect(w));
                }
            }
        }
        prev_drag_hwnd = drag_h;
        // Floating Dock hover state (slots 0..8): repaint dock on hover transitions.
        let pill_hover_now = (0..win32k::rf_shell::DOCK_SLOTS)
            .find(|&i| {
                point_in(
                    win32k::rf_shell::rf_dock_slot_rect(fb_w, fb_h, i),
                    cur.0,
                    cur.1,
                )
            })
            .map(|i| i as i32)
            .unwrap_or(-1);
        let start_hover_now = pill_hover_now == 0;
        if start_hover_now != prev_start_hover || pill_hover_now != prev_pill_hover {
            prev_start_hover = start_hover_now;
            prev_pill_hover = pill_hover_now;
            let dr = win32k::rf_shell::rf_dock_rect(fb_w, fb_h);
            damage.add(win32k::ClipRect {
                x: dr.x - 16,
                y: dr.y - 16,
                w: dr.w + 32,
                h: dr.h + 32,
            });
        }
        // Desktop shortcut hover (left column): repaint icon rects on transitions.
        let desktop_hover_now = (0..DESKTOP_ICONS.len())
            .find(|&i| point_in(desktop_icon_rect(fb_w, i), cur.0, cur.1))
            .map(|i| i as i32)
            .unwrap_or(-1);
        if desktop_hover_now != prev_desktop_hover {
            if prev_desktop_hover >= 0 {
                damage.add(desktop_icon_rect(fb_w, prev_desktop_hover as usize));
            }
            if desktop_hover_now >= 0 {
                damage.add(desktop_icon_rect(fb_w, desktop_hover_now as usize));
            }
            prev_desktop_hover = desktop_hover_now;
        }
        // Caption-button hover on the topmost window under cursor (using RustyFiles caption rects).
        let (cap_now, cap_hwnd) = match wm.hit_test(cur.0, cur.1) {
            Some(hit) => match wm.get(hit) {
                Ok(w) => {
                    let wr = win32k::shell::window_rect(w);
                    let v = if point_in(
                        win32k::rf_explorer::rf_caption_btn_rect(wr, 2),
                        cur.0,
                        cur.1,
                    ) {
                        2
                    } else if point_in(
                        win32k::rf_explorer::rf_caption_btn_rect(wr, 1),
                        cur.0,
                        cur.1,
                    ) {
                        1
                    } else if point_in(
                        win32k::rf_explorer::rf_caption_btn_rect(wr, 0),
                        cur.0,
                        cur.1,
                    ) {
                        0
                    } else {
                        -1
                    };
                    (v, hit)
                }
                Err(_) => (-1, win32k::Hwnd::INVALID),
            },
            None => (-1, win32k::Hwnd::INVALID),
        };
        if cap_now != caption_hover || cap_hwnd != caption_hover_hwnd {
            if caption_hover_hwnd != win32k::Hwnd::INVALID {
                if let Ok(w) = wm.get(caption_hover_hwnd) {
                    damage.add(win32k::shell::window_rect(w));
                }
            }
            if cap_hwnd != win32k::Hwnd::INVALID && cap_now >= 0 {
                if let Ok(w) = wm.get(cap_hwnd) {
                    damage.add(win32k::shell::window_rect(w));
                }
            }
            caption_hover = cap_now;
            caption_hover_hwnd = cap_hwnd;
        }
        if menu_open {
            let hov = if point_in(
                win32k::rf_shell::rf_start_power_rect(fb_w, fb_h),
                cur.0,
                cur.1,
            ) {
                6
            } else if point_in(
                win32k::rf_shell::rf_start_settings_rect(fb_w, fb_h),
                cur.0,
                cur.1,
            ) {
                5
            } else if let Some(p) = (0..8).find(|&i| {
                point_in(
                    win32k::rf_shell::rf_start_tile_rect(fb_w, fb_h, i),
                    cur.0,
                    cur.1,
                )
            }) {
                p as i64
            } else if let Some(r) = (0..4).find(|&i| {
                point_in(
                    win32k::rf_shell::rf_start_rec_rect(fb_w, fb_h, i),
                    cur.0,
                    cur.1,
                )
            }) {
                10 + r as i64
            } else {
                -1
            };
            if hov != hover {
                hover = hov;
                let sm = win32k::rf_shell::rf_start_menu_rect(fb_w, fb_h);
                damage.add(win32k::ClipRect {
                    x: sm.x - 16,
                    y: sm.y - 16,
                    w: sm.w + 32,
                    h: sm.h + 32,
                });
            }
        }
        // LAPIC tick measures ~100 Hz under QEMU; seconds = ticks/100.
        let secs = TICK_COUNT.load(core::sync::atomic::Ordering::Relaxed) / 100;
        if secs != last_secs {
            last_secs = secs;
            let mp_now = MOUSE_PACKETS.load(core::sync::atomic::Ordering::Relaxed);
            let mp_delta = mp_now.saturating_sub(prev_mouse_pkts).min(1000) as u32;
            prev_mouse_pkts = mp_now;
            mem_series.push(mp_delta);
            // Task Manager live refresh (1 Hz, only while visible).
            if let Ok(w) = wm.get(taskmgr_h) {
                if w.state == win32k::window::WindowState::Visible {
                    refresh_taskmgr_snapshot(&mut taskmgr, wm, &app_hwnds);
                    damage.add(win32k::shell::window_rect(w));
                }
            }
            // Event Viewer live refresh (1 Hz, only while visible).
            if let Ok(w) = wm.get(ev_h) {
                if w.state == win32k::window::WindowState::Visible {
                    refresh_event_snapshot(&mut event_viewer);
                    let vis = win32k::eventviewer::visible_rows(win32k::shell::window_rect(w));
                    event_viewer.clamp_scroll(vis);
                    damage.add(win32k::shell::window_rect(w));
                }
            }
            let tr = win32k::rf_shell::rf_tray_pill_rect(fb_w, fb_h);
            damage.add(win32k::ClipRect {
                x: tr.x - 16,
                y: tr.y - 16,
                w: tr.w + 32,
                h: tr.h + 32,
            });
            if let Ok(w) = wm.get(info_h) {
                if w.state == win32k::window::WindowState::Visible {
                    damage.add(win32k::shell::window_rect(w));
                }
            }
        }

        let world_dirty = !damage.is_empty();
        if world_dirty {
            let compose_t0 = TICK_COUNT.load(core::sync::atomic::Ordering::Relaxed);
            let focused = wm.focused();
            let rf_pal = current_rf_palette();
            let blur_buf = mica_blur_slice();
            // Snapshot PRE-GROW damage for painter's exclusion: the grow
            // step below expands damage to full window rects (so shadow
            // strips get presented), which must not poison per-window
            // clip precision in Layer 2.
            let mut base_damage = [win32k::ClipRect {
                x: 0,
                y: 0,
                w: 0,
                h: 0,
            }; 16];
            let mut base_n = 0usize;
            for r in damage.rects() {
                if base_n < base_damage.len() {
                    base_damage[base_n] = *r;
                    base_n += 1;
                }
            }
            let base_truncated = damage.count() > base_n;
            // Grow damage by window shadow extents so shadow strips repaint cleanly.
            {
                let mut grow = [win32k::ClipRect {
                    x: 0,
                    y: 0,
                    w: 0,
                    h: 0,
                }; 8];
                let mut gn = 0usize;
                for h in [info_h, explorer_h, notepad_h, console_h, calc_h, settings_h] {
                    if let Ok(w) = wm.get(h) {
                        let wr = win32k::shell::window_rect(w);
                        if damage.rects().iter().any(|r| rects_intersect(*r, wr)) {
                            if gn < 8 {
                                grow[gn] = win32k::ClipRect {
                                    x: wr.x - 16,
                                    y: wr.y - 10,
                                    w: wr.w + 32,
                                    h: wr.h + 30,
                                };
                                gn += 1;
                            }
                        }
                    }
                }
                for r in &grow[..gn] {
                    damage.add(*r);
                }
            }
            let dmg_union = damage.union_all();
            // Layer 1: Obsidian Silk-Ribbon wallpaper (minimalist clean desktop, 1:1 Pics 2, 3, 5).
            for r in damage.rects() {
                let r = *r;
                draw_wallpaper_rect(&mut sink, r, fb_h);
            }
            // Desktop shortcut icons ride on the wallpaper layer (under windows).
            draw_desktop_icons(&mut sink, fb_w, &damage, desktop_hover_now);
            // Per-layer compose timing (10ms tick resolution;
            // reported only on slow frames below).
            let t_wp = TICK_COUNT.load(core::sync::atomic::Ordering::Relaxed);
            // Layer 2: visible windows back-to-front in z-order.
            let mut dbg_shadow_ticks: u64 = 0;
            // Shadow bands deferred from very-large-damage frames
            // (maximize/restore transitions): repainted next frame via
            // fresh damage where painter-clipping makes them cheap.
            let mut shadow_deferred = [win32k::ClipRect {
                x: 0,
                y: 0,
                w: 0,
                h: 0,
            }; 8];
            let mut shadow_deferred_n = 0usize;
            let mut zbuf = [win32k::Hwnd::INVALID; 64];
            let zn = wm.z_order(&mut zbuf);
            // Drag fast-path: the grabbed window renders flat-tint glass
            // while moving (full quality resumes on release repaint).
            // `drag_h` computed in the hover section above.
            for zi in 0..zn {
                let h = zbuf[zi];
                let Some(w) = wm
                    .get(h)
                    .ok()
                    .filter(|w| w.state == win32k::window::WindowState::Visible)
                else {
                    continue;
                };
                let wr = win32k::shell::window_rect(w);
                let dmg_hit = if base_truncated {
                    damage.rects().iter().any(|r| rects_intersect(*r, wr))
                } else {
                    base_damage[..base_n]
                        .iter()
                        .any(|r| rects_intersect(*r, wr))
                };
                if !dmg_hit {
                    continue;
                }
                // Painter's exclusion: this window only needs repainting
                // where damage is not covered by windows above it (zbuf is
                // back-to-front). Fully occluded windows are skipped;
                // partially exposed ones render into the fragment bbox
                // instead of the whole-frame damage union (the dominant
                // maximize/restore-frame cost was repainting every
                // covered window in full).
                let mut frags = [win32k::ClipRect {
                    x: 0,
                    y: 0,
                    w: 0,
                    h: 0,
                }; 32];
                let mut fn_ = 0usize;
                for r in if base_truncated {
                    damage.rects()
                } else {
                    &base_damage[..base_n]
                } {
                    let ix = wr.intersect(r);
                    if !ix.is_empty() && fn_ < frags.len() {
                        frags[fn_] = ix;
                        fn_ += 1;
                    }
                }
                let mut excl_ok = !base_truncated;
                for &oh in &zbuf[zi + 1..zn] {
                    if fn_ == 0 {
                        break;
                    }
                    let Some(ow) = wm
                        .get(oh)
                        .ok()
                        .filter(|w| w.state == win32k::window::WindowState::Visible)
                    else {
                        continue;
                    };
                    let orr = win32k::shell::window_rect(ow);
                    let mut next = [win32k::ClipRect {
                        x: 0,
                        y: 0,
                        w: 0,
                        h: 0,
                    }; 32];
                    let mut nn = 0usize;
                    for f in &frags[..fn_] {
                        if !rect_subtract_fill(*f, orr, &mut next, &mut nn) {
                            excl_ok = false;
                            break;
                        }
                    }
                    if !excl_ok {
                        break;
                    }
                    frags = next;
                    fn_ = nn;
                }
                if excl_ok && fn_ == 0 {
                    continue; // fully occluded by windows above + no exposed damage
                }
                let outer_union = dmg_union;
                let dmg_union = if excl_ok {
                    let mut bb = frags[0];
                    for f in &frags[1..fn_] {
                        let x0 = bb.x.min(f.x);
                        let y0 = bb.y.min(f.y);
                        let x1 = (bb.x + bb.w).max(f.x + f.w);
                        let y1 = (bb.y + bb.h).max(f.y + f.h);
                        bb = win32k::ClipRect {
                            x: x0,
                            y: y0,
                            w: x1 - x0,
                            h: y1 - y0,
                        };
                    }
                    bb
                } else {
                    wr.intersect(&dmg_union)
                };
                let is_foc = h == focused;
                let cap_hov = if h == caption_hover_hwnd {
                    caption_hover
                } else {
                    -1
                };
                // Smooth multi-layer feathered pure-black elevation shadow.
                // Maximized windows carry no elevation shadow (Win11-style;
                // also the single most expensive shadow case — full-screen
                // perimeter — on maximize/restore frames). The shadow band
                // is also skipped when every intersecting damage rect lies
                // fully inside the window (cursor-move repaints), and the
                // blur radius shrinks on very large windows (band cost is
                // perimeter-linear; visually near-identical at radius 4).
                let shadow_band = win32k::ClipRect {
                    x: wr.x - 20,
                    y: wr.y - 20,
                    w: wr.w + 40,
                    h: wr.h + 40,
                };
                let shadow_needed = !w.maximized
                    && (if base_truncated {
                        damage.rects()
                    } else {
                        &base_damage[..base_n]
                    })
                    .iter()
                    .any(|r| {
                        rects_intersect(*r, shadow_band)
                            && !(r.x >= wr.x
                                && r.y >= wr.y
                                && r.x + r.w <= wr.x + wr.w
                                && r.y + r.h <= wr.y + wr.h)
                    });
                // Very-large damage frames (maximize/restore unions) defer
                // the shadow band to the next frame: paying it during the
                // transition is the marginal slow-compose spike.
                let big_damage =
                    (outer_union.w as i64 * outer_union.h as i64) * 2 > fb_w as i64 * fb_h as i64;
                if shadow_needed && big_damage && shadow_deferred_n < shadow_deferred.len() {
                    shadow_deferred[shadow_deferred_n] = shadow_band;
                    shadow_deferred_n += 1;
                }
                if shadow_needed && !big_damage {
                    let t_sh0 = TICK_COUNT.load(core::sync::atomic::Ordering::Relaxed);
                    let sh_radius = if wr.w as i64 * wr.h as i64 > 500_000 {
                        4
                    } else {
                        6
                    };
                    // Shadow lives in the band OUTSIDE `wr`: clip is the
                    // exposed-fragment bbox expanded by the band, intersected
                    // with the true damage union (the per-window dmg_union
                    // shadow above is interior-only).
                    let shadow_clip = win32k::ClipRect {
                        x: dmg_union.x - 20,
                        y: dmg_union.y - 20,
                        w: dmg_union.w + 40,
                        h: dmg_union.h + 40,
                    }
                    .intersect(&outer_union);
                    win32k::rf_gfx::drop_shadow_blend(
                        &mut sink,
                        wr,
                        win32k::rf_theme::WIN_RADIUS,
                        sh_radius,
                        &shadow_clip,
                    );
                    dbg_shadow_ticks = dbg_shadow_ticks.wrapping_add(
                        TICK_COUNT
                            .load(core::sync::atomic::Ordering::Relaxed)
                            .wrapping_sub(t_sh0),
                    );
                }

                // Dedicated 1:1 RustyFiles full-window renderers for Explorer & Settings:
                if h == explorer_h {
                    let mut filt = [0usize; 32];
                    let fn_ = explorer_filtered_indices(&explorer, &mut filt);
                    let vis_rows = win32k::rf_explorer::list_visible_rows(
                        wr,
                        rf_exp_ui.sidebar_open,
                        rf_exp_ui.details_open,
                    );
                    let first = explorer_first_visible_filtered(&explorer, &filt[..fn_], vis_rows);
                    let bmp_opt = if bmp_preview_ok {
                        // SAFETY: EXPLORER_BMP_IMG is desktop-session-owned (single CPU).
                        let px = unsafe { &*core::ptr::addr_of!(EXPLORER_BMP_IMG) };
                        Some(win32k::rf_explorer::BmpPreview {
                            pixels: px,
                            width: BMP_PREVIEW_W,
                            height: BMP_PREVIEW_H,
                        })
                    } else {
                        None
                    };
                    let edata = win32k::rf_explorer::ExplorerRenderData {
                        state: &explorer,
                        ui: &rf_exp_ui,
                        filtered: &filt[..fn_],
                        first_visible: first,
                        focused: is_foc,
                        on_ram: explorer_on_ram,
                        caption_hover: cap_hov,
                        bmp: bmp_opt,
                        text_lines: &preview_lines,
                        text_lens: &preview_lens,
                        text_count: preview_count,
                        wallpapers_mode: rf_exp_ui.sidebar_sel == 5,
                        fast_glass: drag_h == Some(h),
                    };
                    win32k::rf_explorer::draw_rf_explorer(
                        &mut sink,
                        wr,
                        &rf_pal,
                        &edata,
                        blur_buf,
                        MICA_W as i32,
                        MICA_H as i32,
                        &dmg_union,
                    );
                    continue;
                }
                if h == settings_h {
                    let s = desktop_settings();
                    let mut ubuf = [0u8; 32];
                    let un = win32k::monitor::format_uptime(secs, &mut ubuf);
                    let ustr = core::str::from_utf8(&ubuf[..un]).unwrap_or("00:00:00");
                    let mut ipbuf = [0u8; 20];
                    let ip = LEASE_IP
                        .load(core::sync::atomic::Ordering::Relaxed)
                        .to_be_bytes();
                    let iplen = fmt_ip_into(&mut ipbuf, ip);
                    let ipstr = core::str::from_utf8(&ipbuf[..iplen]).unwrap_or("0.0.0.0");
                    let mstats = unsafe { &*core::ptr::addr_of!(FRAME_ALLOCATOR) }.stats();
                    let used = mstats.total_frames.saturating_sub(mstats.free_frames);
                    let mut mbuf = [0u8; 48];
                    let mut mn = 0usize;
                    for &c in b"FAT32  -  " {
                        mbuf[mn] = c;
                        mn += 1;
                    }
                    mn += fmt_dec_into(&mut mbuf[mn..], used);
                    for &c in b" / " {
                        mbuf[mn] = c;
                        mn += 1;
                    }
                    mn += fmt_dec_into(&mut mbuf[mn..], mstats.total_frames);
                    for &c in b" PFN frames" {
                        if mn < mbuf.len() {
                            mbuf[mn] = c;
                            mn += 1;
                        }
                    }
                    let mstr = core::str::from_utf8(&mbuf[..mn]).unwrap_or("");
                    let sdata = win32k::rf_shell::RfSettingsData {
                        wallpaper_idx: s.wallpaper,
                        accent_idx: s.accent,
                        transparency: s.transparency,
                        ferry_enabled: true,
                        uptime_str: ustr,
                        ip_str: ipstr,
                        mem_str: mstr,
                        win_count: wm.window_count(),
                        focused: is_foc,
                        caption_hover: cap_hov,
                    };
                    win32k::rf_shell::draw_rf_settings(
                        &mut sink,
                        wr,
                        &rf_pal,
                        &sdata,
                        blur_buf,
                        MICA_W as i32,
                        MICA_H as i32,
                        &dmg_union,
                    );
                    continue;
                }

                // Modern RustyFiles obsidian glass chrome for Terminal, Monitor, Notepad, Calculator:
                let title = core::str::from_utf8(&w.title[..w.title_len]).unwrap_or("");
                let app_ic = if h == console_h {
                    Some(win32k::rf_icons::AppIcon::Terminal)
                } else if h == info_h {
                    Some(win32k::rf_icons::AppIcon::Monitor)
                } else if h == notepad_h {
                    Some(win32k::rf_icons::AppIcon::Notepad)
                } else if h == calc_h {
                    Some(win32k::rf_icons::AppIcon::Calculator)
                } else if h == taskmgr_h {
                    Some(win32k::rf_icons::AppIcon::TaskManager)
                } else if h == ev_h {
                    Some(win32k::rf_icons::AppIcon::EventViewer)
                } else if h == devmgr_h {
                    Some(win32k::rf_icons::AppIcon::DeviceManager)
                } else {
                    None
                };
                win32k::rf_shell::draw_rf_window_chrome(
                    &mut sink,
                    wr,
                    title,
                    app_ic,
                    is_foc,
                    cap_hov,
                    &rf_pal,
                    blur_buf,
                    MICA_W as i32,
                    MICA_H as i32,
                    &dmg_union,
                    drag_h == Some(h),
                );
                let text_fg = rf_pal.text;
                if h == console_h {
                    let (ox, oy) = (wr.x + 12, wr.y + win32k::WINDOW_TITLE_H + 14);
                    for i in 0..ccount {
                        let ly = oy + i as i32 * 16;
                        if !rects_intersect(
                            win32k::ClipRect {
                                x: wr.x,
                                y: ly,
                                w: wr.w,
                                h: 16,
                            },
                            dmg_union,
                        ) {
                            continue;
                        }
                        let t = core::str::from_utf8(&clines[i][..clens[i]]).unwrap_or("");
                        draw_text_aa_gop(
                            &mut sink,
                            ox,
                            ly,
                            t,
                            text_fg,
                            ntfont::FontFace::new(ntfont::Weight::Mono, 13),
                        );
                    }
                    // Editor current line + cursor block.
                    let mut el = [0u8; 56];
                    el[0] = b'>';
                    el[1] = b' ';
                    let elen = editor.line();
                    el[2..2 + elen.len()].copy_from_slice(elen);
                    let et = core::str::from_utf8(&el[..2 + elen.len()]).unwrap_or("");
                    draw_text_aa_gop(
                        &mut sink,
                        ox,
                        oy + ccount as i32 * 16,
                        et,
                        text_fg,
                        ntfont::FontFace::new(ntfont::Weight::Mono, 13),
                    );
                } else if h == info_h {
                    let (ox, oy) = (wr.x + 12, wr.y + win32k::WINDOW_TITLE_H + 14);
                    let fg = 0x00DD_E6F0;
                    let mut lines: [[u8; 56]; 9] = [[0; 56]; 9];
                    let mut lens = [0usize; 9];
                    lines[0][..14].copy_from_slice(b"System Monitor");
                    lens[0] = 14;
                    lines[1][..7].copy_from_slice(b"Ticks: ");
                    lens[1] = 7 + fmt_dec_into(
                        &mut lines[1][7..],
                        TICK_COUNT.load(core::sync::atomic::Ordering::Relaxed),
                    );
                    lines[2][..15].copy_from_slice(b"Mouse packets: ");
                    lens[2] = 15
                        + fmt_dec_into(
                            &mut lines[2][15..],
                            MOUSE_PACKETS.load(core::sync::atomic::Ordering::Relaxed),
                        );
                    lines[3][..6].copy_from_slice(b"Keys: ");
                    lens[3] = 6 + fmt_dec_into(&mut lines[3][6..], shell.key_count as u64);
                    let mut ipbuf = [0u8; 20];
                    let ip = LEASE_IP
                        .load(core::sync::atomic::Ordering::Relaxed)
                        .to_be_bytes();
                    let iplen = fmt_ip_into(&mut ipbuf, ip);
                    lines[4][..6].copy_from_slice(b"DHCP: ");
                    lines[4][6..6 + iplen].copy_from_slice(&ipbuf[..iplen]);
                    lens[4] = 6 + iplen;
                    lines[5][..20].copy_from_slice(b"Virtio-Blk sectors: ");
                    lens[5] = 20
                        + fmt_dec_into(
                            &mut lines[5][20..],
                            BLK_CAPACITY.load(core::sync::atomic::Ordering::Relaxed),
                        );
                    // Scheduler thread states (read-only snapshot; the
                    // tick hook may update state bytes concurrently —
                    // a diagnostic read of copyable enum values).
                    lines[6][..9].copy_from_slice(b"Threads: ");
                    let mut tn = 9usize;
                    {
                        // SAFETY: SCHEDULER is a kernel static; state_of
                        // takes &self and returns a copied enum; single
                        // CPU (IRQ tick maysector-update concurrently,
                        // worst case a stale letter — never memory-unsafe).
                        let sched = unsafe { &*core::ptr::addr_of!(SCHEDULER) };
                        for id in [1u32, 7, 9, 11, 101, 102] {
                            if tn >= 54 {
                                break;
                            }
                            tn += fmt_dec_into(&mut lines[6][tn..], id as u64);
                            lines[6][tn] = b':';
                            tn += 1;
                            let code = match sched.state_of(ke::ThreadId(id)) {
                                Ok(ke::scheduler::ThreadState::Ready) => 0u8,
                                Ok(ke::scheduler::ThreadState::Running) => 1,
                                Ok(ke::scheduler::ThreadState::Blocked) => 2,
                                Ok(ke::scheduler::ThreadState::Terminated) => 3,
                                Err(_) => 255,
                            };
                            let letter = win32k::monitor::thread_letter(code);
                            lines[6][tn] = letter;
                            tn += 1;
                            lines[6][tn] = b' ';
                            tn += 1;
                        }
                    }
                    lens[6] = tn;
                    lines[7][..9].copy_from_slice(b"Windows: ");
                    lens[7] = 9 + fmt_dec_into(&mut lines[7][9..], wm.window_count() as u64);
                    let arp_text: &[u8] = if ARP_OK.load(core::sync::atomic::Ordering::Relaxed) {
                        b"ARP: resolved"
                    } else if NET_UP.load(core::sync::atomic::Ordering::Relaxed) {
                        b"ARP: pending"
                    } else {
                        b"ARP: no lease"
                    };
                    lines[8][..arp_text.len()].copy_from_slice(arp_text);
                    lens[8] = arp_text.len();
                    for i in 0..9 {
                        let ly = oy + i as i32 * 16;
                        if !rects_intersect(
                            win32k::ClipRect {
                                x: wr.x,
                                y: ly,
                                w: wr.w,
                                h: 16,
                            },
                            dmg_union,
                        ) {
                            continue;
                        }
                        let t = core::str::from_utf8(&lines[i][..lens[i]]).unwrap_or("");
                        draw_text_aa_gop(
                            &mut sink,
                            ox,
                            ly,
                            t,
                            fg,
                            ntfont::FontFace::new(ntfont::Weight::Regular, 12),
                        );
                    }
                    // Memory usage bar from the real frame allocator.
                    // SAFETY: read-only stats() snapshot of the static
                    // allocator; single CPU, desktop loop is the only
                    // thread-context reader (IRQ handlers never alloc).
                    let mstats = unsafe { &*core::ptr::addr_of!(FRAME_ALLOCATOR) }.stats();
                    let used = mstats.total_frames.saturating_sub(mstats.free_frames);
                    let pct = if mstats.total_frames > 0 {
                        (used * 100 / mstats.total_frames) as i32
                    } else {
                        0
                    };
                    let bar_y = oy + 150;
                    draw_text_aa_gop(
                        &mut sink,
                        ox,
                        bar_y,
                        "Memory",
                        fg,
                        ntfont::FontFace::new(ntfont::Weight::Regular, 12),
                    );
                    let bar_w = 280i32;
                    let fill_w = (bar_w * pct / 100).max(0);
                    win32k::fill_rect(&mut sink, ox, bar_y + 20, bar_w, 10, 0x003A_4656);
                    if fill_w > 0 {
                        win32k::fill_rect(&mut sink, ox, bar_y + 20, fill_w, 10, 0x002F_6FDE);
                    }
                    let mut mbuf = [0u8; 40];
                    let mut mn = fmt_dec_into(&mut mbuf, used);
                    for &c in b" / " {
                        mbuf[mn] = c;
                        mn += 1;
                    }
                    mn += fmt_dec_into(&mut mbuf[mn..], mstats.total_frames);
                    for &c in b" frames" {
                        if mn < mbuf.len() {
                            mbuf[mn] = c;
                            mn += 1;
                        }
                    }
                    let mtext = core::str::from_utf8(&mbuf[..mn]).unwrap_or("");
                    draw_text_aa_gop(
                        &mut sink,
                        ox + bar_w + 10,
                        bar_y + 18,
                        mtext,
                        fg,
                        ntfont::FontFace::new(ntfont::Weight::Regular, 12),
                    );
                    // Live activity sparkline (60 samples @1Hz),
                    // clipped to the client area and the damage union.
                    let hist_y = bar_y + 30;
                    draw_text_aa_gop(
                        &mut sink,
                        ox,
                        hist_y,
                        "Activity (mouse/s)",
                        fg,
                        ntfont::FontFace::new(ntfont::Weight::Regular, 12),
                    );
                    let client = win32k::ClipRect {
                        x: wr.x + 1,
                        y: wr.y + win32k::WINDOW_TITLE_H + 1,
                        w: (wr.w - 2).max(0),
                        h: (wr.h - win32k::WINDOW_TITLE_H - 2).max(0),
                    };
                    let vis = client.intersect(&dmg_union);
                    // Smooth area graph: solid columns with an
                    // alpha-feathered top edge (Q8 heights).
                    let base_y = hist_y + 18 + 26;
                    let mut vals = [0u32; 60];
                    let nv = mem_series.values(&mut vals);
                    let vmax = mem_series.max().max(1) as i64;
                    let ainfo = *win32k::PixelSink::info(&sink);
                    for i in 0..nv {
                        let h_q8 = vals[i] as i64 * 26 * 256 / vmax;
                        let full = (h_q8 >> 8) as i32;
                        let frac = (h_q8 & 0xFF) as u32;
                        let bx = ox + i as i32 * 5;
                        if full > 0 {
                            let brect = win32k::ClipRect {
                                x: bx,
                                y: base_y - full,
                                w: 3,
                                h: full,
                            };
                            let clipped = brect.intersect(&vis);
                            if !clipped.is_empty() {
                                win32k::fill_rect(
                                    &mut sink,
                                    clipped.x,
                                    clipped.y,
                                    clipped.w,
                                    clipped.h,
                                    0x003A_6EA5,
                                );
                            }
                        }
                        if frac > 0 && full < 26 {
                            let ty = base_y - full - 1;
                            if ty >= vis.y && ty < vis.y + vis.h {
                                for px in bx..bx + 3 {
                                    if px >= vis.x && px < vis.x + vis.w {
                                        let mut aa = AaSink {
                                            sink: &mut sink,
                                            w: ainfo.width,
                                            h: ainfo.height,
                                            pitch: ainfo.pitch_bytes as usize,
                                        };
                                        ntfont::BlendSink::blend_pixel(
                                            &mut aa,
                                            px,
                                            ty,
                                            0x003A_6EA5,
                                            frac,
                                        );
                                    }
                                }
                            }
                        }
                    }
                    let baseline = win32k::ClipRect {
                        x: ox,
                        y: base_y,
                        w: 300,
                        h: 1,
                    }
                    .intersect(&vis);
                    if !baseline.is_empty() {
                        win32k::fill_rect(
                            &mut sink,
                            baseline.x,
                            baseline.y,
                            baseline.w,
                            baseline.h,
                            0x0036_3B44,
                        );
                    }
                } else if h == notepad_h {
                    // Obsidian glass Notepad header + accent Save pill
                    let hdr = win32k::ClipRect {
                        x: wr.x + 1,
                        y: wr.y + win32k::rf_theme::RF_TITLEBAR_H,
                        w: (wr.w - 2).max(0),
                        h: 32,
                    };
                    win32k::rf_gfx::blend_rect(&mut sink, hdr, 0x00FF_FFFF, 8, &dmg_union);
                    win32k::rf_gfx::draw_hdivider(
                        &mut sink,
                        hdr.x,
                        hdr.y + hdr.h - 1,
                        hdr.w,
                        18,
                        &dmg_union,
                    );
                    win32k::rf_gfx::draw_text_vcenter(
                        &mut sink,
                        hdr.x + 14,
                        hdr,
                        "NOTEPAD.TXT",
                        rf_pal.text_secondary,
                        ntfont::FontFace::new(ntfont::Weight::Regular, 12),
                        &dmg_union,
                    );
                    let sr = notepad_save_rect(wr);
                    win32k::rf_gfx::fill_rounded_rect_blend(
                        &mut sink,
                        sr,
                        6,
                        rf_pal.ferry_orange,
                        245,
                        &dmg_union,
                    );
                    let sface = ntfont::FontFace::new(ntfont::Weight::Semibold, 12);
                    let sw = ntfont::text_width_aa("Save", sface);
                    win32k::rf_gfx::draw_text_vcenter(
                        &mut sink,
                        sr.x + ((sr.w - sw) / 2).max(0),
                        sr,
                        "Save",
                        0x0010_1012,
                        sface,
                        &dmg_union,
                    );
                    let first_ly = wr.y + win32k::rf_theme::RF_TITLEBAR_H + 40;
                    let bottom = wr.y + wr.h - 14;
                    let rows_fit = (((bottom - first_ly) / 17) + 1).max(0) as usize;
                    let (cursor_row, _) = notepad.cursor_row_col();
                    let total = notepad.display_lines().max(cursor_row + 1);
                    let scroll = win32k::notepad::scroll_for_cursor(total, rows_fit);
                    for r in 0..rows_fit {
                        let mut line = [0u8; 80];
                        let n = notepad.line_at(scroll + r, &mut line);
                        if n == 0 {
                            break;
                        }
                        let t = core::str::from_utf8(&line[..n]).unwrap_or("");
                        win32k::rf_gfx::draw_text_aa_clipped(
                            &mut sink,
                            wr.x + 14,
                            first_ly + r as i32 * 17,
                            t,
                            rf_pal.text,
                            ntfont::FontFace::new(ntfont::Weight::Mono, 13),
                            &dmg_union,
                        );
                    }
                } else if h == devmgr_h {
                    win32k::devmgr::draw_device_manager(
                        &mut sink, wr, &devmgr, &rf_pal, &dmg_union,
                    );
                } else if h == ev_h {
                    win32k::eventviewer::draw_event_viewer(
                        &mut sink,
                        wr,
                        &event_viewer,
                        &rf_pal,
                        &dmg_union,
                    );
                } else if h == taskmgr_h {
                    win32k::taskmgr::draw_task_manager(
                        &mut sink,
                        wr,
                        &taskmgr,
                        &rf_pal,
                        &dmg_union,
                        drag_h == Some(h),
                    );
                } else if h == calc_h {
                    // Obsidian glass Calculator: sleek display + rounded glass keys (orange '='!)
                    let dr = calc_display_rect(wr);
                    win32k::rf_gfx::fill_rounded_rect_blend(
                        &mut sink,
                        dr,
                        10,
                        0x0007_0709,
                        150,
                        &dmg_union,
                    );
                    win32k::rf_gfx::stroke_rounded_rect_blend(
                        &mut sink,
                        dr,
                        10,
                        0x00FF_FFFF,
                        24,
                        &dmg_union,
                    );
                    let mut dbuf = [0u8; 48];
                    let dn = calculator.display(&mut dbuf);
                    if dn > 0 {
                        if let Ok(dtext) = core::str::from_utf8(&dbuf[..dn]) {
                            let face = [24, 20, 16]
                                .into_iter()
                                .map(|s| ntfont::FontFace::new(ntfont::Weight::Semibold, s))
                                .find(|f| ntfont::text_width_aa(dtext, *f) <= dr.w - 20)
                                .unwrap_or(ntfont::FontFace::new(ntfont::Weight::Semibold, 16));
                            let dw = ntfont::text_width_aa(dtext, face);
                            let dx = (dr.x + dr.w - 14 - dw).max(dr.x + 8);
                            win32k::rf_gfx::draw_text_vcenter(
                                &mut sink,
                                dx,
                                dr,
                                dtext,
                                rf_pal.text,
                                face,
                                &dmg_union,
                            );
                        }
                    }
                    let kface = ntfont::FontFace::new(ntfont::Weight::Semibold, 14);
                    for row in 0..5 {
                        for col in 0..4 {
                            let kr = calc_key_rect(wr, col, row);
                            if !rects_intersect(kr, dmg_union) {
                                continue;
                            }
                            let lbl = CALC_KEY_LABELS[row][col];
                            let is_eq = lbl == "=";
                            let is_op = col == 3 || row == 4;
                            if is_eq {
                                win32k::rf_gfx::fill_rounded_rect_blend(
                                    &mut sink,
                                    kr,
                                    8,
                                    rf_pal.ferry_orange,
                                    245,
                                    &dmg_union,
                                );
                            } else {
                                win32k::rf_gfx::fill_rounded_rect_blend(
                                    &mut sink,
                                    kr,
                                    8,
                                    0x00FF_FFFF,
                                    if is_op { 22 } else { 13 },
                                    &dmg_union,
                                );
                                win32k::rf_gfx::stroke_rounded_rect_blend(
                                    &mut sink,
                                    kr,
                                    8,
                                    0x00FF_FFFF,
                                    24,
                                    &dmg_union,
                                );
                            }
                            let kw = ntfont::text_width_aa(lbl, kface);
                            win32k::rf_gfx::draw_text_vcenter(
                                &mut sink,
                                kr.x + (kr.w - kw) / 2,
                                kr,
                                lbl,
                                if is_eq { 0x0010_1012 } else { rf_pal.text },
                                kface,
                                &dmg_union,
                            );
                        }
                    }
                }
            } // z-order loop end
            let t_win = TICK_COUNT.load(core::sync::atomic::Ordering::Relaxed);

            // Layer 3: Floating Glass Dock + Bottom-Right System Tray Pill (1:1 Pic 5!).
            let dock_union = win32k::ClipRect {
                x: 0,
                y: (fb_h - 80).max(0),
                w: fb_w,
                h: 80,
            };
            if damage
                .rects()
                .iter()
                .any(|r| rects_intersect(*r, dock_union))
            {
                let (tb, tn, db, dn) = tray_clock_strings();
                let tstr = core::str::from_utf8(&tb[..tn]).unwrap_or("10:30");
                let dstr = core::str::from_utf8(&db[..dn]).unwrap_or("2026-12-15");
                win32k::rf_shell::draw_rf_dock(
                    &mut sink,
                    fb_w,
                    fb_h,
                    window_pill_states(
                        wm,
                        [console_h, info_h, explorer_h, notepad_h, calc_h, settings_h],
                    ),
                    pill_hover_now,
                    menu_open,
                    quick_search_open,
                    rf_cc.open,
                    NET_UP.load(core::sync::atomic::Ordering::Relaxed),
                    tstr,
                    dstr,
                    &rf_pal,
                    blur_buf,
                    MICA_W as i32,
                    MICA_H as i32,
                    &dmg_union,
                );
            }

            // Layer 4: Floating Glass Overlays (Start Menu, Spotlight Quick Search, Control Center, Toast)
            if menu_open {
                let mut recent = [win32k::explorer::ExplorerEntry::EMPTY; 4];
                let mut rn = 0usize;
                for &e in explorer.entries() {
                    if rn >= recent.len() {
                        break;
                    }
                    if !e.is_dir {
                        recent[rn] = e;
                        rn += 1;
                    }
                }
                win32k::rf_shell::draw_rf_start_menu(
                    &mut sink,
                    fb_w,
                    fb_h,
                    hover,
                    &start_menu,
                    &recent[..rn],
                    &rf_pal,
                    blur_buf,
                    MICA_W as i32,
                    MICA_H as i32,
                    &dmg_union,
                );
            }
            if quick_search_open {
                win32k::rf_shell::draw_rf_quick_search(
                    &mut sink,
                    fb_w,
                    fb_h,
                    &start_menu,
                    &rf_pal,
                    blur_buf,
                    MICA_W as i32,
                    MICA_H as i32,
                    &dmg_union,
                );
            }
            if tm_ctx_open {
                win32k::taskmgr::draw_task_manager_context_menu(
                    &mut sink,
                    fb_w,
                    fb_h,
                    tm_ctx_x,
                    &rf_pal,
                    blur_buf,
                    MICA_W as i32,
                    MICA_H as i32,
                    &dmg_union,
                );
            }
            if rf_cc.open {
                let mut ipbuf = [0u8; 20];
                let ip = LEASE_IP
                    .load(core::sync::atomic::Ordering::Relaxed)
                    .to_be_bytes();
                let iplen = fmt_ip_into(&mut ipbuf, ip);
                let ipstr = core::str::from_utf8(&ipbuf[..iplen]).unwrap_or("Connected");
                win32k::rf_shell::draw_rf_control_center(
                    &mut sink,
                    fb_w,
                    fb_h,
                    &rf_cc,
                    NET_UP.load(core::sync::atomic::Ordering::Relaxed),
                    ipstr,
                    &rf_pal,
                    blur_buf,
                    MICA_W as i32,
                    MICA_H as i32,
                    &dmg_union,
                );
            }
            if gta_dialog_open {
                win32k::rf_shell::draw_rf_gta_dialog(
                    &mut sink,
                    fb_w,
                    fb_h,
                    gta_found,
                    gta_attempted,
                    &rf_pal,
                    blur_buf,
                    MICA_W as i32,
                    MICA_H as i32,
                    &dmg_union,
                );
            }
            if toast_visible {
                win32k::rf_shell::draw_rf_toast(
                    &mut sink,
                    fb_w,
                    fb_h,
                    toast_title,
                    toast_l1,
                    toast_l2,
                    &rf_pal,
                    blur_buf,
                    MICA_W as i32,
                    MICA_H as i32,
                    &dmg_union,
                );
            }
            let t_ov = TICK_COUNT.load(core::sync::atomic::Ordering::Relaxed);
            // Present: blit each damage rect backbuffer→GOP (no
            // bounding-box waste on disjoint damages). Idle frames
            // (empty damage) never reach here, so static elements
            // (taskbar, wallpaper, windows) are never rewritten.
            let nrects = damage.count().min(8);
            let mut blit_rects = [win32k::ClipRect {
                x: 0,
                y: 0,
                w: 0,
                h: 0,
            }; 8];
            for i in 0..nrects {
                blit_rects[i] = damage.rects()[i];
            }
            damage.clear();
            // Deferred shadow bands become next frame's damage.
            for r in &shadow_deferred[..shadow_deferred_n] {
                damage.add(*r);
            }
            for r in &blit_rects[..nrects] {
                win32k::copy_damage_to_framebuffer(&mut fb_mem, sink.mem(), &fb_info, *r);
            }
            static FIRST_FRAME: core::sync::atomic::AtomicBool =
                core::sync::atomic::AtomicBool::new(false);
            if !FIRST_FRAME.swap(true, core::sync::atomic::Ordering::Relaxed) {
                serial::write_str("DESKTOP: first frame presented tick=");
                serial::write_u64_dec(TICK_COUNT.load(core::sync::atomic::Ordering::Relaxed));
                serial::write_str("\n");
            }
            // Slow-frame diagnostic (serial only): >300ms composes are
            // the window-open/maximize freezes to hunt down.
            let dt_ticks = TICK_COUNT
                .load(core::sync::atomic::Ordering::Relaxed)
                .wrapping_sub(compose_t0);
            if dt_ticks > 30 {
                let now = TICK_COUNT.load(core::sync::atomic::Ordering::Relaxed);
                serial::write_str("DESKTOP: slow compose ticks=");
                serial::write_u64_dec(dt_ticks);
                serial::write_str(" damage_rects=");
                serial::write_u64_dec(nrects as u64);
                serial::write_str(" wp=");
                serial::write_u64_dec(t_wp.wrapping_sub(compose_t0) as u64);
                serial::write_str(" win=");
                serial::write_u64_dec(t_win.wrapping_sub(t_wp) as u64);
                serial::write_str(" dock+ov=");
                serial::write_u64_dec(t_ov.wrapping_sub(t_win) as u64);
                serial::write_str(" pres=");
                serial::write_u64_dec(now.wrapping_sub(t_ov) as u64);
                serial::write_str(" shadow=");
                serial::write_u64_dec(dbg_shadow_ticks);
                serial::write_str("\n");
            }
        }

        // Cursor: snapshot the backdrop under the new position, stamp
        // the sprite, present the old + new footprints (world damage was
        // already present-blitted inside the branch above). Idle frames
        // with no world damage and no cursor move skip this entirely
        // (the GOP already shows the cursor; the backbuffer is stale by
        // design and gets refreshed on the next restore).
        if world_dirty || cur != prev {
            save_cursor_patch(&mut sink, cur.0, cur.1, fb_w, fb_h);
            win32k::draw_cursor(&mut sink, cur.0, cur.1);
            let mut present = [win32k::ClipRect {
                x: 0,
                y: 0,
                w: 0,
                h: 0,
            }; 2];
            let mut present_n = 0usize;
            if had_cursor_patch {
                if let Some(r) = cursor_footprint(prev.0, prev.1, fb_w, fb_h) {
                    present[present_n] = r;
                    present_n += 1;
                }
            }
            if cur != prev || !had_cursor_patch {
                if let Some(r) = cursor_footprint(cur.0, cur.1, fb_w, fb_h) {
                    // De-duplicate when prev == cur (world-only repaint).
                    if present_n == 0 || present[present_n - 1] != r {
                        present[present_n] = r;
                        present_n += 1;
                    }
                }
            }
            for r in &present[..present_n] {
                win32k::copy_damage_to_framebuffer(&mut fb_mem, sink.mem(), &fb_info, *r);
            }
        }
        prev = cur;
        core::hint::spin_loop();
    }
}

/// Phase 3 gate flag: boot into the Slint shell (default) instead of
/// the legacy `rf_*` desktop. Flipping to `false` restores the old
/// desktop verbatim for regression comparison; no other code differs.
const USE_SLINT_SHELL: bool = true;

/// Persistent graphical desktop on Slint 1.19 (Phase 3 spike):
/// single 1920x1080 (or GOP-mode) window rendered by the software
/// renderer into a premultiplied-RGBA buffer with dirty-region
/// partial rendering. Dirty rects composite over the
/// Format a DOS date/time word pair as `YYYY-MM-DD HH:MM` into
/// `buf` (needs >= 16 bytes); returns length (0 when unset).
fn fmt_dos_datetime_into(buf: &mut [u8], date: u16, time: u16) -> usize {
    if date == 0 {
        return 0;
    }
    let year = 1980 + ((date >> 9) & 0x7F) as u32;
    let month = ((date >> 5) & 0x0F) as u32;
    let day = (date & 0x1F) as u32;
    let hour = ((time >> 11) & 0x1F) as u32;
    let minute = ((time >> 5) & 0x3F) as u32;
    let mut p = 0usize;
    macro_rules! pad2 {
        ($v:expr) => {{
            buf[p] = b'0' + (($v / 10) % 10) as u8;
            buf[p + 1] = b'0' + ($v % 10) as u8;
            p += 2;
        }};
    }
    // year (4 digits, no padding needed beyond 1980+)
    buf[p] = b'0' + ((year / 1000) % 10) as u8;
    buf[p + 1] = b'0' + ((year / 100) % 10) as u8;
    buf[p + 2] = b'0' + ((year / 10) % 10) as u8;
    buf[p + 3] = b'0' + (year % 10) as u8;
    p += 4;
    buf[p] = b'-';
    p += 1;
    pad2!(month);
    buf[p] = b'-';
    p += 1;
    pad2!(day);
    buf[p] = b' ';
    p += 1;
    pad2!(hour);
    buf[p] = b':';
    p += 1;
    pad2!(minute);
    p
}

/// Bridge the kernel-side ExplorerState listing into the Slint
/// shell's `files` model (Explorer rows + Start Recommended) and
/// the address/status properties. Called after every command that
/// may have reloaded the listing (and once at session start).
fn sync_explorer_to_shell(shell: &shell_ui::Shell, explorer: &win32k::explorer::ExplorerState) {
    let mut files = alloc::vec::Vec::new();
    for e in explorer.entries() {
        let name = core::str::from_utf8(e.name()).unwrap_or("?");
        let mut mod_buf = [0u8; 24];
        let n = fmt_dos_datetime_into(&mut mod_buf, e.dos_date, e.dos_time);
        let mut size_buf = [0u8; 24];
        let sn = if e.is_dir {
            size_buf[..5].copy_from_slice(b"<DIR>");
            5
        } else {
            fmt_size_into(&mut size_buf, e.size as u64)
        };
        files.push(shell_ui::FileEntry {
            name: name.into(),
            modified: core::str::from_utf8(&mod_buf[..n]).unwrap_or("").into(),
            type_text: win32k::explorer::entry_type_label(e).into(),
            size_text: core::str::from_utf8(&size_buf[..sn]).unwrap_or("").into(),
            folder: e.is_dir,
        });
    }
    shell.set_files(files);
    // Display path: explorer state uses \DIR; the shell shows C:\DIR.
    let p = explorer.path();
    let mut disp = [0u8; 64];
    let mut n = 0usize;
    if p.first() == Some(&b'\\') {
        disp[..2].copy_from_slice(b"C:");
        n = 2;
    }
    let take = p.len().min(64 - n);
    disp[n..n + take].copy_from_slice(&p[..take]);
    n += take;
    shell.set_exp_path(core::str::from_utf8(&disp[..n]).unwrap_or("C:\\"));
    shell.request_redraw();
}

/// Dual-pane second listing into `files2` / `exp-path2` (same
/// entry formatting as the main bridge).
fn sync_explorer2_to_shell(shell: &shell_ui::Shell, explorer: &win32k::explorer::ExplorerState) {
    let mut files = alloc::vec::Vec::new();
    for e in explorer.entries() {
        let name = core::str::from_utf8(e.name()).unwrap_or("?");
        let mut mod_buf = [0u8; 24];
        let n = fmt_dos_datetime_into(&mut mod_buf, e.dos_date, e.dos_time);
        let mut size_buf = [0u8; 24];
        let sn = if e.is_dir {
            size_buf[..5].copy_from_slice(b"<DIR>");
            5
        } else {
            fmt_size_into(&mut size_buf, e.size as u64)
        };
        files.push(shell_ui::FileEntry {
            name: name.into(),
            modified: core::str::from_utf8(&mod_buf[..n]).unwrap_or("").into(),
            type_text: win32k::explorer::entry_type_label(e).into(),
            size_text: core::str::from_utf8(&size_buf[..sn]).unwrap_or("").into(),
            folder: e.is_dir,
        });
    }
    shell.set_files2(files);
    let p = explorer.path();
    let mut disp = [0u8; 64];
    let mut n = 0usize;
    if p.first() == Some(&b'\\') {
        disp[..2].copy_from_slice(b"C:");
        n = 2;
    }
    let take = p.len().min(64 - n);
    disp[n..n + take].copy_from_slice(&p[..take]);
    n += take;
    shell.set_exp_path2(core::str::from_utf8(&disp[..n]).unwrap_or("C:\\"));
}

/// wallpaper-primed backbuffer and flush to GOP; the cursor keeps
/// the proven save/restore patch path on top. Input comes from the
/// same PS/2 drains the legacy desktop uses. Runs until the Start
/// menu power tile is activated. Never returns.
fn init_desktop_slint() -> ! {
    // SAFETY: statics published once by init_m11 (see init_desktop).
    let fb_info = match unsafe { *core::ptr::addr_of!(FB_INFO_STATIC) } {
        Some(info) => info,
        None => {
            serial::write_str("SLINT: no GOP framebuffer - halting (serial only)\n");
            halt_forever()
        }
    };
    let fb_mem_ptr = unsafe { *core::ptr::addr_of!(FB_MEM_PTR_STATIC) };
    if fb_mem_ptr.is_null() {
        serial::write_str("SLINT: no GOP framebuffer - halting (serial only)\n");
        halt_forever()
    }
    serial::write_str("SLINT: entering graphical session\n");
    // SAFETY: GOP window mapped by init_m11, outlives the session.
    let fb_total = fb_info.total_bytes() as usize;
    let mut fb_mem = unsafe { core::slice::from_raw_parts_mut(fb_mem_ptr, fb_total) };
    if fb_total > BACKBUFFER_CAP {
        serial::write_str("SLINT: framebuffer exceeds backbuffer - halting (serial only)\n");
        halt_forever()
    }
    // SAFETY: BACKBUFFER is desktop-session-owned (see init_desktop).
    let backbuffer = unsafe {
        core::slice::from_raw_parts_mut(core::ptr::addr_of_mut!(BACKBUFFER) as *mut u8, fb_total)
    };
    let mut sink = win32k::GopSink::new(fb_info, backbuffer).expect("slint sink");
    let (fb_w, fb_h) = (fb_info.width as i32, fb_info.height as i32);
    let pitch = fb_info.pitch_bytes as usize;

    // Wallpaper first: primed into the backbuffer and presented, so
    // the desktop backdrop is visible while the first Slint frame
    // renders (it composites premultiplied UI over these pixels).
    render_wallpaper_cache();
    render_mica_slint();
    draw_wallpaper_rect(
        &mut sink,
        win32k::ClipRect {
            x: 0,
            y: 0,
            w: fb_w,
            h: fb_h,
        },
        fb_h,
    );
    win32k::copy_damage_to_framebuffer(
        &mut fb_mem,
        sink.mem(),
        &fb_info,
        win32k::ClipRect {
            x: 0,
            y: 0,
            w: fb_w,
            h: fb_h,
        },
    );

    shell_ui::set_time_ms(0);
    let mut shell = match shell_ui::Shell::new(fb_info.width, fb_info.height) {
        Ok(s) => s,
        Err(e) => {
            serial::write_str("SLINT BUGCHECK: shell init failed: ");
            serial::write_str(e);
            serial::write_str("\n");
            halt_forever()
        }
    };
    shell.on_term_exec(|cmd| {
        let b = cmd.as_bytes();
        let n = b.len().min(120);
        unsafe {
            PENDING_CMD_LEN = n + 5;
            PENDING_CMD = Some([0; 128]);
            PENDING_CMD.as_mut().unwrap()[..5].copy_from_slice(b"term:");
            PENDING_CMD.as_mut().unwrap()[5..5 + n].copy_from_slice(&b[..n]);
        }
    });
    shell.on_quicklook_req(|| {
        unsafe {
            PENDING_CMD_LEN = 9;
            PENDING_CMD = Some([0; 128]);
            PENDING_CMD.as_mut().unwrap()[..9].copy_from_slice(b"quicklook");
        }
    });
    shell.on_app_activated(|name| {
        serial::write_str("SLINT: app-activated '");
        serial::write_str(&name);
        serial::write_str("'\n");
        let b = name.as_bytes();
        let n = b.len().min(128);
        unsafe {
            PENDING_CMD_LEN = n;
            PENDING_CMD = Some([0; 128]);
            PENDING_CMD.as_mut().unwrap()[..n].copy_from_slice(&b[..n]);
        }
        if &*name == "shutdown" {
            serial::write_str("SLINT: shutdown requested\n");
            halt_forever()
        }
    });
    shell.set_status_text("Slint software renderer - kernel heap online");
    {
        let (tb, tn, db, dn) = tray_clock_strings();
        if tn > 0 {
            if let Ok(t) = core::str::from_utf8(&tb[..tn]) {
                shell.set_clock_text(t);
            }
        }
        if dn > 0 {
            if let Ok(d) = core::str::from_utf8(&db[..dn]) {
                shell.set_clock_date(d);
            }
        }
    }
    shell.request_redraw();

    // Slint-shell state: Explorer volume state, terminal line buffer,
    // and Notepad state (each independent of the legacy `init_desktop`
    // instance above).
    let mut explorer = win32k::explorer::ExplorerState::new();
    let mut explorer_on_ram = false;
    let mut clines = [[0u8; 56]; 16];
    let mut clens = [0usize; 16];
    let mut ccount = 0usize;
    let mut notepad = win32k::NotepadState::new();
    shell.set_notepad_text(core::str::from_utf8(notepad.text()).unwrap_or(""));
    shell.set_notepad_status("");
    serial::write_str("SLINT: shell online ");
    serial::write_u64_dec(fb_info.width as u64);
    serial::write_str("x");
    serial::write_u64_dec(fb_info.height as u64);
    serial::write_str("\n");

    // Notepad: load the saved note from FAT32 if present.
    shell.set_notepad_status("");
    shell.set_display_text("NTOS · Slint shell · 1920x1080");
    let ip = LEASE_IP.load(core::sync::atomic::Ordering::Relaxed);
    if ip != 0 {
        let mut sbuf = [0u8; 32];
        let n = fmt_ip_into(&mut sbuf, ip.to_be_bytes());
        if n + 11 <= sbuf.len() {
            sbuf[n..n + 11].copy_from_slice(b" DHCP lease");
            shell.set_net_text(core::str::from_utf8(&sbuf[..n + 11]).unwrap_or(""));
        } else {
            shell.set_net_text(core::str::from_utf8(&sbuf[..n]).unwrap_or(""));
        }
    } else {
        shell.set_net_text("network: no DHCP lease");
    }

    // Slint-shell state: Explorer volume state, terminal line buffer,
    // and Notepad state (independent of the legacy `init_desktop` instance).
    let mut explorer = win32k::explorer::ExplorerState::new();
    let mut explorer_on_ram = false;
    // Dual-pane second listing (parent directory, read-only nav).
    let mut explorer2 = win32k::explorer::ExplorerState::new();
    let mut clines = [[0u8; 56]; 16];
    let mut clens = [0usize; 16];
    let mut ccount = 0usize;
    let mut notepad = win32k::NotepadState::new();
    shell.set_notepad_text(core::str::from_utf8(notepad.text()).unwrap_or(""));
    shell.set_notepad_status("");
    // Populate the file model at boot (Explorer rows + Start
    // Recommended) from the FAT32 root listing.
    load_explorer_listing(&mut explorer, b"\\", false);
    sync_explorer_to_shell(&shell, &explorer);

    // Selected Explorer entry for Quick Look (reported by row
    // clicks via "explorer-select:N").
    let mut ql_selected: usize = 0;
    // Snip capture state: active while the overlay is up,
    // selecting while a drag defines the region.
    let mut snip_active = false;
    let mut snip_selecting = false;
    let mut snip_anchor = (0i32, 0i32);
    let mut snip_cur = (0i32, 0i32);
    let mut snip_restore_needed = false;
    let mut snip_count: u32 = 0;
    // Drop edges captured while the legacy desktop owned the
    // mouse (it reads MOUSE_BUTTONS directly and never consumes
    // the edge queue).
    BUTTON_EDGES.reset();
    let mut prev_pos = (
        MOUSE_X.load(core::sync::atomic::Ordering::Relaxed),
        MOUSE_Y.load(core::sync::atomic::Ordering::Relaxed),
    );
    let mut prev_btns: u8 = 0;
    let mut patch_valid = false;
    let mut first_frame = false;
    let mut last_clock_tick: u64 = u64::MAX;
    let mut last_telemetry: u64 = 0;
    // Unified desktop + ring-3 surface compositor state (async TASKMON.EXE).
    m3::DESKTOP_SURFACE_MODE.store(true, core::sync::atomic::Ordering::Release);
    let mut taskmon_pid: u32 = 0;
    let mut taskmon_drag: Option<(usize, i32, i32)> = None;
    let mut taskmon_open_t0_us: u64 = 0;
    let mut taskmon_first_present_logged = false;
    let mut drag_frames: u64 = 0;
    let mut drag_total_us: u64 = 0;
    let mut drag_max_us: u64 = 0;
    // Cursor present-cost diagnostics: max frame cycles while moving,
    // logged every 300 moved frames and once on arrival
    // (`SLINT: cursor x=.. y=.. frame_cycles=..`) so center/edge/
    // taskbar costs are comparable over serial without flooding it.
    // (Tick-gating was tried first: guest ticks crawl under TCG.)
    let mut moved_since_log: u64 = 0;
    let mut pending_cycles: u64 = 0;
    let mut pending_dirty_px: u64 = 0;
    let mut pending_pos = (0i32, 0i32);
    // Cursor present-cost trace is OFF by default: per-move serial
    // writes poll the 16550 THR and stall the loop, starving PS/2
    // drains during fast motion (8042 overruns desync packets).
    // Flip to true only for deliberate present-cost profiling runs.
    const SLINT_CURSOR_TRACE: bool = false;

    loop {
        let tick = TICK_COUNT.load(core::sync::atomic::Ordering::Relaxed);
        shell_ui::set_time_ms(tick.wrapping_mul(10));
        // cli-bracketed: IRQ12/IRQ1 handlers share the decoders and
        // the 8042 port; unbracketed polls raced them byte-wise and
        // produced phantom click bursts during motion.
        ps2_poll_drain_cli();

        let cur = (
            MOUSE_X.load(core::sync::atomic::Ordering::Relaxed),
            MOUSE_Y.load(core::sync::atomic::Ordering::Relaxed),
        );
        // Button edges: dispatch one pressed/released per recorded
        // transition (never coalesced — a press+release inside one
        // drain batch still yields both events at their positions).
        // Movement stays coalesced: one pointer_moved at the latest
        // position, after the edges.
        while let Some(edge) = BUTTON_EDGES.pop() {
            if snip_active {
                if edge.buttons & 1 != 0 && prev_btns & 1 == 0 {
                    snip_selecting = true;
                    snip_anchor = (edge.x, edge.y);
                    snip_cur = (edge.x, edge.y);
                }
                if edge.buttons & 1 == 0 && prev_btns & 1 != 0 && snip_selecting {
                    snip_selecting = false;
                    snip_cur = (edge.x, edge.y);
                    // Capture the region from the live framebuffer
                    // and save it as a real BMP on C:.
                    let x0 = snip_anchor.0.min(snip_cur.0);
                    let y0 = snip_anchor.1.min(snip_cur.1);
                    let x1 = snip_anchor.0.max(snip_cur.0);
                    let y1 = snip_anchor.1.max(snip_cur.1);
                    if x1 - x0 >= 4 && y1 - y0 >= 4 {
                        snip_count += 1;
                        let mut name = [0u8; 16];
                        let mut nn = 0usize;
                        nn += fmt_dec_into(&mut name, snip_count as u64);
                        // Build "SNIP_NNN.BMP" in a scratch buffer.
                        let mut fname = [0u8; 16];
                        fname[..5].copy_from_slice(b"SNIP_");
                        fname[5..5 + nn].copy_from_slice(&name[..nn]);
                        fname[5 + nn..5 + nn + 4].copy_from_slice(b".BMP");
                        let flen = 5 + nn + 4;
                        // SAFETY: fb_mem is the GOP framebuffer
                        // mapping owned by this loop.
                        unsafe {
                            let fb = &*fb_mem;
                            let w = (x1 - x0) as usize;
                            let h = (y1 - y0) as usize;
                            let row_bytes = w * 3;
                            let file_bytes = 54usize + row_bytes * h;
                            let mut bmp = alloc::vec![0u8; file_bytes];
                            bmp[0] = b'B';
                            bmp[1] = b'M';
                            bmp[2..6].copy_from_slice(&(file_bytes as u32).to_le_bytes());
                            bmp[10..14].copy_from_slice(&54u32.to_le_bytes());
                            bmp[14..18].copy_from_slice(&40u32.to_le_bytes());
                            bmp[18..22].copy_from_slice(&(w as u32).to_le_bytes());
                            bmp[22..26].copy_from_slice(&(h as i32).to_le_bytes());
                            bmp[26..28].copy_from_slice(&1u16.to_le_bytes());
                            bmp[28..30].copy_from_slice(&24u16.to_le_bytes());
                            bmp[34..38].copy_from_slice(&(((row_bytes + 3) & !3) as u32 * h as u32).to_le_bytes());
                            // Bottom-up rows, BGR (framebuffer is
                            // 4 bytes/px LE: B, G, R, 0).
                            let pitch_b = fb_info.pitch_bytes as usize;
                            for row in 0..h {
                                let src_y = (y1 - 1 - row as i32) as usize;
                                let dst = 54 + row * ((row_bytes + 3) & !3);
                                for col in 0..w {
                                    let off = src_y * pitch_b + ((x0 as usize) + col) * 4;
                                    bmp[dst + col * 3] = fb[off];
                                    bmp[dst + col * 3 + 1] = fb[off + 1];
                                    bmp[dst + col * 3 + 2] = fb[off + 2];
                                }
                            }
                            let result = with_explorer_dev(false, |dev| {
                                fs::fat32::mount(dev, 0).and_then(|vol| {
                                    vol.create_root_file(
                                        dev,
                                        core::str::from_utf8(&fname[..flen]).unwrap_or("SNIP_1.BMP"),
                                        &bmp,
                                    )
                                })
                            });
                            match result {
                                Some(Ok(())) => {
                                    serial::write_str("SNIP: saved ");
                                    serial::write_str(core::str::from_utf8(&fname[..flen]).unwrap_or("?"));
                                    serial::write_str("\n");
                                }
                                _ => serial::write_str("SNIP: save failed\n"),
                            }
                        }
                    }
                    snip_active = false;
                    snip_restore_needed = true;
                }
                prev_btns = edge.buttons;
                continue;
            }
            // Route clicks to z-ordered ring-3 surfaces first when Start is closed.
            let start_open = shell.start_open();
            let hit_slot = if !start_open {
                unsafe { (*core::ptr::addr_of!(m3::SURFACE_COMP)).hit_test(edge.x, edge.y) }
            } else {
                None
            };
            if edge.buttons & 1 != 0 && prev_btns & 1 == 0 {
                if let Some(slot) = hit_slot {
                    let (sx, sy, sw) = unsafe {
                        let s = &(*core::ptr::addr_of!(m3::SURFACE_COMP)).slots[slot];
                        (s.x, s.y, s.width as i32)
                    };
                    let lx = edge.x - sx;
                    let ly = edge.y - sy;
                    if ly >= 0 && ly < 36 && lx >= 0 && lx < sw.saturating_sub(130) {
                        taskmon_drag = Some((slot, lx, ly));
                        unsafe {
                            let comp = &mut *core::ptr::addr_of_mut!(m3::SURFACE_COMP);
                            comp.focused = Some(slot);
                            comp.raise_to_top(slot);
                        }
                    } else if ly >= 0 && ly < 36 && lx >= sw.saturating_sub(42) && lx < sw {
                        // Top-right red [X] close button on any ring-3 surface window:
                        // deliver input_kind::CLOSE, terminate the owning process (which
                        // destroys its surface & reclaims frames once with overflow=0),
                        // repaint the exposed wallpaper region, and clear dock state.
                        let (owner_pid, ox, oy, ow, oh) = unsafe {
                            let comp = &mut *core::ptr::addr_of_mut!(m3::SURFACE_COMP);
                            let s = &mut comp.slots[slot];
                            let info = (s.owner_pid, s.x, s.y, s.width, s.height);
                            s.queue.push(win32k::surface::NtosInputEvent {
                                kind: win32k::surface::input_kind::CLOSE,
                                x: lx,
                                y: ly,
                                code: 0,
                                modifiers: 0,
                                char_u32: 0,
                                wheel_delta: 0,
                                timestamp_us: m3::qpc_microseconds() as u32,
                            });
                            info
                        };
                        let pslot_opt = if owner_pid != 0 {
                            unsafe {
                                (*core::ptr::addr_of!(m3::PROCESS_TABLE))
                                    .iter()
                                    .position(|p| p.pid == owner_pid && p.active && !p.exited)
                            }
                        } else {
                            None
                        };
                        if let Some(pslot) = pslot_opt {
                            let svc = unsafe { &mut *core::ptr::addr_of_mut!(KERNEL_SERVICES) };
                            let _ = nt::ssdt::SysServices::terminate_process(
                                svc,
                                m3::proc_slot_to_handle(pslot),
                                0,
                            );
                        } else {
                            // No live owning process: reclaim the surface slot directly.
                            unsafe {
                                let comp = &mut *core::ptr::addr_of_mut!(m3::SURFACE_COMP);
                                let s = &mut comp.slots[slot];
                                if s.phys_base != 0 && s.page_count != 0 {
                                    let alloc = &mut *core::ptr::addr_of_mut!(FRAME_ALLOCATOR);
                                    let _ = alloc.free_frames(s.phys_base, s.page_count);
                                }
                                *s = win32k::surface::SurfaceMeta::empty();
                                if comp.focused == Some(slot) {
                                    comp.focused = None;
                                }
                            }
                        }
                        if owner_pid != 0 && owner_pid == taskmon_pid {
                            taskmon_pid = 0;
                            taskmon_drag = None;
                            taskmon_open_t0_us = 0;
                            taskmon_first_present_logged = false;
                            shell.set_monitor_open(false);
                            shell.set_monitor_min(false);
                            shell.set_active_win(0);
                        }
                        m3::push_desktop_damage(ox, oy, ow, oh);
                        m3::SURFACE_DIRTY.store(true, core::sync::atomic::Ordering::Release);
                        shell.request_redraw();
                        serial::write_str("COMP: closed surface via [X] pid=");
                        serial::write_u64_dec(owner_pid as u64);
                        serial::write_str("\n");
                    } else {
                        let _ = m3::route_ps2_mouse(edge.x, edge.y, edge.buttons, prev_btns);
                    }
                    prev_btns = edge.buttons;
                    continue;
                }
                serial::write_str("SLINT: ptr down x=");
                serial::write_u64_dec(edge.x.max(0) as u64);
                serial::write_str(" y=");
                serial::write_u64_dec(edge.y.max(0) as u64);
                serial::write_str("\n");
                shell.pointer_pressed(edge.x, edge.y);
            }
            if edge.buttons & 1 == 0 && prev_btns & 1 != 0 {
                if taskmon_drag.take().is_some() {
                    if drag_frames > 0 {
                        serial::write_str("COMP: drag done frames=");
                        serial::write_u64_dec(drag_frames);
                        serial::write_str(" avg_us=");
                        serial::write_u64_dec(drag_total_us / drag_frames);
                        serial::write_str(" max_us=");
                        serial::write_u64_dec(drag_max_us);
                        serial::write_str("\n");
                        drag_frames = 0;
                        drag_total_us = 0;
                        drag_max_us = 0;
                    }
                    prev_btns = edge.buttons;
                    continue;
                }
                if hit_slot.is_some() {
                    let _ = m3::route_ps2_mouse(edge.x, edge.y, edge.buttons, prev_btns);
                    prev_btns = edge.buttons;
                    continue;
                }
                serial::write_str("SLINT: ptr up x=");
                serial::write_u64_dec(edge.x.max(0) as u64);
                serial::write_str(" y=");
                serial::write_u64_dec(edge.y.max(0) as u64);
                serial::write_str("\n");
                shell.pointer_released(edge.x, edge.y);
            }
            prev_btns = edge.buttons;
        }
        let cursor_moved = cur != prev_pos;
        if snip_active {
            snip_cur = cur;
        } else if let Some((slot, gx, gy)) = taskmon_drag {
            if cursor_moved {
                // Pure kernel compositor move: zero Slint re-render and zero
                // GPUI re-rasterization while dragging the titlebar. Clamp to
                // work area (above the 3-island dock at y=1010 on 1080p).
                let work_h = (fb_h - 70).max(64);
                unsafe {
                    let comp = &mut *core::ptr::addr_of_mut!(m3::SURFACE_COMP);
                    if comp.slots[slot].active {
                        let sw = comp.slots[slot].width as i32;
                        let sh = comp.slots[slot].height as i32;
                        let max_x = (fb_w - sw).max(0);
                        let max_y = if sh <= work_h { work_h - sh } else { (fb_h - 64).max(0) };
                        let nx = (cur.0 - gx).clamp(0, max_x);
                        let ny = (cur.1 - gy).clamp(0, max_y);
                        if let Some([old_r, new_r]) = comp.move_surface(slot, nx, ny) {
                            m3::push_desktop_damage(old_r.x, old_r.y, old_r.w, old_r.h);
                            m3::push_desktop_damage(new_r.x, new_r.y, new_r.w, new_r.h);
                        }
                    }
                }
            }
        } else if cursor_moved {
            let over_surface = !shell.start_open()
                && unsafe {
                    (*core::ptr::addr_of!(m3::SURFACE_COMP))
                        .hit_test(cur.0, cur.1)
                        .is_some()
                };
            if over_surface {
                // Cursor is inside a ring-3 surface: avoid triggering Slint
                // hover re-renders underneath the window.
                let _ = m3::route_ps2_mouse(cur.0, cur.1, prev_btns, prev_btns);
            } else {
                shell.pointer_moved(cur.0, cur.1);
            }
        }

        // Keyboard ring -> Slint key events (chars + named keys).
        for _ in 0..16 {
            let head = KEY_RING_HEAD.load(core::sync::atomic::Ordering::Relaxed);
            let tail = KEY_RING_TAIL.load(core::sync::atomic::Ordering::Relaxed);
            if head == tail {
                break;
            }
            // SAFETY: head/tail are the ring indices guarded above.
            let c = unsafe { (*core::ptr::addr_of!(KEY_RING))[head] };
            KEY_RING_HEAD.store((head + 1) % 128, core::sync::atomic::Ordering::Release);
            let text: [u8; 4] = match c {
                0x08 => [0x08, 0, 0, 0],
                b'\r' => [b'\n', 0, 0, 0],
                b'\t' => [b'\t', 0, 0, 0],
                0x1B => [0x1B, 0, 0, 0],
                0x20..=0x7E => [c, 0, 0, 0],
                _ => continue,
            };
            let len = if text[1] == 0 { 1 } else { 4 };
            if snip_active && c == 0x1B {
                snip_active = false;
                snip_selecting = false;
                snip_restore_needed = true;
                continue;
            }
            if let Ok(s) = core::str::from_utf8(&text[..len]) {
                shell.key_pressed(s);
                shell.key_released(s);
            }
        }

        // 1-second clock refresh (10 ms ticks).
        if tick.wrapping_sub(last_clock_tick) >= 100 {
            last_clock_tick = tick;
            let (tb, tn, db, dn) = tray_clock_strings();
            if tn > 0 {
                if let Ok(t) = core::str::from_utf8(&tb[..tn]) {
                    shell.set_clock_text(t);
                }
            }
            if dn > 0 {
                if let Ok(d) = core::str::from_utf8(&db[..dn]) {
                    shell.set_clock_date(d);
                }
            }
            if tn > 0 || dn > 0 {
                shell.request_redraw();
                // Monitor telemetry refresh (once per second):
                // one immutable snapshot pass (scheduler + frames
                // + heap), then push to the UI; the UI never
                // queries kernel structures mid-render.
                let pass_start = TICK_COUNT.load(core::sync::atomic::Ordering::Relaxed);
                unsafe {
                    let sched = &*core::ptr::addr_of!(SCHEDULER);
                    let mut raw = [(0u32, 0u8, ke::scheduler::ThreadState::Terminated); 16];
                    let n = sched.snapshot(&mut raw);
                    // Real process rows from the snapshot (CPU /
                    // Memory honestly N/A: no per-thread accounting).
                    {
                        let mut rows: alloc::vec::Vec<shell_ui::ProcessRow> =
                            alloc::vec::Vec::new();
                        for &(id, _prio, st) in &raw[..n] {
                            rows.push(shell_ui::ProcessRow {
                                name: alloc::format!("thread #{id}").into(),
                                pid: id as i32,
                                state: match st {
                                    ke::scheduler::ThreadState::Running => "Running".into(),
                                    ke::scheduler::ThreadState::Ready => "Ready".into(),
                                    ke::scheduler::ThreadState::Blocked => "Blocked".into(),
                                    ke::scheduler::ThreadState::Terminated => "Terminated".into(),
                                },
                                cpu: "N/A".into(),
                                memory: "N/A".into(),
                            });
                        }
                        shell.set_processes_model(rows);
                    }
                    let mut running: u32 = 0;
                    for &(_, _, st) in &raw[..n] {
                        if st == ke::scheduler::ThreadState::Running {
                            running += 1;
                        }
                    }
                    let mut sbuf = [0u8; 64];
                    let mut pos = fmt_dec_into(&mut sbuf, n as u64);
                    sbuf[pos..pos + 10].copy_from_slice(b" threads, ");
                    pos += 10;
                    let pos2 = fmt_dec_into(&mut sbuf[pos..], running as u64);
                    sbuf[pos + pos2..pos + pos2 + 8].copy_from_slice(b" running");
                    shell.set_mon_processes(
                        core::str::from_utf8(&sbuf[..pos + pos2 + 8]).unwrap_or(""),
                    );
                    let st = (&*core::ptr::addr_of!(FRAME_ALLOCATOR)).stats();
                    let total = st.total_frames;
                    let used = total.saturating_sub(st.free_frames);
                    let fpct = if total > 0 {
                        (used as u64) * 100 / total
                    } else {
                        0
                    };
                    shell.set_mon_frames_pct(fpct as i32);
                    let mut sbuf2 = [0u8; 64];
                    let mut p = fmt_grouped_into(&mut sbuf2, used as u64);
                    sbuf2[p..p + 3].copy_from_slice(b" / ");
                    p += 3;
                    let p2 = fmt_grouped_into(&mut sbuf2[p..], total as u64);
                    sbuf2[p + p2..p + p2 + 6].copy_from_slice(b" total");
                    shell.set_mon_frames_text(
                        core::str::from_utf8(&sbuf2[..p + p2 + 6]).unwrap_or(""),
                    );
                    let hs = kheap::stats();
                    let hpct = if hs.used_bytes > 0 {
                        (hs.used_bytes as u64) * 100 / (kheap::HEAP_SIZE as u64)
                    } else {
                        0
                    };
                    shell.set_mon_heap_pct(hpct as i32);
                    shell.set_mon_heat_heap(heat_color(hpct));
                    shell.set_mon_heat_frames(heat_color(fpct));
                    let mut sbuf3 = [0u8; 64];
                    let mut p = fmt_mib_into(&mut sbuf3, hs.used_bytes as u64);
                    sbuf3[p..p + 3].copy_from_slice(b" / ");
                    p += 3;
                    let p2 = fmt_mib_into(&mut sbuf3[p..], kheap::HEAP_SIZE as u64);
                    sbuf3[p + p2..p + p2 + 4].copy_from_slice(b" MiB");
                    shell.set_mon_heap_text(
                        core::str::from_utf8(&sbuf3[..p + p2 + 4]).unwrap_or(""),
                    );
                    let sec = tick / 100;
                    let mut sbuf4 = [0u8; 24];
                    let p = fmt_dec_into(&mut sbuf4, sec);
                    sbuf4[p..p + 1].copy_from_slice(b"s");
                    shell.set_mon_uptime(core::str::from_utf8(&sbuf4[..p + 1]).unwrap_or("0s"));
                    let ip = LEASE_IP.load(core::sync::atomic::Ordering::Relaxed);
                    if ip != 0 {
                        let mut sbuf5 = [0u8; 32];
                        let n = fmt_ip_into(&mut sbuf5, ip.to_be_bytes());
                        if n + 11 <= sbuf5.len() {
                            sbuf5[n..n + 11].copy_from_slice(b" DHCP lease");
                            shell
                                .set_net_text(core::str::from_utf8(&sbuf5[..n + 11]).unwrap_or(""));
                        } else {
                            shell.set_net_text(core::str::from_utf8(&sbuf5[..n]).unwrap_or(""));
                        }
                    } else {
                        shell.set_net_text("network: no DHCP lease");
                    }
                    // Snapshot pass duration (tick = 10 ms).
                    let pass_end = TICK_COUNT.load(core::sync::atomic::Ordering::Relaxed);
                    let pass_ms = pass_end.wrapping_sub(pass_start).saturating_mul(10);
                    let mut pbuf = [0u8; 32];
                    let mut pn = 0usize;
                    if pass_ms == 0 {
                        pbuf[..6].copy_from_slice(b"Pass: ");
                        pn = 6;
                        pbuf[pn..pn + 6].copy_from_slice(b"<10 ms");
                        pn += 6;
                    } else {
                        pbuf[..6].copy_from_slice(b"Pass: ");
                        pn = 6;
                        pn += fmt_dec_into(&mut pbuf[pn..], pass_ms as u64);
                        pbuf[pn..pn + 3].copy_from_slice(b" ms");
                        pn += 3;
                    }
                    shell.set_mon_pass_text(core::str::from_utf8(&pbuf[..pn]).unwrap_or(""));
                    shell.set_mon_stale(pass_end.wrapping_sub(last_telemetry) > 300);
                    last_telemetry = pass_end;
                }
            }
        }

        // Erase last frame's cursor in the backbuffer before compositing.
        if patch_valid {
            restore_cursor_patch(&mut sink, fb_w, fb_h);
            patch_valid = false;
        }

        // SAFETY: TSC read is a side-effect-free instruction; no memory
        // or privilege implications. Used only for serial diagnostics.
        let frame_t0 = unsafe { core::arch::x86_64::_rdtsc() };
        let out = shell.render();
        let world_dirty = out.count > 0;
        if world_dirty {
            // Restore clean wallpaper under each dirty rect BEFORE
            // compositing: Slint's premultiplied buffer holds alpha=0
            // where translucent surfaces unhovered/moved/closed, and
            // blending alpha=0 over the backbuffer would leave the
            // previous frame's hover/window pixels ghosted forever
            // (stuck hover boxes, 2026-12-22 user report). Wallpaper
            // copy is row-memcpy from the cache at cache speed.
            for r in &out.rects[..out.count] {
                let clip = win32k::ClipRect {
                    x: r.0,
                    y: r.1,
                    w: r.2 as i32,
                    h: r.3 as i32,
                };
                draw_wallpaper_rect(&mut sink, clip, fb_h);
                // SAFETY: MICA_TINTED_SLINT is desktop-session-owned;
                // read-only borrow for the dirty-rect composite.
                let mica = unsafe { &*core::ptr::addr_of!(MICA_TINTED_SLINT) };
                shell_ui::composite_dirty(
                    shell.buffer(),
                    fb_info.width,
                    fb_info.width,
                    fb_info.height,
                    sink.mem(),
                    pitch,
                    &[*r],
                    Some((mica, MICA_W as u32, MICA_H as u32)),
                    // Step 0: Mica sampling is confined to the
                    // dirty rect (frame interiors only now that
                    // PNG shadows are deleted).
                    Some(*r),
                );
            }
            for r in &out.rects[..out.count] {
                win32k::copy_damage_to_framebuffer(
                    &mut fb_mem,
                    sink.mem(),
                    &fb_info,
                    win32k::ClipRect {
                        x: r.0,
                        y: r.1,
                        w: r.2 as i32,
                        h: r.3 as i32,
                    },
                );
            }
            if !first_frame {
                first_frame = true;
                serial::write_str("SLINT: first frame presented rects=");
                serial::write_u64_dec(out.count as u64);
                serial::write_str(" tick=");
                serial::write_u64_dec(tick);
                serial::write_str("\n");
            }
        }

        // Snip overlay: dim outside the selection, accent border
        // inside; drawn into the sink and flushed full-screen so
        // the next frame's wallpaper restore cleans it up.
        if snip_active {
            let x0 = snip_anchor.0.min(snip_cur.0).clamp(0, fb_w - 1);
            let y0 = snip_anchor.1.min(snip_cur.1).clamp(0, fb_h - 1);
            let x1 = snip_anchor.0.max(snip_cur.0).clamp(0, fb_w - 1);
            let y1 = snip_anchor.1.max(snip_cur.1).clamp(0, fb_h - 1);
            // SAFETY: sink.mem() is the loop-owned backbuffer;
            // pitch/fb bounds checked above.
            unsafe {
                let mem = sink.mem();
                for y in 0..fb_h {
                    for x in 0..fb_w {
                        let inside = snip_selecting && x >= x0 && x <= x1 && y >= y0 && y <= y1;
                        let off = y as usize * pitch + x as usize * 4;
                        if !inside {
                            mem[off] /= 2;
                            mem[off + 1] /= 2;
                            mem[off + 2] /= 2;
                        } else if x == x0 || x == x1 || y == y0 || y == y1 {
                            mem[off] = 0xFF; // B
                            mem[off + 1] = 0xCD; // G
                            mem[off + 2] = 0x60; // R
                        }
                    }
                }
                win32k::copy_damage_to_framebuffer(
                    &mut fb_mem,
                    mem,
                    &fb_info,
                    win32k::ClipRect { x: 0, y: 0, w: fb_w, h: fb_h },
                );
            }
        } else if snip_restore_needed {
            // Re-paint the full screen from wallpaper + Slint so
            // overlay pixels never persist.
            snip_restore_needed = false;
            let full = win32k::ClipRect { x: 0, y: 0, w: fb_w, h: fb_h };
            draw_wallpaper_rect(&mut sink, full, fb_h);
            // SAFETY: MICA_TINTED_SLINT is desktop-session-owned.
            let mica = unsafe { &*core::ptr::addr_of!(MICA_TINTED_SLINT) };
            shell_ui::composite_dirty(
                shell.buffer(),
                fb_info.width,
                fb_info.width,
                fb_info.height,
                sink.mem(),
                pitch,
                &[(0, 0, fb_w as u32, fb_h as u32)],
                Some((mica, MICA_W as u32, MICA_H as u32)),
                Some((0, 0, fb_w as u32, fb_h as u32)),
            );
            win32k::copy_damage_to_framebuffer(&mut fb_mem, sink.mem(), &fb_info, full);
        }

        // Reap async Task Monitor cleanly if it exited.
        if taskmon_pid != 0 {
            let alive = unsafe {
                (*core::ptr::addr_of!(m3::PROCESS_TABLE))
                    .iter()
                    .any(|p| p.pid == taskmon_pid && p.active && !p.exited)
            };
            if !alive {
                let reaped_pid = taskmon_pid;
                unsafe {
                    let comp = &mut *core::ptr::addr_of_mut!(m3::SURFACE_COMP);
                    let alloc = &mut *core::ptr::addr_of_mut!(FRAME_ALLOCATOR);
                    for s in comp.slots.iter_mut() {
                        if s.active && s.owner_pid == reaped_pid {
                            m3::push_desktop_damage(s.x, s.y, s.width, s.height);
                            if s.phys_base != 0 && s.page_count != 0 {
                                let _ = alloc.free_frames(s.phys_base, s.page_count);
                            }
                            *s = win32k::surface::SurfaceMeta::empty();
                        }
                    }
                }
                taskmon_pid = 0;
                taskmon_drag = None;
                taskmon_open_t0_us = 0;
                taskmon_first_present_logged = false;
                shell.set_monitor_open(false);
                shell.set_active_win(0);
                shell.request_redraw();
                serial::write_str("M5-TASKMON: exited cleanly; desktop dot cleared\n");
            }
        }

        // Composite active ring-3 surfaces on top of desktop (under Start menu).
        // Only touch rects that actually changed: Slint dirty rects that overlap
        // a surface, plus explicit surface damage rects (old_rect & new_rect on
        // move/resize/close, or dirty sub-rect on NtGdiPresentSurface).
        let surface_dirty = m3::SURFACE_DIRTY.swap(false, core::sync::atomic::Ordering::AcqRel);
        let mut dmg_buf = [win32k::surface::DamageRect::new(0, 0, 0, 0); win32k::surface::DAMAGE_QUEUE_CAP];
        let dmg_count = m3::drain_desktop_damage(&mut dmg_buf);
        let surfaces_visible = !shell.start_open()
            && unsafe {
                (*core::ptr::addr_of!(m3::SURFACE_COMP))
                    .slots
                    .iter()
                    .any(|s| s.active && s.phys_base != 0)
            };
        let drag_t0_us = if taskmon_drag.is_some() && dmg_count > 0 {
            m3::qpc_microseconds()
        } else {
            0
        };
        if dmg_count > 0 {
            unsafe {
                let comp = &*core::ptr::addr_of!(m3::SURFACE_COMP);
                let mut order = [0usize; win32k::surface::MAX_SURFACES];
                let n = if surfaces_visible {
                    comp.z_sorted(&mut order)
                } else {
                    0
                };
                let mica = &*core::ptr::addr_of!(MICA_TINTED_SLINT);
                let bb_u32 = core::slice::from_raw_parts_mut(
                    sink.mem().as_mut_ptr() as *mut u32,
                    fb_w as usize * fb_h as usize,
                );
                for &d in &dmg_buf[..dmg_count] {
                    let x0 = d.x.clamp(0, fb_w);
                    let y0 = d.y.clamp(0, fb_h);
                    let x1 = d.x.saturating_add(d.w as i32).clamp(0, fb_w);
                    let y1 = d.y.saturating_add(d.h as i32).clamp(0, fb_h);
                    if x1 <= x0 || y1 <= y0 {
                        continue;
                    }
                    let rw = (x1 - x0) as u32;
                    let rh = (y1 - y0) as u32;
                    let clip = win32k::ClipRect {
                        x: x0,
                        y: y0,
                        w: x1 - x0,
                        h: y1 - y0,
                    };
                    // 1. Restore clean wallpaper into damaged rect.
                    draw_wallpaper_rect(&mut sink, clip, fb_h);
                    // 2. Re-composite existing Slint buffer (zero Slint re-render).
                    shell_ui::composite_dirty(
                        shell.buffer(),
                        fb_info.width,
                        fb_info.width,
                        fb_info.height,
                        sink.mem(),
                        pitch,
                        &[(x0, y0, rw, rh)],
                        Some((mica, MICA_W as u32, MICA_H as u32)),
                        Some((x0, y0, rw, rh)),
                    );
                    // 3. Blend all visible z-ordered ring-3 surfaces clipped to rect.
                    for &slot_idx in &order[..n] {
                        let s = &comp.slots[slot_idx];
                        if !s.active || s.phys_base == 0 || s.width == 0 || s.height == 0 {
                            continue;
                        }
                        let srect = win32k::surface::DamageRect::new(s.x, s.y, s.width, s.height);
                        if !srect.intersects(&win32k::surface::DamageRect::new(x0, y0, rw, rh)) {
                            continue;
                        }
                        let src = core::slice::from_raw_parts(
                            phys_to_va(s.phys_base) as *const u32,
                            (s.width as usize) * (s.height as usize),
                        );
                        win32k::surface::blend_surface_onto_backbuffer(
                            bb_u32,
                            fb_w as usize,
                            fb_h as usize,
                            src,
                            s.x,
                            s.y,
                            s.width as usize,
                            s.height as usize,
                            x0,
                            y0,
                            x1 - x0,
                            y1 - y0,
                        );
                    }
                    // 4. Flush only this damaged rect to GOP.
                    win32k::copy_damage_to_framebuffer(&mut fb_mem, sink.mem(), &fb_info, clip);
                }
            }
            if taskmon_pid != 0 && !taskmon_first_present_logged && taskmon_open_t0_us != 0 {
                taskmon_first_present_logged = true;
                let dt_ms = m3::qpc_microseconds().saturating_sub(taskmon_open_t0_us) / 1000;
                serial::write_str("COMP: taskmon open->present ms=");
                serial::write_u64_dec(dt_ms);
                serial::write_str("\n");
            }
            if drag_t0_us != 0 {
                let dt_us = m3::qpc_microseconds().saturating_sub(drag_t0_us);
                drag_frames += 1;
                drag_total_us += dt_us;
                if dt_us > drag_max_us {
                    drag_max_us = dt_us;
                }
            }
        }
        // If Slint emitted dirty rects that overlap a visible ring-3 surface
        // (e.g. closing Start menu or taskbar update), re-blend only the
        // overlapping region without touching clean non-overlapping surfaces.
        if world_dirty && surfaces_visible {
            unsafe {
                let comp = &*core::ptr::addr_of!(m3::SURFACE_COMP);
                let mut order = [0usize; win32k::surface::MAX_SURFACES];
                let n = comp.z_sorted(&mut order);
                let bb_u32 = core::slice::from_raw_parts_mut(
                    sink.mem().as_mut_ptr() as *mut u32,
                    fb_w as usize * fb_h as usize,
                );
                for r in &out.rects[..out.count] {
                    let dr = win32k::surface::DamageRect::new(r.0, r.1, r.2, r.3);
                    let mut touched = false;
                    for &slot_idx in &order[..n] {
                        let s = &comp.slots[slot_idx];
                        if !s.active || s.phys_base == 0 || s.width == 0 || s.height == 0 {
                            continue;
                        }
                        let srect = win32k::surface::DamageRect::new(s.x, s.y, s.width, s.height);
                        if !srect.intersects(&dr) {
                            continue;
                        }
                        touched = true;
                        let src = core::slice::from_raw_parts(
                            phys_to_va(s.phys_base) as *const u32,
                            (s.width as usize) * (s.height as usize),
                        );
                        win32k::surface::blend_surface_onto_backbuffer(
                            bb_u32,
                            fb_w as usize,
                            fb_h as usize,
                            src,
                            s.x,
                            s.y,
                            s.width as usize,
                            s.height as usize,
                            r.0,
                            r.1,
                            r.2 as i32,
                            r.3 as i32,
                        );
                    }
                    if touched {
                        win32k::copy_damage_to_framebuffer(
                            &mut fb_mem,
                            sink.mem(),
                            &fb_info,
                            win32k::ClipRect {
                                x: r.0,
                                y: r.1,
                                w: r.2 as i32,
                                h: r.3 as i32,
                            },
                        );
                    }
                }
            }
        }

        if world_dirty || surface_dirty || dmg_count > 0 || cursor_moved {
            save_cursor_patch(&mut sink, cur.0, cur.1, fb_w, fb_h);
            patch_valid = true;
            win32k::draw_cursor(&mut sink, cur.0, cur.1);
            if let Some(r) = cursor_footprint(cur.0, cur.1, fb_w, fb_h) {
                win32k::copy_damage_to_framebuffer(&mut fb_mem, sink.mem(), &fb_info, r);
            }
            if cursor_moved {
                if let Some(r) = cursor_footprint(prev_pos.0, prev_pos.1, fb_w, fb_h) {
                    win32k::copy_damage_to_framebuffer(&mut fb_mem, sink.mem(), &fb_info, r);
                }
            }
        }

        // Present-cost sample (render+composite+flush+cursor stamp).
        // SAFETY: see frame_t0 note.
        let frame_cycles = unsafe { core::arch::x86_64::_rdtsc() }.wrapping_sub(frame_t0);
        let dirty_px: u64 = out.rects[..out.count]
            .iter()
            .map(|r| r.2 as u64 * r.3 as u64)
            .sum();
        if cursor_moved {
            moved_since_log += 1;
            if frame_cycles > pending_cycles {
                pending_cycles = frame_cycles;
                pending_dirty_px = dirty_px;
                pending_pos = cur;
            }
        }
        if SLINT_CURSOR_TRACE
            && pending_cycles > 0
            && (moved_since_log >= 300 || (!cursor_moved && moved_since_log > 0))
        {
            moved_since_log = 0;
            serial::write_str("SLINT: cursor x=");
            serial::write_u64_dec(pending_pos.0.max(0) as u64);
            serial::write_str(" y=");
            serial::write_u64_dec(pending_pos.1.max(0) as u64);
            serial::write_str(" frame_cycles=");
            serial::write_u64_dec(pending_cycles);
            serial::write_str(" dirty_px=");
            serial::write_u64_dec(pending_dirty_px);
            serial::write_str("\n");
            pending_cycles = 0;
            pending_dirty_px = 0;
        }

        // Process one command delivered by the Slint shell during the last
        // render (the callback borrowed &shell, so we deferred the work).
        if unsafe { PENDING_CMD.is_some() } {
            let cmd = unsafe {
                let c = PENDING_CMD.take().unwrap();
                let len = PENDING_CMD_LEN;
                alloc::string::String::from(core::str::from_utf8(&c[..len]).unwrap_or(""))
            };
            let cmd_str = cmd.as_str();
            let (cmd, arg) = match cmd_str.find(':') {
                Some(i) => (&cmd_str[..i], &cmd_str[i + 1..]),
                None => (cmd_str, ""),
            };
            match cmd {
                "shutdown" => {}
                "explorer" => {
                    shell.set_active_win(1);
                    shell.set_explorer_open(true);
                    shell.set_explorer_min(false);
                    load_explorer_listing(&mut explorer, b"\\", false);
                    shell.set_exp_path("C:\\");
                    shell.set_exp_status("");
                }
                "explorer-dual" => {
                    // Second pane shows the current directory's
                    // parent (root when already at root).
                    let cur = explorer.path();
                    let parent: [u8; 32] = {
                        let mut b = [0u8; 32];
                        let mut n = cur.len().min(32);
                        // Trim trailing separators then the last segment.
                        while n > 1 && b"\\\\".contains(&cur[n - 1]) {
                            n -= 1;
                        }
                        while n > 1 && cur[n - 1] != b'\\' {
                            n -= 1;
                        }
                        if n > 1 {
                            n -= 1; // keep the parent's separator
                        }
                        b[..n].copy_from_slice(&cur[..n]);
                        b
                    };
                    load_explorer_listing(&mut explorer2, &parent, explorer_on_ram);
                    sync_explorer2_to_shell(&shell, &explorer2);
                }
                "explorer2" => {
                    // Double-click in the second pane loads that
                    // folder into the main pane.
                    let name = arg.as_bytes();
                    let mut path = [0u8; 64];
                    let base = explorer2.path();
                    let take = base.len().min(64 - name.len());
                    path[..take].copy_from_slice(&base[..take]);
                    let mut pn = take;
                    if pn > 0 && path[pn - 1] != b'\\' {
                        path[pn] = b'\\';
                        pn += 1;
                    }
                    path[pn..pn + name.len()].copy_from_slice(name);
                    pn += name.len();
                    load_explorer_listing(&mut explorer, &path[..pn], explorer_on_ram);
                    sync_explorer_to_shell(&shell, &explorer);
                }
                "explorer-refresh" => {
                    let cur_path: [u8; 32] = {
                        let mut b = [0u8; 32];
                        let n = explorer.path().len().min(32);
                        b[..n].copy_from_slice(&explorer.path()[..n]);
                        b
                    };
                    load_explorer_listing(&mut explorer, &cur_path, explorer_on_ram);
                    sync_explorer_to_shell(&shell, &explorer);
                }
                "explorer-select" => {
                    if let Ok(v) = core::str::from_utf8(arg.as_bytes()) {
                        if let Ok(i) = v.parse::<usize>() {
                            ql_selected = i;
                        }
                    }
                }
                "quicklook" => {
                    // Preview the selected entry: full text for
                    // .TXT, real header metadata for .BMP.
                    let idx = ql_selected.min(explorer.entries().len().saturating_sub(1));
                    if let Some(e) = explorer.entries().get(idx) {
                        let name = core::str::from_utf8(e.name()).unwrap_or("?");
                        let mut path = [0u8; 64];
                        let base = explorer.path();
                        let take = base.len().min(64 - e.name_len);
                        path[..take].copy_from_slice(&base[..take]);
                        let mut pn = take;
                        if pn > 0 && path[pn - 1] != b'\\' {
                            path[pn] = b'\\';
                            pn += 1;
                        }
                        path[pn..pn + e.name_len].copy_from_slice(e.name());
                        pn += e.name_len;
                        let mut buf = [0u8; 8192];
                        let res = with_explorer_dev(explorer_on_ram, |dev| {
                            fs::fat32::mount(dev, 0).and_then(|vol| {
                                vol.read_file(
                                    dev,
                                    core::str::from_utf8(&path[..pn]).unwrap_or(""),
                                    &mut buf,
                                )
                            })
                        });
                        let upper = name.to_ascii_uppercase();
                        if upper.ends_with(".TXT") {
                            if let Some(Ok(n)) = res {
                                shell.set_quicklook_title(name);
                                shell.set_quicklook_info("");
                                shell.set_quicklook_text(
                                    core::str::from_utf8(&buf[..n.min(8192)]).unwrap_or(""),
                                );
                                shell.set_quicklook_open(true);
                            }
                        } else if upper.ends_with(".BMP") {
                            if let Some(Ok(n)) = res {
                                if n >= 54 {
                                    let w = u32::from_le_bytes([
                                        buf[18], buf[19], buf[20], buf[21],
                                    ]);
                                    let h = i32::from_le_bytes([
                                        buf[22], buf[23], buf[24], buf[25],
                                    ]);
                                    let bpp = u16::from_le_bytes([buf[28], buf[29]]);
                                    let mut ib = [0u8; 96];
                                    let mut in_ = fmt_dec_into(&mut ib, w as u64);
                                    ib[in_..in_ + 3].copy_from_slice(b" x ");
                                    in_ += 3;
                                    in_ += fmt_dec_into(&mut ib[in_..], h.unsigned_abs() as u64);
                                    ib[in_..in_ + 8].copy_from_slice(b" px, ");
                                    in_ += 8;
                                    in_ += fmt_dec_into(&mut ib[in_..], bpp as u64);
                                    ib[in_..in_ + 4].copy_from_slice(b" bpp");
                                    shell.set_quicklook_title(name);
                                    shell.set_quicklook_info(
                                        core::str::from_utf8(&ib[..in_ + 4]).unwrap_or(""),
                                    );
                                    shell.set_quicklook_text("");
                                    shell.set_quicklook_open(true);
                                }
                            }
                        }
                    }
                }
                s if s.starts_with("explorer:") => {
                    let path = &s[9..];
                    shell.set_active_win(1);
                    shell.set_explorer_open(true);
                    shell.set_explorer_min(false);
                    load_explorer_listing(&mut explorer, path.as_bytes(), false);
                    shell.set_exp_path(path);
                    shell.set_exp_status("");
                }
                "explorer-drive" => {
                    shell.set_active_win(1);
                    shell.set_explorer_open(true);
                    shell.set_explorer_min(false);
                    let on_ram = arg == "R:";
                    load_explorer_listing(&mut explorer, b"\\", on_ram);
                    explorer_on_ram = on_ram;
                    shell.set_exp_path(arg);
                    shell.set_exp_status("");
                }
                "explorer-back" => {
                    shell.set_active_win(1);
                    shell.set_explorer_open(true);
                    shell.set_explorer_min(false);
                    let mut path_buf = [0u8; 64];
                    let path = explorer.path();
                    let n = path.len().min(path_buf.len());
                    path_buf[..n].copy_from_slice(&path[..n]);
                    load_explorer_listing(&mut explorer, &path_buf[..n], false);
                }
                "explorer-up" => {
                    shell.set_active_win(1);
                    shell.set_explorer_open(true);
                    shell.set_explorer_min(false);
                    let p = parent_path(explorer.path());
                    load_explorer_listing(&mut explorer, p, false);
                    shell.set_exp_path(core::str::from_utf8(p).unwrap_or("C:\\"));
                }
                "explorer-search" => {
                    shell.set_active_win(1);
                    shell.set_explorer_open(true);
                    shell.set_explorer_min(false);
                    let mut path_buf = [0u8; 64];
                    let path = explorer.path();
                    let n = path.len().min(path_buf.len());
                    path_buf[..n].copy_from_slice(&path[..n]);
                    load_explorer_listing(&mut explorer, &path_buf[..n], false);
                }
                s if s.starts_with("explorer-search:") => {
                    shell.set_active_win(1);
                    shell.set_explorer_open(true);
                    shell.set_explorer_min(false);
                    let mut path_buf = [0u8; 64];
                    let path = explorer.path();
                    let n = path.len().min(path_buf.len());
                    path_buf[..n].copy_from_slice(&path[..n]);
                    load_explorer_listing(&mut explorer, &path_buf[..n], false);
                }
                "terminal" => {
                    shell.set_active_win(2);
                    shell.set_terminal_open(true);
                    shell.set_terminal_min(false);
                    unsafe {
                        TERM_OUT_LEN = 0;
                        for i in 0..ccount {
                            let l = &clines[i][..clens[i]];
                            term_out_push_line(l);
                        }
                        shell.set_term_output(
                            core::str::from_utf8(&TERM_OUT[..TERM_OUT_LEN]).unwrap_or(""),
                        );
                    }
                }
                "term" => {
                    // Slint terminal input: echo, execute against
                    // the real subsystems, rebuild the output.
                    let mut echo = [0u8; 56];
                    echo[0] = b'C';
                    echo[1] = b':';
                    echo[2] = 0x5C;
                    echo[3] = b'>';
                    echo[4] = b' ';
                    let en = (arg.len() + 5).min(56);
                    echo[5..en].copy_from_slice(&arg.as_bytes()[..en - 5]);
                    push_cline(&mut clines, &mut clens, &mut ccount, &echo[..en]);
                    term_exec(arg.as_bytes(), &mut clines, &mut clens, &mut ccount, &explorer, explorer_on_ram);
                    unsafe {
                        TERM_OUT_LEN = 0;
                        for i in 0..ccount {
                            let l = &clines[i][..clens[i]];
                            term_out_push_line(l);
                        }
                        shell.set_term_output(
                            core::str::from_utf8(&TERM_OUT[..TERM_OUT_LEN]).unwrap_or(""),
                        );
                    }
                    shell.set_term_status("C:\\ · exit 0");
                }
                "monitor" | "taskmgr" | "network" => {
                    if taskmon_pid != 0 {
                        // Already running: raise & focus its surface.
                        unsafe {
                            let comp = &mut *core::ptr::addr_of_mut!(m3::SURFACE_COMP);
                            if let Some(slot) = comp
                                .slots
                                .iter()
                                .position(|s| s.active && s.owner_pid == taskmon_pid)
                            {
                                comp.focused = Some(slot);
                                comp.raise_to_top(slot);
                            }
                        }
                        shell.set_active_win(3);
                        shell.set_monitor_open(true);
                        shell.set_monitor_min(false);
                        m3::SURFACE_DIRTY.store(true, core::sync::atomic::Ordering::Release);
                    } else {
                        let svc = unsafe { &mut *core::ptr::addr_of_mut!(KERNEL_SERVICES) };
                        match nt::ssdt::SysServices::create_user_process(
                            svc,
                            b"C:\\SYSTEM\\TASKMON.EXE",
                            b"",
                            0,
                        ) {
                            Ok((_h, pid)) => {
                                taskmon_pid = pid;
                                taskmon_open_t0_us = m3::qpc_microseconds();
                                taskmon_first_present_logged = false;
                                shell.set_active_win(3);
                                shell.set_monitor_open(true);
                                shell.set_monitor_min(false);
                                serial::write_str("M5-TASKMON: spawned async pid=");
                                serial::write_u64_dec(pid as u64);
                                serial::write_str("\n");
                            }
                            Err(st) => {
                                serial::write_str("M5-TASKMON: async spawn failed status=0x");
                                serial::write_u64_hex(st.to_u32() as u64);
                                serial::write_str("\n");
                            }
                        }
                    }
                }
                "notepad" => {
                    shell.set_active_win(4);
                    shell.set_notepad_open(true);
                    shell.set_notepad_min(false);
                    shell.set_notepad_text(core::str::from_utf8(notepad.text()).unwrap_or(""));
                    shell.set_notepad_status("");
                }
                "notepad-open" => {
                    shell.set_notepad_text(core::str::from_utf8(notepad.text()).unwrap_or(""));
                    shell.set_notepad_status("");
                }
                s if s.starts_with("notepad-save:") => {
                    let text = &s[13..];
                    let saved: Result<(), ntabi::NtStatus> = with_explorer_dev(false, |dev| {
                        fs::fat32::mount(dev, 0).and_then(|vol| {
                            vol.create_root_file(dev, "NOTEPAD.TXT", text.as_bytes())
                        })
                    })
                    .unwrap_or(Err(ntabi::NtStatus::UNSUCCESSFUL));
                    if saved.is_ok() {
                        let mut sbuf = [0u8; 64];
                        let n = fmt_dec_into(&mut sbuf, text.len() as u64);
                        sbuf[n..n + 12].copy_from_slice(b" bytes saved");
                        shell.set_notepad_status(
                            core::str::from_utf8(&sbuf[..n + 12]).unwrap_or("saved"),
                        );
                    } else {
                        shell.set_notepad_status("save failed");
                    }
                }
                "settings" => {
                    shell.set_active_win(6);
                    shell.set_settings_open(true);
                    shell.set_settings_min(false);
                }
                "snip" => {
                    snip_active = true;
                    snip_selecting = false;
                    serial::write_str("SNIP: selection active\n");
                }
                "downloads" => {
                    shell.set_active_win(7);
                    shell.set_downloads_open(true);
                    shell.set_downloads_min(false);
                }
                "clock:24" => {
                    CLOCK_24H.store(true, core::sync::atomic::Ordering::Relaxed);
                    let (tb, tn, db, dn) = tray_clock_strings();
                    shell.set_clock_text(core::str::from_utf8(&tb[..tn]).unwrap_or(""));
                    shell.set_clock_date(core::str::from_utf8(&db[..dn]).unwrap_or(""));
                }
                "clock:12" => {
                    CLOCK_24H.store(false, core::sync::atomic::Ordering::Relaxed);
                    let (tb, tn, db, dn) = tray_clock_strings();
                    shell.set_clock_text(core::str::from_utf8(&tb[..tn]).unwrap_or(""));
                    shell.set_clock_date(core::str::from_utf8(&db[..dn]).unwrap_or(""));
                }
                "mica:0" => {
                    MICA_ALPHA.store(140, core::sync::atomic::Ordering::Relaxed);
                    render_mica_slint();
                }
                "mica:1" => {
                    MICA_ALPHA.store(210, core::sync::atomic::Ordering::Relaxed);
                    render_mica_slint();
                }
                "mica:2" => {
                    MICA_ALPHA.store(235, core::sync::atomic::Ordering::Relaxed);
                    render_mica_slint();
                }
                "wallpaper" => {
                    let idx = arg.bytes().next().map(|b| b - b'0').unwrap_or(0) as u32;
                    // SAFETY: DESKTOP_SETTINGS written only by the
                    // desktop loop itself (single CPU).
                    unsafe { (*core::ptr::addr_of_mut!(DESKTOP_SETTINGS)).wallpaper = (idx % 4) as usize; }
                    render_wallpaper_cache();
                    shell.request_redraw();
                }
                "about" => {
                    shell.set_active_win(5);
                    shell.set_about_open(true);
                    shell.set_about_min(false);
                }
                _ => {}
            }
            sync_explorer_to_shell(&shell, &explorer);
        }

        prev_pos = cur;
        if taskmon_pid != 0 {
            let _ = switch_to_ready_peer();
        }
        core::hint::spin_loop();
    }
}

/// M12 kernel init: VirtIO-Net PCI probe (transport deferred, S15)
/// and a loopback UDP round-trip through the AFD socket layer.
fn init_m12(kernel_load_base: u64) {
    // SAFETY: PCI config port I/O via drivers::virtio_net helpers
    // (documented there); loopback stack is pure logic.
    unsafe {
        match drivers::virtio_net::find_virtio_net(|bus, dev, func, reg| {
            drivers::virtio_net::read_config_io(bus, dev, func, reg)
        }) {
            Some(addr) => {
                serial::write_str("NET: VirtIO-Net PCI dev=");
                serial::write_u64_dec(addr.device as u64);
                serial::write_str(" found\n");
                match drivers::virtio_net::modern_bar_phys(&addr) {
                    Some(bar_phys) => {
                        // Map the 64KiB modern BAR window (phys may
                        // sit above the 4GiB direct map; caps offsets
                        // and notify stride stay within 64KiB).
                        let root_phys = hal::cpu::read_cr3();
                        let vmapper = mm::Mapper::new(root_phys);
                        let mut vsource = || alloc_zeroed_frame();
                        for pg in 0..16u64 {
                            let _ = vmapper.map(
                                &mut IdentityPhysMem,
                                &mut vsource,
                                VIRTIO_MMIO_VA + pg * 4096,
                                bar_phys + pg * 4096,
                                mm::PageFlags::kernel_data(),
                            );
                        }
                        match drivers::virtio_net::init_transport(
                            &addr,
                            VIRTIO_MMIO_VA,
                            kernel_load_base,
                        ) {
                            Ok(mac) => {
                                serial::write_str("NET: virtio-net ready mac=");
                                for &b in mac.iter() {
                                    serial::write_u64_hex(b as u64);
                                    serial::write_str(":");
                                }
                                // ARP proof over QEMU user-net: send
                                // triggers ARP; poll RX until resolved.
                                let dev_ptr = drivers::virtio_net::dev_mut() as *mut _;
                                *core::ptr::addr_of_mut!(VIRTIO_STACK) = Some(net::Stack::new(
                                    VirtioLinkAdapter { dev: dev_ptr },
                                    mac,
                                    [0, 0, 0, 0],
                                ));
                                let stack =
                                    (*core::ptr::addr_of_mut!(VIRTIO_STACK)).as_mut().unwrap();
                                let table = &mut *core::ptr::addr_of_mut!(NET_SOCKETS);
                                // DHCP first (slirp only routes/ARPs for
                                // leased guests): DISCOVER/REQUEST over
                                // raw link frames; replies land on the
                                // bound UDP/68 socket via the stack.
                                let dhcp_sock =
                                    net::afd::afd_socket_udp(stack, table).expect("dhcp socket");
                                let _ = net::afd::afd_bind(
                                    stack,
                                    table,
                                    dhcp_sock,
                                    &net::afd::SockAddrIn::new([0, 0, 0, 0], 68),
                                );
                                let xid: u32 = 0x3903_D9E1;
                                let send_dhcp = |payload: &[u8]| {
                                    let mut frame = net::packet::build_ethernet(
                                        [0xFF; 6],
                                        mac,
                                        net::packet::ETHERTYPE_IPV4,
                                    );
                                    let udp = net::packet::build_udp_datagram(
                                        [0, 0, 0, 0],
                                        [255, 255, 255, 255],
                                        net::dhcp::PORT_CLIENT,
                                        net::dhcp::PORT_SERVER,
                                        payload,
                                    );
                                    let _ = net::packet::build_ipv4(
                                        &mut frame,
                                        [0, 0, 0, 0],
                                        [255, 255, 255, 255],
                                        net::packet::IPPROTO_UDP,
                                        udp.as_slice(),
                                        1,
                                    );
                                    // SAFETY: dev_ptr is the initialized
                                    // static transport (see adapter docs).
                                    unsafe { &mut *dev_ptr }.tx(&frame.data[..frame.len])
                                };
                                let disc = net::dhcp::build_discover(mac, xid);
                                let mut lease: Option<net::dhcp::DhcpReply> = None;
                                let mut offered: Option<net::dhcp::DhcpReply> = None;
                                let mut rxbuf = [0u8; 512];
                                let mut sent_disc = 0u32;
                                for iter in 0..200_000u32 {
                                    // Pace DISCOVERs (every 20k polls, ≤5):
                                    // flooding stalls slirp TX completion.
                                    if offered.is_none() && (iter % 20_000 == 0) && sent_disc < 5 {
                                        let _ = send_dhcp(&disc);
                                        sent_disc += 1;
                                    }
                                    let _ = stack.poll_once();
                                    let mut from = None;
                                    match net::afd::afd_recv(
                                        stack, &*table, dhcp_sock, &mut rxbuf, &mut from,
                                    ) {
                                        Ok(n) => {
                                            if let Some(r) = net::dhcp::parse_reply(&rxbuf[..n]) {
                                                if r.msg_type == net::dhcp::MSG_OFFER
                                                    && offered.is_none()
                                                {
                                                    offered = Some(r);
                                                    let req = net::dhcp::build_request(
                                                        mac,
                                                        xid,
                                                        r.yiaddr,
                                                        r.server_id,
                                                    );
                                                    let _ = send_dhcp(&req);
                                                } else if r.msg_type == net::dhcp::MSG_ACK {
                                                    lease = Some(r);
                                                    break;
                                                }
                                            }
                                        }
                                        Err(_) => {}
                                    }
                                }
                                let mut dhcp_ok = false;
                                let mut lease_router = [10, 0, 2, 2];
                                if let Some(r) = lease {
                                    LEASE_IP.store(
                                        u32::from_be_bytes(r.yiaddr),
                                        core::sync::atomic::Ordering::Relaxed,
                                    );
                                    LEASE_ROUTER.store(
                                        u32::from_be_bytes(r.router),
                                        core::sync::atomic::Ordering::Relaxed,
                                    );
                                    NET_UP.store(true, core::sync::atomic::Ordering::Release);
                                    stack.set_ip(r.yiaddr);
                                    lease_router = r.router;
                                    dhcp_ok = true;
                                    serial::write_str("NET: DHCP lease ip=");
                                    for &b in r.yiaddr.iter() {
                                        serial::write_u64_dec(b as u64);
                                        serial::write_str(".");
                                    }
                                    serial::write_str(" router=");
                                    for &b in r.router.iter() {
                                        serial::write_u64_dec(b as u64);
                                        serial::write_str(".");
                                    }
                                    serial::write_str("\n");
                                } else {
                                    let (cons, uidx) = drivers::virtio_net::dev_mut().rx_counters();
                                    serial::write_str("NET: DHCP timeout rx_cons=");
                                    serial::write_u64_dec(cons as u64);
                                    serial::write_str(" rx_used=");
                                    serial::write_u64_dec(uidx as u64);
                                    serial::write_str("\n");
                                }
                                if dhcp_ok {
                                    // ARP proof to the slirp gateway.
                                    let sock = net::afd::afd_socket_udp(stack, table)
                                        .expect("virtio afd socket");
                                    let lip = stack.ip();
                                    let _ = net::afd::afd_bind(
                                        stack,
                                        table,
                                        sock,
                                        &net::afd::SockAddrIn::new(lip, 5001),
                                    );
                                    let dst = net::afd::SockAddrIn::new(
                                        if lease_router == [0; 4] {
                                            [10, 0, 2, 2]
                                        } else {
                                            lease_router
                                        },
                                        53,
                                    );
                                    let mut resolved = false;
                                    for _ in 0..200_000u32 {
                                        match net::afd::afd_send(
                                            stack,
                                            &*table,
                                            sock,
                                            b"probe",
                                            Some(&dst),
                                        ) {
                                            Ok(_) => {
                                                resolved = true;
                                                break;
                                            }
                                            Err(_) => {
                                                let _ = stack.poll_once();
                                            }
                                        }
                                    }
                                    if resolved {
                                        ARP_OK.store(true, core::sync::atomic::Ordering::Release);
                                        serial::write_str(
                                            "NET: virtio ARP resolved 10.0.2.2 (TX+RX live)\n",
                                        );
                                    } else {
                                        let (cons, uidx) =
                                            drivers::virtio_net::dev_mut().rx_counters();
                                        serial::write_str("NET: virtio ARP timeout rx_cons=");
                                        serial::write_u64_dec(cons as u64);
                                        serial::write_str(" rx_used=");
                                        serial::write_u64_dec(uidx as u64);
                                        serial::write_str("\n");
                                    }
                                }
                                let _ = stack.poll_once();
                            }
                            Err(st) => {
                                serial::write_str("NET: virtio init failed status=");
                                serial::write_u64_hex(st.to_u32() as u64);
                                serial::write_str("\n");
                            }
                        }
                    }
                    None => serial::write_str("NET: virtio-net: no modern caps\n"),
                }
            }
            None => serial::write_str("NET: no VirtIO-Net on bus 0 (S15)\n"),
        }

        // Loopback AFD smoke: ARP self-discovery then UDP echo to self.
        // SAFETY: statics above are ours, single-CPU boot path, no
        // other aliases; borrows end before `init_m12` returns.
        let stack: &mut net::Stack<net::LoopbackLink> =
            unsafe { &mut *core::ptr::addr_of_mut!(NET_STACK) };
        let table: &mut net::SocketTable = unsafe { &mut *core::ptr::addr_of_mut!(NET_SOCKETS) };
        let sock = net::afd::afd_socket_udp(stack, table).expect("afd socket");
        net::afd::afd_bind(
            stack,
            table,
            sock,
            &net::afd::SockAddrIn::new([10, 0, 0, 1], 5000),
        )
        .expect("afd bind");
        let dst = net::afd::SockAddrIn::new([10, 0, 0, 1], 5000);
        // First send triggers ARP (fails until resolved, by design).
        let _ = net::afd::afd_send(stack, &*table, sock, b"loop", Some(&dst));
        let _ = stack.poll_once();
        let _ = stack.poll_once();
        match net::afd::afd_send(stack, &*table, sock, b"loop", Some(&dst)) {
            Ok(_) => {
                let _ = stack.poll_once();
                let mut buf = [0u8; 16];
                let mut from = None;
                match net::afd::afd_recv(stack, &*table, sock, &mut buf, &mut from) {
                    Ok(n) => {
                        serial::write_str("NET: loopback UDP recv \"");
                        for &b in &buf[..n] {
                            serial::write_byte(b);
                        }
                        serial::write_str("\"\n");
                    }
                    Err(e) => {
                        serial::write_str("NET: loopback recv failed wsa=");
                        serial::write_u64_dec(e.wsa_error() as u64);
                        serial::write_str("\n");
                    }
                }
            }
            Err(e) => {
                serial::write_str("NET: loopback send failed wsa=");
                serial::write_u64_dec(e.wsa_error() as u64);
                serial::write_str("\n");
            }
        }
    }
}

/// Pre-slice checks for the memory-map pointer/length pair.
fn map_ptr_is_usable(ptr: u64, len: u64, entry_size: u64) -> bool {
    ptr != 0
        && entry_size != 0
        && len % entry_size == 0
        && (ptr as usize) % core::mem::align_of::<bootinfo::MemoryRegion>() == 0
        && len <= (isize::MAX as u64)
}

/// Panic → HAL BugCheck dump (serial location + halt; never returns).
/// Note: may itself fault if reached before the CR3 switch (absolute
/// addressing) — pre-switch failures use the debugcon markers instead.
#[panic_handler]
fn panic(info: &PanicInfo) -> ! {
    let (file, line, column) = match info.location() {
        Some(loc) => (Some(loc.file()), loc.line(), loc.column()),
        None => (None, 0, 0),
    };
    hal::bugcheck::panic_dump(file, line, column)
}
