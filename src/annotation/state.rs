//! Annotation mode state, per-page vector storage, undo/redo history,
//! inline text editing, and sub-message handling.

use std::collections::HashMap;

use iced::widget::text_editor;
use iced::{Point, Size, mouse};

use crate::engine::Granularity;

use super::bbox;
use super::bubble::{
    BubbleMetrics, BubbleSide, BubbleTail, body_tl_for_tip, layout_bubble,
};
use super::color::{ColorPaletteState, ColorTarget};
use super::geometry::{NormPoint, PageTransform, VisPoint, VisRect, drag_rect};
use super::history::{AnnotationCommand, AnnotationHistory};
use super::interaction::{
    AREA_TEXT_DRAG_PX, ActiveDrag, ActiveTextEdit, PageHit, PointerMods, SelectionHandle,
    TextEditTarget, bubble_tail_info, build_draw_annotation, drag_bubble_tail, drag_endpoint,
    exceeded_move_threshold, hit_selection_handle, hit_topmost_annotation, hit_type_widget,
    push_freehand_sample,
};
use super::model::{Annotation, AnnotationId, AnnotationStyle, PageSourceId, Shape, TextKind};
use super::pdf_sync::LoadedDocumentAnnotations;
use super::rasterize::AnnotationExportSnapshot;
use super::tool::{ToolDescriptor, ToolId};

/// Self-contained messages routed from `app::Message::Annotation`.
#[derive(Debug, Clone)]
pub enum AnnotationMessage {
    ToggleMode,
    SelectTool(ToolId),
    ToggleVisible,
    SetColorFor { target: ColorTarget, rgba: [f32; 4] },
    SetStrokeWidth(f32),
    SetCornerRadius(f32),
    SetOpacity(f32),
    ToggleFill(bool),
    SetFontSize(f32),
    DeleteSelected,
    TextEditAction(text_editor::Action),
    TextEditSubmit,
    /// Swallows background clicks on floating annotation panels so they do not
    /// leak into the underlying document viewer.
    SurfaceCaptured,
}

/// Outcome returned by [`AnnotationState::update`] so `App` can drive motion,
/// focus, and unified undo timeline without reaching into annotation internals.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct UpdateEffect {
    pub mode_changed: bool,
    pub recorded_edit: bool,
    pub focus_text_input: bool,
    pub focus_document: bool,
}

/// Outcome returned by [`AnnotationState::pointer_down`].
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct PointerDownOutcome {
    pub consumed: bool,
    pub focus_text_input: bool,
    pub recorded_edit: bool,
}

/// Outcome returned by [`AnnotationState::pointer_up`].
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct PointerUpOutcome {
    pub recorded_edit: bool,
    pub focus_text_input: bool,
}

/// Application-owned state for the annotation subsystem.
#[derive(Debug)]
pub struct AnnotationState {
    /// Whether annotation mode (and the right-hand vertical toolbar) is open.
    pub mode_open: bool,
    /// Global visibility toggle shared by Reader, Presentation, Print, and Export.
    pub visible: bool,
    /// Currently active annotation tool.
    pub active_tool: ToolId,
    /// Future-ready color system state (recent custom colors, Stroke/Fill target).
    pub color_palette: ColorPaletteState,
    /// Per-tool remembered visual styles.
    styles: HashMap<ToolId, AnnotationStyle>,
    /// Committed annotations bucketed by stable [`PageSourceId`].
    annotations: HashMap<PageSourceId, Vec<Annotation>>,
    /// Globally unique selected annotation `(page_source, annotation_id)`.
    selected: Option<(PageSourceId, AnnotationId)>,
    /// In-flight drawing / moving / resizing drag state.
    drag: Option<ActiveDrag>,
    /// Active inline native-IME text editor overlay (for `ToolId::Text`).
    text_edit: Option<ActiveTextEdit>,
    /// Command-pattern Undo/Redo history stack.
    history: AnnotationHistory,
    /// Last saved value of [`Self::visible`] so toggling visibility marks dirty when annotations exist.
    saved_visible: bool,
    /// Monotonic ID generator for new annotations.
    next_id: u64,
    /// Remembers whether annotation mode was open before switching to Organizer.
    reader_mode_open: bool,
}

