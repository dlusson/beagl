use crate::board::Board;
use crate::types::PieceKind;

use super::alphabeta::MAX_PLY;

/// Game and search-path hashes used for draw detection. The search path is a
/// fixed stack; no history storage is allocated in the hot path.
pub(super) struct DrawTracker<'a> {
    game_history: &'a [u64],
    hashes: [u64; MAX_PLY + 1],
    start: usize,
    len: usize,
}

impl<'a> DrawTracker<'a> {
    pub(super) const fn new() -> Self {
        Self {
            game_history: &[],
            hashes: [0; MAX_PLY + 1],
            start: 0,
            len: 0,
        }
    }

    pub(super) fn set_history(&mut self, history: &'a [u64], root_hash: u64) {
        if let Some(last) = history.last() {
            assert_eq!(*last, root_hash, "game history must end at the root");
        }
        self.game_history = history;
        self.hashes[0] = root_hash;
        self.start = 0;
        self.len = 1;
    }

    pub(super) fn ensure_root(&mut self, board: &Board, ply: usize) {
        assert!(ply <= MAX_PLY, "root ply exceeds the hash stack");
        let direct_root_changed = self.game_history.is_empty()
            && (self.start != ply || self.len != ply + 1 || self.hashes[ply] != board.hash);
        if self.len == 0 || direct_root_changed {
            // A history-less Searcher may be reused for another direct root.
            // Do not retain the previous root's stack in that case. Normal UCI
            // searches use set_history and retain their game-history mode.
            self.hashes[ply] = board.hash;
            self.start = ply;
            self.len = ply + 1;
        }
    }

    pub(super) fn push_child(&mut self, hash: u64, child_ply: usize) {
        assert!(child_ply <= MAX_PLY, "child ply exceeds the hash stack");
        assert_eq!(self.len, child_ply, "search hash stack is not contiguous");
        self.hashes[child_ply] = hash;
        self.len = child_ply + 1;
    }

    pub(super) fn pop_child(&mut self, child_ply: usize) {
        self.len = child_ply;
    }

    #[cfg(test)]
    pub(super) fn debug_len(&self) -> usize {
        self.len
    }

    /// TT identity is deliberately separate from repetition-pure Board.hash.
    /// It includes the clock and only the reversible window that can affect
    /// current or descendant draw decisions; older history remains shareable.
    ///
    /// A previous position at distance d remains relevant after k reversible
    /// plies exactly when d + k <= halfmove + k, i.e. when d <= halfmove.
    /// Thus positions outside this window cannot affect any descendant either.
    /// `search_window` records the root boundary within that window: search-path
    /// occurrences are twofold draws, whereas game-history occurrences need a
    /// third occurrence. Exact `ply` is also required because the emergency
    /// MAX_PLY horizon makes the searched tree ply-dependent even at clock zero.
    /// Absolute game indices and irrelevant older prefixes are intentionally
    /// excluded so equivalent recent histories can share entries.
    pub(super) fn tt_hash(&self, board: &Board, ply: usize) -> u64 {
        debug_assert_eq!(self.len, ply + 1);
        debug_assert_eq!(self.hashes[ply], board.hash);
        let halfmove = usize::from(board.halfmove_clock);
        let search_window = ply.min(halfmove);
        let has_game_history = !self.game_history.is_empty();
        // Fold each field in a fixed order. In particular, do not initialize
        // with board.hash and then fold the current hash again: XOR would cancel
        // the very position identity this key is required to preserve.
        let mut identity = mix(0x51ed_270b_9dc4_a937 ^ halfmove as u64);
        identity = mix(identity ^ 0x2c1b_3c6d_52f4_a897 ^ search_window as u64);
        identity = mix(identity ^ 0xa24b_aed4_963e_e407 ^ ply as u64);
        identity = mix(identity ^ 0x9e37_79b9_7f4a_7c15 ^ self.start as u64);
        identity = mix(identity ^ 0xd6e8_feb8_6659_fd93 ^ u64::from(has_game_history));
        let root = self.game_history.len().saturating_sub(1);
        let current = root + ply;
        let lower = current.saturating_sub(halfmove);
        for index in lower..current {
            let (hash, location) = if has_game_history && index < root {
                (self.game_history[index], 0_usize)
            } else {
                let search_index = if has_game_history {
                    index - root
                } else {
                    index
                };
                if search_index < self.start || search_index >= self.len {
                    continue;
                }
                (self.hashes[search_index], 1_usize)
            };
            let distance = current - index;
            debug_assert!(distance <= 255, "distance exceeds the halfmove clock");
            identity = mix(identity ^ hash ^ DISTANCE_LOCATION_MIXES[distance][location]);
        }
        // The current position is always a search-path entry at distance zero.
        // Fold it exactly once, after all older window entries.
        identity = mix(identity ^ board.hash ^ DISTANCE_LOCATION_MIXES[0][1]);
        identity
    }

