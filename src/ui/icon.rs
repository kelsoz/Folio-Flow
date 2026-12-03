//! Toolbar and sidebar icons, from the Lucide set (ISC licence).
//!
//! The icons are rasterised here, at the exact size they are shown, and
//! drawn as images. That keeps the renderer's own SVG support out of the
//! program: it reads every installed font before drawing its first icon, in
//! case one contains text, and holds up the first frame doing so.

use std::collections::HashMap;
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{LazyLock, Mutex};

use iced::advanced::image::{self, Renderer as _};
use iced::advanced::layout::{self, Layout};
use iced::advanced::renderer;
use iced::advanced::widget::{Tree, Widget};
use iced::mouse;
use iced::{Color, Element, Length, Rectangle, Size};
use resvg::{tiny_skia, usvg};

/// The side of the square the icons are drawn on, in their own units.
const ARTBOARD: f32 = 24.0;
const APP_ICON_ARTBOARD: f32 = 1024.0;
const APP_ICON_SVG: &[u8] = include_bytes!("../../assets/icon/folio-macos.svg");

macro_rules! icons {
    ($($name:ident => $file:literal),* $(,)?) => {
        #[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
        #[allow(dead_code)]
        pub enum Icon {
            $($name),*
        }

        impl Icon {
            fn source(self) -> &'static [u8] {
                match self {
                    $(Icon::$name => {
                        include_bytes!(concat!("../../assets/icons/", $file, ".svg"))
                    })*
                }
            }
        }
    };
}

icons! {
    Sidebar => "panel-left",
    Open => "folder-open",
    Pin => "pin",
    Export => "external-link",
    Settings => "settings",
    ChevronRight => "chevron-right",
    ChevronDown => "chevron-down",
    ArrowLeft => "arrow-left",
    ArrowRight => "arrow-right",
    FitWidth => "move-horizontal",
    FitPage => "move-vertical",
    Document => "file-text",
    DoublePage => "book-open",
    Close => "x",
    Search => "search",
    ChevronUp => "chevron-up",
    Organizer => "layout-grid",
    Undo => "undo-2",
    Redo => "redo-2",
    RotateLeft => "rotate-ccw",
    RotateRight => "rotate-cw",
    Crop => "crop",
    Extract => "scissors",
    CirclePlus => "circle-plus",
    Delete => "trash-2",
    Minimize => "minimize",
    Maximize => "maximize",
    Restore => "restore",
    Compress => "file-archive",
    Annotate => "pen-line",
    Select => "mouse-pointer-2",
    Scale => "scaling",
    Highlight => "highlighter",
    Freehand => "pencil",
    Rect => "square",
    Ellipse => "circle",
    Line => "line-tool",
    Arrow => "move-up-right",
    TextTool => "type",
    Bubble => "message-circle",
    Eye => "eye",
    EyeOff => "eye-off",
    MacClose => "macos-close",
    MacMinimize => "macos-minimize",
    MacMaximize => "macos-maximize",
}

/// Device pixels per logical pixel, as `f32` bits. Widgets are not told the
/// scale they are drawn at, so the application passes it on.
static SCALE: AtomicU32 = AtomicU32::new(1.0f32.to_bits());

/// Sets the scale icons are rasterised for.
pub fn set_scale_factor(scale_factor: f32) {
    if scale_factor > 0.0 {
        SCALE.store(scale_factor.to_bits(), Ordering::Relaxed);
    }
}

/// An icon at a size in device pixels, in a colour.
type Key = (Icon, u32, [u8; 4]);

/// Every icon drawn so far. There are a few dozen at most: each icon is
/// shown at one size and in a handful of colours per theme.
static RASTERS: LazyLock<Mutex<HashMap<Key, image::Handle>>> = LazyLock::new(Mutex::default);
static APP_ICON_RASTERS: LazyLock<Mutex<HashMap<u32, image::Handle>>> =
    LazyLock::new(Mutex::default);

