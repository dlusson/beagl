use std::sync::atomic::AtomicBool;
use std::time::{Duration, Instant};

use super::{
    SearchInfo, SearchLimit, SearchResult, TranspositionTable, search_with_callback,
    search_with_callback_at,
};
use crate::board::movegen::{GenMode, legal_moves};
use crate::eval::evaluate;
use crate::position::Position;
use crate::types::{DRAW_SCORE, Move, Score};

const BLACK_ASYMMETRIC_FEN: &str = "4k3/8/8/8/8/8/q7/R3K3 b - - 0 1";
const WHITE_ASYMMETRIC_FEN: &str = "4k3/8/8/8/8/8/8/R3K3 w - - 0 1";

#[derive(Debug)]
struct Report {
    depth: u32,
    seldepth: usize,
    score: Score,
    nodes: u64,
    time_ms: u64,
    nps: u64,
    pv: Vec<Move>,
}

fn record(reports: &mut Vec<Report>, info: SearchInfo<'_>) {
    reports.push(Report {
        depth: info.depth,
        seldepth: info.seldepth,
        score: info.score,
        nodes: info.nodes,
        time_ms: info.time_ms,
        nps: info.nps,
        pv: info.pv.to_vec(),
    });
}

fn position(fen: &str) -> Position {
    Position::from_uci(&format!("position fen {fen}")).unwrap()
}

fn assert_legal_fallback(position: &Position, result: &SearchResult) {
    assert!(!result.best_move.is_null());
    assert!(
        legal_moves(&position.board(), GenMode::All)
            .as_slice()
            .contains(&result.best_move)
    );
    assert_eq!(result.pv.as_slice(), &[result.best_move]);
}

fn assert_report_matches_result(report: &Report, result: &SearchResult) {
    assert_eq!(report.depth, result.depth);
    assert_eq!(report.seldepth, result.seldepth);
    assert_eq!(report.score, result.score);
    assert_eq!(report.nodes, result.nodes);
    assert_eq!(report.time_ms, result.time_ms);
    assert_eq!(report.nps, result.nps);
    assert_eq!(report.pv.as_slice(), result.pv.as_slice());
}

#[test]
fn pre_set_stop_reports_static_depth_zero_without_tt_writes() {
    let position = position(BLACK_ASYMMETRIC_FEN);
    let static_score = evaluate(&position.board());
    assert_ne!(static_score, DRAW_SCORE);
    let stop = AtomicBool::new(true);
    let mut tt = TranspositionTable::new(1);
    let before = tt.snapshot();
    let mut reports = Vec::new();

    let result = search_with_callback(&position, SearchLimit::Infinite, &stop, &mut tt, |info| {
        record(&mut reports, info)
    });

    assert_eq!(result.depth, 0);
    assert_eq!(result.nodes, 0);
    assert_eq!(result.score, static_score);
    assert_legal_fallback(&position, &result);
    assert_eq!(reports.len(), 1);
    assert_eq!(reports[0].depth, 0);
    assert_report_matches_result(&reports[0], &result);
    assert_eq!(tt.snapshot(), before);
}

#[test]
fn receipt_start_is_used_by_the_complete_search_path() {
    let position = position(BLACK_ASYMMETRIC_FEN);
    let static_score = evaluate(&position.board());
    assert_ne!(static_score, DRAW_SCORE);
    let stop = AtomicBool::new(false);
    let mut tt = TranspositionTable::new(1);
    let before = tt.snapshot();
    let mut reports = Vec::new();

    let result = search_with_callback_at(
        &position,
        SearchLimit::MoveTime(Duration::from_millis(50)),
        &stop,
        &mut tt,
        Instant::now() - Duration::from_millis(100),
        |info| record(&mut reports, info),
    );

    assert_eq!(result.depth, 0);
    assert_eq!(result.nodes, 0);
    assert_eq!(result.score, static_score);
    assert!(result.time_ms >= 100);
    assert_legal_fallback(&position, &result);
    assert_eq!(reports.len(), 1);
    assert_eq!(reports[0].depth, 0);
    assert_report_matches_result(&reports[0], &result);
    assert_eq!(tt.snapshot(), before);
}

#[test]
fn first_iteration_abort_reports_actual_nodes_without_tt_writes() {
    let position = position(WHITE_ASYMMETRIC_FEN);
    let static_score = evaluate(&position.board());
    assert_ne!(static_score, DRAW_SCORE);
    let stop = AtomicBool::new(false);
    let mut tt = TranspositionTable::new(1);
    let before = tt.snapshot();
    let mut reports = Vec::new();

    let result = search_with_callback(&position, SearchLimit::Nodes(1), &stop, &mut tt, |info| {
        record(&mut reports, info)
    });

    assert_eq!(result.depth, 0);
    assert_eq!(result.nodes, 1);
    assert_eq!(result.score, static_score);
    assert_legal_fallback(&position, &result);
    assert_eq!(reports.len(), 1);
    assert_eq!(reports[0].depth, 0);
    assert_eq!(reports[0].nodes, 1);
    assert_report_matches_result(&reports[0], &result);
    assert_eq!(tt.snapshot(), before);
}

#[test]
fn zero_depth_reports_preserve_terminal_and_root_draw_scores() {
    let cases = [
        ("7k/6Q1/6K1/8/8/8/8/8 b - - 0 1", Score::mated_at(0), 0),
        ("7k/5Q2/6K1/8/8/8/8/8 b - - 0 1", DRAW_SCORE, 0),
        ("4k3/8/8/8/8/8/8/R3K3 w - - 100 80", DRAW_SCORE, 1),
    ];

    for (fen, expected_score, expected_pv_len) in cases {
        let position = position(fen);
        if expected_pv_len == 1 {
            assert_ne!(evaluate(&position.board()), DRAW_SCORE);
        }
        let stop = AtomicBool::new(false);
        let mut tt = TranspositionTable::new(1);
        let before = tt.snapshot();
        let mut reports = Vec::new();

        let result =
            search_with_callback(&position, SearchLimit::Infinite, &stop, &mut tt, |info| {
                record(&mut reports, info)
            });

        assert_eq!(result.depth, 0, "{fen}");
        assert_eq!(result.nodes, 0, "{fen}");
        assert_eq!(result.score, expected_score, "{fen}");
        assert_eq!(result.pv.len(), expected_pv_len, "{fen}");
        assert_eq!(reports.len(), 1, "{fen}");
        assert_eq!(reports[0].depth, 0, "{fen}");
        assert_eq!(reports[0].score, expected_score, "{fen}");
        assert_eq!(reports[0].pv.len(), expected_pv_len, "{fen}");
        assert_report_matches_result(&reports[0], &result);
        assert_eq!(tt.snapshot(), before, "{fen}");
        if expected_pv_len == 0 {
            assert!(result.best_move.is_null(), "{fen}");
        } else {
            assert_legal_fallback(&position, &result);
        }
    }
}
