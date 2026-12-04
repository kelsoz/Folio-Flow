//! Annotation mode state, per-page vector storage, undo/redo history,
//! inline text editing, and sub-message handling.
//!
//! Pointer hit-testing, drag state transitions, and hover cursors live in [`pointer`].

mod pointer;
#[cfg(test)]
mod tests;

pub use pointer::make_page_hit;

use std::collections::HashMap;
use std::time::{Duration, Instant};

use iced::Point;
use iced::widget::text_editor;

use crate::engine::Granularity;

use super::bubble::{BubbleMetrics, body_tl_for_tip, layout_bubble_cached};
use super::color::{ColorPaletteState, ColorTarget};
use super::geometry::{NormPoint, PageView, VisPoint, VisRect};
use super::history::{AnnotationCommand, AnnotationHistory, CoalesceKind};
use super::interaction::{ActiveDrag, ActiveTextEdit, TextEditTarget};
use super::model::{Annotation, AnnotationId, AnnotationStyle, PageSourceId, Shape, TextKind};
use super::pdf_sync::LoadedDocumentAnnotations;
use super::rasterize::AnnotationExportSnapshot;
use super::tool::{ToolDescriptor, ToolId};
use crate::engine::NormalizedCrop;

/// Self-contained messages routed from `app::Message::Annotation`.
#[derive(Debug, Clone)]
pub enum AnnotationMessage {
    ToggleMode,
    SelectTool(ToolId),
    /// Click coming from a vertical rail tool button: selects the tool, or
    /// toggles the shared properties popover on a rapid double-click of an
    /// active tool that has properties.
    RailToolClicked(ToolId),
    ToggleVisible,
    SetColorFor {
        target: ColorTarget,
        rgba: [f32; 4],
    },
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
    /// Session-only collapsed state of the floating properties popover, shared
    /// across all tools while annotation mode stays open and reset when exiting.
    pub properties_collapsed: bool,
    /// Last rail tool button click timestamp for double-click detection.
    last_tool_click: Option<(ToolId, Instant)>,
    /// Last tool that displayed a properties popover, retained briefly so the
    /// card can smoothly tuck into the rail even when switching to `ToolId::Select`.
    last_popover_tool: Option<ToolId>,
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
            properties_collapsed: false,
            last_tool_click: None,
            last_popover_tool: None,
        }
    }
}

impl AnnotationState {
    /// Widget ID for focusing the inline text annotation input.
    pub const TEXT_FIELD: &'static str = "annotation-text-input";

    pub(super) fn allocate_id(&mut self) -> AnnotationId {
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
        self.properties_collapsed = false;
        self.last_tool_click = None;
        self.last_popover_tool = None;
        self.active_tool = ToolId::Select;
        self.next_id = 1;
    }

    pub fn has_any_annotations(&self) -> bool {
        self.annotations.values().any(|list| !list.is_empty())
    }

