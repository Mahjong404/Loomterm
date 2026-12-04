# Loomterm 架构

> 架构决策基线｜2026-11-28
>
> 本文记录已确认的架构。当前工作树以进程内的 ELYTerminal Runtime 和原生界面运行。Feature 顺序与待定工程设计见 [实施设计](design.md)。

简体中文 · [English](../en_us/architecture.md)

## 1. 产品定位与范围

Loomterm 是基于 ELYTerminal 二次开发的、面向开发者、终端重度用户和 AI Coding Agent 工作流的高性能、跨平台、可扩展原生 Terminal Workspace。以原生 GUI 为主要交互入口，以独立的用户级 Daemon 持有工作终端，以 Control CLI 提供程序化控制。

本次重新选型不以维持旧 Loomterm 的实现结构为约束。新工程直接继承 ELYTerminal 的 Emulator、GUI 和平台基础设施，不再以 Herdr Multiplexer、libghostty 或 WezTerm 外层宿主作为必需的核心依赖。旧工程作为独立历史基线保留，择机迁移有价值的测试、设计与功能代码；不要求旧协议或内部数据结构原样兼容。

已确认的范围：单活动 GUI Client、单主窗口（允许辅助窗口）、可选 Tab Group、通用 Pane、独立 Daemon、Control CLI + JSON RPC + Events、无 GUI 时允许 CLI/Agent 创建 Terminal、保留系统默认 Terminal 能力、Windows 优先并保持跨平台设计。不保留完整 TUI。

## 2. 技术栈与上游边界

| 层 | 选型与原则 |
| --- | --- |
| GUI Runtime | GPUI / GPUI Platform 0.3.14，保留 ELY 的 Windows、macOS、Linux 平台 Fork |
| GUI 组件 | Ely-GPUI-Components 0.2.0 为主要组件库，gpui-kit 0.11.0 为补充 |
| 语言 | Rust，工具链按固定上游和兼容性验证确定 |
| Terminal Engine | ELYTerminal 当前采用的 Alacritty Terminal Fork |
| VT Parser | ELYTerminal 当前采用的 VTE Fork |
| Terminal Renderer | 复用 ELYTerminal 的 Frame、Paint、Glyph、字体与图形渲染体系，适配新的数据来源 |
| 平台与 PTY | 复用 ELYTerminal Unix PTY、Windows ConPTY、Shell Integration 和平台适配 |
| Client–Daemon | Loomterm 自有进程边界、生命周期、IPC 和数据契约 |
| Control CLI | Loomterm 程序化入口，不依赖 GUI 是否存在 |

正式产品名称及用户配置、数据、缓存目录名为 `Loomterm`，不复用 ELYTerminal 或旧 Loomterm 格式的数据目录。Windows 首选 `x86_64-pc-windows-msvc`；Windows GNU / MinGW 保留为后备构建路径。MSVC 构建验收见[上游来源](upstream.md)。

### 2.1 固定基线

采用 ELYTerminal 0.2.8 的功能与依赖。Terminal Engine 固定 Alacritty Terminal 0.26.0，VTE 固定 0.15.0，Windows 使用 Microsoft ConPTY 1.24.261001001。完整 SHA、Features、平台 Patch 和许可见 [上游来源](upstream.md)。

复用现有 ELYTerminal 界面及交互。新增 UI 优先采用 Ely-GPUI-Components，Ely 无法满足实际需要时再用 gpui-kit。两个组件库共用 GPUI 0.3.14，gpui-kit 以 `default-features = false` 和 `["component", "assets"]` 纳入锁文件。

初始化仅接入 Kit 依赖。实际采用 Kit 组件时再引入它所需的初始化、资产和 Theme。相同资产路径以 ELY 的现有行为优先。沿用上游设计与许可证，保留可追踪的源码变更。

## 3. 总体架构

