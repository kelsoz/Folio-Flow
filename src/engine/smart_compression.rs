use std::collections::{HashMap, HashSet};
use std::io::{Cursor, Write};
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};

use image::{
    ImageDecoder, RgbImage,
    codecs::jpeg::{JpegDecoder, JpegEncoder},
    imageops::FilterType,
};
use lopdf::{
    Dictionary, Document, LoadOptions, Object, ObjectId, Stream, content::Content, dictionary,
};

/// Only used by explicit compression commands. PDFium remains the
/// reader, renderer, and editor; no normal open/save uses this parser.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Preset {
    High,
    #[default]
    Balanced,
    Small,
}

impl Preset {
    fn settings(self) -> (f64, u8, bool) {
        match self {
            Self::High => (240., 90, false),
            Self::Balanced => (180., 85, false),
            Self::Small => (180., 85, true),
        }
    }
}

const MAX_IMAGE_PIXELS: u64 = 32_000_000;
const MAX_CONTENT_BYTES: usize = 64 * 1024 * 1024;
const MAX_OPERATIONS: usize = 5_000_000;
const MIN_IMAGE_BYTES: usize = 12_000;
const MAX_PDF_BYTES: u64 = 512 * 1024 * 1024;

type Matrix = [f64; 6];
const IDENTITY: Matrix = [1., 0., 0., 1., 0., 0.];

fn unsuitable() -> String {
    crate::i18n::pick(
        "智能压缩无法安全处理此 PDF 的对象结构；原件未修改。可尝试无损整理。",
        "Smart compression cannot safely process this PDF's object structure. The original is unchanged; try Lossless.",
    ).into()
}

fn cancelled() -> String {
    crate::i18n::pick("已取消压缩。", "Compression cancelled.").into()
}

fn protected() -> String {
    crate::i18n::pick(
        "智能压缩不处理加密或带签名的 PDF，以免移除密码或使签名失效。",
        "Smart compression does not process encrypted or signed PDFs, to preserve passwords and signatures.",
    ).into()
}

fn resolve<'a>(doc: &'a Document, value: &'a Object) -> Option<&'a Object> {
    doc.dereference(value).ok().map(|(_, value)| value)
}

fn get<'a>(doc: &'a Document, dict: &'a Dictionary, key: &[u8]) -> Option<&'a Object> {
    resolve(doc, dict.get(key).ok()?)
}

fn name<'a>(doc: &'a Document, dict: &'a Dictionary, key: &[u8]) -> Option<&'a [u8]> {
    get(doc, dict, key)?.as_name().ok()
}

fn integer(doc: &Document, dict: &Dictionary, key: &[u8]) -> Option<i64> {
    get(doc, dict, key)?.as_i64().ok()
}

fn number(obj: &Object) -> Option<f64> {
    let x = match obj {
        Object::Integer(x) => *x as f64,
        Object::Real(x) => f64::from(*x),
        _ => return None,
    };
    x.is_finite().then_some(x)
}

fn matrix(args: &[Object]) -> Option<Matrix> {
    if args.len() != 6 {
        return None;
    }
    let mut m = [0.; 6];
    for (v, x) in m.iter_mut().zip(args) {
        *v = number(x)?;
    }
    Some(m)
}

fn then(a: Matrix, b: Matrix) -> Matrix {
    let [a0, a1, a2, a3, a4, a5] = a;
    let [b0, b1, b2, b3, b4, b5] = b;
    [
        a0 * b0 + a2 * b1,
        a1 * b0 + a3 * b1,
        a0 * b2 + a2 * b3,
        a1 * b2 + a3 * b3,
        a0 * b4 + a2 * b5 + a4,
        a1 * b4 + a3 * b5 + a5,
    ]
}

fn inherited_resources(doc: &Document, page: ObjectId) -> Result<Option<&Dictionary>, String> {
    let mut id = page;
    let mut seen = HashSet::new();
    loop {
        if !seen.insert(id) || seen.len() > 64 {
            return Err(unsuitable());
        }
        let dict = doc.get_dictionary(id).map_err(|_| unsuitable())?;
        if let Ok(res) = dict.get(b"Resources") {
            return resolve(doc, res)
                .and_then(|o| o.as_dict().ok())
                .map(Some)
                .ok_or_else(unsuitable);
        }
        match dict.get(b"Parent") {
            Ok(parent) => id = parent.as_reference().map_err(|_| unsuitable())?,
            Err(_) => return Ok(None),
        }
    }
}

fn page_contents(doc: &Document, id: ObjectId) -> Result<Vec<u8>, String> {
    let dict = doc.get_dictionary(id).map_err(|_| unsuitable())?;
    let Some(contents) = get(doc, dict, b"Contents") else {
        return if dict.has(b"Contents") {
            Err(unsuitable())
        } else {
            Ok(Vec::new())
        };
    };
    let streams: Vec<&Object> = match contents {
        Object::Array(array) => array
            .iter()
            .map(|x| resolve(doc, x).ok_or_else(unsuitable))
            .collect::<Result<_, _>>()?,
        Object::Null => return Ok(Vec::new()),
        _ => vec![contents],
    };
    let mut data = Vec::new();
    for value in streams {
        let stream = value.as_stream().map_err(|_| unsuitable())?;
        let remaining = MAX_CONTENT_BYTES
            .saturating_sub(data.len())
            .saturating_sub(1);
        data.extend(
            stream
                .decompressed_content_with_limit(remaining)
                .map_err(|_| unsuitable())?,
        );
        data.push(b'\n');
    }
    Ok(data)
}

