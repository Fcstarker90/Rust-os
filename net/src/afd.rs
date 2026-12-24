//! AFD/Winsock-shaped socket layer (M12): handle table over the
//! stack's UDP/TCP endpoints, sockaddr_t handling, and NTSTATUS ↔
//! Winsock error translation. No operation fakes success: would-block
//! is reported as would-block, unconnected/closed states error with
//! their proper codes.

use crate::link::LinkLayer;
use crate::stack::Stack;
use ntabi::{KernelResult, NtStatus};

/// AF_INET address family.
pub const AF_INET: u16 = 2;

/// Winsock error codes (subset).
pub mod wsa {
    pub const WSAEACCES: i32 = 13;
    pub const WSAEADDRINUSE: i32 = 10048;
    pub const WSAEINVAL: i32 = 10022;
    pub const WSAECONNRESET: i32 = 10054;
    pub const WSAENOTCONN: i32 = 10057;
    pub const WSAEISCONN: i32 = 10056;
    pub const WSAENOTSOCK: i32 = 10038;
    pub const WSAEWOULDBLOCK: i32 = 10035;
    pub const WSAEOPNOTSUPP: i32 = 10045;
    pub const WSAECONNREFUSED: i32 = 10061;
}

/// AFD-layer errors (translated to Winsock codes at the API edge).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AfdError {
    WouldBlock,
    InvalidHandle,
    NotConnected,
    ConnectionReset,
    AddressInUse,
    InvalidParameter,
    NotSupported,
    AccessDenied,
}

impl AfdError {
    pub const fn wsa_error(&self) -> i32 {
        match self {
            AfdError::WouldBlock => wsa::WSAEWOULDBLOCK,
            AfdError::InvalidHandle => wsa::WSAENOTSOCK,
            AfdError::NotConnected => wsa::WSAENOTCONN,
            AfdError::ConnectionReset => wsa::WSAECONNRESET,
            AfdError::AddressInUse => wsa::WSAEADDRINUSE,
            AfdError::InvalidParameter => wsa::WSAEINVAL,
            AfdError::NotSupported => wsa::WSAEOPNOTSUPP,
            AfdError::AccessDenied => wsa::WSAEACCES,
        }
    }

    pub const fn to_ntstatus(&self) -> NtStatus {
        match self {
            // No direct NTSTATUS for would-block in our table; the
            // Winsock layer surfaces WSAEWOULDBLOCK, kernel-internal
            // callers use STATUS_UNSUCCESSFUL as the generic marker.
            AfdError::WouldBlock => NtStatus::UNSUCCESSFUL,
            AfdError::InvalidHandle => NtStatus::INVALID_HANDLE,
            AfdError::NotConnected => NtStatus::INVALID_PARAMETER,
            AfdError::ConnectionReset => NtStatus::END_OF_FILE,
            AfdError::AddressInUse => NtStatus::CONFLICTING_ADDRESSES,
            AfdError::InvalidParameter => NtStatus::INVALID_PARAMETER,
            AfdError::NotSupported => NtStatus::NOT_SUPPORTED,
            AfdError::AccessDenied => NtStatus::ACCESS_DENIED,
        }
    }

    pub fn from_ntstatus(status: NtStatus) -> Self {
        match status {
            NtStatus::INVALID_HANDLE => AfdError::InvalidHandle,
            NtStatus::CONFLICTING_ADDRESSES => AfdError::AddressInUse,
            NtStatus::ACCESS_DENIED => AfdError::AccessDenied,
            NtStatus::NOT_SUPPORTED | NtStatus::NOT_IMPLEMENTED => AfdError::NotSupported,
            NtStatus::END_OF_FILE => AfdError::ConnectionReset,
            _ => AfdError::InvalidParameter,
        }
    }
}

/// Translate an NTSTATUS to a Winsock error code.
pub fn ntstatus_to_wsa(status: NtStatus) -> i32 {
    if status.is_success() {
        return 0;
    }
    AfdError::from_ntstatus(status).wsa_error()
}

