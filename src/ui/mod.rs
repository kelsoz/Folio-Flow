//! View composition: floating chrome, sidebar, page views and overlays.

pub mod chrome;
pub mod crop;
pub mod dialog;
pub mod file_drop;
pub mod frosted;
pub mod icon;
pub mod order;
pub mod organizer;
pub(crate) mod scrollbar;
pub mod sidebar;
pub mod surface;
pub mod tabs;
pub mod tactile;
pub mod theme;
pub(crate) mod tips;
pub mod transition;
pub mod viewer;

use std::time::{Duration, Instant};

use iced::advanced::Renderer as _;
use iced::advanced::layout::{self, Layout};
use iced::advanced::overlay;
use iced::advanced::renderer;
use iced::advanced::widget::{Operation, Tree, Widget};
use iced::advanced::{Clipboard, Shell};
use iced::widget::{
    button, column, container, mouse_area, progress_bar, responsive, row, space, stack, text,
    text_input, tooltip,
};
use iced::{
    Center, Color, Element, Fill, Font, Length, Padding, Rectangle, Size, Vector, border, font,
    mouse,
};

use crate::app::ViewMode;
use crate::app::{App, Find, Message, Tone, ToolbarControl};
use crate::graphics;
use icon::Icon;
use theme::Palette;

#[cfg(target_os = "macos")]
const PINGFANG_FONT: &str =
    "/System/Library/PrivateFrameworks/FontServices.framework/Resources/Reserved/PingFangUI.ttc";
#[cfg(target_os = "macos")]
static PINGFANG_AVAILABLE: std::sync::OnceLock<bool> = std::sync::OnceLock::new();

/// The interface font: the platform's own where we know its name.
pub fn font() -> Font {
    #[cfg(target_os = "windows")]
    {
        Font::with_name("Microsoft YaHei UI")
    }

    #[cfg(target_os = "macos")]
    {
        if *PINGFANG_AVAILABLE.get_or_init(|| std::path::Path::new(PINGFANG_FONT).is_file()) {
            Font::with_name("PingFang SC")
        } else {
            Font::with_name("Hiragino Sans")
        }
    }

    #[cfg(not(any(target_os = "windows", target_os = "macos")))]
    {
        Font::DEFAULT
    }
}

/// A heavier cut of the interface font for titles.
pub(crate) fn strong() -> Font {
    Font {
        weight: if cfg!(target_os = "windows") {
            font::Weight::Semibold
        } else {
            font::Weight::Bold
        },
        ..font()
    }
}

#[cfg(target_os = "macos")]
pub fn load_platform_fonts() {
    use iced::advanced::graphics::text::font_system;

    // Iced does not scan the reserved system font directory by default.
    let mut fonts = font_system().write().unwrap();
    match std::fs::read(PINGFANG_FONT) {
        Ok(bytes) => fonts.load_font(bytes.into()),
        Err(error) => log::warn!("could not load PingFang: {error}"),
    }
}

/// Lays out a line in each cut of the interface font, which leaves the font
/// loaded and matched for the first frame to use.
pub fn warm_fonts() {
    use iced::advanced::graphics::text::Paragraph;
    use iced::advanced::text::{self, Paragraph as _};

    for font in [font(), strong()] {
        let _ = Paragraph::with_text(text::Text {
            content: "Folio Flow 苹方中文字体 0123456789",
            bounds: Size::INFINITE,
            size: theme::TEXT_UI.into(),
            line_height: text::LineHeight::default(),
            font,
            align_x: text::Alignment::Default,
            align_y: iced::alignment::Vertical::Top,
            shaping: text::Shaping::default(),
            wrapping: text::Wrapping::default(),
        });
    }
}

pub(crate) const DEFAULT_WHEEL_LINES: u32 = 3;
pub(crate) const PIXELS_PER_WHEEL_LINE: f32 = 36.0;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum WheelScrollMode {
    Lines(u32),
    #[cfg_attr(not(any(windows, test)), allow(dead_code))]
    Page,
}

/// Converts a system wheel scroll mode into logical pixels per mouse wheel notch
/// for main content views (single-page reader, double-page reader, and organizer).
pub(crate) fn wheel_scroll_step(mode: WheelScrollMode, viewport_extent: f32) -> f32 {
    let default_step = DEFAULT_WHEEL_LINES as f32 * PIXELS_PER_WHEEL_LINE;
    match mode {
        WheelScrollMode::Lines(lines) => lines.clamp(1, 20) as f32 * PIXELS_PER_WHEEL_LINE,
        WheelScrollMode::Page => (viewport_extent - 40.0).max(default_step),
    }
}

pub(crate) fn system_wheel_scroll_mode() -> WheelScrollMode {
    #[cfg(all(windows, not(test)))]
    {
        use windows::Win32::UI::WindowsAndMessaging::{
            SPI_GETWHEELSCROLLLINES, SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS, SystemParametersInfoW,
        };

        const WHEEL_PAGESCROLL: u32 = u32::MAX;

        let mut lines: u32 = DEFAULT_WHEEL_LINES;
        // SAFETY: `lines` is a valid stack `u32` for `SPI_GETWHEELSCROLLLINES`.
        let ok = unsafe {
            SystemParametersInfoW(
                SPI_GETWHEELSCROLLLINES,
                0,
                Some((&mut lines as *mut u32).cast()),
                SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS(0),
            )
            .is_ok()
        };
        if ok {
            return if lines == WHEEL_PAGESCROLL {
                WheelScrollMode::Page
            } else {
                WheelScrollMode::Lines(lines.clamp(1, 20))
            };
        }
    }

    WheelScrollMode::Lines(DEFAULT_WHEEL_LINES)
}

/// Logical pixels scrolled per mouse wheel notch in main content views.
pub(crate) fn content_wheel_step(viewport_extent: f32) -> f32 {
    wheel_scroll_step(system_wheel_scroll_mode(), viewport_extent)
}

/// A pause longer than this ends a flick and the next notch is fine again.
/// Slow finger rolls often land 250–400 ms apart, so the window has to cover
/// that or a deliberate scroll never counts as continuous.
const WHEEL_ACCEL_RESET: Duration = Duration::from_millis(500);
/// Added to the gain on a fast repeat. Short gaps add more than gaps near the reset.
const WHEEL_ACCEL_RAMP: f32 = 0.55;
const WHEEL_ACCEL_MAX: f32 = 6.0;

/// Remembers a run of mouse-wheel notches so a flick grows the step and a pause
/// returns it to the system step. Trackpad pixel deltas do not use this.
#[derive(Debug, Clone, Copy)]
pub(crate) struct WheelAccel {
    last: Option<(Instant, f32)>,
    gain: f32,
}

impl Default for WheelAccel {
    fn default() -> Self {
        Self {
            last: None,
            gain: 1.0,
        }
    }
}

impl WheelAccel {
    pub(crate) fn reset(&mut self) {
        *self = Self::default();
    }

    /// Multiplier for this notch. `notches` is the signed line count of the event.
    pub(crate) fn scale(&mut self, notches: f32, now: Instant) -> f32 {
        if notches == 0.0 {
            return self.gain.max(1.0);
        }
        let sign = notches.signum();
        let gain = match self.last {
            Some((then, previous))
                if previous == sign && now.saturating_duration_since(then) <= WHEEL_ACCEL_RESET =>
            {
                let gap = now.saturating_duration_since(then).as_secs_f32();
                let window = WHEEL_ACCEL_RESET.as_secs_f32();
                let urgency = (1.0 - gap / window).clamp(0.0, 1.0);
                (self.gain + WHEEL_ACCEL_RAMP * urgency).clamp(1.0, WHEEL_ACCEL_MAX)
            }
            _ => 1.0,
        };
        self.last = Some((now, sign));
        self.gain = gain;
        gain
    }
}

/// Line-mode notches accelerate. A system "one page per notch" setting stays put.
pub(crate) fn accelerated_wheel_step(
    accel: &mut WheelAccel,
    notches: f32,
    viewport_extent: f32,
    now: Instant,
) -> f32 {
    let step = content_wheel_step(viewport_extent);
    if !matches!(system_wheel_scroll_mode(), WheelScrollMode::Lines(_)) || notches == 0.0 {
        accel.reset();
        return step;
    }
    step * accel.scale(notches, now)
}

/// Windows precision touchpads report `WM_MOUSEWHEEL` finer than `WHEEL_DELTA`
/// (120). winit turns those into fractional `ScrollDelta::Lines`. Discrete mouse
/// notches arrive as whole numbers such as ±1.
const LINE_DELTA_FRACTION_EPS: f32 = 1.0e-3;
/// Touchpad samples arrive every few milliseconds. A whole-number sample inside
/// this window stays on the precision path; a later mouse click does not.
pub(crate) const PRECISION_LINE_HOLD: Duration = Duration::from_millis(80);

/// True when a line delta has a non-zero fractional part on either axis.
pub(crate) fn line_delta_has_fraction(value: f32) -> bool {
    value.is_finite() && (value - value.round()).abs() > LINE_DELTA_FRACTION_EPS
}

/// True when this `Lines` event is a precision touchpad or high-resolution wheel
/// sample rather than a discrete mouse notch.
pub(crate) fn line_delta_is_precision(x: f32, y: f32) -> bool {
    line_delta_has_fraction(x) || line_delta_has_fraction(y)
}

/// Remembers a precision line-scroll gesture so an occasional whole-number
/// sample in the middle of a swipe stays on the 1:1 path.
#[derive(Debug, Clone, Copy, Default)]
pub(crate) struct PrecisionLineTracker {
    last: Option<Instant>,
}

impl PrecisionLineTracker {
    pub(crate) fn reset(&mut self) {
        self.last = None;
    }

    /// Classify a line delta. Fractional samples start or continue a precision
    /// gesture. A whole-number sample continues that gesture only inside
    /// [`PRECISION_LINE_HOLD`].
    pub(crate) fn observe_lines(&mut self, x: f32, y: f32, now: Instant) -> bool {
        if x == 0.0 && y == 0.0 {
            return false;
        }
        if line_delta_is_precision(x, y) {
            self.last = Some(now);
            return true;
        }
        if let Some(then) = self.last
            && now.saturating_duration_since(then) <= PRECISION_LINE_HOLD
        {
            self.last = Some(now);
            return true;
        }
        self.last = None;
        false
    }

    /// Pixel deltas already take the direct path and clear any line-gesture hold
    /// so a following mouse notch stays discrete.
    pub(crate) fn observe(&mut self, delta: mouse::ScrollDelta, now: Instant) -> bool {
        match delta {
            mouse::ScrollDelta::Lines { x, y } => self.observe_lines(x, y, now),
            mouse::ScrollDelta::Pixels { .. } => {
                self.reset();
                false
            }
        }
    }
}

/// The size the Reader gets in a window of the given size.
#[cfg(test)]
pub fn page_view_size(
    window: Size,
    sidebar_progress: f32,
    custom_sidebar_width: Option<f32>,
) -> Size {
    page_view_size_for(
        theme::ChromeStyle::Windows,
        window,
        sidebar_progress,
        custom_sidebar_width,
    )
}

#[cfg(test)]
pub fn page_view_size_for(
    style: theme::ChromeStyle,
    window: Size,
    sidebar_progress: f32,
    custom_sidebar_width: Option<f32>,
) -> Size {
    let insets =
        theme::reader_insets_for(style, window.width, sidebar_progress, custom_sidebar_width);

    Size::new(
        (window.width - insets.left - insets.right).max(1.0),
        (window.height - insets.top - insets.bottom).max(1.0),
    )
}

pub fn view(app: &App) -> Element<'_, Message> {
    responsive(move |size| view_at(app, size))
        .width(Fill)
        .height(Fill)
        .into()
}

