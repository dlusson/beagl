use crate::types::{MATE_BOUND, Move, Score};

pub(crate) const FLAG_NONE: u8 = 0;
pub(crate) const FLAG_EXACT: u8 = 1;
pub(crate) const FLAG_LOWER: u8 = 2;
pub(crate) const FLAG_UPPER: u8 = 3;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
#[repr(C)]
pub(crate) struct TTEntry {
    pub key: u16,
    pub best_move: Move,
    pub score: i16,
    pub depth: u8,
    pub flag: u8,
}

const _: () = assert!(size_of::<TTEntry>() == 8, "TTEntry must be exactly 8 bytes");
const _: () = assert!(
    std::mem::offset_of!(TTEntry, best_move) == 2
        && std::mem::offset_of!(TTEntry, score) == 4
        && std::mem::offset_of!(TTEntry, depth) == 6
        && std::mem::offset_of!(TTEntry, flag) == 7,
    "TTEntry field layout must match the 8-byte wire layout"
);

pub(crate) fn score_to_tt(score: Score, ply: usize) -> i16 {
    if score.0 >= MATE_BOUND.0 {
        score.0 + ply as i16
    } else if score.0 <= -MATE_BOUND.0 {
        score.0 - ply as i16
    } else {
        score.0
    }
}

pub(crate) fn score_from_tt(score: i16, ply: usize) -> Score {
    if score >= MATE_BOUND.0 {
        Score(score - ply as i16)
    } else if score <= -MATE_BOUND.0 {
        Score(score + ply as i16)
    } else {
        Score(score)
    }
}

/// Fixed-size transposition table. Allocation and resizing are cold-path
/// operations; probe and store only access the preallocated entries.
pub struct TranspositionTable {
    entries: Vec<TTEntry>,
}

impl TranspositionTable {
    pub fn new(hash_mb: u32) -> Self {
        assert!((1..=4096).contains(&hash_mb), "Hash must be 1..=4096 MB");
        let requested_entries = (u64::from(hash_mb) * 1024 * 1024 / 8) as usize;
        let mut entries = requested_entries.next_power_of_two();
        if entries > requested_entries {
            entries /= 2;
        }
        Self {
            entries: vec![TTEntry::default(); entries],
        }
    }

    pub fn clear(&mut self) {
        self.entries.fill(TTEntry::default());
    }

