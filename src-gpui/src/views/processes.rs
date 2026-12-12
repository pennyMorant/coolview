use std::collections::HashMap;
use std::time::{Duration, Instant};

use coolview_core::model::{
    ProcessEntry, ProcessIdentity, ProcessMemoryDetail, ProcessSignal, ProcessState,
};
use coolview_view_logic::{
    HeatLevel, OrderFreezeState, ProcessQuery, ProcessRowViewModel, ProcessScopeFilter,
    ProcessSortColumn, ProcessViewMode, SortDirection, avatar_initials, build_process_rows,
    format_bps, format_bytes, format_pct,
};
use gpui_kit::{
    Animation, AnimationExt, Context, FontWeight, Hsla, InteractiveElement, IntoElement,
    MouseButton, MouseDownEvent, ParentElement, Pixels, Point, Render, SharedString,
    StatefulInteractiveElement, Styled, Window, div, px,
};

use crate::state::TelemetryEntity;
use crate::theme::{SHAPE_LG, SHAPE_MD, SHAPE_SM, ThemePalette};
use crate::widgets::anim::{cubic_ease_out, exp_smooth};
use crate::widgets::micro_bar::{micro_bar, tri_segment_bar};
use crate::widgets::mini_sparkline::mini_sparkline;

const PROC_BAR_SETTLE_SECS: f32 = 0.240;
const PROC_BAR_TAU_SECS: f32 = 0.075;
const PROC_BAR_DEADBAND: f32 = 0.02;
const PROC_SETTLE_FRAME_MS: u64 = 33;
const PROC_SETTLE_MAX_FRAMES: usize = 6;

type ProcessCacheKey = (
    u64,
    ProcessViewMode,
    ProcessScopeFilter,
    ProcessSortColumn,
    SortDirection,
    String,
    bool,
);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum TableTier {
    /// `vw >= 1440.0`: 9 columns + cmdline preview + docked 344px inspector.
    Xl,
    /// `1080.0 <= vw < 1440.0`: 6 columns + side-by-side 308px inspector on select.
    L,
    /// `860.0 <= vw < 1080.0`: 4 columns + 300px right overlay drawer on select.
    M,
    /// `vw < 860.0`: 3 columns + 292px right overlay drawer on select + wrapping toolbar.
    S,
}

impl TableTier {
    fn from_width(vw: f32) -> Self {
        if vw >= 1440.0 {
            Self::Xl
        } else if vw >= 1080.0 {
            Self::L
        } else if vw >= 860.0 {
            Self::M
        } else {
            Self::S
        }
    }

    fn sidebar_offset_px(self) -> f32 {
        match self {
            Self::Xl => 248.0,
            Self::L => 234.0,
            Self::M => 204.0,
            Self::S => 76.0,
        }
    }

    fn inspector_width_px(self) -> f32 {
        match self {
            Self::Xl => 344.0,
            Self::L => 308.0,
            Self::M => 300.0,
            Self::S => 292.0,
        }
    }

    fn uses_overlay_inspector(self) -> bool {
        matches!(self, Self::M | Self::S)
    }
}

#[derive(Debug, Clone)]
struct ProcessRowMeta {
    user: String,
    state: ProcessState,
    nice: i32,
    threads: u32,
    cmdline: String,
    cgroup: Option<String>,
}

impl Default for ProcessRowMeta {
    fn default() -> Self {
        Self {
            user: "-".into(),
            state: ProcessState::Unknown,
            nice: 0,
            threads: 1,
            cmdline: String::new(),
            cgroup: None,
        }
    }
}

#[derive(Debug, Clone)]
struct ProcessContextMenu {
    id: ProcessIdentity,
    display_name: String,
    pid: u32,
    nice: i32,
    cgroup: Option<String>,
    position: Point<Pixels>,
}

pub struct ProcessesView {
    telemetry: TelemetryEntity,
    pub query: ProcessQuery,
    freeze_state: OrderFreezeState,
    context_menu: Option<ProcessContextMenu>,
    inspector_dismissed: bool,
    damped_cpu_bars: HashMap<ProcessIdentity, f32>,
    last_snapshot_ts: u64,
    snapshot_changed_at: Option<Instant>,
    last_anim_frame: Instant,
    cached_rows: Vec<ProcessRowViewModel>,
    cached_proc_meta: HashMap<ProcessIdentity, ProcessRowMeta>,
    cached_key: Option<ProcessCacheKey>,
    settle_task: Option<gpui_kit::Task<()>>,
}

impl ProcessesView {
    pub fn new(telemetry: TelemetryEntity) -> Self {
        Self {
            telemetry,
            query: ProcessQuery::default(),
            freeze_state: OrderFreezeState::default(),
            context_menu: None,
            inspector_dismissed: false,
            damped_cpu_bars: HashMap::new(),
            last_snapshot_ts: 0,
            snapshot_changed_at: None,
            last_anim_frame: Instant::now(),
            cached_rows: Vec::new(),
            cached_proc_meta: HashMap::new(),
            cached_key: None,
            settle_task: None,
        }
    }

    fn open_context_menu(&mut self, menu: ProcessContextMenu, cx: &mut Context<Self>) {
        let id = menu.id;
        self.context_menu = Some(menu);
        self.inspector_dismissed = false;
        self.telemetry.update(cx, |state, cx| {
            state.select_process(Some(id), cx);
            state.set_context_menu_freeze(true, cx);
        });
        cx.notify();
    }

    fn close_context_menu(&mut self, cx: &mut Context<Self>) {
        if self.context_menu.take().is_some() {
            self.telemetry.update(cx, |state, cx| {
                state.set_context_menu_freeze(false, cx);
            });
            cx.notify();
        }
    }

    fn dismiss_inspector(&mut self, cx: &mut Context<Self>) {
        self.inspector_dismissed = true;
        self.telemetry.update(cx, |state, cx| {
            state.select_process(None, cx);
        });
        cx.notify();
    }

    pub fn set_search(&mut self, text: String, cx: &mut Context<Self>) {
        self.query.search = text;
        cx.notify();
    }

    pub fn set_scope(&mut self, scope: ProcessScopeFilter, cx: &mut Context<Self>) {
        self.query.scope = scope;
        cx.notify();
    }

