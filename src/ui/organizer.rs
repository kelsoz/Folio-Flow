//! A virtualized page grid backed by the viewer's real PDF thumbnails.

use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::ops::Range;
#[cfg(test)]
use std::time::Duration;
use std::time::Instant;

use iced::advanced::image;
use iced::advanced::text::{Alignment, LineHeight, Shaping};
use iced::keyboard;
use iced::mouse;
use iced::widget::canvas::{self, Action, Frame, Geometry};
use iced::{Element, Fill, Point, Rectangle, Size, border};

#[derive(Debug, Clone)]
pub enum Message {
    Frame {
        size: Size,
        bounds: Rectangle,
        animating: bool,
    },
    Scrolled(f32),
    TrackpadWheel(f32),
    ScrolledTo(f32),
    Clicked {
        slot: u32,
        modifiers: keyboard::Modifiers,
        double_click: bool,
    },
    Drag {
        source: u32,
        slot: u32,
        scroll: f32,
        clone: bool,
        commit: bool,
    },
    CancelDrag,
    GridSize(f32),
}

use crate::app::{App, EditAnimation, EditKind, Message as AppMessage, ViewMode};
use crate::motion::Slide;
use crate::ui::order::PageOrder;
use crate::ui::scrollbar::{self, LiquidThumb};
use crate::ui::viewer::Viewer;
use crate::ui::{file_drop, font, theme};

const SCROLLBAR_WIDTH: f32 = 8.0;
const SCROLLBAR_INSET: f32 = 12.0;
const LABEL_HEIGHT: f32 = 22.0;
const CARD_PADDING: f32 = 12.0;
pub const DEFAULT_TRACK: f32 = 190.0;
pub const MIN_TRACK: f32 = 160.0;
pub const MAX_TRACK: f32 = 360.0;
const OVERSCAN_ROWS: usize = 1;
const DRAG_SLACK: f32 = 6.0;
const AUTO_SCROLL_EDGE: f32 = 28.0;
const AUTO_SCROLL_STEP: f32 = 18.0;

#[derive(Debug)]
pub struct State {
    pub size: Size,
    pub drop_bounds: Rectangle,
    pub offset: f32,
    wheel: Option<crate::motion::WheelScroll>,
    trackpad_y: crate::motion::TrackpadElasticAxis,
    pub track: f32,
    pub selected: HashSet<u32>,
    pub anchor: Option<u32>,
    /// Vector ink for the page thumbnails. Filled while the canvas draws, then
    /// painted in a later layer so it sits above the page bitmaps.
    ink_layer: RefCell<Vec<canvas::Geometry<iced::Renderer>>>,
}

impl Default for State {
    fn default() -> Self {
        Self {
            size: Size::ZERO,
            drop_bounds: Rectangle::default(),
            offset: 0.0,
            wheel: None,
            trackpad_y: crate::motion::TrackpadElasticAxis::default(),
            track: DEFAULT_TRACK,
            selected: HashSet::new(),
            anchor: None,
            ink_layer: RefCell::new(Vec::new()),
        }
    }
}

impl State {
    pub fn set_document(&mut self, page_count: u32) {
        self.wheel = None;
        self.offset = 0.0;
        self.selected.clear();
        self.anchor = Some(0);

        if page_count > 0 {
            self.selected.insert(0);
        }
    }

    pub fn clear_selection(&mut self) {
        self.selected.clear();
        self.anchor = None;
    }

    pub fn select_all(&mut self, page_count: u32, order: &PageOrder) {
        self.selected.clear();
        self.selected.extend(order.as_sources().iter().copied());
        self.anchor = (page_count > 0).then(|| order.source_at(0));
    }

    pub fn select(&mut self, page: u32, modifiers: keyboard::Modifiers, order: &PageOrder) {
        if order.slot_of(page).is_none() {
            return;
        }

        if modifiers.command() {
            if !self.selected.remove(&page) {
                self.selected.insert(page);
            }
            self.anchor = Some(page);
        } else if modifiers.shift() {
            if let Some(anchor) = self.anchor
                && let Some(from) = order.slot_of(anchor)
                && let Some(to) = order.slot_of(page)
            {
                self.selected.clear();
                self.selected.extend(order.sources_in(from, to));
            } else {
                self.selected.clear();
                self.selected.insert(page);
                self.anchor = Some(page);
            }
        } else {
            self.selected.clear();
            self.selected.insert(page);
            self.anchor = Some(page);
        }
    }

    pub fn focused(&self) -> Option<u32> {
        self.anchor
            .filter(|page| self.selected.contains(page))
            .or_else(|| self.selected.iter().min().copied())
    }

    pub fn move_by(&mut self, delta: i32, page_count: u32, order: &PageOrder) {
        if page_count == 0 {
            return;
        }

        let current = self
            .focused()
            .and_then(|page| order.slot_of(page))
            .unwrap_or(0) as i32;
        let slot = (current + delta).clamp(0, page_count as i32 - 1) as u32;
        let page = order.source_at(slot);

        self.selected.clear();
        self.selected.insert(page);
        self.anchor = Some(page);
        self.reveal_source(page, page_count, order);
    }

    pub fn set_size(&mut self, size: Size, page_count: u32, order: &PageOrder) {
        let first = self.size == Size::ZERO;
        self.size = size;
        self.clamp(page_count);

        if first && let Some(page) = self.focused() {
            self.reveal_source(page, page_count, order);
        }
    }

    pub fn wheel_by(&mut self, delta: f32, page_count: u32) {
        let maximum = (self.geometry().content_height(page_count) - self.size.height).max(0.0);
        self.wheel
            .get_or_insert_with(|| crate::motion::WheelScroll::new(self.offset))
            .push(delta, maximum);
    }

    pub fn wheel_by_trackpad(
        &mut self,
        delta: f32,
        page_count: u32,
        phase: crate::motion::TrackpadScrollPhase,
    ) {
        let maximum = (self.geometry().content_height(page_count) - self.size.height).max(0.0);
        let mut position = self.offset as f64;
        match phase {
            crate::motion::TrackpadScrollPhase::Direct => {
                self.wheel = None;
                self.trackpad_y
                    .apply_direct(&mut position, delta as f64, maximum as f64);
                self.offset = position as f32;
            }
            crate::motion::TrackpadScrollPhase::Momentum => {
                let impact =
                    self.trackpad_y
                        .apply_momentum(&mut position, delta as f64, maximum as f64);
                self.offset = position as f32;
                if let Some(velocity) = impact {
                    let target = self.offset.clamp(0.0, maximum);
                    self.wheel = Some(crate::motion::WheelScroll::snap_back(
                        target, maximum, velocity,
                    ));
                }
            }
        }
    }

    pub fn end_trackpad_scroll(&mut self, momentum: bool, page_count: u32) {
        self.trackpad_y.end_gesture(momentum);
        let maximum = (self.geometry().content_height(page_count) - self.size.height).max(0.0);
        let clamped = self.offset.clamp(0.0, maximum);
        if (self.offset - clamped).abs() > 0.02 {
            self.wheel = Some(crate::motion::WheelScroll::snap_back(clamped, maximum, 0.0));
        }
    }

    pub fn scrolling(&self) -> bool {
        self.wheel.is_some()
    }

    pub fn advance_scroll(&mut self, now: Instant) {
        if let Some(wheel) = &mut self.wheel
            && !wheel.advance(&mut self.offset, now)
        {
            self.wheel = None;
        }
    }

    pub fn scroll_by(&mut self, delta: f32, page_count: u32) {
        self.offset += delta;
        self.clamp(page_count);
    }

    pub fn scroll_to(&mut self, offset: f32, page_count: u32) {
        self.offset = offset;
        self.clamp(page_count);
    }

    pub fn clamp(&mut self, page_count: u32) {
        self.wheel = None;
        self.trackpad_y.reset();
        let content = self.geometry().content_height(page_count);
        self.offset = self
            .offset
            .clamp(0.0, (content - self.size.height).max(0.0));
    }

    pub(crate) fn hit_slot(&self, window_point: Point, page_count: u32) -> Option<u32> {
        let bounds = self.drop_bounds;
        if bounds.width <= 0.0 || bounds.height <= 0.0 || !bounds.contains(window_point) {
            return None;
        }
        let local = Point::new(window_point.x - bounds.x, window_point.y - bounds.y);
        self.geometry().hit_test(local, page_count)
    }

    pub fn reveal_source(&mut self, source: u32, page_count: u32, order: &PageOrder) {
        if self.size == Size::ZERO {
            return;
        }

        let Some(slot) = order.slot_of(source) else {
            return;
        };
        let geometry = self.geometry();
        let rect = geometry.page_rect(slot);

        if rect.y < 0.0 {
            self.offset += rect.y;
        } else if rect.y + rect.height > self.size.height {
            self.offset += rect.y + rect.height - self.size.height;
        }

        self.clamp(page_count);
    }

    pub fn wanted_pages(
        &self,
        page_count: u32,
        order: &PageOrder,
        document_order: &PageOrder,
    ) -> Vec<u32> {
        self.geometry()
            .visible_range(page_count)
            .filter_map(|slot| document_order.slot_of(order.source_at(slot as u32)))
            .collect()
    }

    pub fn columns(&self) -> usize {
        self.geometry().columns
    }

