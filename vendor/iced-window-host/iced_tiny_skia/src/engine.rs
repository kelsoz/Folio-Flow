use crate::Primitive;
use crate::core::renderer::Quad;
use crate::core::{
    Background, Color, Gradient, Rectangle, Shadow, Size, Transformation,
    Vector,
};
use crate::graphics::{Image, Text};
use crate::text;

#[derive(Debug)]
pub struct Engine {
    text_pipeline: text::Pipeline,

    #[cfg(feature = "image")]
    pub(crate) raster_pipeline: crate::raster::Pipeline,
    #[cfg(feature = "svg")]
    pub(crate) vector_pipeline: crate::vector::Pipeline,
}

impl Engine {
    pub fn new() -> Self {
        Self {
            text_pipeline: text::Pipeline::new(),
            #[cfg(feature = "image")]
            raster_pipeline: crate::raster::Pipeline::new(),
            #[cfg(feature = "svg")]
            vector_pipeline: crate::vector::Pipeline::new(),
        }
    }

    pub fn draw_quad(
        &mut self,
        quad: &Quad,
        background: &Background,
        transformation: Transformation,
        pixels: &mut tiny_skia::PixmapMut<'_>,
        clip_mask: &mut ClipMask<'_>,
        clip_bounds: Rectangle,
    ) {
        // A non-finite or negative-size quad has nothing to draw, and
        // tiny-skia refuses to build a path for one.
        let bounds = quad.bounds;
        debug_assert!(
            bounds.x.is_finite()
                && bounds.y.is_finite()
                && bounds.width.is_finite()
                && bounds.height.is_finite()
                && bounds.width >= 0.0
                && bounds.height >= 0.0,
            "invalid quad bounds {bounds:?}"
        );
        if !(bounds.x.is_finite()
            && bounds.y.is_finite()
            && bounds.width.is_finite()
            && bounds.height.is_finite())
            || bounds.width < 0.0
            || bounds.height < 0.0
        {
            return;
        }

        let physical_bounds = quad.bounds * transformation;

        let visible = clip_bounds.intersects(&physical_bounds);
        if !visible && quad.shadow.color.a <= 0.0 {
            return;
        }

        // Make sure the border radius is not larger than the bounds
        let border_width = quad
            .border
            .width
            .min(quad.bounds.width / 2.0)
            .min(quad.bounds.height / 2.0);

        let mut fill_border_radius = <[f32; 4]>::from(quad.border.radius);

        for radius in &mut fill_border_radius {
            *radius = (*radius)
                .min(quad.bounds.width / 2.0)
                .min(quad.bounds.height / 2.0);
        }

        if quad.shadow.color.a > 0.0 {
            draw_shadow(
                pixels,
                physical_bounds,
                clip_bounds,
                fill_border_radius,
                matches!(background, Background::Color(color) if color.a == 1.0),
                quad.shadow,
                transformation.scale_factor(),
            );
        }

        if !visible {
            return;
        }
        // A page usually extends past the document viewport. Don't turn
        // its solid white paper into a full-size per-pixel masked blend.
        if border_width == 0.0
            && fill_border_radius == [0.0; 4]
            && let Background::Color(color) = background
        {
            if color.a == 0.0 {
                return;
            }
            if color.a == 1.0 {
                let physical_bounds = if clip_mask.first_frame && quad.snap {
                    snapped_paper_bounds(physical_bounds)
                } else {
                    physical_bounds
                };
                fill_paper(pixels, physical_bounds, clip_bounds, *color);
                return;
            }
        }
        let clip_mask = clip_mask.for_draw(physical_bounds, clip_bounds);
        let transform = into_transform(transformation);
        let Some(path) = rounded_rectangle(quad.bounds, fill_border_radius)
        else {
            return;
        };

        pixels.fill_path(
            &path,
            &tiny_skia::Paint {
                shader: match background {
                    Background::Color(color) => {
                        tiny_skia::Shader::SolidColor(into_color(*color))
                    }
                    Background::Gradient(Gradient::Linear(linear)) => {
                        let (start, end) =
                            linear.angle.to_distance(&quad.bounds);

                        let stops: Vec<tiny_skia::GradientStop> = linear
                            .stops
                            .into_iter()
                            .flatten()
                            .map(|stop| {
                                tiny_skia::GradientStop::new(
                                    stop.offset,
                                    bgra_color(
                                        stop.color.b,
                                        stop.color.g,
                                        stop.color.r,
                                        stop.color.a,
                                    ),
                                )
                            })
                            .collect();

                        let fallback = linear
                            .stops
                            .into_iter()
                            .flatten()
                            .last()
                            .map_or(tiny_skia::Color::TRANSPARENT, |stop| {
                                into_color(stop.color)
                            });

                        // A degenerate (non-finite) gradient line paints
                        // its last color rather than aborting.
                        tiny_skia::LinearGradient::new(
                            tiny_skia::Point {
                                x: start.x,
                                y: start.y,
                            },
                            tiny_skia::Point { x: end.x, y: end.y },
                            if stops.is_empty() {
                                vec![tiny_skia::GradientStop::new(
                                    0.0,
                                    tiny_skia::Color::BLACK,
                                )]
                            } else {
                                stops
                            },
                            tiny_skia::SpreadMode::Pad,
                            tiny_skia::Transform::identity(),
                        )
                        .unwrap_or(tiny_skia::Shader::SolidColor(fallback))
                    }
                },
                anti_alias: true,
                ..tiny_skia::Paint::default()
            },
            tiny_skia::FillRule::EvenOdd,
            transform,
            clip_mask,
        );

        if border_width > 0.0 {
            // Border path is offset by half the border width
            let border_bounds = Rectangle {
                x: quad.bounds.x + border_width / 2.0,
                y: quad.bounds.y + border_width / 2.0,
                width: quad.bounds.width - border_width,
                height: quad.bounds.height - border_width,
            };

            // Make sure the border radius is correct
            let mut border_radius = <[f32; 4]>::from(quad.border.radius);
            let mut is_simple_border = true;

            for radius in &mut border_radius {
                *radius = if *radius == 0.0 {
                    // Path should handle this fine
                    0.0
                } else if *radius > border_width / 2.0 {
                    *radius - border_width / 2.0
                } else {
                    is_simple_border = false;
                    0.0
                }
                .min(border_bounds.width / 2.0)
                .min(border_bounds.height / 2.0);
            }

            // Stroking a path works well in this case
            if is_simple_border {
                let Some(border_path) =
                    rounded_rectangle(border_bounds, border_radius)
                else {
                    return;
                };

                pixels.stroke_path(
                    &border_path,
                    &tiny_skia::Paint {
                        shader: tiny_skia::Shader::SolidColor(into_color(
                            quad.border.color,
                        )),
                        anti_alias: true,
                        ..tiny_skia::Paint::default()
                    },
                    &tiny_skia::Stroke {
                        width: border_width,
                        ..tiny_skia::Stroke::default()
                    },
                    transform,
                    clip_mask,
                );
            } else {
                // Draw corners that have too small border radii as having no border radius,
                // but mask them with the rounded rectangle with the correct border radius.
                // Under a pixel wide or tall there is no room for a
                // temporary pixmap (tiny-skia returns none for zero size).
                let (Some(mut temp_pixmap), Some(mut quad_mask)) = (
                    tiny_skia::Pixmap::new(
                        quad.bounds.width as u32,
                        quad.bounds.height as u32,
                    ),
                    tiny_skia::Mask::new(
                        quad.bounds.width as u32,
                        quad.bounds.height as u32,
                    ),
                ) else {
                    return;
                };

                let zero_bounds = Rectangle {
                    x: 0.0,
                    y: 0.0,
                    width: quad.bounds.width,
                    height: quad.bounds.height,
                };
                let Some(path) =
                    rounded_rectangle(zero_bounds, fill_border_radius)
                else {
                    return;
                };

                quad_mask.fill_path(
                    &path,
                    tiny_skia::FillRule::EvenOdd,
                    true,
                    transform,
                );
                let path_bounds = Rectangle {
                    x: border_width / 2.0,
                    y: border_width / 2.0,
                    width: quad.bounds.width - border_width,
                    height: quad.bounds.height - border_width,
                };

                let Some(border_radius_path) =
                    rounded_rectangle(path_bounds, border_radius)
                else {
                    return;
                };

                temp_pixmap.stroke_path(
                    &border_radius_path,
                    &tiny_skia::Paint {
                        shader: tiny_skia::Shader::SolidColor(into_color(
                            quad.border.color,
                        )),
                        anti_alias: true,
                        ..tiny_skia::Paint::default()
                    },
                    &tiny_skia::Stroke {
                        width: border_width,
                        ..tiny_skia::Stroke::default()
                    },
                    transform,
                    Some(&quad_mask),
                );

                pixels.draw_pixmap(
                    quad.bounds.x as i32,
                    quad.bounds.y as i32,
                    temp_pixmap.as_ref(),
                    &tiny_skia::PixmapPaint::default(),
                    transform,
                    clip_mask,
                );
            }
        }
    }

