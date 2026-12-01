//! Pointer press/drag/release state transitions, text-highlight brush
//! gestures, and hover cursor resolution for [`AnnotationState`].

use iced::{Point, Size, mouse};

use crate::engine::Granularity;

use super::super::bbox;
use super::super::bubble::{BubbleSide, BubbleTail};
use super::super::geometry::{NormPoint, PageTransform, VisPoint, VisRect, drag_rect};
use super::super::history::AnnotationCommand;
use super::super::interaction::{
    AREA_TEXT_DRAG_PX, ActiveDrag, PageHit, PointerMods, SelectionHandle, TextEditTarget,
    bubble_tail_info, build_draw_annotation, drag_bubble_tail, drag_endpoint,
    exceeded_move_threshold, hit_selection_handle, hit_topmost_annotation, hit_type_widget,
    push_freehand_sample,
};
use super::super::model::{Annotation, AnnotationId, PageSourceId, Shape, TextKind};
use super::super::tool::ToolId;
use super::{AnnotationState, PointerDownOutcome, PointerUpOutcome};

impl AnnotationState {
    /// Converts a selected text annotation between `TextKind::Point` and
    /// `TextKind::Area` in place (VectorCraft `typewidget.rs` double-click).
    pub(super) fn toggle_text_kind(
        &mut self,
        source: PageSourceId,
        id: AnnotationId,
        hit: PageHit,
    ) -> bool {
        let Some(list) = self.annotations.get_mut(&source) else {
            return false;
        };
        let Some(slot) = list.iter_mut().find(|a| a.id == id) else {
            return false;
        };
        let before = slot.clone();
        let bounds = before.visual_bounds(hit.transform, hit.page_points);
        let Shape::Text {
            anchor,
            kind,
            content,
        } = &before.shape
        else {
            return false;
        };
        let _ = anchor;
        let new_anchor = hit
            .transform
            .vis_to_norm(VisPoint::new(bounds.x0, bounds.y0));
        let new_kind = match kind {
            TextKind::Point => {
                let min_w = hit.transform.px_to_vis(120.0);
                let min_h = hit.transform.px_to_vis(48.0);
                let end_vis = VisPoint::new(
                    bounds.x0 + bounds.width().max(min_w),
                    bounds.y0 + bounds.height().max(min_h),
                );
                TextKind::Area {
                    end: hit.transform.vis_to_norm(end_vis),
                }
            }
            TextKind::Area { .. } => TextKind::Point,
        };
        let after = Annotation {
            id,
            shape: Shape::Text {
                anchor: new_anchor,
                kind: new_kind,
                content: content.clone(),
            },
            style: before.style,
        };
        *slot = after.clone();
        self.selected = Some((source, id));
        self.history.push(AnnotationCommand::Replace {
            source,
            before,
            after,
        });
        true
    }

    /// Cancels any in-flight drag and reverts the affected annotation to its pre-drag state.
    pub fn cancel_drag(&mut self) -> bool {
        let Some(drag) = self.drag.take() else {
            return false;
        };
        match drag {
            ActiveDrag::Draw { .. }
            | ActiveDrag::TextPlace { .. }
            | ActiveDrag::TextHighlight { .. } => {}
            ActiveDrag::Move {
                source,
                id,
                original,
                clone_id,
                ..
            } => {
                if let Some(list) = self.annotations.get_mut(&source) {
                    if let Some(cid) = clone_id {
                        list.retain(|a| a.id != cid);
                    }
                    if let Some(slot) = list.iter_mut().find(|a| a.id == id) {
                        *slot = original;
                    }
                }
                self.selected = Some((source, id));
            }
            ActiveDrag::ResizeBox {
                source,
                id,
                original,
                ..
            }
            | ActiveDrag::ResizeEndpoint {
                source,
                id,
                original,
                ..
            }
            | ActiveDrag::ResizeBubbleTail {
                source,
                id,
                original,
                ..
            } => {
                if let Some(list) = self.annotations.get_mut(&source)
                    && let Some(slot) = list.iter_mut().find(|a| a.id == id)
                {
                    *slot = original;
                }
            }
        }
        true
    }

