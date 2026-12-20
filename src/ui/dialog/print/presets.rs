//! Reusable print options. Page selection and booklet sheet ranges belong
//! to the current document, never to the saved preset.
use super::*;
use crate::preferences::print_presets::{Preset, Presets};
use iced::widget::{checkbox, pick_list};

pub const NAME_FIELD: &str = "print-preset-name";

#[derive(Debug, Clone)]
pub enum Action {
    Select(String),
    Edit,
    Name(String),
    MakeDefault(bool),
    Save,
    Delete,
    ConfirmDelete,
    Cancel,
    Reset,
}

#[derive(Default)]
pub struct Editor {
    pub collection: Presets,
    pub active: Option<String>,
    pub pending_paper: Option<PaperChoice>,
    pub warning: Option<String>,
    editing: bool,
    deleting: bool,
    draft: String,
    make_default: bool,
}

impl Editor {
    pub fn warn(&mut self, warning: &str) {
        match &mut self.warning {
            Some(current) if !current.contains(warning) => {
                current.push(' ');
                current.push_str(warning);
            }
            None => self.warning = Some(warning.into()),
            _ => {}
        }
    }

    pub fn has_printer(&self) -> bool {
        self.active
            .as_deref()
            .and_then(|name| self.collection.get(name))
            .is_some_and(|preset| preset.printer.is_some())
    }

    pub fn printer_missing(&mut self, lang: Language) {
        self.pending_paper = None;
        self.warning = Some(
            lang.pick(
                "预设的打印机不可用。已保留排版，请另选打印机或保存排版 PDF。",
                "Preset printer unavailable. Select another printer or save the layout as a PDF.",
            )
            .into(),
        );
    }

    fn close(&mut self) {
        self.editing = false;
        self.deleting = false;
        self.draft.clear();
        self.make_default = false;
    }
}

impl State {
    pub(super) fn device_pending(&self) -> bool {
        self.printers.is_none()
            || (matches!(self.printers, Some(Ok(_)))
                && !self.selected.is_empty()
                && self.device.is_none())
            || self.properties_open
    }

    fn can_save_preset(&self) -> bool {
        !self.device_pending()
            && !self.presets.draft.trim().is_empty()
            && self
                .invalid
                .keys()
                .all(|field| matches!(field, Number::First | Number::Last))
    }

    pub fn load_presets(&mut self, lang: Language) {
        match Presets::load() {
            Ok(collection) => self.install_presets(collection, lang),
            Err(error) => {
                self.presets.warning = Some(format!(
                    "{} {error}",
                    lang.pick("读取打印预设失败。", "Could not read print presets.")
                ))
            }
        }
    }

    pub(crate) fn install_presets(&mut self, collection: Presets, lang: Language) {
        self.presets.collection = collection;
        if let Some(name) = self.presets.collection.default.clone() {
            self.preset_action(Action::Select(name), lang);
        }
    }

    fn current_preset(&self, name: String) -> Preset {
        let device = self.device.as_ref().and_then(|r| r.as_ref().ok());
        Preset {
            name,
            printer: device.map(|_| self.selected.clone()),
            paper: match device {
                Some(device) => device.paper_choice(),
                None => Some(self.offline_paper.clone()),
            },
            orientation: self.orientation,
            duplex: self.duplex,
            copies: self.copies,
            collate: self.collate,
            reverse: self.reverse,
            layout: Layout {
                first_sheet: 1,
                last_sheet: None,
                ..self.layout
            },
            appearance: self.appearance,
        }
    }

    pub fn restore_paper(&mut self, lang: Language) -> Option<PaperChoice> {
        let paper = self.presets.pending_paper.take()?;
        let device = self.device.as_ref()?.as_ref().ok()?;
        if device.paper_choice().is_some_and(|p| p.matches(&paper)) {
            return None;
        }
        if let Some(available) = device.papers.iter().find(|p| p.matches(&paper)) {
            return Some(available.clone());
        }
        self.presets.warn(lang.pick(
            "预设的纸张不可用，请核对当前纸张。",
            "Preset paper unavailable. Check the current paper.",
        ));
        None
    }

