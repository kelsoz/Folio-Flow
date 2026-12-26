//! Park decoded images losslessly after reading settles. Nothing here runs
//! in PDFium, on first paint or when requesting the next row of tiles.
use super::Viewer;
use iced::advanced::image::{Handle, Id};
use iced_winit::graphics::image::pack_rgba;
use std::collections::{HashMap, HashSet};
use std::hash::{Hash, Hasher};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

const IDLE: Duration = Duration::from_millis(750);
const BATCH: usize = 32 * 1024 * 1024;
const MIN_IMAGE: usize = 16 * 1024;

pub(super) fn bytes(handle: &Handle) -> usize {
    match handle {
        Handle::Rgba { pixels, .. } | Handle::Bytes(_, pixels) => pixels.len(),
        Handle::Path(..) => 0,
    }
}

// The subscription holds a cheap copy of this clock. Filter ticks on the
// executor: even an empty update can queue another presentation during a
// fast scroll. Its identity stays fixed while the deadline moves.
#[derive(Clone)]
struct Activity(Arc<Mutex<Instant>>);

impl Hash for Activity {
    fn hash<H: Hasher>(&self, state: &mut H) {
        Arc::as_ptr(&self.0).hash(state);
    }
}

impl Activity {
    fn ready(&self, now: Instant) -> bool {
        now.saturating_duration_since(*self.0.lock().unwrap()) >= IDLE
    }
}

#[derive(Default)]
pub(super) struct Compaction {
    changed: Option<Activity>,
    tried: HashSet<Id>,
}

impl Compaction {
    pub(super) fn postpone(&mut self) {
        if let Some(clock) = &self.changed {
            *clock.0.lock().unwrap() = Instant::now();
        }
    }

    pub(super) fn changed(&mut self, size: usize) {
        if size >= MIN_IMAGE {
            if self.changed.is_none() {
                self.changed = Some(Activity(Arc::new(Mutex::new(Instant::now()))));
            } else {
                self.postpone();
            }
        }
    }
}

#[derive(Clone, Debug, Default)]
pub struct PackedImages(HashMap<Id, Handle>);

impl PackedImages {
    pub(crate) fn pack(handles: Vec<Handle>) -> Self {
        let mut scratch = Vec::new();
        let mut packed = HashMap::new();
        for handle in handles {
            if let Some(smaller) = pack_rgba(&handle, &mut scratch) {
                packed.insert(handle.id(), smaller);
            }
        }
        Self(packed)
    }
}

impl Viewer {
    pub(crate) fn postpone_compaction(&mut self) {
        self.compaction.postpone();
    }

    pub(crate) fn retry_compaction(&mut self) {
        self.compaction.tried.clear();
        self.compaction.changed(MIN_IMAGE);
    }

    #[cfg(test)]
    pub(crate) fn compaction_pending(&self) -> bool {
        self.compaction.changed.is_some()
    }

    pub(crate) fn idle_cache_timer(&self) -> Option<iced::Subscription<Instant>> {
        let clock = self.compaction.changed.clone()?;
        Some(
            iced::time::every(Duration::from_millis(400))
                .with(clock)
                .filter_map(|(clock, now)| clock.ready(now).then_some(now)),
        )
    }

    /// Snapshot cheap shared handles only, never their pixels. Bound how
    /// much data a job can retain if a reader closes or changes documents.
    pub(crate) fn compact_batch(&mut self, now: Instant) -> Vec<Handle> {
        let mut batch = Vec::new();
        let Some(last) = &self.compaction.changed else {
            return batch;
        };
        if !last.ready(now) {
            return batch;
        }
        let mut more = false;
        let tried = std::mem::take(&mut self.compaction.tried);
        let mut remaining = BATCH;
        for handle in self
            .tiles
            .iter()
            .map(|(_, tile)| &tile.handle)
            .chain(self.thumbnails.iter().map(|(_, handle)| handle))
            .chain(self.original_thumbnails.iter().map(|(_, handle)| handle))
        {
            if !matches!(handle, Handle::Rgba { .. })
                || !(MIN_IMAGE..=4 * 1024 * 1024).contains(&bytes(handle))
            {
                continue;
            }
            // Avoid re-encoding a photo that did not shrink on the previous pass.
            if !tried.contains(&handle.id()) {
                if bytes(handle) > remaining {
                    more = true;
                    continue;
                }
                remaining -= bytes(handle);
                batch.push(handle.clone());
            }
            self.compaction.tried.insert(handle.id());
        }
        if !more {
            self.compaction.changed = None;
        }
        batch
    }

    /// A tab, page number or tile position can have been reused while a
    /// job ran. Only the exact original image id may accept its result.
    pub(crate) fn apply_packed(&mut self, mut result: PackedImages) {
        for handle in self
            .tiles
            .iter_mut()
            .map(|(_, tile)| &mut tile.handle)
            .chain(self.thumbnails.iter_mut().map(|(_, handle)| handle))
            .chain(
                self.original_thumbnails
                    .iter_mut()
                    .map(|(_, handle)| handle),
            )
        {
            if let Some(packed) = result.0.remove(&handle.id()) {
                *handle = packed;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn timer_observes_scroll_activity_without_notifying_the_window() {
        let mut cache = Compaction::default();
        cache.changed(MIN_IMAGE);
        let clock = cache.changed.clone().unwrap();
        let now = Instant::now();
        *clock.0.lock().unwrap() = now - IDLE;
        assert!(clock.ready(now));
        cache.postpone();
        assert!(!clock.ready(Instant::now()));
        assert!(clock.ready(Instant::now() + IDLE));
    }
}
