//! Print draft and source selection. Paper sides and source thumbnails
//! deliberately have independent navigation and page numbering.

mod controls;
mod paper;
pub mod presets;

use crate::annotation::rasterize::AnnotationExportSnapshot;
use crate::engine::print::layout::{Appearance, Layout, Mode, Paper, Plan, Scale, Sides};
use crate::engine::print::preview::Request;
use std::sync::Arc;

use iced::widget::{
    Column, button, column, container, grid, row, scrollable, space, text, text_input,
};
use iced::{Center, Element, Fill, Length};

use super::super::theme;
use super::*;
use crate::app::{App, Message as AppMessage, Once};
use crate::engine::PageSize;
use crate::engine::print::{
    DeviceSettings, Duplex, Orientation, PaperChoice, PrinterInfo, Selection,
};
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

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Subset {
    #[default]
    All,
    Odd,
    Even,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Number {
    Copies,
    Columns,
    Rows,
    Percent,
    TileScale,
    Overlap,
    First,
    Last,
}

#[derive(Debug, Clone)]
pub enum Message {
    Preset(presets::Action),
    Scope(Scope),
    Range(String),
    TogglePage(u32),
    PreviewStart(u32),
    Orientation(Orientation),
    Duplex(Duplex),
    Copies(u16),
    Number(Number, String),
    Grid(Option<(u8, u8)>),
    Layout(Layout),
    Appearance(Appearance),
    Subset(Subset),
    Reverse(bool),
    Collate(bool),
    Side(u32),
    Rendered {
        serial: u64,
        revision: u64,
        bitmap: Once<Result<crate::engine::Bitmap, String>>,
    },
    SelectPrinter(String),
    SelectPaper(crate::engine::print::PaperChoice),
    OfflinePaper(PaperChoice),
    Properties,
    SaveLayout,
    SaveComments,
    SaveTo(u64, Option<std::path::PathBuf>),
    Saving(u64, u32),
    Saved(u64, Result<std::path::PathBuf, String>),
    Confirm,
    SystemDialog,
    // Results of work sent off the UI thread.
    Devices(u64, Once<Result<Vec<PrinterInfo>, String>>),
    Device {
        serial: u64,
        revision: u64,
        printer: String,
        settings: Once<Result<DeviceSettings, String>>,
    },
    PropertiesDone {
        serial: u64,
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
    pub device_revision: u64,
    pub device: Option<Result<DeviceSettings, String>>,
    offline_paper: PaperChoice,
    pub presets: presets::Editor,
    pub scope: Scope,
    pub range: String,
    pub from_organizer: Vec<u32>,
    pub subset: Subset,
    pub reverse: bool,
    pub collate: bool,
    pub layout: Layout,
    pub appearance: Appearance,
    pub annotations: Arc<AnnotationExportSnapshot>,
    custom_grid: bool,
    invalid: std::collections::HashMap<Number, String>,
    pub plan: Option<Arc<Plan>>,
    pub saving: Option<Arc<std::sync::atomic::AtomicBool>>,
    pub saved_sides: u32,
    pub choosing: bool,
    pub comments: bool,
    pub side: u32,
    pub revision: u64,
    requested: Option<(crate::engine::print::layout::Side, Appearance)>,
    pub image: Option<iced::widget::image::Handle>,
    pub preview_error: Option<String>,
    pub validation: Option<String>,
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
            device_revision: 0,
            device: None,
            offline_paper: PaperChoice::standard().next().unwrap(),
            presets: Default::default(),
            scope: Scope::All,
            range: String::new(),
            from_organizer: Vec::new(),
            subset: Subset::All,
            reverse: false,
            collate: true,
            layout: Layout::default(),
            appearance: Appearance::default(),
            annotations: Arc::default(),
            custom_grid: false,
            invalid: Default::default(),
            plan: None,
            saving: None,
            saved_sides: 0,
            choosing: false,
            comments: false,
            side: 0,
            revision: 0,
            requested: None,
            image: None,
            preview_error: None,
            validation: None,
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
        let mut pages = self.selection().resolve(self.page_count);
        if self.scope == Scope::Range {
            pages.retain(|page| match self.subset {
                Subset::All => true,
                Subset::Odd => page % 2 == 0,
                Subset::Even => page % 2 == 1,
            });
        }
        if self.reverse {
            pages.reverse();
        }
        pages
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
        if page >= self.page_count || self.busy() {
            return;
        }
        // All is the initial state. The first click starts a manual selection.
        let mut pages = if self.scope == Scope::All {
            Vec::new()
        } else {
            let mut pages = self.pages();
            if self.reverse {
                pages.reverse();
            }
            pages
        };
        match pages.binary_search(&page) {
            Ok(index) => {
                pages.remove(index);
            }
            Err(index) => pages.insert(index, page),
        }
        self.scope = Scope::Range;
        self.subset = Subset::All;
        self.range = format_range(&pages);
    }

    pub fn can_duplex(&self) -> bool {
        self.device
            .as_ref()
            .is_some_and(|device| device.as_ref().is_ok_and(DeviceSettings::can_duplex))
    }

    pub fn can_print(&self) -> bool {
        !self.busy()
            && self.device.as_ref().is_some_and(|device| device.is_ok())
            && self.plan.is_some()
            && self.validation.is_none()
    }

    pub fn can_save_layout(&self) -> bool {
        !self.busy()
            && !self.device_pending()
            && self.plan.is_some()
            && !self.layout_pdf_too_large()
    }

    pub fn layout_pdf_too_large(&self) -> bool {
        self.plan.as_ref().is_some_and(|plan| {
            self.appearance
                .layout_pdf_bitmap_dpi()
                .is_some_and(|dpi| plan.paper.bitmap_dimensions(dpi / 72.0).is_none())
        })
    }

    pub fn busy(&self) -> bool {
        self.properties_open || self.choosing || self.saving.is_some()
    }

    pub fn output_orientation(&self) -> Orientation {
        match (self.orientation, self.layout.mode) {
            (Orientation::Auto, Mode::Booklet) => Orientation::Landscape,
            (Orientation::Auto, Mode::Multiple) if self.layout.columns != self.layout.rows => {
                if self.layout.columns > self.layout.rows {
                    Orientation::Landscape
                } else {
                    Orientation::Portrait
                }
            }
            _ => self.orientation,
        }
    }

    pub fn output_duplex(&self) -> Duplex {
        if !self.can_duplex() {
            return Duplex::Simplex;
        }
        match self.layout.mode {
            Mode::Booklet if self.layout.sides == Sides::Both => {
                if self.output_orientation() == Orientation::Landscape {
                    Duplex::ShortEdge
                } else {
                    Duplex::LongEdge
                }
            }
            Mode::Booklet | Mode::Poster => Duplex::Simplex,
            _ => self.duplex,
        }
    }

    pub fn paper(&self) -> Paper {
        let orientation = self.output_orientation();
        self.device
            .as_ref()
            .and_then(|r| r.as_ref().ok())
            .map_or_else(
                || {
                    let landscape = orientation == Orientation::Landscape;
                    self.offline_paper
                        .standard_size(landscape)
                        .unwrap_or_else(|| Paper::a4(landscape))
                },
                |d| d.paper(orientation),
            )
    }

    fn number_text(&self, field: Number) -> String {
        if let Some(raw) = self.invalid.get(&field) {
            return raw.clone();
        }
        match field {
            Number::Copies => self.copies.to_string(),
            Number::Columns => self.layout.columns.to_string(),
            Number::Rows => self.layout.rows.to_string(),
            Number::Percent => self.layout.percent.to_string(),
            Number::TileScale => self.layout.poster_percent.to_string(),
            Number::Overlap => self.layout.overlap_mm.to_string(),
            Number::First => self.layout.first_sheet.to_string(),
            Number::Last => self
                .layout
                .last_sheet
                .map(|s| s.to_string())
                .unwrap_or_default(),
        }
    }

    fn number(&mut self, field: Number, raw: String) {
        self.invalid.remove(&field);
        match (field, raw.trim().parse::<u32>()) {
            (Number::Copies, Ok(n @ 1..=999)) => self.copies = n as u16,
            (Number::Columns, Ok(n @ 1..=10)) => self.layout.columns = n as u8,
            (Number::Rows, Ok(n @ 1..=10)) => self.layout.rows = n as u8,
            (Number::Percent, Ok(n @ 1..=1000)) => self.layout.percent = n as u16,
            (Number::TileScale, Ok(n @ 1..=1000)) => self.layout.poster_percent = n as u16,
            (Number::Overlap, Ok(n @ 0..=100)) => self.layout.overlap_mm = n as u16,
            (Number::First, Ok(n)) if n > 0 => self.layout.first_sheet = n,
            (Number::Last, _) if raw.trim().is_empty() => self.layout.last_sheet = None,
            (Number::Last, Ok(n)) if n > 0 => self.layout.last_sheet = Some(n),
            _ => {
                self.invalid.insert(field, raw);
            }
        }
    }

    pub fn change(&mut self, message: Message) {
        if self.busy() {
            return;
        }
        self.error = None;
        let mut reset = true;
        match message {
            Message::Scope(scope) => {
                self.scope = scope;
                self.subset = Subset::All;
            }
            Message::TogglePage(page) => self.toggle_page(page),
            Message::Range(value) => {
                self.range = value;
                self.scope = Scope::Range;
            }
            Message::Orientation(value) => self.orientation = value,
            Message::OfflinePaper(value)
                if !self.device_pending() && !matches!(self.device, Some(Ok(_))) =>
            {
                self.offline_paper = value;
            }
            Message::Duplex(value) => {
                self.duplex = value;
                reset = false;
            }
            Message::Copies(value) => {
                self.copies = value.clamp(1, 999);
                self.invalid.remove(&Number::Copies);
                reset = false;
            }
            Message::Collate(value) => {
                self.collate = value;
                reset = false;
            }
            Message::Subset(value) => self.subset = value,
            Message::Reverse(value) => self.reverse = value,
            Message::Number(field, value) => {
                self.number(field, value);
                reset = field != Number::Copies;
            }
            Message::Grid(value) => {
                self.custom_grid = value.is_none();
                if let Some((cols, rows)) = value {
                    self.layout.columns = cols;
                    self.layout.rows = rows;
                    self.invalid.remove(&Number::Columns);
                    self.invalid.remove(&Number::Rows);
                }
            }
            Message::Layout(value) => {
                reset = self.layout.mode != value.mode || self.layout.sides != value.sides;
                if self.layout.mode != value.mode {
                    self.invalid.retain(|key, _| *key == Number::Copies);
                }
                if value.scale != Scale::Custom {
                    self.invalid.remove(&Number::Percent);
                }
                self.layout = value;
            }
            Message::Appearance(value) => {
                self.appearance = value;
                reset = false;
            }
            Message::Side(index) => {
                self.side = index;
                reset = false;
            }
            _ => return,
        }
        if reset {
            self.side = 0;
        }
    }

    fn build_plan(&self, sizes: &[PageSize], lang: Language) -> Result<Plan, String> {
        if let Some(field) = self.invalid.keys().next() {
            return Err(match field {
                Number::Copies => lang.pick("份数应为 1–999。", "Enter 1–999 copies."),
                Number::Columns | Number::Rows => {
                    lang.pick("列数和行数应为 1–10。", "Use 1–10 columns and rows.")
                }
                Number::Percent | Number::TileScale => {
                    lang.pick("缩放比例应为 1–1000%。", "Enter a scale of 1–1000%.")
                }
                Number::Overlap => {
                    lang.pick("重叠宽度应为 0–100 毫米。", "Use an overlap of 0–100 mm.")
                }
                Number::First | Number::Last => {
                    lang.pick("请填写有效的纸张编号。", "Enter valid sheet numbers.")
                }
            }
            .to_owned());
        }
        if self.scope == Scope::Range && parse_range(&self.range, self.page_count).is_none() {
            return Err(lang
                .pick(
                    "页码无效，请按 1-3, 5 的格式输入。",
                    "Invalid page range. Try 1-3, 5.",
                )
                .to_owned());
        }
        Plan::new(sizes, &self.pages(), self.paper(), self.layout)
    }

    pub fn refresh(&mut self, sizes: &[PageSize], lang: Language) -> Option<Request> {
        self.validation = None;
        let plan = match self.build_plan(sizes, lang) {
            Ok(plan) => plan,
            Err(error) => {
                self.plan = None;
                self.revision = self.revision.wrapping_add(1);
                self.preview_error = None;
                self.image = None;
                self.requested = None;
                self.validation = Some(error);
                return None;
            }
        };
        self.side = self.side.min(plan.count - 1);
        self.plan = Some(Arc::new(plan));
        self.preview_request()
    }

    fn preview_request(&mut self) -> Option<Request> {
        let side = self.plan.as_ref()?.side(self.side)?;
        // The source and annotation snapshot are fixed for this dialog.
        // Copies, collation and duplex may change without touching the image.
        if self.preview_error.is_none()
            && self
                .requested
                .as_ref()
                .is_some_and(|(old, appearance)| old == &side && appearance == &self.appearance)
        {
            return None;
        }
        self.revision = self.revision.wrapping_add(1);
        self.requested = Some((side.clone(), self.appearance));
        self.preview_error = None;
        self.image = None;
        Some(Request {
            doc: self.doc,
            side,
            appearance: self.appearance,
            annotations: Arc::clone(&self.annotations),
        })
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

    // Merge overlapping intervals before expansion. Repeating a long
    // range should never allocate a copy of the document for every repeat.
    let mut ranges = Vec::new();
    for part in raw
        .split([',', '，', '、'])
        .map(str::trim)
        .filter(|part| !part.is_empty())
    {
        let (from, to) = match part.split_once(['-', '–', '—']) {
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
        ranges.push((from - 1, to));
    }

    ranges.sort_unstable();
    let mut pages = Vec::new();
    let mut end: u32 = 0;
    for (start, to) in ranges {
        pages.extend(end.max(start)..to);
        end = end.max(to);
    }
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
    let enabled = !state.busy();
    let pages = state.pages();

    let wide = panel_width >= 730.0;
    let height = (window_height - 250.0).clamp(300.0, 660.0);
    let settings = controls::view(state, p, lang);
    let preview = paper::view(app, state, &pages, if wide { height } else { 430.0 });
    let body: Element<'a, AppMessage> = if wide {
        let controls_width = ((panel_width - 72.0) * 0.52).clamp(390.0, 462.0);
        let settings = scrollable(container(settings).width(Fill).padding(Padding {
            right: 14.0,
            ..Padding::ZERO
        }))
        .width(controls_width)
        .height(height)
        .style(move |_, status| theme::scroller(p, status));
        row![settings, preview].spacing(20).into()
    } else {
        column![settings, preview].spacing(20).into()
    };

    let mut footer = row![].spacing(8).align_y(Center);
    if state.saving.is_some() {
        let total = if state.comments {
            state.pages().len() as u32
        } else {
            state.plan.as_ref().map_or(0, |plan| plan.count)
        };
        footer = footer.push(note(
            format!(
                "{}  {} / {total}",
                if state.comments {
                    lang.pick("正在汇总注释…", "Summarizing comments…")
                } else {
                    lang.pick("正在保存排版 PDF…", "Saving layout PDF…")
                },
                state.saved_sides
            ),
            p,
        ));
    } else {
        let secondary = |label, message, available: bool| {
            button(text(label).size(theme::TEXT_CHROME))
                .padding([8, 9])
                .on_press_maybe((enabled && available).then_some(event(message)))
                .style(move |_, status| theme::ghost_button(p, status, false))
        };
        footer = footer
            .push(secondary(
                lang.pick("系统打印…", "System dialog…"),
                Message::SystemDialog,
                true,
            ))
            .push(secondary(
                lang.pick("保存排版 PDF…", "Save layout PDF…"),
                Message::SaveLayout,
                state.can_save_layout(),
            ));
    }
    let actions = row![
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
        .style(
            move |_, status| if matches!(status, button::Status::Disabled) {
                theme::ghost_button(p, status, false)
            } else {
                theme::primary_button(p, status)
            }
        ),
    ]
    .spacing(8)
    .align_y(Center);
    let content = content.push(body).push(rule(p));
    if panel_width < 526.0 {
        content.push(footer).push(actions)
    } else {
        content.push(footer.push(actions.width(Fill)))
    }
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
        let selected = state.scope != Scope::All
            && if state.reverse {
                pages.binary_search_by(|n| page.cmp(n)).is_ok()
            } else {
                pages.binary_search(&page).is_ok()
            };
        page_cell(page, size, thumbnail, selected, !state.busy(), p)
    });
    let flow = grid(cells)
        .fluid(74.0)
        .spacing(6)
        .height(grid::Sizing::EvenlyDistribute(Length::Shrink));

    container(
        scrollable(column![flow].width(Fill))
            .id(PREVIEW_SCROLL)
            .height(Fill)
            .style(move |_, status| theme::scroller(p, status)),
    )
    .padding(8)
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
    const MAX_WIDTH: f32 = 60.0;
    const MAX_HEIGHT: f32 = 62.0;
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
        assert_eq!(
            parse_range("4-8, 1-4, 6-7, 2-, 10", 10),
            Some((0..10).collect())
        );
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

    #[test]
    fn reverse_range_and_subset_are_composed_before_imposition() {
        let mut s = state(12, 1);
        s.change(Message::Range("3–7、9，11-".into()));
        s.change(Message::Subset(Subset::Odd));
        s.change(Message::Reverse(true));
        assert_eq!(s.pages(), [10, 8, 6, 4, 2]);
        s.change(Message::TogglePage(4));
        assert_eq!(s.pages(), [10, 8, 6, 2]);
        s.change(Message::Scope(Scope::All));
        s.change(Message::Layout(Layout {
            mode: Mode::Multiple,
            ..Default::default()
        }));
        assert_eq!(s.output_orientation(), Orientation::Landscape);
        s.change(Message::Grid(None));
        s.change(Message::Number(Number::Columns, "0".into()));
        let sizes = [PageSize {
            width: 612.0,
            height: 792.0,
        }; 12];
        assert!(s.refresh(&sizes, Language::En).is_none());
        s.change(Message::Grid(Some((2, 3))));
        assert_eq!(s.output_orientation(), Orientation::Portrait);
        assert_eq!(s.refresh(&sizes, Language::En).unwrap().side.items.len(), 6);
        assert_eq!(s.plan.as_ref().unwrap().count, 2);
        let revision = s.revision;
        s.change(Message::Copies(3));
        assert!(s.refresh(&sizes, Language::En).is_none());
        assert_eq!(
            s.revision, revision,
            "keep the pending preview when only copies change"
        );
        s.change(Message::Side(1));
        assert!(s.refresh(&sizes, Language::En).is_some());
        assert_ne!(s.revision, revision);
    }
}
