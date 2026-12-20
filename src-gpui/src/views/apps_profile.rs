//! Machine Profile Snapshot modal (`coolview-profile.toml` export/import/diff/restore)
//! and `.desktop` Launcher & Environment Tweaker modal.

use std::path::PathBuf;

use coolview_app::{
    AppLanguage, DesktopLaunchTweaks, DesktopTweakStatus, InstalledApp, apply_desktop_tweaks,
    load_desktop_tweaks, reset_desktop_tweaks,
};
use coolview_market::RestoreItemStatus;
use gpui_kit::{
    AnyElement, Context, FontWeight, InteractiveElement, IntoElement, KeyDownEvent, ParentElement,
    SharedString, StatefulInteractiveElement, Styled, assets::IconName, component::input::Input,
    div, prelude::FluentBuilder, px,
};

use super::{AppCenterTab, AppsView};
use crate::i18n::t;
use crate::theme::{SHAPE_LG, SHAPE_MD, SHAPE_SM, SHAPE_XS, ThemePalette, mono_font_family};

impl AppsView {
    pub fn open_profile_snapshot_modal(
        &mut self,
        window: &mut gpui_kit::Window,
        cx: &mut Context<Self>,
    ) {
        self.active_tab = AppCenterTab::Installed;
        self.profile_modal_open = true;
        self.profile_modal_error = None;
        let current = self.profile_path_input.read(cx).value().to_string();
        if current.trim().is_empty() {
            self.profile_path_input.update(cx, |input, cx| {
                input.set_value("~/coolview-profile.toml", window, cx);
            });
        }
        cx.notify();
    }

    pub(super) fn open_desktop_tweaker_modal(
        &mut self,
        app: InstalledApp,
        window: &mut gpui_kit::Window,
        cx: &mut Context<Self>,
    ) {
        let Some(ref desktop_path) = app.desktop_file else {
            return;
        };
        match load_desktop_tweaks(desktop_path) {
            Ok(status) => {
                let tweaks = status.tweaks.clone();
                self.tweaker_fcitx5 = tweaks.fcitx5_wayland_ime;
                self.tweaker_dgpu = tweaks.discrete_gpu_offload;
                self.tweaker_proxy_input.update(cx, |inp, cx| {
                    inp.set_value(tweaks.proxy_url, window, cx);
                });
                self.tweaker_scale_input.update(cx, |inp, cx| {
                    inp.set_value(tweaks.hidpi_scale, window, cx);
                });
                self.tweaker_extra_env_input.update(cx, |inp, cx| {
                    inp.set_value(tweaks.extra_env, window, cx);
                });
                self.tweaker_extra_args_input.update(cx, |inp, cx| {
                    inp.set_value(tweaks.extra_args, window, cx);
                });
                self.tweaker_status = Some(status);
                self.tweaker_target = Some(app);
                self.tweaker_error = None;
            }
            Err(err) => {
                self.tweaker_error = Some(err.clone());
                self.telemetry.update(cx, |s, cx| {
                    s.show_toast(err, true, cx);
                });
            }
        }
        cx.notify();
    }

    fn export_profile_from_modal(&mut self, cx: &mut Context<Self>) {
        let path = self.profile_path_input.read(cx).value().to_string();
        let res = self
            .telemetry
            .update(cx, |s, cx| s.export_machine_profile_to_path(path, cx));
        match res {
            Ok(_) => {
                self.profile_modal_error = None;
            }
            Err(err) => {
                self.profile_modal_error = Some(err);
            }
        }
        cx.notify();
    }

    fn load_and_diff_profile_from_modal(&mut self, cx: &mut Context<Self>) {
        let path = self.profile_path_input.read(cx).value().to_string();
        let res = self
            .telemetry
            .read(cx)
            .preview_machine_profile_from_path(&path);
        match res {
            Ok((snap, plan)) => {
                self.profile_selected_ids = plan
                    .items
                    .iter()
                    .filter(|i| i.selected)
                    .map(|i| i.id.clone())
                    .collect();
                self.profile_snapshot = Some(snap);
                self.profile_diff_plan = Some(plan);
                self.profile_modal_error = None;
            }
            Err(err) => {
                self.profile_modal_error = Some(err);
            }
        }
        cx.notify();
    }

