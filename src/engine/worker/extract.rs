//! Page geometry mapping, vector rule detection, text/font extraction, and links.

use pdfium_render::prelude::*;

use crate::engine::table::Rule;
use crate::engine::text::{self, Glyph, LINK_LIMIT, PageText, Rect, URI_LIMIT};
use crate::engine::{Link, PageSize, Target, markdown};

/// Maps PDF page space (origin bottom-left, unrotated, possibly offset by the
/// crop box) to view space (origin top-left, rotated as displayed).
pub(super) struct ViewMap {
    pub(super) origin: (f32, f32),
    pub(super) x_axis: (f32, f32),
    pub(super) y_axis: (f32, f32),
}

impl ViewMap {
    pub(super) fn new(page: &PdfPage) -> Self {
        // Probe PDFium's own transform at a high scale and recover the
        // affine map from three points. Page rotation is always a multiple
        // of 90°, so the axes can be snapped to exact unit vectors.
        const SCALE: f32 = 64.0;
        const SPAN: f32 = 1024.0;

        let config = PdfRenderConfig::new().scale_page_by_factor(SCALE);
        let probe = |x: f32, y: f32| {
            page.points_to_pixels(PdfPoints::new(x), PdfPoints::new(y), &config)
                .map(|(x, y)| (x as f32 / SCALE, y as f32 / SCALE))
        };

        match (probe(0.0, 0.0), probe(SPAN, 0.0), probe(0.0, SPAN)) {
            (Ok(origin), Ok(x), Ok(y)) => Self {
                origin,
                x_axis: (
                    ((x.0 - origin.0) / SPAN).round(),
                    ((x.1 - origin.1) / SPAN).round(),
                ),
                y_axis: (
                    ((y.0 - origin.0) / SPAN).round(),
                    ((y.1 - origin.1) / SPAN).round(),
                ),
            },
            _ => Self {
                origin: (0.0, page.height().value),
                x_axis: (1.0, 0.0),
                y_axis: (0.0, -1.0),
            },
        }
    }

    pub(super) fn point(&self, x: f32, y: f32) -> (f32, f32) {
        (
            self.origin.0 + self.x_axis.0 * x + self.y_axis.0 * y,
            self.origin.1 + self.x_axis.1 * x + self.y_axis.1 * y,
        )
    }

    /// Maps a point in view space (top-left origin, rotated as displayed)
    /// back into unrotated PDF page user space (bottom-left origin).
    pub(super) fn inverse_point(&self, vx: f32, vy: f32) -> (f32, f32) {
        let dx = vx - self.origin.0;
        let dy = vy - self.origin.1;
        (
            dx * self.x_axis.0 + dy * self.x_axis.1,
            dx * self.y_axis.0 + dy * self.y_axis.1,
        )
    }

    /// Maps a rectangle in view space (`[x0..x1, y0..y1]`, top-left origin)
    /// back into unrotated PDF page user space.
    pub(super) fn inverse_rect(&self, x0: f32, y0: f32, x1: f32, y1: f32) -> PdfRect {
        let a = self.inverse_point(x0, y0);
        let b = self.inverse_point(x1, y1);
        PdfRect::new(
            PdfPoints::new(a.1.min(b.1)),
            PdfPoints::new(a.0.min(b.0)),
            PdfPoints::new(a.1.max(b.1)),
            PdfPoints::new(a.0.max(b.0)),
        )
    }

    fn direction(&self, matrix: &PdfMatrix) -> (f32, f32) {
        (
            self.x_axis.0 * matrix.a() + self.y_axis.0 * matrix.b(),
            self.x_axis.1 * matrix.a() + self.y_axis.1 * matrix.b(),
        )
    }

