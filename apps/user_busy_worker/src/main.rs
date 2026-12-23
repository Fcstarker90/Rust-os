//! M4 concurrent CPU-worker PE32+ ring-3 binary (`C:\APPS\BUSYWORK.EXE`).
//! Burns genuine measurable CPU cycles + allocates a 256 KiB working set so
//! HyperTask observes real non-zero CPU% and RAM, then stays alive until
//! HyperTask terminates it via `OpenProcess` + `TerminateProcess`.

use std::hint::black_box;

fn main() {
    // Commit a 256 KiB working set so HyperTask reports real private bytes.
    let mut work = vec![0xA5u8; 256 * 1024];
    for (i, b) in work.iter_mut().enumerate() {
        *b = (i as u8).wrapping_mul(31).wrapping_add(7);
    }
    let mut acc: u64 = 0x1234_5678_9ABC_DEF0;
    loop {
        for chunk in work.chunks_exact(64) {
            let mut h = acc;
            for &b in chunk {
                h = h.wrapping_mul(6364136223846793005).wrapping_add(b as u64);
            }
            acc = black_box(h);
        }
    }
}
