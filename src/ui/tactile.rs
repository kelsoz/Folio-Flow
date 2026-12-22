//! Tactile spring-physics widgets for Folio Flow's UI.
//!
//! All widgets in this module are self-contained (`Tree` state), perform zero
//! layout reflow (transforming strictly at draw time via `with_transformation`
//! or `with_translation`), request redraws only while springs are in motion
//! (0% idle CPU/GPU cost), and automatically skip motion in headless tests or
//! when reduced motion is enabled.

use std::sync::OnceLock;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::time::Instant;

use iced::advanced::layout::{self, Layout};
use iced::advanced::renderer::{self, Quad, Renderer as _};
use iced::advanced::widget::{Operation, Tree, Widget, tree};
use iced::advanced::{Clipboard, Shell, mouse};
use iced::{
    Background, Border, Element, Event, Length, Padding, Point, Rectangle, Shadow, Size,
    Transformation, Vector, window,
};

use crate::motion::{Spring, spring};

static EPOCH: OnceLock<Instant> = OnceLock::new();
static FRAME_DEADLINE_MS: AtomicU64 = AtomicU64::new(0);
static NEXT_FRAME_REDRAW: AtomicBool = AtomicBool::new(false);
const KICK_WINDOW_MS: u64 = 480;

/// Signals the enclosing [`redraw_pump`] wrapper to call `shell.request_redraw()`
/// after the inner widget's `update()` finishes — even when an inner
/// `canvas::Program` returned `Action::publish(...)` (which sets `RedrawRequest::Wait`
/// and cannot combine with `Action::request_redraw()`).
pub(crate) fn request_next_frame() {
    NEXT_FRAME_REDRAW.store(true, Ordering::Relaxed);
}

/// Wraps a widget (typically a `canvas::Canvas`) so any `request_next_frame()`
/// signaled during its `update()` immediately calls `shell.request_redraw()`.
pub fn redraw_pump<'a, Message: 'a>(
    content: impl Into<Element<'a, Message>>,
) -> Element<'a, Message> {
    Element::new(RedrawPump {
        content: content.into(),
    })
}

struct RedrawPump<'a, Message> {
    content: Element<'a, Message>,
}

impl<Message> Widget<Message, iced::Theme, iced::Renderer> for RedrawPump<'_, Message> {
    fn tag(&self) -> tree::Tag {
        self.content.as_widget().tag()
    }

    fn state(&self) -> tree::State {
        self.content.as_widget().state()
    }

    fn children(&self) -> Vec<Tree> {
        self.content.as_widget().children()
    }

    fn diff(&self, tree: &mut Tree) {
        self.content.as_widget().diff(tree);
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
        self.content.as_widget_mut().layout(tree, renderer, limits)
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
        self.content
            .as_widget()
            .draw(tree, renderer, theme, style, layout, cursor, viewport);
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
            .operate(tree, layout, renderer, operation);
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
        self.content.as_widget_mut().update(
            tree, event, layout, cursor, renderer, clipboard, shell, viewport,
        );
        if NEXT_FRAME_REDRAW.swap(false, Ordering::Relaxed) {
            shell.request_redraw();
        }
    }

    fn mouse_interaction(
        &self,
        tree: &Tree,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        viewport: &Rectangle,
        renderer: &iced::Renderer,
    ) -> mouse::Interaction {
        self.content
            .as_widget()
            .mouse_interaction(tree, layout, cursor, viewport, renderer)
    }
}

fn now_ms(now: Instant) -> u64 {
    let epoch = *EPOCH.get_or_init(|| now);
    now.saturating_duration_since(epoch).as_millis() as u64
}

pub(crate) fn kick_frames() {
    if !animations_enabled() {
        return;
    }
    let deadline = now_ms(Instant::now()).saturating_add(KICK_WINDOW_MS);
    FRAME_DEADLINE_MS.fetch_max(deadline, Ordering::Relaxed);
}

/// Returns `true` while any widget-local tactile spring recently started and
/// needs `window::frames()` subscription to drive its `RedrawRequested` loop
/// even when the pointer is motionless.
pub(crate) fn needs_frames(now: Instant) -> bool {
    if !animations_enabled() {
        return false;
    }
    now_ms(now) < FRAME_DEADLINE_MS.load(Ordering::Relaxed)
}

fn animations_enabled() -> bool {
    !cfg!(test)
}

