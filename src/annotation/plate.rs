//! Page picture and annotation ink share one placement.
//!
//! Iced's `Frame::with_clip` opens a new frame with an identity transform, so a
//! clip cannot follow a rotation or scale. A resting page, a reorder slide, and
//! a drag ghost are only translations: the picture rectangle already includes
//! that offset, and vector ink is clipped to it. A rotating or scaling page is
//! a snapshot, the same way the PDF bitmap is. Ink is rasterized to that page
//! rectangle and submitted with `draw_image` inside the picture's transform, so
//! pixels outside the page do not exist to swing into view.

use iced::advanced::image;
use iced::widget::canvas::Frame;

use super::geometry::PageView;
use super::model::{Annotation, PageSourceId};
use super::rasterize::page_ink_image;
use super::render::draw_thumbnail_annotations;
use super::state::AnnotationState;

/// Vector ink for a thumbnail whose picture rectangle is already the placement.
pub fn paint_still_thumbnail(
    frame: &mut Frame,
    state: &AnnotationState,
    source: PageSourceId,
    view: PageView,
) -> bool {
    draw_thumbnail_annotations(frame, state, source, view)
}

/// Ink for a page whose rigid transform is already active on `frame`.
///
/// `view.rect` is the picture rectangle in that local space. The returned image
/// is exactly that rectangle, so it receives the same rotate and scale as the PDF.
pub fn paint_rigid_ink(
    frame: &mut Frame,
    state: &AnnotationState,
    source: PageSourceId,
    view: PageView,
    opacity: f32,
) {
    if !state.visible || opacity <= 0.001 {
        return;
    }
    let Some(list) = state.page_annotations(source) else {
        return;
    };
    paint_rigid_ink_list(frame, list, view, opacity);
}

pub fn paint_rigid_ink_list(
    frame: &mut Frame,
    annotations: &[Annotation],
    view: PageView,
    opacity: f32,
) {
    if annotations.is_empty() || opacity <= 0.001 {
        return;
    }
    let Some(handle) = page_ink_image(annotations, view) else {
        return;
    };
    frame.draw_image(
        view.rect,
        image::Image::new(handle).opacity(opacity.clamp(0.0, 1.0)),
    );
}
