//! In-process clipboard for pages copied from one open document to another.
//!
//! The bytes are a standalone PDF of the copied pages as they were committed
//! when copied. Pasting imports that PDF; the source document is left unchanged.
//!
//! The worker publishes the bytes as soon as they exist. The source tab does
//! not have to stay selected for another tab to paste them.

use std::sync::Mutex;
use std::time::{Duration, Instant};

use iced::{Point, window};

use crate::engine::Event;

struct Clip {
    bytes: Vec<u8>,
    pages: u32,
}

struct Flight {
    request: u64,
    started: Instant,
}

struct PendingDrop {
    request: u64,
    target: window::Id,
    point: Option<Point>,
    started: Instant,
}

pub(super) struct ReadyDrop {
    pub target: window::Id,
    pub point: Option<Point>,
    pub pdf: Result<Vec<u8>, String>,
}

pub(super) struct Notice {
    pub pages: u32,
    pub error: Option<String>,
}

#[derive(Default)]
struct Clipboard {
    clip: Mutex<Option<Clip>>,
    flights: Mutex<Vec<Flight>>,
    notice: Mutex<Option<Notice>>,
    pending_drops: Mutex<Vec<PendingDrop>>,
    ready_drops: Mutex<Vec<ReadyDrop>>,
}

#[cfg(not(test))]
fn clipboard() -> &'static Clipboard {
    static CLIPBOARD: std::sync::LazyLock<Clipboard> = std::sync::LazyLock::new(Clipboard::default);
    &CLIPBOARD
}

// A test owns its clipboard, shared by its windows and the workers publishing to them.
#[cfg(test)]
thread_local! {
    static TEST_CLIPBOARD: std::cell::OnceCell<std::sync::Arc<Clipboard>> = const {std::cell::OnceCell::new()};
}

#[cfg(test)]
fn clipboard() -> std::sync::Arc<Clipboard> {
    TEST_CLIPBOARD.with(|cell| cell.get_or_init(Default::default).clone())
}

#[cfg(test)]
pub(super) fn bind_worker() -> impl Fn() {
    let owner = clipboard();
    move || {
        TEST_CLIPBOARD.with(|cell| {
            cell.get_or_init(|| owner.clone());
        })
    }
}

const FLIGHT_TTL: Duration = Duration::from_secs(10);

pub(super) fn begin(request: u64) {
    if let Ok(mut flights) = clipboard().flights.lock() {
        prune(&mut flights);
        flights.push(Flight {
            request,
            started: Instant::now(),
        });
    }
}

pub(super) fn begin_drop(request: u64, target: window::Id, point: Option<Point>) {
    if let Ok(mut drops) = clipboard().pending_drops.lock() {
        let now = Instant::now();
        drops.retain(|drop| now.saturating_duration_since(drop.started) < FLIGHT_TTL);
        drops.push(PendingDrop {
            request,
            target,
            point,
            started: now,
        });
    }
}

pub(super) fn take_ready_drops() -> Vec<ReadyDrop> {
    clipboard()
        .ready_drops
        .lock()
        .map(|mut drops| std::mem::take(&mut *drops))
        .unwrap_or_default()
}

pub(super) fn copying() -> bool {
    clipboard()
        .flights
        .lock()
        .map(|mut flights| {
            prune(&mut flights);
            !flights.is_empty()
        })
        .unwrap_or(false)
}

/// Stores a finished copy and leaves a notice for whichever tab is on screen.
pub(super) fn publish(request: u64, pages: u32, pdf: &Result<Vec<u8>, String>) {
    if let Some(pending) = take_pending_drop(request) {
        if let Ok(mut ready) = clipboard().ready_drops.lock() {
            ready.push(ReadyDrop {
                target: pending.target,
                point: pending.point,
                pdf: pdf.clone(),
            });
        }
        return;
    }
    let error = match pdf {
        Ok(bytes) => {
            store(bytes.clone(), pages);
            None
        }
        Err(error) => Some(error.clone()),
    };
    take_flight(request);
    if let Ok(mut notice) = clipboard().notice.lock() {
        *notice = Some(Notice { pages, error });
    }
}

pub(super) fn notice_pending() -> bool {
    clipboard()
        .notice
        .lock()
        .map(|notice| notice.is_some())
        .unwrap_or(false)
}

pub(super) fn take_notice() -> Option<Notice> {
    clipboard()
        .notice
        .lock()
        .ok()
        .and_then(|mut notice| notice.take())
}

pub(super) fn store(bytes: Vec<u8>, pages: u32) {
    if bytes.is_empty() || pages == 0 {
        return;
    }
    if let Ok(mut clip) = clipboard().clip.lock() {
        *clip = Some(Clip { bytes, pages });
    }
}

pub(super) fn load() -> Option<(Vec<u8>, u32)> {
    clipboard()
        .clip
        .lock()
        .ok()
        .and_then(|clip| clip.as_ref().map(|clip| (clip.bytes.clone(), clip.pages)))
}

#[cfg(test)]
pub(super) fn clear() {
    if let Ok(mut clip) = clipboard().clip.lock() {
        *clip = None;
    }
    if let Ok(mut flights) = clipboard().flights.lock() {
        flights.clear();
    }
    if let Ok(mut notice) = clipboard().notice.lock() {
        *notice = None;
    }
    if let Ok(mut drops) = clipboard().pending_drops.lock() {
        drops.clear();
    }
    if let Ok(mut ready) = clipboard().ready_drops.lock() {
        ready.clear();
    }
}

/// Publishes a page-copy result carried on a worker event.
pub(super) fn publish_event(event: &Event) {
    if let Event::PagesCopied {
        request,
        pages,
        pdf,
    } = event
    {
        publish(*request, *pages, pdf);
    }
}

fn take_pending_drop(request: u64) -> Option<PendingDrop> {
    let state = clipboard();
    let Ok(mut drops) = state.pending_drops.lock() else {
        return None;
    };
    let now = Instant::now();
    drops.retain(|drop| now.saturating_duration_since(drop.started) < FLIGHT_TTL);
    let index = drops.iter().position(|drop| drop.request == request)?;
    Some(drops.swap_remove(index))
}

fn take_flight(request: u64) {
    let state = clipboard();
    let Ok(mut flights) = state.flights.lock() else {
        return;
    };
    prune(&mut flights);
    if let Some(index) = flights.iter().position(|flight| flight.request == request) {
        flights.swap_remove(index);
    }
}

fn prune(flights: &mut Vec<Flight>) {
    let now = Instant::now();
    flights.retain(|flight| now.saturating_duration_since(flight.started) < FLIGHT_TTL);
}
