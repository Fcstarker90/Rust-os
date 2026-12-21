//! Local APIC / IOAPIC constants and pure helpers (M2).
//!
//! Register maps follow Intel SDM Vol. 3A (LAPIC §11, IOAPIC §10) and
//! x2APIC MSRs. MMIO accessors are `#[cfg(target_os = "none")]`: they
//! dereference physical APIC pages and must never run on a host OS.

/// LAPIC MMIO register offsets (from the LAPIC base, default 0xFEE0_0000).
pub mod lapic_reg {
    pub const ID: u64 = 0x20;
    pub const VERSION: u64 = 0x30;
    pub const EOI: u64 = 0xB0;
    pub const SPURIOUS: u64 = 0xF0;
    pub const LVT_CMCI: u64 = 0x2F0;
    pub const ICR_LOW: u64 = 0x300;
    pub const ICR_HIGH: u64 = 0x310;
    pub const LVT_TIMER: u64 = 0x320;
    pub const LVT_THERMAL: u64 = 0x330;
    pub const LVT_PERF: u64 = 0x340;
    pub const LVT_LINT0: u64 = 0x350;
    pub const LVT_LINT1: u64 = 0x360;
    pub const LVT_ERROR: u64 = 0x370;
    pub const TIMER_INIT_COUNT: u64 = 0x380;
    pub const TIMER_CURRENT_COUNT: u64 = 0x390;
    pub const TIMER_DIVIDE: u64 = 0x3E0;
}

/// IOAPIC MMIO register offsets (from the IOAPIC base, default 0xFEC0_0000).
pub mod ioapic_reg {
    pub const IOREGSEL: u64 = 0x00;
    pub const IOWIN: u64 = 0x10;
    /// First redirection-table entry register (then +2 per pin):
    /// entry n low at 0x10 + 2n, high at 0x10 + 2n + 1.
    pub const REDIRECTION_BASE: u64 = 0x10;
}

/// x2APIC MSR numbers (accessed only when x2APIC mode is enabled).
pub mod x2apic_msr {
    pub const APIC_BASE: u32 = 0x1B;
    pub const ID: u32 = 0x802;
    pub const VERSION: u32 = 0x803;
    pub const EOI: u32 = 0x80B;
    pub const SPURIOUS: u32 = 0x80F;
}

/// LAPIC timer divide-configuration encodings (register value → divisor).
pub const TIMER_DIVIDE_VALUES: [u32; 8] = [2, 4, 8, 16, 32, 64, 128, 1];

/// Kernel direct-map VA base (0 = identity access). Set once by the
/// kernel after its CR3 switch builds the direct map (phys 0..4 GiB
/// at 0xFFFFA00000000000): APIC MMIO must then go through the direct
/// map, because a process CR3 has no identity window (boot triage:
/// EOI write to identity 0xFEE000B0 #PF'd under the process CR3).
static DIRECT_MAP_BASE: core::sync::atomic::AtomicU64 = core::sync::atomic::AtomicU64::new(0);

/// Record the direct-map base (call once, after the map is built,
/// before any APIC access that might run under a process CR3).
pub fn set_direct_map_base(va: u64) {
    DIRECT_MAP_BASE.store(va, core::sync::atomic::Ordering::Release);
}

/// Translate a physical MMIO address through the direct map when
/// configured, else identity.
fn mmio_addr(base: u64, reg: u64) -> u64 {
    let dm = DIRECT_MAP_BASE.load(core::sync::atomic::Ordering::Acquire);
    if dm != 0 {
        dm.wrapping_add(base).wrapping_add(reg)
    } else {
        base + reg
    }
}

/// Absolute MMIO address of a LAPIC register (direct-map translated
/// when configured via [`set_direct_map_base`], else identity).
pub fn lapic_reg_addr(base: u64, reg: u64) -> u64 {
    mmio_addr(base, reg)
}

/// Extract the x2APIC ID from an MSR read (ID is bits 63:32 of MSR 0x802).
pub const fn x2apic_id_from_msr(msr_value: u64) -> u32 {
    (msr_value >> 32) as u32
}

