#!/usr/bin/env python3
"""Create a minimal ntdll.dll PE32+ with export forwarders to msvcrt.dll.
This allows kernel32.dll imports from ntdll.dll (memcpy, memset, strlen,
etc.) to resolve via msvcrt.dll which is already staged in C:\Windows\System32\.
"""
import struct
import sys
import os

OUT = sys.argv[1] if len(sys.argv) > 1 else "ntdll.dll"

# Forwarder map: export name -> forwarder target (msvcrt.<name>)
FORWARDERS = [
    ("memcpy", "msvcrt.memcpy"),
    ("memset", "msvcrt.memset"),
    ("strlen", "msvcrt.strlen"),
    ("memcmp", "msvcrt.memcmp"),
    ("memmove", "msvcrt.memmove"),
    ("strcpy", "msvcrt.strcpy"),
    ("strcat", "msvcrt.strcat"),
    ("strcmp", "msvcrt.strcmp"),
    ("strncmp", "msvcrt.strncmp"),
    ("strchr", "msvcrt.strchr"),
    ("strrchr", "msvcrt.strrchr"),
    ("strtol", "msvcrt.strtol"),
    ("strtoul", "msvcrt.strtoul"),
    ("tolower", "msvcrt.tolower"),
    ("towupper", "msvcrt.towupper"),
    ("wcslen", "msvcrt.wcslen"),
    ("wcscmp", "msvcrt.wcscmp"),
    ("wcscpy", "msvcrt.wcscpy"),
    ("wcsncmp", "msvcrt.wcsncmp"),
    ("wcschr", "msvcrt.wcschr"),
    ("wcsrchr", "msvcrt.wcsrchr"),
    ("wcscat", "msvcrt.wcscat"),
    ("wcscspn", "msvcrt.wcscspn"),
    ("wcsnlen", "msvcrt.wcsnlen"),
    ("wcspbrk", "msvcrt.wcspbrk"),
    ("wcsspn", "msvcrt.wcsspn"),
    ("wcsstr", "msvcrt.wcsstr"),
    ("wcstol", "msvcrt.wcstol"),
    ("wcstoul", "msvcrt.wcstoul"),
]

# PE32+ constants
IMAGE_DOS_SIGNATURE = 0x5A4D
IMAGE_NT_SIGNATURE = 0x00004550
IMAGE_FILE_MACHINE_AMD64 = 0x8664
IMAGE_FILE_DLL = 0x2000
IMAGE_FILE_EXECUTABLE_IMAGE = 0x0002
IMAGE_FILE_LINE_NUMS_STRIPPED = 0x0004
IMAGE_FILE_LOCAL_SYMS_STRIPPED = 0x0008
IMAGE_FILE_RELOCS_STRIPPED = 0x0001

IMAGE_SUBSYSTEM_WINDOWS_CUI = 3
IMAGE_DLL_CHARACTERISTICS_HIGH_ENTROPY_VA = 0x0020
IMAGE_DLL_CHARACTERISTICS_TERMINAL_SERVER_AWARE = 0x8000

IMAGE_SCN_CNT_CODE = 0x00000020
IMAGE_SCN_CNT_INITIALIZED_DATA = 0x00000040
IMAGE_SCN_MEM_EXECUTE = 0x20000000
IMAGE_SCN_MEM_READ = 0x40000000
IMAGE_SCN_MEM_WRITE = 0x80000000

# Layout
HEADERS_SIZE = 0x200
TEXT_VA = 0x1000
TEXT_SIZE = 0x200
TEXT_RAW = 0x200
RDATA_VA = 0x2000
RDATA_SIZE = 0x1000
RDATA_RAW = 0x400
IMAGE_SIZE = 0x3000

NT_HEADERS_OFFSET = 0x80
COFF_OFFSET = NT_HEADERS_OFFSET + 4  # after PE\0\0
OPTIONAL_HEADER_OFFSET = COFF_OFFSET + 20
SECTION_TABLE_OFFSET = OPTIONAL_HEADER_OFFSET + 240  # PE32+ optional header size

def build_dos_header(pe_offset):
    h = bytearray(64)
    h[0:2] = b"MZ"
    struct.pack_into("<I", h, 0x3C, NT_HEADERS_OFFSET)
    return h

