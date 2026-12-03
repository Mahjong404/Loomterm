# Loomterm implementation design

[简体中文](../zh_cn/design.md) · English

[Architecture](architecture.md) records the approved design and product constraints. This page defines how to move from the in-process implementation to the Daemon and Client, and what each feature must demonstrate.

## Current source boundaries

| Responsibility | Current implementation | Migration boundary |
| --- | --- | --- |
| Work process, PTY, and grid | `term/pty` launches through `term/unix` or the pinned Windows ConPTY. The Worker owns the EventLoop, raw PTY, and parser. Its control entry point can stop, wait for resources, and join. Windows Adopt uses the same Worker. | Reuse the exit contract and platform PTY paths in the Daemon. |
| Launch and configuration | `term/shell` prepares `Launch` using an explicit script directory. `Pty` takes initial dimensions and a `RuntimeConfig` and accepts live updates. | Headless callers can use the same entry points. SettingsStore persistence and GUI configuration stay in the application. |
| Terminal protocol and metadata | `Tapped` recognizes output before VTE. The Runtime aggregates title, location, shell state, and agent records and answers size, color, and OSC 7501 queries. | Daemon callers supply terminal RGB defaults explicitly. The Client handles desktop notifications and clipboard consent. |
| Scrollback and graphics | The Runtime Worker schedules scrollback maintenance from PTY output and history access. `graphics` holds logical images, placements, and animation. The view ticks animation during painting and manages RenderImage. | Reuse headless history maintenance in the Daemon. Move logical animation later and preserve `term → graphics` lock order. Keep RenderImage, fonts, and GPU caches in the Client. |
| Layout, data, and controls | `workspace`, `sessions`, and `settings` manage panes, groups, restoration, and writes inside GPUI. Local `control` requests also reach the Workspace. | Reuse Split, windows, Files, Git, settings, input, and drawing. Move shared entities and single-writer persistence into the Daemon. Use the same control boundary for the Control CLI. |
| Windows system handoff | `defterm/com` receives COM Handoff. It reaches a GUI Pane via `defterm`, `app`, and `pty::adopt`. | Keep the Handoff and Adopt implementations. Use real system activation to validate initial ownership, synchronous callbacks, early launcher exit, and GUI activation. |

The first Runtime stage passed early shutdown and combined headless acceptance. `loomterm-runtime` provides an independent compilation target around the existing `Pty` entry point, reusing shell integration, bundled Windows ConPTY, Unix PTY, and Alacritty/VTE. GPUI Frame/Paint stays in the GUI.

The Runtime owns shell quoting, prompt marks, and clipboard protocol data. GPUI drag and drop, navigation, desktop interactions, and system COM activation stay in the application. The Daemon can reuse the Windows Adopt entry point and logical graphics state. Independent animation scheduling and transport follow in the Surface and graphics work.

The preflight's headless ConPTY query and exit cases can become runtime acceptance tests. Reuse its Job lifecycle, abnormal client exit, reconnect, and Kitty painting methods. The existing `through_conpty` tests already exercise a real terminal without a GPUI Application. The former Loomterm runtime registry, same-user IPC, and slow-client constraints inform the design. Herdr, Ghostty, and the old TUI remain in the legacy history.

## Feature sequence and acceptance

