# Loomterm 架构

简体中文 · [English](../en_us/architecture.md)

## 1. 产品定位与范围

Loomterm 是基于 ELYTerminal 二次开发的、面向开发者、终端重度用户和 AI Coding Agent 工作流的高性能、跨平台、可扩展原生 Terminal Workspace。以原生 GUI 为主要交互入口，以独立的用户级 Daemon 持有工作终端，以 Control CLI 提供程序化控制。

Loomterm 继承 ELYTerminal 的 Emulator、GUI 和平台基础设施。Herdr 状态来源是可选集成。旧 Loomterm 是独立的历史基线，可从中移植符合当前所有权和许可边界的测试、设计与功能。

当前 Workspace 含 15 个 Cargo 成员。默认桌面由独立 GPUI Client 与按需启动的用户级 Service 组成，也保留进程内 Local 宿主。单活动 GUI 可管理主窗口及辅助窗口；CLI、Agent 与多个 RPC 调用独立于 GUI。共享工作区采用 Tab、可选 Tab Group、Split Layout 和 Pane。Windows 源码包含 COM Handoff 与安装目录更新协调；发行包接入、密钥部署和四平台真实安装升级验收仍分别受打包产物和发行门禁约束。

## 2. 技术栈与上游边界

| 层 | 选型与原则 |
| --- | --- |
| GUI Runtime | GPUI / GPUI Platform 0.3.0，根 Workspace 统一固定 [ELY 补丁](upstream.md) |
| GUI 组件 | Ely-GPUI-Components 0.2.0 |
| 语言 | Rust，工具链按固定上游和兼容性验证确定 |
| Terminal Engine | ELYTerminal 当前采用的 Alacritty Terminal Fork |
| VT Parser | ELYTerminal 当前采用的 VTE Fork |
| Terminal Renderer | 复用 ELYTerminal 的 Frame、Paint、Glyph、字体与图形渲染体系，适配新的数据来源 |
| 平台与 PTY | 复用 ELYTerminal Unix PTY、Windows ConPTY、Shell Integration 和平台适配 |
| Client–Daemon | Loomterm 自有进程边界、生命周期、IPC 和数据契约 |
| Control CLI | Loomterm 程序化入口，不依赖 GUI 是否存在 |

### 2.2 Workspace 与无头依赖闭包

根 Workspace 的 15 个成员分为桌面外壳、UI、共享协议与无头能力层。

| 层 | Cargo 成员 | 主要职责 |
| --- | --- | --- |
| 桌面外壳与 UI | `loomterm`、`loomterm-desktop`、`loom-ui` | GPUI 应用、桌面视图、主题及界面交互 |
| 终端和工作区运行时 | `loomterm-runtime`、`loomterm-daemon`、`loom-provider` | PTY/ConPTY、协议运行时、Local/Service Provider、布局和生命周期 |
| 产品契约及 Client | `loom-core`、`loom-api`、`loom-protocol`、`loom-platform`、`loom-client` | 领域类型、能力切片、IPC、平台身份与客户端连接 |
| 独立程序入口 | `loomterm-cli`、`loomterm-service`、`loomterm-handoff`、`loom-updater`、`loomterm-updater` | 控制 CLI、Service、Windows COM 中继及更新事务 |

CI 依据实际依赖树检查无头闭包。独立 updater crate 和程序不依赖 GPUI；产品根包、Desktop 与 `loom-ui` 属于图形应用边界。成员归属和传递依赖以 Cargo 清单与 `scripts/ci_scope.py` 检查结果为准。

Client 和 Daemon 使用产品名称 `Loomterm` 和各平台独立的配置、数据及缓存目录。工具链、平台 Fork 和许可证见[上游来源](upstream.md)。

### 2.1 固定基线

采用 ELYTerminal 0.2.8 的功能与依赖。Terminal Engine 固定 Alacritty Terminal 0.26.0，VTE 固定 0.15.0，Windows 使用 Microsoft ConPTY 1.24.261001001。完整 SHA、Features、平台 Patch 和许可见 [上游来源](upstream.md)。

复用现有 ELYTerminal 界面及交互。新增 UI 使用 Ely-GPUI-Components，与应用共用 GPUI 0.3.0。沿用上游设计与许可证，保留可追踪的源码变更。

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

默认 Windows Client 可按策略在进程内运行 LocalProvider，或连接按需启动的 ServiceProvider。`loomterm-daemon` 共享工作区 Provider 和 Service 宿主，`loomterm-runtime` 管理终端引擎和 PTY。Desktop 使用原生 GPUI，Service 和运行时为无头边界。CLI 为独立程序入口，可在 GUI 关闭时通过 Service 操作工作。