def build_pe_signature():
    return b"PE\x00\x00"

def build_coff_header(num_sections, characteristics):
    h = bytearray(20)
    struct.pack_into("<H", h, 0, IMAGE_FILE_MACHINE_AMD64)  # Machine
    struct.pack_into("<H", h, 2, num_sections)               # NumberOfSections
    struct.pack_into("<I", h, 4, 0)                          # TimeDateStamp
    struct.pack_into("<I", h, 8, 0)                          # PointerToSymbolTable
    struct.pack_into("<I", h, 12, 0)                         # NumberOfSymbols
    struct.pack_into("<H", h, 16, 240)                       # SizeOfOptionalHeader
    struct.pack_into("<H", h, 18, characteristics)           # Characteristics
    return h

def build_optional_header(image_base, section_alignment, file_alignment,
                          size_of_code, size_of_initialized_data,
                          address_of_entry_point, base_of_code,
                          image_size, headers_size,
                          stack_reserve_size, stack_commit_size,
                          heap_reserve_size, heap_commit_size,
                          number_of_rva_and_sizes):
    h = bytearray(240)
    struct.pack_into("<H", h, 0, 0x20B)                      # Magic (PE32+)
    struct.pack_into("<B", h, 2, 14)                         # MajorLinkerVersion
    struct.pack_into("<B", h, 3, 0)                          # MinorLinkerVersion
    struct.pack_into("<I", h, 4, size_of_code)               # SizeOfCode
    struct.pack_into("<I", h, 8, size_of_initialized_data)   # SizeOfInitializedData
    struct.pack_into("<I", h, 12, 0)                         # SizeOfUninitializedData
    struct.pack_into("<I", h, 16, address_of_entry_point)    # AddressOfEntryPoint
    struct.pack_into("<I", h, 20, base_of_code)              # BaseOfCode
    struct.pack_into("<Q", h, 24, image_base)                # ImageBase
    struct.pack_into("<I", h, 32, section_alignment)         # SectionAlignment
    struct.pack_into("<I", h, 36, file_alignment)            # FileAlignment
    struct.pack_into("<H", h, 40, 0)                         # MajorOperatingSystemVersion
    struct.pack_into("<H", h, 42, 0)                         # MinorOperatingSystemVersion
    struct.pack_into("<H", h, 44, 0)                         # MajorImageVersion
    struct.pack_into("<H", h, 46, 0)                         # MinorImageVersion
    struct.pack_into("<H", h, 48, 0)                         # MajorSubsystemVersion
    struct.pack_into("<H", h, 50, 0)                         # MinorSubsystemVersion
    struct.pack_into("<I", h, 52, 0)                         # Win32VersionValue
    struct.pack_into("<I", h, 56, image_size)                # SizeOfImage
    struct.pack_into("<I", h, 60, headers_size)              # SizeOfHeaders
    struct.pack_into("<I", h, 64, 0)                         # CheckSum
    struct.pack_into("<H", h, 68, IMAGE_SUBSYSTEM_WINDOWS_CUI)  # Subsystem
    struct.pack_into("<H", h, 70, IMAGE_DLL_CHARACTERISTICS_HIGH_ENTROPY_VA | IMAGE_DLL_CHARACTERISTICS_TERMINAL_SERVER_AWARE)  # DllCharacteristics
    struct.pack_into("<Q", h, 72, stack_reserve_size)        # SizeOfStackReserve
    struct.pack_into("<Q", h, 80, stack_commit_size)         # SizeOfStackCommit
    struct.pack_into("<Q", h, 88, heap_reserve_size)         # SizeOfHeapReserve
    struct.pack_into("<Q", h, 96, heap_commit_size)          # SizeOfHeapCommit
    struct.pack_into("<I", h, 104, 0)                        # LoaderFlags
    struct.pack_into("<I", h, 108, number_of_rva_and_sizes)  # NumberOfRvaAndSizes
    # Data directories (16 entries of 8 bytes each = 128 bytes, offset 112)
    # Export directory (index 0)
    struct.pack_into("<I", h, 112, RDATA_VA + 0x100)         # Export Directory RVA
    struct.pack_into("<I", h, 116, RDATA_SIZE)               # Export Directory Size
    # Other directories are zero
    return h

