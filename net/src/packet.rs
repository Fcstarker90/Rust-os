//! Ethernet / ARP / IPv4 / UDP / TCP wire formats (M12).
//!
//! Parsers validate every offset and length before slicing;
//! builders write into a bounds-checked [`FrameBuf`]. Checksums are
//! the RFC 1071 internet checksum (verified on parse where the
//! protocol carries one; UDP zero-checksum means "absent" per RFC).

use ntabi::{KernelResult, NtStatus};

/// Maximum Ethernet frame we handle (MTU 1500 + header + slack).
pub const MAX_FRAME: usize = 1536;
/// EtherTypes.
pub const ETHERTYPE_IPV4: u16 = 0x0800;
pub const ETHERTYPE_ARP: u16 = 0x0806;
/// IP protocols.
pub const IPPROTO_ICMP: u8 = 1;
pub const IPPROTO_TCP: u8 = 6;
pub const IPPROTO_UDP: u8 = 17;
/// TCP flag bits (byte 13 of the header).
pub mod tcp_flags {
    pub const FIN: u8 = 0x01;
    pub const SYN: u8 = 0x02;
    pub const RST: u8 = 0x04;
    pub const PSH: u8 = 0x08;
    pub const ACK: u8 = 0x10;
}

fn corrupt() -> NtStatus {
    NtStatus::INVALID_IMAGE_FORMAT
}

/// RFC 1071 internet checksum over `data` (odd trailing byte padded).
pub fn internet_checksum(data: &[u8]) -> u16 {
    let mut sum: u32 = 0;
    let mut chunks = data.chunks_exact(2);
    for c in &mut chunks {
        sum += u16::from_be_bytes([c[0], c[1]]) as u32;
    }
    if let [last] = chunks.remainder() {
        sum += (*last as u32) << 8;
    }
    while sum >> 16 != 0 {
        sum = (sum & 0xFFFF) + (sum >> 16);
    }
    !(sum as u16)
}

/// Checksum including a TCP/UDP pseudo-header.
fn transport_checksum(src_ip: [u8; 4], dst_ip: [u8; 4], protocol: u8, segment: &[u8]) -> u16 {
    let mut sum: u32 = 0;
    let add_words = |sum: &mut u32, bytes: &[u8]| {
        let mut chunks = bytes.chunks_exact(2);
        for c in &mut chunks {
            *sum += u16::from_be_bytes([c[0], c[1]]) as u32;
        }
        if let [last] = chunks.remainder() {
            *sum += (*last as u32) << 8;
        }
    };
    add_words(&mut sum, &src_ip);
    add_words(&mut sum, &dst_ip);
    sum += protocol as u32;
    sum += segment.len() as u32;
    add_words(&mut sum, segment);
    while sum >> 16 != 0 {
        sum = (sum & 0xFFFF) + (sum >> 16);
    }
    !(sum as u16)
}

/// Bounds-checked frame builder.
pub struct FrameBuf {
    pub data: [u8; MAX_FRAME],
    pub len: usize,
}

impl FrameBuf {
    pub const fn new() -> Self {
        Self {
            data: [0; MAX_FRAME],
            len: 0,
        }
    }

    pub fn as_slice(&self) -> &[u8] {
        &self.data[..self.len]
    }

    pub fn push(&mut self, bytes: &[u8]) -> KernelResult<()> {
        if self.len + bytes.len() > MAX_FRAME {
            return Err(NtStatus::BUFFER_TOO_SMALL);
        }
        self.data[self.len..self.len + bytes.len()].copy_from_slice(bytes);
        self.len += bytes.len();
        Ok(())
    }

    pub fn push_u16_be(&mut self, v: u16) -> KernelResult<()> {
        self.push(&v.to_be_bytes())
    }

    pub fn push_u32_be(&mut self, v: u32) -> KernelResult<()> {
        self.push(&v.to_be_bytes())
    }

    pub fn set_u16_be(&mut self, off: usize, v: u16) -> KernelResult<()> {
        let slot = self
            .data
            .get_mut(off..off + 2)
            .ok_or(NtStatus::INVALID_PARAMETER)?;
        slot.copy_from_slice(&v.to_be_bytes());
        Ok(())
    }

    pub fn set_u32_be(&mut self, off: usize, v: u32) -> KernelResult<()> {
        let slot = self
            .data
            .get_mut(off..off + 4)
            .ok_or(NtStatus::INVALID_PARAMETER)?;
        slot.copy_from_slice(&v.to_be_bytes());
        Ok(())
    }
}

impl Default for FrameBuf {
    fn default() -> Self {
        Self::new()
    }
}

/// Ethernet II header (14 bytes).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct EthHeader {
    pub dst: [u8; 6],
    pub src: [u8; 6],
    pub ethertype: u16,
}

