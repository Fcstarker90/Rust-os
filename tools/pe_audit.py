#!/usr/bin/env python3
"""PE import/section/relocation auditor for the compat bring-up.

Usage: py -3 tools/pe_audit.py <path-to.exe> [--md <report.md>]

Parses the PE headers directly (no third-party deps) and prints:
  - machine/subsystem/entry/base/image size
  - section table (name, vaddr, vsize, raw size, characteristics)
  - import directory: per-DLL counts and imported symbol names
  - relocation type histogram and TLS callback count
Intended for Microsoft executable audit reports such as
target/GTA3_AUDIT.md and target/GTASA_AUDIT.md. The audited binaries are
NOT copied into the repository.
"""
import struct
import sys


def die(msg):
    print(f"pe_audit: {msg}", file=sys.stderr)
    sys.exit(1)


def u16(b, o):
    return struct.unpack_from("<H", b, o)[0]


def u32(b, o):
    return struct.unpack_from("<I", b, o)[0]


def u64(b, o):
    return struct.unpack_from("<Q", b, o)[0]


def cstr(b, o, limit=256):
    end = b.find(b"\x00", o, o + limit)
    if end < 0:
        end = o + limit
    return b[o:end].decode("ascii", errors="replace")


def rva_to_off(sections, rva):
    for s in sections:
        start = s["vaddr"]
        span = max(s["vsize"], s["raw_size"])
        if start <= rva < start + span:
            delta = rva - start
            if delta >= s["raw_size"]:
                return None  # bss tail, no file backing
            return s["raw_off"] + delta
    return None


