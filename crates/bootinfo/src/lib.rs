//! Bootloader → kernel handoff contract (`BootInfo` v1).
//!
//! Canonical layout record: `ABI_MAP.md` §3.1–3.2. This crate is the *only*
//! definition of these types; bootloader and kernel both depend on it.
//! Changes require a version bump, never a silent layout change.

#![no_std]

use core::mem::{align_of, offset_of, size_of};

/// Magic at `BootInfo::magic`: ASCII `"NTOS"`.
pub const BOOT_INFO_MAGIC: u32 = 0x4F54_4E54;
/// Current `BootInfo` version.
pub const BOOT_INFO_VERSION: u32 = 1;

/// UEFI GOP pixel format (`EFI_GRAPHICS_OUTPUT_PROTOCOL_PIXEL_FORMAT`).
/// Stored as the raw UEFI enum value so the firmware pixel layout is
/// preserved across the handoff; the kernel draws `0x00RRGGBB` words
/// LE which, for `Bgr`, materialize as bytes B,G,R,0 on screen.
#[repr(u32)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PixelFormat {
    Rgb = 0,      // PixelRedGreenBlueReserved8BitPerColor
    Bgr = 1,      // PixelBlueGreenRedReserved8BitPerColor (kernel word 0x00RRGGBB)
    Bitmask = 2,  // PixelBitMask
    BltOnly = 3,  // PixelBltOnly (no usable framebuffer)
    Unknown = 4,
}

/// Normalized physical-memory region kind (UEFI types are mapped to these by
/// the bootloader; the kernel never sees raw UEFI descriptor values).
/// Values are frozen in `ABI_MAP.md` §3.2.
#[repr(u32)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MemoryRegionKind {
    Usable = 0,
    Reserved = 1,
    AcpiReclaimable = 2,
    AcpiNvs = 3,
    Framebuffer = 4,
    KernelImage = 5,
    BootServices = 6,
    RuntimeServices = 7,
    Unknown = 8,
}

/// One normalized memory-map entry. See `ABI_MAP.md` §3.2.
#[repr(C)]
#[derive(Clone, Copy, Debug)]
pub struct MemoryRegion {
    /// Physical start address.
    pub start: u64,
    /// Physical end address (exclusive).
    pub end: u64,
    /// Region classification.
    pub kind: MemoryRegionKind,
    /// Must be zero; reserved for alignment/future use.
    pub reserved: u32,
}

impl MemoryRegion {
    /// Number of bytes covered by this region.
    pub const fn len(&self) -> u64 {
        self.end.wrapping_sub(self.start)
    }

    /// True if the region covers no bytes.
    pub const fn is_empty(&self) -> bool {
        self.end <= self.start
    }
}

/// Bootloader → kernel handoff block. See `ABI_MAP.md` §3.1 for offsets.
#[repr(C)]
#[derive(Clone, Copy, Debug)]
pub struct BootInfo {
    /// [`BOOT_INFO_MAGIC`].
    pub magic: u32,
    /// [`BOOT_INFO_VERSION`] at time of writing.
    pub version: u32,
    /// `size_of::<BootInfo>()` as written (lets readers handle newer writers).
    pub info_size: u32,
    /// Reserved, must be 0 in v1.
    pub flags: u32,
    /// Pointer to a `MemoryRegion` array (physical, identity-accessible at entry).
    pub memory_map_ptr: u64,
    /// Total bytes of the memory-map array.
    pub memory_map_len: u64,
    /// `size_of::<MemoryRegion>()` as written by the bootloader.
    pub memory_map_entry_size: u64,
    /// GOP framebuffer physical base, 0 if none.
    pub framebuffer_ptr: u64,
    /// Framebuffer width in pixels.
    pub framebuffer_width: u32,
    /// Framebuffer height in pixels.
    pub framebuffer_height: u32,
    /// Framebuffer pitch in bytes per row.
    pub framebuffer_pitch: u32,
    /// Bits per pixel (32 in v1 practice).
    pub framebuffer_bpp: u32,
    /// ACPI RSDP physical address, 0 if none found.
    pub rsdp_ptr: u64,
    /// UEFI System Table pointer, 0 if handed off from non-UEFI boot.
    pub uefi_system_table_ptr: u64,
    /// Physical base the kernel image was loaded at.
    pub kernel_load_base: u64,
    /// Pointer to UTF-16LE command line, 0 if none.
    pub command_line_ptr: u64,
    /// Command-line length in bytes.
    pub command_line_len: u64,
    /// Total span in bytes of the loaded kernel image (from the ELF load
    /// plan). Added during M1 before the v1 freeze had any consumers;
    /// recorded in `ABI_MAP.md` §3.1.
    pub kernel_image_size: u64,
    /// GOP pixel format as reported by the firmware (`PixelFormat`).
    /// `0` if the bootloader could not determine it; consumers assume
    /// `0x00RRGGBB` little-endian words (BGRX byte order) when unknown.
    pub framebuffer_pixel_format: u32,
}

