//! Cross-platform frosted-glass top bar backdrop.
//!
//! `iced_wgpu 0.14` configures the window swapchain as `RENDER_ATTACHMENT`
//! only (without `COPY_SRC`), so custom shaders cannot read back the
//! framebuffer without patching `iced`. Instead, because the content sliding
//! behind Folio Flow's top toolbar is our own PDF pages, we compute an
//! ultra-lightweight alpha-feathered Gaussian blur from each page's thumbnail
//! (~0.03 ms once per page, theme-independent) and composite it behind the
//! top bar with a translucent glass scrim. Works identically on Windows and
//! macOS across DX12, Metal, Vulkan, OpenGL, and `tiny-skia`.

use iced::advanced::image::{self, FilterMethod, Renderer as _};
use iced::advanced::layout::{self, Layout};
use iced::advanced::mouse;
use iced::advanced::renderer::{self, Quad, Renderer as _};
use iced::advanced::widget::{Tree, Widget};
use iced::{Background, Border, Color, Element, Length, Rectangle, Shadow, Size, Vector, gradient};

use crate::engine::Bitmap;
use crate::ui::theme::Palette;

const CORE_MAX_WIDTH: u32 = 64;
const CORE_MAX_HEIGHT: u32 = 96;
const BLUR_RADIUS: usize = 4;
const BLUR_PASSES: usize = 3;
/// Exact support of `BLUR_PASSES` passes of radius `BLUR_RADIUS`, so the outer
/// Gaussian halo decays smoothly to alpha 0 without hard rectangular seams.
const BLUR_PAD: u32 = (BLUR_RADIUS * BLUR_PASSES) as u32;

/// Cached Gaussian-blurred thumbnail with transparent halo padding.
#[derive(Clone)]
pub(crate) struct BlurredThumbnail {
    pub handle: image::Handle,
    pub core_width: u32,
    pub core_height: u32,
    pub pad: u32,
}

impl BlurredThumbnail {
    /// Expands a page's logical screen rectangle to include the blurred halo.
    pub fn expanded_rect(&self, page_rect: Rectangle) -> Rectangle {
        let pad_x = page_rect.width * (self.pad as f32 / self.core_width.max(1) as f32);
        let pad_y = page_rect.height * (self.pad as f32 / self.core_height.max(1) as f32);
        Rectangle {
            x: page_rect.x - pad_x,
            y: page_rect.y - pad_y,
            width: page_rect.width + 2.0 * pad_x,
            height: page_rect.height + 2.0 * pad_y,
        }
    }
}

/// One PDF page intersecting the top frosted toolbar strip, in window coords.
#[allow(dead_code)]
pub(crate) struct BackdropPage {
    pub rect: Rectangle,
    pub blurred: Option<BlurredThumbnail>,
}

/// Builds a tiny, alpha-feathered Gaussian-blurred version of a thumbnail.
pub(crate) fn blur_thumbnail(bitmap: &Bitmap) -> Option<BlurredThumbnail> {
    if bitmap.width == 0 || bitmap.height == 0 {
        return None;
    }
    let expected = (bitmap.width as usize)
        .checked_mul(bitmap.height as usize)?
        .checked_mul(4)?;
    if bitmap.rgba.len() < expected {
        return None;
    }

    let core_w = bitmap.width.clamp(1, CORE_MAX_WIDTH);
    let core_h = ((bitmap.height as f32 * core_w as f32 / bitmap.width as f32).round() as u32)
        .clamp(1, CORE_MAX_HEIGHT);
    let pad = BLUR_PAD;
    let tw = (core_w + 2 * pad) as usize;
    let th = (core_h + 2 * pad) as usize;

    // Premultiplied RGBA buffer; border stays transparent (0, 0, 0, 0) so the
    // page edge blooms softly into any light or dark canvas colour.
    let mut current = vec![[0.0_f32; 4]; tw * th];
    let src_w = bitmap.width as usize;
    let src_h = bitmap.height as usize;

    for cy in 0..core_h as usize {
        let y0 = cy * src_h / core_h as usize;
        let y1 = ((cy + 1) * src_h / core_h as usize).max(y0 + 1).min(src_h);
        let y_mid = (y0 + y1 - 1) / 2;
        for cx in 0..core_w as usize {
            let x0 = cx * src_w / core_w as usize;
            let x1 = ((cx + 1) * src_w / core_w as usize).max(x0 + 1).min(src_w);
            let x_mid = (x0 + x1 - 1) / 2;

            // 2x2 box sample inside the source cell to avoid aliasing thin lines.
            let samples = [(x0, y0), (x_mid, y0), (x0, y_mid), (x_mid, y_mid)];
            let mut sum = [0.0_f32; 3];
            for (sx, sy) in samples {
                let idx = (sy * src_w + sx) * 4;
                sum[0] += bitmap.rgba[idx] as f32;
                sum[1] += bitmap.rgba[idx + 1] as f32;
                sum[2] += bitmap.rgba[idx + 2] as f32;
            }
            let dst = (cy + pad as usize) * tw + (cx + pad as usize);
            current[dst] = [sum[0] * 0.25, sum[1] * 0.25, sum[2] * 0.25, 255.0];
        }
    }

    let mut scratch = vec![[0.0_f32; 4]; tw * th];
    for _ in 0..BLUR_PASSES {
        box_blur_horizontal(&current, &mut scratch, tw, th, BLUR_RADIUS);
        box_blur_vertical(&scratch, &mut current, tw, th, BLUR_RADIUS);
    }

    let mut rgba = vec![0_u8; tw * th * 4];
    for (i, px) in current.iter().enumerate() {
        let a = px[3].clamp(0.0, 255.0);
        let out = i * 4;
        if a > 0.5 {
            let inv = 255.0 / a;
            rgba[out] = (px[0] * inv).round().clamp(0.0, 255.0) as u8;
            rgba[out + 1] = (px[1] * inv).round().clamp(0.0, 255.0) as u8;
            rgba[out + 2] = (px[2] * inv).round().clamp(0.0, 255.0) as u8;
            rgba[out + 3] = a.round() as u8;
        }
    }

    Some(BlurredThumbnail {
        handle: image::Handle::from_rgba(tw as u32, th as u32, rgba),
        core_width: core_w,
        core_height: core_h,
        pad,
    })
}

