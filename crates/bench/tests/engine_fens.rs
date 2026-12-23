use bench::puzzle::parse_position;

#[test]
fn all_engine_bench_fens_are_valid_chess_positions() {
    for fen in engine::bench::BENCH_FENS {
        parse_position(fen).unwrap_or_else(|error| panic!("invalid bench FEN {fen}: {error}"));
    }
}
