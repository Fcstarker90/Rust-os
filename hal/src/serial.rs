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
    log_feed_byte(byte);
}

// --- Event log ring (feeds the Event Viewer; see win32k::eventviewer) ---

/// Retained log lines (oldest overwritten past capacity).
pub const LOG_CAP: usize = 192;
/// Max bytes kept per line (longer lines truncate to this prefix).
pub const LOG_LINE_MAX: usize = 96;

/// One retained serial log line.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct LogEntry {
    /// Monotonic sequence number (1-based, never reused).
    pub seq: u64,
    /// Tick stamp from the registered tick source (0 before registration).
    pub tick: u64,
    pub line: [u8; LOG_LINE_MAX],
    pub len: u8,
}

const EMPTY_LOG_ENTRY: LogEntry = LogEntry {
    seq: 0,
    tick: 0,
    line: [0; LOG_LINE_MAX],
    len: 0,
};

static mut LOG_BUF: [LogEntry; LOG_CAP] = [EMPTY_LOG_ENTRY; LOG_CAP];
/// Index of the next slot to overwrite.
static mut LOG_HEAD: usize = 0;
/// Valid entries retained (capped at LOG_CAP).
static mut LOG_COUNT: usize = 0;
/// Last sequence handed out.
static mut LOG_SEQ: u64 = 0;
/// Line currently being accumulated (committed on '\n').
static mut LOG_CUR: [u8; LOG_LINE_MAX] = [0; LOG_LINE_MAX];
static mut LOG_CUR_LEN: usize = 0;
/// Optional tick source (kernel registers its tick counter at boot).
static mut LOG_TICK_FN: Option<fn() -> u64> = None;

/// Register the tick source stamped onto committed log lines
/// (kernel passes its 100 Hz tick counter). Boot-time single install.
pub fn set_log_tick_fn(f: fn() -> u64) {
    // SAFETY: single-CPU boot-time publication before concurrent logging.
    unsafe {
        LOG_TICK_FN = Some(f);
    }
}

fn log_tick() -> u64 {
    // SAFETY: read of the boot-published fn pointer (plain copy).
    unsafe { LOG_TICK_FN.map(|f| f()).unwrap_or(0) }
}

/// Feed one output byte into the line accumulator. Extracted from
/// `write_byte` so host tests can exercise the ring without UART I/O.
/// '\r' is dropped (write_str emits CRLF pairs); '\n' commits the
/// line (empty lines are skipped); overlong lines keep their prefix.
pub fn log_feed_byte(byte: u8) {
    // SAFETY: statics are ours; single CPU. Concurrent IRQ writers can
    // interleave partial lines — same exposure as the UART itself.
    unsafe {
        if byte == b'\r' {
            return;
        }
        if byte == b'\n' {
            if LOG_CUR_LEN == 0 {
                return;
            }
            LOG_SEQ += 1;
            let mut entry = EMPTY_LOG_ENTRY;
            entry.seq = LOG_SEQ;
            entry.tick = log_tick();
            entry.line[..LOG_CUR_LEN].copy_from_slice(&LOG_CUR[..LOG_CUR_LEN]);
            entry.len = LOG_CUR_LEN as u8;
            LOG_BUF[LOG_HEAD] = entry;
            LOG_HEAD = (LOG_HEAD + 1) % LOG_CAP;
            if LOG_COUNT < LOG_CAP {
                LOG_COUNT += 1;
            }
            LOG_CUR_LEN = 0;
            return;
        }
        if LOG_CUR_LEN < LOG_LINE_MAX {
            LOG_CUR[LOG_CUR_LEN] = byte;
            LOG_CUR_LEN += 1;
        }
    }
}

/// Number of retained log lines (0..=LOG_CAP).
pub fn log_count() -> usize {
    // SAFETY: plain read of our static.
    unsafe { LOG_COUNT }
}

/// Copy up to `out.len()` retained lines, oldest-first, into `out`;
/// returns the count copied (the most recent ones when overfull).
pub fn log_snapshot(out: &mut [LogEntry]) -> usize {
    // SAFETY: read-only copy of our ring statics.
    unsafe {
        let total = LOG_COUNT.min(out.len());
        if total == 0 {
            return 0;
        }
        // Oldest retained index: head-count when full, else 0.
        let start = if LOG_COUNT < LOG_CAP { 0 } else { LOG_HEAD };
        let skip = LOG_COUNT - total;
        for i in 0..total {
            out[i] = LOG_BUF[(start + skip + i) % LOG_CAP];
        }
        total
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

#[cfg(test)]
mod tests {
    use super::*;

    fn fake_tick() -> u64 {
        4242
    }

    // NOTE: single test feeds the shared ring statics (host tests run
    // in parallel threads; other modules never touch the log ring).
    #[test]
    fn log_ring_lines_snapshots_and_wrap() {
        set_log_tick_fn(fake_tick);
        let feed = |s: &str| {
            for b in s.bytes() {
                log_feed_byte(b);
            }
        };
        feed("HELLO: first line\r\n");
        feed("second");
        feed(" line\n");
        feed("\n"); // empty line skipped
        feed("third line\n");
        let mut out = [EMPTY_LOG_ENTRY; 8];
        let n = log_snapshot(&mut out);
        assert_eq!(n, 3);
        assert_eq!(out[0].seq, 1);
        assert_eq!(out[0].tick, 4242);
        assert_eq!(&out[0].line[..out[0].len as usize], b"HELLO: first line");
        assert_eq!(&out[1].line[..out[1].len as usize], b"second line");
        assert_eq!(out[2].seq, 3);
        // Overlong line truncates to the prefix cap.
        let long = [b'x'; LOG_LINE_MAX + 50];
        for &b in &long {
            log_feed_byte(b);
        }
        log_feed_byte(b'\n');
        let n = log_snapshot(&mut out);
        assert_eq!(n, 4);
        assert_eq!(out[3].len as usize, LOG_LINE_MAX);
        assert!(out[3].line.iter().all(|&b| b == b'x'));
        // Wrap: push past capacity; oldest drop, newest kept in order.
        for i in 0..LOG_CAP {
            let mut s = [0u8; 8];
            s[0] = b'W';
            s[1] = b':';
            s[2] = b'0' + (i / 100) as u8;
            s[3] = b'0' + ((i / 10) % 10) as u8;
            s[4] = b'0' + (i % 10) as u8;
            for &b in &s[..5] {
                log_feed_byte(b);
            }
            log_feed_byte(b'\n');
        }
        assert_eq!(log_count(), LOG_CAP);
        let mut big = [EMPTY_LOG_ENTRY; LOG_CAP];
        let n = log_snapshot(&mut big);
        assert_eq!(n, LOG_CAP);
        assert_eq!(
            &big[LOG_CAP - 1].line[..big[LOG_CAP - 1].len as usize],
            b"W:191"
        );
        assert!(big.windows(2).all(|w| w[1].seq == w[0].seq + 1));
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
