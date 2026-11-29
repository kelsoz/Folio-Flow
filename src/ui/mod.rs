//! View composition: floating chrome, sidebar, page views and overlays.

pub mod chrome;
pub mod dialog;
pub(crate) mod document_tabs;
pub mod file_drop;
pub mod icon;
pub mod order;
pub mod organizer;
pub mod sidebar;
pub(crate) mod sidebar_resize;
pub mod theme;
pub mod transition;
pub mod viewer;

use std::time::Duration;

use iced::advanced::layout::{self, Layout};
use iced::advanced::renderer;
use iced::advanced::widget::{Tree, Widget};
use iced::widget::{
    button, column, container, mouse_area, opaque, progress_bar, responsive, row, scrollable,
    space, stack, text, text_input, tooltip,
};
use iced::{
    Center, Color, Element, Fill, Font, Length, Padding, Rectangle, Size, border, font, mouse,
};

use crate::app::ViewMode;
use crate::app::{App, Find, Message, Tone};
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
            size: theme::TEXT.into(),
            line_height: text::LineHeight::default(),
            font,
            align_x: text::Alignment::Default,
            align_y: iced::alignment::Vertical::Top,
            shaping: text::Shaping::default(),
            wrapping: text::Wrapping::default(),
        });
    }
}

fn reader_insets(app: &App, width: f32) -> Padding {
    theme::reader_insets(width, app.motion.sidebar.value, app.sidebar_width(width))
}

