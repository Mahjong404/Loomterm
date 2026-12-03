# Loomterm 实施设计

简体中文 · [English](../en_us/design.md)

[架构](architecture.md)记录产品约束和已确认的设计。本页记录由当前进程内实现迁往 Daemon 与 Client 的工程顺序和验收条件。

## 当前源码边界

| 职责 | 当前实现 | 迁移边界 |
| --- | --- | --- |
| 工作进程、PTY 与 Grid | `term/pty` 使用 `term/unix` 或固定 Windows ConPTY。Worker 持有 EventLoop、原始 PTY 及解析器。控制端可以停止、等待资源释放及 join。Windows Adopt 走同一 Worker。 | Daemon 复用该退出契约及平台 PTY 路径。 |
| 启动与配置 | `term/shell` 根据显式脚本目录准备 `Launch`。`Pty` 接收启动尺寸和 `RuntimeConfig`，并提供实时配置更新。 | Headless 调用方可复用相同入口。SettingsStore 的持久化及 GUI 配置留在应用侧。 |
| 终端协议与元数据 | `Tapped` 在 VTE 前识别输出，Runtime 聚合标题、目录、Shell 状态和 Agent Records，并回复尺寸、颜色与 OSC 7501 查询。 | Daemon 调用方显式提供终端默认 RGB。Client 处理桌面通知及剪贴板许可。 |
| 滚动历史与图形 | Runtime Worker 按 PTY 输出和历史访问安排 Scrollback 维护。`graphics` 保存逻辑图像、布局和动画，View 在绘制时推进动画并管理 RenderImage。 | Daemon 复用无 GUI 的历史维护。后续迁移逻辑动画，保留 `term → graphics` 锁顺序。客户端持有 RenderImage、字体和 GPU 缓存。 |
| 布局、数据与控件 | `workspace`、`sessions` 和 `settings` 在 GPUI 进程内控制 Pane、分组、恢复和写入。`control` 的本地请求也发给 Workspace。 | 复用 Split、窗口、Files、Git、设置、输入和绘制。共享实体及持久化单写者移入 Daemon。Control CLI 走同一控制边界。 |
| Windows 系统接收 | `defterm/com` 接收 COM Handoff，经 `defterm`、`app`、`pty::adopt` 形成 GUI Pane。 | 保留 Handoff 和 Adopt 主体。用真实系统激活验证首个资源所有者、同步回调、launcher 先退出及 GUI 激活。 |

第一阶段的 Runtime 通过早停和 Headless 综合回归验收。`loomterm-runtime` 沿现有 `Pty` 调用边界建立独立编译目标，沿用 Shell Integration、Windows bundled ConPTY、Unix PTY 和 Alacritty/VTE。GPUI Frame/Paint 留在 GUI。

Shell 引用规则、Prompt 标记和剪贴板协议数据进入 Runtime。GPUI 拖放、导航、桌面交互和系统 COM 接收留在应用侧。Daemon 可沿现有接口复用 Windows Adopt 及逻辑图形状态。独立动画调度和传输由后续 Surface 和图形工作承接。

预验证的 headless ConPTY 查询和退出测试可转为正式 Runtime 验收。复用 Job 生命周期、客户端异常退出、IPC 重连和 Kitty 绘制的验证方法。`through_conpty` 已提供无需 GPUI Application 的现成测试入口。旧 Loomterm 的 Runtime Registry、同用户端点和慢客户端边界有参考价值。旧 Herdr/Ghostty/TUI 的实现继续保存在旧历史。

## Feature 顺序与验收

