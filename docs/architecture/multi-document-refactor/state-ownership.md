# 状态所有权

| 状态 | 当前所有者及例子 | 建议所有者 |
| --- | --- | --- |
| 偏好、最近文件、阅读位置持久化、外部打开协调 | `App`、reading store、`instance`；每进程窗口持状态 | 应用服务与已有持久化层。各窗口投影全局偏好。 |
| 焦点、尺寸、标题栏和菜单、窗口快捷键、动画订阅 | `App`、`WindowRuntime`、`Motion`、native window | 窗口。运行期交互以窗口和发起时的标签为目标。 |
| 标签顺序、选中、拖拽、关闭动效 | `tab_slots`、`active_tab`、`TabDrag` | 窗口的有序 `TabId` 列表与按 ID 索引的条目。动画保留退出时的标签身份。 |
| 路径、加载、PDF/图片、页序、编辑历史 | `TabSlot.path`，活动 `App.tab` 或非活动槽位中的 `TabSession`，以及 worker `Session` | 标签内文档会话协调 Engine、内容、稳定页面身份、dirty 以及编辑历史。路径仅用于定位与查重。 |
| 标注内容、标注工具、文字编辑、撤销重做 | `TabSession.annotation`、`undo_timeline`/`redo_timeline` 与 `edits`，指针状态部分留在 gesture | 内容及有一致顺序的撤销历史归文档，选区、工具与草稿交互归阅读视图，窗口按现有语义提交或取消。 |
| Reader/Organizer/Presentation、缩放、导航、搜索与侧栏 | `TabSession.viewer/view_mode/organizer/find/navigation/reader_sidebar_open`，`App.sidebar` 与放映窗口控制 | 每标签阅读视图持有页码、视口、搜索呈现、侧栏意图及各模式状态；全屏、光标和恢复窗口矩形归窗口。保持当前模式间页序和位置同步。 |
| 裁剪、外部拖入、编辑转场、文件对话框 | `TabSession.crop` 和窗口的 `external_drop`、`edit_animation`、`dialog`、`jobs.dialog_serial` | 有持久意义的裁剪会话归标签视图；指针捕获/转场/原生 modal 归窗口，携带明确来源。 |
| 保存、导出、编辑任务、打印 | `AsyncJobs`、Engine 队列、独立 print channel | 文档任务记录归发起会话，窗口负责 modal/toast 表现；打印保留窗口级可追踪任务及来源快照，关闭标签后仍可完成。 |
| tile、缩略图、文本、页面对象和线程 | Viewer、worker `Session` 与 Engine `Guard`，窗口 hot 策略 | 数据留在实际消费者；窗口或进程协调预算，按可见性、可重建性和测量数据驱动淘汰。 |

持久的身份适用于尚未加载的标签。一个标签中的文档更换使用新的加载代次。一次重新打开、同路径保存或源文件路径变化如何影响引擎文档 ID，以现有完成事件及快照语义为准。

## 跨窗口归属补充

| 所有者 | 权威状态与移动语义 |
| --- | --- |
| 应用根状态 / Session Registry | 唯一 `TabId → {当前窗口、加载代次、会话}`。会话含未保存的标注和页编辑、统一历史、阅读视图语义、Engine 和任务状态，移动只变更所有者。 |
| 窗口协调与 WindowState | `WindowId → WindowState` 管理创建/就绪/关闭、转移计划、每窗口顺序和选择。焦点、DPI、HWND/NSWindow、窗口几何、modal、Widget Tree、renderer、surface、GPU 纹理和拖动动画归窗口。 |
| 阅读视图 | 页码、逻辑缩放、滚动锚点、侧栏及模式意图随 TabId；窗口可见区变动只更新投影。Viewer RGBA handle、缩略图、文本、兼容瓦片随会话；无法直接移用的纹理在目标上传。 |
| 异步与后端 | Engine/worker 与 PDF 句柄跟会话，任务用 TabId、代次和请求标识，完成时查当前归属。打印保留独立任务身份及现有取消/关闭语义。渲染后端只处理文档会话与结果，没有窗口所有权。 |

上述表取代前表中“窗口条目的文档会话所有权”。窗口拥有引用与布局，应用持有会话。逻辑归属与渲染部署分别演进。
