//! Floating vertical annotation toolbar and context-aware property popover.
//!
//! Both surfaces are generated declaratively from [`TOOL_REGISTRY`] and
//! [`ToolCapabilities`], keeping future tool additions localized to `tool.rs`.

use std::time::Duration;

use iced::advanced::layout::{self, Layout};
use iced::advanced::renderer::{self, Renderer as _};
use iced::advanced::widget::{Operation, Tree, Widget};
use iced::advanced::{Clipboard, Shell, mouse};
use iced::keyboard;
use iced::widget::{
    button, column, container, mouse_area, row, slider, space, text, text_editor, toggler, tooltip,
};
use iced::{
    Border, Center, Color, Element, Event, Fill, Length, Padding, Point, Rectangle, Size, Vector,
    border,
};

use crate::app::{App, Message, ViewMode};
use crate::ui::icon::Icon;
use crate::ui::theme::{self, Palette};

use super::bubble::BubblePalette;
use super::color::{self, ColorTarget, rgba_to_color, rgba_with_opacity};
use super::interaction::TextEditTarget;
use super::model::measure_text_px;
use super::state::{AnnotationMessage, AnnotationState};
use super::tool::{TOOL_REGISTRY, ToolCapabilities, ToolDescriptor, ToolId};

const RAIL_WIDTH: f32 = 44.0;
const RAIL_PAD_X: f32 = 6.0;
const RAIL_PAD_Y: f32 = 7.0;
const TOOL_BUTTON_SIZE: f32 = 32.0;
const POPOVER_WIDTH: f32 = 204.0;
const POPOVER_GAP: f32 = 10.0;
const SHADOW_CLEARANCE: f32 = 28.0;

/// Mounts the transparent native-IME multiline text editor directly over the
/// page at the active text/bubble annotation's exact coordinates.
pub fn text_editor_overlay<'a>(app: &'a App, size: Size) -> Option<Element<'a, Message>> {
    if app.immersive || app.presenting() || app.view_mode != ViewMode::Reader {
        return None;
    }
    let edit = app.annotation.active_text_edit()?;
    let (pos, area_size, font_px) = app.annotation_text_overlay_layout(size)?;
    let lang = app.language;
    let is_bubble = matches!(edit.target, TextEditTarget::Bubble { .. });
    let palette = app.palette;
    let font_px = font_px.clamp(8.0, 72.0);
    let pad = if is_bubble { 0.0 } else { 2.0 };

    let (text_color, placeholder_color, border) = if is_bubble {
        let bp = BubblePalette::from_style(edit.style);
        (bp.text, Color { a: 0.45, ..bp.text }, Border::default())
    } else {
        (
            rgba_with_opacity(edit.style.color, edit.style.opacity),
            Color {
                a: 0.48,
                ..palette.muted
            },
            Border {
                color: Color::from_rgb(0.149, 0.502, 0.922),
                width: 1.0,
                radius: border::radius(2.0),
            },
        )
    };

    let (editor_width, editor_height, wrapping) = match area_size {
        Some(box_size) => (
            box_size.width.max(font_px) + pad * 2.0,
            Length::Fixed(box_size.height.max(font_px * 1.4) + pad * 2.0),
            if is_bubble && matches!(edit.kind, super::model::TextKind::Point) {
                text::Wrapping::None
            } else {
                text::Wrapping::WordOrGlyph
            },
        ),
        None => {
            let measured = measure_text_px(
                &edit.content.text(),
                font_px,
                f32::INFINITY,
                edit.style.line_height,
                edit.style.paragraph_spacing,
            );
            let max_w = (size.width - pos.x - 16.0).max(96.0);
            let inner_w = (measured.width + font_px * 1.5).clamp(96.0, max_w);
            (inner_w + pad * 2.0, Length::Shrink, text::Wrapping::None)
        }
    };

    let left = (pos.x - pad).clamp(4.0, (size.width - editor_width - 4.0).max(4.0));
    let top = (pos.y - pad).clamp(4.0, (size.height - font_px * 1.5 - 8.0).max(4.0));
    let placeholder = if is_bubble {
        lang.pick(
            "输入气泡内容（[标签]  [[重点]]）",
            "Type bubble ([tag]  [[bold]])",
        )
    } else if area_size.is_some() {
        lang.pick(
            "输入区域文字（Ctrl+Enter 确认）",
            "Type area text (Ctrl+Enter to finish)",
        )
    } else {
        lang.pick(
            "输入文字（Enter 换行，Ctrl+Enter 确认）",
            "Type text (Enter newline, Ctrl+Enter finish)",
        )
    };
    let line_height = if is_bubble {
        1.4
    } else {
        edit.style.line_height.max(1.0)
    };

    let field = text_editor(&edit.content)
        .id(AnnotationState::TEXT_FIELD)
        .placeholder(placeholder)
        .on_action(|action| Message::Annotation(AnnotationMessage::TextEditAction(action)))
        .key_binding(|key_press| {
            if key_press.modifiers.command()
                && matches!(
                    key_press.key.as_ref(),
                    keyboard::Key::Named(keyboard::key::Named::Enter)
                )
            {
                return Some(text_editor::Binding::Custom(Message::Annotation(
                    AnnotationMessage::TextEditSubmit,
                )));
            }
            text_editor::Binding::from_key_press(key_press)
        })
        .size(font_px)
        .line_height(text::LineHeight::Relative(line_height))
        .font(crate::ui::font())
        .wrapping(wrapping)
        .padding(pad)
        .width(editor_width)
        .height(editor_height)
        .style(move |_, _| text_editor::Style {
            background: Color::TRANSPARENT.into(),
            border,
            placeholder: placeholder_color,
            value: text_color,
            selection: palette.selection,
        });

    let wrapped =
        mouse_area(field).on_press(Message::Annotation(AnnotationMessage::SurfaceCaptured));

    Some(
        container(wrapped)
            .width(Fill)
            .height(Fill)
            .align_x(iced::Left)
            .align_y(iced::Top)
            .padding(Padding {
                top,
                left,
                right: 0.0,
                bottom: 0.0,
            })
            .into(),
    )
}