    pub fn draw_text(
        &mut self,
        text: &Text,
        transformation: Transformation,
        pixels: &mut tiny_skia::PixmapMut<'_>,
        clip_mask: &mut ClipMask<'_>,
        clip_bounds: Rectangle,
    ) {
        match text {
            Text::Paragraph {
                paragraph,
                position,
                color,
                clip_bounds: local_clip_bounds,
                transformation: local_transformation,
            } => {
                let transformation = transformation * *local_transformation;
                let Some(clip_bounds) = clip_bounds
                    .intersection(&(*local_clip_bounds * transformation))
                else {
                    return;
                };

                let physical_bounds =
                    Rectangle::new(*position, paragraph.min_bounds)
                        * transformation;

                if !clip_bounds.intersects(&physical_bounds) {
                    return;
                }

                let clip_mask =
                    clip_mask.for_draw(physical_bounds, clip_bounds);

                self.text_pipeline.draw_paragraph(
                    paragraph,
                    *position,
                    *color,
                    pixels,
                    clip_mask,
                    transformation,
                );
            }
            Text::Editor {
                editor,
                position,
                color,
                clip_bounds: local_clip_bounds,
                transformation: local_transformation,
            } => {
                let transformation = transformation * *local_transformation;
                let Some(clip_bounds) = clip_bounds
                    .intersection(&(*local_clip_bounds * transformation))
                else {
                    return;
                };

                let physical_bounds =
                    Rectangle::new(*position, editor.bounds) * transformation;

                if !clip_bounds.intersects(&physical_bounds) {
                    return;
                }

                let clip_mask =
                    clip_mask.for_draw(physical_bounds, clip_bounds);

                self.text_pipeline.draw_editor(
                    editor,
                    *position,
                    *color,
                    pixels,
                    clip_mask,
                    transformation,
                );
            }
            Text::Cached {
                content,
                bounds,
                color,
                size,
                line_height,
                font,
                align_x,
                align_y,
                shaping,
                clip_bounds: local_clip_bounds,
            } => {
                let physical_bounds = *local_clip_bounds * transformation;

                if !clip_bounds.intersects(&physical_bounds) {
                    return;
                }

                let clip_mask =
                    clip_mask.for_draw(physical_bounds, clip_bounds);

                self.text_pipeline.draw_cached(
                    content,
                    *bounds,
                    *color,
                    *size,
                    *line_height,
                    *font,
                    *align_x,
                    *align_y,
                    *shaping,
                    pixels,
                    clip_mask,
                    transformation,
                );
            }
            Text::Raw {
                raw,
                transformation: local_transformation,
            } => {
                let Some(buffer) = raw.buffer.upgrade() else {
                    return;
                };

                let transformation = transformation * *local_transformation;
                let (width, height) = buffer.size();

                let physical_bounds = Rectangle::new(
                    raw.position,
                    Size::new(
                        width.unwrap_or(clip_bounds.width),
                        height.unwrap_or(clip_bounds.height),
                    ),
                ) * transformation;

                if !clip_bounds.intersects(&physical_bounds) {
                    return;
                }

                let clip_mask =
                    clip_mask.for_draw(physical_bounds, clip_bounds);

                self.text_pipeline.draw_raw(
                    &buffer,
                    raw.position,
                    raw.color,
                    pixels,
                    clip_mask,
                    transformation,
                );
            }
        }
    }