    /// Starts a text-snapping highlight brush gesture from `start_screen`.
    pub fn begin_text_highlight(
        &mut self,
        start_screen: Point,
        granularity: Granularity,
        initial_pages: Vec<(PageSourceId, Vec<(NormPoint, NormPoint)>)>,
    ) {
        if !self.visible {
            self.visible = true;
        }
        self.history.break_coalesce();
        self.selected = None;
        let style = self.style_for(ToolId::Highlight);
        let previews = initial_pages
            .into_iter()
            .filter(|(_, quads)| !quads.is_empty())
            .map(|(source, quads)| {
                (
                    source,
                    Annotation {
                        id: AnnotationId(0),
                        shape: Shape::Highlight { quads },
                        style,
                    },
                )
            })
            .collect();
        self.drag = Some(ActiveDrag::TextHighlight {
            start_screen,
            granularity,
            style,
            previews,
        });
    }

    /// Updates the live preview quads of an in-flight text highlight brush.
    pub fn update_text_highlight(
        &mut self,
        pages: Vec<(PageSourceId, Vec<(NormPoint, NormPoint)>)>,
    ) {
        if let Some(ActiveDrag::TextHighlight {
            style, previews, ..
        }) = &mut self.drag
        {
            let style = *style;
            *previews = pages
                .into_iter()
                .filter(|(_, quads)| !quads.is_empty())
                .map(|(source, quads)| {
                    (
                        source,
                        Annotation {
                            id: AnnotationId(0),
                            shape: Shape::Highlight { quads },
                            style,
                        },
                    )
                })
                .collect();
        }
    }

    /// Opens an existing `Shape::Text` or `Shape::Bubble` for live inline editing.
    pub(super) fn open_existing_inline_edit(
        &mut self,
        source: PageSourceId,
        ann: Annotation,
        tf: PageTransform,
        page_points: Size,
    ) -> bool {
        match ann.shape {
            Shape::Text {
                anchor,
                kind,
                content,
            } => {
                self.begin_text_edit(
                    source,
                    anchor,
                    kind,
                    TextEditTarget::Text,
                    Some(ann.id),
                    content,
                    ann.style,
                );
                true
            }
            Shape::Bubble {
                anchor,
                kind,
                tail,
                content,
            } => {
                let pinned_tip = if matches!(kind, TextKind::Point) {
                    let temp = Annotation {
                        id: ann.id,
                        shape: Shape::Bubble {
                            anchor,
                            kind,
                            tail,
                            content: content.clone(),
                        },
                        style: ann.style,
                    };
                    bubble_tail_info(&temp, tf, page_points)
                        .map(|(_, tip_vis, _)| tf.vis_to_norm(tip_vis))
                } else {
                    None
                };
                self.begin_text_edit(
                    source,
                    anchor,
                    kind,
                    TextEditTarget::Bubble {
                        tail,
                        pinned_tip,
                        tf,
                        page_points,
                    },
                    Some(ann.id),
                    content,
                    ann.style,
                );
                true
            }
            _ => false,
        }
    }

