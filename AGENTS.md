# AGENTS.md

## 1. 项目概述

Loomterm 是面向开发者、终端重度用户及 AI Coding Agent 工作流的原生 Terminal Workspace。
项目基于 ELYTerminal 二次开发，优先复用成熟实现。

产品追求高性能、高可用、低资源占用、可扩展和跨平台。
默认入口使用独立的 Client–Daemon 架构。
以产品需求、源码证据和性能测量决定方案，控制工程复杂度。

## 2. 项目阅读入口

开始工作前，阅读与任务相关的正式设计和实际源码。

- [文档入口](docs/README.md) 提供面向用户与贡献者的公开文档导航。
- 本地 `docs/AGENTS.md` 定义 Agent 侧文档维护规范、项目记录与重要文档变更规则（Git 忽略，按路径直接读取）。
- [Architecture](docs/zh_cn/architecture.md) 记录正式架构。
- [Design](docs/zh_cn/design.md) 记录正在讨论、待确认或已批准且尚待实施的详细设计。
- [ADR](docs/zh_cn/adr/README.md) 按功能模块记录现行关键产品与架构决策。
- [Upstream](docs/zh_cn/upstream.md) 记录来源、依赖和构建基线。
- [TODO](docs/zh_cn/todo.md) 记录用户确认的未来功能。

本地 `docs/maybe-todo.md` 仅用中文记录尚不确定的远期设想。
`docs/AGENTS.md` 是 Agent 侧文档维护规范，`docs/handoff.md` 是规划侧交接书，`docs/quick-look.md` 是执行侧报告，`docs/clear.md` 是工程清理 SOP，`docs/release.md` 是本地中文发行 SOP。以上本地文件均由 Git 忽略，不入仓，对话中可按路径直接读取。
英文技术文档位于 `docs/en_us/`。根目录 README 提供项目介绍及开发入口。

## 3. 技术栈

- Rust 1.100.1，Edition 2024。
- ELYTerminal 0.2.8 为功能和依赖基线。
- GPUI 0.3.0 与 Ely 共用一套类型。根 Workspace 统一固定 ELY 的核心、三个桌面后端和 D3D11 补丁。
- Ely-GPUI-Components 为主要组件库。
- Alacritty Terminal 0.26.0 提供终端状态及 EventLoop，VTE 0.15.0 解析终端协议。
- 保留 ELY 的 Terminal Engine 和 VTE Fork。
- Windows 使用固定的 bundled ConPTY。

Windows MSVC 为首选，GNU / MinGW 为后备。
Windows 优先开发，同时保持 macOS/Linux 的平台边界。
依赖版本及固定提交见 `Cargo.toml`、`Cargo.lock` 和 [Upstream](docs/zh_cn/upstream.md)。
依赖升级以实际需求和兼容性验证为依据。保留单一兼容的 GPUI Runtime。

## 4. 核心架构

正式架构以 Architecture 为准，实际状态以源码为准。

正式运行结构

- 独立用户级 Daemon 管理工作 Terminal、PTY、进程资源及共享状态。
- 原生 GPUI Client 管理 GUI、交互、绘制及桌面资源。
- 单活动 GUI Client、单主窗口，可打开辅助窗口。
- 支持多个 CLI RPC 调用、Control CLI、JSON RPC、Events 及无 GUI 创建 Terminal。
- Client 默认 Detach，Daemon 保留工作 Terminal。
- Daemon 按需启动，无工作负载时空闲退出。
- 保留 Windows 系统默认 Terminal 能力。

Domain

- Workspace 是根容器。
- Tab 可独立存在，也可属于 Tab Group。
- Tab 包含 Split Layout 和 Pane。
- Pane 为通用内容容器，与 TerminalView、Terminal Runtime 分离。
- 上游 Session 的产品语义是 Tab，源码名称随实际重构逐步调整。

按源码依赖拆分可独立验收的 Feature。

## 5. 源码导航

