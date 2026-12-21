//! Synchronization primitives with strict IRQL discipline (M4).
//!
//! - `SpinLock`: raised to `DISPATCH_LEVEL` by acquisition; legal at
//!   any IRQL. Data access only through the guard.
//! - `FastMutex` / `Event` waits: **sleeping is illegal at ≥ DISPATCH**;
//!   attempts return `STATUS_INVALID_PARAMETER` instead of blocking
//!   (host-tested state machines; the kernel's wait-block integration
//!   enqueues the caller — see `WaitQueue`).
//! - `WaitQueue`: bounded FIFO of blocked thread ids.

use core::cell::UnsafeCell;
use core::sync::atomic::{AtomicBool, Ordering};
use hal::irq::{Irql, IrqlState};
use ntabi::{KernelResult, NtStatus};

/// Result of a wait attempt by the pure state machines.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WaitOutcome {
    /// Condition already satisfied; caller may proceed.
    Signaled,
    /// Caller must block (enqueue a wait block) — only returned at
    /// IRQL < DISPATCH_LEVEL.
    Blocked,
}

/// An IRQL-raising spin lock (KSPIN_LOCK equivalent).
pub struct SpinLock<T> {
    locked: AtomicBool,
    data: UnsafeCell<T>,
}

// SAFETY: SpinLock<T> is Sync when T: Send because all data access is
// funnelled through the guard, which holds exclusive access (atomic
// CAS) for its lifetime. UnsafeCell contents never escape except via
// the guard's DerefMut.
unsafe impl<T: Send> Sync for SpinLock<T> {}

/// RAII spin-lock guard: unlocks + lowers IRQL on drop.
pub struct SpinGuard<'a, 'b, T> {
    lock: &'a SpinLock<T>,
    old_irql: Irql,
    irql_state: &'b mut IrqlState,
}

impl<T> SpinLock<T> {
    pub const fn new(data: T) -> Self {
        Self {
            locked: AtomicBool::new(false),
            data: UnsafeCell::new(data),
        }
    }

    /// Blocking acquire: raises `irql_state` to DISPATCH_LEVEL, spins
    /// until the lock is free. Returns a guard that restores the old
    /// IRQL on drop.
    pub fn acquire<'s, 'i>(
        &'s self,
        irql_state: &'i mut IrqlState,
    ) -> KernelResult<SpinGuard<'s, 'i, T>> {
        let old = irql_state.raise_to(Irql::DISPATCH_LEVEL)?;
        while self
            .locked
            .compare_exchange_weak(false, true, Ordering::Acquire, Ordering::Relaxed)
            .is_err()
        {
            core::hint::spin_loop();
        }
        Ok(SpinGuard {
            lock: self,
            old_irql: old,
            irql_state,
        })
    }

    /// Non-blocking acquire: `STATUS_UNSUCCESSFUL` when contended.
    /// Still raises IRQL on success (and restores it on failure).
    pub fn try_acquire<'s, 'i>(
        &'s self,
        irql_state: &'i mut IrqlState,
    ) -> KernelResult<SpinGuard<'s, 'i, T>> {
        let old = irql_state.raise_to(Irql::DISPATCH_LEVEL)?;
        match self
            .locked
            .compare_exchange(false, true, Ordering::Acquire, Ordering::Relaxed)
        {
            Ok(_) => Ok(SpinGuard {
                lock: self,
                old_irql: old,
                irql_state,
            }),
            Err(_) => {
                // Restore IRQL before reporting contention.
                let _ = irql_state.lower_to(old);
                Err(NtStatus::UNSUCCESSFUL)
            }
        }
    }

    /// True when the lock is currently held (diagnostic; racy by
    /// nature — never use for synchronisation decisions).
    pub fn is_locked(&self) -> bool {
        self.locked.load(Ordering::Relaxed)
    }
}

impl<T> core::ops::Deref for SpinGuard<'_, '_, T> {
    type Target = T;
    fn deref(&self) -> &T {
        // SAFETY: guard holds the lock exclusively; the cell cannot be
        // aliased while locked (all access goes through guards).
        unsafe { &*self.lock.data.get() }
    }
}

impl<T> core::ops::DerefMut for SpinGuard<'_, '_, T> {
    fn deref_mut(&mut self) -> &mut T {
        // SAFETY: as Deref; &mut self proves unique guard access.
        unsafe { &mut *self.lock.data.get() }
    }
}

impl<T> Drop for SpinGuard<'_, '_, T> {
    fn drop(&mut self) {
        self.lock.locked.store(false, Ordering::Release);
        // Lowering to the recorded old IRQL cannot fail (it was the
        // raised-from value); ignore the result defensively.
        let _ = self.irql_state.lower_to(self.old_irql);
    }
}

