# Loomterm architecture

[简体中文](../zh_cn/architecture.md) · English

## 1. Product scope

Loomterm is a high-performance, extensible, cross-platform native Terminal Workspace for developers, terminal power users, and AI coding agents. The native GUI is the main interactive entry point. An independent per-user Daemon owns work terminals. The Control CLI serves programmatic calls.

The project inherits ELYTerminal's emulator, GUI, and platform infrastructure. The former Loomterm remains available as a separate historical baseline. Reuse valuable tests, designs, and code where they fit this architecture. The core uses the ELY engine and renderer directly. Herdr Multiplexer, libghostty, and external WezTerm hosting belong to the former implementation.

The Cargo workspace has 15 members. The default desktop uses a separate GPUI Client and an on-demand per-user Service, while an in-process Local host remains available. One active GUI can manage its main and auxiliary windows. CLI, Agent, and multiple RPC calls are independent of the GUI. The shared workspace uses Tabs, optional Tab Groups, Split Layouts, and Panes. Windows source includes COM Handoff and install-directory update coordination. Installer integration, production key provisioning, and four-platform installation and upgrade acceptance remain release gates.

## 2. Technology and upstream boundaries

Use GPUI and GPUI Platform 0.3.0 with [ELY patches](upstream.md) pinned by the root workspace. Ely-GPUI-Components 0.2.0 is the primary component library. The application and components share a single GPUI type system.

Adopt the features and dependency pins from ELYTerminal 0.2.8. Use the pinned Alacritty Terminal 0.26.0 and VTE 0.15.0 forks, ELY's Unix PTY, Microsoft ConPTY 1.24.261001001, and existing shell integration. Adapt ELY's Frame, Paint, Glyph, fonts, and graphics renderer to the Client data source. Loomterm owns its process lifecycle, local IPC, and data contracts. [Pins, platform patches, and licensing](upstream.md)

The product name and the per-platform config, data, and cache directories use `Loomterm`. The directories carry Loomterm's data format. Windows development uses Rust 1.100.1 `x86_64-pc-windows-msvc`, with GNU/MinGW retained as a fallback. [Build validation](develop.md#build-and-check)

### 2.1 Workspace and headless dependency closure

The 15 workspace members are grouped by runtime responsibility. `loomterm` is the product library and root package. `loomterm-desktop` and `loom-ui` provide the GPUI boundary. `loomterm-daemon`, `loomterm-runtime`, and `loom-provider` provide terminal execution, Local/Service providers, and lifecycle. `loom-core`, `loom-api`, `loom-protocol`, `loom-platform`, and `loom-client` provide domain types, capability contracts, IPC, platform identity, and the client. `loomterm-cli`, `loomterm-service`, and `loomterm-handoff` are executable entry points. `loom-updater` and `loomterm-updater` implement the independent signed update transaction and executable.

CI checks the headless dependency closure from the resolved Cargo graph. The updater library and executable have no GPUI dependency. The root product, Desktop, and `loom-ui` belong to the GUI boundary. Cargo manifests and `scripts/ci_scope.py` define the authoritative membership and transitive dependency checks.

## 3. System structure

```mermaid
flowchart TB
  CLI[Control CLI and Agent callers] <--> IPC[Local IPC]
  subgraph C[Native GUI Client]
    W[Workspace root / Tabs / Groups / Split / Panes]
    R[TerminalView and GPUI Renderer]
    UI[Files / Git / Settings / auxiliary windows]
    I[Input / IME / Clipboard / presentation cache]
    W --> R
    W --> UI
    I --> R
  end
  C <--> IPC
  IPC <--> D
  subgraph D[Per-user Loomterm Daemon]
    REG[Tab / Pane / Terminal registry]
    LIFE[Lifecycle / persistence / configuration]
    RT[Headless Terminal Runtime]
    META[Shell and Agent metadata / events]
    ENG[Alacritty / VTE / scrollback / Kitty state]
    PTY[PTY / ConPTY / process ownership]
    LIFE --> REG --> RT
    RT --> META
    RT --> ENG <--> PTY
  end
  PTY <--> S[Shell / Agent CLI]
```

The default Windows Client can host LocalProvider in-process or connect to an on-demand ServiceProvider according to policy. `loomterm-daemon` contains the shared workspace provider and Service host. `loomterm-runtime` manages the terminal engine and PTYs. The Desktop uses native GPUI. Service and terminal runtime remain headless boundaries. CLI is an independent executable and can operate through Service without an open GUI.