impl Default for AnnotationState {
    fn default() -> Self {
        Self {
            mode_open: false,
            visible: true,
            active_tool: ToolId::Select,
            color_palette: ColorPaletteState::default(),
            styles: HashMap::new(),
            annotations: HashMap::new(),
            selected: None,
            drag: None,
            text_edit: None,
            history: AnnotationHistory::default(),
            saved_visible: true,
            next_id: 1,
            reader_mode_open: false,
        }
    }
}

impl AnnotationState {
    /// Widget ID for focusing the inline text annotation input.
    pub const TEXT_FIELD: &'static str = "annotation-text-input";

    fn allocate_id(&mut self) -> AnnotationId {
        let id = AnnotationId(self.next_id);
        self.next_id += 1;
        id
    }

    pub fn clear_document(&mut self) {
        self.annotations.clear();
        self.history.clear();
        self.visible = true;
        self.saved_visible = true;
        self.selected = None;
        self.drag = None;
        self.text_edit = None;
        self.mode_open = false;
        self.reader_mode_open = false;
        self.active_tool = ToolId::Select;
        self.next_id = 1;
    }

    pub fn has_any_annotations(&self) -> bool {
        self.annotations.values().any(|list| !list.is_empty())
    }

    pub fn is_dirty(&self) -> bool {
        self.history.is_dirty() || (self.has_any_annotations() && self.visible != self.saved_visible)
    }

    pub fn mark_saved(&mut self) {
        self.history.mark_saved();
        self.saved_visible = self.visible;
    }

    /// Loads lossless annotations extracted from an opened PDF document.
    pub fn load_document_annotations(&mut self, loaded: LoadedDocumentAnnotations) {
        self.annotations = loaded.pages;
        self.visible = loaded.visible;
        self.saved_visible = loaded.visible;
        self.selected = None;
        self.drag = None;
        self.text_edit = None;
        self.history.clear();
        let max_id = self
            .annotations
            .values()
            .flat_map(|list| list.iter().map(|ann| ann.id.0))
            .max()
            .unwrap_or(0);
        self.next_id = max_id.saturating_add(1);
    }

    /// Produces a slot-indexed snapshot with user rotations baked in, ready for
    /// engine-thread export, printing, or PDF saving.
    pub fn export_snapshot(
        &self,
        sources: &[u32],
        rotation_of: impl Fn(u32) -> u8,
    ) -> AnnotationExportSnapshot {
        let mut pages = HashMap::new();
        for (slot, &source) in sources.iter().enumerate() {
            if let Some(list) = self.annotations.get(&source)
                && !list.is_empty()
            {
                let turns = rotation_of(source);
                let baked: Vec<Annotation> = list.iter().map(|ann| ann.rotated(turns)).collect();
                pages.insert(slot as u32, baked);
            }
        }
        AnnotationExportSnapshot {
            visible: self.visible,
            pages,
        }
    }

    /// Re-indexes annotations to match the newly saved `0..saved_sources.len()` page
    /// order with baked rotations and resets dirty/undo history (mirroring `EditState::reset`).
    pub fn remap_after_save(&mut self, saved_sources: &[u32], rotation_of: impl Fn(u32) -> u8) {
        let snapshot = self.export_snapshot(saved_sources, rotation_of);
        let old_selected = self.selected;
        self.annotations = snapshot.pages;
        self.selected = old_selected.and_then(|(old_source, ann_id)| {
            saved_sources
                .iter()
                .position(|&s| s == old_source)
                .map(|slot| (slot as u32, ann_id))
        });
        self.drag = None;
        self.text_edit = None;
        self.history.clear();
        self.saved_visible = self.visible;
    }

    pub fn can_undo(&self) -> bool {
        self.history.can_undo()
    }

    pub fn can_redo(&self) -> bool {
        self.history.can_redo()
    }

    pub fn clear_redo(&mut self) {
        self.history.clear_redo();
    }

    pub fn undo(&mut self) -> bool {
        self.cancel_drag();
        self.text_edit = None;
        let Some(selection) = self.history.undo(&mut self.annotations) else {
            return false;
        };
        self.selected = selection;
        true
    }

    pub fn redo(&mut self) -> bool {
        self.cancel_drag();
        self.text_edit = None;
        let Some(selection) = self.history.redo(&mut self.annotations) else {
            return false;
        };
        self.selected = selection;
        true
    }

    pub fn page_annotations(&self, source: PageSourceId) -> Option<&[Annotation]> {
        self.annotations.get(&source).map(Vec::as_slice)
    }

