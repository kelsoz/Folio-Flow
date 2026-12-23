//! Floating canvas-width document tab bar.
//!
//! Hidden when zero or one document is open. When multiple documents are open,
//! renders a translucent bar directly beneath the top toolbar, aligned to the
//! canvas width (beside the full-height sidebar on macOS; across the content
//! span on Windows), with equal-width tabs, end-ellipsis truncation, full
//! filename tooltips via [`crate::ui::hint`], left-side hover close buttons,
//! and theme-tokenized active/hover highlights.

use std::time::Duration;

use iced::widget::{
    Column, Row, Stack, button, container, mouse_area, space, stack, text, tooltip,
};
use iced::{
    Border, Center, Color, Element, Fill, Length, Padding, Rectangle, Shadow, Vector, border,
};

#[derive(Debug, Clone)]
pub enum Message {
    /// Immediate switch. The bar sends [`Message::Press`] so a click can become a drag.
    #[cfg_attr(not(test), allow(dead_code))]
    Select(crate::app::tabs::TabId),
    New,
    /// Keyboard or menu close also closes the window on its last tab.
    CloseActive,
    Close(crate::app::tabs::TabId),
    Step(i8),
    Scroll(f32),
    SelectNumbered(u8),
    Hover {
        id: crate::app::tabs::TabId,
        hovered: bool,
    },
    Press(crate::app::tabs::TabId),
    DragMove(iced::Point),
    DragRelease,
}

use crate::app::{App, Message as AppMessage};
use crate::ui::icon::Icon;
use crate::ui::theme::{self, ChromeStyle, Palette};

const TAB_FONT_SIZE: f32 = theme::TEXT_CHROME;
const TAB_HORIZONTAL_PAD: f32 = 24.0;
const CLOSE_BUTTON_SIZE: f32 = 18.0;
const CLOSE_BUTTON_INSET_LEFT: f32 = 5.0;
const DIVIDER_WIDTH: f32 = 1.0;
const DIVIDER_HEIGHT: f32 = 12.0;
const WIN_SIDEBAR_GAP: f32 = 14.0;
pub(crate) const WIN_TAB_MIN_WIDTH: f32 = 88.0;

/// View-model entry for a single open document tab.
#[derive(Debug, Clone, PartialEq)]
pub struct TabEntry {
    pub title: String,
    pub dirty: bool,
    pub width_weight: f32,
    pub closing: bool,
    pub slide_x: f32,
}

impl TabEntry {
    pub fn new(title: impl Into<String>, dirty: bool) -> Self {
        Self {
            title: title.into(),
            dirty,
            width_weight: 1.0,
            closing: false,
            slide_x: 0.0,
        }
    }

    pub fn with_motion(mut self, width_weight: f32, closing: bool, slide_x: f32) -> Self {
        self.width_weight = width_weight.clamp(0.0, 1.0);
        self.closing = closing;
        self.slide_x = slide_x;
        self
    }

    /// Full display label including the unsaved dot prefix when dirty.
    pub fn full_label(&self) -> String {
        if self.dirty {
            format!("● {}", self.title)
        } else {
            self.title.clone()
        }
    }
}

/// Computes `(left, right)` horizontal insets so the tab bar spans the canvas
/// width cleanly across both macOS and Windows chrome layouts (excluding the
/// open sidebar and expanding to full width when the sidebar collapses).
pub fn bar_insets(app: &App, window_width: f32) -> (f32, f32) {
    let sidebar_width = theme::effective_sidebar_width(window_width, app.sidebar.width);
    let sidebar_progress = app.motion.sidebar.value.clamp(0.0, 1.0);
    match app.chrome_style {
        ChromeStyle::MacOs => {
            let left =
                theme::MAC_EDGE + (sidebar_width + theme::MAC_SIDEBAR_GAP) * sidebar_progress;
            (left, theme::MAC_EDGE)
        }
        ChromeStyle::Windows => {
            let edge = theme::edge(window_width);
            let left = edge + (sidebar_width + WIN_SIDEBAR_GAP) * sidebar_progress;
            (left, edge)
        }
    }
}

/// Computes the vertical top offset (`y`) of the floating tab bar.
///
/// - macOS: sits directly beneath the primary toolbar (`secondary_top`), beside
///   the full-height inset sidebar.
/// - Windows: top-aligned with the left navigation sidebar (`sidebar_top`),
///   floating cleanly over the canvas like the annotation toolbar without
///   sticking to the top chrome capsules.
pub fn bar_top(app: &App, top_layout: theme::TopChromeLayout) -> f32 {
    match app.chrome_style {
        ChromeStyle::MacOs => top_layout.secondary_top,
        ChromeStyle::Windows => top_layout.sidebar_top,
    }
}

/// Returns the logical bounding rectangle of the document tab strip in window coordinates.
pub fn bar_rect(app: &App, window_width: f32) -> Rectangle {
    if app.chrome_style == ChromeStyle::Windows {
        return crate::ui::chrome::windows_tab_bar_rect(app, window_width);
    }
    let top_layout = app.top_chrome_layout_at(window_width);
    let (left, right) = bar_insets(app, window_width);
    Rectangle {
        x: left,
        y: bar_top(app, top_layout),
        width: (window_width - left - right).max(120.0),
        height: theme::TAB_BAR_HEIGHT,
    }
}

/// Geometry shared by painting, scrolling and pointer hit-testing. Slot widths
/// follow the same open/close weights in the row and in the drag animation.
pub(crate) struct WindowsTabTrack {
    pub origin: f32,
    pub viewport: f32,
    pub content: f32,
    pub offset: f32,
    arrow: f32,
    unit: f32,
}

impl WindowsTabTrack {
    pub fn for_window(app: &App) -> Self {
        Self::new(app, bar_rect(app, app.window_size.width))
    }

    fn new(app: &App, rect: Rectangle) -> Self {
        let overflow = app.tab_slots.len() as f32 * WIN_TAB_MIN_WIDTH > rect.width;
        let arrow = if overflow {
            22.0_f32.min(rect.width * 0.18)
        } else {
            0.0
        };
        let viewport = (rect.width - 2.0 * arrow).max(1.0);
        let weight = app
            .tab_slots
            .iter()
            .map(|s| tab_weight(s.width.value))
            .sum::<f32>()
            .max(0.001);
        let content = if overflow {
            (weight * WIN_TAB_MIN_WIDTH).max(viewport)
        } else {
            viewport
        };
        let offset = app.tab_scroll_x.clamp(0.0, content - viewport);
        Self {
            origin: rect.x + arrow - offset,
            viewport,
            content,
            offset,
            arrow,
            unit: content / weight,
        }
    }