```mermaid
flowchart TB
  subgraph C[Native GUI Client - single active]
    W[Workspace root / Tabs / Groups / Split / Panes]
    R[TerminalView / GPUI Renderer]
    UI[Files / Git / Settings / auxiliary windows]
    I[Input / IME / Clipboard / presentation cache]
    W --> R
    W --> UI
    I --> R
  end
  CLI[Control CLI / Agent callers]
  IPC[Local IPC: control / events / surface / resources]
  subgraph D[Per-user Loomterm Daemon]
    REG[Tab / Pane / Terminal registry]
    LIFE[Lifecycle / persistence / configuration]
    META[Shell and Agent metadata / events]
    RT[Headless terminal runtime]
    ENG[Alacritty / VTE / scrollback / Kitty state]
    PTY[PTY / ConPTY / process ownership]
    REG --> RT
    LIFE --> REG
    RT --> META
    RT --> ENG
    ENG <--> PTY
  end
  C <--> IPC
  CLI <--> IPC
  IPC <--> D
  PTY <--> S[Shell / Agent CLI]
```

Client 与 Daemon 是独立的 OS 进程，CLI 是可独立调用的程序化入口。GUI 使用原生 GPUI 界面。Daemon 通过独立编译的 `loomterm-runtime` 使用终端内核，GPUI 和 GPU 资源由 Client 持有。

逻辑上的职责分层为平台进程、Terminal Engine、Runtime/Lifecycle、Domain、Protocol/Transport、Client state、Client interaction、Presentation。该分层不是必须对应八个 Crate；物理目录与二进制封装待工程设计确定。

## 4. Domain 与对象关系

取消旧 Herdr 式独立 Workspace 业务实体及其切换层级。Workspace 仅作为应用根容器／产品概念。ELYTerminal 的 Session 改称 Tab，Session Group 改称 Tab Group；保留其已有组织和 Split Layout 行为。

```text
Workspace (root, not a user-created business entity)
├── Tab Group (optional membership)
│   ├── Tab
│   │   └── Split Layout
│   │       ├── Pane
│   │       └── Pane
│   └── Tab
└── Ungrouped Tab
    └── Split Layout
        └── Pane
```

上游 `Session.group: Option<u64>` 与 `SavedSession.group: Option<u64>` 证明分组为可选归属关系。Loomterm 继承该语义：Tab 可以无 Group；删除 Group 后其中 Tab 变为未分组而非销毁；Group 主要用于视觉组织，条件允许时预留可空项目属性，不提前实现项目环境系统。Tab 移动、重命名、分组变化不应改变其工作 Terminal 身份。

Tab 持有 Split Layout，布局叶节点引用 Pane。Pane 为通用内容容器，不等价于 Terminal；第一阶段以 Terminal 内容为主，允许未来 Reader 等内容进入同一容器，不预先实现未确认的内容类型。TerminalView 是 Client 呈现对象，不是 Domain Terminal，也不拥有工作 PTY。

```mermaid
flowchart LR
  T[Tab] --> L[Split Layout]
  L --> P[Pane / content reference]
  P --> ID[TerminalId]
  ID --> RT[Daemon TerminalRuntime]
  RT --> E[Alacritty Term]
  RT --> PTY[PTY / ConPTY]
  V[Client TerminalView] --> ID
  V --> F[Surface / presentation cache]
```

Daemon 持久化 Tab、Group 和 Pane 的递增业务 ID，按运行实例分配 Terminal ID。Workspace 编辑和分页续读需要匹配当前实例与布局修订号。GPUI EntityId 仅用于 Client 呈现。

Daemon 管理布局文件的版本、校验和原子替换。Client 保存自己的界面设置。已有 `sessions.json` 可导入为待打开布局，保留启动程序、参数与本机工作目录。Daemon 另行合并 Shell 报告的本机目录变化。重启后，用户可明确打开对应 Pane，获得新 Terminal 身份。损坏的布局文件保留原样，Workspace 请求返回读取错误，基本 Terminal 控制仍可使用。

## 5. Client 与 Daemon 的职责及所有权

