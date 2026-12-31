//! BEP 0016: Superseeding (Initial Seeding)
//!
//! Coordinates initial seeding across all connected peers of a completed torrent:
//! - Masquerades as a peer with 0 pieces (`HaveNone` / zero `Bitfield`, never `HaveAll`)
//! - Advertises a single rare piece (`Have(piece)`) per peer at a time, preferring pieces
//!   held by no connected peer and not yet offered to any other peer
//! - Holds back the next `Have` to a peer until a *different* connected peer announces
//!   `Have(piece)` (or reports it in a `Bitfield`), proving redistribution to the swarm
//! - Restricts served `Request` messages strictly to pieces explicitly advertised to that peer

use std::{
    collections::{HashMap, HashSet},
    net::IpAddr,
};

use hydroxy_peer_wire_proto::message::PeerMessage;
use tokio::sync::mpsc;

use crate::piece_allocator::PieceAllocator;

pub type PeerKey = (IpAddr, u16);

struct SuperSeedPeer {
    out_tx: mpsc::Sender<PeerMessage>,
    /// Pieces known to be held by this peer (from its `Bitfield`, `Have`, or `HaveAll`).
    has_pieces: HashSet<u32>,
    /// All pieces we have ever advertised to this peer via `Have(piece)`.
    offered_pieces: HashSet<u32>,
    /// Currently advertised piece awaiting redistribution confirmation from another peer.
    pending_piece: Option<u32>,
}

/// Shared BEP 0016 Superseeding coordinator for a single torrent swarm.
pub struct SuperSeeder {
    enabled: bool,
    total_pieces: usize,
    peers: HashMap<PeerKey, SuperSeedPeer>,
    /// Number of connected peers known to hold each piece.
    piece_holders: Vec<u32>,
    /// Number of active/historical offers of each piece (used to spread offers evenly).
    piece_offers: Vec<u32>,
}

impl SuperSeeder {
    pub fn new(total_pieces: usize, enabled: bool) -> Self {
        Self {
            enabled,
            total_pieces,
            peers: HashMap::new(),
            piece_holders: vec![0u32; total_pieces],
            piece_offers: vec![0u32; total_pieces],
        }
    }

    pub fn is_enabled(&self) -> bool {
        self.enabled
    }

    pub fn set_enabled(&mut self, enabled: bool) {
        self.enabled = enabled;
    }

    /// Registers a peer connection with the superseeder.
    pub fn register_peer(&mut self, key: PeerKey, out_tx: mpsc::Sender<PeerMessage>) {
        self.unregister_peer(key);
        self.peers.insert(
            key,
            SuperSeedPeer {
                out_tx,
                has_pieces: HashSet::new(),
                offered_pieces: HashSet::new(),
                pending_piece: None,
            },
        );
    }

    /// Removes a disconnected peer and releases its unconfirmed piece offer back to the pool.
    pub fn unregister_peer(&mut self, key: PeerKey) {
        if let Some(peer) = self.peers.remove(&key) {
            for p in peer.has_pieces {
                let idx = p as usize;
                if idx < self.piece_holders.len() {
                    self.piece_holders[idx] = self.piece_holders[idx].saturating_sub(1);
                }
            }
            if let Some(pending) = peer.pending_piece {
                let idx = pending as usize;
                if idx < self.piece_offers.len() {
                    self.piece_offers[idx] = self.piece_offers[idx].saturating_sub(1);
                }
            }
        }
    }

    /// Returns `true` if `piece` has been explicitly advertised to `key` via BEP 0016.
    pub fn is_piece_offered_to(&self, key: PeerKey, piece: u32) -> bool {
        self.peers
            .get(&key)
            .map(|p| p.offered_pieces.contains(&piece))
            .unwrap_or(false)
    }

    /// Records a peer's initial `Bitfield` (or `HaveAll` / `HaveNone`), confirms any other
    /// peer's pending pieces present in this bitfield, and returns `(sender, piece)` `Have`
    /// messages to send immediately.
    pub fn on_peer_bitfield(
        &mut self,
        key: PeerKey,
        bitfield: &[u8],
    ) -> Vec<(mpsc::Sender<PeerMessage>, u32)> {
        if !self.enabled || self.total_pieces == 0 {
            return Vec::new();
        }

        let mut newly_reported = Vec::new();
        if let Some(peer) = self.peers.get_mut(&key) {
            for idx in 0..self.total_pieces {
                if PieceAllocator::check_piece(bitfield, idx) {
                    let p = idx as u32;
                    if peer.has_pieces.insert(p) {
                        self.piece_holders[idx] = self.piece_holders[idx].saturating_add(1);
                        newly_reported.push(p);
                    }
                }
            }
        } else {
            return Vec::new();
        }

        let mut offers = Vec::new();
        for piece in newly_reported {
            offers.extend(self.confirm_redistribution_from(key, piece));
        }
        if let Some(offer) = self.offer_next_piece_to(key) {
            offers.push(offer);
        }
        offers
    }

