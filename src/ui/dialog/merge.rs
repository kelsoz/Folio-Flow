//! Choose open PDF tabs and their order in the new document.
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use iced::widget::{
    Column, button, checkbox, column, container, row, scrollable, space, text, tooltip,
};
use iced::{Center, Element, Fill, Size};

use super::{App, AppMessage, Language, note, rule, secondary_button, theme};
use crate::app::tabs::TabId;
use crate::ui::{icon::Icon, tactile, tip};

#[derive(Debug, Clone)]
pub enum Message {
    Toggle(TabId),
    All(bool),
    Move(TabId, i32),
    Combine,
    Progress(u64, usize),
    Finished(
        u64,
        crate::app::Once<Result<crate::engine::merge::Merged, String>>,
    ),
}

pub fn event(message: Message) -> AppMessage {
    AppMessage::Dialog(super::Message::Merge(message))
}

pub struct Entry {
    pub id: TabId,
    pub path: PathBuf,
    pub untitled: bool,
    pub pages: Option<u32>,
    pub dirty: bool,
    pub selected: bool,
}

#[derive(Default)]
pub struct State {
    pub entries: Vec<Entry>,
    pub cancel: Option<Arc<AtomicBool>>,
    pub done: usize,
    pub error: Option<String>,
}

impl State {
    pub fn selected(&self) -> impl Iterator<Item = &Entry> {
        self.entries.iter().filter(|e| e.selected)
    }

    pub fn busy(&self) -> bool {
        self.cancel.is_some()
    }

    pub fn change(&mut self, message: Message) {
        if self.busy() {
            return;
        }
        self.error = None;
        match message {
            Message::Toggle(id) => {
                if let Some(entry) = self.entries.iter_mut().find(|entry| entry.id == id) {
                    entry.selected = !entry.selected;
                }
            }
            Message::All(selected) => {
                for entry in &mut self.entries {
                    entry.selected = selected;
                }
            }
            Message::Move(id, delta) => {
                if let Some(from) = self.entries.iter().position(|entry| entry.id == id)
                    && let Some(to) = from.checked_add_signed(delta as isize)
                    && to < self.entries.len()
                {
                    self.entries.swap(from, to);
                }
            }
            _ => {}
        }
    }
}

