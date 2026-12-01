//! Generates macOS Preview-inspired image document icons for Windows (`.ico`)
//! and macOS (`.icns`), plus an optional preview contact sheet when
//! `FOLIO_ICON_PREVIEW=<path>` is set.
//!
//!     cargo run --example make-image-icons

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

struct ImageIconSpec {
    ico_name: &'static str,
    icns_name: Option<&'static str>,
    label: Option<&'static str>,
}

const SPECS: &[ImageIconSpec] = &[
    ImageIconSpec {
        ico_name: "img-jpeg.ico",
        icns_name: Some("ImageJpegIcon.icns"),
        label: Some("JPEG"),
    },
    ImageIconSpec {
        ico_name: "img-png.ico",
        icns_name: Some("ImagePngIcon.icns"),
        label: Some("PNG"),
    },
    ImageIconSpec {
        ico_name: "img-tiff.ico",
        icns_name: Some("ImageTiffIcon.icns"),
        label: Some("TIFF"),
    },
    ImageIconSpec {
        ico_name: "img-webp.ico",
        icns_name: Some("ImageWebpIcon.icns"),
        label: Some("WEBP"),
    },
    ImageIconSpec {
        ico_name: "img-gif.ico",
        icns_name: Some("ImageGifIcon.icns"),
        label: Some("GIF"),
    },
    ImageIconSpec {
        ico_name: "img-bmp.ico",
        icns_name: Some("ImageBmpIcon.icns"),
        label: Some("BMP"),
    },
    // Unlabeled generic fallback for legacy `FolioFlow.Image` ProgID.
    ImageIconSpec {
        ico_name: "img-generic.ico",
        icns_name: None,
        label: None,
    },
];

fn main() {
    let icon_dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("assets/icon");
    let mut rendered_previews: Vec<(&str, Vec<u8>)> = Vec::new();

    for spec in SPECS {
        let svg = build_svg(spec.label);
        let tree = usvg::Tree::from_str(&svg, &usvg::Options::default())
            .unwrap_or_else(|e| panic!("parse SVG for {}: {e}", spec.ico_name));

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
        std::fs::write(icon_dir.join(spec.ico_name), encode_ico(&ico_images))
            .unwrap_or_else(|e| panic!("write {}: {e}", spec.ico_name));

        if let Some(icns_name) = spec.icns_name {
            let icns_bytes = encode_icns(&tree);
            std::fs::write(icon_dir.join(icns_name), icns_bytes)
                .unwrap_or_else(|e| panic!("write {icns_name}: {e}"));
        }

        if std::env::var_os("FOLIO_ICON_PREVIEW").is_some() {
            rendered_previews.push((spec.label.unwrap_or("IMAGE"), render(&tree, 256)));
        }
    }

    if let Some(preview_path) = std::env::var_os("FOLIO_ICON_PREVIEW") {
        write_preview_sheet(Path::new(&preview_path), &rendered_previews);
    }
}

