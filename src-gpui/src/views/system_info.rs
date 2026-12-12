use std::time::Duration;

use coolview_app::InstallKind;
use coolview_core::model::{HostStaticInfo, SensorKind, SystemSnapshot};
use coolview_view_logic::{format_bps, format_bytes, format_freq_mhz, format_pct, format_uptime};
use gpui_kit::{
    ClipboardItem, Context, FontWeight, Hsla, InteractiveElement, IntoElement, ParentElement,
    Render, SharedString, StatefulInteractiveElement, Styled, Task, Window, div, px,
};

use crate::state::TelemetryEntity;
use crate::theme::{SHAPE_LG, SHAPE_MD, SHAPE_SM, ThemePalette};
use crate::widgets::brand_logo::brand_logo;
use crate::widgets::micro_bar::full_width_bar;

/// System Overview ("系统概览") — Full-canvas MD3 Bento Hardware & Platform Dossier.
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
            .px(px(8.0))
            .py(px(3.0))
            .rounded(px(SHAPE_SM))
            .bg(bg)
            .text_size(px(10.5))
            .font_weight(FontWeight::MEDIUM)
            .text_color(fg)
            .flex_shrink_0()
            .child(label.into())
    }

    fn render_kv_row(
        label: &'static str,
        value: String,
        value_color: Hsla,
        theme: &ThemePalette,
    ) -> impl IntoElement {
        div()
            .flex()
            .flex_row()
            .items_center()
            .justify_between()
            .gap(px(8.0))
            .text_size(px(11.5))
            .child(
                div()
                    .text_color(theme.text_muted)
                    .flex_shrink_0()
                    .child(label),
            )
            .child(
                div()
                    .min_w_0()
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(value_color)
                    .truncate()
                    .child(SharedString::from(value)),
            )
    }

    fn render_card_header(
        title: &'static str,
        badge_text: Option<String>,
        accent_color: Hsla,
        theme: &ThemePalette,
    ) -> impl IntoElement {
        let mut row = div()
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
                    .gap(px(7.0))
                    .child(div().w(px(8.0)).h(px(8.0)).rounded_full().bg(accent_color))
                    .child(
                        div()
                            .text_size(px(13.0))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(theme.text_primary)
                            .child(title),
                    ),
            );

        if let Some(badge) = badge_text {
            row = row.child(Self::render_chip(
                badge,
                theme.text_secondary,
                theme.surface_high,
            ));
        }

        row
    }

    fn render_cpu_card(
        static_info: &HostStaticInfo,
        snapshot: &SystemSnapshot,
        theme: &ThemePalette,
    ) -> impl IntoElement {
        let l3_text = static_info
            .cpu_l3_cache_bytes
            .filter(|&b| b > 0)
            .map(format_bytes)
            .unwrap_or_else(|| "—".to_string());
        let temp_text = snapshot
            .cpu
            .temp_celsius
            .map(|t| format!("{t:.0}°C"))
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

        div()
            .flex_1()
            .min_w(px(0.0))
            .p(px(16.0))
            .rounded(px(SHAPE_LG))
            .bg(theme.surface_container)
            .flex()
            .flex_col()
            .gap(px(10.0))
            .child(Self::render_card_header(
                "处理器 (CPU)",
                Some(format!(
                    "{}C / {}T",
                    static_info.physical_cores, static_info.logical_cores
                )),
                theme.cpu_blue,
                theme,
            ))
            .child(
                div()
                    .p(px(10.0))
                    .rounded(px(SHAPE_MD))
                    .bg(theme.surface_high)
                    .flex()
                    .flex_col()
                    .gap(px(6.0))
                    .child(
                        div()
                            .text_size(px(12.5))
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
                            .text_size(px(11.0))
                            .child(div().text_color(theme.text_muted).child("实时总占用"))
                            .child(
                                div()
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(theme.cpu_blue)
                                    .child(format_pct(snapshot.cpu.total_pct)),
                            ),
                    )
                    .child(full_width_bar(
                        snapshot.cpu.total_pct / 100.0,
                        theme.cpu_blue,
                        theme.surface_highest,
                        5.0,
                    )),
            )
            .child(Self::render_kv_row(
                "三级缓存 (L3)",
                l3_text,
                theme.text_primary,
                theme,
            ))
            .child(Self::render_kv_row(
                "当前平均频率",
                format_freq_mhz(snapshot.cpu.avg_freq_mhz),
                theme.text_primary,
                theme,
            ))
            .child(Self::render_kv_row(
                "封装温度 / 功耗",
                format!("{temp_text} · {power_text}"),
                theme.disk_amber,
                theme,
            ))
            .child(Self::render_kv_row(
                "系统负载 (1/5/15m)",
                load_text,
                theme.text_secondary,
                theme,
            ))
    }

    fn render_memory_card(
        static_info: &HostStaticInfo,
        snapshot: &SystemSnapshot,
        theme: &ThemePalette,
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
            .unwrap_or_else(|| "未知规格".to_string());
        let swap_text = if mem.swap_total_bytes > 0 {
            format!(
                "{} / {}",
                format_bytes(mem.swap_used_bytes),
                format_bytes(mem.swap_total_bytes)
            )
        } else {
            "未配置".to_string()
        };
        let zram_text = mem
            .zram
            .as_ref()
            .filter(|z| z.orig_data_bytes > 0 || z.mem_used_total_bytes > 0)
            .map(|z| {
                let saved = z.orig_data_bytes.saturating_sub(z.mem_used_total_bytes);
                format!(
                    "{:.2}x (净省 {})",
                    z.compression_ratio(),
                    format_bytes(saved)
                )
            })
            .unwrap_or_else(|| "未启用".to_string());

        div()
            .flex_1()
            .min_w(px(0.0))
            .p(px(16.0))
            .rounded(px(SHAPE_LG))
            .bg(theme.surface_container)
            .flex()
            .flex_col()
            .gap(px(10.0))
            .child(Self::render_card_header(
                "内存与交换 (Memory)",
                Some(format_bytes(mem.total_bytes)),
                theme.mem_violet,
                theme,
            ))
            .child(
                div()
                    .p(px(10.0))
                    .rounded(px(SHAPE_MD))
                    .bg(theme.surface_high)
                    .flex()
                    .flex_col()
                    .gap(px(6.0))
                    .child(
                        div()
                            .text_size(px(12.0))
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
                            .text_size(px(11.0))
                            .child(
                                div()
                                    .text_color(theme.text_muted)
                                    .child(format!("已用 {}", format_bytes(mem.used_bytes))),
                            )
                            .child(
                                div()
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(theme.mem_violet)
                                    .child(format_pct(used_ratio * 100.0)),
                            ),
                    )
                    .child(full_width_bar(
                        used_ratio,
                        theme.mem_violet,
                        theme.surface_highest,
                        5.0,
                    )),
            )
            .child(Self::render_kv_row(
                "立即可用 (Available)",
                format_bytes(mem.available_bytes),
                theme.status_healthy,
                theme,
            ))
            .child(Self::render_kv_row(
                "页缓存 + 缓冲",
                format_bytes(cache_buf),
                theme.cpu_blue,
                theme,
            ))
            .child(Self::render_kv_row(
                "Swap 交换分区",
                swap_text,
                theme.text_secondary,
                theme,
            ))
            .child(Self::render_kv_row(
                "ZRAM 压缩池",
                zram_text,
                theme.zram_teal,
                theme,
            ))
    }

    fn render_gpu_card(snapshot: &SystemSnapshot, theme: &ThemePalette) -> impl IntoElement {
        let mut card = div()
            .flex_1()
            .min_w(px(0.0))
            .p(px(16.0))
            .rounded(px(SHAPE_LG))
            .bg(theme.surface_container)
            .flex()
            .flex_col()
            .gap(px(10.0))
            .child(Self::render_card_header(
                "图形处理器 (GPU)",
                Some(format!("{} 块", snapshot.gpus.len())),
                theme.gpu_emerald,
                theme,
            ));

        if snapshot.gpus.is_empty() {
            card = card.child(
                div()
                    .p(px(12.0))
                    .rounded(px(SHAPE_MD))
                    .bg(theme.surface_high)
                    .text_size(px(11.5))
                    .text_color(theme.text_muted)
                    .child("未检测到活跃 DRM / sysfs GPU 设备"),
            );
        } else {
            for gpu in &snapshot.gpus {
                let vram_str = if gpu.vram_total_bytes > 0 {
                    format!(
                        "VRAM {} / {}",
                        format_bytes(gpu.vram_used_bytes),
                        format_bytes(gpu.vram_total_bytes)
                    )
                } else {
                    format!("共享显存 {}", format_bytes(gpu.vram_used_bytes))
                };

                let mut chips = div()
                    .flex()
                    .flex_row()
                    .flex_wrap()
                    .items_center()
                    .gap(px(5.0))
                    .child(Self::render_chip(
                        format!("{} · {}", gpu.vendor, gpu.driver),
                        theme.text_secondary,
                        theme.surface_highest,
                    ));

                if let Some(temp) = gpu.temp_celsius {
                    chips = chips.child(Self::render_chip(
                        format!("{temp:.0}°C"),
                        theme.text_secondary,
                        theme.surface_highest,
                    ));
                }
                if let Some(watts) = gpu.power_watts {
                    chips = chips.child(Self::render_chip(
                        format!("{watts:.0}W"),
                        theme.disk_amber,
                        theme.warn_container,
                    ));
                }

                card = card.child(
                    div()
                        .p(px(10.0))
                        .rounded(px(SHAPE_MD))
                        .bg(theme.surface_high)
                        .flex()
                        .flex_col()
                        .gap(px(6.0))
                        .child(
                            div()
                                .flex()
                                .flex_row()
                                .items_center()
                                .justify_between()
                                .gap(px(6.0))
                                .child(
                                    div()
                                        .flex_1()
                                        .min_w_0()
                                        .text_size(px(12.0))
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .text_color(theme.text_primary)
                                        .truncate()
                                        .child(SharedString::from(gpu.name.clone())),
                                )
                                .child(
                                    div()
                                        .text_size(px(11.0))
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .text_color(theme.gpu_emerald)
                                        .flex_shrink_0()
                                        .child(format_pct(gpu.busy_pct)),
                                ),
                        )
                        .child(chips)
                        .child(
                            div()
                                .text_size(px(10.5))
                                .text_color(theme.text_muted)
                                .child(vram_str),
                        ),
                );
            }
        }

        card
    }

    fn render_storage_card(snapshot: &SystemSnapshot, theme: &ThemePalette) -> impl IntoElement {
        let mut card = div()
            .flex_1()
            .min_w(px(0.0))
            .p(px(16.0))
            .rounded(px(SHAPE_LG))
            .bg(theme.surface_container)
            .flex()
            .flex_col()
            .gap(px(10.0))
            .child(Self::render_card_header(
                "存储设备 (Storage)",
                Some(format!("{} 块", snapshot.disks.len())),
                theme.disk_amber,
                theme,
            ));

        if snapshot.disks.is_empty() {
            card = card.child(
                div()
                    .p(px(12.0))
                    .rounded(px(SHAPE_MD))
                    .bg(theme.surface_high)
                    .text_size(px(11.5))
                    .text_color(theme.text_muted)
                    .child("未检测到活跃物理块设备"),
            );
        } else {
            for disk in &snapshot.disks {
                let title = if disk.model.trim().is_empty() {
                    disk.name.clone()
                } else {
                    disk.model.trim().to_string()
                };

                let mut chips = div()
                    .flex()
                    .flex_row()
                    .flex_wrap()
                    .items_center()
                    .gap(px(5.0))
                    .child(Self::render_chip(
                        disk.name.clone(),
                        theme.text_secondary,
                        theme.surface_highest,
                    ));

                if !disk.kind.is_empty() {
                    chips = chips.child(Self::render_chip(
                        disk.kind.clone(),
                        theme.on_primary_container,
                        theme.primary_container,
                    ));
                }
                if disk.total_bytes > 0 {
                    chips = chips.child(Self::render_chip(
                        format_bytes(disk.total_bytes),
                        theme.text_secondary,
                        theme.surface_highest,
                    ));
                }
                if let Some(temp) = disk.temp_celsius {
                    chips = chips.child(Self::render_chip(
                        format!("{temp:.0}°C"),
                        theme.text_secondary,
                        theme.surface_highest,
                    ));
                }
                if let Some(smart) = disk.smart_health_pct {
                    let (fg, bg) = if smart < 85 {
                        (theme.status_warning, theme.warn_container)
                    } else {
                        (theme.status_healthy, theme.status_healthy_bg)
                    };
                    chips = chips.child(Self::render_chip(format!("SMART {smart}%"), fg, bg));
                }

                card = card.child(
                    div()
                        .p(px(10.0))
                        .rounded(px(SHAPE_MD))
                        .bg(theme.surface_high)
                        .flex()
                        .flex_col()
                        .gap(px(6.0))
                        .child(
                            div()
                                .text_size(px(12.0))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(theme.text_primary)
                                .truncate()
                                .child(SharedString::from(title)),
                        )
                        .child(chips),
                );
            }
        }

        card
    }

    fn render_network_card(snapshot: &SystemSnapshot, theme: &ThemePalette) -> impl IntoElement {
        let mut phys_nics: Vec<_> = snapshot.networks.iter().filter(|n| !n.is_virtual).collect();
        let virtual_count = snapshot.networks.iter().filter(|n| n.is_virtual).count();
        if phys_nics.is_empty() {
            phys_nics = snapshot.networks.iter().take(4).collect();
        }

        let mut card = div()
            .flex_1()
            .min_w(px(0.0))
            .p(px(16.0))
            .rounded(px(SHAPE_LG))
            .bg(theme.surface_container)
            .flex()
            .flex_col()
            .gap(px(10.0))
            .child(Self::render_card_header(
                "网络接口 (Network)",
                Some(format!("{} 个物理网卡", phys_nics.len())),
                theme.net_cyan,
                theme,
            ));

        if phys_nics.is_empty() {
            card = card.child(
                div()
                    .p(px(12.0))
                    .rounded(px(SHAPE_MD))
                    .bg(theme.surface_high)
                    .text_size(px(11.5))
                    .text_color(theme.text_muted)
                    .child("未检测到网络接口"),
            );
        } else {
            for nic in phys_nics.into_iter().take(4) {
                let primary_name = nic
                    .model
                    .as_deref()
                    .filter(|m| !m.trim().is_empty())
                    .unwrap_or(&nic.interface)
                    .to_string();

                let (state_label, state_fg, state_bg) = if nic.is_up {
                    ("UP", theme.status_healthy, theme.status_healthy_bg)
                } else {
                    ("DOWN", theme.text_muted, theme.surface_highest)
                };

                let mut chips = div()
                    .flex()
                    .flex_row()
                    .flex_wrap()
                    .items_center()
                    .gap(px(5.0))
                    .child(Self::render_chip(
                        nic.interface.clone(),
                        theme.text_secondary,
                        theme.surface_highest,
                    ));

                if let Some(mbps) = nic.link_speed_mbps
                    && mbps > 0
                {
                    chips = chips.child(Self::render_chip(
                        Self::format_link_speed(mbps),
                        theme.on_primary_container,
                        theme.primary_container,
                    ));
                }
                chips = chips.child(Self::render_chip(state_label, state_fg, state_bg));

                card = card.child(
                    div()
                        .p(px(10.0))
                        .rounded(px(SHAPE_MD))
                        .bg(theme.surface_high)
                        .flex()
                        .flex_col()
                        .gap(px(5.0))
                        .child(
                            div()
                                .text_size(px(12.0))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(theme.text_primary)
                                .truncate()
                                .child(SharedString::from(primary_name)),
                        )
                        .child(chips)
                        .child(
                            div()
                                .text_size(px(10.5))
                                .text_color(theme.text_muted)
                                .child(format!(
                                    "RX {} · TX {}",
                                    format_bps(nic.rx_bps),
                                    format_bps(nic.tx_bps)
                                )),
                        ),
                );
            }
        }

        if virtual_count > 0 {
            card = card.child(
                div()
                    .text_size(px(10.5))
                    .text_color(theme.text_muted)
                    .child(format!("另有 {virtual_count} 个虚拟网桥 / 隧道接口")),
            );
        }

        card
    }

    fn render_platform_card(
        static_info: &HostStaticInfo,
        snapshot: &SystemSnapshot,
        theme: &ThemePalette,
    ) -> impl IntoElement {
        let board_text = static_info
            .motherboard
            .clone()
            .unwrap_or_else(|| "未知主板".to_string());
        let bios_ver = static_info
            .bios_version
            .clone()
            .unwrap_or_else(|| "—".to_string());
        let bios_date = static_info
            .bios_date
            .clone()
            .unwrap_or_else(|| "—".to_string());
        let display_text = if static_info.display_session.trim().is_empty() {
            "—".to_string()
        } else {
            static_info.display_session.clone()
        };

        let mut card = div()
            .flex_1()
            .min_w(px(0.0))
            .p(px(16.0))
            .rounded(px(SHAPE_LG))
            .bg(theme.surface_container)
            .flex()
            .flex_col()
            .gap(px(10.0))
            .child(Self::render_card_header(
                "主板、固件与传感器 (Platform)",
                None,
                theme.accent,
                theme,
            ))
            .child(
                div()
                    .p(px(10.0))
                    .rounded(px(SHAPE_MD))
                    .bg(theme.surface_high)
                    .flex()
                    .flex_col()
                    .gap(px(6.0))
                    .child(Self::render_kv_row(
                        "主板型号",
                        board_text,
                        theme.text_primary,
                        theme,
                    ))
                    .child(Self::render_kv_row(
                        "BIOS / UEFI 版本",
                        bios_ver,
                        theme.text_secondary,
                        theme,
                    ))
                    .child(Self::render_kv_row(
                        "固件发布日期",
                        bios_date,
                        theme.text_secondary,
                        theme,
                    ))
                    .child(Self::render_kv_row(
                        "图形显示会话",
                        display_text,
                        theme.text_secondary,
                        theme,
                    )),
            );

        if let Some(ref bat) = snapshot.battery {
            let state_str = if bat.charging {
                "充电中"
            } else if bat.on_ac_power {
                "交流供电"
            } else {
                "电池供电"
            };
            let power_str = bat
                .power_watts
                .map(|w| format!(" · {w:.1}W"))
                .unwrap_or_default();
            card = card.child(Self::render_kv_row(
                "电源与电池",
                format!("{:.0}% ({state_str}{power_str})", bat.capacity_pct),
                theme.status_healthy,
                theme,
            ));
        }

        let top_sensors: Vec<_> = snapshot
            .sensors
            .iter()
            .filter(|s| {
                matches!(
                    s.kind,
                    SensorKind::Temperature | SensorKind::FanRpm | SensorKind::PowerWatts
                )
            })
            .take(4)
            .collect();

        if !top_sensors.is_empty() {
            let mut sensor_box = div().flex().flex_col().gap(px(5.0)).child(
                div()
                    .text_size(px(10.5))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(theme.text_muted)
                    .child("关键硬件传感器"),
            );

            for sensor in top_sensors {
                let value_fmt = match sensor.kind {
                    SensorKind::Temperature => format!("{:.1} {}", sensor.value, sensor.unit),
                    SensorKind::FanRpm => format!("{:.0} {}", sensor.value, sensor.unit),
                    SensorKind::PowerWatts => format!("{:.1} {}", sensor.value, sensor.unit),
                    SensorKind::Voltage => format!("{:.2} {}", sensor.value, sensor.unit),
                };
                let label = format!("{} · {}", sensor.chip, sensor.label);
                sensor_box = sensor_box.child(
                    div()
                        .flex()
                        .flex_row()
                        .items_center()
                        .justify_between()
                        .gap(px(8.0))
                        .text_size(px(11.0))
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .text_color(theme.text_muted)
                                .truncate()
                                .child(SharedString::from(label)),
                        )
                        .child(
                            div()
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(theme.text_primary)
                                .flex_shrink_0()
                                .child(value_fmt),
                        ),
                );
            }
            card = card.child(sensor_box);
        }

        card
    }
}

