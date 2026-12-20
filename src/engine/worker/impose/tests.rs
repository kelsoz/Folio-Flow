use super::*;
use crate::engine::Bitmap;
use crate::engine::print::layout::{Layout, Mode, Order, Paper, Scale};
use crate::engine::tests::{fixture_path, geometry_fixture_path, open_path};

fn compare(name: &str, file: PathBuf, layout: Layout, appearance: Appearance, landscape: bool) {
    let fixture = open_path(file);
    let dir = std::env::var_os("FOLIO_LAYOUT_TEST_OUTPUT").map(PathBuf::from);
    let path = if let Some(dir) = &dir {
        std::fs::create_dir_all(dir).unwrap();
        dir.join(format!("{name}.pdf"))
    } else {
        std::env::temp_dir().join(format!("folio-layout-{name}-{}.pdf", std::process::id()))
    };
    let selected = if layout.mode == Mode::Poster {
        vec![0]
    } else {
        (0..fixture.doc.pages.len() as u32).collect::<Vec<_>>()
    };
    let plan =
        Arc::new(Plan::new(&fixture.doc.pages, &selected, Paper::a4(landscape), layout).unwrap());
    let output = Output {
        plan: plan.clone(),
        appearance,
        annotations: Arc::default(),
        engine: fixture.engine.clone(),
        doc: fixture.doc.id,
        protected: vec![fixture.doc.path.clone()],
    };
    let mut done = 0;
    output
        .write(&path, &AtomicBool::new(false), None, |n| done = n)
        .unwrap();
    assert_eq!(done, plan.count);
    let _guard = super::super::exclusive();
    let pdfium = crate::engine::shared_pdfium();
    let source = pdfium.load_pdf_from_file(&fixture.doc.path, None).unwrap();
    let printed = pdfium.load_pdf_from_file(&path, None).unwrap();
    assert_eq!(printed.pages().len() as u32, plan.count);
    for i in 0..plan.count {
        let side = plan.side(i).unwrap();
        let preview = Request {
            doc: output.doc,
            side,
            appearance,
            annotations: Arc::default(),
        };
        let Bitmap {
            width,
            height,
            rgba,
        } = preview.render_at(&source, 1.0).unwrap();
        let page = printed.pages().get(i as i32).unwrap();
        assert!((page.width().value - plan.paper.width).abs() < 0.1);
        if name == "text" {
            let export = super::super::extract::markdown_page(
                &page,
                PageSize {
                    width: page.width().value,
                    height: page.height().value,
                },
            );
            let body = crate::engine::markdown::render(&[export], &[]);
            let mut rest = body.as_str();
            for part in [
                "Sample Document",
                "Introduction",
                "This fixture",
                "hyphenated word",
                "first item",
                "second item",
                "let answer",
                "Results",
                "The second page",
                "Table 1",
                "Model",
                "Small",
                "Big net",
                "Option",
                "Description",
            ] {
                rest = rest
                    .split_once(part)
                    .unwrap_or_else(|| panic!("missing or out of order: {part}\n{body}"))
                    .1;
            }
        }
        let actual = page
            .render_with_config(&PdfRenderConfig::new().set_fixed_size(width as i32, height as i32))
            .unwrap()
            .as_rgba_bytes();
        let diff = actual
            .iter()
            .zip(&rgba)
            .map(|(a, b)| u64::from(a.abs_diff(*b)))
            .sum::<u64>() as f64
            / actual.len() as f64;
        if let Some(dir) = &dir {
            for (kind, data) in [("preview", &rgba), ("output", &actual)] {
                image::save_buffer(
                    dir.join(format!("{name}-{kind}-{i}.png")),
                    data,
                    width,
                    height,
                    image::ColorType::Rgba8,
                )
                .unwrap();
            }
        }
        eprintln!("{name} {i}: {diff:.3}");
        assert!(
            diff < 6.0,
            "paper rendering differs from preview for {name} side {i}: {diff:.3}"
        );
    }
    drop(printed);
    drop(source);
    drop(_guard);
    if dir.is_none() {
        std::fs::remove_file(&path).unwrap();
    }
}

