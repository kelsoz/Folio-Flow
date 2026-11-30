//! macOS Preview-inspired top chrome layout.
//!
//! Left: native traffic-light zone + sidebar toggle (anchored over the docked
//! full-height sidebar when open, staying fixed at top-left when collapsed).
//! Middle-left: two-line document title and page-count subtitle hugging the
//! sidebar's right edge.
//! Right: two right-aligned full-pill floating toolbars (reading/edit tools +
//! document actions/settings).

use iced::widget::{column, container, row, scrollable, space, text};
use iced::{Center, Element, Fill, Length, Padding};

use crate::app::{App, Message, ToolbarControl};
use crate::ui::icon::Icon;
use crate::ui::theme::{self, Palette};

use super::{
    CAPSULE_PADDING_X, CAPSULE_PADDING_Y, action_tools, capsule, capsule_scroller, drag_area,
    drag_space, read_tools, read_tools_content_width, tool,
};

const COLLAPSED_LEFT_WIDTH: f32 = 122.0;
const TRAFFIC_LIGHTS_WIDTH: f32 = 76.0;
const CAPSULE_GAP: f32 = 8.0;
const MIN_TITLE_WIDTH: f32 = 160.0;
const MAC_ACTION_WIDTH: f32 = 184.0;

pub(super) fn view(app: &App, width: f32) -> Element<'_, Message> {
    let palette = app.palette;
    let lang = app.language;
    let top_edge = theme::EDGE;
    let bar_height = theme::MAC_TITLEBAR_HEIGHT;
    let capsule_height = theme::MAC_CHROME_HEIGHT;
    let right_edge = theme::MAC_EDGE;

    let sidebar_progress = app.motion.sidebar.value.clamp(0.0, 1.0);
    let sidebar_width = theme::effective_sidebar_width(width, app.sidebar.width);
    let left_width =
        COLLAPSED_LEFT_WIDTH + (sidebar_width - COLLAPSED_LEFT_WIDTH) * sidebar_progress;

    let sidebar_toggle = tool(
        app,
        ToolbarControl::Sidebar,
        Icon::Sidebar,
        lang.pick("侧栏  ⌘B", "Sidebar  ⌘B"),
        Some(Message::ToggleSidebar),
        app.sidebar.open,
    );

    let left_cluster = container(
        row![traffic_lights(palette), space().width(Fill), sidebar_toggle]
            .align_y(Center)
            .width(Fill),
    )
    .width(left_width)
    .height(capsule_height)
    .padding(Padding {
        top: 0.0,
        right: 12.0,
        bottom: 0.0,
        left: 14.0,
    })
    .align_y(Center);

    let title_block = container(document_header(app))
        .width(Fill)
        .height(capsule_height)
        .padding(Padding {
            top: 0.0,
            right: 12.0,
            bottom: 0.0,
            left: 16.0,
        })
        .align_y(Center)
        .clip(true);

    let ideal_read_width = read_tools_content_width(app, false, false) + CAPSULE_PADDING_X * 2.0;
    let max_read_width =
        (width - left_width - MIN_TITLE_WIDTH - MAC_ACTION_WIDTH - CAPSULE_GAP - right_edge - 24.0)
            .max(120.0);

    let read_capsule: Element<'_, Message> = if ideal_read_width <= max_read_width {
        capsule(
            read_tools(app, false, false),
            Length::Shrink,
            capsule_height,
            palette,
        )
    } else {
        let inner_height = (capsule_height - CAPSULE_PADDING_Y * 2.0).max(1.0);
        let tools = container(read_tools(app, false, false))
            .width((max_read_width - CAPSULE_PADDING_X * 2.0).max(1.0))
            .height(inner_height)
            .align_y(Center);
        let scroll = scrollable(tools)
            .direction(scrollable::Direction::Horizontal(
                scrollable::Scrollbar::hidden(),
            ))
            .width(Fill)
            .height(inner_height)
            .style(move |_, status| capsule_scroller(palette, status));
        capsule(scroll, max_read_width, capsule_height, palette)
    };

    let actions_capsule = capsule(
        action_tools(app, false),
        Length::Shrink,
        capsule_height,
        palette,
    );

    let right_capsules = container(
        row![read_capsule, actions_capsule]
            .spacing(CAPSULE_GAP)
            .align_y(Center),
    )
    .height(capsule_height)
    .padding(Padding {
        top: 0.0,
        right: right_edge,
        bottom: 0.0,
        left: 0.0,
    })
    .align_y(Center);

    let bar = container(
        row![
            left_cluster,
            title_block,
            drag_space(Length::Fixed(8.0), capsule_height),
            right_capsules,
        ]
        .align_y(Center)
        .width(Fill)
        .height(capsule_height),
    )
    .width(Fill)
    .height(bar_height)
    .padding(Padding {
        top: top_edge,
        right: 0.0,
        bottom: 0.0,
        left: 0.0,
    });

    drag_area(bar)
}

