use iced::widget::text_editor;
use iced::{Point, Rectangle, Size, mouse};

use super::*;
use crate::annotation::bubble::{BubbleSide, BubbleTail};
use crate::annotation::geometry::VisPoint;
use crate::annotation::interaction::{PageHit, PointerMods, bubble_tail_info};
use crate::annotation::model::PRESET_COLORS;

fn page_rect() -> Rectangle {
    Rectangle::new(Point::new(100.0, 40.0), Size::new(600.0, 800.0))
}

fn hit_at(x: f32, y: f32) -> PageHit {
    make_page_hit(0, page_rect(), 0, Size::new(612.0, 792.0), Point::new(x, y))
}

#[test]
fn properties_popover_only_opens_for_tools_with_capabilities() {
    let mut state = AnnotationState::default();
    assert!(!state.should_show_properties());

    state.update(AnnotationMessage::ToggleMode);
    assert!(state.mode_open);
    assert_eq!(state.active_tool, ToolId::Select);
    assert!(!state.should_show_properties());

    state.update(AnnotationMessage::SelectTool(ToolId::Highlight));
    assert!(state.should_show_properties());

    state.update(AnnotationMessage::SelectTool(ToolId::Text));
    assert_eq!(state.active_tool, ToolId::Text);
    assert!(state.should_show_properties());

    state.update(AnnotationMessage::SelectTool(ToolId::Select));
    assert!(!state.should_show_properties());
}

#[test]
fn per_tool_styles_stay_independent() {
    let mut state = AnnotationState::default();
    state.update(AnnotationMessage::ToggleMode);
    state.update(AnnotationMessage::SelectTool(ToolId::Highlight));
    state.update(AnnotationMessage::SetColorFor {
        target: ColorTarget::Stroke,
        rgba: PRESET_COLORS[3],
    });
    state.update(AnnotationMessage::SetOpacity(0.55));

    state.update(AnnotationMessage::SelectTool(ToolId::Rect));
    assert_eq!(
        state.active_style().color,
        AnnotationStyle::default_shape().color
    );
    assert!((state.active_style().opacity - 1.0).abs() < 0.001);

    state.update(AnnotationMessage::SelectTool(ToolId::Highlight));
    assert_eq!(state.active_style().color, PRESET_COLORS[3]);
    assert!((state.active_style().opacity - 0.55).abs() < 0.001);
}

#[test]
fn organizer_suspend_and_restore_preserves_annotation_mode() {
    let mut state = AnnotationState::default();
    state.update(AnnotationMessage::ToggleMode);
    assert!(state.suspend_for_organizer());
    assert!(!state.mode_open);
    assert!(state.restore_from_organizer());
    assert!(state.mode_open);
}

#[test]
fn draw_select_alt_clone_undo_redo_and_smart_passthrough() {
    let mut state = AnnotationState::default();
    state.update(AnnotationMessage::ToggleMode);
    state.update(AnnotationMessage::SelectTool(ToolId::Rect));

    let h0 = hit_at(200.0, 140.0);
    assert!(state.pointer_down(h0, false).consumed);
    let h1 = hit_at(400.0, 340.0);
    state.pointer_drag(h1.point_vis, h1.transform, PointerMods::default());
    assert!(state.pointer_up().recorded_edit);
    assert_eq!(state.total_count(), 1);
    assert!(state.can_undo());

    // Switch to Select: clicking inside unfilled rect passes through (1B Smart Select).
    state.update(AnnotationMessage::SelectTool(ToolId::Select));
    assert!(!state.pointer_down(hit_at(300.0, 240.0), false).consumed);
    assert!(state.selected().is_none());

    // Clicking on left edge selects it and opens property popover.
    assert!(state.pointer_down(hit_at(200.0, 240.0), false).consumed);
    assert!(state.selected().is_some());
    assert!(state.should_show_properties());

    // Alt-drag duplicates the annotation.
    let drag_to = hit_at(260.0, 240.0);
    state.pointer_drag(
        drag_to.point_vis,
        drag_to.transform,
        PointerMods {
            shift: false,
            alt: true,
            space: false,
        },
    );
    assert!(state.pointer_up().recorded_edit);
    assert_eq!(state.total_count(), 2);

    // Undo removes the Alt-clone, leaving the original intact; Redo restores it.
    assert!(state.undo());
    assert_eq!(state.total_count(), 1);
    assert!(state.redo());
    assert_eq!(state.total_count(), 2);

    // Delete removes the selected duplicate, and Undo brings it back!
    assert!(state.delete_selected());
    assert_eq!(state.total_count(), 1);
    assert!(state.undo());
    assert_eq!(state.total_count(), 2);
}