    pub fn draw_primitive(
        &mut self,
        primitive: &Primitive,
        transformation: Transformation,
        pixels: &mut tiny_skia::PixmapMut<'_>,
        clip_mask: &mut ClipMask<'_>,
        clip_bounds: Rectangle,
    ) {
        match primitive {
            Primitive::Fill { path, paint, rule } => {
                let physical_bounds = {
                    let bounds = path.bounds();

                    Rectangle {
                        x: bounds.x(),
                        y: bounds.y(),
                        width: bounds.width(),
                        height: bounds.height(),
                    } * transformation
                };

                if !clip_bounds.intersects(&physical_bounds) {
                    return;
                }

                let clip_mask =
                    clip_mask.for_draw(physical_bounds, clip_bounds);

                pixels.fill_path(
                    path,
                    paint,
                    *rule,
                    into_transform(transformation),
                    clip_mask,
                );
            }
            Primitive::Stroke {
                path,
                paint,
                stroke,
            } => {
                let physical_bounds = {
                    let bounds = path.bounds();

                    Rectangle {
                        x: bounds.x() - stroke.width / 2.0,
                        y: bounds.y() - stroke.width / 2.0,
                        width: bounds.width() + stroke.width,
                        height: bounds.height() + stroke.width,
                    } * transformation
                };

                if !clip_bounds.intersects(&physical_bounds) {
                    return;
                }

                let clip_mask =
                    clip_mask.for_draw(physical_bounds, clip_bounds);

                pixels.stroke_path(
                    path,
                    paint,
                    stroke,
                    into_transform(transformation),
                    clip_mask,
                );
            }
        }
    }

    pub fn draw_image(
        &mut self,
        image: &Image,
        _transformation: Transformation,
        _pixels: &mut tiny_skia::PixmapMut<'_>,
        _clip_mask: &mut ClipMask<'_>,
        _clip_bounds: Rectangle,
    ) {
        match image {
            #[cfg(feature = "image")]
            Image::Raster {
                image,
                bounds,
                clip_bounds,
            } => {
                // Canvas images carry the frame's own clip in addition to
                // the layer clip. Overscanned thumbnails must stay inside it.
                let Some(_clip_bounds) = _clip_bounds
                    .intersection(&(*clip_bounds * _transformation))
                else {
                    return;
                };
                let physical_bounds = *bounds * _transformation;

                if !_clip_bounds.intersects(&physical_bounds) {
                    return;
                }

                let clip_mask =
                    _clip_mask.for_draw(physical_bounds, _clip_bounds);

                let center = physical_bounds.center();
                let radians = f32::from(image.rotation);

                let transform = into_transform(_transformation).post_rotate_at(
                    radians.to_degrees(),
                    center.x,
                    center.y,
                );

                self.raster_pipeline.draw(
                    image,
                    *bounds,
                    _pixels,
                    transform,
                    clip_mask,
                    _clip_bounds,
                );
            }
            #[cfg(feature = "svg")]
            Image::Vector {
                svg,
                bounds,
                clip_bounds,
            } => {
                let Some(_clip_bounds) = _clip_bounds
                    .intersection(&(*clip_bounds * _transformation))
                else {
                    return;
                };
                let physical_bounds = *bounds * _transformation;

                if !_clip_bounds.intersects(&physical_bounds) {
                    return;
                }

                let clip_mask =
                    _clip_mask.for_draw(physical_bounds, _clip_bounds);

                let center = physical_bounds.center();
                let radians = f32::from(svg.rotation);

                let transform = into_transform(_transformation).post_rotate_at(
                    radians.to_degrees(),
                    center.x,
                    center.y,
                );

                self.vector_pipeline.draw(
                    &svg.handle,
                    svg.color,
                    *bounds,
                    svg.opacity,
                    _pixels,
                    transform,
                    clip_mask,
                );
            }
            #[cfg(not(feature = "image"))]
            Image::Raster { .. } => {
                log::warn!(
                    "Unsupported primitive in `iced_tiny_skia`: {image:?}",
                );
            }
            #[cfg(not(feature = "svg"))]
            Image::Vector { .. } => {
                log::warn!(
                    "Unsupported primitive in `iced_tiny_skia`: {image:?}",
                );
            }
        }
    }