/// Pack an IOAPIC redirection-table entry low qword
/// (SDM Table 10-3): vector[7:0], delivery[10:8], dest-mode[11],
/// polarity[13], trigger[15], mask[16], dest-physical-ID[63:56].
pub const fn pack_redirection(
    vector: u8,
    delivery_mode: u8,
    destination_mode: u8,
    polarity: u8,
    trigger_mode: u8,
    masked: bool,
    destination_id: u8,
) -> u64 {
    ((vector as u64) & 0xFF)
        | (((delivery_mode & 0x7) as u64) << 8)
        | (((destination_mode & 1) as u64) << 11)
        | (((polarity & 1) as u64) << 13)
        | (((trigger_mode & 1) as u64) << 15)
        | ((masked as u64) << 16)
        | (((destination_id as u64) & 0xFF) << 56)
}

/// Read a LAPIC MMIO register (target only).
///
/// # Safety invariants
/// `base` must be the real LAPIC MMIO base (from MADT LocalApicAddress
/// or the architectural 0xFEE0_0000), `reg` a defined LAPIC offset, and
/// the page must be reachable: identity before the direct-map setter
/// is called, direct-map VA after (required once process CR3s exist —
/// they share the kernel-half direct map but not the identity
/// window). Volatile access: hardware side effects, never cached.
#[cfg(target_os = "none")]
pub unsafe fn lapic_read(base: u64, reg: u64) -> u32 {
    // SAFETY: per fn contract.
    unsafe { core::ptr::read_volatile(lapic_reg_addr(base, reg) as *const u32) }
}

/// Write a LAPIC MMIO register (target only). Same invariants as
/// [`lapic_read`].
#[cfg(target_os = "none")]
pub unsafe fn lapic_write(base: u64, reg: u64, value: u32) {
    // SAFETY: per fn contract.
    unsafe { core::ptr::write_volatile(lapic_reg_addr(base, reg) as *mut u32, value) }
}

/// Enable the local APIC and quiesce all LVTs (target only).
///
/// # Safety invariants
/// `base` must be the true LAPIC MMIO base (MADT LocalApicAddress,
/// architectural default 0xFEE0_0000), identity-mapped (see
/// [`lapic_read`]). Effects: SVR written (APIC software-enable +
/// spurious vector 0xFF), EOI acknowledged, every LVT masked. The
/// timer is left masked until the scheduler (M4) arms it via
/// [`start_timer`]; callers must not `sti` expecting IRQs before then.
#[cfg(target_os = "none")]
pub unsafe fn init_local_apic(base: u64) {
    // SAFETY: per fn contract; register offsets from lapic_reg.
    unsafe {
        const LVT_MASKED: u32 = 1 << 16;
        for reg in [
            lapic_reg::LVT_TIMER,
            lapic_reg::LVT_THERMAL,
            lapic_reg::LVT_PERF,
            lapic_reg::LVT_LINT0,
            lapic_reg::LVT_LINT1,
            lapic_reg::LVT_ERROR,
        ] {
            lapic_write(base, reg, LVT_MASKED);
        }
        lapic_write(base, lapic_reg::EOI, 0);
        // SVR: bit 8 = APIC software enable, low byte = spurious vector.
        lapic_write(base, lapic_reg::SPURIOUS, 0x1FF);
    }
}

/// Arm the LAPIC timer in periodic mode (target only).
///
/// # Safety invariants
/// As [`init_local_apic`], plus: the IDT must already contain a handler
/// at `vector` (a missing gate triple-faults — M4 installs IRQ gates
/// before calling this), and `divide_value` must be an encoding from
/// [`TIMER_DIVIDE_VALUES`] (values 0..=7 written verbatim).
#[cfg(target_os = "none")]
pub unsafe fn start_timer(base: u64, vector: u8, divide_value: u32, init_count: u32) {
    // SAFETY: per fn contracts.
    unsafe {
        lapic_write(base, lapic_reg::TIMER_DIVIDE, divide_value & 0xF);
        // LVT_TIMER: periodic (bit 17) | vector; unmasked (bit 16 = 0).
        lapic_write(
            base,
            lapic_reg::LVT_TIMER,
            0x2_0000 | (vector as u32 & 0xFF),
        );
        lapic_write(base, lapic_reg::TIMER_INIT_COUNT, init_count);
    }
}

