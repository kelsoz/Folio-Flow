//! Lossless + 100%-faithful PDF persistence for Folio Flow annotations.
//!
//! Each annotated page receives ONE standard ISO 32000-1 `Stamp` annotation marked
//! `ReadOnly + Locked` carrying a high-DPI (216 DPI) transparent tight-bounds
//! appearance bitmap so every external PDF viewer (Chrome, Edge, Preview, Acrobat,
//! WeChat, Print) renders bubbles, Gaussian shadows, inline pill badges, CJK text,
//! and rounded rectangles with 100% pixel fidelity while keeping text underneath
//! selectable.
//!
//! Lossless vector JSON is stored inside the document-level PDF attachment
//! (`folio-flow-annotations-index.v1.json`) rather than Stamp `/Contents`, so external
//! viewers like Chrome never show raw JSON hover tooltips over annotated regions.
//! Each Folio Flow Stamp is tagged via `/T` (`"Folio Flow"`) so reopening strips our
//! static Stamp cleanly in memory (zero double-rendering, third-party Stamps untouched).

use std::collections::HashMap;

use iced::{Rectangle, Size};
use pdfium_render::prelude::*;
use serde::{Deserialize, Serialize};

use super::model::{Annotation, PageSourceId};
use super::rasterize::{AnnotationExportSnapshot, render_annotations_tight_pixmap};

/// Creator (`/T`) tag identifying Stamp annotations owned by Folio Flow's layer.
/// Keeping `/Contents` empty prevents Chrome/Edge/Acrobat hover tooltips.
const FOLIO_STAMP_CREATOR: &str = "Folio Flow";
/// Lightweight PDF attachment indexing which pages carry Folio Flow Stamp layers and
/// carrying the lossless vector annotation payloads (`O(1)` fast path on open).
const FOLIO_INDEX_ATTACHMENT: &str = "folio-flow-annotations-index.v1.json";

/// Fast-path index + lossless annotation payload embedded as a PDF attachment.
#[derive(Debug, Clone, Serialize, Deserialize)]
struct AnnotationIndexAttachment {
    #[serde(default)]
    pages: Vec<u32>,
    #[serde(default = "default_true")]
    visible: bool,
    #[serde(default, skip_serializing_if = "HashMap::is_empty")]
    page_annotations: HashMap<u32, Vec<Annotation>>,
}

fn default_true() -> bool {
    true
}

/// Lossless annotations extracted from a PDF document on open.
#[derive(Debug, Clone, Default)]
pub struct LoadedDocumentAnnotations {
    pub visible: bool,
    pub pages: HashMap<PageSourceId, Vec<Annotation>>,
}

impl LoadedDocumentAnnotations {
    pub fn empty() -> Self {
        Self {
            visible: true,
            pages: HashMap::new(),
        }
    }
}

fn read_annotation_index(document: &PdfDocument) -> Option<AnnotationIndexAttachment> {
    for attachment in document.attachments().iter() {
        if attachment.name() == FOLIO_INDEX_ATTACHMENT {
            if let Ok(bytes) = attachment.save_to_bytes()
                && let Ok(index) = serde_json::from_slice::<AnnotationIndexAttachment>(&bytes)
            {
                return Some(index);
            }
            return Some(AnnotationIndexAttachment {
                pages: Vec::new(),
                visible: true,
                page_annotations: HashMap::new(),
            });
        }
    }
    None
}

fn remove_annotation_index(document: &mut PdfDocument) {
    let mut indices = Vec::new();
    for (idx, attachment) in document.attachments().iter().enumerate() {
        if attachment.name() == FOLIO_INDEX_ATTACHMENT {
            indices.push(idx as PdfAttachmentIndex);
        }
    }
    for idx in indices.into_iter().rev() {
        let _ = document.attachments_mut().delete_at_index(idx);
    }
}

