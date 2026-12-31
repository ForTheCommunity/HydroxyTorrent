// BEP 0015 (UDP Tracker Protocol) & BEP 0041 (UDP Tracker Protocol Extensions).
//
// Implements the UDP tracker connect/announce handshake along with BEP 0041
// option extensions (`EndOfOptions`, `NOP`, and `URLData` for transmitting
// request paths and query strings such as private-tracker passkeys).

use std::{net::SocketAddr, time::Duration};

use tokio::net::UdpSocket;

use crate::{Peer, Tracker, TrackerEvents, TrackerResponse, errors::TrackerError};

const MAGIC_CONSTANT: i64 = 0x41727101980;
const ACTION_CONNECT: i32 = 0;
const ACTION_ANNOUNCE: i32 = 1;
const ACTION_ERROR: i32 = 3;

/// BEP 0041 option type constants.
pub const OPT_END_OF_OPTIONS: u8 = 0x00;
pub const OPT_NOP: u8 = 0x01;
pub const OPT_URL_DATA: u8 = 0x02;

/// Maximum payload length for a single BEP 0041 `URLData` option chunk.
const MAX_URL_DATA_CHUNK: usize = 255;

/// Parsed BEP 0041 option item.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum UdpTrackerOption {
    EndOfOptions,
    Nop,
    UrlData(Vec<u8>),
    Unknown { option_type: u8, data: Vec<u8> },
}

/// Parses a `udp://` tracker announce URL into `(host, port, optional_url_data)`.
///
/// `url_data` captures the request path and optional `?query` (excluding any `#fragment`)
/// as required by BEP 0041 `URLData`.
pub fn parse_udp_tracker_url(announce_url: &str) -> Result<(String, u16, Option<String>), TrackerError> {
    let rest = announce_url
        .strip_prefix("udp://")
        .ok_or_else(|| TrackerError::InvalidUrl(announce_url.to_string()))?;

    // Strip any URL fragment (#...)
    let no_fragment = rest.split('#').next().unwrap_or(rest);

    // Split authority from path/query
    let (authority, raw_path_query) = match no_fragment.find(|c| c == '/' || c == '?') {
        Some(idx) => (&no_fragment[..idx], Some(&no_fragment[idx..])),
        None => (no_fragment, None),
    };

    if authority.is_empty() {
        return Err(TrackerError::InvalidUrl(announce_url.to_string()));
    }

    let (host, port) = if let Some(v6_rest) = authority.strip_prefix('[') {
        match v6_rest.split_once(']') {
            Some((h, after)) => {
                let p = after
                    .strip_prefix(':')
                    .map(|ps| {
                        ps.parse::<u16>()
                            .map_err(|_| TrackerError::InvalidUrl(announce_url.to_string()))
                    })
                    .transpose()?
                    .unwrap_or(80);
                (h, p)
            }
            None => return Err(TrackerError::InvalidUrl(announce_url.to_string())),
        }
    } else {
        match authority.rsplit_once(':') {
            Some((h, p)) => (
                h,
                p.parse::<u16>()
                    .map_err(|_| TrackerError::InvalidUrl(announce_url.to_string()))?,
            ),
            None => (authority, 80),
        }
    };

    if host.is_empty() {
        return Err(TrackerError::InvalidUrl(announce_url.to_string()));
    }

    let url_data = raw_path_query.and_then(|pq| {
        if pq.is_empty() {
            None
        } else if pq.starts_with('?') {
            Some(format!("/{}", pq))
        } else {
            Some(pq.to_string())
        }
    });

    Ok((host.to_string(), port, url_data))
}

/// Encodes a BEP 0041 `URLData` string into one or more `0x02 <len> <bytes>` chunks.
/// Strings longer than 255 bytes are split into consecutive `URLData` options per BEP 0041.
pub fn encode_url_data_options(url_data: &[u8]) -> Vec<u8> {
    if url_data.is_empty() {
        return Vec::new();
    }
    let chunks = url_data.chunks(MAX_URL_DATA_CHUNK);
    let mut out = Vec::with_capacity(url_data.len() + chunks.len() * 2);
    for chunk in chunks {
        out.push(OPT_URL_DATA);
        out.push(chunk.len() as u8);
        out.extend_from_slice(chunk);
    }
    out
}

