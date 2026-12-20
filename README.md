<img src="assets/icon/folio-macos.svg" width="88" height="88" alt="Folio Flow">

# Folio Flow

[简体中文](docs/README.zh-CN.md) · **English** · [🌐 Website](https://kelsoz.github.io/Folio-Flow/)

**Read with focus. Organize with flow.**

Folio Flow is a Rust-powered PDF reader, annotator, and page editor for Windows and macOS. Built on [the original Folio](https://github.com/Dethon/folio), it **completely reimagines the UI, interaction feel, and modular architecture**: multi-tab workflows, a full vector annotation system, floating toolbars, a page organizer, light/dark themes, and spring-driven motion.

A lightweight interface, direct controls, and carefully tuned animations. Open documents, settle into reading, mark up pages, arrange layouts, and export what you need—all in one fluid workspace.

## Watch the demo

**Quiet by design. Beautiful in detail. Swift in motion.** See how Folio Flow brings reading, page organization, and responsive interactions into one fluid workspace.

[![Watch the Folio Flow demo on Bilibili](docs/images/demo-video-cover.png)](https://www.bilibili.com/video/BV13N1Jz6EfG/)

[▶ Watch the full demo on Bilibili](https://www.bilibili.com/video/BV13N1Jz6EfG/) · Chinese narration

## A new interface, designed for focus

- **Light & dark themes × Windows & macOS chrome.** Translucent light surfaces with crisp edges and balanced deep space gray dark surfaces; switch seamlessly between Windows and macOS chrome styles and instant Chinese / English UI languages.
- **Fluid multi-tab workspace.** Inline tab strip with progressive chrome collapse on Windows, floating capsule tab bar on macOS; supports FLIP drag-to-reorder animations, tear-off into standalone windows, one-click **Merge All Windows**, and Chrome-style right-edge title fading (no `...` clutter).
- **Vector annotation suite.** Context-aware floating rail and property popover with freehand pen, highlighter / text highlight, line, arrow, rectangle, ellipse, point/area text, and callout bubbles—sharing a unified undo/redo timeline with page edits and lossless PDF persistence.
- **Tuned interaction motion & native gestures.** Critically damped spring scrolling, macOS native trackpad pinch-to-zoom, 1:1 two-finger page rotation with snap-to-90°, NSScrollView-style rubber-band overscroll, matched-page view transitions, FLIP tab/page reordering, and flash-free edit tile caching.
- **Reading to organizing, connected.** Switch smoothly between single-page, two-page, and organizer grid views; reorder, rotate, delete, insert blank pages, drop images, PDFs, or Word files inline, and export to Markdown, JPG, or PNG.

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

- **Multi-tab & cross-window handoff:** Open multiple documents in tabs within one window. Background tabs load lazily on demand and older dormant tabs automatically trim decoded tile caches to keep memory flat. Supports FLIP drag reordering, tear-off to new windows, one-click **Merge All Windows**, and serialized concurrent multi-file launches from Windows Explorer into a single tabbed window.
- **Vector annotations:** Select, scale, move (including cross-page), freehand pen, highlighter & text highlight, line, arrow, rectangle, ellipse, point/area text, and callout bubbles (with `[tag]` and `[[emphasis]]` badges). Supports `Alt`-drag cloning, temporary `Ctrl`/`Cmd` select mode, visibility toggle, unified undo/redo, and lossless saving into PDFs.
- **Reading, navigation & presentation:** Single-page and two-page continuous scrolling, 10%–800% zoom, fit width or page, middle-button grab panning, in-document links & navigation history, and web/email links. Resizable sidebar with page thumbnails, outline, and a pinned footer bar for page jump, blank-page insertion, and page deletion. Includes `Tab` immersive mode and `F5` / `Shift+F5` fullscreen presentation with exact-scale adjacent-slide prefetching.
- **Fast rendering pipeline:** Single-pass whole-page rendering with in-memory tile slicing and thumbnail downsampling at normal zoom levels—dramatically speeding up massive scanned PDFs (50+ MP pages) while falling back to per-tile rendering at high zoom to bound peak memory.
- **Page organizer & drag-and-drop insertion:** Grid overview with drag reordering, rotation, deletion, blank-page insertion, and undo/redo; drop images, PDFs, or Word files into the sidebar or organizer with live insertion previews.
- **Open Word directly:** `.docx` and legacy `.doc` files convert to PDF automatically when opened, with no manual export. Closing an unedited document leaves the Word file untouched. After an edit, Save writes a new PDF.
- **Direct image viewing:** Opens PNG, JPG, WebP, BMP, GIF, and TIFF directly with EXIF orientation support and no extra lossy JPEG recompression on import.
- **Search & text selection:** Live highlighted search ignoring case and accents across line wraps and hyphens; drag to select, double-click for word, triple-click for line, or copy all.
- **Export, compression, save & print:**
  - **Export:** Markdown (headings, paragraphs, lists, emphasis, code, and ruled tables with header/footer filtering), JPG, and PNG (72 DPI = 1×, 1×–3× options with live pixel dimensions), reflecting current edits.
  - **Compression:** Lossless rewrite or rasterized image-only PDFs (72/144/216 DPI and JPEG quality with sampled size estimation, saved as a copy).
  - **Merge Documents.** Use the Open dialog to select several PDFs at once. Choose **File → Merge Documents…**, check the tabs to include, and arrange their order. The result opens in a new unsaved tab with the current page edits and editable Folio annotations. Save it when ready or discard it on close. The source tabs stay open.
  - **Windows printing.** Preview individual paper sides and choose Size, Poster, Multiple (N-up) or Booklet. Adjust page range and order, paper, orientation, duplex, collation, grayscale, ink saving, markups and bitmap resolution. Save the layout as a PDF without a virtual printer, or export a separate comment summary.
  - **Print presets.** Name reusable settings and optionally make one the default. Each document keeps its own page and booklet sheet ranges. The Windows system dialog remains a separate print path.
  - **Save.** Atomic save, Save As and unsaved-change protection across tabs.

Markdown export also works from the command line:

```powershell
& '.\Folio Flow.exe' --export-markdown in.pdf out.md
& '.\Folio Flow.exe' --help
```

## Install and run

### Windows

**Option 1: Install via Scoop (recommended — easy updates & CLI alias)**

```powershell
scoop bucket add kelsoz https://github.com/kelsoz/scoop-bucket
scoop install kelsoz/folio-flow
```

Update:

```powershell
scoop update folio-flow
```

**Option 2: Portable ZIP**

Download `Folio-Flow-…-Windows-x64.zip` from [GitHub Releases](https://github.com/kelsoz/Folio-Flow/releases/latest), extract it, and run **`Folio Flow.exe`** (keep `pdfium.dll` and license files beside it).

### macOS (Universal: Apple Silicon + Intel)

**Option 1: Install via Homebrew (recommended — easy updates)**

```bash
brew install --cask kelsoz/tap/folio-flow
```

Update:

```bash
brew upgrade --cask folio-flow
```

**Option 2: Direct ZIP download**

Download `Folio-Flow-…-macOS-Universal.zip` from [GitHub Releases](https://github.com/kelsoz/Folio-Flow/releases/latest), extract it, and drag **`Folio Flow.app`** into `/Applications`.

> **macOS Gatekeeper note**: Folio Flow is ad-hoc signed (not notarized with an Apple Developer ID). The Homebrew cask automatically removes the quarantine attribute after installation. If you install from the ZIP or macOS Gatekeeper still blocks the first launch, run:
> ```bash
> xattr -cr "/Applications/Folio Flow.app"
> ```
> or allow it in **System Settings → Privacy & Security**.

<a name="linux-x64"></a>

### Linux x64 (Experimental)

Download `Folio-Flow-…-Linux-x64.tar.gz` from [GitHub Releases](https://github.com/kelsoz/Folio-Flow/releases/latest), extract it, and run `./folio` from that directory (keep `libpdfium.so` beside it). This build has not been tested on a real Linux machine. Some features may be unavailable, and feature parity with Windows and macOS is not guaranteed. Community reports and contributions are welcome.

## Shortcuts

| Action | Shortcut |
|---|---|
| Open / Close current tab or document | `Ctrl+O` / `Ctrl+W` |
| New tab (welcome page) | `Ctrl+T` |
| Next / previous tab | `Ctrl+PageDown` / `Ctrl+PageUp` or `Ctrl+Tab` / `Ctrl+Shift+Tab` (Control on both platforms) |
| Select tab by position | `Ctrl+1` through `Ctrl+8` select in order. `Ctrl+9` selects the last tab. |
| Copy current file path | `Ctrl+Shift+C` on Windows, `Cmd+Option+C` on macOS |
| Save / Save As | `Ctrl+S` / `Ctrl+Shift+S` |
| Undo / Redo | `Ctrl+Z` / `Ctrl+Y` or `Ctrl+Shift+Z` |
| Rotate left / right | `Ctrl+Shift+R` / `Ctrl+R` |
| Delete selected pages (organizer) or selected annotation | `Delete` |
| Find / next / previous match | `Ctrl+F` / `Enter` / `Shift+Enter` (or `F3` / `Shift+F3`) |
| Print / Export | `Ctrl+P` / `Ctrl+E` |
| Copy / Select all / Cancel or dismiss | `Ctrl+C` / `Ctrl+A` / `Esc` |
| Zoom in / out / actual size | `Ctrl++` / `Ctrl+−` / `Ctrl+0`. Hold Ctrl to swap wheel scrolling and zooming. |
| Toggle sidebar | `Ctrl+B` |
| Fullscreen presentation from first / current page | `F5` / `Shift+F5` (`Esc` to exit) |
| Immersive mode / restore chrome | `Tab` (ignored during presentation) |
| Grab pan | Hold middle mouse button (`Space` + drag in annotation mode) |
| Windows top background | Hold to drag; double-click to maximize / restore |

> On macOS, use `Cmd` in place of `Ctrl` unless indicated otherwise. The **Single-page wheel** setting applies to images and one-page PDFs and defaults to scrolling.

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

Linux / WSL development and cross-compilation:

```sh
./scripts/fetch-pdfium.sh
cargo run --release -- path/to/file.pdf
cargo test
./scripts/package-windows.sh
```

Further reference: [user guide (Chinese)](docs/USAGE.zh-CN.md) and [development notes (Chinese)](docs/DEVELOPMENT.md).

## Architecture

Rendering uses [PDFium](https://pdfium.googlesource.com/pdfium/) and the interface is powered by [Iced](https://iced.rs):

- **Modular design**: cleanly separated modules for application state (`src/app/`), PDFium worker pipeline (`src/engine/worker/`), virtualized viewer (`src/ui/viewer/`), platform chrome (`src/ui/chrome/`), unified glass surface & GPU translation primitives (`src/ui/surface.rs`), and declarative vector annotations (`src/annotation/`).
- **Efficient rendering & caching**: viewport-virtualized rendering, single-pass whole-page slicing at normal zoom, lazy background tabs with LRU dormant cache trimming, and conditional animation-frame scheduling that idles at zero redraws.
- **Diagnostics**: built-in `FOLIO_TRACE`, `--screenshot`, `--scroll-test`, and `--bench` profiling hooks.

## Current limitations

- Password-protected PDFs and interactive form filling are not yet supported.
- Page-import rebuilding has limited preservation of digital signatures, attachments, and some named destinations in complex PDFs; rasterized compression preserves appearance only.
- Search does not yet support regular expressions or cross-page matches, and caps at 20,000 matches.
- Markdown table detection relies on drawn rules and does not run automatic OCR on scanned pages.
- Printing on macOS uses the system print panel. Other non-Windows platforms use `lp`. Binaries and installers are currently unsigned.

## Support the author

If Folio Flow makes your daily reading and PDF workflow smoother, feel free to buy me a coffee ☕—your support keeps the polish coming!

<table>
  <tr>
    <td align="center">
      <img src="docs/images/donate-weichat.png" width="200" alt="WeChat Pay QR"><br>
      <sub><b>WeChat Pay</b></sub>
    </td>
    <td align="center">
      <img src="docs/images/donate-alipay.png" width="200" alt="Alipay QR"><br>
      <sub><b>Alipay</b></sub>
    </td>
  </tr>
</table>

## License and credits

Based on [Folio](https://github.com/Dethon/folio), retaining the original attribution and [MIT license](LICENSE).

Thanks to PDFium (BSD-3-Clause / Apache-2.0), [bblanchon/pdfium-binaries](https://github.com/bblanchon/pdfium-binaries), [pdfium-render](https://github.com/ajrcarey/pdfium-render), Iced (MIT), and [Lucide](https://lucide.dev) icons (ISC).