    fn toggle_sort(&mut self, col: ProcessSortColumn, cx: &mut Context<Self>) {
        if self.query.sort_by == col {
            self.query.sort_dir = match self.query.sort_dir {
                SortDirection::Desc => SortDirection::Asc,
                SortDirection::Asc => SortDirection::Desc,
            };
        } else {
            self.query.sort_by = col;
            self.query.sort_dir = SortDirection::Desc;
        }
        cx.notify();
    }

    fn heat_color(level: HeatLevel, theme: &ThemePalette, default_color: Hsla) -> Hsla {
        match level {
            HeatLevel::None | HeatLevel::Low => default_color,
            HeatLevel::Medium => theme.disk_amber,
            HeatLevel::High | HeatLevel::Critical => theme.status_critical,
        }
    }

    fn process_state_badge(
        state: ProcessState,
        theme: &ThemePalette,
    ) -> (&'static str, Hsla, Hsla) {
        match state {
            ProcessState::Running => ("运行", theme.status_healthy, theme.status_healthy_bg),
            ProcessState::Sleeping => ("休眠", theme.text_secondary, theme.surface_high),
            ProcessState::DiskSleep => ("磁盘", theme.status_warning, theme.warn_container),
            ProcessState::Stopped => ("暂停", theme.status_warning, theme.warn_container),
            ProcessState::Zombie => ("僵尸", theme.status_critical, theme.err_container),
            ProcessState::Idle => ("空闲", theme.text_muted, theme.surface_high),
            ProcessState::Unknown => ("未知", theme.text_muted, theme.surface_high),
        }
    }

    fn render_segmented_controls(
        &self,
        tier: TableTier,
        theme: &ThemePalette,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let view_modes = [
            (ProcessViewMode::AppGrouped, "应用"),
            (ProcessViewMode::Flat, "进程"),
            (ProcessViewMode::Tree, "树"),
        ];

        let scope_filters = [
            (ProcessScopeFilter::All, "全部"),
            (ProcessScopeFilter::DesktopApps, "应用"),
            (ProcessScopeFilter::SandboxAndContainers, "容器"),
        ];

        let current_mode = self.query.mode;
        let current_scope = self.query.scope;
        let menu_frozen = self.context_menu.is_some();
        let hover_bg = theme.row_hover;
        let last_mode_idx = view_modes.len().saturating_sub(1);
        let last_scope_idx = scope_filters.len().saturating_sub(1);

        let mode_segmented = div()
            .flex()
            .flex_row()
            .items_center()
            .rounded_full()
            .overflow_hidden()
            .bg(theme.surface_container)
            .border_1()
            .border_color(theme.outline_variant)
            .children(
                view_modes
                    .into_iter()
                    .enumerate()
                    .map(|(idx, (mode, label))| {
                        let active = current_mode == mode;
                        let mut seg = div()
                            .id(("proc-view-mode", idx))
                            .px(px(if tier == TableTier::S { 10.0 } else { 14.0 }))
                            .py(px(6.0))
                            .cursor_pointer()
                            .text_size(px(12.0))
                            .whitespace_nowrap()
                            .font_weight(if active {
                                FontWeight::SEMIBOLD
                            } else {
                                FontWeight::MEDIUM
                            })
                            .bg(if active {
                                theme.secondary_container
                            } else {
                                gpui_kit::hsla(0.0, 0.0, 0.0, 0.0)
                            })
                            .text_color(if active {
                                theme.on_secondary_container
                            } else {
                                theme.text_secondary
                            })
                            .on_click(cx.listener(move |this, _ev, _window, cx| {
                                this.query.mode = mode;
                                cx.notify();
                            }));

                        if !active {
                            seg = seg.hover(move |s| s.bg(hover_bg));
                        }
                        if idx < last_mode_idx {
                            seg = seg.border_r_1().border_color(theme.outline_variant);
                        }
                        seg.child(if active {
                            format!("✓ {label}")
                        } else {
                            label.to_string()
                        })
                    }),
            );

        let mut left_group = div()
            .flex()
            .flex_row()
            .items_center()
            .flex_wrap()
            .gap(px(8.0))
            .child(mode_segmented);

        if menu_frozen {
            left_group = left_group.child(
                div()
                    .px(px(10.0))
                    .py(px(5.0))
                    .rounded(px(SHAPE_SM))
                    .bg(theme.warn_container)
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap(px(6.0))
                    .text_size(px(11.0))
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(theme.status_warning)
                    .child(
                        div()
                            .w(px(6.0))
                            .h(px(6.0))
                            .rounded_full()
                            .bg(theme.status_warning),
                    )
                    .child("右键锁定排序"),
            );
        }

        let scope_segmented = div()
            .flex()
            .flex_row()
            .items_center()
            .rounded_full()
            .overflow_hidden()
            .bg(theme.surface_container)
            .border_1()
            .border_color(theme.outline_variant)
            .children(
                scope_filters
                    .into_iter()
                    .enumerate()
                    .map(|(idx, (scope, label))| {
                        let active = current_scope == scope;
                        let mut seg = div()
                            .id(("proc-scope-filter", idx))
                            .px(px(if tier == TableTier::S { 10.0 } else { 14.0 }))
                            .py(px(6.0))
                            .cursor_pointer()
                            .text_size(px(12.0))
                            .whitespace_nowrap()
                            .font_weight(if active {
                                FontWeight::SEMIBOLD
                            } else {
                                FontWeight::MEDIUM
                            })
                            .bg(if active {
                                theme.secondary_container
                            } else {
                                gpui_kit::hsla(0.0, 0.0, 0.0, 0.0)
                            })
                            .text_color(if active {
                                theme.on_secondary_container
                            } else {
                                theme.text_secondary
                            })
                            .on_click(cx.listener(move |this, _ev, _window, cx| {
                                this.query.scope = scope;
                                cx.notify();
                            }));

                        if !active {
                            seg = seg.hover(move |s| s.bg(hover_bg));
                        }
                        if idx < last_scope_idx {
                            seg = seg.border_r_1().border_color(theme.outline_variant);
                        }
                        seg.child(if active {
                            format!("✓ {label}")
                        } else {
                            label.to_string()
                        })
                    }),
            );

        div()
            .flex()
            .flex_row()
            .flex_wrap()
            .items_center()
            .justify_between()
            .gap(px(8.0))
            .child(left_group)
            .child(scope_segmented)
    }

    fn render_table_header(
        &self,
        tier: TableTier,
        theme: &ThemePalette,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let sort_indicator = |col: ProcessSortColumn| -> &'static str {
            if self.query.sort_by == col {
                match self.query.sort_dir {
                    SortDirection::Desc => " ↓",
                    SortDirection::Asc => " ↑",
                }
            } else {
                ""
            }
        };

