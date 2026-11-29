# Folio Flow 整体重构交付报告

- 日期：2026-11-29
- 分支：`refactor/architecture-20261129`
- 基线：`550a5edfd05ea57031a622e7b325185a4b8f54e7`
- 交付候选：`c651c13fff91f458a1443bbe376ebebba34df34f`。阶段 8 历史候选为 `1d37ab4`。
- 交付形式：本地 Windows x64 便携候选包；未推送、未发布、未创建 PR

## 0. 交付状态与首页风险

当前候选在阶段 8 的基础上完成了五项修复。243 项测试通过，Windows 便携包通过正常导出及源 PDF 防覆盖检查。用户已在旧包报告两个界面问题，新包交给用户复验。

| 级别 | 项目 | 当前结论与处置 |
|---|---|---|
| 中 | 同文件保存发布后的双重重载失败 | 继承自基线：临时文件已发布，但“重载已发布文件”和“从恢复字节重载”都失败时，worker 可能保留空占位文档。现有测试覆盖单次失败，未注入双重失败；本次不在候选包中宣称已覆盖。见 `src/engine/worker.rs:763`。 |
| 待用户复验 | 放映中 Tab、顶部背景双击和最大化图标 | 用户已确认放映中应忽略 Tab；两项修复及程序侧验证见第 0.1 节。第 8 节保留用户手工验收记录。 |
| 环境限制 | 光标与显示设备 | 已有单显示器 175% DPI 的实际窗口手势记录。光标隐藏时机、多显示器、其他 DPI、物理触控板手感仍需实机确认。 |
| 测量限制 | 资源与性能 | 第 6 节的 30 次温缓存/混合缓存测量属于阶段 8。五项修复后的完整性能矩阵、空闲 CPU/GPU、显存和实际 GPU adapter 尚未复测。 |
| 范围限制 | 标注只完成几何与覆盖层准备 | 没有新增标注 UI、存储格式或生产绘制入口；边界见 `docs/ANNOTATION_READINESS.md`。 |

客户/设计素材只用于本机测试，没有上传到 GitHub 或其他外部服务。原需求文件保持未跟踪、未暂存。

### 0.1 当前候选的修复与证据

| 提交 | 修复 | 验证 |
|---|---|---|
| `315f917` | Markdown 导出在 worker 写临时文件前拒绝源 PDF 和路径别名 | 便携 EXE 对两种覆盖尝试均返回非零，源文件 SHA-256 保持一致；独立目标正常导出。 |
| `196f961` | 新文档载入成功后再交接会话 | App 与真实 worker 回归覆盖切换失败后保留未保存编辑、保存、旋转和再次切换。 |
| `1f73f72` | 暂存路径撞名时换名重试，仅创建者负责清理 | 覆盖既有文件内容保留、发布失败清理及正常输出。 |
| `d2f5ebc` | 放映忽略 Tab 和排队的普通布局消息 | App 测试覆盖 Captured/Ignored、连续 Tab、双页/沉浸入口、结束页和缩放恢复。 |
| `c651c13` | Windows 顶部背景由 Iced 按实际布局统一处理，图标读取系统最大化状态 | 最终便携包在 175% DPI、宽/窄窗口下完成 38 条手势探针记录，包含跨区域双击还原、系统快捷键、拖动、缩放及放映上沿。 |

**本次交付包**位于仓库相对路径 `../TEMP/refactor-20261129/candidate-c651c13/`，构建时间为 2026-11-29 13:46（北京时间）。

| 文件 | 字节 | SHA-256 |
|---|---:|---|
| Folio Flow.exe | 12,828,160 | `1161e717580288468e984e2d20fc002c8d1a5091b9e1d2c5affa24f00c4db293` |
| pdfium.dll | 7,211,520 | `79d4676b656cfb1abcea88f9ade3b4b0826c5200382db5f4ec72a636c598c118` |

最终证据位于 `../TEMP/refactor-20261129/run-550a5ed-01/final-review/`。其中 `validation.log` 记录 243/243、格式、严格 Clippy 和 Debug 构建；`build.log` 与包内 `build-info.json` 记录 Release 便携检查；`window-gesture-probe.log` 及同名目录记录最终窗口手势测试。打包后的 EXE 与 Release 构建文件哈希一致，包内使用说明与仓库文件一致。

