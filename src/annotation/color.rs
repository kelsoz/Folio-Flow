//! Annotation color model, recent-color tracking, and pluggable picker UI.
//!
//! Designed as an isolated module so future upgrades (custom HSV color wheel,
//! recent colors strip, and a VectorCraft-style Fill/Stroke dual swatch well at
//! the bottom of the tool rail) can evolve here without touching `model.rs`,
//! `render.rs`, `interaction.rs`, or `history.rs`.

use iced::widget::{button, column, container, row, space};
use iced::{Border, Center, Color, Element, Fill, border};

use crate::app::Message;
use crate::ui::theme::Palette;

use super::state::AnnotationMessage;

const SWATCH_SIZE: f32 = 22.0;
const SWATCHES_PER_ROW: usize = 6;
const MAX_RECENT_COLORS: usize = 6;

/// Preset annotation palette (2 rows x 6 columns = 12 swatches):
/// - Row 1: 5 signature vibrant accent colors + Folio Flow highlight gold (`#FFC400`);
/// - Row 2: Folio Flow monochrome space-black / space-gray / silver / white scale.
#[allow(clippy::approx_constant)]
pub const PRESET_COLORS: &[[f32; 4]] = &[
    // Row 1 — Vibrant accents + Folio highlight gold
    [0.012, 0.663, 0.957, 1.0], // Sky Blue (#03A9F4)
    [0.247, 0.318, 0.710, 1.0], // Indigo (#3F51B5)
    [0.404, 0.227, 0.718, 1.0], // Deep Purple (#673AB7)
    [0.914, 0.118, 0.388, 1.0], // Magenta Rose (#E91E63)
    [0.957, 0.263, 0.212, 1.0], // Vermilion Red (#F44336)
    [1.000, 0.769, 0.000, 1.0], // Folio Gold (#FFC400)
    // Row 2 — Folio Flow theme monochrome scale (Obsidian -> Space Gray -> White)
    [0.125, 0.129, 0.137, 1.0], // Folio Obsidian (#202123)
    [0.188, 0.192, 0.208, 1.0], // Folio Space Gray (#303135)
    [0.384, 0.384, 0.408, 1.0], // Folio Slate (#626268)
    [0.612, 0.616, 0.627, 1.0], // Folio Silver (#9C9DA0)
    [0.847, 0.847, 0.863, 1.0], // Folio Cloud (#D8D8DC)
    [1.000, 1.000, 1.000, 1.0], // Folio Paper White (#FFFFFF)
];

/// Identifies which color channel a picker interaction targets (prepares for
/// a future VectorCraft-style Stroke/Fill dual color well & color wheel).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ColorTarget {
    #[default]
    Stroke,
    Fill,
}

/// Persistent UI state for the annotation color system (recent custom colors,
/// active Stroke/Fill channel, and future color-wheel popover state).
#[derive(Debug, Clone, Default)]
pub struct ColorPaletteState {
    pub active_target: ColorTarget,
    pub recent: Vec<[f32; 4]>,
    #[allow(dead_code)]
    pub wheel_open: bool,
}

impl ColorPaletteState {
    /// Records a chosen color into `recent` when it is not already in `PRESET_COLORS`.
    pub fn record_color(&mut self, rgba: [f32; 4]) {
        if PRESET_COLORS.iter().any(|&preset| same_rgb(preset, rgba)) {
            return;
        }
        self.recent.retain(|&existing| !same_rgb(existing, rgba));
        self.recent.insert(0, rgba);
        self.recent.truncate(MAX_RECENT_COLORS);
    }
}

pub fn rgba_to_color(rgba: [f32; 4]) -> Color {
    Color::from_rgba(rgba[0], rgba[1], rgba[2], rgba[3])
}

pub fn rgba_with_opacity(rgba: [f32; 4], opacity: f32) -> Color {
    Color::from_rgba(
        rgba[0],
        rgba[1],
        rgba[2],
        (rgba[3] * opacity).clamp(0.0, 1.0),
    )
}

