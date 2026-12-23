# Step 4 — NNUE Architecture, Incremental Accumulators & SIMD

> **Goal:** Implement a clean, quantized, incrementally updated perspective NNUE in Rust—matching `jw1912/bullet`'s exact binary format—with SIMD acceleration and 100% debug-mode parity checks.
> **Target Elo:** 2900–3200 CCRL-equivalent (once trained in Step 5; typically +250 to +450 Elo over Step 3 PeSTO!)

---

## 1. Network Architecture (Gen 1)

Start deliberately simple and battle-tested—the exact canonical Bullet architecture:

$$	ext{(768} ightarrow H	ext{)} 	imes 2 ightarrow 1$$

- **Input Features (`768`):** `2 colors × 6 piece types × 64 squares`.
- **Two Perspectives (White & Black):**
  - Every board state maintains **two accumulators** of length `H` (`H = 256` for Gen 1; easily bumped to `512` or `768` later via a `const HIDDEN_SIZE: usize`).
  - From **White's perspective**, feature index is:
    `color_idx * 384 + piece_type * 64 + sq` (`color_idx`: White=0, Black=1).
  - From **Black's perspective**, mirror vertically (`sq ^ 56`) and swap colors (`color_idx ^ 1`):
    `(color_idx ^ 1) * 384 + piece_type * 64 + (sq ^ 56)`.
  - At evaluation time, feed `(us_accumulator, them_accumulator)` in that order (`us = side_to_move`). This guarantees exact color symmetry!
- **Activation Function — SCReLU (Squared Clipped ReLU):**
  $$	ext{SCReLU}(x) = 	ext{clamp}(x, 0, Q_A)^2$$
  SCReLU outperforms classic CReLU by +20–30 Elo at essentially the same inference cost!

---

## 2. Exact Bullet Quantization & Binary Layout

Match `jw1912/bullet`'s standard quantization constants so trained checkpoints load via zero-copy `include_bytes!`:

```rust
pub const INPUT_SIZE: usize = 768;
pub const HIDDEN_SIZE: usize = 256; // Scale up to 512/768 in Gen 2
pub const QA: i32 = 255;            // Feature layer quantization
pub const QB: i32 = 64;             // Output layer quantization
pub const SCALE: i32 = 400;         // Centipawn eval scale

#[repr(C, align(64))]
#[derive(Copy, Clone)]
pub struct Accumulator {
    pub vals: [i16; HIDDEN_SIZE],
}

#[repr(C, align(64))]
pub struct Network {
    pub feature_weights: [Accumulator; INPUT_SIZE], // Column-major: 768 x H (i16, quantized by QA)
    pub feature_bias: Accumulator,                  // Length H (i16, quantized by QA)
    pub output_weights: [i16; 2 * HIDDEN_SIZE],     // [us_weights (H), them_weights (H)] (i16, quantized by QB)
    pub output_bias: i16,                           // Quantized by QA * QB
}
```

### Exact Forward Pass Math (Scalar Reference)
```rust
#[inline]
fn screlu(x: i16) -> i32 {
    let y = i32::from(x).clamp(0, QA);
    y * y
}

pub fn evaluate(net: &Network, us: &Accumulator, them: &Accumulator) -> i16 {
    let mut output: i32 = 0;

    for (&val, &w) in us.vals.iter().zip(&net.output_weights[..HIDDEN_SIZE]) {
        output += screlu(val) * i32::from(w);
    }
    for (&val, &w) in them.vals.iter().zip(&net.output_weights[HIDDEN_SIZE..]) {
        output += screlu(val) * i32::from(w);
    }

    // Reduce quantization from QA * QA * QB to QA * QB
    output /= QA;
    output += i32::from(net.output_bias);

    // Scale to centipawns and remove QA * QB quantization
    output *= SCALE;
    output /= QA * QB;

    output.clamp(-MATE_BOUND + 1, MATE_BOUND - 1) as i16
}
```

**Overflow check:**
- `screlu(x)` max is `255 * 255 = 65_025`.
- Weight `w` (quantized by `QB=64`, clipped in `[-1.98, 1.98]` during AdamW) is at most `~128`.
- `65_025 * 128 ≈ 8.3M` per neuron; across `512` neurons max possible sum is ~4.2B (in practice weights are signed and sparse, well inside `i32`, though for `H >= 1024` use `i64` or SIMD `madd` trick—see Section 4!).

---

## 3. Incremental Accumulator Stack (`eval/nnue/accumulator.rs`)

