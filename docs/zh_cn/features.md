# Loomterm 功能

简体中文 · [English](../en_us/features.md)

## 工作区

- 用标签页、分组和分屏整理 Shell。配置文件可指定名称、启动命令和目录。从命令面板运行操作，在快捷键设置中将常用操作固定到侧栏。
- 关闭主窗口后，Daemon 保留工作终端。重新打开界面可继续使用仍在运行的 Shell、程序和历史。Daemon 重启后恢复保存的布局与启动信息，用户打开 Pane 时启动新 Shell。
- 左右侧栏可折叠并拖动调整宽度。Files 跟随活动 Pane 报告的目录，Git 面板处理本地仓库。使用 SSH 时，远端 Shell 可通过 OSC 7 报告目录，Files 使用单独的 SSH 连接且不提示输入密码。
- 支持主题、终端与界面字体、背景图和透明度。模糊及窗口材质取决于系统和桌面环境。

## 终端

- 支持 256 色、真彩、宽字符、组合标记、输入法及 xterm、Kitty 键盘和鼠标协议。使用 [快捷键](keys.md) 搜索历史、拖选、复制、粘贴和调整字号。滚动时可保留选区。
- 支持 Kitty 图像与动画、OSC 通知和剪贴板协议。终端程序的剪贴板请求受用户许可和活动窗口约束。系统通知功能取决于平台。
- 受支持的 Shell Integration 报告目录、标题与命令结果。符合条件的命令结束后，Runtime 会重置遗留的输入模式。也可运行「重置输入模式」命令。
- 活动 Pane 的命令和 Agent 状态显示在对应标签页。程序可通过已有的 OSC 信号报告状态。Herdr 的外部记录通过可选集成提供。

## 工具与系统集成

- 设置中的命令行控制开关启用 `loomterm ctl sessions`、`read`、`send` 和 `key`。这些命令经同用户本地 Daemon 访问工作终端。Windows GUI 发行构建可使用管道或重定向接收 CLI 输出。
- 使用 `loomterm -d FOLDER` 在指定目录启动，或使用 `loomterm -e PROGRAM [ARG...]` 打开指定程序。
- Windows 可通过设置将 Loomterm 选为默认 Terminal，Daemon 持有接管的控制台。应用安装及更新见[安装指南](install.md)。
