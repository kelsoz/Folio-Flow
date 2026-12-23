//! macOS Preview-inspired top chrome layout.
//!
//! Left: native traffic-light zone + outline/sidebar controls anchored cleanly
//! inside the top of the floating inset sidebar card when open, and staying
//! aligned at top-left when collapsed.
//! Middle-left: two-line document title and page-count subtitle hugging the
//! sidebar card's right edge.
//! Right: two right-aligned full-pill floating toolbars (reading/edit tools +
//! document actions/settings).

use iced::widget::{button, column, container, row, space, text, tooltip};
use iced::{Center, Element, Fill, Length, Padding};

use crate::app::{App, Message};
use crate::ui::icon::Icon;
use crate::ui::theme::{self, Palette};

use super::{
    CenterLevel, MAC_CAPSULE_PADDING, action_tools, capsule, drag_area, drag_space, read_tools_at,
    read_tools_width_at,
};

const CENTER_LEVELS: [CenterLevel; 5] = [
    CenterLevel::Full,
    CenterLevel::NoFit,
    CenterLevel::NoSlider,
    CenterLevel::NoEdit,
    CenterLevel::AnchorsOnly,
];

const COLLAPSED_LEFT_WIDTH: f32 = 114.0;
const TRAFFIC_LIGHTS_WIDTH: f32 = 62.0;
const CAPSULE_GAP: f32 = 8.0;
const MIN_TITLE_WIDTH: f32 = 156.0;
const MAC_ACTION_WIDTH: f32 = 172.0;
const TITLE_BUTTON_PAD_X: f32 = 8.0;

/// Horizontal anchor (`x`) of the document title area in macOS chrome so the
/// non-macOS file menu opens directly beneath the clickable document title.
pub(crate) fn title_left(app: &App, width: f32) -> f32 {
    let edge = app.top_chrome_layout_at(width).top_edge;
    let sidebar_progress = app.motion.sidebar.value.clamp(0.0, 1.0);
    let sidebar_width = theme::effective_sidebar_width(width, app.sidebar.width);
    let left_width =
        COLLAPSED_LEFT_WIDTH + (sidebar_width - COLLAPSED_LEFT_WIDTH) * sidebar_progress;
    edge + left_width + theme::MAC_SIDEBAR_GAP
}

pub(super) fn view(app: &App, width: f32) -> Element<'_, Message> {
    let palette = app.palette;
    let lang = app.language;
    let layout = app.top_chrome_layout_at(width);
    let edge = layout.top_edge;
    let bar_height = layout.chrome_box_height();
    let capsule_height = layout.primary_height;

    let sidebar_progress = app.motion.sidebar.value.clamp(0.0, 1.0);
    let sidebar_width = theme::effective_sidebar_width(width, app.sidebar.width);
    let left_width =
        COLLAPSED_LEFT_WIDTH + (sidebar_width - COLLAPSED_LEFT_WIDTH) * sidebar_progress;

    let sidebar_toggle = header_icon_button(
        palette,
        Icon::Sidebar,
        lang.pick("侧栏  ⌘B", "Sidebar  ⌘B"),
        app.tab
            .viewer
            .document()
            .is_some()
            .then_some(Message::ToolbarClick(crate::app::ToolbarControl::Sidebar)),
        false,
    );

    let left_controls = row![traffic_lights(palette), space().width(Fill), sidebar_toggle]
        .align_y(Center)
        .width(Fill);

    let left_cluster = container(left_controls)
        .width(left_width)
        .height(capsule_height)
        .padding(Padding {
            top: 0.0,
            right: 8.0,
            bottom: 0.0,
            left: 10.0,
        })
        .align_y(Center);

    let title_left_pad = if cfg!(target_os = "macos") {
        theme::MAC_SIDEBAR_GAP + 6.0
    } else {
        theme::MAC_SIDEBAR_GAP
    };
    let max_read_width = (width
        - edge
        - left_width
        - MIN_TITLE_WIDTH
        - MAC_ACTION_WIDTH
        - CAPSULE_GAP
        - edge
        - 24.0)
        .max(40.0);
    let read_level = CENTER_LEVELS
        .into_iter()
        .find(|&level| {
            read_tools_width_at(app, false, false, level) + MAC_CAPSULE_PADDING * 2.0
                <= max_read_width
        })
        .unwrap_or(CenterLevel::AnchorsOnly);
    let actual_read_width =
        read_tools_width_at(app, false, false, read_level) + MAC_CAPSULE_PADDING * 2.0;
    let title_available_width = (width
        - edge
        - left_width
        - title_left_pad
        - 12.0
        - 8.0
        - actual_read_width
        - CAPSULE_GAP
        - MAC_ACTION_WIDTH
        - edge)
        .max(80.0);

    let title_block = container(document_header(app, title_available_width))
        .width(Fill)
        .height(capsule_height)
        .padding(Padding {
            top: 0.0,
            right: 12.0,
            bottom: 0.0,
            left: title_left_pad,
        })
        .align_y(Center)
        .clip(true);

    let read_capsule: Element<'_, Message> = capsule(
        read_tools_at(app, false, false, read_level),
        Length::Shrink,
        capsule_height,
        palette,
    );

    let actions_capsule = capsule(action_tools(app), Length::Shrink, capsule_height, palette);

    let right_capsules = container(
        row![read_capsule, actions_capsule]
            .spacing(CAPSULE_GAP)
            .align_y(Center),
    )
    .height(capsule_height)
    .padding(Padding {
        top: 0.0,
        right: edge,
        bottom: 0.0,
        left: 0.0,
    })
    .align_y(Center);

    let bar = container(
        row![
            space().width(edge),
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
        top: edge,
        right: 0.0,
        bottom: 0.0,
        left: 0.0,
    });

    drag_area(bar)
}

