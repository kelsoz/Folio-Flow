//! Shared export/compression panel and its options.
use iced::widget::{
    Button, button, column, container, mouse_area, opaque, row, scrollable, space, stack, text,
};
use iced::{Center, Color, Element, Fill, Length, Padding};

use super::theme;

#[derive(Debug, Clone)]
pub enum Message {
    Close,
    Ignore,
    Confirm,
    Format(ExportFormat),
    Scope(ExportScope),
    Scale(f32),
    CompressionMethod(CompressionMethod),
    SmartPreset(crate::engine::smart_compression::Preset),
    SmartPrepare,
    Dpi(f32),
    Quality(u8),
    Destination {
        tab: Option<crate::app::tabs::TabId>,
        doc: u64,
        serial: u64,
        operation: Operation,
        pages: Option<Vec<u32>>,
        path: Option<std::path::PathBuf>,
    },
    Leave(crate::app::LeaveChoice),
    Password(PasswordInput),
    SubmitPassword,
    #[cfg(windows)]
    Print(print::Message),
}

use crate::app::{App, Message as AppMessage};
use crate::engine::raster::{Format, Settings};
use crate::i18n::Language;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Export,
    Compress,
    Leave,
    Password,
    #[cfg(windows)]
    Print,
    Settings,
    About,
    Changelog,
    HiddenOptions,
}

impl Kind {
    /// These panels use application-owned settings and no transient text input.
    pub(crate) fn is_preferences(self) -> bool {
        matches!(
            self,
            Self::Settings | Self::About | Self::Changelog | Self::HiddenOptions
        )
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ExportFormat {
    Markdown,
    Pdf,
    Jpg,
    Png,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ExportScope {
    All,
    Selected,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CompressionMethod {
    Lossless,
    Smart,
    ImageOnly,
}

#[derive(Debug, Clone, Copy)]
pub enum Operation {
    Markdown,
    Pdf,
    Compact,
    SmartCompress(crate::engine::smart_compression::Preset),
    Raster(Settings),
}

pub struct State {
    pub kind: Kind,
    pub format: ExportFormat,
    pub scope: ExportScope,
    pub selected_pages: Vec<u32>,
    pub scale: f32,
    pub compression_method: CompressionMethod,
    pub smart_preset: crate::engine::smart_compression::Preset,
    pub smart_stage: Option<SmartStage>,
    pub dpi: f32,
    pub quality: u8,
    pub estimate: Option<Result<u64, String>>,
    pub choosing: bool,
    pub original_bytes: Option<u64>,
    /// Present only for [`Kind::Password`].
    pub password: Option<PasswordState>,
    /// Present only for [`Kind::Print`].
    #[cfg(windows)]
    pub print: Option<print::State>,
}

pub struct SmartStage {
    pub request: u64,
    pub doc: u64,
    pub preset: crate::engine::smart_compression::Preset,
    pub annotations: crate::annotation::rasterize::AnnotationExportSnapshot,
    pub bookmarks: Vec<crate::engine::BookmarkEdit>,
    pub cancel: std::sync::Arc<std::sync::atomic::AtomicBool>,
    pub progress: Option<f32>,
    pub result: Option<Result<std::sync::Arc<crate::engine::smart_compression::Prepared>, String>>,
}

impl Drop for SmartStage {
    fn drop(&mut self) {
        self.cancel
            .store(true, std::sync::atomic::Ordering::Relaxed);
    }
}

/// Sensitive input is intentionally redacted from Debug/logging.
#[derive(Clone)]
pub struct PasswordInput(pub String);

impl std::fmt::Debug for PasswordInput {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("[redacted]")
    }
}

pub struct PasswordState {
    pub path: std::path::PathBuf,
    pub value: String,
    pub wrong_password: bool,
}

impl PasswordState {
    /// Identifies the password field for focus operations.
    pub const FIELD: &'static str = "pdf-password";
}

impl State {
    pub fn new(kind: Kind) -> Self {
        Self {
            kind,
            format: ExportFormat::Markdown,
            scope: ExportScope::All,
            selected_pages: Vec::new(),
            scale: 1.0,
            compression_method: CompressionMethod::Smart,
            smart_preset: crate::engine::smart_compression::Preset::Balanced,
            smart_stage: None,
            dpi: 144.0,
            quality: 75,
            estimate: None,
            choosing: false,
            original_bytes: None,
            password: None,
            #[cfg(windows)]
            print: None,
        }
    }
    pub fn export_pages(&self) -> Option<Vec<u32>> {
        (self.kind == Kind::Export && self.scope == ExportScope::Selected)
            .then(|| self.selected_pages.clone())
    }
    pub fn operation(&self) -> Operation {
        match self.kind {
            Kind::Leave
            | Kind::Password
            | Kind::Settings
            | Kind::About
            | Kind::Changelog
            | Kind::HiddenOptions => Operation::Compact,
            #[cfg(windows)]
            Kind::Print => Operation::Compact,
            Kind::Compress if self.compression_method == CompressionMethod::Lossless => {
                Operation::Compact
            }
            Kind::Compress if self.compression_method == CompressionMethod::Smart => {
                Operation::SmartCompress(self.smart_preset)
            }
            Kind::Compress => Operation::Raster(Settings {
                format: Format::Pdf,
                dpi: self.dpi,
                quality: self.quality,
            }),
            Kind::Export if self.format == ExportFormat::Markdown => Operation::Markdown,
            Kind::Export if self.format == ExportFormat::Pdf => Operation::Pdf,
            Kind::Export => Operation::Raster(Settings {
                format: if self.format == ExportFormat::Png {
                    Format::Png
                } else {
                    Format::Jpg
                },
                dpi: 72.0 * self.scale,
                quality: self.quality,
            }),
        }
    }
}

pub(super) fn rule(palette: theme::Palette) -> Element<'static, AppMessage> {
    container(space().height(1))
        .width(Fill)
        .style(move |_| theme::rule(palette))
        .into()
}

pub(super) fn note(
    value: impl Into<String>,
    palette: theme::Palette,
) -> Element<'static, AppMessage> {
    text(value.into())
        .size(theme::TEXT_CHROME)
        .line_height(1.6)
        .color(palette.muted)
        .width(Fill)
        .into()
}

// Keep labels close to their controls; the parent column separates groups.
pub(super) fn field<'a>(
    label: Element<'a, AppMessage>,
    control: impl Into<Element<'a, AppMessage>>,
) -> Element<'a, AppMessage> {
    column![label, control.into()].spacing(9).width(Fill).into()
}

