//! Top window chrome: shared toolbar controls and platform-specific layouts.

mod macos;
mod windows;

use std::time::Duration;

use iced::advanced::layout::{self, Layout};
use iced::advanced::renderer;
use iced::advanced::widget::{Operation, Tree, Widget};
use iced::advanced::{Clipboard, Shell, mouse};
use iced::widget::{button, container, mouse_area, row, scrollable, slider, space, text, tooltip};
use iced::{Center, Color, Element, Event, Fill, Length, Point, Rectangle, Size, Vector};

use crate::annotation::AnnotationMessage;
use crate::app::{App, Message, ToolbarControl, ViewMode, WindowAction};
use crate::ui::icon::Icon;
use crate::ui::organizer;
use crate::ui::theme::{self, ChromeStyle, Palette};
use crate::ui::viewer::{Fit, MAX_ZOOM, MIN_ZOOM};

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
const SELECTION_WIDTH: f32 = 72.0;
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
    NoEdit,
    AnchorsOnly,
}

#[cfg(test)]
fn compact_read_width(width: f32) -> f32 {
    (width - theme::edge(width) * 2.0 - WINDOW_WIDTH - COMPACT_GAP).clamp(1.0, READ_WIDTH)
}

fn read_tools_content_width(app: &App, include_open: bool, include_sidebar: bool) -> f32 {
    read_tools_width_at(app, include_open, include_sidebar, CenterLevel::Full)
}

fn read_tools_width_at(
    app: &App,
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

    // Zoom / grid readout (and optional slider track)
    width += TOOL_GAP + SLIDER_LABEL_WIDTH;
    if matches!(level, CenterLevel::Full | CenterLevel::NoFit) {
        width += SLIDER_GAP + SLIDER_WIDTH;
    }

    if app.view_mode == ViewMode::Reader && level == CenterLevel::Full {
        width += 2.0 * (TOOL_GAP + TOOL_SIZE);
    }

    width += TOOL_GAP + DIVIDER_WIDTH;

    if level != CenterLevel::NoEdit {
        if app.view_mode == ViewMode::Organizer {
            width += TOOL_GAP + SELECTION_WIDTH;
        }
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

fn drag_area<'a>(content: impl Into<Element<'a, Message>>) -> Element<'a, Message> {
    Element::new(WindowDragArea {
        content: content.into(),
    })
}

/// Captures unhandled left-button clicks over a toolbar control (such as a disabled
/// button or disabled page input) so rapid clicks or double-clicks never fall through
/// to the enclosing [`WindowDragArea`] and trigger window maximize or drag.
fn block_window_drag<'a>(content: impl Into<Element<'a, Message>>) -> Element<'a, Message> {
    Element::new(ControlGuard {
        content: content.into(),
    })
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
        container(content)
            .width(width)
            .height(height)
            .padding([pad_y, pad_x])
            .align_y(Center)
            .style(move |_| theme::capsule(palette)),
    )
}

fn drag_space(width: impl Into<Length>, height: f32) -> Element<'static, Message> {
    drag_area(space().width(width).height(height))
}

struct WindowDragArea<'a> {
    content: Element<'a, Message>,
}

#[derive(Default)]
struct WindowDragState {
    pressed: Option<Point>,
    previous_click: Option<mouse::Click>,
}

impl Widget<Message, iced::Theme, iced::Renderer> for WindowDragArea<'_> {
    fn tag(&self) -> iced::advanced::widget::tree::Tag {
        iced::advanced::widget::tree::Tag::of::<WindowDragState>()
    }

    fn state(&self) -> iced::advanced::widget::tree::State {
        iced::advanced::widget::tree::State::new(WindowDragState::default())
    }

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
        if shell.is_event_captured() {
            let state = tree.state.downcast_mut::<WindowDragState>();
            state.pressed = None;
            state.previous_click = None;
            return;
        }
        if !cursor.is_over(layout.bounds()) {
            tree.state.downcast_mut::<WindowDragState>().pressed = None;
            return;
        }

        let state = tree.state.downcast_mut::<WindowDragState>();
        match event {
            Event::Mouse(mouse::Event::CursorMoved { position }) => {
                if state
                    .pressed
                    .is_some_and(|pressed| pressed.distance(*position) >= 4.0)
                {
                    state.pressed = None;
                    state.previous_click = None;
                    shell.publish(Message::DragWindow);
                    shell.capture_event();
                }
            }
            Event::Mouse(mouse::Event::ButtonPressed(mouse::Button::Left)) => {
                if let Some(position) = cursor.position() {
                    let click =
                        mouse::Click::new(position, mouse::Button::Left, state.previous_click);
                    state.previous_click = Some(click);
                    if click.kind() == mouse::click::Kind::Double {
                        state.pressed = None;
                        shell.publish(Message::WindowAction(WindowAction::Maximize));
                    } else {
                        state.pressed = Some(position);
                    }
                    shell.capture_event();
                }
            }
            Event::Mouse(mouse::Event::ButtonReleased(mouse::Button::Left)) => {
                state.pressed = None;
            }
            _ => {}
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
        let content = self.content.as_widget().mouse_interaction(
            &tree.children[0],
            layout,
            cursor,
            viewport,
            renderer,
        );
        if content == mouse::Interaction::None && cursor.is_over(layout.bounds()) {
            mouse::Interaction::Idle
        } else {
            content
        }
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
}

struct ControlGuard<'a> {
    content: Element<'a, Message>,
}

impl Widget<Message, iced::Theme, iced::Renderer> for ControlGuard<'_> {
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
        if !shell.is_event_captured()
            && cursor.is_over(layout.bounds())
            && matches!(
                event,
                Event::Mouse(
                    mouse::Event::ButtonPressed(mouse::Button::Left)
                        | mouse::Event::ButtonReleased(mouse::Button::Left)
                )
            )
        {
            shell.capture_event();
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
    ) -> Option<iced::advanced::overlay::Element<'b, Message, iced::Theme, iced::Renderer>> {
        self.content.as_widget_mut().overlay(
            &mut tree.children[0],
            layout,
            renderer,
            viewport,
            translation,
        )
    }
}

