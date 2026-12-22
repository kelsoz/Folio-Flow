//! Lossless in-memory representation of a previously drawn RGBA image.
//! Preserve the id: the renderer can keep using its resident texture/pixmap.
use super::{Buffer, Bytes, image::Handle};
use lz4_flex::block;

const MAGIC: &[u8; 8] = b"FFRGBA\0\x01";
const HEADER: usize = MAGIC.len() + 8;
// Bound both the worker scratch space and any decode from a Bytes handle.
// Ordinary 510 px tiles and 640 px A4 previews fit comfortably.
const MAX_BYTES: usize = 4 * 1024 * 1024;

fn size(w: u32, h: u32) -> Option<usize> {
    let len = (w as usize).checked_mul(h as usize)?.checked_mul(4)?;
    (w <= 2048 && h <= 2048 && (16384..=MAX_BYTES).contains(&len)).then_some(len)
}

/// Whether this handle is a packed, immediately drawable RGBA image.
pub fn is_packed_rgba(handle: &Handle) -> bool {
    matches!(handle, Handle::Bytes(_, bytes) if bytes.starts_with(MAGIC))
}

/// Pack on a worker, keeping the original if the savings are under 25%.
pub fn pack_rgba(handle: &Handle, scratch: &mut Vec<u8>) -> Option<Handle> {
    let Handle::Rgba { id, width, height, pixels } = handle else {
        return None;
    };
    let len = size(*width, *height)?;
    if len != pixels.len() {
        return None;
    }
    let capacity = HEADER + block::get_maximum_output_size(len);
    if scratch.len() < capacity {
        scratch.resize(capacity, 0);
    }
    let used = HEADER + block::compress_into(pixels, &mut scratch[HEADER..]).ok()?;
    if used > len * 3 / 4 {
        return None;
    }
    scratch[..8].copy_from_slice(MAGIC);
    scratch[8..12].copy_from_slice(&width.to_le_bytes());
    scratch[12..16].copy_from_slice(&height.to_le_bytes());
    Some(Handle::Bytes(*id, Bytes::from(scratch[..used].to_vec())))
}

pub(super) fn unpack(bytes: &[u8]) -> Option<Buffer> {
    let width = u32::from_le_bytes(bytes.get(8..12)?.try_into().ok()?);
    let height = u32::from_le_bytes(bytes.get(12..16)?.try_into().ok()?);
    let len = size(width, height)?;
    if bytes.len() > len * 3 / 4 {
        return None;
    }
    let mut pixels = vec![0; len];
    if block::decompress_into(&bytes[HEADER..], &mut pixels).ok()? != len {
        return None;
    }
    Buffer::from_raw(width, height, Bytes::from(pixels))
}