/// Collect all image objects reachable from graphics other than ordinary page/Form
/// Do operations: appearances, soft masks, tiling-pattern / Type3 resources,
/// thumbnails etc. Their display scale is not known, so never optimize them.
fn forbid_tree(
    doc: &Document,
    obj: &Object,
    seen: &mut HashSet<ObjectId>,
    forbidden: &mut HashSet<ObjectId>,
    depth: usize,
) -> Result<(), String> {
    if depth > 96 {
        return Err(unsuitable());
    }
    match obj {
        Object::Reference(id) => {
            if seen.insert(*id) {
                let value = doc.get_object(*id).map_err(|_| unsuitable())?;
                if let Ok(stream) = value.as_stream()
                    && name(doc, &stream.dict, b"Subtype") == Some(b"Image")
                {
                    forbidden.insert(*id);
                }
                forbid_tree(doc, value, seen, forbidden, depth + 1)?;
            }
        }
        Object::Array(array) => {
            for item in array {
                forbid_tree(doc, item, seen, forbidden, depth + 1)?;
            }
        }
        Object::Dictionary(dict) => {
            for (key, value) in dict.iter() {
                // Do not follow structural back links to the whole document.
                if !matches!(key.as_slice(), b"Parent" | b"P" | b"Pages") {
                    forbid_tree(doc, value, seen, forbidden, depth + 1)?;
                }
            }
        }
        Object::Stream(stream) => {
            for (key, value) in stream.dict.iter() {
                if !matches!(key.as_slice(), b"Parent" | b"P" | b"Pages") {
                    forbid_tree(doc, value, seen, forbidden, depth + 1)?;
                }
            }
        }
        _ => {}
    }
    Ok(())
}

fn inspect_unsafe(
    doc: &Document,
    value: &Object,
    seen: &mut HashSet<ObjectId>,
    forbidden: &mut HashSet<ObjectId>,
    depth: usize,
) -> Result<(), String> {
    if depth > 96 {
        return Err(unsuitable());
    }
    let dict = match value {
        Object::Dictionary(dict) => dict,
        Object::Stream(stream) => &stream.dict,
        Object::Array(array) => {
            for item in array {
                inspect_unsafe(doc, item, seen, forbidden, depth + 1)?;
            }
            return Ok(());
        }
        _ => return Ok(()),
    };
    for key in [b"AP".as_slice(), b"SMask", b"Mask", b"Thumb", b"Alternates"] {
        if let Ok(value) = dict.get(key) {
            forbid_tree(doc, value, seen, forbidden, 0)?;
        }
    }
    if dict.has(b"PatternType") || name(doc, dict, b"Subtype") == Some(b"Type3") {
        if let Ok(value) = dict.get(b"Resources") {
            forbid_tree(doc, value, seen, forbidden, 0)?;
        } else {
            return Err(unsuitable());
        }
    }
    // Indirect children are examined separately; direct nested dictionaries
    // (such as ExtGState) must not hide soft-mask and appearance references.
    for (_, child) in dict.iter() {
        inspect_unsafe(doc, child, seen, forbidden, depth + 1)?;
    }
    Ok(())
}

fn forbidden_images(doc: &Document) -> Result<HashSet<ObjectId>, String> {
    let mut forbidden = HashSet::new();
    let mut seen = HashSet::new();
    for value in doc.objects.values() {
        inspect_unsafe(doc, value, &mut seen, &mut forbidden, 0)?;
    }
    // An appearance without its own /Resources may use page resources.
    // In an annotated page with an appearance, retain that shared graph.
    for page in doc.get_pages().into_values() {
        let dict = doc.get_dictionary(page).map_err(|_| unsuitable())?;
        if let Some(Object::Array(annotations)) = get(doc, dict, b"Annots")
            && annotations.iter().any(|a| {
                resolve(doc, a)
                    .and_then(|a| a.as_dict().ok())
                    .is_some_and(|a| a.has(b"AP"))
            })
            && let Some(resources) = inherited_resources(doc, page)?
        {
            for (_, item) in resources.iter() {
                forbid_tree(doc, item, &mut seen, &mut forbidden, 0)?;
            }
        }
    }
    Ok(forbidden)
}

#[derive(Default)]
struct Usage {
    /// Least resolution across all placements of each (shared) image.
    dpi: HashMap<ObjectId, f64>,
    active_forms: HashSet<ObjectId>,
    operations: usize,
}

