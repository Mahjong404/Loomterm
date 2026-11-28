# Loomterm 实施设计

简体中文 · [English](../en_us/design.md)

[架构](architecture.md)记录产品约束和已确认的设计。本页记录由当前进程内实现迁往 Daemon 与 Client 的工程顺序和验收条件。

## 当前源码边界

| 职责 | 当前实现 | 迁移边界 |
| --- | --- | --- |
| 工作进程、PTY 与 Grid | `term/pty` 使用 `term/unix` 或固定的 Windows ConPTY 启动进程。Alacritty EventLoop 的线程持有原始 PTY 与解析器，通过共享锁操作唯一的 Term。GUI 持有 `Pty`，其 Drop 请求 Shutdown。Windows Adopt 走同一 EventLoop，另持 launcher handle。 | 保留 EventLoop、TTY、Term 和同一解析链。先在进程内建立独立的工作资源所有者，再让 Daemon 负责关闭和等待退出。 |
| 终端协议与元数据 | `Tapped` 在 VTE 前读取标题、目录、提示符、状态和输入模式。`PtyEvent` 的接收端在 `TerminalView::pump`。View 回写终端查询、聚合状态、执行通知和剪贴板交互。 | 先迁移可由运行时直接回答的查询，随后迁移有序元数据、颜色和维护调度。GPUI 处理桌面通知及剪贴板许可，Daemon 处理协议和超时。 |
| 滚动历史与图形 | `view/events` 按输出和滚动空闲时间压缩历史。`graphics` 保存逻辑图像、布局和动画，View 在绘制时推进动画并管理 RenderImage。 | 把压缩和逻辑动画推进交给 Runtime。保留 `term → graphics` 锁顺序。客户端持有 RenderImage、字体和 GPU 缓存。 |
| 布局、数据与控件 | `workspace`、`sessions` 和 `settings` 在 GPUI 进程内控制 Pane、分组、恢复和写入。`control` 的本地请求也发给 Workspace。 | 复用 Split、窗口、Files、Git、设置、输入和绘制。共享实体及持久化单写者移入 Daemon。Control CLI 走同一控制边界。 |
| Windows 系统接收 | `defterm/com` 接收 COM Handoff，经 `defterm`、`app`、`pty::adopt` 形成 GUI Pane。 | 保留 Handoff 和 Adopt 主体。用真实系统激活验证首个资源所有者、同步回调、launcher 先退出及 GUI 激活。 |

复用既有 Shell Integration、Windows bundled ConPTY、Unix PTY、Alacritty/VTE、GPUI Frame/Paint 和各平台适配。同一 Cargo 包内先建立模块依赖方向。Daemon 目标需要编译边界时，再按实际依赖划分。保留单份运行时。

预验证的 headless ConPTY 查询和退出测试可转为正式 Runtime 验收。复用 Job 生命周期、客户端异常退出、IPC 重连和 Kitty 绘制的验证方法。`through_conpty` 已提供无需 GPUI Application 的现成测试入口。旧 Loomterm 的 Runtime Registry、同用户端点和慢客户端边界有参考价值。旧 Herdr/Ghostty/TUI 的实现继续保存在旧历史。

## Feature 顺序与验收