/// Renders the right-hand vertical annotation rail and (when applicable) its
/// adjacent compact property popover.
pub fn view<'a>(
    app: &'a App,
    size: Size,
    top_layout: theme::TopChromeLayout,
) -> Option<Element<'a, Message>> {
    let progress = app.motion.annotation.value.clamp(0.0, 1.0);
    if app.immersive
        || app.presenting()
        || app.view_mode != ViewMode::Reader
        || app.viewer.document().is_none()
        || (!app.annotation.mode_open && progress <= 0.001)
    {
        return None;
    }

    let edge = theme::edge_for(app.chrome_style, size.width);
    let right_inset =
        app.reader_insets_at(size.width).right + crate::ui::viewer::FIT_WIDTH_RIGHT_INSET;
    let show_popover = app.annotation.active_tool_has_properties();
    let cluster_width = if show_popover {
        POPOVER_WIDTH + POPOVER_GAP + RAIL_WIDTH
    } else {
        RAIL_WIDTH
    };
    let offset_x = (1.0 - progress) * (cluster_width + right_inset + SHADOW_CLEARANCE);

    let mut cluster = row![].spacing(POPOVER_GAP).align_y(Center);
    if show_popover {
        cluster = cluster.push(property_popover(app));
    }
    cluster = cluster.push(tool_rail(app));

    let translated = Element::new(SlideTranslate {
        content: cluster.into(),
        offset_x,
    });

    let overlay = container(translated)
        .width(Fill)
        .height(Fill)
        .align_x(iced::Right)
        .align_y(Center)
        .padding(Padding {
            top: top_layout.content_top,
            right: right_inset,
            bottom: edge,
            left: edge,
        });

    Some(overlay.into())
}

struct SlideTranslate<'a> {
    content: Element<'a, Message>,
    offset_x: f32,
}

impl SlideTranslate<'_> {
    fn shift_cursor(&self, cursor: mouse::Cursor) -> mouse::Cursor {
        match cursor {
            mouse::Cursor::Available(point) => {
                mouse::Cursor::Available(Point::new(point.x - self.offset_x, point.y))
            }
            mouse::Cursor::Levitating(point) => {
                mouse::Cursor::Levitating(Point::new(point.x - self.offset_x, point.y))
            }
            mouse::Cursor::Unavailable => mouse::Cursor::Unavailable,
        }
    }
}