impl BootInfo {
    /// A zeroed v1 block with magic/version/size filled in.
    pub const fn new() -> Self {
        Self {
            magic: BOOT_INFO_MAGIC,
            version: BOOT_INFO_VERSION,
            info_size: size_of::<Self>() as u32,
            flags: 0,
            memory_map_ptr: 0,
            memory_map_len: 0,
            memory_map_entry_size: size_of::<MemoryRegion>() as u64,
            framebuffer_ptr: 0,
            framebuffer_width: 0,
            framebuffer_height: 0,
            framebuffer_pitch: 0,
            framebuffer_bpp: 0,
            rsdp_ptr: 0,
            uefi_system_table_ptr: 0,
            kernel_load_base: 0,
            command_line_ptr: 0,
            command_line_len: 0,
            kernel_image_size: 0,
            framebuffer_pixel_format: 0,
        }
    }

    /// True if this block claims v1 magic/version. Version-tolerance policy
    /// (which mismatches are fatal) is kernel policy, decided in M1.
    pub const fn is_valid_v1(&self) -> bool {
        self.magic == BOOT_INFO_MAGIC && self.version == BOOT_INFO_VERSION
    }
}

impl Default for BootInfo {
    fn default() -> Self {
        Self::new()
    }
}

// --- M1 pure logic: UEFI normalization, map building, ELF load plan ---
// Everything in this section is allocation-free and host-testable; the
// bootloader and kernel are thin target-only shells over it.

use ntabi::{KernelResult, NtStatus};

/// UEFI `EFI_MEMORY_TYPE` values (UEFI spec §7.2). Only the ones the
/// normalization mapping distinguishes are named.
pub mod efi_memory_type {
    pub const RESERVED: u32 = 0;
    pub const LOADER_CODE: u32 = 1;
    pub const LOADER_DATA: u32 = 2;
    pub const BOOT_SERVICES_CODE: u32 = 3;
    pub const BOOT_SERVICES_DATA: u32 = 4;
    pub const RUNTIME_SERVICES_CODE: u32 = 5;
    pub const RUNTIME_SERVICES_DATA: u32 = 6;
    pub const CONVENTIONAL: u32 = 7;
    pub const UNUSABLE: u32 = 8;
    pub const ACPI_RECLAIMABLE: u32 = 9;
    pub const ACPI_NVS: u32 = 10;
    pub const MEMORY_MAPPED_IO: u32 = 11;
    pub const MEMORY_MAPPED_IO_PORT_SPACE: u32 = 12;
    pub const PAL_CODE: u32 = 13;
    pub const PERSISTENT: u32 = 14;
}

/// Map a UEFI memory type to the normalized kernel kind (ABI_MAP.md §3.2).
/// Persistent memory is reported `Usable`; MMIO/reserved/unusable are never
/// handed to the frame allocator.
pub const fn map_efi_memory_type(efi_type: u32) -> MemoryRegionKind {
    match efi_type {
        efi_memory_type::CONVENTIONAL | efi_memory_type::PERSISTENT => MemoryRegionKind::Usable,
        efi_memory_type::ACPI_RECLAIMABLE => MemoryRegionKind::AcpiReclaimable,
        efi_memory_type::ACPI_NVS => MemoryRegionKind::AcpiNvs,
        efi_memory_type::LOADER_CODE
        | efi_memory_type::LOADER_DATA
        | efi_memory_type::BOOT_SERVICES_CODE
        | efi_memory_type::BOOT_SERVICES_DATA => MemoryRegionKind::BootServices,
        efi_memory_type::RUNTIME_SERVICES_CODE | efi_memory_type::RUNTIME_SERVICES_DATA => {
            MemoryRegionKind::RuntimeServices
        }
        efi_memory_type::RESERVED
        | efi_memory_type::UNUSABLE
        | efi_memory_type::MEMORY_MAPPED_IO
        | efi_memory_type::MEMORY_MAPPED_IO_PORT_SPACE
        | efi_memory_type::PAL_CODE => MemoryRegionKind::Reserved,
        _ => MemoryRegionKind::Unknown,
    }
}

/// Fixed-capacity builder for the normalized memory map (no allocation:
/// the bootloader hands the kernel a flat array).
pub struct MemoryMapBuilder {
    regions: [MemoryRegion; MemoryMapBuilder::MAX_RAW],
    count: usize,
}

