# Folio Flow 架构审计

- 审计日期：2026-11-29
- 基线：`feature/fullscreen-presentation` 的 `550a5edfd05ea57031a622e7b325185a4b8f54e7`
- 重构分支：`refactor/architecture-20261129`
- 范围：Rust + Iced 正式应用；不含 Rune/WebView 实验
- 性质：重构前静态审计、基线构建，以及阶段 8 的最终自动测试、快照、原生探针、性能采样和差异复审
- 生产代码状态：阶段 0 基线未修改；阶段 1–8 已形成本地候选，候选复审后的五项修复已合并，当前运行时代码为 `c651c13`

## 1. 可重现基线

### 1.1 起点与工作区

| 项目 | 记录 |
|---|---|
| 基线分支 | `feature/fullscreen-presentation` |
| 基线 SHA | `550a5edfd05ea57031a622e7b325185a4b8f54e7` |
| 本地 `master` | `4cff6eb`，基线 SHA 为其后代 |
| 起始工作区 | 仅未跟踪文件 `架构重构、代码优化与标注系统扩展准备.md` |
| 保护措施 | 保留该未跟踪文件；阶段提交显式选择文件；不推送、不发布、不修改远程配置 |
| 证据目录 | `../TEMP/refactor-20261129/run-550a5ed-01/` |
| 完整性清单 | 证据目录内 `SHA256SUMS.txt` |

baseline 便携包位于 `../TEMP/refactor-20261129/run-550a5ed-01/baseline-550a5ed/`。

| 文件 | 字节 | SHA-256 |
|---|---:|---|
| `Folio Flow.exe` | 12,805,632 | `c98b8b01574391e3af152c144a91de3424f99370a9bd50fe9ef5aaac0ab8cbb5` |
| `pdfium.dll` | 7,211,520 | `79d4676b656cfb1abcea88f9ade3b4b0826c5200382db5f4ec72a636c598c118` |

`build-info.json` 记录构建时间为 `2026-11-28T17:22:37.5518158+00:00`，便携包 Markdown 导出检查通过。

### 1.2 工具链与运行环境

| 项目 | 记录 |
|---|---|
| Rust | `1.97.1 (8bab26f4f 2026-07-14)` |
| Cargo | `1.97.1 (c980f4866 2026-06-30)` |
| PowerShell | `7.7.0` |
| `rust-toolchain.toml` | `1.97.1`，`x86_64-pc-windows-msvc` |
| `Cargo.toml` 最低 Rust | `1.92` |
| Iced | `0.14.0` |
| wgpu | `27.0.1` |
| pdfium-render | `0.9.4`，`pdfium_latest` + `thread_safe` |
| PDFium 脚本默认版本 | `7881` |
| Windows 默认图形后端 | `WGPU_BACKEND=dx12` |
| 实际选中的 GPU adapter | 未单独记录，不能把驱动列表当作实际 adapter |
| 主显示器 | `3840x2160` 物理像素 |
| 主工作区 | `3840x2058`，原点 `(0,0)` |
| 探针有效缩放 | `1.75`；`1200x800` 逻辑窗口对应 `2100x1400` 物理像素 |
| GPU | Intel UHD Graphics 770 `31.0.101.3959`；NVIDIA RTX 3090 `32.0.16.1714` |

完整环境记录见证据目录 `environment-fingerprint.txt`。

### 1.3 测试样本

| 样本 | 几何与页数 | 字节 | SHA-256 |
|---|---|---:|---|
| `tests/fixtures/sample.pdf` | 3 页，全部 `612x792 pt`，rotation 0 | 仓库 fixture | `15941b2533d490ab8e15c834ef74a336794adf6f51d1e674d9e1eaea590d2a07` |
| `test doc.pdf` | 222 页，全部 `1133.86x637.79 pt`，rotation 0 | 150,504,892 | `930f7d923e2989a2d887e6cf645f0f8709aba48523a3b6444e8d3894cb950958` |
| `samples/mixed-geometry.pdf` | 12 页，交替 `612x792` / `792x612 pt`，rotation 0 | 4,953 | `7b2ef4fac81d0374095e42235dcd7dc08eacc1a3452e798e3a4a784f098bff4f` |

