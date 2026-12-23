//! PS/2 keyboard (scancode set 2) + mouse packet decoding (M11).
//!
//! The decode state machines are pure and host-tested. Target port
//! I/O (`#[cfg(target_os = "none")]`) polls the controller data port
//! and buffers bytes for the IRQ1 handler the kernel registers;
//! every port access is a documented `// SAFETY:` block.

/// Decoded key event.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum KeyEvent {
    /// Character key (ASCII after shift/caps folding).
    Char(u8),
    /// Named key press (VK code).
    KeyDown(u16),
    /// Named key release (VK code).
    KeyUp(u16),
}

/// Keyboard decoder state.
#[derive(Clone, Copy, Debug, Default)]
pub struct KeyboardState {
    lshift: bool,
    rshift: bool,
    caps: bool,
    extended: bool,
    break_pending: bool,
}

/// VK codes the decoder emits for named keys.
pub mod vk {
    pub const BACK: u16 = 0x08;
    pub const TAB: u16 = 0x09;
    pub const RETURN: u16 = 0x0D;
    pub const SHIFT: u16 = 0x10;
    pub const CONTROL: u16 = 0x11;
    pub const ESCAPE: u16 = 0x1B;
    pub const SPACE: u16 = 0x20;
    pub const LEFT: u16 = 0x25;
    pub const UP: u16 = 0x26;
    pub const RIGHT: u16 = 0x27;
    pub const DOWN: u16 = 0x28;
    pub const PRIOR: u16 = 0x21; // Page Up
    pub const NEXT: u16 = 0x22; // Page Down
    pub const END: u16 = 0x23;
    pub const HOME: u16 = 0x24;
    pub const CAPSLOCK: u16 = 0x14;
}

fn letter_to_vk(letter: u8) -> u16 {
    letter.to_ascii_uppercase() as u16
}

impl KeyboardState {
    pub const fn new() -> Self {
        Self {
            lshift: false,
            rshift: false,
            caps: false,
            extended: false,
            break_pending: false,
        }
    }

    pub const fn shift(&self) -> bool {
        self.lshift || self.rshift
    }

    /// Feed one scancode byte (set 2). Returns an event on completion
    /// of a make/break sequence, else None (prefix bytes).
    pub fn feed(&mut self, code: u8) -> Option<KeyEvent> {
        if code == 0xE0 {
            self.extended = true;
            return None;
        }
        if code == 0xF0 {
            self.break_pending = true;
            return None;
        }
        let extended = self.extended;
        let released = self.break_pending;
        self.extended = false;
        self.break_pending = false;

        // Modifiers first (track state on both edges).
        match (extended, code) {
            (false, 0x12) => {
                self.lshift = !released;
                return Some(if_released(released, vk::SHIFT));
            }
            (false, 0x59) => {
                self.rshift = !released;
                return Some(if_released(released, vk::SHIFT));
            }
            (false, 0x58) => {
                if !released {
                    self.caps = !self.caps;
                }
                return Some(if_released(released, vk::CAPSLOCK));
            }
            _ => {}
        }
        if extended {
            let vk_code = match code {
                0x75 => vk::UP,
                0x72 => vk::DOWN,
                0x6B => vk::LEFT,
                0x74 => vk::RIGHT,
                0x6C => vk::HOME,
                0x69 => vk::END,
                0x7D => vk::PRIOR,
                0x7A => vk::NEXT,
                0x14 => vk::CONTROL,
                _ => return None,
            };
            return Some(if_released(released, vk_code));
        }
        // Character keys (make only produces Char; break produces KeyUp).
        let ch = scancode_to_ascii(code, self.shift(), self.caps);
        match (ch, released) {
            (Some(c), false) => Some(KeyEvent::Char(c)),
            (Some(c), true) => Some(KeyEvent::KeyUp(c.to_ascii_uppercase() as u16)),
            (None, false) => named_make(code).map(KeyEvent::KeyDown),
            (None, true) => named_make(code).map(KeyEvent::KeyUp),
        }
    }
}

fn if_released(released: bool, vk_code: u16) -> KeyEvent {
    if released {
        KeyEvent::KeyUp(vk_code)
    } else {
        KeyEvent::KeyDown(vk_code)
    }
}

