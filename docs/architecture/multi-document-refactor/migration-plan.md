# 渐进迁移

共用门槛。每阶段独立提交并记录前后 commit。运行 check、Windows 构建、fmt、Clippy、串行测试；涉及窗口或条件编译的阶段在 Win/macOS 验证。执行失败撤回该阶段提交，已有依赖时逆序回退。保留现有 UI、动画、文件格式和 PDF 算法；独立文件拆分、功能扩张及性能优化单独排期。

| 阶段 | 前置与所有权变化 | 文件、符号及允许范围 | 禁止范围与风险 | 验收及提交边界 |
| --- | --- | --- | --- | --- |
| 1 稳定标签身份 | Phase 0 获准后。TabId 在应用生命周期内唯一，顺序与选中分开，今后跨窗仍使用原值。 | `app/tabs.rs::TabSlot/TabDrag/select_tab/advance_tab_animations`，`app/mod.rs`、`types.rs::Message`、update 与标签 UI。 | 保持当前会话装载、worker、窗口模式和交互。风险在关闭动画、筛选、首尾与可见性。 | 自动覆盖重排后迟到关闭，手验溢出、FLIP、拖出与拖回。单一身份提交。 |
| 2 会话常驻 | 依赖 1。应用级表成为唯一所有者，先用单窗视图引用注册会话。 | `App::boot/view`、`TabSession::fresh`、`swap_active_tab/stash_active_tab/finish_tab_activation/activate_slot_after_removal`、`close_current_document`；建立归属与离焦/进入规则。 | 暂保留忙碌限制和现有窗口入口。风险是惰性流程、失败回滚、空窗口、焦点及动效。 | 自动覆盖替换失败、惰性 worker、脏确认与最后一标签；手验跨模式和侧栏。整段存储切换单独提交。 |
| 3 按会话路由及文档/视图边界 | 依赖 2。文档结果不绑定发起窗口；内容、视图、窗口投影各有明确所有者。 | `spawn_engine_for_tab/drain/engine_event`、`AsyncJobs`、文件与打印入口；`sync/change_view/complete_edit`、标注与放映，提升需要跨窗保存的 Widget 语义状态。 | 禁止改变 PDF 算法、历史顺序、现有忙碌和打印取消交互。风险是漏唤醒、过期结果与页序混用。 | 自动注入重排、关闭重开、保存换代次和打印取消；手验异步反馈、阅读模式和手势。按通道、内容/视图边界拆可编译提交。 |
| 4 多原生窗口宿主 | 框架可行性验证须在实施前段安排，和阶段 1–3 无业务依赖；产品接入以阶段 3 和可恢复创建验收通过为前置。窗口协调统一原生窗口生命周期。 | `main.rs`、`app::run`、`window_event`/订阅、`window_lifecycle`、`native_window.rs`、`macos_menu.rs`、`instance.rs`。验证 daemon、窗口 ID、外部意图、原生拖动与创建错误返回。 | 这一阶段不提交活会话移动。stock Iced 的 panic 路径未解决即阻断接入；避免在同次提交删除旧入口。风险是原生全局槽位、窗口焦点和最后一窗退出。 | 在两平台实际跑双窗独立输入、菜单/放映及多屏，注入创建、surface、初始化失败。先兼容入口，再切窗口宿主，分别提交。 |
| 5 统一会话转移 | 依赖 4。分离、合并和跨窗拖放使用一次归属事务，移除旧的路径重开实现。 | `detach_tab_to_window`、`tab_drag_release`、`merge_all_windows`、`collect_merge_in`、`handle_tick`；状态准备、就绪、批量提交和取消，窗口消失后的 UI 重绑及资源生命周期。 | 禁止通过保存/重开模拟移动、在目标就绪前移出会话、用路径查重丢弃活状态。风险是部分合并、迟到确认、异步错路由和纹理冷启动。 | 逐项通过[跨窗口验收](regression-checklist.md#跨窗口转移新增验收)。提交归属事务、统一入口、删旧路径各自保持可构建；功能切换作为可整体 revert 的发布边界。 |
| 6 资源复审 | 阶段 5 已完成。确认现有 CPU/GPU 缓存复用与生命周期指标。 | `trim_dormant_tab_caches`、Viewer 预算、Engine/worker 的观测。 | 禁止把缓存或线程调度改造绑定到转移交付；独立渲染进程仍需独立决策。 | 以同条件 Release 样本测工作集、线程、白帧及 p95 切换/转移延迟。先提交观测，后续优化另排。 |

相比原方案，跨窗转移成为交付必需阶段；应用级身份和会话归属从阶段 1–2 开始收敛，窗口宿主研究提前，文档路由先于多窗切换。
