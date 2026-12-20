// Included in app::tests to drive the actual document and dialog message loop.

fn deliver_output_task(app: &mut App, task: Task<Message>) {
    use iced_winit::runtime::{Action, task::into_stream};
    let mut tasks = vec![task];
    while let Some(task) = tasks.pop() {
        let Some(mut messages) = into_stream(task) else {
            continue;
        };
        iced::futures::executor::block_on(async {
            while let Some(action) = messages.next().await {
                if let Action::Output(message) = action {
                    // Driver discovery may trigger paper restoration and
                    // a second preview. Follow those responses as well.
                    #[cfg(windows)]
                    if matches!(
                        &message,
                        Message::Dialog(dialog::Message::Print(
                            dialog::print::Message::Devices(..)
                                | dialog::print::Message::Device { .. }
                                | dialog::print::Message::PropertiesDone { .. }
                        ))
                    ) {
                        tasks.push(app.update(message));
                        continue;
                    }
                    let _ = app.update(message);
                }
            }
        });
    }
}

fn output_snapshot(app: &App, name: &str, size: Size) {
    let Some(dir) = std::env::var_os("FOLIO_OUTPUT_SNAPSHOTS").map(PathBuf::from) else {
        return;
    };
    std::fs::create_dir_all(&dir).unwrap();
    let mut ui = iced_test::Simulator::with_size(
        iced::Settings {
            default_font: ui::font(),
            ..Default::default()
        },
        size,
        ui::view(app),
    );
    ui.snapshot(&app.theme())
        .unwrap()
        .matches_image(dir.join(format!("{name}.png")))
        .unwrap();
}

