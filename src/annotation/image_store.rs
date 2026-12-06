//! Compact, lossless image payload storage, base64 serde, and LRU decode cache
//! for [`super::model::Shape::Image`] annotations.

use std::fmt;
use std::io::Cursor;
use std::num::NonZeroUsize;
use std::path::Path;
use std::sync::{Arc, Mutex, OnceLock};

use iced::widget::image::Handle;
use image::imageops::FilterType;
use image::{DynamicImage, ImageFormat, RgbaImage};
use lru::LruCache;
use serde::{Deserialize, Deserializer, Serialize, Serializer};

/// Maximum pixel dimension stored for an image annotation (keeps PDF attachments
/// compact while remaining crisp on 4K/Retina displays and 216 DPI PDF Stamps).
const MAX_IMAGE_SIDE_PX: u32 = 2048;

/// Shared PNG-encoded image payload stored inside `Shape::Image`.
///
/// Cloning is `O(1)` (`Arc`), `Debug` stays concise, and JSON serialization uses
/// standard RFC 4648 base64 so PDF attachments remain valid UTF-8 and compact.
#[derive(Clone, PartialEq, Eq)]
pub struct ImageBytes(pub Arc<Vec<u8>>);

impl ImageBytes {
    pub fn from_vec(bytes: Vec<u8>) -> Self {
        Self(Arc::new(bytes))
    }

    pub fn as_slice(&self) -> &[u8] {
        self.0.as_slice()
    }

    pub fn content_hash(&self) -> u64 {
        // 64-bit FNV-1a hash for fast cache keying.
        let mut h: u64 = 0xcbf29ce484222325;
        for &b in self.as_slice() {
            h ^= u64::from(b);
            h = h.wrapping_mul(0x100000001b3);
        }
        h
    }
}

impl fmt::Debug for ImageBytes {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "ImageBytes({} bytes)", self.0.len())
    }
}

impl Serialize for ImageBytes {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(&base64_encode(self.as_slice()))
    }
}

impl<'de> Deserialize<'de> for ImageBytes {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let encoded = String::deserialize(deserializer)?;
        let decoded = base64_decode(&encoded).map_err(serde::de::Error::custom)?;
        Ok(Self::from_vec(decoded))
    }
}

/// Decoded RGBA8 pixels + GPU-ready `iced` image handle cached per `(hash, rotation)`.
#[derive(Clone)]
pub struct CachedImage {
    pub width: u32,
    pub height: u32,
    pub rgba: Arc<Vec<u8>>,
    pub handle: Handle,
}

static IMAGE_CACHE: OnceLock<Mutex<LruCache<(u64, u8), CachedImage>>> = OnceLock::new();

fn cache() -> &'static Mutex<LruCache<(u64, u8), CachedImage>> {
    IMAGE_CACHE.get_or_init(|| Mutex::new(LruCache::new(NonZeroUsize::new(64).unwrap())))
}

/// Encodes a [`DynamicImage`] into capped-resolution lossless PNG [`ImageBytes`].
pub fn encode_dynamic_image(img: DynamicImage) -> Result<(u32, u32, ImageBytes), String> {
    let img = if img.width() > MAX_IMAGE_SIDE_PX || img.height() > MAX_IMAGE_SIDE_PX {
        img.resize(MAX_IMAGE_SIDE_PX, MAX_IMAGE_SIDE_PX, FilterType::Triangle)
    } else {
        img
    };
    let rgba = img.to_rgba8();
    encode_rgba_image(&rgba)
}

pub fn encode_rgba_image(rgba: &RgbaImage) -> Result<(u32, u32, ImageBytes), String> {
    let (width, height) = rgba.dimensions();
    if width == 0 || height == 0 {
        return Err("empty image".into());
    }
    let mut out = Cursor::new(Vec::new());
    rgba.write_to(&mut out, ImageFormat::Png)
        .map_err(|e| e.to_string())?;
    Ok((width, height, ImageBytes::from_vec(out.into_inner())))
}

/// Decodes a local image file (PNG/JPG/WebP/BMP/GIF/TIFF) into [`ImageBytes`].
pub fn decode_image_file(path: &Path) -> Result<(u32, u32, ImageBytes), String> {
    let img = image::open(path).map_err(|e| e.to_string())?;
    encode_dynamic_image(img)
}

/// Decodes in-memory image bytes (PNG/BMP/etc.) into [`ImageBytes`].
/// Clipboard paste is the only caller, and that path exists on Windows and macOS.
#[cfg_attr(not(any(windows, target_os = "macos")), allow(dead_code))]
pub fn decode_image_memory(bytes: &[u8]) -> Result<(u32, u32, ImageBytes), String> {
    let img = image::load_from_memory(bytes).map_err(|e| e.to_string())?;
    encode_dynamic_image(img)
}

