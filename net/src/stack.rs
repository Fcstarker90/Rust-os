//! IPv4 stack: ARP cache, ICMP echo, UDP sockets, TCP connections
//! (M12). Pure62 over `LinkLayer` — fully host-testable with two
//! stacks pumped through loopback links.
//!
//! TCP v1 scope (documented S15): single segment in flight per
//! send burst (MSS 512), no congestion control, no options, delayed
//! ACK absent (every data segment ACKed immediately), retransmit of
//! the oldest unacked segment after 3 ticks (`tick()`), TIME_WAIT
//! shortened to 10 ticks. State transitions that don't match the
//! table are dropped silently (no state corruption).

use crate::afd::AfdError;
use crate::link::LinkLayer;
use crate::packet::*;
use ntabi::{KernelResult, NtStatus};

const MAX_UDP_SOCKETS: usize = 8;
const MAX_TCP_CONNS: usize = 8;
const UDP_BUF: usize = 512;
const TCP_STREAM: usize = 2048;
const TCP_RECV: usize = 1024;
const MSS: usize = 512;

#[derive(Clone, Copy, Debug, Default)]
struct ArpEntry {
    valid: bool,
    ip: [u8; 4],
    mac: [u8; 6],
}

const EMPTY_ARP: ArpEntry = ArpEntry {
    valid: false,
    ip: [0; 4],
    mac: [0; 6],
};

#[derive(Clone, Copy, Debug)]
struct UdpSocket {
    bound: bool,
    port: u16,
    pending: Option<UdpPacket>,
}

#[derive(Clone, Copy, Debug)]
pub struct UdpPacket {
    pub from_ip: [u8; 4],
    pub from_port: u16,
    pub data: [u8; UDP_BUF],
    pub len: usize,
}

const EMPTY_UDP: UdpSocket = UdpSocket {
    bound: false,
    port: 0,
    pending: None,
};

/// TCP connection state.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TcpState {
    Closed,
    Listen,
    SynSent,
    SynReceived,
    Established,
    FinWait1,
    FinWait2,
    CloseWait,
    LastAck,
    TimeWait,
}

#[derive(Clone, Copy, Debug)]
pub struct TcpConn {
    pub state: TcpState,
    pub local_port: u16,
    pub remote_ip: [u8; 4],
    pub remote_port: u16,
    /// Our initial sequence number.
    pub isn: u32,
    pub snd_una: u32,
    pub snd_nxt: u32,
    pub rcv_nxt: u32,
    /// Outbound stream (acked prefix retained for retransmit).
    stream: [u8; TCP_STREAM],
    stream_len: usize,
    stream_acked: usize,
    stream_sent: usize,
    since_send: u32,
    fin_sent: bool,
    time_wait_ticks: u32,
    recv_buf: [u8; TCP_RECV],
    recv_len: usize,
    recv_pos: usize,
}

impl TcpConn {
    const fn new() -> Self {
        Self {
            state: TcpState::Closed,
            local_port: 0,
            remote_ip: [0; 4],
            remote_port: 0,
            isn: 0,
            snd_una: 0,
            snd_nxt: 0,
            rcv_nxt: 0,
            stream: [0; TCP_STREAM],
            stream_len: 0,
            stream_acked: 0,
            stream_sent: 0,
            since_send: 0,
            fin_sent: false,
            time_wait_ticks: 0,
            recv_buf: [0; TCP_RECV],
            recv_len: 0,
            recv_pos: 0,
        }
    }

    fn reset(&mut self) {
        *self = Self::new();
    }
}

/// The IPv4 stack over a link layer.
pub struct Stack<L: LinkLayer> {
    link: L,
    mac: [u8; 6],
    ip: [u8; 4],
    arp: [ArpEntry; 16],
    udp: [UdpSocket; MAX_UDP_SOCKETS],
    tcp: [TcpConn; MAX_TCP_CONNS],
    next_isn: u32,
    ip_ident: u16,
}

impl<L: LinkLayer> Stack<L> {
    pub const fn new(link: L, mac: [u8; 6], ip: [u8; 4]) -> Self {
        Self {
            link,
            mac,
            ip,
            arp: [EMPTY_ARP; 16],
            udp: [EMPTY_UDP; MAX_UDP_SOCKETS],
            tcp: [TcpConn::new(); MAX_TCP_CONNS],
            next_isn: 0x1000,
            ip_ident: 1,
        }
    }