impl Usage {
    fn walk(
        &mut self,
        doc: &Document,
        data: &[u8],
        resources: Option<&Dictionary>,
        mut ctm: Matrix,
    ) -> Result<(), String> {
        if self.active_forms.len() > 48 {
            return Err(unsuitable());
        }
        let content = Content::decode_strict(data).map_err(|_| unsuitable())?;
        let mut stack = Vec::new();
        for op in content.operations {
            self.operations += 1;
            if self.operations > MAX_OPERATIONS {
                return Err(unsuitable());
            }
            match op.operator.as_str() {
                "q" => stack.push(ctm),
                "Q" => ctm = stack.pop().ok_or_else(unsuitable)?,
                "cm" => ctm = then(ctm, matrix(&op.operands).ok_or_else(unsuitable)?),
                "Do" => {
                    let key = op
                        .operands
                        .first()
                        .and_then(|v| v.as_name().ok())
                        .ok_or_else(unsuitable)?;
                    let xobjects = resources
                        .and_then(|d| get(doc, d, b"XObject"))
                        .and_then(|v| v.as_dict().ok())
                        .ok_or_else(unsuitable)?;
                    let obj = xobjects.get(key).map_err(|_| unsuitable())?;
                    let (id, object) = doc.dereference(obj).map_err(|_| unsuitable())?;
                    let stream = object.as_stream().map_err(|_| unsuitable())?;
                    let id = id.ok_or_else(unsuitable)?;
                    match name(doc, &stream.dict, b"Subtype") {
                        Some(b"Image") => {
                            let width =
                                integer(doc, &stream.dict, b"Width").ok_or_else(unsuitable)? as f64;
                            let height = integer(doc, &stream.dict, b"Height")
                                .ok_or_else(unsuitable)?
                                as f64;
                            let a = ctm[0].hypot(ctm[1]);
                            let b = ctm[2].hypot(ctm[3]);
                            let dpi = if a > 0. && b > 0. {
                                (width * 72. / a).min(height * 72. / b)
                            } else {
                                0.
                            };
                            // A degenerate or overflowing transform must not permit
                            // downsampling an otherwise shared image.
                            let dpi = if dpi.is_finite() { dpi.max(0.) } else { 0. };
                            self.dpi
                                .entry(id)
                                .and_modify(|min| *min = min.min(dpi))
                                .or_insert(dpi);
                        }
                        Some(b"Form") => {
                            if !self.active_forms.insert(id) {
                                return Err(unsuitable());
                            }
                            let transform = match stream.dict.get(b"Matrix") {
                                Ok(value) => resolve(doc, value)
                                    .and_then(|v| v.as_array().ok())
                                    .and_then(|v| matrix(v))
                                    .ok_or_else(unsuitable)?,
                                Err(_) => IDENTITY,
                            };
                            let form_resources = match stream.dict.get(b"Resources") {
                                Ok(value) => Some(
                                    resolve(doc, value)
                                        .and_then(|v| v.as_dict().ok())
                                        .ok_or_else(unsuitable)?,
                                ),
                                Err(_) => resources,
                            };
                            let data = stream
                                .decompressed_content_with_limit(MAX_CONTENT_BYTES)
                                .map_err(|_| unsuitable())?;
                            self.walk(doc, &data, form_resources, then(ctm, transform))?;
                            self.active_forms.remove(&id);
                        }
                        // PostScript or unknown XObjects cannot be analyzed reliably.
                        _ => return Err(unsuitable()),
                    }
                }
                _ => {}
            }
        }
        if !stack.is_empty() {
            return Err(unsuitable());
        }
        Ok(())
    }

    fn scan(doc: &Document) -> Result<Self, String> {
        let mut usage = Self::default();
        for page in doc.get_pages().into_values() {
            let dict = doc.get_dictionary(page).map_err(|_| unsuitable())?;
            let unit = match dict.get(b"UserUnit") {
                Ok(value) => resolve(doc, value)
                    .and_then(number)
                    .filter(|v| *v > 0.)
                    .ok_or_else(unsuitable)?,
                Err(_) => 1.,
            };
            let data = page_contents(doc, page)?;
            usage.walk(
                doc,
                &data,
                inherited_resources(doc, page)?,
                [unit, 0., 0., unit, 0., 0.],
            )?;
        }
        Ok(usage)
    }
}

fn is_candidate(doc: &Document, stream: &Stream) -> bool {
    if stream.content.len() < MIN_IMAGE_BYTES
        || name(doc, &stream.dict, b"Subtype") != Some(b"Image")
        || integer(doc, &stream.dict, b"BitsPerComponent") != Some(8)
        || [
            b"SMask".as_slice(),
            b"Mask",
            b"ImageMask",
            b"Decode",
            b"DecodeParms",
            b"SMaskInData",
            b"Alternates",
            b"F",
            b"FFilter",
        ]
        .iter()
        .any(|key| stream.dict.has(key))
    {
        return false;
    }
    if !matches!(
        name(doc, &stream.dict, b"Filter"),
        Some(b"DCTDecode" | b"FlateDecode")
    ) {
        return false;
    }
    match get(doc, &stream.dict, b"ColorSpace") {
        Some(Object::Name(value)) => value == b"DeviceRGB",
        Some(Object::Array(values))
            if values.len() == 2 && values[0].as_name().ok() == Some(b"ICCBased") =>
        {
            resolve(doc, &values[1])
                .and_then(|v| v.as_stream().ok())
                .is_some_and(|profile| integer(doc, &profile.dict, b"N") == Some(3))
        }
        _ => false,
    }
}

