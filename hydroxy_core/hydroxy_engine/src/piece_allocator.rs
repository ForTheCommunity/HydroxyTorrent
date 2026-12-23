use std::collections::HashSet;
use std::net::IpAddr;

pub struct PieceAllocator {
    // one vec index = piece index
    pub pieces: Vec<PieceStatus>,
    // rarest first strategy for healthy swarm.
    pub piece_availability: Vec<u32>,
    // per-piece priority derived from file priorities (0 = Skip, 1 = Normal, 2 = High, 3 = Maximum)
    pub piece_priority: Vec<u8>,
    pub sequential: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PieceStatus {
    Missing,
    Complete,
    Downloading { peer_ip: IpAddr },
}

impl PieceAllocator {
    #[allow(dead_code)]
    pub fn new(total_pieces: usize) -> Self {
        Self {
            pieces: vec![PieceStatus::Missing; total_pieces],
            piece_availability: vec![0u32; total_pieces],
            piece_priority: vec![1u8; total_pieces],
            sequential: false,
        }
    }

    /// Computes per-piece priorities (`0..=3`) from file `(offset, size)` spans and per-file priorities.
    /// Boundary pieces shared between files take the maximum priority of all overlapping files so
    /// SHA-1 piece verification still succeeds when an adjacent file is skipped.
    pub fn compute_piece_priorities(
        file_spans: &[(u64, u64)],
        file_priorities: &[u8],
        piece_length: u64,
        total_pieces: usize,
    ) -> Vec<u8> {
        if total_pieces == 0 || piece_length == 0 {
            return vec![];
        }
        if file_spans.is_empty() {
            return vec![1u8; total_pieces];
        }
        let mut priorities = vec![0u8; total_pieces];
        for (idx, &(offset, size)) in file_spans.iter().enumerate() {
            let prio = file_priorities.get(idx).copied().unwrap_or(1).min(3);
            if prio == 0 || size == 0 {
                continue;
            }
            let first_piece = (offset / piece_length) as usize;
            let last_piece = ((offset.saturating_add(size) - 1) / piece_length) as usize;
            let end = last_piece.min(total_pieces - 1);
            if first_piece <= end {
                for p in &mut priorities[first_piece..=end] {
                    if prio > *p {
                        *p = prio;
                    }
                }
            }
        }
        priorities
    }

    pub fn set_piece_priorities(&mut self, mut priorities: Vec<u8>) {
        priorities.resize(self.pieces.len(), 1);
        for (i, &prio) in priorities.iter().enumerate() {
            if prio == 0 && matches!(self.pieces[i], PieceStatus::Downloading { .. }) {
                self.pieces[i] = PieceStatus::Missing;
            }
        }
        self.piece_priority = priorities;
    }

    #[inline]
    pub fn priority_of(&self, piece_index: usize) -> u8 {
        self.piece_priority.get(piece_index).copied().unwrap_or(1)
    }

    pub fn register_bitfield(&mut self, bitfield: &[u8], total_pieces: usize) {
        for piece_index in 0..total_pieces.min(self.piece_availability.len()) {
            if Self::check_piece(bitfield, piece_index) {
                self.piece_availability[piece_index] =
                    self.piece_availability[piece_index].saturating_add(1);
            }
        }
    }

    // picking the rarest piece that a peer has (or lowest index if sequential)
    // & marking it as downloading
    #[allow(dead_code)]
    pub fn allocate_piece(
        &mut self,
        peer_bitfield: &[u8],
        peer_ip: &IpAddr,
        total_pieces: usize,
    ) -> Option<usize> {
        let empty = HashSet::new();
        self.allocate_piece_excluding(peer_bitfield, peer_ip, total_pieces, &empty)
    }