    fn start_profile_restore_from_modal(&mut self, cx: &mut Context<Self>) {
        let Some(snap) = self.profile_snapshot.clone() else {
            return;
        };
        if self.profile_selected_ids.is_empty() {
            self.profile_modal_error = Some("Select at least one item to restore.".to_string());
            cx.notify();
            return;
        }
        let selected = self.profile_selected_ids.clone();
        self.telemetry.update(cx, |s, cx| {
            s.start_profile_restore(snap, selected, cx);
        });
        self.profile_modal_open = false;
        self.profile_modal_error = None;
        self.active_tab = AppCenterTab::Tasks;
        cx.notify();
    }

    fn save_desktop_tweaks_from_modal(&mut self, desktop_path: PathBuf, cx: &mut Context<Self>) {
        let tweaks = DesktopLaunchTweaks {
            fcitx5_wayland_ime: self.tweaker_fcitx5,
            discrete_gpu_offload: self.tweaker_dgpu,
            proxy_url: self.tweaker_proxy_input.read(cx).value().to_string(),
            hidpi_scale: self.tweaker_scale_input.read(cx).value().to_string(),
            extra_env: self.tweaker_extra_env_input.read(cx).value().to_string(),
            extra_args: self.tweaker_extra_args_input.read(cx).value().to_string(),
        };
        match apply_desktop_tweaks(&desktop_path, &tweaks) {
            Ok(out_path) => {
                self.tweaker_target = None;
                self.tweaker_status = None;
                self.tweaker_error = None;
                self.telemetry.update(cx, |s, cx| {
                    s.show_toast(
                        format!("Saved launcher override: {}", out_path.display()),
                        false,
                        cx,
                    );
                });
            }
            Err(err) => {
                self.tweaker_error = Some(err);
            }
        }
        cx.notify();
    }

    fn reset_desktop_tweaks_from_modal(&mut self, desktop_path: PathBuf, cx: &mut Context<Self>) {
        match reset_desktop_tweaks(&desktop_path) {
            Ok(_) => {
                self.tweaker_target = None;
                self.tweaker_status = None;
                self.tweaker_error = None;
                self.telemetry.update(cx, |s, cx| {
                    s.show_toast("Restored default launcher Exec=", false, cx);
                });
            }
            Err(err) => {
                self.tweaker_error = Some(err);
            }
        }
        cx.notify();
    }