    pub fn is_dirty(&self) -> bool {
        self.history.is_dirty()
            || (self.has_any_annotations() && self.visible != self.saved_visible)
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

    /// Produces a slot-indexed snapshot with user rotations and crops baked in,
    /// ready for engine-thread export, printing, or PDF saving.
    pub fn export_snapshot(
        &self,
        sources: &[u32],
        rotation_of: impl Fn(u32) -> u8,
        crop_of: impl Fn(u32) -> NormalizedCrop,
        page_points_of: impl Fn(u32) -> iced::Size,
    ) -> AnnotationExportSnapshot {
        let mut pages = HashMap::new();
        for (slot, &source) in sources.iter().enumerate() {
            if let Some(list) = self.annotations.get(&source)
                && !list.is_empty()
            {
                let turns = rotation_of(source);
                let crop = crop_of(source);
                let page_points = page_points_of(slot as u32);
                let baked: Vec<Annotation> = list
                    .iter()
                    .map(|ann| ann.baked(turns, crop, page_points))
                    .collect();
                pages.insert(slot as u32, baked);
            }
        }
        AnnotationExportSnapshot {
            visible: self.visible,
            pages,
        }
    }

    /// Re-indexes annotations to match the newly saved `0..saved_sources.len()` page
    /// order with baked rotations and crops, and resets dirty/undo history (mirroring `EditState::reset`).
    pub fn remap_after_save(
        &mut self,
        saved_sources: &[u32],
        rotation_of: impl Fn(u32) -> u8,
        crop_of: impl Fn(u32) -> NormalizedCrop,
        page_points_of: impl Fn(u32) -> iced::Size,
    ) {
        let snapshot = self.export_snapshot(saved_sources, rotation_of, crop_of, page_points_of);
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
                | ActiveDrag::ResizeBubbleTail { source, .. }
                | ActiveDrag::Rotate { source, .. },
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
            && (self.active_tool.is_pointer() || selected.tool_id() == self.active_tool)
        {
            return selected.style;
        }
        self.style_for(self.active_tool)
    }

    /// Whether the currently active tool or selection exposes configurable properties.
    pub fn active_tool_has_properties(&self) -> bool {
        self.property_descriptor().is_some()
    }

    /// Descriptor to render inside the properties popover: uses the active
    /// property-bearing tool, or falls back to the most recent one while the
    /// popover is finishing its tuck-into-rail collapse animation.
    pub fn popover_display_descriptor(&self) -> Option<&'static ToolDescriptor> {
        self.property_descriptor()
            .or_else(|| self.last_popover_tool.map(ToolId::descriptor))
    }

    /// Context-aware popover rule (3C).
    #[allow(dead_code)]
    pub fn should_show_properties(&self) -> bool {
        self.mode_open && !self.properties_collapsed && self.active_tool_has_properties()
    }

    /// Returns `true` when `mode_open` changed and the toolbar spring should retarget.
    pub fn toggle_mode(&mut self) -> UpdateEffect {
        let mut recorded_edit = false;
        let mut focus_document = false;
        self.history.break_coalesce();
        self.mode_open = !self.mode_open;
        self.last_tool_click = None;
        if self.mode_open {
            // Reset session-only collapsed state whenever re-entering annotation mode.
            self.properties_collapsed = false;
        } else {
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
        self.history.break_coalesce();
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
        self.history.break_coalesce();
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

    /// Nudges the selected annotation by `(dx_px, dy_px)` and records or coalesces
    /// an undo step. Returns `true` only when a brand-new undo step was pushed.
    pub fn nudge_selected(&mut self, view: PageView, dx_px: f32, dy_px: f32) -> bool {
        let Some((source, id)) = self.selected else {
            return false;
        };
        let paper = view.paper_frame();
        let (dx, dy) = view.screen_delta_to_paper_vis(dx_px, dy_px);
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
        let after = before.translated(paper, dx, dy);
        *slot = after.clone();
        self.history
            .push_coalesced(source, before, after, CoalesceKind::Nudge)
    }

    /// Opens an inline native-IME multiline text/bubble editor at `anchor`.
    #[allow(clippy::too_many_arguments)]
    pub fn begin_text_edit(
        &mut self,
        source: PageSourceId,
        anchor: NormPoint,
        kind: TextKind,
        target: TextEditTarget,
        editing_id: Option<AnnotationId>,
        content: String,
        style: AnnotationStyle,
        page_rotation: u8,
        initial_rotation: f32,
    ) {
        if !self.visible {
            self.visible = true;
        }
        self.history.break_coalesce();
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
            page_rotation,
            initial_rotation,
        });
    }

