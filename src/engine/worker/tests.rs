use super::document::{
    atomic_write, create_temporary, refuse_mismatched_document, same_file, temporary_path,
};
use super::extract::ViewMap;
use super::*;
use crate::engine::text::Rect;
use std::io::Write;

#[test]
fn a_document_whose_pages_disagree_with_its_info_is_refused() {
    // The placeholder a failed replace leaves behind holds no pages while
    // the recorded info still lists the old ones; saving through it would
    // overwrite the intact file with an empty PDF.
    assert!(refuse_mismatched_document(3, 3).is_none());
    assert!(refuse_mismatched_document(0, 3).is_some());
    assert!(refuse_mismatched_document(2, 3).is_some());
    assert!(refuse_mismatched_document(4, 3).is_some());
}

#[test]
fn temporary_creation_retries_without_deleting_a_collision() {
    static SEQUENCE: AtomicU64 = AtomicU64::new(1);
    let root = std::env::temp_dir().join(format!(
        "folio-temporary-collision-{}-{}",
        std::process::id(),
        SEQUENCE.fetch_add(1, Ordering::Relaxed)
    ));
    std::fs::create_dir_all(&root).unwrap();
    let dest = root.join("output.md");
    let collision = temporary_path(&dest, &SEQUENCE);
    std::fs::write(&collision, b"keep").unwrap();

    let (mut owned, path) = create_temporary(&dest, &SEQUENCE).unwrap();
    assert_ne!(path, collision);
    owned.write_all(b"owned").unwrap();
    drop(owned);

    assert_eq!(std::fs::read(&collision).unwrap(), b"keep");
    assert_eq!(std::fs::read(&path).unwrap(), b"owned");
    std::fs::remove_dir_all(root).unwrap();
}

#[test]
fn atomic_write_replaces_output_and_cleans_up_failed_staging() {
    static SEQUENCE: AtomicU64 = AtomicU64::new(1);
    let root = std::env::temp_dir().join(format!(
        "folio-atomic-write-{}-{}",
        std::process::id(),
        SEQUENCE.fetch_add(1, Ordering::Relaxed)
    ));
    std::fs::create_dir_all(&root).unwrap();
    let dest = root.join("output.md");
    atomic_write(&dest, b"old").unwrap();
    atomic_write(&dest, b"new").unwrap();
    assert_eq!(std::fs::read(&dest).unwrap(), b"new");

    let blocked = root.join("blocked");
    std::fs::create_dir(&blocked).unwrap();
    assert!(atomic_write(&blocked, b"cannot replace a directory").is_err());
    assert!(blocked.is_dir());
    assert_eq!(std::fs::read_dir(&root).unwrap().count(), 2);
    assert!(same_file(&root, &root.join(".")));
    std::fs::remove_dir_all(root).unwrap();
}

