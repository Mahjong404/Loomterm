# Loomterm 架构与产品决策记录（ADR）

简体中文 · [English](../../en_us/adr/README.md)

本目录按功能模块记录 Loomterm 当前生效的架构与产品决策，包括背景、理由、权衡与影响边界。

## 模块索引

| 模块 | 记录范围 |
| --- | --- |
| [平台与上游基线](platform-and-upstream.md) | ELYTerminal 原生基线、单一 GPUI 类型体系与补丁、Windows MSVC 工具链、`loom-platform` FFI 边界 |
| [终端引擎与协议](terminal-runtime.md) | `loomterm-runtime` 独立编译、PTY 通道协议回复与释放、OpenConsole 握手、配置传值、Metadata 聚合、空闲历史维护与协议扩展 |
| [双宿主、生命周期与持久化](host-and-lifecycle.md) | 用户级 Daemon 与本地端点、Windows 服务与进程独立性、Local/Service 双宿主切换、环境身份与故障恢复、Windows Handoff 与托盘 |
| [IPC、权限与协作控制](ipc-and-authority.md) | 三态主体起源与管理入口、双连接与有界事件日志、请求去重、写入顺序与撤权屏障、审批范围、Agent 事实与阅读回执 |
| [桌面工作区、渲染与交互](desktop-and-ui.md) | Workspace/Tab/Split/Pane 分离、视口分页与像素/动画预算、Winc 卡片与联动分层玻璃、动效与 Agent 状态样式、独立设置窗口、只读 Files/Git 面板 |
| [打包、更新与发行边界](packaging-and-updates.md) | Workspace 与四平台打包边界、Windows 整包事务更新与签名回滚、macOS/Linux 更新边界与安装验收约束 |

## 维护规则

- **按模块归档，不按阶段堆叠**：新决策直接写入对应功能模块，不再新增 `R0–R6` 或版本号章节。
- **只保留现行有效决策**：旧决策被替代时，直接更新为现行决策，并在对应条目用一句话注明替代关系；历史演进由 Git 提交记录保留。
- **双语同步**：`docs/zh_cn/adr/` 与 `docs/en_us/adr/` 保持同名文件与一致技术语义。
- **与相邻文档的分工**：待实施详细设计留在 [当前设计](../design.md)，正式架构与实现边界写在 [架构](../architecture.md)，普通源码修改由 Git 提交记录。