控制连接承载管理、CLI 操作、事件 Watch 和授权。Surface/媒体连接按视图租约获取投影与图像页。每个终端仍只有一个权威 Runtime；多视图拥有独立观察锚点，只有有效控制视图可提交尺寸变化。输入和终端解析在 Provider 的权威顺序中提交，慢媒体请求不持有 PTY 输入路径。

原生工作区以三表面呈现。左侧为 Tab 与 Group，中部为 Terminal Canvas、Pane 和分屏，右侧为 Files/Git 等只读工作区面板。Surface 数据和运行时资源跨 IPC 分离，GPUI Entity、RenderImage 与 GPU 缓存只留在 Client。

## 4. Domain 与对象关系

Workspace 是应用根容器。Tab 和 Tab Group 延续 ELYTerminal 的会话组织语义。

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

Tab 可不属于任何 Group。删除 Group 将其中的 Tab 移回未分组列表。移动、改名和分组不改变对应 Terminal 的身份。

Tab 持有 Split Layout，布局叶节点引用 Pane。Pane 当前承载 Terminal 内容。TerminalView 是 Client 的呈现对象，工作 PTY 归 Daemon 所有。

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
| Selection、Viewport、搜索 | Client 与 Daemon 协作 | Daemon 提供修订一致的可见视口与搜索结果；Client 按 Grid 坐标管理选区，按需读取跨视口内容 |
| Clipboard、系统通知 | Client 提供 OS 交互，Daemon 负责终端协议语义 | 桌面请求受活动 GUI 租约、目标 Terminal 和请求期限约束 |
| 持久化 | 按配置／Domain 所有权明确单写者 | 避免两个进程覆盖同一配置或状态 |

Daemon 中的 Runtime 负责无 GUI 时的 PTY I/O、VT 解析、Shell/Agent 状态、进程退出、颜色与尺寸查询及其他基础回写。Clipboard 等依赖桌面交互的请求需有明确的转发、拒绝或超时策略。

## 6. Terminal Runtime 与渲染分离

默认入口通过 Daemon Workspace 提供原生界面。Client 从 Surface 和元数据构建渲染状态。Runtime Worker 独占 Alacritty EventLoop、解析状态、历史维护和原始 PTY。Grid、图像和事件接收端的引用可以在 PTY 回收后继续存在。`--embedded` 保留为进程内对照入口。

无 GUI 的调用方可以通过独立的 `loomterm-runtime` 准备 Shell Integration、启动和控制 `Pty`，并读取 Grid、Metadata、逻辑图像与退出状态。图像像素、动画帧和 Placement 属于 Runtime 逻辑状态。远程路径由 Daemon 按活动视口的截止时间推进动画，重新附加时按经过时间恢复。Client 创建 GPUI RenderImage 和 GPU 缓存。系统剪贴板、桌面通知和用户许可由 Client 处理。

Runtime 在 PTY 输出及历史访问空闲两秒后，分批维护活动和非活动 Grid 的 Scrollback。维护复用 EventLoop 的等待期限，只处理待维护行，并保留视口及其上方一屏。Grid 按需恢复历史行，滚动、搜索、选区及 Control CLI 沿用原有坐标和读取语义。维护与解析、Resize 和配置共用 Term 锁，Worker 在批次之间处理 PTY 事件和停止请求。两张 Grid 都无可维护行时，Worker 取消维护期限。

调用方以 `Launch` 提供程序、参数、目录、环境覆盖、Shell Integration 报告能力和引用规则，并显式提供初始网格、Cell 像素尺寸及 `RuntimeConfig`。Shell Integration 接受调用方指定的脚本目录。Spawn 在创建进程时确定实际环境，Windows 每次重新读取系统环境并按系统规则匹配变量名。Windows Adopt 接收现有控制台及配置快照，沿用 Handoff 提供的进程身份。

`RuntimeConfig` 只包含回滚行数及默认光标形状和闪烁状态。GUI 的 SettingsStore 负责应用配置及持久化，调用边界按值转换这三个字段。创建和实时更新均可脱离 GPUI 使用。更新与解析、Resize 共用 Term 锁，并在停止边界内提交。运行中的终端保留程序设置的光标、Kitty Keyboard Flags 和标题。相同配置直接返回，无关 GUI 设置只刷新视图。