pub(super) fn choice<'a>(
    name: &'a str,
    active: bool,
    enabled: bool,
    message: AppMessage,
    palette: theme::Palette,
) -> (bool, Element<'a, AppMessage>) {
    choice_with_padding(name, active, enabled, message, palette, 12)
}

pub(super) fn choice_with_padding<'a>(
    name: &'a str,
    active: bool,
    enabled: bool,
    message: AppMessage,
    palette: theme::Palette,
    horizontal_padding: u16,
) -> (bool, Element<'a, AppMessage>) {
    let btn = button(
        text(name)
            .size(theme::TEXT_CHROME)
            .line_height(1.6)
            .width(Fill)
            .align_x(Center),
    )
    .padding([6, horizontal_padding])
    .width(Fill)
    .on_press_maybe(enabled.then_some(message))
    .style(move |_, status| {
        let mut style = theme::ghost_button(palette, status, false);
        if active {
            style.background = None;
            style.text_color = palette.text;
        }
        style
    });
    (active, super::tactile::press_bounce(btn))
}

pub(super) fn segment<'a>(
    items: Vec<(bool, Element<'a, AppMessage>)>,
    palette: theme::Palette,
) -> Element<'a, AppMessage> {
    let active_index = items.iter().position(|(active, _)| *active);
    let elements = items.into_iter().map(|(_, el)| el).collect();
    super::tactile::sliding_segment_fill(
        active_index,
        super::tactile::PillStyle {
            track_background: Some(palette.raised.into()),
            track_border: iced::Border {
                color: palette.border,
                width: 1.0,
                radius: palette.radii().segment.into(),
            },
            pill_background: palette.surface.into(),
            pill_border: iced::border::rounded(palette.radii().control),
            pill_shadow: theme::pill_shadow(palette),
            padding: iced::Padding::from(3.0),
            spacing: 3.0,
        },
        elements,
    )
}

pub(super) fn title<'a>(value: &'a str, palette: theme::Palette) -> Element<'a, AppMessage> {
    row![
        text(value)
            .font(super::strong())
            .size(theme::TEXT_HEADING)
            .color(palette.text),
        space().width(Fill),
        super::tactile::press_bounce(
            button(super::icon::Icon::Close.view(16.0, palette.muted))
                .padding(6)
                .on_press(AppMessage::Dialog(Message::Close))
                .style(move |_, status| theme::ghost_button(palette, status, false)),
        )
    ]
    .align_y(Center)
    .into()
}

pub(super) fn dimensions(app: &App, state: &State, settings: Settings) -> String {
    let lang = app.language;
    let reference = if state.kind == Kind::Export && state.scope == ExportScope::Selected {
        state
            .selected_pages
            .first()
            .copied()
            .unwrap_or_else(|| app.current_page())
    } else {
        app.current_page()
    };
    app.tab
        .viewer
        .document()
        .and_then(|doc| doc.pages.get(reference as usize))
        .map(|page| match settings.dimensions(*page) {
            Ok((w, h)) => lang.dimensions(w, h),
            Err(_) => lang.pick("尺寸过大", "Too large").into(),
        })
        .unwrap_or_default()
}

pub(super) fn dimension_label<'a>(
    label: &'a str,
    value: String,
    palette: theme::Palette,
) -> Element<'a, AppMessage> {
    row![
        text(label)
            .size(theme::TEXT_CHROME)
            .line_height(1.6)
            .color(palette.muted),
        space().width(Fill),
        text(value)
            .size(theme::TEXT_CHROME)
            .line_height(1.6)
            .color(palette.muted)
    ]
    .align_y(Center)
    .into()
}

pub(super) fn secondary_button<'a>(
    p: theme::Palette,
    label: &'static str,
    message: AppMessage,
) -> Button<'a, AppMessage> {
    button(text(label).size(theme::TEXT_CHROME))
        .padding([8, 16])
        .on_press(message)
        .style(move |_, status| theme::ghost_button(p, status, false))
}

pub(super) fn primary_button<'a>(
    p: theme::Palette,
    label: &'static str,
    message: AppMessage,
) -> Element<'a, AppMessage> {
    super::tactile::press_bounce(
        button(text(label).size(theme::TEXT_CHROME).font(super::strong()))
            .padding([8, 16])
            .on_press(message)
            .style(move |_, status| theme::primary_button(p, status)),
    )
}

fn dialog_title(kind: Kind, lang: Language) -> &'static str {
    match kind {
        Kind::Export => lang.pick("导出", "Export"),
        Kind::Compress => lang.pick("压缩 PDF", "Compress PDF"),
        Kind::Leave => lang.pick("保存更改？", "Save changes?"),
        Kind::Password => lang.pick("输入密码", "Enter password"),
        #[cfg(windows)]
        Kind::Print => print::title(lang),
        Kind::Settings => lang.pick("设置", "Settings"),
        Kind::About => lang.pick("关于", "About"),
        Kind::Changelog => lang.pick("更新说明", "Release Notes"),
        Kind::HiddenOptions => lang.pick("隐藏选项", "Hidden Options"),
    }
}

mod changelog;
mod export;
mod password;
#[cfg(windows)]
pub mod print;
mod settings;

