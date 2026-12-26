//! Start Windows with software; prepare DX12 off the UI thread.
use crate::{Compositor, Program, Proxy, Shell, folio_startup_mark, graphics, theme, window};
use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc;
use winit::event_loop::OwnedDisplayHandle;

static ENABLED: AtomicBool = AtomicBool::new(false);
#[derive(Clone, Copy)]
enum Reason {
    Document,
    Settings,
}

thread_local! {
    static REQUESTED: RefCell<HashMap<window::Id, Reason>> = RefCell::new(HashMap::new());
    static BLOCKED: RefCell<HashSet<window::Id>> = RefCell::new(HashSet::new());
}

/// Opt into the CPU-first startup path before the event loop begins.
pub fn enable_on_demand_graphics() {
    ENABLED.store(true, Ordering::Relaxed);
}
/// Request GPU preparation after this window presents its document.
pub fn request_acceleration(id: window::Id) {
    if ENABLED.load(Ordering::Relaxed) {
        REQUESTED.with(|r| {
            let _ = r.borrow_mut().insert(id, Reason::Document);
        });
    }
}
/// Preferences can require animation even without an open document.
pub fn request_settings_acceleration(id: window::Id) {
    if ENABLED.load(Ordering::Relaxed) {
        REQUESTED.with(|r| {
            let _ = r.borrow_mut().entry(id).or_insert(Reason::Settings);
        });
    }
}
/// Prevent handoff while an editing dialog, text edit or tab drag owns UI state.
pub fn block_acceleration(id: window::Id, blocked: bool) {
    if ENABLED.load(Ordering::Relaxed) {
        BLOCKED.with(|r| {
            if blocked {
                let _ = r.borrow_mut().insert(id);
            } else {
                let _ = r.borrow_mut().remove(&id);
            }
        });
    }
}
pub(super) fn blocked(id: window::Id) -> bool {
    BLOCKED.with(|r| r.borrow().contains(&id))
}
fn disable() {
    ENABLED.store(false, Ordering::Relaxed);
    REQUESTED.with(|r| r.borrow_mut().clear());
    BLOCKED.with(|r| r.borrow_mut().clear());
}
pub(super) fn initial_backend() -> Option<&'static str> {
    ENABLED.load(Ordering::Relaxed).then_some("tiny-skia,wgpu")
}

pub(super) enum Startup<C> {
    Idle,
    Preparing(mpsc::Receiver<C>),
    Ready(C),
    AwaitingFrame,
    Done,
}
impl<C: Compositor + Send + 'static> Startup<C> {
    pub(super) fn new() -> Self {
        if initial_backend().is_some() {
            Self::Idle
        } else {
            Self::Done
        }
    }
    pub(super) fn presented<P>(
        &mut self,
        id: window::Id,
        window: &window::Window<P, C>,
        current: &C,
        settings: graphics::Settings,
        display: &OwnedDisplayHandle,
        proxy: &Proxy<P::Message>,
    ) where
        P: Program<Renderer = C::Renderer> + 'static,
        P::Theme: theme::Base,
    {
        match self {
            Self::Idle => {
                let Some(reason) = REQUESTED.with(|r| r.borrow_mut().remove(&id)) else {
                    return;
                };
                if current.information().backend != "tiny-skia" {
                    *self = Self::Done;
                    disable();
                    return;
                }
                // Only a successful native frame starts the worker.
                folio_startup_mark(match reason {
                    Reason::Document => "first document frame presented",
                    Reason::Settings => "first settings frame presented",
                });
                self.prepare(
                    settings,
                    display.clone(),
                    window.raw.clone(),
                    Shell::new(proxy.clone()),
                    false,
                    match reason {
                        Reason::Document => "wgpu requested after document frame",
                        Reason::Settings => "wgpu requested after settings frame",
                    },
                );
            }
            Self::AwaitingFrame => {
                folio_startup_mark("first accelerated frame");
                *self = Self::Done;
            }
            _ => {}
        }
    }
    /// Retry after a *late* DirectComposition surface failure. Keep the
    /// already-visible software surfaces, and prepare the HWND DX12 device
    /// off the UI thread just as during ordinary first paint.
    pub(super) fn retry_hwnd(
        &mut self,
        settings: graphics::Settings,
        display: OwnedDisplayHandle,
        window: std::sync::Arc<winit::window::Window>,
        shell: Shell,
    ) {
        folio_startup_mark("GPU surface failed; retrying HWND");
        self.prepare(
            settings,
            display,
            window,
            shell,
            true,
            "wgpu requested after HWND retry",
        );
    }

    fn prepare(
        &mut self,
        settings: graphics::Settings,
        display: OwnedDisplayHandle,
        window: std::sync::Arc<winit::window::Window>,
        shell: Shell,
        force_hwnd: bool,
        requested_label: &'static str,
    ) {
        let backend = if force_hwnd {
            "dx12-deferred-hwnd"
        } else {
            "dx12-deferred"
        };
        let (tx, rx) = mpsc::channel();
        *self = Self::Preparing(rx);
        let spawned = std::thread::Builder::new()
            .name("folio-graphics".into())
            .spawn(move || {
                folio_startup_mark(requested_label);
                let result = pollster::block_on(C::with_backend(
                    settings,
                    display,
                    window,
                    shell.clone(),
                    Some(backend),
                ));
                match result {
                    Ok(compositor) => {
                        let _ = tx.send(compositor);
                    }
                    Err(error) => {
                        folio_startup_mark("GPU initialization failed, retaining software");
                        log::warn!("Keeping software renderer: {error}");
                    }
                }
                drop(tx);
                shell.request_redraw();
            });
        if spawned.is_err() {
            self.abandoned();
        }
    }

    pub(super) fn take_ready(&mut self, can_attach: bool) -> Option<C> {
        if let Self::Preparing(rx) = self {
            match rx.try_recv() {
                Ok(c) => *self = Self::Ready(c),
                Err(mpsc::TryRecvError::Empty) => return None,
                Err(mpsc::TryRecvError::Disconnected) => {
                    *self = Self::Done;
                    disable();
                    return None;
                }
            }
        }
        if can_attach && matches!(self, Self::Ready(_)) {
            if let Self::Ready(c) = std::mem::replace(self, Self::Done) {
                return Some(c);
            }
        }
        None
    }
    pub(super) fn attached(&mut self) {
        disable();
        *self = Self::AwaitingFrame;
    }

    pub(super) fn abandoned(&mut self) {
        disable();
        *self = Self::Done;
    }
}