fn named_make(code: u8) -> Option<u16> {
    match code {
        0x76 => Some(vk::ESCAPE),
        0x66 => Some(vk::BACK),
        0x0D => Some(vk::TAB),
        0x5A => Some(vk::RETURN),
        0x14 => Some(vk::CONTROL),
        0x29 => Some(vk::SPACE as u16),
        _ => None,
    }
}

/// Set-2 scancode (unextended) → ASCII char with shift/caps folding.
fn scancode_to_ascii(code: u8, shift: bool, caps: bool) -> Option<u8> {
    let (lower, shifted) = match code {
        0x1C => (b'a', b'A'),
        0x32 => (b'b', b'B'),
        0x21 => (b'c', b'C'),
        0x23 => (b'd', b'D'),
        0x24 => (b'e', b'E'),
        0x2B => (b'f', b'F'),
        0x34 => (b'g', b'G'),
        0x33 => (b'h', b'H'),
        0x43 => (b'i', b'I'),
        0x3B => (b'j', b'J'),
        0x42 => (b'k', b'K'),
        0x4B => (b'l', b'L'),
        0x3A => (b'm', b'M'),
        0x31 => (b'n', b'N'),
        0x44 => (b'o', b'O'),
        0x4D => (b'p', b'P'),
        0x15 => (b'q', b'Q'),
        0x2D => (b'r', b'R'),
        0x1B => (b's', b'S'),
        0x2C => (b't', b'T'),
        0x3C => (b'u', b'U'),
        0x4A => (b'/', b'?'),
        0x22 => (b'x', b'X'),
        0x35 => (b'y', b'Y'),
        0x1A => (b'z', b'Z'),
        0x16 => (b'1', b'!'),
        0x1E => (b'2', b'@'),
        0x26 => (b'3', b'#'),
        0x25 => (b'4', b'$'),
        0x2E => (b'5', b'%'),
        0x36 => (b'6', b'^'),
        0x3D => (b'7', b'&'),
        0x3E => (b'8', b'*'),
        0x46 => (b'9', b'('),
        0x45 => (b'0', b')'),
        0x4E => (b'-', b'_'),
        0x55 => (b'=', b'+'),
        0x54 => (b'[', b'{'),
        0x5B => (b']', b'}'),
        0x4C => (b';', b':'),
        0x52 => (b'\'', b'"'),
        0x0E => (b'`', b'~'),
        0x5D => (b'\\', b'|'),
        0x41 => (b',', b'<'),
        0x49 => (b'.', b'>'),
        _ => return None,
    };
    let is_letter = lower.is_ascii_alphabetic();
    let upper = if is_letter { shift ^ caps } else { shift };
    Some(if upper { shifted } else { lower })
}

/// One decoded mouse packet (relative motion + buttons).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct MousePacket {
    pub dx: i32,
    pub dy: i32,
    pub left: bool,
    pub right: bool,
    pub middle: bool,
}

/// PS/2 mouse packet decoder (bit3 sync). Packet length is 3 for a
/// standard mouse (device ID 0x00) or 4 for IntelliMouse wheel mode
/// (device ID 0x03); the kernel sets it from the `0xF2` ID query at
/// enable time so the parser always matches the device.
#[derive(Clone, Copy, Debug)]
pub struct MouseState {
    buf: [u8; 4],
    pos: usize,
    packet_len: usize,
}

impl Default for MouseState {
    fn default() -> Self {
        Self::new()
    }
}

impl MouseState {
    pub const fn new() -> Self {
        Self {
            buf: [0; 4],
            pos: 0,
            packet_len: 3,
        }
    }

    /// Set the expected packet length (3 or 4); resets sync state.
    pub fn set_packet_len(&mut self, len: usize) {
        if len == 3 || len == 4 {
            self.packet_len = len;
            self.pos = 0;
        }
    }

    pub fn packet_len(&self) -> usize {
        self.packet_len
    }

