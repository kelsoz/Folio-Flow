# Folio Flow 0.5.0 技术债与架构清理清单

> **版本定位**：0.5.0 大版本主题为**性能优化与细节打磨**。在引入下一批重大新功能之前，按本清单逐步清债、建立编译期防错防线，让代码库轻装上阵。
>
> **基线提交**：`49d0636`（2026-12-03 建立）  
> **工程约定**：
> 1. 优先通过 Rust 类型系统与结构设计将隐蔽错误拦在**编译期**（穷举匹配、明确返回值、消除手工同步点）；
> 2. 每次变更显式评估 **macOS 平台耦合度**，凡触及 `#[cfg(target_os = "macos")]` 或原生 macOS 行为的条目，须在 macOS 实机人工回归；
> 3. 避免形式主义重写（例如不为 Iced `view(&App)` 强行引入全套 `ViewModel`/`Props` 胶水层）。

---

## 总览进度表

| 编号 | 类别 | 优先级 | 主题 | macOS 耦合 | 当前状态 |
|---|---|---|---|---|---|
| TD-1A | 架构拆分 | P0 | 拆分 `App::handle`（1,865 行）与 `dialog::view`（883 行） | 低 | **已完成**（395 tests passed） |
| TD-1B | 状态分层 | P0 | 收拢 `App` 26 个零 UI 引用内部字段为 5 个私有子结构体 | 极低 | **已完成**（395 tests passed，`App` 87→66 字段） |
| TD-2 | 状态真相源 | P1 | 消除 `App` ↔ `TabSession` 19 字段重复与手工 `swap_active_tab`，审计跨标签状态 | 低 | **已完成**（397 tests passed，`App` 66→48 字段，`crop` 纳入每标签会话） |
| TD-3A | 并发与事件边界 | P1 | 每标签独立唤醒隔离（消除休眠假唤醒）+ `opening` 切标签守卫一致化与外部打开防丢 | 低 | **已完成**（401 tests passed，`App` 48→47 字段） |
| TD-3B | 打印抗故障隔离 | P1 | 打印快照剥离出标签 worker、缩小全局 `EXCLUSIVE` 锁、进度 toast 增设「取消打印」与慢响应兜底 | **中~高** | **已完成**（406 tests passed，Win/macOS 实机打印与光标均验证通过） |
| TD-ROT / TD-GEO | 统一坐标架构 | P0（插队） | 双类型强隔离（`PageView` 视口态 vs `PaperFrame` 原纸态）：统一管理缩放+旋转+裁切、旋转拖动跟手、旋转动画同步与保存烘焙 | 低 | **已完成**（416 tests passed，含 `Freehand` 补丁，零残留 `PageTransform`，待实机验收） |
| TD-4 | 性能与功耗 | P1 | 消除静止态常驻 300ms `Tick` 磁盘轮询，回归纯事件驱动跨进程通信 | 中~高 | 范围已缩小。同进程合并不再靠它；只剩外部单实例打开。单独做 |
| TD-5 | 性能与内存 | P1 | 全局 PDFium 串行锁下的多标签线程/调度防饥饿，以及 CPU 瓦片预算与 GPU atlas 实测联控 | 中 | **下一项**。先测量，再决定要不要改调度 |
| TD-6 | 交互与一致性 | P2 | 已知边界交互缺陷收敛 + 裁剪(`CropSession`)与标注(`AnnotationState`)混合编辑/撤销一致性核验 | 低~中 | 待规划。裁剪与标注坐标已由 TD-GEO 覆盖 |
| TD-7 | 数据安全兜底 | P2 | 同路径覆盖保存成功后双重重载失败的空占位文档极端恢复 | 极低 | 待规划 |
| TD-8 | 维护与文档 | P3 | `native_window.rs` 按平台拆目录 + 同步架构文档与 Serena 记忆 | **高** | 延后到有 macOS 实机时。不再作为多窗口的前置 |
| TD-9 | 引擎长期限制 | P3 | 重排/删除后 PDFium 页面导入丢失目录级结构（书签/AcroForm/附件）评估 | 极低 | 长期观察 |
| TD-10 | 高阶架构演进 | 架构专项 | 单进程多窗口：活会话拖出、拖入、合并，大 PDF 不重载，脏标签随行 | **极高** | **主体已完成**（2026-12-06，`9a04b78`）。真窗口形变和像素级拖动卡片以后再说 |

