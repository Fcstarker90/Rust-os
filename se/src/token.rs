//! Access tokens (M5): user SID, group SIDs, enabled privileges.

use crate::sid::Sid;
use ntabi::{KernelResult, NtStatus};

/// Maximum group SIDs carried by a token in M5.
pub const MAX_GROUPS: usize = 8;
/// Token-table capacity (early kernel).
pub const MAX_TOKENS: usize = 16;

/// Privilege bit positions (NT `SE_*_PRIVILEGE` values subset).
pub mod privilege {
    pub const SE_CREATE_TOKEN: u32 = 2;
    pub const SE_BACKUP: u32 = 17;
    pub const SE_RESTORE: u32 = 18;
    pub const SE_TAKE_OWNERSHIP: u32 = 19;
    pub const SE_DEBUG: u32 = 20;
    pub const SE_LOAD_DRIVER: u32 = 10;

    pub const fn mask(bit: u32) -> u64 {
        1u64 << bit
    }
}

/// Our ACCESS_TOKEN equivalent (fields in use at M5).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct AccessToken {
    pub user_sid: Sid,
    pub groups: [Sid; MAX_GROUPS],
    pub group_count: u8,
    /// Enabled privilege mask (LUID-shaped bitmask, M5 simplification).
    pub privileges: u64,
    pub session_id: u32,
    pub primary: bool,
}

impl AccessToken {
    pub fn new(user_sid: Sid, groups: &[Sid], privileges: u64) -> KernelResult<Self> {
        if groups.len() > MAX_GROUPS {
            return Err(NtStatus::BUFFER_TOO_SMALL);
        }
        let mut gs = [Sid::everyone(); MAX_GROUPS];
        gs[..groups.len()].copy_from_slice(groups);
        Ok(Self {
            user_sid,
            groups: gs,
            group_count: groups.len() as u8,
            privileges,
            session_id: 0,
            primary: true,
        })
    }

    /// The system token (kernel init context): SYSTEM user, SYSTEM +
    /// Everyone + Administrators groups, broad privileges.
    pub fn system() -> Self {
        Self::new(
            Sid::local_system(),
            &[Sid::local_system(), Sid::everyone(), Sid::administrators()],
            u64::MAX,
        )
        .expect("static token")
    }

    pub fn group_sids(&self) -> &[Sid] {
        &self.groups[..self.group_count as usize]
    }

    /// True if this SID is the user or any group (incl. Everyone when listed).
    pub fn contains_sid(&self, sid: &Sid) -> bool {
        &self.user_sid == sid || self.group_sids().contains(sid)
    }

    /// True if privilege `bit` is enabled in this token.
    pub const fn has_privilege(&self, bit: u32) -> bool {
        self.privileges & privilege::mask(bit) != 0
    }
}

/// Fixed token table (early kernel; dynamic token objects arrive with
/// the object manager's Token type in a later milestone).
pub struct TokenTable {
    tokens: [Option<AccessToken>; MAX_TOKENS],
}

impl TokenTable {
    pub const fn new() -> Self {
        Self {
            tokens: [None; MAX_TOKENS],
        }
    }

    pub fn create(&mut self, token: AccessToken) -> KernelResult<usize> {
        for (i, slot) in self.tokens.iter_mut().enumerate() {
            if slot.is_none() {
                *slot = Some(token);
                return Ok(i);
            }
        }
        Err(NtStatus::NO_MEMORY)
    }

    pub fn get(&self, index: usize) -> KernelResult<&AccessToken> {
        self.tokens[index]
            .as_ref()
            .ok_or(NtStatus::INVALID_PARAMETER)
    }
}

impl Default for TokenTable {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sid::Sid;

    #[test]
    fn token_membership_and_privileges() {
        let token = AccessToken::new(
            Sid::new(1, 5, &[1000]).unwrap(),
            &[Sid::everyone(), Sid::administrators()],
            privilege::mask(privilege::SE_BACKUP),
        )
        .unwrap();
        assert!(token.contains_sid(&Sid::new(1, 5, &[1000]).unwrap()));
        assert!(token.contains_sid(&Sid::everyone()));
        assert!(token.contains_sid(&Sid::administrators()));
        assert!(!token.contains_sid(&Sid::local_system()));
        assert!(token.has_privilege(privilege::SE_BACKUP));
        assert!(!token.has_privilege(privilege::SE_DEBUG));
        assert!(AccessToken::system().has_privilege(privilege::SE_DEBUG));
        assert!(AccessToken::system().contains_sid(&Sid::local_system()));
    }

    #[test]
    fn token_table_round_trip() {
        let mut table = TokenTable::new();
        let idx0 = table.create(AccessToken::system()).unwrap();
        let idx1 = table
            .create(AccessToken::new(Sid::everyone(), &[], 0).unwrap())
            .unwrap();
        assert_ne!(idx0, idx1);
        assert_eq!(table.get(idx0).unwrap().user_sid, Sid::local_system());
        assert!(table.get(15).is_err());
    }
}
