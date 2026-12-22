use crate::core::{Color, Rectangle, Size};
use crate::graphics::compositor::{self, Information};
use crate::graphics::damage;
use crate::graphics::error::{self, Error};
use crate::graphics::{self, Shell, Viewport};
use crate::{Layer, Renderer, Settings};

use std::collections::VecDeque;
use std::num::NonZeroU32;

pub struct Compositor {
    context: softbuffer::Context<Box<dyn compositor::Display>>,
    settings: Settings,
}

pub struct Surface {
    window: softbuffer::Surface<
        Box<dyn compositor::Display>,
        Box<dyn compositor::Window>,
    >,
    clip_mask: tiny_skia::Mask,
    first_draw: bool,
    layer_stack: VecDeque<Vec<Layer>>,
    background_color: Color,
    max_age: u8,
}

impl crate::graphics::Compositor for Compositor {
    type Renderer = Renderer;
    type Surface = Surface;

    async fn with_backend(
        settings: graphics::Settings,
        display: impl compositor::Display,
        _compatible_window: impl compositor::Window,
        _shell: Shell,
        backend: Option<&str>,
    ) -> Result<Self, Error> {
        match backend {
            None | Some("tiny-skia") | Some("tiny_skia") => {
                try_new(settings.into(), display)
            }
            Some(backend) => Err(Error::GraphicsAdapterNotFound {
                backend: "tiny-skia",
                reason: error::Reason::DidNotMatch {
                    preferred_backend: backend.to_owned(),
                },
            }),
        }
    }

    fn create_renderer(&self) -> Self::Renderer {
        Renderer::new(
            self.settings.default_font,
            self.settings.default_text_size,
        )
    }

    fn create_surface<W: compositor::Window + Clone>(
        &mut self,
        window: W,
        width: u32,
        height: u32,
    ) -> Self::Surface {
        self.try_create_surface(window, width, height).expect("Create surface")
    }

    fn try_create_surface<W: compositor::Window + Clone>(
        &mut self,
        window: W,
        width: u32,
        height: u32,
    ) -> Result<Self::Surface, String> {
        let window = softbuffer::Surface::new(
            &self.context,
            Box::new(window.clone()) as _,
        )
        .map_err(|error| error.to_string())?;

        let mut surface = Surface {
            window,
            clip_mask: tiny_skia::Mask::new(1, 1).ok_or("Create clip mask")?,
            first_draw: cfg!(windows),
            layer_stack: VecDeque::new(),
            background_color: Color::BLACK,
            max_age: 0,
        };

        if width > 0 && height > 0 {
            surface.window.resize(
                NonZeroU32::new(width).ok_or("Zero surface width")?,
                NonZeroU32::new(height).ok_or("Zero surface height")?,
            ).map_err(|error| error.to_string())?;
            surface.clip_mask = tiny_skia::Mask::new(width, height)
                .ok_or("Resize clip mask")?;
        }

        Ok(surface)
    }

    fn configure_surface(
        &mut self,
        surface: &mut Self::Surface,
        width: u32,
        height: u32,
    ) {
        surface
            .window
            .resize(
                NonZeroU32::new(width).expect("Non-zero width"),
                NonZeroU32::new(height).expect("Non-zero height"),
            )
            .expect("Resize surface");

        surface.clip_mask =
            tiny_skia::Mask::new(width, height).expect("Create clip mask");
        surface.layer_stack.clear();
    }

    fn information(&self) -> Information {
        Information {
            adapter: String::from("CPU"),
            backend: String::from("tiny-skia"),
        }
    }

    fn present(
        &mut self,
        renderer: &mut Self::Renderer,
        surface: &mut Self::Surface,
        viewport: &Viewport,
        background_color: Color,
        on_pre_present: impl FnOnce(),
    ) -> Result<(), compositor::SurfaceError> {
        present(
            renderer,
            surface,
            viewport,
            background_color,
            on_pre_present,
        )
    }

    fn screenshot(
        &mut self,
        renderer: &mut Self::Renderer,
        viewport: &Viewport,
        background_color: Color,
    ) -> Vec<u8> {
        screenshot(renderer, viewport, background_color)
    }
}

pub fn new(
    settings: Settings,
    display: impl compositor::Display,
) -> Compositor {
    try_new(settings, display).expect("Create softbuffer context")
}

// Backend selection must be able to try the next renderer on failure.
fn try_new(
    settings: Settings,
    display: impl compositor::Display,
) -> Result<Compositor, Error> {
    let context =
        softbuffer::Context::new(Box::new(display) as _).map_err(|error| {
            Error::GraphicsAdapterNotFound {
                backend: "tiny-skia",
                reason: error::Reason::RequestFailed(error.to_string()),
            }
        })?;

    Ok(Compositor { context, settings })
}

