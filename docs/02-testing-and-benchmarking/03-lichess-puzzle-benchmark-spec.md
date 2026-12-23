# 03 — Lichess Puzzle Benchmark Specification (`crates/bench`)

The Lichess Puzzle Database (6M+ rated puzzles, CC0, analyzed by Stockfish NNUE) is our **tactical microscope**. While `fastchess` SPRT tells us *if* the engine got stronger, `crates/bench` tells us *what* it got better or worse at—in seconds, with deterministic fixed-node budgets.

---

## 1. Lichess Puzzle CSV Schema & Crucial Parsing Rule

Source: `https://database.lichess.org/lichess_db_puzzle.csv.zst`

Columns:
```text
PuzzleId,FEN,Moves,Rating,RatingDeviation,Popularity,NbPlays,Themes,GameUrl,OpeningTags
```

Example row:
```text
00sHx,q3k1nr/1pp1nQpp/3p4/1P2p3/4P3/B1PP1b2/B5PP/5K2 b k - 0 17,e8d7 a2e6 d7d8 f7f8,1760,80,83,72,mate mateIn2 middlegame short,https://lichess.org/...,
```

### CRITICAL PARSING RULE (Off-by-One Trap!)
- `FEN` is the position **BEFORE** the opponent's last move (`Moves[0]`).
- You **MUST** apply `Moves[0]` first!
- The engine's turn to solve begins at `Moves[1]`.
- Odd indices (`Moves[1], Moves[3], Moves[5]...`) are the **expected engine moves**.
- Even indices (`Moves[2], Moves[4], ...`) are the **forced opponent replies** fed back into the engine.

---

## 2. Anti-Leakage Dataset Splitting (Mandatory Before Step 5!)

Freeze three strictly disjoint benchmark sets right at Step 0/1 using a deterministic seed and **never modify them afterward**:

| Suite | File | Size | Sampling Rule | Trigger |
| :--- | :--- | :--- | :--- | :--- |
| **Smoke** | `crates/bench/fixtures/smoke_100.csv` | 100 puzzles | 10 per rating bracket (1000–3000+), `RD <= 80`, `Popularity >= 80` | Every CI push |
| **Standard (Dev)** | `data/puzzles/dev_5500.csv` | 5,500 puzzles | 500 per 200-Elo bracket (`1000..1199` up to `3000+`, 11 brackets) | Major PRs & Milestones |
| **Hidden Test** | `data/puzzles/test_5500.csv` | 5,500 puzzles | Disjoint `PuzzleId`s & disjoint Zobrist hashes from Dev | Major Releases Only |

**Strict Anti-Leakage Contract for Step 5 (NNUE Training):**
- Build a Zobrist hash set of all positions appearing in `smoke_100`, `dev_5500`, and `test_5500` (including the start FEN and every ply along the solution line!).
- `crates/datagen` MUST filter out any training position whose Zobrist hash matches that blocklist!

---

## 3. Scoring Logic & Metrics

For each puzzle, communicate with the engine via standard UCI (`ucinewgame` -> `position fen <FEN> moves <m0> ...` -> `go nodes <N>`):

1. **First-Move Accuracy (`first_move_acc`):** Did the engine's returned move match `Moves[1]` (or deliver an alternative immediate checkmate)?
2. **Full-Solution Accuracy (`full_solve_acc`):** Did the engine find *every* required move (`Moves[1], Moves[3], ...`) through the end of the puzzle?
3. **Per-Move Decision Accuracy (`move_acc`):** Total correct engine plies divided by total tested engine plies.

### Alternative Checkmate Rule (Matches Lichess Behavior)
If the engine returns a move `m != expected_move`, check (using `shakmaty` inside `crates/bench`) whether playing `m` results in **immediate checkmate** (`pos.is_checkmate()`). If yes, count it as **CORRECT**!

*(Note: Clear TT via `ucinewgame` between puzzles so earlier puzzles cannot influence later ones. Keep TT warm across plies of the SAME puzzle, just like a real game!)*

---

## 4. Reporting Dimensions

`crates/bench` must compute and export three breakdowns in JSON + Markdown:

1. **By Rating Bracket** (`1000-1199`, `1200-1399`, ..., `2800-2999`, `3000+`).
2. **By Tactical Theme** (parsed from space-separated `Themes` column):
   - Core tracked themes: `fork`, `pin`, `skewer`, `discoveredAttack`, `sacrifice`, `quietMove`, `defensiveMove`, `zugzwang`, `endgame`, `mateIn1`, `mateIn2`, `mateIn3`, `mateIn4`, `mateIn5`, `promotion`, `trappedPiece`.
3. **By Computational Budget Sweep** (for milestone releases):
   - Fixed nodes: `1_000`, `10_000`, `100_000`, `1_000_000` (isolates search efficiency from raw NPS).
   - Fixed movetime: `10ms`, `100ms` (measures practical speed *times* search efficiency).

---

## 5. CLI Interface Specification (`crates/bench`)

```bash
# 1. Build frozen dev/test suites once from Lichess zst archive
cargo run --release -p bench -- build-suites   --input data/lichess_db_puzzle.csv.zst   --out-dir data/puzzles   --seed 42

# 2. Run benchmark against any UCI engine binary
cargo run --release -p bench -- run   --engine ./target/release/engine   --suite crates/bench/fixtures/smoke_100.csv   --nodes 50000   --threads 4   --hash 16   --output results/candidate.json

# 3. Diff two runs and print a Markdown PR table (including newly solved & regressed PuzzleIds!)
cargo run --release -p bench -- diff   --base results/main.json   --candidate results/candidate.json   --markdown > pr_report.md
```

### Multi-Worker Parallelism inside `crates/bench`
Spawn `T` independent OS child processes of the UCI engine (each pinned to `Threads=1`), feeding puzzles from a shared queue. That way 5,500 puzzles at `50,000` nodes/move finishes in **~15–45 seconds** on an 8-core machine!

---

## 6. Output JSON Schema

```json
{
  "engine_name": "rust-chess",
  "git_sha": "a1b2c3d",
  "timestamp_utc": "2026-12-23T16:00:00Z",
  "suite": "dev_5500",
  "budget": { "type": "nodes", "value": 100000 },
  "summary": {
    "total_puzzles": 5500,
    "first_move_acc": 0.784,
    "full_solve_acc": 0.712,
    "move_acc": 0.819,
    "avg_nps": 4850000,
    "total_wall_ms": 42150
  },
  "by_bracket": { "1000-1199": { "solved": 499, "total": 500 } },
  "by_theme": { "quietMove": { "solved": 310, "total": 520 } },
  "puzzle_results": { "00sHx": true, "00sJ9": false }
}
```
