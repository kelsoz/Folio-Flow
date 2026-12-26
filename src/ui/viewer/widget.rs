//! Iced `Widget` implementation for `Viewer`: input translation and two-layer draw.

use iced::advanced::graphics::geometry::Renderer as _;
use iced::advanced::image::{self, Renderer as _};
use iced::advanced::layout::{self, Layout};
use iced::advanced::mouse::click;
use iced::advanced::renderer::{self, Quad, Renderer as _};
use iced::advanced::widget::{self, Tree, Widget};
use iced::advanced::{Clipboard, Shell};
use iced::keyboard;
use iced::mouse;
use iced::widget::canvas;
use iced::window;
use iced::{Border, Element, Event, Length, Point, Rectangle, Shadow, Size, Vector, border};

use crate::annotation::AnnotationState;
use crate::app::{EditAnimation, EditKind};
use crate::engine::{Granularity, TILE, TileKey, page_pixels};
use crate::trace;
use crate::ui::order::{EditState, PageOrder};
use crate::ui::scrollbar::{self, LiquidThumb};
use crate::ui::theme::Palette;

use super::{CLICK_SLACK, SCROLLBAR_INSET, SCROLLBAR_WIDTH, Viewer, WHEEL_LINE};

/// Raw input from the page view, in viewport coordinates.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Interaction {
    Resized(Size),
    PresentationStep(i32),
    Scrolled {
        dx: f32,
        dy: f32,
    },
    TrackpadScrolled {
        dx: f32,
        dy: f32,
    },
    Panned {
        dx: f32,
        dy: f32,
    },
    Zoomed {
        factor: f32,
        at: Point,
    },
    Pressed {
        at: Point,
        granularity: Granularity,
        extend: bool,
        /// Stylus pressure at `at`, when the event came from a pen.
        pressure: Option<f32>,
    },
    Dragged {
        at: Point,
        /// Stylus pressure at `at`, when the event came from a pen.
        pressure: Option<f32>,
    },
    Released,
    /// Pressed and released in one place, once: after the [`Released`] of
    /// the same press.
    ///
    /// [`Released`]: Self::Released
    Clicked {
        at: Point,
    },
    ScrolledTo {
        fraction: f32,
    },
}

/// Read-only view of annotation state passed into the virtualized page widget.
#[derive(Clone, Copy)]
pub struct AnnotationOverlay<'a> {
    pub state: &'a AnnotationState,
    pub order: &'a PageOrder,
    pub edits: &'a EditState,
}

/// How the left button pans in the reader. Both are off in annotation mode.
#[derive(Debug, Clone, Copy, Default)]
pub struct HandInput {
    /// Space is held: the cursor is a hand before the button goes down.
    pub space: bool,
    /// The left button pans by default. The cursor stays normal until it is pressed.
    pub habit_pan: bool,
}

#[cfg(test)]
pub fn view<'a, Message: 'a>(
    viewer: &'a Viewer,
    palette: Palette,
    animation: Option<&'a EditAnimation>,
    on_interaction: impl Fn(Interaction) -> Message + 'a,
) -> Element<'a, Message> {
    view_with_annotations(
        viewer,
        palette,
        animation,
        None,
        HandInput::default(),
        on_interaction,
    )
}

pub fn view_with_annotations<'a, Message: 'a>(
    viewer: &'a Viewer,
    palette: Palette,
    animation: Option<&'a EditAnimation>,
    annotations: Option<AnnotationOverlay<'a>>,
    hand: HandInput,
    on_interaction: impl Fn(Interaction) -> Message + 'a,
) -> Element<'a, Message> {
    Element::new(View {
        viewer,
        palette,
        animation,
        annotations,
        hand,
        on_interaction: Box::new(on_interaction),
    })
}

struct View<'a, Message> {
    viewer: &'a Viewer,
    palette: Palette,
    animation: Option<&'a EditAnimation>,
    annotations: Option<AnnotationOverlay<'a>>,
    hand: HandInput,
    on_interaction: Box<dyn Fn(Interaction) -> Message + 'a>,
}

#[derive(Debug, Clone, Copy, Default, PartialEq)]
enum Drag {
    #[default]
    None,
    Select {
        /// Where the press fell, while a release would still make a click
        /// of it.
        click: Option<Point>,
    },
    /// Dragging the scrollbar thumb, grabbed this far below its top.
    Scrollbar {
        grab: f32,
    },
    Pan {
        last: Point,
        button: mouse::Button,
    },
    /// Left button may still be a click on text or a link. Movement turns it into a pan.
    Hand {
        origin: Point,
        last: Point,
        granularity: Granularity,
        extend: bool,
    },
}

#[derive(Default)]
struct State {
    size: Size,
    modifiers: keyboard::Modifiers,
    drag: Drag,
    last_click: Option<click::Click>,
    /// Click record from before a hand-press, restored if that press becomes a pan.
    hand_click_before: Option<click::Click>,
    wheel_accel: crate::ui::WheelAccel,
    precision_lines: crate::ui::PrecisionLineTracker,
    /// Page and comment index under the cursor, so entering or leaving one redraws.
    comment_hover: Option<(u32, u32)>,
    /// Page-space point where the cursor entered the current comment. The bubble
    /// stays on the highlight instead of chasing the pointer, including while scrolling.
    comment_anchor: Option<Point>,
    /// Latest `CursorMoved` position in window coordinates. A pen batch can
    /// contain moves after the press, and the shell cursor is only the end of
    /// that batch, so the press uses this position.
    event_cursor: Option<Point>,
    liquid_thumb: LiquidThumb,
}