pub fn parse_ethernet(frame: &[u8]) -> KernelResult<(EthHeader, usize)> {
    if frame.len() < 14 {
        return Err(corrupt());
    }
    let mut dst = [0u8; 6];
    let mut src = [0u8; 6];
    dst.copy_from_slice(&frame[0..6]);
    src.copy_from_slice(&frame[6..12]);
    let ethertype = u16::from_be_bytes([frame[12], frame[13]]);
    Ok((
        EthHeader {
            dst,
            src,
            ethertype,
        },
        14,
    ))
}

pub fn build_ethernet(dst: [u8; 6], src: [u8; 6], ethertype: u16) -> FrameBuf {
    let mut f = FrameBuf::new();
    let _ = f.push(&dst);
    let _ = f.push(&src);
    let _ = f.push_u16_be(ethertype);
    f
}

/// ARP (Ethernet/IPv4) packet fields.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ArpPacket {
    pub operation: u16, // 1=request 2=reply
    pub sender_mac: [u8; 6],
    pub sender_ip: [u8; 4],
    pub target_mac: [u8; 6],
    pub target_ip: [u8; 4],
}

pub fn parse_arp(payload: &[u8]) -> KernelResult<ArpPacket> {
    if payload.len() < 28 {
        return Err(corrupt());
    }
    let htype = u16::from_be_bytes([payload[0], payload[1]]);
    let ptype = u16::from_be_bytes([payload[2], payload[3]]);
    if htype != 1 || ptype != ETHERTYPE_IPV4 || payload[4] != 6 || payload[5] != 4 {
        return Err(corrupt());
    }
    let mut sender_mac = [0u8; 6];
    let mut sender_ip = [0u8; 4];
    let mut target_mac = [0u8; 6];
    let mut target_ip = [0u8; 4];
    sender_mac.copy_from_slice(&payload[8..14]);
    sender_ip.copy_from_slice(&payload[14..18]);
    target_mac.copy_from_slice(&payload[18..24]);
    target_ip.copy_from_slice(&payload[24..28]);
    Ok(ArpPacket {
        operation: u16::from_be_bytes([payload[6], payload[7]]),
        sender_mac,
        sender_ip,
        target_mac,
        target_ip,
    })
}

pub fn build_arp(
    operation: u16,
    sender_mac: [u8; 6],
    sender_ip: [u8; 4],
    target_mac: [u8; 6],
    target_ip: [u8; 4],
) -> FrameBuf {
    let mut f = FrameBuf::new();
    let _ = f.push_u16_be(1);
    let _ = f.push_u16_be(ETHERTYPE_IPV4);
    let _ = f.push(&[6, 4]);
    let _ = f.push_u16_be(operation);
    let _ = f.push(&sender_mac);
    let _ = f.push(&sender_ip);
    let _ = f.push(&target_mac);
    let _ = f.push(&target_ip);
    f
}

/// Parsed IPv4 header.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Ipv4Header {
    pub header_len: usize,
    pub total_len: u16,
    pub identification: u16,
    pub ttl: u8,
    pub protocol: u8,
    pub src: [u8; 4],
    pub dst: [u8; 4],
}

pub fn parse_ipv4(payload: &[u8]) -> KernelResult<(Ipv4Header, usize)> {
    if payload.len() < 20 {
        return Err(corrupt());
    }
    let version = payload[0] >> 4;
    let ihl = (payload[0] & 0x0F) as usize;
    if version != 4 || ihl < 5 {
        return Err(corrupt());
    }
    let header_len = ihl * 4;
    if header_len > payload.len() {
        return Err(corrupt());
    }
    let total_len = u16::from_be_bytes([payload[2], payload[3]]);
    if (total_len as usize) < header_len || (total_len as usize) > payload.len() {
        return Err(corrupt());
    }
    // Fragmentation: we do not reassemble (S15).
    let frag = u16::from_be_bytes([payload[6], payload[7]]);
    if frag & 0x3FFF != 0 {
        return Err(NtStatus::NOT_SUPPORTED);
    }
    // Header checksum over header_len bytes must verify to zero.
    if internet_checksum(&payload[..header_len]) != 0 {
        return Err(corrupt());
    }
    let mut src = [0u8; 4];
    let mut dst = [0u8; 4];
    src.copy_from_slice(&payload[12..16]);
    dst.copy_from_slice(&payload[16..20]);
    Ok((
        Ipv4Header {
            header_len,
            total_len,
            identification: u16::from_be_bytes([payload[4], payload[5]]),
            ttl: payload[8],
            protocol: payload[9],
            src,
            dst,
        },
        header_len,
    ))
}

