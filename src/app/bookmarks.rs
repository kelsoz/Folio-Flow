//! Per-document bookmark edits. Nothing touches PDF bytes until a save job.

use super::{App, Message, ViewMode, navigation};
use crate::engine::{BookmarkEdit, OutlineItem};
use crate::ui::{order::PageOrder, sidebar};
use iced::Task;

/// Engine IDs use the lower half; new bookmarks get never-reused IDs for this
/// document session (including after undo), preserving identity during reorders.
const FIRST_NEW_ID: u64 = 1 << 63;

pub(crate) struct Rename {
    pub(crate) id: u64,
    pub(crate) value: String,
}

#[derive(Default)]
pub(crate) struct BookmarkSession {
    edits: Vec<BookmarkEdit>,
    redo: Vec<BookmarkEdit>,
    projected: Option<Vec<OutlineItem>>,
    next_id: u64,
    pub(crate) selected: Option<u64>,
    pub(crate) renaming: Option<Rename>,
}

impl BookmarkSession {
    pub(crate) const FIELD: &'static str = "bookmark-name";
    pub(crate) fn items<'a>(&'a self, original: &'a [OutlineItem]) -> &'a [OutlineItem] {
        self.projected.as_deref().unwrap_or(original)
    }

    pub(super) fn snapshot(&self) -> Vec<BookmarkEdit> {
        self.edits.clone()
    }

    pub(super) fn dirty(&self) -> bool {
        !self.edits.is_empty()
    }

    pub(super) fn can_redo(&self) -> bool {
        !self.redo.is_empty()
    }

    pub(super) fn clear_redo(&mut self) {
        self.redo.clear();
    }

    fn allocate_id(&mut self) -> u64 {
        let id = FIRST_NEW_ID + self.next_id;
        self.next_id += 1;
        id
    }

    fn push(&mut self, operation: BookmarkEdit) {
        self.edits.push(operation);
        self.redo.clear();
    }

    pub(super) fn undo(&mut self) -> bool {
        if let Some(edit) = self.edits.pop() {
            self.redo.push(edit);
            true
        } else {
            false
        }
    }

    pub(super) fn redo(&mut self) -> bool {
        if let Some(edit) = self.redo.pop() {
            self.edits.push(edit);
            true
        } else {
            false
        }
    }

    fn rebuild(&mut self, original: &[OutlineItem], order: &PageOrder) {
        self.projected = if self.edits.is_empty() {
            None
        } else {
            let mut items = original.to_vec();
            for operation in &self.edits {
                match operation {
                    BookmarkEdit::Rename { id, title } => {
                        if let Some(item) = items.iter_mut().find(|item| item.id == *id) {
                            item.title = title.clone();
                        }
                    }
                    BookmarkEdit::Delete { id } => {
                        if let Some(index) = items.iter().position(|item| item.id == *id) {
                            let depth = items.remove(index).depth;
                            // Remove only this entry. Keep its children and
                            // promote them one level, preserving hierarchy.
                            for child in items
                                .iter_mut()
                                .skip(index)
                                .take_while(|child| child.depth > depth)
                            {
                                child.depth -= 1;
                            }
                        }
                    }
                    BookmarkEdit::Add {
                        id,
                        title,
                        source_page,
                    } => {
                        items.push(OutlineItem {
                            id: *id,
                            title: title.clone(),
                            depth: 0,
                            page: order.slot_of(*source_page),
                        });
                    }
                }
            }
            if order.as_sources().windows(2).any(|pair| pair[0] > pair[1]) {
                crate::engine::sort_outline_by_page(&mut items);
            }
            Some(items)
        };
        if self
            .selected
            .is_some_and(|id| !self.items(original).iter().any(|item| item.id == id))
        {
            self.selected = None;
        }
        if self
            .renaming
            .as_ref()
            .is_some_and(|rename| !self.items(original).iter().any(|item| item.id == rename.id))
        {
            self.renaming = None;
        }
    }
}

impl App {
    /// The raw document outline is kept immutable. The editable projection is
    /// allocated only while this individual tab has bookmark edits.
    pub(super) fn refresh_bookmarks(&mut self) {
        let tab = &mut *self.tab;
        let Some(doc) = tab.viewer.document().cloned() else {
            return;
        };
        tab.bookmarks.rebuild(&doc.outline, &tab.viewer_order);
        let items = tab.bookmarks.items(&doc.outline);
        let selected = tab
            .bookmarks
            .selected
            .and_then(|id| items.iter().position(|item| item.id == id));
        self.sidebar.refresh_outline(items, selected);
    }

