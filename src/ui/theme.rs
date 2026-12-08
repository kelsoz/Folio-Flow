//! Colours and widget styles.
//!
//! Every surface draws from the [`Palette`] tokens below, so the two themes
//! differ only in these values.

use iced::widget::{button, container, scrollable, text_input};
use iced::{Background, Border, Color, Padding, Shadow, Vector, border, gradient};

pub const EDGE: f32 = 20.0;
pub const SIDEBAR_BOTTOM: f32 = 22.0;
pub const CHROME_HEIGHT: f32 = 54.0;
pub const MAC_EDGE: f32 = 10.0;
pub const MAC_SIDEBAR_GAP: f32 = 8.0;
pub const MAC_SIDEBAR_RADIUS: f32 = 16.0;
pub const MAC_CHROME_HEIGHT: f32 = 40.0;
/// Reserved metrics for the upcoming secondary annotation toolbar row placed
/// directly beneath the primary toolbar capsules.
#[allow(dead_code)]
pub const ANNOTATION_BAR_HEIGHT: f32 = 40.0;
pub const ANNOTATION_BAR_GAP: f32 = 8.0;
pub const TAB_BAR_HEIGHT: f32 = 28.0;
pub const TAB_BAR_INSET: f32 = 2.0;
pub const SIDEBAR_WIDTH: f32 = 222.0;
pub const SIDEBAR_MAX_RATIO: f32 = 0.45;
pub const CONTROL: f32 = 30.0;
pub const CONTROL_RADIUS: f32 = 6.0;
pub const SCROLLBAR_RADIUS: f32 = 4.0;
pub const ROW_RADIUS: f32 = 5.0;
pub const FIELD_RADIUS: f32 = 5.0;
pub const SIDEBAR_ROW_RADIUS: f32 = 7.0;
pub const CARD_RADIUS: f32 = 8.0;
pub const TAB_RADIUS: f32 = 12.0;
pub const TAB_GROUP_RADIUS: f32 = 16.0;
pub const PANEL_RADIUS: f32 = 16.0;
pub const CAPSULE_RADIUS: f32 = 12.0;
pub const PROGRESS_RADIUS: f32 = 2.0;
pub const SLIDER_HANDLE_RADIUS: f32 = 6.0;
pub const PAPER: Color = Color::WHITE;
/// Text roles. Two roles may share a size; each one is its own token so a
/// toast can change without moving the settings rows. Weight stays at the
/// call site, `font()` or `strong()`.
///
/// Interface body: settings rows, outline entries, the find field, dialog copy.
pub const TEXT_UI: f32 = 13.0;
/// Compact chrome: tabs, the document title, menus, and toolbar controls.
pub const TEXT_CHROME: f32 = 12.0;
/// Tooltip shown while a control is hovered.
pub const TEXT_HOVER: f32 = 12.0;
/// Toast message.
pub const TEXT_TOAST: f32 = 13.0;
/// Secondary line: shortcuts, subtitles, indexes, and muted hints.
pub const TEXT_CAPTION: f32 = 11.0;
/// Empty-state heading.
pub const TEXT_TITLE: f32 = 17.0;
/// Dialog title.
pub const TEXT_HEADING: f32 = 19.0;
/// Product name on the about page.
pub const TEXT_WORDMARK: f32 = 23.0;
/// A value set just above body copy, such as a file size or a format mark.
pub const TEXT_EMPHASIS: f32 = 14.0;
/// The primary number in a comparison.
pub const TEXT_READOUT: f32 = 18.0;
/// Fine print inside an annotation popover.
pub const TEXT_FINE: f32 = 10.5;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ChromeStyle {
    #[default]
    Windows,
    MacOs,
}

impl ChromeStyle {
    pub const fn platform_default() -> Self {
        if cfg!(target_os = "macos") {
            Self::MacOs
        } else {
            Self::Windows
        }
    }

    pub const fn radii(self) -> Radii {
        match self {
            Self::Windows => Radii::WINDOWS,
            Self::MacOs => Radii::MACOS,
        }
    }
}

/// Floating-surface translucency, glass-edge, and shadow alpha tokens shared by
/// toolbar capsules, floating cards, and panels.
///
/// Light mode uses a soft translucent glass gradient; dark mode stays 100% solid.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct SurfaceAlpha {
    /// Top gradient stop alpha (`1.0` for solid surfaces).
    pub top: f32,
    /// Mid gradient stop alpha (`1.0` for solid surfaces).
    pub mid: f32,
    /// Bottom gradient stop alpha (`1.0` for solid surfaces).
    pub bottom: f32,
    /// 1 px translucent white glass highlight border alpha.
    pub edge: f32,
    /// Drop-shadow alpha.
    pub shadow: f32,
}

impl SurfaceAlpha {
    pub const LIGHT: Self = Self {
        top: 0.82,
        mid: 0.82 * 0.82,
        bottom: 0.58,
        edge: 0.78,
        shadow: 0.16,
    };

    pub const DARK: Self = Self {
        top: 1.0,
        mid: 1.0,
        bottom: 1.0,
        edge: 0.15,
        shadow: 0.22,
    };

    pub const fn is_solid(self) -> bool {
        self.top >= 1.0 && self.mid >= 1.0 && self.bottom >= 1.0
    }
}

/// Platform-aware corner radii so Windows keeps its crisp Fluent radii while
/// macOS uses full-capsule / concentric large radii matching macOS windows.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Radii {
    pub control: f32,
    pub scrollbar: f32,
    pub row: f32,
    pub field: f32,
    pub sidebar_row: f32,
    pub card: f32,
    pub segment: f32,
    pub tab: f32,
    pub tab_group: f32,
    pub panel: f32,
    pub capsule: f32,
    pub popover: f32,
    pub progress: f32,
    pub slider_handle: f32,
}

impl Radii {
    pub const WINDOWS: Self = Self {
        control: CONTROL_RADIUS,
        scrollbar: SCROLLBAR_RADIUS,
        row: ROW_RADIUS,
        field: FIELD_RADIUS,
        sidebar_row: SIDEBAR_ROW_RADIUS,
        card: CARD_RADIUS,
        segment: 9.0,
        tab: TAB_RADIUS,
        tab_group: TAB_GROUP_RADIUS,
        panel: PANEL_RADIUS,
        capsule: CAPSULE_RADIUS,
        popover: CONTROL_RADIUS,
        progress: PROGRESS_RADIUS,
        slider_handle: SLIDER_HANDLE_RADIUS,
    };

