//! The print dialog: printer, page selection, orientation, two-sided, copies,
//! and a preview of the pages that will come out.
//!
//! The preview shows each page's number and its own shape, so portrait and
//! landscape pages are told apart at a glance; a cached thumbnail is drawn
//! into the box when the sidebar already has one.

use iced::widget::{
    Column, button, column, container, grid, row, scrollable, space, text, text_input,
};
use iced::{Center, Element, Fill, Length};

use super::super::theme;
use super::*;
use crate::app::{App, Message as AppMessage, Once};
use crate::engine::PageSize;
use crate::engine::print::{DeviceSettings, Duplex, Orientation, PrinterInfo, Selection};
use crate::i18n::Language;

/// Which pages go to the printer.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Scope {
    All,
    Current,
    Odd,
    Even,
    Range,
}

#[derive(Debug, Clone)]
pub enum Message {
    Scope(Scope),
    Range(String),
    TogglePage(u32),
    PreviewStart(u32),
    Orientation(Orientation),
    Duplex(Duplex),
    Copies(u16),
    SelectPrinter(String),
    Properties,
    Confirm,
    SystemDialog,
    // Results of work sent off the UI thread.
    Devices(Once<Result<Vec<PrinterInfo>, String>>),
    Device {
        printer: String,
        settings: Once<Result<DeviceSettings, String>>,
    },
    PropertiesDone {
        printer: String,
        settings: Once<Result<Option<DeviceSettings>, String>>,
    },
    Started {
        /// Document the job is for; the dialog is already closed when it lands.
        doc: u64,
        target: Once<Result<crate::engine::print::Target, String>>,
    },
}

/// Wraps a dialog event so the view does not repeat the outer path.
fn event(message: Message) -> AppMessage {
    AppMessage::Dialog(super::Message::Print(message))
}

pub struct State {
    /// Document the dialog was opened for; a result that lands after a switch is dropped.
    pub doc: u64,
    pub owner: isize,
    pub page_count: u32,
    pub current_page: u32,
    pub printers: Option<Result<Vec<PrinterInfo>, String>>,
    pub selected: String,
    pub device: Option<Result<DeviceSettings, String>>,
    pub scope: Scope,
    pub range: String,
    preview_start: u32,
    pub orientation: Orientation,
    pub duplex: Duplex,
    pub copies: u16,
    /// The driver's own sheet is modal; the dialog waits for it.
    pub properties_open: bool,
    /// Why the last attempt did not reach the printer.
    pub error: Option<String>,
}

impl State {
    pub fn new(
        doc: u64,
        owner: isize,
        page_count: u32,
        current_page: u32,
        prefs: crate::preferences::PrintPreferences,
    ) -> Self {
        Self {
            doc,
            owner,
            page_count,
            current_page,
            printers: None,
            selected: prefs.printer.unwrap_or_default(),
            device: None,
            scope: Scope::All,
            range: String::new(),
            preview_start: 0,
            orientation: prefs.orientation,
            duplex: prefs.duplex,
            copies: prefs.copies.clamp(1, 999),
            properties_open: false,
            error: None,
        }
    }

    pub fn selection(&self) -> Selection {
        match self.scope {
            Scope::All => Selection::All,
            Scope::Current => Selection::Pages(vec![self.current_page]),
            Scope::Range => match parse_range(&self.range, self.page_count) {
                Some(pages) => Selection::Pages(pages),
                None => Selection::Pages(Vec::new()),
            },
            Scope::Odd => {
                Selection::Pages((0..self.page_count).filter(|page| page % 2 == 0).collect())
            }
            Scope::Even => {
                Selection::Pages((0..self.page_count).filter(|page| page % 2 == 1).collect())
            }
        }
    }

    pub fn pages(&self) -> Vec<u32> {
        self.selection().resolve(self.page_count)
    }

    pub fn preview_pages(&self) -> std::ops::Range<u32> {
        self.preview_start
            ..self
                .page_count
                .min(self.preview_start.saturating_add(PREVIEW_PAGE_LIMIT))
    }

    pub fn show_preview_group(&mut self, start: u32) {
        if start < self.page_count && start.is_multiple_of(PREVIEW_PAGE_LIMIT) {
            self.preview_start = start;
        }
    }