`sample.pdf` 的副本与仓库 fixture 哈希一致。混排样本由本地 PyMuPDF 1.28.2 生成，只包含文字和矩形，用于横竖页几何与性能对照。客户/设计素材仅保留在本机，未上传。

### 1.4 共同验证

以下命令均在仓库根目录执行，使用锁定依赖；逐项退出码见证据目录 `exit-codes.txt`，完整输出见 `logs/`。

| 命令/检查 | 退出码 | 结果与日志 |
|---|---:|---|
| `cargo fmt --check` | 0 | `logs/fmt.log` |
| `cargo test --locked -- --test-threads=1` | 0 | 201 passed；`logs/tests.log` |
| `cargo clippy --locked --all-targets -- -D warnings` | 0 | `logs/clippy.log` |
| `git diff --check` | 0 | `logs/diff-check.log` |
| `cargo build --locked` | 0 | `logs/debug-build.log` |
| `scripts/build-windows.ps1` 独立 Release 包 | 0 | `logs/release-package.log`；含带空格路径的 Markdown 导出 |
| 快照测试 | 0 | `logs/snapshots.log`；需同时启用三个环境开关 |
| 原生放映探针 | 0 | `logs/presentation-probe.log`、`logs/mixed-presentation-probe.log` |
| 小型/大型/混排引擎 benchmark，各 3 次 | 0 | `performance/bench-*.log` |
| 大型/混排 GUI 滚动测试，各 3 次 | 0 | `performance/scroll-*.log`、`scroll-*.trace` |

快照测试实际生成文件名带 `-tiny-skia.png` 后缀。已归集：

- v037 稳定视图 4 张：单页、双页、沉浸、整理。
- v038 转场 30 张：六个方向，各五个时间点。
- dialog 32 张：亮/暗、正常/窄窗口，覆盖导出、压缩、离开、设置、关于等状态。

已人工查看双页 Reader、Organizer、转场中段、窄窗口亮色 Settings，以及原生放映和混排页面。自动测试丢弃窗口 `Task`，因此系统全屏与窗口几何另由原生探针检查。

## 2. 原生行为观察

探针使用隔离 `APPDATA`/`LOCALAPPDATA`，只终止其启动的进程。早期 `PostMessageW` 模拟 Shift 未稳定反映系统修饰键状态；最终脚本改用带短间隔的 `keybd_event`，并保留脚本与日志供复跑。

| 操作 | 观察 |
|---|---|
| 窗口打开第 2 页 | 逻辑 `1200x800` 得到物理 `2100x1400` |
| F5 | 从第 1 页开始；窗口扩展到 `3840x2160`；初入隐藏光标 |
| 移动鼠标 | 光标出现 |
| 空闲约 3.4 秒 | 光标再次隐藏 |
| 放映中 Tab | **已复现差异**：窗口仍全屏，但 `immersive` 被切换，工具栏、侧栏和普通 Reader 留白/适配恢复 |
| Esc | 回到 `2100x1400` 窗口，恢复进入前第 2 页 |
| 窗口态 Right 后 Shift+F5 | 当前页为第 2 页；Shift+F5 从第 2 页开始 |
| 放映中 Right | 进入第 3 页 |
| 再次 Esc | 回到原窗口大小，保留第 3 页 |
| 混排样本 | F5 的竖向第 1 页、Shift+F5 的横向第 2 页、Right 后的竖向第 3 页均按本页尺寸整页居中，无阅读滚动条 |

对应图片：