    pub fn selected(&self) -> Option<(PageSourceId, AnnotationId)> {
        self.selected
    }

    pub fn selected_on(&self, source: PageSourceId) -> Option<AnnotationId> {
        self.selected
            .and_then(|(page, id)| (page == source).then_some(id))
    }

    pub fn selected_annotation(&self) -> Option<&Annotation> {
        let (source, id) = self.selected?;
        self.annotations
            .get(&source)?
            .iter()
            .find(|ann| ann.id == id)
    }

    pub fn active_text_edit(&self) -> Option<&ActiveTextEdit> {
        self.text_edit.as_ref()
    }

    pub fn is_text_editing(&self) -> bool {
        self.text_edit.is_some()
    }

    pub fn preview_on(&self, source: PageSourceId) -> Option<&Annotation> {
        match &self.drag {
            Some(ActiveDrag::Draw {
                source: drag_source,
                preview: Some(ann),
                ..
            }) if *drag_source == source => Some(ann),
            Some(ActiveDrag::TextHighlight { previews, .. }) => previews
                .iter()
                .find(|(s, _)| *s == source)
                .map(|(_, ann)| ann),
            _ => None,
        }
    }

    pub fn area_text_preview_on(&self, source: PageSourceId) -> Option<VisRect> {
        match &self.drag {
            Some(ActiveDrag::TextPlace {
                source: drag_source,
                rect_vis,
                began_area: true,
                ..
            }) if *drag_source == source => Some(*rect_vis),
            _ => None,
        }
    }

    pub fn is_dragging(&self) -> bool {
        self.drag.is_some()
    }

    pub fn text_highlight_drag(&self) -> Option<(Point, Granularity)> {
        match &self.drag {
            Some(ActiveDrag::TextHighlight {
                start_screen,
                granularity,
                ..
            }) => Some((*start_screen, *granularity)),
            _ => None,
        }
    }

    pub fn dragging_source(&self) -> Option<PageSourceId> {
        match &self.drag {
            Some(
                ActiveDrag::Draw { source, .. }
                | ActiveDrag::TextPlace { source, .. }
                | ActiveDrag::Move { source, .. }
                | ActiveDrag::ResizeBox { source, .. }
                | ActiveDrag::ResizeEndpoint { source, .. }
                | ActiveDrag::ResizeBubbleTail { source, .. },
            ) => Some(*source),
            Some(ActiveDrag::TextHighlight { .. }) | None => None,
        }
    }

    pub fn style_for(&self, tool: ToolId) -> AnnotationStyle {
        self.styles
            .get(&tool)
            .copied()
            .unwrap_or_else(|| (tool.descriptor().default_style)())
    }

