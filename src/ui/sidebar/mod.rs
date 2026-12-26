//! The sidebar: document outline and page thumbnails.
//!
//! The outline is widget-based and virtualised. The Pages tab uses a canvas so
//! page drags can be captured outside an individual row.

use std::cell::RefCell;
use std::collections::HashSet;
use std::ops::Range;
use std::time::Instant;

use iced::advanced::Renderer as _;
use iced::advanced::layout::{self, Layout};
use iced::advanced::renderer;
use iced::advanced::widget::{self, Tree, Widget};
use iced::advanced::{Clipboard, Shell};
use iced::widget::canvas::Geometry;
use iced::widget::{
    button, column, container, mouse_area, row, scrollable, space, text, text_input, tooltip,
};
use iced::{
    Center, Color, Element, Event, Fill, Length, Padding, Point, Rectangle, Size, Task, border,
    keyboard, mouse, window,
};

#[cfg(test)]
use crate::app::ViewMode;
use crate::app::{App, Message as AppMessage};
use crate::engine::{DocInfo, OutlineItem, PageSize};
use crate::ui::icon::Icon;
use crate::ui::order::PageOrder;
use crate::ui::theme::{self, Palette};
#[cfg(test)]
use crate::ui::viewer::Viewer;

#[derive(Debug, Clone)]
pub enum Message {
    PagesFrame {
        size: Size,
        bounds: Rectangle,
        animating: bool,
    },
    PageClicked {
        source: u32,
    },
    PageDrag {
        source: u32,
        slot: u32,
        scroll: f32,
        clone: bool,
        commit: bool,
    },
    PagesScrolled(f32),
    Wheel(f32),
    TrackpadWheel(f32),
    StopWheel,
    Resize(Resize),
    Scrolled(scrollable::Viewport),
    ShowTab(Tab),
    ToggleOutline(usize),
    OpenOutline(usize),
    ToggleAllOutline,
    AddBookmark,
    DeleteBookmark,
    RenameBookmark(u64),
    RenameInput(String),
    RenameSubmit,
}

pub const HEADER: f32 = 56.0;
pub const FOOTER: f32 = 54.0;

pub fn header_height(style: theme::ChromeStyle) -> f32 {
    match style {
        theme::ChromeStyle::Windows => HEADER,
        theme::ChromeStyle::MacOs => theme::MAC_CHROME_HEIGHT + HEADER,
    }
}

pub fn footer_height() -> f32 {
    FOOTER
}
pub const RESIZE_INSET: f32 = 2.0;
pub const RESIZE_OUTSET: f32 = 8.0;
pub const RESIZE_HANDLE_WIDTH: f32 = RESIZE_INSET + RESIZE_OUTSET;
pub(super) const TAB_GROUP_WIDTH: f32 = 192.0;
pub(super) const TAB_GROUP_HEIGHT: f32 = 42.0;
pub(super) const TAB_INSET: f32 = 4.0;
pub(super) const OUTLINE_ROW: f32 = 28.0;
pub(super) const PAGE_MAX_WIDTH: f32 = 160.0;
pub(super) const PAGE_MAX_HEIGHT: f32 = 152.0;
pub(super) const LIST_TOP_PAD: f32 = 4.0;
pub(super) const LIST_BOTTOM_PAD: f32 = 12.0;
pub(super) const CARD_PAD_X: f32 = 7.0;
pub(super) const CARD_PAD_TOP: f32 = 6.0;
pub(super) const CARD_PAD_BOTTOM: f32 = 6.0;
pub(super) const PAGE_NUMBER_GAP: f32 = 5.0;
pub(super) const PAGE_NUMBER_HEIGHT: f32 = 14.0;
pub(super) const ROW_GAP: f32 = 8.0;
pub(super) const OVERSCAN: usize = 3;
pub(super) const SCROLLBAR_WIDTH: f32 = 5.0;
pub(super) const SCROLLBAR_INSET: f32 = 10.0;
pub(super) const DRAG_SLACK: f32 = 6.0;
pub(super) const AUTO_SCROLL_EDGE: f32 = 26.0;
pub(super) const AUTO_SCROLL_STEP: f32 = 20.0;
pub(super) const EXTERNAL_GAP: f32 = 48.0;

pub(super) fn fit_page(size: PageSize, max_width: f32, max_height: f32) -> (f32, f32) {
    let scale = (max_width / size.width).min(max_height / size.height);
    (
        (size.width * scale).round().max(1.0),
        (size.height * scale).round().max(1.0),
    )
}

#[derive(Clone, Default)]
pub(super) struct PageLayout {
    rows: Vec<f32>,
    pictures: Vec<Size>,
    tops: Vec<f32>,
    height: f32,
}

impl PageLayout {
    fn new(pages: &[PageSize], width: f32, order: &PageOrder, document_order: &PageOrder) -> Self {
        let max_width = (width - 36.0).clamp(88.0, PAGE_MAX_WIDTH);
        let mut rows = Vec::with_capacity(order.as_sources().len());
        let mut tops = Vec::with_capacity(order.as_sources().len());
        let mut pictures = Vec::with_capacity(order.as_sources().len());
        let mut y = LIST_TOP_PAD;

        for (slot, source) in order.as_sources().iter().copied().enumerate() {
            let document_slot = document_order.slot_of(source).unwrap_or(slot as u32) as usize;
            let picture = pages.get(document_slot).map_or(Size::ZERO, |size| {
                let (width, height) = fit_page(*size, max_width, PAGE_MAX_HEIGHT);
                Size::new(width, height)
            });
            let row = if picture.height > 0.0 {
                CARD_PAD_TOP
                    + picture.height
                    + PAGE_NUMBER_GAP
                    + PAGE_NUMBER_HEIGHT
                    + CARD_PAD_BOTTOM
                    + ROW_GAP
            } else {
                0.0
            };
            pictures.push(picture);
            tops.push(y);
            rows.push(row);
            y += row;
        }
        if !rows.is_empty() {
            y += LIST_BOTTOM_PAD;
        }

        Self {
            rows,
            pictures,
            tops,
            height: y,
        }
    }

    fn row_height(&self, slot: u32) -> f32 {
        self.rows.get(slot as usize).copied().unwrap_or(0.0)
    }

    fn slot_top(&self, slot: u32) -> f32 {
        self.tops.get(slot as usize).copied().unwrap_or(self.height)
    }

    fn picture_rect(&self, slot: u32, width: f32, offset: f32, dy: f32) -> Option<Rectangle> {
        let picture = *self.pictures.get(slot as usize)?;
        (picture.width > 0.0 && picture.height > 0.0).then_some(Rectangle {
            x: ((width - picture.width) / 2.0).round(),
            y: (self.slot_top(slot) - offset + dy + CARD_PAD_TOP).round(),
            width: picture.width,
            height: picture.height,
        })
    }

