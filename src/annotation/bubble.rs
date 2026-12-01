//! Apple / Linear-style modern speech bubble annotation engine:
//! - Unified single-path rounded card / capsule with a C1-continuous concave Bezier beak
//! - Soft multi-layer ambient drop shadow (works crisply even on white PDF pages)
//! - Lightweight inline badge syntax: `[tag]` -> soft pill, `[[emphasis]]` -> inverted solid pill
//! - Automatic high-contrast text & badge palette for Ink Black, Pure White, and any custom color

use iced::advanced::graphics::text::Paragraph;
use iced::advanced::text::{self as iced_text, Paragraph as _};
use iced::widget::canvas::{Frame, Path, Stroke, Text as CanvasText};
use iced::{Color, Point, Rectangle, Size};
use serde::{Deserialize, Serialize};

use super::model::{AnnotationStyle, rgba_with_opacity};

/// Magic Bezier constant `(4/3) * tan(pi/8)` for quarter-circle corner arcs.
const KAPPA: f32 = 0.552_284_8;
/// Snap threshold (logical px) when dragging the tail handle near an edge's midpoint.
const TAIL_CENTER_SNAP_PX: f32 = 7.0;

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
        let f = font_px.max(8.0);
        let pill_h = f * 1.42;
        Self {
            font_px: f,
            pad_x: f * 0.96,
            pad_y: f * 0.56,
            row_h: f * 1.56,
            para_extra: f * 0.52,
            pill_font_px: (f * 0.90).max(7.0),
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
        let bg = rgba_with_opacity(style.color, op);

        if is_light {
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
/// auto-sized capsule (`max_body_width == None`) or a fixed-width wrapping card.
pub fn layout_bubble(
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
                    let text_pos = Point::new(
                        rect.x + m.pill_pad_x,
                        rect.y + pill_text_y_in_pill,
                    );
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
                    // Trim a single space adjacent to a pill because `m.pill_gap`
                    // already provides crisp optical breathing room around pills.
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
                        let pieces = split_wrappable_pieces(slice);
                        let mut buf = String::new();
                        let mut buf_start_x = x + leading_gap;
                        let mut cur_x = buf_start_x;

                        for piece in pieces {
                            if buf.is_empty() && !row_has_items && piece == " " {
                                continue;
                            }
                            let candidate = format!("{buf}{piece}");
                            let cand_w = measure_single_run(&candidate, m.font_px, regular_font).width;
                            if buf_start_x + cand_w <= inner_max_w || (buf.is_empty() && !row_has_items) {
                                buf = candidate;
                                cur_x = buf_start_x + cand_w;
                            } else {
                                if !buf.is_empty() {
                                    let trimmed = buf.trim_end_matches(' ');
                                    if !trimmed.is_empty() {
                                        let w = measure_single_run(trimmed, m.font_px, regular_font).width;
                                        items.push(LaidOutItem::Text {
                                            text: trimmed.to_string(),
                                            pos: Point::new(m.pad_x + buf_start_x, y + text_y_in_row),
                                        });
                                        cur_x = buf_start_x + w;
                                    }
                                    buf.clear();
                                }
                                max_line_w = max_line_w.max(cur_x);
                                y += m.row_h;
                                buf_start_x = 0.0;
                                cur_x = 0.0;
                                row_has_items = false;
                                if piece != " " {
                                    buf.push_str(piece);
                                    cur_x = measure_single_run(&buf, m.font_px, regular_font).width;
                                }
                            }
                        }

                        if !buf.is_empty() {
                            items.push(LaidOutItem::Text {
                                text: buf,
                                pos: Point::new(m.pad_x + buf_start_x, y + text_y_in_row),
                            });
                            x = cur_x;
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
    let body_h = (y + m.pad_y).max(min_body_height).max(m.row_h + m.pad_y * 2.0);

    BubbleLayout {
        body_size: Size::new(body_w, body_h),
        items,
    }
}

/// Computes the clamped center coordinate of the beak along its edge and the
/// effective half-width so the concave shoulders never overlap corner arcs.
fn beak_geometry(rect: Rectangle, tail: BubbleTail, m: BubbleMetrics, r: f32) -> (f32, f32) {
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
pub fn build_bubble_path(
    body: Rectangle,
    tail: BubbleTail,
    m: BubbleMetrics,
    expand: f32,
) -> Path {
    let rect = Rectangle::new(
        Point::new(body.x - expand, body.y - expand),
        Size::new(
            (body.width + expand * 2.0).max(2.0),
            (body.height + expand * 2.0).max(2.0),
        ),
    );
    let x0 = rect.x;
    let y0 = rect.y;
    let x1 = rect.x + rect.width;
    let y1 = rect.y + rect.height;
    let r = (rect.width.min(rect.height) * 0.5).min(m.max_corner_r + expand);
    let k = r * KAPPA;
    let (tc, hw) = beak_geometry(rect, tail, m, r);
    let bh = m.beak_h + expand * 0.35;
    let draw_beak = hw >= 1.5 && bh >= 1.5;

    Path::new(|b| {
        // Start at top-left after corner arc.
        b.move_to(Point::new(x0 + r, y0));

        // Top edge (left -> right)
        if draw_beak && tail.side == BubbleSide::Top {
            b.line_to(Point::new(tc - hw, y0));
            b.bezier_curve_to(
                Point::new(tc - hw * 0.42, y0),
                Point::new(tc - hw * 0.10, y0 - bh * 0.72),
                Point::new(tc, y0 - bh),
            );
            b.bezier_curve_to(
                Point::new(tc + hw * 0.10, y0 - bh * 0.72),
                Point::new(tc + hw * 0.42, y0),
                Point::new(tc + hw, y0),
            );
        }
        b.line_to(Point::new(x1 - r, y0));
        // Top-right corner
        b.bezier_curve_to(
            Point::new(x1 - r + k, y0),
            Point::new(x1, y0 + r - k),
            Point::new(x1, y0 + r),
        );

        // Right edge (top -> bottom)
        if draw_beak && tail.side == BubbleSide::Right {
            b.line_to(Point::new(x1, tc - hw));
            b.bezier_curve_to(
                Point::new(x1, tc - hw * 0.42),
                Point::new(x1 + bh * 0.72, tc - hw * 0.10),
                Point::new(x1 + bh, tc),
            );
            b.bezier_curve_to(
                Point::new(x1 + bh * 0.72, tc + hw * 0.10),
                Point::new(x1, tc + hw * 0.42),
                Point::new(x1, tc + hw),
            );
        }
        b.line_to(Point::new(x1, y1 - r));
        // Bottom-right corner
        b.bezier_curve_to(
            Point::new(x1, y1 - r + k),
            Point::new(x1 - r + k, y1),
            Point::new(x1 - r, y1),
        );

        // Bottom edge (right -> left)
        if draw_beak && tail.side == BubbleSide::Bottom {
            b.line_to(Point::new(tc + hw, y1));
            b.bezier_curve_to(
                Point::new(tc + hw * 0.42, y1),
                Point::new(tc + hw * 0.10, y1 + bh * 0.72),
                Point::new(tc, y1 + bh),
            );
            b.bezier_curve_to(
                Point::new(tc - hw * 0.10, y1 + bh * 0.72),
                Point::new(tc - hw * 0.42, y1),
                Point::new(tc - hw, y1),
            );
        }
        b.line_to(Point::new(x0 + r, y1));
        // Bottom-left corner
        b.bezier_curve_to(
            Point::new(x0 + r - k, y1),
            Point::new(x0, y1 - r + k),
            Point::new(x0, y1 - r),
        );

        // Left edge (bottom -> top)
        if draw_beak && tail.side == BubbleSide::Left {
            b.line_to(Point::new(x0, tc + hw));
            b.bezier_curve_to(
                Point::new(x0, tc + hw * 0.42),
                Point::new(x0 - bh * 0.72, tc + hw * 0.10),
                Point::new(x0 - bh, tc),
            );
            b.bezier_curve_to(
                Point::new(x0 - bh * 0.72, tc - hw * 0.10),
                Point::new(x0, tc - hw * 0.42),
                Point::new(x0, tc - hw),
            );
        }
        b.line_to(Point::new(x0, y0 + r));
        // Top-left corner
        b.bezier_curve_to(
            Point::new(x0, y0 + r - k),
            Point::new(x0 + r - k, y0),
            Point::new(x0 + r, y0),
        );

        b.close();
    })
}

fn rounded_pill_path(rect: Rectangle, radius: f32) -> Path {
    let r = radius.min(rect.width * 0.5).min(rect.height * 0.5);
    let k = r * KAPPA;
    let x0 = rect.x;
    let y0 = rect.y;
    let x1 = rect.x + rect.width;
    let y1 = rect.y + rect.height;
    Path::new(|b| {
        b.move_to(Point::new(x0 + r, y0));
        b.line_to(Point::new(x1 - r, y0));
        b.bezier_curve_to(Point::new(x1 - r + k, y0), Point::new(x1, y0 + r - k), Point::new(x1, y0 + r));
        b.line_to(Point::new(x1, y1 - r));
        b.bezier_curve_to(Point::new(x1, y1 - r + k), Point::new(x1 - r + k, y1), Point::new(x1 - r, y1));
        b.line_to(Point::new(x0 + r, y1));
        b.bezier_curve_to(Point::new(x0 + r - k, y1), Point::new(x0, y1 - r + k), Point::new(x0, y1 - r));
        b.line_to(Point::new(x0, y0 + r));
        b.bezier_curve_to(Point::new(x0, y0 + r - k), Point::new(x0 + r - k, y0), Point::new(x0 + r, y0));
        b.close();
    })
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
    let op = style.opacity.clamp(0.1, 1.0);

    // Multi-step analytical Gaussian falloff shadow (16 sub-pixel steps, <1.5% alpha per step)
    // so there is zero staircase banding and no ghosted double-tip hanging beneath the beak.
    const SHADOW_STEPS: usize = 16;
    let blur_r = (m.font_px * 0.78).clamp(6.0, 22.0);
    let offset_y = (m.font_px * 0.22).clamp(1.5, 6.0);
    let peak_alpha = if pal.is_light { 0.14 } else { 0.20 } * op;
    let base_r = (body.width.min(body.height) * 0.5).min(m.max_corner_r);

    let gaussian = |u: f32| -> f32 {
        let fade = 1.0 - u;
        peak_alpha * (-3.2 * u * u).exp() * fade * fade
    };

    let mut prev_cum = 0.0_f32;
    for i in 0..SHADOW_STEPS {
        // Walk from outermost (u = 1.0 - step) inward to tightest (u = 0.0).
        let u = 1.0 - (i + 1) as f32 / SHADOW_STEPS as f32;
        let target_cum = gaussian(u);
        let step_alpha = ((target_cum - prev_cum) / (1.0 - prev_cum).max(1e-4)).clamp(0.0, 1.0);
        prev_cum = target_cum;
        if step_alpha < 0.0005 {
            continue;
        }
        let expand = u * blur_r;
        let dy = (0.30 + 0.70 * u) * offset_y;
        let shadow_rect = Rectangle::new(
            Point::new(body.x - expand, body.y - expand + dy),
            Size::new(body.width + expand * 2.0, body.height + expand * 2.0),
        );
        let shadow_path = rounded_pill_path(shadow_rect, base_r + expand * 0.65);
        frame.fill(&shadow_path, Color::from_rgba(0.0, 0.0, 0.0, step_alpha));
    }

    let main_path = build_bubble_path(body, tail, m, 0.0);
    frame.fill(&main_path, pal.bg);
    frame.stroke(
        &main_path,
        Stroke::default().with_width(0.8).with_color(pal.border),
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
    let layout = layout_bubble(
        content,
        font_px,
        fixed_width.then_some(body.width),
        body.height,
    );
    let render_body = Rectangle::new(
        body.position(),
        Size::new(
            if fixed_width { body.width } else { layout.body_size.width },
            layout.body_size.height.max(body.height),
        ),
    );

    draw_bubble_backdrop(frame, render_body, tail, font_px, style);

    let regular_font = crate::ui::font();
    let strong_font = crate::ui::strong();

    for item in layout.items {
        match item {
            LaidOutItem::Text { text, pos } => {
                frame.fill_text(CanvasText {
                    content: text,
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
                let (bg, fg, font) = if solid {
                    (pal.solid_pill_bg, pal.solid_pill_text, strong_font)
                } else {
                    (pal.soft_pill_bg, pal.soft_pill_text, regular_font)
                };
                frame.fill(&pill_path, bg);
                frame.fill_text(CanvasText {
                    content: text,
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
        assert!(light.text.r < 0.2);
        assert!(light.solid_pill_bg.r < 0.2);
        assert!(light.solid_pill_text.r > 0.9);
    }
}