fn view_at<'a>(app: &'a App, size: Size) -> Element<'a, Message> {
    let palette = app.palette;
    let top_layout = app.top_chrome_layout_at(size.width);
    let background = container(space())
        .width(Fill)
        .height(Fill)
        .style(move |_| theme::canvas(palette));

    let mark = container(Element::new(FrameMark {
        flush_engine: app.tab.opening.is_some() && app.has_pending_engine_events(),
    }))
    .width(Fill)
    .height(1)
    .style(move |_| theme::canvas(palette));

    // Group all document/transition/sidebar layers below the top chrome into
    // `below_chrome` so conditional children (view veil, transitions, sidebar,
    // resize handle, text editor) NEVER shift `chrome::view`'s index in the
    // root `stack!` or reset its stateful tactile widgets.
    let mut below_chrome = stack![background, mark];

    if app.tab.viewer.document().is_some() {
        let content: Element<'a, Message> = match app.tab.view_mode {
            ViewMode::Reader => viewer::view_with_annotations(
                &app.tab.viewer,
                palette,
                app.edit_animation.as_ref(),
                Some(viewer::AnnotationOverlay {
                    state: &app.tab.annotation,
                    order: &app.tab.viewer_order,
                    edits: app.tab.edits.current(),
                }),
                app.page_hand(),
                Message::Viewer,
            ),
            ViewMode::Organizer => organizer::view(app),
        };
        let padding = if app.immersive {
            Padding::ZERO
        } else {
            match app.tab.view_mode {
                ViewMode::Reader => app.reader_insets_at(size.width),
                ViewMode::Organizer => Padding {
                    top: top_layout.content_top,
                    ..Padding::ZERO
                },
            }
        };

        below_chrome =
            below_chrome.push(container(content).width(Fill).height(Fill).padding(padding));
        if app.tab.view_mode == ViewMode::Reader
            && !app.immersive
            && let Some(crop_overlay) = crop::overlay_view(app)
        {
            below_chrome = below_chrome.push(
                container(crop_overlay)
                    .width(Fill)
                    .height(Fill)
                    .padding(padding)
                    .clip(true),
            );
        }
        if let Some(text_overlay) = crate::annotation::ui::text_editor_overlay(app, size) {
            below_chrome = below_chrome.push(text_overlay);
        }
    } else if app.tab.opening.is_some() {
        below_chrome = below_chrome.push(space().width(Fill).height(Fill));
    } else {
        below_chrome = below_chrome.push(welcome(app, size));
    }

    if let Some(transition) = &app.view_transition {
        let clip_top = transition::clip_top(app, transition, size.width);
        let clipped = container(transition::view(app, transition, clip_top))
            .width(Fill)
            .height(Fill)
            .clip(true);
        below_chrome = below_chrome.push(container(clipped).width(Fill).height(Fill).padding(
            Padding {
                top: clip_top,
                ..Padding::ZERO
            },
        ));
    }

    let veil = app.motion.view_veil();
    if veil > 0.001 {
        below_chrome =
            below_chrome.push(container(space()).width(Fill).height(Fill).style(move |_| {
                container::Style {
                    background: Some(
                        Color {
                            a: veil,
                            ..palette.canvas
                        }
                        .into(),
                    ),
                    ..container::Style::default()
                }
            }));
    }

    let sidebar_progress = app.motion.sidebar.value.clamp(0.0, 1.0);
    // An empty window has nothing for the sidebar to list, so keep it collapsed
    // until a document is actually open.
    if !app.immersive
        && app.tab.viewer.document().is_some()
        && (app.sidebar.open || sidebar_progress > 0.001)
    {
        let width = theme::effective_sidebar_width(size.width, app.sidebar.width);
        let edge = theme::sidebar_edge_for(app.chrome_style, size.width);
        let top = top_layout.sidebar_top;
        let bottom = theme::sidebar_bottom_for(app.chrome_style);
        let handle_top = match app.chrome_style {
            theme::ChromeStyle::Windows => top,
            theme::ChromeStyle::MacOs => top + theme::MAC_SIDEBAR_RADIUS,
        };
        let handle_bottom = match app.chrome_style {
            theme::ChromeStyle::Windows => bottom,
            theme::ChromeStyle::MacOs => bottom + theme::MAC_SIDEBAR_RADIUS,
        };
        below_chrome = below_chrome.push(
            container(sidebar::view(app, width))
                .width(width + edge)
                .height(Fill)
                .align_x(iced::Right)
                .padding(Padding {
                    top,
                    right: (1.0 - sidebar_progress) * (width + edge),
                    bottom,
                    ..Padding::ZERO
                }),
        );
        if app.sidebar.open && sidebar_progress >= 0.99 {
            below_chrome = below_chrome.push(
                container(sidebar::resize_handle(
                    palette,
                    width,
                    app.sidebar_resizing(),
                ))
                .width(edge + width + sidebar::RESIZE_OUTSET)
                .height(Fill)
                .align_x(iced::Right)
                .padding(Padding {
                    top: handle_top,
                    bottom: handle_bottom,
                    ..Padding::ZERO
                }),
            );
        }
    }

    let chrome_slot: Element<'a, Message> = if !app.immersive {
        chrome::view(app, size.width)
    } else {
        space().width(0).height(0).into()
    };
    let tab_bar_slot: Element<'a, Message> = if !app.immersive
        && let Some(tab_bar) = tabs::view(app, size.width, top_layout)
    {
        tab_bar
    } else {
        space().width(0).height(0).into()
    };
    let mut layers = stack![below_chrome, chrome_slot, tab_bar_slot];

    if let Some(annotation_overlay) = crate::annotation::ui::view(app, size, top_layout) {
        layers = layers.push(annotation_overlay);
    }

    if !app.immersive
        && app.tab.view_mode == ViewMode::Reader
        && let Some(crop_bar) = crop::action_bar(app)
    {
        layers = layers.push(crop_bar);
    }

    if !app.presenting()
        && app.tab.view_mode == ViewMode::Reader
        && app.tab.viewer.document().is_some()
        && (app.can_navigate_back() || app.can_navigate_forward())
    {
        let nav_edge = theme::edge_for(app.chrome_style, size.width);
        layers = layers.push(
            container(navigation_capsule(app))
                .width(Fill)
                .height(Fill)
                .align_x(iced::Right)
                .align_bottom(Fill)
                .padding(Padding {
                    right: nav_edge,
                    bottom: nav_edge,
                    ..Padding::ZERO
                }),
        );
    }

    if app.more_open && !app.immersive {
        let edge = theme::edge_for(app.chrome_style, size.width);
        let menu_left = if app.chrome_style == theme::ChromeStyle::MacOs {
            chrome::macos_title_left(app, size.width).min((size.width - 232.0).max(edge))
        } else {
            edge
        };
        layers =
            layers.push(mouse_area(space().width(Fill).height(Fill)).on_press(Message::Escape));
        layers = layers.push(
            container(tactile::pop_in(
                Vector::new(0.0, -8.0),
                more_menu(app, (size.width - menu_left - edge).max(220.0)),
            ))
            .width(Fill)
            .height(Fill)
            .align_x(iced::Left)
            .padding(Padding {
                left: menu_left,
                top: top_layout.primary_bottom + 8.0,
                ..Padding::ZERO
            }),
        );
    }

    let find_progress = app.motion.find.value.clamp(0.0, 1.0);
    // Immersive mode hides the toolbar, but Ctrl+F still opens this bar.
    // Presentation swallows the shortcut and keeps the slide clear.
    if !app.presenting()
        && (app.tab.find.open || find_progress > 0.001)
        && app.tab.viewer.document().is_some()
    {
        let find_top = if app.immersive {
            theme::edge_for(app.chrome_style, size.width)
        } else {
            top_layout.content_top + 8.0
        };
        layers = layers.push(
            container(find_bar(app))
                .width(Fill)
                .height(Fill)
                .align_right(Fill)
                .padding(Padding {
                    top: find_top,
                    right: theme::edge_for(app.chrome_style, size.width)
                        + (1.0 - find_progress) * 420.0,
                    ..Padding::ZERO
                }),
        );
    }

    if app.dialog.is_some() {
        layers = layers.push(dialog::view(app, size));
    }

    if !app.presenting()
        && let Some(toast) = &app.toast
    {
        layers = layers.push(
            container(tactile::pop_in(
                Vector::new(0.0, 14.0),
                toast_view(palette, toast),
            ))
            .width(Fill)
            .height(Fill)
            .align_x(Center)
            .align_bottom(Fill)
            .padding(theme::edge(size.width)),
        );
    }

    if app.presentation_fade.value > 0.005 {
        let alpha = app.presentation_fade.value.clamp(0.0, 1.0);
        layers = layers.push(
            container(space().width(Fill).height(Fill))
                .width(Fill)
                .height(Fill)
                .style(move |_| container::Style {
                    background: Some(Color::from_rgba(0.0, 0.0, 0.0, alpha).into()),
                    ..container::Style::default()
                }),
        );
    }

    Element::new(CursorScope {
        content: layers.into(),
    })
}

/// Transparent root wrapper that brackets each `mouse_interaction` pass so
/// custom VectorCraft tool cursors automatically reset whenever the pointer
/// moves off the PDF page onto any toolbar, sidebar, popover, or dialog.
struct CursorScope<'a> {
    content: Element<'a, Message>,
}

impl Widget<Message, iced::Theme, iced::Renderer> for CursorScope<'_> {
    fn children(&self) -> Vec<Tree> {
        vec![Tree::new(&self.content)]
    }

    fn diff(&self, tree: &mut Tree) {
        tree.diff_children(std::slice::from_ref(&self.content));
    }

    fn size(&self) -> Size<Length> {
        self.content.as_widget().size()
    }

    fn layout(
        &mut self,
        tree: &mut Tree,
        renderer: &iced::Renderer,
        limits: &layout::Limits,
    ) -> layout::Node {
        self.content
            .as_widget_mut()
            .layout(&mut tree.children[0], renderer, limits)
    }

    fn update(
        &mut self,
        tree: &mut Tree,
        event: &iced::Event,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        renderer: &iced::Renderer,
        clipboard: &mut dyn Clipboard,
        shell: &mut Shell<'_, Message>,
        viewport: &Rectangle,
    ) {
        self.content.as_widget_mut().update(
            &mut tree.children[0],
            event,
            layout,
            cursor,
            renderer,
            clipboard,
            shell,
            viewport,
        );
    }

    fn mouse_interaction(
        &self,
        tree: &Tree,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        viewport: &Rectangle,
        renderer: &iced::Renderer,
    ) -> mouse::Interaction {
        crate::app::native_window::begin_cursor_pass();
        let interaction = self.content.as_widget().mouse_interaction(
            &tree.children[0],
            layout,
            cursor,
            viewport,
            renderer,
        );
        crate::app::native_window::end_cursor_pass();
        interaction
    }

    fn draw(
        &self,
        tree: &Tree,
        renderer: &mut iced::Renderer,
        theme: &iced::Theme,
        style: &renderer::Style,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        viewport: &Rectangle,
    ) {
        self.content.as_widget().draw(
            &tree.children[0],
            renderer,
            theme,
            style,
            layout,
            cursor,
            viewport,
        );
    }

    fn overlay<'b>(
        &'b mut self,
        tree: &'b mut Tree,
        layout: Layout<'b>,
        renderer: &iced::Renderer,
        viewport: &Rectangle,
        translation: Vector,
    ) -> Option<iced::advanced::overlay::Element<'b, Message, iced::Theme, iced::Renderer>> {
        self.content.as_widget_mut().overlay(
            &mut tree.children[0],
            layout,
            renderer,
            viewport,
            translation,
        )
    }

    fn operate(
        &mut self,
        tree: &mut Tree,
        layout: Layout<'_>,
        renderer: &iced::Renderer,
        operation: &mut dyn Operation,
    ) {
        self.content
            .as_widget_mut()
            .operate(&mut tree.children[0], layout, renderer, operation);
    }
}

/// Paints `draw_overlay` in a layer above `content`.
///
/// Iced draws every mesh in a layer before any image, then text. Thumbnail
/// vectors have to live in a later layer or the page bitmap covers them.
pub(crate) fn with_overlay_layer<'a, Message: 'a>(
    content: Element<'a, Message>,
    draw_overlay: impl Fn(&mut iced::Renderer) + 'a,
) -> Element<'a, Message> {
    Element::new(OverlayLayer {
        content,
        draw_overlay: Box::new(draw_overlay),
    })
}

struct OverlayLayer<'a, Message> {
    content: Element<'a, Message>,
    draw_overlay: Box<dyn Fn(&mut iced::Renderer) + 'a>,
}