    /// Records a `Have(piece)` received from `key`. If any *other* peer had `piece` as its
    /// pending superseed offer, that peer's redistribution is confirmed and it immediately
    /// receives the next rarest piece.
    pub fn on_peer_have(
        &mut self,
        key: PeerKey,
        piece: u32,
    ) -> Vec<(mpsc::Sender<PeerMessage>, u32)> {
        if !self.enabled || (piece as usize) >= self.total_pieces {
            return Vec::new();
        }

        if let Some(peer) = self.peers.get_mut(&key) {
            if peer.has_pieces.insert(piece) {
                self.piece_holders[piece as usize] =
                    self.piece_holders[piece as usize].saturating_add(1);
            }
        } else {
            return Vec::new();
        }

        let mut offers = self.confirm_redistribution_from(key, piece);
        if self
            .peers
            .get(&key)
            .map(|p| p.pending_piece.is_none() && p.offered_pieces.is_empty())
            .unwrap_or(false)
        {
            if let Some(offer) = self.offer_next_piece_to(key) {
                offers.push(offer);
            }
        }
        offers
    }

    /// Ensures a peer that has not yet been offered any piece (e.g. sent `HaveNone` or
    /// omitted `Bitfield`) receives its initial rare piece offer.
    pub fn ensure_initial_offer(&mut self, key: PeerKey) -> Option<(mpsc::Sender<PeerMessage>, u32)> {
        if !self.enabled || self.total_pieces == 0 {
            return None;
        }
        let needs_initial = self
            .peers
            .get(&key)
            .map(|p| p.pending_piece.is_none() && p.offered_pieces.is_empty())
            .unwrap_or(false);
        if needs_initial {
            self.offer_next_piece_to(key)
        } else {
            None
        }
    }

    /// Checks whether `reporter` reporting `piece` proves redistribution for any other peer.
    fn confirm_redistribution_from(
        &mut self,
        reporter: PeerKey,
        piece: u32,
    ) -> Vec<(mpsc::Sender<PeerMessage>, u32)> {
        let confirmed_peers: Vec<PeerKey> = self
            .peers
            .iter()
            .filter_map(|(&other_key, peer)| {
                if other_key != reporter && peer.pending_piece == Some(piece) {
                    Some(other_key)
                } else {
                    None
                }
            })
            .collect();

        let mut offers = Vec::new();
        for other_key in confirmed_peers {
            if let Some(peer) = self.peers.get_mut(&other_key) {
                peer.pending_piece = None;
            }
            if let Some(offer) = self.offer_next_piece_to(other_key) {
                offers.push(offer);
            }
        }
        offers
    }

    /// Selects the rarest unoffered piece that `key` does not hold and records it as `pending_piece`.
    fn offer_next_piece_to(&mut self, key: PeerKey) -> Option<(mpsc::Sender<PeerMessage>, u32)> {
        let peer = self.peers.get(&key)?;
        if peer.pending_piece.is_some() {
            return None;
        }

        // Choose piece minimizing (holders_in_swarm, offers_so_far, index),
        // skipping pieces the peer already holds or was already offered.
        let mut best: Option<(usize, u32, u32)> = None;
        for idx in 0..self.total_pieces {
            let p = idx as u32;
            if peer.has_pieces.contains(&p) || peer.offered_pieces.contains(&p) {
                continue;
            }
            let holders = self.piece_holders[idx];
            let offers = self.piece_offers[idx];
            let is_better = match best {
                None => true,
                Some((_, best_holders, best_offers)) => {
                    holders < best_holders || (holders == best_holders && offers < best_offers)
                }
            };
            if is_better {
                best = Some((idx, holders, offers));
                if holders == 0 && offers == 0 {
                    break;
                }
            }
        }

        let (chosen_idx, _, _) = best?;
        let chosen = chosen_idx as u32;
        self.piece_offers[chosen_idx] = self.piece_offers[chosen_idx].saturating_add(1);

        let peer_mut = self.peers.get_mut(&key)?;
        peer_mut.pending_piece = Some(chosen);
        peer_mut.offered_pieces.insert(chosen);
        Some((peer_mut.out_tx.clone(), chosen))
    }
}

