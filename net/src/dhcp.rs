//! Minimal DHCP client packet codec (M13.5): DISCOVER/REQUEST
//! builders + OFFER/ACK parsing. Pure functions over byte buffers
//! (host-tested); the kernel drives the exchange over the stack's
//! UDP socket 68 and raw link frames for the broadcast sends.
//!
//! Format: RFC 2131 BOOTP header (236 bytes) + magic cookie +
//! options. All reads are bounds-checked; unknown/malformed
//! replies yield `None`, never partial leases.

/// DHCP message types used here.
pub const MSG_DISCOVER: u8 = 1;
pub const MSG_OFFER: u8 = 2;
pub const MSG_REQUEST: u8 = 3;
pub const MSG_ACK: u8 = 5;

/// Server/client ports.
pub const PORT_SERVER: u16 = 67;
pub const PORT_CLIENT: u16 = 68;

/// Fixed packet length we emit (BOOTP minimum padded size).
pub const PACKET_LEN: usize = 300;

const MAGIC_COOKIE: [u8; 4] = [99, 130, 83, 99];

/// Parsed DHCP reply (OFFER or ACK).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DhcpReply {
    pub msg_type: u8,
    /// Your (client) IP address from yiaddr.
    pub yiaddr: [u8; 4],
    /// DHCP server identifier option (54), if present.
    pub server_id: [u8; 4],
    /// Subnet mask option (1), if present.
    pub subnet_mask: [u8; 4],
    /// Router option (3) first address, if present.
    pub router: [u8; 4],
}

fn build_base(mac: [u8; 6], xid: u32, msg_type: u8) -> [u8; PACKET_LEN] {
    let mut b = [0u8; PACKET_LEN];
    b[0] = 1; // BOOTREQUEST
    b[1] = 1; // Ethernet
    b[2] = 6; // hlen
              // xid @4..8 (BE)
    b[4..8].copy_from_slice(&xid.to_be_bytes());
    // broadcast flag @10..12
    b[10] = 0x80;
    // chaddr @28..34
    b[28..34].copy_from_slice(&mac);
    // magic cookie @236
    b[236..240].copy_from_slice(&MAGIC_COOKIE);
    // options @240: 53 = message type
    b[240] = 53;
    b[241] = 1;
    b[242] = msg_type;
    b
}

/// Build a DHCP DISCOVER packet.
pub fn build_discover(mac: [u8; 6], xid: u32) -> [u8; PACKET_LEN] {
    let mut b = build_base(mac, xid, MSG_DISCOVER);
    // Option 55: parameter request list (subnet, router, dns)
    b[243] = 55;
    b[244] = 3;
    b[245] = 1;
    b[246] = 3;
    b[247] = 6;
    b[248] = 255; // end
    b
}

/// Build a DHCP REQUEST selecting `offered_ip` from `server_id`.
pub fn build_request(
    mac: [u8; 6],
    xid: u32,
    offered_ip: [u8; 4],
    server_id: [u8; 4],
) -> [u8; PACKET_LEN] {
    let mut b = build_base(mac, xid, MSG_REQUEST);
    let mut o = 243usize;
    b[o] = 50; // requested IP
    b[o + 1] = 4;
    b[o + 2..o + 6].copy_from_slice(&offered_ip);
    o += 6;
    b[o] = 54; // server identifier
    b[o + 1] = 4;
    b[o + 2..o + 6].copy_from_slice(&server_id);
    o += 6;
    b[o] = 255;
    b
}

