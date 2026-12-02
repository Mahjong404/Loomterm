# 未来功能

简体中文 · [English](../en_us/todo.md)

## Terminal

- Terminal History 恢复。

## Workspace 与任务恢复

- 支持 Daemon 异常退出、外部宿主终止及重启后的工作环境和任务恢复，并与 Terminal History 恢复衔接。
- 支持可恢复的 AI Coding Agent Session、任务上下文和工作进度，降低对原进程持续运行的依赖。

## 发行与便携版

- 支持便携版 Loomterm。Client 自动发现、启动并连接 Daemon，无需选择 Windows 生命周期模式或依赖登录启动项、系统服务及预先运行的 Daemon。

## CLI

- 交互式单 Terminal Attach。
- 命令简化。具体设计由用户后续亲自完成。

## Tab

- 优化 Tab 的 Agent 检测和显示，改善 Agent 状态相关界面的视觉表现。

## GUI

- Client 和 Daemon 分离后，重新处理当前暂时禁用的宠物模块。

### Desktop Notifications

- 优化 Windows 桌面通知后的任务栏注意力状态。当用户点击通知横幅并成功切换到发出通知的 Terminal 或对应页面后，清除该通知所触发的任务栏应用图标 Requesting Attention 效果。

### Terminal Search

- 修复搜索框点击穿透及焦点异常。点击搜索框时，鼠标容易作用于下方的 Terminal 内容，搜索框未获得焦点。具体原因待确认，安排在 Client 与 Daemon 分离完成后处理。
- 修复搜索栏快捷键偶发失效。按 Ctrl+Shift+F 时，搜索栏有时未打开。触发条件及原因待确认，安排在 Client 与 Daemon 分离完成后处理。

## 维护规则

- 按功能分类记录未来功能设想。
- 所有新增条目和补充内容均须经过用户明确同意。
- 用户描述到什么详细程度，就记录到什么详细程度。
- 记录限于已确认的功能范围和实现细节。
- 实现优先级、实施顺序、开发阶段、负责人和预计工期由相应工程文档记录。
- 用户明确指定延期处理的产品缺陷可以记录在此。普通工程缺陷、技术债务和临时开发任务由各自的问题记录跟踪。
- 本文件独立于当前架构设计、实施规划及正常开发。
- 未来功能在获得实施授权后再进行必要的设计和抽象。
