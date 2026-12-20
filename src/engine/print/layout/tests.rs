use super::*;

#[test]
fn sheet_bitmap_limit_covers_large_paper_and_high_dpi() {
    let a3 = Paper::standard(297.0, 420.0, false);
    assert!(a3.bitmap_dimensions(600.0 / 72.0).is_none());
    assert!(a3.bitmap_dimensions(300.0 / 72.0).is_some());
    assert!(Paper::a4(false).bitmap_dimensions(600.0 / 72.0).is_some());
    assert_eq!(Appearance::default().layout_pdf_bitmap_dpi(), None);
    assert_eq!(
        Appearance {
            grayscale: true,
            ..Appearance::default()
        }
        .layout_pdf_bitmap_dpi(),
        Some(300.0),
    );
}

fn sheet() -> Paper {
    Paper {
        width: 640.0,
        height: 840.0,
        printable: Rect {
            x: 15.0,
            y: 25.0,
            width: 600.0,
            height: 800.0,
        },
    }
}

fn plan(layout: Layout, selected: &[u32]) -> Plan {
    Plan::new(
        &[PageSize {
            width: 300.0,
            height: 400.0,
        }; 30],
        selected,
        sheet(),
        layout,
    )
    .unwrap()
}

#[test]
fn n_up_all_four_orders_respect_margins_and_page_selection() {
    let pages = [8, 1, 4, 9, 2, 3, 6];
    for (order, slots) in [
        (Order::Across, [0, 1, 2, 3, 4, 5]),
        (Order::AcrossReverse, [2, 1, 0, 5, 4, 3]),
        (Order::Down, [0, 3, 1, 4, 2, 5]),
        (Order::DownReverse, [2, 5, 1, 4, 0, 3]),
    ] {
        let plan = plan(
            Layout {
                mode: Mode::Multiple,
                columns: 3,
                rows: 2,
                order,
                border: true,
                ..Default::default()
            },
            &pages,
        );
        assert_eq!(plan.count, 2);
        let side = plan.side(0).unwrap();
        assert_eq!(side.decorations().count(), 24);
        for (i, item) in side.items.iter().enumerate() {
            let slot = slots[i];
            assert_eq!(item.page, pages[i]);
            assert_eq!(item.clip.x, 15.0 + (slot % 3) as f32 * 200.0);
            assert_eq!(item.clip.y, 25.0 + (slot / 3) as f32 * 400.0);
            assert!((item.bounds.width / item.bounds.height - 0.75).abs() < 0.001);
            assert!(item.bounds.bottom() <= item.clip.bottom());
        }
        let last = plan.side(1).unwrap();
        assert_eq!(last.items.len(), 1);
        assert_eq!(last.items[0].page, 6);
        assert_eq!(last.items[0].clip, side.items[0].clip);
        assert!(plan.side(2).is_none());
    }
}

#[test]
fn size_respects_natural_dimensions_rotation_and_clip() {
    for (scale, expected) in [
        (Scale::Fit, 600.0),
        (Scale::Actual, 300.0),
        (Scale::Shrink, 300.0),
        (Scale::Custom, 750.0),
    ] {
        let p = plan(
            Layout {
                scale,
                percent: 250,
                ..Default::default()
            },
            &[2],
        );
        let item = p.side(0).unwrap().items[0];
        assert_eq!(item.bounds.width, expected);
        assert_eq!(item.bounds.x, 15.0 + (600.0 - expected) * 0.5);
        assert_eq!(item.clip, sheet().printable);
    }
    let sizes = [PageSize {
        width: 1200.0,
        height: 900.0,
    }];
    for auto_rotate in [true, false] {
        let p = Plan::new(
            &sizes,
            &[0],
            sheet(),
            Layout {
                auto_rotate,
                center: false,
                ..Default::default()
            },
        )
        .unwrap();
        let item = p.side(0).unwrap().items[0];
        assert_eq!(item.rotate, auto_rotate);
        assert_eq!(item.bounds.y, 25.0);
        assert_eq!(item.bounds.height, if auto_rotate { 800.0 } else { 450.0 });
    }
}

