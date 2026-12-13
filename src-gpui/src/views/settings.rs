use std::time::Duration;

use coolview_app::{
    AppLanguage, AppSettings, BuildInfo, ChartRefreshMode, InstallKind, UpdateChannel, UpdateStatus,
};
use gpui_kit::{
    App, AppContext, Context, Entity, Focusable, FontWeight, InteractiveElement, IntoElement,
    ParentElement, Render, SharedString, StatefulInteractiveElement, Styled, Subscription, Task,
    Window,
    assets::IconName,
    component::input::{Input, InputEvent, InputState},
    div, hsla, px,
};

use crate::i18n::t;
use crate::state::TelemetryEntity;
use crate::theme::{SHAPE_LG, SHAPE_MD, SHAPE_SM, ThemePalette, UiDensity, mono_font_family};
use crate::tray::TrayCapabilities;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SettingsSection {
    Appearance,
    Performance,
    Market,
    System,
    Updates,
}

impl SettingsSection {
    const ALL: [Self; 5] = [
        Self::Appearance,
        Self::Performance,
        Self::Market,
        Self::System,
        Self::Updates,
    ];

    fn icon(self) -> IconName {
        match self {
            Self::Appearance => IconName::Palette,
            Self::Performance => IconName::Gauge,
            Self::Market => IconName::Package,
            Self::System => IconName::Bot,
            Self::Updates => IconName::CircleArrowUp,
        }
    }

    fn label(self, lang: AppLanguage) -> &'static str {
        match self {
            Self::Appearance => t(lang, "外观与语言", "Appearance & Language"),
            Self::Performance => t(lang, "遥测与渲染", "Telemetry & Rendering"),
            Self::Market => t(lang, "应用商店与凭证", "App Market & Token"),
            Self::System => t(lang, "托盘与 MCP 集成", "Tray & AI MCP"),
            Self::Updates => t(lang, "软件更新与关于", "Updates & About"),
        }
    }

    fn description(self, lang: AppLanguage) -> &'static str {
        match self {
            Self::Appearance => t(
                lang,
                "切换深色与浅色主题色阶，以及界面显示语言",
                "Configure dark/light MD3 surface theme and display language",
            ),
            Self::Performance => t(
                lang,
                "调整内核遥测采样频率与实时曲线的帧率策略",
                "Tune kernel telemetry sampling cadence and real-time chart refresh rate",
            ),
            Self::Market => t(
                lang,
                "管理应用商店的 GitHub API 访问凭证与速率配额",
                "Manage GitHub API credentials and rate-limit quota for App Center",
            ),
            Self::System => t(
                lang,
                "配置窗口关闭行为、系统托盘保护与 AI 只读 MCP 接口",
                "Configure window close behavior, tray host protection, and AI read-only MCP",
            ),
            Self::Updates => t(
                lang,
                "管理发布通道、自动更新检查与当前构建版本信息",
                "Manage release channels, automatic update checks, and build details",
            ),
        }
    }
}

fn render_toggle_switch<FToggle>(
    id: &'static str,
    enabled: bool,
    theme: ThemePalette,
    on_toggle: FToggle,
) -> impl IntoElement
where
    FToggle: Fn(&mut Window, &mut App) + 'static,
{
    let track_bg = if enabled {
        theme.accent
    } else {
        theme.pill_track_bg
    };
    let track_border = if enabled {
        theme.accent
    } else {
        theme.border_strong
    };

    let switch = div()
        .id(id)
        .flex_shrink_0()
        .w(px(42.0))
        .h(px(24.0))
        .p(px(2.0))
        .rounded_full()
        .cursor_pointer()
        .bg(track_bg)
        .border_1()
        .border_color(track_border)
        .flex()
        .flex_row()
        .items_center()
        .on_click(move |_ev, window, cx| on_toggle(window, cx))
        .child(
            div()
                .w(px(18.0))
                .h(px(18.0))
                .rounded_full()
                .bg(hsla(0.0, 0.0, 1.0, 0.98)),
        );

    if enabled {
        switch.justify_end()
    } else {
        switch.justify_start()
    }
}

/// Full-page MD3 Lumen Deck dual-pane Preferences view (`ActivePage::Settings`).
pub struct SettingsView {
    telemetry: TelemetryEntity,
    tray_caps: TrayCapabilities,
    active_section: SettingsSection,
    github_token_input: Entity<InputState>,
    last_token_placeholder: &'static str,
    token_visible: bool,
    token_saved_flash: bool,
    token_flash_task: Option<Task<()>>,
    _subs: Vec<Subscription>,
}

impl SettingsView {
    pub fn new(
        telemetry: TelemetryEntity,
        tray_caps: TrayCapabilities,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let (existing_token, lang) = {
            let state = telemetry.read(cx);
            (
                state.hub.settings().github_token.unwrap_or_default(),
                state.resolved_language,
            )
        };

        let initial_placeholder = Self::token_placeholder(lang);
        let github_token_input = cx.new(|cx| {
            let mut input = InputState::new(window, cx)
                .placeholder(initial_placeholder)
                .masked(true);
            if !existing_token.is_empty() {
                input.set_value(existing_token, window, cx);
            }
            input
        });

        let mut subs = Vec::new();
        subs.push(cx.observe(&telemetry, |_this, _entity, cx| {
            cx.notify();
        }));
        subs.push(cx.subscribe_in(
            &github_token_input,
            window,
            |this, _input, event: &InputEvent, _window, cx| match event {
                InputEvent::Change => {
                    if this.token_saved_flash {
                        this.token_saved_flash = false;
                        this.token_flash_task = None;
                        cx.notify();
                    }
                }
                InputEvent::PressEnter { .. } => {
                    this.save_github_token(cx);
                }
                InputEvent::Focus | InputEvent::Blur => {}
            },
        ));

        Self {
            telemetry,
            tray_caps,
            active_section: SettingsSection::Appearance,
            github_token_input,
            last_token_placeholder: initial_placeholder,
            token_visible: false,
            token_saved_flash: false,
            token_flash_task: None,
            _subs: subs,
        }
    }