    pub(crate) fn bookmarks_editable(&self) -> bool {
        self.document().is_some()
            && self.tab.opening.is_none()
            && !self.document_busy()
            && self.tab.view_mode == ViewMode::Reader
            && !self.presenting()
            && !self.immersive
            && self.sidebar.open
            && self.sidebar.tab == sidebar::Tab::Outline
    }

    pub(super) fn push_bookmark_edit(&mut self, operation: BookmarkEdit) {
        self.tab.bookmarks.push(operation);
        self.tab.undo_timeline.push(super::UndoEntry::Bookmark);
        self.tab.redo_timeline.clear();
        self.tab.edits.clear_redo();
        self.tab.annotation.clear_redo();
        self.refresh_bookmarks();
        self.sync_active_tab_slot();
    }

    pub(super) fn add_bookmark(&mut self) -> Task<Message> {
        if !self.bookmarks_editable() {
            return Task::none();
        }
        self.commit_bookmark_rename();
        let page = self.current_page();
        let Some(&source_page) = self.tab.viewer_order.as_sources().get(page as usize) else {
            return Task::none();
        };
        let id = self.tab.bookmarks.allocate_id();
        let title = match self.language {
            crate::i18n::Language::Zh => format!("第 {} 页", page + 1),
            crate::i18n::Language::En => format!("Page {}", page + 1),
        };
        self.tab.bookmarks.selected = Some(id);
        self.push_bookmark_edit(BookmarkEdit::Add {
            id,
            title,
            source_page,
        });
        self.reveal_selected_bookmark()
    }

    pub(super) fn delete_bookmark(&mut self) -> Task<Message> {
        if !self.bookmarks_editable() {
            return Task::none();
        }
        self.commit_bookmark_rename();
        let Some(id) = self.tab.bookmarks.selected.take() else {
            return Task::none();
        };
        if self.tab.outline().iter().any(|item| item.id == id) {
            self.push_bookmark_edit(BookmarkEdit::Delete { id });
        }
        Task::none()
    }

    pub(super) fn select_bookmark(&mut self, index: usize) -> Task<Message> {
        self.commit_bookmark_rename();
        if let Some(item) = self.tab.outline().get(index) {
            let (id, page) = (item.id, item.page);
            self.tab.bookmarks.selected = Some(id);
            self.sidebar.select_outline(index);
            if let Some(page) = page {
                self.jump(navigation::Destination::LoadedSlot { page, top: None });
            }
            // An explicit bookmark click leaves an unrelated input field.
            iced::widget::operation::focus(iced::widget::Id::new("document"))
        } else {
            Task::none()
        }
    }

    pub(super) fn begin_bookmark_rename(&mut self, id: u64) -> Task<Message> {
        if !self.bookmarks_editable() {
            return Task::none();
        }
        self.commit_bookmark_rename();
        let Some(item) = self.tab.outline().iter().find(|item| item.id == id) else {
            return Task::none();
        };
        let value = item.title.clone();
        self.tab.bookmarks.selected = Some(id);
        self.tab.bookmarks.renaming = Some(Rename { id, value });
        let reveal = self.reveal_selected_bookmark();
        Task::batch([
            reveal,
            iced::widget::operation::focus(BookmarkSession::FIELD),
            iced::widget::operation::select_all(BookmarkSession::FIELD),
        ])
    }

    fn reveal_selected_bookmark(&mut self) -> Task<Message> {
        let Some(id) = self.tab.bookmarks.selected else {
            return Task::none();
        };
        let items = self.tab.outline();
        let Some(index) = items.iter().position(|item| item.id == id) else {
            return Task::none();
        };
        self.sidebar.reveal_outline(items, index)
    }

    pub(super) fn commit_bookmark_rename(&mut self) {
        let Some(rename) = self.tab.bookmarks.renaming.take() else {
            return;
        };
        let title = rename.value.trim();
        if !title.is_empty()
            && self
                .tab
                .outline()
                .iter()
                .any(|item| item.id == rename.id && item.title != title)
        {
            self.push_bookmark_edit(BookmarkEdit::Rename {
                id: rename.id,
                title: title.to_owned(),
            });
        }
    }

    pub(super) fn cancel_bookmark_rename(&mut self) -> bool {
        self.tab.bookmarks.renaming.take().is_some()
    }
}
