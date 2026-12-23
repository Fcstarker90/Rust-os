//! Safe Rust bindings to Rust-OS M3 compositor, input, capture, and sysinfo
//! syscalls via `ntdll.dll` (on `target_os = "windows"`) with in-memory host
//! mocks for `cargo test`.

#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct NtosSurfaceInfo {
    pub handle: u64,
    pub user_va: u64,
    pub stride: u32,
    pub width: u32,
    pub height: u32,
    pub flags: u32,
}

#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct NtosInputEvent {
    pub kind: u32,
    pub x: i32,
    pub y: i32,
    pub code: u32,
    pub modifiers: u32,
    pub char_u32: u32,
    pub wheel_delta: i32,
    pub timestamp_us: u32,
}

pub mod input_kind {
    pub const NONE: u32 = 0;
    pub const MOUSE_MOVE: u32 = 1;
    pub const MOUSE_DOWN: u32 = 2;
    pub const MOUSE_UP: u32 = 3;
    pub const MOUSE_WHEEL: u32 = 4;
    pub const KEY_DOWN: u32 = 5;
    pub const KEY_UP: u32 = 6;
    pub const FOCUS: u32 = 7;
    pub const BLUR: u32 = 8;
    pub const CLOSE: u32 = 9;
    pub const HOTKEY: u32 = 10;
}

pub const STATUS_SUCCESS: u32 = 0x0000_0000;
pub const STATUS_TIMEOUT: u32 = 0x0000_0102;
pub const STATUS_INFO_LENGTH_MISMATCH: u32 = 0xC000_0004;

/// Raw `syscall` wrappers for Rust-OS M3 SSDT 61 / 65–72.
/// Using inline `syscall` (Win64 ABI: r10=arg0, rdx=arg1, r8=arg2, r9=arg3,
/// stack [rsp+0x20..]=args 4..7) avoids requiring custom import libs on host
/// Windows toolchains while hitting our real kernel SSDT directly in ring-3!
#[cfg(all(target_os = "windows", target_arch = "x86_64"))]
#[inline(never)]
pub unsafe fn raw_syscall6(
    num: u32,
    a0: u64,
    a1: u64,
    a2: u64,
    a3: u64,
    a4: u64,
    a5: u64,
) -> u32 {
    let ret: u64;
    unsafe {
        core::arch::asm!(
            "sub rsp, 0x40",
            "mov [rsp + 0x20], {a4}",
            "mov [rsp + 0x28], {a5}",
            "syscall",
            "add rsp, 0x40",
            a4 = in(reg) a4,
            a5 = in(reg) a5,
            inlateout("rax") num as u64 => ret,
            in("r10") a0,
            in("rdx") a1,
            in("r8") a2,
            in("r9") a3,
            lateout("rcx") _,
            lateout("r11") _,
        );
    }
    ret as u32
}

#[cfg(all(target_os = "windows", target_arch = "x86_64"))]
pub fn create_surface(w: u32, h: u32, x: i32, y: i32, flags: u32) -> Result<NtosSurfaceInfo, u32> {
    let mut info = NtosSurfaceInfo::default();
    let st = unsafe {
        raw_syscall6(
            65,
            w as u64,
            h as u64,
            x as i64 as u64,
            y as i64 as u64,
            flags as u64,
            &mut info as *mut NtosSurfaceInfo as u64,
        )
    };
    if st == STATUS_SUCCESS {
        Ok(info)
    } else {
        Err(st)
    }
}

#[cfg(all(target_os = "windows", target_arch = "x86_64"))]
pub fn destroy_surface(handle: u64) -> u32 {
    unsafe { raw_syscall6(66, handle, 0, 0, 0, 0, 0) }
}

#[cfg(all(target_os = "windows", target_arch = "x86_64"))]
pub fn present_surface(handle: u64, dx: i32, dy: i32, dw: u32, dh: u32) -> u32 {
    unsafe {
        raw_syscall6(
            67,
            handle,
            dx as i64 as u64,
            dy as i64 as u64,
            dw as u64,
            dh as u64,
            0,
        )
    }
}

#[cfg(all(target_os = "windows", target_arch = "x86_64"))]
pub fn move_resize_surface(handle: u64, x: i32, y: i32, w: u32, h: u32) -> u32 {
    unsafe {
        raw_syscall6(
            68,
            handle,
            x as i64 as u64,
            y as i64 as u64,
            w as u64,
            h as u64,
            0,
        )
    }
}

#[cfg(all(target_os = "windows", target_arch = "x86_64"))]
pub fn set_window_zorder(handle: u64, zorder: u32) -> u32 {
    unsafe { raw_syscall6(69, handle, zorder as u64, 0, 0, 0, 0) }
}