| Feature | Dependencies and scope | Independent acceptance |
| --- | --- | --- |
| Git and engineering baseline | Establish main on the new Loomterm's inherited ELYTerminal history. Close confirmed legacy architecture PRs and remove their branches. Consolidate docs and the MSVC build entry point. | Local and remote main agree and descend from the pinned upstream commit. MSVC validation and native smoke are reproducible. |
| Core Terminal Runtime replies | Start from the baseline. Have `Pty` handle `Event::PtyWrite` and `Event::TextAreaSizeRequest` using the existing EventLoop. Update dimensions along the current resize path, including changes limited to cell pixels. The view continues to consume UI events. | A real ConPTY child receives DA and character/pixel size replies without a GPUI event pump, including after resize. Existing Kitty and clipboard protocol tests and the GUI smoke pass. |
| Runtime ownership and shutdown | Build on core replies. Worker exit, platform teardown, and completion are independent of the View lifecycle. | Use real ConPTY without an App to verify deliberate stop, natural status, repeated and concurrent exits, resource release, and repeated lifecycle cycles. The app waits for Runtime cleanup on normal quit. |
| Runtime launch and configuration snapshot | Build on the independent exit contract. Unify configuration for Spawn and Adopt and extract updates to history capacity and cursor defaults. | Use real ConPTY without an App to launch a process, install shell integration, and update live terminals alongside resize, stop, and output. |
| Runtime metadata and shell state | Build on launch and configuration. Aggregate titles, CWD, shell integration reports, command status, and agent status in output order. | Read coherent terminal state without an App. Cover title stacks, directory updates, command start and finish, reset, exit, and notification consumers. |
| Runtime protocol services | The Runtime replies to color queries in parsing order. The Client supplies RGB defaults at launch and when the effective theme changes. | A real ConPTY process verifies queries at launch, OSC override and reset ordering, default updates, and replies without an event consumer. |
| Runtime history maintenance | The Worker processes pending rows in batches at the idle deadline. Search, selection, and the CLI recover history through the existing Grid APIs. | Verify compaction and recovery on real ConPTY and Unix PTY without an event consumer. Cover ring storage, reflow, alternate screen, and exit. Review scrolling and search in a native build. |
| ConPTY early shutdown | The existing pipe threads complete OpenConsole's startup DA1 handshake. Bundled ConPTY teardown waits with a deadline for the reply to be written. | `through_conpty::lifecycle` compares immediate stop, stop during shell initialization, and stop after readiness in an isolated Job. Verify process, handle, and thread reclamation. |
| Headless Runtime acceptance | Build on the early shutdown fix. Confirm the Runtime entry point, graphics boundary, and remaining compile-time coupling. | Use a real PTY without a GUI to combine launch, shell integration, protocol replies, state, history maintenance, multiple Runtime instances, and shutdown. |
| Runtime compilation boundary | Requires headless Runtime acceptance. Move the shared terminal engine into `loomterm-runtime` for use by the GUI and Daemon. | Verify the independent dependency closure, target-specific bundled ConPTY, native PTY regressions, logical graphics, and the GUI build. |
| User Daemon lifecycle | Requires the Runtime compilation boundary. Implement on-demand start, startup serialization, instance identity, explicit stop, and idle exit, then integrate optional login startup. | Preserve real shell state with no GUI and reconnect after normal or forced caller exit. Cover second-instance rejection, startup failure, parent Job constraints, idle exit, and stop cleanup. |
| Local IPC and headless Control CLI | The 2C candidate uses per-user endpoints. A short connection carries one bounded JSON RPC, with request and instance identity in its reply. The CLI and Native Client share the connection implementation. | Exercise real shells in a supervised Daemon, including input, environment, reads, configuration, exit and reclamation. Independent startup and final four-platform acceptance depend on the User Daemon candidate. |
| Surface and native GUI Client | Requires IPC. Feed a bounded full snapshot into ELY Frame/Paint. Connect the single active GUI and Detach, then adapt input, focus, IME, history, selection, and search against the same revision. | Native attach, close, and reconnect observe the same process. Cover CJK, emoji, combining marks, size, terminal modes, input, and selection coordinates. |
| Kitty images and desktop protocols | Requires Runtime and Surface. Sync logical images, placements, and animation. Keep GPU resources in the Client. Adapt clipboard authorization, pending requests, and system notifications. | Cover image creation, replacement, deletion, animation, reconnect, resource limits and cleanup. Verify clipboard consent, denial, and timeout with and without an active Client. |
| Tabs, panes, groups, and persistence | Requires Daemon, control boundary, and GUI Client. Reuse the split model and migrate shared layout, independent IDs, optional grouping, and launch data. Extend Control CLI and Events. | GUI discovers a Terminal created without it. Grouping and splits preserve Terminal identity. Detach preserves work, and restart restores layout and launch data. |
| Windows default-terminal Handoff | Requires Daemon lifecycle and GUI activation. Receive real system COM sessions as Daemon-owned Terminals. | Validate system handoff in an isolated Windows user session, early launcher exit, repeated activation, handle cleanup, and reopening with no active GUI. |
| Reliability, performance, and platform regression | Run focused checks with each feature and integrated checks at the end. Use measurements to decide on surface deltas, scheduling, and cache work. | Compare equivalent workloads for input/frame latency, CPU, memory, GPU, and PTY drain. Exercise long-running workloads, physical Windows keyboard/mouse and IME, and native macOS/Linux behavior. |

