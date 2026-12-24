#!/usr/bin/env python3
"""Idempotent shallow + sparse fetcher for clean open-source NT/Win32 references.

Populates git-ignored `.ref/` with ultra-lean checkouts (no full histories):
  - .ref/phnt        (winsiderss/phnt, MIT)
  - .ref/wine-10.0   (wine-mirror/wine tag wine-10.0, LGPL-2.1-or-later)
  - .ref/reactos     (reactos/reactos, GPL-2.0-or-later / LGPL-2.1)
  - .ref/ms-terminal (microsoft/terminal, MIT)

Usage:
  py -3 tools/fetch_refs.py
"""
import os
import subprocess
import sys

REPO_ROOT = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
REF_ROOT = os.path.join(REPO_ROOT, ".ref")

REFS = [
    {
        "name": "phnt",
        "url": "https://github.com/winsiderss/phnt.git",
        "branch": None,
        "sparse": None,
    },
    {
        "name": "wine-10.0",
        "url": "https://github.com/wine-mirror/wine.git",
        "branch": "wine-10.0",
        "sparse": [
            "include",
            "dlls/ntdll",
            "dlls/win32u",
            "dlls/kernelbase",
            "dlls/kernel32",
            "dlls/user32",
            "dlls/gdi32",
            "dlls/ws2_32",
        ],
    },
    {
        "name": "reactos",
        "url": "https://github.com/reactos/reactos.git",
        "branch": None,
        "sparse": [
            "ntoskrnl/mm",
            "ntoskrnl/ob",
            "ntoskrnl/ps",
            "ntoskrnl/config",
            "ntoskrnl/io",
            "win32ss/user/ntuser",
            "win32ss/gdi/ntgdi",
            "drivers/network/afd",
        ],
    },
    {
        "name": "ms-terminal",
        "url": "https://github.com/microsoft/terminal.git",
        "branch": None,
        "sparse": [
            "src/host",
        ],
    },
]


def run(cmd, cwd=None):
    print("  >", " ".join(cmd), flush=True)
    subprocess.check_call(cmd, cwd=cwd)


def dir_size_mb(path):
    total = 0
    for root, dirs, files in os.walk(path):
        for fn in files:
            p = os.path.join(root, fn)
            try:
                total += os.path.getsize(p)
            except OSError:
                pass
    return total / (1024.0 * 1024.0)


def fetch_one(spec):
    dest = os.path.join(REF_ROOT, spec["name"])
    if os.path.isdir(os.path.join(dest, ".git")):
        print(f"[{spec['name']}] already present ({dir_size_mb(dest):.1f} MiB)")
        if spec["sparse"]:
            run(["git", "sparse-checkout", "set", *spec["sparse"]], cwd=dest)
        return
    print(f"[{spec['name']}] cloning {spec['url']}...", flush=True)
    cmd = ["git", "clone", "--depth", "1"]
    if spec["branch"]:
        cmd += ["--branch", spec["branch"]]
    if spec["sparse"]:
        cmd += ["--filter=blob:none", "--sparse"]
    cmd += [spec["url"], dest]
    run(cmd)
    if spec["sparse"]:
        run(["git", "sparse-checkout", "set", *spec["sparse"]], cwd=dest)
    print(f"[{spec['name']}] ready ({dir_size_mb(dest):.1f} MiB)", flush=True)


def main():
    os.makedirs(REF_ROOT, exist_ok=True)
    for spec in REFS:
        fetch_one(spec)
    total = 0.0
    print("\nSummary of new reference checkouts:")
    for spec in REFS:
        dest = os.path.join(REF_ROOT, spec["name"])
        sz = dir_size_mb(dest) if os.path.isdir(dest) else 0.0
        total += sz
        print(f"  .ref/{spec['name']:<12} {sz:6.1f} MiB")
    print(f"  TOTAL (4 refs):   {total:6.1f} MiB")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