    pub(super) fn render_profile_snapshot_modal(
        &self,
        vw: f32,
        vh: f32,
        lang: AppLanguage,
        theme: &ThemePalette,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let max_w = (vw - 32.0).max(320.0);
        let modal_w = (vw - 64.0).clamp(360.0_f32.min(max_w), 620.0_f32.min(max_w));
        let max_h = (vh - 64.0).max(320.0);
        let is_dark = theme.is_dark;
        let btn_hover_bg = theme.surface_highest;
        let btn_hover_border = theme.border_strong;
        let btn_hover_fg = theme.text_primary;
        let accent_hover_bg = theme.accent.opacity(0.88);
        let selected_count = self.profile_selected_ids.len();

        let mut card = div()
            .id("profile-snapshot-modal-card")
            .w(px(modal_w))
            .max_h(px(max_h))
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
                            .text_size(px(15.0))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(theme.text_primary)
                            .child(t(
                                lang,
                                "装机配方导出与一键复原",
                                "Machine Profile Snapshot & Restore",
                            )),
                    )
                    .child(
                        div()
                            .id("profile-modal-close")
                            .p(px(4.0))
                            .rounded(px(SHAPE_SM))
                            .cursor_pointer()
                            .hover(move |s| s.bg(btn_hover_bg))
                            .child(Self::render_icon(IconName::Close, 14.0, theme.text_muted))
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.profile_modal_open = false;
                                this.profile_modal_error = None;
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
                        "导出纯文本 coolview-profile.toml（不含任何私钥/密码），在新机器安装 Coolview 后导入即可跨发行版差异对比并一键批量复原软件与开发环境。",
                        "Export a credential-free coolview-profile.toml and import it on a new Linux machine to diff and batch-restore apps, Flatpaks, rules, and dev environments across distros.",
                    )),
            )
            .child(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap(px(8.0))
                    .child(div().flex_1().min_w_0().child(Input::new(&self.profile_path_input)))
                    .child(
                        div()
                            .id("profile-export-btn")
                            .flex_shrink_0()
                            .px(px(11.0))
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
                            .text_size(px(11.5))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(theme.text_primary)
                            .child(t(lang, "导出配方", "Export"))
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.export_profile_from_modal(cx);
                            })),
                    )
                    .child(
                        div()
                            .id("profile-diff-btn")
                            .flex_shrink_0()
                            .px(px(11.0))
                            .py(px(6.5))
                            .rounded(px(SHAPE_SM))
                            .bg(theme.accent.opacity(0.14))
                            .border_1()
                            .border_color(theme.accent.opacity(0.42))
                            .cursor_pointer()
                            .hover(move |s| s.bg(theme.accent.opacity(0.22)))
                            .text_size(px(11.5))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(theme.accent)
                            .child(t(lang, "加载并对比", "Load & Diff"))
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.load_and_diff_profile_from_modal(cx);
                            })),
                    ),
            )
            .when_some(self.profile_modal_error.clone(), |el, err| {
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
            });

        if let Some(ref plan) = self.profile_diff_plan {
            let ready = plan.ready_count();
            let done = plan.already_installed_count();
            let mut list = div()
                .id("profile-diff-scroll")
                .flex_1()
                .min_h(px(120.0))
                .max_h(px(280.0))
                .overflow_y_scroll()
                .flex()
                .flex_col()
                .gap(px(5.0));

            for (idx, item) in plan.items.iter().enumerate() {
                let checked = self.profile_selected_ids.contains(&item.id);
                let item_id = item.id.clone();
                let (st_bg, st_fg, st_lbl) = match item.status {
                    RestoreItemStatus::AlreadyInstalled => (
                        theme.gpu_emerald_fill,
                        theme.gpu_emerald,
                        t(lang, "已就绪", "Installed"),
                    ),
                    RestoreItemStatus::ReadyToInstall => (
                        theme.cpu_blue_fill,
                        theme.cpu_blue,
                        t(lang, "可复原", "Ready"),
                    ),
                    RestoreItemStatus::CrossDistroNeedsConfirm => (
                        theme.disk_amber_fill,
                        theme.disk_amber,
                        t(lang, "跨发行版确认", "Verify"),
                    ),
                    RestoreItemStatus::ManualGuideOnly => (
                        theme.surface_high,
                        theme.text_muted,
                        t(lang, "官网手动包", "Manual"),
                    ),
                };
                let selectable = item.status != RestoreItemStatus::AlreadyInstalled
                    && item.status != RestoreItemStatus::ManualGuideOnly;

                list = list.child(
                    div()
                        .id(("profile-diff-row", idx))
                        .px(px(10.0))
                        .py(px(7.0))
                        .rounded(px(SHAPE_SM))
                        .bg(theme.surface_container)
                        .border_1()
                        .border_color(if checked {
                            theme.accent.opacity(0.4)
                        } else {
                            theme.border_subtle
                        })
                        .when(selectable, |el| el.cursor_pointer())
                        .flex()
                        .flex_row()
                        .items_center()
                        .justify_between()
                        .gap(px(8.0))
                        .when(selectable, |el| {
                            el.on_click(cx.listener(move |this, _, _, cx| {
                                if !this.profile_selected_ids.remove(&item_id) {
                                    this.profile_selected_ids.insert(item_id.clone());
                                }
                                cx.notify();
                            }))
                        })
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .flex()
                                .flex_row()
                                .items_center()
                                .gap(px(8.0))
                                .child(
                                    div()
                                        .w(px(15.0))
                                        .h(px(15.0))
                                        .rounded(px(SHAPE_XS))
                                        .bg(if checked {
                                            theme.accent
                                        } else {
                                            theme.surface_high
                                        })
                                        .border_1()
                                        .border_color(if checked {
                                            theme.accent
                                        } else {
                                            theme.border_subtle
                                        })
                                        .flex()
                                        .items_center()
                                        .justify_center()
                                        .when(checked, |el| {
                                            el.child(Self::render_icon(
                                                IconName::Check,
                                                10.0,
                                                theme.on_accent,
                                            ))
                                        }),
                                )
                                .child(
                                    div()
                                        .flex_1()
                                        .min_w_0()
                                        .flex()
                                        .flex_col()
                                        .gap(px(1.5))
                                        .child(
                                            div()
                                                .text_size(px(12.0))
                                                .font_weight(FontWeight::MEDIUM)
                                                .text_color(theme.text_primary)
                                                .truncate()
                                                .child(SharedString::from(item.title.clone())),
                                        )
                                        .child(
                                            div()
                                                .text_size(px(10.5))
                                                .text_color(theme.text_muted)
                                                .truncate()
                                                .child(SharedString::from(item.detail.clone())),
                                        ),
                                ),
                        )
                        .child(
                            div()
                                .flex_shrink_0()
                                .px(px(6.0))
                                .py(px(1.5))
                                .rounded(px(SHAPE_XS))
                                .bg(st_bg)
                                .text_size(px(10.0))
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(st_fg)
                                .child(st_lbl),
                        ),
                );
            }

            card = card
                .child(
                    div()
                        .px(px(10.0))
                        .py(px(6.0))
                        .rounded(px(SHAPE_SM))
                        .bg(theme.surface_high)
                        .border_1()
                        .border_color(theme.border_subtle)
                        .flex()
                        .flex_row()
                        .items_center()
                        .justify_between()
                        .text_size(px(11.0))
                        .child(
                            div()
                                .text_color(theme.text_primary)
                                .font_weight(FontWeight::MEDIUM)
                                .child(SharedString::from(format!(
                                    "{} → {}{}",
                                    plan.source_distro,
                                    plan.target_distro,
                                    if plan.is_cross_distro {
                                        t(lang, " (跨发行版)", " (Cross-Distro)")
                                    } else {
                                        ""
                                    }
                                ))),
                        )
                        .child(div().text_color(theme.text_muted).child(SharedString::from(
                            format!(
                                "{}: {ready} · {}: {done}",
                                t(lang, "可复原", "Ready"),
                                t(lang, "已就绪", "Installed")
                            ),
                        ))),
                )
                .child(list);
        }

        card = card.child(
            div()
                .flex()
                .flex_row()
                .items_center()
                .justify_end()
                .gap(px(8.0))
                .child(
                    div()
                        .id("profile-modal-cancel")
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
                        .child(t(lang, "关闭", "Close"))
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.profile_modal_open = false;
                            this.profile_modal_error = None;
                            cx.notify();
                        })),
                )
                .when(self.profile_diff_plan.is_some(), |el| {
                    el.child(
                        div()
                            .id("profile-restore-submit")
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
                            .child(SharedString::from(format!(
                                "{} ({selected_count})",
                                t(lang, "一键开始复原", "Start Restore")
                            )))
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.start_profile_restore_from_modal(cx);
                            })),
                    )
                }),
        );

        div()
            .id("profile-snapshot-modal-backdrop")
            .absolute()
            .inset_0()
            .bg(theme.scrim)
            .flex()
            .items_center()
            .justify_center()
            .p(px(16.0))
            .on_key_down(cx.listener(|this, ev: &KeyDownEvent, _, cx| {
                if ev.keystroke.key.as_str() == "escape" {
                    this.profile_modal_open = false;
                    this.profile_modal_error = None;
                    cx.notify();
                }
            }))
            .child(card)
            .into_any_element()
    }

    pub(super) fn render_desktop_tweaker_modal(
        &self,
        app: &InstalledApp,
        status: &DesktopTweakStatus,
        vw: f32,
        lang: AppLanguage,
        theme: &ThemePalette,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let max_w = (vw - 32.0).max(300.0);
        let modal_w = (vw - 64.0).clamp(360.0_f32.min(max_w), 520.0_f32.min(max_w));
        let is_dark = theme.is_dark;
        let btn_hover_bg = theme.surface_highest;
        let btn_hover_border = theme.border_strong;
        let btn_hover_fg = theme.text_primary;
        let accent_hover_bg = theme.accent.opacity(0.88);
        let src_path = status.source_desktop_file.clone();
        let src_path_reset = status.source_desktop_file.clone();

        div()
            .id("desktop-tweaker-modal-backdrop")
            .absolute()
            .inset_0()
            .bg(theme.scrim)
            .flex()
            .items_center()
            .justify_center()
            .p(px(16.0))
            .on_key_down(cx.listener(|this, ev: &KeyDownEvent, _, cx| {
                if ev.keystroke.key.as_str() == "escape" {
                    this.tweaker_target = None;
                    this.tweaker_status = None;
                    this.tweaker_error = None;
                    cx.notify();
                }
            }))
            .child(
                div()
                    .id("desktop-tweaker-modal-card")
                    .w(px(modal_w))
                    .p(px(18.0))
                    .rounded(px(SHAPE_LG))
                    .bg(theme.surface_low)
                    .border_1()
                    .border_color(theme.border_strong)
                    .shadow_lg()
                    .flex()
                    .flex_col()
                    .gap(px(11.0))
                    .child(
                        div()
                            .flex()
                            .flex_row()
                            .items_center()
                            .justify_between()
                            .child(
                                div()
                                    .text_size(px(14.5))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(theme.text_primary)
                                    .child(SharedString::from(format!(
                                        "{} — {}",
                                        t(lang, "启动器与环境变量微调", "Launcher & Env Tweaks"),
                                        app.name
                                    ))),
                            )
                            .child(
                                div()
                                    .id("tweaker-modal-close")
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
                                        this.tweaker_target = None;
                                        this.tweaker_status = None;
                                        this.tweaker_error = None;
                                        cx.notify();
                                    })),
                            ),
                    )
                    .child(
                        div()
                            .text_size(px(11.0))
                            .text_color(theme.text_muted)
                            .child(t(
                                lang,
                                "仅写入 ~/.local/share/applications/ 用户覆写文件，不修改系统原文件，可随时一键恢复默认。",
                                "Writes strictly to ~/.local/share/applications/ user override without modifying system files.",
                            )),
                    )
                    .child(
                        div()
                            .flex()
                            .flex_row()
                            .flex_wrap()
                            .gap(px(8.0))
                            .child(
                                div()
                                    .id("tweaker-toggle-fcitx5")
                                    .px(px(10.0))
                                    .py(px(6.0))
                                    .rounded(px(SHAPE_SM))
                                    .bg(if self.tweaker_fcitx5 {
                                        theme.accent.opacity(0.14)
                                    } else {
                                        theme.surface_high
                                    })
                                    .border_1()
                                    .border_color(if self.tweaker_fcitx5 {
                                        theme.accent.opacity(0.45)
                                    } else {
                                        theme.border_subtle
                                    })
                                    .cursor_pointer()
                                    .text_size(px(11.5))
                                    .font_weight(FontWeight::MEDIUM)
                                    .text_color(if self.tweaker_fcitx5 {
                                        theme.accent
                                    } else {
                                        theme.text_secondary
                                    })
                                    .child(t(
                                        lang,
                                        "Fcitx5 Wayland 输入法",
                                        "Fcitx5 Wayland IME",
                                    ))
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.tweaker_fcitx5 = !this.tweaker_fcitx5;
                                        cx.notify();
                                    })),
                            )
                            .child(
                                div()
                                    .id("tweaker-toggle-dgpu")
                                    .px(px(10.0))
                                    .py(px(6.0))
                                    .rounded(px(SHAPE_SM))
                                    .bg(if self.tweaker_dgpu {
                                        theme.accent.opacity(0.14)
                                    } else {
                                        theme.surface_high
                                    })
                                    .border_1()
                                    .border_color(if self.tweaker_dgpu {
                                        theme.accent.opacity(0.45)
                                    } else {
                                        theme.border_subtle
                                    })
                                    .cursor_pointer()
                                    .text_size(px(11.5))
                                    .font_weight(FontWeight::MEDIUM)
                                    .text_color(if self.tweaker_dgpu {
                                        theme.accent
                                    } else {
                                        theme.text_secondary
                                    })
                                    .child(t(lang, "独显运行 (PRIME)", "Discrete GPU Offload"))
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.tweaker_dgpu = !this.tweaker_dgpu;
                                        cx.notify();
                                    })),
                            ),
                    )
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap(px(6.0))
                            .child(Input::new(&self.tweaker_proxy_input))
                            .child(Input::new(&self.tweaker_scale_input))
                            .child(Input::new(&self.tweaker_extra_env_input))
                            .child(Input::new(&self.tweaker_extra_args_input)),
                    )
                    .child(
                        div()
                            .p(px(8.0))
                            .rounded(px(SHAPE_MD))
                            .bg(theme.stage_bg)
                            .border_1()
                            .border_color(theme.border_subtle)
                            .font_family(mono_font_family())
                            .text_size(px(10.5))
                            .text_color(theme.text_muted)
                            .child(SharedString::from(format!(
                                "Exec={}",
                                status.effective_exec
                            ))),
                    )
                    .when_some(self.tweaker_error.clone(), |el, err| {
                        el.child(
                            div()
                                .px(px(10.0))
                                .py(px(6.0))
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
                            .justify_between()
                            .gap(px(8.0))
                            .child(div().when(status.has_user_override, |el| {
                                el.child(
                                    div()
                                        .id("tweaker-reset-btn")
                                        .px(px(10.0))
                                        .py(px(6.0))
                                        .rounded(px(SHAPE_SM))
                                        .bg(theme.surface_high)
                                        .border_1()
                                        .border_color(theme.border_subtle)
                                        .cursor_pointer()
                                        .hover(move |s| {
                                            s.bg(theme.status_warning.opacity(0.14))
                                                .border_color(theme.status_warning.opacity(0.45))
                                        })
                                        .text_size(px(11.5))
                                        .text_color(theme.status_warning)
                                        .child(t(lang, "恢复默认", "Reset Default"))
                                        .on_click(cx.listener(move |this, _, _, cx| {
                                            this.reset_desktop_tweaks_from_modal(
                                                src_path_reset.clone(),
                                                cx,
                                            );
                                        })),
                                )
                            }))
                            .child(
                                div()
                                    .flex()
                                    .flex_row()
                                    .items_center()
                                    .gap(px(8.0))
                                    .child(
                                        div()
                                            .id("tweaker-cancel-btn")
                                            .px(px(12.0))
                                            .py(px(6.0))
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
                                            .text_color(theme.text_secondary)
                                            .child(t(lang, "取消", "Cancel"))
                                            .on_click(cx.listener(|this, _, _, cx| {
                                                this.tweaker_target = None;
                                                this.tweaker_status = None;
                                                this.tweaker_error = None;
                                                cx.notify();
                                            })),
                                    )
                                    .child(
                                        div()
                                            .id("tweaker-save-btn")
                                            .px(px(13.0))
                                            .py(px(6.0))
                                            .rounded(px(SHAPE_SM))
                                            .bg(theme.accent)
                                            .when(!is_dark, |s| s.shadow_xs())
                                            .cursor_pointer()
                                            .hover(move |s| s.bg(accent_hover_bg))
                                            .text_size(px(12.0))
                                            .font_weight(FontWeight::SEMIBOLD)
                                            .text_color(theme.on_accent)
                                            .child(t(lang, "保存覆写", "Save Override"))
                                            .on_click(cx.listener(move |this, _, _, cx| {
                                                this.save_desktop_tweaks_from_modal(
                                                    src_path.clone(),
                                                    cx,
                                                );
                                            })),
                                    ),
                            ),
                    ),
            )
            .into_any_element()
    }
}
