//! Shared top-chrome toolbar capsules, controls, readouts, and window buttons.

use std::time::Duration;

use iced::widget::{button, container, mouse_area, row, slider, space, text, tooltip};
use iced::{Center, Color, Element, Fill, Length, mouse};

use crate::annotation::AnnotationMessage;
use crate::app::{App, Message, ToolbarControl, ViewMode, WindowAction};
use crate::ui::icon::Icon;
use crate::ui::organizer;
use crate::ui::theme::{self, Palette};
use crate::ui::viewer::{Fit, MIN_ZOOM};

use super::drag::block_window_drag;
use super::{
    CAPSULE_PADDING_X, CenterLevel, DIVIDER_WIDTH, SLIDER_LABEL_WIDTH, SLIDER_WIDTH, TOOL_GAP,
    TOOL_SIZE, WINDOW_WIDTH,
};

/// Fixed leading width inside the Windows left capsule: outer padding (20) +
/// Open folder button (30) + gap (2) + divider (1) + gap (2).
pub(super) const WIN_LEFT_LEADING: f32 =
    CAPSULE_PADDING_X * 2.0 + TOOL_SIZE + TOOL_GAP + DIVIDER_WIDTH + TOOL_GAP;

/// Width added to the Windows left capsule when Undo & Redo buttons are shown:
/// gap (2) + divider (1) + gap (2) + Undo (30) + gap (2) + Redo (30).
pub(super) const WIN_LEFT_UNDO_REDO: f32 =
    TOOL_GAP + DIVIDER_WIDTH + TOOL_GAP + TOOL_SIZE + TOOL_GAP + TOOL_SIZE;

pub(super) fn file_capsule_for(
    app: &App,
    capsule_width: f32,
    show_undo_redo: bool,
) -> Element<'_, Message> {
    let palette = app.palette;
    let lang = app.language;
    let doc = app.tab.viewer.document();
    let editable = doc.is_some() && app.tab.opening.is_none() && !app.document_busy();

    let trailing = if show_undo_redo {
        WIN_LEFT_UNDO_REDO
    } else {
        0.0
    };
    let zone_width = (capsule_width - WIN_LEFT_LEADING - trailing).max(48.0);

    let (title_text, title_color) = match (doc, app.opening_path()) {
        (_, Some(path)) => (
            lang.opening_file(&path.file_name().unwrap_or_default().to_string_lossy()),
            palette.muted,
        ),
        (Some(doc), None) => (
            format!(
                "{}{}",
                if app.is_dirty() { "● " } else { "" },
                doc.path
                    .file_name()
                    .map(|name| name.to_string_lossy().into_owned())
                    .unwrap_or_else(|| doc.title.clone()),
            ),
            palette.text,
        ),
        (None, None) => (
            lang.pick("打开 PDF 或图片", "Open PDF or image")
                .to_string(),
            palette.muted,
        ),
    };
    let middle: Element<'_, Message> = if app.tab_slots.len() > 1 {
        block_window_drag(crate::ui::tabs::windows_inline_strip(
            app,
            zone_width,
            theme::CONTROL,
        ))
    } else if doc.is_some()
        && let Some(slot) = app.tab_slots.iter().find(|slot| !slot.closing)
    {
        block_window_drag(crate::ui::tabs::windows_single_document(
            app,
            slot.id,
            title_text,
            title_color,
            zone_width,
            theme::CONTROL,
            true,
        ))
    } else {
        let fade_bg = Color {
            a: 1.0,
            ..palette.toolbar
        };
        container(crate::ui::surface::fade_text(
            title_text,
            crate::ui::font(),
            theme::TEXT_CHROME,
            title_color,
            fade_bg,
            zone_width,
            4.0,
            false,
            iced::border::Radius::default(),
        ))
        .width(Fill)
        .height(theme::CONTROL)
        .into()
    };

    let mut content = row![
        tool(
            app,
            ToolbarControl::Open,
            Icon::Menu,
            lang.pick("文件菜单", "File menu"),
            Some(Message::ToggleMore),
            app.more_open,
        ),
        divider(palette),
        middle,
    ]
    .spacing(TOOL_GAP)
    .align_y(Center)
    .width(Fill);

    if show_undo_redo {
        content = content
            .push(divider(palette))
            .push(tool(
                app,
                ToolbarControl::Undo,
                Icon::Undo,
                lang.pick("撤销  Ctrl+Z", "Undo  Ctrl+Z"),
                (editable && app.can_undo()).then_some(Message::Undo),
                false,
            ))
            .push(tool(
                app,
                ToolbarControl::Redo,
                Icon::Redo,
                lang.pick("重做  Ctrl+Y", "Redo  Ctrl+Y"),
                (editable && app.can_redo()).then_some(Message::Redo),
                false,
            ));
    }

    content.into()
}

