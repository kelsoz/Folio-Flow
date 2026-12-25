# Folio Flow 架构

- 更新日期：2026-11-29
- 基线：`550a5edfd05ea57031a622e7b325185a4b8f54e7`
- 重构分支：`refactor/architecture-20261129`
- 范围：正式 Rust + Iced 应用；不含 Rune/WebView 实验
- 当前进度：阶段 0–8 已完成；候选版复审与 Windows 窗口手势修复已合并，当前运行时代码为 `c651c13`，本地候选包、243 项测试与实机证据见 `docs/REFACTOR_REPORT.md`

## 1. 模块边界

| 模块 | 职责 |
|---|---|
| `src/main.rs` | CLI、平台入口、图形/字体初始化、启动 `App` |
| `src/app.rs` | 全局状态、`Message`、update 顺序、跨文档协调 |
| `src/app/presentation.rs` | 放映会话、起止、翻页、光标计时与放映按键 |
| `src/app/native_window.rs` | 原生窗口句柄、边框、DWM、Windows 命中测试与 macOS 圆角 |
| `src/app/file_dialog.rs` | 文件弹窗、栅格估算、选项校验与导出目标分发 |
| `src/app/navigation.rs` | 当前阅读页查询、source/slot 目标解析与导航表现 |
| `src/engine/` | Engine 协议、单 PDFium worker、打开/编辑/保存/导出/搜索 |
| `src/ui/viewer/` | Reader 布局、滚动、缩放、缓存、选择、搜索与放映几何 |
| `src/ui/organizer.rs` | 整理网格、source 焦点/选区、拖动预览 |
| `src/ui/sidebar.rs` | 缩略图、书签、平滑滚动与跟随 |
| `src/ui/{chrome,dialog,theme,transition,order,file_drop,wheel_gate}.rs` | 公共 UI、转场、页面顺序、拖入与滚轮门控 |
| `src/motion.rs` | Tween、Spring、WheelScroll 等公共运动算法 |
| `src/reading.rs`、`src/preferences.rs` | 本地阅读记录与偏好 |
| `src/{graphics,trace,bench,web}.rs` | GPU 纹理、trace、benchmark 与外部链接 |

UI 仍可引用 `App`/`Message`；当前重构不引入新的依赖方向或消息层。

## 2. 页面身份与三种顺序

`PageOrder` 是 source 与 Viewer slot 的双向映射。以下三种顺序同时存在，不能互换：

| 顺序 | 所有者 | 含义 | 写入时机 |
|---|---|---|---|
| 显示预览 | `App.order` | 缩略图和整理网格当前的显示顺序，包含尚未提交的拖动预览 | 拖动预览；编辑完成或失败后与编辑历史对齐；新文档/保存成功后重置 |
| 编辑期望 | `App.edits.current().order` | 编辑历史当前状态期望的 source 顺序 | undo/redo、旋转、删除、重排提交、导入 |
| 已加载物理顺序 | `App.viewer_order` | Viewer 当前瓦片、文字、缩略图和物理 slot 实际代表的 source 顺序 | 新文档/保存成功重置；`Event::Edited` 完成后与编辑期望对齐 |

约束：

1. **source 只在当前文档及其编辑基线内稳定。** 打开新文档时三者重置为 identity；成功保存后三者也重置为 identity，因为 worker 的 source 基线重新编号。保存保留 `DocInfo.id`，所以文档 ID 不能单独标识 source 编号基线。
2. **Reader 导航遇到 source 时只查询 `viewer_order.slot_of`。** 不能使用 `App.order` 或编辑期望顺序。拖动预览可能领先于 worker，编辑请求进行中三者可能暂时不同。
3. `PageOrder::source_at(slot)` 为显示场景保留 slot 回退；`slot_of(source)` 返回 `Option`。`navigation::Destination::Source` 必须经后者解析，缺失 source 不执行导航，不把 source 当作 slot。
4. Organizer 选区和焦点保存 source；Viewer 文本选区保存物理 slot 与页内坐标；编辑完成替换文档时会清理 Viewer 选区。三者用途不同。