    pub fn insertion_slot(&self, point: Point, page_count: u32, preview: Option<u32>) -> u32 {
        let geometry = self.geometry();
        if page_count == 0 || point.y + self.offset < geometry.inset {
            return 0;
        }
        let row = ((point.y + self.offset - geometry.inset) / geometry.row_height)
            .floor()
            .max(0.0) as u32;
        let column = ((point.x - geometry.inset + geometry.gap_x / 2.0)
            / (geometry.track + geometry.gap_x))
            .floor()
            .clamp(0.0, geometry.columns.saturating_sub(1) as f32) as u32;
        let slot = row * geometry.columns as u32 + column;
        if preview == Some(slot) {
            return slot.min(page_count);
        }
        let cell = geometry.cell_rect(slot);
        let source_slot = slot.saturating_sub(u32::from(preview.is_some_and(|gap| slot > gap)));
        (source_slot + u32::from(point.x > cell.center_x())).min(page_count)
    }

    pub(crate) fn transition_rect(&self, slot: u32, size: crate::engine::PageSize) -> Rectangle {
        let maximum = self.geometry().thumbnail_rect(slot);
        let (width, height) = fit_page(size, maximum.width, maximum.height);
        Rectangle {
            x: maximum.center_x() - width / 2.0,
            y: maximum.center_y() - height / 2.0 - self.offset,
            width,
            height,
        }
    }

    fn geometry(&self) -> GridGeometry {
        GridGeometry::new(self.size, self.track, self.offset)
    }
}

struct GridGeometry {
    size: Size,
    offset: f32,
    columns: usize,
    track: f32,
    gap_x: f32,
    gap_y: f32,
    inset: f32,
    thumbnail: f32,
    thumbnail_height: f32,
    row_height: f32,
}

impl GridGeometry {
    fn new(size: Size, minimum_track: f32, offset: f32) -> Self {
        let compact = size.width < 850.0;
        let inset = if compact { 16.0 } else { 32.0 };
        let gap_x = if compact { 14.0 } else { 20.0 };
        let gap_y = if compact { 12.0 } else { 14.0 };
        let available = (size.width - inset * 2.0 - SCROLLBAR_WIDTH).max(1.0);
        let minimum_track = minimum_track.clamp(MIN_TRACK, MAX_TRACK);
        let columns = ((available + gap_x) / (minimum_track + gap_x))
            .floor()
            .max(1.0) as usize;
        let track =
            ((available - gap_x * (columns - 1) as f32) / columns as f32).max(minimum_track);
        let thumbnail = (track - CARD_PADDING * 2.0).clamp(112.0, 320.0);
        let thumbnail_height = thumbnail.clamp(144.0, 240.0);

        Self {
            size,
            offset,
            columns,
            track,
            gap_x,
            gap_y,
            inset,
            thumbnail,
            thumbnail_height,
            row_height: thumbnail_height + LABEL_HEIGHT + gap_y,
        }
    }

    fn rows(&self, page_count: u32) -> usize {
        (page_count as usize).div_ceil(self.columns)
    }

    fn content_height(&self, page_count: u32) -> f32 {
        self.inset * 2.0
            + self.rows(page_count).saturating_sub(1) as f32 * self.row_height
            + self.thumbnail_height
            + LABEL_HEIGHT
    }

    fn cell_rect(&self, slot: u32) -> Rectangle {
        let column = slot as usize % self.columns;
        let row = slot as usize / self.columns;
        let x = self.inset + column as f32 * (self.track + self.gap_x);
        let y = self.inset + row as f32 * self.row_height;

        Rectangle {
            x,
            y,
            width: self.track,
            height: self.row_height - self.gap_y,
        }
    }

    fn page_rect(&self, slot: u32) -> Rectangle {
        let mut rect = self.cell_rect(slot);
        rect.y -= self.offset;
        rect
    }

    fn thumbnail_rect(&self, slot: u32) -> Rectangle {
        let cell = self.cell_rect(slot);
        Rectangle {
            x: cell.x + (cell.width - self.thumbnail) / 2.0,
            y: cell.y,
            width: self.thumbnail,
            height: self.thumbnail_height,
        }
    }

    fn picture_rect(
        &self,
        slot: u32,
        size: crate::engine::PageSize,
        dx: f32,
        dy: f32,
    ) -> Rectangle {
        let maximum = self.thumbnail_rect(slot);
        let (width, height) = fit_page(size, maximum.width, maximum.height);
        Rectangle {
            x: (maximum.x + (maximum.width - width) / 2.0 + dx).round(),
            y: (maximum.y - self.offset + (maximum.height - height) / 2.0 + dy).round(),
            width,
            height,
        }
    }

    fn visible_range(&self, page_count: u32) -> Range<usize> {
        if page_count == 0 || self.size.height <= 0.0 {
            return 0..0;
        }

        let first_row =
            ((self.offset / self.row_height).floor() as usize).saturating_sub(OVERSCAN_ROWS);
        let last_row = (((self.offset + self.size.height) / self.row_height).ceil() as usize
            + OVERSCAN_ROWS)
            .min(self.rows(page_count));
        let start = (first_row * self.columns).min(page_count as usize);
        let end = (last_row * self.columns).min(page_count as usize);

        start..end
    }

    fn hit_test(&self, point: Point, page_count: u32) -> Option<u32> {
        if point.x < self.inset
            || point.x > self.size.width - self.inset - SCROLLBAR_WIDTH
            || point.y < 0.0
            || point.y > self.size.height
        {
            return None;
        }

        let column = ((point.x - self.inset) / (self.track + self.gap_x)) as usize;
        let row = ((point.y + self.offset - self.inset) / self.row_height) as usize;

        if row >= self.rows(page_count) || column >= self.columns {
            return None;
        }

        let slot = row * self.columns + column;
        let cell = self.cell_rect(slot as u32);
        let y = cell.y - self.offset;

        (slot < page_count as usize && point.x <= cell.x + cell.width && point.y <= y + cell.height)
            .then_some(slot as u32)
    }

    fn drop_slot(&self, point: Point, page_count: u32) -> u32 {
        if page_count == 0 {
            return 0;
        }

        let column = ((point.x - self.inset) / (self.track + self.gap_x))
            .floor()
            .clamp(0.0, self.columns.saturating_sub(1) as f32) as usize;
        let row = ((point.y + self.offset - self.inset) / self.row_height)
            .floor()
            .max(0.0) as usize;
        ((row * self.columns + column) as u32).min(page_count - 1)
    }

    fn scrollbar_rect(&self, page_count: u32) -> Option<Rectangle> {
        let content = self.content_height(page_count);

        if content <= self.size.height
            || self.size.height <= SCROLLBAR_INSET * 2.0
            || self.size.width <= SCROLLBAR_WIDTH + 4.0
        {
            return None;
        }

        let height = self.size.height - SCROLLBAR_INSET * 2.0;
        let thumb = (height * self.size.height / content).max(36.0).min(height);
        let travel = height - thumb;
        let y =
            SCROLLBAR_INSET + travel * (self.offset / (content - self.size.height)).clamp(0.0, 1.0);

        Some(Rectangle {
            x: self.size.width - SCROLLBAR_WIDTH - 4.0,
            y,
            width: SCROLLBAR_WIDTH,
            height: thumb,
        })
    }
}

pub fn view(app: &App) -> Element<'_, AppMessage> {
    let clone_slot = app.clone_drag_slot_for(file_drop::Zone::Organizer);
    let external_slot = app
        .external_drop
        .slot(file_drop::Zone::Organizer)
        .or(clone_slot);
    let base = crate::ui::tactile::redraw_pump(
        canvas::Canvas::new(Canvas {
            viewer: &app.tab.viewer,
            state: &app.tab.organizer,
            order: &app.tab.order,
            document_order: &app.tab.viewer_order,
            view_mode: app.tab.view_mode,
            palette: app.palette,
            animation: app.edit_animation.as_ref(),
            external_slot,
            external_label: app.external_drop.label(app.language),
            clone_dragging: clone_slot.is_some(),
            preserve_reorder: app
                .tab
                .viewer
                .document()
                .is_some_and(|doc| app.external_drop.settling_doc == Some(doc.id)),
            annotations: Some(&app.tab.annotation),
            edits: Some(app.tab.edits.current()),
        })
        .width(Fill)
        .height(Fill),
    );

    crate::ui::with_overlay_layer(base, move |renderer| {
        use iced::advanced::graphics::geometry::Renderer as _;
        let geometries: Vec<_> = app.tab.organizer.ink_layer.borrow_mut().drain(..).collect();
        for geometry in geometries {
            renderer.draw_geometry(geometry);
        }
    })
}

struct Canvas<'a> {
    viewer: &'a Viewer,
    state: &'a State,
    order: &'a PageOrder,
    document_order: &'a PageOrder,
    view_mode: ViewMode,
    palette: theme::Palette,
    animation: Option<&'a EditAnimation>,
    external_slot: Option<u32>,
    external_label: &'a str,
    clone_dragging: bool,
    preserve_reorder: bool,
    annotations: Option<&'a crate::annotation::AnnotationState>,
    edits: Option<&'a crate::ui::order::EditState>,
}

