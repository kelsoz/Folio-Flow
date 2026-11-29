//! The toolbar filename and its document switcher; document-local widgets are scoped by tab ID.
use super::{
    icon::Icon,
    theme::{self, Palette},
};
use crate::app::{App, Message, TabItem};
use iced::advanced::{
    Clipboard, Layout, Shell, Widget, layout, overlay, renderer,
    widget::{Operation, Tree, tree},
};
use iced::widget::{button, column, container, opaque, row, scrollable, space, text, tooltip};
use iced::{Center, Element, Event, Fill, Length, Rectangle, Size, Task, Vector, mouse};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::time::Duration;

const SCROLL_ID: &str = "document-switcher-list";
const MENU_WIDTH: f32 = 320.0;
const MAX_HEIGHT: f32 = 360.0;
const ROW_HEIGHT: f32 = 42.0;
const ROW_GAP: f32 = 2.0;
const PAD: f32 = 6.0;
const FOOTER: f32 = 32.0;
const SECTION_GAP: f32 = 4.0;
const CLOSE: f32 = 28.0;

pub(crate) fn reveal(index: usize) -> Task<Message> {
    // Align the current row to the top; the scrollable clamps at its actual viewport end.
    iced::widget::operation::scroll_to(
        SCROLL_ID,
        scrollable::AbsoluteOffset {
            x: 0.0,
            y: index as f32 * (ROW_HEIGHT + ROW_GAP),
        },
    )
}

pub(super) fn trigger(app: &App, width: f32) -> Element<'_, Message> {
    let path = app
        .opening
        .as_deref()
        .or_else(|| app.viewer.document().map(|d| d.path.as_path()));
    title_button(
        path,
        width,
        app.edits.dirty(),
        app.opening.is_some(),
        app.documents_open,
        app.palette,
    )
}

fn title_button(
    path: Option<&Path>,
    width: f32,
    dirty: bool,
    loading: bool,
    open: bool,
    p: Palette,
) -> Element<'static, Message> {
    let Some(path) = path else {
        return button(
            text("打开 PDF")
                .size(theme::TEXT)
                .font(super::strong())
                .color(p.muted),
        )
        .width(width)
        .height(theme::CONTROL)
        .padding([4, 3])
        .on_press(Message::OpenDialog)
        .style(move |_, status| theme::ghost_button(p, status, false))
        .into();
    };
    let name = path.file_name().unwrap_or_default().to_string_lossy();
    let fg = if open { p.on_accent } else { p.text };
    let mark = if loading {
        "… "
    } else if dirty {
        "● "
    } else {
        ""
    };
    let label_width = (width - 22.0 - if mark.is_empty() { 0.0 } else { 13.0 }).max(0.0);
    let label = format!("{mark}{}", short_label(&name, (label_width / 7.5) as usize));
    let arrow = if open {
        Icon::ChevronUp
    } else {
        Icon::ChevronDown
    };
    let title = row![
        container(
            text(label)
                .size(theme::TEXT)
                .font(super::strong())
                .color(fg)
                .wrapping(text::Wrapping::None)
        )
        .width(Fill)
        .clip(true),
        arrow.view(12.0, if open { fg } else { p.muted }),
    ]
    .spacing(3)
    .align_y(Center);
    tooltip(
        button(
            container(title)
                .width(Fill)
                .height(theme::CONTROL)
                .align_y(Center),
        )
        .width(width)
        .padding([0, 3])
        .on_press(Message::ToggleDocuments)
        .style(move |_, status| theme::ghost_button(p, status, open)),
        super::hint(p, path.display().to_string()),
        tooltip::Position::Bottom,
    )
    .gap(5)
    .delay(Duration::from_millis(450))
    .into()
}

pub(super) fn menu(app: &App, max_height: f32) -> Element<'_, Message> {
    document_list(&app.tab_items(), max_height, app.palette)
}