impl MemoryMapBuilder {
    pub const MAX_RAW: usize = 512;
    /// Regions kept after finalization (sorted + merged, so ≤ raw count).
    pub const MAX_REGIONS: usize = 512;

    pub const fn new() -> Self {
        Self {
            regions: [MemoryRegion {
                start: 0,
                end: 0,
                kind: MemoryRegionKind::Unknown,
                reserved: 0,
            }; Self::MAX_RAW],
            count: 0,
        }
    }

    /// Append one UEFI-described region (`page_count` 4 KiB pages).
    /// Zero-page regions are skipped. Overflow → `STATUS_INVALID_PARAMETER`.
    pub fn push_efi(
        &mut self,
        efi_type: u32,
        phys_start: u64,
        page_count: u64,
    ) -> KernelResult<()> {
        if page_count == 0 {
            return Ok(());
        }
        let byte_len = page_count
            .checked_mul(4096)
            .ok_or(NtStatus::INVALID_PARAMETER)?;
        let end = phys_start
            .checked_add(byte_len)
            .ok_or(NtStatus::INVALID_PARAMETER)?;
        if self.count >= Self::MAX_RAW {
            return Err(NtStatus::BUFFER_TOO_SMALL);
        }
        self.regions[self.count] = MemoryRegion {
            start: phys_start,
            end,
            kind: map_efi_memory_type(efi_type),
            reserved: 0,
        };
        self.count += 1;
        Ok(())
    }

    /// Sort by start address (insertion sort — firmware lists are nearly
    /// sorted and n is small), drop empties, and merge contiguous
    /// same-kind neighbours. Returns the finalized slice count via
    /// [`MemoryMapBuilder::regions`].
    pub fn finalize(&mut self) {
        let sorted = &mut self.regions[..self.count];
        // Insertion sort by start.
        for i in 1..sorted.len() {
            let mut j = i;
            while j > 0 && sorted[j - 1].start > sorted[j].start {
                sorted.swap(j - 1, j);
                j -= 1;
            }
        }
        let mut out: usize = 0;
        for i in 0..self.count {
            let region = self.regions[i];
            if region.is_empty() {
                continue;
            }
            if out > 0 {
                let prev = &mut self.regions[out - 1];
                if prev.kind as u32 == region.kind as u32 && prev.end == region.start {
                    prev.end = region.end;
                    continue;
                }
            }
            self.regions[out] = region;
            out += 1;
        }
        self.count = out;
    }

    /// Finalized regions (call after [`MemoryMapBuilder::finalize`]).
    pub fn regions(&self) -> &[MemoryRegion] {
        &self.regions[..self.count]
    }
}

impl Default for MemoryMapBuilder {
    fn default() -> Self {
        Self::new()
    }
}

/// Validate a `BootInfo` against an already-converted memory-map slice
/// (kernel side, after the bootloader hands over a raw pointer). Checks:
/// magic/version, entry-size fields, and that regions are sorted and
/// non-overlapping. Pointer fields themselves are kernel-checked before
/// the slice was formed.
pub fn validate_boot_info(info: &BootInfo, map: &[MemoryRegion]) -> KernelResult<()> {
    if !info.is_valid_v1() {
        return Err(NtStatus::INVALID_PARAMETER);
    }
    if info.info_size as usize != size_of::<BootInfo>() {
        return Err(NtStatus::INVALID_PARAMETER);
    }
    if info.memory_map_entry_size as usize != size_of::<MemoryRegion>() {
        return Err(NtStatus::INVALID_PARAMETER);
    }
    if info.memory_map_len as usize != map.len() * size_of::<MemoryRegion>() {
        return Err(NtStatus::INVALID_PARAMETER);
    }
    let mut prev_end = 0u64;
    for region in map {
        if region.is_empty() || region.start < prev_end {
            return Err(NtStatus::INVALID_PARAMETER);
        }
        prev_end = region.end;
    }
    Ok(())
}

/// One `PT_LOAD` segment from an ELF64 plan, expressed as offsets so the
/// loader is address-space agnostic (physical load base is chosen late).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ElfLoadSegment {
    /// Offset from the image load base to copy this segment to.
    pub dest_offset: u64,
    /// Offset into the ELF file bytes.
    pub file_offset: u64,
    /// Bytes present in the file.
    pub file_size: u64,
    /// Bytes occupied in memory (`file_size` may be smaller: zero-fill).
    pub mem_size: u64,
    /// ELF `p_flags` (R=4, W=2, X=1) — retained for M3 W^X paging.
    pub flags: u32,
}

