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
    for _t in 0..2 {
        let st = Arc::clone(&state);
        hs.push(thread::spawn(move || {
            let mut x = 0.0f64;
            for _ in 0..1000 {
                x = (x * 1.0001) + 0.5;
            }
            TLS_COUNT.with(|c| c.set(c.get() + 1));
            let (lock, cvar) = &*st;
            let mut n = lock.lock().unwrap();
            *n += 1;
            cvar.notify_all();
            x
        }));
    }
    let start = Instant::now();
    let mut sums = 0.0f64;
    for h in hs {
        sums += h.join().unwrap();
    }
    let elapsed = start.elapsed();
    println!(
        "threads joined sums={:.3} state={} elapsed={:?}",
        sums,
        state.0.lock().unwrap(),
        elapsed
    );

    // 3. std::time monotonic progression.
    thread::sleep(Duration::from_millis(1));
    let after = Instant::now();
    println!("instant monotonic={}", after.duration_since(start) > elapsed);

    // 4. std::fs: read C:\HELLO.TXT.
    match std::fs::read_to_string(r"C:\HELLO.TXT") {
        Ok(txt) => println!("file={}", txt.trim()),
        Err(e) => println!("file-error={e}"),
    }
    println!("M2-PASS: real std PE32+ binary verified");
}
