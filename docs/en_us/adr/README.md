# Loomterm Architecture & Product Decision Records (ADR)

[简体中文](../../zh_cn/adr/README.md) · English

This directory records Loomterm's currently active architectural and product decisions by functional module, covering context, rationale, tradeoffs, and operational boundaries.

## Module index

| Module | Scope |
| --- | --- |
| [Platform and upstream](platform-and-upstream.md) | ELYTerminal native baseline, single GPUI type system and patches, Windows MSVC toolchain, and `loom-platform` FFI boundaries |
| [Terminal runtime and protocols](terminal-runtime.md) | Standalone `loomterm-runtime` compilation, PTY channel protocol replies and teardown, OpenConsole handshake, value config, metadata aggregation, idle history maintenance, and minimal protocol extensions |
| [Dual hosting, lifecycle, and persistence](host-and-lifecycle.md) | Per-user Daemon and local endpoints, Windows service vs. process independence, Local/Service exclusivity and mode switches, environment identity and recovery, Windows Handoff and tray |
| [IPC, authority, and collaboration](ipc-and-authority.md) | Three-state principal origin and management access, dual control/media connections and bounded event journals, request deduplication, write ordering and revocation barriers, approvals, Agent facts, and read receipts |
| [Desktop workspace, rendering, and UX](desktop-and-ui.md) | Workspace/Tab/Split/Pane separation, viewport paging and pixel/animation budgets, Winc card frame with layered glass, motion and Agent styles, auxiliary Settings window, and read-only Files/Git panels |
| [Packaging, updates, and release boundaries](packaging-and-updates.md) | Workspace and four-platform packaging boundaries, Windows whole-package transactional updates and rollback, macOS/Linux update guidance, and release acceptance boundaries |

## Maintenance rules

- **Organize by module, not by stage**: Add new decisions directly to the responsible module instead of appending stage (`R0–R6`) or version sections.
- **Keep active decisions current**: When a decision is superseded, replace it with the active decision and note the supersession concisely in one sentence; Git preserves historical revisions.
- **Keep translations in sync**: Maintain matching filenames and technical semantics across `docs/zh_cn/adr/` and `docs/en_us/adr/`.
- **Boundary with adjacent docs**: Keep pending designs in [Active design](../design.md), adopted system boundaries in [Architecture](../architecture.md), and ordinary implementation details in Git commits.