/// Returns a rotated copy of `png` (clockwise by `turns % 4` quarter-turns),
/// used when baking user page rotations into saved/exported PDFs.
pub fn rotate_png_bytes(png: &ImageBytes, turns: u8) -> Option<(u32, u32, ImageBytes)> {
    let turns = turns % 4;
    if turns == 0 {
        let cached = cached_image(png, 0)?;
        return Some((cached.width, cached.height, png.clone()));
    }
    let cached = cached_image(png, turns)?;
    let rgba = RgbaImage::from_raw(cached.width, cached.height, (*cached.rgba).clone())?;
    encode_rgba_image(&rgba).ok()
}

/// Returns decoded RGBA pixels and an `iced::widget::image::Handle`, rotated
/// clockwise by `rotation_turns % 4` quarter-turns and cached in memory.
pub fn cached_image(png: &ImageBytes, rotation_turns: u8) -> Option<CachedImage> {
    let turns = rotation_turns % 4;
    let key = (png.content_hash(), turns);
    if let Ok(mut guard) = cache().lock()
        && let Some(hit) = guard.get(&key)
    {
        return Some(hit.clone());
    }

    let decoded = image::load_from_memory_with_format(png.as_slice(), ImageFormat::Png)
        .or_else(|_| image::load_from_memory(png.as_slice()))
        .ok()?;
    let rotated = match turns {
        1 => decoded.rotate90(),
        2 => decoded.rotate180(),
        3 => decoded.rotate270(),
        _ => decoded,
    };
    let rgba = rotated.to_rgba8();
    let (width, height) = rgba.dimensions();
    if width == 0 || height == 0 {
        return None;
    }
    let raw = rgba.into_raw();
    let handle = Handle::from_rgba(width, height, raw.clone());
    let entry = CachedImage {
        width,
        height,
        rgba: Arc::new(raw),
        handle,
    };
    if let Ok(mut guard) = cache().lock() {
        guard.put(key, entry.clone());
    }
    Some(entry)
}

const B64_TABLE: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";

fn base64_encode(input: &[u8]) -> String {
    let mut out = String::with_capacity(input.len().div_ceil(3) * 4);
    let (chunks, remainder) = input.as_chunks::<3>();
    for chunk in chunks {
        let n = (u32::from(chunk[0]) << 16) | (u32::from(chunk[1]) << 8) | u32::from(chunk[2]);
        out.push(B64_TABLE[((n >> 18) & 63) as usize] as char);
        out.push(B64_TABLE[((n >> 12) & 63) as usize] as char);
        out.push(B64_TABLE[((n >> 6) & 63) as usize] as char);
        out.push(B64_TABLE[(n & 63) as usize] as char);
    }
    match remainder {
        [a] => {
            let n = u32::from(*a) << 16;
            out.push(B64_TABLE[((n >> 18) & 63) as usize] as char);
            out.push(B64_TABLE[((n >> 12) & 63) as usize] as char);
            out.push('=');
            out.push('=');
        }
        [a, b] => {
            let n = (u32::from(*a) << 16) | (u32::from(*b) << 8);
            out.push(B64_TABLE[((n >> 18) & 63) as usize] as char);
            out.push(B64_TABLE[((n >> 12) & 63) as usize] as char);
            out.push(B64_TABLE[((n >> 6) & 63) as usize] as char);
            out.push('=');
        }
        _ => {}
    }
    out
}

fn base64_val(b: u8) -> Option<u32> {
    match b {
        b'A'..=b'Z' => Some(u32::from(b - b'A')),
        b'a'..=b'z' => Some(u32::from(b - b'a' + 26)),
        b'0'..=b'9' => Some(u32::from(b - b'0' + 52)),
        b'+' => Some(62),
        b'/' => Some(63),
        _ => None,
    }
}

fn base64_decode(input: &str) -> Result<Vec<u8>, String> {
    let bytes: Vec<u8> = input.bytes().filter(|b| !b.is_ascii_whitespace()).collect();
    if bytes.is_empty() {
        return Ok(Vec::new());
    }
    if !bytes.len().is_multiple_of(4) {
        return Err("invalid base64 length".into());
    }
    let mut out = Vec::with_capacity((bytes.len() / 4) * 3);
    for chunk in bytes.as_chunks::<4>().0 {
        let a = base64_val(chunk[0]).ok_or("invalid base64 byte")?;
        let b = base64_val(chunk[1]).ok_or("invalid base64 byte")?;
        let c = if chunk[2] == b'=' {
            None
        } else {
            Some(base64_val(chunk[2]).ok_or("invalid base64 byte")?)
        };
        let d = if chunk[3] == b'=' {
            None
        } else {
            Some(base64_val(chunk[3]).ok_or("invalid base64 byte")?)
        };
        let n = (a << 18) | (b << 12) | (c.unwrap_or(0) << 6) | d.unwrap_or(0);
        out.push(((n >> 16) & 0xff) as u8);
        if c.is_some() {
            out.push(((n >> 8) & 0xff) as u8);
        }
        if d.is_some() {
            out.push((n & 0xff) as u8);
        }
    }
    Ok(out)
}