pub(super) fn read_tools_at(
    app: &App,
    include_open: bool,
    include_sidebar: bool,
    level: CenterLevel,
) -> Element<'_, Message> {
    let palette = app.palette;
    let lang = app.language;
    let doc = app.tab.viewer.document();
    let when_open = |message: Message| doc.is_some().then_some(message);
    let editable = doc.is_some() && app.tab.opening.is_none() && !app.document_busy();
    let has_target = !app.target_slots().is_empty();
    let mode = app.tab.view_mode;

    let mut tools = row![].spacing(2).align_y(Center);
    if include_open {
        tools = tools.push(tool(
            app,
            ToolbarControl::Open,
            Icon::Menu,
            lang.pick("文件菜单", "File menu"),
            Some(Message::ToggleMore),
            app.more_open,
        ));
    }
    if include_sidebar {
        tools = tools
            .push(tool(
                app,
                ToolbarControl::Sidebar,
                Icon::Sidebar,
                lang.pick(
                    "侧栏  Ctrl+B · Alt+点击设为默认",
                    "Sidebar  Ctrl+B · Alt-click to set default",
                ),
                when_open(Message::ToolbarClick(ToolbarControl::Sidebar)),
                app.sidebar.open && doc.is_some(),
            ))
            .push(divider(palette));
    }
    if level == CenterLevel::AnchorsOnly {
        tools = tools.push(tool(
            app,
            ToolbarControl::Annotate,
            Icon::Annotate,
            lang.pick("标注工具栏", "Annotation tools"),
            (doc.is_some() && mode == ViewMode::Reader)
                .then_some(Message::Annotation(AnnotationMessage::ToggleMode)),
            doc.is_some() && mode == ViewMode::Reader && app.tab.annotation.mode_open,
        ));
        return tools.width(Length::Shrink).into();
    }

    let view_index = Some(match mode {
        ViewMode::Reader if !app.tab.viewer.is_double_page() => 0,
        ViewMode::Reader => 1,
        ViewMode::Organizer => 2,
    });
    let view_segment = crate::ui::tactile::sliding_segment(
        view_index,
        crate::ui::tactile::PillStyle {
            track_background: None,
            track_border: iced::Border::default(),
            pill_background: palette.accent.into(),
            pill_border: iced::border::rounded(palette.radii().control),
            pill_shadow: iced::Shadow::default(),
            padding: iced::Padding::ZERO,
            spacing: TOOL_GAP,
        },
        vec![
            segment_tool(
                app,
                ToolbarControl::Reader,
                Icon::Document,
                lang.pick(
                    "单页 · Alt+点击设为默认",
                    "Single page · Alt-click to set default",
                ),
                Some(Message::ToolbarClick(ToolbarControl::Reader)),
                mode == ViewMode::Reader && !app.tab.viewer.is_double_page(),
            ),
            segment_tool(
                app,
                ToolbarControl::DoublePage,
                Icon::DoublePage,
                lang.pick(
                    "双页 · Alt+点击设为默认",
                    "Two-page · Alt-click to set default",
                ),
                Some(Message::ToolbarClick(ToolbarControl::DoublePage)),
                mode == ViewMode::Reader && app.tab.viewer.is_double_page(),
            ),
            segment_tool(
                app,
                ToolbarControl::Organizer,
                Icon::Organizer,
                lang.pick(
                    "页面编排 · Alt+点击设为默认",
                    "Page organizer · Alt-click to set default",
                ),
                Some(Message::ToolbarClick(ToolbarControl::Organizer)),
                mode == ViewMode::Organizer,
            ),
        ],
    );
    tools = tools.push(view_segment).push(divider(palette));

    let show_slider = matches!(level, CenterLevel::Full | CenterLevel::NoFit);
    if level != CenterLevel::NoZoom {
        match mode {
            ViewMode::Reader => {
                let zoom = app.tab.viewer.zoom();
                let readout = format!("{:.0}%", zoom * 100.0);
                if show_slider {
                    let zoom_slider =
                        slider(MIN_ZOOM..=app.tab.viewer.max_zoom(), zoom, Message::ZoomTo)
                            .step(0.01_f32)
                            // Ctrl+click jumps here. On macOS the same gesture is Command+click.
                            .default(1.0_f32)
                            .on_release(Message::ToolbarSliderReleased(ToolbarControl::Zoom))
                            .width(SLIDER_WIDTH)
                            .height(24)
                            .style(move |_, status| slider_style(palette, status));

                    tools = tools.push(labeled_slider(
                        app,
                        ToolbarControl::Zoom,
                        readout,
                        Message::ToolbarClick(ToolbarControl::Zoom),
                        lang.pick(
                            "原始大小  Ctrl+0 · Alt+点击保存当前缩放",
                            "Actual size  Ctrl+0 · Alt-click to save current zoom",
                        ),
                        zoom_slider.into(),
                        Some(zoom_from_wheel),
                    ));
                } else {
                    tools = tools.push(compact_readout(
                        app,
                        ToolbarControl::Zoom,
                        readout,
                        Message::ToolbarClick(ToolbarControl::Zoom),
                        lang.pick(
                            "原始大小  Ctrl+0 · Alt+点击保存当前缩放",
                            "Actual size  Ctrl+0 · Alt-click to save current zoom",
                        ),
                        Some(zoom_from_wheel),
                    ));
                }
            }
            ViewMode::Organizer => {
                let readout = format!(
                    "{:.0}%",
                    (app.tab.organizer.track / organizer::DEFAULT_TRACK) * 100.0
                );
                if show_slider {
                    let grid_slider = slider(
                        organizer::MIN_TRACK..=organizer::MAX_TRACK,
                        app.tab.organizer.track,
                        |track| Message::Organizer(crate::ui::organizer::Message::GridSize(track)),
                    )
                    .step(10.0_f32)
                    .on_release(Message::ToolbarSliderReleased(ToolbarControl::Grid))
                    .width(SLIDER_WIDTH)
                    .height(24)
                    .style(move |_, status| slider_style(palette, status));

                    tools = tools.push(labeled_slider(
                        app,
                        ToolbarControl::Grid,
                        readout,
                        Message::ToolbarClick(ToolbarControl::Grid),
                        lang.pick("重置网格大小  Ctrl+0", "Reset grid size  Ctrl+0"),
                        grid_slider.into(),
                        None,
                    ));
                } else {
                    tools = tools.push(compact_readout(
                        app,
                        ToolbarControl::Grid,
                        readout,
                        Message::ToolbarClick(ToolbarControl::Grid),
                        lang.pick("重置网格大小  Ctrl+0", "Reset grid size  Ctrl+0"),
                        None,
                    ));
                }
            }
        }
    }
    if matches!(level, CenterLevel::Full | CenterLevel::NoZoom) {
        match mode {
            ViewMode::Reader => {
                tools = tools
                    .push(tool(
                        app,
                        ToolbarControl::FitWidth,
                        Icon::FitWidth,
                        lang.pick(
                            "适合宽度 · Alt+点击设为默认",
                            "Fit width · Alt-click to set default",
                        ),
                        when_open(Message::ToolbarClick(ToolbarControl::FitWidth)),
                        doc.is_some() && app.tab.viewer.is_fitted_to_current(Fit::Width),
                    ))
                    .push(tool(
                        app,
                        ToolbarControl::FitPage,
                        Icon::FitPage,
                        lang.pick(
                            "适合页面 · Alt+点击设为默认",
                            "Fit page · Alt-click to set default",
                        ),
                        when_open(Message::ToolbarClick(ToolbarControl::FitPage)),
                        doc.is_some() && app.tab.viewer.is_fitted_to_current(Fit::Page),
                    ));
            }
            ViewMode::Organizer => {
                let selection = lang.selected_pages(app.tab.organizer.selected.len());
                tools = tools.push(
                    container(
                        text(selection)
                            .size(theme::TEXT_CAPTION)
                            .color(palette.muted)
                            .wrapping(iced::widget::text::Wrapping::None),
                    )
                    .width(2.0 * TOOL_SIZE + TOOL_GAP)
                    .height(theme::CONTROL)
                    .align_x(Center)
                    .align_y(Center),
                );
            }
        }
    }

    tools = tools.push(divider(palette));

    if level != CenterLevel::NoEdit {
        tools = tools
            .push(tool(
                app,
                ToolbarControl::RotateLeft,
                Icon::RotateLeft,
                lang.pick("向左旋转  Ctrl+Shift+R", "Rotate left  Ctrl+Shift+R"),
                (editable && has_target).then_some(Message::Rotate(-1)),
                false,
            ))
            .push(tool(
                app,
                ToolbarControl::RotateRight,
                Icon::RotateRight,
                lang.pick("向右旋转  Ctrl+R", "Rotate right  Ctrl+R"),
                (editable && has_target).then_some(Message::Rotate(1)),
                false,
            ))
            .push(tool(
                app,
                ToolbarControl::Crop,
                Icon::Crop,
                lang.pick("裁切页面", "Crop pages"),
                (editable && has_target).then_some(Message::Crop(crate::ui::crop::Message::Toggle)),
                app.tab.crop.is_some(),
            ))
            .push(tool(
                app,
                ToolbarControl::Delete,
                Icon::Delete,
                lang.pick("删除页面  Delete", "Delete pages  Delete"),
                (editable && app.can_delete()).then_some(Message::DeletePages),
                false,
            ))
            .push(divider(palette));
    }

    tools = tools.push(tool(
        app,
        ToolbarControl::Annotate,
        Icon::Annotate,
        lang.pick("标注模式", "Annotation mode"),
        (doc.is_some() && mode == ViewMode::Reader)
            .then_some(Message::Annotation(AnnotationMessage::ToggleMode)),
        doc.is_some() && mode == ViewMode::Reader && app.tab.annotation.mode_open,
    ));

    tools.width(Length::Shrink).into()
}