    pub const MACOS: Self = Self {
        control: CONTROL / 2.0,
        scrollbar: SCROLLBAR_RADIUS,
        row: 10.0,
        field: CONTROL / 2.0,
        sidebar_row: SIDEBAR_ROW_RADIUS,
        card: 12.0,
        segment: CONTROL / 2.0 + 3.0,
        tab: 17.0,
        tab_group: 21.0,
        panel: 20.0,
        capsule: MAC_CHROME_HEIGHT / 2.0,
        popover: 14.0,
        progress: 3.0,
        slider_handle: SLIDER_HANDLE_RADIUS,
    };
}

/// Single source of truth for the vertical geometry of the top chrome area
/// (primary toolbar row + optional secondary row such as the upcoming
/// annotation tools bar) and every region positioned beneath it.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct TopChromeLayout {
    /// Outer top margin above the primary toolbar capsules.
    pub top_edge: f32,
    /// Height of the primary toolbar capsules.
    pub primary_height: f32,
    /// Bottom edge of the primary toolbar row (`top_edge + primary_height`).
    pub primary_bottom: f32,
    /// Top edge of an optional secondary toolbar row (e.g. annotation bar).
    pub secondary_top: f32,
    /// Height of the secondary toolbar row (`0.0` when hidden).
    pub secondary_height: f32,
    /// Bottom edge of the top chrome background band; page content and view
    /// transition animations are clipped strictly below this line.
    pub bar_height: f32,
    /// Top edge of non-reader content (such as Organizer and the Find bar).
    pub content_top: f32,
    /// Top edge of the Reader viewport container.
    pub reader_top: f32,
    /// Top edge of the sidebar container.
    pub sidebar_top: f32,
}

impl TopChromeLayout {
    pub fn for_style(style: ChromeStyle, width: f32, secondary_height: f32) -> Self {
        let secondary_height = if secondary_height.is_finite() {
            secondary_height.max(0.0)
        } else {
            0.0
        };
        let extra = if secondary_height > 0.0 {
            ANNOTATION_BAR_GAP + secondary_height
        } else {
            0.0
        };

        match style {
            ChromeStyle::Windows => {
                let top_edge = edge(width);
                let primary_height = chrome_height(width);
                let primary_bottom = top_edge + primary_height;
                let secondary_top = primary_bottom + ANNOTATION_BAR_GAP;
                let sidebar_top = primary_bottom + 28.0;
                let content_top = sidebar_top + extra;
                let reader_top = (content_top + 6.0 - 20.0).max(0.0);
                Self {
                    top_edge,
                    primary_height,
                    primary_bottom,
                    secondary_top,
                    secondary_height,
                    bar_height: reader_top,
                    content_top,
                    reader_top,
                    sidebar_top,
                }
            }
            ChromeStyle::MacOs => {
                let top_edge = MAC_EDGE;
                let primary_height = MAC_CHROME_HEIGHT;
                let primary_bottom = top_edge + primary_height;
                let secondary_top = primary_bottom + ANNOTATION_BAR_GAP;
                let bar_height = primary_bottom + extra + MAC_EDGE;
                Self {
                    top_edge,
                    primary_height,
                    primary_bottom,
                    secondary_top,
                    secondary_height,
                    bar_height,
                    content_top: bar_height,
                    reader_top: bar_height,
                    sidebar_top: MAC_EDGE,
                }
            }
        }
    }

    /// Total height occupied by the top chrome widget (primary row plus the
    /// optional secondary row, excluding the bottom margin above the document).
    pub fn chrome_box_height(self) -> f32 {
        if self.secondary_height > 0.0 {
            self.secondary_top + self.secondary_height
        } else {
            self.primary_bottom
        }
    }
}

pub fn top_chrome_layout(style: ChromeStyle, width: f32, secondary_height: f32) -> TopChromeLayout {
    TopChromeLayout::for_style(style, width, secondary_height)
}

pub fn edge(_width: f32) -> f32 {
    EDGE
}

pub fn edge_for(style: ChromeStyle, width: f32) -> f32 {
    match style {
        ChromeStyle::Windows => edge(width),
        ChromeStyle::MacOs => MAC_EDGE,
    }
}

pub fn chrome_height(_width: f32) -> f32 {
    CHROME_HEIGHT
}

#[cfg(test)]
pub fn content_top(width: f32) -> f32 {
    top_chrome_layout(ChromeStyle::Windows, width, 0.0).content_top
}

#[cfg(test)]
pub fn sidebar_top_for(style: ChromeStyle, width: f32) -> f32 {
    top_chrome_layout(style, width, 0.0).sidebar_top
}

pub fn sidebar_bottom_for(style: ChromeStyle) -> f32 {
    match style {
        ChromeStyle::Windows => SIDEBAR_BOTTOM,
        ChromeStyle::MacOs => MAC_EDGE,
    }
}

pub fn sidebar_edge_for(style: ChromeStyle, width: f32) -> f32 {
    match style {
        ChromeStyle::Windows => edge(width),
        ChromeStyle::MacOs => MAC_EDGE,
    }
}

