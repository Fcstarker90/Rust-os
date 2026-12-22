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

/// PS/2 mouse packet decoder (3-byte packets, bit3 sync).
#[derive(Clone, Copy, Debug, Default)]
pub struct MouseState {
    buf: [u8; 3],
    pos: usize,
}

impl MouseState {
    pub const fn new() -> Self {
        Self {
            buf: [0; 3],
            pos: 0,
        }
    }

    /// Feed one byte; returns a packet on the third byte.
    /// Out-of-sync bytes (bit3 clear when expecting byte 0) are
    /// dropped and resynced. Overflow bytes (byte0 bits 6/7) make the
    /// displacement meaningless: the deltas are zeroed (button state is
    /// still reported) so a fast flick can never wrap the cursor or
    /// jump it across the screen.
    pub fn feed(&mut self, byte: u8) -> Option<MousePacket> {
        if self.pos == 0 && byte & 0x08 == 0 {
            return None; // resync: wait for a valid first byte
        }
        self.buf[self.pos] = byte;
        self.pos += 1;
        if self.pos < 3 {
            return None;
        }
        self.pos = 0;
        let b0 = self.buf[0];
        let overflow = b0 & 0xC0 != 0;
        let sign_x = if b0 & 0x10 != 0 { -256 } else { 0 };
        let sign_y = if b0 & 0x20 != 0 { -256 } else { 0 };
        let dx = if overflow {
            0
        } else {
            sign_x + self.buf[1] as i32
        };
        let dy = if overflow {
            0
        } else {
            -(sign_y + self.buf[2] as i32) // screen Y is inverted
        };
        Some(MousePacket {
            dx,
            dy,
            left: b0 & 0x01 != 0,
            right: b0 & 0x02 != 0,
            middle: b0 & 0x04 != 0,
        })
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
    fn mouse_overflow_zeroes_deltas() {
        // X overflow (byte0 bit6): deltas discarded, stream stays in sync.
        let mut m = MouseState::new();
        assert_eq!(m.feed(0x48), None); // 0b0100_1000: X-overflow + sync
        assert_eq!(m.feed(0x7F), None);
        let p = m.feed(0x7F).unwrap();
        assert_eq!(p.dx, 0);
        assert_eq!(p.dy, 0);
        assert!(!p.left && !p.right && !p.middle);
        // Y overflow (byte0 bit7): buttons still reported.
        let mut m = MouseState::new();
        assert_eq!(m.feed(0x89), None); // 0b1000_1001: Y-overflow + sync + left
        assert_eq!(m.feed(0x55), None);
        let p = m.feed(0x55).unwrap();
        assert_eq!(p.dx, 0);
        assert_eq!(p.dy, 0);
        assert!(p.left);
    }
}
