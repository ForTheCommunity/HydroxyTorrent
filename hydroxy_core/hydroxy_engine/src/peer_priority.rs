//! BEP 0040 — Canonical Peer Priority.
//!
//! Computes a deterministic CRC32C-based priority value for `(local, remote)` peer pairs
//! so all clients in a swarm converge on a well-connected, balanced peer graph and resist
//! Sybil clustering from a single subnet. Lower priority values represent higher priority.

use std::collections::VecDeque;
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr};

use hydroxy_dht::id::crc32c;
use hydroxy_tracker::Peer;

/// Computes the BEP 0040 Canonical Peer Priority for two socket endpoints.
/// Lower `u32` values indicate higher connection priority.
pub fn canonical_peer_priority(a: SocketAddr, b: SocketAddr) -> u32 {
    let ip_a = Peer::normalize_ip(a.ip());
    let ip_b = Peer::normalize_ip(b.ip());

    // Same IP: hash the two big-endian ports in ascending order.
    if ip_a == ip_b {
        let (lo, hi) = if a.port() <= b.port() {
            (a.port(), b.port())
        } else {
            (b.port(), a.port())
        };
        let mut buf = [0u8; 4];
        buf[0..2].copy_from_slice(&lo.to_be_bytes());
        buf[2..4].copy_from_slice(&hi.to_be_bytes());
        return crc32c(&buf);
    }

    match (ip_a, ip_b) {
        (IpAddr::V4(v4_a), IpAddr::V4(v4_b)) => {
            let oa = v4_a.octets();
            let ob = v4_b.octets();
            let mask: [u8; 4] = if oa[0..2] != ob[0..2] {
                [0xFF, 0xFF, 0x55, 0x55]
            } else if oa[2] != ob[2] {
                [0xFF, 0xFF, 0xFF, 0x55]
            } else {
                [0xFF, 0xFF, 0xFF, 0xFF]
            };

            let ma = [
                oa[0] & mask[0],
                oa[1] & mask[1],
                oa[2] & mask[2],
                oa[3] & mask[3],
            ];
            let mb = [
                ob[0] & mask[0],
                ob[1] & mask[1],
                ob[2] & mask[2],
                ob[3] & mask[3],
            ];

            let mut buf = [0u8; 8];
            if ma <= mb {
                buf[0..4].copy_from_slice(&ma);
                buf[4..8].copy_from_slice(&mb);
            } else {
                buf[0..4].copy_from_slice(&mb);
                buf[4..8].copy_from_slice(&ma);
            }
            crc32c(&buf)
        }
        (IpAddr::V6(v6_a), IpAddr::V6(v6_b)) => {
            let oa = v6_a.octets();
            let ob = v6_b.octets();

            // Base IPv6 mask is /48 (`ffff:ffff:ffff:5555:...`), extending 0xFF
            // byte-by-byte while prefix bytes match (per BEP 0040).
            let mut mask = [0x55u8; 16];
            for i in 0..6 {
                mask[i] = 0xFF;
            }
            if oa[0..6] == ob[0..6] {
                for i in 6..16 {
                    mask[i] = 0xFF;
                    if oa[i] != ob[i] {
                        break;
                    }
                }
            }

            let mut ma = [0u8; 16];
            let mut mb = [0u8; 16];
            for i in 0..16 {
                ma[i] = oa[i] & mask[i];
                mb[i] = ob[i] & mask[i];
            }

            let mut buf = [0u8; 32];
            if ma <= mb {
                buf[0..16].copy_from_slice(&ma);
                buf[16..32].copy_from_slice(&mb);
            } else {
                buf[0..16].copy_from_slice(&mb);
                buf[16..32].copy_from_slice(&ma);
            }
            crc32c(&buf)
        }
        // Mixed address families: deterministic fallback over remote IP bytes
        _ => match ip_b {
            IpAddr::V4(v4) => crc32c(&v4.octets()),
            IpAddr::V6(v6) => crc32c(&v6.octets()),
        },
    }
}