#[test]
fn freehand_and_point_area_text_workflow_with_type_widget_toggle() {
    use std::sync::Arc;

    let mut state = AnnotationState::default();
    state.update(AnnotationMessage::ToggleMode);

    // 1. Freehand pen draw + undo.
    state.update(AnnotationMessage::SelectTool(ToolId::Freehand));
    assert!(state.pointer_down(hit_at(180.0, 180.0), false).consumed);
    for step in 1..=5 {
        let h = hit_at(180.0 + step as f32 * 12.0, 180.0 + step as f32 * 8.0);
        state.pointer_drag(h.point_vis, h.transform, PointerMods::default());
    }
    assert!(state.pointer_up().recorded_edit);
    assert_eq!(state.total_count(), 1);

    // 2. Point Type: short click-release opens inline multiline editor.
    state.update(AnnotationMessage::SelectTool(ToolId::Text));
    let down = state.pointer_down(hit_at(260.0, 260.0), false);
    assert!(down.consumed && !down.focus_text_input);
    let up = state.pointer_up();
    assert!(!up.recorded_edit && up.focus_text_input);
    assert!(state.is_text_editing());
    assert_eq!(state.active_text_edit().unwrap().kind, TextKind::Point);

    state.update(AnnotationMessage::TextEditAction(
        text_editor::Action::Edit(text_editor::Edit::Paste(Arc::new(
            "你好 Folio Flow\n第二行".to_string(),
        ))),
    ));
    let eff = state.update(AnnotationMessage::TextEditSubmit);
    assert!(eff.recorded_edit && eff.focus_document);
    assert!(!state.is_text_editing());
    assert_eq!(state.total_count(), 2);
    assert!(state.selected().is_none());

    // 3. Click to select the text box, then double-click Type Widget to convert Point -> Area -> Point.
    let ann = state.page_annotations(0).unwrap()[1].clone();
    let tf = PageTransform::new(page_rect(), 0);
    let page_pts = Size::new(612.0, 792.0);
    let text_center = tf.vis_to_screen(ann.visual_bounds(tf, page_pts).center());
    assert!(
        state
            .pointer_down(hit_at(text_center.x, text_center.y), false)
            .consumed
    );
    let _ = state.pointer_up();
    assert_eq!(state.selected(), Some((0, ann.id)));
    let (widget_vis, is_area) =
        crate::annotation::interaction::type_widget_info(&ann, tf, page_pts).unwrap();
    assert!(!is_area);
    let widget_screen = tf.vis_to_screen(widget_vis);
    let single = state.pointer_down(hit_at(widget_screen.x, widget_screen.y), false);
    assert!(single.consumed && !single.recorded_edit);
    let dbl = state.pointer_down(hit_at(widget_screen.x, widget_screen.y), true);
    assert!(dbl.consumed && dbl.recorded_edit);
    assert!(matches!(
        state.selected_annotation().unwrap().shape,
        Shape::Text {
            kind: TextKind::Area { .. },
            ..
        }
    ));

    // 4. Area Type: drag >= AREA_TEXT_DRAG_PX creates a fixed-width wrapping frame.
    assert!(state.pointer_down(hit_at(200.0, 420.0), false).consumed);
    let h_end = hit_at(440.0, 520.0);
    state.pointer_drag(h_end.point_vis, h_end.transform, PointerMods::default());
    assert!(state.area_text_preview_on(0).is_some());
    let up_area = state.pointer_up();
    assert!(up_area.focus_text_input);
    assert!(matches!(
        state.active_text_edit().unwrap().kind,
        TextKind::Area { .. }
    ));
    state.update(AnnotationMessage::TextEditAction(
        text_editor::Action::Edit(text_editor::Edit::Paste(Arc::new(
            "这是一段很长的区域文本批注".to_string(),
        ))),
    ));
    let orig_font = state.active_text_edit().unwrap().style.font_size;
    assert!(
        state
            .update(AnnotationMessage::TextEditSubmit)
            .recorded_edit
    );
    assert_eq!(state.total_count(), 3);
    assert!(state.selected().is_none());

    // Staying on ToolId::Text: select the Area Type box, then resize via its right-middle handle.
    assert_eq!(state.active_tool, ToolId::Text);
    let area_ann = state.page_annotations(0).unwrap()[2].clone();
    let area_bounds = area_ann.visual_bounds(tf, page_pts);
    let area_center = tf.vis_to_screen(area_bounds.center());
    assert!(
        state
            .pointer_down(hit_at(area_center.x, area_center.y), false)
            .consumed
    );
    let _ = state.pointer_up();
    assert_eq!(state.selected(), Some((0, area_ann.id)));
    let e_handle = tf.vis_to_screen(VisPoint::new(area_bounds.x1, area_bounds.center().y));
    assert!(
        state
            .pointer_down(hit_at(e_handle.x, e_handle.y), false)
            .consumed
    );
    let dragged = hit_at(e_handle.x + 80.0, e_handle.y);
    state.pointer_drag(dragged.point_vis, dragged.transform, PointerMods::default());
    assert!(state.pointer_up().recorded_edit);
    let resized = state.selected_annotation().unwrap().clone();
    assert!((resized.style.font_size - orig_font).abs() < 0.001);
    assert!(resized.visual_bounds(tf, page_pts).width() > area_bounds.width());

    // Still on ToolId::Text: dragging the text body repositions it; clicking without
    // dragging reopens inline editing.
    let resized_bounds = resized.visual_bounds(tf, page_pts);
    let center = tf.vis_to_screen(resized_bounds.center());
    assert_eq!(
        state.hover_cursor(Some(hit_at(center.x, center.y))),
        Some(mouse::Interaction::Grab)
    );
    assert!(
        state
            .pointer_down(hit_at(center.x, center.y), false)
            .consumed
    );
    let moved_to = hit_at(center.x + 40.0, center.y + 30.0);
    state.pointer_drag(
        moved_to.point_vis,
        moved_to.transform,
        PointerMods::default(),
    );
    assert!(state.pointer_up().recorded_edit);
    let moved_bounds = state
        .selected_annotation()
        .unwrap()
        .visual_bounds(tf, page_pts);
    assert!(moved_bounds.x0 > resized_bounds.x0);
    assert!(moved_bounds.y0 > resized_bounds.y0);

    let moved_center = tf.vis_to_screen(moved_bounds.center());
    assert!(
        state
            .pointer_down(hit_at(moved_center.x, moved_center.y), false)
            .consumed
    );
    assert!(state.pointer_up().focus_text_input);
    assert!(state.is_text_editing());
    assert!(!state.commit_text_edit()); // unchanged text records no extra undo step

    // Undo reverses move, then resize, then creation cleanly.
    assert!(state.undo());
    assert!(state.undo());
    assert!(state.undo());
    assert_eq!(state.total_count(), 2);
}

#[test]
fn escape_cancels_in_flight_drag_cleanly() {
    let mut state = AnnotationState::default();
    state.update(AnnotationMessage::ToggleMode);
    state.update(AnnotationMessage::SelectTool(ToolId::Arrow));

    assert!(state.pointer_down(hit_at(180.0, 180.0), false).consumed);
    let h1 = hit_at(380.0, 280.0);
    state.pointer_drag(h1.point_vis, h1.transform, PointerMods::default());
    assert!(state.preview_on(0).is_some());

    assert!(state.cancel_drag());
    assert!(!state.is_dragging());
    assert_eq!(state.total_count(), 0);
}