    fn slot_at(&self, y: f32) -> u32 {
        if self.tops.is_empty() {
            return 0;
        }

        self.tops
            .partition_point(|top| *top <= y)
            .saturating_sub(1)
            .min(self.tops.len() - 1) as u32
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Resize {
    Begin,
    Preview(f32),
    Commit(f32),
    Cancel,
    Reset,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Tab {
    #[default]
    Pages,
    Outline,
}

impl Tab {
    fn scroll_id(self) -> iced::widget::Id {
        iced::widget::Id::new(match self {
            Tab::Outline => "sidebar-outline",
            Tab::Pages => "sidebar-pages",
        })
    }
}

pub struct State {
    pub open: bool,
    pub width: Option<f32>,
    pub drop_bounds: Rectangle,
    pub tab: Tab,
    pub offset: f32,
    wheel: Option<crate::motion::WheelScroll>,
    trackpad_y: crate::motion::TrackpadElasticAxis,
    pub height: f32,
    pages_size: Size,
    page_sizes: Vec<PageSize>,
    page_count: usize,
    expanded: HashSet<u64>,
    rows: Vec<usize>,
    active: Option<usize>,
    /// Bookmark the user clicked. Kept while the view is still on its page, or
    /// still scrolling there, so a later sibling with the same page does not
    /// take the highlight.
    clicked: Option<usize>,
    followed_page: Option<u32>,
    /// Vector ink for the page thumbnails. Filled while the canvas draws, then
    /// painted in a later layer so it sits above the page bitmaps.
    ink_layer: RefCell<Vec<Geometry<iced::Renderer>>>,
}

impl Default for State {
    fn default() -> Self {
        Self {
            open: false,
            width: None,
            drop_bounds: Rectangle::default(),
            tab: Tab::Pages,
            offset: 0.0,
            wheel: None,
            trackpad_y: crate::motion::TrackpadElasticAxis::default(),
            height: 1200.0,
            pages_size: Size::ZERO,
            page_sizes: Vec::new(),
            page_count: 0,
            expanded: HashSet::new(),
            rows: Vec::new(),
            active: None,
            clicked: None,
            followed_page: None,
            ink_layer: RefCell::new(Vec::new()),
        }
    }
}

pub fn reset_scroll() -> Task<AppMessage> {
    Task::batch([Tab::Outline, Tab::Pages].map(|tab| {
        iced::widget::operation::snap_to(tab.scroll_id(), scrollable::RelativeOffset::START)
    }))
}

fn has_children(items: &[OutlineItem], index: usize) -> bool {
    items
        .get(index + 1)
        .is_some_and(|next| next.depth > items[index].depth)
}

impl State {
    pub fn set_document(&mut self, doc: &DocInfo) {
        self.wheel = None;
        self.update_document(doc);
        self.offset = 0.0;
    }

    pub fn clear_document(&mut self) {
        self.wheel = None;
        self.offset = 0.0;
        self.page_count = 0;
        self.page_sizes.clear();
        self.expanded.clear();
        self.rows.clear();
        self.active = None;
        self.clicked = None;
        self.followed_page = None;
    }

    pub fn update_page_document(&mut self, doc: &DocInfo) {
        self.page_count = doc.pages.len();
        self.page_sizes = doc.pages.clone();
    }

    pub fn update_document(&mut self, doc: &DocInfo) {
        self.expanded = if doc.outline.len() <= 60 {
            doc.outline.iter().map(|item| item.id).collect()
        } else {
            HashSet::new()
        };
        self.page_count = doc.pages.len();
        self.page_sizes = doc.pages.clone();
        self.active = None;
        self.clicked = None;
        self.followed_page = None;
        self.rebuild(&doc.outline);
    }

    fn page_layout(&self, order: &PageOrder, document_order: &PageOrder) -> PageLayout {
        PageLayout::new(
            &self.page_sizes,
            self.pages_size.width,
            order,
            document_order,
        )
    }

    pub fn scroll_for_insertion(
        &mut self,
        delta: f32,
        order: &PageOrder,
        document_order: &PageOrder,
    ) {
        let layout = self.page_layout(order, document_order);
        self.offset = (self.offset + delta).clamp(
            0.0,
            (layout.height + EXTERNAL_GAP - self.pages_size.height).max(0.0),
        );
    }

    pub fn insertion_slot(
        &self,
        y: f32,
        order: &PageOrder,
        document_order: &PageOrder,
        preview: Option<u32>,
    ) -> u32 {
        let layout = self.page_layout(order, document_order);
        let mut y = y + self.offset;
        if let Some(gap) = preview {
            let start = layout.slot_top(gap);
            if (start..=start + EXTERNAL_GAP).contains(&y) {
                return gap;
            }
            if y > start {
                y -= EXTERNAL_GAP;
            }
        }
        let slot = layout.slot_at(y);
        (slot + u32::from(y > layout.slot_top(slot) + layout.row_height(slot) / 2.0))
            .min(order.as_sources().len() as u32)
    }

    pub(crate) fn page_tops(&self, order: &PageOrder, document_order: &PageOrder) -> Vec<f32> {
        self.page_layout(order, document_order).tops
    }

    pub fn show(&mut self, tab: Tab) {
        if self.tab != tab {
            self.wheel = None;
            self.tab = tab;
            self.offset = 0.0;
        }
    }

    pub fn refresh_outline(&mut self, items: &[OutlineItem], selected: Option<usize>) {
        self.clicked = selected;
        self.active = selected;
        self.followed_page = None;
        self.rebuild(items);
    }

    pub fn toggle(&mut self, items: &[OutlineItem], index: usize) {
        if let Some(item) = items.get(index) {
            if !self.expanded.remove(&item.id) {
                self.expanded.insert(item.id);
            }
            self.rebuild(items);
        }
    }

    pub fn toggle_all_outline(&mut self, items: &[OutlineItem]) -> Task<AppMessage> {
        let parents: Vec<_> = items
            .iter()
            .enumerate()
            .filter(|(i, _)| has_children(items, *i))
            .map(|(_, item)| item.id)
            .collect();
        if parents.is_empty() {
            return Task::none();
        }
        if parents.iter().any(|id| !self.expanded.contains(id)) {
            self.expanded.extend(parents);
        } else {
            self.expanded.clear();
        }
        self.rebuild(items);
        self.scroll_to_outline(self.active_row())
    }

    pub fn reveal_outline(&mut self, items: &[OutlineItem], index: usize) -> Task<AppMessage> {
        let Some(item) = items.get(index) else {
            return Task::none();
        };
        let mut depth = item.depth;
        for parent in items[..index].iter().rev() {
            if parent.depth < depth {
                self.expanded.insert(parent.id);
                depth = parent.depth;
            }
            if depth == 0 {
                break;
            }
        }
        self.select_outline(index);
        self.rebuild(items);
        self.scroll_to_outline(Some(index))
    }

    fn scroll_to_outline(&mut self, index: Option<usize>) -> Task<AppMessage> {
        if let Some(pos) = index.and_then(|i| self.rows.iter().position(|r| *r == i)) {
            let top = pos as f32 * OUTLINE_ROW;
            if top < self.offset {
                self.offset = top;
            }
            if top + OUTLINE_ROW > self.offset + self.height {
                self.offset = top + OUTLINE_ROW - self.height;
            }
        }
        self.outline_scroll_task()
    }

    fn rebuild(&mut self, items: &[OutlineItem]) {
        self.rows.clear();
        let mut hidden_below: Option<u16> = None;
        for (index, item) in items.iter().enumerate() {
            if let Some(depth) = hidden_below {
                if item.depth > depth {
                    continue;
                }
                hidden_below = None;
            }
            self.rows.push(index);
            if !self.expanded.contains(&item.id) {
                hidden_below = Some(item.depth);
            }
        }
        self.offset = self.offset.clamp(
            0.0,
            (self.rows.len() as f32 * OUTLINE_ROW + 8.0 - self.height).max(0.0),
        );
    }

    pub fn select_outline(&mut self, index: usize) {
        self.clicked = Some(index);
        self.active = Some(index);
    }

    pub fn clicked_outline(&self) -> Option<usize> {
        self.clicked
    }

    #[cfg(test)]
    pub fn follow(&mut self, doc: Option<&DocInfo>, page: u32, pending: Option<u32>) {
        self.follow_outline(doc.map(|doc| doc.outline.as_slice()), page, pending);
    }

    pub fn follow_outline(
        &mut self,
        items: Option<&[OutlineItem]>,
        page: u32,
        pending: Option<u32>,
    ) {
        if let Some(index) = self.clicked {
            if let Some(item) = items.and_then(|items| items.get(index)) {
                let target = item.page;
                if target.is_none()
                    || target == Some(page)
                    || (pending.is_some() && target == pending)
                {
                    self.active = Some(index);
                    if target == Some(page) || target.is_none() {
                        self.followed_page = Some(page);
                    }
                    return;
                }
            }
            self.clicked = None;
        }
        if self.followed_page == Some(page) {
            return;
        }
        self.followed_page = Some(page);
        self.active = items.and_then(|items| {
            items
                .iter()
                .enumerate()
                .filter(|(_, item)| item.page.is_some_and(|target| target <= page))
                .max_by_key(|(index, item)| (item.page, *index))
                .map(|(index, _)| index)
        });
    }

    fn active_row(&self) -> Option<usize> {
        let active = self.active?;

        self.rows
            .partition_point(|row| *row <= active)
            .checked_sub(1)
            .map(|position| self.rows[position])
    }

    pub fn reveal_source(&mut self, source: u32, order: &PageOrder, document_order: &PageOrder) {
        if !self.open || self.tab != Tab::Pages {
            return;
        }

        let Some(slot) = order.slot_of(source) else {
            return;
        };
        let layout = self.page_layout(order, document_order);
        let top = layout.slot_top(slot);
        let row = layout.row_height(slot);
        let maximum = (layout.height - self.pages_size.height).max(0.0);

        let reference_offset = self
            .wheel
            .as_ref()
            .map_or(self.offset, crate::motion::WheelScroll::target);
        if top >= reference_offset && top + row <= reference_offset + self.pages_size.height {
            return;
        }

        let target = (top - (self.pages_size.height - row) / 2.0).clamp(0.0, maximum);
        if (target - self.offset).abs() < 0.5 && self.wheel.is_none() {
            self.offset = target;
            return;
        }
        self.wheel
            .get_or_insert_with(|| crate::motion::WheelScroll::new(self.offset))
            .scroll_to(target, maximum);
    }

    pub fn set_pages_size(
        &mut self,
        size: Size,
        page_count: u32,
        order: &PageOrder,
        document_order: &PageOrder,
    ) -> bool {
        let first = self.pages_size == Size::ZERO && size != Size::ZERO;
        self.pages_size = size;
        self.height = size.height;
        self.page_count = page_count as usize;
        self.clamp_pages(order, document_order);

        if first && self.open && self.tab == Tab::Pages {
            self.offset = 0.0;
        }
        first
    }

    pub fn stop_scroll(&mut self) {
        self.wheel = None;
    }

    /// Apply a wheel delta directly, without elastic overscroll or animation.
    /// The outline uses a different content height from the page grid.
    pub fn scroll_without_inertia(
        &mut self,
        delta: f32,
        order: &PageOrder,
        document_order: &PageOrder,
    ) -> Task<AppMessage> {
        self.wheel = None;
        self.trackpad_y.reset();
        let maximum = if self.tab == Tab::Pages {
            let layout = self.page_layout(order, document_order);
            (layout.height - self.pages_size.height).max(0.0)
        } else {
            (self.rows.len() as f32 * OUTLINE_ROW + 8.0 - self.height).max(0.0)
        };
        self.offset = (self.offset + delta).clamp(0.0, maximum);
        self.outline_scroll_task()
    }

    pub fn stop_scroll_immediately(
        &mut self,
        order: &PageOrder,
        document_order: &PageOrder,
    ) -> Task<AppMessage> {
        self.scroll_without_inertia(0.0, order, document_order)
    }

    pub fn scrolling(&self) -> bool {
        self.wheel.is_some()
    }

    pub fn wheel_by(&mut self, delta: f32, order: &PageOrder, document_order: &PageOrder) {
        let maximum = if self.tab == Tab::Pages {
            let layout = self.page_layout(order, document_order);
            (layout.height - self.pages_size.height).max(0.0)
        } else {
            (self.rows.len() as f32 * OUTLINE_ROW + 8.0 - self.height).max(0.0)
        };
        self.wheel
            .get_or_insert_with(|| crate::motion::WheelScroll::new(self.offset))
            .push(delta, maximum);
    }

    pub fn wheel_by_trackpad(
        &mut self,
        delta: f32,
        order: &PageOrder,
        document_order: &PageOrder,
        phase: crate::motion::TrackpadScrollPhase,
    ) -> Task<AppMessage> {
        let maximum = if self.tab == Tab::Pages {
            let layout = self.page_layout(order, document_order);
            (layout.height - self.pages_size.height).max(0.0)
        } else {
            (self.rows.len() as f32 * OUTLINE_ROW + 8.0 - self.height).max(0.0)
        };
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
        self.outline_scroll_task()
    }

    pub fn end_trackpad_scroll(
        &mut self,
        momentum: bool,
        order: &PageOrder,
        document_order: &PageOrder,
    ) {
        self.trackpad_y.end_gesture(momentum);
        let maximum = if self.tab == Tab::Pages {
            let layout = self.page_layout(order, document_order);
            (layout.height - self.pages_size.height).max(0.0)
        } else {
            (self.rows.len() as f32 * OUTLINE_ROW + 8.0 - self.height).max(0.0)
        };
        let clamped = self.offset.clamp(0.0, maximum);
        if (self.offset - clamped).abs() > 0.02 {
            self.wheel = Some(crate::motion::WheelScroll::snap_back(clamped, maximum, 0.0));
        }
    }

    pub fn outline_scroll_task(&self) -> Task<AppMessage> {
        if self.tab != Tab::Outline {
            return Task::none();
        }
        iced::widget::operation::scroll_to(
            Tab::Outline.scroll_id(),
            scrollable::AbsoluteOffset {
                x: 0.0,
                y: self.offset.max(0.0),
            },
        )
    }

    pub fn advance_scroll(&mut self, now: Instant) {
        if let Some(wheel) = &mut self.wheel
            && !wheel.advance(&mut self.offset, now)
        {
            self.wheel = None;
        }
    }

    pub fn scroll_by(&mut self, delta: f32, order: &PageOrder, document_order: &PageOrder) {
        self.offset += delta;
        self.clamp_pages(order, document_order);
    }

    pub fn clamp_pages(&mut self, order: &PageOrder, document_order: &PageOrder) {
        self.wheel = None;
        let layout = self.page_layout(order, document_order);
        self.offset = self
            .offset
            .clamp(0.0, (layout.height - self.pages_size.height).max(0.0));
    }

    pub fn visible_rows(&self, count: usize) -> Range<usize> {
        let first = ((self.offset / OUTLINE_ROW) as usize).saturating_sub(OVERSCAN);
        let last = first + (self.height / OUTLINE_ROW).ceil() as usize + 2 * OVERSCAN;

        first.min(count)..last.min(count)
    }

    pub fn visible_page_slots(
        &self,
        order: &PageOrder,
        document_order: &PageOrder,
    ) -> Range<usize> {
        let layout = self.page_layout(order, document_order);
        let first = (layout.slot_at(self.offset) as usize).saturating_sub(OVERSCAN);
        let last = (layout.slot_at(self.offset + self.pages_size.height) as usize + OVERSCAN + 2)
            .min(layout.tops.len());

        first.min(layout.tops.len())..last
    }
}

mod pages;

pub fn view(app: &App, width: f32) -> Element<'_, AppMessage> {
    let palette = app.palette;
    let lang = app.language;
    let state = &app.sidebar;

    let body: Element<'_, AppMessage> = match (app.tab.viewer.document(), state.tab) {
        (None, _) => empty(palette, lang.pick("尚未打开文档", "No document open")),
        (Some(_), Tab::Outline) if app.tab.outline().is_empty() => empty(
            palette,
            lang.pick("此文档没有书签", "No bookmarks in this document"),
        ),
        (Some(_), Tab::Outline) => {
            let active = state.active_row();

            list(state, palette, state.rows.len(), |row| {
                let index = state.rows[row];
                outline_row(
                    state,
                    palette,
                    app.tab.outline(),
                    index,
                    active == Some(index),
                    app.tab.bookmarks.renaming.as_ref(),
                    app.bookmarks_editable(),
                )
            })
        }
        (Some(_), Tab::Pages) => pages::pages_view(app, width),
    };

    let group_width = (width - 24.0).clamp(1.0, TAB_GROUP_WIDTH);
    let tab_width = (group_width - TAB_INSET * 2.0) / 2.0;
    let tab_height = TAB_GROUP_HEIGHT - TAB_INSET * 2.0;
    let tab = |tab: Tab, label: &'static str| -> Element<'_, AppMessage> {
        let active = state.tab == tab;
        let color = if active {
            palette.on_accent
        } else {
            palette.muted
        };

        let content = container(text(label).size(theme::TEXT_CHROME).color(color))
            .width(Fill)
            .height(Fill)
            .align_x(Center)
            .align_y(Center);
        if tab == Tab::Outline {
            mouse_area(container(content).width(tab_width).height(tab_height))
                .on_press(AppMessage::Sidebar(Message::ShowTab(tab)))
                .on_double_click(AppMessage::Sidebar(Message::ToggleAllOutline))
                .interaction(mouse::Interaction::Pointer)
                .into()
        } else {
            let btn = button(content)
                .padding(0)
                .width(tab_width)
                .height(tab_height)
                .on_press(AppMessage::Sidebar(Message::ShowTab(tab)))
                .style(move |_, status| {
                    let mut style = theme::ghost_button(palette, status, false);
                    if active {
                        style.background = None;
                    }
                    style.border = border::rounded(palette.radii().tab);
                    style
                });
            crate::ui::tactile::press_bounce(btn)
        }
    };

    let active_tab = Some(match state.tab {
        Tab::Pages => 0,
        Tab::Outline => 1,
    });
    let tabs = container(crate::ui::tactile::sliding_segment(
        active_tab,
        crate::ui::tactile::PillStyle {
            track_background: Some(palette.raised.into()),
            track_border: border::rounded(palette.radii().tab_group),
            pill_background: palette.accent.into(),
            pill_border: border::rounded(palette.radii().tab),
            pill_shadow: iced::Shadow::default(),
            padding: Padding::from(TAB_INSET),
            spacing: 0.0,
        },
        vec![
            tab(Tab::Pages, lang.pick("页面", "Pages")),
            tab(Tab::Outline, lang.pick("书签", "Bookmarks")),
        ],
    ))
    .width(group_width)
    .height(TAB_GROUP_HEIGHT);

    let footer = footer_bar(app);

    if palette.chrome == theme::ChromeStyle::MacOs {
        let header = container(tabs)
            .width(Fill)
            .height(header_height(palette.chrome))
            .padding(Padding {
                top: theme::MAC_CHROME_HEIGHT + 6.0,
                right: 12.0,
                bottom: 8.0,
                left: 12.0,
            })
            .align_x(Center);
        let clipped_body = container(body).width(Fill).height(Fill).clip(true);
        return crate::ui::surface::glass(
            crate::ui::surface::SurfaceKind::MacOsSidebar,
            palette,
            column![header, clipped_body, footer],
        )
        .width(width)
        .height(Fill)
        .into();
    }

    let header = container(tabs)
        .width(Fill)
        .height(header_height(palette.chrome))
        .padding(Padding {
            top: 14.0,
            right: 12.0,
            bottom: 0.0,
            left: 12.0,
        })
        .align_x(Center);

    let clipped_body = container(body).width(Fill).height(Fill).clip(true);

    crate::ui::surface::glass(
        crate::ui::surface::SurfaceKind::Panel,
        palette,
        column![header, clipped_body, footer],
    )
    .width(width)
    .height(Fill)
    .into()
}

fn footer_bar(app: &App) -> Element<'_, AppMessage> {
    let palette = app.palette;
    let lang = app.language;
    let doc = app.tab.viewer.document();
    let editable = doc.is_some() && app.tab.opening.is_none() && !app.document_busy();
    let outline = app.sidebar.tab == Tab::Outline;
    let editable = if outline {
        app.bookmarks_editable()
    } else {
        editable
    };
    let can_delete = editable
        && if outline {
            app.tab.bookmarks.selected.is_some()
        } else {
            app.can_delete()
        };

