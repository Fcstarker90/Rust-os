#!/usr/bin/env python3
"""Build native Rust-os C:\\Windows\\System32\\win32u.dll (all 378 Wine 10.0 exports)."""
import os
import re
import subprocess

CC = "x86_64-w64-mingw32-gcc"

REAL_EXPORTS = [
    "DllMain",
    "NtUserCallOneParam",
    "NtUserCallNoParam",
    "NtUserCallTwoParam",
    "NtUserCallHwnd",
    "NtUserCallHwndParam",
    "NtUserShowWindow",
    "NtUserCreateWindowEx",
    "NtUserDestroyWindow",
    "NtUserGetMessage",
    "NtUserPeekMessage",
    "NtUserGetSystemMetrics",
    "NtUserSystemParametersInfo",
    "NtUserGetDC",
    "NtUserReleaseDC",
    "NtGdiCreateCompatibleDC",
    "NtGdiDeleteObjectApp",
    "NtGdiGetDCObject",
    "NtGdiGetDeviceCaps",
    "NtGdiExtGetObjectW",
    "NtUserQueryInputContext",
    "NtUserGetProcessDpiAwarenessContext",
    "NtGdiPatBlt",
    "NtUserRegisterClassExWOW",
    "NtUserGetClassInfoEx",
    "NtUserGetSystemDpiForProcess",
    "NtUserPostMessage",
    "NtUserPostThreadMessage",
    "NtUserPostQuitMessage",
    "NtUserDispatchMessage",
    "NtUserMessageCall",
    "NtUserTranslateMessage",
    "NtUserBeginPaint",
    "NtUserEndPaint",
    "NtUserGetWindowDC",
    "NtUserQueryWindow",
    "NtUserWindowFromDC",
    "NtGdiRectangle",
    "NtGdiBitBlt",
    "NtGdiExtTextOutW",
    "NtGdiCreateSolidBrush",
    "NtGdiSelectObject",
    "NtGdiFillRgn",
    # Phase W2: multi-HWND, controls, GDI objects, clipping, bitmaps, text, caret, clipboard, menus
    "NtUserSetParent", "NtUserGetAncestor", "NtUserMoveWindow", "NtUserSetWindowPos",
    "NtUserSetFocus", "NtUserSetActiveWindow", "NtUserGetForegroundWindow", "NtUserSetCapture",
    "NtUserInvalidateRect", "NtUserValidateRect", "NtUserRedrawWindow",
    "NtUserSetTimer", "NtUserKillTimer", "NtUserSetWindowLong", "NtUserSetWindowLongPtr",
    "NtUserCreateCaret", "NtUserShowCaret", "NtUserHideCaret",
    "NtUserOpenClipboard", "NtUserCloseClipboard", "NtUserEmptyClipboard",
    "NtUserSetClipboardData", "NtUserGetClipboardData", "NtUserIsClipboardFormatAvailable",
    "NtUserDestroyMenu", "NtUserSetMenu", "NtUserTrackPopupMenuEx",
    "NtUserChildWindowFromPointEx", "NtUserWindowFromPoint",
    "NtUserSetCursorPos", "NtUserSetCursor",
    "NtUserGetKeyState", "NtUserGetAsyncKeyState", "NtUserGetKeyboardState",
    "NtUserGetQueueStatus", "NtUserMsgWaitForMultipleObjectsEx",
    "NtUserInitializeClientPfnArrays",
    "NtUserGetProp", "NtUserSetProp", "NtUserRemoveProp",
    "NtGdiCreateCompatibleBitmap", "NtGdiCreateBitmap", "NtGdiCreateDIBSection",
    "NtGdiStretchBlt", "NtGdiStretchDIBitsInternal", "NtGdiCreatePen",
    "NtGdiGetTextMetricsW", "NtGdiGetTextExtentExW",
    "NtGdiMoveTo", "NtGdiLineTo", "NtGdiIntersectClipRect", "NtGdiExtSelectClipRgn", "NtGdiGetAppClipBox",
    "NtGdiSelectBitmap", "NtGdiCreateRectRgn", "NtGdiSetRectRgn", "NtGdiCombineRgn",
    "NtGdiFrameRgn", "NtGdiEqualRgn", "NtGdiGetPixel", "NtGdiSetPixel",
    "NtGdiInvertRgn", "NtGdiExcludeClipRect",
]


