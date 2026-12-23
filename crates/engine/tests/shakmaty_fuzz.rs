use std::sync::atomic::{AtomicU64, Ordering};
use std::thread;

use engine::board::Board;
use engine::board::castling::{BLACK_KING, BLACK_QUEEN, WHITE_KING, WHITE_QUEEN};
use engine::board::movegen::{GenMode, legal_moves};
use engine::types::{Move as EngineMove, Piece, PieceKind, Square};
use shakmaty::uci::UciMove;
use shakmaty::{CastlingMode, Chess, EnPassantMode, Position, fen::Fen};

const RANDOM_GAMES: usize = 10_000;
const TARGETED_POSITIONS: usize = 1_000;
const MAX_PLIES: usize = 200;

const TARGETED_FENS: &[&str] = &[
    "rnbqkbnr/pppppppp/8/8/8/8/PPPPPPPP/RNBQKBNR w KQkq - 0 1",
    "r3k2r/p1ppqpb1/bn2pnp1/3PN3/1p2P3/2N2Q1p/PPPBBPPP/R3K2R w KQkq - 0 1",
    "8/2p5/3p4/KP5r/1R3p1k/8/4P1P1/8 w - - 0 1",
    "r3k2r/Pppp1ppp/1b3nbN/nP6/BBP1P3/q4N2/Pp1P2PP/R2Q1RK1 w kq - 0 1",
    "rnbq1k1r/pp1Pbppp/2p5/8/2B5/8/PPP1NnPP/RNBQK2R w KQ - 1 8",
    "r4rk1/1pp1qppp/p1np1n2/2b1p1B1/2B1P1b1/P1NP1N2/1PP1QPPP/R4RK1 w - - 0 1",
    "4k3/P7/8/8/8/8/8/4K3 w - - 0 1",
    "r3k2r/8/8/8/8/8/8/R3K2R w KQkq - 0 1",
    "rnbqkbnr/1pp1pppp/p7/3pP3/8/8/PPPP1PPP/RNBQKBNR w KQkq d6 0 3",
    "4k3/8/8/4KPpr/8/8/8/8 w - g6 0 2",
    "8/8/1Q6/K7/7k/8/8/4r3 b - - 0 1",
    "1n6/8/8/8/8/5KQ1/N7/7k b - - 0 1",
];

#[derive(Clone, Copy, Debug, Default)]
struct Coverage {
    en_passant: u64,
    castles: u64,
    knight_promotions: u64,
    bishop_promotions: u64,
    rook_promotions: u64,
    queen_promotions: u64,
}

impl Coverage {
    fn record(&mut self, mv: EngineMove) {
        self.en_passant += u64::from(mv.is_en_passant());
        self.castles += u64::from(mv.is_castle());
        match mv.promotion_kind() {
            Some(PieceKind::Knight) => self.knight_promotions += 1,
            Some(PieceKind::Bishop) => self.bishop_promotions += 1,
            Some(PieceKind::Rook) => self.rook_promotions += 1,
            Some(PieceKind::Queen) => self.queen_promotions += 1,
            _ => {}
        }
    }

    fn add(&mut self, other: Self) {
        self.en_passant += other.en_passant;
        self.castles += other.castles;
        self.knight_promotions += other.knight_promotions;
        self.bishop_promotions += other.bishop_promotions;
        self.rook_promotions += other.rook_promotions;
        self.queen_promotions += other.queen_promotions;
    }
}

struct Compared {
    engine: Vec<(String, EngineMove)>,
    oracle: Vec<(String, shakmaty::Move)>,
    coverage: Coverage,
}

struct SplitMix64(u64);

