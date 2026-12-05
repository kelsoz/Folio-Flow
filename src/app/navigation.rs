use crate::ui::order::PageOrder;

use super::{App, ViewMode};

const MAX_HISTORY: usize = 64;
const MIN_SAME_PAGE_DELTA: f32 = 24.0;

#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct Spot {
    pub(crate) source: u32,
    pub(crate) top: f32,
}

impl Spot {
    fn is_near(self, other: Self) -> bool {
        self.source == other.source && (self.top - other.top).abs() < MIN_SAME_PAGE_DELTA
    }
}

#[derive(Debug, Default, Clone)]
pub(crate) struct History {
    back: Vec<Spot>,
    forward: Vec<Spot>,
}

impl History {
    pub(crate) fn clear(&mut self) {
        self.back.clear();
        self.forward.clear();
    }

    pub(crate) fn record(&mut self, from: Spot) {
        if let Some(last) = self.back.last_mut()
            && last.is_near(from)
        {
            *last = from;
        } else {
            self.back.push(from);
            if self.back.len() > MAX_HISTORY {
                self.back.remove(0);
            }
        }
        self.forward.clear();
    }

    pub(crate) fn peek_back(&self, order: &PageOrder) -> Option<u32> {
        self.back
            .iter()
            .rev()
            .find_map(|spot| order.slot_of(spot.source))
    }

    pub(crate) fn peek_forward(&self, order: &PageOrder) -> Option<u32> {
        self.forward
            .iter()
            .rev()
            .find_map(|spot| order.slot_of(spot.source))
    }

    pub(crate) fn can_back(&self, order: &PageOrder) -> bool {
        self.peek_back(order).is_some()
    }

    pub(crate) fn can_forward(&self, order: &PageOrder) -> bool {
        self.peek_forward(order).is_some()
    }

    pub(crate) fn back(&mut self, current: Spot, order: &PageOrder) -> Option<(u32, f32)> {
        let index = self
            .back
            .iter()
            .rposition(|spot| order.slot_of(spot.source).is_some())?;
        let target = self.back[index];
        let slot = order.slot_of(target.source)?;
        self.back.truncate(index);
        push_bounded(&mut self.forward, current);
        Some((slot, target.top))
    }

    pub(crate) fn forward(&mut self, current: Spot, order: &PageOrder) -> Option<(u32, f32)> {
        let index = self
            .forward
            .iter()
            .rposition(|spot| order.slot_of(spot.source).is_some())?;
        let target = self.forward[index];
        let slot = order.slot_of(target.source)?;
        self.forward.truncate(index);
        push_bounded(&mut self.back, current);
        Some((slot, target.top))
    }

    /// Remaps stored source ids to their new 0-based slots right before a save
    /// resets the viewer's page order.
    pub(crate) fn remap_after_save(&mut self, old_order: &PageOrder) {
        let remap = |entries: &mut Vec<Spot>| {
            entries.retain_mut(|spot| {
                let Some(slot) = old_order.slot_of(spot.source) else {
                    return false;
                };
                spot.source = slot;
                true
            });
        };
        remap(&mut self.back);
        remap(&mut self.forward);
    }
}

fn push_bounded(stack: &mut Vec<Spot>, spot: Spot) {
    if let Some(last) = stack.last_mut()
        && last.is_near(spot)
    {
        *last = spot;
    } else {
        stack.push(spot);
        if stack.len() > MAX_HISTORY {
            stack.remove(0);
        }
    }
}

#[derive(Clone, Copy)]
pub(super) enum Destination {
    LoadedSlot { page: u32, top: Option<f32> },
    Source(u32),
    Link { page: u32, top: Option<f32> },
    Edge { end: bool },
}

#[derive(Clone, Copy)]
pub(super) enum Effect {
    Immediate,
    Smooth,
    Present,
}

#[derive(Clone, Copy)]
pub(super) struct Request {
    pub(super) destination: Destination,
    pub(super) effect: Effect,
    pub(super) record: bool,
}

impl App {
    pub(crate) fn current_page(&self) -> u32 {
        self.tab.viewer.current_page()
    }

    pub(crate) fn current_source(&self) -> u32 {
        self.tab.viewer_order.source_at(self.current_page())
    }

    pub(crate) fn current_spot(&self) -> Option<Spot> {
        if self.tab.viewer.page_count() == 0 {
            return None;
        }
        let position = self.tab.viewer.navigation_position();
        Some(Spot {
            source: self.tab.viewer_order.source_at(position.page),
            top: position.top.max(0.0),
        })
    }

    pub fn navigation_back_page(&self) -> Option<u32> {
        self.tab.navigation.peek_back(&self.tab.viewer_order)
    }

    pub fn navigation_forward_page(&self) -> Option<u32> {
        self.tab.navigation.peek_forward(&self.tab.viewer_order)
    }

    pub fn can_navigate_back(&self) -> bool {
        self.tab.navigation.can_back(&self.tab.viewer_order)
    }

    pub fn can_navigate_forward(&self) -> bool {
        self.tab.navigation.can_forward(&self.tab.viewer_order)
    }

    /// Unified entry point for explicit Reader jumps (internal links, outline
    /// bookmarks, sidebar thumbnails, page number input, and Home/End).
    pub(super) fn jump(&mut self, destination: Destination) {
        let in_reader = self.tab.view_mode == ViewMode::Reader;
        if in_reader {
            self.view_transition = None;
        } else {
            self.set_view(ViewMode::Reader);
        }
        self.navigate(Request {
            destination,
            effect: if in_reader {
                Effect::Smooth
            } else {
                Effect::Immediate
            },
            record: in_reader,
        });
    }