    // A landscape N-up sheet can contain only sideways text. Rotate the
    // export coordinates only when *every* printable glyph agrees. A margin
    // label or diagonal watermark on a normal page must remain filtered out.
    fn common_quarter_turn(&self, text: &PdfPageText) -> Option<bool> {
        let mut clockwise = None;
        for ch in text.chars().iter() {
            if ch
                .unicode_char()
                .is_none_or(|c| c.is_control() || c.is_whitespace())
            {
                continue;
            }
            let (across, down) = self.direction(&ch.matrix().ok()?);
            if down.abs() < 0.0001
                || across.abs() > 0.01 * down.abs()
                || clockwise.is_some_and(|v| v != (down > 0.0))
            {
                return None;
            }
            clockwise = Some(down > 0.0);
        }
        clockwise
    }

    fn upright(&self, size: PageSize, clockwise: bool) -> Self {
        let turn = |(x, y): (f32, f32)| if clockwise { (y, -x) } else { (-y, x) };
        let (x, y) = self.origin;
        Self {
            origin: if clockwise {
                (y, size.width - x)
            } else {
                (size.height - y, x)
            },
            x_axis: turn(self.x_axis),
            y_axis: turn(self.y_axis),
        }
    }

    pub(super) fn rect(&self, rect: &PdfRect) -> Rect {
        let a = self.point(rect.left().value, rect.bottom().value);
        let b = self.point(rect.right().value, rect.top().value);

        Rect {
            x0: a.0.min(b.0),
            y0: a.1.min(b.1),
            x1: a.0.max(b.0),
            y1: a.1.max(b.1),
        }
    }
}

/// Paths with more segments than this are artwork, not ruling.
const RULE_PATH_SEGMENTS: usize = 4_000;
/// Upper bound on segments examined per page, so a page of dense vector art
/// cannot stall an export.
const RULE_PAGE_SEGMENTS: usize = 40_000;
/// Anything at most this thick is a line, however it was painted.
const RULE_THICKNESS: f32 = 3.0;
const RULE_MIN_LENGTH: f32 = 6.0;

/// Keep ruling and glyph boxes in the same orientation for table detection.
pub(super) fn markdown_page(page: &PdfPage, mut size: PageSize) -> markdown::Page {
    let mut map = ViewMap::new(page);
    let text = page
        .text()
        .ok()
        .map(|text| {
            let Some(clockwise) = map.common_quarter_turn(&text) else {
                return mapped_text(&text, &map, true);
            };
            map = map.upright(size, clockwise);
            std::mem::swap(&mut size.width, &mut size.height);
            let mut text = mapped_text(&text, &map, true);
            // PDFium can enumerate sideways lines from bottom to top.
            // Each imposed page is a Form XObject in source order. Retain
            // that order so adjacent columns of a handout never interleave.
            let forms = page
                .objects()
                .iter()
                .filter(|obj| obj.as_x_object_form_object().is_some())
                .filter_map(|obj| obj.bounds().ok())
                .take(100)
                .map(|quad| map.rect(&quad.to_rect()))
                .collect::<Vec<_>>();
            text.lines.sort_by_cached_key(|line| {
                let r = line.rect;
                let form = forms
                    .iter()
                    .position(|area| area.contains((r.x0 + r.x1) * 0.5, r.center_y()))
                    .unwrap_or(forms.len());
                (
                    form,
                    (r.center_y() * 2.0).round() as i32,
                    r.x0.round() as i32,
                )
            });
            text
        })
        .unwrap_or_default();
    let mut rules = Vec::new();
    let mut budget = RULE_PAGE_SEGMENTS;
    collect_rules(page.objects().iter(), &[], &map, &mut budget, &mut rules);
    markdown::Page::new(&text, size, rules)
}

