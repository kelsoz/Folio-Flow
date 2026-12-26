use std::path::PathBuf;

use iced::mouse::{Button, ScrollDelta};

use super::*;
use crate::annotation::AnnotationState;
use crate::engine::Target;
use crate::engine::text::Glyph;
use crate::engine::text::{self, Rect};
use crate::engine::{Bitmap, Granularity, Link, PageSize, TILE, page_pixels};
use crate::ui::order::{EditState, PageOrder};
use crate::ui::theme::Palette;
use iced::{Event, Point, Rectangle, keyboard, mouse, window};

const LETTER: PageSize = PageSize {
    width: 612.0,
    height: 792.0,
};
const GEOMETRY_PAGES: [PageSize; 5] = [
    PageSize {
        width: 512.0,
        height: 672.0,
    },
    PageSize {
        width: 672.0,
        height: 512.0,
    },
    PageSize {
        width: 512.0,
        height: 672.0,
    },
    PageSize {
        width: 672.0,
        height: 512.0,
    },
    PageSize {
        width: 732.0,
        height: 532.0,
    },
];
const GEOMETRY_RECTS: [Rect; 5] = [
    Rect {
        x0: 50.0,
        y0: 522.0,
        x1: 130.0,
        y1: 582.0,
    },
    Rect {
        x0: 90.0,
        y0: 50.0,
        x1: 150.0,
        y1: 130.0,
    },
    Rect {
        x0: 382.0,
        y0: 90.0,
        x1: 462.0,
        y1: 150.0,
    },
    Rect {
        x0: 522.0,
        y0: 382.0,
        x1: 582.0,
        y1: 462.0,
    },
    Rect {
        x0: 70.0,
        y0: 362.0,
        x1: 150.0,
        y1: 422.0,
    },
];

fn viewer(pages: usize) -> Viewer {
    viewer_of(LETTER, pages)
}

fn viewer_of(page: PageSize, pages: usize) -> Viewer {
    let mut viewer = Viewer::default();

    viewer.set_viewport(Size::new(800.0, 600.0));
    viewer.set_document(Arc::new(DocInfo {
        id: 1,
        path: PathBuf::new(),
        title: String::new(),
        pages: vec![page; pages],
        outline: Vec::new(),
    }));
    viewer
}

fn viewer_in_order(order: &PageOrder) -> Viewer {
    let mut viewer = Viewer::default();
    viewer.set_viewport(Size::new(900.0, 700.0));
    viewer.set_document(Arc::new(DocInfo {
        id: 1,
        path: PathBuf::new(),
        title: String::new(),
        pages: order
            .as_sources()
            .iter()
            .map(|source| GEOMETRY_PAGES[*source as usize])
            .collect(),
        outline: Vec::new(),
    }));
    viewer
}

#[test]
fn reading_position_restores_page_offset_zoom_and_layout() {
    for double in [false, true] {
        for fit in [Fit::Width, Fit::Page, Fit::Manual] {
            let mut original = viewer(30);
            original.set_double_page(double);
            original.go_to_page(10);
            if fit == Fit::Manual {
                original.zoom_to(2.3, None);
            } else {
                original.set_fit(fit);
            }
            original.go_to(10, Some(237.5));
            let position = original.reading_position();
            let mut reopened = viewer(30);
            reopened.restore_reading_position(&position);
            assert_eq!(reopened.is_double_page(), double);
            assert_eq!(reopened.fit(), fit);
            assert!((reopened.scroll_y - original.scroll_y).abs() < 0.01);
            assert!((reopened.zoom - original.zoom).abs() < 0.001);
        }
    }
}

#[test]
fn presentation_wheel_and_middle_click_step_without_scrolling() {
    let mut viewer = viewer(5);
    viewer.set_presenting(true);
    viewer.present_page(2);
    let mut simulator = iced_test::Simulator::with_size(
        iced::Settings::default(),
        Size::new(800.0, 600.0),
        view(&viewer, Palette::DARK, None, |interaction| interaction),
    );
    simulator.point_at(Point::new(300.0, 200.0));
    simulator.simulate([
        Event::Keyboard(keyboard::Event::ModifiersChanged(
            keyboard::Modifiers::COMMAND,
        )),
        Event::Mouse(mouse::Event::WheelScrolled {
            delta: ScrollDelta::Lines { x: 0.0, y: -1.0 },
        }),
        Event::Mouse(mouse::Event::WheelScrolled {
            delta: ScrollDelta::Pixels { x: 0.0, y: 56.0 },
        }),
        Event::Mouse(mouse::Event::ButtonPressed(Button::Middle)),
        Event::Mouse(mouse::Event::CursorMoved {
            position: Point::new(500.0, 400.0),
        }),
        Event::Mouse(mouse::Event::ButtonReleased(Button::Middle)),
    ]);

    let messages: Vec<Interaction> = simulator.into_messages().collect();
    assert_eq!(
        messages,
        [
            Interaction::PresentationStep(1),
            Interaction::PresentationStep(-1),
            Interaction::PresentationStep(1),
        ]
    );
}

#[test]
fn middle_drag_pans_without_selecting_or_clicking_in_both_layouts() {
    for double in [false, true] {
        let mut v = viewer(30);
        v.set_double_page(double);
        v.zoom_to(3.0, None);
        let mut simulator = iced_test::Simulator::with_size(
            iced::Settings::default(),
            Size::new(800.0, 600.0),
            view(&v, Palette::DARK, None, |interaction| interaction),
        );
        simulator.point_at(Point::new(300.0, 200.0));
        simulator.simulate([
            Event::Mouse(mouse::Event::ButtonPressed(Button::Middle)),
            Event::Mouse(mouse::Event::CursorMoved {
                position: Point::new(260.0, 150.0),
            }),
            Event::Mouse(mouse::Event::ButtonReleased(Button::Left)),
            Event::Mouse(mouse::Event::CursorMoved {
                position: Point::new(-20.0, -10.0),
            }),
            Event::Mouse(mouse::Event::ButtonReleased(Button::Middle)),
            Event::Mouse(mouse::Event::CursorMoved {
                position: Point::new(100.0, 100.0),
            }),
        ]);
        let messages: Vec<_> = simulator.into_messages().collect();
        assert!(
            matches!(
                messages.as_slice(),
                [
                    Interaction::Panned { dx: 0.0, dy: 0.0 },
                    Interaction::Panned { dx: 40.0, dy: 50.0 },
                    Interaction::Panned {
                        dx: 280.0,
                        dy: 160.0
                    },
                ]
            ),
            "{messages:?}"
        );
    }
}

#[test]
fn left_hand_pans_empty_space_but_a_click_on_text_still_clicks() {
    for hand in [
        HandInput {
            space: true,
            habit_pan: false,
        },
        HandInput {
            space: false,
            habit_pan: true,
        },
    ] {
        let mut document = viewer(2);
        document.insert_text(0, hello());
        let text_at = on_screen(&document, 0, 120.0, 106.0);
        let empty_at = on_screen(&document, 0, 400.0, 400.0);
        let play = |start: Point, events: Vec<Event>| {
            let mut ui = iced_test::Simulator::with_size(
                iced::Settings::default(),
                Size::new(800.0, 600.0),
                view_with_annotations(&document, Palette::DARK, None, None, hand, |i| i),
            );
            ui.point_at(start);
            ui.simulate(events);
            ui.into_messages().collect::<Vec<_>>()
        };
        let press = Event::Mouse(mouse::Event::ButtonPressed(Button::Left));
        let release = Event::Mouse(mouse::Event::ButtonReleased(Button::Left));
        let move_to = |point: Point| Event::Mouse(mouse::Event::CursorMoved { position: point });

        let empty_drag = play(
            empty_at,
            vec![
                press.clone(),
                move_to(Point::new(empty_at.x - 30.0, empty_at.y - 20.0)),
                release.clone(),
            ],
        );
        assert!(
            empty_drag
                .iter()
                .any(|message| matches!(message, Interaction::Panned { .. })),
            "{empty_drag:?}"
        );
        assert!(
            !empty_drag.iter().any(|message| {
                matches!(
                    message,
                    Interaction::Pressed { .. } | Interaction::Clicked { .. }
                )
            }),
            "{empty_drag:?}"
        );

        let text_click = play(
            text_at,
            vec![
                press.clone(),
                move_to(Point::new(text_at.x + 1.0, text_at.y)),
                release.clone(),
            ],
        );
        assert!(
            text_click
                .iter()
                .any(|message| matches!(message, Interaction::Clicked { .. })),
            "{text_click:?}"
        );
        assert!(
            !text_click
                .iter()
                .any(|message| matches!(message, Interaction::Panned { .. })),
            "{text_click:?}"
        );

        let text_drag = play(
            text_at,
            vec![
                press.clone(),
                move_to(Point::new(text_at.x + 40.0, text_at.y + 30.0)),
                release.clone(),
            ],
        );
        if hand.habit_pan && !hand.space {
            assert!(
                text_drag
                    .iter()
                    .any(|message| matches!(message, Interaction::Dragged { .. })),
                "{text_drag:?}"
            );
            assert!(
                !text_drag
                    .iter()
                    .any(|message| matches!(message, Interaction::Panned { .. })),
                "{text_drag:?}"
            );
        } else {
            assert!(
                text_drag
                    .iter()
                    .any(|message| matches!(message, Interaction::Panned { .. })),
                "{text_drag:?}"
            );
            assert!(
                !text_drag.iter().any(|message| {
                    matches!(
                        message,
                        Interaction::Pressed { .. } | Interaction::Clicked { .. }
                    )
                }),
                "{text_drag:?}"
            );
        }
    }
}

#[test]
fn focus_loss_stops_middle_drag_and_empty_view_does_not_pan() {
    for pages in [0, 30] {
        let v = viewer(pages);
        let mut simulator = iced_test::Simulator::with_size(
            iced::Settings::default(),
            Size::new(800.0, 600.0),
            view(&v, Palette::DARK, None, |interaction| interaction),
        );
        simulator.point_at(Point::new(300.0, 200.0));
        simulator.simulate([
            Event::Mouse(mouse::Event::ButtonPressed(Button::Middle)),
            Event::Window(window::Event::Unfocused),
            Event::Mouse(mouse::Event::CursorMoved {
                position: Point::new(500.0, 400.0),
            }),
            Event::Mouse(mouse::Event::ButtonReleased(Button::Middle)),
        ]);
        let messages: Vec<_> = simulator.into_messages().collect();
        if pages == 0 {
            assert!(messages.is_empty(), "{messages:?}");
        } else {
            assert!(
                matches!(
                    messages.as_slice(),
                    [Interaction::Panned { dx: 0.0, dy: 0.0 }]
                ),
                "{messages:?}"
            );
        }
    }
}

#[test]
fn thumbnail_navigation_has_the_same_deadline_for_near_and_far_pages() {
    for double in [false, true] {
        for page in [3, 9999] {
            let mut v = viewer(10000);
            v.set_double_page(double);
            v.go_to_start();
            let from = (v.scroll_x, v.scroll_y);
            v.animate_to_page(page);
            assert_eq!((v.scroll_x, v.scroll_y), from);
            let navigation = v.page_scroll.as_ref().unwrap();
            let start = navigation.progress.started;
            let to = navigation.to;
            assert_eq!(
                navigation.progress.duration,
                std::time::Duration::from_millis(420)
            );
            let wanted = v.wanted(0..0);
            assert!(wanted.thumbnails.contains(&page));
            assert!(
                wanted.tiles.len() < 100,
                "only viewport tiles are requested"
            );
            v.advance_scroll(start + std::time::Duration::from_millis(210));
            assert!((v.scroll_y - (from.1 + to.1) / 2.0).abs() < 0.001);
            assert!(v.scrolling());
            v.advance_scroll(start + std::time::Duration::from_millis(420));
            assert_eq!((v.scroll_x, v.scroll_y), to);
            assert_eq!(v.current_page(), page);
            assert!(!v.scrolling());
        }
    }
}

#[test]
fn navigation_retargets_from_current_position_and_repeated_click_keeps_its_deadline() {
    let mut v = viewer(10000);
    v.animate_to_page(8000);
    let start = v.page_scroll.as_ref().unwrap().progress.started;
    v.advance_scroll(start + std::time::Duration::from_millis(160));
    let current = (v.scroll_x, v.scroll_y);
    v.animate_to_page(3);
    let navigation = v.page_scroll.as_ref().unwrap();
    let start = navigation.progress.started;
    let to = navigation.to;
    assert_eq!(navigation.from, current);
    assert_eq!((v.scroll_x, v.scroll_y), current);
    v.animate_to_page(3);
    assert_eq!(v.page_scroll.as_ref().unwrap().progress.started, start);
    v.advance_scroll(start + std::time::Duration::from_millis(210));
    assert!(v.scroll_y < current.1 && v.scroll_y > to.1);
    v.advance_scroll(start + std::time::Duration::from_millis(900));
    assert_eq!((v.scroll_x, v.scroll_y), to);
    assert!(!v.scrolling());
}