impl<Message> View<'_, Message> {
    fn hand_ready(&self) -> bool {
        (self.hand.space || self.hand.habit_pan)
            && !self.viewer.presenting
            && !self
                .annotations
                .is_some_and(|overlay| overlay.state.mode_open)
    }

    fn comment_hover_changed(&self, state: &mut State, at: Option<Point>) -> bool {
        let next = at.filter(|_| !self.viewer.presenting).and_then(|point| {
            if let Some(target) = self.viewer.comment_target(point) {
                if state
                    .comment_hover
                    .is_some_and(|held| self.viewer.same_comment(held, target))
                {
                    state.comment_hover
                } else {
                    Some(target)
                }
            } else if let Some(held) = state.comment_hover
                && self.viewer.comment_near(held, point, 8.0)
            {
                Some(held)
            } else {
                None
            }
        });
        if state.comment_hover == next {
            false
        } else {
            state.comment_hover = next;
            state.comment_anchor =
                next.and_then(|_| at.and_then(|point| self.viewer.page_anchor_at(point)));
            true
        }
    }

    fn scrollbar_hit(&self, position: Point, size: Size) -> bool {
        self.viewer.scrollbar().is_some_and(|thumb| {
            // Keep track-jump behavior on the original narrow rail and expand
            // only the thumb's hit area, not the adjacent text-selection area.
            position.x >= size.width - SCROLLBAR_WIDTH - 2.0 * SCROLLBAR_INSET
                || scrollbar::thumb_hit_rect(thumb, size).contains(position)
        })
    }

    fn update_liquid(
        &self,
        state: &mut State,
        bounds: Rectangle,
        pointer: Option<Point>,
        now: std::time::Instant,
    ) -> bool {
        let thumb = self.viewer.scrollbar();
        let dragging = matches!(state.drag, Drag::Scrollbar { .. });
        let pointer = pointer.map(|p| Point::new(p.x - bounds.x, p.y - bounds.y));
        let pointer = if dragging {
            pointer
        } else if state.drag == Drag::None {
            pointer.filter(|p| {
                thumb.is_some_and(|bar| scrollbar::thumb_hit_rect(bar, bounds.size()).contains(*p))
            })
        } else {
            None
        };
        state.liquid_thumb.update(thumb, pointer, dragging, now)
    }

    fn scroll_fraction(&self, thumb: Rectangle, y: f32, grab: f32) -> f32 {
        let track = self.viewer.viewport.height - 2.0 * SCROLLBAR_INSET - thumb.height;

        if track <= 0.0 {
            0.0
        } else {
            (y - grab - SCROLLBAR_INSET) / track
        }
    }
}

