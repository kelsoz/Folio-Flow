//! Interactive page-cropping overlay and floating action capsule.

use iced::advanced::graphics::geometry::Renderer as _;
use iced::advanced::layout::{self, Layout};
use iced::advanced::renderer::{self, Quad, Renderer as _};
use iced::advanced::widget::{self, Tree, Widget};
use iced::advanced::{Clipboard, Shell};
use iced::mouse;
use iced::widget::{button, canvas, container, row, space, text};
use iced::{Center, Color, Element, Event, Fill, Length, Point, Rectangle, Size};

#[derive(Debug, Clone)]
pub enum Message {
    Toggle,
    Update(NormalizedCrop),
    Scope(CropScope),
    Reset,
    Apply,
    Cancel,
    /// Enter or leave the guide that splits the page in two.
    Split(SplitAxis),
    /// Commit a split at `at` (`0.0..=1.0`) along `axis`.
    PlaceSplit {
        axis: SplitAxis,
        at: f32,
    },
}

/// Where a guide cuts the page. Horizontal divides top from bottom.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SplitAxis {
    Horizontal,
    Vertical,
}

impl SplitAxis {
    /// Two crops on either side of `at`, each at least [`NormalizedCrop::MIN_SPAN`].
    pub fn halves(self, at: f32) -> Option<(NormalizedCrop, NormalizedCrop)> {
        let at = at.clamp(NormalizedCrop::MIN_SPAN, 1.0 - NormalizedCrop::MIN_SPAN);
        let (first, second) = match self {
            SplitAxis::Horizontal => (
                NormalizedCrop::new(0.0, 0.0, 1.0, at),
                NormalizedCrop::new(0.0, at, 1.0, 1.0),
            ),
            SplitAxis::Vertical => (
                NormalizedCrop::new(0.0, 0.0, at, 1.0),
                NormalizedCrop::new(at, 0.0, 1.0, 1.0),
            ),
        };
        (first.is_valid() && second.is_valid()).then_some((first, second))
    }
}

use crate::app::{App, Message as AppMessage};
use crate::engine::NormalizedCrop;
use crate::ui::theme::{self, Palette};

/// Which pages the crop operation applies to.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CropScope {
    CurrentPage,
    SelectedPages,
    AllPages,
}

/// Active interactive crop session on a Reader page.
#[derive(Debug, Clone)]
pub struct CropSession {
    /// Viewer slot index of the page displaying the interactive crop frame.
    pub page: u32,
    /// Multi-page selection captured if crop was opened from the Organizer.
    pub selected_slots: Vec<u32>,
    /// Target scope when confirming the crop.
    pub scope: CropScope,
    /// Current visual normalized crop rectangle (`0.0..=1.0`, top-left origin).
    pub rect: NormalizedCrop,
    /// Guide that splits this page into two. `None` is ordinary crop dragging.
    pub split: Option<SplitAxis>,
}

impl CropSession {
    pub fn new(page: u32, selected_slots: Vec<u32>) -> Self {
        let scope = if selected_slots.len() > 1 {
            CropScope::SelectedPages
        } else {
            CropScope::CurrentPage
        };
        Self {
            page,
            selected_slots,
            scope,
            rect: NormalizedCrop::FULL,
            split: None,
        }
    }

    pub fn target_slots(&self, page_count: u32) -> Vec<u32> {
        match self.scope {
            CropScope::CurrentPage => {
                if self.page < page_count {
                    vec![self.page]
                } else {
                    Vec::new()
                }
            }
            CropScope::SelectedPages => self
                .selected_slots
                .iter()
                .copied()
                .filter(|&slot| slot < page_count)
                .collect(),
            CropScope::AllPages => (0..page_count).collect(),
        }
    }
}

/// Renders the direct-manipulation crop overlay aligned with the Reader viewport.
pub fn overlay_view(app: &App) -> Option<Element<'_, AppMessage>> {
    let session = app.tab.crop.as_ref()?;
    if session.page >= app.tab.viewer.page_count() {
        return None;
    }
    let page_rect = app.tab.viewer.page_rect(session.page);
    if page_rect.width <= 1.0 || page_rect.height <= 1.0 {
        return None;
    }
    let insets = app.reader_insets_at(app.window_size.width);
    let reader = Rectangle {
        x: insets.left,
        y: insets.top,
        width: (app.window_size.width - insets.left - insets.right).max(1.0),
        height: (app.window_size.height - insets.top - insets.bottom).max(1.0),
    };
    Some(Element::new(CropOverlay {
        page_rect,
        crop: session.rect,
        palette: app.palette,
        split: session.split,
        reader,
    }))
}

