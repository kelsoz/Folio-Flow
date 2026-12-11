# 输入分发与消费边界

- 更新日期：2026-11-29
- 阶段：4
- 起点：`ae31d4b`
- 范围：正式 Rust + Iced 应用的键盘、鼠标、滚轮与原生控件事件；不含 Rune/WebView 实验。

## 1. 事件入口与优先级

| 入口 | 接收条件 | 产生消息 | 消费顺序 |
|---|---|---|---|
| `App::subscription` → `keyboard::listen()` | 仅未被控件捕获的键盘事件 | `Message::Key` | `App::update` → `drain` → `handle` → `key_pressed` |
| `App::subscription` → `escape` | 忽略 Iced capture status | Esc → `Message::Escape`；无修饰、非重复 Tab → `Message::ToggleImmersive` | 独立于上一条订阅 |
| `App::subscription` → `window_event` | 窗口事件 | 关闭、拖入、尺寸、缩放等 | `App::update` |
| `App::subscription` → presentation mouse listener | 仅放映会话存在 | 鼠标移动 → `Message::PresentationMouseMoved` | 光标空闲计时 |
| Viewer / Organizer / Sidebar 原生控件 | 指针位于控件 bounds；拖动开始后由 capture 继续接收 | `Message::Viewer`、`Organizer*`、`Sidebar*` | 控件先转换坐标、维护拖动状态并 capture，再交给 App 业务处理 |
| `ui::wheel_gate::wrap` | 指针位于侧栏容器 bounds | 按下 → `SidebarStopWheel`；滚轮 → `SidebarWheel` | 捕获并返回，不传给 Reader |

`key_pressed` 的固定优先级为：

1. 模态弹窗：只处理 Esc，其余键不进入文档快捷键。
2. 放映：只进入 `presentation_key_pressed`。
3. `document_shortcut`：跨 Reader / Organizer 的共享业务命令。
4. F5 / Shift+F5。
5. Reader 或 Organizer 的上下文快捷键。

`Message::Escape` 的业务优先级为：退出放映 → 关闭弹窗 → 关闭更多菜单 → 关闭查找 → 清除当前视图选区。`Message::ToggleImmersive` 检查弹窗和放映状态；放映中忽略该消息，`SetReadingLayout`、`SetView` 也在 App 业务入口被忽略，防止已排队的 UI 消息破坏放映的单页与全屏状态。

## 2. 键盘输入表

`Command` 表示 Windows Ctrl、macOS Cmd。所有共享命令都先进入 `document_shortcut`，再进入对应业务 Message。

