# Loomterm 当前设计

简体中文 · [English](../en_us/design.md)

这里记录正在讨论、待确认或已批准且尚待实施的详细技术设计。决策生效并落地后，将长期理由归入 [ADR](adr/README.md)，实现边界归入 [Architecture](architecture.md)，并从本页清除已完成的专题。实现与验收证据由 PR、Issue 和 Git 保存。

---

# Loomterm v0.1.0 重构设计总纲

状态：R0 技术验证开工基线（待实施，尚未构成合并或公开发行授权）

Loomterm 是面向开发者、终端重度用户与 AI Coding Agent 的原生 Terminal Workspace。项目以 Terminal 为核心，Windows 优先，覆盖四平台交付。本文是 v0.1.0 破坏性重构的唯一权威设计文档。

**冻结与阅读约定**：采用三阶段冻结策略（见 §16.1）——R0 开工时冻结外部可观察的行为不变量与状态所有权边界；跨模块接口契约在 R0–R2 真实进程实验后冻结；最终对外 CLI、IPC 与持久化格式在双宿主验证后冻结。内部 crate 划分、锁实现与缓冲区阈值允许随实测调整，但不得削弱已承诺的行为语义。P2/P3 延后项不得自行升级为 v0.1.0 交付要求。

---

## 01 · 核心决策总表

| 主题 | 最终有效结论 | 核对章节 |
| --- | --- | --- |
| 兼容与发布节奏 | v0.0.1 → v0.1.0 全面破坏性重构，不迁移旧数据（但保护旧数据与旧实例不被误改或误杀），1.x 前不承诺 Stable 与前代协议兼容，v0.1.0 前不发布 Alpha/Beta/RC 中间版本 | 02、14、15 |
| 产品入口与运行模式 | Desktop、CLI、Service 为独立产品入口；每环境仅运行 Local 或 Service 之一（互斥），完整安装包默认启用 Service；在线实例独占路由权，模式切换待安全停机后生效 | 03、04 |
| Windows 程序布局 | 安装根目录放置 `loomterm-desktop.exe`、`loomterm-service.exe`、`loomterm-handoff.exe`、`loomterm-updater.exe` 与 ConPTY 三件套（不加入 PATH）；`bin/` 仅放 `loomterm.exe`（及可选短名 `ltm.exe`）并加入用户级 PATH | 07、09、15 |
| Windows 便携版 | Windows 便携 ZIP 渠道与可移动介质模式后置至 P2（v0.1.0 后）；v0.1.0 底层保留环境身份、逐文件 `SafeStore` 校验与 `LOOMTERM_ROOT` 隔离（跨环境隔离属本地产品必保项） | 05、15 |
| 托盘与退出语义 | 托盘开关在统一策略 `service_ui.show_tray_icon`，默认关，后台任务、异常或提醒均不得自动点亮。Local 关窗警告并有序终止；Service 关窗默认分离（Detach） | 04、05 |
| 策略单一真相源 | 运行模式、业务 CLI 接入、托盘与恢复策略统一存放在 `<data_root>/policy.toml`；v0.1.0 不提供关闭最后 Owner 管理入口的独立开关，防止 Headless、无托盘且无 GUI 时自锁；外部编辑支持热重载与残稿保护 | 05、11 |
| 威胁模型与三态鉴权 | 同用户下防范 AI 误操作与提示词注入引发的越权扩散（非内核沙箱）。服务端按 OS 起源输出三态主体：`Owner` / `TerminalPrincipal` / `UnknownPrincipal`（默认受限，绝不自动升权）；跨终端只读与会话信任经 GUI 审批 | 10 |
| 输入提交与撤权屏障 | 同一 Terminal 的控制权交接、写入准入与 Resize 共享单写入者提交顺序与撤权屏障；撤权回执代表旧权限不再产生新提交，部分写入如实报告进度或 `DeliveryUnknown` | 07、10 |
| Workspace 与仓库分组 | `Workspace → 可选 Group → Tab → Split Layout → Pane → TerminalView / Terminal` 解耦。默认综合全 Pane 逻辑仓库分组（多仓归入混合仓库，P0）；手动 Group 保留 Core 模型与最小 CLI，Desktop UI 入口暂隐 | 06、08 |
| Agent 状态与筛选 | 内部状态 `Working / Blocked / Error / Done`（辅助 `Idle / Unknown`），按 `(TerminalId, AgentSessionId, task_id, source_seq)` 防迟到事件覆盖。待处理筛选 = `Blocked ∪ 未读 Error ∪ 未读 Done`（已读 Error 保留在「执行失败」筛选） | 08 |
| 视觉与动效范围 | v0.1.0 原生仅实现身份融合状态图标与减少动态效果静态态，采用标准缓动 Token；v0.2.0 UI/UX 重塑（Winc 卡片框架、联动分层玻璃、独立设置窗口与日常终端交互）见 §8.1；点阵、线性备选动效与 LUMEN 物理阻尼保留为后续参考 | 08、13 |
| Files / Git 边界 | v0.1.0 限定为只读轻量右侧栏（自主目录浏览 + 当前仓库分支与 `git status`），数据查询在目标 Host Provider 侧异步限量执行 | 08、11、12 |
| GPUI 与依赖栈 | R0 移除全仓 0 引用的 `gpui-kit`，迁往官方 `zed-industries/gpui` 0.3.0 与新版 `Ely-GPUI-Components`，并专项核验工具链 MSRV（当前 `1.98.1` vs 上游 `1.100`）与 ELY 平台补丁差异 | 13 |
| 自动更新边界 | Windows 安装版完整自动更新（含跨环境协调与回滚）为 P0；macOS / Linux 版本检查与校验下载引导为 P0，其原生公证静默自更新与 DEB/RPM 官方源延后至 v0.2.0 | 15 |
| 实施与发行边界 | 无头 CLI、起源鉴权与 Agent 闭环（R3）先于 Desktop 原生界面（R4）；SSH 多 Host、Home 与第三方扩展 PoC 归为 R5 可选研究，移出本地产品发行关键路径 | 12、16 |

---

## 02 · 基线、保留资产与 R0 开工前置步骤

整合锚点为仓库 `main` 提交 `b9e5bb6`（v0.0.1 发布基线 `e438365`）。自 v0.1.0 起独立于 ELYTerminal 演进，保留来源说明、致谢与 MIT / Apache-2.0 / Ghostty 许可（参见 [Upstream](upstream.md)）。

### 2.1 R0 开工前置步骤（切出 `stage/r0` 之前在 `main` 完成）

> 本节属仓库治理前置收尾，不计入架构可行性判据，也不计入 R0 代码交付单元。

1. **`#43`（组合验证）**：直接关闭，不合并。不将其作为独立功能合入主干。
2. **`#38`（Loom Visual Identity 1.0 图标）**：优先合并入 `main`，将品牌与打包图标资产锁定为重构起点。
3. **`#42`（回归修复：`#35/#36/#37/#39/#40/#41`）**：
   - 若 CI 全绿且无冲突，直接合并入 `main`，使其对 `crates/runtime` 与 Shell Hook 的修复进入基线；
   - 若存在冲突或未收口，关闭 `#42`，在 R0 仅移植 `#35`（同步绘制退出末行）、`#37`（Bash `PROMPT_COMMAND`）、`#40`（Shell 目录报告）、`#41`（Surface 元数据预算）至 `loom-runtime`，并将 `#36/#39` 转为新架构回归测试意图。

### 2.2 基线资产去留与已核实源码约束

- **旧数据保护与旧数据迁移分离**：v0.1.0 不迁移 v0.0.1 旧配置、旧布局或旧协议，但必须确保新旧数据路径与端点可区分；遇到旧数据或运行中旧实例时保留原件并明确报告，绝不误连、覆写或误杀旧工作。
- **优先复用成熟引擎，允许替换妨碍新契约的适配层**：扩大重写范围须指出复用方案具体在哪项新行为验收中失败。

| 资产 / 已核实源码事实 | 重构处理与 R0 专项核查点 |
| --- | --- |
| `crates/runtime` | 保留核心底座，适配层按需重写：保留 PTY / ConPTY / OpenConsole DA1 握手与排水、Alacritty VTE、Grid、2s 空闲分批历史维护、Kitty 逻辑图像与协议回写。须重点处理四处已核实源码事实：① `crates/runtime/src/term/pty.rs:445–483` 强校验 `conpty.dll`/`OpenConsole.exe` 在当前 exe 同目录（由新根目录布局直接满足）；② `crates/runtime/src/term/pty/metadata.rs:325–347` 当前在 `accept_user_input` 内隐式调用 `records.seen()`，须改为显式 `FocusReport` / `mark-read` 消费；③ `vendor/alacritty_terminal/src/event_loop.rs:206` 与 Windows `vendor/alacritty_terminal/src/tty/windows/blocking.rs:204` 存在多段缓冲与部分写入，新输入路径须实现单写入者撤权屏障（见 §10.3）；④ `crates/runtime/src/term/graphics/media.rs:25` 在解析 `Term` 锁内同步执行 `std::fs::metadata`/读文件，复用 Kitty 文件传输路径时须隔离慢 I/O 或移出热锁。 |
| `crates/daemon/src/registry.rs:240` | 废弃共享滚动位置：旧版 `scroll_to` 直接改写 `Term` 共享 `display_offset`，新多观察者视图严禁改写共享 Grid 滚动位置（见 §07.1）。 |
| Shell Integration Hook (`assets/shell-integration/`) | 保留并按能力分级：维持 PowerShell 5.1/7、Bash、Zsh、Fish 提示符与命令边界报告，不假设覆盖所有 Shell/草稿态；无法确认安全空闲时拒绝向现有交互 Shell 自动 `run`。 |
| `crates/daemon` 与 `src/control/` | 破坏性重写：旧 `src/control/daemon.rs:46–50` 仅客户端校验 `settings.control`（默认 `false`），服务端无准入校验；旧短连接 64 KiB JSON-RPC 与 `MAX_CLIENTS = 8` 全部替换。 |
| `packaging/windows/installer.nsi` | 重写并修复 `ELYTerminal #155`：`ElyFree` 宏（L60–68）将 `FileOpen ... a` 失败一律报 `Busy`，须区分路径不存在、无权限、文件共享冲突与运行中进程。 |
| 直接删除项 | `gpui-kit`（全仓 0 引用）、旧 `--embedded` 对照入口（`src/workspace.rs`）、旧短连接 JSON-RPC、已禁用的上游 ELY 更新客户端（`src/updates.rs`）。 |

---

## 03 · 状态所有权、模块解耦与并发约束

### 3.1 状态所有权矩阵（每类状态只有一个最终裁决者）

任何模块均可持有只读缓存，但只有表中的权威所属方可以提交对应状态变更：

| 状态或资源 | 权威所属方 | 跨模块协作边界 |
| --- | --- | --- |
| 业务规则、授权条件、布局规则、仓库归组与 Agent 状态迁移 | `loom-core` 定义纯规则，Provider 持有生效状态 | 传入显式事实、时间戳与主体身份，返回新状态、拒绝原因与待执行动作；Core 无句柄、不读系统时钟 |
| 环境实例、工作登记、布局、策略、授权、控制租约、请求去重与结果缓存 | 每个环境唯一的 Provider | Local 直调、Service IPC、CLI、Desktop 操作与 Handoff 均经同一套准入与提交路径 |
| 单 Terminal 的 PTY、解析器、Grid、终端模式、实际字节提交、Resize 与退出回收 | 对应 `loom-runtime` 实例 | Provider 提交带目标与权限屏障的操作；Runtime 返回真实提交进度、确认尺寸、最终输出与回收结果 |
| 可见区域、阅读锚点、滚动、搜索、选区、IME 组合与 GPU 呈现资源 | 各观察者持交互意图，Provider 管理订阅，Runtime 提供一致快照 | 通过 `ViewId`、历史锚点与画面修订号关联；销毁视图只释放自身资源 |
| OS 身份证据、进程句柄、单实例锁与原子文件操作 | `loom-platform` | 返回可核实的 OS 事实与失败原因；授权策略由 Core 裁决，Provider（或受限离线入口）执行 |
| 目录探测、Git 状态与逻辑仓库归属 | Provider 异步调度查询，Core 依据证据归组 | 查询结果带目标与请求版本；过期丢弃，失败保留最近可信态，首次未知单独呈现 |
| 安装目录内的整套程序与共享 ConPTY 文件 | 安装器或独立 `loomterm-updater.exe` | 按安装目录协调所有共用该版本的环境；单个 Provider 仅负责自身环境内的有序停机 |

### 3.2 候选 Workspace 拓扑与按能力切片的 `loom-api`

> 下表为候选物理组织（5 应用入口 + 9 核心库），在 R0–R2 期间允许按实际编译图合并或微调内部模块，但依赖方向、零 GUI 污染（INV-01）与 `TerminalView` 无终止权（INV-08）不可破坏。

```text
apps/ (5 个独立可执行入口)
  loomterm-desktop   ──► loom-ui, loom-api, loom-client, loom-provider, loom-core, loom-platform, loom-updater
  loomterm-service   ──► loom-api, loom-provider, loom-protocol, loom-core, loom-platform
  loomterm-cli       ──► loom-api, loom-client, loom-protocol, loom-core             (零 GPUI / 零 Runtime)
  loomterm-handoff   ──► loom-platform, loom-client, loom-core                        (轻量 Windows COM LocalServer 中继，零 GPUI)
  loomterm-updater   ──► loom-updater, loom-platform, loom-core                       (独立更新替换与健康检查进程，零 GPUI)

crates/ (9 个核心库)
  loom-core          ──► (Sans-IO：零磁盘 I/O / 零网络 / 零 OS 句柄 / 零 GUI)
  loom-api           ──► loom-core
                         按能力切片的 Trait 契约：
                         - WorkspaceRead       (只读列表/布局/元数据/Agent 状态)
                         - TerminalViewSurface (视口快照/行差量/图像分片/视图滚动锚点/FocusReport)
                         - TerminalControl     (获准输入/Resize/控制权交接，不含 kill)
                         - WorkspaceAdmin      (创建/关闭/kill/审批裁决/策略管理)
                         及 ViewportSnapshot、RowDelta、ImageRef、ModeSnapshot 等值类型
  loom-protocol      ──► loom-core, loom-api (双连接有界编解码、版本协商、CLI JSON Schema)
  loom-platform      ──► loom-core           (Named Pipe ACL / UDS、OS 起源证据、路径规范化、SafeStore、关机窗、COM)
  loom-runtime       ──► loom-core, loom-platform (PTY/ConPTY、VT、Grid、Scrollback、逻辑图像、Shell/OSC 元数据)
  loom-provider      ──► loom-core, loom-api, loom-runtime, loom-platform, loom-protocol
                         LocalBackend（进程内直调零拷贝）+ ServiceHost + 测试宿主 `loom-local-harness`（不随发行打包）
  loom-client        ──► loom-core, loom-api, loom-protocol, loom-platform (发现、冷启动、双连接、RemoteBackend、重连)
  loom-ui            ──► loom-core, loom-api, gpui, ely-gpui-component
                         TerminalView 仅持有 TerminalViewSurface + TerminalControl，类型系统上无法调用 kill/stop
  loom-updater       ──► loom-core, loom-platform (清单验签、暂存、多环境安全窗口检测、回滚状态机)
```