    pub fn toggle_page(&mut self, page: u32) {
        if page >= self.page_count || self.properties_open {
            return;
        }
        // All is the initial state. The first click starts a manual selection.
        let mut pages = if self.scope == Scope::All {
            Vec::new()
        } else {
            self.pages()
        };
        match pages.binary_search(&page) {
            Ok(index) => {
                pages.remove(index);
            }
            Err(index) => pages.insert(index, page),
        }
        self.scope = Scope::Range;
        self.range = format_range(&pages);
    }

    pub fn can_duplex(&self) -> bool {
        self.device
            .as_ref()
            .is_some_and(|device| device.as_ref().is_ok_and(DeviceSettings::can_duplex))
    }

    pub fn can_print(&self) -> bool {
        !self.properties_open
            && self.device.as_ref().is_some_and(|device| device.is_ok())
            && !self.pages().is_empty()
    }
}

/// Compact a sorted, zero-based selection for the editable print range.
fn format_range(pages: &[u32]) -> String {
    use std::fmt::Write;
    let mut result = String::new();
    let mut rest = pages;
    while let Some((&first, tail)) = rest.split_first() {
        rest = tail;
        let mut last = first;
        while rest.first() == Some(&(last + 1)) {
            last += 1;
            rest = &rest[1..];
        }
        if !result.is_empty() {
            result.push_str(", ");
        }
        let _ = write!(result, "{}", first + 1);
        if last != first {
            let _ = write!(result, "-{}", last + 1);
        }
    }
    result
}

/// Parses `1-3, 5` into zero-based page indices. An empty field means no
/// pages rather than a typo, so the print button just stays disabled.
pub fn parse_range(raw: &str, page_count: u32) -> Option<Vec<u32>> {
    if raw.trim().is_empty() {
        return Some(Vec::new());
    }

    let mut pages = Vec::new();
    for part in raw
        .split(',')
        .map(str::trim)
        .filter(|part| !part.is_empty())
    {
        let (from, to) = match part.split_once('-') {
            Some((from, to)) => {
                let from: u32 = from.trim().parse().ok()?;
                let to = match to.trim() {
                    "" => page_count,
                    to => to.parse().ok()?,
                };
                (from, to)
            }
            None => {
                let page: u32 = part.parse().ok()?;
                (page, page)
            }
        };

        if from == 0 || to < from || to > page_count {
            return None;
        }
        pages.extend((from - 1)..to);
    }

    pages.sort_unstable();
    pages.dedup();
    Some(pages)
}

pub(super) fn title(lang: Language) -> &'static str {
    lang.pick("打印", "Print")
}

fn count_note(lang: Language, pages: usize) -> String {
    match lang {
        Language::Zh => format!("将打印 {pages} 页"),
        Language::En if pages == 1 => "1 page will print".into(),
        Language::En => format!("{pages} pages will print"),
    }
}

pub(super) fn dialog_width(window_width: f32) -> f32 {
    (window_width - 64.0).clamp(1.0, 1120.0)
}