- `presentation/01`–`09`：3 页 fixture。
- `mixed-presentation/01`–`09`：横竖混排样本。
- `presentation/probe.json`、`mixed-presentation/probe.json`：窗口矩形、图片尺寸和光标状态。
- `presentation.trace`、`mixed-geometry.trace`：首帧和首屏时间。

**后续处置：** 用户已明确确认放映中的 Tab 应被忽略。`d2f5ebc` 在 App 业务入口保护 `ToggleImmersive`、`SetReadingLayout` 和 `SetView`，保留独立订阅，新增 Captured/Ignored、连续 Tab、双页/沉浸入口与 Esc 恢复回归；原探针和截图只作为基线历史证据。

## 3. 性能基线

所有数字来自同一 Release 包、同一机器、同一 PDFium 和隔离配置目录。没有清除操作系统文件缓存，因此这里不宣称冷启动数据；每组第 1 次只是该组首次运行，第 2、3 次可能受热缓存影响。候选阶段应在相同条件下交替重跑，并另行测量冷启动、空闲 CPU/GPU、显存、多显示器和触控板手感。

### 3.1 引擎 benchmark

单位均为毫秒；括号内为三次运行值。

| 样本 | open | 首次搜索 | 渲染 | 文本 |
|---|---:|---:|---:|---:|
| 3 页 fixture | 2.3 (2.1 / 2.3 / 4.1) | 7.5 (9.4 / 7.5 / 6.6) | 8.0 (8.3 / 8.0 / 7.5)，36 tiles | 0.3 / 0.3 / 0.3，567 glyphs |
| 222 页横向大文档 | 12.2 (16.3 / 12.2 / 10.5) | 170.1 (170.1 / 170.1 / 185.2) | 896.9 (890.0 / 912.1 / 896.9)，360 tiles | 160.7 (160.7 / 161.2 / 160.3)，53,476 glyphs |
| 12 页混排 | 2.3 (3.3 / 2.2 / 2.3) | 10.1 (10.0 / 10.3 / 10.1) | 22.1 (22.9 / 20.1 / 22.1)，144 tiles | 0.4 (0.4 / 0.3 / 0.4)，387 glyphs |

大文档和混排样本对 `the` 均为 0 匹配，这是样本内容特征，不能解释为搜索失效。3 页 fixture 对 `the` 为 9 匹配。

### 3.2 GUI 首屏

请求逻辑窗口 `1360x870`，滚动测试 1500 帧。

| 样本/运行 | first view | opened received | first frame drawn | view complete |
|---|---:|---:|---:|---:|
| 222 页 #1 | 399.6 | 442.4 | 452.4 | 516.2 |
| 222 页 #2 | 399.1 | 452.2 | 454.7 | 528.9 |
| 222 页 #3 | 392.3 | 424.1 | 431.2 | 495.5 |
| 混排 #1 | 464.6 | 522.9 | 565.9 | 527.4 |
| 混排 #2 | 479.7 | 554.4 | 557.5 | 578.3 |
| 混排 #3 | 477.0 | 520.3 | 572.7 | 531.8 |

混排 #1 的 `view complete` 早于 `first frame drawn`，是 trace 标记顺序，不解释为画面先于首帧完成。

### 3.3 GUI 滚动、缓存和内存

| 样本/运行 | p50 | p95 | p99 | max | 可见瓦片缺失帧 | at-rest working set |
|---|---:|---:|---:|---:|---:|---:|
| 222 页 #1 | 6.17 | 7.63 | 12.65 | 15.07 | 0 | 257.6 MiB |
| 222 页 #2 | 6.17 | 7.65 | 12.67 | 13.58 | 0 | 256.1 MiB |
| 222 页 #3 | 6.17 | 13.28 | 18.02 | 25.74 | 0 | 237.9 MiB |
| 混排 #1 | 6.19 | 9.49 | 11.43 | 67.25 | 0 | 174.0 MiB |
| 混排 #2 | 6.19 | 9.43 | 11.49 | 14.47 | 0 | 174.2 MiB |
| 混排 #3 | 6.18 | 9.73 | 11.52 | 56.12 | 0 | 170.6 MiB |