**放映实测结论。** 最终便携包的放映画面在连续按 Tab 前后逐像素一致；普通入口的 Esc 也恢复了原窗口矩形。原 `presentation-probe.log` 的最后一个断言失败：沉浸状态下 Home 后的截图与退出放映后的截图未逐像素重合。源码中 Home 定位文档顶部，Esc 恢复时定位结束页页首，两者的留白可能不同。回看截图还发现原探针点击了侧栏，无法据此认定真实双页路径通过。两次后续探针分别停在翻页断言和双页起始画面断言，记录保存在 `presentation-verified.log` 和 `presentation-closeout.log`。双页和沉浸状态恢复已有 App 自动测试通过；新包在真实双页下的右页、退出后落点与手感留给用户复验。本轮按用户要求停止继续测试。

## 1. 阶段 8 历史包与指纹

| 项目 | 基线 | 候选 |
|---|---|---|
| 提交 | `550a5ed` | `1d37ab4` |
| 目录 | `../TEMP/refactor-20261129/run-550a5ed-01/baseline-550a5ed/` | `../TEMP/refactor-20261129/candidate-1d37ab4/` |
| 构建时间 UTC | `2026-11-28T17:22:37.5518158+00:00` | 以交付包 `build-info.json` 为准 |
| `Folio Flow.exe` 字节 | 12,805,632 | 12,820,480 |
| EXE SHA-256 | `c98b8b01574391e3af152c144a91de3424f99370a9bd50fe9ef5aaac0ab8cbb5` | `cc6e235273e7a8121f6dbf16473cc91397886de0c1a1bf472e8fb920ed315433` |
| `pdfium.dll` 字节 | 7,211,520 | 7,211,520 |
| DLL SHA-256 | `79d4676b656cfb1abcea88f9ade3b4b0826c5200382db5f4ec72a636c598c118` | `79d4676b656cfb1abcea88f9ade3b4b0826c5200382db5f4ec72a636c598c118` |
| 便携导出检查 | passed | passed |

候选包包含 `Folio Flow.exe`、`pdfium.dll`、许可证、`USAGE.zh-CN.md` 和 `build-info.json`。交付前用同一 `scripts/build-windows.ps1` 重建候选目录；文档提交不改变运行时代码，重建后 EXE 哈希应保持上表值。`target/release/folio.exe` 与包内 EXE 的哈希一致。

## 2. 分阶段提交

| 阶段 | 提交 | 内容 |
|---|---|---|
| 0 | `6668ca6` | 可重现基线、环境指纹与架构审计 |
| 1 | `e354640` | 先为放映、页面身份、编辑和保存等高风险行为加保护 |
| 2 | `18ed757` | 提取放映协调 |
| 2 | `aa98648` | 提取原生窗口边框/DWM/命中处理 |
| 2 | `5069554` | 提取文件弹窗与栅格估算流程 |
| 3 | `ae31d4b` | 明确页面身份、阅读页查询与导航目标 |
| 4 | `c0b788e` | 收敛上下文键鼠分发 |
| 5 | `44fe704` | 请求归属、编辑快照与原子文件发布 |
| 6 | `ac8a6d3` | 共享动画图标工具栏控件 |
| 6 | `b1dcbf0` | 集中动画帧需求判断 |
| 7 | `16c12e3` | 标注几何 fixture 与覆盖层验证 |
| 8 | `1d37ab4` | 最终复审发现的导出完成与保存生命周期修复 |

`550a5ed..1d37ab4` 的阶段 8 差异为 22 个文件、4,751 行新增、1,228 行删除。阶段 8 报告提交为 `a05426c`；其后五项修复单列于第 0.1 节。

## 3. 阶段 8 自动验证（1d37ab4）

验证基于运行时代码 `1d37ab4`，使用锁定依赖与同一 Release 配置。证据根目录：`../TEMP/refactor-20261129/run-550a5ed-01/stage-8/`。

| 检查 | 结果 | 证据 |
|---|---|---|
| `cargo fmt --check` | 退出码 0 | `validation-final/fmt.log` |
| `cargo test --locked -- --test-threads=1` | 235 passed，0 failed | `validation-final/tests.log` |
| `cargo clippy --locked --all-targets -- -D warnings` | 退出码 0 | `validation-final/clippy.log` |
| `git diff --check` | 退出码 0 | `validation-final/diff-check.log` |
| `cargo build --locked` | 退出码 0 | `validation-final/build.log` |
| `scripts/build-windows.ps1` 独立 Release 包 | 退出码 0；便携 Markdown 导出通过 | 包内 `build-info.json`、`validation-final/build.log` |
| 快照生成 | v037 4、v038 30、dialog 32 | `snapshots-final/`、`snapshot-comparison-final.txt` |
| 原生基线/候选探针 | 普通与混排各 9/9 帧逐像素一致 | `native-probe-comparison-final.txt` |
| 最终性能交替运行 | 30/30 退出码 0，无解析警告 | `performance-final/`、`performance-analysis-final.txt` |

