//! Cross-platform clipboard reader for pasting images and text into Annotation Mode.

use super::image_store::ImageBytes;

#[derive(Debug, Clone)]
pub enum ClipboardContent {
    // Only Windows, macOS and Linux construct image clipboard content.
    #[cfg_attr(
        not(any(windows, target_os = "macos", target_os = "linux")),
        allow(dead_code)
    )]
    Image {
        width: u32,
        height: u32,
        png: ImageBytes,
    },
    #[cfg_attr(not(any(windows, target_os = "macos")), allow(dead_code))]
    Text(String),
}

/// Reads an image (preferred) or plain text from the OS clipboard.
pub fn read_clipboard() -> Option<ClipboardContent> {
    if cfg!(test) {
        return None;
    }
    #[cfg(windows)]
    {
        windows_impl::read()
    }
    #[cfg(target_os = "macos")]
    {
        macos_impl::read()
    }
    #[cfg(target_os = "linux")]
    {
        linux_impl::read()
    }
    #[cfg(not(any(windows, target_os = "macos", target_os = "linux")))]
    {
        None
    }
}

#[cfg(target_os = "linux")]
mod linux_impl;

#[cfg(windows)]
mod windows_impl {
    use std::ffi::OsString;
    use std::os::windows::ffi::OsStringExt;
    use std::path::PathBuf;

    use windows::Win32::Foundation::HGLOBAL;
    use windows::Win32::System::DataExchange::{
        CloseClipboard, GetClipboardData, IsClipboardFormatAvailable, OpenClipboard,
        RegisterClipboardFormatW,
    };
    use windows::Win32::System::Memory::{GlobalLock, GlobalSize, GlobalUnlock};
    use windows::Win32::UI::Shell::{DragQueryFileW, HDROP};
    use windows::core::w;

    use super::ClipboardContent;
    use crate::annotation::image_store::{decode_image_file, decode_image_memory};

    const CF_DIB: u32 = 8;
    const CF_UNICODETEXT: u32 = 13;
    const CF_HDROP: u32 = 15;
    const CF_DIBV5: u32 = 17;

    struct ClipboardGuard;

    impl ClipboardGuard {
        fn open() -> Option<Self> {
            // SAFETY: passing None opens clipboard for current task.
            unsafe { OpenClipboard(None).ok()? };
            Some(Self)
        }
    }

    impl Drop for ClipboardGuard {
        fn drop(&mut self) {
            // SAFETY: paired with successful `OpenClipboard`.
            unsafe {
                let _ = CloseClipboard();
            }
        }
    }

    fn read_format_bytes(format: u32) -> Option<Vec<u8>> {
        // SAFETY: clipboard is open via `ClipboardGuard`.
        unsafe {
            if IsClipboardFormatAvailable(format).is_err() {
                return None;
            }
            let handle = GetClipboardData(format).ok()?;
            let hglobal = HGLOBAL(handle.0);
            let size = GlobalSize(hglobal);
            if size == 0 {
                return None;
            }
            let ptr = GlobalLock(hglobal);
            if ptr.is_null() {
                return None;
            }
            let bytes = std::slice::from_raw_parts(ptr.cast::<u8>(), size).to_vec();
            let _ = GlobalUnlock(hglobal);
            Some(bytes)
        }
    }

    fn dib_to_bmp(dib: &[u8]) -> Option<Vec<u8>> {
        if dib.len() < 40 {
            return None;
        }
        let header_size = u32::from_le_bytes(dib[0..4].try_into().ok()?);
        let bpp = u16::from_le_bytes(dib[14..16].try_into().ok()?);
        let compression = u32::from_le_bytes(dib[16..20].try_into().ok()?);
        let colors_used = u32::from_le_bytes(dib[32..36].try_into().ok()?);
        let palette_bytes = if bpp <= 8 {
            let count = if colors_used > 0 {
                colors_used
            } else {
                1_u32 << bpp
            };
            count * 4
        } else if compression == 3 && header_size == 40 {
            // BI_BITFIELDS with BITMAPINFOHEADER carries 3 extra DWORD color masks.
            12
        } else {
            0
        };
        let pixel_offset = 14_u32
            .checked_add(header_size)?
            .checked_add(palette_bytes)?;
        let file_size = 14_u32.checked_add(dib.len() as u32)?;

        let mut bmp = Vec::with_capacity(file_size as usize);
        bmp.extend_from_slice(b"BM");
        bmp.extend_from_slice(&file_size.to_le_bytes());
        bmp.extend_from_slice(&0_u32.to_le_bytes());
        bmp.extend_from_slice(&pixel_offset.to_le_bytes());
        bmp.extend_from_slice(dib);
        Some(bmp)
    }

    fn read_first_dropped_image() -> Option<PathBuf> {
        // SAFETY: clipboard is open via `ClipboardGuard`.
        unsafe {
            if IsClipboardFormatAvailable(CF_HDROP).is_err() {
                return None;
            }
            let handle = GetClipboardData(CF_HDROP).ok()?;
            let hdrop = HDROP(handle.0);
            let count = DragQueryFileW(hdrop, u32::MAX, None);
            for i in 0..count {
                let len = DragQueryFileW(hdrop, i, None);
                if len == 0 {
                    continue;
                }
                let mut buf = vec![0_u16; len as usize + 1];
                let written = DragQueryFileW(hdrop, i, Some(&mut buf));
                if written > 0 {
                    let path = PathBuf::from(OsString::from_wide(&buf[..written as usize]));
                    if crate::formats::is_image(&path) {
                        return Some(path);
                    }
                }
            }
            None
        }
    }

