//! Top window chrome: shared toolbar controls and platform-specific layouts.

mod controls;
mod drag;
mod macos;
#[cfg(test)]
mod tests;
mod windows;

use iced::widget::space;
use iced::{Center, Element, Length, Rectangle};

#[cfg(test)]
use crate::app::ViewMode;
use crate::app::{App, Message};
use crate::ui::surface::{self, SurfaceKind};
use crate::ui::theme::{self, ChromeStyle, Palette};

use controls::{
    WIN_LEFT_LEADING, WIN_LEFT_UNDO_REDO, action_capsule_limited, action_capsule_width,
    action_tools, file_capsule_for, read_tools_at,
};
use drag::{block_window_drag, drag_area};

#[cfg(test)]
const FULL_WIDTH: f32 = 1280.0;
#[cfg(test)]
const FILE_WIDTH: f32 = 342.0;
#[cfg(test)]
const READ_WIDTH: f32 = 640.0;
const ACTION_WIDTH: f32 = 277.0;
const WINDOW_WIDTH: f32 = 116.0;
const SLIDER_WIDTH: f32 = 96.0;
const SLIDER_LABEL_WIDTH: f32 = 44.0;
const SLIDER_GAP: f32 = 4.0;
const TOOL_SIZE: f32 = theme::CONTROL;
const TOOL_GAP: f32 = 2.0;
const DIVIDER_WIDTH: f32 = 1.0;
const CAPSULE_PADDING_X: f32 = 10.0;
const CAPSULE_PADDING_Y: f32 = 6.0;
/// Concentric inset for macOS full-pill capsules (`(40 - 30) / 2 = 5 px`) so the
/// outer 20 px capsule radius and outermost 15 px circular buttons share the same center.
const MAC_CAPSULE_PADDING: f32 = (theme::MAC_CHROME_HEIGHT - theme::CONTROL) * 0.5;
#[cfg(test)]
const COMPACT_GAP: f32 = 10.0;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum CenterLevel {
    Full,
    NoFit,
    NoSlider,
    /// Percentage readout and slider are gone. Fit, edit, and view controls stay.
    NoZoom,
    NoEdit,
    AnchorsOnly,
}

#[cfg(test)]
fn compact_read_width(width: f32) -> f32 {
    (width - theme::edge(width) * 2.0 - WINDOW_WIDTH - COMPACT_GAP).clamp(1.0, READ_WIDTH)
}

#[cfg(test)]
fn read_tools_content_width(app: &App, include_open: bool, include_sidebar: bool) -> f32 {
    read_tools_width_at(app, include_open, include_sidebar, CenterLevel::Full)
}

fn read_tools_width_at(
    _app: &App,
    include_open: bool,
    include_sidebar: bool,
    level: CenterLevel,
) -> f32 {
    if level == CenterLevel::AnchorsOnly {
        let mut width = 0.0;
        if include_open {
            width += TOOL_SIZE + TOOL_GAP;
        }
        if include_sidebar {
            width += TOOL_SIZE + TOOL_GAP + DIVIDER_WIDTH + TOOL_GAP;
        }
        width += TOOL_SIZE; // Annotate anchor
        return width;
    }

    let mut leading_tools = 3.0; // Single, Double, Organizer
    if include_sidebar {
        leading_tools += 1.0;
    }
    if include_open {
        leading_tools += 1.0;
    }
    let mut width = leading_tools * TOOL_SIZE + DIVIDER_WIDTH + leading_tools * TOOL_GAP;
    if include_sidebar {
        width += TOOL_GAP + DIVIDER_WIDTH;
    }

    // Zoom / grid readout (and optional slider track). Crowded tabs drop both.
    if level != CenterLevel::NoZoom {
        width += TOOL_GAP + SLIDER_LABEL_WIDTH;
        if matches!(level, CenterLevel::Full | CenterLevel::NoFit) {
            width += SLIDER_GAP + SLIDER_WIDTH;
        }
    }

    if matches!(level, CenterLevel::Full | CenterLevel::NoZoom) {
        // Reader shows `[FitWidth, FitPage]`; Organizer replaces the exact same
        // 2-button slot with the centered `"已选 N 页"` readout so switching
        // view modes never shifts the center capsule width.
        width += 2.0 * (TOOL_GAP + TOOL_SIZE);
    }

    width += TOOL_GAP + DIVIDER_WIDTH;

    if level != CenterLevel::NoEdit {
        width += 4.0 * (TOOL_GAP + TOOL_SIZE);
        width += TOOL_GAP + DIVIDER_WIDTH;
    }

    width += TOOL_GAP + TOOL_SIZE; // Annotate anchor
    width
}

#[cfg(test)]
fn compact_capsule_width(app: &App, width: f32) -> f32 {
    let content_width = read_tools_content_width(app, true, true) + CAPSULE_PADDING_X * 2.0;
    content_width.min(compact_read_width(width)).max(1.0)
}

pub(crate) fn windows_tab_bar_rect(app: &App, window_width: f32) -> Rectangle {
    windows::tab_bar_rect(app, window_width)
}

pub fn view(app: &App, width: f32) -> Element<'_, Message> {
    match app.chrome_style {
        ChromeStyle::Windows => windows::view(app, width),
        ChromeStyle::MacOs => macos::view(app, width),
    }
}

pub(crate) fn macos_title_left(app: &App, width: f32) -> f32 {
    macos::title_left(app, width)
}

fn capsule<'a>(
    content: impl Into<Element<'a, Message>>,
    width: impl Into<Length>,
    height: f32,
    palette: Palette,
) -> Element<'a, Message> {
    let (pad_y, pad_x) = if palette.chrome == ChromeStyle::MacOs {
        (MAC_CAPSULE_PADDING, MAC_CAPSULE_PADDING)
    } else {
        (CAPSULE_PADDING_Y, CAPSULE_PADDING_X)
    };
    drag_area(
        surface::glass(SurfaceKind::Capsule, palette, content)
            .width(width)
            .height(height)
            .padding([pad_y, pad_x])
            .align_y(Center),
    )
}

fn drag_space(width: impl Into<Length>, height: f32) -> Element<'static, Message> {
    drag_area(space().width(width).height(height))
}