| 物理输入 | 上下文 | 捕获 / 分发位置 | 消息 | 业务动作 |
|---|---|---|---|---|
| Command+O | 普通阅读 / 整理 | `document_shortcut` | `OpenDialog` | 关闭更多菜单，选择 PDF |
| Command+T | 普通阅读 / 整理 | `key_pressed` | 无独立消息 | 打开欢迎页作为新标签；已有欢迎标签时切回去。Shift+Command+T 仍是重开刚关闭的标签 |
| Command+P | 普通阅读 / 整理 | `document_shortcut` | `Print` | 获取原生窗口句柄并打开系统打印流程 |
| Command+E | 普通阅读 / 整理 | `document_shortcut` | `Export` | 打开导出弹窗 |
| Command+B | 普通阅读 / 整理 | `document_shortcut` | `ToggleSidebar` | 切换侧栏并更新动画目标 |
| Command+F | 普通阅读 / 整理 | `document_shortcut` | `Find` | 先切到 Reader，再打开 / 聚焦查找栏 |
| Command+S / Shift+Command+S | 普通阅读 / 整理 | `document_shortcut` | `Save` / `SaveAs` | 原路径保存 / 另存 |
| Command+Z / Shift+Command+Z / Command+Y | 普通阅读 / 整理 | `document_shortcut` | `Undo` / `Redo` | 编辑历史 |
| Command+R / Shift+Command+R | 普通阅读 / 整理 | `document_shortcut` | `Rotate(1)` / `Rotate(-1)` | 按当前视图选区旋转 |
| F3 | Reader，查找关闭 | `key_pressed` | `Find` | 打开查找 |
| F3 | Organizer，查找关闭 | `organizer_key_pressed` | `Find` | 先切 Reader，再打开查找 |
| F3 / Command+G / Enter | Reader，查找打开 | `key_pressed` | `FindStep(±1)` | 步进搜索匹配；Shift 反向 |
| F3 / Command+G / Enter | Organizer，查找打开 | `organizer_key_pressed` | `FindStep(±1)` | 先切 Reader，再步进匹配 |
| 查找框提交 | 查找打开 | 原生文本控件 | `FindSubmit` | 委托 `FindStep`，使用当前 modifiers 的 Shift 方向 |
| Command+0 | Reader | `key_pressed` | `ZoomReset` | Reader 缩放到 100% |
| Command+0 | Organizer | `organizer_key_pressed` | 无独立消息 | 整理网格恢复默认尺寸 |
| Command+1 / Command+2 | Reader | `key_pressed` | 无独立消息 | 宽度适配 / 整页适配 |
| Command+1 / Command+2 | Organizer | `organizer_key_pressed` | `SetView` | 切到 Reader / Organizer |
| Command+= / Command+- | Reader | `key_pressed` | 无独立消息 | Reader 缩放步进 |
| Command+= / Command+- | Organizer | `organizer_key_pressed` | 无独立消息 | 整理网格尺寸步进 |
| Command+A / Command+C | Reader | `key_pressed` | 无独立消息 | 全选 / 复制当前文字选区 |
| Command+A | Organizer | `organizer_key_pressed` | 无独立消息 | 全选页面 source |
| 上 / 下方向键 | Reader | `key_pressed` | 无独立消息 | 切换上一页 / 下一页（双页按跨页切换） |
| 左 / 右方向键 / PageUp / PageDown | Reader | `key_pressed` | 无独立消息 | 横向滚动 56 px / 纵向滚动一个视口 |
| 方向键 / PageUp / PageDown | Organizer | `organizer_key_pressed` | 无独立消息 | 移动焦点 / 滚动网格 |
| Space / Shift+Space | Reader | `key_pressed` | 无独立消息 | 向后 / 向前滚动一个视口 |
| Space / Shift+Space | Organizer | `organizer_key_pressed` | 无独立消息 | 向后 / 向前滚动 90% 视口 |
| Home / End | Reader | `key_pressed` | 无独立消息 | 文档首 / 末位置 |
| Home / End | Organizer | `organizer_key_pressed` | 无独立消息 | 焦点移到首 / 末页 |
| Enter | Organizer，查找关闭 | `organizer_key_pressed` | 无独立消息 | 焦点 source 有效时切 Reader 并立即定位 |
| Delete | Organizer | `organizer_key_pressed` | `DeletePages` | 删除选中的 source |
| F5 / Shift+F5 | 无弹窗且有文档 | `key_pressed` | 无独立消息 | 从首页 / 当前阅读页或整理焦点起播 |
| 方向键 / PageUp / PageDown / Space / Home / End | 放映 | `presentation_key_pressed` | 无独立消息 | 逐页导航；不执行 Reader 滚动 |
| Tab | 普通阅读 / 整理 / 查找 | 独立 `escape` 订阅 | `ToggleImmersive` | 切换沉浸与 chrome；查找栏的既有边界见第 5 节 |
| Tab | 放映 | 独立 `escape` 订阅 | `ToggleImmersive` | App 入口忽略；页面、全屏、单页与工具栏隐藏状态不变 |
| Esc | 任意上下文 | 独立 `escape` 订阅；Ignored 键盘事件还可能同时走 `key_pressed` | `Escape`，可能另有 `DialogClose` | 按上节优先级关闭或清除选区 |

## 3. 鼠标与滚轮输入表