fn capsule_scroller(palette: Palette, status: scrollable::Status) -> scrollable::Style {
    let base = theme::scroller(palette, status);
    let mut rail = base.horizontal_rail;
    rail.background = None;
    rail.scroller.background = Color::TRANSPARENT.into();

    scrollable::Style {
        container: container::Style::default(),
        vertical_rail: rail,
        horizontal_rail: rail,
        gap: None,
        auto_scroll: base.auto_scroll,
    }
}

/// Fixed leading width inside the Windows left capsule: outer padding (20) +
/// Open folder button (30) + gap (2) + divider (1) + gap (2).
pub(super) const WIN_LEFT_LEADING: f32 =
    CAPSULE_PADDING_X * 2.0 + TOOL_SIZE + TOOL_GAP + DIVIDER_WIDTH + TOOL_GAP;

/// Width added to the Windows left capsule when Undo & Redo buttons are shown:
/// gap (2) + divider (1) + gap (2) + Undo (30) + gap (2) + Redo (30).
pub(super) const WIN_LEFT_UNDO_REDO: f32 =
    TOOL_GAP + DIVIDER_WIDTH + TOOL_GAP + TOOL_SIZE + TOOL_GAP + TOOL_SIZE;

fn file_capsule_for(app: &App, capsule_width: f32, show_undo_redo: bool) -> Element<'_, Message> {
    let palette = app.palette;
    let lang = app.language;
    let doc = app.viewer.document();
    let editable = doc.is_some() && app.opening.is_none() && !app.document_busy();

    let middle: Element<'_, Message> = if app.tab_entries().len() > 1 {
        let trailing = if show_undo_redo {
            WIN_LEFT_UNDO_REDO
        } else {
            0.0
        };
        let zone_width = (capsule_width - WIN_LEFT_LEADING - trailing).max(48.0);
        block_window_drag(crate::ui::tabs::windows_inline_strip(
            app,
            zone_width,
            theme::CONTROL,
        ))
    } else {
        let title: Element<'_, Message> = match (doc, app.opening_path()) {
            (_, Some(path)) => {
                text(lang.opening_file(&path.file_name().unwrap_or_default().to_string_lossy()))
                    .size(theme::TEXT)
                    .color(palette.muted)
                    .wrapping(text::Wrapping::None)
                    .into()
            }
            (Some(doc), None) => text(format!(
                "{}{}",
                if app.is_dirty() { "● " } else { "" },
                doc.path
                    .file_name()
                    .map(|name| name.to_string_lossy().into_owned())
                    .unwrap_or_else(|| doc.title.clone()),
            ))
            .size(theme::TEXT)
            .font(super::strong())
            .color(palette.text)
            .wrapping(text::Wrapping::None)
            .into(),
            (None, None) => text(lang.pick("打开 PDF 或图片", "Open PDF or image"))
                .size(theme::TEXT)
                .font(super::strong())
                .color(palette.muted)
                .into(),
        };
        container(title)
            .width(Fill)
            .padding([0.0, 4.0])
            .clip(true)
            .into()
    };

    let mut content = row![
        tool(
            app,
            ToolbarControl::Open,
            Icon::Open,
            lang.pick("文件菜单", "File menu"),
            Some(Message::ToggleMore),
            app.more_open,
        ),
        divider(palette),
        middle,
    ]
    .spacing(TOOL_GAP)
    .align_y(Center)
    .width(Fill);

    if show_undo_redo {
        content = content
            .push(divider(palette))
            .push(tool(
                app,
                ToolbarControl::Undo,
                Icon::Undo,
                lang.pick("撤销  Ctrl+Z", "Undo  Ctrl+Z"),
                (editable && app.can_undo()).then_some(Message::Undo),
                false,
            ))
            .push(tool(
                app,
                ToolbarControl::Redo,
                Icon::Redo,
                lang.pick("重做  Ctrl+Y", "Redo  Ctrl+Y"),
                (editable && app.can_redo()).then_some(Message::Redo),
                false,
            ));
    }

    content.into()
}

fn read_tools(app: &App, include_open: bool, include_sidebar: bool) -> Element<'_, Message> {
    read_tools_at(app, include_open, include_sidebar, CenterLevel::Full)
}