    let footer_icon_button = |icon: Icon,
                              size: f32,
                              tip: &'static str,
                              msg: Option<AppMessage>|
     -> Element<'_, AppMessage> {
        let color = if msg.is_some() {
            palette.muted
        } else {
            palette.faint
        };
        let btn = crate::ui::tactile::press_bounce(
            button(container(icon.view(size, color)).center(28.0))
                .width(28.0)
                .height(28.0)
                .padding(0)
                .on_press_maybe(msg)
                .style(move |_, status| theme::ghost_button(palette, status, false)),
        );
        crate::ui::tip(palette, btn, tip, tooltip::Position::Top)
    };

    let insert_btn = footer_icon_button(
        Icon::CirclePlus,
        16.0,
        if outline {
            lang.pick("添加书签", "Add bookmark")
        } else {
            lang.pick("在当前页后插入空白页", "Insert blank page after current")
        },
        editable.then_some(if outline {
            AppMessage::Sidebar(Message::AddBookmark)
        } else {
            AppMessage::InsertBlankPage
        }),
    );

    let delete_btn = footer_icon_button(
        Icon::Delete,
        15.0,
        if outline {
            lang.pick("删除书签", "Delete bookmark")
        } else {
            lang.pick("删除当前页", "Delete current page")
        },
        can_delete.then_some(if outline {
            AppMessage::Sidebar(Message::DeleteBookmark)
        } else {
            AppMessage::DeletePages
        }),
    );

    let total_label = if doc.is_some() {
        format!("/ {}", app.tab.viewer.page_count().max(1))
    } else {
        "/ —".to_string()
    };

    let page_jump = row![
        text_input("", &app.tab.page_input)
            .on_input_maybe(doc.is_some().then_some(AppMessage::PageInput))
            .on_submit(AppMessage::PageSubmit)
            .size(theme::TEXT_CHROME)
            .padding([3, 4])
            .width(36)
            .align_x(Center)
            .style(move |_, status| theme::input(palette, status)),
        text(total_label)
            .size(theme::TEXT_CAPTION)
            .color(palette.muted),
    ]
    .spacing(5)
    .align_y(Center);

    let controls = row![insert_btn, page_jump, delete_btn]
        .spacing(8)
        .align_y(Center);

    let pill = container(controls)
        .height(36.0)
        .padding(Padding {
            top: 0.0,
            right: 8.0,
            bottom: 0.0,
            left: 8.0,
        })
        .align_x(Center)
        .align_y(Center)
        .style(move |_| container::Style {
            background: Some(palette.raised.into()),
            border: border::rounded(palette.radii().tab_group),
            ..container::Style::default()
        });

    container(pill)
        .width(Fill)
        .height(FOOTER)
        .padding(Padding {
            top: 6.0,
            right: 12.0,
            bottom: 12.0,
            left: 12.0,
        })
        .align_x(Center)
        .align_y(Center)
        .into()
}

