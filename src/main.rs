// Release builds are a GUI application on Windows: no console window.
#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]

mod annotation;
mod app;
mod bench;
mod engine;
mod formats;
mod graphics;
mod i18n;
mod instance;
mod motion;
mod preferences;
mod reading;
mod trace;
mod ui;
mod web;

use std::path::PathBuf;
use std::sync::mpsc;

use engine::{Engine, Event};
use i18n::Language;

const USAGE_ZH: &str = r#"Folio Flow — 快速 PDF 阅读与页面编辑工具

用法：
  "Folio Flow.exe" [文件]                              打开阅读器
  "Folio Flow.exe" --export-markdown <输入.pdf> <输出.md> 无窗口导出 Markdown

选项：
  --light                使用亮色模式启动
  --page <N>             打开第 N 页
  --zoom <百分比>        指定初始缩放比例
  --sidebar <模式>       outline（书签）、pages（页面）或 hidden（隐藏）
  --print                加载文件后打开打印对话框
  -h, --help             显示帮助
"#;

const USAGE_EN: &str = r#"Folio Flow — Fast PDF reader and page editor

Usage:
  "Folio Flow.exe" [file]                                Open the reader
  "Folio Flow.exe" --export-markdown <in.pdf> <out.md>   Export Markdown headlessly

Options:
  --light                Start in light mode
  --page <N>             Open at page N
  --zoom <percent>       Set initial zoom percentage
  --sidebar <mode>       outline, pages, or hidden
  --print                Open the print dialog after loading
  -h, --help             Show this help
"#;

#[cfg(windows)]
const BIN_NAME: &str = "Folio Flow.exe";
#[cfg(not(windows))]
const BIN_NAME: &str = "Folio Flow";

fn usage() -> String {
    match preferences::load_language() {
        Language::Zh => USAGE_ZH.replace("\"Folio Flow.exe\"", &format!("\"{BIN_NAME}\"")),
        Language::En => USAGE_EN.replace("\"Folio Flow.exe\"", &format!("\"{BIN_NAME}\"")),
    }
}

fn main() -> iced::Result {
    let mut args = std::env::args().skip(1).peekable();
    attach_console();
    #[cfg(windows)]
    let report = if args.peek().is_some_and(|a| a == "--diagnose") {
        args.next();
        match trace::start_report() {
            Ok(path) => {
                println!("Folio Flow startup report: {}", path.display());
                Some(path)
            }
            Err(error) => {
                eprintln!("Cannot create startup report: {error}");
                std::process::exit(1);
            }
        }
    } else {
        None
    };
    trace::init();
    app::macos_menu::init_process_name();
    i18n::set_current(preferences::load_language());
    trace::mark("preferences loaded");

    let mut options = app::Options::default();
    #[cfg(windows)]
    if report.is_some() {
        options.new_window = true;
    }

    while let Some(arg) = args.next() {
        match arg.as_str() {
            "-h" | "--help" => {
                print!("{}", usage());
                return Ok(());
            }
            "--export-markdown" => match (args.next(), args.next()) {
                (Some(input), Some(output)) => {
                    std::process::exit(export(input.into(), output.into()));
                }
                _ => {
                    eprint!("{}", usage());
                    std::process::exit(2);
                }
            },
            "--light" => options.light = true,
            "--page" => options.page = args.next().and_then(|value| value.parse().ok()),
            arg if arg.starts_with("--page=") => {
                options.page = arg["--page=".len()..].parse().ok();
            }
            arg if arg.starts_with("-psn_") => {}
            "--zoom" => {
                options.zoom = args
                    .next()
                    .and_then(|value| value.trim_end_matches('%').parse::<f32>().ok())
                    .map(|percent| percent / 100.0);
            }
            "--sidebar" => options.sidebar = args.next(),
            "--print" => options.print = true,
            // Undocumented development aids: start with everything selected;
            // start with a search made; render one frame to a PNG and exit;
            // scroll through the document for a number of frames and exit;
            // time the engine on a document, without a window.
            "--select-all" => options.select_all = true,
            "--organizer" => options.organizer = true,
            "--size" => {
                options.window_size = args.next().and_then(|value| {
                    let (width, height) = value.split_once(['x', 'X'])?;
                    Some(iced::Size::new(width.parse().ok()?, height.parse().ok()?))
                });
            }
            "--find" => options.find = args.next(),
            "--screenshot" => options.screenshot = args.next().map(PathBuf::from),
            "--bench" => match args.next() {
                Some(input) => std::process::exit(bench::run(input.into())),
                None => std::process::exit(2),
            },
            "--scroll-test" => {
                options.scroll_test = args.next().and_then(|value| value.parse().ok());
            }
            "--chrome" => {
                options.chrome = args.next().and_then(|value| match value.as_str() {
                    "win" | "windows" => Some(ui::theme::ChromeStyle::Windows),
                    "mac" | "macos" => Some(ui::theme::ChromeStyle::MacOs),
                    _ => None,
                });
            }
            arg if arg.starts_with("--chrome=") => {
                options.chrome = match &arg["--chrome=".len()..] {
                    "win" | "windows" => Some(ui::theme::ChromeStyle::Windows),
                    "mac" | "macos" => Some(ui::theme::ChromeStyle::MacOs),
                    _ => None,
                };
            }
            "--demo-tabs" => options.demo_tabs = true,
            "--new-window" => options.new_window = true,
            _ => {
                if options.file.is_none() {
                    options.file = Some(PathBuf::from(arg));
                } else {
                    options.extra_files.push(PathBuf::from(arg));
                }
            }
        }
    }

    if options.should_reuse_existing_window()
        && let Some(path) = options.file.as_deref()
    {
        let mut all_paths = vec![path.to_path_buf()];
        all_paths.extend(options.extra_files.iter().cloned());
        if instance::coordinate_startup_handoff(&all_paths, preferences::load_open_in_tabs()) {
            return Ok(());
        }
    }

    let repair_assoc = !cfg!(debug_assertions)
        && !preferences::portable_mode_active()
        && options.screenshot.is_none()
        && options.scroll_test.is_none();

    options.scale_factor = display_scale_factor();

    graphics::select(options.screenshot.is_none());
    trace::mark("graphics ready");
    discover_fonts(repair_assoc);

    #[cfg(windows)]
    let interactive = options.screenshot.is_none() && options.scroll_test.is_none();
    let result = app::run(options);
    #[cfg(windows)]
    if let Some(path) = report {
        trace::finish_report(&path, result.is_ok(), interactive);
    }
    result
}

