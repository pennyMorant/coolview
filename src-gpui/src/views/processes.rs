use std::collections::HashMap;
use std::path::PathBuf;
use std::time::{Duration, Instant};

use coolview_app::{ActivePage, AppLanguage};
use coolview_core::model::{
    HostStaticInfo, IoPriorityClass, NetworkSocketEntry, ProcessEntry, ProcessIdentity,
    ProcessMemoryDetail, ProcessOrigin, ProcessSignal, ProcessState, SocketProtocol,
    SystemSnapshot,
};
use coolview_view_logic::{
    HeatLevel, MetricKind, OrderFreezeState, ProcessQuery, ProcessRowViewModel, ProcessScopeFilter,
    ProcessSortColumn, ProcessViewMode, SortDirection, avatar_initials, build_process_rows,
    compact_cpu_model, compact_disk_model, compact_gpu_model, compact_memory_label,
    compact_nic_model, format_bps, format_bytes, format_freq_mhz, format_pct, format_uptime,
};
use gpui_kit::{
    Animation, AnimationExt, AnyElement, Context, FontWeight, Hsla, InteractiveElement,
    IntoElement, MouseButton, MouseDownEvent, ParentElement, Pixels, Point, Render, SharedString,
    StatefulInteractiveElement, Styled, Window,
    assets::IconName,
    component::tab::{Tab, TabBar},
    div, img, px, relative,
};

use crate::app_icons::resolve_process_icon;
use crate::i18n::t;
use crate::state::TelemetryEntity;
use crate::theme::{
    SHAPE_MD, SHAPE_SHEET, SHAPE_SM, SHAPE_XS, ThemePalette, UiDensity, mono_font_family,
};
use crate::widgets::anim::{cubic_ease_out, exp_smooth};
use crate::widgets::macos_chrome::glass_slider_bg;
use crate::widgets::micro_bar::{micro_bar, tri_segment_bar};
use crate::widgets::mini_sparkline::{ambient_sparkline, mini_sparkline};

const PROC_BAR_SETTLE_SECS: f32 = 0.240;
const PROC_BAR_TAU_SECS: f32 = 0.075;
const PROC_BAR_DEADBAND: f32 = 0.02;
const PROC_SETTLE_FRAME_MS: u64 = 33;
const PROC_SETTLE_MAX_FRAMES: usize = 6;

type ProcessCacheKey = (
    u64,
    u64,
    ProcessViewMode,
    ProcessScopeFilter,
    ProcessSortColumn,
    SortDirection,
    String,
    bool,
    bool,
);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum TableTier {
    /// `vw >= 1440.0`: full columns + docked 360px Context-Morphing Studio.
    Xl,
    /// `1080.0 <= vw < 1440.0`: 6 columns + docked 360px Context-Morphing Studio.
    L,
    /// `860.0 <= vw < 1080.0`: 4 columns + 320px right overlay X-Ray drawer on click.
    M,
    /// `vw < 860.0`: 3 columns + 300px right overlay X-Ray drawer on click.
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
            Self::Xl | Self::L => 224.0,
            Self::M | Self::S => 76.0,
        }
    }

    fn studio_width_px(self, density: UiDensity) -> f32 {
        match self {
            Self::Xl | Self::L => density.side_panel_w(),
            Self::M => 340.0,
            Self::S => 310.0,
        }
    }

    fn uses_overlay_inspector(self) -> bool {
        matches!(self, Self::M | Self::S)
    }

    fn pid_col_w(self) -> f32 {
        66.0
    }

    fn user_col_w(self) -> f32 {
        74.0
    }

    fn state_col_w(self) -> f32 {
        52.0
    }

    fn cpu_col_w(self) -> f32 {
        match self {
            Self::Xl => 88.0,
            Self::L | Self::M => 90.0,
            Self::S => 80.0,
        }
    }

    fn cpu_bar_w(self) -> f32 {
        match self {
            Self::Xl => 64.0,
            Self::L | Self::M => 68.0,
            Self::S => 58.0,
        }
    }

    fn mem_col_w(self) -> f32 {
        match self {
            Self::Xl => 100.0,
            Self::L | Self::M => 102.0,
            Self::S => 92.0,
        }
    }

    fn mem_bar_w(self) -> f32 {
        match self {
            Self::Xl => 74.0,
            Self::L | Self::M => 78.0,
            Self::S => 68.0,
        }
    }

    fn disk_col_w(self) -> f32 {
        90.0
    }

    fn gpu_col_w(self) -> f32 {
        62.0
    }

    fn threads_col_w(self) -> f32 {
        50.0
    }
}

#[derive(Debug, Clone)]
struct ProcessRowMeta {
    user: String,
    origin: ProcessOrigin,
    icon_path: Option<PathBuf>,
    state: ProcessState,
    nice: i32,
    threads: u32,
    gpu_mem_bytes: u64,
    cgroup: Option<String>,
}

impl Default for ProcessRowMeta {
    fn default() -> Self {
        Self {
            user: "-".into(),
            origin: ProcessOrigin::CliProcess,
            icon_path: None,
            state: ProcessState::Unknown,
            nice: 0,
            threads: 1,
            gpu_mem_bytes: 0,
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

struct HorizonChannel {
    metric: MetricKind,
    label: String,
    value: String,
    sub: String,
    color: Hsla,
    spark: Vec<f32>,
    max_val: f32,
}

pub struct ProcessesView {
    telemetry: TelemetryEntity,
    pub query: ProcessQuery,
    freeze_state: OrderFreezeState,
    structure_rev: u64,
    last_rendered_structure_rev: u64,
    list_hovered: bool,
    last_reorder_at: Instant,
    context_menu: Option<ProcessContextMenu>,
    studio_collapsed: bool,
    xray_env_expanded: bool,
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
            structure_rev: 0,
            last_rendered_structure_rev: u64::MAX,
            list_hovered: false,
            last_reorder_at: Instant::now(),
            context_menu: None,
            studio_collapsed: false,
            xray_env_expanded: false,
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
        self.studio_collapsed = false;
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

    fn clear_selection(&mut self, cx: &mut Context<Self>) {
        self.xray_env_expanded = false;
        self.telemetry.update(cx, |state, cx| {
            state.select_process(None, cx);
        });
        cx.notify();
    }

    fn bump_structure_rev(&mut self) {
        self.structure_rev = self.structure_rev.wrapping_add(1);
    }

    pub fn set_search(&mut self, text: String, cx: &mut Context<Self>) {
        self.query.search = text;
        self.bump_structure_rev();
        cx.notify();
    }

    pub fn set_scope(&mut self, scope: ProcessScopeFilter, cx: &mut Context<Self>) {
        self.query.scope = scope;
        self.bump_structure_rev();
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
        self.bump_structure_rev();
        cx.notify();
    }

    fn toggle_expand_all(&mut self, cx: &mut Context<Self>) {
        if self.query.expand_all {
            self.query.expand_all = false;
            self.query.expanded_groups.clear();
            self.query.expanded_tree_nodes.clear();
        } else {
            self.query.expand_all = true;
        }
        self.bump_structure_rev();
        cx.notify();
    }

    fn toggle_row_expand(
        &mut self,
        is_group: bool,
        row_key: String,
        identity: ProcessIdentity,
        cx: &mut Context<Self>,
    ) {
        if is_group {
            if self.query.expand_all {
                self.query.expand_all = false;
                self.query.expanded_groups = self
                    .cached_rows
                    .iter()
                    .filter(|r| r.is_group && r.is_expanded && r.row_key != row_key)
                    .map(|r| r.row_key.clone())
                    .collect();
            } else if !self.query.expanded_groups.remove(&row_key) {
                self.query.expanded_groups.insert(row_key);
            }
        } else if self.query.mode == ProcessViewMode::Tree {
            if self.query.expand_all {
                self.query.expand_all = false;
                self.query.expanded_tree_nodes = self
                    .cached_rows
                    .iter()
                    .filter(|r| r.descendant_count > 0 && r.is_expanded && r.primary_id != identity)
                    .map(|r| r.primary_id)
                    .collect();
            } else if !self.query.expanded_tree_nodes.remove(&identity) {
                self.query.expanded_tree_nodes.insert(identity);
            }
        }
        self.bump_structure_rev();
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
        lang: AppLanguage,
        theme: &ThemePalette,
    ) -> (&'static str, Hsla, Hsla) {
        match state {
            ProcessState::Running => (
                t(lang, "运行", "Run"),
                theme.status_healthy,
                theme.status_healthy_bg,
            ),
            ProcessState::Sleeping => (
                t(lang, "休眠", "Sleep"),
                theme.text_secondary,
                theme.surface_high,
            ),
            ProcessState::DiskSleep => (
                t(lang, "磁盘", "Disk"),
                theme.status_warning,
                theme.warn_container,
            ),
            ProcessState::Stopped => (
                t(lang, "暂停", "Stop"),
                theme.status_warning,
                theme.warn_container,
            ),
            ProcessState::Zombie => (
                t(lang, "僵尸", "Zombie"),
                theme.status_critical,
                theme.err_container,
            ),
            ProcessState::Idle => (
                t(lang, "空闲", "Idle"),
                theme.text_muted,
                theme.surface_high,
            ),
            ProcessState::Unknown => (
                t(lang, "未知", "Other"),
                theme.text_muted,
                theme.surface_high,
            ),
        }
    }

    fn render_process_badge(
        icon_path: Option<&PathBuf>,
        display_name: &str,
        initials: &str,
        origin: &ProcessOrigin,
        size_px: f32,
        theme: &ThemePalette,
    ) -> AnyElement {
        if let Some(path) = icon_path {
            return div()
                .w(px(size_px))
                .h(px(size_px))
                .flex_shrink_0()
                .rounded(px((size_px * 0.24).clamp(4.0, 9.0)))
                .overflow_hidden()
                .flex()
                .items_center()
                .justify_center()
                .child(img(path.clone()).w(px(size_px)).h(px(size_px)))
                .into_any_element();
        }

        let radius = (size_px * 0.30).clamp(6.0, 10.0);
        let icon_sz = (size_px * 0.58).clamp(11.0, 15.0);
        let font_sz = (size_px * 0.44).clamp(10.0, 13.0);

        match origin {
            ProcessOrigin::SystemDaemon | ProcessOrigin::UserService { .. } => div()
                .w(px(size_px))
                .h(px(size_px))
                .flex_shrink_0()
                .rounded(px(radius))
                .bg(theme.surface_high)
                .flex()
                .items_center()
                .justify_center()
                .text_size(px(icon_sz))
                .line_height(relative(1.0))
                .text_color(theme.text_secondary)
                .child(IconName::ServerCog)
                .into_any_element(),
            ProcessOrigin::Container { .. } => div()
                .w(px(size_px))
                .h(px(size_px))
                .flex_shrink_0()
                .rounded(px(radius))
                .bg(theme.net_cyan_fill)
                .flex()
                .items_center()
                .justify_center()
                .text_size(px(icon_sz))
                .line_height(relative(1.0))
                .text_color(theme.net_cyan)
                .child(IconName::Box)
                .into_any_element(),
            ProcessOrigin::CliProcess => div()
                .w(px(size_px))
                .h(px(size_px))
                .flex_shrink_0()
                .rounded(px(radius))
                .bg(theme.surface_high)
                .flex()
                .items_center()
                .justify_center()
                .text_size(px(icon_sz))
                .line_height(relative(1.0))
                .text_color(theme.text_secondary)
                .child(IconName::Terminal)
                .into_any_element(),
            ProcessOrigin::DesktopApp { .. }
            | ProcessOrigin::Flatpak { .. }
            | ProcessOrigin::Snap { .. } => div()
                .w(px(size_px))
                .h(px(size_px))
                .flex_shrink_0()
                .rounded(px(radius))
                .bg(theme.avatar_color(display_name))
                .flex()
                .items_center()
                .justify_center()
                .text_size(px(font_sz))
                .line_height(relative(1.0))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(gpui_kit::hsla(0.0, 0.0, 1.0, 0.96))
                .child(SharedString::from(initials.to_string()))
                .into_any_element(),
        }
    }

    fn render_horizon_card(
        &self,
        idx: usize,
        ch: HorizonChannel,
        has_right_divider: bool,
        density: UiDensity,
        theme: &ThemePalette,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        const HORIZON_GROUPS: [&str; 5] = [
            "horizon-seg-0",
            "horizon-seg-1",
            "horizon-seg-2",
            "horizon-seg-3",
            "horizon-seg-4",
        ];
        let group_name = HORIZON_GROUPS[idx % HORIZON_GROUPS.len()];

        let (card_min_h, pad_x, pad_y, label_sz, val_sz, sub_sz, wave_h, inner_gap) = match density
        {
            UiDensity::Spacious => (108.0, 18.0, 13.0, 12.5, 23.0, 11.5, 62.0, 5.0),
            UiDensity::Standard => (96.0, 15.0, 11.0, 12.0, 20.5, 11.5, 54.0, 4.0),
            UiDensity::Compact => (86.0, 12.5, 9.5, 11.5, 18.0, 11.0, 48.0, 3.0),
        };

        let metric = ch.metric;
        let is_placeholder = ch.value == "—";
        let hover_tint = if is_placeholder {
            theme.surface_high
        } else {
            ch.color.opacity(if theme.is_dark { 0.06 } else { 0.05 })
        };
        let top_sheen = if is_placeholder {
            theme.border_strong.opacity(0.35)
        } else {
            ch.color.opacity(0.35)
        };
        let dot_color = if is_placeholder {
            theme.border_strong
        } else {
            ch.color
        };
        let value_color = if is_placeholder {
            theme.text_muted
        } else {
            theme.text_primary
        };
        let sub_color = if is_placeholder {
            theme.text_muted
        } else {
            theme.text_secondary
        };
        let wave_stroke = ch.color.opacity(if theme.is_dark { 0.48 } else { 0.52 });
        let wave_fill = ch.color.opacity(if theme.is_dark { 0.11 } else { 0.10 });

        let mut cell = div()
            .id(("lumen-horizon-seg", idx))
            .group(group_name)
            .relative()
            .flex_1()
            .min_w_0()
            .min_h(px(card_min_h))
            .px(px(pad_x))
            .py(px(pad_y))
            .cursor_pointer()
            .overflow_hidden()
            .flex()
            .flex_col()
            .justify_between()
            .hover(move |s| s.bg(hover_tint))
            .on_click(cx.listener(move |this, _ev, _window, cx| {
                this.telemetry.update(cx, |s, cx| {
                    s.open_performance_metric(metric, cx);
                });
            }))
            .child(
                // Subtle 1.5px top edge hover sheen tinted to the channel color (calm at rest)
                div()
                    .absolute()
                    .top_0()
                    .left_0()
                    .right_0()
                    .h(px(1.5))
                    .bg(theme.transparent)
                    .group_hover(group_name, move |s| s.bg(top_sheen)),
            );

        if has_right_divider {
            cell = cell.border_r_1().border_color(theme.border_subtle);
        }

        if !is_placeholder {
            cell = cell.child(
                div()
                    .absolute()
                    .left_0()
                    .right_0()
                    .bottom_0()
                    .h(px(wave_h))
                    .overflow_hidden()
                    .child(ambient_sparkline(
                        ch.spark,
                        ch.max_val,
                        wave_stroke,
                        wave_fill,
                    )),
            );
        }

        let top_row = div()
            .w_full()
            .min_w_0()
            .flex()
            .flex_row()
            .items_center()
            .gap(px(6.5))
            .child(
                div()
                    .w(px(6.5))
                    .h(px(6.5))
                    .flex_shrink_0()
                    .rounded_full()
                    .bg(dot_color),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .overflow_hidden()
                    .whitespace_nowrap()
                    .text_size(px(label_sz))
                    .line_height(gpui_kit::relative(1.25))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(theme.text_secondary)
                    .truncate()
                    .child(SharedString::from(ch.label)),
            );

        let mid_row = div()
            .w_full()
            .min_w_0()
            .overflow_hidden()
            .font_family(mono_font_family())
            .text_size(px(val_sz))
            .line_height(gpui_kit::relative(1.12))
            .font_weight(FontWeight::BOLD)
            .text_color(value_color)
            .whitespace_nowrap()
            .truncate()
            .child(SharedString::from(ch.value));

        let bottom_row = div()
            .w_full()
            .min_w_0()
            .overflow_hidden()
            .whitespace_nowrap()
            .font_family(mono_font_family())
            .text_size(px(sub_sz))
            .line_height(gpui_kit::relative(1.25))
            .text_color(sub_color)
            .truncate()
            .child(SharedString::from(ch.sub));

        let foreground = div()
            .relative()
            .w_full()
            .flex_1()
            .min_w_0()
            .flex()
            .flex_col()
            .justify_between()
            .gap(px(inner_gap))
            .child(top_row)
            .child(mid_row)
            .child(bottom_row);

        cell.child(foreground).into_any_element()
    }

    fn render_lumen_horizon(
        &self,
        snapshot: &SystemSnapshot,
        static_info: &HostStaticInfo,
        vw: f32,
        lang: AppLanguage,
        theme: &ThemePalette,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let density = UiDensity::from_viewport(vw);
        let state = self.telemetry.read(cx);
        let cpu_spark = state.recent_metric_sparkline(MetricKind::Cpu, 48);
        let mem_spark = state.recent_metric_sparkline(MetricKind::Memory, 48);
        let gpu_spark = state.recent_metric_sparkline(MetricKind::Gpu, 48);
        let disk_spark = state.recent_metric_sparkline(MetricKind::Disk, 48);
        let net_spark = state.recent_metric_sparkline(MetricKind::Network, 48);

        let cpu_spark_max =
            (cpu_spark.iter().copied().fold(0.0_f32, f32::max) * 1.5).clamp(15.0, 100.0);
        let gpu_spark_max =
            (gpu_spark.iter().copied().fold(0.0_f32, f32::max) * 1.5).clamp(15.0, 100.0);

        // Dynamic UiDensity scaling (Spacious >= 1760, Standard >= 1360, Compact < 1360)
        // paired with responsive dock topology (5-col >= 1220, 3+2 dual-row 900..1219, 3-col + slim bar < 900).
        let compact_sub = (1220.0..1360.0).contains(&vw);

        let mut cpu_sub_parts = vec![format_freq_mhz(snapshot.cpu.avg_freq_mhz)];
        if let Some(temp) = snapshot.cpu.temp_celsius {
            cpu_sub_parts.push(format!("{temp:.0}°C"));
        }
        if !compact_sub && let Some(power) = snapshot.cpu.power_watts {
            cpu_sub_parts.push(format!("{power:.0}W"));
        }

        let mem_sub = if compact_sub {
            format!(
                "{} {} {}",
                format_bytes(snapshot.memory.total_bytes),
                t(lang, "可用", "Avail"),
                format_bytes(snapshot.memory.available_bytes)
            )
        } else if let Some(ref zram) = snapshot.memory.zram {
            if zram.compr_data_bytes > 0 {
                format!(
                    "{} · ZRAM {:.1}x",
                    format_bytes(snapshot.memory.total_bytes),
                    zram.compression_ratio()
                )
            } else {
                format!(
                    "{} · {} {}",
                    format_bytes(snapshot.memory.total_bytes),
                    t(lang, "可用", "Avail"),
                    format_bytes(snapshot.memory.available_bytes)
                )
            }
        } else if snapshot.memory.swap_used_bytes > 0 {
            format!(
                "{} · Swap {}",
                format_bytes(snapshot.memory.total_bytes),
                format_bytes(snapshot.memory.swap_used_bytes)
            )
        } else {
            format!(
                "{} · {} {}",
                format_bytes(snapshot.memory.total_bytes),
                t(lang, "可用", "Avail"),
                format_bytes(snapshot.memory.available_bytes)
            )
        };

        let (gpu_label, gpu_val, gpu_sub) = if let Some(gpu) = snapshot.gpus.first() {
            let mut parts = vec![if compact_sub {
                format_bytes(gpu.vram_used_bytes)
            } else {
                format!("VRAM {}", format_bytes(gpu.vram_used_bytes))
            }];
            if let Some(t_c) = gpu.temp_celsius {
                parts.push(format!("{t_c:.0}°C"));
            }
            if !compact_sub && let Some(w) = gpu.power_watts {
                parts.push(format!("{w:.0}W"));
            }
            (
                compact_gpu_model(&gpu.name),
                format_pct(gpu.busy_pct),
                parts.join(" · "),
            )
        } else {
            (
                "GPU".into(),
                "—".into(),
                t(lang, "未检测到独立显卡", "No discrete GPU").into(),
            )
        };

        let disk_label = snapshot
            .disks
            .first()
            .map(|d| compact_disk_model(&d.model, &d.name))
            .unwrap_or_else(|| t(lang, "磁盘", "Disk").into());
        let disk_read: u64 = snapshot.disks.iter().map(|d| d.read_bps).sum();
        let disk_write: u64 = snapshot.disks.iter().map(|d| d.write_bps).sum();
        let disk_max_raw = disk_spark.iter().copied().fold(32.0_f32 * 1024.0, f32::max) * 1.15;
        let disk_spark_lifted: Vec<f32> =
            disk_spark.into_iter().map(|v| v.max(0.0).sqrt()).collect();
        let disk_max = disk_max_raw.sqrt();

        let nic = snapshot
            .networks
            .iter()
            .find(|n| !n.is_virtual && n.is_up)
            .or_else(|| snapshot.networks.first());
        let net_label = nic
            .map(|n| compact_nic_model(n.model.as_deref(), &n.interface))
            .unwrap_or_else(|| t(lang, "网络", "Network").into());
        let net_rx = snapshot.total_net_rx_bps();
        let net_tx = snapshot.total_net_tx_bps();
        let net_max_raw = net_spark.iter().copied().fold(8.0_f32 * 1024.0, f32::max) * 1.15;
        let net_spark_lifted: Vec<f32> = net_spark.into_iter().map(|v| v.max(0.0).sqrt()).collect();
        let net_max = net_max_raw.sqrt();

        let cpu_ch = HorizonChannel {
            metric: MetricKind::Cpu,
            label: compact_cpu_model(&static_info.cpu_model),
            value: format_pct(snapshot.cpu.total_pct),
            sub: cpu_sub_parts.join(" · "),
            color: theme.cpu_blue,
            spark: cpu_spark,
            max_val: cpu_spark_max,
        };
        let mem_ch = HorizonChannel {
            metric: MetricKind::Memory,
            label: compact_memory_label(static_info.memory_spec.as_deref()),
            value: format_bytes(snapshot.memory.used_bytes),
            sub: mem_sub,
            color: theme.mem_violet,
            spark: mem_spark,
            max_val: 100.0,
        };
        let gpu_ch = HorizonChannel {
            metric: MetricKind::Gpu,
            label: gpu_label,
            value: gpu_val,
            sub: gpu_sub,
            color: theme.gpu_emerald,
            spark: gpu_spark,
            max_val: gpu_spark_max,
        };
        let disk_ch = HorizonChannel {
            metric: MetricKind::Disk,
            label: disk_label.clone(),
            value: format_bps(disk_read.saturating_add(disk_write)),
            sub: format!("R {} · W {}", format_bps(disk_read), format_bps(disk_write)),
            color: theme.disk_amber,
            spark: disk_spark_lifted,
            max_val: disk_max,
        };
        let net_ch = HorizonChannel {
            metric: MetricKind::Network,
            label: net_label.clone(),
            value: format_bps(net_rx.saturating_add(net_tx)),
            sub: format!(
                "{} {} · {} {}",
                t(lang, "收", "RX"),
                format_bps(net_rx),
                t(lang, "发", "TX"),
                format_bps(net_tx)
            ),
            color: theme.net_cyan,
            spark: net_spark_lifted,
            max_val: net_max,
        };

        let outer_px = 16.0_f32;
        let outer_py = match density {
            UiDensity::Compact => 10.0,
            UiDensity::Standard => 11.0,
            UiDensity::Spacious => 12.0,
        };

        let outer = div()
            .w_full()
            .flex_shrink_0()
            .px(px(outer_px))
            .py(px(outer_py))
            .border_b_1()
            .border_color(theme.border_subtle)
            .flex()
            .flex_col()
            .gap(px(8.0));

        let make_dock = || {
            let mut dock = div()
                .w_full()
                .rounded(px(SHAPE_MD))
                .bg(theme.surface_container)
                .border_1()
                .border_color(theme.border_subtle)
                .overflow_hidden()
                .flex()
                .flex_row();
            if !theme.is_dark {
                dock = dock.shadow_xs();
            }
            dock
        };

        if vw >= 1220.0 {
            outer.child(
                make_dock()
                    .child(self.render_horizon_card(0, cpu_ch, true, density, theme, cx))
                    .child(self.render_horizon_card(1, mem_ch, true, density, theme, cx))
                    .child(self.render_horizon_card(2, gpu_ch, true, density, theme, cx))
                    .child(self.render_horizon_card(3, disk_ch, true, density, theme, cx))
                    .child(self.render_horizon_card(4, net_ch, false, density, theme, cx)),
            )
        } else if vw >= 900.0 {
            outer
                .child(
                    make_dock()
                        .child(self.render_horizon_card(0, cpu_ch, true, density, theme, cx))
                        .child(self.render_horizon_card(1, mem_ch, true, density, theme, cx))
                        .child(self.render_horizon_card(2, gpu_ch, false, density, theme, cx)),
                )
                .child(
                    make_dock()
                        .child(self.render_horizon_card(3, disk_ch, true, density, theme, cx))
                        .child(self.render_horizon_card(4, net_ch, false, density, theme, cx)),
                )
        } else {
            let text_secondary = theme.text_secondary;
            let text_primary = theme.text_primary;
            let border_subtle = theme.border_subtle;
            let is_dark = theme.is_dark;
            let compact_seg = |id: &'static str,
                               metric: MetricKind,
                               has_right_divider: bool,
                               dot_color: Hsla,
                               label: String,
                               val: String,
                               cx: &mut Context<Self>| {
                let hover_tint = dot_color.opacity(if is_dark { 0.06 } else { 0.05 });
                let mut seg = div()
                    .id(id)
                    .flex_1()
                    .min_w_0()
                    .min_h(px(34.0))
                    .px(px(12.5))
                    .py(px(6.0))
                    .cursor_pointer()
                    .hover(move |s| s.bg(hover_tint))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.telemetry.update(cx, |s, cx| {
                            s.open_performance_metric(metric, cx);
                        });
                    }))
                    .flex()
                    .flex_row()
                    .items_center()
                    .justify_between()
                    .gap(px(6.0))
                    .child(
                        div()
                            .flex()
                            .flex_row()
                            .items_center()
                            .gap(px(6.0))
                            .min_w_0()
                            .overflow_hidden()
                            .child(
                                div()
                                    .w(px(6.0))
                                    .h(px(6.0))
                                    .flex_shrink_0()
                                    .rounded_full()
                                    .bg(dot_color),
                            )
                            .child(
                                div()
                                    .min_w_0()
                                    .overflow_hidden()
                                    .whitespace_nowrap()
                                    .text_size(px(11.5))
                                    .line_height(gpui_kit::relative(1.3))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(text_secondary)
                                    .truncate()
                                    .child(SharedString::from(label)),
                            ),
                    )
                    .child(
                        div()
                            .flex_shrink_0()
                            .font_family(mono_font_family())
                            .text_size(px(12.0))
                            .line_height(gpui_kit::relative(1.3))
                            .font_weight(FontWeight::BOLD)
                            .text_color(text_primary)
                            .whitespace_nowrap()
                            .child(SharedString::from(val)),
                    );
                if has_right_divider {
                    seg = seg.border_r_1().border_color(border_subtle);
                }
                seg
            };
            outer
                .child(
                    make_dock()
                        .child(self.render_horizon_card(0, cpu_ch, true, density, theme, cx))
                        .child(self.render_horizon_card(1, mem_ch, true, density, theme, cx))
                        .child(self.render_horizon_card(2, gpu_ch, false, density, theme, cx)),
                )
                .child(
                    make_dock()
                        .child(compact_seg(
                            "lumen-horizon-compact-disk",
                            MetricKind::Disk,
                            true,
                            theme.disk_amber,
                            disk_label,
                            format_bps(disk_read.saturating_add(disk_write)),
                            cx,
                        ))
                        .child(compact_seg(
                            "lumen-horizon-compact-net",
                            MetricKind::Network,
                            false,
                            theme.net_cyan,
                            net_label,
                            format_bps(net_rx.saturating_add(net_tx)),
                            cx,
                        )),
                )
        }
    }

