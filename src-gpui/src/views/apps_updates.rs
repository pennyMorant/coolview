use std::path::PathBuf;
use std::time::{SystemTime, UNIX_EPOCH};

use coolview_app::{ActivePage, AppLanguage};
use coolview_core::model::ProcessOrigin;
use coolview_market::{
    GitHubRateLimit, MarketTask, TaskKind, TaskPhase, ThirdPartySoftwareItem, ThirdPartySource,
    ThirdPartyUpdateReport, ThirdPartyUpdateStatus, TrackedTargetKind, format_size_human,
};
use coolview_view_logic::avatar_initials;
use gpui_kit::{
    AnyElement, ClipboardItem, Context, FontWeight, Hsla, InteractiveElement, IntoElement,
    KeyDownEvent, ParentElement, SharedString, StatefulInteractiveElement, Styled,
    assets::IconName, component::input::Input, div, img, prelude::FluentBuilder, px,
};

use super::{AppCenterTab, AppsView, ThirdPartySourceFilter};
use crate::app_icons::resolve_process_icon;
use crate::i18n::t;
use crate::theme::{SHAPE_LG, SHAPE_MD, SHAPE_SM, SHAPE_XS, ThemePalette, mono_font_family};
use crate::widgets::macos_chrome::{
    inset_grouped_list, kpi_stat_pill, section_header_row, segmented_pill_track, tonal_card,
};

impl AppsView {
    pub(super) fn render_third_party_icon(
        item: &ThirdPartySoftwareItem,
        size_px: f32,
        theme: &ThemePalette,
    ) -> AnyElement {
        let lookup_key = item
            .managed_app_id
            .as_deref()
            .or(item.package_name.as_deref())
            .unwrap_or(&item.name);

        let resolved_path = crate::market_icons::resolve_or_fetch_market_icon(
            lookup_key, None, &item.name, lookup_key,
        )
        .or_else(|| {
            let origin = ProcessOrigin::DesktopApp {
                app_id: lookup_key.to_string(),
            };
            resolve_process_icon(&item.name, lookup_key, &origin)
        });

        let radius = (size_px * 0.24).clamp(6.0, 11.0);
        if let Some(path) = resolved_path {
            return div()
                .w(px(size_px))
                .h(px(size_px))
                .flex_shrink_0()
                .rounded(px(radius))
                .bg(theme.surface_lowest)
                .border_1()
                .border_color(theme.border_subtle)
                .overflow_hidden()
                .flex()
                .items_center()
                .justify_center()
                .child(img(path).w(px(size_px)).h(px(size_px)))
                .into_any_element();
        }

        let font_sz = (size_px * 0.42).clamp(10.0, 15.0);
        let initials = avatar_initials(&item.name);
        div()
            .w(px(size_px))
            .h(px(size_px))
            .flex_shrink_0()
            .rounded(px(radius))
            .bg(theme.avatar_color(&item.name))
            .border_1()
            .border_color(theme.border_subtle)
            .flex()
            .items_center()
            .justify_center()
            .text_size(px(font_sz))
            .font_weight(FontWeight::SEMIBOLD)
            .text_color(theme.on_saturated)
            .child(SharedString::from(initials))
            .into_any_element()
    }

    pub(super) fn third_party_source_badge_colors(
        source: ThirdPartySource,
        theme: &ThemePalette,
    ) -> (Hsla, Hsla) {
        match source {
            ThirdPartySource::ManagedAppImage | ThirdPartySource::OfficialDirectory => {
                (theme.gpu_emerald_fill, theme.gpu_emerald)
            }
            ThirdPartySource::LocalAppImage | ThirdPartySource::VendorPackage => {
                (theme.cpu_blue_fill, theme.cpu_blue)
            }
            ThirdPartySource::SideloadedDeb
            | ThirdPartySource::SideloadedRpm
            | ThirdPartySource::ArchForeign => (theme.mem_violet_fill, theme.mem_violet),
            ThirdPartySource::LocalCliBinary | ThirdPartySource::CargoTool => {
                (theme.disk_amber_fill, theme.disk_amber)
            }
            ThirdPartySource::ManualTracked => (theme.accent.opacity(0.14), theme.accent),
        }
    }

    pub(super) fn third_party_matches_query(
        item: &ThirdPartySoftwareItem,
        query_lower: &str,
        is_zh: bool,
    ) -> bool {
        if query_lower.is_empty() {
            return true;
        }
        item.name.to_ascii_lowercase().contains(query_lower)
            || item
                .github_repo
                .as_deref()
                .is_some_and(|r| r.to_ascii_lowercase().contains(query_lower))
            || item
                .package_name
                .as_deref()
                .is_some_and(|p| p.to_ascii_lowercase().contains(query_lower))
            || item.local_path.as_ref().is_some_and(|p| {
                p.to_string_lossy()
                    .to_ascii_lowercase()
                    .contains(query_lower)
            })
            || item
                .source
                .badge(is_zh)
                .to_ascii_lowercase()
                .contains(query_lower)
            || item
                .provider_badge
                .as_deref()
                .is_some_and(|b| b.to_ascii_lowercase().contains(query_lower))
    }

    fn third_party_matches_source_filter(
        source: ThirdPartySource,
        filter: ThirdPartySourceFilter,
    ) -> bool {
        match filter {
            ThirdPartySourceFilter::All => true,
            ThirdPartySourceFilter::OfficialPkg => matches!(
                source,
                ThirdPartySource::OfficialDirectory | ThirdPartySource::VendorPackage
            ),
            ThirdPartySourceFilter::AppImage => matches!(
                source,
                ThirdPartySource::ManagedAppImage | ThirdPartySource::LocalAppImage
            ),
            ThirdPartySourceFilter::Sideloaded => matches!(
                source,
                ThirdPartySource::SideloadedDeb
                    | ThirdPartySource::SideloadedRpm
                    | ThirdPartySource::ArchForeign
            ),
            ThirdPartySourceFilter::Toolchains => matches!(
                source,
                ThirdPartySource::LocalCliBinary | ThirdPartySource::CargoTool
            ),
            ThirdPartySourceFilter::Manual => matches!(source, ThirdPartySource::ManualTracked),
        }
    }

    /// Lightweight structured Markdown renderer for GitHub Release Notes summaries.
    fn render_release_notes_markdown(notes: &str, theme: &ThemePalette) -> AnyElement {
        let mut container = div()
            .w_full()
            .p(px(10.0))
            .rounded(px(SHAPE_SM))
            .bg(theme.surface_low)
            .border_1()
            .border_color(
                theme
                    .border_subtle
                    .opacity(if theme.is_dark { 0.62 } else { 1.0 }),
            )
            .flex()
            .flex_col()
            .gap(px(4.5));

        for raw_line in notes.lines() {
            let trimmed = raw_line.trim();
            if trimmed.is_empty() {
                continue;
            }
            if let Some(heading) = trimmed
                .strip_prefix("### ")
                .or_else(|| trimmed.strip_prefix("## "))
                .or_else(|| trimmed.strip_prefix("# "))
            {
                let clean = heading.trim().replace("**", "");
                container = container.child(
                    div()
                        .pt(px(2.0))
                        .text_size(px(11.5))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(theme.text_primary)
                        .child(SharedString::from(clean)),
                );
            } else if let Some(bullet) = trimmed
                .strip_prefix("- ")
                .or_else(|| trimmed.strip_prefix("* "))
                .or_else(|| trimmed.strip_prefix("• "))
            {
                let clean = bullet.trim().replace("**", "");
                container = container.child(
                    div()
                        .flex()
                        .flex_row()
                        .items_start()
                        .gap(px(6.0))
                        .child(
                            div()
                                .mt(px(5.5))
                                .w(px(4.0))
                                .h(px(4.0))
                                .flex_shrink_0()
                                .rounded_full()
                                .bg(theme.accent.opacity(0.8)),
                        )
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .text_size(px(11.5))
                                .text_color(theme.text_secondary)
                                .child(SharedString::from(clean)),
                        ),
                );
            } else {
                let clean = trimmed.replace("**", "");
                container = container.child(
                    div()
                        .text_size(px(11.5))
                        .text_color(theme.text_secondary)
                        .child(SharedString::from(clean)),
                );
            }
        }

