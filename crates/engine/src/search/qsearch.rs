use crate::board::Board;
use crate::board::movegen::{GenMode, legal_moves};
use crate::eval::{evaluate, piece_value};
use crate::types::{DRAW_SCORE, INFINITY, Move, MoveList, PieceKind, Score};

use super::alphabeta::{MAX_PLY, Searcher, move_to_front};

fn is_qsearch_move(mv: Move) -> bool {
    mv.is_capture() || mv.promotion_kind() == Some(PieceKind::Queen)
}

fn retain_tactical_moves(moves: &mut MoveList) {
    let mut filtered = MoveList::new();
    for mv in moves.iter() {
        if is_qsearch_move(*mv) {
            filtered.push(*mv);
        }
    }
    *moves = filtered;
}

fn tactical_score(board: &Board, mv: Move) -> i32 {
    let attacker = board
        .piece_on(mv.from())
        .map_or(0, |piece| piece_value(piece.kind()));
    let victim = if mv.is_en_passant() {
        piece_value(PieceKind::Pawn)
    } else {
        board
            .piece_on(mv.to())
            .map_or(0, |piece| piece_value(piece.kind()))
    };
    victim * 16 - attacker
}

/// Stable, allocation-free MVV-LVA ordering. Equal-scored moves retain their
/// deterministic movegen order.
fn order_by_mvv_lva(board: &Board, moves: &mut MoveList) {
    for index in 1..moves.len() {
        let mv = moves.as_slice()[index];
        let score = tactical_score(board, mv);
        let mut insertion = index;
        while insertion > 0 {
            let previous = moves.as_slice()[insertion - 1];
            if tactical_score(board, previous) >= score {
                break;
            }
            moves.as_mut_slice()[insertion] = previous;
            insertion -= 1;
        }
        moves.as_mut_slice()[insertion] = mv;
    }
}

