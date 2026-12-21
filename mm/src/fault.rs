//! Page-fault classification (M3): decode CR2 + the hardware error
//! code into a structured decision for the HAL exception path.
//!
//! M3 scope is deliberately honest: there is no per-process address
//! space or demand pager yet (those land with M4 processes / M6
//! syscalls), so *every* decoded fault currently routes to BugCheck
//! with the full CR2/error context — never a silent retry loop. The
//! decode + canonical validation + decision enum are the stable
//! contract the future demand pager plugs into (`FaultAction`
//! gains `DemandZero`/`CopyOnWrite` arms without changing callers).

use crate::paging::is_canonical;
use ntabi::{KernelResult, NtStatus};

/// Decoded #PF inputs (SDM Vol. 3A §6.15 error-code bits).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PageFaultInfo {
    /// CR2: linear address that faulted.
    pub address: u64,
    /// Error bit 0: 0 = non-present page, 1 = protection violation.
    pub present: bool,
    /// Error bit 1: access was a write.
    pub write: bool,
    /// Error bit 2: access was from user mode (CPL 3).
    pub user_mode: bool,
    /// Error bit 3: reserved-bit violation in a paging entry.
    pub reserved_violation: bool,
    /// Error bit 4: fault occurred on instruction fetch.
    pub instruction_fetch: bool,
}

/// What the handler should do with a decoded fault.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FaultAction {
    /// Terminate via BugCheck with the decoded context (all M3 faults).
    BugCheck,
}

/// Decode (address, error_code); non-canonical addresses are rejected
/// here so the handler can BugCheck them as a distinct failure class.
pub fn decode(address: u64, error_code: u64) -> KernelResult<PageFaultInfo> {
    if !is_canonical(address) {
        return Err(NtStatus::INVALID_PARAMETER);
    }
    Ok(PageFaultInfo {
        address,
        present: error_code & (1 << 0) != 0,
        write: error_code & (1 << 1) != 0,
        user_mode: error_code & (1 << 2) != 0,
        reserved_violation: error_code & (1 << 3) != 0,
        instruction_fetch: error_code & (1 << 4) != 0,
    })
}

/// M3 decision: always BugCheck (see module docs). Kept as a function
/// (not inlined at the call site) so M6 demand paging extends exactly
/// one place.
pub const fn decide(_info: &PageFaultInfo) -> FaultAction {
    FaultAction::BugCheck
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn decode_error_bits() {
        // Kernel write to present RX page: P=1,W=1,U=0,R=0,I=0 → 0b00011
        let f = decode(0xFFFF_8000_0000_1000, 0b0_0011).unwrap();
        assert!(f.present && f.write);
        assert!(!f.user_mode && !f.instruction_fetch && !f.reserved_violation);
        // User instruction fetch of non-present page: I=1,U=1 → 0b10100
        let f = decode(0x0000_0000_0040_0000, 0b1_0100).unwrap();
        assert!(!f.present && f.user_mode && f.instruction_fetch);
        assert!(!f.write);
        // Reserved-bit violation bit (P=1, U=0, R=1 → 0b01001 with W=0;
        // use 0b01101 = P|U|R to also cover user+reserved).
        let f = decode(0xFFFF_8000_0000_0000, 0b0_1101).unwrap();
        assert!(f.present && f.reserved_violation && f.user_mode);
        assert!(!f.write && !f.instruction_fetch);
    }

    #[test]
    fn decode_rejects_noncanonical() {
        assert!(decode(0x0000_8000_0000_0000, 0).is_err());
        assert!(decode(0xFFFF_7FFF_FFFF_F000, 0).is_err());
        assert!(decode(0xFFFF_FFFF_8000_0000, 0).is_ok());
        assert!(decode(0x0000_7FFF_FFFF_FFFF, 0).is_ok());
    }

    #[test]
    fn decision_is_bugcheck_in_m3() {
        let f = decode(0x1000, 0).unwrap();
        assert_eq!(decide(&f), FaultAction::BugCheck);
    }
}
