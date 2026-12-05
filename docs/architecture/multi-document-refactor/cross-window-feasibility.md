# 跨窗口可行性研究

## 当前 Folio Flow

`src/main.rs::main` 在 GUI 启动前解析 `--new-window`、文件和 CLI 入口，按 `Options::should_reuse_existing_window` 决定是否走 `instance::coordinate_startup_handoff`；`src/app/mod.rs::run` 使用 `iced::application`，一个 `App` 绑定一扇主窗口，多处调用 `window::oldest()`。`window_event` 和 Escape 入口接收 Iced ID 但没有以它路由。macOS 原生菜单有单个命令 sink，`native_window.rs` 有进程级 `PRESENTATION_STATE` 和触控板 sink；Windows 需要检查每 HWND 的子类、拖放、DPI、置顶与注销。

`src/app/tabs.rs::spawn_detached_window` 通过当前 EXE、`--new-window`、路径和可选页码启动新进程。成功返回仅说明进程已启动。脏标签被拒绝拖出。`src/instance.rs::WindowRecord` 记录 PID 对应窗口、HWND、焦点和路径，Windows 启动互斥协调并发打开，路径请求与合并关闭信号经文件投递；`handle_tick` 消费请求。合并先汇集其他实例路径及写关闭信号，再以惰性标签重开。进程间没有活会话交接协议。

新的主应用进程处理逻辑窗口。外部 Explorer/Finder、URL、CLI GUI 打开只投递打开意图与“标签/新窗口”偏好；后台 CLI 导出和 bench 仍可独立。迁移时保留入口协议兼容性，真机验证 Windows 并发启动、macOS Finder 打开和最后一个窗退出。退役用于内部拖出和合并的路径、PID 和关闭信号，禁止对旧进程采用路径重开式合并；跨版本混用需要明确拒绝或引导退出。单主实例的启动与 IPC 改造和具体传输介质须独立验证，当前 Windows 互斥实现不能直接视作 macOS 方案。

## Iced 0.14 证据与验收门槛

以 Cargo.lock 与本机 crates 源码为依据：`iced 0.14.0`、`iced_runtime 0.14.0`、`iced_winit 0.14.1`、`iced_wgpu 0.14.0`。