#[test]
fn user_controls_cancel_navigation_and_same_place_needs_no_frames() {
    let mut v = viewer(40);
    v.go_to_page(0);
    v.animate_to_page(0);
    assert!(!v.scrolling());
    v.animate_to_page(30);
    v.wheel_by(0.0, 56.0);
    assert!(v.page_scroll.is_none());
    assert!(v.wheel.is_some());
    v.animate_to_page(30);
    v.scroll_to_fraction(0.5);
    assert!(!v.scrolling());
    v.animate_to_page(30);
    v.set_viewport(Size::new(1000.0, 700.0));
    assert!(!v.scrolling());
    v.animate_to_page(30);
    v.zoom_to(v.zoom, None);
    assert!(!v.scrolling());
    v.animate_to_page(30);
    v.press(Point::new(100.0, 100.0), Granularity::Char, false);
    assert!(!v.scrolling());
    v.animate_to_page(30);
    v.go_to_page(1);
    assert!(!v.scrolling());
    v.animate_to_page(30);
    v.set_document(Arc::new(DocInfo {
        id: 2,
        path: PathBuf::new(),
        title: String::new(),
        pages: vec![LETTER],
        outline: Vec::new(),
    }));
    assert!(!v.scrolling());
}

#[test]
fn double_page_pairs_fit_and_right_page_selection_survives_zoom() {
    let mut v = viewer(5);
    v.zoom_to(1.25, None);
    v.set_double_page(true);
    assert_eq!(v.fit, Fit::Width);
    let left = v.page_rect(0);
    let right = v.page_rect(1);
    assert_eq!(left.y, right.y);
    assert!(left.x + left.width < right.x);
    assert!(right.x + right.width <= v.viewport.width);
    assert!(v.visible_pages().contains(&0) && v.visible_pages().contains(&1));
    v.insert_text(1, hello());
    let at = on_screen(&v, 1, 105.0, 105.0);
    assert_eq!(v.locate(at).unwrap().page, 1);
    assert!(v.is_over_text(at));
    v.press(at, Granularity::Word, false);
    assert_eq!(v.selection().unwrap().0.page, 1);
    v.insert_text(1, linked());
    assert!(v.link_at(on_screen(&v, 1, 120.0, 106.0)).is_some());
    v.zoom_by(1.5, Some(at));
    let after = v.locate(at).unwrap();
    assert_eq!(after.page, 1);
    assert!((after.x - 105.0).abs() < 2.0);
    assert!((after.y - 105.0).abs() < 2.0);
    v.set_fit(Fit::Width);
    v.go_to_page(3);
    assert_eq!(v.current_page(), 3);
    v.set_double_page(false);
    assert_eq!(v.current_page(), 3);
    assert!(v.page_top(3) > v.page_top(2));
}

#[test]
fn double_page_search_reveals_a_match_on_the_right_at_high_zoom() {
    let mut v = viewer(8);
    v.set_double_page(true);
    v.zoom_to(3.0, None);
    let rect = Rect {
        x0: 500.0,
        y0: 30.0,
        x1: 540.0,
        y1: 42.0,
    };
    v.reveal(5, rect);
    let left = on_screen(&v, 5, 500.0, 30.0);
    let right = on_screen(&v, 5, 540.0, 42.0);
    assert!(left.x >= 0.0 && right.x <= v.viewport.width);
    assert!(left.y >= 0.0 && right.y <= v.viewport.height);
    assert_eq!(v.current_page(), 5);
}

#[test]
fn double_page_uses_tallest_row_and_centres_an_odd_last_page() {
    let mut v = viewer(3);
    v.set_document(Arc::new(DocInfo {
        id: 2,
        path: PathBuf::new(),
        title: String::new(),
        pages: vec![
            PageSize {
                width: 612.0,
                height: 1200.0,
            },
            PageSize {
                width: 612.0,
                height: 300.0,
            },
            LETTER,
        ],
        outline: Vec::new(),
    }));
    v.set_double_page(true);
    assert!((v.page_top(2) - v.page_top(0) - 1200.0 * v.ppp() - GAP as f64).abs() < 0.01);
    assert_eq!(v.page_at(v.page_top(0) + 900.0 * v.ppp()), 0);
    v.go_to_end();
    assert_eq!(v.current_page(), 2);
    let last = v.page_rect(2);
    assert!((last.x + last.width / 2.0 - v.viewport.width / 2.0).abs() < 1.0);
    let bottom = v.page_top(2) + v.size(2).height as f64 * v.ppp();
    assert!(bottom <= v.scroll_y + v.viewport.height as f64);
}

#[test]
fn wheel_is_smooth_bounces_and_navigation_cancels_it() {
    let mut v = viewer(3);
    v.go_to_start();
    v.wheel_by(0.0, 120.0);
    assert_eq!(v.scroll_y, 0.0);
    let start = v.wheel.as_ref().unwrap().last;
    v.advance_scroll(start + std::time::Duration::from_millis(16));
    assert!(v.scroll_y > 0.0 && v.scroll_y < 120.0);
    v.go_to_start();
    assert!(!v.scrolling());
    v.wheel_by(0.0, -120.0);
    let start = v.wheel.as_ref().unwrap().last;
    v.advance_scroll(start + std::time::Duration::from_millis(16));
    assert!(v.scroll_y < 0.0);
    for i in 2..180 {
        v.advance_scroll(start + std::time::Duration::from_millis(i * 16));
    }
    assert_eq!(v.scroll_y, 0.0);
    assert!(!v.scrolling());
    v.go_to_end();
    let end = v.scroll_y;
    v.wheel_by(0.0, 120.0);
    let start = v.wheel.as_ref().unwrap().last;
    v.advance_scroll(start + std::time::Duration::from_millis(16));
    assert!(v.scroll_y > end);
    v.scroll_to_fraction(0.5);
    assert!(!v.scrolling());
}

#[test]
fn wheel_resumes_smoothly_after_a_frame_stall_and_retains_target() {
    use std::time::Duration;

    let mut v = viewer(20);
    v.go_to_start();
    v.wheel_by(0.0, 2400.0);
    let motion = v.wheel.as_ref().unwrap();
    let start = motion.last;
    let target = motion.target.1;
    let resumed = start + Duration::from_millis(240);
    v.advance_scroll(resumed);
    let first = v.scroll_y;
    assert!(
        first > 0.0 && first < target * 0.07,
        "resume jumped to {first}"
    );
    v.advance_scroll(start + Duration::from_millis(100));
    assert_eq!(v.scroll_y, first);
    assert_eq!(v.wheel.as_ref().unwrap().last, resumed);
    for frame in 1..120 {
        v.advance_scroll(resumed + Duration::from_millis(frame * 16));
    }
    assert_eq!(v.scroll_y, target);
    assert!(!v.scrolling());
}

#[test]
fn thumbnails_stay_rectangular() {
    let mut viewer = viewer(1);
    viewer.insert_thumbnail(
        0,
        Bitmap {
            width: 64,
            height: 64,
            rgba: vec![255; 64 * 64 * 4],
        },
    );

    let image::Handle::Rgba { pixels, .. } = viewer.thumbnail(0).unwrap() else {
        panic!("expected rgba pixels");
    };
    let alpha = |x: usize, y: usize| pixels[(y * 64 + x) * 4 + 3];

    assert_eq!(alpha(0, 0), 255);
    assert_eq!(alpha(32, 0), 255);
    assert_eq!(alpha(32, 32), 255);
}

#[test]
fn snapshot_keeps_visible_tiles_and_thumbnail() {
    let mut viewer = viewer(1);
    viewer.insert_thumbnail(
        0,
        Bitmap {
            width: 64,
            height: 64,
            rgba: vec![255; 64 * 64 * 4],
        },
    );
    render_until_complete(&mut viewer);

    let snapshot = viewer.snapshot(0).unwrap();
    assert_eq!(snapshot.rect, viewer.page_rect(0));
    assert!(snapshot.thumbnail.is_some());
    assert!(!snapshot.tiles.is_empty());
}

#[test]
fn edited_document_rekeys_thumbnails_and_invalidates_only_changed_pages() {
    let mut viewer = viewer(3);
    for page in 0..3 {
        viewer.insert_thumbnail(
            page,
            Bitmap {
                width: 1,
                height: 1,
                rgba: vec![page as u8 * 40, 99, 77, 255],
            },
        );
    }
    let current = viewer.document().unwrap();
    let doc = DocInfo {
        id: 2,
        path: current.path.clone(),
        title: current.title.clone(),
        pages: current.pages.clone(),
        outline: current.outline.clone(),
    };
    let mut previous = PageOrder::default();
    previous.reset(3);
    let mut next = PageOrder::default();
    next.reset(3);
    next.move_slot(1, 0);

    viewer.set_document_after_edit(Arc::new(doc), &previous, &next, &[1]);

    assert!(viewer.thumbnail(0).is_none());
    for (slot, source) in [(1, 0), (2, 2)] {
        let image::Handle::Rgba { pixels, .. } = viewer.thumbnail(slot).unwrap() else {
            panic!("expected rgba pixels");
        };
        assert_eq!(pixels[0], source as u8 * 40);
    }
    assert_eq!(viewer.wanted_thumbnails(&[0, 1, 2]).thumbnails, [0]);
}

#[test]
fn single_page_rotation_preserves_unmodified_page_tiles_and_zoom() {
    let mut viewer = viewer(3);
    viewer.set_viewport(Size::new(900.0, 700.0));
    viewer.zoom_to(1.25, None);
    let initial_zoom = viewer.zoom();

    let wanted = viewer.wanted(0..0);
    let page0_tiles: Vec<_> = wanted
        .tiles
        .iter()
        .copied()
        .filter(|key| key.page == 0)
        .collect();
    assert!(!page0_tiles.is_empty());
    for key in wanted.tiles {
        viewer.insert_tile(
            key,
            Bitmap {
                width: 4,
                height: 4,
                rgba: vec![200; 4 * 4 * 4],
            },
        );
    }

    // Rotate only page 2 (swap its width/height); page 0 and page 1 are untouched.
    let current = viewer.document().unwrap();
    let mut pages = current.pages.clone();
    pages[2] = PageSize {
        width: pages[2].height,
        height: pages[2].width,
    };
    let next_doc = DocInfo {
        id: current.id + 1,
        path: current.path.clone(),
        title: current.title.clone(),
        pages,
        outline: current.outline.clone(),
    };
    let mut order = PageOrder::default();
    order.reset(3);

    viewer.set_document_after_edit(Arc::new(next_doc), &order, &order, &[2]);

    assert!((viewer.zoom() - initial_zoom).abs() < 1e-4);
    let after_wanted = viewer.wanted(0..0);
    assert!(
        after_wanted.tiles.iter().all(|key| key.page != 0),
        "unmodified page 0 must keep its rendered tiles without re-fetching: {:?}",
        after_wanted.tiles
    );
}

#[test]
fn thumbnail_cache_does_not_evict_when_requests_shrink() {
    let mut viewer = viewer(20);
    let pages: Vec<u32> = (0..20).collect();
    viewer.wanted_thumbnails(&pages);

    for page in &pages {
        viewer.insert_thumbnail(
            *page,
            Bitmap {
                width: 1,
                height: 1,
                rgba: vec![255; 4],
            },
        );
    }

    viewer.wanted(0..0);
    let wanted = viewer.wanted_thumbnails(&[0]);

    assert!(wanted.thumbnails.is_empty());
    assert!(pages.iter().all(|page| viewer.thumbnail(*page).is_some()));
}

/// A page with the word "hello" at (100, 100), in 10pt-wide glyphs.
fn hello() -> Arc<PageText> {
    Arc::new(PageText::new(
        "hello"
            .chars()
            .enumerate()
            .map(|(index, ch)| Glyph {
                ch,
                rect: Rect {
                    x0: 100.0 + index as f32 * 10.0,
                    y0: 100.0,
                    x1: 110.0 + index as f32 * 10.0,
                    y1: 112.0,
                },
                size: 12.0,
                style: 0,
            })
            .collect(),
    ))
}

/// The page of [`hello`], with the word a link to a place on page 3.
fn linked() -> Arc<PageText> {
    let mut text = Arc::into_inner(hello()).unwrap();

    text.links.push(Link {
        rect: Rect {
            x0: 100.0,
            y0: 100.0,
            x1: 150.0,
            y1: 112.0,
        },
        target: Target::Page {
            page: 2,
            top: Some(300.0),
        },
    });

    Arc::new(text)
}

/// Where a page-space point currently sits in the viewport.
pub(crate) fn on_screen(viewer: &Viewer, page: u32, x: f32, y: f32) -> Point {
    let rect = viewer.page_rect(page);
    let size = viewer.size(page);

    Point::new(
        rect.x + x / size.width * rect.width,
        rect.y + y / size.height * rect.height,
    )
}

fn overlay_rect(viewer: &Viewer, page: u32, rect: Rect) -> Option<Rectangle> {
    let page_rect = viewer.page_rect(page);
    let size = viewer.size(page);
    let (sx, sy) = (page_rect.width / size.width, page_rect.height / size.height);
    let mapped = Rectangle {
        x: page_rect.x + rect.x0 * sx,
        y: page_rect.y + rect.y0 * sy,
        width: rect.width() * sx,
        height: rect.height() * sy,
    };
    let x = mapped.x.max(page_rect.x).max(0.0);
    let y = mapped.y.max(page_rect.y).max(0.0);
    let right = (mapped.x + mapped.width)
        .min(page_rect.x + page_rect.width)
        .min(viewer.viewport.width);
    let bottom = (mapped.y + mapped.height)
        .min(page_rect.y + page_rect.height)
        .min(viewer.viewport.height);
    let clipped = Rectangle {
        x,
        y,
        width: right - x,
        height: bottom - y,
    };

    (clipped.width > 0.0 && clipped.height > 0.0).then_some(clipped)
}

