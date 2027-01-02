# 平台与上游基线

简体中文 · [English](../../en_us/adr/platform-and-upstream.md) · [返回 ADR 索引](README.md)

## 采用 ELYTerminal 作为原生终端基线

Loomterm 需要保留成熟的终端交互、GPU 绘制和 Windows 系统集成，因此采用 ELYTerminal 的固定源码、Alacritty/VTE Fork、ConPTY 与 GPUI 平台 Fork。旧工程提供生命周期和测试经验，迁移以新运行时的资源所有权、许可和实际收益为准。[上游与版本](../upstream.md)

## 保持单一 GPUI 类型体系

根 Workspace 统一固定与 Ely 同一提交的 GPUI 0.3.0 补丁源和 Ely-GPUI-Components，保持单一类型树并满足无头依赖检查。官方 GPUI 0.3.0 会丢失 Windows 剪贴板文件，并让低层控件收到上层对话框的点击；仅替换平台后端则会造成 AccessKit 类型冲突，且最小补丁联测未覆盖全部可达路径。升级时逐项复核仍需保留的补丁。[上游与版本](../upstream.md)

命令面板复用现有快捷键 Action，终端命令和输入模式重置由 Daemon Runtime 执行，使手动操作与 Shell 集成共用同一终端状态。

*替代说明：本决策取代早期引入 `gpui-kit` 作为补充组件库的方案；v0.1.0 已移除零源码引用的 `gpui-kit`。*

## Windows 以 MSVC 为首选

Windows 原生开发首选 MSVC 和 Visual Studio Build Tools，保证编译、运行及系统组件验收使用同一工具链，同时保留 GNU／MinGW 后备路径。[构建与验证](../develop.md#构建与检查)

## 在 `loom-platform` 收口透明材质与 Shell 探测 FFI

为维持 `crates/loom-ui` 与 `apps/loomterm-desktop` 的 `#![forbid(unsafe_code)]` 约束，并保证 `INV-01` 无头依赖闭包不引入 GPUI，Windows 11 Mica 检测、窗口圆角与边框配置、各平台 Shell 探测以及家目录解析统一沉淀到 `crates/loom-platform::{backdrop, shells}`，对外仅暴露安全接口。