#[test]
fn text_highlight_commits_quads_and_stays_anchored_when_selected() {
    let mut state = AnnotationState::default();
    state.update(AnnotationMessage::ToggleMode);
    state.update(AnnotationMessage::SelectTool(ToolId::Highlight));

    let quads = vec![(NormPoint::new(0.2, 0.2), NormPoint::new(0.7, 0.24))];
    state.begin_text_highlight(Point::new(220.0, 200.0), Granularity::Char, vec![]);
    state.update_text_highlight(vec![(0, quads)]);
    assert!(state.preview_on(0).is_some());
    assert!(state.pointer_up().recorded_edit);
    assert_eq!(state.total_count(), 1);
    assert!(state.selected().is_none());

    // Clicking inside the highlight with Select selects it without starting a Move drag.
    state.update(AnnotationMessage::SelectTool(ToolId::Select));
    assert!(state.pointer_down(hit_at(370.0, 216.0), false).consumed);
    assert!(state.selected().is_some());
    assert!(!state.is_dragging());

    // Recoloring in Select mode updates the highlight live and records Undo.
    let eff = state.update(AnnotationMessage::SetColorFor {
        target: ColorTarget::Stroke,
        rgba: PRESET_COLORS[3],
    });
    assert!(eff.recorded_edit);
    assert_eq!(
        state.selected_annotation().unwrap().style.color,
        PRESET_COLORS[3]
    );
}

#[test]
fn bubble_click_create_tail_drag_resize_and_undo_work_in_bubble_tool() {
    use std::sync::Arc;

    let mut state = AnnotationState::default();
    state.update(AnnotationMessage::ToggleMode);
    state.update(AnnotationMessage::SelectTool(ToolId::Bubble));
    assert!(state.should_show_properties());

    // 1. Click on page -> opens live auto-sized bubble pointing at click coordinate.
    let click = hit_at(380.0, 320.0);
    assert!(state.pointer_down(click, false).consumed);
    assert!(state.pointer_up().focus_text_input);
    assert!(state.is_text_editing());

    state.update(AnnotationMessage::TextEditAction(
        text_editor::Action::Edit(text_editor::Edit::Paste(Arc::new(
            "Change of airport [IST] > [SAW] [[1d 2h]]".to_string(),
        ))),
    ));
    let eff = state.update(AnnotationMessage::TextEditSubmit);
    assert!(eff.recorded_edit);
    assert_eq!(state.total_count(), 1);
    assert!(state.selected().is_none());

    let tf = PageTransform::new(page_rect(), 0);
    let page_pts = Size::new(612.0, 792.0);
    let ann = state.page_annotations(0).unwrap()[0].clone();
    let (body, tip_vis, _) = bubble_tail_info(&ann, tf, page_pts).unwrap();
    let tip_screen = tf.vis_to_screen(tip_vis);
    // Tail tip stays pinned right at the clicked point!
    assert!((tip_screen.x - 380.0).abs() < 2.0);
    assert!((tip_screen.y - 320.0).abs() < 2.0);

    // Click bubble body to select it before dragging tail/resize handles.
    let body_center = Point::new(body.x + body.width * 0.5, body.y + body.height * 0.5);
    assert!(
        state
            .pointer_down(hit_at(body_center.x, body_center.y), false)
            .consumed
    );
    let _ = state.pointer_up();
    assert_eq!(state.selected(), Some((0, ann.id)));

    // 2. Drag tail diamond handle from bottom to top edge (staying on Bubble tool!).
    assert!(
        state
            .pointer_down(hit_at(tip_screen.x, tip_screen.y), false)
            .consumed
    );
    let top_target = hit_at(body.x + body.width * 0.5, body.y - 30.0);
    state.pointer_drag(
        top_target.point_vis,
        top_target.transform,
        PointerMods::default(),
    );
    assert!(state.pointer_up().recorded_edit);
    match state.selected_annotation().unwrap().shape {
        Shape::Bubble { tail, .. } => {
            assert_eq!(tail.side, BubbleSide::Top);
            assert!((tail.offset - 0.5).abs() < 0.05);
        }
        _ => panic!("expected bubble"),
    }

    // 3. Drag right-middle handle on Auto bubble -> smoothly upgrades to Fixed wrapping card.
    let b2 = state
        .selected_annotation()
        .unwrap()
        .visual_bounds(tf, page_pts);
    let east = tf.vis_to_screen(VisPoint::new(b2.x1, b2.center().y));
    assert!(state.pointer_down(hit_at(east.x, east.y), false).consumed);
    let narrower = hit_at(east.x - 90.0, east.y);
    state.pointer_drag(
        narrower.point_vis,
        narrower.transform,
        PointerMods::default(),
    );
    assert!(state.pointer_up().recorded_edit);
    assert!(matches!(
        state.selected_annotation().unwrap().shape,
        Shape::Bubble {
            kind: TextKind::Area { .. },
            ..
        }
    ));

    // Undo reverts resize back to Auto, then tail flip back to Bottom, then removes bubble.
    assert!(state.undo());
    assert!(matches!(
        state.selected_annotation().unwrap().shape,
        Shape::Bubble {
            kind: TextKind::Point,
            ..
        }
    ));
    assert!(state.undo());
    assert!(matches!(
        state.selected_annotation().unwrap().shape,
        Shape::Bubble {
            tail: BubbleTail {
                side: BubbleSide::Bottom,
                ..
            },
            ..
        }
    ));
    assert!(state.undo());
    assert_eq!(state.total_count(), 0);
}

#[test]
fn filled_shapes_allow_zero_stroke_and_restore_minimum_when_fill_disabled() {
    let mut state = AnnotationState::default();
    state.update(AnnotationMessage::ToggleMode);

    // Rect without fill: stroke cannot drop below 1.0.
    state.update(AnnotationMessage::SelectTool(ToolId::Rect));
    state.update(AnnotationMessage::SetStrokeWidth(0.0));
    assert!((state.active_style().stroke_width - 1.0).abs() < 1e-6);

    // Enable fill: stroke can be set to 0.0 (fill-only, no border).
    state.update(AnnotationMessage::ToggleFill(true));
    state.update(AnnotationMessage::SetStrokeWidth(0.0));
    assert!((state.active_style().stroke_width - 0.0).abs() < 1e-6);

    // Disable fill: stroke automatically restores to minimum 1.0 so shape stays visible.
    state.update(AnnotationMessage::ToggleFill(false));
    assert!((state.active_style().stroke_width - 1.0).abs() < 1e-6);

    // Line / Arrow have no fill capability: stroke always stays >= 1.0.
    state.update(AnnotationMessage::SelectTool(ToolId::Line));
    state.update(AnnotationMessage::SetStrokeWidth(0.0));
    assert!((state.active_style().stroke_width - 1.0).abs() < 1e-6);
}