    fn render_control_strip(
        &self,
        snapshot: &SystemSnapshot,
        tier: TableTier,
        is_frozen: bool,
        lang: AppLanguage,
        theme: &ThemePalette,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let view_modes = [
            (
                ProcessViewMode::AppGrouped,
                t(lang, "应用归组", "App Groups"),
            ),
            (ProcessViewMode::Tree, t(lang, "进程树", "Tree")),
            (ProcessViewMode::Flat, t(lang, "平铺列表", "Flat")),
        ];
        let scope_filters = [
            (ProcessScopeFilter::All, t(lang, "全部作用域", "All Scopes")),
            (
                ProcessScopeFilter::DesktopApps,
                t(lang, "桌面应用", "Desktop Apps"),
            ),
            (
                ProcessScopeFilter::SandboxAndContainers,
                t(lang, "Flatpak / 容器", "Sandbox & Containers"),
            ),
        ];

        let current_mode = self.query.mode;
        let current_scope = self.query.scope;
        let menu_frozen = self.context_menu.is_some();
        let studio_open = !self.studio_collapsed;
        let hover_bg = theme.surface_high;
        let hover_text = theme.text_primary;
        let border_subtle = theme.border_subtle;
        let border_strong = theme.border_strong;
        let pill_h = 32.0_f32;
        let pill_px = if tier == TableTier::S { 9.5 } else { 11.0 };

        let selected_mode_idx = view_modes
            .iter()
            .position(|(m, _)| *m == current_mode)
            .unwrap_or(0);
        let weak_mode = cx.entity().downgrade();
        let mut mode_segmented = TabBar::new("proc-view-mode-tabs")
            .segmented()
            .h(px(pill_h))
            .flex_shrink_0()
            .bg(theme.glass_cluster_bg)
            .rounded(px(SHAPE_MD))
            .border_1()
            .border_color(theme.glass_outer_edge)
            .selected_index(selected_mode_idx)
            .on_click(move |ix, _window, cx| {
                if let Some(&(mode, _)) = view_modes.get(*ix) {
                    let _ = weak_mode.update(cx, |this, cx| {
                        if this.query.mode != mode {
                            this.query.mode = mode;
                            this.bump_structure_rev();
                            cx.notify();
                        }
                    });
                }
            });
        if !theme.is_dark {
            mode_segmented = mode_segmented.shadow_xs();
        }
        for &(mode, label) in &view_modes {
            let active = current_mode == mode;
            mode_segmented = mode_segmented.child(
                Tab::new().aria_label(label).child(
                    div()
                        .text_size(px(12.0))
                        .font_weight(if active {
                            FontWeight::SEMIBOLD
                        } else {
                            FontWeight::MEDIUM
                        })
                        .whitespace_nowrap()
                        .child(label),
                ),
            );
        }

        let selected_scope_idx = scope_filters
            .iter()
            .position(|(s, _)| *s == current_scope)
            .unwrap_or(0);
        let weak_scope = cx.entity().downgrade();
        let mut scope_segmented = TabBar::new("proc-scope-filter-tabs")
            .segmented()
            .h(px(pill_h))
            .flex_shrink_0()
            .bg(theme.glass_cluster_bg)
            .rounded(px(SHAPE_MD))
            .border_1()
            .border_color(theme.glass_outer_edge)
            .selected_index(selected_scope_idx)
            .on_click(move |ix, _window, cx| {
                if let Some(&(scope, _)) = scope_filters.get(*ix) {
                    let _ = weak_scope.update(cx, |this, cx| {
                        if this.query.scope != scope {
                            this.query.scope = scope;
                            this.bump_structure_rev();
                            cx.notify();
                        }
                    });
                }
            });
        if !theme.is_dark {
            scope_segmented = scope_segmented.shadow_xs();
        }
        for &(scope, label) in &scope_filters {
            let active = current_scope == scope;
            scope_segmented = scope_segmented.child(
                Tab::new().aria_label(label).child(
                    div()
                        .text_size(px(12.0))
                        .font_weight(if active {
                            FontWeight::SEMIBOLD
                        } else {
                            FontWeight::MEDIUM
                        })
                        .whitespace_nowrap()
                        .child(label),
                ),
            );
        }

        let divider = || {
            div()
                .w(px(1.0))
                .h(px(18.0))
                .mx(px(2.0))
                .bg(theme.outline_variant)
                .flex_shrink_0()
        };

        let mut left_controls = div()
            .flex()
            .flex_row()
            .flex_wrap()
            .items_center()
            .gap(px(if tier == TableTier::S { 6.0 } else { 8.0 }))
            .child(mode_segmented)
            .child(scope_segmented)
            .child(divider());

        // Expand All / Collapse All control for hierarchical views
        if matches!(
            current_mode,
            ProcessViewMode::AppGrouped | ProcessViewMode::Tree
        ) {
            let expand_all = self.query.expand_all;
            let mut expand_chip = div()
                .id("proc-expand-all-chip")
                .h(px(pill_h))
                .px(px(pill_px))
                .flex_shrink_0()
                .rounded(px(SHAPE_SM))
                .border_1()
                .border_color(if expand_all {
                    theme.glass_outer_edge
                } else {
                    border_subtle
                })
                .flex()
                .items_center()
                .justify_center()
                .cursor_pointer()
                .text_size(px(12.0))
                .font_weight(if expand_all {
                    FontWeight::SEMIBOLD
                } else {
                    FontWeight::MEDIUM
                })
                .text_color(if expand_all {
                    theme.text_primary
                } else {
                    theme.text_secondary
                })
                .whitespace_nowrap()
                .hover(move |s| {
                    if expand_all {
                        s.border_color(border_strong)
                    } else {
                        s.bg(hover_bg)
                            .border_color(border_strong)
                            .text_color(hover_text)
                    }
                })
                .on_click(cx.listener(|this, _ev, _window, cx| {
                    this.toggle_expand_all(cx);
                }));
            if expand_all {
                expand_chip = expand_chip.bg(glass_slider_bg(theme));
                if !theme.is_dark {
                    expand_chip = expand_chip.shadow_xs();
                }
            } else {
                expand_chip = expand_chip.bg(theme.glass_cluster_bg);
            }
            left_controls = left_controls.child(expand_chip.child(if expand_all {
                t(lang, "全部折叠", "Collapse All")
            } else {
                t(lang, "全部展开", "Expand All")
            }));
        }

        // Freeze order control
        let is_hover_locked = !menu_frozen && !is_frozen && self.list_hovered;
        let show_pause_icon = menu_frozen || is_frozen || is_hover_locked;
        let freeze_fg = if menu_frozen {
            theme.status_warning
        } else if is_frozen {
            theme.text_primary
        } else {
            theme.text_secondary
        };
        let freeze_border = if menu_frozen {
            gpui_kit::hsla(
                theme.status_warning.h,
                theme.status_warning.s,
                theme.status_warning.l,
                0.35,
            )
        } else if is_frozen {
            theme.glass_outer_edge
        } else {
            border_subtle
        };
        let mut freeze_chip = div()
            .id("proc-freeze-chip")
            .h(px(pill_h))
            .px(px(pill_px))
            .flex_shrink_0()
            .rounded(px(SHAPE_SM))
            .border_1()
            .border_color(freeze_border)
            .cursor_pointer()
            .flex()
            .flex_row()
            .items_center()
            .justify_center()
            .gap(px(5.0))
            .text_size(px(12.0))
            .font_weight(if is_frozen || menu_frozen || is_hover_locked {
                FontWeight::SEMIBOLD
            } else {
                FontWeight::MEDIUM
            })
            .text_color(freeze_fg)
            .whitespace_nowrap()
            .hover(move |s| s.bg(hover_bg).border_color(border_strong))
            .on_click(cx.listener(|this, _ev, _window, cx| {
                this.telemetry.update(cx, |s, cx| s.toggle_freeze(cx));
            }));
        if menu_frozen {
            freeze_chip = freeze_chip.bg(theme.warn_container);
        } else if is_frozen {
            freeze_chip = freeze_chip.bg(glass_slider_bg(theme));
            if !theme.is_dark {
                freeze_chip = freeze_chip.shadow_xs();
            }
        } else {
            freeze_chip = freeze_chip.bg(theme.glass_cluster_bg);
        }
        if show_pause_icon {
            freeze_chip = freeze_chip.child(
                div()
                    .flex()
                    .items_center()
                    .justify_center()
                    .text_size(px(11.5))
                    .child(IconName::Pause),
            );
        }
        left_controls = left_controls.child(freeze_chip.child(if menu_frozen {
            t(lang, "右键锁定", "Menu Locked")
        } else if is_frozen {
            t(lang, "已冻结行序", "Order Frozen")
        } else if is_hover_locked {
            t(lang, "悬停稳态", "Hover Locked")
        } else {
            t(lang, "冻结行序", "Freeze Order")
        }));

        // Studio sidebar toggle control (XL / L docked mode)
        if !tier.uses_overlay_inspector() {
            let mut studio_chip = div()
                .id("proc-studio-toggle")
                .h(px(pill_h))
                .px(px(pill_px))
                .flex_shrink_0()
                .rounded(px(SHAPE_SM))
                .border_1()
                .border_color(if studio_open {
                    theme.glass_outer_edge
                } else {
                    border_subtle
                })
                .flex()
                .items_center()
                .justify_center()
                .cursor_pointer()
                .text_size(px(12.0))
                .font_weight(if studio_open {
                    FontWeight::SEMIBOLD
                } else {
                    FontWeight::MEDIUM
                })
                .text_color(if studio_open {
                    theme.text_primary
                } else {
                    theme.text_secondary
                })
                .whitespace_nowrap()
                .hover(move |s| {
                    if studio_open {
                        s.border_color(border_strong)
                    } else {
                        s.bg(hover_bg)
                            .border_color(border_strong)
                            .text_color(hover_text)
                    }
                })
                .on_click(cx.listener(|this, _ev, _window, cx| {
                    this.studio_collapsed = !this.studio_collapsed;
                    cx.notify();
                }));
            if studio_open {
                studio_chip = studio_chip.bg(glass_slider_bg(theme));
                if !theme.is_dark {
                    studio_chip = studio_chip.shadow_xs();
                }
            } else {
                studio_chip = studio_chip.bg(theme.glass_cluster_bg);
            }
            left_controls =
                left_controls.child(studio_chip.child(t(lang, "详情边栏", "Inspector")));
        }

        let mut bar = div()
            .flex()
            .flex_row()
            .flex_wrap()
            .items_center()
            .justify_between()
            .gap(px(8.0))
            .child(left_controls);

        if tier != TableTier::S {
            let total_procs = snapshot.processes.len();
            let total_threads: u64 = snapshot.processes.iter().map(|p| p.threads as u64).sum();
            bar = bar.child(
                div()
                    .h(px(pill_h))
                    .flex_shrink_0()
                    .flex()
                    .items_center()
                    .font_family(mono_font_family())
                    .text_size(px(12.0))
                    .text_color(theme.text_muted)
                    .whitespace_nowrap()
                    .child(if lang.is_zh() {
                        format!(
                            "{total_procs} 进程 · {total_threads} 线程 · 运行 {}",
                            format_uptime(snapshot.uptime_secs)
                        )
                    } else {
                        format!(
                            "{total_procs} procs · {total_threads} threads · Up {}",
                            format_uptime(snapshot.uptime_secs)
                        )
                    }),
            );
        }

        bar
    }