pub fn resize_handle(palette: Palette, width: f32, resizing: bool) -> Element<'static, AppMessage> {
    Element::new(ResizeHandle {
        palette,
        width,
        resizing,
    })
}

struct ResizeHandle {
    palette: Palette,
    width: f32,
    resizing: bool,
}

struct ResizeDrag {
    start_x: f32,
    start_width: f32,
    last_width: f32,
    moved: bool,
}

impl ResizeDrag {
    fn width_at(&self, x: f32) -> f32 {
        self.start_width + (x - self.start_x)
    }
}

#[derive(Default)]
struct ResizeHandleState {
    drag: Option<ResizeDrag>,
    previous_click: Option<iced::advanced::mouse::click::Click>,
    last_cursor: Option<Point>,
    hovered: bool,
    was_resizing: bool,
}

impl Widget<AppMessage, iced::Theme, iced::Renderer> for ResizeHandle {
    fn tag(&self) -> widget::tree::Tag {
        widget::tree::Tag::of::<ResizeHandleState>()
    }

    fn state(&self) -> widget::tree::State {
        widget::tree::State::new(ResizeHandleState::default())
    }

    fn size(&self) -> Size<Length> {
        Size::new(Length::Fixed(RESIZE_HANDLE_WIDTH), Fill)
    }