#[test]
fn merge_selected_tabs_including_unloaded_and_dirty_tabs_opens_a_new_pdf() {
    use crate::ui::dialog::merge::{Message as Merge, event};
    use std::fs;
    let dir = std::env::temp_dir().join(format!("folio-merge-app-{}", std::process::id()));
    fs::create_dir_all(&dir).unwrap();
    let a = dir.join("方案 A.pdf");
    let b = dir.join("方案 B.pdf");
    let c = dir.join("附录.pdf");
    let output = dir.join("合并.pdf");
    fs::copy(fixture_path(), &a).unwrap();
    fs::copy(fixture_path(), &b).unwrap();
    fs::copy(engine::tests::geometry_fixture_path(), &c).unwrap();
    let size = Size::new(1280.0, 830.0);
    let (mut app, _) = App::boot(Options {
        file: Some(a.clone()),
        window_size: Some(size),
        ..Default::default()
    });
    settle(&mut app, |app| app.document().is_some());
    // Make an annotation in the live source that has never been written
    // to disk. Merging should retain its editable geometry and visibility.
    use crate::annotation::geometry::NormPoint;
    use crate::annotation::model::{Annotation, AnnotationId, AnnotationStyle, Shape};
    app.tab.annotation.load_document_annotations(
        crate::annotation::pdf_sync::LoadedDocumentAnnotations {
            visible: true,
            pages: [(
                0,
                vec![Annotation {
                    id: AnnotationId(9),
                    shape: Shape::Rect {
                        a: NormPoint::new(0.2, 0.25),
                        b: NormPoint::new(0.33, 0.6),
                    },
                    style: AnnotationStyle::default_shape(),
                    rotation: 0.0,
                }],
            )]
            .into(),
        },
    );
    let _ = app.update(Message::Rotate(1));
    settle(&mut app, |app| !app.document_busy());
    let shape = app.tab.annotation_snapshot().pages[&0][0].shape.clone();
    let dirty = app.active_tab_id.unwrap();
    let _ = app.update(Message::OpenFiles(vec![b.clone(), c.clone(), b.clone()]));
    settle(&mut app, |app| {
        app.document().is_some_and(|doc| doc.path == b)
    });
    assert_eq!(app.live_tab_count(), 3);
    let lazy = app.tab_slots[2].id;
    assert!(app.tab.get(lazy).is_none());
    assert!(app.can_merge_documents());
    let _ = app.update(Message::MergeDocuments);
    app.dialog_motion = Tween::new(1.0);
    let serial = app.jobs.dialog_serial;
    let mut ui = iced_test::Simulator::with_size(
        iced::Settings {
            default_font: ui::font(),
            ..Default::default()
        },
        size,
        dialog::view(&app, size),
    );
    ui.click("方案 B.pdf").unwrap();
    let messages = ui.into_messages().collect::<Vec<_>>();
    assert!(messages.iter().any(|message| matches!(
        message,
        Message::Dialog(dialog::Message::Merge(Merge::Toggle(_)))
    )));
    for message in messages {
        let _ = app.update(message);
    }
    let _ = app.update(event(Merge::Move(lazy, -1)));
    let _ = app.update(event(Merge::Move(lazy, -1)));
    let state = app.dialog.as_ref().unwrap().merge.as_ref().unwrap();
    assert_eq!(
        state.selected().map(|entry| entry.id).collect::<Vec<_>>(),
        [lazy, dirty]
    );
    output_snapshot(&app, "merge", size);

    // Combine has no picker and creates no PDF on disk.
    let task = app.update(event(Merge::Combine));
    let _ = app.update(event(Merge::Progress(serial + 1, 50)));
    assert_eq!(app.dialog.as_ref().unwrap().merge.as_ref().unwrap().done, 0);
    deliver_output_task(&mut app, task);
    settle(&mut app, |app| {
        app.document().is_some_and(|doc| doc.untitled()) && app.tab.annotation.total_count() == 1
    });
    assert!(app.tab.annotation.visible);
    assert_eq!(app.tab.annotation_snapshot().pages[&5][0].shape, shape);
    assert_eq!(fs::read_dir(&dir).unwrap().count(), 3);
    assert!(app.is_dirty());
    assert!(app.tab.document_path().is_none());
    assert!(app.tab_slots[3].path.is_none());
    assert_eq!(app.quit_tab_paths(), [a.clone(), b.clone(), c.clone()]);
    assert!(
        !app.recent_files
            .iter()
            .any(|path| path.as_os_str().is_empty())
    );
    assert!(app.title().contains("●"));
    output_snapshot(&app, "merged", size);
    let doc = app.document().unwrap();
    assert_eq!(doc.pages.len(), 8);
    assert_eq!(doc.pages[0].width, 512.0);
    assert_eq!(doc.pages[5].width, 792.0);
    assert_eq!(app.live_tab_count(), 4);
    assert!(app.tab.get(dirty).unwrap().is_dirty());
    assert!(app.tab.get(lazy).is_none());
    assert_eq!(fs::read(&a).unwrap(), fs::read(fixture_path()).unwrap());
    assert_eq!(fs::read(&b).unwrap(), fs::read(fixture_path()).unwrap());
    let first_size = doc.pages[0];
    let _ = app.update(Message::Rotate(1));
    settle(&mut app, |a| !a.document_busy());
    assert_eq!(app.document().unwrap().pages[0].width, first_size.height);
    let _ = app.update(Message::Undo);
    settle(&mut app, |a| !a.document_busy());
    assert_eq!(app.document().unwrap().pages[0], first_size);
    assert!(app.is_dirty(), "untitled even after undo");
    let id = app.active_tab_id.unwrap();
    let _ = app.update(Message::MergeDocuments);
    let entries = &app.dialog.as_ref().unwrap().merge.as_ref().unwrap().entries;
    assert!(entries.iter().any(|e| e.id == id && e.untitled));
    // Reuse the unsaved document as one of the sources. Discarding this
    // second merge must not discard the first, or create a file.
    let _ = app.update(event(Merge::All(false)));
    let _ = app.update(event(Merge::Toggle(id)));
    let _ = app.update(event(Merge::Toggle(dirty)));
    let task = app.update(event(Merge::Combine));
    deliver_output_task(&mut app, task);
    settle(&mut app, |a| {
        a.document().is_some_and(|d| d.pages.len() == 11) && a.tab.annotation.total_count() == 2
    });
    let layers = app.tab.annotation_snapshot();
    assert_ne!(layers.pages[&0][0].id, layers.pages[&8][0].id);
    assert_ne!(app.tab_slots[3].title, app.tab_slots[4].title);
    assert_eq!(app.live_tab_count(), 5);
    let _ = app.update(Message::CloseDocument);
    assert_eq!(app.dialog.as_ref().unwrap().kind, dialog::Kind::Leave);
    app.dialog_motion = Tween::new(1.0);
    output_snapshot(&app, "merge-leave", size);
    let _ = app.update(Message::Dialog(dialog::Message::Leave(
        LeaveChoice::Discard,
    )));
    let _ = app.update(Message::Animate(Instant::now() + Duration::from_secs(1)));
    assert_eq!(app.live_tab_count(), 4);
    assert_eq!(app.active_tab_id, Some(id));
    assert!(app.is_dirty());
    assert_eq!(fs::read_dir(&dir).unwrap().count(), 3);
    let _ = app.update(Message::CloseDocument);
    assert_eq!(app.dialog.as_ref().unwrap().kind, dialog::Kind::Leave);
    let doc_id = app.document().unwrap().id;
    let _picker = app.update(Message::Dialog(dialog::Message::Leave(LeaveChoice::Save)));
    assert!(app.jobs.leave_after_save);
    let save_to = |app: &mut App, path| {
        let _ = app.update(Message::SaveTo {
            tab: Some(id),
            doc: doc_id,
            serial: app.jobs.dialog_serial,
            path,
        });
    };
    save_to(&mut app, None);
    assert!(!app.jobs.leave_after_save && app.is_dirty());
    let _picker = app.update(Message::Save);
    assert!(app.tab.pending_job.is_none());
    save_to(&mut app, Some(a.clone()));
    assert!(app.is_dirty() && app.tab.pending_job.is_none());
    let _picker = app.update(Message::Save);
    save_to(&mut app, Some(output.clone()));
    settle(&mut app, |a| !a.document_busy());
    assert_eq!(app.tab.document_path(), Some(output.as_path()));
    assert!(!app.is_dirty());
    assert!(app.quit_tab_paths().contains(&output));
    assert_eq!(engine::tests::open_path(output.clone()).doc.pages.len(), 8);
    assert_eq!(fs::read(&a).unwrap(), fs::read(fixture_path()).unwrap());
    drop(app);
    let (mut reopened, _) = App::boot(Options {
        file: Some(output.clone()),
        ..Default::default()
    });
    settle(&mut reopened, |a| {
        a.document().is_some() && a.tab.annotation.total_count() == 1
    });
    assert!(!reopened.is_dirty());
    assert_eq!(reopened.tab.annotation_snapshot().pages[&5][0].shape, shape);
    drop(reopened);
    for path in [a, b, c, output] {
        let _ = fs::remove_file(path);
    }
    let _ = fs::remove_dir(dir);
}

