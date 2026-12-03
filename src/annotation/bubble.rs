//! Apple / Linear-style modern speech bubble annotation engine:
//! - Unified single-path rounded card / capsule with a C1-continuous concave Bezier beak
//! - Soft multi-layer ambient drop shadow (works crisply even on white PDF pages)
//! - Lightweight inline badge syntax: `[tag]` -> soft pill, `[[emphasis]]` -> inverted solid pill
//! - Automatic high-contrast text & badge palette for Ink Black, Pure White, and any custom color

use std::num::NonZeroUsize;
use std::sync::{Arc, LazyLock, Mutex};

use iced::advanced::graphics::text::Paragraph;
use iced::advanced::text::{self as iced_text, Paragraph as _};
use iced::widget::canvas::{Frame, Path, Stroke, Text as CanvasText};
use iced::{Color, Point, Rectangle, Size};
use lru::LruCache;
use serde::{Deserialize, Serialize};

use super::model::{AnnotationStyle, rgba_with_opacity};
use super::paths;
use crate::ui::theme::Palette;

/// Snap threshold (logical px) when dragging the tail handle near an edge's midpoint.
const TAIL_CENTER_SNAP_PX: f32 = 7.0;
const BUBBLE_LAYOUT_CACHE_CAP: usize = 256;

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
struct BubbleLayoutKey {
    content: String,
    font_q: i32,
    max_w_q: Option<i32>,
    min_h_q: i32,
}

static BUBBLE_LAYOUT_CACHE: LazyLock<Mutex<LruCache<BubbleLayoutKey, Arc<BubbleLayout>>>> =
    LazyLock::new(|| {
        Mutex::new(LruCache::new(
            NonZeroUsize::new(BUBBLE_LAYOUT_CACHE_CAP).unwrap(),
        ))
    });

/// Which edge of the bubble card carries the concave pointer beak.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum BubbleSide {
    #[default]
    Bottom,
    Top,
    Left,
    Right,
}

/// Edge and normalized position (`0.0..=1.0`, `0.5` = center) of a bubble's beak.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct BubbleTail {
    #[serde(default)]
    pub side: BubbleSide,
    #[serde(default = "default_tail_offset")]
    pub offset: f32,
}

fn default_tail_offset() -> f32 {
    0.5
}

impl Default for BubbleTail {
    fn default() -> Self {
        Self {
            side: BubbleSide::Bottom,
            offset: 0.5,
        }
    }
}

/// Proportional metrics derived from the scaled on-screen `font_px`.
#[derive(Debug, Clone, Copy)]
pub struct BubbleMetrics {
    pub font_px: f32,
    pub pad_x: f32,
    pub pad_y: f32,
    pub row_h: f32,
    pub para_extra: f32,
    pub pill_font_px: f32,
    pub pill_pad_x: f32,
    pub pill_h: f32,
    pub pill_radius: f32,
    pub pill_gap: f32,
    pub beak_h: f32,
    pub beak_half_w: f32,
    pub max_corner_r: f32,
}

impl BubbleMetrics {
    pub fn for_font(font_px: f32) -> Self {
        let f = font_px.max(1.0);
        let pill_h = f * 1.42;
        Self {
            font_px: f,
            pad_x: f * 0.96,
            pad_y: f * 0.56,
            row_h: f * 1.56,
            para_extra: f * 0.52,
            pill_font_px: (f * 0.90).max(0.9),
            pill_pad_x: f * 0.50,
            pill_h,
            pill_radius: (pill_h * 0.38).min(f * 0.58),
            pill_gap: f * 0.40,
            beak_h: f * 0.46,
            beak_half_w: f * 0.72,
            max_corner_r: f * 1.38,
        }
    }
}

/// Auto-contrasted visual palette derived from `style.color` and `style.opacity`.
#[derive(Debug, Clone, Copy)]
pub struct BubblePalette {
    pub bg: Color,
    pub text: Color,
    pub soft_pill_bg: Color,
    pub soft_pill_text: Color,
    pub solid_pill_bg: Color,
    pub solid_pill_text: Color,
    pub border: Color,
    pub is_light: bool,
}

