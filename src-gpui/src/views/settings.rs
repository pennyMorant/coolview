use std::time::Duration;

use coolview_app::{
    AppLanguage, AppSettings, BuildInfo, ChartRefreshMode, InstallKind, UpdateChannel, UpdateStatus,
};
use gpui_kit::{
    App, AppContext, ClipboardItem, Context, Entity, Focusable, FontWeight, Hsla,
    InteractiveElement, IntoElement, ParentElement, Render, SharedString,
    StatefulInteractiveElement, Styled, Subscription, Task, Window,
    assets::IconName,
    component::input::{Input, InputEvent, InputState},
    div, px,
};

use crate::i18n::t;
use crate::state::TelemetryEntity;
use crate::theme::{
    SHAPE_LG, SHAPE_MD, SHAPE_SM, ThemePalette, UiDensity, mono_font_family, ui_font_family,
};
use crate::tray::TrayCapabilities;
use crate::widgets::macos_chrome::{
    animated_sidebar_slot, content_stage_sheet, floating_glass_sidebar, sidebar_nav_row,
    sidebar_section_title, subpage_transition,
};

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

const MCP_CONFIG_SNIPPET: &str = r#"{ "command": "coolview", "args": ["--mcp"] }"#;

fn build_mcp_config_json() -> String {
    let exe_path = std::env::current_exe()
        .ok()
        .map(|p| p.display().to_string())
        .unwrap_or_else(|| "coolview".to_string());
    let escaped_exe = exe_path.replace('\\', "\\\\").replace('"', "\\\"");
    format!(
        "{{\n  \"mcpServers\": {{\n    \"coolview\": {{\n      \"command\": \"{escaped_exe}\",\n      \"args\": [\"--mcp\"]\n    }}\n  }}\n}}"
    )
}

fn primary_button_hover(theme: ThemePalette) -> Hsla {
    let mut bg = theme.primary_container;
    bg.l = if theme.is_dark {
        (bg.l + 0.06).min(1.0)
    } else {
        (bg.l - 0.05).max(0.0)
    };
    bg
}

fn card_hover_border(theme: ThemePalette) -> Hsla {
    theme.border_strong
}

fn settings_card(card_pad: f32, card_hover: Hsla, theme: ThemePalette) -> gpui_kit::Div {
    let card = div()
        .p(px(card_pad))
        .rounded(px(SHAPE_LG))
        .bg(theme.surface_container)
        .border_1()
        .border_color(theme.border_subtle)
        .hover(move |s| s.border_color(card_hover));
    if theme.is_dark {
        card
    } else {
        card.shadow_xs()
    }
}