fn document_list(items: &[TabItem], max_height: f32, p: Palette) -> Element<'static, Message> {
    if items.is_empty() {
        return space().width(0).height(0).into();
    }
    let mut directories = HashMap::new();
    for item in items {
        directories
            .entry(item.path.file_name())
            .or_insert_with(Vec::new)
            .push(item.path.parent().unwrap_or(Path::new(".")));
    }
    let rows = items.iter().map(|item| {
        let group = &directories[&item.path.file_name()];
        let directory = (group.len() > 1)
            .then(|| directory_label(item.path.parent().unwrap_or(Path::new(".")), group));
        document_row(item, directory, p)
    });
    let content_height = items.len() as f32 * (ROW_HEIGHT + ROW_GAP) - ROW_GAP;
    let available = max_height.min(MAX_HEIGHT) - (2.0 * PAD + FOOTER + 1.0 + 2.0 * SECTION_GAP);
    let list = scrollable(
        column(rows)
            .spacing(ROW_GAP)
            .padding(iced::Padding::ZERO.right(8)),
    )
    .id(SCROLL_ID)
    .width(Fill)
    .height(content_height.min(available).max(1.0))
    .direction(scrollable::Direction::Vertical(
        scrollable::Scrollbar::new().width(5).scroller_width(5),
    ))
    .style(move |_, status| theme::scroller(p, status));
    // Keep Open available even when the document list overflows.
    let open = button(
        row![
            Icon::Open.view(15.0, p.muted),
            text("打开 PDF…").size(theme::TEXT_SMALL).color(p.text),
            space().width(Fill),
            text("Ctrl+O").size(11).color(p.muted)
        ]
        .spacing(7)
        .align_y(Center),
    )
    .height(FOOTER)
    .width(Fill)
    .padding([7, 9])
    .on_press(Message::OpenDialog)
    .style(move |_, status| theme::ghost_button(p, status, false));
    let rule = container(space().height(1))
        .width(Fill)
        .style(move |_| theme::rule(p));
    opaque(
        container(column![list, rule, open].spacing(SECTION_GAP))
            .width(MENU_WIDTH)
            .padding(PAD)
            .style(move |_| theme::popover(p)),
    )
}

// Count half-width text cells, not bytes: preserve UTF-8 and leave the file extension visible.
fn short_label(label: &str, budget: usize) -> String {
    let cells = |c: char| if c.is_ascii() { 1 } else { 2 };
    if label.chars().map(cells).sum::<usize>() <= budget {
        return label.to_owned();
    }
    if budget <= 2 {
        return "…".into();
    }
    let mut left = String::new();
    let mut used = 0;
    let head = (budget - 2) * 2 / 3;
    for c in label.chars() {
        if used + cells(c) > head {
            break;
        }
        left.push(c);
        used += cells(c);
    }
    left.push('…');
    let mut tail = Vec::new();
    used += 2;
    for c in label.chars().rev() {
        if used + cells(c) > budget {
            break;
        }
        used += cells(c);
        tail.push(c);
    }
    left.extend(tail.into_iter().rev());
    left
}

// Use the shortest distinctive directory suffix, not an identical truncated path prefix.
fn directory_label(parent: &Path, group: &[&Path]) -> String {
    let parts: Vec<_> = parent.components().collect();
    for i in (0..parts.len()).rev() {
        let suffix: PathBuf = parts[i..].iter().collect();
        if !group
            .iter()
            .any(|&other| other != parent && other.ends_with(&suffix))
        {
            return short_label(&suffix.to_string_lossy(), 21);
        }
    }
    if parts.is_empty() {
        ".".into()
    } else {
        short_label(&parent.to_string_lossy(), 21)
    }
}

