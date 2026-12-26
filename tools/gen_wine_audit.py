#!/usr/bin/env python3
"""Regenerate target/wine_audit*/ import-union files from the staged
Wine 10.0 DLLs in .ref/wine_dlls/system32/ (+ exes/).

ntdll_pe/build.py and win32u_pe/build.py read these union files to
generate traced STATUS_NOT_IMPLEMENTED stubs for every Wine import of
ntdll.dll/win32u.dll, so all IAT slots resolve at load time (544+
exports for ntdll.dll). The files under target/ are git-ignored build
artifacts; run this once after staging Wine DLLs (or whenever the
staged set changes) before building ntdll_pe/win32u_pe.

Usage: py -3 tools/gen_wine_audit.py
"""
import os
import sys

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
from audit_pe_imports import parse  # noqa: E402

REPO = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
SYS32 = os.path.join(REPO, ".ref", "wine_dlls", "system32")
EXES = os.path.join(REPO, ".ref", "wine_dlls", "exes")


def scan(paths):
    ntdll_syms, win32u_syms = set(), set()
    for path in paths:
        try:
            info = parse(path)
        except Exception:
            continue
        for dll, syms in info["imports"].items():
            low = dll.lower()
            if low == "ntdll.dll":
                ntdll_syms.update(syms)
            elif low == "win32u.dll":
                win32u_syms.update(syms)
    return sorted(ntdll_syms), sorted(win32u_syms)


def wine_paths(names):
    out = []
    for n in names:
        p = os.path.join(SYS32, n)
        if os.path.isfile(p):
            out.append(p)
    return out


def write_union(rel, syms):
    path = os.path.join(REPO, rel)
    os.makedirs(os.path.dirname(path), exist_ok=True)
    with open(path, "w", encoding="utf-8") as f:
        for s in syms:
            f.write(s + "\n")
    print(f"wrote {rel}: {len(syms)} symbols")


def main():
    # Stage 3B core stack: kernel32/kernelbase/ucrtbase/msvcrt chain.
    b_paths = wine_paths(["kernel32.dll", "kernelbase.dll", "ucrtbase.dll", "msvcrt.dll"])
    b_ntdll, _ = scan(b_paths)
    # Stage 3C GUI/registry stack.
    c_paths = wine_paths(["gdi32.dll", "user32.dll", "advapi32.dll", "sechost.dll",
                          "bcrypt.dll", "bcryptprimitives.dll", "comctl32.dll", "imm32.dll"])
    c_ntdll, c_win32u = scan(c_paths)
    # Stage 3D: every other staged Wine DLL + exes (full union).
    all_paths = []
    for fn in sorted(os.listdir(SYS32)):
        if fn.lower().endswith((".dll", ".drv", ".exe")):
            all_paths.append(os.path.join(SYS32, fn))
    if os.path.isdir(EXES):
        for fn in sorted(os.listdir(EXES)):
            if fn.lower().endswith(".exe"):
                all_paths.append(os.path.join(EXES, fn))
    d_ntdll, d_win32u = scan(all_paths)

    write_union("target/wine_audit/ntdll_union.txt", b_ntdll)
    write_union("target/wine_audit_3c/ntdll_3c.txt", c_ntdll)
    write_union("target/wine_audit_3c/win32u_3c.txt", c_win32u)
    write_union("target/wine_audit_3d/ntdll_3d.txt", d_ntdll)
    write_union("target/wine_audit_3d/win32u_3d.txt", d_win32u)
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