fn strip_folio_stamps_from_page(document: &mut PdfDocument, page_idx: PdfPageIndex) -> bool {
    let Ok(mut page) = document.pages_mut().get(page_idx) else {
        return false;
    };

    let mut to_remove = Vec::new();
    for (ann_idx, ann) in page.annotations().iter().enumerate() {
        if ann.annotation_type() == PdfPageAnnotationType::Stamp
            && ann.creator().as_deref() == Some(FOLIO_STAMP_CREATOR)
        {
            to_remove.push(ann_idx);
        }
    }

    let had_folio_stamp = !to_remove.is_empty();
    let annotations = page.annotations_mut();
    for ann_idx in to_remove.into_iter().rev() {
        if let Ok(ann) = annotations.get(ann_idx as PdfPageAnnotationIndex) {
            let _ = annotations.delete_annotation(ann);
        }
    }
    had_folio_stamp
}

/// Extracts all Folio Flow lossless annotations from `document` and removes our
/// tagged static Stamp annotations from the in-memory document so Folio Flow renders
/// only its live vector layer (zero double-rendering, eye toggle stays authoritative,
/// third-party PDF annotations remain untouched).
///
/// Uses an `O(1)` PDF attachment index so unannotated PDFs (even 150 MB+ files) parse
/// zero pages on open, and annotated PDFs only touch the pages that actually carry
/// annotations (falling back to a full scan only if an external editor moved pages).
pub fn extract_and_strip_annotations(document: &mut PdfDocument) -> LoadedDocumentAnnotations {
    let Some(index) = read_annotation_index(document) else {
        return LoadedDocumentAnnotations::empty();
    };

    let mut loaded = LoadedDocumentAnnotations {
        visible: index.visible,
        pages: HashMap::new(),
    };
    let page_count = document.pages().len();

    let mut scanned = std::collections::HashSet::new();
    let mut found_pages = 0usize;
    for &slot in &index.pages {
        if (slot as usize) < (page_count as usize)
            && scanned.insert(slot)
            && strip_folio_stamps_from_page(document, slot as PdfPageIndex)
        {
            found_pages += 1;
        }
    }

    // If an external PDF tool reordered pages so some indexed Stamps moved,
    // scan the remaining pages to strip them cleanly.
    if found_pages < index.pages.len() {
        for page_idx in 0..page_count {
            if scanned.contains(&(page_idx as u32)) {
                continue;
            }
            let _ = strip_folio_stamps_from_page(document, page_idx);
        }
    }

    for (slot, anns) in index.page_annotations {
        if (slot as usize) < (page_count as usize) && !anns.is_empty() {
            loaded.pages.insert(slot, anns);
        }
    }

    // Always strip the index attachment from the in-memory document as well so
    // saving after deleting all annotations never leaves a stale index behind.
    remove_annotation_index(document);

    loaded
}