/// Fast (sleeping) mutex state machine. Ownership/depth tracked as
/// data; the blocking itself is the scheduler's job (M4 wait blocks).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct FastMutex {
    owner: u32, // ThreadId raw; THREAD_ID_NONE = unowned
    depth: u32,
}

pub const THREAD_ID_NONE: u32 = u32::MAX;

impl FastMutex {
    pub const fn new() -> Self {
        Self {
            owner: THREAD_ID_NONE,
            depth: 0,
        }
    }

    pub const fn owner(&self) -> u32 {
        self.owner
    }

    pub const fn depth(&self) -> u32 {
        self.depth
    }

    /// Try-consistent acquire: re-entrant for the owner; at ≥DISPATCH
    /// a contended acquire is an error (must never sleep there).
    pub fn acquire(&mut self, current: u32, irql: Irql) -> KernelResult<WaitOutcome> {
        if self.owner == THREAD_ID_NONE {
            self.owner = current;
            self.depth = 1;
            return Ok(WaitOutcome::Signaled);
        }
        if self.owner == current {
            self.depth += 1;
            return Ok(WaitOutcome::Signaled);
        }
        if !irql.can_block() {
            return Err(NtStatus::INVALID_PARAMETER);
        }
        Ok(WaitOutcome::Blocked)
    }

    /// Release one level; `STATUS_INVALID_PARAMETER` if `current`
    /// does not own the mutex (NT would BugCheck — we track the
    /// state machine strictly instead of corrupting it).
    pub fn release(&mut self, current: u32) -> KernelResult<()> {
        if self.owner != current {
            return Err(NtStatus::INVALID_PARAMETER);
        }
        self.depth -= 1;
        if self.depth == 0 {
            self.owner = THREAD_ID_NONE;
        }
        Ok(())
    }
}

impl Default for FastMutex {
    fn default() -> Self {
        Self::new()
    }
}

/// Event (auto/manual reset). Set/reset are IRQL-free; *waiting*
/// follows the same no-sleep-at-DISPATCH rule as the mutex.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Event {
    signaled: bool,
    manual_reset: bool,
}

impl Event {
    pub const fn new(manual_reset: bool, signaled: bool) -> Self {
        Self {
            signaled,
            manual_reset,
        }
    }

    pub const fn is_signaled(&self) -> bool {
        self.signaled
    }

    pub fn wait(&mut self, irql: Irql) -> KernelResult<WaitOutcome> {
        if self.signaled {
            if !self.manual_reset {
                self.signaled = false; // auto-reset consumed
            }
            return Ok(WaitOutcome::Signaled);
        }
        if !irql.can_block() {
            return Err(NtStatus::INVALID_PARAMETER);
        }
        Ok(WaitOutcome::Blocked)
    }

    /// Signal; returns true if waiters should be woken (was unsignaled).
    pub fn set(&mut self) -> bool {
        let was = self.signaled;
        self.signaled = true;
        !was
    }

    pub fn reset(&mut self) {
        self.signaled = false;
    }

    /// Pulse: signal then immediately clear (auto-reset semantics:
    /// wakes current waiters only — tracked as state for the
    /// scheduler integration in M4; waiters dequeue in `WaitQueue`).
    pub fn pulse(&mut self) {
        self.signaled = false;
    }
}

/// Bounded FIFO of waiting thread ids (wait-block queue).
#[derive(Clone, Copy, Debug)]
pub struct WaitQueue {
    ids: [u32; 16],
    count: usize,
}

impl WaitQueue {
    pub const fn new() -> Self {
        Self {
            ids: [0; 16],
            count: 0,
        }
    }

    pub fn len(&self) -> usize {
        self.count
    }

    pub fn is_empty(&self) -> bool {
        self.count == 0
    }

    /// Enqueue a blocked thread. Duplicates and overflow rejected.
    pub fn enqueue(&mut self, thread_id: u32) -> KernelResult<()> {
        if thread_id == THREAD_ID_NONE {
            return Err(NtStatus::INVALID_PARAMETER);
        }
        if self.ids[..self.count].contains(&thread_id) {
            return Err(NtStatus::CONFLICTING_ADDRESSES);
        }
        if self.count >= self.ids.len() {
            return Err(NtStatus::BUFFER_TOO_SMALL);
        }
        self.ids[self.count] = thread_id;
        self.count += 1;
        Ok(())
    }