    pub fn len(&self) -> usize {
        self.entries.len()
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    pub fn memory_bytes(&self) -> usize {
        self.entries.len() * size_of::<TTEntry>()
    }

    #[cfg(test)]
    pub(crate) fn snapshot(&self) -> Vec<TTEntry> {
        self.entries.clone()
    }

    fn index(&self, hash: u64) -> usize {
        (hash as usize) & (self.entries.len() - 1)
    }

    pub(crate) fn probe(&self, hash: u64) -> Option<TTEntry> {
        let entry = self.entries[self.index(hash)];
        (entry.flag != FLAG_NONE && entry.key == (hash >> 48) as u16).then_some(entry)
    }

    pub(crate) fn store(
        &mut self,
        hash: u64,
        best_move: Move,
        score: Score,
        depth: u8,
        ply: usize,
        flag: u8,
    ) {
        debug_assert!(flag != FLAG_NONE);
        let index = self.index(hash);
        let key = (hash >> 48) as u16;
        let previous = self.entries[index];
        if previous.flag != FLAG_NONE && previous.key == key && depth < previous.depth {
            return;
        }
        self.entries[index] = TTEntry {
            key,
            best_move,
            score: score_to_tt(score, ply),
            depth,
            flag,
        };
    }
}

impl Default for TranspositionTable {
    fn default() -> Self {
        Self::new(16)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::types::{MATE_SCORE, Square, flag};
    use std::mem::offset_of;

    fn test_move() -> Move {
        Move::new(Square::E2, Square::E4, flag::DOUBLE_PAWN)
    }

    #[test]
    fn entry_is_exactly_eight_bytes_with_the_specified_layout() {
        assert_eq!(size_of::<TTEntry>(), 8);
        assert_eq!(offset_of!(TTEntry, key), 0);
        assert_eq!(offset_of!(TTEntry, best_move), 2);
        assert_eq!(offset_of!(TTEntry, score), 4);
        assert_eq!(offset_of!(TTEntry, depth), 6);
        assert_eq!(offset_of!(TTEntry, flag), 7);
    }

    #[test]
    fn hash_size_is_a_power_of_two_within_the_requested_budget() {
        assert_eq!(TranspositionTable::new(1).len(), 131_072);
        assert_eq!(TranspositionTable::new(3).len(), 262_144);
        assert_eq!(TranspositionTable::new(4).len(), 524_288);
        let table = TranspositionTable::new(3);
        assert!(table.len().is_power_of_two());
        assert_eq!(table.memory_bytes(), 2 * 1024 * 1024);
    }

    #[test]
    fn probe_checks_the_upper_key_and_selected_index() {
        let mut table = TranspositionTable::new(1);
        let hash = 0xabcd_0000_0000_0005;
        table.store(hash, test_move(), Score(123), 4, 0, FLAG_EXACT);
        assert_eq!(table.probe(hash).unwrap().score, 123);
        assert!(table.probe(0xabce_0000_0000_0005).is_none());
        assert!(table.probe(0xabcd_0000_0000_0006).is_none());
    }

    #[test]
    fn mate_scores_are_normalized_to_the_table_and_back() {
        for ply in [0, 1, 7, 127] {
            for score in [
                Score(MATE_SCORE.0 - ply as i16),
                Score::mated_at(ply),
                Score(123),
                Score(-123),
            ] {
                assert_eq!(score_from_tt(score_to_tt(score, ply), ply), score);
            }
        }
        let mut table = TranspositionTable::new(1);
        table.store(1, test_move(), Score(MATE_SCORE.0 - 7), 4, 7, FLAG_EXACT);
        table.store(2, test_move(), Score::mated_at(7), 4, 7, FLAG_EXACT);
        let positive = table.probe(1).unwrap();
        let negative = table.probe(2).unwrap();
        assert_eq!(positive.score, MATE_SCORE.0);
        assert_eq!(negative.score, -MATE_SCORE.0);
        assert_eq!(score_from_tt(positive.score, 0), Score(MATE_SCORE.0));
        assert_eq!(score_from_tt(positive.score, 7), Score(MATE_SCORE.0 - 7));
        assert_eq!(score_from_tt(negative.score, 0), Score(-MATE_SCORE.0));
        assert_eq!(score_from_tt(negative.score, 7), Score::mated_at(7));
    }

    #[test]
    fn replacement_keeps_deeper_entries_for_the_same_key() {
        let mut table = TranspositionTable::new(1);
        let hash = 0x1234_0000_0000_0009;
        table.store(hash, test_move(), Score(100), 6, 0, FLAG_EXACT);
        table.store(hash, Move::NULL, Score(200), 5, 0, FLAG_EXACT);
        let entry = table.probe(hash).unwrap();
        assert_eq!(entry.depth, 6);
        assert_eq!(entry.score, 100);
        assert_eq!(entry.best_move, test_move());
        table.store(hash, Move::NULL, Score(300), 7, 0, FLAG_LOWER);
        let entry = table.probe(hash).unwrap();
        assert_eq!(entry.depth, 7);
        assert_eq!(entry.score, 300);
        assert_eq!(entry.flag, FLAG_LOWER);
    }

    #[test]
    fn clear_preserves_allocation_and_removes_all_entries() {
        let mut table = TranspositionTable::new(1);
        let len = table.len();
        table.store(1, test_move(), Score(100), 6, 0, FLAG_EXACT);
        table.clear();
        assert_eq!(table.len(), len);
        assert!(table.probe(1).is_none());
    }
}