impl<Message> Widget<Message, iced::Theme, iced::Renderer> for OverlayLayer<'_, Message> {
    fn children(&self) -> Vec<Tree> {
        vec![Tree::new(&self.content)]
    }

    fn diff(&self, tree: &mut Tree) {
        tree.diff_children(std::slice::from_ref(&self.content));
    }

    fn size(&self) -> Size<Length> {
        self.content.as_widget().size()
    }

    fn layout(
        &mut self,
        tree: &mut Tree,
        renderer: &iced::Renderer,
        limits: &layout::Limits,
    ) -> layout::Node {
        self.content
            .as_widget_mut()
            .layout(&mut tree.children[0], renderer, limits)
    }

    fn update(
        &mut self,
        tree: &mut Tree,
        event: &iced::Event,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        renderer: &iced::Renderer,
        clipboard: &mut dyn Clipboard,
        shell: &mut Shell<'_, Message>,
        viewport: &Rectangle,
    ) {
        self.content.as_widget_mut().update(
            &mut tree.children[0],
            event,
            layout,
            cursor,
            renderer,
            clipboard,
            shell,
            viewport,
        );
    }

    fn mouse_interaction(
        &self,
        tree: &Tree,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        viewport: &Rectangle,
        renderer: &iced::Renderer,
    ) -> mouse::Interaction {
        self.content.as_widget().mouse_interaction(
            &tree.children[0],
            layout,
            cursor,
            viewport,
            renderer,
        )
    }

    fn draw(
        &self,
        tree: &Tree,
        renderer: &mut iced::Renderer,
        theme: &iced::Theme,
        style: &renderer::Style,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        viewport: &Rectangle,
    ) {
        self.content.as_widget().draw(
            &tree.children[0],
            renderer,
            theme,
            style,
            layout,
            cursor,
            viewport,
        );
        let bounds = layout.bounds();
        let Some(clip) = bounds.intersection(viewport) else {
            return;
        };
        use iced::advanced::Renderer as _;
        renderer.with_layer(clip, |renderer| {
            renderer.with_translation(Vector::new(bounds.x, bounds.y), |renderer| {
                (self.draw_overlay)(renderer);
            });
        });
    }

    fn overlay<'b>(
        &'b mut self,
        tree: &'b mut Tree,
        layout: Layout<'b>,
        renderer: &iced::Renderer,
        viewport: &Rectangle,
        translation: Vector,
    ) -> Option<iced::advanced::overlay::Element<'b, Message, iced::Theme, iced::Renderer>> {
        self.content.as_widget_mut().overlay(
            &mut tree.children[0],
            layout,
            renderer,
            viewport,
            translation,
        )
    }

    fn operate(
        &mut self,
        tree: &mut Tree,
        layout: Layout<'_>,
        renderer: &iced::Renderer,
        operation: &mut dyn Operation,
    ) {
        self.content
            .as_widget_mut()
            .operate(&mut tree.children[0], layout, renderer, operation);
    }
}

/// A pixel-high strip that draws nothing, tells the graphics module that a
/// frame is being drawn, and flushes an already-ready opening document before
/// the first GPU frame paints a blank shell.
struct FrameMark {
    flush_engine: bool,
}

impl Widget<Message, iced::Theme, iced::Renderer> for FrameMark {
    fn size(&self) -> Size<Length> {
        Size::new(Fill, Length::Fixed(1.0))
    }

    fn layout(
        &mut self,
        _tree: &mut Tree,
        _renderer: &iced::Renderer,
        limits: &layout::Limits,
    ) -> layout::Node {
        layout::atomic(limits, Fill, 1)
    }

    fn update(
        &mut self,
        _tree: &mut Tree,
        event: &iced::Event,
        _layout: Layout<'_>,
        _cursor: mouse::Cursor,
        _renderer: &iced::Renderer,
        _clipboard: &mut dyn iced::advanced::Clipboard,
        shell: &mut iced::advanced::Shell<'_, Message>,
        _viewport: &Rectangle,
    ) {
        if self.flush_engine
            && matches!(
                event,
                iced::Event::Window(iced::window::Event::RedrawRequested(_))
            )
        {
            self.flush_engine = false;
            shell.publish(Message::Engine);
        }
    }

    fn draw(
        &self,
        _tree: &Tree,
        _renderer: &mut iced::Renderer,
        _theme: &iced::Theme,
        _style: &renderer::Style,
        _layout: Layout<'_>,
        _cursor: mouse::Cursor,
        _viewport: &Rectangle,
    ) {
        graphics::pace();
    }
}

pub(crate) fn hint<'a>(
    palette: Palette,
    label: impl iced::widget::text::IntoFragment<'a>,
) -> Element<'a, Message> {
    container(text(label).size(theme::TEXT_HOVER))
        .padding([5, 9])
        .style(move |_| theme::popover(palette))
        .into()
}

/// Adaptive bottom-right floating capsule for Back / Forward jump history.
fn navigation_capsule(app: &App) -> Element<'_, Message> {
    let palette = app.palette;
    let lang = app.language;
    let back_page = app.navigation_back_page();
    let forward_page = app.navigation_forward_page();

    let capsule = surface::glass(
        surface::SurfaceKind::Capsule,
        palette,
        row![
            navigation_tool(
                app,
                ToolbarControl::NavBack,
                Icon::ArrowLeft,
                lang.navigate_back_hint(back_page),
                back_page.is_some().then_some(Message::NavigateBack),
            ),
            navigation_tool(
                app,
                ToolbarControl::NavForward,
                Icon::ArrowRight,
                lang.navigate_forward_hint(forward_page),
                forward_page.is_some().then_some(Message::NavigateForward),
            ),
        ]
        .spacing(2)
        .align_y(Center),
    )
    .padding([5, 6]);

    mouse_area(capsule)
        .on_press(Message::Dialog(crate::ui::dialog::Message::Ignore))
        .interaction(mouse::Interaction::Idle)
        .into()
}

fn navigation_tool<'a>(
    app: &'a App,
    control: ToolbarControl,
    icon: Icon,
    label: String,
    message: Option<Message>,
) -> Element<'a, Message> {
    let palette = app.palette;
    let enabled = message.is_some();
    let hover = if enabled {
        app.toolbar_hover(control)
    } else {
        0.0
    };
    let color = if enabled {
        palette.text
    } else {
        Color {
            a: 0.38,
            ..palette.faint
        }
    };

    let btn: Element<'a, Message> = tactile::press_bounce(
        button(container(icon.view(16.0, color)).center(theme::CONTROL))
            .padding(0)
            .on_press_maybe(message)
            .style(move |_, status| theme::ghost_button_motion(palette, status, false, hover)),
    );

    let content: Element<'a, Message> = if enabled {
        mouse_area(btn)
            .on_enter(Message::ToolbarHover {
                control,
                hovered: true,
            })
            .on_exit(Message::ToolbarHover {
                control,
                hovered: false,
            })
            .into()
    } else {
        btn
    };

    tip(palette, content, label, tooltip::Position::Top)
}

/// Canonical tooltip delay shared across all floating controls.
pub(crate) const TOOLTIP_DELAY: Duration = Duration::from_millis(400);

/// Canonical tooltip wrapper ensuring uniform delay, gap, and styling across
/// every toolbar, sidebar, tab strip, and annotation control.
pub(crate) fn tip<'a>(
    palette: Palette,
    content: impl Into<Element<'a, Message>>,
    label: impl iced::widget::text::IntoFragment<'a>,
    position: tooltip::Position,
) -> Element<'a, Message> {
    tooltip(content, hint(palette, label), position)
        .gap(8)
        .delay(TOOLTIP_DELAY)
        .into()
}

/// A square toolbar button. `active` marks a toggled state; a `None`
/// message disables it.
pub(crate) fn tool<'a>(
    palette: Palette,
    icon: Icon,
    label: &'a str,
    message: Option<Message>,
    active: bool,
) -> Element<'a, Message> {
    let color = match (&message, active) {
        (None, _) => palette.faint,
        (_, true) => palette.on_accent,
        _ => palette.muted,
    };

    tip(
        palette,
        tactile::press_bounce(
            button(container(icon.view(16.0, color)).center(theme::CONTROL))
                .padding(0)
                .on_press_maybe(message)
                .style(move |_, status| theme::ghost_button(palette, status, active)),
        ),
        label,
        tooltip::Position::Bottom,
    )
}

fn more_menu(app: &App, available_width: f32) -> Element<'_, Message> {
    const MENU_WIDTH: f32 = 220.0;
    const MENU_PADDING: f32 = 6.0;
    const SUBMENU_GAP: f32 = 4.0;
    const RECENT_ROW_OFFSET: f32 = 34.0;

    let palette = app.palette;
    let lang = app.language;
    let ready =
        app.tab.viewer.document().is_some() && !app.document_busy() && app.tab.opening.is_none();
    let rule = || {
        container(space().height(1))
            .width(Fill)
            .style(move |_| theme::rule(palette))
    };
    let primary_item = |label, shortcut, message| -> Element<'_, Message> {
        mouse_area(menu_item(label, shortcut, message, palette))
            .on_enter(Message::SetRecentMenu(false))
            .into()
    };

    let recent_trigger = recent_menu_trigger(
        lang.pick("最近打开", "Open Recent"),
        !app.document_busy(),
        app.recent_menu_open,
        palette,
    );

    let primary = container(
        column![
            primary_item(
                lang.pick("打开…", "Open…"),
                "Ctrl+O",
                (!app.document_busy()).then_some(Message::OpenDialog),
            ),
            recent_trigger,
            primary_item(
                lang.pick("保存", "Save"),
                "Ctrl+S",
                (ready && app.is_dirty()).then_some(Message::Save),
            ),
            primary_item(
                lang.pick("另存为…", "Save As…"),
                "Ctrl+Shift+S",
                ready.then_some(Message::SaveAs),
            ),
            primary_item(
                lang.pick("关闭当前文档", "Close Document"),
                "",
                ready.then_some(Message::CloseDocument),
            ),
            primary_item(
                lang.pick("合并所有窗口", "Merge All Windows"),
                "",
                (!app.document_busy() && app.tab.opening.is_none() && app.can_merge_windows)
                    .then_some(Message::MergeAllWindows),
            ),
            rule(),
            primary_item(
                lang.pick("查找…", "Find…"),
                "Ctrl+F",
                app.tab
                    .viewer
                    .document()
                    .is_some()
                    .then_some(Message::Find(crate::app::FindMessage::Open)),
            ),
            primary_item(
                lang.pick("打印…", "Print…"),
                "Ctrl+P",
                ready.then_some(Message::Print),
            ),
            primary_item(
                lang.pick("压缩 PDF…", "Compress PDF…"),
                "",
                ready.then_some(Message::Compact),
            ),
            primary_item(
                lang.pick("导出…", "Export…"),
                "Ctrl+E",
                ready.then_some(Message::Export),
            ),
            rule(),
            primary_item(
                lang.pick("设置…", "Settings…"),
                "",
                Some(Message::ShowSettings),
            ),
            primary_item(
                lang.pick("退出", "Quit"),
                "",
                Some(Message::WindowAction(crate::app::WindowAction::Close)),
            ),
        ]
        .spacing(3)
        .width(MENU_WIDTH),
    )
    .padding(MENU_PADDING)
    .style(move |_| theme::popover(palette));

    let mut content = row![primary];
    if app.recent_menu_open {
        let submenu_width =
            (available_width - MENU_WIDTH - MENU_PADDING * 2.0 - SUBMENU_GAP - MENU_PADDING * 2.0)
                .clamp(180.0, 280.0);
        let submenu = container(recent_submenu(app, submenu_width)).padding(Padding {
            top: RECENT_ROW_OFFSET,
            left: SUBMENU_GAP,
            ..Padding::ZERO
        });
        content = content.push(submenu);
    }

    mouse_area(content)
        .on_exit(Message::SetRecentMenu(false))
        .into()
}

fn recent_menu_trigger<'a>(
    label: &'a str,
    enabled: bool,
    expanded: bool,
    palette: Palette,
) -> Element<'a, Message> {
    let text_color = if enabled { palette.text } else { palette.faint };
    let chevron_color = if enabled {
        palette.muted
    } else {
        palette.faint
    };
    let btn = button(
        row![
            text(label).size(theme::TEXT_CHROME).color(text_color),
            space().width(Fill),
            Icon::ChevronRight.view(13.0, chevron_color),
        ]
        .align_y(Center),
    )
    .padding([7, 9])
    .width(Fill)
    .on_press_maybe(enabled.then_some(Message::SetRecentMenu(true)))
    .style(move |_, status| {
        let effective = if expanded && matches!(status, button::Status::Active) {
            button::Status::Hovered
        } else {
            status
        };
        theme::ghost_button(palette, effective, false)
    });

    mouse_area(btn)
        .on_enter(Message::SetRecentMenu(true))
        .into()
}