fn render_status_dot(color: Hsla, filled: bool) -> impl IntoElement {
    let dot = div().flex_shrink_0().w(px(6.0)).h(px(6.0)).rounded_full();
    if filled {
        dot.bg(color)
    } else {
        dot.border_1().border_color(color)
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
    let hover_track_bg = if enabled {
        Hsla {
            l: if theme.is_dark {
                (theme.accent.l + 0.05).min(1.0)
            } else {
                (theme.accent.l - 0.05).max(0.0)
            },
            ..theme.accent
        }
    } else {
        theme.surface_high
    };
    let hover_track_border = if enabled {
        hover_track_bg
    } else {
        theme.accent
    };

    let thumb_border = theme.scrim.opacity(if theme.is_dark { 0.28 } else { 0.16 });
    let thumb_bg = if theme.is_dark {
        theme.text_primary
    } else {
        theme.on_accent
    };

    let track = div()
        .w(px(40.0))
        .h(px(22.0))
        .p(px(2.0))
        .rounded_full()
        .bg(track_bg)
        .border_1()
        .border_color(track_border)
        .hover(move |s| s.bg(hover_track_bg).border_color(hover_track_border))
        .flex()
        .flex_row()
        .items_center()
        .child(
            div()
                .w(px(16.0))
                .h(px(16.0))
                .rounded_full()
                .bg(thumb_bg)
                .border_1()
                .border_color(thumb_border)
                .shadow_xs(),
        );

    let track = if enabled {
        track.justify_end()
    } else {
        track.justify_start()
    };

    div()
        .id(id)
        .flex_shrink_0()
        .px(px(2.0))
        .py(px(4.0))
        .cursor_pointer()
        .flex()
        .items_center()
        .justify_center()
        .on_click(move |_ev, window, cx| {
            cx.stop_propagation();
            on_toggle(window, cx);
        })
        .child(track)
}

/// Full-page MD3 Lumen Deck dual-pane Preferences view (`ActivePage::Settings`).
pub struct SettingsView {
    telemetry: TelemetryEntity,
    tray_caps: TrayCapabilities,
    active_section: SettingsSection,
    last_active_section: SettingsSection,
    subpage_epoch: u64,
    github_token_input: Entity<InputState>,
    last_token_placeholder: &'static str,
    token_visible: bool,
    token_saved_flash: bool,
    token_flash_task: Option<Task<()>>,
    mcp_copied_flash: bool,
    mcp_flash_task: Option<Task<()>>,
    mcp_copied_feedback: bool,
    mcp_feedback_task: Option<Task<()>>,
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
            last_active_section: SettingsSection::Appearance,
            subpage_epoch: 0,
            github_token_input,
            last_token_placeholder: initial_placeholder,
            token_visible: false,
            token_saved_flash: false,
            token_flash_task: None,
            mcp_copied_flash: false,
            mcp_flash_task: None,
            mcp_copied_feedback: false,
            mcp_feedback_task: None,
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

    fn copy_mcp_config(&mut self, cx: &mut Context<Self>) {
        cx.write_to_clipboard(ClipboardItem::new_string(MCP_CONFIG_SNIPPET.to_string()));
        self.mcp_copied_flash = true;
        self.mcp_flash_task = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(Duration::from_secs(2)).await;
            let _ = this.update(cx, |view, cx| {
                view.mcp_copied_flash = false;
                view.mcp_flash_task = None;
                cx.notify();
            });
        }));
        cx.notify();
    }

    fn copy_mcp_config_json(&mut self, mcp_json: String, cx: &mut Context<Self>) {
        cx.write_to_clipboard(ClipboardItem::new_string(mcp_json));
        self.mcp_copied_feedback = true;
        self.mcp_feedback_task = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(Duration::from_secs(2)).await;
            let _ = this.update(cx, |view, cx| {
                view.mcp_copied_feedback = false;
                view.mcp_feedback_task = None;
                cx.notify();
            });
        }));
        cx.notify();
    }

    fn render_glass_sidebar(
        &self,
        lang: AppLanguage,
        theme: &ThemePalette,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let mut inner = div()
            .id("settings-sidebar-scroll")
            .flex_1()
            .min_h_0()
            .overflow_y_scroll()
            .p(px(8.0))
            .flex()
            .flex_col()
            .gap(px(3.0))
            .child(sidebar_section_title(
                t(lang, "设置分类", "Categories"),
                theme,
            ));

        for (idx, section) in SettingsSection::ALL.into_iter().enumerate() {
            let active = self.active_section == section;
            inner = inner.child(
                sidebar_nav_row(
                    ("settings-rail-item", idx),
                    section.icon(),
                    section.label(lang),
                    None,
                    active,
                    theme,
                )
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.active_section = section;
                    cx.notify();
                })),
            );
        }

        floating_glass_sidebar(204.0, theme).child(inner)
    }

    fn render_compact_section_strip(
        &self,
        lang: AppLanguage,
        theme: ThemePalette,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let hover_bg = theme.row_hover;
        let hover_border = theme.border_subtle;
        let text_primary = theme.text_primary;
        let transparent = theme.transparent;

        div()
            .w_full()
            .flex_shrink_0()
            .px(px(16.0))
            .py(px(10.0))
            .bg(theme.surface_low)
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
                        let mut item = div()
                            .id(("settings-rail-pill", idx))
                            .h(px(32.0))
                            .px(px(11.0))
                            .rounded(px(SHAPE_SM))
                            .cursor_pointer()
                            .bg(if active {
                                theme.secondary_container
                            } else {
                                transparent
                            })
                            .border_1()
                            .border_color(if active {
                                theme.border_subtle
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
                                        .border_color(hover_border)
                                        .text_color(text_primary)
                                }
                            })
                            .flex()
                            .flex_row()
                            .items_center()
                            .gap(px(6.0))
                            .whitespace_nowrap()
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.active_section = section;
                                cx.notify();
                            }))
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .text_size(px(14.0))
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
                            );
                        if active && !theme.is_dark {
                            item = item.shadow_xs();
                        }
                        item
                    }),
            )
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
        let hover_border = theme.border_subtle;
        let text_primary = theme.text_primary;
        let card_hover = card_hover_border(theme);
        let transparent = theme.transparent;

        let appearance_options: [(bool, IconName, &'static str); 2] = [
            (true, IconName::Moon, t(lang, "深色", "Dark")),
            (false, IconName::Sun, t(lang, "浅色", "Light")),
        ];
        let language_options: [(AppLanguage, &'static str); 3] = [
            (AppLanguage::System, t(lang, "跟随系统", "System")),
            (AppLanguage::ZhCn, "简体中文"),
            (AppLanguage::EnUs, "English"),
        ];

        div()
            .flex()
            .flex_col()
            .gap(px(12.0))
            // Card 1: Theme
            .child(
                settings_card(card_pad, card_hover, theme)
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
                            .gap(px(3.5))
                            .child(
                                div()
                                    .text_size(px(14.5))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(theme.text_primary)
                                    .child(t(lang, "深色 / 浅色外观", "Appearance (Dark / Light)")),
                            )
                            .child(
                                div()
                                    .text_size(px(12.5))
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
                            .rounded(px(SHAPE_MD))
                            .bg(theme.surface_lowest)
                            .border_1()
                            .border_color(theme.border_subtle)
                            .children(appearance_options.into_iter().enumerate().map(
                                |(idx, (is_dark_opt, icon, label))| {
                                    let active = dark_mode == is_dark_opt;
                                    let pill_text = label.to_string();
                                    let mut pill = div()
                                        .id(("settings-theme-pill", idx))
                                        .h(px(28.0))
                                        .px(px(11.0))
                                        .rounded(px(SHAPE_SM))
                                        .border_1()
                                        .border_color(if active {
                                            theme.border_strong
                                        } else {
                                            transparent
                                        })
                                        .cursor_pointer()
                                        .flex()
                                        .flex_row()
                                        .items_center()
                                        .gap(px(5.5))
                                        .text_size(px(12.5))
                                        .whitespace_nowrap()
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
                                                    .border_color(hover_border)
                                                    .text_color(text_primary)
                                            }
                                        })
                                        .on_click(cx.listener(move |this, _, _, cx| {
                                            this.telemetry.update(cx, |s, cx| {
                                                s.set_dark_mode(is_dark_opt, cx)
                                            });
                                        }))
                                        .child(
                                            div()
                                                .w(px(14.0))
                                                .h(px(14.0))
                                                .flex()
                                                .items_center()
                                                .justify_center()
                                                .text_size(px(13.0))
                                                .child(icon),
                                        )
                                        .child(SharedString::from(pill_text));
                                    if active && !theme.is_dark {
                                        pill = pill.shadow_xs();
                                    }
                                    pill
                                },
                            )),
                    ),
            )
            // Card 2: Language
            .child(
                settings_card(card_pad, card_hover, theme)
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
                            .gap(px(3.5))
                            .child(
                                div()
                                    .text_size(px(14.5))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(theme.text_primary)
                                    .child(t(lang, "界面显示语言", "Display Language")),
                            )
                            .child(
                                div()
                                    .text_size(px(12.5))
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
                            .rounded(px(SHAPE_MD))
                            .bg(theme.surface_lowest)
                            .border_1()
                            .border_color(theme.border_subtle)
                            .children(language_options.into_iter().enumerate().map(
                                |(idx, (lang_opt, label))| {
                                    let active = language == lang_opt;
                                    let pill_text = label.to_string();
                                    let mut pill = div()
                                        .id(("settings-lang-pill", idx))
                                        .h(px(28.0))
                                        .px(px(11.0))
                                        .rounded(px(SHAPE_SM))
                                        .border_1()
                                        .border_color(if active {
                                            theme.border_strong
                                        } else {
                                            transparent
                                        })
                                        .cursor_pointer()
                                        .flex()
                                        .items_center()
                                        .justify_center()
                                        .text_size(px(12.5))
                                        .whitespace_nowrap()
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
                                                    .border_color(hover_border)
                                                    .text_color(text_primary)
                                            }
                                        })
                                        .on_click(cx.listener(move |this, _, _, cx| {
                                            this.telemetry.update(cx, |s, cx| {
                                                s.set_language(lang_opt, cx)
                                            });
                                        }))
                                        .child(SharedString::from(pill_text));
                                    if active && !theme.is_dark {
                                        pill = pill.shadow_xs();
                                    }
                                    pill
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
        let hover_border = theme.border_subtle;
        let text_primary = theme.text_primary;
        let card_hover = card_hover_border(theme);
        let transparent = theme.transparent;

        let interval_options: [(u64, &'static str); 4] =
            [(500, "500ms"), (1000, "1s"), (2000, "2s"), (5000, "5s")];

        let refresh_mode_options: [(ChartRefreshMode, IconName, &'static str); 3] = [
            (
                ChartRefreshMode::Eco1Hz,
                IconName::Leaf,
                t(lang, "省电 1Hz", "Eco 1Hz"),
            ),
            (
                ChartRefreshMode::Balanced30Hz,
                IconName::Zap,
                t(lang, "均衡 30Hz", "Balanced 30Hz"),
            ),
            (
                ChartRefreshMode::NativeDisplay,
                IconName::Monitor,
                t(lang, "跟随显示器", "Display VSync"),
            ),
        ];

        div()
            .flex()
            .flex_col()
            .gap(px(12.0))
            // Card 1: Sampling Interval
            .child(
                settings_card(card_pad, card_hover, theme)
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
                            .gap(px(3.5))
                            .child(
                                div()
                                    .text_size(px(14.5))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(theme.text_primary)
                                    .child(t(lang, "采样刷新周期", "Sampling Interval")),
                            )
                            .child(
                                div()
                                    .text_size(px(12.5))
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
                            .rounded(px(SHAPE_MD))
                            .bg(theme.surface_lowest)
                            .border_1()
                            .border_color(theme.border_subtle)
                            .children(interval_options.into_iter().enumerate().map(
                                |(idx, (ms, label))| {
                                    let active = current_interval == ms;
                                    let pill_text = label.to_string();
                                    let mut pill = div()
                                        .id(("settings-interval-pill", idx))
                                        .h(px(28.0))
                                        .px(px(11.0))
                                        .rounded(px(SHAPE_SM))
                                        .border_1()
                                        .border_color(if active {
                                            theme.border_strong
                                        } else {
                                            transparent
                                        })
                                        .cursor_pointer()
                                        .flex()
                                        .items_center()
                                        .justify_center()
                                        .font_family(mono_font_family())
                                        .text_size(px(12.5))
                                        .whitespace_nowrap()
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
                                                    .border_color(hover_border)
                                                    .text_color(text_primary)
                                            }
                                        })
                                        .on_click(cx.listener(move |this, _, _, cx| {
                                            this.telemetry.update(cx, |s, cx| {
                                                s.set_sample_interval_ms(ms, cx)
                                            });
                                        }))
                                        .child(SharedString::from(pill_text));
                                    if active && !theme.is_dark {
                                        pill = pill.shadow_xs();
                                    }
                                    pill
                                },
                            )),
                    ),
            )
            // Card 2: Chart Refresh Mode
            .child(
                settings_card(card_pad, card_hover, theme)
                    .flex()
                    .flex_col()
                    .gap(px(12.0))
                    .child(
                        div()
                            .min_w_0()
                            .flex()
                            .flex_col()
                            .gap(px(3.5))
                            .child(
                                div()
                                    .text_size(px(14.5))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(theme.text_primary)
                                    .child(t(lang, "实时曲线刷新模式", "Chart Refresh Mode")),
                            )
                            .child(
                                div()
                                    .text_size(px(12.5))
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
                            .gap(px(2.0))
                            .p(px(3.0))
                            .rounded(px(SHAPE_MD))
                            .bg(theme.surface_lowest)
                            .border_1()
                            .border_color(theme.border_subtle)
                            .children(refresh_mode_options.into_iter().enumerate().map(
                                |(idx, (mode_opt, icon, label))| {
                                    let active = chart_refresh_mode == mode_opt;
                                    let mut pill = div()
                                        .id(("settings-refresh-mode-pill", idx))
                                        .h(px(28.0))
                                        .px(px(11.0))
                                        .rounded(px(SHAPE_SM))
                                        .border_1()
                                        .border_color(if active {
                                            theme.border_strong
                                        } else {
                                            transparent
                                        })
                                        .cursor_pointer()
                                        .flex()
                                        .flex_row()
                                        .items_center()
                                        .gap(px(5.5))
                                        .text_size(px(12.5))
                                        .whitespace_nowrap()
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
                                                    .border_color(hover_border)
                                                    .text_color(text_primary)
                                            }
                                        })
                                        .on_click(cx.listener(move |this, _, _, cx| {
                                            this.telemetry.update(cx, |s, cx| {
                                                s.set_chart_refresh_mode(mode_opt, cx)
                                            });
                                        }))
                                        .child(
                                            div()
                                                .w(px(14.0))
                                                .h(px(14.0))
                                                .flex()
                                                .items_center()
                                                .justify_center()
                                                .text_size(px(13.0))
                                                .child(icon),
                                        )
                                        .child(label);
                                    if active && !theme.is_dark {
                                        pill = pill.shadow_xs();
                                    }
                                    pill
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
        let border_strong = theme.border_strong;
        let card_hover = card_hover_border(theme);
        let primary_hover = primary_button_hover(theme);
        let text_primary = theme.text_primary;

        enum TokenStatusKind {
            Saved,
            Configured,
            Anonymous,
        }

        let (token_status_kind, status_badge_text, status_fg, status_bg) = if self.token_saved_flash
        {
            (
                TokenStatusKind::Saved,
                t(lang, "已保存至配置", "Saved"),
                theme.status_healthy,
                theme.status_healthy_bg,
            )
        } else if has_saved_token {
            (
                TokenStatusKind::Configured,
                t(lang, "已配置 (5000/hr)", "Configured (5000/hr)"),
                theme.status_healthy,
                theme.status_healthy_bg,
            )
        } else {
            (
                TokenStatusKind::Anonymous,
                t(lang, "匿名模式 (60/hr)", "Anonymous (60/hr)"),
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
                settings_card(card_pad, card_hover, theme)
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
                                    .border_1()
                                    .border_color(theme.border_subtle)
                                    .flex()
                                    .flex_row()
                                    .items_center()
                                    .gap(px(6.0))
                                    .font_family(mono_font_family())
                                    .text_size(px(12.0))
                                    .font_weight(FontWeight::MEDIUM)
                                    .text_color(status_fg)
                                    .child(match token_status_kind {
                                        TokenStatusKind::Saved => div()
                                            .flex()
                                            .items_center()
                                            .justify_center()
                                            .text_size(px(12.5))
                                            .child(IconName::Check),
                                        TokenStatusKind::Configured => {
                                            div().child(render_status_dot(status_fg, true))
                                        }
                                        TokenStatusKind::Anonymous => {
                                            div().child(render_status_dot(status_fg, false))
                                        }
                                    })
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
                                    .hover(move |s| s.border_color(border_strong))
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
                                    .px(px(14.0))
                                    .rounded(px(SHAPE_SM))
                                    .cursor_pointer()
                                    .bg(theme.surface_low)
                                    .border_1()
                                    .border_color(theme.outline_variant)
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .text_size(px(12.5))
                                    .whitespace_nowrap()
                                    .font_weight(FontWeight::MEDIUM)
                                    .text_color(theme.text_secondary)
                                    .hover(move |s| {
                                        s.bg(hover_bg)
                                            .border_color(border_strong)
                                            .text_color(text_primary)
                                    })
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
                                            .px(px(14.0))
                                            .rounded(px(SHAPE_SM))
                                            .cursor_pointer()
                                            .bg(theme.primary_container)
                                            .border_1()
                                            .border_color(theme.border_subtle)
                                            .hover(move |s| {
                                                s.bg(primary_hover).border_color(card_hover)
                                            })
                                            .text_size(px(12.5))
                                            .whitespace_nowrap()
                                            .font_weight(FontWeight::SEMIBOLD)
                                            .text_color(theme.on_primary_container)
                                            .flex()
                                            .flex_row()
                                            .items_center()
                                            .justify_center()
                                            .gap(px(6.0))
                                            .on_click(cx.listener(|this, _, _, cx| {
                                                this.save_github_token(cx);
                                            }))
                                            .child(
                                                div()
                                                    .flex()
                                                    .items_center()
                                                    .justify_center()
                                                    .text_size(px(13.5))
                                                    .child(IconName::Check),
                                            )
                                            .child(t(lang, "保存", "Save")),
                                    )
                                    .child(
                                        div()
                                            .id("settings-token-clear")
                                            .h(px(34.0))
                                            .px(px(14.0))
                                            .rounded(px(SHAPE_SM))
                                            .cursor_pointer()
                                            .bg(theme.surface_low)
                                            .border_1()
                                            .border_color(theme.outline_variant)
                                            .text_size(px(12.5))
                                            .whitespace_nowrap()
                                            .font_weight(FontWeight::MEDIUM)
                                            .text_color(theme.text_secondary)
                                            .hover(move |s| {
                                                s.bg(hover_bg)
                                                    .border_color(border_strong)
                                                    .text_color(text_primary)
                                            })
                                            .flex()
                                            .flex_row()
                                            .items_center()
                                            .justify_center()
                                            .gap(px(6.0))
                                            .on_click(cx.listener(|this, _, window, cx| {
                                                this.clear_github_token(window, cx);
                                            }))
                                            .child(
                                                div()
                                                    .flex()
                                                    .items_center()
                                                    .justify_center()
                                                    .text_size(px(13.0))
                                                    .child(IconName::Trash),
                                            )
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
                            .border_1()
                            .border_color(theme.border_subtle)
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
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let close_to_tray = settings.close_to_tray;
        let mcp_enabled = settings.mcp_enabled;
        let tray_available = self.tray_caps.status_notifier_available;
        let hover_bg = theme.row_hover;
        let border_strong = theme.border_strong;
        let card_hover = card_hover_border(theme);
        let text_primary = theme.text_primary;

        let (tray_note_text, tray_note_fg, tray_note_bg) = if tray_available {
            (
                t(
                    lang,
                    "已检测到 D-Bus StatusNotifierWatcher 系统托盘宿主，可安全驻留后台",
                    "D-Bus StatusNotifierWatcher tray host detected — safe to run in background",
                ),
                theme.status_healthy,
                theme.status_healthy_bg,
            )
        } else {
            (
                t(
                    lang,
                    "当前桌面未检测到系统托盘宿主，已自动启用防幽灵驻留保护",
                    "No system tray host detected — ghost-process protection enabled automatically",
                ),
                theme.status_warning,
                theme.status_warning_bg,
            )
        };

        let telemetry_tray = self.telemetry.clone();
        let telemetry_tray_row = self.telemetry.clone();
        let telemetry_mcp = self.telemetry.clone();
        let telemetry_mcp_row = self.telemetry.clone();
        let mcp_copied = self.mcp_copied_flash;

        div()
            .flex()
            .flex_col()
            .gap(px(12.0))
            // Card 1: Close to Tray
            .child(
                settings_card(card_pad, card_hover, theme)
                    .flex()
                    .flex_col()
                    .gap(px(10.0))
                    .child(
                        div()
                            .id("settings-close-to-tray-row-hit")
                            .px(px(8.0))
                            .mx(px(-8.0))
                            .py(px(4.0))
                            .rounded(px(SHAPE_SM))
                            .cursor_pointer()
                            .hover(move |s| s.bg(hover_bg))
                            .on_click(move |_ev, _window, cx| {
                                telemetry_tray_row.update(cx, |s, cx| {
                                    s.set_close_to_tray(!close_to_tray, cx);
                                });
                            })
                            .flex()
                            .flex_row()
                            .items_center()
                            .justify_between()
                            .gap(px(14.0))
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .flex()
                                    .flex_col()
                                    .gap(px(3.5))
                                    .child(
                                        div()
                                            .text_size(px(14.5))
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
                                            .text_size(px(12.5))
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
                            .border_1()
                            .border_color(theme.border_subtle)
                            .flex()
                            .flex_row()
                            .items_center()
                            .gap(px(8.0))
                            .text_size(px(12.5))
                            .text_color(tray_note_fg)
                            .child(if tray_available {
                                div().child(render_status_dot(tray_note_fg, true))
                            } else {
                                div()
                                    .flex_shrink_0()
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .text_size(px(14.0))
                                    .child(IconName::TriangleAlert)
                            })
                            .child(div().flex_1().min_w_0().child(tray_note_text)),
                    ),
            )
            // Card 2: AI Diagnostics Interface (Read-Only MCP Server)
            .child(
                settings_card(card_pad, card_hover, theme)
                    .flex()
                    .flex_col()
                    .gap(px(10.0))
                    .child(
                        div()
                            .id("settings-mcp-row-hit")
                            .px(px(8.0))
                            .mx(px(-8.0))
                            .py(px(4.0))
                            .rounded(px(SHAPE_SM))
                            .cursor_pointer()
                            .hover(move |s| s.bg(hover_bg))
                            .on_click(move |_ev, _window, cx| {
                                telemetry_mcp_row.update(cx, |s, cx| {
                                    s.set_mcp_enabled(!mcp_enabled, cx);
                                });
                            })
                            .flex()
                            .flex_row()
                            .items_center()
                            .justify_between()
                            .gap(px(14.0))
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .flex()
                                    .flex_col()
                                    .gap(px(3.5))
                                    .child(
                                        div()
                                            .flex()
                                            .flex_row()
                                            .flex_wrap()
                                            .items_center()
                                            .gap(px(8.0))
                                            .child(
                                                div()
                                                    .text_size(px(14.5))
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
                                                    .font_weight(FontWeight::MEDIUM)
                                                    .text_color(theme.on_primary_container)
                                                    .child(t(lang, "只读隔离", "Read-Only")),
                                            ),
                                    )
                                    .child(
                                        div()
                                            .text_size(px(12.5))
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
                            .rounded(px(SHAPE_MD))
                            .bg(theme.surface_lowest)
                            .border_1()
                            .border_color(theme.border_subtle)
                            .overflow_hidden()
                            .flex()
                            .flex_col()
                            // Crisp top header strip
                            .child(
                                div()
                                    .px(px(12.0))
                                    .py(px(8.0))
                                    .bg(theme.surface_low)
                                    .border_b_1()
                                    .border_color(theme.border_subtle)
                                    .flex()
                                    .flex_row()
                                    .flex_wrap()
                                    .items_center()
                                    .justify_between()
                                    .gap(px(8.0))
                                    .child(
                                        div()
                                            .flex()
                                            .flex_row()
                                            .flex_wrap()
                                            .items_center()
                                            .gap(px(8.0))
                                            .min_w_0()
                                            .child(
                                                div()
                                                    .flex_shrink_0()
                                                    .flex()
                                                    .items_center()
                                                    .justify_center()
                                                    .text_size(px(13.0))
                                                    .text_color(theme.text_muted)
                                                    .child(IconName::Terminal),
                                            )
                                            .child(
                                                div()
                                                    .font_family(mono_font_family())
                                                    .text_size(px(11.5))
                                                    .font_weight(FontWeight::MEDIUM)
                                                    .text_color(theme.text_secondary)
                                                    .truncate()
                                                    .child("claude_desktop_config.json / mcp.json"),
                                            )
                                            .child(
                                                div()
                                                    .flex_shrink_0()
                                                    .flex()
                                                    .flex_row()
                                                    .items_center()
                                                    .gap(px(5.0))
                                                    .text_size(px(11.5))
                                                    .font_weight(FontWeight::MEDIUM)
                                                    .text_color(if mcp_enabled {
                                                        theme.status_healthy
                                                    } else {
                                                        theme.text_muted
                                                    })
                                                    .child(render_status_dot(
                                                        if mcp_enabled {
                                                            theme.status_healthy
                                                        } else {
                                                            theme.text_muted
                                                        },
                                                        mcp_enabled,
                                                    ))
                                                    .child(if mcp_enabled {
                                                        t(lang, "stdio 接口已就绪", "stdio Ready")
                                                    } else {
                                                        t(lang, "接口已关闭", "Disabled")
                                                    }),
                                            ),
                                    )
                                    .child(
                                        div()
                                            .id("settings-mcp-copy-btn")
                                            .flex_shrink_0()
                                            .h(px(28.0))
                                            .px(px(11.0))
                                            .rounded(px(SHAPE_SM))
                                            .cursor_pointer()
                                            .bg(if mcp_copied {
                                                theme.status_healthy_bg
                                            } else {
                                                theme.surface_container
                                            })
                                            .border_1()
                                            .border_color(if mcp_copied {
                                                theme.status_healthy
                                            } else {
                                                theme.outline_variant
                                            })
                                            .text_size(px(11.5))
                                            .whitespace_nowrap()
                                            .font_weight(FontWeight::MEDIUM)
                                            .text_color(if mcp_copied {
                                                theme.status_healthy
                                            } else {
                                                theme.text_secondary
                                            })
                                            .hover(move |s| {
                                                if mcp_copied {
                                                    s
                                                } else {
                                                    s.bg(hover_bg)
                                                        .border_color(border_strong)
                                                        .text_color(text_primary)
                                                }
                                            })
                                            .flex()
                                            .flex_row()
                                            .items_center()
                                            .justify_center()
                                            .gap(px(5.0))
                                            .on_click(cx.listener(|this, _, _, cx| {
                                                this.copy_mcp_config(cx);
                                            }))
                                            .child(
                                                div()
                                                    .flex()
                                                    .items_center()
                                                    .justify_center()
                                                    .text_size(px(12.0))
                                                    .child(if mcp_copied {
                                                        IconName::Check
                                                    } else {
                                                        IconName::Copy
                                                    }),
                                            )
                                            .child(if mcp_copied {
                                                t(lang, "已复制", "Copied")
                                            } else {
                                                t(lang, "复制配置", "Copy")
                                            }),
                                    ),
                            )
                            // Code body
                            .child(
                                div()
                                    .px(px(12.0))
                                    .py(px(10.0))
                                    .font_family(mono_font_family())
                                    .text_size(px(12.5))
                                    .text_color(if mcp_enabled {
                                        theme.text_primary
                                    } else {
                                        theme.text_muted
                                    })
                                    .child(MCP_CONFIG_SNIPPET),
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
        let hover_border = theme.border_subtle;
        let text_primary = theme.text_primary;
        let card_hover = card_hover_border(theme);
        let primary_hover = primary_button_hover(theme);
        let transparent = theme.transparent;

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

        let (update_icon, update_summary, update_mono_detail, update_fg, update_cta) =
            match update_status {
                UpdateStatus::Idle => (
                    IconName::Clock,
                    t(
                        lang,
                        "尚未执行手动检查（后台自动检查已待命）",
                        "No manual check yet (background auto-check standing by)",
                    )
                    .to_string(),
                    None,
                    theme.text_muted,
                    Some((
                        IconName::RefreshCw,
                        t(lang, "立即检查", "Check Now"),
                        UpdateCta::Check,
                    )),
                ),
                UpdateStatus::Checking => (
                    IconName::RefreshCw,
                    t(
                        lang,
                        "正在连接 GitHub Releases 检查最新构建…",
                        "Checking GitHub Releases for latest build…",
                    )
                    .to_string(),
                    None,
                    theme.accent,
                    None,
                ),
                UpdateStatus::UpToDate { checked_version } => (
                    IconName::Check,
                    t(lang, "已是最新版本", "Up to date").to_string(),
                    Some(checked_version.clone()),
                    theme.status_healthy,
                    Some((
                        IconName::RefreshCw,
                        t(lang, "重新检查", "Recheck"),
                        UpdateCta::Check,
                    )),
                ),
                UpdateStatus::Available(c) => (
                    IconName::CircleArrowUp,
                    t(lang, "发现可用更新", "Update available").to_string(),
                    Some(format!("{} ({})", c.version_label, c.asset_name)),
                    theme.accent,
                    Some((
                        IconName::Download,
                        t(lang, "一键下载更新", "Download Update"),
                        UpdateCta::Install,
                    )),
                ),
                UpdateStatus::Downloading {
                    candidate,
                    progress_hint,
                } => (
                    IconName::Download,
                    t(lang, "正在下载", "Downloading").to_string(),
                    Some(format!("{} · {progress_hint}", candidate.version_label)),
                    theme.accent,
                    None,
                ),
                UpdateStatus::Verifying { candidate } => (
                    IconName::Shield,
                    t(
                        lang,
                        "正在校验 SHA-256 哈希签名…",
                        "Verifying SHA-256 checksum…",
                    )
                    .to_string(),
                    Some(candidate.version_label.clone()),
                    theme.accent,
                    None,
                ),
                UpdateStatus::InstallingPackage { candidate } => (
                    IconName::Package,
                    t(
                        lang,
                        "正在调用系统包管理器安装…",
                        "Installing via system package manager…",
                    )
                    .to_string(),
                    Some(candidate.version_label.clone()),
                    theme.accent,
                    None,
                ),
                UpdateStatus::ReadyToRestart { candidate, .. } => (
                    IconName::Check,
                    t(
                        lang,
                        "已验证就绪，重启即可生效",
                        "Verified and ready — restart to apply",
                    )
                    .to_string(),
                    Some(candidate.version_label.clone()),
                    theme.status_healthy,
                    Some((
                        IconName::CircleArrowUp,
                        t(lang, "立即重启", "Restart Now"),
                        UpdateCta::Relaunch,
                    )),
                ),
                UpdateStatus::ManualUpdateRequired { instruction, .. } => (
                    IconName::Terminal,
                    t(lang, "请执行命令更新", "Run manual update command").to_string(),
                    Some(instruction.clone()),
                    theme.status_warning,
                    Some((
                        IconName::RefreshCw,
                        t(lang, "重新检查", "Recheck"),
                        UpdateCta::Check,
                    )),
                ),
                UpdateStatus::Failed { message } => (
                    IconName::TriangleAlert,
                    if lang.is_zh() {
                        format!("检查/更新失败: {message}")
                    } else {
                        format!("Update check failed: {message}")
                    },
                    None,
                    theme.status_warning,
                    Some((
                        IconName::RefreshCw,
                        t(lang, "重试检查", "Retry"),
                        UpdateCta::Check,
                    )),
                ),
            };

        let telemetry_auto = self.telemetry.clone();
        let version_badge = build_info.display_badge();
        let install_label = install_kind.label().to_string();
        let config_path = AppSettings::config_path().display().to_string();
        let mcp_json = build_mcp_config_json();
        let mcp_json_for_copy = mcp_json.clone();
        let mcp_copied_feedback = self.mcp_copied_feedback;

        div()
            .flex()
            .flex_col()
            .gap(px(12.0))
            // Card 1: Release Channel + Auto-Check + Live Update Status
            .child(
                settings_card(card_pad, card_hover, theme)
                    .flex()
                    .flex_col()
                    .gap(px(12.0))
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
                                    .gap(px(3.5))
                                    .child(
                                        div()
                                            .text_size(px(14.5))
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
                                            .text_size(px(12.5))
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
                                    .rounded(px(SHAPE_MD))
                                    .bg(theme.surface_lowest)
                                    .border_1()
                                    .border_color(theme.border_subtle)
                                    .children(channel_options.into_iter().enumerate().map(
                                        |(idx, (ch_opt, label))| {
                                            let active = update_channel == ch_opt;
                                            let pill_text = label.to_string();
                                            let mut pill = div()
                                                .id(("settings-channel-pill", idx))
                                                .h(px(28.0))
                                                .px(px(11.0))
                                                .rounded(px(SHAPE_SM))
                                                .border_1()
                                                .border_color(if active {
                                                    theme.border_strong
                                                } else {
                                                    transparent
                                                })
                                                .cursor_pointer()
                                                .flex()
                                                .items_center()
                                                .justify_center()
                                                .text_size(px(12.5))
                                                .whitespace_nowrap()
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
                                                            .border_color(hover_border)
                                                            .text_color(text_primary)
                                                    }
                                                })
                                                .on_click(cx.listener(move |this, _, _, cx| {
                                                    this.telemetry.update(cx, |s, cx| {
                                                        s.set_update_channel(ch_opt, cx)
                                                    });
                                                }))
                                                .child(SharedString::from(pill_text));
                                            if active && !theme.is_dark {
                                                pill = pill.shadow_xs();
                                            }
                                            pill
                                        },
                                    )),
                            ),
                    )
                    .child({
                        let telemetry_auto_row = self.telemetry.clone();
                        div()
                            .id("settings-auto-update-row")
                            .pt(px(10.0))
                            .border_t_1()
                            .border_color(theme.border_subtle)
                            .child(
                                div()
                                    .id("settings-auto-update-row-hit")
                                    .px(px(8.0))
                                    .mx(px(-8.0))
                                    .py(px(2.0))
                                    .rounded(px(SHAPE_SM))
                                    .cursor_pointer()
                                    .hover(move |s| s.bg(hover_bg))
                                    .on_click(move |_ev, _window, cx| {
                                        telemetry_auto_row.update(cx, |s, cx| {
                                            s.set_auto_check_updates(!auto_check_updates, cx);
                                        });
                                    })
                                    .flex()
                                    .flex_row()
                                    .items_center()
                                    .justify_between()
                                    .gap(px(12.0))
                                    .child(
                                        div()
                                            .flex_1()
                                            .min_w_0()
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
                    })
                    // Live UpdateStatus banner
                    .child(
                        div()
                            .p(px(12.0))
                            .rounded(px(SHAPE_MD))
                            .bg(theme.surface_lowest)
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
                                    .flex_1()
                                    .min_w(px(200.0))
                                    .flex()
                                    .flex_row()
                                    .flex_wrap()
                                    .items_center()
                                    .gap(px(8.0))
                                    .text_size(px(12.5))
                                    .text_color(update_fg)
                                    .child(
                                        div()
                                            .flex_shrink_0()
                                            .flex()
                                            .items_center()
                                            .justify_center()
                                            .text_size(px(14.0))
                                            .child(update_icon),
                                    )
                                    .child(
                                        div()
                                            .min_w_0()
                                            .child(SharedString::from(update_summary)),
                                    )
                                    .children(update_mono_detail.map(|detail| {
                                        div()
                                            .px(px(8.0))
                                            .py(px(2.0))
                                            .rounded(px(SHAPE_SM))
                                            .bg(theme.surface_container)
                                            .border_1()
                                            .border_color(theme.border_subtle)
                                            .font_family(mono_font_family())
                                            .text_size(px(12.0))
                                            .text_color(update_fg)
                                            .child(SharedString::from(detail))
                                    })),
                            )
                            .children(update_cta.map(|(cta_icon, cta_text, cta_kind)| {
                                div()
                                    .id("settings-update-cta-btn")
                                    .flex_shrink_0()
                                    .h(px(34.0))
                                    .px(px(14.0))
                                    .rounded(px(SHAPE_SM))
                                    .cursor_pointer()
                                    .bg(theme.primary_container)
                                    .border_1()
                                    .border_color(theme.border_subtle)
                                    .hover(move |s| s.bg(primary_hover).border_color(card_hover))
                                    .text_size(px(12.5))
                                    .whitespace_nowrap()
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(theme.on_primary_container)
                                    .flex()
                                    .flex_row()
                                    .items_center()
                                    .justify_center()
                                    .gap(px(6.0))
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.telemetry.update(cx, |s, cx| match cta_kind {
                                            UpdateCta::Check => s.trigger_update_check(cx),
                                            UpdateCta::Install => s.trigger_update_install(cx),
                                            UpdateCta::Relaunch => s.relaunch_into_update(cx),
                                        });
                                    }))
                                    .child(
                                        div()
                                            .flex()
                                            .items_center()
                                            .justify_center()
                                            .text_size(px(13.0))
                                            .child(cta_icon),
                                    )
                                    .child(cta_text)
                            })),
                    ),
            )
            // Card 2: Build & About Info
            .child(
                settings_card(card_pad, card_hover, theme)
                    .flex()
                    .flex_col()
                    .gap(px(12.0))
                    .child(
                        div()
                            .pb(px(12.0))
                            .border_b_1()
                            .border_color(theme.border_subtle)
                            .flex()
                            .flex_row()
                            .items_center()
                            .gap(px(12.0))
                            .child(
                                div()
                                    .flex_shrink_0()
                                    .child(crate::widgets::brand_logo::brand_logo(34.0)),
                            )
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
                                            .flex_wrap()
                                            .items_center()
                                            .gap(px(8.0))
                                            .child(
                                                div()
                                                    .text_size(px(16.0))
                                                    .font_weight(FontWeight::BOLD)
                                                    .text_color(theme.text_primary)
                                                    .child("Coolview"),
                                            )
                                            .child(
                                                div()
                                                    .px(px(7.0))
                                                    .py(px(1.5))
                                                    .rounded(px(SHAPE_SM))
                                                    .bg(theme.primary_container)
                                                    .border_1()
                                                    .border_color(theme.border_subtle)
                                                    .font_family(mono_font_family())
                                                    .text_size(px(11.5))
                                                    .font_weight(FontWeight::MEDIUM)
                                                    .text_color(theme.on_primary_container)
                                                    .child(SharedString::from(
                                                        version_badge.clone(),
                                                    )),
                                            ),
                                    )
                                    .child(
                                        div()
                                            .text_size(px(12.5))
                                            .text_color(theme.text_muted)
                                            .child(t(
                                                lang,
                                                "GPU 加速 Linux 系统监控与应用管理中心",
                                                "GPU-Accelerated Linux System Monitor & App Center",
                                            )),
                                    ),
                            ),
                    )
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .child(Self::render_meta_row(
                                t(lang, "构建版本", "Build Version"),
                                format!("Coolview {version_badge}"),
                                true,
                                theme,
                            ))
                            .child(Self::render_meta_row(
                                t(lang, "安装形态", "Install Kind"),
                                install_label,
                                true,
                                theme,
                            ))
                            .child(Self::render_meta_row(
                                t(lang, "配置文件", "Config File"),
                                config_path,
                                true,
                                theme,
                            ))
                            .child(Self::render_font_stack_row(lang, theme)),
                    ),
            )
            // Card 3: AI Diagnostics MCP (1-Click Config Copy)
            .child(
                settings_card(card_pad, card_hover, theme)
                    .flex()
                    .flex_col()
                    .gap(px(12.0))
                    .child(
                        div()
                            .flex()
                            .flex_row()
                            .items_start()
                            .gap(px(12.0))
                            .child(
                                div()
                                    .flex_shrink_0()
                                    .w(px(34.0))
                                    .h(px(34.0))
                                    .rounded(px(SHAPE_MD))
                                    .bg(theme.primary_container)
                                    .border_1()
                                    .border_color(theme.border_subtle)
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .text_size(px(16.0))
                                    .text_color(theme.on_primary_container)
                                    .child(IconName::Bot),
                            )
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
                                                        "AI 诊断协议 (MCP)",
                                                        "AI Diagnostics (MCP)",
                                                    )),
                                            )
                                            .child(
                                                div()
                                                    .px(px(7.0))
                                                    .py(px(1.5))
                                                    .rounded(px(SHAPE_SM))
                                                    .bg(theme.primary_container)
                                                    .border_1()
                                                    .border_color(theme.border_subtle)
                                                    .font_family(mono_font_family())
                                                    .text_size(px(11.0))
                                                    .font_weight(FontWeight::MEDIUM)
                                                    .text_color(theme.on_primary_container)
                                                    .child("STDIO · Read-Only"),
                                            ),
                                    )
                                    .child(
                                        div()
                                            .text_size(px(12.5))
                                            .text_color(theme.text_muted)
                                            .child(t(
                                                lang,
                                                "一键复制配置接入 Antigravity / Claude / Codex，让 AI 直接读取本机实时硬件、端口与失败服务日志。",
                                                "Copy config for Antigravity / Claude / Codex so AI agents can inspect live telemetry, ports, and failed services.",
                                            )),
                                    ),
                            ),
                    )
                    .child(
                        div()
                            .rounded(px(SHAPE_MD))
                            .bg(theme.surface_lowest)
                            .border_1()
                            .border_color(theme.border_subtle)
                            .overflow_hidden()
                            .flex()
                            .flex_col()
                            .child(
                                div()
                                    .px(px(12.0))
                                    .py(px(7.5))
                                    .bg(theme.surface_low)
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
                                            .gap(px(7.0))
                                            .min_w_0()
                                            .child(
                                                div()
                                                    .flex_shrink_0()
                                                    .flex()
                                                    .items_center()
                                                    .justify_center()
                                                    .text_size(px(12.5))
                                                    .text_color(theme.text_muted)
                                                    .child(IconName::Terminal),
                                            )
                                            .child(
                                                div()
                                                    .font_family(mono_font_family())
                                                    .text_size(px(11.5))
                                                    .font_weight(FontWeight::MEDIUM)
                                                    .text_color(theme.text_secondary)
                                                    .truncate()
                                                    .child("claude_desktop_config.json / mcp.json"),
                                            ),
                                    )
                                    .child({
                                        let accent_hover = Hsla {
                                            l: if theme.is_dark {
                                                (theme.accent.l + 0.06).min(0.95)
                                            } else {
                                                (theme.accent.l - 0.06).max(0.15)
                                            },
                                            ..theme.accent
                                        };
                                        div()
                                            .id("settings-copy-mcp-config")
                                            .flex_shrink_0()
                                            .h(px(28.0))
                                            .px(px(12.0))
                                            .rounded(px(SHAPE_SM))
                                            .cursor_pointer()
                                            .bg(if mcp_copied_feedback {
                                                theme.status_healthy_bg
                                            } else {
                                                theme.accent
                                            })
                                            .border_1()
                                            .border_color(if mcp_copied_feedback {
                                                theme.status_healthy
                                            } else {
                                                theme.accent
                                            })
                                            .hover(move |s| {
                                                if mcp_copied_feedback {
                                                    s
                                                } else {
                                                    s.bg(accent_hover).border_color(accent_hover)
                                                }
                                            })
                                            .text_size(px(12.0))
                                            .whitespace_nowrap()
                                            .font_weight(FontWeight::SEMIBOLD)
                                            .text_color(if mcp_copied_feedback {
                                                theme.status_healthy
                                            } else {
                                                theme.on_accent
                                            })
                                            .flex()
                                            .flex_row()
                                            .items_center()
                                            .justify_center()
                                            .gap(px(5.5))
                                            .on_click(cx.listener(move |this, _, _, cx| {
                                                this.copy_mcp_config_json(
                                                    mcp_json_for_copy.clone(),
                                                    cx,
                                                );
                                            }))
                                            .child(
                                                div()
                                                    .flex()
                                                    .items_center()
                                                    .justify_center()
                                                    .text_size(px(12.5))
                                                    .child(if mcp_copied_feedback {
                                                        IconName::Check
                                                    } else {
                                                        IconName::Copy
                                                    }),
                                            )
                                            .child(if mcp_copied_feedback {
                                                t(lang, "已复制", "Copied")
                                            } else {
                                                t(lang, "复制", "Copy")
                                            })
                                    }),
                            )
                            .child(
                                div()
                                    .px(px(12.0))
                                    .py(px(10.0))
                                    .font_family(mono_font_family())
                                    .text_size(px(12.0))
                                    .line_height(px(18.0))
                                    .text_color(theme.text_primary)
                                    .flex()
                                    .flex_col()
                                    .gap(px(1.0))
                                    .children(mcp_json.lines().map(|line| {
                                        div().min_w_0().child(SharedString::from(line.to_string()))
                                    })),
                            ),
                    ),
            )
    }

    fn render_font_stack_row(lang: AppLanguage, theme: ThemePalette) -> impl IntoElement {
        let ui_font = ui_font_family();
        let mono_font = mono_font_family();

        div()
            .flex()
            .flex_row()
            .flex_wrap()
            .items_center()
            .justify_between()
            .gap(px(12.0))
            .py(px(8.0))
            .child(
                div()
                    .flex_shrink_0()
                    .text_size(px(12.5))
                    .text_color(theme.text_muted)
                    .child(t(lang, "渲染字体", "Font Stack")),
            )
            .child(
                div()
                    .flex()
                    .flex_row()
                    .flex_wrap()
                    .items_center()
                    .justify_end()
                    .gap(px(6.0))
                    .child(
                        div()
                            .px(px(8.0))
                            .py(px(2.5))
                            .rounded(px(SHAPE_SM))
                            .bg(theme.surface_low)
                            .border_1()
                            .border_color(theme.border_subtle)
                            .flex()
                            .flex_row()
                            .items_center()
                            .gap(px(5.0))
                            .child(
                                div()
                                    .text_size(px(10.5))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(theme.text_muted)
                                    .child(t(lang, "界面", "UI")),
                            )
                            .child(
                                div()
                                    .font_family(ui_font)
                                    .text_size(px(12.0))
                                    .font_weight(FontWeight::MEDIUM)
                                    .text_color(theme.text_secondary)
                                    .child(ui_font),
                            ),
                    )
                    .child(
                        div()
                            .px(px(8.0))
                            .py(px(2.5))
                            .rounded(px(SHAPE_SM))
                            .bg(theme.surface_low)
                            .border_1()
                            .border_color(theme.border_subtle)
                            .flex()
                            .flex_row()
                            .items_center()
                            .gap(px(5.0))
                            .child(
                                div()
                                    .text_size(px(10.5))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(theme.text_muted)
                                    .child(t(lang, "等宽", "Mono")),
                            )
                            .child(
                                div()
                                    .font_family(mono_font)
                                    .text_size(px(12.0))
                                    .font_weight(FontWeight::MEDIUM)
                                    .text_color(theme.text_secondary)
                                    .child(mono_font),
                            ),
                    ),
            )
    }

    fn render_meta_row(
        label: &'static str,
        value: String,
        show_divider: bool,
        theme: ThemePalette,
    ) -> impl IntoElement {
        let mut row = div()
            .flex()
            .flex_row()
            .items_center()
            .justify_between()
            .gap(px(12.0))
            .py(px(8.0));
        if show_divider {
            row = row.border_b_1().border_color(theme.border_subtle);
        }
        row.child(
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
                .overflow_hidden()
                .flex()
                .justify_end()
                .child(
                    div()
                        .min_w_0()
                        .font_family(mono_font_family())
                        .text_size(px(12.5))
                        .text_color(theme.text_secondary)
                        .truncate()
                        .child(SharedString::from(value)),
                ),
        )
    }
}

