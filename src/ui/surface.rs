//! Unified floating glass surface & GPU-translated motion primitives.
//!
//! Centralizes floating chrome/card/panel surface styling behind [`SurfaceKind`]
//! so future shader-backed Liquid Glass (`wgpu` / `liquid-rust`) rendering can
//! be swapped in at one boundary while automatically falling back to standard
//! Iced styles under `tiny-skia` and headless `iced_test` runs.

use iced::advanced::layout::{self, Layout};
use iced::advanced::renderer::{self, Renderer as _};
use iced::advanced::widget::{Operation, Tree, Widget};
use iced::advanced::{Clipboard, Shell, mouse};
use iced::widget::{container, space, stack, text};
use iced::{
    Border, Center, Color, Element, Event, Fill, Font, Length, Padding, Point, Rectangle, Size,
    Vector, border,
};

use crate::app::Message;
use crate::ui::theme::{self, Palette};

/// Semantic surface role for floating UI containers.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SurfaceKind {
    /// Floating toolbar capsule (top chrome capsules, annotation rail).
    Capsule,
    /// Floating card beside a capsule (annotation property popover).
    Card,
    /// Floating panel (Windows sidebar).
    Panel,
    /// Inset macOS sidebar panel.
    MacOsSidebar,
    /// Floating document tab bar track.
    TabBar,
}

impl SurfaceKind {
    /// Resolves the fallback Iced container style for this surface role.
    pub fn style(self, palette: Palette) -> container::Style {
        match self {
            Self::Capsule => theme::capsule(palette),
            Self::Card => theme::floating_card(palette),
            Self::Panel => theme::floating_panel(palette),
            Self::MacOsSidebar => theme::macos_sidebar_panel(palette),
            Self::TabBar => theme::tab_bar(palette),
        }
    }
}

/// Estimates whether a single-line title overflows `max_width` pixels.
pub(crate) fn text_overflows(label: &str, max_width: f32, font_size: f32) -> bool {
    if max_width <= 0.0 {
        return !label.is_empty();
    }
    let mut width = 0.0_f32;
    for ch in label.chars() {
        width += if ch.is_ascii() {
            if matches!(
                ch,
                'i' | 'l' | 'I' | '.' | ',' | ':' | ';' | '!' | '|' | ' '
            ) {
                font_size * 0.32
            } else if matches!(ch, 'm' | 'w' | 'M' | 'W') {
                font_size * 0.78
            } else if ch.is_ascii_uppercase() {
                font_size * 0.64
            } else {
                font_size * 0.56
            }
        } else {
            font_size * 1.02
        };
        if width > max_width {
            return true;
        }
    }
    false
}

