//! Live-metrics formatting + dirty-rect decisions for the System
//! Monitor window: pure logic only. The kernel feeds real counters
//! into [`Metrics`] each frame; this module formats them into caller
//! buffers and decides which display groups changed since the last
//! snapshot, so the caller can repaint only the dirty areas.
//!
//! Format helpers are bounded: they write at most `out.len()` bytes
//! (a prefix of the full text when the buffer is too small), never
//! panic, touch nothing past the returned length, and return the
//! number of bytes written. Callers wanting untruncated text should
//! size the buffer for the worst case (15 bytes for IPv4, 11 for
//! uptime).

/// One snapshot of the live counters the monitor window displays.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Metrics {
    pub ticks: u64,
    pub mouse_packets: u64,
    pub keys: u64,
    pub total_frames: u64,
    pub free_frames: u64,
    pub blk_sectors: u64,
    pub windows: usize,
    pub dhcp_ip: [u8; 4],
    pub net_up: bool,
    pub arp_ok: bool,
    pub blk_up: bool,
}

/// Bit set when `ticks`, `mouse_packets`, or `keys` changed.
pub const CHANGED_TICKS: u32 = 1;
/// Bit set when `total_frames` or `free_frames` changed.
pub const CHANGED_MEM: u32 = 2;
/// Bit set when `dhcp_ip`, `net_up`, or `arp_ok` changed.
pub const CHANGED_NET: u32 = 4;
/// Bit set when `blk_sectors` or `blk_up` changed.
pub const CHANGED_BLK: u32 = 8;
/// Bit set when `windows` changed.
pub const CHANGED_WINDOWS: u32 = 16;
/// Alias for [`CHANGED_WINDOWS`] (thread/window list group).
pub const CHANGED_THREADS_WINDOWS: u32 = CHANGED_WINDOWS;
/// Every group changed (first snapshot: repaint everything).
pub const CHANGED_ALL: u32 =
    CHANGED_TICKS | CHANGED_MEM | CHANGED_NET | CHANGED_BLK | CHANGED_WINDOWS;

/// Short aliases matching the group names above.
pub const TICKS: u32 = CHANGED_TICKS;
/// Alias for [`CHANGED_MEM`].
pub const MEM: u32 = CHANGED_MEM;
/// Alias for [`CHANGED_NET`].
pub const NET: u32 = CHANGED_NET;
/// Alias for [`CHANGED_BLK`].
pub const BLK: u32 = CHANGED_BLK;
/// Alias for [`CHANGED_WINDOWS`].
pub const THREADS_WINDOWS: u32 = CHANGED_WINDOWS;
/// Alias for [`CHANGED_ALL`].
pub const ALL: u32 = CHANGED_ALL;

/// Used-memory percentage in `0..=100`.
///
/// `0` when `total_frames == 0`. Otherwise
/// `used = total - free` with saturating subtraction (so
/// `free > total` yields `0`, never wraps), scaled as
/// `used * 100 / total` (floor) using `u128` intermediates so the
/// multiplication cannot overflow.
pub fn memory_pct(m: &Metrics) -> u32 {
    if m.total_frames == 0 {
        return 0;
    }
    let used = m.total_frames.saturating_sub(m.free_frames);
    let pct = (used as u128 * 100) / m.total_frames as u128;
    pct.min(100) as u32
}

/// Copy `src` into `out`, truncated to fit; returns bytes written.
fn copy_truncated(src: &[u8], out: &mut [u8]) -> usize {
    let n = src.len().min(out.len());
    out[..n].copy_from_slice(&src[..n]);
    n
}