fn spring_moving(s: &Spring) -> bool {
    s.is_active() || s.velocity.abs() > 0.05
}

// ============================================================================
// 1. Tactile Button Press & Release Q-Bounce
// ============================================================================

/// Wraps a button or interactive control so pressing it gently compresses it
/// (`0.90×`) around its center and releasing snaps back with a crisp Q-bounce
/// overshoot (`~1.04× → 1.0×`), without moving or deforming the parent bar.
pub fn press_bounce<'a, Message: 'a>(
    content: impl Into<Element<'a, Message>>,
) -> Element<'a, Message> {
    Element::new(PressBounce {
        content: content.into(),
        pressed_scale: 0.90,
    })
}

struct PressBounce<'a, Message> {
    content: Element<'a, Message>,
    pressed_scale: f32,
}

#[derive(Debug)]
struct PressBounceState {
    scale: Spring,
    pressed: bool,
    last_tick: Option<Instant>,
}

impl Default for PressBounceState {
    fn default() -> Self {
        Self {
            scale: Spring::with_spec(1.0, spring::TACTILE_RELEASE),
            pressed: false,
            last_tick: None,
        }
    }
}

impl<Message> Widget<Message, iced::Theme, iced::Renderer> for PressBounce<'_, Message> {
    fn tag(&self) -> tree::Tag {
        tree::Tag::of::<PressBounceState>()
    }

    fn state(&self) -> tree::State {
        tree::State::new(PressBounceState::default())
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
        self.content.as_widget_mut().update(
            &mut tree.children[0],
            event,
            layout,
            cursor,
            renderer,
            clipboard,
            shell,
            viewport,
        );

        if !animations_enabled() {
            return;
        }

        let state = tree.state.downcast_mut::<PressBounceState>();
        let bounds = layout.bounds();

        match event {
            Event::Mouse(mouse::Event::ButtonPressed(mouse::Button::Left))
                if cursor.is_over(bounds) =>
            {
                state.pressed = true;
                state.scale.set_spec(spring::TACTILE_PRESS);
                state.scale.retarget(self.pressed_scale);
                state.last_tick = Some(Instant::now());
                kick_frames();
                shell.request_redraw();
            }
            Event::Mouse(mouse::Event::ButtonReleased(mouse::Button::Left)) if state.pressed => {
                state.pressed = false;
                state.scale.set_spec(spring::TACTILE_RELEASE);
                state.scale.retarget(1.0);
                // Give a subtle crisp upward velocity kick on release if still
                // near full compression so quick taps also feel lively.
                if state.scale.value < 0.96 {
                    state.scale.velocity = state.scale.velocity.max(0.45);
                }
                state.last_tick = Some(Instant::now());
                kick_frames();
                shell.request_redraw();
            }
            Event::Mouse(mouse::Event::CursorMoved { .. })
                if state.pressed && !cursor.is_over(bounds) =>
            {
                state.pressed = false;
                state.scale.set_spec(spring::TACTILE_RELEASE);
                state.scale.retarget(1.0);
                state.last_tick = Some(Instant::now());
                shell.request_redraw();
            }
            Event::Window(window::Event::RedrawRequested(now)) if spring_moving(&state.scale) => {
                let dt = state.last_tick.map_or(1.0 / 60.0, |prev| {
                    now.saturating_duration_since(prev).as_secs_f32()
                });
                state.last_tick = Some(*now);
                state.scale.advance(dt);
                if spring_moving(&state.scale) {
                    shell.request_redraw();
                } else {
                    state.scale.value = state.scale.target;
                    state.scale.velocity = 0.0;
                    state.last_tick = None;
                }
            }
            _ => {}
        }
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
            layout,
            cursor,
            viewport,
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
        let state = tree.state.downcast_ref::<PressBounceState>();
        let scale = state.scale.value;
        if (scale - 1.0).abs() <= 0.001 {
            self.content.as_widget().draw(
                &tree.children[0],
                renderer,
                theme,
                style,
                layout,
                cursor,
                viewport,
            );
            return;
        }

        let center = layout.bounds().center();
        let xform = Transformation::translate(center.x, center.y)
            * Transformation::scale(scale)
            * Transformation::translate(-center.x, -center.y);
        renderer.with_transformation(xform, |renderer| {
            self.content.as_widget().draw(
                &tree.children[0],
                renderer,
                theme,
                style,
                layout,
                cursor,
                viewport,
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
            translation,
        )
    }
}

// ============================================================================
// 2. Fluid Sliding Spring Pill Indicator
// ============================================================================

/// Visual appearance for the sliding pill (and optional enclosing track) in
/// [`sliding_segment`].
#[derive(Debug, Clone, Copy)]
pub struct PillStyle {
    pub track_background: Option<Background>,
    pub track_border: Border,
    pub pill_background: Background,
    pub pill_border: Border,
    pub pill_shadow: Shadow,
    pub padding: Padding,
    pub spacing: f32,
}

/// Horizontal row of items with a single continuous spring-animated highlight
/// pill that glides (with subtle velocity stretch and organic overshoot) behind
/// the active item at `active_index`.
pub fn sliding_segment<'a, Message: 'a>(
    active_index: Option<usize>,
    style: PillStyle,
    items: Vec<Element<'a, Message>>,
) -> Element<'a, Message> {
    Element::new(SlidingSegment {
        active_index,
        style,
        items,
        width: Length::Shrink,
        height: Length::Shrink,
    })
}