当前 Loomterm 的 `Pty` Listener 通过同一个 EventLoop 输入通道处理基础回写、尺寸及颜色查询。启动尺寸来自 PTY 的拟合结果。Resize 在 Term 锁内发布网格和像素尺寸并排队平台调整，随后解析的查询使用这一尺寸。

Spawn 与 Adopt 接收显式的 `TerminalPalette`，其中包含 16 个 ANSI 默认 RGB 和前景、背景、光标颜色。Client 在启动前解析实际主题，将变化后的颜色发布给活动和隐藏 Terminal。Headless 调用方提供自己的快照。Alacritty 在解析每个查询时读取当时的 OSC 覆盖，Listener 用默认快照补足颜色并直接回写。Palette 更新与解析、Resize 共享 Term 锁，在 Worker 的停止边界内提交。重置后查询使用届时有效的默认值。Xterm 扩展色规则与 Renderer 共用，透明度、选区、Dim 和桌面交互由 Client 处理。

Runtime 在 `Tapped` 识别完整序列时按字节流顺序更新 Metadata，并通过同一个输入通道回复 OSC 7501 查询。通过 `Pty::with_metadata` 可读标题、启动目录、Shell 报告的目录与远程主机、报告次数、提示与输入状态、命令开始时间、退出码和耗时以及聚合后的 Agent Records。显式用户与 Control CLI 输入确认已完成状态，自动协议回写保持原状态。Worker 结束后仍可读取最后解析的状态。Shell 命令退出码与根进程的 `ShutdownOutcome` 属于各自的生命周期。

Metadata 可以先于 Grid 反映对应的字节。两者的读取各有同步边界。嵌套持锁顺序为 Term、Metadata、Worker，通知处理及外部查询在锁外执行。Client 按批读取最新展示值，并按序处理独立通知请求及触发时的必要内容。Workspace 保留用户自定义名称和 Files 浏览目录。Herdr 的外部状态与 Shell 报告及 OSC 7501 保持来源区分，其查询结果按 Shell 报告次数拒绝过时写入。

主动停止只提交一次，后续输入和平台尺寸消息停止提交。Worker 保留自然退出的实际状态、主动停止和异常结果，释放 EventLoop 及其原始 PTY 后才发布完成。调用方释放 Term 和图像锁后可限时等待结果并 join Worker。默认 Client 关闭时释放 GUI 租约，工作终端仍归 Daemon 持有。进程内对照入口在 View 释放时请求停止其持有的 Runtime。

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

Daemon 是可独立启停的用户级后台进程。Client 通过同用户、同产品端点核验运行实例，无有效实例时按需启动。普通账户直接运行 Loomterm 即可使用完整的 Client–Daemon 路径。未来可选登录自启仍使用同一连接契约。

| 操作／条件 | 设计语义 |
| --- | --- |
| 关闭 GUI 主窗口／退出 GUI | 默认 Detach；工作 Terminal、Shell 和 Agent 继续运行 |
| GUI 异常退出 | Daemon 与工作 Terminal 不应因此终止 |
| 重新打开 GUI | 连接现有 Daemon，恢复原有工作 Terminal 和布局 |
| 显式关闭 Pane / Tab | 关闭相应内容及其所属的工作 Terminal |
| Daemon 有 Terminal、后台任务或 Client | 保持运行 |
| 无 Terminal、任务及 Client | 生命周期实现默认延迟 60 秒退出，活动恢复时取消计时 |
| 显式停止 Daemon | 明确终止后台运行时并有序清理工作资源 |
| Daemon 重启／OS 重启 | 恢复布局、配置、启动信息；不承诺恢复原活进程 |
| Daemon 崩溃 | 不承诺工作 PTY 或 Shell 可接管，报告故障并避免误认新运行时为旧运行时 |

当前进程入口为 `loomterm-service.exe`、`loomterm-desktop.exe` 和 `loomterm-cli.exe`。Service Provider 通过共享的 `loomterm-daemon` 与 `loomterm-runtime` 库管理终端；LocalProvider 由 Desktop 在进程内运行。同一环境由持有环境写锁的 Provider 实例管理，Service 空闲时可按策略退出。桌面关闭默认只分离 GUI 租约。StopWait 停止接收新工作并等待现有终端及布局结算；失败时公开幸存 ID、存储状态和明确的重试/强制出口。

Windows IPC 使用限制到当前用户 SID 的本地命名管道；Linux/macOS 使用私有 Unix Domain Socket 并校验对端身份。Windows Service 可作为后台子进程脱离 GUI 存活。操作系统或外部 Job 仍能结束 Provider 和工作进程，因此恢复流程通过实例身份识别 Provider 换代，不声称恢复已结束的 OS 进程。