/// Format `ip` as dotted decimal (`"192.168.0.1"`) into `out`.
/// Returns bytes written; a too-small buffer receives a truncated
/// prefix. Never panics and never writes past `out.len()`.
pub fn format_ipv4(ip: [u8; 4], out: &mut [u8]) -> usize {
    let mut tmp = [0u8; 15]; // "255.255.255.255"
    let mut n = 0usize;
    for (i, octet) in ip.iter().enumerate() {
        if i > 0 {
            tmp[n] = b'.';
            n += 1;
        }
        // Decimal digits of *octet*, least-significant first.
        let mut digits = [0u8; 3];
        let mut dlen = 0usize;
        let mut v = *octet;
        loop {
            digits[dlen] = b'0' + v % 10;
            dlen += 1;
            v /= 10;
            if v == 0 {
                break;
            }
        }
        while dlen > 0 {
            dlen -= 1;
            tmp[n] = digits[dlen];
            n += 1;
        }
    }
    copy_truncated(&tmp[..n], out)
}

/// Format `secs` as `"UP HH:MM:SS"` (zero-padded; hours wrap
/// modulo 100, so 100h displays as `00`) into `out`. Returns bytes
/// written (11 for a fitting buffer); a smaller buffer receives a
/// truncated prefix. Never panics.
pub fn format_uptime(secs: u64, out: &mut [u8]) -> usize {
    let h = ((secs / 3600) % 100) as u8;
    let min = ((secs / 60) % 60) as u8;
    let s = (secs % 60) as u8;
    let digit = |v: u8| b'0' + v;
    let tmp = [
        b'U',
        b'P',
        b' ',
        digit(h / 10),
        digit(h % 10),
        b':',
        digit(min / 10),
        digit(min % 10),
        b':',
        digit(s / 10),
        digit(s % 10),
    ];
    copy_truncated(&tmp, out)
}

/// One-letter thread state for the monitor list:
/// `0` Ready `'R'`, `1` Running `'>'`, `2` Blocked `'B'`,
/// `3` Terminated `'T'`, anything else `'-'`.
pub fn thread_letter(state: u8) -> u8 {
    match state {
        0 => b'R',
        1 => b'>',
        2 => b'B',
        3 => b'T',
        _ => b'-',
    }
}

/// Badge value for color choice: `1` when the subsystem is up
/// (healthy color), `0` when off.
pub fn badge_ok(up: bool) -> u8 {
    if up {
        1
    } else {
        0
    }
}

/// Previous [`Metrics`] snapshot, for dirty-group detection.
#[derive(Clone, Copy, Debug)]
pub struct MetricsCache {
    last: Option<Metrics>,
}

impl MetricsCache {
    pub const fn new() -> Self {
        Self { last: None }
    }

    /// Compare `m` against the stored snapshot, store `m` as the
    /// new snapshot, and return the [`CHANGED_*`] bitmask of the
    /// groups that differ. The first call has no snapshot and
    /// returns [`CHANGED_ALL`]; an identical `m` returns `0`.
    pub fn changed_fields(&mut self, m: &Metrics) -> u32 {
        let prev = match self.last {
            None => {
                self.last = Some(*m);
                return CHANGED_ALL;
            }
            Some(prev) => prev,
        };
        let mut changed = 0u32;
        if prev.ticks != m.ticks || prev.mouse_packets != m.mouse_packets || prev.keys != m.keys {
            changed |= CHANGED_TICKS;
        }
        if prev.total_frames != m.total_frames || prev.free_frames != m.free_frames {
            changed |= CHANGED_MEM;
        }
        if prev.dhcp_ip != m.dhcp_ip || prev.net_up != m.net_up || prev.arp_ok != m.arp_ok {
            changed |= CHANGED_NET;
        }
        if prev.blk_sectors != m.blk_sectors || prev.blk_up != m.blk_up {
            changed |= CHANGED_BLK;
        }
        if prev.windows != m.windows {
            changed |= CHANGED_WINDOWS;
        }
        self.last = Some(*m);
        changed
    }
}

impl Default for MetricsCache {
    fn default() -> Self {
        Self::new()
    }
}

/// Fixed-capacity ring buffer of the last 60 samples (oldest-first
/// when read back via [`Series::values`]).
///
/// `head` is the index of the oldest sample when `count > 0`
/// (0 when empty); `count` is the number of valid samples, capped
/// at 60. Pushing onto a full buffer overwrites the oldest sample.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Series {
    pub buf: [u32; 60],
    pub head: usize,
    pub count: usize,
}

