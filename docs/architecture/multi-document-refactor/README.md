# Folio Flow 多文档重构

Phase 0 · 2026-12-06。基线 `d29604f1a74940bc8e5c4dbf7201164e46fcaba7`，从当时本地 `master` 创建 `refactor/multi-document-architecture`。本地 `origin/master` 跟踪引用指向同一提交。原有 `docs/TECH_DEBT_0_5.md` 修改和三个未跟踪入口原样保留。源码基线与该提交一致。

- [现状与五项主要问题](current-architecture.md)
- [状态所有权对照](state-ownership.md)
- [调用链与事件路由](dependency-map.md)
- [上游比较与目标架构](target-architecture.md)
- [跨窗口可行性与 Iced 生命周期](cross-window-feasibility.md)
- [迁移与回滚边界](migration-plan.md)
- [验证基线与验收清单](regression-checklist.md)
- [跨窗转移备忘](transfer-map.md)
- [决策记录](decisions.md)

通用资料沿用 [开发说明](../../DEVELOPMENT.md)、[输入分发](../../INPUT_DISPATCH.md)、[性能方法](../../PERFORMANCE.md) 和 [历史回归基线](../../REGRESSION_BASELINE.md)。本目录按基线提交和符号定位。后续每阶段更新对应所有权、决策和验证状态。实施已获授权。Phase 1（2c6535b）已将标签选择、点击、悬停、拖拽及延迟关闭切换为稳定 TabId。Phase 2（c640a7a）已将已加载会话集中到 TabSessions，切换只改变当前引用，惰性后台标签仍按需打开。Phase 3 已把页编辑与文件作业的待处理状态放入发起会话，窗口继续拥有原生对话框与独立打印任务。另存、提取、导出和打印对话框回执带发起 TabId，消费前同时验证标签、文档和请求序号。Windows 可恢复窗口创建原型已验证 Native/Surface 错误和重试。Folio Flow 主窗口已迁入 Iced daemon，窗口命令和原生输入按 Iced WindowId 路由。Windows 产品已接入可恢复的同进程第二窗口。窗口宿主的会话目录是归属权威：每个已加载会话只检出给一个窗口，窗口保存顺序和选中项。引擎唤醒走宿主，结果送到当前归属；发起窗关闭后仍可消费。拖出到新窗口会等目标窗就绪后转移同一会话，创建失败、超时、目标提前关闭或迟到回执都保留源标签。拖入已有窗口会立刻转移同一会话；松开点落在另一扇已打开的窗口上时，也移入该窗而不是再开一扇。同进程合并一次提交全部标签，世代不一致或文档忙碌时一个都不移动，相同路径的两个活会话都保留，目标窗原选中项不变。其他进程的合并仍按路径重开。入口窗仍负责旧进程间 IPC。下列审计与依赖文档描述原始基线。
