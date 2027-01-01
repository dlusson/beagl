use std::cell::Cell;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) struct SeeStats {
    pub calls: u64,
    pub transitions: u64,
    pub recursive_states: u64,
    pub legal_attackers: u64,
    pub selected_options: u64,
    pub tied_states: u64,
    pub max_attackers_at_state: usize,
    pub promotion_branches: u64,
    pub promotion_mask: u8,
}

impl SeeStats {
    const fn new() -> Self {
        Self {
            calls: 0,
            transitions: 0,
            recursive_states: 0,
            legal_attackers: 0,
            selected_options: 0,
            tied_states: 0,
            max_attackers_at_state: 0,
            promotion_branches: 0,
            promotion_mask: 0,
        }
    }
}

thread_local! {
    static SEE_STATS: Cell<SeeStats> = const { Cell::new(SeeStats::new()) };
}

pub(super) fn reset_stats() {
    SEE_STATS.with(|stats| stats.set(SeeStats::new()));
}

pub(super) fn stats() -> SeeStats {
    SEE_STATS.with(Cell::get)
}

pub(super) fn record_stats(update: impl FnOnce(&mut SeeStats)) {
    SEE_STATS.with(|cell| {
        let mut stats = cell.get();
        update(&mut stats);
        cell.set(stats);
    });
}
