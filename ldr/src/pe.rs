//! PE32+ parsing and load-plan generation (M7).
//!
//! Struct offsets follow `winnt.h` IMAGE_* definitions (in-tree
//! reference: `NT/public/sdk/inc/winnt.h`) and the PE/COFF spec;
//! layout constants are asserted below. Every read is bounds-checked:
//! truncated/lying headers are `STATUS_INVALID_IMAGE_FORMAT`.

use crate::VaMem;
use mm::paging::{PageFlags, PTE_NX, PTE_PRESENT, PTE_USER, PTE_WRITE};
use ntabi::{KernelResult, NtStatus};

/// IMAGE_* constants (winnt.h values).
pub mod img {
    pub const DOS_SIGNATURE: u16 = 0x5A4D; // "MZ"
    pub const NT_SIGNATURE: u32 = 0x0000_4550; // "PE\0\0"
    pub const MACHINE_AMD64: u16 = 0x8664;
    pub const MACHINE_I386: u16 = 0x014C;
    pub const MAGIC_PE32_PLUS: u16 = 0x20B;
    pub const MAGIC_PE32: u16 = 0x10B;
    pub const DIRECTORY_EXPORT: usize = 0;
    pub const DIRECTORY_IMPORT: usize = 1;
    pub const DIRECTORY_BASERELOC: usize = 5;
    pub const DIRECTORY_TLS: usize = 9;
    pub const NUM_DIRECTORIES: usize = 16;
    pub const SCN_MEM_EXECUTE: u32 = 0x2000_0000;
    pub const SCN_MEM_READ: u32 = 0x4000_0000;
    pub const SCN_MEM_WRITE: u32 = 0x8000_0000;
    pub const REL_BASED_ABSOLUTE: u16 = 0;
    pub const REL_BASED_HIGHLOW: u16 = 3;
    pub const REL_BASED_DIR64: u16 = 10;
    pub const THUNK_ORDINAL_FLAG64: u64 = 0x8000_0000_0000_0000;
    pub const THUNK_ORDINAL_FLAG32: u32 = 0x8000_0000;
}

/// One parsed section header.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SectionInfo {
    pub name: [u8; 8],
    pub virtual_address: u32,
    pub virtual_size: u32,
    pub raw_offset: u32,
    pub raw_size: u32,
    pub characteristics: u32,
}

/// One data directory entry.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct DataDirectory {
    pub rva: u32,
    pub size: u32,
}

/// Parsed PE facts needed by the loader. Both PE32+ (x86_64,
/// `is_64 == true`) and PE32 (i386, `is_64 == false`) parse here;
/// executing 32-bit code remains a caller/kernel concern (this
/// kernel has no WoW64 thunking ÃƒÆ’Ã†â€™Ãƒâ€ Ã¢â‚¬â„¢ÃƒÆ’Ã¢â‚¬Â ÃƒÂ¢Ã¢â€šÂ¬Ã¢â€žÂ¢ÃƒÆ’Ã†â€™ÃƒÂ¢Ã¢â€šÂ¬Ã…Â¡ÃƒÆ’Ã¢â‚¬Å¡Ãƒâ€šÃ‚Â¢ÃƒÆ’Ã†â€™Ãƒâ€ Ã¢â‚¬â„¢ÃƒÆ’Ã¢â‚¬Å¡Ãƒâ€šÃ‚Â¢ÃƒÆ’Ã†â€™Ãƒâ€šÃ‚Â¢ÃƒÆ’Ã‚Â¢ÃƒÂ¢Ã¢â€šÂ¬Ã…Â¡Ãƒâ€šÃ‚Â¬ÃƒÆ’Ã¢â‚¬Â¦Ãƒâ€šÃ‚Â¡ÃƒÆ’Ã†â€™ÃƒÂ¢Ã¢â€šÂ¬Ã…Â¡ÃƒÆ’Ã¢â‚¬Å¡Ãƒâ€šÃ‚Â¬ÃƒÆ’Ã†â€™Ãƒâ€ Ã¢â‚¬â„¢ÃƒÆ’Ã¢â‚¬Å¡Ãƒâ€šÃ‚Â¢ÃƒÆ’Ã†â€™Ãƒâ€šÃ‚Â¢ÃƒÆ’Ã‚Â¢ÃƒÂ¢Ã¢â‚¬Å¡Ã‚Â¬Ãƒâ€¦Ã‚Â¡ÃƒÆ’Ã¢â‚¬Å¡Ãƒâ€šÃ‚Â¬ÃƒÆ’Ã†â€™ÃƒÂ¢Ã¢â€šÂ¬Ã…Â¡ÃƒÆ’Ã¢â‚¬Å¡Ãƒâ€šÃ‚Â the kernel launch path rejects
/// `!is_64` images cleanly instead of jumping into them).
#[derive(Clone, Copy, Debug)]
pub struct PeInfo {
    pub is_64: bool,
    pub machine: u16,
    pub image_base: u64,
    pub entry_rva: u32,
    pub size_of_image: u32,
    pub size_of_headers: u32,
    pub section_alignment: u32,
    pub file_alignment: u32,
    pub subsystem: u16,
    pub dll_characteristics: u16,
    pub sections: [SectionInfo; 32],
    pub section_count: usize,
    pub directories: [DataDirectory; img::NUM_DIRECTORIES],
}

/// One loadable segment in the plan (VA offsets relative to base).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct LoadSegment {
    pub va_offset: u64,
    pub file_offset: u64,
    pub file_size: u64,
    pub mem_size: u64,
    pub flags: PageFlags,
}

/// A validated mapping plan for one image.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct LoadPlan {
    pub entry_va: u64,
    pub image_base: u64,
    pub image_size: u64,
    pub segments: [LoadSegment; 32],
    pub segment_count: usize,
}

fn err() -> NtStatus {
    NtStatus::INVALID_IMAGE_FORMAT
}

fn u16_at(b: &[u8], off: usize) -> KernelResult<u16> {
    let s = b.get(off..off + 2).ok_or_else(err)?;
    Ok(u16::from_le_bytes([s[0], s[1]]))
}
fn u32_at(b: &[u8], off: usize) -> KernelResult<u32> {
    let s = b.get(off..off + 4).ok_or_else(err)?;
    Ok(u32::from_le_bytes([s[0], s[1], s[2], s[3]]))
}
fn u64_at(b: &[u8], off: usize) -> KernelResult<u64> {
    let s = b.get(off..off + 8).ok_or_else(err)?;
    Ok(u64::from_le_bytes([
        s[0], s[1], s[2], s[3], s[4], s[5], s[6], s[7],
    ]))
}

/// Map section characteristics to page flags under strict W^X.
/// RWX sections are rejected (no audited exception in the image path).
pub fn section_protection(characteristics: u32) -> KernelResult<PageFlags> {
    section_protection_ex(characteristics, false)
}

/// Map section characteristics to page flags; when `allow_rwx` is true
/// (legacy PE32/WOW64 compat binaries such as retail Win32 games),
/// RWX sections are mapped RWX instead of failing `INVALID_IMAGE_FORMAT`.
pub fn section_protection_ex(characteristics: u32, allow_rwx: bool) -> KernelResult<PageFlags> {
    let exec = characteristics & img::SCN_MEM_EXECUTE != 0;
    let write = characteristics & img::SCN_MEM_WRITE != 0;
    if exec && write {
        if allow_rwx {
            return Ok(PageFlags(PTE_PRESENT | PTE_WRITE | PTE_USER));
        }
        return Err(err());
    }
    Ok(if exec {
        PageFlags::user_code()
    } else if write {
        PageFlags::user_data()
    } else {
        PageFlags(PTE_PRESENT | PTE_USER | PTE_NX)
    })
}

/// Parse and validate PE32+/PE32 headers from file bytes. The
/// (machine, magic) pair must agree: AMD64ÃƒÆ’Ã†â€™Ãƒâ€ Ã¢â‚¬â„¢ÃƒÆ’Ã¢â‚¬Â ÃƒÂ¢Ã¢â€šÂ¬Ã¢â€žÂ¢ÃƒÆ’Ã†â€™ÃƒÂ¢Ã¢â€šÂ¬Ã…Â¡ÃƒÆ’Ã¢â‚¬Å¡Ãƒâ€šÃ‚Â¢ÃƒÆ’Ã†â€™Ãƒâ€ Ã¢â‚¬â„¢ÃƒÆ’Ã¢â‚¬Å¡Ãƒâ€šÃ‚Â¢ÃƒÆ’Ã†â€™Ãƒâ€šÃ‚Â¢ÃƒÆ’Ã‚Â¢ÃƒÂ¢Ã¢â‚¬Å¡Ã‚Â¬Ãƒâ€¦Ã‚Â¡ÃƒÆ’Ã¢â‚¬Å¡Ãƒâ€šÃ‚Â¬ÃƒÆ’Ã†â€™ÃƒÂ¢Ã¢â€šÂ¬Ã…Â¡ÃƒÆ’Ã¢â‚¬Å¡Ãƒâ€šÃ‚Â ÃƒÆ’Ã†â€™Ãƒâ€ Ã¢â‚¬â„¢ÃƒÆ’Ã¢â‚¬Å¡Ãƒâ€šÃ‚Â¢ÃƒÆ’Ã†â€™Ãƒâ€šÃ‚Â¢ÃƒÆ’Ã‚Â¢ÃƒÂ¢Ã¢â‚¬Å¡Ã‚Â¬Ãƒâ€¦Ã‚Â¡ÃƒÆ’Ã¢â‚¬Å¡Ãƒâ€šÃ‚Â¬ÃƒÆ’Ã†â€™ÃƒÂ¢Ã¢â€šÂ¬Ã…Â¡ÃƒÆ’Ã¢â‚¬Å¡Ãƒâ€šÃ‚ÂPE32+, I386ÃƒÆ’Ã†â€™Ãƒâ€ Ã¢â‚¬â„¢ÃƒÆ’Ã¢â‚¬Â ÃƒÂ¢Ã¢â€šÂ¬Ã¢â€žÂ¢ÃƒÆ’Ã†â€™ÃƒÂ¢Ã¢â€šÂ¬Ã…Â¡ÃƒÆ’Ã¢â‚¬Å¡Ãƒâ€šÃ‚Â¢ÃƒÆ’Ã†â€™Ãƒâ€ Ã¢â‚¬â„¢ÃƒÆ’Ã¢â‚¬Å¡Ãƒâ€šÃ‚Â¢ÃƒÆ’Ã†â€™Ãƒâ€šÃ‚Â¢ÃƒÆ’Ã‚Â¢ÃƒÂ¢Ã¢â‚¬Å¡Ã‚Â¬Ãƒâ€¦Ã‚Â¡ÃƒÆ’Ã¢â‚¬Å¡Ãƒâ€šÃ‚Â¬ÃƒÆ’Ã†â€™ÃƒÂ¢Ã¢â€šÂ¬Ã…Â¡ÃƒÆ’Ã¢â‚¬Å¡Ãƒâ€šÃ‚Â ÃƒÆ’Ã†â€™Ãƒâ€ Ã¢â‚¬â„¢ÃƒÆ’Ã¢â‚¬Å¡Ãƒâ€šÃ‚Â¢ÃƒÆ’Ã†â€™Ãƒâ€šÃ‚Â¢ÃƒÆ’Ã‚Â¢ÃƒÂ¢Ã¢â‚¬Å¡Ã‚Â¬Ãƒâ€¦Ã‚Â¡ÃƒÆ’Ã¢â‚¬Å¡Ãƒâ€šÃ‚Â¬ÃƒÆ’Ã†â€™ÃƒÂ¢Ã¢â€šÂ¬Ã…Â¡ÃƒÆ’Ã¢â‚¬Å¡Ãƒâ€šÃ‚ÂPE32 ÃƒÆ’Ã†â€™Ãƒâ€ Ã¢â‚¬â„¢ÃƒÆ’Ã¢â‚¬Â ÃƒÂ¢Ã¢â€šÂ¬Ã¢â€žÂ¢ÃƒÆ’Ã†â€™ÃƒÂ¢Ã¢â€šÂ¬Ã…Â¡ÃƒÆ’Ã¢â‚¬Å¡Ãƒâ€šÃ‚Â¢ÃƒÆ’Ã†â€™Ãƒâ€ Ã¢â‚¬â„¢ÃƒÆ’Ã¢â‚¬Å¡Ãƒâ€šÃ‚Â¢ÃƒÆ’Ã†â€™Ãƒâ€šÃ‚Â¢ÃƒÆ’Ã‚Â¢ÃƒÂ¢Ã¢â€šÂ¬Ã…Â¡Ãƒâ€šÃ‚Â¬ÃƒÆ’Ã¢â‚¬Â¦Ãƒâ€šÃ‚Â¡ÃƒÆ’Ã†â€™ÃƒÂ¢Ã¢â€šÂ¬Ã…Â¡ÃƒÆ’Ã¢â‚¬Å¡Ãƒâ€šÃ‚Â¬ÃƒÆ’Ã†â€™Ãƒâ€ Ã¢â‚¬â„¢ÃƒÆ’Ã¢â‚¬Å¡Ãƒâ€šÃ‚Â¢ÃƒÆ’Ã†â€™Ãƒâ€šÃ‚Â¢ÃƒÆ’Ã‚Â¢ÃƒÂ¢Ã¢â‚¬Å¡Ã‚Â¬Ãƒâ€¦Ã‚Â¡ÃƒÆ’Ã¢â‚¬Å¡Ãƒâ€šÃ‚Â¬ÃƒÆ’Ã†â€™ÃƒÂ¢Ã¢â€šÂ¬Ã…Â¡ÃƒÆ’Ã¢â‚¬Å¡Ãƒâ€šÃ‚Â
/// mismatched pairs are `STATUS_INVALID_IMAGE_FORMAT`.
pub fn parse_pe(bytes: &[u8]) -> KernelResult<PeInfo> {
    parse_pe_with_len(bytes, bytes.len() as u64)
}