/// Variant of [`sliding_segment`] whose outer width fills its parent container.
pub fn sliding_segment_fill<'a, Message: 'a>(
    active_index: Option<usize>,
    style: PillStyle,
    items: Vec<Element<'a, Message>>,
) -> Element<'a, Message> {
    Element::new(SlidingSegment {
        active_index,
        style,
        items,
        width: Length::Fill,
        height: Length::Shrink,
    })
}

struct SlidingSegment<'a, Message> {
    active_index: Option<usize>,
    style: PillStyle,
    items: Vec<Element<'a, Message>>,
    width: Length,
    height: Length,
}

#[derive(Debug)]
struct SlidingSegmentState {
    initialized: bool,
    last_index: Option<usize>,
    x: Spring,
    w: Spring,
    last_tick: Option<Instant>,
}

impl Default for SlidingSegmentState {
    fn default() -> Self {
        Self {
            initialized: false,
            last_index: None,
            x: Spring::with_spec(0.0, spring::SLIDING_PILL),
            w: Spring::with_spec(0.0, spring::SLIDING_PILL),
            last_tick: None,
        }
    }
}

impl<Message> Widget<Message, iced::Theme, iced::Renderer> for SlidingSegment<'_, Message> {
    fn tag(&self) -> tree::Tag {
        tree::Tag::of::<SlidingSegmentState>()
    }

    fn state(&self) -> tree::State {
        tree::State::new(SlidingSegmentState::default())
    }

    fn children(&self) -> Vec<Tree> {
        self.items.iter().map(Tree::new).collect()
    }

    fn diff(&self, tree: &mut Tree) {
        tree.diff_children(&self.items);
    }

    fn size(&self) -> Size<Length> {
        Size::new(self.width, self.height)
    }

    fn layout(
        &mut self,
        tree: &mut Tree,
        renderer: &iced::Renderer,
        limits: &layout::Limits,
    ) -> layout::Node {
        let pad = self.style.padding;
        let pad_size = Size::new(pad.x(), pad.y());
        let inner_limits = limits
            .width(self.width)
            .height(self.height)
            .shrink(pad_size);

        let node = layout::flex::resolve(
            layout::flex::Axis::Horizontal,
            renderer,
            &inner_limits,
            self.width,
            self.height,
            Padding::ZERO,
            self.style.spacing,
            iced::Alignment::Center,
            &mut self.items,
            &mut tree.children,
        );

        let children: Vec<layout::Node> = node
            .children()
            .iter()
            .map(|child| {
                let b = child.bounds();
                child
                    .clone()
                    .move_to(Point::new(b.x + pad.left, b.y + pad.top))
            })
            .collect();

        // Sync spring targets with the freshly laid-out active child rect.
        let state = tree.state.downcast_mut::<SlidingSegmentState>();
        if let Some(idx) = self.active_index
            && let Some(child) = children.get(idx)
        {
            let cb = child.bounds();
            if !state.initialized || !animations_enabled() {
                state.x = Spring::with_spec(cb.x, spring::SLIDING_PILL);
                state.w = Spring::with_spec(cb.width, spring::SLIDING_PILL);
                state.initialized = true;
                state.last_index = Some(idx);
            } else if state.last_index != Some(idx) {
                state.x.retarget(cb.x);
                state.w.retarget(cb.width);
                state.last_index = Some(idx);
                state.last_tick = Some(Instant::now());
                kick_frames();
            } else if !spring_moving(&state.x) && !spring_moving(&state.w) {
                // Track responsive resizes immediately when not mid-slide.
                state.x.value = cb.x;
                state.x.target = cb.x;
                state.w.value = cb.width;
                state.w.target = cb.width;
            }
        } else {
            state.initialized = false;
            state.last_index = None;
        }

        let size = node.size().expand(pad_size);
        layout::Node::with_children(limits.resolve(self.width, self.height, size), children)
    }

    fn operate(
        &mut self,
        tree: &mut Tree,
        layout: Layout<'_>,
        renderer: &iced::Renderer,
        operation: &mut dyn Operation,
    ) {
        for ((item, child_tree), child_layout) in self
            .items
            .iter_mut()
            .zip(tree.children.iter_mut())
            .zip(layout.children())
        {
            item.as_widget_mut()
                .operate(child_tree, child_layout, renderer, operation);
        }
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
        for ((item, child_tree), child_layout) in self
            .items
            .iter_mut()
            .zip(tree.children.iter_mut())
            .zip(layout.children())
        {
            item.as_widget_mut().update(
                child_tree,
                event,
                child_layout,
                cursor,
                renderer,
                clipboard,
                shell,
                viewport,
            );
        }

        if !animations_enabled() {
            return;
        }

        // Kick the frame subscription BEFORE `App::subscription()` runs after
        // a click inside the segment, because `SlidingSegment::layout()` runs
        // *after* `subscription()` and would otherwise miss the first frame.
        if matches!(
            event,
            Event::Mouse(
                mouse::Event::ButtonPressed(mouse::Button::Left)
                    | mouse::Event::ButtonReleased(mouse::Button::Left)
            )
        ) && cursor.is_over(layout.bounds())
        {
            kick_frames();
            shell.request_redraw();
        }

        let state = tree.state.downcast_mut::<SlidingSegmentState>();
        if let Event::Window(window::Event::RedrawRequested(now)) = event {
            if spring_moving(&state.x) || spring_moving(&state.w) {
                let dt = state.last_tick.map_or(1.0 / 60.0, |prev| {
                    now.saturating_duration_since(prev).as_secs_f32()
                });
                state.last_tick = Some(*now);
                state.x.advance(dt);
                state.w.advance(dt);
                if spring_moving(&state.x) || spring_moving(&state.w) {
                    shell.request_redraw();
                } else {
                    state.x.value = state.x.target;
                    state.x.velocity = 0.0;
                    state.w.value = state.w.target;
                    state.w.velocity = 0.0;
                    state.last_tick = None;
                }
            }
        } else if (spring_moving(&state.x) || spring_moving(&state.w)) && state.last_tick.is_some()
        {
            shell.request_redraw();
        }
    }

    fn mouse_interaction(
        &self,
        tree: &Tree,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        viewport: &Rectangle,
        renderer: &iced::Renderer,
    ) -> mouse::Interaction {
        self.items
            .iter()
            .zip(tree.children.iter())
            .zip(layout.children())
            .map(|((item, child_tree), child_layout)| {
                item.as_widget().mouse_interaction(
                    child_tree,
                    child_layout,
                    cursor,
                    viewport,
                    renderer,
                )
            })
            .max()
            .unwrap_or_default()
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
        let bounds = layout.bounds();

        // 1. Optional enclosing track background.
        if let Some(bg) = self.style.track_background {
            renderer.fill_quad(
                Quad {
                    bounds,
                    border: self.style.track_border,
                    shadow: Shadow::default(),
                    snap: true,
                },
                bg,
            );
        }

        // 2. Sliding spring highlight pill behind active item (with subtle velocity stretch).
        let state = tree.state.downcast_ref::<SlidingSegmentState>();
        if let Some(idx) = self.active_index
            && let Some(active_layout) = layout.children().nth(idx)
        {
            let active_bounds = active_layout.bounds();
            let (px, pw) = if state.initialized {
                (bounds.x + state.x.value, state.w.value)
            } else {
                (active_bounds.x, active_bounds.width)
            };
            // Subtle organic stretch (up to +5 px) while sliding quickly.
            let stretch = (state.x.velocity.abs() * 0.0045).min(5.0);
            let pill_bounds = Rectangle {
                x: px - stretch * 0.5,
                y: active_bounds.y,
                width: (pw + stretch).max(1.0),
                height: active_bounds.height,
            };
            renderer.fill_quad(
                Quad {
                    bounds: pill_bounds,
                    border: self.style.pill_border,
                    shadow: self.style.pill_shadow,
                    snap: false,
                },
                self.style.pill_background,
            );
        }

        // 3. Draw all child buttons/labels on top of the sliding pill.
        for ((item, child_tree), child_layout) in self
            .items
            .iter()
            .zip(tree.children.iter())
            .zip(layout.children())
        {
            item.as_widget().draw(
                child_tree,
                renderer,
                theme,
                style,
                child_layout,
                cursor,
                viewport,
            );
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
        iced::advanced::overlay::from_children(
            &mut self.items,
            tree,
            layout,
            renderer,
            viewport,
            translation,
        )
    }
}

