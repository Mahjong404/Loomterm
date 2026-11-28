# Loomterm

Loomterm 是基于 ELYTerminal 的原生终端工作区。当前仓库是初始化基线，保留上游 GPUI 界面、TerminalView 和 Alacritty/ConPTY 栈。独立 Daemon、Client 边界和正式 Control CLI 仍处于架构设计阶段。

- [架构](docs/architecture.md)
- [已确认的未来功能](docs/todo.md)
- [固定上游、许可证与 Windows 验证](docs/upstream.md)
- [ELYTerminal 中文参考文档](README_zh.md)

本地 Windows 构建使用 `scripts/loomterm-windows.ps1`。项目有独立的设置、运行数据、缓存和控制文件位置。上游发布流程和打包脚本保留为参考。应用内的上游更新、Explorer/PATH 注册和系统默认终端注册在初始化基线禁用。
