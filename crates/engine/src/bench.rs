use std::sync::atomic::AtomicBool;
use std::time::Instant;

use crate::position::Position;
use crate::search::{SearchLimit, TranspositionTable, search};

/// Ten opening, fifteen middlegame, ten endgame, and five edge-case positions.
pub const BENCH_FENS: [&str; 40] = [
    // Opening positions (10).
    "rnbqkbnr/pppppppp/8/8/8/8/PPPPPPPP/RNBQKBNR w KQkq - 0 1",
    "rnb1kbnr/ppp1pppp/8/4q3/8/2N5/PPPP1PPP/R1BQKBNR w KQkq - 2 4",
    "rnbqkbnr/pp2pppp/2p5/8/2pP4/4P3/PP3PPP/RNBQKBNR w KQkq - 0 4",
    "rnbqk1nr/pppp1ppp/3b4/4p3/3PP3/5N2/PPP2PPP/RNBQKB1R b KQkq - 0 3",
    "r1bqk2r/ppp1bppp/3p1n2/8/3QP3/2N5/PPP1BPPP/R1B1K2R w KQkq - 2 8",
    "rnbqkbnr/ppp2ppp/4P3/8/8/8/PPPP1PPP/RNBQKBNR b KQkq - 0 3",
    "rn1qkbnr/ppp2ppp/4b3/8/8/8/PPPP1PPP/RNBQKBNR w KQkq - 0 4",
    "rn1qkb1r/ppp2ppp/4bn2/8/8/5N2/PPPP1PPP/RNBQKB1R w KQkq - 2 5",
    "r1bqkbnr/ppp1pppp/3p4/3Pn3/4P3/8/PPP2PPP/RNBQKBNR w KQkq - 1 4",
    "rnbqkbnr/p1pp1ppp/1p2p3/8/3PP3/8/PPP2PPP/RNBQKBNR w KQkq - 0 3",
    // Middlegame positions (15).
    "rnbqkbnr/ppp3pp/4p3/3p1p2/2PP4/5N2/PP2PPPP/RNBQKB1R w KQkq - 0 4",
    "rnbq1rk1/pppnppbp/6p1/4P3/3P4/2N2N2/PPP3PP/R1BQKB1R w KQ - 3 8",
    "rn1qk2r/ppp1ppbp/3p1np1/8/3PP3/2NBBQ2/PPP2PPP/R3K2R b KQkq - 0 7",
    "r1bqk2r/1p1nbppp/p2ppn2/2p5/2PP4/2N2NP1/PP2PPBP/R1BQ1RK1 w kq - 1 8",
    "rnb1k1nr/ppp4p/3qpp2/3p2p1/3P4/2N1PN2/PPP2PPP/R2QKB1R b KQkq - 1 7",
    "rnbqk2r/ppp2pp1/4pn1p/2b5/2B5/2N2N1P/PPPP1PP1/R1BQ1RK1 w kq - 0 8",
    "r1bqk2r/pp2bppp/2pp1n2/4p3/2Q1P3/2N5/PPPP1PPP/R1B1K1NR w KQkq - 2 9",
    "rn2kb1r/ppp2ppp/5n2/3pq3/8/2N2P1P/PPP1BPP1/R1BQK2R w KQkq - 0 8",
    "rn2kbnr/ppq1pppp/2pp4/8/4P3/2PP1b2/PP1N1PPP/R1BQKB1R w KQkq - 0 6",
    "rnbqk2r/ppp1b1pp/3pp1B1/8/3P4/5N2/PPP2PPP/RNBQK2R b KQkq - 0 8",
    "r1b1kb1r/pp1n1ppp/1qp1pn2/3p4/3P1P2/3BPN2/PPPN2PP/R1BQ1RK1 w kq - 4 8",
    "rn2kbnr/pbppqpp1/1p2p2p/8/3PPP2/2NBB1P1/PPP4P/R2QK1NR b KQkq - 2 7",
    "r1bqk1nr/pp4pp/2nb1p2/2ppp3/6P1/1QPP1N1P/PP2PPB1/RNB1K2R b KQkq - 2 7",
    "r1bqkb1r/pp2pp1p/2n3p1/1B1pP3/6n1/2N3Q1/PPP2PPP/R1B1K1NR b KQkq - 1 8",
    "r2qk2r/pp1nbppp/2p1pn2/1B1pN2b/Q2P4/2P1P3/PP1N1PPP/R1B1K2R w KQkq - 0 9",
    // Endgame positions (10).
    "7k/P7/8/8/8/8/8/K7 w - - 0 1",
    "7k/8/P7/8/8/8/8/K7 w - - 0 1",
    "7k/8/8/P7/8/8/8/K7 w - - 0 1",
    "7k/8/8/8/P7/8/8/K7 w - - 0 1",
    "7k/8/8/8/8/P7/8/K7 w - - 0 1",
    "7k/8/8/8/8/8/R7/K7 w - - 0 1",
    "7k/8/8/8/8/8/B7/K7 w - - 0 1",
    "7k/8/8/8/8/8/N7/K7 w - - 0 1",
    "7k/8/8/8/8/8/8/KR6 w - - 0 1",
    "7k/8/8/8/8/8/8/KB6 w - - 0 1",
    // Tactical, castling, promotion, and near-50-move edge cases (5).
    "r3k2r/p1ppqpb1/bn2pnp1/3PN3/1p2P3/2N2Q1p/PPPBBPPP/R3K2R w KQkq - 0 1",
    "8/2p5/3p4/KP5r/1R3p1k/8/4P1P1/8 w - - 99 80",
    "r3k2r/Pppp1ppp/1b3nbN/nP6/BBP1P3/q4N2/Pp1P2PP/R2Q1RK1 w kq - 0 1",
    "rnbq1k1r/pp1Pbppp/2p5/8/2B5/8/PPP1NnPP/RNBQK2R w KQ - 1 8",
    "r4rk1/1pp1qppp/p1np1n2/2b1p1B1/2B1P1b1/P1NP1N2/1PP1QPPP/R4RK1 w - - 0 1",
];