Never copy the `Accumulator` inside `Board` (that would inflate `Board` from 128 bytes to 1,152+ bytes!). Instead, keep a **pre-allocated accumulator stack inside `Searcher`**:

```rust
pub struct AccumulatorStack {
    pub stack: Box<[[Accumulator; 2]; MAX_PLY + 4]>, // Allocated ONCE when Searcher starts
    pub idx: usize,
}
```

### Fused Update Kernels (Huge Speedup!)
Instead of copying the accumulator and then doing 2–4 separate loops, fuse copy + feature deltas into single-pass functions:
1. **Quiet Move (`add1_sub1`):** `dst[i] = src[i] + W[add1][i] - W[sub1][i]`
2. **Capture (`add1_sub2`):** `dst[i] = src[i] + W[add1][i] - W[sub1][i] - W[sub2][i]`
3. **Castling (`add2_sub2`):** `dst[i] = src[i] + W[k_to][i] + W[r_to][i] - W[k_from][i] - W[r_from][i]`
4. **En Passant (`add1_sub2`):** moving pawn from->to, remove enemy pawn on captured square.
5. **Promotions:** moving pawn removed on `from`, promoted piece added on `to` (+ optional captured piece removed on `to`).

### Mandatory Debug Parity Assertion
After **every single** incremental update in `#[cfg(debug_assertions)]`:
```rust
#[cfg(debug_assertions)]
{
    let fresh = AccumulatorPair::from_board(net, &child_board);
    debug_assert_eq!(acc_stack.current(), &fresh, "NNUE accumulator desync on move {:?}", mv);
}
```
This guarantees **zero** silent NNUE bugs across en passant, promotions, castling, and null moves!

*(Tip: For **lazy accumulator updates**, you don't even have to update the accumulator during `make_move` if the child node immediately hits a TT cutoff! Mark `dirty = true` on push and materialize only when `evaluate()` is actually called. Save lazy updates as a dedicated node-identical speed PR after basic incremental updates pass!)*

---

## 4. SIMD Acceleration (`eval/nnue/simd.rs`)

Once the scalar implementation passes all unit tests and matches Bullet's float evaluation, add SIMD as a **separate, strictly node-identical PR** (exact same `bench` node count, 3x–6x faster eval!).

### 4.1 Accumulator Updates
With `#[repr(C, align(64))]` and `HIDDEN_SIZE % 32 == 0`, LLVM auto-vectorizes `add1_sub1` / `add1_sub2` remarkably well under `-C target-cpu=native`. Verify the assembly with `cargo-show-asm` before hand-writing intrinsics!

### 4.2 SCReLU Output Dot Product (The AVX2 `madd` Trick)
In AVX2 (`i16` lanes, 16 elements per `__m256i`), `clamp(x, 0, 255)` fits in `i16`:
1. `v = _mm256_min_epi16(_mm256_max_epi16(acc, zero), qa_vec)` (clamped to `[0, 255]`)
2. Multiply `v * w` first (`_mm256_mullo_epi16(v, w)` — wait: `255 * 128 = 32_640` fits in `i16`! Verify `max(|w|) <= 128` via Bullet weight clipping, OR widen to `i32` if `QB` is larger).
3. Then `_mm256_madd_epi16(v_times_w, v)` computes pairwise `(v * w) * v` directly into **32-bit `i32` lanes** in a single instruction!
4. Sum across lanes and apply the exact same integer division as scalar.

**Verification rule:** Run a unit test comparing `simd::evaluate()` against `scalar::evaluate()` across 10,000 random positions and assert **bit-for-bit identical `i16` output**!

---

## 5. Embedding & Runtime Net Loading

- Embed the default network directly into the binary via `include_bytes!("../../../data/nets/default.nnue")` (wrapped in a `#[repr(C, align(64))]` wrapper struct so alignment is guaranteed—never transmute unaligned byte slices!).
- Optionally add a UCI option `EvalFile` so you can test new nets in `fastchess` without recompiling!

---

## 6. Hard Exit Gate (Do Not Proceed to Step 5/6 Until All Pass)

- [ ] Unit test: Loading a Bullet-exported dummy/starter `.bin` produces evaluation scores matching Bullet's Rust reference evaluator within ±1 cp across 1,000 FENs.
- [ ] `shakmaty` 10,000-game fuzz test passes in debug mode with **incremental == full refresh** accumulator assertion enabled on every ply.
- [ ] SIMD PR produces **exact same `bench` node count** as scalar NNUE with measurable NPS speedup.
- [ ] Classical HCE remains selectable via `--features classical` for head-to-head A/B benchmarking.