**边界检验准则**：更换 IPC 编码时 Core、`TerminalView` 与 CLI 业务输出不变；更换 GPUI 组件时无头验收照常运行；调整一次审批授权范围时 Local 与 Service 同步生效。不引入全局事件总线、全面 Actor 化或通用插件调度框架。

### 3.3 并发纪律、版本分离与候选五级锁偏序

- **按作用域排序**：布局变更按环境串行排序；输入、撤权屏障与 Resize 按单 Terminal 串行排序；磁盘落盘、目录/Git 探测、IPC 发送与 GPU 提交全部留在锁外，结果回写时核对目标与版本。
- **策略与授权无锁化（版本分离）**：
  - `PolicyAuthSnapshot` 采用不可变快照（`ArcSwap`）移出锁层级；
  - 严格区分 **`policy_rev`**（配置内容、显示/托盘设置、界面同步）与 **`auth_epoch`**（访问授权、业务 CLI 开关或会话信任变更）。**纯显示与托盘设置变更仅递增 `policy_rev`，绝不递增 `auth_epoch` 或打断正常输入**；
  - 当 `auth_epoch` 递增时，按原主体、原目标与原授权重核受影响的在途/排队请求，绝不误杀无关 Terminal 的正常输入；已撤销的旧授权或旧控制租约不能借后续重新授权恢复先前排队的写入。
- **候选五级锁偏序（以无循环等待和可测响应时间为验收标准）**：

```text
[锁外快照] PolicyAuthSnapshot (ArcSwap 读拷贝 + AtomicU64 policy_rev + AtomicU64 auth_epoch)

L1: WorkspaceLock   (Workspace / Group / Tab / SplitLayout / Pane 与 layout_rev)
 ▼
L2: TermLock        (单 Terminal 的 VT Grid / Scrollback / 终端模式)
 ▼
L3: GraphicsLock    (单 Terminal 的逻辑图像数据、Placement 与版本号)
 ▼
L4: MetadataLock    (Shell CWD / cmd_id / Agent 会话事实)
 ▼
L5: WriterQueue     (单 Terminal 写入者提交队列：统一排序写入、Resize 与撤权屏障)
```

> 现行 `crates/runtime` 中 `pty.rs:496`（`Term → Graphics`）与 `metadata.rs:340`（`Term → Metadata → Worker`）与此兼容；复用 Kitty 文件媒体路径时须解决 `graphics/media.rs:25` 在 `Term` 锁内同步读文件的问题。

---

## 04 · Provider、实例与进程生命周期

### 4.1 两种模式对比（同一环境严格互斥）

| 维度 | Local（进程内宿主） | Service（独立后台宿主，安装版默认） |
| --- | --- | --- |
| 启动方式 | 显式打开 Desktop 启动；CLI 绝不可拉起 GUI | 工作请求按需互斥冷启动；只读探测不建环境、不启动 |
| 控制端点 | Desktop 进程内托管同协议本机控制端点 | `loomterm-service.exe` 独立托管控制与画面端点 |
| 关主窗口 / 退出 Desktop | 弹出活跃工作与 Local CLI 断开警告（可取消）；确认后有序终止并释放 `.lock` | 默认 Detach：仅释放 GUI 租约，工作与 Service 继续运行，不亮托盘 |
| GUI 崩溃 | 不承诺终端存活；下次启动识别异常并走恢复规则 | Service 存活，按进程句柄或租约过期回收旧 GUI 租约，允许重新附加 |
| 远程与多 Host 聚合 | 禁止跨 Host 管理（普通 Shell 内可自行跑 `ssh`） | 保留资源 Host 标识；跨 Host 聚合属可选研究（见 §12） |
| 模式切换与路由权 | 分开记录期望模式（`pending_mode`）与当前生效模式：只要原实例在线，在线实例独占路由权（CLI、Desktop、Handoff 共用此规则，绝不因重读配置同时拉起两宿主）；完成有序停机释放 `.lock` 后新模式生效 | 同左 |

### 4.2 权威生命周期状态机与异常恢复出口

```text
[Stopped] ──(首次工作请求 + 持有冷启动互斥锁)──► [Starting]
[Starting] ──(子进程绑定端点 + 握手就绪)────────► [Ready]
[Starting] ──(子进程确认退出且未就绪)───────────► [Stopped] (释放锁)
[Starting] ──(调用方等待握手超时，进程未退)─────► 返回 Error::StartUnknown (不伪报 Stopped；锁随子进程句柄释放，防双实例)

[Ready] ──(Service 无活跃 Terminal 且无有效客户端)──► [IdleCountdown(60s)]
[IdleCountdown] ──(任意新工作或有效客户端)──────────► [Ready] (瞬时只读探测不续命)
[IdleCountdown] ──(计时归零)────────────────────────► [Draining(IfIdle)]

[Ready / IdleCountdown] ──(service stop --if-idle)──► 服务端原子判空（排除本次查询连接）:
   ├─ 空闲 ──► [Draining(IfIdle)]
   └─ 有工作/其他客户端 ──► 保持原状态，返回 Error::Busy { active_terminals, active_clients }

[Draining(IfIdle)] ──(关闭监听端点「不可回退点」前收到新工作)──► [Ready] (原子回滚并受理)
[Draining(IfIdle)] ──(越过不可回退点后收到新工作)──────────────► 返回 Error::ProviderStopping (客户端待端点释放后冷启动，有重试上限)

[Ready / IdleCountdown] ──(完全退出: Wait | Terminate)──► [Draining(Wait | Terminate)]
[Draining(Wait)] ──(拒绝新建 new/run；放行已有终端输入、读取、视图恢复及 Owner 附加至已有阻塞终端；限制新增长期订阅):
   ├─ 任意 Owner 取消(GUI / `loomterm service stop --cancel` / 托盘) ──► [Ready]
   ├─ 全部 PTY 回收 + 末行刷出 + SafeStore 原子落盘 + 释放 `.lock` ──► [Stopped]
   └─ 超时 / 存储故障 ──► [DrainFailed { surviving_ids, layout_saved, storage_err }] (保留现场，绝不伪报成功)
[Draining(Terminate)] ──(拒绝 new/run/新 attach；有序终止并回收全部 PTY 与落盘)──► [Stopped] | [DrainFailed]
```

- **等待态中途关窗与 Headless 接入**：Service 模式下进入 `Draining(Wait)` 后关闭 Desktop 窗口，Service 继续保持 `Draining(Wait)`，重开 Desktop 恢复停服进度与「取消等待 / 强制结束」；纯 CLI `Owner` 可通过 `service status`、`service stop --cancel` 取消等待，在业务 CLI 开启时也可 `attach` 至已有阻塞终端处理输入（业务 CLI 关闭时仍保留 Owner 查询与取消等待的管理入口）。Local 模式下等待依赖 Desktop 存活，再次强关须确认「立即结束」或「取消」。
- **`DrainFailed` 与 `StorageFault` 出口**：明确区分「仍在运行的幸存工作」「已结束但布局未落盘」与「存储不可用」；提供列举并处理幸存工作、重试落盘、恢复只读/受限服务、或经用户明确确认后退出四类出口，绝不因取消停服把已退出进程伪造为存活。
- **系统关机 / 注销结算**：
  - Windows：`loomterm-service.exe` 创建隐藏的普通顶层窗口（严禁使用 `HWND_MESSAGE`，因其不接收关机广播）监听 `WM_QUERYENDSESSION` / `WM_ENDSESSION`，配合 `SetProcessShutdownParameters` 在数秒预算内完成必要落盘。
  - Unix：响应 `SIGTERM` / `SIGHUP` 进入受控 `Draining`。
- **托盘进程归属**：托盘默认关闭；当用户显式开启 `service_ui.show_tray_icon` 且 Desktop 退出时，由本机活跃 Service 托管轻量托盘入口（无独立第二常驻守护进程），提供「重新打开 Desktop」「查看活跃工作」「完全退出」，并在 Service 真正进入 `Stopped` 后同步销毁图标。

### 4.3 安装形态 × 请求矩阵

| 已选环境 | `schema` / `help` | `service status` / `list`（只读探测） | 创建后台工作（`new --background`） |
| --- | --- | --- | --- |
| 安装版，Service 启用、未运行 | CLI 本地返回 | 报未运行 / 正常停服空集合，绝不建环境、绝不拉起 | 互斥初始化并冷启动同环境 Service，握手就绪 |
| 便携 ZIP（P2 延后），安装版运行中 | 随包 CLI 返回 | 仅报当前便携实例 | 建立便携实例，安装版列表不变 |
| Local，Desktop 在线 | CLI 本地返回 | 报 Service 关闭、Local 可用 | 在当前桌面宿主内创建；关窗需确认 |
| Local，用户已退出 | CLI 本地返回 | 报已关闭 | 返回 `ProviderUnavailable`，不弹窗、不私启 Service |
| Headless（仅 CLI + Service） | CLI 本地返回 | 报已安装、未运行 | 无 GUI 按需启动 Service |
| 仅 CLI，显式 `--host dev`（可选远控） | CLI 本地返回 | 查询该远端 Service | 在远端执行，不启动本地 Service |
| 仅 CLI，无可用执行端 | CLI 本地返回 | 报未安装或无目标 | 返回 `ProviderUnavailable`，不下载或建临时宿主 |

### 4.4 退出与重连决策矩阵

| 上次状态 | `new` | `list` | `attach t_01` |
| --- | --- | --- | --- |
| Local 正常关闭 | 拒绝（`ProviderUnavailable`），显式 `open` 才重开 | 报 Local 已关 | 原运行对象已结束（`NotFound` / `InstanceChanged`） |
| Local 异常退出，未核实 | 拒绝创建，保留恢复线索 | 报异常与未知（非空） | 不假装可续接，不切换 Service |
| 仅关闭 GUI，Service 仍在 | 在原实例新建 | 返回原工作列表 | 附加至同一 `t_01` |
| 已验证 Service 正常空闲退出 | 互斥冷启动同环境新实例 | 返回空集合并标未运行，不拉起 | 拒绝旧实例 ID（`InstanceChanged`），不拉起 |
| Service 握手超时，存活未知 | 不提交，返回 `StartUnknown` | 返回 `StartUnknown`，禁止伪装为空 | 返回 `StartUnknown`，不能认定已退出 |
| 原 Service 在线但协议不兼容 | 不提交、不替换，返回 `ProtocolMismatch` | 返回 `ProtocolMismatch` | 保留原工作，拒绝附加 |

---

## 05 · 环境身份、策略内核、SafeStore 与恢复

### 5.1 环境身份模型、路径规范化与副本初始化

路径、PID、进程名与别名均不可作为权威身份：

```rust
pub struct EnvIdentity {
    pub env_id: Uuid,               // 首次初始化写入 <data_root>/env.meta.json
    pub path_hash: [u8; 16],        // 规范化 data_root 的 SHA-256 前 16 字节（提示信号）
    pub volume_fingerprint: String, // 所在卷标识（Win Volume Serial / Unix st_dev，提示信号）
    pub last_known_path: PathBuf,   // 搬迁 vs 复制判定锚点
}

pub struct FileCommitHeader {
    pub schema_version: u32,
    pub env_id: Uuid,
    pub file_epoch: u64,            // 逐文件单调 +1
    pub write_nonce: Uuid,          // 每次成功落盘随机生成，防克隆分歧
}

pub struct InstanceIdentity {
    pub instance_id: Uuid,          // 单次 Provider 启动生成的 UUIDv7，重启必变
    pub host_id: Uuid,              // 本机持久化 Host UUID，不随主机名漂移
    pub mode: ProviderMode,         // Local | Service
}
```

- **路径规范化**：计算 `path_hash` 与比较路径前，Windows 使用 `GetFinalPathNameByHandleW`，Unix 使用 `realpath`，消除 junction、`subst`、8.3 短名、大小写与符号链接导致的双端点冲突。
- **端点命名与对端用户校验**：`endpoint = "loomterm-v1-" + hex(sha256(env_id || path_hash)[..12])`。只读探测若见 `<data_root>/env.meta.json` 不存在，直接回报未初始化且不创建文件。Windows 使用限定当前用户 SID 的 Named Pipe ACL；Linux 使用 `0700` 私有目录 UDS 并经 `SO_PEERCRED` 校验 UID/GID；macOS 使用 `0700` 私有目录 UDS 并经 `getpeereid()` 校验 UID/GID（进程 PID 另见 §10.2）。
- **单写者与 `SafeStore` 逐文件 CAS**：
  - 活跃 Provider 独占 `<data_root>/.lock`。
  - 数据拆分为独立文件：`env.meta.json`、`workspace.json`、`policy.toml`。
  - 硬围栏（仅作用于 `env.meta.json` 与 `workspace.json`）：写入前校验磁盘文件头的 `(env_id, file_epoch, write_nonce)` 与内存记录一致 → 同目录临时文件写入 → `fsync` → 原子重命名。失败或目录消失切入只读保护态 `StorageFault`，严禁切系统目录或重建空环境覆写旧数据。
  - 搬迁 vs 复制初始化原子性：`volume_fingerprint` 与 `path_hash` 降级为提示信号（绝不在系统模式下因磁盘克隆或 Linux `st_dev` 变化误报 `StorageFault`）。路径变化时：① 确认旧路径仍存在同 `env_id` 且确认是副本时，通过可恢复事务同步重发 `env.meta.json` 与 `workspace.json` 内的 `env_id` 并清空凭据，中断时拒绝以混合身份启动；② 若无法可靠区分搬迁与复制（如旧路径暂不可达），提示用户确认，绝不自动清空凭据或覆写原件。

### 5.2 统一策略内核（`<data_root>/policy.toml`）

```toml
schema_version = 1

[provider]
mode = "service"             # "service" | "local"（期望模式，在线实例停机后生效）
idle_exit_secs = 60

[access]
cli_workspace_api = true     # 业务级 CLI 查询/读屏/输入/Agent 协作（Desktop CLI 扩展控制此项）
# v0.1.0 不提供独立关闭本机 Owner Control Plane 的开关，防止 Headless + 无托盘 + 无 GUI 自锁

[service_ui]
show_tray_icon = false       # 默认严格 false；任何后台任务/异常/提醒均不得自动开启

[recovery]
restore_workspace_layout = true

[storage]
strategy = "system"          # v0.1.0 默认 "system"；"safe" / "portable" 枚举保留至 P2
```

