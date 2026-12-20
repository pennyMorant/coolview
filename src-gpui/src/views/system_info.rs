use std::time::Duration;

use coolview_app::{AppLanguage, InstallKind};
use coolview_core::model::{HostStaticInfo, SensorKind, SystemSnapshot};
use coolview_view_logic::{format_bps, format_bytes, format_freq_mhz, format_pct, format_uptime};
use gpui_kit::{
    Bounds, ClipboardItem, Context, FontWeight, Hsla, InteractiveElement, IntoElement,
    ParentElement, Point, Render, SharedString, Size, StatefulInteractiveElement, Styled, Task,
    Window, assets::IconName, canvas, div, fill, hsla, px,
};

use crate::i18n::t;
use crate::state::TelemetryEntity;
use crate::theme::{
    SHAPE_LG, SHAPE_MD, SHAPE_SM, SHAPE_XS, ThemePalette, UiDensity, mono_font_family,
};
use crate::widgets::anim::{lerp_hsla, paint_filled_circle};
use crate::widgets::brand_logo::brand_logo;
use crate::widgets::micro_bar::full_width_bar;

/// System & Thermal Dossier ("整机与温控") — Sculptural Linux Workstation Dossier.
pub struct SystemInfoView {
    telemetry: TelemetryEntity,
    copied_feedback: bool,
    copy_reset_task: Option<Task<()>>,
}

impl SystemInfoView {
    pub fn new(telemetry: TelemetryEntity) -> Self {
        Self {
            telemetry,
            copied_feedback: false,
            copy_reset_task: None,
        }
    }

