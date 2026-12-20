use coolview_app::{
    AppLanguage, PackageRiskLevel, RemovalImpactPreview, SystemPackageReport, SystemPkgManagerKind,
    build_system_remove_command, format_command_preview,
};
use coolview_market::{MarketTask, TaskKind, TaskPhase};
use coolview_view_logic::format_bytes;
use gpui_kit::{
    AnyElement, ClipboardItem, Context, FontWeight, InteractiveElement, IntoElement, KeyDownEvent,
    ParentElement, SharedString, StatefulInteractiveElement, Styled, assets::IconName, div,
    prelude::FluentBuilder, px,
};

use super::{AppCenterTab, AppsView, SystemPkgFilter};
use crate::i18n::t;
use crate::theme::{SHAPE_MD, SHAPE_SM, SHAPE_XS, ThemePalette, mono_font_family};
use crate::widgets::macos_chrome::{
    empty_state_card, glass_modal_shell, kpi_stat_pill, section_header_row, tonal_card,
};

impl AppsView {
    pub(super) fn open_sys_pkg_remove_modal(
        &mut self,
        manager: SystemPkgManagerKind,
        pkg_name: String,
        cx: &mut Context<Self>,
    ) {
        let preview = self.telemetry.read(cx).hub.preview_system_package_removal(
            manager,
            &pkg_name,
            self.sys_pkg_purge,
        );
        self.sys_pkg_remove_preview = Some(preview);
        self.sys_pkg_risk_acked = false;
        cx.notify();
    }