- **单写、版本递增与离线编辑边界**：
  - 运行中修改：Desktop 设置页与本机 `Owner` CLI 经 Control Plane 修改，由当前 `.lock` 持有者核对文件版本/内容哈希后原子写入并递增 `policy_rev`；**仅当 `cli_workspace_api` 或授权策略变化时才递增 `auth_epoch`**。
  - 离线修改：无 Provider 运行时，本地受限管理入口获取 `<data_root>/.lock` 保证写入互斥（同用户直接编辑文件属于同用户信任边界，文件锁仅保证互斥而非管理鉴权）。
  - 外部手工编辑容错：
    - 在线：解析合法则热更新 `PolicyAuthSnapshot` 并递增 `policy_rev`（仅当授权字段变化时递增 `auth_epoch`，不触发 `StorageFault`）；语法错误或半写入时保留内存中上一份有效快照并发出 `PolicyReloadFailed` 告警，不覆盖用户残稿。
    - 冷启动遇到损坏/半写入 `policy.toml`：无可用内存快照时进入受限管理状态（默认关闭 `cli_workspace_api`，绝不放宽授权），向用户报告解析错误并允许修复，不覆写用户残稿，设置页准确展示实际生效值。
- **隔离覆盖**：支持 `LOOMTERM_ROOT`（或 `--data-root`）用于隔离开发、自动化验收与多环境并存。

### 5.3 三开关八组合矩阵

| Service 模式 | 布局恢复 (`restore_workspace_layout`) | 业务 CLI (`cli_workspace_api`) | 关闭 Desktop 窗口后 | 系统重启并打开后 |
| --- | --- | --- | --- | --- |
| 开 | 开 | 开 | 工作继续，业务 CLI 可查可控 | 恢复已保存布局（待启动），按需建新进程 |
| 开 | 开 | 关 | 工作继续，拒绝业务 CLI；Owner 仍可查/停服 | 同上，恢复布局 |
| 开 | 关 | 开 | 工作继续，同实例可重连 | 从新工作区开始，不自动恢复旧布局 |
| 开 | 关 | 关 | 工作继续，仅获准入口与 Owner 管理可用 | 从新工作区开始 |
| 关 (Local) | 开 | 开 | 确认后本地工作结束，端点关闭 | 恢复布局（旧进程已终止，需重新启动） |
| 关 (Local) | 开 | 关 | 确认后工作结束，业务 CLI 禁用 | 恢复布局 |
| 关 (Local) | 关 | 开 | 确认后工作结束，无运行实例 | 从新工作区开始 |
| 关 (Local) | 关 | 关 | 确认后工作结束，业务 CLI 禁用 | 从新工作区开始 |

### 5.4 四种连续性与后台结果寿命边界

1. **连接恢复（P0）**：原 `instance_id` 存活，沿用原 PTY / Grid / 逻辑图像 / Agent，重建可见订阅与租约。
2. **工作环境恢复（P1）**：实例重启或开机后读取 `workspace.json` 恢复 Tab、Split、启动参数与有效本机目录；待恢复 Pane 标记为待启动，显式打开后获新 `TerminalId`，绝不静默重放保存过的命令。
3. **后台结果寿命边界（v0.1.0 明确取舍）**：v0.1.0 的已退出任务尾部结果与请求去重记录仅在原实例内存中有界保留（受容量、TTL 与 60 秒空闲停服共同约束）。若最后一个任务结束后 Service 空闲退出，重开新实例无法找回已退出的旧结果——CLI 超时回执与帮助文档必须明示此边界，区分 `ResultExpired`（原实例在线但缓存过期）、`InstanceChanged`（原实例已换代）与 `ProviderUnavailable`/`StartUnknown`，绝不为了获取结果重新执行命令。将「任务持续运行」与「离线后可查完成摘要」拆开，首版不增加任务数据库。
4. **History 恢复与 Agent 任务恢复（P3）**：只读上下文与原生 Session Resume，绝不伪造已死进程存活。

---

## 06 · Workspace、Tab、Pane 与仓库组织

### 6.1 领域模型、解耦与精准版本作用域

逻辑层级为 `Workspace → 可选 Group → Tab → SplitLayout → Pane → TerminalView / Terminal`。

- **`Pane` 与 `TerminalView` 解耦**：`Pane` 仅保存内容引用 `ContentRef::Terminal(TerminalRef)`；`TerminalView` 仅为观察者的短暂呈现与局部交互态。`TerminalView` 仅持有 `TerminalViewSurface` + `TerminalControl` 能力切片，类型系统上不持有 PTY 所有权或 `kill`/`stop` 权限（INV-08）。后台 Terminal 可无 Pane 独立存活与被发现。
- **精准版本校验作用域**：
  - `layout_rev` 仅用于布局写操作（Tab / Pane / Split / Group 的增删移改）及依赖布局解析的动态目标（如解析 `@focused`）；
  - `policy_rev` 仅用于配置同步与编辑冲突，不使终端输入失效；
  - 已绑定稳定 `TerminalId` 的输入、Resize、读取与中断操作校验 `(expected_instance_id, auth_epoch, control_epoch)`，当 `auth_epoch` 变化时按原主体与目标重核权限，不因无关托盘/显示修改或无关终端撤权打断当前用户的正常按键；
  - 审批等待期间若 `@focused` 变化，原请求固定于申请时解析出的具体目标 ID，绝不漂移至新焦点。

### 6.2 Repository 自动分组（P0）与手动 Group 策略

- **三层仓库模型**：
  1. `LogicalRepository`：确定优先级——① `origin` remote（规范化并剥离凭据）→ ② 按名称字典序首个 remote → ③ 无 remote 时采用 `(host_id, canonical_git_common_dir)`。禁止仅凭目录名或同名 Fork 合并。
  2. `Clone`：执行端定位 `.git` common directory（优先进程内 `gix` 读取，必要时回退 `git rev-parse --git-common-dir`）。
  3. `Worktree`：执行端定位工作树顶层目录，保留路径、分支、变更与 CWD。
- **综合全 Pane 默认归组表（P0）**：

| Tab 内各 Pane 探测结果 | 默认归属组 | 行为与边界 |
| --- | --- | --- |
| 已核实全部无仓库 | 未关联仓库 | Files 不伪造仓库，Git 显示未关联 |
| 所有含仓 Pane 指向同一 `LogicalRepository`（允许多个 Clone/Worktree，且允许混有普通无仓 Pane） | 该逻辑仓库 | 切 Pane 刷新右侧 Files/Git 目标，Tab 不跳组 |
| 存在 2 个及以上不同 `LogicalRepository` | 混合仓库 | 切换焦点归属不动，Tab 仅出现一次 |
| 首次探测失败 / 权限不足 | 标为「未知」 | 不伪造为「未关联仓库」 |
| 已有结果后探测失败 / 断线 | 保留最近可信状态并标「过期」 | 不丢弃上次已知归属 |

- **探测工程约束**：在目标 Host Provider 侧异步执行，具备防抖、超时、并发上限、按目录缓存与可取消机制；结果返回时复核目标与请求版本，绝不阻塞 UI 或 L1–L4 锁。
- **手动 Group 边界**：`loom-core` 保留单归属 `Group` 模型与独立成员关系；Desktop 侧栏默认按自动 Repository 归组展示并暂隐藏手动管理 UI；CLI 开放最小 `loomterm group create/assign/list/delete` 支撑自动化测试。「按活动 Pane 分组」作为后续可选开关。

---

## 07 · Terminal Runtime、多视图、双连接协议与平台行为

### 7.1 单一权威 Grid 与多观察者独立视图

- 每个 Terminal 持有唯一的 PTY、VT Parser、Grid 与有效 PTY 尺寸。
- **严禁把滚动位置写入共享 `Term` Grid**：每个观察者拥有独立的 `ViewId`、阅读锚点（逻辑行锚点/偏移）与可见范围，多观察者（如 Desktop 视图 + CLI 观察者）回看历史互不干扰；当历史被淘汰或 Resize 重排导致锚点失效时，向该观察者发出明确失效提示。
- **尺寸权与呈现**：仅当前交互控制者可提交 PTY Resize；非控制者视图按 PTY 实际尺寸裁剪或留白显示，绝不发 Resize。平台尺寸变更失败或结果不明时保留最后确认尺寸或进入待同步态，重取有效尺寸后再发布一致画面。

### 7.2 双连接二进制协议、输入模式一致性与总预算

- **Local 短路径**：`LocalBackend` 在进程内递交只读 `Arc<ViewportSnapshot>` 与轻量行差量（零序列化、零 Base64、零 IPC 拷贝）。
- **Service 双连接协议（消除队头阻塞）**：
  - Control Connection（低延迟 RPC、输入、Resize、审批、生命周期、有序事件与输入模式变更通知，参考上限 256 KiB）；
  - Viewport/Media Connection（视口快照、行差量与原始二进制图像分片，参考上限 1 MiB，支持超大快照/元数据/图片分片重组）。CLI 仅连 Control。
  - 画面连接鉴权与重连：Viewport/Media 连接携带 Control 握手签发的一次性 `media_session_ticket` 并绑定至 `gui_lease_id`；控制租约失效时同步失效旧画面连接；仅画面连接断线时允许在有效授权下重建订阅，无需重启 Terminal。
  - **防双连接输入模式乱序**：R2 优先验证由掌握实时 `TermMode` 的权威端完成逻辑按键编码（Desktop 仅处理平台按键、快捷键与 IME 组合），从根本上规避客户端模式滞后与双向时序竞态；粘贴、鼠标坐标与选区等上下文敏感操作仍附带其所依据的视口版本，失配时明确处理。
  - 画面提交一致性与公平调度：所有增量绑定 `(instance_id, subscription_id, view_id, base_rev)`，只有完整校验后的快照才能替换旧画面；慢图片、慢 Watch、CLI Attach 重绘受总内存与带宽预算约束（覆盖全部视图、重组缓冲、隐藏快照与待消费结果），可合并丢弃过时画面，绝不无声丢弃控制结果或挤占输入/停止。
  - 交互式 `attach` 边界（P1）：采用服务端视口 → VT 重绘，首版明确支持基础文本、颜色、光标、宽字符、尺寸、退出键与断线重连，并在帮助中明确复杂图形/键盘协议/鼠标边界。区分纯观察（`--read-only`）、申请控制与 Owner 接管，纯观察绝不夺取用户输入权；默认接管前向用户明示影响。

### 7.3 必须守住的终端能力、预算与 Windows COM Handoff

- **沿用基线预算（按 R0/R2 实测调整）**：空闲约 2s 后分批压缩历史（保留视口及上方 1 屏，批次间可响应输入与停止）；可见文本快照 + 至多 4 份隐藏快照；图像投影每视口 128 Placement / 64 MiB 去重像素；可见动画 64 帧且 ≤32 MiB；Windows GUI 租约至多 1 个对端进程句柄。
- **VT 与桌面安全交互**：内部 VT 应答（DA1、尺寸、颜色 OSC 4/10/11/12/7501）与普通输入保持必要顺序，不继承任何 CLI 调用方的授权生命周期；主题切换不抹除应用 OSC 覆盖；OSC 52 剪贴板在实际系统操作前复核租约、焦点与有效期，无 GUI 时拒绝；OSC 99 有界排队，无关闭回调报 `untracked`；同步绘制（Sync Update）后立即退出保留末行可读。
- **Windows 默认终端（COM Handoff · P0）**：
  - 正式安装版常驻注册根目录 `loomterm-handoff.exe` 为 HKCU COM LocalServer。激活时读取生效策略并遵守「在线实例独占路由权」：若已有活跃实例则直接路由过去；无活跃实例时按生效模式启动 `loomterm-service.exe` 或 `loomterm-desktop.exe --handoff-launch`（Local 绝不暗启 Service）。切换运行模式无需改写 HKCU 注册表。
  - **交互式接管的用户可见结果**：Windows 默认终端请求经 Service 接管成功后，Service 负责激活已有或启动 Desktop 呈现该新终端（覆盖无桌面、窗口最小化、双进程均未启动与旧 GUI 租约回收中）；若 Desktop 启动失败，已接管工作仍保留在 Service 中可发现并提供恢复入口。普通 CLI 后台创建继续遵守无界面语义。
  - 仅正式安装环境允许修改 `HKCU\Console\%%Startup`；开发态与 `LOOMTERM_ROOT` 隔离环境严禁写入系统默认终端注册表。

---

## 08 · Desktop 原生界面、GPUI 0.3.0 视觉规范与 Agent 状态机

### 8.1 Winc 卡片框架、联动分层玻璃与 GPUI 0.3.0 绘制映射（v0.2.0 待实施 · 替代 R4 v0.1.0 视觉规范）

> `v0.1.0` 已交付的最小验收壳（`#363B58` 蓝紫实色块、常驻 `3×34px` 分隔柄、默认显示的 `32px` 底栏与主窗内设置弹层）由本节 `v0.2.0` 规范替代。下述涉及架构安全、协议并发与依赖闭包的不变量维持不变。

- **框架与联动分层玻璃**：
  - 保留用户可调背景不透明度滑块（`0.40–1.0`）、模糊开关与材质切换（`Acrylic` 实时毛玻璃 / `Mica` 云母壁纸染色 / `Mica Alt` 深层云母）；窗口圆角 `16px`（最大化 `4px`），外距 `6px`（`WindowDecorations::Client` + `client_inset` + `ResizeBorder`）。
  - 采用**联动分层玻璃公式**：`opacity ≥ 0.995` 时切为 `WindowBackgroundAppearance::Opaque` 实色 Winc 卡片；`opacity < 0.995` 时按 `backdrop` 与 `blur` 设置系统背景材质，三层表面保持递进不透明度：`bg_window`（最透）→ `bg_rail`（中等，左右侧栏与独立设置窗）→ `bg_terminal`（略实并带 `1px` 细描边保证文字对比度）。
- **顶栏、侧栏、底栏与分隔条降噪**：
  - 顶部统一控制层高 `44px`（`WindowControlArea::Drag` 仅绑定空白区，工具与窗口控制按钮统一 `32×32px`，左上不随侧栏平移，不堆应用 Logo 与名称）：左侧放置「侧栏开关」；右侧放置按需显隐的「安全盾牌」「文件」「Git」「独立设置窗齿轮」与平台窗口控件。
  - **安全与服务管理入口**：无信任且无待审批（`trusts == 0 && pending == 0`）时顶栏安全盾牌隐藏，有信任或待审批时显示并展开徽章与文字提示；无待办时仍可在「设置 → 运行与安全」中管理停服等待（`StopWait / CancelWait / StopTerminate`）及人工夺回锁（`HandBack`）。
  - **左侧导航栏**（默认 `266px`，范围 `204–360px` 且 ≤ 可用宽 `42%`）：移除重复的顶部 `+ 新建终端` 大横条；改为**单行紧凑常驻筛选栏**（左侧 `全部` / `待处理 (N)` 胶囊 + 右侧 `状态 ⌄` 下拉覆盖阻塞/错误/未读完成）；Tab 行 hover 显示关闭按钮 `×` 并支持右键菜单（向右/向下分屏、分离到后台、关闭标签页）。
  - **分隔拖动带**（宽 `7px`）：默认完全透明，仅在 hover 或拖动时淡入居中 `3×36px` 细胶囊提示条。
  - **底部状态栏**（高 `26px`）：**默认隐藏**以保留最大终端高度，开关置于独立设置窗口与快捷键中；关闭状态下，窗口或窗格尺寸变化后 `1.2s` 内在右下角轻浮显 `cols × rows` 提示胶囊。