    /// Returns true when a new preview and driver settings are needed.
    pub fn preset_action(&mut self, action: Action, lang: Language) -> bool {
        if self.busy() {
            return false;
        }
        let can_save = self.can_save_preset();
        let editor = &mut self.presets;
        match action {
            Action::Select(name) => {
                let Some(preset) = editor.collection.get(&name).cloned() else {
                    return false;
                };
                editor.close();
                editor.warning = None;
                editor.active = Some(name);
                if let Some(paper) = &preset.paper
                    && let Some(standard) = PaperChoice::standard().find(|p| p.matches(paper))
                {
                    self.offline_paper = standard;
                }
                editor.pending_paper = preset.paper;
                if let Some(printer) = preset.printer {
                    if self
                        .printers
                        .as_ref()
                        .and_then(|p| p.as_ref().ok())
                        .is_none_or(|devices| devices.iter().any(|d| d.name == printer))
                    {
                        self.selected = printer;
                    } else {
                        editor.printer_missing(lang);
                        self.selected.clear();
                        self.device = None;
                        self.device_revision = self.device_revision.wrapping_add(1);
                    }
                }
                self.layout = Layout {
                    first_sheet: self.layout.first_sheet,
                    last_sheet: self.layout.last_sheet,
                    ..preset.layout
                };
                self.custom_grid = !matches!(
                    (self.layout.columns, self.layout.rows),
                    (2, 1) | (2, 2) | (3, 2) | (3, 3) | (4, 4)
                );
                self.appearance = preset.appearance;
                self.orientation = preset.orientation;
                self.duplex = preset.duplex;
                self.copies = preset.copies;
                self.reverse = preset.reverse;
                self.collate = preset.collate;
                self.side = 0;
                self.invalid.clear();
                self.error = None;
                return true;
            }
            Action::Reset => {
                self.offline_paper = PaperChoice::standard().next().unwrap();
                self.layout = Layout::default();
                self.appearance = Appearance::default();
                self.orientation = Orientation::Auto;
                self.duplex = Duplex::Simplex;
                self.copies = 1;
                self.reverse = false;
                self.collate = true;
                self.side = 0;
                self.invalid.clear();
                self.custom_grid = false;
                self.error = None;
                editor.close();
                editor.warning = None;
                editor.active = None;
                editor.pending_paper = None;
                return true;
            }
            Action::Edit => {
                editor.editing = true;
                editor.deleting = false;
                editor.draft = editor.active.clone().unwrap_or_default();
                editor.make_default = editor.collection.default.as_ref() == Some(&editor.draft);
            }
            Action::Name(name) => {
                let previous = editor.draft.trim();
                let next = name.trim();
                if previous != next
                    && (editor.collection.get(previous).is_some()
                        || editor.collection.get(next).is_some())
                {
                    editor.make_default = editor.collection.default.as_deref() == Some(next);
                }
                editor.draft = name.chars().filter(|c| !c.is_control()).take(64).collect();
                editor.deleting = false;
            }
            Action::MakeDefault(value) => editor.make_default = value,
            Action::Save if editor.editing && !editor.deleting && can_save => {
                let name = editor.draft.trim().to_owned();
                let default = editor.make_default;
                let preset = self.current_preset(name.clone());
                let editor = &mut self.presets;
                match editor.collection.edit(|list| list.upsert(preset, default)) {
                    Ok(()) => {
                        editor.close();
                        editor.active = Some(name);
                        editor.warning = None;
                    }
                    Err(error) => {
                        editor.warning = Some(format!(
                            "{} {error}",
                            lang.pick("保存预设失败。", "Could not save preset.")
                        ))
                    }
                }
            }
            Action::Delete
                if editor.editing && editor.collection.get(editor.draft.trim()).is_some() =>
            {
                editor.deleting = true;
            }
            Action::ConfirmDelete if editor.deleting => {
                let name = editor.draft.trim().to_owned();
                match editor.collection.edit(|list| list.remove(&name)) {
                    Ok(()) => {
                        if editor.active.as_ref() == Some(&name) {
                            editor.active = None;
                        }
                        editor.close();
                        editor.warning = None;
                    }
                    Err(error) => {
                        editor.warning = Some(format!(
                            "{} {error}",
                            lang.pick("删除预设失败。", "Could not delete preset.")
                        ))
                    }
                }
            }
            Action::Cancel => editor.close(),
            _ => {}
        }
        false
    }
}