#[test]
fn continuous_slider_drags_and_arrow_nudges_coalesce_cleanly() {
    let mut state = AnnotationState::default();
    state.update(AnnotationMessage::ToggleMode);
    state.update(AnnotationMessage::SelectTool(ToolId::Rect));

    let h0 = hit_at(200.0, 140.0);
    assert!(state.pointer_down(h0, false).consumed);
    let h1 = hit_at(380.0, 300.0);
    state.pointer_drag(h1.point_vis, h1.transform, PointerMods::default());
    assert!(state.pointer_up().recorded_edit);
    assert!(state.selected().is_none());

    // Manually select the drawn rectangle before adjusting sliders and nudging.
    state.update(AnnotationMessage::SelectTool(ToolId::Select));
    assert!(state.pointer_down(hit_at(200.0, 200.0), false).consumed);
    let _ = state.pointer_up();
    let initial = state.selected_annotation().unwrap().clone();

    // Dragging StrokeWidth slider through multiple intermediate ticks records exactly ONE undo step!
    let mut recorded_count = 0usize;
    for w in [3.0, 4.5, 6.0, 8.0, 10.0, 12.0] {
        if state
            .update(AnnotationMessage::SetStrokeWidth(w))
            .recorded_edit
        {
            recorded_count += 1;
        }
    }
    assert_eq!(recorded_count, 1);
    assert!((state.selected_annotation().unwrap().style.stroke_width - 12.0).abs() < 1e-6);

    // Dragging CornerRadius slider immediately after starts its own single coalesced step.
    let mut radius_recorded = 0usize;
    for r in [4.0, 10.0, 18.0, 24.0] {
        if state
            .update(AnnotationMessage::SetCornerRadius(r))
            .recorded_edit
        {
            radius_recorded += 1;
        }
    }
    assert_eq!(radius_recorded, 1);
    assert!((state.selected_annotation().unwrap().style.corner_radius - 24.0).abs() < 1e-6);

    // Rapid arrow-key nudges coalesce into a single undo step.
    let tf = PageTransform::new(page_rect(), 0);
    let mut nudge_recorded = 0usize;
    for _ in 0..8 {
        if state.nudge_selected(tf, 2.0, 1.0) {
            nudge_recorded += 1;
        }
    }
    assert_eq!(nudge_recorded, 1);

    // Three Undos revert: (1) all 8 nudges, (2) all 4 radius ticks, (3) all 6 stroke ticks!
    assert!(state.undo());
    let after_nudge_undo = state.selected_annotation().unwrap().clone();
    assert_eq!(after_nudge_undo.shape, initial.shape);
    assert!((after_nudge_undo.style.corner_radius - 24.0).abs() < 1e-6);

    assert!(state.undo());
    assert!(
        (state.selected_annotation().unwrap().style.corner_radius - initial.style.corner_radius)
            .abs()
            < 1e-6
    );
    assert!((state.selected_annotation().unwrap().style.stroke_width - 12.0).abs() < 1e-6);

    assert!(state.undo());
    assert_eq!(state.selected_annotation().unwrap(), &initial);
}

