//! Native window integration: trackpad gestures, tear-off hit testing, and
//! platform frame chrome.

use iced::window;

/// Native trackpad gesture events forwarded from AppKit on macOS.
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum TrackpadGesture {
    /// Two-finger pinch-to-zoom (`NSEvent.magnification`) anchored at `position`
    /// in window logical coordinates (top-left origin).
    Magnify {
        magnification: f32,
        position: iced::Point,
    },
    /// Two-finger double-tap smart zoom (`smartMagnifyWithEvent:`) anchored at
    /// `position` in window logical coordinates (top-left origin).
    SmartMagnify { position: iced::Point },
    /// Two-finger trackpad rotation (`rotateWithEvent:`, degrees counterclockwise)
    /// anchored at `position` in window logical coordinates (top-left origin).
    Rotate {
        degrees: f32,
        position: iced::Point,
        ended: bool,
    },
    /// Two-finger trackpad scroll gesture or OS momentum glide ended (`NSEventPhaseEnded`/`Cancelled`),
    /// signalling any elastic overscroll to snap back immediately.
    ScrollEnded { momentum: bool },
}

/// Returns whether the latest macOS precision scroll wheel event is a direct
/// finger-on-trackpad drag or an OS inertial momentum glide.
#[cfg(target_os = "macos")]
pub(crate) fn current_scroll_phase() -> crate::motion::TrackpadScrollPhase {
    macos::current_scroll_phase()
}

#[cfg(not(target_os = "macos"))]
pub(crate) fn current_scroll_phase() -> crate::motion::TrackpadScrollPhase {
    crate::motion::TrackpadScrollPhase::Direct
}

/// Whether a saved logical window rect meets a monitor. Iconic coordinates are
/// rejected earlier, while the preferences are loaded.
pub(crate) fn saved_origin_on_screen(x: f32, y: f32, width: f32, height: f32) -> bool {
    #[cfg(windows)]
    {
        windows::saved_origin_on_screen(x, y, width, height)
    }
    #[cfg(not(windows))]
    {
        let _ = (x, y, width, height);
        true
    }
}

#[cfg(target_os = "macos")]
pub(super) fn install_trackpad_sink(sink: Box<dyn Fn(TrackpadGesture) + Send + Sync>) {
    macos::install_trackpad_sink(sink);
}

#[cfg(not(target_os = "macos"))]
#[allow(dead_code)]
pub(super) fn install_trackpad_sink(_sink: Box<dyn Fn(TrackpadGesture) + Send + Sync>) {}

mod ghost;
#[cfg(target_os = "macos")]
mod macos;
mod windows;

pub(crate) use ghost::{cursor_over_window, cursor_over_window_task};
pub(crate) use ghost::{sync_tab_drag_ghost_task, tab_drag_ghost_outside};

pub(crate) use windows::{
    CustomCursor, begin_cursor_pass, end_cursor_pass, request_tool_cursor, set_grabbing_cursor,
};
pub(crate) use windows::{
    activate_foreground_task, apply_grabbing_cursor_task, drag_window_task, maximize_on_boot_task,
    prepare_window_task, raise_to_front, set_window_movable_task, shape_window_task,
    toggle_maximize_task, window_border_color, window_canvas_color,
};

#[cfg(windows)]
pub(crate) use windows::{
    acknowledge_native_window, arm_startup_frame, finish_startup_frame, reveal_native_window,
};

#[cfg(target_os = "macos")]
pub(crate) use windows::{
    enter_macos_presentation_task, exit_macos_presentation_task, macos_cursor_position,
};

#[cfg(windows)]
pub(crate) use windows::set_frame_resize_enabled;

#[cfg(all(windows, test))]
pub(crate) use windows::{
    fit_dpi_window_rect, frame_hit_test, should_restore_fullscreen_client_rect,
};

#[cfg(test)]
pub(crate) use windows::{SYSTEM_BORDER, border_color_with_accent, rasterize_custom_cursor};