fn recent_submenu(app: &App, width: f32) -> Element<'_, Message> {
    let palette = app.palette;
    let lang = app.language;
    let enabled = !app.document_busy();

    let mut items = column![].spacing(3).width(width);
    if app.listed_recent_files().is_empty() {
        items = items.push(
            container(
                text(lang.pick("暂无最近打开的文档", "No recent documents"))
                    .size(theme::TEXT_CHROME)
                    .color(palette.muted),
            )
            .padding([7, 9])
            .width(Fill),
        );
    } else {
        let listed = app.listed_recent_files();
        let labels = crate::preferences::recent_display_labels(&listed);
        let current_key = app
            .tab
            .viewer
            .document()
            .map(|doc| crate::instance::normalize_document_key(&doc.path));

        for (path, label) in listed.iter().zip(labels) {
            let is_current = current_key.as_deref()
                == Some(crate::instance::normalize_document_key(path).as_str());
            let color = if enabled { palette.text } else { palette.faint };
            let mut line = row![].spacing(6).align_y(Center);
            if app.is_recent_pinned(path) {
                line = line.push(Icon::Pin.view(12.0, palette.accent));
            }
            if is_current {
                line = line.push(text("●").size(8).color(palette.accent));
            }
            line = line.push(
                container(
                    text(label)
                        .size(theme::TEXT_CHROME)
                        .color(color)
                        .wrapping(text::Wrapping::None),
                )
                .width(Fill)
                .clip(true),
            );
            let entry = button(line)
                .padding([7, 9])
                .width(Fill)
                .on_press_maybe(enabled.then(|| Message::OpenRecent(path.clone())))
                .style(move |_, status| theme::ghost_button(palette, status, false));
            items = items.push(
                tooltip(
                    entry,
                    hint(palette, path.to_string_lossy().into_owned()),
                    tooltip::Position::Right,
                )
                .gap(8)
                .delay(Duration::from_millis(500)),
            );
        }

        if !app.recent_files.is_empty() {
            items = items
                .push(
                    container(space().height(1))
                        .width(Fill)
                        .style(move |_| theme::rule(palette)),
                )
                .push(menu_item(
                    lang.pick("清除最近记录", "Clear Recent"),
                    "",
                    Some(Message::ClearRecentFiles),
                    palette,
                ));
        }
    }

    container(items)
        .padding(6)
        .style(move |_| theme::popover(palette))
        .into()
}

fn menu_item<'a>(
    label: &'a str,
    shortcut: &'a str,
    message: Option<Message>,
    palette: Palette,
) -> Element<'a, Message> {
    let color = if message.is_some() {
        palette.text
    } else {
        palette.faint
    };
    button(
        row![
            text(label).size(theme::TEXT_CHROME).color(color),
            space().width(Fill),
            text(shortcut)
                .size(theme::TEXT_CAPTION)
                .color(palette.muted),
        ]
        .align_y(Center),
    )
    .padding([7, 9])
    .width(Fill)
    .on_press_maybe(message)
    .style(move |_, status| theme::ghost_button(palette, status, false))
    .into()
}

/// The find bar, floating over the top right of the page view.
fn find_bar(app: &App) -> Element<'_, Message> {
    let palette = app.palette;
    let lang = app.language;
    let find = &app.tab.find;
    let count = app.tab.viewer.match_count();
    let more = if find.capped { "+" } else { "" };

    let (status, color) = match (count, app.tab.viewer.current_match()) {
        (0, _) if find.query.trim().is_empty() => (String::new(), palette.muted),
        (0, _) if find.searching => (lang.pick("正在查找…", "Searching…").into(), palette.muted),
        (0, _) => (lang.pick("未找到结果", "No results").into(), palette.danger),
        (_, Some(current)) => (
            lang.find_progress(current, count, find.capped),
            palette.muted,
        ),
        (_, None) => (format!("{count}{more}"), palette.muted),
    };

    let field = text_input(lang.pick("在文档中查找", "Find in document"), &find.query)
        .id(Find::FIELD)
        .on_input(|query| Message::Find(crate::app::FindMessage::Input(query)))
        .on_submit(Message::Find(crate::app::FindMessage::Submit))
        .size(theme::TEXT_UI)
        .padding([4, 6])
        .width(210)
        .style(move |_, status| theme::input(palette, status));

    let step = |direction: i8| {
        (count > 0).then_some(Message::Find(crate::app::FindMessage::Step(direction)))
    };

    let bar = container(
        row![
            Icon::Search.view(15.0, palette.muted),
            space().width(8),
            field,
            container(
                text(status)
                    .size(theme::TEXT_CHROME)
                    .color(color)
                    .wrapping(text::Wrapping::None),
            )
            .width(96)
            .align_x(iced::Right)
            .padding([0, 8]),
            tool(
                palette,
                Icon::ChevronUp,
                lang.pick("上一个  Shift+Enter", "Previous  Shift+Enter"),
                step(-1),
                false,
            ),
            tool(
                palette,
                Icon::ChevronDown,
                lang.pick("下一个  Enter", "Next  Enter"),
                step(1),
                false,
            ),
            tool(
                palette,
                Icon::Close,
                lang.pick("关闭  Esc", "Close  Esc"),
                Some(Message::Escape),
                false,
            ),
        ]
        .spacing(2)
        .align_y(Center),
    )
    .padding(Padding::new(6.0).left(10.0))
    .style(move |_| theme::popover(palette));

    mouse_area(bar).interaction(mouse::Interaction::Idle).into()
}

/// Welcome page shown for an empty window and for a Ctrl+T tab.
///
/// Fixed sections keep the height they measure. Push another one when a new
/// block is added; icon size, copy, and spacing changes do not need a
/// hand-tuned reserve. The recent grid is the single budgeted section: it
/// is offered whatever height the fixed sections leave. The group stays
/// vertically centered while it fits, and scrolls once it does not.
fn welcome(app: &App, window: Size) -> Element<'_, Message> {
    let top = app.top_chrome_layout_at(window.width).content_top;
    let mut page = WelcomePage::new().push(welcome_hero(app));
    if !app.listed_recent_files().is_empty() {
        page = page.budget(|bounds| welcome_recent(app, bounds));
    }
    if let Some(tips) = welcome_tips(app) {
        page = page.push(tips);
    }

    container(page)
        .width(Fill)
        .height(Fill)
        .padding(Padding {
            top,
            bottom: 16.0,
            left: 28.0,
            right: 28.0,
        })
        .into()
}

fn welcome_hero(app: &App) -> Element<'_, Message> {
    let palette = app.palette;
    let lang = app.language;
    let open = tactile::press_bounce(
        button(
            text(lang.pick("打开文件", "Open file"))
                .size(theme::TEXT_UI)
                .font(strong()),
        )
        .padding([8, 16])
        .on_press(Message::OpenDialog)
        .style(move |_, status| theme::primary_button(palette, status)),
    );
    let reopen = tactile::press_bounce(
        button(
            text(lang.pick("重开上次标签页", "Reopen last tabs"))
                .size(theme::TEXT_UI)
                .font(strong()),
        )
        .padding([8, 16])
        .on_press_maybe(
            (!app.last_session_tabs.is_empty() && !app.document_busy())
                .then_some(Message::ReopenLastSession),
        )
        .style(move |_, status| {
            let mut style = theme::recent_card(palette, status);
            style.border.radius = border::radius(palette.radii().control);
            style
        }),
    );

    column![
        icon::app_icon(64.0),
        space().height(6),
        text(lang.pick("欢迎使用 Folio Flow", "Welcome to Folio Flow"))
            .size(theme::TEXT_TITLE)
            .font(strong())
            .color(palette.text),
        text(lang.pick(
            "将 PDF 或图片拖到此处，或按 Ctrl+O 打开",
            "Drop a PDF or image here, or press Ctrl+O to open",
        ))
        .size(theme::TEXT_UI)
        .color(palette.muted),
        space().height(10),
        row![open, reopen].spacing(8).align_y(Center),
    ]
    .spacing(6)
    .align_x(Center)
    .into()
}

fn welcome_tips(app: &App) -> Option<Element<'_, Message>> {
    let tips = tips::all();
    if tips.is_empty() {
        return None;
    }
    let current = &tips[app.welcome_tip % tips.len()];
    let count = tips.len();
    let palette = app.palette;
    let lang = app.language;
    let can_step = count > 1;
    let step = |icon: Icon, delta| {
        button(container(icon.view(13.0, palette.muted)).center(22))
            .width(22)
            .height(22)
            .padding(0)
            .on_press_maybe(can_step.then_some(Message::WelcomeTip(delta)))
            .style(move |_, status| theme::ghost_button(palette, status, false))
    };

    Some(
        container(
            column![
                text(lang.pick("使用TIPS", "Tips"))
                    .size(theme::TEXT_CHROME)
                    .font(strong())
                    .color(palette.muted),
                text(lang.pick(current.zh.as_str(), current.en.as_str()))
                    .size(theme::TEXT_UI)
                    .color(palette.text)
                    .align_x(Center)
                    .width(Fill)
                    .wrapping(text::Wrapping::WordOrGlyph),
                row![step(Icon::ArrowLeft, -1), step(Icon::ArrowRight, 1),]
                    .spacing(8)
                    .align_y(Center),
            ]
            .spacing(6)
            .align_x(Center)
            .width(Fill),
        )
        .width(Fill)
        .max_width(460)
        .align_x(Center)
        .into(),
    )
}

#[derive(Default)]
struct WelcomeScroll {
    offset: f32,
    max_offset: f32,
}

/// Stacks welcome sections, centers them when they fit, and scrolls when a
/// future section makes the page taller than the window.
struct WelcomePage<'a> {
    sections: Vec<Element<'a, Message>>,
    /// The section offered the height left after the others are measured.
    budgeted: Option<usize>,
    spacing: f32,
}

impl<'a> WelcomePage<'a> {
    fn new() -> Self {
        Self {
            sections: Vec::new(),
            budgeted: None,
            spacing: 22.0,
        }
    }

    fn push(mut self, section: impl Into<Element<'a, Message>>) -> Self {
        self.sections.push(section.into());
        self
    }

    fn budget(mut self, view: impl Fn(Size) -> Element<'a, Message> + 'a) -> Self {
        debug_assert!(
            self.budgeted.is_none(),
            "the welcome page budgets one section"
        );
        self.budgeted = Some(self.sections.len());
        self.sections.push(Element::new(BudgetedSection::new(view)));
        self
    }
}

impl<'a> From<WelcomePage<'a>> for Element<'a, Message> {
    fn from(page: WelcomePage<'a>) -> Self {
        Element::new(page)
    }
}

struct BudgetedSection<'a> {
    view: Box<dyn Fn(Size) -> Element<'a, Message> + 'a>,
    content: Element<'a, Message>,
}

impl<'a> BudgetedSection<'a> {
    fn new(view: impl Fn(Size) -> Element<'a, Message> + 'a) -> Self {
        Self {
            view: Box::new(view),
            content: space().into(),
        }
    }
}

