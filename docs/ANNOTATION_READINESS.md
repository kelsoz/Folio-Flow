# Folio Flow 标注准备

- 更新日期：2026-11-29
- 基线：`550a5edfd05ea57031a622e7b325185a4b8f54e7`
- 范围：几何、页面身份、输入与覆盖层的最小验证；不实现标注 UI、标注数据模型或存储格式
- 锁定的 PDF 栈：`pdfium-render 0.9.4`，`pdfium_latest`（绑定 API 版本 `7881`）+ `thread_safe`
- 本机运行库：`pdfium.dll`，7,211,520 字节，SHA-256 `79d4676b656cfb1abcea88f9ade3b4b0826c5200382db5f4ec72a636c598c118`

## 1. 结论

现有 Reader 已经具备标注所需的页面布局、设备像素对齐、瓦片缓存和 source/slot 映射。阶段 7 增加了确定性几何 fixture 和测试，验证：

- PDF 原始空间经 CropBox、旋转到显示页空间的绝对坐标与往返转换。
- 严格页面命中与文字拖选最近页命中可以分开存在。
- 固定 source 矩形在单双页、缩放、平移、滚动、分数 DPI、放映 resize、旋转和重排后保持对齐。
- 覆盖层使用当前 `page_rect`，旧瓦片回退和高清瓦片替换不会改变它的位置。
- 静止视口且瓦片已就绪时，仅移动覆盖层矩形不会改变 `Wanted`，新增 tile 数为零。

本轮没有把测试矩形加入生产绘制路径，也没有新增正式标注入口。下一阶段仍需独立设计标注业务、历史命令、存储与输出合成。

## 2. 坐标链与线程边界

| 空间 | 单位与原点 | 当前入口 | 有效期与线程 |
|---|---|---|---|
| PDF 原始页空间 | point；MediaBox 左下角为 `(0,0)`，x 向右、y 向上；CropBox 可带非零偏移 | worker 内 `PdfPage`、`PdfRect`、`ViewMap::new` | PDFium 页句柄只在 worker；原始坐标是未来持久化标注的候选空间 |
| 显示页空间 | point；左上角为 `(0,0)`，x 向右、y 向下；CropBox 与页面旋转已生效 | `engine/text.rs::Rect`、`Anchor.x/y`、`DocInfo.pages` | 纯数据可跨线程；`Anchor.page` 是当前 Viewer 物理 slot，不是永久 source 身份 |
| 逻辑视口空间 | logical pixel；Viewer 视口左上角为 `(0,0)` | `Viewer::device_rect` → `page_rect` | UI 线程；`page_rect` 是先按设备像素取整再除以 `scale_factor` 的权威页面矩形 |
| 设备空间 | physical pixel；视口左上角为 `(0,0)` | `device_rect`、`page_pixels`、`TileKey` | UI 缓存键与 worker 渲染请求；瓦片边长为 510 设备像素 |
| 窗口空间 | logical pixel；窗口客户区 | Iced 事件位置经 widget layout 转换 | UI 线程；标注工具必须先扣除 Viewer 在窗口中的 origin |

`ViewMap` 用 PDFium `points_to_pixels` 在 scale 64 下探测三个点，恢复仿射变换。页旋转为 90° 的整数倍时，两个轴被取整为单位向量。当前 fixture 中矩阵行列式为 `±1`，因此逆变换可由转置/行列式直接恢复；测试对 0/90/180/270° 均验证了往返。若未来支持非正交矩阵、任意旋转、镜像或非单位 UserUnit，必须先重新证明轴正交与尺度假设，不能直接复用当前逆变换。

`Viewer::page_rect` 同时服务页面、瓦片、搜索/选区覆盖层和阶段 7 的测试覆盖层。覆盖层不得从旧瓦片分辨率推导位置；高清瓦片到达只替换纹理，不改变逻辑页面几何。

### 2.1 严格命中与最近页命中

- `Viewer::locate` 保留原行为：按当前行选择最近页，页外和双页中缝也可能返回 `Anchor`。文字拖选、链接与缩放锚点继续使用它。
- 测试中的 `Viewer::locate_strict` 只在可见页矩形包含指针时返回锚点；页外、中缝和空文档返回 `None`。它复用同一个 `anchor_at` 换算，不复制第二套坐标公式。
- 当前严格命中仅在 `#[cfg(test)]` 中存在，用于证明扩展位置与算法；正式标注工具实现时再按相同规则提取到生产覆盖层模块。

### 2.2 文档与 source 身份

`PageOrder` 提供 source 与 Viewer slot 的双向映射，但 source 只在当前文档及其编辑基线内稳定：

- 打开新文档时 identity 重置。
- 成功保存后 worker 的 source 基线重新编号，`DocInfo.id` 可能不变，因此文档 ID 不能单独标识 source 基线。
- 编辑成功产生新的 `DocInfo.id`；`App.viewer_order` 与编辑期望对齐后，source 导航必须经 `viewer_order.slot_of` 解析。
- `Anchor.page`、瓦片 `TileKey.page` 和文字结果中的 page 都是当前物理 slot。未来标注若只保存 slot，会在重排、插入或删除后错接页面。