/// Parse an OFFER/ACK reply; `None` on any format violation
/// (short buffer, wrong cookie/op, missing type or yiaddr).
pub fn parse_reply(payload: &[u8]) -> Option<DhcpReply> {
    if payload.len() < 240 {
        return None;
    }
    if payload[0] != 2 {
        return None; // BOOTREPLY
    }
    if payload[236..240] != MAGIC_COOKIE {
        return None;
    }
    let mut yiaddr = [0u8; 4];
    yiaddr.copy_from_slice(&payload[16..20]);
    if yiaddr == [0; 4] {
        return None;
    }
    let mut out = DhcpReply {
        msg_type: 0,
        yiaddr,
        server_id: [0; 4],
        subnet_mask: [0; 4],
        router: [0; 4],
    };
    let mut i = 240usize;
    while i < payload.len() {
        match payload[i] {
            0 => {
                i += 1; // pad
            }
            255 => break, // end
            code => {
                if i + 1 >= payload.len() {
                    return None;
                }
                let len = payload[i + 1] as usize;
                if i + 2 + len > payload.len() {
                    return None;
                }
                let v = &payload[i + 2..i + 2 + len];
                match code {
                    53 if len == 1 => out.msg_type = v[0],
                    54 if len == 4 => out.server_id.copy_from_slice(v),
                    1 if len == 4 => out.subnet_mask.copy_from_slice(v),
                    3 if len >= 4 => out.router.copy_from_slice(&v[..4]),
                    _ => {}
                }
                i += 2 + len;
            }
        }
    }
    if out.msg_type == MSG_OFFER || out.msg_type == MSG_ACK {
        Some(out)
    } else {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn synthetic_offer() -> [u8; 300] {
        // Hand-built OFFER (independent layout constants).
        let mut b = [0u8; 300];
        b[0] = 2;
        b[16..20].copy_from_slice(&[10, 0, 2, 15]); // yiaddr
        b[236..240].copy_from_slice(&[99, 130, 83, 99]);
        let mut o = 240usize;
        let mut opt = |b: &mut [u8; 300], code: u8, val: &[u8]| {
            b[o] = code;
            b[o + 1] = val.len() as u8;
            b[o + 2..o + 2 + val.len()].copy_from_slice(val);
            o += 2 + val.len();
        };
        opt(&mut b, 53, &[2]);
        opt(&mut b, 54, &[10, 0, 2, 2]);
        opt(&mut b, 1, &[255, 255, 255, 0]);
        opt(&mut b, 3, &[10, 0, 2, 2]);
        b[o] = 255;
        b
    }

    #[test]
    fn discover_layout() {
        let mac = [0x52, 0x54, 0, 0x12, 0x34, 0x56];
        let p = build_discover(mac, 0x3903_D9E1);
        assert_eq!(p[0], 1);
        assert_eq!(p[1], 1);
        assert_eq!(p[2], 6);
        assert_eq!(&p[4..8], &0x3903_D9E1u32.to_be_bytes());
        assert_eq!(p[10], 0x80); // broadcast flag
        assert_eq!(&p[28..34], &mac);
        assert_eq!(&p[236..240], &[99, 130, 83, 99]);
        assert_eq!(&p[240..243], &[53, 1, 1]); // DISCOVER
        assert_eq!(p[248], 255);
    }

    #[test]
    fn request_carries_offered_and_server() {
        let mac = [0x52, 0x54, 0, 0x12, 0x34, 0x56];
        let p = build_request(mac, 7, [10, 0, 2, 15], [10, 0, 2, 2]);
        assert_eq!(&p[240..243], &[53, 1, 3]);
        assert_eq!(p[243], 50);
        assert_eq!(&p[245..249], &[10, 0, 2, 15]);
        assert_eq!(p[249], 54);
        assert_eq!(&p[251..255], &[10, 0, 2, 2]);
        assert_eq!(p[255], 255);
    }

    #[test]
    fn parse_offer_and_rejections() {
        let b = synthetic_offer();
        let r = parse_reply(&b).unwrap();
        assert_eq!(r.msg_type, MSG_OFFER);
        assert_eq!(r.yiaddr, [10, 0, 2, 15]);
        assert_eq!(r.server_id, [10, 0, 2, 2]);
        assert_eq!(r.subnet_mask, [255, 255, 255, 0]);
        assert_eq!(r.router, [10, 0, 2, 2]);
        // Truncations and corruptions rejected.
        assert!(parse_reply(&b[..100]).is_none());
        let mut bad = b;
        bad[237] = 0; // cookie
        assert!(parse_reply(&bad).is_none());
        let mut bad2 = b;
        bad2[16..20].copy_from_slice(&[0, 0, 0, 0]); // yiaddr zero
        assert!(parse_reply(&bad2).is_none());
        let mut bad3 = b;
        bad3[242] = 3; // REQUEST type is not a reply we accept here
        assert!(parse_reply(&bad3).is_none());
        let mut bad4 = b;
        bad4[0] = 1; // request opcode
        assert!(parse_reply(&bad4).is_none());
        // ACK parses too.
        let mut ack = b;
        ack[242] = 5;
        assert_eq!(parse_reply(&ack).unwrap().msg_type, MSG_ACK);
    }
}
