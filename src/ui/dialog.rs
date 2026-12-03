//! Shared export/compression panel and its options.
use iced::widget::{
    button, column, container, mouse_area, opaque, row, scrollable, space, stack, text,
};
use iced::{Center, Color, Element, Fill, Length, Padding};

use super::theme;
use crate::app::{App, Message};
use crate::engine::raster::{Format, Settings};
use crate::i18n::Language;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Export,
    Compress,
    Leave,
    Settings,
    About,
    HiddenOptions,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ExportFormat {
    Markdown,
    Pdf,
    Jpg,
    Png,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ExportScope {
    All,
    Selected,
}

#[derive(Debug, Clone, Copy)]
pub enum Operation {
    Markdown,
    Pdf,
    Compact,
    Raster(Settings),
}

pub struct State {
    pub kind: Kind,
    pub format: ExportFormat,
    pub scope: ExportScope,
    pub selected_pages: Vec<u32>,
    pub scale: f32,
    pub image_pdf: bool,
    pub dpi: f32,
    pub quality: u8,
    pub estimate: Option<Result<u64, String>>,
    pub choosing: bool,
    pub original_bytes: Option<u64>,
}

impl State {
    pub fn new(kind: Kind) -> Self {
        Self {
            kind,
            format: ExportFormat::Markdown,
            scope: ExportScope::All,
            selected_pages: Vec::new(),
            scale: 1.0,
            image_pdf: false,
            dpi: 144.0,
            quality: 75,
            estimate: None,
            choosing: false,
            original_bytes: None,
        }
    }
    pub fn export_pages(&self) -> Option<Vec<u32>> {
        (self.kind == Kind::Export && self.scope == ExportScope::Selected)
            .then(|| self.selected_pages.clone())
    }
    pub fn operation(&self) -> Operation {
        match self.kind {
            Kind::Leave | Kind::Settings | Kind::About | Kind::HiddenOptions => Operation::Compact,
            Kind::Compress if !self.image_pdf => Operation::Compact,
            Kind::Compress => Operation::Raster(Settings {
                format: Format::Pdf,
                dpi: self.dpi,
                quality: self.quality,
            }),
            Kind::Export if self.format == ExportFormat::Markdown => Operation::Markdown,
            Kind::Export if self.format == ExportFormat::Pdf => Operation::Pdf,
            Kind::Export => Operation::Raster(Settings {
                format: if self.format == ExportFormat::Png {
                    Format::Png
                } else {
                    Format::Jpg
                },
                dpi: 72.0 * self.scale,
                quality: self.quality,
            }),
        }
    }
}

fn rule(palette: theme::Palette) -> Element<'static, Message> {
    container(space().height(1))
        .width(Fill)
        .style(move |_| theme::rule(palette))
        .into()
}

fn note(value: impl Into<String>, palette: theme::Palette) -> Element<'static, Message> {
    text(value.into())
        .size(12)
        .line_height(1.6)
        .color(palette.muted)
        .width(Fill)
        .into()
}

// Keep labels close to their controls; the parent column separates groups.
fn field<'a>(
    label: Element<'a, Message>,
    control: impl Into<Element<'a, Message>>,
) -> Element<'a, Message> {
    column![label, control.into()].spacing(9).width(Fill).into()
}

fn choice<'a>(
    name: &'a str,
    active: bool,
    enabled: bool,
    message: Message,
    palette: theme::Palette,
) -> (bool, Element<'a, Message>) {
    let btn = button(
        text(name)
            .size(12)
            .line_height(1.6)
            .width(Fill)
            .align_x(Center),
    )
    .padding([6, 12])
    .width(Fill)
    .on_press_maybe(enabled.then_some(message))
    .style(move |_, status| {
        let mut style = theme::ghost_button(palette, status, false);
        if active {
            style.background = None;
            style.text_color = palette.text;
        }
        style
    });
    (active, super::tactile::press_bounce(btn))
}

fn segment<'a>(
    items: Vec<(bool, Element<'a, Message>)>,
    palette: theme::Palette,
) -> Element<'a, Message> {
    let active_index = items.iter().position(|(active, _)| *active);
    let elements = items.into_iter().map(|(_, el)| el).collect();
    super::tactile::sliding_segment_fill(
        active_index,
        super::tactile::PillStyle {
            track_background: Some(palette.raised.into()),
            track_border: iced::Border {
                color: palette.border,
                width: 1.0,
                radius: palette.radii().segment.into(),
            },
            pill_background: palette.surface.into(),
            pill_border: iced::border::rounded(palette.radii().control),
            pill_shadow: theme::pill_shadow(palette),
            padding: iced::Padding::from(3.0),
            spacing: 3.0,
        },
        elements,
    )
}

fn title<'a>(value: &'a str, palette: theme::Palette) -> Element<'a, Message> {
    row![
        text(value)
            .font(super::strong())
            .size(19)
            .color(palette.text),
        space().width(Fill),
        super::tactile::press_bounce(
            button(super::icon::Icon::Close.view(16.0, palette.muted))
                .padding(6)
                .on_press(Message::DialogClose)
                .style(move |_, status| theme::ghost_button(palette, status, false)),
        )
    ]
    .align_y(Center)
    .into()
}

fn dimensions(app: &App, state: &State, settings: Settings) -> String {
    let lang = app.language;
    let reference = if state.kind == Kind::Export && state.scope == ExportScope::Selected {
        state
            .selected_pages
            .first()
            .copied()
            .unwrap_or_else(|| app.current_page())
    } else {
        app.current_page()
    };
    app.viewer
        .document()
        .and_then(|doc| doc.pages.get(reference as usize))
        .map(|page| match settings.dimensions(*page) {
            Ok((w, h)) => lang.dimensions(w, h),
            Err(_) => lang.pick("尺寸过大", "Too large").into(),
        })
        .unwrap_or_default()
}

fn dimension_label<'a>(
    label: &'a str,
    value: String,
    palette: theme::Palette,
) -> Element<'a, Message> {
    row![
        text(label).size(12).line_height(1.6).color(palette.muted),
        space().width(Fill),
        text(value).size(12).line_height(1.6).color(palette.muted)
    ]
    .align_y(Center)
    .into()
}