impl Default for Series {
    fn default() -> Self {
        Self::new()
    }
}

impl Series {
    pub const fn new() -> Self {
        Self {
            buf: [0; 60],
            head: 0,
            count: 0,
        }
    }

    /// Append `v`, overwriting the oldest sample when full.
    pub fn push(&mut self, v: u32) {
        if self.count < 60 {
            let idx = (self.head % 60 + self.count) % 60;
            self.buf[idx] = v;
            self.count += 1;
        } else {
            let idx = self.head % 60;
            self.buf[idx] = v;
            self.head = (idx + 1) % 60;
            self.count = 60;
        }
    }

    /// Number of valid samples (`0..=60`).
    pub fn len(&self) -> usize {
        self.count.min(60)
    }

    /// Copy samples oldest-first into `out[..len]` and return the
    /// number copied. Slots past the returned count are untouched.
    pub fn values(&self, out: &mut [u32; 60]) -> usize {
        let n = self.len();
        for i in 0..n {
            out[i] = self.buf[(self.head + i) % 60];
        }
        n
    }

    /// Most recently pushed sample, or `0` when empty.
    pub fn latest(&self) -> u32 {
        let n = self.len();
        if n == 0 {
            0
        } else {
            self.buf[(self.head + n - 1) % 60]
        }
    }

    /// Largest sample, or `0` when empty.
    pub fn max(&self) -> u32 {
        let mut m = 0u32;
        for i in 0..self.len() {
            let v = self.buf[(self.head + i) % 60];
            if v > m {
                m = v;
            }
        }
        m
    }
}

/// Per-slot sparkline bar heights, oldest-first and left-aligned
/// (slots past the sample count are `0`).
///
/// Each sample `v` maps to `v * height / max_val` (floor, `u64`
/// intermediate), clamped to `height` so a sample above `max_val`
/// draws a full-height bar. Returns all zeros when `max_val == 0`
/// or `height <= 0`.
pub fn sparkline_bars(series: &Series, max_val: u32, height: i32) -> [i32; 60] {
    let mut out = [0i32; 60];
    if max_val == 0 || height <= 0 {
        return out;
    }
    let mut vals = [0u32; 60];
    let n = series.values(&mut vals);
    for i in 0..n {
        let scaled = vals[i] as u64 * height as u64 / max_val as u64;
        out[i] = scaled.min(height as u64) as i32;
    }
    out
}

/// Per-second rate between two counter readings: `(now - prev) /
/// elapsed_secs` (floor). Saturating: `0` when `now < prev` or
/// `elapsed_secs == 0`.
pub fn rate_per_sec(prev: u64, now: u64, elapsed_secs: u64) -> u64 {
    if elapsed_secs == 0 {
        return 0;
    }
    now.saturating_sub(prev) / elapsed_secs
}