/// Sends BEP 0016 `Have(piece)` offers after releasing the `SuperSeeder` mutex.
pub async fn send_superseed_offers(offers: Vec<(mpsc::Sender<PeerMessage>, u32)>) {
    for (tx, piece) in offers {
        let _ = tx.send(PeerMessage::Have(piece)).await;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::net::Ipv4Addr;

    #[tokio::test]
    async fn test_bep0016_rare_piece_selection_and_redistribution_gating() {
        let mut ss = SuperSeeder::new(4, true);

        let peer_a: PeerKey = (IpAddr::V4(Ipv4Addr::new(10, 0, 0, 1)), 6881);
        let peer_b: PeerKey = (IpAddr::V4(Ipv4Addr::new(10, 0, 0, 2)), 6882);

        let (tx_a, mut rx_a) = mpsc::channel(16);
        let (tx_b, mut rx_b) = mpsc::channel(16);

        ss.register_peer(peer_a, tx_a);
        ss.register_peer(peer_b, tx_b);

        // Peer A connects with empty bitfield -> offered piece 0
        let offers = ss.on_peer_bitfield(peer_a, &[0u8]);
        send_superseed_offers(offers).await;
        assert_eq!(rx_a.try_recv().unwrap(), PeerMessage::Have(0));
        assert!(ss.is_piece_offered_to(peer_a, 0));
        assert!(!ss.is_piece_offered_to(peer_a, 1));

        // Peer B connects with empty bitfield -> offered piece 1 (distinct from piece 0!)
        let offers = ss.on_peer_bitfield(peer_b, &[0u8]);
        send_superseed_offers(offers).await;
        assert_eq!(rx_b.try_recv().unwrap(), PeerMessage::Have(1));
        assert!(ss.is_piece_offered_to(peer_b, 1));

        // Peer A reporting Have(0) itself must NOT unlock its next piece (must redistribute first!)
        let offers = ss.on_peer_have(peer_a, 0);
        assert!(offers.is_empty());
        assert!(rx_a.try_recv().is_err());

        // Peer B reports Have(0) -> proves Peer A redistributed piece 0 -> Peer A immediately gets piece 2!
        let offers = ss.on_peer_have(peer_b, 0);
        send_superseed_offers(offers).await;
        assert_eq!(rx_a.try_recv().unwrap(), PeerMessage::Have(2));
        assert!(ss.is_piece_offered_to(peer_a, 2));
        // Peer B is still waiting for someone to announce piece 1
        assert!(rx_b.try_recv().is_err());

        // Peer A reports Have(1) -> proves Peer B redistributed piece 1 -> Peer B immediately gets piece 3!
        let offers = ss.on_peer_have(peer_a, 1);
        send_superseed_offers(offers).await;
        assert_eq!(rx_b.try_recv().unwrap(), PeerMessage::Have(3));
        assert!(ss.is_piece_offered_to(peer_b, 3));
    }

    #[tokio::test]
    async fn test_bep0016_disconnect_releases_unconfirmed_offer() {
        let mut ss = SuperSeeder::new(2, true);
        let peer_a: PeerKey = (IpAddr::V4(Ipv4Addr::new(10, 0, 0, 1)), 6881);
        let peer_b: PeerKey = (IpAddr::V4(Ipv4Addr::new(10, 0, 0, 2)), 6882);

        let (tx_a, _rx_a) = mpsc::channel(8);
        let (tx_b, mut rx_b) = mpsc::channel(8);

        ss.register_peer(peer_a, tx_a);
        let offers_a = ss.on_peer_bitfield(peer_a, &[0u8]);
        assert_eq!(offers_a.len(), 1);
        assert_eq!(offers_a[0].1, 0);

        // Peer A disconnects before redistributing piece 0 -> piece 0 offer count drops back to 0
        ss.unregister_peer(peer_a);

        // Peer B connects and receives piece 0 immediately
        ss.register_peer(peer_b, tx_b);
        let offers_b = ss.on_peer_bitfield(peer_b, &[0u8]);
        send_superseed_offers(offers_b).await;
        assert_eq!(rx_b.try_recv().unwrap(), PeerMessage::Have(0));
    }
}