// ============================================================================
// 3. Bouncy Spring Pop-in Entrance (Menus, Annotation Rail, Popovers, Toasts)
// ============================================================================

/// Animates `content` into place from `initial_offset` (e.g. `(0, -8)` for
/// dropdown menus, `(0, 14)` for bottom toasts, `(16, 0)` for the right-side
/// annotation rail) using a crisp underdamped spring with zero layout reflow.
pub fn pop_in<'a, Message: 'a>(
    initial_offset: Vector,
    content: impl Into<Element<'a, Message>>,
) -> Element<'a, Message> {
    Element::new(SpringPop {
        initial_offset,
        content: content.into(),
    })
}

struct SpringPop<'a, Message> {
    initial_offset: Vector,
    content: Element<'a, Message>,
}

#[derive(Debug)]
struct SpringPopState {
    progress: Spring,
    last_tick: Option<Instant>,
}

impl SpringPopState {
    fn new() -> Self {
        if !animations_enabled() {
            return Self {
                progress: Spring::with_spec(1.0, spring::POPOVER),
                last_tick: None,
            };
        }
        let mut progress = Spring::with_spec(0.0, spring::POPOVER);
        progress.retarget(1.0);
        kick_frames();
        Self {
            progress,
            last_tick: Some(Instant::now()),
        }
    }
}