- 222 页 #3 的 p95/p99 高于前两次，作为测量波动保留，不隐藏、不“校正”。
- 混排 #1/#3 的最大间隔发生在第 1 帧，属于启动阶段异常点；p50/p95/p99 仍接近。
- 222 页滚动后缓存：72 tiles / 43.0 MiB，预算 48.2 MiB；26 thumbnails；48 text layers / 9,340 glyphs。
- 222 页 at-rest peak working set：307.8 / 307.5 / 313.0 MiB。
- 混排滚动后缓存：31 tiles / 25.0 MiB，预算 26.6 MiB；12 thumbnails；12 text layers / 387 glyphs。
- 混排 at-rest peak working set：196.6 / 196.8 / 193.3 MiB。

## 4. 模块、状态与消息地图

### 4.1 模块职责

源码共 25,760 行。以下行数包含各文件内测试，不等于生产代码行数。

| 模块 | 当前职责 | 主要边界 |
|---|---|---|
| `src/main.rs` | CLI、窗口 settings、平台入口、主题/图标初始化 | 调用 `App`，不拥有文档业务 |
| `src/app.rs`（5,064 行） | 全局状态、Message、update、Task、subscription、跨模块协调、Windows 原生窗口代码 | 当前最大维护瓶颈；UI 反向引用 `App` |
| `src/engine/mod.rs`（1,699 行） | Engine handle、Event/Job/Wanted、请求队列类型 | UI 与 worker 的协议边界 |
| `src/engine/worker.rs`（2,191 行） | 单 PDFium worker、打开/编辑/导入/保存/任务执行 | PDFium 句柄和文档真相留在 worker |
| `src/engine/{text,markdown,table,raster,print}.rs` | 文本、Markdown、表格、位图导出、打印 | 引擎侧内容处理 |
| `src/ui/viewer.rs`（3,498 行） | 布局、滚动、缩放、tile/thumbnail/text 缓存、选择、搜索、放映绘制状态 | Reader 状态与几何所有者 |
| `src/ui/organizer.rs`（1,232 行） | 虚拟网格、source 选择/焦点、拖动预览 | 整理局部交互 |
| `src/ui/sidebar.rs`（1,619 行） | 缩略图侧栏、平滑滚动、跟随 | source↔slot 映射消费者 |
| `src/ui/{chrome,dialog,theme,transition,order,file_drop,wheel_gate}.rs` | 工具栏、弹窗、主题、转场、顺序、拖入、滚轮门控 | 公共 UI 与局部组件 |
| `src/motion.rs`（461 行） | Tween、Spring、WheelScroll 等公共运动算法 | 不拥有业务状态 |
| `src/reading.rs`、`src/preferences.rs` | 阅读记录与偏好持久化 | 本地数据兼容边界 |
| `src/graphics.rs`、`src/trace.rs`、`src/bench.rs`、`src/web.rs` | GPU 纹理、trace、benchmark、外部链接 | 支撑/开发能力 |

### 4.2 权威状态所有者

| 状态 | 当前所有者 | 说明 |
|---|---|---|
| PDF 与已应用编辑 | `engine::worker::Session` | `src/engine/worker.rs:377-408`；单 worker 串行执行 |
| UI 文档信息与渲染缓存 | `Viewer` | `src/ui/viewer.rs:120-163` |
| 编辑历史与期望 source 顺序 | `EditHistory.present` | `App.edits`；`src/app.rs:481-484` |
| 拖动中的显示预览顺序 | `App.order` | 尚未提交给 worker |
| 已加载的 Viewer 物理顺序 | `App.viewer_order` | 编辑完成后与 `edits.current().order` 对齐 |
| Reader 当前阅读页 | `Viewer::current_page()` | `src/ui/viewer.rs:544-551`；35% 视口规则，双页保留同行阅读页锚点 |
| Organizer 焦点与选区 | `organizer::State` | source ID 存储；`src/ui/organizer.rs:35-115` |
| 页码框字符串 | `App.page_input` | 显示/编辑数据，不是阅读页权威 |
| 放映前快照 | `PresentationState` | 保存 view mode、immersive、阅读位置；`src/app.rs:87-92` |
| 后台任务协调 | `App` busy/pending + `Queue`/`Session.job` | `src/engine/mod.rs:247-284`；worker 执行 |
| 阅读记录 | `reading::Store` | 身份为 canonical path + 文件长度 + mtime nanos；最多 100 条；`src/reading.rs:30-91` |
| 动画 | `App` 持会话/转场，widget 持局部态 | 公共算法在 `src/motion.rs` |