        let mut header = div()
            .flex()
            .flex_row()
            .items_center()
            .gap(px(6.0))
            .px(px(12.0))
            .py(px(7.0))
            .rounded(px(SHAPE_MD))
            .bg(theme.surface_highest)
            .text_size(px(11.0))
            .font_weight(FontWeight::SEMIBOLD)
            .text_color(theme.text_secondary)
            .child(
                div()
                    .id("sort-name")
                    .flex_1()
                    .min_w_0()
                    .cursor_pointer()
                    .whitespace_nowrap()
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.toggle_sort(ProcessSortColumn::Name, cx);
                    }))
                    .child(format!(
                        "进程 / 应用{}",
                        sort_indicator(ProcessSortColumn::Name)
                    )),
            );

        if matches!(tier, TableTier::Xl | TableTier::L) {
            header = header.child(
                div()
                    .id("sort-pid")
                    .w(px(62.0))
                    .flex_shrink_0()
                    .cursor_pointer()
                    .whitespace_nowrap()
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.toggle_sort(ProcessSortColumn::Pid, cx);
                    }))
                    .child(format!("PID{}", sort_indicator(ProcessSortColumn::Pid))),
            );
        }

        if tier == TableTier::Xl {
            header = header
                .child(
                    div()
                        .w(px(74.0))
                        .flex_shrink_0()
                        .whitespace_nowrap()
                        .child("用户"),
                )
                .child(
                    div()
                        .w(px(54.0))
                        .flex_shrink_0()
                        .whitespace_nowrap()
                        .child("状态"),
                );
        }

        let cpu_w = match tier {
            TableTier::Xl => 82.0,
            TableTier::L | TableTier::M => 88.0,
            TableTier::S => 80.0,
        };
        let mem_w = match tier {
            TableTier::Xl => 94.0,
            TableTier::L | TableTier::M => 102.0,
            TableTier::S => 92.0,
        };

        header = header
            .child(
                div()
                    .id("sort-cpu")
                    .w(px(cpu_w))
                    .flex_shrink_0()
                    .cursor_pointer()
                    .whitespace_nowrap()
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.toggle_sort(ProcessSortColumn::Cpu, cx);
                    }))
                    .child(format!("CPU{}", sort_indicator(ProcessSortColumn::Cpu))),
            )
            .child(
                div()
                    .id("sort-mem")
                    .w(px(mem_w))
                    .flex_shrink_0()
                    .cursor_pointer()
                    .whitespace_nowrap()
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.toggle_sort(ProcessSortColumn::MemoryPrivate, cx);
                    }))
                    .child(format!(
                        "内存{}",
                        sort_indicator(ProcessSortColumn::MemoryPrivate)
                    )),
            );

        if matches!(tier, TableTier::Xl | TableTier::L) {
            header = header.child(
                div()
                    .id("sort-disk")
                    .w(px(84.0))
                    .flex_shrink_0()
                    .cursor_pointer()
                    .whitespace_nowrap()
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.toggle_sort(ProcessSortColumn::DiskIo, cx);
                    }))
                    .child(format!(
                        "磁盘 I/O{}",
                        sort_indicator(ProcessSortColumn::DiskIo)
                    )),
            );
        }

        if matches!(tier, TableTier::Xl | TableTier::L | TableTier::M) {
            header = header.child(
                div()
                    .id("sort-gpu")
                    .w(px(58.0))
                    .flex_shrink_0()
                    .cursor_pointer()
                    .whitespace_nowrap()
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.toggle_sort(ProcessSortColumn::Gpu, cx);
                    }))
                    .child(format!("GPU{}", sort_indicator(ProcessSortColumn::Gpu))),
            );
        }

        if tier == TableTier::Xl {
            header = header.child(
                div()
                    .w(px(44.0))
                    .flex_shrink_0()
                    .whitespace_nowrap()
                    .child("线程"),
            );
        }

        header
    }

    #[allow(clippy::too_many_arguments)]
    fn render_process_row(
        &self,
        idx: usize,
        row: &ProcessRowViewModel,
        meta: &ProcessRowMeta,
        tier: TableTier,
        damped_cpu_bar_ratio: f32,
        is_selected: bool,
        theme: &ThemePalette,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let identity = row.primary_id;
        let display_name_for_menu = row.display_name.clone();
        let nice = meta.nice;
        let cgroup = meta.cgroup.clone();
        let avatar_bg = theme.avatar_color(&row.display_name);
        let initials = row.avatar_initials.clone();
        let indent_px = (row.depth.min(5) as f32) * 14.0;

        let cpu_color = Self::heat_color(row.cpu_heat, theme, theme.cpu_blue);
        let mem_color = Self::heat_color(row.mem_heat, theme, theme.mem_violet);

        let subtitle = if tier == TableTier::Xl && !meta.cmdline.trim().is_empty() {
            meta.cmdline.clone()
        } else if row.child_count > 1 {
            format!("{} 个子进程 · PID {}", row.child_count, identity.pid)
        } else if matches!(tier, TableTier::M | TableTier::S) {
            format!("PID {} · {}", identity.pid, row.subtitle_tag)
        } else {
            row.subtitle_tag.clone()
        };

        let row_bg = if is_selected {
            theme.row_selected
        } else {
            gpui_kit::hsla(0.0, 0.0, 0.0, 0.0)
        };
        let hover_bg = theme.row_hover;

        let mut name_top = div()
            .flex()
            .flex_row()
            .items_center()
            .gap(px(6.0))
            .min_w_0()
            .child(
                div()
                    .text_size(px(13.0))
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(theme.text_primary)
                    .truncate()
                    .child(SharedString::from(row.display_name.clone())),
            );

        if matches!(tier, TableTier::Xl | TableTier::L) {
            name_top = name_top.child(
                div()
                    .flex_shrink_0()
                    .px(px(6.0))
                    .py(px(1.5))
                    .rounded(px(SHAPE_SM))
                    .bg(theme.surface_high)
                    .text_size(px(10.0))
                    .text_color(theme.text_muted)
                    .whitespace_nowrap()
                    .child(SharedString::from(row.origin.badge_label().to_string())),
            );
        }

        let mut row_el = div()
            .id(("proc-row", idx))
            .flex()
            .flex_row()
            .items_center()
            .gap(px(6.0))
            .px(px(12.0))
            .py(px(8.0))
            .rounded(px(SHAPE_MD))
            .bg(row_bg)
            .cursor_pointer()
            .hover(move |s| s.bg(hover_bg))
            .on_click(cx.listener(move |this, _ev, _window, cx| {
                this.inspector_dismissed = false;
                this.telemetry.update(cx, |state, cx| {
                    state.select_process(Some(identity), cx);
                });
            }))
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(move |this, ev: &MouseDownEvent, _window, cx| {
                    cx.stop_propagation();
                    this.open_context_menu(
                        ProcessContextMenu {
                            id: identity,
                            display_name: display_name_for_menu.clone(),
                            pid: identity.pid,
                            nice,
                            cgroup: cgroup.clone(),
                            position: ev.position,
                        },
                        cx,
                    );
                }),
            )
            // Name + Avatar + Origin Chip + Subtitle / Cmdline Preview
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap(px(10.0))
                    .pl(px(indent_px))
                    .child(
                        div()
                            .w(px(28.0))
                            .h(px(28.0))
                            .flex_shrink_0()
                            .rounded(px(SHAPE_SM))
                            .bg(avatar_bg)
                            .flex()
                            .items_center()
                            .justify_center()
                            .text_size(px(11.0))
                            .font_weight(FontWeight::BOLD)
                            .text_color(gpui_kit::hsla(0.0, 0.0, 1.0, 0.96))
                            .child(initials),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .flex()
                            .flex_col()
                            .gap(px(1.5))
                            .child(name_top)
                            .child(
                                div()
                                    .text_size(px(11.0))
                                    .text_color(theme.text_muted)
                                    .truncate()
                                    .child(SharedString::from(subtitle)),
                            ),
                    ),
            );

        if matches!(tier, TableTier::Xl | TableTier::L) {
            row_el = row_el.child(
                div()
                    .w(px(62.0))
                    .flex_shrink_0()
                    .text_size(px(12.0))
                    .text_color(theme.text_secondary)
                    .whitespace_nowrap()
                    .child(identity.pid.to_string()),
            );
        }

        if tier == TableTier::Xl {
            let (st_label, st_fg, st_bg) = Self::process_state_badge(meta.state, theme);
            row_el = row_el
                .child(
                    div()
                        .w(px(74.0))
                        .flex_shrink_0()
                        .text_size(px(11.5))
                        .text_color(theme.text_secondary)
                        .truncate()
                        .child(SharedString::from(meta.user.clone())),
                )
                .child(
                    div().w(px(54.0)).flex_shrink_0().child(
                        div()
                            .px(px(6.0))
                            .py(px(2.0))
                            .rounded(px(SHAPE_SM))
                            .bg(st_bg)
                            .text_size(px(10.0))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(st_fg)
                            .whitespace_nowrap()
                            .child(st_label),
                    ),
                );
        }

        let (cpu_w, cpu_bar_w) = match tier {
            TableTier::Xl => (82.0, 62.0),
            TableTier::L | TableTier::M => (88.0, 68.0),
            TableTier::S => (80.0, 60.0),
        };
        let (mem_w, mem_bar_w) = match tier {
            TableTier::Xl => (94.0, 72.0),
            TableTier::L | TableTier::M => (102.0, 78.0),
            TableTier::S => (92.0, 70.0),
        };

        // CPU% + 4px micro energy bar
        row_el = row_el
            .child(
                div()
                    .w(px(cpu_w))
                    .flex_shrink_0()
                    .flex()
                    .flex_col()
                    .gap(px(4.0))
                    .child(
                        div()
                            .text_size(px(12.0))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(theme.text_primary)
                            .whitespace_nowrap()
                            .child(format_pct(row.cpu_pct)),
                    )
                    .child(micro_bar(
                        damped_cpu_bar_ratio,
                        cpu_color,
                        theme.surface_highest,
                        cpu_bar_w,
                    )),
            )
            // Private Memory + 4px micro energy bar
            .child(
                div()
                    .w(px(mem_w))
                    .flex_shrink_0()
                    .flex()
                    .flex_col()
                    .gap(px(4.0))
                    .child(
                        div()
                            .text_size(px(12.0))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(theme.text_primary)
                            .whitespace_nowrap()
                            .child(format_bytes(row.mem_private_bytes)),
                    )
                    .child(micro_bar(
                        row.mem_bar_ratio,
                        mem_color,
                        theme.surface_highest,
                        mem_bar_w,
                    )),
            );

        if matches!(tier, TableTier::Xl | TableTier::L) {
            row_el = row_el.child(
                div()
                    .w(px(84.0))
                    .flex_shrink_0()
                    .text_size(px(12.0))
                    .text_color(theme.text_secondary)
                    .whitespace_nowrap()
                    .child(format_bps(row.disk_total_bps)),
            );
        }

        if matches!(tier, TableTier::Xl | TableTier::L | TableTier::M) {
            row_el = row_el.child(
                div()
                    .w(px(58.0))
                    .flex_shrink_0()
                    .text_size(px(12.0))
                    .text_color(if row.gpu_pct > 1.0 {
                        theme.gpu_emerald
                    } else {
                        theme.text_muted
                    })
                    .whitespace_nowrap()
                    .child(format_pct(row.gpu_pct)),
            );
        }

        if tier == TableTier::Xl {
            row_el = row_el.child(
                div()
                    .w(px(44.0))
                    .flex_shrink_0()
                    .text_size(px(12.0))
                    .text_color(theme.text_secondary)
                    .whitespace_nowrap()
                    .child(meta.threads.to_string()),
            );
        }

        row_el
    }

    #[allow(clippy::too_many_arguments)]
    fn render_floating_inspector(
        &self,
        entry: &ProcessEntry,
        detail: Option<&ProcessMemoryDetail>,
        sparkline_data: Vec<f32>,
        tier: TableTier,
        is_overlay: bool,
        theme: &ThemePalette,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let id = entry.id;
        let avatar_bg = theme.avatar_color(&entry.display_name);
        let initials = avatar_initials(&entry.display_name);

        let (private_b, shared_b, swap_b, pss_b, open_fds) = if let Some(d) = detail {
            (
                d.private_bytes,
                d.shared_bytes,
                d.swap_bytes,
                d.pss_bytes,
                d.open_fds,
            )
        } else {
            let shared_est = entry.mem_rss_bytes.saturating_sub(entry.mem_private_bytes);
            (
                entry.mem_private_bytes,
                shared_est,
                0,
                entry.mem_private_bytes + shared_est / 2,
                0,
            )
        };
        let total_mem = (private_b + shared_b + swap_b).max(1) as f32;
        let priv_ratio = private_b as f32 / total_mem;
        let shared_ratio = shared_b as f32 / total_mem;
        let swap_ratio = swap_b as f32 / total_mem;

        let cgroup_str = entry
            .cgroup_path
            .clone()
            .unwrap_or_else(|| "/user.slice/user-1000.slice/session.scope".into());
        let anim_key = ((id.pid as u64) << 32) ^ id.start_time_ticks;

        let card_bg = if is_overlay {
            theme.surface_high
        } else {
            theme.surface_container
        };
        let subcard_bg = if is_overlay {
            theme.surface_container
        } else {
            theme.surface_high
        };
        let hover_bg = theme.row_hover;

        let mut card = div()
            .id(("floating-inspector-card", anim_key))
            .w(px(tier.inspector_width_px()))
            .flex_shrink_0()
            .h_full()
            .bg(card_bg)
            .p(px(16.0))
            .flex()
            .flex_col()
            .gap(px(12.0));

        if is_overlay {
            card = card
                .absolute()
                .top(px(0.0))
                .right(px(0.0))
                .bottom(px(0.0))
                .rounded_l(px(SHAPE_LG))
                .shadow_lg()
                .on_click(|_ev, _window, cx| {
                    cx.stop_propagation();
                });
        } else {
            card = card.relative().rounded(px(SHAPE_LG));
        }

        let body = div()
            .id("inspector-body-scroll")
            .flex_1()
            .min_h_0()
            .overflow_y_scroll()
            .flex()
            .flex_col()
            .gap(px(10.0))
            // 30s per-process trend sparkline
            .child(
                div()
                    .p(px(12.0))
                    .rounded(px(SHAPE_MD))
                    .bg(subcard_bg)
                    .flex()
                    .flex_col()
                    .gap(px(6.0))
                    .child(
                        div()
                            .flex()
                            .flex_row()
                            .justify_between()
                            .text_size(px(11.0))
                            .child(
                                div()
                                    .text_color(theme.text_secondary)
                                    .child("近 30s CPU 趋势"),
                            )
                            .child(
                                div()
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(theme.cpu_blue)
                                    .child(format_pct(entry.cpu_pct)),
                            ),
                    )
                    .child(mini_sparkline(
                        sparkline_data,
                        100.0,
                        theme.cpu_blue,
                        theme.cpu_blue_fill,
                        48.0,
                    )),
            )
            // 3-color memory breakdown bar (Private / Shared / ZRAM·Swap)
            .child(
                div()
                    .p(px(12.0))
                    .rounded(px(SHAPE_MD))
                    .bg(subcard_bg)
                    .flex()
                    .flex_col()
                    .gap(px(8.0))
                    .child(
                        div()
                            .flex()
                            .flex_row()
                            .justify_between()
                            .text_size(px(11.0))
                            .child(
                                div()
                                    .text_color(theme.text_secondary)
                                    .child("精准内存构成 (smaps_rollup)"),
                            )
                            .child(
                                div()
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(theme.mem_violet)
                                    .child(format!("PSS {}", format_bytes(pss_b))),
                            ),
                    )
                    .child(tri_segment_bar(
                        priv_ratio,
                        shared_ratio,
                        swap_ratio,
                        theme.mem_violet,
                        theme.cpu_blue,
                        theme.zram_teal,
                        theme.surface_highest,
                    ))
                    .child(
                        div()
                            .flex()
                            .flex_row()
                            .justify_between()
                            .text_size(px(10.0))
                            .text_color(theme.text_muted)
                            .child(format!("独占 {}", format_bytes(private_b)))
                            .child(format!("共享 {}", format_bytes(shared_b)))
                            .child(format!("ZRAM/Swap {}", format_bytes(swap_b))),
                    ),
            )
            // cgroup v2 & runtime metadata
            .child(
                div()
                    .p(px(12.0))
                    .rounded(px(SHAPE_MD))
                    .bg(subcard_bg)
                    .flex()
                    .flex_col()
                    .gap(px(6.0))
                    .child(
                        div()
                            .text_size(px(11.0))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(theme.text_secondary)
                            .child("cgroup v2 单元路径"),
                    )
                    .child(
                        div()
                            .text_size(px(11.0))
                            .text_color(theme.text_muted)
                            .child(cgroup_str),
                    )
                    .child(
                        div()
                            .flex()
                            .flex_row()
                            .justify_between()
                            .pt(px(4.0))
                            .text_size(px(11.0))
                            .text_color(theme.text_secondary)
                            .child(format!("用户: {} · 线程: {}", entry.user, entry.threads))
                            .child(format!("句柄: {open_fds}")),
                    ),
            );

        card.child(
            // Header
            div()
                .flex()
                .flex_row()
                .items_center()
                .justify_between()
                .gap(px(10.0))
                .child(
                    div()
                        .flex()
                        .flex_row()
                        .items_center()
                        .gap(px(10.0))
                        .min_w_0()
                        .flex_1()
                        .child(
                            div()
                                .w(px(36.0))
                                .h(px(36.0))
                                .flex_shrink_0()
                                .rounded(px(SHAPE_MD))
                                .bg(avatar_bg)
                                .flex()
                                .items_center()
                                .justify_center()
                                .text_size(px(13.0))
                                .font_weight(FontWeight::BOLD)
                                .text_color(gpui_kit::hsla(0.0, 0.0, 1.0, 0.96))
                                .child(initials),
                        )
                        .child(
                            div()
                                .flex()
                                .flex_col()
                                .min_w_0()
                                .flex_1()
                                .child(
                                    div()
                                        .text_size(px(14.0))
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .text_color(theme.text_primary)
                                        .truncate()
                                        .child(SharedString::from(entry.display_name.clone())),
                                )
                                .child(
                                    div()
                                        .text_size(px(11.0))
                                        .text_color(theme.text_muted)
                                        .truncate()
                                        .child(format!(
                                            "PID {} · {} · Nice {}",
                                            id.pid,
                                            entry.origin.badge_label(),
                                            entry.nice
                                        )),
                                ),
                        ),
                )
                .child(
                    div()
                        .id("inspector-close")
                        .w(px(28.0))
                        .h(px(28.0))
                        .flex_shrink_0()
                        .rounded_full()
                        .flex()
                        .items_center()
                        .justify_center()
                        .cursor_pointer()
                        .text_size(px(12.0))
                        .text_color(theme.text_secondary)
                        .hover(move |s| s.bg(hover_bg))
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.dismiss_inspector(cx);
                        }))
                        .child("✕"),
                ),
        )
        .child(body)
        // MD3 Full-Stadium Action Pill Buttons
        .child(
            div()
                .flex()
                .flex_col()
                .gap(px(8.0))
                .child(
                    div()
                        .flex()
                        .flex_row()
                        .gap(px(8.0))
                        .child(
                            div()
                                .id("btn-proc-stop")
                                .flex_1()
                                .py(px(7.0))
                                .rounded_full()
                                .bg(theme.secondary_container)
                                .flex()
                                .items_center()
                                .justify_center()
                                .cursor_pointer()
                                .text_size(px(12.0))
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(theme.on_secondary_container)
                                .hover(move |s| s.bg(hover_bg))
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.telemetry.update(cx, |s, cx| {
                                        s.send_process_signal(id, ProcessSignal::Stop, cx);
                                    });
                                }))
                                .child("暂停 (STOP)"),
                        )
                        .child(
                            div()
                                .id("btn-proc-nice")
                                .flex_1()
                                .py(px(7.0))
                                .rounded_full()
                                .bg(theme.secondary_container)
                                .flex()
                                .items_center()
                                .justify_center()
                                .cursor_pointer()
                                .text_size(px(12.0))
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(theme.on_secondary_container)
                                .hover(move |s| s.bg(hover_bg))
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.telemetry.update(cx, |s, cx| {
                                        s.set_process_nice(id, 10, cx);
                                    });
                                }))
                                .child("Nice +10"),
                        ),
                )
                .child(
                    div()
                        .flex()
                        .flex_row()
                        .gap(px(8.0))
                        .child(
                            div()
                                .id("btn-proc-term")
                                .flex_1()
                                .py(px(8.0))
                                .rounded_full()
                                .bg(theme.err_container)
                                .flex()
                                .items_center()
                                .justify_center()
                                .cursor_pointer()
                                .text_size(px(12.0))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(theme.danger)
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.telemetry.update(cx, |s, cx| {
                                        s.send_process_signal(id, ProcessSignal::Term, cx);
                                    });
                                }))
                                .child("SIGTERM"),
                        )
                        .child(
                            div()
                                .id("btn-proc-kill")
                                .flex_1()
                                .py(px(8.0))
                                .rounded_full()
                                .bg(theme.danger)
                                .flex()
                                .items_center()
                                .justify_center()
                                .cursor_pointer()
                                .text_size(px(12.0))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(if theme.is_dark {
                                    theme.surface_lowest
                                } else {
                                    gpui_kit::hsla(0.0, 0.0, 1.0, 1.0)
                                })
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.telemetry.update(cx, |s, cx| {
                                        s.send_process_signal(id, ProcessSignal::Kill, cx);
                                    });
                                }))
                                .child("SIGKILL"),
                        ),
                ),
        )
        .with_animation(
            ("floating-inspector-entrance", anim_key),
            Animation::new(Duration::from_millis(140)).with_easing(cubic_ease_out),
            move |card, delta| {
                if is_overlay {
                    let slide_x = (1.0 - delta) * 20.0;
                    card.opacity((0.25 + 0.75 * delta).clamp(0.0, 1.0))
                        .right(px(-slide_x))
                } else {
                    let slide_up_px = (1.0 - delta) * 8.0;
                    card.opacity((0.18 + 0.82 * delta).clamp(0.0, 1.0))
                        .top(px(slide_up_px))
                }
            },
        )
    }

    fn render_context_menu(
        &self,
        menu: &ProcessContextMenu,
        tier: TableTier,
        window: &Window,
        theme: &ThemePalette,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let id = menu.id;
        let viewport = window.viewport_size();
        let sidebar_w = tier.sidebar_offset_px();
        let topbar_h = 62.0_f32;
        let view_w = (f32::from(viewport.width) - sidebar_w - 24.0).max(260.0);
        let view_h = (f32::from(viewport.height) - topbar_h - 24.0).max(240.0);
        let menu_w = 248.0_f32;
        let menu_h = 342.0_f32;

        let raw_x = f32::from(menu.position.x) - sidebar_w - 12.0;
        let raw_y = f32::from(menu.position.y) - topbar_h;
        let left = raw_x.clamp(8.0, (view_w - menu_w - 8.0).max(8.0));
        let top = raw_y.clamp(8.0, (view_h - menu_h - 8.0).max(8.0));

        let hover_bg = theme.row_hover;
        let danger_hover_bg = theme.err_container;
        let cgroup_label = menu
            .cgroup
            .as_deref()
            .filter(|s| !s.is_empty())
            .map(ToString::to_string);

        let mut header = div()
            .px(px(10.0))
            .py(px(8.0))
            .border_b_1()
            .border_color(theme.outline_variant)
            .flex()
            .flex_col()
            .gap(px(2.0))
            .child(
                div()
                    .text_size(px(12.0))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(theme.text_primary)
                    .truncate()
                    .child(SharedString::from(menu.display_name.clone())),
            )
            .child(
                div()
                    .text_size(px(10.0))
                    .text_color(theme.text_muted)
                    .child(format!("PID {} · Nice {}", menu.pid, menu.nice)),
            );

        if let Some(cg) = cgroup_label {
            header = header.child(
                div()
                    .text_size(px(10.0))
                    .text_color(theme.text_muted)
                    .truncate()
                    .child(SharedString::from(cg)),
            );
        }

        div()
            .id("process-context-menu-backdrop")
            .absolute()
            .inset_0()
            .on_click(cx.listener(|this, _ev, _window, cx| {
                this.close_context_menu(cx);
            }))
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(|this, _ev, _window, cx| {
                    this.close_context_menu(cx);
                }),
            )
            .child(
                div()
                    .id("process-context-menu-card")
                    .absolute()
                    .left(px(left))
                    .top(px(top))
                    .w(px(menu_w))
                    .rounded(px(SHAPE_MD))
                    .bg(theme.surface_high)
                    .shadow_lg()
                    .border_1()
                    .border_color(theme.outline_variant)
                    .p(px(6.0))
                    .flex()
                    .flex_col()
                    .gap(px(2.0))
                    .on_click(|_ev, _window, cx| {
                        cx.stop_propagation();
                    })
                    .on_mouse_down(MouseButton::Right, |_ev, _window, cx| {
                        cx.stop_propagation();
                    })
                    .child(header)
                    .child(
                        div()
                            .id("ctx-inspect")
                            .px(px(10.0))
                            .py(px(7.0))
                            .rounded(px(SHAPE_SM))
                            .cursor_pointer()
                            .text_size(px(12.0))
                            .text_color(theme.text_primary)
                            .hover(move |s| s.bg(hover_bg))
                            .on_click(cx.listener(move |this, _ev, _window, cx| {
                                this.inspector_dismissed = false;
                                this.telemetry.update(cx, |s, cx| {
                                    s.select_process(Some(id), cx);
                                });
                                this.close_context_menu(cx);
                            }))
                            .child("查看详情检视卡"),
                    )
                    .child(
                        div()
                            .id("ctx-sigterm")
                            .px(px(10.0))
                            .py(px(7.0))
                            .rounded(px(SHAPE_SM))
                            .cursor_pointer()
                            .text_size(px(12.0))
                            .text_color(theme.text_primary)
                            .hover(move |s| s.bg(hover_bg))
                            .on_click(cx.listener(move |this, _ev, _window, cx| {
                                this.telemetry.update(cx, |s, cx| {
                                    s.send_process_signal(id, ProcessSignal::Term, cx);
                                });
                                this.close_context_menu(cx);
                            }))
                            .child("优雅结束 (SIGTERM)"),
                    )
                    .child(
                        div()
                            .id("ctx-sigkill")
                            .px(px(10.0))
                            .py(px(7.0))
                            .rounded(px(SHAPE_SM))
                            .cursor_pointer()
                            .text_size(px(12.0))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(theme.danger)
                            .hover(move |s| s.bg(danger_hover_bg))
                            .on_click(cx.listener(move |this, _ev, _window, cx| {
                                this.telemetry.update(cx, |s, cx| {
                                    s.send_process_signal(id, ProcessSignal::Kill, cx);
                                });
                                this.close_context_menu(cx);
                            }))
                            .child("强制结束 (SIGKILL)"),
                    )
                    .child(div().h(px(1.0)).my(px(2.0)).bg(theme.outline_variant))
                    .child(
                        div()
                            .id("ctx-sigstop")
                            .px(px(10.0))
                            .py(px(7.0))
                            .rounded(px(SHAPE_SM))
                            .cursor_pointer()
                            .text_size(px(12.0))
                            .text_color(theme.text_primary)
                            .hover(move |s| s.bg(hover_bg))
                            .on_click(cx.listener(move |this, _ev, _window, cx| {
                                this.telemetry.update(cx, |s, cx| {
                                    s.send_process_signal(id, ProcessSignal::Stop, cx);
                                });
                                this.close_context_menu(cx);
                            }))
                            .child("暂停进程 (SIGSTOP)"),
                    )
                    .child(
                        div()
                            .id("ctx-sigcont")
                            .px(px(10.0))
                            .py(px(7.0))
                            .rounded(px(SHAPE_SM))
                            .cursor_pointer()
                            .text_size(px(12.0))
                            .text_color(theme.text_primary)
                            .hover(move |s| s.bg(hover_bg))
                            .on_click(cx.listener(move |this, _ev, _window, cx| {
                                this.telemetry.update(cx, |s, cx| {
                                    s.send_process_signal(id, ProcessSignal::Cont, cx);
                                });
                                this.close_context_menu(cx);
                            }))
                            .child("恢复运行 (SIGCONT)"),
                    )
                    .child(
                        div()
                            .id("ctx-renice")
                            .px(px(10.0))
                            .py(px(7.0))
                            .rounded(px(SHAPE_SM))
                            .cursor_pointer()
                            .text_size(px(12.0))
                            .text_color(theme.text_primary)
                            .hover(move |s| s.bg(hover_bg))
                            .on_click(cx.listener(move |this, _ev, _window, cx| {
                                this.telemetry.update(cx, |s, cx| {
                                    s.set_process_nice(id, 10, cx);
                                });
                                this.close_context_menu(cx);
                            }))
                            .child("降低优先级 (Nice +10)"),
                    )
                    .child(div().h(px(1.0)).my(px(2.0)).bg(theme.outline_variant))
                    .child(
                        div()
                            .id("ctx-close")
                            .px(px(10.0))
                            .py(px(7.0))
                            .rounded(px(SHAPE_SM))
                            .cursor_pointer()
                            .text_size(px(12.0))
                            .text_color(theme.text_muted)
                            .hover(move |s| s.bg(hover_bg))
                            .on_click(cx.listener(|this, _ev, _window, cx| {
                                this.close_context_menu(cx);
                            }))
                            .child("关闭菜单"),
                    ),
            )
    }
}