    // picking the rarest piece that a peer has (excluding specific piece indices if provided)
    // & marking it as downloading
    pub fn allocate_piece_excluding(
        &mut self,
        peer_bitfield: &[u8],
        peer_ip: &IpAddr,
        total_pieces: usize,
        exclude_pieces: &HashSet<usize>,
    ) -> Option<usize> {
        let limit = total_pieces.min(self.pieces.len());
        if self.sequential {
            // Highest priority first, then lowest piece index.
            let mut best: Option<(usize, u8)> = None;
            for i in 0..limit {
                if exclude_pieces.contains(&i) {
                    continue;
                }
                let prio = self.priority_of(i);
                if prio == 0 {
                    continue;
                }
                if matches!(self.pieces[i], PieceStatus::Missing)
                    && Self::check_piece(peer_bitfield, i)
                {
                    if best.is_none() || prio > best.unwrap().1 {
                        best = Some((i, prio));
                        if prio == 3 {
                            break;
                        }
                    }
                }
            }
            if let Some((idx, _)) = best {
                self.pieces[idx] = PieceStatus::Downloading { peer_ip: *peer_ip };
                return Some(idx);
            }
            return None;
        }

        // Highest priority first, then rarest availability.
        let mut best: Option<(usize, u8, u32)> = None;

        for i in 0..limit {
            if exclude_pieces.contains(&i) {
                continue;
            }
            let prio = self.priority_of(i);
            if prio == 0 {
                continue;
            }
            if matches!(self.pieces[i], PieceStatus::Missing) && Self::check_piece(peer_bitfield, i)
            {
                let availability = self.piece_availability[i];
                let is_better = match best {
                    None => true,
                    Some((_, best_prio, best_avail)) => {
                        prio > best_prio || (prio == best_prio && availability < best_avail)
                    }
                };
                if is_better {
                    best = Some((i, prio, availability));
                }
            }
        }

        if let Some((idx, _, _)) = best {
            self.pieces[idx] = PieceStatus::Downloading { peer_ip: *peer_ip };
            Some(idx)
        } else {
            None
        }
    }

    /// Attempt to allocate a specific missing piece (e.g. from BEP 0006 `SuggestPiece`).
    pub fn try_allocate_specific(
        &mut self,
        piece_index: usize,
        peer_bitfield: &[u8],
        peer_ip: &IpAddr,
        total_pieces: usize,
    ) -> bool {
        let limit = total_pieces.min(self.pieces.len());
        if piece_index < limit
            && self.priority_of(piece_index) > 0
            && matches!(self.pieces[piece_index], PieceStatus::Missing)
            && Self::check_piece(peer_bitfield, piece_index)
        {
            self.pieces[piece_index] = PieceStatus::Downloading { peer_ip: *peer_ip };
            true
        } else {
            false
        }
    }

    /// Allocate a missing piece strictly from a peer's BEP 0006 `AllowedFast` set
    /// so downloading can proceed while choked.
    pub fn allocate_from_allowed(
        &mut self,
        peer_bitfield: &[u8],
        peer_ip: &IpAddr,
        total_pieces: usize,
        allowed_pieces: &HashSet<u32>,
        exclude_pieces: &HashSet<usize>,
    ) -> Option<usize> {
        let limit = total_pieces.min(self.pieces.len());
        if self.sequential {
            let mut sorted: Vec<usize> = allowed_pieces
                .iter()
                .map(|&p| p as usize)
                .filter(|&i| i < limit)
                .collect();
            sorted.sort_unstable();
            let mut best: Option<(usize, u8)> = None;
            for i in sorted {
                if exclude_pieces.contains(&i) {
                    continue;
                }
                let prio = self.priority_of(i);
                if prio == 0 {
                    continue;
                }
                if matches!(self.pieces[i], PieceStatus::Missing)
                    && Self::check_piece(peer_bitfield, i)
                {
                    if best.is_none() || prio > best.unwrap().1 {
                        best = Some((i, prio));
                        if prio == 3 {
                            break;
                        }
                    }
                }
            }
            if let Some((idx, _)) = best {
                self.pieces[idx] = PieceStatus::Downloading { peer_ip: *peer_ip };
                return Some(idx);
            }
            return None;
        }

        let mut best: Option<(usize, u8, u32)> = None;
        for &raw_idx in allowed_pieces {
            let i = raw_idx as usize;
            if i >= limit || exclude_pieces.contains(&i) {
                continue;
            }
            let prio = self.priority_of(i);
            if prio == 0 {
                continue;
            }
            if matches!(self.pieces[i], PieceStatus::Missing) && Self::check_piece(peer_bitfield, i)
            {
                let availability = self.piece_availability[i];
                let is_better = match best {
                    None => true,
                    Some((_, best_prio, best_avail)) => {
                        prio > best_prio || (prio == best_prio && availability < best_avail)
                    }
                };
                if is_better {
                    best = Some((i, prio, availability));
                }
            }
        }

        if let Some((idx, _, _)) = best {
            self.pieces[idx] = PieceStatus::Downloading { peer_ip: *peer_ip };
            Some(idx)
        } else {
            None
        }
    }