pub(super) fn view_print<'a>(
    app: &'a App,
    content: Column<'a, AppMessage>,
    panel_width: f32,
    window_height: f32,
) -> Column<'a, AppMessage> {
    let p = app.palette;
    let lang = app.language;
    let state = app
        .dialog
        .as_ref()
        .expect("print dialog")
        .print
        .as_ref()
        .expect("print state");
    let enabled = !state.properties_open;
    let pages = state.pages();

    let mut settings = column![].spacing(16).width(Fill).push(field(
        row![
            note(lang.pick("打印机", "Printer"), p),
            space().width(Fill),
            properties_button(p, lang, state, enabled),
        ]
        .align_y(Center)
        .into(),
        printer_list(app, state, p, lang, enabled),
    ));

    settings = settings.push(field(
        dimension_label(
            lang.pick("页面范围", "Pages"),
            count_note(lang, pages.len()),
            p,
        ),
        scope_control(state, p, lang),
    ));

    if state.scope == Scope::Range {
        settings = settings.push(field(
            note(range_hint(lang), p),
            text_input(range_hint(lang), &state.range)
                .on_input(move |value| event(Message::Range(value)))
                .padding([7, 9])
                .size(theme::TEXT_CHROME)
                .style(move |_, status| theme::input(p, status)),
        ));
        if parse_range(&state.range, state.page_count).is_none() {
            settings = settings.push(
                text(lang.pick(
                    "页码写法无效，请使用 1-3, 5 这样的格式。",
                    "Invalid pages; use a form like 1-3, 5.",
                ))
                .size(theme::TEXT_CHROME)
                .color(p.danger),
            );
        }
    }

    settings = settings
        .push(field(
            note(lang.pick("方向", "Orientation"), p),
            segment(
                vec![
                    choice(
                        lang.pick("自动", "Auto"),
                        state.orientation == Orientation::Auto,
                        enabled,
                        event(Message::Orientation(Orientation::Auto)),
                        p,
                    ),
                    choice(
                        lang.pick("纵向", "Portrait"),
                        state.orientation == Orientation::Portrait,
                        enabled,
                        event(Message::Orientation(Orientation::Portrait)),
                        p,
                    ),
                    choice(
                        lang.pick("横向", "Landscape"),
                        state.orientation == Orientation::Landscape,
                        enabled,
                        event(Message::Orientation(Orientation::Landscape)),
                        p,
                    ),
                ],
                p,
            ),
        ))
        .push(field(
            note(lang.pick("双面打印", "Two-sided"), p),
            segment(
                vec![
                    choice(
                        lang.pick("单面", "Single"),
                        state.duplex == Duplex::Simplex,
                        enabled,
                        event(Message::Duplex(Duplex::Simplex)),
                        p,
                    ),
                    choice(
                        lang.pick("双面（长边）", "Long edge"),
                        state.duplex == Duplex::LongEdge,
                        enabled && state.can_duplex(),
                        event(Message::Duplex(Duplex::LongEdge)),
                        p,
                    ),
                    choice(
                        lang.pick("双面（短边）", "Short edge"),
                        state.duplex == Duplex::ShortEdge,
                        enabled && state.can_duplex(),
                        event(Message::Duplex(Duplex::ShortEdge)),
                        p,
                    ),
                ],
                p,
            ),
        ))
        .push(
            row![
                text(lang.pick("份数", "Copies"))
                    .size(theme::TEXT_UI)
                    .width(Fill),
                copies_control(state.copies, enabled, p),
            ]
            .align_y(Center),
        );

    if !state.can_duplex() && state.device.as_ref().is_some_and(|device| device.is_ok()) {
        settings = settings.push(note(
            lang.pick(
                "此打印机不支持自动双面打印。",
                "This printer does not support two-sided printing.",
            ),
            p,
        ));
    }

    if state.properties_open {
        settings = settings.push(note(
            lang.pick("正在打印机属性中调整…", "Adjusting in printer properties…"),
            p,
        ));
    }

    if let Some(error) = state.error.as_deref() {
        settings = settings.push(text(error).size(theme::TEXT_CHROME).color(p.danger));
    }

    let wide = panel_width >= 760.0;
    let preview_height = if wide {
        (window_height - 252.0).clamp(220.0, 620.0)
    } else {
        240.0
    };
    let mut header = row![
        note(lang.pick("打印预览", "Print preview"), p),
        space().width(Fill)
    ]
    .align_y(Center)
    .spacing(6);
    if state.page_count > PREVIEW_PAGE_LIMIT {
        let group = state.preview_pages();
        let step = |label: &'static str, start: Option<u32>| {
            button(text(label).size(theme::TEXT_CHROME))
                .padding([2, 8])
                .on_press_maybe(
                    start
                        .filter(|_| enabled)
                        .map(|n| event(Message::PreviewStart(n))),
                )
                .style(move |_, status| theme::ghost_button(p, status, false))
        };
        header = header
            .push(step("‹", group.start.checked_sub(PREVIEW_PAGE_LIMIT)))
            .push(
                text(format!(
                    "{}–{} / {}",
                    group.start + 1,
                    group.end,
                    state.page_count
                ))
                .size(theme::TEXT_CAPTION)
                .color(p.muted),
            )
            .push(step(
                "›",
                (group.end < state.page_count).then_some(group.end),
            ));
    } else {
        header = header.push(
            text(lang.pick("点击缩略图选页", "Click thumbnails to select pages"))
                .size(theme::TEXT_CAPTION)
                .color(p.muted),
        );
    }
    let preview_pane = column![header, preview(app, state, &pages, p, preview_height)]
        .spacing(10)
        .width(Fill);
    let body: Element<'a, AppMessage> = if wide {
        row![settings.width(400), preview_pane].spacing(28).into()
    } else {
        column![settings, preview_pane].spacing(20).into()
    };

    content.push(body).push(rule(p)).push(
        row![
            button(
                text(lang.pick("使用系统打印对话框", "Use system print dialog"))
                    .size(theme::TEXT_CHROME)
            )
            .padding([8, 12])
            .on_press_maybe(enabled.then_some(event(Message::SystemDialog)))
            .style(move |_, status| theme::ghost_button(p, status, false)),
            space().width(Fill),
            secondary_button(
                p,
                lang.pick("取消", "Cancel"),
                AppMessage::Dialog(super::Message::Close),
            ),
            button(
                text(lang.pick("打印", "Print"))
                    .size(theme::TEXT_CHROME)
                    .font(super::super::strong())
            )
            .padding([8, 20])
            .on_press_maybe(state.can_print().then_some(event(Message::Confirm)))
            .style(move |_, status| theme::primary_button(p, status)),
        ]
        .spacing(8)
        .align_y(Center),
    )
}