#[test]
fn closing_a_window_with_unsaved_source_and_merge_confirms_each_once_and_can_cancel() {
    use crate::ui::dialog::merge::{Message as Merge, event};
    let (mut app, _) = App::boot(Options {
        file: Some(fixture_path()),
        ..Default::default()
    });
    settle(&mut app, |a| a.document().is_some());
    let source = app.active_tab_id.unwrap();
    let _ = app.update(Message::Rotate(1));
    settle(&mut app, |a| !a.document_busy());
    app.open_in_background_tab(engine::tests::geometry_fixture_path());
    let _ = app.update(Message::MergeDocuments);
    let combine = app.update(event(Merge::Combine));
    deliver_output_task(&mut app, combine);
    settle(&mut app, |a| a.document().is_some_and(|d| d.untitled()));
    let merged = app.active_tab_id.unwrap();
    let discard = || Message::Dialog(dialog::Message::Leave(LeaveChoice::Discard));
    let _ = app.request_leave(LeaveAction::Close);
    assert_eq!(app.active_tab_id, Some(merged));
    let _ = app.update(discard());
    assert_eq!(app.active_tab_id, Some(source));
    let _ = app.update(Message::Dialog(dialog::Message::Close));
    let _ = app.update(Message::Animate(Instant::now() + Duration::from_secs(1)));
    assert!(app.jobs.leave_action.is_none());
    assert!(app.tab.get(merged).unwrap().is_dirty());
    assert!(app.tab.get(source).unwrap().is_dirty());
    let _ = app.request_leave(LeaveAction::Close);
    let _ = app.update(discard());
    assert_eq!(app.active_tab_id, Some(merged));
    let close = app.update(discard());
    assert!(
        app.jobs.leave_action.is_none(),
        "must not cycle back to the source"
    );
    let mut stream = iced_winit::runtime::task::into_stream(close).unwrap();
    iced::futures::executor::block_on(async {
        while let Some(action) = stream.next().await {
            if matches!(
                action,
                iced_winit::runtime::Action::Output(Message::CloseHostedWindow)
            ) {
                return;
            }
        }
        panic!("window close was not requested");
    });
}

