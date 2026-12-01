//! Lossless + 100%-faithful PDF persistence for Folio Flow annotations.
//!
//! Each annotated page receives ONE standard ISO 32000-1 `Stamp` annotation marked
//! `ReadOnly + Locked` carrying:
//! 1. A high-DPI (216 DPI) transparent tight-bounds appearance bitmap of the page's
//!    Folio Flow annotations so every external PDF viewer (Chrome, Edge, Preview,
//!    Acrobat, WeChat, Print) renders bubbles, Gaussian shadows, inline pill badges,
//!    CJK text, and rounded rectangles with 100% pixel fidelity while keeping text
//!    underneath selectable;
//! 2. The page's lossless vector JSON inside `Contents` (`"folio-flow:v1:" + json`)
//!    so reopening in Folio Flow restores every annotation fully editable and strips
//!    the static Stamp in memory to guarantee zero double-rendering.

use std::collections::HashMap;

use iced::{Rectangle, Size};
use pdfium_render::prelude::*;
use serde::{Deserialize, Serialize};

use super::model::{Annotation, PageSourceId};
use super::rasterize::{AnnotationExportSnapshot, render_annotations_tight_pixmap};

/// Prefix identifying Stamp annotations owned by Folio Flow's annotation layer.
const FOLIO_LAYER_PREFIX: &str = "folio-flow:v1:";
/// Lightweight PDF attachment indexing which pages carry Folio Flow Stamp layers,
/// so opening unannotated or huge PDFs parses zero pages (`O(1)` fast path).
const FOLIO_INDEX_ATTACHMENT: &str = "folio-annotations-index.v1.json";

/// Fast-path index embedded as a tiny (~30 byte) PDF attachment.
#[derive(Debug, Clone, Serialize, Deserialize)]
struct AnnotationIndexAttachment {
    #[serde(default)]
    pages: Vec<u32>,
}

/// Serialized per-page annotation payload embedded inside a tagged Stamp annotation.
#[derive(Debug, Clone, Serialize, Deserialize)]
struct PageLayerPayload {
    #[serde(default = "default_true")]
    visible: bool,
    annotations: Vec<Annotation>,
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
            return Some(AnnotationIndexAttachment { pages: Vec::new() });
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

fn extract_from_page(
    document: &mut PdfDocument,
    page_idx: PdfPageIndex,
    loaded: &mut LoadedDocumentAnnotations,
    any_found: &mut bool,
    all_hidden: &mut bool,
) -> bool {
    let Ok(mut page) = document.pages_mut().get(page_idx) else {
        return false;
    };

    let mut to_remove = Vec::new();
    let mut page_anns = Vec::new();

    for (ann_idx, ann) in page.annotations().iter().enumerate() {
        if ann.annotation_type() != PdfPageAnnotationType::Stamp {
            continue;
        }
        let Some(contents) = ann.contents() else {
            continue;
        };
        let Some(json) = contents.strip_prefix(FOLIO_LAYER_PREFIX) else {
            continue;
        };
        to_remove.push(ann_idx);
        if let Ok(payload) = serde_json::from_str::<PageLayerPayload>(json) {
            *any_found = true;
            if payload.visible {
                *all_hidden = false;
            }
            page_anns.extend(payload.annotations);
        }
    }

    let had_folio_stamp = !to_remove.is_empty();
    if !page_anns.is_empty() {
        loaded.pages.insert(page_idx as u32, page_anns);
    }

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

    let mut loaded = LoadedDocumentAnnotations::empty();
    let mut any_found = false;
    let mut all_hidden = true;
    let page_count = document.pages().len();

    let mut scanned = std::collections::HashSet::new();
    let mut found_pages = 0usize;
    for &slot in &index.pages {
        if (slot as usize) < (page_count as usize) && scanned.insert(slot) {
            if extract_from_page(
                document,
                slot as PdfPageIndex,
                &mut loaded,
                &mut any_found,
                &mut all_hidden,
            ) {
                found_pages += 1;
            }
        }
    }

    // If an external PDF tool reordered pages so some indexed Stamps moved,
    // scan the remaining pages to recover them cleanly.
    if found_pages < index.pages.len() {
        for page_idx in 0..page_count {
            if scanned.contains(&(page_idx as u32)) {
                continue;
            }
            let _ = extract_from_page(
                document,
                page_idx,
                &mut loaded,
                &mut any_found,
                &mut all_hidden,
            );
        }
    }

    if any_found && all_hidden {
        loaded.visible = false;
    }

    loaded
}

/// Strips any pre-existing Folio Flow Stamp layers from `document` and embeds fresh
/// per-page ReadOnly+Locked Stamp annotations carrying both the tight-bounds high-DPI
/// appearance bitmap and lossless vector JSON.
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
    let page_count = document.pages().len();
    for page_idx in 0..page_count {
        let slot = page_idx as u32;
        let Some(annotations) = snapshot.pages.get(&slot).filter(|list| !list.is_empty()) else {
            continue;
        };

        let page_points = {
            let page = document
                .pages()
                .get(page_idx)
                .map_err(|e| e.to_string())?;
            Size::new(page.width().value, page.height().value)
        };

        let Some((crop_vis, pixmap)) = render_annotations_tight_pixmap(annotations, page_points, dpi)
        else {
            continue;
        };

        let payload = PageLayerPayload {
            visible: snapshot.visible,
            annotations: annotations.clone(),
        };
        let json = serde_json::to_string(&payload).map_err(|e| e.to_string())?;
        let contents = format!("{FOLIO_LAYER_PREFIX}{json}");

        // Convert premultiplied RGBA8 tiny-skia pixmap -> straight BGRA8 for PDFium.
        let width = pixmap.width() as Pixels;
        let height = pixmap.height() as Pixels;
        let mut bgra = Vec::with_capacity((pixmap.width() * pixmap.height() * 4) as usize);
        for px in pixmap.data().chunks_exact(4) {
            let a = px[3];
            if a == 0 {
                bgra.extend_from_slice(&[0, 0, 0, 0]);
            } else if a == 255 {
                bgra.extend_from_slice(&[px[2], px[1], px[0], 255]);
            } else {
                let a32 = u32::from(a);
                let r = ((u32::from(px[0]) * 255 + a32 / 2) / a32).min(255) as u8;
                let g = ((u32::from(px[1]) * 255 + a32 / 2) / a32).min(255) as u8;
                let b = ((u32::from(px[2]) * 255 + a32 / 2) / a32).min(255) as u8;
                bgra.extend_from_slice(&[b, g, r, a]);
            }
        }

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
        stamp.set_contents(&contents).map_err(|e| e.to_string())?;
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
        drop(stamp);

        page.regenerate_content().map_err(|e| e.to_string())?;
        written_pages.push(slot);
    }

