//! Clipped content with app-controlled wheel input for the sidebar and Windows tab strip.
use crate::app::Message;
use iced::advanced::Renderer as _;
use iced::advanced::{
    Clipboard, Layout, Shell, Widget, layout, renderer,
    widget::{Operation, Tree},
};
use iced::{Element, Event, Length, Rectangle, Size, mouse};

pub fn wrap(content: Element<'_, Message>, shift: f32) -> Element<'_, Message> {
    Element::new(Gate {
        content,
        mode: Mode::Sidebar { shift },
    })
}
pub(super) fn tab_viewport(
    content: Element<'_, Message>,
    viewport: f32,
    width: f32,
    offset: f32,
) -> Element<'_, Message> {
    Element::new(Gate {
        content,
        mode: Mode::Tabs {
            viewport,
            width,
            offset,
        },
    })
}

#[derive(Clone, Copy)]
enum Mode {
    Sidebar {
        shift: f32,
    },
    Tabs {
        viewport: f32,
        width: f32,
        offset: f32,
    },
}

struct Gate<'a> {
    content: Element<'a, Message>,
    mode: Mode,
}
impl Widget<Message, iced::Theme, iced::Renderer> for Gate<'_> {
    fn size(&self) -> Size<Length> {
        let mut size = self.content.as_widget().size();
        if let Mode::Tabs { viewport, .. } = self.mode {
            size.width = Length::Fixed(viewport);
        }
        size
    }
    fn children(&self) -> Vec<Tree> {
        vec![Tree::new(&self.content)]
    }
    fn diff(&self, tree: &mut Tree) {
        tree.diff_children(std::slice::from_ref(&self.content));
    }
    fn layout(
        &mut self,
        tree: &mut Tree,
        renderer: &iced::Renderer,
        limits: &layout::Limits,
    ) -> layout::Node {
        let (child_limits, shift) = match self.mode {
            Mode::Sidebar { shift } => (*limits, iced::Point::new(0.0, shift)),
            Mode::Tabs { width, offset, .. } => (
                layout::Limits::new(
                    Size::new(width, limits.min().height),
                    Size::new(width, limits.max().height),
                ),
                iced::Point::new(-offset, 0.0),
            ),
        };
        let child =
            self.content
                .as_widget_mut()
                .layout(&mut tree.children[0], renderer, &child_limits);
        let mut size = child.size();
        if let Mode::Tabs { viewport, .. } = self.mode {
            size.width = viewport;
        }
        layout::Node::with_children(size, vec![child.move_to(shift)])
    }
    fn operate(
        &mut self,
        tree: &mut Tree,
        layout: Layout<'_>,
        renderer: &iced::Renderer,
        operation: &mut dyn Operation,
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
        tree: &mut Tree,
        event: &Event,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        renderer: &iced::Renderer,
        clipboard: &mut dyn Clipboard,
        shell: &mut Shell<'_, Message>,
        viewport: &Rectangle,
    ) {
        if matches!(self.mode, Mode::Sidebar { .. })
            && cursor.is_over(layout.bounds())
            && matches!(event, Event::Mouse(mouse::Event::ButtonPressed(_)))
        {
            shell.publish(Message::Sidebar(crate::ui::sidebar::Message::StopWheel));
        }
        if cursor.is_over(layout.bounds())
            && let Event::Mouse(mouse::Event::WheelScrolled { delta }) = event
        {
            let message = match (self.mode, *delta) {
                (Mode::Sidebar { .. }, mouse::ScrollDelta::Lines { y, .. }) => {
                    Message::Sidebar(crate::ui::sidebar::Message::Wheel(-y * 56.0))
                }
                (Mode::Sidebar { .. }, mouse::ScrollDelta::Pixels { y, .. }) => {
                    Message::Sidebar(crate::ui::sidebar::Message::TrackpadWheel(-y))
                }
                (Mode::Tabs { .. }, delta) => {
                    let (x, y, unit) = match delta {
                        mouse::ScrollDelta::Lines { x, y } => {
                            (x, y, super::tabs::WIN_TAB_MIN_WIDTH)
                        }
                        mouse::ScrollDelta::Pixels { x, y } => (x, y, 1.0),
                    };
                    Message::Tabs(crate::ui::tabs::Message::Scroll(
                        -unit * if x.abs() > y.abs() { x } else { y },
                    ))
                }
            };
            shell.publish(message);
            shell.capture_event();
            return;
        }
        let cursor = if matches!(self.mode, Mode::Tabs { .. }) && !cursor.is_over(layout.bounds()) {
            mouse::Cursor::Unavailable
        } else {
            cursor
        };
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
        let Some(clip) = layout.bounds().intersection(viewport) else {
            return;
        };
        renderer.with_layer(clip, |renderer| {
            self.content.as_widget().draw(
                &tree.children[0],
                renderer,
                theme,
                style,
                layout.children().next().unwrap(),
                cursor,
                &clip,
            )
        });
    }
    fn mouse_interaction(
        &self,
        tree: &Tree,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        viewport: &Rectangle,
        renderer: &iced::Renderer,
    ) -> mouse::Interaction {
        if matches!(self.mode, Mode::Tabs { .. }) && !cursor.is_over(layout.bounds()) {
            return mouse::Interaction::None;
        }
        self.content.as_widget().mouse_interaction(
            &tree.children[0],
            layout.children().next().unwrap(),
            cursor,
            viewport,
            renderer,
        )
    }
    fn overlay<'b>(
        &'b mut self,
        tree: &'b mut Tree,
        layout: Layout<'b>,
        renderer: &iced::Renderer,
        viewport: &Rectangle,
        translation: iced::Vector,
    ) -> Option<iced::advanced::overlay::Element<'b, Message, iced::Theme, iced::Renderer>> {
        if !matches!(self.mode, Mode::Tabs { .. }) {
            return None;
        }
        self.content.as_widget_mut().overlay(
            &mut tree.children[0],
            layout.children().next()?,
            renderer,
            viewport,
            translation,
        )
    }
}
