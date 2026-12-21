//! 32-level preemptive priority scheduler policy (M4, pure logic).
//!
//! Model (NT-like, simplified and deterministic):
//! - Priorities 0..=31 (higher wins); `Ready` queues are per-level FIFO.
//! - Quantum: `QUANTUM_TICKS` timer ticks per slice. On expiry the
//!   running thread rejoins the *tail* of its level and the scheduler
//!   picks the head of the highest non-empty level (which may be the
//!   same thread — then it simply continues with a fresh quantum).
//! - Priority preemption: if a higher-priority thread is Ready, the
//!   next `tick` preempts immediately (before quantum expiry).
//! - Blocked threads are outside ready queues (scheduler `block` /
//!   `wake`); `wake` inserts at the tail of its level.
//!
//! The timer-interrupt path in the kernel calls `tick` (accounting +
//! decision); actually performing a context switch from IRQ context
//! is gated on the M4.2 frame model (see STATE.md) — this policy
//! layer is the tested contract either way.

use ntabi::{KernelResult, NtStatus};

/// Number of priority levels (NT: 32).
pub const NUM_PRIORITIES: usize = 32;
/// Ticks per quantum (NT default ≈ 6 × 10 ms slices at 100 Hz).
pub const QUANTUM_TICKS: u32 = 6;
/// Tracked-thread capacity (early kernel; grows with dynamic pools).
pub const MAX_THREADS: usize = 64;
/// Per-level ready-queue capacity.
pub const READY_PER_LEVEL: usize = 16;

/// Thread identifier (kernel-unique; pid of the owning process is in `ps`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct ThreadId(pub u32);

impl ThreadId {
    pub const NONE: Self = Self(u32::MAX);
    pub const fn to_u32(self) -> u32 {
        self.0
    }
}

/// Scheduler-visible thread state.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ThreadState {
    Ready,
    Running,
    Blocked,
    Terminated,
}

#[derive(Clone, Copy, Debug)]
struct SchedThread {
    id: ThreadId,
    priority: u8,
    quantum_remaining: u32,
    state: ThreadState,
    used: bool,
}

const EMPTY_THREAD: SchedThread = SchedThread {
    id: ThreadId::NONE,
    priority: 0,
    quantum_remaining: 0,
    state: ThreadState::Terminated,
    used: false,
};

#[derive(Clone, Copy, Debug)]
struct ReadyQueue {
    ids: [u32; READY_PER_LEVEL],
    count: usize,
}

impl ReadyQueue {
    const fn new() -> Self {
        Self {
            ids: [0; READY_PER_LEVEL],
            count: 0,
        }
    }

    fn push_tail(&mut self, id: u32) -> KernelResult<()> {
        if self.count >= self.ids.len() {
            return Err(NtStatus::BUFFER_TOO_SMALL);
        }
        self.ids[self.count] = id;
        self.count += 1;
        Ok(())
    }

    fn pop_head(&mut self) -> Option<u32> {
        if self.count == 0 {
            return None;
        }
        let first = self.ids[0];
        self.ids.copy_within(1..self.count, 0);
        self.count -= 1;
        Some(first)
    }

    fn remove(&mut self, id: u32) -> bool {
        let Some(pos) = self.ids[..self.count].iter().position(|&t| t == id) else {
            return false;
        };
        self.ids.copy_within(pos + 1..self.count, pos);
        self.count -= 1;
        true
    }
}

/// Outcome of one scheduler tick.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TickOutcome {
    /// Running thread continues (same id, or none running).
    Continue(Option<ThreadId>),
    /// Preempt `from` in favour of `to`.
    Preempt { from: ThreadId, to: ThreadId },
}

/// The scheduler proper (single-CPU v1; SMP affinity is a later phase).
pub struct Scheduler {
    threads: [SchedThread; MAX_THREADS],
    ready: [ReadyQueue; NUM_PRIORITIES],
    current: ThreadId,
}