- **Pane 标题栏四档模式**：
  - 中央工作区 Split Pane 圆角 `11px`、`1px` 细边（聚焦切换叠加 `160ms` 非交互 `2px` 内描边，透明度 `0.86 → 0`）。
  - 提供 `PaneHeaderMode::{Auto, Always, FloatingPill, Off}`（默认 `Auto`）：单 Pane 与分屏均不再占横向顶栏，改用透明无模糊的右上角迷你悬浮胶囊（`Auto` 在多窗格近距离悬停时显出，`Always` 常显，`Off` 关闭），所有操作同步在终端右键菜单提供。
- **独立辅助设置窗口与关于页（`SettingsWindow`）**：
  - 从主窗内居中弹层升级为**独立辅助窗口**（约 `860 × 620`，单实例防重复、采用同源客户端装饰与联动分层玻璃），与主终端实时同步 `Preferences`、`DesktopState`、`Updates` 与 `Dispatch`，便于并排调节材质、不透明度、主题与字号。
  - 左侧 6 栏导航：`外观与材质` / `终端与 Shell` / `布局与交互` / `快捷键`（`v0.2.0` 为只读速查表）/ `运行与安全` / `关于与更新`。
  - 「关于与更新」严格遵循 Winc 卡片布局：顶部居中圆角卡片（动态主题 SVG 图标 + `Loomterm` + 版本与架构）、下方「更新」卡片（「自动检查更新」开关与说明 + 「软件更新」状态行 + 「检查更新 / 安装更新」按钮）、底部保留 Loomterm 样式「链接」区块。
- **响应式断点与更新后的 Esc 消费栈**：
  - 断点维持：窗口 `≤875px` 右栏转覆盖层；`≤620px` 左栏转覆盖层且与右栏互斥；侧栏 `≤259px`（单行 `≤305px`）隐藏状态文字；工作区 `≤539px` 自动纵向分屏。
  - **Esc 消费栈**（自顶向下，每次仅消费一层；设置已为独立窗口，不再占主窗栈）：`跨终端审批弹窗（模态） → 确认对话框 → 安全面板 → 终端查找栏 → Pane 放大 → 右侧只读面板 → 窄屏左栏覆盖层`。弹层/查找栏获焦期间严禁向 Shell 漏键；关闭后恢复有效焦点。
- **终端画布、日常交互、Shell 与目录策略**：
  - **画布排版**：增加舒适内边距（左右 `12px`、上下 `10px`），扣减后按 `cell_w × cell_h` 取整计算 `(cols, rows)`；支持可配置字体族、字号、行高、`Bar / Block / Underline` 三种光标形态，以及粗体/斜体/下划线/淡化/删除线样式。
  - **鼠标与剪贴板**：左键拖选、双击选词、三击选行、`Ctrl+Hover` 下划线与 `Ctrl+Click` 打开链接；默认右键弹出上下文菜单，默认启用智能 `Ctrl+C`（有选区复制、无选区发中断）并保留 `Ctrl+Shift+C/V` 与 `Ctrl/Shift+Insert`；设置提供「选中即复制」与「右键直接复制/粘贴」开关。
  - **搜索与滚动条**：`Ctrl+Shift+F`（macOS `Cmd+F`）打开活动 Pane 右上角悬浮搜索栏（无焦点丢失与点击穿透），支持全历史匹配计数、上下跳转、大小写切换与 `Esc` 归还焦点；右侧绘制自动淡入可视细滚动条，支持点击轨道与拖动滑块精确滚动（`ScrollAbsolute`）。
  - **起始目录与 Shell 选择**：移除桌面进程 `std::env::current_dir()` 硬编码；新建 Tab 默认进用户家目录（设置可切换为继承当前目录或固定目录），分屏默认继承当前 Pane 有效本地目录；顶栏 `+ ⌄` 列出自动探测的 Shell（Windows：`pwsh`、`powershell`、`cmd`、`Git Bash`、过滤 `docker-desktop` 后的 WSL；Unix：登录 Shell 与常见 zsh/bash/fish）。
  - **v0.2.0 范围边界**：「自定义背景图」与「可视化快捷键改键编辑器」延后至 `v0.2.x`。
- **默认中性语义色板与 14+ 主题联动（`crates/loom-ui`）**：
  - 开箱默认采用克制中性 `Loom Neutral Light / Dark`（跟随系统明/暗切换），移除旧 `#363B58` 蓝紫选中块；设置内接入仓库现有 12 套 Ghostty 配色与 `Ely Dark / Light`（共 14 套内置 + 2 套默认中性），并通过 `ely_gpui_component::theme::Theme` 同步外壳玻璃色板。

```rust
pub struct ThemeTokens {
    pub bg_window: u32,       // Light #E8ECF2 | Dark #141518
    pub bg_surface: u32,      // Light #F6F7FA | Dark #1B1C20
    pub bg_terminal: u32,     // Light #FCFDFF | Dark #16171B
    pub border_subtle: u32,   // Light #DDE1E8 | Dark #2A2C33
    pub border_active: u32,   // Light #B7C4DC | Dark #444A58
    pub text_primary: u32,    // Light #1F232C | Dark #E6E7EB
    pub text_secondary: u32,  // Light #646B7A | Dark #9499A6
    pub accent_primary: u32,  // Light #3B6FD4 | Dark #6E9BF2
    pub accent_selected: u32, // Light #E3ECFB | Dark #252E40
    pub state_working: u32,   // Light #146995 | Dark #60A5FA
    pub state_blocked: u32,   // Light #A4590C | Dark #E9B872
    pub state_done: u32,      // Light #167856 | Dark #34D399
    pub state_error: u32,     // Light #B33753 | Dark #F0808A
}
```

- **安全与轻量协议边界**：
  - 平台 OS FFI（Win11 Mica 检测、Win11 窗口圆角与边框、Shell 探测与家目录）统一收敛于 `crates/loom-platform::{backdrop, shells}`，保持 `crates/loom-ui` 与 `apps/loomterm-desktop` `#![forbid(unsafe_code)]` 且不破坏 `INV-01` 无头依赖闭包。
  - 仅做向后兼容的最小扩展（均带 `#[serde(default)]`）：`ViewportSnapshot` 增加 `history_size`、`cursor_shape`；`Style` 增加 `flags`（粗/斜/下划线/淡化/删除线）；`loom-protocol` 增加 `Action::ScrollAbsolute` 与 `Action::Search`；`loom-provider` 默认回滚历史 `HISTORY` 提升至 `10_000` 行，单帧投影与媒体内存预算不变。
- **统一圆角、字号与浮层规范（v0.2.1）**：
  - 三级圆角：`12px`（主面板与卡片）、`8px`（浮层、菜单、按钮、选中项）、`6px`（小徽章与内嵌标签）；三级字号：`11 / 12 / 13px`。
  - **高密度不透底浮层**：由于 GPUI `0.3.0` 无元素级 `backdrop_filter`，所有下拉菜单、右键菜单、查找栏、审批框、安全面板、确认框与缩放浮层统一使用 `97%`（深）/ `98%`（浅）高密度实底 + 细描边 + 深阴影（`opacity = 100%` 时完全实色）。
  - **选中态（Tab 与设置左导航）**：统一采用微立体「悬浮小卡片」（柔和亮底 + 高光细描边 + 轻阴影）。
- **可中断动效**
  - 优先复用 `ely-gpui-component` 的 `SegmentedControl`（滑动选中底块）、`motion` 缓动与状态驱动过渡，覆盖侧栏/右栏可中断开合、底部状态栏显隐（`420ms`）、浮层微缩放淡入、模态进退场、按钮按压反馈及 Agent 状态切换动画；**设置页切换取消动画**，**终端网格字符输出保持零动画零掉帧**。
  - 主窗可见且主窗或独立设置窗激活时，侧栏状态与底栏可播放动画。窗口均失焦、表面不可见或开启减少动效时停止动画。设置窗激活不授予终端焦点。
- **Agent 状态样式（5 款可选，无右侧胶囊）与亮色校色**：
  - 移除旧 `28×28` 左侧大图标与右侧状态胶囊；保留简洁时间（`Blocked` / `Error` 及边轨模式 `Done` 随状态变色），支持在设置中开关紧凑分支标签。
  - 提供 5 款可选且均带状态间切换过渡动画的样式：**`Glyphs` / 几何微标（默认，`18px` 粗圆角线描：旋转 C 弧 / 入圆箭头轻推 / 光晕对勾 / 虚线环粗叉 / 8 段虚线空闲环）**、**`Lattice` / 凝点（3×3，`12px`）**、**`Matrix` / 阵幕（5×5，`16px` 锐利 `?` / `✓` / `✕`）**、**`PulseBars` / 律动（初版 3 柱动态均衡器）**、**`StatusRail` / 边轨（`3px` 左侧流动光轨）**。
  - 亮色高对比校色拉开红/橙黄区分度：`state_working = 0x1D4ED8`、`state_blocked = 0xD97706`、`state_error = 0xDC2626`、`state_done = 0x059669`、`text_secondary = 0x64748B`。
- **动效时长**　按压 100ms，浮层 180ms，侧栏 220ms，分段控件 240ms。底栏在 420ms 内平滑加速再减速，动画结束后同步终端尺寸。
- **Agent 状态与计时**　状态图标退出 140ms，进入 300ms，图标内部描边独立计时。同一状态的连续发布保留动画进度。边轨与预览共用 3 个逻辑像素的宽度，工作中的亮段连续往返。按服务端单调时间和本地采样间隔计算已过时间，显示秒时每秒更新，数字变化时交叉淡化 180ms。
- **焦点与提醒**　同一会话的旧发布回执不消费新结果，也不触发权限错误。保留租约、焦点序号和目标验证。服务就绪时，忙碌、等待超时、目标消失和控制权变化显示 2.8 秒轻提示。其他错误以可关闭的浮层显示，保存失败可重试。停止服务的确认操作独立保留。
- **范围滑块**　斜纹区沿轨道左端圆角收口。按住滑块后，指针在窗口内偏离轨道仍按水平位置调节，分步取值并限制在可用范围内。
- **v0.2.2 实机精修与交互统一**：
  - **Arke 比例标题栏与窗口控制**：主窗与设置窗统一 `44px` 顶栏、左右 `8px` 留白；工具按钮与窗口控制按钮统一 `32×32px`（圆角 `8px`、间距 `2px`），工具与窗口控制间加 `1px × 16px` 竖线；关闭按钮柔红悬停；最大化保留贴顶/贴角隐形热区（费茨定律）及 Win11 Snap Layouts。
  - **Mantine `Domain` 滑块与图底层级修正**：`sync_ely_theme` 加深 `sunken` 并抬升 `surface`，修复 `SegmentedControl` 与 `Slider` 的图底反转；`背景不透明度` 采用 `0%–100%` 全量程轨道 + `0%–40%` 斜纹禁用区 + `40% 最低` 边界刻度与触底提示；字号与行高两端标注 `min / max`；滑块统一 `168px` 轨宽、亮色圆钮与中性读数。
  - **无顶栏 3 层吸顶文件 / Git 树**：移除面板顶部标题/说明行、`↑ / ↻ / ×` 按钮组与右侧复制按钮；采用多级展开树（按路径缓存 `FilesList`，Git 变更构建虚拟树）、**最大 3 层吸顶父级**（超出收束为 `… /` 省略行）、按需引导线（悬停子树点亮全部竖线）、`240ms` 平滑展开收起、13 类 `ely-gpui-component` 语义文件图标；需要路径时直接拖拽行到终端自动插入转义路径，或右键菜单（复制绝对/相对路径、在终端中打开目录、刷新、折叠全部）。
  - **主题深/浅分组与优雅中文化**：材质显示 `亚克力 / 云母 / 云母 Alt`；「材质与外观 / 背景材质」消除重复标题；16 套预设分深/浅两组、3 列自适应多色微缩终端卡（零截断）、仅当前生效项亮蓝框 + `当前` 角标（对面默认项虚线 + `浅色/深色默认`）；中文名保留 `Loom`（`Loom 中性深/浅`），其余采用「中文（English）」。
  - **固定目录与右键统一**：`固定目录` 复用 `ely_gpui_component::forms::PathInput`（可编辑路径 + 原生系统目录选择器）；默认 Shell 在空配置时高亮首个系统默认项；终端画布、侧栏标签与文件/Git 树右键菜单统一为 `97%` 高密度不透底 + 图标 + 右对齐快捷键 + 危险项柔红悬停。
- **v0.2.4 架构与体验重写（审查修复 + 9 项桌面实测修正）**：
  - **目标快照与安全防误操作**：右键终端菜单绑定弹出瞬间快照（`tab_id / pane_id / target / layout_rev / running / title / cwd`），操作前核对当前窗格匹配；文件树操作改为「在新终端中打开」（结构化 `Action::New { cwd }`，绝不向现有终端注入 `cd\r`）；拖拽路径拒绝控制字符/换行并回退剪贴板；所有弹出菜单统一通过 `popup_open()` 拦截终端键盘输入；选区校验 `revision / dims` 且 `Ctrl+Click` 仅打开显式 `http://`/`https://` URL；设置 → 运行与安全补齐 `StopWait / CancelWait / StopTerminate` 与人工 `HandBack` 入口（顶栏 `0/0` 安全盾牌仍保持隐藏）。
  - **终端语义与滚动条**：搜索栏绑定开启时的目标终端并接入 Ely `TextInput`（支持中文 IME、粘贴与 `2048+` 上限显示，通过 `cx.intercept_keystrokes` 在动作绑定前拦截聚焦态 `Enter`/`Shift+Enter` 上下跳转）；Git 模式使用 `page["root"]` 作为仓库根并展示根文件夹行（`▾ 📁 Loomterm`），目录并发展开使用串行队列不丢请求，空目录/无变更仍保留右键菜单；默认/主 Shell 传空 `argv` 以保留 Shell Integration，分屏右键继承被点窗格 CWD，自定义目录无效时行内提示；滚动条对齐 **`ELYTerminal#130`**（`2px` 贴边静止 → `6px` 悬停/拖拽，无回滚或单行尾部时自动隐藏，拖拽基于 GPUI 全局 `on_drag` / `on_drag_move` 偏离 X 轴仍持续生效），`↑ N` 改为底部可点击「回到底部」胶囊。
  - **视觉、动效与 Win11 外框**：关闭按钮悬停采用 Win11 标准 `#C42B1C` 红底 + `#FFFFFF` 纯白 `×`；侧栏移除 `已过期 ·` 前缀，将 `×` 移入正常 flex 尾部槽位避免长标题/路径穿透到按钮下方，仓库分组内部同样按 `Sort By` 排序；底部状态栏显隐增加 `220ms` `AnimatedToggle` 动画；终端光标回归**原生利落闪烁**（输入时常亮、静止 `530ms` 亮灭、失焦空心框、粘贴态目标限定琥珀提示，失焦/不可见/减少动效/无光标时零动画帧）；窗格悬浮胶囊采用高对比磨砂表面（`bg_popover` + `border_strong` + `shadow_md`，保留缩小后的右上角热区），并与搜索栏通过 `180ms` 可中断 `find_morph` 交叉淡入淡出过渡；设置窗口**取消换页动画**并将字号/行高控件切换为 `ely_gpui_component::forms::UnitInput`（`px / ×`）；`loom-platform::backdrop` 在 Win11 上调用 `DwmSetWindowAttribute(DWMWA_BORDER_COLOR = DWMWA_COLOR_NONE, DWMWA_WINDOW_CORNER_PREFERENCE = DWMWCP_ROUND)` 并移除外层冗余描边，消除极淡直角框线（保持原生抗锯齿 `8px` 外圆角与 `12px` 内卡片）。
  - **口径对账**：顶栏高度以 `44px`（`32×32px` 按钮）为准，浮层底色以 `97%` 高密度实底为准，快捷键字号范围统一对齐 `10–22px`，所有上下文菜单按视口尺寸 `clamp_popup_pos` 限幅防溢出，侧栏第 5 字段开关（`AgentStatus`）已接线生效。