fn collect_rules<'a>(
    objects: impl Iterator<Item = PdfPageObject<'a>>,
    // Matrices of the enclosing form objects, innermost first.
    forms: &[PdfMatrix],
    map: &ViewMap,
    budget: &mut usize,
    out: &mut Vec<Rule>,
) {
    for object in objects {
        if let Some(form) = object.as_x_object_form_object() {
            if forms.len() < 4
                && let Ok(matrix) = form.matrix()
            {
                let mut nested = vec![matrix];
                nested.extend_from_slice(forms);
                collect_rules(form.iter(), &nested, map, budget, out);
            }
            continue;
        }

        let Some(path) = object.as_path_object() else {
            continue;
        };

        let segments = path.segments();
        let count = segments.len() as usize;

        if !(2..=RULE_PATH_SEGMENTS).contains(&count) || count > *budget {
            continue;
        }

        *budget -= count;

        let Ok(own) = path.matrix() else {
            continue;
        };

        // Path coordinates are local: apply the path's matrix, then each
        // enclosing form's, then the page's own transform.
        let place = |x: PdfPoints, y: PdfPoints| {
            let mut point = own.apply_to_points(x, y);

            for form in forms {
                point = form.apply_to_points(point.0, point.1);
            }

            map.point(point.0.value, point.1.value)
        };

        let mut edges: Vec<((f32, f32), (f32, f32))> = Vec::new();
        let mut start = (0.0, 0.0);
        let mut current = (0.0, 0.0);
        let mut bounds = (
            f32::INFINITY,
            f32::INFINITY,
            f32::NEG_INFINITY,
            f32::NEG_INFINITY,
        );
        let mut curved = false;

        for segment in segments.iter() {
            let point = place(segment.x(), segment.y());

            bounds = (
                bounds.0.min(point.0),
                bounds.1.min(point.1),
                bounds.2.max(point.0),
                bounds.3.max(point.1),
            );

            match segment.segment_type() {
                PdfPathSegmentType::MoveTo => start = point,
                PdfPathSegmentType::LineTo => edges.push((current, point)),
                _ => curved = true,
            }

            current = point;

            if segment.is_close() {
                edges.push((current, start));
                current = start;
            }
        }

        let (width, height) = (bounds.2 - bounds.0, bounds.3 - bounds.1);

        // A sliver, stroked or filled, is a single rule along its length.
        if width.min(height) <= RULE_THICKNESS {
            if !curved && width.max(height) >= RULE_MIN_LENGTH {
                out.push(if width >= height {
                    Rule {
                        horizontal: true,
                        at: (bounds.1 + bounds.3) * 0.5,
                        from: bounds.0,
                        to: bounds.2,
                    }
                } else {
                    Rule {
                        horizontal: false,
                        at: (bounds.0 + bounds.2) * 0.5,
                        from: bounds.1,
                        to: bounds.3,
                    }
                });
            }
            continue;
        }

        // Otherwise only outlines count: the edges of a stroked box or of a
        // whole grid drawn as one path. A filled area is a background.
        if !path.is_stroked().unwrap_or(false) {
            continue;
        }

        let straight: Vec<Rule> = edges
            .iter()
            .filter_map(|(a, b)| {
                let (dx, dy) = ((b.0 - a.0).abs(), (b.1 - a.1).abs());

                if dy <= 0.7 && dx >= RULE_MIN_LENGTH {
                    Some(Rule {
                        horizontal: true,
                        at: (a.1 + b.1) * 0.5,
                        from: a.0.min(b.0),
                        to: a.0.max(b.0),
                    })
                } else if dx <= 0.7 && dy >= RULE_MIN_LENGTH {
                    Some(Rule {
                        horizontal: false,
                        at: (a.0 + b.0) * 0.5,
                        from: a.1.min(b.1),
                        to: a.1.max(b.1),
                    })
                } else {
                    None
                }
            })
            .collect();

        // A box with rounded corners: its four sides stop short of one
        // another, so give the frame its full extent or they would read as
        // unrelated rules.
        let sides = edges
            .iter()
            .filter(|(a, b)| (b.0 - a.0).abs().max((b.1 - a.1).abs()) > 0.5)
            .count();

        if curved && straight.len() == 4 && sides == 4 {
            for (horizontal, at) in [
                (true, bounds.1),
                (true, bounds.3),
                (false, bounds.0),
                (false, bounds.2),
            ] {
                out.push(Rule {
                    horizontal,
                    at,
                    from: if horizontal { bounds.0 } else { bounds.1 },
                    to: if horizontal { bounds.2 } else { bounds.3 },
                });
            }
        } else {
            out.extend(straight);
        }
    }
}