#[derive(Default)]
struct CanvasState {
    size: Size,
    bounds: Rectangle,
    previous_external: Option<u32>,
    modifiers: keyboard::Modifiers,
    last_cursor: Option<Point>,
    pressed: Option<Pressed>,
    previous: Option<iced::advanced::mouse::click::Click>,
    scroll_drag: Option<ScrollDrag>,
    drag_target: Option<u32>,
    hovered: Option<u32>,
    liquid_thumb: LiquidThumb,
    previous_order: Vec<u32>,
    previous_doc: Option<u64>,
    previous_view: Option<ViewMode>,
    previous_size: Size,
    previous_track: f32,
    slides: HashMap<u32, Slide>,
    last_frame: Option<Instant>,
    animating: bool,
    wheel_accel: crate::ui::WheelAccel,
    precision_lines: crate::ui::PrecisionLineTracker,
}

struct Pressed {
    slot: u32,
    source: u32,
    position: Point,
    button: mouse::Button,
}

struct ScrollDrag {
    position: Point,
    offset: f32,
    touch: Option<iced::touch::Finger>,
}

fn scroll_offset(
    geometry: &GridGeometry,
    page_count: u32,
    position: Point,
    drag: &ScrollDrag,
) -> f32 {
    let Some(thumb) = geometry.scrollbar_rect(page_count) else {
        return drag.offset;
    };
    let content = geometry.content_height(page_count);
    let travel = (geometry.size.height - SCROLLBAR_INSET * 2.0 - thumb.height).max(1.0);
    drag.offset + (position.y - drag.position.y) * (content - geometry.size.height) / travel
}

impl CanvasState {
    fn reset_slides(&mut self) {
        self.previous_order.clear();
        self.previous_external = None;
        self.slides.clear();
        self.last_frame = None;
    }

    fn advance_slides(
        &mut self,
        now: Instant,
        previous: &GridGeometry,
        current: &GridGeometry,
        order: &PageOrder,
        animation: Option<&EditAnimation>,
        external_slot: Option<u32>,
    ) -> bool {
        let was_idle = self.slides.is_empty();
        if !self.previous_order.is_empty()
            && self.previous_size.width > 0.0
            && self.previous_size.height > 0.0
            && (self.previous_order != order.as_sources()
                || self.previous_size != current.size
                || self.previous_track != current.track
                || self.previous_external != external_slot)
        {
            let old_slots: HashMap<u32, u32> = self
                .previous_order
                .iter()
                .copied()
                .enumerate()
                .map(|(slot, source)| (source, slot as u32))
                .collect();

            for (slot, source) in order.as_sources().iter().copied().enumerate() {
                let old_slot = animation
                    .filter(|animation| animation.kind == EditKind::Delete)
                    .and_then(|animation| animation.previous_slot(slot as u32))
                    .or_else(|| old_slots.get(&source).copied());
                let Some(old_slot) = old_slot else {
                    continue;
                };
                let old_slot = old_slot
                    + u32::from(
                        self.previous_external
                            .is_some_and(|target| old_slot >= target),
                    );
                let new_slot = slot as u32
                    + u32::from(external_slot.is_some_and(|target| slot as u32 >= target));
                let old = previous.cell_rect(old_slot).position();
                let new = current.cell_rect(new_slot).position();
                self.slides
                    .entry(source)
                    .or_default()
                    .shift(old.x - new.x, old.y - new.y);
            }
        }

        self.previous_external = external_slot;
        self.previous_order = order.as_sources().to_vec();
        self.previous_size = current.size;
        self.previous_track = current.track;

        let dt = if was_idle {
            0.0
        } else {
            self.last_frame
                .map_or(0.0, |last| now.duration_since(last).as_secs_f32())
        };
        self.last_frame = Some(now);
        self.slides.retain(|_, slide| slide.advance(dt));
        !self.slides.is_empty()
    }
}

