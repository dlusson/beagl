use crate::board::Board;
use crate::board::attacks;
use crate::types::{Bitboard, Color, Move, Piece, PieceKind, Square};

#[cfg(test)]
use super::see_stats::record_stats;

const MAX_ATTACKERS: usize = 19;

/// Material values are local to SEE; classical evaluation uses different weights.
pub const fn see_value(kind: PieceKind) -> i32 {
    match kind {
        PieceKind::Pawn => 100,
        PieceKind::Knight | PieceKind::Bishop => 300,
        PieceKind::Rook => 500,
        PieceKind::Queen => 900,
        PieceKind::King => 20_000,
    }
}

#[derive(Clone, Copy)]
struct SeeState {
    pieces: [Bitboard; 6],
    colors: [Bitboard; 2],
    occupied: Bitboard,
    side: Color,
    initial_side: Color,
    target: Square,
    kings: [Square; 2],
}

#[derive(Clone, Copy)]
struct Candidate {
    from: Square,
    kind: PieceKind,
}

impl SeeState {
    fn new(board: &Board, target: Square) -> Self {
        let state = Self {
            pieces: board.pieces,
            colors: board.colors,
            occupied: board.occupied(),
            side: board.side_to_move,
            initial_side: board.side_to_move,
            target,
            kings: [
                board.king_square(Color::White),
                board.king_square(Color::Black),
            ],
        };
        state.debug_assert_consistent();
        state
    }

    fn piece_set(&self, color: Color, kind: PieceKind) -> Bitboard {
        self.pieces[kind.index()] & self.colors[color.index()]
    }

    fn piece_on(&self, square: Square) -> Option<Piece> {
        for kind in PieceKind::ALL {
            if self.pieces[kind.index()].contains(square) {
                for color in Color::ALL {
                    if self.colors[color.index()].contains(square) {
                        return Some(Piece::new(color, kind));
                    }
                }
                debug_assert!(false, "piece kind has no color occupancy");
                return None;
            }
        }
        debug_assert!(
            !self.colors[0].contains(square) && !self.colors[1].contains(square),
            "color occupancy has no piece kind"
        );
        None
    }

    fn remove(&mut self, square: Square) -> Piece {
        let piece = self.piece_on(square).expect("SEE removal requires a piece");
        self.pieces[piece.kind().index()].clear(square);
        self.colors[piece.color().index()].clear(square);
        self.occupied.clear(square);
        piece
    }

    fn place(&mut self, square: Square, color: Color, kind: PieceKind) {
        debug_assert!(!self.occupied.contains(square), "SEE placement is occupied");
        self.pieces[kind.index()].set(square);
        self.colors[color.index()].set(square);
        self.occupied.set(square);
    }

    fn transition(
        &self,
        from: Square,
        victim_square: Square,
        promotion: Option<PieceKind>,
    ) -> Self {
        #[cfg(test)]
        record_stats(|stats| stats.transitions += 1);
        let moving = self.piece_on(from).expect("SEE attacker disappeared");
        debug_assert_eq!(moving.color(), self.side);
        debug_assert!(
            promotion.is_none() || moving.kind() == PieceKind::Pawn,
            "only pawns promote in SEE"
        );
        let victim = self
            .piece_on(victim_square)
            .expect("SEE victim disappeared");
        debug_assert_ne!(victim.color(), moving.color());
        debug_assert_ne!(victim.kind(), PieceKind::King);

        let mut child = *self;
        child.remove(from);
        child.remove(victim_square);
        child.place(
            self.target,
            moving.color(),
            promotion.unwrap_or(moving.kind()),
        );
        if moving.kind() == PieceKind::King {
            child.kings[moving.color().index()] = self.target;
        }
        child.side = self.side.opposite();
        child.debug_assert_consistent();
        child
    }

    fn is_square_attacked(&self, square: Square, by_color: Color) -> bool {
        if !(attacks::pawn_attacks(by_color.opposite(), square)
            & self.piece_set(by_color, PieceKind::Pawn))
        .is_empty()
        {
            return true;
        }
        if !(attacks::knight_attacks(square) & self.piece_set(by_color, PieceKind::Knight))
            .is_empty()
        {
            return true;
        }
        if !(attacks::king_attacks(square) & self.piece_set(by_color, PieceKind::King)).is_empty() {
            return true;
        }
        let diagonal = attacks::bishop_attacks(square, self.occupied)
            & (self.piece_set(by_color, PieceKind::Bishop)
                | self.piece_set(by_color, PieceKind::Queen));
        if !diagonal.is_empty() {
            return true;
        }
        !(attacks::rook_attacks(square, self.occupied)
            & (self.piece_set(by_color, PieceKind::Rook)
                | self.piece_set(by_color, PieceKind::Queen)))
        .is_empty()
    }