---

## 详细条目说明

### TD-1：`App` 巨型结构体与超大函数分层治理
* **背景（已验证）**：重构前 `App` 平铺 85 个字段，`App::handle` 单函数 1,865 行，`dialog::view` 单函数 883 行。
* **拆解策略**：
  * **TD-1A（Phase 1 · 已完成）**：将 `src/app/update.rs` 拆为 `src/app/update/{mod,input,view_nav,document_ops,preferences,window_lifecycle}.rs`，`App::handle` 改为尾表达式直接返回 `Task<Message>`（无兜底 `Task::none()`、无 `_ =>` 通配符）；`dialog::view` 收敛为 12 行穷举派发。
  * **TD-1B（Phase 2 · 已完成）**：将 `src/ui/` 引用次数为 0 的 26 个内部字段收拢为 `WindowRuntime`、`AsyncJobs`、`InteractionState`、`DevProbe`、`ToolbarHover` 5 个私有子结构体（`App` 顶层 87→66 字段，零 UI 改动、零性能开销、395 tests passed）。
  * **TD-1C（并入 TD-2）**：活跃标签字段收拢与 `TabSession` 合并治理。

---

### TD-2（P1 · Phase 3 · 已完成）：`App` ↔ `TabSession` 19 字段重复与跨标签状态串态风险
* **已落地结果（2026-12-04）**：
  * 将 `TabSession` 提升为 `pub(crate) struct TabSession`（纯内部协调字段收窄为 `pub(super)`），`App` 移除 19 个重复平铺字段改为单一持有 `pub(crate) tab: tabs::TabSession`（顶层字段 66→48）。
  * `swap_active_tab`、`stash_active_tab`、`restore_tab_session` 全部收敛为整结构体所有权转移 + `sidebar.tab` 三步同步；`App::is_dirty` 直接委托 `self.tab.is_dirty()`。
  * 核实 `reading_path` 与 `pdf_layout_before_image` 确属全局态；将 `crop: Option<CropSession>` 纳入 `TabSession` 实现按标签独立保留，根治关闭标签时裁剪框泄漏到下一标签的 Bug，并补充 2 条回归测试（397 passed）。

---

### TD-3A（P1 · 已完成）：多标签唤醒隔离与 `opening` 并发守卫
* **已落地结果（2026-12-04）**：
  * `pending` 迁入 `TabSession` 并新增 `active_flag: Arc<AtomicBool>`，移除 `App.pending`（顶层字段 48→47），统一抽取 `spawn_engine_for_tab`，休眠标签彻底 0 假唤醒。
  * 新增 `tab_transition_blocked()`（= `document_busy() || tab.opening.is_some()`，刻意不含 `pending_print`），统一 `select_tab` / `open_in_tab` / `request_close_tab`，修复 `tab_press` 切换被拒误挂 `tab_drag` 且保留已激活加载中标签的拖拽/拆窗能力；切标签自动递增 `jobs.dialog_serial`；外部双击打开忙碌/打开中时自动降级为后台懒加载标签。
  * 新增 4 条并发与边界回归测试（401 passed）。

---