    pub fn max_offset(&self) -> f32 {
        self.content - self.viewport
    }
}

fn tab_weight(weight: f32) -> f32 {
    if weight > 0.01 {
        weight.clamp(0.0, 1.0)
    } else {
        0.0
    }
}

/// Slot positions in window coordinates, including any viewport translation.
pub(crate) fn drag_slots(app: &App) -> Vec<(usize, f32, f32)> {
    let rect = bar_rect(app, app.window_size.width);
    if app.chrome_style == ChromeStyle::Windows {
        let track = WindowsTabTrack::new(app, rect);
        let mut x = track.origin;
        app.tab_slots
            .iter()
            .enumerate()
            .filter_map(|(i, slot)| {
                let width = tab_weight(slot.width.value) * track.unit;
                let left = x;
                x += width;
                (!slot.closing).then_some((i, left, width))
            })
            .collect()
    } else {
        let x = rect.x + theme::TAB_BAR_INSET + 1.0;
        let width = (rect.width - theme::TAB_BAR_INSET * 2.0 - 2.0).max(60.0)
            / app.tab_slots.iter().filter(|s| !s.closing).count().max(1) as f32;
        app.tab_slots
            .iter()
            .enumerate()
            .filter(|(_, s)| !s.closing)
            .enumerate()
            .map(|(pos, (i, _))| (i, x + pos as f32 * width, width))
            .collect()
    }
}

/// Returns whether a vertical `|` divider should be drawn between tab `index`
/// and tab `index + 1`.
///
/// - Two-tab bars never show a divider because the active tab already carries
///   its own pill background.
/// - Three-or-more-tab bars show a divider only between two adjacent inactive,
///   unhovered tabs.
pub fn show_divider(
    count: usize,
    index: usize,
    active_idx: usize,
    hovered_idx: Option<usize>,
) -> bool {
    if count <= 2 || index + 1 >= count {
        return false;
    }
    let next = index + 1;
    index != active_idx
        && next != active_idx
        && hovered_idx != Some(index)
        && hovered_idx != Some(next)
}

