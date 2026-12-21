//! Security descriptors, ACLs/ACEs, and the access evaluator (M5).
//!
//! `check_access` implements real NT-style evaluation:
//! - No descriptor supplied → `STATUS_ACCESS_DENIED` (never a bypass).
//! - Descriptor with **null DACL** (`dacl: None`) → full grant. This
//!   is genuine NT semantics for a present descriptor — an explicit
//!   "no DACL" is a deliberate grant-all, distinct from "no
//!   descriptor", which denies. Call sites choosing one or the other
//!   are auditable in code review.
//! - Otherwise ACEs walk in order: matching deny ACEs accumulate
//!   denied bits; matching allow ACEs accumulate granted bits. Grant
//!   only when *every* desired bit is allowed and no deny matched
//!   any desired bit (deny wins regardless of ACE order in this
//!   accumulation model — conservative and documented).
//! - No token privileges bypass this function (no fake success):
//!   `SE_BACKUP` etc. do not alter DACL evaluation here.

use crate::sid::Sid;
use crate::token::AccessToken;
use ntabi::{KernelResult, NtStatus};

/// Generic access masks (NT standard rights subset used in M5).
pub mod access_mask {
    pub const GENERIC_READ: u32 = 0x8000_0000;
    pub const GENERIC_WRITE: u32 = 0x4000_0000;
    pub const GENERIC_EXECUTE: u32 = 0x2000_0000;
    pub const GENERIC_ALL: u32 = 0x1000_0000;
    pub const DELETE: u32 = 0x0001_0000;
    pub const READ_CONTROL: u32 = 0x0002_0000;
    pub const WRITE_DAC: u32 = 0x0004_0000;
    pub const WRITE_OWNER: u32 = 0x0008_0000;
    pub const SYNCHRONIZE: u32 = 0x0010_0000;
}

/// ACE kind.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AceKind {
    Allowed,
    Denied,
}

/// One access-control entry.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Ace {
    pub kind: AceKind,
    pub sid: Sid,
    pub mask: u32,
}

impl Ace {
    pub const fn allow(sid: Sid, mask: u32) -> Self {
        Self {
            kind: AceKind::Allowed,
            sid,
            mask,
        }
    }
    pub const fn deny(sid: Sid, mask: u32) -> Self {
        Self {
            kind: AceKind::Denied,
            sid,
            mask,
        }
    }
}

/// Maximum ACEs in an M5 ACL.
pub const MAX_ACES: usize = 16;

/// An ordered DACL.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Acl {
    pub aces: [Ace; MAX_ACES],
    pub count: u8,
}

impl Acl {
    pub const fn empty() -> Self {
        Self {
            aces: [Ace {
                kind: AceKind::Allowed,
                sid: Sid {
                    revision: 1,
                    identifier_authority: 0,
                    sub_authority_count: 0,
                    sub_authorities: [0; crate::sid::MAX_SUB_AUTHORITIES],
                },
                mask: 0,
            }; MAX_ACES],
            count: 0,
        }
    }

    /// Append an ACE (insertion order = evaluation order).
    pub fn push(&mut self, ace: Ace) -> KernelResult<()> {
        if self.count as usize >= MAX_ACES {
            return Err(NtStatus::BUFFER_TOO_SMALL);
        }
        self.aces[self.count as usize] = ace;
        self.count += 1;
        Ok(())
    }

    pub fn aces(&self) -> &[Ace] {
        &self.aces[..self.count as usize]
    }
}

/// Security descriptor (owner/group/DACL; SACL tracked as present-or-not
/// only — auditing itself is out of M5 scope, and its presence never
/// grants access).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SecurityDescriptor {
    pub owner: Sid,
    pub group: Sid,
    /// `None` = null DACL (grant-all per NT semantics; see module docs).
    /// `Some(empty)` = empty DACL (deny-all except via owner rules we
    /// deliberately do not implement — deny is the safe default).
    pub dacl: Option<Acl>,
    pub has_sacl: bool,
}

impl SecurityDescriptor {
    /// Descriptor whose DACL grants `mask` to `sid` only.
    pub fn allowing_only(sid: Sid, mask: u32) -> KernelResult<Self> {
        let mut dacl = Acl::empty();
        dacl.push(Ace::allow(sid, mask))?;
        Ok(Self {
            owner: sid,
            group: sid,
            dacl: Some(dacl),
            has_sacl: false,
        })
    }

    /// Null-DACL descriptor (present, grants everyone everything).
    pub const fn null_dacl(owner: Sid) -> Self {
        Self {
            owner,
            group: owner,
            dacl: None,
            has_sacl: false,
        }
    }
}

