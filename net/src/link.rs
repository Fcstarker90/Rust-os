//! Link-layer abstraction (M12) + loopback implementation.

use crate::packet::MAX_FRAME;
use ntabi::{KernelResult, NtStatus};

/// A frame-oriented link (Ethernet in/out).
pub trait LinkLayer {
    /// Transmit one complete Ethernet frame.
    fn send_frame(&mut self, frame: &[u8]) -> KernelResult<()>;
    /// Poll for one received frame into `buf`; `Ok(None)` = nothing
    /// available right now (non-blocking poll model).
    fn poll_frame(&mut self, buf: &mut [u8]) -> KernelResult<Option<usize>>;
}

/// In-memory loopback: sent frames become the next received frames.
/// Used by host tests and the kernel stack smoke (real NIC drivers
/// bind the same trait — VirtIO transport is S15).
pub struct LoopbackLink {
    queue: [[u8; MAX_FRAME]; 4],
    lens: [usize; 4],
    head: usize,
    count: usize,
    dropped: usize,
}

impl LoopbackLink {
    pub const fn new() -> Self {
        Self {
            queue: [[0; MAX_FRAME]; 4],
            lens: [0; 4],
            head: 0,
            count: 0,
            dropped: 0,
        }
    }

    pub fn dropped(&self) -> usize {
        self.dropped
    }

    /// Inject a frame as if received from the wire (test hook).
    pub fn inject(&mut self, frame: &[u8]) -> KernelResult<()> {
        self.send_frame(frame)
    }
}

impl Default for LoopbackLink {
    fn default() -> Self {
        Self::new()
    }
}

impl LinkLayer for LoopbackLink {
    fn send_frame(&mut self, frame: &[u8]) -> KernelResult<()> {
        if frame.len() > MAX_FRAME {
            return Err(NtStatus::BUFFER_TOO_SMALL);
        }
        if self.count >= self.queue.len() {
            self.dropped += 1;
            return Ok(()); // loopback queue full: drop counted (test-visible)
        }
        let tail = (self.head + self.count) % self.queue.len();
        self.queue[tail][..frame.len()].copy_from_slice(frame);
        self.lens[tail] = frame.len();
        self.count += 1;
        Ok(())
    }

    fn poll_frame(&mut self, buf: &mut [u8]) -> KernelResult<Option<usize>> {
        if self.count == 0 {
            return Ok(None);
        }
        let len = self.lens[self.head];
        if buf.len() < len {
            return Err(NtStatus::BUFFER_TOO_SMALL);
        }
        buf[..len].copy_from_slice(&self.queue[self.head][..len]);
        self.head = (self.head + 1) % self.queue.len();
        self.count -= 1;
        Ok(Some(len))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn loopback_fifo_and_bounds() {
        let mut lb = LoopbackLink::new();
        let mut buf = [0u8; 64];
        assert_eq!(lb.poll_frame(&mut buf).unwrap(), None);
        lb.send_frame(b"one").unwrap();
        lb.send_frame(b"two").unwrap();
        let n = lb.poll_frame(&mut buf).unwrap().unwrap();
        assert_eq!(&buf[..n], b"one");
        let n = lb.poll_frame(&mut buf).unwrap().unwrap();
        assert_eq!(&buf[..n], b"two");
        assert!(lb.send_frame(&[0u8; MAX_FRAME + 1]).is_err());
    }
}
