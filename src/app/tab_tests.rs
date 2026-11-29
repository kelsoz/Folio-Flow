//! End-to-end tests for close decisions and output ownership across PDF tabs.
use super::tests::{fixture_path, settle};
use super::*;
use std::{fs, path::Path};

/// Every writable PDF (including a mistakenly accepted output) is a private copy.
struct Scratch(PathBuf);

impl Scratch {
    fn new(label: &str) -> Self {
        for n in 0.. {
            let dir =
                std::env::temp_dir().join(format!("folio-tabs-{label}-{}-{n}", std::process::id()));
            match fs::create_dir(&dir) {
                Ok(()) => return Self(dir),
                Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
                Err(e) => panic!("could not create test directory: {e}"),
            }
        }
        unreachable!()
    }

    fn open_copy(&self, app: &mut App, name: &str) -> (u64, PathBuf) {
        let path = self.0.join(name);
        fs::copy(fixture_path(), &path).unwrap();
        let _ = app.update(Message::OpenFiles(vec![path.clone()]));
        settle(app, |a| a.document().is_some_and(|doc| doc.path == path));
        (app.active_tab_id().unwrap(), path)
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn edit(app: &mut App, message: Message) {
    let revision = app.document().unwrap().id;
    let _ = app.update(message);
    settle(app, |a| {
        !a.document_busy() && a.document().is_some_and(|doc| doc.id != revision)
    });
    assert!(app.edits.dirty());
}

#[test]
fn invalid_new_pdf_returns_to_the_initiating_reader_without_losing_edits() {
    let tmp = Scratch::new("bad-open");
    let (mut app, _) = App::boot(Options::default());
    let (a, _) = tmp.open_copy(&mut app, "working.pdf");
    edit(&mut app, Message::Rotate(1));
    let (b, _) = tmp.open_copy(&mut app, "reference.pdf");
    let _ = app.update(Message::SelectDocumentTab(a));
    let bad = tmp.0.join("bad.pdf");
    fs::write(&bad, b"not a PDF").unwrap();
    let _ = app.update(Message::OpenFiles(vec![bad]));
    settle(&mut app, |app| app.tab_order.len() == 2);
    assert_eq!(app.active_tab_id(), Some(a));
    assert_eq!(app.tab_order, [a, b]);
    assert!(app.edits.dirty());
}

#[test]
fn filename_dropdown_switches_documents_without_an_extra_toolbar_row() {
    let tmp = Scratch::new("clicks");
    let (mut app, _) = App::boot(Options::default());
    let (a, _) = tmp.open_copy(&mut app, "reference.pdf");
    let (b, _) = tmp.open_copy(&mut app, "review.pdf");
    let (c, _) = tmp.open_copy(&mut app, "budget.pdf");
    assert_eq!(app.active_tab_id(), Some(c));
    for (width, name, target) in [
        (560.0, "reference.pdf", a),
        (1000.0, "review.pdf", b),
        (1360.0, "budget.pdf", c),
    ] {
        let size = Size::new(width, 380.0);
        let _ = app.update(Message::WindowSize(size));
        let mut ui = iced_test::Simulator::with_size(iced::Settings::default(), size, app.view());
        assert!(
            ui.find(name).is_err(),
            "inactive names should not occupy toolbar space"
        );
        assert_eq!(
            theme::content_top(width),
            102.0,
            "preserve original single-row layout"
        );
        ui.point_at(Point::new(92.0, 47.0));
        ui.simulate(iced_test::simulator::click());
        for message in ui.into_messages().collect::<Vec<_>>() {
            let _ = app.update(message);
        }
        assert!(
            app.documents_open,
            "filename must open the list at width {width}"
        );
        let mut ui = iced_test::Simulator::with_size(iced::Settings::default(), size, app.view());
        let bounds = ui.find(name).unwrap().visible_bounds().unwrap();
        assert!(bounds.y >= theme::title_bottom(width) && bounds.y + bounds.height < size.height);
        ui.click(name).unwrap();
        for message in ui.into_messages().collect::<Vec<_>>() {
            let _ = app.update(message);
        }
        assert!(!app.documents_open);
        assert_eq!(app.active_tab_id(), Some(target));
    }
    assert_eq!(app.tab_order, [a, b, c]);
}

#[test]
fn dismissing_the_document_list_does_not_close_find_or_change_the_document() {
    let tmp = Scratch::new("dismiss");
    let (mut app, _) = App::boot(Options::default());
    let (id, _) = tmp.open_copy(&mut app, "reader.pdf");
    app.find.open = true;
    let _ = app.update(Message::ToggleDocuments);
    let _ = app.update(Message::Escape);
    assert!(!app.documents_open && app.find.open);
    let _ = app.update(Message::ToggleMore);
    let _ = app.update(Message::ToggleDocuments);
    assert!(app.documents_open && !app.more_open);
    let mut ui = iced_test::Simulator::with_size(
        iced::Settings::default(),
        Size::new(1000.0, 700.0),
        app.view(),
    );
    ui.point_at(Point::new(600.0, 450.0));
    ui.simulate(iced_test::simulator::click());
    for message in ui.into_messages().collect::<Vec<_>>() {
        let _ = app.update(message);
    }
    assert!(!app.documents_open && app.find.open);
    assert_eq!(app.active_tab_id(), Some(id));
}

#[test]
fn multi_open_shows_the_last_new_document_and_deduplicates_existing_files() {
    let tmp = Scratch::new("group");
    let (mut app, _) = App::boot(Options::default());
    let (a, first) = tmp.open_copy(&mut app, "open.pdf");
    let second = tmp.0.join("second.pdf");
    let third = tmp.0.join("third.pdf");
    for path in [&second, &third] {
        fs::copy(fixture_path(), path).unwrap();
    }
    let _ = app.update(Message::OpenFiles(vec![
        first.clone(),
        second.clone(),
        third.clone(),
        second.clone(),
        first.clone(),
    ]));
    settle(&mut app, |app| {
        app.document().is_some_and(|d| d.path == third)
    });
    assert_eq!(
        app.tab_items()
            .into_iter()
            .map(|t| t.path)
            .collect::<Vec<_>>(),
        [first.clone(), second, third]
    );
    let _ = app.update(Message::OpenFiles(vec![first]));
    assert_eq!(app.active_tab_id(), Some(a));
    assert_eq!(app.tab_order.len(), 3);
}

fn assert_prompt(app: &App, path: &Path) {
    assert_eq!(
        app.dialog.as_ref().map(|d| d.kind),
        Some(dialog::Kind::Leave)
    );
    assert_eq!(app.leave_document_path(), Some(path));
}

#[test]
fn cancelling_window_exit_keeps_even_the_dirty_tab_already_marked_discard() {
    let tmp = Scratch::new("exit");
    let (mut app, _) = App::boot(Options::default());
    let (a, first) = tmp.open_copy(&mut app, "first.pdf");
    edit(&mut app, Message::Rotate(1));
    let (b, second) = tmp.open_copy(&mut app, "second.pdf");
    edit(&mut app, Message::DeletePages);
    let (c, clean) = tmp.open_copy(&mut app, "clean.pdf");
    // A clean, visible tab must not short-circuit the scan of the parked tabs.
    let record = tmp.0.join("reading.json");
    app.reading_path = Some(record.clone());
    app.remember_reading = true;
    let _ = app.update(Message::WindowAction(WindowAction::Close));
    assert_prompt(&app, &first);
    let _ = app.update(Message::LeaveChoice(LeaveChoice::Discard));
    assert_prompt(&app, &second);
    let _ = app.update(Message::DialogClose);
    let _ = app.update(Message::Animate(Instant::now() + Duration::from_secs(1)));
    assert!(app.leave_document_path().is_none());
    assert!(app.dialog.is_none());
    assert_eq!(
        app.tab_items()
            .iter()
            .map(|t| (t.id, t.dirty))
            .collect::<Vec<_>>(),
        [(a, true), (b, true), (c, false)]
    );
    assert!(!record.exists(), "cancel must not finalize window exit");

    // Cancellation also clears the first discard decision on the next attempt.
    let _ = app.update(Message::WindowAction(WindowAction::Close));
    assert_prompt(&app, &first);
    let _ = app.update(Message::LeaveChoice(LeaveChoice::Discard));
    assert_prompt(&app, &second);
    let _ = app.update(Message::LeaveChoice(LeaveChoice::Discard));
    assert!(app.leave_document_path().is_none());
    assert!(crate::reading::Store::load(&record).get(&clean).is_some());
}

#[test]
fn failed_save_while_closing_a_parked_document_keeps_its_edits_and_both_tabs() {
    let tmp = Scratch::new("save-failure");
    let (mut app, _) = App::boot(Options::default());
    let (id, path) = tmp.open_copy(&mut app, "edited.pdf");
    edit(&mut app, Message::DeletePages);
    let edited_pages = app.viewer.page_count();
    let (other, clean) = tmp.open_copy(&mut app, "visible.pdf");
    let original = fs::read(&clean).unwrap();

    // The edited pages are in memory. Replacing the source with a directory
    // forces a real save error, even as root and without relying on file locks.
    fs::rename(&path, tmp.0.join("backup.pdf")).unwrap();
    fs::create_dir(&path).unwrap();
    let _ = app.update(Message::CloseDocumentTab(id));
    assert_prompt(&app, &path);
    let _ = app.update(Message::LeaveChoice(LeaveChoice::Save));
    settle(&mut app, |a| {
        a.toast
            .as_ref()
            .is_some_and(|toast| toast.tone == Tone::Error)
    });

    assert!(app.leave_document_path().is_none());
    assert_eq!(
        app.tab_items()
            .iter()
            .map(|t| (t.id, t.dirty))
            .collect::<Vec<_>>(),
        [(id, true), (other, false)]
    );
    assert_eq!(fs::read(clean).unwrap(), original);
    let _ = app.update(Message::SelectDocumentTab(id));
    assert_eq!(app.active_tab_id(), Some(id));
    assert_eq!(app.viewer.page_count(), edited_pages);
    assert!(!app.document_busy());
    // No failed-save continuation should consume a subsequent close request.
    let _ = app.update(Message::WindowAction(WindowAction::Close));
    assert_prompt(&app, &path);
}

fn assert_output_rejected(app: &mut App, message: Message) {
    app.toast = None;
    // Inspect the synchronous accept/reject decision before draining worker events.
    let _ = app.handle(message);
    assert!(!app.document_busy(), "the writer must not have started");
    assert!(
        app.toast
            .as_ref()
            .is_some_and(|toast| toast.tone == Tone::Error)
    );
}

#[test]
fn save_as_extract_and_compact_cannot_overwrite_an_open_tab_via_a_path_alias() {
    let tmp = Scratch::new("open-owner");
    let (mut app, _) = App::boot(Options::default());
    let (_, protected) = tmp.open_copy(&mut app, "protected.pdf");
    let (_, source) = tmp.open_copy(&mut app, "source.pdf");
    edit(&mut app, Message::Rotate(1));
    let sub = tmp.0.join("sub");
    fs::create_dir(&sub).unwrap();
    let alias = sub.join("..").join("protected.pdf");
    let before = fs::read(&protected).unwrap();

    assert_output_rejected(&mut app, Message::SaveTo(Some(alias.clone())));
    for path in [alias.clone(), source.clone()] {
        assert_output_rejected(
            &mut app,
            Message::ExtractTo {
                path: Some(path),
                pages: vec![0],
            },
        );
    }
    let _ = app.handle(Message::Compact);
    let doc = app.document().unwrap().id;
    let serial = app.dialog_serial;
    assert_output_rejected(
        &mut app,
        Message::DialogDestination {
            doc,
            serial,
            operation: dialog::Operation::Compact,
            path: Some(alias),
        },
    );
    assert_eq!(app.document().unwrap().path, source);
    assert!(app.edits.dirty());
    assert_eq!(fs::read(protected).unwrap(), before);
}

#[test]
fn save_as_respects_another_tabs_pending_output_until_the_write_finishes() {
    let tmp = Scratch::new("pending-owner");
    let (mut app, _) = App::boot(Options::default());
    let (writer, _) = tmp.open_copy(&mut app, "writer.pdf");
    let (other, source) = tmp.open_copy(&mut app, "other.pdf");
    edit(&mut app, Message::Rotate(1));
    let output = tmp.0.join("new-output.pdf");

    let _ = app.handle(Message::SelectDocumentTab(writer));
    let _ = app.handle(Message::ExtractTo {
        path: Some(output.clone()),
        pages: vec![0],
    });
    assert!(app.document_busy());
    // Deliver both user inputs before the worker's completion reaches the UI.
    let _ = app.handle(Message::SelectDocumentTab(other));
    assert_eq!(app.active_tab_id(), Some(other));
    let _ = app.handle(Message::WindowAction(WindowAction::Close));
    assert!(
        app.dialog.is_none(),
        "a busy parked writer must block exit before prompting for the dirty active tab"
    );
    let _ = app.handle(Message::CloseDocumentTab(writer));
    assert!(app.tab_items().iter().any(|tab| tab.id == writer));
    assert_output_rejected(&mut app, Message::SaveTo(Some(output.clone())));
    assert_eq!(app.document().unwrap().path, source);
    assert!(app.edits.dirty());

    settle(&mut app, |a| !a.parked[&writer].document_busy);
    assert!(output.is_file());
    let _ = app.update(Message::SaveTo(Some(output.clone())));
    settle(&mut app, |a| !a.document_busy());
    assert_eq!(app.document().unwrap().path, output);
    assert!(!app.edits.dirty());
}