/// Declarative descriptor for a button in the top-right action toolbar.
/// Adding or removing an item here updates both Windows and macOS capsules.
struct ActionItem {
    control: ToolbarControl,
    icon: Icon,
    label_zh: &'static str,
    label_en: &'static str,
    message: fn(&App) -> Option<Message>,
}

const ACTION_ITEMS: &[ActionItem] = &[
    ActionItem {
        control: ToolbarControl::Search,
        icon: Icon::Search,
        label_zh: "查找",
        label_en: "Find",
        message: |app| {
            app.tab
                .viewer
                .document()
                .is_some()
                .then_some(Message::Find(crate::app::FindMessage::Open))
        },
    },
    ActionItem {
        control: ToolbarControl::Pin,
        icon: Icon::Pin,
        label_zh: "窗口置顶",
        label_en: "Keep window on top",
        message: |_| Some(Message::WindowAction(WindowAction::ToggleAlwaysOnTop)),
    },
    ActionItem {
        control: ToolbarControl::Compress,
        icon: Icon::Compress,
        label_zh: "压缩",
        label_en: "Compress",
        message: |app| {
            (app.tab.viewer.document().is_some()
                && app.tab.opening.is_none()
                && !app.document_busy())
            .then_some(Message::Compact)
        },
    },
    ActionItem {
        control: ToolbarControl::Export,
        icon: Icon::Export,
        label_zh: "导出",
        label_en: "Export",
        message: |app| {
            app.tab
                .viewer
                .document()
                .is_some()
                .then_some(Message::Export)
        },
    },
    ActionItem {
        control: ToolbarControl::Theme,
        icon: Icon::Settings,
        label_zh: "设置",
        label_en: "Settings",
        message: |_| Some(Message::ShowSettings),
    },
];