Develop each feature from the active `main`. After it passes acceptance, review the diff, update the relevant docs, merge and sync, then advance to dependent features.

## Local control

Control frames carry up to 64 KiB. Each input call accepts up to 8 KiB and shares a 64 KiB pending-write budget with other callers for that Terminal. The PTY Worker releases the reservation after writing or discarding the buffer. A partial write retains its reservation. History reads return up to 128 lines and 6144 bytes on UTF-8 boundaries. The CLI passes its working directory and PATH, and accepts environment overrides through `new --env NAME=VALUE`.

Clients page through a journal of the last 256 events, eight at a time. Up to two requests can wait for events for 750 ms each. An expired cursor returns `resync` and the latest sequence. The caller rebuilds its view with List and Inspect, then resumes at that sequence. Inspect reads the Runtime title, directory, shell phase, command exit code and aggregate agent state.

## Core reply boundary

The `through_conpty` test uses a native console child to read device attributes, character dimensions, text area pixels, and cell pixels. The test receives the bytes read by the child through terminal titles and covers startup dimensions, a grid resize, and a pixel-only resize. The child uses the existing isolated Job cleanup. A separate scenario exercises PowerShell integration. See [Architecture](architecture.md#6-runtime-and-rendering) and the [ADR](adr.md#use-the-pty-input-channel-for-core-protocol-replies) for ownership and lock order.

## Headless Runtime acceptance

On Windows, `through_conpty::readiness::windows_headless_runtime_combines_shell_protocol_history_and_shutdown` loads production shell integration in PowerShell and reads protocol replies through a native probe attached to its console. It verifies launch parameters, the working directory, shell and agent state, size and palette updates, and Unicode history compaction, recovery, and repacking. A second Runtime verifies state isolation and explicit stop. The first verifies natural exit and final state. Both use controlled work processes in an isolated Job, covering both paused event consumption and a dropped receiver.

The native probe saves the input and output console modes, restores them after reading protocol replies, and attempts restoration on early return through its destructor. Windows CI runs this scenario as a native test.

After the early shutdown fix and combined regression land, the independent Runtime build target precedes the User Daemon lifecycle. The IPC event queue, image transport, and default-terminal activation remain part of their respective features.

## User Daemon lifecycle

Stages 2A Runtime compilation, 2B User Daemon, 2C Local IPC, 2D Native Client, and transparent connection have landed. The experimental `loomterm --remote` window attaches to and switches Terminals through IPC. Windows Release smoke verified the original Shell’s variable and working directory after normal and forced GUI exit. Stage 2F provides layout and launch data persistence. Full task recovery is separate follow-up work.

`loomterm-daemon` exposes lifecycle control, Terminal operations, and bounded state inspection. Each connection carries one length-prefixed JSON request with a 64 KiB frame limit. The Client starts the Daemon on demand and verifies instance identity. The Windows ZIP places the Daemon and bundled ConPTY beside the GUI.

Windows service acceptance exercises normal startup, reconnect, interaction, shutdown, and reclamation. A controlled Job test verifies Shell state after launcher exit, process and endpoint loss on closure of a kill-on-close Job, and rejection of the old Terminal ID by the replacement instance. A platform test can separately verify permitted breakaway on a suitable host.

## Kitty graphics and desktop services

Remote text updates, controls, and pixel pages run independently. Looping animations can reuse a bounded pixel cache. Clipboard and OSC 99 use GPUI desktop operations, with notification close and expiry subject to platform support.

## Stage 2F shared layout and persistence

Stage 2F has landed. The Daemon owns layout, group, and split state, and the RPCs reuse the shared split tree. Persistent layout IDs are separate from Terminal IDs scoped to the current Daemon instance. Windows x64 coverage includes preservation of a damaged file, layout retention across restart, rejection of workspace edits from a retired instance, and retention of the last local directory reported by a Shell. The native Workspace reuses the Terminal renderer, Files, Git, and Settings components. Stage 2G supplies the default entry point.

The Workspace shares theme, Settings, and window initialization with the existing interface. Its sidebars reuse the collapse controls and width persistence. Tabs show the active Pane's directory and OSC agent status. Running Terminals retain their OSC color overrides. Stage 2G integrates external Herdr status into Daemon metadata and supplies a remote Files route for the focused SSH Terminal. End-to-end verification of remote Files remains pending.

## Stage 2G integration

The integration candidate uses `Hello` to verify the protocol version of the paired Client and Daemon during connection. Startup reports an incompatible version and leaves the running instance intact. Windows NSIS, the Linux packaging scripts, and the macOS App Bundle stage both executables from the same build.

The Windows package includes `loomterm-handoff.exe` and the matching OpenConsole COM proxy. Explicit default-Terminal setup records and replaces the user's current selection. Restoration removes registrations owned by that installation. The Daemon adopts ConPTY and binds the Terminal before returning pipes to the caller. The persisted workspace excludes the adopted process, its handles, and its Pane. Controlled native tests cover class registration, argument rejection, Runtime ownership, and cleanup. System-triggered cold startup, cross-process marshaling, early launcher exit, the ARM64 proxy, and activation of an existing GUI still require verification in an isolated Windows user session.

The integration candidate opens the Daemon Workspace by default and uses the existing directory and `-e` arguments to create Daemon-owned Tabs. Windows verification covers a directory with spaces, an explicit program, and the existing Tabs. The shell-owning Embedded path remains available through `--embedded` for comparison. Real system associations and macOS folder opens still need platform verification.

The application sets the process identity before opening the first window. Native Explorer verification on the Windows Default desktop showed both the main window and Settings in one taskbar group. The original `loomterm ctl` commands honor the Command line control setting and use the same-user endpoint of the current Daemon instance. Reads retain the original tail semantics and request a smaller line count if the reply would exceed the IPC limit. Key input queries the current input modes without generating a Surface.

The first internal product version is 0.0.1. Windows EXE metadata and package scripts take the version from Cargo. The Windows x64 ZIP candidate passed a no-argument launch from a separate extract directory and a six-Pane reconnect test. The final internal build comes from the merged source. Public tagging and distribution follow desktop acceptance.

## Stage 2 closeout and preparation

After 2F and 2G merge, complete the following in order before starting Stage 3.

1. Integrate ELYTerminal v0.2.8 and its toolchain and GPUI dependency upgrades in a dedicated PR in the current session. Use release commit `e088a7b8d52a07018373a7f3eecfb7f0f949b718` and adapt upstream changes to the corresponding Client, Daemon, and Runtime layers. [Upstream release](https://github.com/ELY-Open-Source/ELYTerminal/releases/tag/v0.2.8)
2. Consolidate the bilingual engineering documentation and upstream references. Verify source references, decisions, links, and versions.
3. Use a separate session and the local `docs/clear.md` procedure for project cleanup. Preserve active branches, evidence, baselines, and user data.
4. Assign independent reviewers to audit Stage 2 code and architecture, including lifecycle, concurrency, persistence, desktop services, algorithms, resource use, and compatibility.
5. After the preceding four tasks, plan future stages with the user in a dedicated session and design the upstream compatibility and version update strategy.

## Open implementation decisions

- The in-process event channel retains pending messages while a slow receiver stays open. Headless callers that only read state can drop the receiver. The IPC feature will define queue bounds, refresh on reconnect, redraw coalescing, and delivery of desktop effects.
- Formal IPC reuses the lifecycle endpoint and same-user identity and defines method versioning, reconnect, and multi-connection semantics.
- The idle timeout defaults to 60 seconds. Startup cost and resident resource measurements can inform later changes.
- Use saturated PTY drain, reconnect, and current viewport visibility to evaluate surface encoding and queue capacity. Start with a bounded full snapshot.
