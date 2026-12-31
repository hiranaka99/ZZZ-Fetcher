//! Ethernet / IP / UDP frame walking for captured packets.
//!
//! PktMon delivers full L2 frames ([`FrameKind::Ethernet`]) for NIC-level
//! captures; we walk down to the UDP datagram and recover source/destination
//! ports, which is all we need: the game server listens on a fixed port, so
//! `dst_port == GAME_PORT` identifies client->server traffic.

use std::net::IpAddr;

/// ZZZ game server UDP port (global).
pub const GAME_PORT: u16 = 20501;

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Direction {
    /// Client -> server (dst port is the game port).
    Outgoing,
    /// Server -> client.
    Incoming,
}

/// A recovered UDP datagram with direction resolved.
#[derive(Debug, Clone)]
pub struct UdpDatagram {
    pub direction: Direction,
    /// The game client's port, whichever way the datagram went.
    pub local_port: u16,
    pub payload: Vec<u8>,
}

/// Parse an Ethernet frame down to its UDP datagram (IPv4 or IPv6).
#[must_use]
pub fn parse_ethernet(frame: &[u8]) -> Option<(u16, u16, &[u8])> {
    if frame.len() < 14 {
        return None;
    }
    let ethertype = u16::from_be_bytes([frame[12], frame[13]]);
    let ip_payload = &frame[14..];

    match ethertype {
        0x0800 => parse_ipv4(ip_payload),
        0x86DD => parse_ipv6(ip_payload),
        _ => None, // VLAN etc. — not expected for game traffic
    }
}

/// Parse a raw IP packet (no L2) down to its UDP datagram.
#[must_use]
pub fn parse_ip_packet(packet: &[u8]) -> Option<(u16, u16, &[u8])> {
    if packet.is_empty() {
        return None;
    }
    match packet[0] >> 4 {
        4 => parse_ipv4(packet),
        6 => parse_ipv6(packet),
        _ => None,
    }
}

fn parse_ipv4(data: &[u8]) -> Option<(u16, u16, &[u8])> {
    if data.len() < 20 || data[0] >> 4 != 4 {
        return None;
    }
    let version_ihl = data[0];
    let ihl = (version_ihl & 0x0F) as usize;
    if ihl < 5 || data.len() < ihl * 4 {
        return None;
    }
    let total_len = u16::from_be_bytes([data[2], data[3]]) as usize;
    let fragments = u16::from_be_bytes([data[6], data[7]]);
    if total_len < ihl * 4 || total_len > data.len() || fragments & 0x3fff != 0 {
        return None;
    }
    let proto = data[9];
    if proto != 17 {
        return None; // not UDP
    }
    parse_udp(&data[ihl * 4..total_len])
}

fn parse_ipv6(data: &[u8]) -> Option<(u16, u16, &[u8])> {
    if data.len() < 40 || data[0] >> 4 != 6 {
        return None;
    }
    let end = 40 + u16::from_be_bytes([data[4], data[5]]) as usize;
    let data = data.get(..end)?;

    // Walk extension headers until we reach UDP (next header 17).
    let mut offset = 40;
    let mut next_header = data[6];
    for _ in 0..16 {
        if next_header == 17 {
            break;
        }
        let header = data.get(offset..offset + 2)?;
        // Extension headers carry their own next-header byte at offset 0.
        let ext_len = match next_header {
            0 | 43 | 60 => (header[1] as usize + 1) * 8,
            44 => {
                let fragment = data.get(offset..offset + 8)?;
                if u16::from_be_bytes([fragment[2], fragment[3]]) & 0xfff9 != 0 {
                    return None; // reassembly of IP fragments is not supported
                }
                8
            }
            51 => (header[1] as usize + 2) * 4,
            _ => return None,
        };
        data.get(offset..offset + ext_len)?;
        next_header = header[0];
        offset += ext_len;
    }
    if next_header != 17 {
        return None;
    }
    parse_udp(&data[offset..])
}

fn parse_udp(data: &[u8]) -> Option<(u16, u16, &[u8])> {
    if data.len() < 8 {
        return None;
    }
    let src_port = u16::from_be_bytes([data[0], data[1]]);
    let dst_port = u16::from_be_bytes([data[2], data[3]]);
    let len = u16::from_be_bytes([data[4], data[5]]) as usize;
    if len < 8 {
        return None;
    }
    Some((src_port, dst_port, data.get(8..len)?))
}

/// Extract a UDP datagram from a PktMon payload, resolving direction by port.
///
/// Returns `None` for non-UDP traffic or traffic not involving the game port.
#[must_use]
pub fn to_datagram(payload: &[u8]) -> Option<UdpDatagram> {
    datagram_from_ports(parse_ethernet(payload).or_else(|| parse_ip_packet(payload))?)
}