fn rect_center(rect: Rectangle) -> Point {
    Point::new(rect.x + rect.width / 2.0, rect.y + rect.height / 2.0)
}

fn assert_point_close(actual: Point, expected: Point, tolerance: f32) {
    assert!(
        (actual.x - expected.x).abs() <= tolerance && (actual.y - expected.y).abs() <= tolerance,
        "{actual:?} != {expected:?} within {tolerance}"
    );
}

fn assert_anchor_close(actual: Anchor, page: u32, x: f32, y: f32, tolerance: f32) {
    assert_eq!(actual.page, page);
    assert_point_close(Point::new(actual.x, actual.y), Point::new(x, y), tolerance);
}

#[test]
fn fits_the_page_width_to_the_viewport() {
    let mut viewer = viewer(3);
    let page = viewer.page_rect(0);

    assert_eq!(viewer.fit(), Fit::Width);
    assert!(page.x >= MARGIN - 1.0);
    assert!(page.x + page.width <= 800.0 - MARGIN + 1.0);

    viewer.set_viewport(Size::new(1000.0, 600.0));

    assert!(
        viewer.page_rect(0).width > page.width,
        "zoom follows the window"
    );
}

#[test]
fn only_pages_in_view_are_visible() {
    let mut viewer = viewer(500);

    assert_eq!(viewer.visible_pages(), 0..1);
    assert_eq!(viewer.current_page(), 0);

    viewer.go_to_page(321);

    assert_eq!(viewer.current_page(), 321);
    assert!(viewer.visible_pages().len() <= 2);
    assert!(viewer.visible_pages().contains(&321));

    viewer.go_to_end();

    assert_eq!(viewer.current_page(), 499);
}

#[test]
fn asks_for_visible_tiles_before_prefetch() {
    let mut viewer = viewer(10);
    let wanted = viewer.wanted(0..0);
    let scale = viewer.device_scale().to_bits();

    assert!(wanted.tiles.iter().all(|tile| tile.scale == scale));
    assert_eq!(wanted.texts, [0]);

    // The viewport shows the top of page 0; what is beyond it comes last.
    let visible: Vec<TileKey> = wanted
        .tiles
        .iter()
        .copied()
        .take_while(|tile| tile.page == 0 && tile.row <= 1)
        .collect();

    assert!(!visible.is_empty());
    assert!(wanted.tiles.len() > visible.len(), "prefetch follows");

    for key in &visible {
        viewer.insert_tile(
            *key,
            Bitmap {
                width: 1,
                height: 1,
                rgba: vec![255; 4],
            },
        );
    }

    let remaining = viewer.wanted(0..0);

    assert!(visible.iter().all(|key| !remaining.tiles.contains(key)));
}

/// Plays the engine: renders whatever is wanted, until nothing is.
fn render_until_complete(viewer: &mut Viewer) -> usize {
    for round in 0..8 {
        let wanted = viewer.wanted(0..0);

        if wanted.tiles.is_empty() {
            return round;
        }

        for key in wanted.tiles {
            let (width, height) = page_pixels(viewer.size(key.page), key.scale());
            let width = TILE.min(width - key.col as u32 * TILE);
            let height = TILE.min(height - key.row as u32 * TILE);

            viewer.insert_tile(
                key,
                Bitmap {
                    width,
                    height,
                    rgba: vec![255; (width * height * 4) as usize],
                },
            );
        }
    }

    panic!("the view never had all its tiles");
}

#[test]
fn strict_page_hits_preserve_nearest_selection_and_reject_gutters() {
    let empty = viewer(0);
    assert!(empty.locate_strict(Point::ORIGIN).is_none());
    let mut viewer = viewer(2);
    viewer.set_double_page(true);
    let left = viewer.page_rect(0);
    let right = viewer.page_rect(1);
    let y = left.y + left.height / 2.0;

    for (page, rect) in [(0, left), (1, right)] {
        let point = Point::new(rect.x + rect.width / 2.0, y);
        let strict = viewer.locate_strict(point).unwrap();
        assert_eq!(strict, viewer.locate(point).unwrap());
        assert_eq!(strict.page, page);
    }

    let gutter = Point::new((left.x + left.width + right.x) / 2.0, y);
    assert!(viewer.locate(gutter).is_some());
    assert!(viewer.locate_strict(gutter).is_none());

    let outside = Point::new(left.x - 1.0, y);
    assert!(viewer.locate(outside).is_some());
    assert!(viewer.locate_strict(outside).is_none());
}

#[test]
fn page_geometry_round_trips_across_layout_zoom_dpi_and_scroll() {
    for double in [false, true] {
        for scale_factor in [1.0, 1.25, 1.75] {
            for zoom in [0.75, 1.0, 1.65] {
                let mut order = PageOrder::default();
                order.reset(GEOMETRY_PAGES.len() as u32);
                let mut viewer = viewer_in_order(&order);
                viewer.set_double_page(double);
                viewer.set_scale_factor(scale_factor);
                viewer.zoom_to(zoom, None);
                viewer.go_to_page(2);
                viewer.scroll_by(41.25, 27.5);

                let point = on_screen(&viewer, 2, 123.25, 234.75);
                let anchor = viewer.locate_strict(point).unwrap_or_else(|| {
                    panic!("missed {point:?} at {double}/{scale_factor}/{zoom}")
                });
                assert_anchor_close(anchor, 2, 123.25, 234.75, 1.0 / scale_factor + 0.001);
            }
        }
    }
}

#[test]
fn page_geometry_round_trips_after_presentation_resize() {
    let mut order = PageOrder::default();
    order.reset(GEOMETRY_PAGES.len() as u32);
    let mut viewer = viewer_in_order(&order);
    viewer.set_scale_factor(1.25);
    viewer.set_presenting(true);
    viewer.present_page(3);

    for size in [
        Size::new(800.0, 600.0),
        Size::new(1360.0, 870.0),
        Size::new(900.0, 500.0),
    ] {
        viewer.set_viewport(size);
        let point = on_screen(&viewer, 3, 123.25, 234.75);
        let anchor = viewer
            .locate_strict(point)
            .unwrap_or_else(|| panic!("missed {point:?} at {size:?}"));
        assert_anchor_close(anchor, 3, 123.25, 234.75, 1.0 / 1.25 + 0.001);
    }
}

#[test]
fn fixed_overlay_is_clipped_and_uses_the_current_page_rectangle() {
    let mut order = PageOrder::default();
    order.reset(GEOMETRY_PAGES.len() as u32);
    let mut viewer = viewer_in_order(&order);
    viewer.zoom_to(2.0, None);
    viewer.go_to(0, Some(480.0));
    viewer.scroll_by(-viewer.scroll_x as f32, 0.0);
    let marker = overlay_rect(&viewer, 0, GEOMETRY_RECTS[0]).unwrap_or_else(|| {
        panic!(
            "marker outside {:?}; scroll {:?}; size {:?}",
            viewer.page_rect(0),
            (viewer.scroll_x, viewer.scroll_y),
            viewer.size(0)
        )
    });
    assert_point_close(
        rect_center(marker),
        on_screen(&viewer, 0, 90.0, 552.0),
        0.01,
    );
    let anchor = viewer.locate_strict(rect_center(marker)).unwrap();
    assert_anchor_close(anchor, 0, 90.0, 552.0, 0.01);

    let page = viewer.page_rect(0);
    let clipped = overlay_rect(
        &viewer,
        0,
        Rect {
            x0: -20.0,
            y0: 500.0,
            x1: 30.0,
            y1: 540.0,
        },
    )
    .unwrap();
    let size = viewer.size(0);
    assert_point_close(
        Point::new(clipped.x, clipped.y),
        Point::new(page.x, page.y + 500.0 / size.height * page.height),
        0.01,
    );
    assert!((clipped.width - 30.0 / size.width * page.width).abs() < 0.01);
    assert!((clipped.height - 40.0 / size.height * page.height).abs() < 0.01);
    assert!(
        overlay_rect(
            &viewer,
            0,
            Rect {
                x0: size.width + 10.0,
                y0: 10.0,
                x1: size.width + 30.0,
                y1: 30.0,
            },
        )
        .is_none()
    );
}

#[test]
fn source_anchored_overlay_follows_reorder_instead_of_slot_identity() {
    let mut order = PageOrder::default();
    order.reset(GEOMETRY_PAGES.len() as u32);
    assert!(order.move_source(4, 0));
    assert!(order.move_source(3, 1));
    assert_eq!(order.as_sources(), [4, 3, 0, 1, 2]);
    let mut viewer = viewer_in_order(&order);

    for source in 0..GEOMETRY_PAGES.len() as u32 {
        let slot = order.slot_of(source).unwrap();
        let rect = GEOMETRY_RECTS[source as usize];
        let x = (rect.x0 + rect.x1) / 2.0;
        let y = (rect.y0 + rect.y1) / 2.0;
        viewer.go_to(slot, Some((y - 60.0).max(0.0)));
        let overlay = overlay_rect(&viewer, slot, rect).unwrap();
        assert_point_close(rect_center(overlay), on_screen(&viewer, slot, x, y), 0.01);
        let anchor = viewer.locate_strict(rect_center(overlay)).unwrap();
        assert_anchor_close(anchor, slot, x, y, 0.01);
    }
}

#[test]
fn overlay_alignment_ignores_tile_resolution_and_moving_it_requests_no_tiles() {
    let mut order = PageOrder::default();
    order.reset(GEOMETRY_PAGES.len() as u32);
    let mut viewer = viewer_in_order(&order);
    viewer.set_scale_factor(1.25);
    viewer.zoom_to(1.25, None);
    render_until_complete(&mut viewer);
    viewer.go_to(0, Some(480.0));
    let anchor = on_screen(&viewer, 0, 90.0, 552.0);
    viewer.zoom_to(2.0, Some(anchor));

    let mut marker = GEOMETRY_RECTS[0];
    let before = overlay_rect(&viewer, 0, marker).unwrap();
    let wanted = viewer.wanted(0..0);
    assert!(!wanted.tiles.is_empty());
    assert!(viewer.fallback_scale(0).is_some());
    assert!(viewer.fallback_bytes > 0);
    assert_eq!(overlay_rect(&viewer, 0, marker), Some(before));

    render_until_complete(&mut viewer);
    assert!(viewer.fallback_scale(0).is_none());
    assert_eq!(overlay_rect(&viewer, 0, marker), Some(before));

    let stable = viewer.wanted(0..0);
    let tiles = viewer.tiles.len();
    let received = viewer.received;
    marker.x0 += 10.0;
    marker.x1 += 10.0;
    assert_ne!(overlay_rect(&viewer, 0, marker), Some(before));
    let moved = viewer.wanted(0..0);
    assert_eq!(moved, stable);
    assert_eq!(viewer.tiles.len(), tiles);
    assert_eq!(viewer.received, received);
    assert_eq!(
        moved.tiles.len(),
        0,
        "moving only the overlay rendered new tiles"
    );
}

#[test]
fn resize_and_zoom_keep_the_last_rendered_scale() {
    let mut viewer = viewer(3);
    render_until_complete(&mut viewer);

    let rendered = viewer.device_scale().to_bits();
    let top = viewer.scroll_y;
    let bottom = top + viewer.viewport.height as f64;
    let (cols, rows) = viewer.tile_range(0, f32::from_bits(rendered), top, bottom);
    let retained = TileKey {
        page: 0,
        scale: rendered,
        col: cols.clone().next().unwrap(),
        row: rows.clone().next().unwrap(),
    };
    assert!(viewer.tiles.contains(&retained));

    for width in [820.0, 840.0, 860.0, 880.0] {
        viewer.set_viewport(Size::new(width, 600.0));
    }
    viewer.zoom_by(1.1, None);
    viewer.zoom_by(1.1, None);

    assert_eq!(viewer.stale_scales, [rendered]);
    assert_eq!(viewer.fallback_scale(0), Some(f32::from_bits(rendered)));

    let wanted = viewer.wanted(0..0);
    assert!(!wanted.tiles.is_empty());
    assert!(viewer.fallback_bytes > 0);

    viewer.insert_tile(
        wanted.tiles[0],
        Bitmap {
            width: 1,
            height: 1,
            rgba: vec![255; 4],
        },
    );
    assert!(viewer.tiles.contains(&retained));

    render_until_complete(&mut viewer);
    assert!(viewer.stale_scales.is_empty());
    assert_eq!(viewer.fallback_bytes, 0);
    assert!(viewer.tile_bytes <= viewer.tile_budget());
}

#[test]
fn a_partial_new_scale_does_not_hide_a_complete_fallback() {
    let mut viewer = viewer(3);
    render_until_complete(&mut viewer);
    let rendered = viewer.device_scale().to_bits();

    viewer.zoom_by(1.1, None);
    let wanted = viewer.wanted(0..0);
    viewer.insert_tile(
        wanted.tiles[0],
        Bitmap {
            width: 1,
            height: 1,
            rgba: vec![255; 4],
        },
    );
    viewer.zoom_by(1.1, None);

    assert_eq!(viewer.stale_scales.len(), 2);
    assert_eq!(viewer.fallback_scale(0), Some(f32::from_bits(rendered)));
}