    fn token_placeholder(lang: AppLanguage) -> &'static str {
        t(
            lang,
            "粘贴 github_pat_... 或 ghp_...（留空则匿名访问）",
            "Paste github_pat_... or ghp_... (leave empty for anonymous)",
        )
    }

    fn save_github_token(&mut self, cx: &mut Context<Self>) {
        let raw = self.github_token_input.read(cx).value().to_string();
        let trimmed = raw.trim().to_string();
        let token_opt = (!trimmed.is_empty()).then_some(trimmed);
        self.telemetry
            .update(cx, |s, cx| s.set_github_token(token_opt, cx));
        self.token_saved_flash = true;
        self.token_flash_task = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(Duration::from_secs(2)).await;
            let _ = this.update(cx, |view, cx| {
                view.token_saved_flash = false;
                view.token_flash_task = None;
                cx.notify();
            });
        }));
        cx.notify();
    }

    fn clear_github_token(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.github_token_input.update(cx, |input, cx| {
            input.set_value("", window, cx);
        });
        self.telemetry
            .update(cx, |s, cx| s.set_github_token(None, cx));
        self.token_saved_flash = true;
        self.token_flash_task = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(Duration::from_secs(2)).await;
            let _ = this.update(cx, |view, cx| {
                view.token_saved_flash = false;
                view.token_flash_task = None;
                cx.notify();
            });
        }));
        cx.notify();
    }

    fn toggle_token_visibility(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.token_visible = !self.token_visible;
        let masked = !self.token_visible;
        self.github_token_input.update(cx, |input, cx| {
            input.set_masked(masked, window, cx);
        });
        cx.notify();
    }

    fn render_section_rail(
        &self,
        wide: bool,
        density: UiDensity,
        lang: AppLanguage,
        theme: ThemePalette,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let hover_bg = theme.row_hover;
        let text_primary = theme.text_primary;
        let transparent = hsla(0.0, 0.0, 0.0, 0.0);

        let rail_w = match density {
            UiDensity::Compact => 204.0,
            UiDensity::Standard => 222.0,
            UiDensity::Spacious => 240.0,
        };

        if wide {
            div()
                .w(px(rail_w))
                .flex_shrink_0()
                .h_full()
                .p(px(14.0))
                .border_r_1()
                .border_color(theme.border_subtle)
                .flex()
                .flex_col()
                .gap(px(4.0))
                .child(
                    div()
                        .px(px(10.0))
                        .pb(px(8.0))
                        .text_size(px(11.5))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(theme.text_muted)
                        .child(t(lang, "设置分类", "CATEGORIES")),
                )
                .children(
                    SettingsSection::ALL
                        .into_iter()
                        .enumerate()
                        .map(|(idx, section)| {
                            let active = self.active_section == section;
                            div()
                                .id(("settings-rail-item", idx))
                                .h(px(40.0))
                                .px(px(12.0))
                                .rounded_full()
                                .cursor_pointer()
                                .bg(if active {
                                    theme.secondary_container
                                } else {
                                    transparent
                                })
                                .text_color(if active {
                                    theme.on_secondary_container
                                } else {
                                    theme.text_secondary
                                })
                                .hover(move |s| {
                                    if active {
                                        s
                                    } else {
                                        s.bg(hover_bg).text_color(text_primary)
                                    }
                                })
                                .flex()
                                .flex_row()
                                .items_center()
                                .gap(px(10.0))
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.active_section = section;
                                    cx.notify();
                                }))
                                .child(
                                    div()
                                        .w(px(18.0))
                                        .flex_shrink_0()
                                        .flex()
                                        .items_center()
                                        .justify_center()
                                        .text_size(px(16.0))
                                        .child(section.icon()),
                                )
                                .child(
                                    div()
                                        .flex_1()
                                        .min_w_0()
                                        .truncate()
                                        .text_size(px(13.5))
                                        .font_weight(if active {
                                            FontWeight::SEMIBOLD
                                        } else {
                                            FontWeight::NORMAL
                                        })
                                        .child(section.label(lang)),
                                )
                        }),
                )
        } else {
            div()
                .w_full()
                .flex_shrink_0()
                .px(px(16.0))
                .py(px(10.0))
                .border_b_1()
                .border_color(theme.border_subtle)
                .flex()
                .flex_row()
                .flex_wrap()
                .items_center()
                .gap(px(6.0))
                .children(
                    SettingsSection::ALL
                        .into_iter()
                        .enumerate()
                        .map(|(idx, section)| {
                            let active = self.active_section == section;
                            div()
                                .id(("settings-rail-pill", idx))
                                .h(px(34.0))
                                .px(px(12.0))
                                .rounded_full()
                                .cursor_pointer()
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
                                .hover(move |s| {
                                    if active {
                                        s
                                    } else {
                                        s.bg(hover_bg).text_color(text_primary)
                                    }
                                })
                                .flex()
                                .flex_row()
                                .items_center()
                                .gap(px(6.0))
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.active_section = section;
                                    cx.notify();
                                }))
                                .child(
                                    div()
                                        .flex()
                                        .items_center()
                                        .justify_center()
                                        .text_size(px(14.5))
                                        .child(section.icon()),
                                )
                                .child(
                                    div()
                                        .text_size(px(12.5))
                                        .font_weight(if active {
                                            FontWeight::SEMIBOLD
                                        } else {
                                            FontWeight::NORMAL
                                        })
                                        .child(section.label(lang)),
                                )
                        }),
                )
        }
    }

    fn render_appearance_section(
        &self,
        settings: &AppSettings,
        card_pad: f32,
        lang: AppLanguage,
        theme: ThemePalette,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let dark_mode = settings.dark_mode;
        let language = settings.language;
        let hover_bg = theme.row_hover;
        let transparent = hsla(0.0, 0.0, 0.0, 0.0);

        let appearance_options: [(bool, &'static str); 2] = [
            (true, t(lang, "☾ 深色", "☾ Dark")),
            (false, t(lang, "☀ 浅色", "☀ Light")),
        ];
        let language_options: [(AppLanguage, &'static str); 3] = [
            (AppLanguage::System, t(lang, "跟随系统", "System")),
            (AppLanguage::ZhCn, "简体中文"),
            (AppLanguage::EnUs, "English"),
        ];

        div()
            .flex()
            .flex_col()
            .gap(px(14.0))
            // Card 1: Theme
            .child(
                div()
                    .p(px(card_pad))
                    .rounded(px(SHAPE_LG))
                    .bg(theme.surface_container)
                    .flex()
                    .flex_row()
                    .flex_wrap()
                    .items_center()
                    .justify_between()
                    .gap(px(12.0))
                    .child(
                        div()
                            .flex_1()
                            .min_w(px(220.0))
                            .flex()
                            .flex_col()
                            .gap(px(4.0))
                            .child(
                                div()
                                    .text_size(px(15.0))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(theme.text_primary)
                                    .child(t(lang, "深色 / 浅色外观", "Appearance (Dark / Light)")),
                            )
                            .child(
                                div()
                                    .text_size(px(13.0))
                                    .text_color(theme.text_muted)
                                    .child(t(
                                        lang,
                                        "在 MD3 暗夜碳灰与高对比明亮色阶间即时切换",
                                        "Switch immediately between dark carbon and high-contrast light MD3 surfaces",
                                    )),
                            ),
                    )
                    .child(
                        div()
                            .flex()
                            .flex_row()
                            .items_center()
                            .gap(px(2.0))
                            .p(px(3.0))
                            .rounded_full()
                            .bg(theme.surface_low)
                            .border_1()
                            .border_color(theme.outline_variant)
                            .children(appearance_options.into_iter().enumerate().map(
                                |(idx, (is_dark_opt, label))| {
                                    let active = dark_mode == is_dark_opt;
                                    let pill_text = if active {
                                        format!("✓ {label}")
                                    } else {
                                        label.to_string()
                                    };
                                    div()
                                        .id(("settings-theme-pill", idx))
                                        .px(px(12.0))
                                        .py(px(5.0))
                                        .rounded_full()
                                        .cursor_pointer()
                                        .text_size(px(12.5))
                                        .font_weight(if active {
                                            FontWeight::SEMIBOLD
                                        } else {
                                            FontWeight::NORMAL
                                        })
                                        .bg(if active {
                                            theme.secondary_container
                                        } else {
                                            transparent
                                        })
                                        .text_color(if active {
                                            theme.on_secondary_container
                                        } else {
                                            theme.text_secondary
                                        })
                                        .hover(move |s| {
                                            if active {
                                                s
                                            } else {
                                                s.bg(hover_bg)
                                            }
                                        })
                                        .on_click(cx.listener(move |this, _, _, cx| {
                                            this.telemetry.update(cx, |s, cx| {
                                                s.set_dark_mode(is_dark_opt, cx)
                                            });
                                        }))
                                        .child(SharedString::from(pill_text))
                                },
                            )),
                    ),
            )
            // Card 2: Language
            .child(
                div()
                    .p(px(card_pad))
                    .rounded(px(SHAPE_LG))
                    .bg(theme.surface_container)
                    .flex()
                    .flex_row()
                    .flex_wrap()
                    .items_center()
                    .justify_between()
                    .gap(px(12.0))
                    .child(
                        div()
                            .flex_1()
                            .min_w(px(220.0))
                            .flex()
                            .flex_col()
                            .gap(px(4.0))
                            .child(
                                div()
                                    .text_size(px(15.0))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(theme.text_primary)
                                    .child(t(lang, "界面显示语言", "Display Language")),
                            )
                            .child(
                                div()
                                    .text_size(px(13.0))
                                    .text_color(theme.text_muted)
                                    .child(t(
                                        lang,
                                        "跟随桌面环境语言或手动锁定为简体中文 / English，无需重启即时生效",
                                        "Follow system locale or lock to Simplified Chinese / English immediately without restart",
                                    )),
                            ),
                    )
                    .child(
                        div()
                            .flex()
                            .flex_row()
                            .items_center()
                            .gap(px(2.0))
                            .p(px(3.0))
                            .rounded_full()
                            .bg(theme.surface_low)
                            .border_1()
                            .border_color(theme.outline_variant)
                            .children(language_options.into_iter().enumerate().map(
                                |(idx, (lang_opt, label))| {
                                    let active = language == lang_opt;
                                    let pill_text = if active {
                                        format!("✓ {label}")
                                    } else {
                                        label.to_string()
                                    };
                                    div()
                                        .id(("settings-lang-pill", idx))
                                        .px(px(12.0))
                                        .py(px(5.0))
                                        .rounded_full()
                                        .cursor_pointer()
                                        .text_size(px(12.5))
                                        .font_weight(if active {
                                            FontWeight::SEMIBOLD
                                        } else {
                                            FontWeight::NORMAL
                                        })
                                        .bg(if active {
                                            theme.secondary_container
                                        } else {
                                            transparent
                                        })
                                        .text_color(if active {
                                            theme.on_secondary_container
                                        } else {
                                            theme.text_secondary
                                        })
                                        .hover(move |s| {
                                            if active {
                                                s
                                            } else {
                                                s.bg(hover_bg)
                                            }
                                        })
                                        .on_click(cx.listener(move |this, _, _, cx| {
                                            this.telemetry.update(cx, |s, cx| {
                                                s.set_language(lang_opt, cx)
                                            });
                                        }))
                                        .child(SharedString::from(pill_text))
                                },
                            )),
                    ),
            )
    }

    fn render_performance_section(
        &self,
        settings: &AppSettings,
        card_pad: f32,
        lang: AppLanguage,
        theme: ThemePalette,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let current_interval = settings.sample_interval_ms;
        let chart_refresh_mode = settings.chart_refresh_mode;
        let hover_bg = theme.row_hover;
        let transparent = hsla(0.0, 0.0, 0.0, 0.0);

        let interval_options: [(u64, &'static str); 4] =
            [(500, "500ms"), (1000, "1s"), (2000, "2s"), (5000, "5s")];

        let refresh_mode_options: [(ChartRefreshMode, &'static str); 3] = [
            (
                ChartRefreshMode::Eco1Hz,
                t(lang, "🍃 省电 1Hz", "🍃 Eco 1Hz"),
            ),
            (
                ChartRefreshMode::Balanced30Hz,
                t(lang, "⚡ 均衡 30Hz", "⚡ Balanced 30Hz"),
            ),
            (
                ChartRefreshMode::NativeDisplay,
                t(lang, "🖥 跟随显示器", "🖥 Display VSync"),
            ),
        ];

        div()
            .flex()
            .flex_col()
            .gap(px(14.0))
            // Card 1: Sampling Interval
            .child(
                div()
                    .p(px(card_pad))
                    .rounded(px(SHAPE_LG))
                    .bg(theme.surface_container)
                    .flex()
                    .flex_row()
                    .flex_wrap()
                    .items_center()
                    .justify_between()
                    .gap(px(12.0))
                    .child(
                        div()
                            .flex_1()
                            .min_w(px(220.0))
                            .flex()
                            .flex_col()
                            .gap(px(4.0))
                            .child(
                                div()
                                    .text_size(px(15.0))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(theme.text_primary)
                                    .child(t(lang, "采样刷新周期", "Sampling Interval")),
                            )
                            .child(
                                div()
                                    .text_size(px(13.0))
                                    .text_color(theme.text_muted)
                                    .child(t(
                                        lang,
                                        "控制内核遥测与进程快照采集周期；高频适合捕获瞬态尖峰，低频更省电",
                                        "Controls kernel telemetry & process snapshot cadence; faster catches spikes, slower saves battery",
                                    )),
                            ),
                    )
                    .child(
                        div()
                            .flex()
                            .flex_row()
                            .items_center()
                            .gap(px(2.0))
                            .p(px(3.0))
                            .rounded_full()
                            .bg(theme.surface_low)
                            .border_1()
                            .border_color(theme.outline_variant)
                            .children(interval_options.into_iter().enumerate().map(
                                |(idx, (ms, label))| {
                                    let active = current_interval == ms;
                                    let pill_text = if active {
                                        format!("✓ {label}")
                                    } else {
                                        label.to_string()
                                    };
                                    div()
                                        .id(("settings-interval-pill", idx))
                                        .px(px(12.0))
                                        .py(px(5.0))
                                        .rounded_full()
                                        .cursor_pointer()
                                        .text_size(px(12.5))
                                        .font_weight(if active {
                                            FontWeight::SEMIBOLD
                                        } else {
                                            FontWeight::NORMAL
                                        })
                                        .bg(if active {
                                            theme.secondary_container
                                        } else {
                                            transparent
                                        })
                                        .text_color(if active {
                                            theme.on_secondary_container
                                        } else {
                                            theme.text_secondary
                                        })
                                        .hover(move |s| {
                                            if active {
                                                s
                                            } else {
                                                s.bg(hover_bg)
                                            }
                                        })
                                        .on_click(cx.listener(move |this, _, _, cx| {
                                            this.telemetry.update(cx, |s, cx| {
                                                s.set_sample_interval_ms(ms, cx)
                                            });
                                        }))
                                        .child(SharedString::from(pill_text))
                                },
                            )),
                    ),
            )
            // Card 2: Chart Refresh Mode
            .child(
                div()
                    .p(px(card_pad))
                    .rounded(px(SHAPE_LG))
                    .bg(theme.surface_container)
                    .flex()
                    .flex_col()
                    .gap(px(12.0))
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap(px(4.0))
                            .child(
                                div()
                                    .text_size(px(15.0))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(theme.text_primary)
                                    .child(t(lang, "实时曲线刷新模式", "Chart Refresh Mode")),
                            )
                            .child(
                                div()
                                    .text_size(px(13.0))
                                    .text_color(theme.text_muted)
                                    .child(t(
                                        lang,
                                        "默认 1Hz 零独显唤醒；按需开启 30Hz 或跟随显示器 VSync 平滑卷动，电池供电或失焦时自动回落 1Hz",
                                        "Default 1Hz avoids waking dGPU; enable 30Hz or Display VSync for smooth scrolling (auto-drops to 1Hz on battery or unfocused)",
                                    )),
                            ),
                    )
                    .child(
                        div()
                            .flex()
                            .flex_row()
                            .flex_wrap()
                            .items_center()
                            .gap(px(4.0))
                            .p(px(4.0))
                            .rounded_full()
                            .bg(theme.surface_low)
                            .border_1()
                            .border_color(theme.outline_variant)
                            .children(refresh_mode_options.into_iter().enumerate().map(
                                |(idx, (mode_opt, label))| {
                                    let active = chart_refresh_mode == mode_opt;
                                    let pill_text = if active {
                                        format!("✓ {label}")
                                    } else {
                                        label.to_string()
                                    };
                                    div()
                                        .id(("settings-refresh-mode-pill", idx))
                                        .px(px(12.0))
                                        .py(px(6.0))
                                        .rounded_full()
                                        .cursor_pointer()
                                        .text_size(px(12.5))
                                        .font_weight(if active {
                                            FontWeight::SEMIBOLD
                                        } else {
                                            FontWeight::NORMAL
                                        })
                                        .bg(if active {
                                            theme.secondary_container
                                        } else {
                                            transparent
                                        })
                                        .text_color(if active {
                                            theme.on_secondary_container
                                        } else {
                                            theme.text_secondary
                                        })
                                        .hover(move |s| {
                                            if active {
                                                s
                                            } else {
                                                s.bg(hover_bg)
                                            }
                                        })
                                        .on_click(cx.listener(move |this, _, _, cx| {
                                            this.telemetry.update(cx, |s, cx| {
                                                s.set_chart_refresh_mode(mode_opt, cx)
                                            });
                                        }))
                                        .child(SharedString::from(pill_text))
                                },
                            )),
                    ),
            )
    }

    fn render_market_section(
        &self,
        settings: &AppSettings,
        card_pad: f32,
        lang: AppLanguage,
        theme: ThemePalette,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let has_saved_token = settings
            .github_token
            .as_deref()
            .is_some_and(|tok| !tok.trim().is_empty());
        let hover_bg = theme.row_hover;
        let text_primary = theme.text_primary;

        let (status_badge_text, status_fg, status_bg) = if self.token_saved_flash {
            (
                t(lang, "✓ 已保存至配置", "✓ Saved"),
                theme.status_healthy,
                theme.status_healthy_bg,
            )
        } else if has_saved_token {
            (
                t(lang, "● 已配置 (5000/hr)", "● Configured (5000/hr)"),
                theme.status_healthy,
                theme.status_healthy_bg,
            )
        } else {
            (
                t(lang, "○ 匿名模式 (60/hr)", "○ Anonymous (60/hr)"),
                theme.text_muted,
                theme.surface_low,
            )
        };

        let config_path = AppSettings::config_path().display().to_string();

        div()
            .flex()
            .flex_col()
            .gap(px(14.0))
            .child(
                div()
                    .p(px(card_pad))
                    .rounded(px(SHAPE_LG))
                    .bg(theme.surface_container)
                    .flex()
                    .flex_col()
                    .gap(px(14.0))
                    // Header row
                    .child(
                        div()
                            .flex()
                            .flex_row()
                            .flex_wrap()
                            .items_center()
                            .justify_between()
                            .gap(px(8.0))
                            .child(
                                div()
                                    .flex()
                                    .flex_col()
                                    .gap(px(4.0))
                                    .child(
                                        div()
                                            .text_size(px(15.0))
                                            .font_weight(FontWeight::SEMIBOLD)
                                            .text_color(theme.text_primary)
                                            .child(t(
                                                lang,
                                                "GitHub Personal Access Token（可选）",
                                                "GitHub Personal Access Token (Optional)",
                                            )),
                                    )
                                    .child(
                                        div()
                                            .text_size(px(13.0))
                                            .text_color(theme.text_muted)
                                            .child(t(
                                                lang,
                                                "用于应用中心 GitHub 搜索与 Releases 解析，将 API 速率配额从 60 次/小时提升至 5000 次/小时",
                                                "Used for App Center GitHub search & Releases resolution, raising API quota from 60/hr to 5000/hr",
                                            )),
                                    ),
                            )
                            .child(
                                div()
                                    .flex_shrink_0()
                                    .px(px(10.0))
                                    .py(px(4.0))
                                    .rounded(px(SHAPE_SM))
                                    .bg(status_bg)
                                    .font_family(mono_font_family())
                                    .text_size(px(12.0))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(status_fg)
                                    .child(status_badge_text),
                            ),
                    )
                    // Input + visibility toggle row
                    .child(
                        div()
                            .flex()
                            .flex_row()
                            .items_center()
                            .gap(px(8.0))
                            .child(
                                div()
                                    .id("settings-github-token-box")
                                    .flex_1()
                                    .min_w_0()
                                    .h(px(36.0))
                                    .px(px(12.0))
                                    .rounded(px(SHAPE_MD))
                                    .bg(theme.surface_lowest)
                                    .border_1()
                                    .border_color(theme.outline_variant)
                                    .flex()
                                    .items_center()
                                    .cursor_text()
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        this.github_token_input
                                            .read(cx)
                                            .focus_handle(cx)
                                            .focus(window, cx);
                                    }))
                                    .child(
                                        div()
                                            .flex_1()
                                            .min_w_0()
                                            .font_family(mono_font_family())
                                            .child(
                                                Input::new(&self.github_token_input)
                                                    .appearance(false),
                                            ),
                                    ),
                            )
                            .child(
                                div()
                                    .id("settings-token-toggle-vis")
                                    .flex_shrink_0()
                                    .h(px(36.0))
                                    .px(px(12.0))
                                    .rounded_full()
                                    .cursor_pointer()
                                    .bg(theme.surface_low)
                                    .border_1()
                                    .border_color(theme.outline_variant)
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .text_size(px(12.5))
                                    .font_weight(FontWeight::MEDIUM)
                                    .text_color(theme.text_secondary)
                                    .hover(move |s| s.bg(hover_bg).text_color(text_primary))
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        this.toggle_token_visibility(window, cx);
                                    }))
                                    .child(if self.token_visible {
                                        t(lang, "隐藏", "Hide")
                                    } else {
                                        t(lang, "显示", "Show")
                                    }),
                            ),
                    )
                    // Action buttons row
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
                                    .flex_row()
                                    .items_center()
                                    .gap(px(8.0))
                                    .child(
                                        div()
                                            .id("settings-token-save")
                                            .h(px(34.0))
                                            .px(px(16.0))
                                            .rounded_full()
                                            .cursor_pointer()
                                            .bg(theme.primary_container)
                                            .text_size(px(12.5))
                                            .font_weight(FontWeight::SEMIBOLD)
                                            .text_color(theme.on_primary_container)
                                            .flex()
                                            .items_center()
                                            .justify_center()
                                            .on_click(cx.listener(|this, _, _, cx| {
                                                this.save_github_token(cx);
                                            }))
                                            .child(t(lang, "保存", "Save")),
                                    )
                                    .child(
                                        div()
                                            .id("settings-token-clear")
                                            .h(px(34.0))
                                            .px(px(14.0))
                                            .rounded_full()
                                            .cursor_pointer()
                                            .bg(theme.surface_low)
                                            .border_1()
                                            .border_color(theme.outline_variant)
                                            .text_size(px(12.5))
                                            .font_weight(FontWeight::MEDIUM)
                                            .text_color(theme.text_secondary)
                                            .hover(move |s| {
                                                s.bg(hover_bg).text_color(text_primary)
                                            })
                                            .flex()
                                            .items_center()
                                            .justify_center()
                                            .on_click(cx.listener(|this, _, window, cx| {
                                                this.clear_github_token(window, cx);
                                            }))
                                            .child(t(lang, "清除", "Clear")),
                                    ),
                            )
                            .child(
                                div()
                                    .text_size(px(12.0))
                                    .text_color(theme.text_muted)
                                    .child(t(
                                        lang,
                                        "无需任何仓库写权限（公开只读 Fine-grained Token 即可）",
                                        "No repo write scopes needed (public read-only Fine-grained Token is sufficient)",
                                    )),
                            ),
                    )
                    // Security & storage note
                    .child(
                        div()
                            .p(px(12.0))
                            .rounded(px(SHAPE_MD))
                            .bg(theme.surface_lowest)
                            .flex()
                            .flex_col()
                            .gap(px(4.0))
                            .child(
                                div()
                                    .text_size(px(12.0))
                                    .font_weight(FontWeight::MEDIUM)
                                    .text_color(theme.text_secondary)
                                    .child(t(
                                        lang,
                                        "安全存储说明：凭证仅保存在本地 settings.toml 并强制设置为 0600 仅当前用户可读权限",
                                        "Security note: token is stored locally in settings.toml with strict 0600 owner-only permissions",
                                    )),
                            )
                            .child(
                                div()
                                    .font_family(mono_font_family())
                                    .text_size(px(12.0))
                                    .text_color(theme.text_muted)
                                    .truncate()
                                    .child(SharedString::from(config_path)),
                            ),
                    ),
            )
    }

    fn render_system_section(
        &self,
        settings: &AppSettings,
        card_pad: f32,
        lang: AppLanguage,
        theme: ThemePalette,
    ) -> impl IntoElement {
        let close_to_tray = settings.close_to_tray;
        let mcp_enabled = settings.mcp_enabled;

        let (tray_note_text, tray_note_fg, tray_note_bg) = if self
            .tray_caps
            .status_notifier_available
        {
            (
                t(
                    lang,
                    "● 已检测到 D-Bus StatusNotifierWatcher 系统托盘宿主，可安全驻留后台",
                    "● D-Bus StatusNotifierWatcher tray host detected — safe to run in background",
                ),
                theme.status_healthy,
                theme.status_healthy_bg,
            )
        } else {
            (
                t(
                    lang,
                    "⚠ 当前桌面未检测到系统托盘宿主，已自动启用防幽灵驻留保护",
                    "⚠ No system tray host detected — ghost-process protection enabled automatically",
                ),
                theme.status_warning,
                theme.status_warning_bg,
            )
        };

        let telemetry_tray = self.telemetry.clone();
        let telemetry_mcp = self.telemetry.clone();

        div()
            .flex()
            .flex_col()
            .gap(px(14.0))
            // Card 1: Close to Tray
            .child(
                div()
                    .p(px(card_pad))
                    .rounded(px(SHAPE_LG))
                    .bg(theme.surface_container)
                    .flex()
                    .flex_col()
                    .gap(px(12.0))
                    .child(
                        div()
                            .flex()
                            .flex_row()
                            .items_center()
                            .justify_between()
                            .gap(px(14.0))
                            .child(
                                div()
                                    .flex_1()
                                    .flex()
                                    .flex_col()
                                    .gap(px(4.0))
                                    .child(
                                        div()
                                            .text_size(px(15.0))
                                            .font_weight(FontWeight::SEMIBOLD)
                                            .text_color(theme.text_primary)
                                            .child(t(
                                                lang,
                                                "关闭按钮最小化到托盘",
                                                "Minimize to Tray on Close",
                                            )),
                                    )
                                    .child(
                                        div()
                                            .text_size(px(13.0))
                                            .text_color(theme.text_muted)
                                            .child(t(
                                                lang,
                                                "点击右上角关闭按钮时隐藏至系统托盘并保持后台历史曲线采样",
                                                "Hide window to system tray on close while keeping background history sampling active",
                                            )),
                                    ),
                            )
                            .child(render_toggle_switch(
                                "settings-toggle-close-to-tray",
                                close_to_tray,
                                theme,
                                move |_window, cx| {
                                    telemetry_tray.update(cx, |s, cx| {
                                        s.set_close_to_tray(!close_to_tray, cx);
                                    });
                                },
                            )),
                    )
                    .child(
                        div()
                            .px(px(12.0))
                            .py(px(8.0))
                            .rounded(px(SHAPE_SM))
                            .bg(tray_note_bg)
                            .text_size(px(12.5))
                            .text_color(tray_note_fg)
                            .child(tray_note_text),
                    ),
            )
            // Card 2: AI Diagnostics Interface (Read-Only MCP Server)
            .child(
                div()
                    .p(px(card_pad))
                    .rounded(px(SHAPE_LG))
                    .bg(theme.surface_container)
                    .flex()
                    .flex_col()
                    .gap(px(12.0))
                    .child(
                        div()
                            .flex()
                            .flex_row()
                            .items_center()
                            .justify_between()
                            .gap(px(14.0))
                            .child(
                                div()
                                    .flex_1()
                                    .flex()
                                    .flex_col()
                                    .gap(px(4.0))
                                    .child(
                                        div()
                                            .flex()
                                            .flex_row()
                                            .flex_wrap()
                                            .items_center()
                                            .gap(px(8.0))
                                            .child(
                                                div()
                                                    .text_size(px(15.0))
                                                    .font_weight(FontWeight::SEMIBOLD)
                                                    .text_color(theme.text_primary)
                                                    .child(t(
                                                        lang,
                                                        "AI 诊断接口 (Read-Only MCP Server)",
                                                        "AI Diagnostics (Read-Only MCP Server)",
                                                    )),
                                            )
                                            .child(
                                                div()
                                                    .px(px(8.0))
                                                    .py(px(2.0))
                                                    .rounded(px(SHAPE_SM))
                                                    .bg(theme.primary_container)
                                                    .text_size(px(11.5))
                                                    .font_weight(FontWeight::SEMIBOLD)
                                                    .text_color(theme.on_primary_container)
                                                    .child(t(lang, "只读隔离", "Read-Only")),
                                            ),
                                    )
                                    .child(
                                        div()
                                            .text_size(px(13.0))
                                            .text_color(theme.text_muted)
                                            .child(t(
                                                lang,
                                                "供 Claude / Cursor 等 AI 助手通过 stdio 只读查询系统遥测、进程与端口占用",
                                                "Allow AI assistants like Claude / Cursor to query telemetry, processes & ports over stdio",
                                            )),
                                    ),
                            )
                            .child(render_toggle_switch(
                                "settings-toggle-mcp",
                                mcp_enabled,
                                theme,
                                move |_window, cx| {
                                    telemetry_mcp.update(cx, |s, cx| {
                                        s.set_mcp_enabled(!mcp_enabled, cx);
                                    });
                                },
                            )),
                    )
                    .child(
                        div()
                            .p(px(12.0))
                            .rounded(px(SHAPE_MD))
                            .bg(theme.surface_lowest)
                            .flex()
                            .flex_col()
                            .gap(px(6.0))
                            .child(
                                div()
                                    .flex()
                                    .flex_row()
                                    .items_center()
                                    .justify_between()
                                    .gap(px(8.0))
                                    .text_size(px(12.0))
                                    .text_color(theme.text_muted)
                                    .child(t(
                                        lang,
                                        "Claude / Cursor MCP 配置片段 (mcpServers.coolview)",
                                        "Claude / Cursor MCP Snippet (mcpServers.coolview)",
                                    ))
                                    .child(
                                        div()
                                            .text_color(if mcp_enabled {
                                                theme.status_healthy
                                            } else {
                                                theme.text_muted
                                            })
                                            .child(if mcp_enabled {
                                                t(lang, "● stdio 接口已就绪", "● stdio Ready")
                                            } else {
                                                t(lang, "○ 接口已关闭", "○ Disabled")
                                            }),
                                    ),
                            )
                            .child(
                                div()
                                    .font_family(mono_font_family())
                                    .text_size(px(12.5))
                                    .text_color(if mcp_enabled {
                                        theme.text_primary
                                    } else {
                                        theme.text_muted
                                    })
                                    .child(r#"{ "command": "coolview", "args": ["--mcp"] }"#),
                            ),
                    ),
            )
    }

    #[allow(clippy::too_many_arguments)]
    fn render_updates_section(
        &self,
        settings: &AppSettings,
        build_info: BuildInfo,
        install_kind: &InstallKind,
        update_status: &UpdateStatus,
        card_pad: f32,
        lang: AppLanguage,
        theme: ThemePalette,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let auto_check_updates = settings.auto_check_updates;
        let update_channel = settings.update_channel;
        let hover_bg = theme.row_hover;
        let transparent = hsla(0.0, 0.0, 0.0, 0.0);

        let channel_options: [(UpdateChannel, &'static str); 2] = [
            (UpdateChannel::Stable, t(lang, "Stable 正式版", "Stable")),
            (UpdateChannel::Preview, t(lang, "Preview 预览版", "Preview")),
        ];

        #[derive(Clone, Copy)]
        enum UpdateCta {
            Check,
            Install,
            Relaunch,
        }

        let (update_summary, update_fg, update_cta) = match update_status {
            UpdateStatus::Idle => (
                t(
                    lang,
                    "尚未执行手动检查（后台自动检查已待命）",
                    "No manual check yet (background auto-check standing by)",
                )
                .to_string(),
                theme.text_muted,
                Some((t(lang, "立即检查", "Check Now"), UpdateCta::Check)),
            ),
            UpdateStatus::Checking => (
                t(
                    lang,
                    "⟳ 正在连接 GitHub Releases 检查最新构建…",
                    "⟳ Checking GitHub Releases for latest build…",
                )
                .to_string(),
                theme.accent,
                None,
            ),
            UpdateStatus::UpToDate { checked_version } => (
                if lang.is_zh() {
                    format!("✓ 已是最新版本 ({checked_version})")
                } else {
                    format!("✓ Up to date ({checked_version})")
                },
                theme.status_healthy,
                Some((t(lang, "重新检查", "Recheck"), UpdateCta::Check)),
            ),
            UpdateStatus::Available(c) => (
                if lang.is_zh() {
                    format!("↑ 发现可用更新 {} ({})", c.version_label, c.asset_name)
                } else {
                    format!("↑ Update available {} ({})", c.version_label, c.asset_name)
                },
                theme.accent,
                Some((
                    t(lang, "一键下载更新", "Download Update"),
                    UpdateCta::Install,
                )),
            ),
            UpdateStatus::Downloading {
                candidate,
                progress_hint,
            } => (
                if lang.is_zh() {
                    format!("⟳ 正在下载 {} · {progress_hint}", candidate.version_label)
                } else {
                    format!(
                        "⟳ Downloading {} · {progress_hint}",
                        candidate.version_label
                    )
                },
                theme.accent,
                None,
            ),
            UpdateStatus::Verifying { candidate } => (
                if lang.is_zh() {
                    format!(
                        "⟳ 正在校验 {} 的 SHA-256 哈希签名…",
                        candidate.version_label
                    )
                } else {
                    format!(
                        "⟳ Verifying SHA-256 checksum for {}…",
                        candidate.version_label
                    )
                },
                theme.accent,
                None,
            ),
            UpdateStatus::InstallingPackage { candidate } => (
                if lang.is_zh() {
                    format!("⟳ 正在调用系统包管理器安装 {}…", candidate.version_label)
                } else {
                    format!(
                        "⟳ Installing {} via system package manager…",
                        candidate.version_label
                    )
                },
                theme.accent,
                None,
            ),
            UpdateStatus::ReadyToRestart { candidate, .. } => (
                if lang.is_zh() {
                    format!("✓ {} 已验证就绪，重启即可生效", candidate.version_label)
                } else {
                    format!(
                        "✓ {} verified and ready — restart to apply",
                        candidate.version_label
                    )
                },
                theme.status_healthy,
                Some((t(lang, "立即重启", "Restart Now"), UpdateCta::Relaunch)),
            ),
            UpdateStatus::ManualUpdateRequired { instruction, .. } => (
                if lang.is_zh() {
                    format!("请执行: {instruction}")
                } else {
                    format!("Run: {instruction}")
                },
                theme.status_warning,
                Some((t(lang, "重新检查", "Recheck"), UpdateCta::Check)),
            ),
            UpdateStatus::Failed { message } => (
                if lang.is_zh() {
                    format!("⚠ 检查/更新失败: {message}")
                } else {
                    format!("⚠ Update check failed: {message}")
                },
                theme.status_warning,
                Some((t(lang, "重试检查", "Retry"), UpdateCta::Check)),
            ),
        };

        let telemetry_auto = self.telemetry.clone();
        let version_badge = build_info.display_badge();
        let install_label = install_kind.label().to_string();
        let config_path = AppSettings::config_path().display().to_string();

        div()
            .flex()
            .flex_col()
            .gap(px(14.0))
            // Card 1: Release Channel + Auto-Check + Live Update Status
            .child(
                div()
                    .p(px(card_pad))
                    .rounded(px(SHAPE_LG))
                    .bg(theme.surface_container)
                    .flex()
                    .flex_col()
                    .gap(px(14.0))
                    .child(
                        div()
                            .flex()
                            .flex_row()
                            .flex_wrap()
                            .items_center()
                            .justify_between()
                            .gap(px(12.0))
                            .child(
                                div()
                                    .flex_1()
                                    .min_w(px(220.0))
                                    .flex()
                                    .flex_col()
                                    .gap(px(4.0))
                                    .child(
                                        div()
                                            .text_size(px(15.0))
                                            .font_weight(FontWeight::SEMIBOLD)
                                            .text_color(theme.text_primary)
                                            .child(t(
                                                lang,
                                                "自动更新与发布通道",
                                                "Auto-Update & Release Channel",
                                            )),
                                    )
                                    .child(
                                        div()
                                            .text_size(px(13.0))
                                            .text_color(theme.text_muted)
                                            .child(t(
                                                lang,
                                                "支持 Stable 正式版与 Preview 滚动预览版切换，全流程强制 SHA-256 校验",
                                                "Switch between Stable and Preview channels with mandatory SHA-256 verification",
                                            )),
                                    ),
                            )
                            .child(
                                div()
                                    .flex()
                                    .flex_row()
                                    .items_center()
                                    .gap(px(2.0))
                                    .p(px(3.0))
                                    .rounded_full()
                                    .bg(theme.surface_low)
                                    .border_1()
                                    .border_color(theme.outline_variant)
                                    .children(channel_options.into_iter().enumerate().map(
                                        |(idx, (ch_opt, label))| {
                                            let active = update_channel == ch_opt;
                                            let pill_text = if active {
                                                format!("✓ {label}")
                                            } else {
                                                label.to_string()
                                            };
                                            div()
                                                .id(("settings-channel-pill", idx))
                                                .px(px(12.0))
                                                .py(px(5.0))
                                                .rounded_full()
                                                .cursor_pointer()
                                                .text_size(px(12.5))
                                                .font_weight(if active {
                                                    FontWeight::SEMIBOLD
                                                } else {
                                                    FontWeight::NORMAL
                                                })
                                                .bg(if active {
                                                    theme.secondary_container
                                                } else {
                                                    transparent
                                                })
                                                .text_color(if active {
                                                    theme.on_secondary_container
                                                } else {
                                                    theme.text_secondary
                                                })
                                                .hover(move |s| {
                                                    if active {
                                                        s
                                                    } else {
                                                        s.bg(hover_bg)
                                                    }
                                                })
                                                .on_click(cx.listener(move |this, _, _, cx| {
                                                    this.telemetry.update(cx, |s, cx| {
                                                        s.set_update_channel(ch_opt, cx)
                                                    });
                                                }))
                                                .child(SharedString::from(pill_text))
                                        },
                                    )),
                            ),
                    )
                    .child(
                        div()
                            .pt(px(10.0))
                            .border_t_1()
                            .border_color(theme.border_subtle)
                            .flex()
                            .flex_row()
                            .items_center()
                            .justify_between()
                            .gap(px(12.0))
                            .child(
                                div()
                                    .text_size(px(13.0))
                                    .text_color(theme.text_secondary)
                                    .child(t(
                                        lang,
                                        "启动后及后台每 6 小时静默检查新版本",
                                        "Silently check for updates on launch and every 6 hours",
                                    )),
                            )
                            .child(render_toggle_switch(
                                "settings-toggle-auto-update",
                                auto_check_updates,
                                theme,
                                move |_window, cx| {
                                    telemetry_auto.update(cx, |s, cx| {
                                        s.set_auto_check_updates(!auto_check_updates, cx);
                                    });
                                },
                            )),
                    )
                    // Live UpdateStatus banner
                    .child(
                        div()
                            .p(px(12.0))
                            .rounded(px(SHAPE_MD))
                            .bg(theme.surface_lowest)
                            .flex()
                            .flex_row()
                            .flex_wrap()
                            .items_center()
                            .justify_between()
                            .gap(px(10.0))
                            .child(
                                div()
                                    .flex_1()
                                    .min_w(px(200.0))
                                    .text_size(px(12.5))
                                    .text_color(update_fg)
                                    .child(SharedString::from(update_summary)),
                            )
                            .children(update_cta.map(|(cta_text, cta_kind)| {
                                div()
                                    .id("settings-update-cta-btn")
                                    .flex_shrink_0()
                                    .px(px(14.0))
                                    .py(px(6.0))
                                    .rounded_full()
                                    .cursor_pointer()
                                    .bg(theme.primary_container)
                                    .text_size(px(12.5))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(theme.on_primary_container)
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.telemetry.update(cx, |s, cx| match cta_kind {
                                            UpdateCta::Check => s.trigger_update_check(cx),
                                            UpdateCta::Install => s.trigger_update_install(cx),
                                            UpdateCta::Relaunch => s.relaunch_into_update(cx),
                                        });
                                    }))
                                    .child(cta_text)
                            })),
                    ),
            )
            // Card 2: Build & About Info
            .child(
                div()
                    .p(px(card_pad))
                    .rounded(px(SHAPE_LG))
                    .bg(theme.surface_container)
                    .flex()
                    .flex_col()
                    .gap(px(10.0))
                    .child(
                        div()
                            .text_size(px(15.0))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(theme.text_primary)
                            .child(t(lang, "关于 Coolview", "About Coolview")),
                    )
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap(px(8.0))
                            .child(Self::render_meta_row(
                                t(lang, "构建版本", "Build Version"),
                                format!("Coolview {version_badge}"),
                                theme,
                            ))
                            .child(Self::render_meta_row(
                                t(lang, "安装形态", "Install Kind"),
                                install_label,
                                theme,
                            ))
                            .child(Self::render_meta_row(
                                t(lang, "配置文件", "Config File"),
                                config_path,
                                theme,
                            )),
                    ),
            )
    }

    fn render_meta_row(
        label: &'static str,
        value: String,
        theme: ThemePalette,
    ) -> impl IntoElement {
        div()
            .flex()
            .flex_row()
            .items_center()
            .justify_between()
            .gap(px(12.0))
            .py(px(4.0))
            .border_b_1()
            .border_color(theme.border_subtle)
            .child(
                div()
                    .flex_shrink_0()
                    .text_size(px(12.5))
                    .text_color(theme.text_muted)
                    .child(label),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .justify_end()
                    .font_family(mono_font_family())
                    .text_size(px(12.5))
                    .text_color(theme.text_secondary)
                    .truncate()
                    .child(SharedString::from(value)),
            )
    }
}