- `src/main.rs`、`src/lib.rs` 是应用入口与模块组织。
- `src/app.rs`、`src/app/` 管理应用及窗口生命周期。
- `src/remote_gui/workspace.rs` 管理正式 Client Workspace，`src/workspace.rs` 提供进程内对照入口。
- `crates/daemon/src/workspace.rs` 及其子模块管理共享布局、分组与持久化。
- `crates/runtime/src/term/pty.rs` 及其子模块管理 PTY、Term、EventLoop 和退出。
- `crates/runtime/src/term/` 提供 Unix PTY、Shell Integration、协议、状态和逻辑图形。
- `src/term/view.rs`、`src/term/view/` 提供 TerminalView 与事件消费。
- `src/term/frame.rs`、`src/term/paint.rs` 及其子模块提供渲染数据和绘制。
- `src/term/graphics.rs` 管理 Kitty Graphics 的 Client 纹理。
- `src/term/input.rs`、`src/term/keys.rs` 及子模块处理键盘和 IME。
- `src/term/pointer.rs`、`src/term/wheel.rs` 处理鼠标和滚动。
- `src/term/clipboard.rs`、`src/term/clipboard/` 实现终端剪贴板协议。
- `assets/shell-integration/` 存放 Shell Integration 脚本。
- `src/control.rs` 是现有程序化控制入口。
- `crates/daemon/src/handoff.rs`、`crates/daemon/src/server/windows_handoff.rs` 处理 Windows 系统 COM Handoff 和 Daemon 接管。
- `src/files.rs`、`src/git.rs` 及其子模块提供 Files 与 Git Panel。
- `src/settings/`、`src/themes/` 管理配置及主题。
- `src/i18n/`、`src/keymap.rs` 管理本地化及快捷键。
- `src/pet.rs`、`src/blur.rs` 及其子模块管理宠物窗口和平台视觉效果。

`assets/` 存放资源，`vendor/` 存放固定第三方代码及资源。
`scripts/` 提供构建、测试与打包入口，`tests/`、`examples/` 提供独立验证。
`packaging/` 提供各平台打包配置。

## 6. 代码规范

- 用明确的命名、类型和职责表达实现意图。
- 保持模块和函数集中、简洁。手写源码原则上不超过 500 行。
- 保留 Unsafe、FFI、锁顺序、资源所有权和非显然行为的必要注释。
- 报错时指明失败对象及原因。关键生命周期和状态变化应有适当日志。
- 高频路径避免多余日志、分配、复制和同步。
- 优先复用现有实现，按需引入抽象，删除本次改动遗留的无用代码。
- 保留第三方版权、许可证和有价值的上游注释。
- 普通 GUI 使用 Ely Theme 及现有布局规则。界面文本同步更新中英文 I18n Catalog。
- 保持终端协议、IME、宽字符和平台行为正确。
- 涉及并发及生命周期时，明确所有者、回收顺序和完成条件。
- 实现前检查调用链、平台条件编译、Feature Flags、锁顺序和状态一致性。
- 优先改善算法与资源使用，关注复杂度、重复扫描、复制、分配和错误处理。

## 7. 构建与验证

使用 `rust-toolchain.toml` 指定的工具链和锁定依赖。
在 Windows 的仓库根目录运行正式 MSVC 检查。

```powershell
./scripts/loomterm-msvc.ps1 -Action All
cargo fmt --all -- --check
```