impl Scheduler {
    pub const fn new() -> Self {
        Self {
            threads: [EMPTY_THREAD; MAX_THREADS],
            ready: [ReadyQueue::new(); NUM_PRIORITIES],
            current: ThreadId::NONE,
        }
    }

    fn slot_mut(&mut self, id: ThreadId) -> KernelResult<&mut SchedThread> {
        self.threads
            .iter_mut()
            .find(|t| t.used && t.id == id)
            .ok_or(NtStatus::INVALID_PARAMETER)
    }

    fn slot(&self, id: ThreadId) -> KernelResult<&SchedThread> {
        self.threads
            .iter()
            .find(|t| t.used && t.id == id)
            .ok_or(NtStatus::INVALID_PARAMETER)
    }

    pub fn current(&self) -> KernelResult<ThreadId> {
        if self.current == ThreadId::NONE {
            Err(NtStatus::INVALID_PARAMETER)
        } else {
            Ok(self.current)
        }
    }

    pub fn state_of(&self, id: ThreadId) -> KernelResult<ThreadState> {
        Ok(self.slot(id)?.state)
    }

    /// Copy a `(id, priority, state)` row per registered thread into
    /// `out` (slot order), returning the count copied. Read-only
    /// introspection for diagnostics/Task Manager snapshots; safe to
    /// call from any context that can read the scheduler (the tick
    /// hook may update state bytes concurrently on the same CPU —
    /// worst case a stale state word, never memory-unsafe since all
    /// fields are plain copies).
    pub fn snapshot(&self, out: &mut [(u32, u8, ThreadState)]) -> usize {
        let mut n = 0usize;
        for t in &self.threads {
            if t.used && n < out.len() {
                out[n] = (t.id.0, t.priority, t.state);
                n += 1;
            }
        }
        n
    }

    pub fn priority_of(&self, id: ThreadId) -> KernelResult<u8> {
        Ok(self.slot(id)?.priority)
    }

    /// Register a thread (starts `Ready` if `make_ready`, else
    /// `Blocked`/not-yet-runnable until `wake`).
    pub fn add_thread(&mut self, id: ThreadId, priority: u8, make_ready: bool) -> KernelResult<()> {
        if id == ThreadId::NONE || priority as usize >= NUM_PRIORITIES {
            return Err(NtStatus::INVALID_PARAMETER);
        }
        if self.threads.iter().any(|t| t.used && t.id == id) {
            return Err(NtStatus::CONFLICTING_ADDRESSES);
        }
        let slot = self
            .threads
            .iter_mut()
            .find(|t| !t.used)
            .ok_or(NtStatus::BUFFER_TOO_SMALL)?;
        *slot = SchedThread {
            id,
            priority,
            quantum_remaining: QUANTUM_TICKS,
            state: if make_ready {
                ThreadState::Ready
            } else {
                ThreadState::Blocked
            },
            used: true,
        };
        if make_ready {
            self.ready[priority as usize].push_tail(id.to_u32())?;
        }
        Ok(())
    }

    /// Highest-priority Ready thread id without dequeuing it.
    fn highest_ready(&self) -> Option<ThreadId> {
        for level in (0..NUM_PRIORITIES).rev() {
            if self.ready[level].count > 0 {
                return Some(ThreadId(self.ready[level].ids[0]));
            }
        }
        None
    }

    /// Dequeue the next thread to run (highest level, FIFO head),
    /// mark it Running with a fresh quantum.
    fn dispatch_next(&mut self) -> Option<ThreadId> {
        for level in (0..NUM_PRIORITIES).rev() {
            if let Some(raw) = self.ready[level].pop_head() {
                let id = ThreadId(raw);
                if let Ok(thread) = self.slot_mut(id) {
                    thread.state = ThreadState::Running;
                    thread.quantum_remaining = QUANTUM_TICKS;
                }
                self.current = id;
                return Some(id);
            }
        }
        None
    }

