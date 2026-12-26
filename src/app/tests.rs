use super::*;
use crate::engine::tests::fixture_path;
use crate::ui::viewer::PageSnapshot;
use crate::ui::viewer::tests::on_screen;
use iced::advanced::image as iced_image;

#[cfg(windows)]
include!("document_output_tests.rs");

/// Runs updates until `done`, as the engine's wake-ups would.
fn settle(app: &mut App, done: impl Fn(&App) -> bool) {
    let deadline = Instant::now() + Duration::from_secs(20);

    while !done(app) {
        assert!(Instant::now() < deadline, "the view never settled");

        std::thread::sleep(Duration::from_millis(2));
        let _ = app.update(Message::Engine);
    }
}

fn settle_scroll(app: &mut App) {
    if app.tab.viewer.scrolling() {
        let _ = app.update(Message::Animate(
            Instant::now() + Duration::from_millis(500),
        ));
    }
}

fn settle_thumbnails(app: &mut App) {
    settle(app, |app| {
        (0..app.tab.viewer.page_count()).all(|page| app.tab.viewer.thumbnail(page).is_some())
    });
}

#[cfg(windows)]
#[test]
fn print_preview_loads_missing_thumbnails_with_sidebar_closed() {
    let (mut app, _) = App::boot(Options::default());
    app.sidebar.open = false;
    app.open(fixture_path());
    settle(&mut app, |app| app.document().is_some());
    let doc = app.document().unwrap().id;
    let page_count = app.tab.viewer.page_count();
    assert!(page_count > 1);
    assert!(app.tab.viewer.thumbnail(page_count - 1).is_none());

    app.show_dialog(dialog::Kind::Print);
    app.dialog.as_mut().unwrap().print = Some(dialog::print::State::new(
        doc,
        0,
        page_count,
        0,
        crate::preferences::PrintPreferences::default(),
    ));
    app.sync();
    settle_thumbnails(&mut app);
}

#[cfg(windows)]
#[test]
fn print_preview_clicks_sync_with_manual_input() {
    use dialog::print::{Message as Print, Scope};
    let (mut app, _) = App::boot(Options::default());
    app.open(fixture_path());
    settle(&mut app, |app| app.document().is_some());
    let doc = app.document().unwrap().id;
    app.show_dialog(dialog::Kind::Print);
    app.dialog.as_mut().unwrap().print =
        Some(dialog::print::State::new(doc, 0, 3, 0, Default::default()));
    app.dialog_motion = crate::motion::Tween::new(1.0);
    let size = iced::Size::new(1360.0, 870.0);
    let click = |app: &mut App, label: &'static str| {
        let mut ui = iced_test::Simulator::with_size(
            iced::Settings {
                default_font: crate::ui::font(),
                ..Default::default()
            },
            size,
            dialog::view(app, size),
        );
        ui.click(label).unwrap();
        let message = ui
            .into_messages()
            .find(|msg| {
                matches!(
                    msg,
                    Message::Dialog(dialog::Message::Print(Print::TogglePage(_)))
                )
            })
            .expect("thumbnail click");
        let _ = app.update(message);
    };
    click(&mut app, "3");
    let print = app.dialog.as_ref().unwrap().print.as_ref().unwrap();
    assert_eq!(print.scope, Scope::Range);
    assert_eq!(print.range, "3");
    let _ = app.update(Message::Dialog(dialog::Message::Print(Print::Range(
        "1-3".into(),
    ))));
    click(&mut app, "2");
    let print = app.dialog.as_ref().unwrap().print.as_ref().unwrap();
    assert_eq!(print.range, "1, 3");
    assert_eq!(print.pages(), [0, 2]);
    click(&mut app, "2");
    assert_eq!(
        app.dialog.as_ref().unwrap().print.as_ref().unwrap().range,
        "1-3"
    );
}

fn seed_thumbnails(app: &mut App) {
    for page in 0..app.tab.viewer.page_count() {
        app.tab.viewer.insert_thumbnail(
            page,
            engine::Bitmap {
                width: 1,
                height: 1,
                rgba: vec![page as u8 * 40, 99, 77, 255],
            },
        );
    }
}

fn assert_thumbnail_source(app: &App, slot: u32, source: u32) {
    let iced_image::Handle::Rgba { pixels, .. } = app.tab.viewer.thumbnail(slot).unwrap() else {
        panic!("expected rgba pixels");
    };
    assert_eq!(pixels[0], source as u8 * 40);
}

#[test]
fn reading_record_restores_through_the_app_open_lifecycle() {
    let record_path =
        std::env::temp_dir().join(format!("reading-app-roundtrip-{}.json", std::process::id()));
    let (mut first, _) = App::boot(Options::default());
    first.remember_reading = true;
    first.reading_path = Some(record_path.clone());
    first.open(fixture_path());
    settle(&mut first, |app| app.tab.viewer.document().is_some());
    let _ = first.update(Message::GoTo(1));
    let _ = first.update(Message::Viewer(Interaction::Panned { dx: 0.0, dy: 150.0 }));
    let _ = first.update(Message::Tick(Instant::now() + Duration::from_secs(5)));
    let expected = first.tab.viewer.reading_position();
    assert!(
        !record_path.exists(),
        "Reading operations must not write a record"
    );
    let _ = first.update(Message::WindowAction(WindowAction::Close));
    assert_eq!(
        crate::reading::Store::load(&record_path).get(&fixture_path()),
        Some(crate::reading::Progress::from(expected.clone()))
    );
    let (mut reopened, _) = App::boot(Options::default());
    reopened.remember_reading = true;
    reopened.reading_path = Some(record_path);
    reopened.open(fixture_path());
    settle(&mut reopened, |app| app.tab.viewer.document().is_some());
    assert_eq!(reopened.tab.viewer.reading_position().page, expected.page);
    assert!((reopened.tab.viewer.reading_position().top - expected.top).abs() < 0.1);
    for size in [Size::new(900.0, 700.0), Size::new(1100.0, 850.0)] {
        let _ = reopened.update(Message::Viewer(Interaction::Resized(size)));
        assert_eq!(reopened.tab.viewer.reading_position().page, expected.page);
    }
}

#[test]
fn user_reading_record_probe_when_requested() {
    if std::env::var_os("FOLIO_READING_PROBE").is_none() {
        return;
    }
    let dir = crate::preferences::directory().unwrap();
    let path = dir.join("reading.json");
    let raw: serde_json::Value = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
    for entry in raw["entries"].as_array().unwrap() {
        let file = PathBuf::from(entry["path"].as_str().unwrap());
        let saved = crate::reading::Store::load(&path)
            .get(&file)
            .expect("Existing user record must match its PDF");
        let (mut app, _) = App::boot(Options::default());
        app.remember_reading = true;
        app.reading_path = Some(path.clone());
        app.tab.reading_suppressed = true;
        app.open(file);
        app.tab.reading_suppressed = true;
        settle(&mut app, |app| app.tab.viewer.document().is_some());
        assert_eq!(app.tab.viewer.reading_position().page, saved.page);
        assert!((app.tab.viewer.reading_position().top - saved.top).abs() < 1.0);
        for size in [Size::new(1100.0, 850.0), Size::new(800.0, 600.0)] {
            let _ = app.update(Message::Viewer(Interaction::Resized(size)));
            assert_eq!(app.tab.viewer.reading_position().page, saved.page);
        }
        println!(
            "User record restored at page {}, offset {}",
            saved.page + 1,
            saved.top
        );
    }
}

#[test]
fn settings_and_file_menu_work_without_a_document() {
    let (mut app, _) = App::boot(Options::default());
    let _ = app.update(Message::ToggleMore);
    assert!(app.more_open);
    let _ = app.update(Message::ShowSettings);
    assert!(!app.more_open);
    assert_eq!(app.dialog.as_ref().unwrap().kind, dialog::Kind::Settings);
    let _ = app.update(Message::Dialog(crate::ui::dialog::Message::Confirm));
    assert!(!app.document_busy());
    let _ = app.update(Message::ShowAbout);
    assert_eq!(app.dialog.as_ref().unwrap().kind, dialog::Kind::About);
}

#[test]
fn middle_pan_takes_over_animations_tracks_the_mouse_and_clamps_each_axis() {
    for double in [false, true] {
        let (mut app, _) = App::boot(Options {
            sidebar: Some("hidden".into()),
            ..Options::default()
        });
        app.tab.viewer.set_document(Arc::new(engine::DocInfo {
            id: 1,
            path: PathBuf::new(),
            title: String::new(),
            pages: vec![
                engine::PageSize {
                    width: 612.0,
                    height: 792.0
                };
                30
            ],
            outline: Vec::new(),
        }));
        app.tab.order.reset(30);
        app.tab.viewer_order.reset(30);
        let _ = app.update(Message::SetReadingLayout(double));
        app.tab.viewer.zoom_to(3.0, None);
        app.tab.viewer.scroll_by(500.0, 500.0);
        app.tab.viewer.animate_to_page(20);
        let _ = app.update(Message::Viewer(Interaction::Panned { dx: 0.0, dy: 0.0 }));
        assert!(!app.tab.viewer.scrolling());
        assert!(app.view_transition.is_none());
        let before = app.tab.viewer.page_rect(0);
        let _ = app.update(Message::Viewer(Interaction::Panned {
            dx: -100.0,
            dy: -80.0,
        }));
        let after = app.tab.viewer.page_rect(0);
        assert!((after.x - before.x - 100.0).abs() < 1.0);
        assert!((after.y - before.y - 80.0).abs() < 1.0);
        app.tab.viewer.set_fit(Fit::Width);
        let before = app.tab.viewer.page_rect(0);
        let _ = app.update(Message::Viewer(Interaction::Panned {
            dx: 100000.0,
            dy: -100000.0,
        }));
        let at_top = app.tab.viewer.page_rect(0);
        assert_eq!(at_top.x, before.x, "a fitting horizontal axis stays still");
        assert!(at_top.y >= 0.0, "panning stops at the top boundary");
    }
}

#[test]
fn thumbnail_click_scrolls_in_reading_but_keeps_magic_move_from_organizer() {
    for double in [false, true] {
        let (mut app, _) = App::boot(Options {
            sidebar: Some("hidden".into()),
            ..Options::default()
        });
        app.tab.viewer.set_document(Arc::new(engine::DocInfo {
            id: 1,
            path: PathBuf::new(),
            title: String::new(),
            pages: vec![
                engine::PageSize {
                    width: 612.0,
                    height: 792.0
                };
                20
            ],
            outline: Vec::new(),
        }));
        app.tab.order.reset(20);
        app.tab.viewer_order.reset(20);
        app.tab.organizer.set_document(20);
        let _ = app.update(Message::SetReadingLayout(double));
        app.tab.viewer.go_to_page(0);
        let _ = app.update(Message::Sidebar(crate::ui::sidebar::Message::PageClicked {
            source: 12,
        }));
        assert_eq!(app.tab.view_mode, ViewMode::Reader);
        assert_eq!(app.tab.viewer.is_double_page(), double);
        assert_eq!(
            app.tab.viewer.current_page(),
            0,
            "the initial frame stays in place"
        );
        assert!(app.tab.viewer.scrolling());
        assert!(app.view_transition.is_none());
        let _ = app.update(Message::Animate(
            Instant::now() + Duration::from_millis(500),
        ));
        assert_eq!(app.tab.viewer.current_page(), 12);
        assert!(!app.tab.viewer.scrolling());
        let _ = app.update(Message::SetView(ViewMode::Organizer));
        let _ = app.update(Message::ToggleSidebar);
        let _ = app.update(Message::Sidebar(crate::ui::sidebar::Message::PageClicked {
            source: 3,
        }));
        assert_eq!(app.tab.view_mode, ViewMode::Reader);
        assert_eq!(app.tab.viewer.is_double_page(), double);
        assert_eq!(app.tab.viewer.current_page(), 3);
        assert!(!app.tab.viewer.scrolling());
        assert!(app.view_transition.is_some());
    }
}

#[test]
fn navigation_resolves_sources_against_loaded_order_and_preserves_slot_top() {
    let (mut app, _) = App::boot(Options {
        sidebar: Some("hidden".into()),
        window_size: Some(Size::new(1200.0, 800.0)),
        ..Options::default()
    });
    app.tab.viewer.set_document(Arc::new(engine::DocInfo {
        id: 1,
        path: PathBuf::new(),
        title: String::new(),
        pages: vec![
            engine::PageSize {
                width: 612.0,
                height: 792.0,
            };
            20
        ],
        outline: Vec::new(),
    }));
    app.tab.order.reset(20);
    app.tab.edits.reset(20);
    app.tab.viewer_order.reset(20);
    app.tab.order.move_source(3, 0);
    app.tab.viewer_order.move_source(12, 0);
    app.tab.viewer.set_viewport(Size::new(1200.0, 800.0));
    app.tab.viewer.go_to_page(0);
    assert_eq!(app.current_page(), 0);
    assert_eq!(app.current_source(), 12);

    app.navigate(navigation::Request {
        destination: navigation::Destination::Source(3),
        effect: navigation::Effect::Smooth,
        record: false,
    });
    assert_eq!(app.current_page(), 0);
    assert!(app.tab.viewer.scrolling());
    let _ = app.update(Message::Animate(
        Instant::now() + Duration::from_millis(500),
    ));
    assert_eq!(app.current_page(), 4);
    assert_eq!(app.current_source(), 3);
    assert!(!app.tab.viewer.scrolling());

    app.navigate(navigation::Request {
        destination: navigation::Destination::LoadedSlot {
            page: 4,
            top: Some(180.0),
        },
        effect: navigation::Effect::Immediate,
        record: false,
    });
    assert_eq!(app.current_page(), 4);
    assert!((app.tab.viewer.reading_position().top - 180.0).abs() < 0.01);

    app.navigate(navigation::Request {
        destination: navigation::Destination::Source(99),
        effect: navigation::Effect::Immediate,
        record: false,
    });
    assert_eq!(app.current_page(), 4);
    assert_eq!(app.current_source(), 3);
}

#[test]
fn passive_scroll_observation_refreshes_page_input_without_starting_navigation() {
    let (mut app, _) = App::boot(Options {
        sidebar: Some("hidden".into()),
        window_size: Some(Size::new(1200.0, 800.0)),
        ..Options::default()
    });
    app.tab.viewer.set_document(Arc::new(engine::DocInfo {
        id: 1,
        path: PathBuf::new(),
        title: String::new(),
        pages: vec![
            engine::PageSize {
                width: 612.0,
                height: 792.0,
            };
            20
        ],
        outline: Vec::new(),
    }));
    app.tab.order.reset(20);
    app.tab.edits.reset(20);
    app.tab.viewer_order.reset(20);
    app.tab.viewer.set_viewport(Size::new(1200.0, 800.0));
    app.tab.viewer.go_to_page(0);
    app.refresh_page_input();

    let _ = app.update(Message::Viewer(Interaction::ScrolledTo { fraction: 0.5 }));

    assert!(app.current_page() > 0);
    assert_eq!(app.tab.page_input, (app.current_page() + 1).to_string());
    assert!(!app.tab.viewer.scrolling());
    let expected = reader_wanted(&mut app.tab.viewer, &[]);
    assert_eq!(
        app.tab.last_wanted.as_ref().map(|(_, wanted)| wanted),
        Some(&expected)
    );
}

#[test]
fn animate_drains_pending_engine_events_before_sync() {
    let (mut app, _) = App::boot(Options {
        file: Some(fixture_path()),
        sidebar: Some("hidden".into()),
        ..Options::default()
    });
    settle(&mut app, |app| {
        app.document().is_some() && app.tab.viewer.is_complete()
    });

    let _ = app.update(Message::SetReadingLayout(true));
    let _ = app.update(Message::GoTo(2));
    assert!(app.tab.viewer.scrolling());

    let before_received = app.tab.viewer.wanted(0..0).received;

    // The worker also emits thumbnails and text. Those set `pending` without
    // increasing `received`, so keep draining until a tile actually lands.
    let frame = Instant::now() + Duration::from_millis(500);
    let deadline = Instant::now() + Duration::from_secs(5);
    let after_received = loop {
        assert!(
            Instant::now() < deadline,
            "engine should emit a tile after jumping"
        );
        while !app.tab.pending.load(Ordering::Acquire) {
            assert!(
                Instant::now() < deadline,
                "engine should emit events after jumping"
            );
            std::thread::sleep(Duration::from_millis(2));
        }
        let _ = app.update(Message::Animate(frame));
        let received = app.tab.viewer.wanted(0..0).received;
        if received > before_received {
            break received;
        }
    };
    assert!(!app.tab.viewer.scrolling());
    assert!(
        after_received > before_received,
        "Animate must drain pending engine tiles before sync ({after_received} <= {before_received})"
    );
}

#[test]
fn immersive_toggle_restores_sidebar_and_toasts_in_both_views() {
    let (mut app, _) = App::boot(Options::default());
    for mode in [ViewMode::Reader, ViewMode::Organizer] {
        app.set_view(mode);
        let sidebar = app.sidebar.open;
        let _ = app.update(Message::ToggleImmersive);
        assert!(app.immersive);
        assert!(app.toast.as_ref().unwrap().text.contains("已进入沉浸模式"));
        assert_eq!(app.sidebar.open, sidebar);
        let _ = app.update(Message::ToggleImmersive);
        assert!(!app.immersive);
        assert!(app.toast.as_ref().unwrap().text.contains("已退出沉浸模式"));
        assert_eq!(app.sidebar.open, sidebar);
        assert_eq!(app.tab.view_mode, mode);
    }
    let _ = app.update(Message::SetReadingLayout(true));
    assert_eq!(app.tab.view_mode, ViewMode::Reader);
    assert!(app.tab.viewer.is_double_page());
    let _ = app.update(Message::SetReadingLayout(false));
    assert!(!app.tab.viewer.is_double_page());
}

#[test]
fn presentation_starts_from_first_or_current_and_restores_reading_state() {
    for (from_current, expected) in [(false, 0), (true, 7)] {
        let (mut app, _) = App::boot(Options {
            sidebar: Some("hidden".into()),
            window_size: Some(Size::new(1200.0, 800.0)),
            ..Options::default()
        });
        app.tab.viewer.set_document(Arc::new(engine::DocInfo {
            id: 1,
            path: PathBuf::new(),
            title: String::new(),
            pages: vec![
                engine::PageSize {
                    width: 612.0,
                    height: 792.0,
                };
                20
            ],
            outline: Vec::new(),
        }));
        app.tab.order.reset(20);
        app.tab.viewer_order.reset(20);
        app.tab.viewer.set_viewport(Size::new(1200.0, 800.0));
        app.tab.viewer.set_double_page(true);
        app.tab.viewer.zoom_to(1.4, None);
        app.tab.viewer.go_to_page(7);
        let before = app.tab.viewer.reading_position();
        let _ = app.update(Message::ToggleImmersive);
        assert!(app.immersive);
        let modifiers = if from_current {
            keyboard::Modifiers::SHIFT
        } else {
            keyboard::Modifiers::default()
        };

        let _ = app.key_pressed(Key::Named(Named::F5), modifiers);

        assert!(app.presenting());
        assert!(app.immersive);
        assert_eq!(app.tab.view_mode, ViewMode::Reader);
        assert!(app.tab.viewer.is_presenting());
        assert!(!app.tab.viewer.is_double_page());
        assert_eq!(app.tab.viewer.fit(), Fit::Page);
        assert_eq!(app.tab.viewer.current_page(), expected);
        assert!(!app.presentation.as_ref().unwrap().cursor_visible);
        assert!(app.presentation.as_ref().unwrap().mouse_since.is_some());

        let _ = app.update(Message::WindowSize(Size::new(1200.0, 800.0)));
        let _ = app.update(Message::PresentationMouseMoved);
        assert!(!app.presentation.as_ref().unwrap().cursor_visible);

        app.presentation.as_mut().unwrap().mouse_since =
            Some(Instant::now() - presentation::PRESENTATION_CURSOR_SETTLE);
        let _ = app.update(Message::PresentationMouseMoved);
        assert!(app.presentation.as_ref().unwrap().cursor_visible);
        let since = app.presentation.as_ref().unwrap().mouse_since.unwrap();
        let _ = app.update(Message::Tick(since + Duration::from_millis(2999)));
        assert!(app.presentation.as_ref().unwrap().cursor_visible);
        let _ = app.update(Message::Tick(
            since + presentation::PRESENTATION_CURSOR_IDLE,
        ));
        assert!(!app.presentation.as_ref().unwrap().cursor_visible);

        let _ = app.update(Message::PresentationMouseMoved);
        assert!(app.presentation.as_ref().unwrap().cursor_visible);

        let _ = app.key_pressed(
            Key::Named(Named::ArrowRight),
            keyboard::Modifiers::default(),
        );
        assert_eq!(app.tab.viewer.current_page(), expected + 1);

        let _ = app.update(Message::Viewer(Interaction::PresentationStep(1)));
        assert_eq!(app.tab.viewer.current_page(), expected + 2);

        let _ = app.key_pressed(Key::Named(Named::End), keyboard::Modifiers::default());
        assert_eq!(app.tab.viewer.current_page(), 19);

        let sidebar = app.sidebar.open;
        app.more_open = true;
        for key in ["o", "p", "e", "b", "f", "r"] {
            let _ = app.key_pressed(Key::Character(key.into()), keyboard::Modifiers::COMMAND);
        }
        assert_eq!(app.tab.viewer.current_page(), 19);
        assert!(app.more_open);
        assert_eq!(app.sidebar.open, sidebar);
        assert!(app.dialog.is_none());
        assert!(!app.tab.find.open);
        assert!(!app.tab.edits.dirty());
        assert!(!app.document_busy());

        let _ = app.update(Message::Escape);

        assert!(!app.presenting());
        assert!(!app.tab.viewer.is_presenting());
        assert_eq!(app.tab.view_mode, ViewMode::Reader);
        assert!(app.tab.viewer.is_double_page());
        assert_eq!(app.tab.viewer.fit(), Fit::Manual);
        assert!(app.immersive);
        let after = app.tab.viewer.reading_position();
        assert_eq!(app.tab.viewer.current_page(), 19);
        assert_eq!(after.zoom, before.zoom);
        assert_eq!(after.fit, before.fit);
        assert_eq!(after.double, before.double);
    }
}

#[test]
fn shift_f5_uses_the_focused_organizer_page_and_escape_restores_organizer() {
    let (mut app, _) = App::boot(Options {
        sidebar: Some("hidden".into()),
        ..Options::default()
    });
    app.tab.viewer.set_document(Arc::new(engine::DocInfo {
        id: 1,
        path: PathBuf::new(),
        title: String::new(),
        pages: vec![
            engine::PageSize {
                width: 612.0,
                height: 792.0,
            };
            12
        ],
        outline: Vec::new(),
    }));
    app.tab.order.reset(12);
    app.tab.viewer_order.reset(12);
    app.tab.organizer.set_document(12);
    app.tab.view_mode = ViewMode::Organizer;
    let tab = &mut *app.tab;
    tab.organizer
        .select(5, keyboard::Modifiers::default(), &tab.order);

    let _ = app.key_pressed(Key::Named(Named::F5), keyboard::Modifiers::SHIFT);

    assert_eq!(app.tab.view_mode, ViewMode::Reader);
    assert_eq!(app.tab.viewer.current_page(), 5);
    let _ = app.key_pressed(
        Key::Named(Named::ArrowRight),
        keyboard::Modifiers::default(),
    );
    let _ = app.key_pressed(
        Key::Named(Named::ArrowRight),
        keyboard::Modifiers::default(),
    );
    assert_eq!(app.tab.viewer.current_page(), 7);
    let _ = app.update(Message::Escape);
    assert_eq!(app.tab.view_mode, ViewMode::Organizer);
    assert_eq!(app.tab.viewer.current_page(), 7);
    assert_eq!(app.tab.organizer.focused(), Some(7));
}

#[test]
fn shift_f5_after_reorder_uses_only_the_focused_source_in_a_multi_selection() {
    let (mut app, _) = App::boot(Options {
        file: Some(fixture_path()),
        sidebar: Some("hidden".into()),
        ..Options::default()
    });
    settle(&mut app, |app| {
        app.document().is_some() && app.tab.viewer.is_complete()
    });
    let _ = app.update(Message::SetView(ViewMode::Organizer));
    let opened = app.document().unwrap().id;
    let _ = app.update(Message::Organizer(crate::ui::organizer::Message::Drag {
        source: 0,
        slot: 2,
        scroll: 0.0,
        clone: false,
        commit: true,
    }));
    settle(&mut app, |app| {
        !app.document_busy() && app.document().is_some_and(|doc| doc.id != opened)
    });
    assert_eq!(app.tab.order.as_sources(), &[1, 2, 0]);
    assert_eq!(app.tab.viewer_order.as_sources(), &[1, 2, 0]);

    let _ = app.update(Message::SetView(ViewMode::Organizer));
    let _ = app.update(Message::Organizer(crate::ui::organizer::Message::Clicked {
        slot: 0,
        modifiers: keyboard::Modifiers::default(),
        double_click: false,
    }));
    let _ = app.update(Message::Organizer(crate::ui::organizer::Message::Clicked {
        slot: 2,
        modifiers: keyboard::Modifiers::COMMAND,
        double_click: false,
    }));
    assert_eq!(app.tab.organizer.selected.len(), 2);
    assert_eq!(app.tab.organizer.focused(), Some(0));
    let selected = app.tab.organizer.selected.clone();

    let _ = app.key_pressed(Key::Named(Named::F5), keyboard::Modifiers::SHIFT);

    assert_eq!(app.tab.viewer.current_page(), 2);
    assert_eq!(app.viewer_source(2), 0);
    assert_eq!(app.tab.organizer.selected, selected);
    let _ = app.key_pressed(Key::Named(Named::Home), keyboard::Modifiers::default());
    assert_eq!(app.tab.viewer.current_page(), 0);
    let _ = app.key_pressed(Key::Named(Named::End), keyboard::Modifiers::default());
    assert_eq!(app.tab.viewer.current_page(), 2);

    let _ = app.update(Message::Escape);

    assert_eq!(app.tab.view_mode, ViewMode::Organizer);
    assert_eq!(app.tab.viewer.current_page(), 2);
    assert_eq!(app.tab.organizer.focused(), Some(0));
    assert_eq!(app.tab.organizer.selected, [0].into());
}

