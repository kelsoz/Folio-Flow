//! Sidebar events that do not change window preferences or the document shell.

use iced::Task;

use super::super::Message;
use super::super::navigation;
use crate::ui::sidebar;

impl super::super::App {
    pub(super) fn handle_sidebar(&mut self, message: sidebar::Message) -> Task<Message> {
        match message {
            sidebar::Message::PagesFrame {
                size,
                bounds,
                animating,
            } => {
                self.handle_sidebar_pages_frame(size, bounds, animating);
                Task::none()
            }
            sidebar::Message::PageClicked { source } => {
                self.sidebar.stop_scroll();
                self.jump(navigation::Destination::Source(source));
                Task::none()
            }
            sidebar::Message::PageDrag {
                source,
                slot,
                scroll,
                clone,
                commit,
            } => self.handle_sidebar_page_drag(source, slot, scroll, clone, commit),
            sidebar::Message::StopWheel => {
                self.sidebar.stop_scroll();
                Task::none()
            }
            sidebar::Message::Resize(resize) => {
                self.handle_sidebar_resize(resize);
                Task::none()
            }
            sidebar::Message::Wheel(delta) => {
                if self.hidden.scroll_inertia {
                    self.sidebar
                        .wheel_by(delta, &self.tab.order, &self.tab.viewer_order);
                    Task::none()
                } else {
                    self.sidebar.scroll_without_inertia(
                        delta,
                        &self.tab.order,
                        &self.tab.viewer_order,
                    )
                }
            }
            sidebar::Message::TrackpadWheel(delta) => {
                let phase = super::super::native_window::current_scroll_phase();
                if self.hidden.scroll_inertia {
                    self.sidebar.wheel_by_trackpad(
                        delta,
                        &self.tab.order,
                        &self.tab.viewer_order,
                        phase,
                    )
                } else if phase == crate::motion::TrackpadScrollPhase::Direct {
                    self.sidebar.scroll_without_inertia(
                        delta,
                        &self.tab.order,
                        &self.tab.viewer_order,
                    )
                } else {
                    Task::none()
                }
            }
            sidebar::Message::PagesScrolled(delta) => {
                self.sidebar
                    .scroll_by(delta, &self.tab.order, &self.tab.viewer_order);
                Task::none()
            }
            sidebar::Message::Scrolled(viewport) => {
                self.handle_sidebar_scrolled(viewport);
                Task::none()
            }
            sidebar::Message::ShowTab(tab) => {
                if self.sidebar.tab != tab {
                    self.commit_bookmark_rename();
                }
                self.handle_show_tab(tab);
                Task::none()
            }
            sidebar::Message::ToggleOutline(index) => {
                self.commit_bookmark_rename();
                self.sidebar.toggle(self.tab.outline(), index);
                Task::none()
            }
            sidebar::Message::ToggleAllOutline => {
                self.commit_bookmark_rename();
                self.sidebar.toggle_all_outline(self.tab.outline())
            }
            sidebar::Message::OpenOutline(index) => self.select_bookmark(index),
            sidebar::Message::AddBookmark => self.add_bookmark(),
            sidebar::Message::DeleteBookmark => self.delete_bookmark(),
            sidebar::Message::RenameBookmark(id) => self.begin_bookmark_rename(id),
            sidebar::Message::RenameInput(value) => {
                if let Some(rename) = &mut self.tab.bookmarks.renaming {
                    rename.value = value;
                }
                Task::none()
            }
            sidebar::Message::RenameSubmit => {
                self.commit_bookmark_rename();
                iced::widget::operation::focus(iced::widget::Id::new("document"))
            }
        }
    }
}