#[test]
fn command_modifier_temporarily_switches_tools_to_select_and_maps_vectorcraft_cursors() {
    use crate::app::native_window::CustomCursor;
    use iced::keyboard;

    let mut state = AnnotationState::default();
    state.update(AnnotationMessage::ToggleMode);

    // Draw a rectangle first so we have a movable object on the page.
    state.update(AnnotationMessage::SelectTool(ToolId::Rect));
    let rect_tl = hit_at(200.0, 180.0);
    assert!(state.pointer_down(rect_tl, false).consumed);
    let rect_br = hit_at(360.0, 300.0);
    state.pointer_drag(rect_br.point_vis, rect_br.transform, PointerMods::default());
    assert!(state.pointer_up().recorded_edit);
    assert!(state.selected().is_none());
    let rect_ann = state.page_annotations(0).unwrap()[0].clone();
    let rect_id = rect_ann.id;
    let orig_shape = rect_ann.shape;

    // Switch to Freehand: resting cursor is VectorCraft `PencilNew`; Shift gives `PencilStraight`.
    state.update(AnnotationMessage::SelectTool(ToolId::Freehand));
    let empty_hit = hit_at(500.0, 480.0);
    // Left edge midpoint (200, 240) is `Handle::Left`; pick (200, 210) on the plain edge.
    let edge_hit = hit_at(200.0, 210.0);
    assert_eq!(
        state
            .hover_cursor_with_mods(Some(empty_hit), keyboard::Modifiers::default())
            .map(|c| c.custom),
        Some(CustomCursor::PencilNew)
    );
    assert_eq!(
        state
            .hover_cursor_with_mods(Some(empty_hit), keyboard::Modifiers::SHIFT)
            .map(|c| c.custom),
        Some(CustomCursor::PencilStraight)
    );

    // Holding Ctrl/Cmd lends Select without changing `active_tool` or property popover descriptor.
    assert_eq!(state.effective_tool(true), ToolId::Select);
    assert_eq!(state.active_tool, ToolId::Freehand);
    assert_eq!(
        state.property_descriptor().map(|d| d.id),
        Some(ToolId::Freehand)
    );
    assert_eq!(
        state
            .hover_cursor_with_mods(Some(empty_hit), keyboard::Modifiers::COMMAND)
            .map(|c| c.custom),
        Some(CustomCursor::SelectionArrow)
    );
    assert_eq!(
        state
            .hover_cursor_with_mods(Some(edge_hit), keyboard::Modifiers::COMMAND)
            .map(|c| c.custom),
        Some(CustomCursor::SelectionMove)
    );
    assert_eq!(
        state
            .hover_cursor_with_mods(
                Some(edge_hit),
                keyboard::Modifiers::COMMAND | keyboard::Modifiers::ALT
            )
            .map(|c| c.custom),
        Some(CustomCursor::SelectionCopy)
    );

    // Clicking & dragging the rectangle edge while holding Ctrl/Cmd moves it (and continues
    // cleanly even if Ctrl/Cmd is released mid-drag), then returns to Freehand on release!
    assert!(
        state
            .pointer_down_with_select(edge_hit, false, true)
            .consumed
    );
    assert_eq!(state.selected(), Some((0, rect_id)));
    assert!(state.is_dragging());
    let moved_hit = hit_at(260.0, 270.0);
    state.pointer_drag(
        moved_hit.point_vis,
        moved_hit.transform,
        PointerMods::default(),
    );
    assert_eq!(
        state
            .hover_cursor_with_mods(Some(moved_hit), keyboard::Modifiers::ALT)
            .map(|c| c.custom),
        Some(CustomCursor::SelectionCopy)
    );
    assert!(state.pointer_up().recorded_edit);
    assert_ne!(state.selected_annotation().unwrap().shape, orig_shape);
    assert_eq!(state.active_tool, ToolId::Freehand);

    // Bubble tool shows `BubbleCrosshair`, Rect/Line/Arrow/Ellipse show `OpenCrosshair`,
    // and Highlight also lends Select when Ctrl/Cmd is held.
    state.update(AnnotationMessage::SelectTool(ToolId::Bubble));
    assert_eq!(
        state
            .hover_cursor_with_mods(Some(empty_hit), keyboard::Modifiers::default())
            .map(|c| c.custom),
        Some(CustomCursor::BubbleCrosshair)
    );
    state.update(AnnotationMessage::SelectTool(ToolId::Rect));
    assert_eq!(
        state
            .hover_cursor_with_mods(Some(empty_hit), keyboard::Modifiers::default())
            .map(|c| c.custom),
        Some(CustomCursor::OpenCrosshair)
    );
    state.update(AnnotationMessage::SelectTool(ToolId::Highlight));
    assert_eq!(state.effective_tool(true), ToolId::Select);

    // During inline text editing, Ctrl/Cmd does NOT hijack into Select (so Ctrl+C/V/A work).
    state.update(AnnotationMessage::SelectTool(ToolId::Text));
    assert!(state.pointer_down(empty_hit, false).consumed);
    assert!(state.pointer_up().focus_text_input);
    assert!(state.is_text_editing());
    assert_eq!(state.effective_tool(true), ToolId::Text);
}

#[test]
fn moving_and_alt_cloning_annotations_across_pages_preserves_geometry_undo_and_clamps_offpage() {
    let mut state = AnnotationState::default();
    state.update(AnnotationMessage::ToggleMode);

    let p0_rect = Rectangle::new(Point::new(100.0, 50.0), Size::new(600.0, 800.0));
    let p0_size = Size::new(612.0, 792.0);
    let tf0 = PageTransform::new(p0_rect, 0);

    // Page 1 sits below Page 0 with a different aspect ratio and 90° clockwise rotation.
    let p1_rect = Rectangle::new(Point::new(80.0, 864.0), Size::new(640.0, 480.0));
    let p1_size = Size::new(792.0, 612.0);
    let tf1 = PageTransform::new(p1_rect, 1);

    // Draw a 100×80 screen-pixel rectangle on Page 0 at screen (200..300, 150..230).
    state.update(AnnotationMessage::SelectTool(ToolId::Rect));
    let start = make_page_hit(0, p0_rect, 0, p0_size, Point::new(200.0, 150.0));
    assert!(state.pointer_down(start, false).consumed);
    state.pointer_drag_with_target(
        Point::new(300.0, 230.0),
        tf0,
        Some((0, tf0, p0_size)),
        PointerMods::default(),
    );
    assert!(state.pointer_up().recorded_edit);
    assert!(state.selected().is_none());
    let rect_id = state.page_annotations(0).unwrap()[0].id;

    // 1. Move the rectangle from Page 0 down onto Page 1 (dx = +40, dy = +800 px -> screen (240..340, 950..1030)).
    state.update(AnnotationMessage::SelectTool(ToolId::Select));
    let grab = make_page_hit(0, p0_rect, 0, p0_size, Point::new(200.0, 170.0));
    assert!(state.pointer_down(grab, false).consumed);
    state.pointer_drag_with_target(
        Point::new(240.0, 970.0),
        tf0,
        Some((1, tf1, p1_size)),
        PointerMods::default(),
    );
    assert_eq!(state.selected(), Some((1, rect_id)));
    assert!(state.page_annotations(0).unwrap_or_default().is_empty());
    assert_eq!(state.page_annotations(1).unwrap().len(), 1);
    assert!(state.pointer_up().recorded_edit);

    // Verify exact screen-pixel position & dimensions preserved across different page size & rotation!
    let moved_ann = state.selected_annotation().unwrap();
    let moved_bounds = moved_ann.visual_bounds(tf1, p1_size);
    let moved_tl = tf1.vis_to_screen(VisPoint::new(moved_bounds.x0, moved_bounds.y0));
    let moved_br = tf1.vis_to_screen(VisPoint::new(moved_bounds.x1, moved_bounds.y1));
    assert!((moved_tl.x - 240.0).abs() < 0.5, "tl={moved_tl:?}");
    assert!((moved_tl.y - 950.0).abs() < 0.5, "tl={moved_tl:?}");
    assert!((moved_br.x - 340.0).abs() < 0.5, "br={moved_br:?}");
    assert!((moved_br.y - 1030.0).abs() < 0.5, "br={moved_br:?}");

    // Single Undo returns it cleanly to Page 0; Redo moves it back to Page 1.
    assert!(state.undo());
    assert_eq!(state.selected(), Some((0, rect_id)));
    assert_eq!(state.page_annotations(0).unwrap().len(), 1);
    assert!(state.page_annotations(1).unwrap_or_default().is_empty());
    assert!(state.redo());
    assert_eq!(state.selected(), Some((1, rect_id)));
    assert!(state.page_annotations(0).unwrap_or_default().is_empty());
    assert_eq!(state.page_annotations(1).unwrap().len(), 1);

    // 2. Escape mid cross-page move reverts back to Page 1 and leaves Page 0 empty.
    let grab_p1 = make_page_hit(1, p1_rect, 1, p1_size, Point::new(240.0, 970.0));
    assert!(state.pointer_down(grab_p1, false).consumed);
    state.pointer_drag_with_target(
        Point::new(220.0, 200.0),
        tf1,
        Some((0, tf0, p0_size)),
        PointerMods::default(),
    );
    assert_eq!(state.selected(), Some((0, rect_id)));
    assert!(state.cancel_drag());
    assert_eq!(state.selected(), Some((1, rect_id)));
    assert!(state.page_annotations(0).unwrap_or_default().is_empty());
    assert_eq!(state.page_annotations(1).unwrap().len(), 1);

    // 3. Alt-clone across pages from Page 1 back onto Page 0 keeps original on Page 1.
    assert!(state.pointer_down(grab_p1, false).consumed);
    state.pointer_drag_with_target(
        Point::new(260.0, 300.0),
        tf1,
        Some((0, tf0, p0_size)),
        PointerMods {
            alt: true,
            ..PointerMods::default()
        },
    );
    let cloned_id = state.selected().unwrap().1;
    assert_ne!(cloned_id, rect_id);
    assert_eq!(state.selected(), Some((0, cloned_id)));
    assert_eq!(state.page_annotations(1).unwrap().len(), 1);
    assert_eq!(state.page_annotations(0).unwrap().len(), 1);
    assert!(state.pointer_up().recorded_edit);

    // Undo removes only the clone on Page 0; original on Page 1 stays intact.
    assert!(state.undo());
    assert!(state.page_annotations(0).unwrap_or_default().is_empty());
    assert_eq!(state.page_annotations(1).unwrap().len(), 1);

    // 4. Dragging completely off into the dark outer margin clamps back onto Page 1 on release.
    assert!(state.pointer_down(grab_p1, false).consumed);
    state.pointer_drag_with_target(Point::new(-500.0, 990.0), tf1, None, PointerMods::default());
    assert!(state.pointer_up().recorded_edit);
    let clamped_bounds = state
        .selected_annotation()
        .unwrap()
        .visual_bounds(tf1, p1_size);
    assert!(
        clamped_bounds.x1 > 0.0 && clamped_bounds.x0 < tf1.aspect(),
        "clamped bounds must remain visible on page: {clamped_bounds:?}"
    );
}

