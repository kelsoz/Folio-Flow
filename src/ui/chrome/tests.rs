use iced::{Event, Point, Size};

use super::controls::{slider_style, tool};
use super::*;
use crate::app::{ToolbarControl, WindowAction};
use crate::ui::icon::Icon;
use crate::ui::viewer::{MAX_ZOOM, MIN_ZOOM};
use iced::Fill;
use iced::advanced::mouse;
use iced::widget::{button, mouse_area, slider, text};

#[test]
fn pin_button_toggles_without_an_open_document_in_both_toolbars() {
    let (mut app, _) = App::boot(crate::app::Options::default());
    for compact in [false, true] {
        assert!(!app.always_on_top);
        for expected in [true, false] {
            let toolbar = if compact {
                super::controls::action_capsule_limited(&app, 3, false)
            } else {
                super::controls::action_tools(&app)
            };
            let mut ui = iced_test::Simulator::with_size(
                iced::Settings::default(),
                Size::new(300.0, TOOL_SIZE),
                toolbar,
            );
            ui.point_at(Point::new(
                TOOL_SIZE + TOOL_GAP + TOOL_SIZE / 2.0,
                TOOL_SIZE / 2.0,
            ));
            ui.simulate(iced_test::simulator::click());
            let toggle = ui
                .into_messages()
                .find(|message| {
                    matches!(
                        message,
                        Message::WindowAction(WindowAction::ToggleAlwaysOnTop)
                    )
                })
                .expect("pin button should toggle the window level");
            let _ = app.update(toggle);
            assert_eq!(app.always_on_top, expected);
        }
    }
}

#[test]
fn hover_wrapper_keeps_file_menu_clicks() {
    let (app, _) = crate::app::App::boot(crate::app::Options::default());
    let mut ui = iced_test::Simulator::with_size(
        iced::Settings::default(),
        Size::new(50.0, 50.0),
        tool(
            &app,
            ToolbarControl::Open,
            Icon::Menu,
            "File menu",
            Some(Message::ToggleMore),
            false,
        ),
    );
    let press = Event::Mouse(mouse::Event::ButtonPressed(mouse::Button::Left));
    let release = Event::Mouse(mouse::Event::ButtonReleased(mouse::Button::Left));

    ui.point_at(Point::new(25.0, 25.0));
    ui.simulate([press, release]);

    let messages: Vec<_> = ui.into_messages().collect();
    assert!(
        messages
            .iter()
            .any(|message| matches!(message, Message::ToggleMore))
    );
}

#[test]
fn capsule_keeps_child_clicks_and_drags_blank_space() {
    let content = button(text(""))
        .width(30)
        .height(30)
        .padding(0)
        .on_press(Message::ZoomReset);
    let press = Event::Mouse(mouse::Event::ButtonPressed(mouse::Button::Left));
    let release = Event::Mouse(mouse::Event::ButtonReleased(mouse::Button::Left));

    let mut ui = iced_test::Simulator::with_size(
        iced::Settings::default(),
        Size::new(200.0, 50.0),
        capsule(content, 200.0, 50.0, Palette::DARK),
    );
    ui.point_at(Point::new(25.0, 25.0));
    ui.simulate([press.clone(), release.clone()]);

    let messages: Vec<_> = ui.into_messages().collect();
    assert_eq!(messages.len(), 1);
    assert!(matches!(messages[0], Message::ZoomReset));

    let mut ui = iced_test::Simulator::with_size(
        iced::Settings::default(),
        Size::new(200.0, 50.0),
        capsule(space().width(Fill).height(Fill), 200.0, 50.0, Palette::DARK),
    );
    ui.point_at(Point::new(150.0, 25.0));
    ui.simulate([
        press,
        Event::Mouse(mouse::Event::CursorMoved {
            position: Point::new(150.0, 33.0),
        }),
    ]);

    let messages: Vec<_> = ui.into_messages().collect();
    assert_eq!(messages.len(), 1);
    assert!(matches!(messages[0], Message::DragWindow));
}

