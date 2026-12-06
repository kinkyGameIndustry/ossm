//! Minimal mDNS responder (RFC 6762): answers IPv4 address queries for
//! `<hostname>.local`, so the viewer is at e.g. `http://ossm.local/`.

use embassy_net::udp::{PacketMetadata, UdpSocket};
use embassy_net::{IpAddress, IpEndpoint, Ipv4Address, Stack};
use embassy_time::{Duration, Timer};
use log::{info, warn};

const MDNS_PORT: u16 = 5353;
const MDNS_GROUP: Ipv4Address = Ipv4Address::new(224, 0, 0, 251);
const TYPE_A: u16 = 1;
const TYPE_ANY: u16 = 255;
const CLASS_IN: u16 = 1;
/// Requests a unicast response (QU bit) in a question's class
const UNICAST_RESPONSE: u16 = 0x8000;
/// Tells caches to replace older records for the name, in an answer's class
const CACHE_FLUSH: u16 = 0x8000;
const TTL_SECS: u32 = 120;

/// How to answer a query.
#[derive(Debug, PartialEq, Eq)]
pub enum Reply {
    /// Send the answer to the multicast group
    Multicast(usize),
    /// Send the answer back to the sender only
    Unicast(usize),
}

/// The answer to `query` if it asks for `<hostname>.local`, written to `out`.
pub fn answer(query: &[u8], hostname: &str, ip: [u8; 4], out: &mut [u8]) -> Option<Reply> {
    if query.len() < 12 || query[2] & 0x80 != 0 {
        // Too short, or a response
        return None;
    }
    let questions = u16::from_be_bytes([query[4], query[5]]);
    let mut offset = 12;
    let mut unicast = None;
    for _ in 0..questions {
        let (matches, end) = name_matches(query, offset, hostname)?;
        let fields = query.get(end..end + 4)?;
        let qtype = u16::from_be_bytes([fields[0], fields[1]]);
        let qclass = u16::from_be_bytes([fields[2], fields[3]]);
        offset = end + 4;
        if matches && (qtype == TYPE_A || qtype == TYPE_ANY) && qclass & !UNICAST_RESPONSE == CLASS_IN {
            unicast = Some(unicast.unwrap_or(true) && qclass & UNICAST_RESPONSE != 0);
        }
    }
    let len = announcement(hostname, ip, out)?;
    Some(if unicast? { Reply::Unicast(len) } else { Reply::Multicast(len) })
}

/// An unsolicited answer for `<hostname>.local`, e.g. when the address changes.
pub fn announcement(hostname: &str, ip: [u8; 4], out: &mut [u8]) -> Option<usize> {
    let mut len = 0;
    let mut put = |bytes: &[u8]| -> Option<()> {
        out.get_mut(len..len + bytes.len())?.copy_from_slice(bytes);
        len += bytes.len();
        Some(())
    };
    // id 0, flags: response + authoritative, 0 questions, 1 answer
    put(&[0, 0, 0x84, 0, 0, 0, 0, 1, 0, 0, 0, 0])?;
    for label in [hostname, "local"] {
        put(&[label.len() as u8])?;
        put(label.as_bytes())?;
    }
    put(&[0])?;
    put(&TYPE_A.to_be_bytes())?;
    put(&(CLASS_IN | CACHE_FLUSH).to_be_bytes())?;
    put(&TTL_SECS.to_be_bytes())?;
    put(&4u16.to_be_bytes())?;
    put(&ip)?;
    Some(len)
}

/// Whether the name at `offset` is `<hostname>.local`, and where it ends.
fn name_matches(packet: &[u8], offset: usize, hostname: &str) -> Option<(bool, usize)> {
    let expected = [hostname, "local"];
    let mut matches = true;
    let mut label_index = 0;
    let mut position = offset;
    let mut end = None;
    // Bounded, so a compression loop can not hang
    for _ in 0..32 {
        let len = *packet.get(position)? as usize;
        if len == 0 {
            return Some((matches && label_index == expected.len(), end.unwrap_or(position + 1)));
        }
        if len & 0xC0 == 0xC0 {
            // Compression pointer: the name continues elsewhere
            let pointer = ((len & 0x3F) << 8) | *packet.get(position + 1)? as usize;
            end.get_or_insert(position + 2);
            position = pointer;
            continue;
        }
        let label = packet.get(position + 1..position + 1 + len)?;
        matches &= expected
            .get(label_index)
            .is_some_and(|expected| expected.as_bytes().eq_ignore_ascii_case(label));
        label_index += 1;
        position += 1 + len;
    }
    None
}

