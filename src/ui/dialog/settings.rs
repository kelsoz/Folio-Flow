//! Settings, about, and hidden-option dialogs.

use iced::widget::{Column, button, column, container, row, space, text};
use iced::{Center, Element, Fill};

use super::super::theme;
use super::*;
use crate::app::{App, Message as AppMessage};
use crate::i18n::Language;

pub(super) fn wheel_options(
    app: &App,
    selected: crate::preferences::WheelBehavior,
    change: fn(crate::preferences::WheelBehavior) -> AppMessage,
) -> Element<'_, AppMessage> {
    use crate::preferences::WheelBehavior;

    let p = app.palette;
    let lang = app.language;
    let choice_for = |label: &'static str, behavior: WheelBehavior| {
        let active = selected == behavior;
        choice(
            label,
            active,
            true,
            if active {
                AppMessage::Dialog(super::Message::Ignore)
            } else {
                change(behavior)
            },
            p,
        )
    };
    segment(
        vec![
            choice_for(lang.pick("滚动", "Scroll"), WheelBehavior::Scroll),
            choice_for(lang.pick("缩放", "Zoom"), WheelBehavior::Zoom),
        ],
        p,
    )
}

pub(super) fn left_button_options(app: &App) -> Element<'_, AppMessage> {
    use crate::preferences::LeftButtonHabit;

    let p = app.palette;
    let lang = app.language;
    let selected = app.left_button;
    let choice_for = |label: &'static str, habit: LeftButtonHabit| {
        let active = selected == habit;
        choice(
            label,
            active,
            true,
            if active {
                AppMessage::Dialog(super::Message::Ignore)
            } else {
                AppMessage::SetLeftButton(habit)
            },
            p,
        )
    };
    segment(
        vec![
            choice_for(lang.pick("选择", "Select"), LeftButtonHabit::Select),
            choice_for(lang.pick("平移", "Pan"), LeftButtonHabit::Pan),
        ],
        p,
    )
}

pub(super) fn view_settings<'a>(
    app: &'a App,
    mut content: Column<'a, AppMessage>,
) -> Column<'a, AppMessage> {
    use crate::preferences::ThemeMode;
    let p = app.palette;
    let lang = app.language;
    let theme_choice = |label: &'static str, mode: ThemeMode| {
        let active = app.theme_mode == mode;
        choice(
            label,
            active,
            true,
            if active {
                AppMessage::Dialog(super::Message::Ignore)
            } else {
                AppMessage::SetTheme(mode)
            },
            p,
        )
    };
    let theme_options = segment(
        vec![
            theme_choice(lang.pick("浅色", "Light"), ThemeMode::Light),
            theme_choice(lang.pick("深色", "Dark"), ThemeMode::Dark),
            theme_choice(lang.pick("系统", "System"), ThemeMode::System),
        ],
        p,
    );
    let language_options = segment(
        vec![
            choice(
                "中文",
                lang == Language::Zh,
                true,
                if lang == Language::Zh {
                    AppMessage::Dialog(super::Message::Ignore)
                } else {
                    AppMessage::SetLanguage(Language::Zh)
                },
                p,
            ),
            choice(
                "English",
                lang == Language::En,
                true,
                if lang == Language::En {
                    AppMessage::Dialog(super::Message::Ignore)
                } else {
                    AppMessage::SetLanguage(Language::En)
                },
                p,
            ),
        ],
        p,
    );
    content = content
        .push(note(lang.pick("偏好", "Preferences"), p))
        .push(
            row![
                text(lang.pick("外观", "Appearance")).size(theme::TEXT_UI),
                space().width(Fill),
                container(theme_options).width(216)
            ]
            .align_y(Center),
        )
        .push(rule(p))
        .push(
            row![
                text(lang.pick("语言", "Language")).size(theme::TEXT_UI),
                space().width(Fill),
                container(language_options).width(160)
            ]
            .align_y(Center),
        )
        .push(rule(p))
        .push(
            row![
                text(lang.pick("记住阅读进度", "Remember reading progress"))
                    .size(theme::TEXT_UI)
                    .width(Fill),
                super::super::tactile::spring_toggle(app.remember_reading, 21.0, p, |_| {
                    AppMessage::ToggleRemember
                },)
            ]
            .align_y(Center),
        )
        .push(rule(p))
        .push(
            row![
                text(lang.pick("默认在标签中打开", "Open documents in tabs"))
                    .size(theme::TEXT_UI)
                    .width(Fill),
                super::super::tactile::spring_toggle(app.open_in_tabs, 21.0, p, |_| {
                    AppMessage::ToggleOpenInTabs
                },)
            ]
            .align_y(Center),
        )
        .push(rule(p))
        .push(rule(p))
        .push(
            row![
                text(lang.pick("左键习惯", "Left button"))
                    .size(theme::TEXT_UI)
                    .width(Fill),
                container(left_button_options(app)).width(148)
            ]
            .spacing(12)
            .align_y(Center),
        );
    if cfg!(windows) && app.chrome_style == theme::ChromeStyle::Windows {
        content = content.push(rule(p)).push(
            row![
                text(lang.pick("默认 PDF 阅读器", "Default PDF reader"))
                    .size(theme::TEXT_UI)
                    .width(Fill),
                secondary_button(
                    p,
                    lang.pick("设为默认…", "Set default…"),
                    AppMessage::DefaultPdf
                )
            ]
            .align_y(Center),
        );
    }
    content
        .push(rule(p))
        .push(bleed_horizontal(
            ABOUT_ROW_BLEED,
            button(
                row![
                    text(lang.pick("关于 Folio Flow", "About Folio Flow")).size(theme::TEXT_UI),
                    space().width(Fill),
                    super::super::icon::Icon::ChevronRight.view(16.0, p.muted)
                ]
                .align_y(Center),
            )
            .width(Fill)
            .padding([8.0, ABOUT_ROW_BLEED])
            .on_press(AppMessage::ShowAbout)
            .style(move |_, status| theme::ghost_button(p, status, false)),
        ))
        .push(rule(p))
        .push(
            row![
                button(
                    text(lang.pick("清除阅读记录", "Clear reading history"))
                        .size(theme::TEXT_CHROME)
                        .color(p.danger)
                )
                .padding(0)
                .on_press(AppMessage::ClearReading)
                .style(move |_, status| {
                    let mut style = theme::ghost_button(p, status, false);
                    style.text_color = p.danger;
                    style
                }),
                space().width(Fill),
                primary_button(
                    p,
                    lang.pick("完成", "Done"),
                    AppMessage::Dialog(super::Message::Close)
                )
            ]
            .align_y(Center),
        )
}

