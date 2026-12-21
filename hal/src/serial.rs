//! COM1 (0x3F8) 16550 UART, polling mode — the kernel's early console.
//!
//! Canonical driver (moved from `kernel/` in M2): init once at boot,
//! then blocking writes. A buffered/locked driver replaces the polling
//! loop when the scheduler exists (M4); until then this is the only
//! serial path and is documented `BUILT_UNBOOTED` like the rest of boot.

/// COM1 base port.
pub const COM1: u16 = 0x3F8;

/// Write one byte to an I/O port.
///
/// # Safety invariants
/// Port I/O has no memory effects (no aliasing/alignment obligations)
/// and is ring-0 privileged; callers must pass a real device port. No
/// locks or allocations, so callable at any IRQL. `dx`=port, `al`=value.
#[inline]
unsafe fn out8(port: u16, value: u8) {
    // SAFETY: see fn docs.
    unsafe {
        core::arch::asm!(
            "out dx, al",
            in("dx") port,
            in("al") value,
            options(nomem, nostack, preserves_flags),
        );
    }
}

/// Read one byte from an I/O port. Same invariants as [`out8`].
#[inline]
unsafe fn in8(port: u16) -> u8 {
    let value: u8;
    // SAFETY: see out8 docs. `in al, dx` encoding.
    unsafe {
        core::arch::asm!(
            "in al, dx",
            in("dx") port,
            out("al") value,
            options(nomem, nostack, preserves_flags),
        );
    }
    value
}

/// Initialize COM1: 115200 baud (divisor 1), 8n1, FIFO on, interrupts
/// off (polling design). Idempotent.
pub fn init_com1() {
    // SAFETY: fixed well-known UART register offsets from the COM1 base;
    // no memory involved. Ring 0 only (kernel/bootloader context).
    unsafe {
        out8(COM1 + 1, 0x00); // IER off
        out8(COM1 + 3, 0x80); // LCR DLAB
        out8(COM1, 0x01); // DLL divisor 1
        out8(COM1 + 1, 0x00); // DLH 0
        out8(COM1 + 3, 0x03); // LCR 8n1
        out8(COM1 + 2, 0xC7); // FCR FIFO on/clear
        out8(COM1 + 4, 0x0B); // MCR DTR|RTS|OUT2
    }
}

/// Blocking-write one byte (polls THR-empty). Boot-time correct; see
/// module docs for the M4 replacement plan.
pub fn write_byte(byte: u8) {
    // SAFETY: COM1 + LSR(5)/THR(0); status polling has no memory effects.
    unsafe {
        while in8(COM1 + 5) & 0x20 == 0 {
            core::hint::spin_loop();
        }
        out8(COM1, byte);
    }
}

/// Non-blocking read: `Some(byte)` if the UART receive buffer has a
/// byte ready (LSR data-ready bit), else `None`.
pub fn try_read_byte() -> Option<u8> {
    // SAFETY: COM1 + LSR(5) status poll; no memory effects.
    unsafe {
        if in8(COM1 + 5) & 0x01 == 0 {
            return None;
        }
        Some(in8(COM1))
    }
}

/// Write a string, translating `\n` to `\r\n`.
pub fn write_str(text: &str) {
    for byte in text.bytes() {
        if byte == b'\n' {
            write_byte(b'\r');
        }
        write_byte(byte);
    }
}

/// Write a `u64` in decimal.
pub fn write_u64_dec(value: u64) {
    if value == 0 {
        write_byte(b'0');
        return;
    }
    let mut buffer = [0u8; 20];
    let mut len = 0usize;
    let mut remaining = value;
    while remaining > 0 {
        buffer[len] = b'0' + (remaining % 10) as u8;
        remaining /= 10;
        len += 1;
    }
    while len > 0 {
        len -= 1;
        write_byte(buffer[len]);
    }
}

/// Write a `u64` as `0x` + 16 hex digits.
pub fn write_u64_hex(value: u64) {
    write_str("0x");
    let mut shift = 60i32;
    while shift >= 0 {
        let nibble = ((value >> shift) & 0xF) as u8;
        write_byte(if nibble < 10 {
            b'0' + nibble
        } else {
            b'a' + nibble - 10
        });
        shift -= 4;
    }
}
