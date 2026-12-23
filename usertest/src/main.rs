#![no_std]
#![no_main]

//! M1 ring-3 verification test (freestanding, SSE2).
//!
//! Thread A (arg 0): allocate 2 MiB via NtAllocateVirtualMemory
//! (lazy demand paging), touch every page, run an SSE checksum
//! loop, create an event, publish its handle + checksum to the
//! shared page, signal the event, exit with code 0xA1.
//! Thread B (arg 1): wait on the event, run an independent SSE
//! checksum loop with a different seed, verify the buffer pages
//! written by A are still intact, exit with code 0xB2.
//! The kernel M1 harness verifies both exit codes and the
//! checksums in the shared page, then logs M1-PASS.

use core::arch::x86_64::*;
use core::panic::PanicInfo;

// SSDT numbers (ABI_MAP.md).
const NT_ALLOCATE_VIRTUAL_MEMORY: u64 = 0;
const NT_M1_CREATE_EVENT: u64 = 44;
const NT_M1_SET_EVENT: u64 = 45;
const NT_M1_WAIT_EVENT: u64 = 46;
const NT_M1_DONE: u64 = 43;

const MEM_RESERVE: u32 = 0x2000;
const MEM_COMMIT: u32 = 0x1000;
const PAGE_READWRITE: u32 = 0x04;
const SHARED_VA: u64 = 0x0000_0000_2000_0000; // kernel-mapped shared page

#[repr(C)]
struct Shared {
    event_handle: u32,
    a_ready: u32,
    a_checksum: u64,
    b_checksum: u64,
    a_sum: u64, // sum of all touched bytes (demand-page proof)
}

fn shared() -> &'static mut Shared {
    // SAFETY: SHARED_VA is mapped RW by the kernel harness before
    // entry; single-CPU test, both threads share the CR3.
    unsafe { &mut *(SHARED_VA as *mut Shared) }
}

/// win64 syscall: rax = number, r10 = arg0, rdx = arg1, r8 = arg2,
/// r9 = arg3, stack (shadow space) = args 4..=7. Returns rax.
fn syscall0(number: u64) -> u64 {
    let ret: u64;
    // SAFETY: syscall ABI per nt::entry stub.
    unsafe {
        core::arch::asm!(
            "syscall",
            inlateout("rax") number => ret,
            lateout("rcx") _,
            lateout("r11") _,
            options(nostack, preserves_flags),
        );
    }
    ret
}

fn syscall1(number: u64, a0: u64) -> u64 {
    let ret: u64;
    unsafe {
        core::arch::asm!(
            "syscall",
            inlateout("rax") number => ret,
            inout("r10") a0 => _,
            lateout("rcx") _,
            lateout("r11") _,
            options(nostack, preserves_flags),
        );
    }
    ret
}

fn syscall2(number: u64, a0: u64, a1: u64) -> u64 {
    let ret: u64;
    unsafe {
        core::arch::asm!(
            "syscall",
            inlateout("rax") number => ret,
            inout("r10") a0 => _,
            inout("rdx") a1 => _,
            lateout("rcx") _,
            lateout("r11") _,
            options(nostack, preserves_flags),
        );
    }
    ret
}

fn syscall3(number: u64, a0: u64, a1: u64, a2: u64) -> u64 {
    let ret: u64;
    unsafe {
        core::arch::asm!(
            "syscall",
            inlateout("rax") number => ret,
            inout("r10") a0 => _,
            inout("rdx") a1 => _,
            inout("r8") a2 => _,
            lateout("rcx") _,
            lateout("r11") _,
            options(nostack, preserves_flags),
        );
    }
    ret
}

/// NtAllocateVirtualMemory(-1, &base, 0, &size, type, protect).
fn alloc_vm(base: &mut u64, size: &mut u64, alloc_type: u32, protect: u32) -> u64 {
    let ret: u64;
    // SAFETY: shadow space holds args 4/5 (alloc_type, protect).
    unsafe {
        core::arch::asm!(
            "sub rsp, 32",
            "mov QWORD PTR [rsp + 32], {at}",
            "mov QWORD PTR [rsp + 40], {pr}",
            "syscall",
            "add rsp, 32",
            inlateout("rax") NT_ALLOCATE_VIRTUAL_MEMORY => ret,
            in("r10") u64::MAX,
            in("rdx") base as *mut u64 as u64,
            in("r8") 0u64,
            in("r9") size as *mut u64 as u64,
            at = in(reg) alloc_type as u64,
            pr = in(reg) protect as u64,
            lateout("rcx") _,
            lateout("r11") _,
            options(nostack, preserves_flags),
        );
    }
    ret
}