/// Renders the full-color Folio Flow application icon rasterised at the active
/// display scale factor.
pub fn app_icon<'a, Message: 'a>(size: f32) -> Element<'a, Message> {
    Element::new(AppIconView { size })
}

fn raster_app_icon(pixels: u32) -> Option<image::Handle> {
    let mut rasters = APP_ICON_RASTERS.lock().ok()?;
    if let Some(handle) = rasters.get(&pixels) {
        return Some(handle.clone());
    }

    let tree = usvg::Tree::from_data(APP_ICON_SVG, &usvg::Options::default()).ok()?;
    let mut pixmap = tiny_skia::Pixmap::new(pixels, pixels)?;
    let scale = pixels as f32 / APP_ICON_ARTBOARD;
    resvg::render(
        &tree,
        tiny_skia::Transform::from_scale(scale, scale),
        &mut pixmap.as_mut(),
    );

    let mut rgba = Vec::with_capacity((pixels as usize) * (pixels as usize) * 4);
    for pixel in pixmap.pixels() {
        let straight = pixel.demultiply();
        rgba.extend_from_slice(&[
            straight.red(),
            straight.green(),
            straight.blue(),
            straight.alpha(),
        ]);
    }

    let handle = image::Handle::from_rgba(pixels, pixels, rgba);
    rasters.insert(pixels, handle.clone());
    Some(handle)
}

impl Icon {
    pub fn view<'a, Message: 'a>(self, size: f32, color: Color) -> Element<'a, Message> {
        Element::new(View {
            icon: self,
            size,
            color,
        })
    }

    fn raster(self, pixels: u32, color: Color) -> Option<image::Handle> {
        let key = (self, pixels, color.into_rgba8());
        let mut rasters = RASTERS.lock().ok()?;

        if let Some(handle) = rasters.get(&key) {
            return Some(handle.clone());
        }

        let handle = self.rasterise(pixels, key.2)?;

        rasters.insert(key, handle.clone());
        Some(handle)
    }

    fn rasterise(self, pixels: u32, [red, green, blue, alpha]: [u8; 4]) -> Option<image::Handle> {
        let tree = usvg::Tree::from_data(self.source(), &usvg::Options::default()).ok()?;
        let mut pixmap = tiny_skia::Pixmap::new(pixels, pixels)?;
        let scale = pixels as f32 / ARTBOARD;

        resvg::render(
            &tree,
            tiny_skia::Transform::from_scale(scale, scale),
            &mut pixmap.as_mut(),
        );

        let mut rgba = pixmap.take();

        // The artwork is a single ink, so its coverage is all that is kept.
        for pixel in rgba.as_chunks_mut::<4>().0 {
            let coverage = pixel[3] as u32;

            pixel[0] = red;
            pixel[1] = green;
            pixel[2] = blue;
            pixel[3] = (coverage * alpha as u32 / 255) as u8;
        }

        Some(image::Handle::from_rgba(pixels, pixels, rgba))
    }
}

struct View {
    icon: Icon,
    size: f32,
    color: Color,
}

impl<Message> Widget<Message, iced::Theme, iced::Renderer> for View {
    fn size(&self) -> Size<Length> {
        Size::new(Length::Fixed(self.size), Length::Fixed(self.size))
    }

    fn layout(
        &mut self,
        _tree: &mut Tree,
        _renderer: &iced::Renderer,
        _limits: &layout::Limits,
    ) -> layout::Node {
        layout::Node::new(Size::new(self.size, self.size))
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
        let scale = f32::from_bits(SCALE.load(Ordering::Relaxed));
        let pixels = (self.size * scale).ceil().max(1.0) as u32;

        if let Some(handle) = self.icon.raster(pixels, self.color) {
            let bounds = layout.bounds();

            renderer.draw_image(
                image::Image::new(handle)
                    .filter_method(image::FilterMethod::Nearest)
                    .snap(true),
                bounds,
                bounds,
            );
        }
    }
}