The control connection carries management, CLI operations, event Watch, and authorization. Surface and media connections fetch projections and image pages under a view lease. Every terminal still has one authoritative Runtime. Views retain independent reading anchors and only the valid control view can submit size changes. Provider serializes input and mutations. Slow media reads do not hold the PTY input path.

The native workspace has three presentation surfaces. The left side organizes Tabs and Groups, the center contains Terminal Canvas, Panes, and splits, and the right side hosts Files/Git and read-only workspace panels. Surface data and runtime resources are separated across IPC. GPUI Entities, RenderImages, and GPU caches stay in the Client.

## 4. Domain model

Workspace is the application root. A Tab can belong to an optional Tab Group for visual organization. Deleting a Group leaves its Tabs ungrouped. Preserve a nullable project attribute when practical, with project environment management deferred. Existing Session and Session Group correspond to Tab and Tab Group. A Tab owns a Split Layout. Its leaves reference Panes, which contain terminal content initially and can later host other content. Moving, grouping, or renaming the Tab preserves the Terminal's identity.

```text
Workspace
  Tab Group (optional membership)
    Tab
      Split Layout
        Pane -> TerminalId
  Ungrouped Tab
    Split Layout
      Pane -> TerminalId
```

The Daemon resolves TerminalId to the sole working Runtime, with its Term and PTY. TerminalView is a local presentation for that ID. The Daemon persists monotonic Tab, Group, and Pane IDs and scopes Terminal IDs to its current instance. Workspace edits and continuation pages require the current instance and layout revision. GPUI EntityIds belong to the Client presentation.

The Daemon versions, validates, and atomically replaces the layout file. The Client owns its UI settings. The Daemon can import an existing `sessions.json` as inactive layout, preserving the program, arguments, and local working directory. It batches local working-directory updates reported by shells. After restart, explicit Open starts a new Terminal for the selected Pane. A damaged layout document remains intact and Workspace requests report the read error. Basic Terminal control remains available.

The desktop worker reads shared workspace state and creates or closes Panes, handles approvals, and updates policy through explicit capabilities. Both LocalBackend and RemoteBackend implement the terminal view and control surfaces. A UI terminal view borrows those capabilities and a view identity. The canvas receives projected frames and sends revision-bound input and resize messages.

## 5. Ownership

| Resource | Owner and behavior |
| --- | --- |
| PTY/ConPTY and work processes | Daemon, across GUI exits |
| Parser, grid, terminal modes, scrollback, and alternate screen | Daemon, one engine per Terminal |
| Dimensions and protocol settings | Daemon. The active GUI supplies valid dimensions. Use the latest valid dimensions or a startup default while detached. |
| Kitty Image, Placement, and logical animation | Daemon, with grid and protocol lifetime |
| Shared Tab/Group/Pane state and terminal metadata | Daemon, shared by GUI and CLI |
| Windows, presentation, GPU textures, glyph caches, visual cursor animation, IME preedit, and pointer interaction | Client |
| Selection, viewport, and search | Client and Daemon coordinate against the same state revision. The single-GUI phase may reuse Alacritty selection and display offset. |
| Clipboard and system notifications | Client provides desktop interaction. Daemon owns protocol handling and gives detached requests a defined rejection or timeout path. Preserve user consent. |
| Persistence | Assign one writer according to ownership of configuration or domain data. |

The headless Runtime in the Daemon handles PTY I/O, VT parsing, shell and Agent state, process exit, core writes, and size and color queries. Requests that require desktop interaction, including clipboard access, need a defined forwarding, rejection, or timeout path.

## 6. Runtime and rendering

The default Client builds rendering state from Daemon Surface data and metadata. The Runtime Worker owns the Alacritty EventLoop, parser state, history maintenance schedule, and raw PTY. Grid, image, and event receiver references may outlive the raw PTY. The `--embedded` entry point remains for in-process comparisons.

Headless callers use the independent `loomterm-runtime` package to prepare shell integration, launch and control `Pty`, and read the grid, metadata, logical images, and exit outcome. Image pixels, animation frames, and placements belong to the Runtime's logical state. For remote sessions, the Daemon advances animations on deadlines for the active viewport and catches up from elapsed time on reattach. The Client creates GPUI RenderImages and GPU caches. It also handles the system clipboard, desktop notifications, and user consent.

The remote Surface carries viewport placements and pixel versions. The Client fetches pixel pages separately and validates the instance, Terminal, and pixel version before creating a RenderImage. Switching or closing a view releases local rendering resources while the Daemon retains terminal state. The Daemon delivers desktop requests through a bounded queue to the active GUI lease. Clipboard requests are scoped to a Terminal and request identifier and expire when the view changes, the Terminal exits, or the lease ends.