远程 GUI 正常退出时 Detach，显式 Daemon stop 有序回收工作资源。恢复分三层。

- **连接恢复**重新附加仍存活的 Daemon 和 Terminal，继续使用原进程、Grid、History 和 Runtime 状态。
- **工作环境恢复**在新 Daemon 中根据持久化的 Workspace、Tab、Pane、Split、Group、启动配置和工作目录恢复布局及启动入口。用户明确打开 Pane 后启动新 Terminal。
- **任务恢复**作为后续专项，使用 Agent 原生 Resume、可恢复 Session、任务上下文和工作进度，并结合 Terminal History 恢复。恢复内容和历史并不恢复原 OS 进程。可能有副作用的任务由用户或明确授权的恢复流程启动。

## 8. Client、窗口和输入控制

命令面板和固定命令使用活动 Pane 的快捷键 Action。清除历史、滚动和重置模式由 Daemon 的 Runtime 执行。Shell Integration 根据受支持的交互式 Shell 的命令结束信号自动重置输入模式，因此 GUI 分离后仍然生效。

Daemon Workspace 与上游对照入口共用应用及窗口初始化。Client 管理主题、窗口、Settings 和侧栏呈现。Daemon 提供当前 Pane 的目录与聚合状态，并独立发布布局和 Terminal 元数据。修改共享布局沿用原 Terminal。

每个 Provider 接受一个活动 GUI 租约。Client 拥有单个主窗口及辅助窗口。重复启动可激活活动窗口。CLI 连接与事件订阅独立于 GUI 租约。工作区有三类桌面表面：左侧 Tab 与 Group、中部 Terminal Canvas 和 Split Pane、右侧 Files/Git 与只读工作区面板。

多个 CLI RPC 短连接及必要的事件订阅不占据 GUI 的唯一活动控制席位。控制连接承载状态、管理、输入、授权和 Watch。独立 Surface/媒体连接在租约范围内取得投影视图和图像。Provider 对同一 Terminal 的输入及修改操作有序处理；自动化操作仍需明确目标和授权。只有活动控制视图可以提交几何尺寸。

原生窗口复用 ELYTerminal 的三列布局，在中间呈现 Terminal 与分屏，左侧组织 Tab 与 Group，右侧提供 Files 和 Git。

## 9. IPC、Control CLI 与 Events

控制通道复用同用户端点，Windows 使用 Named Pipe，Linux 和 macOS 使用 Unix Domain Socket。控制连接先核验协议版本、环境身份和 Provider 实例，再承载带请求 ID 的结构化请求与响应。现行线协议以 `loom-protocol`、`loom-platform` 和 Provider 调用链为准，不沿用旧 JSON-RPC 2.0 草案的消息格式描述。

Control CLI 提供服务与环境状态、Terminal 创建、列表、检查、关闭、输入、等待、事件订阅和访问控制。请求由 Provider 的策略和当前实例校验。Terminal ID 绑定 Provider 实例；新建请求指定程序、参数和工作目录。CLI 与桌面使用同一布局与终端权威状态。

事件使用有界 Provider 日志和实例内单调游标。游标过期明确返回错误，由调用方重新获取授权快照后继续 Watch。Surface 和媒体页走独立连接，不依赖事件连接搬运像素。

IPC 校验身份、帧长度和请求目标，限制队列、图像与历史读取大小。输入按 Terminal 排队，无法接收时返回错误。后台 PTY Drain 独立于渲染和 CLI 读取。

`loomterm-cli.exe` 是无 GUI 控制入口，经同一环境的 Provider 管理工作。Windows 安装版将其放在 `bin/loomterm.exe`，可选 `bin/ltm.exe` 遵循清单选择。Service 存活且策略允许时 CLI 可创建和控制终端；新 GUI 可发现共享工作区。CLI 不是独立 Daemon 名称，也不携带 GPUI。

本地 IPC 应限制到相应用户／产品实例，避免跨用户或跨产品误连接；校验请求、端点、权限及资源大小。Clipboard 保留上游授权语义，禁止通过后台运行绕过确认。不得无故更改用户 Shell、Agent、SSH 等工具的正常数据路径。

Provider 为 TerminalView 产生可序列化投影和带版本的媒体资源。Client 校验实例、终端、订阅及修订后更新呈现缓存。GUI 租约、读视图、控制提交和像素分页有各自的身份及预算，UI RenderImage 与纹理由 Client 管理。