    /// Mark `id` Running (dequeueing it if Ready) with a fresh
    /// quantum and make it current. Used when a thread is switched
    /// to cooperatively outside `tick` (launch paths) so scheduler
    /// state stays in sync with the physical runner. Rejects
    /// Blocked/Terminated/unknown threads.
    pub fn mark_running(&mut self, id: ThreadId) -> KernelResult<()> {
        let priority = {
            let t = self.slot_mut(id)?;
            match t.state {
                ThreadState::Ready | ThreadState::Running => {}
                _ => return Err(NtStatus::INVALID_PARAMETER),
            }
            t.priority
        };
        self.ready[priority as usize].remove(id.to_u32());
        let t = self.slot_mut(id)?;
        t.state = ThreadState::Running;
        t.quantum_remaining = QUANTUM_TICKS;
        self.current = id;
        Ok(())
    }

    /// Cooperative switch to `id`: park the current thread (if any
    /// and different) at the tail of its ready level, then mark
    /// `id` Running. The caller performs the actual context switch
    /// immediately after (single-CPU, thread context only).
    pub fn switch_to(&mut self, id: ThreadId) -> KernelResult<()> {
        // Validate target first: no half-applied switch on error.
        match self.slot(id)?.state {
            ThreadState::Ready | ThreadState::Running => {}
            _ => return Err(NtStatus::INVALID_PARAMETER),
        }
        let current = self.current;
        if current != ThreadId::NONE && current != id {
            let prio = self.priority_of(current)?;
            if let Ok(t) = self.slot_mut(current) {
                if t.state == ThreadState::Running {
                    t.state = ThreadState::Ready;
                }
            }
            self.ready[prio as usize].push_tail(current.to_u32())?;
        }
        self.mark_running(id)
    }

    /// Highest-priority Ready thread other than `exclude`, without
    /// dequeuing (used to pick a terminate-resume target).
    pub fn next_runnable_excluding(&self, exclude: ThreadId) -> Option<ThreadId> {
        for level in (0..NUM_PRIORITIES).rev() {
            for i in 0..self.ready[level].count {
                let id = ThreadId(self.ready[level].ids[i]);
                if id != exclude {
                    return Some(id);
                }
            }
        }
        None
    }

    /// Start dispatching if nothing is Running; returns the runner.
    pub fn dispatch(&mut self) -> KernelResult<ThreadId> {
        if self.current != ThreadId::NONE {
            return Ok(self.current);
        }
        self.dispatch_next().ok_or(NtStatus::INVALID_PARAMETER)
    }

    /// Wake a blocked thread (tail of its ready level). If it
    /// outranks the current runner, the next `tick` preempts.
    pub fn wake(&mut self, id: ThreadId) -> KernelResult<()> {
        let priority = {
            let t = self.slot_mut(id)?;
            if t.state != ThreadState::Blocked {
                return Err(NtStatus::INVALID_PARAMETER);
            }
            t.state = ThreadState::Ready;
            t.priority
        };
        self.ready[priority as usize].push_tail(id.to_u32())
    }

    /// Block a Ready/Running thread (removes from ready queue;
    /// a Running thread stops being current and the next dispatch
    /// is the caller's job via `dispatch`/`tick`).
    pub fn block(&mut self, id: ThreadId) -> KernelResult<()> {
        let priority = {
            let t = self.slot_mut(id)?;
            match t.state {
                ThreadState::Ready | ThreadState::Running => {}
                _ => return Err(NtStatus::INVALID_PARAMETER),
            }
            t.state = ThreadState::Blocked;
            t.priority
        };
        self.ready[priority as usize].remove(id.to_u32());
        if self.current == id {
            self.current = ThreadId::NONE;
        }
        Ok(())
    }

    /// Terminate: remove from everywhere and free the slot.
    pub fn terminate(&mut self, id: ThreadId) -> KernelResult<()> {
        let priority = self.slot(id)?.priority;
        self.ready[priority as usize].remove(id.to_u32());
        let slot = self.slot_mut(id)?;
        *slot = EMPTY_THREAD;
        if self.current == id {
            self.current = ThreadId::NONE;
        }
        Ok(())
    }