    /// Inserts an image annotation centered at `center_screen` on `source`,
    /// preserving aspect ratio and clamping within the page bounds.
    /// Leaves the newly inserted annotation unselected (consistent with all tools).
    #[allow(clippy::too_many_arguments)]
    pub fn insert_image_annotation(
        &mut self,
        source: PageSourceId,
        view: PageView,
        center_screen: iced::Point,
        width: u32,
        height: u32,
        png: super::image_store::ImageBytes,
    ) -> bool {
        if width == 0
            || height == 0
            || view.page_points.width <= 0.0
            || view.page_points.height <= 0.0
        {
            return false;
        }
        if !self.visible {
            self.visible = true;
        }
        self.history.break_coalesce();
        self.cancel_drag();

        let paper = view.paper_frame();
        let center_vis = view.screen_to_paper_vis(center_screen);
        let tf = paper;
        let page_points = paper.page_points;
        let upright_rotation = view.upright_paper_angle();

        let aspect = tf.aspect().max(1e-4);
        // Natural size at 96 DPI -> 72 pt, capped to 48% of page width/height while preserving ratio.
        let mut w_pt = width as f32 * 0.75;
        let mut h_pt = height as f32 * 0.75;
        let max_w = (page_points.width * 0.48).max(48.0);
        let max_h = (page_points.height * 0.48).max(48.0);
        let scale_down = (max_w / w_pt).min(max_h / h_pt).min(1.0);
        w_pt *= scale_down;
        h_pt *= scale_down;
        let min_side = 48.0_f32
            .min(page_points.width * 0.4)
            .min(page_points.height * 0.4);
        let current_max = w_pt.max(h_pt);
        if current_max < min_side && current_max > 0.0 {
            let up = min_side / current_max;
            w_pt *= up;
            h_pt *= up;
        }

        let w_vis = (w_pt / page_points.height).min(aspect * 0.96);
        let h_vis = (h_pt / page_points.height).min(0.96);
        let half_w = w_vis * 0.5;
        let half_h = h_vis * 0.5;
        let cx = center_vis.x.clamp(half_w, (aspect - half_w).max(half_w));
        let cy = center_vis.y.clamp(half_h, (1.0 - half_h).max(half_h));

        let a = tf.vis_to_norm(VisPoint::new(cx - half_w, cy - half_h));
        let b = tf.vis_to_norm(VisPoint::new(cx + half_w, cy + half_h));
        let id = self.allocate_id();
        let ann = Annotation {
            id,
            shape: Shape::Image {
                a,
                b,
                width,
                height,
                png,
            },
            style: AnnotationStyle::default_shape(),
            rotation: upright_rotation,
        };
        self.annotations
            .entry(source)
            .or_default()
            .push(ann.clone());
        self.selected = None;
        self.history.push(AnnotationCommand::Add { source, ann });
        true
    }

