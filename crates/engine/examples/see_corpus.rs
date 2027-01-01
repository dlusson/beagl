//! Deterministically regenerate the frozen SEE differential corpus.
//! This is a test-data utility, not part of the engine hot path.

use std::collections::BTreeSet;
use std::fs;
use std::path::Path;

use engine::bench::BENCH_FENS;
use engine::board::Board;
use engine::board::movegen::{GenMode, legal_moves};
use engine::types::{Color, Move};

const TARGET: usize = 512;
const MAX_PLIES: usize = 80;

const CURATED_FENS: &[&str] = &[
    "4k3/8/8/8/8/8/q7/R3K3 w - - 0 1",
    "rnb1kbnr/pppp1ppp/8/4p3/6Pq/5P2/PPPPP2P/RNBQKBNR w KQkq - 0 3",
    "4r2k/8/8/8/8/8/8/R3K3 w - - 0 1",
    "1r2k3/P7/8/8/8/8/8/4K3 w - - 0 1",
    "4k3/8/8/8/8/8/p7/1R2K3 b - - 0 1",
    "4k3/8/8/3pP3/8/8/8/4K3 w - d6 0 2",
    "4k3/8/8/4KPpr/8/8/8/8 w - g6 0 1",
    "4k3/8/8/8/8/8/4r3/4K3 w - - 0 1",
    "4k3/8/8/8/8/2b5/8/4K3 w - - 0 1",
    "r3k2r/p1ppqpb1/bn2pnp1/3PN3/1p2P3/2N2Q1p/PPPBBPPP/R3K2R w KQkq - 0 1",
    "r3kbnr/ppq2ppp/2n5/2ppp3/5Pb1/4PN2/PPPPB1PP/RNBQ1RK1 w kq - 0 7",
    "3r1rk1/2q2ppp/p1n2n2/1p6/3PN3/P1N1BP1b/1PP1B2b/R2QR2K w - - 2 20",
    "4B1k1/1b2pp1p/1q1p2p1/2rn4/3b4/P1N5/1PP2PPP/1R1QR1K1 b - - 0 18",
    "r5k1/1bp3p1/pp1p3b/4pr1P/1nP1N3/2NP4/PP3PBP/3R1RK1 w - - 0 21",
    "8/1p6/2P5/1P6/P7/5Kpk/8/8 b - - 0 44",
    "8/2P5/8/8/P7/5K1k/6p1/8 b - - 0 46",
    "8/8/8/2k4p/R6P/4K1P1/p7/1r6 b - - 7 61",
    "4k3/8/8/3pP3/8/8/K7/3r4 w - d6 0 2",
    "4k3/8/4p3/r2p3R/8/8/8/3RR2K w - - 0 1",
    "4k3/8/8/8/8/8/q6p/R3K2R w - - 0 1",
    "rr5k/8/8/8/8/8/8/1Q5K w - - 0 1",
    "1q5k/8/8/8/8/8/8/RR5K b - - 0 1",
    "8/8/4k3/3p4/1N6/8/8/4K3 w - - 0 1",
];

const MANDATORY_CAPTURES: &[(&str, &str)] = &[
    ("4k3/8/8/3pP3/8/8/8/4K3 w - d6 0 2", "e5d6"),
    ("1r2k3/P7/8/8/8/8/8/4K3 w - - 0 1", "a7b8n"),
    ("1r2k3/P7/8/8/8/8/8/4K3 w - - 0 1", "a7b8b"),
    ("1r2k3/P7/8/8/8/8/8/4K3 w - - 0 1", "a7b8r"),
    ("1r2k3/P7/8/8/8/8/8/4K3 w - - 0 1", "a7b8q"),
    ("4k3/8/8/8/8/8/p7/1R2K3 b - - 0 1", "a2b1n"),
    ("4k3/8/8/8/8/8/p7/1R2K3 b - - 0 1", "a2b1b"),
    ("4k3/8/8/8/8/8/p7/1R2K3 b - - 0 1", "a2b1r"),
    ("4k3/8/8/8/8/8/p7/1R2K3 b - - 0 1", "a2b1q"),
    (
        "r3kbnr/ppq2ppp/2n5/2ppp3/5Pb1/4PN2/PPPPB1PP/RNBQ1RK1 w kq - 0 7",
        "f4e5",
    ),
    (
        "3r1rk1/2q2ppp/p1n2n2/1p6/3PN3/P1N1BP1b/1PP1B2b/R2QR2K w - - 2 20",
        "e4f6",
    ),
    (
        "4B1k1/1b2pp1p/1q1p2p1/2rn4/3b4/P1N5/1PP2PPP/1R1QR1K1 b - - 0 18",
        "d4f2",
    ),
    (
        "r5k1/1bp3p1/pp1p3b/4pr1P/1nP1N3/2NP4/PP3PBP/3R1RK1 w - - 0 21",
        "e4d6",
    ),
    ("4k3/8/8/3pP3/8/8/K7/3r4 w - d6 0 2", "e5d6"),
    ("4k3/8/4p3/r2p3R/8/8/8/3RR2K w - - 0 1", "d1d5"),
    ("4k3/8/8/8/8/8/q6p/R3K2R w - - 0 1", "h1h2"),
    ("rr5k/8/8/8/8/8/8/1Q5K w - - 0 1", "b1b8"),
    ("1q5k/8/8/8/8/8/8/RR5K b - - 0 1", "b8b1"),
    ("8/8/4k3/3p4/1N6/8/8/4K3 w - - 0 1", "b4d5"),
];

