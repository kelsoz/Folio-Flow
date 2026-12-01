# Repository Guidelines

- 修改或排查 Rust 代码前，优先使用 Serena 的符号工具（`get_symbols_overview`、`find_symbol`、`find_referencing_symbols`）定位结构体定义与调用链，避免直接读取整个大文件或仅靠正则全局替换。