## 3. 阅读位置与状态所有者

| 数据 | 所有者 | 说明 |
|---|---|---|
| 权威阅读页 | `Viewer::current_page()` | 35% 视口规则；双页仅在同一行内保留右页阅读锚点 |
| 会话阅读页入口 | `App::current_page()` | 唯一委托到 `Viewer::current_page()` 的 App/UI 查询入口 |
| 当前阅读 source | `App::current_source()` | 用 `viewer_order` 转换当前阅读 slot |
| 页码框字符串 | `App.page_input` | 显示和输入数据，不是位置权威 |
| Organizer 焦点/选区 | `organizer::State` | source ID；选择变化本身不导航 |
| Reader 文本选区 | `Viewer.selection` | 物理 slot Anchor 与坐标 |
| 搜索目标 | `Viewer` matches/current/origin | 异步结果揭示并保留目标矩形 |
| 放映恢复快照 | `presentation::Session::Restore` | 进入前 view mode、immersive 和阅读位置；不是实时位置 |
| 转场快照 | `ui::transition::Transition` | source 键控的几何/图像快照 |

普通 `App::update` 顺序保持不变：

1. `Message::Animate(_)` 直接进入 `handle` 并早返回。
2. 记录更新前的 `current_page()`。
3. `drain()` 先处理引擎事件。
4. `handle(message)` 处理当前消息。
5. `sync()` 合并 Wanted，经 `last_wanted` 去重后发给 worker。
6. 阅读页变化时刷新页码框；侧栏通过 sidebar_follow_source 跟随显式跳页目标或正常阅读页，手动缩略图点击不改变侧栏偏移。
7. `Task::batch([produced, task])`。

`sync` 与阅读页观察只更新 Wanted、页码和侧栏跟随，不反向创建导航请求。

## 4. 导航请求

`src/app/navigation.rs` 用两个维度表达显式导航：

- `Destination::LoadedSlot { page, top }`：目标已经是当前 Viewer 物理顺序中的 slot，可带页内位置。
- `Destination::Source(source)`：稳定 source，只经 `viewer_order.slot_of` 解析。
- `Effect::Immediate | Smooth | Present`：立即定位、Reader 平滑滚动、放映整页适配。

`App::navigate` 是这些显式请求的唯一分发点，最终仍调用原 Viewer 方法。视图切换、转场清理、选区清理和焦点任务保留在各入口适配层，没有借重构改变时序。

| 入口 | 目标 | 表现与保留行为 |
|---|---|---|
| 页码框提交 | LoadedSlot，一基页码减一 | 先进入 Reader，再立即定位；随后刷新页码并聚焦文档 |
| 书签/outline | LoadedSlot | 先进入 Reader，再立即定位 |
| PDF 页内链接 | LoadedSlot + top | 先进入 Reader、清空选区，再定位并保留页内偏移 |
| 侧栏缩略图 | Source | Reader 中平滑滚动；Organizer 中先发生视图转场再立即定位 |
| Organizer 双击 / Enter | Source | 先进入 Reader，再按已加载顺序立即定位 |
| 编辑完成后的 Reader 焦点 | LoadedSlot | 使用编辑期望中的焦点 slot；基线删除当前页仍回到首个幸存页 |
| 放映起播 | Reader 当前 LoadedSlot；Organizer 焦点 Source，缺失时回退当前 LoadedSlot；F5 为 slot 0 | `Effect::Present`，保留原单页整页适配、窗口 Task 与恢复快照 |
| 放映翻页 / Home / End | LoadedSlot | `Effect::Present`；Esc 保留末页，Organizer 恢复时选中并 reveal 对应 source |
| 搜索 | Viewer 可见匹配或视口顶部页与结果矩形 | `begin_search` 优先保留仍在视口内的当前匹配，否则从 `page_at(scroll_y)` 的视口顶部页开始；不等同于 35% 规则的阅读页。结果由 Viewer 异步揭示，不经缩略图导航 |
| 被动滚动 / 滚轮 / 平移 | 无显式 Request | 只改变 Viewer 位置；外层更新观察页码并跟随侧栏 |