#[test]
fn vector_pdf_matches_multi_up_preview_including_intrinsic_rotation_and_crop() {
    let layout = Layout {
        mode: Mode::Multiple,
        rows: 2,
        border: true,
        order: Order::DownReverse,
        ..Default::default()
    };
    compare(
        "geometry",
        geometry_fixture_path(),
        layout,
        Appearance::default(),
        false,
    );
    compare("text", fixture_path(), layout, Appearance::default(), true);
}

#[test]
fn print_pdf_marks_follow_the_page_and_document_only_keeps_text_without_marks() {
    use crate::annotation::geometry::NormPoint;
    use crate::annotation::model::{Annotation, AnnotationId, AnnotationStyle, Shape};
    let fixture = open_path(fixture_path());
    let plan = Arc::new(
        Plan::new(
            &fixture.doc.pages,
            &[1, 0],
            Paper::a4(false),
            Layout {
                mode: Mode::Multiple,
                columns: 1,
                rows: 2,
                ..Default::default()
            },
        )
        .unwrap(),
    );
    let mark = Annotation {
        id: AnnotationId(1),
        shape: Shape::Rect {
            a: NormPoint::new(0.21, 0.14),
            b: NormPoint::new(0.8, 0.45),
        },
        rotation: 0.0,
        style: AnnotationStyle {
            color: [1.0, 0.0, 0.0, 1.0],
            fill_color: [1.0, 0.0, 0.0, 1.0],
            fill_enabled: true,
            ..AnnotationStyle::default_shape()
        },
    };
    let annotations = Arc::new(AnnotationExportSnapshot {
        visible: true,
        pages: [(0, vec![mark])].into(),
    });
    let path = std::env::temp_dir().join(format!("folio-print-marks-{}.pdf", std::process::id()));
    let side = plan.side(0).unwrap();
    assert!(side.items[1].rotate);
    for include in [false, true] {
        let appearance = Appearance {
            annotations: include,
            ..Default::default()
        };
        let output = Output {
            plan: plan.clone(),
            appearance,
            annotations: annotations.clone(),
            engine: fixture.engine.clone(),
            doc: fixture.doc.id,
            protected: vec![fixture.doc.path.clone()],
        };
        output
            .write(&path, &AtomicBool::new(false), None, |_| {})
            .unwrap();
        let _guard = super::super::exclusive();
        let pdfium = crate::engine::shared_pdfium();
        let source = pdfium.load_pdf_from_file(&fixture.doc.path, None).unwrap();
        let preview = Request {
            doc: output.doc,
            side: side.clone(),
            appearance,
            annotations: annotations.clone(),
        };
        let bitmap = preview.render_at(&source, 1.0).unwrap();
        let printed = pdfium.load_pdf_from_file(&path, None).unwrap();
        let page = printed.pages().first().unwrap();
        assert!(page.annotations().is_empty());
        assert!(page.text().unwrap().all().contains("Sample Document"));
        let actual = page
            .render_with_config(
                &PdfRenderConfig::new().set_fixed_size(bitmap.width as i32, bitmap.height as i32),
            )
            .unwrap()
            .as_rgba_bytes();
        let red = |rgba: &[u8]| rgba[0] > 230 && rgba[1] < 50 && rgba[2] < 50;
        let expected = bitmap
            .rgba
            .as_chunks::<4>()
            .0
            .iter()
            .filter(|px| red(*px))
            .count();
        let found = actual
            .as_chunks::<4>()
            .0
            .iter()
            .filter(|px| red(*px))
            .count();
        let bounds = |rgba: &[u8]| {
            let mut bounds = [bitmap.width, bitmap.height, 0, 0];
            for (i, _) in rgba
                .as_chunks::<4>()
                .0
                .iter()
                .enumerate()
                .filter(|(_, px)| red(*px))
            {
                let x = i as u32 % bitmap.width;
                let y = i as u32 / bitmap.width;
                bounds[0] = bounds[0].min(x);
                bounds[1] = bounds[1].min(y);
                bounds[2] = bounds[2].max(x);
                bounds[3] = bounds[3].max(y);
            }
            bounds
        };
        if !include {
            assert_eq!((expected, found), (0, 0));
            continue;
        }
        // PDFium resamples a 216 DPI stamp while the preview draws at
        // display scale. Allow a single anti-aliased pixel at each edge,
        // and require a solid interior at the correct position.
        let expected_bounds = bounds(&bitmap.rgba);
        let actual_bounds = bounds(&actual);
        for (a, b) in expected_bounds.into_iter().zip(actual_bounds) {
            assert!(
                a.abs_diff(b) <= 1,
                "{expected_bounds:?} vs {actual_bounds:?}"
            );
        }
        let [left, top, right, bottom] = expected_bounds;
        assert!(left > bitmap.width / 2 && top > bitmap.height / 2);
        assert!(expected > 35_000 && found > 35_000);
        for y in top + 1..bottom {
            for x in left + 1..right {
                let index = (y * bitmap.width + x) as usize * 4;
                assert!(red(&actual[index..]) && red(&bitmap.rgba[index..]));
            }
        }
    }
    std::fs::remove_file(path).unwrap();
}

