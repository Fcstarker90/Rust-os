#!/usr/bin/env python3
"""Build WINETEST.EXE - Wine 10.0 API conformance test binary.
Compiles target/stage3a/winetest.c (written separately) into winetest.exe.
"""
import os
import subprocess

CC = "x86_64-w64-mingw32-gcc"

def main():
    repo = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
    out_dir = os.path.join(repo, "target", "stage3a")
    os.makedirs(out_dir, exist_ok=True)
    c_path = os.path.join(out_dir, "winetest.c")
    exe_path = os.path.join(out_dir, "winetest.exe")
    if not os.path.exists(c_path):
        print(f"ERROR: {c_path} not found; write winetest.c first")
        return 1
    subprocess.check_call([CC, "-O2", c_path, "-lkernel32", "-luser32", "-ladvapi32", "-o", exe_path])
    print(f"wrote {exe_path} ({os.path.getsize(exe_path)} bytes)")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