    fn layout(
        &mut self,
        _tree: &mut Tree,
        _renderer: &iced::Renderer,
        limits: &layout::Limits,
    ) -> layout::Node {
        layout::atomic(limits, Length::Fixed(RESIZE_HANDLE_WIDTH), Fill)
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
        let state = tree.state.downcast_mut::<ResizeHandleState>();
        let bounds = layout.bounds();

        if state.was_resizing && !self.resizing && state.drag.take().is_some() {
            state.previous_click = None;
            shell.request_redraw();
        }
        state.was_resizing = self.resizing;

        match event {
            Event::Mouse(mouse::Event::CursorMoved { position }) => {
                state.last_cursor = Some(*position);
                if let Some(drag) = state.drag.as_mut() {
                    let target = drag.width_at(position.x);
                    if (position.x - drag.start_x).abs() >= 1.0 {
                        drag.moved = true;
                        state.previous_click = None;
                    }
                    if (target - drag.last_width).abs() >= 0.5 {
                        drag.last_width = target;
                        shell.publish(AppMessage::Sidebar(Message::Resize(Resize::Preview(
                            target,
                        ))));
                    }
                    shell.capture_event();
                }
            }
            Event::Mouse(mouse::Event::CursorLeft) => {
                state.last_cursor = None;
            }
            Event::Mouse(mouse::Event::ButtonPressed(mouse::Button::Left)) => {
                if shell.is_event_captured() || cursor == mouse::Cursor::Unavailable {
                    return;
                }
                let Some(position) = state.last_cursor.or_else(|| cursor.position()) else {
                    return;
                };
                if !bounds.contains(position) {
                    return;
                }

                let click = iced::advanced::mouse::click::Click::new(
                    position,
                    mouse::Button::Left,
                    state.previous_click,
                );
                state.previous_click = Some(click);
                if click.kind() == iced::advanced::mouse::click::Kind::Double {
                    state.drag = None;
                    state.previous_click = None;
                    shell.publish(AppMessage::Sidebar(Message::Resize(Resize::Reset)));
                } else {
                    state.drag = Some(ResizeDrag {
                        start_x: position.x,
                        start_width: self.width,
                        last_width: self.width,
                        moved: false,
                    });
                    shell.publish(AppMessage::Sidebar(Message::Resize(Resize::Begin)));
                }
                shell.capture_event();
                shell.request_redraw();
            }
            Event::Mouse(mouse::Event::ButtonPressed(_)) => {
                if state.drag.take().is_some() {
                    state.previous_click = None;
                    shell.publish(AppMessage::Sidebar(Message::Resize(Resize::Cancel)));
                    shell.capture_event();
                    shell.request_redraw();
                }
            }
            Event::Mouse(mouse::Event::ButtonReleased(mouse::Button::Left)) => {
                if let Some(drag) = state.drag.take() {
                    if drag.moved {
                        let target = state
                            .last_cursor
                            .or_else(|| cursor.position())
                            .map_or(drag.last_width, |position| drag.width_at(position.x));
                        shell.publish(AppMessage::Sidebar(Message::Resize(Resize::Commit(target))));
                    } else {
                        shell.publish(AppMessage::Sidebar(Message::Resize(Resize::Cancel)));
                    }
                    shell.capture_event();
                    shell.request_redraw();
                }
            }
            Event::Mouse(mouse::Event::WheelScrolled { .. }) => {
                if state.drag.is_some() {
                    shell.capture_event();
                }
            }
            Event::Keyboard(keyboard::Event::KeyPressed {
                key: keyboard::Key::Named(keyboard::key::Named::Escape),
                ..
            }) => {
                if state.drag.take().is_some() {
                    state.previous_click = None;
                    shell.capture_event();
                    shell.request_redraw();
                }
            }
            Event::Window(window::Event::Unfocused) => {
                if let Some(drag) = state.drag.take() {
                    state.previous_click = None;
                    if drag.moved {
                        shell.publish(AppMessage::Sidebar(Message::Resize(Resize::Commit(
                            drag.last_width,
                        ))));
                    } else {
                        shell.publish(AppMessage::Sidebar(Message::Resize(Resize::Cancel)));
                    }
                    shell.request_redraw();
                }
            }
            _ => {}
        }

        let hovered =
            state.drag.is_some() || (!shell.is_event_captured() && cursor.is_over(bounds));
        if hovered != state.hovered {
            state.hovered = hovered;
            shell.request_redraw();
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
        let state = tree.state.downcast_ref::<ResizeHandleState>();
        let bounds = layout.bounds();
        let active = state.drag.is_some() || self.resizing;
        let hovered = active || cursor.is_over(bounds);
        if !hovered {
            return;
        }

        let max_height = (bounds.height - 32.0).max(0.0);
        if max_height <= 0.0 {
            return;
        }
        let (pill_width, pill_height, color) = if active {
            (
                3.5,
                60.0_f32.min(max_height),
                Color {
                    a: 0.85,
                    ..self.palette.accent
                },
            )
        } else {
            (
                3.0,
                44.0_f32.min(max_height),
                Color {
                    a: 0.45,
                    ..self.palette.muted
                },
            )
        };
        let x = bounds.x + RESIZE_INSET + 2.0;
        let y = bounds.y + (bounds.height - pill_height) / 2.0;

        renderer.fill_quad(
            renderer::Quad {
                bounds: Rectangle::new(Point::new(x, y), Size::new(pill_width, pill_height)),
                border: border::rounded(pill_width / 2.0),
                ..renderer::Quad::default()
            },
            color,
        );
    }

    fn mouse_interaction(
        &self,
        tree: &Tree,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        _viewport: &Rectangle,
        _renderer: &iced::Renderer,
    ) -> mouse::Interaction {
        let state = tree.state.downcast_ref::<ResizeHandleState>();
        if state.drag.is_some() || self.resizing || cursor.is_over(layout.bounds()) {
            mouse::Interaction::ResizingHorizontally
        } else {
            mouse::Interaction::None
        }
    }
}

fn empty<'a>(palette: Palette, message: &'a str) -> Element<'a, AppMessage> {
    container(text(message).size(theme::TEXT_CHROME).color(palette.faint))
        .width(Fill)
        .height(Fill)
        .align_x(Center)
        .padding(24)
        .into()
}

