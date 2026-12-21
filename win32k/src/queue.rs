//! Thread message queues + translation (M11).
//!
//! `GetMessage` semantics in v1: FIFO dequeue; `WM_QUIT` is
//! consumed specially (`get_message` returns false with the exit
//! code retrievable via `take_quit_code`). `TranslateMessage`
//! generates `WM_CHAR` for character-producing keydowns.

use ntabi::{KernelResult, NtStatus};

/// Message constants (winuser.h subset).
pub mod wm {
    pub const NULL: u32 = 0x0000;
    pub const CREATE: u32 = 0x0001;
    pub const DESTROY: u32 = 0x0002;
    pub const PAINT: u32 = 0x000F;
    pub const QUIT: u32 = 0x0012;
    pub const KEYDOWN: u32 = 0x0100;
    pub const KEYUP: u32 = 0x0101;
    pub const CHAR: u32 = 0x0102;
    pub const MOUSEMOVE: u32 = 0x0200;
    pub const LBUTTONDOWN: u32 = 0x0201;
    pub const USER: u32 = 0x0400;
}

/// Virtual-key codes produced by the PS/2 layer.
pub mod vk {
    pub const BACK: u64 = 0x08;
    pub const TAB: u64 = 0x09;
    pub const RETURN: u64 = 0x0D;
    pub const SHIFT: u64 = 0x10;
    pub const CONTROL: u64 = 0x11;
    pub const ESCAPE: u64 = 0x1B;
    pub const SPACE: u64 = 0x20;
    pub const LEFT: u64 = 0x25;
    pub const UP: u64 = 0x26;
    pub const RIGHT: u64 = 0x27;
    pub const DOWN: u64 = 0x28;
}

/// A queued message (MSG layout subset, x64-sized fields).
#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Msg {
    pub hwnd: u32,
    pub message: u32,
    pub wparam: u64,
    pub lparam: u64,
    pub time: u32,
    pub _pad: u32,
}

const _: () = assert!(core::mem::size_of::<Msg>() == 32);

impl Msg {
    pub const fn new(hwnd: u32, message: u32, wparam: u64, lparam: u64) -> Self {
        Self {
            hwnd,
            message,
            wparam,
            lparam,
            time: 0,
            _pad: 0,
        }
    }
}

/// Window procedure.
pub type WndProc = extern "C" fn(u32, u32, u64, u64) -> i64;

/// Bounded FIFO message queue (one per thread in real systems).
pub struct MessageQueue {
    msgs: [Msg; 64],
    head: usize,
    count: usize,
    quit_posted: bool,
    quit_code: i32,
}

impl MessageQueue {
    pub const fn new() -> Self {
        Self {
            msgs: [Msg {
                hwnd: 0,
                message: 0,
                wparam: 0,
                lparam: 0,
                time: 0,
                _pad: 0,
            }; 64],
            head: 0,
            count: 0,
            quit_posted: false,
            quit_code: 0,
        }
    }

    /// Post a message (FIFO). Queue-full → `STATUS_BUFFER_TOO_SMALL`.
    pub fn post(&mut self, msg: Msg) -> KernelResult<()> {
        if self.count >= self.msgs.len() {
            return Err(NtStatus::BUFFER_TOO_SMALL);
        }
        let tail = (self.head + self.count) % self.msgs.len();
        self.msgs[tail] = msg;
        self.count += 1;
        Ok(())
    }

    /// Post a thread-quit (enqueued in FIFO position like Win32,
    /// consumed specially by `get_message`).
    pub fn post_quit(&mut self, exit_code: i32) -> KernelResult<()> {
        self.quit_posted = true;
        self.quit_code = exit_code;
        self.post(Msg::new(0, wm::QUIT, exit_code as u64, 0))
    }

    pub fn len(&self) -> usize {
        self.count
    }

    pub fn is_empty(&self) -> bool {
        self.count == 0
    }