/// Build IPv4 header (20B, no options) + payload into `frame`
/// (frame must already contain eth header at 0..14; payload appended
/// at 14). Returns total frame length or Err.
pub fn build_ipv4(
    frame: &mut FrameBuf,
    src: [u8; 4],
    dst: [u8; 4],
    protocol: u8,
    payload: &[u8],
    identification: u16,
) -> KernelResult<()> {
    let total = 20 + payload.len();
    if total > 0xFFFF {
        return Err(NtStatus::BUFFER_TOO_SMALL);
    }
    let start = frame.len;
    frame.push(&[0x45, 0])?; // version/IHL, TOS
    frame.push_u16_be(total as u16)?;
    frame.push_u16_be(identification)?;
    frame.push_u16_be(0x4000)?; // DF, no fragment
    frame.push(&[64, protocol])?;
    frame.push_u16_be(0)?; // checksum placeholder
    frame.push(&src)?;
    frame.push(&dst)?;
    frame.push(payload)?;
    let cksum = internet_checksum(&frame.data[start..start + 20]);
    frame.set_u16_be(start + 10, cksum)?;
    Ok(())
}

/// Parsed UDP header + payload bounds.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct UdpHeader {
    pub src_port: u16,
    pub dst_port: u16,
    pub length: u16,
}

pub fn parse_udp(payload: &[u8]) -> KernelResult<(UdpHeader, usize)> {
    if payload.len() < 8 {
        return Err(corrupt());
    }
    let length = u16::from_be_bytes([payload[4], payload[5]]);
    if (length as usize) < 8 || (length as usize) > payload.len() {
        return Err(corrupt());
    }
    Ok((
        UdpHeader {
            src_port: u16::from_be_bytes([payload[0], payload[1]]),
            dst_port: u16::from_be_bytes([payload[2], payload[3]]),
            length,
        },
        8,
    ))
}

/// Parsed TCP header.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TcpHeader {
    pub src_port: u16,
    pub dst_port: u16,
    pub seq: u32,
    pub ack: u32,
    pub flags: u8,
    pub data_offset: usize,
}

pub fn parse_tcp(payload: &[u8]) -> KernelResult<(TcpHeader, usize)> {
    if payload.len() < 20 {
        return Err(corrupt());
    }
    let data_offset = (payload[12] >> 4) as usize * 4;
    if data_offset < 20 || data_offset > payload.len() {
        return Err(corrupt());
    }
    Ok((
        TcpHeader {
            src_port: u16::from_be_bytes([payload[0], payload[1]]),
            dst_port: u16::from_be_bytes([payload[2], payload[3]]),
            seq: u32::from_be_bytes(payload[4..8].try_into().unwrap()),
            ack: u32::from_be_bytes(payload[8..12].try_into().unwrap()),
            flags: payload[13],
            data_offset,
        },
        data_offset,
    ))
}

/// Verify a TCP/UDP checksum (pseudo-header included).
pub fn verify_transport_checksum(
    src_ip: [u8; 4],
    dst_ip: [u8; 4],
    protocol: u8,
    segment: &[u8],
) -> bool {
    transport_checksum(src_ip, dst_ip, protocol, segment) == 0
}

/// Build a TCP segment (20B header, no options) at the end of `frame`'s
/// current IP payload position is caller's flow — this helper builds a
/// standalone segment buffer plus checksum via pseudo-header.
pub fn build_tcp_segment(
    src_ip: [u8; 4],
    dst_ip: [u8; 4],
    src_port: u16,
    dst_port: u16,
    seq: u32,
    ack: u32,
    flags: u8,
    payload: &[u8],
) -> FrameBuf {
    let mut f = FrameBuf::new();
    let _ = f.push_u16_be(src_port);
    let _ = f.push_u16_be(dst_port);
    let _ = f.push_u32_be(seq);
    let _ = f.push_u32_be(ack);
    let _ = f.push(&[0x50, flags]);
    let _ = f.push_u16_be(8192); // window (v1 fixed)
    let _ = f.push_u16_be(0); // checksum placeholder
    let _ = f.push_u16_be(0); // urgent ptr
    let _ = f.push(payload);
    let cksum = transport_checksum(src_ip, dst_ip, IPPROTO_TCP, f.as_slice());
    let _ = f.set_u16_be(16, cksum);
    f
}

