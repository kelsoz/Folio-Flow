# 模块与调用链

以下为基线入口。符号名称供 Serena 续查，文件链接相对仓库布局。

| 路径 | 调用链与关键约束 |
| --- | --- |
| 进程与窗口 | [main.rs](../../../src/main.rs) 处理启动参数、CLI 与 `instance::coordinate_startup_handoff`，GUI 进入 [App::boot](../../../src/app/mod.rs)。`App::view` 读取活动数据。`App::subscription` 注册键盘、Escape、窗口、计时及条件动画/拖拽；`window_event` / `escape` 接收 Iced 窗口标识但参数未参与寻址。 |
| 打开与关闭 | [tabs.rs](../../../src/app/tabs.rs) `open_in_tab` / `open_in_background_tab` → `select_tab` 或 [document.rs](../../../src/app/document.rs) `open` → Engine → `engine_event`。`request_close_tab` → 脏检查/必要时选择该标签 → `request_leave` → `finish_leave` / `close_tab_now`。应用窗口关闭另检查非活动脏标签。 |
| 标签交互 | [ui/tabs.rs](../../../src/ui/tabs.rs) 与 [chrome](../../../src/ui/chrome/mod.rs) 投影条目和拖拽动画 → [Message](../../../src/app/types.rs) → [App::update](../../../src/app/update/mod.rs) → `tab_press` / `tab_drag_move` / `tab_drag_release`。窗口缩放、拖出/收回及关闭动画需覆盖。 |
| 系统与多窗口 | [instance.rs](../../../src/instance.rs) 用窗口记录、PID/原生句柄、规范化路径及文件请求协调启动、激活、合并。[window_lifecycle.rs](../../../src/app/update/window_lifecycle.rs) `handle_tick` 轮询打开和合并关闭请求。应用读取 `sync_instance_documents` 投影的路径列表。 |
| 输入 | 系统键盘 → [events.rs](../../../src/app/events.rs) `key_pressed` / `shortcut_context` → [shortcuts.rs](../../../src/app/shortcuts.rs)；viewer/widget 捕获鼠标、滚轮和控件事件，经 [input.rs](../../../src/app/update/input.rs) 或 [view_nav.rs](../../../src/app/update/view_nav.rs) 分发。窗口菜单经 `handle_menu_command`。保持输入捕获、优先级及 [放映](../../../src/app/presentation.rs) 的独立分支。 |
| 渲染 | [document.rs](../../../src/app/document.rs) `plan` / `sync` 投影编辑页序、Viewer 所需 tile、侧栏/Organizer 缩略图 → [Engine::want](../../../src/engine/mod.rs) → [worker::Session::serve](../../../src/engine/worker/mod.rs) → tile/text 等事件 → [App::engine_event](../../../src/app/events.rs) → [Viewer 缓存](../../../src/ui/viewer/cache.rs)。worker 有 PDFium 排他锁、队列优先级、wanted/页缓存及打开、清理路径；Engine::Guard 最后释放时通知结束。 |
| 任务 | `spawn_engine_for_tab` 每会话发送事件并按活动标志合并唤醒；`drain` 双检查避免漏唤醒。`engine_event` 校验 document/request/search 等，`pending_job_matches` 检查任务。 [file_dialog.rs](../../../src/app/file_dialog.rs) 与 [document_ops.rs](../../../src/app/update/document_ops.rs) 校验当前文档和 serial。搜索队列用新请求替代旧搜索，Engine close/替换有队列清理；[打印](../../../src/engine/print.rs) 另有显式取消标志及独立 UI 事件消费。 |
| 内容与视图 | [document.rs](../../../src/app/document.rs) `commit_edit_inner`、`start_engine_edit`、`undo_edit`、`redo_edit` → `complete_edit`；[annotation](../../../src/annotation/state.rs)、[page order](../../../src/ui/order.rs) 各维护内容或操作；`change_view` 维护视图、缓存和过渡的一致性。 |

审计重点是所有以 `self.tab` 或 `self.document()` 为隐式源头的调用。迁移时先区分即时窗口输入、异步完成、文档命令和视图命令。即时快捷键可在入口读取当前标签；任何延迟处理应携带发起时身份或采用显式窗口作用域。