### 4.3 消息与 update 顺序

`App::update` 的顺序必须保留（`src/app.rs:1637-1657`）：

1. `Message::Animate(_)` 直接进入 `handle` 并早返回。
2. 普通消息先记录 `viewer.current_page()`。
3. `drain()` 先取引擎事件。
4. `handle(message)` 处理当前消息。
5. `sync()` 合并 Reader/Organizer/sidebar 的 `Wanted`，经 `last_wanted` 去重后发给 worker。
6. 若阅读页变化，刷新页码框并让侧栏 reveal 对应 source。
7. `Task::batch([produced, task])`。

关键调用链：

- 打开：`open → Engine::open → worker::Session → Event::Opened → present → 重置 order/edits/viewer_order → 可选恢复阅读记录`。
- 编辑：`commit_edit → EditHistory → start_engine_edit → worker rebuild → Event::Edited → Viewer/order/viewer_order 对齐`；undo/redo 复用同一路径（`src/app.rs:1144-1240`）。
- 保存：`Save/SaveTo → Engine::save → save_current → Event::Saved → 清 dirty/重置身份基线`（`src/app.rs:2109-2177`；`src/engine/worker.rs:782-804`）。
- 阅读记录：只在打开/切换/关闭和正常退出路径调用 `save_reading`；脏文档、busy、抑制状态不写（`src/app.rs:795-848`）。
- 导航：Sidebar/Organizer/GoTo 经 source↔slot 映射进入 `Viewer::go_to_page/go_to`，再 sync/follow。
- 搜索：`find.id` + doc ID 验结果；估算：doc ID + `estimate_revision` 验结果（`src/app.rs:2879-2935`）。

## 5. 分级发现

“疑似”表示静态证据支持风险，但本轮没有构造可复现失败；“已复现”表示有基线观察；“现有测试保护”只表示仓库已有断言，不能替代本轮测试结果。

### P0：数据、正确性与稳定性

**没有已证实 P0。**

#### P0-1（疑似）SaveAs 返回路径缺少文档令牌

- 证据：`SaveAs` 只为弹窗捕获当前文档路径/文件名，结果消息只有 `SaveTo(PathBuf)`；`SaveTo` 仅检查当前有文档且不 busy（`src/app.rs:2132-2177`）。同文件 `DialogDestination` 则携带 doc ID 和 serial 并校验（`src/app.rs:2340-2378`）。
- 影响：文件选择期间若切换文档，迟到的路径可能被用于当前文档；存在错存风险。worker 还用 `dest != self.info.path` 的字面比较决定是否走同路径替换（`src/engine/worker.rs:782-795`），路径别名可能绕过同源重开路径。
- 处置：阶段 1 加“旧 SaveTo 晚到”保护测试；阶段 5 增加文档/dialog serial 与 canonical `same_file` 判断；阶段 8 修正同文件/不同目标分支并补 Windows 路径别名回归。当前未再发现可复现的错存路径。

### P1：扩展与维护瓶颈

#### P1-1（已复现）放映与沉浸状态可形成非预期组合

