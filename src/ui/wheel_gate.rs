//! Clipped content with app-controlled wheel input for the sidebar and Windows tab strip.
use std::time::Instant;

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

#[derive(Default)]
struct GateState {
    precision_lines: crate::ui::PrecisionLineTracker,
}

impl Widget<Message, iced::Theme, iced::Renderer> for Gate<'_> {
    fn tag(&self) -> iced::advanced::widget::tree::Tag {
        iced::advanced::widget::tree::Tag::of::<GateState>()
    }

    fn state(&self) -> iced::advanced::widget::tree::State {
        iced::advanced::widget::tree::State::new(GateState::default())
    }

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
            let precision_lines = tree
                .state
                .downcast_mut::<GateState>()
                .precision_lines
                .observe(*delta, Instant::now());
            let message = match (self.mode, *delta) {
                (Mode::Sidebar { .. }, mouse::ScrollDelta::Lines { y, .. }) if precision_lines => {
                    Message::Sidebar(crate::ui::sidebar::Message::TrackpadWheel(-y * 56.0))
                }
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

// Keep modal scrolling local to the widget tree. The toolkit's native scrollbar
// still owns and clamps the viewport; only discrete mouse-wheel input is eased.
// No application message, whole-window relayout, or repeating idle timer.
pub(super) fn smooth_dialog_scroll(
    content: Element<'_, Message>,
    enabled: bool,
) -> Element<'_, Message> {
    Element::new(SmoothDialogScroll { content, enabled })
}

struct SmoothDialogScroll<'a> {
    content: Element<'a, Message>,
    enabled: bool,
}

#[derive(Default)]
struct SmoothDialogState {
    wheel: Option<DialogWheel>,
    precision_lines: crate::ui::PrecisionLineTracker,
}

struct DialogWheel {
    motion: crate::motion::WheelScroll,
    // Native Scrollable reports a rounded display translation. Keep the
    // continuous position so the spring can settle at sub-pixel precision.
    position: f32,
}

enum ScrollAction {
    Push(f32),
    Advance(std::time::Instant),
}

struct ScrollStep<'a> {
    wheel: &'a mut Option<DialogWheel>,
    action: ScrollAction,
    handled: bool,
}

impl Operation for ScrollStep<'_> {
    fn traverse(&mut self, _: &mut dyn FnMut(&mut dyn Operation)) {
        // Operate on the wrapped Scrollable only, not its children.
    }

    fn scrollable(
        &mut self,
        _: Option<&iced::widget::Id>,
        bounds: Rectangle,
        content: Rectangle,
        translation: iced::Vector,
        state: &mut dyn iced::advanced::widget::operation::Scrollable,
    ) {
        use iced::advanced::widget::operation::scrollable::AbsoluteOffset;
        let maximum = (content.height - bounds.height).max(0.0);
        let position = translation.y.clamp(0.0, maximum);
        if maximum <= 0.0 {
            *self.wheel = None;
            return;
        }
        match self.action {
            ScrollAction::Push(delta) => {
                let target = self
                    .wheel
                    .as_ref()
                    .map_or(position, |wheel| wheel.motion.target());
                let next = (target + delta).clamp(0.0, maximum);
                let wheel = self.wheel.get_or_insert_with(|| DialogWheel {
                    motion: crate::motion::WheelScroll::new(position),
                    position,
                });
                if (next - wheel.position).abs() < 0.01 {
                    *self.wheel = None;
                } else {
                    wheel.motion.scroll_to(next, maximum);
                }
                self.handled = true;
            }
            ScrollAction::Advance(now) => {
                if let Some(wheel) = self.wheel {
                    if wheel.motion.target() > maximum {
                        wheel.motion.scroll_to(maximum, maximum);
                    }
                    wheel.position = wheel.position.clamp(0.0, maximum);
                    let active = wheel.motion.advance(&mut wheel.position, now);
                    state.scroll_to(AbsoluteOffset {
                        x: None,
                        y: Some(wheel.position.clamp(0.0, maximum)),
                    });
                    if !active {
                        *self.wheel = None;
                    }
                    self.handled = true;
                }
            }
        }
    }
}

impl Widget<Message, iced::Theme, iced::Renderer> for SmoothDialogScroll<'_> {
    fn tag(&self) -> iced::advanced::widget::tree::Tag {
        iced::advanced::widget::tree::Tag::of::<SmoothDialogState>()
    }

    fn state(&self) -> iced::advanced::widget::tree::State {
        iced::advanced::widget::tree::State::new(SmoothDialogState::default())
    }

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
        let child = self
            .content
            .as_widget_mut()
            .layout(&mut tree.children[0], renderer, limits);
        layout::Node::with_children(child.size(), vec![child])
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
        let state = tree.state.downcast_mut::<SmoothDialogState>();
        let child = layout.children().next().unwrap();
        if !self.enabled {
            state.wheel = None;
            self.content.as_widget_mut().update(
                &mut tree.children[0],
                event,
                child,
                cursor,
                renderer,
                clipboard,
                shell,
                viewport,
            );
            return;
        }
        let action = match event {
            Event::Mouse(mouse::Event::WheelScrolled { delta })
                if cursor.is_over(layout.bounds()) =>
            {
                let precision_lines = state.precision_lines.observe(*delta, Instant::now());
                match delta {
                    mouse::ScrollDelta::Lines { y, .. } if *y != 0.0 && !precision_lines => {
                        Some(ScrollAction::Push(-60.0 * y))
                    }
                    _ => {
                        // Precision touchpad lines and pixel deltas stay on the
                        // native 1:1 scrollable path, matching discrete-wheel easing
                        // only for whole mouse notches.
                        state.wheel = None;
                        None
                    }
                }
            }
            Event::Window(iced::window::Event::RedrawRequested(now)) if state.wheel.is_some() => {
                Some(ScrollAction::Advance(*now))
            }
            Event::Mouse(mouse::Event::ButtonPressed(_))
            | Event::Mouse(mouse::Event::WheelScrolled { .. })
            | Event::Touch(_)
            | Event::Window(iced::window::Event::Unfocused) => {
                state.wheel = None;
                None
            }
            _ => None,
        };
        if let Some(action) = action {
            let is_push = matches!(action, ScrollAction::Push(_));
            let mut step = ScrollStep {
                wheel: &mut state.wheel,
                action,
                handled: false,
            };
            self.content
                .as_widget_mut()
                .operate(&mut tree.children[0], child, renderer, &mut step);
            if is_push && step.handled {
                shell.capture_event();
                if state.wheel.is_some() {
                    shell.request_redraw();
                }
                return;
            }
            if step.handled && state.wheel.is_some() {
                shell.request_redraw();
            }
        }
        self.content.as_widget_mut().update(
            &mut tree.children[0],
            event,
            child,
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

    fn mouse_interaction(
        &self,
        tree: &Tree,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        viewport: &Rectangle,
        renderer: &iced::Renderer,
    ) -> mouse::Interaction {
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
        self.content.as_widget_mut().overlay(
            &mut tree.children[0],
            layout.children().next().unwrap(),
            renderer,
            viewport,
            translation,
        )
    }
}
