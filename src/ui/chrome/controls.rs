//! Shared top-chrome toolbar capsules, controls, readouts, and window buttons.

use std::time::Duration;

use iced::widget::{button, container, mouse_area, row, scrollable, slider, space, text, tooltip};
use iced::{Center, Color, Element, Fill, Length};

use crate::annotation::AnnotationMessage;
use crate::app::{App, Message, ToolbarControl, ViewMode, WindowAction};
use crate::ui::icon::Icon;
use crate::ui::organizer;
use crate::ui::theme::{self, Palette};
use crate::ui::viewer::{Fit, MAX_ZOOM, MIN_ZOOM};

use super::drag::block_window_drag;
use super::{
    CAPSULE_PADDING_X, CenterLevel, DIVIDER_WIDTH, SLIDER_LABEL_WIDTH, SLIDER_WIDTH, TOOL_GAP,
    TOOL_SIZE, WINDOW_WIDTH,
};

pub(super) fn capsule_scroller(palette: Palette, status: scrollable::Status) -> scrollable::Style {
    let base = theme::scroller(palette, status);
    let mut rail = base.horizontal_rail;
    rail.background = None;
    rail.scroller.background = Color::TRANSPARENT.into();

    scrollable::Style {
        container: container::Style::default(),
        vertical_rail: rail,
        horizontal_rail: rail,
        gap: None,
        auto_scroll: base.auto_scroll,
    }
}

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
    let doc = app.viewer.document();
    let editable = doc.is_some() && app.opening.is_none() && !app.document_busy();

    let middle: Element<'_, Message> = if app.tab_entries().len() > 1 {
        let trailing = if show_undo_redo {
            WIN_LEFT_UNDO_REDO
        } else {
            0.0
        };
        let zone_width = (capsule_width - WIN_LEFT_LEADING - trailing).max(48.0);
        block_window_drag(crate::ui::tabs::windows_inline_strip(
            app,
            zone_width,
            theme::CONTROL,
        ))
    } else {
        let title: Element<'_, Message> = match (doc, app.opening_path()) {
            (_, Some(path)) => {
                text(lang.opening_file(&path.file_name().unwrap_or_default().to_string_lossy()))
                    .size(theme::TEXT)
                    .color(palette.muted)
                    .wrapping(text::Wrapping::None)
                    .into()
            }
            (Some(doc), None) => text(format!(
                "{}{}",
                if app.is_dirty() { "● " } else { "" },
                doc.path
                    .file_name()
                    .map(|name| name.to_string_lossy().into_owned())
                    .unwrap_or_else(|| doc.title.clone()),
            ))
            .size(theme::TEXT)
            .font(crate::ui::strong())
            .color(palette.text)
            .wrapping(text::Wrapping::None)
            .into(),
            (None, None) => text(lang.pick("打开 PDF 或图片", "Open PDF or image"))
                .size(theme::TEXT)
                .font(crate::ui::strong())
                .color(palette.muted)
                .into(),
        };
        container(title)
            .width(Fill)
            .padding([0.0, 4.0])
            .clip(true)
            .into()
    };

    let mut content = row![
        tool(
            app,
            ToolbarControl::Open,
            Icon::Open,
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

pub(super) fn read_tools(
    app: &App,
    include_open: bool,
    include_sidebar: bool,
) -> Element<'_, Message> {
    read_tools_at(app, include_open, include_sidebar, CenterLevel::Full)
}

pub(super) fn read_tools_at(
    app: &App,
    include_open: bool,
    include_sidebar: bool,
    level: CenterLevel,
) -> Element<'_, Message> {
    let palette = app.palette;
    let lang = app.language;
    let doc = app.viewer.document();
    let when_open = |message: Message| doc.is_some().then_some(message);
    let editable = doc.is_some() && app.opening.is_none() && !app.document_busy();
    let has_target = !app.target_slots().is_empty();
    let mode = app.view_mode;

    let mut tools = row![].spacing(2).align_y(Center);
    if include_open {
        tools = tools.push(tool(
            app,
            ToolbarControl::Open,
            Icon::Open,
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
                lang.pick("侧栏  Ctrl+B", "Sidebar  Ctrl+B"),
                Some(Message::ToggleSidebar),
                app.sidebar.open,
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
            doc.is_some() && mode == ViewMode::Reader && app.annotation.mode_open,
        ));
        return tools.width(Length::Shrink).into();
    }

    let view_index = Some(match mode {
        ViewMode::Reader if !app.viewer.is_double_page() => 0,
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
                lang.pick("单页", "Single page"),
                Some(Message::SetReadingLayout(false)),
                mode == ViewMode::Reader && !app.viewer.is_double_page(),
            ),
            segment_tool(
                app,
                ToolbarControl::DoublePage,
                Icon::DoublePage,
                lang.pick("双页", "Two-page"),
                Some(Message::SetReadingLayout(true)),
                mode == ViewMode::Reader && app.viewer.is_double_page(),
            ),
            segment_tool(
                app,
                ToolbarControl::Organizer,
                Icon::Organizer,
                lang.pick("页面编排", "Page organizer"),
                Some(Message::SetView(ViewMode::Organizer)),
                mode == ViewMode::Organizer,
            ),
        ],
    );
    tools = tools.push(view_segment).push(divider(palette));

    let show_slider = matches!(level, CenterLevel::Full | CenterLevel::NoFit);
    match mode {
        ViewMode::Reader => {
            let zoom = app.viewer.zoom();
            let readout = format!("{:.0}%", zoom * 100.0);
            if show_slider {
                let zoom_slider = slider(MIN_ZOOM..=MAX_ZOOM, zoom, Message::ZoomTo)
                    .step(0.01_f32)
                    .default(1.0_f32)
                    .width(SLIDER_WIDTH)
                    .height(24)
                    .style(move |_, status| slider_style(palette, status));

                tools = tools.push(labeled_slider(
                    app,
                    ToolbarControl::Zoom,
                    readout,
                    Message::ZoomReset,
                    lang.pick("原始大小  Ctrl+0", "Actual size  Ctrl+0"),
                    zoom_slider.into(),
                ));
            } else {
                tools = tools.push(compact_readout(
                    app,
                    ToolbarControl::Zoom,
                    readout,
                    Message::ZoomReset,
                    lang.pick("原始大小  Ctrl+0", "Actual size  Ctrl+0"),
                ));
            }
            if level == CenterLevel::Full {
                tools = tools
                    .push(tool(
                        app,
                        ToolbarControl::FitWidth,
                        Icon::FitWidth,
                        lang.pick("适合宽度  Ctrl+1", "Fit width  Ctrl+1"),
                        when_open(Message::Fit(Fit::Width)),
                        doc.is_some() && app.viewer.fit() == Fit::Width,
                    ))
                    .push(tool(
                        app,
                        ToolbarControl::FitPage,
                        Icon::FitPage,
                        lang.pick("适合页面  Ctrl+2", "Fit page  Ctrl+2"),
                        when_open(Message::Fit(Fit::Page)),
                        doc.is_some() && app.viewer.fit() == Fit::Page,
                    ));
            }
        }
        ViewMode::Organizer => {
            let readout = format!(
                "{:.0}%",
                (app.organizer.track / organizer::DEFAULT_TRACK) * 100.0
            );
            if show_slider {
                let grid_slider = slider(
                    organizer::MIN_TRACK..=organizer::MAX_TRACK,
                    app.organizer.track,
                    Message::GridSize,
                )
                .step(10.0_f32)
                .width(SLIDER_WIDTH)
                .height(24)
                .style(move |_, status| slider_style(palette, status));

                tools = tools.push(labeled_slider(
                    app,
                    ToolbarControl::Grid,
                    readout,
                    Message::GridSize(organizer::DEFAULT_TRACK),
                    lang.pick("重置网格大小  Ctrl+0", "Reset grid size  Ctrl+0"),
                    grid_slider.into(),
                ));
            } else {
                tools = tools.push(compact_readout(
                    app,
                    ToolbarControl::Grid,
                    readout,
                    Message::GridSize(organizer::DEFAULT_TRACK),
                    lang.pick("重置网格大小  Ctrl+0", "Reset grid size  Ctrl+0"),
                ));
            }
        }
    }

    tools = tools.push(divider(palette));

    if level != CenterLevel::NoEdit {
        if mode == ViewMode::Organizer {
            let selection = lang.selected_pages(app.organizer.selected.len());
            tools = tools.push(
                container(text(selection).size(11).color(palette.muted))
                    .width(72)
                    .center_y(theme::CONTROL),
            );
        }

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
                ToolbarControl::Extract,
                Icon::Extract,
                lang.pick("提取页面", "Extract pages"),
                (editable && has_target).then_some(Message::Extract),
                false,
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
        lang.pick("标注工具栏", "Annotation tools"),
        (doc.is_some() && mode == ViewMode::Reader)
            .then_some(Message::Annotation(AnnotationMessage::ToggleMode)),
        doc.is_some() && mode == ViewMode::Reader && app.annotation.mode_open,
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
        message: |app| app.viewer.document().is_some().then_some(Message::Find),
    },
    ActionItem {
        control: ToolbarControl::Print,
        icon: Icon::Print,
        label_zh: "打印",
        label_en: "Print",
        message: |app| app.viewer.document().is_some().then_some(Message::Print),
    },
    ActionItem {
        control: ToolbarControl::Compress,
        icon: Icon::Compress,
        label_zh: "压缩",
        label_en: "Compress",
        message: |app| {
            (app.viewer.document().is_some() && app.opening.is_none() && !app.document_busy())
                .then_some(Message::Compact)
        },
    },
    ActionItem {
        control: ToolbarControl::Export,
        icon: Icon::Export,
        label_zh: "导出",
        label_en: "Export",
        message: |app| app.viewer.document().is_some().then_some(Message::Export),
    },
    ActionItem {
        control: ToolbarControl::Theme,
        icon: Icon::Settings,
        label_zh: "设置",
        label_en: "Settings",
        message: |_| Some(Message::ShowSettings),
    },
];