/// Renders the floating document tab bar when two or more tabs are present.
/// Returns `None` for single-document (or empty / immersive / presenting) views,
/// and stays hidden on Windows unless `--demo-tabs` preview is explicitly enabled
/// while Windows tab bar placement is finalized.
pub fn view<'a>(
    app: &'a App,
    window_width: f32,
    top_layout: theme::TopChromeLayout,
) -> Option<Element<'a, AppMessage>> {
    if app.tab_drag.is_some_and(|drag| drag.merge_only) {
        // A single document has no floating tab bar, but its drag card
        // should still morph smoothly before crossing the window edge.
        return detach_ghost_layer(app, &app.tab_entries(), window_width);
    }
    if !app.should_show_tab_bar() {
        return None;
    }
    let entries = app.tab_entries();
    if entries.len() <= 1 {
        return None;
    }
    // Windows renders its tabs inline inside the top-left floating capsule;
    // only the detached tear-off mini-window ghost floats over the canvas.
    if app.chrome_style == ChromeStyle::Windows {
        return detach_ghost_layer(app, &entries, window_width);
    }

    let palette = app.palette;
    let count = entries.len();
    let active_idx = app.active_tab_index().min(count.saturating_sub(1));
    let hovered_idx = app.hovered_tab.and_then(|id| app.live_tab_index(id));
    let dragging_moved = app.tab_drag.as_ref().is_some_and(|drag| drag.moved);
    let dragged_index = app
        .tab_drag
        .as_ref()
        .and_then(|drag| app.live_tab_index(drag.id));

    let visible: Vec<(usize, &TabEntry)> = entries
        .iter()
        .enumerate()
        .filter(|(_, entry)| entry.width_weight > 0.01)
        .collect();
    if visible.is_empty() {
        return None;
    }

    let (left, right) = bar_insets(app, window_width);
    let bar_width = (window_width - left - right).max(120.0);
    let inner_width = (bar_width - theme::TAB_BAR_INSET * 2.0 - 2.0).max(60.0);
    let visible_count = visible.len();
    let divider_count = if visible_count > 2 {
        (visible_count - 1) as f32
    } else {
        0.0
    };
    let available_width = (inner_width - divider_count * DIVIDER_WIDTH).max(48.0);
    let total_weight: f32 = visible
        .iter()
        .map(|(_, entry)| entry.width_weight)
        .sum::<f32>()
        .max(0.001);

    let in_bar_drag = app.tab_drag.filter(|drag| drag.moved && !drag.detached);
    let has_slide = visible.iter().any(|(_, entry)| entry.slide_x.abs() > 0.25);
    let use_translated_stack = in_bar_drag.is_some() || has_slide;

    let mut row = Row::new().width(Fill).height(Fill).align_y(Center);
    let mut stack_normal: Vec<Element<'a, AppMessage>> = Vec::new();
    let mut stack_top: Option<Element<'a, AppMessage>> = None;
    let mut cursor_x = 0.0_f32;
    let stack_available = if use_translated_stack {
        inner_width
    } else {
        available_width
    };

    for (pos, &(index, entry)) in visible.iter().enumerate() {
        let active = index == active_idx && !entry.closing;
        let hovered = hovered_idx == Some(index) && !entry.closing && !dragging_moved;
        let pressed = dragged_index == Some(index) && !dragging_moved;
        let slot_width = stack_available * (entry.width_weight / total_weight);
        let pad_x = TAB_HORIZONTAL_PAD.min(slot_width * 0.25);
        let full_label = entry.full_label();
        let status = if pressed {
            button::Status::Pressed
        } else if hovered {
            button::Status::Hovered
        } else {
            button::Status::Active
        };
        let item_style = theme::tab_item(palette, status, active);
        let fade_bg = theme::tab_fade_color(palette, status, active);
        let tab_surface = tab_label_surface(
            full_label.clone(),
            slot_width,
            36.0,
            pad_x,
            item_style,
            fade_bg,
        );

        let tab_pressable = if entry.closing {
            Element::from(tab_surface)
        } else {
            mouse_area(tab_surface)
                .on_press(AppMessage::Tabs(Message::Press(app.tab_slots[index].id)))
                .interaction(iced::mouse::Interaction::Pointer)
                .into()
        };

        let show_close = hovered && slot_width >= 48.0;
        let slot_content: Element<'a, AppMessage> = if show_close {
            let close_color = if active {
                item_style.text_color
            } else {
                palette.muted
            };
            let close_btn =
                button(container(Icon::Close.view(11.0, close_color)).center(CLOSE_BUTTON_SIZE))
                    .width(CLOSE_BUTTON_SIZE)
                    .height(CLOSE_BUTTON_SIZE)
                    .padding(0)
                    .on_press(AppMessage::Tabs(Message::Close(app.tab_slots[index].id)))
                    .style(move |_, status| {
                        let bg = match status {
                            button::Status::Pressed => Some(palette.pressed),
                            button::Status::Hovered => Some(Color {
                                a: if palette.is_dark { 0.65 } else { 0.70 },
                                ..palette.hover
                            }),
                            _ => None,
                        };
                        button::Style {
                            background: bg.map(Into::into),
                            text_color: palette.text,
                            border: Border {
                                radius: border::radius(CLOSE_BUTTON_SIZE / 2.0),
                                ..Border::default()
                            },
                            ..button::Style::default()
                        }
                    });

            let close_overlay = container(close_btn)
                .width(Fill)
                .height(Fill)
                .align_x(iced::Left)
                .align_y(Center)
                .padding(Padding {
                    left: CLOSE_BUTTON_INSET_LEFT,
                    ..Padding::ZERO
                });

            stack![tab_pressable, close_overlay]
                .width(Fill)
                .height(Fill)
                .into()
        } else {
            tab_pressable
        };

        let hover_tracked = mouse_area(slot_content)
            .on_enter(AppMessage::Tabs(Message::Hover {
                id: app.tab_slots[index].id,
                hovered: true,
            }))
            .on_exit(AppMessage::Tabs(Message::Hover {
                id: app.tab_slots[index].id,
                hovered: false,
            }));

        if use_translated_stack {
            let is_dragged_here =
                in_bar_drag.is_some_and(|drag| drag.id == app.tab_slots[index].id);
            let slot_left = if let Some(drag) = in_bar_drag
                && drag.id == app.tab_slots[index].id
                && let (Some(cursor), Some(grab_x)) = (drag.current, drag.grab_offset_x)
            {
                let inner_x = left + theme::TAB_BAR_INSET + 1.0;
                (cursor.x - inner_x - grab_x).clamp(0.0, (inner_width - slot_width).max(0.0))
            } else {
                (cursor_x + entry.slide_x).clamp(0.0, (inner_width - slot_width).max(0.0))
            };
            let positioned: Element<'a, AppMessage> = container(
                container(hover_tracked)
                    .width(Length::Fixed(slot_width))
                    .height(Fill),
            )
            .width(Fill)
            .height(Fill)
            .padding(Padding {
                top: 0.0,
                right: 0.0,
                bottom: 0.0,
                left: slot_left,
            })
            .into();
            if is_dragged_here {
                stack_top = Some(positioned);
            } else {
                stack_normal.push(positioned);
            }
            cursor_x += slot_width;
            continue;
        }

        let portion = ((entry.width_weight * 1000.0).round() as u16).max(1);
        let wrapped = if dragging_moved || entry.closing {
            container(hover_tracked)
                .width(Length::FillPortion(portion))
                .height(Fill)
        } else {
            container(
                tooltip(
                    hover_tracked,
                    crate::ui::hint(palette, full_label),
                    tooltip::Position::Bottom,
                )
                .gap(6)
                .delay(Duration::from_millis(350)),
            )
            .width(Length::FillPortion(portion))
            .height(Fill)
        };

        row = row.push(wrapped);

        if visible_count > 2 && pos + 1 < visible_count {
            let active_pos = visible
                .iter()
                .position(|(idx, _)| *idx == active_idx)
                .unwrap_or(usize::MAX);
            let hovered_pos =
                hovered_idx.and_then(|h| visible.iter().position(|(idx, _)| *idx == h));
            let visible_div = !entry.closing
                && !visible[pos + 1].1.closing
                && show_divider(visible_count, pos, active_pos, hovered_pos);
            let divider_color = if visible_div {
                theme::toolbar_divider_color(palette)
            } else {
                Color::TRANSPARENT
            };
            row = row.push(
                container(space().width(DIVIDER_WIDTH).height(DIVIDER_HEIGHT)).style(move |_| {
                    container::Style {
                        background: Some(divider_color.into()),
                        ..container::Style::default()
                    }
                }),
            );
        }
    }

    let track_content: Element<'a, AppMessage> = if use_translated_stack {
        let mut layers = Stack::new().width(Fill).height(Fill);
        for item in stack_normal {
            layers = layers.push(item);
        }
        if let Some(top) = stack_top {
            layers = layers.push(top);
        }
        layers.into()
    } else {
        row.into()
    };

    let track = crate::ui::surface::glass(
        crate::ui::surface::SurfaceKind::TabBar,
        palette,
        track_content,
    )
    .width(Fill)
    .height(theme::TAB_BAR_HEIGHT)
    .padding(theme::TAB_BAR_INSET);

    let bar_layer: Element<'a, AppMessage> = container(track)
        .width(Fill)
        .height(Fill)
        .padding(Padding {
            top: bar_top(app, top_layout),
            right,
            bottom: 0.0,
            left,
        })
        .into();

    if let Some(ghost_layer) = detach_ghost_layer(app, &entries, window_width) {
        return Some(
            stack![bar_layer, ghost_layer]
                .width(Fill)
                .height(Fill)
                .into(),
        );
    }

    Some(bar_layer)
}