pub(super) fn view<'a>(
    app: &'a App,
    mut content: Column<'a, AppMessage>,
    size: Size,
) -> Column<'a, AppMessage> {
    let Some(state) = app.dialog.as_ref().and_then(|d| d.merge.as_ref()) else {
        return content;
    };
    let lang = app.language;
    let p = app.palette;
    let enabled = !state.busy();
    let selected = state.selected().count();
    let pages: Option<u64> = state
        .selected()
        .map(|entry| entry.pages.map(u64::from))
        .sum();
    let all = selected == state.entries.len();
    let summary = match (lang, pages) {
        (Language::Zh, Some(total)) => format!("已选 {selected} 个文档 · 共 {total} 页"),
        (Language::En, Some(total)) => format!("{selected} documents selected · {total} pages"),
        (Language::Zh, None) => format!("已选 {selected} 个文档"),
        (Language::En, None) => format!("{selected} documents selected"),
    };
    content = content.push(
        row![
            text(summary)
                .font(crate::ui::strong())
                .size(theme::TEXT_CHROME)
                .color(p.text),
            space().width(Fill),
            button(
                text(if all {
                    lang.pick("取消全选", "Deselect all")
                } else {
                    lang.pick("全选", "Select all")
                })
                .size(theme::TEXT_CHROME)
            )
            .on_press_maybe(enabled.then_some(event(Message::All(!all))))
            .style(move |_, status| theme::ghost_button(p, status, false)),
        ]
        .align_y(Center),
    );
    let mut list = Column::new().spacing(4).width(Fill);
    let mut order = 0;
    for (idx, entry) in state.entries.iter().enumerate() {
        let id = entry.id;
        let name = entry
            .path
            .file_name()
            .unwrap_or_default()
            .to_string_lossy()
            .into_owned();
        let directory = if entry.untitled {
            lang.pick("尚未保存", "Unsaved").to_owned()
        } else {
            entry
                .path
                .parent()
                .unwrap_or(&entry.path)
                .to_string_lossy()
                .into_owned()
        };
        let meta = match (lang, entry.pages) {
            (Language::Zh, Some(n)) => format!("{n} 页"),
            (Language::En, Some(n)) => format!("{n} pages"),
            (_, None) => lang.pick("未载入", "On disk").to_string(),
        };
        let ordinal = if entry.selected {
            order += 1;
            order.to_string()
        } else {
            String::new()
        };
        let move_btn = |icon: Icon, label: &'static str, delta, available: bool| {
            tip(
                p,
                button(icon.view(
                    15.0,
                    if available && enabled {
                        p.muted
                    } else {
                        p.faint
                    },
                ))
                .padding(6)
                .on_press_maybe((enabled && available).then_some(event(Message::Move(id, delta))))
                .style(move |_, status| theme::ghost_button(p, status, false)),
                label,
                tooltip::Position::Top,
            )
        };
        let label = column![
            text(name)
                .size(theme::TEXT_CHROME)
                .color(if entry.selected { p.text } else { p.muted })
                .wrapping(text::Wrapping::None)
                .width(Fill),
            text(directory)
                .size(11)
                .color(p.muted)
                .wrapping(text::Wrapping::None)
                .width(Fill),
        ]
        .spacing(3)
        .width(Fill)
        .clip(true);
        let file = button(
            row![
                text(ordinal)
                    .width(23)
                    .size(13)
                    .color(p.accent)
                    .align_x(Center),
                checkbox(entry.selected)
                    .size(17)
                    .on_toggle_maybe(enabled.then_some(move |_| event(Message::Toggle(id)))),
                label,
                text(if entry.dirty {
                    lang.pick("已编辑", "Edited")
                } else {
                    ""
                })
                .size(12)
                .color(p.accent),
                text(meta).size(12).color(p.muted)
            ]
            .spacing(9)
            .align_y(Center),
        )
        .width(Fill)
        .padding([9, 5])
        .on_press_maybe(enabled.then_some(event(Message::Toggle(id))))
        .style(move |_, status| theme::ghost_button(p, status, false));
        list = list.push(
            row![
                container(tip(
                    p,
                    file,
                    entry.path.display().to_string(),
                    tooltip::Position::Top
                ))
                .width(Fill),
                move_btn(Icon::ChevronUp, lang.pick("上移", "Move up"), -1, idx > 0),
                move_btn(
                    Icon::ChevronDown,
                    lang.pick("下移", "Move down"),
                    1,
                    idx + 1 < state.entries.len()
                ),
            ]
            .spacing(4)
            .align_y(Center),
        );
    }
    content = content.push(rule(p)).push(
        container(
            scrollable(container(list).padding(iced::Padding {
                right: 12.0,
                ..iced::Padding::ZERO
            }))
            .style(move |_, status| theme::scroller(p, status)),
        )
        .max_height((size.height - 345.0).clamp(130.0, 420.0)),
    );
    let status: Element<'_, AppMessage> = if let Some(error) = &state.error {
        text(error).size(theme::TEXT_CHROME).color(p.danger).into()
    } else if let Some(cancel) = &state.cancel {
        let value = if cancel.load(Ordering::Acquire) {
            lang.pick("正在取消…", "Cancelling…").into()
        } else if state.done == selected {
            lang.pick("正在生成 PDF…", "Preparing PDF…").into()
        } else {
            format!(
                "{}  {} / {selected}",
                lang.pick("正在合并", "Merging"),
                state.done,
            )
        };
        note(value, p)
    } else if selected < 2 {
        note(
            lang.pick("请至少选择两个 PDF 文档。", "Select at least two PDFs."),
            p,
        )
    } else {
        note(
            lang.pick(
                "按上方顺序合并，保留当前编辑。新 PDF 会在新标签页中打开，可稍后保存。",
                "Merge in the order shown, including edits. The new PDF opens in a new tab. Save it when ready.",
            ),
            p,
        )
    };
    content.push(status).push(
        row![
            space().width(Fill),
            secondary_button(
                p,
                lang.pick("取消", "Cancel"),
                AppMessage::Dialog(super::Message::Close)
            ),
            tactile::press_bounce(
                button(
                    text(lang.pick("合并", "Merge"))
                        .font(crate::ui::strong())
                        .size(theme::TEXT_CHROME)
                )
                .padding([8, 16])
                .on_press_maybe((enabled && selected >= 2).then_some(event(Message::Combine)))
                .style(move |_, status| {
                    if matches!(status, button::Status::Disabled) {
                        theme::ghost_button(p, status, false)
                    } else {
                        theme::primary_button(p, status)
                    }
                })
            ),
        ]
        .spacing(12)
        .align_y(Center),
    )
}