    pub fn set_priority(&mut self, id: ThreadId, priority: u8) -> KernelResult<()> {
        if priority as usize >= NUM_PRIORITIES {
            return Err(NtStatus::INVALID_PARAMETER);
        }
        let (old, state) = {
            let t = self.slot_mut(id)?;
            let old = t.priority;
            t.priority = priority;
            (old, t.state)
        };
        if state == ThreadState::Ready {
            self.ready[old as usize].remove(id.to_u32());
            self.ready[priority as usize].push_tail(id.to_u32())?;
        }
        Ok(())
    }

    /// One timer tick for the running thread.
    ///
    /// Order: (1) higher-priority Ready preempts immediately;
    /// (2) quantum decrement; (3) on expiry requeue self at tail and
    /// dispatch the highest Ready (possibly self again).
    pub fn tick(&mut self) -> TickOutcome {
        let current = self.current;
        if current == ThreadId::NONE {
            return match self.dispatch_next() {
                Some(id) => TickOutcome::Continue(Some(id)),
                None => TickOutcome::Continue(None),
            };
        }
        let current_priority = self.slot(current).map(|t| t.priority).unwrap_or(0);

        // (1) Priority preemption.
        if let Some(next) = self.highest_ready() {
            let next_priority = self.slot(next).map(|t| t.priority).unwrap_or(0);
            if next_priority > current_priority {
                // Park current at the tail of its level, dispatch next.
                if let Ok(t) = self.slot_mut(current) {
                    t.state = ThreadState::Ready;
                }
                let _ = self.ready[current_priority as usize].push_tail(current.to_u32());
                let _ = self.dispatch_next();
                return TickOutcome::Preempt {
                    from: current,
                    to: next,
                };
            }
        }

        // (2)+(3) Quantum accounting.
        let expired = match self.slot_mut(current) {
            Ok(t) => {
                t.quantum_remaining = t.quantum_remaining.saturating_sub(1);
                t.quantum_remaining == 0
            }
            Err(_) => false,
        };
        if !expired {
            return TickOutcome::Continue(Some(current));
        }
        if let Ok(t) = self.slot_mut(current) {
            t.state = ThreadState::Ready;
            t.quantum_remaining = QUANTUM_TICKS;
        }
        let _ = self.ready[current_priority as usize].push_tail(current.to_u32());
        match self.dispatch_next() {
            Some(next) if next != current => TickOutcome::Preempt {
                from: current,
                to: next,
            },
            Some(_) => TickOutcome::Continue(Some(current)),
            None => TickOutcome::Continue(Some(current)),
        }
    }
}

impl Default for Scheduler {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tid(n: u32) -> ThreadId {
        ThreadId(n)
    }

    #[test]
    fn dispatch_picks_highest_priority_fifo() {
        let mut s = Scheduler::new();
        s.add_thread(tid(1), 8, true).unwrap();
        s.add_thread(tid(2), 12, true).unwrap();
        s.add_thread(tid(3), 12, true).unwrap();
        s.add_thread(tid(4), 4, true).unwrap();
        assert_eq!(s.dispatch().unwrap(), tid(2)); // highest, FIFO head
                                                   // Block 2: next dispatch picks 3 (same level), then 1, then 4.
        s.block(tid(2)).unwrap();
        assert_eq!(s.dispatch().unwrap(), tid(3));
        s.block(tid(3)).unwrap();
        assert_eq!(s.dispatch().unwrap(), tid(1));
        s.block(tid(1)).unwrap();
        assert_eq!(s.dispatch().unwrap(), tid(4));
    }