- **v0.2.6–v0.2.10 实机精修与交互稳定化**：
  - **侧栏 Cascade 筛选菜单与动态锚定**：漏斗按钮正下方左对齐展开 3 行 Cascade 级联菜单（显示当前选中摘要、悬停/点击双触发、越界自动左翻、gap 桥接与镜像三角安全区）；`+ | ⌄` Shell 下拉框动态锚定分体按钮正下方。
  - **分屏稳定性、Worker 重试与瞬态回收**：分屏展开动画引入 `PendingSplit` + `known_panes` 快照与基于左右最深叶子的稳定 `SplitKey`（避免重放既有分屏与关窗格错位继承）；拖拽与分屏/缩放/状态栏动画期间暂缓 PTY `Resize`，结束帧一次性同步；Desktop `Worker` 对 `Busy`/`WaitTimeout` 保留 `pending_resize` 以 `25ms` 重试，并将关闭/回收窗格的瞬态 `ControlRevoked`/`NotFound` 转为 `refresh/reconcile` 而不滞留虚假红条；底部状态栏对齐 `RAIL_MS (220ms)` + `ease_out_cubic` 并移除顶部细横线。
  - **全局拖拽与窗口控制**：`.on_scroll` 仅累加缓冲并在 `prepaint` 请求帧（消除 Win32 FFI panic 与首帧双倍步进）；`NumberUnitInput` 与终端滚动条均切换为 GPUI 全局 `on_drag` + `on_drag_move`（脱离 X/Y 轴范围仍持续生效）；主/设置窗口移除 `WindowControlArea::Close` 消除 DWM 原生黄色「关闭」提示，并恢复三键统一 Ely 磨砂 Tooltip（保留 `Min`/`Max` Snap Layouts）。
  - **「运行与安全」重构与按钮语义**：重组为「运行状态（只读）」「运行模式与策略（`SegmentedControl [本地 | 服务]` + 页内内联确认条）」「控制权与服务停止」3 张卡片；明确语义——蓝色仅用于选中态/开关 ON/焦点环/唯一主操作，`检查更新`/`交还控制权`/`等待结束并停止` 等为中性次要按钮，破坏性操作为红色。
  - **Agent 图标描边动画与「文件」面板提速**：按标签记录状态切换时刻，为 `Glyphs`/`Lattice`/`Matrix`/`PulseBars`/`StatusRail`（`3px`）补齐描边绘制、点阵弹出与柱条升起动画，并在设置页提供可重放实时预览条；`probes.rs` 跳过交互式 `FilesList`/`GitStatus` 的 `85ms` 防抖，`disk.rs` 在 `path == root` 时复用 `canonicalize`，同 `cwd` 切 pane 保留当前树零刷新，新增 8 目录 LRU 缓存与静默刷新，非 Git 仓库明确显示「不是 Git 仓库」。
- **v0.2.11 交互语义与配置补齐**：
  - **终端拖拽选区生命周期**：`prepaint` 阶段通过 `selection_alive_for()` 在左键拖拽进行中保留初始 `anchor == head` 选区（仅在几何尺寸、滚动偏移或选中行内容变化时失效），修复第 0 帧即清空拖拽态导致无法拖选文字的问题。
  - **回到底部提示胶囊颜色语义**：右下角滚动偏移提示（`↓ {offset}`）属中性导航控件，不使用 `state_blocked` 黄色警告色，改用 `popover_surface` + `border_strong` + `text_secondary`（悬停提亮至 `text_primary`）。
  - **几何徽标（`Glyphs`）入场提速**：保留切换样式时的描边绘制动画，将 `Working`/`Done`/`Error` 入场总时长由 `420–450ms` 收敛至 `180–220ms`，并从 `ring >= 0.25` 可见起笔，避免空白延迟感。
  - **选择文件夹新建会话**：侧栏 `+ | ⌄` 下拉框底部增加分隔线与「选择文件夹新建会话…」，参考 ELYTerminal 调用 `cx.prompt_for_paths` 并以默认 Shell 在所选目录新建标签页（含防重入保护）。
  - **回滚行数配置（`0–100,000`）**：保持默认 `10,000` 行以控制内存，在「终端与 Shell」新增 `number_unit_input` 控件；偏好保存在 `desktop.json`，经 Owner-only `Action::SetScrollback { lines }` 实时下发并更新活跃终端与新建终端缓冲。
  - **运行状态与终端控制权拆卡**：将服务停止入口并入第 1 张「运行状态」卡片（仅服务模式显示）；第 3 张改为独立的常驻「终端控制权」卡片，展示各终端的用户/Agent 图标及状态标签，点击「交还」后原位切为「接管」而不消失。已交还或由 Agent/CLI 持有的窗格顶部显示内联控制条，提供中性「接管」（`Command::TakeControl`）与红色「终止」（按 `origin_terminal_id` 精确匹配 `trust.id` 执行 `Action::AccessRevoke`，保留进程）。
- **v0.2.12 状态机、美学与交互精修**：
  - **搜索框失焦与重新聚焦**：终端输入受理与快捷键拦截仅在搜索输入框实际聚焦（`find_input_focused`）时生效；点击窗格使搜索框失焦后终端立刻恢复聚焦与可输入态（保留高亮），再按 `Ctrl+Shift+F`（macOS `Cmd+F`）重新聚焦搜索输入框。
  - **`Glyphs` 动画恢复与侧栏即时重绘**：`Glyphs` 描边绘制恢复为 `420–450ms` 完整节奏，精简短弧采样步数；设置页切换状态指示样式时立即调用 `cx.refresh_windows()` 强制非聚焦主窗口同步重绘左侧边栏。
  - **四态控制权状态机**：「终端控制权」卡片按真实后端字段区分 `LocalOnly`（仅本地，无外部授权/审批/非 Shell Agent 会话，按钮置灰不可点）、`UserLocked`（用户接管中，提供「移交控制权」）、`Agent`（Agent 控制中，提供「接管」）、`WaitingForAgent`（等待 Agent 接入，提供「接管」）。
  - **底部居中悬浮控制胶囊与彩虹描边**：移除窗格顶部直角横条，改为底部居中圆角毛玻璃悬浮胶囊（不挡首行、零直角）；仅在 `Agent` 控制态叠绘贴合 `12px` 圆角的低饱和度 `2px` 流动彩虹描边（`canvas` 沿圆角周长分段绘制，保留亚克力/云母透明底，受 `reduced_motion` 与失焦门控）。
  - **跨屏拖选自动滚屏（对齐 ELYTerminal）**：注册窗口级左键拖拽移动/松开监听，拖出网格上下边缘时按 ELYTerminal `overflow` 公式以 `40ms` 间隔滚动（单 tick 限幅一屏高度），选区采用 `from_bottom` 绝对行坐标配合 `BTreeMap` 行缓存（上限 `10,000` 行）实现跨屏高亮与复制。
- **只读 Files / Git 面板（P0 边界）**：目录浏览（自主导航不被 Shell CWD 抢走）+ 仓库分支与 `git status` 列表 + 复制路径/定位；所有查询带超时、并发上限与取消机制，完成时复核目标，绝不因终端输出中的远端/网络路径触发未授权外部访问。
- **终端鼠标与本地选区**：可控视图优先按应用请求上报鼠标，未请求鼠标且启用备用屏滚动时滚轮发送方向键。客户端只传视口版本与结构化事件，Runtime 在单写入者提交前核对实时模式与网格，丢弃过期事件。Windows 鼠标报告按刻度计数。Shift 或只读视图使用本地滚动与选择。选中即复制默认关闭，开启后拖选、双击选词、三击选行仅在手势结束且选区有效、文本非空时复制一次。

### 8.2 Agent 四级信号管线与防迟到乱序仲裁

1. **L1（Authoritative）**：`loomterm agent emit --state <fact> [--task-id <id>] [--seq <n>] --reason <str>`（随包提供 Claude Code / Codex Hook 模板；关闭 `cli_workspace_api` 时一并受控，此时 L2/L3 终端内带协议仍照常工作）。
2. **L2（High）**：终端内嵌 `OSC 7502;state=...;task=...;seq=...;reason=... ST`，由 `loom-runtime` 同序提取。无直接上报时，按终端接收 ELY 的汇总状态（OSC 7501、OSC 9;4 和已接入的 herdr 记录）。汇总仅在状态变化时发布，不携带任务身份。清除后回到 Idle，同会话的 Hook 或 OSC 7502 一旦接管，汇总不再覆盖。未上报的程序不会因启动而被标为 Working。
3. **L3（High）**：Shell Integration（OSC 133）界定普通命令 `cmd_id` 起止与退出码，严格区分 Shell 与 Agent 状态。
4. **L4（Low / P2 可选验证）**：仅无 L1/L2 时的有限启发式识别，低置信回落 `Unknown`，绝不猜测 `Done`。

- **防同来源迟到与跨来源仲裁**：
  - 区分 `session_id`（Agent 会话）、`task_id`（单次任务代次）、`source_seq`（来源内单调序号）与 `published_epoch`（Provider 对外发布版本）。
  - 同来源迟到的旧 `task_id` 或低 `source_seq` 事件必须被忽略，不得覆写新任务；无法证明归属关系时保留不确定性，不覆盖已确认的新任务。
  - 会话一旦绑定 L1 来源，忽略 L2/L4 覆写；会话终止时释放来源绑定。
  - OSC 133 命令结束或前台进程退出等兜底退出信号，只可结束相匹配的 `task_id` / 会话。

### 8.3 Agent 三层正交状态机、状态筛选与可信焦点上报

```rust
pub struct AgentStateRecord {
    pub terminal_id: TerminalId,
    pub session_id: AgentSessionId,
    pub task_id: Option<String>,     // 防止任务 A 迟到事件覆盖任务 B
    pub source_seq: Option<u64>,     // 来源内单调序
    pub fact: AgentFact,             // Working | Blocked | Error | Done | Idle | Unknown
    pub reason: Option<String>,
    pub source: StateSource,         // L1Emit | L2Osc | L3Shell | L4Heuristic
    pub confidence: Confidence,
    pub published_epoch: u64,        // Provider 对外发布的单调版本号
    pub updated_at: Timestamp,
    pub unread_epoch: Option<u64>,   // == Some(published_epoch) 时表示当前事实未读
}

pub struct FocusReport {
    pub gui_lease_id: GuiLeaseId,    // 绑定有效 GUI 租约，旧租约/失联后自动作废
    pub window_id: WindowId,
    pub tab_id: Option<TabId>,
    pub pane_id: Option<PaneId>,
    pub window_focused: bool,
    pub modal_occluded: bool,        // 审批框/设置等模态遮挡时为 true，禁止自动消费
    pub surface_ready: bool,         // 视图尚未恢复完成时为 false，禁止自动消费
    pub focus_epoch: u64,
}
```

- **归属、后台未读保留与精确版本消费**：
  - Agent 事实与未读版本由 Provider 按 `(TerminalId, AgentSessionId)` 维护，Pane 仅负责呈现与提交阅读动作。后台任务无 Pane 时仍可发现，挂载到 Pane 时保留未读。
  - **普通 CLI 读取与查询绝不清除未读**；仅显式 `mark-read` 或可信 `FocusReport` 消费未读，且阅读确认严格绑定到 **`(TerminalId, AgentSessionId, published_epoch)`**（由 Provider 依据有效视图绑定解析），防止 Pane 换绑后的旧焦点报告或迟到确认清掉用户尚未看见的新结果；多视图呈现同一工作时，阅读其一仅消费该工作对应的版本，同 Tab 其他 Pane 的不同工作互不影响。
- **五类筛选集合**：① 全部；② 待处理（Attention）= `Blocked ∪ 未读 Error ∪ 未读 Done`（不含已读 Error）；③ 等我回应 = `Blocked`；④ 执行失败 = `Error`（含未读与已读）；⑤ 未读完成 = `未读 Done`。
- **单 Tab 唯一代表选择**：先按当前筛选过滤候选，再按降序优先级选择：`Blocked（原代表仍 Blocked 保持稳定不跳；解除后取等待最久者）` → `未读 Error（最新）` → `未读 Done（最新）` → `Working（优先离开前聚焦者）` → `已读 Error` → `Idle / Unknown`。
- **三条硬边缘迁移规则**：
  1. 新任务清除旧未读：同一会话处于 `未读 Done` 或 `未读 Error` 时，收到新任务/更高 `source_seq` 的 `Working`，自动清除旧未读点并切为 `Working`。
  2. `Blocked` 免疫空闲过期 + 匹配兜底退出：L1/L2 可信 `Blocked` 绝不因长时间无输出衰减为 `Unknown`；仅在显式解除、匹配的命令/前台进程退出、终端退出或实例换代时退出。
  3. 可信焦点即时消费：`Done` 或 `Error` 到达 Provider 时，仅当最新有效 `FocusReport`（租约存活、未失联、未换代）同时满足 `window_focused && !modal_occluded && surface_ready` 且有效视图绑定匹配目标 `(TerminalId, AgentSessionId)` 时当场消费，不亮未读点。桌面对新发布的 `Blocked` 和 `Error` 各提醒一次，即使目标在前台也提醒。`Done` 仅在未读时提醒。

侧栏使用 AgentList 的 `now_ms` 与同一 Provider 时钟的 `updated_at` 计算经过时间。仅当 ELY 汇总为 Working 时，Codex 的 Action Required 标题可将其暂时显示为 Blocked。标题闪动不重复发布，标记消失时恢复当前汇总。直接上报仍优先。
- **身份融合状态图标视觉**：v0.1.0 原生仅实现身份融合形态（`28×28px` 身份底、圆角 `9px` / Working 切圆形、`17px` 图形、右下偏移 `-4/-3px` 的 `15×15px` 角标内 `13px` 图标、外扩 `2px` `1150ms` 工作环、左侧独立 `5×5px` 未读点、`160ms/3px` 状态替换）+ 减少动效静态态（不单靠颜色区分）。