#[test]
fn presentation_ignores_tab_and_queued_layout_changes_then_restores_reading() {
    for immersive in [false, true] {
        let (mut app, _) = App::boot(Options {
            sidebar: Some("hidden".into()),
            ..Options::default()
        });
        app.tab.viewer.set_document(Arc::new(engine::DocInfo {
            id: 1,
            path: PathBuf::new(),
            title: String::new(),
            pages: vec![
                engine::PageSize {
                    width: 612.0,
                    height: 792.0,
                };
                3
            ],
            outline: Vec::new(),
        }));
        app.tab.order.reset(3);
        app.tab.viewer_order.reset(3);
        app.tab.viewer.set_double_page(true);
        app.tab.viewer.zoom_to(1.75, None);
        app.tab.viewer.go_to_page(1);
        app.immersive = immersive;

        let _ = app.key_pressed(Key::Named(Named::F5), keyboard::Modifiers::default());
        assert!(app.presenting());
        assert!(app.immersive);
        assert!(app.tab.viewer.is_presenting());
        assert!(!app.tab.viewer.is_double_page());
        let page = app.tab.viewer.current_page();

        for status in [iced::event::Status::Ignored, iced::event::Status::Captured] {
            for _ in 0..2 {
                let message = escape(
                    iced_test::simulator::press_key(Key::Named(Named::Tab), None),
                    status,
                    app.window_rt.id,
                )
                .unwrap();
                assert!(
                    matches!(&message, Message::WindowInput { message, .. } if matches!(message.as_ref(), Message::ToggleImmersive))
                );
                let _ = app.update(message);
            }
        }
        let _ = app.update(Message::ToggleImmersive);
        let _ = app.update(Message::SetReadingLayout(true));
        let _ = app.update(Message::SetView(ViewMode::Organizer));

        assert!(app.presentation.is_some());
        assert!(app.tab.viewer.is_presenting());
        assert!(app.immersive);
        assert_eq!(app.tab.view_mode, ViewMode::Reader);
        assert!(!app.tab.viewer.is_double_page());
        assert_eq!(app.tab.viewer.current_page(), page);

        let _ = app.update(Message::Viewer(Interaction::PresentationStep(1)));
        let end_page = app.tab.viewer.current_page();
        assert_ne!(end_page, page);
        let message = escape(
            iced_test::simulator::press_key(Key::Named(Named::Escape), None),
            iced::event::Status::Captured,
            app.window_rt.id,
        )
        .unwrap();
        let _ = app.update(message);

        assert!(!app.presenting());
        assert!(!app.tab.viewer.is_presenting());
        assert_eq!(app.tab.view_mode, ViewMode::Reader);
        assert_eq!(app.immersive, immersive);
        assert!(app.tab.viewer.is_double_page());
        assert_eq!(app.tab.viewer.zoom(), 1.75);
        assert_eq!(app.tab.viewer.current_page(), end_page);
    }
}

#[test]
fn dialog_and_find_field_key_boundaries_preserve_baseline_dispatch() {
    let (mut app, _) = App::boot(Options {
        file: Some(fixture_path()),
        ..Options::default()
    });
    settle(&mut app, |app| app.document().is_some());
    app.show_dialog(dialog::Kind::Compress);
    let serial = app.jobs.dialog_serial;
    let _ = app.key_pressed(Key::Named(Named::Tab), keyboard::Modifiers::default());
    assert_eq!(app.jobs.dialog_serial, serial);
    assert!(!app.immersive);
    let tab = escape(
        iced_test::simulator::press_key(Key::Named(Named::Tab), None),
        iced::event::Status::Captured,
        app.window_rt.id,
    )
    .unwrap();
    let _ = app.update(tab);
    assert_eq!(app.jobs.dialog_serial, serial);
    assert!(!app.immersive);
    assert!(app.dialog.is_some());

    let sidebar = app.sidebar.open;
    app.more_open = true;
    for key in ["o", "p", "e", "b", "f", "r"] {
        let _ = app.key_pressed(Key::Character(key.into()), keyboard::Modifiers::COMMAND);
    }
    assert_eq!(app.jobs.dialog_serial, serial);
    assert_eq!(app.dialog.as_ref().unwrap().kind, dialog::Kind::Compress);
    assert_eq!(app.sidebar.open, sidebar);
    assert!(app.more_open);
    assert!(!app.tab.find.open);
    assert!(!app.tab.edits.dirty());

    let _ = app.key_pressed(Key::Named(Named::Escape), keyboard::Modifiers::default());
    assert_eq!(app.jobs.dialog_serial, serial + 1);
    let end = app.dialog_motion.started + Duration::from_millis(200);
    let _ = app.handle(Message::Animate(end));
    assert!(app.dialog.is_none());

    let _ = app.update(Message::Find(crate::app::FindMessage::Open));
    assert!(app.tab.find.open);
    let _ = app.key_pressed(Key::Named(Named::Tab), keyboard::Modifiers::default());
    assert!(!app.immersive);
    let tab = escape(
        iced_test::simulator::press_key(Key::Named(Named::Tab), None),
        iced::event::Status::Captured,
        app.window_rt.id,
    )
    .unwrap();
    let _ = app.update(tab);
    assert!(app.immersive);
    assert!(app.tab.find.open);

    let escape_message = escape(
        iced_test::simulator::press_key(Key::Named(Named::Escape), None),
        iced::event::Status::Captured,
        app.window_rt.id,
    )
    .unwrap();
    let _ = app.update(escape_message);
    assert!(!app.tab.find.open);
}

#[test]
fn baseline_dialog_escape_has_one_or_two_consumers_by_capture_status() {
    for (status, closes) in [
        (iced::event::Status::Ignored, 2),
        (iced::event::Status::Captured, 1),
    ] {
        let (mut app, _) = App::boot(Options {
            file: Some(fixture_path()),
            ..Options::default()
        });
        settle(&mut app, |app| app.document().is_some());
        app.show_dialog(dialog::Kind::Compress);
        let serial = app.jobs.dialog_serial;

        if matches!(status, iced::event::Status::Ignored) {
            let _ = app.key_pressed(Key::Named(Named::Escape), keyboard::Modifiers::default());
        }
        let message = escape(
            iced_test::simulator::press_key(Key::Named(Named::Escape), None),
            status,
            app.window_rt.id,
        )
        .unwrap();
        let _ = app.update(message);
        assert_eq!(app.jobs.dialog_serial, serial + closes);

        let end = app.dialog_motion.started + Duration::from_millis(200);
        let _ = app.handle(Message::Animate(end));
        assert!(app.dialog.is_none());
    }
}

#[test]
fn presentation_does_not_render_a_pending_toast() {
    let (mut app, _) = App::boot(Options {
        sidebar: Some("hidden".into()),
        window_size: Some(Size::new(1200.0, 800.0)),
        ..Options::default()
    });
    app.tab.viewer.set_document(Arc::new(engine::DocInfo {
        id: 1,
        path: PathBuf::new(),
        title: String::new(),
        pages: vec![engine::PageSize {
            width: 612.0,
            height: 792.0,
        }],
        outline: Vec::new(),
    }));
    app.tab.order.reset(1);
    app.tab.viewer_order.reset(1);
    let _ = app.key_pressed(Key::Named(Named::F5), keyboard::Modifiers::default());
    let hash =
        std::env::temp_dir().join(format!("folio-presentation-toast-{}", std::process::id()));
    let hash_file = std::env::temp_dir().join(format!(
        "folio-presentation-toast-{}-tiny-skia.sha256",
        std::process::id()
    ));
    if hash_file.exists() {
        std::fs::remove_file(&hash_file).unwrap();
    }
    let mut simulator = iced_test::Simulator::with_size(
        iced::Settings {
            default_font: ui::font(),
            ..iced::Settings::default()
        },
        Size::new(1200.0, 800.0),
        ui::view(&app),
    );
    simulator
        .snapshot(&app.theme())
        .unwrap()
        .matches_hash(&hash)
        .unwrap();
    drop(simulator);

    app.notify("must stay hidden", Tone::Info);
    assert!(app.toast.is_some());
    let mut simulator = iced_test::Simulator::with_size(
        iced::Settings {
            default_font: ui::font(),
            ..iced::Settings::default()
        },
        Size::new(1200.0, 800.0),
        ui::view(&app),
    );
    assert!(
        simulator
            .snapshot(&app.theme())
            .unwrap()
            .matches_hash(&hash)
            .unwrap()
    );
    std::fs::remove_file(hash_file).unwrap();
}

#[test]
fn v038_transition_snapshots_when_requested() {
    if std::env::var_os("FOLIO_V038_SNAPSHOTS").is_none() {
        return;
    }
    let (mut app, _) = App::boot(Options {
        file: Some(fixture_path()),
        sidebar: Some("hidden".into()),
        window_size: Some(Size::new(1360.0, 870.0)),
        ..Options::default()
    });
    settle(&mut app, |app| app.document().is_some());
    app.change_view(ViewMode::Organizer, None);
    app.view_transition = None;
    app.sync();
    settle_thumbnails(&mut app);
    app.palette = Palette::DARK;
    let directory = format!("target/v038-reviewed/{}", std::process::id());
    std::fs::create_dir_all(&directory).unwrap();
    for (from, to) in [(0, 1), (1, 0), (0, 2), (2, 0), (1, 2), (2, 1)] {
        let mode = |value| {
            if value == 2 {
                ViewMode::Organizer
            } else {
                ViewMode::Reader
            }
        };
        app.change_view(mode(from), (from != 2).then_some(from == 1));
        app.view_transition = None;
        app.motion.view = Tween::new(1.0);
        app.tab.viewer.go_to_start();
        app.sync();
        settle(&mut app, |app| {
            app.tab.view_mode == ViewMode::Organizer || app.tab.viewer.is_complete()
        });
        app.change_view(mode(to), (to != 2).then_some(to == 1));
        app.sync();
        settle(&mut app, |app| {
            app.tab.view_mode == ViewMode::Organizer || app.tab.viewer.is_complete()
        });
        let start = app.view_transition.as_ref().unwrap().progress.started;
        for elapsed in [0, 115, 230, 345, 500] {
            if elapsed != 0 {
                let _ = app.handle(Message::Animate(start + Duration::from_millis(elapsed)));
            }
            let mut simulator = iced_test::Simulator::with_size(
                iced::Settings {
                    default_font: ui::font(),
                    ..iced::Settings::default()
                },
                app.window_size,
                ui::view(&app),
            );
            simulator
                .snapshot(&app.theme())
                .unwrap()
                .matches_image(format!("{directory}/{from}-{to}-{elapsed}.png"))
                .unwrap();
        }
    }
}

#[test]
fn v037_visual_snapshots_when_requested() {
    if std::env::var_os("FOLIO_V037_SNAPSHOTS").is_none() {
        return;
    }
    let (mut app, _) = App::boot(Options {
        file: Some(fixture_path()),
        sidebar: Some("hidden".into()),
        ..Options::default()
    });
    settle(&mut app, |app| app.document().is_some());
    app.palette = Palette::DARK;
    let directory = format!("target/v037-reviewed/{}", std::process::id());
    std::fs::create_dir_all(&directory).unwrap();
    for (name, mode, double, immersive) in [
        ("single", ViewMode::Reader, false, false),
        ("double", ViewMode::Reader, true, false),
        ("immersive", ViewMode::Reader, true, true),
        ("organizer", ViewMode::Organizer, true, false),
    ] {
        app.set_view(mode);
        app.tab.viewer.set_double_page(double);
        app.immersive = false;
        app.toast = None;
        if immersive {
            let _ = app.update(Message::ToggleImmersive);
        }
        app.motion.view = Tween::new(1.0);
        app.view_transition = None;
        app.tab.viewer.set_viewport(if immersive {
            Size::new(1360.0, 870.0)
        } else {
            ui::page_view_size(Size::new(1360.0, 870.0), 0.0, None)
        });
        let tab = &mut *app.tab;
        tab.organizer.set_size(
            Size::new(1360.0, 768.0),
            tab.viewer.page_count(),
            &tab.order,
        );
        app.sync();
        settle(&mut app, |app| {
            if mode == ViewMode::Reader {
                app.tab.viewer.is_complete()
            } else {
                (0..app.tab.viewer.page_count())
                    .all(|page| app.tab.viewer.thumbnail(page).is_some())
            }
        });
        let mut simulator = iced_test::Simulator::with_size(
            iced::Settings {
                default_font: ui::font(),
                ..iced::Settings::default()
            },
            Size::new(1360.0, 870.0),
            ui::view(&app),
        );
        simulator
            .snapshot(&app.theme())
            .unwrap()
            .matches_image(format!("{directory}/{name}.png"))
            .unwrap();
    }
}

#[test]
fn external_drop_preview_snapshots_when_requested() {
    if std::env::var_os("FOLIO_IMPORT_SNAPSHOTS").is_none() {
        return;
    }
    let (mut app, _) = App::boot(Options {
        file: Some(fixture_path()),
        ..Options::default()
    });
    settle(&mut app, |app| app.document().is_some());
    settle_thumbnails(&mut app);
    for (zone, mode) in [
        (file_drop::Zone::Sidebar, ViewMode::Reader),
        (file_drop::Zone::Organizer, ViewMode::Organizer),
    ] {
        let _ = app.update(Message::SetView(mode));
        app.motion.view = Tween::new(1.0);
        app.motion.sidebar.value = if zone == file_drop::Zone::Sidebar {
            1.0
        } else {
            0.0
        };
        app.external_drop = file_drop::State {
            path: Some(PathBuf::from("example.png")),
            hovering: true,
            target: Some(file_drop::Target { zone, slot: 1 }),
            ..file_drop::State::default()
        };
        let mut ui = iced_test::Simulator::with_size(
            iced::Settings {
                default_font: ui::font(),
                ..iced::Settings::default()
            },
            Size::new(1360.0, 870.0),
            ui::view(&app),
        );
        ui.snapshot(&app.theme())
            .unwrap()
            .matches_image(format!("target/import-preview-reviewed/{zone:?}.png"))
            .unwrap();
    }
}

#[test]
fn switching_documents_offers_cancel_or_save_before_continuing() {
    let path = std::env::temp_dir().join(format!("folio-leave-{}.pdf", std::process::id()));
    std::fs::copy(fixture_path(), &path).unwrap();
    let (mut app, _) = App::boot(Options {
        file: Some(path.clone()),
        ..Options::default()
    });
    settle(&mut app, |app| app.document().is_some());
    let _ = app.update(Message::Rotate(1));
    settle(&mut app, |app| !app.document_busy());
    assert!(app.tab.edits.dirty());

    // Closing a dirty document offers Cancel or Save before closing.
    let _ = app.update(Message::CloseDocument);
    assert_eq!(app.dialog.as_ref().unwrap().kind, dialog::Kind::Leave);
    assert_eq!(app.document().unwrap().path, path);
    let _ = app.update(Message::Dialog(crate::ui::dialog::Message::Close));
    assert!(app.jobs.leave_action.is_none());
    assert!(app.tab.edits.dirty());
    let _ = app.update(Message::CloseDocument);
    let _ = app.update(Message::Dialog(crate::ui::dialog::Message::Leave(
        LeaveChoice::Save,
    )));
    settle(&mut app, |app| {
        !app.document_busy() && app.document().is_none()
    });
    assert!(!app.tab.edits.dirty());
    let saved = crate::engine::tests::open_path(path.clone());
    assert_eq!(
        saved.doc.pages[0],
        engine::PageSize {
            width: 792.0,
            height: 612.0
        }
    );
    drop(saved);
    std::fs::remove_file(path).unwrap();
}

#[test]
fn external_image_drop_previews_then_inserts_and_undoes_as_one_edit() {
    let (mut app, _) = App::boot(Options {
        file: Some(fixture_path()),
        ..Options::default()
    });
    settle(&mut app, |app| app.document().is_some());
    let bounds = Rectangle::new(Point::new(20.0, 158.0), Size::new(222.0, 500.0));
    let _ = app.update(Message::Sidebar(crate::ui::sidebar::Message::PagesFrame {
        size: bounds.size(),
        bounds,
        animating: false,
    }));
    settle_thumbnails(&mut app);
    seed_thumbnails(&mut app);
    let image_path =
        std::env::temp_dir().join(format!("folio-app-drop-{}.png", std::process::id()));
    image::RgbImage::from_pixel(100, 60, image::Rgb([20, 100, 210]))
        .save(&image_path)
        .unwrap();
    let id = app.document().unwrap().id;
    let point = Point::new(100.0, 160.0);
    let _ = app.handle(Message::FileHovered(image_path.clone()));
    let _ = app.handle(Message::ExternalPosition(Some(point)));
    assert_eq!(
        app.external_drop.target,
        Some(file_drop::Target {
            zone: file_drop::Zone::Sidebar,
            slot: 0
        })
    );
    assert_eq!(app.document().unwrap().id, id);
    assert!(!app.tab.edits.can_undo());
    assert_thumbnail_source(&app, 0, 0);
    let _ = app.update(Message::FileDropped(image_path.clone()));
    let _ = app.update(Message::FileDropped(fixture_path()));
    let _ = app.update(Message::ResolveFileDrop(Some(point)));
    settle(&mut app, |app| !app.document_busy());
    assert_eq!(app.tab.viewer.page_count(), 7);
    assert_eq!(app.tab.order.as_sources(), &[3, 4, 5, 6, 0, 1, 2]);
    assert!(app.tab.edits.dirty());
    assert_thumbnail_source(&app, 4, 0);
    let _ = app.update(Message::Undo);
    settle(&mut app, |app| !app.document_busy());
    assert_eq!(app.tab.order.as_sources(), &[0, 1, 2]);
    assert!(!app.tab.edits.dirty());
    assert!(!app.tab.edits.can_undo());
    let _ = app.update(Message::Redo);
    settle(&mut app, |app| !app.document_busy());
    assert_eq!(app.tab.viewer.page_count(), 7);
    assert!(app.tab.edits.dirty());
    std::fs::remove_file(image_path).unwrap();
}

#[test]
fn single_page_fit_width_button_resets_zoom_and_pan() {
    for (width, height) in [(400.0, 900.0), (1200.0, 400.0)] {
        let (mut app, _) = App::boot(Options::default());
        app.tab.viewer.set_viewport(Size::new(800.0, 600.0));
        app.tab.viewer.set_document(Arc::new(DocInfo {
            id: 1,
            path: PathBuf::new(),
            title: String::new(),
            pages: vec![engine::PageSize { width, height }],
            outline: Vec::new(),
        }));
        app.tab.viewer.zoom_by(3.0, Some(Point::new(270.0, 200.0)));
        for _ in 0..2 {
            app.tab.viewer.scroll_by(10000.0, 10000.0);
            let _ = app.handle(Message::Fit(Fit::Width));
            let rect = app.tab.viewer.page_rect(0);
            assert_eq!(app.tab.viewer.fit(), Fit::Width);
            assert!((rect.center_x() - 400.0).abs() < 1.1);
            assert!(rect.width > 700.0 && rect.width <= 800.0);
            if height > width {
                assert!(rect.y >= 0.0 && rect.y < 50.0);
            } else {
                assert!((rect.center_y() - 300.0).abs() < 1.1);
            }
        }
    }
}

#[test]
fn image_open_drop_undo_and_save_preserve_original() {
    let root = std::env::temp_dir().join(format!("folio-image-session-{}", std::process::id()));
    std::fs::create_dir_all(&root).unwrap();
    let source = root.join("scan.PNG");
    image::RgbImage::from_pixel(80, 40, image::Rgb([43, 67, 89]))
        .save(&source)
        .unwrap();
    let original = std::fs::read(&source).unwrap();
    let (mut app, _) = App::boot(Options {
        file: Some(fixture_path()),
        ..Options::default()
    });
    settle(&mut app, |a| a.document().is_some());
    let _ = app.update(Message::SetReadingLayout(true));
    let sidebar = app.sidebar.open;
    let _ = app.update(Message::DropAt {
        paths: vec![source.clone()],
        point: Some(Point::new(800., 400.)),
    });
    settle(&mut app, |a| a.document().is_some_and(|d| d.path == source));
    assert_eq!(app.tab.viewer.page_count(), 1);
    assert!(!app.tab.viewer.is_double_page() && !app.sidebar.open);
    assert_eq!(app.tab.viewer.fit(), Fit::Page);
    app.toast = None;
    let _ = app.update(Message::Save);
    assert!(app.toast.is_none() && app.tab.pending_job.is_none());
    let _ = app.update(Message::ToggleSidebar);
    let bounds = Rectangle::new(Point::new(20.0, 158.0), Size::new(222.0, 500.0));
    let _ = app.update(Message::Sidebar(crate::ui::sidebar::Message::PagesFrame {
        size: bounds.size(),
        bounds,
        animating: false,
    }));
    let _ = app.update(Message::DropAt {
        paths: vec![fixture_path()],
        point: Some(Point::new(100., 160.)),
    });
    settle(&mut app, |a| !a.document_busy());
    assert_eq!(app.tab.viewer.page_count(), 4);
    let _ = app.update(Message::Undo);
    settle(&mut app, |a| !a.document_busy());
    assert!(!app.tab.edits.dirty());
    let _ = app.update(Message::Redo);
    settle(&mut app, |a| !a.document_busy());
    assert!(app.tab.edits.dirty());
    let id = app.document().unwrap().id;
    let broken = root.join("broken.jpg");
    std::fs::write(&broken, b"invalid").unwrap();
    app.open(broken);
    settle(&mut app, |a| a.tab.opening.is_none());
    assert_eq!(app.document().unwrap().id, id);
    assert!(app.tab.edits.dirty());
    let _ = app.update(Message::Save);
    let serial = app.jobs.dialog_serial;
    let _ = app.update(Message::SaveTo {
        tab: app.active_tab_id,
        doc: id,
        serial,
        path: Some(source.clone()),
    });
    settle(&mut app, |a| !a.document_busy());
    assert!(app.tab.edits.dirty());
    assert_eq!(std::fs::read(&source).unwrap(), original);
    let pdf = root.join("combined.pdf");
    let _ = app.update(Message::SaveTo {
        tab: app.active_tab_id,
        doc: id,
        serial,
        path: Some(pdf.clone()),
    });
    settle(&mut app, |a| !a.document_busy());
    assert_eq!(app.document().unwrap().path, pdf);
    assert!(!app.tab.edits.dirty());
    app.open(pdf.clone());
    settle(&mut app, |a| a.tab.opening.is_none());
    assert_eq!(app.tab.viewer.page_count(), 4);
    assert_eq!(app.sidebar.open, sidebar);
    assert!(app.tab.viewer.is_double_page());
    assert_eq!(std::fs::read(source).unwrap(), original);
}

#[test]
fn failed_external_drop_preserves_document_and_history() {
    let (mut app, _) = App::boot(Options {
        file: Some(fixture_path()),
        organizer: true,
        ..Options::default()
    });
    settle(&mut app, |app| app.document().is_some());
    let bounds = Rectangle::new(Point::new(0.0, 102.0), Size::new(1360.0, 700.0));
    let _ = app.update(Message::Organizer(crate::ui::organizer::Message::Frame {
        size: bounds.size(),
        bounds,
        animating: false,
    }));
    let original = app.document().unwrap().id;
    let path = std::env::temp_dir().join(format!("folio-broken-drop-{}.pdf", std::process::id()));
    std::fs::write(&path, b"not a pdf").unwrap();
    let _ = app.update(Message::DropAt {
        paths: vec![path.clone()],
        point: Some(Point::new(200.0, 200.0)),
    });
    settle(&mut app, |app| !app.document_busy());
    assert_eq!(app.document().unwrap().id, original);
    assert_eq!(app.tab.viewer.page_count(), 3);
    assert!(!app.tab.edits.can_undo());
    assert!(!app.tab.edits.dirty());
    assert!(app.external_drop.target.is_none());
    assert!(matches!(app.toast.as_ref().unwrap().tone, Tone::Error));
    std::fs::remove_file(path).unwrap();
}

