#!/usr/bin/env python3
"""Download official unmodified third-party Windows x64 binaries into
git-ignored `.ref/third_party_bins/` for staging into `target/blk-test.img`.

Downloaded binaries are NOT committed to git (`.ref/` is git-ignored).
Run this script before building `blk-test.img` if you want to test
third-party `.exe` execution under WHPX.

Usage: py -3 tools\fetch_third_party_bins.py

Downloads:
  1. sqlite3.exe — official Windows x64 SQLite CLI (sqlite.org)
  2. 7za.exe     — official standalone 7-Zip x64 console binary (7-zip.org)
"""

import os
import sys
import urllib.request

REPO_ROOT = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
OUT_DIR = os.path.join(REPO_ROOT, ".ref", "third_party_bins")

# Official direct download URLs (verified at time of writing).
# sqlite.org x64 CLI (ZIP) — extract sqlite3.exe.
SQLITE_ZIP_URL = (
    "https://www.sqlite.org/2024/sqlite-dll-win64-x64-3460100.zip"
)
# 7-Zip x64 standalone (7za.exe).
SEVEN_ZIP_URL = "https://www.7-zip.org/a/7za2409.exe"


def http_get(url: str) -> bytes:
    """Download `url` and return the raw bytes."""
    req = urllib.request.Request(url, headers={"User-Agent": "Rust-os/1.0"})
    with urllib.request.urlopen(req, timeout=60) as resp:
        return resp.read()


def main() -> int:
    os.makedirs(OUT_DIR, exist_ok=True)

    # --- sqlite3.exe ---
    zip_path = os.path.join(OUT_DIR, "sqlite-dll-win64-x64-3460100.zip")
    if not os.path.exists(zip_path):
        print(f"Downloading SQLite CLI from sqlite.org ...", flush=True)
        try:
            data = http_get(SQLITE_ZIP_URL)
            with open(zip_path, "wb") as f:
                f.write(data)
            print(f"  wrote {zip_path} ({len(data)} bytes)", flush=True)
        except Exception as e:
            print(f"  FAILED: {e}", flush=True)
            return 1

    # Extract sqlite3.exe from the ZIP.
    import zipfile
    sqlite_exe_path = os.path.join(OUT_DIR, "sqlite3.exe")
    if not os.path.exists(sqlite_exe_path):
        try:
            with zipfile.ZipFile(zip_path) as z:
                # Find sqlite3.exe in the ZIP.
                for name in z.namelist():
                    if name.lower().endswith("sqlite3.exe"):
                        z.extract(name, OUT_DIR)
                        extracted = os.path.join(OUT_DIR, name)
                        os.rename(extracted, sqlite_exe_path)
                        break
                else:
                    print("  FAILED: sqlite3.exe not found in ZIP", flush=True)
                    return 1
            print(f"  extracted sqlite3.exe ({os.path.getsize(sqlite_exe_path)} bytes)", flush=True)
        except Exception as e:
            print(f"  FAILED: {e}", flush=True)
            return 1

    # --- 7za.exe ---
    seven_zip_path = os.path.join(OUT_DIR, "7za.exe")
    if not os.path.exists(seven_zip_path):
        print(f"Downloading 7za.exe from 7-zip.org ...", flush=True)
        try:
            data = http_get(SEVEN_ZIP_URL)
            with open(seven_zip_path, "wb") as f:
                f.write(data)
            print(f"  wrote {seven_zip_path} ({len(data)} bytes)", flush=True)
        except Exception as e:
            print(f"  FAILED: {e}", flush=True)
            return 1

    print("\nThird-party binaries ready in .ref/third_party_bins/:", flush=True)
    for f in sorted(os.listdir(OUT_DIR)):
        p = os.path.join(OUT_DIR, f)
        print(f"  {f} ({os.path.getsize(p)} bytes)", flush=True)
    print("\nStage them into blk-test.img with tools/make_blk.py (adds to C:\\TOOLS\\)", flush=True)
    print("Then run under WHPX with 0 shims.", flush=True)
    return 0


if __name__ == "__main__":
    sys.exit(main())