pub fn same_rgb(a: [f32; 4], b: [f32; 4]) -> bool {
    (a[0] - b[0]).abs() < 0.01 && (a[1] - b[1]).abs() < 0.01 && (a[2] - b[2]).abs() < 0.01
}

/// Renders the full-width justified color swatch grid (2 x 6 presets + optional
/// recent custom colors row) aligned flush left-to-right with the popover controls.
pub fn swatch_picker<'a>(
    palette: Palette,
    selected: [f32; 4],
    recent: &[[f32; 4]],
    target: ColorTarget,
) -> Element<'a, Message> {
    let mut rows = column![].spacing(7).width(Fill);
    for chunk in PRESET_COLORS.chunks(SWATCHES_PER_ROW) {
        rows = rows.push(swatch_row(palette, selected, chunk, target));
    }

    if !recent.is_empty() {
        for chunk in recent.chunks(SWATCHES_PER_ROW) {
            rows = rows.push(swatch_row(palette, selected, chunk, target));
        }
    }

    rows.into()
}

fn swatch_row<'a>(
    palette: Palette,
    selected: [f32; 4],
    chunk: &[[f32; 4]],
    target: ColorTarget,
) -> Element<'a, Message> {
    let mut line = row![].width(Fill).align_y(Center);
    for col in 0..SWATCHES_PER_ROW {
        if col > 0 {
            line = line.push(space().width(Fill));
        }
        if let Some(&rgba) = chunk.get(col) {
            let active = same_rgb(selected, rgba);
            line = line.push(color_swatch(
                palette,
                rgba,
                active,
                AnnotationMessage::SetColorFor { target, rgba },
            ));
        } else {
            line = line.push(space().width(SWATCH_SIZE).height(SWATCH_SIZE));
        }
    }
    line.into()
}

fn color_swatch<'a>(
    palette: Palette,
    rgba: [f32; 4],
    selected: bool,
    message: AnnotationMessage,
) -> Element<'a, Message> {
    let fill = rgba_to_color(rgba);
    let inner_border = if palette.is_dark {
        Color::from_rgba(1.0, 1.0, 1.0, 0.14)
    } else {
        Color::from_rgba(0.0, 0.0, 0.0, 0.16)
    };
    let inner =
        container(space().width(SWATCH_SIZE - 6.0).height(SWATCH_SIZE - 6.0)).style(move |_| {
            container::Style {
                background: Some(fill.into()),
                border: Border {
                    color: inner_border,
                    width: 0.75,
                    radius: border::radius((SWATCH_SIZE - 6.0) / 2.0),
                },
                ..container::Style::default()
            }
        });

    let btn = button(container(inner).center(SWATCH_SIZE))
        .width(SWATCH_SIZE)
        .height(SWATCH_SIZE)
        .padding(0)
        .on_press(Message::Annotation(message))
        .style(move |_, status| {
            let ring = if selected {
                palette.accent
            } else if matches!(status, button::Status::Hovered | button::Status::Pressed) {
                palette.muted
            } else {
                Color::TRANSPARENT
            };
            button::Style {
                background: None,
                border: Border {
                    color: ring,
                    width: if selected { 1.75 } else { 1.0 },
                    radius: border::radius(SWATCH_SIZE / 2.0),
                },
                ..button::Style::default()
            }
        });
    crate::ui::tactile::press_bounce(btn)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn recent_colors_deduplicate_and_skip_presets() {
        let mut state = ColorPaletteState::default();
        state.record_color(PRESET_COLORS[0]);
        assert!(state.recent.is_empty());

        let custom_a = [0.05, 0.65, 0.90, 1.0];
        let custom_b = [0.92, 0.12, 0.45, 1.0];
        state.record_color(custom_a);
        state.record_color(custom_b);
        state.record_color(custom_a);
        assert_eq!(state.recent.len(), 2);
        assert!(same_rgb(state.recent[0], custom_a));
        assert!(same_rgb(state.recent[1], custom_b));
    }
}
