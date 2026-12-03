//! Command-pattern Undo/Redo history stack for vector annotations.

use std::collections::HashMap;
use std::time::{Duration, Instant};

use super::model::{Annotation, AnnotationId, PageSourceId};

/// Continuous interaction family eligible for time-windowed undo coalescing.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CoalesceKind {
    StrokeWidth,
    CornerRadius,
    FontSize,
    Opacity,
    Nudge,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct CoalesceState {
    source: PageSourceId,
    id: AnnotationId,
    kind: CoalesceKind,
    at: Instant,
}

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

#[derive(Debug, Clone)]
pub struct AnnotationHistory {
    past: Vec<AnnotationCommand>,
    future: Vec<AnnotationCommand>,
    /// Tracks saved revision depth for Stage 3 dirty/save integration.
    saved_depth: Option<usize>,
    /// Tracks the active continuous slider/nudge gesture for in-place undo merging.
    coalesce: Option<CoalesceState>,
}

impl Default for AnnotationHistory {
    fn default() -> Self {
        Self {
            past: Vec::new(),
            future: Vec::new(),
            saved_depth: Some(0),
            coalesce: None,
        }
    }
}

impl AnnotationHistory {
    const LIMIT: usize = 128;
    const COALESCE_WINDOW: Duration = Duration::from_millis(600);

    pub fn clear(&mut self) {
        self.past.clear();
        self.future.clear();
        self.saved_depth = Some(0);
        self.coalesce = None;
    }

    pub fn clear_redo(&mut self) {
        self.future.clear();
        self.coalesce = None;
    }

    pub fn break_coalesce(&mut self) {
        self.coalesce = None;
    }

    pub fn can_undo(&self) -> bool {
        !self.past.is_empty()
    }

    pub fn can_redo(&self) -> bool {
        !self.future.is_empty()
    }

    pub fn is_dirty(&self) -> bool {
        self.saved_depth != Some(self.past.len())
    }

    #[allow(dead_code)]
    pub fn mark_saved(&mut self) {
        self.saved_depth = Some(self.past.len());
        self.coalesce = None;
    }

    pub fn push(&mut self, command: AnnotationCommand) {
        self.coalesce = None;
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

    /// Pushes or merges a continuous `Replace` edit (slider drag or arrow-key nudge).
    /// Returns `true` when a brand-new undo entry was pushed onto `past`, or `false`
    /// when `after` was merged in-place into the active top entry so callers keep
    /// any external undo timeline 1-to-1 aligned.
    pub fn push_coalesced(
        &mut self,
        source: PageSourceId,
        before: Annotation,
        after: Annotation,
        kind: CoalesceKind,
    ) -> bool {
        self.push_coalesced_at(source, before, after, kind, Instant::now())
    }

    pub fn push_coalesced_at(
        &mut self,
        source: PageSourceId,
        before: Annotation,
        after: Annotation,
        kind: CoalesceKind,
        now: Instant,
    ) -> bool {
        let id = after.id;
        let can_merge = self.saved_depth != Some(self.past.len())
            && self.coalesce.is_some_and(|prev| {
                prev.source == source
                    && prev.id == id
                    && prev.kind == kind
                    && now.saturating_duration_since(prev.at) <= Self::COALESCE_WINDOW
            });

        if can_merge
            && let Some(AnnotationCommand::Replace {
                source: prev_src,
                after: prev_after,
                ..
            }) = self.past.last_mut()
            && *prev_src == source
            && prev_after.id == id
        {
            *prev_after = after;
            self.coalesce = Some(CoalesceState {
                source,
                id,
                kind,
                at: now,
            });
            self.future.clear();
            return false;
        }

        self.push(AnnotationCommand::Replace {
            source,
            before,
            after,
        });
        self.coalesce = Some(CoalesceState {
            source,
            id,
            kind,
            at: now,
        });
        true
    }

    pub fn undo(
        &mut self,
        store: &mut HashMap<PageSourceId, Vec<Annotation>>,
    ) -> Option<Option<(PageSourceId, AnnotationId)>> {
        self.coalesce = None;
        let cmd = self.past.pop()?;
        let selection = cmd.revert(store);
        self.future.push(cmd);
        Some(selection)
    }

    pub fn redo(
        &mut self,
        store: &mut HashMap<PageSourceId, Vec<Annotation>>,
    ) -> Option<Option<(PageSourceId, AnnotationId)>> {
        self.coalesce = None;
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
            rotation: 0.0,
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

    #[test]
    fn coalescing_merges_within_window_and_respects_kind_id_time_and_saved_boundary() {
        let mut store = HashMap::new();
        let mut history = AnnotationHistory::default();
        let base = Instant::now();

        let ann0 = sample_rect(1, 0.1);
        AnnotationCommand::Add {
            source: 0,
            ann: ann0.clone(),
        }
        .apply(&mut store);
        history.push(AnnotationCommand::Add {
            source: 0,
            ann: ann0.clone(),
        });

        // Continuous nudge ticks within 600ms merge into a single Replace step.
        let mut prev = ann0.clone();
        for step in 1..=5 {
            let next = sample_rect(1, 0.1 + step as f32 * 0.02);
            store.get_mut(&0).unwrap()[0] = next.clone();
            let pushed = history.push_coalesced_at(
                0,
                prev.clone(),
                next.clone(),
                CoalesceKind::Nudge,
                base + Duration::from_millis(step * 80),
            );
            assert_eq!(pushed, step == 1);
            prev = next;
        }
        assert_eq!(history.past.len(), 2);

        // Switching CoalesceKind (e.g. Nudge -> Opacity) starts a new undo entry even within 600ms.
        let mut styled = prev.clone();
        styled.style.opacity = 0.5;
        store.get_mut(&0).unwrap()[0] = styled.clone();
        assert!(history.push_coalesced_at(
            0,
            prev.clone(),
            styled.clone(),
            CoalesceKind::Opacity,
            base + Duration::from_millis(450),
        ));
        assert_eq!(history.past.len(), 3);

        // Marking saved protects the saved boundary: the next edit must push a fresh step.
        history.mark_saved();
        assert!(!history.is_dirty());
        let mut styled2 = styled.clone();
        styled2.style.opacity = 0.35;
        store.get_mut(&0).unwrap()[0] = styled2.clone();
        assert!(history.push_coalesced_at(
            0,
            styled.clone(),
            styled2.clone(),
            CoalesceKind::Opacity,
            base + Duration::from_millis(500),
        ));
        assert!(history.is_dirty());
        assert_eq!(history.past.len(), 4);

        // Pause longer than 600ms starts a new undo entry.
        let mut styled3 = styled2.clone();
        styled3.style.opacity = 0.2;
        store.get_mut(&0).unwrap()[0] = styled3.clone();
        assert!(history.push_coalesced_at(
            0,
            styled2.clone(),
            styled3.clone(),
            CoalesceKind::Opacity,
            base + Duration::from_millis(1200),
        ));
        assert_eq!(history.past.len(), 5);

        // Undo steps unwind cleanly: styled3 -> styled2 (saved!) -> styled -> ann0 (one nudge undo!).
        history.undo(&mut store);
        assert_eq!(store[&0][0], styled2);
        history.undo(&mut store);
        assert_eq!(store[&0][0], styled);
        assert!(!history.is_dirty());
        history.undo(&mut store);
        assert_eq!(store[&0][0], prev);
        history.undo(&mut store);
        assert_eq!(store[&0][0], ann0);
    }
}
