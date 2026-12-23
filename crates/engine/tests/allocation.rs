use std::alloc::{GlobalAlloc, Layout, System};
use std::hint::black_box;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

use engine::bench::BENCH_FENS;
use engine::board::Board;
use engine::board::movegen::{GenMode, legal_moves, perft};
use engine::eval::evaluate;
use engine::position::Position;
use engine::search::{SearchLimit, TranspositionTable, search};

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
    let after = ALLOCATIONS.load(Ordering::Relaxed);
    assert_eq!(
        after - before,
        0,
        "hot path allocated {} times",
        after - before
    );
}