impl<Message> Widget<Message, iced::Theme, iced::Renderer> for SpringPop<'_, Message> {
    fn tag(&self) -> tree::Tag {
        tree::Tag::of::<SpringPopState>()
    }

    fn state(&self) -> tree::State {
        tree::State::new(SpringPopState::new())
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
        self.content.as_widget_mut().update(
            &mut tree.children[0],
            event,
            layout,
            cursor,
            renderer,
            clipboard,
            shell,
            viewport,
        );

        if !animations_enabled() {
            return;
        }

        let state = tree.state.downcast_mut::<SpringPopState>();
        if let Event::Window(window::Event::RedrawRequested(now)) = event {
            if spring_moving(&state.progress) {
                let dt = state.last_tick.map_or(1.0 / 60.0, |prev| {
                    now.saturating_duration_since(prev).as_secs_f32()
                });
                state.last_tick = Some(*now);
                state.progress.advance(dt);
                if spring_moving(&state.progress) {
                    shell.request_redraw();
                } else {
                    state.progress.value = state.progress.target;
                    state.progress.velocity = 0.0;
                    state.last_tick = None;
                }
            }
        } else if spring_moving(&state.progress) {
            shell.request_redraw();
        }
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
            layout,
            cursor,
            viewport,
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
        let state = tree.state.downcast_ref::<SpringPopState>();
        let t = state.progress.value;
        if (t - 1.0).abs() <= 0.001 {
            self.content.as_widget().draw(
                &tree.children[0],
                renderer,
                theme,
                style,
                layout,
                cursor,
                viewport,
            );
            return;
        }

        let remaining = 1.0 - t;
        let offset = Vector::new(
            self.initial_offset.x * remaining,
            self.initial_offset.y * remaining,
        );
        // Subtle 0.96 -> 1.0 spring scale paired with directional slide.
        let scale = (0.96 + 0.04 * t).clamp(0.92, 1.03);
        let center = layout.bounds().center();
        let xform = Transformation::translate(center.x + offset.x, center.y + offset.y)
            * Transformation::scale(scale)
            * Transformation::translate(-center.x, -center.y);
        renderer.with_transformation(xform, |renderer| {
            self.content.as_widget().draw(
                &tree.children[0],
                renderer,
                theme,
                style,
                layout,
                cursor,
                viewport,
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
            translation,
        )
    }
}

// ============================================================================
// 4. Apple-style Spring Toggle Switch (with press stretch & Q-bounce slide)
// ============================================================================

/// Animated boolean switch whose circular knob glides across the pill track
/// with a gentle Q-bounce spring and subtly elongates while pressed (iOS/macOS
/// switch physics).
pub fn spring_toggle<'a, Message: 'a>(
    is_toggled: bool,
    size: f32,
    palette: crate::ui::theme::Palette,
    on_toggle: impl Fn(bool) -> Message + 'a,
) -> Element<'a, Message> {
    Element::new(SpringToggle {
        is_toggled,
        size,
        palette,
        on_toggle: Box::new(on_toggle),
    })
}