impl ActionItem {
    fn view<'a>(&self, app: &'a App) -> Element<'a, Message> {
        let active = self.control == ToolbarControl::Pin && app.always_on_top;
        let label = if active {
            app.language.pick("取消窗口置顶", "Unpin window")
        } else {
            app.language.pick(self.label_zh, self.label_en)
        };
        tool(
            app,
            self.control,
            self.icon,
            label,
            (self.message)(app),
            active,
        )
    }
}

pub(super) fn action_tools(app: &App) -> Element<'_, Message> {
    let mut items = row![].spacing(TOOL_GAP).align_y(Center);
    for item in ACTION_ITEMS {
        items = items.push(item.view(app));
    }
    items.width(Length::Shrink).into()
}

/// Action-tool drop priority when the Windows top bar narrows.
///
/// A narrow window drops Compress, then Export, then Pin, then Search, and
/// keeps Settings longest. Crowded tabs do the opposite with the pin: Search,
/// Settings, Compress, and Export go first, and the pin stays beside Minimize,
/// Maximize, and Close.
pub(super) fn action_visible_at(
    control: ToolbarControl,
    kept_count: usize,
    keep_pin: bool,
) -> bool {
    let min_count = if keep_pin {
        match control {
            ToolbarControl::Pin => 1,
            ToolbarControl::Export => 2,
            ToolbarControl::Compress => 3,
            ToolbarControl::Theme => 4,
            ToolbarControl::Search => 5,
            _ => 1,
        }
    } else {
        match control {
            ToolbarControl::Theme => 1,  // Settings stays longest
            ToolbarControl::Search => 2, // Find
            ToolbarControl::Pin => 3,
            ToolbarControl::Export => 4,   // Export
            ToolbarControl::Compress => 5, // Compress drops first
            _ => 1,
        }
    };
    kept_count >= min_count
}