    pub(super) fn navigate(&mut self, request: Request) {
        let before = if request.record {
            self.current_spot()
        } else {
            None
        };

        match request.destination {
            Destination::Edge { end } => match request.effect {
                Effect::Smooth => {
                    if end {
                        self.tab.viewer.animate_to_end();
                    } else {
                        self.tab.viewer.animate_to_start();
                    }
                }
                Effect::Immediate => {
                    let page = if end {
                        self.tab.viewer.page_count().saturating_sub(1)
                    } else {
                        0
                    };
                    self.tab.viewer.go_to_page(page);
                }
                Effect::Present => {
                    let page = if end {
                        self.tab.viewer.page_count().saturating_sub(1)
                    } else {
                        0
                    };
                    self.tab.viewer.present_page(page);
                }
            },
            other => {
                let (page, top) = match other {
                    Destination::LoadedSlot { page, top } => (page, top),
                    Destination::Source(source) => {
                        let Some(page) = self.viewer_slot(source) else {
                            return;
                        };
                        (page, None)
                    }
                    Destination::Link { page, top } => {
                        (page, self.tab.viewer.resolve_link_top(page, top))
                    }
                    Destination::Edge { .. } => unreachable!(),
                };

                match request.effect {
                    Effect::Immediate => self.tab.viewer.go_to(page, top),
                    Effect::Smooth => {
                        self.tab.viewer.animate_to(page, top);
                    }
                    Effect::Present => self.tab.viewer.present_page(page),
                }
            }
        }

        if let (Some(before), Some(after)) = (before, self.current_spot())
            && !matches!(request.effect, Effect::Present)
            && !before.is_near(after)
        {
            self.tab.navigation.record(before);
        }
    }

    pub(super) fn navigate_back(&mut self) {
        let Some(current) = self.current_spot() else {
            return;
        };
        let tab = &mut *self.tab;
        let Some((page, top)) = tab.navigation.back(current, &tab.viewer_order) else {
            return;
        };
        self.view_transition = None;
        self.tab.viewer.clear_selection();
        self.navigate(Request {
            destination: Destination::LoadedSlot {
                page,
                top: Some(top),
            },
            effect: Effect::Smooth,
            record: false,
        });
    }

    pub(super) fn navigate_forward(&mut self) {
        let Some(current) = self.current_spot() else {
            return;
        };
        let tab = &mut *self.tab;
        let Some((page, top)) = tab.navigation.forward(current, &tab.viewer_order) else {
            return;
        };
        self.view_transition = None;
        self.tab.viewer.clear_selection();
        self.navigate(Request {
            destination: Destination::LoadedSlot {
                page,
                top: Some(top),
            },
            effect: Effect::Smooth,
            record: false,
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn order_with(sources: &[u32]) -> PageOrder {
        let mut current = PageOrder::default();
        let max = sources.iter().copied().max().map_or(0, |m| m + 1);
        current.reset(max);
        current.retain(|source| sources.contains(&source));
        for (slot, &source) in sources.iter().enumerate() {
            current.move_source(source, slot as u32);
        }
        current
    }

    #[test]
    fn back_and_forward_roundtrip_and_new_jump_clears_forward() {
        let order = order_with(&[0, 1, 2, 3, 4]);
        let mut history = History::default();

        history.record(Spot {
            source: 0,
            top: 120.0,
        });
        history.record(Spot {
            source: 3,
            top: 40.0,
        });
        assert!(history.can_back(&order));
        assert!(!history.can_forward(&order));

        let step1 = history.back(
            Spot {
                source: 4,
                top: 200.0,
            },
            &order,
        );
        assert_eq!(step1, Some((3, 40.0)));
        assert!(history.can_back(&order));
        assert!(history.can_forward(&order));

        let step2 = history.back(
            Spot {
                source: 3,
                top: 40.0,
            },
            &order,
        );
        assert_eq!(step2, Some((0, 120.0)));
        assert!(!history.can_back(&order));
        assert!(history.can_forward(&order));

        let fwd = history.forward(
            Spot {
                source: 0,
                top: 120.0,
            },
            &order,
        );
        assert_eq!(fwd, Some((3, 40.0)));

        // A new jump clears the forward stack.
        history.record(Spot {
            source: 3,
            top: 80.0,
        });
        assert!(!history.can_forward(&order));
        assert_eq!(history.peek_back(&order), Some(3));
    }

    #[test]
    fn skips_deleted_sources_and_tracks_reordered_pages() {
        let mut history = History::default();
        history.record(Spot {
            source: 1,
            top: 64.0,
        });
        history.record(Spot {
            source: 2,
            top: 88.0,
        });

        // Page 2 deleted, page 1 moved to slot 0.
        let edited = order_with(&[1, 0, 3]);
        assert_eq!(history.peek_back(&edited), Some(0));

        let target = history.back(
            Spot {
                source: 3,
                top: 10.0,
            },
            &edited,
        );
        assert_eq!(target, Some((0, 64.0)));
        assert!(!history.can_back(&edited));
    }

    #[test]
    fn remap_after_save_reindexes_sources_to_current_slots() {
        let mut history = History::default();
        history.record(Spot {
            source: 3,
            top: 55.0,
        });
        history.record(Spot {
            source: 1,
            top: 12.0,
        });

        // Order before save: source 3 is now slot 0, source 1 was deleted, source 0 is slot 1.
        let before_save = order_with(&[3, 0]);
        history.remap_after_save(&before_save);

        let after_save = order_with(&[0, 1]);
        assert_eq!(history.peek_back(&after_save), Some(0));
        assert_eq!(
            history.back(
                Spot {
                    source: 1,
                    top: 0.0
                },
                &after_save
            ),
            Some((0, 55.0))
        );
    }
}