| 能力 | 已确认的源码行为与影响 |
| --- | --- |
| 多原生窗口 | `iced::daemon` 共用 Program state，`view`、title、theme 可按窗口 ID；`window::open` 返回预分配 ID 和完成 Task，daemon 无默认窗口，最后一个窗口关掉也需显式退出决策。用 `window::Id` 指向实际窗口，集中封装焦点、创建、关闭、原生初始化。 [daemon](https://docs.rs/iced/0.14.0/iced/fn.daemon.html) · [runtime window](https://docs.rs/iced_runtime/0.14.0/src/iced_runtime/window.rs.html) |
| 就绪与错误 | `iced_winit::run` 中原生 `create_window(...).expect("Create window")`；wgpu 的 `Compositor::create_surface` 还通过 `expect("Create surface")` 返回非 Result 类型，初始化 compositor 另有 `Control::Crash` 路径。`WindowCreated` 处理在 renderer/UI 注册后发送 open ack，该 ack 不证明已成功呈现内容。窗口任务返回 `Id`，没有 `Result` 错误通道。事务可覆盖取消、超时、目标关闭及应用层初始化失败；进程级 panic 或 abort 不能靠事务回滚。 [iced_winit 源码](https://docs.rs/iced_winit/0.14.1/src/iced_winit/lib.rs.html) |
| 输入与窗口边界 | `window::events`、`event::listen_with` 带窗口 ID；`window::frames` 丢弃 ID。需要按窗口保留的键鼠/重绘路由、焦点菜单策略、逐 HWND/NSWindow 生命周期和拖动捕获策略。Iced 提供窗口与事件，跨窗口拖拽的命中、捕获、释放及多屏坐标仍需实测。 |
| Widget 与 GPU | `iced_winit::WindowManager::insert` 每窗口创建 surface 与 renderer；`build_user_interfaces` 按窗口 ID 维护 UI 缓存；`iced_wgpu::Renderer::new` 创建自己的 image cache。即使共用 compositor/device，也不保证同一 image handle 对应的纹理在另一个 renderer 可复用。源窗口的 Widget Tree、输入捕获、剪贴板关联、窗口动画与 GPU surface 留在原窗口，目标按会话状态重建。 [窗口管理](https://docs.rs/iced_winit/0.14.1/src/iced_winit/window.rs.html) · [wgpu renderer](https://docs.rs/iced_wgpu/0.14.0/src/iced_wgpu/lib.rs.html) |
| Folio 可复用的数据 | `src/ui/viewer/cache.rs` 用 RGBA 创建 `image::Handle`，并维护缩略图、文本等数据。保留 Viewer 的可复用内容、Engine 与 worker PDF 会话；目标 renderer 可以用同一 handle 上传。DPI、视口、tile scale 等发生变化时，按现有规则补局部渲染，保持阅读锚点。视图模式随会话保留；全屏 OS 状态、恢复矩形及输入捕获按目标窗口重新绑定。 |

**可行性判定。** 单进程、多原生窗口具备 API 和源码基础。完整交付须先在 Win/macOS 验证显式窗口路由、DPI、拖拽与创建失败可恢复。实施阶段优先验证具有结构化失败返回且能拦截 native/surface 错误的窗口宿主方案；如当前 stock Iced 无法达到，比较最小上游修补或受控适配。单纯用超时、预创建或 catch_unwind 均不足以承诺覆盖进程级失败。在通过失败注入前保留阶段性旧功能作为实现边界，正式目标完成时所有内部移动入口均须采用活会话转移。进程崩溃恢复属于独立问题，须明确产品保障范围。

## 上游对照

Chromium 的 `TabStripModel::DetachTabForInsertion(TabHandle)` 取出同一个 `TabModel`，`InsertDetachedTabAt` 将对象移入另一条标签栏。源码区分跨窗转移与 detach-and-delete，并在转移前通知停用、隐藏与解绑。Folio 借鉴稳定句柄、独立窗口投影和显式的生命周期边界。Chromium 还展示了一个逻辑标签模型持有 `WebContents` 的设计可与渲染部署分开。 [TabStripModel 源码](https://github.com/chromium/chromium/blob/main/chrome/browser/ui/tabs/tab_strip_model.cc)

Okular 的 `Shell::TabState` 保有 KPart，`setActiveTab` 将它的动作重新接到窗口工具栏和侧栏，适合作为窗口重绑的参考。该证据只支持窗口内投影，不据此声称 Okular 支持同样的跨窗转移。 [Shell 源码](https://github.com/KDE/okular/blob/master/shell/shell.cpp)

Folio 的 UI 协调层持有会话和编辑权威。渲染后端只有文档会话句柄、代次、请求 ID 与位图/元数据结果。将来采用独立渲染进程时，同一个后端会话仍可服务移动后的标签；窗口归属改变不触发后端 close/open。第一版可维持现有 Engine API 与工作线程，按明确的边界重构，进程隔离和崩溃恢复协议留待独立研究。

## Windows 双窗口探针

使用缓存的 `iced 0.14.0` 与 `iced_winit 0.14.1` 编译独立探针，源码与输出在项目 `TEMP/multi-document-phase3/`。在一个 daemon 进程中依次创建两个隐藏原生窗口，验证窗口 ID 不同、`window::raw_id` 返回两个非空且不同的原生句柄、按 ID 关闭第一窗后还能收到事件并关闭第二窗。两个关闭事件均到达。最后一窗关闭后请求退出的首次运行在 25 秒内未结束，由探针启动脚本回收。指定 tiny-skia 复跑也在两个关闭事件后超时。改为关闭第一窗后、第二窗仍注册时请求退出，进程返回 0。应用最后一窗的退出策略优先在关闭请求阶段完成保存确认，然后直接请求退出，避免依赖最后一窗的 Closed 回执。探针覆盖 Windows 窗口创建及关闭事件路由；未注入创建失败，未包含 Folio Flow 的原生菜单、拖拽、GPU 缓存迁移或 macOS 行为。

## 可恢复创建原型

原型位于项目 `TEMP/multi-document-window-host/`，使用与主项目锁定版本相同的 Iced 系列源码，依赖覆写只在原型清单内。对应用暴露 `try_open → Task<Result<Id, OpenError>>`。winit 将原生创建错误送回应用，在 surface 和 renderer 成功后才注册窗口。窗口宿主通过 fallible compositor 方法接收 wgpu surface 创建错误与能力不匹配、软件 surface 创建和初始 resize 错误。现有 compositor/device 和已注册窗口不参与失败窗口的清理。

| Windows 探针 | 结果 |
| --- | --- |
| wgpu / DX12 | 注入 native 与 surface 创建错误，分别收到 `OpenError::Native`、`OpenError::Surface`，原窗口句柄仍可查询、探针草稿保留、失败窗口未注册、再次创建成功，退出 0。 |
| tiny-skia | 同样的两个注入与重试均通过，退出 0。 |

原生注入位于平台调用的错误分支入口。surface 注入位于已有原生窗、尚未登记窗口映射的位置，通过真实的错误分发分支返回。探针草稿为模拟的应用状态。此次没有诱发真实设备丢失、资源耗尽或 wgpu configure 内部失败；这些路径与 macOS 仍待验证。产品接入前应保留 legacy `open` 的失败语义，去掉按标题注入的测试钩子，并在窗口协调层显式串行化创建请求或改用按 ID 跟踪的待决请求。事务只能在 `try_open` 及产品原生初始化均成功后提交归属变更。

复验使用 PowerShell 7，在源码仓库运行：

```powershell
$probeRoot = (Resolve-Path '..\TEMP\multi-document-window-host').Path
cargo build --offline --locked --manifest-path "$probeRoot/Cargo.toml" --target-dir target
$env:ICED_BACKEND = 'wgpu'
$env:WGPU_BACKEND = 'dx12'
& '.\target\debug\folio-window-host-probe.exe'
$env:ICED_BACKEND = 'tiny-skia'
& '.\target\debug\folio-window-host-probe.exe'
```

产品依赖和源码未切换到该原型。会话归属、跨窗口任务投递及真实未保存 PDF 状态仍需在 Folio Flow 的多窗宿主上做集成验证。