`change_view` 从 Organizer 返回 Reader 时仍会先定位原焦点 source，随后入口可定位自己的目标。这是现有 Magic Move 行为，阶段 3 未修改。

侧栏缩略图按下时停止侧栏自身的滚轮动画；点击时停止剩余惯性并保留当前偏移（包括部分可见缩略图）。正文平滑跳页期间，侧栏跟随逻辑使用 Viewer::navigation_page 的确定目标，而非途中可见的临时页。外部页码定位仍自动揭示目标，普通正文滚动仍自动跟随当前页。

## 5. 输入分发

键盘固定按“弹窗 → 放映 → 共享文档快捷键 → F5 → 当前视图”消费；Reader / Organizer 的 Ctrl+O/P/E/B/F 统一进入 `document_shortcut` 和既有业务 Message。查找打开后的 F3 / Ctrl+G / Enter 复用 `FindStep`，Organizer 仍保留先切 Reader 的前置步骤；Reader 的 Ctrl+0 复用 `ZoomReset`，Organizer 的同键仍调整网格尺寸。

独立 `escape` 订阅忽略 capture status，负责 Esc 与无修饰 Tab；App 业务入口在放映中忽略 `ToggleImmersive`、`SetReadingLayout` 和 `SetView`，因此订阅仍可产生消息，但不会改变放映布局。原生 Viewer / Organizer / Sidebar 控件自行维护坐标、capture 与拖动状态。

Windows 顶部可拖动背景由 `ui::chrome::WindowDragArea` 按 Iced 当帧布局统一处理：上方间隙、工具栏外侧、胶囊间距与胶囊内空白共享一个入口，移动达到 4 个逻辑像素才请求 `DragWindow`，同一位置的双击只请求一次系统最大化/还原。子控件先更新并 capture，模态覆盖层保留自己的输入；拖动区不延伸到工具栏下沿之外，也不覆盖沉浸或放映顶部。原生 `WM_NCHITTEST` 只返回普通、非放映窗口的 DPI 缩放边/角，不再返回 `HTCAPTION`，避免同一背景被原生和 Iced 重复处理。

`App.window_maximized` 只是 `window::is_maximized` 的显示缓存。启动、窗口尺寸变化和退出放映后发起查询，结果携带单调 revision，过期结果不能覆盖新状态；最大化按钮只请求 `window::toggle_maximize`。全屏放映与系统最大化是两个独立状态。完整物理输入、上下文、消息和业务动作映射见 `docs/INPUT_DISPATCH.md`。

## 6. 后台任务与文件发布

Engine 为打开、编辑、导入和非估算作业生成单调递增 request ID。事件必须同时匹配请求家族和当前所有者；仅靠文档 ID 或“来了一个完成事件”不足以确认归属。

| 状态 | 所有者 | 匹配与完成规则 |
|---|---|---|
| 打开 | `App.opening: Opening { request, path }` | `Opened` / `OpenFailed` 同时匹配 request 与路径；迟到结果不能清掉新打开请求 |
| 编辑 / 导入 | `App.pending_edit: PendingEdit` | 同一对象保存 request、来源文档、导入标志、回滚历史、动画、焦点和选区；`Edited` / `Imported` 按 request + 家族接收，成功事件的新文档 ID 不等于来源文档 ID；`EditFailed` 还须匹配来源文档 |
| 文件作业 | `App.pending_job: PendingJob` | 保存 request、文档、种类和目标路径；进度、成功和失败匹配 request + kind，并按事件类型校验文档/路径 |
| 打印 | `App.pending_print: (request, doc)` | 独立于编辑/文件作业，不把打印设为 document-busy；系统选择器结果另带文档和 dialog serial |
| 栅格估算 | `dialog.estimate_revision` | 文档 ID + revision；只有当前 PDF 格式估算使用该通道 |