/// Only promote clearly photo-like Flate images to JPEG. Solid fields,
/// limited palettes, and sharp high-contrast graphics keep lossless encoding.
fn photo_like(image: &RgbImage) -> bool {
    let (w, h) = image.dimensions();
    if w < 128 || h < 128 {
        return false;
    }
    let (sx, sy) = ((w / 128).max(1), (h / 128).max(1));
    let mut colors = HashSet::new();
    let (mut total, mut flat, mut harsh) = (0u32, 0u32, 0u32);
    for y in (0..h - 1).step_by(sy as usize) {
        for x in (0..w - 1).step_by(sx as usize) {
            let p = image.get_pixel(x, y).0;
            let q = image.get_pixel(x + 1, y).0;
            let r = image.get_pixel(x, y + 1).0;
            colors.insert((p[0] >> 3, p[1] >> 3, p[2] >> 3));
            for other in [q, r] {
                let delta = p
                    .iter()
                    .zip(other)
                    .map(|(a, b)| a.abs_diff(b))
                    .max()
                    .unwrap_or(0);
                total += 1;
                flat += u32::from(delta <= 2);
                harsh += u32::from(delta >= 70);
            }
        }
    }
    colors.len() >= 500 && flat * 100 < total * 65 && harsh * 100 < total * 15
}

/// PNG's adaptive per-row filters followed by zlib are also PDF Predictor 15.
fn predictor_stream(
    mut dict: Dictionary,
    pixels: &[u8],
    width: u32,
    height: u32,
    colors: usize,
) -> Option<Stream> {
    let expected = usize::try_from(width)
        .ok()?
        .checked_mul(height as usize)?
        .checked_mul(colors)?;
    let limit = expected.checked_add(height as usize)?;
    if pixels.len() != expected || limit > MAX_CONTENT_BYTES || width == 0 || height == 0 {
        return None;
    }
    let mut png_bytes = Vec::new();
    {
        let mut encoder = png::Encoder::new(&mut png_bytes, width, height);
        encoder.set_color(match colors {
            1 => png::ColorType::Grayscale,
            3 => png::ColorType::Rgb,
            _ => return None,
        });
        encoder.set_depth(png::BitDepth::Eight);
        encoder.set_compression(png::Compression::Balanced);
        encoder.set_filter(png::Filter::Adaptive);
        encoder.write_header().ok()?.write_image_data(pixels).ok()?;
    }
    // Extract only the RFC 1950 zlib stream (all IDAT chunks), not a PNG file.
    let mut pos = 8usize;
    let mut payload = Vec::new();
    while pos.checked_add(12)? <= png_bytes.len() {
        let len = u32::from_be_bytes(png_bytes.get(pos..pos + 4)?.try_into().ok()?) as usize;
        let end = pos.checked_add(12)?.checked_add(len)?;
        if end > png_bytes.len() {
            return None;
        }
        if png_bytes.get(pos + 4..pos + 8)? == b"IDAT" {
            payload.extend_from_slice(png_bytes.get(pos + 8..end - 4)?);
        }
        pos = end;
    }
    if payload.is_empty() {
        return None;
    }
    dict.set("Filter", "FlateDecode");
    dict.set(
        "DecodeParms",
        dictionary! {
            "Predictor" => 15,
            "Colors" => colors as i64,
            "Columns" => i64::from(width),
            "BitsPerComponent" => 8,
        },
    );
    let stream = Stream::new(dict, payload);
    // Verify the actual PDF filter implementation, not just the PNG encoder.
    let decoded = stream.decompressed_content_with_limit(limit).ok()?;
    (decoded == pixels).then_some(stream)
}

fn lossless_colors(doc: &Document, stream: &Stream) -> Option<usize> {
    if stream.content.len() < MIN_IMAGE_BYTES
        || name(doc, &stream.dict, b"Subtype") != Some(b"Image")
        || name(doc, &stream.dict, b"Filter") != Some(b"FlateDecode")
        || integer(doc, &stream.dict, b"BitsPerComponent") != Some(8)
        || [
            b"DecodeParms".as_slice(),
            b"F",
            b"FFilter",
            b"FDecodeParms",
            b"ImageMask",
        ]
        .iter()
        .any(|key| stream.dict.has(key))
    {
        return None;
    }
    match get(doc, &stream.dict, b"ColorSpace")? {
        Object::Name(value) if value == b"DeviceGray" => Some(1),
        Object::Name(value) if value == b"DeviceRGB" => Some(3),
        Object::Array(values)
            if values.len() == 2 && values[0].as_name().ok() == Some(b"ICCBased") =>
        {
            let profile = resolve(doc, &values[1])?.as_stream().ok()?;
            match integer(doc, &profile.dict, b"N")? {
                1 => Some(1),
                3 => Some(3),
                _ => None,
            }
        }
        _ => None,
    }
}

fn optimize_lossless(doc: &Document, stream: &Stream, colors: usize) -> Option<Stream> {
    let width = u32::try_from(integer(doc, &stream.dict, b"Width")?).ok()?;
    let height = u32::try_from(integer(doc, &stream.dict, b"Height")?).ok()?;
    let pixels = u64::from(width) * u64::from(height);
    if pixels > MAX_IMAGE_PIXELS || width < 2 || height < 2 {
        return None;
    }
    let expected = usize::try_from(pixels).ok()?.checked_mul(colors)?;
    if expected.checked_add(height as usize)? > MAX_CONTENT_BYTES {
        return None;
    }
    let raw = stream.decompressed_content_with_limit(expected).ok()?;
    if raw.len() != expected {
        return None;
    }
    let mut updated = predictor_stream(stream.dict.clone(), &raw, width, height, colors)?;
    // Include enough margin to pay for additional DecodeParms dictionary.
    if updated.content.len().checked_add(120)? >= stream.content.len() {
        return None;
    }
    updated.allows_compression = stream.allows_compression;
    Some(updated)
}