After two seconds of idle PTY output and history access, the Runtime maintains scrollback for both grids in batches. Maintenance shares the EventLoop deadline, processes pending rows, and protects the viewport and one screen above it. Grid restores rows on demand. Scrolling, search, selection, and the Control CLI use the existing coordinates and read semantics. Maintenance shares the Term lock with parsing, resize, and configuration. The Worker handles PTY events and stop requests between batches and clears the maintenance deadline when both grids have no eligible work.

Callers provide the program, arguments, working directory, environment overrides, shell reporting capability, and quoting rules through `Launch`. They pass the initial grid, cell pixels, and `RuntimeConfig` explicitly. Shell integration takes a caller-supplied script directory. Spawn determines the effective environment when it creates a process. On Windows it rereads the system environment and matches names by Windows rules. Adopt receives the existing console and a configuration snapshot and keeps the Handoff process identity.

`RuntimeConfig` holds scrollback capacity and the default cursor shape and blink state. The GUI SettingsStore owns application settings and persistence and passes these values by copy. Launch and live updates work independently of GPUI. Updates share the Term lock with parsing and resize and are gated against stop. Program-set cursor style, Kitty Keyboard flags, and titles stay active. An identical snapshot leaves the engine untouched, and unrelated GUI settings refresh only the view.

Loomterm's `Pty` Listener handles core writes and size and color queries through the same EventLoop input channel. Initial dimensions come from the fitted PTY size. Resize publishes the grid and pixel dimensions and queues the platform resize under the Term lock. Subsequent queries use those dimensions.

Spawn and Adopt take an explicit `TerminalPalette` with 16 ANSI RGB defaults and foreground, background, and cursor colors. The Client resolves the effective theme before launch and publishes changed colors to visible and hidden Terminals. Headless callers supply their own snapshot. Alacritty captures the OSC override while parsing each query. The Listener fills in defaults from the palette and writes the reply directly. Palette updates share the Term lock with parsing and resize and are gated against Worker stop. A query after reset uses the defaults currently in effect. The Renderer shares the Xterm extended-color rules. The Client handles opacity, selection, dimming, and desktop interaction.

The Runtime updates metadata in byte-stream order when `Tapped` recognizes a complete sequence and answers OSC 7501 through the existing input channel. `Pty::with_metadata` exposes title, launch folder, shell-reported local or remote location, report count, prompt and input state, command start, status and duration, and aggregated agent records. Explicit user and Control CLI input acknowledge finished records. Automatic replies preserve them. The last parsed state stays readable after the Worker stops. A shell command's status and the root process's `ShutdownOutcome` have separate lifecycles.

Metadata can be visible before the corresponding bytes reach the grid. Each read has its own synchronization boundary. The nested lock order is Term, Metadata, then Worker. Desktop notifications and external queries run outside these locks. The Client refreshes display values once per batch while handling notification requests and their event-time payloads in order. Workspace retains user-defined names and the Files browsing location. Herdr updates keep their external origin and reject stale results using the shell report count.

An explicit stop request is idempotent and prevents further input or platform resize submissions. The Worker preserves natural process status and distinguishes stop and failure. It publishes completion after the EventLoop and raw PTY have been released. The caller releases the Term and graphics locks before waiting with a deadline and joining the Worker. The default Client releases its GUI lease on close. The separate in-process entry point requests stop when its View drops.

Windows continues draining output during HPCON closure. For a session it created, the Runtime resolves the work process exit before joining the pipe threads. If the root process remains after the console closes, the Runtime terminates it through the original process handle. Handoff waits for the console server, while the launcher describes the session. Unix closes the foreground inspection copy before hanging up and closing the master, then ends and reaps a work process still running after a short grace period. Independently detached child processes retain their OS-defined lifetimes.

For bundled ConPTY sessions created by the Runtime, the existing pipe threads complete OpenConsole's startup DA1 handshake. Teardown waits with a deadline for the startup reply to be written, closes HPCON, drains output, and joins the pipe threads. The deadline lets an incomplete startup proceed into the existing shutdown path. The Runtime still reports completion after resource reclamation. Subsequent device-attribute queries from the work process use the regular protocol path.

```text
PTY bytes -> existing VT and graphics engine -> authoritative terminal state
          -> serializable Surface, metadata, and resources -> Client cache
          -> ELY Frame and Paint adapter -> GPUI
```