/// Strips any pre-existing Folio Flow Stamp layers from `document` and embeds fresh
/// per-page ReadOnly+Locked Stamp annotations carrying the tight-bounds high-DPI
/// appearance bitmap, plus the document-level lossless vector JSON attachment.
pub fn apply_annotations_to_document(
    document: &mut PdfDocument,
    snapshot: &AnnotationExportSnapshot,
    dpi: f32,
) -> Result<(), String> {
    // First remove any old Folio Flow Stamp layers and index cleanly.
    let _ = extract_and_strip_annotations(document);
    remove_annotation_index(document);

    if !snapshot.has_any_annotations() {
        return Ok(());
    }

    let mut written_pages = Vec::new();
    let mut written_annotations: HashMap<u32, Vec<Annotation>> = HashMap::new();
    let page_count = document.pages().len();
    for page_idx in 0..page_count {
        let slot = page_idx as u32;
        let Some(annotations) = snapshot.pages.get(&slot).filter(|list| !list.is_empty()) else {
            continue;
        };

        let page_points = {
            let page = document.pages().get(page_idx).map_err(|e| e.to_string())?;
            Size::new(page.width().value, page.height().value)
        };

        let Some((crop_vis, pixmap)) =
            render_annotations_tight_pixmap(annotations, page_points, dpi)
        else {
            continue;
        };

        // Convert premultiplied RGBA8 tiny-skia pixmap -> straight BGRA8 with 2-ring
        // RGB edge dilation into transparent border pixels so PDF `/SMask` bilinear
        // interpolation in external viewers never exhibits dark or bright fringes.
        let width = pixmap.width() as Pixels;
        let height = pixmap.height() as Pixels;
        let mut bgra = premultiplied_rgba_to_straight_bgra(
            pixmap.data(),
            pixmap.width() as usize,
            pixmap.height() as usize,
        );

        let bitmap = PdfBitmap::from_bytes(width, height, PdfBitmapFormat::BGRA, &mut bgra)
            .map_err(|e| e.to_string())?;
        let mut image_object = PdfPageImageObject::new(document).map_err(|e| e.to_string())?;
        image_object
            .set_bitmap(&bitmap)
            .map_err(|e| e.to_string())?;

        let mut page = document
            .pages_mut()
            .get(page_idx)
            .map_err(|e| e.to_string())?;

        // Map visual top-left crop rect corners into PDFium's exact page user-space
        // (automatically handling /Rotate 0/90/180/270 and non-zero CropBox origins!).
        let (matrix, bounds) = visual_rect_to_pdf_transform(&page, crop_vis);
        image_object
            .transform(
                matrix[0], matrix[1], matrix[2], matrix[3], matrix[4], matrix[5],
            )
            .map_err(|e| e.to_string())?;

        let mut stamp = page
            .annotations_mut()
            .create_stamp_annotation()
            .map_err(|e| e.to_string())?;
        stamp.set_bounds(bounds).map_err(|e| e.to_string())?;
        // Tag ownership via `/T` and intentionally leave `/Contents` unset so Chrome
        // and other PDF viewers never pop up raw JSON tooltips on hover.
        stamp
            .set_creator(FOLIO_STAMP_CREATOR)
            .map_err(|e| e.to_string())?;
        stamp.set_is_read_only(true).map_err(|e| e.to_string())?;
        stamp.set_is_locked(true).map_err(|e| e.to_string())?;
        stamp
            .set_is_printed(snapshot.visible)
            .map_err(|e| e.to_string())?;
        stamp
            .set_is_hidden(!snapshot.visible)
            .map_err(|e| e.to_string())?;
        stamp
            .objects_mut()
            .add_image_object(image_object)
            .map_err(|e| e.to_string())?;

        page.regenerate_content().map_err(|e| e.to_string())?;
        written_pages.push(slot);
        written_annotations.insert(slot, annotations.clone());
    }

    if !written_pages.is_empty() {
        let index = AnnotationIndexAttachment {
            pages: written_pages,
            visible: snapshot.visible,
            page_annotations: written_annotations,
        };
        let index_bytes = serde_json::to_vec(&index).map_err(|e| e.to_string())?;
        document
            .attachments_mut()
            .create_attachment_from_bytes(FOLIO_INDEX_ATTACHMENT, &index_bytes)
            .map_err(|e| e.to_string())?;
    }

    Ok(())
}

