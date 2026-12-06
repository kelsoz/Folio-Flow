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

static CLIP: Mutex<Option<Clip>> = Mutex::new(None);
static FLIGHTS: Mutex<Vec<Flight>> = Mutex::new(Vec::new());
static NOTICE: Mutex<Option<Notice>> = Mutex::new(None);
static PENDING_DROPS: Mutex<Vec<PendingDrop>> = Mutex::new(Vec::new());
static READY_DROPS: Mutex<Vec<ReadyDrop>> = Mutex::new(Vec::new());

const FLIGHT_TTL: Duration = Duration::from_secs(10);

pub(super) fn begin(request: u64) {
    if let Ok(mut flights) = FLIGHTS.lock() {
        prune(&mut flights);
        flights.push(Flight {
            request,
            started: Instant::now(),
        });
    }
}

pub(super) fn begin_drop(request: u64, target: window::Id, point: Option<Point>) {
    if let Ok(mut drops) = PENDING_DROPS.lock() {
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
    READY_DROPS
        .lock()
        .map(|mut drops| std::mem::take(&mut *drops))
        .unwrap_or_default()
}

pub(super) fn copying() -> bool {
    FLIGHTS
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
        if let Ok(mut ready) = READY_DROPS.lock() {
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
    if let Ok(mut notice) = NOTICE.lock() {
        *notice = Some(Notice { pages, error });
    }
}

pub(super) fn notice_pending() -> bool {
    NOTICE
        .lock()
        .map(|notice| notice.is_some())
        .unwrap_or(false)
}

pub(super) fn take_notice() -> Option<Notice> {
    NOTICE.lock().ok().and_then(|mut notice| notice.take())
}

pub(super) fn store(bytes: Vec<u8>, pages: u32) {
    if bytes.is_empty() || pages == 0 {
        return;
    }
    if let Ok(mut clip) = CLIP.lock() {
        *clip = Some(Clip { bytes, pages });
    }
}

pub(super) fn load() -> Option<(Vec<u8>, u32)> {
    CLIP.lock()
        .ok()
        .and_then(|clip| clip.as_ref().map(|clip| (clip.bytes.clone(), clip.pages)))
}

#[cfg(test)]
pub(super) fn clear() {
    if let Ok(mut clip) = CLIP.lock() {
        *clip = None;
    }
    if let Ok(mut flights) = FLIGHTS.lock() {
        flights.clear();
    }
    if let Ok(mut notice) = NOTICE.lock() {
        *notice = None;
    }
    if let Ok(mut drops) = PENDING_DROPS.lock() {
        drops.clear();
    }
    if let Ok(mut ready) = READY_DROPS.lock() {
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
    let Ok(mut drops) = PENDING_DROPS.lock() else {
        return None;
    };
    let now = Instant::now();
    drops.retain(|drop| now.saturating_duration_since(drop.started) < FLIGHT_TTL);
    let index = drops.iter().position(|drop| drop.request == request)?;
    Some(drops.swap_remove(index))
}

fn take_flight(request: u64) {
    let Ok(mut flights) = FLIGHTS.lock() else {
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