    fn render_table_header(
        &self,
        tier: TableTier,
        lang: AppLanguage,
        theme: &ThemePalette,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let sort_icon = |col: ProcessSortColumn| -> Option<IconName> {
            if self.query.sort_by == col {
                Some(match self.query.sort_dir {
                    SortDirection::Desc => IconName::ChevronDown,
                    SortDirection::Asc => IconName::ChevronUp,
                })
            } else {
                None
            }
        };

        let sort_color = |col: ProcessSortColumn| -> Hsla {
            if self.query.sort_by == col {
                theme.accent
            } else {
                theme.text_muted
            }
        };
        let sort_weight = |_col: ProcessSortColumn| -> FontWeight { FontWeight::SEMIBOLD };
        let hover_text = theme.text_primary;
        let accent = theme.accent;

        let render_sort_chevron = |col: ProcessSortColumn| {
            sort_icon(col).map(|icon| {
                div()
                    .w(px(12.0))
                    .h(px(12.0))
                    .flex_shrink_0()
                    .flex()
                    .items_center()
                    .justify_center()
                    .text_size(px(11.5))
                    .line_height(relative(1.0))
                    .text_color(accent)
                    .child(icon)
            })
        };

        // 13px horizontal padding matches row's 12px padding + 1px border for pixel-exact column alignment.
        let mut header = div()
            .h(px(32.0))
            .flex_shrink_0()
            .flex()
            .flex_row()
            .items_center()
            .gap(px(8.0))
            .px(px(13.0))
            .border_b_1()
            .border_color(theme.border_subtle)
            .text_size(px(11.5))
            .font_weight(FontWeight::SEMIBOLD)
            .text_color(theme.text_muted)
            .child(
                div()
                    .id("sort-name")
                    .flex_1()
                    .min_w_0()
                    .h_full()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap(px(4.0))
                    .cursor_pointer()
                    .whitespace_nowrap()
                    .font_weight(sort_weight(ProcessSortColumn::Name))
                    .text_color(sort_color(ProcessSortColumn::Name))
                    .hover(move |s| s.text_color(hover_text))
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.toggle_sort(ProcessSortColumn::Name, cx);
                    }))
                    .child(t(lang, "应用 / 进程", "App / Process"))
                    .children(render_sort_chevron(ProcessSortColumn::Name)),
            );

        if matches!(tier, TableTier::Xl | TableTier::L) {
            header = header.child(
                div()
                    .id("sort-pid")
                    .w(px(tier.pid_col_w()))
                    .h_full()
                    .flex_shrink_0()
                    .flex()
                    .flex_row()
                    .items_center()
                    .justify_end()
                    .gap(px(3.0))
                    .cursor_pointer()
                    .whitespace_nowrap()
                    .font_weight(sort_weight(ProcessSortColumn::Pid))
                    .text_color(sort_color(ProcessSortColumn::Pid))
                    .hover(move |s| s.text_color(hover_text))
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.toggle_sort(ProcessSortColumn::Pid, cx);
                    }))
                    .children(render_sort_chevron(ProcessSortColumn::Pid))
                    .child("PID"),
            );
        }

        if tier == TableTier::Xl {
            header = header
                .child(
                    div()
                        .w(px(tier.user_col_w()))
                        .h_full()
                        .flex_shrink_0()
                        .flex()
                        .items_center()
                        .whitespace_nowrap()
                        .child(t(lang, "用户", "User")),
                )
                .child(
                    div()
                        .w(px(tier.state_col_w()))
                        .h_full()
                        .flex_shrink_0()
                        .flex()
                        .items_center()
                        .whitespace_nowrap()
                        .child(t(lang, "状态", "State")),
                );
        }

        header = header
            .child(
                div()
                    .id("sort-cpu")
                    .w(px(tier.cpu_col_w()))
                    .h_full()
                    .flex_shrink_0()
                    .flex()
                    .flex_row()
                    .items_center()
                    .justify_end()
                    .gap(px(3.0))
                    .cursor_pointer()
                    .whitespace_nowrap()
                    .font_weight(sort_weight(ProcessSortColumn::Cpu))
                    .text_color(sort_color(ProcessSortColumn::Cpu))
                    .hover(move |s| s.text_color(hover_text))
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.toggle_sort(ProcessSortColumn::Cpu, cx);
                    }))
                    .children(render_sort_chevron(ProcessSortColumn::Cpu))
                    .child("CPU"),
            )
            .child(
                div()
                    .id("sort-mem")
                    .w(px(tier.mem_col_w()))
                    .h_full()
                    .flex_shrink_0()
                    .flex()
                    .flex_row()
                    .items_center()
                    .justify_end()
                    .gap(px(3.0))
                    .cursor_pointer()
                    .whitespace_nowrap()
                    .font_weight(sort_weight(ProcessSortColumn::MemoryPrivate))
                    .text_color(sort_color(ProcessSortColumn::MemoryPrivate))
                    .hover(move |s| s.text_color(hover_text))
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.toggle_sort(ProcessSortColumn::MemoryPrivate, cx);
                    }))
                    .children(render_sort_chevron(ProcessSortColumn::MemoryPrivate))
                    .child(t(lang, "独占内存", "Memory")),
            );

        if matches!(tier, TableTier::Xl | TableTier::L) {
            header = header.child(
                div()
                    .id("sort-disk")
                    .w(px(tier.disk_col_w()))
                    .h_full()
                    .flex_shrink_0()
                    .flex()
                    .flex_row()
                    .items_center()
                    .justify_end()
                    .gap(px(3.0))
                    .cursor_pointer()
                    .whitespace_nowrap()
                    .font_weight(sort_weight(ProcessSortColumn::DiskIo))
                    .text_color(sort_color(ProcessSortColumn::DiskIo))
                    .hover(move |s| s.text_color(hover_text))
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.toggle_sort(ProcessSortColumn::DiskIo, cx);
                    }))
                    .children(render_sort_chevron(ProcessSortColumn::DiskIo))
                    .child(t(lang, "磁盘 I/O", "Disk I/O")),
            );
        }

        if matches!(tier, TableTier::Xl | TableTier::L | TableTier::M) {
            header = header.child(
                div()
                    .id("sort-gpu")
                    .w(px(tier.gpu_col_w()))
                    .h_full()
                    .flex_shrink_0()
                    .flex()
                    .flex_row()
                    .items_center()
                    .justify_end()
                    .gap(px(3.0))
                    .cursor_pointer()
                    .whitespace_nowrap()
                    .font_weight(sort_weight(ProcessSortColumn::Gpu))
                    .text_color(sort_color(ProcessSortColumn::Gpu))
                    .hover(move |s| s.text_color(hover_text))
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.toggle_sort(ProcessSortColumn::Gpu, cx);
                    }))
                    .children(render_sort_chevron(ProcessSortColumn::Gpu))
                    .child("GPU"),
            );
        }

        if tier == TableTier::Xl {
            header = header.child(
                div()
                    .w(px(tier.threads_col_w()))
                    .h_full()
                    .flex_shrink_0()
                    .flex()
                    .items_center()
                    .justify_end()
                    .whitespace_nowrap()
                    .child(t(lang, "线程", "Threads")),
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
        lang: AppLanguage,
        theme: &ThemePalette,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let identity = row.primary_id;
        let display_name_for_menu = row.display_name.clone();
        let nice = meta.nice;
        let cgroup = meta.cgroup.clone();
        let initials = row.avatar_initials.clone();
        let mode = self.query.mode;
        let depth_clamped = row.depth.min(5);
        let is_child_row = depth_clamped > 0;
        let is_hierarchical = matches!(mode, ProcessViewMode::AppGrouped | ProcessViewMode::Tree);
        let has_children = (row.is_group && row.child_count > 1)
            || (mode == ProcessViewMode::Tree && row.descendant_count > 0);

        let cpu_color = Self::heat_color(row.cpu_heat, theme, theme.cpu_blue);
        let mem_color = Self::heat_color(row.mem_heat, theme, theme.mem_violet);

        let row_bg = if is_selected {
            theme.row_selected
        } else if is_child_row {
            gpui_kit::hsla(
                theme.surface_container.h,
                theme.surface_container.s,
                theme.surface_container.l,
                if theme.is_dark { 0.44 } else { 0.52 },
            )
        } else if idx % 2 == 1 {
            gpui_kit::hsla(
                theme.surface_container.h,
                theme.surface_container.s,
                theme.surface_container.l,
                if theme.is_dark { 0.24 } else { 0.36 },
            )
        } else {
            theme.transparent
        };
        let hover_bg = if is_selected {
            theme.row_selected
        } else {
            theme.row_hover
        };
        let row_border = if is_selected {
            theme
                .accent
                .opacity(if theme.is_dark { 0.32 } else { 0.28 })
        } else {
            theme.transparent
        };
        let hover_border = if is_selected {
            theme
                .accent
                .opacity(if theme.is_dark { 0.44 } else { 0.38 })
        } else {
            theme.border_subtle
        };
        let chevron_hover_bg = gpui_kit::hsla(
            theme.text_primary.h,
            theme.text_primary.s,
            theme.text_primary.l,
            if theme.is_dark { 0.10 } else { 0.07 },
        );
        let chevron_hover_fg = theme.text_primary;
        let rail_inner_color = gpui_kit::hsla(
            theme.text_muted.h,
            theme.text_muted.s,
            theme.text_muted.l,
            if theme.is_dark { 0.34 } else { 0.28 },
        );
        let rail_outer_color = gpui_kit::hsla(
            theme.text_muted.h,
            theme.text_muted.s,
            theme.text_muted.l,
            if theme.is_dark { 0.16 } else { 0.14 },
        );
        let count_pill_bg = gpui_kit::hsla(
            theme.text_primary.h,
            theme.text_primary.s,
            theme.text_primary.l,
            if theme.is_dark { 0.08 } else { 0.055 },
        );

        let mut name_cell = div()
            .flex_1()
            .min_w_0()
            .overflow_hidden()
            .flex()
            .flex_row()
            .items_center()
            .gap(px(6.0));

        // Structured multi-level vertical indentation rails for nested tree / group rows
        if is_hierarchical && depth_clamped > 0 {
            let mut rails = div().flex().flex_row().items_center().flex_shrink_0();
            for level in 0..depth_clamped {
                let is_innermost = level + 1 == depth_clamped;
                let rail_color = if is_innermost {
                    rail_inner_color
                } else {
                    rail_outer_color
                };
                rails = rails.child(
                    div()
                        .w(px(16.0))
                        .h(px(36.0))
                        .flex_shrink_0()
                        .flex()
                        .items_center()
                        .justify_center()
                        .child(div().w(px(1.0)).h(px(24.0)).rounded_full().bg(rail_color)),
                );
            }
            name_cell = name_cell.child(rails);
        }

        if is_hierarchical {
            if has_children {
                let row_key_for_toggle = row.row_key.clone();
                let is_group = row.is_group;
                let chevron_icon = if row.is_expanded {
                    IconName::ChevronDown
                } else {
                    IconName::ChevronRight
                };
                name_cell = name_cell.child(
                    div()
                        .id(("proc-chevron", idx))
                        .w(px(22.0))
                        .h(px(22.0))
                        .flex_shrink_0()
                        .rounded(px(6.0))
                        .flex()
                        .items_center()
                        .justify_center()
                        .cursor_pointer()
                        .text_size(px(12.5))
                        .line_height(relative(1.0))
                        .text_color(theme.text_secondary)
                        .hover(move |s| s.bg(chevron_hover_bg).text_color(chevron_hover_fg))
                        .on_mouse_down(MouseButton::Left, |_ev, _window, cx| {
                            cx.stop_propagation();
                        })
                        .on_click(cx.listener(move |this, _ev, _window, cx| {
                            cx.stop_propagation();
                            this.toggle_row_expand(
                                is_group,
                                row_key_for_toggle.clone(),
                                identity,
                                cx,
                            );
                        }))
                        .child(chevron_icon),
                );
            } else if is_child_row {
                name_cell = name_cell.child(
                    div()
                        .w(px(22.0))
                        .h(px(22.0))
                        .flex_shrink_0()
                        .flex()
                        .items_center()
                        .justify_center()
                        .child(
                            div()
                                .w(px(7.0))
                                .h(px(1.0))
                                .rounded_full()
                                .bg(rail_inner_color),
                        ),
                );
            } else {
                name_cell = name_cell.child(div().w(px(22.0)).h(px(22.0)).flex_shrink_0());
            }
        }

        name_cell = name_cell
            .child(Self::render_process_badge(
                meta.icon_path.as_ref(),
                &row.display_name,
                &initials,
                &meta.origin,
                if is_child_row { 18.0 } else { 22.0 },
                theme,
            ))
            .child(
                div()
                    .min_w_0()
                    .overflow_hidden()
                    .whitespace_nowrap()
                    .text_size(px(if is_child_row { 12.5 } else { 13.0 }))
                    .font_weight(if is_child_row {
                        FontWeight::MEDIUM
                    } else {
                        FontWeight::SEMIBOLD
                    })
                    .text_color(if is_child_row {
                        theme.text_secondary
                    } else {
                        theme.text_primary
                    })
                    .truncate()
                    .child(SharedString::from(row.display_name.clone())),
            );

        if mode == ProcessViewMode::Tree && row.descendant_count > 0 {
            name_cell = name_cell.child(
                div()
                    .h(px(17.0))
                    .min_w(px(20.0))
                    .flex_shrink_0()
                    .px(px(5.0))
                    .rounded(px(SHAPE_XS))
                    .bg(count_pill_bg)
                    .flex()
                    .items_center()
                    .justify_center()
                    .font_family(mono_font_family())
                    .text_size(px(10.5))
                    .line_height(relative(1.0))
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(theme.text_muted)
                    .whitespace_nowrap()
                    .child(format!("+{}", row.descendant_count)),
            );
        } else if row.is_group && row.child_count > 1 {
            name_cell = name_cell.child(
                div()
                    .h(px(17.0))
                    .min_w(px(20.0))
                    .flex_shrink_0()
                    .px(px(5.0))
                    .rounded(px(SHAPE_XS))
                    .bg(count_pill_bg)
                    .flex()
                    .items_center()
                    .justify_center()
                    .font_family(mono_font_family())
                    .text_size(px(10.5))
                    .line_height(relative(1.0))
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(theme.text_muted)
                    .whitespace_nowrap()
                    .child(format!("{}", row.child_count)),
            );
        }

        if matches!(tier, TableTier::Xl | TableTier::L) {
            name_cell = name_cell.child(
                div()
                    .h(px(18.0))
                    .flex_shrink_0()
                    .px(px(6.0))
                    .rounded(px(SHAPE_XS))
                    .bg(theme.surface_container)
                    .border_1()
                    .border_color(theme.border_subtle)
                    .flex()
                    .items_center()
                    .justify_center()
                    .text_size(px(11.0))
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(theme.text_muted)
                    .whitespace_nowrap()
                    .child(SharedString::from(row.origin.badge_label().to_string())),
            );
        }

        let mut row_el = div()
            .id(("proc-row", idx))
            .relative()
            .h(px(38.0))
            .flex_shrink_0()
            .flex()
            .flex_row()
            .items_center()
            .gap(px(8.0))
            .px(px(12.0))
            .rounded(px(10.0))
            .bg(row_bg)
            .border_1()
            .border_color(row_border)
            .cursor_pointer()
            .hover(move |s| s.bg(hover_bg).border_color(hover_border))
            .on_click(cx.listener(move |this, _ev, _window, cx| {
                this.studio_collapsed = false;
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
            );

        if is_selected {
            row_el = row_el.child(
                div()
                    .absolute()
                    .left(px(2.5))
                    .top(px(7.0))
                    .bottom(px(7.0))
                    .w(px(2.5))
                    .rounded_full()
                    .bg(theme.accent),
            );
        }

        row_el = row_el.child(name_cell);

        if matches!(tier, TableTier::Xl | TableTier::L) {
            row_el = row_el.child(
                div()
                    .w(px(tier.pid_col_w()))
                    .flex_shrink_0()
                    .flex()
                    .items_center()
                    .justify_end()
                    .font_family(mono_font_family())
                    .text_size(px(12.0))
                    .text_color(theme.text_secondary)
                    .whitespace_nowrap()
                    .child(identity.pid.to_string()),
            );
        }

        if tier == TableTier::Xl {
            let (st_label, st_fg, st_bg) = Self::process_state_badge(meta.state, lang, theme);
            row_el = row_el
                .child(
                    div()
                        .w(px(tier.user_col_w()))
                        .flex_shrink_0()
                        .overflow_hidden()
                        .whitespace_nowrap()
                        .text_size(px(12.0))
                        .text_color(theme.text_secondary)
                        .truncate()
                        .child(SharedString::from(meta.user.clone())),
                )
                .child(
                    div()
                        .w(px(tier.state_col_w()))
                        .flex_shrink_0()
                        .flex()
                        .items_center()
                        .child(
                            div()
                                .flex_shrink_0()
                                .px(px(6.0))
                                .py(px(1.5))
                                .rounded(px(SHAPE_XS))
                                .bg(st_bg)
                                .text_size(px(11.5))
                                .line_height(relative(1.1))
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(st_fg)
                                .whitespace_nowrap()
                                .child(st_label),
                        ),
                );
        }

        let cpu_w = tier.cpu_col_w();
        let cpu_bar_w = tier.cpu_bar_w();
        let mem_w = tier.mem_col_w();
        let mem_bar_w = tier.mem_bar_w();
        let cpu_idle = row.cpu_pct < 0.1;

        let mut cpu_cell = div()
            .w(px(cpu_w))
            .flex_shrink_0()
            .flex()
            .flex_col()
            .items_end()
            .justify_center()
            .gap(px(3.0))
            .child(
                div()
                    .font_family(mono_font_family())
                    .text_size(px(12.5))
                    .line_height(relative(1.15))
                    .font_weight(if cpu_idle {
                        FontWeight::NORMAL
                    } else {
                        FontWeight::MEDIUM
                    })
                    .text_color(if cpu_idle {
                        theme.text_muted
                    } else {
                        theme.text_primary
                    })
                    .whitespace_nowrap()
                    .child(format_pct(row.cpu_pct)),
            )
            .child(micro_bar(
                damped_cpu_bar_ratio,
                cpu_color,
                theme.surface_high,
                cpu_bar_w,
            ));
        if cpu_idle {
            cpu_cell = cpu_cell.opacity(0.55);
        }

        row_el = row_el.child(cpu_cell).child(
            div()
                .w(px(mem_w))
                .flex_shrink_0()
                .flex()
                .flex_col()
                .items_end()
                .justify_center()
                .gap(px(3.0))
                .child(
                    div()
                        .font_family(mono_font_family())
                        .text_size(px(12.5))
                        .line_height(relative(1.15))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(theme.text_primary)
                        .whitespace_nowrap()
                        .child(format_bytes(row.mem_private_bytes)),
                )
                .child(micro_bar(
                    row.mem_bar_ratio,
                    mem_color,
                    theme.surface_high,
                    mem_bar_w,
                )),
        );

        if matches!(tier, TableTier::Xl | TableTier::L) {
            let disk_idle = row.disk_total_bps == 0;
            let mut disk_cell = div()
                .w(px(tier.disk_col_w()))
                .flex_shrink_0()
                .flex()
                .items_center()
                .justify_end()
                .font_family(mono_font_family())
                .text_size(px(12.0))
                .font_weight(if disk_idle {
                    FontWeight::NORMAL
                } else {
                    FontWeight::MEDIUM
                })
                .text_color(if disk_idle {
                    theme.text_muted
                } else {
                    theme.text_primary
                })
                .whitespace_nowrap()
                .child(format_bps(row.disk_total_bps));
            if disk_idle {
                disk_cell = disk_cell.opacity(0.55);
            }
            row_el = row_el.child(disk_cell);
        }

        if matches!(tier, TableTier::Xl | TableTier::L | TableTier::M) {
            let gpu_idle = row.gpu_pct < 0.1 && meta.gpu_mem_bytes == 0;
            let mut gpu_cell = div()
                .w(px(tier.gpu_col_w()))
                .flex_shrink_0()
                .flex()
                .items_center()
                .justify_end()
                .font_family(mono_font_family())
                .text_size(px(12.0))
                .font_weight(if gpu_idle {
                    FontWeight::NORMAL
                } else {
                    FontWeight::MEDIUM
                })
                .text_color(if row.gpu_pct > 1.0 {
                    theme.gpu_emerald
                } else if !gpu_idle {
                    theme.text_primary
                } else {
                    theme.text_muted
                })
                .whitespace_nowrap()
                .child(format_pct(row.gpu_pct));
            if gpu_idle {
                gpu_cell = gpu_cell.opacity(0.55);
            }
            row_el = row_el.child(gpu_cell);
        }

        if tier == TableTier::Xl {
            row_el = row_el.child(
                div()
                    .w(px(tier.threads_col_w()))
                    .flex_shrink_0()
                    .flex()
                    .items_center()
                    .justify_end()
                    .font_family(mono_font_family())
                    .text_size(px(12.0))
                    .text_color(theme.text_secondary)
                    .whitespace_nowrap()
                    .child(meta.threads.to_string()),
            );
        }

        row_el
    }

    #[allow(clippy::too_many_arguments)]
    fn render_cgroup_spotlight(
        &self,
        snapshot: &SystemSnapshot,
        static_info: &HostStaticInfo,
        tier: TableTier,
        density: UiDensity,
        lang: AppLanguage,
        theme: &ThemePalette,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let mut desktop_mem = 0u64;
        let mut desktop_cpu = 0.0f32;
        let mut sandbox_mem = 0u64;
        let mut sandbox_cpu = 0.0f32;
        let mut user_mem = 0u64;
        let mut user_cpu = 0.0f32;
        let mut system_mem = 0u64;
        let mut system_cpu = 0.0f32;

        for p in &snapshot.processes {
            match p.origin {
                ProcessOrigin::DesktopApp { .. } => {
                    desktop_mem = desktop_mem.saturating_add(p.mem_private_bytes);
                    desktop_cpu += p.cpu_pct;
                }
                ProcessOrigin::Flatpak { .. }
                | ProcessOrigin::Snap { .. }
                | ProcessOrigin::Container { .. } => {
                    sandbox_mem = sandbox_mem.saturating_add(p.mem_private_bytes);
                    sandbox_cpu += p.cpu_pct;
                }
                ProcessOrigin::UserService { .. } | ProcessOrigin::CliProcess => {
                    user_mem = user_mem.saturating_add(p.mem_private_bytes);
                    user_cpu += p.cpu_pct;
                }
                ProcessOrigin::SystemDaemon => {
                    system_mem = system_mem.saturating_add(p.mem_private_bytes);
                    system_cpu += p.cpu_pct;
                }
            }
        }

        let total_bucket_mem = desktop_mem
            .saturating_add(sandbox_mem)
            .saturating_add(user_mem)
            .saturating_add(system_mem);
        let denom = total_bucket_mem.max(1) as f32;

        let buckets = [
            (
                t(lang, "桌面应用 (app.slice)", "Desktop Apps (app.slice)"),
                desktop_mem,
                desktop_cpu,
                theme.cpu_blue,
            ),
            (
                t(lang, "用户服务与工具链", "User Services & CLI"),
                user_mem,
                user_cpu,
                theme.mem_violet,
            ),
            (
                t(lang, "Flatpak / 容器沙盒", "Flatpak / Containers"),
                sandbox_mem,
                sandbox_cpu,
                theme.gpu_emerald,
            ),
            (
                t(
                    lang,
                    "系统守护 (system.slice)",
                    "System Daemons (system.slice)",
                ),
                system_mem,
                system_cpu,
                theme.disk_amber,
            ),
        ];

        // Compute Top-3 Active Movers across CPU / Disk I/O / GPU
        let mut movers: Vec<(ProcessIdentity, String, u32, String, Hsla)> = Vec::with_capacity(3);
        let mut seen_pids = Vec::with_capacity(3);

        if let Some(top_cpu) = snapshot
            .processes
            .iter()
            .max_by(|a, b| a.cpu_pct.total_cmp(&b.cpu_pct))
        {
            seen_pids.push(top_cpu.id);
            movers.push((
                top_cpu.id,
                top_cpu.display_name.clone(),
                top_cpu.id.pid,
                format!("{} CPU", format_pct(top_cpu.cpu_pct)),
                theme.cpu_blue,
            ));
        }

        if let Some(top_io) = snapshot
            .processes
            .iter()
            .filter(|p| {
                !seen_pids.contains(&p.id) && p.disk_read_bps.saturating_add(p.disk_write_bps) > 0
            })
            .max_by_key(|p| p.disk_read_bps.saturating_add(p.disk_write_bps))
        {
            let bps = top_io.disk_read_bps.saturating_add(top_io.disk_write_bps);
            seen_pids.push(top_io.id);
            movers.push((
                top_io.id,
                top_io.display_name.clone(),
                top_io.id.pid,
                format!("{} I/O", format_bps(bps)),
                theme.disk_amber,
            ));
        }

        if let Some(top_gpu) = snapshot
            .processes
            .iter()
            .filter(|p| !seen_pids.contains(&p.id) && (p.gpu_pct > 0.1 || p.gpu_mem_bytes > 0))
            .max_by(|a, b| a.gpu_pct.total_cmp(&b.gpu_pct))
        {
            seen_pids.push(top_gpu.id);
            let label = if top_gpu.gpu_pct > 0.1 {
                format!("{} GFX", format_pct(top_gpu.gpu_pct))
            } else {
                format!("{} VRAM", format_bytes(top_gpu.gpu_mem_bytes))
            };
            movers.push((
                top_gpu.id,
                top_gpu.display_name.clone(),
                top_gpu.id.pid,
                label,
                theme.gpu_emerald,
            ));
        }

        // Fill remaining mover slots (up to 3) with next highest CPU / Memory processes
        if movers.len() < 3 {
            let mut remaining: Vec<&ProcessEntry> = snapshot
                .processes
                .iter()
                .filter(|p| !seen_pids.contains(&p.id))
                .collect();
            remaining.sort_by(|a, b| {
                b.cpu_pct
                    .total_cmp(&a.cpu_pct)
                    .then_with(|| b.mem_private_bytes.cmp(&a.mem_private_bytes))
            });
            for p in remaining.into_iter().take(3 - movers.len()) {
                movers.push((
                    p.id,
                    p.display_name.clone(),
                    p.id.pid,
                    format_bytes(p.mem_private_bytes),
                    theme.mem_violet,
                ));
            }
        }

        let gpu_summary = snapshot
            .gpus
            .first()
            .map(|g| {
                if g.vram_total_bytes > 0 {
                    format!(
                        "{} ({})",
                        compact_gpu_model(&g.name),
                        format_bytes(g.vram_total_bytes)
                    )
                } else {
                    compact_gpu_model(&g.name)
                }
            })
            .unwrap_or_else(|| t(lang, "集成 / 未检测", "Integrated / None").into());

        let board_summary = match (&static_info.motherboard, &static_info.bios_version) {
            (Some(mb), Some(bios)) => format!("{mb} · {bios}"),
            (Some(mb), None) => mb.clone(),
            (None, Some(bios)) => format!("BIOS {bios}"),
            (None, None) => static_info.kernel_version.clone(),
        };

        let mem_summary = match static_info.memory_spec.as_deref() {
            Some(spec) => format!(
                "{} {}",
                format_bytes(static_info.total_memory_bytes),
                compact_memory_label(Some(spec))
            ),
            None => format_bytes(static_info.total_memory_bytes),
        };

        let hover_bg = theme.row_hover;
        let mover_hover_bg = theme.surface_high;
        let mover_hover_border = theme.border_subtle;
        let text_primary = theme.text_primary;
        let text_muted = theme.text_muted;
        let spotlight_card = |pad: f32| {
            let mut card = div()
                .p(px(pad))
                .rounded(px(SHAPE_MD))
                .bg(theme.stage_bg)
                .border_1()
                .border_color(theme.border_subtle)
                .flex()
                .flex_col()
                .gap(px(8.0));
            if !theme.is_dark {
                card = card.shadow_xs();
            }
            card
        };

        div()
            .w(px(tier.studio_width_px(density)))
            .flex_shrink_0()
            .h_full()
            .bg(theme.surface_container)
            .border_l_1()
            .border_color(theme.border_subtle)
            .p(px(16.0))
            .flex()
            .flex_col()
            .gap(px(12.0))
            // Studio Header
            .child(
                div()
                    .pb(px(10.0))
                    .border_b_1()
                    .border_color(theme.border_subtle)
                    .flex()
                    .flex_row()
                    .items_center()
                    .justify_between()
                    .gap(px(8.0))
                    .child(
                        div()
                            .min_w_0()
                            .text_size(px(14.5))
                            .font_weight(FontWeight::BOLD)
                            .text_color(theme.text_primary)
                            .truncate()
                            .child(t(lang, "Cgroup 资源聚光灯", "Cgroup Resource Spotlight")),
                    )
                    .child(
                        div()
                            .flex_shrink_0()
                            .px(px(8.0))
                            .py(px(2.5))
                            .rounded(px(SHAPE_XS))
                            .bg(theme.stage_bg)
                            .text_size(px(11.5))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(theme.text_secondary)
                            .whitespace_nowrap()
                            .child(t(lang, "实时切片", "Live Slices")),
                    ),
            )
            // Scrollable Spotlight Cards
            .child(
                div()
                    .id("spotlight-body-scroll")
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .pb(px(12.0))
                    .flex()
                    .flex_col()
                    .gap(px(12.0))
                    // 1. Cgroup v2 Memory & Compute Distribution
                    .child(
                        spotlight_card(density.card_pad())
                            .child(
                                div()
                                    .flex()
                                    .flex_row()
                                    .items_center()
                                    .justify_between()
                                    .text_size(px(12.5))
                                    .child(Self::section_header_label(
                                        IconName::Layers,
                                        t(
                                            lang,
                                            "Cgroup v2 内存与算力分布",
                                            "Cgroup v2 Memory & Compute",
                                        ),
                                        theme.text_muted,
                                    ))
                                    .child(
                                        div()
                                            .flex_shrink_0()
                                            .font_family(mono_font_family())
                                            .font_weight(FontWeight::SEMIBOLD)
                                            .text_color(theme.text_primary)
                                            .whitespace_nowrap()
                                            .child(format_bytes(total_bucket_mem)),
                                    ),
                            )
                            .child(
                                div()
                                    .w_full()
                                    .h(px(8.0))
                                    .rounded_full()
                                    .bg(theme.surface_lowest)
                                    .overflow_hidden()
                                    .flex()
                                    .flex_row()
                                    .gap(px(1.5))
                                    .children(buckets.iter().map(|(_, mem, _, color)| {
                                        let ratio = (*mem as f32 / denom).clamp(0.0, 1.0);
                                        div().h_full().w(relative(ratio)).bg(*color)
                                    })),
                            )
                            .child(div().flex().flex_col().gap(px(5.0)).children(
                                buckets.into_iter().map(|(label, mem, cpu, color)| {
                                    div()
                                        .flex()
                                        .flex_row()
                                        .items_center()
                                        .justify_between()
                                        .gap(px(8.0))
                                        .text_size(px(12.0))
                                        .child(
                                            div()
                                                .flex()
                                                .flex_row()
                                                .items_center()
                                                .gap(px(6.0))
                                                .min_w_0()
                                                .child(
                                                    div()
                                                        .w(px(6.0))
                                                        .h(px(6.0))
                                                        .flex_shrink_0()
                                                        .rounded_full()
                                                        .bg(color),
                                                )
                                                .child(
                                                    div().text_color(color).truncate().child(label),
                                                ),
                                        )
                                        .child(
                                            div()
                                                .flex_shrink_0()
                                                .font_family(mono_font_family())
                                                .font_weight(FontWeight::MEDIUM)
                                                .text_color(text_primary)
                                                .whitespace_nowrap()
                                                .child(format!(
                                                    "{} · {}",
                                                    format_bytes(mem),
                                                    format_pct(cpu)
                                                )),
                                        )
                                }),
                            )),
                    )
                    // 2. Active Movers
                    .child(
                        spotlight_card(density.card_pad())
                            .child(
                                div()
                                    .flex()
                                    .flex_row()
                                    .items_center()
                                    .justify_between()
                                    .text_size(px(12.5))
                                    .child(Self::section_header_label(
                                        IconName::Activity,
                                        t(lang, "活跃资源波动捕捉", "Top Active Movers"),
                                        theme.text_muted,
                                    ))
                                    .child(
                                        div()
                                            .flex_shrink_0()
                                            .flex()
                                            .flex_row()
                                            .items_center()
                                            .gap(px(4.0))
                                            .font_weight(FontWeight::MEDIUM)
                                            .text_color(theme.disk_amber)
                                            .whitespace_nowrap()
                                            .child(
                                                div()
                                                    .flex()
                                                    .items_center()
                                                    .justify_center()
                                                    .text_size(px(12.5))
                                                    .child(IconName::Zap),
                                            )
                                            .child(t(lang, "活跃", "Active")),
                                    ),
                            )
                            .child(div().flex().flex_col().gap(px(4.0)).children(
                                movers.into_iter().enumerate().map(
                                    |(idx, (id, name, pid, metric_str, accent))| {
                                        let metric_badge = div()
                                            .flex_shrink_0()
                                            .overflow_hidden()
                                            .flex()
                                            .flex_row()
                                            .items_center()
                                            .justify_end()
                                            .gap(px(5.0))
                                            .child(
                                                div()
                                                    .w(px(6.0))
                                                    .h(px(6.0))
                                                    .flex_shrink_0()
                                                    .rounded_full()
                                                    .bg(accent),
                                            )
                                            .child(
                                                div()
                                                    .font_family(mono_font_family())
                                                    .text_size(px(12.0))
                                                    .font_weight(FontWeight::SEMIBOLD)
                                                    .text_color(accent)
                                                    .whitespace_nowrap()
                                                    .child(SharedString::from(metric_str)),
                                            );

                                        div()
                                            .id(("spotlight-mover", idx))
                                            .w_full()
                                            .overflow_hidden()
                                            .px(px(8.0))
                                            .py(px(6.5))
                                            .rounded(px(SHAPE_SM))
                                            .border_1()
                                            .border_color(gpui_kit::hsla(0.0, 0.0, 0.0, 0.0))
                                            .cursor_pointer()
                                            .hover(move |s| {
                                                s.bg(mover_hover_bg)
                                                    .border_color(mover_hover_border)
                                            })
                                            .on_click(cx.listener(move |this, _, _, cx| {
                                                this.telemetry.update(cx, |s, cx| {
                                                    s.select_process(Some(id), cx);
                                                });
                                            }))
                                            .flex()
                                            .flex_row()
                                            .items_center()
                                            .justify_between()
                                            .gap(px(8.0))
                                            .text_size(px(12.5))
                                            .child(
                                                div()
                                                    .flex_1()
                                                    .min_w_0()
                                                    .overflow_hidden()
                                                    .flex()
                                                    .flex_row()
                                                    .items_center()
                                                    .gap(px(7.0))
                                                    .child(
                                                        div()
                                                            .w(px(2.5))
                                                            .h(px(16.0))
                                                            .flex_shrink_0()
                                                            .rounded_full()
                                                            .bg(accent),
                                                    )
                                                    .child(
                                                        div()
                                                            .min_w_0()
                                                            .overflow_hidden()
                                                            .whitespace_nowrap()
                                                            .font_weight(FontWeight::SEMIBOLD)
                                                            .text_color(text_primary)
                                                            .truncate()
                                                            .child(SharedString::from(name)),
                                                    )
                                                    .child(
                                                        div()
                                                            .flex_shrink_0()
                                                            .font_family(mono_font_family())
                                                            .text_size(px(11.0))
                                                            .font_weight(FontWeight::NORMAL)
                                                            .text_color(text_muted)
                                                            .whitespace_nowrap()
                                                            .child(format!("PID {pid}")),
                                                    ),
                                            )
                                            .child(metric_badge)
                                    },
                                ),
                            )),
                    )
                    // 3. Host Hardware Quick Glance
                    .child(
                        spotlight_card(density.card_pad())
                            .child(
                                div()
                                    .flex()
                                    .flex_row()
                                    .items_center()
                                    .justify_between()
                                    .text_size(px(12.5))
                                    .child(Self::section_header_label(
                                        IconName::Cpu,
                                        t(lang, "宿主机硬件速览", "Host Quick Glance"),
                                        theme.text_muted,
                                    ))
                                    .child(
                                        div()
                                            .id("spotlight-goto-sysinfo")
                                            .flex_shrink_0()
                                            .px(px(7.0))
                                            .py(px(2.5))
                                            .rounded(px(SHAPE_SM))
                                            .flex()
                                            .flex_row()
                                            .items_center()
                                            .gap(px(3.0))
                                            .cursor_pointer()
                                            .font_weight(FontWeight::SEMIBOLD)
                                            .text_color(theme.accent)
                                            .whitespace_nowrap()
                                            .hover(move |s| s.bg(hover_bg))
                                            .on_click(cx.listener(|this, _, _, cx| {
                                                this.telemetry.update(cx, |s, cx| {
                                                    s.set_active_page(ActivePage::SystemInfo, cx);
                                                });
                                            }))
                                            .child(t(lang, "查看整机档案", "System Info"))
                                            .child(
                                                div()
                                                    .flex()
                                                    .items_center()
                                                    .justify_center()
                                                    .text_size(px(13.0))
                                                    .child(IconName::ChevronRight),
                                            ),
                                    ),
                            )
                            .child(
                                div()
                                    .flex()
                                    .flex_col()
                                    .gap(px(6.0))
                                    .text_size(px(12.5))
                                    .child(Self::kv_row(
                                        "CPU",
                                        format!(
                                            "{} ({}C/{}T)",
                                            compact_cpu_model(&static_info.cpu_model),
                                            static_info.physical_cores,
                                            static_info.logical_cores
                                        ),
                                        text_muted,
                                        text_primary,
                                    ))
                                    .child(Self::kv_row(
                                        t(lang, "内存", "Memory"),
                                        mem_summary,
                                        text_muted,
                                        text_primary,
                                    ))
                                    .child(Self::kv_row(
                                        t(lang, "显卡", "GPU"),
                                        gpu_summary,
                                        text_muted,
                                        text_primary,
                                    ))
                                    .child(Self::kv_row(
                                        t(lang, "主板 / BIOS", "Board / BIOS"),
                                        board_summary,
                                        text_muted,
                                        text_primary,
                                    )),
                            ),
                    ),
            )
            // Subtle Footer Hint
            .child(
                div()
                    .text_size(px(11.5))
                    .text_color(theme.text_muted)
                    .child(t(
                        lang,
                        "点击左侧任意进程，此处将切换为该进程的 X-Ray 内存与句柄透视。",
                        "Click any process on the left to open its X-Ray memory & handle inspector.",
                    )),
            )
    }

    fn section_header_label(icon: IconName, label: &'static str, color: Hsla) -> impl IntoElement {
        div()
            .min_w_0()
            .overflow_hidden()
            .flex()
            .flex_row()
            .items_center()
            .gap(px(6.0))
            .text_size(px(12.0))
            .font_weight(FontWeight::SEMIBOLD)
            .text_color(color)
            .child(
                div()
                    .flex_shrink_0()
                    .flex()
                    .items_center()
                    .justify_center()
                    .text_size(px(12.5))
                    .line_height(relative(1.0))
                    .opacity(0.85)
                    .child(icon),
            )
            .child(
                div()
                    .min_w_0()
                    .overflow_hidden()
                    .whitespace_nowrap()
                    .truncate()
                    .child(label),
            )
    }

    fn kv_row(
        label: &'static str,
        value: String,
        label_color: Hsla,
        val_color: Hsla,
    ) -> impl IntoElement {
        div()
            .w_full()
            .min_h(px(18.0))
            .flex()
            .flex_row()
            .items_center()
            .justify_between()
            .gap(px(10.0))
            .child(
                div()
                    .flex_shrink_0()
                    .whitespace_nowrap()
                    .font_weight(FontWeight::NORMAL)
                    .text_color(label_color)
                    .child(label),
            )
            .child(
                div()
                    .min_w_0()
                    .overflow_hidden()
                    .whitespace_nowrap()
                    .font_family(mono_font_family())
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(val_color)
                    .truncate()
                    .child(SharedString::from(value)),
            )
    }

    fn socket_proto_label(proto: SocketProtocol) -> &'static str {
        match proto {
            SocketProtocol::Tcp => "TCP",
            SocketProtocol::Tcp6 => "TCP6",
            SocketProtocol::Udp => "UDP",
            SocketProtocol::Udp6 => "UDP6",
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn render_xray_inspector(
        &self,
        entry: &ProcessEntry,
        detail: Option<&ProcessMemoryDetail>,
        static_info: &HostStaticInfo,
        proc_sockets: &[NetworkSocketEntry],
        sparkline_data: Vec<f32>,
        tier: TableTier,
        density: UiDensity,
        is_overlay: bool,
        lang: AppLanguage,
        theme: &ThemePalette,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let id = entry.id;
        let initials = avatar_initials(&entry.display_name);

        let has_detail = detail.is_some();
        let (private_b, shared_b, swap_b, pss_b, open_fds) = if let Some(d) = detail {
            (
                d.private_bytes,
                d.shared_bytes,
                d.swap_bytes,
                d.pss_bytes,
                Some(d.open_fds),
            )
        } else {
            let shared_est = entry.mem_rss_bytes.saturating_sub(entry.mem_private_bytes);
            (
                entry.mem_private_bytes,
                shared_est,
                0,
                entry.mem_private_bytes + shared_est / 2,
                None,
            )
        };
        let threads_unit = t(lang, "线程", "Threads");
        let fds_label = match open_fds {
            Some(fds) => format!(
                "{fds} {} · {} {threads_unit}",
                t(lang, "句柄", "FDs"),
                entry.threads
            ),
            None => format!(
                "{} · {} {threads_unit}",
                t(lang, "句柄采样中...", "Sampling FDs..."),
                entry.threads
            ),
        };
        let is_stopped = entry.state == ProcessState::Stopped;
        let has_spark_samples = sparkline_data.len() >= 2;
        let total_mem = (private_b + shared_b + swap_b).max(1) as f32;
        let priv_ratio = private_b as f32 / total_mem;
        let shared_ratio = shared_b as f32 / total_mem;
        let swap_ratio = swap_b as f32 / total_mem;

        let cgroup_str = entry
            .cgroup_path
            .clone()
            .unwrap_or_else(|| "/user.slice/user-1000.slice/session.scope".into());
        let cmdline_str = if entry.cmdline.trim().is_empty() {
            entry.exe.clone().unwrap_or_else(|| entry.name.clone())
        } else {
            entry.cmdline.clone()
        };
        let anim_key = ((id.pid as u64) << 32) ^ id.start_time_ticks;
        let hover_bg = theme.row_hover;
        let close_hover_fg = theme.text_primary;
        let btn_hover_bg = theme.surface_highest;
        let btn_hover_border = theme.border_strong;
        let danger_color = theme.danger;
        let term_bg = if theme.is_dark {
            theme.err_container
        } else {
            gpui_kit::hsla(theme.danger.h, theme.danger.s, theme.danger.l, 0.08)
        };
        let term_border = gpui_kit::hsla(
            theme.danger.h,
            theme.danger.s,
            theme.danger.l,
            if theme.is_dark { 0.36 } else { 0.34 },
        );
        let term_hover_bg = gpui_kit::hsla(
            theme.danger.h,
            theme.danger.s,
            theme.danger.l,
            if theme.is_dark { 0.28 } else { 0.14 },
        );
        let kill_border = gpui_kit::hsla(
            theme.danger.h,
            theme.danger.s,
            if theme.is_dark {
                (theme.danger.l + 0.08).min(0.95)
            } else {
                (theme.danger.l - 0.08).max(0.10)
            },
            0.65,
        );
        let kill_hover_bg = gpui_kit::hsla(
            theme.danger.h,
            theme.danger.s,
            if theme.is_dark {
                (theme.danger.l + 0.06).min(0.95)
            } else {
                (theme.danger.l - 0.07).max(0.10)
            },
            theme.danger.a,
        );

        let spark_max =
            (sparkline_data.iter().copied().fold(0.0_f32, f32::max) * 1.5).clamp(15.0, 100.0);

        let mut card = div()
            .id(("xray-inspector-card", anim_key))
            .w(px(tier.studio_width_px(density)))
            .flex_shrink_0()
            .h_full()
            .bg(theme.surface_container)
            .border_l_1()
            .border_color(theme.border_subtle)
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
                .rounded_l(px(SHAPE_SHEET))
                .overflow_hidden()
                .shadow_lg()
                .on_click(|_ev, _window, cx| {
                    cx.stop_propagation();
                })
                .child(
                    // 1px top specular light-refraction highlight on floating overlay drawer
                    div()
                        .absolute()
                        .top_0()
                        .left(px(10.0))
                        .right_0()
                        .h(px(1.0))
                        .bg(theme.glass_specular_rim),
                );
        } else {
            card = card.relative();
        }

        let xray_card = |pad: f32| {
            let mut c = div()
                .p(px(pad))
                .rounded(px(SHAPE_MD))
                .bg(theme.stage_bg)
                .border_1()
                .border_color(theme.border_subtle)
                .flex()
                .flex_col()
                .gap(px(8.0));
            if !theme.is_dark {
                c = c.shadow_xs();
            }
            c
        };

        // 4. Affinity & Control compact pill row (Pause / Resume + AMD Dual-CCD 1-click pin)
        let has_dual_ccd =
            static_info.cpu_ccd_labels.len() >= 2 && !static_info.cpu_physical_core_map.is_empty();
        let pause_bg = if is_stopped {
            theme.warn_container
        } else {
            theme.surface_high
        };
        let pause_fg = if is_stopped {
            theme.status_warning
        } else {
            theme.text_primary
        };
        let pause_border = if is_stopped {
            theme.status_warning.opacity(0.45)
        } else {
            theme.border_subtle
        };

        let mut control_pills = div()
            .flex()
            .flex_row()
            .flex_wrap()
            .items_center()
            .gap(px(6.0))
            .child(
                div()
                    .id("xray-pill-pause")
                    .h(px(28.0))
                    .px(px(10.0))
                    .rounded(px(SHAPE_SM))
                    .bg(pause_bg)
                    .border_1()
                    .border_color(pause_border)
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap(px(4.5))
                    .cursor_pointer()
                    .text_size(px(11.5))
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(pause_fg)
                    .whitespace_nowrap()
                    .hover(move |s| s.bg(btn_hover_bg).border_color(btn_hover_border))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.telemetry.update(cx, |s, cx| {
                            s.send_process_signal(id, ProcessSignal::Stop, cx);
                        });
                    }))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .justify_center()
                            .text_size(px(11.0))
                            .line_height(relative(1.0))
                            .child(IconName::Pause),
                    )
                    .child(t(lang, "挂起", "Pause")),
            )
            .child(
                div()
                    .id("xray-pill-resume")
                    .h(px(28.0))
                    .px(px(10.0))
                    .rounded(px(SHAPE_SM))
                    .bg(theme.surface_high)
                    .border_1()
                    .border_color(theme.border_subtle)
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap(px(4.5))
                    .cursor_pointer()
                    .text_size(px(11.5))
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(theme.text_primary)
                    .whitespace_nowrap()
                    .hover(move |s| s.bg(btn_hover_bg).border_color(btn_hover_border))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.telemetry.update(cx, |s, cx| {
                            s.send_process_signal(id, ProcessSignal::Cont, cx);
                        });
                    }))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .justify_center()
                            .text_size(px(11.0))
                            .line_height(relative(1.0))
                            .child(IconName::Play),
                    )
                    .child(t(lang, "恢复", "Resume")),
            );

        if has_dual_ccd {
            for (ccd_idx, ccd_label) in static_info.cpu_ccd_labels.iter().enumerate() {
                let ccd_threads: Vec<usize> = static_info
                    .cpu_physical_core_map
                    .iter()
                    .filter(|m| m.ccd_index == ccd_idx)
                    .flat_map(|m| m.threads.iter().copied())
                    .collect();
                if ccd_threads.is_empty() {
                    continue;
                }
                let is_vcache = ccd_label.contains("3D V-Cache") || ccd_label.contains("V-Cache");
                let (pill_fg, pill_bg) = if is_vcache || ccd_idx == 0 {
                    (theme.cpu_blue, theme.cpu_blue_fill)
                } else {
                    (theme.mem_violet, theme.mem_violet_fill)
                };
                let pill_border = pill_fg.opacity(if theme.is_dark { 0.44 } else { 0.38 });
                let pill_hover_bg = pill_fg.opacity(if theme.is_dark { 0.28 } else { 0.18 });
                let label_for_click = ccd_label.clone();
                let label_for_ui = ccd_label.clone();
                control_pills = control_pills.child(
                    div()
                        .id(("xray-pill-ccd", ccd_idx))
                        .h(px(28.0))
                        .px(px(10.0))
                        .rounded(px(SHAPE_SM))
                        .bg(pill_bg)
                        .border_1()
                        .border_color(pill_border)
                        .flex()
                        .flex_row()
                        .items_center()
                        .gap(px(5.0))
                        .cursor_pointer()
                        .font_family(mono_font_family())
                        .text_size(px(11.5))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(pill_fg)
                        .whitespace_nowrap()
                        .hover(move |s| s.bg(pill_hover_bg).border_color(pill_fg))
                        .on_click(cx.listener(move |this, _, _, cx| {
                            let threads = ccd_threads.clone();
                            let label = label_for_click.clone();
                            this.telemetry.update(cx, |s, cx| {
                                s.set_process_cpu_affinity(id, &threads, &label, cx);
                            });
                        }))
                        .child(
                            div()
                                .w(px(5.0))
                                .h(px(5.0))
                                .rounded_full()
                                .bg(pill_fg)
                                .flex_shrink_0(),
                        )
                        .child(SharedString::from(label_for_ui)),
                );
            }

            let all_threads: Vec<usize> = static_info
                .cpu_physical_core_map
                .iter()
                .flat_map(|m| m.threads.iter().copied())
                .collect();
            if !all_threads.is_empty() {
                control_pills = control_pills.child(
                    div()
                        .id("xray-pill-all-cores")
                        .h(px(28.0))
                        .px(px(10.0))
                        .rounded(px(SHAPE_SM))
                        .bg(theme.surface_high)
                        .border_1()
                        .border_color(theme.border_strong.opacity(0.75))
                        .flex()
                        .flex_row()
                        .items_center()
                        .gap(px(4.5))
                        .cursor_pointer()
                        .text_size(px(11.5))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(theme.text_primary)
                        .whitespace_nowrap()
                        .hover(move |s| s.bg(btn_hover_bg).border_color(btn_hover_border))
                        .on_click(cx.listener(move |this, _, _, cx| {
                            let threads = all_threads.clone();
                            this.telemetry.update(cx, |s, cx| {
                                s.set_process_cpu_affinity(id, &threads, "All Cores", cx);
                            });
                        }))
                        .child(t(lang, "全核", "All Cores")),
                );
            }
        }

        let current_nice = entry.nice;
        let sched_presets: [(&str, i32, IoPriorityClass, u8, bool); 4] = [
            (
                t(lang, "高优先 (-5)", "High (-5)"),
                -5,
                IoPriorityClass::BestEffort,
                2,
                current_nice <= -3,
            ),
            (
                t(lang, "标准 (0)", "Normal (0)"),
                0,
                IoPriorityClass::BestEffort,
                4,
                (-2..=4).contains(&current_nice),
            ),
            (
                t(lang, "后台 (+10)", "Bg (+10)"),
                10,
                IoPriorityClass::BestEffort,
                6,
                (5..=14).contains(&current_nice),
            ),
            (
                t(lang, "空闲 (+19/Idle)", "Idle (+19)"),
                19,
                IoPriorityClass::Idle,
                0,
                current_nice >= 15,
            ),
        ];

        let mut sched_row = div()
            .w_full()
            .flex()
            .flex_row()
            .flex_wrap()
            .items_center()
            .gap(px(5.0));

        for (idx, (label, nice_val, io_class, io_level, is_active)) in
            sched_presets.into_iter().enumerate()
        {
            let preset_name = label.to_string();
            let active_bg = theme
                .accent
                .opacity(if theme.is_dark { 0.18 } else { 0.12 });
            let active_border = theme.accent.opacity(0.36);
            sched_row = sched_row.child(
                div()
                    .id(("xray-sched-preset", idx))
                    .h(px(25.0))
                    .px(px(8.0))
                    .rounded(px(SHAPE_SM))
                    .bg(if is_active {
                        active_bg
                    } else {
                        theme.surface_container
                    })
                    .border_1()
                    .border_color(if is_active {
                        active_border
                    } else {
                        theme.border_subtle
                    })
                    .cursor_pointer()
                    .flex()
                    .items_center()
                    .justify_center()
                    .font_family(mono_font_family())
                    .text_size(px(11.0))
                    .font_weight(if is_active {
                        FontWeight::SEMIBOLD
                    } else {
                        FontWeight::MEDIUM
                    })
                    .text_color(if is_active {
                        theme.accent
                    } else {
                        theme.text_secondary
                    })
                    .whitespace_nowrap()
                    .hover(move |s| {
                        if is_active {
                            s.opacity(0.92)
                        } else {
                            s.bg(btn_hover_bg).border_color(btn_hover_border)
                        }
                    })
                    .on_click(cx.listener(move |this, _, _, cx| {
                        let lbl = preset_name.clone();
                        this.telemetry.update(cx, |s, cx| {
                            s.set_process_scheduling(id, nice_val, io_class, io_level, lbl, cx);
                        });
                    }))
                    .child(label),
            );
        }

        let affinity_card = xray_card(density.card_pad())
            .child(
                div()
                    .w_full()
                    .flex()
                    .flex_row()
                    .items_center()
                    .justify_between()
                    .gap(px(8.0))
                    .child(Self::section_header_label(
                        IconName::Cpu,
                        t(lang, "调度优先级与亲和度", "Scheduling & Affinity"),
                        theme.text_muted,
                    ))
                    .child(
                        div()
                            .h(px(19.0))
                            .px(px(6.5))
                            .rounded(px(SHAPE_XS))
                            .bg(theme.surface_high)
                            .border_1()
                            .border_color(theme.border_subtle)
                            .flex()
                            .items_center()
                            .font_family(mono_font_family())
                            .text_size(px(10.5))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(theme.text_secondary)
                            .child(format!("Nice {current_nice:+}")),
                    ),
            )
            .child(div().h(px(1.0)).w_full().bg(theme.border_subtle))
            .child(sched_row)
            .child(control_pills);

        // 5. Cgroup v2 Slice, Cmdline, CWD & Environment (Deep X-Ray)
        let mut context_card = xray_card(density.card_pad())
            .child(Self::section_header_label(
                IconName::Layers,
                t(lang, "Cgroup v2 单元与启动命令", "Cgroup v2 Unit & Command"),
                theme.text_muted,
            ))
            .child(div().h(px(1.0)).w_full().bg(theme.border_subtle))
            .child(
                div()
                    .w_full()
                    .min_w_0()
                    .overflow_hidden()
                    .whitespace_nowrap()
                    .font_family(mono_font_family())
                    .text_size(px(12.0))
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(theme.accent)
                    .truncate()
                    .child(SharedString::from(cgroup_str)),
            )
            .child(
                div()
                    .w_full()
                    .px(px(10.0))
                    .py(px(8.0))
                    .rounded(px(SHAPE_SM))
                    .bg(theme.surface_lowest)
                    .border_1()
                    .border_color(if theme.is_dark {
                        gpui_kit::hsla(
                            theme.border_subtle.h,
                            theme.border_subtle.s,
                            theme.border_subtle.l,
                            0.85,
                        )
                    } else {
                        theme.border_subtle
                    })
                    .overflow_hidden()
                    .font_family(mono_font_family())
                    .text_size(px(11.5))
                    .line_height(relative(1.45))
                    .font_weight(FontWeight::NORMAL)
                    .text_color(theme.text_secondary)
                    .child(SharedString::from(cmdline_str)),
            );

        if let Some(d) = detail {
            if let Some(cwd) = d.cwd.as_deref().filter(|s| !s.is_empty()) {
                let cwd_copy = cwd.to_string();
                let cwd_display = cwd.to_string();
                let copy_hover_fg = theme.text_primary;
                context_card = context_card
                    .child(div().h(px(1.0)).w_full().bg(theme.border_subtle))
                    .child(
                        div()
                            .w_full()
                            .min_w_0()
                            .flex()
                            .flex_col()
                            .gap(px(4.0))
                            .child(
                                div()
                                    .text_size(px(11.5))
                                    .font_weight(FontWeight::MEDIUM)
                                    .text_color(theme.text_muted)
                                    .child(t(lang, "工作目录 (CWD)", "Working Dir")),
                            )
                            .child(
                                div()
                                    .w_full()
                                    .min_w_0()
                                    .flex()
                                    .flex_row()
                                    .items_center()
                                    .gap(px(6.0))
                                    .px(px(9.0))
                                    .py(px(5.5))
                                    .rounded(px(SHAPE_SM))
                                    .bg(theme.surface_lowest)
                                    .border_1()
                                    .border_color(theme.border_subtle)
                                    .child(
                                        div()
                                            .flex_1()
                                            .min_w_0()
                                            .overflow_hidden()
                                            .whitespace_nowrap()
                                            .font_family(mono_font_family())
                                            .text_size(px(11.5))
                                            .text_color(theme.text_secondary)
                                            .truncate()
                                            .child(SharedString::from(cwd_display)),
                                    )
                                    .child(
                                        div()
                                            .id("xray-copy-cwd")
                                            .w(px(22.0))
                                            .h(px(22.0))
                                            .flex_shrink_0()
                                            .rounded(px(SHAPE_XS))
                                            .flex()
                                            .items_center()
                                            .justify_center()
                                            .cursor_pointer()
                                            .text_size(px(12.0))
                                            .line_height(relative(1.0))
                                            .text_color(theme.text_muted)
                                            .hover(move |s| {
                                                s.bg(hover_bg).text_color(copy_hover_fg)
                                            })
                                            .on_click(cx.listener(
                                                move |_this, _ev, _window, cx| {
                                                    cx.write_to_clipboard(
                                                        gpui_kit::ClipboardItem::new_string(
                                                            cwd_copy.clone(),
                                                        ),
                                                    );
                                                },
                                            ))
                                            .child(IconName::Copy),
                                    ),
                            ),
                    );
            }

            if !d.environ.is_empty() {
                let env_count = d.environ.len();
                let env_expanded = self.xray_env_expanded;
                let env_header = div()
                    .id("xray-env-toggle")
                    .w_full()
                    .py(px(4.0))
                    .px(px(6.0))
                    .rounded(px(SHAPE_SM))
                    .flex()
                    .flex_row()
                    .items_center()
                    .justify_between()
                    .gap(px(6.0))
                    .cursor_pointer()
                    .hover(move |s| s.bg(hover_bg))
                    .on_click(cx.listener(|this, _ev, _window, cx| {
                        this.xray_env_expanded = !this.xray_env_expanded;
                        cx.notify();
                    }))
                    .child(
                        div()
                            .flex()
                            .flex_row()
                            .items_center()
                            .gap(px(5.0))
                            .min_w_0()
                            .child(
                                div()
                                    .flex_shrink_0()
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .text_size(px(12.0))
                                    .line_height(relative(1.0))
                                    .text_color(theme.text_muted)
                                    .child(if env_expanded {
                                        IconName::ChevronUp
                                    } else {
                                        IconName::ChevronDown
                                    }),
                            )
                            .child(
                                div()
                                    .text_size(px(11.5))
                                    .font_weight(FontWeight::MEDIUM)
                                    .text_color(theme.text_secondary)
                                    .whitespace_nowrap()
                                    .child(format!(
                                        "{} ({env_count})",
                                        t(lang, "环境变量", "Environment")
                                    )),
                            ),
                    )
                    .child(
                        div()
                            .flex_shrink_0()
                            .text_size(px(10.5))
                            .text_color(theme.text_muted)
                            .whitespace_nowrap()
                            .child(t(lang, "已自动脱敏", "Secrets masked")),
                    );

                context_card = context_card
                    .child(div().h(px(1.0)).w_full().bg(theme.border_subtle))
                    .child(env_header);

                if env_expanded {
                    let env_rows = d.environ.iter().map(|(k, v)| {
                        div()
                            .w_full()
                            .min_w_0()
                            .flex()
                            .flex_row()
                            .items_baseline()
                            .gap(px(4.0))
                            .font_family(mono_font_family())
                            .text_size(px(11.0))
                            .line_height(relative(1.38))
                            .child(
                                div()
                                    .flex_shrink_0()
                                    .font_weight(FontWeight::MEDIUM)
                                    .text_color(theme.text_primary)
                                    .child(SharedString::from(format!("{k}="))),
                            )
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .text_color(theme.text_secondary)
                                    .truncate()
                                    .child(SharedString::from(v.clone())),
                            )
                    });
                    context_card = context_card.child(
                        div()
                            .id("xray-env-scroll")
                            .w_full()
                            .max_h(px(164.0))
                            .overflow_y_scroll()
                            .px(px(9.0))
                            .py(px(7.0))
                            .rounded(px(SHAPE_SM))
                            .bg(theme.surface_lowest)
                            .border_1()
                            .border_color(theme.border_subtle)
                            .flex()
                            .flex_col()
                            .gap(px(3.5))
                            .children(env_rows),
                    );
                }
            }
        }

        let mut body = div()
            .id("inspector-body-scroll")
            .flex_1()
            .min_h_0()
            .overflow_y_scroll()
            .pb(px(12.0))
            .flex()
            .flex_col()
            .gap(px(10.0))
            // 1. 60s CPU Sparkline
            .child(
                xray_card(density.card_pad())
                    .child(
                        div()
                            .flex()
                            .flex_row()
                            .items_center()
                            .justify_between()
                            .gap(px(8.0))
                            .text_size(px(12.5))
                            .child(Self::section_header_label(
                                IconName::Activity,
                                t(lang, "近 60s 实时脉冲", "60s CPU Pulse"),
                                theme.text_muted,
                            ))
                            .child(
                                div()
                                    .flex_shrink_0()
                                    .font_family(mono_font_family())
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(theme.cpu_blue)
                                    .whitespace_nowrap()
                                    .child(format_pct(entry.cpu_pct)),
                            ),
                    )
                    .child(
                        div()
                            .rounded(px(SHAPE_SM))
                            .bg(theme.surface_lowest)
                            .border_1()
                            .border_color(theme.border_subtle)
                            .overflow_hidden()
                            .child(if has_spark_samples {
                                mini_sparkline(
                                    sparkline_data,
                                    spark_max,
                                    theme.cpu_blue,
                                    theme.cpu_blue_fill,
                                    50.0,
                                )
                                .into_any_element()
                            } else {
                                div()
                                    .w_full()
                                    .h(px(50.0))
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .text_size(px(11.5))
                                    .text_color(theme.text_muted)
                                    .child(t(
                                        lang,
                                        "正在采集 CPU 实时样本…",
                                        "Collecting CPU samples…",
                                    ))
                                    .into_any_element()
                            }),
                    ),
            )
            // 2. smaps_rollup 3-segment memory breakdown
            .child(
                xray_card(density.card_pad())
                    .child(
                        div()
                            .flex()
                            .flex_row()
                            .items_center()
                            .justify_between()
                            .gap(px(8.0))
                            .text_size(px(12.5))
                            .child(Self::section_header_label(
                                IconName::Layers,
                                t(
                                    lang,
                                    "smaps_rollup 三阶内存构成",
                                    "smaps_rollup Memory Breakdown",
                                ),
                                theme.text_muted,
                            ))
                            .child(
                                div()
                                    .flex_shrink_0()
                                    .flex()
                                    .flex_row()
                                    .items_center()
                                    .gap(px(6.0))
                                    .children((!has_detail).then(|| {
                                        div()
                                            .flex_shrink_0()
                                            .px(px(5.0))
                                            .py(px(1.0))
                                            .rounded(px(SHAPE_XS))
                                            .bg(theme.surface_high)
                                            .border_1()
                                            .border_color(theme.border_subtle)
                                            .text_size(px(11.0))
                                            .font_weight(FontWeight::MEDIUM)
                                            .text_color(theme.text_muted)
                                            .whitespace_nowrap()
                                            .child(t(lang, "估算", "Est."))
                                    }))
                                    .child(
                                        div()
                                            .flex_shrink_0()
                                            .font_family(mono_font_family())
                                            .font_weight(FontWeight::SEMIBOLD)
                                            .text_color(theme.mem_violet)
                                            .whitespace_nowrap()
                                            .child(format_bytes(private_b)),
                                    ),
                            ),
                    )
                    .child(tri_segment_bar(
                        priv_ratio,
                        shared_ratio,
                        swap_ratio,
                        theme.mem_violet,
                        theme.cpu_blue,
                        theme.disk_amber,
                        theme.surface_lowest,
                    ))
                    .child(div().h(px(1.0)).w_full().bg(theme.border_subtle))
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap(px(6.0))
                            .text_size(px(12.0))
                            .child(Self::kv_row(
                                t(lang, "Private 独占物理页", "Private (Exclusive)"),
                                format_bytes(private_b),
                                theme.text_muted,
                                theme.text_primary,
                            ))
                            .child(Self::kv_row(
                                t(lang, "PSS 比例共享分摊", "PSS (Proportional)"),
                                format_bytes(pss_b),
                                theme.text_muted,
                                theme.text_primary,
                            ))
                            .child(Self::kv_row(
                                t(lang, "Shared 共享库映射", "Shared Libraries"),
                                format_bytes(shared_b),
                                theme.text_muted,
                                theme.text_primary,
                            ))
                            .child(Self::kv_row(
                                "ZRAM / Swap",
                                format_bytes(swap_b),
                                theme.text_muted,
                                theme.text_primary,
                            )),
                    ),
            )
            // 3. I/O, GPU VRAM & Runtime Metrics
            .child(
                xray_card(density.card_pad())
                    .child(Self::section_header_label(
                        IconName::Cpu,
                        t(lang, "I/O · GPU · 运行态", "I/O · GPU · Runtime"),
                        theme.text_muted,
                    ))
                    .child(div().h(px(1.0)).w_full().bg(theme.border_subtle))
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap(px(6.0))
                            .text_size(px(12.0))
                            .child(Self::kv_row(
                                t(lang, "磁盘吞吐 (读 / 写)", "Disk I/O (Read / Write)"),
                                format!(
                                    "{} / {}",
                                    format_bps(entry.disk_read_bps),
                                    format_bps(entry.disk_write_bps)
                                ),
                                theme.text_muted,
                                theme.text_primary,
                            ))
                            .child(Self::kv_row(
                                t(lang, "GPU 占用 / VRAM", "GPU Usage / VRAM"),
                                format!(
                                    "{} · {}",
                                    format_pct(entry.gpu_pct),
                                    format_bytes(entry.gpu_mem_bytes)
                                ),
                                theme.text_muted,
                                theme.text_primary,
                            ))
                            .child(Self::kv_row(
                                t(lang, "句柄 / 线程", "FDs / Threads"),
                                fds_label,
                                theme.text_muted,
                                theme.text_primary,
                            )),
                    ),
            )
            // 4. Affinity & Control
            .child(affinity_card);

        // Optional Ports chip card when sockets match this PID
        if !proc_sockets.is_empty() {
            let mut seen_ports: Vec<(SocketProtocol, u16, bool)> = Vec::new();
            for sock in proc_sockets {
                let is_listen = sock.state.eq_ignore_ascii_case("LISTEN");
                if let Some(existing) = seen_ports
                    .iter_mut()
                    .find(|(p, port, _)| *p == sock.protocol && *port == sock.local_port)
                {
                    if is_listen {
                        existing.2 = true;
                    }
                } else {
                    seen_ports.push((sock.protocol, sock.local_port, is_listen));
                }
            }
            seen_ports.sort_by(|a, b| b.2.cmp(&a.2).then_with(|| a.1.cmp(&b.1)));

            let total_unique = seen_ports.len();
            let max_chips = 16usize;
            let mut port_chips = div()
                .flex()
                .flex_row()
                .flex_wrap()
                .items_center()
                .gap(px(5.0));

            for (proto, port, is_listen) in seen_ports.into_iter().take(max_chips) {
                let (chip_fg, chip_bg, chip_border) = if is_listen {
                    (
                        theme.net_cyan,
                        theme.net_cyan_fill,
                        theme.net_cyan.opacity(0.35),
                    )
                } else {
                    (
                        theme.text_secondary,
                        theme.surface_high,
                        theme.border_subtle,
                    )
                };
                port_chips = port_chips.child(
                    div()
                        .px(px(7.0))
                        .py(px(2.0))
                        .rounded(px(SHAPE_XS))
                        .bg(chip_bg)
                        .border_1()
                        .border_color(chip_border)
                        .font_family(mono_font_family())
                        .text_size(px(11.0))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(chip_fg)
                        .whitespace_nowrap()
                        .child(SharedString::from(format!(
                            "{} :{port}",
                            Self::socket_proto_label(proto)
                        ))),
                );
            }

            if total_unique > max_chips {
                port_chips = port_chips.child(
                    div()
                        .px(px(7.0))
                        .py(px(2.0))
                        .rounded(px(SHAPE_XS))
                        .bg(theme.surface_high)
                        .border_1()
                        .border_color(theme.border_subtle)
                        .font_family(mono_font_family())
                        .text_size(px(11.0))
                        .text_color(theme.text_muted)
                        .whitespace_nowrap()
                        .child(SharedString::from(format!("+{}", total_unique - max_chips))),
                );
            }

            body = body.child(
                xray_card(density.card_pad())
                    .child(
                        div()
                            .flex()
                            .flex_row()
                            .items_center()
                            .justify_between()
                            .gap(px(8.0))
                            .child(Self::section_header_label(
                                IconName::Network,
                                t(lang, "监听/活跃端口", "Ports"),
                                theme.text_muted,
                            ))
                            .child(
                                div()
                                    .flex_shrink_0()
                                    .font_family(mono_font_family())
                                    .text_size(px(11.5))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(theme.net_cyan)
                                    .child(SharedString::from(total_unique.to_string())),
                            ),
                    )
                    .child(div().h(px(1.0)).w_full().bg(theme.border_subtle))
                    .child(
                        div()
                            .w_full()
                            .px(px(8.0))
                            .py(px(7.0))
                            .rounded(px(SHAPE_SM))
                            .bg(theme.surface_lowest)
                            .border_1()
                            .border_color(theme.border_subtle)
                            .child(port_chips),
                    ),
            );
        }

        // 5. Cgroup v2 Slice, Cmdline, CWD & Environment
        body = body.child(context_card);

        let mut hero_icon_frame = div()
            .w(px(42.0))
            .h(px(42.0))
            .flex_shrink_0()
            .rounded(px(SHAPE_MD))
            .bg(theme.stage_bg)
            .border_1()
            .border_color(theme.border_subtle)
            .flex()
            .items_center()
            .justify_center()
            .child(Self::render_process_badge(
                resolve_process_icon(&entry.display_name, &entry.name, &entry.origin).as_ref(),
                &entry.display_name,
                &initials,
                &entry.origin,
                34.0,
                theme,
            ));
        if !theme.is_dark {
            hero_icon_frame = hero_icon_frame.shadow_xs();
        }

        card.child(
            // Header
            div()
                .pb(px(10.0))
                .border_b_1()
                .border_color(theme.border_subtle)
                .flex()
                .flex_row()
                .items_center()
                .justify_between()
                .gap(px(8.0))
                .child(
                    div()
                        .flex()
                        .flex_row()
                        .items_center()
                        .gap(px(10.0))
                        .min_w_0()
                        .flex_1()
                        .child(hero_icon_frame)
                        .child(
                            div()
                                .flex()
                                .flex_col()
                                .gap(px(2.0))
                                .min_w_0()
                                .flex_1()
                                .child(
                                    div()
                                        .text_size(px(14.5))
                                        .font_weight(FontWeight::BOLD)
                                        .text_color(theme.text_primary)
                                        .truncate()
                                        .child(SharedString::from(entry.display_name.clone())),
                                )
                                .child(
                                    div()
                                        .font_family(mono_font_family())
                                        .text_size(px(11.5))
                                        .font_weight(FontWeight::NORMAL)
                                        .text_color(theme.text_muted)
                                        .truncate()
                                        .child(format!(
                                            "PID {} · {} · {} · Nice {}",
                                            id.pid,
                                            entry.user,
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
                        .rounded(px(SHAPE_SM))
                        .flex()
                        .items_center()
                        .justify_center()
                        .cursor_pointer()
                        .text_size(px(14.0))
                        .text_color(theme.text_secondary)
                        .hover(move |s| s.bg(hover_bg).text_color(close_hover_fg))
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.clear_selection(cx);
                        }))
                        .child(IconName::X),
                ),
        )
        .child(body)
        // Bottom macOS 27 action buttons
        .child(
            div()
                .pt(px(10.0))
                .border_t_1()
                .border_color(theme.border_subtle)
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
                                .h(px(34.0))
                                .rounded(px(SHAPE_SM))
                                .bg(theme.surface_high)
                                .border_1()
                                .border_color(theme.border_subtle)
                                .flex()
                                .flex_row()
                                .items_center()
                                .justify_center()
                                .gap(px(5.0))
                                .cursor_pointer()
                                .text_size(px(12.5))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(theme.text_primary)
                                .whitespace_nowrap()
                                .hover(move |s| s.bg(btn_hover_bg).border_color(btn_hover_border))
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    let sig = if is_stopped {
                                        ProcessSignal::Cont
                                    } else {
                                        ProcessSignal::Stop
                                    };
                                    this.telemetry.update(cx, |s, cx| {
                                        s.send_process_signal(id, sig, cx);
                                    });
                                }))
                                .child(
                                    div()
                                        .flex()
                                        .items_center()
                                        .justify_center()
                                        .text_size(px(12.5))
                                        .line_height(relative(1.0))
                                        .child(if is_stopped {
                                            IconName::Play
                                        } else {
                                            IconName::Pause
                                        }),
                                )
                                .child(if is_stopped {
                                    t(lang, "恢复 (CONT)", "Resume (CONT)")
                                } else {
                                    t(lang, "暂停 (STOP)", "Pause (STOP)")
                                }),
                        )
                        .child(
                            div()
                                .id("btn-proc-nice")
                                .flex_1()
                                .h(px(34.0))
                                .rounded(px(SHAPE_SM))
                                .bg(theme.surface_high)
                                .border_1()
                                .border_color(theme.border_subtle)
                                .flex()
                                .items_center()
                                .justify_center()
                                .cursor_pointer()
                                .font_family(mono_font_family())
                                .text_size(px(12.5))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(theme.text_primary)
                                .whitespace_nowrap()
                                .hover(move |s| s.bg(btn_hover_bg).border_color(btn_hover_border))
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
                                .h(px(34.0))
                                .rounded(px(SHAPE_SM))
                                .bg(term_bg)
                                .border_1()
                                .border_color(term_border)
                                .flex()
                                .flex_row()
                                .items_center()
                                .justify_center()
                                .gap(px(5.0))
                                .cursor_pointer()
                                .text_size(px(12.5))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(theme.danger)
                                .whitespace_nowrap()
                                .hover(move |s| s.bg(term_hover_bg).border_color(danger_color))
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.telemetry.update(cx, |s, cx| {
                                        s.send_process_signal(id, ProcessSignal::Term, cx);
                                    });
                                }))
                                .child(
                                    div()
                                        .flex()
                                        .items_center()
                                        .justify_center()
                                        .text_size(px(12.5))
                                        .line_height(relative(1.0))
                                        .child(IconName::X),
                                )
                                .child("SIGTERM"),
                        )
                        .child({
                            let mut kill_btn = div()
                                .id("btn-proc-kill")
                                .flex_1()
                                .h(px(34.0))
                                .rounded(px(SHAPE_SM))
                                .bg(theme.danger)
                                .border_1()
                                .border_color(kill_border)
                                .flex()
                                .flex_row()
                                .items_center()
                                .justify_center()
                                .gap(px(5.0))
                                .cursor_pointer()
                                .text_size(px(12.5))
                                .font_weight(FontWeight::BOLD)
                                .whitespace_nowrap()
                                .text_color(gpui_kit::hsla(0.0, 0.0, 1.0, 0.98))
                                .hover(move |s| s.bg(kill_hover_bg))
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.telemetry.update(cx, |s, cx| {
                                        s.send_process_signal(id, ProcessSignal::Kill, cx);
                                    });
                                }))
                                .child(
                                    div()
                                        .flex()
                                        .items_center()
                                        .justify_center()
                                        .text_size(px(12.5))
                                        .line_height(relative(1.0))
                                        .child(IconName::TriangleAlert),
                                )
                                .child("SIGKILL");
                            if !theme.is_dark {
                                kill_btn = kill_btn.shadow_xs();
                            }
                            kill_btn
                        }),
                ),
        )
        .with_animation(
            ("xray-inspector-entrance", anim_key),
            Animation::new(Duration::from_millis(140)).with_easing(cubic_ease_out),
            move |card, delta| {
                if is_overlay {
                    let slide_x = (1.0 - delta) * 20.0;
                    card.opacity((0.25 + 0.75 * delta).clamp(0.0, 1.0))
                        .right(px(-slide_x))
                } else {
                    let slide_up_px = (1.0 - delta) * 6.0;
                    card.opacity((0.22 + 0.78 * delta).clamp(0.0, 1.0))
                        .top(px(slide_up_px))
                }
            },
        )
    }

    #[allow(clippy::too_many_arguments)]
    fn render_context_menu(
        &self,
        menu: &ProcessContextMenu,
        static_info: &HostStaticInfo,
        tier: TableTier,
        window: &Window,
        lang: AppLanguage,
        theme: &ThemePalette,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let id = menu.id;
        let viewport = window.viewport_size();
        let sidebar_w = tier.sidebar_offset_px();
        let topbar_h = 56.0_f32;
        let view_w = (f32::from(viewport.width) - sidebar_w - 16.0).max(260.0);
        let view_h = (f32::from(viewport.height) - topbar_h - 16.0).max(240.0);
        let has_dual_ccd =
            static_info.cpu_ccd_labels.len() >= 2 && !static_info.cpu_physical_core_map.is_empty();
        let menu_w = 248.0_f32;
        let extra_ccd_h = if has_dual_ccd {
            10.0 + ((static_info.cpu_ccd_labels.len() + 1) as f32) * 32.0
        } else {
            0.0
        };
        let menu_h = 342.0_f32 + extra_ccd_h;

        let raw_x = f32::from(menu.position.x) - sidebar_w;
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
                    .text_size(px(12.5))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(theme.text_primary)
                    .truncate()
                    .child(SharedString::from(menu.display_name.clone())),
            )
            .child(
                div()
                    .font_family(mono_font_family())
                    .text_size(px(11.5))
                    .text_color(theme.text_muted)
                    .child(format!("PID {} · Nice {}", menu.pid, menu.nice)),
            );

        if let Some(cg) = cgroup_label {
            header = header.child(
                div()
                    .font_family(mono_font_family())
                    .text_size(px(11.5))
                    .text_color(theme.text_muted)
                    .truncate()
                    .child(SharedString::from(cg)),
            );
        }

        let mut menu_card = div()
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
                        this.studio_collapsed = false;
                        this.telemetry.update(cx, |s, cx| {
                            s.select_process(Some(id), cx);
                        });
                        this.close_context_menu(cx);
                    }))
                    .child(t(lang, "查看 X-Ray 进程透视", "Inspect Process (X-Ray)")),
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
                    .child(t(lang, "优雅结束 (SIGTERM)", "Terminate (SIGTERM)")),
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
                    .child(t(lang, "强制结束 (SIGKILL)", "Force Kill (SIGKILL)")),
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
                    .child(t(lang, "挂起进程 (SIGSTOP)", "Pause Process (SIGSTOP)")),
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
                    .child(t(lang, "恢复运行 (SIGCONT)", "Resume Process (SIGCONT)")),
            )
            .child(div().h(px(1.0)).my(px(2.0)).bg(theme.outline_variant))
            .child(
                div()
                    .id("ctx-sched-high")
                    .px(px(10.0))
                    .py(px(6.5))
                    .rounded(px(SHAPE_SM))
                    .cursor_pointer()
                    .text_size(px(12.0))
                    .text_color(theme.text_primary)
                    .hover(move |s| s.bg(hover_bg))
                    .on_click(cx.listener(move |this, _ev, _window, cx| {
                        this.telemetry.update(cx, |s, cx| {
                            s.set_process_scheduling(
                                id,
                                -5,
                                IoPriorityClass::BestEffort,
                                2,
                                "High".into(),
                                cx,
                            );
                        });
                        this.close_context_menu(cx);
                    }))
                    .child(t(lang, "提高优先级 (Nice -5)", "High Priority (Nice -5)")),
            )
            .child(
                div()
                    .id("ctx-sched-normal")
                    .px(px(10.0))
                    .py(px(6.5))
                    .rounded(px(SHAPE_SM))
                    .cursor_pointer()
                    .text_size(px(12.0))
                    .text_color(theme.text_primary)
                    .hover(move |s| s.bg(hover_bg))
                    .on_click(cx.listener(move |this, _ev, _window, cx| {
                        this.telemetry.update(cx, |s, cx| {
                            s.set_process_scheduling(
                                id,
                                0,
                                IoPriorityClass::BestEffort,
                                4,
                                "Normal".into(),
                                cx,
                            );
                        });
                        this.close_context_menu(cx);
                    }))
                    .child(t(
                        lang,
                        "恢复标准优先级 (Nice 0)",
                        "Normal Priority (Nice 0)",
                    )),
            )
            .child(
                div()
                    .id("ctx-renice")
                    .px(px(10.0))
                    .py(px(6.5))
                    .rounded(px(SHAPE_SM))
                    .cursor_pointer()
                    .text_size(px(12.0))
                    .text_color(theme.text_primary)
                    .hover(move |s| s.bg(hover_bg))
                    .on_click(cx.listener(move |this, _ev, _window, cx| {
                        this.telemetry.update(cx, |s, cx| {
                            s.set_process_scheduling(
                                id,
                                10,
                                IoPriorityClass::BestEffort,
                                6,
                                "Background".into(),
                                cx,
                            );
                        });
                        this.close_context_menu(cx);
                    }))
                    .child(t(lang, "后台降权 (Nice +10)", "Background (Nice +10)")),
            )
            .child(
                div()
                    .id("ctx-sched-idle")
                    .px(px(10.0))
                    .py(px(6.5))
                    .rounded(px(SHAPE_SM))
                    .cursor_pointer()
                    .text_size(px(12.0))
                    .text_color(theme.text_primary)
                    .hover(move |s| s.bg(hover_bg))
                    .on_click(cx.listener(move |this, _ev, _window, cx| {
                        this.telemetry.update(cx, |s, cx| {
                            s.set_process_scheduling(
                                id,
                                19,
                                IoPriorityClass::Idle,
                                0,
                                "Idle I/O".into(),
                                cx,
                            );
                        });
                        this.close_context_menu(cx);
                    }))
                    .child(t(
                        lang,
                        "极低 / 空闲 I/O (Nice +19)",
                        "Idle Priority (+19 / Idle I/O)",
                    )),
            );

        if has_dual_ccd {
            menu_card = menu_card.child(div().h(px(1.0)).my(px(2.0)).bg(theme.outline_variant));
            for (ccd_idx, ccd_label) in static_info.cpu_ccd_labels.iter().enumerate() {
                let ccd_threads: Vec<usize> = static_info
                    .cpu_physical_core_map
                    .iter()
                    .filter(|m| m.ccd_index == ccd_idx)
                    .flat_map(|m| m.threads.iter().copied())
                    .collect();
                if ccd_threads.is_empty() {
                    continue;
                }
                let label_click = ccd_label.clone();
                let item_text = format!("{} {ccd_label}", t(lang, "绑定到", "Pin to"));
                menu_card = menu_card.child(
                    div()
                        .id(("ctx-pin-ccd", ccd_idx))
                        .px(px(10.0))
                        .py(px(7.0))
                        .rounded(px(SHAPE_SM))
                        .cursor_pointer()
                        .text_size(px(12.0))
                        .text_color(theme.text_primary)
                        .hover(move |s| s.bg(hover_bg))
                        .on_click(cx.listener(move |this, _ev, _window, cx| {
                            let threads = ccd_threads.clone();
                            let label = label_click.clone();
                            this.telemetry.update(cx, |s, cx| {
                                s.set_process_cpu_affinity(id, &threads, &label, cx);
                            });
                            this.close_context_menu(cx);
                        }))
                        .child(SharedString::from(item_text)),
                );
            }

            let all_threads: Vec<usize> = static_info
                .cpu_physical_core_map
                .iter()
                .flat_map(|m| m.threads.iter().copied())
                .collect();
            if !all_threads.is_empty() {
                menu_card = menu_card.child(
                    div()
                        .id("ctx-pin-all-cores")
                        .px(px(10.0))
                        .py(px(7.0))
                        .rounded(px(SHAPE_SM))
                        .cursor_pointer()
                        .text_size(px(12.0))
                        .text_color(theme.text_secondary)
                        .hover(move |s| s.bg(hover_bg))
                        .on_click(cx.listener(move |this, _ev, _window, cx| {
                            let threads = all_threads.clone();
                            this.telemetry.update(cx, |s, cx| {
                                s.set_process_cpu_affinity(id, &threads, "All Cores", cx);
                            });
                            this.close_context_menu(cx);
                        }))
                        .child(t(lang, "恢复全核亲和度", "Pin to All Cores")),
                );
            }
        }

        menu_card = menu_card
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
                    .child(t(lang, "关闭菜单", "Close Menu")),
            );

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
            .child(menu_card)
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
        let density = UiDensity::from_viewport(vw);

        let state = self.telemetry.read(cx);
        let lang = state.resolved_language;
        let theme = ThemePalette::from_dark(state.dark_mode);
        let snapshot = state.latest.clone();
        let static_info = state.hub.static_info().clone();
        let is_frozen = state.effective_frozen();
        let selected_id = state.selected_process;
        let selected_detail = state.selected_detail.clone();
        let selected_sparkline = selected_id
            .map(|id| state.process_sparkline(id))
            .unwrap_or_default();
        let selected_sockets: Vec<NetworkSocketEntry> = selected_id
            .map(|id| {
                state
                    .sockets_cache
                    .iter()
                    .filter(|s| s.pid == Some(id.pid))
                    .cloned()
                    .collect()
            })
            .unwrap_or_default();

        // Memoize row sorting/grouping and metadata map so animation or hover frames
        // never re-run `build_process_rows` or rebuild the metadata HashMap.
        let cache_key: ProcessCacheKey = (
            snapshot.timestamp_ms,
            self.structure_rev,
            self.query.mode,
            self.query.scope,
            self.query.sort_by,
            self.query.sort_dir,
            self.query.search.clone(),
            is_frozen,
            self.list_hovered,
        );
        if self.cached_key.as_ref() != Some(&cache_key) {
            let structure_changed = self.last_rendered_structure_rev != self.structure_rev;
            let should_reorder = structure_changed
                || self.cached_rows.is_empty()
                || (!is_frozen
                    && !self.list_hovered
                    && now.duration_since(self.last_reorder_at) >= Duration::from_millis(2500));

            if should_reorder {
                self.freeze_state.set_frozen(false);
                self.cached_rows = build_process_rows(
                    &snapshot.processes,
                    snapshot.memory.total_bytes,
                    &self.query,
                    &mut self.freeze_state,
                );
                self.last_reorder_at = now;
            } else {
                self.freeze_state.set_frozen(true);
                self.cached_rows = build_process_rows(
                    &snapshot.processes,
                    snapshot.memory.total_bytes,
                    &self.query,
                    &mut self.freeze_state,
                );
            }
            self.last_rendered_structure_rev = self.structure_rev;
            self.cached_proc_meta = snapshot
                .processes
                .iter()
                .map(|p| {
                    (
                        p.id,
                        ProcessRowMeta {
                            user: p.user.clone(),
                            origin: p.origin.clone(),
                            icon_path: resolve_process_icon(&p.display_name, &p.name, &p.origin),
                            state: p.state,
                            nice: p.nice,
                            threads: p.threads,
                            gpu_mem_bytes: p.gpu_mem_bytes,
                            cgroup: p.cgroup_path.clone(),
                        },
                    )
                })
                .collect();
            self.cached_key = Some(cache_key);
        }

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

        let selected_entry =
            selected_id.and_then(|id| snapshot.processes.iter().find(|p| p.id == id).cloned());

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

            let is_sel = selected_id == Some(row.primary_id);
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
                lang,
                &theme,
                cx,
            ));
        }
        self.damped_cpu_bars = next_damped_bars;

        // Left Flush Process List Pane
        let list_pane = div()
            .flex_1()
            .min_w_0()
            .h_full()
            .px(px(16.0))
            .py(px(10.0))
            .flex()
            .flex_col()
            .gap(px(6.0))
            .child(self.render_control_strip(&snapshot, tier, is_frozen, lang, &theme, cx))
            .child(
                div()
                    .flex_1()
                    .min_h_0()
                    .flex()
                    .flex_col()
                    .border_t_1()
                    .border_b_1()
                    .border_color(theme.border_subtle)
                    .child(self.render_table_header(tier, lang, &theme, cx))
                    .child(
                        div()
                            .id("process-list-scroll")
                            .flex_1()
                            .min_h_0()
                            .overflow_y_scroll()
                            .pt(px(6.0))
                            .pb(px(12.0))
                            .flex()
                            .flex_col()
                            .gap(px(2.0))
                            .on_hover(cx.listener(|this, hovered: &bool, _window, cx| {
                                if this.list_hovered != *hovered {
                                    this.list_hovered = *hovered;
                                    if !*hovered {
                                        cx.notify();
                                    }
                                }
                            }))
                            .children(if row_elements.is_empty() {
                                let has_active_filter = !self.query.search.trim().is_empty()
                                    || self.query.scope != ProcessScopeFilter::All;
                                let reset_hover_bg = theme.surface_high;
                                let reset_hover_border = theme.border_strong;
                                let mut empty_box = div()
                                    .flex_1()
                                    .w_full()
                                    .py(px(48.0))
                                    .px(px(16.0))
                                    .flex()
                                    .flex_col()
                                    .items_center()
                                    .justify_center()
                                    .gap(px(8.0))
                                    .child(
                                        div()
                                            .w(px(38.0))
                                            .h(px(38.0))
                                            .rounded(px(SHAPE_MD))
                                            .bg(theme.surface_container)
                                            .border_1()
                                            .border_color(theme.border_subtle)
                                            .flex()
                                            .items_center()
                                            .justify_center()
                                            .text_size(px(16.0))
                                            .line_height(relative(1.0))
                                            .text_color(theme.text_muted)
                                            .child(IconName::Search),
                                    )
                                    .child(
                                        div()
                                            .text_size(px(13.0))
                                            .font_weight(FontWeight::SEMIBOLD)
                                            .text_color(theme.text_secondary)
                                            .whitespace_nowrap()
                                            .child(t(
                                                lang,
                                                "未找到匹配的进程",
                                                "No matching processes",
                                            )),
                                    )
                                    .child(
                                        div()
                                            .text_size(px(12.0))
                                            .text_color(theme.text_muted)
                                            .child(t(
                                                lang,
                                                "尝试调整搜索关键词或切换作用域筛选",
                                                "Try adjusting your search query or scope filter",
                                            )),
                                    );
                                if has_active_filter {
                                    empty_box = empty_box.child(
                                        div()
                                            .id("proc-empty-reset")
                                            .mt(px(4.0))
                                            .h(px(30.0))
                                            .px(px(12.0))
                                            .rounded(px(SHAPE_SM))
                                            .bg(theme.surface_container)
                                            .border_1()
                                            .border_color(theme.border_subtle)
                                            .cursor_pointer()
                                            .flex()
                                            .flex_row()
                                            .items_center()
                                            .justify_center()
                                            .gap(px(5.0))
                                            .text_size(px(12.0))
                                            .font_weight(FontWeight::MEDIUM)
                                            .text_color(theme.text_primary)
                                            .whitespace_nowrap()
                                            .hover(move |s| {
                                                s.bg(reset_hover_bg)
                                                    .border_color(reset_hover_border)
                                            })
                                            .on_click(cx.listener(|this, _ev, _window, cx| {
                                                this.query.search.clear();
                                                this.query.scope = ProcessScopeFilter::All;
                                                this.bump_structure_rev();
                                                cx.notify();
                                            }))
                                            .child(
                                                div()
                                                    .flex()
                                                    .items_center()
                                                    .justify_center()
                                                    .text_size(px(12.0))
                                                    .line_height(relative(1.0))
                                                    .child(IconName::RefreshCw),
                                            )
                                            .child(t(lang, "重置筛选条件", "Reset Filters")),
                                    );
                                }
                                vec![empty_box.into_any_element()]
                            } else {
                                row_elements
                                    .into_iter()
                                    .map(IntoElement::into_any_element)
                                    .collect()
                            }),
                    ),
            );

        // Main Split Stage
        let mut split_stage = div()
            .relative()
            .flex_1()
            .min_h_0()
            .flex()
            .flex_row()
            .child(list_pane);

        if tier.uses_overlay_inspector() {
            // M / S: Overlay X-Ray drawer only when a process is explicitly selected
            if let Some(entry) = selected_entry {
                let scrim = div()
                    .id("inspector-overlay-scrim")
                    .absolute()
                    .inset_0()
                    .bg(theme.scrim)
                    .on_click(cx.listener(|this, _ev, _window, cx| {
                        this.clear_selection(cx);
                    }))
                    .child(self.render_xray_inspector(
                        &entry,
                        selected_detail.as_ref(),
                        &static_info,
                        &selected_sockets,
                        selected_sparkline,
                        tier,
                        density,
                        true,
                        lang,
                        &theme,
                        cx,
                    ));
                split_stage = split_stage.child(scrim);
            }
        } else if !self.studio_collapsed {
            // XL / L: Context-Morphing Right Studio (Spotlight when unselected, X-Ray when selected)
            if let Some(entry) = selected_entry {
                split_stage = split_stage.child(self.render_xray_inspector(
                    &entry,
                    selected_detail.as_ref(),
                    &static_info,
                    &selected_sockets,
                    selected_sparkline,
                    tier,
                    density,
                    false,
                    lang,
                    &theme,
                    cx,
                ));
            } else {
                split_stage = split_stage.child(self.render_cgroup_spotlight(
                    &snapshot,
                    &static_info,
                    tier,
                    density,
                    lang,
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
            .child(self.render_lumen_horizon(&snapshot, &static_info, vw, lang, &theme, cx))
            .child(split_stage);

        if let Some(menu) = self.context_menu.clone() {
            root = root.child(self.render_context_menu(
                &menu,
                &static_info,
                tier,
                window,
                lang,
                &theme,
                cx,
            ));
        }

        root
    }
}
