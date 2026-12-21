//! User-pointer probing and single-copy transfer (M6).
//!
//! Probe math is pure (host-tested); the actual memory access goes
//! through the [`UserMemory`] trait — the kernel binds it to
//! identity-window volatile accesses for its own (M6-smoke) copies,
//! and process address spaces bind it per-CR3 from M7.

use ntabi::{KernelResult, NtStatus};

/// First address above the user half (canonical low-half boundary).
/// Any user pointer must satisfy `addr + size <= USER_ADDRESS_LIMIT`
/// with no overflow — kernel-half (`0xFFFF...`) addresses therefore
/// always fail probing.
pub const USER_ADDRESS_LIMIT: u64 = 0x0000_8000_0000_0000;

/// 48-bit canonicality (mirrors `mm::paging::is_canonical`; duplicated
/// as a const fn here so `nt` stays free of a `mm` dependency — the
/// *values* are the contract, cross-checked by tests in both crates).
pub const fn is_canonical_user(addr: u64) -> bool {
    let top = addr >> 47;
    top == 0 // user half only: bit47=0 and everything above zero
}

/// Validate `[addr, addr+size)` as a user range with `alignment`.
/// Returns `(start, end)`. Zero-size ranges are allowed at any
/// canonical in-bounds address including null (documented NT-like
/// tolerance for empty buffers). Probe failures are
/// `STATUS_ACCESS_VIOLATION` (what NT returns from ProbeFor* faults).
pub fn probe_range(addr: u64, size: u64, alignment: u64) -> KernelResult<(u64, u64)> {
    if alignment == 0 || !alignment.is_power_of_two() {
        return Err(NtStatus::INVALID_PARAMETER);
    }
    if addr % alignment != 0 {
        return Err(NtStatus::ACCESS_VIOLATION);
    }
    if !is_canonical_user(addr) {
        return Err(NtStatus::ACCESS_VIOLATION);
    }
    let end = addr.checked_add(size).ok_or(NtStatus::ACCESS_VIOLATION)?;
    if end > USER_ADDRESS_LIMIT {
        return Err(NtStatus::ACCESS_VIOLATION);
    }
    // addr==0 with size>0: null deref is never a valid user buffer.
    if addr == 0 && size != 0 {
        return Err(NtStatus::ACCESS_VIOLATION);
    }
    Ok((addr, end))
}

/// User-memory access backend.
///
/// Implementations perform the *actual* reads/writes.
/// `copy_from_user`/`copy_to_user` guarantee: probe first (no trait
/// call on failure), then exactly one trait read/write per copy call
/// (chunking for large buffers is the caller's loop over `dst`
/// chunks, each chunk a single read — user bytes are snapshotted
/// into kernel-owned memory before any use).
pub trait UserMemory {
    fn read(&mut self, addr: u64, buf: &mut [u8]) -> KernelResult<()>;
    fn write(&mut self, addr: u64, data: &[u8]) -> KernelResult<()>;
}

/// Copy `dst.len()` bytes from user address `uaddr` into kernel-owned
/// `dst`, after probing the whole range. Alignment 1.
pub fn copy_from_user<M: UserMemory + ?Sized>(
    mem: &mut M,
    uaddr: u64,
    dst: &mut [u8],
) -> KernelResult<()> {
    probe_range(uaddr, dst.len() as u64, 1)?;
    mem.read(uaddr, dst)
}

/// Copy `data` to user address `uaddr`, after probing the range.
pub fn copy_to_user<M: UserMemory + ?Sized>(
    mem: &mut M,
    uaddr: u64,
    data: &[u8],
) -> KernelResult<()> {
    probe_range(uaddr, data.len() as u64, 1)?;
    mem.write(uaddr, data)
}

/// Marker for plain-old-data types safe to materialize from a single
/// user copy (numeric/`repr(C)` value structs with no references or
/// padding-sensitive invariants). Implementing this for a type with
/// references/validity invariants is a soundness bug — don't.
pub unsafe trait PlainData: Copy {}

macro_rules! plain_data {
    ($($t:ty),* $(,)?) => {$(
        // SAFETY: primitives have no invalid bit patterns.
        unsafe impl PlainData for $t {}
    )*};
}
plain_data!(u8, u16, u32, u64, i32, i64, [u8; 16]);

/// Read one `T: PlainData` value from user memory: probe (with T's
/// alignment), single copy into a kernel stack slot, return the copy.
/// The user original is never re-read by this function.
pub fn read_user_value<M: UserMemory + ?Sized, T: PlainData>(
    mem: &mut M,
    uaddr: u64,
) -> KernelResult<T> {
    probe_range(
        uaddr,
        core::mem::size_of::<T>() as u64,
        core::mem::align_of::<T>() as u64,
    )?;
    let mut slot = core::mem::MaybeUninit::<T>::uninit();
    // SAFETY (copy target): slot is valid uninitialized kernel memory
    // sized exactly for T; the single read below fills it fully
    // (trait contract: read writes buf.len() bytes or errors).
    let buf = unsafe {
        core::slice::from_raw_parts_mut(slot.as_mut_ptr() as *mut u8, core::mem::size_of::<T>())
    };
    mem.read(uaddr, buf)?;
    // SAFETY: read succeeded → all bytes initialized; T: PlainData
    // has no invalid bit patterns, so the copy is a valid T.
    Ok(unsafe { slot.assume_init() })
}

