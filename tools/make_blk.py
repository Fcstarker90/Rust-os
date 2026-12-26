#!/usr/bin/env python3
"""Generate target/blk-test.img: 16 MiB FAT32 (superfloppy) volume
mirroring fs::format_fat32 layout exactly (spc=1, reserved=32,
2 FATs, root cluster 2), with HELLO.TXT seeded at cluster 3.

Usage: py -3 tools\\make_blk.py [path] [--gta3 DIR | --no-gta3]
  (default target/blk-test.img)
Boot harness (boot_test.py) regenerates it when missing.

GTA III staging (default ON when <repo>/Grand-Theft-Auto-III/gta3.exe
exists): copies gta3.exe (2.4 MiB) to C:\\GTA3.EXE, models/gta3.img
(170 MiB) to C:\\GTA3.IMG and models/gta3.dir to C:\\GTA3.DIR (the
kernel file service is basename-flat: directory components are
stripped, so models\\ prefixes resolve to the root copies), plus the
small root configs gta3.ini/keys.dat when present — so the Desktop
GTA III launcher stat finds them, Explorer lists them, and the compat
launcher's CreateFile("models\\gta3.img") succeeds. The volume
auto-bumps to 256 MiB at SPC=8 (OVMF's FAT driver crashes on SPC=1
volumes >= 128 MiB on this QEMU/OVMF — verified). The remaining
771 MiB game tree (audio/text/txd data) is not staged. Pass
--no-gta3 for the plain 16 MiB HELLO.TXT + BLOOM1.BMP image,
--no-gta3-img to skip the 170 MiB image, --size-mib N / --spc N to
override volume geometry. Boot-time GTA3 auto-launch additionally
requires --gta3-go (stages the GTA3GO.TXT gate marker).
"""
import os
import struct
import subprocess
import sys

SECTOR = 512
TOTAL_SECTORS = 32768  # 16 MiB
SPC = 1
RESERVED = 32
NFATS = 2
HELLO = b"hello from virtio-blk FAT32\n"
# DOS datetime for seeded entries: 2026-12-14 09:41:12.
DOS_DATE = ((2026 - 1980) << 9) | (12 << 5) | 14
DOS_TIME = (9 << 11) | (41 << 5) | 6


def make_bmp(w=160, h=100):
    """24bpp bottom-up BMP: smooth red/green diagonal gradient."""
    data = bytearray()
    for y in range(h):
        for x in range(w):
            r = (x * 255) // w
            g = (y * 255) // h
            b = 255 - (x * 255) // w
            data += bytes([b, g, r])
    hdr = bytearray()
    hdr += b"BM" + struct.pack("<IHHI", 54 + len(data), 0, 0, 54)
    hdr += struct.pack("<IiiHHIIiiII", 40, w, h, 1, 24, 0, len(data), 2835, 2835, 0, 0)
    return bytes(hdr) + bytes(data)


BLOOM_BMP = make_bmp()