    #[test]
    fn quantum_expiry_rotates_equal_priority() {
        let mut s = Scheduler::new();
        s.add_thread(tid(1), 8, true).unwrap();
        s.add_thread(tid(2), 8, true).unwrap();
        assert_eq!(s.dispatch().unwrap(), tid(1));
        // QUANTUM_TICKS-1 ticks: continue, then expiry rotates to 2.
        for _ in 0..QUANTUM_TICKS - 1 {
            assert_eq!(s.tick(), TickOutcome::Continue(Some(tid(1))));
        }
        assert_eq!(
            s.tick(),
            TickOutcome::Preempt {
                from: tid(1),
                to: tid(2)
            }
        );
        assert_eq!(s.current().unwrap(), tid(2));
        assert_eq!(s.state_of(tid(1)).unwrap(), ThreadState::Ready);
        // Full quantum for 2, then it rotates back to 1.
        for _ in 0..QUANTUM_TICKS - 1 {
            assert_eq!(s.tick(), TickOutcome::Continue(Some(tid(2))));
        }
        assert_eq!(
            s.tick(),
            TickOutcome::Preempt {
                from: tid(2),
                to: tid(1)
            }
        );
    }

    #[test]
    fn higher_priority_wake_preempts_immediately() {
        let mut s = Scheduler::new();
        s.add_thread(tid(1), 8, true).unwrap();
        s.add_thread(tid(2), 20, false).unwrap(); // blocked
        assert_eq!(s.dispatch().unwrap(), tid(1));
        assert_eq!(s.tick(), TickOutcome::Continue(Some(tid(1))));
        s.wake(tid(2)).unwrap();
        // Next tick preempts even though quantum remains.
        assert_eq!(
            s.tick(),
            TickOutcome::Preempt {
                from: tid(1),
                to: tid(2)
            }
        );
        assert_eq!(s.state_of(tid(1)).unwrap(), ThreadState::Ready);
    }

    #[test]
    fn lower_priority_does_not_preempt_and_quantum_self_renews() {
        let mut s = Scheduler::new();
        s.add_thread(tid(1), 16, true).unwrap();
        s.add_thread(tid(2), 4, true).unwrap();
        assert_eq!(s.dispatch().unwrap(), tid(1));
        // Wake/start low-prio ready thread never preempts tid(1);
        // after expiry tid(1) re-dispatches itself (still highest).
        for _ in 0..QUANTUM_TICKS {
            assert_eq!(s.tick(), TickOutcome::Continue(Some(tid(1))));
        }
        assert_eq!(s.current().unwrap(), tid(1));
    }

    #[test]
    fn block_wake_terminate_and_validation() {
        let mut s = Scheduler::new();
        assert!(s.add_thread(tid(1), 32, true).is_err()); // priority > 31
        assert!(s.add_thread(ThreadId::NONE, 8, true).is_err());
        s.add_thread(tid(1), 8, false).unwrap();
        assert!(s.add_thread(tid(1), 8, true).is_err()); // duplicate id
        assert!(s.wake(tid(9)).is_err()); // unknown
        s.wake(tid(1)).unwrap();
        assert!(s.wake(tid(1)).is_err()); // not blocked anymore
        assert_eq!(s.dispatch().unwrap(), tid(1));
        s.block(tid(1)).unwrap();
        assert!(s.block(tid(1)).is_err()); // already blocked
        assert!(s.dispatch().is_err()); // nothing ready
        s.terminate(tid(1)).unwrap();
        assert!(s.state_of(tid(1)).is_err());
        // Slot reusable after terminate.
        s.add_thread(tid(1), 8, true).unwrap();
        assert_eq!(s.dispatch().unwrap(), tid(1));
    }

