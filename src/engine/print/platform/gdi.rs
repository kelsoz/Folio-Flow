//! Translate physical paper coordinates into GDI's printable-area coordinates.
use std::ffi::c_void;
use std::sync::atomic::{AtomicBool, Ordering};

use windows::Win32::Foundation::RECT;
use windows::Win32::Graphics::Gdi::*;
use windows::core::PCWSTR;

use super::{FPDF_ANNOT, FPDF_PRINTING, Page, Session, devmode, devmode_ref};
use crate::engine::print::layout::{Paper, Placement, Rect, Side};
use crate::i18n::pick;

#[cfg(test)]
mod tests;

pub(super) fn probe_paper(name: PCWSTR, buffer: &[u64]) -> [Paper; 2] {
    [false, true].map(|landscape| {
        let mut data = buffer.to_owned();
        let dm = devmode(&mut data);
        dm.Anonymous1.Anonymous1.dmOrientation = if landscape {
            DMORIENT_LANDSCAPE as i16
        } else {
            DMORIENT_PORTRAIT as i16
        };
        dm.dmFields |= DM_ORIENTATION;
        // An information context has no spool job. This runs on the driver
        // thread, never on the UI thread, including after property changes.
        let dc = unsafe {
            CreateICW(
                PCWSTR::null(),
                name,
                PCWSTR::null(),
                Some(devmode_ref(&data)),
            )
        };
        if dc.is_invalid() {
            return Paper::a4(landscape);
        }
        let info = Metrics::read(dc);
        unsafe {
            let _ = DeleteDC(dc);
        }
        info.map_or_else(|_| Paper::a4(landscape), |m| m.paper)
    })
}

pub(super) struct Metrics {
    pub paper: Paper,
    px: f32,
    py: f32,
    left: i32,
    top: i32,
}

impl Metrics {
    pub(super) fn read(dc: HDC) -> Result<Self, String> {
        let cap = |i| unsafe { GetDeviceCaps(Some(dc), i) };
        let (width, height) = (cap(HORZRES), cap(VERTRES));
        let (dpi_x, dpi_y) = (cap(LOGPIXELSX), cap(LOGPIXELSY));
        if width <= 0 || height <= 0 || dpi_x <= 0 || dpi_y <= 0 {
            return Err(pick("无法读取打印区域。", "Could not read the printable area.").into());
        }
        let (px, py) = (dpi_x as f32 / 72.0, dpi_y as f32 / 72.0);
        let (left, top) = (cap(PHYSICALOFFSETX).max(0), cap(PHYSICALOFFSETY).max(0));
        let paper = Paper {
            width: cap(PHYSICALWIDTH).max(left + width) as f32 / px,
            height: cap(PHYSICALHEIGHT).max(top + height) as f32 / py,
            printable: Rect {
                x: left as f32 / px,
                y: top as f32 / py,
                width: width as f32 / px,
                height: height as f32 / py,
            },
        };
        Ok(Self {
            paper,
            px,
            py,
            left,
            top,
        })
    }

    fn pixels(&self, rect: Rect) -> RECT {
        let x = |value: f32| (value * self.px).round() as i32 - self.left;
        let y = |value: f32| (value * self.py).round() as i32 - self.top;
        RECT {
            left: x(rect.x),
            top: y(rect.y),
            right: x(rect.right()),
            bottom: y(rect.bottom()),
        }
    }

    pub(super) fn decorate(&self, dc: HDC, side: &Side) -> Result<(), String> {
        for mark in side.decorations() {
            let rect = self.pixels(mark);
            unsafe {
                let brush = HBRUSH(GetStockObject(BLACK_BRUSH).0);
                if FillRect(dc, &rect, brush) == 0 {
                    return Err(pick("无法绘制打印标记。", "Could not draw print marks.").into());
                }
            }
        }
        if let Some(label) = &side.label {
            unsafe {
                let font = CreateFontW(
                    -(self.py * 9.0).round() as i32,
                    0,
                    0,
                    0,
                    400,
                    0,
                    0,
                    0,
                    DEFAULT_CHARSET,
                    OUT_DEFAULT_PRECIS,
                    CLIP_DEFAULT_PRECIS,
                    DEFAULT_QUALITY,
                    0,
                    windows::core::w!("Arial"),
                );
                let previous = SelectObject(dc, font.into());
                let ok = TextOutW(dc, 0, 0, &label.encode_utf16().collect::<Vec<_>>());
                SelectObject(dc, previous);
                let _ = DeleteObject(font.into());
                if !ok.as_bool() {
                    return Err(pick("无法绘制海报标签。", "Could not print poster labels.").into());
                }
            }
        }
        Ok(())
    }
}