pub fn view(app: &App, size: iced::Size) -> Element<'_, AppMessage> {
    let state = app.dialog.as_ref().expect("visible dialog");
    let header = dialog_title(state.kind, app.language);
    // Settings, About, and hidden options share one stack. 16 and 21 are 80% of
    // the 20pt row gap and 26pt dialog padding, rounded.
    let compact = state.kind.is_preferences();
    let content = column![title(header, app.palette)]
        .spacing(if compact { 16 } else { 20 })
        .width(Fill);
    let panel_width = match state.kind {
        #[cfg(windows)]
        Kind::Print => print::dialog_width(size.width),
        Kind::Changelog => 720.0_f32.min((size.width - 48.0).max(1.0)),
        _ => 480.0,
    };
    let content = match state.kind {
        Kind::Settings => settings::view_settings(app, content),
        Kind::About => settings::view_about(app, content),
        Kind::Changelog => changelog::view(app, content),
        Kind::HiddenOptions => settings::view_hidden_options(app, content),
        Kind::Leave => export::view_leave(app, content),
        Kind::Password => password::view_password(app, state, content),
        #[cfg(windows)]
        Kind::Print => print::view_print(app, content, panel_width, size.height),
        Kind::Export | Kind::Compress => export::view_export_or_compress(app, state, content),
    };
    shell(app, size, content.into(), compact, panel_width)
}

const DIALOG_PADDING: f32 = 26.0;
const ABOUT_ROW_BLEED: f32 = 12.0;
const SCROLLBAR_WIDTH: f32 = 8.0;
const SCROLLBAR_MARGIN: f32 = 8.0;

/// Lets a full-width row button bleed horizontally beyond the dialog's inner
/// padding by `bleed` px on both sides so its hover highlight pill gives generous
/// breathing room while inner text & trailing icon stay flush with sibling rows.
pub(super) fn bleed_horizontal<'a>(
    bleed: f32,
    content: impl Into<Element<'a, AppMessage>>,
) -> Element<'a, AppMessage> {
    Element::new(HorizontalBleed {
        bleed,
        content: content.into(),
    })
}

struct HorizontalBleed<'a> {
    bleed: f32,
    content: Element<'a, AppMessage>,
}

impl iced::advanced::Widget<AppMessage, iced::Theme, iced::Renderer> for HorizontalBleed<'_> {
    fn children(&self) -> Vec<iced::advanced::widget::Tree> {
        vec![iced::advanced::widget::Tree::new(&self.content)]
    }

    fn diff(&self, tree: &mut iced::advanced::widget::Tree) {
        tree.diff_children(std::slice::from_ref(&self.content));
    }

    fn size(&self) -> iced::Size<Length> {
        self.content.as_widget().size()
    }

    fn layout(
        &mut self,
        tree: &mut iced::advanced::widget::Tree,
        renderer: &iced::Renderer,
        limits: &iced::advanced::layout::Limits,
    ) -> iced::advanced::layout::Node {
        let base_max = limits.max();
        let widened = iced::advanced::layout::Limits::new(
            iced::Size::new(limits.min().width + self.bleed * 2.0, limits.min().height),
            iced::Size::new(base_max.width + self.bleed * 2.0, base_max.height),
        );
        let child = self
            .content
            .as_widget_mut()
            .layout(&mut tree.children[0], renderer, &widened)
            .move_to(iced::Point::new(-self.bleed, 0.0));
        let outer_width = (child.size().width - self.bleed * 2.0).max(0.0);
        iced::advanced::layout::Node::with_children(
            iced::Size::new(outer_width, child.size().height),
            vec![child],
        )
    }

    fn operate(
        &mut self,
        tree: &mut iced::advanced::widget::Tree,
        layout: iced::advanced::Layout<'_>,
        renderer: &iced::Renderer,
        operation: &mut dyn iced::advanced::widget::Operation,
    ) {
        self.content.as_widget_mut().operate(
            &mut tree.children[0],
            layout.children().next().unwrap(),
            renderer,
            operation,
        );
    }

    fn update(
        &mut self,
        tree: &mut iced::advanced::widget::Tree,
        event: &iced::Event,
        layout: iced::advanced::Layout<'_>,
        cursor: iced::advanced::mouse::Cursor,
        renderer: &iced::Renderer,
        clipboard: &mut dyn iced::advanced::Clipboard,
        shell: &mut iced::advanced::Shell<'_, AppMessage>,
        viewport: &iced::Rectangle,
    ) {
        self.content.as_widget_mut().update(
            &mut tree.children[0],
            event,
            layout.children().next().unwrap(),
            cursor,
            renderer,
            clipboard,
            shell,
            viewport,
        );
    }

    fn mouse_interaction(
        &self,
        tree: &iced::advanced::widget::Tree,
        layout: iced::advanced::Layout<'_>,
        cursor: iced::advanced::mouse::Cursor,
        viewport: &iced::Rectangle,
        renderer: &iced::Renderer,
    ) -> iced::advanced::mouse::Interaction {
        self.content.as_widget().mouse_interaction(
            &tree.children[0],
            layout.children().next().unwrap(),
            cursor,
            viewport,
            renderer,
        )
    }

    fn draw(
        &self,
        tree: &iced::advanced::widget::Tree,
        renderer: &mut iced::Renderer,
        theme: &iced::Theme,
        style: &iced::advanced::renderer::Style,
        layout: iced::advanced::Layout<'_>,
        cursor: iced::advanced::mouse::Cursor,
        viewport: &iced::Rectangle,
    ) {
        self.content.as_widget().draw(
            &tree.children[0],
            renderer,
            theme,
            style,
            layout.children().next().unwrap(),
            cursor,
            viewport,
        );
    }

    fn overlay<'b>(
        &'b mut self,
        tree: &'b mut iced::advanced::widget::Tree,
        layout: iced::advanced::Layout<'b>,
        renderer: &iced::Renderer,
        viewport: &iced::Rectangle,
        translation: iced::Vector,
    ) -> Option<iced::advanced::overlay::Element<'b, AppMessage, iced::Theme, iced::Renderer>> {
        self.content.as_widget_mut().overlay(
            &mut tree.children[0],
            layout.children().next().unwrap(),
            renderer,
            viewport,
            translation,
        )
    }
}

