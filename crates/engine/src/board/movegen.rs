use crate::types::{Bitboard, Color, Move, MoveList, Piece, PieceKind, Square, flag};

use super::Board;
use super::attacks::{bishop_attacks, king_attacks, knight_attacks, queen_attacks, rook_attacks};
use super::castling::{BLACK_KING, BLACK_QUEEN, WHITE_KING, WHITE_QUEEN};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GenMode {
    All,
    Captures,
    Quiets,
}

#[inline(always)]
fn is_tactical(mv: Move) -> bool {
    mv.is_capture() || mv.is_promotion()
}

#[inline(always)]
fn push_move(list: &mut MoveList, mv: Move, mode: GenMode) {
    let allowed = match mode {
        GenMode::All => true,
        GenMode::Captures => is_tactical(mv),
        GenMode::Quiets => !is_tactical(mv),
    };
    if allowed {
        list.push(mv);
    }
}

fn push_promotions(list: &mut MoveList, from: Square, to: Square, capture: bool, mode: GenMode) {
    let flags = if capture {
        [
            flag::CAPTURE_PROMOTION_KNIGHT,
            flag::CAPTURE_PROMOTION_BISHOP,
            flag::CAPTURE_PROMOTION_ROOK,
            flag::CAPTURE_PROMOTION_QUEEN,
        ]
    } else {
        [
            flag::PROMOTION_KNIGHT,
            flag::PROMOTION_BISHOP,
            flag::PROMOTION_ROOK,
            flag::PROMOTION_QUEEN,
        ]
    };
    for promotion_flag in flags {
        push_move(list, Move::new(from, to, promotion_flag), mode);
    }
}

#[inline(always)]
fn push_targets(
    board: &Board,
    from: Square,
    targets: Bitboard,
    list: &mut MoveList,
    mode: GenMode,
) {
    let us = board.side_to_move;
    let enemy = us.opposite();
    let targets = targets & !board.color_bb(us) & !board.piece_bb(enemy, PieceKind::King);
    for to in targets {
        let move_flag = if board.color_bb(enemy).contains(to) {
            flag::CAPTURE
        } else {
            flag::QUIET
        };
        push_move(list, Move::new(from, to, move_flag), mode);
    }
}

fn generate_pawns(board: &Board, list: &mut MoveList, mode: GenMode) {
    let us = board.side_to_move;
    let enemy = us.opposite();
    let (forward, start_rank, promotion_rank) = match us {
        Color::White => (1, 1, 7),
        Color::Black => (-1, 6, 0),
    };
    for from in board.piece_bb(us, PieceKind::Pawn) {
        let Some(one_forward) = from.offset(0, forward) else {
            continue;
        };
        if board.piece_on(one_forward).is_none() {
            if one_forward.rank() == promotion_rank {
                push_promotions(list, from, one_forward, false, mode);
            } else {
                push_move(list, Move::new(from, one_forward, flag::QUIET), mode);
                if from.rank() == start_rank {
                    let Some(two_forward) = from.offset(0, 2 * forward) else {
                        continue;
                    };
                    if board.piece_on(two_forward).is_none() {
                        push_move(list, Move::new(from, two_forward, flag::DOUBLE_PAWN), mode);
                    }
                }
            }
        }

        for file_delta in [-1, 1] {
            let Some(to) = from.offset(file_delta, forward) else {
                continue;
            };
            let captured = board.piece_on(to);
            if captured
                .is_some_and(|piece| piece.color() == enemy && piece.kind() != PieceKind::King)
            {
                if to.rank() == promotion_rank {
                    push_promotions(list, from, to, true, mode);
                } else {
                    push_move(list, Move::new(from, to, flag::CAPTURE), mode);
                }
            } else if board.ep_square == Some(to) && captured.is_none() {
                let captured_square = Square::from_coords(to.file(), from.rank());
                if board.piece_on(captured_square) == Some(Piece::new(enemy, PieceKind::Pawn)) {
                    push_move(list, Move::new(from, to, flag::EN_PASSANT), mode);
                }
            }
        }
    }
}

#[derive(Clone, Copy)]
struct CastleSpec {
    from: Square,
    transit: Square,
    destination: Square,
    empty: Bitboard,
    rook: Square,
    flag: u8,
}

fn try_castle(board: &Board, list: &mut MoveList, mode: GenMode, spec: CastleSpec) {
    let us = board.side_to_move;
    if !(board.occupied() & spec.empty).is_empty()
        || board.piece_on(spec.rook) != Some(Piece::new(us, PieceKind::Rook))
    {
        return;
    }
    let transit_move = Move::new(spec.from, spec.transit, flag::QUIET);
    let transit_board = board.make_pseudo_move(transit_move);
    if transit_board.in_check(us) {
        return;
    }
    push_move(
        list,
        Move::new(spec.from, spec.destination, spec.flag),
        mode,
    );
}

