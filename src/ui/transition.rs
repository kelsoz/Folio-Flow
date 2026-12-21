//! Match pages by stable document identity while switching reading layouts and the grid.
use super::viewer::PageSnapshot;
use crate::app::{App, Message, ViewMode};
use crate::motion::Tween;
use iced::advanced::image;
use iced::widget::canvas::{self, Frame, Geometry};
use iced::{Color, Element, Fill, Point, Rectangle, Vector, mouse};
use std::collections::{BTreeSet, HashMap};
use std::time::Instant;

pub(crate) struct Transition {
    from: HashMap<u32, Rectangle>,
    images: HashMap<u32, PageSnapshot>,
    from_opacity: HashMap<u32, f32>,
    from_clip_top: f32,
    pub progress: Tween,
}

pub(crate) fn origin(app: &App) -> Vector {
    origin_at(app, app.window_size.width)
}

pub(crate) fn origin_at(app: &App, width: f32) -> Vector {
    if app.immersive {
        return Vector::ZERO;
    }
    match app.tab.view_mode {
        ViewMode::Reader => {
            let padding = app.reader_insets_at(width);
            Vector::new(padding.left, padding.top)
        }
        ViewMode::Organizer => Vector::new(0.0, app.top_chrome_layout_at(width).content_top),
    }
}

pub(crate) fn clip_top(app: &App, transition: &Transition, width: f32) -> f32 {
    if app.immersive {
        return 0.0;
    }
    let to_top = origin_at(app, width).y;
    transition.from_clip_top + (to_top - transition.from_clip_top) * transition.progress.value
}

fn target(app: &App, source: u32) -> Option<Rectangle> {
    target_at(app, source, app.window_size.width)
}

fn target_at(app: &App, source: u32, width: f32) -> Option<Rectangle> {
    let slot = app.tab.viewer_order.slot_of(source)?;
    let rect = match app.tab.view_mode {
        ViewMode::Reader => app.tab.viewer.page_rect(slot),
        ViewMode::Organizer => app.tab.organizer.transition_rect(
            app.tab.order.slot_of(source)?,
            app.tab.viewer.document()?.pages[slot as usize],
        ),
    };
    Some(rect + origin_at(app, width))
}

fn visible(app: &App) -> Vec<u32> {
    match app.tab.view_mode {
        ViewMode::Reader => app
            .tab
            .viewer
            .visible_pages()
            .map(|slot| app.tab.viewer_order.source_at(slot))
            .collect(),
        ViewMode::Organizer => app
            .tab
            .organizer
            .wanted_pages(
                app.tab.viewer.page_count(),
                &app.tab.order,
                &app.tab.viewer_order,
            )
            .into_iter()
            .map(|slot| app.tab.viewer_order.source_at(slot))
            .collect(),
    }
}

fn mix(from: Rectangle, to: Rectangle, t: f32) -> Rectangle {
    Rectangle {
        x: from.x + (to.x - from.x) * t,
        y: from.y + (to.y - from.y) * t,
        width: from.width + (to.width - from.width) * t,
        height: from.height + (to.height - from.height) * t,
    }
}

impl Transition {
    pub fn capture(app: &App) -> Option<Self> {
        app.tab.viewer.document()?;
        if app.tab.viewer_order.as_sources().is_empty() {
            return None;
        }
        let viewport = Rectangle::new(Point::ORIGIN, app.window_size);
        let mut from_opacity = HashMap::new();
        let mut from = HashMap::new();
        for source in app.tab.viewer_order.as_sources() {
            if let Some(rect) = target(app, *source) {
                from.insert(*source, rect);
                from_opacity.insert(*source, if rect.intersects(&viewport) { 1.0 } else { 0.0 });
            }
        }
        let mut images = HashMap::new();
        for source in visible(app) {
            if let Some(snapshot) = app
                .tab
                .viewer_order
                .slot_of(source)
                .and_then(|slot| app.tab.viewer.snapshot(slot))
            {
                images.insert(source, snapshot);
            }
        }
        let mut from_clip_top = origin(app).y;
        // Continue from the last displayed geometry when interrupted, rather than restarting at an endpoint.
        if let Some(previous) = &app.view_transition {
            from_clip_top = clip_top(app, previous, app.window_size.width);
            for (source, old) in &previous.from {
                if let Some(to) = target(app, *source) {
                    from.insert(*source, mix(*old, to, previous.progress.value));
                    from_opacity.insert(*source, previous.opacity(*source, to, viewport));
                }
            }
            for (source, snapshot) in &previous.images {
                images.insert(*source, snapshot.clone());
            }
        }
        let mut progress = Tween::new(0.0);
        progress.start(1.0, crate::motion::duration::VIEW_TRANSITION);
        Some(Self {
            from,
            images,
            from_opacity,
            from_clip_top,
            progress,
        })
    }