def fat_size(total):
    fs = 1
    while True:
        data = total - (RESERVED + NFATS * fs)
        need = -(-((data + 2) * 4) // SECTOR)
        if need == fs:
            return fs
        fs = need


def name83(stem, ext):
    """8.3 directory-entry name field (11 bytes, space-padded)."""
    return (stem.upper().ljust(8) + ext.upper().ljust(3)).encode("ascii")


def dir_entry(name11, first_cluster, size, attr=0x20):
    e = bytearray(32)
    e[0:11] = name11
    e[11] = attr  # archive (0x20) or directory (0x10)
    struct.pack_into("<H", e, 20, (first_cluster >> 16) & 0xFFFF)
    struct.pack_into("<H", e, 26, first_cluster & 0xFFFF)
    struct.pack_into("<I", e, 28, size)
    struct.pack_into("<H", e, 14, DOS_TIME)
    struct.pack_into("<H", e, 16, DOS_DATE)
    struct.pack_into("<H", e, 22, DOS_TIME)
    struct.pack_into("<H", e, 24, DOS_DATE)
    return e


def _83_split(component):
    """(STEM, EXT) uppercased if the component fits 8.3, else None."""
    if "." in component:
        stem, ext = component.rsplit(".", 1)
        if "." in stem:
            return None
    else:
        stem, ext = component, ""
    if not (1 <= len(stem) <= 8) or len(ext) > 3:
        return None
    allowed = set("ABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789_-$~")
    if any(c not in allowed for c in (stem + ext).upper()):
        return None
    return (stem.upper(), ext.upper())


def build_tree(gta3_dir):
    """Mirror the game folder as nested (name83, is_dir, host, kids)
    tuples. Components that cannot be represented in 8.3 (long names
    like "GTA3 Ultimate Trainer v3.exe") are skipped with their
    subtree. Returns (children, skipped_count, total_bytes)."""
    skipped = [0]
    total = [0]

    def walk(host_dir):
        children = []
        for entry in sorted(os.listdir(host_dir)):
            host = os.path.join(host_dir, entry)
            parsed = _83_split(entry)
            if parsed is None:
                skipped[0] += 1
                continue
            nm = name83(parsed[0], parsed[1])
            if os.path.isdir(host):
                children.append((nm, True, host, walk(host)))
            elif os.path.isfile(host):
                total[0] += os.path.getsize(host)
                children.append((nm, False, host, None))
        return children

    return walk(gta3_dir), skipped[0], total[0]


def tree_clusters(children, spc):
    """Data clusters needed for a children list (dirs incl. dot entries)."""
    total = 0
    for _nm, is_dir, host, kids in children:
        if is_dir:
            total += -(-((2 + len(kids)) * 32) // (spc * SECTOR))
            total += tree_clusters(kids, spc)
        else:
            total += -(-os.path.getsize(host) // (spc * SECTOR))
    return total


def _priority(rel):
    """Staging priority for a game-relative path (lower = earlier)."""
    parts = [c.lower() for c in rel]
    if parts == ["gta3.exe"]:
        return 0
    if parts in (["models", "gta3.img"], ["models", "gta3.dir"]):
        return 1
    if len(parts) == 1 and parts[0] in ("gta3.ini", "keys.dat"):
        return 2
    if parts[0] == "data":
        return 3
    if parts[0] == "text":
        return 4
    if parts[0] == "models":
        return 5
    return 6


def _flatten(children, prefix=()):
    """[(rel_tuple, host, size)] for every file in a built tree."""
    out = []
    for nm, is_dir, host, kids in children:
        stem = nm[0:8].decode("ascii").strip()
        ext = nm[8:11].decode("ascii").strip()
        disp = stem + ("." + ext if ext else "")
        rel = prefix + (disp,)
        if is_dir:
            out += _flatten(kids, rel)
        else:
            out.append((rel, host, os.path.getsize(host)))
    return out


def select_tree(gta3_dir, spc, budget_clusters):
    """Build the game tree pruned to `budget_clusters` data clusters:
    priority order (EXE, IMG, configs, data, text, models, rest by
    size). Returns (game_children, skipped_by_size, total_bytes)."""
    full, _skipped83, _tb = build_tree(gta3_dir)
    files = _flatten(full)
    files.sort(key=lambda t: (_priority(t[0]), t[2]))
    included = []
    skipped_size = 0
    total_bytes = 0
    for rel, host, size in files:
        trial = included + [(rel, host, size)]
        # wrapped DESKTOP/GTA3 overhead: 2 dir clusters approx via tree
        wrapped = {"DESKTOP": {"GTA3": {}}}
        for r, h, _s in trial:
            node = wrapped["DESKTOP"]["GTA3"]
            for c in r[:-1]:
                node = node.setdefault(c, {})
            node[r[-1]] = h
        def to_children(d):
            out = []
            for nm, v in d.items():
                if isinstance(v, dict):
                    out.append((name83(nm.split(".")[0], nm.split(".")[1] if "." in nm else ""),
                                True, gta3_dir, to_children(v)))
                else:
                    stem, _, ext = nm.partition(".")
                    out.append((name83(stem, ext), False, v, None))
            return out
        need = tree_clusters(to_children(wrapped["DESKTOP"]), spc)
        if need <= budget_clusters:
            included = trial
            total_bytes += size
        else:
            skipped_size += 1
    wrapped = {}
    for rel, host, _s in included:
        node = wrapped
        for c in rel[:-1]:
            node = node.setdefault(c, {})
        node[rel[-1]] = host
    def to_children(d):
        out = []
        for nm, v in d.items():
            if isinstance(v, dict):
                stem, _, ext = nm.partition(".")
                out.append((name83(stem, ext), True, gta3_dir, to_children(v)))
            else:
                stem, _, ext = nm.partition(".")
                out.append((name83(stem, ext), False, v, None))
        return out
    return to_children(wrapped), skipped_size, total_bytes


def solve_total(needed_clusters, spc, min_mib):
    """Volume sectors holding `needed_clusters` data clusters."""
    total = max(min_mib * 2048, RESERVED + needed_clusters * spc + 8192)
    for _ in range(4):
        fs = fat_size(total)
        total = max(min_mib * 2048, RESERVED + 2 * fs + needed_clusters * spc)
    return -(-total // 2048) * 2048  # round up to whole MiB

def write_image(path, gta3_dir=None, go_marker=False, size_mib=None, spc=None):
    # --- staging plan (tree + geometry) before touching the image ---
    game_children = None
    _sel_skipped = 0
    # Account for M4 user-space PE32+ apps staged at C: root + 2 MiB free slack.
    repo_root_sz = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
    m4_paths = [
        os.path.join(repo_root_sz, "apps", "hypertask", "target", "x86_64-pc-windows-gnu", "release", "hypertask_ntos.exe"),
        os.path.join(repo_root_sz, "apps", "hypersnip", "target", "x86_64-pc-windows-gnu", "release", "hypersnip_ntos.exe"),
        os.path.join(repo_root_sz, "apps", "user_busy_worker", "target", "x86_64-pc-windows-gnu", "release", "user_busy_worker.exe"),
        os.path.join(repo_root_sz, "apps", "taskmon", "target", "release", "taskmon.exe"),
    ]
    _bspc_est = spc if spc is not None else (8 if gta3_dir else 1)
    m4_clusters = sum(-(-os.path.getsize(p) // (_bspc_est * SECTOR)) for p in m4_paths if os.path.isfile(p)) + 256
    if gta3_dir:
        # Always prune by priority to the volume budget (default cap
        # 256 MiB — the largest volume this OVMF boots reliably).
        _bspc = spc if spc is not None else 8
        _btotal = (size_mib or 256) * 2048
        _bfs = fat_size(_btotal)
        _budget = _btotal - (RESERVED + NFATS * _bfs)
        _budget_clusters = _budget // _bspc - 16 - m4_clusters  # slack for dirs/root + M4 apps
        game_children, _sel_skipped, _tb = select_tree(gta3_dir, _bspc, _budget_clusters)
    if spc is None:
        spc = 8 if gta3_dir else 1
    bmp_clusters = -(-len(BLOOM_BMP) // (spc * SECTOR))
    # Slack for the Stage 3A/3B/3C + System32 entries staged below
    # (native ntdll/win32u + Wine 10.0 DLLs + stage test exes), which
    # the tree-based estimate does not count.
    needed = 2 + bmp_clusters + (1 if go_marker else 0) + m4_clusters + 16384
    if game_children is not None:
        wrapped = [(name83("DESKTOP", ""), True, gta3_dir,
                    [(name83("GTA3", ""), True, gta3_dir, game_children)])]
        needed += tree_clusters(wrapped, spc)
    if size_mib is None:
        total_sectors = solve_total(needed, spc, 256 if gta3_dir else 16)
    else:
        total_sectors = size_mib * 2048
    img = bytearray(total_sectors * SECTOR)
    fs = fat_size(total_sectors)
    data_clusters_avail = (total_sectors - (RESERVED + NFATS * fs)) // spc
    assert needed <= data_clusters_avail, (
        f"staged tree needs {needed} clusters, volume has {data_clusters_avail} "
        f"({total_sectors} sectors, spc={spc}) - raise --size-mib")

    root_cluster = 2
    # Boot sector (mirror format_fat32).
    boot = bytearray(SECTOR)
    boot[0:3] = b"\xeb\x58\x90"
    boot[3:11] = b"NTOS    "
    struct.pack_into("<H", boot, 11, SECTOR)
    boot[13] = spc
    struct.pack_into("<H", boot, 14, RESERVED)
    boot[16] = NFATS
    boot[21] = 0xF8
    struct.pack_into("<H", boot, 24, 63)
    struct.pack_into("<H", boot, 26, 255)
    struct.pack_into("<I", boot, 32, total_sectors)
    struct.pack_into("<I", boot, 36, fs)
    struct.pack_into("<I", boot, 44, root_cluster)
    struct.pack_into("<H", boot, 48, 1)   # FSInfo sector
    struct.pack_into("<H", boot, 50, 6)   # backup boot sector
    boot[66] = 0x29
    boot[82:90] = b"FAT32   "
    boot[510] = 0x55
    boot[511] = 0xAA
    img[0:SECTOR] = boot
    img[6 * SECTOR:7 * SECTOR] = boot
    # FSInfo (sector 1) + backup (sector 7).
    fsinfo = bytearray(SECTOR)
    struct.pack_into("<I", fsinfo, 0, 0x41615252)
    struct.pack_into("<I", fsinfo, 484, 0x61417272)
    struct.pack_into("<I", fsinfo, 488, 0xFFFFFFFF)
    struct.pack_into("<I", fsinfo, 492, 3)
    struct.pack_into("<I", fsinfo, 508, 0xAA550000)
    img[SECTOR:2 * SECTOR] = fsinfo
    img[7 * SECTOR:8 * SECTOR] = fsinfo
    # FATs: media entries + root EOC; cluster 3 (HELLO.TXT) EOC.
    def fat_put(cluster, value):
        for f in range(NFATS):
            base = (RESERVED + f * fs) * SECTOR
            struct.pack_into("<I", img, base + cluster * 4, value)
    fat_put(0, 0x0FFFFFF8)
    fat_put(1, 0x0FFFFFFF)
    fat_put(2, 0x0FFFFFFF)
    fat_put(3, 0x0FFFFFFF)
    # Data region: cluster2 (root dir) at reserved+2*fs, cluster3 next.
    data_start = RESERVED + NFATS * fs
    root_off = (data_start + (root_cluster - 2) * spc) * SECTOR
    file_off = (data_start + (3 - 2) * spc) * SECTOR
    # Root dir entry for HELLO.TXT (8.3).
    e = bytearray(32)
    e[0:11] = b"HELLO   TXT"
    e[11] = 0x20  # archive
    struct.pack_into("<H", e, 20, 0)   # cluster high
    struct.pack_into("<H", e, 26, 3)   # cluster low
    struct.pack_into("<I", e, 28, len(HELLO))
    struct.pack_into("<H", e, 14, DOS_TIME)  # creation time
    struct.pack_into("<H", e, 16, DOS_DATE)  # creation date
    struct.pack_into("<H", e, 22, DOS_TIME)  # write time
    struct.pack_into("<H", e, 24, DOS_DATE)  # write date
    img[root_off:root_off + 32] = e
    img[file_off:file_off + len(HELLO)] = HELLO
    # BLOOM1.BMP at clusters 4.. (Explorer BMP-preview sample).
    bmp_first = 4
    bmp_clusters = -(-len(BLOOM_BMP) // (spc * SECTOR))
    for i in range(bmp_clusters):
        c = bmp_first + i
        fat_put(c, c + 1 if i + 1 < bmp_clusters else 0x0FFFFFFF)
        off = (data_start + (c - 2) * spc) * SECTOR
        chunk = BLOOM_BMP[i * spc * SECTOR:(i + 1) * spc * SECTOR]
        img[off:off + len(chunk)] = chunk
    e2 = bytearray(32)
    e2[0:11] = b"BLOOM1  BMP"
    e2[11] = 0x20
    struct.pack_into("<H", e2, 20, 0)
    struct.pack_into("<H", e2, 26, bmp_first)
    struct.pack_into("<I", e2, 28, len(BLOOM_BMP))
    struct.pack_into("<H", e2, 14, DOS_TIME)
    struct.pack_into("<H", e2, 16, DOS_DATE)
    struct.pack_into("<H", e2, 22, DOS_TIME)
    struct.pack_into("<H", e2, 24, DOS_DATE)
    img[root_off + 32:root_off + 64] = e2
    # GTA III full-tree staging under DESKTOP\GTA3 (when detected).
    next_cluster = [bmp_first + bmp_clusters]
    dir_slot = 2

    def alloc_chain(ncl):
        first = next_cluster[0]
        for i in range(ncl):
            fat_put(first + i, first + i + 1 if i + 1 < ncl else 0x0FFFFFFF)
        next_cluster[0] += ncl
        return first

    def cluster_off(c):
        return (data_start + (c - 2) * spc) * SECTOR

    def alloc_file(host):
        size = os.path.getsize(host)
        if size == 0:
            return 0
        ncl = -(-size // (spc * SECTOR))
        first = alloc_chain(ncl)
        with open(host, "rb") as fh:
            for i in range(ncl):
                chunk = fh.read(spc * SECTOR)
                img[cluster_off(first + i):cluster_off(first + i) + len(chunk)] = chunk
        return first

    def alloc_blob(blob):
        ncl = max(1, -(-len(blob) // (spc * SECTOR)))
        first = alloc_chain(ncl)
        for i in range(ncl):
            chunk = blob[i * spc * SECTOR:(i + 1) * spc * SECTOR]
            img[cluster_off(first + i):cluster_off(first + i) + len(chunk)] = chunk
        return first

    def dot_entry(kind, cluster):
        nm = (b"." + b" " * 10) if kind == "." else (b".." + b" " * 9)
        return dir_entry(nm, cluster, 0, attr=0x10)

    def alloc_dir(children, parent_cluster):
        n_entries = 2 + len(children)
        ncl = -(-(n_entries * 32) // (spc * SECTOR))
        first = alloc_chain(ncl)
        entries = [dot_entry(".", first),
                   dot_entry("..", parent_cluster if parent_cluster else 0)]
        for nm, is_dir, host, kids in children:
            if is_dir:
                fc = alloc_dir(kids, first)
                entries.append(dir_entry(nm, fc, 0, attr=0x10))
            else:
                fc = alloc_file(host)
                entries.append(dir_entry(nm, fc, os.path.getsize(host)))
        blob = b"".join(entries)
        for i in range(ncl):
            chunk = blob[i * spc * SECTOR:(i + 1) * spc * SECTOR]
            img[cluster_off(first + i):cluster_off(first + i) + len(chunk)] = chunk
        return first

    if go_marker:
        # Boot-attempt gate marker at the C: root (synthesized blob).
        fc = alloc_blob(b"go\n")
        e3 = dir_entry(name83("GTA3GO", "TXT"), fc, 3)
        img[root_off + dir_slot * 32:root_off + (dir_slot + 1) * 32] = e3
        dir_slot += 1
    if "--taskmon-go" in sys.argv:
        # Headless M5-TASKMON auto-run gate marker.
        fc = alloc_blob(b"go\n")
        e3 = dir_entry(name83("TASKMONG", "TXT"), fc, 3)
        img[root_off + dir_slot * 32:root_off + (dir_slot + 1) * 32] = e3
        dir_slot += 1
    if "--regpersist-go" in sys.argv:
        # Gate marker for REGPERSIST.EXE write mode on boot #1.
        fc = alloc_blob(b"write\n")
        e3 = dir_entry(name83("REGPERSW", "TXT"), fc, 5)
        img[root_off + dir_slot * 32:root_off + (dir_slot + 1) * 32] = e3
        dir_slot += 1
    # Stage C:\SYSTEM\ apps (clean C:\ root — legacy HYPR*/BUSYWORK removed).
    repo_root = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
    sys_children = []
    taskmon_bin = os.path.join(repo_root, "apps", "taskmon", "target", "release", "taskmon.exe")
    if os.path.isfile(taskmon_bin):
        sys_children.append((name83("TASKMON", "EXE"), False, taskmon_bin, []))
    snip_bin = os.path.join(repo_root, "apps", "hypersnip", "target", "x86_64-pc-windows-gnu", "release", "hypersnip_ntos.exe")
    if os.path.isfile(snip_bin):
        sys_children.append((name83("SNIP", "EXE"), False, snip_bin, []))
    if sys_children:
        sys_first = alloc_dir(sys_children, 0)
        esys = dir_entry(name83("SYSTEM", ""), sys_first, 0, attr=0x10)
        img[root_off + dir_slot * 32:root_off + (dir_slot + 1) * 32] = esys
        dir_slot += 1
    # Stage third-party unmodified Windows x64 .exe at C:\ root.
    repo_root = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
    tpb_dir = os.path.join(repo_root, ".ref", "third_party_bins")
    sqlite_bin = os.path.join(tpb_dir, "sqlite3.exe")
    if os.path.isfile(sqlite_bin):
        fc = alloc_file(sqlite_bin)
        ent = dir_entry(name83("SQLITE3", "EXE"), fc, os.path.getsize(sqlite_bin))
        img[root_off + dir_slot * 32:root_off + (dir_slot + 1) * 32] = ent
        dir_slot += 1
    sevenza_bin = os.path.join(tpb_dir, "7za.exe")
    if os.path.isfile(sevenza_bin):
        fc = alloc_file(sevenza_bin)
        ent = dir_entry(name83("7ZA", "EXE"), fc, os.path.getsize(sevenza_bin))
        img[root_off + dir_slot * 32:root_off + (dir_slot + 1) * 32] = ent
        dir_slot += 1
    regpers_bin = os.path.join(tpb_dir, "REGPERS.EXE")
    if os.path.isfile(regpers_bin):
        fc = alloc_file(regpers_bin)
        ent = dir_entry(name83("REGPERS", "EXE"), fc, os.path.getsize(regpers_bin))
        img[root_off + dir_slot * 32:root_off + (dir_slot + 1) * 32] = ent
        dir_slot += 1
    # Stage Stage 3A/3B C:\STAGE3A.EXE and C:\Windows\System32\ (native ntdll.dll + test/Wine PE DLLs).
    s3a_dir = os.path.join(repo_root, "target", "stage3a")
    s3a_exe = os.path.join(s3a_dir, "stage3a_dll_test.exe")
    if os.path.isfile(s3a_exe):
        fc = alloc_file(s3a_exe)
        ent = dir_entry(name83("STAGE3A", "EXE"), fc, os.path.getsize(s3a_exe))
        img[root_off + dir_slot * 32:root_off + (dir_slot + 1) * 32] = ent
        dir_slot += 1
    s3b_exe = os.path.join(s3a_dir, "stage3b_wine_test.exe")
    if os.path.isfile(s3b_exe):
        fc = alloc_file(s3b_exe)
        ent = dir_entry(name83("STAGE3B", "EXE"), fc, os.path.getsize(s3b_exe))
        img[root_off + dir_slot * 32:root_off + (dir_slot + 1) * 32] = ent
        dir_slot += 1
    s3c_exe = os.path.join(s3a_dir, "stage3c_gui_test.exe")
    if os.path.isfile(s3c_exe):
        fc = alloc_file(s3c_exe)
        ent = dir_entry(name83("STAGE3C", "EXE"), fc, os.path.getsize(s3c_exe))
        img[root_off + dir_slot * 32:root_off + (dir_slot + 1) * 32] = ent
        dir_slot += 1
    wt_exe = os.path.join(s3a_dir, "winetest.exe")
    if os.path.isfile(wt_exe):
        fc = alloc_file(wt_exe)
        ent = dir_entry(name83("WINETEST", "EXE"), fc, os.path.getsize(wt_exe))
        img[root_off + dir_slot * 32:root_off + (dir_slot + 1) * 32] = ent
        dir_slot += 1
    wn_exe = os.path.join(s3a_dir, "winnettest.exe")
    if os.path.isfile(wn_exe):
        fc = alloc_file(wn_exe)
        ent = dir_entry(name83("WINNET", "EXE"), fc, os.path.getsize(wn_exe))
        img[root_off + dir_slot * 32:root_off + (dir_slot + 1) * 32] = ent
        dir_slot += 1
    sh_exe = os.path.join(s3a_dir, "stdhandle_test.exe")
    if os.path.isfile(sh_exe):
        fc = alloc_file(sh_exe)
        ent = dir_entry(name83("STDHANDL", "EXE"), fc, os.path.getsize(sh_exe))
        img[root_off + dir_slot * 32:root_off + (dir_slot + 1) * 32] = ent
        dir_slot += 1
    hello_exe = os.path.join(s3a_dir, "hello_test.exe")
    if os.path.isfile(hello_exe):
        fc = alloc_file(hello_exe)
        ent = dir_entry(name83("HELLO", "EXE"), fc, os.path.getsize(hello_exe))
        img[root_off + dir_slot * 32:root_off + (dir_slot + 1) * 32] = ent
        dir_slot += 1
    # Stage 3B Rust: real unmodified dynamically-linked std binary
    # (user_std_test, -C target-feature=-crt-static) on pure Wine 10.0 DLLs.
    s3r_exe = os.path.join(repo_root, "user_std_test", "target", "x86_64-pc-windows-gnu", "release", "user_std_test.exe")
    if os.path.isfile(s3r_exe):
        fc = alloc_file(s3r_exe)
        ent = dir_entry(name83("STAGE3BR", "EXE"), fc, os.path.getsize(s3r_exe))
        img[root_off + dir_slot * 32:root_off + (dir_slot + 1) * 32] = ent
        dir_slot += 1
    sys32_entries = []
    s3a_sys32 = os.path.join(s3a_dir, "system32")
    if os.path.isdir(s3a_sys32):
        for fn in sorted(os.listdir(s3a_sys32)):
            if fn.lower().endswith(".dll"):
                stem, ext = os.path.splitext(fn)
                sys32_entries.append((name83(stem.upper()[:8], ext.lstrip(".").upper()[:3]), False, os.path.join(s3a_sys32, fn), []))
    wine_sys32 = os.path.join(repo_root, ".ref", "wine_dlls", "system32")
    wine_83_map = {
        "ucrtbase.dll": ("UCRTBASE", "DLL"),
        "msvcrt.dll": ("MSVCRT", "DLL"),
        # ntdll.dll is built from ntdll_pe/ntdll.c (real native gateway),
        # NOT a copy of msvcrt.dll — staged below via build_ntdll_dll().
        "kernelbase.dll": ("KERNBASE", "DLL"),
        "kernel32.dll": ("KERNEL32", "DLL"),
        "sechost.dll": ("SECHOST", "DLL"),
        "advapi32.dll": ("ADVAPI32", "DLL"),
        "bcrypt.dll": ("BCRYPT", "DLL"),
        "bcryptprimitives.dll": ("BCRYPTPR", "DLL"),
        "crypt32.dll": ("CRYPT32", "DLL"),
        "rpcrt4.dll": ("RPCRT4", "DLL"),
        "combase.dll": ("COMBASE", "DLL"),
        "comctl32.dll": ("COMCTL32", "DLL"),
        "ole32.dll": ("OLE32", "DLL"),
        "oleaut32.dll": ("OLEAUT32", "DLL"),
        "gdi32.dll": ("GDI32", "DLL"),
        "user32.dll": ("USER32", "DLL"),
        "ws2_32.dll": ("WS2_32", "DLL"),
        "shell32.dll": ("SHELL32", "DLL"),
        "shlwapi.dll": ("SHLWAPI", "DLL"),
        "shcore.dll": ("SHCORE", "DLL"),
        "version.dll": ("VERSION", "DLL"),
        "psapi.dll": ("PSAPI", "DLL"),
        "iphlpapi.dll": ("IPHLPAPI", "DLL"),
        "uxtheme.dll": ("UXTHEME", "DLL"),
        "dwmapi.dll": ("DWMAPI", "DLL"),
        "userenv.dll": ("USERENV", "DLL"),
        "imm32.dll": ("IMM32", "DLL"),
        "winmm.dll": ("WINMM", "DLL"),
        "msimg32.dll": ("MSIMG32", "DLL"),
        "pdh.dll": ("PDH", "DLL"),
        "dxgi.dll": ("DXGI", "DLL"),
        "comdlg32.dll": ("COMDLG32", "DLL"),
        "winspool.drv": ("WINSPOOL", "DRV"),
        "mpr.dll": ("MPR", "DLL"),
        "propsys.dll": ("PROPSYS", "DLL"),
        "netapi32.dll": ("NETAPI32", "DLL"),
        "setupapi.dll": ("SETUPAPI", "DLL"),
        "wlanapi.dll": ("WLANAPI", "DLL"),
        "wininet.dll": ("WININET", "DLL"),
        "winhttp.dll": ("WINHTTP", "DLL"),
        "wintrust.dll": ("WINTRUST", "DLL"),
        "powrprof.dll": ("POWRPROF", "DLL"),
        "wtsapi32.dll": ("WTSAPI32", "DLL"),
        "secur32.dll": ("SECUR32", "DLL"),
    }
    # Build + stage native ntdll.dll from ntdll_pe/ntdll.c (real gateway,
    # not the msvcrt.dll forwarder that cf8cc14 mistakenly staged).
    repo_root = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
    ntdll_sys32_dir = os.path.join(repo_root, "target", "stage3a", "system32")
    ntdll_dll_built = os.path.join(ntdll_sys32_dir, "ntdll.dll")
    if not os.path.isfile(ntdll_dll_built):
        build_py = os.path.join(repo_root, "ntdll_pe", "build.py")
        subprocess.check_call([sys.executable, build_py])
    if os.path.isfile(ntdll_dll_built):
        sys32_entries.append((name83("NTDLL", "DLL"), False, ntdll_dll_built, []))

    if os.path.isdir(wine_sys32):
        for fn, (stem, ext) in wine_83_map.items():
            fp = os.path.join(wine_sys32, fn)
            if os.path.isfile(fp):
                sys32_entries.append((name83(stem, ext), False, fp, []))
    # Stage unmodified Wine 10.0 Windows x64 executables into C:\Windows\System32\.
    wine_exes_dir = os.path.join(repo_root, ".ref", "wine_dlls", "exes")
    if os.path.isdir(wine_exes_dir):
        for fn in sorted(os.listdir(wine_exes_dir)):
            if fn.lower().endswith(".exe"):
                stem, ext = os.path.splitext(fn)
                fp = os.path.join(wine_exes_dir, fn)
                sys32_entries.append((name83(stem.upper()[:8], "EXE"), False, fp, []))
    wine_nls_dir = os.path.join(repo_root, ".ref", "wine_dlls", "nls")
    nls_83_map = {
        "locale.nls": ("LOCALE", "NLS"),
        "l_intl.nls": ("L_INTL", "NLS"),
        "c_1252.nls": ("C_1252", "NLS"),
        "c_437.nls": ("C_437", "NLS"),
        "c_20127.nls": ("C_20127", "NLS"),
        "normnfc.nls": ("NORMNFC", "NLS"),
        "normnfd.nls": ("NORMNFD", "NLS"),
        "sortdefault.nls": ("SORTDEF", "NLS"),
    }
    if os.path.isdir(wine_nls_dir):
        for fn, (stem, ext) in nls_83_map.items():
            fp = os.path.join(wine_nls_dir, fn)
            if os.path.isfile(fp):
                sys32_entries.append((name83(stem, ext), False, fp, []))
    if sys32_entries:
        win_first = alloc_dir([(name83("SYSTEM32", ""), True, "", sys32_entries)], 0)
        ewin = dir_entry(name83("WINDOWS", ""), win_first, 0, attr=0x10)
        img[root_off + dir_slot * 32:root_off + (dir_slot + 1) * 32] = ewin
        dir_slot += 1
    if game_children is not None:
        desktop_first = alloc_dir(
            [(name83("GTA3", ""), True, gta3_dir, game_children)], 0)
        e4 = dir_entry(name83("DESKTOP", ""), desktop_first, 0, attr=0x10)
        img[root_off + dir_slot * 32:root_off + (dir_slot + 1) * 32] = e4
        dir_slot += 1
    used_end = next_cluster[0]
    # FSInfo free-cluster count (sector 488+4): total data clusters - used.
    total_data_clusters = (total_sectors - data_start) // spc
    used = used_end - 2  # clusters 2..used_end-1 allocated
    free_count = total_data_clusters - used
    struct.pack_into("<I", img, SECTOR + 492, free_count)
    struct.pack_into("<I", img, 7 * SECTOR + 492, free_count)
    with open(path, "wb") as fh:
        fh.write(img)
    return path


if __name__ == "__main__":
    args = [a for a in sys.argv[1:] if not a.startswith("--")]
    p = args[0] if args else "target/blk-test.img"
    gta3_dir = None
    if "--no-gta3" not in sys.argv:
        if "--gta3" in sys.argv:
            gta3_dir = sys.argv[sys.argv.index("--gta3") + 1]
        else:
            cand = os.path.join(
                os.path.dirname(os.path.dirname(os.path.abspath(__file__))),
                "Grand-Theft-Auto-III",
            )
            if os.path.isfile(os.path.join(cand, "gta3.exe")):
                gta3_dir = cand
    go_marker = "--gta3-go" in sys.argv
    # Geometry defaults: SPC=8 + full-tree staging when the game
    # folder is detected (OVMF's FAT driver crashes on SPC=1 volumes
    # >=128 MiB on this QEMU/OVMF — verified; SPC=8 boots cleanly).
    # --size-mib / --spc override; --no-gta3 skips staging entirely.
    spc = int(sys.argv[sys.argv.index("--spc") + 1]) if "--spc" in sys.argv else None
    size_mib = int(sys.argv[sys.argv.index("--size-mib") + 1]) if "--size-mib" in sys.argv else None
    write_image(p, gta3_dir, go_marker, size_mib, spc)
    extra = ""
    if gta3_dir:
        _kids, skipped_n, total_b = build_tree(gta3_dir)
        vol_mib = os.path.getsize(p) // (1024 * 1024)
        mode = f"{size_mib} MiB capped subset" if size_mib is not None else "full folder"
        extra = (f" + DESKTOP/GTA3 {mode} staged "
                 f"(tree {total_b} bytes, {skipped_n} non-8.3 skipped, volume {vol_mib} MiB)")
    print(f"wrote {p}: FAT32 superfloppy, HELLO.TXT + BLOOM1.BMP{extra}")