#[derive(Clone, Copy, Debug)]
pub struct BenchReport {
    pub nodes: u64,
    pub nps: u64,
    pub elapsed_ms: u64,
}

pub fn run_bench(depth: u32) -> BenchReport {
    run_bench_positions(&BENCH_FENS, depth)
}

fn run_bench_positions(fens: &[&str], depth: u32) -> BenchReport {
    let mut tt = TranspositionTable::new(16);
    let started = Instant::now();
    let mut total_nodes = 0_u64;
    for fen in fens {
        tt.clear();
        let stop = AtomicBool::new(false);
        let position = Position::from_uci(&format!("position fen {fen}"))
            .expect("bench FENs are valid positions");
        total_nodes += search(&position, SearchLimit::Depth(depth), &stop, &mut tt).nodes;
    }
    let elapsed = started.elapsed();
    let micros = elapsed.as_micros().max(1);
    let nps = ((u128::from(total_nodes) * 1_000_000) / micros).min(u128::from(u64::MAX)) as u64;
    BenchReport {
        nodes: total_nodes,
        nps,
        elapsed_ms: elapsed.as_millis().min(u128::from(u64::MAX)) as u64,
    }
}

#[cfg(test)]
mod tests {
    use std::collections::HashSet;

    use super::*;

    #[test]
    fn suite_has_forty_unique_six_field_fens() {
        assert_eq!(BENCH_FENS.len(), 40);
        let unique: HashSet<&&str> = BENCH_FENS.iter().collect();
        assert_eq!(unique.len(), BENCH_FENS.len());
        for fen in BENCH_FENS {
            assert_eq!(fen.split_whitespace().count(), 6, "invalid FEN: {fen}");
        }
    }

    #[test]
    fn bench_node_count_is_deterministic() {
        let first = run_bench(4);
        let second = run_bench(4);
        assert!(first.nodes > 0);
        assert_eq!(first.nodes, second.nodes);
    }

    #[test]
    fn bench_clears_the_tt_between_repeated_positions() {
        let fen = crate::fen::START_FEN;
        let single = run_bench_positions(&[fen], 2);
        let double = run_bench_positions(&[fen, fen], 2);
        assert_eq!(double.nodes, 2 * single.nodes);
    }
}
