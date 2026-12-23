# Step 1 — Board Representation, Bitboards & Legal Move Generation

> **Goal:** Build a rock-solid, zero-allocation, bug-free chess rules engine using bitboards, Magic Bitboards, and Copy-Make, mathematically verified against Perft and `shakmaty`.
> **Target Elo:** N/A (Correctness & speed foundation; aim for >= 40M–100M Perft leaf nodes/sec in release mode)

---

## 1. Core Types (`crates/engine/src/types/`)

### 1.1 Square (`Square(u8)`)
- Little-Endian Rank-File mapping (LERF): `A1 = 0, B1 = 1, ..., H1 = 7, A2 = 8, ..., H8 = 63`.
- Helper methods: `rank() -> u8` (`sq >> 3`), `file() -> u8` (`sq & 7`), `flip_rank()` (`sq ^ 56`), `to_bb() -> Bitboard` (`Bitboard(1u64 << sq)`).

### 1.2 Bitboard (`Bitboard(u64)`)
- Wrapper struct `#[derive(Copy, Clone, Debug, Default, PartialEq, Eq)] pub struct Bitboard(pub u64);`
- Implement bitwise operators (`BitOr`, `BitAnd`, `BitXor`, `Not`, assign variants).
- Hot operations:
  - `pop_lsb(&mut self) -> Square` using `trailing_zeros()` and `self.0 &= self.0 - 1;` (compiles to `TZCNT` + `BLSR`).
  - `count(&self) -> u32` using `count_ones()` (`POPCNT`).
  - `Iterator` yielding `Square` for clean, zero-cost loops (`for sq in bb { ... }`).

### 1.3 Packed 16-bit Move (`Move(u16)`)
Pack every chess move into exactly 2 bytes so move lists fit in L1 cache:

```text
Bits  0..5  (6 bits): from square (0..63)
Bits  6..11 (6 bits): to square   (0..63)
Bits 12..15 (4 bits): move flag
```

Recommended 4-bit flag encoding (standard Chess Programming Wiki scheme):
| Flag | Binary | Meaning |
| :--- | :--- | :--- |
| `0` | `0000` | Quiet move |
| `1` | `0001` | Double pawn push |
| `2` | `0010` | King-side castle |
| `3` | `0011` | Queen-side castle |
| `4` | `0100` | Capture |
| `5` | `0101` | En passant capture |
| `8..11` | `1000..1011` | Quiet promotions (N, B, R, Q) |
| `12..15` | `1100..1111` | Capture promotions (N, B, R, Q) |

- `Move::NULL = Move(0)` (`from == 0, to == 0, flag == 0`).
- Fast predicates: `is_capture()` -> `(flag & 0b0100) != 0`, `is_promotion()` -> `(flag & 0b1000) != 0`.
- `MoveList`: stack array `[Move; 256]` + `len: usize` (max legal moves in any reachable chess position is 218).

---

## 2. Board Representation (Copy-Make)

Keep `Board` `Copy + Clone` and compact (~128 bytes):

```rust
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub struct Board {
    pub pieces: [Bitboard; 6],      // Pawn, Knight, Bishop, Rook, Queen, King (48 bytes)
    pub colors: [Bitboard; 2],      // White, Black (16 bytes)
    pub mailbox: [Option<Piece>; 64], // Optional fast piece_on(sq) lookup (64 bytes, or use u8)
    pub side_to_move: Color,        // 1 byte
    pub castling_rights: u8,        // 4 bits: WK=1, WQ=2, BK=4, BQ=8
    pub ep_square: Option<Square>,  // 1 byte (niche optimized if NonZero/enum)
    pub halfmove_clock: u8,         // 50-move counter (resets on pawn move or capture)
    pub fullmove_number: u16,
    pub hash: u64,                  // Incremental Zobrist hash
}
```

**Why include a 64-byte mailbox alongside bitboards?**
- `piece_on(sq)` becomes an $O(1)$ array load instead of looping through 6 piece bitboards.
- Huge speedup in `make_move`, capture detection, SEE, and NNUE feature indexing!

### Castling Rights Trick (Eliminates Branching)
Precompute a `[u8; 64]` mask table (`CASTLING_MASK`):
- `A1`: `!WQ`, `E1`: `!(WK | WQ)`, `H1`: `!WK`
- `A8`: `!BQ`, `E8`: `!(BK | BQ)`, `H8`: `!BK`
- All other squares: `0xFF`
On *every* move (from `from` to `to`), simply do:
```rust
self.castling_rights &= CASTLING_MASK[from] & CASTLING_MASK[to];
```
This automatically handles king moves, rook moves, AND rook captures on their home squares with zero `if` branches!

---

## 3. Attack Tables & Magic Bitboards (`board/attacks.rs`)

- **Leaper attacks (Pawn, Knight, King):** Precomputed at compile time (`const` arrays) — mask A-file/H-file wraps carefully (`!FILE_A`, `!FILE_H`, `!FILE_AB`, `!FILE_GH`).
- **Sliding attacks (Bishop, Rook, Queen):** Implement **Plain Magic Bitboards** (or Fixed-Shift / PEXT Magics):
  - Precompute magic numbers (or use well-known verified constants) and populate attack tables once via `OnceLock` (or `build.rs` / `const`).
  - Lookup is 4 instructions: `let idx = ((occ & mask).wrapping_mul(magic)) >> shift; table[offset + idx]`.
  - Queen attacks = `bishop_attacks(sq, occ) | rook_attacks(sq, occ)`.