/// Selection and search always use the displayed page coordinates.
pub(super) fn extract(page: &PdfPage) -> Option<PageText> {
    Some(mapped_text(&page.text().ok()?, &ViewMap::new(page), false))
}

fn mapped_text(text: &PdfPageText, map: &ViewMap, styled: bool) -> PageText {
    let chars = text.chars();
    let mut glyphs = Vec::with_capacity(chars.len());
    let mut fonts = Fonts::default();
    // Which font each glyph uses, parallel to `glyphs`.
    let mut glyph_fonts: Vec<usize> = Vec::new();

    for char in chars.iter() {
        let ch = match char.unicode_char() {
            Some('\r') | None => continue,
            Some('\n') => '\n',
            // PDFium reports a hyphen that breaks a word across lines as U+0002.
            Some('\u{2}') => '-',
            Some('\u{a0}') => ' ',
            Some(ch) if ch.is_control() || matches!(ch, '\u{fffe}' | '\u{ffff}') => continue,
            Some(ch) => ch,
        };

        let rect = if ch.is_whitespace() {
            Rect::default()
        } else {
            char.loose_bounds()
                .or_else(|_| char.tight_bounds())
                .map(|bounds| map.rect(&bounds))
                .unwrap_or_default()
        };

        let mut glyph = Glyph {
            ch,
            rect,
            size: 0.0,
            style: 0,
        };

        if styled {
            let mut font = usize::MAX;

            if !rect.is_empty() {
                // A quarter turn puts the vertical font scale in c instead
                // of d. Measure the complete axis in the text matrix.
                let matrix = char.matrix().unwrap_or_else(|_| PdfMatrix::identity());
                glyph.size = char.unscaled_font_size().value * matrix.c().hypot(matrix.d());
                font = fonts.intern(&char);
                glyph.style = fonts.entries[font].style;
                fonts.entries[font].observe(ch, rect.width() / glyph.size.max(0.1));

                let (across, down) = map.direction(&matrix);
                if down.abs() > 0.2 * across.hypot(down) || across < 0.0 {
                    glyph.style |= markdown::ROTATED;
                }
            }

            glyph_fonts.push(font);
        }

        glyphs.push(glyph);
    }

    // Judged once per font, not once per glyph: it sorts every advance the
    // font was seen at.
    let monospaced: Vec<bool> = fonts.entries.iter().map(Font::is_monospaced).collect();

    for (glyph, font) in glyphs.iter_mut().zip(&glyph_fonts) {
        if monospaced.get(*font).copied().unwrap_or(false) {
            glyph.style |= text::MONO;
        }
    }

    PageText::new(glyphs)
}

/// How many markup comments one page keeps. A page with more was not made to be read.
const COMMENT_LIMIT: usize = 512;
/// Comment text longer than this is cut off in the hover popup.
const COMMENT_TEXT_LIMIT: usize = 2_000;
/// Stamp annotations Folio Flow writes for its own ink. Their contents are not comments.
const FOLIO_STAMP_CREATOR: &str = "Folio Flow";

