//! x86_64 system tables: GDT/IDT descriptors, TSS layout (M2).
//!
//! Descriptor *encoding* lives here as pure `const fn`s (host-tested);
//! `cpu.rs` owns the privileged loads (`lgdt`/`lidt`/`ltr`) on target.
//! Layouts follow Intel SDM Vol. 3A §3.4.2/3.4.5/5.2 and §7.3 (64-bit)
//! and are recorded in `ABI_MAP.md`.

use core::mem::{offset_of, size_of};

/// The 10-byte operand of `lgdt`/`lidt` ({limit: u16, base: u64}).
#[repr(C, packed)]
#[derive(Clone, Copy, Debug)]
pub struct DescriptorRegister {
    /// Table size minus one, in bytes.
    pub limit: u16,
    /// Linear base address of the table.
    pub base: u64,
}

impl DescriptorRegister {
    /// Register value for a table of `entry_count` entries of `entry_size`.
    pub const fn for_table(base: u64, entry_count: usize, entry_size: usize) -> Self {
        Self {
            limit: (entry_count * entry_size - 1) as u16,
            base,
        }
    }
}

// Access bytes (P|DPL|S|type) for the flat GDT segments.
pub const ACCESS_KERNEL_CODE: u8 = 0x9A;
pub const ACCESS_KERNEL_DATA: u8 = 0x92;
pub const ACCESS_USER_CODE: u8 = 0xFA;
pub const ACCESS_USER_DATA: u8 = 0xF2;
/// Descriptor flags nibble: granularity(4K)=1, long-mode=1 → bits 55:52.
pub const FLAGS_CODE_64: u8 = 0xA; // G=1, L=1
pub const FLAGS_DATA_64: u8 = 0x8; // G=1
/// 32-bit compatibility code: G=1, D=1 (32-bit operand/address
/// defaults), L=0 — entering this CS puts the CPU in compatibility
/// mode (WoW64 spike, 2026-12-15).
pub const FLAGS_CODE_32: u8 = 0xC; // G=1, D=1
/// 32-bit data (D=1): required for SS in compatibility mode so
/// stack ops use ESP. In 64-bit mode the D bit is ignored for
/// data segments, so slot 2 can carry D=1 for both worlds.
pub const FLAGS_DATA_32: u8 = 0xC; // G=1, D=1
/// System-segment type: available 64-bit TSS.
pub const TYPE_TSS_AVAILABLE: u8 = 0x9;
/// Interrupt-gate type (clears IF), trap-gate is `0xF`.
pub const TYPE_INTERRUPT_GATE: u8 = 0xE;

/// GDT selector indices × 8 (the selector values themselves).
/// Layout is dictated by `sysretq` selector derivation (M6): with
/// STAR[63:48] = kernel code (0x08), hardware loads SS = 0x08+8|3
/// (slot 2) and CS = 0x08+16|3 (slot 3) — so slot 2 is **user data**
/// and slot 3 is **user code**. STAR[47:32] (the SYSCALL CS field)
/// is also 0x08; SYSCALL loads SS = 0x08+8 = slot 2, whose user-data
/// descriptor is never used (the entry stub switches RSP to the
/// kernel stack before any stack access). The kernel data descriptor
/// at slot 4 (0x20) is loaded explicitly at CPU init and on
/// context-switch resume. See `msr.rs`.
pub const SELECTOR_KERNEL_CODE: u16 = 0x08;
pub const SELECTOR_USER_DATA: u16 = 0x10;
pub const SELECTOR_USER_CODE: u16 = 0x18;
pub const SELECTOR_KERNEL_DATA: u16 = 0x20;
pub const SELECTOR_TSS: u16 = 0x28;
/// User 32-bit compatibility code (slot 7; iretq here enters
/// compatibility mode for PE32/WoW64 execution).
pub const SELECTOR_USER_COMPAT_CODE: u16 = 0x38;
/// Ring-3 variants (OR RPL=3 at use sites; named for convenience).
pub const SELECTOR_USER_CODE_R3: u16 = SELECTOR_USER_CODE | 3;
pub const SELECTOR_USER_DATA_R3: u16 = SELECTOR_USER_DATA | 3;
pub const SELECTOR_USER_COMPAT_CODE_R3: u16 = SELECTOR_USER_COMPAT_CODE | 3;