/// Parse PE32+/PE32 headers from a header prefix slice (`hdr_bytes`),
/// validating section raw-data ranges against the full `file_len` so
/// streaming loaders can handle >100 MiB binaries without buffering the
/// entire file in the kernel heap.
pub fn parse_pe_streaming(hdr_bytes: &[u8], file_len: u64) -> KernelResult<PeInfo> {
    parse_pe_with_len(hdr_bytes, file_len)
}

fn parse_pe_with_len(bytes: &[u8], file_len: u64) -> KernelResult<PeInfo> {
    if bytes.len() < 64 || u16_at(bytes, 0)? != img::DOS_SIGNATURE {
        return Err(err());
    }
    let nt_off = u32_at(bytes, 0x3C)? as usize;
    if nt_off + 24 > bytes.len() || u32_at(bytes, nt_off)? != img::NT_SIGNATURE {
        return Err(err());
    }
    let file_hdr = nt_off + 4;
    let machine = u16_at(bytes, file_hdr)?;
    let section_count = u16_at(bytes, file_hdr + 2)? as usize;
    let opt_size = u16_at(bytes, file_hdr + 16)? as usize;
    if section_count == 0 || section_count > 32 {
        return Err(err());
    }
    let opt = file_hdr + 20;
    if opt + opt_size > bytes.len() {
        return Err(err());
    }
    // Optional-header magic selects the layout (winnt.h):
    // PE32+ has ImageBase u64@24, NumberOfRvaAndSizes@108,
    // DataDirectory@112; PE32 has BaseOfData@24, ImageBase
    // u32@28, NumberOfRvaAndSizes@92, DataDirectory@96. Entry,
    // alignments, sizes, subsystem and dll_characteristics sit
    // at identical offsets in both.
    let is_64 = match (u16_at(bytes, opt)?, machine) {
        (img::MAGIC_PE32_PLUS, img::MACHINE_AMD64) => true,
        (img::MAGIC_PE32, img::MACHINE_I386) => false,
        _ => return Err(err()),
    };
    let entry_rva = u32_at(bytes, opt + 16)?;
    let (image_base, num_dirs, dir_base) = if is_64 {
        (
            u64_at(bytes, opt + 24)?,
            u32_at(bytes, opt + 108)? as usize,
            opt + 112,
        )
    } else {
        (
            u32_at(bytes, opt + 28)? as u64,
            u32_at(bytes, opt + 92)? as usize,
            opt + 96,
        )
    };
    let section_alignment = u32_at(bytes, opt + 32)?;
    let file_alignment = u32_at(bytes, opt + 36)?;
    let size_of_image = u32_at(bytes, opt + 56)?;
    let size_of_headers = u32_at(bytes, opt + 60)?;
    let subsystem = u16_at(bytes, opt + 68)?;
    let dll_characteristics = u16_at(bytes, opt + 70)?;
    if !section_alignment.is_power_of_two()
        || !file_alignment.is_power_of_two()
        || size_of_image == 0
        || size_of_headers == 0
        || size_of_headers > size_of_image
        || (size_of_headers as usize) > bytes.len()
        || num_dirs > img::NUM_DIRECTORIES
    {
        return Err(err());
    }
    let mut directories = [DataDirectory::default(); img::NUM_DIRECTORIES];
    for i in 0..num_dirs {
        directories[i] = DataDirectory {
            rva: u32_at(bytes, dir_base + i * 8)?,
            size: u32_at(bytes, dir_base + i * 8 + 4)?,
        };
    }
    let sect_off = opt + opt_size;
    if sect_off + section_count * 40 > bytes.len() {
        return Err(err());
    }
    let mut sections = [SectionInfo {
        name: [0; 8],
        virtual_address: 0,
        virtual_size: 0,
        raw_offset: 0,
        raw_size: 0,
        characteristics: 0,
    }; 32];
    for i in 0..section_count {
        let o = sect_off + i * 40;
        let mut name = [0u8; 8];
        name.copy_from_slice(&bytes[o..o + 8]);
        let s = SectionInfo {
            name,
            virtual_size: u32_at(bytes, o + 8)?,
            virtual_address: u32_at(bytes, o + 12)?,
            raw_size: u32_at(bytes, o + 16)?,
            raw_offset: u32_at(bytes, o + 20)?,
            characteristics: u32_at(bytes, o + 36)?,
        };
        // Raw data must lie inside the file (when present).
        if s.raw_size > 0 {
            let end = s.raw_offset.checked_add(s.raw_size).ok_or_else(err)? as u64;
            if end > file_len {
                return Err(err());
            }
        }
        // Virtual range must lie inside the image.
        let vend = s
            .virtual_address
            .checked_add(s.virtual_size.max(s.raw_size))
            .ok_or_else(err)?;
        if vend > size_of_image {
            return Err(err());
        }
        sections[i] = s;
    }
    Ok(PeInfo {
        is_64,
        machine,
        image_base,
        entry_rva,
        size_of_image,
        size_of_headers,
        section_alignment,
        file_alignment,
        subsystem,
        dll_characteristics,
        sections,
        section_count,
        directories,
    })
}

/// Translate an RVA to a file offset (headers identity-mapped).
pub fn rva_to_offset(info: &PeInfo, rva: u64) -> KernelResult<u64> {
    if rva < info.size_of_headers as u64 {
        return Ok(rva);
    }
    for s in &info.sections[..info.section_count] {
        let start = s.virtual_address as u64;
        let span = core::cmp::max(s.virtual_size, s.raw_size) as u64;
        if rva >= start && rva < start + span {
            let delta = rva - start;
            if delta >= s.raw_size as u64 {
                return Err(err()); // in bss tail: no file backing
            }
            return Ok(s.raw_offset as u64 + delta);
        }
    }
    Err(err())
}

/// Build the mapping plan, enforcing W^X and non-overlap.
pub fn load_plan(info: &PeInfo) -> KernelResult<LoadPlan> {
    load_plan_ex(info, false)
}

/// Build the mapping plan; when `allow_rwx` is true, RWX sections are
/// permitted for legacy PE32/WOW64 compat binaries.
pub fn load_plan_ex(info: &PeInfo, allow_rwx: bool) -> KernelResult<LoadPlan> {
    let mut segments = [LoadSegment {
        va_offset: 0,
        file_offset: 0,
        file_size: 0,
        mem_size: 0,
        flags: PageFlags(0),
    }; 32];
    let mut count = 0usize;
    let mut prev_end: u32 = 0;
    // Sections should already be VA-sorted in well-formed images;
    // enforce it (insertion sort on a copy, count ÃƒÆ’Ã†â€™Ãƒâ€ Ã¢â‚¬â„¢ÃƒÆ’Ã¢â‚¬Â ÃƒÂ¢Ã¢â€šÂ¬Ã¢â€žÂ¢ÃƒÆ’Ã†â€™ÃƒÂ¢Ã¢â€šÂ¬Ã…Â¡ÃƒÆ’Ã¢â‚¬Å¡Ãƒâ€šÃ‚Â¢ÃƒÆ’Ã†â€™Ãƒâ€ Ã¢â‚¬â„¢ÃƒÆ’Ã¢â‚¬Å¡Ãƒâ€šÃ‚Â¢ÃƒÆ’Ã†â€™Ãƒâ€šÃ‚Â¢ÃƒÆ’Ã‚Â¢ÃƒÂ¢Ã¢â‚¬Å¡Ã‚Â¬Ãƒâ€¦Ã‚Â¡ÃƒÆ’Ã¢â‚¬Å¡Ãƒâ€šÃ‚Â¬ÃƒÆ’Ã†â€™ÃƒÂ¢Ã¢â€šÂ¬Ã…Â¡ÃƒÆ’Ã¢â‚¬Å¡Ãƒâ€šÃ‚Â°ÃƒÆ’Ã†â€™Ãƒâ€ Ã¢â‚¬â„¢ÃƒÆ’Ã‚Â¢ÃƒÂ¢Ã¢â‚¬Å¡Ã‚Â¬Ãƒâ€¦Ã‚Â¡ÃƒÆ’Ã†â€™ÃƒÂ¢Ã¢â€šÂ¬Ã…Â¡ÃƒÆ’Ã¢â‚¬Å¡Ãƒâ€šÃ‚Â¤ 32).
    let mut sorted = [SectionInfo {
        name: [0; 8],
        virtual_address: 0,
        virtual_size: 0,
        raw_offset: 0,
        raw_size: 0,
        characteristics: 0,
    }; 32];
    sorted[..info.section_count].copy_from_slice(&info.sections[..info.section_count]);
    for i in 1..info.section_count {
        let mut j = i;
        while j > 0 && sorted[j - 1].virtual_address > sorted[j].virtual_address {
            sorted.swap(j - 1, j);
            j -= 1;
        }
    }
    for s in sorted[..info.section_count].iter() {
        if s.virtual_address < prev_end {
            return Err(err()); // overlapping sections
        }
        let mem_size = core::cmp::max(s.virtual_size, s.raw_size) as u64;
        if mem_size == 0 {
            continue;
        }
        prev_end = s.virtual_address + mem_size as u32;
        segments[count] = LoadSegment {
            va_offset: s.virtual_address as u64,
            file_offset: s.raw_offset as u64,
            file_size: s.raw_size as u64,
            mem_size,
            flags: section_protection_ex(s.characteristics, allow_rwx)?,
        };
        count += 1;
    }
    if info.entry_rva != 0 && info.entry_rva >= info.size_of_image {
        return Err(err());
    }
    Ok(LoadPlan {
        entry_va: info.image_base + info.entry_rva as u64,
        image_base: info.image_base,
        image_size: info.size_of_image as u64,
        segments,
        segment_count: count,
    })
}

fn read_u64_va<M: VaMem>(mem: &mut M, va: u64) -> KernelResult<u64> {
    let mut buf = [0u8; 8];
    mem.read(va, &mut buf)?;
    Ok(u64::from_le_bytes(buf))
}
fn read_u32_va<M: VaMem>(mem: &mut M, va: u64) -> KernelResult<u32> {
    let mut buf = [0u8; 4];
    mem.read(va, &mut buf)?;
    Ok(u32::from_le_bytes(buf))
}
fn read_u16_va<M: VaMem>(mem: &mut M, va: u64) -> KernelResult<u16> {
    let mut buf = [0u8; 2];
    mem.read(va, &mut buf)?;
    Ok(u16::from_le_bytes(buf))
}

/// Read a NUL-terminated ASCII string at `va` (bounded).
fn read_cstring<M: VaMem>(mem: &mut M, va: u64, out: &mut [u8]) -> KernelResult<usize> {
    let mut n = 0usize;
    loop {
        if n >= out.len() {
            return Err(err());
        }
        let mut b = [0u8; 1];
        mem.read(va + n as u64, &mut b)?;
        if b[0] == 0 {
            return Ok(n);
        }
        if !(0x20..=0x7E).contains(&b[0]) {
            return Err(err());
        }
        out[n] = b[0];
        n += 1;
    }
}

/// Apply DIR64 base relocations for `delta = actual_base - preferred`.
/// Returns the number of relocations applied.
pub fn apply_relocations<M: VaMem>(
    mem: &mut M,
    image_base: u64,
    reloc_dir: DataDirectory,
    delta: i64,
) -> KernelResult<usize> {
    if reloc_dir.rva == 0 || reloc_dir.size == 0 {
        return Ok(0);
    }
    if delta == 0 {
        return Ok(0);
    }
    let mut applied = 0usize;
    let mut cursor = image_base + reloc_dir.rva as u64;
    let limit = cursor + reloc_dir.size as u64;
    while cursor + 8 <= limit {
        let page_rva = read_u32_va(mem, cursor)?;
        let block_size = read_u32_va(mem, cursor + 4)? as u64;
        if block_size < 8 || (block_size - 8) % 2 != 0 || cursor + block_size > limit + 8 {
            return Err(err());
        }
        let entries = ((block_size - 8) / 2) as usize;
        let mut e_off: u64 = 8;
        for _ in 0..entries {
            let entry = read_u16_va(mem, cursor + e_off)?;
            e_off += 2;
            let kind = entry >> 12;
            let offset = (entry & 0xFFF) as u64;
            match kind {
                img::REL_BASED_ABSOLUTE => {}
                img::REL_BASED_DIR64 => {
                    let target = image_base + page_rva as u64 + offset;
                    let value = read_u64_va(mem, target)?;
                    let new = value.wrapping_add(delta as u64);
                    mem.write(target, &new.to_le_bytes())?;
                    applied += 1;
                }
                img::REL_BASED_HIGHLOW => {
                    // 32-bit absolute fixup (PE32 images; also valid
                    // in PE32+). Delta truncates to 32 bits.
                    let target = image_base + page_rva as u64 + offset;
                    let value = read_u32_va(mem, target)?;
                    let new = value.wrapping_add(delta as u32);
                    mem.write(target, &new.to_le_bytes())?;
                    applied += 1;
                }
                _ => return Err(err()), // other kinds unsupported
            }
        }
        cursor += block_size;
    }
    Ok(applied)
}

/// An import to resolve.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ImportRef {
    Name([u8; 128], usize),
    Ordinal(u16),
}

/// Resolve the import directory (PE32+ form), writing function
/// addresses into each IAT. See [`resolve_imports_ex`].
pub fn resolve_imports<M: VaMem, F: FnMut(&str, ImportRef) -> KernelResult<u64> + ?Sized>(
    mem: &mut M,
    image_base: u64,
    import_dir: DataDirectory,
    resolver: &mut F,
) -> KernelResult<usize> {
    resolve_imports_ex(mem, image_base, import_dir, resolver, true)
}