#[derive(Clone)]
struct Capture {
    fen: String,
    mv: Move,
    side: Color,
    en_passant: bool,
    promotion: bool,
}

struct Rng(u64);

impl Rng {
    fn next(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9e37_79b9_7f4a_7c15);
        let mut value = self.0;
        value = (value ^ (value >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        value = (value ^ (value >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
        value ^ (value >> 31)
    }

    fn index(&mut self, bound: usize) -> usize {
        (self.next() % bound as u64) as usize
    }
}

fn record(
    board: &Board,
    fen: &str,
    captures: &mut Vec<Capture>,
    seen: &mut BTreeSet<(String, String)>,
) {
    for mv in legal_moves(board, GenMode::All).iter().copied() {
        if !mv.is_capture() {
            continue;
        }
        let key = (fen.to_owned(), mv.to_string());
        if seen.insert(key) {
            captures.push(Capture {
                fen: fen.to_owned(),
                mv,
                side: board.side_to_move,
                en_passant: mv.is_en_passant(),
                promotion: mv.promotion_kind().is_some(),
            });
        }
    }
}

fn shuffle<T>(values: &mut [T], rng: &mut Rng) {
    for index in (1..values.len()).rev() {
        let other = rng.index(index + 1);
        values.swap(index, other);
    }
}

fn main() {
    let output = std::env::args().nth(1).expect("usage: see_corpus OUTPUT");
    let mut rng = Rng(0x5ee5_c093_5eed_2027);
    let mut captures = Vec::new();
    let mut seen = BTreeSet::new();

    for fen in BENCH_FENS
        .iter()
        .copied()
        .chain(CURATED_FENS.iter().copied())
    {
        let board = Board::from_fen(fen).unwrap();
        record(&board, fen, &mut captures, &mut seen);
    }
    for (fen, uci) in MANDATORY_CAPTURES {
        let board = Board::from_fen(fen).unwrap();
        let mv = legal_moves(&board, GenMode::All)
            .iter()
            .copied()
            .find(|mv| mv.to_string() == *uci)
            .unwrap_or_else(|| panic!("mandatory capture {uci} is illegal in {fen}"));
        record(&board, fen, &mut captures, &mut seen);
        assert!(
            captures
                .iter()
                .any(|capture| capture.fen == *fen && capture.mv == mv)
        );
    }

    for fen in BENCH_FENS {
        let mut board = Board::from_fen(fen).unwrap();
        let mut history = vec![board.hash];
        for _ in 0..MAX_PLIES {
            let moves = legal_moves(&board, GenMode::All);
            if moves.is_empty() {
                break;
            }
            record(&board, &board.to_fen(), &mut captures, &mut seen);
            let mv = moves.as_slice()[rng.index(moves.len())];
            board = board.make_move(mv);
            if history.contains(&board.hash) {
                break;
            }
            history.push(board.hash);
        }
    }

    let mandatory_keys: BTreeSet<(String, String)> = MANDATORY_CAPTURES
        .iter()
        .map(|(fen, uci)| ((*fen).to_owned(), (*uci).to_owned()))
        .collect();
    let mut mandatory = Vec::new();
    let mut optional = Vec::new();
    for capture in captures.drain(..) {
        let key = (capture.fen.clone(), capture.mv.to_string());
        if mandatory_keys.contains(&key) {
            mandatory.push(capture);
        } else {
            optional.push(capture);
        }
    }
    assert_eq!(mandatory.len(), MANDATORY_CAPTURES.len());
    shuffle(&mut optional, &mut rng);
    optional.truncate(TARGET.saturating_sub(mandatory.len()));
    captures = mandatory;
    captures.extend(optional);
    shuffle(&mut captures, &mut rng);
    captures.sort_by(|left, right| left.fen.cmp(&right.fen).then(left.mv.0.cmp(&right.mv.0)));

    let white = captures
        .iter()
        .filter(|capture| capture.side == Color::White)
        .count();
    let black = captures.len() - white;
    let ep = captures.iter().filter(|capture| capture.en_passant).count();
    let promotions = captures.iter().filter(|capture| capture.promotion).count();
    assert_eq!(captures.len(), TARGET);
    assert!(white > 0 && black > 0);
    assert!(ep > 0 && promotions >= 8);

    let mut text = String::new();
    for capture in &captures {
        text.push_str(&capture.fen);
        text.push('\t');
        text.push_str(&capture.mv.to_string());
        text.push('\n');
    }
    let path = Path::new(&output);
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).unwrap();
    }
    fs::write(path, text).unwrap();
    println!(
        "wrote {} captures to {} (white={white}, black={black}, ep={ep}, promotions={promotions})",
        captures.len(),
        path.display()
    );
}