    fn install_kind_label(kind: &InstallKind) -> &'static str {
        match kind {
            InstallKind::AppImage { .. } => "AppImage",
            InstallKind::DebPackage { .. } => "DEB",
            InstallKind::RpmPackage { .. } => "RPM",
            InstallKind::StandaloneBinary { .. } => "Binary",
            InstallKind::ManagedReadOnly { .. } => "Managed",
        }
    }

    fn format_link_speed(mbps: u32) -> String {
        if mbps >= 1_000 {
            let gbps = mbps as f32 / 1000.0;
            if (gbps - gbps.round()).abs() < 0.05 {
                format!("{gbps:.0} Gbps")
            } else {
                format!("{gbps:.1} Gbps")
            }
        } else {
            format!("{mbps} Mbps")
        }
    }

    fn build_hardware_summary(
        static_info: &HostStaticInfo,
        snapshot: &SystemSnapshot,
        version_badge: &str,
    ) -> String {
        let mut lines = Vec::new();
        lines.push(format!("Coolview System Summary ({version_badge})"));
        lines.push(format!("Host: {}", static_info.hostname));
        lines.push(format!(
            "OS: {} ({})",
            static_info.os_name,
            std::env::consts::ARCH
        ));
        lines.push(format!("Kernel: {}", static_info.kernel_version));
        if !static_info.display_session.trim().is_empty() {
            lines.push(format!("Display: {}", static_info.display_session));
        }
        lines.push(format!("Uptime: {}", format_uptime(snapshot.uptime_secs)));

        let l3 = static_info
            .cpu_l3_cache_bytes
            .filter(|&b| b > 0)
            .map(|b| format!(", L3 {}", format_bytes(b)))
            .unwrap_or_default();
        lines.push(format!(
            "CPU: {} ({}C/{}T{l3})",
            static_info.cpu_model, static_info.physical_cores, static_info.logical_cores
        ));

        if let Some(ref board) = static_info.motherboard {
            let bios = match (
                static_info.bios_version.as_deref(),
                static_info.bios_date.as_deref(),
            ) {
                (Some(v), Some(d)) => format!(" (BIOS {v}, {d})"),
                (Some(v), None) => format!(" (BIOS {v})"),
                _ => String::new(),
            };
            lines.push(format!("Motherboard: {board}{bios}"));
        }

        let mem_spec = static_info
            .memory_spec
            .as_deref()
            .map(|s| format!(" · {s}"))
            .unwrap_or_default();
        lines.push(format!(
            "Memory: {} total ({} used){mem_spec}",
            format_bytes(snapshot.memory.total_bytes),
            format_bytes(snapshot.memory.used_bytes)
        ));

        if !snapshot.gpus.is_empty() {
            let gpus: Vec<String> = snapshot
                .gpus
                .iter()
                .map(|g| {
                    if g.vram_total_bytes > 0 {
                        format!("{} ({})", g.name, format_bytes(g.vram_total_bytes))
                    } else {
                        g.name.clone()
                    }
                })
                .collect();
            lines.push(format!("GPU: {}", gpus.join(" | ")));
        }

        if !snapshot.disks.is_empty() {
            let disks: Vec<String> = snapshot
                .disks
                .iter()
                .map(|d| {
                    let model = if d.model.trim().is_empty() {
                        d.name.as_str()
                    } else {
                        d.model.trim()
                    };
                    if d.total_bytes > 0 {
                        format!("{model} ({})", format_bytes(d.total_bytes))
                    } else {
                        model.to_string()
                    }
                })
                .collect();
            lines.push(format!("Storage: {}", disks.join(" | ")));
        }

        let phys_nics: Vec<String> = snapshot
            .networks
            .iter()
            .filter(|n| !n.is_virtual)
            .map(|n| match n.model.as_deref() {
                Some(m) if !m.trim().is_empty() => format!("{} ({})", m.trim(), n.interface),
                _ => n.interface.clone(),
            })
            .collect();
        if !phys_nics.is_empty() {
            lines.push(format!("Network: {}", phys_nics.join(" | ")));
        }

        lines.join("\n")
    }

    fn render_chip(label: impl Into<SharedString>, fg: Hsla, bg: Hsla) -> impl IntoElement {
        div()
            .h(px(20.0))
            .px(px(6.5))
            .rounded(px(SHAPE_XS))
            .bg(bg)
            .border_1()
            .border_color(fg.opacity(0.18))
            .flex()
            .items_center()
            .text_size(px(11.5))
            .font_weight(FontWeight::MEDIUM)
            .text_color(fg)
            .flex_shrink_0()
            .whitespace_nowrap()
            .child(label.into())
    }

    fn render_mono_chip(label: impl Into<SharedString>, fg: Hsla, bg: Hsla) -> impl IntoElement {
        div()
            .h(px(20.0))
            .px(px(6.5))
            .rounded(px(SHAPE_XS))
            .bg(bg)
            .border_1()
            .border_color(fg.opacity(0.18))
            .flex()
            .items_center()
            .font_family(mono_font_family())
            .text_size(px(11.5))
            .font_weight(FontWeight::MEDIUM)
            .text_color(fg)
            .flex_shrink_0()
            .whitespace_nowrap()
            .child(label.into())
    }

    fn render_kv_row(
        label: &'static str,
        value: String,
        value_color: Hsla,
        theme: &ThemePalette,
    ) -> impl IntoElement {
        let row_hover = theme.row_hover;
        div()
            .w_full()
            .min_h(px(23.0))
            .px(px(6.0))
            .py(px(1.5))
            .rounded(px(SHAPE_XS))
            .hover(move |s| s.bg(row_hover))
            .flex()
            .flex_row()
            .items_center()
            .justify_between()
            .gap(px(12.0))
            .text_size(px(12.0))
            .child(
                div()
                    .font_weight(FontWeight::NORMAL)
                    .text_color(theme.text_muted)
                    .flex_shrink_0()
                    .whitespace_nowrap()
                    .child(label),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .font_family(mono_font_family())
                    .text_size(px(12.0))
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(value_color)
                    .text_right()
                    .whitespace_nowrap()
                    .truncate()
                    .child(SharedString::from(value)),
            )
    }

    fn render_card_header(
        icon: IconName,
        title: &'static str,
        badge: Option<(String, Hsla, Hsla)>,
        accent_color: Hsla,
        accent_bg: Hsla,
        theme: &ThemePalette,
    ) -> impl IntoElement {
        let mut row = div()
            .flex()
            .flex_row()
            .items_center()
            .justify_between()
            .gap(px(8.0))
            .flex_shrink_0()
            .child(
                div()
                    .flex_1()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap(px(9.0))
                    .min_w_0()
                    .child(
                        div()
                            .w(px(26.0))
                            .h(px(26.0))
                            .rounded(px(SHAPE_SM))
                            .bg(accent_bg)
                            .border_1()
                            .border_color(accent_color.opacity(0.22))
                            .flex()
                            .items_center()
                            .justify_center()
                            .text_size(px(13.5))
                            .text_color(accent_color)
                            .flex_shrink_0()
                            .child(icon),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .text_size(px(14.5))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(theme.text_primary)
                            .truncate()
                            .child(title),
                    ),
            );

        if let Some((text, fg, bg)) = badge {
            row = row.child(Self::render_mono_chip(text, fg, bg));
        }

        row
    }

    fn render_empty_state(
        icon: IconName,
        message: &'static str,
        theme: &ThemePalette,
    ) -> impl IntoElement {
        div()
            .p(px(12.0))
            .rounded(px(SHAPE_MD))
            .bg(theme.stage_bg)
            .border_1()
            .border_color(theme.border_subtle)
            .flex()
            .flex_row()
            .items_center()
            .gap(px(10.0))
            .child(
                div()
                    .w(px(28.0))
                    .h(px(28.0))
                    .rounded(px(SHAPE_SM))
                    .bg(theme.surface_high)
                    .flex()
                    .items_center()
                    .justify_center()
                    .text_size(px(14.0))
                    .text_color(theme.text_muted)
                    .flex_shrink_0()
                    .child(icon),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .text_size(px(12.5))
                    .text_color(theme.text_muted)
                    .child(message),
            )
    }

    fn render_cpu_topology_card(
        static_info: &HostStaticInfo,
        snapshot: &SystemSnapshot,
        lang: AppLanguage,
        theme: &ThemePalette,
        density: UiDensity,
        in_row: bool,
    ) -> impl IntoElement {
        let mut cache_parts = Vec::new();
        if let Some(l1) = static_info.cpu_l1_cache_bytes.filter(|&b| b > 0) {
            cache_parts.push(format!("L1 {}", format_bytes(l1)));
        }
        if let Some(l2) = static_info.cpu_l2_cache_bytes.filter(|&b| b > 0) {
            cache_parts.push(format!("L2 {}", format_bytes(l2)));
        }
        if let Some(l3) = static_info.cpu_l3_cache_bytes.filter(|&b| b > 0) {
            cache_parts.push(format!("L3 {}", format_bytes(l3)));
        }
        let cache_text = if cache_parts.is_empty() {
            "—".to_string()
        } else {
            cache_parts.join(" · ")
        };

        let temp_text = snapshot
            .cpu
            .temp_celsius
            .map(|t| format!("{t:.1}°C"))
            .unwrap_or_else(|| "—".to_string());
        let power_text = snapshot
            .cpu
            .power_watts
            .map(|w| format!("{w:.1} W"))
            .unwrap_or_else(|| "—".to_string());
        let load_text = format!(
            "{:.2} / {:.2} / {:.2}",
            snapshot.cpu.load_avg[0], snapshot.cpu.load_avg[1], snapshot.cpu.load_avg[2]
        );

        let mut kv_list = div()
            .flex()
            .flex_col()
            .gap(px(6.0))
            .child(Self::render_kv_row(
                t(lang, "缓存拓扑 (L1/L2/L3)", "Cache (L1/L2/L3)"),
                cache_text,
                theme.text_primary,
                theme,
            ))
            .child(Self::render_kv_row(
                t(lang, "当前平均频率", "Avg Frequency"),
                format_freq_mhz(snapshot.cpu.avg_freq_mhz),
                theme.text_primary,
                theme,
            ));

        if let Some(max_mhz) = static_info.cpu_max_freq_mhz.filter(|&m| m > 0) {
            kv_list = kv_list.child(Self::render_kv_row(
                t(lang, "最高睿频", "Max Boost Freq"),
                format_freq_mhz(max_mhz),
                theme.cpu_blue,
                theme,
            ));
        }

        if let Some(ref governor) = static_info.cpu_governor
            && !governor.trim().is_empty()
        {
            kv_list = kv_list.child(Self::render_kv_row(
                t(lang, "调频策略 (Governor)", "CPU Governor"),
                governor.trim().to_string(),
                theme.text_secondary,
                theme,
            ));
        }

        kv_list = kv_list
            .child(Self::render_kv_row(
                t(lang, "封装温度 / 功耗", "Package Temp / Power"),
                format!("{temp_text} · {power_text}"),
                theme.disk_amber,
                theme,
            ))
            .child(Self::render_kv_row(
                t(lang, "系统负载 (1/5/15m)", "Load Avg (1/5/15m)"),
                load_text,
                theme.text_secondary,
                theme,
            ));

        let mut card = if in_row {
            div().flex_1().min_w(px(0.0))
        } else {
            div().w_full().flex_shrink_0()
        }
        .p(px(density.card_pad()))
        .rounded(px(SHAPE_LG))
        .bg(theme.surface_container)
        .border_1()
        .border_color(if theme.is_dark {
            theme.border_subtle.opacity(0.62)
        } else {
            theme.border_subtle
        })
        .flex()
        .flex_col()
        .gap(px(10.0))
        .child(Self::render_card_header(
            IconName::Cpu,
            t(lang, "处理器与缓存拓扑", "CPU & Cache Topology"),
            Some((
                format!(
                    "{}C / {}T",
                    static_info.physical_cores, static_info.logical_cores
                ),
                theme.text_secondary,
                theme.stage_bg,
            )),
            theme.cpu_blue,
            theme.cpu_blue_fill,
            theme,
        ))
        .child(
            div()
                .p(px(10.0))
                .rounded(px(SHAPE_MD))
                .bg(theme.stage_bg)
                .border_1()
                .border_color(theme.border_subtle)
                .flex()
                .flex_col()
                .gap(px(6.0))
                .child(
                    div()
                        .min_w_0()
                        .w_full()
                        .text_size(px(13.0))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(theme.text_primary)
                        .truncate()
                        .child(SharedString::from(static_info.cpu_model.clone())),
                )
                .child(
                    div()
                        .flex()
                        .flex_row()
                        .items_center()
                        .justify_between()
                        .text_size(px(12.5))
                        .child(div().text_color(theme.text_muted).child(t(
                            lang,
                            "实时总利用率",
                            "Live Total Utilization",
                        )))
                        .child(
                            div()
                                .font_family(mono_font_family())
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(theme.cpu_blue)
                                .child(format_pct(snapshot.cpu.total_pct)),
                        ),
                )
                .child(full_width_bar(
                    snapshot.cpu.total_pct / 100.0,
                    theme.cpu_blue,
                    theme.surface_highest,
                    density.bar_height(),
                )),
        )
        .child(kv_list);

        if static_info.cpu_ccd_labels.len() >= 2 {
            let mut ccd_chips = div()
                .flex()
                .flex_row()
                .flex_wrap()
                .items_center()
                .gap(px(5.0));
            for (ccd_idx, label) in static_info.cpu_ccd_labels.iter().enumerate() {
                let ccd_cores = static_info
                    .cpu_physical_core_map
                    .iter()
                    .filter(|m| m.ccd_index == ccd_idx)
                    .count();
                let chip_text = if ccd_cores > 0 {
                    format!("{label} · {ccd_cores}C")
                } else {
                    label.clone()
                };
                let is_vcache = label.contains("3D V-Cache") || label.contains("V-Cache");
                let (fg, bg) = if is_vcache || ccd_idx == 0 {
                    (theme.cpu_blue, theme.cpu_blue_fill)
                } else {
                    (theme.mem_violet, theme.mem_violet_fill)
                };
                ccd_chips = ccd_chips.child(Self::render_mono_chip(chip_text, fg, bg));
            }
            card = card.child(
                div()
                    .mt(px(2.0))
                    .pt(px(8.0))
                    .border_t_1()
                    .border_color(theme.border_subtle)
                    .flex()
                    .flex_col()
                    .gap(px(5.0))
                    .child(
                        div()
                            .text_size(px(11.5))
                            .text_color(theme.text_muted)
                            .child(t(lang, "CCD 簇拓扑", "CCD Topology")),
                    )
                    .child(ccd_chips),
            );
        }

        if !static_info.cpu_features.is_empty() {
            let mut isa_chips = div()
                .flex()
                .flex_row()
                .flex_wrap()
                .items_center()
                .gap(px(5.0));
            for feat in &static_info.cpu_features {
                isa_chips = isa_chips.child(Self::render_mono_chip(
                    feat.clone(),
                    theme.text_secondary,
                    theme.surface_high,
                ));
            }
            card = card.child(
                div()
                    .mt(px(2.0))
                    .pt(px(8.0))
                    .border_t_1()
                    .border_color(theme.border_subtle)
                    .flex()
                    .flex_col()
                    .gap(px(5.0))
                    .child(
                        div()
                            .text_size(px(11.5))
                            .text_color(theme.text_muted)
                            .child(t(lang, "指令集扩展 (ISA)", "ISA Extensions")),
                    )
                    .child(isa_chips),
            );
        }

        if !theme.is_dark {
            card = card.shadow_xs();
        }

        card
    }

    fn render_memory_topology_card(
        static_info: &HostStaticInfo,
        snapshot: &SystemSnapshot,
        lang: AppLanguage,
        theme: &ThemePalette,
        density: UiDensity,
        in_row: bool,
    ) -> impl IntoElement {
        let mem = &snapshot.memory;
        let used_ratio = if mem.total_bytes > 0 {
            (mem.used_bytes as f32 / mem.total_bytes as f32).clamp(0.0, 1.0)
        } else {
            0.0
        };
        let cache_buf = mem.cached_bytes.saturating_add(mem.buffers_bytes);
        let spec_text = static_info
            .memory_spec
            .clone()
            .unwrap_or_else(|| t(lang, "未知 DDR 规格", "Unknown DDR Spec").to_string());
        let swap_text = if mem.swap_total_bytes > 0 {
            format!(
                "{} / {}",
                format_bytes(mem.swap_used_bytes),
                format_bytes(mem.swap_total_bytes)
            )
        } else {
            t(lang, "未配置", "None").to_string()
        };
        let zram_text = mem
            .zram
            .as_ref()
            .filter(|z| z.orig_data_bytes > 0 || z.mem_used_total_bytes > 0)
            .map(|z| {
                let saved = z.orig_data_bytes.saturating_sub(z.mem_used_total_bytes);
                if lang.is_zh() {
                    format!(
                        "{:.2}x (净省 {})",
                        z.compression_ratio(),
                        format_bytes(saved)
                    )
                } else {
                    format!(
                        "{:.2}x (saved {})",
                        z.compression_ratio(),
                        format_bytes(saved)
                    )
                }
            })
            .unwrap_or_else(|| t(lang, "未启用", "Inactive").to_string());

        let populated_count = static_info
            .memory_dimms
            .iter()
            .filter(|d| d.size_bytes > 0)
            .count();
        let total_slots = static_info
            .memory_slots_total
            .unwrap_or(static_info.memory_dimms.len())
            .max(populated_count);

        let mut kv_list = div()
            .flex()
            .flex_col()
            .gap(px(6.0))
            .child(Self::render_kv_row(
                t(lang, "立即可用 (Available)", "Available"),
                format_bytes(mem.available_bytes),
                theme.status_healthy,
                theme,
            ))
            .child(Self::render_kv_row(
                t(lang, "页缓存 + 缓冲", "Page Cache + Buffers"),
                format_bytes(cache_buf),
                theme.cpu_blue,
                theme,
            ))
            .child(Self::render_kv_row(
                t(lang, "ZRAM 压缩池", "ZRAM Pool"),
                zram_text,
                theme.zram_teal,
                theme,
            ))
            .child(Self::render_kv_row(
                t(lang, "Swap 交换分区", "Swap"),
                swap_text,
                theme.text_secondary,
                theme,
            ));

        if total_slots > 0 {
            kv_list = kv_list.child(Self::render_kv_row(
                t(lang, "插槽占用", "Slot Occupancy"),
                format!(
                    "{populated_count} / {total_slots} {}",
                    t(lang, "插槽", "slots")
                ),
                theme.text_primary,
                theme,
            ));
        }

        let mut card = if in_row {
            div().flex_1().min_w(px(0.0))
        } else {
            div().w_full().flex_shrink_0()
        }
        .p(px(density.card_pad()))
        .rounded(px(SHAPE_LG))
        .bg(theme.surface_container)
        .border_1()
        .border_color(if theme.is_dark {
            theme.border_subtle.opacity(0.62)
        } else {
            theme.border_subtle
        })
        .flex()
        .flex_col()
        .gap(px(10.0))
        .child(Self::render_card_header(
            IconName::Layers,
            t(lang, "内存与 ZRAM 压缩池", "Memory & ZRAM Pool"),
            Some((
                format_bytes(mem.total_bytes),
                theme.text_secondary,
                theme.stage_bg,
            )),
            theme.mem_violet,
            theme.mem_violet_fill,
            theme,
        ))
        .child(
            div()
                .p(px(10.0))
                .rounded(px(SHAPE_MD))
                .bg(theme.stage_bg)
                .border_1()
                .border_color(theme.border_subtle)
                .flex()
                .flex_col()
                .gap(px(6.0))
                .child(
                    div()
                        .min_w_0()
                        .w_full()
                        .text_size(px(13.0))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(theme.text_primary)
                        .truncate()
                        .child(SharedString::from(spec_text)),
                )
                .child(
                    div()
                        .flex()
                        .flex_row()
                        .items_center()
                        .justify_between()
                        .text_size(px(12.5))
                        .child(
                            div()
                                .flex()
                                .flex_row()
                                .items_baseline()
                                .gap(px(5.0))
                                .child(
                                    div()
                                        .text_color(theme.text_muted)
                                        .child(t(lang, "已用", "Used")),
                                )
                                .child(
                                    div()
                                        .font_family(mono_font_family())
                                        .font_weight(FontWeight::MEDIUM)
                                        .text_color(theme.text_secondary)
                                        .child(format_bytes(mem.used_bytes)),
                                ),
                        )
                        .child(
                            div()
                                .font_family(mono_font_family())
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(theme.mem_violet)
                                .child(format_pct(used_ratio * 100.0)),
                        ),
                )
                .child(full_width_bar(
                    used_ratio,
                    theme.mem_violet,
                    theme.surface_highest,
                    density.bar_height(),
                )),
        )
        .child(kv_list);

        if !static_info.memory_dimms.is_empty() {
            let mut dimm_rack = div()
                .flex()
                .flex_row()
                .flex_wrap()
                .items_stretch()
                .gap(px(6.0));
            for (idx, dimm) in static_info.memory_dimms.iter().enumerate() {
                let slot_name = if dimm.slot.trim().is_empty() {
                    format!("DIMM {}", idx + 1)
                } else {
                    dimm.slot.trim().to_string()
                };
                if dimm.size_bytes > 0 {
                    let cap_str = format_bytes(dimm.size_bytes);
                    let mut spec_parts = Vec::new();
                    if let Some(ref mt) = dimm.mem_type
                        && !mt.trim().is_empty()
                    {
                        spec_parts.push(mt.trim().to_string());
                    }
                    if let Some(speed) = dimm.speed_mts.filter(|&s| s > 0) {
                        spec_parts.push(format!("{speed} MT/s"));
                    }
                    if let Some(ref mfg) = dimm.manufacturer
                        && !mfg.trim().is_empty()
                    {
                        spec_parts.push(mfg.trim().to_string());
                    }
                    let subtitle = spec_parts.join(" · ");

                    let populated_border = theme.mem_violet.opacity(0.35);
                    let populated_hover_border = theme.mem_violet.opacity(0.55);
                    let surface_high = theme.surface_high;

                    let mut slot_card = div()
                        .flex_1()
                        .min_w(px(108.0))
                        .min_h(px(74.0))
                        .p(px(8.0))
                        .rounded(px(SHAPE_SM))
                        .bg(theme.surface_container)
                        .border_1()
                        .border_color(populated_border)
                        .hover(move |s| s.bg(surface_high).border_color(populated_hover_border))
                        .flex()
                        .flex_col()
                        .gap(px(4.5))
                        .child(
                            div()
                                .w_full()
                                .h(px(3.0))
                                .rounded_full()
                                .bg(theme.mem_violet)
                                .flex_shrink_0(),
                        )
                        .child(
                            div()
                                .min_w_0()
                                .w_full()
                                .font_family(mono_font_family())
                                .text_size(px(10.5))
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(theme.text_muted)
                                .truncate()
                                .child(SharedString::from(slot_name)),
                        )
                        .child(
                            div()
                                .min_w_0()
                                .w_full()
                                .font_family(mono_font_family())
                                .text_size(px(14.0))
                                .font_weight(FontWeight::BOLD)
                                .text_color(theme.text_primary)
                                .truncate()
                                .child(SharedString::from(cap_str)),
                        );

                    if !subtitle.is_empty() {
                        slot_card = slot_card.child(
                            div()
                                .min_w_0()
                                .w_full()
                                .font_family(mono_font_family())
                                .text_size(px(10.5))
                                .font_weight(FontWeight::NORMAL)
                                .text_color(theme.text_secondary)
                                .truncate()
                                .child(SharedString::from(subtitle)),
                        );
                    }

                    dimm_rack = dimm_rack.child(slot_card);
                } else {
                    dimm_rack =
                        dimm_rack.child(Self::render_empty_dimm_slot(slot_name, lang, theme));
                }
            }

            if let Some(slots_total) = static_info.memory_slots_total {
                let padded_total = slots_total.min(8);
                for slot_idx in static_info.memory_dimms.len()..padded_total {
                    dimm_rack = dimm_rack.child(Self::render_empty_dimm_slot(
                        format!("DIMM {}", slot_idx + 1),
                        lang,
                        theme,
                    ));
                }
            }

            card = card.child(
                div()
                    .mt(px(2.0))
                    .pt(px(8.0))
                    .border_t_1()
                    .border_color(theme.border_subtle)
                    .flex()
                    .flex_col()
                    .gap(px(6.0))
                    .child(
                        div()
                            .text_size(px(11.5))
                            .text_color(theme.text_muted)
                            .child(t(lang, "DIMM 插槽布局", "DIMM Slot Layout")),
                    )
                    .child(dimm_rack),
            );
        }

        if !theme.is_dark {
            card = card.shadow_xs();
        }

        card
    }

    fn render_empty_dimm_slot(
        slot_label: String,
        lang: AppLanguage,
        theme: &ThemePalette,
    ) -> impl IntoElement {
        div()
            .flex_1()
            .min_w(px(108.0))
            .min_h(px(74.0))
            .p(px(8.0))
            .rounded(px(SHAPE_SM))
            .bg(theme.stage_bg)
            .border_1()
            .border_color(theme.border_subtle)
            .opacity(0.76)
            .flex()
            .flex_col()
            .justify_between()
            .gap(px(4.5))
            .child(
                div()
                    .w_full()
                    .h(px(3.0))
                    .rounded_full()
                    .bg(theme.border_subtle)
                    .flex_shrink_0(),
            )
            .child(
                div()
                    .min_w_0()
                    .w_full()
                    .font_family(mono_font_family())
                    .text_size(px(10.5))
                    .font_weight(FontWeight::NORMAL)
                    .text_color(theme.text_muted)
                    .truncate()
                    .child(SharedString::from(slot_label)),
            )
            .child(
                div()
                    .min_w_0()
                    .w_full()
                    .text_size(px(11.5))
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(theme.text_muted)
                    .truncate()
                    .child(t(lang, "空插槽", "Empty Slot")),
            )
    }

    fn render_gpu_topology_card(
        snapshot: &SystemSnapshot,
        lang: AppLanguage,
        theme: &ThemePalette,
        density: UiDensity,
        in_row: bool,
    ) -> impl IntoElement {
        let mut card = if in_row {
            div().flex_1().min_w(px(0.0))
        } else {
            div().w_full().flex_shrink_0()
        }
        .p(px(density.card_pad()))
        .rounded(px(SHAPE_LG))
        .bg(theme.surface_container)
        .border_1()
        .border_color(if theme.is_dark {
            theme.border_subtle.opacity(0.62)
        } else {
            theme.border_subtle
        })
        .flex()
        .flex_col()
        .gap(px(10.0))
        .child(Self::render_card_header(
            IconName::Monitor,
            t(lang, "图形处理器 DRM 拓扑", "GPU DRM Topology"),
            Some((
                if lang.is_zh() {
                    format!("{} 块 GPU", snapshot.gpus.len())
                } else {
                    format!("{} GPU", snapshot.gpus.len())
                },
                theme.text_secondary,
                theme.stage_bg,
            )),
            theme.gpu_emerald,
            theme.gpu_emerald_fill,
            theme,
        ));

        if snapshot.gpus.is_empty() {
            card = card.child(Self::render_empty_state(
                IconName::Monitor,
                t(
                    lang,
                    "未检测到活跃 DRM / sysfs GPU 设备",
                    "No active DRM / sysfs GPU detected",
                ),
                theme,
            ));
        } else {
            let mut gpu_list = div().flex().flex_col().gap(px(8.0));
            for gpu in &snapshot.gpus {
                let vram_str = if gpu.vram_total_bytes > 0 {
                    format!(
                        "VRAM {} / {}",
                        format_bytes(gpu.vram_used_bytes),
                        format_bytes(gpu.vram_total_bytes)
                    )
                } else {
                    format!(
                        "{} {}",
                        t(lang, "共享显存", "Shared VRAM"),
                        format_bytes(gpu.vram_used_bytes)
                    )
                };

                let mut chips = div()
                    .flex()
                    .flex_row()
                    .flex_wrap()
                    .items_center()
                    .gap(px(5.0));

                if let Some(is_discrete) = gpu.is_discrete {
                    let (badge, fg, bg) = if is_discrete {
                        ("dGPU", theme.gpu_emerald, theme.gpu_emerald_fill)
                    } else {
                        ("iGPU", theme.cpu_blue, theme.cpu_blue_fill)
                    };
                    chips = chips.child(Self::render_mono_chip(badge, fg, bg));
                }

                chips = chips.child(Self::render_chip(
                    format!("{} · {}", gpu.vendor, gpu.driver),
                    theme.text_secondary,
                    theme.surface_high,
                ));

                if let Some(ref pcie_link) = gpu.pcie_link
                    && !pcie_link.trim().is_empty()
                {
                    chips = chips.child(Self::render_mono_chip(
                        pcie_link.trim().to_string(),
                        theme.gpu_emerald,
                        theme.gpu_emerald_fill,
                    ));
                }
                if let Some(temp) = gpu.temp_celsius {
                    chips = chips.child(Self::render_mono_chip(
                        format!("{temp:.0}°C"),
                        theme.text_secondary,
                        theme.surface_high,
                    ));
                }
                if let Some(watts) = gpu.power_watts {
                    chips = chips.child(Self::render_mono_chip(
                        format!("{watts:.1}W"),
                        theme.disk_amber,
                        theme.warn_container,
                    ));
                }
                if let Some(rpm) = gpu.fan_rpm {
                    chips = chips.child(Self::render_mono_chip(
                        format!("{rpm} RPM"),
                        theme.net_cyan,
                        theme.net_cyan_fill,
                    ));
                }

                let vram_ratio = if gpu.vram_total_bytes > 0 {
                    Some((gpu.vram_used_bytes as f32 / gpu.vram_total_bytes as f32).clamp(0.0, 1.0))
                } else {
                    None
                };

                gpu_list = gpu_list.child(
                    div()
                        .px(px(10.5))
                        .py(px(9.5))
                        .rounded(px(SHAPE_MD))
                        .bg(theme.stage_bg)
                        .border_1()
                        .border_color(theme.border_subtle)
                        .hover(|s| s.bg(theme.surface_high).border_color(theme.border_strong))
                        .flex()
                        .flex_col()
                        .gap(px(7.0))
                        .child(
                            div()
                                .flex()
                                .flex_row()
                                .items_center()
                                .justify_between()
                                .gap(px(8.0))
                                .child(
                                    div()
                                        .flex_1()
                                        .min_w_0()
                                        .text_size(px(13.0))
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .text_color(theme.text_primary)
                                        .truncate()
                                        .child(SharedString::from(gpu.name.clone())),
                                )
                                .child(
                                    div()
                                        .font_family(mono_font_family())
                                        .text_size(px(12.5))
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .text_color(theme.gpu_emerald)
                                        .text_right()
                                        .flex_shrink_0()
                                        .child(format_pct(gpu.busy_pct)),
                                ),
                        )
                        .child(chips)
                        .child(
                            div()
                                .min_w_0()
                                .w_full()
                                .font_family(mono_font_family())
                                .text_size(px(11.5))
                                .text_color(theme.text_muted)
                                .truncate()
                                .child(vram_str),
                        )
                        .children(vram_ratio.map(|ratio| {
                            full_width_bar(
                                ratio,
                                theme.gpu_emerald,
                                theme.surface_highest,
                                density.bar_height(),
                            )
                        })),
                );
            }
            card = card.child(gpu_list);
        }

        if !theme.is_dark {
            card = card.shadow_xs();
        }

        card
    }

    fn render_devices_panel(
        snapshot: &SystemSnapshot,
        lang: AppLanguage,
        theme: &ThemePalette,
        density: UiDensity,
        two_col: bool,
    ) -> impl IntoElement {
        let phys_nics: Vec<_> = snapshot.networks.iter().filter(|n| !n.is_virtual).collect();
        let virtual_count = snapshot.networks.iter().filter(|n| n.is_virtual).count();

        let mut list = div().pb(px(4.0)).flex().flex_col().gap(px(7.0));

        // Storage block devices
        list = list.child(
            div()
                .px(px(2.0))
                .flex()
                .flex_row()
                .items_center()
                .gap(px(6.0))
                .text_size(px(11.5))
                .font_weight(FontWeight::MEDIUM)
                .text_color(theme.text_muted)
                .child(
                    div()
                        .flex()
                        .items_center()
                        .justify_center()
                        .text_size(px(12.0))
                        .text_color(theme.disk_amber)
                        .child(IconName::HardDrive),
                )
                .child(t(lang, "块设备 (Storage)", "Block Devices")),
        );

        if snapshot.disks.is_empty() {
            list = list.child(Self::render_empty_state(
                IconName::HardDrive,
                t(
                    lang,
                    "未检测到活跃物理块设备",
                    "No active physical block devices detected",
                ),
                theme,
            ));
        } else {
            for disk in &snapshot.disks {
                let title = if disk.model.trim().is_empty() {
                    disk.name.clone()
                } else {
                    format!("{} · {}", disk.name, disk.model.trim())
                };

                let mut chips = div()
                    .flex()
                    .flex_row()
                    .flex_wrap()
                    .items_center()
                    .gap(px(5.0));

                if !disk.kind.is_empty() {
                    chips = chips.child(Self::render_chip(
                        disk.kind.clone(),
                        theme.disk_amber,
                        theme.disk_amber_fill,
                    ));
                }
                if let Some(ref iface) = disk.interface
                    && !iface.trim().is_empty()
                {
                    chips = chips.child(Self::render_mono_chip(
                        iface.trim().to_string(),
                        theme.text_secondary,
                        theme.surface_high,
                    ));
                }
                if disk.total_bytes > 0 {
                    chips = chips.child(Self::render_mono_chip(
                        format_bytes(disk.total_bytes),
                        theme.text_secondary,
                        theme.surface_high,
                    ));
                }
                if let Some(ref fw) = disk.firmware_rev
                    && !fw.trim().is_empty()
                {
                    chips = chips.child(Self::render_mono_chip(
                        format!("FW {}", fw.trim()),
                        theme.text_muted,
                        theme.surface_high,
                    ));
                }
                if disk.trim_supported == Some(true) {
                    chips = chips.child(Self::render_mono_chip(
                        "TRIM",
                        theme.gpu_emerald,
                        theme.gpu_emerald_fill,
                    ));
                }
                if let Some(temp) = disk.temp_celsius {
                    chips = chips.child(Self::render_mono_chip(
                        format!("{temp:.0}°C"),
                        theme.disk_amber,
                        theme.warn_container,
                    ));
                }
                if let Some(smart) = disk.smart_health_pct {
                    let (fg, bg) = if smart < 85 {
                        (theme.status_warning, theme.warn_container)
                    } else {
                        (theme.status_healthy, theme.status_healthy_bg)
                    };
                    chips = chips.child(Self::render_mono_chip(format!("SMART {smart}%"), fg, bg));
                }

                let mut spec_parts: Vec<String> = Vec::new();
                if let Some(ref serial) = disk.serial
                    && !serial.trim().is_empty()
                {
                    spec_parts.push(format!("S/N {}", serial.trim()));
                }
                if let (Some(lbs), Some(pbs)) = (disk.logical_block_size, disk.physical_block_size)
                {
                    if lbs == pbs {
                        spec_parts.push(format!("{} {}B", t(lang, "扇区", "Sector"), lbs));
                    } else {
                        spec_parts.push(format!("{} {}B/{}B", t(lang, "扇区", "Sector"), lbs, pbs));
                    }
                }
                if let Some(ref sched) = disk.io_scheduler
                    && !sched.trim().is_empty()
                {
                    spec_parts.push(format!("{} {}", t(lang, "调度", "Sched"), sched.trim()));
                }
                if let Some(qd) = disk.queue_depth {
                    spec_parts.push(format!("QD {qd}"));
                }

                let mut disk_card = div()
                    .p(px(10.0))
                    .rounded(px(SHAPE_MD))
                    .bg(theme.stage_bg)
                    .border_1()
                    .border_color(theme.border_subtle)
                    .hover(|s| s.bg(theme.surface_high).border_color(theme.border_strong))
                    .flex()
                    .flex_col()
                    .gap(px(5.0))
                    .child(
                        div()
                            .flex()
                            .flex_row()
                            .items_center()
                            .justify_between()
                            .gap(px(8.0))
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .text_size(px(13.0))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(theme.text_primary)
                                    .truncate()
                                    .child(SharedString::from(title)),
                            )
                            .child(
                                div()
                                    .font_family(mono_font_family())
                                    .text_size(px(11.5))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(theme.disk_amber)
                                    .flex_shrink_0()
                                    .child(format!(
                                        "R {} · W {}",
                                        format_bps(disk.read_bps),
                                        format_bps(disk.write_bps)
                                    )),
                            ),
                    )
                    .child(chips);

                if !spec_parts.is_empty() {
                    disk_card = disk_card.child(
                        div()
                            .min_w_0()
                            .w_full()
                            .font_family(mono_font_family())
                            .text_size(px(11.5))
                            .font_weight(FontWeight::NORMAL)
                            .text_color(theme.text_muted)
                            .truncate()
                            .child(SharedString::from(spec_parts.join(" · "))),
                    );
                }

                if !disk.mount_points.is_empty() {
                    let mounts_text: Vec<String> = disk
                        .mount_points
                        .iter()
                        .take(3)
                        .map(|m| {
                            let pct = if m.total_bytes > 0 {
                                ((m.used_bytes as f64 / m.total_bytes as f64) * 100.0).round()
                                    as u32
                            } else {
                                0
                            };
                            format!(
                                "{} ({}) {}/{} ({pct}%)",
                                m.mount_point,
                                m.filesystem,
                                format_bytes(m.used_bytes),
                                format_bytes(m.total_bytes)
                            )
                        })
                        .collect();
                    disk_card = disk_card.child(
                        div()
                            .min_w_0()
                            .w_full()
                            .mt(px(2.0))
                            .pt(px(6.0))
                            .border_t_1()
                            .border_color(theme.border_subtle)
                            .font_family(mono_font_family())
                            .text_size(px(11.5))
                            .font_weight(FontWeight::NORMAL)
                            .text_color(theme.text_secondary)
                            .truncate()
                            .child(SharedString::from(mounts_text.join("  |  "))),
                    );
                }

                list = list.child(disk_card);
            }
        }

        // Physical NICs
        let display_nics: Vec<_> = if phys_nics.is_empty() {
            snapshot.networks.iter().take(4).collect()
        } else {
            phys_nics
        };

        if !display_nics.is_empty() {
            list = list.child(
                div()
                    .mt(px(4.0))
                    .pt(px(8.0))
                    .px(px(2.0))
                    .border_t_1()
                    .border_color(theme.border_subtle)
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap(px(6.0))
                    .text_size(px(11.5))
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(theme.text_muted)
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .justify_center()
                            .text_size(px(12.0))
                            .text_color(theme.net_cyan)
                            .child(IconName::Network),
                    )
                    .child(t(lang, "网络适配器 (Network)", "Network Adapters")),
            );
        }

        for nic in display_nics {
            let primary_name = nic
                .model
                .as_deref()
                .filter(|m| !m.trim().is_empty())
                .map(|m| format!("{} · {}", nic.interface, m.trim()))
                .unwrap_or_else(|| nic.interface.clone());

            let (state_label, state_fg, state_bg) = if nic.is_up {
                ("UP", theme.status_healthy, theme.status_healthy_bg)
            } else {
                ("DOWN", theme.text_muted, theme.surface_high)
            };

            let mut chips = div()
                .flex()
                .flex_row()
                .flex_wrap()
                .items_center()
                .gap(px(5.0))
                .child(Self::render_mono_chip(state_label, state_fg, state_bg));

            if let Some(mbps) = nic.link_speed_mbps
                && mbps > 0
            {
                chips = chips.child(Self::render_mono_chip(
                    Self::format_link_speed(mbps),
                    theme.net_cyan,
                    theme.net_cyan_fill,
                ));
            }
            if let Some(ref drv) = nic.driver
                && !drv.trim().is_empty()
            {
                chips = chips.child(Self::render_mono_chip(
                    drv.trim().to_string(),
                    theme.text_secondary,
                    theme.surface_high,
                ));
            }
            if let Some(ref ipv4) = nic.ipv4
                && !ipv4.trim().is_empty()
            {
                chips = chips.child(Self::render_mono_chip(
                    ipv4.trim().to_string(),
                    theme.net_cyan,
                    theme.net_cyan_fill,
                ));
            }
            if let Some(ref mac) = nic.mac_address
                && !mac.trim().is_empty()
            {
                chips = chips.child(Self::render_mono_chip(
                    mac.trim().to_string(),
                    theme.text_muted,
                    theme.surface_high,
                ));
            }

            list = list.child(
                div()
                    .p(px(10.0))
                    .rounded(px(SHAPE_MD))
                    .bg(theme.stage_bg)
                    .border_1()
                    .border_color(theme.border_subtle)
                    .hover(|s| s.bg(theme.surface_high).border_color(theme.border_strong))
                    .flex()
                    .flex_col()
                    .gap(px(5.0))
                    .child(
                        div()
                            .flex()
                            .flex_row()
                            .items_center()
                            .justify_between()
                            .gap(px(8.0))
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .text_size(px(13.0))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(theme.text_primary)
                                    .truncate()
                                    .child(SharedString::from(primary_name)),
                            )
                            .child(
                                div()
                                    .font_family(mono_font_family())
                                    .text_size(px(11.5))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(theme.net_cyan)
                                    .flex_shrink_0()
                                    .child(format!(
                                        "RX {} · TX {}",
                                        format_bps(nic.rx_bps),
                                        format_bps(nic.tx_bps)
                                    )),
                            ),
                    )
                    .child(chips),
            );
        }

        if virtual_count > 0 {
            list = list.child(
                div()
                    .px(px(4.0))
                    .text_size(px(11.5))
                    .text_color(theme.text_muted)
                    .child(if lang.is_zh() {
                        format!("另有 {virtual_count} 个虚拟网桥 / 隧道接口")
                    } else {
                        format!("{virtual_count} additional virtual bridge / tunnel interface(s)")
                    }),
            );
        }

        let mut panel = if two_col {
            div().flex_1().min_w(px(0.0))
        } else {
            div().w_full().flex_shrink_0()
        }
        .p(px(density.card_pad()))
        .rounded(px(SHAPE_LG))
        .bg(theme.surface_container)
        .border_1()
        .border_color(if theme.is_dark {
            theme.border_subtle.opacity(0.62)
        } else {
            theme.border_subtle
        })
        .flex()
        .flex_col()
        .gap(px(10.0))
        .child(Self::render_card_header(
            IconName::HardDrive,
            t(
                lang,
                "存储块设备与物理网卡拓扑",
                "Storage & Network Topology",
            ),
            Some((
                if lang.is_zh() {
                    format!(
                        "{} 磁盘 · {} 网卡",
                        snapshot.disks.len(),
                        snapshot.networks.iter().filter(|n| !n.is_virtual).count()
                    )
                } else {
                    format!(
                        "{} Disks · {} NICs",
                        snapshot.disks.len(),
                        snapshot.networks.iter().filter(|n| !n.is_virtual).count()
                    )
                },
                theme.text_secondary,
                theme.stage_bg,
            )),
            theme.disk_amber,
            theme.disk_amber_fill,
            theme,
        ))
        .child(list);

        if !theme.is_dark {
            panel = panel.shadow_xs();
        }
        panel
    }

    fn render_hwmon_matrix_panel(
        snapshot: &SystemSnapshot,
        lang: AppLanguage,
        theme: &ThemePalette,
        density: UiDensity,
        two_col: bool,
    ) -> impl IntoElement {
        let mut list = div().pb(px(4.0)).flex().flex_col().gap(px(3.5));

        if let Some(ref bat) = snapshot.battery {
            let state_str = if bat.charging {
                t(lang, "充电中", "Charging")
            } else if bat.on_ac_power {
                t(lang, "交流供电", "AC Power")
            } else {
                t(lang, "电池供电", "Discharging")
            };
            let power_str = bat
                .power_watts
                .map(|w| format!(" · {w:.1} W"))
                .unwrap_or_default();
            list = list.child(
                div()
                    .px(px(10.0))
                    .py(px(8.0))
                    .rounded(px(SHAPE_SM))
                    .bg(theme.stage_bg)
                    .border_1()
                    .border_color(theme.border_subtle)
                    .hover(|s| s.bg(theme.surface_high).border_color(theme.border_strong))
                    .flex()
                    .flex_row()
                    .items_center()
                    .justify_between()
                    .gap(px(8.0))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .flex()
                            .flex_row()
                            .items_center()
                            .gap(px(6.0))
                            .child(Self::render_chip(
                                t(lang, "电源", "Power"),
                                theme.status_healthy,
                                theme.status_healthy_bg,
                            ))
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .text_size(px(12.5))
                                    .font_weight(FontWeight::NORMAL)
                                    .text_color(theme.text_primary)
                                    .truncate()
                                    .child(format!(
                                        "{} ({state_str})",
                                        t(lang, "电池状态", "Battery")
                                    )),
                            ),
                    )
                    .child(
                        div()
                            .font_family(mono_font_family())
                            .text_size(px(12.5))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(theme.status_healthy)
                            .flex_shrink_0()
                            .child(format!("{:.0}%{power_str}", bat.capacity_pct)),
                    ),
            );
        }

        if snapshot.sensors.is_empty() {
            list = list.child(Self::render_empty_state(
                IconName::Thermometer,
                t(
                    lang,
                    "未检测到活跃 hwmon 温度、风扇或功耗传感器通道",
                    "No active hwmon temperature, fan, or power sensors detected",
                ),
                theme,
            ));
        } else {
            for sensor in &snapshot.sensors {
                let (kind_tag, tag_fg, tag_bg, value_fmt, val_color) = match sensor.kind {
                    SensorKind::Temperature => {
                        let col = if sensor.value >= 85.0 {
                            theme.status_critical
                        } else if sensor.value >= 70.0 {
                            theme.disk_amber
                        } else {
                            theme.gpu_emerald
                        };
                        (
                            "TEMP",
                            theme.disk_amber,
                            theme.disk_amber_fill,
                            format!("{:.1} {}", sensor.value, sensor.unit),
                            col,
                        )
                    }
                    SensorKind::FanRpm => (
                        "FAN",
                        theme.net_cyan,
                        theme.net_cyan_fill,
                        format!("{:.0} {}", sensor.value, sensor.unit),
                        theme.net_cyan,
                    ),
                    SensorKind::PowerWatts => (
                        "PWR",
                        theme.mem_violet,
                        theme.mem_violet_fill,
                        format!("{:.1} {}", sensor.value, sensor.unit),
                        theme.mem_violet,
                    ),
                    SensorKind::Voltage => (
                        "VOLT",
                        theme.text_muted,
                        theme.surface_high,
                        format!("{:.2} {}", sensor.value, sensor.unit),
                        theme.text_secondary,
                    ),
                };

                let thermal_gauge = match sensor.kind {
                    SensorKind::Temperature => {
                        Some(Self::render_thermal_scale_gauge(sensor.value, theme))
                    }
                    _ => None,
                };

                let channel_label = format!("{} · {}", sensor.chip, sensor.label);
                let sensor_hover_bg = theme.surface_high;
                let sensor_hover_border = theme.border_subtle;

                list = list.child(
                    div()
                        .px(px(9.5))
                        .py(px(5.0))
                        .rounded(px(SHAPE_SM))
                        .bg(theme.stage_bg)
                        .border_1()
                        .border_color(theme.transparent)
                        .hover(move |s| s.bg(sensor_hover_bg).border_color(sensor_hover_border))
                        .flex()
                        .flex_row()
                        .items_center()
                        .justify_between()
                        .gap(px(8.0))
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .flex()
                                .flex_row()
                                .items_center()
                                .gap(px(7.5))
                                .child(
                                    div()
                                        .w(px(42.0))
                                        .h(px(18.0))
                                        .rounded(px(SHAPE_XS))
                                        .bg(tag_bg)
                                        .border_1()
                                        .border_color(tag_fg.opacity(0.18))
                                        .flex()
                                        .items_center()
                                        .justify_center()
                                        .font_family(mono_font_family())
                                        .text_size(px(10.0))
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .text_color(tag_fg)
                                        .flex_shrink_0()
                                        .child(kind_tag),
                                )
                                .child(
                                    div()
                                        .flex_1()
                                        .min_w_0()
                                        .text_size(px(12.0))
                                        .font_weight(FontWeight::NORMAL)
                                        .text_color(theme.text_secondary)
                                        .truncate()
                                        .child(SharedString::from(channel_label)),
                                ),
                        )
                        .children(thermal_gauge)
                        .child(
                            div()
                                .min_w(px(78.0))
                                .flex()
                                .flex_row()
                                .items_center()
                                .justify_end()
                                .flex_shrink_0()
                                .child(
                                    div()
                                        .font_family(mono_font_family())
                                        .text_size(px(12.0))
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .text_color(val_color)
                                        .text_right()
                                        .whitespace_nowrap()
                                        .child(SharedString::from(value_fmt)),
                                ),
                        ),
                );
            }
        }

        let mut panel = if two_col {
            div().flex_1().min_w(px(0.0))
        } else {
            div().w_full().flex_shrink_0()
        }
        .p(px(density.card_pad()))
        .rounded(px(SHAPE_LG))
        .bg(theme.surface_container)
        .border_1()
        .border_color(if theme.is_dark {
            theme.border_subtle.opacity(0.62)
        } else {
            theme.border_subtle
        })
        .flex()
        .flex_col()
        .gap(px(10.0))
        .child(Self::render_card_header(
            IconName::Thermometer,
            t(
                lang,
                "全量 hwmon 硬件温控、功耗与风扇矩阵",
                "Full hwmon Thermal, Power & Fan Matrix",
            ),
            Some((
                if lang.is_zh() {
                    format!("{} 通道在线", snapshot.sensors.len())
                } else {
                    format!("{} Channels", snapshot.sensors.len())
                },
                theme.status_healthy,
                theme.status_healthy_bg,
            )),
            theme.status_healthy,
            theme.status_healthy_bg,
            theme,
        ))
        .child(list);

        if !theme.is_dark {
            panel = panel.shadow_xs();
        }
        panel
    }

    fn render_thermal_scale_gauge(temp_c: f32, theme: &ThemePalette) -> impl IntoElement {
        let pos_t = ((temp_c - 20.0) / 80.0).clamp(0.0, 1.0);
        let cool = theme.net_cyan;
        let healthy = theme.gpu_emerald;
        let warm = theme.disk_amber;
        let critical = theme.status_critical;
        let is_dark = theme.is_dark;

        canvas(
            move |bounds, _window, _cx| bounds,
            move |bounds, _prepaint, window, _cx| {
                let left: f32 = bounds.origin.x.into();
                let top: f32 = bounds.origin.y.into();
                let width: f32 = bounds.size.width.into();
                let height: f32 = bounds.size.height.into();
                if width <= 8.0 || height <= 2.0 {
                    return;
                }

                let sample_color = |u: f32| -> Hsla {
                    if u <= 0.125 {
                        cool
                    } else if u <= 0.50 {
                        lerp_hsla(cool, healthy, (u - 0.125) / 0.375)
                    } else if u <= 0.75 {
                        lerp_hsla(healthy, warm, (u - 0.50) / 0.25)
                    } else if u <= 0.9375 {
                        lerp_hsla(warm, critical, (u - 0.75) / 0.1875)
                    } else {
                        critical
                    }
                };

                let cy = top + height * 0.5;
                let bar_h = 4.0_f32.min(height);
                let bar_y = cy - bar_h * 0.5;
                let cap_r = bar_h * 0.5;
                let track_alpha = if is_dark { 0.85 } else { 0.88 };

                paint_filled_circle(
                    window,
                    left + cap_r,
                    cy,
                    cap_r,
                    12,
                    cool.opacity(track_alpha),
                );
                paint_filled_circle(
                    window,
                    left + width - cap_r,
                    cy,
                    cap_r,
                    12,
                    critical.opacity(track_alpha),
                );

                let inner_left = left + cap_r;
                let inner_w = (width - cap_r * 2.0).max(1.0);
                let steps: usize = 28;
                let step_w = inner_w / steps as f32;
                for i in 0..steps {
                    let u = (i as f32 + 0.5) / steps as f32;
                    let x0 = inner_left + i as f32 * step_w;
                    let slice_w = if i + 1 == steps {
                        (inner_left + inner_w - x0).max(0.5)
                    } else {
                        step_w + 0.5
                    };
                    window.paint_quad(fill(
                        Bounds::new(
                            Point::new(px(x0), px(bar_y)),
                            Size::new(px(slice_w), px(bar_h)),
                        ),
                        sample_color(u).opacity(track_alpha),
                    ));
                }

                let dot_x = left + 3.5 + pos_t * (width - 7.0).max(0.0);
                let halo_alpha = if is_dark { 0.38 } else { 0.18 };
                paint_filled_circle(window, dot_x, cy, 4.0, 16, hsla(0.0, 0.0, 0.0, halo_alpha));
                paint_filled_circle(window, dot_x, cy, 3.3, 16, hsla(0.0, 0.0, 1.0, 0.98));
                paint_filled_circle(window, dot_x, cy, 2.0, 16, sample_color(pos_t));
            },
        )
        .w(px(76.0))
        .h(px(10.0))
        .flex_shrink_0()
    }
}