Clippy 只报告文件系统 incremental hard-link 缓存警告，没有代码警告。最终测试结果为 `235 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out`。

## 4. 阶段 8 复审与修复（1d37ab4）

复审重点为状态来源、输入消费、异步请求/结果归属、缓存与帧订阅、保存/导出失败和数据安全。独立静态复审未发现新增阻断回归；以下三项在最终提交中修复，并均有先失败后通过的回归测试。

| 问题 | 影响 | 修复与保护 |
|---|---|---|
| 栅格导出完成事件 kind 不匹配 | `Event::Exported` 未清除 `JobKind::Raster`，应用可能永久 busy | `Event::Exported` 同时接受 Markdown 与栅格所有者；`raster_export_completion_clears_its_pending_job` |
| 文档打开期间保存/关闭/切换 | 请求可能落到旧 PDF，或留下过期 leave 状态 | `Save`、`SaveAs`、`SaveTo` 与 `request_leave` 显式检查 `opening`；`saves_are_blocked_while_another_document_is_opening` |
| Save As 同文件分支反转 | 同路径或路径别名发布时可能撞上仍打开的 PDF | 不同目标使用原子副本；同一文件先关闭/重开再发布；Windows 回归 `save_as_to_the_current_path_alias_replaces_the_open_document` |

不同目标另存会更新 `DocInfo.path` 到新目标，这与基线一致；同一文件判断先比较字面路径，再比较 canonical 路径。source 编号在成功保存后重置，`DocInfo.id` 保留但不能单独作为 source 基线标识。

**遗留中等风险：** `replace_document` 在发布成功后若两条重载路径都失败，会保留空占位文档。该路径不是本次重构引入；安全修复需要改变失败后的文档所有权与重试语义，并注入双重失败测试，因此未夹带进阶段 8。后续应单独立项，不能把当前“单次失败可重试”的通过结果外推为双重失败安全。

## 5. 阶段 8 截图与原生行为对照（550a5ed 与 1d37ab4）

### 5.1 快照

| 组 | 数量 | 字面逐像素/字节一致 | 归一化后逐像素一致 |
|---|---:|---:|---:|
| v037 稳定视图 | 4 | 1 | 4 |
| v038 转场 | 30 | 0 | 30 |
| dialog 亮暗/宽窄 | 32 | 16 | 32 |
| 合计 | 66 | 17 | 66 |

49 张字面差异全部来自测试临时 PDF 文件名中的进程 PID。比较时在基线与候选图中都遮蔽 `(260, 70, 450, 120)` 的文件名标签区域，其余像素 66/66 完全一致；没有发现布局、字体、圆角、留白或绘制回归。动态标签的判定和逐项结果保存在 `snapshot-comparison-final.txt`，不能把未遮蔽的 17/66 误报为 UI 回归。

### 5.2 原生探针

- 普通 3 页样本：9/9 帧逐像素一致。
- 12 页横竖混排样本：9/9 帧逐像素一致。
- 覆盖窗口态第 2 页、F5、移动/空闲画面、Tab、Esc、Shift+F5、Right、再次 Esc。
- 逻辑 `1200x800` 在 1.75 缩放下为物理 `2100x1400`；全屏为 `3840x2160`，基线与候选一致。
- 最终画面使用 `PrintWindow` 捕获，输入使用 `PostMessageW`；探针使用隔离 `APPDATA`，只终止自己启动的进程。

## 6. 阶段 8 性能对照（550a5ed 与 1d37ab4）

### 6.1 方法

- 同一台机器、同一显示/DPI、同一 Release 配置、同一 PDFium 和同一 PDF 副本。
- 每组 baseline/candidate 各 3 次，共 30 次；第 1 轮候选先跑，第 2 轮基线先跑，第 3 轮候选先跑。
- 引擎：`--bench`；GUI：`--sidebar hidden --size 1360x870 --scroll-test 1500 --light`。
- 样本：3 页 fixture、222 页横向大文档、12 页横竖混排。
- 下表为三次运行中位数；“配对增量”是三次 `candidate/baseline - 1` 的中位数，因此可能与两列中位数直接相除不同。
- 这是温缓存/混合缓存描述性数据，不做冷启动或显著性声明。

### 6.2 引擎与 GUI

单位均为 ms；负增量表示候选更低/更快。