/// The outermost header of a captured packet, as its source reported it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FrameKind {
    /// Not stated: Ethernet is tried first, then a bare IP packet.
    Unknown,
    Ethernet,
    Ip,
    Udp,
}

/// Like [`to_datagram`], but respecting the reported kind: some network
/// components report UDP packets without Ethernet or IP headers.
#[must_use]
pub fn from_captured(kind: FrameKind, bytes: &[u8]) -> Option<UdpDatagram> {
    let ports = match kind {
        FrameKind::Ethernet => parse_ethernet(bytes),
        FrameKind::Ip => parse_ip_packet(bytes),
        FrameKind::Udp => parse_udp(bytes),
        FrameKind::Unknown => return to_datagram(bytes),
    }?;
    datagram_from_ports(ports)
}

/// Source and destination address of a packet that [`from_captured`] accepts.
/// `None` for one without an IP header, whose sender is unknown.
#[must_use]
pub fn captured_addresses(kind: FrameKind, bytes: &[u8]) -> Option<(IpAddr, IpAddr)> {
    let packet = match kind {
        FrameKind::Udp => return None,
        FrameKind::Ip => bytes,
        FrameKind::Ethernet => bytes.get(14..)?,
        // The same order as `to_datagram`.
        FrameKind::Unknown if parse_ethernet(bytes).is_some() => bytes.get(14..)?,
        FrameKind::Unknown => bytes,
    };
    fn address<const N: usize>(packet: &[u8], at: usize) -> Option<IpAddr>
    where
        IpAddr: From<[u8; N]>,
    {
        Some(<[u8; N]>::try_from(packet.get(at..at + N)?).ok()?.into())
    }
    match packet.first()? >> 4 {
        4 => Some((address::<4>(packet, 12)?, address::<4>(packet, 16)?)),
        6 => Some((address::<16>(packet, 8)?, address::<16>(packet, 24)?)),
        _ => None,
    }
}

