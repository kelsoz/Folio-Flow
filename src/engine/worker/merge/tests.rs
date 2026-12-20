use super::*;
use crate::annotation::geometry::NormPoint;
use crate::annotation::model::{Annotation, AnnotationStyle, Shape};
use crate::engine::{
    EditRequest, Event,
    tests::{fixture_path, geometry_fixture_path, open_fixture},
};
use std::fs;

fn disk(path: PathBuf) -> Input {
    Input { path, live: None }
}

#[test]
fn live_edits_and_unvisited_pdf_keep_text_geometry_and_editable_annotations() {
    let fixture = open_fixture();
    let original = fs::read(&fixture.doc.path).unwrap();
    fixture.engine.apply_edit(EditRequest {
        doc: fixture.doc.id,
        sources: vec![1, 0],
        rotations: vec![(1, 1)],
        crops: vec![],
    });
    let edited = fixture.wait(|event| match event {
        Event::Edited { info, .. } => Some(info),
        _ => None,
    });
    let ann = Annotation {
        id: AnnotationId(1),
        shape: Shape::Rect {
            a: NormPoint::new(0.2, 0.1),
            b: NormPoint::new(0.5, 0.2),
        },
        style: AnnotationStyle::default_shape(),
        rotation: 0.0,
    };
    let snapshot = AnnotationExportSnapshot {
        visible: true,
        pages: [(0, vec![ann.clone()])].into(),
    };
    use crate::annotation::pdf_sync::apply_annotations_to_document;
    use crate::annotation::rasterize::STAMP_DPI;
    let lazy = std::env::temp_dir().join(format!("folio-未载入-{}.pdf", std::process::id()));
    {
        let _guard = super::super::exclusive();
        let mut doc = crate::engine::shared_pdfium()
            .load_pdf_from_file(&geometry_fixture_path(), None)
            .unwrap();
        apply_annotations_to_document(&mut doc, &snapshot, STAMP_DPI).unwrap();
        fs::write(&lazy, doc.save_to_bytes().unwrap()).unwrap();
    }
    let inputs = vec![
        disk(lazy.clone()),
        Input {
            path: fixture.doc.path.clone(),
            live: Some((fixture.engine.clone(), edited.id, snapshot)),
        },
    ];
    let mut progress = Vec::new();
    let merged = combine(inputs, &AtomicBool::new(false), |n| progress.push(n)).unwrap();
    assert_eq!(merged.pages, 7);
    assert_eq!(progress, [1, 2]);
    assert_eq!(fs::read(&fixture.doc.path).unwrap(), original);
    {
        let _guard = super::super::exclusive();
        let doc = crate::engine::shared_pdfium()
            .load_pdf_from_byte_vec(merged.bytes, None)
            .unwrap();
        assert_eq!(doc.pages().len(), 7);
        let layers = merged.layers;
        assert_eq!(layers.pages.len(), 2);
        assert_eq!(layers.pages[&0][0].shape, ann.shape);
        assert_eq!(layers.pages[&5][0].shape, ann.shape);
        assert_ne!(layers.pages[&0][0].id, layers.pages[&5][0].id);
        assert_eq!(doc.pages().get(0).unwrap().width().value, 512.0);
        let first = doc.pages().get(5).unwrap();
        assert_eq!(first.width().value, 792.0);
        // all() bounds text by the displayed (rotated) page size in
        // unrotated PDF coordinates, which can omit the page heading.
        let text: String = first
            .text()
            .unwrap()
            .chars()
            .iter()
            .filter_map(|ch| ch.unicode_char())
            .collect();
        assert!(text.contains("Results"), "{text}");
        let second = doc.pages().get(6).unwrap();
        assert!(second.text().unwrap().all().contains("Sample Document"));
    }
    fs::remove_file(lazy).unwrap();
}

#[test]
fn invalid_source_stale_document_and_cancellation_never_produce_partial_results() {
    let cancel = AtomicBool::new(false);
    let inputs = || vec![disk(fixture_path()), disk(geometry_fixture_path())];
    assert!(combine(vec![disk(fixture_path())], &cancel, |_| {}).is_err());
    assert!(
        combine(
            vec![
                disk(fixture_path()),
                disk(fixture_path().with_extension("missing.pdf"))
            ],
            &cancel,
            |_| {}
        )
        .is_err()
    );
    let fixture = open_fixture();
    let stale = Input {
        path: fixture_path(),
        live: Some((
            fixture.engine.clone(),
            fixture.doc.id + 1,
            Default::default(),
        )),
    };
    assert!(combine(vec![stale, disk(geometry_fixture_path())], &cancel, |_| {}).is_err());
    assert!(combine(inputs(), &cancel, |_| cancel.store(true, Ordering::Release)).is_err());
}