---

## 4. Legal Move Generation (`board/movegen.rs`)

Two clean options—choose **Direct Legal Move Generation** (or Pseudo-Legal with strict legality filtering):
- **Option A (Recommended for clean speed):** Compute `checkers` (enemy pieces attacking our king) and `pinned` (our pieces pinned to our king) up front:
  - If `checkers.count() >= 2` (double check): **only king moves** are legal.
  - If `checkers.count() == 1`: non-king moves must either capture the checker or block the ray (`between_bb(king_sq, checker_sq)`).
  - Pinned pieces can only move along their pin ray (`line_bb(king_sq, piece_sq)`).
  - En passant special check: temporarily remove *both* pawns and place capturing pawn on `ep_sq` to verify horizontal rook/queen pins don't expose the king.
  - Castling check: verify path squares are empty AND king origin, transit, and destination squares are not attacked.
- Support a const generic `const CAPTURES_ONLY: bool` (or `GenMode { All, Captures, Quiets }`) so Quiescence Search in Step 2 can generate tactical moves directly without wasting time on quiet moves!

---

## 5. Zobrist Hashing (`board/zobrist.rs`)

Generate deterministic 64-bit random keys using a fixed-seed `SplitMix64` / `xorshift64*` PRNG at compile time (`const`):
- `PIECE_KEYS: [[u64; 64]; 12]`
- `CASTLING_KEYS: [u64; 16]`
- `EP_FILE_KEYS: [u64; 8]` (only XOR when an ep square exists—or strictly when a legal ep capture exists; either is fine as long as `make_move` and `compute_hash_from_scratch` match 100%!)
- `SIDE_KEY: u64` (XOR when Black to move)

**Mandatory `debug_assert!` at end of `make_move`:**
```rust
debug_assert_eq!(self.hash, self.compute_hash_from_scratch(), "Zobrist hash mismatch!");
```

---

## 6. Verification & Perft Test Suite

### Mandatory Standard Perft Positions (Commit as `#[test]`s)

| Name | FEN | Depth | Exact Node Count |
| :--- | :--- | :--- | :--- |
| **Startpos** | `rnbqkbnr/pppppppp/8/8/8/8/PPPPPPPP/RNBQKBNR w KQkq - 0 1` | 5 / 6 | `4,865,609` / `119,060,324` |
| **Kiwipete** | `r3k2r/p1ppqpb1/bn2pnp1/3PN3/1p2P3/2N2Q1p/PPPBBPPP/R3K2R w KQkq - 0 1` | 4 / 5 | `4,085,603` / `193,690,690` |
| **Position 3** | `8/2p5/3p4/KP5r/1R3p1k/8/4P1P1/8 w - - 0 1` | 5 / 6 | `674,624` / `11,030,083` |
| **Position 4** | `r3k2r/Pppp1ppp/1b3nbN/nP6/BBP1P3/q4N2/Pp1P2PP/R2Q1RK1 w kq - 0 1` | 4 / 5 | `422,333` / `15,833,292` |
| **Position 5** | `rnbq1k1r/pp1Pbppp/2p5/8/2B5/8/PPP1NnPP/RNBQK2R w KQ - 1 8` | 4 / 5 | `2,103,487` / `89,941,194` |
| **Position 6** | `r4rk1/1pp1qppp/p1np1n2/2b1p1B1/2B1P1b1/P1NP1N2/1PP1QPPP/R4RK1 w - - 0 1` | 4 / 5 | `3,894,594` / `164,075,551` |

*(Run depths 4–5 in `cargo test` for speed; run depths 5–6 in `--release --ignored` tests.)*

### Oracle Fuzz Testing with `shakmaty` (`[dev-dependencies]` ONLY)
Write an integration test (`crates/engine/tests/shakmaty_fuzz.rs`):
1. Play **10,000 random games** (up to 200 plies each) using a deterministic seeded RNG.
2. On **every single ply**:
   - Convert your engine's legal moves to UCI strings and sort them.
   - Generate legal moves in `shakmaty::Chess`, convert to UCI strings, and sort them.
   - `assert_eq!(engine_moves, shakmaty_moves)` (include FEN on failure!).
   - Verify `is_check()`, FEN round-trip (`Board::from_fen(&board.to_fen()) == board`), and Zobrist hash parity.
3. Also fuzz **1,000 targeted tricky FENs** (en passant pins, underpromotions, castling rook captures).

---

## 7. Hard Exit Gate (Do Not Proceed to Step 2 Until All Pass)

- [ ] All 6 standard Perft positions match exact node counts at depth 5 (and depth 6 in release).
- [ ] `shakmaty` 10,000-game fuzz test passes with 0 mismatches in debug mode (all invariants active).
- [ ] Zero heap allocations inside `board/` and `movegen/` (verified by inspection / allocation counter test).
- [ ] `perft 6` on Startpos runs cleanly and fast (record baseline NPS).