| 物理输入 | 上下文 | 捕获 / 分发位置 | 消息 | 业务动作 |
|---|---|---|---|---|
| 鼠标移动 | 放映 | presentation listener | `PresentationMouseMoved` | 200 ms settle 后显示光标；空闲 3 秒隐藏 |
| 滚轮 | 放映 Viewer | Viewer widget | `Interaction::PresentationStep(±1)` | 按纵向符号翻一页；capture，不平移、不缩放 |
| 中键按下 | 放映 Viewer | Viewer widget | `Interaction::PresentationStep(1)` | 向后翻一页；capture |
| 中键松开 | 放映 Viewer | Viewer widget | 无 | 只清理拖动状态并 capture，不再次翻页 |
| 滚轮 | Reader，中键平移中 | Viewer widget | 无 | capture 并吞掉 |
| Command+滚轮 | Reader | Viewer widget | `Interaction::Zoomed` | 以指针位置缩放 |
| Shift+滚轮 | Reader | Viewer widget | `Interaction::Scrolled` | 横向滚动 |
| 普通滚轮 | Reader | Viewer widget | `Interaction::Scrolled` | 纵向滚动并启动惯性 |
| 中键按下 / 移动 / 松开 | Reader | Viewer widget | `Interaction::Panned` | 平移；不开始文字选择 |
| 左键按下 / 移动 / 松开 | Reader 页面 | Viewer widget | `Pressed` / `Dragged` / `Released` / `Clicked` | 单双击选择、拖选、链接点击 |
| 左键按下 / 移动 / 松开 | Reader 滚动条 | Viewer widget | `ScrolledTo` | 拖动滚动条；点击轨道跳转 |
| 窗口失焦 | Reader | Viewer widget | 无 | 清理中键 / 选择 / 滚动条拖动，不发布取消消息 |
| 左键按下 / 移动 / 松开 | Organizer 页面 | Organizer canvas | `OrganizerDrag` / `OrganizerClicked` | 移动只预览；松开提交一次；单击选择、双击进入 Reader |
| 左键按下 / 移动 / 松开 | Organizer 滚动条 | Organizer canvas | `OrganizerScrolledTo` | 拖动滚动条 |
| 滚轮 | Organizer bounds | Organizer canvas | `OrganizerScrolled` | 网格滚动；capture |
| 左键按下 / 移动 / 松开 | Sidebar Pages | Sidebar canvas | `SidebarPageDrag` / `SidebarPageClicked` | 移动只预览；松开提交一次；单击导航 |
| 滚轮 | Sidebar bounds | `wheel_gate` 或 Sidebar canvas | `SidebarWheel` | 侧栏滚动；capture，不传给 Reader |
| 任意鼠标按下 | Sidebar bounds | `wheel_gate` | `SidebarStopWheel` | 停止侧栏惯性后继续传给原生控件 |
| 左键按住并移动 | Windows 顶部可拖动背景 | Iced `WindowDragArea`，按当帧真实布局命中 | `DragWindow` | 移动达到 4 个逻辑像素后开始系统拖动；按钮、输入框、滑块、滚动控件和覆盖层先消费自己的事件 |
| 左键双击 | Windows 顶部可拖动背景 | 同一个 Iced `WindowDragArea` | `WindowAction(Maximize)` | 普通窗口最大化，最大化窗口还原；一次双击只请求一次系统切换 |
| 左键按住并移动 | Windows 普通窗口最外侧缩放边/角 | 原生 `WM_NCHITTEST` | 系统 resize hit | 按 DPI 缩放 6 px 边与 18 px 角；最大化或放映时由 Iced/放映画面接收 |
| 左键双击 | Windows 放映画面上沿 | 放映 Viewer / 客户端 | 无窗口最大化消息 | 不触发系统标题栏手势 |

Windows 顶部背景的权威范围来自 Iced 当帧布局：上方间隙、工具栏左右外侧、胶囊之间以及胶囊内空白；范围止于工具栏下沿，不把全高 chrome 外层当作拖动区。原生 `WM_NCHITTEST` 只处理普通、非放映窗口的缩放边角，不再返回 `HTCAPTION`，因此同一背景不会同时进入原生标题栏和 Iced 手势。拖动阈值避免第一次按下就进入系统拖动，双击因此可在普通和最大化窗口中生效；拖动发生后清除双击历史。最大化图标和提示只读取带 revision 的 `window::is_maximized` 结果，按钮和背景双击都只请求系统切换，不手工反转缓存。