impl Widget<Message, iced::Theme, iced::Renderer> for SlideTranslate<'_> {
    fn children(&self) -> Vec<Tree> {
        vec![Tree::new(&self.content)]
    }

    fn diff(&self, tree: &mut Tree) {
        tree.diff_children(std::slice::from_ref(&self.content));
    }

    fn size(&self) -> Size<Length> {
        self.content.as_widget().size()
    }

    fn layout(
        &mut self,
        tree: &mut Tree,
        renderer: &iced::Renderer,
        limits: &layout::Limits,
    ) -> layout::Node {
        self.content
            .as_widget_mut()
            .layout(&mut tree.children[0], renderer, limits)
    }

    fn operate(
        &mut self,
        tree: &mut Tree,
        layout: Layout<'_>,
        renderer: &iced::Renderer,
        operation: &mut dyn Operation,
    ) {
        self.content
            .as_widget_mut()
            .operate(&mut tree.children[0], layout, renderer, operation);
    }

    fn update(
        &mut self,
        tree: &mut Tree,
        event: &Event,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        renderer: &iced::Renderer,
        clipboard: &mut dyn Clipboard,
        shell: &mut Shell<'_, Message>,
        viewport: &Rectangle,
    ) {
        let shifted_cursor = self.shift_cursor(cursor);
        let shifted_viewport = Rectangle {
            x: viewport.x - self.offset_x,
            ..*viewport
        };
        self.content.as_widget_mut().update(
            &mut tree.children[0],
            event,
            layout,
            shifted_cursor,
            renderer,
            clipboard,
            shell,
            &shifted_viewport,
        );
    }

    fn mouse_interaction(
        &self,
        tree: &Tree,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        viewport: &Rectangle,
        renderer: &iced::Renderer,
    ) -> mouse::Interaction {
        let shifted_viewport = Rectangle {
            x: viewport.x - self.offset_x,
            ..*viewport
        };
        self.content.as_widget().mouse_interaction(
            &tree.children[0],
            layout,
            self.shift_cursor(cursor),
            &shifted_viewport,
            renderer,
        )
    }

    fn draw(
        &self,
        tree: &Tree,
        renderer: &mut iced::Renderer,
        theme: &iced::Theme,
        style: &renderer::Style,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        viewport: &Rectangle,
    ) {
        let shifted_cursor = self.shift_cursor(cursor);
        let shifted_viewport = Rectangle {
            x: viewport.x - self.offset_x,
            ..*viewport
        };
        renderer.with_translation(Vector::new(self.offset_x, 0.0), |renderer| {
            self.content.as_widget().draw(
                &tree.children[0],
                renderer,
                theme,
                style,
                layout,
                shifted_cursor,
                &shifted_viewport,
            );
        });
    }

    fn overlay<'b>(
        &'b mut self,
        tree: &'b mut Tree,
        layout: Layout<'b>,
        renderer: &iced::Renderer,
        viewport: &Rectangle,
        translation: Vector,
    ) -> Option<iced::advanced::overlay::Element<'b, Message, iced::Theme, iced::Renderer>> {
        self.content.as_widget_mut().overlay(
            &mut tree.children[0],
            layout,
            renderer,
            viewport,
            translation + Vector::new(self.offset_x, 0.0),
        )
    }
}

fn tool_rail<'a>(app: &'a App) -> Element<'a, Message> {
    let palette = app.palette;
    let lang = app.language;
    let active_tool = app.annotation.active_tool;

    let mut items = column![].spacing(3).align_x(Center);
    let mut previous_group = None;

    for descriptor in TOOL_REGISTRY {
        if previous_group.is_some_and(|group| group != descriptor.group) {
            items = items.push(rail_divider(palette));
        }
        previous_group = Some(descriptor.group);

        items = items.push(rail_tool_button(
            palette,
            lang,
            descriptor,
            descriptor.is_ready() && active_tool == descriptor.id,
        ));
    }

    items = items.push(rail_divider(palette));
    items = items.push(visibility_button(app));

    let capsule = container(items)
        .width(RAIL_WIDTH)
        .padding([RAIL_PAD_Y, RAIL_PAD_X])
        .align_x(Center)
        .style(move |_| theme::capsule(palette));

    mouse_area(capsule)
        .on_press(Message::Annotation(AnnotationMessage::SurfaceCaptured))
        .into()
}