---

## 09 · 独立 CLI、部分成功处理与错误契约

### 9.1 入口、路径发现与环境解析

- 正式命令 `loomterm`（可选短名 `ltm`，绝不覆盖用户既有别名）。Windows 仅将 `<install_root>\bin\` 加入用户级 PATH；`bin\loomterm.exe` 按相对路径 `..\loomterm-service.exe` / `..\loomterm-desktop.exe` 定位宿主。
- 环境解析顺序：`显式 --env / --data-root` → `调用上下文 (LOOMTERM_CONTEXT_ID)` → `CLI 所属安装环境` → `已配置默认` → `唯一可信候选`。显式指定目标失效、歧义或无权时立即失败，禁止回退其他环境。

### 9.2 四层命令、部分成功语义与六种关闭意图

1. **高频 Terminal（默认资源，可省略 `terminal`）**：`new`、`list`、`inspect`、`read`、`send`（默认不按回车，`--enter` 显式提交）、`key`、`run <target> <cmd | --stdin>`、`attach [--read-only]`、`detach`、`interrupt`、`close [--terminate]`、`kill`。
2. **通用能力**：`wait`、`watch`（JSONL 增量流 + 游标）、目标选择（稳定 ID、`--host`、`@current`、`@focused`、`@parent`、`@children`）、拥有方过滤分页、`--json`。
3. **资源管理**：`tab`、`pane`、`group`（最小 `create/assign/list/delete`）、`agent`、`access`（含 `approve / deny / revoke / status / handback`）、`host`、`env`、`service`（含 `status / stop --if-idle / stop --cancel`）、`extension`。
4. **CLI 自身（离线免连接）**：`help`、`version`、`schema`、`skill`（`terminal / agent / workspace / remote / access`）。

- **新建工作与布局落盘的部分成功契约**：进程启动、布局持久化、RPC 回执为三个独立事实。启动前先登记请求与去重键并检查可预见的存储故障；一旦进程启动成功，立即纳入 Provider 追踪。若随后 `workspace.json` 保存失败，保留可发现的运行中对象，返回 `{ terminal_id, layout_saved: false, storage_err }`，严禁把已启动的工作报成可无条件重跑的普通失败。
- **执行载体**：
  - 新建独立 PTY（首选 `new -- <cmd>`）：独立追踪；支持 `--background`、`--wait --timeout`；超时返回 `WaitTimeout` 并保留 `TerminalId`，续等同一 ID 不重跑；退出后立即释放 PTY 并在原实例内有界保留尾部结果（结果寿命明示于帮助与超时回执）。
  - 复用已有 Shell（`run`）：须经 Shell Integration 确认命令边界、空闲、无用户草稿与有效控制权，提交前复核目标仍有效；无法确认时返回明确拒绝码，绝不静默换 Shell、换终端或代建新任务。
  - 无 PTY 纯管道进程与异构 Batch 属 `[不确定]`；同类多目标（P1）逐项回报成败，不做跨目标事务。
- **同一双 Pane 工作区的六种关闭/分离意图**：

| 操作（初态 `tab_01`: 左 `t_01` Codex，右 `t_02` dev server） | 布局结果 | `t_01` / `t_02` 状态 |
| --- | --- | --- |
| 关闭整个窗口 | Service 保留布局；Local 警告并可取消 | Service 均继续；Local 确认后均有序终止 |
| `loomterm pane detach p_02` | 移除右 Pane，左侧展开 | `t_01` 原位，`t_02` 转入可发现后台，可重挂 |
| `loomterm tab detach tab_01` | 移除 Tab 与分屏关系 | 二者均转入可发现后台 |
| `loomterm tab close tab_01 --terminate` | 全部结束成功才移除 Tab | 部分失败时保留幸存工作与入口，逐项报告 |
| 在 `attach` 内 Detach | 保留双 Pane | 仅释放该 CLI 连接与输入占用 |
| `loomterm interrupt t_02` | 保留双 Pane | 仅向右侧前台发送中断，是否退出由程序决定 |

### 9.3 统一机器错误契约（`LoomError`）

```rust
pub enum ErrorCode {
    NotFound,
    Ambiguous,
    InstanceChanged,
    AccessDenied,
    ControlRevoked,
    Conflict,             // 同 request_id 携带不同目标或内容
    ProviderUnavailable,
    ProviderStopping,     // 越过 Draining 不可回退点
    StartUnknown,         // 冷启动握手超时，子进程存活未知
    Busy,                 // stop --if-idle 遇活跃工作 / Draining 拒新建 / Shell 非空闲
    WaitTimeout,
    DeliveryUnknown,
    CursorExpired,
    ResultExpired,
    StorageFault,
    PolicyReloadFailed,   // 外部编辑 policy.toml 语法错误，保留旧策略
    ProtocolMismatch,
}

pub struct LoomError {
    pub code: ErrorCode,
    pub target: Option<ResourceRef>,
    pub request_id: Option<String>,
    pub detail: String,   // 仅陈述客观机器事实（稳定原因码/事实字段）
}
```

- **INV-11 铁律**：协议与 CLI 输出的 `LoomError` 严禁包含 `suggestion`、`next_step` 字段或自然语言操作建议；稳定原因码、目标与请求标识足够脚本判别，Desktop UI 弹窗与安装程序另行向人类展示清晰说明。

---

## 10 · 威胁模型、三态起源鉴权与提交屏障

### 10.1 威胁模型界定

- **防护目标**：在同 OS 用户环境下，防范 AI Agent 误操作、跨终端误写、删环境变量/清环境导致的升权、抢占人工输入与提示词注入引发的爆炸半径失控；跨主机下防范跨 Host 越权代理。
- **明确非目标**：不宣称对同一 OS 用户下具备任意本地代码执行权限的恶意程序或主动编辑配置文件的行为提供 OS 内核级沙箱隔离（Unix 下主动 `setsid` + double-fork 脱离进程会话亦属主动规避）。

### 10.2 三态起源判定与完整审批闭环

1. **五种独立关系**：资源所有权（Provider） / 访问权（Policy & Grant） / 输入控制权（每 Terminal 至多 1 个控制者） / 尺寸权（仅交互控制者可 Resize） / 呈现与订阅（GUI 租约、聚焦、未读独立）。
2. **服务端按 OS 起源输出三态主体（Fail-Closed）**：
   - 分平台获取对端进程身份：
     - **Windows**：`GetNamedPipeClientProcessId` + 每受管终端**禁止 breakaway、不设 Kill-on-close 的归属 Job Object**；
     - **Linux**：UDS `SO_PEERCRED`（获取 `pid / uid / gid`）+ `getsid` 会话归属；
     - **macOS**：`getpeereid()` 核对用户凭据（仅返回 UID/GID），另经 `LOCAL_PEERPID` / `LOCAL_PEERTOKEN`（`SOL_LOCAL`）核验进程身份与会话归属（R0 按平台独立实测）。
   - **`Owner`**：OS 证据充分且可证明位于受管终端之外的同用户连接（Desktop GUI 进程、外部独立终端执行的 `loomterm`）。仅 `Owner` 可访问 Control Plane。
   - **`TerminalPrincipal(origin_terminal)`**：OS 证据确认归属于受管终端的连接。无论是否携带 `LOOMTERM_CAP_TOKEN`，一律判为 `TerminalPrincipal`；删环境变量或 `env -i` 清洗后仅失去附加 Grant，绝不升权。默认仅放行 `@current` 自查与自身 `agent emit`。
   - **`UnknownPrincipal`**：OS 起源证据缺失、不可核实或存在歧义。`UnknownPrincipal` 强制保持受限，绝不自动获得 `Owner` 权限。R0 用两环境 + 自建与 Handoff 终端实测确定覆盖范围；无法提供跨环境全局归属保证时显式收窄声明并固定可信本机管理入口。
3. **审批闭环与一次性范围收窄**：
   - 每次跨终端申请绑定唯一 `approval_id` 并关联业务 `request_id`，固定 `(origin_principal, instance_id, target_id, action, content_scope, expires_at)`；读取快照、持续订阅、提交命令、终止进程分别独立裁决，读取授权绝不推导写入权。
   - **非等待与首版范围约束**：非 `--wait-approval` 模式下返回 `AccessDenied { request_id: approval_id, detail: "approval_required" }`，即便用户后续批准，**服务端绝不自动代发原写操作**；v0.1.0 弹窗的「仅本次」**仅支持只读快照与单命令流订阅**（跨终端提交命令与终止进程首版不提供异步一次性领票，直接拒绝或交由 Owner/明确交互处理）。超时、取消、源终端退出、GUI 租约失效或目标换代任一发生即终止待审/未使用授权；Desktop 离线时直接返回 `AccessDenied { detail: "approval_required_no_gui" }`。
   - 审批弹窗提供三项选择：
     1. **拒绝**：返回 `AccessDenied`，不披露任何内容；
     2. **仅本次**：一次性 `OutputSnapshot { terminal_id, command_id, frozen_lines, max_reads: 1 }`（冻结快照，领取一次或领取前撤销即销毁）或绑定本次 `command_id` 的 `CommandStream`；
     3. **信任当前终端（本次会话）**：
        - 权限上限：仅授予 Workspace API（跨终端读取、列表、订阅与普通协作请求），绝不授予 Control Plane；向人工已锁定交互 Shell 写命令或 `kill` 目标终端仍需显式确认；
        - 生命周期：随源 `TerminalId` 退出或 Service 实例换代自动失效；
        - 常驻可见与随时撤销：在顶部 `40px` 常驻控制层（及 `loomterm access status / revoke <id>`）始终可见且可一键撤销，即使源终端已转入后台、Pane 标题隐藏或底部状态栏关闭也不受影响；撤销立即递增 `auth_epoch` 并重核受影响请求。

### 10.3 单写入者提交屏障、人工交还与去重边界

```rust
pub struct ControlLease {
    pub holder: PrincipalId,          // HumanGui | OwnerCliAttach | Agent(id)
    pub control_epoch: u64,           // 每次转移或撤销单调 +1
    pub human_override_locked: bool,  // 人工接管后置 true，禁止预授权 Agent 自动反抢
    pub expires_at: Option<Timestamp>,
}
```

- **单写入者提交顺序与撤权屏障**：
  - 同一 Terminal 的控制权转移、撤权屏障、写入准入与 Resize 均由该 Terminal 唯一的 PTY 写入路径按序处理。
  - 撤权完成回执代表撤权屏障已在写入者侧完成提交，此后旧权限绝不再产生新的字节提交或 Resize。若等待写端超过预算，界面显示「正在接管」或返回超时失败，绝不提前宣称已获独占控制；写端阻塞时仍须响应终端停止请求。

| 旧操作所处阶段 | 撤权 / 接管发生后的明确结果 |
| --- | --- |
| 尚未提交至 PTY 写缓冲 | 整个请求被拒绝，返回 `AccessDenied` / `ControlRevoked` |
| 已部分写入或回执丢失 | 如实报告已提交字节进度或 `DeliveryUnknown`，不盲重发，不暗示零字节到达 |
| 已全部提交，命令结果未知 | 可查投递事实，继续独立等待执行结果 |
| 旧 Resize 尚未提交 | 整个 Resize 丢弃，保持原有有效尺寸 |

  - 订阅撤权的 `≤100 ms` 指标界定为：从 `auth_epoch` 递增起，至权威端停止向失效订阅发送新帧并关闭流为止（常规本机负载下验收；撤权前已交付到对端套接字缓冲的字节不受溯及）。
- **人工接管与显式交还**：区分「当前输入持有者」与「Agent 能否自动重新取得控制权」。Desktop 点击「接管」或 `Owner` 外部交互 `loomterm attach` 均过屏障递增 `control_epoch` 并置位 `human_override_locked = true`；**正常 Detach、CLI 断线、桌面崩溃或租约到期仅释放当前持有者，`human_override_locked` 持续生效直至用户经桌面入口或 `loomterm access handback` 显式交还或重新授权**，交还后旧队列写入不得复活。
- **去重边界与五种中断恢复**：
  - 原实例内按 `(principal, request_id)` 登记去重并校验目标与内容摘要（首次 `new` 校验启动参数摘要），同 ID 配不同内容返回 `Conflict`。**在途活跃工作期间不淘汰其去重登记；调用方区分首次提交与按 `request_id` 只读续查（只读续查绝不触发新建）；记录超出保留窗口后返回过期或未知，需由调用方用新 `request_id` 重新发起**，不承诺跨崩溃恰好一次。

| 中断点 | 返回错误码 | 恢复边界（错误体不附建议） |
| --- | --- | --- |
| 写入收件箱后掉线未收回执 | 连接断开 / `DeliveryUnknown` | 查原记录；重试复用原 `request_id` 与原内容，不建副本 |
| 等待 `r_27` 超时期间收到 `r_26` 完成 | `WaitTimeout` | 忽略其他请求完成事件，继续等待 `r_27` |
| 已向 TUI 提交后掉线无回执 | `DeliveryUnknown` | 传输层与客户端严禁自动重发，核实关联状态或交人工判断 |
| 事件游标过期但结果仍在 | `CursorExpired` | 拉取获准最新快照与新游标后继续订阅 |
| 收到结果引用但读取权已撤销 | `AccessDenied` | 保留已知完成事实，停止读取，绝不回退到全终端读屏 |

---

## 11 · 扩展体系与功能归属

- **Core**：`loom-runtime`、Shell Integration、基础 Workspace/Group/Tab/Pane、Repository 归组、Windows 默认终端开关、统一 `policy.toml` / 起源鉴权内核、基础布局恢复、只读 Files/Git 数据查询服务。
- **官方自带能力（v0.1.0 静态集成 + 统一策略控制）**：Terminal Service、CLI 业务接入开关、Files 只读面板、Git 只读面板。界面明确区分「隐藏面板」「禁用/停服」与「重置」，不误导用户可物理删代码；任何禁用/卸载绝不删除用户工作数据。
- **官方可选扩展（P1/P3）**：Pet、可选 AI Reviewer（绝不可覆盖确定性拒绝）、精选 MCP 等，按需下载不常驻。
- **第三方扩展（R5 可选研究，移出发行关键路径）**：验证清单描述、来源完整性、权限声明与故障隔离（超时取消后旧结果带过期标记，不阻塞 UI 或终止远端终端；滚动已加载列表每帧零扩展调用）。

---

## 12 · Host、Home 与远程控制（R5 可选研究，移出发行关键路径）

- **本地发行边界**：v0.1.0 正式模型在资源引用中保留 `host_id` 与清晰的能力不足错误；SSH 多 Host、Home 跨 Host Group 与第三方扩展 PoC 均移出 v0.1.0 本地发行门槛，作为 R5 独立可选研究报告。
- **权威归属与路由原则**：执行端 Provider 持有自身 Terminal、进程、文件/Git 查询与权限裁决；发起端本机 Service 作为 Home 仅持轻量连接清单与跨 Host 引用（远端不反向同步 Group）。Local 严禁解析或管理远端 Service；独立 CLI 显式 `--host dev` 直连远端不依赖本机 GUI/Service。单 SSH 连接多通道优先，并行通道与移动端属 v0.1.0 后重点。

---

## 13 · 技术栈、GPUI 0.3.0 迁移与 LoomUI

1. **移除 `gpui-kit`（R0 立即执行）**：全仓 0 引用，清理 `Cargo.toml`、`Cargo.lock` 与许可声明。
2. **迁往官方 GPUI 0.3.0 + 新版 `Ely-GPUI-Components`（R0 P0，含工具链 MSRV 专项核验）**：
   - 仓库当前 `rust-toolchain.toml` 固定 Rust 1.98.1，而上游已迁移至 GPUI 0.3.0 的 `Ely-GPUI-Components` 提交（如 `0cc3a837e175`）声明最低 Rust 1.100 且仍带平台补丁。R0 联测工具链升级（1.98.1 → 1.100+）、官方 GPUI 0.3.0、组件库与平台补丁，确认单一 GPUI 类型树，且此 UI 依赖选型与无头业务验证解耦并行推进。
   - 仅审查候选依赖和新产品可达路径，逐条记录 6 项证据（问题、平台、官方 0.3.0 是否已吸收、本项目可达路径、最小验证、回退点），按纯官方 0.3.0 > 最小必要补丁 > 统一补丁仓决策，回归中文 IME、宽字符、混合剪贴板、DPI、D3D11、Wayland/X11 与 macOS 行为。
   - v0.1.0 不新增对 `Ely-GPUI-Components` 的强耦合。
3. **LoomUI 演进**：v0.1.0 仅在 `crates/loom-ui` 内沉淀 `ThemeTokens`、Motion Token、三表面容器与身份融合状态控件；独立仓库与展示站延后。

---

## 14 · 上游巡检与版本兼容策略

- **上游巡检**：低频（1–2 月或发行/安全事件时）核查 ELYTerminal / Ghostty / WezTerm / Windows Terminal 关键修复。巡检记录留本地忽略区，有实际影响的缺陷建仓库 Issue 并附复现与回归测试。
- **四条独立版本轴**：产品版本（更新与诊断）、IPC 协议版本（v0.1.0 优先实现同版本握手并明确拒绝不兼容端，后续按需扩展范围交集）、持久化 `schema_version`（不识别时保护原件拒写）、CLI `--schema-version`（未知拒绝）。
- v0.2.16 使用 IPC 3，新增鼠标、搜索、绝对滚动和历史行数配置请求。与使用 IPC 2 的 v0.1.0 在握手时明确拒绝混用。升级前请先保存工作并退出旧服务，然后配套更新 Desktop、Service 和 CLI。持久化格式保持不变。

---

## 15 · 打包、自动更新与交付范围矩阵

### 15.1 Windows 安装目录布局与跨环境整包更新（P0）

```text
%LOCALAPPDATA%\Programs\Loomterm\      (不加入 PATH，满足 pty.rs 同目录 ConPTY 校验)
├── loomterm-desktop.exe               # GUI 子系统 (windows_subsystem = "windows")
├── loomterm-service.exe               # 后台独立宿主（含隐藏顶层窗口收 WM_QUERYENDSESSION）
├── loomterm-handoff.exe               # 单一常驻注册的 COM LocalServer，遵守在线实例路由权
├── loomterm-updater.exe               # 独立更新替换进程（或已签名 NSIS 静默入口）
├── conpty.dll                         # Desktop 与 Service 共享同目录 ConPTY 三件套
├── OpenConsole.exe
├── OpenConsoleProxy.dll
└── bin\                               # 仅此目录加入用户级 PATH，消除同名子系统冲突
    ├── loomterm.exe                   # 控制台子系统 CLI
    └── ltm.exe                        # 可选短名（不覆盖用户既有别名）