    /// Handles a left mouse press on a page while annotation mode is active.
    /// When `outcome.consumed` is `false`, the viewer performs native PDF text
    /// selection / link clicking (1B).
    pub fn pointer_down(&mut self, hit: PageHit, double_click: bool) -> PointerDownOutcome {
        if !self.mode_open {
            return PointerDownOutcome::default();
        }
        self.history.break_coalesce();

        // 0. VectorCraft `typewidget.rs`: clicking / double-clicking the Point↔Area
        //    conversion circle beside a selected text box toggles its kind in place.
        if self.visible
            && let Some(sel_id) = self.selected_on(hit.source)
            && let Some(selected_ann) = self
                .annotations
                .get(&hit.source)
                .and_then(|list| list.iter().find(|a| a.id == sel_id))
                .cloned()
            && hit_type_widget(&selected_ann, hit.point_vis, hit.transform, hit.page_points)
        {
            let recorded_edit = if double_click {
                self.toggle_text_kind(hit.source, sel_id, hit)
            } else {
                false
            };
            return PointerDownOutcome {
                consumed: true,
                focus_text_input: false,
                recorded_edit,
            };
        }

        // 1. If an annotation on this page is already selected and visible, check its
        //    bounding-box / endpoint / bubble-tail handles first across ALL tools
        //    (matching `hover_cursor` and VectorCraft #5477).
        if self.visible
            && let Some(sel_id) = self.selected_on(hit.source)
            && let Some(selected_ann) = self
                .annotations
                .get(&hit.source)
                .and_then(|list| list.iter().find(|a| a.id == sel_id))
                .cloned()
            && let Some(handle) =
                hit_selection_handle(&selected_ann, hit.point_vis, hit.transform, hit.page_points)
        {
            self.drag = match handle {
                SelectionHandle::Box(h) => {
                    let orig_bounds = selected_ann.visual_bounds(hit.transform, hit.page_points);
                    let mut scale_base = selected_ann.clone();
                    // Dragging any resize handle on an Auto bubble smoothly upgrades it
                    // to a fixed-width wrapping bubble while keeping `original` for Undo.
                    if let Shape::Bubble {
                        anchor,
                        kind: kind @ TextKind::Point,
                        ..
                    } = &mut scale_base.shape
                    {
                        *anchor = hit
                            .transform
                            .vis_to_norm(VisPoint::new(orig_bounds.x0, orig_bounds.y0));
                        *kind = TextKind::Area {
                            end: hit
                                .transform
                                .vis_to_norm(VisPoint::new(orig_bounds.x1, orig_bounds.y1)),
                        };
                    }
                    Some(ActiveDrag::ResizeBox {
                        source: hit.source,
                        id: sel_id,
                        original: selected_ann,
                        scale_base,
                        handle: h,
                        orig_bounds,
                    })
                }
                SelectionHandle::LineStart => Some(ActiveDrag::ResizeEndpoint {
                    source: hit.source,
                    id: sel_id,
                    original: selected_ann,
                    is_end: false,
                }),
                SelectionHandle::LineEnd => Some(ActiveDrag::ResizeEndpoint {
                    source: hit.source,
                    id: sel_id,
                    original: selected_ann,
                    is_end: true,
                }),
                SelectionHandle::BubbleTail => {
                    bubble_tail_info(&selected_ann, hit.transform, hit.page_points).map(
                        |(body_rect_screen, _, metrics)| ActiveDrag::ResizeBubbleTail {
                            source: hit.source,
                            id: sel_id,
                            original: selected_ann,
                            body_rect_screen,
                            metrics,
                        },
                    )
                }
            };
            return PointerDownOutcome {
                consumed: true,
                focus_text_input: false,
                recorded_edit: false,
            };
        }

        // 2. Text & Bubble tools: pressing an existing matching annotation lets you drag
        //    to reposition it (or click without dragging / double-click to edit); clicking
        //    or dragging empty page starts Point/Auto (click) or Fixed-width Area (drag).
        if matches!(self.active_tool, ToolId::Text | ToolId::Bubble) {
            let is_bubble = self.active_tool == ToolId::Bubble;
            if self.visible
                && let Some(list) = self.annotations.get(&hit.source)
                && let Some(hit_id) =
                    hit_topmost_annotation(list, hit.point_vis, hit.transform, hit.page_points)
                && let Some(ann) = list.iter().find(|a| a.id == hit_id).cloned()
                && ((is_bubble && matches!(ann.shape, Shape::Bubble { .. }))
                    || (!is_bubble && matches!(ann.shape, Shape::Text { .. })))
            {
                if double_click {
                    let focused = self.open_existing_inline_edit(
                        hit.source,
                        ann,
                        hit.transform,
                        hit.page_points,
                    );
                    return PointerDownOutcome {
                        consumed: true,
                        focus_text_input: focused,
                        recorded_edit: false,
                    };
                }
                self.selected = Some((hit.source, ann.id));
                self.drag = Some(ActiveDrag::Move {
                    source: hit.source,
                    id: ann.id,
                    original: ann,
                    start_vis: hit.point_vis,
                    began: false,
                    clone_id: None,
                    open_text_on_click: true,
                    tf: hit.transform,
                    page_points: hit.page_points,
                });
                return PointerDownOutcome {
                    consumed: true,
                    focus_text_input: false,
                    recorded_edit: false,
                };
            }
            if !self.visible {
                self.visible = true;
            }
            self.selected = None;
            let norm = hit.transform.vis_to_norm(hit.point_vis);
            self.drag = Some(ActiveDrag::TextPlace {
                source: hit.source,
                is_bubble,
                start_vis: hit.point_vis,
                current_vis: hit.point_vis,
                rect_vis: VisRect::from_points(hit.point_vis, hit.point_vis),
                anchor: norm,
                end: norm,
                began_area: false,
                tf: hit.transform,
                page_points: hit.page_points,
            });
            return PointerDownOutcome {
                consumed: true,
                focus_text_input: false,
                recorded_edit: false,
            };
        }

        // 3. Select tool (1B Smart Unified Select):
        //    Double-clicking a text or bubble annotation opens inline IME editor.
        //    Clicking an annotation selects it (and starts Move drag for movable shapes).
        //    Clicking empty space clears selection and passes through to PDF text/links!
        if self.active_tool == ToolId::Select {
            if self.visible
                && let Some(list) = self.annotations.get(&hit.source)
                && let Some(hit_id) =
                    hit_topmost_annotation(list, hit.point_vis, hit.transform, hit.page_points)
            {
                let original = list.iter().find(|a| a.id == hit_id).cloned().unwrap();
                if double_click
                    && matches!(original.shape, Shape::Text { .. } | Shape::Bubble { .. })
                {
                    let focused = self.open_existing_inline_edit(
                        hit.source,
                        original,
                        hit.transform,
                        hit.page_points,
                    );
                    return PointerDownOutcome {
                        consumed: true,
                        focus_text_input: focused,
                        recorded_edit: false,
                    };
                }
                self.selected = Some((hit.source, hit_id));
                if !matches!(original.shape, Shape::Highlight { .. }) {
                    self.drag = Some(ActiveDrag::Move {
                        source: hit.source,
                        id: hit_id,
                        original,
                        start_vis: hit.point_vis,
                        began: false,
                        clone_id: None,
                        open_text_on_click: false,
                        tf: hit.transform,
                        page_points: hit.page_points,
                    });
                }
                return PointerDownOutcome {
                    consumed: true,
                    focus_text_input: false,
                    recorded_edit: false,
                };
            }
            self.selected = None;
            return PointerDownOutcome::default();
        }

        // 4. Ready geometric / freehand drawing tool: start drawing on this page.
        if !self.active_tool.descriptor().is_ready() || self.active_tool == ToolId::Highlight {
            return PointerDownOutcome::default();
        }
        if !self.visible {
            self.visible = true;
        }
        self.selected = None;
        let style = self.style_for(self.active_tool);
        self.drag = Some(ActiveDrag::Draw {
            source: hit.source,
            tool: self.active_tool,
            start_vis: hit.point_vis,
            last_vis: hit.point_vis,
            current_vis: hit.point_vis,
            style,
            points_vis: vec![hit.point_vis],
            preview: None,
        });
        PointerDownOutcome {
            consumed: true,
            focus_text_input: false,
            recorded_edit: false,
        }
    }