| 场景 | 指标 | 基线 | 候选 | 配对增量 |
|---|---|---:|---:|---:|
| 3 页 | open | 2.1 | 2.0 | -4.8% |
| 3 页 | render | 9.3 | 8.8 | -5.4% |
| 222 页 | open | 10.7 | 11.5 | +7.5% |
| 222 页 | 首次搜索 `the` | 174.7 | 175.5 | +1.6% |
| 222 页 | render | 921.2 | 904.4 | -1.4% |
| 222 页 | text extraction | 167.8 | 166.1 | -0.4% |
| 混排 | render | 18.1 | 18.4 | +5.7% |
| 222 页 | first frame drawn | 414.3 | 412.2 | -0.5% |
| 222 页 | view complete | 512.1 | 502.5 | -2.1% |
| 混排 | first frame drawn | 424.1 | 422.5 | -1.1% |
| 混排 | view complete | 434.9 | 432.6 | -0.9% |

工作量计数完全一致：3 页 36 tiles/567 glyphs/5 links；222 页 360 tiles/53,476 glyphs/351 links；混排 144 tiles/387 glyphs/0 links。

### 6.3 滚动、缓存与内存

| 场景 | 指标 | 基线 | 候选 | 配对增量 |
|---|---|---:|---:|---:|
| 222 页 | interval p50 | 6.17 | 6.17 | +0.0% |
| 222 页 | interval p95 | 6.74 | 6.80 | +0.6% |
| 222 页 | interval p99 | 8.39 | 8.25 | -1.7% |
| 混排 | interval p50 | 6.17 | 6.17 | +0.0% |
| 混排 | interval p95 | 6.69 | 6.67 | -0.3% |
| 混排 | interval p99 | 8.60 | 8.42 | -0.7% |
| 222 页 / 混排 | 可见瓦片缺失帧 | 0 / 0 | 0 / 0 | — |
| 222 页 | at-rest working set | 262.1 MiB | 261.8 MiB | -0.2% |
| 222 页 | at-rest private bytes | 214.3 MiB | 213.9 MiB | -0.3% |
| 222 页 | at-rest committed | 324.3 MiB | 324.4 MiB | +0.2% |
| 混排 | at-rest working set | 175.8 MiB | 175.8 MiB | -0.3% |
| 混排 | at-rest private bytes | 128.0 MiB | 127.9 MiB | -0.5% |
| 混排 | at-rest committed | 243.4 MiB | 247.1 MiB | +1.3% |
| 222 页 | 缓存 tiles / 用量 / 预算 | 78 / 56.2 / 62.9 MiB | 78 / 56.2 / 62.9 MiB | 0.0% |
| 混排 | 缓存 tiles / 用量 / 预算 | 50 / 36.2 / 36.3 MiB | 50 / 36.2 / 36.3 MiB | 0.0% |

30/30 运行退出码为 0，解析无警告；所有滚动运行可见瓦片缺失帧均为 0，所有缓存用量均在声明预算内。候选与基线总体持平，没有看到超出本组重复测量波动的稳定性能退化。

保留的波动点：3 页基线 render 极差为中位数的 25.8%；222 页候选 open 为 27.8%；混排基线 open 为 40.0%、首次搜索为 68.8%；混排候选 scroll max 为 36.9%。这些数据不支持把小幅配对增量解释为稳定改进或回归。

## 7. 已知基线行为与范围边界

阶段 8 的观察以及后续修订均可在 `docs/REGRESSION_BASELINE.md` 查阅。

| 项目 | 当前行为 |
|---|---|
| 放映中 Tab | 阶段 8 可唤出阅读工具栏。当前候选按用户实测意见忽略 Tab，翻页和 Esc 继续生效。 |
| 查找框内 Tab | 原生 Ctrl+F 后 Tab 可进入沉浸并隐藏查找栏；Esc 关闭查找但不恢复工具栏。 |
| 导出弹窗 Tab / Esc | Tab 不切换沉浸；Esc 关闭弹窗。 |
| 弹窗 Esc 双消费 | `Ignored` 键盘事件可能同时走弹窗分支和独立 `escape` 订阅，`dialog_serial` 增加两次；`Captured` 时一次。 |
| 整理/侧栏拖出与失焦 | 拖出 bounds 后 release 仍按最后预览提交；Esc 不清拖动，失焦不取消，第二次 release 不再提交。 |
| 删除当前阅读页 | 从第 2 页删除当前页后回到首个幸存页，而不是原下一页；撤销后仍停留该页。 |
| Save As 不同目标 | 原子复制到新目标，并把 `DocInfo.path` 更新为新目标。 |
| 保存后的 source | source 重新编号，`DocInfo.id` 保留；三种页面顺序重置为 identity。 |