pub fn view(app: &App, size: iced::Size) -> Element<'_, Message> {
    let state = app.dialog.as_ref().expect("visible dialog");
    let p = app.palette;
    let lang = app.language;
    let enabled = !state.choosing;
    let secondary = |label: &'static str, message| {
        button(text(label).size(12))
            .padding([8, 16])
            .on_press(message)
            .style(move |_, status| theme::ghost_button(p, status, false))
    };
    let primary = |label: &'static str, message| {
        super::tactile::press_bounce(
            button(text(label).size(12).font(super::strong()))
                .padding([8, 16])
                .on_press(message)
                .style(move |_, status| theme::primary_button(p, status)),
        )
    };
    let header = match state.kind {
        Kind::Export => lang.pick("导出", "Export"),
        Kind::Compress => lang.pick("压缩 PDF", "Compress PDF"),
        Kind::Leave => lang.pick("保存更改？", "Save changes?"),
        Kind::Settings => lang.pick("设置", "Settings"),
        Kind::About => lang.pick("关于", "About"),
        Kind::HiddenOptions => lang.pick("隐藏选项", "Hidden Options"),
    };
    let mut content = column![title(header, p)].spacing(20).width(Fill);
    match state.kind {
        Kind::Settings => {
            use crate::preferences::ThemeMode;
            let theme_choice = |label: &'static str, mode: ThemeMode| {
                let active = app.theme_mode == mode;
                choice(
                    label,
                    active,
                    true,
                    if active {
                        Message::DialogIgnore
                    } else {
                        Message::SetTheme(mode)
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
                            Message::DialogIgnore
                        } else {
                            Message::SetLanguage(Language::Zh)
                        },
                        p,
                    ),
                    choice(
                        "English",
                        lang == Language::En,
                        true,
                        if lang == Language::En {
                            Message::DialogIgnore
                        } else {
                            Message::SetLanguage(Language::En)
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
                        text(lang.pick("外观", "Appearance")).size(13),
                        space().width(Fill),
                        container(theme_options).width(216)
                    ]
                    .align_y(Center),
                )
                .push(rule(p))
                .push(
                    row![
                        text(lang.pick("语言", "Language")).size(13),
                        space().width(Fill),
                        container(language_options).width(160)
                    ]
                    .align_y(Center),
                )
                .push(rule(p))
                .push(
                    row![
                        column![
                            text(lang.pick("记住阅读位置", "Remember reading position")).size(13),
                            note(
                                lang.pick(
                                    "再次打开 PDF 时继续阅读",
                                    "Resume where you left off when reopening a PDF",
                                ),
                                p,
                            )
                        ]
                        .spacing(4)
                        .width(Fill),
                        super::tactile::spring_toggle(
                            app.remember_reading,
                            21.0,
                            p,
                            |_| Message::ToggleRemember,
                        )
                    ]
                    .align_y(Center),
                )
                .push(rule(p))
                .push(
                    row![
                        column![
                            text(lang.pick("默认在标签中打开", "Open documents in tabs")).size(13),
                            note(
                                lang.pick(
                                    "双击新文档时合并到当前窗口标签页，关闭则在独立窗口打开",
                                    "Open double-clicked documents in a tab; turn off for separate windows",
                                ),
                                p,
                            )
                        ]
                        .spacing(4)
                        .width(Fill),
                        super::tactile::spring_toggle(
                            app.open_in_tabs,
                            21.0,
                            p,
                            |_| Message::ToggleOpenInTabs,
                        )
                    ]
                    .align_y(Center),
                );
            if cfg!(windows) && app.chrome_style == theme::ChromeStyle::Windows {
                content = content.push(rule(p)).push(
                    row![
                        column![
                            text(lang.pick("默认 PDF 阅读器", "Default PDF reader")).size(13),
                            note(
                                lang.pick("在 Windows 设置中确认", "Confirm in Windows Settings"),
                                p,
                            )
                        ]
                        .spacing(4)
                        .width(Fill),
                        secondary(lang.pick("设为默认…", "Set default…"), Message::DefaultPdf)
                    ]
                    .align_y(Center),
                );
            }
            content = content
                .push(rule(p))
                .push(bleed_horizontal(
                    ABOUT_ROW_BLEED,
                    button(
                        row![
                            text(lang.pick("关于 Folio Flow", "About Folio Flow")).size(13),
                            space().width(Fill),
                            super::icon::Icon::ChevronRight.view(16.0, p.muted)
                        ]
                        .align_y(Center),
                    )
                    .width(Fill)
                    .padding([8.0, ABOUT_ROW_BLEED])
                    .on_press(Message::ShowAbout)
                    .style(move |_, status| theme::ghost_button(p, status, false)),
                ))
                .push(rule(p))
                .push(
                    row![
                        button(
                            text(lang.pick("清除阅读记录", "Clear reading history"))
                                .size(12)
                                .color(p.danger)
                        )
                        .padding(0)
                        .on_press(Message::ClearReading)
                        .style(move |_, status| {
                            let mut style = theme::ghost_button(p, status, false);
                            style.text_color = p.danger;
                            style
                        }),
                        space().width(Fill),
                        primary(lang.pick("完成", "Done"), Message::DialogClose)
                    ]
                    .align_y(Center),
                );
        }
        Kind::About => {
            content = content
                .push(
                    secondary(
                        lang.pick("‹ 返回设置", "‹ Back to Settings"),
                        Message::ShowSettings,
                    )
                    .padding(0),
                )
                .push(
                    container(
                        column![
                            super::icon::app_icon(68.0),
                            text("Folio Flow").size(23),
                            text(lang.version(env!("FOLIO_DISPLAY_VERSION")))
                                .size(12)
                                .color(p.faint)
                                .width(Fill)
                                .align_x(Center),
                            text(lang.pick(
                                "轻盈的 PDF 阅读与页面编辑工具。\n让阅读、整理与导出更顺手。",
                                "A lightweight PDF reader and page editor.\nBuilt for effortless reading, organizing, and exporting.",
                            ))
                            .size(13)
                            .color(p.muted)
                            .align_x(Center),
                            row![
                                secondary(
                                    lang.pick("项目主页 ↗", "Project Home ↗"),
                                    Message::OpenProject(false),
                                ),
                                secondary(
                                    lang.pick("更新说明 ↗", "Release Notes ↗"),
                                    Message::OpenProject(true),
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
                        button(text(lang.pick("隐藏选项", "Hidden options")).size(12))
                            .padding([4, 6])
                            .on_press(Message::ShowHiddenOptions)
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
                        secondary(
                            lang.pick("检查更新", "Check for Updates"),
                            Message::CheckUpdates,
                        )
                    ]
                    .align_y(Center),
                );
        }
        Kind::HiddenOptions => {
            use crate::preferences::{AccentStyle, FontRendering, WheelBehavior};

            let chrome_choice = |label: &'static str, style: theme::ChromeStyle| {
                let active = app.chrome_style == style;
                choice(
                    label,
                    active,
                    true,
                    if active {
                        Message::DialogIgnore
                    } else {
                        Message::SetChromeStyle(style)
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
                        Message::DialogIgnore
                    } else {
                        Message::SetFontRendering(mode)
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

            let wheel_choice = |label: &'static str, behavior: WheelBehavior| {
                let active = app.hidden.wheel_behavior == behavior;
                choice(
                    label,
                    active,
                    true,
                    if active {
                        Message::DialogIgnore
                    } else {
                        Message::SetWheelBehavior(behavior)
                    },
                    p,
                )
            };
            let wheel_options = segment(
                vec![
                    wheel_choice(lang.pick("滚动", "Scroll"), WheelBehavior::Scroll),
                    wheel_choice(lang.pick("缩放", "Zoom"), WheelBehavior::Zoom),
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
                        Message::DialogIgnore
                    } else {
                        Message::SetAccentStyle(accent)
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
                    secondary(
                        lang.pick("‹ 返回关于", "‹ Back to About"),
                        Message::ShowAbout,
                    )
                    .padding(0),
                )
                .push(
                    row![
                        column![
                            text(lang.pick("UI 风格", "UI style")).size(13),
                            note(
                                lang.pick(
                                    "切换 Windows 与 macOS 工具栏与圆角风格",
                                    "Switch between Windows and macOS chrome & radii",
                                ),
                                p,
                            )
                        ]
                        .spacing(4)
                        .width(Fill),
                        container(chrome_options).width(168)
                    ]
                    .spacing(12)
                    .align_y(Center),
                )
                .push(rule(p))
                .push(
                    row![
                        column![
                            text(lang.pick("字体渲染偏好", "Font rendering")).size(13),
                            note(
                                lang.pick(
                                    "默认饱满柔和；锐利启用 LCD 次像素渲染",
                                    "Rich grayscale by default; Sharp uses LCD subpixel text",
                                ),
                                p,
                            )
                        ]
                        .spacing(4)
                        .width(Fill),
                        container(font_options).width(140)
                    ]
                    .spacing(12)
                    .align_y(Center),
                )
                .push(rule(p))
                .push(
                    row![
                        column![
                            text(lang.pick("默认滚轮行为", "Default wheel")).size(13),
                            note(
                                lang.pick(
                                    "设为缩放时，按住 Ctrl + 滚轮改为滚动",
                                    "When set to Zoom, Ctrl + wheel scrolls instead",
                                ),
                                p,
                            )
                        ]
                        .spacing(4)
                        .width(Fill),
                        container(wheel_options).width(140)
                    ]
                    .spacing(12)
                    .align_y(Center),
                )
                .push(rule(p))
                .push(
                    row![
                        column![
                            text(lang.pick("高亮颜色", "Accent color")).size(13),
                            note(
                                lang.pick(
                                    "同步按钮、滑块与缩略图选中高亮色",
                                    "Applies to active buttons, sliders, and thumbnail selection",
                                ),
                                p,
                            )
                        ]
                        .spacing(4)
                        .width(Fill),
                        container(accent_options).width(140)
                    ]
                    .spacing(12)
                    .align_y(Center),
                )
                .push(rule(p))
                .push(
                    row![
                        space().width(Fill),
                        primary(lang.pick("完成", "Done"), Message::DialogClose)
                    ]
                    .align_y(Center),
                );
        }
        Kind::Leave => {
            content = content
                .push(note(
                    lang.pick(
                        "文档有未保存的页面编辑。",
                        "This document has unsaved page edits.",
                    ),
                    p,
                ))
                .push(rule(p))
                .push(
                    row![
                        secondary(lang.pick("取消", "Cancel"), Message::DialogClose),
                        space().width(Fill),
                        secondary(
                            lang.pick("不保存", "Don't Save"),
                            Message::LeaveChoice(crate::app::LeaveChoice::Discard)
                        ),
                        primary(
                            lang.pick("保存并继续", "Save & Continue"),
                            Message::LeaveChoice(crate::app::LeaveChoice::Save)
                        )
                    ]
                    .spacing(8),
                );
        }
        Kind::Export | Kind::Compress => {
            if state.kind == Kind::Export {
                content = content.push(field(
                    note(lang.pick("文件格式", "Format"), p),
                    row![
                        format_card(
                            "Markdown",
                            lang.pick("提取文字", "Extract text"),
                            state.format == ExportFormat::Markdown,
                            enabled,
                            Message::DialogFormat(ExportFormat::Markdown),
                            p
                        ),
                        format_card(
                            "PDF",
                            lang.pick("原生文档", "Native PDF"),
                            state.format == ExportFormat::Pdf,
                            enabled,
                            Message::DialogFormat(ExportFormat::Pdf),
                            p
                        ),
                        format_card(
                            "JPG",
                            lang.pick("体积更小", "Smaller size"),
                            state.format == ExportFormat::Jpg,
                            enabled,
                            Message::DialogFormat(ExportFormat::Jpg),
                            p
                        ),
                        format_card(
                            "PNG",
                            lang.pick("清晰无损", "Lossless quality"),
                            state.format == ExportFormat::Png,
                            enabled,
                            Message::DialogFormat(ExportFormat::Png),
                            p
                        ),
                    ]
                    .spacing(8),
                ));
                let scope_hint = match state.scope {
                    ExportScope::All => lang.pick("导出全部页", "Export all pages").into(),
                    ExportScope::Selected => lang.export_selected_summary(&state.selected_pages),
                };
                content = content.push(field(
                    dimension_label(lang.pick("导出范围", "Page range"), scope_hint, p),
                    segment(
                        vec![
                            choice(
                                lang.pick("全部页面", "All pages"),
                                state.scope == ExportScope::All,
                                enabled,
                                Message::DialogScope(ExportScope::All),
                                p,
                            ),
                            choice(
                                lang.pick("选定页面", "Selected pages"),
                                state.scope == ExportScope::Selected,
                                enabled && !state.selected_pages.is_empty(),
                                Message::DialogScope(ExportScope::Selected),
                                p,
                            ),
                        ],
                        p,
                    ),
                ));
                if state.format == ExportFormat::Markdown {
                    content = content.push(note(
                        lang.pick(
                            "保留文字与基本排版，保存为 .md 文件。",
                            "Preserve text and basic layout as a .md file.",
                        ),
                        p,
                    ));
                } else if state.format == ExportFormat::Pdf {
                    content = content.push(note(
                        if state.scope == ExportScope::Selected {
                            lang.pick(
                                "将所选页面提取并保存为新的 .pdf 文件。",
                                "Extract selected pages into a new .pdf file.",
                            )
                        } else {
                            lang.pick(
                                "保留原样与当前编辑，另存为新的 .pdf 文件。",
                                "Save all pages with current edits as a new .pdf file.",
                            )
                        },
                        p,
                    ));
                } else if let Operation::Raster(settings) = state.operation() {
                    content = content.push(field(
                        dimension_label(
                            lang.pick("图片尺寸", "Image size"),
                            dimensions(app, state, settings),
                            p,
                        ),
                        segment(
                            vec![
                                choice(
                                    "1×",
                                    state.scale == 1.0,
                                    enabled,
                                    Message::DialogScale(1.0),
                                    p,
                                ),
                                choice(
                                    "1.5×",
                                    state.scale == 1.5,
                                    enabled,
                                    Message::DialogScale(1.5),
                                    p,
                                ),
                                choice(
                                    "2×",
                                    state.scale == 2.0,
                                    enabled,
                                    Message::DialogScale(2.0),
                                    p,
                                ),
                                choice(
                                    "3×",
                                    state.scale == 3.0,
                                    enabled,
                                    Message::DialogScale(3.0),
                                    p,
                                ),
                            ],
                            p,
                        ),
                    ));
                }
            } else {
                content = content.push(field(
                    note(lang.pick("压缩方式", "Method"), p),
                    segment(
                        vec![
                            choice(
                                lang.pick("无损整理", "Lossless"),
                                !state.image_pdf,
                                enabled,
                                Message::DialogImagePdf(false),
                                p,
                            ),
                            choice(
                                lang.pick("纯图压缩", "Image-only"),
                                state.image_pdf,
                                enabled,
                                Message::DialogImagePdf(true),
                                p,
                            ),
                        ],
                        p,
                    ),
                ));
                if state.image_pdf {
                    if let Operation::Raster(settings) = state.operation() {
                        content = content.push(field(
                            dimension_label(
                                lang.pick("清晰度", "Resolution"),
                                dimensions(app, state, settings),
                                p,
                            ),
                            segment(
                                vec![
                                    choice(
                                        lang.pick("轻巧", "Compact"),
                                        state.dpi == 72.0,
                                        enabled,
                                        Message::DialogDpi(72.0),
                                        p,
                                    ),
                                    choice(
                                        lang.pick("标准", "Standard"),
                                        state.dpi == 144.0,
                                        enabled,
                                        Message::DialogDpi(144.0),
                                        p,
                                    ),
                                    choice(
                                        lang.pick("高清", "High"),
                                        state.dpi == 216.0,
                                        enabled,
                                        Message::DialogDpi(216.0),
                                        p,
                                    ),
                                ],
                                p,
                            ),
                        ));
                    }
                } else {
                    content = content.push(note(
                        lang.pick(
                            "保留内容与画质，优化文件结构。体积可能不变或增大。",
                            "Keep content and visual quality while optimizing structure. File size may stay the same or increase.",
                        ),
                        p,
                    ));
                }
            }
            if let Operation::Raster(settings) = state.operation() {
                if settings.format != Format::Png {
                    content = content.push(field(
                        note(lang.pick("图片质量", "Image quality"), p),
                        segment(
                            vec![
                                choice(
                                    lang.pick("体积优先", "Smaller"),
                                    state.quality == 60,
                                    enabled,
                                    Message::DialogQuality(60),
                                    p,
                                ),
                                choice(
                                    lang.pick("均衡", "Balanced"),
                                    state.quality == 75,
                                    enabled,
                                    Message::DialogQuality(75),
                                    p,
                                ),
                                choice(
                                    lang.pick("画质优先", "Higher"),
                                    state.quality == 90,
                                    enabled,
                                    Message::DialogQuality(90),
                                    p,
                                ),
                            ],
                            p,
                        ),
                    ));
                }
                if settings.format == Format::Pdf {
                    content = content.push(
                        container(note(
                            lang.pick(
                                "仅保留页面外观，文字将无法搜索或复制，链接、书签与表单数据也会移除。",
                                "Preserves page appearance only. Text cannot be searched or copied, and links, bookmarks, and form data will be removed.",
                            ),
                            p,
                        ))
                        .padding(12)
                        .style(move |_| container::Style {
                            background: Some(p.raised.into()),
                            border: iced::Border {
                                radius: p.radii().card.into(),
                                ..Default::default()
                            },
                            ..Default::default()
                        }),
                    );
                } else {
                    content = content.push(note(
                        lang.pick(
                            "每页一张图片，保存到新文件夹。",
                            "One image per page, saved to a new folder.",
                        ),
                        p,
                    ));
                }
                let mixed_sizes = app.viewer.document().is_some_and(|doc| {
                    if state.kind == Kind::Export && state.scope == ExportScope::Selected {
                        let mut sizes = state
                            .selected_pages
                            .iter()
                            .filter_map(|&page| doc.pages.get(page as usize));
                        let Some(first) = sizes.next() else {
                            return false;
                        };
                        sizes.any(|size| size != first)
                    } else {
                        doc.pages.windows(2).any(|pages| pages[0] != pages[1])
                    }
                });
                if mixed_sizes {
                    content = content.push(note(
                        lang.pick(
                            "尺寸以当前页为参考，各页按自身尺寸输出。",
                            "Dimensions reflect the current page; each page is exported at its own size.",
                        ),
                        p,
                    ));
                }
            }
            if state.kind == Kind::Compress {
                let estimate = if state.image_pdf {
                    match &state.estimate {
                        None => lang.pick("估算中…", "Estimating…").into(),
                        Some(Ok(bytes)) => format!("≈ {}", crate::app::format_bytes(*bytes)),
                        Some(Err(_)) => lang.pick("暂无法估算", "Unavailable").into(),
                    }
                } else {
                    lang.pick("待估算", "Not estimated").into()
                };
                let original = state
                    .original_bytes
                    .map(crate::app::format_bytes)
                    .unwrap_or_else(|| "—".into());
                content = content.push(
                    container(
                        row![
                            column![
                                note(lang.pick("原文件", "Original"), p),
                                text(original).size(14)
                            ]
                            .spacing(4),
                            space().width(Fill),
                            column![
                                note(lang.pick("预计大小", "Estimated"), p),
                                text(estimate).size(18)
                            ]
                            .spacing(4)
                        ]
                        .align_y(Center),
                    )
                    .padding(16)
                    .style(move |_| container::Style {
                        background: Some(p.raised.into()),
                        border: iced::Border {
                            radius: p.radii().card.into(),
                            ..Default::default()
                        },
                        ..Default::default()
                    }),
                );
                if state.image_pdf {
                    content = content.push(note(
                        lang.pick(
                            "抽样估算，实际大小可能有差异。",
                            "Sample-based estimate; actual size may vary.",
                        ),
                        p,
                    ));
                }
            }
            let can_export = enabled
                && app.viewer.document().is_some_and(|doc| {
                    let target_valid =
                        if state.kind == Kind::Export && state.scope == ExportScope::Selected {
                            !state.selected_pages.is_empty()
                                && state
                                    .selected_pages
                                    .iter()
                                    .all(|&page| (page as usize) < doc.pages.len())
                        } else {
                            !doc.pages.is_empty()
                        };
                    target_valid
                        && match state.operation() {
                            Operation::Raster(settings) => {
                                if state.kind == Kind::Export
                                    && state.scope == ExportScope::Selected
                                {
                                    state.selected_pages.iter().all(|&page| {
                                        settings.dimensions(doc.pages[page as usize]).is_ok()
                                    })
                                } else {
                                    doc.pages.iter().all(|p| settings.dimensions(*p).is_ok())
                                }
                            }
                            _ => true,
                        }
                });
            let meta = if state.kind == Kind::Compress {
                lang.pick("原文件不变", "Original unchanged").into()
            } else if state.scope == ExportScope::Selected {
                lang.export_selected_meta(state.selected_pages.len())
            } else {
                lang.all_pages(app.viewer.page_count())
            };
            content = content.push(rule(p)).push(
                row![
                    note(meta, p),
                    secondary(lang.pick("取消", "Cancel"), Message::DialogClose),
                    button(
                        text(if state.choosing {
                            lang.pick("选择保存位置…", "Choose location…")
                        } else if state.kind == Kind::Compress {
                            lang.pick("另存为副本…", "Save as copy…")
                        } else {
                            lang.pick("选择保存位置…", "Choose location…")
                        })
                        .size(12)
                        .font(super::strong())
                    )
                    .padding([8, 16])
                    .on_press_maybe(can_export.then_some(Message::DialogConfirm))
                    .style(move |_, status| theme::primary_button(p, status))
                ]
                .spacing(8)
                .align_y(Center),
            );
        }
    }
    shell(app, size, content.into())
}

fn format_card<'a>(
    name: &'a str,
    hint: &'a str,
    active: bool,
    enabled: bool,
    message: Message,
    p: theme::Palette,
) -> Element<'a, Message> {
    button(
        column![
            text(if active {
                "✓"
            } else if name == "Markdown" {
                "≡"
            } else if name == "PDF" {
                "▤"
            } else {
                "▧"
            })
            .size(14)
            .height(18)
            .color(if active { p.text } else { p.faint }),
            space().height(12),
            column![
                text(name).size(13).line_height(1.6).font(super::strong()),
                text(hint).size(11).line_height(1.6).color(p.muted)
            ]
            .spacing(3),
        ]
        .spacing(0),
    )
    .padding([14, 8])
    .width(Fill)
    .on_press_maybe(enabled.then_some(message))
    .style(move |_, status| {
        let mut style = theme::ghost_button(p, status, false);
        if active {
            style.background = Some(p.raised.into());
        }
        style.border = iced::Border {
            color: if active { p.accent } else { p.border },
            width: 1.0,
            radius: p.radii().card.into(),
        };
        style
    })
    .into()
}

const DIALOG_PADDING: f32 = 26.0;
const ABOUT_ROW_BLEED: f32 = 12.0;
const SCROLLBAR_WIDTH: f32 = 8.0;
const SCROLLBAR_MARGIN: f32 = 8.0;

/// Lets a full-width row button bleed horizontally beyond the dialog's inner
/// padding by `bleed` px on both sides so its hover highlight pill gives generous
/// breathing room while inner text & trailing icon stay flush with sibling rows.
fn bleed_horizontal<'a>(
    bleed: f32,
    content: impl Into<Element<'a, Message>>,
) -> Element<'a, Message> {
    Element::new(HorizontalBleed {
        bleed,
        content: content.into(),
    })
}