/// Renders the floating bottom-center crop action capsule.
pub fn action_bar(app: &App) -> Option<Element<'_, AppMessage>> {
    let session = app.tab.crop.as_ref()?;
    let doc = app.tab.viewer.document()?;
    let page_count = app.tab.viewer.page_count();
    let palette = app.palette;
    let lang = app.language;

    let size = doc
        .pages
        .get(session.page as usize)
        .copied()
        .unwrap_or(crate::engine::PageSize {
            width: 595.0,
            height: 842.0,
        });
    let crop_w = ((session.rect.x1 - session.rect.x0) * size.width)
        .round()
        .max(1.0) as u32;
    let crop_h = ((session.rect.y1 - session.rect.y0) * size.height)
        .round()
        .max(1.0) as u32;
    let dims_label = format!("{crop_w} × {crop_h} pt");

    let target_slots = session.target_slots(page_count);
    let has_existing_crop = target_slots.iter().any(|&slot| {
        app.tab
            .edits
            .current()
            .crop_of(app.tab.edits.current().order.source_at(slot))
            .is_some()
    });

    let scope_btn = |label: String, scope: CropScope| {
        let active = session.scope == scope;
        crate::ui::tactile::press_bounce(
            button(text(label).size(theme::TEXT_CHROME).color(if active {
                palette.on_accent
            } else {
                palette.muted
            }))
            .padding([5, 10])
            .on_press(AppMessage::Crop(Message::Scope(scope)))
            .style(move |_, status| theme::ghost_button(palette, status, active)),
        )
    };

    let mut scope_row = row![scope_btn(
        lang.pick("当前页", "Current").into(),
        CropScope::CurrentPage,
    )]
    .spacing(2)
    .align_y(Center);

    if session.selected_slots.len() > 1 {
        let count = session.selected_slots.len();
        let label = match lang {
            crate::i18n::Language::Zh => format!("已选 {count} 页"),
            crate::i18n::Language::En => format!("{count} selected"),
        };
        scope_row = scope_row.push(scope_btn(label, CropScope::SelectedPages));
    }

    if page_count > 1 {
        scope_row = scope_row.push(scope_btn(
            lang.pick("全部页", "All pages").into(),
            CropScope::AllPages,
        ));
    }

    let divider =
        || container(space().width(1).height(18)).style(move |_| theme::toolbar_divider(palette));

    let reset_label = if has_existing_crop {
        lang.pick("还原原页", "Restore")
    } else {
        lang.pick("重置", "Reset")
    };
    let can_reset = has_existing_crop || !session.rect.is_full();
    let can_apply = !session.rect.is_full() && session.rect.is_valid() && !target_slots.is_empty();

    let split_btn = |label: &'static str, axis: SplitAxis| {
        let active = session.split == Some(axis);
        crate::ui::tactile::press_bounce(
            button(text(label).size(theme::TEXT_CHROME).color(if active {
                palette.on_accent
            } else {
                palette.text
            }))
            .padding([6, 10])
            .on_press(AppMessage::Crop(Message::Split(axis)))
            .style(move |_, status| theme::ghost_button(palette, status, active)),
        )
    };

    let capsule = container(
        row![
            text(dims_label)
                .size(theme::TEXT_CHROME)
                .color(palette.muted)
                .wrapping(text::Wrapping::None),
            split_btn(lang.pick("横切", "Horizontal"), SplitAxis::Horizontal),
            split_btn(lang.pick("竖切", "Vertical"), SplitAxis::Vertical),
            divider(),
            scope_row,
            divider(),
            crate::ui::tactile::press_bounce(
                button(
                    text(reset_label)
                        .size(theme::TEXT_CHROME)
                        .color(if can_reset {
                            palette.text
                        } else {
                            palette.faint
                        }),
                )
                .padding([6, 10])
                .on_press_maybe(can_reset.then_some(AppMessage::Crop(Message::Reset)))
                .style(move |_, status| theme::ghost_button(palette, status, false)),
            ),
            crate::ui::tactile::press_bounce(
                button(
                    text(lang.pick("取消", "Cancel"))
                        .size(theme::TEXT_CHROME)
                        .color(palette.muted)
                )
                .padding([6, 10])
                .on_press(AppMessage::Crop(Message::Cancel))
                .style(move |_, status| theme::ghost_button(palette, status, false)),
            ),
            crate::ui::tactile::press_bounce(
                button(
                    text(lang.pick("应用裁切", "Apply"))
                        .size(theme::TEXT_CHROME)
                        .font(crate::ui::strong()),
                )
                .padding([6, 14])
                .on_press_maybe(can_apply.then_some(AppMessage::Crop(Message::Apply)))
                .style(move |_, status| theme::primary_button(palette, status)),
            ),
        ]
        .spacing(8)
        .align_y(Center),
    )
    .padding([6, 12])
    .style(move |_| theme::capsule(palette));

    Some(
        container(crate::ui::tactile::pop_in(
            iced::Vector::new(0.0, 12.0),
            capsule,
        ))
        .width(Fill)
        .height(Fill)
        .align_x(Center)
        .align_bottom(Fill)
        .padding(iced::Padding {
            bottom: 24.0,
            ..iced::Padding::ZERO
        })
        .into(),
    )
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Handle {
    TopLeft,
    TopRight,
    BottomLeft,
    BottomRight,
    Top,
    Bottom,
    Left,
    Right,
    Move,
}

