//! Windows three-capsule top chrome layout with integrated left-capsule tabs
//! and progressive responsive collapsing.

use iced::widget::{container, row};
use iced::{Center, Element, Fill, Length, Padding, Rectangle};

use crate::app::{App, Message};

use super::{
    ACTION_WIDTH, CAPSULE_PADDING_X, CAPSULE_PADDING_Y, CenterLevel, WIN_LEFT_LEADING,
    WIN_LEFT_UNDO_REDO, action_capsule_limited, action_capsule_width, capsule, drag_area,
    drag_space, file_capsule_for, read_tools_at, read_tools_width_at,
};

const MIN_GAP: f32 = 8.0;
const MIN_LEFT_SINGLE: f32 = 140.0;
const TAB_IDEAL_WIDTH: f32 = 140.0;

#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) struct WindowsChromePlan {
    pub left_width: f32,
    pub show_undo_redo: bool,
    pub center_level: CenterLevel,
    pub right_actions: usize,
    /// Crowded tabs keep the pin and drop the other action buttons first.
    /// A narrow single-document window keeps Settings instead.
    pub keep_pin: bool,
    /// When `true` (single-document symmetrical layout), the left and right
    /// outer slots both use `Length::Fill` so the center capsule is dead-center.
    pub symmetric: bool,
}

const CENTER_LEVELS: [CenterLevel; 5] = [
    CenterLevel::Full,
    CenterLevel::NoFit,
    CenterLevel::NoSlider,
    CenterLevel::NoEdit,
    CenterLevel::AnchorsOnly,
];

fn center_capsule_width(app: &App, level: CenterLevel) -> f32 {
    read_tools_width_at(app, false, true, level) + CAPSULE_PADDING_X * 2.0
}

pub(super) fn plan(app: &App, width: f32) -> WindowsChromePlan {
    let layout = app.top_chrome_layout_at(width);
    let avail = (width - layout.top_edge * 2.0).max(260.0);
    let tab_count = app.tab_slots.len();

    if tab_count <= 1 {
        return plan_single_doc(app, avail);
    }
    plan_multi_tab(app, avail, tab_count)
}

fn plan_single_doc(app: &App, avail: f32) -> WindowsChromePlan {
    let full_center = center_capsule_width(app, CenterLevel::Full);

    // 1. Ideal symmetrical layout: left == right == ACTION_WIDTH (277 px).
    if ACTION_WIDTH + full_center + ACTION_WIDTH + MIN_GAP * 2.0 <= avail {
        return WindowsChromePlan {
            left_width: ACTION_WIDTH,
            show_undo_redo: true,
            center_level: CenterLevel::Full,
            right_actions: 5,
            keep_pin: false,
            symmetric: true,
        };
    }

    // 2. Collapse right action tools FIRST (keeping Min / Max / Close always)
    //    while keeping the center reading/editing toolbar completely intact.
    let mut right_actions = 5usize;
    for kept in (0..=5).rev() {
        right_actions = kept;
        let rw = action_capsule_width(kept);
        let target_left = rw.max(MIN_LEFT_SINGLE);
        if target_left + full_center + rw + MIN_GAP * 2.0 <= avail {
            return WindowsChromePlan {
                left_width: target_left,
                show_undo_redo: target_left >= 210.0,
                center_level: CenterLevel::Full,
                right_actions,
                keep_pin: false,
                symmetric: (target_left - rw).abs() < 0.5,
            };
        }
    }

    // 3. Only after right actions are collapsed, progressively collapse center tools
    //    (always keeping Sidebar + Annotate).
    let rw = action_capsule_width(right_actions);
    let mut center_level = CenterLevel::Full;
    for level in CENTER_LEVELS {
        center_level = level;
        let cw = center_capsule_width(app, level);
        let target_left = rw.max(MIN_LEFT_SINGLE);
        if target_left + cw + rw + MIN_GAP * 2.0 <= avail {
            return WindowsChromePlan {
                left_width: target_left,
                show_undo_redo: target_left >= 210.0,
                center_level,
                right_actions,
                keep_pin: false,
                symmetric: (target_left - rw).abs() < 0.5,
            };
        }
    }

    // 4. Ultra-narrow fallback: drop Undo/Redo and clamp left to remaining budget.
    let cw = center_capsule_width(app, center_level);
    let left_width = (avail - cw - rw - MIN_GAP * 2.0).max(96.0);
    WindowsChromePlan {
        left_width,
        show_undo_redo: false,
        center_level,
        right_actions,
        keep_pin: false,
        symmetric: false,
    }
}