struct HorizontalBleed<'a> {
    bleed: f32,
    content: Element<'a, Message>,
}

impl iced::advanced::Widget<Message, iced::Theme, iced::Renderer> for HorizontalBleed<'_> {
    fn children(&self) -> Vec<iced::advanced::widget::Tree> {
        vec![iced::advanced::widget::Tree::new(&self.content)]
    }

    fn diff(&self, tree: &mut iced::advanced::widget::Tree) {
        tree.diff_children(std::slice::from_ref(&self.content));
    }

    fn size(&self) -> iced::Size<Length> {
        self.content.as_widget().size()
    }

    fn layout(
        &mut self,
        tree: &mut iced::advanced::widget::Tree,
        renderer: &iced::Renderer,
        limits: &iced::advanced::layout::Limits,
    ) -> iced::advanced::layout::Node {
        let base_max = limits.max();
        let widened = iced::advanced::layout::Limits::new(
            iced::Size::new(limits.min().width + self.bleed * 2.0, limits.min().height),
            iced::Size::new(base_max.width + self.bleed * 2.0, base_max.height),
        );
        let child = self
            .content
            .as_widget_mut()
            .layout(&mut tree.children[0], renderer, &widened)
            .move_to(iced::Point::new(-self.bleed, 0.0));
        let outer_width = (child.size().width - self.bleed * 2.0).max(0.0);
        iced::advanced::layout::Node::with_children(
            iced::Size::new(outer_width, child.size().height),
            vec![child],
        )
    }

    fn operate(
        &mut self,
        tree: &mut iced::advanced::widget::Tree,
        layout: iced::advanced::Layout<'_>,
        renderer: &iced::Renderer,
        operation: &mut dyn iced::advanced::widget::Operation,
    ) {
        self.content.as_widget_mut().operate(
            &mut tree.children[0],
            layout.children().next().unwrap(),
            renderer,
            operation,
        );
    }

    fn update(
        &mut self,
        tree: &mut iced::advanced::widget::Tree,
        event: &iced::Event,
        layout: iced::advanced::Layout<'_>,
        cursor: iced::advanced::mouse::Cursor,
        renderer: &iced::Renderer,
        clipboard: &mut dyn iced::advanced::Clipboard,
        shell: &mut iced::advanced::Shell<'_, Message>,
        viewport: &iced::Rectangle,
    ) {
        self.content.as_widget_mut().update(
            &mut tree.children[0],
            event,
            layout.children().next().unwrap(),
            cursor,
            renderer,
            clipboard,
            shell,
            viewport,
        );
    }

    fn mouse_interaction(
        &self,
        tree: &iced::advanced::widget::Tree,
        layout: iced::advanced::Layout<'_>,
        cursor: iced::advanced::mouse::Cursor,
        viewport: &iced::Rectangle,
        renderer: &iced::Renderer,
    ) -> iced::advanced::mouse::Interaction {
        self.content.as_widget().mouse_interaction(
            &tree.children[0],
            layout.children().next().unwrap(),
            cursor,
            viewport,
            renderer,
        )
    }

    fn draw(
        &self,
        tree: &iced::advanced::widget::Tree,
        renderer: &mut iced::Renderer,
        theme: &iced::Theme,
        style: &iced::advanced::renderer::Style,
        layout: iced::advanced::Layout<'_>,
        cursor: iced::advanced::mouse::Cursor,
        viewport: &iced::Rectangle,
    ) {
        self.content.as_widget().draw(
            &tree.children[0],
            renderer,
            theme,
            style,
            layout.children().next().unwrap(),
            cursor,
            viewport,
        );
    }

    fn overlay<'b>(
        &'b mut self,
        tree: &'b mut iced::advanced::widget::Tree,
        layout: iced::advanced::Layout<'b>,
        renderer: &iced::Renderer,
        viewport: &iced::Rectangle,
        translation: iced::Vector,
    ) -> Option<iced::advanced::overlay::Element<'b, Message, iced::Theme, iced::Renderer>> {
        self.content.as_widget_mut().overlay(
            &mut tree.children[0],
            layout.children().next().unwrap(),
            renderer,
            viewport,
            translation,
        )
    }
}