/// The size the Reader gets in a window of the given size.
pub fn page_view_size(app: &App, window: Size) -> Size {
    let insets = reader_insets(app, window.width);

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
    let background = container(space())
        .width(Fill)
        .height(Fill)
        .style(move |_| theme::canvas(palette));

    let mark = container(Element::new(FrameMark))
        .width(Fill)
        .height(1)
        .style(move |_| theme::canvas(palette));

    let mut layers = stack![background, mark];

    if app.viewer.document().is_some() {
        let content: Element<'a, Message> = match app.view_mode {
            ViewMode::Reader => viewer::view(
                &app.viewer,
                palette,
                app.edit_animation.as_ref(),
                Message::Viewer,
            ),
            ViewMode::Organizer => organizer::view(app),
        };
        let padding = if app.immersive {
            Padding::ZERO
        } else {
            match app.view_mode {
                ViewMode::Reader => reader_insets(app, size.width),
                ViewMode::Organizer => Padding {
                    top: theme::content_top(size.width),
                    ..Padding::ZERO
                },
            }
        };

        layers = layers.push(container(content).width(Fill).height(Fill).padding(padding));
    } else if app.opening.is_some() {
        layers = layers.push(space().width(Fill).height(Fill));
    } else {
        layers = layers.push(welcome(app));
    }

    if let Some(transition) = &app.view_transition {
        layers = layers.push(transition::view(app, transition));
    }

    let veil = app.motion.view_veil();
    if veil > 0.001 {
        layers = layers.push(container(space()).width(Fill).height(Fill).style(move |_| {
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
    let width = app.sidebar_width(size.width);
    let edge = theme::edge(size.width);
    let has_document = app.viewer.document().is_some();
    if has_document && !app.immersive && (app.sidebar.open || sidebar_progress > 0.001) {
        layers = layers.push(
            container(sidebar::view(app, width))
                .width(width + edge)
                .height(Fill)
                .align_x(iced::Right)
                .padding(Padding {
                    top: theme::content_top(size.width),
                    right: (1.0 - sidebar_progress) * (width + edge),
                    bottom: theme::SIDEBAR_BOTTOM,
                    ..Padding::ZERO
                }),
        );
    }

    // Keep the handle's widget state in a stable slot: a page transition or
    // veil can disappear underneath it between the press and the release.
    let handle = (has_document && app.can_resize_sidebar()).then(|| {
        container(sidebar_resize::handle(palette, width))
            .height(Fill)
            .padding(Padding {
                left: edge + width,
                top: theme::content_top(size.width),
                bottom: theme::SIDEBAR_BOTTOM,
                ..Padding::ZERO
            })
    });
    let active = app.active_tab_id();
    let document = document_tabs::scope(active, stack![layers, handle].into());
    let mut layers = stack![document];

    if !app.immersive {
        layers = layers.push(chrome::view(app, size.width));
    }

    let find_progress = app.motion.find.value.clamp(0.0, 1.0);
    if !app.immersive && (app.find.open || find_progress > 0.001) && app.viewer.document().is_some()
    {
        layers = layers.push(
            container(document_tabs::scope(active, find_bar(app)))
                .width(Fill)
                .height(Fill)
                .align_right(Fill)
                .padding(Padding {
                    top: theme::content_top(size.width) + 8.0,
                    right: theme::edge(size.width) + (1.0 - find_progress) * 420.0,
                    ..Padding::ZERO
                }),
        );
    }

    if app.external_drop.hovering
        && app.external_drop.target.is_none()
        && app
            .external_drop
            .path
            .as_deref()
            .is_some_and(file_drop::is_pdf)
    {
        let top = if app.immersive {
            edge
        } else if has_document || app.opening.is_some() {
            theme::content_top(size.width)
        } else {
            theme::title_bottom(size.width) + 8.0
        };
        let cue = container(
            row![
                Icon::Open.view(15.0, palette.accent),
                text("打开为独立文档")
                    .size(theme::TEXT_SMALL)
                    .color(palette.text)
            ]
            .spacing(8)
            .align_y(Center),
        )
        .padding([8, 12])
        .style(move |_| theme::popover(palette));
        layers = layers.push(
            container(cue)
                .width(Fill)
                .align_x(Center)
                .padding(Padding::ZERO.top(top)),
        );
    }

    if let Some(toast) = &app.toast {
        layers = layers.push(
            container(document_tabs::scope(active, toast_view(palette, toast)))
                .width(Fill)
                .height(Fill)
                .align_x(Center)
                .align_bottom(Fill)
                .padding(theme::edge(size.width)),
        );
    }

    if (app.more_open || app.documents_open) && !app.immersive {
        let top = theme::title_bottom(size.width) + 4.0;
        let (menu, left) = if app.documents_open {
            (
                document_tabs::menu(app, (size.height - top - edge).max(1.0)),
                chrome::documents_left(size.width),
            )
        } else {
            (more_menu(app, size.width), edge)
        };
        layers = layers.push(opaque(
            mouse_area(space().width(Fill).height(Fill)).on_press(Message::DismissMenus),
        ));
        layers = layers.push(
            container(document_tabs::scope(active, opaque(menu)))
                .width(Fill)
                .height(Fill)
                .align_x(iced::Left)
                .padding(Padding {
                    left,
                    top,
                    right: edge,
                    bottom: edge,
                }),
        );
    }
    if app.dialog.is_some() {
        layers = layers.push(document_tabs::scope(active, dialog::view(app, size)));
    }

    layers.into()
}

/// A pixel-high strip that draws nothing, and tells the graphics module that
/// a frame is being drawn.
struct FrameMark;

impl<Message> Widget<Message, iced::Theme, iced::Renderer> for FrameMark {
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
    label: impl iced::advanced::text::IntoFragment<'a>,
) -> Element<'a, Message> {
    container(text(label).size(theme::TEXT_SMALL))
        .padding([5, 9])
        .style(move |_| theme::popover(palette))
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

    tooltip(
        button(container(icon.view(16.0, color)).center(theme::CONTROL))
            .padding(0)
            .on_press_maybe(message)
            .style(move |_, status| theme::ghost_button(palette, status, active)),
        hint(palette, label),
        tooltip::Position::Bottom,
    )
    .gap(8)
    .delay(Duration::from_millis(450))
    .into()
}

fn more_menu(app: &App, width: f32) -> Element<'_, Message> {
    let palette = app.palette;
    let ready = app.viewer.document().is_some() && !app.document_busy() && app.opening.is_none();
    let rule = || {
        container(space().height(1))
            .width(Fill)
            .style(move |_| theme::rule(palette))
    };
    let items = column![
        menu_item("打开…", "Ctrl+O", Some(Message::OpenDialog), palette),
        menu_item(
            "关闭当前文档",
            "Ctrl+W",
            app.active_tab_id().map(Message::CloseDocumentTab),
            palette
        ),
        menu_item(
            "保存",
            "Ctrl+S",
            (ready && app.edits.dirty()).then_some(Message::Save),
            palette
        ),
        menu_item(
            "另存为…",
            "Ctrl+Shift+S",
            ready.then_some(Message::SaveAs),
            palette
        ),
        rule(),
        menu_item("导出…", "Ctrl+E", ready.then_some(Message::Export), palette),
        if width < 1280.0 {
            menu_item("压缩 PDF…", "", ready.then_some(Message::Compact), palette)
        } else {
            space().height(0).into()
        },
        rule(),
        menu_item("设置…", "", Some(Message::ShowSettings), palette),
        menu_item(
            "退出",
            "",
            Some(Message::WindowAction(crate::app::WindowAction::Close)),
            palette
        ),
    ]
    .spacing(3)
    .width(Fill);
    // Shrink to the items; the overlay's top and bottom padding cap taller menus.
    opaque(
        container(
            scrollable(items)
                .width(220)
                .height(Length::Shrink)
                .style(move |_, status| theme::scroller(palette, status)),
        )
        .padding(6)
        .style(move |_| theme::popover(palette)),
    )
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
            text(label).size(theme::TEXT_SMALL).color(color),
            space().width(Fill),
            text(shortcut).size(11).color(palette.muted),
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
    let find = &app.find;
    let count = app.viewer.match_count();
    let more = if find.capped { "+" } else { "" };

    let (status, color) = match (count, app.viewer.current_match()) {
        (0, _) if find.query.trim().is_empty() => (String::new(), palette.muted),
        (0, _) if find.searching => ("正在查找…".into(), palette.muted),
        (0, _) => ("未找到结果".into(), palette.danger),
        (_, Some(current)) => (format!("{current} of {count}{more}"), palette.muted),
        (_, None) => (format!("{count}{more}"), palette.muted),
    };

    let field = text_input("在文档中查找", &find.query)
        .id(Find::FIELD)
        .on_input(Message::FindInput)
        .on_submit(Message::FindSubmit)
        .size(theme::TEXT)
        .padding([4, 6])
        .width(210)
        .style(move |_, status| theme::input(palette, status));

    let step = |direction: i8| (count > 0).then_some(Message::FindStep(direction));

    let bar = container(
        row![
            Icon::Search.view(15.0, palette.muted),
            space().width(8),
            field,
            container(
                text(status)
                    .size(theme::TEXT_SMALL)
                    .color(color)
                    .wrapping(text::Wrapping::None),
            )
            .width(96)
            .align_x(iced::Right)
            .padding([0, 8]),
            tool(
                palette,
                Icon::ChevronUp,
                "上一个  Shift+Enter",
                step(-1),
                false,
            ),
            tool(palette, Icon::ChevronDown, "下一个  Enter", step(1), false),
            tool(
                palette,
                Icon::Close,
                "关闭  Esc",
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

fn welcome(app: &App) -> Element<'_, Message> {
    let palette = app.palette;

    let open = button(text("打开 PDF").size(theme::TEXT).font(strong()))
        .padding([8, 16])
        .on_press(Message::OpenDialog)
        .style(move |_, status| theme::primary_button(palette, status));

    container(
        column![
            Icon::Document.view(40.0, palette.faint),
            space().height(6),
            text("尚未打开文档")
                .size(17)
                .font(strong())
                .color(palette.text),
            text("将 PDF 拖到此处，或按 Ctrl+O 打开")
                .size(theme::TEXT)
                .color(palette.muted),
            space().height(10),
            open,
        ]
        .spacing(6)
        .align_x(Center),
    )
    .center(Fill)
    .into()
}

fn toast_view<'a>(palette: Palette, toast: &'a crate::app::Toast) -> Element<'a, Message> {
    let color = match toast.tone {
        Tone::Info => palette.text,
        Tone::Error => palette.danger,
    };

    let mut content = column![text(toast.text.as_str()).size(theme::TEXT).color(color)].spacing(8);

    if let Some(progress) = toast.progress {
        content = content.push(
            container(progress_bar(0.0..=1.0, progress).girth(3).style(move |_| {
                progress_bar::Style {
                    background: palette.hover.into(),
                    bar: palette.accent.into(),
                    border: border::rounded(theme::PROGRESS_RADIUS),
                }
            }))
            .width(220),
        );
    }

    let dismiss = (toast.tone == Tone::Error).then(|| {
        button(container(Icon::Close.view(13.0, palette.muted)).center(20))
            .padding(0)
            .on_press(Message::DismissToast)
            .style(move |_, status| theme::ghost_button(palette, status, false))
    });

    container(row![content].push(dismiss).spacing(12).align_y(Center))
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
    fn minimum_window_file_menu_targets_only_the_active_tab() {
        let (mut app, _) = App::boot(Options::default());
        let size = Size::new(560.0, 380.0);
        for has_tab in [false, true] {
            if has_tab {
                let _ = app.update(Message::OpenFiles(vec![
                    crate::engine::tests::fixture_path(),
                ]));
            }
            let active = app.active_tab_id();
            assert_eq!(active.is_some(), has_tab);
            app.more_open = false;
            let mut ui =
                iced_test::Simulator::with_size(iced::Settings::default(), size, app.view());
            ui.point_at(Point::new(theme::edge(size.width) + 25.0, 47.0));
            ui.simulate(iced_test::simulator::click());
            assert!(ui.into_messages().any(|m| match m {
                Message::ToggleMore => true,
                Message::TabInput(_, input) => matches!(*input, Message::ToggleMore),
                _ => false,
            }));
            app.more_open = true;
            let mut ui =
                iced_test::Simulator::with_size(iced::Settings::default(), size, app.view());
            let exit = ui
                .find("退出")
                .unwrap()
                .visible_bounds()
                .expect("last item visible at minimum height");
            assert!(exit.y + exit.height <= size.height - theme::edge(size.width));
            ui.click("关闭当前文档").unwrap();
            let targets: Vec<_> = ui.into_messages().filter_map(|m| match m {
                Message::CloseDocumentTab(id) => Some(id),
                Message::TabInput(id, input) if matches!(*input, Message::CloseDocumentTab(target) if target == id) => Some(id),
                _ => None,
            }).collect();
            assert_eq!(targets, active.into_iter().collect::<Vec<_>>());
        }
    }

    #[test]
    fn welcome_offers_open_and_a_contextual_pdf_drop_hint() {
        let (mut app, _) = App::boot(Options::default());
        let size = Size::new(560.0, 620.0);
        app.external_drop.hovering = true;
        for (path, target, show_hint) in [
            ("guide.PDF", None, true),
            (
                "guide.pdf",
                Some(file_drop::Target {
                    zone: file_drop::Zone::Sidebar,
                    slot: 1,
                }),
                false,
            ),
            ("diagram.png", None, false),
        ] {
            app.external_drop.path = Some(path.into());
            app.external_drop.target = target;
            let mut ui =
                iced_test::Simulator::with_size(iced::Settings::default(), size, app.view());
            assert_eq!(ui.find("打开为独立文档").is_ok(), show_hint);
            assert!(ui.find("尚未打开文档").is_ok());
            assert!(ui.find("+").is_err(), "no separate tab strip");
            ui.click("打开 PDF").expect("open is reachable");
            assert!(ui.into_messages().any(|m| matches!(m, Message::OpenDialog)));
        }
    }

    #[test]
    fn pages_sidebar_routes_wheel_events_by_pointer_location() {
        let window = Size::new(1360.0, 870.0);
        let (mut app, _) = App::boot(Options::default());
        app.sidebar.open = true;
        app.sidebar.show(sidebar::Tab::Pages);
        app.motion.sidebar.value = 1.0;
        app.motion.sidebar.target = 1.0;
        app.viewer.set_document(Arc::new(DocInfo {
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
                .filter(|message| matches!(message, Message::SidebarWheel(_)))
                .count();
            let expected = if in_sidebar { (0, 1) } else { (1, 0) };

            assert_eq!((reader_scrolls, sidebar_scrolls), expected, "{messages:?}");
        }
    }

    #[test]
    fn dragging_the_panel_edge_resizes_without_pressing_the_reader() {
        use sidebar_resize::Resize;
        let window = Size::new(1360.0, 870.0);
        let (mut app, _) = App::boot(Options::default());
        app.viewer.set_document(Arc::new(DocInfo {
            id: 1,
            path: PathBuf::new(),
            title: String::new(),
            pages: vec![PageSize {
                width: 612.0,
                height: 792.0,
            }],
            outline: Vec::new(),
        }));
        let width = app.sidebar_width(window.width);
        let x = theme::edge(window.width) + width + sidebar_resize::HIT_WIDTH / 2.0;
        let start = Point::new(x, 400.0);
        let end = Point::new(x + 120.0, 400.0);
        let mut ui = iced_test::Simulator::with_size(iced::Settings::default(), window, app.view());
        ui.point_at(start);
        ui.simulate([iced::Event::Mouse(mouse::Event::ButtonPressed(
            mouse::Button::Left,
        ))]);
        ui.point_at(end);
        ui.simulate([
            iced::Event::Mouse(mouse::Event::CursorMoved { position: end }),
            iced::Event::Mouse(mouse::Event::ButtonReleased(mouse::Button::Left)),
        ]);
        let mut events = Vec::new();
        for message in ui.into_messages() {
            match message {
                Message::SidebarResize(event) => events.push(event),
                Message::Viewer(Interaction::Pressed { .. } | Interaction::Dragged { .. }) => {
                    panic!("resize leaked into the document: {message:?}");
                }
                _ => {}
            }
        }
        assert_eq!(
            events,
            [
                Resize::Begin,
                Resize::Preview(width + 120.0),
                Resize::Finish(width + 120.0)
            ]
        );
    }

    #[test]
    fn outline_sidebar_captures_wheel_for_smooth_scrolling() {
        let (mut app, _) = App::boot(Options::default());
        app.sidebar.open = true;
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
                    title: format!("Chapter {i}"),
                    depth: 0,
                    page: Some(i % 20),
                })
                .collect(),
        });
        app.sidebar.set_document(&doc);
        app.viewer.set_document(doc);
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
            messages
                .iter()
                .any(|m| matches!(m, Message::SidebarScrolled(_))),
            "{messages:?}"
        );
        assert_eq!(
            messages
                .iter()
                .filter(|m| matches!(m, Message::SidebarWheel(56.0)))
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
        app.viewer.set_document(Arc::new(DocInfo {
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

    /// Start-up renders the first screen before there is a window to lay
    /// out, so what it assumes about the layout has to hold.
    #[test]
    fn page_view_size_is_where_the_layout_puts_it() {
        let window = Size::new(1360.0, 870.0);

        for (sidebar, requested) in [(true, None), (true, Some(480.0)), (false, Some(480.0))] {
            let (mut app, _) = App::boot(Options::default());
            app.sidebar.open = true;
            app.motion.sidebar.value = 1.0;
            app.motion.sidebar.target = 1.0;
            if let Some(requested) = requested {
                let _ = app.update(Message::SidebarResize(sidebar_resize::Resize::Begin));
                let _ = app.update(Message::SidebarResize(sidebar_resize::Resize::Finish(
                    requested,
                )));
                assert_eq!(app.sidebar_width(window.width), requested);
            }
            app.sidebar.open = sidebar;
            app.motion.sidebar.value = if sidebar { 1.0 } else { 0.0 };
            app.motion.sidebar.target = app.motion.sidebar.value;
            app.viewer.set_document(Arc::new(DocInfo {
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

            assert_eq!(sizes, [page_view_size(&app, window)]);
        }
    }
}

pub mod wheel_gate;