Frame mixes GPUI color types, Alacritty types, and local highlights. The wire representation has its own serializable types. Reuse existing CJK and emoji rendering, cursor, IME, box drawing, glyphs, images, and scrolling. Sync image versions, placements, deletion, and animation. The Client can release textures when a View closes or is hidden while the authoritative image data lives on. Reuse and test upstream resource budgets. Native Reader content may use its own rendering path.

## 7. Daemon lifecycle

The Daemon is a per-user background process with its own start and stop lifecycle. The Client verifies the instance through the same-user product endpoint and starts it on demand. Launching Loomterm as a standard user provides the full Client–Daemon path. Any future optional login startup uses the same connection contract.

| Condition | Behavior |
| --- | --- |
| Main window closes or GUI exits | Detach by default. Work Terminals, shells, and Agents continue. |
| GUI exits abnormally | Daemon and work Terminals continue. |
| GUI reopens | Reconnect and restore live work Terminals and layout. |
| User explicitly closes a Pane or Tab | Close the contained work Terminals. |
| Any Terminal, background task, or Client remains | Daemon stays up. |
| Terminals, tasks, and Clients are all absent | A 60-second idle timeout applies, cancelled when activity resumes. |
| Explicit Daemon stop | Shut down the runtime and reclaim work resources in order. |
| Daemon or OS restarts | Restore layout, configuration, and launch data. |
| Daemon crashes | Report failure. Identify any subsequent Daemon as a separate instance. Live process recovery is unguaranteed. |

Current process entry points are `loomterm-service.exe`, `loomterm-desktop.exe`, and `loomterm-cli.exe`. Service Provider uses the shared `loomterm-daemon` and `loomterm-runtime` libraries. Desktop runs LocalProvider in-process. One provider instance owns an environment under its writer lock. An idle Service may exit according to policy. Closing the desktop detaches its GUI lease by default. StopWait blocks new work and waits for existing terminals and layout settlement. Failure reports surviving IDs, storage state, and explicit retry or force exits.

Windows IPC uses a local named pipe restricted to the current user SID. Linux and macOS use private Unix domain sockets and verify peer identity. Windows Service can survive as a background process after GUI exit. The operating system or an external Job can still terminate a provider and its work processes. Recovery uses instance identity to recognize a provider generation change and does not claim to restore ended OS processes.

The remote GUI detaches on normal exit. Explicit Daemon stop reclaims work resources in order. Recovery has three layers.

- **Connection recovery** reattaches to a live Daemon and Terminal with their original process, grid, history, and Runtime state.
- **Work environment recovery** uses persisted Workspace, Tab, Pane, split, group, launch configuration, and working directory data to restore the layout and launch entry points in a new Daemon. Opening a restored Pane explicitly starts a new Terminal.
- **Task recovery** is follow-up work for native Agent resume, recoverable sessions, context, and progress, along with Terminal History recovery. Restoring content and history cannot restore the prior OS process. Tasks with side effects require a user action or an explicitly authorized recovery flow.

## 8. Client, windows, and input

The Commands palette and pinned buttons dispatch the focused Pane's keyboard actions. The Daemon's Runtime clears history, scrolls, and resets input modes. Shell integration resets input modes at command completion for supported interactive shells, including while the GUI is detached.

Each Provider accepts one active GUI lease. The Client owns one main window and auxiliary windows. A duplicate launch can activate the existing window. CLI calls and event subscribers are independent of the GUI lease. The Provider orders input and mutations per Terminal. Only the current controlling view supplies dimensions.

The native window presents three surfaces: Tabs and Groups on the left, Terminal Canvas and Pane splits in the center, and Files/Git and read-only workspace panels on the right.

## 9. IPC, Control CLI, and Events

The control channel reuses the same-user endpoint. Windows uses named pipes, and Linux and macOS use Unix domain sockets. The control connection verifies protocol version, environment identity, and Provider instance before carrying structured requests and responses with request IDs. The current wire contract is defined by `loom-protocol`, `loom-platform`, and the Provider call path. The earlier JSON-RPC 2.0 draft is not the current wire-format description.

The Control CLI provides environment and service status, Terminal creation, list, inspect, close, input, wait, event subscription, and access control. The Provider checks requests against policy and its active identity. A Terminal ID is bound to the Provider instance. A new request supplies a program, arguments, and working directory. CLI and desktop share layout and terminal authority.

Events use a bounded Provider journal and instance-scoped monotonic cursor. An expired cursor produces an explicit error. The caller obtains a fresh authorized snapshot before resuming Watch. Surface and media pages use independent connections instead of carrying pixels over the event connection.