    /// Builds a properly bit-masked complete bitfield for `total_pieces` (BEP 0006 `HaveAll`),
    /// leaving spare trailing bits in the final byte set to `0`.
    pub fn build_full_bitfield(total_pieces: usize) -> Vec<u8> {
        let num_bytes = (total_pieces + 7) / 8;
        let mut bitfield = vec![0u8; num_bytes];
        for i in 0..total_pieces {
            bitfield[i / 8] |= 1 << (7 - (i % 8));
        }
        bitfield
    }

    // release piece when downloading is interrupted.
    // marking piece to Missing...
    pub fn release_piece(&mut self, piece_index: usize) {
        if piece_index < self.pieces.len()
            && matches!(self.pieces[piece_index], PieceStatus::Downloading { .. })
        {
            self.pieces[piece_index] = PieceStatus::Missing;
        }
    }

    // Reset all in-progress (Downloading) pieces back to Missing (e.g. when pausing or shutting down workers).
    pub fn reset_in_progress(&mut self) {
        for piece in &mut self.pieces {
            if matches!(piece, PieceStatus::Downloading { .. }) {
                *piece = PieceStatus::Missing;
            }
        }
    }

    pub fn has_incomplete_pieces(&self) -> bool {
        self.pieces
            .iter()
            .enumerate()
            .any(|(i, p)| self.priority_of(i) > 0 && !matches!(p, PieceStatus::Complete))
    }

    pub fn peer_has_incomplete_piece(&self, peer_bitfield: &[u8], total_pieces: usize) -> bool {
        let limit = total_pieces.min(self.pieces.len());
        (0..limit).any(|i| {
            self.priority_of(i) > 0
                && !matches!(self.pieces[i], PieceStatus::Complete)
                && Self::check_piece(peer_bitfield, i)
        })
    }

    // mark PieceStatus::Complete when a piece is downloaded
    // verified againts SHA-1 Hash and written to disk..
    pub fn mark_complete(&mut self, piece_index: usize) {
        if piece_index < self.pieces.len() {
            self.pieces[piece_index] = PieceStatus::Complete
        }
    }

    // Called when a peer sends Have(index). Increments availability for that piece.
    pub fn register_have(&mut self, piece_index: usize) {
        if piece_index < self.piece_availability.len() {
            self.piece_availability[piece_index] =
                self.piece_availability[piece_index].saturating_add(1);
        }
    }

    pub fn all_complete(&self) -> bool {
        self.pieces
            .iter()
            .enumerate()
            .all(|(i, p_s)| self.priority_of(i) == 0 || matches!(p_s, PieceStatus::Complete))
    }

    /// Returns `true` if every piece in the inclusive range `[first..=last]` is `Complete`.
    pub fn is_piece_range_complete(&self, first: usize, last: usize) -> bool {
        if first > last || last >= self.pieces.len() {
            return false;
        }
        (first..=last).all(|i| matches!(self.pieces[i], PieceStatus::Complete))
    }

