use super::App;

#[derive(Clone, Copy)]
pub(super) enum Destination {
    LoadedSlot { page: u32, top: Option<f32> },
    Source(u32),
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
}

impl App {
    pub(crate) fn current_page(&self) -> u32 {
        self.viewer.current_page()
    }

    pub(crate) fn current_source(&self) -> u32 {
        self.viewer_order.source_at(self.current_page())
    }

    pub(super) fn navigate(&mut self, request: Request) {
        let page = match request.destination {
            Destination::LoadedSlot { page, .. } => page,
            Destination::Source(source) => {
                let Some(page) = self.viewer_slot(source) else {
                    return;
                };
                page
            }
        };

        match request.effect {
            Effect::Immediate => match request.destination {
                Destination::LoadedSlot { top, .. } => self.viewer.go_to(page, top),
                Destination::Source(_) => self.viewer.go_to_page(page),
            },
            Effect::Smooth => self.viewer.animate_to_page(page),
            Effect::Present => self.viewer.present_page(page),
        }
    }
}