#[test]
fn double_click_active_tool_toggles_properties_across_tools_and_resets_on_exit() {
    let mut state = AnnotationState::default();
    state.update(AnnotationMessage::ToggleMode);

    // Select Freehand -> properties popover is open by default.
    state.update(AnnotationMessage::RailToolClicked(ToolId::Freehand));
    assert!(state.should_show_properties());
    assert!(!state.properties_collapsed);

    // Second rapid click on active Freehand collapses properties popover.
    state.update(AnnotationMessage::RailToolClicked(ToolId::Freehand));
    assert!(state.properties_collapsed);
    assert!(!state.should_show_properties());

    // Switching to Rect keeps properties collapsed across tools.
    state.update(AnnotationMessage::RailToolClicked(ToolId::Rect));
    assert_eq!(state.active_tool, ToolId::Rect);
    assert!(state.properties_collapsed);
    assert!(!state.should_show_properties());

    // Double-clicking Rect expands Rect's properties popover (and syncs to other tools).
    state.update(AnnotationMessage::RailToolClicked(ToolId::Rect));
    assert!(!state.properties_collapsed);
    assert!(state.should_show_properties());

    // Collapse again on Rect, then exit and re-enter annotation mode -> resets to default expanded.
    state.update(AnnotationMessage::RailToolClicked(ToolId::Rect));
    state.update(AnnotationMessage::RailToolClicked(ToolId::Rect));
    assert!(state.properties_collapsed);
    state.update(AnnotationMessage::ToggleMode); // exit
    assert!(!state.mode_open);
    state.update(AnnotationMessage::ToggleMode); // re-enter
    assert!(state.mode_open);
    assert!(!state.properties_collapsed);
    assert!(state.should_show_properties());
}