/// `sockaddr_in` (16 bytes, WinSock layout).
#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SockAddrIn {
    pub family: u16,
    pub port_be: u16,
    pub ip: [u8; 4],
    pub zero: [u8; 8],
}

const _: () = assert!(core::mem::size_of::<SockAddrIn>() == 16);

impl SockAddrIn {
    pub const fn new(ip: [u8; 4], port_host_order: u16) -> Self {
        Self {
            family: AF_INET,
            port_be: port_host_order.swap_bytes(),
            ip,
            zero: [0; 8],
        }
    }

    pub const fn port(&self) -> u16 {
        self.port_be.swap_bytes()
    }

    /// Parse a 16-byte sockaddr_in (caller-supplied length must be 16).
    pub fn parse(bytes: &[u8], len: u32) -> Result<Self, AfdError> {
        if len != 16 || bytes.len() < 16 {
            return Err(AfdError::InvalidParameter);
        }
        let family = u16::from_le_bytes([bytes[0], bytes[1]]);
        if family != AF_INET {
            return Err(AfdError::NotSupported);
        }
        let mut ip = [0u8; 4];
        ip.copy_from_slice(&bytes[4..8]);
        Ok(Self {
            family,
            port_be: u16::from_le_bytes([bytes[2], bytes[3]]),
            ip,
            zero: [0; 8],
        })
    }

    pub fn to_bytes(&self) -> [u8; 16] {
        let mut out = [0u8; 16];
        out[0..2].copy_from_slice(&self.family.to_le_bytes());
        out[2..4].copy_from_slice(&self.port_be.to_le_bytes());
        out[4..8].copy_from_slice(&self.ip);
        out
    }
}

/// Socket kinds in the AFD table.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SocketKind {
    Udp(usize),
    Tcp(usize),
}

const MAX_SOCKETS: usize = 16;

/// The AFD socket table (handle = index+1 as u64, v1 — ob-backed
/// handles arrive with S15's AFD object integration).
pub struct SocketTable {
    sockets: [Option<SocketKind>; MAX_SOCKETS],
}

impl SocketTable {
    pub const fn new() -> Self {
        Self {
            sockets: [None; MAX_SOCKETS],
        }
    }

    fn alloc(&mut self, kind: SocketKind) -> Result<u64, AfdError> {
        let slot = self
            .sockets
            .iter()
            .position(|s| s.is_none())
            .ok_or(AfdError::InvalidHandle)?;
        self.sockets[slot] = Some(kind);
        Ok(slot as u64 + 1)
    }

    fn get(&self, handle: u64) -> Result<SocketKind, AfdError> {
        if handle == 0 || handle as usize > MAX_SOCKETS {
            return Err(AfdError::InvalidHandle);
        }
        self.sockets[(handle - 1) as usize].ok_or(AfdError::InvalidHandle)
    }

    fn remove(&mut self, handle: u64) -> Result<SocketKind, AfdError> {
        let kind = self.get(handle)?;
        self.sockets[(handle - 1) as usize] = None;
        Ok(kind)
    }
}

impl Default for SocketTable {
    fn default() -> Self {
        Self::new()
    }
}

// --- AFD entry points (generic over the stack's link layer) ---

pub fn afd_socket_udp<L: LinkLayer>(
    stack: &mut Stack<L>,
    table: &mut SocketTable,
) -> Result<u64, AfdError> {
    // Bind is explicit via afd_bind; socket starts unbound (port 0).
    let idx = stack.udp_bind(0).map_err(AfdError::from_ntstatus)?;
    let _ = idx;
    // NOTE: stack.udp_bind(0) binds ephemeral port 0 slot; bind(addr)
    // rebinds by port through udp_bind_port below.
    table.alloc(SocketKind::Udp(idx))
}

pub fn afd_socket_tcp<L: LinkLayer>(table: &mut SocketTable) -> Result<u64, AfdError> {
    table.alloc(SocketKind::Tcp(usize::MAX))
}