def main():
    args = sys.argv[1:]
    md_path = None
    dump_exports = False
    if "--md" in args:
        i = args.index("--md")
        md_path = args[i + 1]
        del args[i:i + 2]
    if "--exports" in args:
        args.remove("--exports")
        dump_exports = True
    if len(args) != 1:
        die("usage: pe_audit.py <path-to.exe> [--md report.md] [--exports]")
    path = args[0]
    with open(path, "rb") as f:
        data = f.read()

    if len(data) < 64 or u16(data, 0) != 0x5A4D:
        die("not a PE (bad MZ)")
    pe_off = u32(data, 0x3C)
    if u32(data, pe_off) != 0x00004550:
        die("not a PE (bad signature)")

    fh = pe_off + 4
    machine = u16(data, fh)
    num_sections = u16(data, fh + 2)
    opt_size = u16(data, fh + 16)
    opt = fh + 20
    magic = u16(data, opt)
    is64 = magic == 0x20B
    if magic not in (0x10B, 0x20B):
        die(f"unknown optional-header magic 0x{magic:x}")

    entry = u32(data, opt + 16)
    if is64:
        image_base = u64(data, opt + 24)
        num_dirs = u32(data, opt + 108)
        dir_off = opt + 112
    else:
        image_base = u32(data, opt + 28)
        num_dirs = u32(data, opt + 92)
        dir_off = opt + 96
    section_align = u32(data, opt + 32)
    file_align = u32(data, opt + 36)
    size_image = u32(data, opt + 56)
    size_headers = u32(data, opt + 60)
    subsystem = u16(data, opt + 68)
    dll_chars = u16(data, opt + 70)
    subsys_major = u16(data, opt + 48)
    subsys_minor = u16(data, opt + 50)

    dirs = []
    for i in range(num_dirs):
        dirs.append((u32(data, dir_off + i * 8), u32(data, dir_off + i * 8 + 4)))

    sect_off = opt + opt_size
    sections = []
    for i in range(num_sections):
        o = sect_off + i * 40
        sections.append({
            "name": data[o:o + 8].split(b"\0")[0].decode("ascii", errors="replace"),
            "vsize": u32(data, o + 8),
            "vaddr": u32(data, o + 12),
            "raw_size": u32(data, o + 16),
            "raw_off": u32(data, o + 20),
            "chars": u32(data, o + 36),
        })

    lines = []
    emit = lines.append
    emit(f"# PE audit: {path}")
    emit("")
    emit(f"- machine: 0x{machine:04x} ({'AMD64' if machine == 0x8664 else 'I386' if machine == 0x014c else 'other'})")
    emit(f"- magic: 0x{magic:x} ({'PE32+' if is64 else 'PE32'})")
    emit(f"- image base: 0x{image_base:08x}")
    emit(f"- entry RVA: 0x{entry:08x}")
    emit(f"- size of image: 0x{size_image:08x} ({size_image} bytes)")
    emit(f"- size of headers: 0x{size_headers:x}")
    emit(f"- alignment: section {section_align}, file {file_align}")
    emit(f"- subsystem: {subsystem} (v{subsys_major}.{subsys_minor}), dll characteristics: 0x{dll_chars:04x}")
    emit(f"- sections: {len(sections)}")
    emit("")
    emit("| section | vaddr | vsize | raw size | characteristics |")
    emit("|---|---|---|---|---|")
    for s in sections:
        emit(f"| {s['name']} | 0x{s['vaddr']:08x} | 0x{s['vsize']:08x} | 0x{s['raw_size']:08x} | 0x{s['chars']:08x} |")
    emit("")

    # Imports
    imp_rva, imp_size = dirs[1] if len(dirs) > 1 else (0, 0)
    total = 0
    import_rows = []
    if imp_rva:
        off = rva_to_off(sections, imp_rva)
        idx = 0
        while True:
            o = off + idx * 20
            oft, _ts, _fwd, name_rva, ft = struct.unpack_from("<IIIII", data, o)
            if oft == 0 and ft == 0:
                break
            idx += 1
            dll = cstr(data, rva_to_off(sections, name_rva))
            thunk_rva = oft if oft else ft
            toff = rva_to_off(sections, thunk_rva)
            cur = 0
            names = []
            ords = 0
            while True:
                ent = (u64(data, toff + cur) if is64 else u32(data, toff + cur))
                if ent == 0:
                    break
                cur += 8 if is64 else 4
                ord_flag = 0x8000000000000000 if is64 else 0x80000000
                if ent & ord_flag:
                    ords += 1
                    names.append(f"#{ent & 0xFFFF}")
                else:
                    hn = rva_to_off(sections, ent & (0x7FFFFFFF if not is64 else 0x7FFFFFFFFFFFFFFF))
                    names.append(cstr(data, hn + 2))
            total += len(names)
            import_rows.append((dll, names))
    emit(f"## Imports ({total} total from {len(import_rows)} DLLs)")
    emit("")
    emit("| DLL | count | symbols |")
    emit("|---|---|---|")
    for dll, names in sorted(import_rows, key=lambda r: -len(r[1])):
        emit(f"| {dll} | {len(names)} | {', '.join(names)} |")
    emit("")

    # Optional: dump the export table (name resolution for ordinal imports)
    if dump_exports:
        exp_rva, exp_size = dirs[0] if len(dirs) > 0 else (0, 0)
        if not exp_rva:
            print("## Exports: none")
        else:
            base = rva_to_off(sections, exp_rva)
            exp_base_ord = u32(data, base + 16)
            num_names = u32(data, base + 24)
            addr_funcs = u32(data, base + 28)
            addr_names = u32(data, base + 32)
            addr_ords = u32(data, base + 36)
            names_off = rva_to_off(sections, addr_names)
            ords_off = rva_to_off(sections, addr_ords)
            funcs_off = rva_to_off(sections, addr_funcs)
            print(f"## Exports: {num_names} names")
            rows = []
            for i in range(num_names):
                nrva = u32(data, names_off + i * 4)
                nm = cstr(data, rva_to_off(sections, nrva))
                ordinal = exp_base_ord + u16(data, ords_off + i * 2)
                func_rva = u32(data, funcs_off + u16(data, ords_off + i * 2) * 4)
                rows.append((ordinal, nm, func_rva))
            for ordinal, nm, func_rva in sorted(rows):
                print(f"  ordinal {ordinal:5d}  RVA 0x{func_rva:08x}  {nm}")
    # Relocations
    rel_rva, rel_size = dirs[5] if len(dirs) > 5 else (0, 0)
    if rel_rva:
        off = rva_to_off(sections, rel_rva)
        end = off + rel_size
        blocks = 0
        hist = {}
        highlow = 0
        while off < end:
            page_rva, block_size = struct.unpack_from("<II", data, off)
            if block_size < 8:
                break
            entries = (block_size - 8) // 2
            for i in range(entries):
                entry = u16(data, off + 8 + i * 2)
                kind = entry >> 12
                hist[kind] = hist.get(kind, 0) + 1
                if kind == 3:
                    highlow += 1
            blocks += 1
            off += block_size
        emit(f"## Relocations: {blocks} blocks, {sum(hist.values())} entries; HIGHLOW={highlow}; histogram={ {hex(k): v for k, v in sorted(hist.items())} }")
        emit("")

    # TLS
    tls_rva, tls_size = dirs[9] if len(dirs) > 9 else (0, 0)
    if tls_rva:
        off = rva_to_off(sections, tls_rva)
        if is64:
            cb = u64(data, off + 24)
            stride = 8
        else:
            cb = u32(data, off + 12)
            stride = 4
        count = 0
        if cb:
            cb_off = rva_to_off(sections, cb - image_base)
            while True:
                v = (u64(data, cb_off + count * stride) if is64 else u32(data, cb_off + count * stride))
                if v == 0 or count > 64:
                    break
                count += 1
        emit(f"## TLS: directory present, {count} callbacks")
    else:
        emit("## TLS: none")
    emit("")

    text = "\n".join(lines) + "\n"
    if md_path:
        with open(md_path, "w", encoding="utf-8") as f:
            f.write(text)
        print(f"wrote {md_path}")
    else:
        print(text)


if __name__ == "__main__":
    main()
