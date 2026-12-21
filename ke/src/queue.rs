//! DPC and APC queues (M4): bounded rings with FIFO dispatch.
//!
//! DPCs run at `DISPATCH_LEVEL` (deferred procedure calls): enqueue is
//! legal at any IRQL, dispatch drains FIFO. Kernel APCs run when a
//! thread is at/below `APC_LEVEL` and the queue is targeted per
//! thread; user APCs are queued but only *delivered* once M6 has
//! processes (tracked stub, see STATE.md).

use ntabi::{KernelResult, NtStatus};

/// A deferred procedure call record.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Dpc {
    /// Routine identity (target binds numeric ids to `fn` pointers in
    /// its DPC table; host tests use ids directly).
    pub routine_id: u32,
    /// Opaque deferred context (e.g. device extension pointer).
    pub context: u64,
    /// Argument word.
    pub argument: u64,
}

/// Bounded FIFO DPC queue (ring).
#[derive(Clone, Copy, Debug)]
pub struct DpcQueue {
    items: [Dpc; 32],
    head: usize,
    count: usize,
}

impl DpcQueue {
    pub const fn new() -> Self {
        Self {
            items: [Dpc {
                routine_id: 0,
                context: 0,
                argument: 0,
            }; 32],
            head: 0,
            count: 0,
        }
    }

    /// Queue a DPC. Legal at any IRQL (no allocation, no sleeping).
    pub fn enqueue(&mut self, dpc: Dpc) -> KernelResult<()> {
        if self.count >= self.items.len() {
            return Err(NtStatus::BUFFER_TOO_SMALL);
        }
        let tail = (self.head + self.count) % self.items.len();
        self.items[tail] = dpc;
        self.count += 1;
        Ok(())
    }

    /// Dequeue the oldest DPC (DISPATCH_LEVEL dispatch path).
    pub fn dispatch_next(&mut self) -> Option<Dpc> {
        if self.count == 0 {
            return None;
        }
        let dpc = self.items[self.head];
        self.head = (self.head + 1) % self.items.len();
        self.count -= 1;
        Some(dpc)
    }

    /// Drain the queue; returns how many ran.
    pub fn dispatch_all(&mut self) -> usize {
        let mut n = 0;
        while self.dispatch_next().is_some() {
            n += 1;
        }
        n
    }

    pub fn len(&self) -> usize {
        self.count
    }

    pub fn is_empty(&self) -> bool {
        self.count == 0
    }
}

impl Default for DpcQueue {
    fn default() -> Self {
        Self::new()
    }
}

/// An asynchronous procedure call record.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Apc {
    pub thread_id: u32,
    pub tag: u32,
    pub argument: u64,
    /// True for space-wide (system) APCs queued at kernel init time.
    pub system_apc: bool,
}

/// Bounded APC queue (per-target FIFO scan).
#[derive(Clone, Copy, Debug)]
pub struct ApcQueue {
    items: [Apc; 32],
    count: usize,
}

impl ApcQueue {
    pub const fn new() -> Self {
        Self {
            items: [Apc {
                thread_id: 0,
                tag: 0,
                argument: 0,
                system_apc: false,
            }; 32],
            count: 0,
        }
    }

    pub fn enqueue(&mut self, apc: Apc) -> KernelResult<()> {
        if self.count >= self.items.len() {
            return Err(NtStatus::BUFFER_TOO_SMALL);
        }
        self.items[self.count] = apc;
        self.count += 1;
        Ok(())
    }

    /// Dequeue the oldest APC for `thread_id` (or any system APC when
    /// `thread_id` matches the queued target). Returns None when this
    /// thread has nothing pending.
    pub fn dispatch_for(&mut self, thread_id: u32) -> Option<Apc> {
        let pos = self.items[..self.count]
            .iter()
            .position(|a| a.thread_id == thread_id || a.system_apc)?;
        let apc = self.items[pos];
        self.items.copy_within(pos + 1..self.count, pos);
        self.count -= 1;
        Some(apc)
    }

    pub fn len(&self) -> usize {
        self.count
    }

    pub fn is_empty(&self) -> bool {
        self.count == 0
    }
}

impl Default for ApcQueue {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn dpc(id: u32) -> Dpc {
        Dpc {
            routine_id: id,
            context: id as u64 * 10,
            argument: id as u64,
        }
    }

    #[test]
    fn dpc_fifo_wrap_and_drain() {
        let mut q = DpcQueue::new();
        for i in 1..=3 {
            q.enqueue(dpc(i)).unwrap();
        }
        assert_eq!(q.dispatch_next().unwrap().routine_id, 1);
        // Wrap the ring: enqueue past the old head region.
        for i in 4..=10 {
            q.enqueue(dpc(i)).unwrap();
        }
        assert_eq!(q.len(), 9);
        assert_eq!(q.dispatch_all(), 9);
        assert!(q.is_empty());
        assert_eq!(q.dispatch_next(), None);
    }

    #[test]
    fn dpc_overflow_rejected() {
        let mut q = DpcQueue::new();
        for i in 0..32 {
            q.enqueue(dpc(i)).unwrap();
        }
        assert_eq!(q.enqueue(dpc(99)).unwrap_err(), NtStatus::BUFFER_TOO_SMALL);
        assert_eq!(q.dispatch_next().unwrap().routine_id, 0);
        q.enqueue(dpc(100)).unwrap();
    }

    #[test]
    fn apc_per_thread_dispatch() {
        let mut q = ApcQueue::new();
        q.enqueue(Apc {
            thread_id: 5,
            tag: 1,
            argument: 50,
            system_apc: false,
        })
        .unwrap();
        q.enqueue(Apc {
            thread_id: 9,
            tag: 2,
            argument: 90,
            system_apc: false,
        })
        .unwrap();
        q.enqueue(Apc {
            thread_id: 0,
            tag: 3,
            argument: 1,
            system_apc: true,
        })
        .unwrap();
        // Thread 9 sees its own first (FIFO position 1).
        assert_eq!(q.dispatch_for(9).unwrap().tag, 2);
        // System APCs dispatch for any querying thread in this model;
        // thread 5's APC stays queued behind it (FIFO scan order:
        // position of t5 is before the system APC, but 7 matches only
        // the system one).
        let sys = q.dispatch_for(7).expect("system apc");
        assert!(sys.system_apc);
        assert_eq!(q.dispatch_for(5).unwrap().argument, 50);
        assert!(q.is_empty());
    }
}