impl Render for SettingsView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let (dark_mode, lang, settings, build_info, install_kind, update_status) = {
            let state = self.telemetry.read(cx);
            (
                state.dark_mode,
                state.resolved_language,
                state.hub.settings(),
                state.hub.build_info(),
                state.hub.install_kind().clone(),
                state.update_status.clone(),
            )
        };

        let next_placeholder = Self::token_placeholder(lang);
        if next_placeholder != self.last_token_placeholder {
            self.last_token_placeholder = next_placeholder;
            self.github_token_input.update(cx, |input, cx| {
                input.set_placeholder(next_placeholder, window, cx);
            });
        }

        let theme = ThemePalette::from_dark(dark_mode);
        let vw = f32::from(window.viewport_size().width);
        let wide = vw >= 920.0;
        let density = UiDensity::from_viewport(vw);
        let card_pad = match density {
            UiDensity::Compact => 16.0,
            UiDensity::Standard => 20.0,
            UiDensity::Spacious => 22.0,
        };
        let content_max_w = match density {
            UiDensity::Compact => 780.0,
            UiDensity::Standard => 860.0,
            UiDensity::Spacious => 940.0,
        };

        let active = self.active_section;
        let section_body =
            match active {
                SettingsSection::Appearance => div()
                    .child(self.render_appearance_section(&settings, card_pad, lang, theme, cx)),
                SettingsSection::Performance => div()
                    .child(self.render_performance_section(&settings, card_pad, lang, theme, cx)),
                SettingsSection::Market => {
                    div().child(self.render_market_section(&settings, card_pad, lang, theme, cx))
                }
                SettingsSection::System => {
                    div().child(self.render_system_section(&settings, card_pad, lang, theme))
                }
                SettingsSection::Updates => div().child(self.render_updates_section(
                    &settings,
                    build_info,
                    &install_kind,
                    &update_status,
                    card_pad,
                    lang,
                    theme,
                    cx,
                )),
            };

        let mut right_content = div()
            .id("settings-content-scroll")
            .flex_1()
            .min_w_0()
            .min_h_0()
            .overflow_y_scroll()
            .p(px(24.0));
        if wide {
            right_content = right_content.h_full();
        }
        let right_content = right_content.child(
            div()
                .w_full()
                .max_w(px(content_max_w))
                .flex()
                .flex_col()
                .gap(px(18.0))
                // Section Header
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .gap(px(4.0))
                        .child(
                            div()
                                .text_size(px(20.0))
                                .font_weight(FontWeight::BOLD)
                                .text_color(theme.text_primary)
                                .child(active.label(lang)),
                        )
                        .child(
                            div()
                                .text_size(px(13.0))
                                .text_color(theme.text_muted)
                                .child(active.description(lang)),
                        ),
                )
                // Active Section Cards
                .child(section_body),
        );

        if wide {
            div()
                .size_full()
                .flex()
                .flex_row()
                .overflow_hidden()
                .child(self.render_section_rail(true, density, lang, theme, cx))
                .child(right_content)
        } else {
            div()
                .size_full()
                .flex()
                .flex_col()
                .overflow_hidden()
                .child(self.render_section_rail(false, density, lang, theme, cx))
                .child(right_content)
        }
    }
}
