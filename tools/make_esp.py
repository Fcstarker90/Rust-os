#!/usr/bin/env python3
"""Build a bootable ESP disk image (MBR + FAT16) for QEMU/OVMF tests.

Usage: py -3 tools/make_esp.py <out.img> <BOOTX64.EFI> <NTOSKRNL.ELF>

Layout:
  - 64 MiB disk, MBR partition 1 (type 0xEF) starting at LBA 2048.
  - FAT16 filesystem (512 B/sector, 4 sectors/cluster, 2 FATs).
  - /EFI/BOOT/BOOTX64.EFI and /NTOSKRNL.ELF (8.3 uppercase).
Deterministic (timestamps zero) so images are reproducible.
"""
import struct
import sys

SECTOR = 512
TOTAL_SECTORS = 262144          # 128 MiB (release kernel grew past 64 MiB)
PART_START = 2048
PART_SECTORS = TOTAL_SECTORS - PART_START
SPC = 4                          # sectors per cluster
RESERVED = 1
NFATS = 2
ROOT_ENTRIES = 512
ROOT_SECTORS = (ROOT_ENTRIES * 32) // SECTOR


def fat_size_for(part_sectors: int) -> int:
    size = 1
    while True:
        data = part_sectors - RESERVED - ROOT_SECTORS - NFATS * size
        clusters = data // SPC
        need = -(-((clusters + 2) * 2) // SECTOR)
        if need == size:
            return size
        size = need


def dir_entry(name11: bytes, attr: int, cluster: int, size: int) -> bytes:
    e = bytearray(32)
    e[0:11] = name11
    e[11] = attr
    struct.pack_into("<H", e, 20, (cluster >> 16) & 0xFFFF)
    struct.pack_into("<H", e, 26, cluster & 0xFFFF)
    struct.pack_into("<I", e, 28, size)
    return bytes(e)


def dot_entry(name: bytes, cluster: int) -> bytes:
    padded = (name + b" " * 11)[:11]
    return dir_entry(padded, 0x10, cluster, 0)


def main(argv) -> int:
    if len(argv) != 4:
        print(__doc__)
        return 2
    out_path, boot_path, kernel_path = argv[1], argv[2], argv[3]
    try:
        boot = open(boot_path, "rb").read()
        kernel = open(kernel_path, "rb").read()
    except OSError as e:
        print(f"error: cannot read input: {e}", file=sys.stderr)
        return 1

    fat_sectors = fat_size_for(PART_SECTORS)
    img = bytearray(TOTAL_SECTORS * SECTOR)

    # --- MBR ---
    img[446 + 4] = 0xEF
    struct.pack_into("<I", img, 446 + 8, PART_START)
    struct.pack_into("<I", img, 446 + 12, PART_SECTORS)
    img[510] = 0x55
    img[511] = 0xAA

    # --- FAT16 boot sector ---
    p = PART_START * SECTOR
    bs = bytearray(SECTOR)
    bs[0:3] = b"\xeb\x3c\x90"
    bs[3:11] = b"NTOS    "
    struct.pack_into("<H", bs, 11, SECTOR)
    bs[13] = SPC
    struct.pack_into("<H", bs, 14, RESERVED)
    bs[16] = NFATS
    struct.pack_into("<H", bs, 17, ROOT_ENTRIES)
    struct.pack_into("<H", bs, 19, 0)  # total16 (too small; use 32)
    bs[21] = 0xF8
    struct.pack_into("<H", bs, 22, fat_sectors)  # FATSz16 (FAT16 size field!)
    struct.pack_into("<H", bs, 24, 63)
    struct.pack_into("<H", bs, 26, 255)
    struct.pack_into("<I", bs, 28, PART_START)
    struct.pack_into("<I", bs, 32, PART_SECTORS)
    bs[36] = 0x80  # drive number
    bs[38] = 0x29  # ext boot signature
    struct.pack_into("<I", bs, 39, 0x4E54_4F53)  # volume id "NTOS"
    bs[43:54] = b"NTOS ESP   "
    bs[54:62] = b"FAT16   "
    bs[510] = 0x55
    bs[511] = 0xAA
    img[p:p + SECTOR] = bs

    fat_start = p + RESERVED * SECTOR
    root_start = fat_start + NFATS * fat_sectors * SECTOR
    data_start = root_start + ROOT_SECTORS * SECTOR
    cluster_bytes = SPC * SECTOR

    # --- Cluster allocator (sequential) ---
    fat = [0] * (fat_sectors * SECTOR // 2)
    fat[0] = 0xFFF8
    fat[1] = 0xFFFF
    next_cluster = 2

    def alloc_chain(data: bytes) -> int:
        nonlocal next_cluster
        n = max(1, -(-len(data) // cluster_bytes))
        first = next_cluster
        for i in range(n):
            c = next_cluster
            next_cluster += 1
            fat[c] = 0xFFFF if i == n - 1 else c + 1
            chunk = data[i * cluster_bytes:(i + 1) * cluster_bytes]
            off = data_start + (c - 2) * cluster_bytes
            img[off:off + len(chunk)] = chunk
        return first

    # Directories first (clusters 2 and 3), then files.
    efi_cluster = alloc_chain(bytes(cluster_bytes))
    boot_cluster_dir = alloc_chain(bytes(cluster_bytes))
    boot_file_cluster = alloc_chain(boot)
    kernel_cluster = alloc_chain(kernel)
    # startup.nsh: UEFI shell runs it automatically (BDS harddisk
    # boot entry doesn't enumerate our ESP with read-only NVRAM).
    startup = b"FS0:\\EFI\\BOOT\\BOOTX64.EFI\r\n"
    startup_cluster = alloc_chain(startup)

    # EFI directory contents.
    efi_dir = bytearray(cluster_bytes)
    efi_dir[0:32] = dot_entry(b".", efi_cluster)
    efi_dir[32:64] = dot_entry(b"..", 0)
    efi_dir[64:96] = dir_entry(b"BOOT       ", 0x10, boot_cluster_dir, 0)
    off = data_start + (efi_cluster - 2) * cluster_bytes
    img[off:off + cluster_bytes] = efi_dir

    # BOOT directory contents.
    boot_dir = bytearray(cluster_bytes)
    boot_dir[0:32] = dot_entry(b".", boot_cluster_dir)
    boot_dir[32:64] = dot_entry(b"..", efi_cluster)
    boot_dir[64:96] = dir_entry(b"BOOTX64 EFI", 0x20, boot_file_cluster, len(boot))
    off = data_start + (boot_cluster_dir - 2) * cluster_bytes
    img[off:off + cluster_bytes] = boot_dir

    # Root directory.
    root = bytearray(ROOT_SECTORS * SECTOR)
    root[0:32] = dir_entry(b"EFI        ", 0x10, efi_cluster, 0)
    root[32:64] = dir_entry(b"NTOSKRNLELF", 0x20, kernel_cluster, len(kernel))
    root[64:96] = dir_entry(b"STARTUP NSH", 0x20, startup_cluster, len(startup))
    img[root_start:root_start + len(root)] = root

    # FAT tables (both copies identical).
    fat_bytes = struct.pack("<%dH" % len(fat), *fat)
    for i in range(NFATS):
        s = fat_start + i * fat_sectors * SECTOR
        img[s:s + len(fat_bytes)] = fat_bytes

    try:
        with open(out_path, "wb") as f:
            f.write(img)
    except OSError as e:
        print(f"error: cannot write {out_path}: {e}", file=sys.stderr)
        return 1
    print(f"wrote {out_path}: {len(img)} bytes, boot={len(boot)} kernel={len(kernel)} "
          f"fat_sectors={fat_sectors} clusters_used={next_cluster - 2}")
    return 0


if __name__ == "__main__":
    raise SystemExit(main(sys.argv))
