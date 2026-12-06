# 编辑边界

2026-12-06。多文档重构之后，下一次改动要能只打开一个目录。这份文档是那次整理的范围。下面每一项都已经落地。行数是结果，不是目标：经常一起改的实现放在大约 400 到 900 行；超过大约 1200 行、而且混了两件会独立变化的事，才拆开。`theme.rs` 和 `motion.rs` 是稳定令牌，保持单文件。

阅读器、标注、引擎 worker、顶部工具栏已经按这个标准切开，不再动。

## 1. 原生窗口按平台表面拆开

`src/app/native_window.rs` 同时放了拖出卡片、落点命中、macOS AppKit、Windows 边框和自定义光标。

- `native_window/ghost.rs`：拖出卡片，以及落点命中。命中时要短暂藏起那张卡片，所以这两件事留在同一个文件。
- `native_window/macos.rs`：AppKit 窗口、触控板和演示模式。
- `native_window/windows.rs`：DWM 边框、客户区子类、调整大小命中、自定义光标。子类窗口过程同时处理边框和光标同步，不再往下拆。
- `native_window/mod.rs`：触控板手势类型，以及原来的 `native_window::` 入口。调用方路径不变。

会话转移仍在 `window_host.rs` 和 `tabs.rs`。那里已经是归属权威，不挪进原生窗口模块。

## 2. 侧栏把页面画布和外壳分开

`src/ui/sidebar.rs` 把书签列表和页面拖拽画布写在一起。

- `sidebar/mod.rs`：状态、书签、页眉页脚、宽度拖杆、`view` 入口。
- `sidebar/pages.rs`：页面缩略图画布、命中、拖拽和滚动。

`PageLayout` 留在外壳里，因为侧栏状态的滚动和可见行也用它。

## 3. 对话框按面板分开

`src/ui/dialog.rs` 把设置、关于、隐藏选项、离开确认和导出压缩写在一个 `view` 里。

- `dialog/mod.rs`：`Kind`、`State`、共用控件和外壳。
- `dialog/settings.rs`：设置、关于、隐藏选项。
- `dialog/export.rs`：离开确认、导出和压缩。

## 4. 局部消息收进各自模块

`Message` 里上百个平铺变体。阅读器和标注已经是 `Message::Viewer(...)`、`Message::Annotation(...)`。同一做法用于只服务一个面板的事件：

| 模块消息 | 收进去的事件 |
| --- | --- |
| `sidebar::Message` | 页面帧、点击、拖拽、滚动、滚轮、宽度、书签展开和跳转 |
| `organizer::Message` | 整理视图的帧、滚动、点击、拖拽、网格尺寸 |
| `dialog::Message` | 对话框内部选项、确认、关闭、离开选择、导出目的地 |
| `crop::Message` | 裁剪开关、范围、拖框、应用和取消 |
| `tabs::Message` | 选择、关闭、步进、编号、悬停、按下、条内拖拽 |
| `FindMessage` | 打开查找、输入、提交、上一个下一个 |

设置里的主题、语言、滚轮偏好仍是应用消息，它们改的是窗口偏好，不是对话框草稿。拖出、移入和合并窗口仍是应用消息，它们改的是窗口宿主。保存、打开、撤销也留在应用消息里。

每个模块消息的 `match` 从 `update/mod.rs` 挪到 `update/` 下的同名文件。视图仍返回 `app::Message`，局部事件包在对应变体里。

## 5. 文档更新仍放在 `App` 上

保存、裁剪提交、旋转和删除都会走到 `commit_edit`、对话框、toast 或作业序号。这些属于窗口。把函数签名改成只接收 `&mut TabSession` 会把同一次提交拆成两截，调用方还是得把 `App` 传进来。

会话状态的边界保持现在的 `App::tab: TabSession`。纯会话数据继续放进 `TabSession`；会打开对话框、播放编辑动画或登记作业的处理函数继续接收 `App`。

## 6. 多标签集成测试单独成文件

`app::tests` 必须留在 `app` 的直接子模块里，才能调用 `App` 的私有方法。因此不把测试挪进 `tabs` 的孙子模块，而是用 `include!` 把多标签场景放进 `src/app/tab_tests.rs`，模块身份不变。

## 7. 架构记忆和代码一致

`conventions` 记忆里还写着 `app.rs` 约 9200 行。实际入口已经是 `src/app/mod.rs`。这项只更正那条过时定位。