#[derive(Debug, Clone, Copy)]
struct DragState {
    handle: Handle,
    start_cursor: Point,
    start_crop: NormalizedCrop,
}

#[derive(Default)]
struct OverlayState {
    drag: Option<DragState>,
    /// Latest pointer, in window coordinates, for the split guide.
    cursor: Option<Point>,
}

struct CropOverlay {
    page_rect: Rectangle,
    crop: NormalizedCrop,
    palette: Palette,
    split: Option<SplitAxis>,
    /// Reader viewport in window coordinates. Crop chrome is clipped to this
    /// so a page scrolled under the title bar stays covered, as in reading.
    reader: Rectangle,
}

impl CropOverlay {
    const CORNER_HIT: f32 = 14.0;
    const EDGE_HIT: f32 = 10.0;

    fn crop_screen_rect(&self, origin: Point) -> Rectangle {
        let p = self.page_rect;
        Rectangle {
            x: origin.x + p.x + self.crop.x0 * p.width,
            y: origin.y + p.y + self.crop.y0 * p.height,
            width: (self.crop.x1 - self.crop.x0) * p.width,
            height: (self.crop.y1 - self.crop.y0) * p.height,
        }
    }

    fn hit_test(&self, origin: Point, cursor: Point) -> Option<Handle> {
        let r = self.crop_screen_rect(origin);
        let left = r.x;
        let right = r.x + r.width;
        let top = r.y;
        let bottom = r.y + r.height;

        let near = |px: f32, py: f32| {
            (cursor.x - px).abs() <= Self::CORNER_HIT && (cursor.y - py).abs() <= Self::CORNER_HIT
        };

        if near(left, top) {
            return Some(Handle::TopLeft);
        }
        if near(right, top) {
            return Some(Handle::TopRight);
        }
        if near(left, bottom) {
            return Some(Handle::BottomLeft);
        }
        if near(right, bottom) {
            return Some(Handle::BottomRight);
        }

        let in_x = cursor.x >= left - Self::EDGE_HIT && cursor.x <= right + Self::EDGE_HIT;
        let in_y = cursor.y >= top - Self::EDGE_HIT && cursor.y <= bottom + Self::EDGE_HIT;

        if in_x && (cursor.y - top).abs() <= Self::EDGE_HIT {
            return Some(Handle::Top);
        }
        if in_x && (cursor.y - bottom).abs() <= Self::EDGE_HIT {
            return Some(Handle::Bottom);
        }
        if in_y && (cursor.x - left).abs() <= Self::EDGE_HIT {
            return Some(Handle::Left);
        }
        if in_y && (cursor.x - right).abs() <= Self::EDGE_HIT {
            return Some(Handle::Right);
        }

        if r.contains(cursor) {
            return Some(Handle::Move);
        }

        None
    }