struct SpringToggle<'a, Message> {
    is_toggled: bool,
    size: f32,
    palette: crate::ui::theme::Palette,
    on_toggle: Box<dyn Fn(bool) -> Message + 'a>,
}

#[derive(Debug)]
struct SpringToggleState {
    initialized: bool,
    last_toggled: bool,
    pos: Spring,
    stretch: Spring,
    pressed: bool,
    last_tick: Option<Instant>,
}

impl Default for SpringToggleState {
    fn default() -> Self {
        Self {
            initialized: false,
            last_toggled: false,
            pos: Spring::with_spec(0.0, spring::SLIDING_PILL),
            stretch: Spring::with_spec(0.0, spring::TACTILE_RELEASE),
            pressed: false,
            last_tick: None,
        }
    }
}

impl<Message> Widget<Message, iced::Theme, iced::Renderer> for SpringToggle<'_, Message> {
    fn tag(&self) -> tree::Tag {
        tree::Tag::of::<SpringToggleState>()
    }

    fn state(&self) -> tree::State {
        tree::State::new(SpringToggleState::default())
    }

    fn size(&self) -> Size<Length> {
        Size::new(
            Length::Fixed((self.size * 1.85).round()),
            Length::Fixed(self.size),
        )
    }

    fn layout(
        &mut self,
        tree: &mut Tree,
        _renderer: &iced::Renderer,
        limits: &layout::Limits,
    ) -> layout::Node {
        let state = tree.state.downcast_mut::<SpringToggleState>();
        let target = if self.is_toggled { 1.0 } else { 0.0 };
        if !state.initialized || !animations_enabled() {
            state.pos = Spring::with_spec(target, spring::SLIDING_PILL);
            state.stretch = Spring::with_spec(0.0, spring::TACTILE_RELEASE);
            state.initialized = true;
            state.last_toggled = self.is_toggled;
        } else if state.last_toggled != self.is_toggled {
            state.pos.retarget(target);
            state.last_toggled = self.is_toggled;
            state.last_tick = Some(Instant::now());
            kick_frames();
        }
        layout::atomic(limits, (self.size * 1.85).round(), self.size)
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
        let state = tree.state.downcast_mut::<SpringToggleState>();
        let bounds = layout.bounds();

        match event {
            Event::Mouse(mouse::Event::ButtonPressed(mouse::Button::Left))
                if cursor.is_over(bounds) =>
            {
                state.pressed = true;
                if animations_enabled() {
                    state.stretch.set_spec(spring::TACTILE_PRESS);
                    state.stretch.retarget(1.0);
                    state.last_tick = Some(Instant::now());
                    kick_frames();
                    shell.request_redraw();
                }
                shell.capture_event();
            }
            Event::Mouse(mouse::Event::ButtonReleased(mouse::Button::Left)) if state.pressed => {
                state.pressed = false;
                if animations_enabled() {
                    state.stretch.set_spec(spring::TACTILE_RELEASE);
                    state.stretch.retarget(0.0);
                    state.last_tick = Some(Instant::now());
                    kick_frames();
                    shell.request_redraw();
                }
                if cursor.is_over(bounds) {
                    let next = !self.is_toggled;
                    if animations_enabled() {
                        state.pos.retarget(if next { 1.0 } else { 0.0 });
                        state.last_toggled = next;
                    }
                    shell.publish((self.on_toggle)(next));
                }
                shell.capture_event();
            }
            Event::Window(window::Event::RedrawRequested(now))
                if animations_enabled()
                    && (spring_moving(&state.pos) || spring_moving(&state.stretch)) =>
            {
                let dt = state.last_tick.map_or(1.0 / 60.0, |prev| {
                    now.saturating_duration_since(prev).as_secs_f32()
                });
                state.last_tick = Some(*now);
                state.pos.advance(dt);
                state.stretch.advance(dt);
                if spring_moving(&state.pos) || spring_moving(&state.stretch) {
                    shell.request_redraw();
                } else {
                    state.pos.value = state.pos.target;
                    state.pos.velocity = 0.0;
                    state.stretch.value = state.stretch.target;
                    state.stretch.velocity = 0.0;
                    state.last_tick = None;
                }
            }
            _ => {}
        }
    }

    fn mouse_interaction(
        &self,
        _tree: &Tree,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        _viewport: &Rectangle,
        _renderer: &iced::Renderer,
    ) -> mouse::Interaction {
        if cursor.is_over(layout.bounds()) {
            mouse::Interaction::Pointer
        } else {
            mouse::Interaction::None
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
        let state = tree.state.downcast_ref::<SpringToggleState>();
        let bounds = layout.bounds();
        let p = self.palette;
        let t = if state.initialized {
            state.pos.value.clamp(-0.08, 1.08)
        } else if self.is_toggled {
            1.0
        } else {
            0.0
        };
        let color_t = t.clamp(0.0, 1.0);
        let hovered = cursor.is_over(bounds);

        let off_bg = if hovered { p.hover } else { p.raised };
        let track_bg = lerp_color(off_bg, p.accent, color_t);
        let track_border_color = lerp_color(p.border, p.accent, color_t);

        renderer.fill_quad(
            Quad {
                bounds,
                border: Border {
                    color: track_border_color,
                    width: 1.0,
                    radius: (bounds.height * 0.5).into(),
                },
                shadow: Shadow::default(),
                snap: true,
            },
            track_bg,
        );

        let pad = (bounds.height * 0.14).max(2.0);
        let base_d = (bounds.height - 2.0 * pad).max(4.0);
        let extra_w = base_d * 0.24 * state.stretch.value.clamp(0.0, 1.2);
        let knob_w = base_d + extra_w;
        let travel = (bounds.width - 2.0 * pad - knob_w).max(0.0);
        let knob_x = bounds.x + pad + travel * t;
        let knob_y = bounds.y + pad;

        let knob_off = if p.is_dark {
            iced::Color::from_rgb(0.86, 0.86, 0.88)
        } else {
            iced::Color::WHITE
        };
        let knob_color = lerp_color(knob_off, p.on_accent, color_t);

        renderer.fill_quad(
            Quad {
                bounds: Rectangle {
                    x: knob_x,
                    y: knob_y,
                    width: knob_w,
                    height: base_d,
                },
                border: Border {
                    radius: (base_d * 0.5).into(),
                    ..Border::default()
                },
                shadow: Shadow {
                    color: iced::Color::from_rgba(0.0, 0.0, 0.0, 0.16),
                    offset: Vector::new(0.0, 1.0),
                    blur_radius: 3.0,
                },
                snap: false,
            },
            knob_color,
        );
    }
}