fn document_row(
    item: &TabItem,
    directory: Option<String>,
    p: Palette,
) -> Element<'static, Message> {
    let active = item.active;
    let name = item.path.file_name().unwrap_or_default().to_string_lossy();
    let mut labels = column![
        text(short_label(&name, if active { 27 } else { 32 }))
            .size(theme::TEXT)
            .font(if active {
                super::strong()
            } else {
                super::font()
            })
            .color(p.text)
            .wrapping(text::Wrapping::None)
    ];
    if let Some(directory) = directory {
        labels = labels.push(
            text(directory)
                .size(11)
                .color(p.muted)
                .wrapping(text::Wrapping::None),
        );
    }
    let mark: Element<'_, Message> = if item.loading {
        text("…").size(14).color(p.muted).into()
    } else if item.dirty {
        text("●").size(10).color(p.accent).into()
    } else {
        Icon::Document.view(14.0, p.muted)
    };
    let mut line = row![
        container(mark).center_x(16),
        container(labels).width(Fill).clip(true)
    ]
    .spacing(7)
    .height(ROW_HEIGHT)
    .align_y(Center);
    if active {
        line = line.push(text("当前").font(super::strong()).size(11).color(p.muted));
    }
    let select = button(line)
        .width(Fill)
        .padding([0, 8])
        .on_press(Message::SelectDocumentTab(item.id))
        .style(move |_, status| theme::row_button(p, status, active));
    let mut full = item.path.display().to_string();
    if item.loading {
        full.push_str(" · 正在打开");
    }
    if item.dirty {
        full.push_str(" · 未保存");
    }
    let select = tooltip(select, super::hint(p, full), tooltip::Position::Bottom)
        .gap(5)
        .delay(Duration::from_millis(400));
    let close = tooltip(
        button(container(Icon::Close.view(12.0, p.muted)).center(CLOSE))
            .padding(0)
            .on_press(Message::CloseDocumentTab(item.id))
            .style(move |_, status| theme::ghost_button(p, status, false)),
        super::hint(p, format!("关闭 {name}")),
        tooltip::Position::Bottom,
    )
    .gap(5)
    .delay(Duration::from_millis(400));
    keyed(
        item.id,
        row![select, close]
            .spacing(2)
            .height(ROW_HEIGHT)
            .width(Fill)
            .align_y(Center)
            .into(),
    )
}