    /// Descriptor driving the context-aware property popover (3C):
    /// - If inline text/bubble editing is active, show that tool's descriptor;
    /// - If the active tool has properties, show that tool's descriptor;
    /// - If on `Select` and an annotation is selected, show the selected annotation's descriptor!
    pub fn property_descriptor(&self) -> Option<&'static ToolDescriptor> {
        if let Some(edit) = &self.text_edit {
            let tool = match edit.target {
                TextEditTarget::Text => ToolId::Text,
                TextEditTarget::Bubble { .. } => ToolId::Bubble,
            };
            return Some(tool.descriptor());
        }
        let active = self.active_tool.descriptor();
        if active.capabilities.has_any() {
            Some(active)
        } else {
            self.selected_annotation()
                .map(|ann| ann.tool_id().descriptor())
        }
    }

    /// Active style displayed in the property popover.
    pub fn active_style(&self) -> AnnotationStyle {
        if let Some(edit) = &self.text_edit {
            return edit.style;
        }
        if let Some(selected) = self.selected_annotation()
            && (self.active_tool == ToolId::Select || selected.tool_id() == self.active_tool)
        {
            return selected.style;
        }
        self.style_for(self.active_tool)
    }

    /// Whether the currently active tool or selection exposes configurable properties.
    pub fn active_tool_has_properties(&self) -> bool {
        self.property_descriptor().is_some()
    }

    /// Context-aware popover rule (3C).
    #[allow(dead_code)]
    pub fn should_show_properties(&self) -> bool {
        self.mode_open && self.active_tool_has_properties()
    }

    /// Returns `true` when `mode_open` changed and the toolbar spring should retarget.
    pub fn toggle_mode(&mut self) -> UpdateEffect {
        let mut recorded_edit = false;
        let mut focus_document = false;
        self.mode_open = !self.mode_open;
        if !self.mode_open {
            if self.text_edit.is_some() {
                recorded_edit = self.commit_text_edit();
                focus_document = true;
            }
            self.cancel_drag();
            self.selected = None;
        }
        UpdateEffect {
            mode_changed: true,
            recorded_edit,
            focus_text_input: false,
            focus_document,
        }
    }

    pub fn suspend_for_organizer(&mut self) -> bool {
        self.reader_mode_open = self.mode_open;
        let _ = self.commit_text_edit();
        self.cancel_drag();
        self.selected = None;
        if self.mode_open {
            self.mode_open = false;
            true
        } else {
            false
        }
    }

    pub fn restore_from_organizer(&mut self) -> bool {
        if self.reader_mode_open && !self.mode_open {
            self.mode_open = true;
            true
        } else {
            false
        }
    }

    pub fn clear_selection(&mut self) {
        self.selected = None;
    }

    /// Deletes the selected annotation and pushes a reversible `Remove` command.
    pub fn delete_selected(&mut self) -> bool {
        let Some((source, id)) = self.selected.take() else {
            return false;
        };
        self.drag = None;
        if let Some(list) = self.annotations.get_mut(&source)
            && let Some(index) = list.iter().position(|ann| ann.id == id)
        {
            let ann = list.remove(index);
            self.history
                .push(AnnotationCommand::Remove { source, index, ann });
            return true;
        }
        false
    }

    /// Nudges the selected annotation by `(dx_px, dy_px)` and records an undo step.
    pub fn nudge_selected(&mut self, tf: PageTransform, dx_px: f32, dy_px: f32) -> bool {
        let Some((source, id)) = self.selected else {
            return false;
        };
        let dx = tf.px_to_vis(dx_px);
        let dy = tf.px_to_vis(dy_px);
        let Some(list) = self.annotations.get_mut(&source) else {
            return false;
        };
        let Some(slot) = list.iter_mut().find(|a| a.id == id) else {
            return false;
        };
        if matches!(slot.shape, Shape::Highlight { .. }) {
            return false;
        }
        let before = slot.clone();
        let after = before.translated(tf, dx, dy);
        *slot = after.clone();
        self.history.push(AnnotationCommand::Replace {
            source,
            before,
            after,
        });
        true
    }

    /// Opens an inline native-IME multiline text/bubble editor at `anchor`.
    pub fn begin_text_edit(
        &mut self,
        source: PageSourceId,
        anchor: NormPoint,
        kind: TextKind,
        target: TextEditTarget,
        editing_id: Option<AnnotationId>,
        content: String,
        style: AnnotationStyle,
    ) {
        if !self.visible {
            self.visible = true;
        }
        self.cancel_drag();
        self.selected = editing_id.map(|id| (source, id));
        let mut editor = text_editor::Content::with_text(&content);
        if !content.is_empty() {
            editor.perform(text_editor::Action::Move(text_editor::Motion::DocumentEnd));
        }
        self.text_edit = Some(ActiveTextEdit {
            source,
            anchor,
            kind,
            target,
            editing_id,
            content: editor,
            style,
        });
    }

    /// Commits the active inline text/bubble edit into the annotation store & undo stack.
    /// Returns `true` if a reversible command was recorded.
    pub fn commit_text_edit(&mut self) -> bool {
        let Some(edit) = self.text_edit.take() else {
            return false;
        };
        let raw = edit.content.text().replace("\r\n", "\n");
        let is_blank = raw.trim().is_empty();
        let build_shape = |content: String| match edit.target {
            TextEditTarget::Text => Shape::Text {
                anchor: edit.anchor,
                kind: edit.kind,
                content,
            },
            TextEditTarget::Bubble {
                tail,
                pinned_tip,
                tf,
                page_points,
            } => {
                let anchor = if matches!(edit.kind, TextKind::Point)
                    && let Some(tip) = pinned_tip
                {
                    let font_px = tf.stroke_px(edit.style.font_size, page_points).max(8.0);
                    let m = BubbleMetrics::for_font(font_px);
                    let layout = layout_bubble(&content, font_px, None, 0.0);
                    let tl_screen =
                        body_tl_for_tip(tf.norm_to_screen(tip), layout.body_size, tail, m);
                    tf.vis_to_norm(tf.screen_to_vis(tl_screen))
                } else {
                    edit.anchor
                };
                Shape::Bubble {
                    anchor,
                    kind: edit.kind,
                    tail,
                    content,
                }
            }
        };
        match edit.editing_id {
            Some(id) => {
                if is_blank {
                    // Clearing an existing text/bubble annotation deletes it cleanly.
                    if let Some(list) = self.annotations.get_mut(&edit.source)
                        && let Some(index) = list.iter().position(|a| a.id == id)
                    {
                        let ann = list.remove(index);
                        self.selected = None;
                        self.history.push(AnnotationCommand::Remove {
                            source: edit.source,
                            index,
                            ann,
                        });
                        return true;
                    }
                    false
                } else {
                    if let Some(list) = self.annotations.get_mut(&edit.source)
                        && let Some(slot) = list.iter_mut().find(|a| a.id == id)
                    {
                        let before = slot.clone();
                        let after = Annotation {
                            id,
                            shape: build_shape(raw),
                            style: edit.style,
                        };
                        if before == after {
                            self.selected = Some((edit.source, id));
                            return false;
                        }
                        *slot = after.clone();
                        self.selected = Some((edit.source, id));
                        self.history.push(AnnotationCommand::Replace {
                            source: edit.source,
                            before,
                            after,
                        });
                        return true;
                    }
                    false
                }
            }
            None => {
                if is_blank {
                    return false;
                }
                let id = self.allocate_id();
                let ann = Annotation {
                    id,
                    shape: build_shape(raw),
                    style: edit.style,
                };
                self.annotations
                    .entry(edit.source)
                    .or_default()
                    .push(ann.clone());
                self.selected = Some((edit.source, id));
                self.history.push(AnnotationCommand::Add {
                    source: edit.source,
                    ann,
                });
                true
            }
        }
    }

    /// Converts a selected text annotation between `TextKind::Point` and
    /// `TextKind::Area` in place (VectorCraft `typewidget.rs` double-click).
    fn toggle_text_kind(&mut self, source: PageSourceId, id: AnnotationId, hit: PageHit) -> bool {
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
        let new_anchor = hit.transform.vis_to_norm(VisPoint::new(bounds.x0, bounds.y0));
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
    fn open_existing_inline_edit(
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
                    let focused =
                        self.open_existing_inline_edit(hit.source, ann, hit.transform, hit.page_points);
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
                self.annotations.entry(source).or_default().push(ann.clone());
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
                        self.annotations.entry(source).or_default().push(ann.clone());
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
                && super::hit_test::hit_annotation(ann, hit.point_vis, hit.transform, hit.page_points)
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

    /// Applies an [`AnnotationMessage`].
    pub fn update(&mut self, message: AnnotationMessage) -> UpdateEffect {
        let mut effect = UpdateEffect::default();
        match message {
            AnnotationMessage::ToggleMode => return self.toggle_mode(),
            AnnotationMessage::SelectTool(tool) => {
                if tool.descriptor().is_ready() {
                    if self.text_edit.is_some() {
                        effect.recorded_edit = self.commit_text_edit();
                        effect.focus_document = true;
                    }
                    self.cancel_drag();
                    self.active_tool = tool;
                }
            }
            AnnotationMessage::ToggleVisible => {
                if self.text_edit.is_some() {
                    effect.recorded_edit = self.commit_text_edit();
                    effect.focus_document = true;
                }
                self.visible = !self.visible;
                if !self.visible {
                    self.cancel_drag();
                    self.selected = None;
                }
            }
            AnnotationMessage::SetColorFor { target, rgba } => {
                self.color_palette.active_target = target;
                self.color_palette.record_color(rgba);
                effect.recorded_edit = match target {
                    ColorTarget::Stroke => self.mutate_active_style(|s| s.color = rgba),
                    ColorTarget::Fill => self.mutate_active_style(|s| s.fill_color = rgba),
                };
            }
            AnnotationMessage::SetStrokeWidth(width) => {
                let caps = self.property_descriptor().map(|d| d.capabilities);
                let range = caps
                    .and_then(|c| c.stroke_width)
                    .unwrap_or((1.0, 36.0));
                let allow_zero =
                    caps.is_some_and(|c| c.fill) && self.active_style().fill_enabled;
                let min_stroke = if allow_zero { 0.0 } else { range.0 };
                let clamped = width.clamp(min_stroke, range.1);
                effect.recorded_edit = self.mutate_active_style(|s| s.stroke_width = clamped);
            }
            AnnotationMessage::SetCornerRadius(radius) => {
                let range = self
                    .property_descriptor()
                    .and_then(|d| d.capabilities.corner_radius)
                    .unwrap_or((0.0, 48.0));
                let clamped = radius.clamp(range.0, range.1);
                effect.recorded_edit = self.mutate_active_style(|s| s.corner_radius = clamped);
            }
            AnnotationMessage::SetOpacity(opacity) => {
                let clamped = opacity.clamp(0.1, 1.0);
                effect.recorded_edit = self.mutate_active_style(|s| s.opacity = clamped);
            }
            AnnotationMessage::ToggleFill(enabled) => {
                let min_stroke = self
                    .property_descriptor()
                    .and_then(|d| d.capabilities.stroke_width.map(|(min, _)| min))
                    .unwrap_or(1.0);
                effect.recorded_edit = self.mutate_active_style(|s| {
                    s.fill_enabled = enabled;
                    if !enabled && s.stroke_width < min_stroke {
                        s.stroke_width = min_stroke;
                    }
                });
            }
            AnnotationMessage::SetFontSize(size) => {
                let range = self
                    .property_descriptor()
                    .and_then(|d| d.capabilities.font_size)
                    .unwrap_or((10.0, 48.0));
                let clamped = size.clamp(range.0, range.1);
                effect.recorded_edit = self.mutate_active_style(|s| s.font_size = clamped);
            }
            AnnotationMessage::DeleteSelected => {
                effect.recorded_edit = self.delete_selected();
            }
            AnnotationMessage::TextEditAction(action) => {
                if let Some(edit) = &mut self.text_edit {
                    edit.content.perform(action);
                }
            }
            AnnotationMessage::TextEditSubmit => {
                effect.recorded_edit = self.commit_text_edit();
                effect.focus_document = true;
            }
            AnnotationMessage::SurfaceCaptured => {}
        }
        effect
    }

    /// Updates both the active inline text edit / selected annotation (recording
    /// an undo step when a committed annotation actually changed) and the
    /// remembered per-tool preset.
    fn mutate_active_style(&mut self, apply: impl Fn(&mut AnnotationStyle)) -> bool {
        if let Some(edit) = &mut self.text_edit {
            apply(&mut edit.style);
            let tool = match edit.target {
                TextEditTarget::Text => ToolId::Text,
                TextEditTarget::Bubble { .. } => ToolId::Bubble,
            };
            let preset = self
                .styles
                .entry(tool)
                .or_insert_with(|| (tool.descriptor().default_style)());
            apply(preset);
            return false;
        }

        let tool_to_update = if self.active_tool == ToolId::Select {
            self.selected_annotation().map(Annotation::tool_id)
        } else {
            Some(self.active_tool)
        };

        if let Some(tool) = tool_to_update {
            let entry = self
                .styles
                .entry(tool)
                .or_insert_with(|| (tool.descriptor().default_style)());
            apply(entry);
        }

        let active_tool = self.active_tool;
        if let Some((source, id)) = self.selected
            && let Some(list) = self.annotations.get_mut(&source)
            && let Some(slot) = list.iter_mut().find(|a| a.id == id)
            && (active_tool == ToolId::Select || slot.tool_id() == active_tool)
        {
            let before = slot.clone();
            apply(&mut slot.style);
            if *slot != before {
                let after = slot.clone();
                self.history.push(AnnotationCommand::Replace {
                    source,
                    before,
                    after,
                });
                return true;
            }
        }
        false
    }

    #[cfg(test)]
    pub fn total_count(&self) -> usize {
        self.annotations.values().map(Vec::len).sum()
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

#[cfg(test)]
mod tests {
    use iced::Rectangle;

    use super::*;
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
        assert_eq!(state.active_style().color, AnnotationStyle::default_shape().color);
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

        state.update(AnnotationMessage::TextEditAction(text_editor::Action::Edit(
            text_editor::Edit::Paste(Arc::new("你好 Folio\n第二行".to_string())),
        )));
        let eff = state.update(AnnotationMessage::TextEditSubmit);
        assert!(eff.recorded_edit && eff.focus_document);
        assert!(!state.is_text_editing());
        assert_eq!(state.total_count(), 2);

        // 3. VectorCraft Type Widget double-click converts Point -> Area -> Point with Undo.
        let ann = state.selected_annotation().unwrap().clone();
        let tf = PageTransform::new(page_rect(), 0);
        let page_pts = Size::new(612.0, 792.0);
        let (widget_vis, is_area) =
            super::super::interaction::type_widget_info(&ann, tf, page_pts).unwrap();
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
        state.update(AnnotationMessage::TextEditAction(text_editor::Action::Edit(
            text_editor::Edit::Paste(Arc::new("这是一段很长的区域文本批注".to_string())),
        )));
        let orig_font = state.active_text_edit().unwrap().style.font_size;
        assert!(state.update(AnnotationMessage::TextEditSubmit).recorded_edit);
        assert_eq!(state.total_count(), 3);

        // Staying on ToolId::Text: resizing Area Type via its right-middle handle reflows
        // width without changing font_size and without switching to Select.
        assert_eq!(state.active_tool, ToolId::Text);
        let area_ann = state.selected_annotation().unwrap().clone();
        let area_bounds = area_ann.visual_bounds(tf, page_pts);
        let e_handle = tf.vis_to_screen(VisPoint::new(area_bounds.x1, area_bounds.center().y));
        assert!(state.pointer_down(hit_at(e_handle.x, e_handle.y), false).consumed);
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
        assert!(state.pointer_down(hit_at(center.x, center.y), false).consumed);
        let moved_to = hit_at(center.x + 40.0, center.y + 30.0);
        state.pointer_drag(moved_to.point_vis, moved_to.transform, PointerMods::default());
        assert!(state.pointer_up().recorded_edit);
        let moved_bounds = state.selected_annotation().unwrap().visual_bounds(tf, page_pts);
        assert!(moved_bounds.x0 > resized_bounds.x0);
        assert!(moved_bounds.y0 > resized_bounds.y0);

        let moved_center = tf.vis_to_screen(moved_bounds.center());
        assert!(state.pointer_down(hit_at(moved_center.x, moved_center.y), false).consumed);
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
        assert!(state.selected().is_some());

        // Clicking inside the highlight with Select selects it without starting a Move drag.
        state.update(AnnotationMessage::SelectTool(ToolId::Select));
        state.clear_selection();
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

        state.update(AnnotationMessage::TextEditAction(text_editor::Action::Edit(
            text_editor::Edit::Paste(Arc::new(
                "Change of airport [IST] > [SAW] [[1d 2h]]".to_string(),
            )),
        )));
        let eff = state.update(AnnotationMessage::TextEditSubmit);
        assert!(eff.recorded_edit);
        assert_eq!(state.total_count(), 1);

        let tf = PageTransform::new(page_rect(), 0);
        let page_pts = Size::new(612.0, 792.0);
        let ann = state.selected_annotation().unwrap().clone();
        let (body, tip_vis, _) = bubble_tail_info(&ann, tf, page_pts).unwrap();
        let tip_screen = tf.vis_to_screen(tip_vis);
        // Tail tip stays pinned right at the clicked point!
        assert!((tip_screen.x - 380.0).abs() < 2.0);
        assert!((tip_screen.y - 320.0).abs() < 2.0);

        // 2. Drag tail diamond handle from bottom to top edge (staying on Bubble tool!).
        assert!(state.pointer_down(hit_at(tip_screen.x, tip_screen.y), false).consumed);
        let top_target = hit_at(body.x + body.width * 0.5, body.y - 30.0);
        state.pointer_drag(top_target.point_vis, top_target.transform, PointerMods::default());
        assert!(state.pointer_up().recorded_edit);
        match state.selected_annotation().unwrap().shape {
            Shape::Bubble { tail, .. } => {
                assert_eq!(tail.side, BubbleSide::Top);
                assert!((tail.offset - 0.5).abs() < 0.05);
            }
            _ => panic!("expected bubble"),
        }

        // 3. Drag right-middle handle on Auto bubble -> smoothly upgrades to Fixed wrapping card.
        let b2 = state.selected_annotation().unwrap().visual_bounds(tf, page_pts);
        let east = tf.vis_to_screen(VisPoint::new(b2.x1, b2.center().y));
        assert!(state.pointer_down(hit_at(east.x, east.y), false).consumed);
        let narrower = hit_at(east.x - 90.0, east.y);
        state.pointer_drag(narrower.point_vis, narrower.transform, PointerMods::default());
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
}