    /// The caller must resolve checkmate/stalemate first so mate has priority
    /// over the 50-move rule and repetition claims.
    pub(super) fn is_draw(&self, board: &Board, ply: usize) -> bool {
        debug_assert_eq!(self.len, ply + 1);
        debug_assert_eq!(self.hashes[ply], board.hash);
        board.halfmove_clock >= 100
            || insufficient_material(board)
            || self.is_repetition(board, ply)
    }

    fn is_repetition(&self, board: &Board, ply: usize) -> bool {
        let halfmove = usize::from(board.halfmove_clock);
        if halfmove < 2 {
            return false;
        }
        let hash = board.hash;

        // A single earlier occurrence in the current search path is a twofold
        // repetition and is scored as a draw below the root.
        if ply > 0 {
            let mut index = ply;
            let mut distance = 0;
            while index >= 2 && distance + 2 <= halfmove {
                index -= 2;
                distance += 2;
                if index < self.start {
                    break;
                }
                if self.hashes[index] == hash {
                    return true;
                }
            }
        }

        // Scan only game positions before the root; the root and later search
        // positions were covered above. Two earlier game occurrences plus the
        // current position make a threefold repetition.
        let Some(root) = self.game_history.len().checked_sub(1) else {
            return false;
        };
        if root == 0 {
            return false;
        }
        let current = root + ply;
        let lower = current.saturating_sub(halfmove);
        let parity = (ply + 1) & 1;
        if root - 1 < parity {
            return false;
        }
        let mut index = root - 1 - parity;
        let mut occurrences = 0;
        loop {
            if index < lower {
                break;
            }
            if self.game_history[index] == hash {
                occurrences += 1;
                if occurrences == 2 {
                    return true;
                }
            }
            if index < 2 {
                break;
            }
            index -= 2;
        }
        false
    }
}