impl canvas::Program<AppMessage> for Canvas<'_> {
    type State = CanvasState;

    fn update(
        &self,
        state: &mut Self::State,
        event: &iced::Event,
        bounds: Rectangle,
        cursor: mouse::Cursor,
    ) -> Option<Action<AppMessage>> {
        match event {
            iced::Event::Window(iced::window::Event::RedrawRequested(now)) => {
                let resized = state.bounds != bounds;
                state.bounds = bounds;
                state.size = bounds.size();
                let doc = self.viewer.document().map(|doc| doc.id);
                if state.previous_doc != doc {
                    state.previous_doc = doc;
                    state.scroll_drag = None;
                    state.liquid_thumb = LiquidThumb::default();
                    if self.animation.is_none() && !self.preserve_reorder {
                        state.reset_slides();
                    }
                }
                if state.previous_view != Some(self.view_mode) {
                    state.previous_view = Some(self.view_mode);
                    state.animating = false;
                }
                let previous = GridGeometry::new(state.previous_size, state.previous_track, 0.0);
                let current = GridGeometry::new(bounds.size(), self.state.track, 0.0);
                let moving = state.advance_slides(
                    *now,
                    &previous,
                    &current,
                    self.order,
                    self.animation,
                    self.external_slot,
                );

                if resized
                    && let Some(drag) = state.scroll_drag.as_mut()
                    && let Some(position) = state.last_cursor
                {
                    drag.position = position;
                    drag.offset = self.state.offset;
                }
                let liquid_changed =
                    self.update_liquid(state, bounds, cursor.position_over(bounds), *now);
                let liquid_moving = state.liquid_thumb.is_animating();
                if moving || liquid_moving {
                    crate::ui::tactile::request_next_frame();
                }

                if resized || moving != state.animating {
                    state.animating = moving;
                    return Some(Action::publish(AppMessage::Organizer(Message::Frame {
                        size: bounds.size(),
                        bounds,
                        animating: moving,
                    })));
                }
                if moving || liquid_moving || liquid_changed {
                    return Some(Action::request_redraw());
                }
            }
            iced::Event::Mouse(mouse::Event::ButtonPressed(button)) => {
                if *button != mouse::Button::Left {
                    return None;
                }
                let position = cursor.position_over(bounds)?;
                let point = local(position, bounds);

                if state.scroll_drag.is_some() || state.pressed.is_some() {
                    return Some(Action::capture());
                }
                let geometry =
                    GridGeometry::new(bounds.size(), self.state.track, self.state.offset);
                if let Some(bar) = geometry.scrollbar_rect(self.viewer.page_count()) {
                    if scrollbar::thumb_hit_rect(bar, bounds.size()).contains(point) {
                        state.last_cursor = Some(position);
                        state.scroll_drag = Some(ScrollDrag {
                            position,
                            offset: self.state.offset,
                            touch: None,
                        });
                        self.update_liquid(state, bounds, Some(position), Instant::now());
                        return Some(Action::request_redraw().and_capture());
                    }
                    if point.x >= scrollbar::gutter_left(bounds.size()) {
                        return Some(Action::capture());
                    }
                }

                if let Some(slot) = self.hit_thumbnail(state, point, &geometry) {
                    state.last_cursor = Some(position);
                    state.pressed = Some(Pressed {
                        slot,
                        source: self.order.source_at(slot),
                        position,
                        button: *button,
                    });
                    state.drag_target = None;
                    self.update_liquid(state, bounds, None, Instant::now());
                    return Some(Action::request_redraw().and_capture());
                }
            }
            iced::Event::Mouse(mouse::Event::CursorMoved { position }) => {
                if state
                    .scroll_drag
                    .as_ref()
                    .is_some_and(|drag| drag.touch.is_some())
                {
                    return Some(Action::capture());
                }
                state.last_cursor = Some(*position);
                if let Some(drag) = state.scroll_drag.as_ref() {
                    let geometry =
                        GridGeometry::new(bounds.size(), self.state.track, self.state.offset);
                    let offset =
                        scroll_offset(&geometry, self.viewer.page_count(), *position, drag);
                    self.update_liquid(state, bounds, Some(*position), Instant::now());
                    crate::ui::tactile::request_next_frame();

                    return Some(
                        Action::publish(AppMessage::Organizer(Message::ScrolledTo(offset)))
                            .and_capture(),
                    );
                }

                if let Some(pressed) = state.pressed.as_ref()
                    && pressed.button == mouse::Button::Left
                    && pressed.position.distance(*position) > DRAG_SLACK
                {
                    let point = local(*position, bounds);
                    let clone = state.modifiers.alt();
                    let slot = if clone {
                        self.state.insertion_slot(
                            point,
                            self.viewer.page_count(),
                            self.clone_dragging.then_some(self.external_slot).flatten(),
                        )
                    } else {
                        self.state
                            .geometry()
                            .drop_slot(point, self.viewer.page_count())
                    };
                    let scroll = if point.y < AUTO_SCROLL_EDGE {
                        -AUTO_SCROLL_STEP
                    } else if point.y > bounds.height - AUTO_SCROLL_EDGE {
                        AUTO_SCROLL_STEP
                    } else {
                        0.0
                    };
                    let source = pressed.source;
                    state.drag_target = Some(slot);
                    self.update_liquid(state, bounds, None, Instant::now());
                    crate::ui::tactile::request_next_frame();

                    return Some(
                        Action::publish(AppMessage::Organizer(Message::Drag {
                            source,
                            slot,
                            scroll,
                            clone,
                            commit: false,
                        }))
                        .and_capture(),
                    );
                }

                let geometry =
                    GridGeometry::new(bounds.size(), self.state.track, self.state.offset);
                let next_hover = cursor
                    .position_over(bounds)
                    .and_then(|pos| self.hit_thumbnail(state, local(pos, bounds), &geometry));
                let liquid_changed =
                    self.update_liquid(state, bounds, cursor.position_over(bounds), Instant::now());
                if next_hover != state.hovered || liquid_changed {
                    state.hovered = next_hover;
                    return Some(Action::request_redraw());
                }
            }
            iced::Event::Window(iced::window::Event::Unfocused) if state.scroll_drag.is_some() => {
                state.scroll_drag = None;
                state.last_cursor = None;
                self.update_liquid(state, bounds, None, Instant::now());
                return Some(Action::request_redraw());
            }
            iced::Event::Mouse(mouse::Event::CursorLeft) => {
                if state.scroll_drag.is_none() {
                    let changed = self.update_liquid(state, bounds, None, Instant::now());
                    if state.hovered.take().is_some() || changed {
                        return Some(Action::request_redraw());
                    }
                }
            }
            iced::Event::Mouse(mouse::Event::ButtonReleased(button)) => {
                if *button != mouse::Button::Left
                    || state
                        .scroll_drag
                        .as_ref()
                        .is_some_and(|drag| drag.touch.is_some())
                {
                    return None;
                }
                let Some(position) = cursor.position() else {
                    if state.scroll_drag.take().is_some() {
                        state.last_cursor = None;
                        self.update_liquid(state, bounds, None, Instant::now());
                        return Some(Action::request_redraw().and_capture());
                    }
                    state.last_cursor = None;
                    if let Some(pressed) = state.pressed.take()
                        && let Some(slot) = state.drag_target.take()
                    {
                        return Some(Action::publish(AppMessage::Organizer(Message::Drag {
                            source: pressed.source,
                            slot,
                            scroll: 0.0,
                            clone: state.modifiers.alt(),
                            commit: true,
                        })));
                    }
                    state.drag_target = None;
                    return None;
                };

                if let Some(drag) = state.scroll_drag.take() {
                    let geometry =
                        GridGeometry::new(bounds.size(), self.state.track, self.state.offset);
                    let offset =
                        scroll_offset(&geometry, self.viewer.page_count(), position, &drag);
                    self.update_liquid(state, bounds, cursor.position_over(bounds), Instant::now());
                    crate::ui::tactile::request_next_frame();
                    return Some(
                        Action::publish(AppMessage::Organizer(Message::ScrolledTo(offset)))
                            .and_capture(),
                    );
                }

                let pressed = state.pressed.take()?;
                state.last_cursor = None;

                if pressed.position.distance(position) > DRAG_SLACK {
                    let clone = state.modifiers.alt();
                    let slot = state.drag_target.take().unwrap_or(pressed.slot);
                    return Some(Action::publish(AppMessage::Organizer(Message::Drag {
                        source: pressed.source,
                        slot,
                        scroll: 0.0,
                        clone,
                        commit: true,
                    })));
                }
                if state.drag_target.take().is_some() {
                    // Returning to the press point cancels the preview, not a new click.
                    return Some(Action::publish(AppMessage::Organizer(Message::CancelDrag)));
                }

                if pressed.button == *button {
                    let click =
                        iced::advanced::mouse::click::Click::new(position, *button, state.previous);
                    state.previous = Some(click);

                    return Some(Action::publish(AppMessage::Organizer(Message::Clicked {
                        slot: pressed.slot,
                        modifiers: state.modifiers,
                        double_click: click.kind() == iced::advanced::mouse::click::Kind::Double,
                    })));
                }
            }
            iced::Event::Touch(iced::touch::Event::FingerPressed { id, position }) => {
                let geometry =
                    GridGeometry::new(bounds.size(), self.state.track, self.state.offset);
                if state.pressed.is_none()
                    && state.scroll_drag.is_none()
                    && bounds.contains(*position)
                    && geometry
                        .scrollbar_rect(self.viewer.page_count())
                        .is_some_and(|bar| {
                            scrollbar::thumb_hit_rect(bar, bounds.size())
                                .contains(local(*position, bounds))
                        })
                {
                    state.last_cursor = Some(*position);
                    state.scroll_drag = Some(ScrollDrag {
                        position: *position,
                        offset: self.state.offset,
                        touch: Some(*id),
                    });
                    self.update_liquid(state, bounds, Some(*position), Instant::now());
                    return Some(Action::request_redraw().and_capture());
                }
            }
            iced::Event::Touch(iced::touch::Event::FingerMoved { id, position }) => {
                if let Some(drag) = state
                    .scroll_drag
                    .as_ref()
                    .filter(|drag| drag.touch == Some(*id))
                {
                    let geometry =
                        GridGeometry::new(bounds.size(), self.state.track, self.state.offset);
                    let offset =
                        scroll_offset(&geometry, self.viewer.page_count(), *position, drag);
                    state.last_cursor = Some(*position);
                    self.update_liquid(state, bounds, Some(*position), Instant::now());
                    crate::ui::tactile::request_next_frame();
                    return Some(
                        Action::publish(AppMessage::Organizer(Message::ScrolledTo(offset)))
                            .and_capture(),
                    );
                }
            }
            iced::Event::Touch(iced::touch::Event::FingerLifted { id, position }) => {
                if state
                    .scroll_drag
                    .as_ref()
                    .is_some_and(|drag| drag.touch == Some(*id))
                {
                    let drag = state.scroll_drag.take().unwrap();
                    let geometry =
                        GridGeometry::new(bounds.size(), self.state.track, self.state.offset);
                    let offset =
                        scroll_offset(&geometry, self.viewer.page_count(), *position, &drag);
                    state.last_cursor = None;
                    self.update_liquid(state, bounds, None, Instant::now());
                    crate::ui::tactile::request_next_frame();
                    return Some(
                        Action::publish(AppMessage::Organizer(Message::ScrolledTo(offset)))
                            .and_capture(),
                    );
                }
            }
            iced::Event::Touch(iced::touch::Event::FingerLost { id, .. }) => {
                if state
                    .scroll_drag
                    .as_ref()
                    .is_some_and(|drag| drag.touch == Some(*id))
                {
                    state.scroll_drag = None;
                    state.last_cursor = None;
                    self.update_liquid(state, bounds, None, Instant::now());
                    return Some(Action::request_redraw().and_capture());
                }
            }
            iced::Event::Mouse(mouse::Event::WheelScrolled { delta }) => {
                let now = Instant::now();
                let precision_lines = state.precision_lines.observe(*delta, now);
                let message = match *delta {
                    mouse::ScrollDelta::Lines { y, .. } if precision_lines => {
                        state.wheel_accel.reset();
                        AppMessage::Organizer(Message::TrackpadWheel(
                            -y * crate::ui::content_wheel_step(bounds.height),
                        ))
                    }
                    mouse::ScrollDelta::Lines { y, .. } => {
                        let step = crate::ui::accelerated_wheel_step(
                            &mut state.wheel_accel,
                            y,
                            bounds.height,
                            now,
                        );
                        AppMessage::Organizer(Message::Scrolled(-y * step))
                    }
                    mouse::ScrollDelta::Pixels { y, .. } => {
                        AppMessage::Organizer(Message::TrackpadWheel(-y))
                    }
                };

                return Some(Action::publish(message).and_capture());
            }
            iced::Event::Keyboard(keyboard::Event::ModifiersChanged(modifiers)) => {
                let prev_alt = state.modifiers.alt();
                state.modifiers = *modifiers;
                if prev_alt != modifiers.alt()
                    && let Some(pressed) = state.pressed.as_ref()
                    && pressed.button == mouse::Button::Left
                    && let Some(position) = cursor.position().or(state.last_cursor)
                    && pressed.position.distance(position) > DRAG_SLACK
                {
                    let point = local(position, bounds);
                    let clone = modifiers.alt();
                    let slot = if clone {
                        self.state.insertion_slot(
                            point,
                            self.viewer.page_count(),
                            self.clone_dragging.then_some(self.external_slot).flatten(),
                        )
                    } else {
                        self.state
                            .geometry()
                            .drop_slot(point, self.viewer.page_count())
                    };
                    state.drag_target = Some(slot);
                    return Some(Action::publish(AppMessage::Organizer(Message::Drag {
                        source: pressed.source,
                        slot,
                        scroll: 0.0,
                        clone,
                        commit: false,
                    })));
                }
            }
            _ => {}
        }

        None
    }

    fn draw(
        &self,
        state: &Self::State,
        renderer: &iced::Renderer,
        _theme: &iced::Theme,
        bounds: Rectangle,
        cursor: mouse::Cursor,
    ) -> Vec<Geometry<iced::Renderer>> {
        let mut frame = Frame::new(renderer, bounds.size());
        self.state.ink_layer.borrow_mut().clear();
        let geometry = GridGeometry::new(bounds.size(), self.state.track, self.state.offset);
        let page_count = self.viewer.page_count();
        let dragging = state.pressed.as_ref().is_some_and(|pressed| {
            cursor
                .position()
                .is_some_and(|position| pressed.position.distance(position) > DRAG_SLACK)
        });
        let hovered_slot = if dragging || state.scroll_drag.is_some() {
            None
        } else {
            cursor
                .position_over(bounds)
                .and_then(|pos| self.hit_thumbnail(state, local(pos, bounds), &geometry))
        };

        frame.fill_rectangle(Point::ORIGIN, bounds.size(), self.palette.canvas);

        if let Some(doc) = self.viewer.document() {
            for visible_slot in
                geometry.visible_range(page_count + u32::from(self.external_slot.is_some()))
            {
                let visible_slot = visible_slot as u32;
                if self.external_slot == Some(visible_slot) {
                    continue;
                }
                let slot = visible_slot
                    - u32::from(
                        self.external_slot
                            .is_some_and(|target| visible_slot > target),
                    );
                let source = self.order.source_at(slot);
                let rotating = self
                    .animation
                    .and_then(|animation| animation.rotation(slot))
                    .filter(|page| page.snapshot.thumbnail.is_some());
                if dragging
                    && !(self.clone_dragging || state.modifiers.alt())
                    && state
                        .pressed
                        .as_ref()
                        .is_some_and(|pressed| pressed.source == source)
                {
                    continue;
                }

                let (dx, dy) = state
                    .slides
                    .get(&source)
                    .map(Slide::offset)
                    .unwrap_or((0.0, 0.0));
                let document_slot = self.document_order.slot_of(source).unwrap_or(slot);
                let page_size = doc.pages[document_slot as usize];
                let picture = geometry.picture_rect(visible_slot, page_size, dx, dy);

                const CARD_PAD_X: f32 = 7.0;
                const CARD_PAD_TOP: f32 = 6.0;
                const CARD_PAD_BOTTOM: f32 = 6.0;
                const PAGE_NUMBER_GAP: f32 = 5.0;
                const PAGE_NUMBER_HEIGHT: f32 = 15.0;

                let card = Rectangle {
                    x: picture.x - CARD_PAD_X,
                    y: picture.y - CARD_PAD_TOP,
                    width: picture.width + CARD_PAD_X * 2.0,
                    height: CARD_PAD_TOP
                        + picture.height
                        + PAGE_NUMBER_GAP
                        + PAGE_NUMBER_HEIGHT
                        + CARD_PAD_BOTTOM,
                };

                let selected = self.state.selected.contains(&source);
                let hovered = hovered_slot == Some(slot);
                let (card_bg, label_color) =
                    theme::thumbnail_card_colors(self.palette, selected, hovered);
                if let Some(bg) = card_bg {
                    let path = canvas::Path::rounded_rectangle(
                        card.position(),
                        card.size(),
                        border::radius(self.palette.radii().sidebar_row),
                    );
                    frame.fill(&path, bg);
                }

                if rotating.is_none() {
                    if let Some(handle) = self
                        .document_order
                        .slot_of(source)
                        .and_then(|slot| self.viewer.thumbnail(slot))
                    {
                        frame.draw_image(picture, image::Image::new(handle.clone()));
                    } else {
                        frame.fill_rectangle(
                            picture.position(),
                            picture.size(),
                            self.viewer.paper_color(),
                        );
                    }
                    self.paint_still_ink(renderer, bounds.size(), source, picture, page_size);
                }

                frame.fill_text(canvas::Text {
                    content: (slot + 1).to_string(),
                    position: Point::new(
                        picture.center_x(),
                        picture.y + picture.height + PAGE_NUMBER_GAP,
                    ),
                    max_width: card.width,
                    color: label_color,
                    size: 12.0.into(),
                    line_height: LineHeight::default(),
                    font: font(),
                    align_x: Alignment::Center,
                    align_y: iced::alignment::Vertical::Top,
                    shaping: Shaping::Auto,
                });
            }

            if let Some(animation) = self.animation {
                for page in &animation.pages {
                    if page.snapshot.thumbnail.is_none() {
                        continue;
                    }
                    let mut old_max = geometry.thumbnail_rect(page.from_slot);
                    old_max.y -= self.state.offset;
                    let (old_width, old_height) =
                        fit_page(page.snapshot.size, old_max.width, old_max.height);
                    let old = Rectangle {
                        x: old_max.x + (old_max.width - old_width) / 2.0,
                        y: old_max.y + (old_max.height - old_height) / 2.0,
                        width: old_width,
                        height: old_height,
                    };
                    let target = match animation.kind {
                        EditKind::Delete => old,
                        EditKind::Rotate => {
                            let Some(slot) = page.to_slot else {
                                continue;
                            };
                            let Some(size) = doc.pages.get(slot as usize) else {
                                continue;
                            };
                            let mut max = geometry.thumbnail_rect(slot);
                            max.y -= self.state.offset;
                            let (width, height) = fit_page(*size, max.width, max.height);
                            Rectangle {
                                x: max.x + (max.width - width) / 2.0,
                                y: max.y + (max.height - height) / 2.0,
                                width,
                                height,
                            }
                        }
                    };
                    animation.draw_thumbnail(&mut frame, page, old, target);
                    let source = page.source;
                    let view = crate::annotation::geometry::PageView::new(
                        old,
                        page.old_page_points,
                        page.old_rotation,
                        page.old_crop,
                    );
                    if let Some(annotations) = self.annotations {
                        animation.with_motion(&mut frame, page, old, target, |frame, transform| {
                            crate::annotation::plate::paint_rigid_ink(
                                frame,
                                annotations,
                                source,
                                view,
                                transform.opacity,
                            );
                        });
                    }
                }
            }

            if let Some(target) = self.external_slot {
                let mut rect = geometry.page_rect(target);
                rect.height = geometry.thumbnail_height;
                if self.clone_dragging {
                    let path = canvas::Path::rounded_rectangle(
                        rect.position(),
                        rect.size(),
                        border::radius(self.palette.radii().sidebar_row),
                    );
                    frame.fill(&path, self.palette.accent_soft);
                    frame.fill_rectangle(
                        rect.position(),
                        Size::new(3.0, rect.height),
                        self.palette.accent,
                    );
                } else {
                    file_drop::marker(&mut frame, rect, self.external_label, self.palette);
                }
            }
            if dragging
                && !self.clone_dragging
                && state.drag_target.is_some()
                && let Some(target) = state
                    .pressed
                    .as_ref()
                    .and_then(|p| self.order.slot_of(p.source))
            {
                let mut cell = geometry.cell_rect(target);
                cell.y -= self.state.offset;
                frame.fill_rectangle(
                    Point::new(cell.x - 6.0, cell.y),
                    Size::new(3.0, cell.height),
                    self.palette.accent,
                );
            }

            if dragging
                && let (Some(pressed), Some(position)) = (state.pressed.as_ref(), cursor.position())
            {
                let point = local(position, bounds);
                let document_slot = self
                    .document_order
                    .slot_of(pressed.source)
                    .unwrap_or(pressed.slot);
                let size = doc.pages[document_slot as usize];
                let (width, height) = fit_page(size, geometry.thumbnail, geometry.thumbnail_height);
                let picture = Rectangle {
                    x: point.x - width / 2.0,
                    y: point.y - height / 2.0,
                    width,
                    height,
                };
                if let Some(handle) = self
                    .document_order
                    .slot_of(pressed.source)
                    .and_then(|slot| self.viewer.thumbnail(slot))
                {
                    frame.draw_image(picture, image::Image::new(handle.clone()));
                } else {
                    frame.fill_rectangle(
                        picture.position(),
                        picture.size(),
                        self.viewer.paper_color(),
                    );
                }
                self.paint_still_ink(renderer, bounds.size(), pressed.source, picture, size);
                if !self.clone_dragging
                    && self.state.selected.len() > 1
                    && self.state.selected.contains(&pressed.source)
                {
                    let count = self.state.selected.len().to_string();
                    let badge = Size::new(14.0 + 8.0 * count.len() as f32, 22.0);
                    let center = Point::new(
                        picture.x + picture.width - badge.width / 2.0,
                        picture.y + 11.0,
                    );
                    let path = canvas::Path::rounded_rectangle(
                        Point::new(center.x - badge.width / 2.0, picture.y),
                        badge,
                        border::radius(11.0),
                    );
                    frame.fill(&path, self.palette.accent);
                    frame.fill_text(canvas::Text {
                        content: count,
                        position: center,
                        color: self.palette.on_accent,
                        size: 12.0.into(),
                        font: font(),
                        align_x: Alignment::Center,
                        align_y: iced::alignment::Vertical::Center,
                        ..Default::default()
                    });
                }
            }

            if let Some(scrollbar) = geometry.scrollbar_rect(page_count) {
                let engaged = state.scroll_drag.is_some()
                    || (state.pressed.is_none()
                        && cursor.position_over(bounds).is_some_and(|p| {
                            scrollbar::thumb_hit_rect(scrollbar, bounds.size())
                                .contains(local(p, bounds))
                        }));
                let color = if engaged {
                    iced::theme::palette::mix(self.palette.scrollbar, self.palette.text, 0.25)
                } else {
                    self.palette.scrollbar
                };
                state.liquid_thumb.paint(&mut frame, scrollbar, color);
            }
        }

        vec![frame.into_geometry()]
    }

    fn mouse_interaction(
        &self,
        state: &Self::State,
        bounds: Rectangle,
        cursor: mouse::Cursor,
    ) -> mouse::Interaction {
        let dragging = state.pressed.as_ref().is_some_and(|pressed| {
            cursor
                .position()
                .or(state.last_cursor)
                .is_some_and(|position| pressed.position.distance(position) > DRAG_SLACK)
        });
        if dragging {
            if state.modifiers.alt() {
                crate::app::native_window::request_tool_cursor(
                    crate::app::native_window::CustomCursor::PointerCopy,
                );
            }
            return mouse::Interaction::Pointer;
        }

        if state.scroll_drag.is_some() {
            return mouse::Interaction::Idle;
        }
        if cursor.position_over(bounds).is_none() {
            return mouse::Interaction::None;
        }

        let geometry = GridGeometry::new(bounds.size(), self.state.track, self.state.offset);
        if cursor
            .position_over(bounds)
            .and_then(|position| self.hit_thumbnail(state, local(position, bounds), &geometry))
            .is_some()
        {
            mouse::Interaction::Pointer
        } else {
            mouse::Interaction::Idle
        }
    }
}