    pub fn trim(&mut self) {
        self.text_pipeline.trim_cache();

        #[cfg(feature = "image")]
        self.raster_pipeline.trim_cache();

        #[cfg(feature = "svg")]
        self.vector_pipeline.trim_cache();
    }
}

pub fn into_color(color: Color) -> tiny_skia::Color {
    bgra_color(color.b, color.g, color.r, color.a)
}

/// Builds a tiny-skia color from channels already in its (swapped) order.
/// Out-of-range or non-finite channels are clamped instead of rejected: a
/// computed opacity of 170% once aborted the whole program here.
pub fn bgra_color(b: f32, g: f32, r: f32, a: f32) -> tiny_skia::Color {
    // Tests and debug builds still stop here, to find the UI code at fault.
    debug_assert!(
        [b, g, r, a].iter().all(|channel| (0.0..=1.0).contains(channel)),
        "color channel out of range (rgba {r}, {g}, {b}, {a})"
    );

    fn unit(value: f32) -> f32 {
        if value.is_finite() {
            value.clamp(0.0, 1.0)
        } else {
            0.0
        }
    }

    tiny_skia::Color::from_rgba(unit(b), unit(g), unit(r), unit(a))
        .unwrap_or(tiny_skia::Color::TRANSPARENT)
}

fn into_transform(transformation: Transformation) -> tiny_skia::Transform {
    let translation = transformation.translation();

    tiny_skia::Transform {
        sx: transformation.scale_factor(),
        kx: 0.0,
        ky: 0.0,
        sy: transformation.scale_factor(),
        tx: translation.x,
        ty: translation.y,
    }
}

/// The outline of a rounded rectangle, or `None` where tiny-skia cannot
/// build one (non-finite or negative size); callers then draw nothing.
fn rounded_rectangle(
    bounds: Rectangle,
    border_radius: [f32; 4],
) -> Option<tiny_skia::Path> {
    let [top_left, top_right, bottom_right, bottom_left] = border_radius;

    if top_left == 0.0
        && top_right == 0.0
        && bottom_right == 0.0
        && bottom_left == 0.0
    {
        return Some(tiny_skia::PathBuilder::from_rect(
            tiny_skia::Rect::from_xywh(
                bounds.x,
                bounds.y,
                bounds.width,
                bounds.height,
            )?,
        ));
    }

    if top_left == top_right
        && top_left == bottom_right
        && top_left == bottom_left
        && top_left == bounds.width / 2.0
        && top_left == bounds.height / 2.0
    {
        return tiny_skia::PathBuilder::from_circle(
            bounds.x + bounds.width / 2.0,
            bounds.y + bounds.height / 2.0,
            top_left,
        );
    }

    let mut builder = tiny_skia::PathBuilder::new();

    builder.move_to(bounds.x + top_left, bounds.y);
    builder.line_to(bounds.x + bounds.width - top_right, bounds.y);

    if top_right > 0.0 {
        arc_to(
            &mut builder,
            bounds.x + bounds.width - top_right,
            bounds.y,
            bounds.x + bounds.width,
            bounds.y + top_right,
            top_right,
        );
    }

    maybe_line_to(
        &mut builder,
        bounds.x + bounds.width,
        bounds.y + bounds.height - bottom_right,
    );

    if bottom_right > 0.0 {
        arc_to(
            &mut builder,
            bounds.x + bounds.width,
            bounds.y + bounds.height - bottom_right,
            bounds.x + bounds.width - bottom_right,
            bounds.y + bounds.height,
            bottom_right,
        );
    }

    maybe_line_to(
        &mut builder,
        bounds.x + bottom_left,
        bounds.y + bounds.height,
    );

    if bottom_left > 0.0 {
        arc_to(
            &mut builder,
            bounds.x + bottom_left,
            bounds.y + bounds.height,
            bounds.x,
            bounds.y + bounds.height - bottom_left,
            bottom_left,
        );
    }

    maybe_line_to(&mut builder, bounds.x, bounds.y + top_left);

    if top_left > 0.0 {
        arc_to(
            &mut builder,
            bounds.x,
            bounds.y + top_left,
            bounds.x + top_left,
            bounds.y,
            top_left,
        );
    }

    builder.finish()
}

fn maybe_line_to(path: &mut tiny_skia::PathBuilder, x: f32, y: f32) {
    if path.last_point() != Some(tiny_skia::Point { x, y }) {
        path.line_to(x, y);
    }
}

fn arc_to(
    path: &mut tiny_skia::PathBuilder,
    x_from: f32,
    y_from: f32,
    x_to: f32,
    y_to: f32,
    radius: f32,
) {
    let svg_arc = kurbo::SvgArc {
        from: kurbo::Point::new(f64::from(x_from), f64::from(y_from)),
        to: kurbo::Point::new(f64::from(x_to), f64::from(y_to)),
        radii: kurbo::Vec2::new(f64::from(radius), f64::from(radius)),
        x_rotation: 0.0,
        large_arc: false,
        sweep: true,
    };

    match kurbo::Arc::from_svg_arc(&svg_arc) {
        Some(arc) => {
            arc.to_cubic_beziers(0.1, |p1, p2, p| {
                path.cubic_to(
                    p1.x as f32,
                    p1.y as f32,
                    p2.x as f32,
                    p2.y as f32,
                    p.x as f32,
                    p.y as f32,
                );
            });
        }
        None => {
            path.line_to(x_to, y_to);
        }
    }
}