| 状态／资源 | 权威所有者 | 说明 |
| --- | --- | --- |
| 工作 PTY、ConPTY、Shell 子进程 | Daemon | Client 退出不关闭这些资源 |
| VT Parser、Grid、Terminal Mode、Scrollback、Alternate Screen | Daemon | 每个 Terminal 只有一个权威 Engine |
| Terminal 尺寸与协议配置 | Daemon | 活动 GUI 提交有效几何尺寸；无 GUI 时保留最近有效值或确定的启动默认值 |
| Kitty Image、Placement、动画逻辑状态 | Daemon | 与 Grid 和协议生命周期一致 |
| Tab、Group、Pane 共享模型及运行元数据 | Daemon | CLI 和 GUI 使用同一数据源 |
| 窗口、布局呈现、GPU Texture、Glyph Cache | Client | 随 Client 生命周期释放；不影响工作 Terminal |
| IME Preedit、光标视觉动画、鼠标交互 | Client | 不充当权威终端状态 |
| Selection、Viewport、搜索 | Client 与 Daemon 协作 | 单 GUI 阶段可复用 Alacritty 已有 selection/display_offset；搜索、选区与渲染必须对应正确的状态版本；不预建多客户端私有视口机制 |
| Clipboard、系统通知 | Client 提供 OS 交互，Daemon 负责终端协议语义 | 无 Client 的处理策略需明确；不得绕过用户授权 |
| 持久化 | 按配置／Domain 所有权明确单写者 | 避免两个进程覆盖同一配置或状态 |

Daemon 中的 Runtime 负责无 GUI 时的 PTY I/O、VT 解析、Shell/Agent 状态、进程退出、颜色与尺寸查询及其他基础回写。Clipboard 等依赖桌面交互的请求需有明确的转发、拒绝或超时策略。

## 6. Terminal Runtime 与渲染分离

当前进程内实现中，`TerminalView` 持有 Runtime 的 `Pty` 控制入口，并负责展示事件、桌面通知、动画和绘制。Runtime Worker 独占 Alacritty EventLoop、解析状态、历史维护调度和原始 PTY。单独持有 Grid、图像或事件接收端不会延长原始 PTY 的生命周期。

无 GUI 的调用方可以通过独立的 `loomterm-runtime` 准备 Shell Integration、启动和控制 `Pty`，并读取 Grid、Metadata、逻辑图像与退出状态。图像像素、动画帧和 Placement 属于 Runtime 逻辑状态。远程路径由 Daemon 按活动视口的截止时间推进动画，重新附加时按经过时间恢复。Client 创建 GPUI RenderImage 和 GPU 缓存。系统剪贴板、桌面通知和用户许可由 Client 处理。

Runtime 在 PTY 输出及历史访问空闲两秒后，分批维护活动和非活动 Grid 的 Scrollback。维护复用 EventLoop 的等待期限，只处理待维护行，并保留视口及其上方一屏。Grid 按需恢复历史行，滚动、搜索、选区及 Control CLI 沿用原有坐标和读取语义。维护与解析、Resize 和配置共用 Term 锁，Worker 在批次之间处理 PTY 事件和停止请求。两张 Grid 都无可维护行时，Worker 取消维护期限。

调用方以 `Launch` 提供程序、参数、目录、环境覆盖、Shell Integration 报告能力和引用规则，并显式提供初始网格、Cell 像素尺寸及 `RuntimeConfig`。Shell Integration 接受调用方指定的脚本目录。Spawn 在创建进程时确定实际环境，Windows 每次重新读取系统环境并按系统规则匹配变量名。Windows Adopt 接收现有控制台及配置快照，沿用 Handoff 提供的进程身份。

`RuntimeConfig` 只包含回滚行数及默认光标形状和闪烁状态。GUI 的 SettingsStore 负责应用配置及持久化，调用边界按值转换这三个字段。创建和实时更新均可脱离 GPUI 使用。更新与解析、Resize 共用 Term 锁，并在停止边界内提交。运行中的终端保留程序设置的光标、Kitty Keyboard Flags 和标题。相同配置直接返回，无关 GUI 设置只刷新视图。

