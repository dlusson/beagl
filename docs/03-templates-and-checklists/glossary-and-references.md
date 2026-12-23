# Glossary & Essential Reference Library

## 1. Chess Programming Glossary (Quick Reference for Junior Engineers)

| Term | Meaning |
| :--- | :--- |
| **Bitboard** | A 64-bit integer (`u64`) where each bit represents one square (`A1=bit 0 .. H8=bit 63`). Enables parallel board logic in single CPU instructions. |
| **Magic Bitboards** | Perfect-hashing trick multiplying `(occupancy & mask) * magic >> shift` to look up sliding piece (bishop/rook) attacks in $O(1)$ time. |
| **Copy-Make** | Making a move by copying the compact `Board` struct on the stack rather than writing complex `unmake_move` undo logic. |
| **Perft** | "Performance Test": counts all leaf nodes at depth $D$ from a FEN. Gold-standard mathematical proof that move generation is 100% bug-free. |
| **Zobrist Hashing** | XORing precomputed random 64-bit integers for every piece-square, side, castling right, and ep file so board hashes update incrementally in $O(1)$. |
| **Negamax / PVS** | Symmetric formulation of Minimax (`score = -negamax(...)`) paired with Principal Variation Search (zero-window searches for non-PV moves). |
| **QSearch (Quiescence)** | Capture-only search run at `depth == 0` so static evaluation doesn't misjudge mid-trade tactical chaos (horizon effect). |
| **SEE** | Static Exchange Evaluation: simulates repeated captures on a single square to predict whether a capture wins or loses material. |
| **TT (Transposition Table)** | Fixed-size hash table caching previously searched positions (`best_move`, `depth`, `score`, `flag`) to avoid re-searching transpositions. |
| **PeSTO** | Public-domain tapered Middlegame + Endgame Piece-Square Tables; the cleanest strong classical evaluation baseline. |
| **NMP (Null Move Pruning)** | Passing your turn (`null move`) and searching shallower; if the opponent STILL can't beat `beta`, your position is so good you can prune immediately. |
| **RFP (Reverse Futility Pruning)** | If `static_eval - margin >= beta` at shallow depth, prune before searching any moves. |
| **LMR (Late Move Reductions)** | Searching moves ordered late in the move list at reduced depth first, re-searching at full depth only if they surprisingly beat `alpha`. |
| **LMP (Late Move Pruning)** | Skipping quiet moves entirely at shallow depths once $N$ quiet moves have already been tried. |
| **NNUE** | Efficiently Updatable Neural Network: a sparse piece-square neural net whose first hidden layer updates incrementally on every move. |
| **SCReLU** | Squared Clipped ReLU: $	ext{clamp}(x, 0, Q_A)^2$. Modern standard activation for NNUE. |
| **Finny Table** | Per-king-bucket accumulator cache that computes diffs instead of full refreshes when a king crosses a bucket boundary. |
| **Lazy SMP** | Running multiple search threads independently sharing only the lockless Transposition Table. |
| **SPSA** | Gradient-free stochastic optimizer that tunes dozens of search constants simultaneously via self-play matches. |
| **SPRT** | Sequential Probability Ratio Test: stops an engine match as soon as statistical significance (`H0` or `H1`) is reached. |
| **UHO Book** | Unbalanced Human Openings: slightly biased starting FENs played with reversed colors to prevent high-Elo draw death in testing. |
| **Syzygy** | Compact endgame tablebases providing exact WDL (Win/Draw/Loss) and DTZ (Distance to Zeroing) for $\le 7$ pieces. |

---

## 2. Essential Open-Source Reference Repositories

- **Viridithas (Rust, SOTA reference):** `https://github.com/cosmobobak/viridithas`
- **Akimbo (Rust, ultra-clean NNUE engine):** `https://github.com/jw1912/akimbo`
- **Bullet (Rust NNUE trainer):** `https://github.com/jw1912/bullet`
- **Fastchess (SPRT match runner & UCI compliance):** `https://github.com/Disservin/fastchess`
- **Shakmaty (Rust chess rules oracle & Syzygy):** `https://github.com/niklasf/shakmaty`
- **Stockfish (C++ reference):** `https://github.com/official-stockfish/Stockfish`
- **OpenBench (Distributed SPRT & SPSA):** `https://github.com/AndyGrant/OpenBench`
- **Chess Programming Wiki:** `https://www.chessprogramming.org/`
- **Lichess Open Databases:** `https://database.lichess.org/`

---

## 3. Research Paper Discovery Portals (For Step 7)

| Portal | URL | Best For |
| :--- | :--- | :--- |
| **arXiv (`cs.AI`, `cs.GT`, `cs.LG`)** | `https://arxiv.org/` | Fresh preprints + free API for weekly automation |
| **OpenAlex** | `https://openalex.org/` | Free bibliographic graph API for automated digest scripts |
| **Semantic Scholar** | `https://www.semanticscholar.org/` | Citation graphs & AI-recommended related papers |
| **Google Scholar** | `https://scholar.google.com/` | Broadest search + keyword email alerts |
| **Connected Papers** | `https://www.connectedpapers.com/` | Visual neighborhood of related prior work |