impl Canvas<'_> {
    fn hit_thumbnail(
        &self,
        state: &CanvasState,
        point: Point,
        geometry: &GridGeometry,
    ) -> Option<u32> {
        let count = self.viewer.page_count();
        if !Rectangle::new(Point::ORIGIN, geometry.size).contains(point)
            || (geometry.scrollbar_rect(count).is_some()
                && point.x >= scrollbar::gutter_left(geometry.size))
        {
            return None;
        }
        let doc = self.viewer.document()?;
        let visible_count = count + u32::from(self.external_slot.is_some());
        let hit = |visible: u32| {
            if self.external_slot == Some(visible) {
                return None;
            }
            let slot =
                visible - u32::from(self.external_slot.is_some_and(|target| visible > target));
            let source = self.order.source_at(slot);
            let document_slot = self.document_order.slot_of(source).unwrap_or(slot);
            let size = *doc.pages.get(document_slot as usize)?;
            let (dx, dy) = state
                .slides
                .get(&source)
                .map(Slide::offset)
                .unwrap_or((0.0, 0.0));
            geometry
                .picture_rect(visible, size, dx, dy)
                .contains(point)
                .then_some(slot)
        };
        if state.slides.is_empty() {
            geometry.hit_test(point, visible_count).and_then(hit)
        } else {
            // Moving thumbnails use the exact on-screen geometry, not their destination cells.
            geometry
                .visible_range(visible_count)
                .rev()
                .find_map(|slot| hit(slot as u32))
        }
    }

    fn update_liquid(
        &self,
        state: &mut CanvasState,
        bounds: Rectangle,
        pointer: Option<Point>,
        now: Instant,
    ) -> bool {
        let geometry = GridGeometry::new(bounds.size(), self.state.track, self.state.offset);
        let thumb = geometry.scrollbar_rect(self.viewer.page_count());
        let dragging = state.scroll_drag.is_some();
        let point = if dragging {
            let position = if state
                .scroll_drag
                .as_ref()
                .is_some_and(|drag| drag.touch.is_some())
            {
                state.last_cursor
            } else {
                pointer.or(state.last_cursor)
            };
            position.map(|p| local(p, bounds))
        } else if state.pressed.is_none() {
            pointer.map(|p| local(p, bounds)).filter(|p| {
                thumb.is_some_and(|bar| scrollbar::thumb_hit_rect(bar, bounds.size()).contains(*p))
            })
        } else {
            None
        };
        let changed = state.liquid_thumb.update(thumb, point, dragging, now);
        if state.liquid_thumb.is_animating() {
            crate::ui::tactile::request_next_frame();
        }
        changed
    }

    fn paint_still_ink(
        &self,
        renderer: &iced::Renderer,
        canvas: Size,
        source: u32,
        picture: Rectangle,
        size: crate::engine::PageSize,
    ) {
        let (Some(annotations), Some(edits)) = (self.annotations, self.edits) else {
            return;
        };
        // One geometry per thumbnail. See the sidebar copy: a shared mesh group
        // scrambles later shapes when an off-screen clip is skipped.
        let mut frame = Frame::new(renderer, canvas);
        let view = crate::annotation::geometry::PageView::new(
            picture,
            Size::new(size.width, size.height),
            edits.rotation_of(source),
            edits
                .crop_of(source)
                .unwrap_or(crate::engine::NormalizedCrop::FULL),
        );
        if crate::annotation::plate::paint_still_thumbnail(&mut frame, annotations, source, view) {
            self.state
                .ink_layer
                .borrow_mut()
                .push(frame.into_geometry());
        }
    }
}

