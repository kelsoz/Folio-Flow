# 阶段 1 行为保护与基线差异

基线：`550a5edfd05ea57031a622e7b325185a4b8f54e7`。阶段 1 只增加测试与记录；阶段 2–5 的后续变更在本文件分别注明。

## 已保护的行为

- 双页、手动缩放、进入沉浸后，F5 / Shift+F5 起播；方向键、Viewer 翻页、End 到末页；Esc 恢复布局、缩放、沉浸状态并保留结束页。
- 整理重排后跨页多选，Shift+F5 只使用焦点 source 映射到的 Viewer 页；退出整理时选中并揭示结束页。
- 整理拖动预览期间双击进入阅读，使用尚未提交的 Viewer 物理顺序定位 source；松手仍只提交一次。
- 带文档 ID 的迟到缩略图、文字、搜索、估算和编辑失败事件不会改变当前文档。
- 放映期间即使存在 toast，也不绘制 toast；headless tiny-skia 差分截图验证通过。
- 弹窗内 Tab 不切换沉浸，Esc 关闭弹窗；搜索框 Escape 关闭查找。
- 阶段 4 补充：Reader / Organizer 共享快捷键、查找方向、数字键异义、放映 / 弹窗阻塞、侧栏滚轮单目标、拖出后 release 与失焦边界。
- 阶段 5 补充：打开/编辑/导入/作业 request 归属、错误家族与旧文件选择器隔离；内容链、原子发布和保存失败恢复。
- 阶段 6 补充：工具栏共享控件的点击与布局、悬停/弹窗动画的中间和最终帧、局部动画帧需求、空闲停止以及重复 sync 的 Wanted 稳定性。
- 阶段 7 补充：CropBox 与 0/90/180/270° 的绝对坐标、严格页命中与最近页文字选择分离、source 重排、缩放/滚动/DPI/放映 resize 对齐，以及覆盖层移动不新增瓦片。fixture 与完整边界见 `docs/ANNOTATION_READINESS.md`。
- 阶段 8 补充：栅格导出完成会清除自己的 busy；文档打开期间关闭/切换/保存被阻止；同文件 Save As 路径别名在 Windows 上先重开文档再原子发布；32 个 dialog 快照恢复生成。最终 235 项测试与对照证据见 `docs/REFACTOR_REPORT.md`。
- 候选复审后补充：CLI Markdown 导出拒绝覆盖源 PDF 及 canonical 别名；替换文档失败后旧文档仍可编辑、保存和退出；临时文件撞名不删除他人文件；放映忽略 Tab 与排队的布局消息；Windows 顶部背景支持单拖/双击且控件、覆盖层和放映输入隔离，最大化图标跟随系统状态。最终 243 项测试见 `docs/REFACTOR_REPORT.md`。

## 已知差异与待定行为

以下断言刻意描述基线现状，名称以 `baseline_` 标识。后续修复应连同对应测试和本记录一起更新，不把行为变化混入纯搬迁提交。

| 项目 | 基线观察 | 证据 | 后续归属 |
|---|---|---|---|
| 查找框内 Tab | 原生 Ctrl+F 后按 Tab 会进入沉浸并隐藏查找栏；Esc 关闭查找但不会恢复工具栏。 | `dialog_and_find_field_key_boundaries_preserve_baseline_dispatch`；`input-probe/02`–`04` | 阶段 4 已记录，未修复 |
| 导出弹窗 Tab / Esc | Tab 不切换沉浸；Esc 关闭弹窗并恢复普通阅读界面。 | 同上；`input-probe/05`–`07` | 保留 |
| 弹窗 Esc 双消费 | Ignored 键盘事件可同时走 `key_pressed` 弹窗分支与独立 `escape` 订阅，`dialog_serial` 增加两次；Captured 时只增加一次。 | `baseline_dialog_escape_has_one_or_two_consumers_by_capture_status` | 阶段 4 记录，未修复 |
| 整理 / 侧栏拖出与失焦 | 拖出 bounds 后 release 仍按最后预览提交；Esc 不清拖动，窗口失焦也不取消，第二次 release 不再提交。 | `baseline_canvas_drag_release_outside_commits_the_last_preview`（两个模块） | 阶段 4 记录，未修复 |
| 删除当前阅读页 | 从第 2 页删除当前页后，阅读位置重置到第 1 个幸存页（source 0），不是原下一页 source 2；撤销后仍停留在 source 0。 | `baseline_deleting_current_reader_page_resets_to_first_survivor_and_undo_keeps_it` | 阶段 3 页面身份与导航 |

基线的“放映中 Tab 恢复 chrome”已由用户明确确认改为忽略；原观察测试 `baseline_tab_subscription_still_toggles_chrome_during_presentation` 与 `presentation/05-tab-during-presentation.png` 只保留为历史基线证据，不代表当前候选行为。当前保护测试为 `presentation_ignores_tab_and_queued_layout_changes_then_restores_reading`。

## 阶段 5 已修复的基线缺口