// The viewer starts with integer device pixels. Dividing by the Windows
// scale and multiplying back can leave sub-millipixel roundoff, forcing a
// full-page AA path. Leave genuine fractional edges on that path.
fn snapped_paper_bounds(bounds: Rectangle) -> Rectangle {
    let edges = [
        bounds.x,
        bounds.y,
        bounds.x + bounds.width,
        bounds.y + bounds.height,
    ];
    if edges.iter().all(|v| (v - v.round()).abs() <= 0.001) {
        let [left, top, right, bottom] = edges.map(f32::round);
        Rectangle {
            x: left,
            y: top,
            width: right - left,
            height: bottom - top,
        }
    } else {
        bounds
    }
}

/// A rectangular clip uses a binary pixel mask. Snap only its edges;
/// fractional edges of the paper itself keep their usual antialiasing.
fn fill_paper(
    pixels: &mut tiny_skia::PixmapMut<'_>,
    bounds: Rectangle,
    clip: Rectangle,
    color: Color,
) {
    let left = bounds.x.max(clip.x.round()).max(0.0);
    let top = bounds.y.max(clip.y.round()).max(0.0);
    let right = (bounds.x + bounds.width)
        .min((clip.x + clip.width).round())
        .min(pixels.width() as f32);
    let bottom = (bounds.y + bounds.height)
        .min((clip.y + clip.height).round())
        .min(pixels.height() as f32);
    let Some(rect) = tiny_skia::Rect::from_ltrb(left, top, right, bottom)
    else {
        return;
    };
    // A snapped opaque page has no partial coverage. Keep Skia's
    // antialiasing for fractional edges and all other paint operations.
    if color.a == 1.0
        && left.fract() == 0.0
        && top.fract() == 0.0
        && right.fract() == 0.0
        && bottom.fract() == 0.0
    {
        let stride = pixels.width() as usize;
        let pixel = into_color(color).to_color_u8().premultiply();
        for row in pixels.pixels_mut()[top as usize * stride..bottom as usize * stride]
            .chunks_exact_mut(stride)
        {
            row[left as usize..right as usize].fill(pixel);
        }
        return;
    }
    let paint = tiny_skia::Paint {
        shader: tiny_skia::Shader::SolidColor(into_color(color)),
        anti_alias: true,
        ..tiny_skia::Paint::default()
    };
    pixels.fill_path(
        &tiny_skia::PathBuilder::from_rect(rect),
        &paint,
        tiny_skia::FillRule::EvenOdd,
        tiny_skia::Transform::identity(),
        None,
    );
}

/// A zoomed PDF page can be much larger than the client area. Only shade
/// visible pixels, skipping the interior that an opaque fill will cover.
fn draw_shadow(
    pixels: &mut tiny_skia::PixmapMut<'_>,
    bounds: Rectangle,
    clip: Rectangle,
    radii: [f32; 4],
    opaque: bool,
    shadow: Shadow,
    scale: f32,
) {
    let viewport = Rectangle::with_size(Size::new(
        pixels.width() as f32,
        pixels.height() as f32,
    ));
    let blur = (shadow.blur_radius * scale).max(f32::EPSILON);
    let shifted = bounds + shadow.offset * scale;
    let Some(visible) = shifted
        .expand(blur)
        .intersection(&clip)
        .and_then(|area| area.intersection(&viewport))
    else {
        return;
    };
    let Some(area) = visible.snap() else {
        return;
    };
    let Some(size) =
        tiny_skia::Size::from_wh(bounds.width / 2.0, bounds.height / 2.0)
    else {
        return;
    };
    let center = shifted.center();
    let radii = radii.map(|radius| radius * scale);
    let base = into_color(shadow.color);
    let shade = |x: u32, y: u32| {
        let delta = Vector::new(x as f32 - center.x, y as f32 - center.y);
        let d = rounded_box_sdf(delta, size, &radii).max(0.0);
        let mut color = base;
        color.apply_opacity(1.0 - smoothstep(-blur, blur, d));
        color.to_color_u8().premultiply()
    };
    // Straight edges of a uniform rounded rectangle have constant
    // distance along one axis. Compute a row/column just once, including
    // the translucent center of the sidebar and toolbar background.
    let uniform = radii == [radii[0]; 4];
    let inset = radii.into_iter().fold(0.0_f32, f32::max) + 1.0;
    let middle = shifted.shrink(inset);
    let stride = pixels.width() as usize;
    let pixels = pixels.pixels_mut();
    // Keep only one scanline. The shadow is already in device pixels,
    // so we don't need a temporary pixmap or a texture sampling pipeline.
    let mut scanline =
        vec![tiny_skia::PremultipliedColorU8::TRANSPARENT; area.width as usize];
    let mut paint = |x: u32, y: u32, w: u32, h: u32| {
        if w == 0 || h == 0 {
            return;
        }
        let line = &mut scanline[..w as usize];
        let left = ((middle.x.ceil() as u32).clamp(x, x + w) - x) as usize;
        let right =
            (((middle.x + middle.width) as u32).clamp(x, x + w) - x) as usize;
        let mut previous = false;
        for py in y..y + h {
            let repeated = uniform
                && py as f32 >= middle.y
                && (py as f32) < middle.y + middle.height;
            if !(repeated && previous) {
                if uniform && left < right {
                    for (col, pixel) in line[..left].iter_mut().enumerate() {
                        *pixel = shade(x + col as u32, py);
                    }
                    line[left..right].fill(shade(x + left as u32, py));
                    for (col, pixel) in line[right..].iter_mut().enumerate() {
                        *pixel = shade(x + (right + col) as u32, py);
                    }
                } else {
                    for (col, pixel) in line.iter_mut().enumerate() {
                        *pixel = shade(x + col as u32, py);
                    }
                }
            }
            previous = repeated;
            let start = py as usize * stride + x as usize;
            blend_shadow(line, &mut pixels[start..start + line.len()]);
        }
    };

    // Leave one extra pixel for antialiased edges. The four strips are
    // disjoint so partially transparent corners are only blended once.
    let inner = bounds.shrink(inset);
    let x_end = area.x + area.width;
    let y_end = area.y + area.height;
    let left = (inner.x.ceil() as u32).clamp(area.x, x_end);
    let top = (inner.y.ceil() as u32).clamp(area.y, y_end);
    let right = ((inner.x + inner.width) as u32).clamp(area.x, x_end);
    let bottom = ((inner.y + inner.height) as u32).clamp(area.y, y_end);
    if opaque && left < right && top < bottom {
        paint(area.x, area.y, area.width, top - area.y);
        paint(area.x, bottom, area.width, y_end - bottom);
        paint(area.x, top, left - area.x, bottom - top);
        paint(right, top, x_end - right, bottom - top);
    } else {
        paint(area.x, area.y, area.width, area.height);
    }
}