    pub fn link_mut(&mut self) -> &mut L {
        &mut self.link
    }

    /// Set the local IPv4 address (DHCP lease acquisition, M13.5).
    pub fn set_ip(&mut self, ip: [u8; 4]) {
        self.ip = ip;
    }

    pub const fn ip(&self) -> [u8; 4] {
        self.ip
    }

    fn learn_arp(&mut self, ip: [u8; 4], mac: [u8; 6]) {
        for e in self.arp.iter_mut() {
            if e.valid && e.ip == ip {
                e.mac = mac;
                return;
            }
        }
        if let Some(slot) = self.arp.iter_mut().find(|e| !e.valid) {
            *slot = ArpEntry {
                valid: true,
                ip,
                mac,
            };
        }
    }

    fn lookup_mac(&self, ip: [u8; 4]) -> Option<[u8; 6]> {
        self.arp
            .iter()
            .find(|e| e.valid && e.ip == ip)
            .map(|e| e.mac)
    }

    fn send_arp_request(&mut self, target_ip: [u8; 4]) -> KernelResult<()> {
        let mut frame = build_ethernet([0xFF; 6], self.mac, ETHERTYPE_ARP);
        let arp = build_arp(1, self.mac, self.ip, [0; 6], target_ip);
        frame.push(arp.as_slice())?;
        self.link.send_frame(&frame.data[..frame.len])
    }

    fn next_ident(&mut self) -> u16 {
        let id = self.ip_ident;
        self.ip_ident = self.ip_ident.wrapping_add(1);
        id
    }

    /// Send an IP payload to `dst_ip` (ARP-resolving; error if unknown
    /// — the ARP request is still emitted so a retry can succeed).
    fn send_ip(&mut self, dst_ip: [u8; 4], protocol: u8, payload: &[u8]) -> KernelResult<()> {
        let dst_mac = match self.lookup_mac(dst_ip) {
            Some(m) => m,
            None => {
                let _ = self.send_arp_request(dst_ip);
                return Err(NtStatus::UNSUCCESSFUL);
            }
        };
        let mut frame = build_ethernet(dst_mac, self.mac, ETHERTYPE_IPV4);
        let id = self.next_ident();
        build_ipv4(&mut frame, self.ip, dst_ip, protocol, payload, id)?;
        self.link.send_frame(&frame.data[..frame.len])
    }

    /// Poll the link once; process at most one frame.
    /// Returns true if a frame was processed.
    pub fn poll_once(&mut self) -> KernelResult<bool> {
        let mut buf = [0u8; MAX_FRAME];
        match self.link.poll_frame(&mut buf)? {
            None => Ok(false),
            Some(len) => {
                self.process_frame(&buf[..len])?;
                Ok(true)
            }
        }
    }

    pub fn process_frame(&mut self, frame: &[u8]) -> KernelResult<()> {
        let (eth, off) = parse_ethernet(frame)?;
        let is_ours = eth.dst == self.mac || eth.dst == [0xFF; 6];
        if !is_ours {
            return Ok(());
        }
        let payload = &frame[off..];
        match eth.ethertype {
            ETHERTYPE_ARP => self.handle_arp(&eth, payload),
            ETHERTYPE_IPV4 => self.handle_ipv4(&eth, payload),
            _ => Ok(()),
        }
    }

    fn handle_arp(&mut self, _eth: &EthHeader, payload: &[u8]) -> KernelResult<()> {
        let arp = parse_arp(payload)?;
        self.learn_arp(arp.sender_ip, arp.sender_mac);
        if arp.operation == 1 && arp.target_ip == self.ip {
            let mut frame = build_ethernet(arp.sender_mac, self.mac, ETHERTYPE_ARP);
            let reply = build_arp(2, self.mac, self.ip, arp.sender_mac, arp.sender_ip);
            frame.push(reply.as_slice())?;
            self.link.send_frame(&frame.data[..frame.len])?;
        }
        Ok(())
    }