/// The text renderer reads the name of every installed font the first time
/// anything is laid out, then picks out and loads the ones the interface is
/// set in, all of which holds up the first frame. Have that done on another
/// thread while the main one is starting the graphics device.
fn discover_fonts(repair_assoc: bool) {
    let _ = std::thread::Builder::new()
        .name("fonts".into())
        .spawn(move || {
            #[cfg(target_os = "macos")]
            ui::load_platform_fonts();

            let _ = iced::advanced::graphics::text::font_system();
            trace::mark("fonts discovered");

            ui::warm_fonts();
            trace::mark("fonts loaded");

            if repair_assoc {
                web::repair_pdf_association_if_needed();
            }
        });
}

/// A release build is a GUI program on Windows and starts without a
/// console, so anything printed would vanish. When launched from a terminal,
/// borrow the terminal's console for the command-line modes that print.
fn attach_console() {
    #[cfg(windows)]
    {
        use windows::Win32::System::Console::{ATTACH_PARENT_PROCESS, AttachConsole};

        let prints = std::env::args().skip(1).any(|arg| {
            matches!(
                arg.as_str(),
                "-h" | "--help" | "--export-markdown" | "--bench" | "--diagnose"
            )
        });

        if prints {
            // Fails harmlessly when there is no parent console, or when
            // output is already redirected to a file or pipe.
            unsafe {
                let _ = AttachConsole(ATTACH_PARENT_PROCESS);
            }
        }
    }
}

/// Device pixels per logical pixel on the main display, where a new window
/// usually opens.
fn display_scale_factor() -> Option<f32> {
    #[cfg(windows)]
    {
        use windows::Win32::UI::HiDpi::{
            DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2, GetDpiForSystem,
            SetProcessDpiAwarenessContext,
        };

        // The windowing library asks for the same awareness when it starts;
        // until someone has, Windows reports 96 dpi whatever the display.
        unsafe {
            let _ = SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);

            Some(GetDpiForSystem() as f32 / 96.0)
        }
    }

    #[cfg(not(windows))]
    None
}

/// Converts a document to Markdown without opening a window.
fn export(input: PathBuf, output: PathBuf) -> i32 {
    let (sender, receiver) = mpsc::channel();
    let engine = Engine::spawn(move |event| {
        let _ = sender.send(event);
    });

    engine.open(input, None);

    for event in receiver {
        match event {
            Event::Opened { .. } => {
                engine.export_markdown(output.clone());
            }
            Event::Exported { path, .. } => {
                trace::mark("exported");
                trace::memory("exported");
                println!("{}", path.display());
                return 0;
            }
            Event::PasswordRequired { .. } => {
                eprintln!("error: this document is password-protected");
                return 1;
            }
            Event::OpenFailed { error, .. } | Event::JobFailed { error, .. } => {
                eprintln!("error: {error}");
                return 1;
            }
            _ => {}
        }
    }

    1
}
