//! Pure Rust view-model logic for Coolview (zero GPUI or OS dependencies).

pub mod format;
pub mod process_list;
pub mod time_machine;

pub use format::{
    avatar_initials, compact_cpu_model, compact_disk_model, compact_freq_ghz, compact_gpu_model,
    compact_memory_label, compact_nic_model, format_bps, format_bytes, format_freq_mhz, format_pct,
    format_uptime,
};
pub use process_list::{
    HeatLevel, OrderFreezeState, ProcessQuery, ProcessRowViewModel, ProcessScopeFilter,
    ProcessSortColumn, ProcessViewMode, SortDirection, build_process_rows, cpu_heat_level,
    mem_heat_level,
};
pub use time_machine::{
    MetricKind, ScrubInspection, SeriesSample, TimeRange, build_dual_metric_series,
    build_metric_series, scrub_history_at_ratio,
};
