use engine::board::Board;
use engine::board::movegen::perft;

#[path = "perft/fixtures.rs"]
mod fixtures;
#[path = "perft/parallel.rs"]
pub mod parallel;

use fixtures::{Case, SPECIAL, STANDARD};

fn check(case: &Case, depth: usize) {
    let board = Board::from_fen(case.fen).unwrap();
    let expected = case.counts[depth - 1];
    if depth >= 4 {
        println!("running {} depth {depth} (expected {expected})", case.name);
    }
    let actual = perft(&board, depth as u32);
    assert_eq!(actual, expected, "{} depth {depth}", case.name);
    if depth >= 4 {
        println!("passed {} depth {depth}: {actual} nodes", case.name);
    }
}

fn check_parallel(case: &Case, depth: usize) {
    let board = Board::from_fen(case.fen).unwrap();
    let expected = case.counts[depth - 1];
    if depth >= 4 {
        println!("running {} depth {depth} (expected {expected})", case.name);
    }
    let actual = parallel::perft_auto_expected(&board, depth as u32, expected)
        .unwrap_or_else(|error| panic!("{} depth {depth}: {error:?}", case.name));
    if depth >= 4 {
        println!("passed {} depth {depth}: {actual} nodes", case.name);
    }
}

#[test]
fn standard_positions_depths_1_through_3() {
    for case in STANDARD {
        for depth in 1..=3 {
            check(case, depth);
        }
    }
}

#[test]
#[ignore = "explicit Step 1 deep Perft gate"]
fn standard_positions_depth_4() {
    for case in STANDARD {
        check_parallel(case, 4);
    }
}

#[test]
#[ignore = "explicit Step 1 deep Perft gate"]
fn standard_positions_depth_5() {
    for case in STANDARD {
        check_parallel(case, 5);
    }
}

#[test]
#[ignore = "explicit Step 1 deep Perft gate"]
fn standard_positions_depth_6() {
    for case in STANDARD {
        check_parallel(case, 6);
    }
}

#[test]
fn tricky_en_passant_castling_and_promotion_positions() {
    for case in SPECIAL {
        for depth in 1..=case.counts.len() {
            check(case, depth);
        }
    }
}
