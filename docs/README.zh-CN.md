<img src="../assets/icon/folio-macos.svg" width="88" height="88" alt="Folio Flow">

# Folio Flow

**简体中文** · [English](../README.md) · [🌐 项目主页](https://kelsoz.github.io/Folio-Flow/?lang=zh)

**让阅读沉浸，让整理流动。**

Folio Flow 是一款基于 Rust 的跨平台（Windows / macOS）PDF 阅读、标注与页面编辑工具。在 [原版 Folio](https://github.com/Dethon/folio) 的基础上，**完整重构 UI、交互体验与模块化内核**：涵盖多标签页工作流、矢量标注系统、浮动工具栏、页面编排、亮暗双主题与物理弹簧动效，重新打磨每一处日常操作。

轻盈的界面，直接的操作，恰到好处的动效。打开文档、沉浸阅读、随手批注、拖动整理，再以你需要的格式导出——让 PDF 工作流更顺手，也更赏心悦目。

## 演示视频

**无感，精美，迅疾如风。** 看看 Folio Flow 如何让阅读、页面整理与交互反馈连成流畅的工作体验。

[![点击观看 Folio Flow 演示视频：无感，精美，迅疾如风](images/demo-video-cover.png)](https://www.bilibili.com/video/BV13N1Jz6EfG/)

[▶ 在 B 站观看完整演示](https://www.bilibili.com/video/BV13N1Jz6EfG/) · 中文配音

## 全新界面，为专注而设计

- **亮暗双主题 × 双平台风格。** 亮色清透舒展，暗色采用深空灰层次；支持原生 Windows 浮动胶囊与 macOS 胶囊风格自由切换，内置简体中文 / English 双语界面即时切换。
- **多标签页无缝协作。** Windows 顶栏左胶囊内联标签配合渐进式工具栏折叠，macOS 独立悬浮胶囊标签栏；支持拖动排序平滑让位、拖出为独立窗口、一键「合并所有窗口」，超长标题以右边缘渐隐替代 `...` 节省空间。
- **完整矢量标注工作流。** 右侧悬浮标注工具栏与上下文属性卡，提供画笔、荧光笔/文字高亮、直线、箭头、矩形、椭圆、文字、气泡等全套工具，并与页面编辑共享统一撤销/重做时间线，保存时无损写入 PDF。
- **精心调试的交互动画与原生手势。** 临界阻尼弹簧滚动、macOS 原生触控板双指捏合缩放、1:1 双指旋转单页与橡皮筋弹性回弹、视图匹配过渡、标签拖拽 FLIP 动画、拖动页面自然让位，以及单页编辑无闪烁缓存保留——每一次操作都有清晰反馈。
- **从阅读到编排，一气呵成。** 单页 / 双页 / 页面编排自由切换，支持排序、旋转、删除、插入空白页、拖入图片、PDF 或 Word 插页，以及 Markdown / JPG / PNG 导出与纯图压缩。

### 亮色模式 · 清透、轻盈、专注

![Folio Flow 亮色阅读界面：浮动工具栏、页面缩略图与阅读画布](images/ui-light-reader.png)

### 深色模式 · 深空灰中的清晰层次

![Folio Flow 深色阅读界面：深空灰背景、柔和投影与清晰的工具状态](images/ui-dark-reader.png)

### macOS 原生外观 · 全胶囊工具栏与悬浮侧栏

![Folio Flow macOS 阅读界面：原生交通灯、悬浮侧栏卡片与全胶囊工具栏](images/ui-macos-reader.png)

### 页面编排 · 让整份文档尽在掌握

![Folio Flow 深色页面编排界面：网格缩略图、页面选择与编辑工具栏](images/ui-dark-organizer.png)

截图展示实际运行界面；示例文档中的内容与商标归各自权利人所有。

## 核心功能

- **多标签页与单实例协作：** 支持在同一窗口中打开多个文档标签页；后台标签页按需懒加载、休眠标签自动释放大瓦片缓存，多开几十个文档依然轻盈。支持标签拖拽排序（FLIP 平移动画）、拖离标签栏生成独立窗口、文件菜单一键「合并所有窗口」；Windows 资源管理器多选 PDF 右键打开时自动汇总到同一窗口标签页，重复打开已开文档自动聚焦。
- **矢量标注系统：** 支持选择/缩放/移动/跨页移动、自由画笔、荧光笔与文本高亮、直线、箭头、矩形、椭圆、点/区域文字、对话气泡（支持 `[标签]` 与 `[[重点]]` 徽章）；支持 `Alt` 拖拽复制、按住 `Ctrl`/`Cmd` 临时切换选择工具、一键显隐标注、统一撤销重做以及无损回写保存至 PDF。
- **阅读、导航与放映：** 单页与双页连续滚动、10%–800% 缩放、适合宽度或整页、鼠标中键抓手平移、文档内链接与跳转历史、网页与邮件链接；侧边栏支持页面缩略图与书签切换、拖拽调宽（双击复位）、固定底部页码跳转与一键插入空白页 / 删除当前页。支持 `Tab` 沉浸模式，以及 `F5` / `Shift+F5` 全屏放映（相邻页精准缩放预渲染）。
- **高性能渲染管线：** 常规缩放下对同页多瓦片采用整页一次渲染 + 内存切瓦片与缩略图复用，大幅加速超大高清扫描件 PDF 的首屏呈现；高倍放大自动回退按需局部瓦片渲染，兼顾速度与内存上限。
- **页面编排与拖放插入：** 网格总览视图支持页面拖动排序、旋转、删除、插入空白页及撤销重做；将图片、PDF 或 Word 拖入侧栏或编排视图可按光标位置悬停预览并插入。
- **Word 直接打开：** `.docx` 和旧版 `.doc` 打开后自动转为 PDF，无需手动转换。未编辑就关闭时，Word 原件保持不变；编辑后再保存，会另存为一份新的 PDF。
- **图片直接查看：** 原生支持 PNG、JPG、WebP、BMP、GIF、TIFF 直接打开查看与编辑，尊重 EXIF 方向，导入不额外进行 JPEG 有损重压缩。
- **搜索与文本复制：** 即时搜索并高亮匹配，忽略大小写与重音，支持跨行词组与断词；支持拖动选择、双击选词、三击选行及全文复制。
- **导出、压缩、保存与打印：**
  - **导出：** 支持 Markdown（识别标题、段落、列表、粗斜体、代码与有线表格，过滤重复页眉页脚）、JPG、PNG（72 DPI 为 1×，可选 1×–3× 并实时预览像素尺寸），按当前编辑后页序与旋转输出。
  - **压缩：** 支持无损整理或纯图 PDF 压缩（72/144/216 DPI 与 JPEG 质量可选，抽样快速预估体积并保存为副本）。
  - **合并文档。** 可在“打开”窗口一次多选多个 PDF。在“文件 → 合并文档…”中勾选标签页、调整顺序，再点“合并”。结果在新的未保存标签中打开，可继续编辑、打印、保存或关闭后丢弃。源文档保留原有编辑状态。
  - **Windows 打印。** 按纸面预览大小、多页合一（N-up）、海报和小册子。可选页码、逆序、纸张、方向、双面、逐份打印、灰度、省墨、标注和图像分辨率。支持直接保存排版 PDF 或单独导出注释小结。
  - **打印预设。** 给常用设置命名，可指定一组默认预设。文档的页码和小册子纸张范围单独保留。[查看详细用法](USAGE.zh-CN.md#打印与预设windows)。
  - **保存。** 支持原子保存、另存为及跨标签页的未保存提醒。

Markdown 导出也支持命令行调用：

```powershell
& '.\Folio Flow.exe' --export-markdown in.pdf out.md
& '.\Folio Flow.exe' --help
```

## 安装与运行

### Windows

**方式一：通过 Scoop 安装（推荐，支持一键更新与命令行启动）**

```powershell
scoop bucket add kelsoz https://github.com/kelsoz/scoop-bucket
scoop install kelsoz/folio-flow
```

更新：

```powershell
scoop update folio-flow
```

**方式二：直接下载便携版**

前往 [GitHub Releases](https://github.com/kelsoz/Folio-Flow/releases/latest) 下载 `Folio-Flow-…-Windows-x64.zip`，解压后运行 **`Folio Flow.exe`**（请保留同目录的 `pdfium.dll` 和许可证文件）。

### macOS（Apple Silicon + Intel 通用版）

**方式一：通过 Homebrew 安装（推荐，支持一键更新）**

```bash
brew install --cask kelsoz/tap/folio-flow
```

更新：

```bash
brew upgrade --cask folio-flow
```

**方式二：直接下载压缩包**

前往 [GitHub Releases](https://github.com/kelsoz/Folio-Flow/releases/latest) 下载 `Folio-Flow-…-macOS-Universal.zip`，解压后将 **`Folio Flow.app`** 拖入「应用程序」目录。

> **macOS 首次启动提示说明**：Folio Flow 为个人开源免费项目，采用本地自签名（未经 Apple Developer 公证）。通过 Homebrew 安装时会自动清理隔离属性；若手动下载安装或仍被系统安全机制拦截，在终端执行一次：
> ```bash
> xattr -cr "/Applications/Folio Flow.app"
> ```
> 或在「系统设置 → 隐私与安全性」中点击「仍要打开」即可。

<a name="linux-x64"></a>

### Linux x64（实验性构建）

前往 [GitHub Releases](https://github.com/kelsoz/Folio-Flow/releases/latest) 下载 `Folio-Flow-…-Linux-x64.tar.gz`，解压后在该目录运行 `./folio`（请保留同目录的 `libpdfium.so`）。此构建尚未在 Linux 实机上测试。部分功能可能不可用，不保证与 Windows、macOS 的功能一致。欢迎社区反馈及贡献。

## 常用快捷键

| 操作 | 快捷键 |
|---|---|
| 打开 / 关闭当前标签或文档 | `Ctrl+O` / `Ctrl+W` |
| 新标签页（欢迎页） | `Ctrl+T` |
| 切换下一个 / 上一个标签页 | `Ctrl+PageDown` / `Ctrl+PageUp`，也可用 `Ctrl+Tab` / `Ctrl+Shift+Tab`（两个系统均用 Ctrl） |
| 跳到指定标签页 | `Ctrl+1` 至 `Ctrl+8` 按顺序选择，`Ctrl+9` 选最后一个 |
| 复制当前文件路径 | Windows 按 `Ctrl+Shift+C`，macOS 按 `Cmd+Option+C` |
| 保存 / 另存为 | `Ctrl+S` / `Ctrl+Shift+S` |
| 撤销 / 重做 | `Ctrl+Z` / `Ctrl+Y` 或 `Ctrl+Shift+Z` |
| 左旋 / 右旋 | `Ctrl+Shift+R` / `Ctrl+R` |
| 删除选中页面（编排视图）或选中标注 | `Delete` |
| 搜索 / 下一个 / 上一个结果 | `Ctrl+F` / `Enter` / `Shift+Enter`（或 `F3` / `Shift+F3`） |
| 打印 / 导出 | `Ctrl+P` / `Ctrl+E` |
| 复制 / 全选 / 取消或关闭浮层 | `Ctrl+C` / `Ctrl+A` / `Esc` |
| 放大 / 缩小 / 原始大小 | `Ctrl++` / `Ctrl+−` / `Ctrl+0`，按住 Ctrl 可互换滚轮的滚动和缩放 |
| 切换侧栏 | `Ctrl+B` |
| 从首页 / 当前页全屏放映 | `F5` / `Shift+F5`（`Esc` 退出） |
| 沉浸模式 / 恢复工具栏 | `Tab`（放映期间忽略） |
| 抓手平移 | 按住鼠标中键拖动（标注模式下可按住 `Space` 拖动） |
| Windows 顶部背景 | 按住拖动窗口；双击最大化 / 还原 |

> 除单独标明的组合外，macOS 使用 `Cmd` 对应表中的 `Ctrl`。设置中的“单页滚轮行为”适用于单张图片和单页 PDF，默认滚动。

## 本地构建

Rust 版本由 `rust-toolchain.toml` 指定。Windows 使用 PowerShell 7：

```powershell
pwsh -File scripts/fetch-pdfium.ps1
cargo fmt --check
cargo test --locked -- --test-threads=1
cargo clippy --locked --all-targets -- -D warnings
pwsh -File scripts/build-windows.ps1
& '.\dist\Folio Flow\Folio Flow.exe'
```

Linux / WSL 开发与交叉编译：

```sh
./scripts/fetch-pdfium.sh
cargo run --release -- path/to/file.pdf
cargo test
./scripts/package-windows.sh
```

更多内容见 [使用说明](USAGE.zh-CN.md) 与 [开发说明](DEVELOPMENT.md)。

## 渲染与架构

渲染采用 Chrome 同源引擎 [PDFium](https://pdfium.googlesource.com/pdfium/)，界面由 [Iced](https://iced.rs) 驱动：

- **模块化架构**：应用状态（`src/app/`）、PDFium 后台管线（`src/engine/worker/`）、虚拟化阅读器（`src/ui/viewer/`）、双平台顶栏（`src/ui/chrome/`）、统一玻璃表面与变换原语（`src/ui/surface.rs`）及矢量标注子系统（`src/annotation/`）职责清晰分离。
- **高效渲染与缓存**：按视口虚拟化渲染，常规缩放启用整页单次渲染 + 内存切瓦片与缩略图复用；后台标签懒加载与 LRU 休眠缓存自动瘦身；按需动画帧订阅，静止后零重绘。
- **诊断入口**：支持 `FOLIO_TRACE=trace.txt`、`--screenshot`、`--scroll-test` 与 `--bench` 性能剖析。

## 当前限制

- 暂不支持加密 PDF 解锁与交互式表单填写。
- 页面导入重建对复杂文档的数字签名、附件与部分命名目的地保全有限制；纯图压缩仅保留页面外观。
- 搜索暂不支持正则或跨页匹配，单次最多计数 20,000 个结果。
- Markdown 表格识别依赖表格线，不对扫描件自动 OCR。
- macOS 使用系统打印面板，其他非 Windows 平台通过 `lp` 打印。安装包与可执行文件目前未做商业代码签名。

## 赞助支持

如果 Folio Flow 让你的日常阅读和文档整理顺手了不少，欢迎请作者喝杯咖啡 ☕——你的支持会直接变成下一个版本的打磨动力！

<table>
  <tr>
    <td align="center">
      <img src="images/donate-weichat.png" width="200" alt="微信赞赏码"><br>
      <sub><b>微信赞赏</b></sub>
    </td>
    <td align="center">
      <img src="images/donate-alipay.png" width="200" alt="支付宝打赏码"><br>
      <sub><b>支付宝打赏</b></sub>
    </td>
  </tr>
</table>

## 许可证与致谢

基于 [Folio](https://github.com/Dethon/folio) 开发，保留原作者署名与 [MIT 许可证](../LICENSE)。

感谢 PDFium（BSD-3-Clause / Apache-2.0）、[bblanchon/pdfium-binaries](https://github.com/bblanchon/pdfium-binaries)、[pdfium-render](https://github.com/ajrcarey/pdfium-render)、Iced（MIT）和 [Lucide](https://lucide.dev) 图标（ISC）。