pub(super) fn action_capsule_width(kept_actions: usize) -> f32 {
    if kept_actions == 0 {
        WINDOW_WIDTH
    } else {
        // Window controls (94) + divider+gaps (5) + kept_actions * 32 - 2 + padding (20)
        WINDOW_WIDTH + DIVIDER_WIDTH + TOOL_GAP + kept_actions as f32 * (TOOL_SIZE + TOOL_GAP)
    }
}

pub(super) fn action_capsule_limited(
    app: &App,
    kept_actions: usize,
    keep_pin: bool,
) -> Element<'_, Message> {
    if kept_actions == 0 {
        return window_controls(app);
    }
    let palette = app.palette;
    let mut items = row![].spacing(TOOL_GAP).align_y(Center);
    for item in ACTION_ITEMS {
        if action_visible_at(item.control, kept_actions, keep_pin) {
            items = items.push(item.view(app));
        }
    }
    row![
        items.width(Length::Shrink),
        divider(palette),
        window_controls(app)
    ]
    .spacing(TOOL_GAP)
    .align_y(Center)
    .width(Length::Shrink)
    .into()
}

pub(super) fn compact_readout<'a>(
    app: &'a App,
    control: ToolbarControl,
    readout: String,
    reset: Message,
    tip: &'a str,
    wheel: Option<fn(mouse::ScrollDelta) -> Message>,
) -> Element<'a, Message> {
    let palette = app.palette;
    let hover = app.toolbar_hover(control);
    let label = crate::ui::tactile::press_bounce(
        button(
            container(
                text(readout)
                    .size(theme::TEXT_CAPTION)
                    .color(palette.muted)
                    .wrapping(text::Wrapping::None),
            )
            .width(SLIDER_LABEL_WIDTH)
            .center_y(theme::CONTROL)
            .align_x(Center),
        )
        .padding(0)
        .on_press(reset)
        .style(move |_, status| theme::ghost_button_motion(palette, status, false, hover)),
    );

    let area = hover_area(block_window_drag(label), control);
    let area = match wheel {
        Some(wheel) => mouse_area(area).on_scroll(wheel).into(),
        None => area,
    };

    crate::ui::tip(palette, area, tip, tooltip::Position::Bottom)
}

pub(super) fn hover_area<'a>(
    content: Element<'a, Message>,
    control: ToolbarControl,
) -> Element<'a, Message> {
    mouse_area(content)
        .on_enter(Message::ToolbarHover {
            control,
            hovered: true,
        })
        .on_exit(Message::ToolbarHover {
            control,
            hovered: false,
        })
        .into()
}

pub(super) fn icon_tool<'a>(
    app: &'a App,
    control: ToolbarControl,
    icon: Icon,
    label: &'a str,
    color: Color,
    message: Option<Message>,
    active: bool,
) -> Element<'a, Message> {
    let palette = app.palette;
    let hover = app.toolbar_hover(control);

    let button: Element<'a, Message> = block_window_drag(crate::ui::tactile::press_bounce(
        button(container(icon.view(16.0, color)).center(theme::CONTROL))
            .padding(0)
            .on_press_maybe(message)
            .style(move |_, status| theme::ghost_button_motion(palette, status, active, hover)),
    ));

    crate::ui::tip(
        palette,
        hover_area(button, control),
        label,
        tooltip::Position::Bottom,
    )
}

pub(super) fn tool<'a>(
    app: &'a App,
    control: ToolbarControl,
    icon: Icon,
    label: &'a str,
    message: Option<Message>,
    active: bool,
) -> Element<'a, Message> {
    let color = match (&message, active) {
        (None, _) => app.palette.faint,
        (_, true) => app.palette.on_accent,
        _ => app.palette.muted,
    };
    icon_tool(app, control, icon, label, color, message, active)
}