#[test]
fn capsule_drag_includes_its_padding() {
    let mut ui = iced_test::Simulator::with_size(
        iced::Settings::default(),
        Size::new(200.0, 50.0),
        capsule(space().width(Fill).height(Fill), 200.0, 50.0, Palette::DARK),
    );
    ui.point_at(Point::new(195.0, 25.0));
    ui.simulate([
        Event::Mouse(mouse::Event::ButtonPressed(mouse::Button::Left)),
        Event::Mouse(mouse::Event::CursorMoved {
            position: Point::new(195.0, 33.0),
        }),
    ]);

    let messages: Vec<_> = ui.into_messages().collect();
    assert_eq!(messages.len(), 1);
    assert!(matches!(messages[0], Message::DragWindow));
}

#[test]
fn space_between_capsules_drags_the_window() {
    let mut ui = iced_test::Simulator::with_size(
        iced::Settings::default(),
        Size::new(200.0, 50.0),
        drag_space(Fill, 50.0),
    );
    ui.point_at(Point::new(100.0, 25.0));
    ui.simulate([
        Event::Mouse(mouse::Event::ButtonPressed(mouse::Button::Left)),
        Event::Mouse(mouse::Event::CursorMoved {
            position: Point::new(100.0, 33.0),
        }),
    ]);

    let messages: Vec<_> = ui.into_messages().collect();
    assert_eq!(messages.len(), 1);
    assert!(matches!(messages[0], Message::DragWindow));
}

#[cfg(windows)]
#[test]
fn background_double_click_maximizes_once_across_toolbar_layouts() {
    let (mut app, _) = crate::app::App::boot(crate::app::Options::default());

    for maximized in [false, true] {
        app.window_maximized = maximized;
        for width in [560.0, 1360.0] {
            let edge = theme::edge(width);
            let height = theme::chrome_height(width);
            let mut points = vec![
                ("top center", Point::new(width / 2.0, edge / 2.0)),
                ("top left", Point::new(edge * 2.0, edge / 2.0)),
                ("top right", Point::new(width - edge * 2.0, edge / 2.0)),
                ("left outside", Point::new(edge / 2.0, edge + height / 2.0)),
                (
                    "right outside",
                    Point::new(width - edge / 2.0, edge + height / 2.0),
                ),
                (
                    "capsule padding",
                    Point::new(
                        edge + CAPSULE_PADDING_X / 2.0,
                        edge + CAPSULE_PADDING_Y / 2.0,
                    ),
                ),
            ];
            if width < FULL_WIDTH {
                let read_width = compact_capsule_width(&app, width);
                points.push((
                    "capsule gap",
                    Point::new(edge + read_width + COMPACT_GAP / 2.0, edge + height / 2.0),
                ));
            } else {
                points.extend([
                    ("file capsule gap", Point::new(400.0, edge + height / 2.0)),
                    ("action capsule gap", Point::new(980.0, edge + height / 2.0)),
                ]);
            }

            for (label, point) in points {
                let mut ui = iced_test::Simulator::with_size(
                    iced::Settings::default(),
                    Size::new(width, 94.0),
                    view(&app, width),
                );
                ui.point_at(point);
                ui.simulate(iced_test::simulator::click());
                ui.simulate(iced_test::simulator::click());

                let messages: Vec<_> = ui.into_messages().collect();
                let maximizations = messages
                    .iter()
                    .filter(|message| {
                        matches!(message, Message::WindowAction(WindowAction::Maximize))
                    })
                    .count();
                assert_eq!(
                    maximizations, 1,
                    "{label}: width={width}, maximized={maximized}, messages={messages:?}"
                );
                assert!(
                    !messages
                        .iter()
                        .any(|message| matches!(message, Message::DragWindow)),
                    "{label}: double click started a drag: {messages:?}"
                );
            }
        }
    }
}