/// Evaluate `desired` access for `token` against `descriptor`.
/// Returns the granted mask on success (== `desired` when it
/// succeeds; partial grants are reported as `STATUS_ACCESS_DENIED`
/// per this API's all-or-nothing contract).
pub fn check_access(
    token: &AccessToken,
    descriptor: Option<&SecurityDescriptor>,
    desired: u32,
) -> KernelResult<u32> {
    let Some(desc) = descriptor else {
        // No descriptor at all: deny. Never bypass (M5 guardrail).
        return Err(NtStatus::ACCESS_DENIED);
    };
    let Some(dacl) = &desc.dacl else {
        // Null DACL: deliberate grant-all (NT semantics, documented).
        return Ok(desired);
    };
    let mut granted: u32 = 0;
    let mut denied: u32 = 0;
    for ace in dacl.aces() {
        if !token.contains_sid(&ace.sid) {
            continue;
        }
        match ace.kind {
            AceKind::Allowed => granted |= ace.mask & desired,
            AceKind::Denied => denied |= ace.mask & desired,
        }
    }
    if denied != 0 || granted & desired != desired {
        return Err(NtStatus::ACCESS_DENIED);
    }
    Ok(granted)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sid::Sid;
    use crate::token::AccessToken;

    fn alice() -> Sid {
        Sid::new(1, 5, &[1000]).unwrap()
    }
    fn bob() -> Sid {
        Sid::new(1, 5, &[1001]).unwrap()
    }

    #[test]
    fn allow_by_user_and_group() {
        let mut dacl = Acl::empty();
        dacl.push(Ace::allow(alice(), access_mask::GENERIC_READ))
            .unwrap();
        dacl.push(Ace::allow(
            Sid::administrators(),
            access_mask::GENERIC_WRITE,
        ))
        .unwrap();
        let desc = SecurityDescriptor {
            owner: alice(),
            group: alice(),
            dacl: Some(dacl),
            has_sacl: false,
        };
        let alice_token = AccessToken::new(alice(), &[Sid::everyone()], 0).unwrap();
        assert_eq!(
            check_access(&alice_token, Some(&desc), access_mask::GENERIC_READ).unwrap(),
            access_mask::GENERIC_READ
        );
        // Alice lacks WRITE (admins group not present): denied.
        assert_eq!(
            check_access(&alice_token, Some(&desc), access_mask::GENERIC_WRITE),
            Err(NtStatus::ACCESS_DENIED)
        );
        // Admin token gets WRITE via group ACE.
        let admin = AccessToken::new(bob(), &[Sid::administrators()], 0).unwrap();
        assert!(check_access(&admin, Some(&desc), access_mask::GENERIC_WRITE).is_ok());
        // Partial request (READ|WRITE) without both grants: denied all-or-nothing.
        assert!(check_access(
            &alice_token,
            Some(&desc),
            access_mask::GENERIC_READ | access_mask::GENERIC_WRITE
        )
        .is_err());
    }

    #[test]
    fn deny_overrides_allow() {
        let mut dacl = Acl::empty();
        dacl.push(Ace::allow(Sid::everyone(), access_mask::GENERIC_READ))
            .unwrap();
        dacl.push(Ace::deny(bob(), access_mask::GENERIC_READ))
            .unwrap();
        let desc = SecurityDescriptor {
            owner: alice(),
            group: alice(),
            dacl: Some(dacl),
            has_sacl: false,
        };
        let bob_token = AccessToken::new(bob(), &[Sid::everyone()], 0).unwrap();
        assert_eq!(
            check_access(&bob_token, Some(&desc), access_mask::GENERIC_READ),
            Err(NtStatus::ACCESS_DENIED)
        );
        let alice_token = AccessToken::new(alice(), &[Sid::everyone()], 0).unwrap();
        assert!(check_access(&alice_token, Some(&desc), access_mask::GENERIC_READ).is_ok());
    }

    #[test]
    fn null_dacl_grants_but_missing_descriptor_denies() {
        let token = AccessToken::new(alice(), &[], 0).unwrap();
        let null_dacl = SecurityDescriptor::null_dacl(alice());
        assert_eq!(
            check_access(&token, Some(&null_dacl), access_mask::GENERIC_ALL).unwrap(),
            access_mask::GENERIC_ALL
        );
        assert_eq!(
            check_access(&token, None, access_mask::GENERIC_READ),
            Err(NtStatus::ACCESS_DENIED)
        );
        // Empty DACL denies everything.
        let empty = SecurityDescriptor {
            owner: alice(),
            group: alice(),
            dacl: Some(Acl::empty()),
            has_sacl: false,
        };
        assert!(check_access(&token, Some(&empty), access_mask::GENERIC_READ).is_err());
    }
}
