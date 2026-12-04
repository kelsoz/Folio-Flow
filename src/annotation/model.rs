//! Core annotation data types, decoupled from UI theme colors.

use std::num::NonZeroUsize;
use std::sync::{Arc, LazyLock, Mutex};

use iced::Size;
use iced::advanced::graphics::text::Paragraph;
use iced::advanced::text::{self as iced_text, Paragraph as _};
use lru::LruCache;
use serde::{Deserialize, Serialize};

use super::bbox::ScaleTransform;
use super::bubble::{BubbleTail, layout_bubble_cached};
pub use super::color::{PRESET_COLORS, rgba_with_opacity};
use super::geometry::{NormPoint, PageView, PaperFrame, VisPoint, VisRect};
use super::tool::ToolId;
use crate::engine::NormalizedCrop;

const TEXT_LAYOUT_CACHE_CAP: usize = 256;

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
struct TextLayoutKey {
    content: String,
    font_q: i32,
    max_w_q: Option<i32>,
    line_h_q: i32,
    para_q: i32,
}

#[derive(Debug, Clone)]
struct CachedTextLayout {
    /// `(byte_start, byte_end, y_offset)` for each `\n`-delimited paragraph slice.
    spans: Vec<(usize, usize, f32)>,
    total: Size,
}

static TEXT_LAYOUT_CACHE: LazyLock<Mutex<LruCache<TextLayoutKey, Arc<CachedTextLayout>>>> =
    LazyLock::new(|| {
        Mutex::new(LruCache::new(
            NonZeroUsize::new(TEXT_LAYOUT_CACHE_CAP).unwrap(),
        ))
    });

/// Stable page identifier (maps to `PageOrder` source IDs, independent of display slot).
pub type PageSourceId = u32;

/// Unique identifier for an annotation instance within the document.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct AnnotationId(pub u64);

/// Default line spacing multiplier inside a text paragraph (`1.5` = 150%).
pub const DEFAULT_TEXT_LINE_HEIGHT: f32 = 1.5;
/// Default paragraph spacing multiplier across hard line breaks (`2.5` = 250%).
pub const DEFAULT_TEXT_PARAGRAPH_SPACING: f32 = 2.5;

fn default_text_line_height() -> f32 {
    DEFAULT_TEXT_LINE_HEIGHT
}

fn default_text_paragraph_spacing() -> f32 {
    DEFAULT_TEXT_PARAGRAPH_SPACING
}

/// Visual styling properties shared by annotation tools and created shapes.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct AnnotationStyle {
    /// Primary stroke / ink / text color (RGB + alpha=1; effective opacity is stored separately).
    pub color: [f32; 4],
    /// Logical stroke or brush width (in logical px at 100% zoom).
    pub stroke_width: f32,
    /// Effective opacity (`0.1..=1.0`).
    pub opacity: f32,
    /// Whether closed shapes (rect / ellipse) render an interior fill.
    pub fill_enabled: bool,
    /// Fill color for closed shapes.
    pub fill_color: [f32; 4],
    /// Font size (in logical pt) for text annotations.
    pub font_size: f32,
    /// Line spacing multiplier inside a paragraph (`1.5` = 150%).
    #[serde(default = "default_text_line_height")]
    pub line_height: f32,
    /// Paragraph spacing multiplier across hard line breaks (`2.5` = 250%).
    #[serde(default = "default_text_paragraph_spacing")]
    pub paragraph_spacing: f32,
    /// Corner radius (logical px at 100% zoom) for `Shape::Rect` (`0.0` = sharp corners).
    #[serde(default)]
    pub corner_radius: f32,
}

impl AnnotationStyle {
    pub fn default_shape() -> Self {
        Self {
            color: PRESET_COLORS[4], // Vermilion Red (#F44336)
            stroke_width: 2.5,
            opacity: 1.0,
            fill_enabled: false,
            fill_color: PRESET_COLORS[5], // Folio Gold (#FFC400)
            font_size: 16.0,
            line_height: DEFAULT_TEXT_LINE_HEIGHT,
            paragraph_spacing: DEFAULT_TEXT_PARAGRAPH_SPACING,
            corner_radius: 0.0,
        }
    }

    pub fn default_highlight() -> Self {
        Self {
            color: PRESET_COLORS[5], // Folio Gold (#FFC400)
            stroke_width: 18.0,
            opacity: 0.38,
            fill_enabled: false,
            fill_color: PRESET_COLORS[5],
            font_size: 16.0,
            line_height: DEFAULT_TEXT_LINE_HEIGHT,
            paragraph_spacing: DEFAULT_TEXT_PARAGRAPH_SPACING,
            corner_radius: 0.0,
        }
    }

    pub fn default_freehand() -> Self {
        Self {
            color: PRESET_COLORS[0], // Sky Blue (#03A9F4)
            stroke_width: 3.0,
            opacity: 1.0,
            fill_enabled: false,
            fill_color: PRESET_COLORS[0],
            font_size: 16.0,
            line_height: DEFAULT_TEXT_LINE_HEIGHT,
            paragraph_spacing: DEFAULT_TEXT_PARAGRAPH_SPACING,
            corner_radius: 0.0,
        }
    }

    pub fn default_text() -> Self {
        Self {
            color: PRESET_COLORS[4], // Vermilion Red (#F44336)
            stroke_width: 1.0,
            opacity: 1.0,
            fill_enabled: false,
            fill_color: PRESET_COLORS[11],
            font_size: 18.0,
            line_height: DEFAULT_TEXT_LINE_HEIGHT,
            paragraph_spacing: DEFAULT_TEXT_PARAGRAPH_SPACING,
            corner_radius: 0.0,
        }
    }

    pub fn default_bubble() -> Self {
        Self {
            color: PRESET_COLORS[6], // Folio Obsidian (#202123)
            stroke_width: 1.0,
            opacity: 1.0,
            fill_enabled: false,
            fill_color: PRESET_COLORS[11], // Folio Paper White (#FFFFFF)
            font_size: 14.0,
            line_height: DEFAULT_TEXT_LINE_HEIGHT,
            paragraph_spacing: DEFAULT_TEXT_PARAGRAPH_SPACING,
            corner_radius: 0.0,
        }
    }
}

/// Illustrator / VectorCraft text object kind:
/// - [`TextKind::Point`]: placed by a click; grows freely horizontally & vertically.
/// - [`TextKind::Area`]: dragged out as a box; wraps text within the frame and
///   reflows live when its 8 bounding-box handles are resized.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize, Default)]
pub enum TextKind {
    #[default]
    Point,
    Area {
        /// Opposite corner of the text frame in unrotated page-normalized space.
        end: NormPoint,
    },
}