pub(super) fn window_handle(window: &dyn window::Window) -> isize {
    use window::raw_window_handle::RawWindowHandle;

    match window.window_handle().map(|handle| handle.as_raw()) {
        Ok(RawWindowHandle::Win32(handle)) => handle.hwnd.get(),
        _ => 0,
    }
}

#[cfg(test)]
mod tests {
    use super::{CustomCursor, rasterize_custom_cursor};

    #[test]
    fn custom_cursor_svgs_rasterize_with_white_halo_and_dark_core() {
        let cursors = [
            CustomCursor::Grabbing,
            CustomCursor::OpenCrosshair,
            CustomCursor::PencilNew,
            CustomCursor::PencilStraight,
            CustomCursor::BubbleCrosshair,
            CustomCursor::SelectionArrow,
            CustomCursor::SelectionMove,
            CustomCursor::SelectionCopy,
            CustomCursor::TypeWidget,
            CustomCursor::PointerCopy,
            CustomCursor::HighlightBrush,
        ];
        for cursor in cursors {
            for size in [32_u32, 48_u32] {
                let pixmap = rasterize_custom_cursor(cursor, size)
                    .unwrap_or_else(|| panic!("cursor {cursor:?} failed at size {size}"));
                assert_eq!(pixmap.width(), size);
                assert_eq!(pixmap.height(), size);
                let mut white = 0usize;
                let mut dark = 0usize;
                let mut transparent = 0usize;
                for px in pixmap.data().as_chunks::<4>().0 {
                    match px {
                        [_, _, _, 0] => transparent += 1,
                        [r, g, b, a] if *a > 240 && *r > 240 && *g > 240 && *b > 240 => white += 1,
                        [r, g, b, a] if *a > 240 && *r < 40 && *g < 40 && *b < 40 => dark += 1,
                        _ => {}
                    }
                }
                assert!(white > 15, "{cursor:?} size {size}: white={white}");
                assert!(dark > 15, "{cursor:?} size {size}: dark={dark}");
                assert!(
                    transparent > 100,
                    "{cursor:?} size {size}: transparent={transparent}"
                );
            }
        }
    }

    #[cfg(windows)]
    #[test]
    fn dpi_transition_uses_suggested_monitor_and_clamps_oversized_window() {
        use super::fit_dpi_window_rect;
        use windows::Win32::Foundation::RECT;
        let rect = |left, top, right, bottom| RECT {
            left,
            top,
            right,
            bottom,
        };

        // Laptop on the left; winit's resized window is again mostly on it,
        // but the suggested rectangle belongs to the external display.
        let work = rect(1920, 0, 4480, 1400);
        assert_eq!(
            fit_dpi_window_rect(
                rect(600, 0, 2400, 1200),
                rect(2200, 100, 4000, 1300),
                work,
                false
            ),
            Some(rect(2200, 100, 4000, 1300)),
        );
        // A larger high-DPI window cannot fit on a lower-resolution external.
        // Its final dimensions and origin must fit the requested work area.
        let work = rect(-1920, -200, 0, 840);
        assert_eq!(
            fit_dpi_window_rect(
                rect(-700, 10, 1900, 1700),
                rect(-1400, -50, 1200, 1640),
                work,
                false
            ),
            Some(work),
        );
        // Correctly placed and sized: preserve cursor-biased drag across the
        // boundary rather than snapping the whole window onto the monitor.
        assert_eq!(
            fit_dpi_window_rect(rect(-1500, 0, 100, 700), rect(-1600, 0, 0, 700), work, true),
            None,
        );
        // Oversized on correct monitor, including an offset taskbar.
        let work = rect(-1850, -200, 0, 840);
        assert_eq!(
            fit_dpi_window_rect(
                rect(-2100, -50, 200, 1200),
                rect(-1400, -50, 900, 1200),
                work,
                true
            ),
            Some(work),
        );
    }