fn list<'a>(
    state: &State,
    palette: Palette,
    count: usize,
    build: impl Fn(usize) -> Element<'a, AppMessage>,
) -> Element<'a, AppMessage> {
    let visible = state.visible_rows(count);
    let mut rows = column![space().height(visible.start as f32 * OUTLINE_ROW)];

    for row in visible.clone() {
        rows = rows.push(build(row));
    }

    rows = rows.push(space().height((count - visible.end) as f32 * OUTLINE_ROW));

    let is_macos = palette.chrome == theme::ChromeStyle::MacOs;
    let scrollbar = if is_macos {
        scrollable::Scrollbar::new()
            .width(4)
            .scroller_width(4)
            .margin(3)
    } else {
        scrollable::Scrollbar::new()
            .width(8)
            .scroller_width(8)
            .margin(2)
    };
    let content = scrollable(container(rows).padding(iced::Padding {
        top: if is_macos { 4.0 } else { 0.0 },
        right: if is_macos { 10.0 } else { 12.0 },
        bottom: if is_macos { 14.0 } else { 8.0 },
        left: if is_macos { 10.0 } else { 8.0 },
    }))
    .id(Tab::Outline.scroll_id())
    .direction(scrollable::Direction::Vertical(scrollbar))
    .on_scroll(|viewport| AppMessage::Sidebar(Message::Scrolled(viewport)))
    .width(Fill)
    .height(Fill)
    .style(move |_, status| theme::scroller(palette, status))
    .into();
    let maximum = (count as f32 * OUTLINE_ROW + 8.0 - state.height).max(0.0);
    super::wheel_gate::wrap(content, state.offset.clamp(0.0, maximum) - state.offset)
}