/// Width of the used-memory bar: `total_w * memory_pct(m) / 100`
/// (floor). Clamped to `0..=total_w`; a non-positive `total_w`
/// yields `0`.
pub fn memory_bar_width(m: &Metrics, total_w: i32) -> i32 {
    if total_w <= 0 {
        return 0;
    }
    let w = total_w as i64 * memory_pct(m) as i64 / 100;
    (w as i32).clamp(0, total_w)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn base() -> Metrics {
        Metrics {
            ticks: 10,
            mouse_packets: 2,
            keys: 3,
            total_frames: 100,
            free_frames: 40,
            blk_sectors: 7,
            windows: 3,
            dhcp_ip: [10, 0, 2, 15],
            net_up: true,
            arp_ok: true,
            blk_up: true,
        }
    }

    fn frames(total: u64, free: u64) -> Metrics {
        Metrics {
            total_frames: total,
            free_frames: free,
            ..base()
        }
    }

    #[test]
    fn memory_pct_edges() {
        assert_eq!(memory_pct(&frames(0, 0)), 0);
        assert_eq!(memory_pct(&frames(0, 5)), 0); // total 0 -> 0
        assert_eq!(memory_pct(&frames(100, 100)), 0);
        assert_eq!(memory_pct(&frames(100, 0)), 100);
        assert_eq!(memory_pct(&frames(100, 40)), 60);
        assert_eq!(memory_pct(&frames(200, 50)), 75);
        assert_eq!(memory_pct(&frames(3, 1)), 66); // floor(2*100/3)
                                                   // free > total: saturating used = 0 -> 0% (never wraps).
        assert_eq!(memory_pct(&frames(10, 20)), 0);
        assert_eq!(memory_pct(&frames(10, u64::MAX)), 0);
        // No overflow panic at the extremes (debug overflow checks).
        assert_eq!(memory_pct(&frames(u64::MAX, 0)), 100);
        assert_eq!(memory_pct(&frames(u64::MAX, u64::MAX)), 0);
    }

    #[test]
    fn ipv4_full_formatting() {
        let mut out = [0xFFu8; 16];
        assert_eq!(format_ipv4([192, 168, 0, 1], &mut out), 11);
        assert_eq!(&out[..11], b"192.168.0.1");
        assert_eq!(out[11], 0xFF); // nothing written past the return

        assert_eq!(format_ipv4([0, 0, 0, 0], &mut out), 7);
        assert_eq!(&out[..7], b"0.0.0.0");

        assert_eq!(format_ipv4([255, 255, 255, 255], &mut out), 15);
        assert_eq!(&out[..15], b"255.255.255.255");

        assert_eq!(format_ipv4([10, 0, 2, 15], &mut out), 9);
        assert_eq!(&out[..9], b"10.0.2.15");

        // Exact fit.
        let mut exact = [0u8; 15];
        assert_eq!(format_ipv4([255, 255, 255, 255], &mut exact), 15);
        assert_eq!(&exact, b"255.255.255.255");
    }

    #[test]
    fn ipv4_truncates_safely() {
        // Prefix truncation, never a panic, returns bytes written.
        let mut tiny = [0xFFu8; 4];
        assert_eq!(format_ipv4([192, 168, 0, 1], &mut tiny), 4);
        assert_eq!(&tiny, b"192.");

        let mut one = [0u8; 1];
        assert_eq!(format_ipv4([192, 168, 0, 1], &mut one), 1);
        assert_eq!(&one, b"1");

        let mut empty: [u8; 0] = [];
        assert_eq!(format_ipv4([192, 168, 0, 1], &mut empty), 0);
    }

    #[test]
    fn uptime_padding_and_wrap() {
        let mut out = [0xFFu8; 12];
        assert_eq!(format_uptime(0, &mut out), 11);
        assert_eq!(&out[..11], b"UP 00:00:00");
        assert_eq!(out[11], 0xFF);

        assert_eq!(format_uptime(5, &mut out), 11);
        assert_eq!(&out[..11], b"UP 00:00:05");

        assert_eq!(format_uptime(3723, &mut out), 11); // 1h 2m 3s
        assert_eq!(&out[..11], b"UP 01:02:03");

        assert_eq!(format_uptime(86399, &mut out), 11);
        assert_eq!(&out[..11], b"UP 23:59:59");

        // Hours wrap modulo 100: 100h -> 00, 101h 1m 1s -> 01:01:01.
        assert_eq!(format_uptime(100 * 3600, &mut out), 11);
        assert_eq!(&out[..11], b"UP 00:00:00");

        assert_eq!(format_uptime(101 * 3600 + 61, &mut out), 11);
        assert_eq!(&out[..11], b"UP 01:01:01");
    }

    #[test]
    fn uptime_truncates_safely() {
        let mut tiny = [0u8; 3];
        assert_eq!(format_uptime(3723, &mut tiny), 3);
        assert_eq!(&tiny, b"UP ");

        let mut empty: [u8; 0] = [];
        assert_eq!(format_uptime(3723, &mut empty), 0);
    }

    #[test]
    fn thread_letters() {
        assert_eq!(thread_letter(0), b'R');
        assert_eq!(thread_letter(1), b'>');
        assert_eq!(thread_letter(2), b'B');
        assert_eq!(thread_letter(3), b'T');
        assert_eq!(thread_letter(4), b'-');
        assert_eq!(thread_letter(255), b'-');
    }

    #[test]
    fn badge_values() {
        assert_eq!(badge_ok(true), 1);
        assert_eq!(badge_ok(false), 0);
    }

    #[test]
    fn cache_first_call_all_then_no_change() {
        // const fn: usable in a const context.
        const FRESH: MetricsCache = MetricsCache::new();
        let mut cache = FRESH;

        let m = base();
        assert_eq!(cache.changed_fields(&m), CHANGED_ALL);
        assert_eq!(
            CHANGED_ALL,
            CHANGED_TICKS | CHANGED_MEM | CHANGED_NET | CHANGED_BLK | CHANGED_WINDOWS
        );
        assert_eq!(THREADS_WINDOWS, CHANGED_THREADS_WINDOWS);

        // Identical snapshot: nothing dirty, repeatedly.
        assert_eq!(cache.changed_fields(&m), 0);
        assert_eq!(cache.changed_fields(&m), 0);
    }

    #[test]
    fn cache_single_field_changes_map_to_groups() {
        let mut cache = MetricsCache::new();
        let mut m = base();
        assert_eq!(cache.changed_fields(&m), CHANGED_ALL);

        m.ticks += 1;
        assert_eq!(cache.changed_fields(&m), CHANGED_TICKS);
        m.mouse_packets += 1;
        assert_eq!(cache.changed_fields(&m), CHANGED_TICKS);
        m.keys += 1;
        assert_eq!(cache.changed_fields(&m), CHANGED_TICKS);

        m.free_frames -= 1;
        assert_eq!(cache.changed_fields(&m), CHANGED_MEM);
        m.total_frames += 1;
        assert_eq!(cache.changed_fields(&m), CHANGED_MEM);

        m.dhcp_ip[3] += 1;
        assert_eq!(cache.changed_fields(&m), CHANGED_NET);
        m.net_up = false;
        assert_eq!(cache.changed_fields(&m), CHANGED_NET);
        m.arp_ok = false;
        assert_eq!(cache.changed_fields(&m), CHANGED_NET);

        m.blk_sectors += 1;
        assert_eq!(cache.changed_fields(&m), CHANGED_BLK);
        m.blk_up = false;
        assert_eq!(cache.changed_fields(&m), CHANGED_BLK);

        m.windows += 1;
        assert_eq!(cache.changed_fields(&m), CHANGED_WINDOWS);
        assert_eq!(cache.changed_fields(&m), 0);
    }

    #[test]
    fn cache_snapshot_updates_and_multi_group() {
        let mut cache = MetricsCache::new();
        let mut m = base();
        assert_eq!(cache.changed_fields(&m), CHANGED_ALL);

        // Back-and-forth still registers vs the latest snapshot.
        m.ticks += 1;
        assert_eq!(cache.changed_fields(&m), CHANGED_TICKS);
        m.ticks -= 1;
        assert_eq!(cache.changed_fields(&m), CHANGED_TICKS);
        assert_eq!(cache.changed_fields(&m), 0);

        // Several groups at once -> exactly those bits.
        m.ticks += 1;
        m.free_frames -= 1;
        m.net_up = false;
        m.windows += 1;
        assert_eq!(
            cache.changed_fields(&m),
            CHANGED_TICKS | CHANGED_MEM | CHANGED_NET | CHANGED_WINDOWS
        );
        assert_eq!(cache.changed_fields(&m), 0);
    }

    #[test]
    fn series_empty_latest_and_max_are_zero() {
        const FRESH: Series = Series::new();
        let s = FRESH;
        assert_eq!(s.len(), 0);
        assert_eq!(s.latest(), 0);
        assert_eq!(s.max(), 0);
        let mut out = [0xFFu32; 60];
        assert_eq!(s.values(&mut out), 0);
        assert_eq!(out[0], 0xFF); // nothing written when empty
    }

    #[test]
    fn series_push_order_latest_and_max() {
        let mut s = Series::new();
        s.push(3);
        s.push(1);
        s.push(4);
        assert_eq!(s.len(), 3);
        assert_eq!(s.latest(), 4);
        assert_eq!(s.max(), 4);
        let mut out = [0xFFu32; 60];
        assert_eq!(s.values(&mut out), 3);
        assert_eq!(&out[..3], &[3, 1, 4]);
        assert_eq!(out[3], 0xFF); // untouched past copied count
    }

    #[test]
    fn series_wraps_dropping_oldest() {
        let mut s = Series::new();
        for v in 0..65u32 {
            s.push(v);
        }
        // Oldest 5 (0..=4) dropped; 5..=64 remain, oldest-first.
        assert_eq!(s.len(), 60);
        assert_eq!(s.latest(), 64);
        assert_eq!(s.max(), 64);
        let mut out = [0u32; 60];
        assert_eq!(s.values(&mut out), 60);
        assert_eq!(out[0], 5);
        assert_eq!(out[1], 6);
        assert_eq!(out[59], 64);
        for i in 0..60 {
            assert_eq!(out[i], 5 + i as u32);
        }
    }

    #[test]
    fn sparkline_normalizes_and_clamps() {
        let mut s = Series::new();
        s.push(0);
        s.push(50);
        s.push(100);
        let bars = sparkline_bars(&s, 100, 10);
        assert_eq!(&bars[..3], &[0, 5, 10]);
        assert!(bars[3..].iter().all(|&v| v == 0)); // missing slots

        // Above max_val clamps to height; at-max is full height.
        let mut over = Series::new();
        over.push(200);
        over.push(100);
        let bars = sparkline_bars(&over, 100, 10);
        assert_eq!(&bars[..2], &[10, 10]);

        // Zero max -> all zero even with data; floor scaling.
        assert_eq!(sparkline_bars(&s, 0, 10), [0i32; 60]);
        assert_eq!(sparkline_bars(&s, 100, 0), [0i32; 60]);
        assert_eq!(sparkline_bars(&s, 100, -3), [0i32; 60]);
        let mut floor = Series::new();
        floor.push(1);
        assert_eq!(sparkline_bars(&floor, 3, 10)[0], 3); // 1*10/3 floor

        // Empty series -> all zero.
        assert_eq!(sparkline_bars(&Series::new(), 100, 10), [0i32; 60]);
    }

    #[test]
    fn rate_per_sec_edges() {
        assert_eq!(rate_per_sec(100, 250, 3), 50);
        assert_eq!(rate_per_sec(0, 0, 5), 0);
        assert_eq!(rate_per_sec(7, 7, 5), 0);
        assert_eq!(rate_per_sec(100, 250, 0), 0); // elapsed 0
        assert_eq!(rate_per_sec(250, 100, 3), 0); // now < prev
        assert_eq!(rate_per_sec(u64::MAX, 0, 1), 0); // wrapped counter
        assert_eq!(rate_per_sec(0, u64::MAX, 1), u64::MAX);
        assert_eq!(rate_per_sec(0, 10, 3), 3); // floor
    }

    #[test]
    fn memory_bar_width_edges() {
        // pct 0 / 50 / 100 at a non-round width.
        assert_eq!(memory_bar_width(&frames(100, 100), 37), 0);
        assert_eq!(memory_bar_width(&frames(100, 50), 80), 40);
        assert_eq!(memory_bar_width(&frames(100, 0), 37), 37);
        // Floor: pct 33 (1/3 used) of width 10 -> 3.
        assert_eq!(memory_bar_width(&frames(3, 2), 10), 3);
        // Negative / zero width -> 0 regardless of pct.
        assert_eq!(memory_bar_width(&frames(100, 0), -10), 0);
        assert_eq!(memory_bar_width(&frames(100, 0), 0), 0);
        assert_eq!(memory_bar_width(&frames(0, 0), 80), 0); // pct 0
    }
}