### TD-3B（P1 · 代码已完成，待 macOS 实机冒烟）：打印管线快照剥离、减锁与「取消打印」逃生通道
* **已落地结果（2026-12-04）**：
  * 删除 `Active::Print`、`Event::Printed`、`JobKind::Print`，新增 `engine::PrintEvent` 与全局 `App.print_events` / `print_pending` 通道；`pdf-engine` 仅短暂制备不可变快照（路径或 `Vec<u8>`），打印提交交由独立 `"pdf-print"` 线程执行，彻底脱离标签生命周期（切标签/关标签均不丢进度与完成通知）。
  * 暴露 `worker::exclusive()`：macOS/Linux 打印全程零锁；Windows 将 `StartDocW`/`StartPage`/`EndPage`/`EndDoc`/`AbortDoc` 移出锁外，仅 PDFium C API 调用与 `Drop::close` 持锁。
  * `Toast` 新增通用 `ToastAction`，非 macOS 进度条附带明确文案按钮 **「取消打印」/「Cancel print」**（`Message::CancelPrint`）；点击取消立即置位 `cancel` 并让 UI 脱离卡死驱动；10 秒无进展自动切换慢响应警告，进度恢复自动复原；重复打印拦截时保留进度条与取消按钮。
  * 同步修复 macOS CI 编译与 `dead_code` 预检项（`presentation.rs` `Tween` 路径、`native_window.rs` `macos_custom`、`window_lifecycle.rs` `if !cfg!(target_os = "macos")`、`print.rs` 取消早退），406 tests passed。
* **剩余人工验收**：在 macOS 实机跑一次编译 + `Cmd+P` 冒烟（弹出原生面板、点取消、正常打印、期间切换其他标签不卡顿）。

---

### TD-4（P1 · 0.5.0 性能与功耗重点）：消除常驻 300ms `Tick` 磁盘轮询
* **已验证现状**：
  * `src/app/mod.rs` 的 `App::subscription` 在非测试模式下常驻 `iced::time::every(Duration::from_millis(300)).map(Message::Tick)`，持续轮询 `instances_dir()` 下的外部打开与合并关闭请求文件。
* **影响**：即使应用完全静止无动画、无 toast，进程仍每秒被唤醒约 3.3 次执行消息循环与磁盘检查，影响空闲 CPU 占用与笔记本续航。
* **2026-12-06 范围**：同一进程里的拖出、拖入和合并已经直接转移会话，不再靠这次轮询。`Tick` 还只负责其他进程双击打开、文件关联和旧的跨进程合并。不要把它并进多窗口改动。
* **目标方向**：
  * 调研并替换为系统级事件唤醒（例如 Windows 命名管道/命名事件/自定义窗口消息，macOS 对应单实例通知或目录监听），让静止态彻底回到 0 Hz 纯事件驱动。
* **macOS 耦合**：**中~高**（跨平台 IPC 机制不同，实施后必须在 Windows 与 macOS 双端实机验证多选打开、单实例激活与合并窗口）。

---

### TD-5（P1 · 0.5.0 性能与内存重点）：多标签线程模型、渲染调度防饥饿与显存/内存联控
* **已验证现状**：
  * 每个激活过的标签页各自保有一个 OS `pdf-engine` 线程，但所有 PDFium 调用串行竞争同一把进程级 `worker::EXCLUSIVE: Mutex<()>`。
  * Worker 调度优先级固定为 `Tiles > Text > Copy > Search > Step > Import/Edit > Start(Job) > Thumbnail > Tidy`，持续滚动时搜索与导出作业可能被饥饿。
  * `Viewer` 的 CPU 瓦片字节预算（`tile_bytes`）不直接约束 Iced/wgpu 的 GPU texture atlas 驻留。
* **2026-12-06**：两扇窗口已经共用这一把锁。活会话转移会带走 CPU 图块、缩略图和文本层，不重新解析 PDF；目标窗口的 GPU 纹理仍要重新上传，第一帧可能空白。这次没有改预算或线程。
* **目标方向**：
  * 先在 Windows 上采一组同条件样本：两扇窗口同时滚动两份大 PDF、空闲内存、线程数、搜索或导出是否被滚动饿死。有数字后再决定要不要回收冷标签或合并 worker；
  * 为 `Search` / `Job` 引入有界公平让步（避免持续滚动下彻底饿死）；
  * 显存峰值、白帧时长和多显示器高 DPI 与上面同一批样本，不单独开一轮渲染改造。