当前 Loomterm 的 `Pty` Listener 通过同一个 EventLoop 输入通道处理基础回写、尺寸及颜色查询。启动尺寸来自 PTY 的拟合结果。Resize 在 Term 锁内发布网格和像素尺寸并排队平台调整，随后解析的查询使用这一尺寸。

Spawn 与 Adopt 接收显式的 `TerminalPalette`，其中包含 16 个 ANSI 默认 RGB 和前景、背景、光标颜色。Client 在启动前解析实际主题，将变化后的颜色发布给活动和隐藏 Terminal。Headless 调用方提供自己的快照。Alacritty 在解析每个查询时读取当时的 OSC 覆盖，Listener 用默认快照补足颜色并直接回写。Palette 更新与解析、Resize 共享 Term 锁，在 Worker 的停止边界内提交。重置后查询使用届时有效的默认值。Xterm 扩展色规则与 Renderer 共用，透明度、选区、Dim 和桌面交互由 Client 处理。

Runtime 在 `Tapped` 识别完整序列时按字节流顺序更新 Metadata，并通过同一个输入通道回复 OSC 7501 查询。通过 `Pty::with_metadata` 可读标题、启动目录、Shell 报告的目录与远程主机、报告次数、提示与输入状态、命令开始时间、退出码和耗时以及聚合后的 Agent Records。显式用户与 Control CLI 输入确认已完成状态，自动协议回写保持原状态。Worker 结束后仍可读取最后解析的状态。Shell 命令退出码与根进程的 `ShutdownOutcome` 属于各自的生命周期。

Metadata 可以先于 Grid 反映对应的字节。两者的读取各有同步边界。嵌套持锁顺序为 Term、Metadata、Worker，通知处理及外部查询在锁外执行。Client 按批读取最新展示值，并按序处理独立通知请求及触发时的必要内容。Workspace 保留用户自定义名称和 Files 浏览目录。Herdr 的外部状态与 Shell 报告及 OSC 7501 保持来源区分，其查询结果按 Shell 报告次数拒绝过时写入。

主动停止只提交一次，后续输入和平台尺寸消息停止提交。Worker 保留自然退出的实际状态、主动停止和异常结果，释放 EventLoop 及其原始 PTY 后才发布完成。调用方释放 Term 和图像锁后可限时等待结果并 join Worker。View 释放时只请求停止，应用正常退出和重启在后台等待这些完成结果。系统直接终止进程时，等待受平台注销时限约束。

Windows 关闭 HPCON 时继续排水。Runtime 自建会话先处理工作进程退出，再 join 管道线程。若根进程在控制台关闭后仍未退出，只通过启动时取得的原始进程 Handle 终止该进程。Handoff 等待实际 console server，launcher 只用于描述会话。Unix 先释放用于检查前台的 master 副本，再挂断并关闭原始 master，短暂宽限后结束仍存活的工作进程并回收。主动脱离终端的独立子进程遵循各自的操作系统生命周期。

对 Runtime 自建的 bundled ConPTY，现有管道线程直接完成 OpenConsole 启动 DA1 握手。关闭前限时等待启动回复写入，随后关闭 HPCON、继续排水并 join 管道线程。等待限时保证异常启动进入原有关闭流程，Runtime 完成结果仍以实际资源回收为准。程序后续发出的设备属性查询继续由常规协议路径回复。

目标数据链路：

```text
PTY bytes -> existing VT / graphics engine -> authoritative terminal state
          -> serializable Surface / metadata / resources -> Client cache
          -> existing ELY Frame / Paint adapter -> GPUI rendering
```