#[test]
fn partial_stale_tiles_yield_to_thumbnail_instead_of_splitting_page() {
    let mut viewer = viewer(3);
    viewer.set_viewport(Size::new(1200.0, 900.0));
    viewer.zoom_to(1.5, None);
    let first_wanted = viewer.wanted(0..0);
    assert!(
        first_wanted.tiles.len() > 1,
        "need multiple visible tiles to test partial coverage"
    );
    // Insert only the first tile at the initial scale, leaving other rows missing.
    let stale_scale = viewer.device_scale().to_bits();
    viewer.insert_tile(
        first_wanted.tiles[0],
        Bitmap {
            width: 1,
            height: 1,
            rgba: vec![255; 4],
        },
    );

    viewer.zoom_by(1.2, None);
    // Without a thumbnail, partial stale tiles still stand in to avoid blank white.
    assert_eq!(viewer.fallback_scale(0), Some(f32::from_bits(stale_scale)));

    // Once a thumbnail exists, partial stale coverage yields to it so the
    // page never paints a sharp/blurry split along a tile seam.
    viewer.insert_thumbnail(
        0,
        Bitmap {
            width: 64,
            height: 64,
            rgba: vec![255; 64 * 64 * 4],
        },
    );
    assert_eq!(viewer.fallback_scale(0), None);

    // Complete stale coverage still beats the thumbnail.
    for key in first_wanted.tiles.into_iter().skip(1) {
        if key.page == 0 {
            viewer.insert_tile(
                key,
                Bitmap {
                    width: 1,
                    height: 1,
                    rgba: vec![255; 4],
                },
            );
        }
    }
    assert_eq!(viewer.fallback_scale(0), Some(f32::from_bits(stale_scale)));
}

#[test]
fn double_page_wanted_finishes_target_page_before_sibling() {
    let mut viewer = viewer(6);
    viewer.set_viewport(Size::new(1400.0, 900.0));
    viewer.set_double_page(true);
    viewer.zoom_to(1.5, None);

    // Jumping to the right-hand page of a spread prioritizes all of its
    // visible tiles consecutively before starting its left-hand sibling.
    viewer.go_to_page(3);
    let wanted = viewer.wanted(0..0);
    let visible_pages: Vec<u32> = wanted
        .tiles
        .iter()
        .take(viewer.missing)
        .map(|key| key.page)
        .collect();
    let mut runs = Vec::new();
    for page in visible_pages {
        if runs.last() != Some(&page) {
            runs.push(page);
        }
    }
    assert_eq!(runs[0], 3);
    assert!(runs.contains(&2));
    assert_eq!(
        runs.iter().filter(|&&page| page == 3).count(),
        1,
        "target page tiles should not be interleaved with sibling tiles: {runs:?}"
    );
    assert_eq!(
        runs.iter().filter(|&&page| page == 2).count(),
        1,
        "sibling page tiles should stay grouped too: {runs:?}"
    );
}

#[test]
fn keeps_every_tile_the_view_needs_however_far_in() {
    const A4: PageSize = PageSize {
        width: 595.0,
        height: 842.0,
    };

    // Zoomed in, a view takes many more tiles than it has pixels for:
    // each is whole, however little of it shows. An A4 page at 300 % in
    // a window of the default size once needed more than was kept.
    for (page, size) in [(LETTER, (800.0, 600.0)), (A4, (915.0, 795.0))] {
        for zoom in [0.1, 1.0, 3.0, MAX_ZOOM] {
            let mut viewer = viewer_of(page, 40);

            viewer.set_viewport(Size::new(size.0, size.1));
            viewer.zoom_to(zoom, None);
            viewer.go_to_page(20);

            assert_eq!(render_until_complete(&mut viewer), 1, "{size:?} at {zoom}");
            assert!(viewer.is_complete());

            // Wherever the view comes to rest against the grid of
            // tiles, what it needs stays once rendered.
            for _ in 0..28 {
                viewer.scroll_by(0.0, 170.0);

                assert!(
                    render_until_complete(&mut viewer) <= 1,
                    "{size:?} at {zoom}"
                );
            }
        }
    }
}

#[test]
fn zooming_keeps_the_point_under_the_cursor() {
    let mut viewer = viewer(10);

    viewer.go_to_page(4);

    let cursor = Point::new(300.0, 250.0);
    let before = viewer.locate(cursor).unwrap();

    viewer.zoom_by(2.5, Some(cursor));

    let after = viewer.locate(cursor).unwrap();

    assert_eq!(viewer.fit(), Fit::Manual);
    assert_eq!(after.page, before.page);
    assert!((after.x - before.x).abs() < 1.0, "{before:?} -> {after:?}");
    assert!((after.y - before.y).abs() < 1.0, "{before:?} -> {after:?}");
}

#[test]
fn single_page_corners_reach_center_and_stay_at_the_zoom_anchor() {
    let mut viewer = viewer(1);
    let center = Point::new(400.0, 300.0);
    for (right, bottom) in [(false, false), (false, true), (true, false), (true, true)] {
        viewer.set_fit(Fit::Page);
        let rect = viewer.page_rect(0);
        assert!(rect.center().distance(center) < 2.0);
        let corner = |r: Rectangle| {
            Point::new(
                r.x + if right { r.width } else { 0.0 },
                r.y + if bottom { r.height } else { 0.0 },
            )
        };
        viewer.scroll_by(
            if right { 100000.0 } else { -100000.0 },
            if bottom { 100000.0 } else { -100000.0 },
        );
        for _ in 0..3 {
            assert!(corner(viewer.page_rect(0)).distance(center) < 2.0);
            viewer.zoom_by(1.25, Some(center));
        }
        assert!(corner(viewer.page_rect(0)).distance(center) < 2.0);
        assert!(!viewer.wanted(0..0).tiles.is_empty());
    }
}

#[test]
fn zoom_is_clamped() {
    let mut viewer = viewer(1);

    viewer.zoom_to(100.0, None);
    assert_eq!(viewer.zoom(), MAX_ZOOM);

    viewer.zoom_to(0.0, None);
    assert_eq!(viewer.zoom(), MIN_ZOOM);

    viewer.zoom_step(1);
    assert_eq!(viewer.zoom(), 0.25);
}

#[test]
fn advanced_zoom_retains_normal_default_and_bounds_large_drawing_tiles() {
    let mut viewer = viewer_of(
        PageSize {
            width: 3370.0,
            height: 2384.0,
        },
        2,
    );
    viewer.set_viewport(Size::new(1200.0, 800.0));
    viewer.set_scale_factor(2.0);
    viewer.zoom_to(100.0, None);
    assert_eq!(viewer.zoom(), MAX_ZOOM);
    viewer.zoom_step(1);
    assert_eq!(viewer.zoom(), MAX_ZOOM);

    viewer.set_high_zoom(true);
    assert_eq!(viewer.max_zoom(), EXTENDED_MAX_ZOOM);
    viewer.zoom_step(1);
    assert_eq!(viewer.zoom(), 10.0);
    viewer.zoom_to(200.0, None);
    assert_eq!(viewer.zoom(), EXTENDED_MAX_ZOOM);
    assert_eq!(viewer.zoom(), 128.0);
    viewer.zoom_step(1);
    assert_eq!(viewer.zoom(), EXTENDED_MAX_ZOOM);
    viewer.scroll_by(100_000.0, 100_000.0);
    let wanted = viewer.wanted(0..0);
    assert!(!wanted.tiles.is_empty());
    assert!(
        wanted.tiles.len() < 100,
        "only viewport and prefetch should be tiled"
    );
    for tile in wanted.tiles {
        let (width, height) = page_pixels(viewer.size(tile.page), tile.scale());
        assert!(u32::from(tile.col) * TILE < width);
        assert!(u32::from(tile.row) * TILE < height);
    }
    viewer.set_high_zoom(false);
    assert_eq!(viewer.max_zoom(), MAX_ZOOM);
    assert_eq!(viewer.zoom(), MAX_ZOOM);
    viewer.zoom_step(1);
    assert_eq!(viewer.zoom(), MAX_ZOOM);
}

#[test]
fn turning_off_scroll_inertia_is_immediate_and_ignores_trackpad_momentum() {
    let mut viewer = viewer(8);
    viewer.wheel_by(0.0, 240.0);
    assert!(viewer.scrolling());
    viewer.set_scroll_inertia(false);
    assert!(!viewer.scrolling());
    let start = viewer.scroll_y;
    viewer.wheel_by(0.0, 120.0);
    assert_eq!(viewer.scroll_y, start + 120.0);
    assert!(!viewer.scrolling());
    viewer.wheel_by_trackpad(0.0, 50.0, crate::motion::TrackpadScrollPhase::Direct);
    assert_eq!(viewer.scroll_y, start + 170.0);
    viewer.wheel_by_trackpad(0.0, 80.0, crate::motion::TrackpadScrollPhase::Momentum);
    viewer.end_trackpad_scroll(true);
    assert_eq!(viewer.scroll_y, start + 170.0);
    assert!(!viewer.scrolling());
    viewer.set_scroll_inertia(true);
    viewer.wheel_by(0.0, 120.0);
    assert!(viewer.scrolling());
}

#[test]
fn zoom_out_requests_exact_device_scale_and_ignores_superseded_tiles() {
    let mut viewer = viewer(4);
    viewer.set_scale_factor(1.25);
    viewer.zoom_to(2.7, None);
    let obsolete = viewer.wanted(0..0).tiles[0];
    viewer.zoom_to(0.41, None);
    let exact_scale = viewer.device_scale().to_bits();
    let request = viewer.wanted(0..0);
    assert!(request.tiles.iter().all(|key| key.scale == exact_scale));
    let count = viewer.tiles.len();
    let received = viewer.received;
    viewer.insert_tile(
        obsolete,
        Bitmap {
            width: 1,
            height: 1,
            rgba: vec![255; 4],
        },
    );
    assert_eq!(viewer.received, received + 1);
    assert_eq!(viewer.tiles.len(), count);
    assert!(render_until_complete(&mut viewer) <= 1);
    assert!(viewer.is_complete());
    assert!(viewer.stale_scales.is_empty());
}

#[test]
fn dragging_selects_text() {
    let mut viewer = viewer(2);

    viewer.insert_text(0, hello());

    // From the middle of "e" leftwards to before "h": dragging backwards.
    viewer.press(
        on_screen(&viewer, 0, 119.0, 106.0),
        Granularity::Char,
        false,
    );
    assert_eq!(viewer.selection(), None, "a click alone selects nothing");

    viewer.drag(on_screen(&viewer, 0, 95.0, 106.0));

    let (from, to, _) = viewer.selection().unwrap();
    let text = hello();
    let range = text::selected_range(&text, 0, &from, &to, Granularity::Char);

    assert_eq!(text.text(range), "he");
    assert_eq!(viewer.selection_rects(0).len(), 1);
    assert!(viewer.selection_rects(1).is_empty());

    viewer.clear_selection();
    assert_eq!(viewer.selection(), None);
}

#[test]
fn double_click_selects_a_word() {
    let mut viewer = viewer(1);

    viewer.insert_text(0, hello());
    viewer.press(
        on_screen(&viewer, 0, 125.0, 106.0),
        Granularity::Word,
        false,
    );

    let rects = viewer.selection_rects(0);

    assert_eq!(rects.len(), 1);
    assert_eq!((rects[0].x0, rects[0].x1), (100.0, 150.0));
}

#[test]
fn select_all_spans_the_document() {
    let mut viewer = viewer(7);

    viewer.select_all();

    let (from, to, _) = viewer.selection().unwrap();

    assert_eq!((from.page, to.page), (0, 6));
}

#[test]
fn text_shows_the_text_cursor() {
    let mut viewer = viewer(1);

    viewer.insert_text(0, hello());

    assert!(viewer.is_over_text(on_screen(&viewer, 0, 120.0, 106.0)));
    assert!(!viewer.is_over_text(on_screen(&viewer, 0, 400.0, 400.0)));
}

#[test]
fn finds_the_link_under_the_cursor() {
    let mut viewer = viewer(5);
    let over = on_screen(&viewer, 0, 120.0, 106.0);

    // Not before the page's text has come, and its links with it.
    assert_eq!(viewer.link_at(over), None);

    viewer.insert_text(0, linked());

    assert_eq!(
        viewer.link_at(over).map(|link| &link.target),
        Some(&Target::Page {
            page: 2,
            top: Some(300.0)
        })
    );
    assert_eq!(viewer.link_at(on_screen(&viewer, 0, 120.0, 130.0)), None);
}

#[test]
fn finds_the_highlight_comment_under_the_cursor() {
    let mut viewer = viewer(1);
    let over = on_screen(&viewer, 0, 120.0, 106.0);
    assert_eq!(viewer.comment_at(over), None);

    let mut text = Arc::into_inner(hello()).unwrap();
    text.comments.push(crate::engine::text::Comment {
        rect: Rect {
            x0: 100.0,
            y0: 100.0,
            x1: 150.0,
            y1: 112.0,
        },
        text: "核对这一段".into(),
    });
    viewer.insert_text(0, Arc::new(text));

    assert_eq!(
        viewer.comment_at(over).map(|comment| comment.text.as_ref()),
        Some("核对这一段")
    );
    assert_eq!(viewer.comment_target(over), Some((0, 0)));
    assert_eq!(viewer.comment_at(on_screen(&viewer, 0, 400.0, 400.0)), None);
}