`document_busy()` 只由 pending edit/job 派生，不再维护可分离的布尔值和多个 `pending_edit_*` 字段。文档打开期间另由 `App.opening` 显式阻止关闭、切换、保存和另存，避免请求落到旧文档或留下过期离开状态。编辑失败恢复 `PendingEdit.previous`；保存失败只清当前作业，编辑历史与文档保持可重试。原路径压缩的中间 `Saved` 更新已保存基线，但保留 Compact 所有者直到 `Compacted`。

替换打开是事务性交接：worker 在候选 PDF 成功载入前保留旧 `Session`；失败发送 `OpenFailed` 后继续服务旧文档，App 不清掉旧文档的编辑/作业状态。只有成功载入且没有更新的打开请求时才在 `EXCLUSIVE` 保护下丢弃旧 Session、转移队列所有权并提交新文档；`Exit::Reopen` 本身不再表示立即丢弃旧会话。

`Event::Exported` 只接受当前 Markdown 或栅格导出所有者；request、目标路径和来源文档必须匹配，栅格导出完成后也会清除 `PendingJob`，不会把应用永久留在 busy。

文件输出统一先在目标同目录用 `OpenOptions::create_new(true)` 独占创建隐藏临时文件，`AlreadyExists` 有界换名；只有成功创建者持有清理权，写入、flush、`sync_all` 后再 rename 发布。Markdown、提取、压缩、纯图 PDF 和保存均沿用它。Markdown worker 在创建输出前拒绝目标与源 PDF 同文件，CLI 与 GUI 都受保护。原路径/符号链接同文件检查先比较字面路径，再比较 canonical 路径；另存到不同目标使用原子副本语义并更新 `DocInfo.path`，同一文件（含 `alias/../saved.pdf` 这类路径别名）先关闭/重开 PDFium 文档，再发布临时文件，避免 Windows 文件占用。阅读记录与主题/记忆开关仍使用原 JSON 路径和格式。

编辑完成后，Viewer 以新文档 ID 重键高清瓦片和文字；重排复用未变化 source 的缩略图，旋转刷新变化页，删除/导入保留幸存页缓存。阶段 5 未删除调用链代码，也没有在缺少大批量删除测量时改 `EditState::delete_slots`。

阅读渲染按同页同缩放批处理：小整页不超过 800 万像素，高倍时按相邻瓦片组成有界区域（临时 RGBA 约 24 MiB 上限），可见瓦片先于缩略图发送。Viewer 在停稳后后台分批用 LZ4 无损压缩已缓存 RGBA，每批最多 32 MiB 原始数据；保留图像 ID、解压尺寸和原始 LRU 按字节预算。异步结果按原标签和原图像 ID 校验，滚动动画期间延期，不影响 PDFium 或原文件。

Windows 默认首屏使用 tiny-skia 软件渲染；首个实际文档帧成功呈现后，后台初始化 DX12 设备和管线，窗口线程准备全部 surface 后再交接。读者状态、编辑历史、现有 GPU 丢失恢复路径保持不变；最小化、其他窗口正在打开、点击对话框/查找/文本编辑/标签拖动时延迟交接。初始化失败继续使用 CPU；显式 WGPU_BACKEND / ICED_BACKEND 和截图模式不启用此机制，macOS/Linux 不变。软件渲染路径使用不透明像素直接拷贝、裁剪和遮罩复用、有限区域预览放大及合并损坏区域，避免 CPU 首屏增加不必要的等待。

Windows DX12 默认走透明 HWND 上的 DirectComposition 交换链（`DxgiFromVisual`），界面仍绘制不透明背景，用来避开 DWM independent flip 触发可变刷新率后的黑屏和闪烁。关于 → 隐藏选项里的「可变刷新率兼容」写入 `hidden.json`，默认开启，更改后需重新启动。`WGPU_DX12_PRESENTATION_SYSTEM` 若指定 Visual/Hwnd 则覆盖该开关；DirectComposition 初始化失败时回退到 `DxgiFromHwnd`。