struct AppIconView {
    size: f32,
}

impl<Message> Widget<Message, iced::Theme, iced::Renderer> for AppIconView {
    fn size(&self) -> Size<Length> {
        Size::new(Length::Fixed(self.size), Length::Fixed(self.size))
    }

    fn layout(
        &mut self,
        _tree: &mut Tree,
        _renderer: &iced::Renderer,
        _limits: &layout::Limits,
    ) -> layout::Node {
        layout::Node::new(Size::new(self.size, self.size))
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
        let scale = f32::from_bits(SCALE.load(Ordering::Relaxed));
        let pixels = (self.size * scale).ceil().max(1.0) as u32;

        if let Some(handle) = raster_app_icon(pixels) {
            let bounds = layout.bounds();

            renderer.draw_image(
                image::Image::new(handle)
                    .filter_method(image::FilterMethod::Linear)
                    .snap(true),
                bounds,
                bounds,
            );
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ui::theme::PAPER;

    #[test]
    fn minimize_artwork_is_vertically_centered() {
        let handle = Icon::Minimize.raster(24, PAPER).expect("icon renders");
        let image::Handle::Rgba { pixels, .. } = handle else {
            panic!("expected pixels");
        };
        let rows: Vec<usize> = pixels
            .as_chunks::<4>()
            .0
            .iter()
            .enumerate()
            .filter(|(_, pixel)| pixel[3] > 0)
            .map(|(index, _)| index / 24)
            .collect();
        let center = (*rows.iter().min().unwrap() + *rows.iter().max().unwrap()) as f32 / 2.0;

        assert!((11.0..=13.0).contains(&center));
    }

    #[test]
    fn rasterises_in_the_colour_asked_for() {
        let ink = Color::from_rgb8(10, 120, 250);
        let handle = Icon::Search.raster(32, ink).expect("icon renders");

        let image::Handle::Rgba {
            width,
            height,
            pixels,
            ..
        } = &handle
        else {
            panic!("expected pixels, got {handle:?}");
        };

        assert_eq!((*width, *height), (32, 32));

        let inked: Vec<&[u8; 4]> = pixels
            .as_chunks::<4>()
            .0
            .iter()
            .filter(|pixel| pixel[3] > 0)
            .collect();

        // A magnifying glass: mostly empty, but not blank.
        assert!(
            inked.len() > 40 && inked.len() < 32 * 32 / 2,
            "{}",
            inked.len()
        );
        assert!(inked.iter().all(|pixel| pixel[..3] == [10, 120, 250]));
        assert!(inked.iter().any(|pixel| pixel[3] == 255));

        // The same icon again is the same image, not a second rendering.
        assert_eq!(
            Icon::Search.raster(32, ink).map(|again| again.id()),
            Some(handle.id())
        );
    }

    #[test]
    fn app_icon_rasterises_full_color_card_and_mark() {
        let handle = raster_app_icon(128).expect("app icon renders");
        let image::Handle::Rgba {
            width,
            height,
            pixels,
            ..
        } = &handle
        else {
            panic!("expected pixels, got {handle:?}");
        };

        assert_eq!((*width, *height), (128, 128));
        // Outer corner is transparent, interior has both ceramic white card and charcoal mark.
        assert_eq!(pixels[3], 0);
        let has_light_card = pixels
            .as_chunks::<4>()
            .0
            .iter()
            .any(|p| p[3] == 255 && p[0] > 230 && p[1] > 230 && p[2] > 230);
        let has_dark_mark = pixels
            .as_chunks::<4>()
            .0
            .iter()
            .any(|p| p[3] == 255 && p[0] < 70 && p[1] < 70 && p[2] < 80);
        assert!(has_light_card);
        assert!(has_dark_mark);
        assert_eq!(
            raster_app_icon(128).map(|again| again.id()),
            Some(handle.id())
        );
    }
}