/// Reads comments attached to markup annotations (a highlight's note, a sticky
/// note, and the same for underline, strikeout, and ink). Popup widgets and
/// Folio Flow's own stamp layer are skipped: the note lives on the markup.
pub(super) fn comments(page: &PdfPage) -> Vec<text::Comment> {
    let annotations = page.annotations();
    let mut map = None;
    let mut comments = Vec::new();

    for index in 0..annotations.len() {
        if comments.len() >= COMMENT_LIMIT {
            break;
        }
        let Ok(annotation) = annotations.get(index) else {
            continue;
        };
        if !annotation.is_markup_annotation()
            || matches!(
                annotation.annotation_type(),
                PdfPageAnnotationType::Popup
                    | PdfPageAnnotationType::Link
                    | PdfPageAnnotationType::FreeText
            )
            || annotation.creator().as_deref() == Some(FOLIO_STAMP_CREATOR)
        {
            continue;
        }
        let Some(contents) = annotation.contents() else {
            continue;
        };
        let contents = contents.trim().replace("\r\n", "\n").replace('\r', "\n");
        if contents.is_empty() {
            continue;
        }
        let contents = truncate_comment(&contents);
        let Ok(bounds) = annotation.bounds() else {
            continue;
        };
        let rect = map.get_or_insert_with(|| ViewMap::new(page)).rect(&bounds);
        if rect.is_empty() {
            continue;
        }
        comments.push(text::Comment {
            rect,
            text: contents.into_boxed_str(),
        });
    }

    comments.shrink_to_fit();
    comments
}

fn truncate_comment(text: &str) -> String {
    if text.chars().count() <= COMMENT_TEXT_LIMIT {
        return text.to_string();
    }
    let mut cut: String = text.chars().take(COMMENT_TEXT_LIMIT).collect();
    cut.push('…');
    cut
}

/// Reads the links a page marks, in the order PDFium paints its annotations.
/// `pages` is the document's, for placing where each link leads.
pub(super) fn links(page: &PdfPage, pages: &[PageSize]) -> Vec<Link> {
    let annotations = page.annotations();
    let mut map = None;
    let mut links = Vec::new();

    // By place among the annotations of every kind: the library's own list
    // of links counts the same way, and so repeats a link once for every
    // other annotation ahead of it.
    for index in 0..annotations.len() {
        if links.len() >= LINK_LIMIT {
            break;
        }

        let Ok(annotation) = annotations.get(index) else {
            continue;
        };
        let Some(link) = annotation
            .as_link_annotation()
            .and_then(|annotation| annotation.link().ok())
        else {
            continue;
        };
        let Some(target) = target(&link, pages) else {
            continue;
        };
        let Ok(bounds) = annotation.bounds() else {
            continue;
        };

        let rect = map.get_or_insert_with(|| ViewMap::new(page)).rect(&bounds);

        if !rect.is_empty() {
            links.push(Link { rect, target });
        }
    }

    links.shrink_to_fit();
    links
}

/// Where a link leads, if it is somewhere a reader may be taken: a place in
/// this document or an address. A link that would run a program or open
/// another file leads nowhere.
fn target(link: &PdfLink, pages: &[PageSize]) -> Option<Target> {
    let destination = match link.action() {
        // A destination named outright, without an action.
        None => link.destination(),
        Some(action) => match action.action_type() {
            PdfActionType::GoToDestinationInSameDocument => link.destination(),
            PdfActionType::Uri => {
                let uri = match action.as_uri_action()?.uri() {
                    Ok(uri) => uri,
                    // Not UTF-8: an address with a letter outside ASCII,
                    // from a producer that writes one byte to the letter.
                    Err(PdfiumError::CStringConversionError(error)) => error
                        .into_cstring()
                        .as_bytes()
                        .iter()
                        .map(|byte| char::from(*byte))
                        .collect(),
                    Err(_) => return None,
                };

                return (!uri.is_empty() && uri.len() <= URI_LIMIT)
                    .then(|| Target::Uri(uri.into_boxed_str()));
            }
            // PDFium reads a destination out of these too, but the page it
            // names is one of another document.
            _ => None,
        },
    }?;

    let page = u32::try_from(destination.page_index().ok()?).ok()?;
    let size = pages.get(page as usize)?;

    let top = match destination.view_settings().ok()? {
        PdfDestinationViewSettings::SpecificCoordinatesAndZoom(_, top, _)
        | PdfDestinationViewSettings::FitPageHorizontallyToWindow(top)
        | PdfDestinationViewSettings::FitBoundsHorizontallyToWindow(top) => {
            top.map(|top| top.value)
        }
        PdfDestinationViewSettings::FitPageToRectangle(rect) => Some(rect.top().value),
        _ => None,
    };

    Some(Target::Page {
        page,
        // Measured up from the foot of the page, which is right unless that
        // page is rotated or cropped; finding out would mean parsing it.
        top: top.map(|top| (size.height - top).clamp(0.0, size.height)),
    })
}