/// Opportunistic optimization of a losslessly saved PDF. No downsampling, no
/// change to colors, alpha masks, page content or dimensions. Unsupported
/// structures and protected PDFs leave the existing PDFium result untouched.
pub fn lossless_predict(
    bytes: &[u8],
    progress: impl Fn(u32, u32) + Sync,
    cancel: &AtomicBool,
) -> Result<Option<Vec<u8>>, String> {
    if bytes.len() as u64 > MAX_PDF_BYTES {
        return Ok(None);
    }
    if cancel.load(Ordering::Relaxed) {
        return Err(cancelled());
    }
    let mut doc = match load(bytes) {
        Ok(doc) => doc,
        Err(_) => return Ok(None),
    };
    let entries: Vec<_> = doc
        .objects
        .iter()
        .filter_map(|(id, obj)| Some((*id, lossless_colors(&doc, obj.as_stream().ok()?)?)))
        .collect();
    if entries.is_empty() {
        return Ok(None);
    }
    let total = u32::try_from(entries.len())
        .unwrap_or(u32::MAX)
        .saturating_add(1);
    let done = AtomicU32::new(0);
    progress(0, total);
    let workers = std::thread::available_parallelism()
        .map_or(1, |n| n.get())
        .min(4);
    let changed = std::thread::scope(|scope| {
        let mut handles = Vec::new();
        for chunk in entries.chunks(entries.len().div_ceil(workers)) {
            let doc = &doc;
            let done = &done;
            let progress = &progress;
            handles.push(scope.spawn(move || {
                let mut results = Vec::new();
                for &(id, colors) in chunk {
                    if cancel.load(Ordering::Relaxed) {
                        break;
                    }
                    if let Some(stream) = doc.objects.get(&id).and_then(|v| v.as_stream().ok())
                        && let Some(updated) = optimize_lossless(doc, stream, colors)
                    {
                        results.push((id, updated));
                    }
                    progress(done.fetch_add(1, Ordering::Relaxed) + 1, total);
                }
                results
            }));
        }
        handles
            .into_iter()
            .map(|h| h.join().map_err(|_| unsuitable()))
            .collect::<Result<Vec<_>, _>>()
    })?;
    if cancel.load(Ordering::Relaxed) {
        return Err(cancelled());
    }
    let mut count = 0;
    for (id, stream) in changed.into_iter().flatten() {
        doc.objects.insert(id, Object::Stream(stream));
        count += 1;
    }
    if count == 0 {
        progress(total, total);
        return Ok(None);
    }
    let mut output = Vec::new();
    if doc.save_to(&mut output).is_err() || output.len() >= bytes.len() {
        progress(total, total);
        return Ok(None);
    }
    let valid = load(&output).is_ok_and(|reopened| {
        reopened.get_pages() == doc.get_pages() && same_graph(&doc, &reopened)
    });
    progress(total, total);
    Ok(valid.then_some(output))
}

pub fn lossless_predict_file(
    path: &std::path::Path,
    progress: impl Fn(u32, u32) + Sync,
    cancel: &AtomicBool,
) -> Result<Vec<u8>, String> {
    if std::fs::metadata(path).map_err(|e| e.to_string())?.len() > MAX_PDF_BYTES {
        return Ok(Vec::new());
    }
    let bytes = std::fs::read(path).map_err(|e| e.to_string())?;
    Ok(lossless_predict(&bytes, progress, cancel)?.unwrap_or_default())
}

fn optimize(doc: &Document, stream: &Stream, dpi: f64, preset: Preset) -> Option<Stream> {
    let width = u32::try_from(integer(doc, &stream.dict, b"Width")?).ok()?;
    let height = u32::try_from(integer(doc, &stream.dict, b"Height")?).ok()?;
    let pixels = u64::from(width) * u64::from(height);
    if pixels > MAX_IMAGE_PIXELS || width < 64 || height < 64 || dpi <= 0. {
        return None;
    }
    let (target, quality, allow_convert) = preset.settings();
    let filter = name(doc, &stream.dict, b"Filter")?;
    let resize = dpi > target * 1.15;
    if filter == b"FlateDecode" && !resize && !allow_convert {
        return None;
    }
    let rgb = if filter == b"DCTDecode" {
        let decoder = JpegDecoder::new(Cursor::new(&stream.content)).ok()?;
        if decoder.dimensions() != (width, height) || decoder.color_type() != image::ColorType::Rgb8
        {
            return None;
        }
        image::DynamicImage::from_decoder(decoder).ok()?.into_rgb8()
    } else {
        let bytes = usize::try_from(pixels * 3).ok()?;
        let data = stream.decompressed_content_with_limit(bytes).ok()?;
        RgbImage::from_raw(width, height, data)?
    };
    let convert = allow_convert && filter == b"FlateDecode" && photo_like(&rgb);
    if filter == b"FlateDecode" && !resize && !convert {
        return None;
    }
    let rgb = if resize {
        let factor = target / dpi;
        let w = ((f64::from(width) * factor).round() as u32)
            .max(1)
            .min(width);
        let h = ((f64::from(height) * factor).round() as u32)
            .max(1)
            .min(height);
        image::imageops::resize(&rgb, w, h, FilterType::Lanczos3)
    } else {
        rgb
    };
    let (w, h) = rgb.dimensions();
    let jpeg = filter == b"DCTDecode" || convert;
    let mut dict = stream.dict.clone();
    dict.set("Width", i64::from(w));
    dict.set("Height", i64::from(h));
    let mut updated = if jpeg {
        let mut data = Vec::new();
        JpegEncoder::new_with_quality(&mut data, quality)
            .encode(rgb.as_raw(), w, h, image::ExtendedColorType::Rgb8)
            .ok()?;
        dict.set("Filter", "DCTDecode");
        Stream::new(dict, data)
    } else {
        let mut encoder = flate2::write::ZlibEncoder::new(Vec::new(), flate2::Compression::new(4));
        encoder.write_all(rgb.as_raw()).ok()?;
        let data = encoder.finish().ok()?;
        dict.set("Filter", "FlateDecode");
        let original = Stream::new(dict, data);
        predictor_stream(original.dict.clone(), rgb.as_raw(), w, h, 3)
            .filter(|p| p.content.len().saturating_add(120) < original.content.len())
            .unwrap_or(original)
    };
    if updated.content.len() as u64 * 100 > stream.content.len() as u64 * 94 {
        return None;
    }
    updated.allows_compression = stream.allows_compression;
    Some(updated)
}