/// Renders the inline horizontal tab strip inside the Windows top-left floating
/// capsule. Tabs share equal width down to `WIN_TAB_MIN_WIDTH` (88 px) and then
/// scroll horizontally with arrows or wheel input inside a clipped viewport.
pub fn windows_inline_strip<'a>(
    app: &'a App,
    zone_width: f32,
    height: f32,
) -> Element<'a, AppMessage> {
    let entries = app.tab_entries();
    let visible: Vec<(usize, &TabEntry)> = entries
        .iter()
        .enumerate()
        .filter(|(_, entry)| entry.width_weight > 0.01)
        .collect();
    if visible.is_empty() {
        return space().width(Fill).height(height).into();
    }

    let palette = app.palette;
    let count = entries.len();
    let active_idx = app.active_tab_index().min(count.saturating_sub(1));
    let hovered_idx = app.hovered_tab.and_then(|id| app.live_tab_index(id));
    let dragging_moved = app.tab_drag.as_ref().is_some_and(|drag| drag.moved);
    let dragged_index = app
        .tab_drag
        .as_ref()
        .and_then(|drag| app.live_tab_index(drag.id));

    let visible_count = visible.len();
    let drag = app.tab_drag.filter(|drag| drag.moved && !drag.detached);
    let use_translated_stack =
        drag.is_some() || visible.iter().any(|(_, e)| e.slide_x.abs() > 0.25);
    let mut rect = bar_rect(app, app.window_size.width);
    rect.width = zone_width;
    let track = WindowsTabTrack::new(app, rect);
    let stack_width = track.content;
    let inner_x = track.origin;
    let mut row = Row::new().width(stack_width).height(height).align_y(Center);
    let mut stack_normal: Vec<Element<'a, AppMessage>> = Vec::new();
    let mut stack_top: Option<Element<'a, AppMessage>> = None;
    let mut cursor_x = 0.0_f32;

    for (pos, &(index, entry)) in visible.iter().enumerate() {
        let active = index == active_idx && !entry.closing;
        let hovered = hovered_idx == Some(index) && !entry.closing && !dragging_moved;
        let pressed = dragged_index == Some(index) && !dragging_moved;
        let slot_width = entry.width_weight * track.unit;
        let pad_x = (TAB_HORIZONTAL_PAD * 0.8).min(slot_width * 0.22);
        let full_label = entry.full_label();
        let status = if pressed {
            button::Status::Pressed
        } else if hovered {
            button::Status::Hovered
        } else {
            button::Status::Active
        };
        let item_style = theme::tab_item(palette, status, active);
        let fade_bg = theme::tab_fade_color(palette, status, active);
        let tab_surface = tab_label_surface(
            full_label.clone(),
            slot_width,
            32.0,
            pad_x,
            item_style,
            fade_bg,
        );

        let tab_pressable: Element<'a, AppMessage> = if entry.closing {
            tab_surface
        } else {
            mouse_area(tab_surface)
                .on_press(AppMessage::Tabs(Message::Press(app.tab_slots[index].id)))
                .interaction(iced::mouse::Interaction::Pointer)
                .into()
        };

        let show_close = hovered && slot_width >= 48.0;
        let slot_content: Element<'a, AppMessage> = if show_close {
            let close_color = if active {
                item_style.text_color
            } else {
                palette.muted
            };
            stack![
                tab_pressable,
                tab_close_overlay(palette, close_color, app.tab_slots[index].id)
            ]
            .width(Fill)
            .height(Fill)
            .into()
        } else {
            tab_pressable
        };

        let hover_tracked = tab_pointer_area(
            slot_content,
            app.tab_slots[index].id,
            track.origin + cursor_x,
            rect.y + rect.height / 2.0,
        );

        if use_translated_stack {
            let is_dragged_here = drag.is_some_and(|drag| drag.id == app.tab_slots[index].id);
            let slot_left = if let Some(drag) = drag
                && drag.id == app.tab_slots[index].id
                && let (Some(cursor), Some(grab_x)) = (drag.current, drag.grab_offset_x)
            {
                (cursor.x - inner_x - grab_x).clamp(0.0, (stack_width - slot_width).max(0.0))
            } else {
                (cursor_x + entry.slide_x).clamp(0.0, (stack_width - slot_width).max(0.0))
            };
            let positioned: Element<'a, AppMessage> = container(
                container(hover_tracked)
                    .width(Length::Fixed(slot_width))
                    .height(Fill),
            )
            .width(stack_width)
            .height(Fill)
            .padding(Padding {
                top: 0.0,
                right: 0.0,
                bottom: 0.0,
                left: slot_left,
            })
            .into();
            if is_dragged_here {
                stack_top = Some(positioned);
            } else {
                stack_normal.push(positioned);
            }
            cursor_x += slot_width;
            continue;
        }

        let divider = if visible_count > 2 && pos + 1 < visible_count {
            DIVIDER_WIDTH.min(slot_width)
        } else {
            0.0
        };
        let item_width = (slot_width - divider).max(0.0);
        let wrapped = if dragging_moved || entry.closing {
            container(hover_tracked).width(item_width).height(Fill)
        } else {
            container(filename_tooltip(palette, full_label, hover_tracked))
                .width(item_width)
                .height(Fill)
        };

        row = row.push(wrapped);

        if divider > 0.0 {
            let visible_div = !entry.closing
                && !visible[pos + 1].1.closing
                && index != active_idx
                && visible[pos + 1].0 != active_idx
                && hovered_idx != Some(index)
                && hovered_idx != Some(visible[pos + 1].0);
            let divider_color = if visible_div {
                theme::toolbar_divider_color(palette)
            } else {
                Color::TRANSPARENT
            };
            row = row.push(
                container(space().width(divider).height(DIVIDER_HEIGHT)).style(move |_| {
                    container::Style {
                        background: Some(divider_color.into()),
                        ..container::Style::default()
                    }
                }),
            );
        }
        cursor_x += slot_width;
    }

    let strip_content: Element<'a, AppMessage> = if use_translated_stack {
        let mut layers = Stack::new().width(stack_width).height(height);
        for item in stack_normal {
            layers = layers.push(item);
        }
        if let Some(top) = stack_top {
            layers = layers.push(top);
        }
        layers.into()
    } else {
        row.into()
    };

    if track.arrow == 0.0 {
        return strip_pointer_gate(strip_content);
    }

    let arrow = |icon: Icon, dx: f32, enabled: bool| {
        button(
            container(icon.view(12.0, if enabled { palette.text } else { palette.faint }))
                .center(Fill),
        )
        .width(track.arrow)
        .height(height)
        .padding(0)
        .style(move |_, status| theme::ghost_button(palette, status, false))
        .on_press_maybe(enabled.then_some(AppMessage::Tabs(Message::Scroll(dx))))
    };
    let viewport =
        super::wheel_gate::tab_viewport(strip_content, track.viewport, track.content, track.offset);
    strip_pointer_gate(
        iced::widget::row![
            arrow(Icon::ArrowLeft, -WIN_TAB_MIN_WIDTH, track.offset > 0.0),
            viewport,
            arrow(
                Icon::ArrowRight,
                WIN_TAB_MIN_WIDTH,
                track.offset < track.max_offset()
            )
        ]
        .height(height),
    )
}

