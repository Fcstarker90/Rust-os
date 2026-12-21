//! Security Identifier (SID) in NT wire format (M5).
//!
//! Wire layout: Revision(1) | SubAuthorityCount(1) |
//! IdentifierAuthority(6, big-endian) | SubAuthority[count] (u32 LE
//! each). Maximum 15 sub-authorities (NT `SID_MAX_SUB_AUTHORITIES`).

use ntabi::{KernelResult, NtStatus};

/// Maximum sub-authorities in a SID we store (NT architectural max).
pub const MAX_SUB_AUTHORITIES: usize = 15;
/// Serialized size of the largest SID (8 + 15×4).
pub const MAX_SID_BYTES: usize = 8 + MAX_SUB_AUTHORITIES * 4;

/// A parsed SID. `identifier_authority` is the 48-bit authority value
/// (e.g. 5 = NT authority, 0 = Null authority).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Sid {
    pub revision: u8,
    pub identifier_authority: u64, // low 48 bits used
    pub sub_authority_count: u8,
    pub sub_authorities: [u32; MAX_SUB_AUTHORITIES],
}

impl Sid {
    /// Construct from parts; `subs` length must be ≤ 15.
    pub fn new(revision: u8, identifier_authority: u64, subs: &[u32]) -> KernelResult<Self> {
        if revision != 1 || subs.len() > MAX_SUB_AUTHORITIES {
            return Err(NtStatus::INVALID_PARAMETER);
        }
        let mut sub_authorities = [0u32; MAX_SUB_AUTHORITIES];
        sub_authorities[..subs.len()].copy_from_slice(subs);
        Ok(Self {
            revision,
            identifier_authority: identifier_authority & 0x0000_FFFF_FFFF_FFFF,
            sub_authority_count: subs.len() as u8,
            sub_authorities,
        })
    }

    /// S-1-1-0 (Everyone).
    pub fn everyone() -> Self {
        Self::new(1, 1, &[0]).expect("static sid")
    }

    /// S-1-5-18 (LocalSystem).
    pub fn local_system() -> Self {
        Self::new(1, 5, &[18]).expect("static sid")
    }

    /// S-1-5-32-544 (Administrators).
    pub fn administrators() -> Self {
        Self::new(1, 5, &[32, 544]).expect("static sid")
    }

    /// Visible sub-authorities.
    pub fn subs(&self) -> &[u32] {
        &self.sub_authorities[..self.sub_authority_count as usize]
    }

    /// True for S-1-1-0.
    pub const fn is_everyone(&self) -> bool {
        self.identifier_authority == 1
            && self.sub_authority_count == 1
            && self.sub_authorities[0] == 0
    }

    /// Serialized wire length.
    pub const fn wire_len(&self) -> usize {
        8 + self.sub_authority_count as usize * 4
    }

    /// Serialize to wire format; returns bytes written.
    /// `out` must be at least `wire_len()` bytes.
    pub fn to_bytes(&self, out: &mut [u8]) -> KernelResult<usize> {
        if out.len() < self.wire_len() {
            return Err(NtStatus::BUFFER_TOO_SMALL);
        }
        out[0] = self.revision;
        out[1] = self.sub_authority_count;
        // IdentifierAuthority is big-endian on the wire.
        let auth = (self.identifier_authority & 0x0000_FFFF_FFFF_FFFF).to_be_bytes();
        out[2..8].copy_from_slice(&auth[2..8]);
        for (i, sub) in self.subs().iter().enumerate() {
            let o = 8 + i * 4;
            out[o..o + 4].copy_from_slice(&sub.to_le_bytes());
        }
        Ok(self.wire_len())
    }

    /// Parse a wire-format SID; validates revision, count, and length.
    pub fn from_bytes(bytes: &[u8]) -> KernelResult<Self> {
        if bytes.len() < 8 {
            return Err(NtStatus::INVALID_PARAMETER);
        }
        let revision = bytes[0];
        let count = bytes[1];
        if revision != 1 || count as usize > MAX_SUB_AUTHORITIES {
            return Err(NtStatus::INVALID_PARAMETER);
        }
        let need = 8 + count as usize * 4;
        if bytes.len() < need {
            return Err(NtStatus::INVALID_PARAMETER);
        }
        let mut auth_bytes = [0u8; 8];
        auth_bytes[2..8].copy_from_slice(&bytes[2..8]);
        let identifier_authority = u64::from_be_bytes(auth_bytes);
        let mut subs = [0u32; MAX_SUB_AUTHORITIES];
        for i in 0..count as usize {
            let o = 8 + i * 4;
            subs[i] = u32::from_le_bytes([bytes[o], bytes[o + 1], bytes[o + 2], bytes[o + 3]]);
        }
        Ok(Self {
            revision,
            identifier_authority,
            sub_authority_count: count,
            sub_authorities: subs,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wire_round_trip() {
        let sid = Sid::administrators();
        let mut buf = [0u8; MAX_SID_BYTES];
        let n = sid.to_bytes(&mut buf).unwrap();
        assert_eq!(n, 8 + 8);
        // Wire: 01 | 02 | auth 000000000005 | subs 32, 544 LE.
        assert_eq!(&buf[0..8], &[1, 2, 0, 0, 0, 0, 0, 5]);
        assert_eq!(&buf[8..12], &32u32.to_le_bytes());
        assert_eq!(&buf[12..16], &544u32.to_le_bytes());
        let parsed = Sid::from_bytes(&buf[..n]).unwrap();
        assert_eq!(parsed, sid);
        assert!(Sid::from_bytes(&buf[..7]).is_err()); // truncated
        let mut bad = buf;
        bad[1] = 99;
        assert!(Sid::from_bytes(&bad).is_err()); // count > max
        assert!(Sid::new(2, 5, &[1]).is_err()); // revision must be 1
        assert!(sid.to_bytes(&mut [0u8; 4]).is_err()); // buffer too small
    }

    #[test]
    fn well_known_sids() {
        assert!(Sid::everyone().is_everyone());
        assert_eq!(Sid::everyone().subs(), &[0]);
        assert!(Sid::local_system().is_everyone() == false);
        assert_eq!(Sid::local_system().identifier_authority, 5);
        assert_eq!(Sid::local_system().subs(), &[18]);
        assert_eq!(Sid::administrators().subs(), &[32, 544]);
        // Equality is by value including count.
        assert_ne!(Sid::everyone(), Sid::local_system());
    }
}