/// Geometry of a single vector annotation stored in unrotated page-normalized space.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub enum Shape {
    /// Axis-aligned rectangle defined by two opposite corners (`a`, `b`).
    Rect { a: NormPoint, b: NormPoint },
    /// Axis-aligned ellipse inscribed in the box defined by (`a`, `b`).
    Ellipse { a: NormPoint, b: NormPoint },
    /// Straight line segment from `start` to `end`.
    Line { start: NormPoint, end: NormPoint },
    /// Directional arrow from `start` to `end` (arrowhead at `end`).
    Arrow { start: NormPoint, end: NormPoint },
    /// Line-aligned PDF text highlight quads `(a, b)` in unrotated normalized space.
    Highlight { quads: Vec<(NormPoint, NormPoint)> },
    /// Smooth freehand pen stroke; second tuple element reserves stylus pressure (`0.5` default).
    Freehand { points: Vec<(NormPoint, f32)> },
    /// Point Type or Area Type text annotation anchored at `anchor`.
    Text {
        anchor: NormPoint,
        #[serde(default)]
        kind: TextKind,
        content: String,
    },
    /// Apple/Linear-style modern speech bubble with concave beak and inline pills.
    Bubble {
        /// Top-left corner of the bubble card in unrotated page-normalized space.
        anchor: NormPoint,
        /// `Point` = auto-fit capsule/card; `Area { end }` = fixed-width wrapping card.
        #[serde(default)]
        kind: TextKind,
        /// Edge and normalized offset (`0.0..=1.0`) of the concave pointer beak.
        #[serde(default)]
        tail: BubbleTail,
        content: String,
    },
    /// Embedded raster image annotation bounded by opposite corners (`a`, `b`).
    Image {
        a: NormPoint,
        b: NormPoint,
        width: u32,
        height: u32,
        png: super::image_store::ImageBytes,
    },
}

/// Positioned paragraph slice produced by [`layout_text_paragraphs`].
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PositionedParagraph<'a> {
    pub text: &'a str,
    pub y_offset: f32,
}

/// Splits `content` into `\n`-delimited paragraphs and lays them out with
/// `line_height` (default `1.5` = 150%) within wrapped lines and
/// `paragraph_spacing` (default `2.5` = 250%) baseline-to-baseline across paragraphs.
pub fn layout_text_paragraphs<'a>(
    content: &'a str,
    font_px: f32,
    max_width: f32,
    line_height: f32,
    paragraph_spacing: f32,
) -> (Vec<PositionedParagraph<'a>>, Size) {
    let font_px = font_px.max(1.0);
    let line_h = line_height.max(1.0);
    let key = TextLayoutKey {
        content: content.to_owned(),
        font_q: (font_px * 32.0).round() as i32,
        max_w_q: max_width
            .is_finite()
            .then(|| (max_width * 16.0).round() as i32),
        line_h_q: (line_h * 100.0).round() as i32,
        para_q: (paragraph_spacing * 100.0).round() as i32,
    };

    let cached = if let Ok(mut cache) = TEXT_LAYOUT_CACHE.lock()
        && let Some(hit) = cache.get(&key)
    {
        hit.clone()
    } else {
        let line_px = font_px * line_h;
        let para_extra = (paragraph_spacing - line_h).max(0.0) * font_px;

        let mut spans = Vec::new();
        let mut y = 0.0_f32;
        let mut max_w = 0.0_f32;

        if content.is_empty() {
            spans.push((0, 0, 0.0));
            y = line_px;
        } else {
            let bytes = content.as_bytes();
            let mut seg_start = 0usize;
            let mut parts_ranges = Vec::new();
            for (i, &b) in bytes.iter().enumerate() {
                if b == b'\n' {
                    parts_ranges.push((seg_start, i));
                    seg_start = i + 1;
                }
            }
            parts_ranges.push((seg_start, content.len()));
            let last_idx = parts_ranges.len().saturating_sub(1);

            for (idx, (s, e)) in parts_ranges.into_iter().enumerate() {
                let part = &content[s..e];
                spans.push((s, e, y));
                let para_size = if part.is_empty() {
                    Size::new(0.0, line_px)
                } else {
                    let paragraph = Paragraph::with_text(iced_text::Text {
                        content: part,
                        bounds: Size::new(max_width.max(font_px), f32::INFINITY),
                        size: font_px.into(),
                        line_height: iced_text::LineHeight::Relative(line_h),
                        font: crate::ui::font(),
                        align_x: iced_text::Alignment::Default,
                        align_y: iced::alignment::Vertical::Top,
                        shaping: iced_text::Shaping::Advanced,
                        wrapping: if max_width.is_finite() {
                            iced_text::Wrapping::WordOrGlyph
                        } else {
                            iced_text::Wrapping::None
                        },
                    });
                    let sz = paragraph.min_bounds();
                    Size::new(sz.width, sz.height.max(line_px))
                };
                max_w = max_w.max(para_size.width);
                y += para_size.height;
                if idx < last_idx {
                    y += para_extra;
                }
            }
        }

        let built = Arc::new(CachedTextLayout {
            spans,
            total: Size::new(max_w.max(font_px), y.max(line_px)),
        });
        if let Ok(mut cache) = TEXT_LAYOUT_CACHE.lock() {
            cache.put(key, built.clone());
        }
        built
    };

    let paragraphs = cached
        .spans
        .iter()
        .map(|&(s, e, y_offset)| PositionedParagraph {
            text: &content[s..e],
            y_offset,
        })
        .collect();
    (paragraphs, cached.total)
}

/// One visual line of Area Type text that fits inside the text frame.
#[derive(Debug, Clone, PartialEq)]
pub struct AreaTextLine {
    pub text: String,
    /// Top of the line, in the same pixel space as [`PositionedParagraph::y_offset`].
    pub y: f32,
}

/// Lines of `content` that fit inside an Area Type frame.
///
/// Overflow is omitted here instead of clipped with `frame.with_clip`. Iced 0.14
/// clears the canvas transform inside `with_clip`, so a clip installed under a
/// page-rotation animation detaches the text from the rotating page.
pub fn area_text_lines(
    content: &str,
    font_px: f32,
    max_width: f32,
    max_height: f32,
    line_height: f32,
    paragraph_spacing: f32,
) -> Vec<AreaTextLine> {
    if content.is_empty() || max_height <= 0.0 {
        return Vec::new();
    }
    let (paragraphs, _) =
        layout_text_paragraphs(content, font_px, max_width, line_height, paragraph_spacing);
    let mut lines = Vec::new();
    for para in paragraphs {
        if para.y_offset >= max_height {
            break;
        }
        if para.text.is_empty() {
            continue;
        }
        let remaining = max_height - para.y_offset;
        let laid = Paragraph::with_text(iced_text::Text {
            content: para.text,
            bounds: Size::new(max_width.max(font_px), remaining),
            size: font_px.into(),
            line_height: iced_text::LineHeight::Relative(line_height.max(1.0)),
            font: crate::ui::font(),
            align_x: iced_text::Alignment::Default,
            align_y: iced::alignment::Vertical::Top,
            shaping: iced_text::Shaping::Advanced,
            wrapping: iced_text::Wrapping::WordOrGlyph,
        });
        for run in laid.buffer().layout_runs() {
            if run.line_top + run.line_height > remaining + 0.5 {
                break;
            }
            let Some(start) = run.glyphs.iter().map(|glyph| glyph.start).min() else {
                continue;
            };
            let Some(end) = run.glyphs.iter().map(|glyph| glyph.end).max() else {
                continue;
            };
            if start >= end || end > run.text.len() {
                continue;
            }
            let text = run.text[start..end].trim_end_matches(['\n', '\r']);
            if text.is_empty() {
                continue;
            }
            lines.push(AreaTextLine {
                text: text.to_string(),
                y: para.y_offset + run.line_top,
            });
        }
    }
    lines
}

