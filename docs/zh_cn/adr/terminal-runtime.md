# 终端引擎与协议

简体中文 · [English](../../en_us/adr/terminal-runtime.md) · [返回 ADR 索引](README.md)

## 独立编译 Terminal Runtime

将可脱离 GPUI Application 运行的终端内核放入 `loomterm-runtime`，由 GUI 与 Daemon 直接依赖。独立包使 CI 能基于锁定依赖验证实际无头编译闭包。引用规则、Prompt 标记、剪贴板协议数据和逻辑图像留在 Runtime；拖放、导航、授权界面和 GPU 纹理由 Client 处理。

## 基础协议回复复用 PTY 的输入通道

将基础回写与像素尺寸回复放在 Runtime Listener，可在 View 事件泵暂停或缺席时继续应答。启动和 Resize 使用同一拟合后的尺寸。Listener 在解析期间调用，读取随 Resize 更新的尺寸快照，避免重复获取 Term 锁；复用 EventLoop 写入通道保留回复顺序且无需新增线程。[Runtime 与渲染](../architecture.md#6-terminal-runtime-与渲染分离)

颜色查询同样在解析时回复。Alacritty 将该条查询可见的 OSC 覆盖传给 Runtime Listener，使同一批输出内的 Set、Query 和 Reset 按流顺序生效。Listener 仅在无覆盖时读取 RGB 默认快照。默认值更新与解析共用 Term 锁，回复复用原输入通道；Alacritty 默认回调仍向其他使用方发送原有颜色请求事件。[Runtime 与渲染](../architecture.md#6-terminal-runtime-与渲染分离)

## Worker 在报告完成前释放 PTY

固定 Alacritty 的 EventLoop 返回值包含原始 PTY。由原有 I/O Worker 在退出后先析构返回的 EventLoop 和解析状态，再通知控制端并允许 join。这样关闭 Pane 和窗口不会把原生阻塞等待放到 GUI 线程，也无需为每个 Terminal 增加清理线程。Windows 启动句柄和管道修复直接应用于固定 Fork 的本地源码，保留终端协议与 Handoff 路径。[Runtime 与渲染](../architecture.md#6-terminal-runtime-与渲染分离) · [上游来源](../upstream.md)

固定版 OpenConsole 启动时发出 DA1 并等待最多三秒；早停时 HPCON 关闭先返回，但输出管道与工作进程会滞留到握手超时。由已有管道线程匹配启动序列并完成该次回复，使其独立于可能已停止的 EventLoop；关闭时限时等待回复写入再按原契约回收资源。系统 ConPTY 回退和外部 Adopt 保持原有协议路径。[OpenConsole 启动源码](https://github.com/microsoft/terminal/blob/v1.24.12741.0/src/host/VtIo.cpp#L179-L218)

## 按值传入 Runtime 配置

SettingsStore 在应用侧保存配置，Runtime 启动与实时更新共用仅含实际可调字段的值快照。Alacritty 继续持有已应用的默认值并按字段比较决定是否更新；其专用入口沿用主屏历史容量调整，保留程序通过 VT 设置的光标和键盘模式，并避免重复派发标题事件或整屏重绘。更新沿用 Term 与 Worker 既有锁序，与 Resize、协议输出及 Stop 协调。[Runtime 与渲染](../architecture.md#6-terminal-runtime-与渲染分离)

## 在输出扫描时聚合 Metadata 与命令状态

复用 `Tapped` 完成的协议识别与 Holder 判断，在 Worker 读到完整序列时按流顺序解析 OSC 133、备用屏切换和 OSC 7502，并更新 Shell 与 Agent 状态。Metadata 独立加锁，普通文本走原有扫描与 VTE 路径。Client 合并展示变化，通知保留触发时的标题、状态或命令耗时。按需借用字段保留现有 Records 容量限制，也让 Headless 调用方在无事件消费者时直接读取状态。[Runtime 与渲染](../architecture.md#6-terminal-runtime-与渲染分离)

只有确认空闲提示符、无草稿且持有输入控制权时才能提交 `run`。按命令编号等待，只保留有界的当前或最近命令文本，输出不可用时显式失败。

## 在 PTY Worker 上分批维护历史

复用现有 EventLoop 和两秒空闲策略，使无 GUI 会话也能压缩历史。两张 Grid 以环形存储物理槽位记录待维护位，滚动标记进入历史的行，解包标记生成解码副本的槽位；Resize、Reflow 和存储布局调整后按新边界重建索引。维护使用 Term 的非阻塞公平锁，每批最多 64 行并按列宽下调上限，在保留 PackedRow 编码、视口保护和按需恢复的前提下缩短单次持锁时间。可维护范围清空后，Worker 继续等待 PTY 或新的历史活动。[Runtime 与渲染](../architecture.md#6-terminal-runtime-与渲染分离)

## 仅做向后兼容的最小协议与快照扩展

日常终端体验复用现有双宿主、三态起源鉴权与单写入者提交屏障，不做破坏性返工。为支持可视细滚动条、富文本样式、光标形态与全历史搜索，仅以 `#[serde(default)]` 扩充 `ViewportSnapshot`（`history_size`、`cursor_shape`）与 `Style`（`flags`），新增 `Action::ScrollAbsolute` 与 `Action::Search`，并将 `loom-provider` 默认回滚历史 `HISTORY` 提升至 `10_000` 行，同时维持单帧投影与媒体内存预算不变。