        container.into_any_element()
    }

    pub(super) fn submit_track_modal(&mut self, cx: &mut Context<Self>) {
        let repo = self.track_repo_input.read(cx).value().trim().to_string();
        let raw_path = self.track_path_input.read(cx).value().trim().to_string();
        let local_path = if raw_path.is_empty() {
            None
        } else {
            Some(PathBuf::from(raw_path))
        };
        let kind = Some(self.track_target_kind);
        let include_prerelease = self.track_include_prerelease;
        let res = self.telemetry.update(cx, |s, cx| {
            s.add_tracked_github_repo_with_options(
                repo,
                local_path,
                kind,
                include_prerelease,
                None,
                cx,
            )
        });
        match res {
            Ok(_) => {
                self.track_modal_open = false;
                self.track_modal_error = None;
            }
            Err(err) => {
                self.track_modal_error = Some(err);
            }
        }
        cx.notify();
    }

    pub(super) fn submit_bind_modal(
        &mut self,
        target: ThirdPartySoftwareItem,
        cx: &mut Context<Self>,
    ) {
        let repo = self.bind_repo_input.read(cx).value().trim().to_string();
        let res = self.telemetry.update(cx, |s, cx| {
            let r = s.bind_repo_to_third_party_item(target, repo, cx);
            if let Ok(ref rec) = r {
                s.show_toast(
                    format!("Bound {} → {}", rec.name, rec.github_repo),
                    false,
                    cx,
                );
            }
            r
        });
        match res {
            Ok(_) => {
                self.bind_target = None;
                self.bind_modal_error = None;
            }
            Err(err) => {
                self.bind_modal_error = Some(err);
            }
        }
        cx.notify();
    }

    fn submit_local_pkg_modal(&mut self, target: ThirdPartySoftwareItem, cx: &mut Context<Self>) {
        let raw = self.local_pkg_path_input.read(cx).value().to_string();
        let res = self
            .telemetry
            .update(cx, |s, cx| s.start_local_package_upgrade(target, raw, cx));
        match res {
            Ok(()) => {
                self.local_pkg_target = None;
                self.local_pkg_modal_error = None;
                self.active_tab = AppCenterTab::Tasks;
            }
            Err(err) => {
                self.local_pkg_modal_error = Some(err);
            }
        }
        cx.notify();
    }

    #[allow(clippy::too_many_arguments)]
    pub(super) fn render_updates_tab(
        &self,
        report: Option<&ThirdPartyUpdateReport>,
        scanning: bool,
        include_toolchains: bool,
        error: Option<&str>,
        market_tasks: &[MarketTask],
        lang: AppLanguage,
        theme: &ThemePalette,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let is_zh = lang == AppLanguage::ZhCn;
        let query_lower = self.search_query.trim().to_ascii_lowercase();
        let source_filter = self.updates_source_filter;
        let now_unix = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_secs())
            .unwrap_or(0);

        let tracked_count = report.map(|r| r.tracked_count()).unwrap_or(0);
        let updatable_count = report.map(|r| r.updatable_count()).unwrap_or(0);
        let rate_limit: Option<&GitHubRateLimit> = report.and_then(|r| r.rate_limit.as_ref());
        let last_scanned_label = report
            .filter(|r| r.scanned_at_unix > 0)
            .map(|r| Self::format_relative_time(r.scanned_at_unix, now_unix, lang));

        let mut updatable_items: Vec<ThirdPartySoftwareItem> = Vec::new();
        let mut unbound_items: Vec<ThirdPartySoftwareItem> = Vec::new();
        let mut up_to_date_items: Vec<ThirdPartySoftwareItem> = Vec::new();
        let mut other_tracked_items: Vec<ThirdPartySoftwareItem> = Vec::new();

        if let Some(r) = report {
            for item in &r.items {
                if !Self::third_party_matches_source_filter(item.source, source_filter)
                    || !Self::third_party_matches_query(item, &query_lower, is_zh)
                {
                    continue;
                }
                match &item.status {
                    ThirdPartyUpdateStatus::UpdateAvailable
                    | ThirdPartyUpdateStatus::NoCompatibleAsset => {
                        updatable_items.push(item.clone())
                    }
                    ThirdPartyUpdateStatus::Unbound => unbound_items.push(item.clone()),
                    ThirdPartyUpdateStatus::UpToDate => up_to_date_items.push(item.clone()),
                    ThirdPartyUpdateStatus::CheckFailed(_) => {
                        other_tracked_items.push(item.clone())
                    }
                }
            }
        }

        let auto_updatable_items: Vec<ThirdPartySoftwareItem> = updatable_items
            .iter()
            .filter(|item| item.can_auto_update)
            .cloned()
            .collect();

        let all_auto_ids: Vec<String> = auto_updatable_items.iter().map(|i| i.id.clone()).collect();
        let all_auto_selected = !all_auto_ids.is_empty()
            && all_auto_ids
                .iter()
                .all(|id| self.selected_update_ids.contains(id));

        let selected_batch_items: Vec<ThirdPartySoftwareItem> =
            if self.selected_update_ids.is_empty() {
                auto_updatable_items.clone()
            } else {
                auto_updatable_items
                    .iter()
                    .filter(|item| self.selected_update_ids.contains(&item.id))
                    .cloned()
                    .collect()
            };

        let is_dark = theme.is_dark;
        let btn_hover_bg = theme.surface_highest;
        let btn_hover_border = theme.border_strong;
        let btn_hover_fg = theme.text_primary;
        let accent_hover_bg = theme.accent.opacity(0.88);
        let row_hover_bg = theme.row_hover;
        let danger_hover_bg = theme.status_critical.opacity(0.18);
        let warn_hover_bg = theme.status_warning.opacity(0.18);

        let quota_value = match rate_limit {
            Some(rl) => format!("{} / {}", rl.remaining, rl.limit),
            None => t(lang, "未查询", "—").to_string(),
        };
        let quota_low = rate_limit.is_some_and(|rl| rl.remaining <= 10);

        let filter_pills = [
            (ThirdPartySourceFilter::All, t(lang, "全部", "All")),
            (
                ThirdPartySourceFilter::OfficialPkg,
                t(lang, "官方包/目录", "Official Pkg"),
            ),
            (ThirdPartySourceFilter::AppImage, "AppImage"),
            (
                ThirdPartySourceFilter::Sideloaded,
                t(lang, "侧载包", "Sideloaded"),
            ),
            (
                ThirdPartySourceFilter::Toolchains,
                t(lang, "CLI / Cargo", "CLI / Cargo"),
            ),
            (
                ThirdPartySourceFilter::Manual,
                t(lang, "手动追踪", "Manual"),
            ),
        ];

        // ── Top Summary & Controls Header ──
        let header_bar = tonal_card(theme)
            .p(px(14.0))
            .flex()
            .flex_col()
            .gap(px(10.0))
            .child(
                div()
                    .w_full()
                    .flex()
                    .flex_row()
                    .items_start()
                    .justify_between()
                    .flex_wrap()
                    .gap(px(12.0))
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap(px(6.0))
                            .child(
                                div()
                                    .flex()
                                    .flex_row()
                                    .items_center()
                                    .gap(px(8.0))
                                    .child(
                                        div()
                                            .w(px(26.0))
                                            .h(px(26.0))
                                            .rounded(px(SHAPE_SM))
                                            .bg(theme.accent.opacity(0.14))
                                            .flex()
                                            .items_center()
                                            .justify_center()
                                            .child(Self::render_icon(
                                                IconName::RefreshCw,
                                                14.0,
                                                theme.accent,
                                            )),
                                    )
                                    .child(section_header_row(
                                        t(
                                            lang,
                                            "第三方 / GitHub 软件更新中心",
                                            "Third-Party & GitHub Updates",
                                        ),
                                        None,
                                        theme,
                                    ))
                                    .when_some(last_scanned_label, |el, rel| {
                                        el.child(
                                            div()
                                                .px(px(7.0))
                                                .py(px(2.0))
                                                .rounded_full()
                                                .bg(theme.surface_high)
                                                .flex()
                                                .flex_row()
                                                .items_center()
                                                .gap(px(4.0))
                                                .text_size(px(10.5))
                                                .text_color(theme.text_muted)
                                                .child(Self::render_icon(
                                                    IconName::Clock,
                                                    10.0,
                                                    theme.text_muted,
                                                ))
                                                .child(SharedString::from(format!(
                                                    "{} {}",
                                                    t(lang, "上次检查", "Checked"),
                                                    rel
                                                ))),
                                        )
                                    }),
                            )
                            .child(
                                // KPI stat pills (tabular monospace numerals)
                                div()
                                    .flex()
                                    .flex_row()
                                    .items_center()
                                    .flex_wrap()
                                    .gap(px(8.0))
                                    .child(kpi_stat_pill(
                                        t(lang, "已追踪", "Tracked"),
                                        format!("{tracked_count}"),
                                        theme.text_muted,
                                        theme.text_primary,
                                        theme.surface_low,
                                        theme.border_subtle.opacity(0.75),
                                    ))
                                    .child(kpi_stat_pill(
                                        t(lang, "可更新", "Updates"),
                                        format!("{updatable_count}"),
                                        if updatable_count > 0 {
                                            theme.status_warning
                                        } else {
                                            theme.text_muted
                                        },
                                        if updatable_count > 0 {
                                            theme.status_warning
                                        } else {
                                            theme.text_primary
                                        },
                                        if updatable_count > 0 {
                                            theme.status_warning_bg
                                        } else {
                                            theme.surface_low
                                        },
                                        if updatable_count > 0 {
                                            theme.status_warning.opacity(0.35)
                                        } else {
                                            theme.border_subtle.opacity(0.75)
                                        },
                                    ))
                                    .child(kpi_stat_pill(
                                        "GitHub API",
                                        quota_value,
                                        theme.text_muted,
                                        if quota_low {
                                            theme.status_warning
                                        } else {
                                            theme.text_secondary
                                        },
                                        if quota_low {
                                            theme.status_warning_bg
                                        } else {
                                            theme.surface_low
                                        },
                                        if quota_low {
                                            theme.status_warning.opacity(0.35)
                                        } else {
                                            theme.border_subtle.opacity(0.75)
                                        },
                                    ))
                                    .when(quota_low, |el| {
                                        let warn_border = theme.status_warning;
                                        el.child(
                                            div()
                                                .id("upd-configure-token-cta")
                                                .px(px(8.0))
                                                .py(px(4.0))
                                                .rounded(px(SHAPE_SM))
                                                .bg(theme.status_warning_bg)
                                                .border_1()
                                                .border_color(theme.status_warning.opacity(0.45))
                                                .cursor_pointer()
                                                .hover(move |s| s.border_color(warn_border))
                                                .text_size(px(10.5))
                                                .font_weight(FontWeight::SEMIBOLD)
                                                .text_color(theme.status_warning)
                                                .child(t(
                                                    lang,
                                                    "配置 Token →",
                                                    "Configure Token →",
                                                ))
                                                .on_click(cx.listener(|this, _, _, cx| {
                                                    this.telemetry.update(cx, |s, cx| {
                                                        s.set_active_page(ActivePage::Settings, cx);
                                                    });
                                                })),
                                        )
                                    }),
                            ),
                    )
                    .child(
                        // Action buttons
                        div()
                            .flex()
                            .flex_row()
                            .items_center()
                            .flex_wrap()
                            .gap(px(7.0))
                            .child(
                                div()
                                    .id("upd-toggle-toolchains")
                                    .px(px(9.0))
                                    .py(px(5.5))
                                    .rounded(px(SHAPE_SM))
                                    .bg(if include_toolchains {
                                        theme.accent.opacity(0.14)
                                    } else {
                                        theme.surface_high
                                    })
                                    .border_1()
                                    .border_color(if include_toolchains {
                                        theme.accent.opacity(0.45)
                                    } else {
                                        theme.border_subtle
                                    })
                                    .cursor_pointer()
                                    .hover(move |s| {
                                        s.border_color(btn_hover_border)
                                            .bg(if include_toolchains {
                                                theme.accent.opacity(0.20)
                                            } else {
                                                btn_hover_bg
                                            })
                                    })
                                    .flex()
                                    .flex_row()
                                    .items_center()
                                    .gap(px(5.0))
                                    .text_size(px(11.5))
                                    .font_weight(FontWeight::MEDIUM)
                                    .text_color(if include_toolchains {
                                        theme.accent
                                    } else {
                                        theme.text_secondary
                                    })
                                    .child(Self::render_icon(
                                        if include_toolchains {
                                            IconName::Check
                                        } else {
                                            IconName::Terminal
                                        },
                                        12.0,
                                        if include_toolchains {
                                            theme.accent
                                        } else {
                                            theme.text_muted
                                        },
                                    ))
                                    .child(t(lang, "工具链 (Cargo/CLI)", "Toolchains (Cargo/CLI)"))
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.telemetry.update(cx, |s, cx| {
                                            s.set_third_party_include_toolchains(
                                                !include_toolchains,
                                                cx,
                                            );
                                        });
                                    })),
                            )
                            .child(
                                div()
                                    .id("upd-export-json-btn")
                                    .px(px(9.0))
                                    .py(px(5.5))
                                    .rounded(px(SHAPE_SM))
                                    .bg(theme.surface_high)
                                    .border_1()
                                    .border_color(theme.border_subtle)
                                    .cursor_pointer()
                                    .hover(move |s| {
                                        s.bg(btn_hover_bg)
                                            .border_color(btn_hover_border)
                                            .text_color(btn_hover_fg)
                                    })
                                    .flex()
                                    .flex_row()
                                    .items_center()
                                    .gap(px(4.0))
                                    .text_size(px(11.5))
                                    .font_weight(FontWeight::MEDIUM)
                                    .text_color(theme.text_secondary)
                                    .child(Self::render_icon(
                                        IconName::Copy,
                                        11.0,
                                        theme.text_muted,
                                    ))
                                    .child(t(lang, "导出", "Export"))
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        let res = this.telemetry.update(cx, |s, cx| {
                                            s.export_tracked_third_party_json(cx)
                                        });
                                        match res {
                                            Ok(json) => {
                                                cx.write_to_clipboard(ClipboardItem::new_string(
                                                    json,
                                                ));
                                            }
                                            Err(err) => {
                                                this.telemetry.update(cx, |s, cx| {
                                                    s.show_toast(err, true, cx);
                                                });
                                            }
                                        }
                                    })),
                            )
                            .child(
                                div()
                                    .id("upd-import-json-btn")
                                    .px(px(9.0))
                                    .py(px(5.5))
                                    .rounded(px(SHAPE_SM))
                                    .bg(theme.surface_high)
                                    .border_1()
                                    .border_color(theme.border_subtle)
                                    .cursor_pointer()
                                    .hover(move |s| {
                                        s.bg(btn_hover_bg)
                                            .border_color(btn_hover_border)
                                            .text_color(btn_hover_fg)
                                    })
                                    .text_size(px(11.5))
                                    .font_weight(FontWeight::MEDIUM)
                                    .text_color(theme.text_secondary)
                                    .child(t(lang, "剪贴板导入", "Import JSON"))
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        let clip = cx
                                            .read_from_clipboard()
                                            .and_then(|c| c.text().map(|t| t.to_string()));
                                        match clip {
                                            Some(raw) if !raw.trim().is_empty() => {
                                                this.telemetry.update(cx, |s, cx| {
                                                    let res =
                                                        s.import_tracked_third_party_json(raw, cx);
                                                    if let Err(err) = res {
                                                        s.show_toast(err, true, cx);
                                                    }
                                                });
                                            }
                                            _ => {
                                                this.telemetry.update(cx, |s, cx| {
                                                    s.show_toast(
                                                        t(
                                                            lang,
                                                            "剪贴板为空，请先复制导出的 JSON",
                                                            "Clipboard is empty — copy tracked JSON first",
                                                        ),
                                                        true,
                                                        cx,
                                                    );
                                                });
                                            }
                                        }
                                    })),
                            )
                            .child(
                                div()
                                    .id("upd-scan-btn")
                                    .px(px(10.0))
                                    .py(px(5.5))
                                    .rounded(px(SHAPE_SM))
                                    .bg(theme.surface_high)
                                    .border_1()
                                    .border_color(theme.border_subtle)
                                    .cursor_pointer()
                                    .hover(move |s| {
                                        s.bg(btn_hover_bg)
                                            .border_color(btn_hover_border)
                                            .text_color(btn_hover_fg)
                                    })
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
                                        if scanning {
                                            theme.accent
                                        } else {
                                            theme.text_secondary
                                        },
                                    ))
                                    .child(if scanning {
                                        t(lang, "检查中…", "Checking…")
                                    } else {
                                        t(lang, "扫描并检查更新", "Scan & Check")
                                    })
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.telemetry.update(cx, |s, cx| {
                                            s.scan_third_party_updates_async(true, cx);
                                        });
                                    })),
                            )
                            .child(
                                div()
                                    .id("upd-add-track-btn")
                                    .px(px(10.0))
                                    .py(px(5.5))
                                    .rounded(px(SHAPE_SM))
                                    .bg(theme.surface_high)
                                    .border_1()
                                    .border_color(theme.border_subtle)
                                    .cursor_pointer()
                                    .hover(move |s| {
                                        s.bg(btn_hover_bg)
                                            .border_color(btn_hover_border)
                                            .text_color(btn_hover_fg)
                                    })
                                    .text_size(px(11.5))
                                    .font_weight(FontWeight::MEDIUM)
                                    .text_color(theme.text_primary)
                                    .child(t(lang, "+ 追踪仓库", "+ Track Repo"))
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        this.open_track_modal(window, cx);
                                    })),
                            )
                            .when(!selected_batch_items.is_empty(), |el| {
                                let batch_count = selected_batch_items.len();
                                let batch_items_for_click = selected_batch_items.clone();
                                el.child(
                                    div()
                                        .id("upd-update-all-btn")
                                        .px(px(12.0))
                                        .py(px(5.5))
                                        .rounded(px(SHAPE_SM))
                                        .bg(theme.accent)
                                        .when(!is_dark, |s| s.shadow_xs())
                                        .cursor_pointer()
                                        .hover(move |s| s.bg(accent_hover_bg))
                                        .flex()
                                        .flex_row()
                                        .items_center()
                                        .gap(px(5.0))
                                        .text_size(px(11.5))
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .text_color(theme.on_accent)
                                        .child(Self::render_icon(
                                            IconName::Download,
                                            12.0,
                                            theme.on_accent,
                                        ))
                                        .child(if self.selected_update_ids.is_empty() {
                                            SharedString::from(format!(
                                                "{} ({batch_count})",
                                                t(lang, "全部更新", "Update All")
                                            ))
                                        } else {
                                            SharedString::from(format!(
                                                "{} ({batch_count})",
                                                t(lang, "更新已选", "Update Selected")
                                            ))
                                        })
                                        .on_click(cx.listener(move |this, _, _, cx| {
                                            let items = batch_items_for_click.clone();
                                            this.telemetry.update(cx, |s, cx| {
                                                s.start_batch_third_party_updates(items, cx);
                                            });
                                            this.active_tab = AppCenterTab::Tasks;
                                            cx.notify();
                                        })),
                                )
                            }),
                    ),
            )
            // Source filter pills strip
            .child(
                segmented_pill_track(theme)
                    .flex_wrap()
                    .children(filter_pills.into_iter().enumerate().map(|(idx, (flt, lbl))| {
                        let active = source_filter == flt;
                        div()
                            .id(("upd-src-flt", idx))
                            .px(px(9.0))
                            .py(px(3.5))
                            .rounded_full()
                            .bg(if active {
                                theme.accent.opacity(0.15)
                            } else {
                                theme.surface_low
                            })
                            .border_1()
                            .border_color(if active {
                                theme.accent.opacity(0.45)
                            } else {
                                theme.border_subtle.opacity(if is_dark { 0.62 } else { 1.0 })
                            })
                            .cursor_pointer()
                            .hover(move |s| {
                                s.bg(if active {
                                    theme.accent.opacity(0.22)
                                } else {
                                    btn_hover_bg
                                })
                                .border_color(if active {
                                    theme.accent
                                } else {
                                    btn_hover_border
                                })
                            })
                            .text_size(px(11.0))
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
                            .child(lbl)
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.updates_source_filter = flt;
                                cx.notify();
                            }))
                    })),
            )
            .when_some(error, |el, err_msg| {
                el.child(
                    div()
                        .w_full()
                        .px(px(10.0))
                        .py(px(7.0))
                        .rounded(px(SHAPE_SM))
                        .bg(theme.status_critical_bg)
                        .border_1()
                        .border_color(theme.status_critical.opacity(0.35))
                        .flex()
                        .flex_row()
                        .items_center()
                        .gap(px(6.0))
                        .text_size(px(11.5))
                        .text_color(theme.status_critical)
                        .child(Self::render_icon(
                            IconName::TriangleAlert,
                            13.0,
                            theme.status_critical,
                        ))
                        .child(SharedString::from(err_msg.to_string())),
                )
            });

        // ── Body container ──
        let mut body = div()
            .id("updates-scroll-body")
            .flex_1()
            .min_h_0()
            .w_full()
            .overflow_y_scroll()
            .flex()
            .flex_col()
            .gap(px(14.0))
            .pr(px(4.0));

        let total_visible = updatable_items.len()
            + unbound_items.len()
            + up_to_date_items.len()
            + other_tracked_items.len();

        if report.is_none() && scanning {
            body = body.child(
                tonal_card(theme)
                    .py(px(48.0))
                    .flex()
                    .flex_col()
                    .items_center()
                    .justify_center()
                    .gap(px(10.0))
                    .child(
                        div()
                            .w(px(40.0))
                            .h(px(40.0))
                            .rounded(px(SHAPE_MD))
                            .bg(theme.accent.opacity(0.12))
                            .flex()
                            .items_center()
                            .justify_center()
                            .child(Self::render_icon(IconName::RefreshCw, 20.0, theme.accent)),
                    )
                    .child(
                        div()
                            .text_size(px(13.0))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(theme.text_primary)
                            .child(t(
                                lang,
                                "正在扫描本地第三方软件并向 GitHub 查询最新版本…",
                                "Scanning local third-party apps and checking GitHub Releases…",
                            )),
                    )
                    .child(
                        div()
                            .text_size(px(11.5))
                            .text_color(theme.text_muted)
                            .child(t(
                                lang,
                                "已启用 30 分钟本地缓存与 ETag 条件请求，304 响应不扣 API 配额",
                                "Using 30-min cache & ETag conditional requests (304 responses don't consume quota)",
                            )),
                    ),
            );
        } else if report.is_some() && total_visible == 0 {
            if !query_lower.is_empty() || source_filter != ThirdPartySourceFilter::All {
                body = body.child(
                    tonal_card(theme)
                        .py(px(40.0))
                        .px(px(20.0))
                        .flex()
                        .flex_col()
                        .items_center()
                        .gap(px(8.0))
                        .child(
                            div()
                                .text_size(px(13.0))
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(theme.text_primary)
                                .child(t(
                                    lang,
                                    "当前筛选条件下没有匹配的第三方软件",
                                    "No matching third-party software for current filter",
                                )),
                        )
                        .when(source_filter != ThirdPartySourceFilter::All, |el| {
                            el.child(
                                div()
                                    .id("upd-reset-filter-btn")
                                    .px(px(10.0))
                                    .py(px(5.0))
                                    .rounded(px(SHAPE_SM))
                                    .bg(theme.surface_high)
                                    .border_1()
                                    .border_color(theme.border_subtle)
                                    .cursor_pointer()
                                    .hover(move |s| {
                                        s.bg(btn_hover_bg).border_color(btn_hover_border)
                                    })
                                    .text_size(px(11.5))
                                    .text_color(theme.text_primary)
                                    .child(t(lang, "显示全部来源", "Show All Sources"))
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.updates_source_filter = ThirdPartySourceFilter::All;
                                        cx.notify();
                                    })),
                            )
                        }),
                );
            } else {
                body = body.child(
                    tonal_card(theme)
                        .py(px(44.0))
                        .px(px(24.0))
                        .flex()
                        .flex_col()
                        .items_center()
                        .gap(px(10.0))
                        .child(
                            div()
                                .w(px(44.0))
                                .h(px(44.0))
                                .rounded(px(SHAPE_MD))
                                .bg(theme.accent.opacity(0.12))
                                .flex()
                                .items_center()
                                .justify_center()
                                .child(Self::render_icon(IconName::Package, 22.0, theme.accent)),
                        )
                        .child(
                            div()
                                .text_size(px(14.0))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(theme.text_primary)
                                .child(t(
                                    lang,
                                    "暂未发现需要追踪的第三方软件",
                                    "No Third-Party Software Tracked Yet",
                                )),
                        )
                        .child(
                            div()
                                .max_w(px(460.0))
                                .text_size(px(12.0))
                                .text_color(theme.text_secondary)
                                .child(t(
                                    lang,
                                    "仅扫描非系统软件源的 AppImage、侧载 DEB/RPM 及手动绑定的 GitHub 仓库（自动跳过 APT/DNF/Pacman 官方包）。你可以直接粘贴任意 GitHub 仓库开始追更。",
                                    "Scans only non-system AppImages, sideloaded DEB/RPMs, and manually tracked GitHub repos (official APT/DNF/Pacman packages are excluded). Paste any GitHub repo to start tracking.",
                                )),
                        )
                        .child(
                            div()
                                .pt(px(4.0))
                                .flex()
                                .flex_row()
                                .items_center()
                                .gap(px(8.0))
                                .child(
                                    div()
                                        .id("upd-empty-track-btn")
                                        .px(px(14.0))
                                        .py(px(7.0))
                                        .rounded(px(SHAPE_SM))
                                        .bg(theme.accent)
                                        .when(!is_dark, |s| s.shadow_xs())
                                        .cursor_pointer()
                                        .hover(move |s| s.bg(accent_hover_bg))
                                        .text_size(px(12.0))
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .text_color(theme.on_accent)
                                        .child(t(lang, "+ 追踪 GitHub 仓库", "+ Track GitHub Repo"))
                                        .on_click(cx.listener(|this, _, window, cx| {
                                            this.open_track_modal(window, cx);
                                        })),
                                )
                                .when(!include_toolchains, |el| {
                                    el.child(
                                        div()
                                            .id("upd-empty-toolchain-btn")
                                            .px(px(12.0))
                                            .py(px(7.0))
                                            .rounded(px(SHAPE_SM))
                                            .bg(theme.surface_high)
                                            .border_1()
                                            .border_color(theme.border_subtle)
                                            .cursor_pointer()
                                            .hover(move |s| {
                                                s.bg(btn_hover_bg)
                                                    .border_color(btn_hover_border)
                                                    .text_color(btn_hover_fg)
                                            })
                                            .text_size(px(12.0))
                                            .font_weight(FontWeight::MEDIUM)
                                            .text_color(theme.text_secondary)
                                            .child(t(
                                                lang,
                                                "开启 Cargo / CLI 工具链扫描",
                                                "Enable Cargo / CLI Scan",
                                            ))
                                            .on_click(cx.listener(|this, _, _, cx| {
                                                this.telemetry.update(cx, |s, cx| {
                                                    s.set_third_party_include_toolchains(true, cx);
                                                });
                                            })),
                                    )
                                }),
                        ),
                );
            }
        } else {
            // ── Group 1: Updatable (有新版本) ──
            let mut group1_header = div()
                .w_full()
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
                        .gap(px(8.0))
                        .child(div().w(px(7.0)).h(px(7.0)).rounded_full().bg(
                            if updatable_items.is_empty() {
                                theme.status_healthy
                            } else {
                                theme.status_warning
                            },
                        ))
                        .child(
                            div()
                                .text_size(px(12.5))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(theme.text_primary)
                                .child(SharedString::from(format!(
                                    "{} ({})",
                                    t(lang, "有新版本", "Updates Available"),
                                    updatable_items.len()
                                ))),
                        ),
                );

            if auto_updatable_items.len() > 1 {
                let ids_for_toggle = all_auto_ids.clone();
                group1_header = group1_header.child(
                    div()
                        .id("upd-select-all-btn")
                        .px(px(8.0))
                        .py(px(3.0))
                        .rounded(px(SHAPE_SM))
                        .bg(theme.surface_high)
                        .border_1()
                        .border_color(theme.border_subtle)
                        .cursor_pointer()
                        .hover(move |s| {
                            s.bg(btn_hover_bg)
                                .border_color(btn_hover_border)
                                .text_color(btn_hover_fg)
                        })
                        .text_size(px(11.0))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(theme.text_secondary)
                        .child(if all_auto_selected {
                            t(lang, "取消全选", "Clear Selection")
                        } else {
                            t(lang, "全选可一键更新", "Select All")
                        })
                        .on_click(cx.listener(move |this, _, _, cx| {
                            if all_auto_selected {
                                for id in &ids_for_toggle {
                                    this.selected_update_ids.remove(id);
                                }
                            } else {
                                for id in &ids_for_toggle {
                                    this.selected_update_ids.insert(id.clone());
                                }
                            }
                            cx.notify();
                        })),
                );
            }

            let mut group1 = div()
                .w_full()
                .flex()
                .flex_col()
                .gap(px(8.0))
                .child(group1_header);

            if updatable_items.is_empty() {
                group1 = group1.child(
                    tonal_card(theme)
                        .px(px(14.0))
                        .py(px(12.0))
                        .flex()
                        .flex_row()
                        .items_center()
                        .gap(px(8.0))
                        .text_size(px(12.0))
                        .text_color(theme.text_secondary)
                        .child(Self::render_icon(
                            IconName::Check,
                            14.0,
                            theme.status_healthy,
                        ))
                        .child(t(
                            lang,
                            "当前所有已追踪的第三方软件均已是最新版本。",
                            "All tracked third-party software is up to date.",
                        )),
                );
            } else {
                for (idx, item) in updatable_items.into_iter().enumerate() {
                    let item_id = item.id.clone();
                    let is_checked = self.selected_update_ids.contains(&item_id);
                    let notes_expanded = self.expanded_release_notes.contains(&item_id);
                    let (src_bg, src_fg) =
                        Self::third_party_source_badge_colors(item.source, theme);
                    let source_badge = item.source.badge(is_zh);
                    let cur_v = item.current_version.as_deref().unwrap_or("?").to_string();
                    let lat_v = item.latest_version.as_deref().unwrap_or("?").to_string();
                    let lat_v_opt = item.latest_version.clone();

                    let pkg_meta = match (&item.asset_format, item.asset_size_bytes) {
                        (Some(fmt), Some(sz)) if sz > 0 => {
                            Some(format!("{} · {}", fmt, format_size_human(sz)))
                        }
                        (Some(fmt), _) => Some(fmt.clone()),
                        (None, Some(sz)) if sz > 0 => Some(format_size_human(sz)),
                        _ => None,
                    };

                    let has_sha256 = item.sha256_url.is_some();
                    let has_backup = item.has_rollback_backup;
                    let from_cache = item.from_cache;
                    let can_auto = item.can_auto_update;
                    let release_url = item.release_url.clone();
                    let release_notes = item.release_notes_summary.clone();
                    let tracked_id = item.tracked_id.clone();
                    let github_repo = item.github_repo.clone();
                    let running_task_id = market_tasks.iter().find_map(|task| {
                        if task.phase == TaskPhase::Running
                            && task.kind == TaskKind::ThirdPartyUpdate
                            && (task.title == item.name
                                || task.title.starts_with(&format!("{} → ", item.name))
                                || item.github_repo.as_deref().is_some_and(|repo| {
                                    task.command_preview.eq_ignore_ascii_case(repo)
                                }))
                        {
                            Some(task.task_id)
                        } else {
                            None
                        }
                    });
                    let icon_el = Self::render_third_party_icon(&item, 34.0, theme);
                    let item_for_update = item;

                    let card_border = if is_checked {
                        theme.accent.opacity(0.55)
                    } else if can_auto {
                        theme
                            .border_subtle
                            .opacity(if is_dark { 0.62 } else { 1.0 })
                    } else {
                        theme.status_warning.opacity(0.35)
                    };

                    let mut card = div()
                        .id(("upd-card", idx))
                        .w_full()
                        .p(px(12.0))
                        .rounded(px(SHAPE_MD))
                        .bg(theme.surface_container)
                        .border_1()
                        .border_color(card_border)
                        .hover(move |s| s.border_color(btn_hover_border))
                        .flex()
                        .flex_col()
                        .gap(px(8.0));

                    let mut top_row = div()
                        .w_full()
                        .flex()
                        .flex_row()
                        .items_center()
                        .justify_between()
                        .gap(px(10.0));

                    // Left: checkbox + app icon + metadata
                    let mut left = div()
                        .flex_1()
                        .min_w_0()
                        .flex()
                        .flex_row()
                        .items_center()
                        .gap(px(10.0));

                    if can_auto {
                        let item_id_chk = item_id.clone();
                        left = left.child(
                            div()
                                .id(("upd-chk", idx))
                                .w(px(18.0))
                                .h(px(18.0))
                                .flex_shrink_0()
                                .rounded(px(SHAPE_XS))
                                .bg(if is_checked {
                                    theme.accent
                                } else {
                                    theme.surface_high
                                })
                                .border_1()
                                .border_color(if is_checked {
                                    theme.accent
                                } else {
                                    theme.border_strong
                                })
                                .cursor_pointer()
                                .hover(move |s| s.border_color(theme.accent))
                                .flex()
                                .items_center()
                                .justify_center()
                                .when(is_checked, |el| {
                                    el.child(Self::render_icon(
                                        IconName::Check,
                                        11.0,
                                        theme.on_accent,
                                    ))
                                })
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    if !this.selected_update_ids.remove(&item_id_chk) {
                                        this.selected_update_ids.insert(item_id_chk.clone());
                                    }
                                    cx.notify();
                                })),
                        );
                    }

                    left = left.child(icon_el);

                    let mut info_col = div().flex_1().min_w_0().flex().flex_col().gap(px(4.0));
                    info_col = info_col.child(
                        div()
                            .flex()
                            .flex_row()
                            .items_center()
                            .flex_wrap()
                            .gap(px(6.0))
                            .child(
                                div()
                                    .text_size(px(13.0))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(theme.text_primary)
                                    .child(SharedString::from(item_for_update.name.clone())),
                            )
                            .child(
                                div()
                                    .px(px(6.0))
                                    .py(px(1.5))
                                    .rounded(px(SHAPE_SM))
                                    .bg(src_bg)
                                    .text_size(px(10.5))
                                    .font_weight(FontWeight::MEDIUM)
                                    .text_color(src_fg)
                                    .child(source_badge),
                            )
                            .when_some(item_for_update.provider_badge.clone(), |el, pbadge| {
                                el.child(
                                    div()
                                        .px(px(6.0))
                                        .py(px(1.5))
                                        .rounded(px(SHAPE_SM))
                                        .bg(theme.surface_high)
                                        .border_1()
                                        .border_color(theme.border_subtle)
                                        .text_size(px(10.0))
                                        .font_weight(FontWeight::MEDIUM)
                                        .text_color(theme.text_secondary)
                                        .child(SharedString::from(pbadge)),
                                )
                            })
                            .when_some(github_repo, |el, repo| {
                                el.child(
                                    div()
                                        .text_size(px(11.0))
                                        .text_color(theme.text_muted)
                                        .child(SharedString::from(repo)),
                                )
                            }),
                    );

                    // Version transition & security/cache chips
                    let mut meta_row = div()
                        .flex()
                        .flex_row()
                        .items_center()
                        .flex_wrap()
                        .gap(px(6.0))
                        .child(
                            div()
                                .px(px(7.0))
                                .py(px(2.0))
                                .rounded(px(SHAPE_SM))
                                .bg(theme.surface_low)
                                .border_1()
                                .border_color(theme.border_subtle)
                                .flex()
                                .flex_row()
                                .items_center()
                                .gap(px(5.0))
                                .font_family(mono_font_family())
                                .text_size(px(11.0))
                                .child(
                                    div()
                                        .text_color(theme.text_secondary)
                                        .child(SharedString::from(cur_v)),
                                )
                                .child(div().text_color(theme.text_muted).child("→"))
                                .child(
                                    div()
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .text_color(theme.status_healthy)
                                        .child(SharedString::from(lat_v)),
                                ),
                        );

                    if let Some(pm) = pkg_meta {
                        meta_row = meta_row.child(
                            div()
                                .px(px(6.0))
                                .py(px(2.0))
                                .rounded(px(SHAPE_SM))
                                .bg(theme.surface_high)
                                .font_family(mono_font_family())
                                .text_size(px(10.5))
                                .text_color(theme.text_secondary)
                                .child(SharedString::from(pm)),
                        );
                    }

                    if has_sha256 {
                        meta_row = meta_row.child(
                            div()
                                .px(px(6.0))
                                .py(px(2.0))
                                .rounded(px(SHAPE_SM))
                                .bg(theme.status_healthy_bg)
                                .flex()
                                .flex_row()
                                .items_center()
                                .gap(px(3.0))
                                .text_size(px(10.5))
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(theme.status_healthy)
                                .child(Self::render_icon(
                                    IconName::Shield,
                                    10.0,
                                    theme.status_healthy,
                                ))
                                .child("SHA256"),
                        );
                    } else if can_auto {
                        meta_row = meta_row.child(
                            div()
                                .px(px(6.0))
                                .py(px(2.0))
                                .rounded(px(SHAPE_SM))
                                .bg(theme.surface_high)
                                .text_size(px(10.0))
                                .text_color(theme.text_muted)
                                .child(t(lang, "无 SHA256", "No SHA256")),
                        );
                    }

                    if from_cache {
                        meta_row = meta_row.child(
                            div()
                                .px(px(6.0))
                                .py(px(2.0))
                                .rounded(px(SHAPE_SM))
                                .bg(theme.surface_high)
                                .text_size(px(10.0))
                                .text_color(theme.text_muted)
                                .child(t(lang, "304 缓存", "Cached")),
                        );
                    }

                    if !can_auto {
                        meta_row = meta_row.child(
                            div()
                                .px(px(6.0))
                                .py(px(2.0))
                                .rounded(px(SHAPE_SM))
                                .bg(theme.status_warning_bg)
                                .text_size(px(10.5))
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(theme.status_warning)
                                .child(t(
                                    lang,
                                    "无匹配 Linux 资产 · 需手动下载",
                                    "No matching Linux asset · Manual download",
                                )),
                        );
                    }

                    info_col = info_col.child(meta_row);
                    left = left.child(info_col);

                    // Right action buttons
                    let mut actions = div()
                        .flex_shrink_0()
                        .flex()
                        .flex_row()
                        .items_center()
                        .flex_wrap()
                        .gap(px(6.0));

                    if has_backup {
                        let item_for_rb = item_for_update.clone();
                        let item_for_clean = item_for_update.clone();
                        actions = actions
                            .child(
                                div()
                                    .id(("upd-rollback-1", idx))
                                    .px(px(8.0))
                                    .py(px(5.0))
                                    .rounded(px(SHAPE_SM))
                                    .bg(theme.surface_high)
                                    .border_1()
                                    .border_color(theme.border_subtle)
                                    .cursor_pointer()
                                    .hover(move |s| {
                                        s.bg(warn_hover_bg)
                                            .border_color(theme.status_warning.opacity(0.45))
                                    })
                                    .text_size(px(11.0))
                                    .text_color(theme.status_warning)
                                    .child(t(lang, "回滚", "Rollback"))
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        let it = item_for_rb.clone();
                                        this.telemetry.update(cx, |s, cx| {
                                            s.rollback_third_party_item(it, cx);
                                        });
                                    })),
                            )
                            .child(
                                div()
                                    .id(("upd-cleanbak-1", idx))
                                    .px(px(8.0))
                                    .py(px(5.0))
                                    .rounded(px(SHAPE_SM))
                                    .bg(theme.surface_high)
                                    .border_1()
                                    .border_color(theme.border_subtle)
                                    .cursor_pointer()
                                    .hover(move |s| {
                                        s.bg(btn_hover_bg)
                                            .border_color(btn_hover_border)
                                            .text_color(btn_hover_fg)
                                    })
                                    .text_size(px(11.0))
                                    .text_color(theme.text_secondary)
                                    .child(t(lang, "清理备份", "Clean Bak"))
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        let it = item_for_clean.clone();
                                        this.telemetry.update(cx, |s, cx| {
                                            s.cleanup_third_party_backup(it, cx);
                                        });
                                    })),
                            );
                    }

                    if item_for_update.target_kind != TrackedTargetKind::CargoCrate {
                        let item_for_local = item_for_update.clone();
                        actions = actions.child(
                            div()
                                .id(("upd-localpkg-1", idx))
                                .px(px(8.0))
                                .py(px(5.0))
                                .rounded(px(SHAPE_SM))
                                .bg(theme.surface_high)
                                .border_1()
                                .border_color(theme.border_subtle)
                                .cursor_pointer()
                                .hover(move |s| {
                                    s.bg(btn_hover_bg)
                                        .border_color(btn_hover_border)
                                        .text_color(btn_hover_fg)
                                })
                                .text_size(px(11.0))
                                .text_color(theme.text_secondary)
                                .child(t(lang, "本地包升级", "Local Pkg"))
                                .on_click(cx.listener(move |this, _, window, cx| {
                                    this.open_local_pkg_modal(item_for_local.clone(), window, cx);
                                })),
                        );
                    }

                    if let Some(skip_ver) = lat_v_opt {
                        let item_for_skip = item_for_update.clone();
                        actions = actions.child(
                            div()
                                .id(("upd-skip-1", idx))
                                .px(px(8.0))
                                .py(px(5.0))
                                .rounded(px(SHAPE_SM))
                                .bg(theme.surface_high)
                                .border_1()
                                .border_color(theme.border_subtle)
                                .cursor_pointer()
                                .hover(move |s| {
                                    s.bg(btn_hover_bg)
                                        .border_color(btn_hover_border)
                                        .text_color(btn_hover_fg)
                                })
                                .text_size(px(11.0))
                                .text_color(theme.text_muted)
                                .child(t(lang, "跳过", "Skip"))
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    let it = item_for_skip.clone();
                                    let v = skip_ver.clone();
                                    this.telemetry.update(cx, |s, cx| {
                                        s.skip_third_party_version(it, v, cx);
                                    });
                                })),
                        );
                    }

                    if let Some(tid) = tracked_id {
                        actions = actions.child(
                            div()
                                .id(("upd-untrack-1", idx))
                                .px(px(8.0))
                                .py(px(5.0))
                                .rounded(px(SHAPE_SM))
                                .bg(theme.surface_high)
                                .border_1()
                                .border_color(theme.border_subtle)
                                .cursor_pointer()
                                .hover(move |s| {
                                    s.bg(danger_hover_bg)
                                        .border_color(theme.status_critical.opacity(0.45))
                                })
                                .text_size(px(11.0))
                                .text_color(theme.status_critical)
                                .child(t(lang, "移除", "Untrack"))
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.telemetry.update(cx, |s, cx| {
                                        let _ = s.remove_tracked_third_party_app(tid.clone(), cx);
                                    });
                                })),
                        );
                    }

                    if release_notes.is_some() {
                        let item_id_notes = item_id.clone();
                        actions = actions.child(
                            div()
                                .id(("upd-notes-btn", idx))
                                .px(px(8.0))
                                .py(px(5.0))
                                .rounded(px(SHAPE_SM))
                                .bg(if notes_expanded {
                                    theme.accent.opacity(0.12)
                                } else {
                                    theme.surface_high
                                })
                                .border_1()
                                .border_color(if notes_expanded {
                                    theme.accent.opacity(0.35)
                                } else {
                                    theme.border_subtle
                                })
                                .cursor_pointer()
                                .hover(move |s| {
                                    s.bg(btn_hover_bg)
                                        .border_color(btn_hover_border)
                                        .text_color(btn_hover_fg)
                                })
                                .flex()
                                .flex_row()
                                .items_center()
                                .gap(px(4.0))
                                .text_size(px(11.0))
                                .text_color(if notes_expanded {
                                    theme.accent
                                } else {
                                    theme.text_secondary
                                })
                                .child(Self::render_icon(
                                    if notes_expanded {
                                        IconName::ChevronDown
                                    } else {
                                        IconName::ChevronRight
                                    },
                                    11.0,
                                    if notes_expanded {
                                        theme.accent
                                    } else {
                                        theme.text_muted
                                    },
                                ))
                                .child(t(lang, "日志", "Notes"))
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    if !this.expanded_release_notes.remove(&item_id_notes) {
                                        this.expanded_release_notes.insert(item_id_notes.clone());
                                    }
                                    cx.notify();
                                })),
                        );
                    }

                    if let Some(url) = release_url.clone()
                        && can_auto
                    {
                        actions = actions.child(
                            div()
                                .id(("upd-release-link", idx))
                                .px(px(8.0))
                                .py(px(5.0))
                                .rounded(px(SHAPE_SM))
                                .bg(theme.surface_high)
                                .border_1()
                                .border_color(theme.border_subtle)
                                .cursor_pointer()
                                .hover(move |s| {
                                    s.bg(btn_hover_bg)
                                        .border_color(btn_hover_border)
                                        .text_color(btn_hover_fg)
                                })
                                .text_size(px(11.0))
                                .text_color(theme.text_secondary)
                                .child(t(lang, "Release 页", "Release"))
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.telemetry.update(cx, |s, cx| {
                                        s.open_external_url(url.clone(), cx);
                                    });
                                })),
                        );
                    }

                    if can_auto {
                        if let Some(tid) = running_task_id {
                            let accent_border = theme.accent;
                            actions = actions.child(
                                div()
                                    .id(("upd-running-log", idx))
                                    .px(px(10.0))
                                    .py(px(5.0))
                                    .rounded(px(SHAPE_SM))
                                    .bg(theme.accent.opacity(0.14))
                                    .border_1()
                                    .border_color(theme.accent.opacity(0.45))
                                    .cursor_pointer()
                                    .hover(move |s| s.border_color(accent_border))
                                    .flex()
                                    .flex_row()
                                    .items_center()
                                    .gap(px(4.0))
                                    .text_size(px(11.5))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(theme.accent)
                                    .child(Self::render_icon(
                                        IconName::RefreshCw,
                                        11.0,
                                        theme.accent,
                                    ))
                                    .child(t(lang, "更新中 · 日志", "Updating · Log"))
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.selected_task_id = Some(tid);
                                        this.active_tab = AppCenterTab::Tasks;
                                        cx.notify();
                                    })),
                            );
                        } else {
                            actions = actions.child(
                                div()
                                    .id(("upd-run-single", idx))
                                    .px(px(12.0))
                                    .py(px(5.0))
                                    .rounded(px(SHAPE_SM))
                                    .bg(theme.accent)
                                    .when(!is_dark, |s| s.shadow_xs())
                                    .cursor_pointer()
                                    .hover(move |s| s.bg(accent_hover_bg))
                                    .flex()
                                    .flex_row()
                                    .items_center()
                                    .gap(px(4.0))
                                    .text_size(px(11.5))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(theme.on_accent)
                                    .child(Self::render_icon(
                                        IconName::Download,
                                        11.0,
                                        theme.on_accent,
                                    ))
                                    .child(t(lang, "更新", "Update"))
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.telemetry.update(cx, |s, cx| {
                                            s.start_third_party_update(item_for_update.clone(), cx);
                                        });
                                        this.active_tab = AppCenterTab::Tasks;
                                        cx.notify();
                                    })),
                            );
                        }
                    } else if let Some(url) = release_url {
                        actions = actions.child(
                            div()
                                .id(("upd-open-release-fallback", idx))
                                .px(px(10.0))
                                .py(px(5.0))
                                .rounded(px(SHAPE_SM))
                                .bg(theme.status_warning_bg)
                                .border_1()
                                .border_color(theme.status_warning.opacity(0.4))
                                .cursor_pointer()
                                .hover(move |s| s.border_color(theme.status_warning))
                                .text_size(px(11.5))
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(theme.status_warning)
                                .child(t(lang, "打开 Release 页", "Open Release Page"))
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.telemetry.update(cx, |s, cx| {
                                        s.open_external_url(url.clone(), cx);
                                    });
                                })),
                        );
                    }

                    top_row = top_row.child(left).child(actions);
                    card = card.child(top_row);

                    if notes_expanded && let Some(notes) = release_notes {
                        card = card.child(Self::render_release_notes_markdown(&notes, theme));
                    }

                    group1 = group1.child(card);
                }
            }

            body = body.child(group1);

            // ── Group 2: Auto-discovered but unbound ──
            if !unbound_items.is_empty() {
                let mut group2 = div().w_full().flex().flex_col().gap(px(8.0)).child(
                    div()
                        .flex()
                        .flex_row()
                        .items_center()
                        .gap(px(8.0))
                        .child(
                            div()
                                .w(px(7.0))
                                .h(px(7.0))
                                .rounded_full()
                                .bg(theme.cpu_blue),
                        )
                        .child(
                            div()
                                .text_size(px(12.5))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(theme.text_primary)
                                .child(SharedString::from(format!(
                                    "{} ({})",
                                    t(
                                        lang,
                                        "自动发现但未绑定仓库的第三方软件",
                                        "Discovered Third-Party Apps (Unbound)"
                                    ),
                                    unbound_items.len()
                                ))),
                        ),
                );

                for (idx, item) in unbound_items.into_iter().enumerate() {
                    let (src_bg, src_fg) =
                        Self::third_party_source_badge_colors(item.source, theme);
                    let source_badge = item.source.badge(is_zh);
                    let detail_line = item
                        .local_path
                        .as_ref()
                        .map(|p| p.display().to_string())
                        .or_else(|| item.package_name.clone())
                        .unwrap_or_default();
                    let cur_v = item.current_version.clone();
                    let icon_el = Self::render_third_party_icon(&item, 30.0, theme);
                    let item_for_bind = item;

                    group2 = group2.child(
                        tonal_card(theme)
                            .id(("upd-unbound-row", idx))
                            .px(px(12.0))
                            .py(px(10.0))
                            .hover(move |s| s.border_color(btn_hover_border))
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
                                    .flex_row()
                                    .items_center()
                                    .gap(px(10.0))
                                    .child(icon_el)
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
                                                    .flex_wrap()
                                                    .gap(px(6.0))
                                                    .child(
                                                        div()
                                                            .text_size(px(12.5))
                                                            .font_weight(FontWeight::SEMIBOLD)
                                                            .text_color(theme.text_primary)
                                                            .child(SharedString::from(
                                                                item_for_bind.name.clone(),
                                                            )),
                                                    )
                                                    .child(
                                                        div()
                                                            .px(px(6.0))
                                                            .py(px(1.5))
                                                            .rounded(px(SHAPE_SM))
                                                            .bg(src_bg)
                                                            .text_size(px(10.5))
                                                            .font_weight(FontWeight::MEDIUM)
                                                            .text_color(src_fg)
                                                            .child(source_badge),
                                                    )
                                                    .when_some(cur_v, |el, v| {
                                                        el.child(
                                                            div()
                                                                .font_family(mono_font_family())
                                                                .text_size(px(11.0))
                                                                .text_color(theme.text_muted)
                                                                .child(SharedString::from(v)),
                                                        )
                                                    }),
                                            )
                                            .when(!detail_line.is_empty(), |el| {
                                                el.child(
                                                    div()
                                                        .text_size(px(11.0))
                                                        .text_color(theme.text_muted)
                                                        .truncate()
                                                        .child(SharedString::from(detail_line)),
                                                )
                                            }),
                                    ),
                            )
                            .child({
                                let item_for_local2 = item_for_bind.clone();
                                div()
                                    .flex()
                                    .flex_row()
                                    .items_center()
                                    .gap(px(6.0))
                                    .child(
                                        div()
                                            .id(("upd-localpkg-2", idx))
                                            .flex_shrink_0()
                                            .px(px(9.0))
                                            .py(px(5.0))
                                            .rounded(px(SHAPE_SM))
                                            .bg(theme.surface_high)
                                            .border_1()
                                            .border_color(theme.border_subtle)
                                            .cursor_pointer()
                                            .hover(move |s| {
                                                s.bg(btn_hover_bg)
                                                    .border_color(btn_hover_border)
                                                    .text_color(btn_hover_fg)
                                            })
                                            .text_size(px(11.0))
                                            .font_weight(FontWeight::MEDIUM)
                                            .text_color(theme.text_secondary)
                                            .child(t(lang, "本地包升级", "Local Pkg"))
                                            .on_click(cx.listener(move |this, _, window, cx| {
                                                this.open_local_pkg_modal(
                                                    item_for_local2.clone(),
                                                    window,
                                                    cx,
                                                );
                                            })),
                                    )
                                    .child(
                                        div()
                                            .id(("upd-bind-btn", idx))
                                            .flex_shrink_0()
                                            .px(px(10.0))
                                            .py(px(5.0))
                                            .rounded(px(SHAPE_SM))
                                            .bg(theme.surface_high)
                                            .border_1()
                                            .border_color(theme.border_subtle)
                                            .cursor_pointer()
                                            .hover(move |s| {
                                                s.bg(theme.accent.opacity(0.14))
                                                    .border_color(theme.accent.opacity(0.5))
                                                    .text_color(theme.accent)
                                            })
                                            .text_size(px(11.5))
                                            .font_weight(FontWeight::MEDIUM)
                                            .text_color(theme.text_primary)
                                            .child(t(lang, "绑定仓库", "Bind Repo"))
                                            .on_click(cx.listener(move |this, _, window, cx| {
                                                this.open_bind_modal(
                                                    item_for_bind.clone(),
                                                    window,
                                                    cx,
                                                );
                                            })),
                                    )
                            }),
                    );
                }

                body = body.child(group2);
            }

            // ── Group 3: Up-to-date, Skipped & CheckFailed (默认折叠) ──
            let collapsed_total = up_to_date_items.len() + other_tracked_items.len();
            if collapsed_total > 0 {
                let expanded = self.up_to_date_expanded;
                let mut group3 = div().w_full().flex().flex_col().gap(px(8.0)).child(
                    tonal_card(theme)
                        .id("upd-toggle-up-to-date")
                        .px(px(12.0))
                        .py(px(8.0))
                        .cursor_pointer()
                        .hover(move |s| s.bg(row_hover_bg).border_color(btn_hover_border))
                        .flex()
                        .flex_row()
                        .items_center()
                        .justify_between()
                        .child(
                            div()
                                .flex()
                                .flex_row()
                                .items_center()
                                .gap(px(7.0))
                                .child(Self::render_icon(
                                    if expanded {
                                        IconName::ChevronDown
                                    } else {
                                        IconName::ChevronRight
                                    },
                                    13.0,
                                    theme.text_muted,
                                ))
                                .child(
                                    div()
                                        .w(px(7.0))
                                        .h(px(7.0))
                                        .rounded_full()
                                        .bg(theme.status_healthy),
                                )
                                .child(
                                    div()
                                        .text_size(px(12.5))
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .text_color(theme.text_secondary)
                                        .child(SharedString::from(format!(
                                            "{} ({})",
                                            t(lang, "已是最新", "Up to Date"),
                                            collapsed_total
                                        ))),
                                ),
                        )
                        .child(
                            div()
                                .text_size(px(11.0))
                                .text_color(theme.text_muted)
                                .child(if expanded {
                                    t(lang, "收起", "Collapse")
                                } else {
                                    t(lang, "展开查看", "Expand")
                                }),
                        )
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.up_to_date_expanded = !this.up_to_date_expanded;
                            cx.notify();
                        })),
                );

                if expanded {
                    let mut list = inset_grouped_list(theme);

                    let all_group3: Vec<ThirdPartySoftwareItem> = up_to_date_items
                        .into_iter()
                        .chain(other_tracked_items)
                        .collect();

                    for (idx, item) in all_group3.into_iter().enumerate() {
                        let (src_bg, src_fg) =
                            Self::third_party_source_badge_colors(item.source, theme);
                        let source_badge = item.source.badge(is_zh);
                        let ver = item
                            .current_version
                            .as_deref()
                            .or(item.latest_version.as_deref())
                            .unwrap_or("—")
                            .to_string();
                        let err_detail = match &item.status {
                            ThirdPartyUpdateStatus::CheckFailed(msg) => Some(msg.clone()),
                            _ => None,
                        };
                        let from_cache = item.from_cache;
                        let has_backup = item.has_rollback_backup;
                        let ignored_ver = item.ignored_version.clone();
                        let tracked_id = item.tracked_id.clone();
                        let github_repo = item.github_repo.clone();
                        let item_name = item.name.clone();
                        let icon_el = Self::render_third_party_icon(&item, 24.0, theme);
                        let item_for_actions = item;

                        list = list.child(
                            div()
                                .id(("upd-uptodate-row", idx))
                                .w_full()
                                .px(px(12.0))
                                .py(px(8.0))
                                .when(idx > 0, |el| {
                                    el.border_t_1().border_color(theme.border_subtle)
                                })
                                .hover(move |s| s.bg(row_hover_bg))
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
                                        .flex_row()
                                        .items_center()
                                        .flex_wrap()
                                        .gap(px(8.0))
                                        .child(icon_el)
                                        .child(
                                            div()
                                                .text_size(px(12.0))
                                                .font_weight(FontWeight::MEDIUM)
                                                .text_color(theme.text_primary)
                                                .child(SharedString::from(item_name)),
                                        )
                                        .child(
                                            div()
                                                .px(px(5.5))
                                                .py(px(1.0))
                                                .rounded(px(SHAPE_SM))
                                                .bg(src_bg)
                                                .text_size(px(10.0))
                                                .font_weight(FontWeight::MEDIUM)
                                                .text_color(src_fg)
                                                .child(source_badge),
                                        )
                                        .when_some(github_repo, |el, repo| {
                                            el.child(
                                                div()
                                                    .text_size(px(11.0))
                                                    .text_color(theme.text_muted)
                                                    .child(SharedString::from(repo)),
                                            )
                                        })
                                        .when(from_cache, |el| {
                                            el.child(
                                                div()
                                                    .px(px(5.0))
                                                    .py(px(1.0))
                                                    .rounded(px(SHAPE_SM))
                                                    .bg(theme.surface_high)
                                                    .text_size(px(9.5))
                                                    .text_color(theme.text_muted)
                                                    .child(t(lang, "304 缓存", "Cached")),
                                            )
                                        })
                                        .when_some(err_detail, |el, err| {
                                            el.child(
                                                div()
                                                    .text_size(px(10.5))
                                                    .text_color(theme.status_warning)
                                                    .child(SharedString::from(format!(
                                                        "{}: {err}",
                                                        t(lang, "检查失败", "Check failed")
                                                    ))),
                                            )
                                        }),
                                )
                                .child(
                                    div()
                                        .flex_shrink_0()
                                        .flex()
                                        .flex_row()
                                        .items_center()
                                        .gap(px(6.0))
                                        .child(
                                            div()
                                                .px(px(6.0))
                                                .py(px(1.5))
                                                .rounded(px(SHAPE_SM))
                                                .bg(theme.surface_low)
                                                .font_family(mono_font_family())
                                                .text_size(px(11.0))
                                                .text_color(theme.text_secondary)
                                                .child(SharedString::from(ver)),
                                        )
                                        .when_some(ignored_ver, |el, skipped| {
                                            let it = item_for_actions.clone();
                                            el.child(
                                                div()
                                                    .id(("upd-unskip-3", idx))
                                                    .px(px(7.0))
                                                    .py(px(3.0))
                                                    .rounded(px(SHAPE_SM))
                                                    .bg(theme.status_warning_bg)
                                                    .border_1()
                                                    .border_color(
                                                        theme.status_warning.opacity(0.35),
                                                    )
                                                    .cursor_pointer()
                                                    .hover(move |s| {
                                                        s.border_color(theme.status_warning)
                                                    })
                                                    .text_size(px(10.5))
                                                    .text_color(theme.status_warning)
                                                    .child(SharedString::from(format!(
                                                        "{} {skipped} · {}",
                                                        t(lang, "已跳过", "Skipped"),
                                                        t(lang, "恢复", "Restore")
                                                    )))
                                                    .on_click(cx.listener(
                                                        move |this, _, _, cx| {
                                                            let item_c = it.clone();
                                                            this.telemetry.update(cx, |s, cx| {
                                                                s.unskip_third_party_version(
                                                                    item_c, cx,
                                                                );
                                                            });
                                                        },
                                                    )),
                                            )
                                        })
                                        .when(has_backup, |el| {
                                            let it = item_for_actions.clone();
                                            let it_clean = item_for_actions.clone();
                                            el.child(
                                                div()
                                                    .id(("upd-rollback-3", idx))
                                                    .px(px(7.0))
                                                    .py(px(3.0))
                                                    .rounded(px(SHAPE_SM))
                                                    .bg(theme.surface_high)
                                                    .border_1()
                                                    .border_color(theme.border_subtle)
                                                    .cursor_pointer()
                                                    .hover(move |s| {
                                                        s.bg(warn_hover_bg).border_color(
                                                            theme.status_warning.opacity(0.45),
                                                        )
                                                    })
                                                    .text_size(px(10.5))
                                                    .text_color(theme.status_warning)
                                                    .child(t(lang, "回滚", "Rollback"))
                                                    .on_click(cx.listener(
                                                        move |this, _, _, cx| {
                                                            let item_c = it.clone();
                                                            this.telemetry.update(cx, |s, cx| {
                                                                s.rollback_third_party_item(
                                                                    item_c, cx,
                                                                );
                                                            });
                                                        },
                                                    )),
                                            )
                                            .child(
                                                div()
                                                    .id(("upd-cleanbak-3", idx))
                                                    .px(px(7.0))
                                                    .py(px(3.0))
                                                    .rounded(px(SHAPE_SM))
                                                    .bg(theme.surface_high)
                                                    .border_1()
                                                    .border_color(theme.border_subtle)
                                                    .cursor_pointer()
                                                    .hover(move |s| {
                                                        s.bg(btn_hover_bg)
                                                            .border_color(btn_hover_border)
                                                            .text_color(btn_hover_fg)
                                                    })
                                                    .text_size(px(10.5))
                                                    .text_color(theme.text_secondary)
                                                    .child(t(lang, "清理备份", "Clean Bak"))
                                                    .on_click(cx.listener(
                                                        move |this, _, _, cx| {
                                                            let item_c = it_clean.clone();
                                                            this.telemetry.update(cx, |s, cx| {
                                                                s.cleanup_third_party_backup(
                                                                    item_c, cx,
                                                                );
                                                            });
                                                        },
                                                    )),
                                            )
                                        })
                                        .when_some(tracked_id, |el, tid| {
                                            el.child(
                                                div()
                                                    .id(("upd-untrack-3", idx))
                                                    .px(px(7.0))
                                                    .py(px(3.0))
                                                    .rounded(px(SHAPE_SM))
                                                    .bg(theme.surface_high)
                                                    .border_1()
                                                    .border_color(theme.border_subtle)
                                                    .cursor_pointer()
                                                    .hover(move |s| {
                                                        s.bg(danger_hover_bg).border_color(
                                                            theme.status_critical.opacity(0.45),
                                                        )
                                                    })
                                                    .text_size(px(10.5))
                                                    .text_color(theme.status_critical)
                                                    .child(t(lang, "移除追踪", "Untrack"))
                                                    .on_click(cx.listener(
                                                        move |this, _, _, cx| {
                                                            this.telemetry.update(cx, |s, cx| {
                                                                let _ = s
                                                                    .remove_tracked_third_party_app(
                                                                        tid.clone(),
                                                                        cx,
                                                                    );
                                                            });
                                                        },
                                                    )),
                                            )
                                        }),
                                ),
                        );
                    }

                    group3 = group3.child(list);
                }

                body = body.child(group3);
            }
        }

        div()
            .flex_1()
            .min_h_0()
            .w_full()
            .flex()
            .flex_col()
            .gap(px(12.0))
            .child(header_bar)
            .child(body)
            .into_any_element()
    }

    pub(super) fn render_track_repo_modal(
        &self,
        vw: f32,
        lang: AppLanguage,
        theme: &ThemePalette,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let max_modal_w = (vw - 32.0).max(260.0);
        let modal_w = (vw - 48.0).clamp(340.0_f32.min(max_modal_w), 480.0_f32.min(max_modal_w));
        let is_dark = theme.is_dark;
        let btn_hover_bg = theme.surface_highest;
        let btn_hover_border = theme.border_strong;
        let btn_hover_fg = theme.text_primary;
        let accent_hover_bg = theme.accent.opacity(0.88);

        let target_kinds = [
            (TrackedTargetKind::AppImage, "AppImage"),
            (
                TrackedTargetKind::Binary,
                t(lang, "CLI 二进制", "CLI Binary"),
            ),
            (TrackedTargetKind::DebPackage, "DEB"),
            (TrackedTargetKind::RpmPackage, "RPM"),
            (
                TrackedTargetKind::Directory,
                t(lang, "独立目录", "Directory"),
            ),
        ];

        div()
            .id("upd-track-modal-backdrop")
            .absolute()
            .inset_0()
            .bg(theme.scrim)
            .flex()
            .items_center()
            .justify_center()
            .p(px(16.0))
            .on_key_down(cx.listener(|this, ev: &KeyDownEvent, _, cx| {
                match ev.keystroke.key.as_str() {
                    "escape" => {
                        this.track_modal_open = false;
                        this.track_modal_error = None;
                        cx.notify();
                    }
                    "enter" => {
                        this.submit_track_modal(cx);
                    }
                    _ => {}
                }
            }))
            .child(
                div()
                    .id("upd-track-modal-card")
                    .w(px(modal_w))
                    .p(px(18.0))
                    .rounded(px(SHAPE_LG))
                    .bg(theme.surface_low)
                    .border_1()
                    .border_color(theme.border_strong)
                    .shadow_lg()
                    .flex()
                    .flex_col()
                    .gap(px(12.0))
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
                                    .child(
                                        div()
                                            .w(px(26.0))
                                            .h(px(26.0))
                                            .rounded(px(SHAPE_SM))
                                            .bg(theme.accent.opacity(0.14))
                                            .flex()
                                            .items_center()
                                            .justify_center()
                                            .child(Self::render_icon(
                                                IconName::Package,
                                                14.0,
                                                theme.accent,
                                            )),
                                    )
                                    .child(
                                        div()
                                            .text_size(px(14.5))
                                            .font_weight(FontWeight::SEMIBOLD)
                                            .text_color(theme.text_primary)
                                            .child(t(
                                                lang,
                                                "追踪 GitHub 软件仓库",
                                                "Track GitHub Repository",
                                            )),
                                    ),
                            )
                            .child(
                                div()
                                    .id("upd-track-close")
                                    .w(px(24.0))
                                    .h(px(24.0))
                                    .rounded(px(SHAPE_SM))
                                    .cursor_pointer()
                                    .hover(move |s| s.bg(btn_hover_bg))
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .child(Self::render_icon(IconName::X, 14.0, theme.text_muted))
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.track_modal_open = false;
                                        this.track_modal_error = None;
                                        cx.notify();
                                    })),
                            ),
                    )
                    .child(
                        div()
                            .text_size(px(12.0))
                            .text_color(theme.text_secondary)
                            .child(t(
                                lang,
                                "粘贴 owner/repo 或 GitHub 仓库链接，按 Enter 添加、Esc 取消。",
                                "Paste owner/repo or a GitHub URL. Press Enter to add, Esc to cancel.",
                            )),
                    )
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap(px(4.0))
                            .child(
                                div()
                                    .text_size(px(11.5))
                                    .font_weight(FontWeight::MEDIUM)
                                    .text_color(theme.text_secondary)
                                    .child(t(lang, "GitHub 仓库 *", "GitHub Repository *")),
                            )
                            .child(
                                div()
                                    .w_full()
                                    .px(px(10.0))
                                    .py(px(6.0))
                                    .rounded(px(SHAPE_SM))
                                    .bg(theme.surface_high)
                                    .border_1()
                                    .border_color(theme.border_subtle)
                                    .text_size(px(12.5))
                                    .text_color(theme.text_primary)
                                    .child(Input::new(&self.track_repo_input)),
                            ),
                    )
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap(px(4.0))
                            .child(
                                div()
                                    .text_size(px(11.5))
                                    .font_weight(FontWeight::MEDIUM)
                                    .text_color(theme.text_secondary)
                                    .child(t(
                                        lang,
                                        "本地目标路径（可选）",
                                        "Local Target Path (optional)",
                                    )),
                            )
                            .child(
                                div()
                                    .w_full()
                                    .px(px(10.0))
                                    .py(px(6.0))
                                    .rounded(px(SHAPE_SM))
                                    .bg(theme.surface_high)
                                    .border_1()
                                    .border_color(theme.border_subtle)
                                    .text_size(px(12.5))
                                    .text_color(theme.text_primary)
                                    .child(Input::new(&self.track_path_input)),
                            ),
                    )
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
                                    .child(t(lang, "安装包类型", "Target Type")),
                            )
                            .child(
                                div()
                                    .flex()
                                    .flex_row()
                                    .flex_wrap()
                                    .gap(px(6.0))
                                    .children(target_kinds.into_iter().enumerate().map(
                                        |(idx, (kind, label))| {
                                            let active = self.track_target_kind == kind;
                                            div()
                                                .id(("upd-kind-chip", idx))
                                                .px(px(9.0))
                                                .py(px(4.5))
                                                .rounded(px(SHAPE_SM))
                                                .bg(if active {
                                                    theme.accent.opacity(0.16)
                                                } else {
                                                    theme.surface_high
                                                })
                                                .border_1()
                                                .border_color(if active {
                                                    theme.accent
                                                } else {
                                                    theme.border_subtle
                                                })
                                                .cursor_pointer()
                                                .hover(move |s| {
                                                    s.border_color(if active {
                                                        theme.accent
                                                    } else {
                                                        btn_hover_border
                                                    })
                                                    .bg(if active {
                                                        theme.accent.opacity(0.22)
                                                    } else {
                                                        btn_hover_bg
                                                    })
                                                })
                                                .text_size(px(11.5))
                                                .font_weight(if active {
                                                    FontWeight::SEMIBOLD
                                                } else {
                                                    FontWeight::NORMAL
                                                })
                                                .text_color(if active {
                                                    theme.accent
                                                } else {
                                                    theme.text_secondary
                                                })
                                                .child(label)
                                                .on_click(cx.listener(move |this, _, _, cx| {
                                                    this.track_target_kind = kind;
                                                    cx.notify();
                                                }))
                                        },
                                    )),
                            ),
                    )
                    .child(
                        div()
                            .id("upd-track-prerelease-toggle")
                            .px(px(9.0))
                            .py(px(7.0))
                            .rounded(px(SHAPE_SM))
                            .bg(if self.track_include_prerelease {
                                theme.accent.opacity(0.12)
                            } else {
                                theme.surface_high
                            })
                            .border_1()
                            .border_color(if self.track_include_prerelease {
                                theme.accent.opacity(0.42)
                            } else {
                                theme.border_subtle
                            })
                            .cursor_pointer()
                            .flex()
                            .flex_row()
                            .items_center()
                            .justify_between()
                            .child(
                                div()
                                    .flex()
                                    .flex_col()
                                    .gap(px(1.0))
                                    .child(
                                        div()
                                            .text_size(px(11.5))
                                            .font_weight(FontWeight::MEDIUM)
                                            .text_color(theme.text_primary)
                                            .child(t(
                                                lang,
                                                "包含预发布版本 (Pre-release)",
                                                "Include Pre-releases",
                                            )),
                                    )
                                    .child(
                                        div()
                                            .text_size(px(10.5))
                                            .text_color(theme.text_muted)
                                            .child(t(
                                                lang,
                                                "允许跟踪 Beta / RC / Nightly 标签",
                                                "Track Beta / RC / Nightly release tags",
                                            )),
                                    ),
                            )
                            .child(
                                div()
                                    .w(px(16.0))
                                    .h(px(16.0))
                                    .rounded(px(4.0))
                                    .bg(if self.track_include_prerelease {
                                        theme.accent
                                    } else {
                                        theme.surface_low
                                    })
                                    .border_1()
                                    .border_color(if self.track_include_prerelease {
                                        theme.accent
                                    } else {
                                        theme.border_subtle
                                    })
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .when(self.track_include_prerelease, |s| {
                                        s.child(Self::render_icon(
                                            IconName::Check,
                                            10.0,
                                            theme.on_accent,
                                        ))
                                    }),
                            )
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.track_include_prerelease = !this.track_include_prerelease;
                                cx.notify();
                            })),
                    )
                    .when_some(self.track_modal_error.clone(), |el, err| {
                        el.child(
                            div()
                                .px(px(9.0))
                                .py(px(6.0))
                                .rounded(px(SHAPE_SM))
                                .bg(theme.status_critical_bg)
                                .border_1()
                                .border_color(theme.status_critical.opacity(0.35))
                                .text_size(px(11.5))
                                .text_color(theme.status_critical)
                                .child(SharedString::from(err)),
                        )
                    })
                    .child(
                        div()
                            .pt(px(2.0))
                            .flex()
                            .flex_row()
                            .items_center()
                            .justify_end()
                            .gap(px(8.0))
                            .child(
                                div()
                                    .id("upd-track-cancel")
                                    .px(px(13.0))
                                    .py(px(6.5))
                                    .rounded(px(SHAPE_SM))
                                    .bg(theme.surface_high)
                                    .border_1()
                                    .border_color(theme.border_subtle)
                                    .cursor_pointer()
                                    .hover(move |s| {
                                        s.bg(btn_hover_bg)
                                            .border_color(btn_hover_border)
                                            .text_color(btn_hover_fg)
                                    })
                                    .text_size(px(12.0))
                                    .font_weight(FontWeight::MEDIUM)
                                    .text_color(theme.text_secondary)
                                    .child(t(lang, "取消", "Cancel"))
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.track_modal_open = false;
                                        this.track_modal_error = None;
                                        cx.notify();
                                    })),
                            )
                            .child(
                                div()
                                    .id("upd-track-submit")
                                    .px(px(14.0))
                                    .py(px(6.5))
                                    .rounded(px(SHAPE_SM))
                                    .bg(theme.accent)
                                    .when(!is_dark, |s| s.shadow_xs())
                                    .cursor_pointer()
                                    .hover(move |s| s.bg(accent_hover_bg))
                                    .text_size(px(12.0))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(theme.on_accent)
                                    .child(t(lang, "添加追踪", "Add Tracker"))
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.submit_track_modal(cx);
                                    })),
                            ),
                    ),
            )
            .into_any_element()
    }

    pub(super) fn render_bind_repo_modal(
        &self,
        target: &ThirdPartySoftwareItem,
        vw: f32,
        lang: AppLanguage,
        theme: &ThemePalette,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let max_modal_w = (vw - 32.0).max(260.0);
        let modal_w = (vw - 48.0).clamp(320.0_f32.min(max_modal_w), 450.0_f32.min(max_modal_w));
        let is_dark = theme.is_dark;
        let btn_hover_bg = theme.surface_highest;
        let btn_hover_border = theme.border_strong;
        let btn_hover_fg = theme.text_primary;
        let accent_hover_bg = theme.accent.opacity(0.88);
        let target_for_key = target.clone();
        let target_for_btn = target.clone();
        let icon_el = Self::render_third_party_icon(target, 28.0, theme);

        div()
            .id("upd-bind-modal-backdrop")
            .absolute()
            .inset_0()
            .bg(theme.scrim)
            .flex()
            .items_center()
            .justify_center()
            .p(px(16.0))
            .on_key_down(cx.listener(move |this, ev: &KeyDownEvent, _, cx| {
                match ev.keystroke.key.as_str() {
                    "escape" => {
                        this.bind_target = None;
                        this.bind_modal_error = None;
                        cx.notify();
                    }
                    "enter" => {
                        this.submit_bind_modal(target_for_key.clone(), cx);
                    }
                    _ => {}
                }
            }))
            .child(
                div()
                    .id("upd-bind-modal-card")
                    .w(px(modal_w))
                    .p(px(18.0))
                    .rounded(px(SHAPE_LG))
                    .bg(theme.surface_low)
                    .border_1()
                    .border_color(theme.border_strong)
                    .shadow_lg()
                    .flex()
                    .flex_col()
                    .gap(px(12.0))
                    .child(
                        div()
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
                                    .gap(px(8.0))
                                    .child(icon_el)
                                    .child(
                                        div()
                                            .text_size(px(14.5))
                                            .font_weight(FontWeight::SEMIBOLD)
                                            .text_color(theme.text_primary)
                                            .child(SharedString::from(format!(
                                                "{} {}",
                                                t(lang, "绑定 GitHub 仓库：", "Bind GitHub Repo:"),
                                                target.name
                                            ))),
                                    ),
                            )
                            .child(
                                div()
                                    .id("upd-bind-close")
                                    .w(px(24.0))
                                    .h(px(24.0))
                                    .rounded(px(SHAPE_SM))
                                    .cursor_pointer()
                                    .hover(move |s| s.bg(btn_hover_bg))
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .child(Self::render_icon(IconName::X, 14.0, theme.text_muted))
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.bind_target = None;
                                        this.bind_modal_error = None;
                                        cx.notify();
                                    })),
                            ),
                    )
                    .child(
                        div()
                            .text_size(px(12.0))
                            .text_color(theme.text_secondary)
                            .child(t(
                                lang,
                                "粘贴 owner/repo 或 GitHub 链接，按 Enter 保存并检查更新，Esc 取消。",
                                "Paste owner/repo or a GitHub URL. Press Enter to bind & check, Esc to cancel.",
                            )),
                    )
                    .child(
                        div()
                            .w_full()
                            .px(px(10.0))
                            .py(px(6.0))
                            .rounded(px(SHAPE_SM))
                            .bg(theme.surface_high)
                            .border_1()
                            .border_color(theme.border_subtle)
                            .text_size(px(12.5))
                            .text_color(theme.text_primary)
                            .child(Input::new(&self.bind_repo_input)),
                    )
                    .when_some(self.bind_modal_error.clone(), |el, err| {
                        el.child(
                            div()
                                .px(px(9.0))
                                .py(px(6.0))
                                .rounded(px(SHAPE_SM))
                                .bg(theme.status_critical_bg)
                                .border_1()
                                .border_color(theme.status_critical.opacity(0.35))
                                .text_size(px(11.5))
                                .text_color(theme.status_critical)
                                .child(SharedString::from(err)),
                        )
                    })
                    .child(
                        div()
                            .pt(px(2.0))
                            .flex()
                            .flex_row()
                            .items_center()
                            .justify_end()
                            .gap(px(8.0))
                            .child(
                                div()
                                    .id("upd-bind-cancel")
                                    .px(px(13.0))
                                    .py(px(6.5))
                                    .rounded(px(SHAPE_SM))
                                    .bg(theme.surface_high)
                                    .border_1()
                                    .border_color(theme.border_subtle)
                                    .cursor_pointer()
                                    .hover(move |s| {
                                        s.bg(btn_hover_bg)
                                            .border_color(btn_hover_border)
                                            .text_color(btn_hover_fg)
                                    })
                                    .text_size(px(12.0))
                                    .font_weight(FontWeight::MEDIUM)
                                    .text_color(theme.text_secondary)
                                    .child(t(lang, "取消", "Cancel"))
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.bind_target = None;
                                        this.bind_modal_error = None;
                                        cx.notify();
                                    })),
                            )
                            .child(
                                div()
                                    .id("upd-bind-submit")
                                    .px(px(14.0))
                                    .py(px(6.5))
                                    .rounded(px(SHAPE_SM))
                                    .bg(theme.accent)
                                    .when(!is_dark, |s| s.shadow_xs())
                                    .cursor_pointer()
                                    .hover(move |s| s.bg(accent_hover_bg))
                                    .text_size(px(12.0))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(theme.on_accent)
                                    .child(t(lang, "保存并检查更新", "Bind & Check"))
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.submit_bind_modal(target_for_btn.clone(), cx);
                                    })),
                            ),
                    ),
            )
            .into_any_element()
    }

    pub(super) fn render_local_pkg_modal(
        &self,
        target: &ThirdPartySoftwareItem,
        vw: f32,
        lang: AppLanguage,
        theme: &ThemePalette,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let max_modal_w = (vw - 32.0).max(260.0);
        let modal_w = (vw - 48.0).clamp(320.0_f32.min(max_modal_w), 480.0_f32.min(max_modal_w));
        let is_dark = theme.is_dark;
        let btn_hover_bg = theme.surface_highest;
        let btn_hover_border = theme.border_strong;
        let btn_hover_fg = theme.text_primary;
        let accent_hover_bg = theme.accent.opacity(0.88);
        let target_for_key = target.clone();
        let target_for_btn = target.clone();
        let icon_el = Self::render_third_party_icon(target, 28.0, theme);
        let install_dest = target.local_path.as_ref().map(|p| p.display().to_string());

        div()
            .id("upd-localpkg-modal-backdrop")
            .absolute()
            .inset_0()
            .bg(theme.scrim)
            .flex()
            .items_center()
            .justify_center()
            .p(px(16.0))
            .on_key_down(cx.listener(move |this, ev: &KeyDownEvent, _, cx| {
                match ev.keystroke.key.as_str() {
                    "escape" => {
                        this.local_pkg_target = None;
                        this.local_pkg_modal_error = None;
                        cx.notify();
                    }
                    "enter" => {
                        this.submit_local_pkg_modal(target_for_key.clone(), cx);
                    }
                    _ => {}
                }
            }))
            .child(
                div()
                    .id("upd-localpkg-modal-card")
                    .w(px(modal_w))
                    .p(px(18.0))
                    .rounded(px(SHAPE_LG))
                    .bg(theme.surface_low)
                    .border_1()
                    .border_color(theme.border_strong)
                    .shadow_lg()
                    .flex()
                    .flex_col()
                    .gap(px(12.0))
                    .child(
                        div()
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
                                    .gap(px(8.0))
                                    .child(icon_el)
                                    .child(
                                        div()
                                            .text_size(px(14.5))
                                            .font_weight(FontWeight::SEMIBOLD)
                                            .text_color(theme.text_primary)
                                            .child(SharedString::from(format!(
                                                "{} — {}",
                                                t(lang, "本地包升级", "Local Package Upgrade"),
                                                target.name
                                            ))),
                                    ),
                            )
                            .child(
                                div()
                                    .id("upd-localpkg-close")
                                    .p(px(4.0))
                                    .rounded(px(SHAPE_SM))
                                    .cursor_pointer()
                                    .hover(move |s| s.bg(btn_hover_bg))
                                    .child(Self::render_icon(
                                        IconName::Close,
                                        14.0,
                                        theme.text_muted,
                                    ))
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.local_pkg_target = None;
                                        this.local_pkg_modal_error = None;
                                        cx.notify();
                                    })),
                            ),
                    )
                    .child(
                        div()
                            .text_size(px(11.5))
                            .text_color(theme.text_secondary)
                            .child(t(
                                lang,
                                "输入已从官网下载的 .tar.gz / .tar.xz / .zip / .deb / .rpm / .AppImage 本地路径，将自动校验格式并原子替换（保留原有配置与回滚备份）。",
                                "Enter the local path to a downloaded .tar.gz / .tar.xz / .zip / .deb / .rpm / .AppImage package. Coolview verifies magic bytes and performs an atomic upgrade with rollback backup.",
                            )),
                    )
                    .when_some(install_dest, |el, dest| {
                        el.child(
                            div()
                                .px(px(10.0))
                                .py(px(6.0))
                                .rounded(px(SHAPE_SM))
                                .bg(theme.surface_high)
                                .border_1()
                                .border_color(theme.border_subtle)
                                .text_size(px(11.0))
                                .text_color(theme.text_muted)
                                .child(SharedString::from(format!(
                                    "{}: {dest}",
                                    t(lang, "目标安装位置", "Install Target")
                                ))),
                        )
                    })
                    .child(Input::new(&self.local_pkg_path_input))
                    .when_some(self.local_pkg_modal_error.clone(), |el, err| {
                        el.child(
                            div()
                                .px(px(10.0))
                                .py(px(7.0))
                                .rounded(px(SHAPE_SM))
                                .bg(theme.status_critical.opacity(0.12))
                                .border_1()
                                .border_color(theme.status_critical.opacity(0.35))
                                .text_size(px(11.5))
                                .text_color(theme.status_critical)
                                .child(SharedString::from(err)),
                        )
                    })
                    .child(
                        div()
                            .flex()
                            .flex_row()
                            .items_center()
                            .justify_end()
                            .gap(px(8.0))
                            .child(
                                div()
                                    .id("upd-localpkg-cancel")
                                    .px(px(13.0))
                                    .py(px(6.5))
                                    .rounded(px(SHAPE_SM))
                                    .bg(theme.surface_high)
                                    .border_1()
                                    .border_color(theme.border_subtle)
                                    .cursor_pointer()
                                    .hover(move |s| {
                                        s.bg(btn_hover_bg)
                                            .border_color(btn_hover_border)
                                            .text_color(btn_hover_fg)
                                    })
                                    .text_size(px(12.0))
                                    .font_weight(FontWeight::MEDIUM)
                                    .text_color(theme.text_secondary)
                                    .child(t(lang, "取消", "Cancel"))
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.local_pkg_target = None;
                                        this.local_pkg_modal_error = None;
                                        cx.notify();
                                    })),
                            )
                            .child(
                                div()
                                    .id("upd-localpkg-submit")
                                    .px(px(14.0))
                                    .py(px(6.5))
                                    .rounded(px(SHAPE_SM))
                                    .bg(theme.accent)
                                    .when(!is_dark, |s| s.shadow_xs())
                                    .cursor_pointer()
                                    .hover(move |s| s.bg(accent_hover_bg))
                                    .text_size(px(12.0))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(theme.on_accent)
                                    .child(t(lang, "开始升级", "Apply Upgrade"))
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.submit_local_pkg_modal(target_for_btn.clone(), cx);
                                    })),
                            ),
                    ),
            )
            .into_any_element()
    }
}