## 7. 公共 UI 与动画所有权

`ui/theme.rs` 拥有 Palette、共享尺寸和样式；`chrome::icon_tool` 合并了文档工具和窗口控制的图标按钮外观、hover 消息、动效样式与 tooltip。`tool` 与 `window_tool` 只保留各自的禁用/激活颜色和消息语义，宽版 `operation` 与 `ui::tool` 因几何或 hover 行为不同暂不合并。

| 动画 / 状态 | 所有者 | 启动与重定向 | frame 请求与终值 |
|---|---|---|---|
| 工具栏悬停 | `App.toolbar_hover_control/amount` | `ToolbarHover` 进入时从 0 开始，切换控件时重置；离开重定向到 0，时长 120 ms | `needs_animation_frames`；`Animate` 写入终值并停止 |
| 弹窗 | `App.dialog/dialog_motion` | `show_dialog` 以 0→1 启动，时长 200 ms；关闭重定向到 0，时长 160 ms | 同上；到 0 后清除 dialog |
| 侧栏 / 查找 / 视图帘 | `App.motion` | `set_sidebar`、`set_find`、`switch_view` 重定向 Spring/Tween | 同上；Tween 最终帧先保持订阅，advance 后提交终值 |
| 视图转场 | `App.view_transition` | 视图切换/编辑入口创建；导航或手动编辑可清理；`Animate` 推进 | 非空即请求 frame；advance 返回 false 时清除 |
| 编辑动画 | `App.edit_animation` | 编辑完成时创建；内容就绪或时长结束后由 `settle_edit_animation` 清除 | active 时请求 frame；`Animate` 推进 |
| 局部整理 / 侧栏动画 | `sidebar_animating`、`organizer_animating` | 对应 UI 入口置位，完成时清零 | 标志为 true 即请求 frame |
| Reader / Sidebar / Organizer 滚动 | 各自 state 内的 WheelMotion | 物理滚轮/门控请求；`Wanted` 或视口变化只同步，不反向导航 | `scrolling()` 为 true 时请求 frame；`Animate` 推进并在需要时 sync |
| 放映光标 / toast 计时 | `presentation::Session`、`App.toast` 等 | 鼠标移动和通知入口 | 独立 `time::every(Tick)`，不依赖 window frames |
| 滚动性能探针 | `App.scroll_test` | 开发入口 | 独立 `window::frames().map(Frame)`，不属于动画订阅 |

`App` 是唯一的 `window::frames().map(Animate)` 订阅者。阶段 6 只把原内联判断提取为 `needs_animation_frames(now)`，没有改变订阅时序。放映翻页仍先 `sync()`，普通 `update` 再 `sync()`；`last_wanted` 对相同文档和完整 Wanted（含 received）去重。新增回归确认重复 sync 不改变请求，但没有删除该次计算：缺少单次输入的同步次数、want 次数和 PDFium 产出对照，保留现有调度。

A/B 只临时改动公共控件半径和弹窗动画时长，用于验证共享调用点与快照，随后恢复，不属于最终视觉调整。悬停态工具栏半径 6→16 时 18/18 快照变化，恢复后 18/18 一致；弹窗时长 200→400 ms 时 200 ms 末帧断言观察到 0.5，恢复后通过。亮暗、悬停/禁用、窄宽工具栏快照和阶段 6 日志位于 `../TEMP/refactor-20261129/run-550a5ed-01/stage-6/`；阶段 8 的最终对照、原生页面/窗口几何和环境限制见 `docs/REFACTOR_REPORT.md`，真实 GPU 手感仍由用户实机验收。

## 8. 已保护与待判定行为

阶段 1–6 的测试覆盖：