    pub(super) fn read() -> Option<ClipboardContent> {
        let _guard = ClipboardGuard::open()?;

        // 1. Registered PNG clipboard format (preserves alpha transparency).
        let png_fmt = unsafe { RegisterClipboardFormatW(w!("PNG")) };
        if png_fmt != 0
            && let Some(bytes) = read_format_bytes(png_fmt)
            && let Ok((width, height, png)) = decode_image_memory(&bytes)
        {
            return Some(ClipboardContent::Image { width, height, png });
        }

        // 2. Standard Windows bitmap formats (CF_DIBV5, then CF_DIB).
        for fmt in [CF_DIBV5, CF_DIB] {
            if let Some(dib) = read_format_bytes(fmt)
                && let Some(bmp) = dib_to_bmp(&dib)
                && let Ok((width, height, png)) = decode_image_memory(&bmp)
            {
                return Some(ClipboardContent::Image { width, height, png });
            }
        }

        // 3. Copied image file from File Explorer (CF_HDROP).
        if let Some(path) = read_first_dropped_image()
            && let Ok((width, height, png)) = decode_image_file(&path)
        {
            return Some(ClipboardContent::Image { width, height, png });
        }

        // 4. Plain Unicode text (CF_UNICODETEXT).
        if let Some(bytes) = read_format_bytes(CF_UNICODETEXT) {
            let u16s: Vec<u16> = bytes
                .as_chunks::<2>()
                .0
                .iter()
                .copied()
                .map(u16::from_le_bytes)
                .take_while(|&ch| ch != 0)
                .collect();
            let text = String::from_utf16_lossy(&u16s).replace("\r\n", "\n");
            if !text.trim().is_empty() {
                return Some(ClipboardContent::Text(text));
            }
        }

        None
    }
}

#[cfg(target_os = "macos")]
mod macos_impl {
    use std::ffi::{CStr, c_char, c_void};
    use std::path::PathBuf;

    use objc2::msg_send;
    use objc2::runtime::{AnyClass, AnyObject};

    use super::ClipboardContent;
    use crate::annotation::image_store::{decode_image_file, decode_image_memory};

    unsafe fn nsstring_from_str(s: &str) -> Option<*mut AnyObject> {
        let cls = AnyClass::get(c"NSString")?;
        let cstr = std::ffi::CString::new(s).ok()?;
        let obj: *mut AnyObject = unsafe { msg_send![cls, stringWithUTF8String: cstr.as_ptr()] };
        (!obj.is_null()).then_some(obj)
    }

    unsafe fn nsstring_to_rust(obj: *mut AnyObject) -> Option<String> {
        if obj.is_null() {
            return None;
        }
        let cptr: *const c_char = unsafe { msg_send![obj, UTF8String] };
        if cptr.is_null() {
            return None;
        }
        Some(
            unsafe { CStr::from_ptr(cptr) }
                .to_string_lossy()
                .into_owned(),
        )
    }

    unsafe fn read_data_for_type(pb: *mut AnyObject, uti: &str) -> Option<Vec<u8>> {
        let ty = unsafe { nsstring_from_str(uti)? };
        let data: *mut AnyObject = unsafe { msg_send![pb, dataForType: ty] };
        if data.is_null() {
            return None;
        }
        let len: usize = unsafe { msg_send![data, length] };
        let ptr: *const c_void = unsafe { msg_send![data, bytes] };
        if len == 0 || ptr.is_null() {
            return None;
        }
        Some(unsafe { std::slice::from_raw_parts(ptr.cast::<u8>(), len) }.to_vec())
    }

    unsafe fn read_copied_image_file(pb: *mut AnyObject) -> Option<PathBuf> {
        let ty = unsafe { nsstring_from_str("public.file-url")? };
        let url_str: *mut AnyObject = unsafe { msg_send![pb, stringForType: ty] };
        if url_str.is_null() {
            return None;
        }
        let nsurl_cls = AnyClass::get(c"NSURL")?;
        let url: *mut AnyObject = unsafe { msg_send![nsurl_cls, URLWithString: url_str] };
        if url.is_null() {
            return None;
        }
        let file_url: *mut AnyObject = unsafe { msg_send![url, filePathURL] };
        let resolved = if file_url.is_null() { url } else { file_url };
        let path_obj: *mut AnyObject = unsafe { msg_send![resolved, path] };
        let path = PathBuf::from(unsafe { nsstring_to_rust(path_obj)? });
        (crate::formats::is_image(&path) && path.is_file()).then_some(path)
    }

    pub(super) fn read() -> Option<ClipboardContent> {
        let cls = AnyClass::get(c"NSPasteboard")?;
        let pb: *mut AnyObject = unsafe { msg_send![cls, generalPasteboard] };
        if pb.is_null() {
            return None;
        }
        // Check Finder-copied image files before TIFF so we decode the actual
        // image instead of Finder's low-resolution file icon.
        if let Some(path) = unsafe { read_copied_image_file(pb) }
            && let Ok((width, height, png)) = decode_image_file(&path)
        {
            return Some(ClipboardContent::Image { width, height, png });
        }
        for uti in ["public.png", "public.jpeg", "public.tiff"] {
            if let Some(bytes) = unsafe { read_data_for_type(pb, uti) }
                && let Ok((width, height, png)) = decode_image_memory(&bytes)
            {
                return Some(ClipboardContent::Image { width, height, png });
            }
        }
        if let Some(ty) = unsafe { nsstring_from_str("public.utf8-plain-text") } {
            let s: *mut AnyObject = unsafe { msg_send![pb, stringForType: ty] };
            if let Some(raw) = unsafe { nsstring_to_rust(s) } {
                let text = raw.replace("\r\n", "\n");
                if !text.trim().is_empty() {
                    return Some(ClipboardContent::Text(text));
                }
            }
        }
        None
    }
}