/// Resolve the import directory, writing function addresses into
/// each IAT. `resolver(dll_name, import)` maps names/ordinals to
/// addresses (dll name is ASCII from the descriptor's Name field).
/// `is_64` selects thunk width (8-byte PE32+ / 4-byte PE32); for
/// 32-bit IATs a resolver address above `u32::MAX` is
/// `STATUS_NOT_SUPPORTED` (never silently truncated). Descriptor
/// and thunk walks are capped (512 / 4096) so corrupt images fail
/// closed instead of spinning.
pub fn resolve_imports_ex<M: VaMem, F: FnMut(&str, ImportRef) -> KernelResult<u64> + ?Sized>(
    mem: &mut M,
    image_base: u64,
    import_dir: DataDirectory,
    resolver: &mut F,
    is_64: bool,
) -> KernelResult<usize> {
    if import_dir.rva == 0 {
        return Ok(0);
    }
    let stride: u64 = if is_64 { 8 } else { 4 };
    let mut resolved = 0usize;
    let mut desc_va = image_base + import_dir.rva as u64;
    let mut desc_count = 0usize;
    loop {
        desc_count += 1;
        if desc_count > 512 {
            return Err(err());
        }
        let mut raw = [0u8; 20];
        mem.read(desc_va, &mut raw)?;
        let original_first_thunk = u32::from_le_bytes(raw[0..4].try_into().unwrap());
        let name_rva = u32::from_le_bytes(raw[12..16].try_into().unwrap());
        let first_thunk = u32::from_le_bytes(raw[16..20].try_into().unwrap());
        if original_first_thunk == 0 && first_thunk == 0 {
            break;
        }
        let mut dll_name_buf = [0u8; 128];
        let dll_len = read_cstring(mem, image_base + name_rva as u64, &mut dll_name_buf)?;
        let dll_name = core::str::from_utf8(&dll_name_buf[..dll_len]).map_err(|_| err())?;
        let thunk_rva = if original_first_thunk != 0 {
            original_first_thunk
        } else {
            first_thunk
        };
        let mut i: u64 = 0;
        loop {
            let thunk_va = image_base + thunk_rva as u64 + i * stride;
            let value = if is_64 {
                read_u64_va(mem, thunk_va)?
            } else {
                read_u32_va(mem, thunk_va)? as u64
            };
            if value == 0 {
                break;
            }
            let is_ordinal = if is_64 {
                value & img::THUNK_ORDINAL_FLAG64 != 0
            } else {
                (value as u32) & img::THUNK_ORDINAL_FLAG32 != 0
            };
            let imp = if is_ordinal {
                ImportRef::Ordinal((value & 0xFFFF) as u16)
            } else {
                let hn_va = image_base + (value as u32) as u64;
                let mut name_buf = [0u8; 130];
                let name_len = read_cstring(mem, hn_va + 2, &mut name_buf[..128])?;
                let mut name = [0u8; 128];
                name[..name_len].copy_from_slice(&name_buf[..name_len]);
                ImportRef::Name(name, name_len)
            };
            let addr = resolver(dll_name, imp)?;
            let iat_va = image_base + first_thunk as u64 + i * stride;
            if is_64 {
                mem.write(iat_va, &addr.to_le_bytes())?;
            } else {
                let addr32 = addr as u32;
                if addr32 as u64 != addr {
                    return Err(NtStatus::NOT_SUPPORTED);
                }
                mem.write(iat_va, &addr32.to_le_bytes())?;
            }
            resolved += 1;
            i += 1;
            if i > 4096 {
                return Err(err()); // runaway thunk table
            }
        }
        desc_va += 20;
    }
    Ok(resolved)
}

/// Find an exported function VA by name (binary search over the name
/// table). Forwarder exports return `STATUS_NOT_SUPPORTED`.
pub fn find_export<M: VaMem>(
    mem: &mut M,
    image_base: u64,
    export_dir: DataDirectory,
    name: &str,
) -> KernelResult<Option<u64>> {
    if export_dir.rva == 0 {
        return Ok(None);
    }
    let dir_va = image_base + export_dir.rva as u64;
    let num_names = read_u32_va(mem, dir_va + 24)? as usize;
    let addr_funcs = read_u32_va(mem, dir_va + 28)?;
    let addr_names = read_u32_va(mem, dir_va + 32)?;
    let addr_ordinals = read_u32_va(mem, dir_va + 36)?;
    let (mut lo, mut hi) = (0usize, num_names);
    while lo < hi {
        let mid = lo + (hi - lo) / 2;
        let name_rva = read_u32_va(mem, image_base + addr_names as u64 + mid as u64 * 4)?;
        let mut buf = [0u8; 256];
        let len = read_cstring(mem, image_base + name_rva as u64, &mut buf)?;
        let candidate = core::str::from_utf8(&buf[..len]).map_err(|_| err())?;
        match candidate.cmp(name) {
            core::cmp::Ordering::Less => lo = mid + 1,
            core::cmp::Ordering::Greater => hi = mid,
            core::cmp::Ordering::Equal => {
                let ord =
                    read_u16_va(mem, image_base + addr_ordinals as u64 + mid as u64 * 2)? as u64;
                let func_rva = read_u32_va(mem, image_base + addr_funcs as u64 + ord * 4)? as u64;
                // Forwarder: RVA points back into the export directory.
                if func_rva >= export_dir.rva as u64
                    && func_rva < export_dir.rva as u64 + export_dir.size as u64
                {
                    return Err(NtStatus::NOT_SUPPORTED);
                }
                return Ok(Some(image_base + func_rva));
            }
        }
    }
    Ok(None)
}

/// Resolve an ordinal-only import against an export directory:
/// `AddressOfFunctions[ordinal - Base]`. Names are not involved.
/// Out-of-range ordinals, ordinal-below-Base and forwarded exports
/// (RVA inside the export directory) fail closed.
pub fn find_export_ordinal<M: VaMem>(
    mem: &mut M,
    image_base: u64,
    export_dir: DataDirectory,
    ordinal: u16,
) -> KernelResult<Option<u64>> {
    if export_dir.rva == 0 {
        return Ok(None);
    }
    let dir_va = image_base + export_dir.rva as u64;
    let base_ord = read_u32_va(mem, dir_va + 16)? as u64;
    let num_funcs = read_u32_va(mem, dir_va + 20)? as u64;
    let addr_funcs = read_u32_va(mem, dir_va + 28)? as u64;
    let ord = ordinal as u64;
    if ord < base_ord || ord >= base_ord + num_funcs {
        return Ok(None);
    }
    let func_rva = read_u32_va(mem, image_base + addr_funcs + (ord - base_ord) * 4)? as u64;
    if func_rva == 0 {
        return Ok(None); // ordinal slot present but not exported
    }
    if func_rva >= export_dir.rva as u64
        && func_rva < export_dir.rva as u64 + export_dir.size as u64
    {
        return Err(NtStatus::NOT_SUPPORTED); // forwarder string, not code
    }
    Ok(Some(image_base + func_rva))
}

/// List TLS callback VAs (execution is the M7.2 trampoline's job;
/// M7.1 parses/validates and the kernel logs the count). PE32+
/// form; see [`tls_callbacks_ex`].
pub fn tls_callbacks<M: VaMem>(
    mem: &mut M,
    image_base: u64,
    tls_dir: DataDirectory,
) -> KernelResult<([u64; 16], usize)> {
    tls_callbacks_ex(mem, image_base, tls_dir, true)
}

/// List TLS callback VAs for either image kind. PE32+:
/// IMAGE_TLS_DIRECTORY64 AddressOfCallBacks u64@24, u64 entries.
/// PE32: IMAGE_TLS_DIRECTORY32 AddressOfCallBacks u32@12, u32
/// entries (zero-extended).
pub fn tls_callbacks_ex<M: VaMem>(
    mem: &mut M,
    image_base: u64,
    tls_dir: DataDirectory,
    is_64: bool,
) -> KernelResult<([u64; 16], usize)> {
    let mut out = [0u64; 16];
    if tls_dir.rva == 0 {
        return Ok((out, 0));
    }
    let dir_va = image_base + tls_dir.rva as u64;
    let (callbacks_va, stride) = if is_64 {
        (read_u64_va(mem, dir_va + 24)?, 8u64)
    } else {
        (read_u32_va(mem, dir_va + 12)? as u64, 4u64)
    };
    if callbacks_va == 0 {
        return Ok((out, 0));
    }
    let mut count = 0usize;
    loop {
        let cb = if is_64 {
            read_u64_va(mem, callbacks_va + count as u64 * stride)?
        } else {
            read_u32_va(mem, callbacks_va + count as u64 * stride)? as u64
        };
        if cb == 0 {
            break;
        }
        if count >= out.len() {
            return Err(NtStatus::BUFFER_TOO_SMALL);
        }
        out[count] = cb;
        count += 1;
    }
    Ok((out, count))
}

/// Build a user-mode call trampoline: for each `(target, hinst,
/// reason)` emit a Win64 call (`rcx=hinst, rdx=reason, r8=r9=0`),
/// then `jmp final_jump`. This is how the loader runs TLS callbacks
/// and DLL entry points before jumping to the exe entry (they
/// `ret` back into the trampoline). Returns bytes written.
/// Static TLS template for one loaded image (M2): the loader
/// copies `[template_va, template_va + size)` into a fresh
/// per-thread block and publishes the block VA in
/// `TEB.TlsSlots[index]`; `index_va` (the image's `_tls_index`
/// cell, `AddressOfIndex`) is written by the kernel loader.
/// PE32+ IMAGE_TLS_DIRECTORY64: StartAddressOfRawData@0,
/// EndAddressOfRawData@8, AddressOfIndex@16, Characteristics@24.
/// PE32 form: u32 fields @0/@4/@8, Characteristics@12.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TlsInfo {
    pub template_va: u64,
    pub size: u32,
    pub align: u32,
    pub index_va: u64,
}

/// Parse the TLS data directory for a mapped image. Returns
/// `None` when the image has no TLS directory (the common case
/// for the M2 shim DLLs).
pub fn tls_info_ex<M: VaMem>(
    mem: &mut M,
    image_base: u64,
    tls_dir: DataDirectory,
    is_64: bool,
) -> KernelResult<Option<TlsInfo>> {
    if tls_dir.rva == 0 {
        return Ok(None);
    }
    let dir_va = image_base + tls_dir.rva as u64;
    // Characteristics is the LAST field: +32 (PE32+), +16 (PE32).
    // (+24/+12 are AddressOfCallBacks, not Characteristics.)
    let (start, end, index_va, characteristics) = if is_64 {
        (
            read_u64_va(mem, dir_va)?,
            read_u64_va(mem, dir_va + 8)?,
            read_u64_va(mem, dir_va + 16)?,
            read_u32_va(mem, dir_va + 32)?,
        )
    } else {
        (
            read_u32_va(mem, dir_va)? as u64,
            read_u32_va(mem, dir_va + 4)? as u64,
            read_u32_va(mem, dir_va + 8)? as u64,
            read_u32_va(mem, dir_va + 16)?,
        )
    };
    if end <= start || index_va == 0 {
        return Err(NtStatus::INVALID_IMAGE_FORMAT);
    }
    // Characteristics low word is the alignment; 0 means the
    // default (8) — common for rustc-produced TLS directories.
    let align = characteristics & 0x00FF_FFFF;
    let align = if align == 0 { 8 } else { align };
    if !align.is_power_of_two() {
        return Err(NtStatus::INVALID_IMAGE_FORMAT);
    }
    Ok(Some(TlsInfo {
        template_va: start,
        size: (end - start) as u32,
        align,
        index_va,
    }))
}

pub fn build_call_trampoline(
    out: &mut [u8],
    calls: &[(u64, u64, u64)],
    final_jump: u64,
) -> KernelResult<usize> {
    let mut n = 0usize;
    let mut emit = |out: &mut [u8], n: &mut usize, bytes: &[u8]| -> KernelResult<()> {
        if *n + bytes.len() > out.len() {
            return Err(NtStatus::BUFFER_TOO_SMALL);
        }
        out[*n..*n + bytes.len()].copy_from_slice(bytes);
        *n += bytes.len();
        Ok(())
    };
    for &(target, hinst, reason) in calls {
        emit(out, &mut n, &[0x48, 0xB8])?; // mov rax, imm64
        emit(out, &mut n, &target.to_le_bytes())?;
        emit(out, &mut n, &[0x48, 0xB9])?; // mov rcx, imm64
        emit(out, &mut n, &hinst.to_le_bytes())?;
        emit(out, &mut n, &[0xBA])?; // mov edx, imm32
        emit(out, &mut n, &(reason as u32).to_le_bytes())?;
        emit(out, &mut n, &[0x45, 0x33, 0xC0])?; // xor r8d,r8d
        emit(out, &mut n, &[0x45, 0x33, 0xC9])?; // xor r9d,r9d
        emit(out, &mut n, &[0xFF, 0xD0])?; // call rax
    }
    emit(out, &mut n, &[0x48, 0xB8])?;
    emit(out, &mut n, &final_jump.to_le_bytes())?;
    emit(out, &mut n, &[0xFF, 0xE0])?; // jmp rax
    Ok(n)
}

// Layout contract asserts (winnt.h sizes).
const _: () = assert!(core::mem::size_of::<DataDirectory>() == 8);

#[cfg(test)]
mod tests {
    use super::*;
    use std::string::{String, ToString};
    use std::vec::Vec;

