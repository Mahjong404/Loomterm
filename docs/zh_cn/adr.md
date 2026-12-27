# Loomterm 架构决策记录

简体中文 · [English](../en_us/adr.md)

## 平台与上游

### 采用 ELYTerminal 作为原生终端基线

Loomterm 需要保留成熟的终端交互、GPU 绘制和 Windows 系统集成。采用 ELYTerminal 的固定源码、Alacritty/VTE Fork、ConPTY 与 GPUI 平台 Fork。旧工程提供生命周期和测试经验，迁移以新运行时的资源所有权、许可和实际收益为准。[上游与版本](upstream.md)

### 保持单一 GPUI 类型体系

Ely-GPUI-Components 是主要组件库，gpui-kit 按需补充。两者跟随同一固定 GPUI 在同一窗口使用，保留平台 Fork 的文本渲染、混合剪贴板和窗口修复。0.2.8 使用 GPUI 0.3.14。Kit 资产与主题按实际组件需要接入。[上游与版本](upstream.md)

命令面板使用现有的快捷键 Action，终端命令和输入模式重置由 Daemon Runtime 执行，使手动操作和 Shell 集成共用同一终端状态。

v0.1.0 R0 已移除源码零引用的 `gpui-kit`，取代上述补充组件方案。

R0.2 将 GPUI 更新到 0.3.0。官方实现会丢失 Windows 剪贴板文件，并让低层控件收到上层对话框的点击。仅替换平台后端又造成 AccessKit 类型冲突。根 Workspace 因此采用与 Ely 同一提交的[统一补丁](upstream.md)，保持单一类型体系。

### Windows 以 MSVC 为首选