* **macOS 耦合**：中（涉及 Metal/wgpu 纹理驻留与触控板连续滚动下的调度手感，建议双端采样）。

---

### TD-6（P2 · 细节打磨）：已知交互边界缺陷 + 裁剪/标注交互一致性核验
* **已记录的基线交互边界**（来源：`docs/ARCHITECTURE.md`、`docs/INPUT_DISPATCH.md`）：
  1. **弹窗 `Esc` 双路径消费**：`Ignored` 键盘事件下 `Esc` 可能同时经过 `key_pressed` 与独立 `escape` 订阅，连续递增两次 `dialog_serial`；
  2. **Organizer / Sidebar 拖拽失焦不取消**：拖拽重排期间窗口失焦未撤回预览态；
  3. **查找框内按 `Tab` 的产品行为判定**：当前查找保持打开但沉浸模式隐藏查找栏，需明确交互规范。
* **待核验的 0.5.0 新功能交叉边界**：
  4. **页面裁剪（`CropSession`）与矢量标注（`AnnotationState`）交互**：核实对已有标注的页面执行裁剪/取消/撤销后，归一化坐标（`NormPoint`）、渲染裁切与 PDF 写回是否完全一致；
  5. **混合撤销时间线（`undo_timeline`）**：核实页面裁剪、旋转、重排与矢量标注交替撤销/重做时的状态一致性。
* **macOS 耦合**：低~中（输入法/快捷键修饰键在 macOS 需简单核验）。

---

### TD-7（P2 · 极端数据安全兜底）：同路径覆盖保存成功后双重重载失败
* **已验证记录**（来源：`docs/ARCHITECTURE_AUDIT.md`）：
  * 同路径原子覆盖保存成功后，若从新目标文件和恢复字节两条重载路径同时失败，worker 可能保留空占位文档。
* **目标方向**：补齐双重失败注入测试与明确的用户提示/安全关闭状态，防止用户在空占位态误触发再次覆盖保存。
* **macOS 耦合**：极低。

---

### TD-8（P3 · 工程维护）：`native_window.rs` 按平台拆目录 + 文档与记忆同步
* **已验证现状**：
  * `src/app/native_window.rs` 共 2,372 行，混含 Windows DWM/子类化、macOS `objc2` 钩子/触控板手势与跨平台 SVG 光标，包含 **66 处**平台 `#[cfg(...)]`。
  * `docs/ARCHITECTURE.md`、`docs/INPUT_DISPATCH.md` 停留在 2026-11-29；Serena `mem:annotation/core` 等记忆尚未收录 `bubble`/`history`/`pdf_sync`/`rasterize`/`image_store`/`clipboard`、`crop`、`tactile`、`frosted`。
* **2026-12-06**：多窗口已经落地，没有先拆这个文件。里面新近加过拖动卡片、命中测试和把目标窗口带到前台。现在拆目录会和这些改动、macOS 验证缠在一起。
* **目标方向**：
  * 将 `native_window.rs` 拆为 `src/app/native_window/{mod,windows,macos,cursor}.rs`（**务必在方便切 macOS 实机编译与验证的窗口期执行**）；
  * 架构记录以 `docs/architecture/multi-document-refactor/transfer-map.md` 和 Serena `tabs_and_window` 为准。`docs/ARCHITECTURE.md` 仍停留在 2026-11-29，拆文件时一起刷新，不单独为文档大改一轮。
* **macOS 耦合**：**高**（必须 macOS 编译 + 实机测试窗口圆角、全屏放映、触控板手势、自定义光标）。

---

### TD-9（P3 · 长期评估）：重排/删除后的 PDF 目录级结构保全
* **背景**：当前纯旋转编辑可保留原文档标题与书签，但重排或删除页面走 PDFium 导入新文档路径，不保证保留目录级书签、命名目的地、AcroForm、签名与附件。
* **定位**：属于 PDF 内核级增强（超越 0.5.0 清理范围），保留观察，待未来有明确产品需求时再专项立项。