    /// Remove a specific thread (timeout/cancel path).
    pub fn remove(&mut self, thread_id: u32) -> bool {
        let Some(pos) = self.ids[..self.count].iter().position(|&t| t == thread_id) else {
            return false;
        };
        self.ids.copy_within(pos + 1..self.count, pos);
        self.count -= 1;
        true
    }

    /// Wake the longest-waiting thread (FIFO).
    pub fn signal_one(&mut self) -> Option<u32> {
        if self.count == 0 {
            return None;
        }
        let first = self.ids[0];
        self.ids.copy_within(1..self.count, 0);
        self.count -= 1;
        Some(first)
    }

    /// Wake all waiters; returns how many.
    pub fn signal_all(&mut self) -> usize {
        let n = self.count;
        self.count = 0;
        n
    }
}

impl Default for WaitQueue {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn spinlock_raises_and_restores_irql() {
        let lock = SpinLock::new(41u32);
        let mut irql = IrqlState::new();
        {
            let mut guard = lock.acquire(&mut irql).unwrap();
            // (IRQL is DISPATCH_LEVEL here by construction; the guard
            // holds the &mut IrqlState so it can't be read directly.)
            *guard += 1;
            assert_eq!(*guard, 42);
            assert!(lock.is_locked());
            // try_acquire on a held lock fails and restores IRQL.
            let mut irql2 = IrqlState::new();
            assert!(lock.try_acquire(&mut irql2).is_err());
            assert_eq!(irql2.current(), Irql::PASSIVE_LEVEL);
        }
        assert_eq!(irql.current(), Irql::PASSIVE_LEVEL);
        assert!(!lock.is_locked());
        let guard = lock.acquire(&mut irql).unwrap();
        assert_eq!(*guard, 42);
    }

    #[test]
    fn mutex_reentrancy_and_irql_gate() {
        let mut m = FastMutex::new();
        assert_eq!(
            m.acquire(7, Irql::PASSIVE_LEVEL).unwrap(),
            WaitOutcome::Signaled
        );
        assert_eq!(
            m.acquire(7, Irql::DISPATCH_LEVEL).unwrap(),
            WaitOutcome::Signaled // re-entrant owner: fine at any IRQL
        );
        assert_eq!(m.depth(), 2);
        // Contended at DISPATCH: rejected, never blocks.
        assert_eq!(
            m.acquire(8, Irql::DISPATCH_LEVEL),
            Err(NtStatus::INVALID_PARAMETER)
        );
        // Contended at PASSIVE: caller blocks (scheduler enqueues).
        assert_eq!(
            m.acquire(8, Irql::PASSIVE_LEVEL).unwrap(),
            WaitOutcome::Blocked
        );
        // Non-owner release rejected.
        assert!(m.release(8).is_err());
        m.release(7).unwrap();
        assert_eq!(m.owner(), 7);
        m.release(7).unwrap();
        assert_eq!(m.owner(), THREAD_ID_NONE);
        assert_eq!(
            m.acquire(8, Irql::PASSIVE_LEVEL).unwrap(),
            WaitOutcome::Signaled
        );
    }

    #[test]
    fn event_auto_and_manual_reset() {
        let mut auto = Event::new(false, false);
        assert_eq!(
            auto.wait(Irql::PASSIVE_LEVEL).unwrap(),
            WaitOutcome::Blocked
        );
        assert!(auto.wait(Irql::DISPATCH_LEVEL).is_err());
        assert!(auto.set());
        assert!(!auto.set()); // already signaled
        assert_eq!(
            auto.wait(Irql::DISPATCH_LEVEL).unwrap(),
            WaitOutcome::Signaled // already signaled: legal at DISPATCH
        );
        assert!(!auto.is_signaled()); // auto-reset consumed it

        let mut manual = Event::new(true, true);
        assert_eq!(
            manual.wait(Irql::PASSIVE_LEVEL).unwrap(),
            WaitOutcome::Signaled
        );
        assert!(manual.is_signaled()); // manual reset persists
        manual.reset();
        assert!(!manual.is_signaled());
        manual.pulse();
        assert!(!manual.is_signaled());
    }

    #[test]
    fn wait_queue_fifo_and_removal() {
        let mut q = WaitQueue::new();
        q.enqueue(10).unwrap();
        q.enqueue(20).unwrap();
        q.enqueue(30).unwrap();
        assert!(q.enqueue(20).is_err()); // duplicate
        assert_eq!(q.signal_one(), Some(10));
        assert!(q.remove(30));
        assert!(!q.remove(30));
        assert_eq!(q.signal_all(), 1); // only 20 remains
        assert!(q.is_empty());
        assert_eq!(q.signal_one(), None);
        assert!(q.enqueue(THREAD_ID_NONE).is_err());
    }
}