const PREVIEW_PAGE_LIMIT: u32 = 240;
pub const PREVIEW_SCROLL: &str = "print-preview-pages";

/// Keep the grid in document order, even when no pages are selected.
fn preview<'a>(
    app: &'a App,
    state: &State,
    pages: &[u32],
    p: theme::Palette,
    height: f32,
) -> Element<'a, AppMessage> {
    let sizes = app.tab.viewer.document().map(|doc| doc.pages.as_slice());
    let cells = state.preview_pages().map(|page| {
        let size = sizes.and_then(|sizes| sizes.get(page as usize)).copied();
        let thumbnail = app.tab.viewer.thumbnail(page).cloned();
        let selected = state.scope != Scope::All && pages.binary_search(&page).is_ok();
        page_cell(page, size, thumbnail, selected, !state.properties_open, p)
    });
    let flow = grid(cells)
        .fluid(140.0)
        .spacing(10)
        .height(grid::Sizing::EvenlyDistribute(Length::Shrink));

    container(
        scrollable(column![flow].width(Fill))
            .id(PREVIEW_SCROLL)
            .height(Fill)
            .style(move |_, status| theme::scroller(p, status)),
    )
    .padding(16)
    .width(Fill)
    .height(height)
    .style(move |_| container::Style {
        background: Some(p.raised.into()),
        border: iced::Border {
            radius: p.radii().card.into(),
            ..Default::default()
        },
        ..container::Style::default()
    })
    .into()
}

fn page_cell<'a>(
    page: u32,
    size: Option<PageSize>,
    thumbnail: Option<iced::widget::image::Handle>,
    selected: bool,
    enabled: bool,
    p: theme::Palette,
) -> Element<'a, AppMessage> {
    const MAX_WIDTH: f32 = 124.0;
    const MAX_HEIGHT: f32 = 152.0;
    let (width, height) = match size {
        Some(size) if size.width > 0.0 && size.height > 0.0 => {
            crate::ui::organizer::fit_page(size, MAX_WIDTH, MAX_HEIGHT)
        }
        _ => (MAX_WIDTH * 0.72, MAX_HEIGHT),
    };

    let paper: Element<'a, AppMessage> = match thumbnail {
        Some(handle) => iced::widget::image(handle)
            .width(width)
            .height(height)
            .into(),
        None => container(space())
            .width(width)
            .height(height)
            .style(move |_| container::Style {
                background: Some(theme::PAPER.into()),
                border: iced::Border {
                    color: p.border,
                    width: 1.0,
                    radius: 2.0.into(),
                },
                ..container::Style::default()
            })
            .into(),
    };

    let label = container(text(page + 1).size(theme::TEXT_CAPTION).color(if selected {
        p.on_accent
    } else {
        p.muted
    }))
    .padding([2, 8])
    .style(move |_| container::Style {
        background: selected.then_some(p.accent.into()),
        border: iced::border::rounded(20),
        ..Default::default()
    });
    button(column![paper, label].spacing(5).align_x(Center).width(Fill))
        .width(Fill)
        .padding(6)
        .on_press_maybe(enabled.then_some(event(Message::TogglePage(page))))
        .style(move |_, status| {
            let mut style = theme::ghost_button(p, status, false);
            if selected {
                if !matches!(status, button::Status::Pressed) {
                    style.background = Some(p.accent_soft.into());
                }
                style.border = iced::border::rounded(p.radii().control)
                    .width(1.5)
                    .color(p.accent);
            }
            style
        })
        .into()
}

