use coolview_app::{AppLanguage, AppSource, InstalledApp, preview_uninstall_command};
use coolview_core::model::ProcessOrigin;
use coolview_view_logic::{avatar_initials, format_bytes};
use gpui_kit::{
    AnyElement, Context, FontWeight, Hsla, InteractiveElement, IntoElement, ParentElement, Render,
    SharedString, StatefulInteractiveElement, Styled, Window, div, hsla, img, px,
};

use crate::app_icons::resolve_process_icon;
use crate::i18n::t;
use crate::state::TelemetryEntity;
use crate::theme::{SHAPE_LG, SHAPE_MD, SHAPE_SM, SHAPE_XL, ThemePalette, mono_font_family};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AppSourceFilter {
    All,
    SystemPkg,
    Flatpak,
    Snap,
    AppImage,
}

impl AppSourceFilter {
    fn matches(self, source: AppSource) -> bool {
        match self {
            Self::All => true,
            Self::SystemPkg => matches!(
                source,
                AppSource::Apt | AppSource::Dnf | AppSource::Pacman | AppSource::LocalDesktop
            ),
            Self::Flatpak => matches!(source, AppSource::Flatpak),
            Self::Snap => matches!(source, AppSource::Snap),
            Self::AppImage => matches!(source, AppSource::AppImage),
        }
    }
}

/// Software & Uninstall Center ("软件管理") — native Linux desktop app inventory,
/// residual user-data scanner, and safe confirmation-gated uninstaller.
pub struct AppsView {
    telemetry: TelemetryEntity,
    search_query: String,
    source_filter: AppSourceFilter,
    sort_by_size: bool,
    selected_id: Option<String>,
    remove_residuals: bool,
    confirm_target: Option<InstalledApp>,
}

impl AppsView {
    pub fn new(telemetry: TelemetryEntity) -> Self {
        Self {
            telemetry,
            search_query: String::new(),
            source_filter: AppSourceFilter::All,
            sort_by_size: true,
            selected_id: None,
            remove_residuals: false,
            confirm_target: None,
        }
    }

    pub fn set_search(&mut self, query: String, cx: &mut Context<Self>) {
        self.search_query = query;
        cx.notify();
    }

    fn source_badge_spec(source: AppSource, theme: &ThemePalette) -> (&'static str, Hsla, Hsla) {
        match source {
            AppSource::Apt => ("APT", theme.cpu_blue, theme.cpu_blue_fill),
            AppSource::Dnf => ("DNF", theme.mem_violet, theme.mem_violet_fill),
            AppSource::Pacman => ("Pacman", theme.net_cyan, theme.net_cyan_fill),
            AppSource::Flatpak => ("Flatpak", theme.gpu_emerald, theme.gpu_emerald_fill),
            AppSource::Snap => ("Snap", theme.disk_amber, theme.disk_amber_fill),
            AppSource::AppImage => (
                "AppImage",
                theme.on_primary_container,
                theme.primary_container,
            ),
            AppSource::LocalDesktop => ("Desktop", theme.text_secondary, theme.surface_high),
        }
    }

    fn render_chip(
        label: impl Into<SharedString>,
        fg: Hsla,
        bg: Hsla,
        use_mono: bool,
    ) -> impl IntoElement {
        let mut chip = div()
            .px(px(8.0))
            .py(px(2.5))
            .rounded(px(SHAPE_SM))
            .bg(bg)
            .text_size(px(10.5))
            .font_weight(FontWeight::MEDIUM)
            .text_color(fg)
            .flex_shrink_0()
            .whitespace_nowrap();
        if use_mono {
            chip = chip.font_family(mono_font_family());
        }
        chip.child(label.into())
    }

    fn render_app_icon(app: &InstalledApp, size_px: f32, theme: &ThemePalette) -> AnyElement {
        let origin = ProcessOrigin::DesktopApp {
            app_id: app.id.clone(),
        };
        if let Some(path) = resolve_process_icon(&app.name, &app.package_name, &origin) {
            return div()
                .w(px(size_px))
                .h(px(size_px))
                .flex_shrink_0()
                .rounded(px((size_px * 0.24).clamp(5.0, 10.0)))
                .overflow_hidden()
                .flex()
                .items_center()
                .justify_center()
                .child(img(path).w(px(size_px)).h(px(size_px)))
                .into_any_element();
        }

        let radius = (size_px * 0.28).clamp(6.0, 11.0);
        let font_sz = (size_px * 0.42).clamp(10.0, 15.0);
        let initials = avatar_initials(&app.name);
        div()
            .w(px(size_px))
            .h(px(size_px))
            .flex_shrink_0()
            .rounded(px(radius))
            .bg(theme.avatar_color(&app.name))
            .flex()
            .items_center()
            .justify_center()
            .text_size(px(font_sz))
            .font_weight(FontWeight::SEMIBOLD)
            .text_color(hsla(0.0, 0.0, 1.0, 0.96))
            .child(SharedString::from(initials))
            .into_any_element()
    }

