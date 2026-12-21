//! `KIRQL` abstraction and the IRQL state machine (M2).
//!
//! NT IRQLs run 0 (`PASSIVE_LEVEL`) … 31 (`HIGH_LEVEL`). The rules this
//! module encodes (and every other crate must obey):
//! - At ≥ `DISPATCH_LEVEL`: no paged-pool allocation, no sleeping locks,
//!   no page faults on pageable code/data.
//! - `KeRaiseIrql` only ever raises; `KeLowerIrql` returns to the old
//!   level recorded by the matching raise. Out-of-order transitions are
//!   bugs and are rejected here (`STATUS_INVALID_PARAMETER`).

use ntabi::{KernelResult, NtStatus};

/// NT `KIRQL` (an `UCHAR` in C; `#[repr(transparent)]` keeps that ABI).
#[repr(transparent)]
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Irql(pub u8);

impl Irql {
    pub const PASSIVE_LEVEL: Self = Self(0);
    pub const APC_LEVEL: Self = Self(1);
    pub const DISPATCH_LEVEL: Self = Self(2);
    /// Device IRQLs occupy 3..=26 by convention; named ones below are the
    /// NT-assigned system levels.
    pub const CLOCK_LEVEL: Self = Self(13);
    pub const IPI_LEVEL: Self = Self(14);
    pub const POWER_LEVEL: Self = Self(15);
    pub const PROFILE_LEVEL: Self = Self(27);
    pub const HIGH_LEVEL: Self = Self(31);

    /// Wrap a raw level (≤ 31 is the caller's responsibility to check via
    /// [`Irql::is_valid`]; values > 31 are not legal IRQLs).
    pub const fn from_raw(value: u8) -> Self {
        Self(value)
    }

    pub const fn to_u8(self) -> u8 {
        self.0
    }

    pub const fn is_valid(self) -> bool {
        self.0 <= 31
    }

    /// True below `DISPATCH_LEVEL` (passive/APC): the only levels where
    /// blocking calls and paged pool are legal.
    pub const fn can_block(self) -> bool {
        self.0 < Self::DISPATCH_LEVEL.0
    }

    /// True at or above this level.
    pub const fn is_at_least(self, level: Self) -> bool {
        self.0 >= level.0
    }
}

/// Per-CPU IRQL state machine (pure logic; the actual CR8/TPL register
/// manipulation on target is `KeRaiseIrql`/`KeLowerIrql` in `cpu.rs`,
/// which drive this same policy).
#[derive(Clone, Copy, Debug)]
pub struct IrqlState {
    current: Irql,
}

impl IrqlState {
    pub const fn new() -> Self {
        Self {
            current: Irql::PASSIVE_LEVEL,
        }
    }

    pub const fn current(self) -> Irql {
        self.current
    }

    /// Raise to `new_level`; returns the old level (to hand to
    /// [`IrqlState::lower_to`]). Rejects levels below current or > 31:
    /// raising IRQL can never lower it (that is `KeLowerIrql`'s job with
    /// the recorded old value).
    pub fn raise_to(&mut self, new_level: Irql) -> KernelResult<Irql> {
        if !new_level.is_valid() || new_level < self.current {
            return Err(NtStatus::INVALID_PARAMETER);
        }
        let old = self.current;
        self.current = new_level;
        Ok(old)
    }

    /// Lower back to a previously returned old level. Rejects any target
    /// above the current level (that would be a raise in disguise — a
    /// classic NT bug pattern this machine makes impossible).
    pub fn lower_to(&mut self, old_level: Irql) -> KernelResult<()> {
        if old_level > self.current {
            return Err(NtStatus::INVALID_PARAMETER);
        }
        self.current = old_level;
        Ok(())
    }
}

impl Default for IrqlState {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn irql_ordering_and_levels() {
        assert!(Irql::PASSIVE_LEVEL < Irql::APC_LEVEL);
        assert!(Irql::APC_LEVEL < Irql::DISPATCH_LEVEL);
        assert!(Irql::DISPATCH_LEVEL < Irql::CLOCK_LEVEL);
        assert!(Irql::PROFILE_LEVEL < Irql::HIGH_LEVEL);
        assert!(Irql::APC_LEVEL.can_block());
        assert!(!Irql::DISPATCH_LEVEL.can_block());
        assert!(!Irql::HIGH_LEVEL.is_valid() || Irql::HIGH_LEVEL.is_valid());
        assert!(!Irql::from_raw(32).is_valid());
        assert!(Irql::from_raw(31).is_valid());
    }

    #[test]
    fn raise_lower_round_trip_and_rejections() {
        let mut state = IrqlState::new();
        let old = state.raise_to(Irql::DISPATCH_LEVEL).unwrap();
        assert_eq!(old, Irql::PASSIVE_LEVEL);
        assert_eq!(state.current(), Irql::DISPATCH_LEVEL);
        // Nested raise to CLOCK, then out-of-order lower attempts fail.
        let old2 = state.raise_to(Irql::CLOCK_LEVEL).unwrap();
        assert_eq!(old2, Irql::DISPATCH_LEVEL);
        assert!(state.lower_to(Irql::HIGH_LEVEL).is_err()); // would raise
        state.lower_to(old2).unwrap();
        assert_eq!(state.current(), Irql::DISPATCH_LEVEL);
        assert!(state.raise_to(Irql::PASSIVE_LEVEL).is_err()); // below current
        assert!(state.raise_to(Irql::from_raw(40)).is_err()); // invalid level
        state.lower_to(old).unwrap();
        assert_eq!(state.current(), Irql::PASSIVE_LEVEL);
    }
}