#[test]
fn dialogs_block_edit_shortcuts_and_ignore_stale_results() {
    let (mut app, _) = App::boot(Options {
        file: Some(fixture_path()),
        ..Options::default()
    });
    settle(&mut app, |app| app.document().is_some());
    app.show_dialog(dialog::Kind::Compress);
    let serial = app.jobs.dialog_serial;
    let doc = app.document().unwrap().id;
    let _ = app.key_pressed(Key::Character("r".into()), keyboard::Modifiers::COMMAND);
    assert!(!app.tab.edits.dirty());
    assert!(!app.document_busy());
    app.jobs.estimate_revision = 20;
    let _ = app.engine_event(engine::Event::RasterEstimated {
        doc,
        request: 19,
        bytes: Ok(123),
    });
    assert!(app.dialog.as_ref().unwrap().estimate.is_none());
    let _ = app.engine_event(engine::Event::RasterEstimated {
        doc,
        request: 20,
        bytes: Ok(456),
    });
    assert!(matches!(
        app.dialog.as_ref().unwrap().estimate,
        Some(Ok(456))
    ));
    let _ = app.handle(Message::Dialog(crate::ui::dialog::Message::Close));
    let _ = app.handle(Message::Dialog(crate::ui::dialog::Message::Destination {
        tab: app.active_tab_id,
        doc,
        serial,
        operation: dialog::Operation::Markdown,
        pages: None,
        path: Some(PathBuf::from("must-not-be-written.md")),
    }));
    assert!(!app.document_busy());
    let end = app.dialog_motion.started + Duration::from_millis(250);
    let _ = app.handle(Message::Animate(end));
    assert!(app.dialog.is_none());
    assert!(!app.dialog_motion.is_active(end));
}

#[test]
fn document_shortcuts_route_shared_business_and_edit_actions() {
    let (app, _) = App::boot(Options::default());
    let command = keyboard::Modifiers::COMMAND;
    let command_shift = command | keyboard::Modifiers::SHIFT;

    assert!(matches!(
        app.document_shortcut(&Key::Character("o".into()), command),
        Some(Message::OpenDialog)
    ));
    assert!(matches!(
        app.document_shortcut(&Key::Character("p".into()), command),
        Some(Message::Print)
    ));
    assert!(matches!(
        app.document_shortcut(&Key::Character("e".into()), command),
        Some(Message::Export)
    ));
    assert!(matches!(
        app.document_shortcut(&Key::Character("b".into()), command),
        Some(Message::ToggleSidebar)
    ));
    assert!(matches!(
        app.document_shortcut(&Key::Character("f".into()), command),
        Some(Message::Find(crate::app::FindMessage::Open))
    ));
    assert!(
        app.document_shortcut(&Key::Character("f".into()), keyboard::Modifiers::default())
            .is_none()
    );
    assert!(matches!(
        app.document_shortcut(&Key::Character("s".into()), command),
        Some(Message::Save)
    ));
    assert!(matches!(
        app.document_shortcut(&Key::Character("s".into()), command_shift),
        Some(Message::SaveAs)
    ));
    assert!(matches!(
        app.document_shortcut(&Key::Character("z".into()), command),
        Some(Message::Undo)
    ));
    assert!(matches!(
        app.document_shortcut(&Key::Character("z".into()), command_shift),
        Some(Message::Redo)
    ));
    assert!(matches!(
        app.document_shortcut(&Key::Character("r".into()), command),
        Some(Message::Rotate(1))
    ));
    assert!(matches!(
        app.document_shortcut(&Key::Character("r".into()), command_shift),
        Some(Message::Rotate(-1))
    ));
}

#[test]
fn shared_document_shortcuts_keep_reader_and_organizer_behavior() {
    for mode in [ViewMode::Reader, ViewMode::Organizer] {
        let (mut app, _) = App::boot(Options {
            file: Some(fixture_path()),
            ..Options::default()
        });
        settle(&mut app, |app| app.document().is_some());
        let _ = app.update(Message::SetView(mode));

        app.more_open = true;
        let _ = app.key_pressed(Key::Character("o".into()), keyboard::Modifiers::COMMAND);
        assert!(!app.more_open);
        let _ = app.key_pressed(Key::Character("p".into()), keyboard::Modifiers::COMMAND);
        assert!(!app.document_busy());

        let _ = app.key_pressed(Key::Character("e".into()), keyboard::Modifiers::COMMAND);
        assert_eq!(app.dialog.as_ref().unwrap().kind, dialog::Kind::Export);
        app.dialog = None;

        let sidebar = app.sidebar.open;
        let _ = app.key_pressed(Key::Character("b".into()), keyboard::Modifiers::COMMAND);
        assert_eq!(app.sidebar.open, !sidebar);

        let _ = app.key_pressed(Key::Character("f".into()), keyboard::Modifiers::COMMAND);
        assert_eq!(app.tab.view_mode, ViewMode::Reader);
        assert!(app.tab.find.open);
    }
}

#[test]
fn find_shortcuts_reuse_step_messages_and_preserve_shift_direction() {
    let (mut app, _) = App::boot(Options {
        file: Some(fixture_path()),
        ..Options::default()
    });
    settle(&mut app, |app| app.document().is_some());
    let _ = app.key_pressed(Key::Named(Named::F3), keyboard::Modifiers::default());
    assert!(app.tab.find.open);

    let matches = || {
        vec![
            engine::Match {
                page: 0,
                start: 0,
                rects: vec![engine::text::Rect {
                    x0: 100.0,
                    y0: 100.0,
                    x1: 150.0,
                    y1: 112.0,
                }],
            },
            engine::Match {
                page: 0,
                start: 1,
                rects: vec![engine::text::Rect {
                    x0: 100.0,
                    y0: 300.0,
                    x1: 150.0,
                    y1: 312.0,
                }],
            },
        ]
    };
    app.tab.viewer.add_matches(matches());
    app.tab.viewer.finish_search();
    assert_eq!(app.tab.viewer.current_match(), Some(1));

    let _ = app.key_pressed(Key::Named(Named::F3), keyboard::Modifiers::default());
    assert_eq!(app.tab.viewer.current_match(), Some(2));
    let _ = app.key_pressed(Key::Named(Named::F3), keyboard::Modifiers::SHIFT);
    assert_eq!(app.tab.viewer.current_match(), Some(1));
    let _ = app.key_pressed(Key::Character("g".into()), keyboard::Modifiers::COMMAND);
    assert_eq!(app.tab.viewer.current_match(), Some(2));
    let _ = app.key_pressed(Key::Named(Named::Enter), keyboard::Modifiers::default());
    assert_eq!(app.tab.viewer.current_match(), Some(1));

    app.modifiers = keyboard::Modifiers::SHIFT;
    let _ = app.handle(Message::Find(crate::app::FindMessage::Submit));
    assert_eq!(app.tab.viewer.current_match(), Some(2));
    app.modifiers = keyboard::Modifiers::default();
    let _ = app.handle(Message::Find(crate::app::FindMessage::Submit));
    assert_eq!(app.tab.viewer.current_match(), Some(1));

    let _ = app.update(Message::SetView(ViewMode::Organizer));
    let _ = app.key_pressed(Key::Character("g".into()), keyboard::Modifiers::COMMAND);
    assert_eq!(app.tab.view_mode, ViewMode::Reader);
    assert_eq!(app.tab.viewer.current_match(), Some(2));
    let _ = app.update(Message::SetView(ViewMode::Organizer));
    let _ = app.key_pressed(Key::Named(Named::F3), keyboard::Modifiers::default());
    assert_eq!(app.tab.view_mode, ViewMode::Reader);
    assert_eq!(app.tab.viewer.current_match(), Some(1));
    let _ = app.update(Message::SetView(ViewMode::Organizer));
    let _ = app.key_pressed(Key::Named(Named::Enter), keyboard::Modifiers::default());
    assert_eq!(app.tab.view_mode, ViewMode::Reader);
    assert_eq!(app.tab.viewer.current_match(), Some(2));
    let _ = app.update(Message::SetView(ViewMode::Organizer));
    let _ = app.key_pressed(Key::Named(Named::Enter), keyboard::Modifiers::SHIFT);
    assert_eq!(app.tab.view_mode, ViewMode::Reader);
    assert_eq!(app.tab.viewer.current_match(), Some(1));

    let _ = app.update(Message::Escape);
    assert!(!app.tab.find.open);
    let _ = app.update(Message::SetView(ViewMode::Organizer));
    let _ = app.key_pressed(Key::Named(Named::F3), keyboard::Modifiers::default());
    assert_eq!(app.tab.view_mode, ViewMode::Reader);
    assert!(app.tab.find.open);
}

#[test]
fn context_specific_digit_shortcuts_keep_their_distinct_actions() {
    let (mut app, _) = App::boot(Options {
        file: Some(fixture_path()),
        ..Options::default()
    });
    settle(&mut app, |app| app.document().is_some());

    app.tab.viewer.zoom_to(2.0, None);
    let _ = app.key_pressed(Key::Character("0".into()), keyboard::Modifiers::COMMAND);
    assert_eq!(app.tab.viewer.zoom(), 1.0);

    app.tab.viewer.zoom_to(2.0, None);
    for digit in ["1", "2"] {
        let _ = app.key_pressed(Key::Character(digit.into()), keyboard::Modifiers::COMMAND);
        assert_eq!(app.tab.viewer.fit(), Fit::Manual);
        assert_eq!(app.tab.viewer.zoom(), 2.0);
    }

    let _ = app.update(Message::SetView(ViewMode::Organizer));
    app.tab.organizer.track = organizer::DEFAULT_TRACK + 40.0;
    let _ = app.key_pressed(Key::Character("0".into()), keyboard::Modifiers::COMMAND);
    assert_eq!(app.tab.organizer.track, organizer::DEFAULT_TRACK);
    let _ = app.key_pressed(Key::Character("1".into()), keyboard::Modifiers::COMMAND);
    assert_eq!(app.tab.view_mode, ViewMode::Reader);

    let _ = app.update(Message::SetView(ViewMode::Organizer));
    let _ = app.key_pressed(Key::Character("2".into()), keyboard::Modifiers::COMMAND);
    assert_eq!(app.tab.view_mode, ViewMode::Organizer);
}

#[test]
fn edits_undo_redo_and_save_through_the_app() {
    let (mut app, _) = App::boot(Options {
        file: Some(fixture_path()),
        ..Options::default()
    });
    settle(&mut app, |app| {
        app.document().is_some() && app.tab.viewer.is_complete()
    });
    let opened = app.document().unwrap().id;
    app.sidebar.tab = sidebar::Tab::Pages;
    settle_thumbnails(&mut app);
    seed_thumbnails(&mut app);

    let _ = app.handle(Message::Rotate(1));
    settle(&mut app, |app| {
        !app.document_busy() && app.document().is_some_and(|doc| doc.id != opened)
    });
    assert!(app.tab.edits.dirty());
    assert!(app.edit_animation.is_some());
    assert_eq!(app.sidebar.tab, sidebar::Tab::Pages);
    assert!(app.tab.viewer.thumbnail(0).is_none());
    assert_thumbnail_source(&app, 1, 1);
    assert_thumbnail_source(&app, 2, 2);
    let rotated = app.document().unwrap().id;

    let _ = app.handle(Message::Undo);
    settle(&mut app, |app| {
        !app.document_busy() && app.document().is_some_and(|doc| doc.id != rotated)
    });
    assert!(!app.tab.edits.dirty());

    let restored = app.document().unwrap().id;
    let _ = app.handle(Message::Redo);
    settle(&mut app, |app| {
        !app.document_busy() && app.document().is_some_and(|doc| doc.id != restored)
    });
    assert!(app.tab.edits.dirty());
    app.sidebar.show(sidebar::Tab::Outline);

    let saved = std::env::temp_dir().join(format!("folio-app-save-{}.pdf", std::process::id()));
    let doc = app.document().unwrap().id;
    let serial = app.jobs.dialog_serial;
    let _ = app.handle(Message::SaveTo {
        tab: app.active_tab_id,
        doc,
        serial,
        path: Some(saved),
    });
    settle(&mut app, |app| {
        !app.document_busy()
            && app
                .toast
                .as_ref()
                .is_some_and(|toast| toast.text.starts_with("已保存"))
    });
    assert!(!app.tab.edits.dirty());
    assert_eq!(app.tab.viewer.page_count(), 3);
    assert_eq!(app.sidebar.tab, sidebar::Tab::Outline);

    let before_delete = app.document().unwrap().id;
    let _ = app.handle(Message::DeletePages);
    settle(&mut app, |app| {
        !app.document_busy() && app.document().is_some_and(|doc| doc.id != before_delete)
    });
    assert_eq!(app.tab.viewer.page_count(), 2);
    assert!(app.edit_animation.is_some());
    assert_thumbnail_source(&app, 0, 1);
    assert_thumbnail_source(&app, 1, 2);

    let deleted = app.document().unwrap().id;
    let _ = app.handle(Message::Undo);
    settle(&mut app, |app| {
        !app.document_busy() && app.document().is_some_and(|doc| doc.id != deleted)
    });
    assert_eq!(app.tab.viewer.page_count(), 3);
}

#[test]
fn raster_export_completion_clears_its_pending_job() {
    let (mut app, _) = App::boot(Options {
        file: Some(fixture_path()),
        ..Options::default()
    });
    settle(&mut app, |app| app.document().is_some());
    let doc = app.document().unwrap().id;
    let path = std::env::temp_dir().join(format!("folio-app-raster-{}.pdf", std::process::id()));
    app.tab.pending_job = Some(PendingJob {
        request: 91,
        doc,
        kind: JobKind::Raster,
        path: path.clone(),
    });
    assert!(app.document_busy());

    let _ = app.engine_event(engine::Event::Exported { request: 91, path });

    assert!(app.tab.pending_job.is_none());
    assert!(!app.document_busy());
    assert!(
        app.toast
            .as_ref()
            .is_some_and(|toast| toast.text.starts_with("已导出"))
    );
}

#[test]
fn saves_are_blocked_while_another_document_is_opening() {
    let root = std::env::temp_dir().join(format!("folio-app-saving-open-{}", std::process::id()));
    std::fs::create_dir_all(&root).unwrap();
    let path = root.join("document.pdf");
    std::fs::copy(fixture_path(), &path).unwrap();
    let original = std::fs::read(&path).unwrap();
    let (mut app, _) = App::boot(Options {
        file: Some(path.clone()),
        ..Options::default()
    });
    settle(&mut app, |app| app.document().is_some());
    let opened = app.document().unwrap().id;
    let _ = app.handle(Message::Rotate(1));
    settle(&mut app, |app| {
        !app.document_busy() && app.document().is_some_and(|doc| doc.id != opened)
    });
    assert!(app.tab.edits.dirty());
    app.tab.opening = Some(Opening {
        request: u64::MAX,
        path: root.join("opening.pdf"),
    });

    let _ = app.handle(Message::WindowAction(WindowAction::Close));
    assert!(app.jobs.leave_action.is_none());
    assert!(!app.jobs.leave_after_save);
    let _ = app.handle(Message::Save);
    let _ = app.handle(Message::SaveTo {
        tab: app.active_tab_id,
        doc: app.document().unwrap().id,
        serial: app.jobs.dialog_serial,
        path: Some(root.join("save-as.pdf")),
    });

    assert!(app.tab.pending_job.is_none());
    assert!(!app.document_busy());
    assert!(app.tab.edits.dirty());
    assert_eq!(std::fs::read(&path).unwrap(), original);
    assert!(!root.join("save-as.pdf").exists());
    std::fs::remove_dir_all(root).unwrap();
}

#[test]
#[cfg(windows)]
fn failed_save_keeps_edits_history_and_busy_recovery() {
    use std::os::windows::fs::OpenOptionsExt;

    let root = std::env::temp_dir().join(format!("folio-app-save-failure-{}", std::process::id()));
    std::fs::create_dir_all(&root).unwrap();
    let path = root.join("document.pdf");
    std::fs::copy(fixture_path(), &path).unwrap();
    let original = std::fs::read(&path).unwrap();
    let (mut app, _) = App::boot(Options {
        file: Some(path.clone()),
        ..Options::default()
    });
    settle(&mut app, |app| {
        app.document().is_some() && app.tab.viewer.is_complete()
    });
    let opened = app.document().unwrap().id;
    let _ = app.handle(Message::Rotate(1));
    settle(&mut app, |app| {
        !app.document_busy() && app.document().is_some_and(|doc| doc.id != opened)
    });
    let edited = app.document().unwrap().clone();
    let state = app.tab.edits.current().clone();
    assert!(app.tab.edits.can_undo());

    let lock = std::fs::OpenOptions::new()
        .read(true)
        .share_mode(1)
        .open(&path)
        .unwrap();
    let _ = app.handle(Message::Save);
    assert!(app.document_busy());
    settle(&mut app, |app| {
        !app.document_busy()
            && app
                .toast
                .as_ref()
                .is_some_and(|toast| toast.text.starts_with("保存失败"))
    });
    assert_eq!(std::fs::read(&path).unwrap(), original);
    assert_eq!(app.document().unwrap().id, edited.id);
    assert_eq!(app.tab.edits.current(), &state);
    assert!(app.tab.edits.dirty());
    assert!(app.tab.edits.can_undo());
    assert!(!app.tab.edits.can_redo());

    drop(lock);
    let _ = app.handle(Message::Save);
    settle(&mut app, |app| {
        !app.document_busy()
            && app
                .toast
                .as_ref()
                .is_some_and(|toast| toast.text.starts_with("已保存"))
    });
    assert!(!app.tab.edits.dirty());
    assert!(!app.tab.edits.can_undo());
    std::fs::remove_dir_all(root).unwrap();
}

#[test]
fn baseline_deleting_current_reader_page_resets_to_first_survivor_and_undo_keeps_it() {
    let (mut app, _) = App::boot(Options {
        file: Some(fixture_path()),
        ..Options::default()
    });
    settle(&mut app, |app| {
        app.document().is_some() && app.tab.viewer.is_complete()
    });
    let _ = app.update(Message::GoTo(1));
    assert!(app.tab.viewer.scrolling());
    settle_scroll(&mut app);
    assert_eq!(app.viewer_source(1), 1);

    let before_delete = app.document().unwrap().id;
    let _ = app.update(Message::DeletePages);
    settle(&mut app, |app| {
        !app.document_busy() && app.document().is_some_and(|doc| doc.id != before_delete)
    });
    assert_eq!(app.tab.order.as_sources(), &[0, 2]);
    assert_eq!(app.tab.viewer.current_page(), 0);
    assert_eq!(app.viewer_source(0), 0);
    assert_eq!(app.tab.page_input, "1");

    let before_undo = app.document().unwrap().id;
    let _ = app.update(Message::Undo);
    settle(&mut app, |app| {
        !app.document_busy() && app.document().is_some_and(|doc| doc.id != before_undo)
    });
    assert_eq!(app.tab.order.as_sources(), &[0, 1, 2]);
    assert_eq!(app.tab.viewer.current_page(), 0);
    assert_eq!(app.viewer_source(0), 0);
    assert_eq!(app.tab.page_input, "1");
}

#[test]
fn stale_document_scoped_events_do_not_change_the_current_document() {
    let (mut app, _) = App::boot(Options {
        file: Some(fixture_path()),
        ..Options::default()
    });
    settle(&mut app, |app| app.document().is_some());
    let current = app.document().unwrap().id;
    let stale = current + 1;
    let cache = app.tab.viewer.cache_report();
    let matches = app.tab.viewer.match_count();
    app.tab.find.searching = true;
    app.show_dialog(dialog::Kind::Compress);
    app.jobs.estimate_revision = 7;
    app.tab.pending_edit = Some(PendingEdit {
        request: 77,
        doc: current,
        imported: false,
        previous: app.tab.edits.clone(),
        animation: None,
        focus: None,
        selection: Vec::new(),
        split: None,
    });

    let _ = app.engine_event(engine::Event::Thumbnail {
        doc: stale,
        page: 0,
        bitmap: engine::Bitmap {
            width: 1,
            height: 1,
            rgba: vec![1, 2, 3, 255],
        },
    });
    let _ = app.engine_event(engine::Event::Text {
        doc: stale,
        page: 0,
        text: Arc::new(engine::PageText::default()),
    });
    let _ = app.engine_event(engine::Event::Matches {
        doc: stale,
        search: app.tab.find.id,
        matches: vec![engine::Match {
            page: 0,
            start: 0,
            rects: Vec::new(),
        }],
    });
    let _ = app.engine_event(engine::Event::SearchDone {
        doc: stale,
        search: app.tab.find.id,
        capped: false,
    });
    let _ = app.engine_event(engine::Event::RasterEstimated {
        doc: stale,
        request: app.jobs.estimate_revision,
        bytes: Ok(123),
    });
    let _ = app.engine_event(engine::Event::EditFailed {
        request: 78,
        doc: stale,
        error: "late failure".into(),
    });

    assert_eq!(app.document().unwrap().id, current);
    assert_eq!(app.tab.viewer.cache_report(), cache);
    assert_eq!(app.tab.viewer.match_count(), matches);
    assert!(app.tab.find.searching);
    assert!(app.dialog.as_ref().unwrap().estimate.is_none());
    assert!(app.document_busy());
    assert_eq!(app.tab.pending_edit.as_ref().unwrap().request, 77);
}

#[test]
fn stale_unscoped_open_and_job_events_cannot_take_over_newer_work() {
    let (mut app, _) = App::boot(Options {
        file: Some(fixture_path()),
        ..Options::default()
    });
    settle(&mut app, |app| app.document().is_some());
    let current = app.document().unwrap().id;
    let requested = PathBuf::from("new-request.pdf");
    app.tab.opening = Some(Opening {
        request: 10,
        path: requested.clone(),
    });
    let _ = app.engine_event(engine::Event::Opened {
        request: 9,
        info: Arc::new(engine::DocInfo {
            id: current + 1,
            path: PathBuf::from("late-old-request.pdf"),
            title: String::new(),
            pages: vec![engine::PageSize {
                width: 612.0,
                height: 792.0,
            }],
            outline: Vec::new(),
        }),
    });
    assert_eq!(
        app.tab
            .opening
            .as_ref()
            .map(|opening| opening.path.as_path()),
        Some(requested.as_path())
    );
    assert_eq!(app.document().unwrap().id, current);

    app.tab.pending_job = Some(PendingJob {
        request: 20,
        doc: current,
        kind: engine::JobKind::Export,
        path: PathBuf::from("current.md"),
    });
    let _ = app.engine_event(engine::Event::Exported {
        request: 19,
        path: PathBuf::from("late.md"),
    });
    assert!(app.document_busy());
    assert_eq!(app.tab.pending_job.as_ref().unwrap().request, 20);

    app.jobs.leave_action = Some(LeaveAction::Close);
    app.jobs.leave_after_save = true;
    let _ = app.engine_event(engine::Event::JobFailed {
        request: 18,
        kind: engine::JobKind::Save,
        error: "late failure".into(),
    });
    assert!(app.document_busy());
    assert!(app.jobs.leave_action.is_some());
    assert!(app.jobs.leave_after_save);
}

#[test]
fn stale_edit_failure_cannot_roll_back_a_retry() {
    let (mut app, _) = App::boot(Options {
        file: Some(fixture_path()),
        ..Options::default()
    });
    settle(&mut app, |app| app.document().is_some());
    let opened = app.document().unwrap().id;
    let attempt = |app: &mut App, request| {
        let previous = app.tab.edits.clone();
        let mut next = previous.current().clone();
        next.rotate_slots(&[0], 1);
        app.tab.edits.commit(next);
        app.tab.pending_edit = Some(PendingEdit {
            request,
            doc: opened,
            imported: false,
            previous,
            animation: None,
            focus: None,
            selection: Vec::new(),
            split: None,
        });
    };

    attempt(&mut app, 101);
    let _ = app.engine_event(engine::Event::EditFailed {
        request: 101,
        doc: opened,
        error: "first attempt failed".into(),
    });
    assert!(!app.document_busy());
    assert!(!app.tab.edits.dirty());

    attempt(&mut app, 102);
    let _ = app.engine_event(engine::Event::EditFailed {
        request: 101,
        doc: opened,
        error: "duplicate old failure".into(),
    });
    assert_eq!(app.tab.pending_edit.as_ref().unwrap().request, 102);
    assert!(app.document_busy());
    assert!(app.tab.edits.dirty());
}

#[test]
fn wrong_edit_event_family_cannot_complete_the_pending_owner() {
    let (mut app, _) = App::boot(Options {
        file: Some(fixture_path()),
        ..Options::default()
    });
    settle(&mut app, |app| app.document().is_some());
    let info = app.document().unwrap().clone();
    let order = app.tab.order.as_sources().to_vec();
    app.tab.pending_edit = Some(PendingEdit {
        request: 51,
        doc: info.id,
        imported: false,
        previous: app.tab.edits.clone(),
        animation: None,
        focus: None,
        selection: Vec::new(),
        split: None,
    });

    let _ = app.engine_event(engine::Event::Imported {
        request: 51,
        info: info.clone(),
        first_source: 0,
        count: 1,
        slot: 0,
    });
    assert_eq!(app.tab.pending_edit.as_ref().unwrap().request, 51);
    assert_eq!(app.tab.order.as_sources(), order);

    app.tab.pending_edit.as_mut().unwrap().imported = true;
    let _ = app.engine_event(engine::Event::Edited {
        request: 51,
        info: info.clone(),
    });
    let _ = app.engine_event(engine::Event::EditFailed {
        request: 51,
        doc: info.id + 1,
        error: "wrong document".into(),
    });
    assert_eq!(app.tab.pending_edit.as_ref().unwrap().request, 51);
    assert!(app.document_busy());
    assert_eq!(app.tab.order.as_sources(), order);
}