/// Measures rendered text size in logical pixels using the exact platform font,
/// wrapping, line spacing, and paragraph spacing rules used by `render.rs`.
pub fn measure_text_px(
    content: &str,
    font_px: f32,
    max_width: f32,
    line_height: f32,
    paragraph_spacing: f32,
) -> Size {
    layout_text_paragraphs(content, font_px, max_width, line_height, paragraph_spacing).1
}

/// A single committed or preview annotation on a page.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Annotation {
    pub id: AnnotationId,
    pub shape: Shape,
    pub style: AnnotationStyle,
    /// Clockwise rotation in radians around the annotation's visual bounding-box center.
    #[serde(default)]
    pub rotation: f32,
}

impl Annotation {
    /// Whether this annotation supports interactive corner rotation (Figma-style).
    pub fn supports_rotation(&self) -> bool {
        !matches!(
            self.shape,
            Shape::Line { .. } | Shape::Arrow { .. } | Shape::Highlight { .. }
        )
    }

    /// Axis-aligned bounding box in visual page space that encloses this
    /// annotation after applying [`Self::rotation`] around its unrotated center.
    pub fn rotated_visual_bounds(&self, tf: PaperFrame, page_points: Size) -> VisRect {
        let local = self.visual_bounds(tf, page_points);
        if self.rotation.abs() <= 1e-5 || !self.supports_rotation() {
            return local;
        }
        let center = local.center();
        let corners = [
            super::geometry::rotate_vis(VisPoint::new(local.x0, local.y0), center, self.rotation),
            super::geometry::rotate_vis(VisPoint::new(local.x1, local.y0), center, self.rotation),
            super::geometry::rotate_vis(VisPoint::new(local.x1, local.y1), center, self.rotation),
            super::geometry::rotate_vis(VisPoint::new(local.x0, local.y1), center, self.rotation),
        ];
        let mut r = VisRect::new(corners[0].x, corners[0].y, corners[0].x, corners[0].y);
        for c in &corners[1..] {
            r.x0 = r.x0.min(c.x);
            r.y0 = r.y0.min(c.y);
            r.x1 = r.x1.max(c.x);
            r.y1 = r.y1.max(c.y);
        }
        r
    }
    pub fn tool_id(&self) -> ToolId {
        match &self.shape {
            Shape::Rect { .. } => ToolId::Rect,
            Shape::Ellipse { .. } => ToolId::Ellipse,
            Shape::Line { .. } => ToolId::Line,
            Shape::Arrow { .. } => ToolId::Arrow,
            Shape::Highlight { .. } => ToolId::Highlight,
            Shape::Freehand { .. } => ToolId::Freehand,
            Shape::Text { .. } => ToolId::Text,
            Shape::Bubble { .. } => ToolId::Bubble,
            Shape::Image { .. } => ToolId::Select,
        }
    }

    /// Bounding box in visual page space (`[0, aspect] x [0, 1]`).
    pub fn visual_bounds(&self, tf: PaperFrame, page_points: Size) -> VisRect {
        let _ = page_points;
        match &self.shape {
            Shape::Rect { a, b } | Shape::Ellipse { a, b } | Shape::Image { a, b, .. } => {
                VisRect::from_points(tf.norm_to_vis(*a), tf.norm_to_vis(*b))
            }
            Shape::Line { start, end } | Shape::Arrow { start, end } => {
                VisRect::from_points(tf.norm_to_vis(*start), tf.norm_to_vis(*end))
            }
            Shape::Highlight { quads } => {
                let mut iter = quads
                    .iter()
                    .flat_map(|(a, b)| [tf.norm_to_vis(*a), tf.norm_to_vis(*b)]);
                let Some(first) = iter.next() else {
                    return VisRect::default();
                };
                let mut r = VisRect::new(first.x, first.y, first.x, first.y);
                for pt in iter {
                    r.x0 = r.x0.min(pt.x);
                    r.y0 = r.y0.min(pt.y);
                    r.x1 = r.x1.max(pt.x);
                    r.y1 = r.y1.max(pt.y);
                }
                r
            }
            Shape::Freehand { points } => {
                let mut iter = points.iter().map(|(p, _)| tf.norm_to_vis(*p));
                let Some(first) = iter.next() else {
                    return VisRect::default();
                };
                let mut r = VisRect::new(first.x, first.y, first.x, first.y);
                for pt in iter {
                    r.x0 = r.x0.min(pt.x);
                    r.y0 = r.y0.min(pt.y);
                    r.x1 = r.x1.max(pt.x);
                    r.y1 = r.y1.max(pt.y);
                }
                r
            }
            Shape::Text {
                anchor,
                kind,
                content,
            } => match *kind {
                TextKind::Area { end } => {
                    VisRect::from_points(tf.norm_to_vis(*anchor), tf.norm_to_vis(end))
                }
                TextKind::Point => {
                    let tl = tf.norm_to_vis(*anchor);
                    let font_px = tf.stroke_px(self.style.font_size);
                    let measured = measure_text_px(
                        content,
                        font_px,
                        f32::INFINITY,
                        self.style.line_height,
                        self.style.paragraph_spacing,
                    );
                    VisRect::new(
                        tl.x,
                        tl.y,
                        tl.x + tf.px_to_vis(measured.width),
                        tl.y + tf.px_to_vis(measured.height),
                    )
                }
            },
            Shape::Bubble {
                anchor,
                kind,
                content,
                ..
            } => {
                let font_px = tf.stroke_px(self.style.font_size).max(1.0);
                match *kind {
                    TextKind::Point => {
                        let tl = tf.norm_to_vis(*anchor);
                        let layout = layout_bubble_cached(content, font_px, None, 0.0);
                        VisRect::new(
                            tl.x,
                            tl.y,
                            tl.x + tf.px_to_vis(layout.body_size.width),
                            tl.y + tf.px_to_vis(layout.body_size.height),
                        )
                    }
                    TextKind::Area { end } => {
                        let raw =
                            VisRect::from_points(tf.norm_to_vis(*anchor), tf.norm_to_vis(end));
                        let w_px = raw.width() * tf.px_per_unit();
                        let h_px = raw.height() * tf.px_per_unit();
                        let layout = layout_bubble_cached(content, font_px, Some(w_px), h_px);
                        VisRect::new(
                            raw.x0,
                            raw.y0,
                            raw.x0 + tf.px_to_vis(layout.body_size.width),
                            raw.y0 + tf.px_to_vis(layout.body_size.height),
                        )
                    }
                }
            }
        }
    }