impl<'a> Searcher<'a> {
    pub(super) fn qsearch(
        &mut self,
        board: &Board,
        ply: usize,
        mut alpha: Score,
        beta: Score,
    ) -> Score {
        if !self.visit_node(ply) {
            return DRAW_SCORE;
        }
        if ply + 1 >= MAX_PLY {
            // Even at the emergency horizon, resolve terminal positions before
            // resorting to a static evaluation.
            return self.horizon_score(board, ply);
        }

        let preferred = self.pv.preferred(ply);
        self.pv.clear(ply);
        let in_check = board.in_check(board.side_to_move);
        let mut moves = legal_moves(
            board,
            if in_check {
                GenMode::All
            } else {
                GenMode::Captures
            },
        );

        if in_check {
            if moves.is_empty() {
                return Score::mated_at(ply);
            }
        } else {
            retain_tactical_moves(&mut moves);
            if moves.is_empty() && legal_moves(board, GenMode::All).is_empty() {
                return DRAW_SCORE;
            }
        }
        if self.draw.is_draw(board, ply) {
            return DRAW_SCORE;
        }

        order_by_mvv_lva(board, &mut moves);
        move_to_front(&mut moves, preferred);

        let stand_pat = if in_check {
            None
        } else {
            let score = evaluate(board);
            if score >= beta {
                return beta;
            }
            if score > alpha {
                alpha = score;
            }
            Some(score)
        };
        let mut best_score = stand_pat.unwrap_or(-INFINITY);

        for mv in moves.iter() {
            let child = board.make_move(*mv);
            self.draw.push_child(child.hash, ply + 1);
            let score = -self.qsearch(&child, ply + 1, -beta, -alpha);
            self.draw.pop_child(ply + 1);
            if self.aborted {
                return DRAW_SCORE;
            }
            if score > best_score {
                best_score = score;
                self.pv.record(ply, *mv);
            }
            if score > alpha {
                alpha = score;
            }
            if alpha >= beta {
                break;
            }
        }

        if in_check { best_score } else { alpha }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::search::TranspositionTable;
    use crate::types::{Square, flag};
    use std::sync::atomic::AtomicBool;

    #[test]
    fn captures_a_hanging_queen_at_the_horizon() {
        let board = Board::from_fen("4k3/8/8/8/8/8/q7/R3K3 w - - 0 1").unwrap();
        let stop = AtomicBool::new(false);
        let mut tt = TranspositionTable::new(1);
        let mut searcher = Searcher::new(super::super::SearchLimit::Depth(1), &stop, &mut tt);
        let score = searcher.negamax(&board, 0, 0, -INFINITY, INFINITY);
        assert!(score > DRAW_SCORE);
        let pv = searcher.line(0);
        assert_eq!(pv.as_slice()[0].to_string(), "a1a2");
    }

    #[test]
    fn checkmate_beats_a_stand_pat_cutoff_and_stalemate_is_a_draw() {
        let checkmate =
            Board::from_fen("rnb1kbnr/pppp1ppp/8/4p3/6Pq/5P2/PPPPP2P/RNBQKBNR w KQkq - 0 3")
                .unwrap();
        assert!(checkmate.in_check(checkmate.side_to_move));
        let stop = AtomicBool::new(false);
        let mut tt = TranspositionTable::new(1);
        let mut searcher = Searcher::new(super::super::SearchLimit::Depth(1), &stop, &mut tt);
        let score = searcher.negamax(&checkmate, 0, 0, -INFINITY, Score(-20_000));
        assert_eq!(score, Score::mated_at(0));

        let stalemate = Board::from_fen("7k/5Q2/6K1/8/8/8/8/8 b - - 0 1").unwrap();
        assert!(!stalemate.in_check(stalemate.side_to_move));
        let mut tt = TranspositionTable::new(1);
        let mut searcher = Searcher::new(super::super::SearchLimit::Depth(1), &stop, &mut tt);
        let score = searcher.negamax(&stalemate, 0, 0, -INFINITY, INFINITY);
        assert_eq!(score, DRAW_SCORE);
        assert!(searcher.line(0).is_empty());
    }

    #[test]
    fn checked_nodes_search_quiet_legal_evasions() {
        let board = Board::from_fen("4r2k/8/8/8/8/8/8/R3K3 w - - 0 1").unwrap();
        assert!(board.in_check(board.side_to_move));
        assert!(legal_moves(&board, GenMode::Captures).is_empty());
        let legal = legal_moves(&board, GenMode::All);
        let stop = AtomicBool::new(false);
        let mut tt = TranspositionTable::new(1);
        let mut searcher = Searcher::new(super::super::SearchLimit::Depth(1), &stop, &mut tt);
        searcher.negamax(&board, 0, 0, -INFINITY, INFINITY);
        let pv = searcher.line(0);
        assert_eq!(pv.len(), 1);
        assert!(legal.as_slice().contains(&pv.as_slice()[0]));
        assert!(!pv.as_slice()[0].is_capture());
    }

    #[test]
    fn ply_ceiling_is_runtime_safe_and_preserves_terminal_scores() {
        let stop = AtomicBool::new(false);
        let mut tt = TranspositionTable::new(1);
        let mut searcher = Searcher::new(super::super::SearchLimit::Depth(1), &stop, &mut tt);
        let score = searcher.negamax(&Board::startpos(), 1, MAX_PLY - 1, -INFINITY, INFINITY);
        assert_eq!(score, evaluate(&Board::startpos()));
        assert_eq!(searcher.nodes, 1);

        let checkmate = Board::from_fen("7k/6Q1/6K1/8/8/8/8/8 b - - 0 1").unwrap();
        let mut tt = TranspositionTable::new(1);
        let mut searcher = Searcher::new(super::super::SearchLimit::Depth(1), &stop, &mut tt);
        let score = searcher.negamax(&checkmate, 1, MAX_PLY - 1, -INFINITY, INFINITY);
        assert_eq!(score, Score::mated_at(MAX_PLY - 1));
    }

    #[test]
    fn tactical_filter_keeps_captures_and_only_quiet_queen_promotions() {
        let board = Board::from_fen("1r2k3/P7/8/8/8/8/8/4K3 w - - 0 1").unwrap();
        let mut moves = legal_moves(&board, GenMode::Captures);
        retain_tactical_moves(&mut moves);
        let a7 = Square::new(48);
        let a8 = Square::new(56);
        let quiet_queen = Move::new(a7, a8, flag::PROMOTION_QUEEN);
        let quiet_knight = Move::new(a7, a8, flag::PROMOTION_KNIGHT);
        let capture_queen = Move::new(a7, Square::B8, flag::CAPTURE_PROMOTION_QUEEN);
        assert!(moves.as_slice().contains(&quiet_queen));
        assert!(moves.as_slice().contains(&capture_queen));
        assert!(!moves.as_slice().contains(&quiet_knight));
    }

    #[test]
    fn mvv_lva_orders_queen_victim_before_pawn() {
        let board = Board::from_fen("4k3/8/8/8/8/8/q6p/R3K2R w - - 0 1").unwrap();
        let queen_capture = Move::new(Square::A1, Square::new(8), flag::CAPTURE);
        let pawn_capture = Move::new(Square::new(7), Square::new(15), flag::CAPTURE);
        assert_eq!(
            tactical_score(&board, queen_capture),
            piece_value(PieceKind::Queen) * 16 - piece_value(PieceKind::Rook)
        );
        assert!(tactical_score(&board, queen_capture) > tactical_score(&board, pawn_capture));
        let mut moves = legal_moves(&board, GenMode::Captures);
        order_by_mvv_lva(&board, &mut moves);
        assert_eq!(moves.as_slice()[0], queen_capture);
    }

    #[test]
    fn en_passant_uses_a_pawn_victim() {
        let board = Board::from_fen("4k3/8/8/3pP3/8/8/8/4K3 w - d6 0 2").unwrap();
        let ep = Move::new(Square::E5, Square::D6, flag::EN_PASSANT);
        assert_eq!(
            tactical_score(&board, ep),
            piece_value(PieceKind::Pawn) * 15
        );
    }

    #[test]
    fn tactical_test_fens_are_valid_for_the_oracle() {
        for fen in [
            "4k3/8/8/8/8/8/q7/R3K3 w - - 0 1",
            "rnb1kbnr/pppp1ppp/8/4p3/6Pq/5P2/PPPPP2P/RNBQKBNR w KQkq - 0 3",
            "7k/5Q2/6K1/8/8/8/8/8 b - - 0 1",
            "4r2k/8/8/8/8/8/8/R3K3 w - - 0 1",
            "7k/6Q1/6K1/8/8/8/8/8 b - - 0 1",
            "1r2k3/P7/8/8/8/8/8/4K3 w - - 0 1",
            "4k3/8/8/8/8/8/q6p/R3K2R w - - 0 1",
            "4k3/8/8/3pP3/8/8/8/4K3 w - d6 0 2",
        ] {
            let _oracle: shakmaty::Chess = fen
                .parse::<shakmaty::fen::Fen>()
                .unwrap()
                .into_position(shakmaty::CastlingMode::Standard)
                .unwrap_or_else(|error| panic!("invalid qsearch test FEN {fen}: {error:?}"));
        }
    }
}