- 证据：独立 `escape` subscription 忽略 capture status，把无修饰 Tab 映射为 `ToggleImmersive`（`src/app.rs:3401-3419`）；`handle(ToggleImmersive)` 只检查弹窗（`src/app.rs:1766-1782`）；`view_at` 按 `immersive` 决定工具栏、侧栏和留白（`src/ui/mod.rs:123-258`）。
- 影响：放映中 Tab 会恢复普通 UI，而窗口仍全屏；两个状态维度缺少明确转换规则。
- 处置：阶段 1 保留探针与观察值；阶段 2 搬放映协调时不改行为；用户确认后由 `d2f5ebc` 在 App 消息入口忽略放映态 `ToggleImmersive`、`SetReadingLayout`、`SetView`，回归覆盖双页、沉浸入口和 Esc 恢复。

#### P1-2（疑似）巨型 App 与 UI 反向依赖

- 证据：`App` 状态集中在 `src/app.rs:471-529`，`handle` 从 `1659` 延伸至 `2681`；`src/ui/mod.rs:27-28` 直接依赖 `App`/`Message`，organizer/sidebar 等也引用 App。
- 影响：新增功能容易触碰全局状态和视图；测试与推理成本高。
- 处置：阶段 2 先搬放映和 Windows 窗口代码，再按完整消息族迁移；阶段 6 只收敛真实共享 UI，不机械拆文件。

#### P1-3（疑似，现有测试部分保护）三种顺序和导航入口分散

- 证据：`App.order`、`edits.current().order`、`viewer_order` 分别代表预览、期望和实载顺序（`src/app.rs:481-484`）；映射在 `1085-1098`，编辑完成在 `2793-2802` 对齐。现有拖拽/链式编辑测试位于 `src/app.rs:4791`、`4846`、`4900`。
- 影响：source 身份在重排、删除、撤销和导航间容易被 slot 混淆；当前阅读页缺少统一会话查询入口。
- 处置：阶段 3 已复用 `Viewer::current_page()` 和现有映射，建立唯一阅读页查询路径与显式导航请求；没有重写成熟文档核心。当前规则见 `docs/ARCHITECTURE.md` 第 2–4 节。

#### P1-4（疑似，现有测试部分保护）busy/pending 编辑状态依赖无任务 ID 的完成事件

- 证据：`pending_edit_previous/animation/focus/selection` 与 `document_busy` 分散在 `src/app.rs:511-518`；`Event::Edited`、`Imported`、`Progress`、`Exported`、`Extracted`、`Compacted`、`Printed`、`JobFailed` 不都携带文档/请求 ID（`src/engine/mod.rs:119-196`）；处理集中在 `src/app.rs:2753-3047`。失败回滚已有测试 `src/app.rs:4423`。
- 影响：串行 worker 和 UI busy 规则是当前安全网；晚到结果、重试或换文档时的归属需要显式验证。
- 处置：阶段 1 补旧文档事件；阶段 5 已实现请求族/kind 与当前 owner 匹配，`PendingJob` 保存请求、文档、kind 与路径；未知或过期结果不再推进新任务。阶段 8 最终复审另修复栅格导出完成事件的 kind 匹配。

#### P1-5（疑似）`Opened` 没有打开请求令牌

- 证据：`Event::Opened(Arc<DocInfo>)` 无请求 ID（`src/engine/mod.rs:120-136`）；接收方无条件 `opening = None` 并替换当前 Viewer（`src/app.rs:2687-2751`）。
- 影响：单 worker 串行降低概率，但快速连续打开时，旧打开结果可能短暂成为当前 UI 文档。
- 处置：阶段 1 增加可注入的晚到事件测试；阶段 5 已加入打开请求令牌与当前 owner 校验，旧 `Opened` 不能替换新文档；Save/SaveAs/SaveTo 与关闭/切换在打开期间也被明确拦截，见阶段 8 回归测试。

### P2：明显重复或结构不合理

#### P2-1（疑似）Reader 与公共滚轮运动重复

