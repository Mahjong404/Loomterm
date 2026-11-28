# Loomterm implementation design

[简体中文](../zh_cn/design.md) · English

[Architecture](architecture.md) records the approved design and product constraints. This page defines how to move from the in-process implementation to the Daemon and Client, and what each feature must demonstrate.

## Current source boundaries

| Responsibility | Current implementation | Migration boundary |
| --- | --- | --- |
| Work process, PTY, and grid | `term/pty` launches through `term/unix` or the pinned Windows ConPTY. The Alacritty EventLoop thread owns the raw PTY and parser and operates on one shared, locked Term. The GUI holds `Pty`, whose Drop requests shutdown. Windows Adopt uses the same event loop and holds the launcher handle. | Retain the EventLoop, TTY, Term, and parser pipeline. Establish an independent owner of the work resources in-process first, then let the Daemon stop and await the worker. |
| Terminal protocol and metadata | `Tapped` reads title, folder, prompt, status, and input mode before VTE. `TerminalView::pump` consumes `PtyEvent`. The view writes protocol replies, aggregates state, and handles notifications and clipboard interactions. | Move queries that the runtime can answer first, followed by ordered metadata, colors, and maintenance scheduling. GPUI provides desktop notifications and clipboard consent. The Daemon handles protocol semantics and timeouts. |
| Scrollback and graphics | `view/events` compacts history after output and scrolling become idle. `graphics` holds logical images, placements, and animation. The view ticks animation during painting and manages RenderImage. | Move compaction and logical animation to the runtime. Preserve `term → graphics` lock order. Keep RenderImage, fonts, and GPU caches in the Client. |
| Layout, data, and controls | `workspace`, `sessions`, and `settings` manage panes, groups, restoration, and writes inside GPUI. Local `control` requests also reach the Workspace. | Reuse Split, windows, Files, Git, settings, input, and drawing. Move shared entities and single-writer persistence into the Daemon. Use the same control boundary for the Control CLI. |
| Windows system handoff | `defterm/com` receives COM Handoff. It reaches a GUI Pane via `defterm`, `app`, and `pty::adopt`. | Keep the Handoff and Adopt implementations. Use real system activation to validate initial ownership, synchronous callbacks, early launcher exit, and GUI activation. |

Reuse shell integration, bundled Windows ConPTY, Unix PTY, Alacritty/VTE, GPUI Frame/Paint, and platform adapters. Establish module dependency direction within the existing Cargo package first. Introduce a separate compilation boundary when the Daemon's dependencies require it. Keep one runtime implementation.

The preflight's headless ConPTY query and exit cases can become runtime acceptance tests. Reuse its Job lifecycle, abnormal client exit, reconnect, and Kitty painting methods. The existing `through_conpty` tests already exercise a real terminal without a GPUI Application. The former Loomterm runtime registry, same-user IPC, and slow-client constraints inform the design. Herdr, Ghostty, and the old TUI remain in the legacy history.

## Feature sequence and acceptance