    fn handle_ipv4(&mut self, eth: &EthHeader, payload: &[u8]) -> KernelResult<()> {
        let (ip, off) = parse_ipv4(payload)?;
        // Unconfigured (pre-DHCP-lease, ip == 0.0.0.0): accept any
        // destination — DHCP offers may be unicast to the offered
        // yiaddr before we own it (RFC 2131 client behavior).
        let unconfigured = self.ip == [0, 0, 0, 0];
        if !unconfigured && ip.dst != self.ip && ip.dst != [0xFF; 4] {
            return Ok(());
        }
        self.learn_arp(ip.src, eth.src);
        let body = &payload[off..ip.total_len as usize];
        match ip.protocol {
            IPPROTO_ICMP => self.handle_icmp(&ip, body),
            IPPROTO_UDP => self.handle_udp(&ip, body),
            IPPROTO_TCP => self.handle_tcp(&ip, body),
            _ => Ok(()),
        }
    }

    fn handle_icmp(&mut self, ip: &Ipv4Header, body: &[u8]) -> KernelResult<()> {
        if body.len() < 8 || body[0] != 8 {
            return Ok(()); // only echo requests answered in v1
        }
        let mut reply = FrameBuf::new();
        reply.push(&[0, 0])?;
        reply.push(&body[2..4])?; // identifier
        reply.push(&body[4..8])?; // sequence
        reply.push(&body[8..])?;
        let cksum = internet_checksum(reply.as_slice());
        reply.set_u16_be(2, cksum)?;
        self.send_ip(ip.src, IPPROTO_ICMP, reply.as_slice())
    }

    // --- UDP ---

    pub fn udp_bind(&mut self, port: u16) -> KernelResult<usize> {
        let slot = self
            .udp
            .iter()
            .position(|s| !s.bound)
            .ok_or(NtStatus::NO_MEMORY)?;
        // Port 0 = ephemeral: pick a distinct port per slot
        // (49152+slot) instead of colliding on literal port 0.
        let port = if port == 0 {
            49152u16.wrapping_add(slot as u16)
        } else {
            port
        };
        if self.udp.iter().any(|s| s.bound && s.port == port) {
            return Err(NtStatus::CONFLICTING_ADDRESSES);
        }
        self.udp[slot] = UdpSocket {
            bound: true,
            port,
            pending: None,
        };
        Ok(slot)
    }

    pub fn udp_send_to(
        &mut self,
        socket: usize,
        dst_ip: [u8; 4],
        dst_port: u16,
        data: &[u8],
    ) -> KernelResult<()> {
        let src_port = self
            .udp
            .get(socket)
            .filter(|s| s.bound)
            .map(|s| s.port)
            .ok_or(NtStatus::INVALID_PARAMETER)?;
        let seg = build_udp_datagram(self.ip, dst_ip, src_port, dst_port, data);
        self.send_ip(dst_ip, IPPROTO_UDP, seg.as_slice())
    }

    pub fn udp_recv(
        &mut self,
        socket: usize,
        buf: &mut [u8],
    ) -> Result<(usize, [u8; 4], u16), AfdError> {
        let sock = self
            .udp
            .get_mut(socket)
            .filter(|s| s.bound)
            .ok_or(AfdError::InvalidHandle)?;
        match sock.pending.take() {
            None => Err(AfdError::WouldBlock),
            Some(pkt) => {
                let n = core::cmp::min(buf.len(), pkt.len);
                buf[..n].copy_from_slice(&pkt.data[..n]);
                Ok((n, pkt.from_ip, pkt.from_port))
            }
        }
    }

    fn handle_udp(&mut self, ip: &Ipv4Header, body: &[u8]) -> KernelResult<()> {
        let (udp, off) = parse_udp(body)?;
        let segment = &body[..udp.length as usize];
        let wire_cksum = u16::from_be_bytes([segment[6], segment[7]]);
        if wire_cksum != 0 && !verify_transport_checksum(ip.src, ip.dst, IPPROTO_UDP, segment) {
            return Ok(()); // bad checksum: drop silently (RFC)
        }
        if let Some(sock) = self
            .udp
            .iter_mut()
            .find(|s| s.bound && s.port == udp.dst_port)
        {
            if sock.pending.is_none() {
                let data_len = udp.length as usize - off;
                let mut data = [0u8; UDP_BUF];
                let copy_len = core::cmp::min(data_len, UDP_BUF);
                data[..copy_len].copy_from_slice(&body[off..off + copy_len]);
                sock.pending = Some(UdpPacket {
                    from_ip: ip.src,
                    from_port: udp.src_port,
                    data,
                    len: copy_len,
                });
            }
        }
        Ok(())
    }