#[test]
fn goes_to_a_place_on_a_page() {
    let mut viewer = viewer(5);

    viewer.go_to(2, Some(300.0));

    // The place is at the top of the view, under the usual gap.
    let place = on_screen(&viewer, 2, 0.0, 300.0);

    assert!((place.y - GAP).abs() < 1.0, "{place:?}");
    assert_eq!(viewer.current_page(), 2);

    // A place off the foot of the page is its foot, and no further.
    viewer.go_to(2, Some(5000.0));

    let foot = on_screen(&viewer, 2, 0.0, LETTER.height);

    assert!((foot.y - GAP).abs() < 1.0, "{foot:?}");
}

#[test]
fn resolve_link_top_avoids_clipping_page_top_while_revealing_deep_anchors() {
    // Landscape slide/manual page that fits completely in the viewport.
    let mut landscape = Viewer::default();
    landscape.set_viewport(Size::new(1000.0, 760.0));
    landscape.set_document(Arc::new(DocInfo {
        id: 1,
        path: PathBuf::new(),
        title: String::new(),
        pages: vec![
            PageSize {
                width: 1133.86,
                height: 637.79,
            };
            5
        ],
        outline: Vec::new(),
    }));
    landscape.set_fit(Fit::Width);
    assert_eq!(landscape.resolve_link_top(2, Some(117.28)), None);
    assert_eq!(landscape.resolve_link_top(2, Some(400.0)), None);

    // Tall portrait page: near-top heading keeps page top intact, deep anchor scrolls.
    let mut portrait = viewer(5);
    portrait.set_viewport(Size::new(1000.0, 760.0));
    portrait.set_fit(Fit::Width);
    assert_eq!(portrait.resolve_link_top(2, Some(52.0)), None);
    assert_eq!(portrait.resolve_link_top(2, Some(420.0)), Some(420.0));
}

#[test]
fn widget_tells_a_click_from_a_drag() {
    let viewer = viewer(10);
    let interactions = |events: &[Event]| -> Vec<Interaction> {
        let mut ui = iced_test::Simulator::with_size(
            iced::Settings::default(),
            Size::new(800.0, 600.0),
            view(&viewer, Palette::DARK, None, |interaction| interaction),
        );

        ui.point_at(Point::new(300.0, 200.0));
        ui.simulate(events.iter().cloned());
        ui.into_messages().collect()
    };
    let clicks = |events: &[Event]| -> Vec<Point> {
        interactions(events)
            .into_iter()
            .filter_map(|interaction| match interaction {
                Interaction::Clicked { at } => Some(at),
                _ => None,
            })
            .collect()
    };

    let press = Event::Mouse(mouse::Event::ButtonPressed(Button::Left));
    let release = Event::Mouse(mouse::Event::ButtonReleased(Button::Left));
    let move_to = |x, y| {
        Event::Mouse(mouse::Event::CursorMoved {
            position: Point::new(x, y),
        })
    };

    // A hand is not perfectly still: the click is where it pressed.
    assert_eq!(
        interactions(&[press.clone(), move_to(302.0, 201.0), release.clone()])[2..],
        [
            Interaction::Released,
            Interaction::Clicked {
                at: Point::new(300.0, 200.0)
            }
        ]
    );

    // A drag is not a click, wherever it ends.
    assert_eq!(
        clicks(&[
            press.clone(),
            move_to(340.0, 260.0),
            move_to(300.0, 200.0),
            release.clone()
        ]),
        []
    );

    // Nor is the second press of a double click, which selects a word.
    assert_eq!(
        clicks(&[
            press.clone(),
            release.clone(),
            press.clone(),
            release.clone()
        ])
        .len(),
        1
    );

    // Nor a press with Shift, which extends the selection.
    assert_eq!(
        clicks(&[
            Event::Keyboard(keyboard::Event::ModifiersChanged(
                keyboard::Modifiers::SHIFT
            )),
            press,
            release
        ]),
        []
    );
}

#[test]
fn single_page_wheel_zooms_at_cursor_but_pixel_scrolling_still_pans() {
    let mut viewer = viewer(1);
    let point = Point::new(420.0, 250.0);
    let mut ui = iced_test::Simulator::with_size(
        iced::Settings::default(),
        Size::new(800.0, 600.0),
        view(&viewer, Palette::DARK, None, |interaction| interaction),
    );
    ui.point_at(point);
    ui.simulate([Event::Mouse(mouse::Event::WheelScrolled {
        delta: ScrollDelta::Lines { x: 0.0, y: -1.0 },
    })]);
    assert!(
        matches!(ui.into_messages().next(), Some(Interaction::Scrolled { dy, .. }) if dy > 0.0)
    );

    viewer.set_wheel_zoom_default(true);
    let mut ui = iced_test::Simulator::with_size(
        iced::Settings::default(),
        Size::new(800.0, 600.0),
        view(&viewer, Palette::DARK, None, |interaction| interaction),
    );
    ui.point_at(point);
    for delta in [
        ScrollDelta::Lines { x: 0.0, y: 1.0 },
        ScrollDelta::Lines { x: 0.0, y: -1.0 },
        ScrollDelta::Pixels { x: 3.0, y: 12.0 },
    ] {
        ui.simulate([Event::Mouse(mouse::Event::WheelScrolled { delta })]);
    }
    let events: Vec<_> = ui.into_messages().collect();
    assert!(matches!(events[..], [
        Interaction::Zoomed { factor: up, at: a },
        Interaction::Zoomed { factor: down, at: b },
        Interaction::TrackpadScrolled { dx: -3.0, dy: -12.0 }
    ] if up > 1.0 && down < 1.0 && a == point && b == point));
}

#[test]
fn trackpad_pixel_scroll_reuses_wheel_bounce_ignores_wheel_zoom_default_and_handles_shift() {
    let mut viewer = viewer(5);
    viewer.set_wheel_zoom_default(true);
    let mut ui = iced_test::Simulator::with_size(
        iced::Settings::default(),
        Size::new(800.0, 600.0),
        view(&viewer, Palette::DARK, None, |interaction| interaction),
    );
    let point = Point::new(400.0, 300.0);
    ui.point_at(point);
    ui.simulate([
        // Plain trackpad scroll still pans even when wheel_zoom_default is enabled.
        Event::Mouse(mouse::Event::WheelScrolled {
            delta: ScrollDelta::Pixels { x: 4.0, y: -18.0 },
        }),
        // Shift + horizontal trackpad delta (macOS remaps Shift+scroll to x) keeps panning horizontally.
        Event::Keyboard(keyboard::Event::ModifiersChanged(
            keyboard::Modifiers::SHIFT,
        )),
        Event::Mouse(mouse::Event::WheelScrolled {
            delta: ScrollDelta::Pixels { x: 10.0, y: 0.0 },
        }),
        // Shift + vertical delta also maps to horizontal pan.
        Event::Mouse(mouse::Event::WheelScrolled {
            delta: ScrollDelta::Pixels { x: 0.0, y: -12.0 },
        }),
    ]);
    let events: Vec<_> = ui.into_messages().collect();
    assert!(matches!(
        events[..],
        [
            Interaction::TrackpadScrolled { dx: -4.0, dy: 18.0 },
            Interaction::TrackpadScrolled { dx: -10.0, dy: 0.0 },
            Interaction::TrackpadScrolled { dx: 12.0, dy: 0.0 },
        ]
    ));
}

#[test]
fn fractional_line_wheel_uses_direct_trackpad_scrolling() {
    let mut viewer = viewer(5);
    let point = Point::new(400.0, 300.0);
    let step = crate::ui::content_wheel_step(600.0);
    let mut ui = iced_test::Simulator::with_size(
        iced::Settings::default(),
        Size::new(800.0, 600.0),
        view(&viewer, Palette::DARK, None, |interaction| interaction),
    );
    ui.point_at(point);
    ui.simulate([
        Event::Mouse(mouse::Event::WheelScrolled {
            delta: ScrollDelta::Lines { x: 0.0, y: -0.25 },
        }),
        Event::Mouse(mouse::Event::WheelScrolled {
            delta: ScrollDelta::Lines { x: 0.4, y: 0.0 },
        }),
        Event::Mouse(mouse::Event::WheelScrolled {
            delta: ScrollDelta::Lines { x: 0.0, y: -1.0 },
        }),
    ]);
    let events: Vec<_> = ui.into_messages().collect();
    assert_eq!(
        events,
        [
            Interaction::TrackpadScrolled {
                dx: 0.0,
                dy: 0.25 * step,
            },
            Interaction::TrackpadScrolled {
                dx: -0.4 * crate::ui::content_wheel_step(800.0),
                dy: 0.0,
            },
            Interaction::TrackpadScrolled { dx: 0.0, dy: step },
        ]
    );

    viewer.set_wheel_zoom_default(true);
    let mut ui = iced_test::Simulator::with_size(
        iced::Settings::default(),
        Size::new(800.0, 600.0),
        view(&viewer, Palette::DARK, None, |interaction| interaction),
    );
    ui.point_at(point);
    ui.simulate([Event::Mouse(mouse::Event::WheelScrolled {
        delta: ScrollDelta::Lines { x: 0.0, y: -0.2 },
    })]);
    assert_eq!(
        ui.into_messages().collect::<Vec<_>>(),
        [Interaction::TrackpadScrolled {
            dx: 0.0,
            dy: 0.2 * step,
        }]
    );

    let mut ui = iced_test::Simulator::with_size(
        iced::Settings::default(),
        Size::new(800.0, 600.0),
        view(&viewer, Palette::DARK, None, |interaction| interaction),
    );
    ui.point_at(point);
    ui.simulate([Event::Mouse(mouse::Event::WheelScrolled {
        delta: ScrollDelta::Lines { x: 0.0, y: -1.0 },
    })]);
    assert!(matches!(
        ui.into_messages().next(),
        Some(Interaction::Zoomed { .. })
    ));

    // 1. Direct trackpad scrolling is 1:1 immediate in content, rubber-bands smoothly at top edge,
    //    and snaps back crisply on release.
    viewer.set_viewport(Size::new(800.0, 600.0));
    let start_y = viewer.scroll_y;
    viewer.wheel_by_trackpad(0.0, 40.0, crate::motion::TrackpadScrollPhase::Direct);
    assert!((viewer.scroll_y - (start_y + 40.0)).abs() < 0.01);
    assert!(!viewer.scrolling());
    viewer.wheel_by_trackpad(
        0.0,
        -(start_y as f32 + 40.0),
        crate::motion::TrackpadScrollPhase::Direct,
    );
    assert!(viewer.scroll_y.abs() < 0.01);

    for _ in 0..20 {
        viewer.wheel_by_trackpad(0.0, -10.0, crate::motion::TrackpadScrollPhase::Direct);
    }
    assert!(
        viewer.scroll_y < -20.0 && viewer.scroll_y > -60.0,
        "expected asymptotic rubber-band stretch, got {}",
        viewer.scroll_y
    );
    viewer.end_trackpad_scroll(false);
    assert!(viewer.scrolling());
    let mut now = std::time::Instant::now();
    for _ in 0..28 {
        now += std::time::Duration::from_millis(16);
        viewer.advance_scroll(now);
    }
    assert!(
        viewer.scroll_y.abs() < 0.5,
        "expected natural macOS snap-back within ~450ms, got {}",
        viewer.scroll_y
    );

    // 2. Under Fit Width (horizontal axis locked), diagonal vertical scrolls and short horizontal
    //    nudges do not wobble; only a long horizontal pull yields subtle feedback.
    viewer.set_fit(Fit::Width);
    for _ in 0..10 {
        viewer.wheel_by_trackpad(4.0, 18.0, crate::motion::TrackpadScrollPhase::Direct);
        assert!(viewer.scroll_x.abs() < 0.01);
    }
    viewer.wheel_by_trackpad(15.0, 0.0, crate::motion::TrackpadScrollPhase::Direct);
    assert!(
        viewer.scroll_x.abs() < 0.01,
        "short horizontal nudge under Fit Width should stay locked"
    );
    for _ in 0..6 {
        viewer.wheel_by_trackpad(12.0, 0.0, crate::motion::TrackpadScrollPhase::Direct);
    }
    assert!(
        viewer.scroll_x > 2.0 && viewer.scroll_x < 24.0,
        "expected subtle feedback on long horizontal pull, got {}",
        viewer.scroll_x
    );
    viewer.end_trackpad_scroll(false);
    assert!(viewer.scrolling());
}

#[test]
fn smart_zoom_toggles_between_fit_modes_and_restores_manual_zoom() {
    let mut viewer = viewer(4);
    viewer.set_viewport(Size::new(900.0, 700.0));
    viewer.set_fit(Fit::Width);
    let width_zoom = viewer.zoom();
    let center = Point::new(450.0, 350.0);

    // Tall portrait page: Fit::Width -> Fit::Page -> Fit::Width.
    viewer.smart_zoom(center);
    assert_eq!(viewer.fit(), Fit::Page);
    assert!(viewer.zoom() < width_zoom);

    viewer.smart_zoom(center);
    assert_eq!(viewer.fit(), Fit::Width);
    assert!((viewer.zoom() - width_zoom).abs() < 0.01);

    // Manual pinch zoom -> smart zoom restores Fit::Width.
    viewer.zoom_by(1.4, Some(center));
    assert_eq!(viewer.fit(), Fit::Manual);
    viewer.smart_zoom(center);
    assert_eq!(viewer.fit(), Fit::Width);
    assert!((viewer.zoom() - width_zoom).abs() < 0.01);
}