fn printer_list<'a>(
    app: &'a App,
    state: &State,
    p: theme::Palette,
    lang: Language,
    enabled: bool,
) -> Element<'a, AppMessage> {
    let _ = app;
    match &state.printers {
        None => note(lang.pick("正在读取打印机…", "Reading printers…"), p),
        Some(Err(error)) => text(error.clone())
            .size(theme::TEXT_CHROME)
            .color(p.danger)
            .into(),
        Some(Ok(printers)) if printers.is_empty() => {
            note(lang.pick("没有找到可用的打印机。", "No printers found."), p)
        }
        Some(Ok(printers)) => {
            let mut list = column![].spacing(4).width(Fill);
            for printer in printers {
                list = list.push(printer_row(
                    printer,
                    printer.name == state.selected,
                    enabled,
                    p,
                    lang,
                ));
            }
            container(scrollable(list).style(move |_, status| theme::scroller(p, status)))
                .max_height(96)
                .into()
        }
    }
}

fn printer_row<'a>(
    printer: &PrinterInfo,
    active: bool,
    enabled: bool,
    p: theme::Palette,
    lang: Language,
) -> Element<'a, AppMessage> {
    let message = event(Message::SelectPrinter(printer.name.clone()));
    button(
        row![
            text(printer.name.clone())
                .size(theme::TEXT_CHROME)
                .line_height(1.5)
                .width(Fill),
            if printer.is_default {
                text(lang.pick("默认", "Default"))
                    .size(theme::TEXT_CAPTION)
                    .color(p.muted)
            } else {
                text("").size(theme::TEXT_CAPTION)
            }
        ]
        .align_y(Center),
    )
    .padding([7, 10])
    .width(Fill)
    .on_press_maybe(enabled.then_some(message))
    .style(move |_, status| {
        let mut style = theme::ghost_button(p, status, false);
        if active {
            style.background = Some(p.accent_soft.into());
        }
        style.border = iced::Border {
            color: if active { p.accent } else { p.border },
            width: 1.0,
            radius: p.radii().control.into(),
        };
        style
    })
    .into()
}

fn properties_button<'a>(
    p: theme::Palette,
    lang: Language,
    state: &State,
    enabled: bool,
) -> Element<'a, AppMessage> {
    let label = lang.pick("打印机属性…", "Printer properties…");
    if enabled && state.device.as_ref().is_some_and(|device| device.is_ok()) {
        button(text(label).size(theme::TEXT_CHROME))
            .padding([2, 0])
            .on_press(event(Message::Properties))
            .style(move |_, status| theme::ghost_button(p, status, false))
            .into()
    } else {
        text(label).size(theme::TEXT_CHROME).color(p.faint).into()
    }
}

fn scope_control<'a>(state: &State, p: theme::Palette, lang: Language) -> Element<'a, AppMessage> {
    segment(
        vec![
            choice(
                lang.pick("全部", "All"),
                state.scope == Scope::All,
                true,
                event(Message::Scope(Scope::All)),
                p,
            ),
            choice(
                lang.pick("当前页", "Current"),
                state.scope == Scope::Current,
                true,
                event(Message::Scope(Scope::Current)),
                p,
            ),
            choice(
                lang.pick("奇数页", "Odd"),
                state.scope == Scope::Odd,
                true,
                event(Message::Scope(Scope::Odd)),
                p,
            ),
            choice(
                lang.pick("偶数页", "Even"),
                state.scope == Scope::Even,
                true,
                event(Message::Scope(Scope::Even)),
                p,
            ),
            choice(
                lang.pick("自定义", "Custom"),
                state.scope == Scope::Range,
                true,
                event(Message::Scope(Scope::Range)),
                p,
            ),
        ],
        p,
    )
}

