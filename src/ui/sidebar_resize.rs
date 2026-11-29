//! The narrow drag target on the outside edge of the sidebar.

use iced::widget::canvas::{self, Action, Frame, Geometry};
use iced::{Element, Event, Fill, Point, Rectangle, Size, border, keyboard, mouse, window};

use super::theme::Palette;
use crate::app::Message;

pub(super) const HIT_WIDTH: f32 = 10.0;

/// Widths are unclamped requests; only the app knows the available space.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Resize {
    Begin,
    Preview(f32),
    Finish(f32),
    Cancel,
}

pub(super) fn handle(palette: Palette, width: f32) -> Element<'static, Message> {
    canvas::Canvas::new(Handle { palette, width })
        .width(HIT_WIDTH)
        .height(Fill)
        .into()
}

struct Handle {
    palette: Palette,
    width: f32,
}

struct Drag {
    start_x: f32,
    start_width: f32,
    last_width: f32,
}

impl Drag {
    fn width_at(&self, window_x: f32) -> f32 {
        self.start_width + (window_x - self.start_x)
    }
}

#[derive(Default)]
struct State {
    drag: Option<Drag>,
    // Button events lack coordinates, and Iced can deliver a batch with one
    // final cursor. Remember motion in event order for the initial hit test.
    last_position: Option<Point>,
}

impl canvas::Program<Message> for Handle {
    type State = State;

    fn update(
        &self,
        state: &mut State,
        event: &Event,
        bounds: Rectangle,
        cursor: mouse::Cursor,
    ) -> Option<Action<Message>> {
        let resize = match event {
            Event::Mouse(mouse::Event::ButtonPressed(mouse::Button::Left)) => {
                if state.drag.is_some() {
                    return Some(Action::capture());
                }
                // Respect a higher stack layer blocking this handle.
                let position = state.last_position.unwrap_or(cursor.position()?);
                if !bounds.contains(position) {
                    return None;
                }
                state.drag = Some(Drag {
                    start_x: position.x,
                    start_width: self.width,
                    last_width: self.width,
                });
                Resize::Begin
            }
            Event::Mouse(mouse::Event::CursorMoved { position }) => {
                state.last_position = Some(*position);
                let drag = state.drag.as_mut()?;
                drag.last_width = drag.width_at(position.x);
                Resize::Preview(drag.last_width)
            }
            Event::Mouse(mouse::Event::ButtonReleased(mouse::Button::Left)) => {
                let drag = state.drag.take()?;
                Resize::Finish(
                    cursor
                        .land()
                        .position()
                        .map_or(drag.last_width, |p| drag.width_at(p.x)),
                )
            }
            Event::Mouse(mouse::Event::CursorLeft) => {
                state.last_position = None;
                Resize::Finish(state.drag.take()?.last_width)
            }
            Event::Window(window::Event::Unfocused) => {
                state.last_position = None;
                state.drag.take()?;
                // Other widgets must be allowed to clear their own state too.
                return Some(Action::publish(Message::SidebarResize(Resize::Cancel)));
            }
            Event::Keyboard(keyboard::Event::KeyPressed {
                key: keyboard::Key::Named(keyboard::key::Named::Escape),
                ..
            }) => {
                // The global Escape subscription rolls back the app preview.
                // Drop local capture now, before any release in the same batch.
                state.drag.take()?;
                return Some(Action::capture());
            }
            _ => return None,
        };
        Some(Action::publish(Message::SidebarResize(resize)).and_capture())
    }

    fn mouse_interaction(
        &self,
        state: &State,
        bounds: Rectangle,
        cursor: mouse::Cursor,
    ) -> mouse::Interaction {
        if state.drag.is_some() || cursor.is_over(bounds) {
            mouse::Interaction::ResizingHorizontally
        } else {
            mouse::Interaction::None
        }
    }