fn read_tools_at(
    app: &App,
    include_open: bool,
    include_sidebar: bool,
    level: CenterLevel,
) -> Element<'_, Message> {
    let palette = app.palette;
    let lang = app.language;
    let doc = app.viewer.document();
    let when_open = |message: Message| doc.is_some().then_some(message);
    let editable = doc.is_some() && app.opening.is_none() && !app.document_busy();
    let has_target = !app.target_slots().is_empty();
    let mode = app.view_mode;

    let mut tools = row![].spacing(2).align_y(Center);
    if include_open {
        tools = tools.push(tool(
            app,
            ToolbarControl::Open,
            Icon::Open,
            lang.pick("文件菜单", "File menu"),
            Some(Message::ToggleMore),
            app.more_open,
        ));
    }
    if include_sidebar {
        tools = tools
            .push(tool(
                app,
                ToolbarControl::Sidebar,
                Icon::Sidebar,
                lang.pick("侧栏  Ctrl+B", "Sidebar  Ctrl+B"),
                Some(Message::ToggleSidebar),
                app.sidebar.open,
            ))
            .push(divider(palette));
    }
    if level == CenterLevel::AnchorsOnly {
        tools = tools.push(tool(
            app,
            ToolbarControl::Annotate,
            Icon::Annotate,
            lang.pick("标注工具栏", "Annotation tools"),
            (doc.is_some() && mode == ViewMode::Reader)
                .then_some(Message::Annotation(AnnotationMessage::ToggleMode)),
            doc.is_some() && mode == ViewMode::Reader && app.annotation.mode_open,
        ));
        return tools.width(Length::Shrink).into();
    }

    tools = tools
        .push(tool(
            app,
            ToolbarControl::Reader,
            Icon::Document,
            lang.pick("单页", "Single page"),
            Some(Message::SetReadingLayout(false)),
            mode == ViewMode::Reader && !app.viewer.is_double_page(),
        ))
        .push(tool(
            app,
            ToolbarControl::DoublePage,
            Icon::DoublePage,
            lang.pick("双页", "Two-page"),
            Some(Message::SetReadingLayout(true)),
            mode == ViewMode::Reader && app.viewer.is_double_page(),
        ))
        .push(tool(
            app,
            ToolbarControl::Organizer,
            Icon::Organizer,
            lang.pick("页面编排", "Page organizer"),
            Some(Message::SetView(ViewMode::Organizer)),
            mode == ViewMode::Organizer,
        ))
        .push(divider(palette));

    let show_slider = matches!(level, CenterLevel::Full | CenterLevel::NoFit);
    match mode {
        ViewMode::Reader => {
            let zoom = app.viewer.zoom();
            let readout = format!("{:.0}%", zoom * 100.0);
            if show_slider {
                let zoom_slider = slider(MIN_ZOOM..=MAX_ZOOM, zoom, Message::ZoomTo)
                    .step(0.01_f32)
                    .default(1.0_f32)
                    .width(SLIDER_WIDTH)
                    .height(24)
                    .style(move |_, _| slider_style(palette));

                tools = tools.push(labeled_slider(
                    app,
                    ToolbarControl::Zoom,
                    readout,
                    Message::ZoomReset,
                    lang.pick("原始大小  Ctrl+0", "Actual size  Ctrl+0"),
                    zoom_slider.into(),
                ));
            } else {
                tools = tools.push(compact_readout(
                    app,
                    ToolbarControl::Zoom,
                    readout,
                    Message::ZoomReset,
                    lang.pick("原始大小  Ctrl+0", "Actual size  Ctrl+0"),
                ));
            }
            if level == CenterLevel::Full {
                tools = tools
                    .push(tool(
                        app,
                        ToolbarControl::FitWidth,
                        Icon::FitWidth,
                        lang.pick("适合宽度  Ctrl+1", "Fit width  Ctrl+1"),
                        when_open(Message::Fit(Fit::Width)),
                        doc.is_some() && app.viewer.fit() == Fit::Width,
                    ))
                    .push(tool(
                        app,
                        ToolbarControl::FitPage,
                        Icon::FitPage,
                        lang.pick("适合页面  Ctrl+2", "Fit page  Ctrl+2"),
                        when_open(Message::Fit(Fit::Page)),
                        doc.is_some() && app.viewer.fit() == Fit::Page,
                    ));
            }
        }
        ViewMode::Organizer => {
            let readout = format!(
                "{:.0}%",
                (app.organizer.track / organizer::DEFAULT_TRACK) * 100.0
            );
            if show_slider {
                let grid_slider = slider(
                    organizer::MIN_TRACK..=organizer::MAX_TRACK,
                    app.organizer.track,
                    Message::GridSize,
                )
                .step(10.0_f32)
                .width(SLIDER_WIDTH)
                .height(24)
                .style(move |_, _| slider_style(palette));

                tools = tools.push(labeled_slider(
                    app,
                    ToolbarControl::Grid,
                    readout,
                    Message::GridSize(organizer::DEFAULT_TRACK),
                    lang.pick("重置网格大小  Ctrl+0", "Reset grid size  Ctrl+0"),
                    grid_slider.into(),
                ));
            } else {
                tools = tools.push(compact_readout(
                    app,
                    ToolbarControl::Grid,
                    readout,
                    Message::GridSize(organizer::DEFAULT_TRACK),
                    lang.pick("重置网格大小  Ctrl+0", "Reset grid size  Ctrl+0"),
                ));
            }
        }
    }

    tools = tools.push(divider(palette));

    if level != CenterLevel::NoEdit {
        if mode == ViewMode::Organizer {
            let selection = lang.selected_pages(app.organizer.selected.len());
            tools = tools.push(
                container(text(selection).size(11).color(palette.muted))
                    .width(72)
                    .center_y(theme::CONTROL),
            );
        }

        tools = tools
            .push(tool(
                app,
                ToolbarControl::RotateLeft,
                Icon::RotateLeft,
                lang.pick("向左旋转  Ctrl+Shift+R", "Rotate left  Ctrl+Shift+R"),
                (editable && has_target).then_some(Message::Rotate(-1)),
                false,
            ))
            .push(tool(
                app,
                ToolbarControl::RotateRight,
                Icon::RotateRight,
                lang.pick("向右旋转  Ctrl+R", "Rotate right  Ctrl+R"),
                (editable && has_target).then_some(Message::Rotate(1)),
                false,
            ))
            .push(tool(
                app,
                ToolbarControl::Extract,
                Icon::Extract,
                lang.pick("提取页面", "Extract pages"),
                (editable && has_target).then_some(Message::Extract),
                false,
            ))
            .push(tool(
                app,
                ToolbarControl::Delete,
                Icon::Delete,
                lang.pick("删除页面  Delete", "Delete pages  Delete"),
                (editable && app.can_delete()).then_some(Message::DeletePages),
                false,
            ))
            .push(divider(palette));
    }

    tools = tools.push(tool(
        app,
        ToolbarControl::Annotate,
        Icon::Annotate,
        lang.pick("标注工具栏", "Annotation tools"),
        (doc.is_some() && mode == ViewMode::Reader)
            .then_some(Message::Annotation(AnnotationMessage::ToggleMode)),
        doc.is_some() && mode == ViewMode::Reader && app.annotation.mode_open,
    ));

    tools.width(Length::Shrink).into()
}