#[cfg(windows)]
#[test]
fn background_double_click_keeps_controls_and_overlays_isolated() {
    let (mut app, _) = crate::app::App::boot(crate::app::Options::default());
    let controls: Vec<(&str, Element<'_, Message>)> = vec![
        (
            "button",
            button(text(""))
                .width(120)
                .height(30)
                .padding(0)
                .on_press(Message::ZoomReset)
                .into(),
        ),
        (
            "slider",
            slider(MIN_ZOOM..=MAX_ZOOM, 1.0_f32, Message::ZoomTo)
                .width(120)
                .height(30)
                .into(),
        ),
        (
            "text input",
            iced::widget::text_input("", "")
                .width(120)
                .on_input(|_| Message::ZoomReset)
                .into(),
        ),
        (
            "disabled button",
            block_window_drag(
                button(text(""))
                    .width(120)
                    .height(30)
                    .padding(0)
                    .on_press_maybe(None),
            ),
        ),
        (
            "disabled text input",
            block_window_drag(
                iced::widget::text_input("", "")
                    .width(120)
                    .on_input_maybe(Option::<fn(String) -> Message>::None),
            ),
        ),
    ];

    for (label, control) in controls {
        let mut ui = iced_test::Simulator::with_size(
            iced::Settings::default(),
            Size::new(200.0, 50.0),
            capsule(control, 200.0, 50.0, Palette::DARK),
        );
        ui.point_at(Point::new(70.0, 25.0));
        ui.simulate(iced_test::simulator::click());
        ui.simulate(iced_test::simulator::click());

        let messages: Vec<_> = ui.into_messages().collect();
        assert!(
            !messages.iter().any(|message| {
                matches!(
                    message,
                    Message::DragWindow | Message::WindowAction(WindowAction::Maximize)
                )
            }),
            "{label}: background gesture leaked from a control: {messages:?}"
        );
    }

    // Disabled toolbar buttons (e.g. Undo when stack is empty, Annotate in Organizer)
    // must also absorb rapid double-clicks without maximizing the window.
    {
        let disabled_undo = tool(&app, ToolbarControl::Undo, Icon::Undo, "Undo", None, false);
        let mut ui = iced_test::Simulator::with_size(
            iced::Settings::default(),
            Size::new(200.0, 50.0),
            capsule(disabled_undo, 200.0, 50.0, Palette::DARK),
        );
        ui.point_at(Point::new(CAPSULE_PADDING_X + theme::CONTROL * 0.5, 25.0));
        ui.simulate(iced_test::simulator::click());
        ui.simulate(iced_test::simulator::click());
        let messages: Vec<_> = ui.into_messages().collect();
        assert!(
            !messages.iter().any(|message| {
                matches!(
                    message,
                    Message::DragWindow | Message::WindowAction(WindowAction::Maximize)
                )
            }),
            "disabled toolbar tool leaked maximize/drag: {messages:?}"
        );
    }

    app.dialog = Some(crate::ui::dialog::State::new(
        crate::ui::dialog::Kind::Settings,
    ));
    app.dialog_motion = crate::motion::Tween::new(1.0);
    let size = Size::new(1360.0, 870.0);
    let mut ui = iced_test::Simulator::with_size(
        iced::Settings::default(),
        size,
        crate::ui::view_at(&app, size),
    );
    ui.point_at(Point::new(size.width / 2.0, theme::edge(size.width) / 2.0));
    ui.simulate(iced_test::simulator::click());
    ui.simulate(iced_test::simulator::click());
    let messages: Vec<_> = ui.into_messages().collect();
    assert!(
        !messages.iter().any(|message| {
            matches!(
                message,
                Message::DragWindow | Message::WindowAction(WindowAction::Maximize)
            )
        }),
        "modal backdrop did not isolate the toolbar: {messages:?}"
    );
}

#[cfg(windows)]
#[test]
fn background_gestures_stop_at_the_toolbar_lower_edge() {
    let (app, _) = crate::app::App::boot(crate::app::Options::default());

    for width in [560.0, 1360.0] {
        let mut ui = iced_test::Simulator::with_size(
            iced::Settings::default(),
            Size::new(width, 120.0),
            view(&app, width),
        );
        ui.point_at(Point::new(
            width / 2.0,
            theme::edge(width) + theme::chrome_height(width) + 2.0,
        ));
        ui.simulate(iced_test::simulator::click());
        ui.simulate(iced_test::simulator::click());
        assert!(ui.into_messages().next().is_none());
    }
}