## 4. 同键异义与重复消费保护

| 输入 | Reader | Organizer | 放映 / 弹窗 |
|---|---|---|---|
| Command+0 | Reader 100% 缩放 | 网格默认尺寸 | 弹窗阻塞；放映忽略 |
| Command+1 | 宽度适配 | 切 Reader | 弹窗阻塞；放映忽略 |
| Command+2 | 整页适配 | 切 Organizer | 弹窗阻塞；放映忽略 |
| Enter | 查找打开时步进匹配 | 查找打开时切 Reader 后步进；否则进入焦点页 | 弹窗阻塞；放映忽略 |
| Space | 向后滚动 | 向后滚网格 | 放映向后翻页 |
| 中键 | 按住平移 | 无页面平移 | 按下翻一页，松开不再翻页 |
| 滚轮 | 滚动 / Command 缩放 | 网格滚动 | 只翻页 |
| Esc | 清选区 / 关查找 / 关菜单 | 清选区 / 关查找 / 关菜单 | 退出放映；弹窗存在时另有关闭路径 |
| Tab | 沉浸切换 | 沉浸切换 | 放映忽略，保持单页、全屏与工具栏隐藏 |

保护测试位于：

- `src/app.rs`：共享快捷键、Reader / Organizer parity、查找步进、数字键异义、弹窗与放映阻塞、放映 Tab/排队布局消息隔离与 Esc 恢复、最大化状态 revision。
- `src/ui/chrome.rs`：Windows 顶部背景按真实布局处理拖动与双击、控件/覆盖层隔离、工具栏下沿与放映上沿反例；其他平台保留原有拖动入口。
- `src/app/native_window.rs`：普通窗口 DPI 缩放边角、顶部中央客户端命中、最大化/放映跳过原生缩放。
- `src/ui/viewer.rs`：放映滚轮与中键单次消费、中键松开、Reader 中键平移、失焦清理、点击与拖动、滚动条。
- `src/ui/mod.rs`：指针位于侧栏或 Reader 时滚轮只产生一个目标消息。
- `src/ui/organizer.rs` / `src/ui/sidebar.rs`：网格 / 缩略图滚轮 bounds 与 capture。
- `src/app.rs` 编辑测试：Organizer / Sidebar 拖动预览后只在 release 提交一次。

## 5. 待定行为与已知边界

本轮只合并同义入口，不改变以下基线行为：

| 项目 | 当前观察 | 处置 |
|---|---|---|
| 查找框内 Tab | 查找保持打开，但沉浸切换会隐藏查找栏。 | 保留基线，等待产品判定。 |
| 弹窗 Esc 双路径 | Ignored 键盘事件可同时由 `key_pressed` 的弹窗分支和独立 `escape` 订阅处理，连续增加两次 `dialog_serial`；Captured 时只走独立订阅。 | 记录现状，不在输入整理提交中修复。 |
| 放映与弹窗同时存在 | 两条 Esc 路径可能分别尝试退出放映和关闭弹窗。 | 记录边界；正常入口是否可达由后续交互审查确认。 |
| Organizer / Sidebar 拖出后松开 | capture 继续接收 release，并按最后预览目标提交。 | 保留。 |
| Organizer / Sidebar 拖动取消 | Esc 只清选区；窗口失焦没有对应 canvas 取消处理，当前不撤回预览。 | 已知边界，未修复。 |
| Reader 失焦 | 清理拖动状态，不发布额外取消消息。 | 已有测试保护。 |

现有 `FOLIO_TRACE` / `FOLIO_TRACE_LOG` 开发态开关保持不变。本轮不新增逐键日志，避免热路径开销和记录输入文本、坐标等内容。
