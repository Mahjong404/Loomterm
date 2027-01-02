# Loomterm 文档 / Documentation

[中文](#中文) · [English](#english)

## 中文

| 文档 | 内容与更新时机 |
| --- | --- |
| [架构](zh_cn/architecture.md) | 正式架构和当前实现边界。架构决策生效时更新对应章节。 |
| [当前设计](zh_cn/design.md) | 正在讨论、待确认或已批准且尚待实施的详细技术设计。落地后及时移入 Architecture 和 ADR，并清除已完成的专题。 |
| [ADR](zh_cn/adr/README.md) | 按大模块分功能记录现行重要架构与产品决策的背景、理由、权衡和影响，不按开发阶段堆叠；决策替换时一句话注明关系。普通源码变更由 Git 提交记录。 |
| [上游](zh_cn/upstream.md) | 来源、固定版本、平台 Fork、本地修改、兼容性和许可证。依赖与工具链变化时更新。 |
| [未来功能](zh_cn/todo.md) | 按功能组织的用户已确认设想及明确延期的产品缺陷，维护规则见该文档。 |
| [安装](zh_cn/install.md) / [功能](zh_cn/features.md) / [快捷键](zh_cn/keys.md) / [开发](zh_cn/develop.md) | Loomterm 当前安装与卸载、用户功能、默认快捷键、开发构建和验收。 |
| maybe-todo.md | 不确定的远期设想，仅中文维护，Git 忽略。其他维护规则同 [TODO](zh_cn/todo.md)。 |
| handoff.md | 规划侧每轮覆盖任务基线、边界与验收条件。执行侧只读，Git 忽略。 |
| quick-look.md | 执行侧每轮覆盖详细报告、验证记录与下一步。仅留本地，Git 忽略。 |
| `clear.md` | 本地工程空间维护 SOP 入口，由专门的清理会话维护。Git 忽略此文件。 |
| `release.md` | 本地中文发行 SOP（附件白名单、双语 Release Notes 模板、发版门禁与撤回重发流程）。Git 忽略此文件，发版时按路径直接读取。 |

编辑 `docs/` 前，先读本页，再查找已有文档及对应章节或条目。优先更新现有内容，重叠内容合并到职责对应的文档。移动或删除重复、失效内容时一并修正引用。正式技术文档在 `zh_cn/` 和 `en_us/` 中使用相同文件名。先写中文，同次更新英文的技术语义、状态和链接。项目简介和开发入口放在根目录中英文 README。

新增独立技术文档需用户批准。申请时说明文件名、用途、大致结构、独立成文的理由，以及现有文档为何不足。按已有职责维护正常 Feature、Bug 和验证记录，使用 Git 记录普通实现变更。仍有价值的上游信息归入对应文档。历史文档通过 Git 查询。

直接写设计、证据、实现和影响。区分正式决策、候选设计和当前状态。省略自证、写作过程和重复辩护。记录影响验收或便于复现的命令、结果和限制。

### 项目记录

- Git Commit 保存精确的变更。普通功能通过 GitHub Flow 和 Merge Commit 合入 `main`。`stage/rN` 禁止强推，合干后核对提交与文件树，再清理本地与远端已合并的阶段分支。完成本地验收后可直接提交、合入本地小分支或使用 PR，保留精简英中双语说明。里程碑通过 PR 或 `gh workflow run ci.yml --ref stage/rN` 复核四平台，纯无头可选 `-f scope=headless`，收口必跑 `-f scope=full`。阶段汇总 PR 通过全量四平台 CI（`full`、`package=true`）、`CI gate` 与 `linux-packages.yml` 并经用户明确许可，以完整双语 Merge Commit 合入 `main`。新提交与合并标题优先使用 Conventional Commits，例如 `feat`、`fix`、`perf`、`refactor`、`docs`、`test`、`build`、`ci`、`chore`。保留既有提交历史。
- PR 记录交付内容、设计、用户影响、审查、验收、限制及关联 Issue。Issue 记录复现、讨论和跟踪结果。
- 正式版本按 SemVer 命名，`vX.Y.Z` Tag 固定实际发布的提交。发布后保留 Tag 和资产，修复通过新版本交付。
- [GitHub Releases](https://github.com/Mahjong404/Loomterm/releases) 是正式用户更新日志的权威来源。根据相邻 Tag 的实际变更和相关 PR、Issue，筛选用户关心的变化，编写中英文 Release Notes。目前不并行维护手工 CHANGELOG。

隔离副本、测试数据与临时构建统一放在主仓 `target/runs/<run-id>/`。同工具链用 `CARGO_TARGET_DIR` 共享主仓 `target/msvc` 缓存。共享同一缓存时串行编测，测试结束前保持源码与依赖不变。系统临时目录仅放用后即删的小文件。每个里程碑验证后和阶段收口前核实测试进程及子进程全部退出，清理多余副本和构建，仅保留必要的轻量日志与 JSON 证据至合干。

### 重要文档变更

在 `docs/quick-look.md` 与聊天中保留“重要文档变更”。报告逐项记录 `architecture.md`、`adr/`、`design.md`、`todo.md` 的实质变化、性质、影响和链接，双语可合报。聊天仅列核心状态、异常与待裁决项、重要文档变更简报和报告链接。四类均未变时简要说明。重大设计与 TODO 仍遵守原有授权要求。使用 `/plan` 规划时，批准前在计划中列出文档同步清单，批准后按纯规划派单（落盘 `design.md`、`adr/`、`todo.md`、`handoff.md`）或直接实施收口（同步 `architecture.md`、`adr/`、清理 `design.md`）及时更新仓库文档。

执行侧将基线、详细实验和性能口径、提交、PR 与 CI 链接、重跑依据与结果、审查入口、限制和下一步覆盖写入本地报告。按 [AGENTS.md](../AGENTS.md) 自主完成授权内可逆无损的工程工作。仅在不可回滚或高风险外部与系统动作、设计初审或二次编排发现实质问题、指定交付门禁时停下确认。授权批次内自主验证和集成可感知变更，保留 Windows 隔离构建与证据，批次或阶段完成后集中审查，中途不等待人工目检。阶段入干与发行候选仍须明确许可。验证深度不授予合并权限，构建相关 Ready PR 仍跑四平台 CI，文档 PR 走轻量检查。

### 界面问题截图

用户提出的界面或交互体验 Issue 须附实际问题截图。优先使用用户原图，也可在本地实际构建中复现后截图。动态问题可补充录屏或连续截图。随 Issue 记录复现步骤、环境和预期行为。

检查附件中的私人信息、凭据及敏感数据，移除与问题无关的内容。优先使用 GitHub Issue 原生图片附件，将截图留在 Issue 中。暂时无法获取真实截图时，标记“截图待补充”，在实际复现后更新。仅使用真实问题画面的截图。

## English

| Document | Scope and when to update |
| --- | --- |
| [Architecture](en_us/architecture.md) | Adopted architecture and current implementation boundaries. Update the relevant section when an architectural decision takes effect. |
| [Active design](en_us/design.md) | Technical designs under discussion, awaiting approval, or approved for implementation. After implementation, move the adopted boundaries into Architecture and durable rationale into ADR. Remove completed topics. |
| [ADR](en_us/adr/README.md) | Context, rationale, tradeoffs, and consequences of active architectural and product decisions, organized by functional module rather than stage; note supersession concisely. Git commits carry ordinary implementation changes. |
| [Upstream](en_us/upstream.md) | Provenance, version pins, platform forks, local patches, compatibility, and licenses. Update when dependencies or toolchains change. |
| [Future features](en_us/todo.md) | User-confirmed ideas and explicitly deferred product defects, grouped by function and maintained under the rules in that document. |
| [Install](en_us/install.md) / [Features](en_us/features.md) / [Keys](en_us/keys.md) / [Development](en_us/develop.md) | Current Loomterm installation and removal, product features, default shortcuts, and development build and acceptance guides. |
| maybe-todo.md | Tentative long-term ideas, in Chinese only and ignored by Git. Other [TODO](en_us/todo.md) maintenance rules apply. |
| handoff.md | Planning replaces the local brief each round with the baseline, scope and acceptance criteria. Executors only read it. Git ignores it. |
| quick-look.md | Executors replace this local report each round with detailed results, evidence and next steps. Git ignores it. |
| `clear.md` | Local workspace cleanup instructions maintained in dedicated cleanup sessions. Git ignores this file. |
| `release.md` | Local Chinese-only release SOP (asset whitelist, bilingual release notes template, pre-release gates, and republish runbook). Ignored by Git; read directly by path during releases. |

Before editing `docs/`, read this page and look for an existing document and corresponding section or entry. Update it first and consolidate overlaps under the responsible document. Fix links when moving or removing duplicate or obsolete content. Use matching filenames in `zh_cn/` and `en_us/` for formal technical documents. Write Chinese first and update the English technical meaning, status, and links in the same change. Keep the project introduction and developer entry points in the two root READMEs.

Ask the user before creating an additional standalone technical document. Give its name, purpose, outline, and reason for a separate file, including why the existing documents are insufficient. Maintain feature, bug, and validation information in the existing documents where applicable. Use Git for ordinary implementation history. Move useful upstream information to the document that owns it. Use Git for older documents.

State the design, evidence, implementation, and consequences directly. Distinguish adopted decisions, proposals, and current implementation. Omit self-assessment, writing process, and repeated justification. Include commands, results, and limitations when they affect acceptance or make the result reproducible.

### Project records

- Git commits record the exact changes. Use GitHub Flow and merge regular features into `main` with a merge commit. Block force pushes on `stage/rN`. After merging, verify the commit and tree before deleting the merged local and remote stage branches. After local validation, commit directly, integrate a local branch or use a PR with concise English and Chinese summaries. Verify milestones on four platforms by PR or `gh workflow run ci.yml --ref stage/rN`. Use `-f scope=headless` for headless work and always run `-f scope=full` at stage close. A stage PR requires full four-platform CI (`full`, `package=true`), `CI gate`, `linux-packages.yml`, explicit user approval and a merge commit with full English and Chinese descriptions to enter `main`. Prefer Conventional Commits for new commits and merge titles, such as `feat`, `fix`, `perf`, `refactor`, `docs`, `test`, `build`, `ci`, and `chore`. Keep existing history.
- A PR records what shipped, its design, user impact, review, validation, limits, and related issues. An issue records reproduction, discussion, and resolution.
- Releases follow SemVer. Tags use `vX.Y.Z` and identify the actual release commit. Keep published tags and assets intact. Deliver fixes in a new version.
- [GitHub Releases](https://github.com/Mahjong404/Loomterm/releases) is the authoritative user-facing changelog. Use the changes between consecutive tags and their PRs and issues to write English and Chinese notes for users. This project keeps a single release history in GitHub Releases.

Keep isolated copies, test roots and temporary builds under the primary checkout’s `target/runs/<run-id>/`. Share `target/msvc` with the same toolchain via `CARGO_TARGET_DIR`. Serialize builds and tests sharing a cache and keep sources and dependencies stable until tests finish. Use system temp only for small short-lived files. After each milestone and before stage close, confirm all test processes and descendants have exited. Remove unused copies and builds, keeping only essential small logs and JSON evidence until merge.

### Important document changes

Keep an “Important document changes” section in both `docs/quick-look.md` and chat. Record the nature, impact and links for substantive changes to `architecture.md`, `adr/`, `design.md` and `todo.md` in the report. Cover translations together. Limit chat to status, exceptions or decisions, a short document summary and the report link. Say when all four are unchanged. Existing approval rules for major designs and TODO entries still apply. In `/plan` mode, list a document sync checklist before approval; after approval, sync `design.md`, `adr/`, `todo.md`, and `handoff.md` immediately for planning-only handoffs, or update `architecture.md`, `adr/`, and clean completed topics from `design.md` when closing direct implementation.

Executors replace the local report with baselines, experiments, performance conditions, commits, PR and CI links, retry reasons and outcomes, review access, limits and next steps. Follow [AGENTS.md](../AGENTS.md) autonomously for authorized, reversible work that preserves data. Pause for irreversible or high-risk external or system actions, substantive issues discovered during initial design review or replanning, and explicit delivery gates. Validate and integrate user-facing changes autonomously within an authorized batch. Retain the isolated Windows build and evidence for review at batch or stage completion. Do not wait for mid-batch visual approval. Stage merges to `main` and release candidates require explicit permission. Validation levels grant no merge permission. Build-related ready PRs still run four-platform CI. Documentation PRs use lightweight checks.

### Screenshots for interface issues

Attach a screenshot of the actual problem to interface or interaction issues raised by the user. Prefer the user's original image or reproduce the problem in a local build and capture it there. Add a recording or a sequence of screenshots for transient issues when helpful. Record the reproduction steps, environment, and expected behavior.

Review attachments for private information, credentials, and other sensitive data. Remove anything unrelated to the issue. Prefer native GitHub Issue image attachments and keep the screenshots with the issue. If a capture is unavailable, mark it as pending and attach it after reproducing the issue. Use captures of the actual problem.