/// Write one `T: PlainData` value to user memory (probe, single copy).
pub fn write_user_value<M: UserMemory + ?Sized, T: PlainData>(
    mem: &mut M,
    uaddr: u64,
    value: T,
) -> KernelResult<()> {
    probe_range(
        uaddr,
        core::mem::size_of::<T>() as u64,
        core::mem::align_of::<T>() as u64,
    )?;
    // SAFETY: T is plain data; its byte representation is fully
    // initialized for its size.
    let bytes = unsafe {
        core::slice::from_raw_parts(&value as *const T as *const u8, core::mem::size_of::<T>())
    };
    mem.write(uaddr, bytes)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Fake user memory: 64 pages from a canonical user base,
    /// present-bit per page; counts reads/writes for TOCTOU asserts.
    struct FakeUser {
        base: u64,
        data: std::vec::Vec<u8>,
        present: [bool; 64],
        reads: usize,
        writes: usize,
        mutate_on_read: bool,
    }

    impl FakeUser {
        fn new() -> Self {
            Self {
                base: 0x0000_0040_0000_0000,
                data: std::vec![0u8; 64 * 4096],
                present: [true; 64],
                reads: 0,
                writes: 0,
                mutate_on_read: false,
            }
        }
        fn offset(&self, addr: u64) -> usize {
            (addr - self.base) as usize
        }
    }

    impl UserMemory for FakeUser {
        fn read(&mut self, addr: u64, buf: &mut [u8]) -> KernelResult<()> {
            self.reads += 1;
            let off = self.offset(addr);
            if off + buf.len() > self.data.len() || !self.present[off / 4096] {
                return Err(NtStatus::ACCESS_VIOLATION);
            }
            buf.copy_from_slice(&self.data[off..off + buf.len()]);
            if self.mutate_on_read {
                // Simulate a racing writer mutating user memory *after*
                // our snapshot: the kernel copy must stay stable.
                for b in self.data[off..off + buf.len()].iter_mut() {
                    *b = 0xFF;
                }
            }
            Ok(())
        }
        fn write(&mut self, addr: u64, data: &[u8]) -> KernelResult<()> {
            self.writes += 1;
            let off = self.offset(addr);
            if off + data.len() > self.data.len() {
                return Err(NtStatus::ACCESS_VIOLATION);
            }
            self.data[off..off + data.len()].copy_from_slice(data);
            Ok(())
        }
    }

    #[test]
    fn probe_range_bounds_and_overflow() {
        assert!(probe_range(0x1000, 0x100, 1).is_ok());
        assert!(probe_range(0, 0, 1).is_ok()); // empty at null allowed
        assert_eq!(
            probe_range(0, 1, 1).unwrap_err(),
            NtStatus::ACCESS_VIOLATION
        );
        // Kernel-half address always rejected.
        assert!(probe_range(0xFFFF_8000_0000_0000u64, 8, 8).is_err());
        // Non-canonical user-half overflow region rejected.
        assert!(probe_range(0x0000_8000_0000_0000u64 - 0x100, 0x200, 1).is_err());
        // addr+size overflow wraps: rejected, never wraps to low.
        assert!(probe_range(0x0000_7FFF_FFFF_F000u64, 0xFFFF_FFFF, 1).is_err());
        // Alignment: addr must satisfy it; bad alignment param rejected.
        assert!(probe_range(0x1004, 8, 8).is_err());
        assert!(probe_range(0x1000, 8, 3).unwrap_err() == NtStatus::INVALID_PARAMETER);
        assert!(probe_range(0x1000, 8, 0).is_err());
        // Exact limit boundary: end == LIMIT is allowed.
        assert!(probe_range(USER_ADDRESS_LIMIT - 8, 8, 8).is_ok());
    }

    #[test]
    fn copy_from_user_single_read_and_snapshot() {
        let mut user = FakeUser::new();
        let base = user.base;
        user.data[0..5].copy_from_slice(b"hello");
        user.mutate_on_read = true;
        let mut kernel_buf = [0u8; 5];
        copy_from_user(&mut user, base, &mut kernel_buf).unwrap();
        assert_eq!(&kernel_buf, b"hello"); // snapshot, not post-mutation FFs
        assert_eq!(user.reads, 1); // exactly one read (no re-read)
                                   // Kernel address: probe fails before any trait access.
        let reads_before = user.reads;
        assert!(copy_from_user(&mut user, 0xFFFF_8000_0000_0000, &mut kernel_buf).is_err());
        assert_eq!(user.reads, reads_before);
    }

    #[test]
    fn read_write_user_values() {
        let mut user = FakeUser::new();
        let base = user.base;
        write_user_value(&mut user, base + 0x100, 0xDEAD_BEEFu32).unwrap();
        let v: u32 = read_user_value(&mut user, base + 0x100).unwrap();
        assert_eq!(v, 0xDEAD_BEEF);
        // Unaligned u32 read rejected (alignment 4).
        assert!(read_user_value::<_, u32>(&mut user, base + 0x101).is_err());
        // Kernel pointer write rejected at probe.
        assert!(write_user_value(&mut user, 0xFFFF_8000_0000_0000, 1u32).is_err());
    }

    #[test]
    fn copy_to_user_roundtrip() {
        let mut user = FakeUser::new();
        let base = user.base;
        copy_to_user(&mut user, base + 0x2000, b"to-user").unwrap();
        assert_eq!(&user.data[0x2000..0x2007], b"to-user");
        assert_eq!(user.writes, 1);
    }
}