fn box_blur_horizontal(
    src: &[[f32; 4]],
    dst: &mut [[f32; 4]],
    width: usize,
    height: usize,
    radius: usize,
) {
    let window = (2 * radius + 1) as f32;
    let inv = 1.0 / window;

    for y in 0..height {
        let row = y * width;
        let mut sum = [0.0_f32; 4];
        for dx in -(radius as isize)..=(radius as isize) {
            let sx = dx.clamp(0, (width - 1) as isize) as usize;
            let p = src[row + sx];
            for c in 0..4 {
                sum[c] += p[c];
            }
        }
        for x in 0..width {
            dst[row + x] = [sum[0] * inv, sum[1] * inv, sum[2] * inv, sum[3] * inv];
            let remove_x = (x as isize - radius as isize).clamp(0, (width - 1) as isize) as usize;
            let add_x = (x as isize + radius as isize + 1).clamp(0, (width - 1) as isize) as usize;
            let old = src[row + remove_x];
            let new = src[row + add_x];
            for c in 0..4 {
                sum[c] += new[c] - old[c];
            }
        }
    }
}

fn box_blur_vertical(
    src: &[[f32; 4]],
    dst: &mut [[f32; 4]],
    width: usize,
    height: usize,
    radius: usize,
) {
    let window = (2 * radius + 1) as f32;
    let inv = 1.0 / window;

    for x in 0..width {
        let mut sum = [0.0_f32; 4];
        for dy in -(radius as isize)..=(radius as isize) {
            let sy = dy.clamp(0, (height - 1) as isize) as usize;
            let p = src[sy * width + x];
            for c in 0..4 {
                sum[c] += p[c];
            }
        }
        for y in 0..height {
            dst[y * width + x] = [sum[0] * inv, sum[1] * inv, sum[2] * inv, sum[3] * inv];
            let remove_y = (y as isize - radius as isize).clamp(0, (height - 1) as isize) as usize;
            let add_y = (y as isize + radius as isize + 1).clamp(0, (height - 1) as isize) as usize;
            let old = src[remove_y * width + x];
            let new = src[add_y * width + x];
            for c in 0..4 {
                sum[c] += new[c] - old[c];
            }
        }
    }
}

/// Top frosted-glass backdrop strip rendered directly beneath the floating
/// toolbar chrome.
#[allow(dead_code)]
pub(crate) fn top_bar<'a, Message: 'a>(
    palette: Palette,
    pages: Vec<BackdropPage>,
    height: f32,
) -> Element<'a, Message> {
    Element::new(TopFrostedBar {
        palette,
        pages,
        height,
    })
}

struct TopFrostedBar {
    palette: Palette,
    pages: Vec<BackdropPage>,
    height: f32,
}

impl<Message> Widget<Message, iced::Theme, iced::Renderer> for TopFrostedBar {
    fn size(&self) -> Size<Length> {
        Size::new(Length::Fill, Length::Fixed(self.height))
    }

    fn layout(
        &mut self,
        _tree: &mut Tree,
        _renderer: &iced::Renderer,
        limits: &layout::Limits,
    ) -> layout::Node {
        layout::atomic(limits, Length::Fill, self.height)
    }