- 证据：`Viewer::WheelMotion` 自行实现双轴临界弹簧（`src/ui/viewer.rs:105-110,595-684`），公共 `motion::WheelScroll` 实现单轴同参数算法（`src/motion.rs:4-51`）。
- 影响：调参、边界回弹和停止阈值需要两处同步；但目前没有实测证明合并会更快。
- 处置：阶段 6 先比较行为和测试，再决定是否复用；没有测量依据时保留。

#### P2-2（疑似）工具栏按钮/悬停/tooltip 重复拼装

- 证据：`tool`、`window_tool`、`operation` 分别组装相同尺寸、样式、hover_area 和 tooltip（`src/ui/chrome.rs:489-624`）。
- 影响：相同视觉语义的按钮状态调整需要多点修改。
- 处置：阶段 6 已将 `chrome::tool` 与 `window_tool` 收敛到 `icon_tool`，保留各自颜色与消息语义，并用 v038/dialog 快照核对；动画 frame 判断提取为 `needs_animation_frames`，调度时序未改。

### P3：局部可读性与 API 一致性

#### P3-1（疑似）宽度参数被忽略

- 证据：`theme::edge(_width)`、`chrome_height(_width)` 返回常量，`content_top(width)` 又把 width 传入这些常量函数（`src/ui/theme.rs:30-40`）。
- 影响：API 看起来响应式，实际不响应；后续维护可能误判。
- 处置：阶段 6 结合真实响应式需求删除无用参数或实现；不把“数字相同”当成语义相同。

## 6. 阶段 1 必须补上的保护

以下用例在生产代码保持不变时先落地；已知差异单独记录，不把待确认修复混入测试提交。

1. 双页手动缩放 → Tab → Shift+F5 → End → Esc，断言开始页、结束页、双页、缩放、fit、沉浸和阅读位置恢复。
2. 重排后的 Organizer 多选，断言只有 focused source 决定 Shift+F5 起播，选区本身不导航。
3. 弹窗/文本框内 Tab 与 Escape：记录 capture status、消息和最终状态。
4. 放映中 Tab：阶段 1 先保留可复现观察值；用户确认后由 `d2f5ebc` 改为忽略并更新保护测试。
5. 旧文档的 Tile/Text/Search/Estimate/Saved/Progress 晚到；重点验证无 ID 事件。
6. 拖动预览重排期间导航；松手只提交一次，source 关联不串位。
7. 删除当前页 → 相邻页 → undo，断言 source 身份和最终位置，而不只断言页码。
8. 放映中 toast 隐藏。
9. 复用现有编辑、导入、保存失败、切换文档、旧搜索和过期估算测试，避免重复造用例。

## 7. 未验证与延期项

- 未清空 OS 缓存，未做严格冷启动；候选阶段补测。
- 未单独记录实际 wgpu adapter；不能把 DX12 设置等同于实际 adapter 证据。
- 未测空闲 CPU/GPU、显存、多显示器、macOS 和物理触控板手感。Windows 顶部手势已在 175% DPI 下用真实输入覆盖宽/窄布局、普通/最大化、拖动、边角缩放、系统快捷键和放映上沿；这不等于多显示器或所有 DPI/设备验收。
- 混排样本覆盖 0° 横竖页，不覆盖非零 CropBox、UserUnit、MediaBox 异常和 90°/180°/270° 旋转；阶段 7 用已知几何真值补测。
- SaveTo 令牌、Opened 令牌和无 ID 完成事件已在阶段 5 按请求/文档/路径/家族修复；阶段 8 另修复打开期间保存与栅格导出完成归属，相关回归用例见 `docs/REGRESSION_BASELINE.md`。
- 阶段 5 后续：上述打开/作业/编辑归属风险已按 request ID 与文档/路径/家族修复；保存失败、内容链和原子发布已有回归用例，详见 `docs/ARCHITECTURE.md` 第 6 节。
- 放映中 Tab 的基线差异已由用户确认修复；当前候选在放映全程忽略 Tab，并阻止排队的布局消息破坏放映状态。
- 阶段 6 后续：`chrome::tool` 与 `window_tool` 已收敛到 `icon_tool`，保留各自颜色与消息语义；动画 frame 判断提取为 `needs_animation_frames`，调度时序未改。缺少测量依据，仍保留放映翻页的双 `sync()` 和 Reader 独立滚轮运动。详见 `docs/ARCHITECTURE.md` 第 7 节。
- 阶段 7 后续：增加五页确定性几何 fixture 和标注准备文档；验证 CropBox、四向旋转、混合页尺寸、严格页命中、source 覆盖层与零新增瓦片，但没有实现标注 UI、存储或生产绘制入口。详见 `docs/ANNOTATION_READINESS.md`。