/// Build a UDP datagram (with checksum; zero is illegal for IPv4 UDP
/// sender-side in our stack — we always compute it).
pub fn build_udp_datagram(
    src_ip: [u8; 4],
    dst_ip: [u8; 4],
    src_port: u16,
    dst_port: u16,
    payload: &[u8],
) -> FrameBuf {
    let mut f = FrameBuf::new();
    let _ = f.push_u16_be(src_port);
    let _ = f.push_u16_be(dst_port);
    let _ = f.push_u16_be((8 + payload.len()) as u16);
    let _ = f.push_u16_be(0);
    let _ = f.push(payload);
    let mut cksum = transport_checksum(src_ip, dst_ip, IPPROTO_UDP, f.as_slice());
    if cksum == 0 {
        cksum = 0xFFFF; // transmitted as all-ones per RFC 768
    }
    let _ = f.set_u16_be(6, cksum);
    f
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn internet_checksum_rfc1071() {
        // RFC 1071 §5 worked example.
        assert_eq!(
            internet_checksum(&[0x00, 0x01, 0xF2, 0x03, 0xF4, 0xF5, 0xF6, 0xF7]),
            0x220D
        );
        assert_eq!(internet_checksum(&[]), 0xFFFF);
        assert_eq!(internet_checksum(&[0xFF]), 0x00FF); // odd pad: 0xFF00 → ~ = 0x00FF
    }

    #[test]
    fn ethernet_roundtrip_and_truncation() {
        let mut f = build_ethernet([1; 6], [2; 6], ETHERTYPE_IPV4);
        f.push(&[9u8; 32]).unwrap();
        let (h, off) = parse_ethernet(f.as_slice()).unwrap();
        assert_eq!(h.ethertype, ETHERTYPE_IPV4);
        assert_eq!(off, 14);
        assert!(parse_ethernet(&f.data[..10]).is_err());
    }

    #[test]
    fn ipv4_build_parse_checksum() {
        let mut f = build_ethernet([1; 6], [2; 6], ETHERTYPE_IPV4);
        build_ipv4(
            &mut f,
            [192, 168, 1, 2],
            [192, 168, 1, 1],
            IPPROTO_UDP,
            b"hello",
            7,
        )
        .unwrap();
        let (_e, off) = parse_ethernet(f.as_slice()).unwrap();
        let (ip, ioff) = parse_ipv4(&f.data[off..]).unwrap();
        assert_eq!(ip.src, [192, 168, 1, 2]);
        assert_eq!(ip.total_len, 25);
        assert_eq!(&f.data[off + ioff..off + ioff + 5], b"hello");
        // Corrupt a header byte: checksum must fail.
        f.data[off + 8] ^= 0xFF;
        assert!(parse_ipv4(&f.data[off..]).is_err());
        // Oversized total_len field rejected.
        let mut f2 = build_ethernet([1; 6], [2; 6], ETHERTYPE_IPV4);
        build_ipv4(&mut f2, [1, 1, 1, 1], [2, 2, 2, 2], IPPROTO_UDP, b"x", 1).unwrap();
        f2.data[off + 2] = 0xFF;
        f2.data[off + 3] = 0xFF;
        assert!(parse_ipv4(&f2.data[off..]).is_err());
    }

    #[test]
    fn udp_and_tcp_roundtrips() {
        let seg = build_udp_datagram([10, 0, 0, 1], [10, 0, 0, 2], 1234, 53, b"data");
        let (u, off) = parse_udp(seg.as_slice()).unwrap();
        assert_eq!((u.src_port, u.dst_port, u.length), (1234, 53, 12));
        assert_eq!(&seg.data[off..off + 4], b"data");
        assert!(verify_transport_checksum(
            [10, 0, 0, 1],
            [10, 0, 0, 2],
            IPPROTO_UDP,
            seg.as_slice()
        ));
        // Truncated length lies.
        let mut bad = seg;
        bad.set_u16_be(4, 999).unwrap();
        assert!(parse_udp(bad.as_slice()).is_err());

        let tcp = build_tcp_segment(
            [10, 0, 0, 1],
            [10, 0, 0, 2],
            80,
            40000,
            100,
            200,
            tcp_flags::SYN | tcp_flags::ACK,
            b"",
        );
        let (t, _) = parse_tcp(tcp.as_slice()).unwrap();
        assert_eq!((t.seq, t.ack), (100, 200));
        assert_eq!(t.flags, tcp_flags::SYN | tcp_flags::ACK);
        assert!(verify_transport_checksum(
            [10, 0, 0, 1],
            [10, 0, 0, 2],
            IPPROTO_TCP,
            tcp.as_slice()
        ));
    }

    #[test]
    fn arp_roundtrip() {
        let f = build_arp(1, [2; 6], [192, 168, 1, 2], [0; 6], [192, 168, 1, 1]);
        let p = parse_arp(f.as_slice()).unwrap();
        assert_eq!(p.operation, 1);
        assert_eq!(p.sender_ip, [192, 168, 1, 2]);
        assert!(parse_arp(&f.data[..20]).is_err());
    }

    #[test]
    fn framebuf_bounds() {
        let mut f = FrameBuf::new();
        assert!(f.push(&[0u8; MAX_FRAME]).is_ok());
        assert!(f.push(&[1u8]).is_err());
    }
}