impl Widget<Message, iced::Theme, iced::Renderer> for WelcomePage<'_> {
    fn tag(&self) -> iced::advanced::widget::tree::Tag {
        iced::advanced::widget::tree::Tag::of::<WelcomeScroll>()
    }

    fn state(&self) -> iced::advanced::widget::tree::State {
        iced::advanced::widget::tree::State::new(WelcomeScroll::default())
    }

    fn children(&self) -> Vec<Tree> {
        self.sections.iter().map(Tree::new).collect()
    }

    fn diff(&self, tree: &mut Tree) {
        tree.diff_children(&self.sections);
    }

    fn size(&self) -> Size<Length> {
        Size::new(Fill, Fill)
    }

    fn layout(
        &mut self,
        tree: &mut Tree,
        renderer: &iced::Renderer,
        limits: &layout::Limits,
    ) -> layout::Node {
        let max = limits.max();
        let width = max.width;
        let viewport_h = max.height;
        let loose = layout::Limits::new(Size::ZERO, Size::new(width, 8_192.0));
        let mut nodes = Vec::with_capacity(self.sections.len());
        let mut heights = Vec::with_capacity(self.sections.len());

        for (index, (section, state)) in
            self.sections.iter_mut().zip(&mut tree.children).enumerate()
        {
            if self.budgeted == Some(index) {
                nodes.push(layout::Node::new(Size::ZERO));
                heights.push(0.0);
                continue;
            }
            let node = section.as_widget_mut().layout(state, renderer, &loose);
            heights.push(node.size().height);
            nodes.push(node);
        }

        if let Some(index) = self.budgeted {
            let gaps = self.spacing * self.sections.len().saturating_sub(1) as f32;
            let used: f32 = heights.iter().sum();
            let leftover = viewport_h - used - gaps;
            // A short remainder still gets a readable grid; the page scrolls
            // to reveal it instead of crushing the cards.
            let budget = if leftover >= 96.0 { leftover } else { 200.0 };
            let offered = layout::Limits::new(Size::ZERO, Size::new(width, budget.max(1.0)));
            let node = self.sections[index].as_widget_mut().layout(
                &mut tree.children[index],
                renderer,
                &offered,
            );
            heights[index] = node.size().height;
            nodes[index] = node;
        }

        let content_h =
            heights.iter().sum::<f32>() + self.spacing * heights.len().saturating_sub(1) as f32;
        let scroll = tree.state.downcast_mut::<WelcomeScroll>();
        scroll.max_offset = (content_h - viewport_h).max(0.0);
        scroll.offset = scroll.offset.clamp(0.0, scroll.max_offset);
        let mut y = if scroll.max_offset > 0.0 {
            -scroll.offset
        } else {
            ((viewport_h - content_h) * 0.5).max(0.0)
        };

        let mut placed = Vec::with_capacity(nodes.len());
        for (index, node) in nodes.into_iter().enumerate() {
            if index > 0 {
                y += self.spacing;
            }
            let x = ((width - node.size().width) * 0.5).max(0.0);
            let height = node.size().height;
            placed.push(node.move_to(iced::Point::new(x, y)));
            y += height;
        }

        layout::Node::with_children(Size::new(width, viewport_h), placed)
    }

    fn operate(
        &mut self,
        tree: &mut Tree,
        layout: Layout<'_>,
        renderer: &iced::Renderer,
        operation: &mut dyn Operation,
    ) {
        operation.container(None, layout.bounds());
        operation.traverse(&mut |operation| {
            self.sections
                .iter_mut()
                .zip(&mut tree.children)
                .zip(layout.children())
                .for_each(|((child, state), layout)| {
                    child
                        .as_widget_mut()
                        .operate(state, layout, renderer, operation);
                });
        });
    }

    fn update(
        &mut self,
        tree: &mut Tree,
        event: &iced::Event,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        renderer: &iced::Renderer,
        clipboard: &mut dyn Clipboard,
        shell: &mut Shell<'_, Message>,
        viewport: &Rectangle,
    ) {
        let bounds = layout.bounds();
        if cursor.is_over(bounds)
            && let iced::Event::Mouse(mouse::Event::WheelScrolled { delta }) = event
        {
            let scroll = tree.state.downcast_mut::<WelcomeScroll>();
            if scroll.max_offset > 0.0 {
                let delta_y = match *delta {
                    mouse::ScrollDelta::Lines { y, .. } => y * 48.0,
                    mouse::ScrollDelta::Pixels { y, .. } => y,
                };
                let next = (scroll.offset - delta_y).clamp(0.0, scroll.max_offset);
                if (next - scroll.offset).abs() > f32::EPSILON {
                    scroll.offset = next;
                    shell.request_redraw();
                }
                shell.capture_event();
                return;
            }
        }

        for ((child, state), child_layout) in self
            .sections
            .iter_mut()
            .zip(&mut tree.children)
            .zip(layout.children())
        {
            child.as_widget_mut().update(
                state,
                event,
                child_layout,
                welcome_child_cursor(cursor, bounds, child_layout),
                renderer,
                clipboard,
                shell,
                viewport,
            );
        }
    }

    fn mouse_interaction(
        &self,
        tree: &Tree,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        viewport: &Rectangle,
        renderer: &iced::Renderer,
    ) -> mouse::Interaction {
        let bounds = layout.bounds();
        self.sections
            .iter()
            .zip(&tree.children)
            .zip(layout.children())
            .map(|((child, state), child_layout)| {
                child.as_widget().mouse_interaction(
                    state,
                    child_layout,
                    welcome_child_cursor(cursor, bounds, child_layout),
                    viewport,
                    renderer,
                )
            })
            .max()
            .unwrap_or_default()
    }

    fn draw(
        &self,
        tree: &Tree,
        renderer: &mut iced::Renderer,
        theme: &iced::Theme,
        style: &renderer::Style,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        viewport: &Rectangle,
    ) {
        let Some(clip) = layout.bounds().intersection(viewport) else {
            return;
        };
        renderer.with_layer(clip, |renderer| {
            for ((child, state), child_layout) in self
                .sections
                .iter()
                .zip(&tree.children)
                .zip(layout.children())
                .filter(|(_, child_layout)| child_layout.bounds().intersects(&clip))
            {
                child
                    .as_widget()
                    .draw(state, renderer, theme, style, child_layout, cursor, &clip);
            }
        });
    }

    fn overlay<'b>(
        &'b mut self,
        tree: &'b mut Tree,
        layout: Layout<'b>,
        renderer: &iced::Renderer,
        viewport: &Rectangle,
        translation: Vector,
    ) -> Option<overlay::Element<'b, Message, iced::Theme, iced::Renderer>> {
        overlay::from_children(
            &mut self.sections,
            tree,
            layout,
            renderer,
            viewport,
            translation,
        )
    }
}

fn welcome_child_cursor(
    cursor: mouse::Cursor,
    page: Rectangle,
    child: Layout<'_>,
) -> mouse::Cursor {
    match child.bounds().intersection(&page) {
        Some(visible) if cursor.is_over(visible) => cursor,
        _ => mouse::Cursor::Unavailable,
    }
}

impl Widget<Message, iced::Theme, iced::Renderer> for BudgetedSection<'_> {
    fn children(&self) -> Vec<Tree> {
        vec![Tree::new(&self.content)]
    }

    fn diff(&self, _tree: &mut Tree) {}

    fn size(&self) -> Size<Length> {
        Size::new(Length::Shrink, Length::Shrink)
    }

    fn layout(
        &mut self,
        tree: &mut Tree,
        renderer: &iced::Renderer,
        limits: &layout::Limits,
    ) -> layout::Node {
        self.content = (self.view)(limits.max());
        tree.diff_children(std::slice::from_ref(&self.content));
        self.content
            .as_widget_mut()
            .layout(&mut tree.children[0], renderer, &limits.loose())
    }

    fn operate(
        &mut self,
        tree: &mut Tree,
        layout: Layout<'_>,
        renderer: &iced::Renderer,
        operation: &mut dyn Operation,
    ) {
        self.content
            .as_widget_mut()
            .operate(&mut tree.children[0], layout, renderer, operation);
    }

    fn update(
        &mut self,
        tree: &mut Tree,
        event: &iced::Event,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        renderer: &iced::Renderer,
        clipboard: &mut dyn Clipboard,
        shell: &mut Shell<'_, Message>,
        viewport: &Rectangle,
    ) {
        self.content.as_widget_mut().update(
            &mut tree.children[0],
            event,
            layout,
            cursor,
            renderer,
            clipboard,
            shell,
            viewport,
        );
    }

    fn mouse_interaction(
        &self,
        tree: &Tree,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        viewport: &Rectangle,
        renderer: &iced::Renderer,
    ) -> mouse::Interaction {
        self.content.as_widget().mouse_interaction(
            &tree.children[0],
            layout,
            cursor,
            viewport,
            renderer,
        )
    }

    fn draw(
        &self,
        tree: &Tree,
        renderer: &mut iced::Renderer,
        theme: &iced::Theme,
        style: &renderer::Style,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        viewport: &Rectangle,
    ) {
        self.content.as_widget().draw(
            &tree.children[0],
            renderer,
            theme,
            style,
            layout,
            cursor,
            viewport,
        );
    }

    fn overlay<'b>(
        &'b mut self,
        tree: &'b mut Tree,
        layout: Layout<'b>,
        renderer: &iced::Renderer,
        viewport: &Rectangle,
        translation: Vector,
    ) -> Option<overlay::Element<'b, Message, iced::Theme, iced::Renderer>> {
        self.content.as_widget_mut().overlay(
            &mut tree.children[0],
            layout,
            renderer,
            viewport,
            translation,
        )
    }
}

const RECENT_GRID_GAP: f32 = 12.0;
const RECENT_REMOVE_SIZE: f32 = 22.0;
const RECENT_CARD_MAX: Size = Size::new(168.0, 138.0);
const RECENT_CARD_MIN: Size = Size::new(96.0, 88.0);

struct RecentGrid {
    columns: usize,
    rows: usize,
    card: Size,
}

/// Ten recent files prefer a 5×2 tile. A short or narrow window trades columns
/// for rows so every file stays on screen without a scrollbar.
fn recent_grid(count: usize, bounds: Size) -> RecentGrid {
    let count = count.max(1);
    let mut best: Option<(i32, i32, i32, i32, usize)> = None;
    for columns in 1..=count {
        let rows = count.div_ceil(columns);
        let card = recent_card_size(bounds, columns, rows);
        let card_w = card.width;
        let card_h = card.height;
        let readable =
            i32::from(card_w >= RECENT_CARD_MIN.width && card_h >= RECENT_CARD_MIN.height);
        let size_bucket = card_w.min(card_h) as i32;
        let wide_enough = i32::from(card_w >= 88.0);
        let shape = -((columns as i32 - 5).abs() * 4 + (rows as i32 - 2).abs());
        let rank = (readable, size_bucket, wide_enough, shape);
        let replace =
            best.is_none_or(|current| (current.0, current.1, current.2, current.3) < rank);
        if replace {
            best = Some((readable, size_bucket, wide_enough, shape, columns));
        }
    }
    let columns = best.map(|best| best.4).unwrap_or(1);
    let rows = count.div_ceil(columns);
    RecentGrid {
        columns,
        rows,
        card: recent_card_size(bounds, columns, rows),
    }
}

fn recent_card_size(bounds: Size, columns: usize, rows: usize) -> Size {
    let gaps_x = RECENT_GRID_GAP * columns.saturating_sub(1) as f32;
    let gaps_y = RECENT_GRID_GAP * rows.saturating_sub(1) as f32;
    Size::new(
        ((bounds.width - gaps_x) / columns.max(1) as f32).clamp(36.0, RECENT_CARD_MAX.width),
        ((bounds.height - gaps_y) / rows.max(1) as f32).clamp(32.0, RECENT_CARD_MAX.height),
    )
}

/// Label plus the gap under it. The grid is sized from the space the page
/// actually left, minus this heading, so a title-size change stays local.
const RECENT_HEADING_BLOCK: f32 = 32.0;

/// How many lines a centered filename needs, capped so a long name stays inside the card.
fn recent_label_lines(label: &str, width: f32, size: f32) -> f32 {
    if width <= 1.0 {
        return 1.0;
    }
    let mut used = 0.0;
    let mut lines = 1.0_f32;
    for ch in label.chars() {
        let advance = if ch.is_ascii() { size * 0.58 } else { size };
        if used > 0.0 && used + advance > width {
            lines += 1.0;
            used = advance;
        } else {
            used += advance;
        }
    }
    lines.min(2.0)
}

fn same_recent(left: &std::path::Path, right: &std::path::Path) -> bool {
    crate::instance::normalize_document_key(left) == crate::instance::normalize_document_key(right)
}

fn recent_corner<'a>(
    palette: Palette,
    icon: Icon,
    color: Color,
    message: Message,
    tip: &'a str,
    align_x: iced::alignment::Horizontal,
) -> Element<'a, Message> {
    let control = button(container(icon.view(11.0, color)).center(RECENT_REMOVE_SIZE))
        .width(RECENT_REMOVE_SIZE)
        .height(RECENT_REMOVE_SIZE)
        .padding(0)
        .on_press(message)
        .style(move |_, status| theme::recent_card_remove(palette, status));
    container(
        tooltip(control, hint(palette, tip), tooltip::Position::Bottom)
            .gap(6)
            .delay(Duration::from_millis(400)),
    )
    .width(Fill)
    .height(Fill)
    .align_x(align_x)
    .align_y(iced::Top)
    .padding(6)
    .into()
}