/// Variant of [`tool`] rendered inside a [`crate::ui::tactile::sliding_segment`]
/// where the sliding pill behind the row draws the active fill.
fn segment_tool<'a>(
    app: &'a App,
    control: ToolbarControl,
    icon: Icon,
    label: &'a str,
    message: Option<Message>,
    active: bool,
) -> Element<'a, Message> {
    let palette = app.palette;
    let hover = app.toolbar_hover(control);
    let color = match (&message, active) {
        (None, _) => palette.faint,
        (_, true) => palette.on_accent,
        _ => palette.muted,
    };

    let btn: Element<'a, Message> = block_window_drag(crate::ui::tactile::press_bounce(
        button(container(icon.view(16.0, color)).center(theme::CONTROL))
            .padding(0)
            .on_press_maybe(message)
            .style(move |_, status| {
                let mut style = theme::ghost_button_motion(palette, status, false, hover);
                if active {
                    // Keep the active item's background transparent on hover/press
                    // so the sliding accent pill underneath stays crisp and bright.
                    style.background = None;
                }
                style
            }),
    ));

    tooltip(
        hover_area(btn, control),
        crate::ui::hint(palette, label),
        tooltip::Position::Bottom,
    )
    .gap(8)
    .delay(Duration::from_millis(450))
    .into()
}

pub(super) fn window_controls(app: &App) -> Element<'_, Message> {
    let maximized = app.window_maximized;
    let lang = app.language;

    row![
        window_tool(
            app,
            ToolbarControl::Minimize,
            Icon::Minimize,
            lang.pick("最小化", "Minimize"),
            WindowAction::Minimize,
        ),
        window_tool(
            app,
            ToolbarControl::Maximize,
            if maximized {
                Icon::Restore
            } else {
                Icon::Maximize
            },
            if maximized {
                lang.pick("还原", "Restore")
            } else {
                lang.pick("最大化", "Maximize")
            },
            WindowAction::Maximize,
        ),
        window_tool(
            app,
            ToolbarControl::Close,
            Icon::Close,
            lang.pick("关闭", "Close"),
            WindowAction::Close,
        ),
    ]
    .spacing(2)
    .align_y(Center)
    .into()
}

pub(super) fn window_tool<'a>(
    app: &'a App,
    control: ToolbarControl,
    icon: Icon,
    label: &'a str,
    action: WindowAction,
) -> Element<'a, Message> {
    let color = if icon == Icon::Close {
        app.palette.danger
    } else {
        app.palette.muted
    };
    icon_tool(
        app,
        control,
        icon,
        label,
        color,
        Some(Message::WindowAction(action)),
        false,
    )
}

pub(super) fn divider(palette: Palette) -> Element<'static, Message> {
    container(space().width(1).height(18))
        .style(move |_| theme::toolbar_divider(palette))
        .into()
}

pub(super) fn labeled_slider<'a>(
    app: &'a App,
    control: ToolbarControl,
    label: String,
    reset: Message,
    hint: &'a str,
    slider: Element<'a, Message>,
    wheel: Option<fn(mouse::ScrollDelta) -> Message>,
) -> Element<'a, Message> {
    let palette = app.palette;
    let hover = app.toolbar_hover(control);
    let value = button(
        container(
            text(label)
                .size(theme::TEXT_CHROME)
                .color(palette.text)
                .wrapping(text::Wrapping::None),
        )
        .center_x(SLIDER_LABEL_WIDTH)
        .center_y(theme::CONTROL),
    )
    .padding(0)
    .on_press(reset)
    .style(move |_, status| theme::ghost_button_motion(palette, status, false, hover));

    let group: Element<'a, Message> = row![
        tooltip(
            value,
            crate::ui::hint(palette, hint),
            tooltip::Position::Bottom
        )
        .gap(8)
        .delay(Duration::from_millis(450)),
        block_window_drag(slider),
    ]
    .spacing(4)
    .align_y(Center)
    .into();

    let mut area = mouse_area(group)
        .on_enter(Message::ToolbarHover {
            control,
            hovered: true,
        })
        .on_exit(Message::ToolbarHover {
            control,
            hovered: false,
        });
    if let Some(wheel) = wheel {
        area = area.on_scroll(wheel);
    }
    area.into()
}

fn zoom_from_wheel(delta: mouse::ScrollDelta) -> Message {
    Message::ZoomBy(crate::ui::viewer::wheel_zoom_factor(delta))
}

pub(super) fn slider_style(palette: Palette, status: slider::Status) -> slider::Style {
    theme::slider(palette, status)
}