## 8. 阶段 8 最终复审结论

- 自动检查：`cargo fmt --check`、235 项测试、Clippy `-D warnings`、`git diff --check`、Debug 构建和独立 Release 包全部退出码 0。Clippy 仅有文件系统 incremental hard-link 警告。
- 最终修复：栅格 `Exported` 的 busy 泄漏、打开期间保存/关闭/切换、Save As 同文件分支与路径别名。三项均有先失败后通过的回归测试，修复集中在 `1d37ab4`。
- 独立静态复审：未发现新增阻断回归。遗留中等风险为同文件发布成功后两条重载路径均失败时可能保留空占位文档；该路径来自基线，现有测试只覆盖单次发布/重载失败，未注入双重失败。最终报告首页将其列为待处理风险，不在本次候选中宣称已覆盖。
- 快照：v037 4、v038 30、dialog 32，共 66 张。跨进程字面比较 17/66 一致；其余 49 张差异全部限于临时 fixture 文件名中的 PID，遮蔽该标签后 66/66 逐像素一致，没有发现布局或绘制回归。
- 原生探针：普通样本与混合几何各 9/9 帧逐像素一致，覆盖 F5、光标移动/空闲画面、Tab、Esc、Shift+F5、Right 与窗口还原。最终环境无法使用桌面 `BitBlt`，改用 `PrintWindow` 和窗口消息；全局光标可见性标志不能作为最终断言，保留初步真实输入探针的观察。
- 性能：最终 30 次交替运行与数值表见 `docs/REFACTOR_REPORT.md`。这些是温缓存/混合缓存数据，不替代冷启动、空闲 CPU/GPU、显存、多显示器和触控板实测。

最终候选指纹、证据目录、已知差异和用户验收表统一见 `docs/REFACTOR_REPORT.md`。阶段 8 没有把待产品判定的 Tab 行为混入重构修复；后续用户确认后，该行为修复与其余四项复审修复均独立提交。

## 9. 候选版复审后的最终结论

- 五项修复分别提交为 `315f917`（源 PDF 导出保护）、`196f961`（事务性替换打开）、`1f73f72`（临时文件独占所有权）、`d2f5ebc`（放映输入隔离）、`c651c13`（Windows 顶部手势与系统最大化状态）。
- 最终自动检查为 243 passed、0 failed；格式、严格 Clippy `-D warnings` 与 `git diff --check` 通过。Clippy 仅有文件系统 incremental hard-link 缓存回退提示。
- Windows 真实输入探针在本机 168 DPI（175%）下通过紧凑 `1200x800` 与宽版 `1600x900` 矩阵：七类顶部背景分别完成普通→最大化→还原，跨区域最大化/还原、窗口按钮、Win+Up/Down、快速连续切换、背景拖动、右下角缩放和放映上沿隔离均通过；图标/提示与实际 `IsZoomed` 一致。
- 探针没有覆盖多显示器、其他 DPI、触控板或用户手工拖放；同文件发布成功后双重 reload 失败仍是基线遗留中等风险。最终包指纹和复验路径见 `docs/REFACTOR_REPORT.md`。