    /// Feed one byte; returns a packet on the last byte.
    /// Out-of-sync bytes (bit3 clear when expecting byte 0) are
    /// discarded and the decoder stays at pos 0 until a valid sync
    /// byte arrives. Overflow packets (byte0 bits 6/7 set) are
    /// dropped whole: neither motion nor button state from an
    /// overflowed packet is ever reported, so a fast flick can never
    /// wrap the cursor or synthesize a phantom button edge. A real
    /// button held through an overflow re-reports on the next packet.
    pub fn feed(&mut self, byte: u8) -> Option<MousePacket> {
        if self.pos == 0 && byte & 0x08 == 0 {
            return None; // resync: wait for a valid first byte
        }
        self.buf[self.pos] = byte;
        self.pos += 1;
        if self.pos < self.packet_len {
            return None;
        }
        self.pos = 0;
        let b0 = self.buf[0];
        if b0 & 0xC0 != 0 {
            return None; // overflow: drop packet, emit nothing
        }
        let sign_x = if b0 & 0x10 != 0 { -256 } else { 0 };
        let sign_y = if b0 & 0x20 != 0 { -256 } else { 0 };
        let dx = sign_x + self.buf[1] as i32;
        let dy = -(sign_y + self.buf[2] as i32); // screen Y is inverted
        Some(MousePacket {
            dx,
            dy,
            left: b0 & 0x01 != 0,
            right: b0 & 0x02 != 0,
            middle: b0 & 0x04 != 0,
        })
    }
}

/// One mouse-button edge transition, captured at the position the
/// cursor held when the packet arrived.
///
/// The desktop loop drains up to 48 mouse bytes per iteration and
/// samples the final `MOUSE_BUTTONS` state; a press+release inside
/// one drain batch would collapse to "no change" and the click would
/// be lost. The drain therefore records every button-state change
/// into a [`ButtonEdgeQueue`]; the consumer dispatches one
/// pressed/released event per edge at its recorded position, so
/// rapid clicks can never be coalesced away. Movement deltas remain
/// coalesced by the consumer (latest position wins).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ButtonEdge {
    /// Button bitmask after the transition (bit0 left, bit1 right,
    /// bit2 middle).
    pub buttons: u8,
    /// Cursor position when the transition packet arrived.
    pub x: i32,
    pub y: i32,
}

const BUTTON_EDGE_CAP: usize = 32;

/// Lock-free single-producer/single-consumer ring of button edges
/// (same single-CPU contract as `MouseState`: the producer is the
/// IRQ12 handler or the desktop poll, the consumer is the desktop
/// loop; no locks, no allocation). Packed cells hold
/// `buttons | x<<8 | y<<32` plus a valid bit (bit 63) so a
/// legitimate `(0, 0, buttons=0)` edge is distinguishable from an
/// empty slot. When full, the oldest edges are dropped (the
/// consumer drains every iteration; overflow only happens while no
/// consumer runs, e.g. the legacy desktop). Packing:
/// `valid<<63 | y:i16<<24 | x:i16<<8 | buttons`.
pub struct ButtonEdgeQueue {
    cells: [core::sync::atomic::AtomicU64; BUTTON_EDGE_CAP],
    head: core::sync::atomic::AtomicU32,
    tail: core::sync::atomic::AtomicU32,
}

impl ButtonEdgeQueue {
    pub const fn new() -> Self {
        const ZERO: core::sync::atomic::AtomicU64 = core::sync::atomic::AtomicU64::new(0);
        Self {
            cells: [ZERO; BUTTON_EDGE_CAP],
            head: core::sync::atomic::AtomicU32::new(0),
            tail: core::sync::atomic::AtomicU32::new(0),
        }
    }

    /// Record a button-state transition. Never blocks; overwrites
    /// the oldest unconsumed edge when full. Coordinates saturate to
    /// i16 (screen space is 0..=65535; negatives clamp at the edges)
    /// and sign-extend on pop, so no stale sign bits can alias into a
    /// phantom position.
    pub fn push(&self, edge: ButtonEdge) {
        let packed = (edge.buttons as u64 & 0xFF)
            | (((edge.x.clamp(i16::MIN as i32, i16::MAX as i32) as i16 as u16) as u64) << 8)
            | (((edge.y.clamp(i16::MIN as i32, i16::MAX as i32) as i16 as u16) as u64) << 24)
            | (1u64 << 63);
        let head = self.head.load(core::sync::atomic::Ordering::Relaxed);
        self.cells[(head % BUTTON_EDGE_CAP as u32) as usize].store(
            packed,
            core::sync::atomic::Ordering::Relaxed,
        );
        self.head.store(head + 1, core::sync::atomic::Ordering::Relaxed);
    }