阶段 7 的 source 覆盖层测试用 `PageOrder::slot_of(source)` 定位，覆盖五种旋转/尺寸页面并故意重排 source，确保不是把 source 当 slot 使用。生产标注模型仍需决定跨保存、跨文件以及删除/undo 后的身份策略。

## 3. 确定性几何 fixture

`tests/fixtures/geometry.pdf` 由 `tests/fixtures/make_geometry_fixture.py` 生成。五页都有非零 CropBox；前四页 MediaBox 相同但旋转分别为 0/90/180/270°，第五页为不同 MediaBox 尺寸。每页在 PDF 原始坐标 `[100,150,180,210]` 处绘制同一个非对称矩形。

| source | 旋转后显示尺寸 | 显示页空间中的已知矩形 |
|---:|---|---|
| 0 | 512 × 672 | `[50,522,130,582]` |
| 1 | 672 × 512 | `[90,50,150,130]` |
| 2 | 512 × 672 | `[382,90,462,150]` |
| 3 | 672 × 512 | `[522,382,582,462]` |
| 4 | 732 × 532 | `[70,362,150,422]` |

复现：

```powershell
python tests/fixtures/make_geometry_fixture.py tests/fixtures/geometry.pdf
cargo test --locked view_map_matches_known_crop_rotation_and_mixed_page_geometry -- --nocapture
cargo test --locked ui::viewer::tests:: -- --nocapture
```

生成脚本是确定性字节输出；Rust 测试通过 `include_bytes!` 写入进程临时文件，不依赖工作目录中的生成步骤。

## 4. 覆盖层验证

对应原需求 Test D，测试覆盖：

- 单页/双页、混合页宽高、0.75/1.0/1.65 倍缩放、横纵平移与滚动。
- `scale_factor` 1.0、1.25、1.75；往返误差按逻辑像素断言不超过一个设备像素（并说明设备取整）。
- 放映从 800×600 到 1360×870 再到 900×500 的 resize。
- 页矩形裁切、视口裁切、页外矩形返回空。
- 0/90/180/270° 已知矩形与 source 重排后的对齐。
- 当前缩放瓦片就绪后旧 scale 回退，再替换为高清瓦片；前后覆盖层矩形完全一致。
- 仅移动测试矩形前后 `Wanted` 完全相等，tile cache 与 `received` 不变，新增 tile 数为零。

这些测试没有启动 GUI，也没有把矩形加入 `Viewer::draw`；它们验证几何与调度条件，不宣称已经实现高性能标注渲染器。

## 5. 原 PDF 标注与未来覆盖层

当前源码已经使用 PDFium 的标注渲染能力：

- Reader 瓦片：`worker.rs` 的 `PdfRenderConfig::render_annotations(true)`。
- 图片导出与纯图 PDF：`raster.rs` 的 `render_annotations(true)`。
- Windows 矢量打印：`print.rs` 使用 `FPDF_ANNOT | FPDF_PRINTING`。
- 链接读取：worker 遍历页标注，读取 link action 与 bounds；现有 fixture 已验证非 link 标注不会改变 link 顺序，非法 Launch 链接不会跟随。

必须区分三类内容：

1. **PDF 文件自带的标准标注**：由 PDFium 读取并绘制进瓦片/导出/打印。
2. **Folio Flow 未来的应用覆盖层**：目前不存在；不会自动进入 PDFium 瓦片、保存、导出或打印。
3. **已经扁平化或渲染进位图的标注**：不再是可编辑标注对象。

未来若把应用标注保存为标准 PDF Annotation，必须在同一时刻选择唯一绘制所有者：要么 PDFium 绘制且覆盖层隐藏，要么仅覆盖层绘制且导出时另行合成。否则同一标注会被 PDFium 和 Overlay 画两次。使用 Ink/Stamp 的 appearance stream、页面旋转后的外观、隐藏/打印标志、表单和签名兼容性均需单独 fixture 验证。

### 5.1 锁定版本能力边界

| 状态 | 能力 |
|---|---|
| 源码已使用 | 读取 link 标注；瓦片、栅格和打印时渲染标注；`save_to_bytes` 保存当前 PDFium 文档 |
| fixture 已验证 | 上述标注渲染调用存在于生产路径；现有 sample 覆盖 link 读取；阶段 7 geometry fixture 只验证几何，不含标注 |
| API 可见但未验证 | `pdfium-render 0.9.4` 提供创建 Ink/Square/Highlight/FreeText 等标注、设置 bounds/内容、删除标注，以及 Ink/Stamp 页面对象访问 |
| 不能据此宣称 | 创建后可编辑外观、保存/重开保留、跨阅读器兼容、页面导入/提取/压缩保留、矢量打印、签名/表单安全、扁平化输出 |
| 已确认限制 | 该 crate 的 `page/flatten.rs` 当前为 `unimplemented!()`；本轮不引入其他 PDF 编辑库，也不决定标注存储格式 |