    fn render_filter_bar(
        &self,
        total_visible: usize,
        apps_loading: bool,
        lang: AppLanguage,
        theme: &ThemePalette,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let filters = [
            (AppSourceFilter::All, t(lang, "全部", "All")),
            (AppSourceFilter::SystemPkg, t(lang, "系统包", "System")),
            (AppSourceFilter::Flatpak, "Flatpak"),
            (AppSourceFilter::Snap, "Snap"),
            (AppSourceFilter::AppImage, "AppImage"),
        ];
        let current = self.source_filter;
        let sort_by_size = self.sort_by_size;
        let hover_bg = theme.surface_high;
        let refresh_hover = theme.surface_highest;

        let filter_chips = div()
            .flex()
            .flex_row()
            .flex_wrap()
            .items_center()
            .gap(px(6.0))
            .children(
                filters
                    .into_iter()
                    .enumerate()
                    .map(|(idx, (filter, label))| {
                        let active = current == filter;
                        let mut chip = div()
                            .id(("apps-source-chip", idx))
                            .px(px(10.0))
                            .py(px(5.0))
                            .rounded(px(SHAPE_SM))
                            .cursor_pointer()
                            .text_size(px(11.5))
                            .whitespace_nowrap()
                            .font_weight(if active {
                                FontWeight::SEMIBOLD
                            } else {
                                FontWeight::MEDIUM
                            })
                            .bg(if active {
                                theme.secondary_container
                            } else {
                                theme.surface_container
                            })
                            .text_color(if active {
                                theme.on_secondary_container
                            } else {
                                theme.text_secondary
                            })
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.source_filter = filter;
                                cx.notify();
                            }));
                        if !active {
                            chip = chip.hover(move |s| s.bg(hover_bg));
                        }
                        chip.child(if active {
                            format!("✓ {label}")
                        } else {
                            label.to_string()
                        })
                    }),
            );

        let sort_segmented = div()
            .flex()
            .flex_row()
            .items_center()
            .p(px(3.0))
            .rounded_full()
            .bg(theme.pill_track_bg)
            .gap(px(2.0))
            .child(
                div()
                    .id("apps-sort-size")
                    .px(px(11.0))
                    .py(px(4.0))
                    .rounded_full()
                    .cursor_pointer()
                    .text_size(px(11.0))
                    .whitespace_nowrap()
                    .font_weight(if sort_by_size {
                        FontWeight::SEMIBOLD
                    } else {
                        FontWeight::MEDIUM
                    })
                    .bg(if sort_by_size {
                        theme.primary_container
                    } else {
                        hsla(0.0, 0.0, 0.0, 0.0)
                    })
                    .text_color(if sort_by_size {
                        theme.on_primary_container
                    } else {
                        theme.text_secondary
                    })
                    .on_click(cx.listener(|this, _, _, cx| {
                        if !this.sort_by_size {
                            this.sort_by_size = true;
                            cx.notify();
                        }
                    }))
                    .child(t(lang, "按体积", "By Size")),
            )
            .child(
                div()
                    .id("apps-sort-name")
                    .px(px(11.0))
                    .py(px(4.0))
                    .rounded_full()
                    .cursor_pointer()
                    .text_size(px(11.0))
                    .whitespace_nowrap()
                    .font_weight(if !sort_by_size {
                        FontWeight::SEMIBOLD
                    } else {
                        FontWeight::MEDIUM
                    })
                    .bg(if !sort_by_size {
                        theme.primary_container
                    } else {
                        hsla(0.0, 0.0, 0.0, 0.0)
                    })
                    .text_color(if !sort_by_size {
                        theme.on_primary_container
                    } else {
                        theme.text_secondary
                    })
                    .on_click(cx.listener(|this, _, _, cx| {
                        if this.sort_by_size {
                            this.sort_by_size = false;
                            cx.notify();
                        }
                    }))
                    .child(t(lang, "按名称", "By Name")),
            );

        let refresh_btn = div()
            .id("apps-refresh-btn")
            .px(px(13.0))
            .py(px(5.5))
            .rounded_full()
            .bg(theme.secondary_container)
            .cursor_pointer()
            .text_size(px(11.5))
            .font_weight(FontWeight::SEMIBOLD)
            .text_color(theme.on_secondary_container)
            .whitespace_nowrap()
            .hover(move |s| s.bg(refresh_hover))
            .on_click(cx.listener(|this, _, _, cx| {
                this.telemetry.update(cx, |state, cx| {
                    state.clear_uninstall_result(cx);
                    state.refresh_apps_async(cx);
                });
            }))
            .child(if apps_loading {
                t(lang, "扫描中…", "Scanning…")
            } else {
                t(lang, "刷新", "Refresh")
            });

        div()
            .flex_shrink_0()
            .px(px(14.0))
            .py(px(10.0))
            .rounded(px(SHAPE_LG))
            .bg(theme.surface_container)
            .flex()
            .flex_row()
            .flex_wrap()
            .items_center()
            .justify_between()
            .gap(px(10.0))
            .child(
                div()
                    .flex()
                    .flex_row()
                    .flex_wrap()
                    .items_center()
                    .gap(px(10.0))
                    .child(
                        div()
                            .text_size(px(13.5))
                            .font_weight(FontWeight::BOLD)
                            .text_color(theme.text_primary)
                            .whitespace_nowrap()
                            .child(format!(
                                "{} ({total_visible})",
                                t(lang, "已安装应用", "Installed Apps")
                            )),
                    )
                    .child(filter_chips),
            )
            .child(
                div()
                    .flex()
                    .flex_row()
                    .flex_wrap()
                    .items_center()
                    .gap(px(8.0))
                    .child(sort_segmented)
                    .child(refresh_btn),
            )
    }

    fn render_app_list(
        &self,
        apps: &[InstalledApp],
        apps_loading: bool,
        cache_empty: bool,
        lang: AppLanguage,
        theme: &ThemePalette,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let hover_bg = theme.row_hover;
        let selected_bg = theme.row_selected;
        let selected_id = self.selected_id.clone();

        let body: AnyElement = if apps_loading && cache_empty {
            div()
                .id("apps-list-scroll")
                .flex_1()
                .min_h(px(180.0))
                .flex()
                .flex_col()
                .items_center()
                .justify_center()
                .gap(px(8.0))
                .child(
                    div()
                        .text_size(px(13.0))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(theme.text_primary)
                        .child(t(
                            lang,
                            "正在扫描已安装桌面应用…",
                            "Scanning installed desktop applications…",
                        )),
                )
                .child(
                    div()
                        .text_size(px(11.5))
                        .text_color(theme.text_muted)
                        .child(t(
                            lang,
                            "正在检索 APT / DNF / Pacman / Flatpak / Snap / AppImage 清单",
                            "Checking APT / DNF / Pacman / Flatpak / Snap / AppImage inventories",
                        )),
                )
                .into_any_element()
        } else if apps.is_empty() {
            div()
                .id("apps-list-scroll")
                .flex_1()
                .min_h(px(180.0))
                .flex()
                .items_center()
                .justify_center()
                .text_size(px(12.0))
                .text_color(theme.text_muted)
                .child(t(
                    lang,
                    "没有匹配当前筛选条件的应用",
                    "No applications match the current filter",
                ))
                .into_any_element()
        } else {
            div()
                .id("apps-list-scroll")
                .flex_1()
                .min_h_0()
                .overflow_y_scroll()
                .flex()
                .flex_col()
                .gap(px(2.0))
                .children(apps.iter().enumerate().map(|(idx, app)| {
                    let is_selected = selected_id.as_deref() == Some(app.id.as_str());
                    let (badge_label, badge_fg, badge_bg) =
                        Self::source_badge_spec(app.source, theme);
                    let size_label = if app.size_bytes > 0 {
                        format_bytes(app.size_bytes)
                    } else {
                        "—".to_string()
                    };
                    let subtitle = if app.version.trim().is_empty() {
                        app.package_name.clone()
                    } else if app.package_name.trim().is_empty()
                        || app.package_name.eq_ignore_ascii_case(&app.name)
                    {
                        app.version.clone()
                    } else {
                        format!("{} · {}", app.package_name, app.version)
                    };
                    let app_id = app.id.clone();

                    let mut row = div()
                        .id(("apps-row", idx))
                        .h(px(44.0))
                        .flex_shrink_0()
                        .px(px(10.0))
                        .rounded(px(10.0))
                        .cursor_pointer()
                        .flex()
                        .flex_row()
                        .items_center()
                        .justify_between()
                        .gap(px(10.0))
                        .on_click(cx.listener(move |this, _, _, cx| {
                            if this.selected_id.as_deref() != Some(app_id.as_str()) {
                                this.selected_id = Some(app_id.clone());
                                this.remove_residuals = false;
                                this.telemetry.update(cx, |state, cx| {
                                    state.clear_uninstall_result(cx);
                                });
                                cx.notify();
                            }
                        }));

                    if is_selected {
                        row = row.bg(selected_bg);
                    } else {
                        row = row.hover(move |s| s.bg(hover_bg));
                    }

                    let mut name_row = div()
                        .flex()
                        .flex_row()
                        .items_center()
                        .gap(px(6.0))
                        .min_w_0()
                        .child(
                            div()
                                .text_size(px(12.5))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(theme.text_primary)
                                .truncate()
                                .child(SharedString::from(app.name.clone())),
                        );
                    if app.is_protected {
                        name_row = name_row.child(
                            div()
                                .text_size(px(10.5))
                                .text_color(theme.text_muted)
                                .flex_shrink_0()
                                .child("🛡"),
                        );
                    }

                    row.child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .flex()
                            .flex_row()
                            .items_center()
                            .gap(px(10.0))
                            .child(Self::render_app_icon(app, 24.0, theme))
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .flex()
                                    .flex_col()
                                    .gap(px(1.5))
                                    .child(name_row)
                                    .child(
                                        div()
                                            .text_size(px(10.5))
                                            .text_color(theme.text_muted)
                                            .truncate()
                                            .child(SharedString::from(subtitle)),
                                    ),
                            ),
                    )
                    .child(
                        div()
                            .flex_shrink_0()
                            .flex()
                            .flex_row()
                            .items_center()
                            .gap(px(8.0))
                            .child(Self::render_chip(badge_label, badge_fg, badge_bg, false))
                            .child(
                                div()
                                    .w(px(72.0))
                                    .flex()
                                    .justify_end()
                                    .font_family(mono_font_family())
                                    .text_size(px(11.5))
                                    .font_weight(FontWeight::MEDIUM)
                                    .text_color(theme.text_secondary)
                                    .child(SharedString::from(size_label)),
                            ),
                    )
                }))
                .into_any_element()
        };

        div()
            .flex_1()
            .min_w_0()
            .min_h_0()
            .p(px(10.0))
            .rounded(px(SHAPE_LG))
            .bg(theme.surface_container)
            .flex()
            .flex_col()
            .child(body)
    }

    fn render_kv_row(
        label: &'static str,
        value: String,
        use_mono: bool,
        theme: &ThemePalette,
    ) -> impl IntoElement {
        let mut val_div = div()
            .min_w_0()
            .font_weight(FontWeight::MEDIUM)
            .text_color(theme.text_primary)
            .truncate();
        if use_mono {
            val_div = val_div.font_family(mono_font_family());
        }
        div()
            .flex()
            .flex_row()
            .items_center()
            .justify_between()
            .gap(px(10.0))
            .text_size(px(11.5))
            .child(
                div()
                    .text_color(theme.text_muted)
                    .flex_shrink_0()
                    .child(label),
            )
            .child(val_div.child(SharedString::from(value)))
    }

    #[allow(clippy::too_many_arguments)]
    fn render_studio_pane(
        &self,
        selected_app: Option<&InstalledApp>,
        last_result: Option<&coolview_app::UninstallResult>,
        apps_loading: bool,
        wide_layout: bool,
        lang: AppLanguage,
        theme: &ThemePalette,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let mut panel = div()
            .p(px(16.0))
            .rounded(px(SHAPE_LG))
            .bg(theme.surface_container)
            .flex()
            .flex_col()
            .gap(px(12.0));

        if wide_layout {
            panel = panel.w(px(356.0)).flex_shrink_0().h_full();
        } else {
            panel = panel.w_full().flex_shrink_0();
        }

        if let Some(res) = last_result {
            let (fg, bg, title, subtitle) = if res.success {
                let title = if lang.is_zh() {
                    format!("✓ 已卸载「{}」", res.app_name)
                } else {
                    format!("✓ Uninstalled \"{}\"", res.app_name)
                };
                let subtitle = if res.removed_residuals > 0 {
                    if lang.is_zh() {
                        format!(
                            "已同步清理 {} 项用户配置与缓存（释放 {}）",
                            res.removed_residuals,
                            format_bytes(res.removed_residual_bytes)
                        )
                    } else {
                        format!(
                            "Cleaned {} user config/cache item(s), freed {}",
                            res.removed_residuals,
                            format_bytes(res.removed_residual_bytes)
                        )
                    }
                } else {
                    t(
                        lang,
                        "应用本体已从系统移除",
                        "Application removed from system",
                    )
                    .to_string()
                };
                (
                    theme.status_healthy,
                    theme.status_healthy_bg,
                    title,
                    subtitle,
                )
            } else {
                let title = if lang.is_zh() {
                    format!("✕ 卸载「{}」失败", res.app_name)
                } else {
                    format!("✕ Failed to uninstall \"{}\"", res.app_name)
                };
                let trimmed_output = res.output.trim();
                let subtitle = if !trimmed_output.is_empty() {
                    trimmed_output
                        .lines()
                        .take(2)
                        .collect::<Vec<_>>()
                        .join("\n")
                } else {
                    t(
                        lang,
                        "请检查权限或包管理器状态",
                        "Check permissions or package manager status",
                    )
                    .to_string()
                };
                (theme.status_critical, theme.err_container, title, subtitle)
            };

            let dismiss_hover = theme.row_hover;

            panel = panel.child(
                div()
                    .p(px(10.0))
                    .rounded(px(SHAPE_MD))
                    .bg(bg)
                    .flex()
                    .flex_col()
                    .gap(px(4.0))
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
                                    .text_size(px(11.5))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(fg)
                                    .truncate()
                                    .child(SharedString::from(title)),
                            )
                            .child(
                                div()
                                    .id("apps-dismiss-uninstall-result")
                                    .flex_shrink_0()
                                    .px(px(5.0))
                                    .py(px(1.5))
                                    .rounded(px(SHAPE_SM))
                                    .cursor_pointer()
                                    .text_size(px(11.0))
                                    .font_weight(FontWeight::BOLD)
                                    .text_color(fg)
                                    .hover(move |s| s.bg(dismiss_hover))
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.telemetry.update(cx, |s, cx| {
                                            s.clear_uninstall_result(cx);
                                        });
                                    }))
                                    .child("✕"),
                            ),
                    )
                    .child(
                        div()
                            .text_size(px(10.5))
                            .text_color(fg)
                            .child(SharedString::from(subtitle)),
                    ),
            );
        }

        let Some(app) = selected_app else {
            return panel.child(
                div()
                    .flex_1()
                    .min_h(px(160.0))
                    .rounded(px(SHAPE_MD))
                    .bg(theme.stage_bg)
                    .p(px(16.0))
                    .flex()
                    .flex_col()
                    .items_center()
                    .justify_center()
                    .gap(px(6.0))
                    .child(
                        div()
                            .text_size(px(12.5))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(theme.text_secondary)
                            .child(t(lang, "应用详情工作台", "App Inspector Studio")),
                    )
                    .child(
                        div()
                            .text_size(px(11.5))
                            .text_color(theme.text_muted)
                            .child(t(
                                lang,
                                "在左侧选择一个应用以查看包信息、用户残留与安全卸载选项",
                                "Select an app from the list to inspect metadata, residual data, and uninstall options",
                            )),
                    ),
            );
        };

        let (badge_label, badge_fg, badge_bg) = Self::source_badge_spec(app.source, theme);
        let size_str = if app.size_bytes > 0 {
            format_bytes(app.size_bytes)
        } else {
            "—".to_string()
        };
        let version_str = if app.version.trim().is_empty() {
            "—".to_string()
        } else {
            app.version.clone()
        };
        let exec_str = app
            .exec_path
            .clone()
            .filter(|s| !s.trim().is_empty())
            .unwrap_or_else(|| "—".to_string());

        let residual_total_bytes: u64 = app.residuals.iter().map(|r| r.size_bytes).sum();
        let remove_residuals = self.remove_residuals;
        let toggle_hover = theme.row_hover;

        // Scrollable body inside the studio
        let mut scroll_body = div()
            .id("apps-studio-scroll")
            .flex_1()
            .min_h_0()
            .overflow_y_scroll()
            .flex()
            .flex_col()
            .gap(px(12.0))
            // App Hero Header
            .child(
                div()
                    .p(px(12.0))
                    .rounded(px(SHAPE_MD))
                    .bg(theme.stage_bg)
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap(px(12.0))
                    .child(Self::render_app_icon(app, 40.0, theme))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .flex()
                            .flex_col()
                            .gap(px(5.0))
                            .child(
                                div()
                                    .text_size(px(14.5))
                                    .font_weight(FontWeight::BOLD)
                                    .text_color(theme.text_primary)
                                    .truncate()
                                    .child(SharedString::from(app.name.clone())),
                            )
                            .child(
                                div()
                                    .flex()
                                    .flex_row()
                                    .flex_wrap()
                                    .items_center()
                                    .gap(px(6.0))
                                    .child(Self::render_chip(
                                        badge_label,
                                        badge_fg,
                                        badge_bg,
                                        false,
                                    ))
                                    .child(Self::render_chip(
                                        size_str.clone(),
                                        theme.text_secondary,
                                        theme.surface_high,
                                        true,
                                    )),
                            ),
                    ),
            )
            // Metadata KV block
            .child(
                div()
                    .p(px(12.0))
                    .rounded(px(SHAPE_MD))
                    .bg(theme.stage_bg)
                    .flex()
                    .flex_col()
                    .gap(px(7.0))
                    .child(Self::render_kv_row(
                        t(lang, "软件包名", "Package"),
                        app.package_name.clone(),
                        true,
                        theme,
                    ))
                    .child(Self::render_kv_row(
                        t(lang, "版本", "Version"),
                        version_str,
                        true,
                        theme,
                    ))
                    .child(Self::render_kv_row(
                        t(lang, "安装体积", "Installed Size"),
                        size_str,
                        true,
                        theme,
                    ))
                    .child(Self::render_kv_row(
                        t(lang, "可执行路径", "Exec Path"),
                        exec_str,
                        true,
                        theme,
                    )),
            );

        // Residual user files section
        let mut residuals_card = div()
            .p(px(12.0))
            .rounded(px(SHAPE_MD))
            .bg(theme.stage_bg)
            .flex()
            .flex_col()
            .gap(px(8.0))
            .child(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .justify_between()
                    .gap(px(8.0))
                    .child(
                        div()
                            .text_size(px(12.0))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(theme.text_primary)
                            .child(t(
                                lang,
                                "用户配置与缓存残留",
                                "User Config & Cache Residuals",
                            )),
                    )
                    .child(Self::render_chip(
                        if residual_total_bytes > 0 {
                            format_bytes(residual_total_bytes)
                        } else {
                            format!("{}", app.residuals.len())
                        },
                        theme.text_secondary,
                        theme.surface_high,
                        true,
                    )),
            );

        if app.residuals.is_empty() {
            residuals_card = residuals_card.child(
                div()
                    .text_size(px(11.0))
                    .text_color(theme.text_muted)
                    .child(t(
                        lang,
                        "未检测到关联的 ~/.config 或 ~/.cache 残留目录",
                        "No associated ~/.config or ~/.cache residual directories found",
                    )),
            );
        } else {
            let mut res_list = div().flex().flex_col().gap(px(5.0));
            for residual in &app.residuals {
                let path_text = residual.path.to_string_lossy().into_owned();
                let res_size = if residual.size_bytes > 0 {
                    format_bytes(residual.size_bytes)
                } else {
                    "—".to_string()
                };
                res_list = res_list.child(
                    div()
                        .px(px(8.0))
                        .py(px(5.0))
                        .rounded(px(SHAPE_SM))
                        .bg(theme.surface_container)
                        .flex()
                        .flex_row()
                        .items_center()
                        .justify_between()
                        .gap(px(8.0))
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .font_family(mono_font_family())
                                .text_size(px(10.5))
                                .text_color(theme.text_secondary)
                                .truncate()
                                .child(SharedString::from(path_text)),
                        )
                        .child(
                            div()
                                .flex_shrink_0()
                                .font_family(mono_font_family())
                                .text_size(px(10.5))
                                .text_color(theme.text_muted)
                                .child(SharedString::from(res_size)),
                        ),
                );
            }
            residuals_card = residuals_card.child(res_list);
        }

        // Clickable residual cleanup toggle checkbox
        residuals_card = residuals_card.child(
            div()
                .id("apps-remove-residuals-toggle")
                .px(px(8.0))
                .py(px(6.0))
                .rounded(px(SHAPE_SM))
                .cursor_pointer()
                .hover(move |s| s.bg(toggle_hover))
                .flex()
                .flex_row()
                .items_center()
                .gap(px(8.0))
                .on_click(cx.listener(|this, _, _, cx| {
                    this.remove_residuals = !this.remove_residuals;
                    cx.notify();
                }))
                .child(
                    div()
                        .w(px(16.0))
                        .h(px(16.0))
                        .flex_shrink_0()
                        .rounded(px(4.0))
                        .border_1()
                        .border_color(if remove_residuals {
                            theme.accent
                        } else {
                            theme.border_strong
                        })
                        .bg(if remove_residuals {
                            theme.primary_container
                        } else {
                            theme.surface_container
                        })
                        .flex()
                        .items_center()
                        .justify_center()
                        .text_size(px(10.5))
                        .font_weight(FontWeight::BOLD)
                        .text_color(theme.on_primary_container)
                        .child(if remove_residuals { "✓" } else { "" }),
                )
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .text_size(px(11.5))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(theme.text_primary)
                        .child(t(
                            lang,
                            "同时清理用户配置与缓存",
                            "Also remove user config & cache",
                        )),
                ),
        );

        scroll_body = scroll_body.child(residuals_card);

        // Footer CTA button
        let cta: AnyElement = if app.is_protected {
            div()
                .flex_shrink_0()
                .w_full()
                .px(px(16.0))
                .py(px(10.0))
                .rounded_full()
                .bg(theme.surface_high)
                .flex()
                .items_center()
                .justify_center()
                .text_size(px(12.0))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(theme.text_muted)
                .child(t(
                    lang,
                    "🛡 系统核心组件受保护",
                    "🛡 Protected System Component",
                ))
                .into_any_element()
        } else {
            let app_clone = app.clone();
            let err_hover = theme.status_critical_bg;
            div()
                .id("apps-uninstall-cta")
                .flex_shrink_0()
                .w_full()
                .px(px(16.0))
                .py(px(10.0))
                .rounded_full()
                .cursor_pointer()
                .bg(theme.err_container)
                .hover(move |s| s.bg(err_hover))
                .flex()
                .items_center()
                .justify_center()
                .text_size(px(12.5))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(theme.danger)
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.confirm_target = Some(app_clone.clone());
                    cx.notify();
                }))
                .child(if apps_loading {
                    t(lang, "正在执行操作…", "Operation in progress…")
                } else {
                    t(lang, "卸载应用", "Uninstall App")
                })
                .into_any_element()
        };

        panel.child(scroll_body).child(cta)
    }

    fn render_confirm_modal(
        &self,
        app: &InstalledApp,
        vw: f32,
        vh: f32,
        lang: AppLanguage,
        theme: &ThemePalette,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let modal_w = (vw - 48.0).clamp(380.0, 540.0);
        let modal_max_h = (vh - 64.0).max(280.0);
        let remove_residuals = self.remove_residuals;
        let cmd_preview = preview_uninstall_command(app, remove_residuals);
        let (badge_label, badge_fg, badge_bg) = Self::source_badge_spec(app.source, theme);
        let app_confirm = app.clone();
        let cancel_hover = theme.surface_highest;

        let mut modal_card = div()
            .id("apps-confirm-modal-card")
            .relative()
            .w(px(modal_w))
            .max_h(px(modal_max_h))
            .rounded(px(SHAPE_XL))
            .bg(theme.surface_high)
            .border_1()
            .border_color(theme.border_subtle)
            .shadow_lg()
            .p(px(22.0))
            .flex()
            .flex_col()
            .gap(px(14.0))
            .on_click(|_ev, _window, cx| {
                cx.stop_propagation();
            })
            // Header
            .child(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap(px(12.0))
                    .child(Self::render_app_icon(app, 36.0, theme))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .flex()
                            .flex_col()
                            .gap(px(3.0))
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
                                            .truncate()
                                            .child(SharedString::from(format!(
                                                "{} {}",
                                                t(lang, "确认卸载", "Confirm Uninstall"),
                                                app.name
                                            ))),
                                    )
                                    .child(Self::render_chip(badge_label, badge_fg, badge_bg, false)),
                            )
                            .child(
                                div()
                                    .text_size(px(11.5))
                                    .text_color(theme.text_secondary)
                                    .child(t(
                                        lang,
                                        "系统将通过原生包管理器执行以下卸载命令（可能需要 Polkit 授权）：",
                                        "The following native uninstall command will be executed (Polkit auth may be required):",
                                    )),
                            ),
                    ),
            )
            // Command preview
            .child(
                div()
                    .p(px(12.0))
                    .rounded(px(SHAPE_MD))
                    .bg(theme.stage_bg)
                    .flex()
                    .flex_col()
                    .gap(px(4.0))
                    .child(
                        div()
                            .text_size(px(10.5))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(theme.text_muted)
                            .child(t(lang, "执行命令预览", "Command Preview")),
                    )
                    .child(
                        div()
                            .font_family(mono_font_family())
                            .text_size(px(11.5))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(theme.accent)
                            .child(SharedString::from(cmd_preview)),
                    ),
            );

        // Optional residual paths preview
        if remove_residuals && !app.residuals.is_empty() {
            let mut res_items = div()
                .id("apps-modal-residuals-scroll")
                .max_h(px(140.0))
                .overflow_y_scroll()
                .flex()
                .flex_col()
                .gap(px(4.0));

            for r in &app.residuals {
                let path_str = r.path.to_string_lossy().into_owned();
                let sz = if r.size_bytes > 0 {
                    format_bytes(r.size_bytes)
                } else {
                    "—".to_string()
                };
                res_items = res_items.child(
                    div()
                        .flex()
                        .flex_row()
                        .items_center()
                        .justify_between()
                        .gap(px(8.0))
                        .font_family(mono_font_family())
                        .text_size(px(10.5))
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .text_color(theme.text_secondary)
                                .truncate()
                                .child(SharedString::from(path_str)),
                        )
                        .child(
                            div()
                                .flex_shrink_0()
                                .text_color(theme.danger)
                                .child(SharedString::from(sz)),
                        ),
                );
            }

            modal_card = modal_card.child(
                div()
                    .p(px(12.0))
                    .rounded(px(SHAPE_MD))
                    .bg(theme.stage_bg)
                    .flex()
                    .flex_col()
                    .gap(px(6.0))
                    .child(
                        div()
                            .text_size(px(11.0))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(theme.danger)
                            .child(format!(
                                "{} ({})",
                                t(
                                    lang,
                                    "同时删除以下用户残留目录",
                                    "User residual paths to be removed",
                                ),
                                app.residuals.len()
                            )),
                    )
                    .child(res_items),
            );
        }

        // Action Buttons
        modal_card = modal_card.child(
            div()
                .pt(px(4.0))
                .flex()
                .flex_row()
                .items_center()
                .justify_end()
                .gap(px(10.0))
                .child(
                    div()
                        .id("apps-confirm-cancel")
                        .px(px(18.0))
                        .py(px(8.5))
                        .rounded_full()
                        .cursor_pointer()
                        .bg(theme.surface_container)
                        .hover(move |s| s.bg(cancel_hover))
                        .text_size(px(12.0))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(theme.text_secondary)
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.confirm_target = None;
                            cx.notify();
                        }))
                        .child(t(lang, "取消", "Cancel")),
                )
                .child(
                    div()
                        .id("apps-confirm-execute")
                        .px(px(18.0))
                        .py(px(8.5))
                        .rounded_full()
                        .cursor_pointer()
                        .bg(theme.err_container)
                        .text_size(px(12.0))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(theme.danger)
                        .on_click(cx.listener(move |this, _, _, cx| {
                            let target = app_confirm.clone();
                            let purge = this.remove_residuals;
                            this.confirm_target = None;
                            this.telemetry.update(cx, |state, cx| {
                                state.uninstall_app_async(target, purge, cx);
                            });
                            cx.notify();
                        }))
                        .child(t(lang, "确认卸载", "Confirm Uninstall")),
                ),
        );

        div()
            .id("apps-confirm-modal-backdrop")
            .absolute()
            .inset_0()
            .bg(hsla(0.0, 0.0, 0.0, 0.52))
            .flex()
            .items_center()
            .justify_center()
            .p(px(20.0))
            .on_click(cx.listener(|this, _, _, cx| {
                this.confirm_target = None;
                cx.notify();
            }))
            .child(modal_card)
    }
}

