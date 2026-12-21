//! `KeBugCheckEx`-equivalent fatal-error path (M2): serial dump + halt.
//!
//! The full NT BugCheck (stop-code database, crashdump, framebuffer
//! text) grows with M3/M10; the contract that matters now is: **never
//! return, always leave a serial trail**. Kernel panics route here.

use crate::serial;

/// Dump a panic location (called from the kernel panic handler).
pub fn panic_dump(file: Option<&str>, line: u32, column: u32) -> ! {
    serial::init_com1();
    serial::write_str("\n*** NTOS KERNEL BUGCHECK ***\nPANIC at ");
    match file {
        Some(name) => {
            serial::write_str(name);
            serial::write_str(":");
            serial::write_u64_dec(line as u64);
            serial::write_str(":");
            serial::write_u64_dec(column as u64);
        }
        None => serial::write_str("<unknown location>"),
    }
    serial::write_str("\nSystem halted.\n");
    halt()
}

/// Dump an explicit bugcheck code + message and halt.
pub fn bug_check(code: u32, message: &str) -> ! {
    serial::init_com1();
    serial::write_str("\n*** NTOS BUGCHECK ");
    serial::write_u64_hex(code as u64);
    serial::write_str(": ");
    serial::write_str(message);
    serial::write_str(" ***\n");
    halt()
}

/// Disable interrupts and stop forever (single CPU until SMP in M4+).
fn halt() -> ! {
    #[cfg(target_arch = "x86_64")]
    // SAFETY: `cli` is ring-0 privileged; on the fatal path we own the CPU.
    unsafe {
        core::arch::asm!("cli", options(nomem, nostack));
    }
    loop {
        core::hint::spin_loop();
    }
}