fn rail_tool_button<'a>(
    palette: Palette,
    lang: crate::i18n::Language,
    descriptor: &'static ToolDescriptor,
    active: bool,
) -> Element<'a, Message> {
    let ready = descriptor.is_ready();
    let icon_color = if !ready {
        palette.faint
    } else if active {
        palette.on_accent
    } else {
        palette.muted
    };

    let message = ready.then_some(Message::Annotation(AnnotationMessage::SelectTool(
        descriptor.id,
    )));

    let label = if ready {
        match descriptor.shortcut {
            Some(key) => format!("{}  {}", descriptor.label(lang), key.to_ascii_uppercase()),
            None => descriptor.label(lang).to_string(),
        }
    } else {
        format!(
            "{} · {}",
            descriptor.label(lang),
            lang.pick("即将推出", "Coming soon")
        )
    };

    let btn = button(container(descriptor.icon.view(16.0, icon_color)).center(TOOL_BUTTON_SIZE))
        .padding(0)
        .on_press_maybe(message)
        .style(move |_, status| theme::ghost_button(palette, status, active));

    tooltip(
        btn,
        crate::ui::hint(palette, label),
        tooltip::Position::Left,
    )
    .gap(10)
    .delay(Duration::from_millis(380))
    .into()
}

fn visibility_button<'a>(app: &'a App) -> Element<'a, Message> {
    let palette = app.palette;
    let lang = app.language;
    let visible = app.annotation.visible;
    let icon = if visible { Icon::Eye } else { Icon::EyeOff };
    let icon_color = if visible {
        palette.text
    } else {
        palette.danger
    };
    let label = if visible {
        lang.pick(
            "隐藏标注（同步影响放映与打印）",
            "Hide annotations (applies to presentation & print)",
        )
    } else {
        lang.pick(
            "显示标注（当前已隐藏）",
            "Show annotations (currently hidden)",
        )
    };

    let btn = button(container(icon.view(16.0, icon_color)).center(TOOL_BUTTON_SIZE))
        .padding(0)
        .on_press(Message::Annotation(AnnotationMessage::ToggleVisible))
        .style(move |_, status| theme::ghost_button(palette, status, false));

    tooltip(
        btn,
        crate::ui::hint(palette, label),
        tooltip::Position::Left,
    )
    .gap(10)
    .delay(Duration::from_millis(380))
    .into()
}