    #[allow(clippy::too_many_arguments)]
    pub(super) fn render_system_packages_tab(
        &self,
        report: Option<&SystemPackageReport>,
        loading: bool,
        needs_reboot: bool,
        market_tasks: &[MarketTask],
        lang: AppLanguage,
        theme: &ThemePalette,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let is_dark = theme.is_dark;
        let query = self.search_query.trim().to_ascii_lowercase();
        let running_upgrade_tid = market_tasks.iter().find_map(|task| {
            (task.phase == TaskPhase::Running && task.kind == TaskKind::SystemUpgrade)
                .then_some(task.task_id)
        });

        let mut root = div()
            .id("sys-pkg-scroll")
            .flex_1()
            .min_h_0()
            .overflow_y_scroll()
            .px(px(4.0))
            .pb(px(24.0))
            .flex()
            .flex_col()
            .gap(px(12.0));

        // 1. Reboot reminder banner if kernel/driver upgraded
        if needs_reboot {
            let warn_border = theme.status_warning;
            root = root.child(
                div()
                    .px(px(12.0))
                    .py(px(9.0))
                    .rounded(px(SHAPE_MD))
                    .bg(theme.status_warning_bg)
                    .border_1()
                    .border_color(theme.status_warning.opacity(0.45))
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
                            .gap(px(8.0))
                            .text_size(px(12.0))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(theme.status_warning)
                            .child(Self::render_icon(
                                IconName::TriangleAlert,
                                14.0,
                                theme.status_warning,
                            ))
                            .child(t(
                                lang,
                                "本次系统源升级包含内核或显卡驱动，建议稍后重启系统以完全生效。",
                                "Kernel or graphics driver packages were upgraded. Restart your system when convenient.",
                            )),
                    )
                    .child(
                        div()
                            .id("sys-pkg-dismiss-reboot")
                            .px(px(8.0))
                            .py(px(3.5))
                            .rounded(px(SHAPE_XS))
                            .border_1()
                            .border_color(theme.status_warning.opacity(0.45))
                            .cursor_pointer()
                            .hover(move |s| s.border_color(warn_border))
                            .text_size(px(11.0))
                            .text_color(theme.status_warning)
                            .child(t(lang, "知道了", "Dismiss"))
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.telemetry.update(cx, |s, cx| {
                                    s.system_upgrade_needs_reboot = false;
                                    cx.notify();
                                });
                            })),
                    ),
            );
        }

        // 2. Hero / Upgrade Header Card
        let (mgr_label, is_neon, upgradable_count, manual_count, total_count, cmd_preview) =
            if let Some(r) = report {
                let preview = if self.sys_pkg_full_upgrade {
                    r.upgrade_full_command_preview.clone()
                } else {
                    r.upgrade_command_preview.clone()
                };
                (
                    r.manager.label(),
                    r.is_kde_neon,
                    r.upgradable.len(),
                    r.manual_count,
                    r.total_count,
                    preview,
                )
            } else {
                ("—", false, 0, 0, 0, String::new())
            };

        let accent_hover = theme.accent.opacity(0.88);
        let hover_bg = theme.surface_high;
        let show_full_upgrade_toggle =
            report.is_some_and(|r| r.manager == SystemPkgManagerKind::Apt && !r.is_kde_neon);

        let mut action_bar = div()
            .flex()
            .flex_row()
            .items_center()
            .flex_wrap()
            .gap(px(8.0));

        if show_full_upgrade_toggle {
            let full_on = self.sys_pkg_full_upgrade;
            action_bar = action_bar.child(
                div()
                    .id("sys-pkg-full-upgrade-toggle")
                    .px(px(9.0))
                    .py(px(5.5))
                    .rounded(px(SHAPE_SM))
                    .bg(if full_on {
                        theme.accent.opacity(0.14)
                    } else {
                        theme.surface_high
                    })
                    .border_1()
                    .border_color(if full_on {
                        theme.accent.opacity(0.42)
                    } else {
                        theme.border_subtle
                    })
                    .cursor_pointer()
                    .text_size(px(11.0))
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(if full_on {
                        theme.accent
                    } else {
                        theme.text_secondary
                    })
                    .child("full-upgrade")
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.sys_pkg_full_upgrade = !this.sys_pkg_full_upgrade;
                        cx.notify();
                    })),
            );
        }

        action_bar = action_bar.child(
            div()
                .id("sys-pkg-refresh")
                .px(px(10.0))
                .py(px(5.5))
                .rounded(px(SHAPE_SM))
                .bg(theme.surface_high)
                .border_1()
                .border_color(theme.border_subtle)
                .cursor_pointer()
                .hover(move |s| s.bg(hover_bg))
                .flex()
                .flex_row()
                .items_center()
                .gap(px(5.0))
                .text_size(px(11.5))
                .font_weight(FontWeight::MEDIUM)
                .text_color(theme.text_primary)
                .child(Self::render_icon(
                    IconName::RefreshCw,
                    12.0,
                    theme.text_secondary,
                ))
                .child(if loading {
                    t(lang, "扫描中…", "Scanning…")
                } else {
                    t(lang, "检查更新", "Check Updates")
                })
                .on_click(cx.listener(|this, _, _, cx| {
                    this.telemetry
                        .update(cx, |s, cx| s.refresh_system_packages_async(cx));
                })),
        );

        if let Some(tid) = running_upgrade_tid {
            let accent_border = theme.accent;
            action_bar = action_bar.child(
                div()
                    .id("sys-pkg-upgrade-running")
                    .px(px(12.0))
                    .py(px(5.5))
                    .rounded(px(SHAPE_SM))
                    .bg(theme.accent.opacity(0.14))
                    .border_1()
                    .border_color(theme.accent.opacity(0.45))
                    .cursor_pointer()
                    .hover(move |s| s.border_color(accent_border))
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap(px(5.0))
                    .text_size(px(11.5))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(theme.accent)
                    .child(Self::render_icon(IconName::RefreshCw, 12.0, theme.accent))
                    .child(t(lang, "升级中 · 查看日志", "Upgrading · Log"))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.selected_task_id = Some(tid);
                        this.active_tab = AppCenterTab::Tasks;
                        cx.notify();
                    })),
            );
        } else if report.is_some_and(|r| r.manager != SystemPkgManagerKind::Unknown) {
            let full_upgrade = self.sys_pkg_full_upgrade;
            let btn_label = if upgradable_count > 0 {
                if lang == AppLanguage::ZhCn {
                    format!("一键全部更新 ({upgradable_count})")
                } else {
                    format!("Update All ({upgradable_count})")
                }
            } else {
                t(lang, "同步并全部更新", "Sync & Upgrade All").to_string()
            };
            action_bar = action_bar.child(
                div()
                    .id("sys-pkg-upgrade-all")
                    .px(px(12.0))
                    .py(px(5.5))
                    .rounded(px(SHAPE_SM))
                    .bg(theme.accent)
                    .when(!is_dark, |s| s.shadow_xs())
                    .cursor_pointer()
                    .hover(move |s| s.bg(accent_hover))
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap(px(5.0))
                    .text_size(px(11.5))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(theme.on_accent)
                    .child(Self::render_icon(IconName::Download, 12.0, theme.on_accent))
                    .child(SharedString::from(btn_label))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        let tid = this
                            .telemetry
                            .update(cx, |s, cx| s.start_system_upgrade(full_upgrade, cx));
                        if let Some(id) = tid {
                            this.selected_task_id = Some(id);
                            this.active_tab = AppCenterTab::Tasks;
                            cx.notify();
                        }
                    })),
            );
        }

        let mut hero = tonal_card(theme)
            .p(px(14.0))
            .flex()
            .flex_col()
            .gap(px(10.0))
            .child(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .justify_between()
                    .flex_wrap()
                    .gap(px(10.0))
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap(px(4.0))
                            .child(
                                div()
                                    .flex()
                                    .flex_row()
                                    .items_center()
                                    .gap(px(8.0))
                                    .child(
                                        div()
                                            .text_size(px(15.0))
                                            .font_weight(FontWeight::BOLD)
                                            .text_color(theme.text_primary)
                                            .child(t(
                                                lang,
                                                "系统源软件与更新",
                                                "System Repository Packages",
                                            )),
                                    )
                                    .child(
                                        div()
                                            .px(px(7.0))
                                            .py(px(2.0))
                                            .rounded(px(SHAPE_XS))
                                            .bg(theme.cpu_blue_fill)
                                            .text_size(px(10.5))
                                            .font_weight(FontWeight::SEMIBOLD)
                                            .text_color(theme.cpu_blue)
                                            .child(mgr_label),
                                    )
                                    .when(is_neon, |el| {
                                        el.child(
                                            div()
                                                .px(px(7.0))
                                                .py(px(2.0))
                                                .rounded(px(SHAPE_XS))
                                                .bg(theme.gpu_emerald_fill)
                                                .text_size(px(10.5))
                                                .font_weight(FontWeight::SEMIBOLD)
                                                .text_color(theme.gpu_emerald)
                                                .child("KDE Neon"),
                                        )
                                    }),
                            )
                            .child(
                                div()
                                    .flex()
                                    .flex_row()
                                    .items_center()
                                    .flex_wrap()
                                    .gap(px(6.0))
                                    .child(kpi_stat_pill(
                                        t(lang, "待更新", "Upgradable"),
                                        upgradable_count.to_string(),
                                        theme.text_muted,
                                        if upgradable_count > 0 {
                                            theme.status_warning
                                        } else {
                                            theme.status_healthy
                                        },
                                        if upgradable_count > 0 {
                                            theme.status_warning_bg
                                        } else {
                                            theme.status_healthy_bg
                                        },
                                        if upgradable_count > 0 {
                                            theme.status_warning.opacity(0.35)
                                        } else {
                                            theme.status_healthy.opacity(0.3)
                                        },
                                    ))
                                    .child(kpi_stat_pill(
                                        t(lang, "手动安装", "Manual"),
                                        manual_count.to_string(),
                                        theme.text_muted,
                                        theme.text_primary,
                                        theme.surface_low,
                                        theme.border_subtle.opacity(0.75),
                                    ))
                                    .child(kpi_stat_pill(
                                        t(lang, "全部包", "Total"),
                                        total_count.to_string(),
                                        theme.text_muted,
                                        theme.text_secondary,
                                        theme.surface_low,
                                        theme.border_subtle.opacity(0.75),
                                    )),
                            ),
                    )
                    .child(action_bar),
            );

        if !cmd_preview.is_empty() {
            hero = hero.child(
                div()
                    .px(px(10.0))
                    .py(px(6.0))
                    .rounded(px(SHAPE_SM))
                    .bg(theme.surface_low)
                    .border_1()
                    .border_color(
                        theme
                            .border_subtle
                            .opacity(if is_dark { 0.55 } else { 0.9 }),
                    )
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap(px(6.0))
                    .text_size(px(11.0))
                    .font_family(mono_font_family())
                    .text_color(theme.text_secondary)
                    .child(Self::render_icon(
                        IconName::Terminal,
                        11.5,
                        theme.text_muted,
                    ))
                    .child(SharedString::from(cmd_preview)),
            );
        }

        root = root.child(hero);

        let Some(report) = report else {
            root = root.child(empty_state_card(
                IconName::Package,
                if loading {
                    t(lang, "正在读取系统包仓库…", "Scanning system packages…")
                } else {
                    t(
                        lang,
                        "尚未扫描系统源软件包",
                        "System packages not scanned yet",
                    )
                },
                t(
                    lang,
                    "点击上方「检查更新」获取 APT / DNF / Pacman 软件与待更新列表。",
                    "Click Check Updates above to inspect APT / DNF / Pacman packages.",
                ),
                theme,
            ));
            return root.into_any_element();
        };

        // 3. Pending upgrades preview card
        if !report.upgradable.is_empty() {
            let mut up_card = tonal_card(theme)
                .p(px(12.0))
                .flex()
                .flex_col()
                .gap(px(6.0))
                .child(section_header_row(
                    t(lang, "待更新软件包", "Pending System Upgrades"),
                    Some(SharedString::from(format!("{}", report.upgradable.len()))),
                    theme,
                ));

            for up in report.upgradable.iter().take(25) {
                up_card = up_card.child(
                    div()
                        .px(px(10.0))
                        .py(px(6.0))
                        .rounded(px(SHAPE_SM))
                        .bg(theme.surface_low)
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
                                .child(
                                    div()
                                        .text_size(px(12.0))
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .text_color(theme.text_primary)
                                        .child(SharedString::from(up.name.clone())),
                                )
                                .when(up.is_kernel_or_driver, |el| {
                                    el.child(
                                        div()
                                            .px(px(6.0))
                                            .py(px(1.5))
                                            .rounded(px(SHAPE_XS))
                                            .bg(theme.status_warning_bg)
                                            .text_size(px(10.0))
                                            .font_weight(FontWeight::MEDIUM)
                                            .text_color(theme.status_warning)
                                            .child(t(
                                                lang,
                                                "内核/驱动 · 建议重启",
                                                "Kernel/Driver · Reboot",
                                            )),
                                    )
                                }),
                        )
                        .child(
                            div()
                                .text_size(px(11.0))
                                .font_family(mono_font_family())
                                .text_color(theme.text_secondary)
                                .child(SharedString::from(format!(
                                    "{} → {}",
                                    up.current_version, up.target_version
                                ))),
                        ),
                );
            }
            if report.upgradable.len() > 25 {
                up_card = up_card.child(
                    div()
                        .text_size(px(11.0))
                        .text_color(theme.text_muted)
                        .child(SharedString::from(if lang == AppLanguage::ZhCn {
                            format!(
                                "另有 {} 个待更新包，点击「一键全部更新」将一并升级。",
                                report.upgradable.len() - 25
                            )
                        } else {
                            format!(
                                "+{} more upgradable packages included in Update All.",
                                report.upgradable.len() - 25
                            )
                        })),
                );
            }
            root = root.child(up_card);
        }

        // 4. Filter bar + Installed system packages list
        let filtered: Vec<_> = report
            .packages
            .iter()
            .filter(|p| match self.sys_pkg_filter {
                SystemPkgFilter::Manual => p.is_manual,
                SystemPkgFilter::Upgradable => p.upgradable_to.is_some(),
                SystemPkgFilter::SystemComponents => {
                    matches!(
                        p.risk,
                        PackageRiskLevel::Warning | PackageRiskLevel::CriticalLocked
                    )
                }
                SystemPkgFilter::All => true,
            })
            .filter(|p| {
                if query.is_empty() {
                    return true;
                }
                p.name.to_ascii_lowercase().contains(&query)
                    || p.summary.to_ascii_lowercase().contains(&query)
            })
            .collect();

        let filter_pills = [
            (
                SystemPkgFilter::Manual,
                t(lang, "手动安装", "Manual"),
                report.manual_count,
            ),
            (
                SystemPkgFilter::Upgradable,
                t(lang, "可更新", "Upgradable"),
                report.upgradable.len(),
            ),
            (
                SystemPkgFilter::SystemComponents,
                t(lang, "系统与底层组件", "System & Core"),
                report
                    .packages
                    .iter()
                    .filter(|p| {
                        matches!(
                            p.risk,
                            PackageRiskLevel::Warning | PackageRiskLevel::CriticalLocked
                        )
                    })
                    .count(),
            ),
            (
                SystemPkgFilter::All,
                t(lang, "全部包", "All Packages"),
                report.total_count,
            ),
        ];

        let mut filter_row = div()
            .flex()
            .flex_row()
            .items_center()
            .justify_between()
            .flex_wrap()
            .gap(px(8.0));

        let mut pills_box = div()
            .flex()
            .flex_row()
            .items_center()
            .flex_wrap()
            .gap(px(6.0));
        for (idx, (filt, label, cnt)) in filter_pills.into_iter().enumerate() {
            let active = self.sys_pkg_filter == filt;
            pills_box = pills_box.child(
                div()
                    .id(("sys-pkg-filter", idx))
                    .px(px(10.0))
                    .py(px(4.5))
                    .rounded(px(SHAPE_SM))
                    .bg(if active {
                        theme.accent.opacity(0.14)
                    } else {
                        theme.surface_high
                    })
                    .border_1()
                    .border_color(if active {
                        theme.accent.opacity(0.42)
                    } else {
                        theme.border_subtle
                    })
                    .cursor_pointer()
                    .text_size(px(11.5))
                    .font_weight(if active {
                        FontWeight::SEMIBOLD
                    } else {
                        FontWeight::MEDIUM
                    })
                    .text_color(if active {
                        theme.accent
                    } else {
                        theme.text_secondary
                    })
                    .child(SharedString::from(format!("{label} ({cnt})")))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.sys_pkg_filter = filt;
                        cx.notify();
                    })),
            );
        }
        filter_row = filter_row.child(pills_box).child(
            div()
                .text_size(px(11.0))
                .text_color(theme.text_muted)
                .child(SharedString::from(if lang == AppLanguage::ZhCn {
                    format!(
                        "显示 {} / {} 个包（最多展示前 150 项，可用顶部搜索框过滤）",
                        filtered.len().min(150),
                        filtered.len()
                    )
                } else {
                    format!(
                        "Showing {} of {} packages (capped at 150; use top search)",
                        filtered.len().min(150),
                        filtered.len()
                    )
                })),
        );
        root = root.child(filter_row);

        if filtered.is_empty() {
            root = root.child(empty_state_card(
                IconName::Search,
                t(
                    lang,
                    "没有匹配的系统源软件包",
                    "No matching system packages",
                ),
                t(
                    lang,
                    "尝试切换筛选条件或清空顶部搜索关键词。",
                    "Try switching filters or clearing the search query.",
                ),
                theme,
            ));
            return root.into_any_element();
        }

        let mgr = report.manager;
        let mut list_card = tonal_card(theme).p(px(8.0)).flex().flex_col().gap(px(5.0));

        for (idx, pkg) in filtered.iter().take(150).enumerate() {
            let pkg_name = pkg.name.clone();
            let (risk_label, risk_fg, risk_bg) = match pkg.risk {
                PackageRiskLevel::CriticalLocked => (
                    t(lang, "核心保护", "Core Locked"),
                    theme.status_critical,
                    theme.status_critical_bg,
                ),
                PackageRiskLevel::Warning => (
                    t(lang, "系统组件", "System"),
                    theme.status_warning,
                    theme.status_warning_bg,
                ),
                PackageRiskLevel::Normal => (
                    if pkg.is_manual {
                        t(lang, "手动", "Manual")
                    } else {
                        t(lang, "依赖", "Auto")
                    },
                    theme.text_muted,
                    theme.surface_high,
                ),
            };

            let right_action: AnyElement = match pkg.risk {
                PackageRiskLevel::CriticalLocked => {
                    let (p, a) = build_system_remove_command(mgr, &pkg.name, false);
                    let cmd_copy = format_command_preview(&p, &a);
                    let hover_b = theme.border_subtle;
                    div()
                        .id(("sys-pkg-copy-locked", idx))
                        .px(px(9.0))
                        .py(px(4.5))
                        .rounded(px(SHAPE_SM))
                        .bg(theme.surface_high)
                        .border_1()
                        .border_color(theme.border_subtle)
                        .cursor_pointer()
                        .hover(move |s| s.border_color(hover_b))
                        .flex()
                        .flex_row()
                        .items_center()
                        .gap(px(4.0))
                        .text_size(px(11.0))
                        .text_color(theme.text_muted)
                        .child(Self::render_icon(
                            IconName::Shield,
                            11.0,
                            theme.status_critical,
                        ))
                        .child(t(lang, "核心锁定 · 复制命令", "Locked · Copy Cmd"))
                        .on_click(cx.listener(move |this, _, _, cx| {
                            cx.write_to_clipboard(ClipboardItem::new_string(cmd_copy.clone()));
                            let msg = if lang == AppLanguage::ZhCn {
                                format!("已复制 {pkg_name} 卸载命令（核心包禁止一键卸载）")
                            } else {
                                format!("Copied command for {pkg_name} (core package locked)")
                            };
                            this.telemetry
                                .update(cx, |s, cx| s.show_toast(msg, false, cx));
                        }))
                        .into_any_element()
                }
                PackageRiskLevel::Warning => {
                    let warn_border = theme.status_warning;
                    div()
                        .id(("sys-pkg-remove-warn", idx))
                        .px(px(9.0))
                        .py(px(4.5))
                        .rounded(px(SHAPE_SM))
                        .bg(theme.status_warning_bg)
                        .border_1()
                        .border_color(theme.status_warning.opacity(0.45))
                        .cursor_pointer()
                        .hover(move |s| s.border_color(warn_border))
                        .flex()
                        .flex_row()
                        .items_center()
                        .gap(px(4.0))
                        .text_size(px(11.0))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(theme.status_warning)
                        .child(Self::render_icon(
                            IconName::TriangleAlert,
                            11.0,
                            theme.status_warning,
                        ))
                        .child(t(lang, "谨慎卸载", "Remove (Caution)"))
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.open_sys_pkg_remove_modal(mgr, pkg_name.clone(), cx);
                        }))
                        .into_any_element()
                }
                PackageRiskLevel::Normal => {
                    let crit_border = theme.status_critical;
                    div()
                        .id(("sys-pkg-remove-norm", idx))
                        .px(px(9.0))
                        .py(px(4.5))
                        .rounded(px(SHAPE_SM))
                        .bg(theme.surface_high)
                        .border_1()
                        .border_color(theme.border_subtle)
                        .cursor_pointer()
                        .hover(move |s| s.border_color(crit_border))
                        .text_size(px(11.0))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(theme.text_secondary)
                        .child(t(lang, "卸载", "Remove"))
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.open_sys_pkg_remove_modal(mgr, pkg_name.clone(), cx);
                        }))
                        .into_any_element()
                }
            };

            let mut meta_line = div()
                .flex()
                .flex_row()
                .items_center()
                .flex_wrap()
                .gap(px(6.0))
                .child(
                    div()
                        .text_size(px(12.5))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(theme.text_primary)
                        .child(SharedString::from(pkg.name.clone())),
                )
                .child(
                    div()
                        .text_size(px(11.0))
                        .font_family(mono_font_family())
                        .text_color(theme.text_muted)
                        .child(SharedString::from(pkg.version.clone())),
                )
                .child(
                    div()
                        .px(px(6.0))
                        .py(px(1.5))
                        .rounded(px(SHAPE_XS))
                        .bg(risk_bg)
                        .text_size(px(10.0))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(risk_fg)
                        .child(risk_label),
                );

            if let Some(ref target) = pkg.upgradable_to {
                meta_line = meta_line.child(
                    div()
                        .px(px(6.0))
                        .py(px(1.5))
                        .rounded(px(SHAPE_XS))
                        .bg(theme.status_healthy_bg)
                        .text_size(px(10.0))
                        .font_family(mono_font_family())
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(theme.status_healthy)
                        .child(SharedString::from(format!("→ {target}"))),
                );
            }

            if pkg.size_bytes > 0 {
                meta_line = meta_line.child(
                    div()
                        .text_size(px(10.5))
                        .text_color(theme.text_muted)
                        .child(SharedString::from(format_bytes(pkg.size_bytes))),
                );
            }

            list_card = list_card.child(
                div()
                    .px(px(10.0))
                    .py(px(7.5))
                    .rounded(px(SHAPE_SM))
                    .bg(theme.surface_low)
                    .border_1()
                    .border_color(
                        theme
                            .border_subtle
                            .opacity(if is_dark { 0.48 } else { 0.85 }),
                    )
                    .flex()
                    .flex_row()
                    .items_center()
                    .justify_between()
                    .gap(px(10.0))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .flex()
                            .flex_col()
                            .gap(px(2.5))
                            .child(meta_line)
                            .when(!pkg.summary.is_empty(), |el| {
                                el.child(
                                    div()
                                        .text_size(px(11.0))
                                        .text_color(theme.text_muted)
                                        .truncate()
                                        .child(SharedString::from(pkg.summary.clone())),
                                )
                            }),
                    )
                    .child(right_action),
            );
        }

        root = root.child(list_card);
        root.into_any_element()
    }

    pub(super) fn render_sys_pkg_remove_modal(
        &self,
        preview: &RemovalImpactPreview,
        manager: SystemPkgManagerKind,
        lang: AppLanguage,
        theme: &ThemePalette,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let is_warning = preview.risk == PackageRiskLevel::Warning;
        let can_confirm = !is_warning || self.sys_pkg_risk_acked;
        let pkg_name = preview.package_name.clone();
        let purge = self.sys_pkg_purge;
        let danger_hover = theme.danger_hover();

        let mut affected_pills = div().flex().flex_row().flex_wrap().gap(px(5.0));
        for p in preview.affected_packages.iter().take(24) {
            affected_pills = affected_pills.child(
                div()
                    .px(px(6.0))
                    .py(px(2.0))
                    .rounded(px(SHAPE_XS))
                    .bg(if is_warning {
                        theme.status_warning_bg
                    } else {
                        theme.surface_high
                    })
                    .text_size(px(10.5))
                    .font_family(mono_font_family())
                    .text_color(if is_warning {
                        theme.status_warning
                    } else {
                        theme.text_secondary
                    })
                    .child(SharedString::from(p.clone())),
            );
        }
        if preview.affected_packages.len() > 24 {
            affected_pills = affected_pills.child(
                div()
                    .text_size(px(10.5))
                    .text_color(theme.text_muted)
                    .child(SharedString::from(format!(
                        "+{} more",
                        preview.affected_packages.len() - 24
                    ))),
            );
        }

        let mut card = glass_modal_shell("sys-pkg-remove-modal", 480.0, 560.0, theme)
            .p(px(18.0))
            .flex()
            .flex_col()
            .gap(px(12.0))
            .on_key_down(cx.listener(|this, ev: &KeyDownEvent, _, cx| {
                if ev.keystroke.key == "escape" {
                    this.sys_pkg_remove_preview = None;
                    this.sys_pkg_risk_acked = false;
                    cx.notify();
                }
            }))
            .child(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .justify_between()
                    .child(
                        div()
                            .flex()
                            .flex_row()
                            .items_center()
                            .gap(px(8.0))
                            .child(Self::render_icon(
                                if is_warning {
                                    IconName::TriangleAlert
                                } else {
                                    IconName::Trash
                                },
                                16.0,
                                if is_warning {
                                    theme.status_warning
                                } else {
                                    theme.status_critical
                                },
                            ))
                            .child(
                                div()
                                    .text_size(px(15.0))
                                    .font_weight(FontWeight::BOLD)
                                    .text_color(theme.text_primary)
                                    .child(SharedString::from(if lang == AppLanguage::ZhCn {
                                        format!("确认卸载 {}", preview.package_name)
                                    } else {
                                        format!("Remove {}", preview.package_name)
                                    })),
                            ),
                    )
                    .child(
                        div()
                            .id("sys-pkg-modal-close")
                            .w(px(24.0))
                            .h(px(24.0))
                            .rounded(px(SHAPE_SM))
                            .cursor_pointer()
                            .flex()
                            .items_center()
                            .justify_center()
                            .child(Self::render_icon(IconName::X, 14.0, theme.text_muted))
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.sys_pkg_remove_preview = None;
                                this.sys_pkg_risk_acked = false;
                                cx.notify();
                            })),
                    ),
            );

        if let Some(ref reason) = preview.warning_reason {
            card = card.child(
                div()
                    .px(px(10.0))
                    .py(px(8.0))
                    .rounded(px(SHAPE_SM))
                    .bg(theme.status_warning_bg)
                    .border_1()
                    .border_color(theme.status_warning.opacity(0.45))
                    .text_size(px(11.5))
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(theme.status_warning)
                    .child(SharedString::from(reason.clone())),
            );
        }

        card = card
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(5.0))
                    .child(
                        div()
                            .text_size(px(11.5))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(theme.text_secondary)
                            .child(SharedString::from(if lang == AppLanguage::ZhCn {
                                format!(
                                    "干跑预览：将同时移除 {} 个软件包",
                                    preview.affected_packages.len()
                                )
                            } else {
                                format!(
                                    "Dry-run impact: {} package(s) will be removed",
                                    preview.affected_packages.len()
                                )
                            })),
                    )
                    .child(affected_pills),
            )
            .child(
                div()
                    .px(px(10.0))
                    .py(px(6.5))
                    .rounded(px(SHAPE_SM))
                    .bg(theme.surface_low)
                    .border_1()
                    .border_color(theme.border_subtle)
                    .text_size(px(11.0))
                    .font_family(mono_font_family())
                    .text_color(theme.text_secondary)
                    .child(SharedString::from(preview.command_preview.clone())),
            );

        if is_warning {
            let acked = self.sys_pkg_risk_acked;
            card = card.child(
                div()
                    .id("sys-pkg-risk-ack")
                    .px(px(10.0))
                    .py(px(8.0))
                    .rounded(px(SHAPE_SM))
                    .bg(if acked {
                        theme.status_warning_bg
                    } else {
                        theme.surface_high
                    })
                    .border_1()
                    .border_color(if acked {
                        theme.status_warning
                    } else {
                        theme.border_subtle
                    })
                    .cursor_pointer()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap(px(8.0))
                    .child(
                        div()
                            .w(px(16.0))
                            .h(px(16.0))
                            .rounded(px(4.0))
                            .bg(if acked {
                                theme.status_warning
                            } else {
                                theme.surface_low
                            })
                            .border_1()
                            .border_color(if acked {
                                theme.status_warning
                            } else {
                                theme.border_subtle
                            })
                            .flex()
                            .items_center()
                            .justify_center()
                            .when(acked, |s| {
                                s.child(Self::render_icon(IconName::Check, 10.0, theme.on_accent))
                            }),
                    )
                    .child(
                        div()
                            .text_size(px(11.5))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(theme.text_primary)
                            .child(t(
                                lang,
                                "我已了解此操作可能影响桌面或系统功能，确认继续卸载",
                                "I understand this may disrupt desktop or system features",
                            )),
                    )
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.sys_pkg_risk_acked = !this.sys_pkg_risk_acked;
                        cx.notify();
                    })),
            );
        }

        card = card.child(
            div()
                .pt(px(4.0))
                .flex()
                .flex_row()
                .items_center()
                .justify_end()
                .gap(px(8.0))
                .child(
                    div()
                        .id("sys-pkg-modal-cancel")
                        .px(px(13.0))
                        .py(px(6.5))
                        .rounded(px(SHAPE_SM))
                        .bg(theme.surface_high)
                        .border_1()
                        .border_color(theme.border_subtle)
                        .cursor_pointer()
                        .text_size(px(12.0))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(theme.text_primary)
                        .child(t(lang, "取消", "Cancel"))
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.sys_pkg_remove_preview = None;
                            this.sys_pkg_risk_acked = false;
                            cx.notify();
                        })),
                )
                .child(
                    div()
                        .id("sys-pkg-modal-confirm")
                        .px(px(14.0))
                        .py(px(6.5))
                        .rounded(px(SHAPE_SM))
                        .bg(if can_confirm {
                            theme.danger
                        } else {
                            theme.surface_high
                        })
                        .when(can_confirm, |s| {
                            s.cursor_pointer().hover(move |h| h.bg(danger_hover))
                        })
                        .text_size(px(12.0))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(if can_confirm {
                            theme.on_accent
                        } else {
                            theme.text_muted
                        })
                        .child(t(lang, "确认卸载", "Confirm Remove"))
                        .when(can_confirm, |s| {
                            s.on_click(cx.listener(move |this, _, _, cx| {
                                let tid = this.telemetry.update(cx, |s, cx| {
                                    s.start_system_package_remove(
                                        manager,
                                        pkg_name.clone(),
                                        purge,
                                        cx,
                                    )
                                });
                                this.sys_pkg_remove_preview = None;
                                this.sys_pkg_risk_acked = false;
                                if let Some(id) = tid {
                                    this.selected_task_id = Some(id);
                                    this.active_tab = AppCenterTab::Tasks;
                                }
                                cx.notify();
                            }))
                        }),
                ),
        );

        div()
            .id("sys-pkg-modal-backdrop")
            .absolute()
            .inset_0()
            .bg(theme
                .shell_bg
                .opacity(if theme.is_dark { 0.72 } else { 0.45 }))
            .flex()
            .items_center()
            .justify_center()
            .child(card)
            .into_any_element()
    }
}