    /// Returns a translated copy shifted by `(dx, dy)` in visual page space.
    pub fn translated(&self, tf: PaperFrame, dx: f32, dy: f32) -> Self {
        self.map_norm_points(|norm| {
            let v = tf.norm_to_vis(norm);
            tf.vis_to_norm(VisPoint::new(v.x + dx, v.y + dy))
        })
    }

    /// Re-projects this annotation from `src` onto `dst` after shifting by
    /// `(screen_dx, screen_dy)` in viewport-local logical pixels.
    /// Keeps exact visual size, pointer lock, and screen orientation even across
    /// pages with different dimensions, crops, or rotations.
    pub fn moved_across_views(
        &self,
        src: PageView,
        dst: PageView,
        screen_dx: f32,
        screen_dy: f32,
    ) -> Self {
        if !self.supports_rotation() {
            return self.map_norm_points(|norm| {
                let p = src.paper_norm_to_screen(norm);
                let moved = iced::Point::new(p.x + screen_dx, p.y + screen_dy);
                dst.screen_to_paper_norm(moved)
            });
        }

        let src_paper = src.paper_frame();
        let dst_paper = dst.paper_frame();
        let local = self.visual_bounds(src_paper, src_paper.page_points);
        let old_center_screen = src.paper_vis_to_screen(local.center());
        let new_center_screen = iced::Point::new(
            old_center_screen.x + screen_dx,
            old_center_screen.y + screen_dy,
        );
        let new_center_dst = dst.screen_to_paper_vis(new_center_screen);

        let w_px = local.width() * src_paper.px_per_unit();
        let h_px = local.height() * src_paper.px_per_unit();
        let w_dst = dst_paper.px_to_vis(w_px);
        let h_dst = dst_paper.px_to_vis(h_px);

        let a_new = dst_paper.vis_to_norm(VisPoint::new(
            new_center_dst.x - w_dst * 0.5,
            new_center_dst.y - h_dst * 0.5,
        ));
        let b_new = dst_paper.vis_to_norm(VisPoint::new(
            new_center_dst.x + w_dst * 0.5,
            new_center_dst.y + h_dst * 0.5,
        ));
        let delta_turns = ((src.rotation as i8) - (dst.rotation as i8)).rem_euclid(4);
        let new_rotation = super::geometry::wrap_radians(
            self.rotation + (delta_turns as f32) * std::f32::consts::FRAC_PI_2,
        );

        let shape = match &self.shape {
            Shape::Rect { .. } => Shape::Rect { a: a_new, b: b_new },
            Shape::Ellipse { .. } => Shape::Ellipse { a: a_new, b: b_new },
            Shape::Image {
                width, height, png, ..
            } => Shape::Image {
                a: a_new,
                b: b_new,
                width: *width,
                height: *height,
                png: png.clone(),
            },
            Shape::Text { kind, content, .. } => match *kind {
                TextKind::Point => Shape::Text {
                    anchor: a_new,
                    kind: TextKind::Point,
                    content: content.clone(),
                },
                TextKind::Area { .. } => Shape::Text {
                    anchor: a_new,
                    kind: TextKind::Area { end: b_new },
                    content: content.clone(),
                },
            },
            Shape::Bubble {
                kind,
                tail,
                content,
                ..
            } => match *kind {
                TextKind::Point => Shape::Bubble {
                    anchor: a_new,
                    kind: TextKind::Point,
                    tail: *tail,
                    content: content.clone(),
                },
                TextKind::Area { .. } => Shape::Bubble {
                    anchor: a_new,
                    kind: TextKind::Area { end: b_new },
                    tail: *tail,
                    content: content.clone(),
                },
            },
            Shape::Freehand { points } => {
                let local_c = local.center();
                let src_unit = src_paper.px_per_unit();
                let moved_points = points
                    .iter()
                    .map(|(p, pr)| {
                        let v = src_paper.norm_to_vis(*p);
                        let ox = (v.x - local_c.x) * src_unit;
                        let oy = (v.y - local_c.y) * src_unit;
                        let next = dst_paper.vis_to_norm(VisPoint::new(
                            new_center_dst.x + dst_paper.px_to_vis(ox),
                            new_center_dst.y + dst_paper.px_to_vis(oy),
                        ));
                        (next, *pr)
                    })
                    .collect();
                Shape::Freehand {
                    points: moved_points,
                }
            }
            Shape::Line { .. } | Shape::Arrow { .. } | Shape::Highlight { .. } => unreachable!(),
        };

        Self {
            id: self.id,
            shape,
            style: self.style,
            rotation: new_rotation,
        }
    }

    /// Ensures at least a grabbable portion of this annotation stays inside the
    /// visible page bounds `[0, aspect] x [0, 1]` so it can never be lost off-page.
    pub fn clamped_visible_on_page(&self, tf: PaperFrame, page_points: Size) -> Self {
        let bounds = self.rotated_visual_bounds(tf, page_points);
        let aspect = tf.aspect();
        let min_x = tf
            .px_to_vis(16.0)
            .min(bounds.width().max(tf.px_to_vis(8.0)) * 0.5)
            .min(aspect * 0.5);
        let min_y = tf
            .px_to_vis(16.0)
            .min(bounds.height().max(tf.px_to_vis(8.0)) * 0.5)
            .min(0.5);

        let dx = if bounds.x1 < min_x {
            min_x - bounds.x1
        } else if bounds.x0 > aspect - min_x {
            (aspect - min_x) - bounds.x0
        } else {
            0.0
        };
        let dy = if bounds.y1 < min_y {
            min_y - bounds.y1
        } else if bounds.y0 > 1.0 - min_y {
            (1.0 - min_y) - bounds.y0
        } else {
            0.0
        };

        if dx.abs() < 1e-6 && dy.abs() < 1e-6 {
            self.clone()
        } else {
            self.translated(tf, dx, dy)
        }
    }