IPC validates identity, frame length, and request targets, and bounds queues, images, and history reads. The Daemon queues input per Terminal and returns an error when it cannot accept more. PTY drain runs independently of rendering and CLI reads.

`loomterm-cli.exe` is the headless control entry point and uses the provider for the same environment. Windows installation places it at `bin/loomterm.exe`. The optional `bin/ltm.exe` follows the package manifest. The CLI can create and control terminals while Service is live and policy permits. A new GUI sees the shared workspace. The CLI is not a separate Daemon executable and does not depend on GPUI.

The Provider projects serializable terminal views and versioned media resources. The Client checks instance, terminal, subscription, and revision before updating its presentation cache. GUI leases, read views, control commits, and pixel pages have separate identities and budgets. The Client owns UI RenderImages and textures.

On Windows the Daemon tries to retain a handle to the Named Pipe peer when granting a GUI lease. A fresh attach can reclaim the lease once that handle confirms the old process exited. Lease expiry applies when process identity is unavailable. This check requires no background polling.

## 10. Persistence and system integration

### 10.1 Platform layout and update boundary

The workspace has 15 Cargo members, listed in §2.1. A Windows candidate layout places Desktop, Service, Handoff, Updater, and the ConPTY trio in one install root. `bin/loomterm.exe` is the CLI entry point. The short alias exists only when selected in the install manifest. Packaging scripts stage a ZIP and NSIS installer input from the same Release build and produce a versioned file inventory with SHA-256 hashes. Without a production Ed25519 key, those artifacts are development candidates.

Windows Settings can check release metadata, show the platform ZIP's SHA-256, and open its direct download URL. The user downloads the ZIP, verifies its hash, extracts it, and explicitly selects the package directory for Apply. The installed `loomterm-updater.exe` validates the signed manifest, version, and file inventory before requesting a drain. Apply passes `--drain`, which requests orderly waiting and never force-kills terminals. An executor outside the installation handles full-package backup, atomic replacement, health checks, and rollback. Updates require an explicit user action and are not silently downloaded or installed. The installation admission gate and COM activation reject new work while a transaction marker exists.

On macOS and Linux, Settings parses the platform asset URL and GitHub SHA-256, displays both, and opens the direct download. Users download and verify the file themselves. There is no application replacement flow. Four-platform CI builds do not establish notarization, production signing, machine registration, or a complete install/upgrade/rollback/uninstall result. See [Development](develop.md) for release validation.

The Daemon is the sole writer of shared Workspace layout, using atomic snapshot replacement. A reconnect uses the Terminals in the live Daemon. Across restarts, restore layout, configuration, and launch data. Explicitly opening a Pane creates its new Terminal. The Client persists presentation settings independently. Task context, process, and history recovery remain future work.

Windows COM Handoff uses a distinct CLSID for installed activation and for an isolated `LOOMTERM_ROOT` instance. A running per-user Provider accepts Handoff and takes ownership of the Console pipes. Default-terminal activation remains subject to Windows user selection and installation registration. The NSIS input registers Loomterm's private COM server by exact path and uses install ownership data for conditional uninstall cleanup. `scripts/windows-user-path.ps1` manages the install user's PATH entry without replacing unrelated entries. Default-terminal selection, production system-CLSID routing, and cross-process Handoff from a real installation still require validation in an isolated Windows account.

## 11. Extensions and migration

Retain Files, Git, Diff, Settings, and shell integration. Extend Agent features from existing OSC reporting, process discovery, and shell integration. Reader, Previewer, and plugins are future directions. Design interfaces when their features require them. Evaluate old Loomterm's startup locking, product paths, lifecycle, IPC and Surface algorithms, Agent detection, Reader Core, and native test cases against the new ownership model and licenses. [Future features](todo.md) · [Active design](design.md)

## 12. Source entry points

- [Product library](../../src/lib.rs) · [Windows Desktop](../../apps/loomterm-desktop/src/main.rs) · [Desktop worker](../../apps/loomterm-desktop/src/worker.rs) · [LoomUI workspace](../../crates/loom-ui/src/workspace.rs)
- [Provider and Service](../../crates/loom-provider/src/lib.rs) · [Runtime PTY](../../crates/runtime/src/term/pty.rs) · [Protocol](../../crates/loom-protocol/src/lib.rs) · [Surface client](../../crates/loom-client/src/remote.rs)
- [Windows COM Handoff](../../apps/loomterm-handoff/src/lib.rs) · [Updater transaction](../../crates/loom-updater/src/windows.rs) · [Updater entry point](../../apps/loomterm-updater/src/main.rs)