    /// Flat loaded-image buffer for VaMem tests.
    struct SliceMem<'a> {
        base: u64,
        data: &'a mut [u8],
    }
    impl VaMem for SliceMem<'_> {
        fn read(&mut self, va: u64, buf: &mut [u8]) -> KernelResult<()> {
            let o = (va - self.base) as usize;
            buf.copy_from_slice(
                self.data
                    .get(o..o + buf.len())
                    .ok_or(NtStatus::ACCESS_VIOLATION)?,
            );
            Ok(())
        }
        fn write(&mut self, va: u64, data: &[u8]) -> KernelResult<()> {
            let o = (va - self.base) as usize;
            let slot = self
                .data
                .get_mut(o..o + data.len())
                .ok_or(NtStatus::ACCESS_VIOLATION)?;
            slot.copy_from_slice(data);
            Ok(())
        }
    }

    fn put32(b: &mut [u8], off: usize, v: u32) {
        b[off..off + 4].copy_from_slice(&v.to_le_bytes());
    }
    fn put64(b: &mut [u8], off: usize, v: u64) {
        b[off..off + 8].copy_from_slice(&v.to_le_bytes());
    }
    fn put16(b: &mut [u8], off: usize, v: u16) {
        b[off..off + 2].copy_from_slice(&v.to_le_bytes());
    }

    #[test]
    fn section_protection_wx() {
        let rx = section_protection(0x6000_0020).unwrap(); // CODE|EXEC|READ
        assert!(rx.is_executable() && !rx.is_writable());
        let rw = section_protection(0xC000_0040).unwrap(); // IDATA|READ|WRITE
        assert!(rw.is_writable() && !rw.is_executable());
        let ro = section_protection(0x4000_0040).unwrap();
        assert!(!rw.is_executable() && !ro.is_writable() && !ro.is_executable());
        // RWX rejected outright.
        assert_eq!(
            section_protection(0xE000_0020).unwrap_err(),
            NtStatus::INVALID_IMAGE_FORMAT
        );
    }

    #[test]
    fn apply_dir64_relocations() {
        let base = 0x1_4000_0000u64;
        let mut data = Vec::new();
        data.resize(0x10000, 0u8);
        // Target slot at RVA 0x1010 holds old-base pointer.
        put64(&mut data, 0x1010, base + 0x2000);
        // Reloc dir at RVA 0x3000: page 0x1000, size 8+4, entries:
        // DIR64 offset 0x10, ABSOLUTE padding, DIR64 offset 0x18.
        put32(&mut data, 0x3000, 0x1000);
        put32(&mut data, 0x3004, 8 + 6);
        put16(&mut data, 0x3008, (10 << 12) | 0x10);
        put16(&mut data, 0x300A, 0); // ABSOLUTE skip
        put16(&mut data, 0x300C, (10 << 12) | 0x18);
        put64(&mut data, 0x1018, base + 0x3000);
        let mut mem = SliceMem {
            base,
            data: &mut data,
        };
        let applied = apply_relocations(
            &mut mem,
            base,
            DataDirectory {
                rva: 0x3000,
                size: 14,
            },
            0x10000,
        )
        .unwrap();
        assert_eq!(applied, 2);
        let mut buf = [0u8; 8];
        mem.read(base + 0x1010, &mut buf).unwrap();
        assert_eq!(u64::from_le_bytes(buf), base + 0x10000 + 0x2000);
        // Delta 0 and empty dir are no-ops.
        assert_eq!(
            apply_relocations(
                &mut mem,
                base,
                DataDirectory {
                    rva: 0x3000,
                    size: 14
                },
                0
            )
            .unwrap(),
            0
        );
        assert_eq!(
            apply_relocations(&mut mem, base, DataDirectory::default(), 0x1000).unwrap(),
            0
        );
    }

    #[test]
    fn resolve_imports_by_name_and_ordinal() {
        let base = 0x1_4000_0000u64;
        let mut data = Vec::new();
        data.resize(0x10000, 0u8);
        // Import dir at RVA 0x2000, two descriptors then null.
        // desc0: OFT 0x2100, Name 0x2200, FT 0x2300.
        put32(&mut data, 0x2000, 0x2100);
        put32(&mut data, 0x200C, 0x2200);
        put32(&mut data, 0x2010, 0x2300);
        // Thunks: [hint/name 0x2280, ordinal 42, null] in both ILT/IAT.
        for table in [0x2100usize, 0x2300] {
            put64(&mut data, table, 0x2280);
            put64(&mut data, table + 8, 0x8000_0000_0000_002A);
        }
        data[0x2200..0x2208].copy_from_slice(b"K32.dll\0");
        put16(&mut data, 0x2280, 0); // hint
        data[0x2282..0x2282 + 12].copy_from_slice(b"ExitProcess\0");
        let mut mem = SliceMem {
            base,
            data: &mut data,
        };
        let mut seen: Vec<ImportRef> = Vec::new();
        let mut resolver = |_dll: &str, imp: ImportRef| -> KernelResult<u64> {
            seen.push(imp);
            Ok(match imp {
                ImportRef::Ordinal(42) => 0xAAAA_0000,
                _ => 0xBBBB_0000,
            })
        };
        let n = resolve_imports(
            &mut mem,
            base,
            DataDirectory {
                rva: 0x2000,
                size: 40,
            },
            &mut resolver,
        )
        .unwrap();
        assert_eq!(n, 2);
        assert_eq!(seen.len(), 2);
        match seen[0] {
            ImportRef::Name(ref name, len) => {
                assert_eq!(&name[..len], b"ExitProcess");
            }
            _ => panic!("expected name import"),
        }
        assert_eq!(seen[1], ImportRef::Ordinal(42));
        let mut buf = [0u8; 8];
        mem.read(base + 0x2300, &mut buf).unwrap();
        assert_eq!(u64::from_le_bytes(buf), 0xBBBB_0000);
        mem.read(base + 0x2308, &mut buf).unwrap();
        assert_eq!(u64::from_le_bytes(buf), 0xAAAA_0000);
    }

    #[test]
    fn find_export_binary_search() {
        let base = 0x1_4000_0000u64;
        let mut data = Vec::new();
        data.resize(0x10000, 0u8);
        // Export dir at 0x2000: 3 names Alpha/Beta/Gamma.
        put32(&mut data, 0x2000 + 24, 3); // NumberOfNames
        put32(&mut data, 0x2000 + 28, 0x2100); // AddressOfFunctions
        put32(&mut data, 0x2000 + 32, 0x2200); // AddressOfNames
        put32(&mut data, 0x2000 + 36, 0x2300); // AddressOfNameOrdinals
        let names = ["Alpha", "Beta", "Gamma"];
        for (i, name) in names.iter().enumerate() {
            let rva = 0x2400 + i * 16;
            put32(&mut data, 0x2200 + i * 4, rva as u32);
            data[rva..rva + name.len()].copy_from_slice(name.as_bytes());
            put16(&mut data, 0x2300 + i * 2, i as u16);
            put32(&mut data, 0x2100 + i * 4, 0x1000 + i as u32 * 0x100);
        }
        let mut mem = SliceMem {
            base,
            data: &mut data,
        };
        let dir = DataDirectory {
            rva: 0x2000,
            size: 0x100,
        };
        assert_eq!(
            find_export(&mut mem, base, dir, "Alpha").unwrap(),
            Some(base + 0x1000)
        );
        assert_eq!(
            find_export(&mut mem, base, dir, "Beta").unwrap(),
            Some(base + 0x1100)
        );
        assert_eq!(
            find_export(&mut mem, base, dir, "Gamma").unwrap(),
            Some(base + 0x1200)
        );
        assert_eq!(find_export(&mut mem, base, dir, "Delta").unwrap(), None);
        drop(mem);
        // Forwarder RVA inside export dir ÃƒÆ’Ã†â€™Ãƒâ€ Ã¢â‚¬â„¢ÃƒÆ’Ã¢â‚¬Â ÃƒÂ¢Ã¢â€šÂ¬Ã¢â€žÂ¢ÃƒÆ’Ã†â€™ÃƒÂ¢Ã¢â€šÂ¬Ã…Â¡ÃƒÆ’Ã¢â‚¬Å¡Ãƒâ€šÃ‚Â¢ÃƒÆ’Ã†â€™Ãƒâ€ Ã¢â‚¬â„¢ÃƒÆ’Ã¢â‚¬Å¡Ãƒâ€šÃ‚Â¢ÃƒÆ’Ã†â€™Ãƒâ€šÃ‚Â¢ÃƒÆ’Ã‚Â¢ÃƒÂ¢Ã¢â‚¬Å¡Ã‚Â¬Ãƒâ€¦Ã‚Â¡ÃƒÆ’Ã¢â‚¬Å¡Ãƒâ€šÃ‚Â¬ÃƒÆ’Ã†â€™ÃƒÂ¢Ã¢â€šÂ¬Ã…Â¡ÃƒÆ’Ã¢â‚¬Å¡Ãƒâ€šÃ‚Â ÃƒÆ’Ã†â€™Ãƒâ€ Ã¢â‚¬â„¢ÃƒÆ’Ã¢â‚¬Å¡Ãƒâ€šÃ‚Â¢ÃƒÆ’Ã†â€™Ãƒâ€šÃ‚Â¢ÃƒÆ’Ã‚Â¢ÃƒÂ¢Ã¢â‚¬Å¡Ã‚Â¬Ãƒâ€¦Ã‚Â¡ÃƒÆ’Ã¢â‚¬Å¡Ãƒâ€šÃ‚Â¬ÃƒÆ’Ã†â€™Ãƒâ€šÃ‚Â¢ÃƒÆ’Ã‚Â¢ÃƒÂ¢Ã¢â‚¬Å¡Ã‚Â¬Ãƒâ€¦Ã‚Â¾ÃƒÆ’Ã¢â‚¬Å¡Ãƒâ€šÃ‚Â¢ NOT_SUPPORTED.
        put32(&mut data, 0x2100, 0x2080);
        let mut mem = SliceMem {
            base,
            data: &mut data,
        };
        assert_eq!(
            find_export(&mut mem, base, dir, "Alpha").unwrap_err(),
            NtStatus::NOT_SUPPORTED
        );
    }

    #[test]
    fn tls_callback_listing() {
        let base = 0x1_4000_0000u64;
        let mut data = Vec::new();
        data.resize(0x10000, 0u8);
        // TLS dir at 0x2000; AddressOfCallBacks @24 = base+0x2100.
        put64(&mut data, 0x2000 + 24, base + 0x2100);
        put64(&mut data, 0x2100, base + 0x1010);
        put64(&mut data, 0x2108, base + 0x1020);
        let mut mem = SliceMem {
            base,
            data: &mut data,
        };
        let (cbs, n) = tls_callbacks(
            &mut mem,
            base,
            DataDirectory {
                rva: 0x2000,
                size: 40,
            },
        )
        .unwrap();
        assert_eq!(n, 2);
        assert_eq!(cbs[0], base + 0x1010);
        assert_eq!(cbs[1], base + 0x1020);
        let (_, n0) = tls_callbacks(&mut mem, base, DataDirectory::default()).unwrap();
        assert_eq!(n0, 0);
    }

    /// Minimal PE32 (i386) header buffer: 1 section, no directories.
    fn pe32_header(machine: u16, magic: u16) -> Vec<u8> {
        let mut b = Vec::new();
        b.resize(0x400, 0u8);
        put16(&mut b, 0, 0x5A4D); // MZ
        put32(&mut b, 0x3C, 0x80); // e_lfanew
        put32(&mut b, 0x80, 0x0000_4550); // PE\0\0
        let fh = 0x84;
        put16(&mut b, fh, machine);
        put16(&mut b, fh + 2, 1); // section count
        put16(&mut b, fh + 16, 224); // optional header size (PE32)
        let opt = fh + 20;
        put16(&mut b, opt, magic);
        put32(&mut b, opt + 16, 0x1000); // entry RVA
        put32(&mut b, opt + 24, 0x2000); // BaseOfData (PE32 only)
        put32(&mut b, opt + 28, 0x0040_0000); // ImageBase (PE32)
        put32(&mut b, opt + 32, 0x1000); // section alignment
        put32(&mut b, opt + 36, 0x200); // file alignment
        put32(&mut b, opt + 56, 0x3000); // size of image
        put32(&mut b, opt + 60, 0x200); // size of headers
        put16(&mut b, opt + 68, 2); // subsystem: GUI
        if magic == img::MAGIC_PE32_PLUS {
            put64(&mut b, opt + 24, 0x1_4000_0000);
            put32(&mut b, opt + 108, 16);
        } else {
            put32(&mut b, opt + 92, 16);
        }
        let so = opt + 224;
        b[so..so + 6].copy_from_slice(b".text\0");
        put32(&mut b, so + 8, 0x100); // virtual size
        put32(&mut b, so + 12, 0x1000); // virtual address
        put32(&mut b, so + 16, 0x200); // raw size
        put32(&mut b, so + 20, 0x200); // raw offset
        put32(&mut b, so + 36, 0x6000_0020); // CODE|EXEC|READ
        b
    }

    #[test]
    fn parse_pe32_i386_ok_and_mismatched_pairs_rejected() {
        let b = pe32_header(img::MACHINE_I386, img::MAGIC_PE32);
        let info = parse_pe(&b).unwrap();
        assert!(!info.is_64);
        assert_eq!(info.machine, img::MACHINE_I386);
        assert_eq!(info.image_base, 0x0040_0000);
        assert_eq!(info.entry_rva, 0x1000);
        assert_eq!(info.subsystem, 2);
        let plan = super::load_plan(&info).unwrap();
        assert_eq!(plan.segment_count, 1);
        assert!(plan.segments[0].flags.is_executable());
        // Verify streaming header parse accepts >100 MiB PE32+ without buffering.
        let mut hdr = [0u8; 512];
        hdr[0..2].copy_from_slice(&img::DOS_SIGNATURE.to_le_bytes());
        hdr[0x3C..0x40].copy_from_slice(&0x40u32.to_le_bytes());
        hdr[0x40..0x44].copy_from_slice(&img::NT_SIGNATURE.to_le_bytes());
        hdr[0x44..0x46].copy_from_slice(&img::MACHINE_AMD64.to_le_bytes());
        hdr[0x46..0x48].copy_from_slice(&1u16.to_le_bytes());
        hdr[0x54..0x56].copy_from_slice(&0xF0u16.to_le_bytes());
        let opt = 0x58usize;
        hdr[opt..opt + 2].copy_from_slice(&img::MAGIC_PE32_PLUS.to_le_bytes());
        hdr[opt + 16..opt + 20].copy_from_slice(&0x1000u32.to_le_bytes());
        hdr[opt + 24..opt + 32].copy_from_slice(&0x14000_0000u64.to_le_bytes());
        hdr[opt + 32..opt + 36].copy_from_slice(&0x1000u32.to_le_bytes());
        hdr[opt + 36..opt + 40].copy_from_slice(&0x200u32.to_le_bytes());
        let big_size = 120u32 * 1024 * 1024;
        hdr[opt + 56..opt + 60].copy_from_slice(&(big_size + 0x1000).to_le_bytes());
        hdr[opt + 60..opt + 64].copy_from_slice(&0x200u32.to_le_bytes());
        hdr[opt + 108..opt + 112].copy_from_slice(&16u32.to_le_bytes());
        let sh = opt + 0xF0;
        hdr[sh..sh + 5].copy_from_slice(b".text");
        hdr[sh + 8..sh + 12].copy_from_slice(&big_size.to_le_bytes());
        hdr[sh + 12..sh + 16].copy_from_slice(&0x1000u32.to_le_bytes());
        hdr[sh + 16..sh + 20].copy_from_slice(&big_size.to_le_bytes());
        hdr[sh + 20..sh + 24].copy_from_slice(&0x200u32.to_le_bytes());
        hdr[sh + 36..sh + 40].copy_from_slice(&0x6000_0020u32.to_le_bytes());
        let sinfo = parse_pe_streaming(&hdr, (0x200 + big_size) as u64).unwrap();
        assert_eq!(sinfo.size_of_image, big_size + 0x1000);
        assert_eq!(
            parse_pe_streaming(&hdr, (0x200 + big_size - 1) as u64).unwrap_err(),
            NtStatus::INVALID_IMAGE_FORMAT
        );
        // Mismatched (machine, magic) pairs fail closed.
        let bad1 = pe32_header(img::MACHINE_AMD64, img::MAGIC_PE32);
        assert_eq!(parse_pe(&bad1).unwrap_err(), NtStatus::INVALID_IMAGE_FORMAT);
        let bad2 = pe32_header(img::MACHINE_I386, img::MAGIC_PE32_PLUS);
        assert_eq!(parse_pe(&bad2).unwrap_err(), NtStatus::INVALID_IMAGE_FORMAT);
        // The matching 64-bit pair still parses as PE32+.
        let p64 = pe32_header(img::MACHINE_AMD64, img::MAGIC_PE32_PLUS);
        let info64 = parse_pe(&p64).unwrap();
        assert!(info64.is_64);
        assert_eq!(info64.image_base, 0x1_4000_0000);
    }

    #[test]
    fn resolve_imports_pe32_writes_u32_iat() {
        let base = 0x0040_0000u64;
        let mut data = Vec::new();
        data.resize(0x10000, 0u8);
        put32(&mut data, 0x2000, 0x2100); // OFT
        put32(&mut data, 0x200C, 0x2200); // Name
        put32(&mut data, 0x2010, 0x2300); // FT
        for table in [0x2100usize, 0x2300] {
            put32(&mut data, table, 0x2280); // hint/name
            put32(&mut data, table + 4, 0x8000_002A); // ordinal 42
        }
        data[0x2200..0x2208].copy_from_slice(b"K32.dll\0");
        put16(&mut data, 0x2280, 0);
        data[0x2282..0x2282 + 12].copy_from_slice(b"ExitProcess\0");
        let mut mem = SliceMem {
            base,
            data: &mut data,
        };
        let mut seen: Vec<(String, String)> = Vec::new();
        let mut resolver = |dll: &str, imp: ImportRef| -> KernelResult<u64> {
            match imp {
                ImportRef::Name(ref buf, len) => {
                    seen.push((
                        dll.to_string(),
                        core::str::from_utf8(&buf[..len]).unwrap().to_string(),
                    ));
                    Ok(0x401000)
                }
                ImportRef::Ordinal(o) => {
                    assert_eq!(o, 42);
                    seen.push((dll.to_string(), {
                        let mut s = String::from("#");
                        s.push_str(&o.to_string());
                        s
                    }));
                    Ok(0x402000)
                }
            }
        };
        let n = resolve_imports_ex(
            &mut mem,
            base,
            DataDirectory {
                rva: 0x2000,
                size: 60,
            },
            &mut resolver,
            false,
        )
        .unwrap();
        assert_eq!(n, 2);
        assert_eq!(seen[0], ("K32.dll".to_string(), "ExitProcess".to_string()));
        let mut buf = [0u8; 4];
        mem.read(base + 0x2300, &mut buf).unwrap();
        assert_eq!(u32::from_le_bytes(buf), 0x401000);
        mem.read(base + 0x2304, &mut buf).unwrap();
        assert_eq!(u32::from_le_bytes(buf), 0x402000);
        // Resolver address above u32::MAX must not truncate silently.
        let mut big = |_dll: &str, _imp: ImportRef| -> KernelResult<u64> { Ok(0x1_0000_0000) };
        assert_eq!(
            resolve_imports_ex(
                &mut mem,
                base,
                DataDirectory {
                    rva: 0x2000,
                    size: 60
                },
                &mut big,
                false,
            )
            .unwrap_err(),
            NtStatus::NOT_SUPPORTED
        );
    }

    #[test]
    fn apply_highlow_relocations_pe32() {
        let base = 0x0040_0000u64;
        let mut data = Vec::new();
        data.resize(0x10000, 0u8);
        put32(&mut data, 0x1010, (base + 0x2000) as u32);
        put32(&mut data, 0x3000, 0x1000); // page RVA
        put32(&mut data, 0x3004, 8 + 4); // block size: 2 entries
        put16(&mut data, 0x3008, (3 << 12) | 0x10); // HIGHLOW @0x10
        put16(&mut data, 0x300A, 0); // ABSOLUTE padding
        let mut mem = SliceMem {
            base,
            data: &mut data,
        };
        let applied = apply_relocations(
            &mut mem,
            base,
            DataDirectory {
                rva: 0x3000,
                size: 12,
            },
            0x10_0000,
        )
        .unwrap();
        assert_eq!(applied, 1);
        let mut buf = [0u8; 4];
        mem.read(base + 0x1010, &mut buf).unwrap();
        assert_eq!(u32::from_le_bytes(buf), (base + 0x10_0000 + 0x2000) as u32);
    }

    #[test]
    fn tls_callbacks_pe32_listing() {
        let base = 0x0040_0000u64;
        let mut data = Vec::new();
        data.resize(0x10000, 0u8);
        // IMAGE_TLS_DIRECTORY32: AddressOfCallBacks u32 @12.
        put32(&mut data, 0x2000 + 12, (base + 0x2100) as u32);
        put32(&mut data, 0x2100, (base + 0x1010) as u32);
        put32(&mut data, 0x2104, (base + 0x1020) as u32);
        let mut mem = SliceMem {
            base,
            data: &mut data,
        };
        let (cbs, n) = tls_callbacks_ex(
            &mut mem,
            base,
            DataDirectory {
                rva: 0x2000,
                size: 24,
            },
            false,
        )
        .unwrap();
        assert_eq!(n, 2);
        assert_eq!(cbs[0], base + 0x1010);
        assert_eq!(cbs[1], base + 0x1020);
    }

    /// Real-world PE32: the classic GTA III binary in this repo
    /// (`Grand-Theft-Auto-III/gta3.exe`, i386, 172 imports).
    /// Skips silently on hosts without the game files. Verifies
    /// header parse, W^X load plan, full import enumeration via a
    /// recording resolver, HIGHLOW reloc count, and TLS listing ÃƒÆ’Ã†â€™Ãƒâ€ Ã¢â‚¬â„¢ÃƒÆ’Ã¢â‚¬Â ÃƒÂ¢Ã¢â€šÂ¬Ã¢â€žÂ¢ÃƒÆ’Ã†â€™ÃƒÂ¢Ã¢â€šÂ¬Ã…Â¡ÃƒÆ’Ã¢â‚¬Å¡Ãƒâ€šÃ‚Â¢ÃƒÆ’Ã†â€™Ãƒâ€ Ã¢â‚¬â„¢ÃƒÆ’Ã¢â‚¬Å¡Ãƒâ€šÃ‚Â¢ÃƒÆ’Ã†â€™Ãƒâ€šÃ‚Â¢ÃƒÆ’Ã‚Â¢ÃƒÂ¢Ã¢â€šÂ¬Ã…Â¡Ãƒâ€šÃ‚Â¬ÃƒÆ’Ã¢â‚¬Â¦Ãƒâ€šÃ‚Â¡ÃƒÆ’Ã†â€™ÃƒÂ¢Ã¢â€šÂ¬Ã…Â¡ÃƒÆ’Ã¢â‚¬Å¡Ãƒâ€šÃ‚Â¬ÃƒÆ’Ã†â€™Ãƒâ€ Ã¢â‚¬â„¢ÃƒÆ’Ã¢â‚¬Å¡Ãƒâ€šÃ‚Â¢ÃƒÆ’Ã†â€™Ãƒâ€šÃ‚Â¢ÃƒÆ’Ã‚Â¢ÃƒÂ¢Ã¢â‚¬Å¡Ã‚Â¬Ãƒâ€¦Ã‚Â¡ÃƒÆ’Ã¢â‚¬Å¡Ãƒâ€šÃ‚Â¬ÃƒÆ’Ã†â€™ÃƒÂ¢Ã¢â€šÂ¬Ã…Â¡ÃƒÆ’Ã¢â‚¬Å¡Ãƒâ€šÃ‚Â
    /// i.e. everything short of executing 32-bit code (which needs
    /// a WoW64 thunk layer this 64-bit kernel deliberately lacks;
    /// the kernel rejects `!is_64` images cleanly).
    #[test]
    fn gta3_real_image_parses_plans_and_resolves_imports() {
        let path = concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../Grand-Theft-Auto-III/gta3.exe"
        );
        let Ok(bytes) = std::fs::read(path) else {
            return;
        };
        let info = parse_pe(&bytes).expect("gta3.exe headers parse");
        assert!(!info.is_64);
        assert_eq!(info.machine, img::MACHINE_I386);
        assert_eq!(info.image_base, 0x0040_0000);
        assert_eq!(info.entry_rva, 0x001C_1E70);
        assert_eq!(info.section_count, 13);
        assert_eq!(info.subsystem, 2);
        let plan = super::load_plan(&info).expect("gta3 W^X plan");
        assert_eq!(plan.segment_count, 13);
        // Materialize the image at its preferred base.
        let mut data = Vec::new();
        data.resize(info.size_of_image as usize, 0u8);
        let hdr = info.size_of_headers as usize;
        data[..hdr].copy_from_slice(&bytes[..hdr]);
        for s in &info.sections[..info.section_count] {
            if s.raw_size > 0 {
                let dst = s.virtual_address as usize;
                let src = s.raw_offset as usize;
                let len = s.raw_size as usize;
                data[dst..dst + len].copy_from_slice(&bytes[src..src + len]);
            }
        }
        let mut mem = SliceMem {
            base: info.image_base,
            data: &mut data,
        };
        let mut seen: Vec<(String, String)> = Vec::new();
        let mut resolver = |dll: &str, imp: ImportRef| -> KernelResult<u64> {
            let label = match imp {
                ImportRef::Name(ref buf, len) => String::from_utf8_lossy(&buf[..len]).into_owned(),
                ImportRef::Ordinal(o) => {
                    let mut s = String::from("#");
                    s.push_str(&o.to_string());
                    s
                }
            };
            seen.push((dll.to_string(), label));
            Ok(0x0050_0000)
        };
        let n = resolve_imports_ex(
            &mut mem,
            info.image_base,
            info.directories[img::DIRECTORY_IMPORT],
            &mut resolver,
            false,
        )
        .expect("gta3 import resolution (recording resolver)");
        assert_eq!(n, 172);
        let has = |dll: &str, name: &str| {
            seen.iter()
                .any(|(d, nm)| d.eq_ignore_ascii_case(dll) && nm == name)
        };
        assert!(has("d3d8.dll", "Direct3DCreate8"));
        assert!(has("DDRAW.dll", "DirectDrawCreateEx"));
        assert!(has("DINPUT8.dll", "DirectInput8Create"));
        assert!(has("KERNEL32.dll", "CreateFileA"));
        assert!(has("KERNEL32.dll", "CreateThread"));
        assert!(has("USER32.dll", "CreateWindowExA"));
        assert!(has("USER32.dll", "PeekMessageA"));
        assert!(has("mss32.dll", "_AIL_startup@0"));
        assert!(has("ADVAPI32.dll", "RegOpenKeyExA"));
        assert!(has("ole32.dll", "CoCreateInstance"));
        // Preferred-base load (what Windows does for this app):
        // delta 0 skips the walk entirely and succeeds.
        let applied0 = apply_relocations(
            &mut mem,
            info.image_base,
            info.directories[img::DIRECTORY_BASERELOC],
            0,
        )
        .expect("gta3 relocs at preferred base");
        assert_eq!(applied0, 0);
        // Nonzero delta walks all 531 blocks (69,344 HIGHLOW +
        // 270 ABSOLUTE) but the directory tail contains 13
        // HIGHLOW fixups targeting pages beyond SizeOfImage
        // (0x583000..0x586742 ÃƒÆ’Ã†â€™Ãƒâ€ Ã¢â‚¬â„¢ÃƒÆ’Ã¢â‚¬Â ÃƒÂ¢Ã¢â€šÂ¬Ã¢â€žÂ¢ÃƒÆ’Ã†â€™ÃƒÂ¢Ã¢â€šÂ¬Ã…Â¡ÃƒÆ’Ã¢â‚¬Å¡Ãƒâ€šÃ‚Â¢ÃƒÆ’Ã†â€™Ãƒâ€ Ã¢â‚¬â„¢ÃƒÆ’Ã¢â‚¬Å¡Ãƒâ€šÃ‚Â¢ÃƒÆ’Ã†â€™Ãƒâ€šÃ‚Â¢ÃƒÆ’Ã‚Â¢ÃƒÂ¢Ã¢â€šÂ¬Ã…Â¡Ãƒâ€šÃ‚Â¬ÃƒÆ’Ã¢â‚¬Â¦Ãƒâ€šÃ‚Â¡ÃƒÆ’Ã†â€™ÃƒÂ¢Ã¢â€šÂ¬Ã…Â¡ÃƒÆ’Ã¢â‚¬Å¡Ãƒâ€šÃ‚Â¬ÃƒÆ’Ã†â€™Ãƒâ€ Ã¢â‚¬â„¢ÃƒÆ’Ã¢â‚¬Å¡Ãƒâ€šÃ‚Â¢ÃƒÆ’Ã†â€™Ãƒâ€šÃ‚Â¢ÃƒÆ’Ã‚Â¢ÃƒÂ¢Ã¢â‚¬Å¡Ã‚Â¬Ãƒâ€¦Ã‚Â¡ÃƒÆ’Ã¢â‚¬Å¡Ãƒâ€šÃ‚Â¬ÃƒÆ’Ã†â€™ÃƒÂ¢Ã¢â€šÂ¬Ã…Â¡ÃƒÆ’Ã¢â‚¬Å¡Ãƒâ€šÃ‚Â junk/packing artifact, never
        // reached on Windows because delta is always 0 here).
        // The loader must fail closed with a clean status, not
        // walk off the image.
        assert_eq!(
            apply_relocations(
                &mut mem,
                info.image_base,
                info.directories[img::DIRECTORY_BASERELOC],
                0x100000,
            )
            .unwrap_err(),
            NtStatus::ACCESS_VIOLATION
        );
        // GTA3's TLS callback array is empty (first entry 0).
        let (_cbs, tn) = tls_callbacks_ex(
            &mut mem,
            info.image_base,
            info.directories[img::DIRECTORY_TLS],
            false,
        )
        .expect("gta3 TLS listing");
        assert_eq!(tn, 0);
    }

    /// Materialize a file-layout PE (synthetic or real) into a
    /// flat VA buffer for SliceMem-based resolution checks.
    fn materialize(bytes: &[u8], info: &PeInfo) -> Vec<u8> {
        let mut data = Vec::new();
        data.resize(info.size_of_image as usize, 0u8);
        let hdr = info.size_of_headers as usize;
        data[..hdr].copy_from_slice(&bytes[..hdr]);
        for s in &info.sections[..info.section_count] {
            if s.raw_size > 0 {
                let dst = s.virtual_address as usize;
                let src = s.raw_offset as usize;
                let len = s.raw_size as usize;
                data[dst..dst + len].copy_from_slice(&bytes[src..src + len]);
            }
        }
        data
    }

    /// GTA III import scoreboard: enumerate all 172 imports of
    /// the real `gta3.exe` with a recording resolver, then count
    /// how many resolve against the synthetic ntdll/kernel32
    /// export tables (the bring-up metric from GTA3_AUDIT.md).
    /// Skips silently when the game files are absent.
    #[test]
    fn gta3_import_scoreboard_against_synthetics() {
        let path = concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../Grand-Theft-Auto-III/gta3.exe"
        );
        let Ok(bytes) = std::fs::read(path) else {
            return;
        };
        let info = parse_pe(&bytes).expect("gta3 headers");
        let mut img = materialize(&bytes, &info);
        let mut seen: Vec<(String, String)> = Vec::new();
        {
            let mut mem = SliceMem {
                base: info.image_base,
                data: &mut img,
            };
            let mut recorder = |dll: &str, imp: ImportRef| -> KernelResult<u64> {
                let label = match imp {
                    ImportRef::Name(ref buf, len) => {
                        String::from_utf8_lossy(&buf[..len]).into_owned()
                    }
                    ImportRef::Ordinal(o) => {
                        let mut s = String::from("#");
                        s.push_str(&o.to_string());
                        s
                    }
                };
                seen.push((dll.to_string(), label));
                Ok(0x0050_0000)
            };
            let n = resolve_imports_ex(
                &mut mem,
                info.image_base,
                info.directories[img::DIRECTORY_IMPORT],
                &mut recorder,
                false,
            )
            .expect("enumerate gta3 imports");
            assert_eq!(n, 172);
        }
        // Materialize the synthetic system DLLs.
        let mut k32_file = [0u8; 8192];
        crate::synthetic::build_kernel32_image(&mut k32_file).unwrap();
        let k32_info = parse_pe(&k32_file).unwrap();
        let mut k32_mem = materialize(&k32_file, &k32_info);
        let mut nt_file = [0u8; 8192];
        crate::synthetic::build_ntdll_image(&mut nt_file).unwrap();
        let nt_info = parse_pe(&nt_file).unwrap();
        let mut nt_mem = materialize(&nt_file, &nt_info);
        // 32-bit thunk kernel32 (the DLL GTA3 actually binds to).
        let mut k32_32_file = [0u8; 0x4000];
        crate::synthetic32::build_kernel32_32_image(&mut k32_32_file, 0x1004).unwrap();
        let k32_32_info = parse_pe(&k32_32_file).unwrap();
        let mut k32_32_mem = materialize(&k32_32_file, &k32_32_info);
        let mut k32_mem_v = SliceMem {
            base: k32_info.image_base,
            data: &mut k32_mem,
        };
        let mut k32_32_mem_v = SliceMem {
            base: k32_32_info.image_base,
            data: &mut k32_32_mem,
        };
        let mut nt_mem_v = SliceMem {
            base: nt_info.image_base,
            data: &mut nt_mem,
        };
        // 64-bit + 32-bit thunk user32.dll (USER32 milestone).
        let mut u32_file = [0u8; 8192];
        crate::synthetic::build_user32_image(&mut u32_file).unwrap();
        let u32_info = parse_pe(&u32_file).unwrap();
        let mut u32_mem = materialize(&u32_file, &u32_info);
        let mut u32_32_file = [0u8; 0x2800];
        crate::synthetic32::build_user32_32_image(&mut u32_32_file).unwrap();
        let u32_32_info = parse_pe(&u32_32_file).unwrap();
        let mut u32_32_mem = materialize(&u32_32_file, &u32_32_info);
        let mut u32_mem_v = SliceMem {
            base: u32_info.image_base,
            data: &mut u32_mem,
        };
        let mut u32_32_mem_v = SliceMem {
            base: u32_32_info.image_base,
            data: &mut u32_32_mem,
        };
        // 32-bit stub DLLs: mss32 (56), advapi32 (3), ole32 (3),
        // winmm (4), ddraw/dinput8/d3d8 (1 each).
        macro_rules! stub_dll {
            ($file:ident, $builder:path, $size:expr) => {{
                let mut $file = [0u8; $size];
                $builder(&mut $file).unwrap();
                let info = parse_pe(&$file).unwrap();
                let mut mem = materialize(&$file, &info);
                (info, mem)
            }};
        }
        let (mss_info, mut mss_mem) =
            stub_dll!(mss_file, crate::synthetic32::build_mss32_32_image, 0xF00);
        let (adv_info, mut adv_mem) = stub_dll!(
            adv_file,
            crate::synthetic32::build_advapi32_32_image,
            0x1200
        );
        let (ole_info, mut ole_mem) =
            stub_dll!(ole_file, crate::synthetic32::build_ole32_32_image, 0xC00);
        let (wmm_info, mut wmm_mem) =
            stub_dll!(wmm_file, crate::synthetic32::build_winmm_32_image, 0x800);
        let (dd_info, mut dd_mem) =
            stub_dll!(dd_file, crate::synthetic32::build_ddraw_32_image, 0xA00);
        let (di_info, mut di_mem) =
            stub_dll!(di_file, crate::synthetic32::build_dinput8_32_image, 0x800);
        let (d3_info, mut d3_mem) =
            stub_dll!(d3_file, crate::synthetic32::build_d3d8_32_image, 0x1A00);
        // GTA: San Andreas DLLs (ordinal-only + named stubs).
        let (ws2_info, mut ws2_mem) =
            stub_dll!(ws2_file, crate::synthetic32::build_ws2_32_image, 0x800);
        let (d9_info, mut d9_mem) = stub_dll!(d9_file, crate::synthetic32::build_d3d9_image, 0x800);
        let (ds_info, mut ds_mem) =
            stub_dll!(ds_file, crate::synthetic32::build_dsound_image, 0x800);
        let (xi_info, mut xi_mem) =
            stub_dll!(xi_file, crate::synthetic32::build_xinput1_3_image, 0x800);
        let (eax_info, mut eax_mem) =
            stub_dll!(eax_file, crate::synthetic32::build_eax_image, 0x800);
        let (gdi_info, mut gdi_mem) =
            stub_dll!(gdi_file, crate::synthetic32::build_gdi32_image, 0x800);
        let (ovf_info, mut ovf_mem) =
            stub_dll!(ovf_file, crate::synthetic32::build_vorbisfile_image, 0x800);
        let mut mss_mem_v = SliceMem {
            base: mss_info.image_base,
            data: &mut mss_mem,
        };
        let mut adv_mem_v = SliceMem {
            base: adv_info.image_base,
            data: &mut adv_mem,
        };
        let mut ole_mem_v = SliceMem {
            base: ole_info.image_base,
            data: &mut ole_mem,
        };
        let mut wmm_mem_v = SliceMem {
            base: wmm_info.image_base,
            data: &mut wmm_mem,
        };
        let mut dd_mem_v = SliceMem {
            base: dd_info.image_base,
            data: &mut dd_mem,
        };
        let mut di_mem_v = SliceMem {
            base: di_info.image_base,
            data: &mut di_mem,
        };
        let mut d3_mem_v = SliceMem {
            base: d3_info.image_base,
            data: &mut d3_mem,
        };
        let mut ws2_mem_v = SliceMem {
            base: ws2_info.image_base,
            data: &mut ws2_mem,
        };
        let mut d9_mem_v = SliceMem {
            base: d9_info.image_base,
            data: &mut d9_mem,
        };
        let mut ds_mem_v = SliceMem {
            base: ds_info.image_base,
            data: &mut ds_mem,
        };
        let mut xi_mem_v = SliceMem {
            base: xi_info.image_base,
            data: &mut xi_mem,
        };
        let mut eax_mem_v = SliceMem {
            base: eax_info.image_base,
            data: &mut eax_mem,
        };
        let mut gdi_mem_v = SliceMem {
            base: gdi_info.image_base,
            data: &mut gdi_mem,
        };
        let mut ovf_mem_v = SliceMem {
            base: ovf_info.image_base,
            data: &mut ovf_mem,
        };
        // Uniform DLL registry: (name, base, export dir, mem). kernel32 and
        // user32 each register both the 64-bit and 32-bit thunk variants;
        // either is acceptable for the scoreboard.
        let mut registry: Vec<(&str, u64, DataDirectory, SliceMem)> = Vec::from([
            (
                "kernel32.dll",
                k32_info.image_base,
                k32_info.directories[img::DIRECTORY_EXPORT],
                k32_mem_v,
            ),
            (
                "kernel32.dll",
                k32_32_info.image_base,
                k32_32_info.directories[img::DIRECTORY_EXPORT],
                k32_32_mem_v,
            ),
            (
                "user32.dll",
                u32_info.image_base,
                u32_info.directories[img::DIRECTORY_EXPORT],
                u32_mem_v,
            ),
            (
                "user32.dll",
                u32_32_info.image_base,
                u32_32_info.directories[img::DIRECTORY_EXPORT],
                u32_32_mem_v,
            ),
            (
                "mss32.dll",
                mss_info.image_base,
                mss_info.directories[img::DIRECTORY_EXPORT],
                mss_mem_v,
            ),
            (
                "advapi32.dll",
                adv_info.image_base,
                adv_info.directories[img::DIRECTORY_EXPORT],
                adv_mem_v,
            ),
            (
                "ole32.dll",
                ole_info.image_base,
                ole_info.directories[img::DIRECTORY_EXPORT],
                ole_mem_v,
            ),
            (
                "winmm.dll",
                wmm_info.image_base,
                wmm_info.directories[img::DIRECTORY_EXPORT],
                wmm_mem_v,
            ),
            (
                "ddraw.dll",
                dd_info.image_base,
                dd_info.directories[img::DIRECTORY_EXPORT],
                dd_mem_v,
            ),
            (
                "dinput8.dll",
                di_info.image_base,
                di_info.directories[img::DIRECTORY_EXPORT],
                di_mem_v,
            ),
            (
                "d3d8.dll",
                d3_info.image_base,
                d3_info.directories[img::DIRECTORY_EXPORT],
                d3_mem_v,
            ),
            (
                "ntdll.dll",
                nt_info.image_base,
                nt_info.directories[img::DIRECTORY_EXPORT],
                nt_mem_v,
            ),
            (
                "ws2_32.dll",
                ws2_info.image_base,
                ws2_info.directories[img::DIRECTORY_EXPORT],
                ws2_mem_v,
            ),
            (
                "d3d9.dll",
                d9_info.image_base,
                d9_info.directories[img::DIRECTORY_EXPORT],
                d9_mem_v,
            ),
            (
                "dsound.dll",
                ds_info.image_base,
                ds_info.directories[img::DIRECTORY_EXPORT],
                ds_mem_v,
            ),
            (
                "xinput1_3.dll",
                xi_info.image_base,
                xi_info.directories[img::DIRECTORY_EXPORT],
                xi_mem_v,
            ),
            (
                "eax.dll",
                eax_info.image_base,
                eax_info.directories[img::DIRECTORY_EXPORT],
                eax_mem_v,
            ),
            (
                "gdi32.dll",
                gdi_info.image_base,
                gdi_info.directories[img::DIRECTORY_EXPORT],
                gdi_mem_v,
            ),
            (
                "vorbisfile.dll",
                ovf_info.image_base,
                ovf_info.directories[img::DIRECTORY_EXPORT],
                ovf_mem_v,
            ),
        ]);
        let mut resolved: Vec<(String, String)> = Vec::new();
        for (dll, name) in &seen {
            let ordinal: Option<u16> = name.strip_prefix('#').and_then(|s| s.parse().ok());
            let hit = registry.iter_mut().any(|(dname, base, dir, mem)| {
                if !dname.eq_ignore_ascii_case(dll) {
                    return false;
                }
                if let Some(o) = ordinal {
                    find_export_ordinal(mem, *base, *dir, o)
                        .ok()
                        .flatten()
                        .is_some()
                } else {
                    find_export(mem, *base, *dir, name).ok().flatten().is_some()
                }
            });
            if hit {
                resolved.push((dll.clone(), name.clone()));
            }
        }
        std::eprintln!(
            "GTA3_SCOREBOARD resolved={}/172 {:?}",
            resolved.len(),
            resolved
        );
        {
            let unresolved: Vec<&(String, String)> = seen
                .iter()
                .filter(|(d, n)| {
                    d.eq_ignore_ascii_case("kernel32.dll")
                        && !resolved.iter().any(|(_, rn)| rn == n)
                })
                .collect();
            std::eprintln!("GTA3_UNRESOLVED_KERNEL32: {unresolved:?}");
            let unresolved_u: Vec<&(String, String)> = seen
                .iter()
                .filter(|(d, n)| {
                    d.eq_ignore_ascii_case("user32.dll") && !resolved.iter().any(|(_, rn)| rn == n)
                })
                .collect();
            std::eprintln!("GTA3_UNRESOLVED_USER32: {unresolved_u:?}");
            let unresolved_rest: Vec<&(String, String)> = seen
                .iter()
                .filter(|(_, n)| !resolved.iter().any(|(_, rn)| rn == n))
                .collect();
            std::eprintln!("GTA3_UNRESOLVED_REST: {unresolved_rest:?}");
        }
        // Baseline at audit time: 5 legacy (CloseHandle, ExitProcess,
        // GetStdHandle, ReadFile, WriteFile) + 3 added with the
        // GetTickCount/ids/last-error expansion = 8; Batch-A
        // (64-bit) expansion ÃƒÆ’Ã†â€™Ãƒâ€ Ã¢â‚¬â„¢ÃƒÆ’Ã¢â‚¬Â ÃƒÂ¢Ã¢â€šÂ¬Ã¢â€žÂ¢ÃƒÆ’Ã†â€™ÃƒÂ¢Ã¢â€šÂ¬Ã…Â¡ÃƒÆ’Ã¢â‚¬Å¡Ãƒâ€šÃ‚Â¢ÃƒÆ’Ã†â€™Ãƒâ€ Ã¢â‚¬â„¢ÃƒÆ’Ã¢â‚¬Å¡Ãƒâ€šÃ‚Â¢ÃƒÆ’Ã†â€™Ãƒâ€šÃ‚Â¢ÃƒÆ’Ã‚Â¢ÃƒÂ¢Ã¢â‚¬Å¡Ã‚Â¬Ãƒâ€¦Ã‚Â¡ÃƒÆ’Ã¢â‚¬Å¡Ãƒâ€šÃ‚Â¬ÃƒÆ’Ã†â€™ÃƒÂ¢Ã¢â€šÂ¬Ã…Â¡ÃƒÆ’Ã¢â‚¬Å¡Ãƒâ€šÃ‚Â ÃƒÆ’Ã†â€™Ãƒâ€ Ã¢â‚¬â„¢ÃƒÆ’Ã¢â‚¬Å¡Ãƒâ€šÃ‚Â¢ÃƒÆ’Ã†â€™Ãƒâ€šÃ‚Â¢ÃƒÆ’Ã‚Â¢ÃƒÂ¢Ã¢â‚¬Å¡Ã‚Â¬Ãƒâ€¦Ã‚Â¡ÃƒÆ’Ã¢â‚¬Å¡Ãƒâ€šÃ‚Â¬ÃƒÆ’Ã†â€™Ãƒâ€šÃ‚Â¢ÃƒÆ’Ã‚Â¢ÃƒÂ¢Ã¢â‚¬Å¡Ã‚Â¬Ãƒâ€¦Ã‚Â¾ÃƒÆ’Ã¢â‚¬Å¡Ãƒâ€šÃ‚Â¢ 33. The 32-bit thunk DLL adds the
        // remaining GTA kernel32 names (incl. honest-fail stubs):
        // all 66 kernel32 imports now resolve by name. USER32
        // milestone: synthetic user32 (64-bit + 32-bit thunk) adds
        // all 37 GTA user32 imports by name ÃƒÆ’Ã†â€™Ãƒâ€ Ã¢â‚¬â„¢ÃƒÆ’Ã¢â‚¬Â ÃƒÂ¢Ã¢â€šÂ¬Ã¢â€žÂ¢ÃƒÆ’Ã†â€™ÃƒÂ¢Ã¢â€šÂ¬Ã…Â¡ÃƒÆ’Ã¢â‚¬Å¡Ãƒâ€šÃ‚Â¢ÃƒÆ’Ã†â€™Ãƒâ€ Ã¢â‚¬â„¢ÃƒÆ’Ã¢â‚¬Å¡Ãƒâ€šÃ‚Â¢ÃƒÆ’Ã†â€™Ãƒâ€šÃ‚Â¢ÃƒÆ’Ã‚Â¢ÃƒÂ¢Ã¢â‚¬Å¡Ã‚Â¬Ãƒâ€¦Ã‚Â¡ÃƒÆ’Ã¢â‚¬Å¡Ãƒâ€šÃ‚Â¬ÃƒÆ’Ã†â€™ÃƒÂ¢Ã¢â€šÂ¬Ã…Â¡ÃƒÆ’Ã¢â‚¬Å¡Ãƒâ€šÃ‚Â ÃƒÆ’Ã†â€™Ãƒâ€ Ã¢â‚¬â„¢ÃƒÆ’Ã¢â‚¬Å¡Ãƒâ€šÃ‚Â¢ÃƒÆ’Ã†â€™Ãƒâ€šÃ‚Â¢ÃƒÆ’Ã‚Â¢ÃƒÂ¢Ã¢â‚¬Å¡Ã‚Â¬Ãƒâ€¦Ã‚Â¡ÃƒÆ’Ã¢â‚¬Å¡Ãƒâ€šÃ‚Â¬ÃƒÆ’Ã†â€™Ãƒâ€šÃ‚Â¢ÃƒÆ’Ã‚Â¢ÃƒÂ¢Ã¢â‚¬Å¡Ã‚Â¬Ãƒâ€¦Ã‚Â¾ÃƒÆ’Ã¢â‚¬Å¡Ãƒâ€šÃ‚Â¢ 103/172. Stub-DLL
        // milestone: synthetic mss32 (56) + advapi32 (3) + ole32 (3)
        // + winmm (4) + ddraw/dinput8/d3d8 (1 each) ÃƒÆ’Ã†â€™Ãƒâ€ Ã¢â‚¬â„¢ÃƒÆ’Ã¢â‚¬Â ÃƒÂ¢Ã¢â€šÂ¬Ã¢â€žÂ¢ÃƒÆ’Ã†â€™ÃƒÂ¢Ã¢â€šÂ¬Ã…Â¡ÃƒÆ’Ã¢â‚¬Å¡Ãƒâ€šÃ‚Â¢ÃƒÆ’Ã†â€™Ãƒâ€ Ã¢â‚¬â„¢ÃƒÆ’Ã¢â‚¬Å¡Ãƒâ€šÃ‚Â¢ÃƒÆ’Ã†â€™Ãƒâ€šÃ‚Â¢ÃƒÆ’Ã‚Â¢ÃƒÂ¢Ã¢â‚¬Å¡Ã‚Â¬Ãƒâ€¦Ã‚Â¡ÃƒÆ’Ã¢â‚¬Å¡Ãƒâ€šÃ‚Â¬ÃƒÆ’Ã†â€™ÃƒÂ¢Ã¢â€šÂ¬Ã…Â¡ÃƒÆ’Ã¢â‚¬Å¡Ãƒâ€šÃ‚Â ÃƒÆ’Ã†â€™Ãƒâ€ Ã¢â‚¬â„¢ÃƒÆ’Ã¢â‚¬Å¡Ãƒâ€šÃ‚Â¢ÃƒÆ’Ã†â€™Ãƒâ€šÃ‚Â¢ÃƒÆ’Ã‚Â¢ÃƒÂ¢Ã¢â‚¬Å¡Ã‚Â¬Ãƒâ€¦Ã‚Â¡ÃƒÆ’Ã¢â‚¬Å¡Ãƒâ€šÃ‚Â¬ÃƒÆ’Ã†â€™Ãƒâ€šÃ‚Â¢ÃƒÆ’Ã‚Â¢ÃƒÂ¢Ã¢â‚¬Å¡Ã‚Â¬Ãƒâ€¦Ã‚Â¾ÃƒÆ’Ã¢â‚¬Å¡Ãƒâ€šÃ‚Â¢ **172/172**:
        // every GTA III import resolves by name against the
        // synthetic DLL set (resolution ÃƒÆ’Ã†â€™Ãƒâ€ Ã¢â‚¬â„¢ÃƒÆ’Ã¢â‚¬Â ÃƒÂ¢Ã¢â€šÂ¬Ã¢â€žÂ¢ÃƒÆ’Ã†â€™ÃƒÂ¢Ã¢â€šÂ¬Ã…Â¡ÃƒÆ’Ã¢â‚¬Å¡Ãƒâ€šÃ‚Â¢ÃƒÆ’Ã†â€™Ãƒâ€ Ã¢â‚¬â„¢ÃƒÆ’Ã¢â‚¬Å¡Ãƒâ€šÃ‚Â¢ÃƒÆ’Ã†â€™Ãƒâ€šÃ‚Â¢ÃƒÆ’Ã‚Â¢ÃƒÂ¢Ã¢â‚¬Å¡Ã‚Â¬Ãƒâ€¦Ã‚Â¡ÃƒÆ’Ã¢â‚¬Å¡Ãƒâ€šÃ‚Â¬ÃƒÆ’Ã†â€™ÃƒÂ¢Ã¢â€šÂ¬Ã…Â¡ÃƒÆ’Ã¢â‚¬Å¡Ãƒâ€šÃ‚Â°ÃƒÆ’Ã†â€™Ãƒâ€ Ã¢â‚¬â„¢ÃƒÆ’Ã‚Â¢ÃƒÂ¢Ã¢â‚¬Å¡Ã‚Â¬Ãƒâ€¦Ã‚Â¡ÃƒÆ’Ã†â€™ÃƒÂ¢Ã¢â€šÂ¬Ã…Â¡ÃƒÆ’Ã¢â‚¬Å¡Ãƒâ€šÃ‚Â  implementation ÃƒÆ’Ã†â€™Ãƒâ€ Ã¢â‚¬â„¢ÃƒÆ’Ã¢â‚¬Â ÃƒÂ¢Ã¢â€šÂ¬Ã¢â€žÂ¢ÃƒÆ’Ã†â€™ÃƒÂ¢Ã¢â€šÂ¬Ã…Â¡ÃƒÆ’Ã¢â‚¬Å¡Ãƒâ€šÃ‚Â¢ÃƒÆ’Ã†â€™Ãƒâ€ Ã¢â‚¬â„¢ÃƒÆ’Ã¢â‚¬Å¡Ãƒâ€šÃ‚Â¢ÃƒÆ’Ã†â€™Ãƒâ€šÃ‚Â¢ÃƒÆ’Ã‚Â¢ÃƒÂ¢Ã¢â€šÂ¬Ã…Â¡Ãƒâ€šÃ‚Â¬ÃƒÆ’Ã¢â‚¬Â¦Ãƒâ€šÃ‚Â¡ÃƒÆ’Ã†â€™ÃƒÂ¢Ã¢â€šÂ¬Ã…Â¡ÃƒÆ’Ã¢â‚¬Å¡Ãƒâ€šÃ‚Â¬ÃƒÆ’Ã†â€™Ãƒâ€ Ã¢â‚¬â„¢ÃƒÆ’Ã¢â‚¬Å¡Ãƒâ€šÃ‚Â¢ÃƒÆ’Ã†â€™Ãƒâ€šÃ‚Â¢ÃƒÆ’Ã‚Â¢ÃƒÂ¢Ã¢â‚¬Å¡Ã‚Â¬Ãƒâ€¦Ã‚Â¡ÃƒÆ’Ã¢â‚¬Å¡Ãƒâ€šÃ‚Â¬ÃƒÆ’Ã†â€™ÃƒÂ¢Ã¢â€šÂ¬Ã…Â¡ÃƒÆ’Ã¢â‚¬Å¡Ãƒâ€šÃ‚Â stubs
        // are honest-fail/log-only where noted) .
        assert_eq!(resolved.len(), 172);
        for want in ["GetCurrentProcess", "GetLastError", "SetLastError"] {
            assert!(
                resolved.iter().any(|(_, n)| n == want),
                "expected {want} resolved: {resolved:?}"
            );
        }
    }

    /// GTA: San Andreas ÃƒÂ¢Ã¢â€šÂ¬Ã¢â‚¬Â parse `gta-sa.exe` (if present) and verify the
    /// header facts from the audit (target/GTASA_AUDIT.md). Skips
    /// silently when the game files are absent (copyrighted, gitignored).
    #[test]
    fn gtasa_real_image_parses_plans_and_resolves_imports() {
        let path = std::env::var("GTASA_EXE").unwrap_or_else(|_| {
            concat!(env!("CARGO_MANIFEST_DIR"), "/../GTA-San-Andreas/gta-sa.exe").to_string()
        });
        let Ok(bytes) = std::fs::read(&path) else {
            return;
        };
        let info = parse_pe(&bytes).expect("gta-sa.exe headers parse");
        assert!(!info.is_64);
        assert_eq!(info.machine, img::MACHINE_I386);
        assert_eq!(info.image_base, 0x0040_0000);
        assert_eq!(info.entry_rva, 0x00458DB8);
        assert_eq!(info.section_count, 8);
        assert_eq!(info.subsystem, 2); // GUI
        let plan = super::load_plan(&info).expect("gta-sa W^X plan");
        assert_eq!(plan.segment_count, 8);
        let mut img = materialize(&bytes, &info);
        let mut seen: Vec<(String, String)> = Vec::new();
        {
            let mut mem = SliceMem {
                base: info.image_base,
                data: &mut img,
            };
            let mut recorder = |dll: &str, imp: ImportRef| -> KernelResult<u64> {
                let label = match imp {
                    ImportRef::Name(ref buf, len) => {
                        String::from_utf8_lossy(&buf[..len]).into_owned()
                    }
                    ImportRef::Ordinal(o) => {
                        let mut s = String::from("#");
                        s.push_str(&o.to_string());
                        s
                    }
                };
                seen.push((dll.to_string(), label));
                Ok(0x0050_0000)
            };
            let n = resolve_imports_ex(
                &mut mem,
                info.image_base,
                info.directories[img::DIRECTORY_IMPORT],
                &mut recorder,
                false,
            )
            .expect("enumerate gta-sa imports");
            assert_eq!(n, 221);
            // TLS: none in gta-sa.exe (audit).
            let (_cbs, tn) = tls_callbacks_ex(
                &mut mem,
                info.image_base,
                info.directories[img::DIRECTORY_TLS],
                false,
            )
            .expect("gta-sa TLS listing");
            assert_eq!(tn, 0);
        }
        for (want_dll, want_name) in [
            ("d3d9.dll", "Direct3DCreate9"),
            ("DINPUT8.dll", "DirectInput8Create"),
            ("DDRAW.dll", "DirectDrawCreateEx"),
            ("vorbisfile.dll", "ov_open_callbacks"),
            ("KERNEL32.dll", "CreateFileA"),
            ("USER32.dll", "CreateWindowExA"),
            ("WS2_32.dll", "#23"),
        ] {
            assert!(
                seen.iter()
                    .any(|(d, n)| d.eq_ignore_ascii_case(want_dll) && n == want_name),
                "missing import {want_dll}!{want_name}"
            );
        }
    }

    /// GTA: San Andreas import scoreboard: all 221 imports of the real
    /// `gta-sa.exe` resolve against the synthetic DLL set. Skips
    /// silently when the game is absent. Winning milestones:
    ///   * d3d9.dll synthetic (Direct3DCreate9) added for SA,
    ///   * ws2_32/dsound/xinput1_3/eax ordinal stubs added,
    ///   * kernel32/user32 extended with the 74/9 SA-missing exports,
    ///   * advapi32 extended with RegCreateKeyExA/RegOpenKeyA/RegSetValueExA,
    ///   * gdi32 DeleteObject, vorbisfile 7 exports.
    /// Resolution != implementation (stubs are honest-fail/log-only where
    /// noted); this is the bring-up metric like the GTA III scoreboard.
    #[test]
    fn gtasa_import_scoreboard_against_synthetics() {
        let path = std::env::var("GTASA_EXE").unwrap_or_else(|_| {
            concat!(env!("CARGO_MANIFEST_DIR"), "/../GTA-San-Andreas/gta-sa.exe").to_string()
        });
        let Ok(bytes) = std::fs::read(&path) else {
            return;
        };
        let info = parse_pe(&bytes).expect("gta-sa headers");
        let mut img = materialize(&bytes, &info);
        let mut seen: Vec<(String, String)> = Vec::new();
        {
            let mut mem = SliceMem {
                base: info.image_base,
                data: &mut img,
            };
            let mut recorder = |dll: &str, imp: ImportRef| -> KernelResult<u64> {
                let label = match imp {
                    ImportRef::Name(ref buf, len) => {
                        String::from_utf8_lossy(&buf[..len]).into_owned()
                    }
                    ImportRef::Ordinal(o) => {
                        let mut s = String::from("#");
                        s.push_str(&o.to_string());
                        s
                    }
                };
                seen.push((dll.to_string(), label));
                Ok(0x0050_0000)
            };
            let n = resolve_imports_ex(
                &mut mem,
                info.image_base,
                info.directories[img::DIRECTORY_IMPORT],
                &mut recorder,
                false,
            )
            .expect("enumerate gta-sa imports");
            assert_eq!(n, 221);
        }
        // Materialize synthetic system DLLs.
        macro_rules! mk {
            ($builder:path, $size:expr) => {{
                let mut f = [0u8; $size];
                $builder(&mut f).unwrap();
                let inf = parse_pe(&f).unwrap();
                let m = materialize(&f, &inf);
                (inf, m)
            }};
        }
        let (k32_info, mut k32_mem) = mk!(crate::synthetic::build_kernel32_image, 8192);
        let mut k32_32_file = [0u8; 0x4000];
        crate::synthetic32::build_kernel32_32_image(&mut k32_32_file, 0x1004).unwrap();
        let k32_32_info = parse_pe(&k32_32_file).unwrap();
        let mut k32_32_mem = materialize(&k32_32_file, &k32_32_info);
        let (nt_info, mut nt_mem) = mk!(crate::synthetic::build_ntdll_image, 8192);
        let (u32_info, mut u32_mem) = mk!(crate::synthetic::build_user32_image, 8192);
        let (u32_32_info, mut u32_32_mem) = mk!(crate::synthetic32::build_user32_32_image, 0x2800);
        let (mss_info, mut mss_mem) = mk!(crate::synthetic32::build_mss32_32_image, 0xF00);
        let (adv_info, mut adv_mem) = mk!(crate::synthetic32::build_advapi32_32_image, 0x1200);
        let (ole_info, mut ole_mem) = mk!(crate::synthetic32::build_ole32_32_image, 0xC00);
        let (wmm_info, mut wmm_mem) = mk!(crate::synthetic32::build_winmm_32_image, 0x800);
        let (dd_info, mut dd_mem) = mk!(crate::synthetic32::build_ddraw_32_image, 0xA00);
        let (di_info, mut di_mem) = mk!(crate::synthetic32::build_dinput8_32_image, 0x800);
        let (d3_info, mut d3_mem) = mk!(crate::synthetic32::build_d3d8_32_image, 0x1A00);
        let (ws2_info, mut ws2_mem) = mk!(crate::synthetic32::build_ws2_32_image, 0x800);
        let (d9_info, mut d9_mem) = mk!(crate::synthetic32::build_d3d9_image, 0x800);
        let (ds_info, mut ds_mem) = mk!(crate::synthetic32::build_dsound_image, 0x800);
        let (xi_info, mut xi_mem) = mk!(crate::synthetic32::build_xinput1_3_image, 0x800);
        let (eax_info, mut eax_mem) = mk!(crate::synthetic32::build_eax_image, 0x800);
        let (gdi_info, mut gdi_mem) = mk!(crate::synthetic32::build_gdi32_image, 0x800);
        let (ovf_info, mut ovf_mem) = mk!(crate::synthetic32::build_vorbisfile_image, 0x800);

        let mut mems: Vec<(&str, u64, DataDirectory, SliceMem)> = Vec::new();
        mems.push((
            "kernel32.dll",
            k32_info.image_base,
            k32_info.directories[img::DIRECTORY_EXPORT],
            SliceMem {
                base: k32_info.image_base,
                data: &mut k32_mem,
            },
        ));
        mems.push((
            "kernel32.dll",
            k32_32_info.image_base,
            k32_32_info.directories[img::DIRECTORY_EXPORT],
            SliceMem {
                base: k32_32_info.image_base,
                data: &mut k32_32_mem,
            },
        ));
        mems.push((
            "user32.dll",
            u32_info.image_base,
            u32_info.directories[img::DIRECTORY_EXPORT],
            SliceMem {
                base: u32_info.image_base,
                data: &mut u32_mem,
            },
        ));
        mems.push((
            "user32.dll",
            u32_32_info.image_base,
            u32_32_info.directories[img::DIRECTORY_EXPORT],
            SliceMem {
                base: u32_32_info.image_base,
                data: &mut u32_32_mem,
            },
        ));
        mems.push((
            "mss32.dll",
            mss_info.image_base,
            mss_info.directories[img::DIRECTORY_EXPORT],
            SliceMem {
                base: mss_info.image_base,
                data: &mut mss_mem,
            },
        ));
        mems.push((
            "advapi32.dll",
            adv_info.image_base,
            adv_info.directories[img::DIRECTORY_EXPORT],
            SliceMem {
                base: adv_info.image_base,
                data: &mut adv_mem,
            },
        ));
        mems.push((
            "ole32.dll",
            ole_info.image_base,
            ole_info.directories[img::DIRECTORY_EXPORT],
            SliceMem {
                base: ole_info.image_base,
                data: &mut ole_mem,
            },
        ));
        mems.push((
            "winmm.dll",
            wmm_info.image_base,
            wmm_info.directories[img::DIRECTORY_EXPORT],
            SliceMem {
                base: wmm_info.image_base,
                data: &mut wmm_mem,
            },
        ));
        mems.push((
            "ddraw.dll",
            dd_info.image_base,
            dd_info.directories[img::DIRECTORY_EXPORT],
            SliceMem {
                base: dd_info.image_base,
                data: &mut dd_mem,
            },
        ));
        mems.push((
            "dinput8.dll",
            di_info.image_base,
            di_info.directories[img::DIRECTORY_EXPORT],
            SliceMem {
                base: di_info.image_base,
                data: &mut di_mem,
            },
        ));
        mems.push((
            "d3d8.dll",
            d3_info.image_base,
            d3_info.directories[img::DIRECTORY_EXPORT],
            SliceMem {
                base: d3_info.image_base,
                data: &mut d3_mem,
            },
        ));
        mems.push((
            "ws2_32.dll",
            ws2_info.image_base,
            ws2_info.directories[img::DIRECTORY_EXPORT],
            SliceMem {
                base: ws2_info.image_base,
                data: &mut ws2_mem,
            },
        ));
        mems.push((
            "d3d9.dll",
            d9_info.image_base,
            d9_info.directories[img::DIRECTORY_EXPORT],
            SliceMem {
                base: d9_info.image_base,
                data: &mut d9_mem,
            },
        ));
        mems.push((
            "dsound.dll",
            ds_info.image_base,
            ds_info.directories[img::DIRECTORY_EXPORT],
            SliceMem {
                base: ds_info.image_base,
                data: &mut ds_mem,
            },
        ));
        mems.push((
            "xinput1_3.dll",
            xi_info.image_base,
            xi_info.directories[img::DIRECTORY_EXPORT],
            SliceMem {
                base: xi_info.image_base,
                data: &mut xi_mem,
            },
        ));
        mems.push((
            "eax.dll",
            eax_info.image_base,
            eax_info.directories[img::DIRECTORY_EXPORT],
            SliceMem {
                base: eax_info.image_base,
                data: &mut eax_mem,
            },
        ));
        mems.push((
            "gdi32.dll",
            gdi_info.image_base,
            gdi_info.directories[img::DIRECTORY_EXPORT],
            SliceMem {
                base: gdi_info.image_base,
                data: &mut gdi_mem,
            },
        ));
        mems.push((
            "vorbisfile.dll",
            ovf_info.image_base,
            ovf_info.directories[img::DIRECTORY_EXPORT],
            SliceMem {
                base: ovf_info.image_base,
                data: &mut ovf_mem,
            },
        ));

        let mut resolved: Vec<(String, String)> = Vec::new();
        for (dll, name) in &seen {
            let ordinal: Option<u16> = name.strip_prefix('#').and_then(|s| s.parse().ok());
            let hit = mems.iter_mut().any(|(dname, base, dir, mem)| {
                if !dname.eq_ignore_ascii_case(dll) {
                    return false;
                }
                if let Some(o) = ordinal {
                    find_export_ordinal(mem, *base, *dir, o)
                        .ok()
                        .flatten()
                        .is_some()
                } else {
                    find_export(mem, *base, *dir, name).ok().flatten().is_some()
                }
            });
            if hit {
                resolved.push((dll.clone(), name.clone()));
            }
        }
        std::eprintln!(
            "GTASA_SCOREBOARD resolved={}/221 {:?}",
            resolved.len(),
            resolved
        );
        assert_eq!(resolved.len(), 221, "SA import scoreboard regressed");
    }
}

#[cfg(test)]
mod debug_real_exe {
    #[test]
    fn parse_and_plan_user_std_test() {
        let path = concat!(env!("CARGO_MANIFEST_DIR"), "/../user_std_test/target/x86_64-pc-windows-gnu/release/user_std_test.exe");
        let Ok(data) = std::fs::read(path) else {
            return;
        };
        let info = super::parse_pe(&data).expect("parse_pe user_std_test");
        assert!(info.is_64);
        let plan = super::load_plan(&info).expect("load_plan user_std_test");
        assert!(plan.segment_count >= 5);
        assert_eq!(plan.image_base, 0x140000000);
    }
}