    // --- TCP ---

    fn alloc_isn(&mut self) -> u32 {
        let isn = self.next_isn;
        self.next_isn = self.next_isn.wrapping_add(0x1000);
        isn
    }

    pub fn tcp_listen(&mut self, port: u16) -> KernelResult<usize> {
        let slot = self
            .tcp
            .iter()
            .position(|c| c.state == TcpState::Closed)
            .ok_or(NtStatus::NO_MEMORY)?;
        let isn = self.alloc_isn();
        self.tcp[slot] = TcpConn {
            state: TcpState::Listen,
            local_port: port,
            isn,
            ..TcpConn::new()
        };
        Ok(slot)
    }

    pub fn tcp_connect(
        &mut self,
        remote_ip: [u8; 4],
        remote_port: u16,
        local_port: u16,
    ) -> KernelResult<usize> {
        let slot = self
            .tcp
            .iter()
            .position(|c| c.state == TcpState::Closed)
            .ok_or(NtStatus::NO_MEMORY)?;
        let isn = self.alloc_isn();
        self.tcp[slot] = TcpConn {
            state: TcpState::SynSent,
            local_port,
            remote_ip,
            remote_port,
            isn,
            snd_una: isn,
            snd_nxt: isn.wrapping_add(1),
            ..TcpConn::new()
        };
        let seg = build_tcp_segment(
            self.ip,
            remote_ip,
            local_port,
            remote_port,
            isn,
            0,
            tcp_flags::SYN,
            &[],
        );
        self.send_ip(remote_ip, IPPROTO_TCP, seg.as_slice())?;
        Ok(slot)
    }

    pub fn tcp_state(&self, idx: usize) -> KernelResult<TcpState> {
        self.tcp
            .get(idx)
            .map(|c| c.state)
            .ok_or(NtStatus::INVALID_PARAMETER)
    }

    pub fn tcp_close(&mut self, idx: usize) -> KernelResult<()> {
        let conn = self.tcp.get_mut(idx).ok_or(NtStatus::INVALID_PARAMETER)?;
        match conn.state {
            TcpState::Closed => Err(NtStatus::INVALID_PARAMETER),
            TcpState::Listen => {
                conn.reset();
                Ok(())
            }
            TcpState::CloseWait => {
                // Send our FIN (seq = snd_nxt) → LastAck.
                let (seq, ack, rip, rport, lport) = (
                    conn.snd_nxt,
                    conn.rcv_nxt,
                    conn.remote_ip,
                    conn.remote_port,
                    conn.local_port,
                );
                conn.state = TcpState::LastAck;
                conn.fin_sent = true;
                conn.snd_nxt = conn.snd_nxt.wrapping_add(1);
                let seg = build_tcp_segment(
                    self.ip,
                    rip,
                    lport,
                    rport,
                    seq,
                    ack,
                    tcp_flags::FIN | tcp_flags::ACK,
                    &[],
                );
                self.send_ip(rip, IPPROTO_TCP, seg.as_slice())
            }
            TcpState::Established => {
                let (seq, ack, rip, rport, lport) = (
                    conn.snd_nxt,
                    conn.rcv_nxt,
                    conn.remote_ip,
                    conn.remote_port,
                    conn.local_port,
                );
                conn.state = TcpState::FinWait1;
                conn.fin_sent = true;
                conn.snd_nxt = conn.snd_nxt.wrapping_add(1);
                let seg = build_tcp_segment(
                    self.ip,
                    rip,
                    lport,
                    rport,
                    seq,
                    ack,
                    tcp_flags::FIN | tcp_flags::ACK,
                    &[],
                );
                self.send_ip(rip, IPPROTO_TCP, seg.as_slice())
            }
            _ => Err(NtStatus::INVALID_PARAMETER),
        }
    }