fn copies_control<'a>(copies: u16, enabled: bool, p: theme::Palette) -> Element<'a, AppMessage> {
    let step = move |label: &'static str, value: u16, enabled: bool| {
        button(text(label).size(theme::TEXT_CHROME))
            .padding([2, 9])
            .on_press_maybe(enabled.then_some(event(Message::Copies(value))))
            .style(move |_, status| theme::ghost_button(p, status, false))
    };

    row![
        step("−", copies.saturating_sub(1), enabled && copies > 1),
        container(
            text(copies)
                .size(theme::TEXT_CHROME)
                .width(28)
                .align_x(Center)
        )
        .align_y(Center)
        .center_y(28.0),
        step("+", copies.saturating_add(1), enabled && copies < 999),
    ]
    .spacing(2)
    .align_y(Center)
    .into()
}

fn range_hint(lang: Language) -> &'static str {
    lang.pick("例如 1-3, 5", "e.g. 1-3, 5")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn state(pages: u32, current: u32) -> State {
        State::new(
            1,
            0,
            pages,
            current,
            crate::preferences::PrintPreferences::default(),
        )
    }

    #[test]
    fn range_parsing_accepts_lists_and_open_ends() {
        assert_eq!(parse_range("1-3, 5", 10), Some(vec![0, 1, 2, 4]));
        assert_eq!(parse_range("3", 10), Some(vec![2]));
        assert_eq!(parse_range("7-", 10), Some(vec![6, 7, 8, 9]));
        assert_eq!(parse_range("1,1,2", 10), Some(vec![0, 1]));
        assert_eq!(parse_range("", 10), Some(Vec::new()));
        assert_eq!(parse_range("  ", 10), Some(Vec::new()));
    }

    #[test]
    fn range_parsing_rejects_impossible_pages() {
        assert_eq!(parse_range("0", 10), None);
        assert_eq!(parse_range("5-3", 10), None);
        assert_eq!(parse_range("11", 10), None);
        assert_eq!(parse_range("1-11", 10), None);
        assert_eq!(parse_range("a", 10), None);
        assert_eq!(parse_range("1,,3", 10), Some(vec![0, 2]));
    }

    #[test]
    fn thumbnail_clicks_update_the_print_range_and_can_clear_it() {
        let mut s = state(10, 0);
        for page in [0, 4, 6] {
            s.toggle_page(page);
        }
        assert_eq!(s.scope, Scope::Range);
        assert_eq!(s.range, "1, 5, 7");
        assert_eq!(s.pages(), [0, 4, 6]);
        s.toggle_page(4);
        assert_eq!(s.range, "1, 7");
        s.toggle_page(0);
        s.toggle_page(6);
        assert!(s.range.is_empty() && s.pages().is_empty());
        assert!(!s.can_print());
        assert_eq!(s.preview_pages(), 0..10);
    }

    #[test]
    fn toggling_preserves_manual_ranges_presets_and_other_preview_groups() {
        let mut s = state(500, 0);
        s.scope = Scope::Range;
        s.range = "5, 1-3, 2".into();
        s.toggle_page(1);
        assert_eq!(s.range, "1, 3, 5");
        s.show_preview_group(240);
        assert_eq!(s.preview_pages(), 240..480);
        s.toggle_page(241);
        s.show_preview_group(480);
        assert_eq!(s.preview_pages(), 480..500);
        s.toggle_page(499);
        assert_eq!(s.pages(), [0, 2, 4, 241, 499]);
        s.show_preview_group(0);
        s.toggle_page(3);
        assert_eq!(s.range, "1, 3-5, 242, 500");

        let mut s = state(6, 3);
        s.scope = Scope::Current;
        s.toggle_page(1);
        assert_eq!(s.pages(), [1, 3]);
        s.scope = Scope::Odd;
        s.toggle_page(2);
        assert_eq!(s.pages(), [0, 4]);
        s.scope = Scope::Even;
        s.toggle_page(0);
        assert_eq!(s.pages(), [0, 1, 3, 5]);
        s.scope = Scope::All;
        s.toggle_page(4);
        assert_eq!(s.pages(), [4]);
    }

    #[test]
    fn odd_and_even_follow_page_numbers_not_indices() {
        let mut state = state(6, 0);
        state.scope = Scope::Odd;
        assert_eq!(state.pages(), vec![0, 2, 4]);
        state.scope = Scope::Even;
        assert_eq!(state.pages(), vec![1, 3, 5]);
    }
}