fn welcome_recent(app: &App, bounds: Size) -> Element<'_, Message> {
    let palette = app.palette;
    let lang = app.language;
    let enabled = !app.document_busy();
    let listed = app.listed_recent_files();
    let labels = crate::preferences::recent_display_labels(&listed);
    let entries: Vec<(std::path::PathBuf, String, bool)> = listed
        .iter()
        .zip(labels)
        .map(|(path, label)| (path.clone(), label, app.is_recent_pinned(path)))
        .collect();
    let grid = recent_grid(
        entries.len(),
        Size::new(
            bounds.width,
            (bounds.height - RECENT_HEADING_BLOCK).max(32.0),
        ),
    );
    let icon_size = (grid.card.height * 0.32).clamp(28.0, 44.0);
    let name_size = theme::TEXT_UI;

    let mut rows = column![].spacing(RECENT_GRID_GAP);
    for row_index in 0..grid.rows {
        let start = row_index * grid.columns;
        let end = (start + grid.columns).min(entries.len());
        if start >= end {
            break;
        }
        let mut line = row![].spacing(RECENT_GRID_GAP);
        for (path, label, pinned) in &entries[start..end] {
            let path = path.clone();
            let pinned = *pinned;
            let label = label.clone();
            let color = if enabled { palette.text } else { palette.faint };
            let pad_x = 12.0;
            let pad_y = 12.0;
            let text_width = (grid.card.width - pad_x * 2.0).max(24.0);
            let lines = recent_label_lines(&label, text_width, name_size);
            let body = container(
                column![
                    icon::file_type_icon(&path, icon_size),
                    container(
                        text(label)
                            .size(name_size)
                            .color(color)
                            .align_x(Center)
                            .width(Fill)
                            .wrapping(text::Wrapping::WordOrGlyph),
                    )
                    .width(Fill)
                    .height(Length::Fixed(lines * name_size * 1.35))
                    .align_x(Center)
                    .clip(true),
                ]
                .spacing(8)
                .align_x(Center)
                .width(Fill),
            )
            .width(Fill)
            .height(Fill)
            .align_x(Center)
            .align_y(Center);
            let full_path = path.to_string_lossy().into_owned();
            let show_hover = app
                .recent_hover
                .as_ref()
                .is_some_and(|hovered| same_recent(hovered, &path));
            let show_remove = show_hover && !pinned;
            let show_pin = pinned || show_hover;
            let hover_path = path.clone();
            let leave_path = path.clone();
            let open_path = path.clone();
            let card = button(body)
                .width(Length::Fixed(grid.card.width))
                .height(Length::Fixed(grid.card.height))
                .padding([pad_y, pad_x])
                .on_press_maybe(enabled.then(move || Message::OpenRecent(open_path)))
                .style(move |_, status| theme::recent_card(palette, status));
            let card = tooltip(card, hint(palette, full_path), tooltip::Position::Bottom)
                .gap(6)
                .delay(Duration::from_millis(400));
            let card: Element<'_, Message> = if show_pin || show_remove {
                let mut layers = stack![card];
                if show_pin {
                    let pin_tip = if pinned {
                        lang.pick("取消固定", "Unpin")
                    } else {
                        lang.pick("固定在欢迎页", "Pin to the welcome page")
                    };
                    let pin_color = if pinned { palette.accent } else { palette.text };
                    layers = layers.push(recent_corner(
                        palette,
                        Icon::Pin,
                        pin_color,
                        Message::ToggleRecentPin(path.clone()),
                        pin_tip,
                        iced::Left,
                    ));
                }
                if show_remove {
                    layers = layers.push(recent_corner(
                        palette,
                        Icon::Close,
                        palette.text,
                        Message::RemoveRecent(path),
                        lang.pick("从最近打开中移除", "Remove from recent"),
                        iced::Right,
                    ));
                }
                layers
                    .width(Length::Fixed(grid.card.width))
                    .height(Length::Fixed(grid.card.height))
                    .into()
            } else {
                card.into()
            };
            line = line.push(
                mouse_area(card)
                    .on_enter(Message::RecentCardHover {
                        path: hover_path,
                        hovered: true,
                    })
                    .on_exit(Message::RecentCardHover {
                        path: leave_path,
                        hovered: false,
                    }),
            );
        }
        rows = rows.push(line);
    }

    let grid_width = grid.columns as f32 * grid.card.width
        + (grid.columns.saturating_sub(1) as f32) * RECENT_GRID_GAP;
    container(
        column![
            text(lang.pick("最近打开", "Recent"))
                .size(theme::TEXT_CHROME)
                .color(palette.muted),
            rows,
        ]
        .spacing(8)
        .width(grid_width)
        .align_x(Center),
    )
    .into()
}

