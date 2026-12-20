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