#[test]
fn mouse_press_follows_the_shell_cursor_when_an_older_move_is_still_remembered() {
    let viewer = viewer(2);
    let mut ui = iced_test::Simulator::with_size(
        iced::Settings::default(),
        Size::new(800.0, 600.0),
        view(&viewer, Palette::DARK, None, |interaction| interaction),
    );
    ui.point_at(Point::new(100.0, 80.0));
    ui.simulate([Event::Mouse(mouse::Event::CursorMoved {
        position: Point::new(100.0, 80.0),
    })]);
    // The shell cursor moved without another move event. A mouse press must
    // land there, not on the remembered event cursor.
    ui.point_at(Point::new(420.0, 260.0));
    ui.simulate([Event::Mouse(mouse::Event::ButtonPressed(
        mouse::Button::Left,
    ))]);

    let messages: Vec<Interaction> = ui.into_messages().collect();
    assert!(
        messages.iter().any(|message| matches!(
            message,
            Interaction::Pressed {
                at,
                pressure: None,
                ..
            } if *at == Point::new(420.0, 260.0)
        )),
        "mouse press did not stay on the shell cursor: {messages:?}"
    );
}

#[test]
fn widget_translates_input() {
    let viewer = viewer(10);
    let mut ui = iced_test::Simulator::with_size(
        iced::Settings::default(),
        Size::new(800.0, 600.0),
        view(&viewer, Palette::DARK, None, |interaction| interaction),
    );

    ui.point_at(Point::new(300.0, 200.0));
    ui.simulate([
        Event::Mouse(mouse::Event::ButtonPressed(Button::Left)),
        Event::Mouse(mouse::Event::CursorMoved {
            position: Point::new(340.0, 260.0),
        }),
        Event::Mouse(mouse::Event::ButtonReleased(Button::Left)),
        Event::Mouse(mouse::Event::WheelScrolled {
            delta: ScrollDelta::Lines { x: 0.0, y: -1.0 },
        }),
        Event::Keyboard(keyboard::Event::ModifiersChanged(
            keyboard::Modifiers::COMMAND,
        )),
        Event::Mouse(mouse::Event::WheelScrolled {
            delta: ScrollDelta::Lines { x: 0.0, y: 1.0 },
        }),
    ]);

    let messages: Vec<Interaction> = ui.into_messages().collect();

    assert_eq!(
        messages[..4],
        [
            Interaction::Pressed {
                at: Point::new(300.0, 200.0),
                granularity: Granularity::Char,
                extend: false,
                pressure: None,
            },
            Interaction::Dragged {
                at: Point::new(340.0, 260.0),
                pressure: None,
            },
            Interaction::Released,
            Interaction::Scrolled {
                dx: 0.0,
                dy: crate::ui::content_wheel_step(600.0),
            },
        ]
    );

    match messages[4] {
        Interaction::Zoomed { factor, at } => {
            assert!(factor > 1.0);
            assert_eq!(at, Point::new(300.0, 200.0));
        }
        other => panic!("expected a zoom, got {other:?}"),
    }
}

#[test]
fn wheel_zoom_default_inverts_plain_and_command_wheel() {
    let mut viewer = viewer(10);
    viewer.set_wheel_zoom_default(true);
    let mut ui = iced_test::Simulator::with_size(
        iced::Settings::default(),
        Size::new(800.0, 600.0),
        view(&viewer, Palette::DARK, None, |interaction| interaction),
    );

    ui.point_at(Point::new(300.0, 200.0));
    ui.simulate([
        Event::Mouse(mouse::Event::WheelScrolled {
            delta: ScrollDelta::Lines { x: 0.0, y: 1.0 },
        }),
        Event::Keyboard(keyboard::Event::ModifiersChanged(
            keyboard::Modifiers::COMMAND,
        )),
        Event::Mouse(mouse::Event::WheelScrolled {
            delta: ScrollDelta::Lines { x: 0.0, y: -1.0 },
        }),
    ]);

    let messages: Vec<Interaction> = ui.into_messages().collect();
    assert_eq!(messages.len(), 2);
    match messages[0] {
        Interaction::Zoomed { factor, at } => {
            assert!(factor > 1.0);
            assert_eq!(at, Point::new(300.0, 200.0));
        }
        other => panic!("expected plain wheel zoom, got {other:?}"),
    }
    assert_eq!(
        messages[1],
        Interaction::Scrolled {
            dx: 0.0,
            dy: crate::ui::content_wheel_step(600.0),
        }
    );
}

/// A search match 50pt wide at (100, `y`) on `page`.
fn found(page: u32, start: u32, y: f32) -> Match {
    Match {
        page,
        start,
        rects: vec![Rect {
            x0: 100.0,
            y0: y,
            x1: 150.0,
            y1: y + 12.0,
        }],
    }
}

/// Whether a match made by [`found`] is in comfortable view.
fn in_view(viewer: &Viewer, page: u32, y: f32) -> bool {
    let top = on_screen(viewer, page, 100.0, y).y as f64;
    let bottom = on_screen(viewer, page, 100.0, y + 12.0).y as f64;

    top >= REVEAL_TOP - 0.5 && bottom <= 600.0 - REVEAL_EDGE + 0.5
}

#[test]
fn search_goes_to_the_nearest_match_ahead() {
    let mut viewer = viewer(5);

    // A little way into the third page.
    viewer.go_to_page(2);
    viewer.scroll_by(0.0, 300.0);

    assert_eq!(viewer.begin_search(), 2);

    // Matches arrive from the reader's page on, then wrap round. The
    // first on this page has already scrolled past.
    viewer.add_matches(vec![found(2, 0, 100.0), found(2, 9, 500.0)]);
    viewer.add_matches(vec![found(4, 0, 50.0)]);
    viewer.add_matches(vec![found(0, 0, 50.0)]);
    viewer.finish_search();

    assert_eq!(viewer.match_count(), 4);
    assert_eq!(viewer.current_match(), Some(3));
    assert!(in_view(&viewer, 2, 500.0));

    viewer.step_match(1);
    assert_eq!(viewer.current_match(), Some(4));
    assert!(in_view(&viewer, 4, 50.0));

    viewer.step_match(1);
    assert_eq!(viewer.current_match(), Some(1), "wraps to the start");
    assert!(in_view(&viewer, 0, 50.0));

    viewer.step_match(-1);
    assert_eq!(viewer.current_match(), Some(4), "and back to the end");
    assert!(in_view(&viewer, 4, 50.0));
}

#[test]
fn search_wraps_when_no_match_lies_ahead() {
    let mut viewer = viewer(3);

    viewer.go_to_page(1);
    viewer.scroll_by(0.0, 300.0);
    viewer.begin_search();
    viewer.add_matches(vec![found(1, 0, 100.0)]);

    assert_eq!(viewer.current_match(), None, "it may yet turn up ahead");

    viewer.finish_search();

    assert_eq!(viewer.current_match(), Some(1));
    assert!(in_view(&viewer, 1, 100.0));
}

#[test]
fn refining_a_query_stays_on_its_match() {
    let mut viewer = viewer(3);

    viewer.begin_search();
    viewer.add_matches(vec![found(0, 0, 100.0), found(0, 5, 300.0)]);
    viewer.step_match(1);

    assert_eq!(viewer.current_match(), Some(2));

    let scroll = viewer.scroll_y;

    // The longer query still matches at both places.
    assert_eq!(viewer.begin_search(), 0);
    assert_eq!(viewer.match_count(), 0);

    viewer.add_matches(vec![found(0, 0, 100.0), found(0, 7, 300.0)]);

    assert_eq!(viewer.current_match(), Some(2));
    assert_eq!(viewer.scroll_y, scroll, "a match in view does not move");
}

#[test]
fn a_match_off_to_the_side_is_scrolled_to() {
    let mut viewer = viewer(1);

    viewer.zoom_to(4.0, None);
    viewer.scroll_by(-10_000.0, 0.0);
    viewer.begin_search();
    viewer.add_matches(vec![Match {
        page: 0,
        start: 0,
        rects: vec![Rect {
            x0: 500.0,
            y0: 30.0,
            x1: 540.0,
            y1: 42.0,
        }],
    }]);
    viewer.finish_search();

    let left = on_screen(&viewer, 0, 500.0, 30.0).x;
    let right = on_screen(&viewer, 0, 540.0, 30.0).x;

    assert!(left >= 0.0 && right <= 800.0, "{left}..{right}");
}

#[test]
fn presentation_fits_each_page_and_hides_the_scrollbar() {
    let mut viewer = Viewer::default();
    viewer.set_document(Arc::new(DocInfo {
        id: 1,
        path: PathBuf::new(),
        title: String::new(),
        pages: vec![
            LETTER,
            PageSize {
                width: 792.0,
                height: 612.0,
            },
            PageSize {
                width: 400.0,
                height: 1000.0,
            },
            PageSize {
                width: 400.0,
                height: 500.0,
            },
            PageSize {
                width: 1600.0,
                height: 900.0,
            },
        ],
        outline: Vec::new(),
    }));
    viewer.set_scale_factor(1.75);
    viewer.set_viewport(Size::new(1600.0, 900.0));
    viewer.set_presenting(true);

    for page in 0..5 {
        viewer.present_page(page);
        assert_eq!(viewer.current_page(), page);
        assert_eq!(viewer.fit(), Fit::Page);
        assert!(viewer.scrollbar().is_none());
        let rect = viewer.page_rect(page);
        assert!(rect.x >= 0.0 && rect.y >= 0.0, "{rect:?}");
        assert!(
            rect.x + rect.width <= viewer.viewport.width
                && rect.y + rect.height <= viewer.viewport.height,
            "{rect:?} does not fit {:?}",
            viewer.viewport
        );
        assert!(
            (rect.width - 1600.0).abs() < 1.0 || (rect.height - 900.0).abs() < 1.0,
            "{rect:?} does not fill the available page area"
        );
        assert!(
            ((viewer.viewport.width - rect.width) / 2.0 - rect.x).abs() < 1.0
                && ((viewer.viewport.height - rect.height) / 2.0 - rect.y).abs() < 1.0,
            "{rect:?} is not centered in {:?}",
            viewer.viewport
        );
        if page == 4 {
            assert!(rect.x.abs() < 1.0 && rect.y.abs() < 1.0, "{rect:?}");
            assert!(
                (rect.width - viewer.viewport.width).abs() < 1.0
                    && (rect.height - viewer.viewport.height).abs() < 1.0,
                "{rect:?} does not fill the viewport"
            );
        }
    }

    viewer.set_viewport(Size::new(1920.0, 1080.0));
    let rect = viewer.page_rect(4);
    assert_eq!(viewer.current_page(), 4);
    assert!(rect.x.abs() < 1.0 && rect.y.abs() < 1.0, "{rect:?}");
    assert!(
        (rect.width - 1920.0).abs() < 1.0 && (rect.height - 1080.0).abs() < 1.0,
        "{rect:?} does not fill the resized viewport"
    );
}

#[test]
fn widget_drags_the_scrollbar() {
    let viewer = viewer(100);
    let thumb = viewer.scrollbar().expect("content overflows");
    let mut ui = iced_test::Simulator::with_size(
        iced::Settings::default(),
        Size::new(800.0, 600.0),
        view(&viewer, Palette::DARK, None, |interaction| interaction),
    );

    // The expanded grip is outside the old thin track, but still drags.
    ui.point_at(Point::new(thumb.x - 8.0, thumb.y + 2.0));
    ui.simulate([
        Event::Mouse(mouse::Event::ButtonPressed(Button::Left)),
        Event::Mouse(mouse::Event::CursorMoved {
            position: Point::new(thumb.x + 2.0, 600.0),
        }),
    ]);

    let messages: Vec<Interaction> = ui.into_messages().collect();

    // Dragging to the bottom edge runs past the end of the track; the
    // viewer clamps it.
    match messages[..] {
        [Interaction::ScrolledTo { fraction }] => assert!(fraction >= 1.0, "{fraction}"),
        _ => panic!("expected one scroll, got {messages:?}"),
    }
}

