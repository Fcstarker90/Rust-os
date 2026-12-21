//! Security Reference Monitor basics (M5): SIDs, tokens, ACLs.
//!
//! The access evaluator is real NT-style DACL walking (allow/deny
//! ACEs matched against the token's user + group SIDs). There is
//! **no implicit bypass**: a missing security descriptor is
//! `STATUS_ACCESS_DENIED`, and the only grant-everything case is an
//! explicit null DACL (which is actual NT semantics for a present
//! descriptor with no DACL, documented at `acl::check_access`).

#![no_std]

pub mod acl;
pub mod sid;
pub mod token;

pub use acl::{Ace, AceKind, Acl, SecurityDescriptor};
pub use sid::Sid;
pub use token::{AccessToken, TokenTable};

/// Subsystem name (scaffold marker kept from Phase 0).
pub const NAME: &str = "se";
