# 01 — Testing Pyramid, Debug Invariants & Determinism Contract

In a vibe-coded chess engine, **tests are not an afterthought—they are the steering wheel**. Without them, an AI agent can introduce a subtle bug that compiles cleanly and costs 200 Elo.

---

## 1. The 6-Layer Testing Pyramid

```text
                /\
               /L6\   LTC SPRT & Gauntlet Matches (Local / OpenBench)
              /----\
             /  L5  \  STC SPRT via fastchess (Every functional PR)
            /--------\
           /    L4    \ Lichess Puzzle Suite (Brackets + Themes + Fixed Nodes)
          /------------\
         /      L3      \ Determinism `bench` + UCI `--compliance`
        /----------------\
       /        L2        \ Perft Suite + 10k-Game `shakmaty` Oracle Fuzzing
      /--------------------\
     /          L1          \ Unit Tests + Mandatory Debug-Mode Invariants
    /________________________\
```

---

## 2. Layer-by-Layer Specification

### Layer 1: Unit Tests & Debug-Mode Invariants (`cargo test`)
Every module must ship focused unit tests covering tricky edge cases:
- **Board / Movegen:** En passant horizontal pin, castling through check, castling rights lost when rook is captured, double check only allowing king moves, all 4 underpromotions, FEN round-trip.
- **Search:** Forced Mate-in-1 / 2 / 3, stalemate avoidance, 50-move draw vs. checkmate on move 100 priority, 2-fold search repetition vs. 3-fold game repetition, TT mate-score ply normalization.
- **Eval / NNUE:** Mirroring symmetry (`eval(pos) == eval(color_flipped(pos))`), scalar vs. SIMD bit-for-bit equality, incremental accumulator vs. full refresh equality.

**Mandatory `#[cfg(debug_assertions)]` checks inside `Board::make_move`:**
```rust
#[cfg(debug_assertions)]
pub fn verify_invariants(&self) {
    // 1. Pairwise disjoint piece bitboards
    let mut union = Bitboard::EMPTY;
    for &bb in &self.pieces {
        assert!((union & bb).is_empty(), "Overlapping piece bitboards");
        union |= bb;
    }
    // 2. Color bitboards disjoint and cover all pieces
    assert!((self.colors[0] & self.colors[1]).is_empty(), "Overlapping colors");
    assert_eq!(self.colors[0] | self.colors[1], union, "Color/piece mismatch");
    // 3. Exactly one king per side
    assert_eq!((self.pieces[PieceType::King as usize] & self.colors[0]).count(), 1);
    assert_eq!((self.pieces[PieceType::King as usize] & self.colors[1]).count(), 1);
    // 4. Mailbox matches bitboards on all 64 squares
    for sq in 0..64 {
        assert_eq!(self.mailbox[sq], self.piece_on_from_bitboards(Square(sq as u8)));
    }
    // 5. Incremental Zobrist hash equals fresh recomputation
    assert_eq!(self.hash, self.compute_hash_from_scratch(), "Zobrist hash desync");
}
```

### Layer 2: Perft & `shakmaty` Oracle Fuzzing
- **Perft:** Standard 6 positions (Startpos, Kiwipete, Pos 3–6) verified to exact node counts.
- **Oracle Fuzzing:** Play 10,000 random games comparing every legal move against `shakmaty::Chess` (in `[dev-dependencies]` only). Because this runs in debug mode, `verify_invariants()` runs on ~500,000+ positions automatically!

### Layer 3: The `bench` Determinism Contract & UCI Compliance
- **`bench` command:** Searches 40 fixed positions at fixed depth (e.g., depth 10–12) with `Threads=1`, clearing TT between positions, printing `<nodes> nodes <nps> nps`.
  - **Rule for refactors / SIMD / speedups:** `nodes` MUST match `main` to the **exact single node** (`diff == 0`). If node count changes by even 1 node on a "refactor" PR, you accidentally changed search behavior—stop and find out why!
- **UCI Compliance:** Run `./scripts/compliance.sh ./target/release/engine` on every PR touching UCI or search. The wrapper requires exit 0, exactly 40 Passed lines, zero Failed lines, and one success marker; fastchess's exit status alone is insufficient.

### Layer 4: Lichess Puzzle Benchmark (`crates/bench`)
- Fast tactical diagnostic tool (see `03-lichess-puzzle-benchmark-spec.md`).
- Runs in CI on fixed node budgets (`smoke_100` on every commit, `standard_5500` on major PRs).
- Reveals *where* the engine improved or regressed by rating bracket and tactical theme (`fork`, `pin`, `quietMove`, `mateIn3`, `defensiveMove`, `zugzwang`).

### Layer 5 & 6: SPRT & Gauntlet Matches (`fastchess`)
- The **only** ground-truth measure of actual playing strength (see `02-sprt-and-fastchess-guide.md`).
- Run locally (or on dedicated worker hardware), never on noisy shared GitHub Actions vCPUs for timed matches.

---

## 3. Allocation-Free Hot-Path Test (Bonus Guardrail)

Add a simple test in `crates/engine/tests/no_alloc.rs` using a custom `#[global_allocator]` counting allocations:
1. Initialize `Board` and `Searcher` (allocations allowed during startup/TT creation).
2. Reset allocation counter to `0`.
3. Run `searcher.search(&board, depth = 7)`.
4. `assert_eq!(ALLOC_COUNT.load(Ordering::Relaxed), 0, "Heap allocation detected in search hot path!");`

This single 30-line test permanently guarantees no AI agent ever sneaks a `Vec` or `format!` into your search loop!