    fn capture(&self, candidate: Candidate, promotion: Option<PieceKind>) -> Option<Self> {
        let moving = self.piece_on(candidate.from)?;
        if moving.color() != self.side || moving.kind() != candidate.kind {
            return None;
        }
        let victim = self.piece_on(self.target)?;
        if victim.color() == self.side || victim.kind() == PieceKind::King {
            return None;
        }
        let child = self.transition(candidate.from, self.target, promotion);
        let king = child.kings[self.side.index()];
        (!child.is_square_attacked(king, self.side.opposite())).then_some(child)
    }

    fn candidates(&self) -> ([Option<Candidate>; MAX_ATTACKERS], usize) {
        let side = self.side;
        let pawns = attacks::pawn_attacks(side.opposite(), self.target)
            & self.piece_set(side, PieceKind::Pawn);
        let knights =
            attacks::knight_attacks(self.target) & self.piece_set(side, PieceKind::Knight);
        let kings = attacks::king_attacks(self.target) & self.piece_set(side, PieceKind::King);
        let diagonal = attacks::bishop_attacks(self.target, self.occupied)
            & (self.piece_set(side, PieceKind::Bishop) | self.piece_set(side, PieceKind::Queen));
        let orthogonal = attacks::rook_attacks(self.target, self.occupied)
            & (self.piece_set(side, PieceKind::Rook) | self.piece_set(side, PieceKind::Queen));
        let attackers = pawns | knights | kings | diagonal | orthogonal;
        debug_assert!(attackers.count() as usize <= MAX_ATTACKERS);

        let mut result = [None; MAX_ATTACKERS];
        let mut len = 0_usize;
        for from in attackers {
            let piece = self.piece_on(from).expect("attacker has no piece");
            assert!(piece.color() == side, "attacker color mismatch");
            assert!(len < MAX_ATTACKERS, "SEE attacker capacity exceeded");
            result[len] = Some(Candidate {
                from,
                kind: piece.kind(),
            });
            len += 1;
        }

        // Deterministic value/kind/square order. Legal filtering happens later,
        // so an illegal pinned LVA never hides the next legal attacker.
        for index in 1..len {
            let current = result[index].expect("candidate index is initialized");
            let mut cursor = index;
            while cursor > 0 && candidate_key(result[cursor - 1].unwrap()) > candidate_key(current)
            {
                result[cursor] = result[cursor - 1];
                cursor -= 1;
            }
            result[cursor] = Some(current);
        }
        (result, len)
    }

    fn search(&self, required: i64) -> bool {
        #[cfg(test)]
        record_stats(|stats| stats.recursive_states += 1);
        let victim = self.piece_on(self.target).expect("SEE target is empty");
        if victim.kind() == PieceKind::King {
            return required <= 0;
        }

        if self.side == self.initial_side {
            if required <= 0 {
                return true;
            }
        } else if required > 0 {
            return false;
        }

        let (candidates, len) = self.candidates();
        let mut minimum_value: Option<i32> = None;
        #[cfg(test)]
        let mut legal_attackers = 0_usize;
        for candidate in candidates[..len].iter().map(|entry| entry.unwrap()) {
            #[cfg(test)]
            let mut candidate_had_legal = false;
            let attacker_value = see_value(candidate.kind);
            if minimum_value.is_some_and(|minimum| attacker_value > minimum) {
                break;
            }

            let last_rank = self.target.rank() == 0 || self.target.rank() == 7;
            let promotion_count = if candidate.kind == PieceKind::Pawn && last_rank {
                4
            } else {
                1
            };
            let promotions = [
                Some(PieceKind::Knight),
                Some(PieceKind::Bishop),
                Some(PieceKind::Rook),
                Some(PieceKind::Queen),
            ];
            for promotion in promotions[..promotion_count].iter().copied() {
                let promotion = if promotion_count == 1 {
                    None
                } else {
                    promotion
                };
                let Some(child) = self.capture(candidate, promotion) else {
                    continue;
                };
                #[cfg(test)]
                {
                    if !candidate_had_legal {
                        candidate_had_legal = true;
                        legal_attackers += 1;
                        record_stats(|stats| {
                            stats.legal_attackers += 1;
                            if legal_attackers == 2 {
                                stats.tied_states += 1;
                            }
                            stats.max_attackers_at_state =
                                stats.max_attackers_at_state.max(legal_attackers);
                        });
                    }
                    record_stats(|stats| {
                        stats.selected_options += 1;
                        if let Some(kind) = promotion {
                            stats.promotion_branches += 1;
                            stats.promotion_mask |= match kind {
                                PieceKind::Knight => 0b0001,
                                PieceKind::Bishop => 0b0010,
                                PieceKind::Rook => 0b0100,
                                PieceKind::Queen => 0b1000,
                                PieceKind::Pawn | PieceKind::King => 0,
                            };
                        }
                    });
                }
                minimum_value.get_or_insert(attacker_value);
                let gain = i64::from(see_value(victim.kind()) + promotion_delta(promotion));
                let child_required = if self.side == self.initial_side {
                    required - gain
                } else {
                    required + gain
                };
                let child_result = child.search(child_required);
                if self.side == self.initial_side {
                    if child_result {
                        return true;
                    }
                } else if !child_result {
                    return false;
                }
            }
        }

        // With no decisive child, only the side's optional-stop result remains.
        self.side != self.initial_side
    }