/// Encode a segment descriptor (SDM Fig. 3-8).
pub const fn segment_descriptor(base: u64, limit: u32, access: u8, flags: u8) -> u64 {
    let limit_low = (limit & 0xFFFF) as u64;
    let base_low = (base & 0xFF_FFFF) << 16;
    let access_bits = (access as u64) << 40;
    let limit_high_flags = (((limit >> 16) & 0xF) as u64) | (((flags & 0xF) as u64) << 4);
    let flags_bits = limit_high_flags << 48;
    let base_high = ((base >> 24) & 0xFF) << 56;
    limit_low | base_low | access_bits | flags_bits | base_high
}

/// Encode a 64-bit TSS system descriptor (two GDT slots; SDM Fig. 3-11
/// system descriptor format). Returns (low, high) GDT entries.
/// `limit` is 103 for the architectural 104-byte TSS.
pub const fn tss_descriptor(base: u64, limit: u32) -> (u64, u64) {
    let access = 0x80u8 | TYPE_TSS_AVAILABLE; // P=1, S=0, type=9
    let low = segment_descriptor(base, limit, access, 0);
    // High qword: base[63:32] in bits 32..63, bits 0..31 reserved-zero.
    let high = base >> 32;
    (low, high)
}

/// Encode an IDT gate descriptor entry (16 bytes, SDM Fig. 3-11).
#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct IdtEntry {
    /// Offset[15:0] | selector<<16 | IST<<32 | access<<40 | offset[31:16]<<48.
    pub low: u64,
    /// offset[63:32] in the low half; upper half reserved-zero.
    pub high: u64,
}

impl IdtEntry {
    pub const ZERO: Self = Self { low: 0, high: 0 };

    /// Gate to `handler` through `selector`, IST index `ist` (0 = none),
    /// gate `gate_type` (0xE interrupt / 0xF trap), descriptor privilege
    /// `dpl` (0 = kernel-only).
    pub const fn gate(handler: u64, selector: u16, ist: u8, gate_type: u8, dpl: u8) -> Self {
        let access = 0x80u64 | (((dpl & 0x3) as u64) << 5) | ((gate_type & 0xF) as u64);
        let low = (handler & 0xFFFF)
            | (((selector as u64) & 0xFFFF) << 16)
            | (((ist & 0x7) as u64) << 32)
            | (access << 40)
            | (((handler >> 16) & 0xFFFF) << 48);
        let high = handler >> 32;
        Self { low, high }
    }

    /// Whether this entry is present (P bit) — zero entries are absent.
    pub const fn is_present(&self) -> bool {
        (self.low >> 47) & 1 == 1
    }

    /// Handler offset reassembled from the two qwords.
    pub const fn handler(&self) -> u64 {
        (self.low & 0xFFFF) | (((self.low >> 48) & 0xFFFF) << 16) | (self.high << 32)
    }
}

/// Exception vector numbers (SDM Table 6-1, first 32).
pub mod vector {
    pub const DIVIDE_ERROR: usize = 0;
    pub const DEBUG: usize = 1;
    pub const NMI: usize = 2;
    pub const BREAKPOINT: usize = 3;
    pub const OVERFLOW: usize = 4;
    pub const BOUND_RANGE: usize = 5;
    pub const INVALID_OPCODE: usize = 6;
    pub const DEVICE_NOT_AVAILABLE: usize = 7;
    pub const DOUBLE_FAULT: usize = 8;
    pub const INVALID_TSS: usize = 10;
    pub const SEGMENT_NOT_PRESENT: usize = 11;
    pub const STACK_SEGMENT: usize = 12;
    pub const GENERAL_PROTECTION: usize = 13;
    pub const PAGE_FAULT: usize = 14;
    pub const X87_FP: usize = 16;
    pub const ALIGNMENT_CHECK: usize = 17;
    pub const MACHINE_CHECK: usize = 18;
    pub const SIMD_FP: usize = 19;
    pub const VIRTUALIZATION: usize = 20;
}

