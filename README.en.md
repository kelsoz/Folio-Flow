<img src="assets/icon/folio-macos.svg" width="88" height="88" alt="Folio Flow">

# Folio Flow

[简体中文](README.md) · **English**

**Read with focus. Organize with flow.**

Folio Flow is a Rust-powered PDF reader and page editor for Windows and macOS. Built on [the original Folio](https://github.com/Dethon/folio), it **completely redesigns the UI and interaction experience**: floating toolbars, page navigation, a page organizer, light and dark themes, dialogs, and drag-and-drop feedback.

A lightweight interface, direct controls, and carefully tuned motion. Open a document, settle into reading, arrange its pages, and export what you need—all in one considered workspace.

## Watch the demo

**Quiet by design. Beautiful in detail. Swift in motion.** See how Folio Flow brings reading, page organization, and responsive interactions into one fluid workspace.

[![Watch the Folio Flow demo on Bilibili](docs/images/demo-video-cover.png)](https://www.bilibili.com/video/BV13N1Jz6EfG/)

[▶ Watch the full demo on Bilibili](https://www.bilibili.com/video/BV13N1Jz6EfG/) · Chinese narration

## A new interface, designed for focus

- **Two themes, fully considered.** The light theme combines glass-like edges with soft shadows. The dark theme balances deep space gray surfaces, panels, and highlights, keeping the document at the center of attention.
- **Floating tools within reach.** File, reading, and page-editing controls have distinct groups, consistent icons, rounded corners, and clear state feedback.
- **Carefully tuned interaction animations.** Neighboring pages make room as you drag; insertion previews follow the pointer; edges scroll automatically. Panels and dialogs share a consistent transition rhythm, making every movement and drop position clear.
- **Reading and organizing, connected.** Switch between thumbnail navigation and the page overview. Reorder, rotate, delete, undo, and redo—or drop an image or another PDF exactly where it belongs.
- **A Chinese-language app with flexible output.** Export Markdown, JPG, or PNG, and rewrite or rasterize PDFs through consistent dialogs. This English README documents the app; the application UI is currently Chinese.

### Light theme · Clear, airy, focused

![Folio Flow light reader with floating toolbars, page thumbnails, and a PDF reading canvas](docs/images/ui-light-reader.png)

### Dark theme · Clarity in deep space gray

![Folio Flow dark reader with layered gray surfaces, soft shadows, and clear control states](docs/images/ui-dark-reader.png)

### macOS desktop · Pill toolbars and floating sidebar

![Folio Flow on macOS with native window controls, floating inset sidebar, and pill toolbars](docs/images/ui-macos-reader.png)

### Page organizer · See the whole document

![Folio Flow dark page organizer with thumbnail grid, page selection, and editing toolbar](docs/images/ui-dark-organizer.png)

Screenshots show the running application. Sample document content and trademarks belong to their respective owners.

## Features

- **Reading and navigation:** Continuous scrolling, 10%–800% zoom, fit width or page, outline and thumbnail navigation, document links, and web and email links. F5 starts a fullscreen presentation from page one; Shift+F5 starts from the current reader page or focused organizer page; Esc restores the prior window and reading layout. Tab is ignored during presentation.
- **Windows controls:** Drag the window from top background areas, or double-click those areas to maximize and restore. Buttons and inputs keep their own interactions, normal-window edges still resize, and the maximize icon follows actual system state.
- **Search and selection:** Search as you type with highlighted matches, ignoring case and accents and handling phrases across lines and hyphenated words. Drag to select, double-click for a word, triple-click for a line, or copy all text.
- **Page editing:** Reorder, rotate, delete, and insert pages with undo/redo. Reordering reuses thumbnails, rotation refreshes changed pages, and deletion retains surviving caches.
- **Drop to insert:** Drop an image or PDF into the sidebar or organizer at the pointer position. PDFs insert all pages; one file is accepted per drop. Preview the position while hovering, commit on release.
- **Image handling:** PNG, JPG, WebP, BMP, GIF, and TIFF. Images open in single-page view with the sidebar collapsed. Pages use the image resolution when available (72 DPI fallback), respect EXIF orientation, and flatten transparency to white. GIF/TIFF use the first image; import adds no extra lossy JPEG recompression.
- **Export:** Markdown, JPG, and PNG. **72 DPI is 1×**, with 1×, 1.5×, 2×, and 3× options and a pixel-size preview. Images are exported individually into a new folder using the current page order and rotations.
- **Compression:** Lossless rewriting or image-only PDFs. Raster mode offers 72/144/216 DPI and JPEG quality options, estimates size from sampled pages, and saves a copy. It preserves page appearance while removing text layers, links, bookmarks, and form data.
- **Save and print:** Save, save as, and prompts for unsaved changes; failed saves retain edits. Windows printing supports page ranges, includes current edits, and draws text and vector artwork directly through PDFium.

Markdown export handles headings, paragraphs, lists, emphasis, code, and ruled tables, removing recurring headers, footers, and page numbers. It also works from the command line:

```powershell
& '.\Folio Flow.exe' --export-markdown in.pdf out.md
& '.\Folio Flow.exe' --help
```

A dot before the filename indicates unsaved changes. Moving or deleting an imported source does not break redo. Dropping an image or PDF onto the reading canvas opens it as another document, prompting about unsaved changes first.

## Download and run

Visit [GitHub Releases](https://github.com/kelsoz/Folio-Flow/releases/latest) and download the latest package for your platform (`Folio-Flow-…-Windows-x64.zip` or `Folio-Flow-…-macOS-Universal.zip`). Every push to `master` publishes a new release after cloud checks pass. Release assets are not subject to the 30-day Actions artifact retention period.

- **Windows**: Extract the package and run **`Folio Flow.exe`**. Keep `pdfium.dll` and the license files beside it. The cloud workflow publishes a Windows x64 portable package and SHA-256 checksum; it does not generate an installer.
- **macOS (Universal: Apple Silicon + Intel)**: Extract the archive and drag **`Folio Flow.app`** into `/Applications`. Because the build is ad-hoc signed (not notarized), run `xattr -cr "/Applications/Folio Flow.app"` once if Gatekeeper blocks the first launch.

If you build an installer, run `Folio Flow-<version>-setup.exe`. It installs for the current user without administrator privileges and supports `/S` for silent installation. It adds Start menu and PDF “Open with” entries without changing the default reader. Uninstall through Windows Settings. The app is unsigned and may trigger a SmartScreen warning.

## Shortcuts

| Action | Shortcut |
|---|---|
| Open | Ctrl+O |
| Save / Save as | Ctrl+S / Ctrl+Shift+S |
| Undo / Redo | Ctrl+Z / Ctrl+Y or Ctrl+Shift+Z |
| Rotate left / right | Ctrl+Shift+R / Ctrl+R |
| Delete selected pages (organizer) | Delete |
| Print | Ctrl+P |
| Open export dialog | Ctrl+E |
| Find | Ctrl+F |
| Next / previous match | Enter / Shift+Enter, F3 / Shift+F3, or Ctrl+G / Ctrl+Shift+G |
| Close search bar | Esc |
| Copy / Select all / Clear selection | Ctrl+C / Ctrl+A / Esc |
| Zoom in / out / actual size | Ctrl++ / Ctrl+− / Ctrl+0; Ctrl+wheel to zoom |
| Reader: fit width / page | Ctrl+1 / Ctrl+2 |
| Organizer: return to reader / organizer | Ctrl+1 / Ctrl+2 |
| Toggle sidebar | Ctrl+B |
| Start presentation from first / current page | F5 / Shift+F5 |
| Exit presentation | Esc |
| Immersive mode / restore chrome | Tab (ignored during presentation) |
| Windows top background | Hold to drag; double-click to maximize / restore |
| Scroll | Wheel, arrows, PgUp / PgDn, Space, Home / End |

## Build locally

`rust-toolchain.toml` specifies the Rust version. On Windows, use PowerShell 7:

```powershell
pwsh -File scripts/fetch-pdfium.ps1
cargo fmt --check
cargo test --locked -- --test-threads=1
cargo clippy --locked --all-targets -- -D warnings
pwsh -File scripts/build-windows.ps1
& '.\dist\Folio Flow\Folio Flow.exe'
```

The script builds Release, copies PDFium and licenses, and checks Markdown export with paths containing spaces. It also verifies that literal and canonical-alias destinations cannot overwrite the source PDF and that the source hash stays unchanged. Output is always `dist/Folio Flow/`; the internal Cargo target remains `folio`. PDFium is loaded at runtime and is not committed with the source.

Pushes to `master` trigger cloud checks, compilation, and Release publication. Manual runs are also supported. Tags use `v<package-version>-build.<run-number>.<attempt-number>` to preserve release history. Failed builds do not publish a public release.

Linux / WSL development and cross-compilation:

```sh
./scripts/fetch-pdfium.sh
cargo run --release -- path/to/file.pdf
cargo test
./scripts/package-windows.sh
```

Cross-packaging requires [cargo-xwin](https://github.com/rust-cross/cargo-xwin) and [NSIS](https://nsis.sourceforge.io), producing both a portable package and an installer. The installer is defined in `installer/folio.nsi`; set `PUBLISHER` to specify its publisher. After editing `assets/icon/folio.svg`, run `cargo run --example make-icon` to regenerate icons and installer artwork.

Further reference: [user guide (Chinese)](docs/USAGE.zh-CN.md), [development notes (Chinese)](docs/DEVELOPMENT.md), and the [2026-11-29 refactor report](docs/REFACTOR_REPORT.md).

## Rendering and interaction architecture

Rendering uses [PDFium](https://pdfium.googlesource.com/pdfium/), the engine used in Chrome; the interface is powered by [Iced](https://iced.rs).

- One worker owns PDFium and schedules work for the current viewport. Stale requests are replaced, and completed results are received in batches per frame.
- Viewport-based tile rendering and virtualized page stacks, outlines, thumbnails, and organizer grids avoid building the entire document UI at once.
- Tiles, text layers, and thumbnails are cached. Document recycling, search, export, and printing preserve current unsaved edits.
- A shared conditional animation-frame subscription stops once motion settles. Search reuses extracted text; links reuse text-layer data.
- Windows defaults to Direct3D 12; `WGPU_BACKEND` overrides the backend. Drivers and hardware affect startup, memory, and frame behavior.

Historical benchmarks are available in [the upstream project](https://github.com/Dethon/folio); they do not describe current Folio Flow performance. Diagnostic entry points remain available (environment-variable syntax varies by shell):

```sh
FOLIO_TRACE=trace.txt folio book.pdf --screenshot shot.png
FOLIO_TRACE=trace.txt folio book.pdf --scroll-test 1500
folio --bench book.pdf
```

`FOLIO_TRACE` records startup timing; `FOLIO_TRACE_LOG=1` adds windowing and graphics library logs, with additional measurement overhead.

## Source map

| Path | Responsibility |
|---|---|
| `src/main.rs`, `src/app.rs` | Command line, application state, messages, and updates |
| `src/app/presentation.rs`, `navigation.rs`, `file_dialog.rs`, `native_window.rs` | Presentation sessions, navigation targets, file workflows, and native window handling |
| `src/graphics.rs`, `src/trace.rs`, `src/bench.rs` | Graphics backend, diagnostics, and benchmarks |
| `src/engine/` | PDFium worker, text, links, Markdown, tables, images, and printing |
| `src/motion.rs` | Springs, tweens, and shared motion state |
| `src/ui/viewer.rs`, `sidebar.rs`, `organizer.rs` | Reading, navigation, and page organization |
| `src/ui/order.rs` | Stable page identities and edit history |
| `src/ui/chrome.rs`, `dialog.rs`, `theme.rs`, `icon.rs` | Toolbars, dialogs, themes, and icons |
| `src/web.rs` | Opening web and email links |
| `scripts/`, `installer/` | Builds, packaging, and installer |

## Current limitations

- Password-protected PDFs, annotation editing, and form filling are unsupported. Existing annotations can be displayed.
- Page-import rebuilding has limited preservation of signatures, forms, attachments, named destinations, and physical bookmark structures in complex PDFs. Rasterized PDFs preserve appearance only.
- Link navigation has no back history and does not follow links into other files. Recognition of plain-text URLs split across lines has limits.
- Search has no whole-word or regular-expression options, does not match across pages, and counts up to 20,000 results.
- Markdown table recognition requires drawn rules. Merged cells are flattened, tables spanning pages are exported separately, and images are not extracted. Scanned pages are not automatically OCRed.
- Printing outside Windows uses `lp`. The app and installer are unsigned.
- Real system drag-and-drop feel, DPI transitions, and current GUI performance still need on-device verification.

## License and credits

Based on [Folio](https://github.com/Dethon/folio), retaining the original attribution and [MIT license](LICENSE).

Thanks to PDFium (BSD-3-Clause / Apache-2.0), [bblanchon/pdfium-binaries](https://github.com/bblanchon/pdfium-binaries), [pdfium-render](https://github.com/ajrcarey/pdfium-render), Iced (MIT), and [Lucide](https://lucide.dev) icons (ISC).

## 0.4.3 update

- Adds an instant Chinese / English UI language switch in Settings (persisted across sessions), covering tooltips, sidebar, dialogs, toasts, file dialogs, and CLI help.
- Fixes the taskbar-sized bottom gap on Windows when entering fullscreen presentation (`F5` / `Shift+F5`) from a maximized window (forward-compatible with upstream `rust-windowing/winit#4756`).

See the [0.4.3 release notes](docs/releases/0.4.3.md).

## 0.4.2 update

- Major internal architecture refactor extracting presentation, native window, file dialog, navigation, instance handoff, and organizer modules, consolidating input dispatch, async job ownership, and atomic file publication, and preparing geometry/overlay foundations for future annotations.
- Adds fullscreen presentation (`F5` / `Shift+F5`) with exact-scale adjacent-slide background prefetching for crisp slide transitions.
- Adds drag-to-resize sidebar width (double-click to reset, persisted), Windows system wheel speed in main views, whole-page / spread Up/Down stepping in Reader, a DPI-aware grabbing hand cursor for middle-button pan on Windows, and window reuse when reopening an already-open PDF.
- Double-click draggable top background on Windows to maximize/restore, plus fixes for failed document switching and source-PDF export protection.

See the [0.4.2 release notes](docs/releases/0.4.2.md).

## 0.4.1 update

- Unified settings, about, export, compression and unsaved-change dialogs with concise copy and live pixel dimensions.
- The original file toolbar keeps its width, truncated filename, page field, undo and redo. Its folder button now opens the file menu; the middle ellipsis menu is removed.
- Settings includes appearance, reading-position memory, record clearing, Windows default-PDF setup and About. Update checking opens the release page.
- Remembers the page, position within the page, zoom and single/two-page layout in local user configuration without modifying PDFs.

See the [0.4.1 release notes](docs/releases/0.4.1.md).

## 0.4.0 update

- Hold the middle mouse button to pan in single-page and two-page reading. Content follows the pointer; release or loss of window focus ends the gesture.
- Available at any zoom level, limited independently to each axis with scrollable content and clamped to document boundaries.
- Panning takes over scroll/view animations, shows a grabbing cursor, and does not select text or activate links.

See the [0.4.0 release notes](docs/releases/0.4.0.md).

## 0.3.9 update

See the [0.3.9 release notes](docs/releases/0.3.9.md) for the complete update.

- Clicking a sidebar page thumbnail in single-page or two-page reading scrolls to it over a fixed 420 ms, regardless of distance. A new click retargets from the displayed position; wheel, scrollbar, zoom, and text selection take over immediately. Organizer thumbnail clicks retain the existing return-to-reading matched-page transition.
- Matched-page transitions between single-page, two-page, and organizer views: pages move and resize over approximately 460 ms. Interrupted switches continue from the displayed geometry; direct scrolling takes over immediately.
- New two-page reading button between single-page and organizer: pair pages 1–2, 3–4, with an odd final page centered. Switching layouts fits the width unless fit-page is selected.
- Tab toggles immersive mode, hiding toolbars, sidebar, and search UI while filling the window with content. Press Tab again to restore; a bottom toast explains each transition. Dialogs keep normal Tab navigation.
- Consistent icon hover feedback, including selected and disabled controls; the center toolbar adapts to the extra button.
- Remember the selected light/dark theme across launches; `--light` overrides startup.
- Unified smooth wheel scrolling and damped boundary rebound in single-page, two-page, organizer, and both sidebar tabs. Scrollbar dragging and page navigation remain direct.
- Inspired by [Apple WWDC18 Designing Fluid Interfaces](https://developer.apple.com/videos/play/wwdc2018/803/). Project tuning: critical damping, angular frequency 12 rad/s, boundary velocity capped at 2800 px/s; these are not Apple scroll-view constants.