fn plan_multi_tab(app: &App, avail: f32, tab_count: usize) -> WindowsChromePlan {
    // Tabs keep a usable width before the toolbars do. The right capsule gives
    // up every action except the pin, then the center capsule gives up the
    // percentage and the slider. Anything still left over goes to the tab strip.
    let available = avail - 2.0 * 24.0; // keep two usable window drag handles
    let min_left = WIN_LEFT_LEADING + 2.0 * crate::ui::tabs::WIN_TAB_MIN_WIDTH;
    let budget = |level, actions| {
        available - center_capsule_width(app, level) - action_capsule_width(actions)
    };
    let full = CenterLevel::Full;
    let show_undo_redo = budget(full, 5) >= min_left + WIN_LEFT_UNDO_REDO;
    let controls = WIN_LEFT_LEADING
        + if show_undo_redo {
            WIN_LEFT_UNDO_REDO
        } else {
            0.0
        };
    let tabs_needed = controls + tab_count as f32 * crate::ui::tabs::WIN_TAB_MIN_WIDTH;
    let ideal_left = controls + tab_count as f32 * TAB_IDEAL_WIDTH;
    let fits = |level, actions, need| budget(level, actions) >= need;

    let crowded = !fits(full, 5, tabs_needed);
    let (center_level, right_actions) = if !crowded {
        (full, 5)
    } else if let Some(actions) = (1..=5)
        .rev()
        .find(|&actions| fits(full, actions, tabs_needed))
    {
        (full, actions)
    } else if fits(CenterLevel::NoZoom, 1, min_left) {
        (CenterLevel::NoZoom, 1)
    } else {
        CENTER_LEVELS
            .into_iter()
            .map(|level| (level, 0))
            .find(|&(level, actions)| fits(level, actions, min_left))
            .unwrap_or((CenterLevel::AnchorsOnly, 0))
    };
    WindowsChromePlan {
        left_width: ideal_left.min(budget(center_level, right_actions).max(controls + 48.0)),
        show_undo_redo,
        center_level,
        right_actions,
        keep_pin: true,
        symmetric: false,
    }
}

/// Exact window-space rectangle of the inline tab strip inside the Windows
/// top-left capsule, used for drag-reorder and drag-to-tear-off hit-testing.
pub(super) fn tab_bar_rect(app: &App, window_width: f32) -> Rectangle {
    let layout = app.top_chrome_layout_at(window_width);
    let p = plan(app, window_width);
    let trailing = if p.show_undo_redo {
        WIN_LEFT_UNDO_REDO
    } else {
        0.0
    };
    let zone_x = layout.top_edge + WIN_LEFT_LEADING - CAPSULE_PADDING_X;
    let zone_width = (p.left_width - WIN_LEFT_LEADING - trailing).max(48.0);
    Rectangle {
        x: zone_x,
        y: layout.top_edge + CAPSULE_PADDING_Y,
        width: zone_width,
        height: (layout.primary_height - CAPSULE_PADDING_Y * 2.0).max(20.0),
    }
}