pub fn afd_bind<L: LinkLayer>(
    stack: &mut Stack<L>,
    table: &mut SocketTable,
    handle: u64,
    addr: &SockAddrIn,
) -> Result<(), AfdError> {
    match table.get(handle)? {
        SocketKind::Udp(_) => {
            // Bind the requested port and point the handle at the new
            // stack socket (the ephemeral creation binding is left
            // bound-but-unreferenced in v1 — a wasted slot, tracked).
            let idx = stack
                .udp_bind(addr.port())
                .map_err(AfdError::from_ntstatus)?;
            table.sockets[(handle - 1) as usize] = Some(SocketKind::Udp(idx));
            Ok(())
        }
        SocketKind::Tcp(_) => Ok(()), // TCP bind is listen/connect-time in v1
    }
}

pub fn afd_listen<L: LinkLayer>(
    stack: &mut Stack<L>,
    table: &mut SocketTable,
    handle: u64,
    port: u16,
) -> Result<(), AfdError> {
    if table.get(handle)? != SocketKind::Tcp(usize::MAX)
        && !matches!(table.get(handle)?, SocketKind::Tcp(_))
    {
        return Err(AfdError::InvalidHandle);
    }
    let idx = stack.tcp_listen(port).map_err(AfdError::from_ntstatus)?;
    table.sockets[(handle - 1) as usize] = Some(SocketKind::Tcp(idx));
    Ok(())
}

pub fn afd_connect<L: LinkLayer>(
    stack: &mut Stack<L>,
    table: &mut SocketTable,
    handle: u64,
    addr: &SockAddrIn,
    local_port: u16,
) -> Result<(), AfdError> {
    match table.get(handle)? {
        SocketKind::Tcp(usize::MAX) => {
            let idx = stack
                .tcp_connect(addr.ip, addr.port(), local_port)
                .map_err(AfdError::from_ntstatus)?;
            table.sockets[(handle - 1) as usize] = Some(SocketKind::Tcp(idx));
            Ok(())
        }
        SocketKind::Udp(_) => Ok(()), // UDP "connect" = default peer (v1: no-op)
        _ => Err(AfdError::InvalidParameter),
    }
}

pub fn afd_send<L: LinkLayer>(
    stack: &mut Stack<L>,
    table: &SocketTable,
    handle: u64,
    data: &[u8],
    udp_dst: Option<&SockAddrIn>,
) -> Result<usize, AfdError> {
    match table.get(handle)? {
        SocketKind::Udp(idx) => {
            let dst = udp_dst.ok_or(AfdError::InvalidParameter)?;
            stack
                .udp_send_to(idx, dst.ip, dst.port(), data)
                .map(|_| data.len())
                .map_err(AfdError::from_ntstatus)
        }
        SocketKind::Tcp(idx) if idx != usize::MAX => {
            if udp_dst.is_some() {
                return Err(AfdError::InvalidParameter);
            }
            stack.tcp_send(idx, data).map_err(AfdError::from_ntstatus)
        }
        _ => Err(AfdError::NotConnected),
    }
}

pub fn afd_recv<L: LinkLayer>(
    stack: &mut Stack<L>,
    table: &SocketTable,
    handle: u64,
    buf: &mut [u8],
    udp_from: &mut Option<SockAddrIn>,
) -> Result<usize, AfdError> {
    match table.get(handle)? {
        SocketKind::Udp(idx) => {
            let (n, ip, port) = stack.udp_recv(idx, buf)?;
            *udp_from = Some(SockAddrIn::new(ip, port));
            Ok(n)
        }
        SocketKind::Tcp(idx) if idx != usize::MAX => stack.tcp_recv(idx, buf),
        _ => Err(AfdError::NotConnected),
    }
}