pub(super) fn action_tools(app: &App) -> Element<'_, Message> {
    let lang = app.language;
    let mut items = row![].spacing(TOOL_GAP).align_y(Center);
    for item in ACTION_ITEMS {
        items = items.push(tool(
            app,
            item.control,
            item.icon,
            lang.pick(item.label_zh, item.label_en),
            (item.message)(app),
            false,
        ));
    }
    items.width(Length::Shrink).into()
}

/// Action-tool drop priority when the Windows top bar narrows:
/// drop Compress -> Export -> Print -> Search -> Settings, keeping
/// Minimize / Maximize / Close visible at all widths.
pub(super) fn action_visible_at(control: ToolbarControl, kept_count: usize) -> bool {
    let min_count = match control {
        ToolbarControl::Theme => 1,    // Settings stays longest
        ToolbarControl::Search => 2,   // Find
        ToolbarControl::Print => 3,    // Print
        ToolbarControl::Export => 4,   // Export
        ToolbarControl::Compress => 5, // Compress drops first
        _ => 1,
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

pub(super) fn action_capsule_limited(app: &App, kept_actions: usize) -> Element<'_, Message> {
    if kept_actions == 0 {
        return window_controls(app);
    }
    let palette = app.palette;
    let lang = app.language;
    let mut items = row![].spacing(TOOL_GAP).align_y(Center);
    for item in ACTION_ITEMS {
        if action_visible_at(item.control, kept_actions) {
            items = items.push(tool(
                app,
                item.control,
                item.icon,
                lang.pick(item.label_zh, item.label_en),
                (item.message)(app),
                false,
            ));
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
) -> Element<'a, Message> {
    let palette = app.palette;
    let hover = app.toolbar_hover(control);
    let label = button(
        container(
            text(readout)
                .size(11)
                .color(palette.muted)
                .wrapping(text::Wrapping::None),
        )
        .width(SLIDER_LABEL_WIDTH)
        .center_y(theme::CONTROL)
        .align_x(Center),
    )
    .padding(0)
    .on_press(reset)
    .style(move |_, status| theme::ghost_button_motion(palette, status, false, hover));

    tooltip(
        hover_area(block_window_drag(label), control),
        crate::ui::hint(palette, tip),
        tooltip::Position::Bottom,
    )
    .gap(8)
    .delay(Duration::from_millis(450))
    .into()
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

    tooltip(
        hover_area(button, control),
        crate::ui::hint(palette, label),
        tooltip::Position::Bottom,
    )
    .gap(8)
    .delay(Duration::from_millis(450))
    .into()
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
) -> Element<'a, Message> {
    let palette = app.palette;
    let hover = app.toolbar_hover(control);
    let value = button(
        container(
            text(label)
                .size(theme::TEXT_SMALL)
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
        slider,
    ]
    .spacing(4)
    .align_y(Center)
    .into();

    hover_area(group, control)
}

pub(super) fn slider_style(palette: Palette, status: slider::Status) -> slider::Style {
    let radius = match status {
        slider::Status::Active => theme::SLIDER_HANDLE_RADIUS,
        slider::Status::Hovered => theme::SLIDER_HANDLE_RADIUS * 1.14,
        slider::Status::Dragged => theme::SLIDER_HANDLE_RADIUS * 1.26,
    };
    slider::Style {
        rail: slider::Rail {
            backgrounds: (
                Color {
                    a: if palette.is_dark { 0.24 } else { 0.18 },
                    ..palette.text
                }
                .into(),
                palette.accent.into(),
            ),
            width: 3.0,
            border: iced::border::rounded(1.5),
        },
        handle: slider::Handle {
            shape: slider::HandleShape::Circle { radius },
            background: palette.accent.into(),
            border_width: if status == slider::Status::Dragged {
                1.5
            } else {
                0.0
            },
            border_color: if status == slider::Status::Dragged {
                Color {
                    a: 0.35,
                    ..palette.on_accent
                }
            } else {
                Color::TRANSPARENT
            },
        },
    }
}