    /// Queue + transmit application data (Established only).
    /// Returns bytes accepted into the stream buffer.
    pub fn tcp_send(&mut self, idx: usize, data: &[u8]) -> KernelResult<usize> {
        let conn = self.tcp.get_mut(idx).ok_or(NtStatus::INVALID_PARAMETER)?;
        if conn.state != TcpState::Established {
            return Err(NtStatus::INVALID_PARAMETER);
        }
        // Compact acked prefix when the buffer is drained.
        if conn.stream_acked == conn.stream_len {
            conn.stream_len = 0;
            conn.stream_acked = 0;
            conn.stream_sent = 0;
        }
        let avail = TCP_STREAM - conn.stream_len;
        let n = core::cmp::min(avail, data.len());
        conn.stream[conn.stream_len..conn.stream_len + n].copy_from_slice(&data[..n]);
        conn.stream_len += n;
        // Transmit one MSS segment now if nothing is in flight.
        if conn.stream_sent == conn.stream_acked && conn.stream_len > conn.stream_sent {
            self.tcp_transmit_chunk(idx)?;
        }
        Ok(n)
    }

    fn tcp_transmit_chunk(&mut self, idx: usize) -> KernelResult<()> {
        let conn = self.tcp.get(idx).ok_or(NtStatus::INVALID_PARAMETER)?;
        let start = conn.stream_sent;
        let end = core::cmp::min(start + MSS, conn.stream_len);
        if end <= start {
            return Ok(());
        }
        let payload: [u8; MSS] = {
            let mut p = [0u8; MSS];
            p[..end - start].copy_from_slice(&conn.stream[start..end]);
            p
        };
        let (seq, ack, rip, rport, lport, isn) = (
            conn.isn.wrapping_add(1 + start as u32),
            conn.rcv_nxt,
            conn.remote_ip,
            conn.remote_port,
            conn.local_port,
            conn.isn,
        );
        let seg = build_tcp_segment(
            self.ip,
            rip,
            lport,
            rport,
            seq,
            ack,
            tcp_flags::PSH | tcp_flags::ACK,
            &payload[..end - start],
        );
        self.tcp[idx].stream_sent = end;
        self.tcp[idx].snd_nxt = isn.wrapping_add(1 + end as u32);
        self.tcp[idx].since_send = 0;
        self.send_ip(rip, IPPROTO_TCP, seg.as_slice())
    }

    fn tcp_send_seg(
        &mut self,
        remote_ip: [u8; 4],
        local_port: u16,
        remote_port: u16,
        seq: u32,
        ack: u32,
        flags: u8,
        payload: &[u8],
    ) -> KernelResult<()> {
        let seg = build_tcp_segment(
            self.ip,
            remote_ip,
            local_port,
            remote_port,
            seq,
            ack,
            flags,
            payload,
        );
        self.send_ip(remote_ip, IPPROTO_TCP, seg.as_slice())
    }

    /// Application receive: copies buffered data (consumes it).
    pub fn tcp_recv(&mut self, idx: usize, buf: &mut [u8]) -> Result<usize, AfdError> {
        let conn = self.tcp.get_mut(idx).ok_or(AfdError::InvalidHandle)?;
        if conn.recv_pos < conn.recv_len {
            let n = core::cmp::min(buf.len(), conn.recv_len - conn.recv_pos);
            buf[..n].copy_from_slice(&conn.recv_buf[conn.recv_pos..conn.recv_pos + n]);
            conn.recv_pos += n;
            if conn.recv_pos >= conn.recv_len {
                conn.recv_len = 0;
                conn.recv_pos = 0;
            }
            return Ok(n);
        }
        match conn.state {
            TcpState::Closed => Err(AfdError::ConnectionReset),
            TcpState::CloseWait | TcpState::FinWait2 | TcpState::TimeWait => Ok(0), // EOF
            _ => Err(AfdError::WouldBlock),
        }
    }

    /// Retransmit timer: resend oldest unacked segment after 3 ticks.
    pub fn tick(&mut self) {
        for idx in 0..self.tcp.len() {
            let (due, timewait) = {
                let c = &mut self.tcp[idx];
                if c.state == TcpState::TimeWait {
                    c.time_wait_ticks += 1;
                    (false, c.time_wait_ticks > 10)
                } else if c.stream_sent > c.stream_acked
                    && matches!(
                        c.state,
                        TcpState::Established | TcpState::FinWait1 | TcpState::CloseWait
                    )
                {
                    c.since_send += 1;
                    (c.since_send >= 3, false)
                } else {
                    (false, false)
                }
            };
            if timewait {
                self.tcp[idx].reset();
            } else if due {
                self.tcp[idx].stream_sent = self.tcp[idx].stream_acked;
                let _ = self.tcp_transmit_chunk(idx);
            }
        }
    }

