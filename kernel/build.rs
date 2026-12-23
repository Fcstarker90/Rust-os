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
    // M2: stage the real std test PE32+ binary (user_std_test).
    // Build it first: RUSTFLAGS="-C target-feature=+crt-static"
    //   cargo +nightly-x86_64-pc-windows-gnu build --release
    //     --target x86_64-pc-windows-gnu --manifest-path user_std_test/Cargo.toml
    // (workspace root via CARGO_MANIFEST_DIR, not `..` counting).
    let manifest_dir =
        std::env::var("CARGO_MANIFEST_DIR").expect("CARGO_MANIFEST_DIR");
    let root = Path::new(&manifest_dir).parent().expect("workspace root");
    let src2 = root.join(
        "user_std_test/target/x86_64-pc-windows-gnu/release/user_std_test.exe",
    );
    let dst2 = Path::new(&out).join("user_std_test.exe");
    if src2.exists() {
        std::fs::copy(&src2, &dst2).expect("stage user_std_test.exe");
        println!("cargo:warning=M2: staged user_std_test.exe from {}", src2.display());
    } else {
        std::fs::write(&dst2, b"").expect("write user_std_test placeholder");
        println!(
            "cargo:warning=M2: user_std_test.exe not built ({}); M2 harness will skip",
            src2.display()
        );
    }
    println!("cargo:rerun-if-changed={}", src2.display());
    // M3: stage user_gpui_smoke.exe (real std + gpui_ntos PE32+ binary).
    let src3 = root.join(
        "user_gpui_smoke/target/x86_64-pc-windows-gnu/release/user_gpui_smoke.exe",
    );
    let dst3 = Path::new(&out).join("user_gpui_smoke.exe");
    if src3.exists() {
        std::fs::copy(&src3, &dst3).expect("stage user_gpui_smoke.exe");
        println!("cargo:warning=M3: staged user_gpui_smoke.exe from {}", src3.display());
    } else {
        std::fs::write(&dst3, b"").expect("write user_gpui_smoke placeholder");
        println!(
            "cargo:warning=M3: user_gpui_smoke.exe not built ({}); M3 harness will skip",
            src3.display()
        );
    }
    println!("cargo:rerun-if-changed={}", src3.display());
}