#[cfg(all(target_os = "windows", target_arch = "x86_64"))]
pub fn poll_input_event(handle: u64, timeout_ms: u32) -> Result<Option<NtosInputEvent>, u32> {
    let mut ev = NtosInputEvent::default();
    let st = unsafe {
        raw_syscall6(
            70,
            handle,
            timeout_ms as u64,
            &mut ev as *mut NtosInputEvent as u64,
            0,
            0,
            0,
        )
    };
    if st == STATUS_SUCCESS {
        Ok(Some(ev))
    } else if st == STATUS_TIMEOUT {
        Ok(None)
    } else {
        Err(st)
    }
}

#[cfg(all(target_os = "windows", target_arch = "x86_64"))]
pub fn inject_input_event(handle: u64, ev: &NtosInputEvent) -> u32 {
    unsafe { raw_syscall6(72, handle, ev as *const NtosInputEvent as u64, 0, 0, 0, 0) }
}

#[cfg(all(target_os = "windows", target_arch = "x86_64"))]
pub fn capture_screen(x: i32, y: i32, w: u32, h: u32, dst: &mut [u8]) -> u32 {
    unsafe {
        raw_syscall6(
            71,
            x as i64 as u64,
            y as i64 as u64,
            w as u64,
            h as u64,
            dst.as_mut_ptr() as u64,
            dst.len() as u64,
        )
    }
}

#[cfg(all(target_os = "windows", target_arch = "x86_64"))]
pub fn query_system_information(info_class: u32, buf: &mut [u8]) -> Result<usize, (u32, usize)> {
    let mut ret_len = 0u32;
    let st = unsafe {
        raw_syscall6(
            61,
            info_class as u64,
            buf.as_mut_ptr() as u64,
            buf.len() as u64,
            &mut ret_len as *mut u32 as u64,
            0,
            0,
        )
    };
    if st == STATUS_SUCCESS {
        Ok(ret_len as usize)
    } else {
        Err((st, ret_len as usize))
    }
}

#[cfg(all(target_os = "windows", target_arch = "x86_64"))]
pub fn create_user_process(path: &str, cmd: &str, flags: u32) -> Result<(u64, u32), u32> {
    let mut pbuf = [0u8; 128];
    let plen = path.len().min(127);
    pbuf[..plen].copy_from_slice(&path.as_bytes()[..plen]);
    let mut cbuf = [0u8; 128];
    let clen = cmd.len().min(127);
    cbuf[..clen].copy_from_slice(&cmd.as_bytes()[..clen]);
    let mut handle = 0u64;
    let mut pid = 0u32;
    let st = unsafe {
        raw_syscall6(
            58,
            pbuf.as_ptr() as u64,
            cbuf.as_ptr() as u64,
            flags as u64,
            &mut handle as *mut u64 as u64,
            &mut pid as *mut u32 as u64,
            0,
        )
    };
    if st == STATUS_SUCCESS {
        Ok((handle, pid))
    } else {
        Err(st)
    }
}

#[cfg(all(target_os = "windows", target_arch = "x86_64"))]
pub fn open_process(desired_access: u32, pid: u32) -> Result<u64, u32> {
    let mut handle = 0u64;
    let st = unsafe {
        raw_syscall6(
            59,
            desired_access as u64,
            pid as u64,
            &mut handle as *mut u64 as u64,
            0,
            0,
            0,
        )
    };
    if st == STATUS_SUCCESS {
        Ok(handle)
    } else {
        Err(st)
    }
}

#[cfg(all(target_os = "windows", target_arch = "x86_64"))]
pub fn query_information_process(handle: u64, info_class: u32, buf: &mut [u8]) -> Result<usize, u32> {
    let mut ret_len = 0u32;
    let st = unsafe {
        raw_syscall6(
            60,
            handle,
            info_class as u64,
            buf.as_mut_ptr() as u64,
            buf.len() as u64,
            &mut ret_len as *mut u32 as u64,
            0,
        )
    };
    if st == STATUS_SUCCESS {
        Ok(ret_len as usize)
    } else {
        Err(st)
    }
}

#[cfg(all(target_os = "windows", target_arch = "x86_64"))]
pub fn terminate_process(handle: u64, exit_code: u32) -> u32 {
    unsafe { raw_syscall6(4, handle, exit_code as u64, 0, 0, 0, 0) }
}

/// Read process CreateTime FILETIME (100ns ticks) via ProcessTimes (class 4).
#[cfg(all(target_os = "windows", target_arch = "x86_64"))]
pub fn query_process_create_time(handle: u64) -> Result<u64, u32> {
    let mut buf = [0u8; 32];
    query_information_process(handle, 4, &mut buf)?;
    Ok(u64::from_le_bytes(buf[0..8].try_into().unwrap()))
}