    pub fn wanted_pieces_count(&self) -> usize {
        (0..self.pieces.len())
            .filter(|&i| self.priority_of(i) > 0)
            .count()
    }

    pub fn completed_wanted_pieces_count(&self) -> usize {
        self.pieces
            .iter()
            .enumerate()
            .filter(|&(i, p_s)| self.priority_of(i) > 0 && matches!(p_s, PieceStatus::Complete))
            .count()
    }

    pub fn to_bitfield(&self, total_pieces: usize) -> Vec<u8> {
        let num_bytes = (total_pieces + 7) / 8;
        let mut bitfield = vec![0u8; num_bytes];

        for i in 0..total_pieces {
            if matches!(self.pieces.get(i), Some(PieceStatus::Complete)) {
                let byte_idx = i / 8;
                let bit_idx = 7 - (i % 8);
                bitfield[byte_idx] |= 1 << bit_idx;
            }
        }

        bitfield
    }

    pub fn completed_pieces_count(&self) -> usize {
        self.pieces
            .iter()
            .filter(|p_s| matches!(p_s, PieceStatus::Complete))
            .count()
    }

    pub fn downloaded_bytes(&self, piece_length: u32, total_torrent_size: u64) -> u64 {
        let total_pieces = self.pieces.len();
        if total_pieces == 0 {
            return 0;
        }

        let mut downloaded: u64 = 0;
        for i in 0..total_pieces {
            if matches!(self.pieces[i], PieceStatus::Complete) {
                if i == total_pieces - 1 {
                    let last_piece_len = total_torrent_size % piece_length as u64;
                    if last_piece_len == 0 {
                        downloaded += piece_length as u64;
                    } else {
                        downloaded += last_piece_len;
                    }
                } else {
                    downloaded += piece_length as u64;
                }
            }
        }
        downloaded
    }

    pub fn remaining_bytes(&self, piece_length: u32, total_torrent_size: u64) -> u64 {
        let downloaded = self.downloaded_bytes(piece_length, total_torrent_size);
        total_torrent_size.saturating_sub(downloaded)
    }

    // checks a peer has a specific piece or not.
    pub fn check_piece(bitfield: &[u8], piece_index: usize) -> bool {
        let byte_index = piece_index / 8;
        let bit_offset = piece_index % 8;

        if byte_index >= bitfield.len() {
            return false;
        }

        // BitTorrent uses big-endian bit order
        // (most significant bit is index 0)
        // shifting bits & checking bitfield
        (bitfield[byte_index] & (1 << (7 - bit_offset))) != 0
    }

