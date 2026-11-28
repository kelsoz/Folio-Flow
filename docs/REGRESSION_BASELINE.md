# 阶段 1 行为保护与基线差异

基线：`550a5edfd05ea57031a622e7b325185a4b8f54e7`。本阶段只增加测试与记录，未修改生产逻辑。

## 已保护的行为

- 双页、手动缩放、进入沉浸后，F5 / Shift+F5 起播；方向键、Viewer 翻页、End 到末页；Esc 恢复布局、缩放、沉浸状态并保留结束页。
- 整理重排后跨页多选，Shift+F5 只使用焦点 source 映射到的 Viewer 页；退出整理时选中并揭示结束页。
- 整理拖动预览期间双击进入阅读，使用尚未提交的 Viewer 物理顺序定位 source；松手仍只提交一次。
- 带文档 ID 的迟到缩略图、文字、搜索、估算和编辑失败事件不会改变当前文档。
- 放映期间即使存在 toast，也不绘制 toast；headless tiny-skia 差分截图验证通过。
- 弹窗内 Tab 不切换沉浸，Esc 关闭弹窗；搜索框 Escape 关闭查找。
- 阶段 4 补充：Reader / Organizer 共享快捷键、查找方向、数字键异义、放映 / 弹窗阻塞、侧栏滚轮单目标、拖出后 release 与失焦边界。

## 已知差异与待定行为

以下断言刻意描述基线现状，名称以 `baseline_` 标识。后续修复应连同对应测试和本记录一起更新，不把行为变化混入纯搬迁提交。

| 项目 | 基线观察 | 证据 | 后续归属 |
|---|---|---|---|
| 放映中 Tab | 独立 `escape` 订阅忽略 `Captured` / `Ignored`，无修饰 Tab 仍产生 `ToggleImmersive`；全屏放映保持，但工具栏与留白恢复。 | `baseline_tab_subscription_still_toggles_chrome_during_presentation`；`presentation/05-tab-during-presentation.png` | 产品待定；阶段 4 已记录，未修复 |
| 查找框内 Tab | 原生 Ctrl+F 后按 Tab 会进入沉浸并隐藏查找栏；Esc 关闭查找但不会恢复工具栏。 | `dialog_and_find_field_key_boundaries_preserve_baseline_dispatch`；`input-probe/02`–`04` | 阶段 4 已记录，未修复 |
| 导出弹窗 Tab / Esc | Tab 不切换沉浸；Esc 关闭弹窗并恢复普通阅读界面。 | 同上；`input-probe/05`–`07` | 保留 |
| 弹窗 Esc 双消费 | Ignored 键盘事件可同时走 `key_pressed` 弹窗分支与独立 `escape` 订阅，`dialog_serial` 增加两次；Captured 时只增加一次。 | `baseline_dialog_escape_has_one_or_two_consumers_by_capture_status` | 阶段 4 记录，未修复 |
| 整理 / 侧栏拖出与失焦 | 拖出 bounds 后 release 仍按最后预览提交；Esc 不清拖动，窗口失焦也不取消，第二次 release 不再提交。 | `baseline_canvas_drag_release_outside_commits_the_last_preview`（两个模块） | 阶段 4 记录，未修复 |
| 删除当前阅读页 | 从第 2 页删除当前页后，阅读位置重置到第 1 个幸存页（source 0），不是原下一页 source 2；撤销后仍停留在 source 0。 | `baseline_deleting_current_reader_page_resets_to_first_survivor_and_undo_keeps_it` | 阶段 3 页面身份与导航 |
| 无请求标识的打开事件 | `Opened` 不携带 open-request token；即使 `opening` 指向另一个路径，迟到的 `Opened` 也会替换当前文档并清掉 `opening`。 | `baseline_unscoped_open_and_job_events_have_no_request_identity` | 阶段 5 后台任务归属 |
| 无请求标识的作业事件 | `Progress`、`Exported`、`JobFailed` 等没有文档/作业 token；基线会无条件更新 toast、busy 和离开流程状态。 | 同上 | 阶段 5；先保持单 PDFium worker 串行约束 |

## 复现材料

证据根目录：`..\TEMP\refactor-20261129\run-550a5ed-01\`。

- `presentation_probe.py`：原生 F5、Tab、Esc、Shift+F5 探针；使用隔离 APPDATA。
- `input_probe.py`：原生查找框与导出弹窗 Tab / Esc 探针。
- `input-probe/probe.json` 与 `input-probe/*.png`：本次输入探针结果。
- `presentation/probe.json` 与 `presentation/05-tab-during-presentation.png`：放映 Tab 结果。

自动化测试直接调用 `escape` 映射并分别传入 `Ignored` 与 `Captured`，用于固定消息产生规则；原生探针补充真实控件焦点和可见画面。App 单测丢弃窗口 Task，系统全屏、窗口还原、DPI 和多显示器仍须实机验收。