fn property_popover<'a>(app: &'a App) -> Element<'a, Message> {
    let palette = app.palette;
    let lang = app.language;
    let Some(descriptor) = app.annotation.property_descriptor() else {
        return space().width(0).height(0).into();
    };
    let capabilities: ToolCapabilities = descriptor.capabilities;
    let style = app.annotation.active_style();

    let preview_swatch = container(space().width(10).height(10)).style(move |_| {
        let mut color = rgba_to_color(style.color);
        color.a = style.opacity;
        let ring = if palette.is_dark {
            Color::from_rgba(1.0, 1.0, 1.0, 0.16)
        } else {
            Color::from_rgba(0.0, 0.0, 0.0, 0.14)
        };
        container::Style {
            background: Some(color.into()),
            border: Border {
                color: ring,
                width: 0.75,
                radius: border::radius(5.0),
            },
            ..container::Style::default()
        }
    });

    let can_delete = app.annotation.selected().is_some();
    let del_color = if can_delete {
        palette.danger
    } else {
        palette.faint
    };
    let del_btn = button(container(Icon::Delete.view(13.0, del_color)).center(22.0))
        .padding(0)
        .on_press_maybe(
            can_delete.then_some(Message::Annotation(AnnotationMessage::DeleteSelected)),
        )
        .style(move |_, status| theme::ghost_button(palette, status, false));

    let delete_control: Element<'_, Message> = if can_delete {
        tooltip(
            del_btn,
            crate::ui::hint(
                palette,
                lang.pick("删除标注  Delete", "Delete annotation  Delete"),
            ),
            tooltip::Position::Top,
        )
        .gap(6)
        .delay(Duration::from_millis(350))
        .into()
    } else {
        del_btn.into()
    };

    let header = row![
        text(descriptor.label(lang))
            .size(theme::TEXT_SMALL)
            .font(crate::ui::strong())
            .color(palette.text),
        space().width(Fill),
        preview_swatch,
        delete_control,
    ]
    .spacing(6)
    .align_y(Center);

    let mut content = column![header].spacing(10).width(Fill);

    if capabilities.color {
        content = content.push(color::swatch_picker(
            palette,
            style.color,
            &app.annotation.color_palette.recent,
            ColorTarget::Stroke,
        ));
    }

    if let Some((min, max)) = capabilities.stroke_width {
        let effective_min = if capabilities.fill && style.fill_enabled {
            0.0
        } else {
            min
        };
        let step = if max - effective_min > 20.0 { 1.0 } else { 0.5 };
        let value_text = if (style.stroke_width - style.stroke_width.round()).abs() < 0.05 {
            format!("{:.0} px", style.stroke_width)
        } else {
            format!("{:.1} px", style.stroke_width)
        };
        content = content.push(property_slider(
            palette,
            lang.pick("粗细", "Stroke"),
            value_text,
            effective_min..=max,
            style.stroke_width.clamp(effective_min, max),
            step,
            |v| Message::Annotation(AnnotationMessage::SetStrokeWidth(v)),
        ));
    }

    if let Some((min, max)) = capabilities.corner_radius {
        let value_text = format!("{:.0} px", style.corner_radius);
        content = content.push(property_slider(
            palette,
            lang.pick("圆角", "Radius"),
            value_text,
            min..=max,
            style.corner_radius,
            1.0,
            |v| Message::Annotation(AnnotationMessage::SetCornerRadius(v)),
        ));
    }

    if let Some((min, max)) = capabilities.font_size {
        let value_text = format!("{:.0} pt", style.font_size);
        content = content.push(property_slider(
            palette,
            lang.pick("字号", "Font size"),
            value_text,
            min..=max,
            style.font_size,
            1.0,
            |v| Message::Annotation(AnnotationMessage::SetFontSize(v)),
        ));
    }

    if capabilities.opacity {
        let percent = format!("{:.0}%", style.opacity * 100.0);
        content = content.push(property_slider(
            palette,
            lang.pick("不透明度", "Opacity"),
            percent,
            0.1..=1.0,
            style.opacity,
            0.02,
            |v| Message::Annotation(AnnotationMessage::SetOpacity(v)),
        ));
    }

    if capabilities.fill {
        let fill_header = row![
            text(lang.pick("填充", "Fill"))
                .size(11)
                .color(palette.muted),
            space().width(Fill),
            toggler(style.fill_enabled)
                .size(16)
                .on_toggle(|enabled| Message::Annotation(AnnotationMessage::ToggleFill(enabled)))
                .style(move |_, status| theme::toggle(palette, status)),
        ]
        .align_y(Center);

        content = content.push(fill_header);

        if style.fill_enabled {
            content = content.push(color::swatch_picker(
                palette,
                style.fill_color,
                &app.annotation.color_palette.recent,
                ColorTarget::Fill,
            ));
        }
    }

    if descriptor.id == ToolId::Bubble {
        content = content.push(
            text(lang.pick(
                "[标签] 柔和胶囊 · [[重点]] 反色",
                "[tag] soft pill · [[bold]] solid",
            ))
            .size(10.5)
            .color(palette.faint),
        );
    }

    let card = container(content)
        .width(POPOVER_WIDTH)
        .padding([12, 14])
        .style(move |_| theme::floating_card(palette));

    mouse_area(card)
        .on_press(Message::Annotation(AnnotationMessage::SurfaceCaptured))
        .into()
}

fn property_slider<'a>(
    palette: Palette,
    label: &'a str,
    value_label: String,
    range: std::ops::RangeInclusive<f32>,
    value: f32,
    step: f32,
    on_change: impl Fn(f32) -> Message + 'a,
) -> Element<'a, Message> {
    let header = row![
        text(label).size(11).color(palette.muted),
        space().width(Fill),
        text(value_label).size(11).color(palette.text),
    ]
    .align_y(Center);

    let control = slider(range, value, on_change)
        .step(step)
        .width(Fill)
        .height(18)
        .style(move |_, _| slider_style(palette));

    column![header, control].spacing(3).into()
}

fn rail_divider(palette: Palette) -> Element<'static, Message> {
    container(container(space().width(22).height(1)).style(move |_| theme::toolbar_divider(palette)))
        .padding([3, 0])
        .into()
}

