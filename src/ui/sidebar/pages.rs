//! Page-thumbnail canvas: hit testing, drag reordering, and scrolling.

use std::collections::{HashMap, HashSet};
use std::time::Instant;

use iced::advanced::image;
use iced::advanced::text::{Alignment, LineHeight, Shaping};
use iced::widget::canvas::{self, Action, Frame, Geometry};
use iced::{Element, Fill, Point, Rectangle, Size, border, keyboard, mouse};

use crate::app::{App, EditAnimation, EditKind, Message as AppMessage, ViewMode};
use crate::engine::PageSize;
use crate::motion::Slide;
use crate::ui::order::PageOrder;
use crate::ui::theme::{self, Palette};
use crate::ui::{file_drop, font, viewer::Viewer};

use super::{
    AUTO_SCROLL_EDGE, AUTO_SCROLL_STEP, CARD_PAD_BOTTOM, CARD_PAD_TOP, CARD_PAD_X, DRAG_SLACK,
    EXTERNAL_GAP, OVERSCAN, PAGE_MAX_HEIGHT, PAGE_MAX_WIDTH, PAGE_NUMBER_GAP, PAGE_NUMBER_HEIGHT,
    PageLayout, ROW_GAP, SCROLLBAR_INSET, SCROLLBAR_WIDTH, State, fit_page,
};

pub(super) fn pages_view(app: &App, width: f32) -> Element<'_, AppMessage> {
    let mut layout = app
        .tab
        .viewer
        .document()
        .map_or_else(PageLayout::default, |doc| {
            PageLayout::new(&doc.pages, width, &app.tab.order, &app.tab.viewer_order)
        });
    let clone_slot = app.clone_drag_slot_for(file_drop::Zone::Sidebar);
    let external_slot = app
        .external_drop
        .slot(file_drop::Zone::Sidebar)
        .or(clone_slot);
    if let Some(slot) = external_slot {
        for top in layout.tops.iter_mut().skip(slot as usize) {
            *top += EXTERNAL_GAP;
        }
        layout.height += EXTERNAL_GAP;
    }

    let base = crate::ui::tactile::redraw_pump(
        canvas::Canvas::new(Canvas {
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
            viewer: &app.tab.viewer,
            state: &app.sidebar,
            order: &app.tab.order,
            document_order: &app.tab.viewer_order,
            layout,
            view_mode: app.tab.view_mode,
            current: match app.tab.view_mode {
                ViewMode::Reader => app.current_source(),
                ViewMode::Organizer => app
                    .tab
                    .organizer
                    .focused()
                    .unwrap_or_else(|| app.current_source()),
            },
            selected: (app.tab.view_mode == ViewMode::Organizer)
                .then_some(&app.tab.organizer.selected),
            palette: app.palette,
            animation: app.edit_animation.as_ref(),
        })
        .width(Fill)
        .height(Fill),
    );
    crate::ui::with_overlay_layer(base, move |renderer| {
        use iced::advanced::graphics::geometry::Renderer as _;
        let geometries: Vec<_> = app.sidebar.ink_layer.borrow_mut().drain(..).collect();
        for geometry in geometries {
            renderer.draw_geometry(geometry);
        }
    })
}

pub(super) struct Canvas<'a> {
    pub(super) viewer: &'a Viewer,
    pub(super) state: &'a State,
    pub(super) order: &'a PageOrder,
    pub(super) document_order: &'a PageOrder,
    pub(super) layout: PageLayout,
    pub(super) view_mode: ViewMode,
    pub(super) current: u32,
    pub(super) selected: Option<&'a HashSet<u32>>,
    pub(super) palette: Palette,
    pub(super) animation: Option<&'a EditAnimation>,
    pub(super) external_slot: Option<u32>,
    pub(super) external_label: &'a str,
    pub(super) clone_dragging: bool,
    pub(super) preserve_reorder: bool,
    pub(super) annotations: Option<&'a crate::annotation::AnnotationState>,
    pub(super) edits: Option<&'a crate::ui::order::EditState>,
}

