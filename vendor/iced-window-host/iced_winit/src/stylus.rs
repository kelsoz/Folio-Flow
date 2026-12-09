//! Turns Windows pen and touch pointers into mouse events.
//!
//! winit already converts `WM_POINTER` into [`winit::event::WindowEvent::Touch`]
//! and, by handling that message, stops Windows from synthesizing mouse input.
//! Widgets in this shell only listen for mouse events, so a stylus could not
//! click, drag, or pan. This module replays each accepted touch as cursor
//! motion plus a left-button press, and keeps the pressure that arrived with
//! that sample so a stroke can look it up by position.
//!
//! Not verified on a physical tablet (the Wacom Intuos was unavailable).
//! Unit tests cover hover, press, drag, release, cancel, a second pointer,
//! per-sample pressure, and scale. Still untested on hardware: Windows Ink
//! actually delivering `WM_POINTER`, hover in a real window, drawing, panning,
//! toolbar clicks, light versus heavy pressure, and save or export.

use std::cell::{Cell, RefCell};
use std::collections::{HashMap, VecDeque};

use winit::dpi::PhysicalPosition;
use winit::event::{Force, Touch, TouchPhase};

use crate::core::mouse;
use crate::core::window::Id;
use crate::core::{Event, Point};

/// How far a stored sample may sit from a lookup point, in logical pixels.
const MATCH_PX: f32 = 4.0;
/// Samples kept for the current frame. A pen can report well above the refresh rate.
const SAMPLE_CAP: usize = 256;

/// One pointer sample whose pressure is still valid for this frame.
#[derive(Debug)]
struct Sample {
    point: Point,
    pressure: f32,
}

/// Per-window stylus contact.
#[derive(Debug, Default)]
pub struct StylusState {
    /// Pointer id that currently holds the synthesized left button.
    owner: Option<u64>,
    samples: VecDeque<Sample>,
}

impl StylusState {
    /// Mouse events that should be delivered ahead of the original touch event.
    ///
    /// Hover (a move before any press) only moves the cursor. The first contact
    /// owns the left button until it ends or is cancelled. Any other pointer is
    /// ignored while that button is held, so a palm does not steal the stroke.
    pub fn ingest(&mut self, touch: &Touch, scale_factor: f32) -> Vec<Event> {
        let position = logical_point(touch.location, scale_factor);
        let mut press = false;
        let mut release = false;
        let accepted = match touch.phase {
            TouchPhase::Started => match self.owner {
                Some(owner) if owner != touch.id => false,
                Some(_) => true,
                None => {
                    self.owner = Some(touch.id);
                    press = true;
                    true
                }
            },
            TouchPhase::Moved => match self.owner {
                Some(owner) => owner == touch.id,
                None => true,
            },
            TouchPhase::Ended | TouchPhase::Cancelled => {
                if self.owner == Some(touch.id) {
                    self.owner = None;
                    release = true;
                    true
                } else {
                    false
                }
            }
        };
        if !accepted {
            return Vec::new();
        }

        if let Some(pressure) = normalized_pressure(touch.force) {
            if self.samples.len() == SAMPLE_CAP {
                let _ = self.samples.pop_front();
            }
            self.samples.push_back(Sample {
                point: position,
                pressure,
            });
        }

        let mut events = vec![cursor_moved(position)];
        if press {
            events.push(button(true));
        } else if release {
            events.push(button(false));
        }
        events
    }

    /// Nearest pressure recorded this frame within [`MATCH_PX`] of `point`.
    ///
    /// Newer samples win a tie. `None` means a mouse (or a hover with no
    /// force) and callers should keep the nominal width.
    pub fn pressure_near(&self, point: Point) -> Option<f32> {
        let mut best: Option<(f32, f32)> = None;
        for sample in self.samples.iter().rev() {
            let distance = (sample.point.x - point.x).hypot(sample.point.y - point.y);
            let closer = match best {
                Some((best_distance, _)) => distance < best_distance,
                None => distance <= MATCH_PX,
            };
            if closer {
                best = Some((distance, sample.pressure));
                if distance == 0.0 {
                    break;
                }
            }
        }
        best.map(|(_, pressure)| pressure)
    }