/// Remembers the window position of a stationary cursor so a tab that slides
/// underneath still shows its close button.
fn tab_pointer_area<'a>(
    content: impl Into<Element<'a, AppMessage>>,
    id: crate::app::tabs::TabId,
    window_left: f32,
    window_y: f32,
) -> Element<'a, AppMessage> {
    mouse_area(content)
        .on_enter(AppMessage::Tabs(Message::Hover { id, hovered: true }))
        .on_exit(AppMessage::Tabs(Message::Hover { id, hovered: false }))
        .on_move(move |local| {
            AppMessage::TabPointer(Some(iced::Point::new(window_left + local.x, window_y)))
        })
        .into()
}

/// Clears the stored tab pointer once the cursor leaves the whole strip.
fn strip_pointer_gate<'a>(content: impl Into<Element<'a, AppMessage>>) -> Element<'a, AppMessage> {
    mouse_area(content)
        .on_exit(AppMessage::TabPointer(None))
        .into()
}

fn ghost_crosses_window(
    x: f32,
    y: f32,
    width: f32,
    height: f32,
    window_width: f32,
    window_height: f32,
) -> bool {
    x < -0.5 || y < -0.5 || x + width > window_width + 0.5 || y + height > window_height + 0.5
}

fn detach_ghost_layer<'a>(
    app: &'a App,
    entries: &[TabEntry],
    window_width: f32,
) -> Option<Element<'a, AppMessage>> {
    let drag = app.tab_drag?;
    if !drag.detached && drag.detach_morph.value <= 0.01 {
        return None;
    }
    let cursor = drag.current?;
    let entry = entries.get(app.live_tab_index(drag.id)?)?;
    let palette = app.palette;

    let t = drag.detach_morph.value.clamp(0.0, 1.0);
    let header_height = theme::TAB_BAR_HEIGHT;
    let base_width = 200.0_f32.min((window_width - 32.0).max(120.0));
    let expanded_width = 236.0_f32.min((window_width - 32.0).max(140.0));
    let ghost_width = base_width + (expanded_width - base_width) * t;
    let ghost_height = header_height + 124.0 * t;
    let capsule_radius = theme::tab_bar_radius(palette.chrome);
    let outer_radius = capsule_radius + (12.0 - capsule_radius) * t;

    let raw_x = cursor.x - ghost_width / 2.0;
    let raw_y = cursor.y - header_height / 2.0;
    // Once any part of the card would leave the client area, the click-through
    // popup draws it so the same card can sit across the window edge.
    let leaves = ghost_crosses_window(
        raw_x,
        raw_y,
        ghost_width,
        ghost_height,
        window_width,
        app.window_size.height,
    );
    if crate::app::native_window::tab_drag_ghost_outside()
        || (cfg!(any(windows, target_os = "macos")) && !cfg!(test) && leaves)
    {
        return None;
    }
    let (ghost_x, ghost_y) = if cfg!(any(windows, target_os = "macos")) && !cfg!(test) {
        (raw_x, raw_y)
    } else {
        (
            raw_x.clamp(8.0, (window_width - ghost_width - 8.0).max(8.0)),
            raw_y.max(8.0),
        )
    };
    let ghost_full = entry.full_label();
    let ghost_overflows =
        tab_title_overflows(&ghost_full, (ghost_width - 28.0).max(40.0), TAB_FONT_SIZE);
    let ghost_text = container(
        text(ghost_full)
            .size(TAB_FONT_SIZE)
            .font(crate::ui::font())
            .color(palette.text)
            .wrapping(text::Wrapping::None),
    )
    .width(Fill)
    .height(Fill)
    .align_x(if ghost_overflows {
        iced::alignment::Horizontal::Left
    } else {
        iced::alignment::Horizontal::Center
    })
    .align_y(Center)
    .padding(Padding {
        top: 0.0,
        right: if ghost_overflows { 6.0 } else { 14.0 },
        bottom: 0.0,
        left: 14.0,
    })
    .clip(true);

    let header: Element<'a, AppMessage> = if ghost_overflows {
        let ghost_bg = palette.surface;
        let fade_bar =
            container(space().width(Length::Fixed(28.0)).height(Fill)).style(move |_| {
                let grad = iced::gradient::Linear::new(iced::Radians(std::f32::consts::FRAC_PI_2))
                    .add_stop(0.0, Color { a: 0.0, ..ghost_bg })
                    .add_stop(0.72, ghost_bg)
                    .add_stop(1.0, ghost_bg);
                container::Style {
                    background: Some(iced::Background::Gradient(grad.into())),
                    border: Border {
                        radius: border::Radius {
                            top_left: 0.0,
                            top_right: outer_radius,
                            bottom_right: 0.0,
                            bottom_left: 0.0,
                        },
                        ..Border::default()
                    },
                    ..container::Style::default()
                }
            });
        let fade_overlay = container(fade_bar)
            .width(Fill)
            .height(Fill)
            .align_x(iced::Right)
            .align_y(Center);
        container(stack![ghost_text, fade_overlay].width(Fill).height(Fill))
            .width(Fill)
            .height(header_height)
            .into()
    } else {
        container(ghost_text)
            .width(Fill)
            .height(header_height)
            .into()
    };

    let mut card_content = Column::new().width(Fill).height(Fill).push(header);

    let body_inset = 6.0;
    let body_height = (ghost_height - header_height - body_inset).max(0.0);
    if body_height >= 6.0 {
        let page_card =
            container(space().width(Fill).height(Fill)).style(move |_| container::Style {
                background: Some(
                    Color {
                        a: (if palette.is_dark { 0.14 } else { 0.88 }) * t,
                        ..Color::WHITE
                    }
                    .into(),
                ),
                border: Border {
                    color: Color {
                        a: (if palette.is_dark { 0.22 } else { 0.16 }) * t,
                        ..palette.border
                    },
                    width: 1.0,
                    radius: border::radius(4.0),
                },
                ..container::Style::default()
            });

        let inner_window = container(
            container(page_card)
                .width(Length::Fixed((ghost_width * 0.42).max(48.0)))
                .height(Fill)
                .padding(Padding {
                    top: 8.0,
                    right: 0.0,
                    bottom: 6.0,
                    left: 0.0,
                }),
        )
        .width(Fill)
        .height(body_height)
        .align_x(Center)
        .align_y(iced::Bottom)
        .style(move |_| container::Style {
            background: Some(
                Color {
                    a: (if palette.is_dark { 0.88 } else { 0.94 }) * t,
                    ..palette.canvas
                }
                .into(),
            ),
            border: Border {
                color: Color {
                    a: (if palette.is_dark { 0.36 } else { 0.28 }) * t,
                    ..palette.border
                },
                width: 1.0,
                radius: border::radius(7.0),
            },
            ..container::Style::default()
        });

        card_content = card_content.push(
            container(inner_window)
                .width(Fill)
                .height(Fill)
                .align_y(iced::Bottom)
                .padding(Padding {
                    top: 0.0,
                    right: body_inset,
                    bottom: body_inset,
                    left: body_inset,
                }),
        );
    }

    let ghost_card = container(card_content)
        .width(ghost_width)
        .height(ghost_height)
        .clip(true)
        .style(move |_| container::Style {
            background: Some(
                Color {
                    a: if palette.is_dark { 0.92 } else { 0.95 },
                    ..palette.surface
                }
                .into(),
            ),
            border: Border {
                color: Color {
                    a: if palette.is_dark { 0.58 } else { 0.46 },
                    ..palette.border
                },
                width: 1.0,
                radius: border::radius(outer_radius),
            },
            shadow: Shadow {
                color: Color::from_rgba(
                    0.0,
                    0.0,
                    0.0,
                    (if palette.is_dark { 0.44 } else { 0.20 }) * (0.75 + 0.25 * t),
                ),
                offset: Vector::new(0.0, 6.0 + 6.0 * t),
                blur_radius: 14.0 + 10.0 * t,
            },
            text_color: Some(palette.text),
            ..container::Style::default()
        });

    Some(
        container(ghost_card)
            .width(Fill)
            .height(Fill)
            .padding(Padding {
                top: ghost_y,
                left: ghost_x,
                right: 0.0,
                bottom: 0.0,
            })
            .into(),
    )
}

