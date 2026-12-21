//! Networking stack (M12): packet parsing/builders with strict
//! bounds + checksum validation, IPv4/ARP/ICMP, UDP sockets, a TCP
//! connection state machine, and an AFD/Winsock-shaped socket API.
//!
//! The stack is transport-agnostic over the [`LinkLayer`] trait
//! (loopback in tests/kernel smoke; VirtIO-Net transport is a
//! tracked stub, S15). All parsing is offset/length-checked before
//! any copy; checksums are verified on receive, never trusted.

#![no_std]

#[cfg(test)]
extern crate std;

pub mod afd;
pub mod dhcp;
pub mod link;
pub mod packet;
pub mod stack;

pub use afd::{AfdError, SocketTable};
pub use link::{LinkLayer, LoopbackLink};
pub use packet::{FrameBuf, MAX_FRAME};
pub use stack::Stack;

/// Subsystem name (scaffold marker kept from Phase 0 planning).
pub const NAME: &str = "net";