/// Computes the BEP 0040 priority of a candidate `peer` relative to our best known
/// external IPv4/IPv6 endpoint (falling back to loopback + `listen_port` when unknown).
pub fn peer_priority_for_local(
    peer: &Peer,
    external_v4: Option<Ipv4Addr>,
    external_v6: Option<Ipv6Addr>,
    listen_port: u16,
) -> u32 {
    let remote = SocketAddr::new(peer.ip_addr, peer.port);
    let local = match peer.ip_addr {
        IpAddr::V4(_) => SocketAddr::new(
            IpAddr::V4(external_v4.unwrap_or(Ipv4Addr::LOCALHOST)),
            listen_port,
        ),
        IpAddr::V6(_) => SocketAddr::new(
            IpAddr::V6(external_v6.unwrap_or(Ipv6Addr::LOCALHOST)),
            listen_port,
        ),
    };
    canonical_peer_priority(local, remote)
}

/// Sorts `peer_pool` in-place in ascending BEP 0040 priority order so the highest-priority
/// peers are popped first from `pop_front()`.
pub fn sort_peer_pool(
    pool: &mut VecDeque<Peer>,
    external_v4: Option<Ipv4Addr>,
    external_v6: Option<Ipv6Addr>,
    listen_port: u16,
) {
    if pool.len() <= 1 {
        return;
    }
    pool.make_contiguous()
        .sort_by_key(|p| peer_priority_for_local(p, external_v4, external_v6, listen_port));
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::net::{SocketAddrV4, SocketAddrV6};

    #[test]
    fn test_bep0040_official_test_vectors() {
        // Official BEP 0040 test vector 1: different /16 -> 0xec2d7224
        let a = SocketAddr::V4(SocketAddrV4::new(Ipv4Addr::new(123, 213, 32, 10), 6881));
        let b = SocketAddr::V4(SocketAddrV4::new(Ipv4Addr::new(98, 76, 54, 32), 51413));
        assert_eq!(canonical_peer_priority(a, b), 0xec2d_7224);
        // Symmetry: priority(a, b) == priority(b, a)
        assert_eq!(canonical_peer_priority(b, a), 0xec2d_7224);

        // Official BEP 0040 test vector 2: same /24 -> 0x99568189
        let c = SocketAddr::V4(SocketAddrV4::new(Ipv4Addr::new(123, 213, 32, 234), 6881));
        assert_eq!(canonical_peer_priority(a, c), 0x9956_8189);
        assert_eq!(canonical_peer_priority(c, a), 0x9956_8189);

        // Same IP, different ports: symmetric and port-dependent
        let a2 = SocketAddr::V4(SocketAddrV4::new(Ipv4Addr::new(123, 213, 32, 10), 6882));
        assert_eq!(
            canonical_peer_priority(a, a2),
            canonical_peer_priority(a2, a)
        );
    }

    #[test]
    fn test_bep0040_ipv6_symmetry_and_pool_sorting() {
        let v6_a = SocketAddr::V6(SocketAddrV6::new(
            "2001:db8:85a3::1".parse().unwrap(),
            6881,
            0,
            0,
        ));
        let v6_b = SocketAddr::V6(SocketAddrV6::new(
            "2001:db8:85a3::2".parse().unwrap(),
            51413,
            0,
            0,
        ));
        assert_eq!(
            canonical_peer_priority(v6_a, v6_b),
            canonical_peer_priority(v6_b, v6_a)
        );

        let local_v4 = Some(Ipv4Addr::new(123, 213, 32, 10));
        let p_low = Peer {
            ip_addr: IpAddr::V4(Ipv4Addr::new(98, 76, 54, 32)),
            port: 51413,
        }; // 0xec2d7224
        let p_high = Peer {
            ip_addr: IpAddr::V4(Ipv4Addr::new(123, 213, 32, 234)),
            port: 6881,
        }; // 0x99568189 (lower u32 = higher priority)

        let mut pool = VecDeque::from([p_low, p_high]);
        sort_peer_pool(&mut pool, local_v4, None, 6881);
        assert_eq!(pool.pop_front().unwrap(), p_high);
        assert_eq!(pool.pop_front().unwrap(), p_low);
    }
}