#[test]
fn stale_file_picker_results_cannot_target_a_new_document() {
    let (mut app, _) = App::boot(Options {
        file: Some(fixture_path()),
        ..Options::default()
    });
    settle(&mut app, |app| app.document().is_some());
    let old_doc = app.document().unwrap().id;
    let old_serial = app.jobs.dialog_serial;
    let root = std::env::temp_dir().join(format!("folio-stale-picker-{}", std::process::id()));
    std::fs::create_dir_all(&root).unwrap();
    let saved = root.join("stale-save.pdf");
    let extracted = root.join("stale-extract.pdf");
    let second = root.join("second-doc.pdf");
    std::fs::copy(fixture_path(), &second).unwrap();

    let _ = app.handle(Message::Open(Some(second)));
    settle(&mut app, |app| {
        app.tab.opening.is_none() && app.document().is_some_and(|doc| doc.id != old_doc)
    });
    let _ = app.handle(Message::SaveTo {
        tab: app.active_tab_id,
        doc: old_doc,
        serial: old_serial,
        path: Some(saved.clone()),
    });
    let _ = app.handle(Message::ExtractTo {
        tab: app.active_tab_id,
        doc: old_doc,
        serial: old_serial,
        path: Some(extracted.clone()),
        pages: vec![0],
    });
    #[cfg(not(windows))]
    let _ = app.handle(Message::PrintTarget {
        tab: app.active_tab_id,
        doc: old_doc,
        serial: old_serial,
        target: Once::new(Err("late picker".into())),
    });
    let _ = app.handle(Message::SaveTo {
        tab: app.active_tab_id,
        doc: app.document().unwrap().id,
        serial: app.jobs.dialog_serial + 1,
        path: Some(saved.clone()),
    });

    // A valid current document and serial still cannot authorize a reply
    // from a different tab.
    let other_tab = tabs::TabSlot::demo("other", false).id;
    let _ = app.handle(Message::SaveTo {
        tab: Some(other_tab),
        doc: app.document().unwrap().id,
        serial: app.jobs.dialog_serial,
        path: Some(saved.clone()),
    });

    assert!(app.tab.pending_job.is_none());
    assert!(!app.document_busy());
    assert!(!saved.exists());
    assert!(!extracted.exists());
    assert!(
        app.toast
            .as_ref()
            .is_none_or(|toast| !toast.text.contains("late picker"))
    );
    std::fs::remove_dir_all(root).unwrap();
}

#[test]
fn edit_animation_maps_rotation_and_deleted_slots() {
    let previous = EditState::identity(5);
    let mut rotated = previous.clone();
    rotated.rotate_slots(&[1], 3);
    let (kind, changes) = edit_changes(&previous, &rotated);
    assert_eq!(kind, EditKind::Rotate);
    assert_eq!(changes, [(1, Some(1), -1)]);

    let mut deleted = previous.clone();
    deleted.delete_slots(&[1, 3]);
    let (kind, changes) = edit_changes(&previous, &deleted);
    assert_eq!(kind, EditKind::Delete);
    assert_eq!(changes, [(1, None, 0), (3, None, 0)]);

    let pages = changes
        .into_iter()
        .map(|(from_slot, to_slot, turns)| PageEditAnimation {
            source: from_slot,
            old_rotation: 0,
            old_crop: crate::engine::NormalizedCrop::FULL,
            old_page_points: Size::new(612.0, 792.0),
            from_slot,
            to_slot,
            turns,
            snapshot: PageSnapshot {
                rect: Rectangle::new(Point::ORIGIN, Size::new(100.0, 140.0)),
                size: engine::PageSize {
                    width: 612.0,
                    height: 792.0,
                },
                thumbnail: None,
                tiles: Vec::new(),
            },
        })
        .collect();
    let reader_rects: Vec<_> = (0..5)
        .map(|slot| {
            Rectangle::new(
                Point::new(0.0, slot as f32 * 200.0),
                Size::new(100.0, 140.0),
            )
        })
        .collect();
    let mut animation = EditAnimation::new(kind, pages, 5, 0.0, Vec::new(), reader_rects.clone());
    assert_eq!(animation.previous_slot(0), Some(0));
    assert_eq!(animation.previous_slot(1), Some(2));
    assert_eq!(animation.previous_slot(2), Some(4));
    assert_eq!(animation.previous_slot(3), None);

    let target = Rectangle::new(Point::new(0.0, 400.0), Size::new(100.0, 140.0));
    assert_eq!(animation.reader_rect(2, target), reader_rects[4]);
    animation.restart();
    animation.advance(animation.progress.started + Duration::from_millis(120));
    assert_eq!(animation.reader_rect(2, target).y, 600.0);
    animation.advance(animation.progress.started + Duration::from_millis(240));
    assert_eq!(animation.reader_rect(2, target), target);

    let mut rotation = EditAnimation::new(
        EditKind::Rotate,
        Vec::new(),
        5,
        0.0,
        Vec::new(),
        reader_rects,
    );
    rotation.restart();
    rotation.advance(rotation.progress.started + Duration::from_millis(180));
    assert_eq!(rotation.reader_rect(1, target).y, 300.0);
}

#[test]
fn window_border_uses_colorref_channel_order() {
    assert_eq!(
        native_window::window_border_color(Palette::DARK),
        0x0045_4342
    );
    assert_eq!(
        native_window::window_border_color(Palette::LIGHT),
        0x00cd_c9c9
    );
}

#[test]
fn animation_frame_demand_ends_after_the_final_frame() {
    let (mut app, _) = App::boot(Options::default());
    let now = Instant::now();
    assert!(!app.needs_animation_frames(now));

    app.show_dialog(dialog::Kind::Settings);
    let now = app.dialog_motion.started;
    assert!(app.needs_animation_frames(now));
    let _ = app.handle(Message::Animate(now));
    assert!(app.needs_animation_frames(now + Duration::from_millis(199)));
    let _ = app.handle(Message::Animate(now + Duration::from_millis(200)));
    assert_eq!(app.dialog_motion.value, 1.0);
    assert!(!app.needs_animation_frames(now + Duration::from_millis(200)));

    let _ = app.handle(Message::ToolbarHover {
        control: ToolbarControl::Open,
        hovered: true,
    });
    let now = app.hover.amount.started;
    assert!(app.needs_animation_frames(now + Duration::from_millis(119)));
    let _ = app.handle(Message::Animate(now + Duration::from_millis(120)));
    assert_eq!(app.toolbar_hover(ToolbarControl::Open), 1.0);
    assert!(!app.hover.amount.is_active(now + Duration::from_millis(120)));
}

#[test]
fn local_animation_flags_keep_frames_subscribed_until_cleared() {
    let (mut app, _) = App::boot(Options::default());
    let now = Instant::now();

    app.sidebar_animating = true;
    assert!(app.needs_animation_frames(now));
    app.sidebar_animating = false;
    assert!(!app.needs_animation_frames(now));

    app.organizer_animating = true;
    assert!(app.needs_animation_frames(now));
    app.organizer_animating = false;
    assert!(!app.needs_animation_frames(now));
}

#[test]
fn presentation_repeated_sync_keeps_the_wanted_request_stable() {
    let (mut app, _) = App::boot(Options {
        file: Some(fixture_path()),
        ..Options::default()
    });
    settle(&mut app, |app| {
        app.document().is_some() && app.tab.viewer.is_complete()
    });

    let _ = app.start_presentation(false);
    let _ = app.update(Message::Viewer(Interaction::PresentationStep(1)));
    let before_sync = app.tab.last_wanted.as_ref().map(|(_, wanted)| {
        (
            wanted.received,
            wanted.tiles.clone(),
            wanted.texts.clone(),
            wanted.thumbnails.clone(),
        )
    });
    app.sync();
    assert_eq!(
        app.tab.last_wanted.as_ref().map(|(_, wanted)| {
            (
                wanted.received,
                wanted.tiles.clone(),
                wanted.texts.clone(),
                wanted.thumbnails.clone(),
            )
        }),
        before_sync
    );
}

#[test]
fn toolbar_hover_animates_only_the_active_control() {
    let (mut app, _) = App::boot(Options::default());
    let _ = app.handle(Message::ToolbarHover {
        control: ToolbarControl::Open,
        hovered: true,
    });

    let now = Instant::now();
    let _ = app.handle(Message::Animate(now + Duration::from_millis(60)));

    assert!(app.toolbar_hover(ToolbarControl::Open) > 0.0);
    assert!(app.toolbar_hover(ToolbarControl::Open) < 1.0);
    assert_eq!(app.toolbar_hover(ToolbarControl::Search), 0.0);

    let _ = app.handle(Message::ToolbarHover {
        control: ToolbarControl::Open,
        hovered: false,
    });
    let _ = app.handle(Message::Animate(now + Duration::from_millis(180)));

    assert_eq!(app.toolbar_hover(ToolbarControl::Open), 0.0);
}

#[cfg(windows)]
#[test]
fn native_frame_hit_testing_only_resizes_normal_windows() {
    use windows::Win32::Foundation::{POINT, RECT};
    use windows::Win32::UI::WindowsAndMessaging::{
        HTBOTTOM, HTBOTTOMLEFT, HTBOTTOMRIGHT, HTCLIENT, HTLEFT, HTRIGHT, HTTOP, HTTOPLEFT,
        HTTOPRIGHT,
    };

    let rect = RECT {
        left: 100,
        top: 100,
        right: 900,
        bottom: 700,
    };
    let hit =
        |x, y, scale: f32| native_window::frame_hit_test(rect, POINT { x, y }, scale, false, false);

    assert_eq!(hit(500, 110, 1.0), HTCLIENT);
    assert_eq!(hit(500, 100, 1.0), HTTOP);
    assert_eq!(hit(101, 400, 1.0), HTLEFT);
    assert_eq!(hit(899, 400, 1.0), HTRIGHT);
    assert_eq!(hit(500, 699, 1.0), HTBOTTOM);
    assert_eq!(hit(101, 101, 1.0), HTTOPLEFT);
    assert_eq!(hit(110, 105, 1.0), HTTOPLEFT);
    assert_eq!(hit(899, 101, 1.0), HTTOPRIGHT);
    assert_eq!(hit(101, 699, 1.0), HTBOTTOMLEFT);
    assert_eq!(hit(899, 699, 1.0), HTBOTTOMRIGHT);
    assert_eq!(hit(500, 400, 1.0), HTCLIENT);

    for scale in [1.25_f32, 1.5, 2.0] {
        let edge = (6.0 * scale).round() as i32;
        assert_eq!(hit(100 + edge - 1, 400, scale), HTLEFT);
        assert_eq!(hit(100 + edge + 1, 400, scale), HTCLIENT);
        assert_eq!(hit(500, 100 + edge - 1, scale), HTTOP);
        assert_eq!(hit(500, 100 + edge + 1, scale), HTCLIENT);
        for (maximized, presenting) in [(true, false), (false, true), (true, true)] {
            assert_eq!(
                native_window::frame_hit_test(
                    rect,
                    POINT { x: 101, y: 101 },
                    scale,
                    maximized,
                    presenting,
                ),
                HTCLIENT
            );
        }
    }
}

#[test]
fn maximize_icon_changes_only_from_system_state() {
    let (mut app, _) = App::boot(Options::default());
    app.window_maximized = false;

    let _ = app.update(Message::WindowAction(WindowAction::Maximize));
    assert!(!app.window_maximized);

    let _ = app.update(Message::WindowMaximized {
        revision: 0,
        maximized: true,
        minimized: false,
    });
    assert!(app.window_maximized);

    let _ = app.update(Message::WindowSize(Size::new(1200.0, 800.0)));
    assert!(app.window_maximized);

    let _ = app.update(Message::WindowMaximized {
        revision: 0,
        maximized: false,
        minimized: false,
    });
    assert!(app.window_maximized);

    let _ = app.update(Message::WindowMaximized {
        revision: 1,
        maximized: false,
        minimized: false,
    });
    assert!(!app.window_maximized);

    let _ = app.update(Message::WindowSize(Size::new(1200.0, 800.0)));
    let _ = app.update(Message::WindowMaximized {
        revision: 1,
        maximized: true,
        minimized: false,
    });
    let _ = app.update(Message::WindowMaximized {
        revision: 2,
        maximized: true,
        minimized: false,
    });
    assert!(app.window_maximized);

    let _ = app.update(Message::WindowSize(Size::new(1200.0, 800.0)));
    let _ = app.update(Message::WindowMaximized {
        revision: 2,
        maximized: false,
        minimized: false,
    });
    let _ = app.update(Message::WindowMaximized {
        revision: 3,
        maximized: false,
        minimized: false,
    });
    assert!(!app.window_maximized);
}

#[cfg(windows)]
#[test]
fn transient_minimize_dimensions_keep_last_live_layout() {
    let (mut app, _) = App::boot(Options {
        window_size: Some(Size::new(1200.0, 800.0)),
        ..Options::default()
    });
    let normal = Size::new(1280.0, 840.0);
    let _ = app.update(Message::WindowSize(normal));
    let revision = app.window_rt.state_revision;
    let viewport = app.tab.viewer.viewport();

    for size in [
        Size::new(0.0, 0.0),
        Size::new(160.0, 28.0),
        Size::new(0.0, 840.0),
        Size::new(1280.0, 1.0),
    ] {
        let _ = app.update(Message::WindowSize(size));
        assert_eq!(app.window_size, normal);
        assert_eq!(app.window_rt.state_revision, revision);
        assert_eq!(app.tab.viewer.viewport(), viewport);
    }

    // A real restore or user resize below the former dimensions still applies.
    let restored = Size::new(560.0, 380.0);
    let _ = app.update(Message::WindowSize(restored));
    assert_eq!(app.window_size, restored);
    assert_eq!(app.window_rt.state_revision, revision.wrapping_add(1));
}

#[test]
fn minimized_state_does_not_replace_saved_geometry() {
    let (mut app, _) = App::boot(Options::default());
    app.window_rt.saved = crate::preferences::WindowPreferences {
        width: 1440.0,
        height: 920.0,
        maximized: false,
        x: Some(80.0),
        y: Some(40.0),
    };
    app.window_size = Size::new(160.0, 28.0);
    let revision = app.window_rt.state_revision;
    let _ = app.update(Message::WindowMaximized {
        revision,
        maximized: false,
        minimized: true,
    });
    assert_eq!(app.window_rt.saved.width, 1440.0);
    assert_eq!(app.window_rt.saved.height, 920.0);
    assert_eq!(app.window_rt.saved.x, Some(80.0));
    assert_eq!(app.window_rt.saved.y, Some(40.0));
    assert!(!app.window_maximized);
}

#[test]
fn shows_a_document_given_at_start_up() {
    let (mut app, _) = App::boot(Options {
        file: Some(fixture_path()),
        page: Some(2),
        ..Options::default()
    });

    // There is no window, so no layout: the view is the size assumed.
    assert_eq!(
        app.tab.viewer.viewport(),
        ui::page_view_size_for(
            app.chrome_style,
            WINDOW,
            app.motion.sidebar.value,
            app.sidebar.width
        )
    );
    assert!(app.tab.opening.is_some());

    settle(&mut app, |app| {
        app.document().is_some() && app.tab.viewer.is_complete()
    });

    assert!(app.tab.opening.is_none());
    let file_name = fixture_path()
        .file_name()
        .unwrap()
        .to_string_lossy()
        .into_owned();
    assert_eq!(app.title(), format!("{file_name} — Folio Flow"));
    assert_eq!(app.tab.viewer.current_page(), 1);
    assert_eq!(app.tab.page_input, "2");
    assert_eq!(app.sidebar.tab, sidebar::Tab::Pages);
}

#[test]
fn window_title_uses_the_file_name() {
    let path = PathBuf::from("docs").join("示例文档 01.pdf");
    assert_eq!(
        super::window_document_name(&path).as_deref(),
        Some("示例文档 01.pdf")
    );
}

#[test]
fn leaving_pages_clears_its_animation_demand() {
    let (mut app, _) = App::boot(Options::default());
    app.sidebar_animating = true;

    let _ = app.update(Message::Sidebar(crate::ui::sidebar::Message::ShowTab(
        sidebar::Tab::Outline,
    )));

    assert!(!app.sidebar_animating);
}

#[test]
fn opens_another_document_over_the_first() {
    let (mut app, _) = App::boot(Options {
        file: Some(fixture_path()),
        ..Options::default()
    });

    settle(&mut app, |app| app.document().is_some());

    let first = app.document().map(|doc| doc.id);

    app.tab.viewer.go_to_page(2);
    app.sidebar.show(sidebar::Tab::Outline);

    let second = std::env::temp_dir().join(format!("folio-open-second-{}.pdf", std::process::id()));
    std::fs::copy(fixture_path(), &second).unwrap();
    let _ = app.update(Message::Open(Some(second.clone())));

    settle(&mut app, |app| {
        app.tab.opening.is_none()
            && app.document().is_some_and(|doc| Some(doc.id) != first)
            && app.tab.viewer.is_complete()
    });

    // New tab starts from the top and whole.
    assert_eq!(app.tab.viewer.current_page(), 0);
    assert!(app.tab.opening.is_none());
    assert_eq!(app.sidebar.tab, sidebar::Tab::Pages);
    let _ = std::fs::remove_file(second);
}

#[test]
fn failed_replacement_keeps_the_previous_document_editable_and_savable() {
    let (mut app, _) = App::boot(Options {
        file: Some(fixture_path()),
        ..Options::default()
    });
    settle(&mut app, |app| {
        app.document().is_some() && app.tab.viewer.is_complete()
    });

    let opened = app.document().unwrap().id;
    let _ = app.handle(Message::Rotate(1));
    settle(&mut app, |app| {
        !app.document_busy() && app.document().is_some_and(|doc| doc.id != opened)
    });
    let previous = app.document().unwrap().clone();
    assert!(app.tab.edits.dirty());
    assert!(app.tab.edits.can_undo());

    let missing = std::env::temp_dir().join(format!(
        "folio-app-failed-switch-{}-missing.pdf",
        std::process::id()
    ));
    let _ = app.update(Message::Open(Some(missing.clone())));
    settle(&mut app, |app| {
        app.tab.opening.is_none()
            && app
                .toast
                .as_ref()
                .is_some_and(|toast| toast.text.starts_with("无法打开"))
    });

    let current = app.document().unwrap();
    assert_eq!(current.id, previous.id);
    assert_eq!(current.path, previous.path);
    assert_eq!(app.tab_slots.len(), 1);
    assert!(app.tab.edits.dirty());
    assert!(app.tab.edits.can_undo());
    assert!(!app.document_busy());
    assert!(app.tab.pending_edit.is_none());

    let saved = std::env::temp_dir().join(format!(
        "folio-app-failed-switch-{}-saved.pdf",
        std::process::id()
    ));
    let _ = app.handle(Message::SaveTo {
        tab: app.active_tab_id,
        doc: previous.id,
        serial: app.jobs.dialog_serial,
        path: Some(saved.clone()),
    });
    settle(&mut app, |app| {
        !app.document_busy()
            && app
                .toast
                .as_ref()
                .is_some_and(|toast| toast.text.starts_with("已保存"))
    });
    assert!(saved.is_file());
    assert!(!app.tab.edits.dirty());

    let before_rotate = app.document().unwrap().id;
    let _ = app.handle(Message::Rotate(1));
    settle(&mut app, |app| {
        !app.document_busy() && app.document().is_some_and(|doc| doc.id != before_rotate)
    });
    assert!(app.tab.edits.dirty());
    let replacement = app.document().unwrap().id;

    let _ = app.update(Message::Open(Some(fixture_path())));
    settle(&mut app, |app| {
        app.tab.opening.is_none()
            && app
                .document()
                .is_some_and(|doc| doc.id != replacement && doc.path == fixture_path())
            && app.tab.viewer.is_complete()
    });
    assert_eq!(app.tab_slots.len(), 2);
    assert!(!app.tab.edits.dirty());
    assert!(!app.tab.edits.can_undo());
    assert!(!app.document_busy());
    let _ = std::fs::remove_file(saved);

    let before_edit = app.document().unwrap().id;
    let _ = app.handle(Message::Rotate(1));
    settle(&mut app, |app| {
        !app.document_busy() && app.document().is_some_and(|doc| doc.id != before_edit)
    });
    assert!(app.tab.edits.dirty());
}

#[test]
fn organizer_group_drag_previews_cancels_commits_and_undoes_as_one_edit() {
    use crate::ui::organizer::Message as Grid;
    let (mut app, _) = App::boot(Options {
        file: Some(fixture_path()),
        ..Options::default()
    });
    settle(&mut app, |app| {
        app.document().is_some() && app.tab.viewer.is_complete()
    });
    let _ = app.update(Message::SetView(ViewMode::Organizer));
    let _ = app.update(Message::Organizer(Grid::Clicked {
        slot: 2,
        modifiers: keyboard::Modifiers::COMMAND,
        double_click: false,
    }));
    let selected = app.tab.organizer.selected.clone();
    assert_eq!(selected.len(), 2);
    let drag = |slot, commit| {
        Message::Organizer(Grid::Drag {
            source: 0,
            slot,
            scroll: 0.0,
            clone: false,
            commit,
        })
    };
    let _ = app.update(drag(2, false));
    assert_eq!(app.tab.order.as_sources(), [1, 0, 2]);
    assert_eq!(app.tab.edits.current().order.as_sources(), [0, 1, 2]);
    let _ = app.update(Message::Organizer(Grid::CancelDrag));
    assert_eq!(app.tab.order.as_sources(), [0, 1, 2]);
    let _ = app.update(drag(2, false));
    let _ = app.update(drag(0, true));
    assert_eq!(app.tab.order.as_sources(), [0, 1, 2]);
    assert!(!app.is_dirty());
    assert_eq!(app.tab.organizer.selected, selected);

    for via_host in [false, true] {
        let _ = app.update(drag(2, false));
        let preview = app.tab.order.clone();
        if via_host {
            app.commit_local_page_drag(0, 2, false, file_drop::Zone::Organizer);
        } else {
            let _ = app.update(drag(2, true));
        }
        settle(&mut app, |app| !app.document_busy());
        assert_eq!(app.tab.viewer_order.as_sources(), [1, 0, 2]);
        assert_eq!(app.tab.viewer_order, preview);
        assert_eq!(app.tab.organizer.selected, selected);
        let _ = app.update(Message::Undo);
        settle(&mut app, |app| !app.document_busy());
        assert_eq!(app.tab.viewer_order.as_sources(), [0, 1, 2]);
        assert!(!app.is_dirty());
    }
}

#[test]
fn organizer_drag_previews_order_and_commits_once_on_release() {
    let (mut app, _) = App::boot(Options {
        file: Some(fixture_path()),
        ..Options::default()
    });

    settle(&mut app, |app| {
        app.document().is_some() && app.tab.viewer.is_complete()
    });
    let opened = app.document().unwrap().id;
    settle_thumbnails(&mut app);
    let _ = app.update(Message::SetView(ViewMode::Organizer));
    seed_thumbnails(&mut app);

    for (source, slot) in [(0, 2), (0, 1)] {
        let _ = app.update(Message::Organizer(crate::ui::organizer::Message::Drag {
            source,
            slot,
            scroll: 0.0,
            clone: false,
            commit: false,
        }));
        assert_eq!(app.document().unwrap().id, opened);
        assert_eq!(app.tab.edits.current().order.as_sources(), &[0, 1, 2]);
        assert!(!app.document_busy());
        for page in 0..3 {
            assert!(app.tab.viewer.thumbnail(page).is_some());
        }
    }
    assert_eq!(app.tab.order.as_sources(), &[1, 0, 2]);

    let _ = app.update(Message::Organizer(crate::ui::organizer::Message::Clicked {
        slot: 1,
        modifiers: keyboard::Modifiers::default(),
        double_click: true,
    }));
    assert_eq!(app.tab.view_mode, ViewMode::Reader);
    assert_eq!(app.tab.viewer.current_page(), 0);
    assert_eq!(app.viewer_source(0), 0);
    assert_eq!(app.tab.viewer_order.as_sources(), &[0, 1, 2]);
    assert_eq!(app.tab.edits.current().order.as_sources(), &[0, 1, 2]);
    assert_eq!(app.tab.order.as_sources(), &[1, 0, 2]);
    let _ = app.update(Message::SetView(ViewMode::Organizer));

    let _ = app.update(Message::Organizer(crate::ui::organizer::Message::Drag {
        source: 0,
        slot: 1,
        scroll: 0.0,
        clone: false,
        commit: true,
    }));
    assert!(app.document_busy());
    assert_eq!(app.tab.edits.current().order.as_sources(), &[1, 0, 2]);

    settle(&mut app, |app| {
        !app.document_busy() && app.document().is_some_and(|doc| doc.id != opened)
    });
    assert_eq!(app.tab.viewer.page_count(), 3);
    for (slot, source) in [(0, 1), (1, 0), (2, 2)] {
        assert_thumbnail_source(&app, slot, source);
    }
    assert!(
        app.tab
            .viewer
            .wanted_thumbnails(&[0, 1, 2])
            .thumbnails
            .is_empty()
    );
}