/// Declarative descriptor for a button in the top-right action toolbar.
/// Adding or removing an item here updates both Windows and macOS capsules.
struct ActionItem {
    control: ToolbarControl,
    icon: Icon,
    label_zh: &'static str,
    label_en: &'static str,
    message: fn(&App) -> Option<Message>,
}

const ACTION_ITEMS: &[ActionItem] = &[
    ActionItem {
        control: ToolbarControl::Search,
        icon: Icon::Search,
        label_zh: "查找",
        label_en: "Find",
        message: |app| app.viewer.document().is_some().then_some(Message::Find),
    },
    ActionItem {
        control: ToolbarControl::Print,
        icon: Icon::Print,
        label_zh: "打印",
        label_en: "Print",
        message: |app| app.viewer.document().is_some().then_some(Message::Print),
    },
    ActionItem {
        control: ToolbarControl::Compress,
        icon: Icon::Compress,
        label_zh: "压缩",
        label_en: "Compress",
        message: |app| {
            (app.viewer.document().is_some() && app.opening.is_none() && !app.document_busy())
                .then_some(Message::Compact)
        },
    },
    ActionItem {
        control: ToolbarControl::Export,
        icon: Icon::Export,
        label_zh: "导出",
        label_en: "Export",
        message: |app| app.viewer.document().is_some().then_some(Message::Export),
    },
    ActionItem {
        control: ToolbarControl::Theme,
        icon: Icon::Settings,
        label_zh: "设置",
        label_en: "Settings",
        message: |_| Some(Message::ShowSettings),
    },
];

fn action_tools(app: &App) -> Element<'_, Message> {
    let lang = app.language;
    let mut items = row![].spacing(TOOL_GAP).align_y(Center);
    for item in ACTION_ITEMS {
        items = items.push(tool(
            app,
            item.control,
            item.icon,
            lang.pick(item.label_zh, item.label_en),
            (item.message)(app),
            false,
        ));
    }
    items.width(Length::Shrink).into()
}

/// Action-tool drop priority when the Windows top bar narrows:
/// drop Compress -> Export -> Print -> Search -> Settings, keeping
/// Minimize / Maximize / Close visible at all widths.
fn action_visible_at(control: ToolbarControl, kept_count: usize) -> bool {
    let min_count = match control {
        ToolbarControl::Theme => 1,    // Settings stays longest
        ToolbarControl::Search => 2,   // Find
        ToolbarControl::Print => 3,    // Print
        ToolbarControl::Export => 4,   // Export
        ToolbarControl::Compress => 5, // Compress drops first
        _ => 1,
    };
    kept_count >= min_count
}

fn action_capsule_width(kept_actions: usize) -> f32 {
    if kept_actions == 0 {
        WINDOW_WIDTH
    } else {
        // Window controls (94) + divider+gaps (5) + kept_actions * 32 - 2 + padding (20)
        WINDOW_WIDTH + DIVIDER_WIDTH + TOOL_GAP + kept_actions as f32 * (TOOL_SIZE + TOOL_GAP)
    }
}

fn action_capsule_limited(app: &App, kept_actions: usize) -> Element<'_, Message> {
    if kept_actions == 0 {
        return window_controls(app);
    }
    let palette = app.palette;
    let lang = app.language;
    let mut items = row![].spacing(TOOL_GAP).align_y(Center);
    for item in ACTION_ITEMS {
        if action_visible_at(item.control, kept_actions) {
            items = items.push(tool(
                app,
                item.control,
                item.icon,
                lang.pick(item.label_zh, item.label_en),
                (item.message)(app),
                false,
            ));
        }
    }
    row![
        items.width(Length::Shrink),
        divider(palette),
        window_controls(app)
    ]
    .spacing(TOOL_GAP)
    .align_y(Center)
    .width(Length::Shrink)
    .into()
}

fn compact_readout<'a>(
    app: &'a App,
    control: ToolbarControl,
    readout: String,
    reset: Message,
    tip: &'a str,
) -> Element<'a, Message> {
    let palette = app.palette;
    let hover = app.toolbar_hover(control);
    let label = button(
        container(
            text(readout)
                .size(11)
                .color(palette.muted)
                .wrapping(text::Wrapping::None),
        )
        .width(SLIDER_LABEL_WIDTH)
        .center_y(theme::CONTROL)
        .align_x(Center),
    )
    .padding(0)
    .on_press(reset)
    .style(move |_, status| theme::ghost_button_motion(palette, status, false, hover));

    tooltip(
        hover_area(block_window_drag(label), control),
        super::hint(palette, tip),
        tooltip::Position::Bottom,
    )
    .gap(8)
    .delay(Duration::from_millis(450))
    .into()
}

fn hover_area<'a>(content: Element<'a, Message>, control: ToolbarControl) -> Element<'a, Message> {
    mouse_area(content)
        .on_enter(Message::ToolbarHover {
            control,
            hovered: true,
        })
        .on_exit(Message::ToolbarHover {
            control,
            hovered: false,
        })
        .into()
}

fn icon_tool<'a>(
    app: &'a App,
    control: ToolbarControl,
    icon: Icon,
    label: &'a str,
    color: Color,
    message: Option<Message>,
    active: bool,
) -> Element<'a, Message> {
    let palette = app.palette;
    let hover = app.toolbar_hover(control);

    let button: Element<'a, Message> = block_window_drag(
        button(container(icon.view(16.0, color)).center(theme::CONTROL))
            .padding(0)
            .on_press_maybe(message)
            .style(move |_, status| theme::ghost_button_motion(palette, status, active, hover)),
    );

    tooltip(
        hover_area(button, control),
        super::hint(palette, label),
        tooltip::Position::Bottom,
    )
    .gap(8)
    .delay(Duration::from_millis(450))
    .into()
}