---

### TD-10（高阶架构演进专项）：单进程多窗口（`iced::daemon`）与真窗口丝滑拖拽分离

* **产品体验与交互设计原则（已确认）**：
  * **核心交互哲学**：Folio Flow 的核心竞争力是高质感交互——每个细微动作都必须有物理回应；鼠标操作不应简化为单一“点击”，而应拆解为完整的三段式反馈：**悬停（高亮预期）→ 按下（Q 弹微压）→ 保持或拖动（物理跟随/张力形变）→ 松开（落位或弹性归位）**。
  1. **渐进式张力分离 → 真实窗口一步落位（拒绝生硬的“零帧突兀弹窗”）**：
     * 悬停高亮 → 按下 Q 弹 → 栏内横向拖动 FLIP 让位；
     * 拖离标签栏初期进入**张力形变阶段**（类似液体拉伸/吸附张力，兼顾手感与防误触；若此时松手则弹性回弹归位）；
     * 拉过完全分离阈值后断开吸附，**平滑过渡为真实原生窗口**并继续跟随光标一步到位落至桌面目标坐标（以及未来支持拖回另一已有窗口标签栏吸附合并）。
  2. **大型 PDF 零重载瞬切**：分离出的真实窗口直接接管内存中的 `TabSession`（含已解析文档、瓦片/缩略图缓存、当前页码、缩放与滚动位置），避免大文件二次打开与渲染等待。
  3. **未保存编辑无损随行**：彻底消除“脏标签禁止拖出”和跨进程同步妥协，未保存的页面编辑、裁剪、矢量标注与撤销/重做历史随标签直接转移。
* **技术方向定性**：
  * 采用 **单进程 + 主线程事件循环（`iced::daemon`）管理多 `window::Id`** + **三层状态树（`GlobalApp` → `WindowHost` → `TabSession`）**。
  * 不采用“独立后台线程管窗口”（受 macOS AppKit / `winit` 主线程硬约束），也不采用 Chrome 式多进程共享内存渲染（对原生 PDF 工具过度设计）。
  * 顺带可大幅简化 `TD-4`（窗口合并与标签迁移不再依赖跨进程磁盘 JSON 轮询，仅保留外部双击打开 PDF 的单实例入口）。
* **已验证的核心改造成本与技术难点**：
  1. **启动与路由切换**：`src/app/mod.rs` 从 `iced::application` 迁至 `iced::daemon`，消息/视图/订阅按 `window::Id` 路由。
  2. **清理单窗口假设**：全仓 **27 处 `window::oldest()`** 改为显式指定目标 `window::Id`（分布：`native_window.rs` 14、`window_lifecycle.rs` 4、`mod.rs` 3、`document_ops.rs` 3、`presentation.rs` 2、`document.rs` 1）。
  3. **原生窗口钩子多窗化**：`src/app/native_window.rs` 中的单窗口全局静态量需改为按窗口表索引（Windows：`FRAME_SUBCLASS_HWND`、`FRAME_RESIZE_ENABLED` 等；macOS：`PRESENTATION_STATE`、`TRACKPAD_SINK` 等）。
  4. **平台级渐进分离与真窗口接管原型验证**：基于“张力形变 → 完全分离 → 过渡为真实窗口并继续跟手落位”的四阶段状态机，分别验证 Windows（`SetWindowPos` 跟随 / `WM_NCLBUTTONDOWN(HTCAPTION)` 交接）与 macOS（`NSWindow` 位置跟随 / `performWindowDragWithEvent:`）在分离切换瞬间如何无缝衔接首帧与窗口展开动效（且张力形变阶段天然可作为防误触与首帧平滑过渡的缓冲期）。
  5. **性能权衡核查**：多窗口同进程后会共享同一把 `worker::EXCLUSIVE` PDFium 锁，需评估“左右分屏同时快速滚动两份大 PDF”时的流畅度表现（同时评估多窗口共享 `wgpu` 上下文带来的显著内存收益）。
