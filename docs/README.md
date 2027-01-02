# Loomterm 文档 / Documentation

[中文](#中文) · [English](#english)

## 中文

| 文档 | 内容与用途 |
| --- | --- |
| [架构](zh_cn/architecture.md) | 正式架构和当前实现边界。 |
| [当前设计](zh_cn/design.md) | 正在讨论、待确认或已批准且尚待实施的详细技术设计。 |
| [ADR](zh_cn/adr/README.md) | 按大模块分功能记录现行重要架构与产品决策的背景、理由、权衡和影响。 |
| [上游](zh_cn/upstream.md) | 来源、固定版本、平台 Fork、本地修改、兼容性和许可证。 |
| [未来功能](zh_cn/todo.md) | 按功能组织的用户已确认设想及明确延期的产品缺陷。 |
| [安装](zh_cn/install.md) / [功能](zh_cn/features.md) / [快捷键](zh_cn/keys.md) / [开发](zh_cn/develop.md) | Loomterm 当前安装与卸载、用户功能、默认快捷键、开发构建和验收指南。 |

正式技术文档在 `zh_cn/` 和 `en_us/` 中使用相同文件名并保持技术语义同步；项目简介与快速开始见根目录中英文 README。

### 项目记录

- Git Commit 保存精确变更。功能分支通过 GitHub Flow 经 PR、CI 和 Merge Commit 合入 `main`，新提交与合并标题优先使用 Conventional Commits（如 `feat`、`fix`、`perf`、`refactor`、`docs`、`test`、`build`、`ci`、`chore`）。
- PR 记录交付内容、设计、用户影响、审查、验收、限制及关联 Issue；Issue 记录复现、讨论和跟踪结果。
- 正式版本按 SemVer 命名，`vX.Y.Z` Tag 固定实际发布的提交；发布后保留 Tag 和资产，修复通过新版本交付。
- [GitHub Releases](https://github.com/Mahjong404/Loomterm/releases) 是正式用户更新日志的权威来源，中英文 Release Notes 依据相邻 Tag 的实际变更与相关 PR、Issue 编写，不并行维护手工 CHANGELOG。

### 界面问题截图

提交界面或交互体验 Issue 时请附实际问题截图（动态问题可补充录屏或连续截图），并说明复现步骤、运行环境和预期行为。上传前请检查并移除私人信息、凭据及其他敏感数据，优先使用 GitHub Issue 原生图片附件。暂时无法获取真实截图时可标记「截图待补充」，复现后再更新。

## English

| Document | Scope |
| --- | --- |
| [Architecture](en_us/architecture.md) | Adopted architecture and current implementation boundaries. |
| [Active design](en_us/design.md) | Technical designs under discussion, awaiting approval, or approved for implementation. |
| [ADR](en_us/adr/README.md) | Context, rationale, tradeoffs, and consequences of active architectural and product decisions, organized by functional module. |
| [Upstream](en_us/upstream.md) | Provenance, version pins, platform forks, local patches, compatibility, and licenses. |
| [Future features](en_us/todo.md) | User-confirmed ideas and explicitly deferred product defects, grouped by function. |
| [Install](en_us/install.md) / [Features](en_us/features.md) / [Keys](en_us/keys.md) / [Development](en_us/develop.md) | Current Loomterm installation and removal, product features, default shortcuts, and development build and acceptance guides. |

Formal technical documents use matching filenames and synced technical semantics across `zh_cn/` and `en_us/`. See the root English and Chinese READMEs for project overview and quick start.

### Project records

- Git commits record exact changes. Feature branches follow GitHub Flow through PRs, CI, and merge commits into `main`, preferring Conventional Commits for new commits and merge titles (`feat`, `fix`, `perf`, `refactor`, `docs`, `test`, `build`, `ci`, `chore`).
- Pull requests record what shipped, its design, user impact, review, validation, limits, and related issues. Issues record reproduction, discussion, and resolution.
- Releases follow SemVer with `vX.Y.Z` tags identifying the release commit. Published tags and assets stay intact, and fixes ship in new versions.
- [GitHub Releases](https://github.com/Mahjong404/Loomterm/releases) is the authoritative user-facing changelog, written in English and Chinese from the changes between consecutive tags and their PRs and issues without a separate manual CHANGELOG.

### Screenshots for interface issues

Attach a screenshot of the actual problem (or a short recording for transient issues) when filing UI or interaction issues, along with reproduction steps, environment, and expected behavior. Remove private information, credentials, or sensitive data before uploading, and prefer native GitHub Issue image attachments. If a capture is unavailable initially, mark it as pending and attach it once reproduced.