| Feature | 依赖和范围 | 独立验收 |
| --- | --- | --- |
| Git 与工程基线 | 以新 Loomterm 继承的 ELYTerminal 历史建立主线，清理已确认的旧架构 PR 和分支。统一文档和 MSVC 构建入口。 | 本地与远端主线一致并继承固定上游提交。MSVC 验证和原生 Smoke 可复现。 |
| Terminal Runtime 的基础协议回复 | 自基线分支开发。让 `Pty` 在现有 EventLoop 上处理 `Event::PtyWrite` 与 `Event::TextAreaSizeRequest`。尺寸随现有 resize 路径更新，包含仅 cell 像素变化。View 继续消费 UI 事件。 | 真实 ConPTY 程序在无 GPUI 事件泵时获得 DA、字符尺寸和像素尺寸回复，resize 后读到新尺寸。原有 Kitty/Clipboard 协议测试及 GUI Smoke 通过。 |
| Runtime 所有权与退出 | 基于基础协议。分离设置快照、有序标题/目录/状态、颜色查询和历史维护，明确谁发起 stop、谁等待 worker 收尾。对桌面交互保留显式请求边界。 | 无 App 能启动、写入、读取并收到退出，主动 stop 可回收工作进程。空闲后压缩，输出后可恢复。颜色与 CLI 读取回归通过。 |
| 用户 Daemon 生命周期 | 依赖可独立启停的 Runtime。实现按需启动、并发启动互斥、运行实例身份、显式 stop 和空闲退出。随后接登录自启入口。 | 无 GUI 保留真实 Shell 的状态，正常退出和强杀调用者后可重新连接。覆盖第二实例、启动失败、父 Job 约束、无工作资源空闲退出和 stop 回收。 |
| 本地 IPC 与无 GUI Control CLI | 依赖 Runtime 和 Daemon。确定每用户 IPC、帧上限和身份，先实现可独立调用的 Terminal 创建、读写、退出与有序事件，再增加布局相关命令。 | 多 CLI 并发、错误和超时、慢读者、事件订阅与重连均有边界，PTY Drain 在背压下持续。真实无 GUI 创建并读写 Shell。 |
| Surface 与原生 GUI Client | 依赖 IPC。采用小范围有界完整快照接回 ELY Frame/Paint，接入单活动 GUI 与 Detach；在相同版本上接入输入、焦点、IME、历史、选区和搜索。 | 真正的原生窗口 Attach、关闭、重连均看到同一工作进程，覆盖 CJK、Emoji、组合字、尺寸、终端模式、输入和选择位置。 |
| Kitty 图像与桌面协议 | 依赖 Runtime 和 Surface。同步逻辑 Image/Placement/动画，客户端管理 GPU 资源。接入剪贴板授权、等待窗口和系统通知。 | 图像创建、替换、删除、动画和断线重抓；资源限额与释放；有/无活动 Client 时剪贴板授权、拒绝和超时。 |
| Tab、Pane、分组与持久化 | 依赖 Daemon、控制边界和 GUI Client。复用 Split 模型，迁移布局共享状态、独立 ID、可选分组和启动信息。扩展 Control CLI/Events。 | 无 GUI 创建的 Terminal 能被 GUI 发现。分组调整与 Split 不改变 Terminal 身份。Detach 后续用，重启后恢复布局和启动信息。 |
| Windows 默认 Terminal Handoff | 依赖 Daemon 生命周期和 GUI 激活。以系统 COM 接收真实会话，归入 Daemon 所有的 Terminal。 | 隔离 Windows 用户会话验证系统 Handoff、launcher 提前退出、重复激活、句柄回收和无活动 GUI 时恢复。 |
| 可靠性、性能与平台回归 | 各 Feature 同步做局部回归，最终覆盖完整链路。依据测量决定 Surface Delta、调度或缓存优化。 | 使用等价工作负载比较输入/帧延迟、CPU、内存、GPU 和 PTY Drain。覆盖长时间运行、Windows 物理键鼠与 IME，以及 macOS、Linux 原生行为。 |

每项 Feature 从当前有效的 `main` 分支开发。通过该项验收后审查差异、更新相关文档、合并并同步，再推进依赖项。

## 基础协议回复的切分

Alacritty 在解析输出并持有 Term 锁时通过 Listener 发出查询。候选实现由 Listener 使用原有 EventLoop 输入通道排队回复，复用 PTY 的写入路径。由 `Pty::resize` 在 Term 锁内同步更新查询尺寸，避免 Listener 回锁 Term，并保持初始尺寸、网格 resize 和像素尺寸的一致性。保持 Listener 的其他事件原有顺序，颜色和桌面请求仍由现有 View 适配。

扩展现有 `through_conpty` 子程序测试。测试只观察标题和退出事件，由子程序回读和验证回复。覆盖启动尺寸、调整网格后的尺寸和仅调整像素的尺寸。当前测试的尺寸回复由测试驱动手工完成。

## 当前待定设计

- Daemon 端点 ACL、就绪及实例标识由生命周期和 IPC Feature 验证。可评估 Windows Named Pipe、Unix Domain Socket。
- 空闲退出仍按 [架构](architecture.md) 定义的无 Terminal、任务与 Client 条件触发。时长随实际启动成本和常驻资源数据确定。
- Surface 编码和事件队列容量以满负载 Drain、重连和最新视口可见性决定。首个版本采用有界完整快照。