Windows 原生开发使用 MSVC 和 Visual Studio Build Tools，保证编译、运行及系统组件验收使用相同工具链。保留 GNU／MinGW 后备路径。[构建与验证](develop.md#构建与检查)

## Runtime 与产品模型

### 由用户级 Daemon 持有工作终端

GUI 或自动化调用者退出属于连接生命周期。Daemon 持有唯一 PTY、解析器和工作进程，使 Detach 保留真实 Shell 状态。按需启动和空闲退出控制常驻成本，普通启动无需登录配置。外部终止后的可靠性重点是恢复工作环境和任务。 [生命周期](architecture.md#7-daemon-生命周期)

### 基础协议回复复用 PTY 的输入通道

将基础回写与像素尺寸回复放在 Runtime Listener，可在 View 事件泵暂停或缺席时继续应答。启动和 Resize 使用同一个拟合后的尺寸。Listener 在解析期间调用，使用随 Resize 更新的尺寸快照，避免重复获取 Term 锁。复用 EventLoop 写入通道保留回复顺序，无需新增线程。[Runtime 与渲染](architecture.md#6-terminal-runtime-与渲染分离)

颜色查询也在解析时回复。Alacritty 将该条查询看到的 OSC 覆盖传给 Runtime Listener，使同一批输出内的 Set、Query 和 Reset 各自按序生效。Listener 仅在没有覆盖时使用 RGB 默认快照。默认值更新与解析共用 Term 锁，回复复用原输入通道。Alacritty 的默认回调仍向其他使用方发送原有颜色请求事件。[Runtime 与渲染](architecture.md#6-terminal-runtime-与渲染分离)

### Worker 在报告完成前释放 PTY

固定 Alacritty 的 EventLoop 返回值还包含原始 PTY。由原有 I/O Worker 在退出后先析构返回的 EventLoop 和解析状态，再通知控制端并允许 join。这样关闭 Pane 和窗口不会把原生等待放到 GUI 线程，也无需为每个 Terminal 增加清理线程。Windows 启动句柄和管道修复直接应用于固定 Fork 的本地源码，保留终端协议与 Handoff 路径。[Runtime 与渲染](architecture.md#6-terminal-runtime-与渲染分离) · [上游来源](upstream.md)

固定版 OpenConsole 启动时发出 DA1，并等待最多三秒。原生探针观察到早停时 HPCON 关闭调用先返回，输出管道与工作进程要等到握手超时才退出。由已有管道线程匹配启动序列并完成这一次回复，使其独立于可能已经停止的 EventLoop。关闭时限时等待回复写入，随后按原有语义回收资源。系统 ConPTY 回退和外部 Adopt 保持原有协议路径。[OpenConsole 启动源码](https://github.com/microsoft/terminal/blob/v1.24.12741.0/src/host/VtIo.cpp#L179-L218)

### 按值传入 Runtime 配置

SettingsStore 在应用侧保存配置。Runtime 启动和实时更新共用只包含实际可调字段的快照。Alacritty 继续持有已应用的默认值，以字段比较判断是否更新。其专用入口沿用主屏历史容量调整，保留程序通过 VT 设置的光标和键盘模式，并避免重复派发标题事件或整屏重绘。使用 Term 和 Worker 的既有锁顺序，与 Resize、协议输出及 Stop 协调。[Runtime 与渲染](architecture.md#6-terminal-runtime-与渲染分离)

### 在输出扫描时聚合 Metadata

复用 `Tapped` 已经完成的协议识别与 Holder 判断，在 Worker 读到完整序列时更新 Shell 和 Agent 状态。Metadata 独立加锁，普通文本由现有扫描和 VTE 路径处理。Client 合并展示变化，通知保留触发时的标题、状态或命令耗时。按需借用字段保留了现有 Records 容量限制，也让 Headless 调用方在没有事件消费者时读取状态。[Runtime 与渲染](architecture.md#6-terminal-runtime-与渲染分离)

### 在 PTY Worker 上分批维护历史

复用现有 EventLoop 和两秒空闲策略，使无 GUI 会话也能压缩历史。两张 Grid 以环形存储的物理槽位记录待维护位，滚动只标记进入历史的行，解包只标记生成解码副本的槽位。Resize、Reflow 和存储布局调整后按新边界重建索引。维护使用 Term 的非阻塞公平锁，每批最多 64 行，并按列宽降低上限。该策略保留现有 PackedRow 编码、视口保护和按需恢复，缩短长历史的单次持锁时间。两张 Grid 的可维护范围清空后，Worker 继续等待 PTY 或新的历史活动。[Runtime 与渲染](architecture.md#6-terminal-runtime-与渲染分离)

### 独立编译 Terminal Runtime

将已能脱离 GPUI Application 运行的终端内核放入 `loomterm-runtime`。GUI 与 Daemon 都直接依赖这份实现。独立包使 CI 能用锁定依赖验证实际编译闭包。引用规则、Prompt 标记、剪贴板协议数据和逻辑图像留在 Runtime，拖放、导航、授权界面和 GPU 纹理由 Client 处理。

### 用本地端点确认 Daemon 实例

启动者通过同用户控制端点读取就绪状态和随机生成的实例 ID。Windows 使用持续持有的首命名管道实例，Unix 使用独占文件锁保护 Socket 绑定及清理。这样并发启动、退出和崩溃恢复依赖操作系统持有的资源。Terminal ID 包含所属实例标识，退出完成由已有 Runtime Worker 唤醒 Registry。后台等待由连接、完成通知及空闲期限驱动。

### 分开验证 Windows 服务功能和进程独立性

历史 V04 观察到仍在 Job 中的 Shell 可跨 Client 退出保留变量和目录。受控 Kill-on-close Job 在最后一个句柄关闭时会终止成员。受控三层实验也证明显式脱离后仍可能属于祖先 Job。WezTerm 的 Windows 启动通过 `DETACHED_PROCESS` 隔离控制台，服务路径允许处于 Job 中。[Windows Job](https://learn.microsoft.com/en-us/windows/win32/procthread/job-objects) · [WezTerm 启动源码](https://github.com/wezterm/wezterm/blob/20240203-110809-5046fc22/wezterm-mux-server/src/main.rs#L145-L154)

Loomterm 先复用同用户已就绪实例。创建时根据直接所属 Job 的权限优先尝试脱离，查询失败或显式脱离被系统拒绝时可尝试普通后台创建。Herdr CLI 将直接 Job 的 Kill-on-close 纳入就绪判断，Herdr Core 在一般环境允许普通后台进程。历史实测和生产进程回归均表明，Job 成员关系与 Shell 能否跨 Client 退出保留是不同问题。统一入口和状态聚焦实例身份、就绪及连接结果，兼容受宿主管理的正常运行，也支持无需登录自启的便携使用。Herdr `ExecGroup` 的受管进程 Job 属于另一层回收契约。Loomterm 保留 ConPTY 关闭、排水、回收顺序及 Handoff 所有权。 [Herdr CLI](https://github.com/herdrdev/herdr/blob/e8d7d9705a7a2c89cef4dd42079379f05685af87/src/platform/windows.rs#L1656-L1701) · [Herdr Core](https://github.com/herdrdev/herdr-core/blob/d21484342a1431b018f41e753b328ad049983649/crates/herdr-core/src/platform/windows.rs#L574-L674) · [ExecGroup](https://github.com/herdrdev/herdr-core/blob/d21484342a1431b018f41e753b328ad049983649/crates/herdr-core/src/platform/windows_exec.rs#L124-L176)

Windows 启动使用 `CreateProcessW` 禁用句柄继承，避免 Daemon 持有启动者的输出管道，导致 CLI 调用方无法读到 EOF。

### 复用 Tab 和 Split，分离 Pane 与 Terminal

保留上游可选分组与分割布局，把工作身份从布局叶节点和 GPUI Entity 中分离。移动、分组与重命名沿用同一 Terminal。产品采用单活动 GUI，多个 CLI 调用通过共享的控制与事件边界访问 Daemon。[对象关系](architecture.md#4-domain-与对象关系)

Daemon 是布局的单一写入者。带修订号的更新可拒绝旧视图提交，原子替换保留上一个完整快照。可恢复布局保存启动信息。用户明确打开 Pane 后才创建新进程，因此重启不会自动重跑上个实例的工作。

### Windows Handoff 由 Daemon 接管

系统 COM 激活可能早于 GUI。激活入口启动或连接 Daemon，由 Daemon 接管 ConPTY 并建立布局对象，再交回通信管道。此顺序使会话归属与 GUI 租约无关。Windows 交接来的进程与句柄不进入持久化布局。用户可撤回由当前 Loomterm 注册的默认终端选择。[持久化与系统集成](architecture.md#10-持久化与系统集成)

### 使用有界日志交付控制端事件

Workspace 的 Terminal 元数据独立于可见 Surface 更新。隐藏的 Tab 可以接收状态变化，Client 无需获取隐藏视口。目录投影区分本地路径和 SSH 来源，文件和 Git 的本地操作使用明确的本地目录。

短连接共享同一请求协议。事件使用独立限额的长轮询和有界日志，PTY Worker 只发出合并的状态变化唤醒。过期游标明确要求从当前状态恢复。这使暂停订阅和后续恢复的成本有界，并为普通控制请求保留连接容量。

### 按视口版本分页并提交行更新

Daemon 在统一内存预算下为每个可见 Terminal 保留一份快照，并为最近访问的隐藏 Terminal 保留至多四份。一个 GUI 租约独立记录可见集合与键盘焦点。分页绑定实例、Terminal 和版本，行级更新还绑定基础版本。Client 验证所有页后替换绘制缓存，过期时重新读取快照。同一观察线程轮转刷新可见视口，在分段布局读取间处理终端更新，像素由独立 Worker 获取。释放租约后 Terminal 仍归 Registry 持有。

Windows 新的附加请求可在旧 GUI 的进程句柄表明其已退出时立即回收租约。Daemon 从管道获得身份，为每个租约保留至多一个句柄。无法取得句柄时按租约期限回收。

### 图像版本与独立像素分页

Daemon 在 Term 和 Graphics 的既定锁序内采集位置与不可变像素引用。多个 Placement 可共用同一像素版本。Surface 更新只携带图像引用，Client 在独立工作线程按页读取 36 KiB 像素并校验版本。并发的文字刷新可以继续使用相同版本，替换、删除及切换 Terminal 会使旧结果失效。每个视口最多投影 128 个 Placement 和 64 MiB 的不同像素，便于沿用现有 64 KiB 控制帧。Base64 和短连接的代价由大图实测决定是否需要进一步调整。

Client 按每次视图附加区分图像结果，快速切回同一 Terminal 时仍可发布已缓存的有效像素。搜索范围随同一份 Surface 修订号提交，Daemon 从活动 Grid 投影有界可见匹配。Grid 变化后旧的当前匹配坐标失效，Client 仅绘制当前查询的结果。

剪贴板待处理状态绑定 GUI 租约、活动 Terminal 和请求编号。Client 复用已有许可交互，执行写入前向 Daemon 领取一次有效提交。Daemon 限制队列和请求寿命。读取回复按完整 OSC 帧写入，扩展协议的待写数据使用既有输入预算。

Client 为仍可见的动画保留近期像素版本，最多额外缓存 64 帧和 32 MiB。停止、隐藏或替换动画后清除相应帧。GPUI 继续按当前视口释放不可见纹理。OSC 99 通知通过有界队列交付，按 Terminal 管理 ID 和活动列表。回执核验 GUI 租约和来源 Terminal，系统通知缺少关闭回调时报告 `untracked`。

## v0.1.0 重构的 R0 决策

以下结论用于[设计总纲](design.md)的下一轮接口评审。原型保留在测试和基准脚本中，产品路径仍沿用现有实现。

- **依赖**。官方 GPUI 与最小补丁的联测未满足全部可达路径。采用统一固定的 GPUI 0.3.0 补丁源和新版 Ely 组件，保持单一类型树及无头依赖检查。升级时逐项复核仍需保留的补丁。
- **主体起源**。Windows 创建进程时加入独立 Job，Unix 核对本机对端凭据和受管会话。另一环境可能缺少归属索引，已有控制台和另建会话也可能脱离证明范围。仅采信可验证的正向证据，归属缺失或冲突时归为 `UnknownPrincipal`。授予 `Owner` 需要独立外部来源证明。
- **输入和阅读**。保留 PTY 读取、解析与退出排水。按 Terminal 串行提交输入、协议回复和 Resize，在实际写入点核验权限，撤权回执等待在途 I/O 终态。部分进度只计已确认字节，送达不明时禁止自动重发。独立阅读确认须匹配当前工作身份、发布代次和绑定。
- **视口和媒体**。保留一份 Grid 和一个有效尺寸。观察者按锚点定位并按范围读取，重排时映射锚点，历史淘汰时显式失效。媒体读取和解码进入有界后台任务，发布前复核实例、图像、代次和屏幕状态，避免慢读阻塞输入和停止。
- **Windows 更新**。优先继续验证安装目录外的暂存执行器。跨环境排空并持有安装级独占权，有未知占用时推迟替换。暂停 COM 注册后旧工厂引用仍可用，须显式拒绝新工作并注销，回滚后从新进程恢复注册。保留事务记录至整包健康检查通过。真实签名、冷激活和断电恢复仍需发行环境验证。

## v0.1.0 重构的 R1 决策

- **管理入口**。跨环境无法从“未命中本实例的 Job 或会话”证明外部身份。R1 无头验证限于独立登记的本机启动器。可信操作者在空的隔离根或已停服的已核实环境中，将同一外部启动器直接执行 `loomterm-service --launcher-identity` 的输出独立保存为 `.owner.json`。这条命令只输出 OS 证据。CLI 和在线服务均不代办登记。服务按连接核对对端的直接父进程、启动时间和受管归属。更换启动器或确认副本后须重新登记。无法核实的来源受限。此约束不防同用户主动改写登记文件。
- **工作与回执**。服务串行受理操作，控制连接的阻塞读写留在有界工作线程。新建请求的去重记录持续到工作完成，已完成记录在实例内限时保留。达到上限时拒绝新增写入，保留停服入口。按请求 ID 续查只返回原始受理回执，按终端 ID 等待才获取终态。已退出终端只保留有界文字尾部和退出结果。未知送达不自动重发，停服后不跨代恢复结果。
- **交付边界**。保留现有 Desktop、Daemon 与 Runtime。新无头程序使用独立的版本化端点与显式环境，不读写旧环境业务文件。R1 未冻结 IPC 格式与容量参数，双宿主和审批验证仍按后续阶段执行。

## R2 · v0.1.0 双宿主与两条连接

- **工作归属**。同一环境只有持锁实例接受工作。策略改变期望模式后，在线实例继续应答，Local 拒绝新建并等待用户结束既有工作。Service 可在交互端分离后继续运行。释放锁后才按新模式启动。两个宿主共用准入、回执、布局事务与排水状态机。测试用 `loom-local-harness` 只驱动无窗口 Local，发行包不携带它。
- **结果与持久化**。实例在启动成功时连续登记工作 ID，区分从未签发、已淘汰与换代。先跟踪进程，再提交布局。保存失败时保留活对象和未落盘布局，显式报告存储错误。停止确认与进程退出分开记账，恢复布局不重放历史命令。
- **控制与画面**。独立的控制连接持有租约。服务端为获准视图签发一次性票据，核验实例、租约、订阅、视图及系统对端。画面连接每次拉取一份完整投影或对应修订的原始图像，按块检查租约。丢帧或修订不符时重取，重连只恢复订阅。客户端将隐藏快照、在途重组与已交付对象共用一个预算，服务端另限并行发送与待发送字节。Local 持有带预算的共享引用。
- **呈现与输入**。每个终端保留一个 Grid 和一个有效尺寸。独立视图保存阅读锚点，历史淘汰明确失效。仅控制视图提交尺寸变更，平台确认后发布。权威端按当前模式编码逻辑键和粘贴，客户端延迟通知不参与编码。入队回执不证明子进程已读取。
- **系统边界**。Windows 中继仅向经核实的同安装宿主交接，Service 从已验证的中继进程复制句柄。旧 Daemon 单独构建其宿主，仅在原有发行包暂存区保留历史文件名。关机通知由普通隐藏顶层窗口或 Unix 信号转交宿主排水。内存注册测试不改变默认终端，桌面激活与真实安装仍需后续验证。

## R3 · 无头协作、审批与写入顺序

- **提交和撤权**。每个终端的输入和 Resize 共用有界提交顺序。Windows 在原生写线程、Unix 在 PTY 事件循环的实际写入点复核授权、控制代次和有效期。先使受影响的授权失效，再等待写入屏障，避免已排队的旧输入在交还后生效。人工接管置锁，分离、断线或到期只释放持有者，显式交还才解锁。显示策略与无关授权的变更保留当前写入。部分写入或回执丢失时按已知进度或 `DeliveryUnknown` 报告，客户端只按原请求 ID 查证。
- **审批范围**。继续按系统对端识别来源。无头阶段由 Owner 显式启用审批模拟，未启用时跨终端申请返回 `approval_required_no_gui`。申请时解析目标，绑定源终端、实例、业务请求、动作、范围和期限。单次读取在批准时冻结指定命令的输出，只可领取一次。命令流随命令结束、超时或撤销失效。批准不会重放写操作。会话信任限工作区，随源终端或实例结束而失效，保留人工锁和管理面边界。
- **命令与事件**。运行时同序解析 OSC 133、备用屏和 OSC 7502。只有确认空闲提示符、无草稿且持有控制权时才能提交 `run`。按命令编号等待，只保留有界的当前或最近命令文本，缺失时显式失败。事件长轮询保存有界游标和连接，断档时由调用方重新获取快照。CLI 观察视图使用服务端文本投影，重连只恢复观察或重新申请控制。
- **Agent 与阅读**。L1 受业务 CLI 开关控制，终端内的 L2 独立解析。L1 绑定期间屏蔽低优先级来源，命令或终端退出时释放。按会话、任务和来源序号裁决迟到事件。新宿主的输入、自动回复和查询保留未读状态。只有显式标记或匹配当前桌面租约、可见 Pane 和发布代次的焦点回执可消费未读。

## R4 · 原生桌面与双宿主

### 实例、租约与能力边界

为了让关闭业务 CLI 后的桌面仍能管理工作，Desktop 在订阅首个终端前就取得独立 GUI 租约。在线实例保留路由权。没有在线实例时，Desktop 根据策略在进程内打开 Local，或按需启动 Service。IPC 在校验用户、进程身份和受管起源后，可凭同安装目录的 Desktop 映像认定外部 Owner。常规桌面启动无需预置 `.owner.json`。受管来源与证据冲突仍由三态起源规则裁决。

桌面后台线程通过 `WorkspaceRead` 和 `WorkspaceAdmin` 读取工作区、创建和关闭 Pane、审批及更新策略。布局写入携带 `expected_layout_rev`。LocalBackend 与 RemoteBackend 都实现 `TerminalViewSurface` 和 `TerminalControl`。`UiTerminalView` 仅借用这两项能力及视图标识。Canvas 接收投影帧，通过消息提交键盘、带修订号粘贴、滚动和控制视图的尺寸变化。终止工作由窗口管理命令处理。

### 展示、焦点与审批

Local 推进宿主事件循环，Service 连接另开 Watch 长轮询。后台合并脏视图，向 GPUI 的单槽通道发布最新状态，定期重读元数据。左右栏与 Pane 树分别适配窗口宽度。Canvas 按字体度量排格，使用列、行光标坐标，绘制 ANSI 样式、IME 预编辑和 Kitty 图像。纹理由桌面按图像版本缓存。

侧栏按全 Tab 的 Pane 归组，并由领域层筛选 Agent 代表。桌面在下一帧复核窗口焦点、遮挡和视图绑定后发送正向焦点回执。Provider 校验租约、布局和焦点序号，按终端、会话和发布代次消费未读。焦点序号与发布代次独立。

在线桌面可接收审批事件。一次性授权仅覆盖指定命令的冻结输出或单命令流。会话信任可单条或全部撤销，人工控制锁须显式交还。桌面失租时清除待审和未领取的请求。Local 有工作或活跃客户端时关窗需确认，确认后关闭宿主。Service 关窗分离，重新打开可查看等待停服状态并取消等待或强制结束。

### 存储与只读面板

策略更新由持有 `.lock` 的 Provider 比较策略修订号和文件摘要后原子替换。`auth_epoch` 只随授权字段变化。解析失败时，冷启动采用受限策略，在线保留上次有效快照，两者都阻断业务 CLI 并保留残稿。语言、减少动态效果和自动检查更新等显示偏好单独存入 `desktop.json`。更新检查查询 GitHub 最新发行信息。

为避免目录遍历与 Git 命令占用输入路径，Provider 在独立工作线程中处理仓库探测和 Files/Git 请求，最多并发三项。仓库结果按目录短期缓存，面板按请求代次取消和淘汰旧结果。Files 校验导航根，Git 禁用可选锁，并在启动前检查目录与仓库配置。保守检查会使部分挂载点或使用外部配置的合法仓库显示不可用。

### Windows 接管与托盘

COM 中继先选择在线实例。离线 Local 通过 `--handoff-launch` 启动 Desktop，等待权威实例就绪后提交句柄。Service 接管后尝试激活或启动 Desktop，启动失败时工作仍保留。终端来自 Provider 对六个 ConPTY 句柄的接管。隔离实验按数据根派生私有 CLSID，使用跨进程 COM，不修改系统默认终端注册。

Windows Service 在关机通知窗口线程上管理 Shell 托盘图标。`service_ui.show_tray_icon` 默认关闭，显隐独立于工作数量和桌面连接。菜单可打开桌面、显示活跃工作数和请求完全退出。关闭图标保留 Service，停服时移除图标。其他平台不提供这套 Win32 托盘与 COM 集成。