#[test]
fn cancelled_layout_pdf_preserves_an_existing_destination() {
    let fixture = open_path(fixture_path());
    let output = Output {
        plan: Arc::new(
            Plan::new(
                &fixture.doc.pages,
                &[0, 1, 2],
                Paper::a4(false),
                Layout::default(),
            )
            .unwrap(),
        ),
        appearance: Appearance::default(),
        annotations: Arc::default(),
        engine: fixture.engine.clone(),
        doc: fixture.doc.id,
        protected: vec![fixture.doc.path.clone()],
    };
    let path = std::env::temp_dir().join(format!("folio-cancel-output-{}.pdf", std::process::id()));
    std::fs::write(&path, b"original").unwrap();
    let cancelled = AtomicBool::new(false);
    let result = output.write(&path, &cancelled, None, |done| {
        assert_eq!(done, 1);
        cancelled.store(true, Ordering::Release);
    });
    assert!(result.is_err());
    assert_eq!(std::fs::read(&path).unwrap(), b"original");
    std::fs::remove_file(path).unwrap();
}

#[test]
fn vector_and_image_pdf_match_paper_sides_across_modes() {
    let file = std::env::var_os("FOLIO_PRINT_TEST_SOURCE")
        .map(PathBuf::from)
        .unwrap_or_else(fixture_path);
    let layout = Layout {
        mode: Mode::Multiple,
        border: true,
        ..Default::default()
    };
    for (name, config, landscape) in [
        ("two", layout, true),
        ("rotated", layout, false),
        (
            "four",
            Layout {
                rows: 2,
                order: Order::DownReverse,
                ..layout
            },
            false,
        ),
        (
            "booklet",
            Layout {
                mode: Mode::Booklet,
                ..Default::default()
            },
            true,
        ),
        (
            "poster",
            Layout {
                mode: Mode::Poster,
                poster_percent: 180,
                labels: true,
                cut_marks: true,
                ..Default::default()
            },
            false,
        ),
        (
            "size",
            Layout {
                scale: Scale::Custom,
                percent: 155,
                ..Default::default()
            },
            false,
        ),
    ] {
        compare(name, file.clone(), config, Appearance::default(), landscape);
    }
    compare(
        "gray",
        file,
        layout,
        Appearance {
            grayscale: true,
            save_ink: true,
            image_dpi: Some(150),
            ..Default::default()
        },
        true,
    );
}