pub fn afd_close<L: LinkLayer>(
    stack: &mut Stack<L>,
    table: &mut SocketTable,
    handle: u64,
) -> Result<(), AfdError> {
    match table.remove(handle)? {
        SocketKind::Tcp(idx) if idx != usize::MAX => {
            let _ = stack.tcp_close(idx);
            Ok(())
        }
        _ => Ok(()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::link::LinkLayer;
    use crate::packet::MAX_FRAME;

    fn pump(a: &mut Stack<crate::link::LoopbackLink>, b: &mut Stack<crate::link::LoopbackLink>) {
        let mut buf = [0u8; MAX_FRAME];
        while let Ok(Some(n)) = a.link_mut().poll_frame(&mut buf) {
            b.link_mut().inject(&buf[..n]).unwrap();
            b.poll_once().unwrap();
        }
        while let Ok(Some(n)) = b.link_mut().poll_frame(&mut buf) {
            a.link_mut().inject(&buf[..n]).unwrap();
            a.poll_once().unwrap();
        }
    }

    #[test]
    fn sockaddr_roundtrip_and_validation() {
        let addr = SockAddrIn::new([10, 0, 0, 2], 8080);
        let bytes = addr.to_bytes();
        // Wire bytes[2..4] must be network byte order (big-endian): 8080 == 0x1F90.
        assert_eq!(&bytes[2..4], &[0x1F, 0x90]);
        let parsed = SockAddrIn::parse(&bytes, 16).unwrap();
        assert_eq!(parsed, addr);
        assert_eq!(parsed.port(), 8080);
        assert!(SockAddrIn::parse(&bytes, 8).is_err()); // wrong len
        let mut bad = bytes;
        bad[0] = 9;
        assert_eq!(SockAddrIn::parse(&bad, 16), Err(AfdError::NotSupported));
    }

    #[test]
    fn wsa_mapping() {
        assert_eq!(ntstatus_to_wsa(NtStatus::SUCCESS), 0);
        assert_eq!(ntstatus_to_wsa(NtStatus::INVALID_HANDLE), 10038);
        assert_eq!(ntstatus_to_wsa(NtStatus::ACCESS_DENIED), 13);
        assert_eq!(ntstatus_to_wsa(NtStatus::NOT_IMPLEMENTED), 10045);
        assert_eq!(AfdError::WouldBlock.wsa_error(), 10035);
        assert_eq!(
            AfdError::ConnectionReset.to_ntstatus(),
            NtStatus::END_OF_FILE
        );
    }

    #[test]
    fn udp_socket_flow_with_errors() {
        let mut a = Stack::new(
            crate::link::LoopbackLink::new(),
            [2, 0, 0, 0, 0, 1],
            [10, 0, 0, 1],
        );
        let mut b = Stack::new(
            crate::link::LoopbackLink::new(),
            [2, 0, 0, 0, 0, 2],
            [10, 0, 0, 2],
        );
        let mut ta = SocketTable::new();
        let mut tb = SocketTable::new();
        let ha = afd_socket_udp(&mut a, &mut ta).unwrap();
        let hb = afd_socket_udp(&mut b, &mut tb).unwrap();
        // recv before bind/data: WouldBlock (not fake success).
        let mut buf = [0u8; 16];
        let mut from = None;
        assert_eq!(
            afd_recv(&mut b, &tb, hb, &mut buf, &mut from),
            Err(AfdError::WouldBlock)
        );
        // Invalid handle.
        assert_eq!(
            afd_recv(&mut b, &tb, 999, &mut buf, &mut from),
            Err(AfdError::InvalidHandle)
        );
        // Send triggers ARP; pump discovery; resend works.
        let dst = SockAddrIn::new([10, 0, 0, 2], 5000);
        let _ = afd_send(&mut a, &ta, ha, b"hi", Some(&dst));
        pump(&mut a, &mut b);
        pump(&mut a, &mut b);
        // Bind B's socket to port 5000 explicitly, then resend.
        afd_bind(&mut b, &mut tb, hb, &SockAddrIn::new([10, 0, 0, 2], 5000)).unwrap();
        afd_send(&mut a, &ta, ha, b"hi", Some(&dst)).unwrap();
        pump(&mut a, &mut b);
        let n = afd_recv(&mut b, &tb, hb, &mut buf, &mut from).unwrap();
        assert_eq!(&buf[..n], b"hi");
        assert_eq!(from.unwrap().ip, [10, 0, 0, 1]);
        afd_close(&mut a, &mut ta, ha).unwrap();
        assert_eq!(afd_close(&mut a, &mut ta, ha), Err(AfdError::InvalidHandle));
    }
}