fn signed_object(obj: &Object, depth: usize) -> bool {
    if depth > 64 {
        return true;
    }
    match obj {
        Object::Dictionary(dict) => {
            dict.get(b"Type")
                .and_then(Object::as_name)
                .is_ok_and(|v| v == b"Sig" || v == b"DocTimeStamp")
                || dict.has(b"ByteRange")
                || dict.iter().any(|(_, v)| signed_object(v, depth + 1))
        }
        Object::Array(values) => values.iter().any(|v| signed_object(v, depth + 1)),
        Object::Stream(stream) => stream.dict.has(b"ByteRange"),
        _ => false,
    }
}

pub(super) fn load(bytes: &[u8]) -> Result<Document, String> {
    let doc = Document::load_mem_with_options(
        bytes,
        LoadOptions {
            strict: true,
            max_decompressed_size: Some(MAX_CONTENT_BYTES),
            ..LoadOptions::default()
        },
    )
    .map_err(|_| unsuitable())?;
    if doc.is_encrypted()
        || doc.encryption_state.is_some()
        || doc.objects.values().any(|obj| signed_object(obj, 0))
    {
        return Err(protected());
    }
    Ok(doc)
}

fn semantic_dict_eq(a: &Dictionary, b: &Dictionary, skip_length: bool) -> bool {
    let skip = |key: &[u8]| skip_length && key == b"Length";
    a.iter().filter(|(k, _)| !skip(k)).count() == b.iter().filter(|(k, _)| !skip(k)).count()
        && a.iter()
            .filter(|(k, _)| !skip(k))
            .all(|(k, v)| b.get(k).is_ok_and(|other| semantic_object_eq(v, other)))
}

fn semantic_object_eq(a: &Object, b: &Object) -> bool {
    match (a, b) {
        (Object::Dictionary(a), Object::Dictionary(b)) => semantic_dict_eq(a, b, false),
        (Object::Stream(a), Object::Stream(b)) => {
            a.content == b.content && semantic_dict_eq(&a.dict, &b.dict, true)
        }
        (Object::Array(a), Object::Array(b)) => {
            a.len() == b.len() && a.iter().zip(b).all(|(a, b)| semantic_object_eq(a, b))
        }
        (Object::String(a, _), Object::String(b, _)) => a == b,
        (Object::Integer(_) | Object::Real(_), Object::Integer(_) | Object::Real(_)) => {
            number(a) == number(b)
        }
        _ => a == b,
    }
}

pub(super) fn same_graph(before: &Document, after: &Document) -> bool {
    [b"Root".as_slice(), b"Info", b"ID"].iter().all(|key| {
        match (before.trailer.get(key), after.trailer.get(key)) {
            (Ok(a), Ok(b)) => semantic_object_eq(a, b),
            (Err(_), Err(_)) => true,
            _ => false,
        }
    }) && before.objects.iter().all(|(id, obj)| {
        if obj
            .type_name()
            .is_ok_and(|ty| matches!(ty, b"ObjStm" | b"XRef" | b"Linearized"))
        {
            true
        } else {
            after
                .objects
                .get(id)
                .is_some_and(|other| semantic_object_eq(obj, other))
        }
    })
}

pub type SourceStamp = Option<(u64, std::time::SystemTime)>;

pub fn source_stamp(path: &std::path::Path) -> SourceStamp {
    let metadata = std::fs::metadata(path).ok()?;
    Some((metadata.len(), metadata.modified().ok()?))
}

/// An already-encoded, verified PDF. Kept only by the modal dialog and its
/// pending publish job. Debug output never contains complete PDF bytes.
pub struct Prepared {
    pub doc: u64,
    pub before: u64,
    pub stamp: SourceStamp,
    pub bytes: Vec<u8>,
}

impl std::fmt::Debug for Prepared {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Prepared")
            .field("doc", &self.doc)
            .field("bytes", &self.bytes.len())
            .finish()
    }
}

pub enum Input {
    Original(std::path::PathBuf),
    Snapshot {
        source: Option<std::path::PathBuf>,
        bytes: Vec<u8>,
    },
}