impl BubblePalette {
    pub fn from_style(style: AnnotationStyle) -> Self {
        let [r, g, b, _] = style.color;
        let op = style.opacity.clamp(0.1, 1.0);
        let luma = 0.2126 * r + 0.7152 * g + 0.0722 * b;
        let is_light = luma >= 0.45;
        let is_white = r >= 0.98 && g >= 0.98 && b >= 0.98;

        if is_white {
            // Match Folio Flow's light-theme floating toolbar (`Palette::LIGHT` + `capsule`):
            // soft cool-gray surface (`#F4F4F5`) with a crisp translucent white edge (`#FFFFFF @ 78%`).
            let light = Palette::LIGHT;
            let with_op = |c: Color, alpha: f32| Color {
                a: (alpha * op).clamp(0.0, 1.0),
                ..c
            };
            Self {
                bg: with_op(light.toolbar, 1.0),
                text: with_op(light.text, 1.0),
                soft_pill_bg: Color::from_rgba(0.0, 0.0, 0.0, 0.068 * op),
                soft_pill_text: with_op(light.text, 1.0),
                solid_pill_bg: with_op(light.accent, 1.0),
                solid_pill_text: with_op(light.on_accent, 1.0),
                border: Color::from_rgba(1.0, 1.0, 1.0, light.surface_alpha().edge * op),
                is_light: true,
            }
        } else if is_light {
            let bg = rgba_with_opacity(style.color, op);
            Self {
                bg,
                text: Color::from_rgba(0.094, 0.094, 0.106, op),
                soft_pill_bg: Color::from_rgba(0.0, 0.0, 0.0, 0.068 * op),
                soft_pill_text: Color::from_rgba(0.12, 0.12, 0.14, op),
                solid_pill_bg: Color::from_rgba(0.094, 0.094, 0.106, op),
                solid_pill_text: Color::from_rgba(1.0, 1.0, 1.0, op),
                border: Color::from_rgba(0.0, 0.0, 0.0, 0.09 * op),
                is_light: true,
            }
        } else {
            let bg = rgba_with_opacity(style.color, op);
            Self {
                bg,
                text: Color::from_rgba(0.985, 0.985, 0.99, op),
                soft_pill_bg: Color::from_rgba(1.0, 1.0, 1.0, 0.17 * op),
                soft_pill_text: Color::from_rgba(0.96, 0.96, 0.98, op),
                solid_pill_bg: Color::from_rgba(1.0, 1.0, 1.0, op),
                solid_pill_text: Color::from_rgba(0.094, 0.094, 0.106, op),
                border: Color::from_rgba(1.0, 1.0, 1.0, 0.10 * op),
                is_light: false,
            }
        }
    }
}