fn shell<'a>(
    app: &'a App,
    size: iced::Size,
    content: Element<'a, AppMessage>,
    compact: bool,
    panel_width: f32,
) -> Element<'a, AppMessage> {
    let palette = app.palette;
    let progress = app.dialog_motion.value.clamp(0.0, 1.0);
    let scroll = scrollable(container(content).width(Fill).padding(Padding {
        left: DIALOG_PADDING,
        right: DIALOG_PADDING,
        ..Padding::ZERO
    }))
    .direction(scrollable::Direction::Vertical(
        scrollable::Scrollbar::new()
            .width(SCROLLBAR_WIDTH)
            .scroller_width(SCROLLBAR_WIDTH)
            .margin(SCROLLBAR_MARGIN),
    ))
    .height(Length::Shrink)
    .style(move |_, status| theme::scroller(palette, status));
    let scroll: Element<'a, AppMessage> = if compact {
        super::wheel_gate::smooth_dialog_scroll(
            scroll.into(),
            app.hidden.scroll_inertia && !cfg!(test),
        )
    } else {
        scroll.into()
    };
    let panel = container(scroll)
        .padding(Padding {
            top: if compact { 21.0 } else { DIALOG_PADDING },
            bottom: if compact { 21.0 } else { DIALOG_PADDING },
            ..Padding::ZERO
        })
        .width(panel_width)
        .max_height((size.height - 64.0).max(1.0))
        .style(move |_| theme::dialog(palette, progress));
    let backdrop = mouse_area(container(space()).width(Fill).height(Fill).style(move |_| {
        container::Style {
            background: Some(
                Color::from_rgba(
                    0.0,
                    0.0,
                    0.0,
                    progress * if palette.is_dark { 0.42 } else { 0.2 },
                )
                .into(),
            ),
            ..container::Style::default()
        }
    }))
    .on_press(AppMessage::Dialog(Message::Ignore))
    .on_scroll(|_| AppMessage::Dialog(Message::Ignore));
    stack![
        opaque(backdrop),
        container(mouse_area(opaque(panel)).on_scroll(|_| AppMessage::Dialog(Message::Ignore)))
            .center(Fill)
            .padding(Padding {
                top: (1.0 - progress) * 24.0,
                ..Padding::new(24.0)
            })
    ]
    .into()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app::Options;
    use crate::motion::Tween;
    use std::time::{Duration, Instant};

    #[test]
    fn smart_stage_discard_cancels_and_preset_defaults_balanced() {
        use crate::engine::smart_compression::Preset;
        use std::sync::{
            Arc,
            atomic::{AtomicBool, Ordering},
        };
        let (mut app, _) = App::boot(Options::default());
        let mut dialog = State::new(Kind::Compress);
        assert!(matches!(
            dialog.operation(),
            Operation::SmartCompress(Preset::Balanced)
        ));
        let cancel = Arc::new(AtomicBool::new(false));
        dialog.smart_stage = Some(SmartStage {
            request: 1,
            doc: 1,
            preset: Preset::Balanced,
            annotations: Default::default(),
            bookmarks: Vec::new(),
            cancel: cancel.clone(),
            progress: None,
            result: None,
        });
        app.dialog = Some(dialog);
        let _ = app.update(AppMessage::Dialog(Message::SmartPreset(Preset::High)));
        assert!(cancel.load(Ordering::Relaxed));
        assert!(app.dialog.as_ref().unwrap().smart_stage.is_none());
        assert!(matches!(
            app.dialog.as_ref().unwrap().operation(),
            Operation::SmartCompress(Preset::High)
        ));
    }

    #[test]
    fn shared_dialog_layouts_keep_cancel_reachable() {
        let (mut app, _) = App::boot(Options {
            file: Some(crate::engine::tests::fixture_path()),
            ..Options::default()
        });
        let deadline = Instant::now() + Duration::from_secs(20);
        while app.tab.viewer.document().is_none() {
            assert!(Instant::now() < deadline);
            std::thread::sleep(Duration::from_millis(2));
            let _ = app.update(AppMessage::Engine);
        }
        let snapshots = std::env::var_os("FOLIO_DIALOG_SNAPSHOTS").is_some();
        let snapshot_directory = std::env::var_os("FOLIO_SNAPSHOT_DIRECTORY")
            .map(std::path::PathBuf::from)
            .unwrap_or_else(|| std::path::PathBuf::from("../TEMP/v041-dialog-corrected"));
        for palette in [theme::Palette::DARK, theme::Palette::LIGHT] {
            app.palette = palette;
            for (width, height) in [(560.0, 380.0), (1360.0, 870.0)] {
                for variant in 0..9 {
                    let mut state = State::new(match variant {
                        0..=2 => Kind::Export,
                        5 => Kind::Leave,
                        6 => Kind::Settings,
                        7 => Kind::About,
                        _ => Kind::Compress,
                    });
                    state.format = match variant {
                        1 => ExportFormat::Jpg,
                        2 => ExportFormat::Png,
                        _ => ExportFormat::Markdown,
                    };
                    state.compression_method = if variant == 4 {
                        CompressionMethod::ImageOnly
                    } else if variant == 8 {
                        CompressionMethod::Lossless
                    } else {
                        CompressionMethod::Smart
                    };
                    app.dialog = Some(state);
                    app.dialog_motion = Tween::new(1.0);
                    let mut ui = iced_test::Simulator::with_size(
                        iced::Settings {
                            default_font: super::super::font(),
                            ..iced::Settings::default()
                        },
                        iced::Size::new(width, height),
                        super::super::view_at(&app, iced::Size::new(width, height)),
                    );
                    if snapshots {
                        ui.snapshot(&app.theme())
                            .unwrap()
                            .matches_image(
                                snapshot_directory
                                    .join(format!("{width}-{}-{variant}.png", palette.is_dark)),
                            )
                            .unwrap();
                    }
                    // Short windows scroll the dialog itself; they must not spill into the PDF view.
                    if height < 400.0 {
                        ui.point_at(iced::Point::new(width / 2.0, height / 2.0));
                        ui.simulate([iced::Event::Mouse(iced::mouse::Event::WheelScrolled {
                            delta: iced::mouse::ScrollDelta::Lines { x: 0.0, y: -100.0 },
                        })]);
                    }
                    ui.click(match (app.language, variant) {
                        (Language::Zh, 6) => "完成",
                        (Language::Zh, 7) => "检查更新",
                        (Language::Zh, _) => "取消",
                        (Language::En, 6) => "Done",
                        (Language::En, 7) => "Check for Updates",
                        (Language::En, _) => "Cancel",
                    })
                    .unwrap();
                    let messages: Vec<_> = ui.into_messages().collect();
                    assert!(messages.iter().any(|message| if variant == 7 {
                        matches!(message, AppMessage::CheckUpdates)
                    } else {
                        matches!(message, AppMessage::Dialog(Message::Close))
                    }));
                    assert!(!messages.iter().any(|message| matches!(
                        message,
                        AppMessage::Viewer(crate::ui::viewer::Interaction::Scrolled { .. })
                    )));
                }
            }
        }
    }

    #[test]
    fn english_dialog_layouts_keep_actions_reachable() {
        let (mut app, _) = App::boot(Options {
            file: Some(crate::engine::tests::fixture_path()),
            ..Options::default()
        });
        app.language = Language::En;
        let deadline = Instant::now() + Duration::from_secs(20);
        while app.tab.viewer.document().is_none() {
            assert!(Instant::now() < deadline);
            std::thread::sleep(Duration::from_millis(2));
            let _ = app.update(AppMessage::Engine);
        }
        for (width, height) in [(560.0, 380.0), (1360.0, 870.0)] {
            for variant in 0..9 {
                let mut state = State::new(match variant {
                    0..=2 => Kind::Export,
                    5 => Kind::Leave,
                    6 => Kind::Settings,
                    7 => Kind::About,
                    _ => Kind::Compress,
                });
                state.format = match variant {
                    1 => ExportFormat::Jpg,
                    2 => ExportFormat::Png,
                    _ => ExportFormat::Markdown,
                };
                state.compression_method = if variant == 4 {
                    CompressionMethod::ImageOnly
                } else if variant == 8 {
                    CompressionMethod::Lossless
                } else {
                    CompressionMethod::Smart
                };
                app.dialog = Some(state);
                app.dialog_motion = Tween::new(1.0);
                let mut ui = iced_test::Simulator::with_size(
                    iced::Settings {
                        default_font: super::super::font(),
                        ..iced::Settings::default()
                    },
                    iced::Size::new(width, height),
                    super::super::view_at(&app, iced::Size::new(width, height)),
                );
                if height < 400.0 {
                    ui.point_at(iced::Point::new(width / 2.0, height / 2.0));
                    ui.simulate([iced::Event::Mouse(iced::mouse::Event::WheelScrolled {
                        delta: iced::mouse::ScrollDelta::Lines { x: 0.0, y: -100.0 },
                    })]);
                }
                ui.click(match variant {
                    6 => "Done",
                    7 => "Check for Updates",
                    _ => "Cancel",
                })
                .unwrap();
                let messages: Vec<_> = ui.into_messages().collect();
                assert!(messages.iter().any(|message| if variant == 7 {
                    matches!(message, AppMessage::CheckUpdates)
                } else {
                    matches!(message, AppMessage::Dialog(Message::Close))
                }));
            }
        }
    }

    #[test]
    fn settings_dialog_switches_between_chinese_and_english() {
        let (mut app, _) = App::boot(Options::default());
        assert_eq!(app.language, Language::Zh);
        app.dialog = Some(State::new(Kind::Settings));
        app.dialog_motion = Tween::new(1.0);

        let size = iced::Size::new(1360.0, 870.0);
        let mut ui = iced_test::Simulator::with_size(
            iced::Settings {
                default_font: super::super::font(),
                ..iced::Settings::default()
            },
            size,
            super::super::view_at(&app, size),
        );
        ui.click("English").unwrap();
        assert!(ui.find("单页滚轮行为").is_err());
        assert!(ui.find("多页滚轮行为").is_err());
        let messages: Vec<_> = ui.into_messages().collect();
        assert!(
            messages
                .iter()
                .any(|message| matches!(message, AppMessage::SetLanguage(Language::En)))
        );

        let _ = app.update(AppMessage::SetLanguage(Language::En));
        assert_eq!(app.language, Language::En);

        let mut ui = iced_test::Simulator::with_size(
            iced::Settings {
                default_font: super::super::font(),
                ..iced::Settings::default()
            },
            size,
            super::super::view_at(&app, size),
        );
        assert!(ui.find("Appearance").is_ok());
        assert!(ui.find("Language").is_ok());
        assert!(ui.find("Done").is_ok());
        ui.click("中文").unwrap();
        let messages: Vec<_> = ui.into_messages().collect();
        assert!(
            messages
                .iter()
                .any(|message| matches!(message, AppMessage::SetLanguage(Language::Zh)))
        );

        let _ = app.update(AppMessage::SetLanguage(Language::Zh));
        assert_eq!(app.language, Language::Zh);

        let mut ui = iced_test::Simulator::with_size(
            iced::Settings {
                default_font: super::super::font(),
                ..iced::Settings::default()
            },
            size,
            super::super::view_at(&app, size),
        );
        assert!(ui.find("外观").is_ok());
        assert!(ui.find("语言").is_ok());
        assert!(ui.find("完成").is_ok());
    }

    #[test]
    fn dialog_horizontal_padding_is_symmetric() {
        const {
            assert!(SCROLLBAR_WIDTH + 2.0 * SCROLLBAR_MARGIN <= DIALOG_PADDING);
        }

        let (mut app, _) = App::boot(Options {
            file: Some(crate::engine::tests::fixture_path()),
            ..Options::default()
        });
        let deadline = Instant::now() + Duration::from_secs(20);
        while app.tab.viewer.document().is_none() {
            assert!(Instant::now() < deadline);
            std::thread::sleep(Duration::from_millis(2));
            let _ = app.update(AppMessage::Engine);
        }

        let cases = [
            (Kind::Export, "文件格式"),
            (Kind::Compress, "压缩方式"),
            (Kind::Settings, "偏好"),
            (Kind::Leave, "文档有未保存的页面编辑。"),
        ];

        for (width, height) in [(560.0, 380.0), (1360.0, 870.0)] {
            let panel_left = (width - 480.0) / 2.0;
            let panel_right = panel_left + 480.0;

            for (kind, probe) in cases {
                app.dialog = Some(State::new(kind));
                app.dialog_motion = Tween::new(1.0);
                let size = iced::Size::new(width, height);
                let mut ui = iced_test::Simulator::with_size(
                    iced::Settings {
                        default_font: super::super::font(),
                        ..iced::Settings::default()
                    },
                    size,
                    super::super::view_at(&app, size),
                );

                let bounds = ui.find(probe).unwrap().bounds();
                let left_inset = bounds.x - panel_left;
                let right_inset = panel_right - (bounds.x + bounds.width);

                assert!(
                    (left_inset - right_inset).abs() < 0.5,
                    "{kind:?} at {width}x{height}: left_inset={left_inset}, right_inset={right_inset}"
                );
                assert!(
                    (left_inset - DIALOG_PADDING).abs() < 0.5,
                    "{kind:?} at {width}x{height}: left_inset={left_inset}, expected={DIALOG_PADDING}"
                );
            }
        }
    }

    #[test]
    fn export_dialog_defaults_to_all_and_captures_reader_and_organizer_selections() {
        use crate::app::ViewMode;

        let (mut app, _) = App::boot(Options {
            file: Some(crate::engine::tests::fixture_path()),
            ..Options::default()
        });
        let deadline = Instant::now() + Duration::from_secs(20);
        while app.tab.viewer.document().is_none() {
            assert!(Instant::now() < deadline);
            std::thread::sleep(Duration::from_millis(2));
            let _ = app.update(AppMessage::Engine);
        }
        let size = iced::Size::new(1000.0, 800.0);

        // 1. Reader mode (single & double page): defaults to All, captures current page.
        for double in [false, true] {
            let _ = app.update(AppMessage::SetReadingLayout(double));
            let _ = app.update(AppMessage::Export);
            let state = app.dialog.as_ref().expect("export dialog open");
            assert_eq!(state.scope, ExportScope::All);
            assert_eq!(state.selected_pages, vec![app.current_page()]);
            assert_eq!(state.export_pages(), None);

            {
                let mut ui = iced_test::Simulator::with_size(
                    iced::Settings {
                        default_font: super::super::font(),
                        ..iced::Settings::default()
                    },
                    size,
                    super::super::view_at(&app, size),
                );
                assert!(ui.find("Markdown").is_ok());
                assert!(ui.find("PDF").is_ok());
                assert!(ui.find("JPG").is_ok());
                assert!(ui.find("PNG").is_ok());
                assert!(ui.find("导出范围").is_ok());
                assert!(ui.find("全部页面").is_ok());
                assert!(ui.find("选定页面").is_ok());
                assert!(ui.find("导出全部页").is_ok());
                assert!(ui.find("全部 3 页").is_ok());
            }

            let _ = app.update(AppMessage::Dialog(Message::Scope(ExportScope::Selected)));
            assert_eq!(app.dialog.as_ref().unwrap().scope, ExportScope::Selected);
            assert_eq!(
                app.dialog.as_ref().unwrap().export_pages(),
                Some(vec![app.current_page()])
            );

            {
                let mut ui = iced_test::Simulator::with_size(
                    iced::Settings {
                        default_font: super::super::font(),
                        ..iced::Settings::default()
                    },
                    size,
                    super::super::view_at(&app, size),
                );
                assert!(ui.find("已选：第 1 页").is_ok());
                assert!(ui.find("选定 1 页").is_ok());
            }

            let _ = app.update(AppMessage::Dialog(Message::Format(ExportFormat::Pdf)));
            assert!(matches!(
                app.dialog.as_ref().unwrap().operation(),
                Operation::Pdf
            ));
            app.dialog = None;
        }

        // 2. Organizer mode with multi-selection [0, 2]: defaults to All, displays scope hint & selected pages.
        let _ = app.update(AppMessage::SetView(ViewMode::Organizer));
        app.tab.organizer.selected.clear();
        let tab = &mut *app.tab;
        tab.organizer.selected.insert(tab.order.source_at(0));
        tab.organizer.selected.insert(tab.order.source_at(2));
        let _ = app.update(AppMessage::Export);
        let state = app.dialog.as_ref().expect("export dialog open");
        assert_eq!(state.scope, ExportScope::All);
        assert_eq!(state.selected_pages, vec![0, 2]);
        assert_eq!(state.export_pages(), None);

        {
            let mut ui = iced_test::Simulator::with_size(
                iced::Settings {
                    default_font: super::super::font(),
                    ..iced::Settings::default()
                },
                size,
                super::super::view_at(&app, size),
            );
            assert!(ui.find("导出全部页").is_ok());
        }

        let _ = app.update(AppMessage::Dialog(Message::Scope(ExportScope::Selected)));
        assert_eq!(
            app.dialog.as_ref().unwrap().export_pages(),
            Some(vec![0, 2])
        );
        {
            let mut ui = iced_test::Simulator::with_size(
                iced::Settings {
                    default_font: super::super::font(),
                    ..iced::Settings::default()
                },
                size,
                super::super::view_at(&app, size),
            );
            assert!(ui.find("已选：第 1, 3 页（2 页）").is_ok());
        }
        {
            let mut ui = iced_test::Simulator::with_size(
                iced::Settings {
                    default_font: super::super::font(),
                    ..iced::Settings::default()
                },
                size,
                super::super::view_at(&app, size),
            );
            assert!(ui.find("选定 2 页").is_ok());
        }
        app.dialog = None;

        // 3. Organizer mode with empty selection: Selected scope stays unavailable.
        app.tab.organizer.clear_selection();
        let _ = app.update(AppMessage::Export);
        assert!(app.dialog.as_ref().unwrap().selected_pages.is_empty());
        let _ = app.update(AppMessage::Dialog(Message::Scope(ExportScope::Selected)));
        assert_eq!(app.dialog.as_ref().unwrap().scope, ExportScope::All);
        let mut ui = iced_test::Simulator::with_size(
            iced::Settings {
                default_font: super::super::font(),
                ..iced::Settings::default()
            },
            size,
            super::super::view_at(&app, size),
        );
        assert!(ui.find("导出全部页").is_ok());
    }

    #[test]
    fn export_dialog_remembers_format_jpg_and_png_settings_but_resets_scope() {
        let (mut app, _) = App::boot(Options {
            file: Some(crate::engine::tests::fixture_path()),
            ..Options::default()
        });
        let deadline = Instant::now() + Duration::from_secs(20);
        while app.tab.viewer.document().is_none() {
            assert!(Instant::now() < deadline);
            std::thread::sleep(Duration::from_millis(2));
            let _ = app.update(AppMessage::Engine);
        }

        // Configure JPG (2x, quality 90) and PNG (3x), plus Selected scope.
        let _ = app.update(AppMessage::Export);
        let _ = app.update(AppMessage::Dialog(Message::Format(ExportFormat::Jpg)));
        let _ = app.update(AppMessage::Dialog(Message::Scale(2.0)));
        let _ = app.update(AppMessage::Dialog(Message::Quality(90)));
        let _ = app.update(AppMessage::Dialog(Message::Scope(ExportScope::Selected)));

        // Switch to PNG: should start with PNG's own scale (1.0), then remember 3.0.
        let _ = app.update(AppMessage::Dialog(Message::Format(ExportFormat::Png)));
        assert_eq!(app.dialog.as_ref().unwrap().scale, 1.0);
        let _ = app.update(AppMessage::Dialog(Message::Scale(3.0)));

        // Switch back to JPG: restores JPG's 2.0 scale and 90 quality.
        let _ = app.update(AppMessage::Dialog(Message::Format(ExportFormat::Jpg)));
        assert_eq!(app.dialog.as_ref().unwrap().scale, 2.0);
        assert_eq!(app.dialog.as_ref().unwrap().quality, 90);

        // Close and reopen Export dialog: format/JPG/PNG settings persist, scope resets to All.
        app.dialog = None;
        let _ = app.update(AppMessage::Export);
        let reopened = app.dialog.as_ref().unwrap();
        assert_eq!(reopened.format, ExportFormat::Jpg);
        assert_eq!(reopened.scale, 2.0);
        assert_eq!(reopened.quality, 90);
        assert_eq!(reopened.scope, ExportScope::All);

        // Switching to PNG inside reopened dialog still restores PNG's 3.0 scale.
        let _ = app.update(AppMessage::Dialog(Message::Format(ExportFormat::Png)));
        assert_eq!(app.dialog.as_ref().unwrap().scale, 3.0);

        // Compress dialog quality changes must not overwrite Export's JPG quality.
        app.dialog = None;
        let _ = app.update(AppMessage::Compact);
        let _ = app.update(AppMessage::Dialog(Message::CompressionMethod(
            CompressionMethod::ImageOnly,
        )));
        let _ = app.update(AppMessage::Dialog(Message::Quality(60)));
        app.dialog = None;
        let _ = app.update(AppMessage::Export);
        let _ = app.update(AppMessage::Dialog(Message::Format(ExportFormat::Jpg)));
        assert_eq!(app.dialog.as_ref().unwrap().quality, 90);
    }

    #[test]
    fn macos_settings_dialog_omits_windows_default_pdf_section() {
        let size = iced::Size::new(1360.0, 870.0);
        let settings = iced::Settings {
            default_font: super::super::font(),
            ..iced::Settings::default()
        };

        let (mut mac_app, _) = App::boot(Options {
            chrome: Some(theme::ChromeStyle::MacOs),
            ..Options::default()
        });
        mac_app.dialog = Some(State::new(Kind::Settings));
        mac_app.dialog_motion = Tween::new(1.0);
        let mut mac_ui = iced_test::Simulator::with_size(
            settings.clone(),
            size,
            super::super::view_at(&mac_app, size),
        );
        assert!(mac_ui.find("默认 PDF 阅读器").is_err());
        assert!(mac_ui.find("关于 Folio Flow").is_ok());

        let (mut win_app, _) = App::boot(Options {
            chrome: Some(theme::ChromeStyle::Windows),
            ..Options::default()
        });
        win_app.dialog = Some(State::new(Kind::Settings));
        win_app.dialog_motion = Tween::new(1.0);
        let mut win_ui =
            iced_test::Simulator::with_size(settings, size, super::super::view_at(&win_app, size));
        if cfg!(windows) {
            assert!(win_ui.find("默认 PDF 阅读器").is_ok());
        } else {
            assert!(win_ui.find("默认 PDF 阅读器").is_err());
        }
    }

    #[test]
    fn hidden_options_remain_scrollable_in_the_minimum_window() {
        let (mut app, _) = App::boot(Options::default());
        let _ = app.update(AppMessage::ShowHiddenOptions);
        app.dialog_motion = Tween::new(1.0);
        let size = iced::Size::new(560.0, 380.0);
        for lang in [Language::Zh, Language::En] {
            app.language = lang;
            let mut ui = iced_test::Simulator::with_size(
                iced::Settings {
                    default_font: super::super::font(),
                    ..iced::Settings::default()
                },
                size,
                super::super::view_at(&app, size),
            );
            ui.point_at(iced::Point::new(size.width / 2.0, size.height / 2.0));
            ui.simulate([iced::Event::Mouse(iced::mouse::Event::WheelScrolled {
                delta: iced::mouse::ScrollDelta::Lines { x: 0.0, y: -100.0 },
            })]);
            ui.click(lang.pick("完成", "Done")).unwrap();
            let messages: Vec<_> = ui.into_messages().collect();
            assert!(
                messages
                    .iter()
                    .any(|m| matches!(m, AppMessage::Dialog(Message::Close)))
            );
            assert!(!messages.iter().any(|m| matches!(
                m,
                AppMessage::Viewer(crate::ui::viewer::Interaction::Scrolled { .. })
            )));
        }
    }

    #[test]
    fn about_opens_hidden_options_subpage_and_applies_all_switches() {
        use crate::preferences::{AccentStyle, FontRendering, WheelBehavior};

        let size = iced::Size::new(1360.0, 870.0);
        let settings = iced::Settings {
            default_font: super::super::font(),
            ..iced::Settings::default()
        };

        let (mut app, _) = App::boot(Options {
            chrome: Some(theme::ChromeStyle::Windows),
            ..Options::default()
        });
        let _ = app.update(AppMessage::ShowAbout);
        app.dialog_motion = Tween::new(1.0);
        {
            let mut ui = iced_test::Simulator::with_size(
                settings.clone(),
                size,
                super::super::view_at(&app, size),
            );
            assert!(ui.find("基于开源项目 Folio").is_err());
            ui.click("隐藏选项").unwrap();
            let messages: Vec<_> = ui.into_messages().collect();
            assert!(
                messages
                    .iter()
                    .any(|m| matches!(m, AppMessage::ShowHiddenOptions))
            );
        }

        let _ = app.update(AppMessage::ShowHiddenOptions);
        assert_eq!(
            app.dialog.as_ref().map(|d| d.kind),
            Some(Kind::HiddenOptions)
        );
        app.dialog_motion = Tween::new(1.0);
        {
            let mut ui =
                iced_test::Simulator::with_size(settings, size, super::super::view_at(&app, size));
            ui.click("macOS").unwrap();
            ui.click("锐利").unwrap();
            // Both wheel controls share the same labels; click the second
            // segment aligned with each row's distinct label.
            let right = ui.find("锐利").unwrap().bounds().center_x();
            for label in ["单页滚轮行为", "多页滚轮行为"] {
                let y = ui.find(label).unwrap().bounds().center_y();
                ui.point_at(iced::Point::new(right, y));
                ui.simulate([
                    iced::Event::Mouse(iced::mouse::Event::ButtonPressed(
                        iced::mouse::Button::Left,
                    )),
                    iced::Event::Mouse(iced::mouse::Event::ButtonReleased(
                        iced::mouse::Button::Left,
                    )),
                ]);
            }
            ui.click("透蓝").unwrap();
            assert!(ui.find("超高缩放").is_ok());
            assert!(ui.find("滚动惯性").is_ok());
            assert!(ui.find("页面深色模式").is_ok());
            if cfg!(windows) {
                assert!(ui.find("可变刷新率兼容").is_ok());
                assert!(ui.find("如果开了VRR导致黑屏，试试这个。").is_ok());
                assert!(ui.find("便携模式").is_ok());
            } else {
                assert!(ui.find("可变刷新率兼容").is_err());
                assert!(ui.find("便携模式").is_err());
            }
            let messages: Vec<_> = ui.into_messages().collect();
            assert!(
                messages
                    .iter()
                    .any(|m| matches!(m, AppMessage::SetChromeStyle(theme::ChromeStyle::MacOs)))
            );
            assert!(
                messages
                    .iter()
                    .any(|m| matches!(m, AppMessage::SetFontRendering(FontRendering::Sharp)))
            );
            assert!(
                messages
                    .iter()
                    .any(|m| matches!(m, AppMessage::SetWheelBehavior(WheelBehavior::Zoom)))
            );
            assert!(
                messages
                    .iter()
                    .any(|m| matches!(m, AppMessage::SetSinglePageWheel(WheelBehavior::Zoom)))
            );
            assert!(
                messages
                    .iter()
                    .any(|m| matches!(m, AppMessage::SetAccentStyle(AccentStyle::Blue)))
            );
        }

        let _ = app.update(AppMessage::SetChromeStyle(theme::ChromeStyle::MacOs));
        let _ = app.update(AppMessage::SetFontRendering(FontRendering::Sharp));
        let _ = app.update(AppMessage::SetWheelBehavior(WheelBehavior::Zoom));
        let _ = app.update(AppMessage::SetAccentStyle(AccentStyle::Blue));
        assert!(!app.hidden.vrr_compat);
        assert!(!app.hidden.high_zoom);
        assert!(app.hidden.scroll_inertia);
        assert!(!app.hidden.page_night_mode);
        assert_eq!(app.tab.viewer.max_zoom(), crate::ui::viewer::MAX_ZOOM);
        let _ = app.update(AppMessage::ToggleHighZoom);
        let _ = app.update(AppMessage::ToggleScrollInertia);
        assert!(app.hidden.high_zoom);
        assert!(!app.hidden.scroll_inertia);
        assert_eq!(
            app.tab.viewer.max_zoom(),
            crate::ui::viewer::EXTENDED_MAX_ZOOM
        );
        let _ = app.update(AppMessage::ToggleHighZoom);
        let _ = app.update(AppMessage::ToggleScrollInertia);
        assert!(!app.hidden.high_zoom);
        assert!(app.hidden.scroll_inertia);
        assert!(!app.hidden.page_night_mode);
        assert_eq!(app.tab.viewer.max_zoom(), crate::ui::viewer::MAX_ZOOM);
        if cfg!(windows) {
            let _ = app.update(AppMessage::TogglePortableMode);
            assert!(app.portable_mode_requested);
            let _ = app.update(AppMessage::TogglePortableMode);
            assert!(!app.portable_mode_requested);
            let _ = app.update(AppMessage::ToggleVrrCompat);
        }

        assert_eq!(app.chrome_style, theme::ChromeStyle::MacOs);
        assert_eq!(app.hidden.font_rendering, FontRendering::Sharp);
        assert_eq!(app.hidden.wheel_behavior, WheelBehavior::Zoom);
        assert!(app.tab.viewer.wheel_zoom_default());
        assert_eq!(app.hidden.accent, AccentStyle::Blue);
        assert_eq!(app.hidden.vrr_compat, cfg!(windows));
        assert!(!app.vrr_compat_active);
        if cfg!(windows) {
            assert!(app.toast.as_ref().is_some_and(
                |toast| toast.text.contains("重新启动") || toast.text.contains("Restart")
            ));
        }
        assert_eq!(app.palette.chrome, theme::ChromeStyle::MacOs);
        // Dark macOS system blue `#0A84FF` with pure white on_accent.
        assert!(app.palette.accent.b > 0.95 && app.palette.accent.r < 0.1);
        assert_eq!(app.palette.on_accent, iced::Color::WHITE);
    }
}