impl Render for SystemInfoView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let viewport = window.viewport_size();
        let vw: f32 = viewport.width.into();
        let density = UiDensity::from_viewport(vw);
        let card_pad = density.card_pad();
        let section_gap = density.section_gap();
        let hero_title_size = match density {
            UiDensity::Compact => 18.5,
            UiDensity::Standard => 20.0,
            UiDensity::Spacious => 21.5,
        };

        let (theme, lang, snapshot, static_info, build_info, install_kind) = {
            let state = self.telemetry.read(cx);
            (
                ThemePalette::from_dark(state.dark_mode),
                state.resolved_language,
                state.latest.clone(),
                state.hub.static_info().clone(),
                state.hub.build_info(),
                state.hub.install_kind().clone(),
            )
        };

        let version_badge = format!(
            "{} · {}",
            build_info.display_badge(),
            Self::install_kind_label(&install_kind)
        );
        let summary_text = Self::build_hardware_summary(&static_info, &snapshot, &version_badge);
        let copied = self.copied_feedback;

        // Build OS / Kernel / Arch / Motherboard / BIOS platform subtitle row with mono Kernel/BIOS styling
        let mut platform_subtitle = div()
            .min_w_0()
            .w_full()
            .flex()
            .flex_row()
            .flex_wrap()
            .items_center()
            .gap(px(7.0))
            .font_weight(FontWeight::NORMAL)
            .child(
                div()
                    .min_w_0()
                    .text_size(px(12.5))
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(theme.text_primary)
                    .truncate()
                    .child(SharedString::from(format!(
                        "{} ({})",
                        static_info.os_name,
                        std::env::consts::ARCH
                    ))),
            )
            .child(
                div()
                    .text_size(px(12.0))
                    .text_color(theme.text_muted.opacity(0.65))
                    .child("·"),
            )
            .child(
                div()
                    .min_w_0()
                    .font_family(mono_font_family())
                    .text_size(px(12.0))
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(theme.text_secondary)
                    .truncate()
                    .child(SharedString::from(format!(
                        "Kernel {}",
                        static_info.kernel_version
                    ))),
            );

        if let Some(ref board) = static_info.motherboard
            && !board.trim().is_empty()
        {
            platform_subtitle = platform_subtitle
                .child(
                    div()
                        .text_size(px(12.0))
                        .text_color(theme.text_muted.opacity(0.65))
                        .child("·"),
                )
                .child(
                    div()
                        .min_w_0()
                        .max_w(px(320.0))
                        .text_size(px(12.5))
                        .text_color(theme.text_secondary)
                        .truncate()
                        .child(SharedString::from(board.trim().to_string())),
                );

            let bios_text = match (
                static_info.bios_version.as_deref(),
                static_info.bios_date.as_deref(),
            ) {
                (Some(v), Some(d)) => Some(format!("BIOS {v} · {d}")),
                (Some(v), None) => Some(format!("BIOS {v}")),
                _ => None,
            };
            if let Some(bios) = bios_text {
                platform_subtitle = platform_subtitle.child(
                    div()
                        .min_w_0()
                        .font_family(mono_font_family())
                        .text_size(px(11.5))
                        .text_color(theme.text_muted)
                        .truncate()
                        .child(SharedString::from(format!("({bios})"))),
                );
            }
        }

        let mut copy_btn = div()
            .id("sysinfo-copy-summary-btn")
            .px(px(14.0))
            .py(px(8.0))
            .rounded(px(SHAPE_SM))
            .cursor_pointer()
            .flex_shrink_0()
            .whitespace_nowrap()
            .flex()
            .flex_row()
            .items_center()
            .gap(px(6.0))
            .border_1()
            .border_color(if copied {
                theme.status_healthy.opacity(0.45)
            } else {
                theme.border_subtle
            })
            .bg(if copied {
                theme.status_healthy_bg
            } else {
                theme.surface_container
            })
            .hover(|s| {
                if copied {
                    s
                } else {
                    s.bg(theme.surface_high).border_color(theme.border_strong)
                }
            })
            .text_size(px(12.5))
            .font_weight(FontWeight::SEMIBOLD)
            .text_color(if copied {
                theme.status_healthy
            } else {
                theme.text_primary
            })
            .on_click(cx.listener(move |this, _, _, cx| {
                cx.write_to_clipboard(ClipboardItem::new_string(summary_text.clone()));
                this.copied_feedback = true;
                this.copy_reset_task = Some(cx.spawn(async move |weak, cx| {
                    cx.background_executor().timer(Duration::from_secs(2)).await;
                    let _ = weak.update(cx, |view, cx| {
                        view.copied_feedback = false;
                        cx.notify();
                    });
                }));
                cx.notify();
            }))
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_center()
                    .text_size(px(13.5))
                    .child(if copied {
                        IconName::Check
                    } else {
                        IconName::Copy
                    }),
            )
            .child(if copied {
                t(lang, "已复制到剪贴板", "Copied to Clipboard")
            } else {
                t(lang, "复制整机配置摘要", "Copy System Summary")
            });

        if !theme.is_dark {
            copy_btn = copy_btn.shadow_xs();
        }

        let mut title_row = div()
            .min_w_0()
            .flex()
            .flex_row()
            .flex_wrap()
            .items_center()
            .gap(px(9.0))
            .child(
                div()
                    .min_w_0()
                    .text_size(px(hero_title_size))
                    .font_weight(FontWeight::BOLD)
                    .text_color(theme.text_primary)
                    .truncate()
                    .child(SharedString::from(static_info.hostname.clone())),
            );

        if !static_info.display_session.trim().is_empty() {
            title_row = title_row.child(Self::render_chip(
                static_info.display_session.clone(),
                theme.cpu_blue,
                theme.cpu_blue_fill,
            ));
        }

        title_row = title_row
            .child(Self::render_mono_chip(
                format!(
                    "{} {}",
                    t(lang, "已运行", "Uptime"),
                    format_uptime(snapshot.uptime_secs)
                ),
                theme.status_healthy,
                theme.status_healthy_bg,
            ))
            .child(Self::render_mono_chip(
                version_badge,
                theme.text_secondary,
                theme.surface_high,
            ));

        let hero_left = div()
            .min_w_0()
            .flex()
            .flex_row()
            .items_center()
            .gap(px(16.0))
            .child(div().flex_shrink_0().child(brand_logo(42.0)))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .gap(px(7.0))
                    .child(title_row)
                    .child(platform_subtitle),
            );

        let accent_bar = div()
            .absolute()
            .left(px(6.0))
            .top(px(13.0))
            .bottom(px(13.0))
            .w(px(3.5))
            .rounded_full()
            .bg(theme.accent);

        let specular_rim = div()
            .absolute()
            .top_0()
            .left(px(12.0))
            .right(px(12.0))
            .h(px(1.0))
            .bg(theme.glass_specular_rim);

        let mut host_banner = div()
            .relative()
            .flex_shrink_0()
            .px(px(card_pad + 2.0))
            .py(px(card_pad))
            .pl(px(card_pad + 8.0))
            .rounded(px(SHAPE_LG))
            .bg(theme.surface_container)
            .border_1()
            .border_color(if theme.is_dark {
                theme.border_subtle.opacity(0.65)
            } else {
                theme.border_subtle
            })
            .overflow_hidden()
            .flex()
            .gap(px(section_gap))
            .child(specular_rim)
            .child(accent_bar);

        if !theme.is_dark {
            host_banner = host_banner.shadow_xs();
        }

        let host_banner = if vw >= 880.0 {
            host_banner
                .flex_row()
                .items_center()
                .justify_between()
                .child(hero_left.flex_1())
                .child(copy_btn)
        } else {
            host_banner
                .flex_col()
                .items_start()
                .child(hero_left.w_full())
                .child(copy_btn)
        };

        // 3-Column Core Hardware Topology Row (1120+: 3 cols, 820..1120: 2+1 cols, <820: 1 col)
        let top_three_col = vw >= 1120.0;
        let top_two_col = vw >= 820.0 && !top_three_col;
        let cpu_card = Self::render_cpu_topology_card(
            &static_info,
            &snapshot,
            lang,
            &theme,
            density,
            top_three_col || top_two_col,
        );
        let mem_card = Self::render_memory_topology_card(
            &static_info,
            &snapshot,
            lang,
            &theme,
            density,
            top_three_col || top_two_col,
        );
        let gpu_card =
            Self::render_gpu_topology_card(&snapshot, lang, &theme, density, top_three_col);

        let topology_row = if top_three_col {
            div()
                .w_full()
                .flex_shrink_0()
                .flex()
                .flex_row()
                .gap(px(section_gap))
                .child(cpu_card)
                .child(mem_card)
                .child(gpu_card)
        } else if top_two_col {
            div()
                .w_full()
                .flex_shrink_0()
                .flex()
                .flex_col()
                .gap(px(section_gap))
                .child(
                    div()
                        .w_full()
                        .flex_shrink_0()
                        .flex()
                        .flex_row()
                        .gap(px(section_gap))
                        .child(cpu_card)
                        .child(mem_card),
                )
                .child(gpu_card)
        } else {
            div()
                .w_full()
                .flex_shrink_0()
                .flex()
                .flex_col()
                .gap(px(section_gap))
                .child(cpu_card)
                .child(mem_card)
                .child(gpu_card)
        };

        // Bottom 2-Column Live Device & Full hwmon Sensor Matrix
        let bottom_two_col = vw >= 1040.0;
        let devices_panel =
            Self::render_devices_panel(&snapshot, lang, &theme, density, bottom_two_col);
        let hwmon_panel =
            Self::render_hwmon_matrix_panel(&snapshot, lang, &theme, density, bottom_two_col);

        let bottom_section = if bottom_two_col {
            div()
                .w_full()
                .flex_shrink_0()
                .flex()
                .flex_row()
                .items_start()
                .gap(px(section_gap))
                .child(devices_panel)
                .child(hwmon_panel)
        } else {
            div()
                .w_full()
                .flex_shrink_0()
                .flex()
                .flex_col()
                .gap(px(section_gap))
                .child(devices_panel)
                .child(hwmon_panel)
        };

        div()
            .id("sysinfo-scroll")
            .size_full()
            .min_h_0()
            .overflow_y_scroll()
            .child(
                div()
                    .w_full()
                    .p(px(card_pad))
                    .pb(px(card_pad + 16.0))
                    .flex()
                    .flex_col()
                    .gap(px(section_gap))
                    .child(host_banner)
                    .child(topology_row)
                    .child(bottom_section),
            )
            .into_any_element()
    }
}