#[test]
fn presentation_prefetches_previous_and_next_slides_at_exact_fit_scales() {
    let mut viewer = Viewer::default();
    viewer.set_scale_factor(1.5);
    viewer.set_viewport(Size::new(1920.0, 1080.0));
    viewer.set_document(Arc::new(DocInfo {
        id: 1,
        path: PathBuf::new(),
        title: String::new(),
        pages: vec![
            PageSize {
                width: 612.0,
                height: 792.0,
            },
            PageSize {
                width: 960.0,
                height: 540.0,
            },
            PageSize {
                width: 612.0,
                height: 792.0,
            },
            PageSize {
                width: 960.0,
                height: 540.0,
            },
        ],
        outline: Vec::new(),
    }));

    viewer.set_presenting(true);
    viewer.present_page(1);
    let wanted = viewer.wanted(0..0);

    // Current slide (1) comes first, then next slide (2), then previous slide (0).
    let mut seen_pages = Vec::new();
    for key in &wanted.tiles {
        if seen_pages.last() != Some(&key.page) {
            seen_pages.push(key.page);
        }
    }
    assert_eq!(seen_pages, [1, 2, 0]);

    // Deliver every requested tile (current + both adjacent slides).
    for key in wanted.tiles {
        viewer.insert_tile(
            key,
            Bitmap {
                width: TILE,
                height: TILE,
                rgba: vec![255; (TILE * TILE * 4) as usize],
            },
        );
    }

    // Stepping forward to slide 2 (different aspect ratio!) is immediately sharp with 0 missing tiles.
    viewer.present_page(2);
    let after_forward = viewer.wanted(0..0);
    assert!(viewer.is_complete(), "next slide should already be sharp");
    assert!(
        !after_forward.tiles.iter().any(|k| k.page == 2),
        "no visible tiles of slide 2 should need re-rendering"
    );
    assert!(
        after_forward.tiles.iter().any(|k| k.page == 3),
        "new next slide (3) should now be queued for prefetch"
    );

    // Stepping back to slide 1 (and back to slide 0) is also immediately sharp.
    viewer.present_page(1);
    let _ = viewer.wanted(0..0);
    assert!(viewer.is_complete());

    viewer.present_page(0);
    let after_back = viewer.wanted(0..0);
    assert!(viewer.is_complete(), "previous slide should still be sharp");
    assert!(!after_back.tiles.iter().any(|k| k.page == 0));
}

#[test]
fn offscreen_previous_page_annotations_do_not_corrupt_next_page_freehand_or_handles() {
    use crate::annotation::geometry::{NormPoint, PageView, VisPoint};
    use crate::annotation::model::{Annotation, AnnotationId, AnnotationStyle, Shape};
    use crate::annotation::pdf_sync::LoadedDocumentAnnotations;
    use crate::annotation::state::make_page_hit;
    use crate::annotation::tool::ToolId;
    use std::collections::HashMap;

    // 3-page widescreen deck matching `demo.pdf` (960x540 pt) so page 2 is not clamped by max_scroll.
    let mut viewer = Viewer::default();
    viewer.set_viewport(Size::new(900.0, 600.0));
    viewer.set_document(Arc::new(DocInfo {
        id: 1,
        path: PathBuf::from("deck.pdf"),
        title: String::new(),
        pages: vec![
            PageSize {
                width: 960.0,
                height: 540.0,
            },
            PageSize {
                width: 960.0,
                height: 540.0,
            },
            PageSize {
                width: 960.0,
                height: 540.0,
            },
        ],
        outline: Vec::new(),
    }));
    viewer.set_fit(Fit::Width);
    // Clicking page 2 in the sidebar lands at `scroll_y == page_bottom(0)`,
    // where `visible_pages()` still includes page 0 flush at `y + height == 0`.
    viewer.go_to_page(1);
    assert!(viewer.visible_pages().contains(&0));
    assert!(viewer.visible_pages().contains(&1));

    // Page 0 has a small freehand stroke; page 1 has a selected freehand wave.
    let p0_pts = (0..4)
        .map(|i| {
            let t = i as f32 / 3.0;
            (
                NormPoint::new(0.15 + 0.3 * t, 0.5 + 0.03 * (t * 6.0).sin()),
                0.5,
            )
        })
        .collect();
    let p1_pts = (0..120)
        .map(|i| {
            let t = i as f32 / 119.0;
            (
                NormPoint::new(0.12 + 0.45 * t, 0.65 + 0.04 * (t * 9.0).sin()),
                0.5,
            )
        })
        .collect();

    let mut pages = HashMap::new();
    pages.insert(
        0,
        vec![Annotation {
            id: AnnotationId(1),
            shape: Shape::Freehand { points: p0_pts },
            style: AnnotationStyle::default_freehand(),
            rotation: 0.0,
        }],
    );
    pages.insert(
        1,
        vec![Annotation {
            id: AnnotationId(2),
            shape: Shape::Freehand { points: p1_pts },
            style: AnnotationStyle::default_freehand(),
            rotation: 0.0,
        }],
    );

    let mut ann = AnnotationState::default();
    ann.load_document_annotations(LoadedDocumentAnnotations {
        pages,
        visible: true,
    });
    ann.mode_open = true;
    ann.active_tool = ToolId::Select;

    // Verify both exact flush (`scroll_y == page_bottom(0)`) and sub-pixel sliver
    // (`scroll_y` shifted up by 0.2 logical px so `rect.intersection` is `Some`
    // while `Rectangle::snap()` may still drop the sliver mesh in `iced_wgpu`).
    for (case_idx, nudge_y) in [0.0_f32, -0.2_f32].into_iter().enumerate() {
        viewer.go_to_page(1);
        if nudge_y != 0.0 {
            viewer.scroll_by(0.0, nudge_y);
        }
        let p1_rect = viewer.page_rect(1);
        let p1_size = Size::new(960.0, 540.0);
        let view1 = PageView::new(p1_rect, p1_size, 0, crate::engine::NormalizedCrop::FULL);
        let tf1 = view1.paper_frame();
        let click_at = view1.paper_norm_to_screen(NormPoint::new(0.12, 0.65));
        let hit = make_page_hit(1, view1, click_at);
        let _ = ann.pointer_down(hit, false);
        let _ = ann.pointer_up();
        assert_eq!(ann.selected(), Some((1, AnnotationId(2))));

        let mut order = PageOrder::default();
        order.reset(3);
        let edits = EditState::identity(3);
        let overlay = AnnotationOverlay {
            state: &ann,
            order: &order,
            edits: &edits,
        };

        let mut ui = iced_test::Simulator::with_size(
            iced::Settings::default(),
            Size::new(900.0, 600.0),
            view_with_annotations(
                &viewer,
                Palette::DARK,
                None,
                Some(overlay),
                HandInput::default(),
                |i| i,
            ),
        );
        let snap = ui.snapshot(&iced::Theme::Dark).expect("viewer snapshot");

        let stem = std::env::temp_dir().join(format!(
            "folio_offscreen_spike_regression_{}_{}",
            std::process::id(),
            case_idx
        ));
        let wgpu_png = stem.with_file_name(format!(
            "{}-wgpu.png",
            stem.file_name().unwrap().to_string_lossy()
        ));
        let skia_png = stem.with_file_name(format!(
            "{}-tiny-skia.png",
            stem.file_name().unwrap().to_string_lossy()
        ));
        let _ = std::fs::remove_file(&wgpu_png);
        let _ = std::fs::remove_file(&skia_png);
        let _ = snap.matches_image(&stem);

        let actual_path = if wgpu_png.exists() {
            &wgpu_png
        } else {
            &skia_png
        };
        let img = ::image::open(actual_path)
            .expect("decode rendered viewer PNG")
            .to_rgba8();
        let _ = std::fs::remove_file(&wgpu_png);
        let _ = std::fs::remove_file(&skia_png);

        // Simulator renders at scale_factor = 2.0.
        let scale = 2.0_f32;
        let sel_bounds = ann
            .selected_annotation()
            .unwrap()
            .visual_bounds(tf1, p1_size);
        let sel_tl = tf1.vis_to_screen(VisPoint::new(sel_bounds.x0, sel_bounds.y0));
        let sel_br = tf1.vis_to_screen(VisPoint::new(sel_bounds.x1, sel_bounds.y1));

        // 1. The white page area strictly above the selection box must have ZERO
        //    blue spike pixels shooting toward `(0, 0)`.
        let scan_x0 = ((p1_rect.x + 12.0) * scale) as u32;
        let scan_x1 = ((p1_rect.x + p1_rect.width - 12.0) * scale) as u32;
        let scan_y0 = ((p1_rect.y + 12.0) * scale) as u32;
        let scan_y1 = ((sel_tl.y - 16.0) * scale) as u32;
        let mut stray_blue = 0usize;
        for y in scan_y0..scan_y1 {
            for x in scan_x0..scan_x1 {
                let px = img.get_pixel(x, y).0;
                if px[2] as i32 - px[0] as i32 > 18 {
                    stray_blue += 1;
                }
            }
        }
        assert_eq!(
            stray_blue, 0,
            "case {case_idx}: found {stray_blue} stray blue spike pixels above selection box"
        );

        // 2. The bottom-right handle (Handle #4) must be rendered completely.
        let hx = (sel_br.x * scale) as u32;
        let hy = (sel_br.y * scale) as u32;
        let mut br_handle_blue = 0usize;
        for y in hy.saturating_sub(10)..=(hy + 10).min(img.height() - 1) {
            for x in hx.saturating_sub(10)..=(hx + 10).min(img.width() - 1) {
                let px = img.get_pixel(x, y).0;
                if px[2] as i32 - px[0] as i32 > 40 {
                    br_handle_blue += 1;
                }
            }
        }
        let cx = img.get_pixel(hx, hy).0;
        let br_handle_white_center = cx[0] > 240 && cx[1] > 240 && cx[2] > 240;
        assert!(
            br_handle_white_center && br_handle_blue >= 60,
            "case {case_idx}: bottom-right selection handle missing (white_center={br_handle_white_center}, blue_px={br_handle_blue})"
        );

        // 3. The rightmost tail of the freehand stroke must reach the right edge
        //    of its bounding box rather than terminating prematurely.
        let tail_pt = tf1.norm_to_screen(NormPoint::new(0.57, 0.65 + 0.04 * 9.0_f32.sin()));
        let tx = ((tail_pt.x - 6.0) * scale) as u32;
        let ty = (tail_pt.y * scale) as u32;
        let mut tail_ink = 0usize;
        for y in ty.saturating_sub(12)..=(ty + 12).min(img.height() - 1) {
            for x in tx.saturating_sub(6)..=(tx + 6).min(img.width() - 1) {
                let px = img.get_pixel(x, y).0;
                // Default freehand stroke is vivid blue/red/dark ink (far from white).
                if px[0] < 220 || px[1] < 220 || px[2] < 220 {
                    tail_ink += 1;
                }
            }
        }
        assert!(
            tail_ink >= 10,
            "case {case_idx}: right tail of freehand stroke was truncated (tail_ink={tail_ink})"
        );
    }
}

fn finish_page_step(viewer: &mut Viewer) {
    let Some(start) = viewer
        .page_scroll
        .as_ref()
        .map(|navigation| navigation.progress.started)
    else {
        return;
    };
    viewer.advance_scroll(start + std::time::Duration::from_millis(280));
}