impl Render for SettingsView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let (
            dark_mode,
            lang,
            secondary_sidebar_collapsed,
            settings,
            build_info,
            install_kind,
            update_status,
        ) = {
            let state = self.telemetry.read(cx);
            (
                state.dark_mode,
                state.resolved_language,
                state.secondary_sidebar_collapsed,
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
        let show_sidebar = vw >= 860.0 && !secondary_sidebar_collapsed;
        let density = UiDensity::from_viewport(vw);
        let card_pad = match density {
            UiDensity::Compact => 14.0,
            UiDensity::Standard => 18.0,
            UiDensity::Spacious => 20.0,
        };

        if self.active_section != self.last_active_section {
            self.last_active_section = self.active_section;
            self.subpage_epoch = self.subpage_epoch.wrapping_add(1);
        }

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
                    div().child(self.render_system_section(&settings, card_pad, lang, theme, cx))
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
            .px(px(24.0))
            .pt(px(24.0))
            .pb(px(28.0));
        if show_sidebar {
            right_content = right_content.h_full();
        }
        let right_content = right_content.child(
            div()
                .w_full()
                .max_w(px(860.0))
                .flex()
                .flex_col()
                .gap(px(16.0))
                // Section Header
                .child(
                    div()
                        .pb(px(12.0))
                        .border_b_1()
                        .border_color(theme.border_subtle)
                        .flex()
                        .flex_row()
                        .items_center()
                        .gap(px(12.0))
                        .child({
                            let mut badge = div()
                                .relative()
                                .overflow_hidden()
                                .flex_shrink_0()
                                .w(px(38.0))
                                .h(px(38.0))
                                .rounded(px(SHAPE_MD))
                                .bg(theme.primary_container)
                                .border_1()
                                .border_color(theme.border_subtle)
                                .flex()
                                .items_center()
                                .justify_center()
                                .text_size(px(17.5))
                                .text_color(theme.on_primary_container)
                                .child(
                                    div()
                                        .absolute()
                                        .top_0()
                                        .left(px(5.0))
                                        .right(px(5.0))
                                        .h(px(1.0))
                                        .bg(theme.glass_specular_rim),
                                )
                                .child(active.icon());
                            if !theme.is_dark {
                                badge = badge.shadow_xs();
                            }
                            badge
                        })
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .flex()
                                .flex_col()
                                .gap(px(2.5))
                                .child(
                                    div()
                                        .text_size(px(19.0))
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
                        ),
                )
                // Active Section Cards
                .child(section_body),
        );

        let right_content =
            subpage_transition("settings-subpage", self.subpage_epoch, right_content);
        let sidebar = self.render_glass_sidebar(lang, &theme, cx);
        let compact_strip =
            (!show_sidebar).then(|| self.render_compact_section_strip(lang, theme, cx));

        let stage = content_stage_sheet(&theme)
            .children(compact_strip)
            .child(right_content);

        let sidebar_slot =
            animated_sidebar_slot("settings-sidebar", 204.0, show_sidebar, window, cx, sidebar);

        div()
            .size_full()
            .flex()
            .flex_row()
            .child(sidebar_slot)
            .child(stage)
    }
}