使用 `-Action Check|Build|Test|Clippy` 按需运行单项，必要时用 `-RustBin` 指定工具链。
用 `cargo test --locked -p loomterm-runtime` 独立验证 Runtime。默认入口和进程内对照的 Smoke 命令见[开发指南](docs/zh_cn/develop.md#原生验收)。
Linux 和 macOS 参考[开发指南](docs/zh_cn/develop.md)。发布前核对继承的外部目标配置。

按风险选择验证深度，复用测试和 Smoke。验证深度不自动授予合并权限。

- V1 静态审查、格式、差异、链接与引用检查。涉及代码至少运行针对性 `cargo check`。
- V2 相关 crate 编译、格式、Clippy、单测和 INV-01 依赖闭包检查。无头成员由 Workspace 自动纳入门禁。首次入仓时核对依赖约束。
- V3 在隔离的 `LOOMTERM_ROOT` 下验证真实子进程、PTY、IPC 与负向路径。
- V4 真实平台专项实验、故障注入、资源与性能观测，核对阶段候选四平台 CI gate。R0 专项原型不代表产品验收。
- V5 Release 构建、真实 Windows 桌面隔离人工审查及安装、升级、卸载全链路验收。

执行要求

- 按风险选取可重复的测试，完成本地审查和验收后集中推送候选，减少重复 CI。
- Ready PR 执行所需 CI。构建相关候选验证 Windows x64、Windows ARM64、Linux x64 和 macOS ARM64。
- Windows x64 MSVC 本地及远端 CI 是构建相关变更的合并门槛。其他平台例外须在合并前说明并获用户许可。
- 阶段里程碑通过 PR 或 `gh workflow run ci.yml --ref stage/rN -f scope=headless` 复核四平台。纯无头改动验证格式、INV-01、无头 Clippy 和测试。其他代码改动使用 `scope=full` 覆盖整个 Workspace 和构建，阶段收口必须再跑一次 full。打包改动加 `-f package=true`，Linux 打包按需手动触发。
- 托管 Runner 未分配、零步骤取消且注解确认容量不足时，自主执行 `gh run rerun <run-id> --failed -R Mahjong404/Loomterm`，同一 Head 最多 5 次，连续重跑间隔约 20–25 分钟。已分配 Runner 的临时网络或平台故障最多重跑 2 次。记录每次原因、链接和结果，仍失败则报告阻塞。真实缺陷按授权诊断修复，禁止用重跑掩盖。
- 隔离副本、测试数据与临时构建放在主仓 `target/runs/<run-id>/`。相同工具链优先显式设置 `CARGO_TARGET_DIR` 复用主仓 `target/msvc`，未指定时 MSVC 脚本默认使用当前仓库的同名目录。共享同一缓存时串行编测，测试结束前保持源码与依赖不变。系统临时目录仅放短小临时文件，用后即删。
- 改动系统注册、Explorer 或 PATH 的测试须在隔离环境运行或获得明确授权。
- 保持基线和新实现的性能测试条件可比。
- 报告影响验收的失败、限制和未执行项。

## 8. Git 工作流

`origin` 指向 `Mahjong404/Loomterm`，`upstream` 指向 `ELY-Open-Source/ELYTerminal`。
`main` 是正式集成分支。普通功能从最新 `main` 建立 `features/<name>`，按 GitHub Flow 经 PR、CI 和 Merge Commit 回到 `main`。

- 重构每阶段从最新 `main` 建立 `stage/rN`，禁止强推。完成本地验收后可直接推进细粒度提交、合入本地小分支或使用阶段内 PR。提交保留精简英中双语说明。
- 保持 `main` 保护。阶段汇总 PR 从 `stage/rN` 合入 `main` 前必须通过完整四平台 CI（`scope=full`、`package=true`）、`CI gate` 和 `linux-packages.yml`，使用完整英中双语 Merge Commit，说明交付范围、用户影响、验证、限制与回退方式。须取得用户明确许可。
- PR 合并前说明实现、用户可感知变化、当前候选的本地和远端验收、限制以及重要文档变更，按用户已明确的授权和放行条件执行，保留指定确认节点。
- 授权批次内的 GUI、输入、绘制和滚动变更自主完成隔离验证与集成。保留 Windows 原生候选和验收证据，批次或阶段结束后统一提交审查，中途不等待人工目检。阶段合入 `main` 与发行候选仍须用户明确许可。
- 新提交与合并标题优先使用 Conventional Commits。Tag、发行说明和记录归属遵循 `docs/AGENTS.md` 的「项目记录」章节（公开概览见[项目记录](docs/README.md#项目记录)）。
- 合并前核对 PR Head、base 和 CI。合并后同步本地 `main`，确认提交与文件树已合入，清理本地与远端已合并分支，包括 `stage/rN`。
- 远端操作优先使用 GitHub connector。保留本地提交 SHA 时沿用已授权的真实 Windows Git 工作流。
- 保留用户已有改动。凭据、私有数据、构建产物和临时报告留在本地。

## 9. 文档管理

修改、移动、创建或删除 `docs/` 文件前，先阅读 `docs/AGENTS.md`。
交付时按 `docs/AGENTS.md` 的「重要文档变更」规则，在会话回复和 Quick Look 显著告知。
优先维护现有章节，中文优先，英文同步技术语义。普通实现变更由 Git Commit 记录。

- Architecture 描述正式设计，Design 记录当前详细设计。
- ADR 按大模块分功能维护在 `docs/zh_cn/adr/` 与 `docs/en_us/adr/`，只保留现行决策并在被替代时一句话注明演进关系；Upstream 记录来源及兼容性。
- TODO 只记录用户确认的未来功能，新增或补充内容须经同意。`docs/maybe-todo.md` 由 Git 忽略，除语言和收录范围外遵循 TODO 维护规则。
- `docs/AGENTS.md` 记录 Agent 侧文档维护规范，`docs/handoff.md` 由规划侧每轮覆盖（执行侧只读），`docs/quick-look.md` 由执行侧每轮覆盖，`docs/clear.md` 与 `docs/release.md` 为本地 SOP。以上文件均留在本地，不入 Git，Agent 按路径直接读取即可。
- 在 Gemini `/plan` 模式下，批准前不改仓内文件，但 Plan Artifact 须显式列出「文档同步清单」（覆盖 `design.md`、`adr/`、`architecture.md`、`todo.md`、`release.md` 与 `handoff.md`）。方案批准后：若为纯规划或派单给 Codex 执行，立即将定稿设计落盘到 `docs/{zh_cn,en_us}/design.md`、已拍板决策归入对应 `adr/` 模块、延期项记入 `todo.md`、交接基线写入 `docs/handoff.md`；若由本会话直接实施，则在验收收口时同步更新 `architecture.md`、对应 `adr/` 模块、清理 `design.md` 已完成专题并补充 `todo.md`。
- 新增独立技术文档须经用户同意。文档直接陈述设计、证据及影响。

仅在长期开发规范、核心技术栈、主要源码结构、常用构建或阅读入口、Git 工作流变化时更新本文件。

## 10. Agent 工作方式

- 先理解任务、源码和正式设计，再确定可独立验证的变更。
- Agent 自行执行诊断、测试和取证。需要权限时申请具体操作，用户负责产品决策与人工体验审查。
- 修复前沿调用链核对状态与所有权，明确假设、证据、证伪实验、预期结果及回滚方式。
- 重大产品语义、架构约束及功能范围变更与用户确认。
- 优先保障性能、可用性和资源占用，按当前需求推进。
- 代码、验收和必要文档齐备后及时集成。
- 对授权内可逆、无损的常规工作自主推进，包括无冲突 PR 更新、隔离验证、格式、Lint、编译与测试修复，以及 第 7 节 允许的 CI 重跑。
- 仅在不可回滚或高风险外部与系统操作、首次审阅设计或二次编排发现实质矛盾或高风险、最终交付门禁（阶段入干、发行候选）停下确认。指出证据、影响和可选方案。
- 先读规划侧的 `docs/handoff.md`。将详细核查、实验记录、基线表、提交与 PR、CI 链接和重跑、验收结果、限制、重要文档变更与下一步覆盖写入 `docs/quick-look.md`。聊天只报核心状态、异常或待裁决项、重要文档变更摘要和报告链接。
- 每次里程碑验证后及阶段收口前，优雅停止本轮测试进程及其子进程，核实无残留的 `loomterm*` 或挂起的 Shell。确认路径及归属后回收不再使用的副本和临时构建，仅保留必要的轻量日志与 JSON 证据至阶段合干。空间维护参见 `docs/clear.md`。