fn slider_style(palette: Palette) -> slider::Style {
    slider::Style {
        rail: slider::Rail {
            backgrounds: (
                palette.accent.into(),
                Color {
                    a: if palette.is_dark { 0.24 } else { 0.18 },
                    ..palette.text
                }
                .into(),
            ),
            width: 3.0,
            border: border::rounded(1.5),
        },
        handle: slider::Handle {
            shape: slider::HandleShape::Circle {
                radius: palette.radii().slider_handle,
            },
            background: palette.accent.into(),
            border_width: 0.0,
            border_color: Color::TRANSPARENT,
        },
    }
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;
    use std::sync::Arc;

    use iced::Size;

    use crate::annotation::state::AnnotationMessage;
    use crate::annotation::tool::ToolId;
    use crate::app::{App, Message, Options, ViewMode};
    use crate::engine::{DocInfo, PageSize};
    use crate::i18n::Language;
    use crate::motion::Spring;
    use crate::ui::theme::{ChromeStyle, Palette};

    fn app_with_doc(chrome: ChromeStyle, palette: Palette) -> App {
        let (mut app, _) = App::boot(Options {
            chrome: Some(chrome),
            ..Options::default()
        });
        app.palette = Palette { chrome, ..palette };
        app.language = Language::Zh;
        let doc = Arc::new(DocInfo {
            id: 1,
            path: PathBuf::from("sample.pdf"),
            title: String::new(),
            pages: vec![
                PageSize {
                    width: 612.0,
                    height: 792.0,
                };
                2
            ],
            outline: Vec::new(),
        });
        app.order.reset(2);
        app.viewer_order.reset(2);
        app.sidebar.set_document(&doc);
        app.viewer.set_document(doc);
        app
    }

    #[test]
    fn context_popover_appears_only_when_active_tool_has_properties() {
        let window = Size::new(1360.0, 870.0);
        for chrome in [ChromeStyle::Windows, ChromeStyle::MacOs] {
            for palette in [Palette::DARK, Palette::LIGHT] {
                let mut app = app_with_doc(chrome, palette);

                // Toggle annotation mode on (default tool is Select -> no popover).
                let _ = app.update(Message::Annotation(AnnotationMessage::ToggleMode));
                app.motion.annotation = Spring::new(1.0);
                assert!(app.annotation.mode_open);

                {
                    let mut ui = iced_test::Simulator::with_size(
                        iced::Settings {
                            default_font: crate::ui::font(),
                            ..iced::Settings::default()
                        },
                        window,
                        app.view(),
                    );
                    assert!(ui.find("文本高亮").is_err());
                    assert!(ui.find("不透明度").is_err());
                }

                // Switch to Highlight -> compact popover appears with Color & Opacity (no Stroke/Fill).
                let _ = app.update(Message::Annotation(AnnotationMessage::SelectTool(
                    ToolId::Highlight,
                )));
                {
                    let mut ui = iced_test::Simulator::with_size(
                        iced::Settings {
                            default_font: crate::ui::font(),
                            ..iced::Settings::default()
                        },
                        window,
                        app.view(),
                    );
                    assert!(ui.find("文本高亮").is_ok());
                    assert!(ui.find("粗细").is_err());
                    assert!(ui.find("不透明度").is_ok());
                    assert!(ui.find("填充").is_err());
                }

                // Switch to Rect -> Fill toggle appears automatically from ToolCapabilities.
                let _ = app.update(Message::Annotation(AnnotationMessage::SelectTool(
                    ToolId::Rect,
                )));
                {
                    let mut ui = iced_test::Simulator::with_size(
                        iced::Settings {
                            default_font: crate::ui::font(),
                            ..iced::Settings::default()
                        },
                        window,
                        app.view(),
                    );
                    assert!(ui.find("矩形").is_ok());
                    assert!(ui.find("填充").is_ok());
                }
            }
        }
    }

    #[test]
    fn annotation_overlay_hides_in_immersive_and_organizer_modes() {
        let window = Size::new(1360.0, 870.0);
        let mut app = app_with_doc(ChromeStyle::Windows, Palette::DARK);
        let _ = app.update(Message::Annotation(AnnotationMessage::ToggleMode));
        let _ = app.update(Message::Annotation(AnnotationMessage::SelectTool(
            ToolId::Rect,
        )));
        app.motion.annotation = Spring::new(1.0);

        // Immersive mode hides the annotation rail and popover.
        app.immersive = true;
        assert!(super::view(&app, window, app.top_chrome_layout_at(window.width)).is_none());

        // Leaving immersive restores it.
        app.immersive = false;
        assert!(super::view(&app, window, app.top_chrome_layout_at(window.width)).is_some());

        // Switching to Organizer suspends annotation mode; returning to Reader restores it.
        let _ = app.update(Message::SetView(ViewMode::Organizer));
        assert!(!app.annotation.mode_open);
        assert!(super::view(&app, window, app.top_chrome_layout_at(window.width)).is_none());

        let _ = app.update(Message::SetView(ViewMode::Reader));
        assert!(app.annotation.mode_open);
    }
}