fn tool<'a>(
    app: &'a App,
    control: ToolbarControl,
    icon: Icon,
    label: &'a str,
    message: Option<Message>,
    active: bool,
) -> Element<'a, Message> {
    let color = match (&message, active) {
        (None, _) => app.palette.faint,
        (_, true) => app.palette.on_accent,
        _ => app.palette.muted,
    };
    icon_tool(app, control, icon, label, color, message, active)
}

fn window_controls(app: &App) -> Element<'_, Message> {
    let maximized = app.window_maximized;
    let lang = app.language;

    row![
        window_tool(
            app,
            ToolbarControl::Minimize,
            Icon::Minimize,
            lang.pick("最小化", "Minimize"),
            WindowAction::Minimize,
        ),
        window_tool(
            app,
            ToolbarControl::Maximize,
            if maximized {
                Icon::Restore
            } else {
                Icon::Maximize
            },
            if maximized {
                lang.pick("还原", "Restore")
            } else {
                lang.pick("最大化", "Maximize")
            },
            WindowAction::Maximize,
        ),
        window_tool(
            app,
            ToolbarControl::Close,
            Icon::Close,
            lang.pick("关闭", "Close"),
            WindowAction::Close,
        ),
    ]
    .spacing(2)
    .align_y(Center)
    .into()
}

fn window_tool<'a>(
    app: &'a App,
    control: ToolbarControl,
    icon: Icon,
    label: &'a str,
    action: WindowAction,
) -> Element<'a, Message> {
    let color = if icon == Icon::Close {
        app.palette.danger
    } else {
        app.palette.muted
    };
    icon_tool(
        app,
        control,
        icon,
        label,
        color,
        Some(Message::WindowAction(action)),
        false,
    )
}

fn divider(palette: Palette) -> Element<'static, Message> {
    container(space().width(1).height(18))
        .style(move |_| theme::toolbar_divider(palette))
        .into()
}

fn labeled_slider<'a>(
    app: &'a App,
    control: ToolbarControl,
    label: String,
    reset: Message,
    hint: &'a str,
    slider: Element<'a, Message>,
) -> Element<'a, Message> {
    let palette = app.palette;
    let hover = app.toolbar_hover(control);
    let value = button(
        container(
            text(label)
                .size(theme::TEXT_SMALL)
                .color(palette.text)
                .wrapping(text::Wrapping::None),
        )
        .center_x(SLIDER_LABEL_WIDTH)
        .center_y(theme::CONTROL),
    )
    .padding(0)
    .on_press(reset)
    .style(move |_, status| theme::ghost_button_motion(palette, status, false, hover));

    let group: Element<'a, Message> = row![
        tooltip(value, super::hint(palette, hint), tooltip::Position::Bottom)
            .gap(8)
            .delay(Duration::from_millis(450)),
        slider,
    ]
    .spacing(4)
    .align_y(Center)
    .into();

    hover_area(group, control)
}

fn slider_style(palette: Palette) -> slider::Style {
    slider::Style {
        rail: slider::Rail {
            backgrounds: (
                Color {
                    a: if palette.is_dark { 0.24 } else { 0.18 },
                    ..palette.text
                }
                .into(),
                palette.accent.into(),
            ),
            width: 3.0,
            border: iced::border::rounded(1.5),
        },
        handle: slider::Handle {
            shape: slider::HandleShape::Circle {
                radius: theme::SLIDER_HANDLE_RADIUS,
            },
            background: palette.accent.into(),
            border_width: 0.0,
            border_color: Color::TRANSPARENT,
        },
    }
}

#[cfg(test)]
mod tests {
    use iced::{Event, Point, Size};

    use super::*;

    #[test]
    fn hover_wrapper_keeps_tool_clicks() {
        let (app, _) = crate::app::App::boot(crate::app::Options::default());
        let mut ui = iced_test::Simulator::with_size(
            iced::Settings::default(),
            Size::new(50.0, 50.0),
            tool(
                &app,
                ToolbarControl::Open,
                Icon::Open,
                "Open",
                Some(Message::OpenDialog),
                false,
            ),
        );
        let press = Event::Mouse(mouse::Event::ButtonPressed(mouse::Button::Left));
        let release = Event::Mouse(mouse::Event::ButtonReleased(mouse::Button::Left));

        ui.point_at(Point::new(25.0, 25.0));
        ui.simulate([press, release]);

        let messages: Vec<_> = ui.into_messages().collect();
        assert!(
            messages
                .iter()
                .any(|message| matches!(message, Message::OpenDialog))
        );
    }

    #[test]
    fn capsule_keeps_child_clicks_and_drags_blank_space() {
        let content = button(text(""))
            .width(30)
            .height(30)
            .padding(0)
            .on_press(Message::ZoomReset);
        let press = Event::Mouse(mouse::Event::ButtonPressed(mouse::Button::Left));
        let release = Event::Mouse(mouse::Event::ButtonReleased(mouse::Button::Left));

        let mut ui = iced_test::Simulator::with_size(
            iced::Settings::default(),
            Size::new(200.0, 50.0),
            capsule(content, 200.0, 50.0, Palette::DARK),
        );
        ui.point_at(Point::new(25.0, 25.0));
        ui.simulate([press.clone(), release.clone()]);

        let messages: Vec<_> = ui.into_messages().collect();
        assert_eq!(messages.len(), 1);
        assert!(matches!(messages[0], Message::ZoomReset));

        let mut ui = iced_test::Simulator::with_size(
            iced::Settings::default(),
            Size::new(200.0, 50.0),
            capsule(space().width(Fill).height(Fill), 200.0, 50.0, Palette::DARK),
        );
        ui.point_at(Point::new(150.0, 25.0));
        ui.simulate([
            press,
            Event::Mouse(mouse::Event::CursorMoved {
                position: Point::new(150.0, 33.0),
            }),
        ]);

        let messages: Vec<_> = ui.into_messages().collect();
        assert_eq!(messages.len(), 1);
        assert!(matches!(messages[0], Message::DragWindow));
    }