    fn apply_drag(&self, drag: DragState, cursor: Point) -> NormalizedCrop {
        let dx = (cursor.x - drag.start_cursor.x) / self.page_rect.width.max(1.0);
        let dy = (cursor.y - drag.start_cursor.y) / self.page_rect.height.max(1.0);
        let min_span = NormalizedCrop::MIN_SPAN.max(24.0 / self.page_rect.width.max(24.0));
        let min_span_y = NormalizedCrop::MIN_SPAN.max(24.0 / self.page_rect.height.max(24.0));
        let mut c = drag.start_crop;

        match drag.handle {
            Handle::Move => {
                let w = c.x1 - c.x0;
                let h = c.y1 - c.y0;
                let nx0 = (c.x0 + dx).clamp(0.0, (1.0 - w).max(0.0));
                let ny0 = (c.y0 + dy).clamp(0.0, (1.0 - h).max(0.0));
                return NormalizedCrop::new(nx0, ny0, nx0 + w, ny0 + h);
            }
            Handle::Left => {
                c.x0 = (c.x0 + dx).clamp(0.0, (c.x1 - min_span).max(0.0));
            }
            Handle::Right => {
                c.x1 = (c.x1 + dx).clamp((c.x0 + min_span).min(1.0), 1.0);
            }
            Handle::Top => {
                c.y0 = (c.y0 + dy).clamp(0.0, (c.y1 - min_span_y).max(0.0));
            }
            Handle::Bottom => {
                c.y1 = (c.y1 + dy).clamp((c.y0 + min_span_y).min(1.0), 1.0);
            }
            Handle::TopLeft => {
                c.x0 = (c.x0 + dx).clamp(0.0, (c.x1 - min_span).max(0.0));
                c.y0 = (c.y0 + dy).clamp(0.0, (c.y1 - min_span_y).max(0.0));
            }
            Handle::TopRight => {
                c.x1 = (c.x1 + dx).clamp((c.x0 + min_span).min(1.0), 1.0);
                c.y0 = (c.y0 + dy).clamp(0.0, (c.y1 - min_span_y).max(0.0));
            }
            Handle::BottomLeft => {
                c.x0 = (c.x0 + dx).clamp(0.0, (c.x1 - min_span).max(0.0));
                c.y1 = (c.y1 + dy).clamp((c.y0 + min_span_y).min(1.0), 1.0);
            }
            Handle::BottomRight => {
                c.x1 = (c.x1 + dx).clamp((c.x0 + min_span).min(1.0), 1.0);
                c.y1 = (c.y1 + dy).clamp((c.y0 + min_span_y).min(1.0), 1.0);
            }
        }

        // Snap edges close to 0 or 1 so users can easily reach full page edge.
        const SNAP: f32 = 0.008;
        if c.x0 < SNAP {
            c.x0 = 0.0;
        }
        if c.y0 < SNAP {
            c.y0 = 0.0;
        }
        if 1.0 - c.x1 < SNAP {
            c.x1 = 1.0;
        }
        if 1.0 - c.y1 < SNAP {
            c.y1 = 1.0;
        }
        c
    }

    /// Reader area this overlay is allowed to paint and hit, in window coordinates.
    fn clip_rect(&self, bounds: Rectangle) -> Rectangle {
        self.reader.intersection(&bounds).unwrap_or(Rectangle {
            x: bounds.x,
            y: bounds.y,
            width: 0.0,
            height: 0.0,
        })
    }

    fn page_window(&self, origin: Point) -> Rectangle {
        Rectangle {
            x: origin.x + self.page_rect.x,
            y: origin.y + self.page_rect.y,
            width: self.page_rect.width,
            height: self.page_rect.height,
        }
    }

    /// Fraction along the split axis for a window point on the page.
    fn split_at(&self, origin: Point, cursor: Point) -> Option<f32> {
        let page = self.page_window(origin);
        if page.width < 1.0 || page.height < 1.0 || !page.contains(cursor) {
            return None;
        }
        let at = match self.split? {
            SplitAxis::Horizontal => (cursor.y - page.y) / page.height,
            SplitAxis::Vertical => (cursor.x - page.x) / page.width,
        };
        Some(at.clamp(NormalizedCrop::MIN_SPAN, 1.0 - NormalizedCrop::MIN_SPAN))
    }
}

