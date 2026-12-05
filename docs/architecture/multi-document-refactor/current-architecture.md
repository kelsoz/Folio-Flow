# 当前架构与审计发现

基线为入口记录的提交。下表“确认”表示可从源码或现有测试确定的行为，风险栏描述尚未复现的后果。

| 优先级 | 已确认的结构问题及源码路径 | 潜在风险与影响 |
| --- | --- | --- |
| 1 | [tabs.rs](../../../src/app/tabs.rs) 的 `select_tab` 取出目标槽位的会话，再经 `swap_active_tab` 把 `App.tab` 放入旧槽。延迟加载走 `stash_active_tab`，关闭后走 `activate_slot_after_removal` / `restore_tab_session`。集中式 `TabSession` 已经存在，其存储位置仍随焦点变化。 | 每条进入、离开和空窗口路径需维护同一不变量，尤其是首次打开失败、关闭活动标签、脏标签提示。 |
| 2 | [App](../../../src/app/mod.rs) 用 `Vec<TabSlot>` 和 `active_tab: usize`，`TabDrag.index`、hover、标签控制消息也用位置。`tab_drag_move` 和 `advance_tab_animations` 管理重排或移除后的索引；`find_tab_by_path` 负责查重。基线无 `TabId`，`DocInfo.id` 属于引擎加载实例。 | 延迟动作若携带旧索引，可能命中当前位置的另一标签。需构造重排、收尾动画与排队消息交错序列验证。 |
| 3 | [document.rs](../../../src/app/document.rs) 的 `drain` 从当前会话取 Engine 结果，再交给 [events.rs](../../../src/app/events.rs) 的 `engine_event`。后台会话停止发 UI 唤醒，激活时补 drain。结果已有文档、open 请求、搜索 ID、编辑/文件任务请求及对话框 serial 等过滤。 `AsyncJobs` 集中在窗口，`tab_transition_blocked` 因打开、编辑、文件任务阻挡切换；打印有独立通道。 | 安全性依赖当前会话、任务分类和切换限制共同成立。若以后直接放开切换，进度、完成或对话框可能落到错误目标。 |
| 4 | `swap_active_tab` / `stash_active_tab` 提交标注文字、取消拖拽、保存阅读位置、拷贝侧栏选项。`finish_tab_activation` 清理 gesture、过渡、编辑动画、拖放、菜单并重建侧栏及动效。延迟加载走独立清理分支。[document.rs](../../../src/app/document.rs) 的 `close_current_document` 又承担关闭清理。 | 视图状态、手势、窗口投影和文档数据边界交叉，切换路径增加时容易漏掉清理或恢复。影响阅读模式、光标、标注、缩略图栏和焦点。 |
| 5 | `detach_tab_to_window` 经 `spawn_detached_window` 按路径与可选页码启动进程，确认启动调用成功后移除源槽。`merge_all_windows` 从 [instance.rs](../../../src/instance.rs) 的 `collect_other_windows_for_merge` 获取路径，重新注册为惰性标签；源端由 `handle_tick` 收到请求后走关闭流程。 | 跨窗口是路径重开，缩放、选区、搜索、历史及缓存无法作为会话迁移。子进程拉起成功与打开成功之间的失败，以及合并遇到保存取消、重复路径时的体验，都需桌面验证。 |

**资源边界。** 已加载标签各有 Engine/worker、无界事件接收端和 Viewer。未打开的后台标签只持有路径。缓存目前分两层约束，Viewer 有自己的 tile 字节预算，窗口只保热最近两个非活动标签的 tile。更早的标签仍有会话、线程及其他缓存，因此不能由 hot 标签数推出整进程内存上限。PDFium 由全局锁协调。后台队列深度、内存峰值和唤醒频率需要测量，源码证据尚不足以认定泄漏。

**验证分界。** 既有测试证实过期事件保护、脏关闭保护、打印独立及后台 drain 语义。桌面跨进程交接、切换动画、平台合流和真实负载仍待验证，见 [验收清单](regression-checklist.md)。