    #[test]
    fn capsule_drag_includes_its_padding() {
        let mut ui = iced_test::Simulator::with_size(
            iced::Settings::default(),
            Size::new(200.0, 50.0),
            capsule(space().width(Fill).height(Fill), 200.0, 50.0, Palette::DARK),
        );
        ui.point_at(Point::new(195.0, 25.0));
        ui.simulate([
            Event::Mouse(mouse::Event::ButtonPressed(mouse::Button::Left)),
            Event::Mouse(mouse::Event::CursorMoved {
                position: Point::new(195.0, 33.0),
            }),
        ]);

        let messages: Vec<_> = ui.into_messages().collect();
        assert_eq!(messages.len(), 1);
        assert!(matches!(messages[0], Message::DragWindow));
    }

    #[test]
    fn space_between_capsules_drags_the_window() {
        let mut ui = iced_test::Simulator::with_size(
            iced::Settings::default(),
            Size::new(200.0, 50.0),
            drag_space(Fill, 50.0),
        );
        ui.point_at(Point::new(100.0, 25.0));
        ui.simulate([
            Event::Mouse(mouse::Event::ButtonPressed(mouse::Button::Left)),
            Event::Mouse(mouse::Event::CursorMoved {
                position: Point::new(100.0, 33.0),
            }),
        ]);

        let messages: Vec<_> = ui.into_messages().collect();
        assert_eq!(messages.len(), 1);
        assert!(matches!(messages[0], Message::DragWindow));
    }

    #[cfg(windows)]
    #[test]
    fn background_double_click_maximizes_once_across_toolbar_layouts() {
        let (mut app, _) = crate::app::App::boot(crate::app::Options::default());

        for maximized in [false, true] {
            app.window_maximized = maximized;
            for width in [560.0, 1360.0] {
                let edge = theme::edge(width);
                let height = theme::chrome_height(width);
                let mut points = vec![
                    ("top center", Point::new(width / 2.0, edge / 2.0)),
                    ("top left", Point::new(edge * 2.0, edge / 2.0)),
                    ("top right", Point::new(width - edge * 2.0, edge / 2.0)),
                    ("left outside", Point::new(edge / 2.0, edge + height / 2.0)),
                    (
                        "right outside",
                        Point::new(width - edge / 2.0, edge + height / 2.0),
                    ),
                    (
                        "capsule padding",
                        Point::new(
                            edge + CAPSULE_PADDING_X / 2.0,
                            edge + CAPSULE_PADDING_Y / 2.0,
                        ),
                    ),
                ];
                if width < FULL_WIDTH {
                    let read_width = compact_capsule_width(&app, width);
                    points.push((
                        "capsule gap",
                        Point::new(edge + read_width + COMPACT_GAP / 2.0, edge + height / 2.0),
                    ));
                } else {
                    points.extend([
                        ("file capsule gap", Point::new(400.0, edge + height / 2.0)),
                        ("action capsule gap", Point::new(980.0, edge + height / 2.0)),
                    ]);
                }

                for (label, point) in points {
                    let mut ui = iced_test::Simulator::with_size(
                        iced::Settings::default(),
                        Size::new(width, 94.0),
                        view(&app, width),
                    );
                    ui.point_at(point);
                    ui.simulate(iced_test::simulator::click());
                    ui.simulate(iced_test::simulator::click());

                    let messages: Vec<_> = ui.into_messages().collect();
                    let maximizations = messages
                        .iter()
                        .filter(|message| {
                            matches!(message, Message::WindowAction(WindowAction::Maximize))
                        })
                        .count();
                    assert_eq!(
                        maximizations, 1,
                        "{label}: width={width}, maximized={maximized}, messages={messages:?}"
                    );
                    assert!(
                        !messages
                            .iter()
                            .any(|message| matches!(message, Message::DragWindow)),
                        "{label}: double click started a drag: {messages:?}"
                    );
                }
            }
        }
    }