/// Inline token parsed from one paragraph of bubble text.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BubbleToken<'a> {
    Text(&'a str),
    /// `[tag]` -> subtle muted pill badge.
    SoftPill(&'a str),
    /// `[[emphasis]]` -> high-contrast inverted pill badge.
    SolidPill(&'a str),
}

/// Parses inline `[soft]` and `[[solid]]` pill markers within a single paragraph.
/// Unclosed brackets or empty markers stay as literal text so user input is never lost.
pub fn parse_bubble_tokens(line: &str) -> Vec<BubbleToken<'_>> {
    let mut out = Vec::new();
    let bytes = line.as_bytes();
    let mut i = 0;
    let mut text_start = 0;

    while i < bytes.len() {
        if bytes[i] == b'[' {
            // Check `[[...]]` first.
            if i + 1 < bytes.len() && bytes[i + 1] == b'[' {
                if let Some(rel_end) = line[i + 2..].find("]]") {
                    let inner = &line[i + 2..i + 2 + rel_end];
                    if !inner.trim().is_empty() {
                        if text_start < i {
                            out.push(BubbleToken::Text(&line[text_start..i]));
                        }
                        out.push(BubbleToken::SolidPill(inner.trim()));
                        i = i + 2 + rel_end + 2;
                        text_start = i;
                        continue;
                    }
                }
            } else if let Some(rel_end) = line[i + 1..].find(']') {
                let inner = &line[i + 1..i + 1 + rel_end];
                if !inner.trim().is_empty() && !inner.contains('[') {
                    if text_start < i {
                        out.push(BubbleToken::Text(&line[text_start..i]));
                    }
                    out.push(BubbleToken::SoftPill(inner.trim()));
                    i = i + 1 + rel_end + 1;
                    text_start = i;
                    continue;
                }
            }
        }
        let ch = line[i..].chars().next().unwrap();
        i += ch.len_utf8();
    }

    if text_start < line.len() {
        out.push(BubbleToken::Text(&line[text_start..]));
    }
    out
}

/// A single positioned element inside a laid-out bubble body (coords relative to body top-left).
#[derive(Debug, Clone)]
pub enum LaidOutItem {
    Text {
        text: String,
        pos: Point,
    },
    Pill {
        text: String,
        rect: Rectangle,
        solid: bool,
        text_pos: Point,
    },
}

/// Complete layout measurement & positioned elements for a bubble annotation.
#[derive(Debug, Clone)]
pub struct BubbleLayout {
    pub body_size: Size,
    pub items: Vec<LaidOutItem>,
}

fn measure_single_run(text: &str, font_px: f32, font: iced::Font) -> Size {
    if text.is_empty() {
        return Size::new(0.0, font_px * 1.2);
    }
    let paragraph = Paragraph::with_text(iced_text::Text {
        content: text,
        bounds: Size::new(f32::INFINITY, f32::INFINITY),
        size: font_px.into(),
        line_height: iced_text::LineHeight::Relative(1.2),
        font,
        align_x: iced_text::Alignment::Default,
        align_y: iced::alignment::Vertical::Top,
        shaping: iced_text::Shaping::Advanced,
        wrapping: iced_text::Wrapping::None,
    });
    paragraph.min_bounds()
}

/// Splits a plain text segment into wrappable pieces (words + spaces for Latin,
/// individual characters for CJK) so fixed-width bubbles wrap cleanly.
fn split_wrappable_pieces(text: &str) -> Vec<&str> {
    let mut pieces = Vec::new();
    let mut start = 0;
    let mut in_word = false;

    for (idx, ch) in text.char_indices() {
        let is_ascii_word = ch.is_ascii_alphanumeric() || matches!(ch, '_' | '-' | '.' | ':' | '/');
        if ch.is_whitespace() {
            if in_word && start < idx {
                pieces.push(&text[start..idx]);
                in_word = false;
            }
            let next = idx + ch.len_utf8();
            pieces.push(&text[idx..next]);
            start = next;
        } else if is_ascii_word {
            if !in_word {
                start = idx;
                in_word = true;
            }
        } else {
            if in_word && start < idx {
                pieces.push(&text[start..idx]);
                in_word = false;
            }
            let next = idx + ch.len_utf8();
            pieces.push(&text[idx..next]);
            start = next;
        }
    }
    if in_word && start < text.len() {
        pieces.push(&text[start..]);
    }
    pieces
}

/// Lays out bubble text + inline `[soft]` / `[[solid]]` pills inside either an
/// auto-sized capsule (`max_body_width == None`) or a fixed-width wrapping card,
/// backed by an `O(1)` LRU cache so repeated per-frame bounds/hit/draw queries
/// perform zero redundant `cosmic_text` shaping.
pub fn layout_bubble_cached(
    content: &str,
    font_px: f32,
    max_body_width: Option<f32>,
    min_body_height: f32,
) -> Arc<BubbleLayout> {
    let key = BubbleLayoutKey {
        content: content.to_owned(),
        font_q: (font_px.max(1.0) * 32.0).round() as i32,
        max_w_q: max_body_width
            .filter(|w| w.is_finite())
            .map(|w| (w * 16.0).round() as i32),
        min_h_q: (min_body_height.max(0.0) * 16.0).round() as i32,
    };
    if let Ok(mut cache) = BUBBLE_LAYOUT_CACHE.lock()
        && let Some(hit) = cache.get(&key)
    {
        return hit.clone();
    }

    let computed = Arc::new(compute_bubble_layout(
        content,
        font_px,
        max_body_width,
        min_body_height,
    ));
    if let Ok(mut cache) = BUBBLE_LAYOUT_CACHE.lock() {
        cache.put(key, computed.clone());
    }
    computed
}

/// Owned convenience wrapper around [`layout_bubble_cached`].
#[allow(dead_code)]
pub fn layout_bubble(
    content: &str,
    font_px: f32,
    max_body_width: Option<f32>,
    min_body_height: f32,
) -> BubbleLayout {
    (*layout_bubble_cached(content, font_px, max_body_width, min_body_height)).clone()
}

fn compute_bubble_layout(
    content: &str,
    font_px: f32,
    max_body_width: Option<f32>,
    min_body_height: f32,
) -> BubbleLayout {
    let m = BubbleMetrics::for_font(font_px);
    let regular_font = crate::ui::font();
    let strong_font = crate::ui::strong();
    let inner_max_w = max_body_width
        .map(|w| (w - m.pad_x * 2.0).max(m.font_px * 2.5))
        .unwrap_or(f32::INFINITY);

    let text_line_h = measure_single_run("Ag中", m.font_px, regular_font).height;
    let pill_text_h = measure_single_run("Ag中", m.pill_font_px, strong_font).height;
    let text_y_in_row = ((m.row_h - text_line_h) * 0.5).max(0.0);
    let pill_y_in_row = ((m.row_h - m.pill_h) * 0.5).max(0.0);
    let pill_text_y_in_pill = ((m.pill_h - pill_text_h) * 0.5).max(0.0);
    let space_w = measure_single_run("a b", m.font_px, regular_font).width
        - measure_single_run("ab", m.font_px, regular_font).width;
    let space_w = space_w.max(m.font_px * 0.25);

    let paragraphs: Vec<&str> = if content.is_empty() {
        vec![""]
    } else {
        content.split('\n').collect()
    };
    let last_para = paragraphs.len().saturating_sub(1);

    let mut items = Vec::new();
    let mut y = m.pad_y;
    let mut max_line_w = 0.0_f32;

    for (para_idx, para) in paragraphs.into_iter().enumerate() {
        let tokens = parse_bubble_tokens(para);
        let mut x = 0.0_f32;
        let mut prev_was_pill = false;
        let mut row_has_items = false;

        for (tok_idx, token) in tokens.iter().enumerate() {
            let next_is_pill = tokens
                .get(tok_idx + 1)
                .is_some_and(|t| !matches!(t, BubbleToken::Text(_)));

            match *token {
                BubbleToken::SoftPill(label) | BubbleToken::SolidPill(label) => {
                    let solid = matches!(token, BubbleToken::SolidPill(_));
                    let font = if solid { strong_font } else { regular_font };
                    let text_sz = measure_single_run(label, m.pill_font_px, font);
                    let pill_w = text_sz.width + m.pill_pad_x * 2.0;
                    let gap = if row_has_items { m.pill_gap } else { 0.0 };

                    if row_has_items && x + gap + pill_w > inner_max_w {
                        max_line_w = max_line_w.max(x);
                        y += m.row_h;
                        x = 0.0;
                    } else {
                        x += gap;
                    }

                    let rect = Rectangle::new(
                        Point::new(m.pad_x + x, y + pill_y_in_row),
                        Size::new(pill_w, m.pill_h),
                    );
                    let text_pos = Point::new(rect.x + m.pill_pad_x, rect.y + pill_text_y_in_pill);
                    items.push(LaidOutItem::Pill {
                        text: label.to_string(),
                        rect,
                        solid,
                        text_pos,
                    });
                    x += pill_w;
                    row_has_items = true;
                    prev_was_pill = true;
                }
                BubbleToken::Text(raw) => {
                    let mut slice = raw;
                    if prev_was_pill {
                        slice = slice.strip_prefix(' ').unwrap_or(slice);
                    }
                    if next_is_pill {
                        slice = slice.strip_suffix(' ').unwrap_or(slice);
                    }
                    if slice.is_empty() {
                        continue;
                    }

                    let leading_gap = if prev_was_pill && row_has_items {
                        m.pill_gap
                    } else {
                        0.0
                    };

                    if !inner_max_w.is_finite() {
                        x += leading_gap;
                        let sz = measure_single_run(slice, m.font_px, regular_font);
                        items.push(LaidOutItem::Text {
                            text: slice.to_string(),
                            pos: Point::new(m.pad_x + x, y + text_y_in_row),
                        });
                        x += sz.width;
                        row_has_items = true;
                        prev_was_pill = false;
                    } else {
                        // Linear `O(N)` piece-advance wrapping (avoids `O(N^2)` prefix re-shaping).
                        let pieces = split_wrappable_pieces(slice);
                        let mut buf = String::new();
                        let mut buf_start_x = x + leading_gap;
                        let mut approx_w = 0.0_f32;

                        for piece in pieces {
                            if buf.is_empty() && !row_has_items && piece == " " {
                                continue;
                            }
                            let piece_w = if piece == " " {
                                space_w
                            } else {
                                measure_single_run(piece, m.font_px, regular_font).width
                            };
                            if buf_start_x + approx_w + piece_w <= inner_max_w
                                || (buf.is_empty() && !row_has_items)
                            {
                                buf.push_str(piece);
                                approx_w += piece_w;
                            } else {
                                if !buf.is_empty() {
                                    let trimmed = buf.trim_end_matches(' ');
                                    if !trimmed.is_empty() {
                                        let exact_w =
                                            measure_single_run(trimmed, m.font_px, regular_font)
                                                .width;
                                        items.push(LaidOutItem::Text {
                                            text: trimmed.to_string(),
                                            pos: Point::new(
                                                m.pad_x + buf_start_x,
                                                y + text_y_in_row,
                                            ),
                                        });
                                        max_line_w = max_line_w.max(buf_start_x + exact_w);
                                    }
                                    buf.clear();
                                } else {
                                    max_line_w = max_line_w.max(buf_start_x);
                                }
                                y += m.row_h;
                                buf_start_x = 0.0;
                                approx_w = 0.0;
                                row_has_items = false;
                                if piece != " " {
                                    buf.push_str(piece);
                                    approx_w = piece_w;
                                }
                            }
                        }

                        if !buf.is_empty() {
                            let exact_w = measure_single_run(&buf, m.font_px, regular_font).width;
                            items.push(LaidOutItem::Text {
                                text: buf,
                                pos: Point::new(m.pad_x + buf_start_x, y + text_y_in_row),
                            });
                            x = buf_start_x + exact_w;
                            row_has_items = true;
                            prev_was_pill = false;
                        }
                    }
                }
            }
        }

        max_line_w = max_line_w.max(x);
        y += m.row_h;
        if para_idx < last_para {
            y += m.para_extra;
        }
    }

    let content_w = max_line_w.max(m.font_px * 2.0) + m.pad_x * 2.0;
    let body_w = match max_body_width {
        Some(fixed) => fixed.max(m.font_px * 3.5 + m.pad_x * 2.0),
        None => content_w,
    };
    let body_h = (y + m.pad_y)
        .max(min_body_height)
        .max(m.row_h + m.pad_y * 2.0);

    BubbleLayout {
        body_size: Size::new(body_w, body_h),
        items,
    }
}

/// Computes the clamped center coordinate of the beak along its edge and the
/// effective half-width so the concave shoulders never overlap corner arcs.
pub(super) fn beak_geometry(
    rect: Rectangle,
    tail: BubbleTail,
    m: BubbleMetrics,
    r: f32,
) -> (f32, f32) {
    let (span_lo, span_hi) = match tail.side {
        BubbleSide::Bottom | BubbleSide::Top => (rect.x + r, rect.x + rect.width - r),
        BubbleSide::Left | BubbleSide::Right => (rect.y + r, rect.y + rect.height - r),
    };
    let straight = (span_hi - span_lo).max(0.0);
    let half_w = m.beak_half_w.min(straight * 0.45);
    let lo = span_lo + half_w;
    let hi = span_hi - half_w;
    let t = tail.offset.clamp(0.0, 1.0);
    let raw = match tail.side {
        BubbleSide::Bottom | BubbleSide::Top => rect.x + rect.width * t,
        BubbleSide::Left | BubbleSide::Right => rect.y + rect.height * t,
    };
    let center = if lo <= hi {
        raw.clamp(lo, hi)
    } else {
        (span_lo + span_hi) * 0.5
    };
    (center, half_w)
}

/// Returns the screen point of the bubble's concave tail tip.
pub fn tail_tip_screen(body: Rectangle, tail: BubbleTail, m: BubbleMetrics) -> Point {
    let r = (body.width.min(body.height) * 0.5).min(m.max_corner_r);
    let (c, _) = beak_geometry(body, tail, m, r);
    match tail.side {
        BubbleSide::Bottom => Point::new(c, body.y + body.height + m.beak_h),
        BubbleSide::Top => Point::new(c, body.y - m.beak_h),
        BubbleSide::Left => Point::new(body.x - m.beak_h, c),
        BubbleSide::Right => Point::new(body.x + body.width + m.beak_h, c),
    }
}

/// Places a bubble body's top-left corner so its tail tip lands cleanly on `tip`.
pub fn body_tl_for_tip(tip: Point, body_size: Size, tail: BubbleTail, m: BubbleMetrics) -> Point {
    let t = tail.offset.clamp(0.0, 1.0);
    match tail.side {
        BubbleSide::Bottom => Point::new(
            tip.x - body_size.width * t,
            tip.y - body_size.height - m.beak_h,
        ),
        BubbleSide::Top => Point::new(tip.x - body_size.width * t, tip.y + m.beak_h),
        BubbleSide::Left => Point::new(tip.x + m.beak_h, tip.y - body_size.height * t),
        BubbleSide::Right => Point::new(
            tip.x - body_size.width - m.beak_h,
            tip.y - body_size.height * t,
        ),
    }
}

/// Projects a pointer coordinate onto the nearest of the 4 bubble edges to
/// interactively drag the tail around the bubble (with soft center-snapping).
pub fn project_tail_from_point(body: Rectangle, target: Point, m: BubbleMetrics) -> BubbleTail {
    let cx = body.x + body.width * 0.5;
    let cy = body.y + body.height * 0.5;
    let dx = (target.x - cx) / (body.width * 0.5).max(1.0);
    let dy = (target.y - cy) / (body.height * 0.5).max(1.0);

    let side = if dy.abs() >= dx.abs() {
        if dy >= 0.0 {
            BubbleSide::Bottom
        } else {
            BubbleSide::Top
        }
    } else if dx >= 0.0 {
        BubbleSide::Right
    } else {
        BubbleSide::Left
    };

    let (span_start, span_len, coord) = match side {
        BubbleSide::Bottom | BubbleSide::Top => (body.x, body.width.max(1.0), target.x),
        BubbleSide::Left | BubbleSide::Right => (body.y, body.height.max(1.0), target.y),
    };
    let r = (body.width.min(body.height) * 0.5).min(m.max_corner_r);
    let margin = (r + m.beak_half_w * 0.7).min(span_len * 0.42);
    let mid = span_start + span_len * 0.5;
    let snapped = if (coord - mid).abs() <= TAIL_CENTER_SNAP_PX {
        mid
    } else {
        coord.clamp(span_start + margin, span_start + span_len - margin)
    };
    let offset = ((snapped - span_start) / span_len).clamp(0.08, 0.92);

    BubbleTail { side, offset }
}

/// Builds ONE continuous closed Bezier path combining the rounded card/capsule
/// and its C1-continuous concave pointer beak (zero overlap seam!).
pub fn build_bubble_path(body: Rectangle, tail: BubbleTail, m: BubbleMetrics, expand: f32) -> Path {
    paths::canvas_path(|sink| paths::emit_bubble(sink, body, tail, m, expand))
}

fn rounded_pill_path(rect: Rectangle, radius: f32) -> Path {
    paths::canvas_path(|sink| paths::emit_rounded_rect(sink, rect, radius))
}

/// Draws the smooth Gaussian-falloff ambient shadow + unified concave bubble fill + hairline border.
/// Used both for committed bubbles and as the live breathing backdrop under `text_editor`.
pub fn draw_bubble_backdrop(
    frame: &mut Frame,
    body: Rectangle,
    tail: BubbleTail,
    font_px: f32,
    style: AnnotationStyle,
) {
    let m = BubbleMetrics::for_font(font_px);
    let pal = BubblePalette::from_style(style);

    for step in paths::bubble_shadow_steps(body, m, pal.is_light, style.opacity) {
        let shadow_path = rounded_pill_path(step.rect, step.radius);
        frame.fill(&shadow_path, Color::from_rgba(0.0, 0.0, 0.0, step.alpha));
    }

    let main_path = build_bubble_path(body, tail, m, 0.0);
    let border_w = (m.font_px / 14.0).clamp(0.4, 2.5);
    frame.fill(&main_path, pal.bg);
    frame.stroke(
        &main_path,
        Stroke::default()
            .with_width(border_w)
            .with_color(pal.border),
    );
}

/// Renders a complete committed bubble annotation (backdrop + inline text & pills).
pub fn draw_bubble(
    frame: &mut Frame,
    body: Rectangle,
    tail: BubbleTail,
    content: &str,
    font_px: f32,
    fixed_width: bool,
    style: AnnotationStyle,
) {
    let m = BubbleMetrics::for_font(font_px);
    let pal = BubblePalette::from_style(style);
    let layout = layout_bubble_cached(
        content,
        font_px,
        fixed_width.then_some(body.width),
        body.height,
    );
    let render_body = Rectangle::new(
        body.position(),
        Size::new(
            if fixed_width {
                body.width
            } else {
                layout.body_size.width
            },
            layout.body_size.height.max(body.height),
        ),
    );

    draw_bubble_backdrop(frame, render_body, tail, font_px, style);

    let regular_font = crate::ui::font();
    let strong_font = crate::ui::strong();

    for item in &layout.items {
        match item {
            LaidOutItem::Text { text, pos } => {
                frame.fill_text(CanvasText {
                    content: text.clone(),
                    position: Point::new(render_body.x + pos.x, render_body.y + pos.y),
                    max_width: f32::INFINITY,
                    color: pal.text,
                    size: m.font_px.into(),
                    line_height: iced::widget::text::LineHeight::Relative(1.2),
                    font: regular_font,
                    shaping: iced::widget::text::Shaping::Advanced,
                    ..CanvasText::default()
                });
            }
            LaidOutItem::Pill {
                text,
                rect,
                solid,
                text_pos,
            } => {
                let pill_rect = Rectangle::new(
                    Point::new(render_body.x + rect.x, render_body.y + rect.y),
                    rect.size(),
                );
                let pill_path = rounded_pill_path(pill_rect, m.pill_radius);
                let (bg, fg, font) = if *solid {
                    (pal.solid_pill_bg, pal.solid_pill_text, strong_font)
                } else {
                    (pal.soft_pill_bg, pal.soft_pill_text, regular_font)
                };
                frame.fill(&pill_path, bg);
                frame.fill_text(CanvasText {
                    content: text.clone(),
                    position: Point::new(render_body.x + text_pos.x, render_body.y + text_pos.y),
                    max_width: f32::INFINITY,
                    color: fg,
                    size: m.pill_font_px.into(),
                    line_height: iced::widget::text::LineHeight::Relative(1.2),
                    font,
                    shaping: iced::widget::text::Shaping::Advanced,
                    ..CanvasText::default()
                });
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn inline_badge_parser_handles_soft_solid_and_unclosed_brackets() {
        let tokens = parse_bubble_tokens("Change of airport [IST] > [SAW] [[1d 2h]]");
        assert_eq!(
            tokens,
            vec![
                BubbleToken::Text("Change of airport "),
                BubbleToken::SoftPill("IST"),
                BubbleToken::Text(" > "),
                BubbleToken::SoftPill("SAW"),
                BubbleToken::Text(" "),
                BubbleToken::SolidPill("1d 2h"),
            ]
        );

        // Plain text and malformed brackets degrade cleanly to plain Text.
        assert_eq!(
            parse_bubble_tokens("普通批注 [未闭合 [] [[]]"),
            vec![BubbleToken::Text("普通批注 [未闭合 [] [[]]")]
        );
    }

    #[test]
    fn bubble_tail_projection_switches_sides_and_snaps_center() {
        let body = Rectangle::new(Point::new(100.0, 100.0), Size::new(200.0, 40.0));
        let m = BubbleMetrics::for_font(14.0);

        // Near bottom center -> snaps cleanly to 0.5.
        let b = project_tail_from_point(body, Point::new(203.0, 160.0), m);
        assert_eq!(b.side, BubbleSide::Bottom);
        assert!((b.offset - 0.5).abs() < 1e-4);

        // Near top-left -> switches to Top with left-biased offset.
        let t = project_tail_from_point(body, Point::new(135.0, 70.0), m);
        assert_eq!(t.side, BubbleSide::Top);
        assert!(t.offset < 0.35);

        // Right side -> switches to Right.
        let r = project_tail_from_point(body, Point::new(330.0, 120.0), m);
        assert_eq!(r.side, BubbleSide::Right);
    }

    #[test]
    fn palette_auto_contrasts_dark_and_light_bubbles() {
        let dark = BubblePalette::from_style(AnnotationStyle::default_bubble());
        assert!(!dark.is_light);
        assert!(dark.text.r > 0.9);
        assert!(dark.solid_pill_bg.r > 0.9);
        assert!(dark.solid_pill_text.r < 0.2);

        let mut light_style = AnnotationStyle::default_bubble();
        light_style.color = [1.0, 1.0, 1.0, 1.0];
        let light = BubblePalette::from_style(light_style);
        assert!(light.is_light);
        assert_eq!(light.bg, Palette::LIGHT.toolbar);
        assert_eq!(light.text, Palette::LIGHT.text);
        assert!(light.border.r > 0.99 && light.border.g > 0.99 && light.border.b > 0.99);
        assert!((light.border.a - 0.78).abs() < 1e-4);
        assert!(light.solid_pill_bg.r < 0.2);
        assert!(light.solid_pill_text.r > 0.9);
    }

    #[test]
    fn bubble_scales_linearly_down_at_low_zoom() {
        let m_full = BubbleMetrics::for_font(14.0);
        let m_quarter = BubbleMetrics::for_font(3.5);
        assert!((m_quarter.font_px / m_full.font_px - 0.25).abs() < 1e-4);
        assert!((m_quarter.row_h / m_full.row_h - 0.25).abs() < 1e-4);
        assert!((m_quarter.pad_x / m_full.pad_x - 0.25).abs() < 1e-4);
        assert!((m_quarter.beak_h / m_full.beak_h - 0.25).abs() < 1e-4);

        let full = layout_bubble_cached("核对数据 [关键]", 14.0, None, 0.0);
        let quarter = layout_bubble_cached("核对数据 [关键]", 3.5, None, 0.0);
        let ratio_h = quarter.body_size.height / full.body_size.height;
        assert!(
            (ratio_h - 0.25).abs() < 0.04,
            "expected ~0.25 height ratio at 25% zoom, got {ratio_h}"
        );
    }
}