    /// Pop the oldest unconsumed edge, or None when drained.
    /// Skips stale cells when the producer lapped the consumer.
    pub fn pop(&self) -> Option<ButtonEdge> {
        let head = self.head.load(core::sync::atomic::Ordering::Relaxed);
        let mut tail = self.tail.load(core::sync::atomic::Ordering::Relaxed);
        if head - tail > BUTTON_EDGE_CAP as u32 {
            tail = head - BUTTON_EDGE_CAP as u32;
            self.tail.store(tail, core::sync::atomic::Ordering::Relaxed);
        }
        if tail == head {
            return None;
        }
        let packed = self.cells[(tail % BUTTON_EDGE_CAP as u32) as usize]
            .load(core::sync::atomic::Ordering::Relaxed);
        self.tail.store(tail + 1, core::sync::atomic::Ordering::Relaxed);
        if packed & (1u64 << 63) == 0 {
            return None;
        }
        Some(ButtonEdge {
            buttons: packed as u8,
            // x occupies bits 8..23, y bits 24..39 (i16 each,
            // sign-extended); bit 63 is the valid flag.
            x: ((packed >> 8) as u16) as i16 as i32,
            y: ((packed >> 24) as u16) as i16 as i32,
        })
    }

    /// Drop all pending edges (session handover; the legacy desktop
    /// reads `MOUSE_BUTTONS` directly and never consumes edges).
    pub fn reset(&self) {
        let head = self.head.load(core::sync::atomic::Ordering::Relaxed);
        self.tail.store(head, core::sync::atomic::Ordering::Relaxed);
    }
}

// --- Target port access (bounded; status polling only) ---

/// Poll the PS/2 data port without blocking long: returns one byte
/// if the controller has data ready (either device).
///
/// # Safety invariants
/// Port I/O only (0x60/0x64); read of status then data is the
/// documented controller protocol. No memory effects; ring 0.
/// Callable from IRQ or poll context (no locks held). Prefer the
/// tagged polls in mixed keyboard+mouse drain loops: keyboard and
/// mouse bytes share the data port, distinguished by status
/// bit5 (aux output-buffer-full) — reading the wrong device's byte
/// corrupts that device's decoder stream.
#[cfg(target_os = "none")]
pub fn poll_byte() -> Option<u8> {
    poll_tagged(None)
}

/// Poll one keyboard byte (status bit0 set, bit5 clear), or None
/// without touching the data port when the pending byte is a mouse
/// byte (or nothing is pending). Invariants as [`poll_byte`].
#[cfg(target_os = "none")]
pub fn poll_keyboard_byte() -> Option<u8> {
    poll_tagged(Some(false))
}

/// Poll one mouse (aux) byte (status bit0 set, bit5 set), or None
/// without touching the data port when the pending byte is a
/// keyboard byte (or nothing is pending). Invariants as
/// [`poll_byte`].
#[cfg(target_os = "none")]
pub fn poll_mouse_byte() -> Option<u8> {
    poll_tagged(Some(true))
}