| 项目 | 修复前证据 | 当前保护 |
|---|---|---|
| 无请求标识的打开事件 | `baseline_unscoped_open_and_job_events_have_no_request_identity`；迟到 `Opened` 可清掉新请求 | `stale_unscoped_open_and_job_events_cannot_take_over_newer_work`；request + path |
| 无请求标识的作业事件 | 同上；迟到进度/完成/失败可改 toast、busy 和离开流程 | request + kind + 文档/路径；`stale_unscoped_open_and_job_events_cannot_take_over_newer_work` |
| 编辑成功/失败归属 | 成功编辑生成新文档 ID，旧实现按来源文档比较会漏收结果 | `wrong_edit_event_family_cannot_complete_the_pending_owner`、`stale_edit_failure_cannot_roll_back_a_retry` |
| 文件选择结果过期 | Save As / Extract / Print 选择器可落到新文档 | `stale_file_picker_results_cannot_target_a_new_document`；文档 + dialog serial |
| 输出发布失败 | Markdown 直接写目标；压缩副本 rename 失败可能留临时文件 | `atomic_write_replaces_output_and_cleans_up_failed_staging`；内容链测试 |
| 保存失败恢复 | Windows 锁住原文件时需保留未保存内容并允许重试 | `failed_replace_keeps_unsaved_edits_for_retry`、`failed_save_keeps_edits_history_and_busy_recovery` |

修复前失败日志：`stage-5/pre-fix-stale-events.log`。单 PDFium worker、编辑/作业优先级和既有阅读/偏好格式未改变。

## 阶段 8 最终复审修复

| 项目 | 失败原因 | 当前保护 |
|---|---|---|
| 栅格导出后永久 busy | worker 发送 `Event::Exported`，App 只接受 `JobKind::Export`，未清除 `JobKind::Raster` | `raster_export_completion_clears_its_pending_job`；request + path + 来源文档匹配后清除 |
| 打开新文档期间保存/关闭 | `Save`、`SaveAs`、`SaveTo` 与 leave 流程未检查 `opening`，可能落到旧 PDF 或留下过期 leave 状态 | `saves_are_blocked_while_another_document_is_opening`；原字节、dirty 编辑与历史保留 |
| Save As 同文件分支反转 | `same_file` 判断保留了旧分支方向，导致同路径 rename 撞上仍打开的 PDF | `save_as_to_the_current_path_alias_replaces_the_open_document`；不同目标副本、同文件重开发布 |

生产修复提交为 `1d37ab4`。最终自动测试 235/235，快照、原生页面/窗口和性能对照见 `docs/REFACTOR_REPORT.md`。

## 候选版复审后的五项修复

| 问题 | 当前保护 | 提交 |
|---|---|---|
| CLI Markdown 导出覆盖源 PDF | `markdown_export_rejects_its_source_and_canonical_alias`；匹配 request 的 `JobFailed`、CLI 非零、源 SHA-256 不变；便携包同时检查字面路径与 `alias/../source.pdf` | `315f917` |
| 替换文档失败后旧会话不可用 | `failed_replacement_keeps_the_previous_document_editable_and_savable`；候选载入成功才提交会话和队列所有权，失败保留 A 的编辑/历史/保存能力 | `196f961` |
| 临时文件撞名误删 | `temporary_creation_retries_without_deleting_a_collision`；`create_new(true)` 独占创建，只有创建者清理，`AlreadyExists` 有界换名 | `1f73f72` |
| 放映中 Tab 与排队布局消息 | `presentation_ignores_tab_and_queued_layout_changes_then_restores_reading`；Captured/Ignored、连续 Tab、双页与沉浸入口、Esc 恢复均受保护 | `d2f5ebc` |
| Windows 顶部背景双击与最大化图标 | `background_double_click_maximizes_once_across_toolbar_layouts`、`background_double_click_keeps_controls_and_overlays_isolated`、`background_gestures_stop_at_the_toolbar_lower_edge`、`immersive_top_edge_does_not_own_window_gestures`、`native_frame_hit_testing_only_resizes_normal_windows`、`maximize_icon_changes_only_from_system_state` | `c651c13` |

最终自动测试为 243/243；严格 Clippy、格式和差异空白检查通过。175% DPI 下宽/窄窗口的真实输入探针覆盖七类背景、跨区域最大化/还原、窗口按钮、Win+Up/Down、拖动、边角缩放和放映上沿，结果与指纹见 `docs/REFACTOR_REPORT.md`。

## 复现材料

证据根目录：`..\TEMP\refactor-20261129\run-550a5ed-01\`。

- `presentation_probe.py`：原生 F5、Tab、Esc、Shift+F5 探针；使用隔离 APPDATA。
- `stage-8/presentation_probe_{baseline_,}final.py`、`stage-8/mixed_geometry_probe_{baseline_,}final.py`：最终基线与候选探针；桌面 `BitBlt` 不可用时使用 `PrintWindow`，输入使用窗口消息。两组各 9/9 帧逐像素一致；光标全局可见性在该环境下不可作为最终断言。
- `input_probe.py`：原生查找框与导出弹窗 Tab / Esc 探针。
- `input-probe/probe.json` 与 `input-probe/*.png`：本次输入探针结果。
- `../window-gesture-probe.py`、`final-review/window-gesture-probe/probe.json`：最终 Windows 真实输入探针；175% DPI 下检查紧凑/宽版背景双击、跨区域切换、按钮与系统快捷键、拖动、缩放和放映隔离，只终止自己启动的进程。
- `presentation/05-tab-during-presentation.png`：基线旧行为证据；当前候选已明确忽略放映 Tab。

自动化测试直接调用 `escape` 映射并分别传入 `Ignored` 与 `Captured`，用于固定消息产生规则；原生探针补充真实控件焦点和可见画面。窗口探针使用真实 `SetCursorPos`/`mouse_event`/`keybd_event`、`IsZoomed` 与 `PrintWindow`；多显示器、触控板和用户手工手感仍须实机验收。