#[cfg(windows)]
#[test]
fn immersive_top_edge_does_not_own_window_gestures() {
    let (mut app, _) = crate::app::App::boot(crate::app::Options::default());
    app.immersive = true;
    let size = Size::new(1360.0, 870.0);
    let mut ui = iced_test::Simulator::with_size(
        iced::Settings::default(),
        size,
        crate::ui::view_at(&app, size),
    );
    ui.point_at(Point::new(size.width / 2.0, theme::edge(size.width) / 2.0));
    ui.simulate(iced_test::simulator::click());
    ui.simulate(iced_test::simulator::click());
    assert!(ui.into_messages().next().is_none());
}

#[test]
fn zoom_slider_drag_emits_continuous_values() {
    let zoom_slider: Element<'_, Message> = slider(MIN_ZOOM..=MAX_ZOOM, 1.0_f32, Message::ZoomTo)
        .step(0.01_f32)
        .width(SLIDER_WIDTH)
        .height(24)
        .style(|_: &iced::Theme, status| slider_style(Palette::DARK, status))
        .into();
    let mut ui = iced_test::Simulator::with_size(
        iced::Settings::default(),
        Size::new(SLIDER_WIDTH, 24.0),
        zoom_slider,
    );
    let press = Event::Mouse(mouse::Event::ButtonPressed(mouse::Button::Left));

    ui.point_at(Point::new(10.0, 12.0));
    ui.simulate([press]);
    ui.point_at(Point::new(50.0, 12.0));
    ui.simulate([Event::Mouse(mouse::Event::CursorMoved {
        position: Point::new(50.0, 12.0),
    })]);

    let zooms: Vec<_> = ui
        .into_messages()
        .filter_map(|message| match message {
            Message::ZoomTo(zoom) => Some(zoom),
            _ => None,
        })
        .collect();
    assert!(zooms.len() >= 2);
    assert!(zooms.windows(2).any(|pair| pair[0] != pair[1]));
    assert!(
        zooms
            .iter()
            .any(|zoom| !crate::ui::viewer::ZOOM_STEPS.contains(zoom))
    );
}

#[test]
fn zoom_readout_wheel_matches_the_page_and_command_click_resets() {
    let expected =
        crate::ui::viewer::wheel_zoom_factor(mouse::ScrollDelta::Lines { x: 0.0, y: 1.0 });
    let readout: Element<'_, Message> = mouse_area(
        button(text("125%"))
            .on_press(Message::ZoomReset)
            .width(SLIDER_LABEL_WIDTH)
            .height(24),
    )
    .on_scroll(|delta| Message::ZoomBy(crate::ui::viewer::wheel_zoom_factor(delta)))
    .into();
    let mut ui = iced_test::Simulator::with_size(
        iced::Settings::default(),
        Size::new(SLIDER_LABEL_WIDTH, 24.0),
        readout,
    );
    ui.point_at(Point::new(SLIDER_LABEL_WIDTH / 2.0, 12.0));
    ui.simulate([Event::Mouse(mouse::Event::WheelScrolled {
        delta: mouse::ScrollDelta::Lines { x: 0.0, y: 1.0 },
    })]);
    let messages: Vec<_> = ui.into_messages().collect();
    assert!(
        messages
            .iter()
            .any(|message| matches!(message, Message::ZoomBy(factor) if (*factor - expected).abs() < 1e-5)),
        "{messages:?}"
    );

    let zoom_slider: Element<'_, Message> = mouse_area(
        slider(MIN_ZOOM..=MAX_ZOOM, 1.25_f32, Message::ZoomTo)
            .step(0.01_f32)
            .default(1.0_f32)
            .width(SLIDER_WIDTH)
            .height(24),
    )
    .on_scroll(|delta| Message::ZoomBy(crate::ui::viewer::wheel_zoom_factor(delta)))
    .into();
    let mut ui = iced_test::Simulator::with_size(
        iced::Settings::default(),
        Size::new(SLIDER_WIDTH, 24.0),
        zoom_slider,
    );
    ui.point_at(Point::new(SLIDER_WIDTH / 2.0, 12.0));
    ui.simulate([Event::Mouse(mouse::Event::WheelScrolled {
        delta: mouse::ScrollDelta::Lines { x: 0.0, y: -1.0 },
    })]);
    let zoom_out =
        crate::ui::viewer::wheel_zoom_factor(mouse::ScrollDelta::Lines { x: 0.0, y: -1.0 });
    let messages: Vec<_> = ui.into_messages().collect();
    assert!(
        messages
            .iter()
            .any(|message| matches!(message, Message::ZoomBy(factor) if (*factor - zoom_out).abs() < 1e-5)),
        "{messages:?}"
    );
    assert!(
        messages
            .iter()
            .all(|message| !matches!(message, Message::ZoomTo(_)))
    );

    let zoom_slider: Element<'_, Message> = slider(MIN_ZOOM..=MAX_ZOOM, 1.25_f32, Message::ZoomTo)
        .step(0.01_f32)
        .default(1.0_f32)
        .width(SLIDER_WIDTH)
        .height(24)
        .into();
    let mut ui = iced_test::Simulator::with_size(
        iced::Settings::default(),
        Size::new(SLIDER_WIDTH, 24.0),
        zoom_slider,
    );
    ui.point_at(Point::new(SLIDER_WIDTH / 2.0, 12.0));
    ui.simulate([
        Event::Keyboard(iced::keyboard::Event::ModifiersChanged(
            iced::keyboard::Modifiers::COMMAND,
        )),
        Event::Mouse(mouse::Event::ButtonPressed(mouse::Button::Left)),
    ]);
    let messages: Vec<_> = ui.into_messages().collect();
    assert!(
        messages
            .iter()
            .any(|message| matches!(message, Message::ZoomTo(zoom) if (*zoom - 1.0).abs() < 1e-4)),
        "{messages:?}"
    );
}