#[cfg(windows)]
#[test]
fn print_layout_dialog_renders_each_mode_and_rejects_outdated_previews() {
    use dialog::print::{Message as Print, Number};
    use engine::print::layout::{Layout, Mode, Order};
    let size = Size::new(1360.0, 870.0);
    let file = std::env::var_os("FOLIO_PRINT_TEST_SOURCE")
        .map(PathBuf::from)
        .unwrap_or_else(fixture_path);
    let (mut app, _) = App::boot(Options {
        file: Some(file),
        window_size: Some(size),
        ..Default::default()
    });
    settle(&mut app, |app| app.document().is_some());
    let doc = app.document().unwrap().clone();
    app.show_dialog(dialog::Kind::Print);
    let mut state =
        dialog::print::State::new(doc.id, 0, doc.pages.len() as u32, 0, Default::default());
    state.printers = Some(Ok(Vec::new()));
    if let Ok(device) = std::env::var("FOLIO_PRINT_TEST_DEVICE") {
        state.selected = device.clone();
        state.printers = Some(Ok(vec![print::PrinterInfo {
            name: device.clone(),
            is_default: true,
        }]));
        let mut settings = print::device_settings(&device).unwrap();
        eprintln!(
            "{} supported paper sizes for {device}",
            settings.papers.len()
        );
        let original = settings.paper_choice();
        if let Some(a3) = settings
            .papers
            .iter()
            .find(|paper| paper.to_string() == "A3")
            .cloned()
        {
            settings.select_paper(&a3).unwrap();
            let portrait = settings.paper(print::Orientation::Portrait);
            let landscape = settings.paper(print::Orientation::Landscape);
            assert!((portrait.width - 297.0 * print::layout::PT_PER_MM).abs() < 2.0);
            assert!((landscape.width - 420.0 * print::layout::PT_PER_MM).abs() < 2.0);
            eprintln!("A3 portrait & landscape passed");
            if let Some(original) = original {
                settings.select_paper(&original).unwrap();
            }
        }
        state.device = Some(Ok(settings));
    }
    app.dialog.as_mut().unwrap().print = Some(state);
    app.dialog_motion = Tween::new(1.0);
    app.sync();
    settle_thumbnails(&mut app);
    let send = |app: &mut App, msg| app.update(Message::Dialog(dialog::Message::Print(msg)));
    // Hold back a genuinely different request, including its delivery.
    let old = send(
        &mut app,
        Print::Layout(Layout {
            mode: Mode::Multiple,
            ..Default::default()
        }),
    );
    for (name, mode) in [
        ("size", Mode::Size),
        ("multiple", Mode::Multiple),
        ("poster", Mode::Poster),
        ("booklet", Mode::Booklet),
    ] {
        let task = send(
            &mut app,
            Print::Layout(Layout {
                mode,
                order: Order::Down,
                border: true,
                labels: true,
                cut_marks: true,
                poster_percent: 180,
                ..Default::default()
            }),
        );
        deliver_output_task(&mut app, task);
        let state = app.dialog.as_ref().unwrap().print.as_ref().unwrap();
        assert!(state.image.is_some(), "{:?}", state.preview_error);
        assert!(state.plan.is_some());
        output_snapshot(&app, name, size);
        if mode == Mode::Multiple {
            use dialog::print::presets::Action;
            let original_id = state.image.as_ref().unwrap().id();
            let _ = send(&mut app, Print::Copies(2));
            let _ = send(&mut app, Print::Collate(false));
            let state = app.dialog.as_ref().unwrap().print.as_ref().unwrap();
            assert_eq!(state.image.as_ref().unwrap().id(), original_id);
            let _ = send(&mut app, Print::Preset(Action::Edit));
            let _ = send(&mut app, Print::Preset(Action::Name("双页讲义".into())));
            let _ = send(&mut app, Print::Preset(Action::MakeDefault(true)));
            output_snapshot(&app, "preset-editor", size);
            let _ = send(&mut app, Print::Preset(Action::Save));
            let state = app.dialog.as_ref().unwrap().print.as_ref().unwrap();
            let preset = state.presets.collection.get("双页讲义").unwrap();
            assert_eq!(preset.copies, 2);
            assert!(!preset.collate);
            assert_eq!(preset.layout.mode, Mode::Multiple);
            if state.device.is_some() {
                assert_eq!(preset.printer.as_deref(), Some(state.selected.as_str()));
                assert!(preset.paper.is_some());
            }
            output_snapshot(&app, "preset", size);
            output_snapshot(&app, "narrow", Size::new(860.0, 640.0));
            output_snapshot(&app, "compact", Size::new(560.0, 380.0));
            app.language = Language::En;
            app.palette = theme::Palette::LIGHT;
            output_snapshot(&app, "multiple-en", size);
            app.language = Language::Zh;
            app.palette = theme::Palette::DARK;
            let _ = send(&mut app, Print::Copies(1));
            let _ = send(&mut app, Print::Collate(true));
            let _ = send(&mut app, Print::Preset(Action::Edit));
            let _ = send(&mut app, Print::Preset(Action::Delete));
            let _ = send(&mut app, Print::Preset(Action::ConfirmDelete));
        }
    }
    let preview = app
        .dialog
        .as_ref()
        .unwrap()
        .print
        .as_ref()
        .unwrap()
        .image
        .clone()
        .unwrap();
    deliver_output_task(&mut app, old);
    let state = app.dialog.as_ref().unwrap().print.as_ref().unwrap();
    assert_eq!(state.image.as_ref().unwrap().id(), preview.id());
    // Restore a non-default paper and multi-page settings through the real
    // asynchronous driver flow (or exercise built-in paper sizes on CI).
    use dialog::print::presets::Action;
    let choice = if let Some(Ok(settings)) = &state.device {
        settings
            .papers
            .iter()
            .find(|paper| paper.to_string() == "A3")
            .cloned()
            .map(Print::SelectPaper)
    } else {
        Some(Print::OfflinePaper(
            print::PaperChoice::standard()
                .find(|p| p.to_string() == "A3")
                .unwrap(),
        ))
    };
    if let Some(choice) = choice {
        let paper = send(&mut app, choice);
        deliver_output_task(&mut app, paper);
        let update = send(
            &mut app,
            Print::Layout(Layout {
                mode: Mode::Multiple,
                rows: 2,
                columns: 3,
                ..Default::default()
            }),
        );
        deliver_output_task(&mut app, update);
        let preset = |app: &mut App, action| {
            let task = send(app, Print::Preset(action));
            deliver_output_task(app, task);
        };
        let name = "A3 六页";
        preset(&mut app, Action::Edit);
        preset(&mut app, Action::Name(name.into()));
        preset(&mut app, Action::MakeDefault(true));
        preset(&mut app, Action::Save);
        preset(&mut app, Action::Reset);
        let pages = send(&mut app, Print::Range("1, 3".into()));
        deliver_output_task(&mut app, pages);
        preset(&mut app, Action::Select(name.into()));
        let state = app.dialog.as_ref().unwrap().print.as_ref().unwrap();
        assert_eq!(state.pages(), [0, 2]);
        assert_eq!(state.layout.columns, 3);
        assert_eq!(state.layout.rows, 2);
        assert!(state.can_save_layout() && state.image.is_some());
        assert!(
            state.presets.warning.is_none(),
            "{:?}",
            state.presets.warning
        );
        assert!((state.paper().width - 420.0 * print::layout::PT_PER_MM).abs() < 2.0);
        assert_eq!(state.paper(), state.plan.as_ref().unwrap().paper);
        output_snapshot(&app, "preset-a3", size);
        preset(&mut app, Action::Reset);
        let layout = send(
            &mut app,
            Print::Layout(Layout {
                mode: Mode::Booklet,
                ..Default::default()
            }),
        );
        deliver_output_task(&mut app, layout);
    }
    let _ = send(&mut app, Print::Number(Number::First, "0".into()));
    let state = app.dialog.as_ref().unwrap().print.as_ref().unwrap();
    assert!(state.validation.is_some());
    assert!(state.plan.is_none() && !state.can_print());
    let task = send(
        &mut app,
        Print::Layout(Layout {
            mode: Mode::Multiple,
            ..Default::default()
        }),
    );
    deliver_output_task(&mut app, task);
    let task = send(&mut app, Print::Range("1，3".into()));
    deliver_output_task(&mut app, task);
    let serial = app.jobs.dialog_serial;
    let _picker = send(&mut app, Print::SaveLayout);
    let task = send(&mut app, Print::SaveTo(serial, Some(doc.path.clone())));
    deliver_output_task(&mut app, task);
    let state = app.dialog.as_ref().unwrap().print.as_ref().unwrap();
    assert!(state.error.is_some() && !state.busy());
    let output = std::env::temp_dir().join(format!(
        "folio-print-layout-dialog-{}.pdf",
        std::process::id()
    ));
    let _picker = send(&mut app, Print::SaveLayout);
    let task = send(&mut app, Print::SaveTo(serial, Some(output.clone())));
    deliver_output_task(&mut app, task);
    settle(&mut app, |app| {
        app.document().is_some_and(|doc| doc.path == output)
    });
    assert_eq!(app.document().unwrap().pages.len(), 1);
    assert_eq!(app.live_tab_count(), 2);
    drop(app);
    let _ = std::fs::remove_file(output);
}
