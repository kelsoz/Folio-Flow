//! Crop-session events.

use iced::Task;

use super::super::Message;
use crate::ui::crop;

impl super::super::App {
    pub(super) fn handle_crop(&mut self, message: crop::Message) -> Task<Message> {
        match message {
            crop::Message::Toggle => {
                self.handle_crop_toggle();
                Task::none()
            }
            crop::Message::Update(rect) => {
                if let Some(session) = &mut self.tab.crop {
                    session.rect = rect;
                }
                Task::none()
            }
            crop::Message::Scope(scope) => {
                if let Some(session) = &mut self.tab.crop {
                    session.scope = scope;
                }
                Task::none()
            }
            crop::Message::Reset => {
                self.handle_crop_reset();
                Task::none()
            }
            crop::Message::Apply => {
                self.handle_crop_apply();
                Task::none()
            }
            crop::Message::Cancel => {
                self.tab.crop = None;
                Task::none()
            }
            crop::Message::Split(axis) => {
                if let Some(session) = &mut self.tab.crop {
                    session.split = (session.split != Some(axis)).then_some(axis);
                }
                Task::none()
            }
            crop::Message::PlaceSplit { axis, at } => {
                self.place_page_split(axis, at);
                Task::none()
            }
        }
    }

    fn place_page_split(&mut self, axis: crop::SplitAxis, at: f32) {
        let Some((first_visual, second_visual)) = axis.halves(at) else {
            return;
        };
        let Some(session) = self.tab.crop.clone() else {
            return;
        };
        let Some(doc) = self.document().cloned() else {
            return;
        };
        if self.tab.opening.is_some() || self.document_busy() {
            return;
        }
        let page_count = self.tab.viewer.page_count();
        if session.page >= page_count {
            return;
        }
        let source = self.tab.edits.current().order.source_at(session.page);
        let turns = self.tab.edits.current().rotation_of(source);
        let existing = self
            .tab
            .edits
            .current()
            .crop_of(source)
            .unwrap_or(crate::engine::NormalizedCrop::FULL);
        let first = existing.compose(first_visual.unrotate(turns));
        let second = existing.compose(second_visual.unrotate(turns));
        if !first.is_valid() || !second.is_valid() {
            return;
        }
        let slot = (session.page + 1).min(self.tab.edits.current().order.as_sources().len() as u32);
        let request = self.tab.engine.split_page(
            crate::engine::EditRequest {
                doc: doc.id,
                sources: self.tab.edits.current().order.as_sources().to_vec(),
                rotations: self.tab.edits.current().rotations().collect(),
                crops: self.tab.edits.current().crops().collect(),
            },
            source,
            slot,
            first,
            second,
        );
        self.tab.crop = None;
        self.tab.pending_edit = Some(super::super::PendingEdit {
            request,
            doc: doc.id,
            imported: true,
            previous: self.tab.edits.clone(),
            animation: None,
            focus: None,
            selection: Vec::new(),
            split: Some(crate::app::types::PendingSplit {
                source,
                turns,
                first,
                second,
            }),
        });
        self.toast = Some(super::super::Toast {
            text: self
                .language
                .pick("正在分成两页…", "Splitting into two pages…")
                .into(),
            tone: super::super::Tone::Info,
            expires: None,
            progress: None,
            action: None,
        });
    }
}