    fn map_norm_points(&self, map: impl Fn(NormPoint) -> NormPoint) -> Self {
        let shape = match &self.shape {
            Shape::Rect { a, b } => Shape::Rect {
                a: map(*a),
                b: map(*b),
            },
            Shape::Ellipse { a, b } => Shape::Ellipse {
                a: map(*a),
                b: map(*b),
            },
            Shape::Line { start, end } => Shape::Line {
                start: map(*start),
                end: map(*end),
            },
            Shape::Arrow { start, end } => Shape::Arrow {
                start: map(*start),
                end: map(*end),
            },
            Shape::Highlight { quads } => Shape::Highlight {
                quads: quads.iter().map(|(a, b)| (map(*a), map(*b))).collect(),
            },
            Shape::Freehand { points } => Shape::Freehand {
                points: points.iter().map(|(p, pr)| (map(*p), *pr)).collect(),
            },
            Shape::Text {
                anchor,
                kind,
                content,
            } => Shape::Text {
                anchor: map(*anchor),
                kind: match *kind {
                    TextKind::Point => TextKind::Point,
                    TextKind::Area { end } => TextKind::Area { end: map(end) },
                },
                content: content.clone(),
            },
            Shape::Bubble {
                anchor,
                kind,
                tail,
                content,
            } => Shape::Bubble {
                anchor: map(*anchor),
                kind: match *kind {
                    TextKind::Point => TextKind::Point,
                    TextKind::Area { end } => TextKind::Area { end: map(end) },
                },
                tail: *tail,
                content: content.clone(),
            },
            Shape::Image {
                a,
                b,
                width,
                height,
                png,
            } => Shape::Image {
                a: map(*a),
                b: map(*b),
                width: *width,
                height: *height,
                png: png.clone(),
            },
        };
        Self {
            id: self.id,
            shape,
            style: self.style,
            rotation: self.rotation,
        }
    }

    /// Returns a scaled copy transformed by `scale` in visual page space.
    /// For [`TextKind::Area`], this resizes the text frame so wrapped text
    /// reflows live without distorting `style.font_size` (exact VectorCraft rule).
    pub fn scaled(&self, tf: PaperFrame, scale: ScaleTransform) -> Self {
        let map_pt = |norm: NormPoint| tf.vis_to_norm(scale.apply(tf.norm_to_vis(norm)));
        let shape = match &self.shape {
            Shape::Rect { a, b } => Shape::Rect {
                a: map_pt(*a),
                b: map_pt(*b),
            },
            Shape::Ellipse { a, b } => Shape::Ellipse {
                a: map_pt(*a),
                b: map_pt(*b),
            },
            Shape::Line { start, end } => Shape::Line {
                start: map_pt(*start),
                end: map_pt(*end),
            },
            Shape::Arrow { start, end } => Shape::Arrow {
                start: map_pt(*start),
                end: map_pt(*end),
            },
            Shape::Highlight { quads } => Shape::Highlight {
                quads: quads
                    .iter()
                    .map(|(a, b)| (map_pt(*a), map_pt(*b)))
                    .collect(),
            },
            Shape::Freehand { points } => Shape::Freehand {
                points: points.iter().map(|(p, pr)| (map_pt(*p), *pr)).collect(),
            },
            Shape::Text {
                anchor,
                kind,
                content,
            } => match *kind {
                TextKind::Point => Shape::Text {
                    anchor: map_pt(*anchor),
                    kind: TextKind::Point,
                    content: content.clone(),
                },
                TextKind::Area { end } => {
                    let p0 = scale.apply(tf.norm_to_vis(*anchor));
                    let p1 = scale.apply(tf.norm_to_vis(end));
                    let r = VisRect::from_points(p0, p1);
                    Shape::Text {
                        anchor: tf.vis_to_norm(VisPoint::new(r.x0, r.y0)),
                        kind: TextKind::Area {
                            end: tf.vis_to_norm(VisPoint::new(r.x1, r.y1)),
                        },
                        content: content.clone(),
                    }
                }
            },
            Shape::Bubble {
                anchor,
                kind,
                tail,
                content,
            } => match *kind {
                TextKind::Point => Shape::Bubble {
                    anchor: map_pt(*anchor),
                    kind: TextKind::Point,
                    tail: *tail,
                    content: content.clone(),
                },
                TextKind::Area { end } => {
                    let p0 = scale.apply(tf.norm_to_vis(*anchor));
                    let p1 = scale.apply(tf.norm_to_vis(end));
                    let r = VisRect::from_points(p0, p1);
                    Shape::Bubble {
                        anchor: tf.vis_to_norm(VisPoint::new(r.x0, r.y0)),
                        kind: TextKind::Area {
                            end: tf.vis_to_norm(VisPoint::new(r.x1, r.y1)),
                        },
                        tail: *tail,
                        content: content.clone(),
                    }
                }
            },
            Shape::Image {
                a,
                b,
                width,
                height,
                png,
            } => Shape::Image {
                a: map_pt(*a),
                b: map_pt(*b),
                width: *width,
                height: *height,
                png: png.clone(),
            },
        };
        Self {
            id: self.id,
            shape,
            style: self.style,
            rotation: self.rotation,
        }
    }

    /// Returns a scaled copy transformed by `scale` in visual page space that
    /// also scales dimensional style properties (`stroke_width`, `corner_radius`,
    /// `font_size`) by `factor` (used by `ToolId::Scale`).
    pub fn scaled_with_properties(
        &self,
        tf: PaperFrame,
        scale: ScaleTransform,
        orig_bounds: VisRect,
        factor: f32,
    ) -> Self {
        let mut out = self.scaled(tf, scale);
        match &mut out.shape {
            Shape::Text {
                anchor,
                kind: TextKind::Point,
                ..
            }
            | Shape::Bubble {
                anchor,
                kind: TextKind::Point,
                ..
            } => {
                let p0 = scale.apply(VisPoint::new(orig_bounds.x0, orig_bounds.y0));
                let p1 = scale.apply(VisPoint::new(orig_bounds.x1, orig_bounds.y1));
                let r = VisRect::from_points(p0, p1);
                *anchor = tf.vis_to_norm(VisPoint::new(r.x0, r.y0));
            }
            _ => {}
        }

        let factor = factor.abs();
        if factor.is_finite() && factor > 1e-4 {
            match &out.shape {
                Shape::Rect { .. } => {
                    if out.style.stroke_width > 0.0 {
                        out.style.stroke_width = (out.style.stroke_width * factor).clamp(0.5, 64.0);
                    }
                    if out.style.corner_radius > 0.0 {
                        out.style.corner_radius =
                            (out.style.corner_radius * factor).clamp(0.0, 256.0);
                    }
                }
                Shape::Ellipse { .. }
                | Shape::Line { .. }
                | Shape::Arrow { .. }
                | Shape::Freehand { .. } => {
                    if out.style.stroke_width > 0.0 {
                        out.style.stroke_width = (out.style.stroke_width * factor).clamp(0.5, 64.0);
                    }
                }
                Shape::Text { .. } | Shape::Bubble { .. } => {
                    out.style.font_size = (out.style.font_size * factor).clamp(6.0, 240.0);
                }
                Shape::Highlight { .. } | Shape::Image { .. } => {}
            }
        }
        out
    }

