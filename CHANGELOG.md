# Folio Flow 更新说明 / Changelog

按版本记录中英文更新说明。开发中的改动直接维护在下一版的版本号下，发版时使用相同版本号。应用内更新说明及 GitHub Release 共用此文件。

## 0.5.7

### 中文

- **智能压缩：** 保留可选文本、矢量与书签，优化图像压缩；支持预导出，完成后显示实际体积，确认即可保存。
- **书签编辑：** 添加、删除、F2 或双击重命名，双击书签标签展开或折叠全部层级；可撤销重做，保存时统一写入 PDF。改善数学 Unicode 字符显示。
- **页面深色模式：** 隐藏设置中默认关闭，仅在应用深色主题时生效，阅读与缩略图同步；保存、打印和导出保持原色。感谢 rty813 的贡献。
- **字体渲染：** 修复锐利模式子像素抗锯齿未生效的问题；默认仍是饱满。
- **阅读体验：** 修复混合页尺寸、单双页切换与缩放后的水平居中；记住阅读进度只恢复页码与页内位置，布局和缩放使用全局视图习惯。Windows 触控板双指滑动按系统行距 1:1 滚动，不再套用鼠标滚轮加速和惯性。
- **隐藏选项：** 超高缩放最高 12800%、滚动惯性开关、单页和多页滚轮行为集中设置；Windows 可选择便携数据存储和 VRR 兼容模式（默认关闭）。
- **兼容性：** 修复不同 DPI 的显示器间移动窗口时可能跳回旧屏幕；改善含嵌入对象的 Word 文档兼容性。
- **更新说明：** 在应用内部查看历史版本，和 GitHub Release 使用同一份记录。
- **设置滚动：** Windows 无需先打开 PDF，进入设置即后台启用 GPU；设置及更新说明滚动与原有惯性开关同步。

### English

- **Smart compression:** Preserve selectable text, vectors and bookmarks; preview the actual compressed file size before saving.
- **Bookmark editing:** Add, remove, rename with F2 or double-click, expand/collapse all from the sidebar tab, and undo/redo. Write edits to the PDF on save. Improve Unicode mathematical symbols.
- **Dark PDF pages:** Opt-in hidden setting, active only in dark appearance, with matching thumbnails and unchanged saved, printed and exported colors. Thanks to rty813.
- **Font rendering:** Fix Sharp LCD subpixel rendering; Rich remains the default.
- **Reading experience:** Center mixed-size pages and spreads after navigation and layout changes. Reading progress remembers page and vertical offset only; global view preferences govern reopening. Windows precision-touchpad swipes scroll 1:1 at the system line step, without mouse-wheel acceleration or inertia.
- **Hidden options:** Up to 12800% zoom, momentum toggle, adjacent single- and multi-page wheel controls, Windows portable storage and opt-in VRR compatibility.
- **Compatibility:** Fix cross-monitor window positioning at mixed DPI and improve Word document handling for embedded objects.
- **Release notes:** View version history locally; GitHub releases use the same changelog.
- **Settings scrolling:** On Windows, entering settings now activates hardware rendering without opening a PDF first. Settings and release notes respect the existing scroll momentum preference.

## 0.5.6

### 中文

- Alt 点击工具栏的侧栏、单页、双页、整理和适合页面/宽度等控制项，可保存新文档的默认阅读习惯。
- 修复单标签窗口合并及默认阅读设置相关问题。

### English

- Alt-click reader toolbar controls to save the defaults for newly opened documents.
- Fix single-tab window merging and default reading preferences.

## 0.5.5

### 中文

- **Windows 首屏加速：** 先通过优化后的 CPU 软件渲染显示文档，再在后台初始化 DX12 并平滑切换到 GPU。减少首次打开等待，保留硬件加速及原有 GPU 恢复机制。
- **高倍缩放与滚动：** 合并同一页面相邻瓦片的渲染请求，优先呈现可见内容，减少复杂文档快速滚动时的缺块。
- **内存优化：** 文档闲置后对已缓存的栅格图像进行 LZ4 无损压缩，解压后的像素不变。在本机的两份测试 PDF 上，稳定后的内存占用分别下降约 28% 和 36%；实际收益随文档和使用方式而变化。
- **导航栏修复：** 手动滚动后点击缩略图，左侧导航栏保持原位置，不再随着正文跳页的中间帧反向滚动。正常滚动正文时仍会跟随当前页。
- **致谢：** 感谢 Linbenni 提供的性能优化贡献，让 Folio Flow 更快、更轻量。

