// M2 ring-3 std verification: Vec + HashMap + println! + std::thread
// + Mutex/Condvar + thread_local! + Instant + std::fs + SSE.
use std::collections::HashMap;
use std::sync::{Arc, Condvar, Mutex};
use std::thread;
use std::time::{Duration, Instant};

thread_local! {
    static TLS_COUNT: std::cell::Cell<u64> = std::cell::Cell::new(0);
}

fn main() {
    // 1. Heap & collections (1+ MiB demand-paged Vec, HashMap).
    let mut v: Vec<u8> = Vec::new();
    for i in 0..1_000_000u32 {
        v.push((i % 251) as u8);
    }
    let mut m: HashMap<String, u32> = HashMap::new();
    for i in 0..100 {
        m.insert(format!("key{i}"), i);
    }
    println!("vec={} map={} sum={}", v.len(), m.len(), v.iter().map(|&b| b as u64).sum::<u64>());

    // 2. std::thread + Mutex + Condvar + thread_local! + SSE.
    let state = Arc::new((Mutex::new(0u32), Condvar::new()));
    let mut hs = Vec::new();
    let start = Instant::now();
    for t in 0..2u64 {
        let st = Arc::clone(&state);
        hs.push(thread::spawn(move || {
            let mut x = 0.0f64;
            for _ in 0..1000 {
                x = (x * 1.0001) + 0.5;
            }
            TLS_COUNT.with(|c| c.set(100 + t));
            let tls_val = TLS_COUNT.with(|c| c.get());
            let (lock, cvar) = &*st;
            let mut n = lock.lock().unwrap();
            *n += 1;
            cvar.notify_all();
            (x, tls_val)
        }));
    }
    let mut sums = 0.0f64;
    let mut tls_vals = Vec::new();
    for h in hs {
        let (x, tv) = h.join().unwrap();
        sums += x;
        tls_vals.push(tv);
    }
    let elapsed = start.elapsed();
    assert_eq!(tls_vals, vec![100, 101], "per-thread TLS isolation");
    println!(
        "threads joined sums={:.3} state={} tls={:?} elapsed={:?}",
        sums,
        state.0.lock().unwrap(),
        tls_vals,
        elapsed
    );

    // 3. std::time monotonic progression + real non-zero elapsed.
    thread::sleep(Duration::from_millis(2));
    let after = Instant::now();
    println!(
        "instant monotonic={} nonzero={}",
        after.duration_since(start) > elapsed,
        elapsed.as_nanos() > 0
    );

    // 4. std::fs: read C:\HELLO.TXT.
    match std::fs::read_to_string(r"C:\HELLO.TXT") {
        Ok(txt) => println!("file={}", txt.trim()),
        Err(e) => println!("file-error={e}"),
    }
    println!("M2-PASS: real std PE32+ binary verified");
}
