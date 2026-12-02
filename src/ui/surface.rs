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
use iced::widget::container;
use iced::{Element, Event, Length, Point, Rectangle, Size, Vector};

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
    })
}

struct SlideTranslate<'a> {
    content: Element<'a, Message>,
    offset: Vector,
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