#[test]
fn view_map_matches_known_crop_rotation_and_mixed_page_geometry() {
    let _exclusive = exclusive();
    let pdfium = pdfium().as_ref().unwrap();
    let document = pdfium
        .load_pdf_from_file(&crate::engine::tests::geometry_fixture_path(), None)
        .unwrap();

    let sizes = document.pages().page_sizes().unwrap();
    assert_eq!(
        sizes
            .iter()
            .map(|size| (size.width().value, size.height().value))
            .collect::<Vec<_>>(),
        [
            (512.0, 672.0),
            (672.0, 512.0),
            (512.0, 672.0),
            (672.0, 512.0),
            (732.0, 532.0),
        ]
    );

    let expected = [
        (
            (-50.0, 732.0),
            (1.0, 0.0),
            (0.0, -1.0),
            (50.0, 582.0),
            (130.0, 522.0),
            Rect {
                x0: 50.0,
                y0: 522.0,
                x1: 130.0,
                y1: 582.0,
            },
        ),
        (
            (-60.0, -50.0),
            (0.0, 1.0),
            (1.0, 0.0),
            (90.0, 50.0),
            (150.0, 130.0),
            Rect {
                x0: 90.0,
                y0: 50.0,
                x1: 150.0,
                y1: 130.0,
            },
        ),
        (
            (562.0, -60.0),
            (-1.0, 0.0),
            (0.0, 1.0),
            (462.0, 90.0),
            (382.0, 150.0),
            Rect {
                x0: 382.0,
                y0: 90.0,
                x1: 462.0,
                y1: 150.0,
            },
        ),
        (
            (732.0, 562.0),
            (0.0, -1.0),
            (-1.0, 0.0),
            (582.0, 462.0),
            (522.0, 382.0),
            Rect {
                x0: 522.0,
                y0: 382.0,
                x1: 582.0,
                y1: 462.0,
            },
        ),
        (
            (-30.0, 572.0),
            (1.0, 0.0),
            (0.0, -1.0),
            (70.0, 422.0),
            (150.0, 362.0),
            Rect {
                x0: 70.0,
                y0: 362.0,
                x1: 150.0,
                y1: 422.0,
            },
        ),
    ];

    for (index, (origin, x_axis, y_axis, lower_left, upper_right, rect)) in
        expected.into_iter().enumerate()
    {
        let page = document.pages().get(index as i32).unwrap();
        let map = ViewMap::new(&page);
        assert_close(map.origin, origin);
        assert_close(map.x_axis, x_axis);
        assert_close(map.y_axis, y_axis);
        assert_close(map.point(100.0, 150.0), lower_left);
        assert_close(map.point(180.0, 210.0), upper_right);

        let source = PdfRect::new(
            PdfPoints::new(150.0),
            PdfPoints::new(100.0),
            PdfPoints::new(210.0),
            PdfPoints::new(180.0),
        );
        assert_close(
            (map.rect(&source).x0, map.rect(&source).y0),
            (rect.x0, rect.y0),
        );
        assert_close(
            (map.rect(&source).x1, map.rect(&source).y1),
            (rect.x1, rect.y1),
        );

        let display = map.point(123.25, 234.75);
        let delta = (display.0 - map.origin.0, display.1 - map.origin.1);
        let determinant = map.x_axis.0 * map.y_axis.1 - map.y_axis.0 * map.x_axis.1;
        let source_x = (delta.0 * map.y_axis.1 - delta.1 * map.y_axis.0) / determinant;
        let source_y = (map.x_axis.0 * delta.1 - map.x_axis.1 * delta.0) / determinant;
        assert_close((source_x, source_y), (123.25, 234.75));
    }

    fn assert_close(actual: (f32, f32), expected: (f32, f32)) {
        assert!(
            (actual.0 - expected.0).abs() < 0.01 && (actual.1 - expected.1).abs() < 0.01,
            "{actual:?} != {expected:?}"
        );
    }
}

#[test]
fn highlight_comment_is_read_and_an_empty_highlight_is_not() {
    use pdfium_render::prelude::*;

    let _exclusive = exclusive();
    let pdfium = pdfium().as_ref().unwrap();
    let mut document = pdfium.create_new_pdf().unwrap();
    document
        .pages_mut()
        .create_page_at_end(PdfPagePaperSize::a4())
        .unwrap();
    {
        let mut page = document.pages_mut().get(0).unwrap();
        let mut noted = page
            .annotations_mut()
            .create_highlight_annotation()
            .unwrap();
        noted.set_contents("核对这一段\r\n第二行").unwrap();
        noted
            .set_bounds(PdfRect::new(
                PdfPoints::new(700.0),
                PdfPoints::new(72.0),
                PdfPoints::new(730.0),
                PdfPoints::new(240.0),
            ))
            .unwrap();
        let mut empty = page
            .annotations_mut()
            .create_highlight_annotation()
            .unwrap();
        empty
            .set_bounds(PdfRect::new(
                PdfPoints::new(640.0),
                PdfPoints::new(72.0),
                PdfPoints::new(670.0),
                PdfPoints::new(240.0),
            ))
            .unwrap();
    }

    let page = document.pages().get(0).unwrap();
    let comments = super::extract::comments(&page);
    assert_eq!(comments.len(), 1);
    assert_eq!(comments[0].text.as_ref(), "核对这一段\n第二行");
    assert!(!comments[0].rect.is_empty());
    assert!(
        comments[0]
            .rect
            .contains(100.0, comments[0].rect.center_y())
    );
}