Windows 在授予 GUI 租约时尝试从 Named Pipe 取得对端的进程句柄。新的附加请求可通过此句柄确认旧进程已退出并回收其租约。进程身份不可用时按租约期限回收。此检查不需要后台轮询。

## 10. 持久化与系统集成

### 10.1 平台布局与更新边界

Workspace 包含 15 个 Cargo 成员，实际归属见 §2.2。Windows 候选安装布局将 Desktop、Service、Handoff、Updater 与 ConPTY 三件套放在同一安装根，`bin/loomterm.exe` 是 CLI 入口，短名仅在安装清单选择时存在。打包脚本从同一 Release 构建产生 ZIP 和 NSIS 安装输入，并输出版本、文件清单与 SHA-256。未提供生产 Ed25519 密钥时，生成材料仅供开发候选使用。

Windows Settings 可查询发布版本、显示平台 ZIP 的 SHA-256 并打开直接下载链接。用户自行下载、核对 ZIP 哈希并解压，再明确选择软件包目录执行 Apply。已安装 `loomterm-updater.exe` 在申请排水前验证签名清单、版本及文件库存；Apply 传入 `--drain`，只请求有序等待且不会强杀终端。安装目录外执行器负责整包备份、原子文件替换、健康检查与失败回滚。更新由用户主动启动，不静默下载或安装。事务标记存在期间，安装侧启动准入和 COM 激活均被拒绝。

macOS 与 Linux 的 Settings 解析平台资产 URL 和 GitHub SHA-256，显示两者并打开直接下载链接。用户自行下载和核对文件，不提供应用替换流程。四平台 CI 构建不代表公证、正式密钥签名、真实安装注册及安装/升级/回滚/卸载链路已通过。发行环境验证见 [开发指南](develop.md)。

Daemon 是共享 Workspace 的单一写入者。布局快照通过原子替换持久化，连接恢复沿用存活实例的 Terminal。重启后恢复布局、配置和启动信息，按用户操作启动对应 Pane。Client 独立管理界面设置。任务上下文、进程与历史恢复属于后续工作。

Windows COM Handoff 在安装激活与带 `LOOMTERM_ROOT` 的隔离实例间使用不同 CLSID。已启动的用户级 Provider 接受 Handoff 并取得 Console 管道，DefaultTerminal 激活仍受 Windows 的用户选择和安装注册约束。NSIS 输入仅按精确路径注册 Loomterm 私有 COM Server，并由安装记录控制卸载时清理。`scripts/windows-user-path.ps1` 只管理安装用户的 PATH 项，避免覆盖其他条目。默认 Terminal 选择、生产系统 CLSID 路由和真实安装跨进程 Handoff 仍须在隔离 Windows 账户验收。

Windows 是主要原生验收平台。Linux 和 macOS 各自使用平台 PTY、窗口及桌面服务。开发与验收入口见[开发指南](develop.md)。

## 11. 扩展边界与旧工程迁移

保留 ELYTerminal 已有 Files、Git、Diff、Settings、Shell Integration 等功能。Agent 功能从现有 OSC 状态、进程检测和 Shell Integration 机制出发，按实际需求扩展。Reader、Previewer 和 Plugin 是后续产品扩展方向；通用 Pane 已确认，不意味着现在要为所有可能类型设计完整插件 ABI、远程协议或内容服务。

旧 Loomterm 中的启动互斥、产品路径隔离、生命周期、IPC/Surface 算法、Agent Detection/Integration、Reader Core 和原生测试用例可评估迁移。只迁移在新架构中有价值、许可清楚且可验证的部分；不因旧实现存在就延续其 Herdr/WezTerm/libghostty 依赖或数据模型。

已确认的未来功能见 [TODO](todo.md)。正在讨论的详细设计见[当前设计](design.md)。

## 12. 源码入口

- [产品库入口](../../src/lib.rs) · [Windows Desktop](../../apps/loomterm-desktop/src/main.rs) · [Desktop Worker](../../apps/loomterm-desktop/src/worker.rs) · [LoomUI Workspace](../../crates/loom-ui/src/workspace.rs)
- [Provider 与 Service](../../crates/loom-provider/src/lib.rs) · [Runtime PTY](../../crates/runtime/src/term/pty.rs) · [Protocol](../../crates/loom-protocol/src/lib.rs) · [Surface Client](../../crates/loom-client/src/remote.rs)
- [Windows COM Handoff](../../apps/loomterm-handoff/src/lib.rs) · [Updater 事务](../../crates/loom-updater/src/windows.rs) · [Updater 入口](../../apps/loomterm-updater/src/main.rs)
