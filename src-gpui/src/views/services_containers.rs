//! Lightweight Docker / Podman / Distrobox container management pane for `ServicesView`.

use coolview_app::{AppLanguage, ContainerAction, ContainerInventory, ContainerRuntime};
use gpui_kit::{
    Context, FontWeight, InteractiveElement, IntoElement, ParentElement, SharedString,
    StatefulInteractiveElement, Styled, assets::IconName, div, prelude::FluentBuilder, px,
};

use crate::i18n::t;
use crate::theme::{SHAPE_LG, SHAPE_MD, SHAPE_SM, SHAPE_XS, ThemePalette, mono_font_family};

use super::ServicesView;

impl ServicesView {
    pub fn open_containers(&mut self, cx: &mut Context<Self>) {
        self.active_tab = super::ServicesTab::Containers;
        let needs_load = self.telemetry.read(cx).containers_inventory.is_none();
        if needs_load {
            self.telemetry.update(cx, |s, cx| s.refresh_containers(cx));
        }
        cx.notify();
    }

    #[allow(clippy::too_many_arguments)]
    pub(super) fn render_containers_pane(
        &self,
        inventory: Option<&ContainerInventory>,
        loading: bool,
        busy_id: Option<&str>,
        log_target: Option<&str>,
        log_text: &str,
        lang: AppLanguage,
        theme: &ThemePalette,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let query = self.search_query.trim().to_lowercase();
        let all_containers = inventory.map(|i| i.containers.as_slice()).unwrap_or(&[]);
        let runtimes = inventory
            .map(|i| i.available_runtimes.as_slice())
            .unwrap_or(&[]);
        let filtered: Vec<_> = all_containers
            .iter()
            .filter(|c| {
                if query.is_empty() {
                    return true;
                }
                c.name.to_lowercase().contains(&query)
                    || c.image.to_lowercase().contains(&query)
                    || c.ports.to_lowercase().contains(&query)
                    || c.runtime.label().to_lowercase().contains(&query)
            })
            .collect();

        let running_count = all_containers.iter().filter(|c| c.running).count();
        let total_count = all_containers.len();
        let has_oci_runtime = runtimes
            .iter()
            .any(|r| matches!(r, ContainerRuntime::Docker | ContainerRuntime::Podman));
        let prune_runtime = if runtimes.contains(&ContainerRuntime::Docker) {
            ContainerRuntime::Docker
        } else {
            ContainerRuntime::Podman
        };
        let confirm_prune = self.confirm_container_prune;

        let mut header_actions = div().flex().flex_row().items_center().gap(px(8.0));

        if has_oci_runtime {
            if confirm_prune {
                header_actions = header_actions
                    .child(
                        div()
                            .id("svc-containers-prune-confirm")
                            .cursor_pointer()
                            .px(px(10.0))
                            .py(px(5.0))
                            .rounded(px(SHAPE_SM))
                            .bg(theme.status_critical.opacity(if theme.is_dark {
                                0.22
                            } else {
                                0.14
                            }))
                            .border_1()
                            .border_color(theme.status_critical.opacity(0.45))
                            .text_size(px(11.5))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(theme.status_critical)
                            .child(t(
                                lang,
                                "确认清理悬空镜像与构建缓存",
                                "Confirm Prune Dangling Cache",
                            ))
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.confirm_container_prune = false;
                                this.telemetry.update(cx, |s, cx| {
                                    s.prune_container_cache_async(prune_runtime, cx)
                                });
                            })),
                    )
                    .child(
                        div()
                            .id("svc-containers-prune-cancel")
                            .cursor_pointer()
                            .px(px(8.0))
                            .py(px(5.0))
                            .rounded(px(SHAPE_SM))
                            .bg(theme.surface_high)
                            .border_1()
                            .border_color(theme.border_subtle)
                            .text_size(px(11.5))
                            .text_color(theme.text_secondary)
                            .child(t(lang, "取消", "Cancel"))
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.confirm_container_prune = false;
                                cx.notify();
                            })),
                    );
            } else {
                header_actions = header_actions.child(
                    div()
                        .id("svc-containers-prune-btn")
                        .cursor_pointer()
                        .px(px(10.0))
                        .py(px(5.0))
                        .rounded(px(SHAPE_SM))
                        .bg(theme.surface_high)
                        .border_1()
                        .border_color(theme.border_subtle)
                        .hover(|s| s.border_color(theme.status_warning.opacity(0.55)))
                        .flex()
                        .flex_row()
                        .items_center()
                        .gap(px(5.0))
                        .text_size(px(11.5))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(theme.text_primary)
                        .child(IconName::Delete)
                        .child(t(lang, "清理悬空镜像缓存", "Prune Dangling Cache"))
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.confirm_container_prune = true;
                            cx.notify();
                        })),
                );
            }
        }

        header_actions = header_actions.child(
            div()
                .id("svc-containers-refresh-btn")
                .cursor_pointer()
                .px(px(10.0))
                .py(px(5.0))
                .rounded(px(SHAPE_SM))
                .bg(theme.surface_high)
                .border_1()
                .border_color(theme.border_subtle)
                .hover(|s| s.border_color(theme.accent.opacity(0.55)))
                .flex()
                .flex_row()
                .items_center()
                .gap(px(5.0))
                .text_size(px(11.5))
                .font_weight(FontWeight::MEDIUM)
                .text_color(theme.text_primary)
                .child(IconName::RefreshCw)
                .child(if loading {
                    t(lang, "刷新中...", "Refreshing...")
                } else {
                    t(lang, "刷新容器", "Refresh")
                })
                .on_click(cx.listener(|this, _, _, cx| {
                    this.telemetry.update(cx, |s, cx| s.refresh_containers(cx));
                })),
        );

        let runtime_summary = if runtimes.is_empty() {
            t(lang, "未检测到运行环境", "No runtime detected").to_string()
        } else {
            runtimes
                .iter()
                .map(|r| r.label())
                .collect::<Vec<_>>()
                .join(" · ")
        };

        let mut root = div()
            .flex_1()
            .min_h_0()
            .flex()
            .flex_col()
            .gap(px(12.0))
            .overflow_hidden()
            .child(
                div()
                    .flex_shrink_0()
                    .p(px(14.0))
                    .rounded(px(SHAPE_LG))
                    .bg(theme.surface_container)
                    .border_1()
                    .border_color(theme.border_subtle)
                    .flex()
                    .flex_row()
                    .flex_wrap()
                    .items_center()
                    .justify_between()
                    .gap(px(10.0))
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap(px(3.0))
                            .child(
                                div()
                                    .flex()
                                    .flex_row()
                                    .items_center()
                                    .gap(px(8.0))
                                    .text_size(px(14.5))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(theme.text_primary)
                                    .child(t(
                                        lang,
                                        "轻量容器与开发盒面板",
                                        "Lightweight Containers & Distrobox",
                                    ))
                                    .child(
                                        div()
                                            .px(px(7.0))
                                            .py(px(1.5))
                                            .rounded(px(SHAPE_XS))
                                            .bg(theme.accent.opacity(if theme.is_dark {
                                                0.16
                                            } else {
                                                0.11
                                            }))
                                            .text_size(px(10.5))
                                            .font_weight(FontWeight::SEMIBOLD)
                                            .text_color(theme.accent)
                                            .child(format!("{running_count}/{total_count}")),
                                    ),
                            )
                            .child(
                                div()
                                    .text_size(px(11.5))
                                    .text_color(theme.text_muted)
                                    .child(SharedString::from(format!(
                                        "{}: {runtime_summary}{}",
                                        t(lang, "已检测运行时", "Detected runtimes"),
                                        inventory
                                            .and_then(|i| i.reclaimable_summary.as_deref())
                                            .map(|s| format!("  ·  {s}"))
                                            .unwrap_or_default()
                                    ))),
                            ),
                    )
                    .child(header_actions),
            );

        if let Some(err) = inventory.and_then(|i| i.error.as_deref()) {
            root = root.child(
                div()
                    .flex_shrink_0()
                    .px(px(12.0))
                    .py(px(8.0))
                    .rounded(px(SHAPE_MD))
                    .bg(theme
                        .status_warning
                        .opacity(if theme.is_dark { 0.14 } else { 0.10 }))
                    .border_1()
                    .border_color(theme.status_warning.opacity(0.32))
                    .text_size(px(11.5))
                    .text_color(theme.status_warning)
                    .child(SharedString::from(err.to_string())),
            );
        }

        if let Some(target) = log_target {
            root = root.child(
                div()
                    .flex_shrink_0()
                    .p(px(12.0))
                    .rounded(px(SHAPE_LG))
                    .bg(theme.surface_container)
                    .border_1()
                    .border_color(theme.border_strong)
                    .flex()
                    .flex_col()
                    .gap(px(8.0))
                    .child(
                        div()
                            .flex()
                            .flex_row()
                            .items_center()
                            .justify_between()
                            .child(
                                div()
                                    .text_size(px(12.0))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(theme.text_primary)
                                    .child(SharedString::from(format!(
                                        "{}: {target}",
                                        t(lang, "容器日志", "Container Logs")
                                    ))),
                            )
                            .child(
                                div()
                                    .id("svc-container-log-close")
                                    .cursor_pointer()
                                    .px(px(8.0))
                                    .py(px(3.0))
                                    .rounded(px(SHAPE_XS))
                                    .bg(theme.surface_high)
                                    .text_size(px(11.0))
                                    .text_color(theme.text_secondary)
                                    .child(t(lang, "关闭", "Close"))
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.telemetry
                                            .update(cx, |s, cx| s.clear_container_logs(cx));
                                    })),
                            ),
                    )
                    .child(
                        div()
                            .id("svc-container-log-scroll")
                            .max_h(px(180.0))
                            .overflow_y_scroll()
                            .p(px(10.0))
                            .rounded(px(SHAPE_SM))
                            .bg(theme.surface_low)
                            .font_family(mono_font_family())
                            .text_size(px(11.0))
                            .text_color(theme.text_secondary)
                            .child(SharedString::from(log_text.to_string())),
                    ),
            );
        }

        if loading && inventory.is_none() {
            root = root.child(
                div()
                    .flex_1()
                    .flex()
                    .items_center()
                    .justify_center()
                    .text_size(px(13.0))
                    .text_color(theme.text_muted)
                    .child(t(
                        lang,
                        "正在探测本机 Docker / Podman / Distrobox 容器...",
                        "Probing local Docker / Podman / Distrobox containers...",
                    )),
            );
            return root;
        }

        if filtered.is_empty() {
            let empty_title = if runtimes.is_empty() {
                t(
                    lang,
                    "未检测到 Docker、Podman 或 Distrobox",
                    "No Docker, Podman, or Distrobox Found",
                )
            } else {
                t(lang, "当前没有匹配的容器", "No Matching Containers")
            };
            let empty_sub = if runtimes.is_empty() {
                t(
                    lang,
                    "安装并启动 docker / podman / distrobox 后，即可在此一键启停容器、查看日志、进入终端并回收悬空缓存。",
                    "Install docker, podman, or distrobox to start/stop containers, inspect logs, open shells, and prune dangling caches here.",
                )
            } else {
                t(
                    lang,
                    "点击右上角“刷新容器”重新探测，或清空顶部的搜索关键字。",
                    "Click Refresh to probe again or clear the search query.",
                )
            };
            root = root.child(
                div()
                    .flex_1()
                    .rounded(px(SHAPE_LG))
                    .bg(theme.surface_container)
                    .border_1()
                    .border_color(theme.border_subtle)
                    .flex()
                    .flex_col()
                    .items_center()
                    .justify_center()
                    .gap(px(6.0))
                    .p(px(24.0))
                    .child(
                        div()
                            .text_size(px(14.0))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(theme.text_primary)
                            .child(empty_title),
                    )
                    .child(
                        div()
                            .text_size(px(12.0))
                            .text_color(theme.text_muted)
                            .child(empty_sub),
                    ),
            );
            return root;
        }

        let mut list = div()
            .id("svc-containers-list")
            .flex_1()
            .min_h_0()
            .overflow_y_scroll()
            .flex()
            .flex_col()
            .gap(px(8.0));

        for (idx, c) in filtered.into_iter().enumerate() {
            let runtime = c.runtime;
            let target_id = if runtime == ContainerRuntime::Distrobox {
                c.name.clone()
            } else {
                c.id.clone()
            };
            let is_busy = busy_id == Some(target_id.as_str());
            let status_color = if c.running {
                theme.status_healthy
            } else {
                theme.text_muted
            };
            let runtime_color = match runtime {
                ContainerRuntime::Docker => theme.accent,
                ContainerRuntime::Podman => theme.status_warning,
                ContainerRuntime::Distrobox => theme.status_healthy,
            };

            let toggle_action = if c.running {
                ContainerAction::Stop
            } else {
                ContainerAction::Start
            };
            let toggle_label = if c.running {
                t(lang, "停止", "Stop")
            } else {
                t(lang, "启动", "Start")
            };

            let id_toggle = target_id.clone();
            let id_restart = target_id.clone();
            let id_logs = target_id.clone();
            let id_shell = if runtime == ContainerRuntime::Distrobox {
                c.name.clone()
            } else {
                c.id.clone()
            };

            let mut row_info = div()
                .flex_1()
                .min_w_0()
                .flex()
                .flex_col()
                .gap(px(4.0))
                .child(
                    div()
                        .flex()
                        .flex_row()
                        .flex_wrap()
                        .items_center()
                        .gap(px(7.0))
                        .child(
                            div()
                                .w(px(7.5))
                                .h(px(7.5))
                                .rounded(px(99.0))
                                .bg(status_color),
                        )
                        .child(
                            div()
                                .text_size(px(13.0))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(theme.text_primary)
                                .child(SharedString::from(c.name.clone())),
                        )
                        .child(
                            div()
                                .px(px(6.0))
                                .py(px(1.5))
                                .rounded(px(SHAPE_XS))
                                .bg(runtime_color.opacity(if theme.is_dark { 0.16 } else { 0.11 }))
                                .text_size(px(10.0))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(runtime_color)
                                .child(runtime.label()),
                        )
                        .child(
                            div()
                                .font_family(mono_font_family())
                                .text_size(px(11.0))
                                .text_color(theme.text_muted)
                                .child(SharedString::from(c.image.clone())),
                        ),
                )
                .child(
                    div()
                        .flex()
                        .flex_row()
                        .flex_wrap()
                        .items_center()
                        .gap(px(10.0))
                        .text_size(px(11.0))
                        .text_color(theme.text_secondary)
                        .child(SharedString::from(c.status.clone()))
                        .when(!c.ports.is_empty(), |el| {
                            el.child(
                                div()
                                    .font_family(mono_font_family())
                                    .text_size(px(10.5))
                                    .text_color(theme.accent)
                                    .child(SharedString::from(c.ports.clone())),
                            )
                        }),
                );

            if is_busy {
                row_info =
                    row_info.child(div().text_size(px(10.5)).text_color(theme.accent).child(t(
                        lang,
                        "正在执行操作...",
                        "Applying action...",
                    )));
            }

            let actions = div()
                .flex_shrink_0()
                .flex()
                .flex_row()
                .items_center()
                .gap(px(6.0))
                .child(
                    div()
                        .id(("svc-ct-toggle", idx))
                        .cursor_pointer()
                        .px(px(9.0))
                        .py(px(4.5))
                        .rounded(px(SHAPE_SM))
                        .bg(if c.running {
                            theme
                                .status_warning
                                .opacity(if theme.is_dark { 0.16 } else { 0.11 })
                        } else {
                            theme
                                .status_healthy
                                .opacity(if theme.is_dark { 0.16 } else { 0.11 })
                        })
                        .border_1()
                        .border_color(if c.running {
                            theme.status_warning.opacity(0.32)
                        } else {
                            theme.status_healthy.opacity(0.32)
                        })
                        .text_size(px(11.0))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(if c.running {
                            theme.status_warning
                        } else {
                            theme.status_healthy
                        })
                        .child(toggle_label)
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.telemetry.update(cx, |s, cx| {
                                s.run_container_action(
                                    runtime,
                                    id_toggle.clone(),
                                    toggle_action,
                                    cx,
                                )
                            });
                        })),
                )
                .child(
                    div()
                        .id(("svc-ct-restart", idx))
                        .cursor_pointer()
                        .px(px(8.0))
                        .py(px(4.5))
                        .rounded(px(SHAPE_SM))
                        .bg(theme.surface_high)
                        .border_1()
                        .border_color(theme.border_subtle)
                        .text_size(px(11.0))
                        .text_color(theme.text_primary)
                        .child(t(lang, "重启", "Restart"))
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.telemetry.update(cx, |s, cx| {
                                s.run_container_action(
                                    runtime,
                                    id_restart.clone(),
                                    ContainerAction::Restart,
                                    cx,
                                )
                            });
                        })),
                )
                .child(
                    div()
                        .id(("svc-ct-logs", idx))
                        .cursor_pointer()
                        .px(px(8.0))
                        .py(px(4.5))
                        .rounded(px(SHAPE_SM))
                        .bg(theme.surface_high)
                        .border_1()
                        .border_color(theme.border_subtle)
                        .text_size(px(11.0))
                        .text_color(theme.text_primary)
                        .child(t(lang, "日志", "Logs"))
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.telemetry.update(cx, |s, cx| {
                                s.fetch_container_logs_async(runtime, id_logs.clone(), cx)
                            });
                        })),
                )
                .child(
                    div()
                        .id(("svc-ct-shell", idx))
                        .cursor_pointer()
                        .px(px(8.0))
                        .py(px(4.5))
                        .rounded(px(SHAPE_SM))
                        .bg(theme
                            .accent
                            .opacity(if theme.is_dark { 0.16 } else { 0.11 }))
                        .border_1()
                        .border_color(theme.accent.opacity(0.32))
                        .text_size(px(11.0))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(theme.accent)
                        .child(t(lang, "终端", "Shell"))
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.telemetry.update(cx, |s, cx| {
                                s.open_container_shell_action(runtime, id_shell.clone(), cx)
                            });
                        })),
                );

            list = list.child(
                div()
                    .p(px(12.0))
                    .rounded(px(SHAPE_MD))
                    .bg(theme.surface_container)
                    .border_1()
                    .border_color(theme.border_subtle)
                    .hover(|s| s.border_color(theme.border_strong))
                    .flex()
                    .flex_row()
                    .flex_wrap()
                    .items_center()
                    .justify_between()
                    .gap(px(10.0))
                    .child(row_info)
                    .child(actions),
            );
        }

        root.child(list)
    }
}