    #[cfg(windows)]
    #[test]
    fn background_double_click_keeps_controls_and_overlays_isolated() {
        let (mut app, _) = crate::app::App::boot(crate::app::Options::default());
        let controls: Vec<(&str, Element<'_, Message>)> = vec![
            (
                "button",
                button(text(""))
                    .width(120)
                    .height(30)
                    .padding(0)
                    .on_press(Message::ZoomReset)
                    .into(),
            ),
            (
                "slider",
                slider(MIN_ZOOM..=MAX_ZOOM, 1.0_f32, Message::ZoomTo)
                    .width(120)
                    .height(30)
                    .into(),
            ),
            (
                "text input",
                iced::widget::text_input("", "")
                    .width(120)
                    .on_input(|_| Message::ZoomReset)
                    .into(),
            ),
            (
                "disabled button",
                block_window_drag(
                    button(text(""))
                        .width(120)
                        .height(30)
                        .padding(0)
                        .on_press_maybe(None),
                ),
            ),
            (
                "disabled text input",
                block_window_drag(
                    iced::widget::text_input("", "")
                        .width(120)
                        .on_input_maybe(Option::<fn(String) -> Message>::None),
                ),
            ),
        ];

        for (label, control) in controls {
            let mut ui = iced_test::Simulator::with_size(
                iced::Settings::default(),
                Size::new(200.0, 50.0),
                capsule(control, 200.0, 50.0, Palette::DARK),
            );
            ui.point_at(Point::new(70.0, 25.0));
            ui.simulate(iced_test::simulator::click());
            ui.simulate(iced_test::simulator::click());

            let messages: Vec<_> = ui.into_messages().collect();
            assert!(
                !messages.iter().any(|message| {
                    matches!(
                        message,
                        Message::DragWindow | Message::WindowAction(WindowAction::Maximize)
                    )
                }),
                "{label}: background gesture leaked from a control: {messages:?}"
            );
        }

        // Disabled toolbar buttons (e.g. Undo when stack is empty, Annotate in Organizer)
        // must also absorb rapid double-clicks without maximizing the window.
        {
            let disabled_undo = tool(&app, ToolbarControl::Undo, Icon::Undo, "Undo", None, false);
            let mut ui = iced_test::Simulator::with_size(
                iced::Settings::default(),
                Size::new(200.0, 50.0),
                capsule(disabled_undo, 200.0, 50.0, Palette::DARK),
            );
            ui.point_at(Point::new(CAPSULE_PADDING_X + theme::CONTROL * 0.5, 25.0));
            ui.simulate(iced_test::simulator::click());
            ui.simulate(iced_test::simulator::click());
            let messages: Vec<_> = ui.into_messages().collect();
            assert!(
                !messages.iter().any(|message| {
                    matches!(
                        message,
                        Message::DragWindow | Message::WindowAction(WindowAction::Maximize)
                    )
                }),
                "disabled toolbar tool leaked maximize/drag: {messages:?}"
            );
        }

        app.dialog = Some(crate::ui::dialog::State::new(
            crate::ui::dialog::Kind::Settings,
        ));
        app.dialog_motion = crate::motion::Tween::new(1.0);
        let size = Size::new(1360.0, 870.0);
        let mut ui = iced_test::Simulator::with_size(
            iced::Settings::default(),
            size,
            crate::ui::view_at(&app, size),
        );
        ui.point_at(Point::new(size.width / 2.0, theme::edge(size.width) / 2.0));
        ui.simulate(iced_test::simulator::click());
        ui.simulate(iced_test::simulator::click());
        let messages: Vec<_> = ui.into_messages().collect();
        assert!(
            !messages.iter().any(|message| {
                matches!(
                    message,
                    Message::DragWindow | Message::WindowAction(WindowAction::Maximize)
                )
            }),
            "modal backdrop did not isolate the toolbar: {messages:?}"
        );
    }

    #[cfg(windows)]
    #[test]
    fn background_gestures_stop_at_the_toolbar_lower_edge() {
        let (app, _) = crate::app::App::boot(crate::app::Options::default());

        for width in [560.0, 1360.0] {
            let mut ui = iced_test::Simulator::with_size(
                iced::Settings::default(),
                Size::new(width, 120.0),
                view(&app, width),
            );
            ui.point_at(Point::new(
                width / 2.0,
                theme::edge(width) + theme::chrome_height(width) + 2.0,
            ));
            ui.simulate(iced_test::simulator::click());
            ui.simulate(iced_test::simulator::click());
            assert!(ui.into_messages().next().is_none());
        }
    }

    #[cfg(windows)]
    #[test]
    fn immersive_top_edge_does_not_own_window_gestures() {
        let (mut app, _) = crate::app::App::boot(crate::app::Options::default());
        app.immersive = true;
        let size = Size::new(1360.0, 870.0);
        let mut ui = iced_test::Simulator::with_size(
            iced::Settings::default(),
            size,
            crate::ui::view_at(&app, size),
        );
        ui.point_at(Point::new(size.width / 2.0, theme::edge(size.width) / 2.0));
        ui.simulate(iced_test::simulator::click());
        ui.simulate(iced_test::simulator::click());
        assert!(ui.into_messages().next().is_none());
    }

    #[test]
    fn zoom_slider_drag_emits_continuous_values() {
        let zoom_slider: Element<'_, Message> =
            slider(MIN_ZOOM..=MAX_ZOOM, 1.0_f32, Message::ZoomTo)
                .step(0.01_f32)
                .width(SLIDER_WIDTH)
                .height(24)
                .style(|_: &iced::Theme, _| slider_style(Palette::DARK))
                .into();
        let mut ui = iced_test::Simulator::with_size(
            iced::Settings::default(),
            Size::new(SLIDER_WIDTH, 24.0),
            zoom_slider,
        );
        let press = Event::Mouse(mouse::Event::ButtonPressed(mouse::Button::Left));

        ui.point_at(Point::new(10.0, 12.0));
        ui.simulate([press]);
        ui.point_at(Point::new(50.0, 12.0));
        ui.simulate([Event::Mouse(mouse::Event::CursorMoved {
            position: Point::new(50.0, 12.0),
        })]);

        let zooms: Vec<_> = ui
            .into_messages()
            .filter_map(|message| match message {
                Message::ZoomTo(zoom) => Some(zoom),
                _ => None,
            })
            .collect();
        assert!(zooms.len() >= 2);
        assert!(zooms.windows(2).any(|pair| pair[0] != pair[1]));
        assert!(
            zooms
                .iter()
                .any(|zoom| !crate::ui::viewer::ZOOM_STEPS.contains(zoom))
        );
    }

    #[test]
    fn full_capsules_fit_at_the_breakpoint() {
        let read_width =
            (FULL_WIDTH - theme::edge(FULL_WIDTH) * 2.0 - FILE_WIDTH - ACTION_WIDTH - 24.0)
                .clamp(480.0, READ_WIDTH);

        assert!(read_width >= 480.0);
        assert!(read_width <= READ_WIDTH);
    }