    #[test]
    fn mark_running_and_switch_to_keep_current_consistent() {
        let mut s = Scheduler::new();
        s.add_thread(tid(1), 8, true).unwrap();
        s.add_thread(tid(2), 12, false).unwrap(); // blocked
        assert!(s.mark_running(tid(2)).is_err()); // blocked cannot run
        assert!(s.mark_running(tid(9)).is_err()); // unknown
        s.wake(tid(2)).unwrap();
        // dispatch picks highest ready: 2 (prio 12) over 1 (prio 8).
        assert_eq!(s.dispatch().unwrap(), tid(2));
        // Tick accounts against 2 (1 is Ready but lower priority).
        assert_eq!(s.tick(), TickOutcome::Continue(Some(tid(2))));
        // Cooperative switch 2→1: 2 parked Ready, 1 Running.
        s.switch_to(tid(1)).unwrap();
        assert_eq!(s.current().unwrap(), tid(1));
        assert_eq!(s.state_of(tid(2)).unwrap(), ThreadState::Ready);
        assert_eq!(s.state_of(tid(1)).unwrap(), ThreadState::Running);
        // And back 1→2 (2 was parked, not lost) with fresh quantum.
        s.switch_to(tid(2)).unwrap();
        assert_eq!(s.current().unwrap(), tid(2));
        assert_eq!(s.state_of(tid(1)).unwrap(), ThreadState::Ready);
        // Terminated thread cannot be marked/switch-target, and a
        // failed switch_to leaves current untouched.
        s.switch_to(tid(1)).unwrap();
        s.terminate(tid(2)).unwrap();
        assert!(s.mark_running(tid(2)).is_err());
        assert!(s.switch_to(tid(2)).is_err());
        assert_eq!(s.current().unwrap(), tid(1));
        assert_eq!(s.state_of(tid(1)).unwrap(), ThreadState::Running);
    }

    #[test]
    fn next_runnable_excluding_picks_highest_other() {
        let mut s = Scheduler::new();
        s.add_thread(tid(1), 8, true).unwrap();
        s.add_thread(tid(2), 16, true).unwrap();
        s.add_thread(tid(3), 16, true).unwrap();
        s.add_thread(tid(4), 4, true).unwrap();
        // Highest ready excluding the excluded one.
        assert_eq!(s.next_runnable_excluding(tid(2)), Some(tid(3)));
        assert_eq!(s.next_runnable_excluding(tid(3)), Some(tid(2)));
        assert_eq!(s.next_runnable_excluding(tid(9)), Some(tid(2)));
        // Blocked threads are invisible.
        s.block(tid(2)).unwrap();
        assert_eq!(s.next_runnable_excluding(tid(3)), Some(tid(1)));
        // Excluding the last ready thread yields None.
        s.block(tid(1)).unwrap();
        s.block(tid(4)).unwrap();
        assert_eq!(s.next_runnable_excluding(tid(3)), None);
    }

    #[test]
    fn set_priority_moves_ready_thread() {
        let mut s = Scheduler::new();
        s.add_thread(tid(1), 8, true).unwrap();
        s.add_thread(tid(2), 8, true).unwrap();
        s.set_priority(tid(2), 9).unwrap();
        assert_eq!(s.priority_of(tid(2)).unwrap(), 9);
        assert_eq!(s.dispatch().unwrap(), tid(2));
        assert!(s.set_priority(tid(2), 32).is_err());
    }

    #[test]
    fn snapshot_returns_registered_threads_only() {
        let mut s = Scheduler::new();
        let mut out = [(0u32, 0u8, ThreadState::Terminated); 4];
        assert_eq!(s.snapshot(&mut out), 0);
        s.add_thread(tid(101), 16, true).unwrap();
        s.add_thread(tid(11), 17, false).unwrap();
        s.add_thread(tid(1), 8, true).unwrap();
        let n = s.snapshot(&mut out);
        assert_eq!(n, 3);
        // Slot order = registration order; Terminated rows are gone
        // once terminate() frees the slot.
        assert_eq!(out[0], (101, 16, ThreadState::Ready));
        assert_eq!(out[1], (11, 17, ThreadState::Blocked));
        assert_eq!(out[2].0, 1);
        s.terminate(tid(101)).unwrap();
        assert_eq!(s.snapshot(&mut out), 2);
        // Truncation: a short buffer copies only what fits.
        let mut small = [(0u32, 0u8, ThreadState::Terminated); 1];
        assert_eq!(s.snapshot(&mut small), 1);
        assert_eq!(small[0].0, 11);
    }
}