#[cfg(target_os = "none")]
fn poll_tagged(want_mouse: Option<bool>) -> Option<u8> {
    let status: u8;
    // SAFETY: per poll_byte docs. `in al, dx` with dx=0x64.
    unsafe {
        core::arch::asm!(
            "in al, dx",
            in("dx") 0x64u16,
            out("al") status,
            options(nomem, nostack, preserves_flags),
        );
    }
    if status & 0x01 == 0 {
        return None;
    }
    if let Some(want) = want_mouse {
        // Status bit5 (0x20) = aux output-buffer-full: set only for
        // mouse bytes. (Bit3 is command/data state, not a reliable
        // source discriminator across controllers.)
        let is_mouse = status & 0x20 != 0;
        if is_mouse != want {
            return None; // other device's byte: leave it queued
        }
    }
    let data: u8;
    // SAFETY: as above, data port 0x60.
    unsafe {
        core::arch::asm!(
            "in al, dx",
            in("dx") 0x60u16,
            out("al") data,
            options(nomem, nostack, preserves_flags),
        );
    }
    Some(data)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::vec;
    use std::vec::Vec;

    fn feed_all(kb: &mut KeyboardState, codes: &[u8]) -> Vec<KeyEvent> {
        codes.iter().filter_map(|&c| kb.feed(c)).collect()
    }

    #[test]
    fn keyboard_letters_shift_caps() {
        let mut kb = KeyboardState::new();
        // 'a' make = 0x1C, break = F0 1C.
        assert_eq!(feed_all(&mut kb, &[0x1C]), vec![KeyEvent::Char(b'a')]);
        assert_eq!(
            feed_all(&mut kb, &[0xF0, 0x1C]),
            vec![KeyEvent::KeyUp(b'A' as u16)]
        );
        // Shift+‘a’ = 'A'; caps toggles letters but not digits.
        kb.feed(0x12);
        assert_eq!(feed_all(&mut kb, &[0x1C]), vec![KeyEvent::Char(b'A')]);
        kb.feed(0xF0);
        kb.feed(0x12);
        kb.feed(0x58); // caps on
        assert_eq!(feed_all(&mut kb, &[0x1C]), vec![KeyEvent::Char(b'A')]);
        assert_eq!(feed_all(&mut kb, &[0x16]), vec![KeyEvent::Char(b'1')]); // digit unaffected by caps
        kb.feed(0x58); // caps off
                       // Shifted digit: '!' via shift+1.
        kb.feed(0x12);
        assert_eq!(feed_all(&mut kb, &[0x16]), vec![KeyEvent::Char(b'!')]);
    }

    #[test]
    fn keyboard_extended_and_named() {
        let mut kb = KeyboardState::new();
        assert_eq!(
            feed_all(&mut kb, &[0xE0, 0x75]),
            vec![KeyEvent::KeyDown(vk::UP)]
        );
        assert_eq!(
            feed_all(&mut kb, &[0xE0, 0x6C]),
            vec![KeyEvent::KeyDown(vk::HOME)]
        );
        assert_eq!(
            feed_all(&mut kb, &[0xE0, 0x69]),
            vec![KeyEvent::KeyDown(vk::END)]
        );
        assert_eq!(
            feed_all(&mut kb, &[0xE0, 0x7D]),
            vec![KeyEvent::KeyDown(vk::PRIOR)]
        );
        assert_eq!(
            feed_all(&mut kb, &[0xE0, 0x7A]),
            vec![KeyEvent::KeyDown(vk::NEXT)]
        );
        assert_eq!(
            feed_all(&mut kb, &[0xE0, 0xF0, 0x75]),
            vec![KeyEvent::KeyUp(vk::UP)]
        );
        assert_eq!(
            feed_all(&mut kb, &[0x5A]),
            vec![KeyEvent::KeyDown(vk::RETURN)]
        );
        assert_eq!(
            feed_all(&mut kb, &[0x76]),
            vec![KeyEvent::KeyDown(vk::ESCAPE)]
        );
        // Prefix bytes alone produce no events.
        assert_eq!(feed_all(&mut kb, &[0xE0]), Vec::new());
        assert_eq!(feed_all(&mut kb, &[0xF0]), Vec::new());
    }

    #[test]
    fn mouse_packets_and_resync() {
        let mut m = MouseState::new();
        // Garbage byte (sync bit clear) dropped.
        assert_eq!(m.feed(0x00), None);
        assert_eq!(m.feed(0x09), None); // sync + left button
        assert_eq!(m.feed(0x05), None);
        let p = m.feed(0x03).unwrap();
        assert_eq!(p.dx, 5);
        assert_eq!(p.dy, -3); // Y inverted (mouse up is negative dy on wire → screen down negated)
        assert!(p.left && !p.right && !p.middle);
        // Negative X motion: sign bit set, byte 0xF0 → dx=-16.
        m.feed(0x18);
        m.feed(0xF0);
        let p = m.feed(0x00).unwrap();
        assert_eq!(p.dx, -16);
        assert_eq!(p.dy, 0);
    }

    #[test]
    fn button_edges_preserve_rapid_press_release_in_one_drain() {
        // Press + release arriving in a single drain batch must
        // yield BOTH edges, in order, at their recorded positions.
        let q = ButtonEdgeQueue::new();
        q.push(ButtonEdge { buttons: 1, x: 100, y: 200 });
        q.push(ButtonEdge { buttons: 0, x: 100, y: 200 });
        assert_eq!(
            q.pop(),
            Some(ButtonEdge { buttons: 1, x: 100, y: 200 })
        );
        assert_eq!(
            q.pop(),
            Some(ButtonEdge { buttons: 0, x: 100, y: 200 })
        );
        assert_eq!(q.pop(), None);
    }

    #[test]
    fn button_edges_right_middle_and_reset() {
        let q = ButtonEdgeQueue::new();
        q.push(ButtonEdge { buttons: 2, x: -5, y: -7 });
        q.push(ButtonEdge { buttons: 0, x: -5, y: -7 });
        assert_eq!(q.pop().unwrap().buttons, 2);
        // reset drops pending edges (session handover).
        q.reset();
        assert_eq!(q.pop(), None);
    }

    #[test]
    fn button_edges_overflow_drops_oldest() {
        let q = ButtonEdgeQueue::new();
        for i in 0..BUTTON_EDGE_CAP + 4 {
            q.push(ButtonEdge { buttons: 1, x: i as i32, y: 0 });
        }
        // Oldest 4 dropped; first surviving edge is i == 4.
        assert_eq!(q.pop().unwrap().x, 4);
    }

    #[test]
    fn mouse_overflow_packets_are_dropped_wholly() {
        // X overflow (byte0 bit6): whole packet dropped, no packet emitted.
        let mut m = MouseState::new();
        assert_eq!(m.feed(0x48), None); // 0b0100_1000: X-overflow + sync
        assert_eq!(m.feed(0x7F), None);
        assert_eq!(m.feed(0x7F), None); // overflow packet: nothing emitted
        // Y overflow with left-button bit set: also dropped whole —
        // button transitions from overflowed packets never fire.
        let mut m = MouseState::new();
        assert_eq!(m.feed(0x89), None); // 0b1000_1001: Y-overflow + sync + left
        assert_eq!(m.feed(0x55), None);
        assert_eq!(m.feed(0x55), None);
        // Stream resyncs: next clean packet decodes normally.
        assert_eq!(m.feed(0x08), None);
        assert_eq!(m.feed(0x01), None);
        let p = m.feed(0x02).unwrap();
        assert_eq!((p.dx, p.dy), (1, -2));
        assert!(!p.left && !p.right && !p.middle);
    }

    /// Kernel-drain simulation: feed bytes through the decoder and
    /// record a button edge only on a validated transition (the same
    /// rule `ps2_drain_mouse` applies). Returns the edge count.
    fn drain_edges(m: &mut MouseState, q: &ButtonEdgeQueue, bytes: &[u8]) -> usize {
        let mut prev: u8 = 0;
        let mut n = 0;
        for &b in bytes {
            if let Some(p) = m.feed(b) {
                let btns = (p.left as u8) | ((p.right as u8) << 1) | ((p.middle as u8) << 2);
                if btns != prev {
                    q.push(ButtonEdge { buttons: btns, x: 0, y: 0 });
                    prev = btns;
                    n += 1;
                }
            }
        }
        n
    }

    #[test]
    fn thousand_movement_packets_emit_zero_button_edges() {
        // 1500 movement-only packets with varied signed deltas,
        // injected dropped bytes mid-packet, garbage bytes, and
        // overflow packets interleaved: ZERO button edges must fire.
        let mut bytes: Vec<u8> = Vec::new();
        let mut seed: u32 = 0x1234_5678;
        let mut next = move || {
            seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            (seed >> 24) as u8
        };
        // Movement bytes are drawn from values that cannot alias as a
        // packet header with button bits set: a byte that could be
        // misread as byte0 after a drop either fails the bit3 sync
        // check or carries overflow bits (dropped whole). (The
        // remaining alias class — dx ≡ 8..=15 mod 256 coinciding with
        // a dropped byte — is a known PS/2 protocol residual; the
        // cli-bracketed drains in the kernel exist to prevent drops.)
        let safe = |v: u8| v & 0x08 == 0 || v & 0xC0 != 0;
        let mut pick = |next: &mut dyn FnMut() -> u8, zero: i32| -> i32 {
            loop {
                let d = (next() as i32) - 128;
                let wire = if zero == 0 { d } else { -d };
                if safe(wire.rem_euclid(256) as u8) {
                    return d;
                }
            }
        };
        for i in 0..1500u32 {
            let dx = pick(&mut next, 0);
            let dy = pick(&mut next, 1);
            // byte0: sync bit3 set, sign bits from deltas, buttons 0.
            let mut b0: u8 = 0x08;
            if dx < 0 {
                b0 |= 0x10;
            }
            if dy > 0 {
                // wire Y is inverted: positive screen dy needs sign bit
                b0 |= 0x20;
            }
            let bx = dx.rem_euclid(256) as u8;
            let by = (-dy).rem_euclid(256) as u8;
            match i % 10 {
                3 => {
                    // dropped byte mid-packet: byte2 never sent
                    bytes.push(b0);
                    bytes.push(bx);
                }
                7 => {
                    // overflow packet (X-overflow bit) with junk deltas
                    bytes.push(b0 | 0x40);
                    bytes.push(0xFF);
                    bytes.push(0xFF);
                }
                9 => {
                    // garbage byte before the packet (sync must skip it)
                    bytes.push(0x00);
                    bytes.push(b0);
                    bytes.push(bx);
                    bytes.push(by);
                }
                _ => {
                    bytes.push(b0);
                    bytes.push(bx);
                    bytes.push(by);
                }
            }
        }
        let mut m = MouseState::new();
        let q = ButtonEdgeQueue::new();
        assert_eq!(drain_edges(&mut m, &q, &bytes), 0);
        assert_eq!(q.pop(), None);
        // Sync recovered: a clean packet still decodes.
        assert_eq!(m.feed(0x08), None);
        assert_eq!(m.feed(0x05), None);
        let p = m.feed(0x03).unwrap();
        assert_eq!((p.dx, p.dy), (5, -3));
    }

    #[test]
    fn intellimouse_four_byte_packets() {
        let mut m = MouseState::new();
        m.set_packet_len(4);
        assert_eq!(m.packet_len(), 4);
        assert_eq!(m.feed(0x09), None); // sync + left
        assert_eq!(m.feed(0x0A), None);
        assert_eq!(m.feed(0x0B), None);
        let p = m.feed(0x7F).unwrap(); // wheel byte: ignored for motion/buttons
        assert_eq!((p.dx, p.dy), (10, -11));
        assert!(p.left);
        // Invalid lengths are rejected.
        m.set_packet_len(5);
        assert_eq!(m.packet_len(), 4);
    }

    #[test]
    fn button_edge_negative_coords_roundtrip() {
        let q = ButtonEdgeQueue::new();
        q.push(ButtonEdge { buttons: 1, x: -5, y: -7 });
        assert_eq!(
            q.pop(),
            Some(ButtonEdge { buttons: 1, x: -5, y: -7 })
        );
        q.push(ButtonEdge { buttons: 2, x: 1919, y: 1079 });
        assert_eq!(
            q.pop(),
            Some(ButtonEdge { buttons: 2, x: 1919, y: 1079 })
        );
    }

    #[test]
    fn button_edge_wraparound_never_replays() {
        // Interleaved push/pop across many wraparounds: strict FIFO,
        // no stale edge ever replayed.
        let q = ButtonEdgeQueue::new();
        for i in 0..1000i32 {
            q.push(ButtonEdge { buttons: 1, x: i, y: 0 });
            assert_eq!(q.pop().unwrap().x, i);
        }
        assert_eq!(q.pop(), None);
        // Burst past capacity, then drain: survivors are the newest
        // CAP edges in order, each exactly once.
        for i in 0..(BUTTON_EDGE_CAP as i32 + 10) {
            q.push(ButtonEdge { buttons: 1, x: i, y: 0 });
        }
        for expect in 10..(BUTTON_EDGE_CAP as i32 + 10) {
            assert_eq!(q.pop().unwrap().x, expect);
        }
        assert_eq!(q.pop(), None);
    }
}