    /// Updates an in-flight drag on pointer motion.
    pub fn pointer_drag(&mut self, point_vis: VisPoint, tf: PageTransform, mods: PointerMods) {
        let Some(mut drag) = self.drag.take() else {
            return;
        };

        match &mut drag {
            ActiveDrag::Draw {
                tool,
                start_vis,
                last_vis,
                current_vis,
                style,
                points_vis,
                preview,
                ..
            } => {
                // Illustrator Space-to-reposition while drawing geometric shapes.
                if mods.space && *tool != ToolId::Freehand {
                    let dx = point_vis.x - last_vis.x;
                    let dy = point_vis.y - last_vis.y;
                    start_vis.x += dx;
                    start_vis.y += dy;
                }
                *last_vis = point_vis;
                *current_vis = point_vis;
                if *tool == ToolId::Freehand && !mods.shift {
                    push_freehand_sample(points_vis, point_vis, tf);
                }
                *preview = build_draw_annotation(
                    AnnotationId(0),
                    *tool,
                    *start_vis,
                    *current_vis,
                    points_vis,
                    *style,
                    tf,
                    mods,
                );
            }
            ActiveDrag::TextPlace {
                start_vis,
                current_vis,
                rect_vis,
                anchor,
                end,
                began_area,
                ..
            } => {
                *current_vis = point_vis;
                if !*began_area && start_vis.distance(point_vis) >= tf.px_to_vis(AREA_TEXT_DRAG_PX)
                {
                    *began_area = true;
                }
                if *began_area {
                    let r = drag_rect(*start_vis, *current_vis, mods.shift, mods.alt);
                    *rect_vis = r;
                    *anchor = tf.vis_to_norm(VisPoint::new(r.x0, r.y0));
                    *end = tf.vis_to_norm(VisPoint::new(r.x1, r.y1));
                }
            }
            ActiveDrag::TextHighlight { .. } => {}
            ActiveDrag::Move {
                source,
                id,
                original,
                start_vis,
                began,
                clone_id,
                ..
            } => {
                if !*began && !exceeded_move_threshold(*start_vis, point_vis, tf) {
                    self.drag = Some(drag);
                    return;
                }
                *began = true;
                let (dx, dy) = bbox::move_delta(*start_vis, point_vis, mods.shift);
                let moved = original.translated(tf, dx, dy);

                if mods.alt {
                    let cid = match *clone_id {
                        Some(cid) => cid,
                        None => {
                            let cid = self.allocate_id();
                            *clone_id = Some(cid);
                            let list = self.annotations.entry(*source).or_default();
                            if let Some(slot) = list.iter_mut().find(|a| a.id == *id) {
                                *slot = original.clone();
                            }
                            let mut cloned = moved.clone();
                            cloned.id = cid;
                            list.push(cloned);
                            cid
                        }
                    };
                    if let Some(list) = self.annotations.get_mut(source)
                        && let Some(slot) = list.iter_mut().find(|a| a.id == cid)
                    {
                        let mut cloned = moved;
                        cloned.id = cid;
                        *slot = cloned;
                    }
                    self.selected = Some((*source, cid));
                } else {
                    if let Some(cid) = clone_id.take()
                        && let Some(list) = self.annotations.get_mut(source)
                    {
                        list.retain(|a| a.id != cid);
                    }
                    if let Some(list) = self.annotations.get_mut(source)
                        && let Some(slot) = list.iter_mut().find(|a| a.id == *id)
                    {
                        *slot = moved;
                    }
                    self.selected = Some((*source, *id));
                }
            }
            ActiveDrag::ResizeBox {
                source,
                id,
                scale_base,
                handle,
                orig_bounds,
                ..
            } => {
                let scale =
                    bbox::scale_for_drag(*orig_bounds, *handle, point_vis, mods.shift, mods.alt);
                let resized = scale_base.scaled(tf, scale);
                if let Some(list) = self.annotations.get_mut(source)
                    && let Some(slot) = list.iter_mut().find(|a| a.id == *id)
                {
                    *slot = resized;
                }
            }
            ActiveDrag::ResizeEndpoint {
                source,
                id,
                original,
                is_end,
            } => {
                let resized = drag_endpoint(original, *is_end, point_vis, tf, mods.shift);
                if let Some(list) = self.annotations.get_mut(source)
                    && let Some(slot) = list.iter_mut().find(|a| a.id == *id)
                {
                    *slot = resized;
                }
            }
            ActiveDrag::ResizeBubbleTail {
                source,
                id,
                original,
                body_rect_screen,
                metrics,
            } => {
                let updated = drag_bubble_tail(
                    original,
                    *body_rect_screen,
                    *metrics,
                    tf.vis_to_screen(point_vis),
                );
                if let Some(list) = self.annotations.get_mut(source)
                    && let Some(slot) = list.iter_mut().find(|a| a.id == *id)
                {
                    *slot = updated;
                }
            }
        }

        self.drag = Some(drag);
    }