#[test]
fn sidebar_drag_previews_order_and_commits_once_on_release() {
    let (mut app, _) = App::boot(Options {
        file: Some(fixture_path()),
        ..Options::default()
    });

    settle(&mut app, |app| {
        app.document().is_some() && app.tab.viewer.is_complete()
    });
    let opened = app.document().unwrap().id;
    settle_thumbnails(&mut app);
    seed_thumbnails(&mut app);

    for (source, slot) in [(0, 2), (0, 1)] {
        let _ = app.update(Message::Sidebar(crate::ui::sidebar::Message::PageDrag {
            source,
            slot,
            scroll: 0.0,
            clone: false,
            commit: false,
        }));
        assert_eq!(app.document().unwrap().id, opened);
        assert_eq!(app.tab.edits.current().order.as_sources(), &[0, 1, 2]);
        assert!(!app.document_busy());
        for page in 0..3 {
            assert!(app.tab.viewer.thumbnail(page).is_some());
        }
    }
    assert_eq!(app.tab.order.as_sources(), &[1, 0, 2]);

    let _ = app.update(Message::Sidebar(crate::ui::sidebar::Message::PageDrag {
        source: 0,
        slot: 1,
        scroll: 0.0,
        clone: false,
        commit: true,
    }));
    assert!(app.document_busy());
    assert_eq!(app.tab.edits.current().order.as_sources(), &[1, 0, 2]);

    settle(&mut app, |app| {
        !app.document_busy() && app.document().is_some_and(|doc| doc.id != opened)
    });
    assert_eq!(app.tab.viewer.page_count(), 3);
    for (slot, source) in [(0, 1), (1, 0), (2, 2)] {
        assert_thumbnail_source(&app, slot, source);
    }
    assert!(
        app.tab
            .viewer
            .wanted_thumbnails(&[0, 1, 2])
            .thumbnails
            .is_empty()
    );
}

#[test]
fn chained_edits_keep_source_identity_for_selection_and_navigation() {
    let (mut app, _) = App::boot(Options {
        file: Some(fixture_path()),
        ..Options::default()
    });

    settle(&mut app, |app| {
        app.document().is_some() && app.tab.viewer.is_complete()
    });
    settle_thumbnails(&mut app);
    seed_thumbnails(&mut app);
    let _ = app.update(Message::SetView(ViewMode::Organizer));

    let before_reorder = app.document().unwrap().id;
    let _ = app.update(Message::Organizer(crate::ui::organizer::Message::Drag {
        source: 0,
        slot: 2,
        scroll: 0.0,
        clone: false,
        commit: true,
    }));
    settle(&mut app, |app| {
        !app.document_busy() && app.document().is_some_and(|doc| doc.id != before_reorder)
    });
    assert_eq!(app.tab.order.as_sources(), &[1, 2, 0]);

    let before_delete = app.document().unwrap().id;
    let _ = app.update(Message::DeletePages);
    settle(&mut app, |app| {
        !app.document_busy() && app.document().is_some_and(|doc| doc.id != before_delete)
    });
    assert_eq!(app.tab.order.as_sources(), &[1, 2]);
    assert_eq!(app.tab.viewer.page_count(), 2);

    let _ = app.update(Message::Organizer(crate::ui::organizer::Message::Clicked {
        slot: 0,
        modifiers: keyboard::Modifiers::default(),
        double_click: true,
    }));
    assert_eq!(app.tab.viewer.current_page(), 0);
    let _ = app.update(Message::SetView(ViewMode::Organizer));

    let before_second_reorder = app.document().unwrap().id;
    let _ = app.update(Message::Organizer(crate::ui::organizer::Message::Drag {
        source: 2,
        slot: 0,
        scroll: 0.0,
        clone: false,
        commit: true,
    }));
    settle(&mut app, |app| {
        !app.document_busy()
            && app
                .document()
                .is_some_and(|doc| doc.id != before_second_reorder)
    });
    assert_eq!(app.tab.order.as_sources(), &[2, 1]);
    let _ = app.update(Message::Organizer(crate::ui::organizer::Message::Clicked {
        slot: 0,
        modifiers: keyboard::Modifiers::default(),
        double_click: false,
    }));
    assert_eq!(app.target_slots(), [0]);
    assert_thumbnail_source(&app, 0, 2);
    assert_thumbnail_source(&app, 1, 1);

    let _ = app.update(Message::Sidebar(crate::ui::sidebar::Message::PageClicked {
        source: 2,
    }));
    assert_eq!(app.tab.viewer.current_page(), 0);

    let before_undo = app.document().unwrap().id;
    let _ = app.update(Message::Undo);
    assert!(app.document_busy());
    assert_eq!(app.tab.viewer_order.as_sources(), &[2, 1]);
    assert_eq!(app.tab.edits.current().order.as_sources(), &[1, 2]);
    assert_eq!(app.viewer_source(0), 2);
    assert_eq!(app.viewer_slot(1), Some(1));
    assert_eq!(app.edit_slot(1), Some(0));
    settle(&mut app, |app| {
        !app.document_busy() && app.document().is_some_and(|doc| doc.id != before_undo)
    });
    assert_eq!(app.tab.order.as_sources(), &[1, 2]);
    assert_eq!(app.tab.viewer.current_page(), 1);

    let before_redo = app.document().unwrap().id;
    let _ = app.update(Message::Redo);
    settle(&mut app, |app| {
        !app.document_busy() && app.document().is_some_and(|doc| doc.id != before_redo)
    });
    assert_eq!(app.tab.order.as_sources(), &[2, 1]);
    assert_eq!(app.tab.viewer.current_page(), 0);
}

#[test]
fn reports_a_file_it_cannot_open() {
    let (mut app, _) = App::boot(Options {
        file: Some(PathBuf::from("no-such-file.pdf")),
        ..Options::default()
    });

    settle(&mut app, |app| app.toast.is_some());

    let toast = app.toast.as_ref().unwrap();

    assert_eq!(toast.tone, Tone::Error);
    assert!(toast.text.starts_with("无法打开 no-such-file.pdf。"));
    assert!(app.document().is_none() && app.tab.opening.is_none());
}

#[test]
fn follows_a_link_to_its_place() {
    let (mut app, _) = App::boot(Options {
        file: Some(fixture_path()),
        ..Options::default()
    });

    settle(&mut app, |app| app.document().is_some());

    // The second paragraph of the first page is a link to a heading 52pt
    // down the second. Because 52pt is already in the upper portion of the
    // viewport, the jump keeps the page top intact instead of clipping it.
    let link = |app: &App| on_screen(&app.tab.viewer, 0, 100.0, 188.0);

    settle(&mut app, |app| app.tab.viewer.link_at(link(app)).is_some());

    let at = link(&app);
    let _ = app.update(Message::Viewer(Interaction::Clicked { at }));
    assert!(app.tab.viewer.scrolling());
    settle_scroll(&mut app);

    assert_eq!(app.tab.viewer.current_page(), 1);
    assert_eq!(app.tab.page_input, "2");

    let page_top = on_screen(&app.tab.viewer, 1, 0.0, 0.0);
    let place = on_screen(&app.tab.viewer, 1, 0.0, 52.0);
    assert!(page_top.y > 0.0 && page_top.y < 30.0, "{page_top:?}");
    assert!(place.y > page_top.y && place.y < 260.0, "{place:?}");

    // A deep anchor further down a tall page still scrolls directly to it.
    app.follow(Target::Page {
        page: 1,
        top: Some(500.0),
    });
    settle_scroll(&mut app);
    let deep = on_screen(&app.tab.viewer, 1, 0.0, 500.0);
    assert!(deep.y > 0.0 && deep.y < 30.0, "{deep:?}");

    app.tab.viewer.select_all();
    assert!(app.tab.viewer.selection().is_some());
    app.follow(Target::Page {
        page: 1,
        top: Some(52.0),
    });
    assert!(app.tab.viewer.selection().is_none());
}

#[test]
fn opens_no_link_but_to_the_web() {
    let (mut app, _) = App::boot(Options::default());

    app.follow(Target::Uri("file:///C:/Windows/System32/calc.exe".into()));

    let toast = app.toast.as_ref().unwrap();

    assert_eq!(toast.tone, Tone::Error);
    assert!(toast.text.contains("网页"), "{}", toast.text);
}

#[test]
fn finds_as_the_query_is_typed() {
    let (mut app, _) = App::boot(Options {
        file: Some(fixture_path()),
        ..Options::default()
    });

    settle(&mut app, |app| app.document().is_some());

    let _ = app.update(Message::Find(crate::app::FindMessage::Open));

    for query in ["p", "pa", "paragraph"] {
        let _ = app.update(Message::Find(crate::app::FindMessage::Input(query.into())));
    }

    settle(&mut app, |app| !app.tab.find.searching);

    assert_eq!(app.tab.viewer.match_count(), 2);
    assert_eq!(app.tab.viewer.current_match(), Some(1));
}

#[test]
fn sidebar_resize_clamps_cancels_on_escape_and_resets() {
    let (mut app, _) = App::boot(Options::default());
    app.sidebar.open = true;
    app.motion.sidebar.value = 1.0;
    app.motion.sidebar.target = 1.0;
    app.tab.find.open = true;
    let initial_viewport = ui::page_view_size_for(app.chrome_style, WINDOW, 1.0, None);
    app.tab.viewer.set_viewport(initial_viewport);

    // Preview widens sidebar and narrows reader viewport.
    let _ = app.update(Message::Sidebar(crate::ui::sidebar::Message::Resize(
        sidebar::Resize::Begin,
    )));
    assert!(app.sidebar_resizing());
    let _ = app.update(Message::Sidebar(crate::ui::sidebar::Message::Resize(
        sidebar::Resize::Preview(400.0),
    )));
    assert_eq!(app.sidebar.width, Some(400.0));
    assert_eq!(
        app.tab.viewer.viewport(),
        ui::page_view_size_for(app.chrome_style, WINDOW, 1.0, Some(400.0))
    );
    assert!(app.tab.viewer.viewport().width < initial_viewport.width);

    // Escape cancels the resize and restores width without closing find bar.
    let _ = app.update(Message::Escape);
    assert!(!app.sidebar_resizing());
    assert_eq!(app.sidebar.width, None);
    assert_eq!(app.tab.viewer.viewport(), initial_viewport);
    assert!(app.tab.find.open);

    // Commit clamps to 45% of window width.
    let _ = app.update(Message::Sidebar(crate::ui::sidebar::Message::Resize(
        sidebar::Resize::Begin,
    )));
    let _ = app.update(Message::Sidebar(crate::ui::sidebar::Message::Resize(
        sidebar::Resize::Commit(9999.0),
    )));
    assert!(!app.sidebar_resizing());
    assert_eq!(
        app.sidebar.width,
        Some((WINDOW.width * theme::SIDEBAR_MAX_RATIO).round())
    );

    // Shrinking window clamps effective width without erasing user preference.
    let _ = app.update(Message::WindowSize(Size::new(800.0, 700.0)));
    assert_eq!(
        theme::effective_sidebar_width(app.window_size.width, app.sidebar.width),
        800.0 * theme::SIDEBAR_MAX_RATIO
    );
    let _ = app.update(Message::WindowSize(WINDOW));
    assert_eq!(
        theme::effective_sidebar_width(app.window_size.width, app.sidebar.width),
        (WINDOW.width * theme::SIDEBAR_MAX_RATIO).round()
    );

    // Dragging back near minimum snaps back to responsive default (None).
    let _ = app.update(Message::Sidebar(crate::ui::sidebar::Message::Resize(
        sidebar::Resize::Commit(theme::SIDEBAR_WIDTH + 0.5),
    )));
    assert_eq!(app.sidebar.width, None);
    assert_eq!(app.tab.viewer.viewport(), initial_viewport);

    // Reset restores default width from a widened state.
    let _ = app.update(Message::Sidebar(crate::ui::sidebar::Message::Resize(
        sidebar::Resize::Commit(380.0),
    )));
    assert_eq!(app.sidebar.width, Some(380.0));
    let _ = app.update(Message::Sidebar(crate::ui::sidebar::Message::Resize(
        sidebar::Resize::Reset,
    )));
    assert_eq!(app.sidebar.width, None);
    assert_eq!(app.tab.viewer.viewport(), initial_viewport);
}

#[test]
fn reader_up_and_down_arrows_step_whole_pages_in_single_and_double_layout() {
    let (mut app, _) = App::boot(Options::default());
    let doc = Arc::new(engine::DocInfo {
        id: 1,
        path: PathBuf::new(),
        title: String::new(),
        pages: vec![
            engine::PageSize {
                width: 612.0,
                height: 792.0,
            };
            5
        ],
        outline: Vec::new(),
    });
    app.tab.order.reset(5);
    app.tab.viewer_order.reset(5);
    app.tab.viewer.set_viewport(Size::new(1000.0, 800.0));
    app.tab.viewer.set_document(doc);

    let press = |app: &mut App, key: Named| {
        let _ = app.update(Message::Key(keyboard::Event::KeyPressed {
            key: Key::Named(key),
            modified_key: Key::Named(key),
            physical_key: keyboard::key::Physical::Unidentified(
                keyboard::key::NativeCode::Unidentified,
            ),
            location: keyboard::Location::Standard,
            modifiers: keyboard::Modifiers::default(),
            text: None,
            repeat: false,
        }));
    };

    // Single-page layout steps page by page with smooth scroll animation.
    assert_eq!(app.current_page(), 0);
    press(&mut app, Named::ArrowDown);
    assert!(app.tab.viewer.scrolling());
    settle_scroll(&mut app);
    assert_eq!(app.current_page(), 1);
    assert_eq!(app.tab.page_input, "2");
    // Rapid consecutive ArrowDown presses retarget across multiple pages mid-flight.
    press(&mut app, Named::ArrowDown);
    assert!(app.tab.viewer.scrolling());
    press(&mut app, Named::ArrowDown);
    assert!(app.tab.viewer.scrolling());
    settle_scroll(&mut app);
    assert_eq!(app.current_page(), 3);
    press(&mut app, Named::ArrowUp);
    assert!(app.tab.viewer.scrolling());
    settle_scroll(&mut app);
    assert_eq!(app.current_page(), 2);
    press(&mut app, Named::ArrowUp);
    settle_scroll(&mut app);
    assert_eq!(app.current_page(), 1);
    assert_eq!(app.tab.page_input, "2");

    // Pressing Down on the last page scrolled partway down does not jump backward.
    app.tab.viewer.go_to_page(4);
    app.tab.viewer.scroll_by(0.0, 120.0);
    let bottom_y = app.tab.viewer.page_rect(4).y;
    press(&mut app, Named::ArrowDown);
    assert!(!app.tab.viewer.scrolling());
    assert_eq!(app.current_page(), 4);
    assert_eq!(app.tab.viewer.page_rect(4).y, bottom_y);

    // Double-page layout steps spread by spread with smooth scroll animation: [0,1] -> [2,3] -> [4].
    app.tab.viewer.set_double_page(true);
    app.tab.viewer.go_to_page(1);
    assert_eq!(app.current_page(), 1);
    press(&mut app, Named::ArrowDown);
    assert!(app.tab.viewer.scrolling());
    settle_scroll(&mut app);
    assert_eq!(app.current_page(), 2);
    press(&mut app, Named::ArrowDown);
    assert!(app.tab.viewer.scrolling());
    settle_scroll(&mut app);
    assert_eq!(app.current_page(), 4);
    press(&mut app, Named::ArrowUp);
    assert!(app.tab.viewer.scrolling());
    settle_scroll(&mut app);
    assert_eq!(app.current_page(), 2);
    press(&mut app, Named::ArrowUp);
    assert!(app.tab.viewer.scrolling());
    settle_scroll(&mut app);
    assert_eq!(app.current_page(), 0);

    // Organizer keeps its own grid focus navigation without starting Reader scroll animation.
    app.set_view(ViewMode::Organizer);
    press(&mut app, Named::ArrowDown);
    assert!(!app.tab.viewer.scrolling());

    // Presentation keeps its own immediate page stepping without Reader scroll animation.
    app.set_view(ViewMode::Reader);
    let _ = app.start_presentation(false);
    assert!(!app.tab.viewer.scrolling());
    press(&mut app, Named::ArrowDown);
    assert!(!app.tab.viewer.scrolling());
    assert_eq!(app.current_page(), 1);
    let _ = app.stop_presentation();
}

#[test]
fn language_switch_updates_toasts_and_views() {
    use iced::theme::Base as _;

    let (mut app, _) = App::boot(Options::default());
    assert_eq!(app.language, Language::Zh);

    let _ = app.update(Message::SetLanguage(Language::En));
    assert_eq!(app.language, Language::En);
    assert_eq!(app.theme().name(), "Folio Flow Dark");

    let _ = app.update(Message::ToggleImmersive);
    assert!(
        app.toast
            .as_ref()
            .unwrap()
            .text
            .contains("Immersive mode on")
    );
    let _ = app.update(Message::ToggleImmersive);
    assert!(
        app.toast
            .as_ref()
            .unwrap()
            .text
            .contains("Immersive mode off")
    );

    app.more_open = true;
    app.sidebar.open = true;
    app.motion.sidebar.value = 1.0;
    app.motion.sidebar.target = 1.0;
    let size = Size::new(1600.0, 900.0);
    {
        let mut ui = iced_test::Simulator::with_size(
            iced::Settings {
                default_font: ui::font(),
                ..iced::Settings::default()
            },
            size,
            app.view(),
        );
        assert!(ui.find("Welcome to Folio Flow").is_ok());
        assert!(ui.find("Settings…").is_ok());
        assert!(ui.find("Close Document").is_ok());
        assert!(ui.find("Export…").is_ok());
    }

    // The empty window keeps the sidebar collapsed. A document brings the
    // translated page and bookmark labels back.
    app.tab.viewer.set_document(Arc::new(engine::DocInfo {
        id: 1,
        path: PathBuf::new(),
        title: String::new(),
        pages: vec![engine::PageSize {
            width: 612.0,
            height: 792.0,
        }],
        outline: Vec::new(),
    }));
    let mut ui = iced_test::Simulator::with_size(
        iced::Settings {
            default_font: ui::font(),
            ..iced::Settings::default()
        },
        size,
        app.view(),
    );
    assert!(ui.find("Pages").is_ok());
    assert!(ui.find("Bookmarks").is_ok());
}