/// Renders a single-line title with a Chrome-style right-edge fade mask when
/// it exceeds `available_width`, shared by both single-document titles and
/// multi-tab pills so overflow behavior stays 100% consistent everywhere.
#[allow(clippy::too_many_arguments)]
pub(crate) fn fade_text<'a>(
    label_text: String,
    font: Font,
    font_size: f32,
    text_color: Color,
    fade_bg: Color,
    available_width: f32,
    pad_x: f32,
    center_when_fits: bool,
    right_radius: border::Radius,
) -> Element<'a, Message> {
    let max_text_px = (available_width - pad_x * 2.0).max(0.0);
    let overflows = text_overflows(&label_text, max_text_px, font_size);

    let label = text(label_text)
        .font(font)
        .size(font_size)
        .color(text_color)
        .wrapping(text::Wrapping::None);

    if overflows {
        let text_box = container(label)
            .width(Fill)
            .height(Fill)
            .align_x(iced::Left)
            .align_y(Center)
            .padding(Padding {
                top: 0.0,
                right: (pad_x * 0.45).max(4.0),
                bottom: 0.0,
                left: pad_x,
            })
            .clip(true);

        let fade_radius = border::Radius {
            top_left: 0.0,
            top_right: right_radius.top_right,
            bottom_right: right_radius.bottom_right,
            bottom_left: 0.0,
        };
        let fade_width = (max_text_px * 0.30).clamp(16.0, 24.0) + 6.0;
        let fade_bar =
            container(space().width(Length::Fixed(fade_width)).height(Fill)).style(move |_| {
                let grad = iced::gradient::Linear::new(iced::Radians(std::f32::consts::FRAC_PI_2))
                    .add_stop(0.0, Color { a: 0.0, ..fade_bg })
                    .add_stop(0.72, fade_bg)
                    .add_stop(1.0, fade_bg);
                container::Style {
                    background: Some(iced::Background::Gradient(grad.into())),
                    border: Border {
                        radius: fade_radius,
                        ..Border::default()
                    },
                    ..container::Style::default()
                }
            });
        let fade_overlay = container(fade_bar)
            .width(Fill)
            .height(Fill)
            .align_x(iced::Right)
            .align_y(Center);

        stack![text_box, fade_overlay]
            .width(Fill)
            .height(Fill)
            .into()
    } else {
        container(label)
            .width(Fill)
            .height(Fill)
            .align_x(if center_when_fits {
                iced::alignment::Horizontal::Center
            } else {
                iced::alignment::Horizontal::Left
            })
            .align_y(Center)
            .padding(Padding {
                top: 0.0,
                right: pad_x,
                bottom: 0.0,
                left: pad_x,
            })
            .clip(true)
            .into()
    }
}

/// Wraps `content` in a styled floating glass surface container.
pub fn glass<'a>(
    kind: SurfaceKind,
    palette: Palette,
    content: impl Into<Element<'a, Message>>,
) -> container::Container<'a, Message> {
    container(content).style(move |_| kind.style(palette))
}

/// Translates `content` by `offset` pixels at draw/input time via
/// `renderer.with_translation` without triggering layout reflow or clamping
/// negative padding at viewport edges.
pub fn slide<'a>(offset: Vector, content: impl Into<Element<'a, Message>>) -> Element<'a, Message> {
    Element::new(SlideTranslate {
        content: content.into(),
        offset,
        clip: false,
    })
}

/// Like [`slide`], but clips the translated content cleanly to its unshifted
/// layout bounds using a GPU layer scissor (`renderer.with_layer`) so sliding
/// cards can tuck behind an adjacent toolbar edge without bleeding past it.
pub fn slide_clipped<'a>(
    offset: Vector,
    content: impl Into<Element<'a, Message>>,
) -> Element<'a, Message> {
    Element::new(SlideTranslate {
        content: content.into(),
        offset,
        clip: true,
    })
}

struct SlideTranslate<'a> {
    content: Element<'a, Message>,
    offset: Vector,
    clip: bool,
}

impl SlideTranslate<'_> {
    fn shift_cursor(&self, cursor: mouse::Cursor) -> mouse::Cursor {
        match cursor {
            mouse::Cursor::Available(point) => mouse::Cursor::Available(Point::new(
                point.x - self.offset.x,
                point.y - self.offset.y,
            )),
            mouse::Cursor::Levitating(point) => mouse::Cursor::Levitating(Point::new(
                point.x - self.offset.x,
                point.y - self.offset.y,
            )),
            mouse::Cursor::Unavailable => mouse::Cursor::Unavailable,
        }
    }

    fn shift_viewport(&self, viewport: &Rectangle) -> Rectangle {
        Rectangle {
            x: viewport.x - self.offset.x,
            y: viewport.y - self.offset.y,
            ..*viewport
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
        let shifted_viewport = self.shift_viewport(viewport);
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
        let shifted_viewport = self.shift_viewport(viewport);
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
        let shifted_viewport = self.shift_viewport(viewport);
        if self.clip {
            renderer.with_layer(layout.bounds(), |renderer| {
                renderer.with_translation(self.offset, |renderer| {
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
            });
        } else {
            renderer.with_translation(self.offset, |renderer| {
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
            translation + self.offset,
        )
    }
}