fn generate_castles(board: &Board, list: &mut MoveList, mode: GenMode) {
    if mode == GenMode::Captures || board.in_check(board.side_to_move) {
        return;
    }
    let us = board.side_to_move;
    let rank = match us {
        Color::White => 0,
        Color::Black => 7,
    };
    let king = Square::from_coords(4, rank);
    if board.piece_on(king) != Some(Piece::new(us, PieceKind::King)) {
        return;
    }
    let (king_right, queen_right) = match us {
        Color::White => (WHITE_KING, WHITE_QUEEN),
        Color::Black => (BLACK_KING, BLACK_QUEEN),
    };
    if board.castling_rights & king_right != 0 {
        try_castle(
            board,
            list,
            mode,
            CastleSpec {
                from: king,
                transit: Square::from_coords(5, rank),
                destination: Square::from_coords(6, rank),
                empty: Square::from_coords(5, rank).to_bb() | Square::from_coords(6, rank).to_bb(),
                rook: Square::from_coords(7, rank),
                flag: flag::KING_CASTLE,
            },
        );
    }
    if board.castling_rights & queen_right != 0 {
        try_castle(
            board,
            list,
            mode,
            CastleSpec {
                from: king,
                transit: Square::from_coords(3, rank),
                destination: Square::from_coords(2, rank),
                empty: Square::from_coords(1, rank).to_bb()
                    | Square::from_coords(2, rank).to_bb()
                    | Square::from_coords(3, rank).to_bb(),
                rook: Square::from_coords(0, rank),
                flag: flag::QUEEN_CASTLE,
            },
        );
    }
}

pub fn pseudo_legal_moves(board: &Board, mode: GenMode) -> MoveList {
    let mut list = MoveList::new();
    let us = board.side_to_move;
    let occupied = board.occupied();
    generate_pawns(board, &mut list, mode);
    for from in board.piece_bb(us, PieceKind::Knight) {
        push_targets(board, from, knight_attacks(from), &mut list, mode);
    }
    for from in board.piece_bb(us, PieceKind::Bishop) {
        push_targets(board, from, bishop_attacks(from, occupied), &mut list, mode);
    }
    for from in board.piece_bb(us, PieceKind::Rook) {
        push_targets(board, from, rook_attacks(from, occupied), &mut list, mode);
    }
    for from in board.piece_bb(us, PieceKind::Queen) {
        push_targets(board, from, queen_attacks(from, occupied), &mut list, mode);
    }
    let king = board.king_square(us);
    push_targets(board, king, king_attacks(king), &mut list, mode);
    generate_castles(board, &mut list, mode);
    list
}

pub fn legal_moves(board: &Board, mode: GenMode) -> MoveList {
    let pseudo = pseudo_legal_moves(board, mode);
    let mut legal = MoveList::new();
    let us = board.side_to_move;
    for mv in &pseudo {
        let child = board.make_pseudo_move(*mv);
        if !child.in_check(us) {
            legal.push(*mv);
        }
    }
    legal
}

pub fn legal_moves_const<const CAPTURES_ONLY: bool>(board: &Board) -> MoveList {
    legal_moves(
        board,
        if CAPTURES_ONLY {
            GenMode::Captures
        } else {
            GenMode::All
        },
    )
}

pub fn perft(board: &Board, depth: u32) -> u64 {
    if depth == 0 {
        return 1;
    }
    let moves = pseudo_legal_moves(board, GenMode::All);
    let us = board.side_to_move;
    let mut nodes = 0_u64;
    for mv in &moves {
        let child = board.make_pseudo_move(*mv);
        if child.in_check(us) {
            continue;
        }
        nodes += if depth == 1 {
            1
        } else {
            perft(&child, depth - 1)
        };
    }
    nodes
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn startpos_has_twenty_legal_moves() {
        let board = Board::startpos();
        assert_eq!(legal_moves(&board, GenMode::All).len(), 20);
        assert_eq!(legal_moves(&board, GenMode::Captures).len(), 0);
        assert_eq!(legal_moves(&board, GenMode::Quiets).len(), 20);
        assert_eq!(perft(&board, 0), 1);
        assert_eq!(perft(&board, 1), 20);
        assert_eq!(perft(&board, 2), 400);
        assert_eq!(perft(&board, 3), 8_902);
    }

    #[test]
    fn double_push_sets_ep_and_public_make_checks_legality() {
        let board = Board::startpos();
        let mv = Move::new(Square::E2, Square::E4, flag::DOUBLE_PAWN);
        let child = board.make_move(mv);
        assert_eq!(child.ep_square, Some(Square::E3));
        assert_eq!(child.side_to_move, Color::Black);
        assert_eq!(child.hash, child.compute_hash_from_scratch());
        assert_eq!(legal_moves(&child, GenMode::All).len(), 20);
        assert_eq!(perft(&child, 1), 20);
    }

    #[test]
    fn capture_and_quiet_modes_partition_all_moves() {
        let board =
            Board::from_fen("r3k2r/p1ppqpb1/bn2pnp1/3PN3/1p2P3/2N2Q1p/PPPBBPPP/R3K2R w KQkq - 0 1")
                .unwrap();
        let all = legal_moves(&board, GenMode::All);
        let captures = legal_moves(&board, GenMode::Captures);
        let quiets = legal_moves(&board, GenMode::Quiets);
        assert_eq!(captures.len() + quiets.len(), all.len());
        assert!(captures.iter().all(|mv| is_tactical(*mv)));
        assert!(quiets.iter().all(|mv| !is_tactical(*mv)));
        assert_eq!(legal_moves_const::<true>(&board), captures);
    }
}