def main():
    repo = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
    src_dir = os.path.join(repo, "win32u_pe")
    out_dir = os.path.join(repo, "target", "stage3a")
    sys32 = os.path.join(out_dir, "system32")
    os.makedirs(sys32, exist_ok=True)

    audit_paths = [
        os.path.join(repo, "target", "wine_audit_3c", "win32u_3c.txt"),
        os.path.join(repo, "target", "wine_audit_3d", "win32u_3d.txt"),
    ]
    extra_stubs = []
    seen = set(REAL_EXPORTS)
    for audit_path in audit_paths:
        if os.path.isfile(audit_path):
            for line in open(audit_path, encoding="utf-8"):
                sym = line.strip()
                if not sym or sym in seen:
                    continue
                if not re.match(r"^[A-Za-z_][A-Za-z0-9_]*$", sym):
                    continue
                seen.add(sym)
                extra_stubs.append(sym)

    stubs_c = os.path.join(out_dir, "win32u_stubs.c")
    with open(stubs_c, "w", encoding="utf-8") as f:
        f.write("/* Auto-generated honest STATUS_NOT_IMPLEMENTED stubs for Wine 10.0 win32u imports. */\n")
        f.write("typedef int NTSTATUS;\n")
        f.write("#define STATUS_NOT_IMPLEMENTED ((NTSTATUS)0xC0000002)\n")
        f.write("extern void ntdll_log_missing(const char *imp, const char *dll, const char *sym);\n")
        for sym in extra_stubs:
            f.write(
                f"NTSTATUS {sym}(void) {{ "
                f"static int logged = 0; "
                f"if (!logged) {{ logged = 1; ntdll_log_missing(\"wine\", \"win32u.dll\", \"{sym}\"); }} "
                f"return STATUS_NOT_IMPLEMENTED; }}\n"
            )

    def_path = os.path.join(out_dir, "win32u.def")
    all_exports = REAL_EXPORTS + extra_stubs
    with open(def_path, "w", encoding="utf-8") as f:
        f.write("LIBRARY win32u.dll\nEXPORTS\n")
        for sym in all_exports:
            f.write(f"    {sym}\n")

    win32u_dll = os.path.join(sys32, "win32u.dll")
    libntdll = os.path.join(out_dir, "libntdll.a")
    cflags = ["-shared", "-nostdlib", "-nostartfiles", "-ffreestanding",
              "-fno-stack-protector", "-mno-red-zone", "-O2", "-Wl,--subsystem,windows",
              "-Wl,-e,DllMain"]
    print(f"Building win32u.dll ({len(REAL_EXPORTS)} real + {len(extra_stubs)} traced stubs = {len(all_exports)} exports)...")
    subprocess.check_call([
        CC, *cflags,
        os.path.join(src_dir, "win32u.c"),
        stubs_c,
        def_path,
        libntdll,
        "-o", win32u_dll,
    ])
    print(f"  wrote {win32u_dll} ({os.path.getsize(win32u_dll)} bytes)")

    # Build unmodified Stage 3C Win32 GUI test executable (links ONLY real user32/gdi32/kernel32/ucrtbase).
    gui_c = os.path.join(src_dir, "stage3c_gui_test.c")
    gui_exe = os.path.join(out_dir, "stage3c_gui_test.exe")
    if os.path.isfile(gui_c):
        subprocess.check_call([CC, "-O2", gui_c, "-luser32", "-lgdi32", "-lkernel32", "-o", gui_exe])
        print(f"  wrote {gui_exe} ({os.path.getsize(gui_exe)} bytes)")


if __name__ == "__main__":
    main()