    /// Commits an in-flight drag on pointer release and records a reversible
    /// undo step (or opens the inline text editor for a `TextPlace` gesture).
    pub fn pointer_up(&mut self) -> PointerUpOutcome {
        let Some(drag) = self.drag.take() else {
            return PointerUpOutcome::default();
        };
        let recorded_edit = match drag {
            ActiveDrag::Draw {
                source,
                preview: Some(mut ann),
                ..
            } => {
                let id = self.allocate_id();
                ann.id = id;
                self.annotations
                    .entry(source)
                    .or_default()
                    .push(ann.clone());
                self.selected = Some((source, id));
                self.history.push(AnnotationCommand::Add { source, ann });
                true
            }
            ActiveDrag::TextPlace {
                source,
                is_bubble,
                anchor,
                end,
                began_area,
                tf,
                page_points,
                ..
            } => {
                let kind = if began_area {
                    TextKind::Area { end }
                } else {
                    TextKind::Point
                };
                if is_bubble {
                    let style = self.style_for(ToolId::Bubble);
                    let click_y = tf.norm_to_screen(anchor).y;
                    let side = if !began_area && click_y - tf.rect.y < 58.0 {
                        BubbleSide::Top
                    } else {
                        BubbleSide::Bottom
                    };
                    let target = TextEditTarget::Bubble {
                        tail: BubbleTail { side, offset: 0.5 },
                        pinned_tip: (!began_area).then_some(anchor),
                        tf,
                        page_points,
                    };
                    self.begin_text_edit(source, anchor, kind, target, None, String::new(), style);
                } else {
                    let style = self.style_for(ToolId::Text);
                    self.begin_text_edit(
                        source,
                        anchor,
                        kind,
                        TextEditTarget::Text,
                        None,
                        String::new(),
                        style,
                    );
                }
                return PointerUpOutcome {
                    recorded_edit: false,
                    focus_text_input: true,
                };
            }
            ActiveDrag::TextHighlight { previews, .. } => {
                if previews.is_empty() {
                    false
                } else {
                    let mut commands = Vec::with_capacity(previews.len());
                    let mut last_committed = None;
                    for (source, mut ann) in previews {
                        let id = self.allocate_id();
                        ann.id = id;
                        self.annotations
                            .entry(source)
                            .or_default()
                            .push(ann.clone());
                        last_committed = Some((source, id));
                        commands.push(AnnotationCommand::Add { source, ann });
                    }
                    if let Some(sel) = last_committed {
                        self.selected = Some(sel);
                    }
                    let cmd = if commands.len() == 1 {
                        commands.pop().unwrap()
                    } else {
                        AnnotationCommand::Batch(commands)
                    };
                    self.history.push(cmd);
                    true
                }
            }
            ActiveDrag::Move {
                source,
                id,
                original,
                began,
                clone_id,
                open_text_on_click,
                tf,
                page_points,
                ..
            } => {
                if !began {
                    if open_text_on_click
                        && self.open_existing_inline_edit(source, original, tf, page_points)
                    {
                        return PointerUpOutcome {
                            recorded_edit: false,
                            focus_text_input: true,
                        };
                    }
                    false
                } else if let Some(cid) = clone_id {
                    if let Some(cloned) = self
                        .annotations
                        .get(&source)
                        .and_then(|list| list.iter().find(|a| a.id == cid))
                        .cloned()
                    {
                        self.history.push(AnnotationCommand::Add {
                            source,
                            ann: cloned,
                        });
                        true
                    } else {
                        false
                    }
                } else if let Some(after) = self
                    .annotations
                    .get(&source)
                    .and_then(|list| list.iter().find(|a| a.id == id))
                    .cloned()
                    && after != original
                {
                    self.history.push(AnnotationCommand::Replace {
                        source,
                        before: original,
                        after,
                    });
                    true
                } else {
                    false
                }
            }
            ActiveDrag::ResizeBox {
                source,
                id,
                original,
                ..
            }
            | ActiveDrag::ResizeEndpoint {
                source,
                id,
                original,
                ..
            }
            | ActiveDrag::ResizeBubbleTail {
                source,
                id,
                original,
                ..
            } => {
                if let Some(after) = self
                    .annotations
                    .get(&source)
                    .and_then(|list| list.iter().find(|a| a.id == id))
                    .cloned()
                    && after != original
                {
                    self.history.push(AnnotationCommand::Replace {
                        source,
                        before: original,
                        after,
                    });
                    true
                } else {
                    false
                }
            }
            ActiveDrag::Draw { preview: None, .. } => false,
        };
        PointerUpOutcome {
            recorded_edit,
            focus_text_input: false,
        }
    }