    /// Inserts a pasted plain-text annotation centered at `center_screen` on `source`.
    /// Short snippets become `TextKind::Point`; long paragraphs become a wrapped `TextKind::Area`.
    pub fn insert_pasted_text_annotation(
        &mut self,
        source: PageSourceId,
        view: PageView,
        center_screen: iced::Point,
        content: String,
    ) -> bool {
        let normalized = content.replace("\r\n", "\n");
        if normalized.trim().is_empty()
            || view.page_points.width <= 0.0
            || view.page_points.height <= 0.0
        {
            return false;
        }
        if !self.visible {
            self.visible = true;
        }
        self.history.break_coalesce();
        self.cancel_drag();

        let paper = view.paper_frame();
        let center_vis = view.screen_to_paper_vis(center_screen);
        let tf = paper;
        let upright_rotation = view.upright_paper_angle();

        let style = self.style_for(ToolId::Text);
        let aspect = tf.aspect().max(1e-4);
        let font_px = tf.stroke_px(style.font_size);
        let is_long = normalized.lines().any(|line| line.chars().count() > 42);

        let shape = if is_long {
            let wrap_w_vis = (aspect * 0.55).min(aspect * 0.9);
            let wrap_w_px = wrap_w_vis * tf.rect.height.max(1.0);
            let measured = super::model::measure_text_px(
                &normalized,
                font_px,
                wrap_w_px,
                style.line_height,
                style.paragraph_spacing,
            );
            let h_vis = tf
                .px_to_vis(measured.height.max(font_px * style.line_height))
                .min(0.85);
            let half_w = wrap_w_vis * 0.5;
            let half_h = h_vis * 0.5;
            let cx = center_vis.x.clamp(half_w, (aspect - half_w).max(half_w));
            let cy = center_vis.y.clamp(half_h, (1.0 - half_h).max(half_h));
            Shape::Text {
                anchor: tf.vis_to_norm(VisPoint::new(cx - half_w, cy - half_h)),
                kind: TextKind::Area {
                    end: tf.vis_to_norm(VisPoint::new(cx + half_w, cy + half_h)),
                },
                content: normalized,
            }
        } else {
            let measured = super::model::measure_text_px(
                &normalized,
                font_px,
                f32::INFINITY,
                style.line_height,
                style.paragraph_spacing,
            );
            let w_vis = tf.px_to_vis(measured.width).min(aspect * 0.9);
            let h_vis = tf.px_to_vis(measured.height).min(0.9);
            let half_w = w_vis * 0.5;
            let half_h = h_vis * 0.5;
            let cx = center_vis.x.clamp(half_w, (aspect - half_w).max(half_w));
            let cy = center_vis.y.clamp(half_h, (1.0 - half_h).max(half_h));
            Shape::Text {
                anchor: tf.vis_to_norm(VisPoint::new(cx - half_w, cy - half_h)),
                kind: TextKind::Point,
                content: normalized,
            }
        };

        let id = self.allocate_id();
        let ann = Annotation {
            id,
            shape,
            style,
            rotation: upright_rotation,
        };
        self.annotations
            .entry(source)
            .or_default()
            .push(ann.clone());
        self.selected = None;
        self.history.push(AnnotationCommand::Add { source, ann });
        true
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
                paper,
            } => {
                let anchor = if matches!(edit.kind, TextKind::Point)
                    && let Some(tip) = pinned_tip
                {
                    let font_px = paper.stroke_px(edit.style.font_size).max(1.0);
                    let m = BubbleMetrics::for_font(font_px);
                    let layout = layout_bubble_cached(&content, font_px, None, 0.0);
                    let tl_screen =
                        body_tl_for_tip(paper.norm_to_screen(tip), layout.body_size, tail, m);
                    paper.screen_to_norm(tl_screen)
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
                            rotation: before.rotation,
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
                    rotation: edit.initial_rotation,
                };
                self.annotations
                    .entry(edit.source)
                    .or_default()
                    .push(ann.clone());
                self.selected = None;
                self.history.push(AnnotationCommand::Add {
                    source: edit.source,
                    ann,
                });
                true
            }
        }
    }

    /// Applies an [`AnnotationMessage`].
    pub fn update(&mut self, message: AnnotationMessage) -> UpdateEffect {
        let mut effect = UpdateEffect::default();
        match message {
            AnnotationMessage::ToggleMode => return self.toggle_mode(),
            AnnotationMessage::SelectTool(tool) => {
                if tool.descriptor().is_ready() {
                    self.history.break_coalesce();
                    if self.text_edit.is_some() {
                        effect.recorded_edit = self.commit_text_edit();
                        effect.focus_document = true;
                    }
                    self.cancel_drag();
                    self.active_tool = tool;
                    if let Some(d) = self.property_descriptor() {
                        self.last_popover_tool = Some(d.id);
                    }
                    self.last_tool_click = None;
                }
            }
            AnnotationMessage::RailToolClicked(tool) => {
                const DOUBLE_CLICK_WINDOW: Duration = Duration::from_millis(450);
                if tool.descriptor().is_ready() {
                    let now = Instant::now();
                    let was_active = self.active_tool == tool;
                    let is_double_click = was_active
                        && self.last_tool_click.is_some_and(|(prev_tool, prev_at)| {
                            prev_tool == tool && now.duration_since(prev_at) <= DOUBLE_CLICK_WINDOW
                        });

                    self.history.break_coalesce();
                    if self.text_edit.is_some() {
                        effect.recorded_edit = self.commit_text_edit();
                        effect.focus_document = true;
                    }
                    self.cancel_drag();
                    self.active_tool = tool;
                    if let Some(d) = self.property_descriptor() {
                        self.last_popover_tool = Some(d.id);
                    }

                    if is_double_click && self.active_tool_has_properties() {
                        self.properties_collapsed = !self.properties_collapsed;
                        self.last_tool_click = None;
                    } else {
                        self.last_tool_click = Some((tool, now));
                    }
                }
            }
            AnnotationMessage::ToggleVisible => {
                self.history.break_coalesce();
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
                    ColorTarget::Stroke => self.mutate_active_style(None, |s| s.color = rgba),
                    ColorTarget::Fill => self.mutate_active_style(None, |s| s.fill_color = rgba),
                };
            }
            AnnotationMessage::SetStrokeWidth(width) => {
                let caps = self.property_descriptor().map(|d| d.capabilities);
                let range = caps.and_then(|c| c.stroke_width).unwrap_or((1.0, 36.0));
                let allow_zero = caps.is_some_and(|c| c.fill) && self.active_style().fill_enabled;
                let min_stroke = if allow_zero { 0.0 } else { range.0 };
                let clamped = width.clamp(min_stroke, range.1);
                effect.recorded_edit = self
                    .mutate_active_style(Some(CoalesceKind::StrokeWidth), |s| {
                        s.stroke_width = clamped
                    });
            }
            AnnotationMessage::SetCornerRadius(radius) => {
                let range = self
                    .property_descriptor()
                    .and_then(|d| d.capabilities.corner_radius)
                    .unwrap_or((0.0, 48.0));
                let clamped = radius.clamp(range.0, range.1);
                effect.recorded_edit = self
                    .mutate_active_style(Some(CoalesceKind::CornerRadius), |s| {
                        s.corner_radius = clamped
                    });
            }
            AnnotationMessage::SetOpacity(opacity) => {
                let clamped = opacity.clamp(0.1, 1.0);
                effect.recorded_edit =
                    self.mutate_active_style(Some(CoalesceKind::Opacity), |s| s.opacity = clamped);
            }
            AnnotationMessage::ToggleFill(enabled) => {
                let min_stroke = self
                    .property_descriptor()
                    .and_then(|d| d.capabilities.stroke_width.map(|(min, _)| min))
                    .unwrap_or(1.0);
                effect.recorded_edit = self.mutate_active_style(None, |s| {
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
                effect.recorded_edit = self
                    .mutate_active_style(Some(CoalesceKind::FontSize), |s| s.font_size = clamped);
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
    /// or coalescing an undo step when a committed annotation actually changed)
    /// and the remembered per-tool preset.
    fn mutate_active_style(
        &mut self,
        coalesce: Option<CoalesceKind>,
        apply: impl Fn(&mut AnnotationStyle),
    ) -> bool {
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

        let tool_to_update = if self.active_tool.is_pointer() {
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
            && (active_tool.is_pointer() || slot.tool_id() == active_tool)
        {
            let before = slot.clone();
            apply(&mut slot.style);
            if *slot != before {
                let after = slot.clone();
                return match coalesce {
                    Some(kind) => self.history.push_coalesced(source, before, after, kind),
                    None => {
                        self.history.push(AnnotationCommand::Replace {
                            source,
                            before,
                            after,
                        });
                        true
                    }
                };
            }
        }
        false
    }

    #[cfg(test)]
    pub fn total_count(&self) -> usize {
        self.annotations.values().map(Vec::len).sum()
    }
}