    /// Drops samples once the frame that recorded them has been processed.
    /// The contact owner is kept so the next move does not look like a new press.
    pub fn finish_frame(&mut self) {
        self.samples.clear();
    }

    fn is_held(&self) -> bool {
        self.owner.is_some()
    }
}

thread_local! {
    static ACTIVE: Cell<Option<Id>> = const { Cell::new(None) };
    static BRIDGES: RefCell<HashMap<Id, StylusState>> = RefCell::new(HashMap::new());
}

/// Records `touch` for `window` and returns the mouse events to enqueue.
pub fn ingest(window: Id, touch: &Touch, scale_factor: f32) -> Vec<Event> {
    BRIDGES.with(|bridges| {
        bridges
            .borrow_mut()
            .entry(window)
            .or_default()
            .ingest(touch, scale_factor)
    })
}

/// Selects which window [`pressure_near`] reads. The shell sets this before
/// delivering that window's event batch.
pub fn set_active_window(window: Id) {
    ACTIVE.with(|active| active.set(Some(window)));
}

/// Pressure of the active window's nearest sample, if the pen reported one.
pub fn pressure_near(point: Point) -> Option<f32> {
    let Some(window) = ACTIVE.with(Cell::get) else {
        return None;
    };
    BRIDGES.with(|bridges| {
        bridges
            .borrow()
            .get(&window)
            .and_then(|state| state.pressure_near(point))
    })
}

/// Forgets this frame's samples on every window. Contacts that are still down
/// stay owners.
pub fn finish_frame() {
    BRIDGES.with(|bridges| {
        bridges.borrow_mut().retain(|_, state| {
            state.finish_frame();
            state.is_held()
        });
    });
}

fn logical_point(location: PhysicalPosition<f64>, scale_factor: f32) -> Point {
    let logical = location.to_logical::<f64>(f64::from(scale_factor));
    Point::new(logical.x as f32, logical.y as f32)
}

fn normalized_pressure(force: Option<Force>) -> Option<f32> {
    let value = match force? {
        Force::Normalized(value) => value,
        Force::Calibrated {
            force,
            max_possible_force,
            ..
        } => {
            if max_possible_force <= 0.0 {
                return None;
            }
            force / max_possible_force
        }
    };
    if value.is_finite() && value > 0.0 {
        Some((value as f32).clamp(0.0, 1.0))
    } else {
        None
    }
}

fn cursor_moved(position: Point) -> Event {
    Event::Mouse(mouse::Event::CursorMoved { position })
}