impl Render for ProcessesView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let now = Instant::now();
        let dt = now
            .duration_since(self.last_anim_frame)
            .as_secs_f32()
            .clamp(0.001, 0.050);
        self.last_anim_frame = now;

        let viewport = window.viewport_size();
        let vw = f32::from(viewport.width);
        let tier = TableTier::from_width(vw);

        let state = self.telemetry.read(cx);
        let theme = ThemePalette::from_dark(state.dark_mode);
        let snapshot = state.latest.clone();
        let is_frozen = state.effective_frozen();
        let explicit_selected_id = state.selected_process;
        let explicit_selected_detail = state.selected_detail.clone();

        // Memoize row sorting/grouping and metadata map so animation or hover frames
        // never re-run `build_process_rows` or rebuild the 500-entry metadata HashMap.
        let cache_key: ProcessCacheKey = (
            snapshot.timestamp_ms,
            self.query.mode,
            self.query.scope,
            self.query.sort_by,
            self.query.sort_dir,
            self.query.search.clone(),
            is_frozen,
        );
        if self.cached_key.as_ref() != Some(&cache_key) {
            self.freeze_state.set_frozen(is_frozen);
            self.cached_rows = build_process_rows(
                &snapshot.processes,
                snapshot.memory.total_bytes,
                &self.query,
                &mut self.freeze_state,
            );
            self.cached_proc_meta = snapshot
                .processes
                .iter()
                .map(|p| {
                    (
                        p.id,
                        ProcessRowMeta {
                            user: p.user.clone(),
                            state: p.state,
                            nice: p.nice,
                            threads: p.threads,
                            cmdline: p.cmdline.clone(),
                            cgroup: p.cgroup_path.clone(),
                        },
                    )
                })
                .collect();
            self.cached_key = Some(cache_key);
        }

        // On XL full-screen windows, auto-focus Top-1 visible process when nothing is
        // explicitly selected and the user has not dismissed the docked inspector.
        let effective_selected_id = explicit_selected_id.or_else(|| {
            if tier == TableTier::Xl && !self.inspector_dismissed {
                self.cached_rows.first().map(|r| r.primary_id)
            } else {
                None
            }
        });
        let selected_detail = if effective_selected_id == explicit_selected_id {
            explicit_selected_detail
        } else {
            None
        };
        let selected_sparkline = effective_selected_id
            .map(|id| state.process_sparkline(id))
            .unwrap_or_default();

        let can_animate = window.is_window_active() && !is_frozen;
        if snapshot.timestamp_ms != self.last_snapshot_ts {
            let had_previous = self.last_snapshot_ts != 0;
            self.last_snapshot_ts = snapshot.timestamp_ms;

            // 2% delta deadband: only start a 30fps settling burst when a visible CPU bar
            // actually moved by >= 2%, keeping calm idle ticks strictly at 1 FPS.
            let has_significant_delta = had_previous
                && can_animate
                && self.cached_rows.iter().take(120).any(|row| {
                    let target = row.cpu_bar_ratio.clamp(0.0, 1.0);
                    self.damped_cpu_bars
                        .get(&row.primary_id)
                        .is_some_and(|&cur| (target - cur).abs() >= PROC_BAR_DEADBAND)
                });

            if has_significant_delta {
                self.snapshot_changed_at = Some(now);
                self.settle_task =
                    Some(cx.spawn(async move |this: gpui_kit::WeakEntity<Self>, cx| {
                        for frame in 0..PROC_SETTLE_MAX_FRAMES {
                            cx.background_executor()
                                .timer(Duration::from_millis(PROC_SETTLE_FRAME_MS))
                                .await;
                            let is_last = frame + 1 == PROC_SETTLE_MAX_FRAMES;
                            let should_continue = this
                                .update(cx, |view, cx| {
                                    if view.snapshot_changed_at.is_none() {
                                        return false;
                                    }
                                    if is_last {
                                        view.snapshot_changed_at = None;
                                    }
                                    cx.notify();
                                    !is_last
                                })
                                .unwrap_or(false);
                            if !should_continue {
                                break;
                            }
                        }
                    }));
            } else {
                self.snapshot_changed_at = None;
                self.settle_task = None;
            }
        }

        let bars_settling = can_animate
            && self
                .snapshot_changed_at
                .is_some_and(|t| now.duration_since(t).as_secs_f32() < PROC_BAR_SETTLE_SECS);
        if !bars_settling {
            self.snapshot_changed_at = None;
            self.settle_task = None;
        }

        let selected_entry = effective_selected_id
            .and_then(|id| snapshot.processes.iter().find(|p| p.id == id).cloned());

        let visible_cap = self.cached_rows.len().min(120);
        let mut next_damped_bars = HashMap::with_capacity(visible_cap);
        let mut row_elements = Vec::with_capacity(visible_cap);
        let default_meta = ProcessRowMeta::default();
        for (idx, row) in self.cached_rows.iter().take(120).enumerate() {
            let target_ratio = row.cpu_bar_ratio.clamp(0.0, 1.0);
            let damped_cpu_ratio = if bars_settling {
                match self.damped_cpu_bars.get(&row.primary_id).copied() {
                    Some(cur) => exp_smooth(cur, target_ratio, dt, PROC_BAR_TAU_SECS),
                    None => target_ratio,
                }
            } else {
                target_ratio
            };
            next_damped_bars.insert(row.primary_id, damped_cpu_ratio);

            let is_sel = effective_selected_id == Some(row.primary_id);
            let meta = self
                .cached_proc_meta
                .get(&row.primary_id)
                .unwrap_or(&default_meta);
            row_elements.push(self.render_process_row(
                idx,
                row,
                meta,
                tier,
                damped_cpu_ratio,
                is_sel,
                &theme,
                cx,
            ));
        }
        self.damped_cpu_bars = next_damped_bars;

        let table_card = div()
            .flex_1()
            .min_w_0()
            .h_full()
            .rounded(px(SHAPE_LG))
            .bg(theme.surface_container)
            .p(px(10.0))
            .flex()
            .flex_col()
            .gap(px(6.0))
            .child(self.render_table_header(tier, &theme, cx))
            .child(
                div()
                    .id("process-list-scroll")
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .flex()
                    .flex_col()
                    .gap(px(2.0))
                    .children(row_elements),
            );

        let mut content_row = div()
            .relative()
            .flex_1()
            .min_h_0()
            .flex()
            .flex_row()
            .gap(px(14.0))
            .child(table_card);

        if let Some(entry) = selected_entry {
            if tier.uses_overlay_inspector() {
                // M / S: MD3 right-side overlay drawer with click-to-dismiss scrim
                let scrim = div()
                    .id("inspector-overlay-scrim")
                    .absolute()
                    .inset_0()
                    .rounded(px(SHAPE_LG))
                    .overflow_hidden()
                    .bg(gpui_kit::hsla(0.0, 0.0, 0.0, 0.34))
                    .on_click(cx.listener(|this, _ev, _window, cx| {
                        this.dismiss_inspector(cx);
                    }))
                    .child(self.render_floating_inspector(
                        &entry,
                        selected_detail.as_ref(),
                        selected_sparkline,
                        tier,
                        true,
                        &theme,
                        cx,
                    ));
                content_row = content_row.child(scrim);
            } else {
                // XL / L: Docked / side-by-side tonal inspector panel
                content_row = content_row.child(self.render_floating_inspector(
                    &entry,
                    selected_detail.as_ref(),
                    selected_sparkline,
                    tier,
                    false,
                    &theme,
                    cx,
                ));
            }
        }

        let mut root = div()
            .relative()
            .size_full()
            .flex()
            .flex_col()
            .gap(px(12.0))
            .child(self.render_segmented_controls(tier, &theme, cx))
            .child(content_row);

        if let Some(menu) = self.context_menu.clone() {
            root = root.child(self.render_context_menu(&menu, tier, window, &theme, cx));
        }

        root
    }
}