fn header_icon_button<'a>(
    palette: Palette,
    icon: Icon,
    label: &'a str,
    message: Option<Message>,
    highlighted: bool,
) -> Element<'a, Message> {
    let icon_color = match (&message, highlighted) {
        (None, _) => palette.faint,
        (_, true) => palette.text,
        _ => palette.muted,
    };

    crate::ui::tip(
        palette,
        super::block_window_drag(crate::ui::tactile::press_bounce(
            button(container(icon.view(15.0, icon_color)).center(28.0))
                .padding(0)
                .on_press_maybe(message)
                .style(move |_, status| theme::macos_sidebar_button(palette, status, highlighted)),
        )),
        label,
        tooltip::Position::Bottom,
    )
}

fn document_header(app: &App, available_width: f32) -> Element<'_, Message> {
    let palette = app.palette;
    let lang = app.language;
    let doc = app.tab.viewer.document();

    let title_text = match (doc, app.opening_path()) {
        (_, Some(path)) => {
            lang.opening_file(&path.file_name().unwrap_or_default().to_string_lossy())
        }
        (Some(doc), None) => doc
            .path
            .file_name()
            .map(|name| name.to_string_lossy().into_owned())
            .unwrap_or_else(|| doc.title.clone()),
        (None, None) => lang
            .pick("打开 PDF 或图片", "Open PDF or image")
            .to_string(),
    };

    let subtitle_text = match (doc, app.opening_path()) {
        (_, Some(_)) => lang.pick("正在加载…", "Loading…").to_string(),
        (Some(_), None) => {
            let current = app.current_page() + 1;
            let total = app.tab.viewer.page_count().max(1);
            let base = match lang {
                crate::i18n::Language::Zh => format!("第 {current} / {total} 页"),
                crate::i18n::Language::En => format!("Page {current} of {total}"),
            };
            if app.is_dirty() {
                format!("{base}{}", lang.pick(" — 已编辑", " — Edited"))
            } else {
                base
            }
        }
        (None, None) => {
            if cfg!(target_os = "macos") {
                lang.pick("拖入文件或按 ⌘O 打开", "Drop a PDF or press ⌘O")
                    .to_string()
            } else {
                lang.pick("点击打开文件或按 Ctrl+O", "Click for File menu or Ctrl+O")
                    .to_string()
            }
        }
    };

    let title_color = if doc.is_some() {
        palette.text
    } else {
        palette.muted
    };
    let text_max_width = if cfg!(target_os = "macos") {
        available_width
    } else {
        (available_width - TITLE_BUTTON_PAD_X * 2.0).max(40.0)
    };
    let title_overflows =
        crate::ui::surface::text_overflows(&title_text, text_max_width, theme::TEXT_CHROME);
    let title_line: Element<'_, Message> = if title_overflows {
        container(crate::ui::surface::fade_text(
            title_text,
            crate::ui::font(),
            theme::TEXT_CHROME,
            title_color,
            palette.canvas,
            text_max_width,
            0.0,
            false,
            iced::border::Radius::default(),
        ))
        .width(Length::Fixed(text_max_width))
        .height(18.0)
        .into()
    } else {
        container(
            text(title_text)
                .font(crate::ui::font())
                .size(theme::TEXT_CHROME)
                .color(title_color)
                .wrapping(text::Wrapping::None),
        )
        .height(18.0)
        .align_y(Center)
        .into()
    };

    let labels = column![
        title_line,
        text(subtitle_text)
            .size(theme::TEXT_CAPTION)
            .color(palette.muted)
            .wrapping(text::Wrapping::None),
    ]
    .spacing(1)
    .max_width(text_max_width);

    #[cfg(target_os = "macos")]
    {
        if app.sibling_windows
            && doc.is_some()
            && let Some(slot) = app.tab_slots.iter().find(|slot| !slot.closing)
            && app.tab_slots.len() == 1
        {
            return super::block_window_drag(
                iced::widget::mouse_area(labels)
                    .on_press(Message::Tabs(crate::ui::tabs::Message::Press(slot.id)))
                    .interaction(iced::mouse::Interaction::Pointer),
            );
        }
        labels.into()
    }

    #[cfg(not(target_os = "macos"))]
    {
        let active = app.more_open;
        let trigger = super::block_window_drag(crate::ui::tactile::press_bounce(
            button(labels)
                .padding([3.0, TITLE_BUTTON_PAD_X])
                .on_press(Message::ToggleMore)
                .style(move |_, status| {
                    let bg = match status {
                        button::Status::Pressed => Some(palette.pressed),
                        button::Status::Hovered => Some(palette.hover),
                        _ if active => Some(palette.hover),
                        _ => None,
                    };
                    button::Style {
                        background: bg.map(Into::into),
                        text_color: palette.text,
                        border: iced::Border {
                            radius: iced::border::radius(palette.radii().row),
                            ..iced::Border::default()
                        },
                        ..button::Style::default()
                    }
                }),
        ));
        crate::ui::tip(
            palette,
            trigger,
            lang.pick("文件菜单", "File menu"),
            tooltip::Position::Bottom,
        )
    }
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

        let dot = |rgb: u32, glyph: Icon, glyph_color: Color, action: WindowAction| {
            let color = Color {
                r: ((rgb >> 16) & 0xff) as f32 / 255.0,
                g: ((rgb >> 8) & 0xff) as f32 / 255.0,
                b: (rgb & 0xff) as f32 / 255.0,
                a: 1.0,
            };
            super::block_window_drag(
                button(container(glyph.view(12.0, glyph_color)).center(12.0))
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
                    }),
            )
        };

        container(
            row![
                dot(
                    0xff5f57,
                    Icon::MacClose,
                    Color::from_rgba(0.30, 0.0, 0.0, 0.68),
                    WindowAction::Close,
                ),
                dot(
                    0xfebc2e,
                    Icon::MacMinimize,
                    Color::from_rgba(0.45, 0.24, 0.0, 0.72),
                    WindowAction::Minimize,
                ),
                dot(
                    0x28c840,
                    Icon::MacMaximize,
                    Color::from_rgba(0.0, 0.30, 0.0, 0.72),
                    WindowAction::Maximize,
                ),
            ]
            .spacing(8)
            .align_y(Center),
        )
        .width(TRAFFIC_LIGHTS_WIDTH)
        .align_y(Center)
        .into()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app::{App, Options};

    #[test]
    fn macos_read_tools_collapse_monotonically_without_partial_clipping() {
        let (app, _) = App::boot(Options::default());
        let widths: Vec<f32> = CENTER_LEVELS
            .iter()
            .map(|&level| read_tools_width_at(&app, false, false, level))
            .collect();
        for pair in widths.windows(2) {
            assert!(
                pair[0] >= pair[1],
                "expected non-increasing capsule widths across collapse levels, got {widths:?}"
            );
        }
        assert!(
            widths.first().unwrap() > widths.last().unwrap(),
            "expected Full level to be wider than AnchorsOnly, got {widths:?}"
        );
    }
}