### English

- **Faster Windows first paint:** Show the document using the optimized CPU software renderer, initialize DX12 in the background, then switch to GPU acceleration. Existing GPU recovery remains available.
- **High-zoom rendering and scrolling:** Batch adjacent tile requests on each page and prioritize visible content to reduce missing tiles during fast scrolling.
- **Memory optimization:** Losslessly compress idle raster caches with LZ4, preserving decoded pixel values. Settled memory usage decreased by about 28% and 36% in two local test PDFs; actual results vary with document and usage.
- **Navigation sidebar fix:** Clicking a thumbnail after manually scrolling the sidebar preserves its position. Smooth reader jumps no longer make the sidebar scroll backwards through intermediate pages; normal reader scrolling still follows the active page.
- **Thanks:** Thanks to Linbenni for the performance optimization contributions.

## 0.5.4

### 中文

- **液态滚动条：** 阅读区、页面导航栏和整理视图采用统一动效。光标靠近滚动滑块时，滑块自然鼓起并随光标移动，两端圆角也参与水滴般的形变；扩大拖动命中范围，光标保持正常箭头。
- **缩略图交互：** 页面导航栏和整理视图只在实际缩略图范围内响应页面拖动，减少点击周围留白或滚动条时误拖页面的情况；保留多选与拖动排序。
- **加密 PDF：** 支持输入密码打开受密码保护的 PDF。解锁在内存中移除密码保护，打开时不修改原文件；随后保存的 PDF 将不再受密码保护。

### English

- **Liquid scrollbars:** Unified the reader, page navigation, and organizer scrollbars with a fluid hover animation and smoothly deforming rounded ends. Enlarged the thumb's interaction area and kept the normal arrow cursor.
- **Thumbnail interaction:** Page drags start only within the actual thumbnail image in the navigation sidebar and organizer, reducing accidental reordering from surrounding whitespace or the scrollbar. Multi-selection and drag reordering are retained.
- **Encrypted PDFs:** Open password-protected PDFs with a password prompt. Unlocking removes password protection in memory without changing the original on open; subsequently saved PDFs will be unprotected.

## 0.5.3

### 中文