/// Result of planning an ELF64 higher-half image load.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ElfLoadPlan {
    /// Entry offset from the image load base.
    pub entry_offset: u64,
    /// Total span in bytes to reserve at the load base (page-rounded).
    pub image_span: u64,
    pub segments: [Option<ElfLoadSegment>; 16],
    pub segment_count: usize,
}

fn elf_u16(image: &[u8], offset: u64) -> KernelResult<u16> {
    let o = offset as usize;
    let bytes = image.get(o..o + 2).ok_or(NtStatus::INVALID_PARAMETER)?;
    Ok(u16::from_le_bytes([bytes[0], bytes[1]]))
}

fn elf_u32(image: &[u8], offset: u64) -> KernelResult<u32> {
    let o = offset as usize;
    let bytes = image.get(o..o + 4).ok_or(NtStatus::INVALID_PARAMETER)?;
    Ok(u32::from_le_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]))
}

fn elf_u64(image: &[u8], offset: u64) -> KernelResult<u64> {
    let o = offset as usize;
    let bytes = image.get(o..o + 8).ok_or(NtStatus::INVALID_PARAMETER)?;
    Ok(u64::from_le_bytes([
        bytes[0], bytes[1], bytes[2], bytes[3], bytes[4], bytes[5], bytes[6], bytes[7],
    ]))
}

const ELF_PAGE_DOWN: u64 = 0xFFFu64;

/// Build the load plan for a 64-bit little-endian ELF executable
/// (`ET_EXEC` or `ET_DYN`). Destination offsets are relative to the
/// page-aligned minimum `PT_LOAD` virtual address, so a higher-half
/// linked kernel (`0xFFFF_FFFF_8000_0000…`) loads at any physical base:
/// `phys = load_base + dest_offset`, kernel jumps to
/// `load_base + entry_offset` while still identity-mapped, then switches
/// to higher-half paging itself (see `kernel/` M1 notes).
pub fn elf64_load_plan(image: &[u8]) -> KernelResult<ElfLoadPlan> {
    // ELF header: e_ident 0..16, e_type 16, e_phoff 32, e_entry 24,
    // e_phentsize 54, e_phnum 56.
    if image.len() < 64
        || image[0] != 0x7F
        || image[1] != b'E'
        || image[2] != b'L'
        || image[3] != b'F'
        || image[4] != 2 /* ELFCLASS64 */
        || image[5] != 1
    /* ELFDATA2LSB */
    {
        return Err(NtStatus::INVALID_PARAMETER);
    }
    let e_type = elf_u16(image, 16)?;
    if e_type != 2 && e_type != 3 {
        return Err(NtStatus::INVALID_PARAMETER);
    }
    let e_entry = elf_u64(image, 24)?;
    let e_phoff = elf_u64(image, 32)?;
    let e_phentsize = elf_u16(image, 54)?;
    let e_phnum = elf_u16(image, 56)?;
    if e_phentsize != 56 {
        return Err(NtStatus::INVALID_PARAMETER);
    }
    if e_phnum == 0xFFFF {
        return Err(NtStatus::NOT_SUPPORTED); // PN_XNUM not needed/allowed
    }

    // First pass: minimum page-aligned PT_LOAD vaddr.
    let mut min_vaddr: Option<u64> = None;
    for i in 0..e_phnum as u64 {
        let base = e_phoff + i * 56;
        if elf_u32(image, base)? == 1
        /* PT_LOAD */
        {
            let vaddr = elf_u64(image, base + 16)?;
            let page = vaddr & !ELF_PAGE_DOWN;
            min_vaddr = Some(match min_vaddr {
                None => page,
                Some(m) => m.min(page),
            });
        }
    }
    let min_vaddr = min_vaddr.ok_or(NtStatus::INVALID_PARAMETER)?;

    let mut plan = ElfLoadPlan {
        entry_offset: e_entry.wrapping_sub(min_vaddr),
        image_span: 0,
        segments: [None; 16],
        segment_count: 0,
    };
    if plan.entry_offset > (1u64 << 63) {
        return Err(NtStatus::INVALID_PARAMETER); // entry below image
    }
    let mut max_end = min_vaddr;
    for i in 0..e_phnum as u64 {
        let base = e_phoff + i * 56;
        if elf_u32(image, base)? != 1 {
            continue;
        }
        let p_offset = elf_u64(image, base + 8)?;
        let p_vaddr = elf_u64(image, base + 16)?;
        let p_filesz = elf_u64(image, base + 32)?;
        let p_memsz = elf_u64(image, base + 40)?;
        let p_flags = elf_u32(image, base + 4)?;
        if p_filesz > p_memsz {
            return Err(NtStatus::INVALID_PARAMETER);
        }
        let file_end = p_offset
            .checked_add(p_filesz)
            .ok_or(NtStatus::INVALID_PARAMETER)?;
        if file_end as usize > image.len() {
            return Err(NtStatus::INVALID_PARAMETER);
        }
        let seg_end = p_vaddr
            .checked_add(p_memsz)
            .ok_or(NtStatus::INVALID_PARAMETER)?;
        max_end = max_end.max(seg_end);
        if plan.segment_count >= plan.segments.len() {
            return Err(NtStatus::BUFFER_TOO_SMALL);
        }
        plan.segments[plan.segment_count] = Some(ElfLoadSegment {
            dest_offset: p_vaddr - min_vaddr,
            file_offset: p_offset,
            file_size: p_filesz,
            mem_size: p_memsz,
            flags: p_flags,
        });
        plan.segment_count += 1;
    }
    if plan.segment_count == 0 {
        return Err(NtStatus::INVALID_PARAMETER);
    }
    plan.image_span = (max_end - min_vaddr + 0xFFF) & !ELF_PAGE_DOWN;
    Ok(plan)
}