    /// Returns a copy whose normalized coordinates are baked into a page rotated
    /// clockwise by `turns` quarter-turns (`0..4`) and cropped by `crop`, used
    /// when saving or exporting.
    pub fn baked(&self, turns: u8, crop: NormalizedCrop, baked_page_points: Size) -> Self {
        let turns = turns % 4;
        if turns == 0 && crop.is_full() {
            return self.clone();
        }
        let src_view = PageView::new(
            iced::Rectangle::new(iced::Point::ORIGIN, baked_page_points),
            baked_page_points,
            turns,
            crop,
        );
        let dst_paper = PaperFrame::identity(
            iced::Rectangle::new(iced::Point::ORIGIN, baked_page_points),
            baked_page_points,
        );
        let map_norm = |p: NormPoint| dst_paper.screen_to_norm(src_view.paper_norm_to_screen(p));

        let has_self_rotation = self.rotation.abs() > 1e-5;
        let use_rigid_box = matches!(self.shape, Shape::Text { .. } | Shape::Bubble { .. })
            || (has_self_rotation
                && matches!(
                    self.shape,
                    Shape::Rect { .. }
                        | Shape::Ellipse { .. }
                        | Shape::Image { .. }
                        | Shape::Freehand { .. }
                ));

        if !use_rigid_box {
            let shape = match &self.shape {
                Shape::Rect { a, b } => Shape::Rect {
                    a: map_norm(*a),
                    b: map_norm(*b),
                },
                Shape::Ellipse { a, b } => Shape::Ellipse {
                    a: map_norm(*a),
                    b: map_norm(*b),
                },
                Shape::Line { start, end } => Shape::Line {
                    start: map_norm(*start),
                    end: map_norm(*end),
                },
                Shape::Arrow { start, end } => Shape::Arrow {
                    start: map_norm(*start),
                    end: map_norm(*end),
                },
                Shape::Highlight { quads } => Shape::Highlight {
                    quads: quads
                        .iter()
                        .map(|(a, b)| (map_norm(*a), map_norm(*b)))
                        .collect(),
                },
                Shape::Freehand { points } => Shape::Freehand {
                    points: points.iter().map(|(p, pr)| (map_norm(*p), *pr)).collect(),
                },
                Shape::Image {
                    a,
                    b,
                    width,
                    height,
                    png,
                } => {
                    let (rw, rh, rpng) = super::image_store::rotate_png_bytes(png, turns)
                        .unwrap_or((*width, *height, png.clone()));
                    Shape::Image {
                        a: map_norm(*a),
                        b: map_norm(*b),
                        width: rw,
                        height: rh,
                        png: rpng,
                    }
                }
                Shape::Text { .. } | Shape::Bubble { .. } => unreachable!(),
            };
            return Self {
                id: self.id,
                shape,
                style: self.style,
                rotation: 0.0,
            };
        }

        // Rigid box baking: preserve unrotated local (w_pt, h_pt) around transformed center
        // and compose `self.rotation + turns * 90°`.
        let src_paper = src_view.paper_frame();
        let local = self.visual_bounds(src_paper, src_paper.page_points);
        let w_pt = local.width() * src_paper.px_per_unit();
        let h_pt = local.height() * src_paper.px_per_unit();
        let new_center = src_view.paper_vis_to_screen(local.center());
        let a_new = dst_paper.screen_to_norm(iced::Point::new(
            new_center.x - w_pt * 0.5,
            new_center.y - h_pt * 0.5,
        ));
        let b_new = dst_paper.screen_to_norm(iced::Point::new(
            new_center.x + w_pt * 0.5,
            new_center.y + h_pt * 0.5,
        ));
        let new_rotation = super::geometry::wrap_radians(
            self.rotation + turns as f32 * std::f32::consts::FRAC_PI_2,
        );

        let shape = match &self.shape {
            Shape::Rect { .. } => Shape::Rect { a: a_new, b: b_new },
            Shape::Ellipse { .. } => Shape::Ellipse { a: a_new, b: b_new },
            Shape::Image {
                width, height, png, ..
            } => Shape::Image {
                a: a_new,
                b: b_new,
                width: *width,
                height: *height,
                png: png.clone(),
            },
            Shape::Text { kind, content, .. } => match *kind {
                TextKind::Point => Shape::Text {
                    anchor: a_new,
                    kind: TextKind::Point,
                    content: content.clone(),
                },
                TextKind::Area { .. } => Shape::Text {
                    anchor: a_new,
                    kind: TextKind::Area { end: b_new },
                    content: content.clone(),
                },
            },
            Shape::Bubble {
                kind,
                tail,
                content,
                ..
            } => match *kind {
                TextKind::Point => Shape::Bubble {
                    anchor: a_new,
                    kind: TextKind::Point,
                    tail: *tail,
                    content: content.clone(),
                },
                TextKind::Area { .. } => Shape::Bubble {
                    anchor: a_new,
                    kind: TextKind::Area { end: b_new },
                    tail: *tail,
                    content: content.clone(),
                },
            },
            Shape::Freehand { points } => {
                let local_c = local.center();
                let src_unit = src_paper.px_per_unit();
                let baked_points = points
                    .iter()
                    .map(|(p, pr)| {
                        let v = src_paper.norm_to_vis(*p);
                        let ox = (v.x - local_c.x) * src_unit;
                        let oy = (v.y - local_c.y) * src_unit;
                        let next = dst_paper
                            .screen_to_norm(iced::Point::new(new_center.x + ox, new_center.y + oy));
                        (next, *pr)
                    })
                    .collect();
                Shape::Freehand {
                    points: baked_points,
                }
            }
            Shape::Line { .. } | Shape::Arrow { .. } | Shape::Highlight { .. } => unreachable!(),
        };

        Self {
            id: self.id,
            shape,
            style: self.style,
            rotation: new_rotation,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_text_spacing_uses_150_line_height_and_250_paragraph_spacing() {
        let style = AnnotationStyle::default_text();
        assert!((style.line_height - 1.5).abs() < 1e-6);
        assert!((style.paragraph_spacing - 2.5).abs() < 1e-6);

        let font_px = 20.0;
        let (paras, total) = layout_text_paragraphs(
            "第一段\n第二段",
            font_px,
            f32::INFINITY,
            style.line_height,
            style.paragraph_spacing,
        );
        assert_eq!(paras.len(), 2);
        assert!((paras[0].y_offset - 0.0).abs() < 0.01);
        // 250% baseline-to-baseline across paragraphs (20 * 2.5 = 50px).
        assert!((paras[1].y_offset - font_px * 2.5).abs() < 0.5);
        // Total height: para 1 (30px) + extra gap (20px) + para 2 (30px) = 80px.
        assert!((total.height - font_px * 4.0).abs() < 0.5);
    }

    #[test]
    fn area_text_lines_drop_wrapped_overflow_and_later_paragraphs() {
        let style = AnnotationStyle::default_text();
        let content = "一二三四五六七八九十甲乙丙丁戊己庚辛壬癸\n这段在框外";
        let font_px = 16.0;
        let width = 48.0;
        let box_h = font_px * style.line_height * 2.0;
        let visible = area_text_lines(
            content,
            font_px,
            width,
            box_h,
            style.line_height,
            style.paragraph_spacing,
        );
        let full = area_text_lines(
            content,
            font_px,
            width,
            10_000.0,
            style.line_height,
            style.paragraph_spacing,
        );
        assert!(!visible.is_empty());
        assert!(visible.len() < full.len());
        assert!(visible.iter().all(|line| !line.text.contains('段')));
        assert!(
            visible
                .iter()
                .all(|line| line.y + font_px * style.line_height <= box_h + 0.75)
        );
    }

    #[test]
    fn rotated_annotations_match_live_rotated_page_transform_across_all_shapes() {
        use iced::{Point, Rectangle};

        let samples = [
            Annotation {
                id: AnnotationId(1),
                shape: Shape::Rect {
                    a: NormPoint::new(0.12, 0.18),
                    b: NormPoint::new(0.45, 0.42),
                },
                style: AnnotationStyle::default_shape(),
                rotation: 0.0,
            },
            Annotation {
                id: AnnotationId(2),
                shape: Shape::Ellipse {
                    a: NormPoint::new(0.20, 0.25),
                    b: NormPoint::new(0.55, 0.60),
                },
                style: AnnotationStyle::default_shape(),
                rotation: 0.0,
            },
            Annotation {
                id: AnnotationId(3),
                shape: Shape::Arrow {
                    start: NormPoint::new(0.15, 0.20),
                    end: NormPoint::new(0.65, 0.70),
                },
                style: AnnotationStyle::default_shape(),
                rotation: 0.0,
            },
            Annotation {
                id: AnnotationId(4),
                shape: Shape::Highlight {
                    quads: vec![(NormPoint::new(0.10, 0.30), NormPoint::new(0.60, 0.34))],
                },
                style: AnnotationStyle::default_highlight(),
                rotation: 0.0,
            },
            Annotation {
                id: AnnotationId(5),
                shape: Shape::Freehand {
                    points: vec![
                        (NormPoint::new(0.15, 0.15), 0.5),
                        (NormPoint::new(0.35, 0.40), 0.5),
                        (NormPoint::new(0.50, 0.30), 0.5),
                    ],
                },
                style: AnnotationStyle::default_freehand(),
                rotation: 0.0,
            },
            Annotation {
                id: AnnotationId(6),
                shape: Shape::Text {
                    anchor: NormPoint::new(0.22, 0.28),
                    kind: TextKind::Point,
                    content: "旋转对齐测试".into(),
                },
                style: AnnotationStyle::default_text(),
                rotation: 0.0,
            },
            Annotation {
                id: AnnotationId(7),
                shape: Shape::Text {
                    anchor: NormPoint::new(0.18, 0.24),
                    kind: TextKind::Area {
                        end: NormPoint::new(0.58, 0.48),
                    },
                    content: "区域文字旋转后仍与实时预览一致".into(),
                },
                style: AnnotationStyle::default_text(),
                rotation: 0.0,
            },
            Annotation {
                id: AnnotationId(8),
                shape: Shape::Bubble {
                    anchor: NormPoint::new(0.25, 0.32),
                    kind: TextKind::Point,
                    tail: BubbleTail::default(),
                    content: "气泡批注 [标签] [[重点]]".into(),
                },
                style: AnnotationStyle::default_bubble(),
                rotation: 0.0,
            },
            Annotation {
                id: AnnotationId(9),
                shape: Shape::Rect {
                    a: NormPoint::new(0.20, 0.25),
                    b: NormPoint::new(0.55, 0.50),
                },
                style: AnnotationStyle::default_shape(),
                rotation: 0.5,
            },
            Annotation {
                id: AnnotationId(10),
                shape: Shape::Text {
                    anchor: NormPoint::new(0.24, 0.30),
                    kind: TextKind::Point,
                    content: "自转文字".into(),
                },
                style: AnnotationStyle::default_text(),
                rotation: 0.5,
            },
            Annotation {
                id: AnnotationId(11),
                shape: Shape::Bubble {
                    anchor: NormPoint::new(0.28, 0.34),
                    kind: TextKind::Point,
                    tail: BubbleTail::default(),
                    content: "自转气泡".into(),
                },
                style: AnnotationStyle::default_bubble(),
                rotation: 0.5,
            },
        ];

        let screen_aabb = |bounds: VisRect, tf: PaperFrame, angle: f32, pivot: Option<Point>| {
            let corners = [
                tf.vis_to_screen(VisPoint::new(bounds.x0, bounds.y0)),
                tf.vis_to_screen(VisPoint::new(bounds.x1, bounds.y0)),
                tf.vis_to_screen(VisPoint::new(bounds.x1, bounds.y1)),
                tf.vis_to_screen(VisPoint::new(bounds.x0, bounds.y1)),
            ];
            let c = pivot.unwrap_or_else(|| tf.vis_to_screen(bounds.center()));
            let (sin, cos) = angle.sin_cos();
            let mut min_x = f32::INFINITY;
            let mut min_y = f32::INFINITY;
            let mut max_x = f32::NEG_INFINITY;
            let mut max_y = f32::NEG_INFINITY;
            for p in corners {
                let dx = p.x - c.x;
                let dy = p.y - c.y;
                let rx = c.x + dx * cos - dy * sin;
                let ry = c.y + dx * sin + dy * cos;
                min_x = min_x.min(rx);
                min_y = min_y.min(ry);
                max_x = max_x.max(rx);
                max_y = max_y.max(ry);
            }
            (min_x, min_y, max_x, max_y)
        };

        let crops = [
            NormalizedCrop::FULL,
            NormalizedCrop {
                x0: 0.1,
                y0: 0.15,
                x1: 0.85,
                y1: 0.9,
            },
        ];

        for crop in crops {
            for turns in 0..4u8 {
                let uncropped_pts = if turns % 2 == 0 {
                    Size::new(612.0, 792.0)
                } else {
                    Size::new(792.0, 612.0)
                };
                let page_pts = Size::new(
                    uncropped_pts.width * (crop.x1 - crop.x0),
                    uncropped_pts.height * (crop.y1 - crop.y0),
                );
                let rect = Rectangle::new(Point::new(40.0, 30.0), page_pts);
                let live_view = PageView::new(rect, page_pts, turns, crop);
                let paper = live_view.paper_frame();
                let baked_tf = PaperFrame::identity(rect, page_pts);

                for ann in &samples {
                    let local_live = ann.visual_bounds(paper, paper.page_points);
                    let local_center = paper.vis_to_screen(local_live.center());
                    let corners = [
                        paper.vis_to_screen(VisPoint::new(local_live.x0, local_live.y0)),
                        paper.vis_to_screen(VisPoint::new(local_live.x1, local_live.y0)),
                        paper.vis_to_screen(VisPoint::new(local_live.x1, local_live.y1)),
                        paper.vis_to_screen(VisPoint::new(local_live.x0, local_live.y1)),
                    ];
                    let (s_ann, c_ann) = ann.rotation.sin_cos();
                    let mut live_min_x = f32::INFINITY;
                    let mut live_min_y = f32::INFINITY;
                    let mut live_max_x = f32::NEG_INFINITY;
                    let mut live_max_y = f32::NEG_INFINITY;
                    for p in corners {
                        let dx = p.x - local_center.x;
                        let dy = p.y - local_center.y;
                        let p_self = Point::new(
                            local_center.x + dx * c_ann - dy * s_ann,
                            local_center.y + dx * s_ann + dy * c_ann,
                        );
                        let p_screen = live_view.paper_screen_to_screen(p_self);
                        live_min_x = live_min_x.min(p_screen.x);
                        live_min_y = live_min_y.min(p_screen.y);
                        live_max_x = live_max_x.max(p_screen.x);
                        live_max_y = live_max_y.max(p_screen.y);
                    }

                    let baked = ann.baked(turns, crop, page_pts);
                    let b_baked = baked.visual_bounds(baked_tf, page_pts);
                    let (baked_min_x, baked_min_y, baked_max_x, baked_max_y) =
                        screen_aabb(b_baked, baked_tf, baked.rotation, None);

                    assert!(
                        (live_min_x - baked_min_x).abs() < 1e-2
                            && (live_min_y - baked_min_y).abs() < 1e-2
                            && (live_max_x - baked_max_x).abs() < 1e-2
                            && (live_max_y - baked_max_y).abs() < 1e-2,
                        "crop={crop:?} turns={turns} ann={:?} live=({live_min_x},{live_min_y},{live_max_x},{live_max_y}) baked=({baked_min_x},{baked_min_y},{baked_max_x},{baked_max_y})",
                        ann.id
                    );

                    if matches!(ann.shape, Shape::Text { .. } | Shape::Bubble { .. })
                        || ann.rotation.abs() > 1e-5
                    {
                        let expected_rot = crate::annotation::geometry::wrap_radians(
                            ann.rotation + turns as f32 * std::f32::consts::FRAC_PI_2,
                        );
                        assert!(
                            (baked.rotation - expected_rot).abs() < 1e-4,
                            "crop={crop:?} turns={turns} ann={:?} baked.rotation={} expected={expected_rot}",
                            ann.id,
                            baked.rotation
                        );
                    }
                }
            }
        }
    }

    #[test]
    fn freehand_moved_across_views_and_baked_preserves_rotation_without_panic() {
        use iced::{Point, Rectangle};

        let points = vec![
            (NormPoint::new(0.20, 0.25), 0.5),
            (NormPoint::new(0.28, 0.34), 0.5),
            (NormPoint::new(0.23, 0.42), 0.5),
        ];
        let ann = Annotation {
            id: AnnotationId(42),
            shape: Shape::Freehand {
                points: points.clone(),
            },
            style: AnnotationStyle::default_freehand(),
            rotation: 0.4,
        };

        // Same-page drag on a +90° page: the visual center follows the screen
        // delta 1:1 and the hand-drawn self-rotation is kept.
        let p1_pts = Size::new(792.0, 612.0);
        let v1 = PageView::new(
            Rectangle::new(Point::new(40.0, 30.0), p1_pts),
            p1_pts,
            1,
            NormalizedCrop::FULL,
        );
        let paper1 = v1.paper_frame();
        let center_before =
            v1.paper_vis_to_screen(ann.visual_bounds(paper1, paper1.page_points).center());
        let moved = ann.moved_across_views(v1, v1, 50.0, -20.0);
        let center_after =
            v1.paper_vis_to_screen(moved.visual_bounds(paper1, paper1.page_points).center());
        assert!((center_after.x - center_before.x - 50.0).abs() < 0.5);
        assert!((center_after.y - center_before.y + 20.0).abs() < 0.5);
        assert!((moved.rotation - 0.4).abs() < 1e-4);

        // Cross-page drag 0° -> +90°: visual orientation must not flip.
        let p0_pts = Size::new(612.0, 792.0);
        let v0 = PageView::new(
            Rectangle::new(Point::new(40.0, 30.0), p0_pts),
            p0_pts,
            0,
            NormalizedCrop::FULL,
        );
        let crossed = ann.moved_across_views(v0, v1, 120.0, 60.0);
        assert!((v1.screen_angle(crossed.rotation) - v0.screen_angle(ann.rotation)).abs() < 1e-4);

        // Baked + cropped + rotated page: every rigid-box corner must land
        // exactly where the live page shows it, with the composed rotation.
        let crop = NormalizedCrop {
            x0: 0.1,
            y0: 0.15,
            x1: 0.85,
            y1: 0.9,
        };
        let uncropped = Size::new(612.0, 792.0);
        let baked_pts = Size::new(
            uncropped.height * (crop.x1 - crop.x0),
            uncropped.width * (crop.y1 - crop.y0),
        );
        let rect = Rectangle::new(Point::ORIGIN, baked_pts);
        let live_view = PageView::new(rect, baked_pts, 1, crop);
        let live_paper = live_view.paper_frame();
        let live_local = ann.visual_bounds(live_paper, live_paper.page_points);

        let baked = ann.baked(1, crop, baked_pts);
        let baked_paper = PaperFrame::identity(rect, baked_pts);
        let baked_local = baked.visual_bounds(baked_paper, baked_pts);
        let expected_rot =
            crate::annotation::geometry::wrap_radians(ann.rotation + std::f32::consts::FRAC_PI_2);
        assert!((baked.rotation - expected_rot).abs() < 1e-4);

        let corners = |r: VisRect| {
            [
                VisPoint::new(r.x0, r.y0),
                VisPoint::new(r.x1, r.y0),
                VisPoint::new(r.x1, r.y1),
                VisPoint::new(r.x0, r.y1),
            ]
        };
        let live_corners = corners(live_local);
        let baked_corners = corners(baked_local);
        for (live_corner, baked_corner) in live_corners.iter().zip(baked_corners.iter()) {
            let rotated = crate::annotation::geometry::rotate_vis(
                *live_corner,
                live_local.center(),
                ann.rotation,
            );
            let live_screen = live_view.paper_screen_to_screen(live_paper.vis_to_screen(rotated));

            let rotated_baked = crate::annotation::geometry::rotate_vis(
                *baked_corner,
                baked_local.center(),
                baked.rotation,
            );
            let baked_screen = baked_paper.vis_to_screen(rotated_baked);

            assert!(
                (live_screen.x - baked_screen.x).abs() < 0.05
                    && (live_screen.y - baked_screen.y).abs() < 0.05,
                "live=({:?}) baked=({:?})",
                live_screen,
                baked_screen
            );
        }
    }
}