#[test]
fn full_capsules_fit_at_the_breakpoint() {
    let read_width =
        (FULL_WIDTH - theme::edge(FULL_WIDTH) * 2.0 - FILE_WIDTH - ACTION_WIDTH - 24.0)
            .clamp(480.0, READ_WIDTH);

    assert!(read_width >= 480.0);
    assert!(read_width <= READ_WIDTH);
}

#[test]
fn compact_toolbar_keeps_its_capsule_bounded() {
    let (app, _) = crate::app::App::boot(crate::app::Options::default());

    for width in [560.0, 850.0, 1100.0, 1279.0] {
        let read_width = compact_capsule_width(&app, width);
        let total = theme::edge(width) * 2.0 + read_width + COMPACT_GAP + WINDOW_WIDTH;

        assert!(read_width > 0.0);
        assert!(read_width <= READ_WIDTH);
        assert!(total <= width, "{total} > {width}");
    }

    let content_width = read_tools_content_width(&app, true, true) + CAPSULE_PADDING_X * 2.0;
    assert_eq!(compact_capsule_width(&app, 1279.0), content_width);
    assert_eq!(
        compact_capsule_width(&app, 560.0),
        compact_read_width(560.0)
    );
}

#[test]
fn window_controls_remain_clickable_across_toolbar_layouts() {
    let (mut app, _) = crate::app::App::boot(crate::app::Options {
        chrome: Some(ChromeStyle::Windows),
        ..crate::app::Options::default()
    });

    for palette in [Palette::DARK, Palette::LIGHT] {
        app.palette = palette;
        for mode in [ViewMode::Reader, ViewMode::Organizer] {
            app.tab.view_mode = mode;
            for maximized in [false, true] {
                app.window_maximized = maximized;
                for width in [
                    560.0, 850.0, 1100.0, 1279.0, 1280.0, 1360.0, 1559.0, 1560.0, 1715.0,
                ] {
                    let mut ui = iced_test::Simulator::with_size(
                        iced::Settings::default(),
                        Size::new(width, 94.0),
                        view(&app, width),
                    );
                    let right = width - theme::edge(width) - CAPSULE_PADDING_X;
                    let y = theme::edge(width) + theme::chrome_height(width) / 2.0;
                    for index in (0..3).rev() {
                        ui.point_at(Point::new(
                            right - TOOL_SIZE / 2.0 - index as f32 * (TOOL_SIZE + TOOL_GAP),
                            y,
                        ));
                        ui.simulate(iced_test::simulator::click());
                    }
                    let actions: Vec<_> = ui
                        .into_messages()
                        .filter_map(|message| {
                            if let Message::WindowAction(action) = message {
                                Some(action)
                            } else {
                                None
                            }
                        })
                        .collect();
                    assert!(
                        matches!(
                            actions.as_slice(),
                            [
                                WindowAction::Minimize,
                                WindowAction::Maximize,
                                WindowAction::Close
                            ]
                        ),
                        "window controls clipped: width={width}, mode={mode:?}, maximized={maximized}, dark={}, actions={actions:?}",
                        palette.is_dark
                    );
                }
            }
        }
    }
}