fn message(action: Action) -> AppMessage {
    event(Message::Preset(action))
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct Choice {
    name: String,
    caption: String,
}

impl std::fmt::Display for Choice {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str(&self.caption)
    }
}

pub(super) fn view<'a>(
    state: &'a State,
    p: theme::Palette,
    lang: Language,
) -> Element<'a, AppMessage> {
    let editor = &state.presets;
    let enabled = !state.busy();
    let action = move |label: &'static str, command: Action, allowed: bool| {
        button(text(label).size(theme::TEXT_CHROME))
            .padding([5, 7])
            .on_press_maybe((enabled && allowed).then_some(message(command)))
            .style(move |_, status| theme::ghost_button(p, status, false))
    };
    let mut panel = Column::new().width(Fill).spacing(8);
    if editor.deleting {
        let question = match lang {
            Language::Zh => format!("删除预设“{}”？", editor.draft.trim()),
            Language::En => format!("Delete preset “{}”?", editor.draft.trim()),
        };
        panel = panel.push(
            row![
                text(question)
                    .color(p.danger)
                    .size(theme::TEXT_CHROME)
                    .width(Fill),
                action(lang.pick("取消", "Cancel"), Action::Cancel, true),
                action(lang.pick("确认删除", "Delete"), Action::ConfirmDelete, true),
            ]
            .align_y(Center)
            .spacing(4),
        );
    } else if editor.editing {
        let existing = editor.collection.get(editor.draft.trim()).is_some();
        let label = if existing {
            lang.pick("更新预设", "Update")
        } else {
            lang.pick("保存预设", "Save")
        };
        let mut buttons = row![
            checkbox(editor.make_default)
                .label(lang.pick("设为默认预设", "Use by default"))
                .size(16)
                .text_size(theme::TEXT_CHROME)
                .spacing(6)
                .on_toggle(|value| message(Action::MakeDefault(value))),
            space().width(Fill),
        ]
        .align_y(Center)
        .spacing(3);
        if existing {
            buttons = buttons.push(action(lang.pick("删除", "Delete"), Action::Delete, true));
        }
        let input = text_input(
            lang.pick("预设名称，例如「双面讲义」", "Preset name, e.g. Handouts"),
            &editor.draft,
        )
        .id(NAME_FIELD)
        .on_input_maybe(enabled.then_some(|name| message(Action::Name(name))))
        .on_submit(message(Action::Save))
        .size(theme::TEXT_CHROME)
        .padding([7, 9])
        .style(move |_, status| theme::input(p, status));
        panel = panel.push(input).push(
            buttons
                .push(action(lang.pick("取消", "Cancel"), Action::Cancel, true))
                .push(action(label, Action::Save, state.can_save_preset())),
        );
        panel = panel.push(note(
            if state.device_pending() {
                lang.pick(
                    "读取打印机和纸张后即可保存。",
                    "Waiting for the printer and paper settings…",
                )
            } else {
                lang.pick(
                    "保留打印设置，不保存本次页码和纸张范围。",
                    "Page and sheet ranges stay with this document.",
                )
            },
            p,
        ));
    } else {
        let mut bar = row![
            text(lang.pick("预设", "Preset"))
                .size(theme::TEXT_CHROME)
                .color(p.muted),
        ]
        .spacing(6)
        .align_y(Center);
        if editor.collection.entries.is_empty() {
            bar = bar.push(
                text(lang.pick("当前设置", "Current settings"))
                    .size(theme::TEXT_CHROME)
                    .color(p.text)
                    .width(Fill),
            );
        } else {
            let names = editor
                .collection
                .entries
                .iter()
                .map(|entry| {
                    let mut caption = entry.name.clone();
                    if editor.collection.default.as_ref() == Some(&entry.name) {
                        caption.push_str(lang.pick("（默认）", " (default)"));
                    }
                    if editor.active.as_ref() == Some(&entry.name)
                        && !state.device_pending()
                        && state.current_preset(entry.name.clone()) != *entry
                    {
                        caption.push_str(lang.pick(" · 已修改", " · modified"));
                    }
                    Choice {
                        name: entry.name.clone(),
                        caption,
                    }
                })
                .collect::<Vec<_>>();
            let selected = names
                .iter()
                .find(|entry| editor.active.as_ref() == Some(&entry.name))
                .cloned();
            let picker = pick_list(names, selected, |choice| {
                message(Action::Select(choice.name))
            })
            .placeholder(lang.pick("选择打印预设", "Choose a preset"))
            .width(Fill)
            .text_size(theme::TEXT_CHROME)
            .padding([6, 9])
            .style(move |_, _| pick_list::Style {
                text_color: p.text,
                placeholder_color: p.muted,
                handle_color: p.muted,
                background: p.raised.into(),
                border: iced::border::rounded(p.radii().control)
                    .width(1)
                    .color(p.border),
            });
            bar = bar
                .push(picker)
                .push(action(lang.pick("重置", "Reset"), Action::Reset, true));
        }
        panel = panel.push(bar.push(action(
            lang.pick("保存预设…", "Save preset…"),
            Action::Edit,
            true,
        )));
    }
    if let Some(warning) = &editor.warning {
        panel = panel.push(text(warning).color(p.danger).size(theme::TEXT_CHROME));
    }
    panel.into()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::engine::print::layout::Order;

    fn draft() -> State {
        State::new(1, 0, 20, 3, Default::default())
    }

    fn apply(s: &mut State, action: Action) -> bool {
        s.preset_action(action, Language::Zh)
    }

    #[test]
    fn print_presets_restore_defaults_and_keep_ranges_local_to_each_document() {
        let mut s = draft();
        s.change(Message::Range("5-17".into()));
        s.change(Message::Copies(3));
        s.change(Message::Reverse(true));
        s.change(Message::Collate(false));
        s.change(Message::Orientation(Orientation::Landscape));
        s.change(Message::Layout(Layout {
            mode: Mode::Multiple,
            columns: 4,
            rows: 2,
            order: Order::AcrossReverse,
            border: true,
            first_sheet: 2,
            last_sheet: Some(3),
            ..Default::default()
        }));
        s.change(Message::Appearance(Appearance {
            grayscale: true,
            annotations: false,
            image_dpi: Some(300),
            ..Default::default()
        }));
        apply(&mut s, Action::Edit);
        apply(&mut s, Action::Name("  8 页讲义 ".into()));
        apply(&mut s, Action::MakeDefault(true));
        apply(&mut s, Action::Save);
        assert!(
            s.presets.collection.entries.is_empty(),
            "wait for printer settings"
        );
        s.printers = Some(Ok(Vec::new()));
        apply(&mut s, Action::Save);
        let name = "8 页讲义";
        assert_eq!(s.presets.active.as_deref(), Some(name));
        assert_eq!(s.presets.collection.default.as_deref(), Some(name));
        let saved = s.presets.collection.get(name).unwrap();
        assert_eq!(
            (saved.layout.first_sheet, saved.layout.last_sheet),
            (1, None)
        );
        let mut second = draft();
        second.printers = Some(Ok(Vec::new()));
        second.install_presets(s.presets.collection.clone(), Language::Zh);
        assert_eq!(second.scope, Scope::All);
        assert!(second.range.is_empty());
        assert_eq!(second.layout, saved.layout);
        assert!(second.custom_grid);
        assert_eq!(second.appearance, s.appearance);
        assert_eq!(second.copies, 3);
        assert!(second.reverse && !second.collate);
        assert_eq!(second.orientation, Orientation::Landscape);
        second.change(Message::Range("2-10".into()));
        second.change(Message::Subset(Subset::Even));
        assert!(apply(&mut second, Action::Reset));
        assert_eq!(second.layout, Layout::default());
        assert_eq!(second.pages(), [1, 3, 5, 7, 9]);
        assert!(apply(&mut second, Action::Select(name.into())));
        assert_eq!(second.pages(), [9, 7, 5, 3, 1]);
        second.change(Message::Copies(5));
        assert_eq!(second.presets.collection.get(name).unwrap().copies, 3);
        apply(&mut second, Action::Edit);
        apply(&mut second, Action::MakeDefault(false));
        apply(&mut second, Action::Save);
        assert_eq!(second.presets.collection.entries.len(), 1);
        assert_eq!(second.presets.collection.get(name).unwrap().copies, 5);
        assert!(second.presets.collection.default.is_none());
        apply(&mut second, Action::Edit);
        apply(&mut second, Action::Delete);
        apply(&mut second, Action::Cancel);
        assert_eq!(second.presets.collection.entries.len(), 1);
        apply(&mut second, Action::Edit);
        apply(&mut second, Action::Delete);
        apply(&mut second, Action::ConfirmDelete);
        assert!(second.presets.collection.entries.is_empty());
        assert!(second.presets.active.is_none());
        assert_eq!(second.copies, 5);
    }

    #[test]
    fn print_presets_warn_when_the_printer_is_missing_and_keep_layout() {
        let mut state = draft();
        state.printers = Some(Ok(Vec::new()));
        let mut preset = state.current_preset("Poster".into());
        preset.printer = Some("Unavailable".into());
        preset.layout.mode = Mode::Poster;
        state.presets.collection.upsert(preset, false);
        assert!(apply(&mut state, Action::Select("Poster".into())));
        assert_eq!(state.layout.mode, Mode::Poster);
        assert!(state.selected.is_empty());
        assert!(state.presets.warning.is_some());
        assert!(!state.can_print());
    }

    #[test]
    fn print_presets_keep_offline_paper_on_driver_failure() {
        let mut s = draft();
        let unavailable = PrinterInfo {
            name: "Unavailable".into(),
            is_default: true,
        };
        s.printers = Some(Ok(vec![unavailable.clone()]));
        s.selected = unavailable.name;
        s.device = Some(Err("offline".into()));
        let pages = [PageSize {
            width: 72.0,
            height: 72.0,
        }; 20];
        for paper in PaperChoice::standard() {
            s.change(Message::OfflinePaper(paper.clone()));
            s.refresh(&pages, Language::En);
            assert!(s.can_save_layout() && !s.can_print());
            let key = paper.to_string();
            apply(&mut s, Action::Edit);
            apply(&mut s, Action::Name(key.clone()));
            apply(&mut s, Action::Save);
            let size = s.paper();
            apply(&mut s, Action::Reset);
            apply(&mut s, Action::Select(key.clone()));
            assert_eq!(s.paper(), size);
            let saved = s.presets.collection.get(&key).unwrap();
            assert_eq!(saved.paper.as_ref(), Some(&paper));
            assert_eq!(saved.printer, None);
        }
        assert_eq!(s.presets.collection.entries.len(), 6);
    }
}
