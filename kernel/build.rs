//! Stage the M1 ring-3 test binary for `include_bytes!` in the
//! kernel. Build `usertest` first:
//!   RUSTFLAGS="" cargo +nightly build --release -Z build-std=core
//!     -Zjson-target-spec --target ../targets/x86_64-nt-user.json
//! When absent, an empty placeholder is emitted and the M1 harness
//! logs an honest skip (never a fake pass).

use std::path::Path;

fn main() {
    let out = std::env::var("OUT_DIR").expect("OUT_DIR");
    // OUT_DIR = target/<triple>/<profile>/build/ntoskrnl/<hash>/out
    // -> seven levels up is the repo root.
    let src = Path::new(&out)
        .join("../../../../../../../usertest/target/x86_64-nt-user/release/usertest");
    let dst = Path::new(&out).join("usertest.elf");
    if src.exists() {
        std::fs::copy(&src, &dst).expect("stage usertest.elf");
        println!("cargo:warning=M1: staged usertest.elf from {}", src.display());
    } else {
        std::fs::write(&dst, b"").expect("write usertest placeholder");
        println!(
            "cargo:warning=M1: usertest.elf not built ({}); M1 harness will skip",
            src.display()
        );
    }
    println!("cargo:rerun-if-changed={}", src.display());
}