复用 ELYTerminal 渲染算法、字体与 CJK/Emoji 处理、光标、IME、Box Drawing、图形绘制和滚动交互。现有 Frame 含 GPUI 颜色类型、Alacritty 类型及客户端高亮，不能未经审计就作为稳定 Wire Format。跨进程模型应避免直接依赖 GPUI Entity、RenderImage 或运行时回调。

Kitty 协议解析、Image Store 和 Placement 的权威状态位于 Daemon。Surface 携带当前视口的位置和像素版本。Client 单独分页读取像素，校验实例、Terminal 和像素版本，再创建 GPUI RenderImage。切换或关闭视图时释放本地绘制资源，Daemon 保留终端状态。Native Reader 使用独立的数据边界。

Daemon 通过有界队列向当前 GUI 租约交付桌面请求。剪贴板请求绑定 Terminal 和请求编号，切换视图、Terminal 退出或租约失效后撤销待处理请求。Client 负责实际 OS 剪贴板操作、许可和通知，进程内入口继续使用既有实现。

## 7. Daemon 生命周期

Daemon 是可独立启停的用户级后台进程。Client 自动发现并核验同用户、同产品实例，无有效实例时按需启动。普通和便携使用都只需运行产品，无需管理员权限、系统服务、登录启动项或预先启动 Daemon。未来可选登录自启仍使用同一连接契约。

| 操作／条件 | 设计语义 |
| --- | --- |
| 关闭 GUI 主窗口／退出 GUI | 默认 Detach；工作 Terminal、Shell 和 Agent 继续运行 |
| GUI 异常退出 | Daemon 与工作 Terminal 不应因此终止 |
| 重新打开 GUI | 连接现有 Daemon，恢复原有工作 Terminal 和布局 |
| 显式关闭 Pane / Tab | 实际关闭相应内容及其所属工作 Terminal，按现有交互保留必要确认；不与关闭窗口混淆 |
| Daemon 有 Terminal、后台任务或 Client | 保持运行 |
| 无 Terminal、任务及 Client | 生命周期实现默认延迟 60 秒退出，活动恢复时取消计时 |
| 显式停止 Daemon | 明确终止后台运行时并有序清理工作资源 |
| Daemon 重启／OS 重启 | 恢复布局、配置、启动信息；不承诺恢复原活进程 |
| Daemon 崩溃 | 不承诺工作 PTY 或 Shell 可接管，报告故障并避免误认新运行时为旧运行时 |

生命周期实现由 `loomterm-daemon` 独立运行。按需启动通过已就绪的同用户端点确认实例。每次启动生成新的实例 ID，Registry 持有该实例下各 Terminal 的 Runtime，按 Worker 完成通知回收。显式停止停止接纳新 Terminal，并等待实际回收。请求超时后，Daemon 继续持有正在回收的 Runtime。

Windows 使用限制到当前用户 SID 的本地命名管道，首管道实例提供排他绑定。创建时优先使用 Windows 允许的脱离方式，必要时正常创建后台进程。Job 成员关系属于平台实现细节。外部 Job 或宿主可终止 Daemon 和工作 Terminal，Client 通过实例身份识别服务变化。Unix 使用私有目录中的实例锁和 Unix Domain Socket，核对对端 UID，后台进程建立独立会话。

远程 GUI 正常退出时 Detach，显式 Daemon stop 有序回收工作资源。恢复分三层。

- **连接恢复**重新附加仍存活的 Daemon 和 Terminal，继续使用原进程、Grid、History 和 Runtime 状态。
- **工作环境恢复**在新 Daemon 中根据持久化的 Workspace、Tab、Pane、Split、Group、启动配置和工作目录恢复布局及启动入口。基础能力由 2F 提供。
- **任务恢复**作为后续专项，使用 Agent 原生 Resume、可恢复 Session、任务上下文和工作进度，并结合 Terminal History 恢复。恢复内容和历史并不恢复原 OS 进程。可能有副作用的任务由用户或明确授权的恢复流程启动。

## 8. Client、窗口和输入控制