/// One open document on Windows: the same hover-close and full-name tooltip as a
/// multi-tab strip, without the accent pill used to distinguish several tabs.
pub fn windows_single_document<'a>(
    app: &'a App,
    id: crate::app::tabs::TabId,
    title: String,
    title_color: Color,
    zone_width: f32,
    height: f32,
    can_close: bool,
) -> Element<'a, AppMessage> {
    let palette = app.palette;
    let hovered = can_close && app.hovered_tab == Some(id);
    let gutter = if can_close {
        CLOSE_BUTTON_INSET_LEFT + CLOSE_BUTTON_SIZE
    } else {
        0.0
    };
    let label_width = (zone_width - gutter).max(24.0);
    let fade_bg = Color {
        a: 1.0,
        ..palette.toolbar
    };
    let label = crate::ui::surface::fade_text(
        title.clone(),
        crate::ui::font(),
        TAB_FONT_SIZE,
        title_color,
        fade_bg,
        label_width,
        4.0,
        false,
        border::Radius::default(),
    );
    let body: Element<'a, AppMessage> = if gutter > 0.0 {
        Row::new()
            .push(space().width(gutter).height(Fill))
            .push(label)
            .align_y(Center)
            .width(Fill)
            .height(Fill)
            .into()
    } else {
        label
    };
    // The close button remains on its own overlay, before the pressable title.
    // A sole document is only draggable when a destination window exists.
    let body: Element<'a, AppMessage> = if app.sibling_windows {
        mouse_area(body)
            .on_press(AppMessage::Tabs(Message::Press(id)))
            .interaction(iced::mouse::Interaction::Pointer)
            .into()
    } else {
        body
    };
    let content: Element<'a, AppMessage> = if hovered && zone_width >= 48.0 {
        stack![body, tab_close_overlay(palette, palette.text, id)]
            .width(Fill)
            .height(Fill)
            .into()
    } else {
        body
    };
    let tracked = mouse_area(content)
        .on_enter(AppMessage::Tabs(Message::Hover { id, hovered: true }))
        .on_exit(AppMessage::Tabs(Message::Hover { id, hovered: false }));
    container(filename_tooltip(palette, title, tracked))
        .width(Fill)
        .height(height)
        .into()
}

fn tab_close_overlay<'a>(
    palette: Palette,
    color: Color,
    id: crate::app::tabs::TabId,
) -> Element<'a, AppMessage> {
    let close_btn = button(container(Icon::Close.view(11.0, color)).center(CLOSE_BUTTON_SIZE))
        .width(CLOSE_BUTTON_SIZE)
        .height(CLOSE_BUTTON_SIZE)
        .padding(0)
        .on_press(AppMessage::Tabs(Message::Close(id)))
        .style(move |_, status| {
            let bg = match status {
                button::Status::Pressed => Some(palette.pressed),
                button::Status::Hovered => Some(Color {
                    a: if palette.is_dark { 0.65 } else { 0.70 },
                    ..palette.hover
                }),
                _ => None,
            };
            button::Style {
                background: bg.map(Into::into),
                text_color: palette.text,
                border: Border {
                    radius: border::radius(CLOSE_BUTTON_SIZE / 2.0),
                    ..Border::default()
                },
                ..button::Style::default()
            }
        });
    container(close_btn)
        .width(Fill)
        .height(Fill)
        .align_x(iced::Left)
        .align_y(Center)
        .padding(Padding {
            left: CLOSE_BUTTON_INSET_LEFT,
            ..Padding::ZERO
        })
        .into()
}

fn filename_tooltip<'a>(
    palette: Palette,
    label: String,
    content: impl Into<Element<'a, AppMessage>>,
) -> Element<'a, AppMessage> {
    tooltip(
        content,
        crate::ui::hint(palette, label),
        tooltip::Position::Bottom,
    )
    .gap(6)
    .delay(Duration::from_millis(350))
    .into()
}