pub(super) fn view_about<'a>(
    app: &'a App,
    content: Column<'a, AppMessage>,
) -> Column<'a, AppMessage> {
    let p = app.palette;
    let lang = app.language;
    content
        .push(
            secondary_button(
                p,
                lang.pick("‹ 返回设置", "‹ Back to Settings"),
                AppMessage::ShowSettings,
            )
            .padding(0),
        )
        .push(
            container(
                column![
                    super::super::icon::app_icon(68.0),
                    text("Folio Flow").size(theme::TEXT_WORDMARK),
                    text(lang.version(env!("CARGO_PKG_VERSION")))
                        .size(theme::TEXT_CHROME)
                        .color(p.faint)
                        .width(Fill)
                        .align_x(Center),
                    text(lang.pick(
                        "轻盈的 PDF 阅读与页面编辑工具。\n让阅读、整理与导出更顺手。",
                        "A lightweight PDF reader and page editor.\nBuilt for effortless reading, organizing, and exporting.",
                    ))
                    .size(theme::TEXT_UI)
                    .color(p.muted)
                    .align_x(Center),
                    row![
                        secondary_button(
                            p,
                            lang.pick("项目主页 ↗", "Project Home ↗"),
                            AppMessage::OpenProject(false),
                        ),
                        secondary_button(
                            p,
                            lang.pick("更新说明", "Release Notes"),
                            AppMessage::ShowChangelog,
                        )
                    ]
                    .spacing(8)
                ]
                .spacing(16)
                .align_x(Center),
            )
            .width(Fill)
            .center_x(Fill)
            .padding([12, 0]),
        )
        .push(rule(p))
        .push(
            row![
                button(text(lang.pick("隐藏选项", "Hidden options")).size(theme::TEXT_CHROME))
                    .padding([4, 6])
                    .on_press(AppMessage::ShowHiddenOptions)
                    .style(move |_, status| {
                        let mut style = theme::ghost_button(p, status, false);
                        style.text_color = if matches!(
                            status,
                            button::Status::Hovered | button::Status::Pressed
                        ) {
                            p.text
                        } else {
                            p.faint
                        };
                        style
                    }),
                space().width(Fill),
                secondary_button(
                    p,
                    lang.pick("检查更新", "Check for Updates"),
                    AppMessage::CheckUpdates,
                )
            ]
            .align_y(Center),
        )
}