pub(super) fn fit_page(
    size: crate::engine::PageSize,
    max_width: f32,
    max_height: f32,
) -> (f32, f32) {
    let scale = (max_width / size.width).min(max_height / size.height);
    (
        (size.width * scale).round().max(1.0),
        (size.height * scale).round().max(1.0),
    )
}

fn local(point: Point, bounds: Rectangle) -> Point {
    Point::new(point.x - bounds.x, point.y - bounds.y)
}

#[cfg(test)]
mod tests {
    use iced::widget::canvas::Program;

    use super::*;
    use crate::engine::PageSize;

    fn with_grid_canvas(test: impl FnOnce(Canvas<'_>, Rectangle)) {
        let pages: Vec<_> = (0..12)
            .map(|i| {
                if i % 2 == 0 {
                    PageSize {
                        width: 612.0,
                        height: 792.0,
                    }
                } else {
                    PageSize {
                        width: 960.0,
                        height: 540.0,
                    }
                }
            })
            .collect();
        let mut viewer = Viewer::default();
        viewer.set_document(std::sync::Arc::new(crate::engine::DocInfo {
            id: 1,
            path: std::path::PathBuf::new(),
            title: String::new(),
            pages,
            outline: Vec::new(),
        }));
        let mut order = PageOrder::default();
        order.reset(12);
        let bounds = Rectangle::new(Point::ORIGIN, Size::new(800.0, 600.0));
        let mut organizer = State::default();
        organizer.set_size(bounds.size(), 12, &order);
        test(
            Canvas {
                viewer: &viewer,
                state: &organizer,
                order: &order,
                document_order: &order,
                view_mode: ViewMode::Organizer,
                palette: theme::Palette::DARK,
                animation: None,
                external_slot: None,
                external_label: "",
                clone_dragging: false,
                preserve_reorder: false,
                annotations: None,
                edits: None,
            },
            bounds,
        );
    }

    #[test]
    fn organizer_hit_uses_picture_not_cell_or_label() {
        with_grid_canvas(|canvas, bounds| {
            let geometry = canvas.state.geometry();
            let doc = canvas.viewer.document().unwrap();
            for slot in 0..2 {
                let rect = geometry.picture_rect(slot, doc.pages[slot as usize], 0.0, 0.0);
                let points = [
                    Point::new(rect.x - 1.0, rect.center_y()),
                    Point::new(rect.x + rect.width + 1.0, rect.center_y()),
                    Point::new(rect.center_x(), rect.y - 1.0),
                    Point::new(rect.center_x(), rect.y + rect.height + 1.0),
                    Point::new(rect.center_x(), rect.y + rect.height + 9.0),
                ];
                for point in points {
                    let mut state = CanvasState::default();
                    assert!(canvas.hit_thumbnail(&state, point, &geometry).is_none());
                    let _ = canvas.update(
                        &mut state,
                        &iced::Event::Mouse(mouse::Event::ButtonPressed(mouse::Button::Left)),
                        bounds,
                        mouse::Cursor::Available(point),
                    );
                    assert!(state.pressed.is_none());
                    let moved = Point::new(point.x + 20.0, point.y + 20.0);
                    let action = canvas.update(
                        &mut state,
                        &iced::Event::Mouse(mouse::Event::CursorMoved { position: moved }),
                        bounds,
                        mouse::Cursor::Available(moved),
                    );
                    assert!(!action.is_some_and(|action| matches!(
                        action.into_inner().0,
                        Some(AppMessage::Organizer(Message::Drag { .. }))
                    )));
                }
                let mut state = CanvasState::default();
                let point = rect.center();
                canvas
                    .update(
                        &mut state,
                        &iced::Event::Mouse(mouse::Event::ButtonPressed(mouse::Button::Left)),
                        bounds,
                        mouse::Cursor::Available(point),
                    )
                    .unwrap();
                assert_eq!(state.pressed.as_ref().unwrap().slot, slot);
            }
        });
    }

    #[test]
    fn organizer_scrollbar_expanded_grip_uses_actual_travel_and_arrow() {
        with_grid_canvas(|canvas, bounds| {
            let geometry = canvas.state.geometry();
            let thumb = geometry.scrollbar_rect(canvas.viewer.page_count()).unwrap();
            assert!(thumb.height > 36.0);
            let near = Point::new(bounds.width - 19.0, thumb.y + thumb.height / 2.0);
            assert!(!thumb.contains(near));
            let mut state = CanvasState::default();
            assert_eq!(
                canvas.mouse_interaction(&state, bounds, mouse::Cursor::Available(near)),
                mouse::Interaction::Idle
            );
            canvas
                .update(
                    &mut state,
                    &iced::Event::Mouse(mouse::Event::ButtonPressed(mouse::Button::Left)),
                    bounds,
                    mouse::Cursor::Available(near),
                )
                .unwrap();
            assert!(state.scroll_drag.is_some());
            assert!(state.pressed.is_none());
            let moved = Point::new(
                bounds.width + 40.0,
                near.y + bounds.height - SCROLLBAR_INSET * 2.0 - thumb.height,
            );
            let (message, _, capture) = canvas
                .update(
                    &mut state,
                    &iced::Event::Mouse(mouse::Event::CursorMoved { position: moved }),
                    bounds,
                    mouse::Cursor::Available(moved),
                )
                .unwrap()
                .into_inner();
            let max = geometry.content_height(canvas.viewer.page_count()) - bounds.height;
            assert!(
                matches!(message, Some(AppMessage::Organizer(Message::ScrolledTo(offset))) if (offset - max).abs() < 0.1)
            );
            assert!(matches!(capture, iced::event::Status::Captured));
            assert_eq!(
                canvas.mouse_interaction(&state, bounds, mouse::Cursor::Available(moved)),
                mouse::Interaction::Idle
            );
            canvas
                .update(
                    &mut state,
                    &iced::Event::Mouse(mouse::Event::ButtonReleased(mouse::Button::Left)),
                    bounds,
                    mouse::Cursor::Available(moved),
                )
                .unwrap();
            assert!(state.scroll_drag.is_none());
            assert!(state.pressed.is_none());
        });
    }

    #[test]
    fn organizer_touch_scrollbar_tracks_only_grabbing_finger() {
        with_grid_canvas(|canvas, bounds| {
            let thumb = canvas
                .state
                .geometry()
                .scrollbar_rect(canvas.viewer.page_count())
                .unwrap();
            let near = Point::new(bounds.width - 19.0, thumb.center_y());
            let id = iced::touch::Finger(1);
            let mut state = CanvasState::default();
            canvas
                .update(
                    &mut state,
                    &iced::Event::Touch(iced::touch::Event::FingerPressed { id, position: near }),
                    bounds,
                    mouse::Cursor::Unavailable,
                )
                .unwrap();
            assert!(state.scroll_drag.is_some() && state.pressed.is_none());
            assert!(
                canvas
                    .update(
                        &mut state,
                        &iced::Event::Touch(iced::touch::Event::FingerLost {
                            id: iced::touch::Finger(2),
                            position: near
                        }),
                        bounds,
                        mouse::Cursor::Unavailable
                    )
                    .is_none()
            );
            assert!(state.scroll_drag.is_some());
            canvas
                .update(
                    &mut state,
                    &iced::Event::Touch(iced::touch::Event::FingerLost { id, position: near }),
                    bounds,
                    mouse::Cursor::Unavailable,
                )
                .unwrap();
            assert!(state.scroll_drag.is_none());
        });
    }

    #[test]
    fn organizer_wheel_follows_and_rebounds_and_dragging_cancels_it() {
        let mut state = State {
            size: Size::new(800.0, 600.0),
            ..State::default()
        };
        state.wheel_by(120.0, 60);
        assert_eq!(state.offset, 0.0);
        let start = Instant::now();
        state.advance_scroll(start + Duration::from_millis(64));
        assert!(state.offset > 0.0 && state.offset < 120.0);
        state.scroll_to(0.0, 60);
        assert!(!state.scrolling());
        state.wheel_by(-120.0, 60);
        state.advance_scroll(Instant::now() + Duration::from_millis(64));
        assert!(state.offset < -30.0);
        state.scroll_to(1e6, 60);
        let bottom = state.offset;
        state.wheel_by(120.0, 60);
        let start = Instant::now();
        state.advance_scroll(start + Duration::from_millis(64));
        assert!(state.offset > bottom + 30.0);
        for i in 2..180 {
            state.advance_scroll(start + Duration::from_millis(i * 64));
        }
        assert!(!state.scrolling());
        assert_eq!(state.offset, bottom);
    }

    #[test]
    fn reference_width_has_six_compact_columns() {
        let geometry = GridGeometry::new(Size::new(1360.0, 870.0), DEFAULT_TRACK, 0.0);
        assert_eq!(geometry.columns, 6);
        assert_eq!(geometry.gap_x, 20.0);
        assert_eq!(geometry.gap_y, 14.0);
        assert!(geometry.track < 200.0);
        assert!(geometry.thumbnail > 170.0);
    }

    #[test]
    fn compact_width_has_two_columns() {
        let geometry = GridGeometry::new(Size::new(600.0, 800.0), DEFAULT_TRACK, 0.0);
        assert_eq!(geometry.columns, 2);
        assert_eq!(geometry.gap_x, 14.0);
        assert_eq!(geometry.gap_y, 12.0);
    }

    #[test]
    fn landscape_pages_keep_their_real_shape() {
        let (width, height) = fit_page(
            PageSize {
                width: 960.0,
                height: 540.0,
            },
            156.0,
            190.0,
        );
        assert_eq!(width, 156.0);
        assert_eq!(height, 88.0);
        assert!((width / height - 16.0 / 9.0).abs() < 0.01);
    }

    #[test]
    fn settled_reorder_does_not_start_a_second_slide() {
        let size = Size::new(1360.0, 870.0);
        let mut order = PageOrder::default();
        order.reset(3);
        let mut state = CanvasState::default();
        let now = Instant::now();
        let geometry = GridGeometry::new(size, DEFAULT_TRACK, 0.0);

        state.advance_slides(now, &geometry, &geometry, &order, None, None);
        order.move_slot(0, 2);
        state.advance_slides(
            now + Duration::from_millis(16),
            &geometry,
            &geometry,
            &order,
            None,
            None,
        );
        assert!(!state.slides.is_empty());

        state.reset_slides();
        order.reset(3);
        state.advance_slides(
            now + Duration::from_millis(32),
            &geometry,
            &geometry,
            &order,
            None,
            None,
        );
        assert!(state.slides.is_empty());
        assert_eq!(state.previous_order, [0, 1, 2]);
    }

    #[test]
    fn resize_and_track_change_start_flip_slides() {
        let mut order = PageOrder::default();
        order.reset(8);
        let mut state = CanvasState::default();
        let now = Instant::now();
        let wide = GridGeometry::new(Size::new(1360.0, 870.0), DEFAULT_TRACK, 0.0);
        let narrow = GridGeometry::new(Size::new(700.0, 870.0), DEFAULT_TRACK, 0.0);

        // Initial layout records baseline without starting slides.
        assert!(!state.advance_slides(now, &wide, &wide, &order, None, None));
        assert!(state.slides.is_empty());

        // Resizing window after idle must trigger FLIP slides immediately without jumping.
        assert!(state.advance_slides(
            now + Duration::from_secs(5),
            &wide,
            &narrow,
            &order,
            None,
            None,
        ));
        assert!(!state.slides.is_empty());

        // Changing grid track size also triggers FLIP slides.
        state.slides.clear();
        let zoomed = GridGeometry::new(Size::new(700.0, 870.0), DEFAULT_TRACK + 80.0, 0.0);
        assert!(state.advance_slides(
            now + Duration::from_secs(6),
            &narrow,
            &zoomed,
            &order,
            None,
            None,
        ));
        assert!(!state.slides.is_empty());
    }

    #[test]
    fn keyboard_navigation_uses_display_slots() {
        let mut order = PageOrder::default();
        order.reset(3);
        order.move_source(2, 0);
        let mut state = State::default();
        state.set_document(3);
        state.select(2, keyboard::Modifiers::default(), &order);
        state.move_by(1, 3, &order);

        assert_eq!(state.focused(), Some(0));
    }

    #[test]
    fn reveal_before_layout_does_not_change_the_scroll_offset() {
        let mut order = PageOrder::default();
        order.reset(20);
        let mut state = State::default();
        state.set_document(20);

        state.reveal_source(0, 20, &order);

        assert_eq!(state.offset, 0.0);
    }

    #[test]
    fn canvas_reports_motion_to_the_app_frame_clock() {
        let doc = std::sync::Arc::new(crate::engine::DocInfo {
            id: 1,
            path: std::path::PathBuf::new(),
            title: String::new(),
            pages: vec![
                PageSize {
                    width: 612.0,
                    height: 792.0,
                };
                3
            ],
            outline: Vec::new(),
        });
        let mut viewer = Viewer::default();
        viewer.set_document(doc);
        let organizer = State::default();
        let mut order = PageOrder::default();
        order.reset(3);
        let bounds = Rectangle::new(Point::ORIGIN, Size::new(1360.0, 870.0));
        let mut state = CanvasState::default();
        let now = Instant::now();
        let redraw = |state: &mut CanvasState, order: &PageOrder, now: Instant| {
            let canvas = Canvas {
                viewer: &viewer,
                state: &organizer,
                order,
                document_order: order,
                view_mode: ViewMode::Organizer,
                palette: theme::Palette::DARK,
                animation: None,
                external_slot: None,
                external_label: "",
                clone_dragging: false,
                preserve_reorder: false,
                annotations: None,
                edits: None,
            };
            let action = canvas
                .update(
                    state,
                    &iced::Event::Window(iced::window::Event::RedrawRequested(now)),
                    bounds,
                    mouse::Cursor::Unavailable,
                )
                .expect("canvas frame report");
            let (message, redraw, _) = action.into_inner();
            assert!(matches!(redraw, iced::window::RedrawRequest::Wait));
            message
        };

        let _ = redraw(&mut state, &order, now);
        order.move_slot(0, 2);
        assert!(matches!(
            redraw(&mut state, &order, now + Duration::from_millis(16)),
            Some(AppMessage::Organizer(Message::Frame {
                animating: true,
                ..
            }))
        ));
        state.slides.clear();
        assert!(matches!(
            redraw(&mut state, &order, now + Duration::from_millis(32)),
            Some(AppMessage::Organizer(Message::Frame {
                animating: false,
                ..
            }))
        ));
    }

    #[test]
    fn baseline_canvas_drag_release_outside_commits_the_last_preview() {
        let doc = std::sync::Arc::new(crate::engine::DocInfo {
            id: 1,
            path: std::path::PathBuf::new(),
            title: String::new(),
            pages: vec![
                PageSize {
                    width: 612.0,
                    height: 792.0,
                };
                3
            ],
            outline: Vec::new(),
        });
        let mut viewer = Viewer::default();
        viewer.set_document(doc);
        let mut order = PageOrder::default();
        order.reset(3);
        let mut organizer = State::default();
        let bounds = Rectangle::new(Point::ORIGIN, Size::new(800.0, 600.0));
        organizer.set_size(bounds.size(), 3, &order);
        let mut state = CanvasState::default();
        let update = |state: &mut CanvasState, event: iced::Event, cursor: mouse::Cursor| {
            Canvas {
                viewer: &viewer,
                state: &organizer,
                order: &order,
                document_order: &order,
                view_mode: ViewMode::Organizer,
                palette: theme::Palette::DARK,
                animation: None,
                external_slot: None,
                external_label: "",
                clone_dragging: false,
                preserve_reorder: false,
                annotations: None,
                edits: None,
            }
            .update(state, &event, bounds, cursor)
        };

        let _ = update(
            &mut state,
            iced::Event::Window(iced::window::Event::RedrawRequested(Instant::now())),
            mouse::Cursor::Unavailable,
        );
        let pressed = organizer.geometry().page_rect(0).center();
        let _ = update(
            &mut state,
            iced::Event::Mouse(mouse::Event::ButtonPressed(mouse::Button::Left)),
            mouse::Cursor::Available(pressed),
        );

        let outside = Point::new(bounds.width + 80.0, bounds.height + 80.0);
        let (message, _, captured) = update(
            &mut state,
            iced::Event::Mouse(mouse::Event::CursorMoved { position: outside }),
            mouse::Cursor::Available(outside),
        )
        .unwrap()
        .into_inner();
        assert!(matches!(captured, iced::event::Status::Captured));
        let preview_slot = match message {
            Some(AppMessage::Organizer(Message::Drag {
                source,
                slot,
                commit,
                ..
            })) => {
                assert_eq!(source, 0);
                assert!(!commit);
                slot
            }
            other => panic!("expected a drag preview, got {other:?}"),
        };

        // A drag that ends back under the press point must not turn into a
        // plain click (which would also collapse a multi-selection).
        let (message, _, _) = update(
            &mut state,
            iced::Event::Mouse(mouse::Event::ButtonReleased(mouse::Button::Left)),
            mouse::Cursor::Available(pressed),
        )
        .unwrap()
        .into_inner();
        assert!(matches!(
            message,
            Some(AppMessage::Organizer(Message::CancelDrag))
        ));
        let _ = update(
            &mut state,
            iced::Event::Mouse(mouse::Event::ButtonPressed(mouse::Button::Left)),
            mouse::Cursor::Available(pressed),
        );
        let _ = update(
            &mut state,
            iced::Event::Mouse(mouse::Event::CursorMoved { position: outside }),
            mouse::Cursor::Available(outside),
        );

        let _ = update(
            &mut state,
            iced::Event::Window(iced::window::Event::Unfocused),
            mouse::Cursor::Available(outside),
        );
        assert!(
            state.pressed.is_some(),
            "focus loss does not cancel the drag"
        );

        let (message, _, _) = update(
            &mut state,
            iced::Event::Mouse(mouse::Event::ButtonReleased(mouse::Button::Left)),
            mouse::Cursor::Available(outside),
        )
        .unwrap()
        .into_inner();
        assert!(matches!(
            message,
            Some(AppMessage::Organizer(Message::Drag{
                source: 0,
                slot,
                commit: true,
                ..
            })) if slot == preview_slot
        ));
        assert!(
            update(
                &mut state,
                iced::Event::Mouse(mouse::Event::ButtonReleased(mouse::Button::Left)),
                mouse::Cursor::Available(outside),
            )
            .is_none()
        );
    }

    #[test]
    fn selection_tracks_sources_after_deletion() {
        let mut order = PageOrder::default();
        order.reset(4);
        order.retain(|source| source != 0);
        order.move_source(3, 0);
        let mut state = State::default();
        state.set_document(3);

        state.select_all(3, &order);
        assert_eq!(state.selected, HashSet::from([1, 2, 3]));
        state.select(3, keyboard::Modifiers::default(), &order);
        assert_eq!(state.focused(), Some(3));
    }
}
#[test]
fn external_insertion_hits_both_sides_and_the_document_end() {
    let state = State {
        size: Size::new(1360.0, 700.0),
        ..State::default()
    };
    let geometry = state.geometry();
    let first = geometry.page_rect(0);
    assert_eq!(
        state.insertion_slot(Point::new(first.x + 1.0, first.center_y()), 7, None),
        0
    );
    assert_eq!(
        state.insertion_slot(
            Point::new(first.x + first.width - 1.0, first.center_y()),
            7,
            None
        ),
        1
    );
    let last = geometry.page_rect(6);
    assert_eq!(
        state.insertion_slot(
            Point::new(last.x + last.width - 1.0, last.center_y()),
            7,
            None
        ),
        7
    );
    assert_eq!(state.insertion_slot(Point::new(30.0, 690.0), 7, None), 7);
    let gap = geometry.page_rect(1);
    assert_eq!(state.insertion_slot(gap.center(), 7, Some(1)), 1);
    let shifted = geometry.page_rect(2);
    assert_eq!(
        state.insertion_slot(Point::new(shifted.x + 1.0, shifted.center_y()), 7, Some(1)),
        1
    );
}

#[test]
fn mid_drag_alt_toggle_switches_between_move_and_clone_immediately() {
    use std::path::PathBuf;
    use std::sync::Arc;

    use iced::widget::canvas::Program;

    use crate::engine::{DocInfo, PageSize};

    let doc = Arc::new(DocInfo {
        id: 1,
        path: PathBuf::from("clone.pdf"),
        title: "Clone".into(),
        pages: vec![
            PageSize {
                width: 612.0,
                height: 792.0,
            };
            3
        ],
        outline: Vec::new(),
    });
    let mut viewer = Viewer::default();
    viewer.set_document(doc);
    let mut order = PageOrder::default();
    order.reset(3);
    let mut organizer = State::default();
    let bounds = Rectangle::new(Point::ORIGIN, Size::new(800.0, 600.0));
    organizer.set_size(bounds.size(), 3, &order);
    let mut state = CanvasState::default();
    let update = |state: &mut CanvasState,
                  event: iced::Event,
                  cursor: mouse::Cursor,
                  clone_slot: Option<u32>| {
        Canvas {
            viewer: &viewer,
            state: &organizer,
            order: &order,
            document_order: &order,
            view_mode: ViewMode::Organizer,
            palette: theme::Palette::DARK,
            animation: None,
            external_slot: clone_slot,
            external_label: "",
            clone_dragging: clone_slot.is_some(),
            preserve_reorder: false,
            annotations: None,
            edits: None,
        }
        .update(state, &event, bounds, cursor)
    };

    let pressed = organizer.geometry().page_rect(0).center();
    let _ = update(
        &mut state,
        iced::Event::Mouse(mouse::Event::ButtonPressed(mouse::Button::Left)),
        mouse::Cursor::Available(pressed),
        None,
    );
    let moved = organizer.geometry().page_rect(2).center();
    let (msg, _, _) = update(
        &mut state,
        iced::Event::Mouse(mouse::Event::CursorMoved { position: moved }),
        mouse::Cursor::Available(moved),
        None,
    )
    .unwrap()
    .into_inner();
    assert!(matches!(
        msg,
        Some(AppMessage::Organizer(Message::Drag {
            source: 0,
            clone: false,
            commit: false,
            ..
        }))
    ));

    // Press Alt mid-drag without moving mouse: immediately publishes clone=true.
    let (msg, _, _) = update(
        &mut state,
        iced::Event::Keyboard(keyboard::Event::ModifiersChanged(keyboard::Modifiers::ALT)),
        mouse::Cursor::Available(moved),
        None,
    )
    .unwrap()
    .into_inner();
    let clone_slot = match msg {
        Some(AppMessage::Organizer(Message::Drag {
            source: 0,
            slot,
            clone: true,
            commit: false,
            ..
        })) => slot,
        other => panic!("expected immediate clone drag preview, got {other:?}"),
    };

    // Releasing mouse while Alt is held commits the clone.
    let (msg, _, _) = update(
        &mut state,
        iced::Event::Mouse(mouse::Event::ButtonReleased(mouse::Button::Left)),
        mouse::Cursor::Available(moved),
        Some(clone_slot),
    )
    .unwrap()
    .into_inner();
    assert!(matches!(
        msg,
        Some(AppMessage::Organizer(Message::Drag{
            source: 0,
            slot,
            clone: true,
            commit: true,
            ..
        })) if slot == clone_slot
    ));
}
