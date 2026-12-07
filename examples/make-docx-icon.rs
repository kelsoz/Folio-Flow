//! Generates the Word document icons for Windows (`.ico`) and macOS (`.icns`).
//! Both match Folio Flow's dog-eared sheet and blue `W` badge. `.docx` is labeled
//! `DOCX`. Legacy `.doc` uses the same drawing with a `DOC` label, a deeper blue
//! badge, and a second sheet peeking out at the lower right.
//!
//!     cargo run --example make-docx-icon

use std::path::Path;

use resvg::{tiny_skia, usvg};

/// Sizes Windows requests across 100–200% scaling.
const ICO_SIZES: [u32; 8] = [16, 20, 24, 32, 40, 48, 64, 256];

/// Modern PNG-backed `.icns` chunks supported natively on macOS 13+.
const ICNS_CHUNKS: [(&[u8; 4], u32); 9] = [
    (b"icp4", 16),
    (b"icp5", 32),
    (b"ic11", 32),
    (b"ic12", 64),
    (b"ic07", 128),
    (b"ic13", 256),
    (b"ic08", 256),
    (b"ic14", 512),
    (b"ic09", 512),
];

struct IconSpec {
    label: &'static str,
    /// Second sheet behind the lower-right edge, so legacy `.doc` is distinct at small sizes.
    stacked: bool,
    accent: &'static str,
    badge: [&'static str; 3],
    badge_shadow: &'static str,
    label_stroke: &'static str,
}

fn docx_spec() -> IconSpec {
    IconSpec {
        label: "DOCX",
        stacked: false,
        accent: "#41A5EE",
        badge: ["#2B7CD3", "#185ABD", "#103F91"],
        badge_shadow: "#103F91",
        label_stroke: "#185ABD",
    }
}

fn doc_spec() -> IconSpec {
    IconSpec {
        label: "DOC",
        stacked: true,
        accent: "#3E63C5",
        badge: ["#3A57C2", "#243E9B", "#162A6E"],
        badge_shadow: "#162A6E",
        label_stroke: "#243E9B",
    }
}

fn main() {
    let icon_dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("assets/icon");
    write_icon(&icon_dir, &docx_spec(), "docx-doc.ico", "WordDocIcon.icns");
    write_icon(
        &icon_dir,
        &doc_spec(),
        "doc-doc.ico",
        "WordLegacyDocIcon.icns",
    );
}

fn write_icon(icon_dir: &Path, spec: &IconSpec, ico_name: &str, icns_name: &str) {
    let svg = build_svg(spec);
    let tree = usvg::Tree::from_str(&svg, &usvg::Options::default())
        .unwrap_or_else(|e| panic!("parse SVG for {ico_name}: {e}"));

    let ico_images: Vec<(u32, Vec<u8>)> = ICO_SIZES
        .iter()
        .map(|&size| {
            let rgba = render(&tree, size);
            let data = if size >= 256 {
                encode_png(&rgba, size)
            } else {
                encode_dib(&rgba, size)
            };
            (size, data)
        })
        .collect();
    std::fs::write(icon_dir.join(ico_name), encode_ico(&ico_images)).expect("write ico");
    std::fs::write(icon_dir.join(icns_name), encode_icns(&tree)).expect("write icns");

    if let Some(preview_dir) = std::env::var_os("FOLIO_ICON_PREVIEW") {
        let preview = render(&tree, 256);
        let path = Path::new(&preview_dir).join(format!("{}.png", spec.label.to_ascii_lowercase()));
        write_preview(&path, &preview);
    }
}

/// Builds a crisp 512x512 dog-eared Word document icon SVG.
fn build_svg(spec: &IconSpec) -> String {
    let label_svg = render_label_paths(spec.label, spec.label_stroke);
    let back_sheet = if spec.stacked {
        r##"  <g filter="url(#sheet_shadow)" opacity="0.95">
    <path d="M 140 52 L 370 52 L 474 156 L 474 476 Q 474 500 450 500 L 140 500 Q 116 500 116 476 L 116 76 Q 116 52 140 52 Z"
          fill="#E6EDF6" stroke="#C5CEDA" stroke-width="4" stroke-linejoin="round"/>
  </g>
"##
    } else {
        ""
    };

    format!(
        r##"<?xml version="1.0" encoding="UTF-8"?>
<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 512 512" width="512" height="512">
  <defs>
    <filter id="sheet_shadow" x="-16%" y="-10%" width="132%" height="132%">
      <feDropShadow dx="0" dy="10" stdDeviation="12" flood-color="#0f172a" flood-opacity="0.22"/>
      <feDropShadow dx="0" dy="2" stdDeviation="3" flood-color="#0f172a" flood-opacity="0.12"/>
    </filter>
    <filter id="fold_shadow" x="-25%" y="-25%" width="150%" height="150%">
      <feDropShadow dx="-2" dy="4" stdDeviation="4" flood-color="#0f172a" flood-opacity="0.16"/>
    </filter>
    <filter id="badge_shadow" x="-20%" y="-15%" width="140%" height="145%">
      <feDropShadow dx="0" dy="8" stdDeviation="8" flood-color="{badge_shadow}" flood-opacity="0.32"/>
      <feDropShadow dx="0" dy="2" stdDeviation="2" flood-color="#0f172a" flood-opacity="0.18"/>
    </filter>
    <linearGradient id="sheet_bg" x1="0" y1="0" x2="0" y2="1">
      <stop offset="0%" stop-color="#FFFFFF"/>
      <stop offset="68%" stop-color="#FAFBFD"/>
      <stop offset="100%" stop-color="#EEF2F7"/>
    </linearGradient>
    <linearGradient id="fold_bg" x1="0" y1="1" x2="1" y2="0">
      <stop offset="0%" stop-color="#FFFFFF"/>
      <stop offset="55%" stop-color="#EEF2F7"/>
      <stop offset="100%" stop-color="#D7DFE9"/>
    </linearGradient>
    <linearGradient id="word_blue" x1="0" y1="0" x2="1" y2="1">
      <stop offset="0%" stop-color="{badge0}"/>
      <stop offset="52%" stop-color="{badge1}"/>
      <stop offset="100%" stop-color="{badge2}"/>
    </linearGradient>
    <linearGradient id="word_sheen" x1="0" y1="0" x2="0" y2="1">
      <stop offset="0%" stop-color="#FFFFFF" stop-opacity="0.22"/>
      <stop offset="100%" stop-color="#FFFFFF" stop-opacity="0.0"/>
    </linearGradient>
    <clipPath id="sheet_clip">
      <path d="M 108 32 L 338 32 L 442 136 L 442 456 Q 442 480 418 480 L 108 480 Q 84 480 84 456 L 84 56 Q 84 32 108 32 Z"/>
    </clipPath>
  </defs>

  {back_sheet}  <!-- Main macOS rounded dog-eared document sheet -->
  <g filter="url(#sheet_shadow)">
    <path d="M 108 32 L 338 32 L 442 136 L 442 456 Q 442 480 418 480 L 108 480 Q 84 480 84 456 L 84 56 Q 84 32 108 32 Z"
          fill="url(#sheet_bg)" stroke="#C8D0DC" stroke-width="4" stroke-linejoin="round"/>
  </g>

  <g clip-path="url(#sheet_clip)">
    <!-- Subtle top inner sheen -->
    <rect x="84" y="32" width="358" height="24" fill="#FFFFFF" fill-opacity="0.65"/>

    <!-- Subtle Word-blue accent header bar & document text lines -->
    <rect x="136" y="106" width="142" height="20" rx="10" fill="{accent}" fill-opacity="0.55"/>
    <rect x="236" y="166" width="160" height="16" rx="8" fill="#B8CBE0"/>
    <rect x="236" y="206" width="160" height="16" rx="8" fill="#B8CBE0"/>
    <rect x="236" y="246" width="160" height="16" rx="8" fill="#B8CBE0"/>
    <rect x="236" y="286" width="124" height="16" rx="8" fill="#C7D6E8"/>
    <rect x="136" y="326" width="260" height="16" rx="8" fill="#D2DFEE"/>

    <!-- Format label -->
    {label_svg}

    <!-- Folded top-right dog-ear -->
    <g filter="url(#fold_shadow)">
      <path d="M 338 32 L 338 114 Q 338 136 360 136 L 442 136 Z"
            fill="url(#fold_bg)" stroke="#C8D0DC" stroke-width="3.5" stroke-linejoin="round"/>
    </g>
  </g>

  <!-- Classic Microsoft Word blue W badge overlapping left edge of sheet -->
  <g filter="url(#badge_shadow)">
    <rect x="46" y="148" width="170" height="170" rx="28" ry="28" fill="url(#word_blue)"/>
    <rect x="46" y="148" width="170" height="82" rx="28" ry="28" fill="url(#word_sheen)"/>
    <rect x="48" y="150" width="166" height="166" rx="26" ry="26"
          fill="none" stroke="#FFFFFF" stroke-opacity="0.22" stroke-width="3"/>
    <!-- Crisp geometric white W -->
    <path d="M 80 189 L 101 279 L 131 217 L 161 279 L 182 189"
          fill="none" stroke="#FFFFFF" stroke-width="21" stroke-linecap="round" stroke-linejoin="round"/>
  </g>
</svg>"##,
        back_sheet = back_sheet,
        accent = spec.accent,
        badge0 = spec.badge[0],
        badge1 = spec.badge[1],
        badge2 = spec.badge[2],
        badge_shadow = spec.badge_shadow,
        label_svg = label_svg,
    )
}

/// Renders crisp geometric uppercase letters centered along the lower band of
/// the 512x512 document sheet without relying on external system fonts.
fn render_label_paths(label: &str, stroke: &str) -> String {
    let glyphs: Vec<(f32, &str)> = label.chars().map(glyph_for).collect();
    let letter_gap = 12.0_f32;
    let total_units: f32 = glyphs.iter().map(|(w, _)| *w).sum::<f32>()
        + letter_gap * glyphs.len().saturating_sub(1) as f32;

    let target_height = 54.0_f32;
    let scale = (target_height / 100.0).min(282.0 / total_units.max(1.0));
    let rendered_width = total_units * scale;
    let start_x = 263.0 - rendered_width * 0.5;
    let top_y = 390.0 + (58.0 - 100.0 * scale) * 0.5;

    let mut out = String::new();
    let mut cursor = start_x;
    for (width, d) in glyphs {
        out.push_str(&format!(
            r##"<path d="{d}" transform="translate({cursor:.2} {top_y:.2}) scale({scale:.4})" fill="none" stroke="{stroke}" stroke-width="20" stroke-linecap="round" stroke-linejoin="round"/>"##
        ));
        cursor += (width + letter_gap) * scale;
    }
    out
}

fn glyph_for(ch: char) -> (f32, &'static str) {
    match ch {
        'C' => (
            62.0,
            "M 56 24 C 48 10 30 8 18 18 C 8 28 8 72 18 82 C 30 92 48 90 56 76",
        ),
        'D' => (64.0, "M 10 10 L 10 90 L 32 90 C 56 90 58 10 32 10 Z"),
        'O' => (
            68.0,
            "M 34 10 C 56 10 60 28 60 50 C 60 72 56 90 34 90 C 12 90 8 72 8 50 C 8 28 12 10 34 10 Z",
        ),
        'X' => (62.0, "M 10 10 L 52 90 M 52 10 L 10 90"),
        other => panic!("unsupported label character: {other}"),
    }
}

fn render(tree: &usvg::Tree, size: u32) -> Vec<u8> {
    let mut pixmap = tiny_skia::Pixmap::new(size, size).expect("allocate pixmap");
    let scale = size as f32 / tree.size().width();
    resvg::render(
        tree,
        tiny_skia::Transform::from_scale(scale, scale),
        &mut pixmap.as_mut(),
    );
    pixmap
        .pixels()
        .iter()
        .flat_map(|pixel| {
            let color = pixel.demultiply();
            [color.red(), color.green(), color.blue(), color.alpha()]
        })
        .collect()
}

fn encode_png(rgba: &[u8], size: u32) -> Vec<u8> {
    use image::ImageEncoder;
    let mut out = Vec::new();
    image::codecs::png::PngEncoder::new(&mut out)
        .write_image(rgba, size, size, image::ExtendedColorType::Rgba8)
        .expect("encode png");
    out
}

fn encode_dib(rgba: &[u8], size: u32) -> Vec<u8> {
    let mut out = Vec::new();
    out.extend(40u32.to_le_bytes());
    out.extend((size as i32).to_le_bytes());
    out.extend((size as i32 * 2).to_le_bytes());
    out.extend(1u16.to_le_bytes());
    out.extend(32u16.to_le_bytes());
    out.extend([0u8; 24]);

    for row in rgba.chunks_exact(size as usize * 4).rev() {
        for pixel in row.as_chunks::<4>().0 {
            out.extend([pixel[2], pixel[1], pixel[0], pixel[3]]);
        }
    }

    let mask_row = size.div_ceil(32) as usize * 4;
    for row in rgba.chunks_exact(size as usize * 4).rev() {
        let mut bits = vec![0u8; mask_row];
        for (x, pixel) in row.as_chunks::<4>().0.iter().enumerate() {
            if pixel[3] == 0 {
                bits[x / 8] |= 0x80 >> (x % 8);
            }
        }
        out.extend(bits);
    }
    out
}

fn encode_ico(images: &[(u32, Vec<u8>)]) -> Vec<u8> {
    let mut out = Vec::new();
    out.extend(0u16.to_le_bytes());
    out.extend(1u16.to_le_bytes());
    out.extend((images.len() as u16).to_le_bytes());

    let mut offset = 6 + 16 * images.len() as u32;
    for (size, data) in images {
        let dimension = if *size >= 256 { 0 } else { *size as u8 };
        out.extend([dimension, dimension, 0, 0]);
        out.extend(1u16.to_le_bytes());
        out.extend(32u16.to_le_bytes());
        out.extend((data.len() as u32).to_le_bytes());
        out.extend(offset.to_le_bytes());
        offset += data.len() as u32;
    }
    for (_, data) in images {
        out.extend(data);
    }
    out
}

fn encode_icns(tree: &usvg::Tree) -> Vec<u8> {
    let mut body = Vec::new();
    let mut cache: std::collections::HashMap<u32, Vec<u8>> = std::collections::HashMap::new();
    for &(tag, size) in &ICNS_CHUNKS {
        let png = cache
            .entry(size)
            .or_insert_with(|| encode_png(&render(tree, size), size));
        let chunk_len = (8 + png.len()) as u32;
        body.extend_from_slice(tag);
        body.extend_from_slice(&chunk_len.to_be_bytes());
        body.extend_from_slice(png);
    }
    let total_len = (8 + body.len()) as u32;
    let mut out = Vec::with_capacity(total_len as usize);
    out.extend_from_slice(b"icns");
    out.extend_from_slice(&total_len.to_be_bytes());
    out.extend_from_slice(&body);
    out
}

fn write_preview(path: &Path, rgba: &[u8]) {
    let cell = 256u32;
    let pad = 24u32;
    let width = cell * 2 + pad * 3;
    let height = cell + pad * 2;
    let mut canvas = vec![0u8; (width * height * 4) as usize];

    for y in 0..height {
        for x in 0..width {
            let bg = if x < width / 2 {
                [244u8, 246, 250, 255]
            } else {
                [30u8, 33, 40, 255]
            };
            let i = ((y * width + x) * 4) as usize;
            canvas[i..i + 4].copy_from_slice(&bg);
        }
    }

    for col in 0..2u32 {
        let ox = pad + col * (cell + pad);
        let oy = pad;
        for y in 0..cell {
            for x in 0..cell {
                let si = ((y * cell + x) * 4) as usize;
                let di = (((oy + y) * width + (ox + x)) * 4) as usize;
                let a = rgba[si + 3] as u32;
                let inv = 255 - a;
                for c in 0..3 {
                    canvas[di + c] =
                        ((rgba[si + c] as u32 * a + canvas[di + c] as u32 * inv) / 255) as u8;
                }
                canvas[di + 3] = 255;
            }
        }
    }

    if let Some(parent) = path.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    use image::ImageEncoder;
    let mut out = Vec::new();
    image::codecs::png::PngEncoder::new(&mut out)
        .write_image(&canvas, width, height, image::ExtendedColorType::Rgba8)
        .expect("encode preview png");
    std::fs::write(path, out).expect("write preview");
}