impl Render for AppsView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let viewport = window.viewport_size();
        let vw: f32 = viewport.width.into();
        let vh: f32 = viewport.height.into();
        let wide_layout = vw >= 1080.0;

        let (theme, lang, apps_cache, apps_loading, last_result) = {
            let state = self.telemetry.read(cx);
            (
                ThemePalette::from_dark(state.dark_mode),
                state.resolved_language,
                state.apps_cache.clone(),
                state.apps_loading,
                state.last_uninstall_result.clone(),
            )
        };

        let query = self.search_query.trim().to_ascii_lowercase();
        let mut visible_apps: Vec<InstalledApp> = apps_cache
            .iter()
            .filter(|app| self.source_filter.matches(app.source))
            .filter(|app| {
                if query.is_empty() {
                    return true;
                }
                app.name.to_ascii_lowercase().contains(&query)
                    || app.package_name.to_ascii_lowercase().contains(&query)
                    || app.id.to_ascii_lowercase().contains(&query)
            })
            .cloned()
            .collect();

        if self.sort_by_size {
            visible_apps.sort_by(|a, b| {
                b.size_bytes.cmp(&a.size_bytes).then_with(|| {
                    a.name
                        .to_ascii_lowercase()
                        .cmp(&b.name.to_ascii_lowercase())
                })
            });
        } else {
            visible_apps.sort_by(|a, b| {
                a.name
                    .to_ascii_lowercase()
                    .cmp(&b.name.to_ascii_lowercase())
                    .then_with(|| b.size_bytes.cmp(&a.size_bytes))
            });
        }

        let selected_app = self
            .selected_id
            .as_deref()
            .and_then(|id| apps_cache.iter().find(|a| a.id == id));

        let filter_bar = self.render_filter_bar(visible_apps.len(), apps_loading, lang, &theme, cx);
        let list_pane = self.render_app_list(
            &visible_apps,
            apps_loading,
            apps_cache.is_empty(),
            lang,
            &theme,
            cx,
        );
        let studio_pane = self.render_studio_pane(
            selected_app,
            last_result.as_ref(),
            apps_loading,
            wide_layout,
            lang,
            &theme,
            cx,
        );

        let content_area: AnyElement = if wide_layout {
            div()
                .flex_1()
                .min_h_0()
                .flex()
                .flex_row()
                .gap(px(14.0))
                .child(list_pane)
                .child(studio_pane)
                .into_any_element()
        } else {
            div()
                .id("apps-compact-scroll")
                .flex_1()
                .min_h_0()
                .overflow_y_scroll()
                .flex()
                .flex_col()
                .gap(px(14.0))
                .child(div().h(px(360.0)).flex().flex_col().child(list_pane))
                .child(studio_pane)
                .into_any_element()
        };

        let mut root = div()
            .relative()
            .size_full()
            .p(px(16.0))
            .flex()
            .flex_col()
            .gap(px(14.0))
            .child(filter_bar)
            .child(content_area);

        if let Some(target) = self.confirm_target.clone() {
            root = root.child(self.render_confirm_modal(&target, vw, vh, lang, &theme, cx));
        }

        root
    }
}
