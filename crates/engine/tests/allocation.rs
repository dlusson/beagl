use std::alloc::{GlobalAlloc, Layout, System};
use std::hint::black_box;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

use engine::bench::BENCH_FENS;
use engine::board::Board;
use engine::board::movegen::{GenMode, legal_moves, perft};
use engine::eval::evaluate;
use engine::position::Position;
use engine::search::{SearchLimit, TranspositionTable, search, see_ge};

struct CountingAllocator;

static ALLOCATIONS: AtomicUsize = AtomicUsize::new(0);

// SAFETY: every allocation is forwarded to System with the identical layout;
// the atomic counter does not inspect or modify the returned memory.
unsafe impl GlobalAlloc for CountingAllocator {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        debug_assert!(layout.size() > 0);
        ALLOCATIONS.fetch_add(1, Ordering::Relaxed);
        // SAFETY: the caller upholds GlobalAlloc's layout contract and System
        // provides the allocation with this exact layout.
        unsafe { System.alloc(layout) }
    }

    unsafe fn dealloc(&self, pointer: *mut u8, layout: Layout) {
        debug_assert!(layout.size() > 0);
        // SAFETY: the caller provides a pointer from this allocator and the
        // same layout; forwarding both to System satisfies the contract.
        unsafe { System.dealloc(pointer, layout) }
    }
}

#[global_allocator]
static ALLOCATOR: CountingAllocator = CountingAllocator;

#[test]
fn board_movegen_eval_and_search_do_not_allocate() {
    let boards: Vec<Board> = BENCH_FENS
        .iter()
        .map(|fen| Board::from_fen(fen).unwrap())
        .collect();
    let positions: Vec<Position> = BENCH_FENS
        .iter()
        .take(4)
        .map(|fen| Position::from_uci(&format!("position fen {fen}")).unwrap())
        .collect();
    let see_cases: Vec<(Board, engine::types::Move)> = [
        ("4k3/8/8/3pP3/8/8/K7/3r4 w - d6 0 2", "e5d6"),
        ("4k3/8/4p3/r2p3R/8/8/8/3RR2K w - - 0 1", "d1d5"),
        ("8/8/4k3/3p4/1N6/8/8/4K3 w - - 0 1", "b4d5"),
        ("7k/8/8/8/8/8/p7/Rr5K w - - 0 1", "a1b1"),
        ("rR5k/P7/8/8/8/8/8/7K b - - 0 1", "a8b8"),
        ("rr5k/8/8/8/8/8/8/1Q5K w - - 0 1", "b1b8"),
        (
            "r3kbnr/ppq2ppp/2n5/2ppp3/5Pb1/4PN2/PPPPB1PP/RNBQ1RK1 w kq - 0 7",
            "f4e5",
        ),
    ]
    .into_iter()
    .map(|(fen, uci)| {
        let board = Board::from_fen(fen).unwrap();
        let mv = legal_moves(&board, GenMode::All)
            .iter()
            .copied()
            .find(|mv| mv.to_string() == uci)
            .unwrap();
        (board, mv)
    })
    .collect();
    let stop = AtomicBool::new(false);
    let mut tt = TranspositionTable::new(1);
    for board in &boards {
        black_box(legal_moves(board, GenMode::All).len());
        black_box(perft(board, 2));
    }
    for position in &positions {
        black_box(evaluate(&position.board()));
        black_box(search(position, SearchLimit::Depth(2), &stop, &mut tt));
    }
    for (board, mv) in &see_cases {
        black_box(see_ge(board, *mv, 0));
    }

    let before = ALLOCATIONS.load(Ordering::Relaxed);
    for board in &boards {
        black_box(legal_moves(board, GenMode::All).len());
        black_box(legal_moves(board, GenMode::Captures).len());
        black_box(legal_moves(board, GenMode::Quiets).len());
        black_box(perft(board, 2));
    }
    for position in &positions {
        black_box(evaluate(&position.board()));
        black_box(search(position, SearchLimit::Depth(2), &stop, &mut tt));
    }
    for (board, mv) in &see_cases {
        for threshold in [i32::MIN, 0, i32::MAX] {
            black_box(see_ge(board, *mv, threshold));
        }
    }
    let after = ALLOCATIONS.load(Ordering::Relaxed);
    assert_eq!(
        after - before,
        0,
        "hot path allocated {} times",
        after - before
    );
}
