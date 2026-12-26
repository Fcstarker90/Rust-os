#!/usr/bin/env python3
"""Download & stage genuine LGPL-2.1 Wine x86_64 PE32+ DLLs into .ref/wine_dlls/.

Source: Kron4ek/Wine-Builds release 10.0 (wine-10.0-amd64.tar.xz).
License: LGPL-2.1-or-later (see THIRD_PARTY_NOTICES.md).
Binaries are kept in git-ignored .ref/wine_dlls/ and staged into
C:\\Windows\\System32\\ on blk-test.img by tools/make_blk.py.
"""
import os
import shutil
import subprocess
import sys
import tarfile

WINE_VERSION = "10.0"
WINE_URL = f"https://github.com/Kron4ek/Wine-Builds/releases/download/{WINE_VERSION}/wine-{WINE_VERSION}-amd64.tar.xz"
ARCHIVE_NAME = f"wine-{WINE_VERSION}-amd64.tar.xz"

CORE_DLLS = [
    "ucrtbase.dll",
    "msvcrt.dll",
    "kernelbase.dll",
    "kernel32.dll",
    "sechost.dll",
    "advapi32.dll",
    "bcrypt.dll",
    "bcryptprimitives.dll",
    "crypt32.dll",
    "rpcrt4.dll",
    "combase.dll",
    "comctl32.dll",
    "ole32.dll",
    "oleaut32.dll",
    "user32.dll",
    "gdi32.dll",
    "win32u.dll",
    "ws2_32.dll",
    "shell32.dll",
    "shlwapi.dll",
    "shcore.dll",
    "version.dll",
    "psapi.dll",
    "iphlpapi.dll",
    "uxtheme.dll",
    "dwmapi.dll",
    "userenv.dll",
    "imm32.dll",
    "winmm.dll",
    "msimg32.dll",
    "pdh.dll",
    "dxgi.dll",
    # Phase W2 desktop/dialog/common-control DLLs
    "comdlg32.dll",
    "winspool.drv",
    "mpr.dll",
    "propsys.dll",
    "netapi32.dll",
    "setupapi.dll",
    "wlanapi.dll",
    "wininet.dll",
    "winhttp.dll",
    "wintrust.dll",
    "powrprof.dll",
    "wtsapi32.dll",
    "secur32.dll",
    # Phase W3: WinSock/DNS + final 12 DLLs needed by rustyfiles.exe
    "dnsapi.dll",
    "mswsock.dll",
    "nsi.dll",
    "cfgmgr32.dll",
    "d3d11.dll",
    "d3dcompiler_47.dll",
    "dcomp.dll",
    "dxva2.dll",
    "gdiplus.dll",
    "mf.dll",
    "mfplat.dll",
    "mfreadwrite.dll",
    "oleacc.dll",
    "rstrtmgr.dll",
    "uiautomationcore.dll",
    # Commit #2: ole32.dll (7za.exe chain) imports coml2.dll;
    # winspool.drv (NOTEPAD.EXE) imports compstui.dll.
    "coml2.dll",
    "compstui.dll",
]


CORE_NLS = [
    "locale.nls",
    "l_intl.nls",
    "c_1252.nls",
    "c_437.nls",
    "c_20127.nls",
    "normnfc.nls",
    "normnfd.nls",
    "sortdefault.nls",
]


def main():
    repo = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
    out_dir = os.path.join(repo, ".ref", "wine_dlls")
    os.makedirs(out_dir, exist_ok=True)
    archive_path = os.path.join(out_dir, ARCHIVE_NAME)

    if not os.path.isfile(archive_path) or os.path.getsize(archive_path) < 10_000_000:
        print(f"Downloading {WINE_URL} ...")
        subprocess.check_call([
            "curl.exe", "-L", "--fail", "--progress-bar",
            "-o", archive_path, WINE_URL,
        ])
    else:
        print(f"Using cached {archive_path} ({os.path.getsize(archive_path)} bytes)")

    sys32_dir = os.path.join(out_dir, "system32")
    os.makedirs(sys32_dir, exist_ok=True)

    wanted = {name.lower(): name for name in CORE_DLLS}
    extracted = []
    # Use tar.exe (fast native xz support on Windows) to extract only x86_64-windows/*.dll
    stage_tmp = os.path.join(out_dir, "_extract")
    os.makedirs(stage_tmp, exist_ok=True)
    prefix = f"wine-{WINE_VERSION}-amd64/lib/wine/x86_64-windows"
    targets = [f"{prefix}/{name}" for name in CORE_DLLS]
    print(f"Extracting {len(targets)} PE32+ DLLs from {ARCHIVE_NAME} ...")
    subprocess.run(
        ["tar.exe", "-xf", archive_path, "-C", stage_tmp] + targets,
        check=False,
    )
    src_dir = os.path.join(stage_tmp, "wine-" + WINE_VERSION + "-amd64", "lib", "wine", "x86_64-windows")
    if os.path.isdir(src_dir):
        for fn in sorted(os.listdir(src_dir)):
            low = fn.lower()
            if low in wanted:
                src = os.path.join(src_dir, fn)
                dst = os.path.join(sys32_dir, wanted[low])
                shutil.copy2(src, dst)
                extracted.append((wanted[low], os.path.getsize(dst)))
    shutil.rmtree(stage_tmp, ignore_errors=True)

    print(f"Staged {len(extracted)} Wine {WINE_VERSION} x86_64 PE32+ DLLs into {sys32_dir}:")
    for name, sz in extracted:
        print(f"  {name:24s} {sz:10d} bytes")

    # Also extract genuine Wine 10.0 NLS tables into .ref/wine_dlls/nls/
    nls_dir = os.path.join(out_dir, "nls")
    os.makedirs(nls_dir, exist_ok=True)
    nls_targets = [f"wine-{WINE_VERSION}-amd64/share/wine/nls/{n}" for n in CORE_NLS]
    subprocess.run(
        ["tar.exe", "-xf", archive_path, "-C", nls_dir, "--strip-components=4"] + nls_targets,
        check=False,
    )
    print(f"Staged {len(CORE_NLS)} Wine {WINE_VERSION} NLS files into {nls_dir}:")
    for n in CORE_NLS:
        p = os.path.join(nls_dir, n)
        if os.path.isfile(p):
            print(f"  {n:24s} {os.path.getsize(p):10d} bytes")


if __name__ == "__main__":
    main()