impl Session {
    pub(super) fn draw_page(&self, item: &Placement, cancel: &AtomicBool) -> Result<(), String> {
        let dc = self.dc();
        let clip = self.metrics.pixels(item.clip);
        let bounds = self.metrics.pixels(item.bounds);
        let appearance = self.target.appearance;
        let flags = FPDF_PRINTING
            | if appearance.annotations {
                FPDF_ANNOT
            } else {
                0
            };
        let saved = unsafe { SaveDC(dc) };
        if saved == 0 {
            return Err(pick("无法保存打印机状态。", "Could not save printer state.").into());
        }
        let result = (|| {
            if unsafe { IntersectClipRect(dc, clip.left, clip.top, clip.right, clip.bottom) }.0 == 0
            {
                return Err(pick("无法设置裁剪范围。", "Could not set the print clip.").into());
            }
            let _exclusive = crate::engine::worker::exclusive();
            let page = unsafe { (self.pdfium.load_page)(self.document, item.page as i32) };
            if page.is_null() {
                return Err(format!(
                    "{} {}",
                    pick("无法读取页面", "Could not load page"),
                    item.page + 1
                ));
            }
            let result =
                if appearance.image_dpi.is_some() || appearance.grayscale || appearance.save_ink {
                    self.draw_bitmap(page, item, flags, cancel)
                } else if unsafe { SaveDC(dc) } == 0 {
                    Err(pick("无法保存裁剪范围。", "Could not save the print clip.").into())
                } else {
                    // FPDF_RenderPage can pop one saved DC state. Give it the
                    // clipped state and restore our outer state by absolute ID.
                    unsafe {
                        (self.pdfium.render)(
                            dc,
                            page,
                            bounds.left,
                            bounds.top,
                            (bounds.right - bounds.left).max(1),
                            (bounds.bottom - bounds.top).max(1),
                            i32::from(item.rotate),
                            flags,
                        );
                    }
                    Ok(())
                };
            unsafe {
                (self.pdfium.close_page)(page);
            }
            result
        })();
        if !unsafe { RestoreDC(dc, saved) }.as_bool() {
            return Err(pick("无法恢复打印机状态。", "Could not restore printer state.").into());
        }
        result
    }

    /// Render bounded strips of just the visible page area. A 1000% poster
    /// must not allocate a bitmap ten times larger than the entire sheet.
    fn draw_bitmap(
        &self,
        page: Page,
        item: &Placement,
        flags: i32,
        cancel: &AtomicBool,
    ) -> Result<(), String> {
        const MAX_BYTES: usize = 16 * 1024 * 1024;
        let appearance = self.target.appearance;
        let scale = f32::from(appearance.image_dpi.unwrap_or(300).clamp(72, 600)) / 72.0;
        let page_box = item.bounds;
        let clip = item.clip;
        let x = page_box.x.max(clip.x);
        let y = page_box.y.max(clip.y);
        let width = ((page_box.right().min(clip.right()) - x) * scale)
            .round()
            .max(1.0) as i32;
        let height = ((page_box.bottom().min(clip.bottom()) - y) * scale)
            .round()
            .max(1.0) as i32;
        if width as usize > MAX_BYTES / 4 {
            return Err(pick(
                "纸张过宽，请降低图像分辨率。",
                "Paper too wide. Lower the image resolution.",
            )
            .into());
        }
        let stride = width as usize * 4;
        let rows = (MAX_BYTES / stride).min(height as usize) as i32;
        let mut pixels = vec![255; rows as usize * stride];
        let mut row = 0;
        while row < height {
            if cancel.load(Ordering::Acquire) {
                return Ok(());
            }
            let lines = rows.min(height - row);
            let bytes = &mut pixels[..stride * lines as usize];
            bytes.fill(255);
            // FPDFBitmap_BGRx = 3. PDFium borrows our buffer until Destroy.
            unsafe {
                let bitmap = (self.pdfium.bitmap_create)(
                    width,
                    lines,
                    3,
                    bytes.as_mut_ptr().cast::<c_void>(),
                    stride as i32,
                );
                if bitmap.is_null() {
                    return Err(pick("无法创建打印位图。", "Could not create print bitmap.").into());
                }
                (self.pdfium.render_bitmap)(
                    bitmap,
                    page,
                    ((page_box.x - x) * scale).round() as i32,
                    ((page_box.y - y) * scale).round() as i32 - row,
                    (page_box.width * scale).round().max(1.0) as i32,
                    (page_box.height * scale).round().max(1.0) as i32,
                    i32::from(item.rotate),
                    flags,
                );
                (self.pdfium.bitmap_destroy)(bitmap);
            }
            if appearance.grayscale || appearance.save_ink {
                for pixel in bytes.as_chunks_mut::<4>().0 {
                    let mut rgb = [pixel[2], pixel[1], pixel[0]];
                    appearance.adjust_rgb(&mut rgb);
                    pixel[..3].copy_from_slice(&[rgb[2], rgb[1], rgb[0]]);
                }
            }
            let info = BITMAPINFO {
                bmiHeader: BITMAPINFOHEADER {
                    biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
                    biWidth: width,
                    biHeight: -lines,
                    biPlanes: 1,
                    biBitCount: 32,
                    biCompression: BI_RGB.0,
                    ..Default::default()
                },
                ..Default::default()
            };
            let dst = self.metrics.pixels(Rect {
                x,
                y: y + row as f32 / scale,
                width: width as f32 / scale,
                height: lines as f32 / scale,
            });
            let written = unsafe {
                StretchDIBits(
                    self.dc(),
                    dst.left,
                    dst.top,
                    dst.right - dst.left,
                    dst.bottom - dst.top,
                    0,
                    0,
                    width,
                    lines,
                    Some(bytes.as_ptr().cast()),
                    &info,
                    DIB_RGB_COLORS,
                    SRCCOPY,
                )
            };
            if written == GDI_ERROR || written == 0 {
                return Err(pick("打印机未接收图像。", "The printer rejected the image.").into());
            }
            row += lines;
        }
        Ok(())
    }
}
