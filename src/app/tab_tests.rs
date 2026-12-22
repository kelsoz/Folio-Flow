// Multi-tab scenarios. Included into `app::tests` so these tests can call private App methods.

#[test]
fn windows_opening_the_eleventh_document_reveals_its_tab() {
    let sample = fixture_path();
    let next = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/geometry.pdf");
    let (mut app, _) = App::boot(Options {
        file: Some(sample),
        chrome: Some(theme::ChromeStyle::Windows),
        window_size: Some(Size::new(1360.0, 870.0)),
        ..Options::default()
    });
    settle(&mut app, |a| a.document().is_some());
    for i in 2..=10 {
        app.tab_slots
            .push(tabs::TabSlot::demo(format!("doc-{i}.pdf"), false));
    }
    let _ = app.update(Message::Open(Some(next.clone())));
    settle(&mut app, |a| {
        a.document().is_some_and(|doc| doc.path == next)
    });
    assert_eq!(app.active_tab_index(), 10);
    let (idx, x, width) = ui::tabs::drag_slots(&app)[10];
    let track = ui::tabs::WindowsTabTrack::for_window(&app);
    let viewport_x = track.origin + track.offset;
    assert_eq!(idx, 10);
    assert!(track.offset > 0.0 && width >= 88.0);
    assert!(x >= viewport_x && x + width <= viewport_x + track.viewport + 0.01);
}

#[test]
fn wheel_preference_follows_page_edits_and_numbered_tab_switches() {
    let image = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("assets/icon/folio.png");
    let (mut app, _) = App::boot(Options {
        file: Some(image),
        ..Options::default()
    });
    let _ = app.update(Message::SetSinglePageWheel(WheelBehavior::Zoom));
    settle(&mut app, |a| a.tab.viewer.page_count() == 1);
    assert!(app.tab.viewer.wheel_zoom_default());

    let _ = app.update(Message::InsertBlankPage);
    settle(&mut app, |a| a.tab.viewer.page_count() == 2);
    assert!(!app.tab.viewer.wheel_zoom_default());
    let _ = app.update(Message::Undo);
    settle(&mut app, |a| a.tab.viewer.page_count() == 1);
    assert!(app.tab.viewer.wheel_zoom_default());

    let _ = app.update(Message::Open(Some(fixture_path())));
    settle(&mut app, |a| a.tab.viewer.page_count() > 1);
    assert!(!app.tab.viewer.wheel_zoom_default());
    let _ = app.update(Message::SetSinglePageWheel(WheelBehavior::Scroll));
    let _ = app.key_pressed(Key::Character("1".into()), keyboard::Modifiers::COMMAND);
    assert_eq!(app.tab.viewer.page_count(), 1);
    assert!(!app.tab.viewer.wheel_zoom_default());
    let _ = app.key_pressed(Key::Character("9".into()), keyboard::Modifiers::COMMAND);
    assert_eq!(app.tab.document_path(), Some(fixture_path().as_path()));
}