/// Decodes BEP 0041 extension options appended after byte 98 of a UDP announce request.
pub fn decode_options(mut bytes: &[u8]) -> Result<Vec<UdpTrackerOption>, TrackerError> {
    let mut opts = Vec::new();
    while !bytes.is_empty() {
        let opt_type = bytes[0];
        bytes = &bytes[1..];
        match opt_type {
            OPT_END_OF_OPTIONS => {
                opts.push(UdpTrackerOption::EndOfOptions);
                break;
            }
            OPT_NOP => {
                opts.push(UdpTrackerOption::Nop);
            }
            other => {
                if bytes.is_empty() {
                    return Err(TrackerError::TrackerResponseParseError(format!(
                        "Truncated BEP 0041 option 0x{:02x} missing length byte",
                        other
                    )));
                }
                let len = bytes[0] as usize;
                bytes = &bytes[1..];
                if bytes.len() < len {
                    return Err(TrackerError::TrackerResponseParseError(format!(
                        "Truncated BEP 0041 option 0x{:02x}: expected {} bytes, got {}",
                        other,
                        len,
                        bytes.len()
                    )));
                }
                let data = bytes[..len].to_vec();
                bytes = &bytes[len..];
                if other == OPT_URL_DATA {
                    opts.push(UdpTrackerOption::UrlData(data));
                } else {
                    opts.push(UdpTrackerOption::Unknown {
                        option_type: other,
                        data,
                    });
                }
            }
        }
    }
    Ok(opts)
}

/// Reassembles the concatenated BEP 0041 `URLData` bytes from a slice of parsed options.
pub fn extract_url_data(options: &[UdpTrackerOption]) -> Option<Vec<u8>> {
    let mut combined = Vec::new();
    let mut found = false;
    for opt in options {
        if let UdpTrackerOption::UrlData(chunk) = opt {
            found = true;
            combined.extend_from_slice(chunk);
        }
    }
    found.then_some(combined)
}

/// Builds a complete BEP 0015 + BEP 0041 UDP announce request packet.
pub fn build_announce_request(
    connection_id: i64,
    transaction_id: i32,
    tracker: &Tracker,
    key: u32,
    url_data: Option<&str>,
) -> Vec<u8> {
    let ext_bytes = url_data
        .map(|s| encode_url_data_options(s.as_bytes()))
        .unwrap_or_default();

    let mut req = Vec::with_capacity(98 + ext_bytes.len());
    req.extend_from_slice(&connection_id.to_be_bytes());
    req.extend_from_slice(&ACTION_ANNOUNCE.to_be_bytes());
    req.extend_from_slice(&transaction_id.to_be_bytes());
    req.extend_from_slice(&tracker.info_hash);
    req.extend_from_slice(&tracker.peer_id);
    req.extend_from_slice(&tracker.downloaded.to_be_bytes());
    req.extend_from_slice(&tracker.remaining_size.to_be_bytes());
    req.extend_from_slice(&tracker.uploaded.to_be_bytes());

    let event = match tracker.event {
        Some(TrackerEvents::Completed) => 1i32,
        Some(TrackerEvents::Started) => 2i32,
        Some(TrackerEvents::Stopped) => 3i32,
        Some(TrackerEvents::Paused) | None => 0i32,
    };
    req.extend_from_slice(&event.to_be_bytes());
    // IP address (0 = default, tracker uses packet source IP)
    req.extend_from_slice(&0u32.to_be_bytes());
    // Random session key
    req.extend_from_slice(&key.to_be_bytes());
    // num_want (-1 = default)
    req.extend_from_slice(&(-1i32).to_be_bytes());
    // Listening port
    let port: u16 = tracker.port.parse().unwrap_or(6881);
    req.extend_from_slice(&port.to_be_bytes());

    // BEP 0041 extensions appended immediately after byte 98
    req.extend_from_slice(&ext_bytes);
    req
}

