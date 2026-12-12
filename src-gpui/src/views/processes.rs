use coolview_core::model::{ProcessEntry, ProcessMemoryDetail, ProcessSignal};
use coolview_view_logic::{
    HeatLevel, OrderFreezeState, ProcessQuery, ProcessRowViewModel, ProcessScopeFilter,
    ProcessSortColumn, ProcessViewMode, SortDirection, avatar_initials, build_process_rows,
    format_bps, format_bytes, format_pct,
};
use gpui_kit::{
    Context, FontWeight, Hsla, InteractiveElement, IntoElement, ParentElement, Render,
    SharedString, StatefulInteractiveElement, Styled, Window, div, px,
};

use crate::state::TelemetryEntity;
use crate::theme::ThemePalette;
use crate::widgets::micro_bar::{micro_bar, tri_segment_bar};
use crate::widgets::mini_sparkline::mini_sparkline;

pub struct ProcessesView {
    telemetry: TelemetryEntity,
    pub query: ProcessQuery,
    freeze_state: OrderFreezeState,
}

impl ProcessesView {
    pub fn new(telemetry: TelemetryEntity) -> Self {
        Self {
            telemetry,
            query: ProcessQuery::default(),
            freeze_state: OrderFreezeState::default(),
        }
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

    fn render_segmented_controls(
        &self,
        theme: &ThemePalette,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let view_modes = [
            (ProcessViewMode::AppGrouped, "应用归组"),
            (ProcessViewMode::Tree, "进程树"),
            (ProcessViewMode::Flat, "全部"),
        ];

        let scope_filters = [
            (ProcessScopeFilter::All, "全部"),
            (ProcessScopeFilter::DesktopApps, "桌面应用"),
            (ProcessScopeFilter::SandboxAndContainers, "Flatpak·容器"),
        ];

        let current_mode = self.query.mode;
        let current_scope = self.query.scope;

        div()
            .flex()
            .flex_row()
            .items_center()
            .justify_between()
            .gap(px(12.0))
            .child(
                // View Mode segmented pill
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap(px(2.0))
                    .p(px(3.0))
                    .rounded(px(10.0))
                    .bg(theme.pill_track_bg)
                    .border_1()
                    .border_color(theme.border_subtle)
                    .children(
                        view_modes
                            .into_iter()
                            .enumerate()
                            .map(|(idx, (mode, label))| {
                                let active = current_mode == mode;
                                div()
                                    .id(("proc-view-mode", idx))
                                    .px(px(12.0))
                                    .py(px(5.0))
                                    .rounded(px(7.0))
                                    .cursor_pointer()
                                    .text_size(px(12.0))
                                    .font_weight(if active {
                                        FontWeight::SEMIBOLD
                                    } else {
                                        FontWeight::NORMAL
                                    })
                                    .bg(if active {
                                        theme.pill_active_bg
                                    } else {
                                        gpui_kit::hsla(0.0, 0.0, 0.0, 0.0)
                                    })
                                    .text_color(if active {
                                        theme.text_primary
                                    } else {
                                        theme.text_secondary
                                    })
                                    .on_click(cx.listener(move |this, _ev, _window, cx| {
                                        this.query.mode = mode;
                                        cx.notify();
                                    }))
                                    .child(label)
                            }),
                    ),
            )
            .child(
                // Scope filter segmented pill
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap(px(2.0))
                    .p(px(3.0))
                    .rounded(px(10.0))
                    .bg(theme.pill_track_bg)
                    .border_1()
                    .border_color(theme.border_subtle)
                    .children(scope_filters.into_iter().enumerate().map(
                        |(idx, (scope, label))| {
                            let active = current_scope == scope;
                            div()
                                .id(("proc-scope-filter", idx))
                                .px(px(12.0))
                                .py(px(5.0))
                                .rounded(px(7.0))
                                .cursor_pointer()
                                .text_size(px(12.0))
                                .font_weight(if active {
                                    FontWeight::SEMIBOLD
                                } else {
                                    FontWeight::NORMAL
                                })
                                .bg(if active {
                                    theme.pill_active_bg
                                } else {
                                    gpui_kit::hsla(0.0, 0.0, 0.0, 0.0)
                                })
                                .text_color(if active {
                                    theme.text_primary
                                } else {
                                    theme.text_secondary
                                })
                                .on_click(cx.listener(move |this, _ev, _window, cx| {
                                    this.query.scope = scope;
                                    cx.notify();
                                }))
                                .child(label)
                        },
                    )),
            )
    }

    fn render_table_header(
        &self,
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

        div()
            .flex()
            .flex_row()
            .items_center()
            .px(px(14.0))
            .py(px(6.0))
            .text_size(px(11.0))
            .font_weight(FontWeight::SEMIBOLD)
            .text_color(theme.text_muted)
            .child(
                div()
                    .id("sort-name")
                    .flex_1()
                    .min_w_0()
                    .cursor_pointer()
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.toggle_sort(ProcessSortColumn::Name, cx);
                    }))
                    .child(format!(
                        "应用 / 进程{}",
                        sort_indicator(ProcessSortColumn::Name)
                    )),
            )
            .child(
                div()
                    .id("sort-cpu")
                    .w(px(92.0))
                    .cursor_pointer()
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.toggle_sort(ProcessSortColumn::Cpu, cx);
                    }))
                    .child(format!("CPU{}", sort_indicator(ProcessSortColumn::Cpu))),
            )
            .child(
                div()
                    .id("sort-mem")
                    .w(px(110.0))
                    .cursor_pointer()
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.toggle_sort(ProcessSortColumn::MemoryPrivate, cx);
                    }))
                    .child(format!(
                        "独占内存{}",
                        sort_indicator(ProcessSortColumn::MemoryPrivate)
                    )),
            )
            .child(
                div()
                    .id("sort-disk")
                    .w(px(96.0))
                    .cursor_pointer()
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.toggle_sort(ProcessSortColumn::DiskIo, cx);
                    }))
                    .child(format!(
                        "磁盘 I/O{}",
                        sort_indicator(ProcessSortColumn::DiskIo)
                    )),
            )
            .child(
                div()
                    .id("sort-gpu")
                    .w(px(68.0))
                    .cursor_pointer()
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.toggle_sort(ProcessSortColumn::Gpu, cx);
                    }))
                    .child(format!("GPU{}", sort_indicator(ProcessSortColumn::Gpu))),
            )
    }

    fn render_process_row(
        &self,
        idx: usize,
        row: &ProcessRowViewModel,
        is_selected: bool,
        theme: &ThemePalette,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let identity = row.primary_id;
        let avatar_bg = theme.avatar_color(&row.display_name);
        let initials = row.avatar_initials.clone();
        let indent_px = (row.depth.min(5) as f32) * 16.0;

        let cpu_color = Self::heat_color(row.cpu_heat, theme, theme.cpu_blue);
        let mem_color = Self::heat_color(row.mem_heat, theme, theme.mem_violet);

        let subtitle = if row.child_count > 1 {
            format!("{} 个子进程 · PID {}", row.child_count, identity.pid)
        } else {
            format!("PID {} · {}", identity.pid, row.subtitle_tag)
        };

        let row_bg = if is_selected {
            theme.row_selected
        } else {
            gpui_kit::hsla(0.0, 0.0, 0.0, 0.0)
        };
        let row_border = if is_selected {
            theme.row_selected_border
        } else {
            gpui_kit::hsla(0.0, 0.0, 0.0, 0.0)
        };
        let hover_bg = theme.row_hover;

        div()
            .id(("proc-row", idx))
            .flex()
            .flex_row()
            .items_center()
            .px(px(12.0))
            .py(px(8.0))
            .rounded(px(10.0))
            .bg(row_bg)
            .border_1()
            .border_color(row_border)
            .cursor_pointer()
            .hover(move |s| s.bg(hover_bg))
            .on_click(cx.listener(move |this, _ev, _window, cx| {
                this.telemetry.update(cx, |state, cx| {
                    state.select_process(Some(identity), cx);
                });
            }))
            // Name + Avatar + Origin Badge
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
                            .rounded(px(8.0))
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
                            .gap(px(1.0))
                            .child(
                                div()
                                    .flex()
                                    .flex_row()
                                    .items_center()
                                    .gap(px(6.0))
                                    .child(
                                        div()
                                            .text_size(px(13.0))
                                            .font_weight(FontWeight::MEDIUM)
                                            .text_color(theme.text_primary)
                                            .truncate()
                                            .child(SharedString::from(row.display_name.clone())),
                                    )
                                    .child(
                                        div()
                                            .px(px(6.0))
                                            .py(px(1.0))
                                            .rounded(px(5.0))
                                            .bg(theme.pill_track_bg)
                                            .text_size(px(10.0))
                                            .text_color(theme.text_muted)
                                            .child(SharedString::from(
                                                row.origin.badge_label().to_string(),
                                            )),
                                    ),
                            )
                            .child(
                                div()
                                    .text_size(px(11.0))
                                    .text_color(theme.text_muted)
                                    .truncate()
                                    .child(subtitle),
                            ),
                    ),
            )
            // CPU% + 4px micro energy bar
            .child(
                div()
                    .w(px(92.0))
                    .flex()
                    .flex_col()
                    .gap(px(4.0))
                    .child(
                        div()
                            .text_size(px(12.0))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(theme.text_primary)
                            .child(format_pct(row.cpu_pct)),
                    )
                    .child(micro_bar(
                        row.cpu_bar_ratio,
                        cpu_color,
                        theme.pill_track_bg,
                        68.0,
                    )),
            )
            // Private Memory + 4px micro energy bar
            .child(
                div()
                    .w(px(110.0))
                    .flex()
                    .flex_col()
                    .gap(px(4.0))
                    .child(
                        div()
                            .text_size(px(12.0))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(theme.text_primary)
                            .child(format_bytes(row.mem_private_bytes)),
                    )
                    .child(micro_bar(
                        row.mem_bar_ratio,
                        mem_color,
                        theme.pill_track_bg,
                        78.0,
                    )),
            )
            // Disk I/O
            .child(
                div()
                    .w(px(96.0))
                    .text_size(px(12.0))
                    .text_color(theme.text_secondary)
                    .child(format_bps(row.disk_total_bps)),
            )
            // GPU%
            .child(
                div()
                    .w(px(68.0))
                    .text_size(px(12.0))
                    .text_color(if row.gpu_pct > 1.0 {
                        theme.gpu_emerald
                    } else {
                        theme.text_muted
                    })
                    .child(format_pct(row.gpu_pct)),
            )
    }

    fn render_floating_inspector(
        &self,
        entry: &ProcessEntry,
        detail: Option<&ProcessMemoryDetail>,
        sparkline_data: Vec<f32>,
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

        div()
            .w(px(320.0))
            .h_full()
            .rounded(px(14.0))
            .bg(theme.floating_card_bg)
            .border_1()
            .border_color(theme.border_subtle)
            .p(px(16.0))
            .flex()
            .flex_col()
            .gap(px(14.0))
            // Header
            .child(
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
                            .child(
                                div()
                                    .w(px(36.0))
                                    .h(px(36.0))
                                    .rounded(px(10.0))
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
                            .w(px(26.0))
                            .h(px(26.0))
                            .rounded(px(7.0))
                            .flex()
                            .items_center()
                            .justify_center()
                            .cursor_pointer()
                            .text_size(px(12.0))
                            .text_color(theme.text_secondary)
                            .hover(|s| s.bg(theme.row_hover))
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.telemetry.update(cx, |state, cx| {
                                    state.select_process(None, cx);
                                });
                            }))
                            .child("✕"),
                    ),
            )
            // 30s per-process trend sparkline
            .child(
                div()
                    .p(px(10.0))
                    .rounded(px(10.0))
                    .bg(theme.surface_bg)
                    .border_1()
                    .border_color(theme.border_subtle)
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
                    .p(px(10.0))
                    .rounded(px(10.0))
                    .bg(theme.surface_bg)
                    .border_1()
                    .border_color(theme.border_subtle)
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
                        theme.pill_track_bg,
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
                    .p(px(10.0))
                    .rounded(px(10.0))
                    .bg(theme.surface_bg)
                    .border_1()
                    .border_color(theme.border_subtle)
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
                            .child(format!("线程数: {}", entry.threads))
                            .child(format!("打开句柄: {open_fds}")),
                    ),
            )
            // Action pill buttons
            .child(
                div()
                    .mt_auto()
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
                                    .rounded(px(8.0))
                                    .bg(theme.surface_elevated)
                                    .border_1()
                                    .border_color(theme.border_subtle)
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .cursor_pointer()
                                    .text_size(px(12.0))
                                    .text_color(theme.text_primary)
                                    .hover(|s| s.bg(theme.row_hover))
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
                                    .rounded(px(8.0))
                                    .bg(theme.surface_elevated)
                                    .border_1()
                                    .border_color(theme.border_subtle)
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .cursor_pointer()
                                    .text_size(px(12.0))
                                    .text_color(theme.text_primary)
                                    .hover(|s| s.bg(theme.row_hover))
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.telemetry.update(cx, |s, cx| {
                                            s.set_process_nice(id, 10, cx);
                                        });
                                    }))
                                    .child("低优先级 (+10)"),
                            ),
                    )
                    .child(
                        div()
                            .id("btn-proc-term")
                            .w_full()
                            .py(px(8.0))
                            .rounded(px(8.0))
                            .bg(theme.danger_soft)
                            .border_1()
                            .border_color(theme.danger)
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
                            .child("优雅终止进程 (SIGTERM)"),
                    ),
            )
    }
}