#[derive(Default)]
pub(super) struct CanvasState {
    pub(super) size: Size,
    pub(super) bounds: Rectangle,
    pub(super) modifiers: keyboard::Modifiers,
    pub(super) last_cursor: Option<Point>,
    pub(super) pressed: Option<Pressed>,
    pub(super) previous: Option<iced::advanced::mouse::click::Click>,
    pub(super) scroll_drag: Option<ScrollDrag>,
    pub(super) drag_target: Option<u32>,
    pub(super) hovered_source: Option<u32>,
    pub(super) hovered_scrollbar: bool,
    pub(super) previous_doc: Option<u64>,
    pub(super) previous_view: Option<ViewMode>,
    pub(super) previous_order: Vec<u32>,
    pub(super) previous_tops: Vec<f32>,
    pub(super) slides: HashMap<u32, Slide>,
    pub(super) last_frame: Option<Instant>,
    pub(super) animating: bool,
}

pub(super) struct Pressed {
    slot: u32,
    source: u32,
    position: Point,
    button: mouse::Button,
}

pub(super) struct ScrollDrag {
    position: Point,
    offset: f32,
}

impl CanvasState {
    pub(super) fn advance_slides(
        &mut self,
        now: Instant,
        layout: &PageLayout,
        order: &PageOrder,
        animation: Option<&EditAnimation>,
    ) -> bool {
        let changed =
            self.previous_order != order.as_sources() || self.previous_tops != layout.tops;
        if changed && !self.previous_order.is_empty() {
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
                let old_top = animation
                    .filter(|animation| animation.kind == EditKind::Delete)
                    .and_then(|animation| animation.sidebar_tops.get(old_slot as usize).copied())
                    .or_else(|| self.previous_tops.get(old_slot as usize).copied());
                let Some(old_top) = old_top else {
                    continue;
                };
                let dy = old_top - layout.slot_top(slot as u32);
                self.slides.entry(source).or_default().shift(0.0, dy);
            }
        }

