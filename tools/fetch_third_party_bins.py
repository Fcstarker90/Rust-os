#!/usr/bin/env python3
"""Download official unmodified third-party Windows x64 binaries into
git-ignored `.ref/third_party_bins/` for staging into `target/blk-test.img`.

Downloaded binaries are NOT committed to git (`.ref/` is git-ignored).
Run this script before building `blk-test.img` if you want to test
third-party `.exe` execution under WHPX.

Usage: py -3 tools\fetch_third_party_bins.py

Downloads (URLs scraped live from the official download pages, so this
script keeps working across upstream releases without hardcoded URLs):
  1. sqlite3.exe — official Windows x64 SQLite CLI (sqlite.org)
  2. 7za.exe     — official standalone 7-Zip x64 console binary (7-zip.org)
"""

import os
import re
import sys
import urllib.request
import zipfile

REPO_ROOT = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
OUT_DIR = os.path.join(REPO_ROOT, ".ref", "third_party_bins")

SQLITE_DOWNLOAD_HTML = "https://www.sqlite.org/download.html"
SEVEN_ZIP_DOWNLOAD_HTML = "https://www.7-zip.org/download.html"


def http_get(url: str) -> bytes:
    """Download `url` and return the raw bytes."""
    req = urllib.request.Request(url, headers={"User-Agent": "Rust-os/1.0"})
    with urllib.request.urlopen(req, timeout=60) as resp:
        return resp.read()


def scrape_sqlite_zip_url() -> str:
    """Regex-scrape sqlite.org's download page for the win64 x64 CLI ZIP.

    Page links look like `2024/sqlite-tools-win-x64-3460100.zip`.
    """
    html = http_get(SQLITE_DOWNLOAD_HTML).decode("utf-8", "replace")
    m = re.search(r'href="(\d{4}/sqlite-tools-win-x64-\d+\.zip)"', html)
    if not m:
        m = re.search(r'href="(\d{4}/sqlite-dll-win64-x64-\d+\.zip)"', html)
    if not m:
        raise RuntimeError("could not find sqlite win64 x64 ZIP on download page")
    return f"https://www.sqlite.org/{m.group(1)}"


def scrape_7za_url() -> str:
    """Regex-scrape 7-zip.org's download page for the standalone 7za EXE.

    Page links look like `a/7zr.exe` (self-extracting, contains 7za.exe)
    or `a/7zaXXXX.exe`. Prefer a direct `a/7za*.exe` link; fall back to
    extracting 7za.exe from the `a/7z*-extra.7z` archive.
    """
    html = http_get(SEVEN_ZIP_DOWNLOAD_HTML).decode("utf-8", "replace")
    m = re.search(r'href="(a/7za\d+\.exe)"', html)
    if m:
        return ("exe", f"https://www.7-zip.org/{m.group(1)}")
    m = re.search(r'href="(a/7zr\.exe)"', html)
    if m:
        return ("sfx", f"https://www.7-zip.org/{m.group(1)}")
    m = re.search(r'href="(a/7z\d+-extra\.7z)"', html)
    if m:
        return ("7z", f"https://www.7-zip.org/{m.group(1)}")
    raise RuntimeError("could not find 7za download on 7-zip.org download page")


def main() -> int:
    os.makedirs(OUT_DIR, exist_ok=True)

    # --- sqlite3.exe ---
    sqlite_exe_path = os.path.join(OUT_DIR, "sqlite3.exe")
    if not os.path.exists(sqlite_exe_path):
        try:
            zip_url = scrape_sqlite_zip_url()
            zip_name = zip_url.rsplit("/", 1)[-1]
            zip_path = os.path.join(OUT_DIR, zip_name)
            print(f"Downloading SQLite CLI from {zip_url} ...", flush=True)
            data = http_get(zip_url)
            with open(zip_path, "wb") as f:
                f.write(data)
            print(f"  wrote {zip_path} ({len(data)} bytes)", flush=True)
            with zipfile.ZipFile(zip_path) as z:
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
        try:
            kind, url = scrape_7za_url()
            print(f"Downloading 7za from {url} ({kind}) ...", flush=True)
            data = http_get(url)
            dest = os.path.join(OUT_DIR, url.rsplit("/", 1)[-1])
            with open(dest, "wb") as f:
                f.write(data)
            print(f"  wrote {dest} ({len(data)} bytes)", flush=True)
            if kind == "exe":
                os.rename(dest, seven_zip_path)
            else:
                print("  NOTE: download is an SFX/7z archive; extract 7za.exe "
                      "from it into .ref/third_party_bins/7za.exe manually.",
                      flush=True)
                return 1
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