impl Render for ProcessesView {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let state = self.telemetry.read(cx);
        let theme = ThemePalette::from_dark(state.dark_mode);
        let snapshot = state.latest.clone();
        let is_frozen = state.is_frozen;
        let selected_id = state.selected_process;
        let selected_detail = state.selected_detail.clone();
        let selected_sparkline = selected_id
            .map(|id| state.process_sparkline(id))
            .unwrap_or_default();

        self.freeze_state.set_frozen(is_frozen);
        let rows = build_process_rows(
            &snapshot.processes,
            snapshot.memory.total_bytes,
            &self.query,
            &mut self.freeze_state,
        );

        let selected_entry =
            selected_id.and_then(|id| snapshot.processes.iter().find(|p| p.id == id).cloned());

        let mut row_elements = Vec::with_capacity(rows.len().min(120));
        for (idx, row) in rows.iter().take(120).enumerate() {
            let is_sel = selected_id == Some(row.primary_id);
            row_elements.push(self.render_process_row(idx, row, is_sel, &theme, cx));
        }

        let mut content_row = div()
            .flex_1()
            .min_h_0()
            .flex()
            .flex_row()
            .gap(px(12.0))
            // Borderless rounded process list container
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .h_full()
                    .rounded(px(14.0))
                    .bg(theme.surface_bg)
                    .border_1()
                    .border_color(theme.border_subtle)
                    .p(px(8.0))
                    .flex()
                    .flex_col()
                    .gap(px(4.0))
                    .child(self.render_table_header(&theme, cx))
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
                    ),
            );

        if let Some(entry) = selected_entry {
            content_row = content_row.child(self.render_floating_inspector(
                &entry,
                selected_detail.as_ref(),
                selected_sparkline,
                &theme,
                cx,
            ));
        }

        div()
            .size_full()
            .flex()
            .flex_col()
            .gap(px(12.0))
            .child(self.render_segmented_controls(&theme, cx))
            .child(content_row)
    }
}