    fn debug_assert_consistent(&self) {
        #[cfg(debug_assertions)]
        {
            debug_assert_eq!(self.occupied, self.colors[0] | self.colors[1]);
            for first in 0..self.pieces.len() {
                for second in first + 1..self.pieces.len() {
                    debug_assert!((self.pieces[first] & self.pieces[second]).is_empty());
                }
            }
            for color in Color::ALL {
                let mut union = Bitboard::EMPTY;
                for kind in PieceKind::ALL {
                    union |= self.piece_set(color, kind);
                }
                debug_assert_eq!(union, self.colors[color.index()]);
                debug_assert_eq!(self.piece_set(color, PieceKind::King).count(), 1);
            }
        }
    }
}

fn candidate_key(candidate: Candidate) -> (i32, usize, usize) {
    (
        see_value(candidate.kind),
        candidate.kind.index(),
        candidate.from.index(),
    )
}

const fn promotion_delta(promotion: Option<PieceKind>) -> i32 {
    match promotion {
        Some(kind) => see_value(kind) - see_value(PieceKind::Pawn),
        None => 0,
    }
}

/// Return whether the mandatory initial capture meets `threshold` under the
/// declared optional-recapture/legal-minimum-value-attacker policy.
///
/// The caller must supply a legal actual capture. Noncaptures, castling, quiet
/// promotions, and king captures are outside the domain and panic rather than
/// accidentally classifying as bad. All tied legal LVAs and exact promotion
/// choices are considered. Thresholds use i32; internal arithmetic uses i64.
pub fn see_ge(board: &Board, mv: Move, threshold: i32) -> bool {
    #[cfg(test)]
    record_stats(|stats| stats.calls += 1);
    assert!(
        mv.is_capture() && !mv.is_castle(),
        "SEE requires an actual capture"
    );
    let state = SeeState::new(board, mv.to());
    let moving = state
        .piece_on(mv.from())
        .expect("SEE moving piece is missing");
    assert!(
        moving.color() == board.side_to_move,
        "SEE mover is not side to move"
    );
    let victim_square = if mv.is_en_passant() {
        Square::from_coords(mv.to().file(), mv.from().rank())
    } else {
        mv.to()
    };
    let victim = state
        .piece_on(victim_square)
        .expect("SEE victim is missing");
    assert!(victim.color() != moving.color(), "SEE victim is friendly");
    assert!(
        victim.kind() != PieceKind::King,
        "SEE cannot capture a king"
    );
    if mv.is_en_passant() {
        assert!(
            victim.kind() == PieceKind::Pawn,
            "SEE EP victim must be a pawn"
        );
        assert!(
            state.piece_on(mv.to()).is_none(),
            "SEE EP destination is occupied"
        );
    }
    let promotion = mv.promotion_kind();
    assert!(
        promotion.is_none() || moving.kind() == PieceKind::Pawn,
        "SEE promotion requires a pawn"
    );

    let initial_gain = see_value(victim.kind()) + promotion_delta(promotion);
    let child = state.transition(mv.from(), victim_square, promotion);
    let initial_king = child.kings[state.initial_side.index()];
    debug_assert!(!child.is_square_attacked(initial_king, state.initial_side.opposite()));
    child.search(i64::from(threshold) - i64::from(initial_gain))
}