/// Converts premultiplied RGBA8 pixels into straight BGRA8 for PDFium image objects,
/// then performs 2-ring RGB edge dilation into `alpha == 0` pixels adjacent to
/// non-transparent pixels. Because PDF stores RGB and `/SMask` as separate streams,
/// bleeding edge colors into transparent neighbors eliminates dark/bright bilinear
/// halos around white bubbles and colored strokes in Chrome, Edge, Preview, and Acrobat.
fn premultiplied_rgba_to_straight_bgra(rgba: &[u8], width: usize, height: usize) -> Vec<u8> {
    let pixel_count = width * height;
    let mut bgra = vec![0_u8; pixel_count * 4];
    let mut seeded = vec![false; pixel_count];

    for (i, px) in rgba.as_chunks::<4>().0.iter().enumerate() {
        let base = i * 4;
        let a = px[3];
        if a == 0 {
            bgra[base] = 255;
            bgra[base + 1] = 255;
            bgra[base + 2] = 255;
            bgra[base + 3] = 0;
        } else if a == 255 {
            bgra[base] = px[2];
            bgra[base + 1] = px[1];
            bgra[base + 2] = px[0];
            bgra[base + 3] = 255;
            seeded[i] = true;
        } else {
            let a32 = u32::from(a);
            let r = ((u32::from(px[0]) * 255 + a32 / 2) / a32).min(255) as u8;
            let g = ((u32::from(px[1]) * 255 + a32 / 2) / a32).min(255) as u8;
            let b = ((u32::from(px[2]) * 255 + a32 / 2) / a32).min(255) as u8;
            bgra[base] = b;
            bgra[base + 1] = g;
            bgra[base + 2] = r;
            bgra[base + 3] = a;
            seeded[i] = true;
        }
    }

    if width == 0 || height == 0 {
        return bgra;
    }

    // Two morphological dilation rings propagate nearest straight BGR into `a == 0` neighbors.
    let mut next_seeded = seeded.clone();
    for _ in 0..2 {
        let mut changed = false;
        for y in 0..height {
            let row = y * width;
            for x in 0..width {
                let idx = row + x;
                if seeded[idx] {
                    continue;
                }
                let mut sum_b = 0_u32;
                let mut sum_g = 0_u32;
                let mut sum_r = 0_u32;
                let mut count = 0_u32;

                let y0 = y.saturating_sub(1);
                let y1 = (y + 1).min(height - 1);
                let x0 = x.saturating_sub(1);
                let x1 = (x + 1).min(width - 1);
                for ny in y0..=y1 {
                    let nrow = ny * width;
                    for nx in x0..=x1 {
                        let nidx = nrow + nx;
                        if seeded[nidx] {
                            let nb = nidx * 4;
                            sum_b += u32::from(bgra[nb]);
                            sum_g += u32::from(bgra[nb + 1]);
                            sum_r += u32::from(bgra[nb + 2]);
                            count += 1;
                        }
                    }
                }
                if let Some(avg_b) = (sum_b + count / 2).checked_div(count) {
                    let base = idx * 4;
                    bgra[base] = avg_b as u8;
                    bgra[base + 1] = ((sum_g + count / 2) / count) as u8;
                    bgra[base + 2] = ((sum_r + count / 2) / count) as u8;
                    next_seeded[idx] = true;
                    changed = true;
                }
            }
        }
        if !changed {
            break;
        }
        seeded.copy_from_slice(&next_seeded);
    }

    bgra
}