impl<Message> Widget<Message, iced::Theme, iced::Renderer> for View<'_, Message> {
    fn tag(&self) -> widget::tree::Tag {
        widget::tree::Tag::of::<State>()
    }

    fn state(&self) -> widget::tree::State {
        widget::tree::State::new(State::default())
    }

    fn size(&self) -> Size<Length> {
        Size::new(Length::Fill, Length::Fill)
    }

    fn layout(
        &mut self,
        _tree: &mut Tree,
        _renderer: &iced::Renderer,
        limits: &layout::Limits,
    ) -> layout::Node {
        layout::Node::new(limits.max())
    }

    fn update(
        &mut self,
        tree: &mut Tree,
        event: &Event,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        _renderer: &iced::Renderer,
        _clipboard: &mut dyn Clipboard,
        shell: &mut Shell<'_, Message>,
        _viewport: &Rectangle,
    ) {
        let state = tree.state.downcast_mut::<State>();
        let bounds = layout.bounds();
        let mut redraw_comment = false;
        let local = |point: Point| Point::new(point.x - bounds.x, point.y - bounds.y);
        let mut publish = |interaction| shell.publish((self.on_interaction)(interaction));

        match event {
            Event::Window(window::Event::RedrawRequested(_)) => {
                trace::mark("first redraw of the page view");

                if state.size != bounds.size() {
                    state.size = bounds.size();
                    publish(Interaction::Resized(bounds.size()));
                }
            }
            Event::Window(window::Event::Unfocused) => {
                if matches!(state.drag, Drag::Pan { .. } | Drag::Hand { .. }) {
                    crate::app::native_window::set_grabbing_cursor(false);
                }
                if state.drag != Drag::None {
                    shell.request_redraw();
                }
                state.drag = Drag::None;
                state.last_click = None;
                state.modifiers = keyboard::Modifiers::default();
            }
            Event::Keyboard(keyboard::Event::ModifiersChanged(modifiers)) => {
                if state.modifiers != *modifiers {
                    state.modifiers = *modifiers;
                    if self.annotations.is_some_and(|o| o.state.mode_open) {
                        shell.request_redraw();
                    }
                }
            }
            Event::Mouse(mouse::Event::WheelScrolled { delta }) if self.viewer.presenting => {
                state.drag = Drag::None;
                let dy = match *delta {
                    mouse::ScrollDelta::Lines { y, .. } => y * WHEEL_LINE,
                    mouse::ScrollDelta::Pixels { y, .. } => y,
                };
                if dy != 0.0 {
                    publish(Interaction::PresentationStep(if dy < 0.0 { 1 } else { -1 }));
                }
                shell.capture_event();
            }
            Event::Mouse(mouse::Event::WheelScrolled { delta }) => {
                if matches!(state.drag, Drag::Pan { .. } | Drag::Hand { .. }) {
                    shell.capture_event();
                    return;
                }
                let Some(position) = cursor.position_in(bounds) else {
                    return;
                };

                let now = std::time::Instant::now();
                let precision_lines = state.precision_lines.observe(*delta, now);
                let is_lines =
                    matches!(delta, mouse::ScrollDelta::Lines { .. }) && !precision_lines;
                let should_zoom = if self.viewer.wheel_zoom_default && is_lines {
                    !state.modifiers.command()
                } else {
                    state.modifiers.command()
                };
                if should_zoom {
                    state.wheel_accel.reset();
                    publish(Interaction::Zoomed {
                        factor: super::wheel_zoom_factor(*delta),
                        at: position,
                    });
                } else {
                    let (dx, dy) = match *delta {
                        mouse::ScrollDelta::Lines { x, y } => {
                            let mode = crate::ui::system_wheel_scroll_mode();
                            if precision_lines {
                                state.wheel_accel.reset();
                                (
                                    x * crate::ui::wheel_scroll_step(mode, bounds.width),
                                    y * crate::ui::wheel_scroll_step(mode, bounds.height),
                                )
                            } else {
                                let notches = if y.abs() >= x.abs() { y } else { x };
                                let gain = if notches != 0.0
                                    && matches!(mode, crate::ui::WheelScrollMode::Lines(_))
                                {
                                    state.wheel_accel.scale(notches, now)
                                } else {
                                    state.wheel_accel.reset();
                                    1.0
                                };
                                (
                                    x * crate::ui::wheel_scroll_step(mode, bounds.width) * gain,
                                    y * crate::ui::wheel_scroll_step(mode, bounds.height) * gain,
                                )
                            }
                        }
                        mouse::ScrollDelta::Pixels { x, y } => (x, y),
                    };
                    let (scroll_dx, scroll_dy) = if state.modifiers.shift() {
                        let horizontal = if dx != 0.0 { dx } else { dy };
                        (-horizontal, 0.0)
                    } else {
                        (-dx, -dy)
                    };
                    if is_lines {
                        publish(Interaction::Scrolled {
                            dx: scroll_dx,
                            dy: scroll_dy,
                        });
                    } else {
                        publish(Interaction::TrackpadScrolled {
                            dx: scroll_dx,
                            dy: scroll_dy,
                        });
                    }
                }

                shell.capture_event();
            }
            Event::Mouse(mouse::Event::ButtonPressed(mouse::Button::Middle))
                if self.viewer.presenting =>
            {
                state.drag = Drag::None;
                state.last_click = None;
                if self.viewer.page_count() > 0 {
                    publish(Interaction::PresentationStep(1));
                }
                shell.capture_event();
            }
            Event::Mouse(mouse::Event::ButtonPressed(mouse::Button::Middle)) => {
                if state.drag != Drag::None || self.viewer.page_count() == 0 {
                    return;
                }
                let Some(position) = cursor.position_over(bounds) else {
                    return;
                };
                state.drag = Drag::Pan {
                    last: position,
                    button: mouse::Button::Middle,
                };
                state.last_click = None;
                crate::app::native_window::set_grabbing_cursor(true);
                publish(Interaction::Panned { dx: 0.0, dy: 0.0 });
                shell.capture_event();
            }
            Event::Mouse(mouse::Event::ButtonReleased(mouse::Button::Middle))
                if self.viewer.presenting =>
            {
                state.drag = Drag::None;
                crate::app::native_window::set_grabbing_cursor(false);
                shell.capture_event();
            }
            Event::Mouse(mouse::Event::ButtonReleased(mouse::Button::Middle))
                if matches!(
                    state.drag,
                    Drag::Pan {
                        button: mouse::Button::Middle,
                        ..
                    }
                ) =>
            {
                state.drag = Drag::None;
                crate::app::native_window::set_grabbing_cursor(false);
                shell.request_redraw();
                shell.capture_event();
            }
            Event::Mouse(mouse::Event::ButtonPressed(mouse::Button::Left)) => {
                if matches!(state.drag, Drag::Pan { .. } | Drag::Hand { .. }) {
                    shell.capture_event();
                    return;
                }
                // A mouse press keeps using the shell cursor, the same point as
                // before stylus support. A pen batch can move again after the
                // press, and the shell cursor is only the end of that batch, so
                // a press adopts the event cursor only when a pressure sample
                // sits on it.
                let shell_pos = cursor.position().filter(|point| bounds.contains(*point));
                let pen_pos = state.event_cursor.filter(|point| {
                    bounds.contains(*point) && iced_winit::stylus::pressure_near(*point).is_some()
                });
                let Some(window_pos) = pen_pos.or(shell_pos) else {
                    return;
                };
                let position = local(window_pos);
                let pressure = iced_winit::stylus::pressure_near(window_pos);

                let thumb = self.viewer.scrollbar();
                let in_gutter = self.scrollbar_hit(position, bounds.size());

                match thumb {
                    Some(thumb) if in_gutter => {
                        let grab = if position.y >= thumb.y && position.y <= thumb.y + thumb.height
                        {
                            position.y - thumb.y
                        } else {
                            // Clicking the track jumps the thumb under the cursor.
                            let grab = thumb.height / 2.0;
                            publish(Interaction::ScrolledTo {
                                fraction: self.scroll_fraction(thumb, position.y, grab),
                            });
                            grab
                        };

                        state.drag = Drag::Scrollbar { grab };
                    }
                    // Pan habit keeps drag-selection on text. Space is an explicit hand
                    // and still pans, including when the press starts on a word.
                    _ if self.hand_ready()
                        && !(self.hand.habit_pan
                            && !self.hand.space
                            && self.viewer.is_over_text(position)) =>
                    {
                        let window_at = window_pos;
                        let on_text_or_link = self.viewer.link_at(position).is_some()
                            || self.viewer.is_over_text(position);
                        if on_text_or_link {
                            let click =
                                click::Click::new(position, mouse::Button::Left, state.last_click);
                            state.hand_click_before = state.last_click;
                            state.last_click = Some(click);
                            state.drag = Drag::Hand {
                                origin: position,
                                last: window_at,
                                granularity: match click.kind() {
                                    click::Kind::Single => Granularity::Char,
                                    click::Kind::Double => Granularity::Word,
                                    click::Kind::Triple => Granularity::Line,
                                },
                                extend: state.modifiers.shift(),
                            };
                        } else {
                            state.drag = Drag::Pan {
                                last: window_at,
                                button: mouse::Button::Left,
                            };
                            state.last_click = None;
                            crate::app::native_window::set_grabbing_cursor(true);
                            publish(Interaction::Panned { dx: 0.0, dy: 0.0 });
                        }
                    }
                    _ => {
                        let click =
                            click::Click::new(position, mouse::Button::Left, state.last_click);

                        state.last_click = Some(click);
                        state.drag = Drag::Select {
                            click: (click.kind() == click::Kind::Single
                                && !state.modifiers.shift())
                            .then_some(position),
                        };

                        publish(Interaction::Pressed {
                            at: position,
                            granularity: match click.kind() {
                                click::Kind::Single => Granularity::Char,
                                click::Kind::Double => Granularity::Word,
                                click::Kind::Triple => Granularity::Line,
                            },
                            extend: state.modifiers.shift(),
                            pressure,
                        });
                    }
                }

                shell.capture_event();
            }
            Event::Mouse(mouse::Event::CursorMoved { position }) => {
                state.event_cursor = Some(*position);
                redraw_comment = self.comment_hover_changed(state, Some(local(*position)));
                if let Drag::Hand { origin, last, .. } = state.drag {
                    let at = local(*position);
                    if origin.distance(at) > CLICK_SLACK {
                        state.last_click = state.hand_click_before;
                        state.hand_click_before = None;
                        state.drag = Drag::Pan {
                            last: *position,
                            button: mouse::Button::Left,
                        };
                        crate::app::native_window::set_grabbing_cursor(true);
                        publish(Interaction::Panned {
                            dx: last.x - position.x,
                            dy: last.y - position.y,
                        });
                    }
                    shell.capture_event();
                } else {
                    match &mut state.drag {
                        Drag::Pan { last, .. } => {
                            publish(Interaction::Panned {
                                dx: last.x - position.x,
                                dy: last.y - position.y,
                            });
                            *last = *position;
                            shell.capture_event();
                        }
                        Drag::Hand { .. } => {}
                        Drag::Select { click } => {
                            let at = local(*position);

                            if click.is_some_and(|from| from.distance(at) > CLICK_SLACK) {
                                *click = None;
                            }

                            publish(Interaction::Dragged {
                                at,
                                pressure: iced_winit::stylus::pressure_near(*position),
                            });
                        }
                        Drag::Scrollbar { grab } => {
                            if let Some(thumb) = self.viewer.scrollbar() {
                                publish(Interaction::ScrolledTo {
                                    fraction: self.scroll_fraction(
                                        thumb,
                                        local(*position).y,
                                        *grab,
                                    ),
                                });
                            }
                            shell.capture_event();
                        }
                        Drag::None => {}
                    }
                }
            }
            Event::Mouse(mouse::Event::CursorLeft) => {
                state.event_cursor = None;
                redraw_comment = self.comment_hover_changed(state, None);
            }
            Event::Mouse(mouse::Event::ButtonReleased(mouse::Button::Left))
                if matches!(
                    state.drag,
                    Drag::Select { .. }
                        | Drag::Scrollbar { .. }
                        | Drag::Hand { .. }
                        | Drag::Pan {
                            button: mouse::Button::Left,
                            ..
                        }
                ) =>
            {
                let drag = std::mem::take(&mut state.drag);
                state.hand_click_before = None;
                if matches!(
                    drag,
                    Drag::Pan {
                        button: mouse::Button::Left,
                        ..
                    }
                ) {
                    crate::app::native_window::set_grabbing_cursor(false);
                    shell.request_redraw();
                    shell.capture_event();
                } else if let Drag::Hand {
                    origin,
                    granularity,
                    extend,
                    ..
                } = drag
                {
                    publish(Interaction::Pressed {
                        at: origin,
                        granularity,
                        extend,
                        pressure: None,
                    });
                    publish(Interaction::Released);
                    publish(Interaction::Clicked { at: origin });
                    shell.request_redraw();
                } else if matches!(drag, Drag::Scrollbar { .. }) {
                    shell.capture_event();
                } else {
                    publish(Interaction::Released);

                    if let Drag::Select { click: Some(at) } = drag {
                        publish(Interaction::Clicked { at });
                    }
                }
            }
            _ => {}
        }
        let now = match event {
            Event::Window(window::Event::RedrawRequested(now)) => *now,
            _ => std::time::Instant::now(),
        };
        let pointer = match event {
            Event::Mouse(mouse::Event::CursorLeft) | Event::Window(window::Event::Unfocused) => {
                None
            }
            Event::Mouse(mouse::Event::CursorMoved { position }) => Some(*position),
            _ => cursor.position(),
        };
        let changed = self.update_liquid(state, bounds, pointer, now);
        if redraw_comment || changed || state.liquid_thumb.is_animating() {
            shell.request_redraw();
        }
    }

    fn mouse_interaction(
        &self,
        tree: &Tree,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        _viewport: &Rectangle,
        _renderer: &iced::Renderer,
    ) -> mouse::Interaction {
        if self.viewer.cursor_hidden {
            return mouse::Interaction::Hidden;
        }
        let state = tree.state.downcast_ref::<State>();
        let bounds = layout.bounds();

        match state.drag {
            Drag::Pan { .. } | Drag::Hand { .. } => {
                crate::app::native_window::request_tool_cursor(
                    crate::app::native_window::CustomCursor::Grabbing,
                );
                return mouse::Interaction::Grabbing;
            }
            Drag::Select { click: None } => {
                if let Some(overlay) = self.annotations
                    && !self.viewer.presenting
                    && overlay.state.is_dragging()
                    && let Some(resolved) =
                        overlay.state.hover_cursor_with_mods(None, state.modifiers)
                {
                    crate::app::native_window::request_tool_cursor(resolved.custom);
                    return resolved.interaction;
                }
                return mouse::Interaction::Text;
            }
            Drag::Scrollbar { .. } => return mouse::Interaction::Idle,
            // A press that may yet be a click shows what is under it.
            Drag::Select { click: Some(_) } | Drag::None => {}
        }

        let Some(position) = cursor.position_in(bounds) else {
            return mouse::Interaction::None;
        };

        let in_gutter = self.scrollbar_hit(position, bounds.size());

        if in_gutter {
            return mouse::Interaction::Idle;
        }

        if self.hand.space && self.hand_ready() && matches!(state.drag, Drag::None) {
            crate::app::native_window::request_tool_cursor(
                crate::app::native_window::CustomCursor::Grabbing,
            );
            return mouse::Interaction::Grabbing;
        }

        if let Some(overlay) = self.annotations
            && !self.viewer.presenting
            && overlay.state.mode_open
        {
            let hit = self
                .viewer
                .page_at_screen(position)
                .map(|(page, rect, page_size)| {
                    let source = overlay.order.source_at(page);
                    let rotation = overlay.edits.rotation_of(source);
                    let crop = overlay
                        .edits
                        .crop_of(source)
                        .unwrap_or(crate::engine::NormalizedCrop::FULL);
                    let view = crate::annotation::geometry::PageView::new(
                        rect,
                        Size::new(page_size.width, page_size.height),
                        rotation,
                        crop,
                    );
                    crate::annotation::state::make_page_hit(source, view, position)
                });
            let over_text = self.viewer.is_over_text(position);
            if let Some(resolved) = overlay
                .state
                .hover_cursor_for(hit, state.modifiers, over_text)
            {
                crate::app::native_window::request_tool_cursor(resolved.custom);
                return resolved.interaction;
            }
        }

        if self.viewer.link_at(position).is_some() {
            mouse::Interaction::Pointer
        } else if self.viewer.is_over_text(position) {
            mouse::Interaction::Text
        } else {
            // In annotation mode, empty canvas/paper uses our dedicated VectorCraft
            // `SelectionArrow` so it matches `SelectionMove`/`SelectionCopy` size
            // identically and gives a clear visual cue that annotation mode is active.
            if let Some(overlay) = self.annotations
                && !self.viewer.presenting
                && overlay.state.mode_open
            {
                crate::app::native_window::request_tool_cursor(
                    crate::app::native_window::CustomCursor::SelectionArrow,
                );
            }
            mouse::Interaction::Idle
        }
    }

    fn draw(
        &self,
        tree: &Tree,
        renderer: &mut iced::Renderer,
        _theme: &iced::Theme,
        _style: &renderer::Style,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        _viewport: &Rectangle,
    ) {
        let viewer = self.viewer;
        let state = tree.state.downcast_ref::<State>();
        let bounds = layout.bounds();

        if viewer.doc.is_none() || viewer.viewport.height <= 0.0 {
            return;
        }

        let origin = Vector::new(bounds.x, bounds.y);
        let scale = viewer.device_scale();
        let device = viewer.scale_factor;
        let top = viewer.scroll_y;
        let bottom = top + viewer.viewport.height as f64;
        let pages = viewer.visible_pages();

        let snapped_bounds = {
            let left = (bounds.x * device).ceil();
            let top = (bounds.y * device).ceil();
            let right = ((bounds.x + bounds.width) * device).floor().max(left);
            let bottom = ((bounds.y + bounds.height) * device).floor().max(top);
            Rectangle {
                x: left / device,
                y: top / device,
                width: (right - left) / device,
                height: (bottom - top) / device,
            }
        };

        renderer.with_layer(bounds, |renderer| {
            for page in pages.clone() {
                let rotating = self
                    .animation
                    .and_then(|animation| animation.rotation(page))
                    .filter(|page| page.has_image());
                if rotating.is_some() {
                    continue;
                }
                let target = viewer.page_rect(page);
                let raw_rect = self
                    .animation
                    .map_or(target, |animation| animation.reader_rect(page, target))
                    + origin;
                let rect_x_px = (raw_rect.x * device).round();
                let rect_y_px = (raw_rect.y * device).round();
                let rect = Rectangle {
                    x: rect_x_px / device,
                    y: rect_y_px / device,
                    width: raw_rect.width,
                    height: raw_rect.height,
                };
                let (cols, rows) = viewer.tile_range(page, scale, top, bottom);
                let tile_at = |col, row, scale: f32| {
                    viewer.tiles.peek(&TileKey {
                        page,
                        scale: scale.to_bits(),
                        col,
                        row,
                    })
                };

                let complete = rows
                    .clone()
                    .all(|row| cols.clone().all(|col| tile_at(col, row, scale).is_some()));

                renderer.fill_quad(
                    Quad {
                        bounds: rect,
                        border: Border::default(),
                        shadow: Shadow {
                            color: self.palette.shadow,
                            offset: Vector::new(0.0, 1.0),
                            blur_radius: 10.0,
                        },
                        snap: true,
                    },
                    viewer.paper_color(),
                );

                let fallback = if complete {
                    None
                } else {
                    viewer.fallback_scale(page)
                };

                if complete {
                    let (page_width, page_height) = page_pixels(viewer.size(page), scale);
                    let exact_pixel_fit = (rect.width * device - page_width as f32).abs() < 0.5
                        && (rect.height * device - page_height as f32).abs() < 0.5;
                    let filter = if exact_pixel_fit {
                        image::FilterMethod::Nearest
                    } else {
                        image::FilterMethod::Linear
                    };
                    let clip = if exact_pixel_fit {
                        snapped_bounds
                    } else {
                        bounds
                    };

                    for row in rows {
                        for col in cols.clone() {
                            if let Some(tile) = tile_at(col, row, scale) {
                                let x = col as u32 * TILE;
                                let y = row as u32 * TILE;

                                renderer.draw_image(
                                    image::Image::new(tile.handle.clone())
                                        .filter_method(filter)
                                        .snap(true),
                                    Rectangle {
                                        x: (rect_x_px + x as f32) / device,
                                        y: (rect_y_px + y as f32) / device,
                                        width: (page_width - x).min(TILE) as f32 / device,
                                        height: (page_height - y).min(TILE) as f32 / device,
                                    },
                                    clip,
                                );
                            }
                        }
                    }
                } else {
                    // Until every visible tile arrives, paint one old page
                    // rather than interleaving old and new tile resolutions.
                    if let Some(thumbnail) = viewer.thumbnails.peek(&page) {
                        renderer.draw_image(image::Image::new(thumbnail.clone()), rect, bounds);
                    }

                    if let Some(stale) = fallback {
                        let (stale_cols, stale_rows) = viewer.tile_range(page, stale, top, bottom);
                        let (stale_width, stale_height) = page_pixels(viewer.size(page), stale);
                        let step_x = rect.width / stale_width as f32;
                        let step_y = rect.height / stale_height as f32;

                        for row in stale_rows {
                            for col in stale_cols.clone() {
                                if let Some(tile) = tile_at(col, row, stale) {
                                    let x = (col as u32 * TILE) as f32;
                                    let y = (row as u32 * TILE) as f32;
                                    let width = (stale_width as f32 - x).min(TILE as f32);
                                    let height = (stale_height as f32 - y).min(TILE as f32);

                                    renderer.draw_image(
                                        image::Image::new(tile.handle.clone()),
                                        Rectangle {
                                            x: rect.x + x * step_x,
                                            y: rect.y + y * step_y,
                                            width: width * step_x,
                                            height: height * step_y,
                                        },
                                        bounds,
                                    );
                                }
                            }
                        }
                    }
                }
            }
        });

        if let Some(animation) = self.animation {
            renderer.with_translation(origin, |renderer| {
                let mut frame = canvas::Frame::new(renderer, bounds.size());
                for page in &animation.pages {
                    if !page.has_image() {
                        continue;
                    }
                    let target = match animation.kind {
                        EditKind::Rotate => {
                            let Some(slot) = page.to_slot.filter(|slot| pages.contains(slot))
                            else {
                                continue;
                            };
                            viewer.page_rect(slot)
                        }
                        EditKind::Delete => page.snapshot.rect,
                    };
                    let old = page.snapshot.rect;
                    let source = page.source;
                    let thumbnail = page.snapshot.thumbnail.clone();
                    let tiles = page.snapshot.tiles.clone();
                    let ink_view = self.annotations.map(|overlay| {
                        (
                            overlay,
                            crate::annotation::geometry::PageView::new(
                                old,
                                page.old_page_points,
                                page.old_rotation,
                                page.old_crop,
                            ),
                        )
                    });
                    animation.with_motion(&mut frame, page, old, target, |frame, transform| {
                        if let Some(thumbnail) = thumbnail {
                            frame.draw_image(
                                old,
                                image::Image::new(thumbnail).opacity(transform.opacity),
                            );
                        }
                        for (tile, handle) in tiles {
                            frame.draw_image(
                                tile,
                                image::Image::new(handle)
                                    .opacity(transform.opacity)
                                    .snap(true),
                            );
                        }
                        if let Some((overlay, view)) = ink_view {
                            crate::annotation::plate::paint_rigid_ink(
                                frame,
                                overlay.state,
                                source,
                                view,
                                transform.opacity,
                            );
                        }
                    });
                }
                renderer.draw_geometry(frame.into_geometry());
            });
        }

        // A second layer, so these paint above the page images.
        renderer.with_layer(bounds, |renderer| {
            for page in pages.clone() {
                let target = viewer.page_rect(page);
                let rect = self
                    .animation
                    .map_or(target, |animation| animation.reader_rect(page, target))
                    + origin;
                let size = viewer.size(page);
                let (sx, sy) = (rect.width / size.width, rect.height / size.height);

                let (first, matches) = viewer.matches_on(page);

                for (index, found) in matches.iter().enumerate() {
                    let current = viewer.current == Some(first + index);

                    for highlight in &found.rects {
                        renderer.fill_quad(
                            Quad {
                                bounds: Rectangle {
                                    x: rect.x + highlight.x0 * sx,
                                    y: rect.y + highlight.y0 * sy,
                                    width: highlight.width() * sx,
                                    height: highlight.height() * sy,
                                },
                                border: border::rounded(2.0),
                                ..Quad::default()
                            },
                            if current {
                                self.palette.found_current
                            } else {
                                self.palette.found
                            },
                        );
                    }
                }

                for highlight in viewer.selection_rects(page) {
                    renderer.fill_quad(
                        Quad {
                            bounds: Rectangle {
                                x: rect.x + highlight.x0 * sx,
                                y: rect.y + highlight.y0 * sy,
                                width: highlight.width() * sx,
                                height: highlight.height() * sy,
                            },
                            ..Quad::default()
                        },
                        self.palette.selection,
                    );
                }
            }

            if let Some(overlay) = self.annotations
                && overlay.state.visible
            {
                let mut selected_to_draw = None;
                let show_selection = overlay.state.mode_open && !viewer.presenting;
                let viewport_local = Rectangle::with_size(bounds.size());

                renderer.with_translation(origin, |renderer| {
                    for page in pages.clone() {
                        if self
                            .animation
                            .and_then(|animation| animation.rotation(page))
                            .is_some_and(crate::app::PageEditAnimation::has_image)
                        {
                            continue;
                        }
                        let target = viewer.page_rect(page);
                        let rect = self
                            .animation
                            .map_or(target, |animation| animation.reader_rect(page, target));
                        // Skip pages outside the viewport (e.g. the previous page sitting
                        // flush at `y + height == 0` after `go_to_page`, or an off-screen
                        // column when zoomed horizontally). Submitting each visible page
                        // and the selection overlay in its own `canvas::Frame` also isolates
                        // their `triangle::Item::Group`s so a sub-pixel clipped mesh can
                        // never hit `iced_wgpu 0.14.0`'s `index_offset` desync bug.
                        if rect.intersection(&viewport_local).is_none() {
                            continue;
                        }
                        let source = overlay.order.source_at(page);
                        if !crate::annotation::render::page_has_content(overlay.state, source) {
                            continue;
                        }
                        let rotation = overlay.edits.rotation_of(source);
                        let crop = overlay
                            .edits
                            .crop_of(source)
                            .unwrap_or(crate::engine::NormalizedCrop::FULL);
                        let size = viewer.size(page);
                        let page_points = Size::new(size.width, size.height);
                        let view = crate::annotation::geometry::PageView::new(
                            rect,
                            page_points,
                            rotation,
                            crop,
                        );
                        let mut page_frame = canvas::Frame::new(renderer, bounds.size());
                        if let Some(selected) = crate::annotation::render::draw_page_annotations(
                            &mut page_frame,
                            overlay.state,
                            source,
                            view,
                            show_selection,
                        ) {
                            selected_to_draw = Some((selected, view));
                        }
                        renderer.draw_geometry(page_frame.into_geometry());
                    }

                    if let Some((selected, view)) = selected_to_draw {
                        let mut selection_frame = canvas::Frame::new(renderer, bounds.size());
                        crate::annotation::render::draw_selection_overlay(
                            &mut selection_frame,
                            selected,
                            view,
                            overlay.state.active_tool == crate::annotation::tool::ToolId::Scale,
                        );
                        renderer.draw_geometry(selection_frame.into_geometry());
                    }
                });
            }

            if matches!(state.drag, Drag::None)
                && !viewer.presenting
                && let Some(anchor) = state.comment_anchor
                && let Some((page, index)) = state.comment_hover
                && let Some(text) = viewer.comment_text(page, index)
            {
                let at = viewer.page_to_viewport(page, anchor.x, anchor.y);
                let on_screen = at.x >= -48.0
                    && at.x <= bounds.width + 48.0
                    && at.y >= -48.0
                    && at.y <= bounds.height + 48.0;
                if on_screen {
                    paint_comment(renderer, bounds, at, text);
                }
            }

            if let Some(thumb) = viewer.scrollbar() {
                let engaged = matches!(state.drag, Drag::Scrollbar { .. })
                    || (state.drag == Drag::None
                        && cursor.position_in(bounds).is_some_and(|position| {
                            scrollbar::thumb_hit_rect(thumb, bounds.size()).contains(position)
                        }));
                let color = if engaged {
                    iced::theme::palette::mix(self.palette.scrollbar, self.palette.text, 0.25)
                } else {
                    self.palette.scrollbar
                };
                if state.liquid_thumb.has_bulge(thumb) {
                    renderer.with_translation(origin, |renderer| {
                        let mut frame = canvas::Frame::new(renderer, bounds.size());
                        state.liquid_thumb.paint(&mut frame, thumb, color);
                        renderer.draw_geometry(frame.into_geometry());
                    });
                } else {
                    renderer.fill_quad(
                        Quad {
                            bounds: thumb + origin,
                            border: border::rounded(SCROLLBAR_WIDTH / 2.0),
                            ..Quad::default()
                        },
                        color,
                    );
                }
            }
        });
    }
}

