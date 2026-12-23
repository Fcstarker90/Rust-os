#!/usr/bin/env python3
"""Audit a PE32+ file's import address table (IAT): DLL names + symbols.

Usage: py -3 tools/audit_pe_imports.py <file.exe> [--out <file.txt>]
Stdlib only. Prints entry point, image base, TLS dir, and every
import (name or ordinal). This is the Step-1 M2 audit artifact:
the shim DLL tables in ldr/src/shim.rs are built against this list.
"""
import struct
import sys


def parse(path):
    try:
        with open(path, "rb") as fh:
            data = fh.read()
    except OSError as exc:
        raise SystemExit(f"cannot read {path}: {exc}") from exc
    assert data[:2] == b"MZ", "not MZ"
    pe = struct.unpack_from("<I", data, 0x3C)[0]
    assert data[pe:pe + 4] == b"PE\0\0", "not PE"
    machine, nsec, _ts, _syms, _nsyms, opt_size, _chars = struct.unpack_from(
        "<HHIIIHH", data, pe + 4)
    opt = pe + 24
    magic = struct.unpack_from("<H", data, opt)[0]
    assert magic == 0x20B, f"not PE32+ (magic {magic:#x})"
    entry_rva = struct.unpack_from("<I", data, opt + 16)[0]
    image_base = struct.unpack_from("<Q", data, opt + 24)[0]
    size_image = struct.unpack_from("<I", data, opt + 56)[0]
    num_dirs = struct.unpack_from("<I", data, opt + 108)[0]
    dirs = []
    for i in range(min(num_dirs, 16)):
        rva, sz = struct.unpack_from("<II", data, opt + 112 + i * 8)
        dirs.append((rva, sz))
    secs = []
    sec_off = opt + opt_size
    for i in range(nsec):
        off = sec_off + i * 40
        name = data[off:off + 8].rstrip(b"\0").decode()
        vs, va, raw_sz, raw_ptr = struct.unpack_from("<IIII", data, off + 8)
        secs.append((name, va, vs, raw_ptr, raw_sz))

    def rva_to_off(rva):
        for _n, va, vs, rp, rs in secs:
            if va <= rva < va + max(vs, rs):
                return rp + (rva - va)
        # headers
        if rva < sec_off + nsec * 40 + opt_size:
            return rva
        raise ValueError(f"rva {rva:#x} not mapped")

    imports = {}
    if len(dirs) > 1 and dirs[1][0]:
        off = rva_to_off(dirs[1][0])
        while True:
            oft, _tds, fwd, name_rva, ft = struct.unpack_from("<IIIII", data, off)
            if oft == 0 and name_rva == 0 and ft == 0:
                break
            dll = data[rva_to_off(name_rva):].split(b"\0")[0].decode()
            thunk_off = rva_to_off(oft or ft)
            syms = []
            while True:
                val = struct.unpack_from("<Q", data, thunk_off)[0]
                thunk_off += 8
                if val == 0:
                    break
                if val >> 63:
                    syms.append(f"#{val & 0xFFFF}")
                else:
                    hint_off = rva_to_off(val & 0x7FFFFFFF)
                    syms.append(data[hint_off + 2:].split(b"\0")[0].decode())
            imports.setdefault(dll, []).extend(syms)
            off += 20
    tls = dirs[9] if len(dirs) > 9 else (0, 0)
    return {
        "machine": machine, "entry_rva": entry_rva, "image_base": image_base,
        "size_image": size_image, "sections": secs, "imports": imports,
        "tls": tls,
    }


def main():
    out_path = None
    args = sys.argv[1:]
    if "--out" in args:
        i = args.index("--out")
        out_path = args[i + 1]
        del args[i:i + 2]
    assert len(args) == 1, "usage: audit_pe_imports.py <pe> [--out file]"
    info = parse(args[0])
    lines = [
        f"machine={info['machine']:#06x} entry_rva={info['entry_rva']:#x} "
        f"image_base={info['image_base']:#x} size_image={info['size_image']:#x} "
        f"tls_dir={info['tls']}",
    ]
    for name, va, vs, rp, rs in info["sections"]:
        lines.append(f"section {name} va={va:#x} vsz={vs:#x} raw={rp:#x}+{rs:#x}")
    total = 0
    for dll, syms in info["imports"].items():
        lines.append(f"{dll} ({len(syms)}):")
        for s in syms:
            lines.append(f"  {s}")
        total += len(syms)
    lines.append(f"total imports: {total}")
    text = "\n".join(lines) + "\n"
    print(text)
    if out_path:
        try:
            with open(out_path, "w") as fh:
                fh.write(text)
        except OSError as exc:
            raise SystemExit(f"cannot write {out_path}: {exc}") from exc


if __name__ == "__main__":
    main()