/// Renders a tab pill surface with Chrome-style right-edge fade-out (~1–2 chars
/// wide) when the title overflows, avoiding `"..."` ellipsis overhead.
fn tab_label_surface<'a>(
    full_label: String,
    slot_width: f32,
    min_visible_width: f32,
    pad_x: f32,
    item_style: button::Style,
    fade_bg: Color,
) -> Element<'a, AppMessage> {
    let visible = slot_width >= min_visible_width;
    let display_label = if visible { full_label } else { String::new() };
    let inner = crate::ui::surface::fade_text(
        display_label,
        crate::ui::font(),
        TAB_FONT_SIZE,
        item_style.text_color,
        fade_bg,
        slot_width,
        pad_x,
        true,
        item_style.border.radius,
    );

    container(inner)
        .width(Fill)
        .height(Fill)
        .clip(true)
        .style(move |_| container::Style {
            background: item_style.background,
            border: item_style.border,
            shadow: item_style.shadow,
            text_color: Some(item_style.text_color),
            ..container::Style::default()
        })
        .into()
}

/// Returns `true` when `title`'s estimated logical width at `font_size`
/// exceeds `max_px` (triggering the Chrome-style right-edge fade-out).
pub fn tab_title_overflows(title: &str, max_px: f32, font_size: f32) -> bool {
    crate::ui::surface::text_overflows(title, max_px, font_size)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app::{App, Options};
    use iced::Size;

    #[test]
    fn tab_title_overflow_detects_short_vs_long_cjk_names() {
        assert!(!tab_title_overflows("未命名.pdf", 200.0, 12.0));

        let long = "王宠《游包山集》(A4 打印) 2.pdf";
        assert!(tab_title_overflows(long, 96.0, 12.0));
        assert!(!tab_title_overflows(long, 320.0, 12.0));
    }

    #[test]
    fn divider_rules_match_two_tab_and_multi_tab_hover_states() {
        // Two tabs: never draw a divider (active tab already carries its pill).
        assert!(!show_divider(2, 0, 0, None));
        assert!(!show_divider(2, 0, 1, None));

        // Three tabs, active = 2, idle: divider only between inactive tabs 0 & 1.
        assert!(show_divider(3, 0, 2, None));
        assert!(!show_divider(3, 1, 2, None));

        // Three tabs, active = 2, hovering tab 0: divider between 0 & 1 hides cleanly.
        assert!(!show_divider(3, 0, 2, Some(0)));
        assert!(!show_divider(3, 1, 2, Some(0)));
    }

    #[test]
    fn single_tab_hides_bar_and_multi_tab_renders_canvas_width_and_switches() {
        let (mut app, _) = App::boot(Options {
            chrome: Some(ChromeStyle::MacOs),
            ..Options::default()
        });
        assert!(app.tab_entries().len() <= 1);
        assert_eq!(app.secondary_toolbar_height(), 0.0);
        let top0 = app.top_chrome_layout_at(1280.0);
        assert!(view(&app, 1280.0, top0).is_none());

        app.tab_slots = vec![
            crate::app::tabs::TabSlot::demo("未命名.pdf", false),
            crate::app::tabs::TabSlot::demo("王宠《游包山集》(A4 打印) 2.pdf", false),
        ];
        app.active_tab_id = app.tab_slots.first().map(|slot| slot.id);
        // An empty window starts with the sidebar collapsed. Open it here so the
        // inset still accounts for the sidebar beside the tab bar.
        app.sidebar.open = true;
        app.motion.sidebar.value = 1.0;
        app.motion.sidebar.target = 1.0;
        assert_eq!(app.secondary_toolbar_height(), theme::TAB_BAR_HEIGHT);

        let (left_open, right_open) = bar_insets(&app, 1280.0);
        assert!(left_open > theme::MAC_EDGE + 100.0);
        assert_eq!(right_open, theme::MAC_EDGE);

        let top = app.top_chrome_layout_at(1280.0);
        let element = view(&app, 1280.0, top).expect("tab bar visible for 2+ tabs");
        let mut ui = iced_test::Simulator::with_size(
            iced::Settings {
                default_font: crate::ui::font(),
                ..iced::Settings::default()
            },
            Size::new(1280.0, 800.0),
            element,
        );
        ui.click("王宠《游包山集》(A4 打印) 2.pdf").unwrap();
        let msgs: Vec<_> = ui.into_messages().collect();
        assert!(msgs.iter().any(
            |m| matches!(m, AppMessage::Tabs(Message::Press(id)) if *id == app.tab_slots[1].id)
        ));
    }

    #[test]
    fn tab_bar_radii_differ_between_macos_capsule_and_windows_small_radius() {
        assert_eq!(
            theme::tab_bar_radius(ChromeStyle::MacOs),
            theme::TAB_BAR_HEIGHT / 2.0
        );
        assert_eq!(
            theme::tab_bar_radius(ChromeStyle::Windows),
            theme::CARD_RADIUS
        );
        assert_eq!(
            theme::tab_item_radius(ChromeStyle::Windows),
            theme::CONTROL_RADIUS
        );
    }

    #[test]
    fn windows_tab_bar_clears_open_sidebar_and_expands_when_collapsed() {
        let (mut app, _) = App::boot(Options {
            chrome: Some(ChromeStyle::Windows),
            ..Options::default()
        });
        let base_sidebar_top = app.top_chrome_layout_at(1280.0).sidebar_top;
        app.tab_slots = vec![
            crate::app::tabs::TabSlot::demo("a.pdf", false),
            crate::app::tabs::TabSlot::demo("b.pdf", false),
        ];

        // Sidebar stays anchored at the exact same vertical position and the
        // floating tab bar aligns cleanly with the sidebar's top edge.
        let layout = app.top_chrome_layout_at(1280.0);
        assert_eq!(layout.sidebar_top, base_sidebar_top);
        assert_eq!(app.secondary_toolbar_height(), 0.0);
        assert_eq!(bar_top(&app, layout), layout.sidebar_top);

        // Sidebar open: tab bar left inset clears the sidebar.
        app.motion.sidebar.value = 1.0;
        let (left_open, right_open) = bar_insets(&app, 1280.0);
        assert!(left_open > theme::edge(1280.0) + theme::SIDEBAR_WIDTH);
        assert_eq!(right_open, theme::edge(1280.0));

        // Sidebar collapsed: tab bar spans full width cleanly.
        app.motion.sidebar.value = 0.0;
        let (left_closed, right_closed) = bar_insets(&app, 1280.0);
        assert_eq!(left_closed, theme::edge(1280.0));
        assert_eq!(right_closed, theme::edge(1280.0));
    }

    #[test]
    fn windows_single_document_closes_on_hover_and_keeps_the_full_name() {
        use iced::Point;

        let (mut app, _) = App::boot(Options {
            chrome: Some(ChromeStyle::Windows),
            ..Options::default()
        });
        let title = "王宠《游包山集》(A4 打印) 2.pdf".to_string();
        let slot = crate::app::tabs::TabSlot::active(title.clone(), Some("notes.pdf".into()));
        let id = slot.id;
        app.tab_slots = vec![slot];
        app.active_tab_id = Some(id);
        app.hovered_tab = Some(id);

        let element =
            windows_single_document(&app, id, title.clone(), app.palette.text, 160.0, 30.0, true);
        let mut ui = iced_test::Simulator::with_size(
            iced::Settings {
                default_font: crate::ui::font(),
                ..iced::Settings::default()
            },
            Size::new(160.0, 30.0),
            element,
        );
        ui.click(title.as_str())
            .expect("the full filename stays available");
        let _ = ui.into_messages();
        let hovered =
            windows_single_document(&app, id, title.clone(), app.palette.text, 160.0, 30.0, true);
        let mut ui = iced_test::Simulator::with_size(
            iced::Settings {
                default_font: crate::ui::font(),
                ..iced::Settings::default()
            },
            Size::new(160.0, 30.0),
            hovered,
        );
        let close_at = Point::new(14.0, 15.0);
        ui.point_at(close_at);
        ui.simulate([
            iced::Event::Mouse(iced::mouse::Event::ButtonPressed(iced::mouse::Button::Left)),
            iced::Event::Mouse(iced::mouse::Event::ButtonReleased(
                iced::mouse::Button::Left,
            )),
        ]);
        let before_close: Vec<_> = ui.into_messages().collect();
        assert!(
            before_close
                .iter()
                .any(|m| matches!(m, AppMessage::Tabs(Message::Close(closed)) if *closed == id)),
            "hovering a single document should expose the same close button, got {before_close:?}"
        );

        assert!(
            !before_close
                .iter()
                .any(|m| matches!(m, AppMessage::Tabs(Message::Press(_)))),
            "close must not trigger a tab press"
        );

        app.hovered_tab = None;
        let resting =
            windows_single_document(&app, id, title.clone(), app.palette.text, 160.0, 30.0, true);
        let mut ui = iced_test::Simulator::with_size(
            iced::Settings {
                default_font: crate::ui::font(),
                ..iced::Settings::default()
            },
            Size::new(160.0, 30.0),
            resting,
        );
        let position = Point::new(80.0, 15.0);
        ui.point_at(position);
        ui.simulate([iced::Event::Mouse(iced::mouse::Event::CursorMoved {
            position,
        })]);
        let entered: Vec<_> = ui.into_messages().collect();
        assert!(
            entered.iter().any(
                |m| matches!(m, AppMessage::Tabs(Message::Hover { id: hovered, hovered: true }) if *hovered == id)
            ),
            "the single document tab should track hover like the multi-tab strip, got {entered:?}"
        );
    }

    #[test]
    fn sole_windows_title_drags_only_with_a_sibling_and_close_stays_separate() {
        let (mut app, _) = App::boot(Options {
            chrome: Some(ChromeStyle::Windows),
            ..Options::default()
        });
        let id = crate::app::tabs::TabSlot::demo("report.pdf", false).id;
        for sibling in [false, true] {
            app.sibling_windows = sibling;
            app.hovered_tab = Some(id);
            let element = windows_single_document(
                &app,
                id,
                "report.pdf".into(),
                app.palette.text,
                160.0,
                30.0,
                true,
            );
            let mut ui = iced_test::Simulator::with_size(
                iced::Settings::default(),
                Size::new(160.0, 30.0),
                element,
            );
            ui.point_at(iced::Point::new(80.0, 15.0));
            ui.simulate([iced::Event::Mouse(iced::mouse::Event::ButtonPressed(
                iced::mouse::Button::Left,
            ))]);
            let msgs: Vec<_> = ui.into_messages().collect();
            assert_eq!(
                msgs.iter().any(
                    |m| matches!(m, AppMessage::Tabs(Message::Press(pressed)) if *pressed == id)
                ),
                sibling
            );

            let element = windows_single_document(
                &app,
                id,
                "report.pdf".into(),
                app.palette.text,
                160.0,
                30.0,
                true,
            );
            let mut ui = iced_test::Simulator::with_size(
                iced::Settings::default(),
                Size::new(160.0, 30.0),
                element,
            );
            ui.point_at(iced::Point::new(14.0, 15.0));
            ui.simulate([
                iced::Event::Mouse(iced::mouse::Event::ButtonPressed(iced::mouse::Button::Left)),
                iced::Event::Mouse(iced::mouse::Event::ButtonReleased(
                    iced::mouse::Button::Left,
                )),
            ]);
            let msgs: Vec<_> = ui.into_messages().collect();
            assert!(
                msgs.iter().any(
                    |m| matches!(m, AppMessage::Tabs(Message::Close(closed)) if *closed == id)
                )
            );
            assert!(
                !msgs
                    .iter()
                    .any(|m| matches!(m, AppMessage::Tabs(Message::Press(_))))
            );
        }
    }

    #[test]
    fn drag_card_crosses_when_any_edge_leaves_the_window() {
        assert!(!super::ghost_crosses_window(
            20.0, 20.0, 100.0, 80.0, 400.0, 300.0
        ));
        assert!(super::ghost_crosses_window(
            -10.0, 20.0, 100.0, 80.0, 400.0, 300.0
        ));
        assert!(super::ghost_crosses_window(
            320.0, 20.0, 100.0, 80.0, 400.0, 300.0
        ));
        assert!(super::ghost_crosses_window(
            20.0, -8.0, 100.0, 80.0, 400.0, 300.0
        ));
        assert!(super::ghost_crosses_window(
            20.0, 250.0, 100.0, 80.0, 400.0, 300.0
        ));
    }
}