标注只验证已知坐标、CropBox、四向旋转、混合尺寸、source 重排、缩放/滚动/DPI/放映 resize 对齐和覆盖层移动零新增 tile；没有实现标注 UI、存储、扁平化、读写或生产绘制入口。

## 8. 用户实机验收清单

建议 baseline 与 candidate 使用同一测试 PDF 的独立副本。先跑第 1 条长路径，再分项检查；自动化和实机结果分栏记录。发现问题时记下候选 SHA、样本页、操作顺序、窗口/DPI、baseline 与 candidate 的差异。

用户在旧包重现了放映中 Tab 唤出工具栏后双页右页缺失，以及顶部双击区域和图标不同步。新包优先复验两条路径：双页 → 放映 → 连按 Tab → Esc；上方空白双击最大化 → 在胶囊间背景双击还原 → 反向再做一次，同时观察图标与窗口落点。下表“待测”指用户对新包的验收。

| 顺序 | 操作 | 肉眼和手感重点 | 实机结果 |
|---|---|---|---|
| 1 | 单页第 8 页 → 双页右页 → 中键拖动 → Tab → Shift+F5 → 翻页/End → Esc → Tab | 开始页、结束页、双页与缩放恢复、原窗口尺寸、光标和工具栏出现时机；无跳页、闪白。 | 待测 |
| 2 | 整理中跨页多选、拖动预览、连续换视图，分别用 F5/Shift+F5，退出后双击缩略图 | 首页/焦点起播差异，结束页揭示，选择与导航互不干扰，Magic Move 起落位置正确。 | 待测 |
| 3 | 亮暗、宽窄窗口，侧栏、书签、搜索、页码框、文件菜单、五类弹窗、按键和 Esc | 中文字体、圆角、留白、分组、按钮态、焦点、关闭顺序及文字清晰度与原版一致。 | 待测 |
| 4 | 慢滚/快滚/回弹、缩放、侧栏导航、整理重排、旋转、删除，动画进行中再次操作 | 跟手性、末帧、过渡中断、高清补齐、旧页缓存；观察停顿、重影、透明残留。 | 待测 |
| 5 | PDF/图片拖入、编辑后撤销重做、搜索复制、书签与链接、提取、压缩、图片/Markdown 导出、打印对话框、保存/另存 | 对照输出内容、页序、文字、旋转和尺寸；取消/失败后仍可继续。正常关闭重开复查阅读记录。 | 待测 |
| 6 | 大 PDF、系统缩放、最大化/还原、实际显示器切换和触控板（设备可用时） | 放映占屏、逐页居中、退出落点、光标约 3 秒隐藏、空闲安静；缺项按未验证记录。 | 待测 |

## 9. 复现命令与证据索引

在仓库根目录使用 PowerShell 7：

```powershell
cargo fmt --check
cargo test --locked -- --test-threads=1
cargo clippy --locked --all-targets -- -D warnings
git diff --check
cargo build --locked
pwsh -File scripts/build-windows.ps1 -OutputDirectory '../TEMP/refactor-20261129/rebuild-c651c13'
& '../TEMP/refactor-20261129/rebuild-c651c13/Folio Flow.exe' --help
```

在 `c651c13` 或仅更新文档的后继提交运行上述命令。当前候选证据见第 0.1 节。以下索引保留阶段 8 的原始证据，快照与性能复现命令见 `docs/DEVELOPMENT.md`。

| 证据 | 路径 |
|---|---|
| 最终自动检查 | `stage-8/validation-final/` |
| 最终快照与比较 | `stage-8/snapshots-final/`、`stage-8/snapshot-comparison-final.txt` |
| 最终原生探针 | `stage-8/presentation{,-baseline}-final/`、`stage-8/mixed-presentation{,-baseline}-final/`、`stage-8/native-probe-comparison-final.txt` |
| 最终性能原始记录 | `stage-8/performance-final/runs.json`、`stage-8/performance-final-run.log` |
| 最终性能解析 | `stage-8/parse_performance.py`、`stage-8/performance-analysis-final.txt` |
| 环境与样本指纹 | `environment-fingerprint.txt`、仓库 `docs/ARCHITECTURE_AUDIT.md` |
| 最终复审修复 | 提交 `1d37ab4`、`docs/REGRESSION_BASELINE.md` |

以上路径均相对于 `../TEMP/refactor-20261129/run-550a5ed-01/`，除非另有说明。候选包、基线包和证据目录都是本地独立目录；本次交付不包含推送、Release 发布或共享基础设施修改。