命令面板和固定命令使用活动 Pane 的快捷键 Action。清除历史、滚动和重置模式由 Daemon 的 Runtime 执行。Shell Integration 根据受支持的交互式 Shell 的命令结束信号自动重置输入模式，因此 GUI 分离后仍然生效。

Daemon Workspace 与上游对照入口共用应用及窗口初始化。Client 管理主题、窗口、Settings 和侧栏呈现。Daemon 提供当前 Pane 的目录与聚合状态，并独立发布布局和 Terminal 元数据。修改共享布局沿用原 Terminal。

一个 Daemon 仅有一个活动 GUI Client，允许单主窗口与 Settings、Reader、Diff 等辅助窗口；辅助窗口不得构成第二个控制客户端。重复启动应有明确的单实例处理，建议激活已有主窗口。暂不开发多活动 GUI、跨客户端尺寸仲裁和协同状态。

允许多个 CLI RPC 短连接及必要的事件订阅。CLI 不占据 GUI 的唯一活动控制席位。Daemon 对同一 Terminal 的输入及修改操作进行有序处理，避免 CLI 请求与用户输入在字节层交错；不保证单纯串行化可以消除命令语义冲突，自动化操作需有明确目标和授权。活动 GUI 负责呈现及提交几何尺寸，CLI 控制不得隐式改变终端尺寸。

原生窗口继续复用 ELYTerminal 的三列布局（左 Tab/Group、中 Terminal/Split、右 Files/Git），保留设置、主题和平台适配。预检在同一 GPUI Window 验证了两套组件、浮层和焦点。产品界面按本文件的组件使用顺序接入。

## 9. IPC、Control CLI 与 Events

控制通道复用同用户端点，Windows 使用 Named Pipe，Linux 和 macOS 使用 Unix Domain Socket。Daemon 与 Control CLI 共用 IPC 库。每个连接执行一个带请求 ID 的 JSON RPC 2.0 调用。四字节大端长度前缀限制消息为 64 KiB。响应包含请求 ID、Daemon 实例身份和结果或结构化错误。能力查询返回协议版本。

控制入口提供启动、状态、停止、Terminal 创建、列表、检查、关闭、输入、Resize、有界历史读取以及配置与 Palette 更新。Terminal ID 包含 Daemon 实例身份。创建请求显式包含目录，并可提供程序、参数、环境、尺寸、Runtime 配置和 Palette。Terminal 仍归 Daemon 持有。

事件使用有界全局日志及实例内单调游标，保留最近 256 条，以最多 8 条一页返回。有明确顺序的生命周期通知记录在该日志中。Metadata 和 Surface 事件指示读取最新状态。慢连接可在游标失效后重新读取列表和状态，并从新游标继续。事件长轮询最多占用八个连接中的两个。

IPC 设计基线：明确请求目标与结果，稳定对象身份、断线重连、完整快照及版本一致性；后台 PTY Drain 不受 GUI 或慢 CLI 阻塞；对消息长度、队列、图片、资源及错误行为施加边界；不能无条件丢弃输入或生命周期控制事件。首个验证采用最小完整 Surface，Delta、Scroll Patch、Blob 去重等优化按后续实测决定，不预建完整高性能协议。

CLI 支持 Daemon 相关控制、Tab/Group/Pane/Terminal 的必要管理、读写、Agent 使用的状态及事件能力；具体命令、参数、权限、输出与错误格式在详细设计中确定。无 GUI 时允许 CLI/Agent 创建工作 Terminal 并由 Daemon 持有，GUI 后续连接可看到这些对象。CLI 不是完整 TUI。当前不设计交互式单 Terminal Attach 或命令简化。

本地 IPC 应限制到相应用户／产品实例，避免跨用户或跨产品误连接；校验请求、端点、权限及资源大小。Clipboard 保留上游授权语义，禁止通过后台运行绕过确认。不得无故更改用户 Shell、Agent、SSH 等工具的正常数据路径。