pub async fn announce(tracker: &Tracker) -> Result<TrackerResponse, TrackerError> {
    let (host, port, url_data) = parse_udp_tracker_url(&tracker.announce_url)?;

    let resolved_addrs = crate::resolve_host_ports(&host, port).await?;
    let mut last_err: Option<TrackerError> = None;

    for resolved_addr in resolved_addrs {
        match announce_to_addr(tracker, resolved_addr, url_data.as_deref()).await {
            Ok(resp) => return Ok(resp),
            Err(e) => {
                last_err = Some(e);
            }
        }
    }

    Err(last_err.unwrap_or_else(|| {
        TrackerError::NetworkError(format!(
            "No reachable UDP endpoint for {}",
            tracker.announce_url
        ))
    }))
}

async fn announce_to_addr(
    tracker: &Tracker,
    resolved_addr: SocketAddr,
    url_data: Option<&str>,
) -> Result<TrackerResponse, TrackerError> {
    let bind_addr = match resolved_addr {
        SocketAddr::V4(_) => "0.0.0.0:0",
        SocketAddr::V6(_) => "[::]:0",
    };
    let socket = UdpSocket::bind(bind_addr).await?;
    socket.connect(resolved_addr).await?;

    // 1. BEP 0015 Connect handshake
    let connect_tx_id: i32 = rand::random();
    let mut connect_req = [0u8; 16];
    connect_req[0..8].copy_from_slice(&MAGIC_CONSTANT.to_be_bytes());
    connect_req[8..12].copy_from_slice(&ACTION_CONNECT.to_be_bytes());
    connect_req[12..16].copy_from_slice(&connect_tx_id.to_be_bytes());

    socket.send(&connect_req).await?;

    let mut connect_resp = [0u8; 512];
    let cn = tokio::time::timeout(Duration::from_secs(5), socket.recv(&mut connect_resp)).await??;
    if cn < 8 {
        return Err(TrackerError::TrackerResponseParseError(
            "UDP connect response too short".to_string(),
        ));
    }
    let connect_action = i32::from_be_bytes(connect_resp[0..4].try_into().unwrap());
    let connect_resp_tx = i32::from_be_bytes(connect_resp[4..8].try_into().unwrap());
    if connect_resp_tx != connect_tx_id {
        return Err(TrackerError::TrackerResponseParseError(
            "UDP connect transaction_id mismatch".to_string(),
        ));
    }
    if connect_action == ACTION_ERROR {
        let msg = String::from_utf8_lossy(&connect_resp[8..cn]).to_string();
        return Err(TrackerError::NetworkError(format!(
            "UDP tracker error: {}",
            msg
        )));
    }
    if connect_action != ACTION_CONNECT || cn < 16 {
        return Err(TrackerError::TrackerResponseParseError(
            "Invalid UDP connect response".to_string(),
        ));
    }

    let connection_id = i64::from_be_bytes(connect_resp[8..16].try_into().unwrap());

    // 2. BEP 0015 + BEP 0041 Announce request
    let announce_tx_id: i32 = rand::random();
    let key: u32 = rand::random();
    let announce_req = build_announce_request(connection_id, announce_tx_id, tracker, key, url_data);

    socket.send(&announce_req).await?;

    let mut announce_resp = vec![0u8; 2048];
    let n = tokio::time::timeout(Duration::from_secs(5), socket.recv(&mut announce_resp)).await??;

    if n < 8 {
        return Err(TrackerError::TrackerResponseParseError(
            "Response packet too short (Less than 8 Bytes)".to_string(),
        ));
    }

    let resp_action = i32::from_be_bytes(announce_resp[0..4].try_into().unwrap());
    let resp_tx_id = i32::from_be_bytes(announce_resp[4..8].try_into().unwrap());
    if resp_tx_id != announce_tx_id {
        return Err(TrackerError::TrackerResponseParseError(
            "UDP announce transaction_id mismatch".to_string(),
        ));
    }
    if resp_action == ACTION_ERROR {
        let msg = String::from_utf8_lossy(&announce_resp[8..n]).to_string();
        return Err(TrackerError::NetworkError(format!(
            "UDP tracker error: {}",
            msg
        )));
    }
    if resp_action != ACTION_ANNOUNCE || n < 20 {
        return Err(TrackerError::TrackerResponseParseError(
            "Response packet too short or unexpected action".to_string(),
        ));
    }

    let interval = u32::from_be_bytes([
        announce_resp[8],
        announce_resp[9],
        announce_resp[10],
        announce_resp[11],
    ]) as usize;

    let incomplete = u32::from_be_bytes([
        announce_resp[12],
        announce_resp[13],
        announce_resp[14],
        announce_resp[15],
    ]) as usize;

    let complete = u32::from_be_bytes([
        announce_resp[16],
        announce_resp[17],
        announce_resp[18],
        announce_resp[19],
    ]) as usize;

    // BEP 0015 / BEP 0007: 6 bytes per peer over IPv4, 18 bytes per peer over IPv6
    let peer_data = &announce_resp[20..n];
    let (ipv4_peers, ipv6_peers) = match resolved_addr {
        SocketAddr::V4(_) => (Peer::parse_peers(peer_data), Vec::new()),
        SocketAddr::V6(_) => (Vec::new(), Peer::parse_peers6(peer_data)),
    };

    Ok(TrackerResponse {
        complete,
        downloaded: 0,
        incomplete,
        interval,
        ipv4_peers,
        ipv6_peers,
        min_interval: 0,
        external_ip: None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::net::{IpAddr, Ipv4Addr};

    #[test]
    fn test_bep0041_url_parsing_and_chunked_url_data_roundtrip() {
        let (host, port, data) =
            parse_udp_tracker_url("udp://tracker.example.com:6969/announce?passkey=abc123#frag")
                .unwrap();
        assert_eq!(host, "tracker.example.com");
        assert_eq!(port, 6969);
        assert_eq!(data.as_deref(), Some("/announce?passkey=abc123"));

        let (v6_host, v6_port, v6_data) =
            parse_udp_tracker_url("udp://[2001:db8::1]:1337/a/b?k=1").unwrap();
        assert_eq!(v6_host, "2001:db8::1");
        assert_eq!(v6_port, 1337);
        assert_eq!(v6_data.as_deref(), Some("/a/b?k=1"));

        let (_, _, bare_data) = parse_udp_tracker_url("udp://tracker.example.com:6969").unwrap();
        assert_eq!(bare_data, None);

        // Encode > 255-byte URLData -> splits cleanly across multiple 0x02 chunks
        let long_path = format!("/announce?token={}", "a".repeat(300));
        let encoded = encode_url_data_options(long_path.as_bytes());
        assert_eq!(encoded[0], OPT_URL_DATA);
        assert_eq!(encoded[1], 255);
        assert_eq!(encoded[257], OPT_URL_DATA);
        assert_eq!(encoded[258], (long_path.len() - 255) as u8);

        let decoded = decode_options(&encoded).unwrap();
        assert_eq!(decoded.len(), 2);
        let reassembled = extract_url_data(&decoded).unwrap();
        assert_eq!(reassembled, long_path.as_bytes());

        // NOP + Unknown TLV + EndOfOptions parsing
        let mut mixed = vec![OPT_NOP, 0x09, 2, 0xDE, 0xAD];
        mixed.extend_from_slice(&encode_url_data_options(b"/p?x=1"));
        mixed.push(OPT_END_OF_OPTIONS);
        mixed.extend_from_slice(&[0xFF, 0xFF]); // ignored trailing bytes after EndOfOptions

        let parsed = decode_options(&mixed).unwrap();
        assert_eq!(parsed[0], UdpTrackerOption::Nop);
        assert_eq!(
            parsed[1],
            UdpTrackerOption::Unknown {
                option_type: 0x09,
                data: vec![0xDE, 0xAD]
            }
        );
        assert_eq!(extract_url_data(&parsed).unwrap(), b"/p?x=1");
        assert_eq!(parsed.last(), Some(&UdpTrackerOption::EndOfOptions));
    }

    #[tokio::test]
    async fn test_bep0041_end_to_end_udp_announce_with_url_data() {
        let server_sock = UdpSocket::bind("127.0.0.1:0").await.unwrap();
        let server_addr = server_sock.local_addr().unwrap();

        let (captured_tx, captured_rx) = tokio::sync::oneshot::channel::<(Vec<u8>, u16)>();
        let server_task = tokio::spawn(async move {
            let mut buf = [0u8; 2048];
            // 1. Connect request
            let (n, peer) = server_sock.recv_from(&mut buf).await.unwrap();
            assert_eq!(n, 16);
            assert_eq!(i64::from_be_bytes(buf[0..8].try_into().unwrap()), MAGIC_CONSTANT);
            assert_eq!(i32::from_be_bytes(buf[8..12].try_into().unwrap()), ACTION_CONNECT);
            let tx_id = &buf[12..16];

            let conn_id: i64 = 0x1122_3344_5566_7788;
            let mut c_resp = [0u8; 16];
            c_resp[0..4].copy_from_slice(&ACTION_CONNECT.to_be_bytes());
            c_resp[4..8].copy_from_slice(tx_id);
            c_resp[8..16].copy_from_slice(&conn_id.to_be_bytes());
            server_sock.send_to(&c_resp, peer).await.unwrap();

            // 2. Announce request with BEP 0041 URLData
            let (n, peer) = server_sock.recv_from(&mut buf).await.unwrap();
            assert!(n > 98);
            assert_eq!(i64::from_be_bytes(buf[0..8].try_into().unwrap()), conn_id);
            assert_eq!(i32::from_be_bytes(buf[8..12].try_into().unwrap()), ACTION_ANNOUNCE);
            let ann_tx = &buf[12..16];
            let reported_port = u16::from_be_bytes([buf[96], buf[97]]);
            let opts = decode_options(&buf[98..n]).unwrap();
            let url_data = extract_url_data(&opts).unwrap();
            let _ = captured_tx.send((url_data, reported_port));

            // Reply with 1 peer: 203.0.113.5:51413
            let mut a_resp = Vec::with_capacity(26);
            a_resp.extend_from_slice(&ACTION_ANNOUNCE.to_be_bytes());
            a_resp.extend_from_slice(ann_tx);
            a_resp.extend_from_slice(&1800u32.to_be_bytes()); // interval
            a_resp.extend_from_slice(&2u32.to_be_bytes()); // leechers
            a_resp.extend_from_slice(&5u32.to_be_bytes()); // seeders
            a_resp.extend_from_slice(&[203, 0, 113, 5]);
            a_resp.extend_from_slice(&51413u16.to_be_bytes());
            server_sock.send_to(&a_resp, peer).await.unwrap();
        });

        let tracker = Tracker {
            announce_url: format!(
                "udp://127.0.0.1:{}/announce?passkey=supersecret",
                server_addr.port()
            ),
            peer_id: [0x11; 20],
            port: "9999".to_string(),
            info_hash: [0x22; 20],
            downloaded: 0,
            uploaded: 0,
            remaining_size: 1024,
            event: Some(TrackerEvents::Started),
        };

        let resp = tracker.announce().await.unwrap();
        assert_eq!(resp.interval, 1800);
        assert_eq!(resp.incomplete, 2);
        assert_eq!(resp.complete, 5);
        assert_eq!(resp.ipv4_peers.len(), 1);
        assert_eq!(
            resp.ipv4_peers[0],
            Peer {
                ip_addr: IpAddr::V4(Ipv4Addr::new(203, 0, 113, 5)),
                port: 51413,
            }
        );

        let (captured_url_data, reported_port) = captured_rx.await.unwrap();
        assert_eq!(captured_url_data, b"/announce?passkey=supersecret");
        assert_eq!(reported_port, 9999);
        server_task.await.unwrap();
    }
}