def build_section_table_entry(name, virtual_size, virtual_address,
                              size_of_raw_data, pointer_to_raw_data,
                              characteristics):
    e = bytearray(40)
    e[0:8] = name.ljust(8, b"\x00")[:8]
    struct.pack_into("<I", e, 8, virtual_size)               # VirtualSize
    struct.pack_into("<I", e, 12, virtual_address)           # VirtualAddress
    struct.pack_into("<I", e, 16, size_of_raw_data)          # SizeOfRawData
    struct.pack_into("<I", e, 20, pointer_to_raw_data)       # PointerToRawData
    struct.pack_into("<I", e, 24, 0)                         # PointerToRelocations
    struct.pack_into("<I", e, 28, 0)                         # PointerToLinenumbers
    struct.pack_into("<H", e, 32, 0)                         # NumberOfRelocations
    struct.pack_into("<H", e, 34, 0)                         # NumberOfLinenumbers
    struct.pack_into("<I", e, 36, characteristics)           # Characteristics
    return e

def build_export_directory(num_names, address_of_functions,
                           address_of_names, address_of_name_ordinals):
    h = bytearray(40)
    struct.pack_into("<I", h, 0, 0)                          # Characteristics
    struct.pack_into("<I", h, 4, 0)                          # TimeDateStamp
    struct.pack_into("<H", h, 8, 0)                          # MajorVersion
    struct.pack_into("<H", h, 10, 0)                         # MinorVersion
    struct.pack_into("<I", h, 12, 0)                         # Name RVA (no module name)
    struct.pack_into("<I", h, 16, num_names)                 # Base
    struct.pack_into("<I", h, 20, num_names)                 # NumberOfFunctions
    struct.pack_into("<I", h, 24, num_names)                 # NumberOfNames
    struct.pack_into("<I", h, 28, address_of_functions)      # AddressOfFunctions
    struct.pack_into("<I", h, 32, address_of_names)          # AddressOfNames
    struct.pack_into("<I", h, 36, address_of_name_ordinals)  # AddressOfNameOrdinals
    return h