    fn handle_tcp(&mut self, ip: &Ipv4Header, body: &[u8]) -> KernelResult<()> {
        let (tcp, off) = parse_tcp(body)?;
        let segment = &body[..];
        if !verify_transport_checksum(ip.src, ip.dst, IPPROTO_TCP, segment) {
            return Ok(());
        }
        let payload = &body[off..];
        // Find connection by (local port, remote ip/port) or Listen.
        let mut found: Option<usize> = None;
        for (i, c) in self.tcp.iter().enumerate() {
            if c.state != TcpState::Closed
                && c.local_port == tcp.dst_port
                && (c.state == TcpState::Listen
                    || (c.remote_ip == ip.src && c.remote_port == tcp.src_port))
            {
                found = Some(i);
                break;
            }
        }
        let Some(idx) = found else {
            // No listener/conn: RST in reply to SYN-less segments is
            // RFC-correct, but v1 drops silently (documented).
            return Ok(());
        };

        // RST: connection is dead.
        if tcp.flags & tcp_flags::RST != 0 {
            self.tcp[idx].reset();
            return Ok(());
        }

        let state = self.tcp[idx].state;
        match state {
            TcpState::Listen => {
                if tcp.flags & tcp_flags::SYN != 0 {
                    let isn = self.tcp[idx].isn;
                    self.tcp[idx].remote_ip = ip.src;
                    self.tcp[idx].remote_port = tcp.src_port;
                    self.tcp[idx].rcv_nxt = tcp.seq.wrapping_add(1);
                    self.tcp[idx].snd_una = isn;
                    self.tcp[idx].snd_nxt = isn.wrapping_add(1);
                    self.tcp[idx].state = TcpState::SynReceived;
                    self.tcp_send_seg(
                        ip.src,
                        tcp.dst_port,
                        tcp.src_port,
                        isn,
                        tcp.seq.wrapping_add(1),
                        tcp_flags::SYN | tcp_flags::ACK,
                        &[],
                    )?;
                }
                Ok(())
            }
            TcpState::SynSent => {
                if tcp.flags & tcp_flags::SYN != 0 && tcp.flags & tcp_flags::ACK != 0 {
                    let snd_nxt = self.tcp[idx].snd_nxt;
                    if tcp.ack == snd_nxt {
                        let rcv_nxt = tcp.seq.wrapping_add(1);
                        self.tcp[idx].rcv_nxt = rcv_nxt;
                        self.tcp[idx].snd_una = tcp.ack;
                        self.tcp[idx].state = TcpState::Established;
                        self.tcp_send_seg(
                            ip.src,
                            tcp.dst_port,
                            tcp.src_port,
                            snd_nxt,
                            rcv_nxt,
                            tcp_flags::ACK,
                            &[],
                        )?;
                    }
                }
                Ok(())
            }
            TcpState::SynReceived => {
                if tcp.flags & tcp_flags::ACK != 0 && tcp.ack == self.tcp[idx].snd_nxt {
                    self.tcp[idx].snd_una = tcp.ack;
                    self.tcp[idx].state = TcpState::Established;
                }
                Ok(())
            }
            TcpState::Established
            | TcpState::FinWait1
            | TcpState::FinWait2
            | TcpState::CloseWait
            | TcpState::LastAck => self.handle_tcp_data(idx, ip, &tcp, payload),
            _ => Ok(()),
        }
    }