#[test]
fn multi_tab_open_dedup_switch_preserve_state_and_dirty_close_protection() {
    let root = std::env::temp_dir().join(format!("folio-multitab-e2e-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(&root).unwrap();
    let doc_a = root.join("doc-a.pdf");
    let doc_b = root.join("doc-b.pdf");
    std::fs::copy(fixture_path(), &doc_a).unwrap();
    std::fs::copy(fixture_path(), &doc_b).unwrap();

    let (mut app, _) = App::boot(Options {
        file: Some(doc_a.clone()),
        chrome: Some(theme::ChromeStyle::MacOs),
        ..Options::default()
    });
    settle(&mut app, |a| {
        a.tab.opening.is_none() && a.document().is_some()
    });

    // Single document: 1 tab slot, tab bar hidden (`secondary_toolbar_height == 0.0`).
    assert_eq!(app.tab_entries().len(), 1);
    assert_eq!(app.secondary_toolbar_height(), 0.0);

    // Navigate to page 2 and make an edit on doc A.
    app.tab.viewer.go_to_page(2);
    let _ = app.update(Message::Rotate(1));
    settle(&mut app, |a| !a.document_busy());
    assert!(app.is_dirty());

    // Open doc B -> opens in a 2nd tab without losing doc A's unsaved edit!
    let _ = app.update(Message::Open(Some(doc_b.clone())));
    settle(&mut app, |a| {
        a.tab.opening.is_none() && a.document().is_some_and(|d| d.path == doc_b)
    });
    assert_eq!(app.tab_entries().len(), 2);
    assert_eq!(app.active_tab_index(), 1);
    assert_eq!(app.secondary_toolbar_height(), theme::TAB_BAR_HEIGHT);
    assert!(!app.is_dirty());
    assert!(app.tab_entries()[0].dirty);
    assert!(!app.tab_entries()[1].dirty);

    // Opening doc A again deduplicates and switches straight back to tab 0,
    // preserving page 2 and unsaved edit without reloading!
    let _ = app.update(Message::Open(Some(doc_a.clone())));
    assert_eq!(app.tab_entries().len(), 2);
    assert_eq!(app.active_tab_index(), 0);
    assert_eq!(app.document().unwrap().path, doc_a);
    assert_eq!(app.tab.viewer.current_page(), 2);
    assert!(app.is_dirty());

    // StepTab cycles cleanly to tab 1.
    let _ = app.update(Message::Tabs(crate::ui::tabs::Message::Step(1)));
    assert_eq!(app.active_tab_index(), 1);
    assert_eq!(app.document().unwrap().path, doc_b);

    // Closing dormant dirty tab 0 switches to tab 0 and prompts Kind::Leave!
    let _ = app.update(Message::Tabs(crate::ui::tabs::Message::Close(
        app.tab_slots[0].id,
    )));
    assert_eq!(app.active_tab_index(), 0);
    assert_eq!(app.dialog.as_ref().unwrap().kind, dialog::Kind::Leave);

    // Choosing Discard closes tab 0 and activates tab 1 (single tab -> bar hides!).
    let _ = app.update(Message::Dialog(crate::ui::dialog::Message::Leave(
        LeaveChoice::Discard,
    )));
    assert_eq!(app.tab_entries().len(), 1);
    assert_eq!(app.active_tab_index(), 0);
    assert_eq!(app.document().unwrap().path, doc_b);
    assert_eq!(app.secondary_toolbar_height(), 0.0);

    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn tab_drag_tear_off_and_drag_back_cancel_animate_remaining_tab_width() {
    let root = std::env::temp_dir().join(format!("folio-tab-drag-test-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(&root).unwrap();
    let doc_a = root.join("alpha.pdf");
    let doc_b = root.join("beta.pdf");
    std::fs::copy(fixture_path(), &doc_a).unwrap();
    std::fs::copy(fixture_path(), &doc_b).unwrap();

    let (mut app, _) = App::boot(Options {
        file: Some(doc_a.clone()),
        extra_files: vec![doc_b.clone()],
        chrome: Some(theme::ChromeStyle::MacOs),
        ..Options::default()
    });
    settle(&mut app, |a| {
        a.tab.opening.is_none() && a.document().is_some()
    });
    assert_eq!(app.tab_entries().len(), 2);
    assert_eq!(app.secondary_toolbar_height(), theme::TAB_BAR_HEIGHT);

    let rect = ui::tabs::bar_rect(&app, app.window_size.width);
    let inside = Point::new(rect.x + rect.width * 0.75, rect.y + rect.height * 0.5);
    let outside = Point::new(
        inside.x,
        rect.y + rect.height + tabs::TAB_DETACH_DISTANCE + 24.0,
    );

    // 1. Press tab 1 and drag outside the tab bar -> enters detached preview and
    //    shrinks tab 1's width weight toward 0.0 so tab 0 expands to full width.
    let _ = app.update(Message::Tabs(crate::ui::tabs::Message::Press(
        app.tab_slots[1].id,
    )));
    let _ = app.update(Message::Tabs(crate::ui::tabs::Message::DragMove(inside)));
    let _ = app.update(Message::Tabs(crate::ui::tabs::Message::DragMove(outside)));
    assert!(app.tab_drag.is_some_and(|d| d.detached));
    assert_eq!(app.tab_slots[1].width.to, 0.0);

    let after_detach =
        Instant::now() + crate::motion::duration::TAB_DETACH + Duration::from_millis(20);
    let _ = app.update(Message::Animate(after_detach));
    assert!(app.tab_slots[1].width.value <= 0.01);
    assert_eq!(app.tab_slots[0].width.value, 1.0);
    assert!((app.tab_drag.unwrap().detach_morph.value - 1.0).abs() < 0.01);
    // Before release, the 2-tab bar is still present with tab 0 expanded.
    assert_eq!(app.tab_slots.len(), 2);

    // 2. Drag back into the tab bar without releasing -> cancels tear-off and
    //    restores tab 1's width weight toward 1.0 so tab 0 shrinks back to make room.
    let _ = app.update(Message::Tabs(crate::ui::tabs::Message::DragMove(inside)));
    assert!(app.tab_drag.is_some_and(|d| !d.detached));
    assert_eq!(app.tab_slots[1].width.to, 1.0);

    let after_reattach =
        Instant::now() + crate::motion::duration::TAB_DETACH + Duration::from_millis(20);
    let _ = app.update(Message::Animate(after_reattach));
    assert!((app.tab_slots[1].width.value - 1.0).abs() < 0.01);
    assert!(app.tab_drag.unwrap().detach_morph.value <= 0.01);

    // Release inside -> stays 2 tabs.
    let _ = app.update(Message::Tabs(crate::ui::tabs::Message::DragRelease));
    assert!(app.tab_drag.is_none());
    assert_eq!(app.tab_slots.len(), 2);

    // 3. Drag outside again and release. The tab stays until the host window is
    //    ready; releasing only asks for that transfer.
    let _ = app.update(Message::Tabs(crate::ui::tabs::Message::Press(
        app.tab_slots[1].id,
    )));
    let _ = app.update(Message::Tabs(crate::ui::tabs::Message::DragMove(inside)));
    let _ = app.update(Message::Tabs(crate::ui::tabs::Message::DragMove(outside)));
    let _ = app.update(Message::Tabs(crate::ui::tabs::Message::DragRelease));
    assert!(app.tab_drag.is_none());
    assert_eq!(app.tab_slots.len(), 2);
    assert_eq!(app.active_tab_index(), 1);
    assert_eq!(app.tab_slots[1].width.to, 0.0);

    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn multi_file_drop_opens_first_active_and_rest_in_background_without_flicker() {
    let root = std::env::temp_dir().join(format!("folio-multidrop-test-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(&root).unwrap();
    let doc_a = root.join("one.pdf");
    let doc_b = root.join("two.pdf");
    let doc_c = root.join("three.pdf");
    std::fs::copy(fixture_path(), &doc_a).unwrap();
    std::fs::copy(fixture_path(), &doc_b).unwrap();
    std::fs::copy(fixture_path(), &doc_c).unwrap();

    let (mut app, _) = App::boot(Options {
        chrome: Some(theme::ChromeStyle::MacOs),
        ..Options::default()
    });
    let canvas = Point::new(800.0, 420.0);

    // Drop three files simultaneously onto the canvas.
    let _ = app.update(Message::DropAt {
        paths: vec![doc_a.clone()],
        point: Some(canvas),
    });
    let _ = app.update(Message::DropAt {
        paths: vec![doc_b.clone()],
        point: Some(canvas),
    });
    let _ = app.update(Message::DropAt {
        paths: vec![doc_c.clone()],
        point: Some(canvas),
    });

    // All three tabs are registered immediately; only the first is active (no rapid flicker).
    assert_eq!(app.tab_entries().len(), 3);
    assert_eq!(app.active_tab_index(), 0);
    settle(&mut app, |a| {
        a.tab.opening.is_none() && a.document().is_some()
    });
    assert_eq!(app.document().unwrap().path, doc_a);

    // Switching to background tab 2 immediately displays doc_c once settled.
    let _ = app.update(Message::Tabs(crate::ui::tabs::Message::Press(
        app.tab_slots[2].id,
    )));
    settle(&mut app, |a| {
        a.tab.opening.is_none() && a.document().is_some()
    });
    assert_eq!(app.active_tab_index(), 2);
    assert_eq!(app.document().unwrap().path, doc_c);

    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn open_in_tabs_toggle_controls_external_open_tab_vs_separate_window() {
    let root = std::env::temp_dir().join(format!("folio-open-tabs-pref-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(&root).unwrap();
    let doc_a = root.join("a.pdf");
    let doc_b = root.join("b.pdf");
    let doc_c = root.join("c.pdf");
    std::fs::copy(fixture_path(), &doc_a).unwrap();
    std::fs::copy(fixture_path(), &doc_b).unwrap();
    std::fs::copy(fixture_path(), &doc_c).unwrap();

    let (mut app, _) = App::boot(Options {
        file: Some(doc_a.clone()),
        chrome: Some(theme::ChromeStyle::MacOs),
        ..Options::default()
    });
    settle(&mut app, |a| {
        a.tab.opening.is_none() && a.document().is_some()
    });
    assert!(app.open_in_tabs);

    // With open_in_tabs = true: external open adds a tab in the current window.
    let _ = app.update(Message::OpenExternal(doc_b.clone()));
    settle(&mut app, |a| {
        a.tab.opening.is_none() && a.document().is_some_and(|d| d.path == doc_b)
    });
    assert_eq!(app.tab_entries().len(), 2);

    // Toggle open_in_tabs -> false: external open does NOT add a 3rd tab to this window.
    let _ = app.update(Message::ToggleOpenInTabs);
    assert!(!app.open_in_tabs);
    let _ = app.update(Message::OpenExternal(doc_c.clone()));
    assert_eq!(app.tab_entries().len(), 2);

    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn tab_drag_reorders_tabs_inside_bar_and_preserves_active_tab() {
    let root = std::env::temp_dir().join(format!("folio-tab-reorder-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(&root).unwrap();
    let doc_a = root.join("one.pdf");
    let doc_b = root.join("two.pdf");
    let doc_c = root.join("three.pdf");
    std::fs::copy(fixture_path(), &doc_a).unwrap();
    std::fs::copy(fixture_path(), &doc_b).unwrap();
    std::fs::copy(fixture_path(), &doc_c).unwrap();

    let (mut app, _) = App::boot(Options {
        file: Some(doc_a.clone()),
        extra_files: vec![doc_b.clone(), doc_c.clone()],
        chrome: Some(theme::ChromeStyle::MacOs),
        ..Options::default()
    });
    settle(&mut app, |a| {
        a.tab.opening.is_none() && a.document().is_some()
    });
    assert_eq!(app.tab_entries().len(), 3);
    assert_eq!(app.tab_entries()[0].title, "one.pdf");
    assert_eq!(app.tab_entries()[1].title, "two.pdf");
    assert_eq!(app.tab_entries()[2].title, "three.pdf");

    let rect = ui::tabs::bar_rect(&app, app.window_size.width);
    let slot0 = Point::new(rect.x + rect.width * 0.16, rect.y + rect.height * 0.5);
    let slot2 = Point::new(rect.x + rect.width * 0.84, rect.y + rect.height * 0.5);

    let original = app.tab_slots[0].id;
    let queued_close = Message::Tabs(crate::ui::tabs::Message::Close(original));

    // Drag tab 0 ("one.pdf") horizontally inside the bar to slot 2.
    let _ = app.update(Message::Tabs(crate::ui::tabs::Message::Press(
        app.tab_slots[0].id,
    )));
    let _ = app.update(Message::Tabs(crate::ui::tabs::Message::DragMove(slot0)));
    let _ = app.update(Message::Tabs(crate::ui::tabs::Message::DragMove(slot2)));
    // Displaced tabs get a positive FLIP slide_x offset that animates smoothly to 0.
    assert!(app.tab_entries()[0].slide_x > 1.0);
    assert!(app.tab_entries()[1].slide_x > 1.0);
    let _ = app.update(Message::Tabs(crate::ui::tabs::Message::DragRelease));

    let settled = Instant::now() + crate::motion::duration::TAB_REORDER + Duration::from_millis(20);
    let _ = app.update(Message::Animate(settled));
    assert!(app.tab_entries().iter().all(|e| e.slide_x.abs() < 0.01));

    assert_eq!(app.tab_entries()[0].title, "two.pdf");
    assert_eq!(app.tab_entries()[1].title, "three.pdf");
    assert_eq!(app.tab_entries()[2].title, "one.pdf");
    assert_eq!(app.active_tab_index(), 2);
    assert_eq!(app.document().unwrap().path, doc_a);

    assert_eq!(app.active_tab_id, Some(original));
    let _ = app.update(queued_close);
    assert_eq!(app.tab_entries().len(), 2);
    assert!(app.live_tab_index(original).is_none());
    let _ = app.update(Message::Tabs(crate::ui::tabs::Message::Close(original)));
    assert_eq!(app.tab_entries().len(), 2);

    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn switching_tabs_preserves_crop_session_per_tab() {
    let dir = std::env::temp_dir().join(format!(
        "folio-crop-tab-preserve-{}",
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

    // Open a second tab and wait for it to load, then switch back to Tab 0.
    let _ = app.update(Message::OpenExternal(doc_b.clone()));
    settle(&mut app, |a| {
        a.tab.opening.is_none() && a.document().is_some_and(|d| d.path == doc_b)
    });
    assert_eq!(app.tab_slots.len(), 2);
    assert_eq!(app.active_tab_index(), 1);

    let _ = app.update(Message::Tabs(crate::ui::tabs::Message::Select(
        app.tab_slots[0].id,
    )));
    assert_eq!(app.active_tab_index(), 0);

    // Enable crop mode on Tab 0.
    let _ = app.update(Message::Crop(crate::ui::crop::Message::Toggle));
    assert!(app.tab.crop.is_some());

    // Switch to Tab 1: crop must be None.
    let _ = app.update(Message::Tabs(crate::ui::tabs::Message::Select(
        app.tab_slots[1].id,
    )));
    assert_eq!(app.active_tab_index(), 1);
    assert!(app.tab.crop.is_none());

    // Switch back to Tab 0: crop must be preserved.
    let _ = app.update(Message::Tabs(crate::ui::tabs::Message::Select(
        app.tab_slots[0].id,
    )));
    assert_eq!(app.active_tab_index(), 0);
    assert!(app.tab.crop.is_some());

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn closing_tab_with_active_crop_does_not_leak_crop_to_next_tab() {
    let dir = std::env::temp_dir().join(format!(
        "folio-crop-tab-close-{}",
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

    // Enable crop mode on Tab 0, then close Tab 0.
    let _ = app.update(Message::Crop(crate::ui::crop::Message::Toggle));
    assert!(app.tab.crop.is_some());

    let _ = app.update(Message::Tabs(crate::ui::tabs::Message::Close(
        app.tab_slots[0].id,
    )));
    assert!(
        app.tab.crop.is_none(),
        "Closing a tab with active crop must not leak the crop session to the newly activated tab"
    );

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn dormant_tab_events_do_not_wake_active_tab_and_drain_on_return() {
    let dir = std::env::temp_dir().join(format!(
        "folio-dormant-wake-{}",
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
    assert_eq!(app.active_tab_index(), 1);

    let original = app.tab_slots[0].id;
    let other = app.tab_slots[1].id;
    let worker_events = app.tab.get(original).unwrap().active_flag.clone();
    assert!(app.tab.get(other).is_some());

    // Tab 0 is dormant: its active_flag must be false, while active Tab 1 is true.
    let dormant = app
        .tab
        .get(app.tab_slots[0].id)
        .expect("tab 0 should hold a dormant session");
    assert!(!dormant.active_flag.load(Ordering::Acquire));
    assert!(app.tab.active_flag.load(Ordering::Acquire));

    // Drain any settled events and verify active tab's pending stays false.
    let _ = app.drain();
    assert!(!app.tab.pending.load(Ordering::Acquire));

    // Switch back to Tab 0: active_flag must be restored to true.
    let _ = app.update(Message::Tabs(crate::ui::tabs::Message::Select(
        app.tab_slots[0].id,
    )));
    assert_eq!(app.active_tab_index(), 0);
    assert!(Arc::ptr_eq(
        &worker_events,
        &app.tab.get(original).unwrap().active_flag
    ));
    assert!(app.tab.active_flag.load(Ordering::Acquire));
    let dormant_b = app
        .tab
        .get(app.tab_slots[1].id)
        .expect("tab 1 should hold a dormant session");
    assert!(!dormant_b.active_flag.load(Ordering::Acquire));

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn select_tab_and_tab_press_blocked_while_opening() {
    let dir = std::env::temp_dir().join(format!(
        "folio-opening-guard-{}",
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

    // Simulate an in-flight document open on Tab 0.
    app.tab.opening = Some(Opening {
        request: 999,
        path: doc_a.clone(),
    });
    app.toast = None;

    let _ = app.update(Message::Tabs(crate::ui::tabs::Message::Select(
        app.tab_slots[1].id,
    )));
    assert_eq!(app.active_tab_index(), 0);
    assert!(app.toast.is_some());

    app.toast = None;
    let _ = app.update(Message::Tabs(crate::ui::tabs::Message::Press(
        app.tab_slots[1].id,
    )));
    assert_eq!(app.active_tab_index(), 0);
    assert!(app.tab_drag.is_none());
    assert!(app.toast.is_some());

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn switching_tabs_invalidates_inflight_dialog_serial() {
    let dir = std::env::temp_dir().join(format!(
        "folio-dialog-serial-{}",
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

    let serial_before = app.jobs.dialog_serial;
    let _ = app.update(Message::Tabs(crate::ui::tabs::Message::Select(
        app.tab_slots[1].id,
    )));
    assert_eq!(app.active_tab_index(), 1);
    assert!(app.jobs.dialog_serial > serial_before);

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn external_open_while_document_busy_queues_background_tab() {
    let dir = std::env::temp_dir().join(format!(
        "folio-busy-external-open-{}",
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
    let doc_id = app.document().unwrap().id;
    app.tab.pending_job = Some(PendingJob {
        request: 42,
        doc: doc_id,
        kind: engine::JobKind::Save,
        path: doc_a.clone(),
    });
    assert!(app.document_busy());

    let _ = app.update(Message::OpenExternal(doc_b.clone()));
    assert_eq!(app.active_tab_index(), 0);
    assert_eq!(app.tab_slots.len(), 2);
    assert_eq!(app.tab_slots[1].path.as_deref(), Some(doc_b.as_path()));
    assert!(app.tab.get(app.tab_slots[1].id).is_none());

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn ctrl_shift_t_reopens_the_newest_closed_tab_then_the_one_before_it() {
    let (mut app, _) = App::boot(Options::default());
    let kept = PathBuf::from("kept.pdf");
    let older = PathBuf::from("older.pdf");
    let newer = fixture_path();
    app.tab_slots = vec![
        tabs::TabSlot::active("kept", Some(kept.clone())),
        tabs::TabSlot::active("older", Some(older.clone())),
    ];
    app.active_tab_id = Some(app.tab_slots[0].id);
    let _ = app.close_tab_now(1);
    assert_eq!(app.closed_tabs, vec![older.clone()]);

    app.remember_closed_tab(Some(newer.clone()));
    let _ = app.key_pressed(
        Key::Character("t".into()),
        keyboard::Modifiers::COMMAND | keyboard::Modifiers::SHIFT,
    );
    assert_eq!(app.opening_path(), Some(&newer));
    assert_eq!(app.closed_tabs, vec![older.clone()]);

    app.closed_tabs.push(PathBuf::from("missing-closed.pdf"));
    let _ = app.key_pressed(
        Key::Character("T".into()),
        keyboard::Modifiers::COMMAND | keyboard::Modifiers::SHIFT,
    );
    assert_eq!(app.closed_tabs, vec![older]);
    assert_eq!(app.opening_path(), Some(&newer));
    assert_eq!(
        app.toast.as_ref().map(|toast| toast.tone),
        Some(Tone::Error)
    );
}

#[test]
fn ctrl_w_quits_on_the_last_document_and_the_tab_button_keeps_the_window() {
    let (mut app, _) = App::boot(Options {
        file: Some(fixture_path()),
        ..Options::default()
    });
    settle(&mut app, |app| app.document().is_some());
    let id = app.tab_slots[0].id;
    let path = app.document().unwrap().path.clone();

    let quit = app.key_pressed(Key::Character("w".into()), keyboard::Modifiers::COMMAND);
    assert!(
        quit.units() > 0 && app.document().is_some() && app.dialog.is_none(),
        "Ctrl+W on the only document quits the window instead of opening the welcome screen"
    );
    assert!(app.closed_tabs.is_empty());
    assert_eq!(app.tab_slots.len(), 1);

    let _ = app.update(Message::Tabs(crate::ui::tabs::Message::Close(id)));
    assert!(app.document().is_none());
    assert!(app.tab_slots.is_empty());
    assert_eq!(app.closed_tabs, vec![path]);

    let sample = fixture_path();
    let next = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/geometry.pdf");
    let (mut app, _) = App::boot(Options::default());
    let _ = app.update(Message::Open(Some(sample.clone())));
    settle(&mut app, |app| app.document().is_some());
    let _ = app.update(Message::Open(Some(next.clone())));
    settle(&mut app, |app| {
        app.document().is_some_and(|doc| doc.path == next)
    });
    let _ = app.key_pressed(Key::Character("w".into()), keyboard::Modifiers::COMMAND);
    assert_eq!(
        app.document().map(|doc| doc.path.as_path()),
        Some(sample.as_path())
    );
    assert_eq!(app.tab_slots.len(), 1);
}

#[test]
fn welcome_reopens_the_tabs_that_were_open_at_quit_not_tabs_closed_in_session() {
    let sample = fixture_path();
    let next = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/geometry.pdf");
    let (mut app, _) = App::boot(Options::default());
    let _ = app.update(Message::Open(Some(sample.clone())));
    settle(&mut app, |a| a.document().is_some());
    let _ = app.update(Message::Open(Some(next.clone())));
    settle(&mut app, |a| {
        a.document().is_some_and(|doc| doc.path == next)
    });
    assert_eq!(app.quit_tab_paths(), vec![sample.clone(), next.clone()]);

    let _ = app.update(Message::CloseDocument);
    let _ = app.update(Message::CloseDocument);
    assert!(app.document().is_none());
    assert!(app.quit_tab_paths().is_empty());
    assert!(app.last_session_tabs.is_empty());
    app.last_session_tabs = vec![sample.clone(), next.clone()];

    let mut ui = iced_test::Simulator::with_size(
        iced::Settings {
            default_font: ui::font(),
            ..iced::Settings::default()
        },
        WINDOW,
        app.view(),
    );
    ui.click("重开上次标签页").unwrap();
    let msgs: Vec<_> = ui.into_messages().collect();
    assert!(msgs.iter().any(|m| matches!(m, Message::ReopenLastSession)));

    let _ = app.update(Message::ReopenLastSession);
    settle(&mut app, |a| a.document().is_some());
    assert_eq!(
        app.document().map(|doc| doc.path.as_path()),
        Some(sample.as_path())
    );
    assert_eq!(app.tab_slots.len(), 2);
    assert_eq!(app.tab_slots[1].path.as_deref(), Some(next.as_path()));
}

#[test]
fn reopened_document_does_not_keep_a_find_bar_whose_close_button_is_dead() {
    let sample = fixture_path();
    let (mut app, _) = App::boot(Options::default());
    let _ = app.update(Message::Open(Some(sample.clone())));
    settle(&mut app, |a| a.document().is_some());
    let _ = app.update(Message::Find(crate::app::FindMessage::Open));
    assert!(app.tab.find.open);
    // The open spring settles at 1 while the bar is on screen.
    app.motion.find.value = 1.0;

    let _ = app.update(Message::CloseDocument);
    assert!(app.document().is_none());
    assert!(!app.tab.find.open);
    assert_eq!(app.motion.find.target, 0.0);
    assert_eq!(app.motion.find.value, 0.0);

    app.last_session_tabs = vec![sample.clone()];
    let _ = app.update(Message::ReopenLastSession);
    settle(&mut app, |a| a.document().is_some());
    assert_eq!(
        app.document().map(|doc| doc.path.as_path()),
        Some(sample.as_path())
    );
    assert!(!app.tab.find.open);
    assert_eq!(app.motion.find.target, 0.0);
    assert!(app.motion.find.value < 0.001);

    // A bar still drawn because the spring was left open must answer Escape,
    // which is what its close button sends.
    app.motion.find.value = 1.0;
    app.motion.find.target = 1.0;
    let _ = app.update(Message::Escape);
    assert!(!app.tab.find.open);
    assert_eq!(app.motion.find.target, 0.0);
}

#[test]
fn a_stationary_pointer_keeps_the_close_button_as_the_next_tab_slides_in() {
    let (mut app, _) = App::boot(Options {
        chrome: Some(theme::ChromeStyle::Windows),
        window_size: Some(Size::new(1360.0, 870.0)),
        ..Options::default()
    });
    app.tab_slots = (0..10)
        .map(|i| tabs::TabSlot::demo(format!("doc-{i}.pdf"), false))
        .collect();
    app.active_tab_id = Some(app.tab_slots[0].id);

    let (_, left, _) = ui::tabs::drag_slots(&app)[2];
    let strip = ui::tabs::bar_rect(&app, app.window_size.width);
    // Center of the left-aligned close button (inset 5, size 18).
    let point = Point::new(left + 5.0 + 9.0, strip.y + strip.height / 2.0);
    let closing = app.tab_slots[2].id;
    let _ = app.update(Message::TabPointer(Some(point)));
    assert_eq!(app.hovered_tab, Some(closing));

    // The closing tab has collapsed under the cursor. Its slot is still present,
    // the way it is on the last frames of the width animation.
    app.tab_slots[2].closing = true;
    app.tab_slots[2].width.retarget(0.0, Duration::ZERO);
    app.retarget_tab_hover();

    let hovered = app
        .hovered_tab
        .expect("the tab under the cursor shows its close button");
    assert_ne!(hovered, closing);
    let (index, slot_left, _) = ui::tabs::drag_slots(&app)
        .into_iter()
        .find(|(_, x, width)| point.x >= *x && point.x < *x + *width)
        .expect("the pointer still lies on a live tab");
    assert_eq!(app.tab_slots[index].id, hovered);
    assert!(
        point.x >= slot_left + 5.0 && point.x < slot_left + 5.0 + 18.0,
        "the close button should sit under the unmoved pointer, slot_left={slot_left} point={}",
        point.x
    );

    app.advance_tab_animations(Instant::now());
    assert!(app.tab_slots.iter().all(|slot| slot.id != closing));
    assert_eq!(app.hovered_tab, Some(hovered));

    let _ = app.update(Message::TabPointer(Some(Point::new(0.0, 0.0))));
    assert!(app.hovered_tab.is_none());
    assert!(app.tab_pointer.is_none());
}

#[test]
fn command_t_opens_the_welcome_page_beside_the_current_tab() {
    let (mut app, _) = App::boot(Options::default());
    assert_eq!(app.live_tab_count(), 0);
    let _ = app.open_new_tab();
    assert_eq!(
        app.live_tab_count(),
        0,
        "the empty window is already the welcome page"
    );

    app.bind_welcome_tab_for_test("open.pdf");
    let first = app.tab_slots[0].id;
    let _ = app.key_pressed(Key::Character("t".into()), keyboard::Modifiers::COMMAND);
    assert_eq!(app.live_tab_count(), 2);
    assert!(app.should_show_tab_bar());
    assert_ne!(app.tab_slots[app.active_tab_index()].id, first);
    assert!(app.tab_slots[app.active_tab_index()].path.is_none());
    assert!(app.document().is_none());
    assert_eq!(
        app.tab_slots[0].path.as_deref(),
        Some(std::path::Path::new("open.pdf"))
    );

    let _ = app.open_new_tab();
    assert_eq!(
        app.live_tab_count(),
        2,
        "a second press stays on the welcome tab"
    );

    let _ = app.select_tab(0);
    assert_eq!(app.active_tab_index(), 0);
    let _ = app.update(Message::MenuCommand(macos_menu::MenuCommand::NewTab));
    assert_eq!(app.live_tab_count(), 2);
    assert!(app.tab_slots[app.active_tab_index()].path.is_none());
}

#[test]
fn mac_welcome_tab_uses_full_width_and_preserves_reader_sidebar() {
    let (mut app, _) = App::boot(Options {
        file: Some(fixture_path()),
        chrome: Some(theme::ChromeStyle::MacOs),
        ..Options::default()
    });
    settle(&mut app, |a| a.document().is_some());
    app.tab.reader_sidebar_open = true;
    app.sidebar.open = true;
    app.motion.sidebar = crate::motion::Spring::new(1.0);
    for width in [960.0, 1440.0] {
        let _ = app.open_new_tab();
        assert!(!app.sidebar.open);
        let bar = ui::tabs::bar_rect(&app, width);
        assert_eq!(bar.x, theme::MAC_EDGE);
        assert_eq!(bar.width, width - 2.0 * theme::MAC_EDGE);
        let _ = app.select_tab(0);
        assert!(app.sidebar.open);
        assert_eq!(app.motion.sidebar.target, 1.0);
    }
    let _ = app.open_new_tab();
    app.open(PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/geometry.pdf"));
    assert!(app.sidebar.open);
}

#[test]
fn blank_tab_shares_close_routes_and_preserves_unsaved_neighbor() {
    use macos_menu::{MenuCommand, item_enabled};
    let (mut app, _) = App::boot(Options::default());
    assert!(!item_enabled(MenuCommand::CloseTab, &app.menu_state()));
    let _ = app.update(Message::Open(Some(fixture_path())));
    settle(&mut app, |a| a.document().is_some());
    let original = app.active_tab_id;
    let _ = app.update(Message::Rotate(1));
    settle(&mut app, |a| !a.document_busy());
    assert!(app.is_dirty());

    for route in 0..3 {
        let _ = app.update(Message::MenuCommand(MenuCommand::NewTab));
        let blank = app.active_tab_id.unwrap();
        assert_eq!(app.live_tab_count(), 2);
        assert!(app.document().is_none());
        assert!(item_enabled(MenuCommand::CloseTab, &app.menu_state()));
        assert!(!item_enabled(MenuCommand::SaveAs, &app.menu_state()));
        let _ = match route {
            0 => app.update(Message::MenuCommand(MenuCommand::CloseTab)),
            1 => app.key_pressed(Key::Character("w".into()), keyboard::Modifiers::COMMAND),
            _ => app.update(Message::Tabs(ui::tabs::Message::Close(blank))),
        };
        assert_eq!(app.live_tab_count(), 1);
        assert_eq!(app.active_tab_id, original);
        assert!(app.is_dirty());
        assert!(app.dialog.is_none());
        assert!(app.closed_tabs.is_empty());
    }
    let _ = app.update(Message::MenuCommand(MenuCommand::CloseTab));
    assert!(app.dialog.is_some());
}

#[test]
fn cache_completion_stays_with_its_original_tab_and_never_runs_twice() {
    use crate::ui::viewer::PackedImages;
    use iced_winit::graphics::image::is_packed_rgba;
    let (mut app, _) = App::boot(Options::default());
    let first = app.bind_welcome_tab_for_test("first.pdf");
    let bitmap = |value| engine::Bitmap {
        width: 256,
        height: 128,
        rgba: vec![value; 256 * 128 * 4],
    };
    app.tab.viewer.insert_thumbnail(0, bitmap(200));
    let original = app.tab.viewer.thumbnail(0).unwrap().clone();
    let later = Instant::now() + Duration::from_secs(1);
    assert_eq!(app.update(Message::CompactCache(later)).units(), 1);
    assert_eq!(app.packing_tab, Some(first));
    let _ = app.open_new_tab();
    app.tab.viewer.insert_thumbnail(0, bitmap(100));
    assert_eq!(app.update(Message::CompactCache(later)).units(), 0);
    let packed = PackedImages::pack(vec![original]);
    let _ = app.update(Message::CachePacked(Box::new(packed)));
    assert!(app.packing_tab.is_none());
    assert!(!is_packed_rgba(app.tab.viewer.thumbnail(0).unwrap()));
    assert!(is_packed_rgba(
        app.tab.get(first).unwrap().viewer.thumbnail(0).unwrap()
    ));
}