impl Render for SystemInfoView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let viewport = window.viewport_size();
        let vw: f32 = viewport.width.into();

        let (theme, snapshot, static_info, build_info, install_kind) = {
            let state = self.telemetry.read(cx);
            (
                ThemePalette::from_dark(state.dark_mode),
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

        // Hero Banner Card
        let mut env_chips = div()
            .flex()
            .flex_row()
            .flex_wrap()
            .items_center()
            .gap(px(6.0))
            .child(Self::render_chip(
                format!("Kernel {}", static_info.kernel_version),
                theme.text_secondary,
                theme.surface_high,
            ))
            .child(Self::render_chip(
                std::env::consts::ARCH,
                theme.text_secondary,
                theme.surface_high,
            ));

        if !static_info.display_session.trim().is_empty() {
            env_chips = env_chips.child(Self::render_chip(
                static_info.display_session.clone(),
                theme.text_secondary,
                theme.surface_high,
            ));
        }

        env_chips = env_chips
            .child(Self::render_chip(
                format!("已运行 {}", format_uptime(snapshot.uptime_secs)),
                theme.status_healthy,
                theme.status_healthy_bg,
            ))
            .child(Self::render_chip(
                version_badge,
                theme.on_secondary_container,
                theme.secondary_container,
            ));

        let copy_btn = div()
            .id("sysinfo-copy-summary-btn")
            .px(px(16.0))
            .py(px(9.0))
            .rounded_full()
            .cursor_pointer()
            .flex_shrink_0()
            .bg(if copied {
                theme.status_healthy_bg
            } else {
                theme.primary_container
            })
            .text_size(px(12.0))
            .font_weight(FontWeight::SEMIBOLD)
            .text_color(if copied {
                theme.status_healthy
            } else {
                theme.on_primary_container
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
            .child(if copied {
                "✓ 已复制到剪贴板"
            } else {
                "复制整机配置摘要"
            });

        let hero_left = div()
            .flex_1()
            .min_w_0()
            .flex()
            .flex_row()
            .items_start()
            .gap(px(14.0))
            .child(div().flex_shrink_0().child(brand_logo(36.0)))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .gap(px(6.0))
                    .child(
                        div()
                            .flex()
                            .flex_row()
                            .flex_wrap()
                            .items_baseline()
                            .gap(px(10.0))
                            .child(
                                div()
                                    .text_size(px(18.0))
                                    .font_weight(FontWeight::BOLD)
                                    .text_color(theme.text_primary)
                                    .truncate()
                                    .child(SharedString::from(static_info.hostname.clone())),
                            )
                            .child(
                                div()
                                    .text_size(px(12.5))
                                    .text_color(theme.text_secondary)
                                    .truncate()
                                    .child(SharedString::from(static_info.os_name.clone())),
                            ),
                    )
                    .child(env_chips),
            );

        let hero_banner = if vw >= 920.0 {
            div()
                .p(px(18.0))
                .rounded(px(SHAPE_LG))
                .bg(theme.surface_container)
                .flex()
                .flex_row()
                .items_center()
                .justify_between()
                .gap(px(16.0))
                .child(hero_left)
                .child(copy_btn)
        } else {
            div()
                .p(px(16.0))
                .rounded(px(SHAPE_LG))
                .bg(theme.surface_container)
                .flex()
                .flex_col()
                .items_start()
                .gap(px(12.0))
                .child(hero_left)
                .child(copy_btn)
        };

        // 6 Bento Hardware Dossier Cards
        let cpu_card = Self::render_cpu_card(&static_info, &snapshot, &theme);
        let mem_card = Self::render_memory_card(&static_info, &snapshot, &theme);
        let gpu_card = Self::render_gpu_card(&snapshot, &theme);
        let storage_card = Self::render_storage_card(&snapshot, &theme);
        let net_card = Self::render_network_card(&snapshot, &theme);
        let platform_card = Self::render_platform_card(&static_info, &snapshot, &theme);

        // Responsive Bento Grid: XL (3 cols), L (2 cols), M/S (1 col)
        let dossier_grid = if vw >= 1440.0 {
            div()
                .flex()
                .flex_col()
                .gap(px(12.0))
                .child(
                    div()
                        .flex()
                        .flex_row()
                        .gap(px(12.0))
                        .child(cpu_card)
                        .child(mem_card)
                        .child(gpu_card),
                )
                .child(
                    div()
                        .flex()
                        .flex_row()
                        .gap(px(12.0))
                        .child(storage_card)
                        .child(net_card)
                        .child(platform_card),
                )
        } else if vw >= 920.0 {
            div()
                .flex()
                .flex_col()
                .gap(px(12.0))
                .child(
                    div()
                        .flex()
                        .flex_row()
                        .gap(px(12.0))
                        .child(cpu_card)
                        .child(mem_card),
                )
                .child(
                    div()
                        .flex()
                        .flex_row()
                        .gap(px(12.0))
                        .child(gpu_card)
                        .child(storage_card),
                )
                .child(
                    div()
                        .flex()
                        .flex_row()
                        .gap(px(12.0))
                        .child(net_card)
                        .child(platform_card),
                )
        } else {
            div()
                .flex()
                .flex_col()
                .gap(px(12.0))
                .child(cpu_card)
                .child(mem_card)
                .child(gpu_card)
                .child(storage_card)
                .child(net_card)
                .child(platform_card)
        };

        div()
            .id("sysinfo-scroll")
            .size_full()
            .overflow_y_scroll()
            .flex()
            .flex_col()
            .gap(px(14.0))
            .child(hero_banner)
            .child(dossier_grid)
    }
}