/// 64-bit TSS (SDM Vol. 3A Fig. 7-11): exactly 104 bytes.
/// `#[repr(C, packed)]` is required because `rsp[0]` sits at byte offset 4
/// (after the 4-byte reserved field at offset 0), `ist[0]` at 36, and
/// `io_map_base` at 102.
#[repr(C, packed)]
#[derive(Clone, Copy, Debug)]
pub struct TaskStateSegment {
    _reserved0: u32,
    /// Ring 0..2 stack pointers (privilege transitions, offset 0x04..0x1C).
    pub rsp: [u64; 3],
    _reserved1: u64,
    /// Interrupt stack table pointers IST1..IST7 (offset 0x24..0x5C).
    pub ist: [u64; 7],
    _reserved2: u64,
    _reserved3: u16,
    /// Offset of the I/O permission bitmap from the TSS base (offset 0x66, = 104: empty).
    pub io_map_base: u16,
}

impl TaskStateSegment {
    /// TSS with ring-0 stack top `privileged_stack_top`, no IST stacks,
    /// empty I/O bitmap (base points just past the TSS).
    pub const fn new(privileged_stack_top: u64) -> Self {
        Self {
            _reserved0: 0,
            rsp: [privileged_stack_top, 0, 0],
            _reserved1: 0,
            ist: [0; 7],
            _reserved2: 0,
            _reserved3: 0,
            io_map_base: 104,
        }
    }
}

const _: () = assert!(size_of::<DescriptorRegister>() == 10);
const _: () = assert!(size_of::<IdtEntry>() == 16);
const _: () = assert!(size_of::<TaskStateSegment>() == 104);
const _: () = assert!(offset_of!(TaskStateSegment, rsp) == 4);
const _: () = assert!(offset_of!(TaskStateSegment, ist) == 36);
const _: () = assert!(offset_of!(TaskStateSegment, io_map_base) == 102);

#[cfg(test)]
mod tests {
    use super::*;

    fn fields(desc: u64) -> (u64, u64, u64, u64, u64, u64) {
        (
            desc & 0xFFFF,
            (desc >> 16) & 0xFF_FFFF,
            (desc >> 40) & 0xFF,
            (desc >> 48) & 0xF,
            (desc >> 52) & 0xF,
            (desc >> 56) & 0xFF,
        )
    }

    #[test]
    fn segment_descriptor_flat_kernel_code() {
        let d = segment_descriptor(0, 0xF_FFFF, ACCESS_KERNEL_CODE, FLAGS_CODE_64);
        let (limit_lo, base_lo, access, limit_hi, flags, base_hi) = fields(d);
        assert_eq!(limit_lo, 0xFFFF);
        assert_eq!(base_lo, 0);
        assert_eq!(access, ACCESS_KERNEL_CODE as u64);
        assert_eq!(limit_hi, 0xF); // 4 GiB with 4K granularity needs limit 0xFFFFF
        assert_eq!(flags, FLAGS_CODE_64 as u64);
        assert_eq!(base_hi, 0);
        // Non-zero base round-trips through the split fields.
        let d2 = segment_descriptor(0x1234_5678_9ABC_DEF0, 0x12345, 0x92, 0x8);
        let (_, base_lo, _, _, _, base_hi) = fields(d2);
        assert_eq!(base_lo, 0xABC_DEF0 & 0xFF_FFFF);
        assert_eq!(base_hi, 0x9A); // base[31:24] of 0x1234_5678_9ABC_DEF0
    }

