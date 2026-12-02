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
const MIN_LEFT_MULTI: f32 = 160.0;
const TAB_IDEAL_WIDTH: f32 = 140.0;

#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) struct WindowsChromePlan {
    pub left_width: f32,
    pub show_undo_redo: bool,
    pub center_level: CenterLevel,
    pub right_actions: usize,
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
    let tab_count = app.tab_entries().len();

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
        symmetric: false,
    }
}

fn plan_multi_tab(app: &App, avail: f32, tab_count: usize) -> WindowsChromePlan {
    let max_left = (avail * 0.52).max(ACTION_WIDTH);
    let desired_with_undo =
        (WIN_LEFT_LEADING + WIN_LEFT_UNDO_REDO + tab_count as f32 * TAB_IDEAL_WIDTH).min(max_left);
    let desired_no_undo = (WIN_LEFT_LEADING + tab_count as f32 * TAB_IDEAL_WIDTH).min(max_left);

    let full_center = center_capsule_width(app, CenterLevel::Full);
    let full_right = action_capsule_width(5);

    // Stage 1: Compress only the drag_space gaps (keep all icons & Undo/Redo).
    let budget_full = avail - full_center - full_right - MIN_GAP * 2.0;
    if budget_full >= desired_with_undo {
        return WindowsChromePlan {
            left_width: desired_with_undo.max(ACTION_WIDTH),
            show_undo_redo: true,
            center_level: CenterLevel::Full,
            right_actions: 5,
            symmetric: false,
        };
    }

    // Stage 2: Drop Undo/Redo first to give tabs an extra 67 px without touching center/right.
    if budget_full >= desired_no_undo {
        return WindowsChromePlan {
            left_width: desired_no_undo.max(ACTION_WIDTH),
            show_undo_redo: false,
            center_level: CenterLevel::Full,
            right_actions: 5,
            symmetric: false,
        };
    }

    // Stage 3: Collapse right action tools FIRST (keeping Min / Max / Close always)
    //          so the center reading/editing toolbar stays full as long as possible.
    let mut right_actions = 5usize;
    for kept in (0..=5).rev() {
        right_actions = kept;
        let rw = action_capsule_width(kept);
        let budget = avail - full_center - rw - MIN_GAP * 2.0;
        if budget >= desired_no_undo {
            return WindowsChromePlan {
                left_width: desired_no_undo.min(budget),
                show_undo_redo: false,
                center_level: CenterLevel::Full,
                right_actions,
                symmetric: false,
            };
        }
    }

    // Stage 4: Only after right actions are collapsed, progressively collapse center tools
    //          (keeping Sidebar + Annotate always).
    let rw = action_capsule_width(right_actions);
    let mut center_level = CenterLevel::Full;
    for level in CENTER_LEVELS {
        center_level = level;
        let cw = center_capsule_width(app, level);
        let budget = avail - cw - rw - MIN_GAP * 2.0;
        if budget >= desired_no_undo {
            return WindowsChromePlan {
                left_width: desired_no_undo.min(budget),
                show_undo_redo: false,
                center_level,
                right_actions,
                symmetric: false,
            };
        }
    }

    // Stage 5: All secondary icons collapsed; tabs smoothly shrink/scroll inside left_width.
    let cw = center_capsule_width(app, center_level);
    let left_width = (avail - cw - rw - MIN_GAP * 2.0)
        .min(max_left)
        .max(MIN_LEFT_MULTI.min((avail - cw - rw - MIN_GAP * 2.0).max(96.0)));
    WindowsChromePlan {
        left_width,
        show_undo_redo: false,
        center_level,
        right_actions,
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

    let left_capsule = if app.tab_entries().len() > 1 {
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
        action_capsule_limited(app, p.right_actions),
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

        // 3. Medium-tight window with 4 tabs: collapses right action tools FIRST while
        //    keeping the center reading/editing toolbar completely Full.
        app.tab_slots.push(TabSlot::demo("doc-4.pdf", false));
        let medium = plan(&app, 1320.0);
        assert!(!medium.show_undo_redo);
        assert!(medium.right_actions < 5);
        assert_eq!(medium.center_level, CenterLevel::Full);

        // 4. Narrow window with 4 tabs: right actions hit 0 (keeping Min/Max/Close)
        //    and center collapses progressively (always keeping Sidebar+Annotate).
        let narrow = plan(&app, 780.0);
        assert!(!narrow.show_undo_redo);
        assert_eq!(narrow.right_actions, 0);
        assert_ne!(narrow.center_level, CenterLevel::Full);
        assert!(narrow.left_width >= 96.0);
        let rect = tab_bar_rect(&app, 780.0);
        assert!(rect.width >= 48.0);
    }
}