    #[cfg(windows)]
    #[test]
    fn fullscreen_nccalcsize_restores_monitor_rect_only_when_winit_clamps_it() {
        use windows::Win32::Foundation::RECT;
        use windows::Win32::UI::WindowsAndMessaging::{
            WS_CAPTION, WS_CLIPSIBLINGS, WS_MAXIMIZE, WS_THICKFRAME, WS_VISIBLE,
        };

        use super::should_restore_fullscreen_client_rect;

        let monitor = RECT {
            left: 0,
            top: 0,
            right: 1920,
            bottom: 1080,
        };
        let work_area = RECT {
            left: 0,
            top: 0,
            right: 1920,
            bottom: 1032,
        };
        let shadow_shifted = RECT {
            left: 0,
            top: 1,
            right: 1920,
            bottom: 1081,
        };
        let borderless_maximized_style = (WS_VISIBLE | WS_CLIPSIBLINGS | WS_MAXIMIZE).0;
        let normal_maximized_style =
            (WS_VISIBLE | WS_CLIPSIBLINGS | WS_CAPTION | WS_THICKFRAME | WS_MAXIMIZE).0;

        // Maximized -> borderless fullscreen: winit clamps client rect to work_area.
        assert!(should_restore_fullscreen_client_rect(
            true,
            borderless_maximized_style,
            monitor,
            monitor,
            work_area,
        ));

        // Windowed -> borderless fullscreen with undecorated_shadow 1px shift.
        assert!(should_restore_fullscreen_client_rect(
            true,
            (WS_VISIBLE | WS_CLIPSIBLINGS).0,
            monitor,
            monitor,
            shadow_shifted,
        ));

        // Upstream winit fixed (#4756): calculated already matches proposed -> no-op.
        assert!(!should_restore_fullscreen_client_rect(
            true,
            borderless_maximized_style,
            monitor,
            monitor,
            monitor,
        ));

        // Exiting presentation or regular maximized window: never override winit.
        assert!(!should_restore_fullscreen_client_rect(
            false,
            borderless_maximized_style,
            monitor,
            monitor,
            work_area,
        ));
        assert!(!should_restore_fullscreen_client_rect(
            true,
            normal_maximized_style,
            monitor,
            monitor,
            work_area,
        ));

        // Transient SWP_FRAMECHANGED before SetWindowPos(rcMonitor) proposes outer maximized rect.
        let outer_maximized = RECT {
            left: -8,
            top: -8,
            right: 1928,
            bottom: 1040,
        };
        assert!(!should_restore_fullscreen_client_rect(
            true,
            borderless_maximized_style,
            outer_maximized,
            monitor,
            work_area,
        ));

        // Secondary monitor with negative coordinates and left-docked taskbar.
        let secondary_monitor = RECT {
            left: -1920,
            top: 0,
            right: 0,
            bottom: 1080,
        };
        let secondary_work = RECT {
            left: -1860,
            top: 0,
            right: 0,
            bottom: 1080,
        };
        assert!(should_restore_fullscreen_client_rect(
            true,
            borderless_maximized_style,
            secondary_monitor,
            secondary_monitor,
            secondary_work,
        ));
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn macos_view_point_converts_both_flipped_and_bottom_left_coordinates() {
        use super::macos;
        let bounds = macos::CGRect {
            origin: macos::CGPoint { x: 0.0, y: 0.0 },
            size: macos::CGSize {
                width: 1200.0,
                height: 800.0,
            },
        };
        let top_left_unflipped =
            macos::view_point_to_logical(macos::CGPoint { x: 120.0, y: 740.0 }, bounds, false);
        assert_eq!(top_left_unflipped, iced::Point::new(120.0, 60.0));

        let top_left_flipped =
            macos::view_point_to_logical(macos::CGPoint { x: 120.0, y: 60.0 }, bounds, true);
        assert_eq!(top_left_flipped, iced::Point::new(120.0, 60.0));
    }

    #[test]
    fn accent_border_is_left_to_the_system_frame() {
        let app = 0x00C8_C4C0;
        assert_eq!(
            super::border_color_with_accent(app, Some(1)),
            super::SYSTEM_BORDER
        );
        assert_eq!(super::border_color_with_accent(app, Some(0)), app);
        assert_eq!(super::border_color_with_accent(app, None), app);
    }
}