#[test]
fn scale_tool_scales_stroke_corner_radius_font_size_and_arrow_with_undo() {
    let mut state = AnnotationState::default();
    state.update(AnnotationMessage::ToggleMode);
    let tf = PageTransform::new(page_rect(), 0);
    let page_pts = Size::new(612.0, 792.0);

    // 1. Draw a rounded Rect (stroke_width = 4.0, corner_radius = 10.0) from (100,100) to (200,200).
    state.update(AnnotationMessage::SelectTool(ToolId::Rect));
    state.update(AnnotationMessage::SetStrokeWidth(4.0));
    state.update(AnnotationMessage::SetCornerRadius(10.0));
    assert!(state.pointer_down(hit_at(100.0, 100.0), false).consumed);
    let h_br = hit_at(200.0, 200.0);
    state.pointer_drag(h_br.point_vis, h_br.transform, PointerMods::default());
    assert!(state.pointer_up().recorded_edit);

    // Select it with Scale tool and drag BottomRight handle to (300, 300) -> 2x scale.
    state.update(AnnotationMessage::SelectTool(ToolId::Scale));
    assert!(state.pointer_down(hit_at(100.0, 100.0), false).consumed);
    let _ = state.pointer_up();
    assert!(state.selected().is_some());

    assert!(state.pointer_down(hit_at(200.0, 200.0), false).consumed);
    let h_2x = hit_at(300.0, 300.0);
    state.pointer_drag(h_2x.point_vis, h_2x.transform, PointerMods::default());
    assert!(state.pointer_up().recorded_edit);
    let scaled_rect = state.selected_annotation().unwrap().clone();
    assert!(
        (scaled_rect.style.stroke_width - 8.0).abs() < 0.05,
        "expected stroke_width ~8.0, got {}",
        scaled_rect.style.stroke_width
    );
    assert!(
        (scaled_rect.style.corner_radius - 20.0).abs() < 0.1,
        "expected corner_radius ~20.0, got {}",
        scaled_rect.style.corner_radius
    );

    // Undo restores original stroke_width and corner_radius.
    assert!(state.undo());
    let restored_rect = state.selected_annotation().unwrap().clone();
    assert!((restored_rect.style.stroke_width - 4.0).abs() < 0.05);
    assert!((restored_rect.style.corner_radius - 10.0).abs() < 0.1);

    // 2. Create Point Text ("Hello", font_size = 18.0); Scale tool exposes 8 handles and scales font_size.
    state.update(AnnotationMessage::SelectTool(ToolId::Text));
    assert!(state.pointer_down(hit_at(100.0, 350.0), false).consumed);
    let _ = state.pointer_up();
    state.update(AnnotationMessage::TextEditAction(
        iced::widget::text_editor::Action::Edit(iced::widget::text_editor::Edit::Insert('H')),
    ));
    state.update(AnnotationMessage::TextEditAction(
        iced::widget::text_editor::Action::Edit(iced::widget::text_editor::Edit::Insert('i')),
    ));
    assert!(
        state
            .update(AnnotationMessage::TextEditSubmit)
            .recorded_edit
    );

    let text_ann = state.page_annotations(0).unwrap()[1].clone();
    let orig_font = text_ann.style.font_size;
    let text_bounds = text_ann.visual_bounds(tf, page_pts);
    let text_center = tf.vis_to_screen(text_bounds.center());
    let text_br = tf.vis_to_screen(VisPoint::new(text_bounds.x1, text_bounds.y1));
    let text_tl = tf.vis_to_screen(VisPoint::new(text_bounds.x0, text_bounds.y0));

    state.update(AnnotationMessage::SelectTool(ToolId::Scale));
    assert!(
        state
            .pointer_down(hit_at(text_center.x, text_center.y), false)
            .consumed
    );
    let _ = state.pointer_up();
    assert_eq!(state.selected(), Some((0, text_ann.id)));

    // Drag BottomRight handle to 2x size -> font_size doubles while remaining TextKind::Point.
    let target_2x = Point::new(
        text_tl.x + (text_br.x - text_tl.x) * 2.0,
        text_tl.y + (text_br.y - text_tl.y) * 2.0,
    );
    assert!(
        state
            .pointer_down(hit_at(text_br.x, text_br.y), false)
            .consumed
    );
    let h_text_2x = hit_at(target_2x.x, target_2x.y);
    state.pointer_drag(
        h_text_2x.point_vis,
        h_text_2x.transform,
        PointerMods::default(),
    );
    assert!(state.pointer_up().recorded_edit);
    let scaled_text = state.selected_annotation().unwrap().clone();
    assert!(matches!(
        scaled_text.shape,
        Shape::Text {
            kind: TextKind::Point,
            ..
        }
    ));
    assert!(
        (scaled_text.style.font_size - orig_font * 2.0).abs() < 0.2,
        "expected font_size ~{}, got {}",
        orig_font * 2.0,
        scaled_text.style.font_size
    );

    // 3. Draw an Arrow (stroke_width = 3.0) from (100, 500) to (200, 500);
    //    dragging end to (300, 500) in Scale mode doubles stroke_width to 6.0.
    state.update(AnnotationMessage::SelectTool(ToolId::Arrow));
    state.update(AnnotationMessage::SetStrokeWidth(3.0));
    assert!(state.pointer_down(hit_at(100.0, 500.0), false).consumed);
    let h_arrow_end = hit_at(200.0, 500.0);
    state.pointer_drag(
        h_arrow_end.point_vis,
        h_arrow_end.transform,
        PointerMods::default(),
    );
    assert!(state.pointer_up().recorded_edit);

    state.update(AnnotationMessage::SelectTool(ToolId::Scale));
    assert!(state.pointer_down(hit_at(150.0, 500.0), false).consumed);
    let _ = state.pointer_up();
    assert!(state.pointer_down(hit_at(200.0, 500.0), false).consumed);
    let h_arrow_2x = hit_at(300.0, 500.0);
    state.pointer_drag(
        h_arrow_2x.point_vis,
        h_arrow_2x.transform,
        PointerMods::default(),
    );
    assert!(state.pointer_up().recorded_edit);
    let scaled_arrow = state.selected_annotation().unwrap().clone();
    assert!(
        (scaled_arrow.style.stroke_width - 6.0).abs() < 0.05,
        "expected arrow stroke_width ~6.0, got {}",
        scaled_arrow.style.stroke_width
    );
}