#[test]
fn recycling_an_edited_document_keeps_its_content_and_returns_to_idle() {
    let _exclusive = exclusive();
    let pdfium = pdfium().as_ref().unwrap();
    let path = crate::engine::tests::fixture_path();
    let source = pdfium.load_pdf_from_file(&path, None).unwrap();
    let expected = source.pages().get(2).unwrap().text().unwrap().all();
    let mut document = pdfium.create_new_pdf().unwrap();
    document
        .pages_mut()
        .copy_pages_from_document(&source, "3,1,2", 0)
        .unwrap();
    let info = Arc::new(describe(&document, 1, &path));
    let shared = Shared {
        document_loads: Default::default(),
        queue: Mutex::new(super::super::Queue::default()),
        wake: std::sync::Condvar::new(),
        lcd_text: std::sync::atomic::AtomicBool::new(false),
    };
    let emit: Emit = Box::new(|_| {});
    let mut session = Session {
        pdfium,
        pages: VecDeque::new(),
        document,
        source_baseline: None,
        modified: true,
        parsed: RECYCLE_AFTER,
        scratch: None,
        haystacks: vec![None, None, None],
        source_outline: Vec::new(),
        bookmark_sources: vec![0, 1, 2],
        source_title: String::new(),
        info,
        shared: &shared,
        emit: &emit,
        sent: VecDeque::new(),
        tiles_sent: 0,
        lcd_text: shared.lcd_text.load(Ordering::Relaxed),
        copy: None,
        search: None,
        job: None,
    };
    session.tidy();
    assert_eq!(session.parsed, 0);
    assert!(session.scratch.is_none());
    assert_eq!(
        session
            .document
            .pages()
            .get(0)
            .unwrap()
            .text()
            .unwrap()
            .all(),
        expected
    );
}

#[test]
fn hide_empty_leaf_outline_keeps_parents_and_drops_empty_leaves() {
    let mut outline = vec![
        OutlineItem {
            id: 0,
            title: "Chapter".into(),
            depth: 0,
            page: None,
        },
        OutlineItem {
            id: 0,
            title: "Section".into(),
            depth: 1,
            page: Some(0),
        },
        OutlineItem {
            id: 0,
            title: "Orphan".into(),
            depth: 0,
            page: None,
        },
        OutlineItem {
            id: 0,
            title: "Kept".into(),
            depth: 0,
            page: Some(2),
        },
    ];
    hide_empty_leaf_outline(&mut outline);
    let got: Vec<_> = outline
        .iter()
        .map(|item| (item.title.as_str(), item.depth, item.page))
        .collect();
    assert_eq!(
        got,
        [
            ("Chapter", 0, None),
            ("Section", 1, Some(0)),
            ("Kept", 0, Some(2)),
        ]
    );
}

#[test]
fn grouped_tile_budget_is_bounded_at_every_page_width() {
    use crate::engine::TILE;
    for width in [
        1,
        TILE,
        4 * TILE,
        8 * TILE,
        9 * TILE,
        12 * TILE,
        13 * TILE,
        16 * TILE,
        u32::MAX,
    ] {
        let (cols, rows) = batch_grid(width);
        assert!(cols >= 4 && rows >= 1);
        assert!(
            u64::from(cols) * u64::from(rows) * u64::from(TILE) * u64::from(TILE) * 4
                <= 24 * 1024 * 1024
        );
    }
}

#[test]
fn opaque_sharp_text_uses_real_lcd_subpixels() {
    let pdfium = pdfium().as_ref().unwrap();
    let path = crate::engine::tests::fixture_path();
    let doc = pdfium.load_pdf_from_file(&path, None).unwrap();
    let page = doc.pages().get(0).unwrap();
    assert!(!page.has_transparency());
    let region = || super::render::Region {
        page_width: 816,
        page_height: 1056,
        x: 0,
        y: 0,
        width: 816,
        height: 512,
    };
    let full = super::render::render(&page, region(), false).unwrap();
    let sharp = super::render::render(&page, region(), true).unwrap();
    assert_eq!(full.rgba.len(), sharp.rgba.len());
    assert!(sharp.rgba.as_chunks::<4>().0.iter().all(|p| p[3] == 255));
    #[cfg(windows)]
    assert_ne!(
        full.rgba, sharp.rgba,
        "LCD rendering must change actual pixels"
    );
}