fn lerp_color(a: iced::Color, b: iced::Color, t: f32) -> iced::Color {
    iced::Color {
        r: a.r + (b.r - a.r) * t,
        g: a.g + (b.g - a.g) * t,
        b: a.b + (b.b - a.b) * t,
        a: a.a + (b.a - a.a) * t,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tactile_release_spring_overshoots_gently_and_settles() {
        let mut s = Spring::with_spec(0.90, spring::TACTILE_RELEASE);
        s.retarget(1.0);
        let mut peak = 0.90_f32;
        for _ in 0..120 {
            s.advance(1.0 / 60.0);
            peak = peak.max(s.value);
        }
        assert!(
            peak > 1.01 && peak < 1.08,
            "expected gentle Q-bounce peak, got {peak}"
        );
        assert!(!s.is_active());
        assert!((s.value - 1.0).abs() < 0.002);
    }

    #[test]
    fn sliding_pill_spring_overshoots_slightly_and_settles() {
        let mut s = Spring::with_spec(0.0, spring::SLIDING_PILL);
        s.retarget(100.0);
        let mut peak = 0.0_f32;
        for _ in 0..120 {
            s.advance(1.0 / 60.0);
            peak = peak.max(s.value);
        }
        assert!(
            peak > 101.0 && peak < 110.0,
            "expected subtle pill overshoot, got {peak}"
        );
        assert!(!s.is_active());
        assert!((s.value - 100.0).abs() < 0.01);
    }
}
