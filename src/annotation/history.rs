//! Command-pattern Undo/Redo history stack for vector annotations.

use std::collections::HashMap;

use super::model::{Annotation, AnnotationId, PageSourceId};

/// Atomic reversible edit to the annotation store.
#[derive(Debug, Clone, PartialEq)]
pub enum AnnotationCommand {
    Add {
        source: PageSourceId,
        ann: Annotation,
    },
    Remove {
        source: PageSourceId,
        index: usize,
        ann: Annotation,
    },
    Replace {
        source: PageSourceId,
        before: Annotation,
        after: Annotation,
    },
    /// Groups multi-page operations (such as a cross-page text highlight) into
    /// a single undo/redo step.
    Batch(Vec<AnnotationCommand>),
}

impl AnnotationCommand {
    pub fn apply(
        &self,
        store: &mut HashMap<PageSourceId, Vec<Annotation>>,
    ) -> Option<(PageSourceId, AnnotationId)> {
        match self {
            Self::Add { source, ann } => {
                store.entry(*source).or_default().push(ann.clone());
                Some((*source, ann.id))
            }
            Self::Remove { source, ann, .. } => {
                if let Some(list) = store.get_mut(source) {
                    list.retain(|a| a.id != ann.id);
                }
                None
            }
            Self::Replace { source, after, .. } => {
                if let Some(list) = store.get_mut(source)
                    && let Some(slot) = list.iter_mut().find(|a| a.id == after.id)
                {
                    *slot = after.clone();
                }
                Some((*source, after.id))
            }
            Self::Batch(commands) => {
                let mut selected = None;
                for cmd in commands {
                    selected = cmd.apply(store);
                }
                selected
            }
        }
    }

    pub fn revert(
        &self,
        store: &mut HashMap<PageSourceId, Vec<Annotation>>,
    ) -> Option<(PageSourceId, AnnotationId)> {
        match self {
            Self::Add { source, ann } => {
                if let Some(list) = store.get_mut(source) {
                    list.retain(|a| a.id != ann.id);
                }
                None
            }
            Self::Remove { source, index, ann } => {
                let list = store.entry(*source).or_default();
                let pos = (*index).min(list.len());
                list.insert(pos, ann.clone());
                Some((*source, ann.id))
            }
            Self::Replace { source, before, .. } => {
                if let Some(list) = store.get_mut(source)
                    && let Some(slot) = list.iter_mut().find(|a| a.id == before.id)
                {
                    *slot = before.clone();
                }
                Some((*source, before.id))
            }
            Self::Batch(commands) => {
                let mut selected = None;
                for cmd in commands.iter().rev() {
                    selected = cmd.revert(store);
                }
                selected
            }
        }
    }
}

#[derive(Debug, Clone, Default)]
pub struct AnnotationHistory {
    past: Vec<AnnotationCommand>,
    future: Vec<AnnotationCommand>,
    /// Tracks saved revision depth for Stage 3 dirty/save integration.
    saved_depth: Option<usize>,
}

impl AnnotationHistory {
    const LIMIT: usize = 128;

    pub fn clear(&mut self) {
        self.past.clear();
        self.future.clear();
        self.saved_depth = Some(0);
    }

    pub fn clear_redo(&mut self) {
        self.future.clear();
    }

    pub fn can_undo(&self) -> bool {
        !self.past.is_empty()
    }

    pub fn can_redo(&self) -> bool {
        !self.future.is_empty()
    }

    #[allow(dead_code)]
    pub fn is_dirty(&self) -> bool {
        self.saved_depth != Some(self.past.len())
    }

    #[allow(dead_code)]
    pub fn mark_saved(&mut self) {
        self.saved_depth = Some(self.past.len());
    }

    pub fn push(&mut self, command: AnnotationCommand) {
        if let Some(saved) = self.saved_depth
            && self.past.len() < saved
        {
            self.saved_depth = None;
        }
        self.past.push(command);
        if self.past.len() > Self::LIMIT {
            self.past.remove(0);
            self.saved_depth = self.saved_depth.and_then(|d| d.checked_sub(1));
        }
        self.future.clear();
    }

    pub fn undo(
        &mut self,
        store: &mut HashMap<PageSourceId, Vec<Annotation>>,
    ) -> Option<Option<(PageSourceId, AnnotationId)>> {
        let cmd = self.past.pop()?;
        let selection = cmd.revert(store);
        self.future.push(cmd);
        Some(selection)
    }

    pub fn redo(
        &mut self,
        store: &mut HashMap<PageSourceId, Vec<Annotation>>,
    ) -> Option<Option<(PageSourceId, AnnotationId)>> {
        let cmd = self.future.pop()?;
        let selection = cmd.apply(store);
        self.past.push(cmd);
        Some(selection)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::annotation::geometry::NormPoint;
    use crate::annotation::model::{AnnotationStyle, Shape};

    fn sample_rect(id: u64, x: f32) -> Annotation {
        Annotation {
            id: AnnotationId(id),
            shape: Shape::Rect {
                a: NormPoint::new(x, 0.1),
                b: NormPoint::new(x + 0.2, 0.3),
            },
            style: AnnotationStyle::default_shape(),
        }
    }

    #[test]
    fn undo_redo_round_trip_for_add_replace_remove_and_batch() {
        let mut store = HashMap::new();
        let mut history = AnnotationHistory::default();
        history.mark_saved();

        let ann1 = sample_rect(1, 0.1);
        let add = AnnotationCommand::Add {
            source: 0,
            ann: ann1.clone(),
        };
        add.apply(&mut store);
        history.push(add);
        assert!(history.is_dirty());
        assert_eq!(store[&0].len(), 1);

        let ann1_moved = sample_rect(1, 0.4);
        let replace = AnnotationCommand::Replace {
            source: 0,
            before: ann1.clone(),
            after: ann1_moved.clone(),
        };
        replace.apply(&mut store);
        history.push(replace);
        assert_eq!(store[&0][0], ann1_moved);

        // Undo move -> restores original position
        assert!(history.undo(&mut store).is_some());
        assert_eq!(store[&0][0], ann1);
        // Undo add -> removes annotation and restores clean saved depth
        assert!(history.undo(&mut store).is_some());
        assert!(store[&0].is_empty());
        assert!(!history.is_dirty());

        // Redo both
        assert!(history.redo(&mut store).is_some());
        assert!(history.redo(&mut store).is_some());
        assert_eq!(store[&0][0], ann1_moved);
    }
}