pub(super) fn view(app: &App, width: f32) -> Element<'_, Message> {
    let layout = app.top_chrome_layout_at(width);
    let edge = layout.top_edge;
    let height = layout.primary_height;
    let palette = app.palette;
    let p = plan(app, width);

    let left_capsule = if app.tab_slots.len() > 1 {
        super::block_window_drag(
            crate::ui::surface::glass(
                crate::ui::surface::SurfaceKind::Capsule,
                palette,
                file_capsule_for(app, p.left_width, p.show_undo_redo),
            )
            .width(p.left_width)
            .height(height)
            .padding([CAPSULE_PADDING_Y, CAPSULE_PADDING_X])
            .align_y(Center),
        )
    } else {
        capsule(
            file_capsule_for(app, p.left_width, p.show_undo_redo),
            p.left_width,
            height,
            palette,
        )
    };
    let center_capsule = capsule(
        read_tools_at(app, false, true, p.center_level),
        Length::Shrink,
        height,
        palette,
    );
    let right_capsule = capsule(
        action_capsule_limited(app, p.right_actions, p.keep_pin),
        Length::Shrink,
        height,
        palette,
    );

    let content: Element<'_, Message> = if p.symmetric {
        row![
            container(left_capsule)
                .width(Fill)
                .height(height)
                .align_x(iced::Left)
                .align_y(Center),
            center_capsule,
            container(right_capsule)
                .width(Fill)
                .height(height)
                .align_x(iced::Right)
                .align_y(Center),
        ]
        .align_y(Center)
        .into()
    } else {
        row![
            left_capsule,
            drag_space(Fill, height),
            center_capsule,
            drag_space(Fill, height),
            right_capsule,
        ]
        .align_y(Center)
        .into()
    };

    let panel = container(content)
        .width(Fill)
        .height(layout.chrome_box_height())
        .padding(Padding {
            top: edge,
            right: edge,
            bottom: 0.0,
            left: edge,
        });

    drag_area(panel)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app::{Options, tabs::TabSlot};
    use crate::ui::theme::ChromeStyle;

    #[test]
    fn windows_single_doc_is_symmetric_and_multi_tab_expands_progressively() {
        let (mut app, _) = App::boot(Options {
            chrome: Some(ChromeStyle::Windows),
            ..Options::default()
        });

        // 1. Single-doc wide window: left == right == ACTION_WIDTH (277 px), symmetrical.
        let wide_single = plan(&app, 1360.0);
        assert!(wide_single.symmetric);
        assert_eq!(wide_single.left_width, ACTION_WIDTH);
        assert_eq!(wide_single.center_level, CenterLevel::Full);
        assert_eq!(wide_single.right_actions, 5);
        assert!(wide_single.show_undo_redo);

        // 2. Multi-tab (3 tabs) wide window: left expands beyond 277 px while keeping
        //    center & right icons intact by compressing gaps first.
        app.tab_slots = vec![
            TabSlot::demo("doc-1.pdf", false),
            TabSlot::demo("doc-2.pdf", false),
            TabSlot::demo("doc-3.pdf", false),
        ];
        let wide_multi = plan(&app, 1360.0);
        assert!(!wide_multi.symmetric);
        assert!(wide_multi.left_width > ACTION_WIDTH);
        assert_eq!(wide_multi.center_level, CenterLevel::Full);
        assert_eq!(wide_multi.right_actions, 5);

        // A dozen documents no longer leave the right and center toolbars full.
        // The pin and the three window buttons stay; the percentage and slider go.
        app.tab_slots = (0..12)
            .map(|i| TabSlot::demo(format!("doc-{i}.pdf"), false))
            .collect();
        let many = plan(&app, 1360.0);
        assert!(many.keep_pin);
        assert_eq!(many.right_actions, 1);
        assert_eq!(many.center_level, CenterLevel::NoZoom);
        assert!(many.left_width > wide_multi.left_width);
        assert!(super::super::controls::action_visible_at(
            crate::app::ToolbarControl::Pin,
            1,
            true
        ));
        for control in [
            crate::app::ToolbarControl::Search,
            crate::app::ToolbarControl::Theme,
            crate::app::ToolbarControl::Compress,
            crate::app::ToolbarControl::Export,
        ] {
            assert!(!super::super::controls::action_visible_at(control, 1, true));
        }
        let wide = plan(&app, 2560.0);
        assert!(wide.left_width > 2560.0 * 0.52);
        assert!(wide.left_width > many.left_width);
        let narrow = plan(&app, 780.0);
        assert!(!narrow.show_undo_redo);
        assert_eq!(narrow.right_actions, 0);
        assert_ne!(narrow.center_level, CenterLevel::Full);
        assert!(narrow.left_width >= 96.0);
        let rect = tab_bar_rect(&app, 780.0);
        assert!(rect.width >= 48.0);
    }

    #[test]
    fn overflow_input_reaches_and_reorders_the_last_visible_tabs() {
        use iced::{Event, Point, Size, mouse};
        let (mut app, _) = App::boot(Options {
            chrome: Some(ChromeStyle::Windows),
            ..Options::default()
        });
        app.window_size = Size::new(1920.0, 1080.0);
        app.tab_slots = (1..=20)
            .map(|i| TabSlot::demo(format!("doc-{i}.pdf"), false))
            .collect();
        let rect = tab_bar_rect(&app, app.window_size.width);
        let at = |x| Point::new(x, rect.center_y());
        let middle = rect.center();
        let mut ui = iced_test::Simulator::with_size(
            iced::Settings::default(),
            app.window_size,
            view(&app, app.window_size.width),
        );
        ui.point_at(at(rect.x + rect.width - 10.0));
        ui.simulate(iced_test::simulator::click());
        ui.point_at(middle);
        ui.simulate([Event::Mouse(mouse::Event::WheelScrolled {
            delta: mouse::ScrollDelta::Lines { x: 0.0, y: -1.0 },
        })]);
        let scrolls: Vec<_> = ui
            .into_messages()
            .filter_map(|m| match m {
                Message::Tabs(crate::ui::tabs::Message::Scroll(dx)) => Some(dx),
                _ => None,
            })
            .collect();
        assert_eq!(scrolls, [88.0, 88.0]);
        for dx in scrolls {
            let _ = app.update(Message::Tabs(crate::ui::tabs::Message::Scroll(dx)));
        }
        assert_eq!(app.tab_scroll_x, 176.0);
        assert_eq!(app.active_tab_index(), 0);

        let _ = app.update(Message::Tabs(crate::ui::tabs::Message::SelectNumbered(9)));
        assert_eq!(app.active_tab_index(), 19);
        let slots = crate::ui::tabs::drag_slots(&app);
        let (_, x, width) = slots[19];
        assert!(x >= rect.x && x + width <= rect.x + rect.width);
        let last = at(x + width / 2.0);
        let mut ui = iced_test::Simulator::with_size(
            iced::Settings::default(),
            app.window_size,
            view(&app, app.window_size.width),
        );
        ui.point_at(last);
        ui.simulate(iced_test::simulator::click());
        assert!(
            ui.into_messages()
                .any(|m| matches!(m, Message::Tabs(crate::ui::tabs::Message::Press(id)) if id == app.tab_slots[19].id))
        );

        let _ = app.update(Message::Tabs(crate::ui::tabs::Message::Press(
            app.tab_slots[19].id,
        )));
        let _ = app.update(Message::Tabs(crate::ui::tabs::Message::DragMove(last)));
        let _ = app.update(Message::Tabs(crate::ui::tabs::Message::DragMove(at(slots
            [17]
        .1 + width
            / 2.0))));
        let _ = app.update(Message::Tabs(crate::ui::tabs::Message::DragRelease));
        assert_eq!(app.active_tab_index(), 17);
        assert_eq!(app.tab_slots[17].title, "doc-20.pdf");
        let _ = app.update(Message::Tabs(crate::ui::tabs::Message::Scroll(-10000.0)));
        assert_eq!(app.tab_scroll_x, 0.0);
        let _ = app.update(Message::Tabs(crate::ui::tabs::Message::Select(
            app.tab_slots[17].id,
        )));
        assert!(app.tab_scroll_x > 0.0);
        let _ = app.update(Message::Tabs(crate::ui::tabs::Message::Close(
            app.tab_slots[17].id,
        )));
        let (_, selected_x, selected_width) =
            crate::ui::tabs::drag_slots(&app)[app.active_tab_index()];
        assert!(selected_x >= rect.x && selected_x + selected_width <= rect.x + rect.width);
        let _ = app.update(Message::WindowSize(Size::new(3840.0, 2160.0)));
        assert_eq!(app.tab_scroll_x, 0.0);
        assert_eq!(
            crate::ui::tabs::WindowsTabTrack::for_window(&app).max_offset(),
            0.0
        );
    }
}