pub(super) fn view_hidden_options<'a>(
    app: &'a App,
    mut content: Column<'a, AppMessage>,
) -> Column<'a, AppMessage> {
    use crate::preferences::{AccentStyle, FontRendering};
    let p = app.palette;
    let lang = app.language;

    let chrome_choice = |label: &'static str, style: theme::ChromeStyle| {
        let active = app.chrome_style == style;
        choice(
            label,
            active,
            true,
            if active {
                AppMessage::Dialog(super::Message::Ignore)
            } else {
                AppMessage::SetChromeStyle(style)
            },
            p,
        )
    };
    let chrome_options = segment(
        vec![
            chrome_choice("Windows", theme::ChromeStyle::Windows),
            chrome_choice("macOS", theme::ChromeStyle::MacOs),
        ],
        p,
    );

    let font_choice = |label: &'static str, mode: FontRendering| {
        let active = app.hidden.font_rendering == mode;
        choice(
            label,
            active,
            true,
            if active {
                AppMessage::Dialog(super::Message::Ignore)
            } else {
                AppMessage::SetFontRendering(mode)
            },
            p,
        )
    };
    let font_options = segment(
        vec![
            font_choice(lang.pick("饱满", "Rich"), FontRendering::Full),
            font_choice(lang.pick("锐利", "Sharp"), FontRendering::Sharp),
        ],
        p,
    );

    let accent_choice = |label: &'static str, accent: AccentStyle| {
        let active = app.hidden.accent == accent;
        choice(
            label,
            active,
            true,
            if active {
                AppMessage::Dialog(super::Message::Ignore)
            } else {
                AppMessage::SetAccentStyle(accent)
            },
            p,
        )
    };
    let accent_options = segment(
        vec![
            accent_choice(lang.pick("默认", "Default"), AccentStyle::Default),
            accent_choice(lang.pick("透蓝", "Blue"), AccentStyle::Blue),
        ],
        p,
    );

    content = content
        .push(
            secondary_button(
                p,
                lang.pick("‹ 返回关于", "‹ Back to About"),
                AppMessage::ShowAbout,
            )
            .padding(0),
        )
        .push(
            row![
                text(lang.pick("UI 风格", "UI style"))
                    .size(theme::TEXT_UI)
                    .width(Fill),
                container(chrome_options).width(168)
            ]
            .spacing(12)
            .align_y(Center),
        )
        .push(rule(p))
        .push(
            row![
                text(lang.pick("字体渲染偏好", "Font rendering"))
                    .size(theme::TEXT_UI)
                    .width(Fill),
                container(font_options).width(140)
            ]
            .spacing(12)
            .align_y(Center),
        )
        .push(rule(p))
        .push(
            row![
                text(lang.pick("单页滚轮行为", "Single-page wheel"))
                    .size(theme::TEXT_UI)
                    .width(Fill),
                container(wheel_options(
                    app,
                    app.single_page_wheel,
                    AppMessage::SetSinglePageWheel
                ))
                .width(140)
            ]
            .spacing(12)
            .align_y(Center),
        )
        .push(rule(p))
        .push(
            row![
                text(lang.pick("多页滚轮行为", "Multi-page wheel"))
                    .size(theme::TEXT_UI)
                    .width(Fill),
                container(wheel_options(
                    app,
                    app.hidden.wheel_behavior,
                    AppMessage::SetWheelBehavior
                ))
                .width(140)
            ]
            .spacing(12)
            .align_y(Center),
        )
        .push(rule(p))
        .push(
            row![
                text(lang.pick("高亮颜色", "Accent color"))
                    .size(theme::TEXT_UI)
                    .width(Fill),
                container(accent_options).width(140)
            ]
            .spacing(12)
            .align_y(Center),
        );
    let switch_row =
        |label: &'static str, hint: &'static str, enabled: bool, message: AppMessage| {
            row![
                column![
                    text(label).size(theme::TEXT_UI),
                    text(hint).size(theme::TEXT_CHROME).color(p.muted),
                ]
                .spacing(4)
                .width(Fill),
                super::super::tactile::spring_toggle(enabled, 21.0, p, move |_| message.clone())
            ]
            .spacing(12)
            .align_y(Center)
        };
    content = content
        .push(rule(p))
        .push(switch_row(
            lang.pick("超高缩放", "Extended zoom"),
            lang.pick(
                "最高缩放 12800%，这次够你用了吧。注意本机性能。",
                "Maximum zoom 12800%. That should be enough! Mind your device performance.",
            ),
            app.hidden.high_zoom,
            AppMessage::ToggleHighZoom,
        ))
        .push(rule(p))
        .push(switch_row(
            lang.pick("滚动惯性", "Scroll inertia"),
            lang.pick(
                "滚动结束后保留自然惯性。",
                "Keep smooth momentum when scrolling stops.",
            ),
            app.hidden.scroll_inertia,
            AppMessage::ToggleScrollInertia,
        ))
        .push(rule(p))
        .push(switch_row(
            lang.pick("页面深色模式", "Dark PDF pages"),
            lang.pick(
                "深色外观下显示暗底亮字，不影响导出和打印。",
                "Dark paper and light text in dark appearance; original export and print colors.",
            ),
            app.hidden.page_night_mode,
            AppMessage::TogglePageNightMode,
        ));
    if cfg!(windows) {
        content = content
            .push(rule(p))
            .push(switch_row(
                lang.pick("可变刷新率兼容", "VRR compatibility"),
                lang.pick(
                    "如果开了VRR导致黑屏，试试这个。",
                    "If VRR causes a black screen, try this.",
                ),
                app.hidden.vrr_compat,
                AppMessage::ToggleVrrCompat,
            ))
            .push(rule(p))
            .push(switch_row(
                lang.pick("便携模式", "Portable mode"),
                lang.pick(
                    "所有的数据存在Folio Flow文件夹，退出程序后生效，更新版本注意保留。",
                    "All data stays in the Folio Flow folder. Takes effect after quitting. Keep the folder when updating.",
                ),
                app.portable_mode_requested,
                AppMessage::TogglePortableMode,
            ));
    }
    content.push(rule(p)).push(
        row![
            space().width(Fill),
            primary_button(
                p,
                lang.pick("完成", "Done"),
                AppMessage::Dialog(super::Message::Close)
            )
        ]
        .align_y(Center),
    )
}
