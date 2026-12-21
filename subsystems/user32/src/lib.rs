//! `user32.dll` layer (M11): window/message APIs over `win32k`.
//!
//! State is explicit (`&mut WindowManager` params) rather than the
//! process-global tables real user32 hides — documented M11
//! deviation (S14); the Win32 signatures otherwise match:
//! failures return NULL/FALSE with `SetLastError` mapped from the
//! underlying NTSTATUS (class-not-found → `ERROR_INVALID_WINDOW_HANDLE`).

#![no_std]

#[cfg(test)]
extern crate std;

use kernelbase::{fail_with, FALSE, TRUE};
use ntabi::NtStatus;
use win32k::queue::{translate_message as translate_impl, MessageQueue, Msg, WndProc};
use win32k::{Hwnd, WindowManager};

/// ERROR_INVALID_WINDOW_HANDLE
pub const ERROR_INVALID_WINDOW_HANDLE: u32 = 1400;

/// Register a window class. Returns TRUE/FALSE (BOOL).
pub fn register_class(wm: &mut WindowManager, name: &str) -> u32 {
    match wm.register_class(name) {
        Ok(()) => TRUE,
        Err(s) => {
            fail_with(s);
            FALSE
        }
    }
}

/// `CreateWindowEx` → HWND (0 on failure, last-error set).
#[allow(clippy::too_many_arguments)]
pub fn create_window_ex(
    wm: &mut WindowManager,
    class: &str,
    title: &str,
    style: u32,
    x: i32,
    y: i32,
    width: i32,
    height: i32,
    parent: Hwnd,
    proc_id: u32,
) -> Hwnd {
    match wm.create_window(class, title, x, y, width, height, style, proc_id, parent) {
        Ok(h) => h,
        Err(s) => {
            if s == NtStatus::OBJECT_NAME_NOT_FOUND {
                kernelbase::set_last_error(ERROR_INVALID_WINDOW_HANDLE);
            } else {
                fail_with(s);
            }
            Hwnd::INVALID
        }
    }
}

/// `DestroyWindow` → BOOL.
pub fn destroy_window(wm: &mut WindowManager, hwnd: Hwnd) -> u32 {
    match wm.destroy_window(hwnd) {
        Ok(()) => TRUE,
        Err(s) => {
            fail_with(s);
            FALSE
        }
    }
}

/// `ShowWindow` → BOOL (previous visibility: TRUE if was visible).
pub fn show_window(wm: &mut WindowManager, hwnd: Hwnd, show: bool) -> u32 {
    let was_visible = wm
        .get(hwnd)
        .map(|w| w.state == win32k::window::WindowState::Visible)
        .unwrap_or(false);
    match wm.show_window(hwnd, show) {
        Ok(()) => was_visible as u32,
        Err(s) => {
            fail_with(s);
            FALSE
        }
    }
}

/// `GetMessage` → BOOL (false on WM_QUIT / empty in v1 non-blocking
/// model — see win32k queue docs).
pub fn get_message(queue: &mut MessageQueue, out: &mut Msg) -> u32 {
    if queue.get_message(out) {
        TRUE
    } else {
        FALSE
    }
}

/// `TranslateMessage` → BOOL (TRUE if a CHAR was generated+queued
/// by a real queue; here returns whether translation applies —
/// callers post the result. Kept pure for host testing.)
pub fn translate_message(msg: &Msg) -> Option<Msg> {
    translate_impl(msg)
}

/// `DispatchMessage`: route to the window's registered WndProc.
/// Invalid HWND/proc → 0 with last-error set (never a fake proc call).
pub fn dispatch_message(wm: &WindowManager, procs: &[Option<WndProc>], msg: &Msg) -> i64 {
    let window = match wm.get(Hwnd(msg.hwnd)) {
        Ok(w) => w,
        Err(s) => {
            if msg.hwnd != 0 {
                fail_with(s);
            }
            return 0;
        }
    };
    match procs.get(window.proc_id as usize).copied().flatten() {
        Some(proc_fn) => proc_fn(msg.hwnd, msg.message, msg.wparam, msg.lparam),
        None => {
            kernelbase::set_last_error(ERROR_INVALID_WINDOW_HANDLE);
            0
        }
    }
}

/// `PostMessage` → BOOL.
pub fn post_message(queue: &mut MessageQueue, hwnd: Hwnd, message: u32, w: u64, l: u64) -> u32 {
    match queue.post(Msg::new(hwnd.get(), message, w, l)) {
        Ok(()) => TRUE,
        Err(s) => {
            fail_with(s);
            FALSE
        }
    }
}

/// `PostQuitMessage` (exit code retrievable via queue).
pub fn post_quit_message(queue: &mut MessageQueue, code: i32) {
    let _ = queue.post_quit(code);
}

/// Subsystem name.
pub const NAME: &str = "user32";

#[cfg(test)]
mod tests {
    use super::*;
    use win32k::queue::wm;

    static PROC_CALLS: core::sync::atomic::AtomicU32 = core::sync::atomic::AtomicU32::new(0);
    extern "C" fn test_proc(hwnd: u32, msg: u32, _w: u64, _l: u64) -> i64 {
        let _ = (hwnd, msg);
        PROC_CALLS.fetch_add(1, core::sync::atomic::Ordering::SeqCst);
        42
    }

    #[test]
    fn window_and_message_flow() {
        let mut wm = WindowManager::new();
        assert_eq!(register_class(&mut wm, "TestCls"), TRUE);
        assert_eq!(register_class(&mut wm, "TestCls"), FALSE); // duplicate
        assert_eq!(kernelbase::get_last_error(), 487); // CONFLICTING_ADDRESSES mapping
        let hwnd = create_window_ex(&mut wm, "TestCls", "t", 0, 0, 0, 100, 80, Hwnd::INVALID, 0);
        assert!(hwnd.is_valid());
        assert_eq!(
            create_window_ex(&mut wm, "Missing", "t", 0, 0, 0, 10, 10, Hwnd::INVALID, 0),
            Hwnd::INVALID
        );
        assert_eq!(kernelbase::get_last_error(), ERROR_INVALID_WINDOW_HANDLE);
        assert_eq!(show_window(&mut wm, hwnd, true), FALSE); // was not visible
        assert_eq!(show_window(&mut wm, hwnd, true), TRUE); // was visible

        let procs: [Option<WndProc>; 4] = [Some(test_proc), None, None, None];
        let mut q = MessageQueue::new();
        assert_eq!(post_message(&mut q, hwnd, wm::USER + 5, 1, 2), TRUE);
        let mut msg = Msg::new(0, 0, 0, 0);
        assert_eq!(get_message(&mut q, &mut msg), TRUE);
        assert_eq!(dispatch_message(&wm, &procs, &msg), 42);
        assert_eq!(PROC_CALLS.load(core::sync::atomic::Ordering::SeqCst), 1);
        // Dispatch to a bogus HWND: 0 + last-error, proc not called.
        let bogus = Msg::new(0xDEAD, wm::PAINT, 0, 0);
        assert_eq!(dispatch_message(&wm, &procs, &bogus), 0);
        assert_eq!(PROC_CALLS.load(core::sync::atomic::Ordering::SeqCst), 1);
        post_quit_message(&mut q, 3);
        assert_eq!(get_message(&mut q, &mut msg), FALSE);
        assert_eq!(q.quit_code(), 3);
        assert_eq!(destroy_window(&mut wm, hwnd), TRUE);
        assert_eq!(destroy_window(&mut wm, hwnd), FALSE); // already gone
    }
}