impl Input {
    pub fn compress(
        self,
        preset: Preset,
        progress: impl Fn(u32, u32) + Sync,
        cancel: &AtomicBool,
    ) -> Result<Vec<u8>, String> {
        if cancel.load(Ordering::Relaxed) {
            return Err(cancelled());
        }
        let read = |path: std::path::PathBuf| -> Result<Vec<u8>, String> {
            if std::fs::metadata(&path).map_err(|e| e.to_string())?.len() > MAX_PDF_BYTES {
                return Err(crate::i18n::pick(
                    "文件过大，智能压缩暂支持 512 MiB 以内的 PDF。",
                    "Smart compression supports PDFs up to 512 MiB.",
                )
                .into());
            }
            std::fs::read(path).map_err(|e| e.to_string())
        };
        let bytes = match self {
            Self::Original(path) => read(path)?,
            Self::Snapshot { source, bytes } => {
                // A password-unlocked snapshot may have lost its encryption:
                // refuse compression while the source file remains protected.
                if let Some(path) = source {
                    let original = read(path)?;
                    load(&original)?;
                }
                bytes
            }
        };
        if bytes.len() as u64 > MAX_PDF_BYTES {
            return Err(crate::i18n::pick(
                "文件过大，智能压缩暂支持 512 MiB 以内的 PDF。",
                "Smart compression supports PDFs up to 512 MiB.",
            )
            .into());
        }
        compress(bytes, preset, progress, cancel)
    }
}

/// Decode only supported image XObjects, replace their stream payload and pixel
/// dimensions, and keep all other objects and references. If the file cannot
/// be made smaller, return the original bytes (including incremental history).
fn compress(
    bytes: Vec<u8>,
    preset: Preset,
    progress: impl Fn(u32, u32) + Sync,
    cancel: &AtomicBool,
) -> Result<Vec<u8>, String> {
    let mut doc = load(&bytes)?;
    let usage = Usage::scan(&doc)?;
    let forbidden = forbidden_images(&doc)?;
    let entries: Vec<_> = usage
        .dpi
        .into_iter()
        .filter(|(id, _)| {
            !forbidden.contains(id)
                && doc
                    .objects
                    .get(id)
                    .and_then(|v| v.as_stream().ok())
                    .is_some_and(|stream| is_candidate(&doc, stream))
        })
        .collect();
    if cancel.load(Ordering::Relaxed) {
        return Err(cancelled());
    }
    if entries.is_empty() {
        return Ok(bytes);
    }
    let total = u32::try_from(entries.len())
        .unwrap_or(u32::MAX)
        .saturating_add(1);
    let done = AtomicU32::new(0);
    progress(0, total);
    // A small bounded pool, independent of PDFium; at most four decoded
    // bitmaps are in flight. The source objects are only shared immutably.
    let workers = std::thread::available_parallelism()
        .map_or(1, |n| n.get())
        .min(4);
    let changed = std::thread::scope(|scope| {
        let mut handles = Vec::new();
        for chunk in entries.chunks(entries.len().div_ceil(workers)) {
            let doc = &doc;
            let done = &done;
            let progress = &progress;
            handles.push(scope.spawn(move || {
                let mut results = Vec::new();
                for &(id, dpi) in chunk {
                    if cancel.load(Ordering::Relaxed) {
                        break;
                    }
                    if let Some(stream) = doc.objects.get(&id).and_then(|v| v.as_stream().ok())
                        && let Some(updated) = optimize(doc, stream, dpi, preset)
                    {
                        results.push((id, updated));
                    }
                    progress(done.fetch_add(1, Ordering::Relaxed) + 1, total);
                }
                results
            }));
        }
        handles
            .into_iter()
            .map(|h| h.join().map_err(|_| unsuitable()))
            .collect::<Result<Vec<_>, _>>()
    })?;
    if cancel.load(Ordering::Relaxed) {
        return Err(cancelled());
    }
    let mut count = 0;
    for (id, stream) in changed.into_iter().flatten() {
        doc.objects.insert(id, Object::Stream(stream));
        count += 1;
    }
    if count == 0 {
        return Ok(bytes);
    }
    let mut output = Vec::new();
    doc.save_to(&mut output).map_err(|_| unsuitable())?;
    if output.len() >= bytes.len() {
        return Ok(bytes);
    }
    // Reparse the result before allowing the caller to publish it. The engine
    // also compares the page geometry and the outline through PDFium.
    let reopened = load(&output)?;
    if reopened.get_pages() != doc.get_pages() || !same_graph(&doc, &reopened) {
        return Err(unsuitable());
    }
    progress(total, total);
    Ok(output)
}

#[cfg(test)]
mod tests {
    use super::*;
    use lopdf::dictionary;