Daemon 在 Term 锁内采集可见视口，锁外比较行、编码和传输。每页绑定 Daemon 实例、Terminal 和快照版本。原生 Client 收齐并验证分页后更新本地绘制缓存。租约管理及有序输入与分页读取分开执行，单活动 GUI 释放租约后工作 Terminal 继续归 Registry 持有。

Windows 在授予 GUI 租约时尝试从 Named Pipe 取得对端的进程句柄。新的附加请求可通过此句柄确认旧进程已退出并回收其租约。进程身份不可用时按租约期限回收。此检查不需要后台轮询。

## 10. 持久化与系统集成

区分运行期持久性和跨 Daemon 重启的持久化。运行期：Client 退出后实际工作进程与终端状态继续存在。跨重启：保存并恢复 Tab、Group、Split Layout、配置、启动程序和工作目录等启动信息。恢复不是原 OS 进程复活，不承诺历史输出的跨重启恢复；恢复策略不得静默重放任意历史命令。配置格式、原子写入、恢复策略与所有者根据现有 ELY Saved/Settings 实现确定。

Windows 用户可显式选择 Loomterm 为默认 Terminal。COM 激活入口可启动用户 Daemon，已运行的 Daemon 直接接收后续请求。Daemon 拥有接管的 ConPTY 与 Terminal Runtime，在 Workspace 中建立会话，再向调用方返回管道。活动 GUI 收到激活事件，没有 GUI 时 Daemon 启动配套 Client。系统默认项和跨进程激活在隔离 Windows 用户会话验收。

Windows 为首要实现与原生验收平台；平台抽象保持 macOS、Linux 的合理适配路径。Windows 测试成功不等价于 macOS/Linux 原生验收通过。尽可能继承 ELYTerminal 的平台修复与测试体系。

## 11. 扩展边界与旧工程迁移

保留 ELYTerminal 已有 Files、Git、Diff、Settings、Shell Integration 等功能。Agent 功能从现有 OSC 状态、进程检测和 Shell Integration 机制出发，按实际需求扩展。Reader、Previewer 和 Plugin 是后续产品扩展方向；通用 Pane 已确认，不意味着现在要为所有可能类型设计完整插件 ABI、远程协议或内容服务。

旧 Loomterm 中的启动互斥、产品路径隔离、生命周期、IPC/Surface 算法、Agent Detection/Integration、Reader Core 和原生测试用例可评估迁移。只迁移在新架构中有价值、许可清楚且可验证的部分；不因旧实现存在就延续其 Herdr/WezTerm/libghostty 依赖或数据模型。

已确认的未来功能见 [TODO](todo.md)。当前重构的 Feature 和验收见[实施设计](design.md)。

## 12. 主要设计约束与验收方向

- 一个工作 Terminal 只有一个权威 Runtime/PTY Owner；关闭 Client 不得导致工作进程退出或被重新创建。
- 原生 GUI 保持上游已有能力，重构前后进行可重复回归验证，尤其是 IME、输入、宽字符、滚动、搜索、Clipboard、Kitty Graphics、Split Layout、Shell Integration 和 Windows 默认 Terminal。
- Daemon 在无 GUI 时正确解析输出、响应必要的终端查询并处理进程退出；后台 CPU/内存、IPC、历史、图像和队列资源应有可观察的边界。
- 先证明端到端正确性，再根据实测性能优化；不将推测、编译通过、模拟测试或作者自述当作原生验收。
- 保留上游固定版本、变更来源、许可证与回归证据。发布、系统默认项切换和历史迁移遵守各自的授权范围。

## 13. 开发前验证与未决工程事项

| 事项 | 预检结论 |
| --- | --- |
| V01、V04、V05 | PASS，范围分别为同窗 GUI、Daemon 生命周期与最小跨进程 Surface。 |
| V02、V03、V06 | PARTIAL，范围分别为原始应用基线、完整 Headless Runtime 提取和系统默认 Terminal Handoff。 |