/// Write an IOAPIC register via IOREGSEL/IOWIN (target only).
///
/// # Safety invariants
/// `base` is the IOAPIC MMIO base (from a MADT I/O APIC entry,
/// architectural default 0xFEC0_0000), identity-mapped, no concurrent
/// writers (single CPU at boot; M4 adds locking).
#[cfg(target_os = "none")]
pub unsafe fn ioapic_write(base: u64, reg: u64, value: u32) {
    // SAFETY: per fn contract; volatile MMIO (direct-map translated
    // when configured, see mmio_addr).
    unsafe {
        core::ptr::write_volatile(
            mmio_addr(base, ioapic_reg::IOREGSEL) as *mut u32,
            reg as u32,
        );
        core::ptr::write_volatile(mmio_addr(base, ioapic_reg::IOWIN) as *mut u32, value);
    }
}

/// Read an IOAPIC register (target only). Same invariants as
/// [`ioapic_write`]. Register 0x01 (version) bits 23:16 give
/// max-redirection-minus-one.
#[cfg(target_os = "none")]
pub unsafe fn ioapic_read(base: u64, reg: u64) -> u32 {
    // SAFETY: per ioapic_write contract; volatile MMIO.
    unsafe {
        core::ptr::write_volatile(
            mmio_addr(base, ioapic_reg::IOREGSEL) as *mut u32,
            reg as u32,
        );
        core::ptr::read_volatile(mmio_addr(base, ioapic_reg::IOWIN) as *const u32)
    }
}

/// Mask every redirection pin of an IOAPIC at boot (target only).
/// Routing (unmasking per-driver) arrives with the M4 IRQ subsystem.
///
/// # Safety invariants
/// As [`ioapic_write`]; `num_pins` ≤ 240 (architectural IOAPIC max
/// redirection entries is 240; values above are clamped by the caller
/// contract — passing more touches nonexistent registers).
#[cfg(target_os = "none")]
pub unsafe fn mask_all_ioapic_pins(base: u64, num_pins: u32) {
    // SAFETY: per fn contract.
    unsafe {
        let read_entry = |index: u32| -> u32 {
            let reg = ioapic_reg::REDIRECTION_BASE + 2 * index as u64;
            core::ptr::write_volatile((base + ioapic_reg::IOREGSEL) as *mut u32, reg as u32);
            core::ptr::read_volatile((base + ioapic_reg::IOWIN) as *const u32)
        };
        for pin in 0..num_pins.min(240) {
            let _ = read_entry(pin);
            ioapic_write(
                base,
                ioapic_reg::REDIRECTION_BASE + 2 * pin as u64,
                1 << 16, // mask bit, vector 0
            );
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn redirection_packing() {
        // Fixed-delivery, edge, unmasked, vector 0x40, dest 0.
        let v = pack_redirection(0x40, 0, 0, 0, 0, false, 0);
        assert_eq!(v, 0x40);
        // Level-triggered, low polarity, masked, vector 0x21, dest 5.
        let v = pack_redirection(0x21, 0, 1, 1, 1, true, 5);
        assert_eq!(v & 0xFF, 0x21);
        assert_eq!((v >> 11) & 1, 1); // dest mode physical->logical field
        assert_eq!((v >> 13) & 1, 1);
        assert_eq!((v >> 15) & 1, 1);
        assert_eq!((v >> 16) & 1, 1);
        assert_eq!(v >> 56, 5);
    }

    #[test]
    fn x2apic_and_timer_helpers() {
        assert_eq!(x2apic_id_from_msr(0xAB00_0000_CAFE_F00D), 0xAB00_0000);
        assert_eq!(TIMER_DIVIDE_VALUES[7], 1);
        assert_eq!(lapic_reg_addr(0xFEE0_0000, lapic_reg::EOI), 0xFEE0_00B0);
        assert_eq!(ioapic_reg::REDIRECTION_BASE + 2 * 3, 0x16); // pin 3 low
    }
}