/// Match the filtered source-over result: s + round(d * (255 - sa) / 255).
/// Two independent 16-bit lanes fit the product and bias without overflow.
fn blend_shadow(
    source: &[tiny_skia::PremultipliedColorU8],
    target: &mut [tiny_skia::PremultipliedColorU8],
) {
    const PAIR: u32 = 0x00ff_00ff;
    for (&src, dst) in source.iter().zip(target) {
        let inv = 255 - u32::from(src.alpha());
        let s = u32::from_le_bytes(bytemuck::cast(src));
        let d = u32::from_le_bytes(bytemuck::cast(*dst));
        let scale = |pair: u32| {
            let x = pair * inv + 0x0080_0080;
            x + ((x >> 8) & PAIR)
        };
        let rb = (scale(d & PAIR) >> 8) & PAIR;
        let ga = scale((d >> 8) & PAIR) & !PAIR;
        *dst = bytemuck::cast((s + (rb | ga)).to_le_bytes());
    }
}

fn smoothstep(a: f32, b: f32, x: f32) -> f32 {
    let x = ((x - a) / (b - a)).clamp(0.0, 1.0);

    x * x * (3.0 - 2.0 * x)
}

fn rounded_box_sdf(
    to_center: Vector,
    size: tiny_skia::Size,
    radii: &[f32],
) -> f32 {
    let radius = match (to_center.x > 0.0, to_center.y > 0.0) {
        (true, true) => radii[2],
        (true, false) => radii[1],
        (false, true) => radii[3],
        (false, false) => radii[0],
    };

    let x = (to_center.x.abs() - size.width() + radius).max(0.0);
    let y = (to_center.y.abs() - size.height() + radius).max(0.0);

    (x * x + y * y).sqrt() - radius
}

/// Most layers only contain objects inside their clip. Build a mask on
/// demand and share it across groups until a different clip is needed.
pub struct ClipMask<'a> {
    mask: &'a mut tiny_skia::Mask,
    active: Option<Rectangle>,
    first_frame: bool,
}

impl<'a> ClipMask<'a> {
    pub fn new(mask: &'a mut tiny_skia::Mask) -> Self {
        Self { mask, active: None, first_frame: false }
    }

    /// Requires the untouched, zero-filled mask from Mask::new.
    pub(super) fn first_frame(mask: &'a mut tiny_skia::Mask) -> Self {
        Self { mask, active: None, first_frame: true }
    }