* **前置依赖**：`TD-1B` 与 `TD-2` 已完成。`TD-8` 没有作为前置，也不再补做。
* **macOS 耦合**：**极高**（涉及 `NSWindow` 多窗钩子、触控板手势窗口路由、全屏放映状态隔离，必须双端实机验证）。
* **落地结果（2026-12-06，本地 `9a04b78`，未推远程）**：
  * 同一进程里拖出、拖入已有窗口、合并，都转移同一个 `TabId`、Engine 和已加载 PDF。未保存的页编辑、文字标注、阅读位置和进行中的搜索随会话走。保存或导出进行中时拒绝移动，完成后可以再合并。最后一个标签离开时，进行中的打印跟到接收窗口。
  * 创建失败、超时、提前关闭和迟到回执留下源会话。CPU 图块句柄和字节数在移动后不变。Windows 上拖动卡片可以跨出窗口边缘，落到已有窗口会把它带到前台。用户已手测这套拖放。
  * **留下、不在这次做**：拖出的示意图变成真正的原生窗口；卡片跨过边缘时与界面像素完全一致；GPU 白帧时长、跨屏 DPI、工作集和 p95；macOS 实机。跨进程合并仍按路径重新打开。
  * 日常包：`dist\Folio Flow\Folio Flow.exe`，SHA256 `479ef5c4fc0ae6f8037f430f37d18b0f1b9aa57ef11b867306d16bea950a0fce`。


---

## 会话进度与交接快照（更新于 2026-12-06）

### 1. 本轮已完成落地项（全量 416 tests passed，`fmt` / `clippy -D warnings` / `build-windows.ps1` 全绿）
* **`TD-1A`（Phase 1）**：`src/app/update.rs` 拆为 `src/app/update/{mod,input,view_nav,document_ops,preferences,window_lifecycle}.rs`，`App::handle` 尾表达式穷举返回 `Task<Message>`（无兜底 `Task::none()`、无 `_ =>`）；`dialog::view` 收缩为 12 行穷举派发。
* **`TD-1B`（Phase 2）**：收拢 26 个零 UI 引用内部字段为 5 个私有子结构体（`WindowRuntime`、`AsyncJobs`、`InteractionState`、`DevProbe`、`ToolbarHover`），`App` 顶层字段 87 → 66。
* **`TD-2`（Phase 3）**：建立 `App.tab: TabSession` 单一真相源，消灭 `tabs.rs` 三处 19 行手工同步，将 `crop` 纳入每标签会话并根治关标签裁剪框泄漏，`App` 顶层字段 66 → 48。
* **`TD-3A`**：每标签独立 `pending` + `active_flag` 消除休眠假唤醒（移除 `App.pending`，`App` 顶层 48 → 47）；统一 `tab_transition_blocked()`（含 `document_busy || opening`，刻意不含 `pending_print`）；外部双击打开忙碌时降级为后台懒加载标签不丢文件。
* **`TD-3B`（Win/macOS 实机已验收）**：删除 `Active::Print` / `Event::Printed` / `JobKind::Print`，新增全局 `engine::PrintEvent` 与独立 `"pdf-print"` 快照线程；缩小 `worker::EXCLUSIVE` 锁（macOS 全程零锁，Windows GDI 握手全在锁外）；`Toast` 扩展 `ToastAction`，非 macOS 进度条提供 **「取消打印」/「Cancel print」** 按钮与 10 秒慢响应警告；同步修复 macOS CI 编译与 `dead_code`（`presentation.rs` `Tween` 路径、`native_window.rs` `macos_custom`、`window_lifecycle.rs` 运行期 `if !cfg!(target_os = "macos")`、`print.rs` 取消早退）。
* **`TD-ROT / TD-GEO`（代码已完成，待实机综合验收）**：
  * 彻底删除二义性 `PageTransform` / `PaperSpace`，拆分为编译期不可混用的 **`PageView`（视口态：缩放 + 旋转 + 裁切）** 与 **`PaperFrame`（纯原纸态）**；
  * 修复 `iced 0.14` 中 `frame.with_clip` 在 `frame.rotate` 内清空变换矩阵导致的区域文本未旋转与动画失步，拆分 `*_unclipped` 并将 Reader/侧栏/编排网格旋转动画标注迁至 PDF 图片之上的 Layer 2 独立图层同帧旋转；
  * 修复旋转页 8 向缩放与 4 角旋转光标方向、旋转页拖动乱飞、跨不同旋转页拖动朝向保持、`Freehand` 拖动崩溃与自转烘焙；
  * 统一 `Annotation::baked(turns, crop, baked_page_points)` 与 `text_highlight_pages`，解决页面裁切后标注漂移与撤销裁切还原（同步覆盖 `TD-6` 中裁剪与标注坐标一致性部分）。