#[test]
fn booklet_pads_without_duplicating_pages_and_handles_manual_duplex() {
    let layout = Layout {
        mode: Mode::Booklet,
        ..Default::default()
    };
    let order = |layout| {
        let p = plan(layout, &[8, 4, 7, 2, 0, 3, 5, 1]);
        (0..p.count)
            .map(|i| {
                p.side(i)
                    .unwrap()
                    .items
                    .into_iter()
                    .map(|item| item.page)
                    .collect::<Vec<_>>()
            })
            .collect::<Vec<_>>()
    };
    assert_eq!(order(layout), [[1, 8], [4, 5], [3, 7], [2, 0]]);
    assert_eq!(
        order(Layout {
            sides: Sides::Front,
            ..layout
        }),
        [[1, 8], [3, 7]]
    );
    assert_eq!(
        order(Layout {
            right_binding: true,
            sides: Sides::Back,
            ..layout
        }),
        [[5, 4], [0, 2]]
    );
    assert_eq!(
        order(Layout {
            first_sheet: 2,
            ..layout
        }),
        [[3, 7], [2, 0]]
    );
    for n in 1..=24 {
        let selected = (0..n).collect::<Vec<_>>();
        let p = plan(layout, &selected);
        assert_eq!(p.count, n.div_ceil(4) * 2);
        let mut actual = (0..p.count)
            .flat_map(|i| p.side(i).unwrap().items)
            .map(|item| item.page)
            .collect::<Vec<_>>();
        actual.sort_unstable();
        assert_eq!(actual, selected);
    }
    assert!(plan(layout, &[0]).side(1).unwrap().items.is_empty());
}

#[test]
fn poster_strides_overlap_and_clip_only_at_printable_edges() {
    let layout = Layout {
        mode: Mode::Poster,
        poster_percent: 300,
        overlap_mm: 10,
        cut_marks: true,
        labels: true,
        ..Default::default()
    };
    let p = plan(layout, &[2, 4]);
    assert_eq!(p.count, 8);
    let first = p.side(0).unwrap();
    let item = first.items[0];
    assert_eq!(first.marks.len(), 8);
    assert_eq!(first.label.as_deref(), Some("3   (1/2, 1/2)"));
    assert_eq!(item.bounds.width, 900.0);
    let overlap = 10.0 * PT_PER_MM;
    let next = p.side(3).unwrap().items[0];
    assert!((item.bounds.x - next.bounds.x - (item.clip.width - overlap)).abs() < 0.01);
    assert!((item.bounds.y - next.bounds.y - (item.clip.height - overlap)).abs() < 0.01);
    assert_eq!(p.side(4).unwrap().items[0].page, 4);
    let small = plan(
        Layout {
            poster_percent: 100,
            large_only: true,
            ..layout
        },
        &[0],
    );
    assert_eq!(small.count, 1);
    let side = small.side(0).unwrap();
    assert!(side.marks.is_empty() && side.label.is_none());
}

#[test]
fn invalid_grid_bad_sheets_and_empty_selections_are_rejected() {
    let pages = [PageSize {
        width: 600.0,
        height: 800.0,
    }];
    for layout in [
        Layout {
            columns: 0,
            mode: Mode::Multiple,
            ..Default::default()
        },
        Layout {
            rows: 11,
            mode: Mode::Multiple,
            ..Default::default()
        },
        Layout {
            mode: Mode::Booklet,
            last_sheet: Some(2),
            ..Default::default()
        },
        Layout {
            mode: Mode::Poster,
            overlap_mm: 999,
            ..Default::default()
        },
    ] {
        assert!(Plan::new(&pages, &[0], sheet(), layout).is_err());
    }
    assert!(Plan::new(&pages, &[], sheet(), Layout::default()).is_err());
    assert!(Plan::new(&pages, &[1], sheet(), Layout::default()).is_err());
}