/// Maps a visual top-left rectangle (`crop_vis`, in PDF points) into:
/// - `[a, b, c, d, e, f]` affine matrix mapping unit `[0,1]x[0,1]` PDF image coords
///   onto the exact page user-space quad;
/// - `PdfRect` bounding that quad in page user-space.
///
/// Recovers the exact analytical floating-point basis from three integer-pixel probes
/// with adaptive scale clamping so fractional coordinates suffer zero pixel-rounding
/// jitter and oversized architectural CAD sheets never overflow `c_int`.
fn visual_rect_to_pdf_transform(page: &PdfPage, crop_vis: Rectangle) -> ([f32; 6], PdfRect) {
    let max_dim = page.width().value.max(page.height().value).max(1.0);
    let scale = (1_000_000.0 / max_dim).clamp(1.0, 64.0).floor().max(1.0);
    const SPAN_PX: Pixels = 4096;
    let span_pt = SPAN_PX as f32 / scale;
    let config = PdfRenderConfig::new().scale_page_by_factor(scale);

    let probe = |px: Pixels, py: Pixels| -> Option<(f32, f32)> {
        page.pixels_to_points(px, py, &config)
            .ok()
            .map(|(x, y)| (x.value, y.value))
    };

    let (origin, x_axis, y_axis) = match (probe(0, 0), probe(SPAN_PX, 0), probe(0, SPAN_PX)) {
        (Some(o), Some(px), Some(py)) => (
            o,
            (
                ((px.0 - o.0) / span_pt).round(),
                ((px.1 - o.1) / span_pt).round(),
            ),
            (
                ((py.0 - o.0) / span_pt).round(),
                ((py.1 - o.1) / span_pt).round(),
            ),
        ),
        _ => ((0.0, page.height().value), (1.0, 0.0), (0.0, -1.0)),
    };

    let to_pdf = |vx: f32, vy: f32| -> (f32, f32) {
        (
            origin.0 + x_axis.0 * vx + y_axis.0 * vy,
            origin.1 + x_axis.1 * vx + y_axis.1 * vy,
        )
    };

    let bl = to_pdf(crop_vis.x, crop_vis.y + crop_vis.height);
    let br = to_pdf(crop_vis.x + crop_vis.width, crop_vis.y + crop_vis.height);
    let tl = to_pdf(crop_vis.x, crop_vis.y);
    let tr = to_pdf(crop_vis.x + crop_vis.width, crop_vis.y);

    let matrix = [
        br.0 - bl.0,
        br.1 - bl.1,
        tl.0 - bl.0,
        tl.1 - bl.1,
        bl.0,
        bl.1,
    ];

    let min_x = bl.0.min(br.0).min(tl.0).min(tr.0);
    let max_x = bl.0.max(br.0).max(tl.0).max(tr.0);
    let min_y = bl.1.min(br.1).min(tl.1).min(tr.1);
    let max_y = bl.1.max(br.1).max(tl.1).max(tr.1);

    let bounds = PdfRect::new(
        PdfPoints::new(min_y),
        PdfPoints::new(min_x),
        PdfPoints::new(max_y),
        PdfPoints::new(max_x),
    );
    (matrix, bounds)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::annotation::bubble::BubbleTail;
    use crate::annotation::geometry::NormPoint;
    use crate::annotation::model::{AnnotationId, AnnotationStyle, Shape, TextKind};
    use crate::annotation::rasterize::STAMP_DPI;

    fn bind_test_pdfium() -> &'static Pdfium {
        crate::engine::shared_pdfium()
    }

    #[test]
    fn pdf_stamp_layer_renders_faithfully_for_external_viewers_and_round_trips_losslessly() {
        let pdfium = bind_test_pdfium();
        let mut doc = pdfium.create_new_pdf().unwrap();
        let _ = doc
            .pages_mut()
            .create_page_at_end(PdfPagePaperSize::a4())
            .unwrap();

        let original_anns = vec![
            Annotation {
                id: AnnotationId(1),
                shape: Shape::Rect {
                    a: NormPoint::new(0.15, 0.15),
                    b: NormPoint::new(0.55, 0.30),
                },
                style: AnnotationStyle {
                    corner_radius: 14.0,
                    fill_enabled: true,
                    stroke_width: 0.0,
                    ..AnnotationStyle::default_shape()
                },
                rotation: 0.0,
            },
            Annotation {
                id: AnnotationId(2),
                shape: Shape::Bubble {
                    anchor: NormPoint::new(0.20, 0.50),
                    kind: TextKind::Point,
                    tail: BubbleTail::default(),
                    content: "核对数据 [关键] [[已完成]]".into(),
                },
                style: AnnotationStyle::default_bubble(),
                rotation: 0.0,
            },
        ];

        let mut pages = HashMap::new();
        pages.insert(0, original_anns.clone());
        let snapshot = AnnotationExportSnapshot {
            visible: true,
            pages,
        };

        apply_annotations_to_document(&mut doc, &snapshot, STAMP_DPI).unwrap();
        let saved_bytes = doc.save_to_bytes().unwrap();

        // Reload fresh as an external PDF viewer would.
        let mut reopened = pdfium.load_pdf_from_byte_vec(saved_bytes, None).unwrap();

        // 0. Stamp `/Contents` must stay empty so Chrome/external viewers never show raw JSON tooltips.
        {
            let page = reopened.pages().get(0).unwrap();
            let stamps: Vec<_> = page
                .annotations()
                .iter()
                .filter(|a| a.annotation_type() == PdfPageAnnotationType::Stamp)
                .collect();
            assert_eq!(stamps.len(), 1);
            assert_eq!(
                stamps[0].contents(),
                None,
                "Stamp /Contents must remain empty to avoid Chrome hover tooltips"
            );
            assert_eq!(stamps[0].creator().as_deref(), Some(FOLIO_STAMP_CREATOR));
        }

        // 1. External viewer renders the page with annotations enabled -> sees crisp pixels!
        let non_white_ext = {
            let page = reopened.pages().get(0).unwrap();
            let rendered_ext = page
                .render_with_config(
                    &PdfRenderConfig::new()
                        .set_fixed_size(595, 842)
                        .set_clear_color(PdfColor::WHITE)
                        .render_annotations(true),
                )
                .unwrap();
            rendered_ext
                .as_rgba_bytes()
                .as_chunks::<4>()
                .0
                .iter()
                .filter(|px| px[0] < 245 || px[1] < 245 || px[2] < 245)
                .count()
        };
        assert!(
            non_white_ext > 4_000,
            "external PDF viewer should see rendered Stamp annotations, got {non_white_ext} px"
        );

        // 2. Folio Flow extracts lossless JSON and strips the static Stamp in memory.
        let loaded = extract_and_strip_annotations(&mut reopened);
        assert!(loaded.visible);
        assert_eq!(loaded.pages.get(&0).unwrap(), &original_anns);

        // 3. After stripping, PDFium renders a clean white page (zero double-rendering!).
        let non_white_after = {
            let page = reopened.pages().get(0).unwrap();
            let rendered_folio = page
                .render_with_config(
                    &PdfRenderConfig::new()
                        .set_fixed_size(595, 842)
                        .set_clear_color(PdfColor::WHITE)
                        .render_annotations(true),
                )
                .unwrap();
            rendered_folio
                .as_rgba_bytes()
                .as_chunks::<4>()
                .0
                .iter()
                .filter(|px| px[0] < 245 || px[1] < 245 || px[2] < 245)
                .count()
        };
        assert_eq!(
            non_white_after, 0,
            "stripped in-memory page must not double-render static Stamp"
        );
    }

    #[test]
    fn rotated_pages_stamp_in_exact_visual_quadrant_across_all_rotations() {
        let pdfium = bind_test_pdfium();
        let rotations = [
            PdfPageRenderRotation::None,
            PdfPageRenderRotation::Degrees90,
            PdfPageRenderRotation::Degrees180,
            PdfPageRenderRotation::Degrees270,
        ];

        for rotation in rotations {
            let mut doc = pdfium.create_new_pdf().unwrap();
            {
                let mut page = doc
                    .pages_mut()
                    .create_page_at_end(PdfPagePaperSize::a4())
                    .unwrap();
                page.set_rotation(rotation);
            }

            // Solid red rectangle strictly inside the visual TOP-LEFT quadrant.
            let rect_ann = Annotation {
                id: AnnotationId(1),
                shape: Shape::Rect {
                    a: NormPoint::new(0.05, 0.05),
                    b: NormPoint::new(0.32, 0.28),
                },
                style: AnnotationStyle {
                    color: [1.0, 0.0, 0.0, 1.0],
                    fill_color: [1.0, 0.0, 0.0, 1.0],
                    fill_enabled: true,
                    stroke_width: 0.0,
                    ..AnnotationStyle::default_shape()
                },
                rotation: 0.0,
            };
            let mut pages = HashMap::new();
            pages.insert(0, vec![rect_ann.clone()]);
            let snapshot = AnnotationExportSnapshot {
                visible: true,
                pages,
            };

            apply_annotations_to_document(&mut doc, &snapshot, STAMP_DPI).unwrap();
            let bytes = doc.save_to_bytes().unwrap();
            let mut reopened = pdfium.load_pdf_from_byte_vec(bytes, None).unwrap();

            let (w, h, rgba) = {
                let page = reopened.pages().get(0).unwrap();
                let w = page.width().value.round() as u32;
                let h = page.height().value.round() as u32;
                let bmp = page
                    .render_with_config(
                        &PdfRenderConfig::new()
                            .set_fixed_size(w as Pixels, h as Pixels)
                            .set_clear_color(PdfColor::WHITE)
                            .render_annotations(true),
                    )
                    .unwrap();
                (w, h, bmp.as_rgba_bytes())
            };

            let mut tl_red = 0usize;
            let mut other_red = 0usize;
            for y in 0..h {
                for x in 0..w {
                    let idx = ((y * w + x) * 4) as usize;
                    let is_red = rgba[idx] > 180 && rgba[idx + 1] < 80 && rgba[idx + 2] < 80;
                    if is_red {
                        if x < w / 2 && y < h / 2 {
                            tl_red += 1;
                        } else {
                            other_red += 1;
                        }
                    }
                }
            }
            assert!(
                tl_red > 5_000,
                "rotation {rotation:?}: expected solid red block in visual top-left, got {tl_red} px (other={other_red})"
            );
            assert_eq!(
                other_red, 0,
                "rotation {rotation:?}: red pixels leaked outside top-left quadrant ({other_red} px)"
            );

            let loaded = extract_and_strip_annotations(&mut reopened);
            assert_eq!(loaded.pages.get(&0).unwrap(), &[rect_ann]);
        }
    }

    #[test]
    fn hidden_annotations_persist_losslessly_and_empty_save_clears_stamp() {
        let pdfium = bind_test_pdfium();
        let mut doc = pdfium.create_new_pdf().unwrap();
        let _ = doc
            .pages_mut()
            .create_page_at_end(PdfPagePaperSize::a4())
            .unwrap();

        let ann = Annotation {
            id: AnnotationId(7),
            shape: Shape::Rect {
                a: NormPoint::new(0.1, 0.1),
                b: NormPoint::new(0.5, 0.4),
            },
            style: AnnotationStyle {
                fill_enabled: true,
                ..AnnotationStyle::default_shape()
            },
            rotation: 0.0,
        };
        let mut pages = HashMap::new();
        pages.insert(0, vec![ann.clone()]);
        let hidden_snapshot = AnnotationExportSnapshot {
            visible: false,
            pages,
        };

        apply_annotations_to_document(&mut doc, &hidden_snapshot, STAMP_DPI).unwrap();
        let bytes = doc.save_to_bytes().unwrap();
        let mut reopened = pdfium.load_pdf_from_byte_vec(bytes, None).unwrap();

        // External viewer respects Hidden flag -> 0 non-white pixels.
        let non_white = {
            let page = reopened.pages().get(0).unwrap();
            let bmp = page
                .render_with_config(
                    &PdfRenderConfig::new()
                        .set_fixed_size(595, 842)
                        .set_clear_color(PdfColor::WHITE)
                        .render_annotations(true),
                )
                .unwrap();
            bmp.as_rgba_bytes()
                .as_chunks::<4>()
                .0
                .iter()
                .filter(|px| px[0] < 245 || px[1] < 245 || px[2] < 245)
                .count()
        };
        assert_eq!(
            non_white, 0,
            "hidden Stamp should not render in external viewers"
        );

        // Folio Flow recovers both `visible == false` and the full lossless annotation.
        let loaded = extract_and_strip_annotations(&mut reopened);
        assert!(!loaded.visible);
        assert_eq!(loaded.pages.get(&0).unwrap(), &[ann]);

        // Re-saving with empty annotations removes the Stamp cleanly.
        let empty = AnnotationExportSnapshot {
            visible: true,
            pages: HashMap::new(),
        };
        apply_annotations_to_document(&mut reopened, &empty, STAMP_DPI).unwrap();
        let cleaned_bytes = reopened.save_to_bytes().unwrap();
        let mut reopened2 = pdfium.load_pdf_from_byte_vec(cleaned_bytes, None).unwrap();
        assert!(read_annotation_index(&reopened2).is_none());
        let loaded2 = extract_and_strip_annotations(&mut reopened2);
        assert!(loaded2.pages.is_empty());
    }

    #[test]
    fn strip_removes_index_attachment_and_oversized_cad_page_transforms_without_overflow() {
        let pdfium = bind_test_pdfium();
        let mut doc = pdfium.create_new_pdf().unwrap();
        // 14,400 x 10,800 pt architectural sheet (200 x 150 inches).
        let _ = doc
            .pages_mut()
            .create_page_at_end(PdfPagePaperSize::new_custom(
                PdfPoints::new(14_400.0),
                PdfPoints::new(10_800.0),
            ))
            .unwrap();

        let ann = Annotation {
            id: AnnotationId(42),
            shape: Shape::Rect {
                a: NormPoint::new(0.1, 0.1),
                b: NormPoint::new(0.2, 0.2),
            },
            style: AnnotationStyle {
                color: [1.0, 0.0, 0.0, 1.0],
                fill_color: [1.0, 0.0, 0.0, 1.0],
                fill_enabled: true,
                stroke_width: 0.0,
                ..AnnotationStyle::default_shape()
            },
            rotation: 0.0,
        };
        let mut pages = HashMap::new();
        pages.insert(0, vec![ann.clone()]);
        let snapshot = AnnotationExportSnapshot {
            visible: true,
            pages,
        };

        apply_annotations_to_document(&mut doc, &snapshot, 72.0).unwrap();
        let bytes = doc.save_to_bytes().unwrap();
        let mut reopened = pdfium.load_pdf_from_byte_vec(bytes, None).unwrap();
        assert!(read_annotation_index(&reopened).is_some());

        // Extracting strips both the Stamp AND the index attachment in memory.
        let loaded = extract_and_strip_annotations(&mut reopened);
        assert_eq!(loaded.pages.get(&0).unwrap(), &[ann]);
        assert!(read_annotation_index(&reopened).is_none());
    }

    #[test]
    fn edge_dilation_bleeds_rgb_into_transparent_neighbors_without_dark_halos() {
        // 3x3 premultiplied RGBA with a single pure red opaque center pixel surrounded by transparent zero pixels.
        let mut rgba = vec![0_u8; 9 * 4];
        rgba[4 * 4] = 240;
        rgba[4 * 4 + 1] = 20;
        rgba[4 * 4 + 2] = 30;
        rgba[4 * 4 + 3] = 255;

        let bgra = premultiplied_rgba_to_straight_bgra(&rgba, 3, 3);
        for i in 0..9 {
            let b = bgra[i * 4];
            let g = bgra[i * 4 + 1];
            let r = bgra[i * 4 + 2];
            let a = bgra[i * 4 + 3];
            assert_eq!(
                (r, g, b),
                (240, 20, 30),
                "pixel {i} should inherit edge RGB"
            );
            assert_eq!(a, if i == 4 { 255 } else { 0 });
        }
    }

    #[test]
    fn image_annotation_round_trips_losslessly_and_renders_into_stamp() {
        let pdfium = crate::engine::shared_pdfium();
        let mut doc = pdfium.create_new_pdf().unwrap();
        doc.pages_mut()
            .create_page_at_end(PdfPagePaperSize::a4())
            .unwrap();

        let rgba = image::RgbaImage::from_pixel(32, 24, image::Rgba([40, 180, 90, 255]));
        let (w, h, png) = crate::annotation::image_store::encode_rgba_image(&rgba).unwrap();
        let ann = Annotation {
            id: AnnotationId(7),
            shape: Shape::Image {
                a: NormPoint::new(0.2, 0.2),
                b: NormPoint::new(0.6, 0.5),
                width: w,
                height: h,
                png,
            },
            style: AnnotationStyle::default_shape(),
            rotation: 0.35,
        };
        let mut pages = HashMap::new();
        pages.insert(0, vec![ann.clone()]);
        let snapshot = AnnotationExportSnapshot {
            visible: true,
            pages,
        };

        apply_annotations_to_document(&mut doc, &snapshot, 144.0).unwrap();
        let bytes = doc.save_to_bytes().unwrap();
        let mut reopened = pdfium.load_pdf_from_byte_vec(bytes, None).unwrap();
        assert_eq!(reopened.pages().get(0).unwrap().annotations().len(), 1);
        let loaded = extract_and_strip_annotations(&mut reopened);
        assert_eq!(loaded.pages.get(&0).unwrap(), &[ann]);
        assert_eq!(reopened.pages().get(0).unwrap().annotations().len(), 0);
    }
}