    fn handle_tcp_data(
        &mut self,
        idx: usize,
        ip: &Ipv4Header,
        tcp: &TcpHeader,
        payload: &[u8],
    ) -> KernelResult<()> {
        // ACK processing advances snd_una / stream_acked.
        let mut ack_advanced = false;
        if tcp.flags & tcp_flags::ACK != 0 {
            let conn = &self.tcp[idx];
            let rel = tcp.ack.wrapping_sub(conn.isn.wrapping_add(1)) as usize;
            if rel <= conn.stream_sent && rel > conn.stream_acked {
                self.tcp[idx].stream_acked = rel;
                self.tcp[idx].snd_una = tcp.ack;
                self.tcp[idx].since_send = 0;
                ack_advanced = true;
            }
        }
        // Data reception (in-order only in v1).
        let mut need_ack = false;
        if tcp.seq == self.tcp[idx].rcv_nxt && !payload.is_empty() {
            let conn = &mut self.tcp[idx];
            let n = core::cmp::min(payload.len(), TCP_RECV - conn.recv_len);
            conn.recv_buf[conn.recv_len..conn.recv_len + n].copy_from_slice(&payload[..n]);
            conn.recv_len += n;
            conn.rcv_nxt = conn.rcv_nxt.wrapping_add(payload.len() as u32);
            need_ack = true;
        }
        // FIN handling.
        let fin_seq = tcp.seq.wrapping_add(payload.len() as u32);
        if tcp.flags & tcp_flags::FIN != 0 && fin_seq == self.tcp[idx].rcv_nxt {
            self.tcp[idx].rcv_nxt = fin_seq.wrapping_add(1);
            need_ack = true;
            match self.tcp[idx].state {
                TcpState::Established => self.tcp[idx].state = TcpState::CloseWait,
                TcpState::FinWait1 => {
                    self.tcp[idx].state = TcpState::FinWait2;
                }
                TcpState::FinWait2 => {
                    self.tcp[idx].state = TcpState::TimeWait;
                    self.tcp[idx].time_wait_ticks = 0;
                }
                _ => {}
            }
        }
        // ACK of our FIN.
        if self.tcp[idx].fin_sent && tcp.flags & tcp_flags::ACK != 0 {
            let conn = &self.tcp[idx];
            if tcp.ack == conn.snd_nxt {
                match conn.state {
                    TcpState::FinWait1 => self.tcp[idx].state = TcpState::FinWait2,
                    TcpState::LastAck => self.tcp[idx].reset(),
                    _ => {}
                }
            }
        }
        if need_ack {
            let (seq, ack) = (self.tcp[idx].snd_nxt, self.tcp[idx].rcv_nxt);
            self.tcp_send_seg(
                ip.src,
                tcp.dst_port,
                tcp.src_port,
                seq,
                ack,
                tcp_flags::ACK,
                &[],
            )?;
        }
        // Continue sending queued data after an ACK opened the window.
        if ack_advanced {
            let conn = &self.tcp[idx];
            if conn.stream_sent < conn.stream_len && matches!(conn.state, TcpState::Established) {
                return self.tcp_transmit_chunk(idx);
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::link::{LinkLayer, LoopbackLink};

    fn pair() -> (Stack<LoopbackLink>, Stack<LoopbackLink>) {
        (
            Stack::new(LoopbackLink::new(), [0x02, 0, 0, 0, 0, 1], [10, 0, 0, 1]),
            Stack::new(LoopbackLink::new(), [0x02, 0, 0, 0, 0, 2], [10, 0, 0, 2]),
        )
    }

    fn pump(a: &mut Stack<LoopbackLink>, b: &mut Stack<LoopbackLink>) {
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
    fn arp_discovery_then_udp_echo() {
        let (mut a, mut b) = pair();
        let sa = a.udp_bind(4000).unwrap();
        let sb = b.udp_bind(5000).unwrap();
        // First send: ARP miss → request emitted, send fails.
        assert!(a.udp_send_to(sa, [10, 0, 0, 2], 5000, b"ping").is_err());
        pump(&mut a, &mut b);
        pump(&mut a, &mut b); // reply back
                              // ARP learned both directions; retry succeeds.
        a.udp_send_to(sa, [10, 0, 0, 2], 5000, b"ping").unwrap();
        pump(&mut a, &mut b);
        let mut buf = [0u8; 64];
        let (n, from_ip, from_port) = b.udp_recv(sb, &mut buf).unwrap();
        assert_eq!(&buf[..n], b"ping");
        assert_eq!((from_ip, from_port), ([10, 0, 0, 1], 4000));
        // Empty recv is WouldBlock, not a fake packet.
        assert_eq!(b.udp_recv(sb, &mut buf), Err(AfdError::WouldBlock));
        // Duplicate bind rejected.
        assert!(b.udp_bind(5000).is_err());
    }

    #[test]
    fn tcp_handshake_data_and_close() {
        let (mut a, mut b) = pair();
        // Pre-seed ARP both ways via a UDP probe exchange.
        let ua = a.udp_bind(4000).unwrap();
        let ub = b.udp_bind(5000).unwrap();
        let _ = a.udp_send_to(ua, [10, 0, 0, 2], 5000, b"x");
        pump(&mut a, &mut b);
        pump(&mut a, &mut b);
        a.udp_send_to(ua, [10, 0, 0, 2], 5000, b"x").unwrap();
        pump(&mut a, &mut b);
        let mut discard = [0u8; 8];
        let _ = b.udp_recv(ub, &mut discard);

        let listener = b.tcp_listen(8080).unwrap();
        let client = a.tcp_connect([10, 0, 0, 2], 8080, 40001).unwrap();
        assert_eq!(a.tcp_state(client).unwrap(), TcpState::SynSent);
        pump(&mut a, &mut b);
        assert_eq!(b.tcp_state(listener).unwrap(), TcpState::SynReceived);
        pump(&mut a, &mut b);
        assert_eq!(a.tcp_state(client).unwrap(), TcpState::Established);
        assert_eq!(b.tcp_state(listener).unwrap(), TcpState::Established);

        // Client → server data.
        let sent = a.tcp_send(client, b"hello tcp").unwrap();
        assert_eq!(sent, 9);
        pump(&mut a, &mut b);
        let mut buf = [0u8; 64];
        let n = b.tcp_recv(listener, &mut buf).unwrap();
        assert_eq!(&buf[..n], b"hello tcp");
        assert_eq!(b.tcp_recv(listener, &mut buf), Err(AfdError::WouldBlock));

        // Server replies.
        b.tcp_send(listener, b"pong").unwrap();
        pump(&mut a, &mut b);
        let n = a.tcp_recv(client, &mut buf).unwrap();
        assert_eq!(&buf[..n], b"pong");

        // Client initiates close: FinWait1 → (server CloseWait) →
        // server app close → LastAck → client FinWait2/TimeWait path.
        a.tcp_close(client).unwrap();
        assert_eq!(a.tcp_state(client).unwrap(), TcpState::FinWait1);
        pump(&mut a, &mut b);
        assert_eq!(b.tcp_state(listener).unwrap(), TcpState::CloseWait);
        b.tcp_close(listener).unwrap();
        pump(&mut a, &mut b);
        pump(&mut a, &mut b);
        // Both ends eventually closed or time-wait (not stuck Established).
        assert!(matches!(
            a.tcp_state(client).unwrap(),
            TcpState::TimeWait | TcpState::FinWait2 | TcpState::Closed
        ));
        assert!(matches!(
            b.tcp_state(listener).unwrap(),
            TcpState::LastAck | TcpState::Closed
        ));
    }

    #[test]
    fn tcp_retransmit_after_timeout() {
        let (mut a, mut b) = pair();
        let ua = a.udp_bind(4000).unwrap();
        let ub = b.udp_bind(5000).unwrap();
        let _ = a.udp_send_to(ua, [10, 0, 0, 2], 5000, b"x");
        pump(&mut a, &mut b);
        pump(&mut a, &mut b);
        a.udp_send_to(ua, [10, 0, 0, 2], 5000, b"x").unwrap();
        pump(&mut a, &mut b);
        let mut discard = [0u8; 8];
        let _ = b.udp_recv(ub, &mut discard);

        let listener = b.tcp_listen(9000).unwrap();
        let client = a.tcp_connect([10, 0, 0, 2], 9000, 40002).unwrap();
        pump(&mut a, &mut b);
        pump(&mut a, &mut b);
        assert_eq!(a.tcp_state(client).unwrap(), TcpState::Established);
        a.tcp_send(client, b"lost-and-found").unwrap();
        // Drop the in-flight segment by draining a's link manually
        // without delivery, then tick past the retransmit threshold.
        {
            let mut buf = [0u8; MAX_FRAME];
            let _ = a.link_mut().poll_frame(&mut buf);
        }
        for _ in 0..3 {
            a.tick();
        }
        pump(&mut a, &mut b);
        let mut buf = [0u8; 64];
        let n = b.tcp_recv(listener, &mut buf).unwrap();
        assert_eq!(&buf[..n], b"lost-and-found");
    }
}