    fn for_draw(
        &mut self,
        object: Rectangle,
        clip: Rectangle,
    ) -> Option<&tiny_skia::Mask> {
        let width = self.mask.width() as usize;
        let height = self.mask.height() as usize;
        let viewport =
            Rectangle::with_size(Size::new(width as f32, height as f32));
        if object.is_within(&clip) || viewport.is_within(&clip) {
            return None;
        }
        if self.active == Some(clip) {
            return Some(self.mask);
        }

        // On the first use the surface may contain a previous frame's mask.
        // Afterwards only the last rectangle can contain nonzero pixels.
        if let Some(old) = self.active {
            let left = (old.x as usize).min(width);
            let right = ((old.x + old.width).ceil() as usize).min(width);
            let top = (old.y as usize).min(height);
            let bottom = ((old.y + old.height).ceil() as usize).min(height);
            for row in self.mask.data_mut()[top * width..bottom * width]
                .chunks_exact_mut(width)
            {
                row[left..right].fill(0);
            }
        } else if !self.first_frame {
            self.mask.clear();
        }

        if let Some(rect) =
            tiny_skia::Rect::from_xywh(clip.x, clip.y, clip.width, clip.height)
        {
            self.mask.fill_path(
                &tiny_skia::PathBuilder::from_rect(rect),
                tiny_skia::FillRule::EvenOdd,
                false,
                tiny_skia::Transform::identity(),
            );
        }
        self.active = Some(clip);
        Some(self.mask)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::Point;

    #[test]
    fn first_frame_paper_matches_original_aa_at_fractional_dpi() {
        let mut engine = Engine::new();
        let view = Rectangle::with_size(Size::new(73.0, 61.0));
        for dpi in [1.25, 1.5, 1.75, 2.25] {
            for delta in [-0.00095, 0.00095, 0.0, 0.25, 0.5] {
                let page = Rectangle {
                    x: (7.0 + delta) / dpi,
                    y: (9.0 - delta) / dpi,
                    width: 53.0 / dpi,
                    height: 42.0 / dpi,
                };
                let mut render = |first| {
                    let mut pixels = tiny_skia::Pixmap::new(73, 61).unwrap();
                    pixels.fill(tiny_skia::Color::BLACK);
                    let mut mask = tiny_skia::Mask::new(73, 61).unwrap();
                    let mut clip = if first {
                        ClipMask::first_frame(&mut mask)
                    } else {
                        ClipMask::new(&mut mask)
                    };
                    engine.draw_quad(
                        &Quad { bounds: page, snap: true, ..Quad::default() },
                        &Background::Color(Color::WHITE),
                        Transformation::scale(dpi),
                        &mut pixels.as_mut(),
                        &mut clip,
                        view,
                    );
                    pixels
                };
                assert!(render(false).data() == render(true).data(), "{dpi} {delta}");
            }
        }
    }

    #[test]
    fn zeroed_first_frame_mask_matches_reused_mask_across_layers() {
        let mut clean = tiny_skia::Mask::new(71, 56).unwrap();
        let mut used = clean.clone();
        used.data_mut().fill(127);
        let mut first = ClipMask::first_frame(&mut clean);
        let mut regular = ClipMask::new(&mut used);
        let frame = Rectangle::with_size(Size::new(71.0, 56.0));
        for offset in [0.0, 15.0, 12.25, 5.5, 10.75, 0.0] {
            let clip = Rectangle::new(Point::new(offset, offset), Size::new(48.0, 32.0));
            assert_eq!(
                first.for_draw(frame, clip).unwrap().data(),
                regular.for_draw(frame, clip).unwrap().data()
            );
        }
        let mut reused = ClipMask::new(&mut clean);
        let clip = Rectangle::new(Point::new(50.0, 4.0), Size::new(5.0, 6.0));
        assert_eq!(
            reused.for_draw(frame, clip).unwrap().data(),
            regular.for_draw(frame, clip).unwrap().data()
        );
    }

    #[test]
    fn clipped_paper_matches_masked_path() {
        for edge in [1.0, 1.25, 1.5, 1.75] {
            let mut mask = tiny_skia::Mask::new(24, 24).unwrap();
            let mut clip = ClipMask::new(&mut mask);
            let view =
                Rectangle::new(Point::new(edge, edge), Size::new(20.0, 16.0));
            for page in [
                Rectangle::new(Point::new(-4.0, -4.0), Size::new(48.0, 48.0)),
                Rectangle::new(Point::new(3.0, -4.0), Size::new(13.5, 14.75)),
            ] {
                let mut expected = tiny_skia::Pixmap::new(24, 24).unwrap();
                let mut actual = expected.clone();
                expected.fill_path(
                    &rounded_rectangle(page, [0.0; 4]).unwrap(),
                    &tiny_skia::Paint {
                        shader: tiny_skia::Shader::SolidColor(into_color(
                            Color::WHITE,
                        )),
                        anti_alias: true,
                        ..tiny_skia::Paint::default()
                    },
                    tiny_skia::FillRule::EvenOdd,
                    tiny_skia::Transform::identity(),
                    clip.for_draw(page, view),
                );
                fill_paper(&mut actual.as_mut(), page, view, Color::WHITE);
                assert!(
                    actual.data() == expected.data(),
                    "{page:?} in {view:?}"
                );
            }
        }
    }

    #[test]
    fn shadow_blend_matches_skia_over_opaque_and_translucent_colors() {
        use tiny_skia::{ColorU8, Pixmap, PixmapPaint, Transform};
        // Include a partial SIMD tail and the full alpha range.
        let mut row = Pixmap::new(259, 1).unwrap();
        for (i, pixel) in row.pixels_mut().iter_mut().enumerate() {
            *pixel = ColorU8::from_rgba(222, 153, 21, i as u8).premultiply();
        }
        for alpha in [0, 1, 47, 165, 254, 255] {
            let mut expected = Pixmap::new(259, 1).unwrap();
            for (i, pixel) in expected.pixels_mut().iter_mut().enumerate() {
                *pixel =
                    ColorU8::from_rgba(i as u8, 249, 105, alpha).premultiply();
            }
            let mut actual = expected.clone();
            expected.draw_pixmap(
                0,
                0,
                row.as_ref(),
                &PixmapPaint::default(),
                Transform::identity(),
                None,
            );
            blend_shadow(row.pixels(), actual.pixels_mut());
            for (a, b) in actual.pixels().iter().zip(expected.pixels()) {
                assert_eq!(a, b, "destination alpha {alpha}");
            }
        }
    }

    #[test]
    fn translucent_shadow_matches_distance_at_every_pixel() {
        let panel = Rectangle::new(Point::new(5.5, 9.0), Size::new(42.0, 34.0));
        let clip = Rectangle::with_size(Size::new(56.0, 56.0));
        let shadow = Shadow {
            color: Color::from_rgba(0.2, 0.3, 0.4, 0.24),
            offset: Vector::new(0.0, 1.0),
            blur_radius: 5.0,
        };
        let center = (panel + shadow.offset).center();
        let size = tiny_skia::Size::from_wh(21.0, 17.0).unwrap();
        for radii in [[0.0; 4], [6.0; 4], [2.0, 5.0, 7.0, 3.0]] {
            let mut pixels = tiny_skia::Pixmap::new(56, 56).unwrap();
            draw_shadow(
                &mut pixels.as_mut(),
                panel,
                clip,
                radii,
                false,
                shadow,
                1.0,
            );
            for y in 0..56 {
                for x in 0..56 {
                    let delta =
                        Vector::new(x as f32 - center.x, y as f32 - center.y);
                    let distance =
                        rounded_box_sdf(delta, size, &radii).max(0.0);
                    let mut color = into_color(shadow.color);
                    color.apply_opacity(1.0 - smoothstep(-5.0, 5.0, distance));
                    let expected = color.to_color_u8().premultiply();
                    assert_eq!(
                        pixels.pixel(x, y).unwrap(),
                        expected,
                        "{x}, {y}"
                    );
                }
            }
        }
    }

    #[cfg(feature = "image")]
    #[test]
    fn enlarged_preview_uses_the_same_pixels_in_disjoint_gaps() {
        let frame = Rectangle::with_size(Size::new(90.0, 60.0));
        let bounds =
            Rectangle::new(Point::new(-13.0, -8.0), Size::new(128.0, 96.0));
        let rgba = (0..192u8)
            .flat_map(|v| [v, 255 - v, v / 2, 255])
            .collect::<Vec<_>>();
        let handle = crate::core::image::Handle::from_rgba(16, 12, rgba);
        let mut engine = Engine::new();
        let mut draw = |clips: &[Rectangle]| {
            let mut pixels = tiny_skia::Pixmap::new(90, 60).unwrap();
            let mut mask = tiny_skia::Mask::new(90, 60).unwrap();
            let mut mask = ClipMask::new(&mut mask);
            for &clip_bounds in clips {
                engine.draw_image(
                    &Image::Raster {
                        image: crate::core::Image::new(handle.clone()),
                        bounds,
                        clip_bounds,
                    },
                    Transformation::IDENTITY,
                    &mut pixels.as_mut(),
                    &mut mask,
                    frame,
                );
            }
            pixels
        };
        let whole = draw(&[frame]);
        let gaps = draw(&[
            Rectangle::new(Point::new(0.0, 0.0), Size::new(13.0, 60.0)),
            Rectangle::new(Point::new(71.0, 24.0), Size::new(19.0, 36.0)),
        ]);
        for y in 0..60 {
            for x in 0..90 {
                if x < 13 || (x >= 71 && y >= 24) {
                    assert_eq!(gaps.pixel(x, y), whole.pixel(x, y));
                } else {
                    assert_eq!(gaps.pixel(x, y).unwrap().alpha(), 0);
                }
            }
        }
    }

    #[cfg(feature = "image")]
    #[test]
    fn thumbnail_cannot_overpaint_sidebar_controls() {
        let mut pixels = tiny_skia::Pixmap::new(8, 8).unwrap();
        let mut mask = tiny_skia::Mask::new(8, 8).unwrap();
        let frame = Rectangle::with_size(Size::new(8.0, 8.0));
        let clip_bounds =
            Rectangle::new(Point::new(1.0, 0.0), Size::new(6.0, 5.0));
        let handle =
            crate::core::image::Handle::from_rgba(8, 8, vec![255; 8 * 8 * 4]);
        let mut engine = Engine::new();
        for snap in [false, true] {
            pixels.fill(tiny_skia::Color::TRANSPARENT);
            engine.draw_image(
                &Image::Raster {
                    image: crate::core::Image::new(handle.clone()).snap(snap),
                    bounds: frame,
                    clip_bounds,
                },
                Transformation::IDENTITY,
                &mut pixels.as_mut(),
                &mut ClipMask::new(&mut mask),
                frame,
            );
            assert_eq!(pixels.pixel(1, 4).unwrap().alpha(), 255);
            assert_eq!(pixels.pixel(1, 5).unwrap().alpha(), 0);
            assert_eq!(pixels.pixel(7, 4).unwrap().alpha(), 0);
        }
    }

    #[test]
    fn page_shadow_only_blends_visible_exposed_pixels() {
        let page =
            Rectangle::new(Point::new(5.0, -500.0), Size::new(800.0, 1000.0));
        let clip = Rectangle::new(Point::new(3.0, 2.0), Size::new(10.0, 9.0));
        for opaque in [true, false] {
            let mut pixels = tiny_skia::Pixmap::new(16, 16).unwrap();
            draw_shadow(
                &mut pixels.as_mut(),
                page,
                clip,
                [0.0; 4],
                opaque,
                Shadow {
                    color: Color::BLACK,
                    offset: Vector::ZERO,
                    blur_radius: 6.0,
                },
                1.0,
            );
            let shaded = |x, y| pixels.pixel(x, y).unwrap().alpha() > 0;
            assert!(shaded(4, 5));
            assert!(!shaded(2, 5));
            assert!(!shaded(4, 11));
            assert_eq!(shaded(8, 5), !opaque);
        }
    }

    #[test]
    fn clip_changes_leave_no_pixels_from_a_previous_layer_or_frame() {
        let mut mask = tiny_skia::Mask::new(8, 8).unwrap();
        mask.data_mut().fill(255);
        let mut clips = ClipMask::new(&mut mask);
        let frame = Rectangle::with_size(Size::new(8.0, 8.0));
        let part = Rectangle::with_size(Size::new(4.0, 4.0));
        assert!(clips.for_draw(part, frame).is_none());
        assert!(clips.active.is_none());
        for offset in [0.0, 4.0, 0.0] {
            let clip = part + Vector::new(offset, offset);
            let mask = clips.for_draw(frame, clip).unwrap();
            assert_eq!(mask.data()[0] == 255, offset == 0.0);
            assert_eq!(mask.data()[63] == 255, offset == 4.0);
            assert_eq!(mask.data()[7], 0);
        }
    }
}