fn smooth_range(width: f32, start: f32, end: f32) -> f32 {
    let t = ((width - start) / (end - start)).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

pub fn sidebar_width(width: f32) -> f32 {
    let compact = 168.0 + 22.0 * smooth_range(width, 720.0, 900.0);
    compact + (SIDEBAR_WIDTH - 190.0) * smooth_range(width, 940.0, 1100.0)
}

/// Minimum (responsive default) and maximum sidebar widths for a window width.
pub fn sidebar_width_bounds(window_width: f32) -> (f32, f32) {
    let min = sidebar_width(window_width);
    let max = (window_width * SIDEBAR_MAX_RATIO).max(min);
    (min, max)
}

/// Effective sidebar width, clamping an optional user-selected width into the
/// valid bounds for `window_width`.
pub fn effective_sidebar_width(window_width: f32, custom_width: Option<f32>) -> f32 {
    let (min, max) = sidebar_width_bounds(window_width);
    custom_width
        .filter(|width| width.is_finite())
        .map_or(min, |width| width.clamp(min, max))
}

/// The viewer is centred inside its bounds. These insets place the paper at
/// the V2 design coordinates and reserve space for the animated sidebar.
#[cfg(test)]
pub fn reader_insets(
    width: f32,
    sidebar_progress: f32,
    custom_sidebar_width: Option<f32>,
) -> Padding {
    reader_insets_for(
        ChromeStyle::Windows,
        width,
        sidebar_progress,
        custom_sidebar_width,
    )
}

#[cfg(test)]
pub fn reader_insets_for(
    style: ChromeStyle,
    width: f32,
    sidebar_progress: f32,
    custom_sidebar_width: Option<f32>,
) -> Padding {
    reader_insets_with_top(
        style,
        width,
        sidebar_progress,
        custom_sidebar_width,
        top_chrome_layout(style, width, 0.0),
    )
}

pub fn reader_insets_with_top(
    style: ChromeStyle,
    width: f32,
    sidebar_progress: f32,
    custom_sidebar_width: Option<f32>,
    top_layout: TopChromeLayout,
) -> Padding {
    if style == ChromeStyle::MacOs {
        let progress = sidebar_progress.clamp(0.0, 1.0);
        let sidebar =
            (MAC_EDGE + effective_sidebar_width(width, custom_sidebar_width) + MAC_SIDEBAR_GAP)
                * progress;
        return Padding {
            left: sidebar,
            right: 0.0,
            top: top_layout.reader_top,
            bottom: 0.0,
        };
    }

    let (base_open_left, right) = if width < 850.0 {
        (204.0, 20.0)
    } else if width < 1020.0 {
        (238.0, 24.0)
    } else {
        (280.0, 36.0)
    };
    let extra = effective_sidebar_width(width, custom_sidebar_width) - sidebar_width(width);
    let open_left = base_open_left + extra;
    let progress = sidebar_progress.clamp(0.0, 1.0);
    let left = right + (open_left - right) * progress;

    Padding {
        left: (left - 24.0_f32).max(0.0),
        right: (right - 24.0_f32).max(0.0),
        top: top_layout.reader_top,
        bottom: 0.0,
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Palette {
    pub is_dark: bool,
    pub chrome: ChromeStyle,
    /// Behind the pages.
    pub canvas: Color,
    /// Toolbar and sidebar.
    pub surface: Color,
    /// Floating top capsules.
    pub toolbar: Color,
    /// Inputs and popovers sitting on a surface.
    pub raised: Color,
    pub hover: Color,
    pub pressed: Color,
    pub border: Color,
    pub text: Color,
    pub muted: Color,
    pub faint: Color,
    pub accent: Color,
    pub on_accent: Color,
    /// Selected rows and toggled buttons.
    pub accent_soft: Color,
    /// Restrained active/selected card fill shared by sidebar and organizer thumbnails
    /// (decoupled from toolbar icon `accent` so large thumbnail cards stay subtle).
    pub thumbnail_active: Color,
    /// Subtle hover fill shared by sidebar and organizer thumbnails (distinct from
    /// `thumbnail_active` so active vs. hovered hierarchy stays clear in both themes).
    pub thumbnail_hover: Color,
    pub selection: Color,
    /// Search matches, and the one the reader is on. Both sit on the paper,
    /// which is white in either theme.
    pub found: Color,
    pub found_current: Color,
    pub danger: Color,
    pub shadow: Color,
    pub scrollbar: Color,
}

const fn rgb(hex: u32) -> Color {
    rgba(hex, 1.0)
}

const fn rgba(hex: u32, a: f32) -> Color {
    Color {
        r: ((hex >> 16) & 0xff) as f32 / 255.0,
        g: ((hex >> 8) & 0xff) as f32 / 255.0,
        b: (hex & 0xff) as f32 / 255.0,
        a,
    }
}

/// Canonical dark-mode system blue (`#0A84FF`).
pub const SYSTEM_BLUE_DARK: Color = rgb(0x0a84ff);
/// Canonical light-mode / PDF-canvas system blue (`#007AFF`).
pub const SYSTEM_BLUE_LIGHT: Color = rgb(0x007aff);
/// Subtle 1px light rim on dark translucent chrome surfaces.
const DARK_GLASS_RIM: Color = rgba(0xffffff, 0.14);

impl Palette {
    pub const DARK: Self = Self {
        is_dark: true,
        chrome: ChromeStyle::Windows,
        canvas: rgb(0x242526),
        surface: rgb(0x2b2c2d),
        toolbar: rgb(0x303132),
        raised: rgb(0x363738),
        hover: rgb(0x414244),
        pressed: rgb(0x4a4b4d),
        border: rgb(0x424345),
        text: rgb(0xececed),
        muted: rgb(0xc2c3c5),
        faint: rgb(0x9c9da0),
        accent: rgb(0xc4c6cc),
        on_accent: rgb(0x222325),
        accent_soft: rgb(0x3b3c3f),
        thumbnail_active: rgb(0x434549),
        thumbnail_hover: rgb(0x353639),
        selection: Color {
            a: 0.34,
            ..SYSTEM_BLUE_DARK
        },
        found: rgba(0xffc400, 0.40),
        found_current: rgba(0xff7a00, 0.58),
        danger: rgb(0xff645b),
        shadow: rgba(0x000000, 0.36),
        scrollbar: rgb(0x505154),
    };

    pub const LIGHT: Self = Self {
        is_dark: false,
        chrome: ChromeStyle::Windows,
        canvas: rgb(0xe5e5e7),
        surface: rgb(0xf4f4f5),
        toolbar: rgb(0xf4f4f5),
        raised: rgb(0xebebed),
        hover: rgb(0xdedee1),
        pressed: rgb(0xd2d2d6),
        border: rgb(0xc9c9cd),
        text: rgb(0x202123),
        muted: rgb(0x626268),
        faint: rgb(0x8a8a90),
        accent: rgb(0x303135),
        on_accent: rgb(0xffffff),
        accent_soft: rgb(0xd8d8dc),
        thumbnail_active: rgb(0xd8d8dc),
        thumbnail_hover: rgb(0xe4e4e7),
        selection: Color {
            a: 0.28,
            ..SYSTEM_BLUE_LIGHT
        },
        found: rgba(0xffc400, 0.40),
        found_current: rgba(0xff7a00, 0.58),
        danger: rgb(0xc9423b),
        shadow: rgba(0x202123, 0.18),
        scrollbar: rgb(0xa6a6ac),
    };

    pub const fn with_chrome(mut self, chrome: ChromeStyle) -> Self {
        self.chrome = chrome;
        self
    }

    pub const fn radii(self) -> Radii {
        self.chrome.radii()
    }

    pub const fn surface_alpha(self) -> SurfaceAlpha {
        if self.is_dark {
            SurfaceAlpha::DARK
        } else {
            SurfaceAlpha::LIGHT
        }
    }

    pub const fn with_accent(mut self, accent: crate::preferences::AccentStyle) -> Self {
        match accent {
            crate::preferences::AccentStyle::Default => self,
            crate::preferences::AccentStyle::Blue => {
                if self.is_dark {
                    self.accent = SYSTEM_BLUE_DARK;
                    self.on_accent = rgb(0xffffff);
                    self.accent_soft = Color {
                        a: 0.22,
                        ..SYSTEM_BLUE_DARK
                    };
                    self.thumbnail_active = Color {
                        a: 0.26,
                        ..SYSTEM_BLUE_DARK
                    };
                    self.selection = Color {
                        a: 0.32,
                        ..SYSTEM_BLUE_DARK
                    };
                } else {
                    self.accent = SYSTEM_BLUE_LIGHT;
                    self.on_accent = rgb(0xffffff);
                    self.accent_soft = Color {
                        a: 0.16,
                        ..SYSTEM_BLUE_LIGHT
                    };
                    self.thumbnail_active = Color {
                        a: 0.16,
                        ..SYSTEM_BLUE_LIGHT
                    };
                    self.selection = Color {
                        a: 0.26,
                        ..SYSTEM_BLUE_LIGHT
                    };
                }
                self
            }
        }
    }

    pub fn iced(&self, language: crate::i18n::Language) -> iced::Theme {
        iced::Theme::custom(
            if self.is_dark {
                language.pick("Folio Flow 暗色", "Folio Flow Dark")
            } else {
                language.pick("Folio Flow 亮色", "Folio Flow Light")
            }
            .to_string(),
            iced::theme::Palette {
                background: self.canvas,
                text: self.text,
                primary: self.accent,
                success: self.accent,
                warning: self.danger,
                danger: self.danger,
            },
        )
    }
}

pub fn canvas(palette: Palette) -> container::Style {
    container::Style {
        background: Some(palette.canvas.into()),
        text_color: Some(palette.text),
        ..container::Style::default()
    }
}

/// Shared thumbnail card fill and page-number label color for both the
/// navigation sidebar and the page organizer view.
pub fn thumbnail_card_colors(
    palette: Palette,
    active: bool,
    hovered: bool,
) -> (Option<Color>, Color) {
    if active {
        (Some(palette.thumbnail_active), palette.text)
    } else if hovered {
        (Some(palette.thumbnail_hover), palette.text)
    } else {
        (None, palette.muted)
    }
}

fn glass_edge(palette: Palette) -> Color {
    rgba(0xffffff, palette.surface_alpha().edge)
}

fn floating_shadow(palette: Palette) -> Shadow {
    Shadow {
        color: Color {
            a: palette.surface_alpha().shadow,
            ..palette.shadow
        },
        offset: Vector::new(0.0, if palette.is_dark { 4.0 } else { 7.0 }),
        blur_radius: if palette.is_dark { 28.0 } else { 24.0 },
    }
}

fn glass_background(palette: Palette) -> Background {
    let alpha = palette.surface_alpha();
    if alpha.is_solid() {
        return palette.toolbar.into();
    }
    let glass = gradient::Linear::new(90.0_f32.to_radians())
        .add_stop(
            0.0,
            Color {
                a: alpha.top,
                ..palette.toolbar
            },
        )
        .add_stop(
            0.48,
            Color {
                a: alpha.mid,
                ..palette.toolbar
            },
        )
        .add_stop(
            1.0,
            Color {
                a: alpha.bottom,
                ..palette.toolbar
            },
        );
    Background::Gradient(glass.into())
}

fn floating_surface(palette: Palette, radius: f32) -> container::Style {
    container::Style {
        background: Some(glass_background(palette)),
        text_color: Some(palette.text),
        border: Border {
            color: glass_edge(palette),
            width: 1.0,
            radius: border::radius(radius),
        },
        shadow: floating_shadow(palette),
        snap: false,
    }
}

pub fn capsule(palette: Palette) -> container::Style {
    floating_surface(palette, palette.radii().capsule)
}

/// Outer radius of the floating document tab bar: full capsule on macOS,
/// compact rounded card on Windows.
pub const fn tab_bar_radius(chrome: ChromeStyle) -> f32 {
    match chrome {
        ChromeStyle::MacOs => TAB_BAR_HEIGHT / 2.0,
        ChromeStyle::Windows => CARD_RADIUS,
    }
}

/// Inner radius of an individual tab item, concentric with [`tab_bar_radius`].
pub const fn tab_item_radius(chrome: ChromeStyle) -> f32 {
    match chrome {
        ChromeStyle::MacOs => (TAB_BAR_HEIGHT - TAB_BAR_INSET * 2.0) / 2.0,
        ChromeStyle::Windows => CONTROL_RADIUS,
    }
}

/// Canonical 0.75px hairline ring around circular color swatches.
pub const fn swatch_ring(palette: Palette) -> Color {
    if palette.is_dark {
        rgba(0xffffff, 0.15)
    } else {
        rgba(0x000000, 0.15)
    }
}

/// Canonical elevated shadow for active segmented / tab pills.
pub fn pill_shadow(palette: Palette) -> Shadow {
    Shadow {
        color: Color {
            a: if palette.is_dark { 0.20 } else { 0.08 },
            ..palette.shadow
        },
        offset: Vector::new(0.0, 1.0),
        blur_radius: 4.0,
    }
}

/// Semi-transparent frosted track for the floating canvas-width document tab bar.
pub fn tab_bar(palette: Palette) -> container::Style {
    let bg_alpha = if palette.is_dark { 0.80 } else { 0.78 };
    let border_color = if palette.is_dark {
        DARK_GLASS_RIM
    } else {
        glass_edge(palette)
    };
    container::Style {
        background: Some(
            Color {
                a: bg_alpha,
                ..palette.toolbar
            }
            .into(),
        ),
        text_color: Some(palette.text),
        border: Border {
            color: border_color,
            width: 1.0,
            radius: border::radius(tab_bar_radius(palette.chrome)),
        },
        shadow: floating_shadow(palette),
        snap: false,
    }
}

/// Individual tab pill button inside [`tab_bar`]:
/// - Active tab uses the theme's `accent_soft` highlight token + subtle crisp rim;
/// - Inactive hovered tab uses a secondary highlight derived from `hover`.
pub fn tab_item(palette: Palette, status: button::Status, active: bool) -> button::Style {
    let radius = tab_item_radius(palette.chrome);
    if active {
        if palette.chrome == ChromeStyle::Windows {
            return button::Style {
                background: Some(palette.accent.into()),
                text_color: palette.on_accent,
                border: Border {
                    radius: border::radius(radius),
                    ..Border::default()
                },
                ..button::Style::default()
            };
        }
        let border_color = if palette.is_dark {
            DARK_GLASS_RIM
        } else {
            rgba(0xffffff, 0.65)
        };
        return button::Style {
            background: Some(palette.accent_soft.into()),
            text_color: palette.text,
            border: Border {
                color: border_color,
                width: 1.0,
                radius: border::radius(radius),
            },
            shadow: pill_shadow(palette),
            snap: false,
        };
    }

    let (background, text_color) = match status {
        button::Status::Pressed => (Some(palette.pressed), palette.text),
        button::Status::Hovered => (
            Some(Color {
                a: if palette.is_dark { 0.52 } else { 0.58 },
                ..palette.hover
            }),
            palette.text,
        ),
        _ => (None, palette.muted),
    };

    button::Style {
        background: background.map(Background::Color),
        text_color,
        border: Border {
            color: Color::TRANSPARENT,
            width: 0.0,
            radius: border::radius(radius),
        },
        ..button::Style::default()
    }
}

fn composite_over(fg: Color, bg: Color) -> Color {
    let a = fg.a.clamp(0.0, 1.0);
    Color {
        r: fg.r * a + bg.r * (1.0 - a),
        g: fg.g * a + bg.g * (1.0 - a),
        b: fg.b * a + bg.b * (1.0 - a),
        a: 1.0,
    }
}

/// Returns the opaque surface color matching [`tab_item`] over its tab track,
/// used as the right-edge fade-out color for overflowing tab titles.
pub fn tab_fade_color(palette: Palette, status: button::Status, active: bool) -> Color {
    if active {
        return match palette.chrome {
            ChromeStyle::Windows => palette.accent,
            ChromeStyle::MacOs => composite_over(palette.accent_soft, palette.toolbar),
        };
    }
    match status {
        button::Status::Pressed => composite_over(palette.pressed, palette.toolbar),
        button::Status::Hovered => composite_over(
            Color {
                a: if palette.is_dark { 0.52 } else { 0.58 },
                ..palette.hover
            },
            palette.toolbar,
        ),
        _ => palette.toolbar,
    }
}

/// Floating tool popover card (such as the annotation property inspector) that sits
/// directly beside a [`capsule`] toolbar: shares the exact capsule corner radius
/// (including macOS's larger capsule radius), [`SurfaceAlpha`] translucency/solidity,
/// glass highlight edge, and floating shadow.
pub fn floating_card(palette: Palette) -> container::Style {
    floating_surface(palette, palette.radii().capsule)
}

pub fn dialog(palette: Palette, progress: f32) -> container::Style {
    let mut style = floating_surface(palette, palette.radii().panel);
    style.background = Some(
        Color {
            a: 1.0,
            ..palette.surface
        }
        .into(),
    );
    style.border.color.a *= progress;
    style.shadow.color.a *= progress;
    style
}

pub fn floating_panel(palette: Palette) -> container::Style {
    let mut style = floating_surface(palette, palette.radii().panel);
    if palette.is_dark {
        style.background = Some(palette.surface.into());
    }
    style
}

/// Floating inset sidebar surface on macOS, sharing the solid palette,
/// 1 px border, and shadow language of Windows floating panels.
pub fn macos_sidebar_panel(palette: Palette) -> container::Style {
    let mut style = floating_surface(palette, MAC_SIDEBAR_RADIUS);
    style.background = Some(palette.surface.into());
    style
}

/// Subtle, icon-only header button for macOS sidebar top controls, driven by
/// shared [`Palette`] tokens.
pub fn macos_sidebar_button(
    palette: Palette,
    status: button::Status,
    highlighted: bool,
) -> button::Style {
    let bg = match status {
        button::Status::Pressed => Some(palette.pressed),
        button::Status::Hovered => Some(palette.hover),
        _ if highlighted => Some(palette.accent_soft),
        _ => None,
    };

    button::Style {
        background: bg.map(Background::Color),
        text_color: match status {
            button::Status::Disabled => palette.faint,
            _ if highlighted => palette.text,
            _ => palette.muted,
        },
        border: border::rounded(palette.radii().sidebar_row),
        ..button::Style::default()
    }
}

/// A one pixel rule.
pub fn rule(palette: Palette) -> container::Style {
    container::Style {
        background: Some(palette.border.into()),
        ..container::Style::default()
    }
}

/// Crisp, clearly legible divider color for floating toolbars, tab strips, and
/// annotation rails on both Windows and macOS (light and dark).
pub fn toolbar_divider_color(palette: Palette) -> Color {
    if palette.is_dark {
        rgba(0xffffff, 0.22)
    } else {
        rgba(0x202123, 0.22)
    }
}

/// A 1 px divider styled specifically for floating toolbars and capsules.
pub fn toolbar_divider(palette: Palette) -> container::Style {
    container::Style {
        background: Some(toolbar_divider_color(palette).into()),
        ..container::Style::default()
    }
}

/// Tooltips, toasts and other floating surfaces.
pub fn popover(palette: Palette) -> container::Style {
    container::Style {
        background: Some(palette.raised.into()),
        text_color: Some(palette.text),
        border: Border {
            color: palette.border,
            width: 1.0,
            radius: border::radius(palette.radii().popover),
        },
        shadow: Shadow {
            color: palette.shadow,
            offset: Vector::new(0.0, 4.0),
            blur_radius: 16.0,
        },
        ..container::Style::default()
    }
}

/// A flat button that only shows a background on interaction, or when
/// `active` (a toggled state).
pub fn ghost_button(palette: Palette, status: button::Status, active: bool) -> button::Style {
    let background = match status {
        button::Status::Pressed if active => Some(palette.accent),
        button::Status::Pressed => Some(palette.pressed),
        button::Status::Hovered if active => Some(palette.accent),
        button::Status::Hovered => Some(palette.hover),
        _ if active => Some(palette.accent),
        _ => None,
    };

    button::Style {
        background: background.map(Background::Color),
        text_color: match status {
            button::Status::Disabled => palette.faint,
            _ if active => palette.on_accent,
            _ => palette.text,
        },
        border: border::rounded(palette.radii().control),
        ..button::Style::default()
    }
}

/// A recent-file tile: quiet at rest, lifted and edged when the pointer is over it.
pub fn recent_card(palette: Palette, status: button::Status) -> button::Style {
    let (background, border_color, shadow) = match status {
        button::Status::Pressed => (palette.pressed, palette.accent, palette.shadow),
        button::Status::Hovered => (palette.hover, palette.accent, palette.shadow),
        button::Status::Disabled => (palette.surface, palette.border, Color::TRANSPARENT),
        _ => (
            palette.raised,
            palette.border,
            Color {
                a: palette.shadow.a * 0.28,
                ..palette.shadow
            },
        ),
    };
    let lifted = matches!(status, button::Status::Hovered | button::Status::Pressed);

    button::Style {
        background: Some(background.into()),
        text_color: match status {
            button::Status::Disabled => palette.faint,
            _ => palette.text,
        },
        border: Border {
            color: border_color,
            width: 1.0,
            radius: border::radius(palette.radii().popover),
        },
        shadow: Shadow {
            color: shadow,
            offset: Vector::new(0.0, if lifted { 3.0 } else { 1.0 }),
            blur_radius: if lifted { 14.0 } else { 3.0 },
        },
        ..button::Style::default()
    }
}

/// Corner control on a welcome recent card. The card only mounts it while hovered.
pub fn recent_card_remove(palette: Palette, status: button::Status) -> button::Style {
    let background = match status {
        button::Status::Pressed => palette.pressed,
        button::Status::Hovered => palette.hover,
        _ => Color {
            a: if palette.is_dark { 0.72 } else { 0.88 },
            ..palette.surface
        },
    };
    button::Style {
        background: Some(background.into()),
        text_color: palette.text,
        border: Border {
            color: palette.border,
            width: 1.0,
            radius: border::radius(11.0),
        },
        ..button::Style::default()
    }
}

pub fn ghost_button_motion(
    palette: Palette,
    status: button::Status,
    active: bool,
    hover: f32,
) -> button::Style {
    let hover = hover.clamp(0.0, 1.0);
    let mut style = ghost_button(palette, status, active);

    let hover = if matches!(status, button::Status::Hovered | button::Status::Pressed) {
        hover.max(0.35)
    } else {
        hover
    };
    if active {
        let base = palette.accent;
        style.background = Some(
            Color {
                r: base.r + (palette.text.r - base.r) * hover * 0.12,
                g: base.g + (palette.text.g - base.g) * hover * 0.12,
                b: base.b + (palette.text.b - base.b) * hover * 0.12,
                a: base.a,
            }
            .into(),
        );
    } else {
        style.background = Some(
            match status {
                button::Status::Pressed => palette.pressed,
                _ => Color {
                    a: palette.hover.a * hover,
                    ..palette.hover
                },
            }
            .into(),
        );
    }
    style.border.color = Color {
        a: 0.14 * hover,
        ..palette.text
    };
    style.shadow = Shadow {
        color: Color {
            a: palette.shadow.a * 0.24 * hover,
            ..palette.shadow
        },
        offset: Vector::new(0.0, 1.5 * hover),
        blur_radius: 10.0 * hover,
    };

    style
}

pub fn primary_button(palette: Palette, status: button::Status) -> button::Style {
    let background = match status {
        button::Status::Hovered => iced::theme::palette::mix(palette.accent, palette.text, 0.12),
        button::Status::Pressed => iced::theme::palette::mix(palette.accent, palette.canvas, 0.15),
        _ => palette.accent,
    };

    button::Style {
        background: Some(background.into()),
        text_color: palette.on_accent,
        border: border::rounded(palette.radii().control),
        ..button::Style::default()
    }
}

/// A full-width row in a list.
pub fn row_button(palette: Palette, status: button::Status, active: bool) -> button::Style {
    let mut style = ghost_button(palette, status, false);
    if active {
        style.background = Some(palette.accent_soft.into());
        style.text_color = palette.text;
    }
    style.border = border::rounded(palette.radii().row);
    style
}

pub fn input(palette: Palette, status: text_input::Status) -> text_input::Style {
    let focused = matches!(status, text_input::Status::Focused { .. });

    text_input::Style {
        background: if focused {
            palette.raised.into()
        } else {
            palette.hover.into()
        },
        border: Border {
            color: if focused {
                palette.accent
            } else {
                Color::TRANSPARENT
            },
            width: 1.0,
            radius: border::radius(palette.radii().field),
        },
        icon: palette.muted,
        placeholder: palette.faint,
        value: palette.text,
        selection: palette.selection,
    }
}

/// Canonical slider style shared across the top chrome (zoom / organizer grid)
/// and annotation property cards, with tactile thumb swell on hover and drag.
pub fn slider(
    palette: Palette,
    status: iced::widget::slider::Status,
) -> iced::widget::slider::Style {
    use iced::widget::slider;

    let base_radius = palette.radii().slider_handle;
    let radius = match status {
        slider::Status::Active => base_radius,
        slider::Status::Hovered => base_radius * 1.14,
        slider::Status::Dragged => base_radius * 1.26,
    };
    slider::Style {
        rail: slider::Rail {
            backgrounds: (
                palette.accent.into(),
                Color {
                    a: if palette.is_dark { 0.24 } else { 0.18 },
                    ..palette.text
                }
                .into(),
            ),
            width: 3.0,
            border: border::rounded(1.5),
        },
        handle: slider::Handle {
            shape: slider::HandleShape::Circle { radius },
            background: palette.accent.into(),
            border_width: if status == slider::Status::Dragged {
                1.5
            } else {
                0.0
            },
            border_color: if status == slider::Status::Dragged {
                Color {
                    a: 0.35,
                    ..palette.on_accent
                }
            } else {
                Color::TRANSPARENT
            },
        },
    }
}

#[allow(dead_code)]
pub fn toggle(
    palette: Palette,
    status: iced::widget::toggler::Status,
) -> iced::widget::toggler::Style {
    use iced::widget::toggler::{Status, Style};
    let on = match status {
        Status::Active { is_toggled }
        | Status::Hovered { is_toggled }
        | Status::Disabled { is_toggled } => is_toggled,
    };
    Style {
        background: if on {
            palette.accent
        } else if matches!(status, Status::Hovered { .. }) {
            palette.pressed
        } else {
            palette.hover
        }
        .into(),
        foreground: if on { palette.on_accent } else { palette.muted }.into(),
        background_border_width: 0.0,
        background_border_color: Color::TRANSPARENT,
        foreground_border_width: 0.0,
        foreground_border_color: Color::TRANSPARENT,
        text_color: Some(palette.text),
        border_radius: None,
        padding_ratio: 0.14,
    }
}

pub fn scroller(palette: Palette, status: scrollable::Status) -> scrollable::Style {
    let engaged = matches!(
        status,
        scrollable::Status::Hovered {
            is_vertical_scrollbar_hovered: true,
            ..
        } | scrollable::Status::Dragged { .. }
    );

    let rail = scrollable::Rail {
        background: None,
        border: Border::default(),
        scroller: scrollable::Scroller {
            background: if engaged {
                Color {
                    a: palette.scrollbar.a * 1.6,
                    ..palette.scrollbar
                }
            } else {
                palette.scrollbar
            }
            .into(),
            border: border::rounded(palette.radii().scrollbar),
        },
    };

    scrollable::Style {
        container: container::Style::default(),
        vertical_rail: rail,
        horizontal_rail: rail,
        gap: None,
        auto_scroll: scrollable::AutoScroll {
            background: palette.raised.into(),
            border: border::rounded(palette.radii().control)
                .color(palette.border)
                .width(1.0),
            shadow: Shadow::default(),
            icon: palette.muted,
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn all_toolbar_button_states_receive_hover_feedback() {
        for palette in [Palette::DARK, Palette::LIGHT] {
            for status in [button::Status::Active, button::Status::Disabled] {
                for active in [false, true] {
                    let idle = ghost_button_motion(palette, status, active, 0.0);
                    let hovered = ghost_button_motion(palette, status, active, 1.0);
                    assert_ne!(idle.background, hovered.background);
                    assert!(hovered.border.color.a > idle.border.color.a);
                    if status == button::Status::Disabled {
                        assert_eq!(hovered.text_color, palette.faint);
                    }
                }
            }
        }
    }

    #[test]
    fn dialog_keeps_its_background_while_its_text_is_visible() {
        for palette in [Palette::DARK, Palette::LIGHT] {
            for progress in [0.0, 0.01, 0.5, 1.0] {
                assert_eq!(
                    dialog(palette, progress).background,
                    Some(
                        Color {
                            a: 1.0,
                            ..palette.surface
                        }
                        .into()
                    )
                );
            }
        }
    }

    #[test]
    fn dark_canvas_uses_the_requested_tone() {
        assert_eq!(Palette::DARK.canvas, rgb(0x242526));
    }

    #[test]
    fn dark_active_buttons_use_a_muted_highlight() {
        assert_eq!(Palette::DARK.accent, rgb(0xc4c6cc));
    }

    #[test]
    fn reader_preview_grows_when_the_sidebar_collapses() {
        let open = reader_insets(1360.0, 1.0, None);
        let closed = reader_insets(1360.0, 0.0, None);

        assert!(closed.left < open.left);
        assert_eq!(closed.right, open.right);
    }

    #[test]
    fn dark_floating_surfaces_use_solid_fills_on_windows() {
        assert_eq!(
            capsule(Palette::DARK).background,
            Some(Palette::DARK.toolbar.into())
        );
        assert_eq!(
            floating_panel(Palette::DARK).background,
            Some(Palette::DARK.surface.into())
        );
        assert_eq!(
            dialog(Palette::DARK, 1.0).background,
            Some(
                Color {
                    a: 1.0,
                    ..Palette::DARK.surface
                }
                .into()
            )
        );
    }

    #[test]
    fn macos_floating_capsules_match_windows_surface_colors_and_edges() {
        for base in [Palette::DARK, Palette::LIGHT] {
            let win = capsule(base.with_chrome(ChromeStyle::Windows));
            let mac = capsule(base.with_chrome(ChromeStyle::MacOs));

            assert_eq!(mac.background, win.background);
            assert_eq!(mac.border.color, win.border.color);
            assert_eq!(mac.border.width, win.border.width);
            assert_eq!(mac.shadow, win.shadow);
        }
    }

    #[test]
    fn chrome_metrics_do_not_jump_at_breakpoints() {
        for width in [560.0, 849.9, 850.0, 850.1, 1019.9, 1020.0, 1279.0] {
            assert_eq!(edge(width), EDGE);
            assert_eq!(chrome_height(width), CHROME_HEIGHT);
            assert_eq!(content_top(width), 102.0);
        }
    }

    #[test]
    fn sidebar_width_changes_continuously() {
        for width in [720.0, 850.0, 900.0, 940.0, 1020.0, 1100.0] {
            let before = sidebar_width(width - 0.1);
            let after = sidebar_width(width + 0.1);

            assert!((after - before).abs() < 0.1, "{width}: {before} -> {after}");
        }
    }

    #[test]
    fn sidebar_width_bounds_and_reader_insets_track_custom_width() {
        let (min, max) = sidebar_width_bounds(1360.0);
        assert_eq!(min, SIDEBAR_WIDTH);
        assert!((max - 1360.0 * SIDEBAR_MAX_RATIO).abs() < 0.01);

        assert_eq!(effective_sidebar_width(1360.0, None), min);
        assert_eq!(effective_sidebar_width(1360.0, Some(100.0)), min);
        assert_eq!(effective_sidebar_width(1360.0, Some(999.0)), max);
        assert_eq!(effective_sidebar_width(1360.0, Some(f32::NAN)), min);
        assert_eq!(
            effective_sidebar_width(800.0, Some(500.0)),
            800.0 * SIDEBAR_MAX_RATIO
        );

        let default_open = reader_insets(1360.0, 1.0, None);
        let wider_open = reader_insets(1360.0, 1.0, Some(360.0));
        assert!(((wider_open.left - default_open.left) - (360.0 - SIDEBAR_WIDTH)).abs() < 0.01);
        assert_eq!(wider_open.right, default_open.right);

        assert_eq!(
            reader_insets(1360.0, 0.0, Some(360.0)),
            reader_insets(1360.0, 0.0, None)
        );
    }

    #[test]
    fn floating_panel_shares_the_capsule_edge_and_shadow() {
        let capsule = capsule(Palette::DARK);
        let panel = floating_panel(Palette::DARK);

        assert_eq!(panel.border.color, capsule.border.color);
        assert_eq!(panel.border.width, capsule.border.width);
        assert_eq!(panel.shadow.color, capsule.shadow.color);
        assert_eq!(panel.shadow.offset, capsule.shadow.offset);
        assert_eq!(panel.shadow.blur_radius, capsule.shadow.blur_radius);
    }

    #[test]
    fn floating_card_matches_capsule_radius_edge_and_shadow_across_themes() {
        assert!(!Palette::LIGHT.surface_alpha().is_solid());
        assert!(Palette::DARK.surface_alpha().is_solid());

        for base in [Palette::LIGHT, Palette::DARK] {
            for chrome in [ChromeStyle::Windows, ChromeStyle::MacOs] {
                let palette = base.with_chrome(chrome);
                let cap = capsule(palette);
                let card = floating_card(palette);

                assert_eq!(card.background, cap.background);
                assert_eq!(card.border, cap.border);
                assert_eq!(card.shadow, cap.shadow);
            }
            let win_card = floating_card(base.with_chrome(ChromeStyle::Windows));
            let mac_card = floating_card(base.with_chrome(ChromeStyle::MacOs));
            assert_eq!(
                win_card.border.radius,
                border::radius(Radii::WINDOWS.capsule)
            );
            assert_eq!(mac_card.border.radius, border::radius(Radii::MACOS.capsule));
            assert!(mac_card.border.radius.top_left > win_card.border.radius.top_left);
        }
    }

    #[test]
    fn macos_radii_use_concentric_capsule_geometry_while_windows_stays_unchanged() {
        let win = Palette::DARK.with_chrome(ChromeStyle::Windows);
        let mac = Palette::DARK.with_chrome(ChromeStyle::MacOs);

        assert_eq!(win.radii(), Radii::WINDOWS);
        assert_eq!(mac.radii(), Radii::MACOS);

        assert_eq!(capsule(win).border.radius, border::radius(CAPSULE_RADIUS));
        assert_eq!(
            capsule(mac).border.radius,
            border::radius(MAC_CHROME_HEIGHT / 2.0)
        );
        assert_eq!(
            ghost_button(mac, button::Status::Active, false)
                .border
                .radius,
            border::radius(CONTROL / 2.0)
        );
        assert_eq!(
            input(mac, text_input::Status::Active).border.radius,
            border::radius(CONTROL / 2.0)
        );
        assert!(mac.radii().panel > win.radii().panel);
        assert_eq!(sidebar_top_for(ChromeStyle::MacOs, 1360.0), MAC_EDGE);
        assert_eq!(sidebar_edge_for(ChromeStyle::MacOs, 1360.0), MAC_EDGE);
        assert_eq!(sidebar_bottom_for(ChromeStyle::MacOs), MAC_EDGE);
        assert_eq!(
            sidebar_top_for(ChromeStyle::Windows, 1360.0),
            content_top(1360.0)
        );
    }

    #[test]
    fn top_chrome_layout_shifts_all_regions_for_secondary_annotation_bar() {
        let delta = ANNOTATION_BAR_GAP + ANNOTATION_BAR_HEIGHT;

        let win_base = top_chrome_layout(ChromeStyle::Windows, 1360.0, 0.0);
        let win_ann = top_chrome_layout(ChromeStyle::Windows, 1360.0, ANNOTATION_BAR_HEIGHT);
        assert_eq!(win_ann.primary_bottom, win_base.primary_bottom);
        assert_eq!(
            win_ann.chrome_box_height(),
            win_base.chrome_box_height() + delta
        );
        assert_eq!(win_ann.bar_height, win_base.bar_height + delta);
        assert_eq!(win_ann.reader_top, win_base.reader_top + delta);
        assert_eq!(win_ann.content_top, win_base.content_top + delta);
        // The left navigation sidebar stays anchored; the secondary bar spans the canvas beside it.
        assert_eq!(win_ann.sidebar_top, win_base.sidebar_top);

        let mac_base = top_chrome_layout(ChromeStyle::MacOs, 1360.0, 0.0);
        let mac_ann = top_chrome_layout(ChromeStyle::MacOs, 1360.0, ANNOTATION_BAR_HEIGHT);
        assert_eq!(mac_base.bar_height - mac_base.primary_bottom, MAC_EDGE);
        assert_eq!(mac_ann.primary_bottom, mac_base.primary_bottom);
        assert_eq!(
            mac_ann.chrome_box_height(),
            mac_base.chrome_box_height() + delta
        );
        assert_eq!(mac_ann.bar_height, mac_base.bar_height + delta);
        assert_eq!(mac_ann.reader_top, mac_base.reader_top + delta);
        assert_eq!(mac_ann.content_top, mac_base.content_top + delta);
        // On macOS the floating inset sidebar remains full-height beside the annotation bar.
        assert_eq!(mac_ann.sidebar_top, MAC_EDGE);
    }
}
