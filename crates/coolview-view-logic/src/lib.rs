//! Pure Rust view-model logic for Coolview (zero GPUI or OS dependencies).

pub mod format;
pub mod process_list;
pub mod time_machine;

pub use format::{
    avatar_initials, format_bps, format_bytes, format_freq_mhz, format_pct, format_uptime,
};
pub use process_list::{
    HeatLevel, OrderFreezeState, ProcessQuery, ProcessRowViewModel, ProcessScopeFilter,
    ProcessSortColumn, ProcessViewMode, SortDirection, build_process_rows, cpu_heat_level,
    mem_heat_level,
};
pub use time_machine::{
    MetricKind, ScrubInspection, SeriesSample, TimeRange, build_metric_series,
    scrub_history_at_ratio,
};