    /// Dequeue oldest. Returns None when empty.
    pub fn get(&mut self) -> Option<Msg> {
        if self.count == 0 {
            return None;
        }
        let msg = self.msgs[self.head];
        self.head = (self.head + 1) % self.msgs.len();
        self.count -= 1;
        Some(msg)
    }

    /// `GetMessage` semantics: true + fill out for a real message;
    /// false (and record exit code) when the next message is WM_QUIT.
    /// Empty queue → false with no quit recorded (v1 non-blocking
    /// model: a blocking GetMessage arrives with the scheduler wait).
    pub fn get_message(&mut self, out: &mut Msg) -> bool {
        match self.get() {
            Some(msg) if msg.message == wm::QUIT => {
                self.quit_posted = false;
                false
            }
            Some(msg) => {
                *out = msg;
                true
            }
            None => false,
        }
    }

    pub fn quit_code(&self) -> i32 {
        self.quit_code
    }

    pub fn quit_posted(&self) -> bool {
        self.quit_posted
    }
}

impl Default for MessageQueue {
    fn default() -> Self {
        Self::new()
    }
}

/// `TranslateMessage`: WM_KEYDOWN (character keys) → optional WM_CHAR.
/// Letters produce uppercase codes (shift state is the keyboard
/// driver's job — it emits CHAR directly for shifted input in the
/// PS/2 layer; this translation covers the unshifted path).
pub fn translate_message(msg: &Msg) -> Option<Msg> {
    if msg.message != wm::KEYDOWN {
        return None;
    }
    let ch: u64 = match msg.wparam {
        0x41..=0x5A => msg.wparam, // 'A'..'Z'
        0x30..=0x39 => msg.wparam, // '0'..'9'
        vk::SPACE => b' ' as u64,
        vk::RETURN => b'\r' as u64,
        vk::BACK => 8,
        vk::TAB => b'\t' as u64,
        vk::ESCAPE => 0x1B,
        _ => return None,
    };
    Some(Msg::new(msg.hwnd, wm::CHAR, ch, msg.lparam))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fifo_and_quit_semantics() {
        let mut q = MessageQueue::new();
        q.post(Msg::new(1, wm::PAINT, 0, 0)).unwrap();
        q.post(Msg::new(1, wm::USER + 1, 42, 7)).unwrap();
        q.post_quit(7).unwrap();
        let mut out = Msg::new(0, 0, 0, 0);
        assert!(q.get_message(&mut out));
        assert_eq!(out.message, wm::PAINT);
        assert!(q.get_message(&mut out));
        assert_eq!((out.message, out.wparam), (wm::USER + 1, 42));
        // WM_QUIT: get_message returns false, code preserved.
        assert!(!q.get_message(&mut out));
        assert_eq!(q.quit_code(), 7);
        assert!(q.is_empty());
    }

    #[test]
    fn queue_overflow() {
        let mut q = MessageQueue::new();
        for _ in 0..64 {
            q.post(Msg::new(1, wm::USER, 0, 0)).unwrap();
        }
        assert_eq!(
            q.post(Msg::new(1, wm::USER, 0, 0)).unwrap_err(),
            NtStatus::BUFFER_TOO_SMALL
        );
        assert_eq!(q.get().unwrap().message, wm::USER);
        q.post(Msg::new(1, wm::PAINT, 0, 0)).unwrap(); // wraps fine
    }

    #[test]
    fn translate_keydown_to_char() {
        let k = Msg::new(9, wm::KEYDOWN, 0x41, 0); // 'A'
        let c = translate_message(&k).unwrap();
        assert_eq!((c.message, c.wparam, c.hwnd), (wm::CHAR, 0x41, 9));
        let k = Msg::new(9, wm::KEYDOWN, vk::RETURN, 0);
        assert_eq!(translate_message(&k).unwrap().wparam, b'\r' as u64);
        let k = Msg::new(9, wm::KEYDOWN, vk::LEFT, 0); // arrow: no char
        assert_eq!(translate_message(&k), None);
        let other = Msg::new(9, wm::PAINT, 0x41, 0);
        assert_eq!(translate_message(&other), None);
    }
}