    #[test]
    fn compat_code_descriptor_is_32bit() {
        // WoW64 slot 7: user code, G=1 D=1 L=0 in the flags nibble.
        let d = segment_descriptor(0, 0xF_FFFF, ACCESS_USER_CODE, FLAGS_CODE_32);
        let (_, _, access, limit_hi, flags, _) = fields(d);
        assert_eq!(access, ACCESS_USER_CODE as u64);
        assert_eq!(limit_hi, 0xF);
        assert_eq!(flags, FLAGS_CODE_32 as u64);
        assert_eq!(FLAGS_CODE_32, 0xC); // G=1, D=1, L=0
                                        // Selector arithmetic: slot 7 base 0x38, R3 = 0x3B.
        assert_eq!(SELECTOR_USER_COMPAT_CODE, 0x38);
        assert_eq!(SELECTOR_USER_COMPAT_CODE_R3, 0x3B);
        // User data slot 2 now carries D=1 for compat SS use.
        assert_eq!(FLAGS_DATA_32, 0xC);
        let d2 = segment_descriptor(0, 0xF_FFFF, ACCESS_USER_DATA, FLAGS_DATA_32);
        let (_, _, access2, _, flags2, _) = fields(d2);
        assert_eq!(access2, ACCESS_USER_DATA as u64);
        assert_eq!(flags2, FLAGS_DATA_32 as u64);
    }

    #[test]
    fn tss_descriptor_split() {
        let (low, high) = tss_descriptor(0xFFFF_FFFF_8001_0000, 103);
        // High qword carries base[63:32].
        assert_eq!(high, 0xFFFF_FFFF);
        // Low: base[23:0] = 0x010000, access byte present+TSS.
        assert_eq!((low >> 16) & 0xFF_FFFF, 0x010000);
        assert_eq!((low >> 40) & 0xFF, 0x89);
        assert_eq!(low & 0xFFFF, 103);
    }

    #[test]
    fn idt_gate_round_trip() {
        let handler = 0xFFFF_FFFF_8000_1234u64;
        let e = IdtEntry::gate(handler, SELECTOR_KERNEL_CODE, 0, TYPE_INTERRUPT_GATE, 0);
        assert!(e.is_present());
        assert_eq!(e.handler(), handler);
        assert_eq!((e.low >> 16) & 0xFFFF, SELECTOR_KERNEL_CODE as u64);
        assert_eq!((e.low >> 40) & 0xFF, 0x80 | TYPE_INTERRUPT_GATE as u64);
        assert!(!IdtEntry::ZERO.is_present());
        let e3 = IdtEntry::gate(handler, SELECTOR_KERNEL_CODE, 0, TYPE_INTERRUPT_GATE, 3);
        assert_eq!(
            (e3.low >> 40) & 0xFF,
            0x80 | (3 << 5) | TYPE_INTERRUPT_GATE as u64
        );
    }

    #[test]
    fn descriptor_register_limits() {
        let gdt = DescriptorRegister::for_table(0x1000, 7, 8);
        // Copy reads (packed struct: never take field references).
        let (gdt_limit, gdt_base) = (gdt.limit, gdt.base);
        assert_eq!(gdt_limit, 7 * 8 - 1);
        assert_eq!(gdt_base, 0x1000);
        let idt = DescriptorRegister::for_table(0, 256, 16);
        let idt_limit = idt.limit;
        assert_eq!(idt_limit, 256 * 16 - 1);
    }

    #[test]
    fn tss_layout() {
        let tss = TaskStateSegment::new(0x200000);
        let rsp0 = tss.rsp[0];
        let io_map_base = tss.io_map_base;
        assert_eq!(rsp0, 0x200000);
        assert_eq!(io_map_base, 104);
        assert_eq!(size_of::<TaskStateSegment>(), 104);
    }
}