- 双页右页、手动缩放、Tab、F5/Shift+F5、End、Esc 与恢复；放映中 Tab 与排队的布局消息被忽略，Esc 仍恢复原布局、缩放、结束页和沉浸状态。
- Windows 顶部背景按真实布局处理拖动/双击，按钮、滑块、输入框、滚动控件、模态和放映上沿不误触；原生只保留普通窗口缩放边角，最大化图标跟随系统状态。
- CLI Markdown 源文件保护、替换打开失败后旧文档可编辑保存、临时文件独占创建与所有权清理。
- 整理重排后多选但仅焦点起播；退出整理保留结束页。
- 预览重排期间双击，source 按未提交的 Viewer 物理顺序定位。
- 侧栏 Reader 平滑滚动与 Organizer Magic Move。
- 链式编辑、导入、删除当前页、undo/redo、链接页内位置。
- source/slot 域名区分、缺失 source 不导航、被动滚动不启动导航。
- 共享快捷键 parity、查找步进方向、数字键同键异义、弹窗 / 放映阻塞。
- 放映滚轮与中键单次消费、Reader 中键平移、侧栏滚轮单目标、拖出后 release 的基线提交行为。
- 迟到打开/编辑/导入/作业结果、错误事件家族、旧文件选择结果不能接管新工作。
- 重排/旋转/删除/导入后的搜索、提取、Markdown、压缩、原路径保存和另存内容链；保存失败保留原文件、编辑、历史和重试能力。
- 工具栏图标控件合并后的点击、窄宽布局、独立悬停；弹窗与悬停动画的起始/中间/最终帧、空闲无 frame 需求、局部动画标志，以及重复 sync 的 Wanted 稳定性。
- 确定性五页几何 fixture：CropBox 偏移、0/90/180/270°、混合尺寸；严格页命中与最近页文字选择分离；source 重排、缩放/滚动/DPI/放映 resize 对齐；旧瓦片回退与覆盖层移动零新增 tile。见 `docs/ANNOTATION_READINESS.md`。

已知差异不在本阶段修复：

- 弹窗 Esc 在 Ignored 状态下可能被两条键盘路径消费；Organizer / Sidebar 失焦不取消拖动。
- 删除当前阅读页后回到第一个幸存 source；undo 后仍停留该页。
- 同文件发布成功后若从目标文件和恢复字节重载都失败，worker 可能保留空占位文档；这是基线遗留风险，现有失败测试未注入该双重失败。再次保存前应重新打开文档，后续修复需独立提交。

详见 `docs/INPUT_DISPATCH.md`、`docs/REGRESSION_BASELINE.md`、`docs/ARCHITECTURE_AUDIT.md` 与 `docs/ANNOTATION_READINESS.md`。

## 9. 阶段索引

| 阶段 | 状态 | 主要产物 |
|---|---|---|
| 0 基线 | 完成 | `docs/ARCHITECTURE_AUDIT.md`、baseline 便携包、快照、trace、性能与原生探针 |
| 1 行为保护 | 完成 | `docs/REGRESSION_BASELINE.md`、高风险回归测试 |
| 2 协调层拆分 | 完成 | presentation、native_window、file_dialog 子模块 |
| 3 页面身份与导航 | 完成 | 本文档、navigation 子模块、显式目标与观察保护测试 |
| 4 上下文输入 | 完成 | `docs/INPUT_DISPATCH.md`、共享快捷键合并与输入消费测试 |
| 5 编辑与后台任务 | 完成 | 请求归属、合并待处理状态、失败路径与原子文件发布 |
| 6 公共 UI 与动画 | 完成 | 共享图标控件、动画所有者表、帧需求判断、末帧/重复 sync 保护与 A/B 记录 |
| 7 标注准备 | 完成 | `docs/ANNOTATION_READINESS.md`、`geometry.pdf`、绝对坐标/严格命中/source 覆盖层/零新增渲染测试 |
| 8 候选交付 | 完成 | Release 候选包、`docs/REFACTOR_REPORT.md`、235 项自动测试、快照/原生/性能对照、用户实测清单与最终复审 |
| 候选复审修复 | 完成 | 源 PDF 导出保护、事务性替换、临时文件所有权、放映输入隔离、Windows 顶部手势与系统最大化状态；243 项测试，提交 `315f917`–`c651c13` |