#[test]
fn macos_chrome_renders_preview_header_and_full_height_sidebar_layout() {
    use std::path::PathBuf;
    use std::sync::Arc;
    use std::time::Instant;

    let window = Size::new(1360.0, 870.0);
    let (mut app, _) = crate::app::App::boot(crate::app::Options {
        chrome: Some(ChromeStyle::MacOs),
        ..crate::app::Options::default()
    });
    assert_eq!(app.chrome_style, ChromeStyle::MacOs);
    assert_eq!(app.palette.chrome, ChromeStyle::MacOs);

    let doc = Arc::new(crate::engine::DocInfo {
        id: 1,
        path: PathBuf::from("preview-sample.pdf"),
        title: String::new(),
        pages: vec![
            crate::engine::PageSize {
                width: 612.0,
                height: 792.0,
            };
            5
        ],
        outline: Vec::new(),
    });
    app.tab.order.reset(5);
    app.tab.viewer_order.reset(5);
    app.sidebar.set_document(&doc);
    app.tab.viewer.set_document(doc);

    let mut ui = iced_test::Simulator::with_size(
        iced::Settings {
            default_font: crate::ui::font(),
            ..iced::Settings::default()
        },
        window,
        app.view(),
    );
    ui.simulate([Event::Window(iced::window::Event::RedrawRequested(
        Instant::now(),
    ))]);
    assert!(ui.find("preview-sample.pdf").is_ok());
    assert!(ui.find("第 1 / 5 页").is_ok());

    #[cfg(not(target_os = "macos"))]
    {
        ui.click("preview-sample.pdf").unwrap();
    }

    let messages: Vec<Message> = ui.into_messages().collect();
    #[cfg(not(target_os = "macos"))]
    assert!(
        messages.iter().any(|m| matches!(m, Message::ToggleMore)),
        "clicking document title in non-macOS mac-chrome mode should open File menu: {messages:?}"
    );

    let sizes: Vec<Size> = messages
        .into_iter()
        .filter_map(|message| match message {
            Message::Viewer(crate::ui::viewer::Interaction::Resized(size)) => Some(size),
            _ => None,
        })
        .collect();
    assert_eq!(
        sizes,
        [crate::ui::page_view_size_for(
            ChromeStyle::MacOs,
            window,
            app.motion.sidebar.value,
            app.sidebar.width,
        )]
    );
}

#[test]
fn toolbar_probe_writes_layout_snapshots() {
    if std::env::var_os("FOLIO_TOOLBAR_PROBE").is_none() {
        return;
    }

    let (mut app, _) = crate::app::App::boot(crate::app::Options::default());
    let directory = std::path::Path::new("target/toolbar-probe");
    std::fs::create_dir_all(directory).unwrap();

    for maximized in [false, true] {
        app.window_maximized = maximized;
        for width in [
            560.0, 850.0, 1100.0, 1279.0, 1280.0, 1360.0, 1559.0, 1560.0, 1715.0,
        ] {
            let mut ui = iced_test::Simulator::with_size(
                iced::Settings::default(),
                Size::new(width, 94.0),
                view(&app, width),
            );
            let snapshot = ui.snapshot(&app.theme()).unwrap();
            snapshot
                .matches_image(directory.join(format!("{width}-{maximized}.png")))
                .unwrap();
        }
    }
}