#[test]
fn close_document_menu_item_closes_active_document_without_exiting() {
    let size = Size::new(1360.0, 870.0);

    // 1. With no document open, Close Document is visible in the menu but disabled.
    let (mut app, _) = App::boot(Options::default());
    app.more_open = true;
    {
        let mut ui = iced_test::Simulator::with_size(
            iced::Settings {
                default_font: ui::font(),
                ..iced::Settings::default()
            },
            size,
            app.view(),
        );
        assert!(ui.find("关闭当前文档").is_ok());
        ui.click("关闭当前文档").unwrap();
        let messages: Vec<_> = ui.into_messages().collect();
        assert!(
            !messages
                .iter()
                .any(|message| matches!(message, Message::CloseDocument)),
            "disabled menu item must not emit CloseDocument"
        );
    }

    // 2. Open a disposable PDF, verify Close Document emits Message::CloseDocument,
    // closes cleanly, releases the file handle, and allows opening another document.
    let path = std::env::temp_dir().join(format!(
        "folio-close-doc-{}-{}.pdf",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    std::fs::copy(fixture_path(), &path).unwrap();
    let (mut app, _) = App::boot(Options {
        file: Some(path.clone()),
        ..Options::default()
    });
    settle(&mut app, |app| app.document().is_some());
    app.more_open = true;
    {
        let mut ui = iced_test::Simulator::with_size(
            iced::Settings {
                default_font: ui::font(),
                ..iced::Settings::default()
            },
            size,
            app.view(),
        );
        ui.click("关闭当前文档").unwrap();
        let messages: Vec<_> = ui.into_messages().collect();
        assert!(
            messages
                .iter()
                .any(|message| matches!(message, Message::CloseDocument))
        );
    }

    let _ = app.update(Message::CloseDocument);
    assert!(app.document().is_none());
    assert_eq!(app.title(), "Folio Flow");
    assert!(!app.more_open);
    assert!(app.tab.page_input.is_empty());

    // Worker drops the PDFium session so the file can be removed on Windows.
    let deadline = Instant::now() + Duration::from_secs(5);
    while std::fs::remove_file(&path).is_err() {
        assert!(
            Instant::now() < deadline,
            "closing document should release underlying PDF file handle"
        );
        std::thread::sleep(Duration::from_millis(10));
    }

    // 3. Can open another document after closing, and unsaved edits prompt before closing.
    let _ = app.update(Message::Open(Some(fixture_path())));
    settle(&mut app, |app| app.document().is_some());
    let _ = app.update(Message::Rotate(1));
    settle(&mut app, |app| {
        !app.document_busy() && app.tab.edits.dirty()
    });

    let _ = app.update(Message::CloseDocument);
    assert!(app.document().is_some());
    assert_eq!(
        app.dialog.as_ref().map(|dialog| dialog.kind),
        Some(dialog::Kind::Leave)
    );
    let _ = app.update(Message::Dialog(crate::ui::dialog::Message::Leave(
        LeaveChoice::Discard,
    )));
    assert!(app.document().is_none());
    assert!(!app.tab.edits.dirty());
}

#[test]
fn internal_link_jump_supports_back_forward_shortcuts_and_capsule() {
    let (mut app, _) = App::boot(Options {
        file: Some(fixture_path()),
        ..Options::default()
    });
    settle(&mut app, |app| app.document().is_some());

    assert!(!app.can_navigate_back());
    assert!(!app.can_navigate_forward());

    // Start part-way down page 1, then follow an internal link to page 2.
    app.tab.viewer.go_to(0, Some(90.0));
    let origin = app.tab.viewer.reading_position();
    app.follow(Target::Page {
        page: 1,
        top: Some(52.0),
    });
    assert!(app.tab.viewer.scrolling());
    settle_scroll(&mut app);
    let jumped = app.tab.viewer.reading_position();
    assert_eq!(jumped.page, 1);
    assert!(app.can_navigate_back());
    assert_eq!(app.navigation_back_page(), Some(0));
    assert!(!app.can_navigate_forward());

    // Mouse side buttons map to NavigateBack / NavigateForward.
    let back_mouse = window_event(
        iced::Event::Mouse(iced::mouse::Event::ButtonPressed(iced::mouse::Button::Back)),
        iced::event::Status::Ignored,
        window::Id::unique(),
    );
    assert!(
        matches!(back_mouse, Some(Message::WindowInput { message, .. }) if matches!(*message, Message::NavigateBack))
    );
    let fwd_mouse = window_event(
        iced::Event::Mouse(iced::mouse::Event::ButtonPressed(
            iced::mouse::Button::Forward,
        )),
        iced::event::Status::Ignored,
        window::Id::unique(),
    );
    assert!(
        matches!(fwd_mouse, Some(Message::WindowInput { message, .. }) if matches!(*message, Message::NavigateForward))
    );

    // Bottom-right capsule: clicking enabled Back button emits NavigateBack,
    // and clicking disabled Forward button does not leak to Viewer.
    {
        let size = Size::new(1360.0, 870.0);
        let mut ui = iced_test::Simulator::with_size(
            iced::Settings {
                default_font: ui::font(),
                ..iced::Settings::default()
            },
            size,
            app.view(),
        );
        // Capsule is right-aligned with the top-right toolbar (`right = edge`,
        // `bottom = edge`, width 74, height 40).
        let edge = theme::edge_for(app.chrome_style, size.width);
        let back_x = size.width - edge - 74.0 + 6.0 + 15.0;
        let forward_x = back_x + 32.0;
        let capsule_y = size.height - edge - 20.0;
        let press =
            iced::Event::Mouse(iced::mouse::Event::ButtonPressed(iced::mouse::Button::Left));
        let release = iced::Event::Mouse(iced::mouse::Event::ButtonReleased(
            iced::mouse::Button::Left,
        ));
        ui.point_at(Point::new(forward_x, capsule_y));
        ui.simulate([press.clone(), release.clone()]);
        ui.point_at(Point::new(back_x, capsule_y));
        ui.simulate([press, release]);
        let messages: Vec<_> = ui.into_messages().collect();
        assert!(
            messages
                .iter()
                .any(|message| matches!(message, Message::NavigateBack)),
            "expected NavigateBack from bottom-right capsule"
        );
        assert!(
            !messages
                .iter()
                .any(|message| matches!(message, Message::Viewer(_))),
            "disabled Forward button click should not leak to Viewer"
        );
    }

    // Alt+Left goes back smoothly to the exact origin page & offset.
    let _ = app.update(Message::Key(keyboard::Event::KeyPressed {
        key: Key::Named(Named::ArrowLeft),
        modified_key: Key::Named(Named::ArrowLeft),
        physical_key: keyboard::key::Physical::Code(keyboard::key::Code::ArrowLeft),
        location: keyboard::Location::Standard,
        modifiers: keyboard::Modifiers::ALT,
        text: None,
        repeat: false,
    }));
    assert!(app.tab.viewer.scrolling());
    settle_scroll(&mut app);
    let returned = app.tab.viewer.reading_position();
    assert_eq!(returned.page, origin.page);
    assert!((returned.top - origin.top).abs() < 2.0);
    assert!(!app.can_navigate_back());
    assert!(app.can_navigate_forward());
    assert_eq!(app.navigation_forward_page(), Some(1));

    // Ignored in Organizer mode.
    app.set_view(ViewMode::Organizer);
    let _ = app.update(Message::NavigateForward);
    assert!(app.can_navigate_forward());

    // Works again in Reader mode (and in immersive mode) with smooth scroll animation.
    app.set_view(ViewMode::Reader);
    app.immersive = true;
    let _ = app.update(Message::Key(keyboard::Event::KeyPressed {
        key: Key::Named(Named::ArrowRight),
        modified_key: Key::Named(Named::ArrowRight),
        physical_key: keyboard::key::Physical::Code(keyboard::key::Code::ArrowRight),
        location: keyboard::Location::Standard,
        modifiers: keyboard::Modifiers::ALT,
        text: None,
        repeat: false,
    }));
    assert!(app.tab.viewer.scrolling());
    settle_scroll(&mut app);
    let forward = app.tab.viewer.reading_position();
    assert_eq!(forward.page, jumped.page);
    assert!((forward.top - jumped.top).abs() < 2.0);
    assert!(app.can_navigate_back());
    assert!(!app.can_navigate_forward());

    // Closing the document clears navigation history.
    let _ = app.update(Message::CloseDocument);
    assert!(!app.can_navigate_back());
    assert!(!app.can_navigate_forward());
}

#[test]
fn system_theme_option_follows_os_changes_only_when_selected() {
    let (mut app, _) = App::boot(Options::default());
    assert_eq!(app.theme_mode, ThemeMode::Dark);
    assert!(app.palette.is_dark);

    // Open Settings and verify "系统" button emits SetTheme(ThemeMode::System).
    let _ = app.update(Message::ShowSettings);
    app.dialog_motion = Tween::new(1.0);
    {
        let mut ui = iced_test::Simulator::with_size(
            iced::Settings {
                default_font: ui::font(),
                ..iced::Settings::default()
            },
            Size::new(1000.0, 760.0),
            app.view(),
        );
        assert!(ui.find("浅色").is_ok());
        assert!(ui.find("深色").is_ok());
        ui.click("系统").unwrap();
        let messages: Vec<_> = ui.into_messages().collect();
        assert!(
            messages
                .iter()
                .any(|message| matches!(message, Message::SetTheme(ThemeMode::System)))
        );
    }

    // Switching to System tracks OS theme changes in both directions.
    let _ = app.update(Message::SetTheme(ThemeMode::System));
    assert_eq!(app.theme_mode, ThemeMode::System);
    let _ = app.update(Message::SystemThemeChanged(iced::theme::Mode::Light));
    assert!(!app.palette.is_dark);
    let _ = app.update(Message::SystemThemeChanged(iced::theme::Mode::Dark));
    assert!(app.palette.is_dark);

    // Pinning to Light ignores subsequent OS Dark events, then re-selecting System picks up Dark.
    let _ = app.update(Message::SetTheme(ThemeMode::Light));
    assert!(!app.palette.is_dark);
    let _ = app.update(Message::SystemThemeChanged(iced::theme::Mode::Dark));
    assert!(!app.palette.is_dark);
    let _ = app.update(Message::SetTheme(ThemeMode::System));
    assert!(app.palette.is_dark);

    // English settings also render the System option.
    let _ = app.update(Message::SetLanguage(Language::En));
    {
        let mut ui = iced_test::Simulator::with_size(
            iced::Settings {
                default_font: ui::font(),
                ..iced::Settings::default()
            },
            Size::new(1000.0, 760.0),
            app.view(),
        );
        assert!(ui.find("Light").is_ok());
        assert!(ui.find("Dark").is_ok());
        assert!(ui.find("System").is_ok());
    }
}

#[test]
fn opened_primes_tile_budget_before_batched_prefetch_tiles() {
    let doc = Arc::new(DocInfo {
        id: 1,
        path: PathBuf::from("startup-plan.pdf"),
        title: String::new(),
        pages: vec![
            engine::PageSize {
                width: 1191.0,
                height: 670.0,
            };
            10
        ],
        outline: Vec::new(),
    });

    // Precompute the exact tile set `plan()` renders at 1.75x DPI (> 8 MiB)
    // on a separate app so the app under test receives `Opened` + tiles in
    // one uninterrupted `drain()`-style batch without calling `wanted()`.
    let tiles = {
        let (mut probe, _) = App::boot(Options {
            scale_factor: Some(1.75),
            ..Options::default()
        });
        probe.tab.opening = Some(Opening {
            request: 1,
            path: doc.path.clone(),
        });
        let _ = probe.engine_event(engine::Event::Opened {
            request: 1,
            info: Arc::clone(&doc),
        });
        probe.tab.viewer.wanted(0..0).tiles
    };
    let tile_bytes = (engine::TILE as usize) * (engine::TILE as usize) * 4;
    assert!(
        tiles.len() * tile_bytes > 8 * 1024 * 1024,
        "expected startup tile batch to exceed the 8 MiB floor, got {} tiles",
        tiles.len()
    );

    let (mut app, _) = App::boot(Options {
        scale_factor: Some(1.75),
        ..Options::default()
    });
    app.tab.opening = Some(Opening {
        request: 1,
        path: doc.path.clone(),
    });
    let _ = app.engine_event(engine::Event::Opened {
        request: 1,
        info: Arc::clone(&doc),
    });
    for key in tiles {
        let _ = app.engine_event(engine::Event::Tile {
            doc: doc.id,
            key,
            lcd_text: false,
            bitmap: engine::Bitmap {
                width: engine::TILE,
                height: engine::TILE,
                rgba: vec![0; tile_bytes],
            },
        });
    }
    app.sync();

    assert!(
        app.tab.viewer.is_complete(),
        "prefetch tiles in the initial drain batch must not evict visible page-0 tiles"
    );
    assert!(app.tab.viewer.wanted(0..0).tiles.is_empty());
}

#[test]
fn frame_mark_flushes_ready_opening_document_before_first_draw() {
    let size = Size::new(1360.0, 870.0);
    let redraw = || iced::Event::Window(window::Event::RedrawRequested(Instant::now()));

    // Empty launch (not opening): never flushes engine on redraw.
    let (mut app, _) = App::boot(Options::default());
    {
        let mut ui = iced_test::Simulator::with_size(iced::Settings::default(), size, app.view());
        ui.simulate([redraw()]);
        let engine_msgs = ui
            .into_messages()
            .filter(|m| matches!(m, Message::Engine))
            .count();
        assert_eq!(engine_msgs, 0);
    }

    // Opening in progress, but engine has no events queued yet: do not stall.
    app.tab.opening = Some(Opening {
        request: 1,
        path: PathBuf::from("slow.pdf"),
    });
    app.tab.pending.store(false, Ordering::SeqCst);
    {
        let mut ui = iced_test::Simulator::with_size(iced::Settings::default(), size, app.view());
        ui.simulate([redraw()]);
        let engine_msgs = ui
            .into_messages()
            .filter(|m| matches!(m, Message::Engine))
            .count();
        assert_eq!(engine_msgs, 0);
    }

    // Opening document already has queued engine events: flush once before Frame 1 draws.
    app.tab.pending.store(true, Ordering::SeqCst);
    {
        let mut ui = iced_test::Simulator::with_size(iced::Settings::default(), size, app.view());
        ui.simulate([redraw(), redraw()]);
        let engine_msgs = ui
            .into_messages()
            .filter(|m| matches!(m, Message::Engine))
            .count();
        assert_eq!(engine_msgs, 1);
    }
}

#[test]
fn initial_window_show_runs_once_with_theme_canvas_color() {
    let (mut app, _) = App::boot(Options::default());
    app.window_rt.shown = false;

    assert_ne!(
        native_window::window_canvas_color(Palette::DARK),
        native_window::window_canvas_color(Palette::LIGHT)
    );

    let _ = app.update(Message::WindowSize(Size::new(1360.0, 870.0)));
    assert!(app.window_rt.shown);

    let _ = app.update(Message::ScaleFactor(1.75));
    assert!(app.window_rt.shown);
}

#[test]
fn annotation_dirty_leave_prompt_save_reopen_and_raster_export_respect_eye_toggle() {
    let root = std::env::temp_dir().join(format!("folio-app-ann-stage3-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(&root).unwrap();
    let pdf_path = root.join("annotated.pdf");
    std::fs::copy(fixture_path(), &pdf_path).unwrap();

    let (mut app, _) = App::boot(Options {
        file: Some(pdf_path.clone()),
        sidebar: Some("hidden".into()),
        ..Options::default()
    });
    settle(&mut app, |a| {
        a.tab.opening.is_none() && a.document().is_some()
    });
    assert!(!app.is_dirty());

    // Enter annotation mode, draw a filled red rectangle on page 0.
    let _ = app.update(Message::Annotation(AnnotationMessage::ToggleMode));
    let _ = app.update(Message::Annotation(AnnotationMessage::SelectTool(
        ToolId::Rect,
    )));
    let _ = app.update(Message::Annotation(AnnotationMessage::ToggleFill(true)));
    let _ = app.update(Message::Annotation(AnnotationMessage::SetColorFor {
        target: crate::annotation::color::ColorTarget::Fill,
        rgba: [1.0, 0.0, 0.0, 1.0],
    }));

    let view = PageView::new(
        Rectangle::new(Point::ORIGIN, Size::new(600.0, 800.0)),
        Size::new(612.0, 792.0),
        0,
        crate::engine::NormalizedCrop::FULL,
    );
    let hit0 = make_page_hit(0, view, Point::new(80.0, 80.0));
    let hit1 = make_page_hit(0, view, Point::new(360.0, 320.0));
    assert!(app.tab.annotation.pointer_down(hit0, false).consumed);
    app.tab
        .annotation
        .pointer_drag(hit1.point_vis, hit1.view, PointerMods::default());
    assert!(app.tab.annotation.pointer_up().recorded_edit);
    app.record_annotation_undo();

    // Annotation-only edit marks App dirty even when page edits are clean.
    assert!(!app.tab.edits.dirty());
    assert!(app.is_dirty());
    assert!(app.title().starts_with("● "));

    // Trying to close the dirty annotated document shows the unsaved Leave dialog; choosing Save persists!
    let _ = app.update(Message::CloseDocument);
    assert_eq!(app.dialog.as_ref().unwrap().kind, dialog::Kind::Leave);
    let _ = app.update(Message::Dialog(crate::ui::dialog::Message::Leave(
        LeaveChoice::Save,
    )));
    settle(&mut app, |a| !a.document_busy() && a.document().is_none());
    assert!(!app.is_dirty());

    // Reopen the saved PDF: lossless annotations load automatically via AnnotationsLoaded!
    app.open(pdf_path.clone());
    settle(&mut app, |a| {
        a.tab.opening.is_none()
            && a.document().is_some_and(|d| d.path == pdf_path)
            && a.tab.annotation.total_count() == 1
    });
    assert_eq!(app.tab.annotation.total_count(), 1);
    assert!(app.tab.annotation.visible);
    assert!(!app.is_dirty());

    // Raster PNG export with Eye ON vs Eye OFF produces different pixels!
    let settings = crate::engine::raster::Settings {
        format: crate::engine::raster::Format::Png,
        dpi: 72.0,
        quality: 90,
    };
    let out_visible = root.join("export_visible");
    let snap_vis = app.annotation_export_snapshot();
    let req_vis = app.tab.engine.export_raster_with_annotations(
        out_visible.clone(),
        settings,
        Some(vec![0]),
        Some(snap_vis),
    );
    app.tab.pending_job = Some(PendingJob {
        request: req_vis,
        doc: app.document().unwrap().id,
        kind: JobKind::Raster,
        path: out_visible.clone(),
    });
    settle(&mut app, |a| !a.document_busy());

    // Toggle Eye OFF and export again.
    let _ = app.update(Message::Annotation(AnnotationMessage::ToggleVisible));
    assert!(!app.tab.annotation.visible);
    let out_hidden = root.join("export_hidden");
    let snap_hid = app.annotation_export_snapshot();
    let req_hid = app.tab.engine.export_raster_with_annotations(
        out_hidden.clone(),
        settings,
        Some(vec![0]),
        Some(snap_hid),
    );
    app.tab.pending_job = Some(PendingJob {
        request: req_hid,
        doc: app.document().unwrap().id,
        kind: JobKind::Raster,
        path: out_hidden.clone(),
    });
    settle(&mut app, |a| !a.document_busy());

    let vis_png = std::fs::read_dir(&out_visible)
        .unwrap()
        .next()
        .unwrap()
        .unwrap()
        .path();
    let hid_png = std::fs::read_dir(&out_hidden)
        .unwrap()
        .next()
        .unwrap()
        .unwrap()
        .path();
    let vis_bytes = std::fs::read(vis_png).unwrap();
    let hid_bytes = std::fs::read(hid_png).unwrap();
    assert_ne!(
        vis_bytes, hid_bytes,
        "PNG export with Eye ON must burn visible annotations differently from Eye OFF"
    );

    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn empty_window_opens_document_via_welcome_button_dialog_recent_and_drop() {
    for chrome in [theme::ChromeStyle::Windows, theme::ChromeStyle::MacOs] {
        let (mut app, _) = App::boot(Options {
            chrome: Some(chrome),
            ..Options::default()
        });
        assert!(app.document().is_none());
        assert!(!app.tab.annotation.is_dirty());
        assert!(!app.is_dirty());

        // 1. Welcome screen primary button is reachable and emits `Message::OpenDialog`.
        {
            let mut ui = iced_test::Simulator::with_size(
                iced::Settings {
                    default_font: ui::font(),
                    ..iced::Settings::default()
                },
                WINDOW,
                app.view(),
            );
            ui.click("打开文件").unwrap();
            let msgs: Vec<_> = ui.into_messages().collect();
            assert!(msgs.iter().any(|m| matches!(m, Message::OpenDialog)));
        }

        // 2. Picking a file (`Message::Open(Some(..))`) from an empty window opens cleanly
        //    without being swallowed by `request_leave`.
        let _ = app.update(Message::Open(Some(fixture_path())));
        assert!(app.dialog.is_none());
        assert!(app.tab.opening.is_some());
        settle(&mut app, |a| {
            a.tab.opening.is_none() && a.document().is_some()
        });
        assert_eq!(app.tab.viewer.page_count(), 3);
        assert!(!app.is_dirty());

        // 3. Close document -> return to empty welcome state -> open via File Drop.
        let _ = app.update(Message::CloseDocument);
        assert!(app.document().is_none());
        assert!(!app.is_dirty());

        let _ = app.update(Message::DropAt {
            paths: vec![fixture_path()],
            point: Some(Point::new(680.0, 420.0)),
        });
        settle(&mut app, |a| {
            a.tab.opening.is_none() && a.document().is_some()
        });
        assert_eq!(app.tab.viewer.page_count(), 3);

        // 4. Close again -> open via `Message::OpenRecent`.
        let _ = app.update(Message::CloseDocument);
        assert!(app.document().is_none());
        assert!(!app.is_dirty());
        let _ = app.update(Message::OpenRecent(fixture_path()));
        settle(&mut app, |a| {
            a.tab.opening.is_none() && a.document().is_some()
        });
        assert_eq!(app.tab.viewer.page_count(), 3);
    }
}

#[test]
fn empty_window_collapses_the_sidebar_until_a_document_opens() {
    let (mut app, _) = App::boot(Options::default());
    assert!(!app.sidebar.open);
    let _ = app.update(Message::ToggleSidebar);
    assert!(!app.sidebar.open, "an empty window has no sidebar to open");
    app.open(PathBuf::from("first.pdf"));
    assert!(
        app.sidebar.open,
        "the first document brings the sidebar back"
    );

    let (mut app, _) = App::boot(Options::default());
    app.tab.viewer.set_document(Arc::new(engine::DocInfo {
        id: 1,
        path: PathBuf::from("notes.pdf"),
        title: String::new(),
        pages: vec![engine::PageSize {
            width: 612.0,
            height: 792.0,
        }],
        outline: Vec::new(),
    }));
    app.sidebar.open = false;
    let _ = app.update(Message::CloseDocument);
    assert!(!app.sidebar.open);
    app.open(PathBuf::from("again.pdf"));
    assert!(
        !app.sidebar.open,
        "closing with the sidebar shut should keep the next document shut"
    );
}

#[test]
fn welcome_lists_recent_documents_and_reopens_the_one_you_pick() {
    let (mut app, _) = App::boot(Options::default());
    let recent = PathBuf::from("C:/notes/brand.pdf");
    app.recent_files = vec![recent.clone()];
    let mut ui = iced_test::Simulator::with_size(
        iced::Settings {
            default_font: ui::font(),
            ..iced::Settings::default()
        },
        WINDOW,
        app.view(),
    );
    ui.click("brand.pdf").unwrap();
    let msgs: Vec<_> = ui.into_messages().collect();
    assert!(
        msgs.iter()
            .any(|m| matches!(m, Message::OpenRecent(path) if path == &recent))
    );
}

#[test]
fn welcome_recent_card_delete_shows_only_while_hovered_and_drops_that_file() {
    let (mut app, _) = App::boot(Options::default());
    let dropped = PathBuf::from("C:/notes/brand.pdf");
    let kept = PathBuf::from("C:/notes/kept.pdf");
    app.recent_files = vec![dropped.clone(), kept.clone()];
    let settings = iced::Settings {
        default_font: ui::font(),
        ..iced::Settings::default()
    };

    let mut resting = iced_test::Simulator::with_size(settings.clone(), WINDOW, app.view());
    resting.click("brand.pdf").unwrap();
    let opened: Vec<_> = resting.into_messages().collect();
    assert!(
        opened
            .iter()
            .any(|m| matches!(m, Message::OpenRecent(path) if path == &dropped))
    );
    assert!(
        !opened
            .iter()
            .any(|message| matches!(message, Message::RemoveRecent(_)))
    );

    let mut hover = iced_test::Simulator::with_size(settings.clone(), WINDOW, app.view());
    let label = hover.find("brand.pdf").expect("recent card label");
    let label_bounds = label.visible_bounds().unwrap();
    let on_card = label_bounds.center();
    hover.point_at(on_card);
    hover.simulate([iced::Event::Mouse(iced::mouse::Event::CursorMoved {
        position: on_card,
    })]);
    let hovered: Vec<_> = hover.into_messages().collect();
    assert!(
        hovered.iter().any(|message| matches!(
            message,
            Message::RecentCardHover { path, hovered: true } if path == &dropped
        )),
        "moving onto a recent card should reveal its delete button, got {hovered:?}"
    );

    let _ = app.update(Message::RecentCardHover {
        path: dropped.clone(),
        hovered: true,
    });
    assert_eq!(app.recent_hover.as_ref(), Some(&dropped));

    let mut hovered_ui = iced_test::Simulator::with_size(settings, WINDOW, app.view());
    let label = hovered_ui.find("brand.pdf").expect("hovered recent card");
    let bounds = label.visible_bounds().unwrap();
    // The control sits in the card's top-right corner, above the filename.
    let remove_at = Point::new(bounds.x + bounds.width - 5.0, bounds.y - 69.0);
    hovered_ui.point_at(remove_at);
    hovered_ui.simulate([
        iced::Event::Mouse(iced::mouse::Event::ButtonPressed(iced::mouse::Button::Left)),
        iced::Event::Mouse(iced::mouse::Event::ButtonReleased(
            iced::mouse::Button::Left,
        )),
    ]);
    let removed: Vec<_> = hovered_ui.into_messages().collect();
    assert!(
        removed.iter().any(|message| matches!(
            message,
            Message::RemoveRecent(path) if path == &dropped
        )),
        "the corner button should remove this card, bounds {bounds:?}, click {remove_at:?}, got {removed:?}"
    );
    assert!(
        !removed
            .iter()
            .any(|message| matches!(message, Message::OpenRecent(_)))
    );

    let _ = app.update(Message::RemoveRecent(dropped.clone()));
    assert_eq!(app.recent_files, vec![kept.clone()]);
    assert!(app.recent_hover.is_none());

    let _ = app.update(Message::RecentCardHover {
        path: kept.clone(),
        hovered: true,
    });
    let _ = app.update(Message::RecentCardHover {
        path: dropped,
        hovered: false,
    });
    assert_eq!(app.recent_hover.as_ref(), Some(&kept));
}

#[test]
fn pinned_welcome_files_stay_in_front_and_cannot_be_dropped() {
    let (mut app, _) = App::boot(Options::default());
    let notes = std::env::temp_dir().join("folio-test-notes");
    let pinned = notes.join("pinned.pdf");
    let other = notes.join("other.pdf");
    app.recent_files = vec![other.clone(), pinned.clone()];

    let _ = app.update(Message::ToggleRecentPin(pinned.clone()));
    assert_eq!(app.pinned_files, vec![pinned.clone()]);
    assert_eq!(app.recent_files, vec![other.clone()]);
    assert_eq!(
        app.listed_recent_files(),
        vec![pinned.clone(), other.clone()]
    );

    app.record_recent(pinned.clone());
    assert_eq!(app.pinned_files, vec![pinned.clone()]);
    assert_eq!(app.recent_files, vec![other.clone()]);

    for index in 0..12 {
        app.record_recent(notes.join(format!("new-{index}.pdf")));
    }
    assert_eq!(app.pinned_files, vec![pinned.clone()]);
    assert_eq!(app.recent_files.len(), crate::preferences::MAX_RECENT_FILES);
    assert!(!app.recent_files.iter().any(|path| path == &pinned));
    assert_eq!(app.listed_recent_files()[0], pinned);

    let _ = app.update(Message::RemoveRecent(pinned.clone()));
    assert_eq!(app.pinned_files, vec![pinned.clone()]);

    let _ = app.update(Message::ClearRecentFiles);
    assert!(app.recent_files.is_empty());
    assert_eq!(app.listed_recent_files(), vec![pinned.clone()]);

    let _ = app.update(Message::ToggleRecentPin(pinned.clone()));
    assert!(app.pinned_files.is_empty());
    assert_eq!(app.recent_files, vec![pinned.clone()]);
}

#[test]
fn welcome_pin_stays_visible_and_the_close_button_does_not() {
    let (mut app, _) = App::boot(Options::default());
    let pinned = std::env::temp_dir()
        .join("folio-test-notes")
        .join("brand.pdf");
    app.recent_files = vec![pinned.clone()];
    let settings = iced::Settings {
        default_font: ui::font(),
        ..iced::Settings::default()
    };

    let mut resting = iced_test::Simulator::with_size(settings.clone(), WINDOW, app.view());
    let label = resting.find("brand.pdf").expect("recent card label");
    let bounds = label.visible_bounds().unwrap();
    let pin_at = Point::new(bounds.x + 5.0, bounds.y - 69.0);
    resting.point_at(pin_at);
    resting.simulate([
        iced::Event::Mouse(iced::mouse::Event::ButtonPressed(iced::mouse::Button::Left)),
        iced::Event::Mouse(iced::mouse::Event::ButtonReleased(
            iced::mouse::Button::Left,
        )),
    ]);
    let resting_click: Vec<_> = resting.into_messages().collect();
    assert!(
        !resting_click
            .iter()
            .any(|message| matches!(message, Message::ToggleRecentPin(_))),
        "an unpinned card hides its pin until hover, bounds {bounds:?}, click {pin_at:?}, got {resting_click:?}"
    );

    let _ = app.update(Message::RecentCardHover {
        path: pinned.clone(),
        hovered: true,
    });
    let mut hovered = iced_test::Simulator::with_size(settings.clone(), WINDOW, app.view());
    let label = hovered.find("brand.pdf").expect("hovered recent card");
    let bounds = label.visible_bounds().unwrap();
    let pin_at = Point::new(bounds.x + 5.0, bounds.y - 69.0);
    hovered.point_at(pin_at);
    hovered.simulate([
        iced::Event::Mouse(iced::mouse::Event::ButtonPressed(iced::mouse::Button::Left)),
        iced::Event::Mouse(iced::mouse::Event::ButtonReleased(
            iced::mouse::Button::Left,
        )),
    ]);
    let pinned_click: Vec<_> = hovered.into_messages().collect();
    assert!(
        pinned_click.iter().any(|message| matches!(
            message,
            Message::ToggleRecentPin(path) if path == &pinned
        )),
        "hovering a recent card should expose the pin, bounds {bounds:?}, click {pin_at:?}, got {pinned_click:?}"
    );
    assert!(
        !pinned_click
            .iter()
            .any(|message| matches!(message, Message::OpenRecent(_)))
    );

    let _ = app.update(Message::ToggleRecentPin(pinned.clone()));
    app.recent_hover = None;
    let mut pinned_ui = iced_test::Simulator::with_size(settings, WINDOW, app.view());
    let label = pinned_ui.find("brand.pdf").expect("pinned recent card");
    let bounds = label.visible_bounds().unwrap();
    let pin_at = Point::new(bounds.x + 5.0, bounds.y - 69.0);
    let remove_at = Point::new(bounds.x + bounds.width - 5.0, bounds.y - 69.0);
    pinned_ui.point_at(remove_at);
    pinned_ui.simulate([
        iced::Event::Mouse(iced::mouse::Event::ButtonPressed(iced::mouse::Button::Left)),
        iced::Event::Mouse(iced::mouse::Event::ButtonReleased(
            iced::mouse::Button::Left,
        )),
    ]);
    let removed: Vec<_> = pinned_ui.into_messages().collect();
    assert!(
        !removed
            .iter()
            .any(|message| matches!(message, Message::RemoveRecent(_))),
        "a pinned card has no delete button, got {removed:?}"
    );

    let mut pinned_ui = iced_test::Simulator::with_size(
        iced::Settings {
            default_font: ui::font(),
            ..iced::Settings::default()
        },
        WINDOW,
        app.view(),
    );
    pinned_ui.point_at(pin_at);
    pinned_ui.simulate([
        iced::Event::Mouse(iced::mouse::Event::ButtonPressed(iced::mouse::Button::Left)),
        iced::Event::Mouse(iced::mouse::Event::ButtonReleased(
            iced::mouse::Button::Left,
        )),
    ]);
    let unpin: Vec<_> = pinned_ui.into_messages().collect();
    assert!(
        unpin.iter().any(|message| matches!(
            message,
            Message::ToggleRecentPin(path) if path == &pinned
        )),
        "the pin stays clickable without hovering, bounds {bounds:?}, click {pin_at:?}, got {unpin:?}"
    );
}

#[test]
fn unified_undo_timeline_stays_synced_with_coalesced_sliders_nudges_and_page_edits() {
    let (mut app, _) = App::boot(Options {
        file: Some(fixture_path()),
        sidebar: Some("hidden".into()),
        ..Options::default()
    });
    settle(&mut app, |a| {
        a.tab.opening.is_none() && a.document().is_some()
    });

    // 1. Draw a rectangle on page 0.
    let _ = app.update(Message::Annotation(AnnotationMessage::ToggleMode));
    let _ = app.update(Message::Annotation(AnnotationMessage::SelectTool(
        ToolId::Rect,
    )));
    let view = PageView::new(
        Rectangle::new(Point::ORIGIN, Size::new(600.0, 800.0)),
        Size::new(612.0, 792.0),
        0,
        crate::engine::NormalizedCrop::FULL,
    );
    let hit0 = make_page_hit(0, view, Point::new(80.0, 80.0));
    let hit1 = make_page_hit(0, view, Point::new(300.0, 260.0));
    assert!(app.tab.annotation.pointer_down(hit0, false).consumed);
    app.tab
        .annotation
        .pointer_drag(hit1.point_vis, hit1.view, PointerMods::default());
    assert!(app.tab.annotation.pointer_up().recorded_edit);
    assert!(app.tab.annotation.selected().is_none());
    app.record_annotation_undo();
    assert_eq!(app.tab.undo_timeline.len(), 1);

    // Select the drawn rectangle before adjusting its stroke width and opacity sliders.
    let _ = app.update(Message::Annotation(AnnotationMessage::SelectTool(
        ToolId::Select,
    )));
    assert!(app.tab.annotation.pointer_down(hit0, false).consumed);
    let _ = app.tab.annotation.pointer_up();
    assert!(app.tab.annotation.selected().is_some());

    // 2. Drag StrokeWidth slider across 8 ticks -> App::undo_timeline grows by only 1!
    for w in [3.0, 4.0, 5.5, 7.0, 8.5, 9.5, 11.0, 12.0] {
        let _ = app.update(Message::Annotation(AnnotationMessage::SetStrokeWidth(w)));
    }
    assert_eq!(app.tab.undo_timeline.len(), 2);
    assert!(
        (app.tab
            .annotation
            .selected_annotation()
            .unwrap()
            .style
            .stroke_width
            - 12.0)
            .abs()
            < 1e-6
    );

    // 3. Rotate page 0, Undo while busy (guarded without corrupting timeline!), settle,
    //    then Undo that page rotation and drag Opacity: PageEdit redo stack must clear symmetrically.
    let _ = app.update(Message::Rotate(1));
    assert_eq!(app.tab.undo_timeline.len(), 3);
    // Pressing Undo while engine edit is still in-flight preserves the timeline entry cleanly!
    let _ = app.update(Message::Undo);
    assert_eq!(app.tab.undo_timeline.len(), 3);
    assert!(app.tab.redo_timeline.is_empty());

    settle(&mut app, |a| !a.document_busy());
    let _ = app.update(Message::Undo);
    settle(&mut app, |a| !a.document_busy());
    assert!(app.tab.edits.can_redo());
    assert!(app.can_redo());

    for op in [0.85, 0.7, 0.55, 0.4] {
        let _ = app.update(Message::Annotation(AnnotationMessage::SetOpacity(op)));
    }
    assert!(!app.tab.edits.can_redo());
    assert!(!app.can_redo());
    assert_eq!(app.tab.undo_timeline.len(), 3);

    // 4. Three Undos cleanly revert: Opacity drag -> StrokeWidth drag -> Creation!
    let _ = app.update(Message::Undo);
    assert!(
        (app.tab
            .annotation
            .selected_annotation()
            .unwrap()
            .style
            .opacity
            - 1.0)
            .abs()
            < 1e-6
    );
    assert!(
        (app.tab
            .annotation
            .selected_annotation()
            .unwrap()
            .style
            .stroke_width
            - 12.0)
            .abs()
            < 1e-6
    );

    let _ = app.update(Message::Undo);
    assert!(
        (app.tab
            .annotation
            .selected_annotation()
            .unwrap()
            .style
            .stroke_width
            - crate::annotation::model::AnnotationStyle::default_shape().stroke_width)
            .abs()
            < 1e-6
    );

    let _ = app.update(Message::Undo);
    assert!(!app.tab.annotation.has_any_annotations());
    assert!(!app.is_dirty());
}

#[test]
fn copied_page_pastes_after_the_current_page_and_undoes() {
    let (mut source, _) = App::boot(Options {
        file: Some(fixture_path()),
        ..Options::default()
    });
    settle(&mut source, |app| {
        app.tab.opening.is_none() && app.document().is_some()
    });
    let source_pages = source.tab.viewer.page_count();
    assert!(source_pages >= 1);
    source.tab.viewer.go_to_page(0);
    source.copy_pages_to_clipboard();
    settle(&mut source, |app| app.tab.page_copy.is_none());
    assert!(super::page_clipboard::load().is_some());

    let pasted = std::env::temp_dir().join(format!(
        "folio-page-paste-{}.pdf",
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    std::fs::copy(fixture_path(), &pasted).unwrap();
    let (mut dest, _) = App::boot(Options {
        file: Some(pasted.clone()),
        ..Options::default()
    });
    settle(&mut dest, |app| {
        app.tab.opening.is_none() && app.document().is_some()
    });
    let dest_pages = dest.tab.viewer.page_count();
    dest.tab.viewer.go_to_page(0);
    dest.paste_pages_from_clipboard();
    settle(&mut dest, |app| !app.document_busy());
    assert_eq!(dest.tab.viewer.page_count(), dest_pages + 1);
    assert_eq!(dest.current_page(), 1);
    assert!(dest.is_dirty());
    assert_eq!(source.tab.viewer.page_count(), source_pages);

    let _ = dest.update(Message::Undo);
    settle(&mut dest, |app| !app.document_busy());
    assert_eq!(dest.tab.viewer.page_count(), dest_pages);
    assert!(!dest.is_dirty());
    let _ = std::fs::remove_file(pasted);
}

#[test]
fn copied_pages_can_be_pasted_before_the_source_tab_drains() {
    super::page_clipboard::clear();
    let (mut source, _) = App::boot(Options {
        file: Some(fixture_path()),
        ..Options::default()
    });
    settle(&mut source, |app| {
        app.tab.opening.is_none() && app.document().is_some()
    });
    super::page_clipboard::clear();
    source.tab.viewer.go_to_page(0);
    source.copy_pages_to_clipboard();
    let started = Instant::now();
    while super::page_clipboard::load().is_none() {
        assert!(
            started.elapsed() < Duration::from_secs(20),
            "copied pages never reached the clipboard"
        );
        std::thread::sleep(Duration::from_millis(2));
    }

    let pasted = std::env::temp_dir().join(format!(
        "folio-page-paste-early-{}.pdf",
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    std::fs::copy(fixture_path(), &pasted).unwrap();
    let (mut dest, _) = App::boot(Options {
        file: Some(pasted.clone()),
        ..Options::default()
    });
    settle(&mut dest, |app| {
        app.tab.opening.is_none() && app.document().is_some()
    });
    let dest_pages = dest.tab.viewer.page_count();
    dest.tab.viewer.go_to_page(0);
    dest.paste_pages_from_clipboard();
    settle(&mut dest, |app| !app.document_busy());
    assert_eq!(dest.tab.viewer.page_count(), dest_pages + 1);
    let _ = std::fs::remove_file(pasted);
}

#[test]
fn copying_a_page_with_unsaved_annotations_warns_to_save_first() {
    let (mut app, _) = App::boot(Options {
        file: Some(fixture_path()),
        ..Options::default()
    });
    settle(&mut app, |app| {
        app.tab.opening.is_none() && app.document().is_some()
    });
    let rgba = image::RgbaImage::from_pixel(8, 8, image::Rgba([220, 60, 80, 255]));
    let (_, _, png) = crate::annotation::image_store::encode_rgba_image(&rgba).unwrap();
    let source = app.current_source();
    let inserted = app.tab.annotation.insert_image_annotation(
        source,
        crate::annotation::geometry::PageView::new(
            Rectangle::new(Point::ORIGIN, Size::new(400.0, 500.0)),
            Size::new(400.0, 500.0),
            0,
            crate::engine::NormalizedCrop::FULL,
        ),
        Point::new(200.0, 250.0),
        8,
        8,
        png,
    );
    assert!(inserted);
    let _ = app.update(Message::Annotation(AnnotationMessage::ToggleMode));
    assert!(app.tab.annotation.mode_open);
    let _ = app.key_pressed(Key::Character("c".into()), keyboard::Modifiers::COMMAND);
    settle(&mut app, |app| app.tab.page_copy.is_none());
    let toast = app.toast.as_ref().expect("copy toast");
    assert_eq!(toast.text, app.language.copied_pages(1));
    assert!(super::page_clipboard::load().is_some());
}

#[test]
fn insert_blank_page_adds_page_after_active_and_undoes_cleanly() {
    let (mut app, _) = App::boot(Options {
        file: Some(fixture_path()),
        chrome: Some(theme::ChromeStyle::MacOs),
        ..Options::default()
    });
    settle(&mut app, |a| {
        a.tab.opening.is_none() && a.document().is_some()
    });
    let initial_pages = app.tab.viewer.page_count();
    assert!(initial_pages >= 2);

    // Move to page 1 (0-based index 0) and insert a blank page right after it.
    app.tab.viewer.go_to_page(0);
    let _ = app.update(Message::InsertBlankPage);
    settle(&mut app, |a| !a.document_busy());
    assert_eq!(app.tab.viewer.page_count(), initial_pages + 1);
    assert!(app.is_dirty());
    // Focus moves to the newly inserted blank page (index 1, 1-based page 2).
    assert_eq!(app.current_page(), 1);
    assert_eq!(app.tab.page_input, "2");

    // Undo removes the inserted blank page cleanly.
    let _ = app.update(Message::Undo);
    settle(&mut app, |a| !a.document_busy());
    assert_eq!(app.tab.viewer.page_count(), initial_pages);
    assert!(!app.is_dirty());
}

#[test]
fn alt_drag_clones_page_with_mid_drag_flyback_and_undo() {
    let (mut app, _) = App::boot(Options {
        file: Some(fixture_path()),
        ..Options::default()
    });
    settle(&mut app, |a| {
        a.tab.opening.is_none() && a.document().is_some()
    });
    let initial_pages = app.tab.viewer.page_count();
    assert_eq!(initial_pages, 3);
    assert_eq!(app.tab.order.as_sources(), &[0, 1, 2]);

    // Normal move-drag previews reordering source 0 to slot 2.
    let _ = app.update(Message::Sidebar(crate::ui::sidebar::Message::PageDrag {
        source: 0,
        slot: 2,
        scroll: 0.0,
        clone: false,
        commit: false,
    }));
    assert_eq!(app.tab.order.as_sources(), &[1, 2, 0]);
    assert_eq!(app.clone_drag_slot_for(file_drop::Zone::Sidebar), None);

    // Pressing Alt mid-drag restores original order (triggering FLIP fly-back)
    // and opens a clone insertion gap at slot 2.
    let _ = app.update(Message::Sidebar(crate::ui::sidebar::Message::PageDrag {
        source: 0,
        slot: 2,
        scroll: 0.0,
        clone: true,
        commit: false,
    }));
    assert_eq!(app.tab.order.as_sources(), &[0, 1, 2]);
    assert_eq!(app.clone_drag_slot_for(file_drop::Zone::Sidebar), Some(2));

    // Releasing with Alt held clones source 0 at slot 2.
    let _ = app.update(Message::Sidebar(crate::ui::sidebar::Message::PageDrag {
        source: 0,
        slot: 2,
        scroll: 0.0,
        clone: true,
        commit: true,
    }));
    assert!(app.document_busy());
    settle(&mut app, |a| !a.document_busy());
    assert_eq!(app.tab.viewer.page_count(), 4);
    assert_eq!(app.tab.order.as_sources(), &[0, 1, 3, 2]);
    assert_eq!(app.clone_drag_slot_for(file_drop::Zone::Sidebar), None);
    assert!(app.is_dirty());

    // Undo removes only the cloned page and restores the original 3 pages.
    let _ = app.update(Message::Undo);
    settle(&mut app, |a| !a.document_busy());
    assert_eq!(app.tab.viewer.page_count(), 3);
    assert_eq!(app.tab.order.as_sources(), &[0, 1, 2]);
    assert!(!app.is_dirty());
}

#[test]
fn viewer_wheel_scroll_reveals_active_page_in_sidebar_consistently() {
    let (mut app, _) = App::boot(Options {
        file: Some(fixture_path()),
        ..Options::default()
    });
    settle(&mut app, |a| {
        a.tab.opening.is_none() && a.document().is_some()
    });
    // Use a short sidebar height so page 3 is initially below the sidebar viewport.
    app.sidebar.open = true;
    app.sidebar.show(sidebar::Tab::Pages);
    app.sidebar.set_pages_size(
        Size::new(220.0, 160.0),
        app.tab.viewer.page_count(),
        &app.tab.order,
        &app.tab.viewer_order,
    );
    assert_eq!(app.current_page(), 0);
    assert_eq!(app.sidebar.offset, 0.0);

    // Smooth wheel-scroll the viewer down to the last page via Message::Animate.
    let _ = app.update(Message::Viewer(Interaction::Scrolled {
        dx: 0.0,
        dy: 10_000.0,
    }));
    let start = Instant::now();
    let mut both_scrolling = false;
    for step in 1..=40 {
        both_scrolling |= app.tab.viewer.scrolling() && app.sidebar.scrolling();
        let before = app.probe.sync_count;
        let _ = app.update(Message::Animate(start + Duration::from_millis(step * 16)));
        assert_eq!(app.probe.sync_count - before, 1, "frame {step}");
    }
    assert!(both_scrolling);
    assert_eq!(app.current_page(), 2);
    assert!(
        app.sidebar.offset > 0.0,
        "sidebar should scroll to reveal the active page after viewer wheel scroll"
    );
}

#[test]
fn organizer_selection_syncs_and_animates_sidebar_when_manually_opened() {
    let (mut app, _) = App::boot(Options {
        file: Some(fixture_path()),
        ..Options::default()
    });
    settle(&mut app, |a| {
        a.tab.opening.is_none() && a.document().is_some()
    });
    let _ = app.update(Message::SetView(ViewMode::Organizer));
    // Manually open the sidebar in Organizer with a short height so page 3 is offscreen.
    let _ = app.update(Message::ToggleSidebar);
    app.sidebar.show(sidebar::Tab::Pages);
    app.sidebar.set_pages_size(
        Size::new(220.0, 160.0),
        app.tab.viewer.page_count(),
        &app.tab.order,
        &app.tab.viewer_order,
    );
    assert!(app.sidebar.open);
    assert_eq!(app.sidebar.offset, 0.0);

    // Click page 3 in Organizer: sidebar smoothly animates to reveal it.
    let _ = app.update(Message::Organizer(crate::ui::organizer::Message::Clicked {
        slot: 2,
        modifiers: keyboard::Modifiers::default(),
        double_click: false,
    }));
    assert!(app.sidebar.scrolling());
    let start = Instant::now();
    for step in 1..=40 {
        let _ = app.update(Message::Animate(start + Duration::from_millis(step * 16)));
    }
    assert!(
        app.sidebar.offset > 0.0,
        "manually opened sidebar in Organizer should smoothly reveal clicked page"
    );
}

#[test]
fn annotation_mode_image_drop_inserts_on_canvas_and_opens_outside_canvas() {
    let dir = std::env::temp_dir().join(format!(
        "folio-ann-drop-{}",
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    std::fs::create_dir_all(&dir).unwrap();
    let img_path = dir.join("sticker.png");
    let rgba = image::RgbaImage::from_pixel(64, 48, image::Rgba([220, 60, 80, 255]));
    rgba.save(&img_path).unwrap();

    let (mut app, _) = App::boot(Options {
        file: Some(fixture_path()),
        ..Options::default()
    });
    settle(&mut app, |a| {
        a.tab.opening.is_none() && a.document().is_some()
    });
    let pdf_doc_id = app.document().unwrap().id;
    let _ = app.update(Message::Annotation(AnnotationMessage::ToggleMode));
    assert!(app.tab.annotation.mode_open);

    // 1. Dropping image onto the viewer canvas in Annotation Mode inserts an image annotation.
    let canvas = app.viewer_canvas_bounds();
    let canvas_center = Point::new(canvas.center_x(), canvas.center_y());
    let _ = app.update(Message::DropAt {
        paths: vec![img_path.clone()],
        point: Some(canvas_center),
    });
    assert_eq!(app.document().unwrap().id, pdf_doc_id);
    assert_eq!(app.tab.annotation.total_count(), 1);
    assert!(app.tab.annotation.selected().is_none());

    // 2. Clipboard paste in Annotation Mode inserts image and text annotations with Undo.
    let (_, _, png) = crate::annotation::image_store::encode_rgba_image(&rgba).unwrap();
    app.insert_clipboard_annotation(crate::annotation::clipboard::ClipboardContent::Image {
        width: 64,
        height: 48,
        png,
    });
    app.insert_clipboard_annotation(crate::annotation::clipboard::ClipboardContent::Text(
        "粘贴文本批注".to_string(),
    ));
    assert_eq!(app.tab.annotation.total_count(), 3);
    assert!(app.tab.annotation.selected().is_none());
    let _ = app.update(Message::Undo);
    assert_eq!(app.tab.annotation.total_count(), 2);

    // 3. Dropping image OUTSIDE the canvas (top draggable chrome bar) opens the image file normally.
    let top_chrome = Point::new(canvas.center_x(), 10.0);
    let _ = app.update(Message::DropAt {
        paths: vec![img_path.clone()],
        point: Some(top_chrome),
    });
    assert!(app.tab.opening.is_some());

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn check_updates_keeps_about_dialog_open_and_shows_toast() {
    let (mut app, _) = App::boot(Options::default());
    let _ = app.update(Message::ShowAbout);
    assert_eq!(
        app.dialog.as_ref().map(|dialog| dialog.kind),
        Some(dialog::Kind::About)
    );

    let _ = app.update(Message::CheckUpdates);
    assert_eq!(
        app.dialog.as_ref().map(|dialog| dialog.kind),
        Some(dialog::Kind::About),
        "CheckUpdates should keep the About dialog open"
    );
    assert!(
        app.toast.is_some(),
        "CheckUpdates should surface a toast confirming the copied update command"
    );
}

#[test]
fn trackpad_magnify_and_smart_magnify_handle_reader_organizer_and_guards() {
    let (mut app, _) = App::boot(Options::default());
    app.open(fixture_path());
    settle(&mut app, |app| app.tab.viewer.document().is_some());
    let insets = app.reader_insets_at(app.window_size.width);
    let inside_reader = Point::new(insets.left + 200.0, insets.top + 200.0);
    let outside_reader = Point::new(4.0, 4.0);

    // 1. Pinch inside reader zooms in; pinch outside reader (toolbar/chrome) is ignored.
    let initial_zoom = app.tab.viewer.zoom();
    let _ = app.update(Message::TrackpadGesture(
        native_window::TrackpadGesture::Magnify {
            magnification: 0.2,
            position: outside_reader,
        },
    ));
    assert!((app.tab.viewer.zoom() - initial_zoom).abs() < 1e-4);

    let _ = app.update(Message::TrackpadGesture(
        native_window::TrackpadGesture::Magnify {
            magnification: 0.2,
            position: inside_reader,
        },
    ));
    assert!(app.tab.viewer.zoom() > initial_zoom);
    assert_eq!(app.tab.viewer.fit(), Fit::Manual);

    // 2. Two-finger smart zoom restores Fit::Width from manual zoom with a smooth transition,
    //    and tiny trackpad tap-release scroll jitter does not kill the transition.
    let _ = app.update(Message::TrackpadGesture(
        native_window::TrackpadGesture::SmartMagnify {
            position: inside_reader,
        },
    ));
    assert_eq!(app.tab.viewer.fit(), Fit::Width);
    assert!(app.view_transition.is_some());
    let _ = app.update(Message::Viewer(Interaction::Scrolled { dx: 0.5, dy: 1.0 }));
    assert!(
        app.view_transition.is_some(),
        "tiny trackpad tap jitter must not cancel smart-zoom transition"
    );

    // 3. Dialogs block trackpad zoom gestures.
    let zoom_before_dialog = app.tab.viewer.zoom();
    let _ = app.update(Message::ShowAbout);
    let _ = app.update(Message::TrackpadGesture(
        native_window::TrackpadGesture::Magnify {
            magnification: 0.25,
            position: inside_reader,
        },
    ));
    assert!((app.tab.viewer.zoom() - zoom_before_dialog).abs() < 1e-4);
    app.dialog = None;

    // 4. Two-finger rotate tracks finger angle 1:1 live, snaps back to 0° if released early,
    //    and commits a 90° rotation seamlessly from the released angle past 30°.
    let source0 = app.tab.viewer_order.source_at(0);
    assert_eq!(app.tab.edits.current().rotation_of(source0), 0);

    // Tiny twist within deadzone (< 4°) does not enter live rotation.
    let _ = app.update(Message::TrackpadGesture(
        native_window::TrackpadGesture::Rotate {
            degrees: -2.0,
            position: inside_reader,
            ended: false,
        },
    ));
    assert!(app.edit_animation.is_none());

    // Twisting to 20° clockwise updates live preview angle without committing yet.
    let _ = app.update(Message::TrackpadGesture(
        native_window::TrackpadGesture::Rotate {
            degrees: -20.0,
            position: inside_reader,
            ended: false,
        },
    ));
    assert!(
        app.edit_animation
            .as_ref()
            .and_then(EditAnimation::live_angle)
            .is_some_and(|a| a > 0.25 && a < 0.4),
        "expected live clockwise preview angle"
    );
    assert_eq!(app.tab.edits.current().rotation_of(source0), 0);

    // Releasing below 30° snaps back to 0° without modifying the document.
    let _ = app.update(Message::TrackpadGesture(
        native_window::TrackpadGesture::Rotate {
            degrees: 0.0,
            position: inside_reader,
            ended: true,
        },
    ));
    assert_eq!(app.tab.edits.current().rotation_of(source0), 0);
    assert!(
        app.edit_animation
            .as_ref()
            .is_some_and(|anim| !anim.is_live() && anim.is_active(Instant::now())),
        "expected smooth snap-back animation to 0°"
    );
    app.edit_animation = None;

    // Twisting past 30° clockwise (-44° AppKit -> +40° live) and releasing commits 90° CW,
    // even if incidental pinch jitter arrives mid-twist.
    let _ = app.update(Message::TrackpadGesture(
        native_window::TrackpadGesture::Rotate {
            degrees: -24.0,
            position: inside_reader,
            ended: false,
        },
    ));
    let _ = app.update(Message::TrackpadGesture(
        native_window::TrackpadGesture::Magnify {
            magnification: 0.02,
            position: inside_reader,
        },
    ));
    let _ = app.update(Message::TrackpadGesture(
        native_window::TrackpadGesture::Rotate {
            degrees: -20.0,
            position: inside_reader,
            ended: false,
        },
    ));
    assert!(
        app.edit_animation
            .as_ref()
            .and_then(EditAnimation::live_angle)
            .is_some_and(|a| a > 0.6),
    );
    let _ = app.update(Message::TrackpadGesture(
        native_window::TrackpadGesture::Rotate {
            degrees: 0.0,
            position: inside_reader,
            ended: true,
        },
    ));
    assert_eq!(app.tab.edits.current().rotation_of(source0), 1);
    settle(&mut app, |app| !app.document_busy());

    // 4b. In double-page layout, rotating with the pointer over page 1 rotates page 1
    //     without changing the active page (page 0).
    let _ = app.update(Message::SetReadingLayout(true));
    app.tab.viewer.focus_page(0);
    let page1_rect = app.tab.viewer.page_rect(1);
    let page1_window_pt = Point::new(
        insets.left + page1_rect.center_x(),
        insets.top + page1_rect.center_y(),
    );
    let source1 = app.tab.viewer_order.source_at(1);
    assert_eq!(app.tab.edits.current().rotation_of(source1), 0);
    let _ = app.update(Message::TrackpadGesture(
        native_window::TrackpadGesture::Rotate {
            degrees: -44.0,
            position: page1_window_pt,
            ended: false,
        },
    ));
    let _ = app.update(Message::TrackpadGesture(
        native_window::TrackpadGesture::Rotate {
            degrees: 0.0,
            position: page1_window_pt,
            ended: true,
        },
    ));
    assert_eq!(app.tab.edits.current().rotation_of(source1), 1);
    assert_eq!(app.tab.edits.current().rotation_of(source0), 1);
    assert_eq!(app.current_page(), 0);
    settle(&mut app, |app| !app.document_busy());

    // 5. In Organizer view, pinch adjusts the thumbnail grid track size.
    let _ = app.update(Message::SetView(ViewMode::Organizer));
    let track_before = app.tab.organizer.track;
    let _ = app.update(Message::TrackpadGesture(
        native_window::TrackpadGesture::Magnify {
            magnification: 0.15,
            position: inside_reader,
        },
    ));
    assert!(app.tab.organizer.track > track_before);
}

#[test]
fn print_events_deliver_across_tab_switch_and_tab_close() {
    let dir = std::env::temp_dir().join(format!(
        "folio-print-cross-tab-{}",
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    std::fs::create_dir_all(&dir).unwrap();
    let doc_a = dir.join("doc-a.pdf");
    let doc_b = dir.join("doc-b.pdf");
    std::fs::copy(fixture_path(), &doc_a).unwrap();
    std::fs::copy(fixture_path(), &doc_b).unwrap();

    let (mut app, _) = App::boot(Options {
        file: Some(doc_a.clone()),
        ..Options::default()
    });
    settle(&mut app, |a| {
        a.tab.opening.is_none() && a.document().is_some()
    });
    let _ = app.update(Message::OpenExternal(doc_b.clone()));
    settle(&mut app, |a| {
        a.tab.opening.is_none() && a.document().is_some_and(|d| d.path == doc_b)
    });
    let _ = app.update(Message::Tabs(crate::ui::tabs::Message::Select(
        app.tab_slots[0].id,
    )));
    assert_eq!(app.active_tab_index(), 0);

    // Start a print job on Tab 0.
    let cancel = Arc::new(AtomicBool::new(false));
    app.jobs.pending_print = Some(PendingPrint {
        request: 77,
        cancel,
        last_progress_at: Instant::now(),
        slow_warned: false,
    });
    app.set_print_toast("正在打印…", 0.0);

    // Switch to Tab 1 and close Tab 0 while print is still in flight.
    let _ = app.update(Message::Tabs(crate::ui::tabs::Message::Select(
        app.tab_slots[1].id,
    )));
    assert_eq!(app.active_tab_index(), 1);
    let _ = app.update(Message::Tabs(crate::ui::tabs::Message::Close(
        app.tab_slots[0].id,
    )));
    assert_eq!(app.tab_slots.len(), 1);
    assert!(app.jobs.pending_print.is_some());

    // Inject Progress and verify drain updates toast progress.
    app.print_events_tx
        .send(engine::PrintEvent::Progress {
            request: 77,
            done: 1,
            total: 2,
        })
        .unwrap();
    let _ = app.drain();
    assert_eq!(app.toast.as_ref().and_then(|t| t.progress), Some(0.5));

    // Inject Finished and verify pending_print clears and success toast is shown.
    app.print_events_tx
        .send(engine::PrintEvent::Finished {
            request: 77,
            cancelled: false,
        })
        .unwrap();
    let _ = app.drain();
    assert!(app.jobs.pending_print.is_none());
    let toast = app.toast.as_ref().expect("expected completion toast");
    assert!(toast.progress.is_none());
    assert!(toast.action.is_none());
    assert_eq!(toast.tone, Tone::Info);

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn cancel_print_sets_flag_detaches_ui_and_ignores_late_events() {
    let (mut app, _) = App::boot(Options::default());
    let cancel = Arc::new(AtomicBool::new(false));
    app.jobs.pending_print = Some(PendingPrint {
        request: 88,
        cancel: cancel.clone(),
        last_progress_at: Instant::now(),
        slow_warned: false,
    });
    app.set_print_toast("正在打印…", 0.25);

    let _ = app.update(Message::CancelPrint);
    assert!(cancel.load(Ordering::Acquire));
    assert!(app.jobs.pending_print.is_none());
    let cancelled_text = app
        .toast
        .as_ref()
        .expect("expected cancel toast")
        .text
        .clone();
    assert!(app.toast.as_ref().unwrap().action.is_none());

    // Late events for the cancelled request must all be ignored.
    for event in [
        engine::PrintEvent::Progress {
            request: 88,
            done: 2,
            total: 2,
        },
        engine::PrintEvent::Finished {
            request: 88,
            cancelled: false,
        },
        engine::PrintEvent::Failed {
            request: 88,
            error: "driver timeout".into(),
        },
    ] {
        app.print_events_tx.send(event).unwrap();
        let _ = app.drain();
        assert_eq!(app.toast.as_ref().unwrap().text, cancelled_text);
        assert!(app.toast.as_ref().unwrap().action.is_none());
    }
}

#[cfg(not(target_os = "macos"))]
#[test]
fn slow_print_tick_warns_and_progress_clears_warning() {
    let (mut app, _) = App::boot(Options::default());
    let started = Instant::now();
    app.jobs.pending_print = Some(PendingPrint {
        request: 99,
        cancel: Arc::new(AtomicBool::new(false)),
        last_progress_at: started,
        slow_warned: false,
    });
    app.set_print_toast("正在打印…", 0.25);

    // Tick 11 seconds later -> triggers slow warning while preserving CancelPrint action.
    let _ = app.update(Message::Tick(started + Duration::from_secs(11)));
    assert!(app.jobs.pending_print.as_ref().unwrap().slow_warned);
    let toast = app.toast.as_ref().expect("expected slow-print toast");
    assert!(matches!(
        toast.action.as_ref().map(|a| &a.message),
        Some(Message::CancelPrint)
    ));

    // Progress arrives -> clears slow_warned, restores normal printing text, keeps CancelPrint.
    app.print_events_tx
        .send(engine::PrintEvent::Progress {
            request: 99,
            done: 1,
            total: 2,
        })
        .unwrap();
    let _ = app.drain();
    assert!(!app.jobs.pending_print.as_ref().unwrap().slow_warned);
    let toast = app.toast.as_ref().expect("expected progress toast");
    assert_eq!(toast.progress, Some(0.5));
    assert!(matches!(
        toast.action.as_ref().map(|a| &a.message),
        Some(Message::CancelPrint)
    ));
}

#[test]
fn duplicate_print_while_active_keeps_cancel_print_action() {
    let (mut app, _) = App::boot(Options::default());
    app.jobs.pending_print = Some(PendingPrint {
        request: 101,
        cancel: Arc::new(AtomicBool::new(false)),
        last_progress_at: Instant::now(),
        slow_warned: false,
    });
    app.set_print_toast("正在打印…", 0.4);
    let serial_before = app.jobs.dialog_serial;

    let _ = app.update(Message::Print);
    assert_eq!(app.jobs.dialog_serial, serial_before);
    let toast = app.toast.as_ref().expect("expected active print toast");
    assert_eq!(toast.progress, Some(0.4));
    #[cfg(not(target_os = "macos"))]
    assert!(matches!(
        toast.action.as_ref().map(|a| &a.message),
        Some(Message::CancelPrint)
    ));
}

#[test]
fn rotate_page_animation_captures_annotation_source_and_old_rotation() {
    let (mut app, _) = App::boot(Options {
        file: Some(fixture_path()),
        ..Options::default()
    });
    settle(&mut app, |a| {
        a.tab.opening.is_none() && a.document().is_some()
    });
    seed_thumbnails(&mut app);

    let source0 = app.tab.viewer_order.source_at(0);
    let sz0 = app.tab.viewer.size(0);
    let _ = app.update(Message::Annotation(AnnotationMessage::ToggleMode));
    let rect0 = app.tab.viewer.page_rect(0);
    let pts0 = Size::new(sz0.width, sz0.height);
    let view0 = PageView::new(rect0, pts0, 0, crate::engine::NormalizedCrop::FULL);
    assert!(app.tab.annotation.insert_pasted_text_annotation(
        source0,
        view0,
        rect0.center(),
        "Rotate sync".into(),
    ));

    let _ = app.update(Message::Rotate(1));
    settle(&mut app, |a| !a.document_busy());
    let anim = app
        .edit_animation
        .as_ref()
        .expect("expected rotate edit animation");
    let page = anim
        .pages
        .iter()
        .find(|p| p.from_slot == 0)
        .expect("expected slot 0 in rotate animation");
    assert_eq!(page.source, source0);
    assert_eq!(page.old_rotation, 0);
    assert!((page.old_page_points.width - sz0.width).abs() < 1e-3);
    assert!((page.old_page_points.height - sz0.height).abs() < 1e-3);
}

#[test]
fn native_window_events_only_change_the_window_that_owns_them() {
    let (mut app, _) = App::boot(Options::default());
    let size = Size::new(900.0, 650.0);
    let event = |source| {
        window_event(
            iced::Event::Window(window::Event::Resized(size)),
            iced::event::Status::Ignored,
            source,
        )
        .unwrap()
    };

    let original = app.window_size;
    let _ = app.update(event(window::Id::unique()));
    assert_eq!(app.window_size, original);
    let _ = app.update(event(app.window_rt.id));
    assert_eq!(app.window_size, size);
}

include!("tab_tests.rs");

#[test]
fn animation_frames_only_follow_the_owning_window() {
    use iced::advanced::subscription::{Event, Recipe};

    let left = window::Id::unique();
    let right = window::Id::unique();
    let now = Instant::now();
    let later = now + Duration::from_millis(16);
    let redraw = |id, at| Event::Interaction {
        window: id,
        event: iced::Event::Window(window::Event::RedrawRequested(at)),
        status: iced::event::Status::Ignored,
    };
    let events = [
        redraw(left, now),
        Event::Interaction {
            window: left,
            event: iced::Event::Mouse(iced::mouse::Event::CursorLeft),
            status: iced::event::Status::Ignored,
        },
        redraw(right, now),
        redraw(right, later),
        redraw(left, later),
    ];
    let frames = |id| {
        let input = Box::pin(iced::futures::stream::iter(events.clone()));
        iced::futures::executor::block_on(
            Box::new(FrameEvents(id)).stream(input).collect::<Vec<_>>(),
        )
    };
    assert_eq!(frames(left), [now, later]);
    assert_eq!(frames(right), [now, later]);
}

#[test]
fn password_dialog_retry_cancel_and_redacted_debug() {
    let encrypted =
        std::env::temp_dir().join(format!("folio-password-dialog-{}.pdf", std::process::id()));
    std::fs::write(&encrypted, crate::engine::tests::encrypted_fixture_bytes()).unwrap();
    let (mut app, _) = App::boot(Options {
        file: Some(encrypted.clone()),
        ..Options::default()
    });
    settle(&mut app, |a| {
        a.dialog
            .as_ref()
            .is_some_and(|d| d.kind == dialog::Kind::Password)
    });
    let secret = dialog::PasswordInput("wrong".to_owned());
    assert!(!format!("{secret:?}").contains("wrong"));
    let _ = app.update(Message::Dialog(dialog::Message::Password(secret)));
    let _ = app.update(Message::Dialog(dialog::Message::SubmitPassword));
    settle(&mut app, |a| {
        a.dialog
            .as_ref()
            .and_then(|d| d.password.as_ref())
            .is_some_and(|p| p.wrong_password)
    });
    let _ = app.update(Message::Dialog(dialog::Message::Close));
    assert!(app.dialog.is_none());
    assert!(app.document().is_none());
    assert!(app.tab_slots.is_empty());
    drop(app);
    std::fs::remove_file(encrypted).unwrap();
}

#[test]
fn sidebar_thumbnail_click_keeps_manually_scrolled_position_during_reader_jump() {
    for double in [false, true] {
        for rolling in [false, true] {
            let (mut app, _) = App::boot(Options {
                sidebar: Some("hidden".into()),
                window_size: Some(Size::new(1200.0, 800.0)),
                ..Options::default()
            });
            let doc = Arc::new(engine::DocInfo {
                id: 1,
                path: PathBuf::new(),
                title: String::new(),
                pages: vec![
                    engine::PageSize {
                        width: 612.0,
                        height: 792.0
                    };
                    30
                ],
                outline: Vec::new(),
            });
            app.tab.viewer.set_document(doc.clone());
            app.tab.order.reset(30);
            app.tab.viewer_order.reset(30);
            app.tab.organizer.set_document(30);
            let _ = app.update(Message::SetReadingLayout(double));
            app.tab.viewer.go_to_page(0);
            app.sidebar.set_document(&doc);
            app.sidebar.open = true;
            app.sidebar.show(sidebar::Tab::Pages);
            app.sidebar.set_pages_size(
                Size::new(220.0, 400.0),
                30,
                &app.tab.order,
                &app.tab.viewer_order,
            );
            // The first visible thumbnail (source 12) is partly clipped above
            // the viewport. It was located by manual sidebar scrolling.
            let _ = app.update(Message::Sidebar(sidebar::Message::PagesScrolled(
                12.0 * 191.0 + 50.0,
            )));
            if rolling {
                let _ = app.update(Message::Sidebar(sidebar::Message::Wheel(150.0)));
                let _ = app.update(Message::Animate(Instant::now() + Duration::from_millis(16)));
            }
            let before = app.sidebar.offset;
            assert!(before > 12.0 * 191.0 && before < 13.0 * 191.0);
            let _ = app.update(Message::Sidebar(sidebar::Message::PageClicked {
                source: 12,
            }));
            let start = Instant::now();
            for step in 1..=40 {
                let _ = app.update(Message::Animate(start + Duration::from_millis(step * 16)));
                assert!(
                    (app.sidebar.offset - before).abs() < 0.05,
                    "sidebar jumped at frame {step}: {before} -> {} (double={double}, wheel={rolling})",
                    app.sidebar.offset
                );
            }
            assert_eq!(app.current_page(), 12);
            assert!(!app.sidebar.scrolling());

            // External page-number navigation still moves the sidebar to the
            // destination, without chasing the intervening pages.
            app.tab.page_input = "26".to_owned();
            let _ = app.update(Message::PageSubmit);
            assert!(app.sidebar.scrolling());
            let start = Instant::now();
            let mut previous = app.sidebar.offset;
            for step in 1..=40 {
                let _ = app.update(Message::Animate(start + Duration::from_millis(step * 16)));
                assert!(app.sidebar.offset + 0.05 >= previous);
                previous = app.sidebar.offset;
            }
            assert_eq!(app.current_page(), 25);
            assert!(app.sidebar.offset > before);
        }
    }
}

#[test]
fn alt_toolbar_defaults_apply_only_to_subsequent_documents() {
    let (mut app, _) = App::boot(Options::default());
    app.open(fixture_path());
    settle(&mut app, |app| app.document().is_some());
    let original = app.reading_defaults;
    let _ = app.update(Message::ToolbarClick(ToolbarControl::DoublePage));
    assert!(app.tab.viewer.is_double_page());
    assert_eq!(app.reading_defaults, original);

    let _ = app.update(Message::Key(keyboard::Event::ModifiersChanged(
        keyboard::Modifiers::ALT,
    )));
    let open = app.sidebar.open;
    let _ = app.update(Message::ToolbarClick(ToolbarControl::Sidebar));
    assert_eq!(app.reading_defaults.sidebar_open, Some(!open));
    let _ = app.update(Message::ToolbarClick(ToolbarControl::DoublePage));
    assert_eq!(app.reading_defaults.layout, Some(DefaultLayout::Double));
    let _ = app.update(Message::ToolbarClick(ToolbarControl::FitPage));
    let _ = app.update(Message::ToolbarClick(ToolbarControl::FitPage));
    assert_eq!(app.tab.viewer.fit(), Fit::Page);
    assert_eq!(app.reading_defaults.zoom, Some(DefaultZoom::FitPage));

    let _ = app.update(Message::Key(keyboard::Event::ModifiersChanged(
        keyboard::Modifiers::default(),
    )));
    let _ = app.update(Message::ToolbarClick(ToolbarControl::Reader));
    let _ = app.update(Message::ToolbarClick(ToolbarControl::Sidebar));
    let _ = app.update(Message::ToolbarClick(ToolbarControl::FitWidth));
    assert!(!app.tab.viewer.is_double_page());
    assert_eq!(app.reading_defaults.layout, Some(DefaultLayout::Double));
    assert_eq!(app.reading_defaults.zoom, Some(DefaultZoom::FitPage));
    assert_eq!(app.reading_defaults.sidebar_open, Some(!open));
    let _ = app.close_current_document();
    app.open(fixture_path());
    settle(&mut app, |app| app.document().is_some());
    assert!(app.tab.viewer.is_double_page());
    assert_eq!(app.tab.viewer.fit(), Fit::Page);
    assert_eq!(app.sidebar.open, !open);

    // An Alt slider release commits the resulting percentage, not every drag step.
    let _ = app.update(Message::Key(keyboard::Event::ModifiersChanged(
        keyboard::Modifiers::ALT,
    )));
    let _ = app.update(Message::ZoomTo(1.37));
    let _ = app.update(Message::ToolbarSliderReleased(ToolbarControl::Zoom));
    assert_eq!(app.reading_defaults.zoom, Some(DefaultZoom::Manual(1.37)));
    let _ = app.update(Message::ToolbarClick(ToolbarControl::Organizer));
    assert_eq!(app.reading_defaults.layout, Some(DefaultLayout::Organizer));
    let _ = app.update(Message::Organizer(organizer::Message::GridSize(250.0)));
    let _ = app.update(Message::ToolbarSliderReleased(ToolbarControl::Grid));
    assert_eq!(app.reading_defaults.organizer_track, Some(250.0));
    let _ = app.update(Message::WindowFocus(false));
    let _ = app.update(Message::ToolbarClick(ToolbarControl::Reader));
    assert_eq!(app.reading_defaults.layout, Some(DefaultLayout::Organizer));

    let _ = app.close_current_document();
    app.open(fixture_path());
    settle(&mut app, |app| app.document().is_some());
    assert_eq!(app.tab.view_mode, ViewMode::Organizer);
    assert_eq!(app.tab.organizer.track, 250.0);
    assert!(!app.sidebar.open);
    assert_eq!(app.tab.reader_sidebar_open, !open);
    assert!((app.tab.viewer.zoom() - 1.37).abs() < 0.001);
}

#[test]
fn explicitly_saved_defaults_override_presentation_but_keep_reading_page() {
    let (mut app, _) = App::boot(Options::default());
    app.remember_reading = true;
    let expected = crate::reading::Position {
        page: 1,
        top: 0.0,
        zoom: 1.5,
        fit: 2,
        double: false,
    };
    assert!(app.reading_store.set(&fixture_path(), expected));
    app.reading_defaults = ReadingDefaults {
        sidebar_open: Some(false),
        layout: Some(DefaultLayout::Organizer),
        zoom: Some(DefaultZoom::FitPage),
        ..ReadingDefaults::default()
    };
    app.open(fixture_path());
    settle(&mut app, |app| app.document().is_some());
    assert_eq!(app.tab.view_mode, ViewMode::Organizer);
    assert!(!app.tab.viewer.is_double_page());
    assert_eq!(app.tab.viewer.fit(), Fit::Page);
    assert_eq!(app.tab.organizer.focused(), Some(1));
    assert_eq!(app.tab.viewer.reading_position().page, 1);
    assert!(!app.sidebar.open);
}

#[test]
fn reader_defaults_never_inherit_history_view_settings() {
    for (layout, zoom, expected_double, expected_fit, expected_zoom) in [
        (Some(DefaultLayout::Double), None, true, Fit::Width, None),
        (
            Some(DefaultLayout::Single),
            Some(DefaultZoom::FitWidth),
            false,
            Fit::Width,
            None,
        ),
        (
            None,
            Some(DefaultZoom::Manual(1.23)),
            false,
            Fit::Manual,
            Some(1.23),
        ),
    ] {
        let (mut app, _) = App::boot(Options::default());
        app.remember_reading = true;
        assert!(app.reading_store.set(
            &fixture_path(),
            crate::reading::Position {
                page: 1,
                top: 0.0,
                zoom: 1.5,
                fit: 2,
                double: false
            }
        ));
        app.reading_defaults = ReadingDefaults {
            layout,
            zoom,
            ..ReadingDefaults::default()
        };
        app.open(fixture_path());
        settle(&mut app, |app| app.document().is_some());
        assert_eq!(app.tab.view_mode, ViewMode::Reader);
        assert_eq!(app.tab.viewer.is_double_page(), expected_double);
        assert_eq!(app.tab.viewer.fit(), expected_fit);
        assert_eq!(app.tab.viewer.reading_position().page, 1);
        if let Some(zoom) = expected_zoom {
            assert!((app.tab.viewer.zoom() - zoom).abs() < 0.001);
        }
    }
}

#[test]
fn page_night_mode_follows_theme_and_refreshes_active_and_dormant_tabs() {
    let (mut app, _) = App::boot(Options {
        file: Some(fixture_path()),
        ..Options::default()
    });
    let ready = |a: &App| a.tab.viewer.is_complete() && a.tab.viewer.thumbnail(0).is_some();
    let paper = |a: &App| {
        let iced_image::Handle::Rgba { pixels, .. } = a.tab.viewer.thumbnail(0).unwrap() else {
            panic!("expected RGBA thumbnail");
        };
        pixels[0]
    };
    settle(&mut app, ready);
    assert!(!app.hidden.page_night_mode);
    assert_eq!(paper(&app), 255);
    let _ = app.update(Message::SetTheme(ThemeMode::Light));
    let original = app.tab.viewer.thumbnail(0).unwrap().id();
    let _ = app.update(Message::TogglePageNightMode);
    assert!(app.hidden.page_night_mode);
    assert!(!app.tab.viewer.page_night_mode());
    assert_eq!(app.tab.viewer.thumbnail(0).unwrap().id(), original);
    let _ = app.update(Message::SetTheme(ThemeMode::Dark));
    settle(&mut app, ready);
    assert_eq!(paper(&app), 34);
    let first = app.active_tab_id.unwrap();
    let second = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/geometry.pdf");
    let _ = app.update(Message::Open(Some(second.clone())));
    settle(&mut app, |a| {
        a.tab.document_path() == Some(second.as_path()) && ready(a)
    });
    assert!(app.tab.viewer.page_night_mode());
    let _ = app.update(Message::SetTheme(ThemeMode::Light));
    assert!(!app.tab.viewer.page_night_mode());
    let dormant = &app.tab.get(first).unwrap().viewer;
    assert!(!dormant.page_night_mode());
    assert!(dormant.thumbnail(0).is_none());
    let _ = app.key_pressed(Key::Character("1".into()), keyboard::Modifiers::COMMAND);
    assert_eq!(app.active_tab_id, Some(first));
    settle(&mut app, ready);
    assert_eq!(paper(&app), 255);

    let _ = app.update(Message::SetTheme(ThemeMode::System));
    let _ = app.update(Message::SystemThemeChanged(iced::theme::Mode::Dark));
    settle(&mut app, ready);
    assert_eq!(paper(&app), 34);
    let _ = app.update(Message::SystemThemeChanged(iced::theme::Mode::Light));
    settle(&mut app, ready);
    assert_eq!(paper(&app), 255);
    let _ = app.update(Message::TogglePageNightMode);
    assert!(!app.hidden.page_night_mode);
    let _ = app.update(Message::SystemThemeChanged(iced::theme::Mode::Dark));
    assert!(!app.tab.viewer.page_night_mode());
    assert!(!app.is_dirty());
}

#[test]
fn old_font_rendering_event_does_not_restore_stale_tiles() {
    let (mut app, _) = App::boot(Options {
        file: Some(fixture_path()),
        ..Options::default()
    });
    settle(&mut app, |a| {
        a.document().is_some() && a.tab.viewer.is_complete()
    });
    assert_eq!(app.hidden.font_rendering, FontRendering::Full);
    let doc = app.document().unwrap().id;
    let _ = app.update(Message::SetFontRendering(FontRendering::Sharp));
    let wanted = app.tab.viewer.wanted(0..0);
    let key = wanted.tiles[0];
    let _ = app.engine_event(engine::Event::Tile {
        doc,
        key,
        lcd_text: false,
        bitmap: engine::Bitmap {
            width: engine::TILE,
            height: engine::TILE,
            rgba: vec![255; (engine::TILE * engine::TILE * 4) as usize],
        },
    });
    let after = app.tab.viewer.wanted(0..0);
    assert_eq!(after.received, wanted.received + 1);
    assert!(after.tiles.contains(&key));
    settle(&mut app, |a| a.tab.viewer.is_complete());
}