def main():
    num_names = len(FORWARDERS)
    
    # .text section: just a `ret` instruction (C3) at entry point
    text_data = bytearray(TEXT_SIZE)
    text_data[0] = 0xC3  # ret
    
    # .rdata section: export directory + function address table + name table + ordinal table + forwarder strings
    # Layout within .rdata:
    #   0x000-0x03F: Export Directory (40 bytes)
    #   0x040-0x040+num_names*4: AddressOfFunctions (array of RVAs)
    #   0x040+num_names*4-...: AddressOfNames (array of RVAs)
    #   ...: AddressOfNameOrdinals (array of WORDs)
    #   ...: Forwarder strings (null-terminated ASCII)
    #   ...: Export name strings (null-terminated ASCII)
    
    rdata = bytearray(RDATA_SIZE)
    exp_dir_off = 0x000
    exp_dir_size = 40
    
    # AddressOfFunctions: array of RVAs (forwarder RVAs point into .rdata)
    func_table_off = exp_dir_off + exp_dir_size
    # AddressOfNames: array of RVAs pointing to name strings
    name_table_off = func_table_off + num_names * 4
    # AddressOfNameOrdinals: array of WORDs
    ordinal_table_off = name_table_off + num_names * 4
    # Strings start after ordinal table
    str_off = ordinal_table_off + num_names * 2
    
    # Build forwarder strings and name strings
    func_rvas = []
    name_rvas = []
    ordinals = []
    
    cur_str = str_off
    for i, (name, forwarder) in enumerate(FORWARDERS):
        # Function RVA: points to forwarder string in .rdata
        func_rva = RDATA_VA + cur_str
        func_rvas.append(func_rva)
        
        # Name RVA: points to export name string
        name_rva = RDATA_VA + cur_str + len(forwarder) + 1
        name_rvas.append(name_rva)
        
        ordinals.append(i)
        
        # Write forwarder string
        fwd_bytes = forwarder.encode("ascii") + b"\x00"
        rdata[cur_str:cur_str + len(fwd_bytes)] = fwd_bytes
        cur_str += len(fwd_bytes)
        
        # Write name string
        name_bytes = name.encode("ascii") + b"\x00"
        rdata[cur_str:cur_str + len(name_bytes)] = name_bytes
        cur_str += len(name_bytes)
    
    # Fill AddressOfFunctions (RVAs to forwarder strings)
    for i, rva in enumerate(func_rvas):
        struct.pack_into("<I", rdata, func_table_off + i * 4, rva)
    
    # Fill AddressOfNames (RVAs to name strings)
    for i, rva in enumerate(name_rvas):
        struct.pack_into("<I", rdata, name_table_off + i * 4, rva)
    
    # Fill AddressOfNameOrdinals (ordinals)
    for i, ord_val in enumerate(ordinals):
        struct.pack_into("<H", rdata, ordinal_table_off + i * 2, ord_val)
    
    # Build section table entries
    sections = []
    
    # .text section
    text_raw_size = ((TEXT_SIZE + 0x1FF) & ~0x1FF)  # round up to file alignment
    sections.append(build_section_table_entry(
        b".text", TEXT_SIZE, TEXT_VA, text_raw_size, TEXT_RAW,
        IMAGE_SCN_CNT_CODE | IMAGE_SCN_MEM_EXECUTE | IMAGE_SCN_MEM_READ))
    
    # .rdata section
    rdata_raw_size = ((RDATA_SIZE + 0x1FF) & ~0x1FF)
    sections.append(build_section_table_entry(
        b".rdata", RDATA_SIZE, RDATA_VA, rdata_raw_size, RDATA_RAW,
        IMAGE_SCN_CNT_INITIALIZED_DATA | IMAGE_SCN_MEM_READ))
    
    # Assemble the PE
    pe = bytearray(IMAGE_SIZE)
    
    # DOS header
    dos = build_dos_header(NT_HEADERS_OFFSET)
    pe[0:len(dos)] = dos
    
    # PE signature
    pe[NT_HEADERS_OFFSET:NT_HEADERS_OFFSET + 4] = build_pe_signature()
    
    # COFF header
    characteristics = IMAGE_FILE_DLL | IMAGE_FILE_EXECUTABLE_IMAGE | IMAGE_FILE_LINE_NUMS_STRIPPED | IMAGE_FILE_LOCAL_SYMS_STRIPPED | IMAGE_FILE_RELOCS_STRIPPED
    coff = build_coff_header(len(sections), characteristics)
    pe[COFF_OFFSET:COFF_OFFSET + len(coff)] = coff
    
    # Optional header
    opt = build_optional_header(
        image_base=0x7FF600000000,  # NTDLL_BASE
        section_alignment=0x1000,
        file_alignment=0x200,
        size_of_code=TEXT_SIZE,
        size_of_initialized_data=RDATA_SIZE,
        address_of_entry_point=TEXT_VA,  # entry at .text start (ret)
        base_of_code=TEXT_VA,
        image_size=IMAGE_SIZE,
        headers_size=HEADERS_SIZE,
        stack_reserve_size=0x100000,
        stack_commit_size=0x1000,
        heap_reserve_size=0x100000,
        heap_commit_size=0x1000,
        number_of_rva_and_sizes=16,
    )
    pe[OPTIONAL_HEADER_OFFSET:OPTIONAL_HEADER_OFFSET + len(opt)] = opt
    
    # Section table
    for i, sec in enumerate(sections):
        pe[SECTION_TABLE_OFFSET + i * 40:SECTION_TABLE_OFFSET + i * 40 + 40] = sec
    
    # .text data
    pe[TEXT_RAW:TEXT_RAW + len(text_data)] = text_data
    
    # .rdata data
    pe[RDATA_RAW:RDATA_RAW + len(rdata)] = rdata
    
    with open(OUT, "wb") as f:
        f.write(pe[:IMAGE_SIZE])
    
    print(f"Wrote {OUT}: {IMAGE_SIZE} bytes, {num_names} forwarders")

if __name__ == "__main__":
    main()