#[test]
fn fit_width_and_fit_page_use_current_page_dimensions_on_mixed_size_pdf() {
    let mut viewer = Viewer::default();
    viewer.set_viewport(Size::new(1000.0, 700.0));
    viewer.set_document(Arc::new(DocInfo {
        id: 1,
        path: PathBuf::from("mixed.pdf"),
        title: "Mixed".into(),
        pages: vec![
            // Wide landscape page (2x width of page 1).
            PageSize {
                width: 1200.0,
                height: 600.0,
            },
            // Standard portrait page.
            PageSize {
                width: 600.0,
                height: 800.0,
            },
        ],
        outline: Vec::new(),
    }));

    // On page 0 (1200pt wide), Fit::Width fits page 0 to the viewport width.
    viewer.go_to_page(0);
    viewer.set_fit(Fit::Width);
    let zoom_p0_width = viewer.zoom();
    let rect_p0 = viewer.page_rect(0);
    assert!(
        (rect_p0.width - (1000.0 - 2.0 * MARGIN - SCROLLBAR_WIDTH)).abs() < 2.0,
        "page 0 should fill viewport width: {rect_p0:?}"
    );

    // Wheel scrolling onto the narrower page keeps the zoom already on screen.
    viewer.scroll_by(0.0, 20_000.0);
    assert!(
        (viewer.zoom() - zoom_p0_width).abs() < 0.001,
        "wheel scrolling should keep the current zoom, got {}",
        viewer.zoom()
    );

    // A whole-page jump zooms and scrolls together, then lands fitted to the destination.
    let scroll_before = viewer.scroll_y;
    viewer.animate_to_page(1);
    assert!(
        (viewer.zoom() - zoom_p0_width).abs() < 0.001,
        "zoom should stay put until the jump animation advances"
    );
    let started = viewer
        .page_scroll
        .as_ref()
        .expect("mixed-size jump animates")
        .progress
        .started;
    viewer.advance_scroll(started + std::time::Duration::from_millis(210));
    assert!(
        viewer.zoom() > zoom_p0_width + 0.05 && viewer.zoom() < zoom_p0_width * 1.8,
        "halfway zoom should be between the two page fits, got {}",
        viewer.zoom()
    );
    assert!(
        (viewer.scroll_y - scroll_before).abs() > 1.0,
        "scroll should move during the same animation"
    );
    viewer.advance_scroll(started + std::time::Duration::from_millis(420));
    assert!(viewer.is_fitted_to_current(Fit::Width));
    assert!(
        viewer.zoom() > zoom_p0_width * 1.8,
        "page 1 fit-width zoom ({}) should be ~2x page 0 ({zoom_p0_width})",
        viewer.zoom()
    );
    let rect_p1 = viewer.page_rect(1);
    assert!(
        (rect_p1.width - (1000.0 - 2.0 * MARGIN - SCROLLBAR_WIDTH)).abs() < 2.0,
        "page 1 should fill viewport width: {rect_p1:?}"
    );
    assert!(
        (rect_p1.center().x - 500.0).abs() < 8.0,
        "page 1 should be horizontally centered in viewport: {rect_p1:?}"
    );
    let fitted_narrow = viewer.zoom();
    // A wide page elsewhere gives the document horizontal scroll range.
    // Explicit fitted navigation must discard stale horizontal panning.
    viewer.scroll_x = 0.0;
    viewer.go_to_page(1);
    assert!((viewer.page_rect(1).center().x - 500.0).abs() < 2.0);
    viewer.scroll_x = 0.0;
    viewer.animate_to_page(1);
    let started = viewer.page_scroll.as_ref().unwrap().progress.started;
    viewer.advance_scroll(started + std::time::Duration::from_millis(500));
    assert!((viewer.page_rect(1).center().x - 500.0).abs() < 2.0);
    // Switching both ways must retain current page and center the spread/page.
    viewer.set_double_page(true);
    let left = viewer.page_rect(0);
    let right = viewer.page_rect(1);
    assert!(((left.x + right.x + right.width) / 2.0 - 500.0).abs() < 2.0);
    viewer.set_double_page(false);
    assert!((viewer.page_rect(1).center().x - 500.0).abs() < 2.0);
    viewer.step_page(-1);
    finish_page_step(&mut viewer);
    assert!(viewer.is_fitted_to_current(Fit::Width));
    assert!((viewer.zoom() - zoom_p0_width).abs() < 0.01);
    viewer.step_page(1);
    finish_page_step(&mut viewer);
    assert!((viewer.zoom() - fitted_narrow).abs() < 0.01);

    // Fit::Page on page 0 vs page 1 also uses each page's own dimensions.
    viewer.go_to_page(0);
    viewer.set_fit(Fit::Page);
    let zoom_p0_page = viewer.zoom();
    viewer.scroll_by(0.0, 20_000.0);
    assert!((viewer.zoom() - zoom_p0_page).abs() < 0.001);
    viewer.go_to_page(1);
    assert!(viewer.is_fitted_to_current(Fit::Page));
    let zoom_p1_page = viewer.zoom();
    assert!(
        (zoom_p0_page - zoom_p1_page).abs() > 0.01,
        "expected distinct Fit::Page zooms for 1200x600 ({zoom_p0_page}) vs 600x800 ({zoom_p1_page})"
    );

    // Double-page mode on a 3-page PDF: lone odd last page keeps normal spread scale
    // (does not jump to 2x width), and switching to double-page refits using the saved page.
    let mut odd = Viewer::default();
    odd.set_viewport(Size::new(1200.0, 800.0));
    odd.set_document(Arc::new(DocInfo {
        id: 2,
        path: PathBuf::from("odd.pdf"),
        title: "Odd".into(),
        pages: vec![
            PageSize {
                width: 600.0,
                height: 800.0,
            };
            3
        ],
        outline: Vec::new(),
    }));
    odd.set_double_page(true);
    odd.go_to_page(0);
    odd.set_fit(Fit::Width);
    let spread_zoom = odd.zoom();
    odd.scroll_by(0.0, 20_000.0);
    assert!((odd.zoom() - spread_zoom).abs() < 0.001);
    odd.go_to_page(2);
    assert!(
        (odd.zoom() - spread_zoom).abs() < 0.001,
        "odd last page in double-page mode should match normal spread zoom ({spread_zoom}), got {}",
        odd.zoom()
    );

    let mut mixed_spread = Viewer::default();
    mixed_spread.set_viewport(Size::new(1200.0, 800.0));
    mixed_spread.set_document(Arc::new(DocInfo {
        id: 3,
        path: PathBuf::from("mixed-spread.pdf"),
        title: "Mixed spread".into(),
        pages: vec![
            PageSize {
                width: 800.0,
                height: 600.0,
            },
            PageSize {
                width: 800.0,
                height: 600.0,
            },
            PageSize {
                width: 400.0,
                height: 600.0,
            },
            PageSize {
                width: 400.0,
                height: 600.0,
            },
        ],
        outline: Vec::new(),
    }));
    mixed_spread.set_double_page(true);
    mixed_spread.set_fit(Fit::Width);
    let wide_spread = mixed_spread.zoom();
    mixed_spread.scroll_by(0.0, 20_000.0);
    assert!((mixed_spread.zoom() - wide_spread).abs() < 0.001);
    mixed_spread.step_page(1);
    finish_page_step(&mut mixed_spread);
    assert!(mixed_spread.is_fitted_to_current(Fit::Width));
    assert!(
        mixed_spread.zoom() > wide_spread * 1.5,
        "a narrower spread should refit on a page step, wide {wide_spread}, got {}",
        mixed_spread.zoom()
    );

    // Clicking either page of a spread keeps the pair together and centered.
    mixed_spread.go_to_page(1);
    let left = mixed_spread.page_rect(0);
    let right = mixed_spread.page_rect(1);
    assert!(
        left.x >= -2.0 && right.x + right.width <= mixed_spread.viewport().width + 2.0,
        "both pages of the spread should stay on screen: {left:?} {right:?}"
    );
    let spread_center = (left.x + right.x + right.width) / 2.0;
    assert!(
        (spread_center - mixed_spread.viewport().width / 2.0).abs() < 8.0,
        "the spread should be centered, not page 1 alone: {left:?} {right:?}"
    );
    assert!(
        (right.center().x - mixed_spread.viewport().width / 2.0).abs() > 40.0,
        "page 1 should sit beside page 0, not in the middle: {right:?}"
    );
}

#[test]
fn clicked_small_bottom_page_stays_active_until_scrolled_out_of_viewport() {
    let mut viewer = Viewer::default();
    viewer.set_viewport(Size::new(800.0, 700.0));
    viewer.set_document(Arc::new(DocInfo {
        id: 1,
        path: PathBuf::from("mixed_tail.pdf"),
        title: "Mixed Tail".into(),
        pages: vec![
            PageSize {
                width: 600.0,
                height: 800.0,
            },
            PageSize {
                width: 600.0,
                height: 800.0,
            },
            PageSize {
                width: 400.0,
                height: 180.0,
            },
            PageSize {
                width: 400.0,
                height: 180.0,
            },
        ],
        outline: Vec::new(),
    }));
    viewer.set_fit(Fit::Width);
    // Scroll to the very bottom so pages 1, 2, and 3 are all visible,
    // while the 35%-of-viewport scanline still falls above the small last page.
    viewer.scroll_by(0.0, 10_000.0);
    let before_click = viewer.current_page();
    assert!(
        before_click < 3,
        "expected scroll heuristic to land above small last page, got {before_click}"
    );

    // Explicitly click inside the last page's viewport rect.
    let last_rect = viewer.page_rect(3);
    assert!(
        last_rect.y + last_rect.height > 0.0 && last_rect.y < 700.0,
        "last page should be visible at bottom: {last_rect:?}"
    );
    let click = Point::new(last_rect.center_x(), last_rect.center_y());
    assert_eq!(viewer.hit_page(click), Some(3));
    viewer.focus_page(3);
    assert_eq!(viewer.current_page(), 3);
    assert!(
        !viewer.is_fitted_to_current(Fit::Width),
        "narrow clicked page 3 should not report fitted to wide page 0's Fit::Width zoom"
    );

    // Clicking Fit::Width must fit to clicked page 3 and keep page 3 visible & active.
    viewer.set_fit(Fit::Width);
    assert_eq!(viewer.current_page(), 3);
    assert!(viewer.is_fitted_to_current(Fit::Width));
    let fitted_last = viewer.page_rect(3);
    assert!(
        (fitted_last.width - (800.0 - 2.0 * MARGIN - SCROLLBAR_WIDTH)).abs() < 2.0,
        "Fit::Width should fit clicked page 3 to viewport width: {fitted_last:?}"
    );
    assert!(
        fitted_last.y + fitted_last.height > 0.0 && fitted_last.y < 700.0,
        "clicked page 3 must remain visible after Fit::Width: {fitted_last:?}"
    );

    // Clicking Fit::Page must also fit to clicked page 3 and keep it active.
    viewer.set_fit(Fit::Page);
    assert_eq!(viewer.current_page(), 3);
    assert!(viewer.is_fitted_to_current(Fit::Page));

    // Small scroll up that still keeps page 3 partially in the viewport must NOT steal focus.
    viewer.scroll_by(0.0, -40.0);
    assert_eq!(
        viewer.current_page(),
        3,
        "pinned clicked page should stay active while still visible in viewport"
    );

    // Scroll far enough up that page 3 leaves the viewport completely: normal scroll tracking resumes.
    viewer.scroll_by(0.0, -2500.0);
    assert!(
        viewer.current_page() < 3,
        "once clicked page scrolls out of viewport, active page should follow scroll again"
    );
}

#[test]
fn idle_compaction_is_lossless_and_keeps_tile_geometry_ids_and_recency() {
    use iced_winit::graphics::image::{is_packed_rgba, load};
    use std::time::{Duration, Instant};
    let mut v = viewer(3);
    let key = TileKey {
        page: 0,
        col: 0,
        row: 0,
        scale: 1f32.to_bits(),
    };
    let pattern: Vec<u8> = (0..179 * 246 * 4).map(|i| (i % 251) as u8).collect();
    let new_image = || Bitmap {
        width: 179,
        height: 246,
        rgba: pattern.clone(),
    };
    v.insert_tile(key, new_image());
    v.insert_tile(TileKey { page: 1, ..key }, new_image());
    v.insert_thumbnail(1, new_image());
    let before = v.resident_cache();
    let oldest = *v.tiles.peek_lru().unwrap().0;
    assert!(v.compact_batch(Instant::now()).is_empty());
    let later = Instant::now() + Duration::from_secs(1);
    let batch = v.compact_batch(later);
    assert_eq!(batch.len(), 3);
    v.apply_packed(PackedImages::pack(batch));
    assert!(!v.compaction_pending());
    assert_eq!(*v.tiles.peek_lru().unwrap().0, oldest);
    assert_eq!(v.resident_cache(), before);
    for h in [&v.tiles.peek(&key).unwrap().handle, v.thumbnail(1).unwrap()] {
        assert!(is_packed_rgba(h));
        assert!(super::compact::bytes(h) < pattern.len() / 2);
        let decoded = load(h).unwrap();
        assert_eq!(decoded.dimensions(), (179, 246));
        assert_eq!(&decoded.as_raw()[..], &pattern);
    }
}

#[test]
fn late_compaction_cannot_replace_new_page_or_thumbnail() {
    use std::time::{Duration, Instant};
    let mut v = viewer(2);
    let key = TileKey {
        page: 0,
        col: 0,
        row: 0,
        scale: 1f32.to_bits(),
    };
    let bitmap = |value| Bitmap {
        width: 256,
        height: 128,
        rgba: vec![value; 256 * 128 * 4],
    };
    v.insert_tile(key, bitmap(255));
    v.insert_thumbnail(0, bitmap(255));
    let batch = v.compact_batch(Instant::now() + Duration::from_secs(1));
    v.insert_tile(key, bitmap(0));
    v.insert_thumbnail(0, bitmap(0));
    let before = v.resident_cache();
    v.apply_packed(PackedImages::pack(batch));
    assert_eq!(v.resident_cache(), before);
    assert!(v.compaction_pending());
}

#[test]
fn packed_cache_rejects_corrupt_dimensions_and_truncated_payloads() {
    use iced_winit::graphics::image::{load, pack_rgba};
    let raw = image::Handle::from_rgba(128, 128, vec![7; 128 * 128 * 4]);
    let image::Handle::Bytes(_, bytes) = pack_rgba(&raw, &mut Vec::new()).unwrap() else {
        panic!("expected compact bytes");
    };
    for cut in [8, 12, 15, 16, bytes.len() / 2] {
        assert!(load(&image::Handle::from_bytes(bytes[..cut].to_vec())).is_err());
    }
    let mut corrupt = bytes.to_vec();
    corrupt[8..16].fill(255);
    assert!(load(&image::Handle::from_bytes(corrupt)).is_err());
    assert!(
        pack_rgba(
            &image::Handle::from_rgba(512, 512, vec![0; 5]),
            &mut Vec::new()
        )
        .is_none()
    );
}

#[test]
fn compact_batch_is_bounded_and_does_not_retry_uncompressible_images() {
    use std::time::{Duration, Instant};
    let mut v = viewer(18);
    v.wanted_thumbnails(&(0..18).collect::<Vec<_>>());
    let mut state = 123456789u32;
    let random: Vec<_> = (0..512 * 512 * 4)
        .map(|_| {
            state ^= state << 13;
            state ^= state >> 17;
            state ^= state << 5;
            state as u8
        })
        .collect();
    v.insert_thumbnail(
        0,
        Bitmap {
            width: 512,
            height: 512,
            rgba: random,
        },
    );
    let later = Instant::now() + Duration::from_secs(5);
    let first = v.compact_batch(later);
    assert_eq!(first.len(), 1);
    v.apply_packed(PackedImages::pack(first));
    assert!(matches!(
        v.thumbnail(0).unwrap(),
        image::Handle::Rgba { .. }
    ));
    for page in 1..=17 {
        v.insert_thumbnail(
            page,
            Bitmap {
                width: 512,
                height: 1024,
                rgba: vec![255; 2 * 1024 * 1024],
            },
        );
    }
    assert_eq!(v.compact_batch(later).len(), 16);
    assert!(v.compaction_pending());
    assert_eq!(v.compact_batch(later).len(), 1);
    assert!(!v.compaction_pending());
}