运行库版本和哈希必须与候选包一起复核；仅锁定 Rust crate 版本不足以固定实际加载的 `pdfium.dll`。阶段 8 候选包中的 `pdfium.dll` 仍为上表哈希；最终 EXE 指纹、自动化结果和未验证范围见 `docs/REFACTOR_REPORT.md`。

## 6. 撤销、删除与输出影响

### 6.1 一次笔画或拖动如何进入历史

当前 `EditHistory` 保存的是页面顺序/旋转的 `EditState` 快照，不是通用文档命令历史。未来标注操作不能简单再开一个独立 undo 栈，否则“标注 → 删除页 → 撤销删除 → 标注编辑”的顺序会不一致。

建议下一阶段先定义统一文档命令边界：一次完整笔画或一次拖拽在 pointer-up 时形成一个逻辑操作；属性连续调整是否合并需产品确认。页面操作与标注操作共享同一顺序，历史快照或操作日志必须能恢复被删除页及其标注。重做窗口外是否永久丢弃删除页标注，也需要明确策略。

### 6.2 各输出路径从哪里取内容

| 路径 | 当前内容来源 | 未来应用覆盖层 |
|---|---|---|
| 保存 / 另存 | worker 当前 `PdfDocument.save_to_bytes()`，经隐藏临时文件、flush、`sync_all`、rename 发布 | 未实现；需决定写标准 Annotation、外部数据还是两者 |
| 图片导出 | PDFium 页面渲染，`render_annotations(true)`，再编码 PNG/JPEG | 未合成 |
| 纯图 PDF 导出 | 上述图片作为新 PDF 的页面图像；原生标注被视觉扁平化 | 未合成；需决定是否包含覆盖层 |
| Markdown 导出 | PDF 文本层 | 标注文字是否进入导出未定义 |
| 页面提取 | PDFium `copy_pages_from_document` | 标注保留能力未验证 |
| 矢量压缩 | 当前 PDFium 文档 `save_to_bytes` 后比较大小并原子发布 | 应用覆盖层不会保留；标准标注保留能力未验证 |
| Windows 打印 | PDFium 矢量打印，`FPDF_ANNOT | FPDF_PRINTING` | 未合成 |
| macOS 打印 | 系统打印路径 | 需按平台单独验证 |

任何输出失败仍应沿用阶段 5 的请求归属与原子发布规则，不能把半成品覆盖到原文件。

## 7. 原需求 Test C：新增一个标注工具的影响面

| 类别 | 模块与判断 |
|---|---|
| 可直接复用 | `Viewer::page_rect`、设备像素取整、瓦片/缩略图/文字缓存与 `Wanted` 去重、`PageOrder` source/slot 映射、单 worker/PDFium 互斥、原子文件发布、主题与 Motion |
| 需要扩展 | 独立标注 model/store/command 模块；Viewer 覆盖层绘制与严格命中；输入工具优先级和 capture；统一文档历史；worker 标注读写与保存；raster/print/compact/extract 的输出策略 |
| 需要协调但不应重写 | `App` 状态与 Message 总线、`PendingEdit`/`PendingJob` 所有权、`viewer_order` 对齐、编辑完成后的缓存失效 |
| 本轮无需修改 | 既有页面布局、滚动/缩放、导航、缩略图、搜索、快捷键、主题和动画调度；没有为假设中的标注类型引入插件系统 |

主要耦合障碍是：Viewer 当前直接拥有鼠标处理和页面绘制；`EditHistory` 只理解页面状态；`DocInfo` 没有跨保存稳定的页身份；应用覆盖层尚无输出合成路径。这些是下一阶段应显式处理的边界，而不是本轮追加抽象的理由。

## 8. 推荐后续顺序

1. 明确产品需求：标注类型、选择/编辑手势、是否可保存为标准 PDF Annotation、外部数据策略、删除/undo 语义、导出与打印选项。
2. 用独立 fixture 验证 PDFium 标注创建、bounds、appearance、保存/重开、页面旋转、提取、压缩和打印；失败时再评估其他库。
3. 确定稳定页身份与统一文档命令历史，再实现标注 model/store。
4. 将严格命中与覆盖层几何从测试提取到独立生产模块，保持 `locate` 的最近页行为不变。
5. 在 Reader 输入分发中加入工具优先级，先做最小矩形工具，验证 capture、滚动冲突和移动端/触控边界。
6. 最后接通保存、图片/纯图 PDF、矢量压缩和打印，并用同一标注验证不重复绘制。

## 9. 未验证项与复现限制

- 非零 MediaBox 原点（本 fixture 的 MediaBox 均从 0 开始）、非单位 UserUnit、镜像/任意角度旋转。
- `ViewMap` 三个探测点失败时的回退路径；回退目前假设未旋转且不使用 CropBox 偏移，不能视为正确标注几何。
- 标准 PDF 标注的创建、外观生成、保存/重开、跨阅读器、签名/表单、扁平化和各输出路径保留。
- 真实 GPU 上的高频笔画、大量标注的缓存/纹理预算、触控与多显示器 DPI。
- 生产覆盖层渲染器和输入工具；本轮止于测试，不发布标注功能。