#[test]
fn figma_corner_rotation_shows_directional_cursors_snaps_with_shift_and_undoes() {
    use crate::app::native_window::CustomCursor;

    let mut state = AnnotationState::default();
    state.update(AnnotationMessage::ToggleMode);

    // Draw a 100x100 Rect from (200, 200) to (300, 300), center (250, 250).
    state.update(AnnotationMessage::SelectTool(ToolId::Rect));
    assert!(state.pointer_down(hit_at(200.0, 200.0), false).consumed);
    let h_br = hit_at(300.0, 300.0);
    state.pointer_drag(h_br.point_vis, h_br.transform, PointerMods::default());
    assert!(state.pointer_up().recorded_edit);

    // Select it (works identically in both Select and Scale tools).
    state.update(AnnotationMessage::SelectTool(ToolId::Select));
    assert!(state.pointer_down(hit_at(200.0, 200.0), false).consumed);
    let _ = state.pointer_up();
    assert!(state.selected().is_some());

    // Hovering ~10 px outside each of the 4 corners yields the 4 directional rotate cursors.
    let mods = iced::keyboard::Modifiers::default();
    assert_eq!(
        state
            .hover_cursor_with_mods(Some(hit_at(190.0, 190.0)), mods)
            .unwrap()
            .custom,
        CustomCursor::RotateTopLeft
    );
    assert_eq!(
        state
            .hover_cursor_with_mods(Some(hit_at(310.0, 190.0)), mods)
            .unwrap()
            .custom,
        CustomCursor::RotateTopRight
    );
    assert_eq!(
        state
            .hover_cursor_with_mods(Some(hit_at(310.0, 310.0)), mods)
            .unwrap()
            .custom,
        CustomCursor::RotateBottomRight
    );
    assert_eq!(
        state
            .hover_cursor_with_mods(Some(hit_at(190.0, 310.0)), mods)
            .unwrap()
            .custom,
        CustomCursor::RotateBottomLeft
    );

    // Drag from outside TopRight (310, 190) around center (250, 250) to (310, 310) -> +90 deg clockwise.
    assert!(state.pointer_down(hit_at(310.0, 190.0), false).consumed);
    let h_rot = hit_at(310.0, 310.0);
    state.pointer_drag(
        h_rot.point_vis,
        h_rot.transform,
        PointerMods {
            shift: true,
            ..PointerMods::default()
        },
    );
    assert!(state.pointer_up().recorded_edit);
    let rot = state.selected_annotation().unwrap().rotation;
    assert!(
        (rot - std::f32::consts::FRAC_PI_2).abs() < 1e-3,
        "expected +PI/2 rotation, got {rot}"
    );

    // After +90 deg rotation, the original TopLeft corner is now visually at TopRight -> cursor rotates too!
    assert_eq!(
        state
            .hover_cursor_with_mods(Some(hit_at(310.0, 190.0)), mods)
            .unwrap()
            .custom,
        CustomCursor::RotateTopRight
    );

    // Undo restores rotation back to 0.0.
    assert!(state.undo());
    assert!(state.selected_annotation().unwrap().rotation.abs() < 1e-6);
}

#[test]
fn rotated_bubble_tail_drag_tracks_pointer_in_local_frame() {
    use crate::annotation::bubble::{BubbleMetrics, BubbleSide, BubbleTail, tail_tip_screen};
    use crate::annotation::interaction::drag_bubble_tail;

    let body = Rectangle::new(Point::new(200.0, 200.0), Size::new(160.0, 80.0));
    let metrics = BubbleMetrics::for_font(14.0);
    let mut bubble = Annotation {
        id: AnnotationId(42),
        shape: Shape::Bubble {
            anchor: NormPoint::new(0.2, 0.2),
            kind: TextKind::Area {
                end: NormPoint::new(0.5, 0.3),
            },
            tail: BubbleTail::default(),
            content: "Hello".to_string(),
        },
        style: AnnotationStyle::default_bubble(),
        rotation: std::f32::consts::FRAC_PI_2, // +90° clockwise: local Right edge is visual Bottom
    };

    // Drag toward visual bottom-center of the rotated bubble -> in local coords that is the Right edge.
    let c = body.center();
    let drag_target = Point::new(c.x, c.y + 140.0);
    bubble = drag_bubble_tail(&bubble, body, metrics, drag_target);
    let Shape::Bubble { tail, .. } = &bubble.shape else {
        panic!("expected bubble");
    };
    assert_eq!(
        tail.side,
        BubbleSide::Right,
        "dragging toward visual bottom on +90° rotated bubble should snap tail to local Right edge"
    );

    // Rotating the resulting local tail tip forward by +90° should point directly toward visual bottom (+y).
    let local_tip = tail_tip_screen(body, *tail, metrics);
    let (sin, cos) = bubble.rotation.sin_cos();
    let dx = local_tip.x - c.x;
    let dy = local_tip.y - c.y;
    let world_tip = Point::new(c.x + dx * cos - dy * sin, c.y + dx * sin + dy * cos);
    assert!(
        world_tip.y > c.y + 60.0 && (world_tip.x - c.x).abs() < 20.0,
        "expected rotated world tip below center ({c:?}), got {world_tip:?}"
    );
}

#[test]
fn highlight_tool_switches_cursor_and_draws_translucent_brush_on_non_text() {
    use crate::app::native_window::CustomCursor;

    let mut state = AnnotationState::default();
    state.update(AnnotationMessage::ToggleMode);
    state.update(AnnotationMessage::SelectTool(ToolId::Highlight));

    let rect = Rectangle::new(Point::ORIGIN, Size::new(600.0, 800.0));
    let page_points = Size::new(600.0, 800.0);
    let hit = make_page_hit(0, rect, 0, page_points, Point::new(120.0, 200.0));
    let mods = iced::keyboard::Modifiers::default();

    // Over PDF text -> keep standard Text I-beam cursor.
    let over_text_cur = state
        .hover_cursor_for(Some(hit), mods, true)
        .expect("cursor over text");
    assert_eq!(over_text_cur.interaction, iced::mouse::Interaction::Text);
    assert_eq!(over_text_cur.custom, CustomCursor::None);

    // Over non-text area -> dashed vertical rectangle HighlightBrush cursor.
    let brush_cur = state
        .hover_cursor_for(Some(hit), mods, false)
        .expect("cursor over non-text");
    assert_eq!(brush_cur.custom, CustomCursor::HighlightBrush);

    // Pressing & dragging over non-text draws a translucent freehand highlight stroke.
    let down = state.pointer_down_with_select(hit, false, false);
    assert!(down.consumed);
    let tf = PageTransform::new(rect, 0);
    state.pointer_drag(
        tf.screen_to_vis(Point::new(260.0, 210.0)),
        tf,
        PointerMods::default(),
    );
    assert_eq!(
        state
            .hover_cursor_for(Some(hit), mods, false)
            .map(|c| c.custom),
        Some(CustomCursor::HighlightBrush)
    );
    let up = state.pointer_up();
    assert!(up.recorded_edit);

    let list = state.page_annotations(0).expect("page 0 annotations");
    assert_eq!(list.len(), 1);
    assert!(matches!(list[0].shape, Shape::Freehand { .. }));
    assert!((list[0].style.stroke_width - 18.0).abs() < 1e-4);
    assert!((list[0].style.opacity - 0.38).abs() < 1e-4);
}