### 2. 已确立的架构与产品共识（后续会话直接沿用，勿重复推翻）
* **编译期防错优先**：优先用 Rust 类型系统拦截隐蔽错误（如 `PageView` vs `PaperFrame`、穷举 `match` 返回 `Task`、删除旧字段强制全仓迁移），避免手工多点同步。
* **macOS 平台耦合显式提醒**：主力在 Windows 开发，每次方案须显式评估 macOS 耦合度；删 `use` 或改方法名前必须全仓检索 `#[cfg(target_os = "macos")]` 块。
* **标注坚持路线 3（0.5.0）**：保持内存矢量层 + `PageView`/`PaperFrame` 原纸模型 + 落盘标准 ISO `/Stamp` 外观 + 无损 JSON 附件；**不走** Illustrator 式实时改写 PDF 内容流；标准 `/Annots` 双向互通留作 0.6.0+ 评估。
* **已讨论但刻意延后的体验构想（0.5.0 先专注清债，不提前写占位代码）**：
  1. **自定义右键菜单**：`Button::Right` 全仓 0 占用，未来立项时建议采用「上段强相关上下文自适应动作 + 下段用户自定义快捷通道」两段式声明注册表；
  2. **旋转文本框双击编辑手感**：现阶段沿用水平原生 `text_editor` 保证中文 IME 稳定，未来可考虑低成本的「梯度 2A：原位旋转虚线锚框 + 160ms 悬浮转正便利贴编辑卡」替代自研斜向文本编辑器。

### 3. 当前待办与下一步接力入口
维护这份清单时，先改总览表的状态，再改对应条目。不要把下面几项并回多窗口提交。

1. **下一项是 TD-5，而且先测量。** 用两份大 PDF 开两扇窗口同时滚动，记下内存、线程，以及搜索或导出会不会被滚动挡住。没有这组数字之前，不回收冷标签，不合并 worker，也不改瓦片预算。白帧和跨屏 DPI 放在同一批样本里看。
2. **TD-4 排在 TD-5 之后，或者等到有 macOS 时一起做。** 它现在只覆盖其他进程打开文件。换成系统事件要同时改 Windows 和 macOS 的单实例入口。
3. **TD-6 的弹窗 Esc、整理栏失焦、查找框 Tab 可以在 Windows 上零散修。** 裁剪和标注坐标不再单列。TD-7 留到下次改保存路径时带上。
4. **TD-8 只在有 macOS 实机的那一轮拆。** TD-9 继续观察。TD-10 不再作为未来项目；未做的只有真窗口形变、像素级拖动卡片，以及 macOS / 多屏 / 白帧这些实机项。
5. **人工仍待做**：macOS 上的多窗口、打印和旋转裁切冒烟；Windows 上 TD-GEO 的综合手感如果还没在当前包上看过，用 `dist\Folio Flow\Folio Flow.exe` 看一次。工作区根目录的临时实施说明不在这次删除。