impl SplitMix64 {
    fn next(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9e37_79b9_7f4a_7c15);
        let mut value = self.0;
        value = (value ^ (value >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        value = (value ^ (value >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
        value ^ (value >> 31)
    }
}

fn oracle_from_fen(fen: &str) -> Chess {
    fen.parse::<Fen>()
        .unwrap()
        .into_position(CastlingMode::Standard)
        .unwrap_or_else(|error| panic!("invalid oracle FEN {fen}: {error:?}"))
}

fn compare_position(engine: &Board, oracle: &Chess, game: usize, ply: usize) -> Compared {
    let engine_fen = engine.to_fen();
    let round_trip = Board::from_fen(&engine_fen).unwrap();
    assert_eq!(
        round_trip, *engine,
        "FEN round-trip game {game} ply {ply}: {engine_fen}"
    );
    assert_eq!(
        engine.hash,
        engine.compute_hash_from_scratch(),
        "hash parity game {game} ply {ply}: {engine_fen}"
    );
    engine.debug_assert_invariants();
    assert_eq!(
        engine.in_check(engine.side_to_move),
        oracle.is_check(),
        "check state game {game} ply {ply}: {engine_fen}"
    );
    let oracle_fen = Fen::from_position(oracle, EnPassantMode::Always).to_string();
    assert_eq!(engine_fen, oracle_fen, "oracle FEN game {game} ply {ply}");

    let mut coverage = Coverage::default();
    let mut engine_moves: Vec<(String, EngineMove)> = legal_moves(engine, GenMode::All)
        .iter()
        .map(|mv| {
            coverage.record(*mv);
            (mv.to_string(), *mv)
        })
        .collect();
    let mut oracle_moves: Vec<(String, shakmaty::Move)> = oracle
        .legal_moves()
        .iter()
        .map(|mv| (UciMove::from_standard(*mv).to_string(), *mv))
        .collect();
    engine_moves.sort_by(|first, second| first.0.cmp(&second.0));
    oracle_moves.sort_by(|first, second| first.0.cmp(&second.0));
    assert_eq!(
        engine_moves.len(),
        oracle_moves.len(),
        "move count game {game} ply {ply}: {engine_fen}"
    );
    for (engine_move, oracle_move) in engine_moves.iter().zip(&oracle_moves) {
        assert_eq!(
            engine_move.0, oracle_move.0,
            "move list game {game} ply {ply}: {engine_fen}"
        );
    }
    Compared {
        engine: engine_moves,
        oracle: oracle_moves,
        coverage,
    }
}

fn play_random_game(game: usize) -> u64 {
    let mut engine = Board::startpos();
    let mut oracle = Chess::default();
    let mut rng = SplitMix64(0x42_4241_4747_4c00 + game as u64);
    for ply in 0..MAX_PLIES {
        let compared = compare_position(&engine, &oracle, game, ply);
        if compared.engine.is_empty() || oracle.is_insufficient_material() {
            return ply as u64;
        }
        let choice = rng.next() as usize % compared.engine.len();
        assert_eq!(compared.engine[choice].0, compared.oracle[choice].0);
        engine = engine.make_move(compared.engine[choice].1);
        oracle.play_unchecked(compared.oracle[choice].1);
    }
    MAX_PLIES as u64
}

fn run_random_games(count: usize) -> u64 {
    let workers = thread::available_parallelism()
        .map_or(1, |parallelism| parallelism.get())
        .min(6)
        .min(count);
    let chunk = count.div_ceil(workers);
    let total_plies = AtomicU64::new(0);
    thread::scope(|scope| {
        for worker in 0..workers {
            let total_plies = &total_plies;
            scope.spawn(move || {
                let start = worker * chunk;
                let end = (start + chunk).min(count);
                let mut plies = 0_u64;
                for game in start..end {
                    plies += play_random_game(game);
                }
                total_plies.fetch_add(plies, Ordering::Relaxed);
                println!("oracle games {start}..{end}: {plies} plies");
            });
        }
    });
    total_plies.into_inner()
}

fn play_targeted(index: usize) -> Coverage {
    let fen = TARGETED_FENS[index % TARGETED_FENS.len()];
    let mut engine = Board::from_fen(fen).unwrap();
    let mut oracle = oracle_from_fen(fen);
    let mut rng = SplitMix64(0x9e37_79b9_0042_0000 + index as u64);
    let playout_plies = if index < TARGETED_FENS.len() {
        0
    } else {
        index % 24
    };
    let mut coverage = Coverage::default();
    for ply in 0..=playout_plies {
        let compared = compare_position(&engine, &oracle, 10_000 + index, ply);
        coverage.add(compared.coverage);
        if ply == playout_plies || compared.engine.is_empty() {
            break;
        }
        let choice = rng.next() as usize % compared.engine.len();
        engine = engine.make_move(compared.engine[choice].1);
        oracle.play_unchecked(compared.oracle[choice].1);
    }
    coverage
}

#[test]
fn random_oracle_games() {
    let plies = run_random_games(RANDOM_GAMES);
    println!("validated {RANDOM_GAMES} random games and {plies} plies");
    assert!(plies >= RANDOM_GAMES as u64);
}

#[test]
fn targeted_tricky_positions() {
    let mut coverage = Coverage::default();
    for index in 0..TARGETED_POSITIONS {
        coverage.add(play_targeted(index));
    }
    println!("targeted coverage: {coverage:?}");
    assert!(coverage.en_passant > 0);
    assert!(coverage.castles > 0);
    assert!(coverage.knight_promotions > 0);
    assert!(coverage.bishop_promotions > 0);
    assert!(coverage.rook_promotions > 0);
    assert!(coverage.queen_promotions > 0);
}

#[test]
fn special_move_state_transitions() {
    let castling = Board::from_fen("r3k2r/8/8/8/8/8/8/R3K2R w KQkq - 0 1").unwrap();
    let rook_capture = legal_moves(&castling, GenMode::All)
        .iter()
        .copied()
        .find(|mv| mv.from() == Square::A1 && mv.to() == Square::A8)
        .unwrap();
    let after_capture = castling.make_move(rook_capture);
    assert_eq!(after_capture.castling_rights, WHITE_KING | BLACK_KING);
    assert_eq!(
        after_capture.hash,
        after_capture.compute_hash_from_scratch()
    );
    let rook_capture_h = legal_moves(&castling, GenMode::All)
        .iter()
        .copied()
        .find(|mv| mv.from() == Square::H1 && mv.to() == Square::H8)
        .unwrap();
    let after_capture_h = castling.make_move(rook_capture_h);
    assert_eq!(after_capture_h.castling_rights, WHITE_QUEEN | BLACK_QUEEN);
    assert_eq!(
        after_capture_h.hash,
        after_capture_h.compute_hash_from_scratch()
    );

    let promotion = Board::from_fen("4k3/P7/8/8/8/8/8/4K3 w - - 0 1").unwrap();
    let underpromotion = legal_moves(&promotion, GenMode::All)
        .iter()
        .copied()
        .find(|mv| mv.promotion_kind() == Some(PieceKind::Knight))
        .unwrap();
    let after_promotion = promotion.make_move(underpromotion);
    assert_eq!(
        after_promotion.piece_on(Square::A8),
        Some(Piece::WhiteKnight)
    );
    assert_eq!(
        after_promotion.hash,
        after_promotion.compute_hash_from_scratch()
    );
}

fn has_castle_to(board: &Board, destination: Square) -> bool {
    legal_moves(board, GenMode::All)
        .iter()
        .any(|mv| mv.is_castle() && mv.to() == destination)
}

#[test]
fn castling_respects_origin_transit_and_destination_attacks() {
    let transit_fen = "1k3r2/8/8/8/8/8/8/R3K2R w KQ - 0 1";
    let transit = Board::from_fen(transit_fen).unwrap();
    compare_position(&transit, &oracle_from_fen(transit_fen), 20_001, 0);
    assert!(!has_castle_to(&transit, Square::G1));
    assert!(has_castle_to(&transit, Square::C1));

    let destination_fen = "1k4r1/8/8/8/8/8/8/R3K2R w KQ - 0 1";
    let destination = Board::from_fen(destination_fen).unwrap();
    compare_position(&destination, &oracle_from_fen(destination_fen), 20_002, 0);
    assert!(!has_castle_to(&destination, Square::G1));

    let origin_fen = "1k2r3/8/8/8/8/8/8/R3K2R w KQ - 0 1";
    let origin = Board::from_fen(origin_fen).unwrap();
    compare_position(&origin, &oracle_from_fen(origin_fen), 20_003, 0);
    assert!(!has_castle_to(&origin, Square::G1));
    assert!(!has_castle_to(&origin, Square::C1));
}