    pub fn from_hotstate_bitfield(bitfield: &[u8], total_pieces: usize) -> Self {
        let pieces = (0..total_pieces)
            .map(|i| {
                if Self::check_piece(bitfield, i) {
                    PieceStatus::Complete
                } else {
                    PieceStatus::Missing
                }
            })
            .collect();

        Self {
            pieces,
            piece_availability: vec![0u32; total_pieces],
            piece_priority: vec![1u8; total_pieces],
            sequential: false,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::net::Ipv4Addr;

    #[test]
    fn test_sequential_vs_rarest_allocation() {
        let total = 4;
        let mut alloc = PieceAllocator::new(total);
        // Piece 0 has availability 10
        // Piece 1 has availability 2
        // Piece 2 has availability 5
        // Piece 3 has availability 1
        alloc.piece_availability = vec![10, 2, 5, 1];

        let peer_bitfield = vec![0b11110000]; // peer has all 4 pieces
        let ip = IpAddr::V4(Ipv4Addr::new(1, 2, 3, 4));

        // Rarest-first: should pick piece 3 (availability 1)
        alloc.sequential = false;
        let chosen_rarest = alloc.allocate_piece(&peer_bitfield, &ip, total);
        assert_eq!(chosen_rarest, Some(3));
        alloc.release_piece(3);

        // Sequential: should pick piece 0 (lowest index first)
        alloc.sequential = true;
        let chosen_seq = alloc.allocate_piece(&peer_bitfield, &ip, total);
        assert_eq!(chosen_seq, Some(0));

        // Mark piece 0 complete, next should be piece 1
        alloc.mark_complete(0);
        let chosen_seq_next = alloc.allocate_piece(&peer_bitfield, &ip, total);
        assert_eq!(chosen_seq_next, Some(1));
    }

    #[test]
    fn test_downloaded_bytes_with_fractional_last_piece() {
        // 3 pieces, piece_length = 1MB (1,048,576), total_size = 2.5MB (2,621,440)
        let total_pieces = 3;
        let piece_length = 1_048_576u32;
        let total_size = 2_621_440u64; // Last piece is 524,288 bytes

        let mut alloc = PieceAllocator::new(total_pieces);
        assert_eq!(alloc.downloaded_bytes(piece_length, total_size), 0);
        assert_eq!(alloc.remaining_bytes(piece_length, total_size), total_size);

        // Complete piece 0
        alloc.mark_complete(0);
        assert_eq!(alloc.downloaded_bytes(piece_length, total_size), 1_048_576);

        // Complete piece 1
        alloc.mark_complete(1);
        assert_eq!(alloc.downloaded_bytes(piece_length, total_size), 2_097_152);

        // Complete piece 2 (last piece) -> should equal exactly total_size, NOT 3 * piece_length
        alloc.mark_complete(2);
        assert!(alloc.all_complete());
        assert_eq!(alloc.downloaded_bytes(piece_length, total_size), total_size);
        assert_eq!(alloc.remaining_bytes(piece_length, total_size), 0);
    }

    #[test]
    fn test_reset_in_progress_and_allocate_excluding() {
        let total = 2;
        let mut alloc = PieceAllocator::new(total);
        alloc.piece_availability = vec![5, 5];
        let peer_bitfield = vec![0b11000000];
        let ip = IpAddr::V4(Ipv4Addr::new(10, 0, 0, 1));

        // Complete piece 0, allocate piece 1 (last piece)
        alloc.mark_complete(0);
        let p = alloc.allocate_piece(&peer_bitfield, &ip, total);
        assert_eq!(p, Some(1));
        assert!(alloc.has_incomplete_pieces());
        assert!(alloc.peer_has_incomplete_piece(&peer_bitfield, total));

        // While piece 1 is Downloading, another allocation attempt returns None
        assert_eq!(alloc.allocate_piece(&peer_bitfield, &ip, total), None);

        // Simulate Pause/Shutdown resetting Downloading pieces back to Missing
        alloc.reset_in_progress();
        assert_eq!(alloc.pieces[1], PieceStatus::Missing);

        // Excluding piece 1 returns None when piece 1 is the only missing piece
        let mut excluded = HashSet::new();
        excluded.insert(1);
        assert_eq!(
            alloc.allocate_piece_excluding(&peer_bitfield, &ip, total, &excluded),
            None
        );
        // Another peer not excluding piece 1 can now allocate it
        let empty = HashSet::new();
        assert_eq!(
            alloc.allocate_piece_excluding(&peer_bitfield, &ip, total, &empty),
            Some(1)
        );
    }

    #[test]
    fn test_allocate_excluding_multiple_pieces() {
        let total = 5;
        let mut alloc = PieceAllocator::new(total);
        alloc.sequential = true;
        let peer_bitfield = vec![0b11111000];
        let ip = IpAddr::V4(Ipv4Addr::new(10, 0, 0, 1));

        // When pieces 0 and 1 are excluded, allocation should pick piece 2
        let mut excluded = HashSet::new();
        excluded.insert(0);
        excluded.insert(1);
        assert_eq!(
            alloc.allocate_piece_excluding(&peer_bitfield, &ip, total, &excluded),
            Some(2)
        );
        alloc.release_piece(2);

        // When all pieces 0, 1, 2, 3, 4 are excluded, returns None
        for i in 0..5 {
            excluded.insert(i);
        }
        assert_eq!(
            alloc.allocate_piece_excluding(&peer_bitfield, &ip, total, &excluded),
            None
        );
    }

    #[test]
    fn test_bep0006_build_full_bitfield_and_allowed_fast_allocation() {
        // 10 pieces -> 2 bytes: first byte 0b1111_1111, second byte 0b1100_0000 (spare bits 0)
        let bf = PieceAllocator::build_full_bitfield(10);
        assert_eq!(bf, vec![0b1111_1111, 0b1100_0000]);
        for i in 0..10 {
            assert!(PieceAllocator::check_piece(&bf, i));
        }
        assert!(!PieceAllocator::check_piece(&bf, 10));

        let mut alloc = PieceAllocator::new(6);
        alloc.piece_availability = vec![10, 8, 2, 5, 1, 9];
        let full_6 = PieceAllocator::build_full_bitfield(6);
        let ip = IpAddr::V4(Ipv4Addr::new(10, 0, 0, 2));

        // SuggestPiece specific allocation
        assert!(alloc.try_allocate_specific(3, &full_6, &ip, 6));
        assert!(!alloc.try_allocate_specific(3, &full_6, &ip, 6)); // already downloading
        alloc.release_piece(3);

        // AllowedFast allocation picks rarest piece inside allowed_pieces (pieces 1 and 2 -> piece 2 has availability 2)
        let allowed: HashSet<u32> = [1, 2].into_iter().collect();
        let excluded = HashSet::new();
        assert_eq!(
            alloc.allocate_from_allowed(&full_6, &ip, 6, &allowed, &excluded),
            Some(2)
        );
    }

    #[test]
    fn test_piece_priority_skip_boundary_and_completion() {
        // 3 files across 4 pieces of 100 bytes each:
        // File 0: [0..150)   -> pieces 0, 1 (priority 0 = Skip)
        // File 1: [150..250) -> pieces 1, 2 (priority 3 = Max)
        // File 2: [250..400) -> pieces 2, 3 (priority 1 = Normal)
        let spans = vec![(0u64, 150u64), (150, 100), (250, 150)];
        let file_prios = vec![0u8, 3, 1];
        let piece_prios = PieceAllocator::compute_piece_priorities(&spans, &file_prios, 100, 4);
        // Piece 0 only in skipped file -> 0
        // Piece 1 boundary between Skip(0) and Max(3) -> 3
        // Piece 2 boundary between Max(3) and Normal(1) -> 3
        // Piece 3 only in Normal(1) -> 1
        assert_eq!(piece_prios, vec![0, 3, 3, 1]);

        let mut alloc = PieceAllocator::new(4);
        alloc.piece_availability = vec![1, 10, 5, 1];
        alloc.set_piece_priorities(piece_prios);

        let full_4 = PieceAllocator::build_full_bitfield(4);
        let ip = IpAddr::V4(Ipv4Addr::new(127, 0, 0, 1));

        // Rarest-first among highest priority (3): piece 2 (avail 5) before piece 1 (avail 10),
        // even though piece 3 has avail 1 (priority 1) and piece 0 has avail 1 (priority 0).
        assert_eq!(alloc.allocate_piece(&full_4, &ip, 4), Some(2));
        alloc.mark_complete(2);
        assert_eq!(alloc.allocate_piece(&full_4, &ip, 4), Some(1));
        alloc.mark_complete(1);
        assert_eq!(alloc.allocate_piece(&full_4, &ip, 4), Some(3));
        alloc.mark_complete(3);

        // Piece 0 is skipped -> nothing left to allocate and torrent is complete!
        assert_eq!(alloc.allocate_piece(&full_4, &ip, 4), None);
        assert!(!alloc.has_incomplete_pieces());
        assert!(alloc.all_complete());
        assert_eq!(alloc.wanted_pieces_count(), 3);
        assert_eq!(alloc.completed_wanted_pieces_count(), 3);
    }
}