/// Keep local Iced state for the same tab only (pressed buttons, drag anchors, focused fields).
/// A keyed column hints at insertions/removals, but does not reset a same-length substitution.
fn keyed(id: u64, content: Element<'_, Message>) -> Element<'_, Message> {
    Element::new(Keyed { id, content })
}

pub(super) fn scope(id: Option<u64>, content: Element<'_, Message>) -> Element<'_, Message> {
    match id {
        Some(id) => keyed(id, content.map(move |m| Message::TabInput(id, Box::new(m)))),
        None => content,
    }
}

struct Keyed<'a> {
    id: u64,
    content: Element<'a, Message>,
}
struct Identity(u64);
impl Widget<Message, iced::Theme, iced::Renderer> for Keyed<'_> {
    fn size(&self) -> Size<Length> {
        self.content.as_widget().size()
    }
    fn tag(&self) -> tree::Tag {
        tree::Tag::of::<Identity>()
    }
    fn state(&self) -> tree::State {
        tree::State::new(Identity(self.id))
    }
    fn children(&self) -> Vec<Tree> {
        vec![Tree::new(&self.content)]
    }
    fn diff(&self, tree: &mut Tree) {
        let id = &mut tree.state.downcast_mut::<Identity>().0;
        if *id == self.id {
            tree.diff_children(std::slice::from_ref(&self.content));
        } else {
            *id = self.id;
            tree.children = self.children();
        }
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
        event: &Event,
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

#[cfg(test)]
mod tests {
    use super::*;
    use iced::Point;

    fn item(id: u64, path: &str) -> TabItem {
        TabItem {
            id,
            path: path.into(),
            active: id == 1,
            dirty: id == 2,
            loading: id == 1,
        }
    }

    #[test]
    fn menu_distinguishes_current_document_select_and_close_without_switching_first() {
        let items = [item(1, "alpha/report.pdf"), item(2, "beta/report.pdf")];
        let mut ui = iced_test::Simulator::with_size(
            iced::Settings::default(),
            Size::new(MENU_WIDTH, MAX_HEIGHT),
            document_list(&items, MAX_HEIGHT, Palette::LIGHT),
        );
        for label in ["alpha", "beta", "当前", "…", "●"] {
            assert!(ui.find(label).is_ok(), "missing {label}");
        }
        ui.click("beta").unwrap();
        ui.point_at(Point::new(
            MENU_WIDTH - PAD - 8.0 - CLOSE / 2.0,
            PAD + ROW_HEIGHT * 1.5 + ROW_GAP,
        ));
        ui.simulate(iced_test::simulator::click());
        let messages = ui.into_messages().collect::<Vec<_>>();
        assert!(
            matches!(
                messages.as_slice(),
                [Message::SelectDocumentTab(2), Message::CloseDocumentTab(2)]
            ),
            "{messages:?}"
        );
    }

    #[test]
    fn open_footer_stays_reachable_with_an_overflowing_list() {
        let items = (1..=25)
            .map(|i| item(i, &format!("{i}.pdf")))
            .collect::<Vec<_>>();
        for max_height in [170.0, MAX_HEIGHT, 800.0] {
            let height = max_height.min(MAX_HEIGHT);
            let mut ui = iced_test::Simulator::with_size(
                iced::Settings::default(),
                Size::new(MENU_WIDTH, height),
                document_list(&items, max_height, Palette::DARK),
            );
            ui.point_at(Point::new(42.0, PAD + ROW_HEIGHT / 2.0));
            ui.simulate([Event::Mouse(mouse::Event::WheelScrolled {
                delta: mouse::ScrollDelta::Pixels { x: 0.0, y: -2000.0 },
            })]);
            ui.click("25.pdf").unwrap();
            ui.point_at(Point::new(42.0, height - PAD - FOOTER / 2.0));
            ui.simulate(iced_test::simulator::click());
            assert!(matches!(
                ui.into_messages().collect::<Vec<_>>().as_slice(),
                [Message::SelectDocumentTab(25), Message::OpenDialog]
            ));
        }
    }

    #[test]
    fn filename_opens_switcher_or_file_picker_when_empty() {
        for path in [None, Some(Path::new("计划.pdf"))] {
            let mut ui = iced_test::Simulator::with_size(
                iced::Settings::default(),
                Size::new(122.0, theme::CONTROL),
                title_button(path, 122.0, false, false, false, Palette::LIGHT),
            );
            ui.click(if path.is_some() {
                "计划.pdf"
            } else {
                "打开 PDF"
            })
            .unwrap();
            let messages = ui.into_messages().collect::<Vec<_>>();
            if path.is_some() {
                assert!(matches!(messages.as_slice(), [Message::ToggleDocuments]));
            } else {
                assert!(matches!(messages.as_slice(), [Message::OpenDialog]));
            }
        }
    }

    #[test]
    fn long_labels_preserve_extensions_and_duplicate_names_show_distinct_folders() {
        let short = short_label("每月项目跟踪报告第一季度内部审阅版.pdf", 16);
        assert!(short.starts_with('每') && short.contains('…') && short.ends_with(".pdf"));
        let parents = [
            Path::new("projects/north/reports"),
            Path::new("projects/south/reports"),
        ];
        assert_ne!(
            directory_label(parents[0], &parents),
            directory_label(parents[1], &parents)
        );
        assert!(directory_label(parents[0], &parents).contains("north"));
    }

    #[test]
    fn document_focus_survives_redraw_but_not_a_tab_switch() {
        use iced::widget::text_input;
        type Field =
            text_input::State<<iced::Renderer as iced::advanced::text::Renderer>::Paragraph>;
        let make = |id| {
            scope(
                Some(id),
                text_input("", "").on_input(Message::FindInput).into(),
            )
        };
        let mut tree = Tree::new(make(20));
        tree.children[0].state.downcast_mut::<Field>().focus();
        tree.diff(make(20));
        assert!(tree.children[0].state.downcast_ref::<Field>().is_focused());
        tree.diff(make(21));
        assert!(!tree.children[0].state.downcast_ref::<Field>().is_focused());
    }
}