| Feature | Dependencies and scope | Independent acceptance |
| --- | --- | --- |
| Git and engineering baseline | Establish main on the new Loomterm's inherited ELYTerminal history. Close confirmed legacy architecture PRs and remove their branches. Consolidate docs and the MSVC build entry point. | Local and remote main agree and descend from the pinned upstream commit. MSVC validation and native smoke are reproducible. |
| Core Terminal Runtime replies | Start from the baseline. Have `Pty` handle `Event::PtyWrite` and `Event::TextAreaSizeRequest` using the existing EventLoop. Update dimensions along the current resize path, including changes limited to cell pixels. The view continues to consume UI events. | A real ConPTY child receives DA and character/pixel size replies without a GPUI event pump, including after resize. Existing Kitty and clipboard protocol tests and the GUI smoke pass. |
| Runtime ownership and shutdown | Build on core replies. Extract settings snapshots, ordered title/folder/status, theme-color queries, and scrollback maintenance. Establish who initiates stop and waits for the worker. Keep explicit requests for desktop interactions. | Launch, write, read, and observe exit without an App. Explicit stop reclaims the work process. Scrollback compacts after idle and survives new output. Color and CLI reads pass regression checks. |
| User Daemon lifecycle | Requires an independently stoppable runtime. Implement on-demand start, startup serialization, instance identity, explicit stop, and idle exit, then integrate optional login startup. | Preserve real shell state with no GUI and reconnect after normal or forced caller exit. Cover second-instance rejection, startup failure, parent Job constraints, idle exit, and stop cleanup. |
| Local IPC and headless Control CLI | Requires Runtime and Daemon. Establish per-user transport, framing limits, and identity. Implement Terminal creation, reads, writes, exit, and ordered events before layout commands. | Concurrent CLI requests, errors, timeouts, slow readers, subscriptions, and reconnect have defined bounds. PTY drain continues under backpressure. Create and interact with a real shell without a GUI. |
| Surface and native GUI Client | Requires IPC. Feed a bounded full snapshot into ELY Frame/Paint. Connect the single active GUI and Detach, then adapt input, focus, IME, history, selection, and search against the same revision. | Native attach, close, and reconnect observe the same process. Cover CJK, emoji, combining marks, size, terminal modes, input, and selection coordinates. |
| Kitty images and desktop protocols | Requires Runtime and Surface. Sync logical images, placements, and animation. Keep GPU resources in the Client. Adapt clipboard authorization, pending requests, and system notifications. | Cover image creation, replacement, deletion, animation, reconnect, resource limits and cleanup. Verify clipboard consent, denial, and timeout with and without an active Client. |
| Tabs, panes, groups, and persistence | Requires Daemon, control boundary, and GUI Client. Reuse the split model and migrate shared layout, independent IDs, optional grouping, and launch data. Extend Control CLI and Events. | GUI discovers a Terminal created without it. Grouping and splits preserve Terminal identity. Detach preserves work, and restart restores layout and launch data. |
| Windows default-terminal Handoff | Requires Daemon lifecycle and GUI activation. Receive real system COM sessions as Daemon-owned Terminals. | Validate system handoff in an isolated Windows user session, early launcher exit, repeated activation, handle cleanup, and reopening with no active GUI. |
| Reliability, performance, and platform regression | Run focused checks with each feature and integrated checks at the end. Use measurements to decide on surface deltas, scheduling, and cache work. | Compare equivalent workloads for input/frame latency, CPU, memory, GPU, and PTY drain. Exercise long-running workloads, physical Windows keyboard/mouse and IME, and native macOS/Linux behavior. |

Develop each feature from the active `main`. After it passes acceptance, review the diff, update the relevant docs, merge and sync, then advance to dependent features.

## Core reply boundary

Alacritty emits queries through its Listener while it holds the Term lock and parses output. The proposed Listener queues replies through the existing EventLoop input channel and reuses the PTY write path. Update the reply dimensions in `Pty::resize` under the Term lock so the Listener can answer without locking Term again and the initial size, resized grid, and pixel metrics agree. Preserve delivery order for the remaining listener events. Color and desktop requests continue through the existing View adapters.

Extend the existing `through_conpty` child test. The test observes title and exit events, while the child reads back and verifies replies. Cover startup size, grid resize, and a pixel-only resize. The existing test driver manually replies to size requests.

## Open implementation decisions

- Validate Daemon endpoint ACLs, readiness, and instance identity with the lifecycle and IPC features. Candidates include Windows Named Pipe and Unix Domain Socket.
- The idle condition in [Architecture](architecture.md) requires an empty Terminal, task, and Client set. Determine the timeout from startup cost and resident resources.
- Use saturated PTY drain, reconnect, and current viewport visibility to evaluate surface encoding and queue capacity. Start with a bounded full snapshot.