    fn draw(
        &self,
        state: &State,
        renderer: &iced::Renderer,
        _theme: &iced::Theme,
        bounds: Rectangle,
        cursor: mouse::Cursor,
    ) -> Vec<Geometry<iced::Renderer>> {
        let (width, color) = if state.drag.is_some() {
            (3.0, self.palette.accent)
        } else if cursor.is_over(bounds) {
            (2.0, self.palette.muted)
        } else {
            (1.0, self.palette.border)
        };
        let height = bounds.height.min(40.0);
        let grip = canvas::Path::rounded_rectangle(
            Point::new((bounds.width - width) / 2.0, (bounds.height - height) / 2.0),
            Size::new(width, height),
            border::radius(width / 2.0),
        );
        let mut frame = Frame::new(renderer, bounds.size());
        frame.fill(&grip, color);
        vec![frame.into_geometry()]
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use iced::{event::Status, widget::canvas::Program};

    const BOUNDS: Rectangle = Rectangle {
        x: 240.0,
        y: 100.0,
        width: HIT_WIDTH,
        height: 600.0,
    };
    const PRESS: Event = Event::Mouse(mouse::Event::ButtonPressed(mouse::Button::Left));
    const RELEASE: Event = Event::Mouse(mouse::Event::ButtonReleased(mouse::Button::Left));

    fn at(x: f32) -> mouse::Cursor {
        mouse::Cursor::Available(Point::new(x, 300.0))
    }

    fn moved(x: f32) -> Event {
        Event::Mouse(mouse::Event::CursorMoved {
            position: Point::new(x, 300.0),
        })
    }

    fn handle_at(width: f32) -> Handle {
        Handle {
            palette: Palette::LIGHT,
            width,
        }
    }

    fn outcome(action: Option<Action<Message>>) -> (Option<Resize>, Status) {
        let Some(action) = action else {
            return (None, Status::Ignored);
        };
        let (message, _, status) = action.into_inner();
        (
            message.map(|message| match message {
                Message::SidebarResize(resize) => resize,
                _ => panic!("unexpected message {message:?}"),
            }),
            status,
        )
    }

    #[test]
    fn only_left_presses_inside_the_band_start_a_drag() {
        let handle = handle_at(220.0);
        let mut state = State::default();
        for cursor in [
            at(239.0),
            at(250.0),
            at(245.0).levitate(),
            mouse::Cursor::Unavailable,
        ] {
            assert!(handle.update(&mut state, &PRESS, BOUNDS, cursor).is_none());
            assert_eq!(
                handle.mouse_interaction(&state, BOUNDS, cursor),
                mouse::Interaction::None
            );
        }
        let right = Event::Mouse(mouse::Event::ButtonPressed(mouse::Button::Right));
        assert!(
            handle
                .update(&mut state, &right, BOUNDS, at(240.0))
                .is_none()
        );
        assert_eq!(
            handle.mouse_interaction(&state, BOUNDS, at(245.0)),
            mouse::Interaction::ResizingHorizontally
        );
        assert_eq!(
            outcome(handle.update(&mut state, &PRESS, BOUNDS, at(245.0))),
            (Some(Resize::Begin), Status::Captured)
        );
        assert_eq!(
            outcome(handle.update(&mut state, &RELEASE, BOUNDS, at(245.0))),
            (Some(Resize::Finish(220.0)), Status::Captured)
        );
    }

    #[test]
    fn drag_uses_window_coordinates_even_when_layout_follows_the_pointer() {
        let handle = handle_at(220.0);
        let mut state = State::default();
        // The cursor snapshot can already be outside when Iced dispatches the press.
        assert!(
            handle
                .update(&mut state, &moved(244.0), BOUNDS, at(300.0))
                .is_none()
        );
        assert_eq!(
            outcome(handle.update(&mut state, &PRESS, BOUNDS, at(300.0))),
            (Some(Resize::Begin), Status::Captured)
        );
        assert_eq!(
            outcome(handle.update(&mut state, &moved(284.0), BOUNDS, at(300.0))),
            (Some(Resize::Preview(260.0)), Status::Captured)
        );
        let handle = handle_at(260.0);
        let moved_bounds = Rectangle { x: 280.0, ..BOUNDS };
        assert_eq!(
            handle.mouse_interaction(&state, moved_bounds, at(335.0)),
            mouse::Interaction::ResizingHorizontally
        );
        assert_eq!(
            outcome(handle.update(&mut state, &RELEASE, moved_bounds, at(335.0))),
            (Some(Resize::Finish(311.0)), Status::Captured)
        );
        assert!(
            handle
                .update(&mut state, &moved(336.0), moved_bounds, at(336.0))
                .is_none()
        );
    }

    #[test]
    fn leaving_finishes_once_but_losing_focus_cancels() {
        let handle = handle_at(220.0);
        for (event, result) in [
            (
                Event::Mouse(mouse::Event::CursorLeft),
                (Some(Resize::Finish(200.0)), Status::Captured),
            ),
            (
                Event::Window(window::Event::Unfocused),
                (Some(Resize::Cancel), Status::Ignored),
            ),
            (RELEASE, (Some(Resize::Finish(200.0)), Status::Captured)),
        ] {
            let mut state = State::default();
            let _ = handle.update(&mut state, &PRESS, BOUNDS, at(244.0));
            let _ = handle.update(&mut state, &moved(224.0), BOUNDS, at(224.0));
            assert_eq!(
                outcome(handle.update(&mut state, &event, BOUNDS, mouse::Cursor::Unavailable)),
                result
            );
            assert!(
                handle
                    .update(&mut state, &RELEASE, BOUNDS, at(300.0))
                    .is_none()
            );
        }
    }

    #[test]
    fn escape_drops_capture_before_the_app_processes_its_subscription() {
        let handle = handle_at(220.0);
        let mut state = State::default();
        let key = keyboard::Key::Named(keyboard::key::Named::Escape);
        let escape = Event::Keyboard(keyboard::Event::KeyPressed {
            modified_key: key.clone(),
            key,
            physical_key: keyboard::key::Physical::Code(keyboard::key::Code::Escape),
            location: keyboard::Location::Standard,
            modifiers: keyboard::Modifiers::empty(),
            text: None,
            repeat: false,
        });
        assert!(
            handle
                .update(&mut state, &escape, BOUNDS, at(245.0))
                .is_none()
        );
        let _ = handle.update(&mut state, &PRESS, BOUNDS, at(245.0));
        assert_eq!(
            outcome(handle.update(&mut state, &escape, BOUNDS, at(245.0))),
            (None, Status::Captured)
        );
        assert!(
            handle
                .update(&mut state, &RELEASE, BOUNDS, at(300.0))
                .is_none()
        );
    }
}