/// Builds a crisp macOS Preview-inspired document icon SVG on a 512x512 canvas.
fn build_svg(label: Option<&str>) -> String {
    let photo_rect = if label.is_some() {
        (104.0_f32, 152.0_f32, 304.0_f32, 208.0_f32)
    } else {
        (104.0_f32, 156.0_f32, 304.0_f32, 248.0_f32)
    };
    let (px, py, pw, ph) = photo_rect;
    let label_svg = label.map(render_label_paths).unwrap_or_default();

    // Classic macOS Preview serene scenic landscape inside the framed photo mat:
    // luminous sky-blue to warm horizon, glowing sun, misty far ridge, deep coastal peak,
    // and subtle sunlit valley reflection.
    let sun_cx = px + pw * 0.72;
    let sun_cy = py + ph * 0.30;
    let sun_r = ph * 0.12;
    let far_ridge = format!(
        "M {x0} {y_base} L {x1} {y1} Q {x2} {y2} {x3} {y3} L {x4} {y4} L {x_end} {y_base} Z",
        x0 = px - 2.0,
        y_base = py + ph + 2.0,
        x1 = px + pw * 0.44,
        y1 = py + ph * 0.50,
        x2 = px + pw * 0.56,
        y2 = py + ph * 0.42,
        x3 = px + pw * 0.67,
        y3 = py + ph * 0.51,
        x4 = px + pw * 0.92,
        y4 = py + ph * 0.68,
        x_end = px + pw + 2.0,
    );
    let mid_mountain = format!(
        "M {x0} {y_base} L {x1} {y1} Q {x2} {y2} {x3} {y3} L {x4} {y4} L {x_end} {y_base} Z",
        x0 = px - 2.0,
        y_base = py + ph + 2.0,
        x1 = px + pw * 0.25,
        y1 = py + ph * 0.43,
        x2 = px + pw * 0.33,
        y2 = py + ph * 0.36,
        x3 = px + pw * 0.41,
        y3 = py + ph * 0.45,
        x4 = px + pw * 0.74,
        y4 = py + ph * 0.78,
        x_end = px + pw + 2.0,
    );
    let front_ridge = format!(
        "M {x0} {y_base} L {x0} {y0} Q {x1} {y1} {x2} {y2} Q {x3} {y3} {x_end} {y4} L {x_end} {y_base} Z",
        x0 = px - 2.0,
        y_base = py + ph + 2.0,
        y0 = py + ph * 0.78,
        x1 = px + pw * 0.24,
        y1 = py + ph * 0.69,
        x2 = px + pw * 0.52,
        y2 = py + ph * 0.79,
        x3 = px + pw * 0.78,
        y3 = py + ph * 0.65,
        x_end = px + pw + 2.0,
        y4 = py + ph * 0.74,
    );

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
    <linearGradient id="sky_bg" x1="0" y1="0" x2="0" y2="1">
      <stop offset="0%" stop-color="#4A90E2"/>
      <stop offset="52%" stop-color="#84C0F7"/>
      <stop offset="86%" stop-color="#D7ECFE"/>
      <stop offset="100%" stop-color="#FCE7C8"/>
    </linearGradient>
    <radialGradient id="sun_glow" cx="0.5" cy="0.5" r="0.5">
      <stop offset="0%" stop-color="#FFFDF5" stop-opacity="1.0"/>
      <stop offset="52%" stop-color="#FFEBA8" stop-opacity="0.95"/>
      <stop offset="100%" stop-color="#FFD479" stop-opacity="0.0"/>
    </radialGradient>
    <linearGradient id="far_peak" x1="0" y1="0" x2="0" y2="1">
      <stop offset="0%" stop-color="#7EA6C9"/>
      <stop offset="100%" stop-color="#5880A6"/>
    </linearGradient>
    <linearGradient id="mid_peak" x1="0" y1="0" x2="0.15" y2="1">
      <stop offset="0%" stop-color="#3F7873"/>
      <stop offset="55%" stop-color="#2E5F63"/>
      <stop offset="100%" stop-color="#1E444D"/>
    </linearGradient>
    <linearGradient id="front_hill" x1="0" y1="0" x2="0" y2="1">
      <stop offset="0%" stop-color="#255159"/>
      <stop offset="100%" stop-color="#17343D"/>
    </linearGradient>
    <clipPath id="photo_clip">
      <rect x="{px}" y="{py}" width="{pw}" height="{ph}" rx="12" ry="12"/>
    </clipPath>
    <clipPath id="sheet_clip">
      <path d="M 96 32 L 332 32 L 436 136 L 436 456 Q 436 480 412 480 L 96 480 Q 72 480 72 456 L 72 56 Q 72 32 96 32 Z"/>
    </clipPath>
  </defs>

  <!-- Main macOS rounded dog-eared document sheet -->
  <g filter="url(#sheet_shadow)">
    <path d="M 96 32 L 332 32 L 436 136 L 436 456 Q 436 480 412 480 L 96 480 Q 72 480 72 456 L 72 56 Q 72 32 96 32 Z"
          fill="url(#sheet_bg)" stroke="#C8D0DC" stroke-width="4" stroke-linejoin="round"/>
  </g>

  <g clip-path="url(#sheet_clip)">
    <!-- Subtle top inner sheen -->
    <rect x="72" y="32" width="364" height="24" fill="#FFFFFF" fill-opacity="0.65"/>

    <!-- Framed scenic photo artwork -->
    <g clip-path="url(#photo_clip)">
      <rect x="{px}" y="{py}" width="{pw}" height="{ph}" fill="url(#sky_bg)"/>
      <circle cx="{sun_cx}" cy="{sun_cy}" r="{sun_glow_r}" fill="url(#sun_glow)"/>
      <circle cx="{sun_cx}" cy="{sun_cy}" r="{sun_r}" fill="#FFF9E6"/>
      <path d="{far_ridge}" fill="url(#far_peak)"/>
      <path d="{mid_mountain}" fill="url(#mid_peak)"/>
      <path d="{front_ridge}" fill="url(#front_hill)"/>
    </g>
    <rect x="{px}" y="{py}" width="{pw}" height="{ph}" rx="12" ry="12"
          fill="none" stroke="#CBD4E1" stroke-width="3"/>

    <!-- Format label -->
    {label_svg}

    <!-- Folded top-right dog-ear -->
    <g filter="url(#fold_shadow)">
      <path d="M 332 32 L 332 114 Q 332 136 354 136 L 436 136 Z"
            fill="url(#fold_bg)" stroke="#C8D0DC" stroke-width="3.5" stroke-linejoin="round"/>
    </g>
  </g>
</svg>"##,
        sun_glow_r = sun_r * 2.2,
    )
}

