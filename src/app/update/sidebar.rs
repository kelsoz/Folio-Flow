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
                self.jump(navigation::Destination::Source(source));
                Task::none()
            }
            sidebar::Message::PageDrag {
                source,
                slot,
                scroll,
                clone,
                commit,
            } => {
                self.handle_sidebar_page_drag(source, slot, scroll, clone, commit);
                Task::none()
            }
            sidebar::Message::StopWheel => {
                self.sidebar.stop_scroll();
                Task::none()
            }
            sidebar::Message::Resize(resize) => {
                self.handle_sidebar_resize(resize);
                Task::none()
            }
            sidebar::Message::Wheel(delta) => {
                self.sidebar
                    .wheel_by(delta, &self.tab.order, &self.tab.viewer_order);
                Task::none()
            }
            sidebar::Message::TrackpadWheel(delta) => self.sidebar.wheel_by_trackpad(
                delta,
                &self.tab.order,
                &self.tab.viewer_order,
                super::super::native_window::current_scroll_phase(),
            ),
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
                self.handle_show_tab(tab);
                Task::none()
            }
            sidebar::Message::ToggleOutline(index) => {
                let doc = self.document().cloned();
                self.sidebar.toggle(doc.as_deref(), index);
                Task::none()
            }
            sidebar::Message::OpenOutline(index) => {
                self.sidebar.select_outline(index);
                if let Some(page) = self
                    .document()
                    .and_then(|doc| doc.outline.get(index))
                    .and_then(|item| item.page)
                {
                    self.jump(navigation::Destination::LoadedSlot { page, top: None });
                }
                Task::none()
            }
        }
    }
}