Windows 首选构建路径已通过 Rust 1.95.0 MSVC 原生构建、测试与启动 Smoke。Windows GNU 路径也已有原生构建与启动证据。Windows 物理键盘、鼠标、中文 IME 及完整桌面交互仍有待验收项。macOS/Linux 只有静态审查。真实系统 Handoff 专项验收仍待完成。各项待验收工作由相应 Feature 承接。

`loomterm-runtime` 是独立的 Cargo Library。它提供 PTY、启动与配置、Shell Integration、状态、历史维护和逻辑图像，并负责按目标平台准备 bundled ConPTY。Loomterm GUI 和后续 Daemon 使用同一个 Runtime。GPUI、Ely 组件、GPU 纹理及系统剪贴板留在 Client。CI 单独检查 Runtime 的 Cargo 依赖闭包。

Runtime 并发、IPC Transport/序列化、Surface 格式、资源预算、超时、空闲退出时长、持久化格式和 CLI 命令规范随实现验证确定。空闲退出条件仍依据第 7 节，时长没有独立确认值。


## 14. 源码证据索引

- ELYTerminal 固定审查基线：<https://github.com/ELY-Open-Source/ELYTerminal/tree/f62f081f3f2cad6b779a9a9678be513739206933>
- 技术依赖：[Cargo.toml](https://github.com/ELY-Open-Source/ELYTerminal/blob/f62f081f3f2cad6b779a9a9678be513739206933/Cargo.toml)
- 上游设计：[PRD.md](https://github.com/ELY-Open-Source/ELYTerminal/blob/f62f081f3f2cad6b779a9a9678be513739206933/PRD.md)
- Runtime：[pty.rs](https://github.com/ELY-Open-Source/ELYTerminal/blob/f62f081f3f2cad6b779a9a9678be513739206933/src/term/pty.rs)、[view.rs](https://github.com/ELY-Open-Source/ELYTerminal/blob/f62f081f3f2cad6b779a9a9678be513739206933/src/term/view.rs)、[view/events.rs](https://github.com/ELY-Open-Source/ELYTerminal/blob/f62f081f3f2cad6b779a9a9678be513739206933/src/term/view/events.rs)
- 渲染与图像：[frame.rs](https://github.com/ELY-Open-Source/ELYTerminal/blob/f62f081f3f2cad6b779a9a9678be513739206933/src/term/frame.rs)、[graphics](https://github.com/ELY-Open-Source/ELYTerminal/tree/f62f081f3f2cad6b779a9a9678be513739206933/src/term/graphics)
- Domain：[sessions.rs](https://github.com/ELY-Open-Source/ELYTerminal/blob/f62f081f3f2cad6b779a9a9678be513739206933/src/sessions.rs)、[groups.rs](https://github.com/ELY-Open-Source/ELYTerminal/blob/f62f081f3f2cad6b779a9a9678be513739206933/src/workspace/groups.rs)、[saved.rs](https://github.com/ELY-Open-Source/ELYTerminal/blob/f62f081f3f2cad6b779a9a9678be513739206933/src/sessions/saved.rs)
- Control 与 Handoff：[control.rs](https://github.com/ELY-Open-Source/ELYTerminal/blob/f62f081f3f2cad6b779a9a9678be513739206933/src/control.rs)、[defterm.rs](https://github.com/ELY-Open-Source/ELYTerminal/blob/f62f081f3f2cad6b779a9a9678be513739206933/src/defterm.rs)
- GUI 组件：[Ely-GPUI-Components](https://github.com/ELY-Open-Source/Ely-GPUI-Components/tree/54d80b58ab78619cac552e7f88fa4f3172e39bcd)、[gpui-kit](https://github.com/longbridge/gpui-kit)、[GPUI Kit 文档](https://gpui-kit.com/docs/)
- 旧工程：[Loomterm](https://github.com/Mahjong404/Loomterm)、[Window Draft PR #1](https://github.com/Mahjong404/Loomterm/pull/1)