| Feature | 依赖和范围 | 独立验收 |
| --- | --- | --- |
| Git 与工程基线 | 以新 Loomterm 继承的 ELYTerminal 历史建立主线，清理已确认的旧架构 PR 和分支。统一文档和 MSVC 构建入口。 | 本地与远端主线一致并继承固定上游提交。MSVC 验证和原生 Smoke 可复现。 |
| Terminal Runtime 的基础协议回复 | 自基线分支开发。让 `Pty` 在现有 EventLoop 上处理 `Event::PtyWrite` 与 `Event::TextAreaSizeRequest`。尺寸随现有 resize 路径更新，包含仅 cell 像素变化。View 继续消费 UI 事件。 | 真实 ConPTY 程序在无 GPUI 事件泵时获得 DA、字符尺寸和像素尺寸回复，resize 后读到新尺寸。原有 Kitty/Clipboard 协议测试及 GUI Smoke 通过。 |
| Runtime 所有权与退出 | 基于基础协议。Worker 退出、平台资源关闭和完成结果使用独立于 View 的生命周期。 | 无 App 验证真实 ConPTY 主动停止、自然状态、重复和并发退出、回收以及重复启停。应用正常退出等待 Runtime 收尾。 |
| Runtime 启动与配置快照 | 基于独立退出契约。统一 Spawn/Adopt 的配置转换，提取历史容量及默认光标的更新。 | 无 App 使用真实 ConPTY 启动进程、安装 Shell Integration、更新已运行的终端，并与 Resize、Stop 和输出交错。 |
| Runtime 元数据与 Shell 状态 | 基于启动与配置边界。按输出顺序迁移 Title、CWD、Shell Integration Reports、Command Status 与 Agent Status 的聚合。 | 无 App 可读取一致的终端状态。覆盖标题栈、目录、命令开始和结束、Reset、退出及通知消费。 |
| Runtime 协议服务 | Runtime 在解析时按顺序回答颜色查询。Client 在启动及有效主题变化时提供默认 RGB。 | 真实 ConPTY 程序验证启动即查询、OSC 覆盖和重置顺序、更新默认值以及无事件消费者时的回复。 |
| Runtime 历史维护 | Worker 按空闲期限分批处理待维护行。搜索、选区和 CLI 通过原 Grid 接口恢复历史。 | 真实 ConPTY 和 Unix PTY 在无事件消费者时压缩并恢复历史。覆盖环形存储、重排、Alternate Screen 和退出，使用原生构建审查滚动及搜索。 |
| ConPTY 早停修复 | OpenConsole 启动 DA1 握手由现有管道线程完成，bundled ConPTY 在关闭前限时等待回复写入。 | `through_conpty::lifecycle` 对照创建后即停、Shell 初始化中和就绪后停止。使用独立 Job，核对进程、Handle 和线程回收。 |
| Headless Runtime 综合验收 | 以早停修复为基线，核对 Runtime 运行入口、图形边界及现有编译耦合。 | 在无 GUI 的真实 PTY 中组合验证启动、Shell Integration、协议、状态、历史维护、多 Runtime 隔离和退出。 |
| Runtime 编译边界 | 依赖 Headless Runtime 综合验收。将单份终端内核移入 `loomterm-runtime`，由当前 GUI 和后续 Daemon 复用。 | 验证独立依赖闭包、各目标 bundled ConPTY、原生 PTY 回归、逻辑图形和 GUI 构建。 |
| 用户 Daemon 生命周期 | 依赖 Runtime 编译边界。实现按需启动、并发启动互斥、运行实例身份、显式 stop 和空闲退出。随后接登录自启入口。 | 无 GUI 保留真实 Shell 的状态，正常退出和强杀调用者后可重新连接。覆盖第二实例、启动失败、父 Job 约束、无工作资源空闲退出和 stop 回收。 |
| 本地 IPC 与无 GUI Control CLI | 2C 候选接入每用户端点。每个短连接传输一次长度受限的 JSON RPC，回复关联请求和实例。CLI 和 Native Client 共用同一连接实现。 | 真实受监督 Daemon 运行多个 Shell，验证输入、环境、读取、配置、退出和回收。独立启动及最终四平台验收依赖 User Daemon 候选。 |
| Surface 与原生 GUI Client | 依赖 IPC。采用小范围有界完整快照接回 ELY Frame/Paint，接入单活动 GUI 与 Detach；在相同版本上接入输入、焦点、IME、历史、选区和搜索。 | 真正的原生窗口 Attach、关闭、重连均看到同一工作进程，覆盖 CJK、Emoji、组合字、尺寸、终端模式、输入和选择位置。 |
| Kitty 图像与桌面协议 | 依赖 Runtime 和 Surface。同步逻辑 Image/Placement/动画，客户端管理 GPU 资源。接入剪贴板授权、等待窗口和系统通知。 | 图像创建、替换、删除、动画和断线重抓；资源限额与释放；有/无活动 Client 时剪贴板授权、拒绝和超时。 |
| Tab、Pane、分组与持久化 | 依赖 Daemon、控制边界和 GUI Client。复用 Split 模型，迁移布局共享状态、独立 ID、可选分组和启动信息。扩展 Control CLI/Events。 | 无 GUI 创建的 Terminal 能被 GUI 发现。分组调整与 Split 不改变 Terminal 身份。Detach 后续用，重启后恢复布局和启动信息。 |
| Windows 默认 Terminal Handoff | 依赖 Daemon 生命周期和 GUI 激活。以系统 COM 接收真实会话，归入 Daemon 所有的 Terminal。 | 隔离 Windows 用户会话验证系统 Handoff、launcher 提前退出、重复激活、句柄回收和无活动 GUI 时恢复。 |
| 可靠性、性能与平台回归 | 各 Feature 同步做局部回归，最终覆盖完整链路。依据测量决定 Surface Delta、调度或缓存优化。 | 使用等价工作负载比较输入/帧延迟、CPU、内存、GPU 和 PTY Drain。覆盖长时间运行、Windows 物理键鼠与 IME，以及 macOS、Linux 原生行为。 |