impl Widget<AppMessage, iced::Theme, iced::Renderer> for CropOverlay {
    fn tag(&self) -> widget::tree::Tag {
        widget::tree::Tag::of::<OverlayState>()
    }

    fn state(&self) -> widget::tree::State {
        widget::tree::State::new(OverlayState::default())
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
        shell: &mut Shell<'_, AppMessage>,
        _viewport: &Rectangle,
    ) {
        let state = tree.state.downcast_mut::<OverlayState>();
        let bounds = layout.bounds();
        let origin = bounds.position();
        let clip = self.clip_rect(bounds);

        match event {
            Event::Mouse(mouse::Event::CursorMoved { .. }) => {
                let pos = cursor.position().filter(|pos| clip.contains(*pos));
                if self.split.is_some() && state.cursor != pos {
                    state.cursor = pos;
                    shell.request_redraw();
                }
                if self.split.is_some() {
                    return;
                }
                if let Some(drag) = state.drag
                    && let Some(pos) = cursor.position()
                {
                    let next = self.apply_drag(drag, pos);
                    if next != self.crop {
                        shell.publish(AppMessage::Crop(Message::Update(next)));
                    }
                    shell.capture_event();
                }
            }
            Event::Mouse(mouse::Event::CursorLeft) => {
                if state.cursor.take().is_some() && self.split.is_some() {
                    shell.request_redraw();
                }
            }
            Event::Mouse(mouse::Event::ButtonPressed(mouse::Button::Left)) => {
                let Some(pos) = cursor.position() else {
                    return;
                };
                if !clip.contains(pos) {
                    return;
                }
                if let Some(axis) = self.split {
                    if let Some(at) = self.split_at(origin, pos) {
                        shell.publish(AppMessage::Crop(Message::PlaceSplit { axis, at }));
                        shell.capture_event();
                    }
                    return;
                }
                if bounds.contains(pos)
                    && let Some(handle) = self.hit_test(origin, pos)
                {
                    state.drag = Some(DragState {
                        handle,
                        start_cursor: pos,
                        start_crop: self.crop,
                    });
                    shell.capture_event();
                    shell.request_redraw();
                }
            }
            Event::Mouse(mouse::Event::ButtonReleased(mouse::Button::Left))
                if state.drag.take().is_some() =>
            {
                shell.capture_event();
                shell.request_redraw();
            }
            _ => {}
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
        let state = tree.state.downcast_ref::<OverlayState>();
        if self.split.is_some() {
            return if cursor
                .position()
                .is_some_and(|pos| self.clip_rect(layout.bounds()).contains(pos))
            {
                mouse::Interaction::Crosshair
            } else {
                mouse::Interaction::None
            };
        }
        let handle = if let Some(drag) = state.drag {
            Some(drag.handle)
        } else if let Some(pos) = cursor.position()
            && layout.bounds().contains(pos)
        {
            self.hit_test(layout.bounds().position(), pos)
        } else {
            None
        };

        match handle {
            Some(Handle::TopLeft | Handle::BottomRight) => {
                mouse::Interaction::ResizingDiagonallyDown
            }
            Some(Handle::TopRight | Handle::BottomLeft) => mouse::Interaction::ResizingDiagonallyUp,
            Some(Handle::Top | Handle::Bottom) => mouse::Interaction::ResizingVertically,
            Some(Handle::Left | Handle::Right) => mouse::Interaction::ResizingHorizontally,
            Some(Handle::Move) => {
                if state.drag.is_some() {
                    mouse::Interaction::Grabbing
                } else {
                    mouse::Interaction::Grab
                }
            }
            None => mouse::Interaction::None,
        }
    }

    fn draw(
        &self,
        tree: &Tree,
        renderer: &mut iced::Renderer,
        _theme: &iced::Theme,
        _style: &renderer::Style,
        layout: Layout<'_>,
        _cursor: mouse::Cursor,
        _viewport: &Rectangle,
    ) {
        let state = tree.state.downcast_ref::<OverlayState>();
        let bounds = layout.bounds();
        let origin = bounds.position();
        let clip = self.clip_rect(bounds);
        if clip.width < 1.0 || clip.height < 1.0 {
            return;
        }
        let page = self.page_window(origin);
        let crop = self.crop_screen_rect(origin);

        renderer.with_layer(clip, |renderer| {
            let scrim = Color::from_rgba(0.0, 0.0, 0.0, 0.45);
            let fill_rect = |renderer: &mut iced::Renderer, r: Rectangle, color: Color| {
                let Some(r) = r.intersection(&clip) else {
                    return;
                };
                if r.width > 0.5 && r.height > 0.5 {
                    renderer.fill_quad(
                        Quad {
                            bounds: r,
                            ..Quad::default()
                        },
                        color,
                    );
                }
            };

            // 4 scrim rectangles outside the crop region on the active page.
            fill_rect(
                renderer,
                Rectangle {
                    x: page.x,
                    y: page.y,
                    width: page.width,
                    height: (crop.y - page.y).max(0.0),
                },
                scrim,
            );
            fill_rect(
                renderer,
                Rectangle {
                    x: page.x,
                    y: crop.y + crop.height,
                    width: page.width,
                    height: (page.y + page.height - (crop.y + crop.height)).max(0.0),
                },
                scrim,
            );
            fill_rect(
                renderer,
                Rectangle {
                    x: page.x,
                    y: crop.y,
                    width: (crop.x - page.x).max(0.0),
                    height: crop.height,
                },
                scrim,
            );
            fill_rect(
                renderer,
                Rectangle {
                    x: crop.x + crop.width,
                    y: crop.y,
                    width: (page.x + page.width - (crop.x + crop.width)).max(0.0),
                    height: crop.height,
                },
                scrim,
            );

            // Subtle rule-of-thirds grid while dragging.
            if state.drag.is_some() {
                let grid_color = Color::from_rgba(1.0, 1.0, 1.0, 0.45);
                for i in 1..=2 {
                    let frac = i as f32 / 3.0;
                    fill_rect(
                        renderer,
                        Rectangle {
                            x: crop.x + crop.width * frac,
                            y: crop.y,
                            width: 1.0,
                            height: crop.height,
                        },
                        grid_color,
                    );
                    fill_rect(
                        renderer,
                        Rectangle {
                            x: crop.x,
                            y: crop.y + crop.height * frac,
                            width: crop.width,
                            height: 1.0,
                        },
                        grid_color,
                    );
                }
            }

            // Accent edge, clipped to the reader so it cannot paint over the title bar.
            let edge = 1.5;
            let accent = self.palette.accent;
            fill_rect(
                renderer,
                Rectangle {
                    x: crop.x,
                    y: crop.y,
                    width: crop.width,
                    height: edge,
                },
                accent,
            );
            fill_rect(
                renderer,
                Rectangle {
                    x: crop.x,
                    y: crop.y + crop.height - edge,
                    width: crop.width,
                    height: edge,
                },
                accent,
            );
            fill_rect(
                renderer,
                Rectangle {
                    x: crop.x,
                    y: crop.y,
                    width: edge,
                    height: crop.height,
                },
                accent,
            );
            fill_rect(
                renderer,
                Rectangle {
                    x: crop.x + crop.width - edge,
                    y: crop.y,
                    width: edge,
                    height: crop.height,
                },
                accent,
            );

            if let Some(axis) = self.split
                && let Some(cursor) = state.cursor
                && let Some(at) = self.split_at(origin, cursor)
            {
                let (x, y, w, h) = match axis {
                    SplitAxis::Horizontal => {
                        let y = page.y + page.height * at;
                        (page.x, y, page.width, 1.0)
                    }
                    SplitAxis::Vertical => {
                        let x = page.x + page.width * at;
                        (x, page.y, 1.0, page.height)
                    }
                };
                let dash = 8.0_f32;
                let gap = 6.0_f32;
                let span = if axis == SplitAxis::Horizontal { w } else { h };
                let mut offset = 0.0;
                while offset < span {
                    let len = dash.min(span - offset);
                    let piece = if axis == SplitAxis::Horizontal {
                        Rectangle {
                            x: x + offset,
                            y: y - 0.5,
                            width: len,
                            height: 2.0,
                        }
                    } else {
                        Rectangle {
                            x: x - 0.5,
                            y: y + offset,
                            width: 2.0,
                            height: len,
                        }
                    };
                    fill_rect(renderer, piece, Color::from_rgba(0.0, 0.0, 0.0, 0.55));
                    let core = if axis == SplitAxis::Horizontal {
                        Rectangle {
                            x: piece.x,
                            y: piece.y + 0.5,
                            width: piece.width,
                            height: 1.0,
                        }
                    } else {
                        Rectangle {
                            x: piece.x + 0.5,
                            y: piece.y,
                            width: 1.0,
                            height: piece.height,
                        }
                    };
                    fill_rect(renderer, core, Color::WHITE);
                    offset += dash + gap;
                }
            }

            // Corner L-brackets and edge midpoint handles via canvas frame.
            let mut frame = canvas::Frame::new(renderer, bounds.size());
            let local_crop = Rectangle {
                x: crop.x - origin.x,
                y: crop.y - origin.y,
                width: crop.width,
                height: crop.height,
            };
            let arm = 16.0_f32
                .min(local_crop.width * 0.25)
                .min(local_crop.height * 0.25);
            let thick = 3.0;
            let outline = Color::from_rgba(0.0, 0.0, 0.0, 0.35);
            let handle_color = Color::WHITE;

            let mut draw_bar = |x: f32, y: f32, w: f32, h: f32| {
                let visible = Rectangle {
                    x: origin.x + x,
                    y: origin.y + y,
                    width: w,
                    height: h,
                };
                if visible.intersection(&clip).is_none() {
                    return;
                }
                frame.fill_rectangle(
                    Point::new(x - 0.5, y - 0.5),
                    Size::new(w + 1.0, h + 1.0),
                    outline,
                );
                frame.fill_rectangle(Point::new(x, y), Size::new(w, h), handle_color);
            };

            let l = local_crop.x;
            let t = local_crop.y;
            let r = local_crop.x + local_crop.width;
            let b = local_crop.y + local_crop.height;

            // Top-left
            draw_bar(l - 1.0, t - 1.0, arm, thick);
            draw_bar(l - 1.0, t - 1.0, thick, arm);
            // Top-right
            draw_bar(r - arm + 1.0, t - 1.0, arm, thick);
            draw_bar(r - thick + 1.0, t - 1.0, thick, arm);
            // Bottom-left
            draw_bar(l - 1.0, b - thick + 1.0, arm, thick);
            draw_bar(l - 1.0, b - arm + 1.0, thick, arm);
            // Bottom-right
            draw_bar(r - arm + 1.0, b - thick + 1.0, arm, thick);
            draw_bar(r - thick + 1.0, b - arm + 1.0, thick, arm);

            // Edge midpoint pills.
            let mid_x = (l + r) * 0.5;
            let mid_y = (t + b) * 0.5;
            let pill = 20.0_f32.min(local_crop.width * 0.25);
            let pill_v = 20.0_f32.min(local_crop.height * 0.25);
            if pill >= 8.0 {
                draw_bar(mid_x - pill * 0.5, t - 1.5, pill, thick);
                draw_bar(mid_x - pill * 0.5, b - thick + 1.5, pill, thick);
            }
            if pill_v >= 8.0 {
                draw_bar(l - 1.5, mid_y - pill_v * 0.5, thick, pill_v);
                draw_bar(r - thick + 1.5, mid_y - pill_v * 0.5, thick, pill_v);
            }

            renderer.with_translation(iced::Vector::new(origin.x, origin.y), |renderer| {
                renderer.draw_geometry(frame.into_geometry());
            });
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_new_crop_selects_the_whole_page() {
        let session = CropSession::new(0, vec![0]);
        assert!(session.rect.is_full());
        assert!(session.split.is_none());
    }

    #[test]
    fn split_halves_meet_at_the_guide_and_cover_the_page() {
        let (top, bottom) = SplitAxis::Horizontal.halves(0.4).unwrap();
        assert_eq!(top.y1, bottom.y0);
        assert!(top.y0 <= 1e-4 && bottom.y1 >= 1.0 - 1e-4);
        assert!(SplitAxis::Horizontal.halves(0.0).unwrap().0.y1 >= NormalizedCrop::MIN_SPAN);

        let (left, right) = SplitAxis::Vertical.halves(0.25).unwrap();
        assert_eq!(left.x1, right.x0);
        assert!(left.x0 <= 1e-4 && right.x1 >= 1.0 - 1e-4);
    }
}