/// ACPI RSDP locator GUID (ACPI 2.0+): `8868e871-e4f1-11d3-bc22-0080c73c8881`
/// as it appears in memory (UEFI GUID fields little-endian).
pub const ACPI_RSDP_GUID_BYTES: [u8; 16] = [
    // Data1/Data2/Data3 are little-endian in UEFI wire format.
    0x71, 0xE8, 0x68, 0x88, 0xF1, 0xE4, 0xD3, 0x11, 0xBC, 0x22, 0x00, 0x80, 0xC7, 0x3C, 0x88, 0x81,
];

/// Scan UEFI configuration-table entries (24 bytes each: 16-byte GUID +
/// pointer) for the ACPI RSDP. Pure over the raw table bytes so it is
/// host-testable; returns the table pointer payload.
pub fn find_rsdp_in_config_table(table_bytes: &[u8]) -> Option<u64> {
    let mut offset = 0usize;
    while offset + 24 <= table_bytes.len() {
        let guid = &table_bytes[offset..offset + 16];
        if guid == ACPI_RSDP_GUID_BYTES {
            let p = &table_bytes[offset + 16..offset + 24];
            return Some(u64::from_le_bytes([
                p[0], p[1], p[2], p[3], p[4], p[5], p[6], p[7],
            ]));
        }
        offset += 24;
    }
    None
}

/// Desktop GOP mode requested by the bootloader.
pub const GOP_DESKTOP_WIDTH: u32 = 1280;
pub const GOP_DESKTOP_HEIGHT: u32 = 800;

/// Pure GOP mode predicate: exact desktop geometry, a direct
/// RGB/BGR-reserved pixel format (UEFI enums 0/1, not bit-mask or
/// Blt-only), and a scanline pitch that can hold the width.
pub fn gop_mode_is_desktop(
    width: u32,
    height: u32,
    pixel_format: u32,
    pixels_per_scanline: u32,
) -> bool {
    width == GOP_DESKTOP_WIDTH
        && height == GOP_DESKTOP_HEIGHT
        && (pixel_format == 0 || pixel_format == 1)
        && pixels_per_scanline >= width
}

/// General usability predicate for a GOP mode of any geometry: width > 0
/// and a scanline pitch that can hold the width. Accepts any UEFI pixel
/// format (Rgb=0, Bgr=1, BitMask=2, BltOnly=3) because some firmware/GOP
/// implementations (notably OVMF + virtio-gpu-pci) report BltOnly while
/// still exposing a valid linear `FrameBufferBase`. The actual format is
/// carried in `BootInfo.framebuffer_pixel_format` so the kernel can handle
/// it; `fb_base != 0` is validated separately before use.
pub fn gop_mode_is_usable(
    pixel_format: u32,
    pixels_per_scanline: u32,
    width: u32,
) -> bool {
    // Reject BltOnly-with-invalid-geometry and Unknown-only-as-a-last-resort
    // is handled by the caller preferring scored modes; here we only gate
    // on geometry since fb_base validity is checked by the bootloader.
    pixels_per_scanline >= width && width > 0
}