    pub fn advance(&mut self, now: Instant) -> bool {
        self.progress.advance(now)
    }

    pub fn sources(&self) -> impl Iterator<Item = u32> + '_ {
        self.images.keys().copied()
    }

    fn opacity(&self, source: u32, to: Rectangle, viewport: Rectangle) -> f32 {
        let from = self.from_opacity.get(&source).copied().unwrap_or(0.0);
        let target = if to.intersects(&viewport) { 1.0 } else { 0.0 };
        from + (target - from) * self.progress.value
    }

    pub(crate) fn rect(&self, source: u32, to: Rectangle) -> Rectangle {
        mix(
            self.from.get(&source).copied().unwrap_or(to),
            to,
            self.progress.value,
        )
    }
}

pub(crate) fn view<'a>(
    app: &'a App,
    transition: &'a Transition,
    clip_top: f32,
) -> Element<'a, Message> {
    canvas::Canvas::new(Overlay {
        app,
        transition,
        clip_top,
    })
    .width(Fill)
    .height(Fill)
    .into()
}

struct Overlay<'a> {
    app: &'a App,
    transition: &'a Transition,
    clip_top: f32,
}

impl canvas::Program<Message> for Overlay<'_> {
    type State = ();
    fn draw(
        &self,
        _: &(),
        renderer: &iced::Renderer,
        _: &iced::Theme,
        bounds: Rectangle,
        _: mouse::Cursor,
    ) -> Vec<Geometry<iced::Renderer>> {
        let mut frame = Frame::new(renderer, bounds.size());
        frame.fill_rectangle(Point::ORIGIN, bounds.size(), self.app.palette.canvas);
        let clip_offset = Vector::new(0.0, self.clip_top);
        let viewport = Rectangle::new(Point::ORIGIN, bounds.size());
        let window_viewport = Rectangle::new(Point::ORIGIN, self.app.window_size);
        let sources: BTreeSet<_> = self
            .transition
            .images
            .keys()
            .copied()
            .chain(visible(self.app))
            .collect();
        for source in sources {
            let Some(to) = target_at(self.app, source, bounds.width) else {
                continue;
            };
            let world_rect = self.transition.rect(source, to);
            let rect = world_rect - clip_offset;
            if !rect.intersects(&viewport) {
                continue;
            }
            let opacity = self.transition.opacity(source, to, window_viewport);
            let current = if self.transition.images.contains_key(&source) {
                None
            } else {
                self.app
                    .tab
                    .viewer_order
                    .slot_of(source)
                    .and_then(|slot| self.app.tab.viewer.snapshot(slot))
            };
            let snapshot = self.transition.images.get(&source).or(current.as_ref());
            frame.fill_rectangle(
                rect.position(),
                rect.size(),
                Color {
                    a: opacity,
                    ..self.app.tab.viewer.paper_color()
                },
            );
            let thumbnail = self
                .app
                .tab
                .viewer_order
                .slot_of(source)
                .and_then(|slot| self.app.tab.viewer.thumbnail(slot))
                .or_else(|| snapshot.and_then(|snapshot| snapshot.thumbnail.as_ref()));
            if let Some(thumbnail) = thumbnail {
                frame.draw_image(rect, image::Image::new(thumbnail.clone()).opacity(opacity));
            }
            if let Some(snapshot) = snapshot {
                frame.with_save(|frame| {
                    frame.translate(Vector::new(rect.x, rect.y));
                    frame.scale_nonuniform(Vector::new(
                        rect.width / snapshot.rect.width.max(0.001),
                        rect.height / snapshot.rect.height.max(0.001),
                    ));
                    frame.translate(Vector::new(-snapshot.rect.x, -snapshot.rect.y));
                    for (tile, handle) in &snapshot.tiles {
                        frame.draw_image(*tile, image::Image::new(handle.clone()).opacity(opacity));
                    }
                });
            }
        }
        vec![frame.into_geometry()]
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app::Options;
    use crate::engine::{DocInfo, PageSize};
    use std::time::Duration;
    use std::{path::PathBuf, sync::Arc};

    fn app() -> App {
        let (mut app, _) = App::boot(Options {
            sidebar: Some("hidden".into()),
            ..Options::default()
        });
        app.tab.viewer.set_document(Arc::new(DocInfo {
            id: 1,
            path: PathBuf::new(),
            title: String::new(),
            pages: vec![
                PageSize {
                    width: 612.0,
                    height: 792.0
                };
                40
            ],
            outline: Vec::new(),
        }));
        app.tab.order.reset(40);
        app.tab.viewer_order.reset(40);
        app.tab.organizer.set_document(40);
        app
    }

    fn switch(app: &mut App, mode: u8) {
        let message = match mode {
            0 => Message::SetReadingLayout(false),
            1 => Message::SetReadingLayout(true),
            _ => Message::SetView(ViewMode::Organizer),
        };
        let _ = app.update(message);
    }

    #[test]
    fn all_six_directions_move_the_same_page_to_its_target() {
        for from in 0..3 {
            for to in 0..3 {
                if from == to {
                    continue;
                }
                let mut app = app();
                switch(&mut app, from);
                app.view_transition = None;
                let source = 0;
                let old = target(&app, source).unwrap();
                switch(&mut app, to);
                let destination = target(&app, source).unwrap();
                let transition = app.view_transition.as_mut().unwrap();
                assert_eq!(transition.rect(source, destination), old);
                assert_ne!(old, destination);
                let start = transition.progress.started;
                transition.advance(start + Duration::from_millis(230));
                let middle = transition.rect(source, destination);
                assert_eq!(middle, mix(old, destination, 0.5));
                let _ = app.update(Message::Animate(start + Duration::from_millis(500)));
                assert!(app.view_transition.is_none());
            }
        }
    }

    #[test]
    fn interrupted_transition_preserves_position_and_opacity() {
        let mut app = app();
        switch(&mut app, 1);
        let now =
            app.view_transition.as_ref().unwrap().progress.started + Duration::from_millis(190);
        app.view_transition.as_mut().unwrap().advance(now);
        let destination = target(&app, 0).unwrap();
        let old = app.view_transition.as_ref().unwrap().rect(0, destination);
        let viewport = Rectangle::new(Point::ORIGIN, app.window_size);
        let alpha = app
            .view_transition
            .as_ref()
            .unwrap()
            .opacity(0, destination, viewport);
        switch(&mut app, 2);
        let transition = app.view_transition.as_ref().unwrap();
        let destination = target(&app, 0).unwrap();
        assert_eq!(transition.rect(0, destination), old);
        assert_eq!(transition.opacity(0, destination, viewport), alpha);
    }

    #[test]
    fn organizer_selection_and_reordered_identity_follow_the_document_page() {
        let mut app = app();
        app.tab.order.move_slot(0, 3);
        switch(&mut app, 2);
        let grid = target(&app, 0).unwrap();
        let expected = app
            .tab
            .organizer
            .transition_rect(3, app.tab.viewer.document().unwrap().pages[0])
            + origin(&app);
        assert_eq!(grid, expected);
        let tab = &mut *app.tab;
        tab.organizer
            .select(12, iced::keyboard::Modifiers::default(), &tab.order);
        switch(&mut app, 1);
        assert_eq!(app.tab.viewer.current_page(), 12);
    }

    #[test]
    fn no_op_and_direct_manipulation_do_not_leave_an_overlay_running() {
        let mut app = app();
        switch(&mut app, 0);
        assert!(app.view_transition.is_none());
        switch(&mut app, 1);
        assert!(app.view_transition.is_some());
        let _ = app.update(Message::Viewer(
            super::super::viewer::Interaction::Scrolled { dx: 0.0, dy: 56.0 },
        ));
        assert!(app.view_transition.is_none());
        switch(&mut app, 2);
        let _ = app.update(Message::WindowSize(iced::Size::new(1100.0, 800.0)));
        assert!(app.view_transition.is_none());
    }

    #[test]
    fn transition_origin_and_clip_top_match_both_chrome_styles() {
        for style in [
            crate::ui::theme::ChromeStyle::Windows,
            crate::ui::theme::ChromeStyle::MacOs,
        ] {
            let (mut app, _) = App::boot(Options {
                sidebar: Some("pages".into()),
                chrome: Some(style),
                ..Options::default()
            });
            app.tab.viewer.set_document(Arc::new(DocInfo {
                id: 1,
                path: PathBuf::new(),
                title: String::new(),
                pages: vec![
                    PageSize {
                        width: 612.0,
                        height: 792.0,
                    };
                    20
                ],
                outline: Vec::new(),
            }));
            app.tab.order.reset(20);
            app.tab.viewer_order.reset(20);
            app.tab.organizer.set_document(20);

            let reader_insets = app.reader_insets_at(app.window_size.width);
            assert_eq!(
                origin(&app),
                Vector::new(reader_insets.left, reader_insets.top)
            );

            // Switch to double-page: clip_top stays locked to the reader top bar.
            switch(&mut app, 1);
            let transition = app.view_transition.as_ref().expect("reader transition");
            assert_eq!(
                clip_top(&app, transition, app.window_size.width),
                reader_insets.top
            );

            // Switch to organizer: clip_top interpolates cleanly to content_top.
            switch(&mut app, 2);
            let mut transition = app.view_transition.take().expect("organizer transition");
            let end_top = app.top_chrome_layout().content_top;
            assert_eq!(origin(&app), Vector::new(0.0, end_top));
            let start = transition.progress.started;
            transition.advance(start + Duration::from_millis(500));
            assert_eq!(clip_top(&app, &transition, app.window_size.width), end_top);
        }
    }
}