/// Per-page font table. Style is a property of the font, so it is resolved
/// once per font rather than once per glyph.
#[derive(Default)]
struct Fonts {
    entries: Vec<Font>,
}

struct Font {
    name: String,
    style: u8,
    /// Advance of each glyph seen, in ems.
    advances: Vec<f32>,
    /// Whether letters that differ in width in any proportional design have
    /// both been seen: without them, equal advances prove nothing (digits
    /// alone are the same width in most fonts).
    saw_narrow: bool,
    saw_wide: bool,
}

impl Font {
    fn observe(&mut self, ch: char, advance: f32) {
        if advance > 0.05 {
            self.advances.push(advance);
            self.saw_narrow |= matches!(
                ch,
                'i' | 'l' | 'I' | 'j' | 't' | 'f' | '.' | ',' | ':' | ';' | '\'' | '!' | '|'
            );
            self.saw_wide |= matches!(
                ch,
                'm' | 'w' | 'M' | 'W' | '@' | 'G' | 'O' | 'D' | 'H' | 'N'
            );
        }
    }

    /// Many embedded fonts do not declare themselves fixed pitch; uniform
    /// advances give them away. Nearly uniform is enough: a fixed-pitch
    /// font may still carry the odd wide glyph.
    fn is_monospaced(&self) -> bool {
        if self.style & text::MONO != 0 {
            return true;
        }

        if self.advances.len() < 12 || !self.saw_narrow || !self.saw_wide {
            return false;
        }

        let mut sorted = self.advances.clone();
        sorted.sort_by(f32::total_cmp);

        let median = sorted[sorted.len() / 2];
        let typical = sorted
            .iter()
            .filter(|advance| (**advance - median).abs() <= median * 0.03)
            .count();

        typical * 100 >= sorted.len() * 96
    }
}

impl Fonts {
    fn intern(&mut self, char: &PdfPageTextChar) -> usize {
        let name = char.font_name();

        if let Some(index) = self.entries.iter().position(|font| font.name == name) {
            return index;
        }

        self.entries.push(Font {
            style: style_of(char, &name.to_ascii_lowercase()),
            name,
            advances: Vec::new(),
            saw_narrow: false,
            saw_wide: false,
        });

        self.entries.len() - 1
    }
}

fn style_of(char: &PdfPageTextChar, name: &str) -> u8 {
    let mut style = 0;

    let heavy = matches!(
        char.font_weight(),
        Some(
            PdfFontWeight::Weight600
                | PdfFontWeight::Weight700Bold
                | PdfFontWeight::Weight800
                | PdfFontWeight::Weight900
        )
    );

    if heavy
        || ["bold", "black", "heavy", "semibold", "demi"]
            .iter()
            .any(|hint| name.contains(hint))
    {
        style |= text::BOLD;
    }

    if char.font_is_italic() || name.contains("italic") || name.contains("oblique") {
        style |= text::ITALIC;
    }

    if char.font_is_fixed_pitch()
        || ["mono", "courier", "consolas", "menlo"]
            .iter()
            .any(|hint| name.contains(hint))
    {
        style |= text::MONO;
    }

    style
}