fn outline_row<'a>(
    state: &State,
    palette: Palette,
    items: &'a [OutlineItem],
    index: usize,
    active: bool,
    rename: Option<&'a crate::app::bookmarks::Rename>,
    editable: bool,
) -> Element<'a, AppMessage> {
    let item = &items[index];

    let disclosure: Element<'a, AppMessage> = if has_children(items, index) {
        let icon = if state.expanded.contains(&item.id) {
            Icon::ChevronDown
        } else {
            Icon::ChevronRight
        };

        button(container(icon.view(13.0, palette.faint)).center(18))
            .padding(0)
            .on_press(AppMessage::Sidebar(Message::ToggleOutline(index)))
            .style(move |_, status| theme::ghost_button(palette, status, false))
            .into()
    } else {
        space().width(18).into()
    };

    let label: Element<'a, AppMessage> = if let Some(rename) =
        rename.filter(|rename| rename.id == item.id)
    {
        text_input("", &rename.value)
            .id(crate::app::bookmarks::BookmarkSession::FIELD)
            .on_input(|value| AppMessage::Sidebar(Message::RenameInput(value)))
            .on_submit(AppMessage::Sidebar(Message::RenameSubmit))
            .padding([1, 2])
            .size(theme::TEXT_UI)
            .width(Fill)
            .style(move |_, status| theme::input(palette, status))
            .into()
    } else {
        let label = container(
            text(item.title.as_str())
                .size(theme::TEXT_UI)
                .shaping(text::Shaping::Advanced)
                .wrapping(text::Wrapping::None),
        )
        .width(Fill)
        .height(Fill)
        .align_y(Center)
        .clip(true);
        let label = mouse_area(label).on_press(AppMessage::Sidebar(Message::OpenOutline(index)));
        if editable {
            label
                .on_double_click(AppMessage::Sidebar(Message::RenameBookmark(item.id)))
                .into()
        } else {
            label.into()
        }
    };

    let number = item.page.map(|page| {
        container(
            text(page + 1)
                .size(theme::TEXT_CAPTION)
                .color(palette.faint),
        )
        .height(Fill)
        .align_y(Center)
    });

    button(
        row![
            space().width(item.depth.min(8) as f32 * 12.0),
            disclosure,
            label,
        ]
        .push(number)
        .spacing(6)
        .align_y(Center),
    )
    .padding([0, 6])
    .width(Fill)
    .height(OUTLINE_ROW)
    .on_press_maybe(
        (!rename.is_some_and(|r| r.id == item.id))
            .then_some(AppMessage::Sidebar(Message::OpenOutline(index))),
    )
    .style(move |_, status| theme::row_button(palette, status, active))
    .into()
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use iced::widget::canvas::Program;

    use super::pages::{Canvas, CanvasState, hit_slot, wheel_scroll};
    use super::*;

    fn outline_doc(pages: &[Option<u32>]) -> DocInfo {
        DocInfo {
            id: 1,
            path: std::path::PathBuf::new(),
            title: String::new(),
            pages: vec![
                PageSize {
                    width: 612.0,
                    height: 792.0,
                };
                4
            ],
            outline: pages
                .iter()
                .enumerate()
                .map(|(id, page)| crate::engine::OutlineItem {
                    id: id as u64,
                    title: String::new(),
                    depth: 0,
                    page: *page,
                })
                .collect(),
        }
    }

    #[test]
    fn bookmark_tab_toggle_all_expands_then_collapses_nested_items() {
        let items = vec![
            OutlineItem {
                id: 10,
                title: "Root".into(),
                depth: 0,
                page: Some(0),
            },
            OutlineItem {
                id: 11,
                title: "Child".into(),
                depth: 1,
                page: Some(1),
            },
            OutlineItem {
                id: 12,
                title: "Grandchild".into(),
                depth: 2,
                page: Some(2),
            },
            OutlineItem {
                id: 20,
                title: "Second".into(),
                depth: 0,
                page: Some(3),
            },
        ];
        let mut state = State::default();
        state.rebuild(&items);
        assert_eq!(state.rows, vec![0, 3]);
        let _ = state.toggle_all_outline(&items);
        assert_eq!(state.rows, vec![0, 1, 2, 3]);
        state.select_outline(2);
        let _ = state.toggle_all_outline(&items);
        assert_eq!(state.rows, vec![0, 3]);
        assert_eq!(state.clicked_outline(), Some(2));
        assert_eq!(state.active_row(), Some(0));
        let _ = state.toggle_all_outline(&items);
        assert_eq!(state.active_row(), Some(2));
    }

    #[test]
    fn clicked_bookmark_stays_highlighted_when_siblings_share_its_page() {
        let doc = outline_doc(&[Some(2), Some(2), Some(2)]);
        let mut state = State::default();
        state.update_document(&doc);

        state.follow(Some(&doc), 0, None);
        state.select_outline(0);
        state.follow(Some(&doc), 1, Some(2));
        assert_eq!(state.active, Some(0));

        state.follow(Some(&doc), 2, None);
        assert_eq!(state.active, Some(0));
        state.follow(Some(&doc), 2, None);
        assert_eq!(state.active, Some(0));

        state.select_outline(1);
        state.follow(Some(&doc), 2, None);
        assert_eq!(state.active, Some(1));

        state.follow(Some(&doc), 3, None);
        assert_eq!(state.active, Some(2));
    }

    #[test]
    fn sidebar_wheel_animates_and_direct_scroll_cancels_it() {
        let mut order = PageOrder::default();
        order.reset(20);
        let mut state = State {
            pages_size: Size::new(220.0, 400.0),
            page_sizes: vec![
                PageSize {
                    width: 612.0,
                    height: 792.0
                };
                20
            ],
            ..State::default()
        };
        state.wheel_by(120.0, &order, &order);
        assert_eq!(state.offset, 0.0);
        state.advance_scroll(Instant::now() + Duration::from_millis(64));
        assert!(state.offset > 0.0 && state.offset < 120.0);
        state.scroll_by(40.0, &order, &order);
        assert!(!state.scrolling());
    }

    #[test]
    fn page_rows_follow_each_page_aspect_ratio() {
        let pages = [
            PageSize {
                width: 612.0,
                height: 792.0,
            },
            PageSize {
                width: 792.0,
                height: 612.0,
            },
        ];
        let mut order = PageOrder::default();
        order.reset(2);
        let layout = PageLayout::new(&pages, 280.0, &order, &order);

        assert_eq!(layout.row_height(0), 191.0);
        assert_eq!(layout.row_height(1), 163.0);
        assert_eq!(layout.slot_top(0), LIST_TOP_PAD);
        assert_eq!(layout.slot_top(1), LIST_TOP_PAD + 191.0);
        assert_eq!(layout.slot_at(LIST_TOP_PAD + 190.0), 0);
        assert_eq!(layout.slot_at(LIST_TOP_PAD + 191.0), 1);
    }

    #[test]
    fn preview_rows_keep_each_sources_document_geometry() {
        let portrait = PageSize {
            width: 612.0,
            height: 792.0,
        };
        let landscape = PageSize {
            width: 792.0,
            height: 612.0,
        };
        let pages = [portrait, landscape, portrait];
        let mut document_order = PageOrder::default();
        document_order.reset(3);
        document_order.move_source(0, 1);
        let mut preview = document_order.clone();
        preview.move_source(0, 0);

        let layout = PageLayout::new(&pages, 280.0, &preview, &document_order);

        assert_eq!(layout.row_height(0), 163.0);
        assert_eq!(layout.row_height(1), 191.0);
    }

    #[test]
    fn page_rows_slide_when_rotation_changes_their_offsets() {
        let portrait = PageSize {
            width: 612.0,
            height: 792.0,
        };
        let landscape = PageSize {
            width: 792.0,
            height: 612.0,
        };
        let mut order = PageOrder::default();
        order.reset(2);
        let old_layout = PageLayout::new(&[portrait, portrait], 280.0, &order, &order);
        let new_layout = PageLayout::new(&[landscape, portrait], 280.0, &order, &order);
        let mut state = CanvasState::default();
        let now = Instant::now();

        state.advance_slides(now, &old_layout, &order, None);
        state.advance_slides(now + Duration::from_millis(16), &new_layout, &order, None);

        assert_eq!(
            state.slides.get(&0).map_or(0.0, |slide| slide.offset().1),
            0.0
        );
        assert!(state.slides[&1].offset().1 > 0.0);
    }

    #[test]
    fn canvas_reports_motion_without_scheduling_its_own_frames() {
        let doc = std::sync::Arc::new(DocInfo {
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
        let sidebar = State::default();
        let mut order = PageOrder::default();
        order.reset(3);
        let bounds = Rectangle::new(Point::ORIGIN, Size::new(280.0, 600.0));
        let mut state = CanvasState::default();
        let now = Instant::now();
        let redraw = |state: &mut CanvasState, order: &PageOrder, now: Instant| {
            let layout = PageLayout::new(
                &viewer.document().expect("document").pages,
                bounds.width,
                order,
                order,
            );
            let canvas = Canvas {
                viewer: &viewer,
                state: &sidebar,
                order,
                document_order: order,
                layout,
                view_mode: ViewMode::Reader,
                current: 0,
                selected: None,
                palette: Palette::DARK,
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
            Some(AppMessage::Sidebar(Message::PagesFrame {
                animating: true,
                ..
            }))
        ));
        state.slides.clear();
        assert!(matches!(
            redraw(&mut state, &order, now + Duration::from_millis(32)),
            Some(AppMessage::Sidebar(Message::PagesFrame {
                animating: false,
                ..
            }))
        ));
    }

    #[test]
    fn document_replacement_discards_finished_reorder_slides() {
        let pages = vec![
            PageSize {
                width: 612.0,
                height: 792.0,
            };
            3
        ];
        let mut order = PageOrder::default();
        order.reset(3);
        let old_layout = PageLayout::new(&pages, 280.0, &order, &order);
        let mut state = CanvasState::default();
        let now = Instant::now();
        state.advance_slides(now, &old_layout, &order, None);

        order.move_slot(0, 2);
        let preview_layout = PageLayout::new(&pages, 280.0, &order, &order);
        state.advance_slides(
            now + Duration::from_millis(16),
            &preview_layout,
            &order,
            None,
        );
        assert!(!state.slides.is_empty());

        let doc = std::sync::Arc::new(DocInfo {
            id: 2,
            path: std::path::PathBuf::new(),
            title: String::new(),
            pages,
            outline: Vec::new(),
        });
        let mut viewer = Viewer::default();
        viewer.set_document(doc);
        let sidebar = State::default();
        let canvas = Canvas {
            viewer: &viewer,
            state: &sidebar,
            order: &order,
            document_order: &order,
            layout: preview_layout,
            view_mode: ViewMode::Reader,
            current: 0,
            selected: None,
            palette: Palette::DARK,
            animation: None,
            external_slot: None,
            external_label: "",
            clone_dragging: false,
            preserve_reorder: false,
            annotations: None,
            edits: None,
        };
        state.previous_doc = Some(1);

        let _ = canvas.update(
            &mut state,
            &iced::Event::Window(iced::window::Event::RedrawRequested(
                now + Duration::from_millis(32),
            )),
            Rectangle::new(Point::ORIGIN, Size::new(280.0, 600.0)),
            mouse::Cursor::Unavailable,
        );

        assert!(state.slides.is_empty());
    }

    #[test]
    fn visible_page_slots_use_variable_row_offsets() {
        let mut pages = vec![
            PageSize {
                width: 612.0,
                height: 792.0,
            };
            10
        ];
        pages[1] = PageSize {
            width: 792.0,
            height: 612.0,
        };
        let mut order = PageOrder::default();
        order.reset(10);
        let state = State {
            pages_size: Size::new(280.0, 200.0),
            page_sizes: pages,
            offset: 400.0,
            ..State::default()
        };

        let visible = state.visible_page_slots(&order, &order);

        assert!(visible.start <= 2);
        assert!(visible.contains(&2));
        assert!(visible.end > 2);
    }

    #[test]
    fn pages_wheel_uses_the_natural_scroll_direction() {
        assert_eq!(
            wheel_scroll(&mouse::ScrollDelta::Lines { x: 0.0, y: 1.0 }),
            -56.0
        );
        assert_eq!(
            wheel_scroll(&mouse::ScrollDelta::Lines { x: 0.0, y: -3.0 }),
            168.0
        );
        assert_eq!(
            wheel_scroll(&mouse::ScrollDelta::Pixels { x: 0.0, y: 112.0 }),
            -112.0
        );
        assert_eq!(
            wheel_scroll(&mouse::ScrollDelta::Lines { x: 0.0, y: -0.25 }),
            14.0
        );
    }

    #[test]
    fn pages_wheel_only_captures_events_inside_its_bounds() {
        let viewer = Viewer::default();
        let state = State::default();
        let order = PageOrder::default();
        let canvas = Canvas {
            viewer: &viewer,
            state: &state,
            order: &order,
            document_order: &order,
            layout: PageLayout::default(),
            view_mode: ViewMode::Reader,
            current: 0,
            selected: None,
            palette: Palette::DARK,
            animation: None,
            external_slot: None,
            external_label: "",
            clone_dragging: false,
            preserve_reorder: false,
            annotations: None,
            edits: None,
        };
        let event = iced::Event::Mouse(mouse::Event::WheelScrolled {
            delta: mouse::ScrollDelta::Lines { x: 0.0, y: 1.0 },
        });
        let bounds = Rectangle::new(Point::new(20.0, 20.0), Size::new(280.0, 600.0));
        let mut canvas_state = CanvasState::default();

        for cursor in [
            mouse::Cursor::Unavailable,
            mouse::Cursor::Available(Point::new(400.0, 300.0)),
        ] {
            assert!(
                canvas
                    .update(&mut canvas_state, &event, bounds, cursor)
                    .is_none()
            );
        }

        let action = canvas
            .update(
                &mut canvas_state,
                &event,
                bounds,
                mouse::Cursor::Available(Point::new(100.0, 100.0)),
            )
            .expect("wheel inside the page list is handled");
        let (message, _, _) = action.into_inner();

        assert!(matches!(
            message,
            Some(AppMessage::Sidebar(Message::Wheel(-56.0)))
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
        let sidebar = State::default();
        let bounds = Rectangle::new(Point::ORIGIN, Size::new(280.0, 600.0));
        let pages = viewer.document().expect("document").pages.clone();
        let layout = PageLayout::new(&pages, bounds.width, &order, &order);
        let mut state = CanvasState::default();
        let update = |state: &mut CanvasState, event: iced::Event, cursor: mouse::Cursor| {
            Canvas {
                viewer: &viewer,
                state: &sidebar,
                order: &order,
                document_order: &order,
                layout: PageLayout::new(&pages, bounds.width, &order, &order),
                view_mode: ViewMode::Reader,
                current: 0,
                selected: None,
                palette: Palette::DARK,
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
        let pressed = Point::new(bounds.width / 2.0, layout.slot_top(0) + 20.0);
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
            Some(AppMessage::Sidebar(Message::PageDrag {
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
            Some(AppMessage::Sidebar(Message::PageDrag{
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
    fn scrolling_maps_screen_rows_to_display_slots() {
        let pages = vec![
            PageSize {
                width: 612.0,
                height: 792.0,
            };
            10
        ];
        let mut order = PageOrder::default();
        order.reset(10);
        let layout = PageLayout::new(&pages, 280.0, &order, &order);

        assert_eq!(
            hit_slot(
                Point::new(140.0, 20.0),
                Size::new(280.0, 600.0),
                layout.row_height(0),
                &layout,
            ),
            Some(1)
        );
    }

    #[test]
    fn reveal_centers_a_reordered_source() {
        let mut order = PageOrder::default();
        order.reset(20);
        order.move_source(10, 2);
        let mut state = State {
            open: true,
            tab: Tab::Pages,
            pages_size: Size::new(166.0, 300.0),
            page_sizes: vec![
                PageSize {
                    width: 612.0,
                    height: 792.0,
                };
                20
            ],
            page_count: 20,
            ..State::default()
        };
        state.reveal_source(10, &order, &order);
        assert!(state.scrolling());
        let start = Instant::now();
        for step in 1..=40 {
            state.advance_scroll(start + Duration::from_millis(step * 16));
        }
        let layout = PageLayout::new(&state.page_sizes, state.pages_size.width, &order, &order);

        assert!(state.offset > 0.0);
        assert!(state.offset < layout.slot_top(2) + 100.0);
    }
}