// Scrolling can leave overlapping groups. Each group triggers a complete
// layer traversal. Coalesce costly redraws only if their bounding rectangle
// costs no more pixels, leaving small or widely separated updates alone.
fn merge_large_damage(damage: &mut Vec<Rectangle>, viewport: Rectangle) {
    if damage.len() < 2 {
        return;
    }
    let area: f32 = damage.iter().map(Rectangle::area).sum();
    if area < viewport.area() * 0.5 {
        return;
    }
    let combined = damage[1..]
        .iter()
        .fold(damage[0], |bounds, region| bounds.union(region));
    if combined.area() <= area {
        damage[0] = combined;
        damage.truncate(1);
    }
}

pub fn present(
    renderer: &mut Renderer,
    surface: &mut Surface,
    viewport: &Viewport,
    background_color: Color,
    on_pre_present: impl FnOnce(),
) -> Result<(), compositor::SurfaceError> {
    let physical_size = viewport.physical_size();

    let mut buffer = surface
        .window
        .buffer_mut()
        .map_err(|_| compositor::SurfaceError::Lost)?;

    let last_layers = {
        let age = buffer.age();

        surface.max_age = surface.max_age.max(age);
        surface.layer_stack.truncate(surface.max_age as usize);

        if age > 0 {
            surface.layer_stack.get(age as usize - 1)
        } else {
            None
        }
    };

    let damage = last_layers
        .and_then(|last_layers| {
            (surface.background_color == background_color).then(|| {
                damage::diff(
                    last_layers,
                    renderer.layers(),
                    |layer| vec![layer.bounds],
                    Layer::damage,
                )
            })
        })
        .unwrap_or_else(|| vec![Rectangle::with_size(viewport.logical_size())]);

    if damage.is_empty() {
        if let Some(last_layers) = last_layers {
            surface.layer_stack.push_front(last_layers.clone());
        }
    } else {
        surface.layer_stack.push_front(renderer.layers().to_vec());
        surface.background_color = background_color;

        let bounds = Rectangle::with_size(viewport.logical_size());
        let mut damage = damage::group(damage, bounds);
        merge_large_damage(&mut damage, bounds);

        let mut pixels = tiny_skia::PixmapMut::from_bytes(
            bytemuck::cast_slice_mut(&mut buffer),
            physical_size.width,
            physical_size.height,
        )
        .expect("Create pixel map");

        // Only the initial native frame owns a guaranteed zero-filled mask.
        // Don't re-arm on resize, buffer age changes or a GPU handoff.
        let clip = if std::mem::take(&mut surface.first_draw) {
            crate::engine::ClipMask::first_frame(&mut surface.clip_mask)
        } else {
            crate::engine::ClipMask::new(&mut surface.clip_mask)
        };
        renderer.draw_with_mask(
            &mut pixels,
            clip,
            viewport,
            &damage,
            background_color,
        );
    }

    on_pre_present();
    buffer.present().map_err(|_| compositor::SurfaceError::Lost)
}

pub fn screenshot(
    renderer: &mut Renderer,
    viewport: &Viewport,
    background_color: Color,
) -> Vec<u8> {
    let size = viewport.physical_size();

    let mut offscreen_buffer: Vec<u32> =
        vec![0; size.width as usize * size.height as usize];

    let mut clip_mask = tiny_skia::Mask::new(size.width, size.height)
        .expect("Create clip mask");

    renderer.draw(
        &mut tiny_skia::PixmapMut::from_bytes(
            bytemuck::cast_slice_mut(&mut offscreen_buffer),
            size.width,
            size.height,
        )
        .expect("Create offscreen pixel map"),
        &mut clip_mask,
        viewport,
        &[Rectangle::with_size(Size::new(
            size.width as f32,
            size.height as f32,
        ))],
        background_color,
    );

    offscreen_buffer.iter().fold(
        Vec::with_capacity(offscreen_buffer.len() * 4),
        |mut acc, pixel| {
            const A_MASK: u32 = 0xFF_00_00_00;
            const R_MASK: u32 = 0x00_FF_00_00;
            const G_MASK: u32 = 0x00_00_FF_00;
            const B_MASK: u32 = 0x00_00_00_FF;

            let a = ((A_MASK & pixel) >> 24) as u8;
            let r = ((R_MASK & pixel) >> 16) as u8;
            let g = ((G_MASK & pixel) >> 8) as u8;
            let b = (B_MASK & pixel) as u8;

            acc.extend([r, g, b, a]);
            acc
        },
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_large_overlapping_damage_is_coalesced() {
        let viewport = Rectangle::with_size(Size::new(100.0, 100.0));
        let strip = |x, width| Rectangle {
            x,
            width,
            ..viewport
        };
        let mut large = vec![strip(5.0, 60.0), strip(30.0, 60.0)];
        merge_large_damage(&mut large, viewport);
        assert_eq!(large, [strip(5.0, 85.0)]);

        for mut damage in [
            vec![strip(0.0, 10.0), strip(5.0, 10.0)],
            vec![strip(0.0, 30.0), strip(70.0, 30.0)],
        ] {
            let original = damage.clone();
            merge_large_damage(&mut damage, viewport);
            assert_eq!(damage, original);
        }
    }
}