        if changed {
            order.as_sources().clone_into(&mut self.previous_order);
            self.previous_tops.clone_from(&layout.tops);
        }
        let dt = self
            .last_frame
            .map_or(0.0, |last| now.duration_since(last).as_secs_f32());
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
                    if self.animation.is_none() && !self.preserve_reorder {
                        state.previous_order.clear();
                        state.slides.clear();
                        state.last_frame = None;
                    }
                }
                if state.previous_view != Some(self.view_mode) {
                    state.previous_view = Some(self.view_mode);
                    state.animating = false;
                }
                let moving = state.advance_slides(*now, &self.layout, self.order, self.animation);

                if moving {
                    crate::ui::tactile::request_next_frame();
                }

                if resized || moving != state.animating {
                    state.animating = moving;
                    return Some(Action::publish(AppMessage::Sidebar(
                        super::Message::PagesFrame {
                            size: bounds.size(),
                            bounds,
                            animating: moving,
                        },
                    )));
                }
                if moving {
                    return Some(Action::request_redraw());
                }
            }
            iced::Event::Mouse(mouse::Event::ButtonPressed(button)) => {
                if *button != mouse::Button::Left {
                    return None;
                }
                let position = cursor.position_over(bounds)?;
                let point = local(position, bounds);

                if let Some(scrollbar) =
                    scrollbar_rect(bounds.size(), self.state.offset, &self.layout)
                    && scrollbar.contains(point)
                {
                    state.scroll_drag = Some(ScrollDrag {
                        position,
                        offset: self.state.offset,
                    });
                    return Some(Action::capture());
                }

                if let Some(slot) = hit_slot(point, bounds.size(), self.state.offset, &self.layout)
                {
                    state.last_cursor = Some(position);
                    state.pressed = Some(Pressed {
                        slot,
                        source: self.order.source_at(slot),
                        position,
                        button: *button,
                    });
                    state.drag_target = None;
                    return Some(Action::capture());
                }
            }
            iced::Event::Mouse(mouse::Event::CursorMoved { position }) => {
                state.last_cursor = Some(*position);
                if let Some(drag) = state.scroll_drag.as_ref() {
                    let offset = scroll_offset(*position, bounds.height, &self.layout, drag);
                    return Some(
                        Action::publish(AppMessage::Sidebar(super::Message::PagesScrolled(
                            offset - self.state.offset,
                        )))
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
                            point.y,
                            self.order,
                            self.document_order,
                            self.clone_dragging.then_some(self.external_slot).flatten(),
                        )
                    } else {
                        drop_slot(point.y + self.state.offset, &self.layout)
                    };
                    let scroll = if point.y < AUTO_SCROLL_EDGE {
                        -AUTO_SCROLL_STEP
                    } else if point.y > bounds.height - AUTO_SCROLL_EDGE {
                        AUTO_SCROLL_STEP
                    } else {
                        0.0
                    };
                    state.drag_target = Some(slot);

                    return Some(
                        Action::publish(AppMessage::Sidebar(super::Message::PageDrag {
                            source: pressed.source,
                            slot,
                            scroll,
                            clone,
                            commit: false,
                        }))
                        .and_capture(),
                    );
                }

                let hovered_point = cursor.position_over(bounds).map(|p| local(p, bounds));
                let hovered_scrollbar = hovered_point.is_some_and(|p| {
                    scrollbar_rect(bounds.size(), self.state.offset, &self.layout)
                        .is_some_and(|bar| bar.contains(p))
                });
                let hovered_source = hovered_point
                    .filter(|_| !hovered_scrollbar)
                    .and_then(|p| hit_slot(p, bounds.size(), self.state.offset, &self.layout))
                    .map(|slot| self.order.source_at(slot));
                if hovered_source != state.hovered_source
                    || hovered_scrollbar != state.hovered_scrollbar
                {
                    state.hovered_source = hovered_source;
                    state.hovered_scrollbar = hovered_scrollbar;
                    return Some(Action::request_redraw());
                }
            }
            iced::Event::Mouse(mouse::Event::CursorLeft) => {
                if state.hovered_source.take().is_some() || state.hovered_scrollbar {
                    state.hovered_scrollbar = false;
                    return Some(Action::request_redraw());
                }
            }
            iced::Event::Mouse(mouse::Event::ButtonReleased(button)) => {
                let Some(position) = cursor.position() else {
                    state.scroll_drag = None;
                    state.last_cursor = None;
                    if let Some(pressed) = state.pressed.take()
                        && let Some(slot) = state.drag_target.take()
                    {
                        return Some(Action::publish(AppMessage::Sidebar(
                            super::Message::PageDrag {
                                source: pressed.source,
                                slot,
                                scroll: 0.0,
                                clone: state.modifiers.alt(),
                                commit: true,
                            },
                        )));
                    }
                    state.drag_target = None;
                    return None;
                };

                if let Some(drag) = state.scroll_drag.take() {
                    let offset = scroll_offset(position, bounds.height, &self.layout, &drag);
                    return Some(Action::publish(AppMessage::Sidebar(
                        super::Message::PagesScrolled(offset - self.state.offset),
                    )));
                }

                let pressed = state.pressed.take()?;
                state.last_cursor = None;

                if pressed.position.distance(position) > DRAG_SLACK {
                    let clone = state.modifiers.alt();
                    let slot = state.drag_target.take().unwrap_or(pressed.slot);
                    return Some(Action::publish(AppMessage::Sidebar(
                        super::Message::PageDrag {
                            source: pressed.source,
                            slot,
                            scroll: 0.0,
                            clone,
                            commit: true,
                        },
                    )));
                }
                state.drag_target = None;

                if pressed.button == *button {
                    let click =
                        iced::advanced::mouse::click::Click::new(position, *button, state.previous);
                    state.previous = Some(click);

                    return Some(Action::publish(AppMessage::Sidebar(
                        super::Message::PageClicked {
                            source: pressed.source,
                        },
                    )));
                }
            }
            iced::Event::Mouse(mouse::Event::WheelScrolled { delta }) => {
                cursor.position_over(bounds)?;

                let message = match delta {
                    mouse::ScrollDelta::Lines { .. } => {
                        AppMessage::Sidebar(super::Message::Wheel(wheel_scroll(delta)))
                    }
                    mouse::ScrollDelta::Pixels { .. } => {
                        AppMessage::Sidebar(super::Message::TrackpadWheel(wheel_scroll(delta)))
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
                            point.y,
                            self.order,
                            self.document_order,
                            self.clone_dragging.then_some(self.external_slot).flatten(),
                        )
                    } else {
                        drop_slot(point.y + self.state.offset, &self.layout)
                    };
                    state.drag_target = Some(slot);
                    return Some(Action::publish(AppMessage::Sidebar(
                        super::Message::PageDrag {
                            source: pressed.source,
                            slot,
                            scroll: 0.0,
                            clone,
                            commit: false,
                        },
                    )));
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
        let layout = &self.layout;
        let page_count = self.viewer.page_count();
        let dragging = state.pressed.as_ref().is_some_and(|pressed| {
            cursor
                .position()
                .is_some_and(|position| pressed.position.distance(position) > DRAG_SLACK)
        });
        if let Some(doc) = self.viewer.document() {
            let current = self.current;
            let hovered = if state.hovered_scrollbar {
                None
            } else {
                cursor
                    .position_over(bounds)
                    .and_then(|position| {
                        hit_slot(
                            local(position, bounds),
                            bounds.size(),
                            self.state.offset,
                            &self.layout,
                        )
                    })
                    .map(|slot| self.order.source_at(slot))
            };
            let first = (layout.slot_at(self.state.offset) as usize).saturating_sub(OVERSCAN);
            let last = (layout.slot_at(self.state.offset + bounds.height) as usize + OVERSCAN + 2)
                .min(page_count as usize);

            let max_width = (bounds.width - 36.0).clamp(88.0, PAGE_MAX_WIDTH);
            let center_x = bounds.width / 2.0;

            for slot in first.saturating_sub(1)..last.min(page_count as usize) {
                let slot = slot as u32;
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

                let dy = state
                    .slides
                    .get(&source)
                    .map(|slide| slide.offset().1)
                    .unwrap_or(0.0);
                let y = layout.slot_top(slot) - self.state.offset + dy;
                let selected = self
                    .selected
                    .is_some_and(|selected| selected.contains(&source));
                let active = current == source;

                let document_slot = self.document_order.slot_of(source).unwrap_or(slot);
                let size = doc.pages[document_slot as usize];
                let (width, height) = fit_page(size, max_width, PAGE_MAX_HEIGHT);
                let picture = Rectangle {
                    x: (center_x - width / 2.0).round(),
                    y: (y + CARD_PAD_TOP).round(),
                    width,
                    height,
                };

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
                let (card_bg, label_color) = theme::thumbnail_card_colors(
                    self.palette,
                    active || selected,
                    hovered == Some(source),
                );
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
                        frame.fill_rectangle(picture.position(), picture.size(), theme::PAPER);
                    }
                    self.paint_still_ink(renderer, bounds.size(), source, picture, size);
                }

                frame.fill_text(canvas::Text {
                    content: (slot + 1).to_string(),
                    position: Point::new(center_x, picture.y + picture.height + PAGE_NUMBER_GAP),
                    max_width: bounds.width,
                    color: label_color,
                    size: 11.0.into(),
                    line_height: LineHeight::default(),
                    font: font(),
                    align_x: Alignment::Center,
                    align_y: iced::alignment::Vertical::Top,
                    shaping: Shaping::Auto,
                });
            }

            if let Some(slot) = self.external_slot {
                let y = layout.slot_top(slot) - EXTERNAL_GAP - self.state.offset;
                let marker_rect = Rectangle {
                    x: 12.0,
                    y,
                    width: (bounds.width - 24.0).max(1.0),
                    height: EXTERNAL_GAP - 6.0,
                };
                if self.clone_dragging {
                    let path = canvas::Path::rounded_rectangle(
                        marker_rect.position(),
                        marker_rect.size(),
                        border::radius(self.palette.radii().sidebar_row),
                    );
                    frame.fill(&path, self.palette.accent_soft);
                    let bar = canvas::Path::rounded_rectangle(
                        Point::new(16.0, marker_rect.center_y() - 1.25),
                        Size::new((bounds.width - 32.0).max(1.0), 2.5),
                        border::radius(1.25),
                    );
                    frame.fill(&bar, self.palette.accent);
                } else {
                    file_drop::marker(&mut frame, marker_rect, self.external_label, self.palette);
                }
            }
            if let Some(animation) = self.animation {
                for page in &animation.pages {
                    if page.snapshot.thumbnail.is_none() {
                        continue;
                    }
                    let Some(old_top) = animation.sidebar_tops.get(page.from_slot as usize) else {
                        continue;
                    };
                    let old_y = old_top - animation.sidebar_offset;
                    let (old_width, old_height) =
                        fit_page(page.snapshot.size, max_width, PAGE_MAX_HEIGHT);
                    let old = Rectangle {
                        x: (center_x - old_width / 2.0).round(),
                        y: (old_y + CARD_PAD_TOP).round(),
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
                            let y = layout.slot_top(slot) - self.state.offset;
                            let (width, height) = fit_page(*size, max_width, PAGE_MAX_HEIGHT);
                            Rectangle {
                                x: (center_x - width / 2.0).round(),
                                y: (y + CARD_PAD_TOP).round(),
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

            if dragging
                && !self.clone_dragging
                && let Some(target) = state.drag_target
            {
                let y = layout.slot_top(target) - self.state.offset - ROW_GAP / 2.0;
                let path = canvas::Path::rounded_rectangle(
                    Point::new(16.0, y),
                    Size::new((bounds.width - 32.0).max(1.0), 2.5),
                    border::radius(1.25),
                );
                frame.fill(&path, self.palette.accent);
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
                let (width, height) = fit_page(size, max_width, PAGE_MAX_HEIGHT);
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
                    frame.fill_rectangle(picture.position(), picture.size(), theme::PAPER);
                }
                self.paint_still_ink(renderer, bounds.size(), pressed.source, picture, size);
            }

            if let Some(scrollbar) = scrollbar_rect(bounds.size(), self.state.offset, &self.layout)
            {
                let scrollbar_hovered = state.scroll_drag.is_some()
                    || cursor
                        .position_over(bounds)
                        .is_some_and(|p| scrollbar.contains(local(p, bounds)));
                let color = if scrollbar_hovered {
                    iced::theme::palette::mix(self.palette.scrollbar, self.palette.text, 0.25)
                } else {
                    self.palette.scrollbar
                };
                let path = canvas::Path::rounded_rectangle(
                    scrollbar.position(),
                    scrollbar.size(),
                    border::radius(SCROLLBAR_WIDTH / 2.0),
                );
                frame.fill(&path, color);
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

        if cursor.position_over(bounds).is_none() {
            return mouse::Interaction::None;
        }

        if cursor
            .position_over(bounds)
            .and_then(|position| {
                hit_slot(
                    local(position, bounds),
                    bounds.size(),
                    self.state.offset,
                    &self.layout,
                )
            })
            .is_some()
        {
            mouse::Interaction::Pointer
        } else {
            mouse::Interaction::Idle
        }
    }
}

impl Canvas<'_> {
    fn paint_still_ink(
        &self,
        renderer: &iced::Renderer,
        canvas: Size,
        source: u32,
        picture: Rectangle,
        size: PageSize,
    ) {
        let (Some(annotations), Some(edits)) = (self.annotations, self.edits) else {
            return;
        };
        // One geometry per thumbnail. iced 0.14 drops a mesh whose clip misses the
        // layer and then reads the next mesh's indices from the wrong offset, which
        // turns every later shape into stray triangles. Separate groups stay intact.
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

pub(super) fn wheel_scroll(delta: &mouse::ScrollDelta) -> f32 {
    let lines = match delta {
        mouse::ScrollDelta::Lines { y, .. } => *y,
        mouse::ScrollDelta::Pixels { y, .. } => *y / 56.0,
    };

    -lines * 56.0
}

fn local(point: Point, bounds: Rectangle) -> Point {
    Point::new(point.x - bounds.x, point.y - bounds.y)
}

pub(super) fn hit_slot(point: Point, size: Size, offset: f32, layout: &PageLayout) -> Option<u32> {
    if point.x < 0.0
        || point.x > size.width - SCROLLBAR_WIDTH - 4.0
        || point.y < 0.0
        || point.y > size.height
        || layout.tops.is_empty()
    {
        return None;
    }

    Some(layout.slot_at(point.y + offset))
}

fn drop_slot(y: f32, layout: &PageLayout) -> u32 {
    layout.slot_at(y)
}

fn scrollbar_rect(size: Size, offset: f32, layout: &PageLayout) -> Option<Rectangle> {
    let content = layout.height;

    if content <= size.height || size.height <= 0.0 {
        return None;
    }

    let height = size.height - SCROLLBAR_INSET * 2.0;
    let thumb = (height * size.height / content).max(36.0).min(height);
    let travel = height - thumb;
    let y = SCROLLBAR_INSET + travel * (offset / (content - size.height)).clamp(0.0, 1.0);

    Some(Rectangle {
        x: size.width - SCROLLBAR_WIDTH - 4.0,
        y,
        width: SCROLLBAR_WIDTH,
        height: thumb,
    })
}

fn scroll_offset(point: Point, height: f32, layout: &PageLayout, drag: &ScrollDrag) -> f32 {
    let content = layout.height;
    let travel = (height - SCROLLBAR_INSET * 2.0 - 36.0).max(1.0);
    (drag.offset + (point.y - drag.position.y) * (content - height) / travel)
        .clamp(0.0, (content - height).max(0.0))
}