/// Renders crisp geometric uppercase letters centered along the lower band of
/// the 512x512 document sheet without relying on external system fonts.
fn render_label_paths(label: &str) -> String {
    let glyphs: Vec<(f32, &str)> = label.chars().map(glyph_for).collect();
    let letter_gap = 12.0_f32;
    let total_units: f32 = glyphs.iter().map(|(w, _)| *w).sum::<f32>()
        + letter_gap * glyphs.len().saturating_sub(1) as f32;

    // Fit cleanly inside the document width with balanced breathing room.
    let target_height = if label.len() <= 3 { 58.0_f32 } else { 54.0_f32 };
    let scale = (target_height / 100.0).min(282.0 / total_units.max(1.0));
    let rendered_width = total_units * scale;
    let start_x = 256.0 - rendered_width * 0.5;
    let top_y = 390.0 + (58.0 - 100.0 * scale) * 0.5;

    let mut out = String::new();
    let mut cursor = start_x;
    for (width, d) in glyphs {
        out.push_str(&format!(
            r##"<path d="{d}" transform="translate({cursor:.2} {top_y:.2}) scale({scale:.4})" fill="none" stroke="#505866" stroke-width="20" stroke-linecap="round" stroke-linejoin="round"/>"##
        ));
        cursor += (width + letter_gap) * scale;
    }
    out
}

/// Normalized geometric uppercase glyphs on a 0..100 vertical cap-height grid
/// (with stroke-width 19 so stroke bounds stay neatly inside the cell).
fn glyph_for(ch: char) -> (f32, &'static str) {
    match ch {
        'B' => (
            62.0,
            "M 10 10 L 10 90 L 40 90 C 56 90 56 50 38 50 L 10 50 M 10 10 L 36 10 C 52 10 52 50 36 50",
        ),
        'E' => (56.0, "M 50 10 L 10 10 L 10 90 L 50 90 M 10 50 L 44 50"),
        'F' => (54.0, "M 48 10 L 10 10 L 10 90 M 10 50 L 42 50"),
        'G' => (
            68.0,
            "M 60 26 C 54 12 38 8 24 14 C 10 21 8 40 8 50 C 8 68 16 90 38 90 C 54 90 60 78 60 66 L 60 52 L 38 52",
        ),
        'I' => (22.0, "M 11 10 L 11 90"),
        'J' => (54.0, "M 44 10 L 44 68 C 44 86 24 94 10 80"),
        'M' => (78.0, "M 10 90 L 10 10 L 39 58 L 68 10 L 68 90"),
        'N' => (64.0, "M 10 90 L 10 10 L 54 90 L 54 10"),
        'P' => (60.0, "M 10 90 L 10 10 L 38 10 C 56 10 56 54 38 54 L 10 54"),
        'T' => (60.0, "M 8 10 L 52 10 M 30 10 L 30 90"),
        'W' => (84.0, "M 8 10 L 22 90 L 42 36 L 62 90 L 76 10"),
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

fn write_preview_sheet(path: &Path, items: &[(&str, Vec<u8>)]) {
    let cell = 256u32;
    let pad = 24u32;
    let cols = items.len() as u32;
    let width = cols * cell + (cols + 1) * pad;
    let height = cell * 2 + pad * 3;
    let mut canvas = vec![0u8; (width * height * 4) as usize];

    for y in 0..height {
        let bg = if y < height / 2 {
            [244u8, 246, 250, 255]
        } else {
            [30u8, 33, 40, 255]
        };
        for x in 0..width {
            let i = ((y * width + x) * 4) as usize;
            canvas[i..i + 4].copy_from_slice(&bg);
        }
    }

    for (idx, (_, rgba)) in items.iter().enumerate() {
        let ox = pad + idx as u32 * (cell + pad);
        for row_idx in 0..2u32 {
            let oy = pad + row_idx * (cell + pad);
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
    }

    if let Some(parent) = path.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    use image::ImageEncoder;
    let mut out = Vec::new();
    image::codecs::png::PngEncoder::new(&mut out)
        .write_image(&canvas, width, height, image::ExtendedColorType::Rgba8)
        .expect("encode preview png");
    std::fs::write(path, out).expect("write preview sheet");
}