fn paint_comment(renderer: &mut iced::Renderer, bounds: Rectangle, at: Point, text: &str) {
    use crate::annotation::bubble::{self, BubbleSide, BubbleTail};
    use crate::annotation::model::AnnotationStyle;

    const FONT: f32 = 14.0;
    let metrics = bubble::BubbleMetrics::for_font(FONT);
    let max_body = 280.0_f32
        .min(bounds.width - 24.0)
        .max(metrics.font_px * 6.0);
    let (content, body_size) = comment_bubble(text, FONT, max_body);
    let cursor = Point::new(bounds.x + at.x, bounds.y + at.y);
    let space_above = cursor.y - bounds.y;
    let space_below = bounds.y + bounds.height - cursor.y;
    let side = if space_above >= space_below {
        BubbleSide::Bottom
    } else {
        BubbleSide::Top
    };
    let gap = 10.0;
    let tip = match side {
        BubbleSide::Bottom => Point::new(cursor.x, cursor.y - gap),
        _ => Point::new(cursor.x, cursor.y + gap),
    };
    let tail = BubbleTail { side, offset: 0.5 };
    let mut origin = bubble::body_tl_for_tip(tip, body_size, tail, metrics);
    let margin = 8.0;
    let min_x = bounds.x + margin;
    let max_x = (bounds.x + bounds.width - margin - body_size.width).max(min_x);
    origin.x = origin.x.clamp(min_x, max_x);
    let beak = metrics.beak_h;
    let (min_y, max_y) = match side {
        BubbleSide::Bottom => (
            bounds.y + margin,
            (bounds.y + bounds.height - margin - beak - body_size.height).max(bounds.y + margin),
        ),
        _ => (
            bounds.y + margin + beak,
            (bounds.y + bounds.height - margin - body_size.height).max(bounds.y + margin + beak),
        ),
    };
    origin.y = origin.y.clamp(min_y, max_y);
    let offset = if body_size.width > 1.0 {
        ((tip.x - origin.x) / body_size.width).clamp(0.12, 0.88)
    } else {
        0.5
    };
    let body = Rectangle::new(origin, body_size);
    let mut frame = canvas::Frame::new(
        renderer,
        Size::new(bounds.x + bounds.width, bounds.y + bounds.height),
    );
    bubble::draw_bubble(
        &mut frame,
        body,
        BubbleTail { side, offset },
        &content,
        FONT,
        true,
        AnnotationStyle::default_bubble(),
    );
    renderer.draw_geometry(frame.into_geometry());
}

/// Sizes a comment like a bubble annotation: hug short notes, wrap long ones, and stop at eight lines.
fn comment_bubble(text: &str, font_px: f32, max_body: f32) -> (String, Size) {
    use crate::annotation::bubble::{self, BubbleMetrics};

    let metrics = BubbleMetrics::for_font(font_px);
    let max_h = metrics.pad_y * 2.0 + metrics.row_h * 8.0;
    let mut content = text.trim().to_string();
    if content.is_empty() {
        content.push(' ');
    }
    for _ in 0..6 {
        let natural = bubble::layout_bubble_cached(&content, font_px, None, 0.0);
        let layout = if natural.body_size.width > max_body {
            bubble::layout_bubble_cached(&content, font_px, Some(max_body), 0.0)
        } else {
            natural
        };
        if layout.body_size.height <= max_h + 0.5 || content.chars().count() <= 12 {
            return (content, layout.body_size);
        }
        let keep = (content.chars().count() * 2 / 3).max(12);
        content = content.chars().take(keep).collect();
        content.push('…');
    }
    let layout = bubble::layout_bubble_cached(&content, font_px, Some(max_body), 0.0);
    (content, layout.body_size)
}