/// Answers mDNS queries for `<hostname>.local` while the network is up.
#[embassy_executor::task]
pub async fn mdns_task(stack: Stack<'static>, hostname: &'static str) {
    let mut rx_meta = [PacketMetadata::EMPTY; 4];
    let mut rx_buffer = [0u8; 512];
    let mut tx_meta = [PacketMetadata::EMPTY; 4];
    let mut tx_buffer = [0u8; 512];
    let mut socket = UdpSocket::new(stack, &mut rx_meta, &mut rx_buffer, &mut tx_meta, &mut tx_buffer);
    if let Err(err) = socket.bind(MDNS_PORT) {
        warn!("mDNS: could not bind: {:?}", err);
        return;
    }
    let group = IpEndpoint::new(IpAddress::Ipv4(MDNS_GROUP), MDNS_PORT);
    let mut query = [0u8; 512];
    let mut reply = [0u8; 128];

    loop {
        stack.wait_config_up().await;
        let Some(config) = stack.config_v4() else { continue };
        let ip = config.address.address().octets();
        if let Err(err) = stack.join_multicast_group(MDNS_GROUP) {
            warn!("mDNS: could not join the multicast group: {:?}", err);
        }
        info!("Also reachable as http://{}.local/", hostname);

        // Announce the address twice, as RFC 6762 8.3 recommends
        for _ in 0..2 {
            if let Some(len) = announcement(hostname, ip, &mut reply) {
                let _ = socket.send_to(&reply[..len], group).await;
            }
            Timer::after(Duration::from_secs(1)).await;
        }

        while stack.is_config_up() {
            let Ok((len, meta)) = socket.recv_from(&mut query).await else {
                continue;
            };
            let destination = match answer(&query[..len], hostname, ip, &mut reply) {
                // Legacy resolvers (not from port 5353) expect a unicast reply
                Some(Reply::Multicast(len)) if meta.endpoint.port == MDNS_PORT => (len, group),
                Some(Reply::Multicast(len) | Reply::Unicast(len)) => (len, meta.endpoint),
                None => continue,
            };
            let _ = socket.send_to(&reply[..destination.0], destination.1).await;
        }
    }
}

#[cfg(test)]
mod tests {
    extern crate std;
    use super::*;
    use std::vec::Vec;

    fn query(name: &[&str], qtype: u16, qclass: u16) -> Vec<u8> {
        let mut q = std::vec![0, 0, 0, 0, 0, 1, 0, 0, 0, 0, 0, 0];
        for label in name {
            q.push(label.len() as u8);
            q.extend_from_slice(label.as_bytes());
        }
        q.push(0);
        q.extend_from_slice(&qtype.to_be_bytes());
        q.extend_from_slice(&qclass.to_be_bytes());
        q
    }

    const IP: [u8; 4] = [192, 168, 1, 42];

    #[test]
    fn answers_own_name() {
        let mut out = [0u8; 128];
        let reply = answer(&query(&["OSSM", "local"], TYPE_A, CLASS_IN), "ossm", IP, &mut out);
        let Some(Reply::Multicast(len)) = reply else { panic!("{reply:?}") };
        assert_eq!(&out[len - 4..len], &IP);
        assert_eq!(&out[..12], &[0, 0, 0x84, 0, 0, 0, 0, 1, 0, 0, 0, 0]);
        assert_eq!(&out[12..24], b"\x04ossm\x05local\x00");
    }

    #[test]
    fn unicast_when_asked() {
        let mut out = [0u8; 128];
        let reply = answer(&query(&["ossm", "local"], TYPE_ANY, CLASS_IN | UNICAST_RESPONSE), "ossm", IP, &mut out);
        assert!(matches!(reply, Some(Reply::Unicast(_))));
    }

    #[test]
    fn ignores_others() {
        let mut out = [0u8; 128];
        assert_eq!(answer(&query(&["other", "local"], TYPE_A, CLASS_IN), "ossm", IP, &mut out), None);
        assert_eq!(answer(&query(&["ossm", "local"], 28, CLASS_IN), "ossm", IP, &mut out), None);
        assert_eq!(answer(&query(&["ossm", "local", "x"], TYPE_A, CLASS_IN), "ossm", IP, &mut out), None);
        let mut response = query(&["ossm", "local"], TYPE_A, CLASS_IN);
        response[2] = 0x84;
        assert_eq!(answer(&response, "ossm", IP, &mut out), None);
        assert_eq!(answer(&[0; 5], "ossm", IP, &mut out), None);
    }

    #[test]
    fn follows_compression_and_stops_on_loops() {
        // Second question points back to the first name
        let mut q = query(&["ossm", "local"], TYPE_A, CLASS_IN);
        q[5] = 2;
        q.extend_from_slice(&[0xC0, 12, 0, 1, 0, 1]);
        let mut out = [0u8; 128];
        assert!(answer(&q, "ossm", IP, &mut out).is_some());
        // A pointer to itself
        let mut looped = std::vec![0, 0, 0, 0, 0, 1, 0, 0, 0, 0, 0, 0, 0xC0, 12, 0, 1, 0, 1];
        assert_eq!(answer(&looped, "ossm", IP, &mut out), None);
        looped.clear();
    }
}