每项 Feature 从当前有效的 `main` 分支开发。通过该项验收后审查差异、更新相关文档、合并并同步，再推进依赖项。

## 本地控制边界

控制帧上限为 64 KiB。每个 Terminal 单次输入最多 8 KiB，共享 64 KiB 待写额度。整段在 PTY Worker 写完或丢弃时归还额度，部分写入期间仍计入上限。历史读取最多 128 行、6144 字节，保留 UTF-8 字符边界。调用者可通过 `new --env NAME=VALUE` 覆盖环境；CLI 传入自己的工作目录与 PATH。

客户端按序号读取最近 256 个事件，每页最多八个。最多两个请求可等待事件，每次最长 750 ms。过期游标收到 `resync` 和新的序号，调用者以 List 和 Inspect 重建状态，再从该序号继续读取。Inspect 返回 Runtime 的标题、目录、Shell 阶段、命令退出码及聚合 Agent 状态。

## 基础协议回复的切分

现有 `through_conpty` 用例通过原生控制台子进程回读设备属性、字符尺寸、文本区像素和 cell 像素。测试通过标题接收子进程读到的实际字节，覆盖启动尺寸、网格 resize 和仅调整像素三种状态。子进程复用独立 Job 清理机制，PowerShell 集成由单独场景验证。Runtime 的所有权和锁顺序见[架构](architecture.md#6-terminal-runtime-与渲染分离)和 [ADR](adr.md#基础协议回复复用-pty-的输入通道)。

## Headless Runtime 综合验收

Windows 的 `through_conpty::readiness::windows_headless_runtime_combines_shell_protocol_history_and_shutdown` 用真实 PowerShell 加载 Shell Integration，并通过附着到该控制台的原生探针回读协议回复。用例核对启动参数、目录、Shell 和 Agent 状态、尺寸及配色更新，以及 Unicode 历史压缩、读取与再次维护。第二个 Runtime 验证状态隔离及主动退出，首个 Runtime 验证自然退出和最终状态。两个 Runtime 使用独立 Job 中的受控工作进程，分别覆盖事件暂停消费和释放。

原生探针保存输入和输出控制台模式，协议回读后显式恢复，异常返回时由析构路径补做恢复。正式 CI 通过 Windows 原生测试执行此用例。

早停修复和综合回归合入后，依次建立 Runtime 的独立编译目标和 User Daemon 生命周期。IPC 事件队列、图像传输和系统默认 Terminal 激活按对应 Feature 实施。

## 用户 Daemon 生命周期

2A Runtime 编译边界、2B 用户 Daemon、2C Local IPC、2D Native Client 和透明连接已合入。`loomterm --remote` 通过 IPC 附加和切换 Terminal。Windows Release Smoke 核对了 GUI 正常关闭和强制结束后原 Shell 的变量及工作目录。2F 提供布局和启动信息持久化。完整任务恢复另行设计。

`loomterm-daemon` 提供生命周期控制、终端操作及有界状态读取。连接使用长度前缀和 JSON 请求，最大片段为 64 KiB，每个连接执行一个请求。Client 按需启动且核验实例身份。Windows ZIP 随 GUI 提供同目录 Daemon 和 bundled ConPTY。

Windows 按普通用户路径验收启动、重连、交互、停止和回收。受控 Job 测试验证启动者退出后保留 Shell 状态、关闭 Kill-on-close Job 后进程和端点消失，以及新实例拒绝旧 Terminal ID。条件合适时可额外运行验证合法脱离的底层测试。

## Kitty 图像与桌面服务

远程 Client 与 Daemon 独立刷新文字、控制操作及像素分页。循环动画可复用有界像素缓存。剪贴板和 OSC 99 通知复用平台 GPUI 操作，其中通知关闭和到期受平台支持限制。

## 2F 共享布局与持久化

2F 已合入。Daemon 持有权威布局、分组和分屏状态，RPC 复用共享 Split 树。持久布局 ID 与当前 Daemon 实例的 Terminal ID 分离。Windows x64 回归覆盖损坏文件保留、Daemon 重启后布局保留、旧实例的编辑请求拒绝及 Shell 最后报告的本地目录保存。原生 Workspace 沿用终端渲染、Files、Git 和设置组件，默认入口由 2G 交付。

Workspace 与既有界面共用主题、Settings 和窗口初始化。侧栏复用折叠控件及宽度保存，Tab 显示活动 Pane 的目录及 OSC Agent 状态。运行中的 Terminal 保留 OSC 颜色覆盖。2G 将外部 Herdr 状态接入 Daemon Metadata，并为聚焦的 SSH Terminal 提供远程 Files 路由。远程 Files 端到端验证仍待完成。

## 2G 综合集成

集成候选要求配套发布的 Client 和 Daemon 在连接时通过 `Hello` 核对协议版本。遇到旧 Daemon 时启动报告版本不匹配，现有实例继续运行。Windows NSIS、Linux 打包脚本和 macOS App Bundle 均从同一批构建收集两个可执行文件。

Windows 打包候选包含 `loomterm-handoff.exe` 和同架构的 OpenConsole COM 代理。显式设置默认 Terminal 时记录并替换当前用户选择，恢复操作只撤回本安装目录拥有的注册。Daemon 在向调用方交回管道前接管 ConPTY 并绑定 Terminal。接收的进程、句柄和对应 Pane 不写入持久化数据。受控原生测试覆盖类注册、参数拒绝、Runtime 归属和回收。系统发起的冷启动、跨进程封送、Launcher 提前退出、ARM64 代理及活动 GUI 激活仍需在隔离 Windows 用户会话验收。

集成候选默认打开 Daemon Workspace，复用已有目录和 `-e` 参数创建 Daemon 所有的 Tab。Windows 原生验证覆盖带空格的目录、显式启动和已有 Tab 共存。保留 `--embedded` 对照入口。真实系统关联及 macOS 打开目录仍待平台验证。

应用在创建首个窗口前设置进程标识。Windows Default 桌面的 Explorer 实测分组项同时包含主窗口和 Settings。原 `loomterm ctl` 命令遵循「命令行控制」设置，通过同用户端点操作当前 Daemon 实例。读取沿用原有尾部行语义，超出 IPC 响应上限时提示减少行数。按键使用独立的模式查询，该查询无需生成 Surface。

首个内部产品版本为 0.0.1。Windows EXE 资源及打包脚本从 Cargo 读取产品版本。Windows x64 ZIP 候选在独立解压目录通过无参数启动和六 Pane 重连验证。最终内部构建使用合并后的源码，桌面审查通过后再标记公开版本和发布。

## 第二阶段收尾与阶段间整备

2F 和 2G 完成合并后，按以下顺序开展整备。五项完成前不进入第三阶段。

1. 本轮在独立 PR 中接入 ELYTerminal v0.2.8，同步升级工具链和 GPUI 依赖。以发布提交 `e088a7b8d52a07018373a7f3eecfb7f0f949b718` 为基准，将上游功能迁移至对应的 Client、Daemon 和 Runtime 层。[上游发布](https://github.com/ELY-Open-Source/ELYTerminal/releases/tag/v0.2.8)
2. 整理中英文正式工程文档及上游参考，核对源码、决策、链接和版本。
3. 在独立 Session 依照本地 `docs/clear.md` 执行工程清理，保留有效分支、证据、基线和用户数据。
4. 安排独立 Reviewer 全面审计第二阶段源码和架构，核实生命周期、并发、持久化、桌面服务、算法、资源和兼容性问题。
5. 前四项完成后，在独立 Session 与用户规划后续阶段，并设计上游兼容及版本更新策略。

## 当前待定设计


- 现有进程内事件通道会为仍存活但读取缓慢的 Receiver 保留待处理消息。Headless 只读状态时可释放 Receiver。IPC Feature 决定队列上限，以及重连时的状态刷新、绘制唤醒合并和桌面副作用对应的交付策略。
- 正式 IPC 复用生命周期的同用户端点和实例身份，定义方法版本、重连及多连接语义。
- 当前空闲退出默认 60 秒，可随实际冷启动成本和常驻资源数据调整。
- Surface 编码和事件队列容量以满负载 Drain、重连和最新视口可见性决定。首个版本采用有界完整快照。