fn datagram_from_ports(
    (src_port, dst_port, udp_payload): (u16, u16, &[u8]),
) -> Option<UdpDatagram> {
    // Only game traffic is interesting.
    if src_port != GAME_PORT && dst_port != GAME_PORT {
        return None;
    }

    let (direction, local_port) = if dst_port == GAME_PORT {
        (Direction::Outgoing, src_port)
    } else {
        (Direction::Incoming, dst_port)
    };

    Some(UdpDatagram {
        direction,
        local_port,
        payload: udp_payload.to_vec(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ethernet_frame(ip_payload: &[u8], ethertype: u16) -> Vec<u8> {
        let mut f = vec![0u8; 14];
        f[12..14].copy_from_slice(&ethertype.to_be_bytes());
        f.extend_from_slice(ip_payload);
        f
    }

    fn udp(src_port: u16, dst_port: u16, payload: &[u8]) -> Vec<u8> {
        let len = u16::try_from(8 + payload.len()).unwrap();
        let mut packet = vec![0; 8];
        packet[0..2].copy_from_slice(&src_port.to_be_bytes());
        packet[2..4].copy_from_slice(&dst_port.to_be_bytes());
        packet[4..6].copy_from_slice(&len.to_be_bytes());
        packet.extend_from_slice(payload);
        packet
    }

    fn ipv4_udp(
        src: [u8; 4],
        dst: [u8; 4],
        src_port: u16,
        dst_port: u16,
        payload: &[u8],
    ) -> Vec<u8> {
        let datagram = udp(src_port, dst_port, payload);
        let total_len = u16::try_from(20 + datagram.len()).unwrap();
        let mut p = vec![0u8; 20];
        p[0] = 0x45;
        p[2..4].copy_from_slice(&total_len.to_be_bytes());
        p[9] = 17; // UDP
        p[12..16].copy_from_slice(&src);
        p[16..20].copy_from_slice(&dst);
        p.extend_from_slice(&datagram);
        p
    }

    #[test]
    fn parses_ipv4_udp() {
        let ip = ipv4_udp([1, 2, 3, 4], [5, 6, 7, 8], 54321, GAME_PORT, b"hello");
        let frame = ethernet_frame(&ip, 0x0800);
        let (src_port, dst_port, payload) = parse_ethernet(&frame).unwrap();
        assert_eq!(src_port, 54321);
        assert_eq!(dst_port, GAME_PORT);
        assert_eq!(payload, b"hello");
    }

    #[test]
    fn ignores_non_udp() {
        let mut ip = ipv4_udp([1, 2, 3, 4], [5, 6, 7, 8], 1, 2, b"x");
        ip[9] = 6; // TCP
        let frame = ethernet_frame(&ip, 0x0800);
        assert!(parse_ethernet(&frame).is_none());
    }

    #[test]
    fn parses_ipv6_udp() {
        let datagram = udp(7777, GAME_PORT, b"abc");
        let mut p = vec![0u8; 40];
        p[0] = 0x60;
        p[4..6].copy_from_slice(&u16::try_from(datagram.len()).unwrap().to_be_bytes());
        p[6] = 17; // next header: UDP
        p[8..24].copy_from_slice(&[0x20, 0x01, 0x0d, 0xb8, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 1]); // src
        p[24..40].copy_from_slice(&[0xfe, 0x80, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 2]); // dst
        p.extend_from_slice(&datagram);

        let frame = ethernet_frame(&p, 0x86DD);
        let (src_port, dst_port, payload) = parse_ethernet(&frame).unwrap();
        assert_eq!(src_port, 7777);
        assert_eq!(dst_port, GAME_PORT);
        assert_eq!(payload, b"abc");
    }

    #[test]
    fn rejects_short_frames() {
        assert!(parse_ethernet(&[0u8; 10]).is_none());
        assert!(parse_ip_packet(b"").is_none());
    }

    #[test]
    fn every_frame_kind_preserves_direction_and_data() {
        let ip = ipv4_udp([1; 4], [2; 4], 50000, GAME_PORT, b"payload");
        let ethernet = ethernet_frame(&ip, 0x0800);
        for (kind, bytes) in [
            (FrameKind::Ethernet, ethernet),
            (FrameKind::Ip, ip.clone()),
            (FrameKind::Udp, ip[20..].to_vec()),
            (FrameKind::Unknown, ip),
        ] {
            let datagram = from_captured(kind, &bytes).unwrap();
            assert_eq!(datagram.direction, Direction::Outgoing);
            assert_eq!(datagram.payload, b"payload");
        }
        assert!(from_captured(FrameKind::Udp, &[0; 7]).is_none());
    }

    #[test]
    fn addresses_come_from_the_ip_header() {
        let ip = ipv4_udp([192, 168, 1, 2], [203, 0, 113, 5], 50000, GAME_PORT, b"x");
        let ethernet = ethernet_frame(&ip, 0x0800);
        let expected = Some(([192, 168, 1, 2].into(), [203, 0, 113, 5].into()));
        for (kind, bytes) in [
            (FrameKind::Ethernet, &ethernet),
            (FrameKind::Unknown, &ethernet),
            (FrameKind::Ip, &ip),
            (FrameKind::Unknown, &ip),
        ] {
            assert_eq!(captured_addresses(kind, bytes), expected);
        }
        let mut v6 = vec![0; 40];
        v6[0] = 0x60;
        v6[23] = 1;
        v6[39] = 2;
        let expected = Some(("::1".parse().unwrap(), "::2".parse().unwrap()));
        assert_eq!(captured_addresses(FrameKind::Ip, &v6), expected);
        assert_eq!(captured_addresses(FrameKind::Udp, &ip[20..]), None);
        assert_eq!(captured_addresses(FrameKind::Ip, &ip[..19]), None);
        assert_eq!(captured_addresses(FrameKind::Ethernet, &[0; 14]), None);
    }

    #[test]
    fn rejects_truncated_or_fragmented_ipv4() {
        let packet = ipv4_udp([1; 4], [2; 4], 50000, GAME_PORT, b"hello");
        assert!(parse_ip_packet(&packet[..packet.len() - 1]).is_none());
        let mut fragment = packet.clone();
        fragment[6..8].copy_from_slice(&0x2000u16.to_be_bytes());
        assert!(parse_ip_packet(&fragment).is_none());
        fragment[6..8].copy_from_slice(&1u16.to_be_bytes());
        assert!(parse_ip_packet(&fragment).is_none());
    }

    #[test]
    fn ipv6_extension_headers_are_checked() {
        let mut packet = vec![0u8; 40];
        packet[0] = 0x60;
        packet[6] = 0; // hop-by-hop header
        packet.extend_from_slice(&[17, 0, 0, 0, 0, 0, 0, 0]);
        packet.extend_from_slice(&udp(50000, GAME_PORT, b"abc"));
        let len = u16::try_from(packet.len() - 40).unwrap();
        packet[4..6].copy_from_slice(&len.to_be_bytes());
        assert_eq!(parse_ip_packet(&packet).unwrap().2, b"abc");

        for len in 40..packet.len() {
            assert!(parse_ip_packet(&packet[..len]).is_none(), "length {len}");
        }
    }
}