fn toast_view<'a>(palette: Palette, toast: &'a crate::app::Toast) -> Element<'a, Message> {
    let color = match toast.tone {
        Tone::Info => palette.text,
        Tone::Error => palette.danger,
    };

    let mut content = column![
        text(toast.text.as_str())
            .size(theme::TEXT_TOAST)
            .color(color)
    ]
    .spacing(8);

    if let Some(progress) = toast.progress {
        content = content.push(
            container(progress_bar(0.0..=1.0, progress).girth(3).style(move |_| {
                progress_bar::Style {
                    background: palette.hover.into(),
                    bar: palette.accent.into(),
                    border: border::rounded(palette.radii().progress),
                }
            }))
            .width(220),
        );
    }

    let action_btn = toast.action.as_ref().map(|action| {
        button(
            text(action.label.as_str())
                .size(theme::TEXT_CHROME)
                .color(palette.text),
        )
        .padding([4, 10])
        .on_press(action.message.clone())
        .style(move |_, status| theme::ghost_button(palette, status, false))
    });

    let dismiss = (toast.tone == Tone::Error).then(|| {
        button(container(Icon::Close.view(13.0, palette.muted)).center(20))
            .padding(0)
            .on_press(Message::DismissToast)
            .style(move |_, status| theme::ghost_button(palette, status, false))
    });

    container(
        row![content]
            .push(action_btn)
            .push(dismiss)
            .spacing(12)
            .align_y(Center),
    )
    .padding([10, 14])
    .max_width(520)
    .style(move |_| theme::popover(palette))
    .into()
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;
    use std::sync::Arc;
    use std::time::Instant;

    use iced::{Point, window};

    use super::*;
    use crate::app::Options;
    use crate::engine::{DocInfo, PageSize};
    use crate::ui::viewer::Interaction;

    #[cfg(target_os = "macos")]
    #[test]
    fn pingfang_is_loaded_and_selected() {
        use iced::advanced::graphics::text::font_system;

        assert!(std::path::Path::new(PINGFANG_FONT).is_file());
        load_platform_fonts();

        let mut fonts = font_system().write().unwrap();
        assert!(
            fonts
                .raw()
                .db()
                .faces()
                .any(|face| face.families.iter().any(|(name, _)| name == "PingFang SC"))
        );
        assert_eq!(font().family, font::Family::Name("PingFang SC"));
    }

    #[test]
    fn pages_sidebar_routes_wheel_events_by_pointer_location() {
        let window = Size::new(1360.0, 870.0);
        let (mut app, _) = App::boot(Options::default());
        app.sidebar.open = true;
        app.sidebar.show(sidebar::Tab::Pages);
        app.motion.sidebar.value = 1.0;
        app.motion.sidebar.target = 1.0;
        app.tab.viewer.set_document(Arc::new(DocInfo {
            id: 1,
            path: PathBuf::new(),
            title: String::new(),
            pages: vec![
                PageSize {
                    width: 612.0,
                    height: 792.0,
                };
                20
            ],
            outline: Vec::new(),
        }));

        for (point, in_sidebar) in [
            (Point::new(700.0, 400.0), false),
            (Point::new(100.0, 400.0), true),
        ] {
            let mut ui =
                iced_test::Simulator::with_size(iced::Settings::default(), window, app.view());
            let wheel = iced::Event::Mouse(mouse::Event::WheelScrolled {
                delta: mouse::ScrollDelta::Lines { x: 0.0, y: -1.0 },
            });

            ui.point_at(point);
            ui.simulate([iced::Event::Window(window::Event::RedrawRequested(
                Instant::now(),
            ))]);
            ui.simulate([wheel]);

            let messages: Vec<_> = ui.into_messages().collect();
            let reader_scrolls = messages
                .iter()
                .filter(|message| matches!(message, Message::Viewer(Interaction::Scrolled { .. })))
                .count();
            let sidebar_scrolls = messages
                .iter()
                .filter(|message| {
                    matches!(
                        message,
                        Message::Sidebar(crate::ui::sidebar::Message::Wheel(_))
                    )
                })
                .count();
            let expected = if in_sidebar { (0, 1) } else { (1, 0) };

            assert_eq!((reader_scrolls, sidebar_scrolls), expected, "{messages:?}");
        }
    }

    #[test]
    fn outline_sidebar_captures_wheel_for_smooth_scrolling() {
        let (mut app, _) = App::boot(Options::default());
        app.sidebar.open = true;
        app.motion.sidebar.value = 1.0;
        app.motion.sidebar.target = 1.0;
        app.sidebar.show(sidebar::Tab::Outline);
        let doc = Arc::new(DocInfo {
            id: 1,
            path: PathBuf::new(),
            title: String::new(),
            pages: vec![
                PageSize {
                    width: 612.0,
                    height: 792.0
                };
                20
            ],
            outline: (0..100)
                .map(|i| crate::engine::OutlineItem {
                    id: i as u64,
                    title: format!("Chapter {i}"),
                    depth: 0,
                    page: Some(i % 20),
                })
                .collect(),
        });
        app.sidebar.set_document(&doc);
        app.tab.viewer.set_document(doc);
        let mut ui = iced_test::Simulator::with_size(
            iced::Settings::default(),
            Size::new(1360.0, 870.0),
            app.view(),
        );
        ui.point_at(Point::new(100.0, 400.0));
        ui.simulate([iced::Event::Window(window::Event::RedrawRequested(
            Instant::now(),
        ))]);
        ui.simulate([iced::Event::Mouse(mouse::Event::WheelScrolled {
            delta: mouse::ScrollDelta::Lines { x: 0.0, y: -1.0 },
        })]);
        let messages: Vec<_> = ui.into_messages().collect();
        assert!(
            messages.iter().any(|m| matches!(
                m,
                Message::Sidebar(crate::ui::sidebar::Message::Scrolled(_))
            )),
            "{messages:?}"
        );
        assert_eq!(
            messages
                .iter()
                .filter(|m| matches!(
                    m,
                    Message::Sidebar(crate::ui::sidebar::Message::Wheel(56.0))
                ))
                .count(),
            1
        );
        assert!(
            !messages
                .iter()
                .any(|m| matches!(m, Message::Viewer(Interaction::Scrolled { .. })))
        );
    }

    #[test]
    fn immersive_reader_uses_the_entire_window() {
        let (mut app, _) = App::boot(Options::default());
        app.immersive = true;
        app.sidebar.open = true;
        app.tab.viewer.set_document(Arc::new(DocInfo {
            id: 1,
            path: PathBuf::new(),
            title: String::new(),
            pages: vec![
                PageSize {
                    width: 612.0,
                    height: 792.0
                };
                3
            ],
            outline: Vec::new(),
        }));
        let size = Size::new(1360.0, 870.0);
        let mut simulator =
            iced_test::Simulator::with_size(iced::Settings::default(), size, app.view());
        simulator.simulate([iced::Event::Window(window::Event::RedrawRequested(
            Instant::now(),
        ))]);
        let sizes: Vec<_> = simulator
            .into_messages()
            .filter_map(|message| match message {
                Message::Viewer(Interaction::Resized(size)) => Some(size),
                _ => None,
            })
            .collect();
        assert_eq!(sizes, [size]);
    }

    #[test]
    fn immersive_mode_still_shows_the_find_bar() {
        let (mut app, _) = App::boot(Options::default());
        app.immersive = true;
        app.tab.viewer.set_document(Arc::new(DocInfo {
            id: 1,
            path: PathBuf::new(),
            title: String::new(),
            pages: vec![
                PageSize {
                    width: 612.0,
                    height: 792.0,
                };
                3
            ],
            outline: Vec::new(),
        }));
        let size = Size::new(1360.0, 870.0);
        let edge = theme::edge_for(app.chrome_style, size.width);
        // Close sits in the bar's top-right corner: window edge, bar padding, control.
        let close = Point::new(
            size.width - edge - 6.0 - theme::CONTROL / 2.0,
            edge + 6.0 + theme::CONTROL / 2.0,
        );

        let closed = {
            let mut simulator =
                iced_test::Simulator::with_size(iced::Settings::default(), size, app.view());
            simulator.point_at(close);
            simulator.simulate(iced_test::simulator::click());
            simulator
                .into_messages()
                .any(|message| matches!(message, Message::Escape))
        };
        assert!(!closed, "find bar stays hidden until Ctrl+F opens it");

        app.tab.find.open = true;
        app.motion.find.value = 1.0;
        app.motion.find.target = 1.0;
        let mut simulator =
            iced_test::Simulator::with_size(iced::Settings::default(), size, app.view());
        simulator.point_at(close);
        simulator.simulate(iced_test::simulator::click());
        let messages: Vec<_> = simulator.into_messages().collect();
        assert!(
            messages
                .iter()
                .any(|message| matches!(message, Message::Escape)),
            "find bar close control should be reachable in immersive mode, got {messages:?}"
        );
    }

    /// Start-up renders the first screen before there is a window to lay
    /// out, so what it assumes about the layout has to hold.
    #[test]
    fn page_view_size_is_where_the_layout_puts_it() {
        let window = Size::new(1360.0, 870.0);

        for sidebar in [true, false] {
            let (mut app, _) = App::boot(Options::default());

            app.sidebar.open = sidebar;
            app.motion.sidebar.value = if sidebar { 1.0 } else { 0.0 };
            app.motion.sidebar.target = app.motion.sidebar.value;
            app.tab.viewer.set_document(Arc::new(DocInfo {
                id: 1,
                path: PathBuf::new(),
                title: String::new(),
                pages: vec![
                    PageSize {
                        width: 612.0,
                        height: 792.0,
                    };
                    3
                ],
                outline: Vec::new(),
            }));

            let mut ui =
                iced_test::Simulator::with_size(iced::Settings::default(), window, app.view());

            ui.simulate([iced::Event::Window(window::Event::RedrawRequested(
                Instant::now(),
            ))]);

            let sizes: Vec<Size> = ui
                .into_messages()
                .filter_map(|message| match message {
                    Message::Viewer(Interaction::Resized(size)) => Some(size),
                    _ => None,
                })
                .collect();

            assert_eq!(
                sizes,
                [page_view_size_for(
                    app.chrome_style,
                    window,
                    app.motion.sidebar.value,
                    app.sidebar.width
                )]
            );
        }
    }

    #[test]
    fn custom_sidebar_width_matches_page_view_size_and_drag_handle() {
        let window = Size::new(1360.0, 870.0);
        let (mut app, _) = App::boot(Options::default());
        app.sidebar.open = true;
        app.motion.sidebar.value = 1.0;
        app.motion.sidebar.target = 1.0;
        app.tab.viewer.set_document(Arc::new(DocInfo {
            id: 1,
            path: PathBuf::new(),
            title: String::new(),
            pages: vec![
                PageSize {
                    width: 612.0,
                    height: 792.0,
                };
                20
            ],
            outline: Vec::new(),
        }));

        // 1. Custom width shifts the laid-out viewer to match page_view_size.
        app.sidebar.width = Some(360.0);
        let mut ui = iced_test::Simulator::with_size(iced::Settings::default(), window, app.view());
        ui.simulate([iced::Event::Window(window::Event::RedrawRequested(
            Instant::now(),
        ))]);
        let sizes: Vec<Size> = ui
            .into_messages()
            .filter_map(|message| match message {
                Message::Viewer(Interaction::Resized(size)) => Some(size),
                _ => None,
            })
            .collect();
        assert_eq!(
            sizes,
            [page_view_size_for(
                app.chrome_style,
                window,
                1.0,
                app.sidebar.width
            )]
        );

        // 2. Dragging the right edge emits Begin, Preview, and Commit without touching Viewer.
        app.sidebar.width = None;
        let edge_x = theme::sidebar_edge_for(app.chrome_style, window.width)
            + theme::sidebar_width(window.width)
            + 2.0;
        let mut ui = iced_test::Simulator::with_size(iced::Settings::default(), window, app.view());
        ui.point_at(Point::new(edge_x, 400.0));
        ui.simulate([
            iced::Event::Mouse(mouse::Event::ButtonPressed(mouse::Button::Left)),
            iced::Event::Mouse(mouse::Event::CursorMoved {
                position: Point::new(edge_x + 100.0, 400.0),
            }),
            iced::Event::Mouse(mouse::Event::ButtonReleased(mouse::Button::Left)),
        ]);
        let messages: Vec<_> = ui.into_messages().collect();
        assert!(
            messages.iter().any(|m| matches!(
                m,
                Message::Sidebar(crate::ui::sidebar::Message::Resize(sidebar::Resize::Begin))
            )),
            "{messages:?}"
        );
        assert!(
            messages.iter().any(|m| matches!(
                m,
                Message::Sidebar(crate::ui::sidebar::Message::Resize(sidebar::Resize::Preview(w)))
                    if (*w - (theme::SIDEBAR_WIDTH + 100.0)).abs() < 1.0
            )),
            "{messages:?}"
        );
        assert!(
            messages.iter().any(|m| matches!(
                m,
                Message::Sidebar(crate::ui::sidebar::Message::Resize(sidebar::Resize::Commit(w)))
                    if (*w - (theme::SIDEBAR_WIDTH + 100.0)).abs() < 1.0
            )),
            "{messages:?}"
        );
        assert!(
            !messages.iter().any(|m| matches!(
                m,
                Message::Sidebar(crate::ui::sidebar::Message::PageDrag { .. })
            )),
            "{messages:?}"
        );

        // 3. Double-clicking the resize edge resets to default width.
        let mut ui = iced_test::Simulator::with_size(iced::Settings::default(), window, app.view());
        ui.point_at(Point::new(edge_x, 400.0));
        ui.simulate([
            iced::Event::Mouse(mouse::Event::ButtonPressed(mouse::Button::Left)),
            iced::Event::Mouse(mouse::Event::ButtonReleased(mouse::Button::Left)),
            iced::Event::Mouse(mouse::Event::ButtonPressed(mouse::Button::Left)),
            iced::Event::Mouse(mouse::Event::ButtonReleased(mouse::Button::Left)),
        ]);
        let messages: Vec<_> = ui.into_messages().collect();
        assert!(
            messages.iter().any(|m| matches!(
                m,
                Message::Sidebar(crate::ui::sidebar::Message::Resize(sidebar::Resize::Reset))
            )),
            "{messages:?}"
        );

        // 4. Pressing inside the sidebar scrollbar area does not steal clicks for resize.
        let scrollbar_x = theme::sidebar_edge_for(app.chrome_style, window.width)
            + theme::sidebar_width(window.width)
            - 6.0;
        let mut ui = iced_test::Simulator::with_size(iced::Settings::default(), window, app.view());
        ui.point_at(Point::new(scrollbar_x, 400.0));
        ui.simulate([
            iced::Event::Mouse(mouse::Event::ButtonPressed(mouse::Button::Left)),
            iced::Event::Mouse(mouse::Event::ButtonReleased(mouse::Button::Left)),
        ]);
        let messages: Vec<_> = ui.into_messages().collect();
        assert!(
            !messages
                .iter()
                .any(|m| matches!(m, Message::Sidebar(crate::ui::sidebar::Message::Resize(_)))),
            "{messages:?}"
        );

        // 5. Open menu backdrop blocks the resize handle underneath.
        app.more_open = true;
        let mut ui = iced_test::Simulator::with_size(iced::Settings::default(), window, app.view());
        ui.point_at(Point::new(edge_x, 400.0));
        ui.simulate([iced::Event::Mouse(mouse::Event::ButtonPressed(
            mouse::Button::Left,
        ))]);
        let messages: Vec<_> = ui.into_messages().collect();
        assert!(
            !messages
                .iter()
                .any(|m| matches!(m, Message::Sidebar(crate::ui::sidebar::Message::Resize(_)))),
            "{messages:?}"
        );
    }

    #[test]
    fn wheel_accel_ramps_a_flick_and_resets_after_a_pause_or_reversal() {
        let mut accel = WheelAccel::default();
        let start = Instant::now();
        assert_eq!(accel.scale(-1.0, start), 1.0);

        let second = accel.scale(-1.0, start + Duration::from_millis(40));
        assert!(second > 1.0 && second < WHEEL_ACCEL_MAX, "{second}");
        let third = accel.scale(-1.0, start + Duration::from_millis(70));
        assert!(third > second && third <= WHEEL_ACCEL_MAX, "{third}");

        let mut now = start;
        let mut gain = 1.0;
        for _ in 0..16 {
            now += Duration::from_millis(25);
            gain = accel.scale(-3.0, now);
        }
        assert_eq!(gain, WHEEL_ACCEL_MAX);

        let paused = now + WHEEL_ACCEL_RESET + Duration::from_millis(1);
        assert_eq!(accel.scale(-1.0, paused), 1.0);
        let _ = accel.scale(-1.0, paused + Duration::from_millis(20));
        assert_eq!(accel.scale(1.0, paused + Duration::from_millis(40)), 1.0);
    }

    #[test]
    fn fractional_line_deltas_are_precision_touchpad_scroll() {
        assert!(!line_delta_has_fraction(0.0));
        assert!(!line_delta_has_fraction(-1.0));
        assert!(!line_delta_has_fraction(3.0));
        assert!(!line_delta_has_fraction(1.0004));
        assert!(line_delta_has_fraction(0.99));
        assert!(line_delta_has_fraction(-0.25));
        assert!(line_delta_has_fraction(1.0 / 120.0));

        assert!(!line_delta_is_precision(0.0, -1.0));
        assert!(!line_delta_is_precision(1.0, 0.0));
        assert!(!line_delta_is_precision(-2.0, 0.0));
        assert!(line_delta_is_precision(0.0, -0.25));
        assert!(line_delta_is_precision(0.125, 0.0));
        assert!(line_delta_is_precision(-0.4, 0.0));
        assert!(line_delta_is_precision(0.0, -1.5));
        assert!(line_delta_is_precision(0.2, -1.0));
    }

    #[test]
    fn precision_line_tracker_keeps_a_gesture_across_an_integer_sample() {
        let mut tracker = PrecisionLineTracker::default();
        let start = Instant::now();
        assert!(tracker.observe_lines(0.0, -0.2, start));
        assert!(
            tracker.observe_lines(0.0, -1.0, start + Duration::from_millis(16)),
            "a whole-number sample inside a precision swipe stays 1:1"
        );
        assert!(tracker.observe_lines(0.0, -0.3, start + Duration::from_millis(32)));

        let after_pause =
            start + Duration::from_millis(32) + PRECISION_LINE_HOLD + Duration::from_millis(1);
        assert!(
            !tracker.observe_lines(0.0, -1.0, after_pause),
            "a later discrete mouse notch leaves the precision path"
        );
    }

    #[test]
    fn discrete_mouse_wheel_notches_stay_off_the_precision_path() {
        let mut tracker = PrecisionLineTracker::default();
        let start = Instant::now();
        assert!(!tracker.observe(mouse::ScrollDelta::Lines { x: 0.0, y: -1.0 }, start));
        assert!(!tracker.observe(
            mouse::ScrollDelta::Lines { x: 0.0, y: -1.0 },
            start + Duration::from_millis(40)
        ));
        assert!(!tracker.observe(
            mouse::ScrollDelta::Lines { x: 1.0, y: 0.0 },
            start + Duration::from_millis(80)
        ));
        assert!(!tracker.observe(
            mouse::ScrollDelta::Pixels { x: 0.0, y: 12.0 },
            start + Duration::from_millis(90)
        ));
        assert!(!tracker.observe(
            mouse::ScrollDelta::Lines { x: 0.0, y: -1.0 },
            start + Duration::from_millis(100)
        ));
    }

    #[test]
    fn welcome_title_and_recent_cards_survive_a_short_window() {
        let (mut app, _) = App::boot(Options::default());
        app.recent_files = (0..10)
            .map(|i| PathBuf::from(format!("C:/notes/file-{i}.pdf")))
            .collect();
        let mut ui = iced_test::Simulator::with_size(
            iced::Settings {
                default_font: font(),
                ..iced::Settings::default()
            },
            Size::new(900.0, 520.0),
            app.view(),
        );
        assert!(ui.find("欢迎使用 Folio Flow").is_ok());
        assert!(ui.find("file-0.pdf").is_ok());
        assert!(ui.find("file-9.pdf").is_ok());
        ui.click("打开文件").unwrap();
        let messages: Vec<_> = ui.into_messages().collect();
        assert!(
            messages
                .iter()
                .any(|message| matches!(message, Message::OpenDialog))
        );
    }

    #[test]
    fn welcome_tips_follow_the_ui_language_and_keep_their_place() {
        use crate::i18n::Language;

        let tips = tips::all();
        let (mut app, _) = App::boot(Options::default());
        let settings = iced::Settings {
            default_font: font(),
            ..iced::Settings::default()
        };
        let window = Size::new(900.0, 720.0);
        let shows = |app: &App, sentence: &str, title: &str| {
            let mut ui = iced_test::Simulator::with_size(settings.clone(), window, app.view());
            assert!(ui.find(title).is_ok(), "missing {title}");
            assert!(ui.find(sentence).is_ok(), "missing {sentence}");
        };
        let click_step =
            |ui: &mut iced_test::Simulator<'_, Message>, sentence: &str, forward: bool| {
                let label = ui.find(sentence).expect("tip sentence");
                let bounds = label.visible_bounds().expect("tip sentence bounds");
                // The arrow buttons sit in a centered row just under the sentence.
                let at = Point::new(
                    bounds.center().x + if forward { 15.0 } else { -15.0 },
                    bounds.y + bounds.height + 17.0,
                );
                ui.point_at(at);
                ui.simulate([
                    iced::Event::Mouse(mouse::Event::ButtonPressed(mouse::Button::Left)),
                    iced::Event::Mouse(mouse::Event::ButtonReleased(mouse::Button::Left)),
                ]);
            };

        shows(&app, tips[0].zh.as_str(), "使用TIPS");
        let mut ui = iced_test::Simulator::with_size(settings.clone(), window, app.view());
        click_step(&mut ui, tips[0].zh.as_str(), true);
        let stepped: Vec<_> = ui.into_messages().collect();
        assert!(
            stepped
                .iter()
                .any(|message| matches!(message, Message::WelcomeTip(1))),
            "the next arrow should step the tip, got {stepped:?}"
        );
        let _ = app.update(Message::WelcomeTip(1));
        shows(&app, tips[1].zh.as_str(), "使用TIPS");

        let _ = app.update(Message::SetLanguage(Language::En));
        assert_eq!(app.welcome_tip, 1, "switching language keeps the same tip");
        shows(&app, tips[1].en.as_str(), "Tips");
        let mut english = iced_test::Simulator::with_size(settings, window, app.view());
        assert!(english.find(tips[1].zh.as_str()).is_err());
        click_step(&mut english, tips[1].en.as_str(), false);
        let back: Vec<_> = english.into_messages().collect();
        assert!(
            back.iter()
                .any(|message| matches!(message, Message::WelcomeTip(-1))),
            "the previous arrow should step the tip, got {back:?}"
        );
        let _ = app.update(Message::WelcomeTip(-1));
        assert_eq!(app.welcome_tip, 0);
    }

    #[test]
    fn recent_grid_prefers_five_by_two_and_reflows_when_narrow() {
        let wide = recent_grid(10, Size::new(900.0, 280.0));
        assert_eq!((wide.columns, wide.rows), (5, 2));

        let narrow = recent_grid(10, Size::new(280.0, 420.0));
        assert!(
            narrow.columns < 5 && narrow.columns * narrow.rows >= 10,
            "narrow window should trade columns for rows, got {}x{}",
            narrow.columns,
            narrow.rows
        );

        let short = recent_grid(10, Size::new(720.0, 160.0));
        assert_eq!(short.rows, 2, "a wide short window stays on two rows");
    }

    #[test]
    fn main_views_share_system_wheel_step_while_sidebar_stays_compact() {
        assert_eq!(wheel_scroll_step(WheelScrollMode::Lines(0), 800.0), 36.0);
        assert_eq!(wheel_scroll_step(WheelScrollMode::Lines(3), 800.0), 108.0);
        assert_eq!(wheel_scroll_step(WheelScrollMode::Lines(6), 800.0), 216.0);
        assert_eq!(wheel_scroll_step(WheelScrollMode::Lines(50), 800.0), 720.0);
        assert_eq!(wheel_scroll_step(WheelScrollMode::Page, 800.0), 760.0);
        assert_eq!(wheel_scroll_step(WheelScrollMode::Page, 100.0), 108.0);

        let window = Size::new(1360.0, 870.0);
        let (mut app, _) = App::boot(Options::default());
        app.sidebar.open = true;
        app.motion.sidebar.value = 1.0;
        app.motion.sidebar.target = 1.0;
        let doc = Arc::new(DocInfo {
            id: 1,
            path: PathBuf::new(),
            title: String::new(),
            pages: vec![
                PageSize {
                    width: 612.0,
                    height: 792.0,
                };
                20
            ],
            outline: Vec::new(),
        });
        app.tab.order.reset(20);
        app.tab.viewer_order.reset(20);
        app.sidebar.set_document(&doc);
        app.tab.viewer.set_document(doc);

        let wheel = iced::Event::Mouse(mouse::Event::WheelScrolled {
            delta: mouse::ScrollDelta::Lines { x: 0.0, y: -1.0 },
        });
        let expected_main = DEFAULT_WHEEL_LINES as f32 * PIXELS_PER_WHEEL_LINE;

        // Single-page and double-page Reader emit the same step.
        for double_page in [false, true] {
            app.tab.view_mode = ViewMode::Reader;
            app.tab.viewer.set_double_page(double_page);
            let mut ui =
                iced_test::Simulator::with_size(iced::Settings::default(), window, app.view());
            ui.point_at(Point::new(700.0, 400.0));
            ui.simulate([wheel.clone()]);
            let dy: Vec<f32> = ui
                .into_messages()
                .filter_map(|m| match m {
                    Message::Viewer(Interaction::Scrolled { dy, .. }) => Some(dy),
                    _ => None,
                })
                .collect();
            assert_eq!(dy, [expected_main]);
        }

        // Organizer emits the exact same step.
        app.tab.view_mode = ViewMode::Organizer;
        app.sidebar.open = false;
        app.motion.sidebar.value = 0.0;
        app.motion.sidebar.target = 0.0;
        let mut ui = iced_test::Simulator::with_size(iced::Settings::default(), window, app.view());
        ui.point_at(Point::new(700.0, 400.0));
        ui.simulate([wheel.clone()]);
        let organizer_dy: Vec<f32> = ui
            .into_messages()
            .filter_map(|m| match m {
                Message::Organizer(crate::ui::organizer::Message::Scrolled(dy)) => Some(dy),
                _ => None,
            })
            .collect();
        assert_eq!(organizer_dy, [expected_main]);

        // Sidebar stays at its compact 56px step.
        app.tab.view_mode = ViewMode::Reader;
        app.sidebar.open = true;
        app.motion.sidebar.value = 1.0;
        app.motion.sidebar.target = 1.0;
        let mut ui = iced_test::Simulator::with_size(iced::Settings::default(), window, app.view());
        ui.point_at(Point::new(100.0, 400.0));
        ui.simulate([wheel]);
        let sidebar_dy: Vec<f32> = ui
            .into_messages()
            .filter_map(|m| match m {
                Message::Sidebar(crate::ui::sidebar::Message::Wheel(dy)) => Some(dy),
                _ => None,
            })
            .collect();
        assert_eq!(sidebar_dy, [56.0]);
    }

    #[test]
    fn fractional_line_wheels_use_direct_trackpad_scrolling_in_main_views() {
        let window = Size::new(1360.0, 870.0);
        let (mut app, _) = App::boot(Options::default());
        app.sidebar.open = true;
        app.motion.sidebar.value = 1.0;
        app.motion.sidebar.target = 1.0;
        let doc = Arc::new(DocInfo {
            id: 1,
            path: PathBuf::new(),
            title: String::new(),
            pages: vec![
                PageSize {
                    width: 612.0,
                    height: 792.0,
                };
                20
            ],
            outline: Vec::new(),
        });
        app.tab.order.reset(20);
        app.tab.viewer_order.reset(20);
        app.sidebar.set_document(&doc);
        app.tab.viewer.set_document(doc);

        let fractional = iced::Event::Mouse(mouse::Event::WheelScrolled {
            delta: mouse::ScrollDelta::Lines { x: 0.0, y: -0.25 },
        });
        let expected_main = 0.25 * DEFAULT_WHEEL_LINES as f32 * PIXELS_PER_WHEEL_LINE;

        app.tab.view_mode = ViewMode::Reader;
        let mut ui = iced_test::Simulator::with_size(iced::Settings::default(), window, app.view());
        ui.point_at(Point::new(700.0, 400.0));
        ui.simulate([fractional.clone()]);
        let reader: Vec<_> = ui.into_messages().collect();
        assert!(
            reader.iter().any(|message| matches!(
                message,
                Message::Viewer(Interaction::TrackpadScrolled { dy, .. })
                    if (*dy - expected_main).abs() < 0.01
            )),
            "{reader:?}"
        );
        assert!(
            !reader
                .iter()
                .any(|message| matches!(message, Message::Viewer(Interaction::Scrolled { .. }))),
            "{reader:?}"
        );

        app.tab.view_mode = ViewMode::Organizer;
        app.sidebar.open = false;
        app.motion.sidebar.value = 0.0;
        app.motion.sidebar.target = 0.0;
        let mut ui = iced_test::Simulator::with_size(iced::Settings::default(), window, app.view());
        ui.point_at(Point::new(700.0, 400.0));
        ui.simulate([fractional.clone()]);
        let organizer: Vec<_> = ui.into_messages().collect();
        assert!(
            organizer.iter().any(|message| matches!(
                message,
                Message::Organizer(crate::ui::organizer::Message::TrackpadWheel(dy))
                    if (*dy - expected_main).abs() < 0.01
            )),
            "{organizer:?}"
        );
        assert!(
            !organizer.iter().any(|message| matches!(
                message,
                Message::Organizer(crate::ui::organizer::Message::Scrolled(_))
            )),
            "{organizer:?}"
        );

        app.tab.view_mode = ViewMode::Reader;
        app.sidebar.open = true;
        app.motion.sidebar.value = 1.0;
        app.motion.sidebar.target = 1.0;
        let mut ui = iced_test::Simulator::with_size(iced::Settings::default(), window, app.view());
        ui.point_at(Point::new(100.0, 400.0));
        ui.simulate([fractional]);
        let sidebar: Vec<_> = ui.into_messages().collect();
        assert!(
            sidebar.iter().any(|message| matches!(
                message,
                Message::Sidebar(crate::ui::sidebar::Message::TrackpadWheel(dy))
                    if (*dy - 14.0).abs() < 0.01
            )),
            "{sidebar:?}"
        );
        assert!(
            !sidebar.iter().any(|message| matches!(
                message,
                Message::Sidebar(crate::ui::sidebar::Message::Wheel(_))
            )),
            "{sidebar:?}"
        );
    }

    #[test]
    fn file_menu_recent_submenu_opens_on_hover_and_triggers_open() {
        let window = Size::new(1360.0, 870.0);
        let (mut app, _) = App::boot(Options::default());
        let first = PathBuf::from("C:/docs/alpha/report.pdf");
        let second = PathBuf::from("C:/docs/beta/slides.pdf");
        app.recent_files = vec![first.clone(), second.clone()];

        // 1. Opening File menu starts with Recent submenu collapsed.
        let _ = app.update(Message::ToggleMore);
        assert!(app.more_open);
        assert!(!app.recent_menu_open);

        let settings = iced::Settings {
            default_font: font(),
            ..iced::Settings::default()
        };

        let move_to = |ui: &mut iced_test::Simulator<'_, Message>, position: Point| {
            ui.point_at(position);
            ui.simulate([iced::Event::Mouse(mouse::Event::CursorMoved { position })]);
        };

        // 2. Hovering the File menu's "最近打开" emits SetRecentMenu(true).
        // The welcome page uses the same words for its section title, so the row
        // is the one directly under "打开…".
        let mut ui = iced_test::Simulator::with_size(settings.clone(), window, app.view());
        let open_item = ui.find("打开…").expect("Open menu item is rendered");
        let open_bounds = open_item.visible_bounds().unwrap();
        let open_center = open_bounds.center();
        let trigger_center = Point::new(open_center.x, open_center.y + open_bounds.height + 3.0);
        move_to(&mut ui, trigger_center);
        let messages: Vec<_> = ui.into_messages().collect();
        assert!(
            messages
                .iter()
                .any(|m| matches!(m, Message::SetRecentMenu(true))),
            "hovering 最近打开 did not open submenu: {messages:?}"
        );

        // 3. With submenu open, recent files appear and clicking one emits OpenRecent.
        let _ = app.update(Message::SetRecentMenu(true));
        assert!(app.recent_menu_open);

        let mut ui = iced_test::Simulator::with_size(settings.clone(), window, app.view());
        let clear_recent = ui
            .find("清除最近记录")
            .expect("clear recent is in the submenu");
        // Welcome cards repeat the filenames. The first submenu row lines up with
        // the trigger and shares its column with "清除最近记录".
        let clear_bounds = clear_recent.visible_bounds().unwrap();
        // Two menu rows and the divider sit between the first file and Clear Recent.
        let pitch = clear_bounds.height + 17.0;
        let entry_center = Point::new(
            clear_bounds.center().x,
            clear_bounds.center().y - 2.0 * pitch - 4.0,
        );
        move_to(&mut ui, trigger_center);
        move_to(
            &mut ui,
            Point::new((trigger_center.x + entry_center.x) * 0.5, entry_center.y),
        );
        move_to(&mut ui, entry_center);
        ui.simulate(iced_test::simulator::click());
        let messages: Vec<_> = ui.into_messages().collect();
        assert!(
            !messages
                .iter()
                .any(|m| matches!(m, Message::SetRecentMenu(false))),
            "moving across hover bridge closed submenu: {messages:?}"
        );
        assert!(
            messages
                .iter()
                .any(|m| matches!(m, Message::OpenRecent(path) if path == &first)),
            "clicking recent entry did not emit OpenRecent: {messages:?}"
        );

        // 4. Hovering another primary item closes the submenu.
        let mut ui = iced_test::Simulator::with_size(settings.clone(), window, app.view());
        move_to(&mut ui, open_center);
        let messages: Vec<_> = ui.into_messages().collect();
        assert!(
            messages
                .iter()
                .any(|m| matches!(m, Message::SetRecentMenu(false))),
            "hovering another item did not close submenu: {messages:?}"
        );

        // 5. Moving completely outside the menu + submenu also closes the submenu.
        let mut ui = iced_test::Simulator::with_size(settings, window, app.view());
        move_to(&mut ui, entry_center);
        move_to(&mut ui, Point::new(900.0, 500.0));
        let messages: Vec<_> = ui.into_messages().collect();
        assert!(
            messages
                .iter()
                .any(|m| matches!(m, Message::SetRecentMenu(false))),
            "exiting menu did not close submenu: {messages:?}"
        );

        // 5. ClearRecentFiles empties the list and Escape closes both menus.
        let _ = app.update(Message::ClearRecentFiles);
        assert!(app.recent_files.is_empty());
        assert!(!app.recent_menu_open);
        let _ = app.update(Message::SetRecentMenu(true));
        assert!(app.recent_menu_open);
        let _ = app.update(Message::Escape);
        assert!(!app.more_open);
        assert!(!app.recent_menu_open);
    }
}

pub mod wheel_gate;