- **Windows 打印**：新增多页合一（拼版）、小册子、海报打印和可保存的预设。左栏按打印机、页面范围和排版组织；右栏保留纸张预览与可点击选页的缩略图。支持直接保存排版 PDF，默认尽量保留可选文字和矢量内容；灰度、省墨及按图像打印模式会栅格化。（[#60](https://github.com/kelsoz/Folio-Flow/pull/60)）
- **滚动与缩略图**：同一帧只计算一次页面分块和缩略图请求；缩略图布局没有变化时不再重复复制，减少阅读区与侧栏同时滚动时的开销。此次未采用 DX12 双帧在途改动。（[#63](https://github.com/kelsoz/Folio-Flow/pull/63)）
- **Windows 渲染稳定性**：最小化时保留最后一个有效画面，避免偶发的窗口内容变形；检测到 DX12 设备丢失时自动切换到软件渲染，无须重新打开 PDF。（[#50](https://github.com/kelsoz/Folio-Flow/issues/50)）
- **文件菜单**：左上角使用三横线菜单图标替代文件夹，菜单内容和操作不变。
- **macOS 图标**：移除重复的图标资源，统一使用带圆角的应用图标。

感谢 @rty813 提供 Windows 打印重做和滚动优化，也感谢 @MrNaja 报告 Windows 缩放黑屏问题。Folio Flow 在大家的帮助下变得更好。

### English

- **Windows printing:** Added N-up layouts, booklet and poster printing, and reusable presets. Reorganized the settings without changing the paper preview or clickable page thumbnails. Save an imposed PDF directly, preserving selectable text and vectors where possible. Grayscale, ink saving, and print-as-image modes rasterize the output. ([#60](https://github.com/kelsoz/Folio-Flow/pull/60))
- **Scrolling and thumbnails:** Compute tile and thumbnail requests once per animation frame and reuse unchanged thumbnail layouts. The change to allow two DX12 frames in flight was not included. ([#63](https://github.com/kelsoz/Folio-Flow/pull/63))
- **Windows rendering:** Keep the last valid frame during minimization to prevent occasional rendering glitches. Fall back to software rendering after DX12 device loss without reopening the PDF. ([#50](https://github.com/kelsoz/Folio-Flow/issues/50))
- **File menu:** Replaced the folder with a three-line menu icon in the upper-left corner. The menu and its actions are unchanged.
- **macOS icon:** Removed a redundant icon resource so the app uses the rounded icon consistently.

Thanks to @rty813 for the printing overhaul and scrolling improvements, and to @MrNaja for reporting the Windows black screen when zooming.

## 0.5.2

### 中文

- **多窗口滚动（Windows）**：修复同时打开多个 PDF 窗口时，切换鼠标滚动目标需要等待前一个窗口惯性结束的问题（#53）。各窗口独立响应滚动与动画，减少无关窗口的重绘，切换更及时。
- **滚动平滑度**：减少渲染短暂卡顿后鼠标滚轮动画突然跳动的情况，保留触控板的弹性滚动。
- **版本与发布**：统一使用三段式版本号（0.5.2），程序内显示、本地打包及 GitHub 构建一致。常规源码提交不再自动发版；正式发布继续同步 Scoop 与 Homebrew。

### English

- **Multi-window scrolling (Windows):** Fixed a delay when switching the mouse wheel between PDF windows while the previous window is still scrolling (#53). Each window handles its own animation frames and avoids unnecessary redraws in other windows.
- **Smoother scrolling:** Reduced sudden mouse-wheel animation jumps after brief rendering stalls while retaining elastic trackpad scrolling.
- **Versioning and releases:** Adopted a consistent three-part version (0.5.2) across the app, local packages, and GitHub builds. Ordinary source pushes no longer publish releases; formal releases continue to synchronize Scoop and Homebrew.

## 0.5.1

### 中文

- **启动**。画面准备好之前，窗口先用当前主题色显示。最小化后的窗口不会在屏幕外恢复。
- **滚轮**。连续滚动时，翻页会逐渐加快；停一下后又回到原来的步长。
- **关闭与重开**。Windows 上用 Ctrl+W 关掉最后一个文档时退出程序。点击标签上的关闭按钮，关掉最后一个标签后仍留在空窗口。Ctrl+Shift+T（Mac 为 Command+Shift+T）重新打开刚才关掉的标签。欢迎页可以一次重开上次退出程序时还开着的文档。
- **Windows 单标签**。只开着一个文档时，悬停标题可以关闭，并看到完整文件名。
- **高亮批注**。鼠标停在带批注的高亮上时，显示批注内容。
- **裁切**。裁切框默认框住整页。页面滚到标题栏下面时，显示与阅读时一样，被标题栏挡住。可以横切或竖切，把一页分成两页。
- **欢迎页**。最近打开的每张卡片，鼠标移上去后可以单独删除。

### English

- The window uses the current theme color before the first frame is ready. A minimized window no longer comes back off-screen.
- Repeated mouse-wheel notches speed up scrolling, then return to the normal step after a pause.
- On Windows, Ctrl+W quits when it closes the last open document. Closing the last tab from its button still leaves the empty window. Ctrl+Shift+T on Windows, or Command+Shift+T on Mac, reopens the tab you just closed. The welcome page can reopen every document that was open the last time the app quit.
- With one document on Windows, hovering the title shows a close button and the full file name.
- Hovering a highlight shows the note attached to it.
- Cropping starts with the whole page selected. Content that scrolls under the title bar stays covered, as it does while reading. A page can be split in two, horizontally or vertically.
- On the welcome page, each recent file can be removed on its own while the pointer is over that card.

## 0.5.0

### 中文

- **Windows 多标签阅读**。标签栏会用上宽屏的空余空间。标签放不下时，用两端箭头或鼠标滚轮横向浏览。新开、切换或关闭文档后，当前标签会自动进入视野，滚动后也能直接拖动排序。
- **复制路径和切换标签**。Windows 按 `Ctrl+Shift+C`、macOS 按 `Command+Option+C` 复制当前文件的完整路径。两个系统都可用 `Ctrl+PageUp/PageDown` 切换标签。Windows 用 Ctrl、macOS 用 Command 加 1–8 选择对应标签，加 9 跳到最后一个。“适合宽度”和“适合整页”可从工具栏操作。
- **单页滚轮偏好**。在设置里为单张图片和单页 PDF 选择滚动或缩放。多页文档沿用原有偏好，插页或撤销后会根据页数自动切换。
- **窗口与标注修复**。Windows 任务栏标题显示当前文件名，窗口边框跟随系统强调色。修复页面移动时标注与纸面错位，以及缩略图中笔迹显示异常的问题。

### English

- The Windows tab strip uses spare toolbar space on wide screens. Browse overflow tabs with the arrows or mouse wheel. Opening, switching or closing a document brings the active tab into view, and drag-to-reorder works after scrolling.
- Copy the current file path with Ctrl+Shift+C on Windows or Command+Option+C on macOS. Ctrl+PageUp/PageDown cycles through tabs on both platforms. Ctrl on Windows or Command on macOS plus 1–8 selects a tab by position, and 9 selects the last tab. Fit width and fit page are available on the toolbar.
- Choose scrolling or zooming for images and one-page PDFs in Settings. Multi-page documents keep their existing wheel preference, including when inserting or undoing a page changes the page count.
- The Windows taskbar title shows the current file name and the window border follows the system accent color. Annotations stay aligned during page movement, and ink renders correctly in thumbnails.

## 0.4.5

### 中文


可直接打开 JPEG、PNG、TIFF、WebP、GIF 和 BMP。单张图片默认适应窗口，收起导航栏。将图片或 PDF 拖到阅读区可打开另一份文档；拖到页面导航栏或编排视图可插页。静态显示第一帧或 TIFF 首页。

未编辑的图片可通过“另存为”生成 PDF。编辑后的首次保存会询问目标 PDF 路径，后续保存更新该 PDF。图片保留在原处，可用的 DPI 信息用于计算纸张尺寸。

### English

Single images open as one-page documents. Drop onto the reader to open, or onto Pages or Organizer to insert. Save As creates a PDF from an untouched image. After editing, Save asks for the destination PDF and preserves the source image.

## 0.4.4

### 中文

#### 新功能与打磨
- **macOS 原生桌面体验与菜单栏**：新增 macOS 顶部原生系统菜单栏（`Folio Flow` / `文件` / `编辑` / `视图` / `窗口`），支持随应用语言实时切换中英文与动态同步可用/勾选状态；支持在 Finder 直接双击 PDF、右键「打开方式」或拖入 Dock 图标打开文档。
- **macOS Keynote 式原地放映与原生全屏修复**：放映模式改为当前桌面空间内无边框全屏铺满并配黑屏淡入淡出过渡，不再触发 macOS 切屏滑出动画；同时保留 `⌃⌘F` 系统原生全屏并修复顶部空工具栏色块遮挡问题。
- **跨平台界面统一与视图切换修复**：打磨 macOS 悬浮侧栏卡片并统一 Windows / macOS 侧栏缩略图与主题令牌；引入 `TopChromeLayout` 统一顶部浮动栏布局并预留二级标注工具栏高度，修复单页 / 双页 / 编排视图切换时的坐标跳动与背景裁切问题；修正右下角跳转历史胶囊的对齐边距。
- **全新应用图标与双平台 PDF 文档图标分离**：Windows 与 macOS 应用本体统一切换为全新陶瓷白深灰 `F.` 图标（含 macOS `Assets.car` + `AppIcon.icns` 与 Windows 多尺寸 `folio.ico`），同时双平台 `.pdf` 文件关联均保留原版 PDF 蓝宝石文档图标不变。
- **云端双平台自动发布**：GitHub Actions 统一为每次推送自动构建并发布 **Windows x64 便携版** 与 **macOS Universal（Apple Silicon + Intel）通用版**。

### English

#### New features and improvements
- **Native macOS desktop integration and menu bar**: Added native macOS menu bar (`Folio Flow`, `File`, `Edit`, `View`, `Window`) with live Chinese/English switching and dynamic enable/check state sync; added `NSApplicationDelegate` `openURLs:` / `openFiles:` support so double-clicking PDFs in Finder, using "Open With", or dropping onto the Dock icon opens documents directly.
- **Keynote-style same-Space macOS presentation and native fullscreen fix**: Switched macOS presentation mode to instant same-Space borderless fullscreen with a smooth fade-from-black transition (no Mission Control Space slide), while keeping `⌃⌘F` native fullscreen separate and fixing the empty `NSToolbar` occlusion bar at the top.
- **Cross-platform chrome polish and view-transition fix**: Refined the macOS floating sidebar card and unified sidebar thumbnail styling across Windows and macOS using shared palette tokens; introduced `TopChromeLayout` as the single source of truth for top chrome geometry (with reserved secondary annotation bar support) to fix view-transition coordinate jumps and background bleed; aligned the bottom-right jump history capsule across both platforms.
- **New application icon with preserved PDF document icon**: Updated the Folio Flow app icon across Windows and macOS to the new ceramic-white charcoal `F.` mark (`Assets.car` + `AppIcon.icns` on macOS, multi-size `folio.ico` on Windows) while preserving the original PDF document icon for `.pdf` file associations on both platforms.
- **Unified dual-platform CI releases**: Updated GitHub Actions to build and publish both **Windows x64 portable** and **macOS Universal (`x86_64` + `arm64`)** packages in a single release.

## 0.4.3

### 中文

#### 新功能与修复
- **中英文双语界面切换**：在设置中新增语言切换（简体中文 / English），工具栏提示、侧栏、弹窗、提示条、文件对话框及命令行帮助即时生效，语言偏好自动保存。
- **修复 Windows 最大化后进入放映模式底部留空问题**：绕过 `winit 0.30.x` 在 Windows 无边框窗口最大化后切入全屏时将 `WM_NCCALCSIZE` 客户区误裁回工作区（`rcWork`）的上游缺陷（`rust-windowing/winit#4756`），最大化后按 `F5` / `Shift+F5` 放映现可铺满整个屏幕，按 `Esc` 无闪烁恢复原最大化状态；采用后置判定设计，上游修复后自动无副作用退化。

#### 补充更新（0.4.3 维护构建）
- **导出弹窗新增「导出范围」选项并优化导出命名与记忆**：支持「全部页面」（默认）与「选定页面」切换，适用于 Markdown、JPG 与 PNG 导出。单页/双页阅读模式下默认对应当前页，整理编排视图下自动读取多选页面并在弹窗中展示已选页码；自动记住上次导出格式以及 JPG（倍率/质量）与 PNG（倍率）各自的参数，导出范围每次仍默认「全部页面」；图片导出文件夹命名为 `<原PDF名>_JPG` / `<原PDF名>_PNG`，单张图片按文档总页数自动补零命名（如 `01_<原PDF名>.jpg`、`001_...`、`0001_...`），目标文件夹已存在时提示确认是否覆盖同名图片；Markdown 直接保存为单个 `.md` 文件不新建文件夹。
- **文件菜单新增「关闭当前文档」**：位于左上角文件夹菜单「另存为…」下方，点击可关闭当前已打开的 PDF 并释放文件占用，保持程序窗口不退出；无已打开文档时自动置灰不可点击，存在未保存编辑时按现有流程弹出保存确认。
- **修复 Windows 默认 PDF 关联与图标异常（#5）**：改用 Win32 原生注册表 API 写入并补齐 `Applications\<exe>\DefaultIcon`、`Capabilities\ApplicationIcon` 与 `.pdf\OpenWithProgids`，完成后调用 `SHChangeNotify` 刷新系统图标缓存；新增启动自愈逻辑，便携版移动、重命名或升级覆盖后自动修复失效路径（不触碰受保护的 `UserChoice`，也不覆盖其他仍有效的安装副本）；为 `Folio Flow.exe` 补齐 Windows `VERSIONINFO` 元数据。
- **修复弹窗水平边距不对称问题**：校准滚动条预留空间与左右内边距，保证不同窗口尺寸下弹窗内容居中对称。

### English

#### New features and fixes
- **Chinese / English UI language switch**: Added a language selector in Settings (`简体中文` / `English`) covering tooltips, sidebar, dialogs, toasts, file pickers, and CLI help, with the preference persisted across sessions.
- **Fixed Windows bottom gap when starting presentation from a maximized window**: Worked around `rust-windowing/winit#4756`, where entering borderless fullscreen from a maximized undecorated window kept the work-area (`rcWork`) client height in `WM_NCCALCSIZE`. Pressing `F5` / `Shift+F5` while maximized now fills the entire monitor and `Esc` restores the maximized window without flicker; the post-check automatically becomes a no-op once upstream `winit` fixes the issue.

#### Follow-up update (0.4.3 maintenance build)
- **Selected-page export, remembered presets, and cleaner export naming**: Added a **Page range** selector (**All pages** by default, or **Selected pages**) for Markdown, JPG, and PNG exports. Reader mode targets the current page while Organizer mode reflects multi-selected pages and displays the selected range in the dialog. The last export format along with independent JPG (scale/quality) and PNG (scale) settings are remembered across sessions while Page range always defaults to **All pages**. Image exports now create `<name>_JPG` / `<name>_PNG` folders with dynamic zero-padded page filenames (`01_<name>.jpg`, growing to 3+ digits for 100+ / 1000+ pages) and prompt before overwriting an existing export folder; Markdown exports save directly as a single `.md` file without creating a folder.
- **Close Document menu item**: Added **Close Document** directly under **Save As…** in the top-left file menu to close the active PDF and release its file handle without exiting the app; disabled when no document is open, and prompts to save if there are unsaved page edits.
- **Fixed Windows default PDF association and icon issues (#5)**: Switched per-user registration to native Win32 Registry APIs, added `Applications\<exe>\DefaultIcon`, `Capabilities\ApplicationIcon`, `.pdf\OpenWithProgids`, and `SHChangeNotify` shell cache refresh, added non-intrusive startup self-healing when a portable copy is moved/upgraded (without touching protected `UserChoice` or another live copy), and embedded Windows `VERSIONINFO` metadata into `Folio Flow.exe`.
- **Fixed asymmetric horizontal padding in dialogs**: Balanced scrollbar reservation and horizontal padding across both compact and wide windows.

## 0.4.2

### 中文

#### 新功能与体验优化
- **全屏放映与流畅切页**：`F5` 从首页进入全屏放映，`Shift+F5` 从当前阅读页或编排焦点页开始；后台提前按精准缩放渲染上一页和下一页（横竖混排同样生效），顺序翻页与回翻即刻清晰。放映期间忽略 `Tab`，`Esc` 退出后恢复原阅读布局和沉浸状态并停留在结束页。
- **侧栏拖拽调宽**：拖动左侧栏右边缘即可调节宽度（范围：默认宽度至窗口宽度的 45%），双击右边缘一键恢复默认，偏好自动保存。
- **更顺手的滚动、翻页与平移**：
  - 单页、双页与页面编排视图在 Windows 上统一跟随系统滚轮行数设置，侧栏维持紧凑步距，平滑阻尼手感不变。
  - 阅读视图中 `↑` / `↓` 方向键改为整页切换（单页每次翻 1 页，双页每次翻 2 页跨页），页面编排视图方向键继续保持焦点移动。
  - Windows 单页、双页中键平移改用高 DPI 自适应握拳抓手光标。
- **重复打开同一 PDF 自动复用窗口**：再次打开已在运行的同一份 PDF 时，自动还原并切换到原窗口，不再新开重复窗口（窗口文档登记与 IPC 协议已预留多标签页向后兼容）。
- **Windows 窗口顶部手势**：顶部可拖动背景支持双击最大化与还原，右上角图标和提示实时跟随系统窗口状态。

#### 内部架构重大重构与稳定性修复
- **核心模块解耦**：从 `app.rs` 拆分放映协调、原生窗口边框与手势、文件弹窗与估算、页面导航、跨进程实例管理与编排视图模块；统一上下文输入分发、异步请求归属校验、原子文件发布与动画帧订阅管理，并完成后续标注系统所需的页面几何与覆盖层验证（254 项自动化测试通过）。
- **会话与数据安全保护**：切换文档失败时保留原文档和未保存的编辑，可继续编辑、保存和打开其他 PDF；Markdown 导出拒绝覆盖源 PDF（含解析到同一文件的路径别名）；临时文件独占创建、撞名换名重试，避免误删既有文件。

### English

#### New features and usability improvements
- **Fullscreen presentation with instant slide prefetch**: Press `F5` from the first page or `Shift+F5` from the current reader page or focused organizer page. Adjacent previous and next slides are pre-rendered in the background at their exact `Fit::Page` scales (including mixed orientations) for sharp, zero-blur transitions. `Tab` is ignored during presentation, and `Esc` restores the prior layout and immersive state at the final slide.
- **Resizable sidebar**: Drag the right edge of the sidebar to resize between the responsive default width and 45% of the window width, double-click the edge to reset, with preference persisted across sessions.
- **Smoother scrolling, page stepping, and pan cursor**:
  - Single-page, double-page, and organizer views follow Windows `SPI_GETWHEELSCROLLLINES` uniformly while keeping the sidebar compact and preserving smooth scroll damping.
  - Up/Down arrow keys in Reader now step whole pages (1 page in single-page layout, 2-page spreads in double-page layout); Organizer arrow keys keep grid focus navigation.
  - Windows middle-button panning now renders a crisp, DPI-aware closed-fist grabbing hand cursor.
- **Window reuse for already-open PDFs**: Reopening a PDF that is already open in a running window restores and focuses that existing window instead of opening a duplicate (with a multi-document registry and IPC protocol designed for future tabs).
- **Windows title-bar gestures**: Double-click the draggable top background to maximize or restore; the maximize/restore icon and tooltip follow actual system window state.

#### Major architecture refactor and reliability fixes
- **Modular architecture**: Extracted presentation coordination, native window framing, file dialogs and estimates, page navigation, cross-window instance handoff, and organizer modules from `app.rs`; consolidated contextual input dispatch, async job ownership, atomic file publication, and animation frame demand; verified page geometry and overlay invariants for future annotation work (254 automated tests passing).
- **Session and file safety**: A failed document switch preserves the open PDF and its unsaved edits so you can keep editing, save, or open another file. Markdown export rejects destinations resolving to the source PDF, and temporary file creation retries on name collisions without removing existing files.

## 0.4.1

### 中文

- 统一导出、压缩、保存确认、设置与关于弹窗：不透明背景，精简说明，按分组区分标签与控件间距，并校准文字对齐。
- 图片导出倍率与纯图 PDF 清晰度右侧显示当前页实际输出像素，切换选项同步更新。
- 原文件夹按钮展开文件菜单，收纳打开、保存、另存为、导出、设置与退出；移除中间三点菜单。保留第一组工具栏原宽度、文件名截断、页码及撤销重做。
- 设置收纳亮暗外观、阅读位置记忆、清除记录、默认 PDF 阅读器及关于入口；清除记录在左下角标红。关于显示当前版本，检查更新打开 GitHub Releases。
- 默认记忆最多 100 份 PDF 的阅读页码、页内纵向位置、缩放与单双页布局；仅在关闭/切换文档或正常退出时保存，阅读操作与切换视图不写入记录。记录保存在本机用户配置目录，不修改 PDF；文件被替换或存在未保存页面编辑时不覆盖旧记录。
- 默认阅读器入口注册当前程序能力，通过 Windows Shell 打开系统默认应用设置，由用户确认默认选择。
- 设置使用官方圆形齿轮图标；导出改为方框向外箭头，便于与保存区分。

### English

- Unified export, compression, unsaved-change, settings and about dialogs with opaque backgrounds, concise copy, grouped spacing and corrected text alignment.
- Image export scale and image-PDF resolution show the current page’s actual output pixel dimensions.
- The folder button opens a file menu for Open, Save, Save As, Export, Settings and Exit. Removed the middle ellipsis menu while preserving the original file-toolbar width, truncated filename, page field, undo and redo.
- Settings groups appearance, reading-position memory, record clearing, default-PDF setup and About. The clear-records action is red in the footer. About displays the build version; update checking opens GitHub Releases.
- Locally remembers up to 100 PDFs: page, vertical page offset, zoom and single/two-page layout. Records are saved only when closing/switching documents or exiting normally. Reading and view switching do not write records. PDFs remain untouched; replaced files and unsaved page edits do not overwrite existing records.
- Default-PDF setup registers the running app and opens Windows default-app settings through the Shell for user confirmation.
- Uses the official settings gear and an outward-arrow export icon to distinguish export from saving.

## 0.4.0

### 中文


- 单页、双页阅读新增**按住鼠标中键拖动平移**，用于放大查看大幅文档的局部细节。
- 不限制缩放比例，分别按横向、纵向实际可滚动范围移动；内容完整显示的方向保持静止，到达文档边界停止。
- 按下中键即可接管正在进行的平滑滚动、缩略图跳转或页面匹配过渡，拖动时显示抓手光标。
- 松开中键或窗口失焦结束平移；不触发文字选择或链接点击。

#### 验证

191 项测试通过，覆盖单页与双页的中键输入、拖出画布后继续平移、松键与失焦清理、动画接管、方向和边界，以及原有编辑/阅读功能。Clippy、Release 构建和便携包导出检查通过。实际鼠标手感与大幅 PDF 硬件表现仍需实机确认。

### English

Hold the middle mouse button to pan in single-page or two-page reading at any zoom level. Each axis moves only within its scrollable range. Panning takes over active scroll/view transitions and shows a grabbing cursor. Release or window focus loss ends the gesture, without selecting text or opening links.

## 0.3.9

### 中文


本次汇总 0.3.5–0.3.9 的阅读与交互更新。

- **主题记忆**：亮暗模式切换后自动保存，下次启动恢复。
- **统一平滑滚动**：单页、双页、整理视图，以及侧栏页面缩略图和书签均加入平滑滚动与上下边界回弹。
- **双页阅读**：中间工具栏新增“双页”，位于“单页”和整理按钮之间；按 1–2、3–4 并排，奇数末页居中，工具栏宽度自适应。
- **统一悬停反馈**：图标在普通、选中和禁用状态下均有悬停反馈，禁用功能仍不可点击。
- **Tab 沉浸模式**：隐藏工具栏、侧栏和搜索栏，内容铺满窗口；再次按 Tab 恢复，并显示底部操作提示。
- **页面匹配过渡**：三种视图切换时，同一页在约 460 毫秒内平滑移动、缩放到新位置；快速反向切换从当前画面接续。
- **缩略图跳转动画**：单页、双页点击侧栏缩略图后，在固定 420 毫秒内平滑滚动到目标页，跨距不影响时长；支持中途转向及手动操作接管。整理视图点击侧栏缩略图，保留返回原阅读布局并使用页面匹配过渡的逻辑。

#### 验证

188 项自动化测试通过，格式检查、Clippy、Release 构建及便携包导出检查通过。已检查视图切换的中间渲染帧。

### English

- Remember the selected theme across launches.
- Smooth wheel scrolling and boundary rebound across reading, organizer, and both sidebar tabs.
- Two-page reading with an adaptive toolbar and consistent icon hover feedback.
- Tab toggles immersive mode and shows a bottom hint.
- Matched-page movement and scaling between all three layouts (about 460 ms), including interrupted switches.
- Fixed-duration sidebar thumbnail navigation in reading layouts (420 ms), with retargeting and direct-input takeover; organizer navigation retains its existing matched-page transition.
