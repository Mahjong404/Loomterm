# Loomterm 文档 / Documentation

[中文](#中文) · [English](#english)

## 中文

| 文档 | 内容与更新时机 |
| --- | --- |
| [架构](zh_cn/architecture.md) | 正式架构和当前实现边界。架构决策生效时更新对应章节。 |
| [当前设计](zh_cn/design.md) | 正在讨论、待确认或已批准且尚待实施的详细技术设计。落地后及时移入 Architecture 和 ADR，并清除已完成的专题。 |
| [ADR](zh_cn/adr.md) | 按架构层级和功能记录重要决策的背景、理由、权衡和影响。决策替换时注明关系。普通源码变更由 Git 提交记录。 |
| [上游](zh_cn/upstream.md) | 来源、固定版本、平台 Fork、本地修改、兼容性和许可证。依赖与工具链变化时更新。 |
| [未来功能](zh_cn/todo.md) | 按功能组织的用户已确认设想及明确延期的产品缺陷，维护规则见该文档。 |
| [安装](zh_cn/install.md) / [功能](zh_cn/features.md) / [快捷键](zh_cn/keys.md) / [开发](zh_cn/develop.md) | Loomterm 当前安装与卸载、用户功能、默认快捷键、开发构建和验收。 |
| `zh_cn/quick-look.md` | 本地即时报告。每次覆盖当前内容，会话回复给出文件路径。Git 忽略各语言目录中的报告。 |
| `clear.md` | 本地工程空间维护 SOP 入口，由专门的清理会话维护。Git 忽略此文件。 |

编辑 `docs/` 前，先读本页，再查找已有文档及对应章节或条目。优先更新现有内容，重叠内容合并到职责对应的文档。移动或删除重复、失效内容时一并修正引用。正式技术文档在 `zh_cn/` 和 `en_us/` 中使用相同文件名。先写中文，同次更新英文的技术语义、状态和链接。项目简介和开发入口放在根目录中英文 README。

新增独立技术文档需用户批准。申请时说明文件名、用途、大致结构、独立成文的理由，以及现有文档为何不足。按已有职责维护正常 Feature、Bug 和验证记录，使用 Git 记录普通实现变更。仍有价值的上游信息归入对应文档。历史文档通过 Git 查询。

直接写设计、证据、实现和影响。区分正式决策、候选设计和当前状态。省略自证、写作过程和重复辩护。记录影响验收或便于复现的命令、结果和限制。

### 项目记录

- Git Commit 保存精确的变更。功能通过 GitHub Flow 和 Squash and Merge 交付。新 Squash 提交优先使用 Conventional Commits，例如 `feat`、`fix`、`perf`、`refactor`、`docs`、`test`、`build`、`ci`、`chore`。保留既有提交历史。
- PR 记录交付内容、设计、用户影响、审查、验收、限制及关联 Issue。Issue 记录复现、讨论和跟踪结果。
- 正式版本按 SemVer 命名，`vX.Y.Z` Tag 固定实际发布的提交。发布后保留 Tag 和资产，修复通过新版本交付。
- [GitHub Releases](https://github.com/Mahjong404/Loomterm/releases) 是正式用户更新日志的权威来源。根据相邻 Tag 的实际变更和相关 PR、Issue，筛选用户关心的变化，编写中英文 Release Notes。目前不并行维护手工 CHANGELOG。

### 重要文档变更

交付时在会话回复中用“重要文档变更”小节显著告知对 `architecture.md`、`adr.md`、`design.md`、`todo.md` 的实质性变更，包括条目的新增、修改、删除、合并、移动和替换。逐项写明文档、变更性质、主要内容、对当前设计和后续开发的影响，并链接对应文档。中英文可合并汇报。四类文档均无实质性变化时简洁说明。

在 Quick Look 也保留独立的“重要文档变更”小节。项目阶段、交付、实现、本地验收、各平台 CI、PR 状态、审查入口、性能、问题和下一步按本轮实际需要组织。性能数据附负载、构建模式和测量口径。会话回复与 Quick Look 各自包含告知，重大设计及 TODO 变更仍须事先获得原规则要求的授权。

工程变更通过 GitHub Flow 和 Squash and Merge 交付。构建相关候选在 Ready PR 中接受多平台 CI，文档候选采用轻量检查。合并前报告最终候选的实现、CI 和验收限制，并等待用户许可。涉及可感知交互时，在用户 Windows 桌面打开隔离数据的实际构建供审查。PR 承载工程变更说明，Quick Look 仅更新当下状态。

### 界面问题截图

用户提出的界面或交互体验 Issue 须附实际问题截图。优先使用用户原图，也可在本地实际构建中复现后截图。动态问题可补充录屏或连续截图。随 Issue 记录复现步骤、环境和预期行为。

检查附件中的私人信息、凭据及敏感数据，移除与问题无关的内容。优先使用 GitHub Issue 原生图片附件，将截图留在 Issue 中。暂时无法获取真实截图时，标记“截图待补充”，在实际复现后更新。仅使用真实问题画面的截图。

## English

| Document | Scope and when to update |
| --- | --- |
| [Architecture](en_us/architecture.md) | Adopted architecture and current implementation boundaries. Update the relevant section when an architectural decision takes effect. |
| [Active design](en_us/design.md) | Technical designs under discussion, awaiting approval, or approved for implementation. After implementation, move the adopted boundaries into Architecture and durable rationale into ADR. Remove completed topics. |
| [ADR](en_us/adr.md) | Context, rationale, tradeoffs, and consequences of significant decisions, grouped by architecture and feature. Record supersession when it matters. Git commits carry ordinary implementation changes. |
| [Upstream](en_us/upstream.md) | Provenance, version pins, platform forks, local patches, compatibility, and licenses. Update when dependencies or toolchains change. |
| [Future features](en_us/todo.md) | User-confirmed ideas and explicitly deferred product defects, grouped by function and maintained under the rules in that document. |
| [Install](en_us/install.md) / [Features](en_us/features.md) / [Keys](en_us/keys.md) / [Development](en_us/develop.md) | Current Loomterm installation and removal, product features, default shortcuts, and development build and acceptance guides. |
| `zh_cn/quick-look.md` | Local project snapshot. Replace the previous snapshot on each write and link the file from the chat. Git ignores quick-look files in both language directories. |
| `clear.md` | Local workspace cleanup instructions maintained in dedicated cleanup sessions. Git ignores this file. |

Before editing `docs/`, read this page and look for an existing document and corresponding section or entry. Update it first and consolidate overlaps under the responsible document. Fix links when moving or removing duplicate or obsolete content. Use matching filenames in `zh_cn/` and `en_us/` for formal technical documents. Write Chinese first and update the English technical meaning, status, and links in the same change. Keep the project introduction and developer entry points in the two root READMEs.

Ask the user before creating an additional standalone technical document. Give its name, purpose, outline, and reason for a separate file, including why the existing documents are insufficient. Maintain feature, bug, and validation information in the existing documents where applicable. Use Git for ordinary implementation history. Move useful upstream information to the document that owns it. Use Git for older documents.

State the design, evidence, implementation, and consequences directly. Distinguish adopted decisions, proposals, and current implementation. Omit self-assessment, writing process, and repeated justification. Include commands, results, and limitations when they affect acceptance or make the result reproducible.

### Project records

- Git commits record the exact changes. Deliver features with GitHub Flow and Squash and Merge. Prefer Conventional Commits for new squash commits, such as `feat`, `fix`, `perf`, `refactor`, `docs`, `test`, `build`, `ci`, and `chore`. Keep existing history.
- A PR records what shipped, its design, user impact, review, validation, limits, and related issues. An issue records reproduction, discussion, and resolution.
- Releases follow SemVer. Tags use `vX.Y.Z` and identify the actual release commit. Keep published tags and assets intact. Deliver fixes in a new version.
- [GitHub Releases](https://github.com/Mahjong404/Loomterm/releases) is the authoritative user-facing changelog. Use the changes between consecutive tags and their PRs and issues to write English and Chinese notes for users. This project keeps a single release history in GitHub Releases.

### Important document changes

At delivery, give substantive changes to `architecture.md`, `adr.md`, `design.md`, and `todo.md` a prominent “Important document changes” section in the session reply. Cover additions, edits, removals, merges, moves, and replacements. Name each document, describe the type and substance of the change, explain its effect on current design and future work, and link the document. Report paired translations together. State briefly when all four are substantively unchanged.

Give Quick Look its own “Important document changes” section. Organize project stage, delivery, implementation, local acceptance, per-platform CI, PR status, review access, performance, issues, and next work as the task warrants. Describe workload, build mode, and measurement boundaries for performance results. Include the notice in both places. Existing approval requirements for major design changes and TODO entries still apply.

Use GitHub Flow and Squash and Merge. A ready PR runs multi-platform CI for build changes and lightweight validation for documentation. Before merging, report the final candidate's implementation, CI results, and acceptance limits, and wait for the user's approval. For changes to user-facing interaction, open the actual build with isolated data on the user's Windows desktop for review. Keep the engineering change description in the PR and the current status in Quick Look.

### Screenshots for interface issues

Attach a screenshot of the actual problem to interface or interaction issues raised by the user. Prefer the user's original image or reproduce the problem in a local build and capture it there. Add a recording or a sequence of screenshots for transient issues when helpful. Record the reproduction steps, environment, and expected behavior.

Review attachments for private information, credentials, and other sensitive data. Remove anything unrelated to the issue. Prefer native GitHub Issue image attachments and keep the screenshots with the issue. If a capture is unavailable, mark it as pending and attach it after reproducing the issue. Use captures of the actual problem.
