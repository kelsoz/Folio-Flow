# Folio Flow 开发说明

Folio Flow 是基于 [Dethon/folio](https://github.com/Dethon/folio) 的 Windows PDF 阅读与页面编辑分支，使用 Rust、Iced 和 PDFium。保留上游许可证与图标署名。

## 构建与验证

Rust 工具链由 `rust-toolchain.toml` 指定。Windows 构建脚本使用 PowerShell 7：

```powershell
pwsh -File scripts/fetch-pdfium.ps1
cargo fmt --check
cargo test --locked -- --test-threads=1
cargo clippy --locked --all-targets -- -D warnings
git diff --check
pwsh -File scripts/build-windows.ps1
```

最终程序始终为 `dist/Folio Flow/Folio Flow.exe`。Cargo 内部保留 `folio` 目标名称，统一构建脚本负责输出命名、许可证、PDFium 运行库、构建信息和独立运行检查。程序名称中的空格通过独立参数传递验证。打包 smoke 同时检查正常 Markdown 导出，以及字面路径和 canonical 别名覆盖源 PDF 时退出非零、源 SHA-256 不变；结果写入 `build-info.json`。运行中的旧实例不会被脚本自动结束。

Linux/WSL 跨编译入口保留为 `scripts/package-windows.sh`；安装器定义在 `installer/folio.nsi`，两者也使用 Folio Flow 的交付命名。

## 重构验证入口

阶段 0–8 的基线、历史候选对照，以及候选复审后五项修复的最终指纹、243 项测试、175% DPI Windows 手势探针、性能与截图对照、失败/未验证项和用户验收表集中在 `docs/REFACTOR_REPORT.md`。架构与状态所有者见 `docs/ARCHITECTURE.md`，输入消费见 `docs/INPUT_DISPATCH.md`，标注几何边界见 `docs/ANNOTATION_READINESS.md`，基线刻意保留的行为见 `docs/REGRESSION_BASELINE.md`。

快照默认不生成图片；必须显式开启对应开关：

```powershell
$env:FOLIO_V037_SNAPSHOTS = '1'
cargo test --locked v037_visual_snapshots_when_requested -- --test-threads=1
$env:FOLIO_V038_SNAPSHOTS = '1'
cargo test --locked v038_transition_snapshots_when_requested -- --test-threads=1
$env:FOLIO_DIALOG_SNAPSHOTS = '1'
$env:FOLIO_SNAPSHOT_DIRECTORY = '..\TEMP\refactor-20261129\run-550a5ed-01\stage-8\snapshots-final\dialogs'
cargo test --locked shared_dialog_layouts_keep_cancel_reachable -- --test-threads=1
```

v037/v038 输出到 `target/v037-reviewed/<pid>/` 与 `target/v038-reviewed/<pid>/`，文件名带 `-tiny-skia.png`。测试临时 PDF 名含进程 PID；跨进程比较时只能忽略文件名标签区域，不能把该差异当作 UI 回归。若在同一 PowerShell 会话继续跑普通测试，完成后用 `Remove-Item Env:FOLIO_V037_SNAPSHOTS, Env:FOLIO_V038_SNAPSHOTS, Env:FOLIO_DIALOG_SNAPSHOTS, Env:FOLIO_SNAPSHOT_DIRECTORY` 清除这些开关。

Release 包的性能诊断使用同一 PDFium、同一 PDF 副本和隔离 `APPDATA`：

```powershell
& '.\Folio Flow.exe' --bench '.\sample.pdf'
$env:FOLIO_TRACE = '.\scroll.trace'
& '.\Folio Flow.exe' '.\sample.pdf' --sidebar hidden --size 1360x870 --scroll-test 1500 --light
```

这些是温缓存/混合缓存观察，不是严格冷启动或空闲 CPU/GPU 测量。详细限制与最终数值见 `docs/REFACTOR_REPORT.md`。

## 本地打包、云端构建与发布

普通推送不编译、不发版。发布前在 Cargo.toml 修改 folio 的三段版本号（如 0.5.2），用 cargo check 更新 Cargo.lock，一起提交并推送。版本必须高于历史标签，不重新上传已公开的同名版本。设置、Windows EXE、macOS 版本及压缩包都以此为准，不用流水号。所有版本更新说明只维护仓库根目录 CHANGELOG.md。平时直接维护下一版的 `## X.Y.Z` 段落；发布时 Cargo.toml 使用相同版本号，无需重命名更新说明。程序编译内嵌此文件，GitHub Release 自动提取该版本段落；缺少该版本的说明会阻止发版。

- 本地：干净的 master 上先检查格式、测试和 Clippy。PowerShell 7 运行 `./scripts/package-windows.ps1`。会在独立目录打包、检查导出和 EXE 版本，输出 dist/Folio-Flow-v0.5.2-Windows-x64.zip 和对应 .sha256，不替换日用程序、不上传。macOS / Linux 在对应平台运行 `bash scripts/package-macos.sh --archive` 或 `bash scripts/package-linux.sh --archive`。
- 云端：[Release → Run workflow](https://github.com/kelsoz/Folio-Flow/actions/workflows/release.yml)，选 master。留空只构建三平台附件；**填写准确标签如 v0.5.2 才会公开发布**。三平台通过后上传至草稿，再发布。若有同名草稿，检查并处理后再试。
- 手动发布：GitHub 新建 Release，标签 v0.5.2 指向打包所用的已推送提交，先传 ZIP 和 .sha256 再公开为最新正式版。可以补充同一提交云端构建的其他平台文件（解开 Actions 外层 ZIP 再上传）。不要混搭不同提交。
- 最新正式版发布后，用 PACKAGE_MANAGER_TOKEN 同步自维护的 Scoop 与 Homebrew 仓库。缺少某平台压缩包则该平台保持旧版；若上传了包却缺对应校验文件或哈希不符，同步失败。补齐文件后手动运行 Sync package managers，输入相同标签即可重试，无需编译。不会更新第三方仓库。

## 需要保护的约定

- 单个 Engine worker 持有 PDFium，UI 不并发调用内核。
- 显示顺序、稳定 source PageId 编辑顺序、Viewer 物理顺序分开维护。
- 内部拖动先预览、松手提交；外部导入成功后一次性提交历史。
- 重排复用缩略图，旋转只刷新变化页，删除或插入保留幸存页缓存。
- 动画帧按需订阅；Tween 提交终值后才停止，避免透明面板与文字残留。
- 未保存内容的搜索、导出、打印和内存回收都使用当前编辑文档。
- 同路径保存采用临时文件发布，失败时恢复完整编辑快照。

## 本地材料

`target/` 为构建缓存、日志、截图和临时测试输出；`dist/` 为可运行产物；`vendor/pdfium/` 为单独获取的运行库。这些目录不提交。测试只提交仓库内合成的 `tests/fixtures/sample.pdf` 与 `tests/fixtures/geometry.pdf`；后者由 `tests/fixtures/make_geometry_fixture.py` 确定性生成，并用于 CropBox、旋转、混合页尺寸与覆盖层几何验证。

本机协作记录、私人测试样本与原始性能记录保留在本地，并通过 `.gitignore` 排除。README 中上游历史性能表不代表当前分支性能。

## 验收边界

功能回归不等同于真实桌面交互或全类型 PDF 验收。系统文件拖放、DPI、动画手感及 GUI 性能须实机确认；复杂 PDF 目录级结构、签名、表单等限制见使用说明。
