# Repository Guidelines

- 修改或排查 Rust 代码前，优先使用 Serena 的符号工具（`get_symbols_overview`、`find_symbol`、`find_referencing_symbols`）定位结构体定义与调用链，避免直接读取整个大文件或仅靠正则全局替换。

## 双平台编译与 UI 差异注意事项（Windows / macOS）

1. **最大化 / 最小化 / 关闭按钮（红黄绿交通灯）处理**
   - 实机 macOS（`#[cfg(target_os = "macos")]`）始终使用系统原生 AppKit 交通灯，[src/ui/chrome/macos.rs](src/ui/chrome/macos.rs) 的 `traffic_lights()` 仅预留 `TRAFFIC_LIGHTS_WIDTH` 占位空白，**禁止**在实机 macOS 启用自绘红黄绿按钮以免重影。
   - 带 `× / − / 斜向展开` 矢量图形的自绘红黄绿按钮仅在非 macOS 平台（`#[cfg(not(target_os = "macos"))]`）启用 macOS UI 模式时渲染；[src/ui/icon.rs](src/ui/icon.rs) 中 `Icon::MacClose / MacMinimize / MacMaximize` 需保留 `#[allow(dead_code)]`，避免 macOS 下 `clippy -D warnings` 报未用警告。
   - 不要在 Windows 上盲改 `src/app/native_window.rs` 中 `#[cfg(target_os = "macos")]` 的 `objc2` 代码；如需调整实机 macOS 切到 Windows UI 时的原生交通灯显隐，请在 Mac 实机上修改并编译验证。

2. **macOS UI 模式下点击文档名唤起文件子菜单（不同步至实机 macOS）**
   - [src/ui/chrome/macos.rs](src/ui/chrome/macos.rs) 中点击文档名触发 `Message::ToggleMore` 唤起文件子菜单的交互**仅限非 macOS 平台**（`#[cfg(not(target_os = "macos"))]`），用于弥补 Windows/Linux 缺少系统顶部菜单栏的问题。
   - **实机 macOS 已有原生顶部菜单栏，不需要同步此逻辑**，文档标题在 macOS 上保持纯文本展示。

3. **跨平台条件编译与验证**
   - 改动带 `#[cfg(target_os = "macos")]` / `#[cfg(not(target_os = "macos"))]` 分支的函数、常量或导入时，注意另一平台的 `dead_code` / `unused_imports` 检查；在 Mac 实机拉取后执行 `cargo clippy --all-targets -- -D warnings` 与 `cargo test` 复验。