#[inline(always)]
const fn mix(mut value: u64) -> u64 {
    value = (value ^ (value >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
    value = (value ^ (value >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
    value ^ (value >> 31)
}

/// `mix(distance) ^ mix(location)` for every distance representable by the
/// u8 halfmove clock and both Game/Search locations. This is bit-identical to
/// evaluating those two mixes at runtime, but removes them from the hot loop.
const DISTANCE_LOCATION_MIXES: [[u64; 2]; 256] = {
    let mut table = [[0_u64; 2]; 256];
    let mut distance = 0_usize;
    while distance < 256 {
        let distance_mix = mix(distance as u64);
        table[distance][0] = distance_mix ^ mix(0_u64);
        table[distance][1] = distance_mix ^ mix(1_u64);
        distance += 1;
    }
    table
};

fn insufficient_material(board: &Board) -> bool {
    for kind in [PieceKind::Pawn, PieceKind::Rook, PieceKind::Queen] {
        if !board.pieces[kind.index()].is_empty() {
            return false;
        }
    }
    let white_minor = (board
        .piece_bb(crate::types::Color::White, PieceKind::Knight)
        .count()
        + board
            .piece_bb(crate::types::Color::White, PieceKind::Bishop)
            .count()) as usize;
    let black_minor = (board
        .piece_bb(crate::types::Color::Black, PieceKind::Knight)
        .count()
        + board
            .piece_bb(crate::types::Color::Black, PieceKind::Bishop)
            .count()) as usize;
    matches!((white_minor, black_minor), (0, 0) | (1, 0) | (0, 1))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::board::movegen::{GenMode, legal_moves};

    fn play(board: &Board, uci: &str) -> Board {
        let mv = legal_moves(board, GenMode::All)
            .iter()
            .copied()
            .find(|mv| mv.to_string() == uci)
            .unwrap();
        board.make_move(mv)
    }

    fn play_history(moves: &[&str]) -> (Board, Vec<u64>) {
        let mut board = Board::startpos();
        let mut history = vec![board.hash];
        for uci in moves {
            board = play(&board, uci);
            history.push(board.hash);
        }
        (board, history)
    }

    fn naive_repetition(history: &[u64], search: &[u64], board: &Board, ply: usize) -> bool {
        let halfmove = usize::from(board.halfmove_clock);
        let hash = board.hash;
        if ply > 0 {
            let mut distance = 2;
            while distance <= ply && distance <= halfmove {
                if search[ply - distance] == hash {
                    return true;
                }
                distance += 2;
            }
        }
        let Some(root) = history.len().checked_sub(1) else {
            return false;
        };
        let current = root + ply;
        (0..root)
            .filter(|index| {
                let distance = current - index;
                distance >= 2
                    && distance <= halfmove
                    && distance.is_multiple_of(2)
                    && history[*index] == hash
            })
            .count()
            >= 2
    }

    #[test]
    fn distance_location_table_is_bit_identical_to_direct_mixes() {
        for (distance, row) in DISTANCE_LOCATION_MIXES.iter().enumerate() {
            for (location, actual) in row.iter().enumerate() {
                assert_eq!(*actual, mix(distance as u64) ^ mix(location as u64));
            }
        }
    }

    #[test]
    fn insufficient_material_matches_the_specified_cases() {
        for (fen, expected) in [
            ("4k3/8/8/8/8/8/8/4K3 w - - 0 1", true),
            ("4k3/8/8/8/8/8/8/1N2K3 w - - 0 1", true),
            ("4k3/8/8/8/8/8/8/2B1K3 w - - 0 1", true),
            ("4k3/8/8/8/8/8/8/R3K3 w - - 0 1", false),
            ("1n2k3/8/8/8/8/8/8/1N2K3 w - - 0 1", false),
        ] {
            let board = Board::from_fen(fen).unwrap();
            let history = [board.hash];
            let mut tracker = DrawTracker::new();
            tracker.set_history(&history, board.hash);
            assert_eq!(tracker.is_draw(&board, 0), expected, "{fen}");
        }
    }

    #[test]
    fn fifty_move_clock_is_honored() {
        let board =
            Board::from_fen("rnbqkbnr/pppppppp/8/8/8/8/PPPPPPPP/RNBQKBNR w KQkq - 100 80").unwrap();
        let history = [board.hash];
        let mut tracker = DrawTracker::new();
        tracker.set_history(&history, board.hash);
        assert!(tracker.is_draw(&board, 0));
    }

    #[test]
    fn one_search_path_occurrence_is_a_twofold_draw() {
        let board = Board::startpos();
        let history = [board.hash];
        let mut tracker = DrawTracker::new();
        tracker.set_history(&history, board.hash);
        let mut current = board;
        for (index, uci) in ["g1f3", "g8f6", "f3g1", "f6g8"].iter().enumerate() {
            current = play(&current, uci);
            tracker.push_child(current.hash, index + 1);
            if index == 1 {
                assert!(!tracker.is_draw(&current, index + 1));
            }
        }
        assert_eq!(current.hash, board.hash);
        assert!(tracker.is_draw(&current, 4));
    }

    #[test]
    fn game_threefold_needs_two_earlier_occurrences() {
        let board = Board::startpos();
        let mut history = vec![board.hash];
        let mut current = board;
        for uci in [
            "g1f3", "g8f6", "f3g1", "f6g8", "g1f3", "g8f6", "f3g1", "f6g8",
        ] {
            current = play(&current, uci);
            history.push(current.hash);
        }
        assert_eq!(current.hash, board.hash);
        let mut tracker = DrawTracker::new();
        tracker.set_history(&history[..5], current.hash);
        assert!(!tracker.is_draw(&current, 0));
        tracker.set_history(&history, current.hash);
        assert!(tracker.is_draw(&current, 0));
    }

    #[test]
    fn tt_identity_preserves_the_current_board_at_clock_zero() {
        let start = Board::startpos();
        let first = play(&start, "e2e4");
        let second = play(&start, "d2d4");
        assert_eq!(first.halfmove_clock, 0);
        assert_eq!(second.halfmove_clock, 0);
        assert_ne!(first.hash, second.hash);
        let history = [start.hash];
        let mut first_tracker = DrawTracker::new();
        first_tracker.set_history(&history, start.hash);
        first_tracker.push_child(first.hash, 1);
        let mut second_tracker = DrawTracker::new();
        second_tracker.set_history(&history, start.hash);
        second_tracker.push_child(second.hash, 1);
        assert_ne!(
            first_tracker.tt_hash(&first, 1),
            second_tracker.tt_hash(&second, 1)
        );
    }

    #[test]
    fn tt_identity_separates_clocks_and_reversible_histories() {
        let early = Board::from_fen("4k3/8/8/8/8/8/8/R3K3 w - - 0 1").unwrap();
        let late = Board::from_fen("4k3/8/8/8/8/8/8/R3K3 w - - 99 80").unwrap();
        assert_eq!(early.hash, late.hash);
        let history = [early.hash];
        let mut early_tracker = DrawTracker::new();
        early_tracker.set_history(&history, early.hash);
        let mut late_tracker = DrawTracker::new();
        late_tracker.set_history(&history, late.hash);
        assert_ne!(
            early_tracker.tt_hash(&early, 0),
            late_tracker.tt_hash(&late, 0)
        );

        let (first, first_history) = play_history(&["g1f3", "g8f6", "f3g1", "f6g8"]);
        let (second, second_history) = play_history(&["b1c3", "b8c6", "c3b1", "c6b8"]);
        assert_eq!(first.hash, second.hash);
        assert_eq!(first.halfmove_clock, second.halfmove_clock);
        let mut first_tracker = DrawTracker::new();
        first_tracker.set_history(&first_history, first.hash);
        let mut second_tracker = DrawTracker::new();
        second_tracker.set_history(&second_history, second.hash);
        assert_ne!(
            first_tracker.tt_hash(&first, 0),
            second_tracker.tt_hash(&second, 0)
        );
    }

    #[test]
    fn tt_identity_ignores_only_history_outside_the_reversible_window() {
        let mut board = Board::startpos();
        board.halfmove_clock = 1;
        let recent = 0x1122_3344_5566_7788;
        let first_history = [0xaaaa_0000_0000_0000, recent, board.hash];
        let second_history = [0xbbbb_0000_0000_0000, recent, board.hash];
        let mut first = DrawTracker::new();
        first.set_history(&first_history, board.hash);
        let mut second = DrawTracker::new();
        second.set_history(&second_history, board.hash);
        assert_eq!(first.tt_hash(&board, 0), second.tt_hash(&board, 0));
    }

    #[test]
    fn tt_identity_separates_game_and_search_path_occurrences() {
        let mut board = Board::startpos();
        board.halfmove_clock = 2;
        let other = 0x1234_5678_9abc_def0;
        let game_history = [board.hash, other, board.hash];
        let mut game = DrawTracker::new();
        game.set_history(&game_history, board.hash);
        assert!(!game.is_draw(&board, 0));

        let root_history = [board.hash];
        let mut search = DrawTracker::new();
        search.set_history(&root_history, board.hash);
        search.push_child(other, 1);
        search.push_child(board.hash, 2);
        assert!(search.is_draw(&board, 2));
        assert_ne!(game.tt_hash(&board, 0), search.tt_hash(&board, 2));
    }

    #[test]
    fn repetition_window_honors_exact_distance_and_parity() {
        let mut board = Board::startpos();
        let history = [
            board.hash, 11, board.hash, 22, board.hash, 33, board.hash, 44, board.hash,
        ];
        board.halfmove_clock = 2;
        let mut limited = DrawTracker::new();
        limited.set_history(&history, board.hash);
        assert!(!limited.is_repetition(&board, 0));
        board.halfmove_clock = 4;
        let mut exact = DrawTracker::new();
        exact.set_history(&history, board.hash);
        assert!(exact.is_repetition(&board, 0));

        let odd_history = [board.hash, 55, 66, board.hash];
        board.halfmove_clock = 3;
        let mut odd = DrawTracker::new();
        odd.set_history(&odd_history, board.hash);
        assert!(!odd.is_repetition(&board, 0));
    }

    #[test]
    fn avoidance_child_is_a_game_threefold_at_search_ply_one() {
        let mut root = Board::from_fen("1n6/8/8/8/8/5KQ1/N7/7k b - - 0 1").unwrap();
        let mut history = vec![root.hash];
        for uci in ["b8c6", "a2b4", "c6b8", "b4a2", "b8c6", "a2b4", "c6b8"] {
            root = play(&root, uci);
            history.push(root.hash);
        }
        let mut tracker = DrawTracker::new();
        tracker.set_history(&history, root.hash);
        assert!(!tracker.is_draw(&root, 0), "the root is only twofold");
        let child = play(&root, "b4a2");
        tracker.push_child(child.hash, 1);
        assert!(tracker.is_draw(&child, 1));
    }

    #[test]
    fn optimized_game_scan_matches_naive_history_counts() {
        let mut random = 0x4d59_5df4_d0f3_3173_u64;
        for game in 0..40 {
            let mut board = Board::startpos();
            let mut history = vec![board.hash];
            for ply in 0..60 {
                {
                    let mut tracker = DrawTracker::new();
                    tracker.set_history(&history, board.hash);
                    let search = [board.hash];
                    assert_eq!(
                        tracker.is_repetition(&board, 0),
                        naive_repetition(&history, &search, &board, 0),
                        "root game {game} ply {ply} FEN {}",
                        board.to_fen()
                    );
                }

                // Compare several actual search-path plies as well as the root.
                // The reference independently applies parity, distance, and the
                // distinction between game and search occurrences.
                {
                    let mut tracker = DrawTracker::new();
                    tracker.set_history(&history, board.hash);
                    let mut search = vec![board.hash];
                    let mut current = board;
                    for search_ply in 1..=6 {
                        let moves = legal_moves(&current, GenMode::All);
                        if moves.is_empty() {
                            break;
                        }
                        random = random
                            .wrapping_mul(6_364_136_223_846_793_005)
                            .wrapping_add(1_442_695_040_888_963_407);
                        let mv = moves.as_slice()[random as usize % moves.len()];
                        current = current.make_move(mv);
                        tracker.push_child(current.hash, search_ply);
                        search.push(current.hash);
                        assert_eq!(
                            tracker.is_repetition(&current, search_ply),
                            naive_repetition(&history, &search, &current, search_ply),
                            "search game {game} root ply {ply} search ply {search_ply} FEN {}",
                            current.to_fen()
                        );
                    }
                }

                let moves = legal_moves(&board, GenMode::All);
                if moves.is_empty() {
                    break;
                }
                random = random
                    .wrapping_mul(6_364_136_223_846_793_005)
                    .wrapping_add(1_442_695_040_888_963_407);
                let mv = moves.as_slice()[random as usize % moves.len()];
                board = board.make_move(mv);
                history.push(board.hash);
            }
        }
    }
}