/// Extract `(FrameBufferBase, FrameBufferSize)` from raw
/// `EFI_GRAPHICS_OUTPUT_PROTOCOL_MODE` bytes (UEFI §12.9: base@24,
/// size@32). Pure so the offset contract is host-testable; the
/// bootloader supplies a 40-byte firmware-owned Mode slice.
pub fn gop_framebuffer_from_mode_bytes(mode_bytes: &[u8]) -> Option<(u64, u64)> {
    if mode_bytes.len() < 40 {
        return None;
    }
    let base = u64::from_le_bytes([
        mode_bytes[24],
        mode_bytes[25],
        mode_bytes[26],
        mode_bytes[27],
        mode_bytes[28],
        mode_bytes[29],
        mode_bytes[30],
        mode_bytes[31],
    ]);
    let size = u64::from_le_bytes([
        mode_bytes[32],
        mode_bytes[33],
        mode_bytes[34],
        mode_bytes[35],
        mode_bytes[36],
        mode_bytes[37],
        mode_bytes[38],
        mode_bytes[39],
    ]);
    Some((base, size))
}

// --- Compile-time layout contract (ABI_MAP.md §3.1–3.2) ---
const _: () = assert!(size_of::<BootInfo>() == 120);
const _: () = assert!(align_of::<BootInfo>() == 8);
const _: () = assert!(offset_of!(BootInfo, memory_map_ptr) == 16);
const _: () = assert!(offset_of!(BootInfo, framebuffer_ptr) == 40);
const _: () = assert!(offset_of!(BootInfo, framebuffer_width) == 48);
const _: () = assert!(offset_of!(BootInfo, rsdp_ptr) == 64);
const _: () = assert!(offset_of!(BootInfo, command_line_ptr) == 88);
const _: () = assert!(offset_of!(BootInfo, kernel_image_size) == 104);
const _: () = assert!(offset_of!(BootInfo, framebuffer_pixel_format) == 112);
const _: () = assert!(size_of::<MemoryRegion>() == 24);
const _: () = assert!(align_of::<MemoryRegion>() == 8);
const _: () = assert!(offset_of!(MemoryRegion, kind) == 16);

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn boot_info_offsets_match_abi_map() {
        assert_eq!(offset_of!(BootInfo, magic), 0);
        assert_eq!(offset_of!(BootInfo, version), 4);
        assert_eq!(offset_of!(BootInfo, info_size), 8);
        assert_eq!(offset_of!(BootInfo, flags), 12);
        assert_eq!(offset_of!(BootInfo, memory_map_len), 24);
        assert_eq!(offset_of!(BootInfo, memory_map_entry_size), 32);
        assert_eq!(offset_of!(BootInfo, framebuffer_height), 52);
        assert_eq!(offset_of!(BootInfo, framebuffer_pitch), 56);
        assert_eq!(offset_of!(BootInfo, framebuffer_bpp), 60);
        assert_eq!(offset_of!(BootInfo, uefi_system_table_ptr), 72);
        assert_eq!(offset_of!(BootInfo, kernel_load_base), 80);
        assert_eq!(offset_of!(BootInfo, command_line_len), 96);
        assert_eq!(offset_of!(BootInfo, kernel_image_size), 104);
        assert_eq!(offset_of!(BootInfo, framebuffer_pixel_format), 112);
        assert_eq!(size_of::<BootInfo>(), 120);
    }

    #[test]
    fn new_block_is_valid_v1_with_consistent_sizes() {
        let info = BootInfo::new();
        assert!(info.is_valid_v1());
        assert_eq!(info.info_size as usize, size_of::<BootInfo>());
        assert_eq!(
            info.memory_map_entry_size as usize,
            size_of::<MemoryRegion>()
        );
    }

    #[test]
    fn memory_region_len_and_kind_values() {
        let region = MemoryRegion {
            start: 0x1000,
            end: 0x3000,
            kind: MemoryRegionKind::Usable,
            reserved: 0,
        };
        assert_eq!(region.len(), 0x2000);
        assert!(!region.is_empty());
        assert_eq!(MemoryRegionKind::Usable as u32, 0);
        assert_eq!(MemoryRegionKind::KernelImage as u32, 5);
        assert_eq!(MemoryRegionKind::Unknown as u32, 8);
    }

    #[test]
    fn gop_framebuffer_offsets_are_mode_relative() {
        let mut mode = [0u8; 40];
        // Regression lock: FrameBufferBase/Size live in the Mode
        // struct at +24/+32 — not at protocol+24 (the Mode pointer).
        mode[24..32].copy_from_slice(&0x8000_0000u64.to_le_bytes());
        mode[32..40].copy_from_slice(&0x0040_0000u64.to_le_bytes());
        assert_eq!(
            gop_framebuffer_from_mode_bytes(&mode),
            Some((0x8000_0000, 0x0040_0000))
        );
        assert_eq!(gop_framebuffer_from_mode_bytes(&mode[..39]), None);
    }

    #[test]
    fn gop_desktop_mode_predicate() {
        assert!(gop_mode_is_desktop(1280, 800, 1, 1280));
        assert!(gop_mode_is_desktop(1280, 800, 0, 1600));
        assert!(!gop_mode_is_desktop(1024, 768, 1, 1024));
        assert!(!gop_mode_is_desktop(1280, 800, 2, 1280)); // bit-mask
        assert!(!gop_mode_is_desktop(1280, 800, 3, 1280)); // Blt-only
        assert!(!gop_mode_is_desktop(1280, 800, 1, 1279)); // short pitch
    }

    #[test]
    fn gop_mode_is_usable_predicate() {
        assert!(gop_mode_is_usable(1, 1920, 1920)); // 1080p Bgr
        assert!(gop_mode_is_usable(0, 1280, 1280)); // Rgb
        assert!(gop_mode_is_usable(3, 1920, 1920)); // BltOnly (virtio-gpu/OVMF)
        assert!(gop_mode_is_usable(2, 1920, 1920)); // BitMask
        assert!(gop_mode_is_usable(1, 2560, 1920)); // padded pitch ok
        assert!(!gop_mode_is_usable(1, 1919, 1920)); // short pitch
        assert!(!gop_mode_is_usable(1, 1920, 0)); // zero width
    }

    #[test]
    fn efi_memory_type_mapping() {
        assert_eq!(
            map_efi_memory_type(efi_memory_type::CONVENTIONAL),
            MemoryRegionKind::Usable
        );
        assert_eq!(
            map_efi_memory_type(efi_memory_type::ACPI_RECLAIMABLE),
            MemoryRegionKind::AcpiReclaimable
        );
        assert_eq!(
            map_efi_memory_type(efi_memory_type::BOOT_SERVICES_DATA),
            MemoryRegionKind::BootServices
        );
        assert_eq!(
            map_efi_memory_type(efi_memory_type::RUNTIME_SERVICES_CODE),
            MemoryRegionKind::RuntimeServices
        );
        assert_eq!(
            map_efi_memory_type(efi_memory_type::MEMORY_MAPPED_IO),
            MemoryRegionKind::Reserved
        );
        assert_eq!(map_efi_memory_type(999), MemoryRegionKind::Unknown);
    }

    #[test]
    fn memory_map_builder_sorts_merges_and_validates() {
        let mut b = MemoryMapBuilder::new();
        // Out of order + adjacent usable chunks that must merge.
        b.push_efi(efi_memory_type::CONVENTIONAL, 0x2000, 1)
            .unwrap();
        b.push_efi(efi_memory_type::CONVENTIONAL, 0x1000, 1)
            .unwrap();
        b.push_efi(efi_memory_type::ACPI_NVS, 0x3000, 2).unwrap();
        b.push_efi(efi_memory_type::RESERVED, 0x9000, 0).unwrap(); // skipped
        assert!(b.push_efi(7, u64::MAX - 0xFFF, 2).is_err()); // overflow
        b.finalize();
        let regions = b.regions();
        assert_eq!(regions.len(), 2);
        assert_eq!(regions[0].start, 0x1000);
        assert_eq!(regions[0].end, 0x3000); // merged
        assert_eq!(regions[1].kind, MemoryRegionKind::AcpiNvs);
        assert_eq!(regions[1].len(), 0x2000);

        // BootInfo validation against this map.
        let mut info = BootInfo::new();
        info.memory_map_len = (regions.len() * size_of::<MemoryRegion>()) as u64;
        assert!(validate_boot_info(&info, regions).is_ok());
        info.memory_map_len += 24;
        assert!(validate_boot_info(&info, regions).is_err());
        info.magic = 0;
        assert!(validate_boot_info(&info, regions).is_err());
    }

    /// Build a minimal synthetic ELF64 image: header + one PT_LOAD at
    /// vaddr 0xFFFF_FFFF_8000_0000 (page 0) and one at +0x2000.
    fn synthetic_elf() -> [u8; 0x4000] {
        let mut image = [0u8; 0x4000];
        image[0] = 0x7F;
        image[1] = b'E';
        image[2] = b'L';
        image[3] = b'F';
        image[4] = 2;
        image[5] = 1;
        let put16 = |img: &mut [u8], off: usize, v: u16| {
            img[off..off + 2].copy_from_slice(&v.to_le_bytes());
        };
        let put32 = |img: &mut [u8], off: usize, v: u32| {
            img[off..off + 4].copy_from_slice(&v.to_le_bytes());
        };
        let put64 = |img: &mut [u8], off: usize, v: u64| {
            img[off..off + 8].copy_from_slice(&v.to_le_bytes());
        };
        put16(&mut image, 16, 2); // ET_EXEC
        put64(&mut image, 24, 0xFFFF_FFFF_8000_1000); // e_entry
        put64(&mut image, 32, 64); // e_phoff
        put16(&mut image, 54, 56); // e_phentsize
        put16(&mut image, 56, 2); // e_phnum
                                  // phdr 0 at 64: PT_LOAD, flags RX, offset 0x1000, vaddr base, filesz=memsz=0x800
        put32(&mut image, 64, 1);
        put32(&mut image, 68, 5);
        put64(&mut image, 72, 0x1000);
        put64(&mut image, 80, 0xFFFF_FFFF_8000_0000);
        put64(&mut image, 96, 0x800);
        put64(&mut image, 104, 0x800);
        // phdr 1 at 120: PT_LOAD RW, offset 0x2000, vaddr base+0x2000, filesz 0x100 memsz 0x300
        put32(&mut image, 120, 1);
        put32(&mut image, 124, 6);
        put64(&mut image, 128, 0x2000);
        put64(&mut image, 136, 0xFFFF_FFFF_8000_2000);
        put64(&mut image, 152, 0x100);
        put64(&mut image, 160, 0x300);
        image
    }

    #[test]
    fn elf64_load_plan_parses_higher_half_image() {
        let image = synthetic_elf();
        let plan = elf64_load_plan(&image).unwrap();
        assert_eq!(plan.segment_count, 2);
        assert_eq!(plan.entry_offset, 0x1000);
        assert_eq!(plan.image_span, 0x3000);
        let s0 = plan.segments[0].unwrap();
        assert_eq!(s0.dest_offset, 0);
        assert_eq!(s0.file_offset, 0x1000);
        assert_eq!(s0.mem_size, 0x800);
        let s1 = plan.segments[1].unwrap();
        assert_eq!(s1.dest_offset, 0x2000);
        assert_eq!(s1.file_size, 0x100);
        assert_eq!(s1.mem_size, 0x300); // remainder is zero-fill
        assert_eq!(s1.flags, 6);
    }

    #[test]
    fn elf64_load_plan_rejects_garbage() {
        assert!(elf64_load_plan(&[]).is_err());
        assert!(elf64_load_plan(&[0u8; 128]).is_err());
        let mut image = synthetic_elf();
        image[4] = 1; // 32-bit class
        assert!(elf64_load_plan(&image).is_err());
    }

    #[test]
    fn rsdp_guid_scan_finds_entry() {
        let mut table = [0u8; 72];
        // Entry 1: unrelated GUID, ptr 0x1111. Entry 2: RSDP, ptr 0x2222.
        table[16..24].copy_from_slice(&0x1111u64.to_le_bytes());
        table[24..40].copy_from_slice(&ACPI_RSDP_GUID_BYTES);
        table[40..48].copy_from_slice(&0x2222u64.to_le_bytes());
        assert_eq!(find_rsdp_in_config_table(&table), Some(0x2222));
        assert_eq!(find_rsdp_in_config_table(&table[..24]), None);
        // Layout self-check: GUID string bytes as documented
        // (Data1 u32 LE = 71 E8 68 88 for 8868e871-...).
        assert_eq!(&ACPI_RSDP_GUID_BYTES[0..4], &[0x71, 0xE8, 0x68, 0x88]);
        assert_eq!(&ACPI_RSDP_GUID_BYTES[4..6], &[0xF1, 0xE4]); // Data2 LE
        assert_eq!(&ACPI_RSDP_GUID_BYTES[6..8], &[0xD3, 0x11]);
    }

    #[test]
    fn rsdp_guid_rejects_display_order() {
        // Regression lock (boot triage): GUID fields in display
        // (string) order must NOT match — firmware stores LE.
        let display_order: [u8; 16] = [
            0x88, 0x68, 0xE8, 0x71, 0xE4, 0xF1, 0x11, 0xD3, 0xBC, 0x22, 0x00, 0x80, 0xC7, 0x3C,
            0x88, 0x81,
        ];
        let mut table = [0u8; 24];
        table[0..16].copy_from_slice(&display_order);
        table[16..24].copy_from_slice(&0x3333u64.to_le_bytes());
        assert_eq!(find_rsdp_in_config_table(&table), None);
        table[0..16].copy_from_slice(&ACPI_RSDP_GUID_BYTES);
        assert_eq!(find_rsdp_in_config_table(&table), Some(0x3333));
    }

    #[test]
    fn pixel_format_enum_matches_uefi_order() {
        assert_eq!(PixelFormat::Rgb as u32, 0);
        assert_eq!(PixelFormat::Bgr as u32, 1);
        assert_eq!(PixelFormat::Bitmask as u32, 2);
        assert_eq!(PixelFormat::BltOnly as u32, 3);
        assert_eq!(PixelFormat::Unknown as u32, 4);
    }
}