```

**Windows 整包自动更新硬约束（R0 验证可行性、R5 注入中断测试、R6 最终验收）**：
1. 按安装目录协调全部受影响环境：识别共用同一安装目录的全部 Desktop、Service、Handoff、CLI、Updater 及 ConPTY 文件；单个环境空闲不足以证明整套程序可替换。
2. 替换窗口协调：进入替换前阻断新启动与 COM 激活；若有活跃工作，默认延期，仅在用户明确触发后才对相关环境走有序 `Draining`，严禁为更新强杀工作。
3. 整批闭合与自更新覆盖：记录替换事务状态，覆盖 `loomterm-updater.exe` 自身、可选 `ltm.exe` 与共享 ConPTY 文件的版本一致性；故障重启后可清晰辨认完整旧版或完整新版并回滚。
4. 无副作用健康检查：新版启动健康检查严禁执行用户命令或提前写入旧版无法读取的新格式数据；分别验证替换中断、新版启动失败与数据变化后的恢复边界。缺少回滚验证时不得标为 P0 通过。

| 渠道 | 数据策略 | v0.1.0 交付级别 | 更新机制 |
| --- | --- | --- | --- |
| Windows 安装版（NSIS） | 系统数据 | P0 | P0 完整自动更新（清单验签 → 暂存 → 跨环境安全窗口/用户主动重启 → `loomterm-updater.exe` 整批替换 → 无副作用健康检查与回滚）；修复 `#155` 文件忙误判 |
| macOS 正式独立包 | 系统数据 | P0（打包 + 更新引导） | P0 版本检查 + 校验和下载引导；原生公证静默自更新延后至 v0.2.0 |
| Linux 正式发行 | 系统数据 | P0（打包 + 更新引导） | P0 版本检查 + 校验和下载引导；AppImage 自更新与可信 DEB/RPM 源延后至 v0.2.0 |
| Headless（CLI + Service） | 系统数据 | P0 | 同一构建产物提供无 GUI 运行能力（是否另发独立渠道另定），更新不依赖桌面弹窗 |
| Windows 便携 ZIP | 便携数据 | P2（延后） | v0.1.0 不正式发行；待专项便携研究后规划 |

### 15.2 v0.1.0 交付范围矩阵

| 领域 | P0（必须完整验收） | P1（基础闭环） | P2（可选验证/延后，非发行门槛） | P3（后续方向） |
| --- | --- | --- | --- | --- |
| Core & Runtime | Sans-IO Core、能力切片 `loom-api`、既有 Runtime/Shell Hook（分级能力）、Local & Service 双宿主、多观察者独立视图、双连接协议、逐文件 `SafeStore`、Windows 单中继 COM Handoff | 基础工作区布局恢复（仅恢复入口，不重跑命令） | 恢复安全边界验证 | 在线热迁移、History/Agent 任务恢复 |
| Workspace | 环境身份、跨环境隔离、Tab/Pane/Split、Repository 综合全 Pane 分组（含混合仓库）、基础 Group 模型与最小 CLI | 侧栏单行/双行与五项显隐 | 跨 Host 组织引用 | 手动 Group UI、按活动 Pane 归属开关 |
| Desktop UI | 新三表面窗口、细边分屏、可回收状态栏、常驻安全/信任入口、只读轻量 Files/Git、Agent 五类状态筛选 + 可信 `FocusReport` + 身份融合动效与减少动效静态态、跨终端审批弹窗、托盘默认关 | Motion Token 与 LoomUI 基础控件 | 有限 L4 启发式识别 | 点阵/线性备选动效、LUMEN 物理阻尼、独立 LoomUI 仓库 |
| CLI & Agent | 独立 CLI（四层命令）、Fail-Closed 三态起源鉴权、跨终端审批（仅本次限只读快照/命令流）与会话信任、单写入者提交与撤权屏障、L1/L2 上报（防迟到乱序）与 Hook 模板、Wait/Watch、无建议 `LoomError`、基础真实 Agent 联测 | 单 Terminal `attach/detach`（服务端 VT 重绘，声明支持边界）、Skill 自描述、同类多目标 | 完整模型 Token/成本经济性对照 | 无 PTY 纯管道进程、异构 Batch、MCP、AI Reviewer |
| 扩展 & 远程 | 统一 `policy.toml` 内核、官方自带能力启停/撤权、资源 `host_id` 模型与无 GUI 运行能力 | 官方可选扩展描述与管理 | SSH 多 Host/Home PoC、第三方扩展隔离 PoC | 完整远控、并行通道、移动端 |
| 分发 & 工程 | 去除 `gpui-kit`、迁往官方 GPUI 0.3.0 + 新 Ely 组件（含 MSRV 核验）、新 Windows 根目录布局、Windows 安装版自动更新（含回滚）、macOS/Linux 版本检查与校验下载引导 | 减少 Ely 组件耦合 | Windows 便携 ZIP 与可移动介质模式 | macOS 公证自更新、DEB/RPM 源、winget/brew |

---

## 16 · 分阶段冻结、工程不变量、R0–R6 路线与验收标准

### 16.1 三阶段契约冻结策略

| 冻结节点 | 必须锁定 | 保持开放（允许随实测调整） |
| --- | --- | --- |
| 阶段 1：R0 开工 | 单环境单宿主互斥、单 Terminal 唯一权威状态、`TerminalView` 无终止权、只读探测无副作用、未知不当空、未知送达不自动重发、旧数据/旧实例保护 | 物理文件结构、内部锁数量与线程模型、消息编码细节、缓存布局与内部库选型 |
| 阶段 2：R0 实证 → R2 | 三态主体与起源覆盖范围、单写入者提交与撤权屏障、新建部分成功语义、后台结果寿命边界、独立视图锚点、请求去重与 Agent 任务序 | 内部实现与低层队列参数，接口随首批真实调用校准 |
| 阶段 3：双宿主与 CLI 验证后 | 首版对外命令、机器错误与能力声明、IPC 握手协议版本与持久化 Schema | 队列容量、压缩批次、限流与 UI 逻辑参考像素 |

### 16.2 十二条工程不变量（按行为验收，CI / 测试门禁）

| 编号 | 不变量 | 强制验证手段 |
| --- | --- | --- |
| INV-01 | 零 GUI 依赖污染 | CI 运行 `cargo tree -p loomterm-cli -p loomterm-service -p loomterm-handoff -p loomterm-updater -p loom-core -p loom-api -p loom-runtime`，命中 `gpui` 直接失败 |
| INV-02 | 只读探测无副作用 | `status / list / inspect / schema` 禁止创建环境或触发冷启动 |
| INV-03 | 单写者与策略外编例外 | 仅 `.lock` 持有者写业务状态；`workspace.json`/`env.meta.json` 走逐文件 CAS；`policy.toml` 外部编辑走校验重载（在线保旧快照，冷启动残稿进受限管理态，绝不覆写用户残稿） |
| INV-04 | 无循环等待与锁外慢 I/O | 候选五级锁偏序通过锁序检测与阻塞实验验证；慢 I/O（磁盘/Git/IPC/GPU）不阻塞高频输入与停止 |
| INV-05 | 精准作用域与防乱序防反抢 | 布局与动态目标验 `layout_rev`；配置同步走 `policy_rev`（不打断输入）；单 Terminal 输入/Resize 验 `(instance_id, auth_epoch, control_epoch)` 并按目标重核授权；Agent 验 `(session_id, task_id, source_seq)` |
| INV-06 | 未知不等于空 | 禁止将 `StartUnknown / Timeout / ProtocolMismatch / AccessDenied / Disconnected` 折叠为空列表；CLI 返回非零退出码 |
| INV-07 | 未知送达不自动重发 | `send / key / run` 传输层禁用自动重试，由调用方凭 `request_id` 显式只读核查或用新 ID 重试 |
| INV-08 | 视图无终止权 | `TerminalView` 仅持有 `TerminalViewSurface + TerminalControl`，类型上不持有 PTY 所有权或 `kill`/`stop` 权限 |
| INV-09 | 托盘默认静默 | 任何错误、后台任务或提示路径均无权改写 `service_ui.show_tray_icon` |
| INV-10 | 撤权屏障可信生效 | 撤权回执代表单写入者屏障已通过，旧权限不再产生新提交；在途失效订阅在常规负载下 ≤100 ms 停止发帧并关闭 |
| INV-11 | 机器错误零操作建议 | CI 序列化快照断言 `LoomError` 不含 `suggestion / next_step` 字段及建议性文案 |
| INV-12 | 无头引擎用例先于 UI 全绿 | 仅约束可无头验证的产品行为（截至 R3 结束、R4 开工前，R1–R3 已承诺的可无头验证行为全部通过，且此前已通过的无头用例持续回归，禁止因 UI 接入退化）；R5/R6 专属压测与故障注入仍按原阶段执行；原生焦点、IME、COM 与窗口必须由 R4/R6 真机验证，不可用模拟替代 |

### 16.3 七阶段实施路线（R0–R6，单一用例表驱动）

> R0 的五组技术验证以「能否决定技术方向」为完成条件，不将 R0 写成正式产品验收；后续阶段持续回归已纳入用例。