fn document_header(app: &App) -> Element<'_, Message> {
    let palette = app.palette;
    let lang = app.language;
    let doc = app.viewer.document();

    let title_text = match (doc, app.opening_path()) {
        (_, Some(path)) => {
            lang.opening_file(&path.file_name().unwrap_or_default().to_string_lossy())
        }
        (Some(doc), None) => doc
            .path
            .file_name()
            .map(|name| name.to_string_lossy().into_owned())
            .unwrap_or_else(|| doc.title.clone()),
        (None, None) => lang.pick("打开 PDF", "Open PDF").to_string(),
    };

    let subtitle_text = match (doc, app.opening_path()) {
        (_, Some(_)) => lang.pick("正在加载…", "Loading…").to_string(),
        (Some(_), None) => {
            let current = app.current_page() + 1;
            let total = app.viewer.page_count().max(1);
            let base = match lang {
                crate::i18n::Language::Zh => format!("第 {current} / {total} 页"),
                crate::i18n::Language::En => format!("Page {current} of {total}"),
            };
            if app.edits.dirty() {
                format!("{base}{}", lang.pick(" — 已编辑", " — Edited"))
            } else {
                base
            }
        }
        (None, None) => lang
            .pick("拖入文件或按 ⌘O 打开", "Drop a PDF or press ⌘O")
            .to_string(),
    };

    column![
        text(title_text)
            .size(theme::TEXT)
            .font(crate::ui::strong())
            .color(if doc.is_some() {
                palette.text
            } else {
                palette.muted
            })
            .wrapping(text::Wrapping::None),
        text(subtitle_text)
            .size(11)
            .color(palette.muted)
            .wrapping(text::Wrapping::None),
    ]
    .spacing(1)
    .into()
}

/// Reserves space for native AppKit traffic lights on macOS, or renders
/// interactive preview dots when testing `--chrome mac` on other platforms.
fn traffic_lights(_palette: Palette) -> Element<'static, Message> {
    #[cfg(target_os = "macos")]
    {
        space().width(TRAFFIC_LIGHTS_WIDTH).height(12).into()
    }

    #[cfg(not(target_os = "macos"))]
    {
        use iced::widget::button;
        use iced::{Border, Color, border};

        use crate::app::WindowAction;

        let dot = |rgb: u32, action: WindowAction| {
            let color = Color {
                r: ((rgb >> 16) & 0xff) as f32 / 255.0,
                g: ((rgb >> 8) & 0xff) as f32 / 255.0,
                b: (rgb & 0xff) as f32 / 255.0,
                a: 1.0,
            };
            button(space().width(12).height(12))
                .width(12)
                .height(12)
                .padding(0)
                .on_press(Message::WindowAction(action))
                .style(move |_, status| button::Style {
                    background: Some(
                        match status {
                            button::Status::Hovered | button::Status::Pressed => Color {
                                r: (color.r * 0.88).clamp(0.0, 1.0),
                                g: (color.g * 0.88).clamp(0.0, 1.0),
                                b: (color.b * 0.88).clamp(0.0, 1.0),
                                a: 1.0,
                            },
                            _ => color,
                        }
                        .into(),
                    ),
                    border: Border {
                        color: Color::from_rgba(0.0, 0.0, 0.0, 0.18),
                        width: 0.5,
                        radius: border::radius(6.0),
                    },
                    ..button::Style::default()
                })
        };

        container(
            row![
                dot(0xff5f57, WindowAction::Close),
                dot(0xfebc2e, WindowAction::Minimize),
                dot(0x28c840, WindowAction::Maximize),
            ]
            .spacing(8)
            .align_y(Center),
        )
        .width(TRAFFIC_LIGHTS_WIDTH)
        .align_y(Center)
        .into()
    }
}