fn button(pressed: bool) -> Event {
    Event::Mouse(if pressed {
        mouse::Event::ButtonPressed(mouse::Button::Left)
    } else {
        mouse::Event::ButtonReleased(mouse::Button::Left)
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use winit::event::DeviceId;

    fn touch(id: u64, phase: TouchPhase, x: f64, y: f64, force: Option<f64>) -> Touch {
        Touch {
            device_id: DeviceId::dummy(),
            phase,
            location: PhysicalPosition::new(x, y),
            force: force.map(Force::Normalized),
            id,
        }
    }

    fn is_move(event: &Event, x: f32, y: f32) -> bool {
        matches!(
            event,
            Event::Mouse(mouse::Event::CursorMoved { position })
                if position.x == x && position.y == y
        )
    }

    fn is_press(event: &Event) -> bool {
        matches!(
            event,
            Event::Mouse(mouse::Event::ButtonPressed(mouse::Button::Left))
        )
    }

    fn is_release(event: &Event) -> bool {
        matches!(
            event,
            Event::Mouse(mouse::Event::ButtonReleased(mouse::Button::Left))
        )
    }

    #[test]
    fn hover_moves_the_cursor_without_a_button() {
        let mut state = StylusState::default();
        let events = state.ingest(&touch(1, TouchPhase::Moved, 5.0, 6.0, None), 1.0);
        assert_eq!(events.len(), 1);
        assert!(is_move(&events[0], 5.0, 6.0));
        assert_eq!(state.pressure_near(Point::new(5.0, 6.0)), None);
    }

    #[test]
    fn contact_presses_drags_and_releases_with_per_point_pressure() {
        let mut state = StylusState::default();
        let down = state.ingest(&touch(1, TouchPhase::Started, 10.0, 20.0, Some(0.4)), 1.0);
        assert_eq!(down.len(), 2);
        assert!(is_move(&down[0], 10.0, 20.0));
        assert!(is_press(&down[1]));
        assert_eq!(state.pressure_near(Point::new(10.0, 20.0)), Some(0.4));

        let drag = state.ingest(&touch(1, TouchPhase::Moved, 14.0, 22.0, Some(0.9)), 1.0);
        assert_eq!(drag.len(), 1);
        assert!(is_move(&drag[0], 14.0, 22.0));
        assert_eq!(state.pressure_near(Point::new(14.0, 22.0)), Some(0.9));
        assert_eq!(state.pressure_near(Point::new(10.0, 20.0)), Some(0.4));

        let up = state.ingest(&touch(1, TouchPhase::Ended, 16.0, 22.0, Some(0.3)), 1.0);
        assert_eq!(up.len(), 2);
        assert!(is_move(&up[0], 16.0, 22.0));
        assert!(is_release(&up[1]));

        let hover = state.ingest(&touch(1, TouchPhase::Moved, 18.0, 22.0, None), 1.0);
        assert_eq!(hover.len(), 1);
        assert!(is_move(&hover[0], 18.0, 22.0));
    }

    #[test]
    fn cancel_releases_the_button() {
        let mut state = StylusState::default();
        let _ = state.ingest(&touch(1, TouchPhase::Started, 0.0, 0.0, Some(0.5)), 1.0);
        let events = state.ingest(&touch(1, TouchPhase::Cancelled, 1.0, 1.0, None), 1.0);
        assert_eq!(events.len(), 2);
        assert!(is_move(&events[0], 1.0, 1.0));
        assert!(is_release(&events[1]));

        let again = state.ingest(&touch(1, TouchPhase::Started, 2.0, 2.0, Some(0.2)), 1.0);
        assert!(is_press(&again[1]));
    }

    #[test]
    fn a_second_pointer_cannot_steal_the_button() {
        let mut state = StylusState::default();
        let _ = state.ingest(&touch(1, TouchPhase::Started, 0.0, 0.0, Some(0.5)), 1.0);
        assert!(
            state
                .ingest(&touch(2, TouchPhase::Started, 30.0, 30.0, Some(1.0)), 1.0)
                .is_empty()
        );
        assert!(
            state
                .ingest(&touch(2, TouchPhase::Moved, 32.0, 30.0, Some(1.0)), 1.0)
                .is_empty()
        );
        assert_eq!(state.pressure_near(Point::new(30.0, 30.0)), None);

        let up = state.ingest(&touch(1, TouchPhase::Ended, 4.0, 4.0, None), 1.0);
        assert!(is_release(&up[1]));

        let second = state.ingest(&touch(2, TouchPhase::Started, 30.0, 30.0, Some(0.7)), 1.0);
        assert_eq!(second.len(), 2);
        assert!(is_press(&second[1]));
        assert_eq!(state.pressure_near(Point::new(30.0, 30.0)), Some(0.7));
    }

    #[test]
    fn finishing_a_frame_drops_samples_but_keeps_the_contact() {
        let mut state = StylusState::default();
        let _ = state.ingest(&touch(1, TouchPhase::Started, 3.0, 4.0, Some(0.6)), 1.0);
        state.finish_frame();
        assert_eq!(state.pressure_near(Point::new(3.0, 4.0)), None);

        let drag = state.ingest(&touch(1, TouchPhase::Moved, 8.0, 4.0, Some(0.8)), 1.0);
        assert_eq!(drag.len(), 1);
        assert!(is_move(&drag[0], 8.0, 4.0));
        assert_eq!(state.pressure_near(Point::new(8.0, 4.0)), Some(0.8));
    }

    #[test]
    fn logical_position_divides_by_the_scale_factor() {
        let mut state = StylusState::default();
        let events = state.ingest(&touch(1, TouchPhase::Moved, 20.0, 40.0, None), 2.0);
        assert!(is_move(&events[0], 10.0, 20.0));
    }
}