    if !written_pages.is_empty() {
        let index = AnnotationIndexAttachment {
            pages: written_pages,
        };
        let index_bytes = serde_json::to_vec(&index).map_err(|e| e.to_string())?;
        document
            .attachments_mut()
            .create_attachment_from_bytes(FOLIO_INDEX_ATTACHMENT, &index_bytes)
            .map_err(|e| e.to_string())?;
    }

    Ok(())
}

/// Maps a visual top-left rectangle (`crop_vis`, in PDF points) into:
/// - `[a, b, c, d, e, f]` affine matrix mapping unit `[0,1]x[0,1]` PDF image coords
///   onto the exact page user-space quad;
/// - `PdfRect` bounding that quad in page user-space.
fn visual_rect_to_pdf_transform(page: &PdfPage, crop_vis: Rectangle) -> ([f32; 6], PdfRect) {
    const SCALE: f32 = 64.0;
    let config = PdfRenderConfig::new().scale_page_by_factor(SCALE);
    let to_pdf = |vx: f32, vy: f32| -> (f32, f32) {
        page.pixels_to_points((vx * SCALE).round() as Pixels, (vy * SCALE).round() as Pixels, &config)
            .map(|(x, y)| (x.value, y.value))
            .unwrap_or((vx, (page.height().value - vy).max(0.0)))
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

    fn bind_test_pdfium() -> Pdfium {
        let beside_exe = std::env::current_exe()
            .ok()
            .and_then(|exe| exe.parent().map(std::path::Path::to_path_buf));
        let bindings = beside_exe
            .as_deref()
            .map(Pdfium::pdfium_platform_library_name_at_path)
            .and_then(|p| Pdfium::bind_to_library(p).ok())
            .or_else(|| {
                Pdfium::bind_to_library(Pdfium::pdfium_platform_library_name_at_path(".")).ok()
            })
            .or_else(|| Pdfium::bind_to_system_library().ok())
            .expect("pdfium library available for test");
        Pdfium::new(bindings)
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
                .chunks_exact(4)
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
                .chunks_exact(4)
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
                .chunks_exact(4)
                .filter(|px| px[0] < 245 || px[1] < 245 || px[2] < 245)
                .count()
        };
        assert_eq!(non_white, 0, "hidden Stamp should not render in external viewers");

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
        let loaded2 = extract_and_strip_annotations(&mut reopened2);
        assert!(loaded2.pages.is_empty());
    }
}