    #[test]
    fn compact_toolbar_keeps_its_capsule_bounded() {
        let (app, _) = crate::app::App::boot(crate::app::Options::default());

        for width in [560.0, 850.0, 1100.0, 1279.0] {
            let read_width = compact_capsule_width(&app, width);
            let total = theme::edge(width) * 2.0 + read_width + COMPACT_GAP + WINDOW_WIDTH;

            assert!(read_width > 0.0);
            assert!(read_width <= READ_WIDTH);
            assert!(total <= width, "{total} > {width}");
        }

        let content_width = read_tools_content_width(&app, true, true) + CAPSULE_PADDING_X * 2.0;
        assert_eq!(compact_capsule_width(&app, 1279.0), content_width);
        assert_eq!(
            compact_capsule_width(&app, 560.0),
            compact_read_width(560.0)
        );
    }

    #[test]
    fn window_controls_remain_clickable_across_toolbar_layouts() {
        let (mut app, _) = crate::app::App::boot(crate::app::Options {
            chrome: Some(ChromeStyle::Windows),
            ..crate::app::Options::default()
        });

        for palette in [Palette::DARK, Palette::LIGHT] {
            app.palette = palette;
            for mode in [ViewMode::Reader, ViewMode::Organizer] {
                app.view_mode = mode;
                for maximized in [false, true] {
                    app.window_maximized = maximized;
                    for width in [
                        560.0, 850.0, 1100.0, 1279.0, 1280.0, 1360.0, 1559.0, 1560.0, 1715.0,
                    ] {
                        let mut ui = iced_test::Simulator::with_size(
                            iced::Settings::default(),
                            Size::new(width, 94.0),
                            view(&app, width),
                        );
                        let right = width - theme::edge(width) - CAPSULE_PADDING_X;
                        let y = theme::edge(width) + theme::chrome_height(width) / 2.0;
                        for index in (0..3).rev() {
                            ui.point_at(Point::new(
                                right - TOOL_SIZE / 2.0 - index as f32 * (TOOL_SIZE + TOOL_GAP),
                                y,
                            ));
                            ui.simulate(iced_test::simulator::click());
                        }
                        let actions: Vec<_> = ui
                            .into_messages()
                            .filter_map(|message| {
                                if let Message::WindowAction(action) = message {
                                    Some(action)
                                } else {
                                    None
                                }
                            })
                            .collect();
                        assert!(
                            matches!(
                                actions.as_slice(),
                                [
                                    WindowAction::Minimize,
                                    WindowAction::Maximize,
                                    WindowAction::Close
                                ]
                            ),
                            "window controls clipped: width={width}, mode={mode:?}, maximized={maximized}, dark={}, actions={actions:?}",
                            palette.is_dark
                        );
                    }
                }
            }
        }
    }

    #[test]
    fn macos_chrome_renders_preview_header_and_full_height_sidebar_layout() {
        use std::path::PathBuf;
        use std::sync::Arc;
        use std::time::Instant;

        let window = Size::new(1360.0, 870.0);
        let (mut app, _) = crate::app::App::boot(crate::app::Options {
            chrome: Some(ChromeStyle::MacOs),
            ..crate::app::Options::default()
        });
        assert_eq!(app.chrome_style, ChromeStyle::MacOs);
        assert_eq!(app.palette.chrome, ChromeStyle::MacOs);

        let doc = Arc::new(crate::engine::DocInfo {
            id: 1,
            path: PathBuf::from("preview-sample.pdf"),
            title: String::new(),
            pages: vec![
                crate::engine::PageSize {
                    width: 612.0,
                    height: 792.0,
                };
                5
            ],
            outline: Vec::new(),
        });
        app.order.reset(5);
        app.viewer_order.reset(5);
        app.sidebar.set_document(&doc);
        app.viewer.set_document(doc);

        let mut ui = iced_test::Simulator::with_size(
            iced::Settings {
                default_font: crate::ui::font(),
                ..iced::Settings::default()
            },
            window,
            app.view(),
        );
        ui.simulate([Event::Window(iced::window::Event::RedrawRequested(
            Instant::now(),
        ))]);
        assert!(ui.find("preview-sample.pdf").is_ok());
        assert!(ui.find("第 1 / 5 页").is_ok());

        #[cfg(not(target_os = "macos"))]
        {
            ui.click("preview-sample.pdf").unwrap();
        }

        let messages: Vec<Message> = ui.into_messages().collect();
        #[cfg(not(target_os = "macos"))]
        assert!(
            messages.iter().any(|m| matches!(m, Message::ToggleMore)),
            "clicking document title in non-macOS mac-chrome mode should open File menu: {messages:?}"
        );

        let sizes: Vec<Size> = messages
            .into_iter()
            .filter_map(|message| match message {
                Message::Viewer(crate::ui::viewer::Interaction::Resized(size)) => Some(size),
                _ => None,
            })
            .collect();
        assert_eq!(
            sizes,
            [crate::ui::page_view_size_for(
                ChromeStyle::MacOs,
                window,
                app.motion.sidebar.value,
                app.sidebar.width,
            )]
        );
    }

    #[test]
    fn toolbar_probe_writes_layout_snapshots() {
        if std::env::var_os("FOLIO_TOOLBAR_PROBE").is_none() {
            return;
        }

        let (mut app, _) = crate::app::App::boot(crate::app::Options::default());
        let directory = std::path::Path::new("target/toolbar-probe");
        std::fs::create_dir_all(directory).unwrap();

        for maximized in [false, true] {
            app.window_maximized = maximized;
            for width in [
                560.0, 850.0, 1100.0, 1279.0, 1280.0, 1360.0, 1559.0, 1560.0, 1715.0,
            ] {
                let mut ui = iced_test::Simulator::with_size(
                    iced::Settings::default(),
                    Size::new(width, 94.0),
                    view(&app, width),
                );
                let snapshot = ui.snapshot(&app.theme()).unwrap();
                snapshot
                    .matches_image(directory.join(format!("{width}-{maximized}.png")))
                    .unwrap();
            }
        }
    }
}
