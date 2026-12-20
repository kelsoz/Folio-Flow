//! Run both actual Windows drawing paths against a memory DC. This covers
//! clipping, page rotations and strip compositing even without a spooler.
use super::super::{Data, Selection, Target};
use super::*;
use crate::engine::print::layout::{Appearance, Layout, Mode, Order, Plan};
use crate::engine::print::preview::Request;
use crate::engine::tests::{geometry_fixture_path, open_path};
use std::path::PathBuf;

#[test]
fn gdi_layout_matches_sheet_preview_in_vector_and_raster_modes() {
    const WIDTH: i32 = 800;
    const HEIGHT: i32 = 600;
    let paper = Paper {
        width: WIDTH as f32,
        height: HEIGHT as f32,
        printable: Rect {
            x: 0.0,
            y: 0.0,
            width: WIDTH as f32,
            height: HEIGHT as f32,
        },
    };
    let fixture = open_path(
        std::env::var_os("FOLIO_PRINT_TEST_SOURCE")
            .map(PathBuf::from)
            .unwrap_or_else(geometry_fixture_path),
    );
    let path = &fixture.doc.path;
    let dir = std::env::var_os("FOLIO_LAYOUT_TEST_OUTPUT").map(PathBuf::from);
    let multi = Layout {
        mode: Mode::Multiple,
        rows: 2,
        order: Order::Down,
        border: true,
        ..Default::default()
    };
    let poster = Layout {
        mode: Mode::Poster,
        poster_percent: 220,
        cut_marks: true,
        ..Default::default()
    };
    for (name, layout, appearance) in [
        ("multi", multi, Appearance::default()),
        (
            "image",
            multi,
            Appearance {
                image_dpi: Some(150),
                ..Default::default()
            },
        ),
        (
            "gray",
            multi,
            Appearance {
                grayscale: true,
                save_ink: true,
                ..Default::default()
            },
        ),
        ("poster", poster, Appearance::default()),
        (
            "strips",
            poster,
            Appearance {
                image_dpi: Some(300),
                ..Default::default()
            },
        ),
        (
            "booklet",
            Layout {
                mode: Mode::Booklet,
                ..Default::default()
            },
            Appearance::default(),
        ),
    ] {
        let dc = unsafe { CreateCompatibleDC(None) };
        assert!(!dc.is_invalid());
        let info = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: WIDTH,
                biHeight: -HEIGHT,
                biPlanes: 1,
                biBitCount: 32,
                biCompression: BI_RGB.0,
                ..Default::default()
            },
            ..Default::default()
        };
        let mut addr = std::ptr::null_mut();
        let dib = unsafe {
            CreateDIBSection(Some(dc), &info, DIB_RGB_COLORS, &mut addr, None, 0).unwrap()
        };
        let previous = unsafe { SelectObject(dc, dib.into()) };
        let metrics = Metrics {
            paper,
            px: 1.0,
            py: 1.0,
            left: 0,
            top: 0,
        };
        let target = Target {
            dc: dc.0 as isize,
            selection: Selection::All,
            layout,
            appearance,
            output: None,
            _devmode: None,
        };
        let plan = Plan::new(&fixture.doc.pages, &[0, 1, 2, 3, 4], paper, layout).unwrap();
        let session = Session::prepare(
            target,
            Data::Owned(std::fs::read(path).unwrap()),
            plan,
            metrics,
        )
        .unwrap();
        for i in 0..session.plan.count.min(4) {
            let side = session.plan.side(i).unwrap();
            let length = (WIDTH * HEIGHT * 4) as usize;
            unsafe {
                std::ptr::write_bytes(addr.cast::<u8>(), 255, length);
            }
            for item in &side.items {
                session.draw_page(item, &AtomicBool::new(false)).unwrap();
            }
            session.metrics.decorate(dc, &side).unwrap();
            unsafe {
                GdiFlush().unwrap();
            }
            let mut pixels =
                unsafe { std::slice::from_raw_parts(addr.cast::<u8>(), length) }.to_vec();
            for px in pixels.as_chunks_mut::<4>().0 {
                px.swap(0, 2);
                px[3] = 255;
            }
            let expected = {
                let _guard = crate::engine::worker::exclusive();
                let doc = crate::engine::shared_pdfium()
                    .load_pdf_from_file(path, None)
                    .unwrap();
                Request {
                    doc: 1,
                    side,
                    appearance,
                    annotations: Default::default(),
                }
                .render_at(&doc, 1.0)
                .unwrap()
            };
            if let Some(dir) = &dir {
                std::fs::create_dir_all(dir).unwrap();
                image::save_buffer(
                    dir.join(format!("gdi-{name}-{i}.png")),
                    &pixels,
                    WIDTH as u32,
                    HEIGHT as u32,
                    image::ColorType::Rgba8,
                )
                .unwrap();
            }
            let error = pixels
                .iter()
                .zip(&expected.rgba)
                .map(|(a, b)| u64::from(a.abs_diff(*b)))
                .sum::<u64>() as f64
                / pixels.len() as f64;
            eprintln!("{name} {i}: {error:.3}");
            assert!(
                error < 5.0,
                "GDI output differs from preview on {name} side {i}: {error:.3}"
            );
        }
        unsafe {
            SelectObject(dc, previous);
            DeleteObject(dib.into()).unwrap();
        }
        drop(session);
    }
}