fn shell<'a>(
    app: &'a App,
    size: iced::Size,
    content: Element<'a, Message>,
) -> Element<'a, Message> {
    let palette = app.palette;
    let progress = app.dialog_motion.value.clamp(0.0, 1.0);
    let panel = container(
        scrollable(container(content).width(Fill).padding(Padding {
            left: DIALOG_PADDING,
            right: DIALOG_PADDING,
            ..Padding::ZERO
        }))
        .direction(scrollable::Direction::Vertical(
            scrollable::Scrollbar::new()
                .width(SCROLLBAR_WIDTH)
                .scroller_width(SCROLLBAR_WIDTH)
                .margin(SCROLLBAR_MARGIN),
        ))
        .height(Length::Shrink)
        .style(move |_, status| theme::scroller(palette, status)),
    )
    .padding(Padding {
        top: DIALOG_PADDING,
        bottom: DIALOG_PADDING,
        ..Padding::ZERO
    })
    .width(480)
    .max_height((size.height - 64.0).max(1.0))
    .style(move |_| theme::dialog(palette, progress));
    let backdrop = mouse_area(container(space()).width(Fill).height(Fill).style(move |_| {
        container::Style {
            background: Some(
                Color::from_rgba(
                    0.0,
                    0.0,
                    0.0,
                    progress * if palette.is_dark { 0.42 } else { 0.2 },
                )
                .into(),
            ),
            ..container::Style::default()
        }
    }))
    .on_press(Message::DialogIgnore)
    .on_scroll(|_| Message::DialogIgnore);
    stack![
        opaque(backdrop),
        container(mouse_area(opaque(panel)).on_scroll(|_| Message::DialogIgnore))
            .center(Fill)
            .padding(Padding {
                top: (1.0 - progress) * 24.0,
                ..Padding::new(24.0)
            })
    ]
    .into()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app::Options;
    use crate::motion::Tween;
    use std::time::{Duration, Instant};

    #[test]
    fn shared_dialog_layouts_keep_cancel_reachable() {
        let (mut app, _) = App::boot(Options {
            file: Some(crate::engine::tests::fixture_path()),
            ..Options::default()
        });
        let deadline = Instant::now() + Duration::from_secs(20);
        while app.viewer.document().is_none() {
            assert!(Instant::now() < deadline);
            std::thread::sleep(Duration::from_millis(2));
            let _ = app.update(Message::Engine);
        }
        let snapshots = std::env::var_os("FOLIO_DIALOG_SNAPSHOTS").is_some();
        let snapshot_directory = std::env::var_os("FOLIO_SNAPSHOT_DIRECTORY")
            .map(std::path::PathBuf::from)
            .unwrap_or_else(|| std::path::PathBuf::from("../TEMP/v041-dialog-corrected"));
        for palette in [theme::Palette::DARK, theme::Palette::LIGHT] {
            app.palette = palette;
            for (width, height) in [(560.0, 380.0), (1360.0, 870.0)] {
                for variant in 0..8 {
                    let mut state = State::new(match variant {
                        0..=2 => Kind::Export,
                        5 => Kind::Leave,
                        6 => Kind::Settings,
                        7 => Kind::About,
                        _ => Kind::Compress,
                    });
                    state.format = match variant {
                        1 => ExportFormat::Jpg,
                        2 => ExportFormat::Png,
                        _ => ExportFormat::Markdown,
                    };
                    state.image_pdf = variant == 4;
                    app.dialog = Some(state);
                    app.dialog_motion = Tween::new(1.0);
                    let mut ui = iced_test::Simulator::with_size(
                        iced::Settings {
                            default_font: super::super::font(),
                            ..iced::Settings::default()
                        },
                        iced::Size::new(width, height),
                        super::super::view_at(&app, iced::Size::new(width, height)),
                    );
                    if snapshots {
                        ui.snapshot(&app.theme())
                            .unwrap()
                            .matches_image(
                                snapshot_directory
                                    .join(format!("{width}-{}-{variant}.png", palette.is_dark)),
                            )
                            .unwrap();
                    }
                    // Short windows scroll the dialog itself; they must not spill into the PDF view.
                    if height < 400.0 {
                        ui.point_at(iced::Point::new(width / 2.0, height / 2.0));
                        ui.simulate([iced::Event::Mouse(iced::mouse::Event::WheelScrolled {
                            delta: iced::mouse::ScrollDelta::Lines { x: 0.0, y: -100.0 },
                        })]);
                    }
                    ui.click(match (app.language, variant) {
                        (Language::Zh, 6) => "完成",
                        (Language::Zh, 7) => "检查更新",
                        (Language::Zh, _) => "取消",
                        (Language::En, 6) => "Done",
                        (Language::En, 7) => "Check for Updates",
                        (Language::En, _) => "Cancel",
                    })
                    .unwrap();
                    let messages: Vec<_> = ui.into_messages().collect();
                    assert!(messages.iter().any(|message| if variant == 7 {
                        matches!(message, Message::CheckUpdates)
                    } else {
                        matches!(message, Message::DialogClose)
                    }));
                    assert!(!messages.iter().any(|message| matches!(
                        message,
                        Message::Viewer(crate::ui::viewer::Interaction::Scrolled { .. })
                    )));
                }
            }
        }
    }

    #[test]
    fn english_dialog_layouts_keep_actions_reachable() {
        let (mut app, _) = App::boot(Options {
            file: Some(crate::engine::tests::fixture_path()),
            ..Options::default()
        });
        app.language = Language::En;
        let deadline = Instant::now() + Duration::from_secs(20);
        while app.viewer.document().is_none() {
            assert!(Instant::now() < deadline);
            std::thread::sleep(Duration::from_millis(2));
            let _ = app.update(Message::Engine);
        }
        for (width, height) in [(560.0, 380.0), (1360.0, 870.0)] {
            for variant in 0..8 {
                let mut state = State::new(match variant {
                    0..=2 => Kind::Export,
                    5 => Kind::Leave,
                    6 => Kind::Settings,
                    7 => Kind::About,
                    _ => Kind::Compress,
                });
                state.format = match variant {
                    1 => ExportFormat::Jpg,
                    2 => ExportFormat::Png,
                    _ => ExportFormat::Markdown,
                };
                state.image_pdf = variant == 4;
                app.dialog = Some(state);
                app.dialog_motion = Tween::new(1.0);
                let mut ui = iced_test::Simulator::with_size(
                    iced::Settings {
                        default_font: super::super::font(),
                        ..iced::Settings::default()
                    },
                    iced::Size::new(width, height),
                    super::super::view_at(&app, iced::Size::new(width, height)),
                );
                if height < 400.0 {
                    ui.point_at(iced::Point::new(width / 2.0, height / 2.0));
                    ui.simulate([iced::Event::Mouse(iced::mouse::Event::WheelScrolled {
                        delta: iced::mouse::ScrollDelta::Lines { x: 0.0, y: -100.0 },
                    })]);
                }
                ui.click(match variant {
                    6 => "Done",
                    7 => "Check for Updates",
                    _ => "Cancel",
                })
                .unwrap();
                let messages: Vec<_> = ui.into_messages().collect();
                assert!(messages.iter().any(|message| if variant == 7 {
                    matches!(message, Message::CheckUpdates)
                } else {
                    matches!(message, Message::DialogClose)
                }));
            }
        }
    }

    #[test]
    fn settings_dialog_switches_between_chinese_and_english() {
        let (mut app, _) = App::boot(Options::default());
        assert_eq!(app.language, Language::Zh);
        app.dialog = Some(State::new(Kind::Settings));
        app.dialog_motion = Tween::new(1.0);

        let size = iced::Size::new(1360.0, 870.0);
        let mut ui = iced_test::Simulator::with_size(
            iced::Settings {
                default_font: super::super::font(),
                ..iced::Settings::default()
            },
            size,
            super::super::view_at(&app, size),
        );
        ui.click("English").unwrap();
        let messages: Vec<_> = ui.into_messages().collect();
        assert!(
            messages
                .iter()
                .any(|message| matches!(message, Message::SetLanguage(Language::En)))
        );

        let _ = app.update(Message::SetLanguage(Language::En));
        assert_eq!(app.language, Language::En);

        let mut ui = iced_test::Simulator::with_size(
            iced::Settings {
                default_font: super::super::font(),
                ..iced::Settings::default()
            },
            size,
            super::super::view_at(&app, size),
        );
        assert!(ui.find("Appearance").is_ok());
        assert!(ui.find("Language").is_ok());
        assert!(ui.find("Done").is_ok());
        ui.click("中文").unwrap();
        let messages: Vec<_> = ui.into_messages().collect();
        assert!(
            messages
                .iter()
                .any(|message| matches!(message, Message::SetLanguage(Language::Zh)))
        );

        let _ = app.update(Message::SetLanguage(Language::Zh));
        assert_eq!(app.language, Language::Zh);

        let mut ui = iced_test::Simulator::with_size(
            iced::Settings {
                default_font: super::super::font(),
                ..iced::Settings::default()
            },
            size,
            super::super::view_at(&app, size),
        );
        assert!(ui.find("外观").is_ok());
        assert!(ui.find("语言").is_ok());
        assert!(ui.find("完成").is_ok());
    }

    #[test]
    fn dialog_horizontal_padding_is_symmetric() {
        const {
            assert!(SCROLLBAR_WIDTH + 2.0 * SCROLLBAR_MARGIN <= DIALOG_PADDING);
        }

        let (mut app, _) = App::boot(Options {
            file: Some(crate::engine::tests::fixture_path()),
            ..Options::default()
        });
        let deadline = Instant::now() + Duration::from_secs(20);
        while app.viewer.document().is_none() {
            assert!(Instant::now() < deadline);
            std::thread::sleep(Duration::from_millis(2));
            let _ = app.update(Message::Engine);
        }

        let cases = [
            (Kind::Export, "文件格式"),
            (Kind::Compress, "压缩方式"),
            (Kind::Settings, "偏好"),
            (Kind::Leave, "文档有未保存的页面编辑。"),
        ];

        for (width, height) in [(560.0, 380.0), (1360.0, 870.0)] {
            let panel_left = (width - 480.0) / 2.0;
            let panel_right = panel_left + 480.0;

            for (kind, probe) in cases {
                app.dialog = Some(State::new(kind));
                app.dialog_motion = Tween::new(1.0);
                let size = iced::Size::new(width, height);
                let mut ui = iced_test::Simulator::with_size(
                    iced::Settings {
                        default_font: super::super::font(),
                        ..iced::Settings::default()
                    },
                    size,
                    super::super::view_at(&app, size),
                );

                let bounds = ui.find(probe).unwrap().bounds();
                let left_inset = bounds.x - panel_left;
                let right_inset = panel_right - (bounds.x + bounds.width);

                assert!(
                    (left_inset - right_inset).abs() < 0.5,
                    "{kind:?} at {width}x{height}: left_inset={left_inset}, right_inset={right_inset}"
                );
                assert!(
                    (left_inset - DIALOG_PADDING).abs() < 0.5,
                    "{kind:?} at {width}x{height}: left_inset={left_inset}, expected={DIALOG_PADDING}"
                );
            }
        }
    }

    #[test]
    fn export_dialog_defaults_to_all_and_captures_reader_and_organizer_selections() {
        use crate::app::ViewMode;

        let (mut app, _) = App::boot(Options {
            file: Some(crate::engine::tests::fixture_path()),
            ..Options::default()
        });
        let deadline = Instant::now() + Duration::from_secs(20);
        while app.viewer.document().is_none() {
            assert!(Instant::now() < deadline);
            std::thread::sleep(Duration::from_millis(2));
            let _ = app.update(Message::Engine);
        }
        let size = iced::Size::new(1000.0, 800.0);

        // 1. Reader mode (single & double page): defaults to All, captures current page.
        for double in [false, true] {
            let _ = app.update(Message::SetReadingLayout(double));
            let _ = app.update(Message::Export);
            let state = app.dialog.as_ref().expect("export dialog open");
            assert_eq!(state.scope, ExportScope::All);
            assert_eq!(state.selected_pages, vec![app.current_page()]);
            assert_eq!(state.export_pages(), None);

            {
                let mut ui = iced_test::Simulator::with_size(
                    iced::Settings {
                        default_font: super::super::font(),
                        ..iced::Settings::default()
                    },
                    size,
                    super::super::view_at(&app, size),
                );
                assert!(ui.find("Markdown").is_ok());
                assert!(ui.find("PDF").is_ok());
                assert!(ui.find("JPG").is_ok());
                assert!(ui.find("PNG").is_ok());
                assert!(ui.find("导出范围").is_ok());
                assert!(ui.find("全部页面").is_ok());
                assert!(ui.find("选定页面").is_ok());
                assert!(ui.find("导出全部页").is_ok());
                assert!(ui.find("全部 3 页").is_ok());
            }

            let _ = app.update(Message::DialogScope(ExportScope::Selected));
            assert_eq!(app.dialog.as_ref().unwrap().scope, ExportScope::Selected);
            assert_eq!(
                app.dialog.as_ref().unwrap().export_pages(),
                Some(vec![app.current_page()])
            );

            {
                let mut ui = iced_test::Simulator::with_size(
                    iced::Settings {
                        default_font: super::super::font(),
                        ..iced::Settings::default()
                    },
                    size,
                    super::super::view_at(&app, size),
                );
                assert!(ui.find("已选：第 1 页").is_ok());
                assert!(ui.find("选定 1 页").is_ok());
            }

            let _ = app.update(Message::DialogFormat(ExportFormat::Pdf));
            assert!(matches!(
                app.dialog.as_ref().unwrap().operation(),
                Operation::Pdf
            ));
            app.dialog = None;
        }

        // 2. Organizer mode with multi-selection [0, 2]: defaults to All, displays scope hint & selected pages.
        let _ = app.update(Message::SetView(ViewMode::Organizer));
        app.organizer.selected.clear();
        app.organizer.selected.insert(app.order.source_at(0));
        app.organizer.selected.insert(app.order.source_at(2));
        let _ = app.update(Message::Export);
        let state = app.dialog.as_ref().expect("export dialog open");
        assert_eq!(state.scope, ExportScope::All);
        assert_eq!(state.selected_pages, vec![0, 2]);
        assert_eq!(state.export_pages(), None);

        {
            let mut ui = iced_test::Simulator::with_size(
                iced::Settings {
                    default_font: super::super::font(),
                    ..iced::Settings::default()
                },
                size,
                super::super::view_at(&app, size),
            );
            assert!(ui.find("导出全部页").is_ok());
        }

        let _ = app.update(Message::DialogScope(ExportScope::Selected));
        assert_eq!(
            app.dialog.as_ref().unwrap().export_pages(),
            Some(vec![0, 2])
        );
        {
            let mut ui = iced_test::Simulator::with_size(
                iced::Settings {
                    default_font: super::super::font(),
                    ..iced::Settings::default()
                },
                size,
                super::super::view_at(&app, size),
            );
            assert!(ui.find("已选：第 1, 3 页（2 页）").is_ok());
        }
        {
            let mut ui = iced_test::Simulator::with_size(
                iced::Settings {
                    default_font: super::super::font(),
                    ..iced::Settings::default()
                },
                size,
                super::super::view_at(&app, size),
            );
            assert!(ui.find("选定 2 页").is_ok());
        }
        app.dialog = None;

        // 3. Organizer mode with empty selection: Selected scope stays unavailable.
        app.organizer.clear_selection();
        let _ = app.update(Message::Export);
        assert!(app.dialog.as_ref().unwrap().selected_pages.is_empty());
        let _ = app.update(Message::DialogScope(ExportScope::Selected));
        assert_eq!(app.dialog.as_ref().unwrap().scope, ExportScope::All);
        let mut ui = iced_test::Simulator::with_size(
            iced::Settings {
                default_font: super::super::font(),
                ..iced::Settings::default()
            },
            size,
            super::super::view_at(&app, size),
        );
        assert!(ui.find("导出全部页").is_ok());
    }

    #[test]
    fn export_dialog_remembers_format_jpg_and_png_settings_but_resets_scope() {
        let (mut app, _) = App::boot(Options {
            file: Some(crate::engine::tests::fixture_path()),
            ..Options::default()
        });
        let deadline = Instant::now() + Duration::from_secs(20);
        while app.viewer.document().is_none() {
            assert!(Instant::now() < deadline);
            std::thread::sleep(Duration::from_millis(2));
            let _ = app.update(Message::Engine);
        }

        // Configure JPG (2x, quality 90) and PNG (3x), plus Selected scope.
        let _ = app.update(Message::Export);
        let _ = app.update(Message::DialogFormat(ExportFormat::Jpg));
        let _ = app.update(Message::DialogScale(2.0));
        let _ = app.update(Message::DialogQuality(90));
        let _ = app.update(Message::DialogScope(ExportScope::Selected));

        // Switch to PNG: should start with PNG's own scale (1.0), then remember 3.0.
        let _ = app.update(Message::DialogFormat(ExportFormat::Png));
        assert_eq!(app.dialog.as_ref().unwrap().scale, 1.0);
        let _ = app.update(Message::DialogScale(3.0));

        // Switch back to JPG: restores JPG's 2.0 scale and 90 quality.
        let _ = app.update(Message::DialogFormat(ExportFormat::Jpg));
        assert_eq!(app.dialog.as_ref().unwrap().scale, 2.0);
        assert_eq!(app.dialog.as_ref().unwrap().quality, 90);

        // Close and reopen Export dialog: format/JPG/PNG settings persist, scope resets to All.
        app.dialog = None;
        let _ = app.update(Message::Export);
        let reopened = app.dialog.as_ref().unwrap();
        assert_eq!(reopened.format, ExportFormat::Jpg);
        assert_eq!(reopened.scale, 2.0);
        assert_eq!(reopened.quality, 90);
        assert_eq!(reopened.scope, ExportScope::All);

        // Switching to PNG inside reopened dialog still restores PNG's 3.0 scale.
        let _ = app.update(Message::DialogFormat(ExportFormat::Png));
        assert_eq!(app.dialog.as_ref().unwrap().scale, 3.0);

        // Compress dialog quality changes must not overwrite Export's JPG quality.
        app.dialog = None;
        let _ = app.update(Message::Compact);
        let _ = app.update(Message::DialogImagePdf(true));
        let _ = app.update(Message::DialogQuality(60));
        app.dialog = None;
        let _ = app.update(Message::Export);
        let _ = app.update(Message::DialogFormat(ExportFormat::Jpg));
        assert_eq!(app.dialog.as_ref().unwrap().quality, 90);
    }

    #[test]
    fn macos_settings_dialog_omits_windows_default_pdf_section() {
        let size = iced::Size::new(1360.0, 870.0);
        let settings = iced::Settings {
            default_font: super::super::font(),
            ..iced::Settings::default()
        };

        let (mut mac_app, _) = App::boot(Options {
            chrome: Some(theme::ChromeStyle::MacOs),
            ..Options::default()
        });
        mac_app.dialog = Some(State::new(Kind::Settings));
        mac_app.dialog_motion = Tween::new(1.0);
        let mut mac_ui = iced_test::Simulator::with_size(
            settings.clone(),
            size,
            super::super::view_at(&mac_app, size),
        );
        assert!(mac_ui.find("默认 PDF 阅读器").is_err());
        assert!(mac_ui.find("关于 Folio Flow").is_ok());

        let (mut win_app, _) = App::boot(Options {
            chrome: Some(theme::ChromeStyle::Windows),
            ..Options::default()
        });
        win_app.dialog = Some(State::new(Kind::Settings));
        win_app.dialog_motion = Tween::new(1.0);
        let mut win_ui =
            iced_test::Simulator::with_size(settings, size, super::super::view_at(&win_app, size));
        if cfg!(windows) {
            assert!(win_ui.find("默认 PDF 阅读器").is_ok());
        } else {
            assert!(win_ui.find("默认 PDF 阅读器").is_err());
        }
    }

    #[test]
    fn about_opens_hidden_options_subpage_and_applies_all_four_switches() {
        use crate::preferences::{AccentStyle, FontRendering, WheelBehavior};

        let size = iced::Size::new(1360.0, 870.0);
        let settings = iced::Settings {
            default_font: super::super::font(),
            ..iced::Settings::default()
        };

        let (mut app, _) = App::boot(Options {
            chrome: Some(theme::ChromeStyle::Windows),
            ..Options::default()
        });
        let _ = app.update(Message::ShowAbout);
        app.dialog_motion = Tween::new(1.0);
        {
            let mut ui = iced_test::Simulator::with_size(
                settings.clone(),
                size,
                super::super::view_at(&app, size),
            );
            assert!(ui.find("基于开源项目 Folio").is_err());
            ui.click("隐藏选项").unwrap();
            let messages: Vec<_> = ui.into_messages().collect();
            assert!(
                messages
                    .iter()
                    .any(|m| matches!(m, Message::ShowHiddenOptions))
            );
        }

        let _ = app.update(Message::ShowHiddenOptions);
        assert_eq!(
            app.dialog.as_ref().map(|d| d.kind),
            Some(Kind::HiddenOptions)
        );
        app.dialog_motion = Tween::new(1.0);
        {
            let mut ui =
                iced_test::Simulator::with_size(settings, size, super::super::view_at(&app, size));
            ui.click("macOS").unwrap();
            ui.click("锐利").unwrap();
            ui.click("缩放").unwrap();
            ui.click("透蓝").unwrap();
            let messages: Vec<_> = ui.into_messages().collect();
            assert!(
                messages
                    .iter()
                    .any(|m| matches!(m, Message::SetChromeStyle(theme::ChromeStyle::MacOs)))
            );
            assert!(
                messages
                    .iter()
                    .any(|m| matches!(m, Message::SetFontRendering(FontRendering::Sharp)))
            );
            assert!(
                messages
                    .iter()
                    .any(|m| matches!(m, Message::SetWheelBehavior(WheelBehavior::Zoom)))
            );
            assert!(
                messages
                    .iter()
                    .any(|m| matches!(m, Message::SetAccentStyle(AccentStyle::Blue)))
            );
        }

        let _ = app.update(Message::SetChromeStyle(theme::ChromeStyle::MacOs));
        let _ = app.update(Message::SetFontRendering(FontRendering::Sharp));
        let _ = app.update(Message::SetWheelBehavior(WheelBehavior::Zoom));
        let _ = app.update(Message::SetAccentStyle(AccentStyle::Blue));

        assert_eq!(app.chrome_style, theme::ChromeStyle::MacOs);
        assert_eq!(app.hidden.font_rendering, FontRendering::Sharp);
        assert_eq!(app.hidden.wheel_behavior, WheelBehavior::Zoom);
        assert!(app.viewer.wheel_zoom_default());
        assert_eq!(app.hidden.accent, AccentStyle::Blue);
        assert_eq!(app.palette.chrome, theme::ChromeStyle::MacOs);
        // Dark macOS system blue `#0A84FF` with pure white on_accent.
        assert!(app.palette.accent.b > 0.95 && app.palette.accent.r < 0.1);
        assert_eq!(app.palette.on_accent, iced::Color::WHITE);
    }
}