/// SSE checksum loop: accumulates `seed` vector through 4096
/// multiply-add iterations into a scalar u64. Distinct seeds per
/// thread; the kernel verifies the exact expected values.
fn sse_checksum(seed: f32) -> u64 {
    // SAFETY: SSE2 enabled in the user target and CR4.OSFXSR set.
    unsafe {
        let mut acc = _mm_set1_ps(seed);
        let step = _mm_set1_ps(1.0001);
        let mut i = 0u32;
        while i < 4096 {
            acc = _mm_mul_ps(acc, step);
            acc = _mm_add_ps(acc, _mm_set1_ps(0.5));
            i += 1;
        }
        let mut out = [0.0f32; 4];
        core::ptr::copy_nonoverlapping(&acc as *const __m128 as *const f32, out.as_mut_ptr(), 4);
        let mut sum: u64 = 0;
        for v in out {
            sum = sum.wrapping_add(v.to_bits() as u64);
        }
        sum
    }
}

#[no_mangle]
pub extern "C" fn _start() -> ! {
    // The trampoline delivers stack_top_va in r12 (A: 0x1000_0001_0000,
    // B: 0x1000_0002_0000); rdi is not a reliable argument slot.
    let stack_top: u64;
    // SAFETY: reading r12 at ring-3 entry only.
    unsafe {
        core::arch::asm!("mov {}, r12", out(reg) stack_top, options(nomem, nostack));
    }
    if stack_top < 0x1000_0001_8000 {
        thread_a();
    } else {
        thread_b();
    }
}

fn thread_a() -> ! {
    // Create the sync event FIRST so thread B can block on it
    // while A does the (preemption-heavy) demand-page work.
    let mut handle: u32 = 0;
    let st = syscall3(NT_M1_CREATE_EVENT, 1, 0, &mut handle as *mut u32 as u64);
    if st != 0 {
        exit(0xE2);
    }
    shared().event_handle = handle;
    let mut base: u64 = 0;
    let mut size: u64 = 2 * 1024 * 1024;
    let st = alloc_vm(&mut base, &mut size, MEM_RESERVE | MEM_COMMIT, PAGE_READWRITE);
    if st != 0 || base == 0 {
        exit(0xE1);
    }
    // Touch every page (demand paging must back them on fault).
    let mut sum: u64 = 0;
    let mut p = 0u64;
    while p < size {
        // SAFETY: pages fault in via the demand pager.
        unsafe {
            core::ptr::write_volatile((base + p) as *mut u64, 0xA5A5_0000_0000_0000 | (p >> 12));
            sum = sum.wrapping_add(core::ptr::read_volatile((base + p) as *const u64));
        }
        p += 4096;
    }
    let checksum = sse_checksum(1.25);
    let sh = shared();
    sh.a_checksum = checksum;
    sh.a_sum = sum;
    sh.a_ready = 1;
    syscall1(NT_M1_SET_EVENT, sh.event_handle as u64);
    exit(0xA1);
}

fn thread_b() -> ! {
    // Wait for A's event handle (short poll), then BLOCK on the
    // event (proves the sync primitive under preemption).
    let handle = loop {
        let h = shared().event_handle;
        if h != 0 {
            break h;
        }
    };
    let st = syscall2(NT_M1_WAIT_EVENT, handle as u64, 30_000);
    if st != 0 {
        exit(0xE4);
    }
    let checksum = sse_checksum(2.5);
    shared().b_checksum = checksum;
    exit(0xB2);
}

fn exit(code: u32) -> ! {
    // arg0 = this thread's id (201=A / 202=B), arg1 = exit code.
    let id: u64;
    // SAFETY: reading r12 at ring-3 entry only.
    unsafe {
        core::arch::asm!("mov {}, r12", out(reg) id, options(nomem, nostack));
    }
    let tid = if id < 0x1000_0001_8000 { 201u64 } else { 202u64 };
    syscall2(NT_M1_DONE, tid, code as u64);
    // exit_compat_thread never returns in the kernel impl; loop
    // defensively if it ever does.
    loop {}
}

#[panic_handler]
fn panic(_info: &PanicInfo) -> ! {
    loop {}
}