| 阶段 | 核心交付与可独立验收结果 | 关联用例（首次验证/重点复测） |
| --- | --- | --- |
| R0 · 技术验证、治理与依赖基线 | `R0.1`（建立 `stage/r0` 前在 `main` 经独立治理 PR 落地）：对齐 `ci.yml`（覆盖 `stage/**`）与 `AGENTS.md`（按授权）；<br>`R0.2`（切出 `stage/r0` 后）：去 `gpui-kit`，联测 Rust 工具链（1.98.1 vs 1.100）+ 官方 GPUI 0.3.0 + 新版 `Ely-GPUI-Components` + 平台补丁；<br>`R0.3` 五组决策级验证：① 分平台起源证据（Win Job / Linux `SO_PEERCRED` / macOS `LOCAL_PEERPID`）；② 真实 PTY 单写入者撤权屏障与部分写入；③ 多观察者独立视图；④ `graphics/media.rs` 慢 I/O 隔离；⑤ Windows 跨环境安装回滚可行性 + 性能观测基线。 | A05、A14、A32（基线/原型，不记为新实现通过）；A29（平台起源证据验证） |
| R1 · 最小端到端核心与安全存储 | `loom-core` 核心状态机 + `loom-platform`（环境身份、路径规范化、`SafeStore`、`policy.toml`、起源判定）+ 最小 CLI 贯通隔离环境内 Service 创建、读取、输入、等待、退出、回收与基本准入。 | A01、A11、A20(核心)、A21(核心)、A28(基本路径) |
| R2 · 双 Provider 与双连接协议 | `LocalBackend`（配无 GUI `loom-local-harness`）与 `ServiceHost` 跑同一套行为测试；双连接（优先权威端逻辑按键编码 + `media_session_ticket`）、多视图独立锚点、部分成功、慢端预算、`Draining` 全态、Windows 关机窗与 `loomterm-handoff.exe` Service 接管。 | A01–A05、A13(引擎)、A15(Service)、A23(引擎)、A25(本地)、A27(引擎)、A32(双连接) |
| R3 · 无头 CLI、审批模拟与 Agent 闭环 | 独立 `loomterm-cli`（四层命令、`run`/`wait`/`watch`/`attach`、JSONL、Skill、最小 `group`）；三态起源鉴权、一次性只读审批、单写入者撤权屏障、显式交还、L1/L2 防迟到仲裁与 Hook 模板；基础真实 Agent 联测（误目标/撤权/续等）。 | A07、A09(引擎)、A10、A20(引擎)、A21(引擎)、A23(引擎)、A25(本地)、A27–A30(引擎)、A31(基础联测) |
| R4 · Desktop 原生界面与只读面板 | 基于 R3 引擎实现三表面 GPUI 0.3.0 窗口（含 `WindowDecorations::Client` 边角与 IME）、Repository 侧栏、Split Pane、可回收状态栏、顶部常驻安全/信任入口、身份融合动效、可信 `FocusReport`、跨终端审批弹窗、只读 Files/Git、托盘策略、Local 模式 COM Handoff。 | A02(UI)、A04(UI)、A06、A08、A09(UI)、A15(Local)、A17–A24(桌面)、A29(弹窗) |
| R5 · 多环境加固、更新中断与可选研究 | 必做：多环境隔离、故障恢复（`DrainFailed`/`StorageFault`/损坏 `policy.toml`）、长时间百终端稳定性压测、Windows 更新替换中断与回滚验证。<br>可选研究（独立报告，非发行门槛）：SSH 远端/Home、第三方扩展隔离 PoC、完整 Agent 经济性对照。 | 必做：A10、A11、A13、A14、A30、A32；可选：A12、A24(扩展)、A25(远程)、A26、A31(成本对照) |
| R6 · 四平台发行候选验收 | 新根目录布局、`installer.nsi`（修 `#155`）、Windows P0 自动更新与回滚、macOS/Linux 更新引导、旧数据/旧实例保护复验、四平台最终回归与发行候选。 | 全部已承诺用例，重点复测 A13–A16、A32 |

### 16.4 分支治理、四维验证门槛与性能口径

- **分支与合并**：先在 `main` 收尾前置 PR 并通过独立治理引导 PR 完成 `R0.1`（对齐 `ci.yml` 覆盖 `stage/**` 与 `AGENTS.md`），再从 `main` 切出 `stage/rN` 阶段分支 → 内部小 PR（精简英中双语，按 V1–V5 分级验证，授权内自主集成）→ 每阶段验收一次后以 Merge Commit（完整英文在前、完整中文在后）合入 `main`。
- **V1–V5 验证深度分级**（仅描述验证深度，不自动赋予合并权限；构建相关 Ready PR 仍执行四平台 CI；阶段合入 `main` 仍须用户明确许可）：

| 等级 | 验证深度 | 适用范围 |
| --- | --- | --- |
| V1 | 静态审查、格式、差异、链接与引用检查（涉代码至少针对性 `cargo check`） | 文档、治理规则、纯说明 |
| V2 | 相关 crate 编译、`cargo fmt`、`clippy`、单元测试与依赖闭包检查（`INV-01`） | 纯规则、依赖清理、无副作用模块 |
| V3 | 隔离 `LOOMTERM_ROOT`、真实子进程、PTY、IPC 与负向路径集成测试 | Runtime、Provider、CLI、生命周期 |
| V4 | 真实平台专项实验、故障注入、资源/性能观测与阶段候选四平台 CI gate 核对（R0 原型可达 V4 专项实验深度，但不代表产品级验收通过） | Job、ConPTY、COM、更新回滚、平台补丁及阶段集成 |
| V5 | Release 构建、真实 Windows 桌面隔离环境人工审查与全链路安装/升级/卸载验收 | GUI、IME、窗口交互、可感知行为及发行候选 |
- **四维放行证据**：
  1. 安全性：两环境、两宿主、受管与 `UnknownPrincipal`、切换目标、审批过期、人工夺回与无 GUI——出现误目标、越权或错误披露即阻断发布；
  2. 可靠性：在进程启动、布局提交、回执、停服与更新替换间注入失败，核对实际执行次数与幸存对象；
  3. 稳定性：1 / 10 / 100 Terminal 混合输入、隐藏输出、大图、长历史 Resize、慢订阅与反复连接退出，核查内存与句柄不持续增长；
  4. 易用性：用户不看内部 ID/日志即可完成后台建任务、关窗重连、定位阻塞、审批/撤销、继续等待与完全退出（含中文 IME、窄窗与状态栏关闭）。
- **性能基线与观测口径**：固定构建模式（Windows x64 Release）、硬件、字体、窗口尺寸、Shell、历史量与输出脚本；分开记录 CLI 往返（参考目标：启动 P50 ≤20 ms、常见查询 P50 ≤30 ms / P95 ≤80 ms、100 Terminal 列举 P50 ≤100 ms、Service 简单处理 ≤2 ms、CLI 峰值私有内存约 15 MiB、空闲 Watch 近零忙轮询）、输入到绘制日志与真实可见画面、样本数与 P50/P95/P99、峰值与回落内存，并将 Loomterm 自身内存/句柄与 Windows ConPTY/`OpenConsole.exe` 子进程开销分别统计。参考预算前期用于发现明显回退，转发行门槛前须固定负载与阈值。

---

## 17 · 附录：A01–A32 验收用例与延后项索引

### 17.1 跨阶段验收用例总表（A01–A32）

| 编号 | 场景 | 通过条件 | 验收阶段 |
| --- | --- | --- | --- |
| A01 | 同环境并发启动 Desktop 与 CLI | 仅一个环境身份、一个权威实例与一个 GUI 租约，冷启动互斥合并，每份工作最多受理一次 | R1, R2 |
| A02 | Local 活跃工作时关闭或切换模式 | 引擎：在线实例保路由权、拒新建、回收资源、关端点、不暗启 Service；UI：警告后果且可取消 | R2(引擎), R4(UI) |
| A03 | Service 关窗、崩溃、重开与换代 | 关窗或崩溃可续接；换代拒绝旧 ID，布局恢复不重放命令 | R2 |
| A04 | 多观察者独立滚动、Resize 与隐藏输出 | 单活动 GUI 租约下以桌面视图 + CLI 观察者验证：滚动锚点独立，非控制者不发 Resize，输入模式编码一致，隐藏终端协议继续响应 | R2(引擎), R4(UI) |
| A05 | 同步输出后立即退出、图像分片、超长元数据 | 末行保留，图像与元数据在预算内不损视口，句柄回收可证（R0 仅作基线） | R0(基线), R2 |
| A06 | Service 托盘默认关闭且后台有任务 | 关窗无托盘；显式开/关托盘由 Service 托管且不影响任务/CLI/通知，停服后图标消失 | R4 |
| A07 | 策略变更与关闭业务 CLI 时的输入队列 | 改托盘（`policy_rev`）或撤销无关终端信任不中断当前输入；关闭业务 CLI 后单写入者屏障后零新提交，失效订阅 ≤100 ms 停帧关闭，Owner 仍可停服 | R3 |
| A08 | 多 Agent 阻塞、完成、失败与前后台切换 | 单 Tab 代表稳定，筛选先行，通知直达目标 Pane，按 `(TerminalId, AgentSessionId, published_epoch)` 消费未读，后台任务重挂保留未读 | R4 |
| A09 | 预授权 Agent 输入期间人工接管与交还 | 过提交屏障递增 `control_epoch` 并置位防反抢锁，旧请求报 `ControlRevoked`，部分写入如实报告；正常 Detach/断线不解锁，显式交还后新请求可继续且旧队列不复活 | R3(引擎), R4(UI) |
| A10 | 读屏、增量、去重、部分成功与游标断档 | 启动后布局保存失败保留可发现对象；活跃任务不淘汰去重，只读续查不新建，超窗报过期/未知；`LoomError` 无建议 | R3, R5 |
| A11 | 多 `LOOMTERM_ROOT` 隔离、搬迁、复制与旧数据保护 | 显式目标不可用即失败；复制初始化原子可恢复，歧义询问用户；不误改 v0.0.1 旧数据 | R1, R5 |
| A12 | 跨 Host Group、GUI 退出、Home 离线与换代 | （R5 可选研究）本机存活可查已有引用，远端离线不伪装实时，跨端权限不扩散 | R5(可选) |
| A13 | 原子 `stop --if-idle`、`Draining(Wait)` 与故障出口 | 判空停服无竞态；`Draining(Wait)` 放行已有输入与 Owner 附加阻塞终端，任意 Owner 可取消；`Draining(Terminate)` 拒新 attach；`DrainFailed`/`StorageFault`/损坏 `policy.toml` 均有安全出口（便携延后 P2） | R2, R5, R6 |
| A14 | Windows 安装与跨环境整包自动更新 | 修复 `#155` 忙误判；按安装目录协调全部环境，忙时延后或用户主动重启；中断/启动失败可完整回滚（R0 仅作原型） | R0(原型), R5, R6 |
| A15 | Windows 默认终端 COM Handoff | R2：Service 经 `loomterm-handoff.exe` 接管并遵守在线实例路由权；R4/R6：交互式接管后激活或启动 Desktop（失败时工作仍可发现）、Local 接管、隔离环境禁写注册表 | R2(Service), R4(Local), R6 |
| A16 | 四平台构建、更新引导与原生联测 | 区分 CI 构建与原生实测证据；macOS/Linux 更新检查与校验下载引导通过；未验证项不标记通过 | R6 |
| A17 | 连续反向开关侧栏、开 Git、最大化还原 | 顶部外框控制按钮不随侧栏平移，标题命中与窗口拖动/边角缩放不冲突 | R4 |
| A18 | 侧栏 204–360 与 620/875 断点、五项显隐 | 文字可读、左右覆盖层互斥、Esc 按栈逐层消费后恢复有效焦点（弹层聚焦不向 Shell 漏按键） | R4 |
| A19 | Pane 顶边 26/52px 回差、常驻标题与状态栏回收 | 悬停不闪烁、常驻让位、关闭底部状态栏回收 32px 并重算完整行列；常驻安全入口仍可达 | R4 |
| A20 | 同 Tab 跨两个逻辑仓库与手动 Group 边界 | 引擎：归入「混合仓库」，切焦点不跳组，CLI 最小 `group` 可用；UI 隐藏手动入口 | R1, R3(引擎), R4(UI) |
| A21 | Agent 状态筛选、任务防迟到仲裁与可信焦点消费 | 待处理不含已读 Error；同源迟到旧 `task_id` 不覆写新任务；L1 屏蔽 L2/L4 且结束释放；Blocked 免疫空闲且匹配兜底退出；CLI 读不清未读；Pane 换绑后旧焦点/遮挡/未就绪不消费 | R1, R3(引擎), R4(UI) |
| A22 | 身份融合状态图标与减少动态效果 | 窄/宽栏及明/暗主题下主体与状态可辨；减少动效或失焦后停帧且终态清晰 | R4 |
| A23 | 双宿主关闭语义与三开关八组合 | 引擎验证八组合的存活、恢复与接入行为（业务 CLI 关闭时仍保留 Owner 查询与取消等待）；UI 验证关闭提示 | R2, R3(引擎), R4(UI) |
| A24 | 只读面板与扩展超时取消及列表滚动 | 查询超时可取消且旧结果标过期，不阻塞 UI；滚动已加载列表零远端调用 | R4(面板), R5(可选扩展) |
| A25 | 安装形态矩阵与退出重连矩阵 | R2/R3 验证全部本地组合（便携行延后 P2），区分未安装、正常空、`StartUnknown`、拒绝与不兼容；远端行随可选研究验证 | R2, R3(本地), R5(可选远程) |
| A26 | 本地/远端路由边界与单 SSH 故障域 | （R5 可选研究）Local 禁解析远端成员，CLI 显式远端不依赖本机；断网恢复不重复写入 | R5(可选) |
| A27 | 忙碌 TUI 拒收 `run` 与六种关闭/分离意图 | 无法确认空闲/草稿时拒收 `run`；双 Provider 验证六种操作，部分失败保留幸存入口 | R2, R3 |
| A28 | 后台任务超时续等、命令退出与结果寿命 | 超时续等同一 ID 不重跑；命令非零退出不杀 Shell；区分 `ResultExpired`、去重记录淘汰与跨越 60s 停服后的 `InstanceChanged` | R1(基本), R3 |
| A29 | 分平台三态起源鉴权、一次性只读审批与常驻撤销 | R0 分平台验证起源证据（Win/Linux/macOS）；受管与 `UnknownPrincipal` 均受限；「仅本次」限只读快照/命令流，非等待拒绝后不自动代发；会话信任不含 Control Plane 且常驻入口可撤销 | R0(证据), R3(引擎), R4(弹窗) |
| A30 | 五种协作中断恢复 | 丢回执原 ID 去重、同 ID 异内容报 `Conflict`、TUI `DeliveryUnknown` 不重发、游标过期快照重建 | R3, R5 |
| A31 | Agent 发现链路与真实对照验证 | R3 验证离线 `skill`/`schema`、无权拒绝与基础真实 Agent 联测（误目标/撤权/续等）；完整模型成本对照移至 R5 可选 | R3(基础), R5(可选成本) |
| A32 | 双连接吞吐、输入模式一致性、图像分片与慢端压测 | 延迟模式通知时权威端编码仍一致；图像分片与慢订阅不阻塞输入/停止与 PTY 排水；1/10/100 终端内存与句柄有界 | R0(基线), R2(双连接), R5, R6 |

### 17.2 主要延后项索引（按领域，P2 / P3）

| 领域 | 级别 | 主题与边界 |
| --- | --- | --- |
| 恢复 | P3 | Terminal History 恢复与 Agent 原生 Session 任务恢复 |
| Provider | `[不确定]` | Local 与 Service 在线无缝热迁移 |
| 便携与数据 | P2 | Windows 便携 ZIP 渠道、可移动介质热拔插保护与便携/安全数据策略 |
| Terminal 与通知 | P3 | Codex 终端滚动条、搜索穿透/快捷键回归、Windows 任务栏注意力精确消退 |
| 扩展与 Agent | P3 | Pet、独立 AI Reviewer、精选 MCP 官方可选扩展 |
| Workspace | P3 | 手动 Group 管理 UI 与「按活动 Pane 归属仓库」可选开关 |
| 视觉与动效 | P3 | 点阵/线性备选动效与 LUMEN 物理阻尼引擎 |
| CLI | `[不确定]` | 无 PTY 纯管道进程与通用异构 Batch |
| 远程 | P3 | 远程并行辅助通道（双 SSH/QUIC）、手机/平板远控与 Web/中继 |
| 分发与更新 | P1/P3 | macOS 公证静默自更新、Linux DEB/RPM 官方源、便携自更新及 winget/Homebrew/npm |