    /// Returns an override cursor for the annotation layer, or `None` to fall
    /// through to the viewer's native text/link cursor.
    pub fn hover_cursor(&self, hit: Option<PageHit>) -> Option<mouse::Interaction> {
        if !self.mode_open {
            return None;
        }
        if let Some(drag) = &self.drag {
            return Some(match drag {
                ActiveDrag::Draw { .. } => mouse::Interaction::Crosshair,
                ActiveDrag::TextPlace { began_area, .. } => {
                    if *began_area {
                        mouse::Interaction::Crosshair
                    } else {
                        mouse::Interaction::Text
                    }
                }
                ActiveDrag::TextHighlight { .. } => mouse::Interaction::Text,
                ActiveDrag::Move { .. } | ActiveDrag::ResizeBubbleTail { .. } => {
                    mouse::Interaction::Grabbing
                }
                ActiveDrag::ResizeBox { handle, .. } => handle.cursor(),
                ActiveDrag::ResizeEndpoint { .. } => mouse::Interaction::Crosshair,
            });
        }

        let hit = hit?;
        if self.visible
            && let Some(sel_id) = self.selected_on(hit.source)
            && let Some(ann) = self
                .annotations
                .get(&hit.source)
                .and_then(|list| list.iter().find(|a| a.id == sel_id))
        {
            if hit_type_widget(ann, hit.point_vis, hit.transform, hit.page_points) {
                return Some(mouse::Interaction::Pointer);
            }
            if let Some(handle) =
                hit_selection_handle(ann, hit.point_vis, hit.transform, hit.page_points)
            {
                return Some(handle.cursor());
            }
            if ((self.active_tool == ToolId::Text && matches!(ann.shape, Shape::Text { .. }))
                || (self.active_tool == ToolId::Bubble
                    && matches!(ann.shape, Shape::Bubble { .. })))
                && super::super::hit_test::hit_annotation(
                    ann,
                    hit.point_vis,
                    hit.transform,
                    hit.page_points,
                )
            {
                return Some(mouse::Interaction::Grab);
            }
        }

        if self.active_tool == ToolId::Select {
            if self.visible
                && let Some(list) = self.annotations.get(&hit.source)
                && let Some(hit_id) =
                    hit_topmost_annotation(list, hit.point_vis, hit.transform, hit.page_points)
            {
                let is_highlight = list
                    .iter()
                    .find(|a| a.id == hit_id)
                    .is_some_and(|a| matches!(a.shape, Shape::Highlight { .. }));
                return Some(if is_highlight {
                    mouse::Interaction::Pointer
                } else {
                    mouse::Interaction::Grab
                });
            }
            None
        } else if matches!(self.active_tool, ToolId::Highlight | ToolId::Text) {
            Some(mouse::Interaction::Text)
        } else if self.active_tool.descriptor().is_ready() {
            Some(mouse::Interaction::Crosshair)
        } else {
            None
        }
    }
}

/// Convenience helper for building a [`PageHit`] from viewport coordinates.
pub fn make_page_hit(
    source: PageSourceId,
    rect: iced::Rectangle,
    rotation: u8,
    page_points: Size,
    screen_point: Point,
) -> PageHit {
    let transform = PageTransform::new(rect, rotation);
    PageHit {
        source,
        transform,
        page_points,
        point_vis: transform.screen_to_vis(screen_point),
    }
}
