use engine::board::Board;
use engine::board::movegen::perft;

struct Case {
    name: &'static str,
    fen: &'static str,
    counts: &'static [u64],
}

const STANDARD: &[Case] = &[
    Case {
        name: "startpos",
        fen: "rnbqkbnr/pppppppp/8/8/8/8/PPPPPPPP/RNBQKBNR w KQkq - 0 1",
        counts: &[20, 400, 8_902, 197_281, 4_865_609, 119_060_324],
    },
    Case {
        name: "kiwipete",
        fen: "r3k2r/p1ppqpb1/bn2pnp1/3PN3/1p2P3/2N2Q1p/PPPBBPPP/R3K2R w KQkq - 0 1",
        counts: &[48, 2_039, 97_862, 4_085_603, 193_690_690, 8_031_647_685],
    },
    Case {
        name: "position-3",
        fen: "8/2p5/3p4/KP5r/1R3p1k/8/4P1P1/8 w - - 0 1",
        counts: &[14, 191, 2_812, 43_238, 674_624, 11_030_083],
    },
    Case {
        name: "position-4",
        fen: "r3k2r/Pppp1ppp/1b3nbN/nP6/BBP1P3/q4N2/Pp1P2PP/R2Q1RK1 w kq - 0 1",
        counts: &[6, 264, 9_467, 422_333, 15_833_292, 706_045_033],
    },
    Case {
        name: "position-5",
        fen: "rnbq1k1r/pp1Pbppp/2p5/8/2B5/8/PPP1NnPP/RNBQK2R w KQ - 1 8",
        // Depth 6 independently established with Stockfish 19; see docs/experiments/step-01-verification.md.
        counts: &[44, 1_486, 62_379, 2_103_487, 89_941_194, 3_048_196_529],
    },
    Case {
        name: "position-6",
        fen: "r4rk1/1pp1qppp/p1np1n2/2b1p1B1/2B1P1b1/P1NP1N2/1PP1QPPP/R4RK1 w - - 0 1",
        counts: &[46, 2_079, 89_890, 3_894_594, 164_075_551, 6_923_051_137],
    },
];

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
        check(case, 4);
    }
}

#[test]
#[ignore = "explicit Step 1 deep Perft gate"]
fn standard_positions_depth_5() {
    for case in STANDARD {
        check(case, 5);
    }
}

#[test]
#[ignore = "explicit Step 1 deep Perft gate"]
fn standard_positions_depth_6() {
    for case in STANDARD {
        check(case, 6);
    }
}

#[test]
fn tricky_en_passant_castling_and_promotion_positions() {
    let cases: &[Case] = &[
        Case {
            name: "align-ep",
            fen: "8/8/8/1k6/3Pp3/8/8/4KQ2 b - d3 0 1",
            counts: &[6, 121, 711],
        },
        Case {
            name: "align-ep-pinned",
            fen: "1b1k4/8/8/1rPpK3/8/8/8/8 w - d6 0 1",
            counts: &[5, 100, 555],
        },
        Case {
            name: "ep-unrelated-check",
            fen: "rnbqk1nr/bb3p1p/1q2r3/2pPp3/3P4/7P/1PP1NpPP/R1BQKBNR w KQkq c6 0 1",
            counts: &[2, 92, 2_528],
        },
        Case {
            name: "gotta-love-perft-1",
            fen: "8/ppp3p1/8/8/3p4/5Q2/1ppp2K1/brk4n w - - 0 1",
            counts: &[27, 390, 9_354, 134_167],
        },
        Case {
            name: "gotta-love-perft-2",
            fen: "8/6kR/8/8/8/bq6/1rqqqqqq/K1nqnbrq b - - 0 1",
            counts: &[7, 52, 4_593, 50_268],
        },
        Case {
            name: "align-diag-1",
            fen: "3R4/8/q4k2/2B5/1NK5/3b4/8/8 w - - 0 1",
            counts: &[4, 125, 2_854],
        },
        Case {
            name: "align-diag-2",
            fen: "2Nq4/2K5/1b6/8/7R/3k4/7P/8 w - - 0 1",
            counts: &[3, 81, 1_217],
        },
        Case {
            name: "align-horizontal",
            fen: "5R2/2P5/8/4k3/8/3rK2r/8/8 w - - 0 1",
            counts: &[2, 56, 1_030],
        },
    ];
    for case in cases {
        for depth in 1..=case.counts.len() {
            check(case, depth);
        }
    }
}