    #[test]
    fn predictor_preserves_rgb_and_gray_pixels_and_masks() {
        for colors in [1usize, 3] {
            let (width, height) = (257u32, 193u32);
            let raw: Vec<u8> = (0..height)
                .flat_map(|y| {
                    (0..width).flat_map(move |x| {
                        (0..colors).map(move |c| (x * 3 + y * 7 + c as u32 * 31) as u8)
                    })
                })
                .collect();
            let mut dict = dictionary! { "Type" => "XObject", "Subtype" => "Image",
            "Filter" => "FlateDecode", "Width" => i64::from(width),
            "Height" => i64::from(height), "BitsPerComponent" => 8,
            "ColorSpace" => if colors == 1 { "DeviceGray" } else { "DeviceRGB" },
            "SMask" => Object::Reference((99, 0)) };
            let mut encoder =
                flate2::write::ZlibEncoder::new(Vec::new(), flate2::Compression::none());
            encoder.write_all(&raw).unwrap();
            let stream = Stream::new(dict.clone(), encoder.finish().unwrap());
            let doc = Document::with_version("1.7");
            assert_eq!(lossless_colors(&doc, &stream), Some(colors));
            let new = optimize_lossless(&doc, &stream, colors).unwrap();
            assert!(new.content.len() < stream.content.len());
            assert_eq!(
                new.decompressed_content_with_limit(raw.len() + height as usize)
                    .unwrap(),
                raw
            );
            assert_eq!(new.dict.get(b"SMask").unwrap(), dict.get(b"SMask").unwrap());
            assert_eq!(new.dict.get(b"Width").unwrap(), dict.get(b"Width").unwrap());
            assert!(lossless_colors(&doc, &new).is_none());
            dict.set("Filter", "DCTDecode");
            assert!(lossless_colors(&doc, &Stream::new(dict, vec![0; MIN_IMAGE_BYTES])).is_none());
        }
    }

    #[test]
    fn lossless_predictor_respects_cancel_and_invalid_documents() {
        let cancel = AtomicBool::new(true);
        assert!(lossless_predict(b"not a PDF", |_, _| {}, &cancel).is_err());
        cancel.store(false, Ordering::Relaxed);
        assert!(
            lossless_predict(b"not a PDF", |_, _| {}, &cancel)
                .unwrap()
                .is_none()
        );
    }

    #[test]
    fn shared_image_uses_largest_placement_in_nested_form() {
        let mut doc = Document::with_version("1.7");
        let image = doc.add_object(Stream::new(
            dictionary! {
                "Type"=>"XObject", "Subtype"=>"Image", "Width"=>600, "Height"=>600
            },
            vec![0],
        ));
        let form=doc.add_object(Stream::new(dictionary! {
            "Type"=>"XObject", "Subtype"=>"Form", "Matrix"=>vec![2.into(),0.into(),0.into(),2.into(),0.into(),0.into()],
            "Resources"=>dictionary! {"XObject"=>dictionary! {"Im"=>image}}
        },b"q 144 0 0 144 0 0 cm /Im Do Q".to_vec()));
        let res = dictionary! {"XObject"=>dictionary! {"Im"=>image,"F"=>form}};
        let mut usage = Usage::default();
        usage
            .walk(
                &doc,
                b"q 144 0 0 144 0 0 cm /Im Do Q /F Do",
                Some(&res),
                IDENTITY,
            )
            .unwrap();
        assert_eq!(usage.dpi.get(&image), Some(&150.));
    }

    #[test]
    fn mask_and_nested_appearance_references_are_never_optimized() {
        let mut doc = Document::with_version("1.7");
        let image = doc.add_object(Stream::new(
            dictionary! {"Type"=>"XObject","Subtype"=>"Image"},
            vec![1],
        ));
        let form=doc.add_object(Stream::new(dictionary! {"Type"=>"XObject","Subtype"=>"Form","Resources"=>dictionary!{"XObject"=>dictionary!{"Im"=>image}}},vec![]));
        doc.add_object(dictionary!{"ExtGState"=>dictionary!{"nested"=>dictionary!{"SMask"=>dictionary!{"G"=>form}}}});
        assert!(forbidden_images(&doc).unwrap().contains(&image));
    }

    #[test]
    fn image_replacement_preserves_profile_and_skips_masks() {
        let width = 600;
        let height = 600;
        let bitmap = RgbImage::from_fn(width, height, |x, y| {
            image::Rgb([
                (x * 31 + y * 19) as u8,
                (y * 17 + x * 9) as u8,
                (x ^ y) as u8,
            ])
        });
        let mut data = Vec::new();
        JpegEncoder::new_with_quality(&mut data, 100)
            .encode(
                bitmap.as_raw(),
                width,
                height,
                image::ExtendedColorType::Rgb8,
            )
            .unwrap();
        let mut doc = Document::with_version("1.7");
        let profile = doc.add_object(Stream::new(dictionary! {"N"=>3}, vec![]));
        let mut stream = Stream::new(
            dictionary! {
                "Type"=>"XObject","Subtype"=>"Image","Width"=>width,"Height"=>height,
                "BitsPerComponent"=>8,"Filter"=>"DCTDecode","ColorSpace"=>vec![Object::Name(b"ICCBased".to_vec()),profile.into()]
            },
            data,
        );
        assert!(is_candidate(&doc, &stream));
        let optimized = optimize(&doc, &stream, 300., Preset::Balanced).unwrap();
        assert_eq!(
            optimized.dict.get(b"ColorSpace").unwrap(),
            stream.dict.get(b"ColorSpace").unwrap()
        );
        assert_eq!(optimized.dict.get(b"Width").unwrap().as_i64().unwrap(), 360);
        assert!(optimized.content.len() < stream.content.len());
        stream.dict.set("SMask", profile);
        assert!(!is_candidate(&doc, &stream));
    }

    #[test]
    fn solid_color_graphics_do_not_promote_to_jpeg() {
        let bitmap = RgbImage::from_fn(600, 600, |x, y| {
            if (x / 20 + y / 20) % 2 == 0 {
                image::Rgb([0, 0, 255])
            } else {
                image::Rgb([255, 255, 255])
            }
        });
        assert!(!photo_like(&bitmap));
    }
}