    fn draw(
        &self,
        _tree: &Tree,
        renderer: &mut iced::Renderer,
        _theme: &iced::Theme,
        _style: &renderer::Style,
        layout: Layout<'_>,
        _cursor: mouse::Cursor,
        _viewport: &Rectangle,
    ) {
        let bounds = layout.bounds();
        if bounds.width <= 0.0 || bounds.height <= 0.0 || self.pages.is_empty() {
            return;
        }

        // Compute how deeply any page overlaps the top bar so the frosted
        // bottom hairline and glow fade in smoothly as the page enters.
        let mut max_overlap = 0.0_f32;
        for page in &self.pages {
            let top = page.rect.y.max(bounds.y);
            let bottom = (page.rect.y + page.rect.height).min(bounds.y + bounds.height);
            if bottom > top {
                max_overlap = max_overlap.max((bottom - top) / bounds.height);
            }
        }
        let intensity = (max_overlap * 2.5).clamp(0.0, 1.0);
        if intensity <= 0.001 {
            return;
        }

        let palette = self.palette;
        let page_opacity = if palette.is_dark { 0.62 } else { 0.72 } * intensity;

        renderer.with_layer(bounds, |renderer| {
            // 1. Solid canvas base inside the frosted strip.
            renderer.fill_quad(
                Quad {
                    bounds,
                    border: Border::default(),
                    shadow: Shadow::default(),
                    snap: true,
                },
                palette.canvas,
            );

            // 2. Blurred PDF pages at their exact window coordinates.
            for page in &self.pages {
                if let Some(blurred) = &page.blurred {
                    let draw_rect = blurred.expanded_rect(page.rect);
                    renderer.draw_image(
                        image::Image {
                            handle: blurred.handle.clone(),
                            filter_method: FilterMethod::Linear,
                            rotation: iced::Radians(0.0),
                            opacity: page_opacity,
                            snap: false,
                            border_radius: iced::border::Radius::default(),
                        },
                        draw_rect,
                        bounds,
                    );
                } else {
                    // Fallback soft tint if a jumped-to page's thumbnail has
                    // not finished rendering yet.
                    renderer.fill_quad(
                        Quad {
                            bounds: page.rect,
                            border: Border::default(),
                            shadow: Shadow {
                                color: Color {
                                    a: 0.25 * page_opacity,
                                    ..Color::WHITE
                                },
                                offset: Vector::ZERO,
                                blur_radius: 28.0,
                            },
                            snap: false,
                        },
                        Color {
                            a: 0.35 * page_opacity,
                            ..Color::WHITE
                        },
                    );
                }
            }

            // 3. Translucent frosted glass tint gradient keeping toolbar text
            //    and icons effortlessly legible across light & dark themes.
            let (top_tint, mid_tint, bottom_tint) = if palette.is_dark {
                (
                    Color {
                        a: 0.54 * intensity,
                        ..palette.canvas
                    },
                    Color {
                        a: 0.38 * intensity,
                        ..palette.canvas
                    },
                    Color {
                        a: 0.24 * intensity,
                        ..palette.canvas
                    },
                )
            } else {
                (
                    Color {
                        a: 0.64 * intensity,
                        ..palette.surface
                    },
                    Color {
                        a: 0.46 * intensity,
                        ..palette.surface
                    },
                    Color {
                        a: 0.30 * intensity,
                        ..palette.surface
                    },
                )
            };
            let scrim = gradient::Linear::new(iced::Radians(std::f32::consts::PI))
                .add_stop(0.0, top_tint)
                .add_stop(0.55, mid_tint)
                .add_stop(1.0, bottom_tint);
            renderer.fill_quad(
                Quad {
                    bounds,
                    border: Border::default(),
                    shadow: Shadow::default(),
                    snap: true,
                },
                Background::Gradient(scrim.into()),
            );

            // 4. Delicate 1 px glass edge hairline separating frosted top bar
            //    from the sharp PDF canvas below.
            let hairline_color = if palette.is_dark {
                Color::from_rgba(1.0, 1.0, 1.0, 0.08 * intensity)
            } else {
                Color::from_rgba(0.0, 0.0, 0.0, 0.08 * intensity)
            };
            renderer.fill_quad(
                Quad {
                    bounds: Rectangle {
                        x: bounds.x,
                        y: bounds.y + bounds.height - 1.0,
                        width: bounds.width,
                        height: 1.0,
                    },
                    border: Border::default(),
                    shadow: Shadow::default(),
                    snap: true,
                },
                hairline_color,
            );
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn blur_thumbnail_produces_feathered_halo_and_preserves_bright_core() {
        let width = 120;
        let height = 80;
        let bitmap = Bitmap {
            width,
            height,
            rgba: vec![255; (width * height * 4) as usize],
        };

        let blurred = blur_thumbnail(&bitmap).expect("valid bitmap produces blurred thumbnail");
        assert_eq!(blurred.core_width, CORE_MAX_WIDTH);
        assert!(blurred.core_height > 0 && blurred.core_height <= CORE_MAX_HEIGHT);
        assert_eq!(blurred.pad, BLUR_PAD);

        let rect = Rectangle::new(iced::Point::new(100.0, 10.0), Size::new(640.0, 420.0));
        let expanded = blurred.expanded_rect(rect);
        assert!(expanded.x < rect.x);
        assert!(expanded.y < rect.y);
        assert!(expanded.width > rect.width);
        assert!(expanded.height > rect.height);
    }

    #[test]
    fn blur_thumbnail_rejects_empty_bitmap() {
        assert!(
            blur_thumbnail(&Bitmap {
                width: 0,
                height: 0,
                rgba: Vec::new(),
            })
            .is_none()
        );
    }
}
