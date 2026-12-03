# Loomterm architecture

> This is the adopted architecture, based on the decisions of November 28, 2026. The current source tree runs the inherited ELYTerminal Runtime and native UI in-process. See the [implementation design](design.md) for feature sequencing and open engineering choices.

[简体中文](../zh_cn/architecture.md) · English

## 1. Product scope

Loomterm is a high-performance, extensible, cross-platform native Terminal Workspace for developers, terminal power users, and AI coding agents. The native GUI is the main interactive entry point. An independent per-user Daemon owns work terminals. The Control CLI serves programmatic calls.

The project inherits ELYTerminal's emulator, GUI, and platform infrastructure. The former Loomterm remains available as a separate historical baseline. Reuse valuable tests, designs, and code where they fit this architecture. The core uses the ELY engine and renderer directly. Herdr Multiplexer, libghostty, and external WezTerm hosting belong to the former implementation.

The product supports one active GUI Client, one main window with auxiliary windows, optional Tab Groups, general-purpose Panes, an independent Daemon, and Control CLI with JSON RPC and Events. CLI and Agent callers can create Terminals with the GUI closed. The product retains system default-terminal support, prioritizes Windows, and designs for all three platforms. The native GUI replaces the previous full TUI.

## 2. Technology and upstream boundaries

Use GPUI and GPUI Platform 0.3.14 with ELY's Windows, macOS, and Linux forks. Ely-GPUI-Components 0.2.0 is the primary component library. Use gpui-kit 0.11.0 as a supplement, with `component` and `assets` enabled and default features off. Both libraries share the same GPUI type system. Initialize Kit assets and theme where used, with Ely taking precedence for shared asset paths.

Adopt the features and dependency pins from ELYTerminal 0.2.8. Use the pinned Alacritty Terminal 0.26.0 and VTE 0.15.0 forks, ELY's Unix PTY, Microsoft ConPTY 1.24.261001001, and existing shell integration. Adapt ELY's Frame, Paint, Glyph, fonts, and graphics renderer to the Client data source. Loomterm owns its process lifecycle, local IPC, and data contracts. [Pins, platform patches, and licensing](upstream.md)

The product name and the per-platform config, data, and cache directories use `Loomterm`. The directories carry Loomterm's data format. Windows development uses Rust 1.98.1 `x86_64-pc-windows-msvc`, with GNU/MinGW retained as a fallback. [Build validation](upstream.md#validation)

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

Client and Daemon run in distinct OS processes. The Daemon uses the terminal engine through the independently compiled `loomterm-runtime`. The Client owns GPUI and GPU resources. The CLI can be called independently. Logical layers cover platform processes, engine, runtime and lifecycle, domain, protocol and transport, Client state, interaction, and presentation. Introduce crate boundaries where the dependencies or lifecycle warrant them.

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

The Daemon Workspace and upstream comparison entry share application and window initialization. The Client owns themes, windows, Settings, and sidebar rendering. The Daemon publishes layout and Terminal metadata independently, including the selected Pane's directory and aggregate status. Layout edits retain the existing Terminal.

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

In the current in-process implementation, TerminalView holds the Runtime's `Pty` control entry point. It consumes events, handles desktop notifications, drives animation, and paints. The Runtime Worker exclusively owns the Alacritty EventLoop, parser state, history maintenance schedule, and raw PTY. Grid, image, and event receiver references may outlive the raw PTY.

Headless callers use the independent `loomterm-runtime` package to prepare shell integration, launch and control `Pty`, and read the grid, metadata, logical images, and exit outcome. Image pixels, animation frames, and placements belong to the Runtime's logical state. For remote sessions, the Daemon advances animations on deadlines for the active viewport and catches up from elapsed time on reattach. The Client creates GPUI RenderImages and GPU caches. It also handles the system clipboard, desktop notifications, and user consent.

The remote Surface carries viewport placements and pixel versions. The Client fetches pixel pages separately and validates the instance, Terminal, and pixel version before creating a RenderImage. Switching or closing a view releases local rendering resources while the Daemon retains terminal state. The Daemon delivers desktop requests through a bounded queue to the active GUI lease. Clipboard requests are scoped to a Terminal and request identifier and expire when the view changes, the Terminal exits, or the lease ends.

After two seconds of idle PTY output and history access, the Runtime maintains scrollback for both grids in batches. Maintenance shares the EventLoop deadline, processes pending rows, and protects the viewport and one screen above it. Grid restores rows on demand. Scrolling, search, selection, and the Control CLI use the existing coordinates and read semantics. Maintenance shares the Term lock with parsing, resize, and configuration. The Worker handles PTY events and stop requests between batches and clears the maintenance deadline when both grids have no eligible work.

Callers provide the program, arguments, working directory, environment overrides, shell reporting capability, and quoting rules through `Launch`. They pass the initial grid, cell pixels, and `RuntimeConfig` explicitly. Shell integration takes a caller-supplied script directory. Spawn determines the effective environment when it creates a process. On Windows it rereads the system environment and matches names by Windows rules. Adopt receives the existing console and a configuration snapshot and keeps the Handoff process identity.

`RuntimeConfig` holds scrollback capacity and the default cursor shape and blink state. The GUI SettingsStore owns application settings and persistence and passes these values by copy. Launch and live updates work independently of GPUI. Updates share the Term lock with parsing and resize and are gated against stop. Program-set cursor style, Kitty Keyboard flags, and titles stay active. An identical snapshot leaves the engine untouched, and unrelated GUI settings refresh only the view.

Loomterm's `Pty` Listener handles core writes and size and color queries through the same EventLoop input channel. Initial dimensions come from the fitted PTY size. Resize publishes the grid and pixel dimensions and queues the platform resize under the Term lock. Subsequent queries use those dimensions.

Spawn and Adopt take an explicit `TerminalPalette` with 16 ANSI RGB defaults and foreground, background, and cursor colors. The Client resolves the effective theme before launch and publishes changed colors to visible and hidden Terminals. Headless callers supply their own snapshot. Alacritty captures the OSC override while parsing each query. The Listener fills in defaults from the palette and writes the reply directly. Palette updates share the Term lock with parsing and resize and are gated against Worker stop. A query after reset uses the defaults currently in effect. The Renderer shares the Xterm extended-color rules. The Client handles opacity, selection, dimming, and desktop interaction.

The Runtime updates metadata in byte-stream order when `Tapped` recognizes a complete sequence and answers OSC 7501 through the existing input channel. `Pty::with_metadata` exposes title, launch folder, shell-reported local or remote location, report count, prompt and input state, command start, status and duration, and aggregated agent records. Explicit user and Control CLI input acknowledge finished records. Automatic replies preserve them. The last parsed state stays readable after the Worker stops. A shell command's status and the root process's `ShutdownOutcome` have separate lifecycles.

Metadata can be visible before the corresponding bytes reach the grid. Each read has its own synchronization boundary. The nested lock order is Term, Metadata, then Worker. Desktop notifications and external queries run outside these locks. The Client refreshes display values once per batch while handling notification requests and their event-time payloads in order. Workspace retains user-defined names and the Files browsing location. Herdr updates keep their external origin and reject stale results using the shell report count.

An explicit stop request is idempotent and prevents further input or platform resize submissions. The Worker preserves natural process status and distinguishes stop and failure. It publishes completion after the EventLoop and raw PTY have been released. The caller releases the Term and graphics locks before waiting with a deadline and joining the Worker. Dropping the View only requests stop. Normal app quit and restart wait in the background. Direct system termination is subject to platform shutdown deadlines.

Windows continues draining output during HPCON closure. For a session it created, the Runtime resolves the work process exit before joining the pipe threads. If the root process remains after the console closes, the Runtime terminates it through the original process handle. Handoff waits for the console server, while the launcher describes the session. Unix closes the foreground inspection copy before hanging up and closing the master, then ends and reaps a work process still running after a short grace period. Independently detached child processes retain their OS-defined lifetimes.

For bundled ConPTY sessions created by the Runtime, the existing pipe threads complete OpenConsole's startup DA1 handshake. Teardown waits with a deadline for the startup reply to be written, closes HPCON, drains output, and joins the pipe threads. The deadline lets an incomplete startup proceed into the existing shutdown path. The Runtime still reports completion after resource reclamation. Subsequent device-attribute queries from the work process use the regular protocol path.

```text
PTY bytes -> existing VT and graphics engine -> authoritative terminal state
          -> serializable Surface, metadata, and resources -> Client cache
          -> ELY Frame and Paint adapter -> GPUI
```

Frame mixes GPUI color types, Alacritty types, and local highlights. The wire representation has its own serializable types. Reuse existing CJK and emoji rendering, cursor, IME, box drawing, glyphs, images, and scrolling. Sync image versions, placements, deletion, and animation. The Client can release textures when a View closes or is hidden while the authoritative image data lives on. Reuse and test upstream resource budgets. Native Reader content may use its own rendering path.

## 7. Daemon lifecycle

The Daemon is a per-user background process with its own start and stop lifecycle. The Client finds and verifies the same-user product instance and starts it on demand when needed. Normal and portable use require only launching Loomterm, with no administrator privileges, system service, login entry, or prestarted Daemon. Any future optional login startup uses the same connection contract.

| Condition | Behavior |
| --- | --- |
| Main window closes or GUI exits | Detach by default. Work Terminals, shells, and Agents continue. |
| GUI exits abnormally | Daemon and work Terminals continue. |
| GUI reopens | Reconnect and restore live work Terminals and layout. |
| User explicitly closes a Pane or Tab | Close the contained work Terminals, with existing confirmation where applicable. |
| Any Terminal, background task, or Client remains | Daemon stays up. |
| Terminals, tasks, and Clients are all absent | The lifecycle implementation defaults to a 60-second idle timeout, cancelled when activity resumes. |
| Explicit Daemon stop | Shut down the runtime and reclaim work resources in order. |
| Daemon or OS restarts | Restore layout, configuration, and launch data. |
| Daemon crashes | Report failure. Identify any subsequent Daemon as a separate instance. Live process recovery is unguaranteed. |

The lifecycle implementation runs in `loomterm-daemon`. On-demand startup verifies the instance through its live same-user endpoint. A new run generates a new instance ID. The Registry owns each Terminal Runtime and reclaims it on Worker completion. Explicit stop rejects new Terminals and waits for resource reclamation. If a request times out, the Daemon retains the Runtimes that are still shutting down.

Windows uses a local named pipe restricted to the current user SID. The first pipe instance provides exclusive binding. Startup prefers OS-permitted breakaway and falls back to ordinary background creation when needed. Job membership is a platform implementation detail. An external Job or host can terminate the Daemon and its work Terminals. The Client uses instance identity to detect that change. Unix uses a lock and domain socket in a private directory, checks the peer UID, and starts the background process in its own session.

The remote GUI detaches on normal exit. Explicit Daemon stop reclaims work resources in order. Recovery has three layers.

- **Connection recovery** reattaches to a live Daemon and Terminal with their original process, grid, history, and Runtime state.
- **Work environment recovery** uses persisted Workspace, Tab, Pane, split, group, launch configuration, and working directory data to restore the layout and launch entry points in a new Daemon. Stage 2F provides the foundation.
- **Task recovery** is follow-up work for native Agent resume, recoverable sessions, context, and progress, along with Terminal History recovery. Restoring content and history cannot restore the prior OS process. Tasks with side effects require a user action or an explicitly authorized recovery flow.

## 8. Client, windows, and input

The Commands palette and pinned buttons dispatch the focused Pane's keyboard actions. The Daemon's Runtime clears history, scrolls, and resets input modes. Shell integration resets input modes at command completion for supported interactive shells, including while the GUI is detached.

One GUI Client is active with one main window and optional Settings, Reader, or Diff windows. Route duplicate launches through a defined single-instance path, with activation of the existing window as the preferred behavior. CLI calls and event subscribers leave the GUI slot available. The Daemon orders input and mutations per Terminal to avoid byte interleaving. Callers must specify the intended target and have authorization for semantic actions. The active GUI supplies dimensions. CLI control retains the current size.

Reuse ELYTerminal's three-column layout for Tabs and Groups, Terminal and splits, and Files or Git. Retain settings, themes, and platform integration. Preflight exercised the two component libraries, overlays, and focus within one native GPUI window.

## 9. IPC, Control CLI, and Events

The control channel reuses the same-user endpoint. Windows uses named pipes, and Linux and macOS use Unix domain sockets. The Daemon and Control CLI share the IPC library. Each connection carries one JSON RPC 2.0 call with a request ID. A four-byte big-endian length caps messages at 64 KiB. Responses carry the request ID, Daemon instance identity, and either a result or a structured error. Capability discovery returns the protocol version.

Methods cover start, status, stop, Terminal creation, list, inspect, close, input, resize, bounded history reads, and Runtime configuration and palette updates. The Terminal ID includes the Daemon instance identity. Creation explicitly supplies a working directory and can carry a program, arguments, environment, geometry, Runtime configuration, and palette. The Daemon owns the Terminal.

Events use a bounded journal and an instance-scoped monotonic cursor. The journal retains 256 entries and serves at most eight per page. Lifecycle notices are ordered. Metadata and Surface events signal that clients can read current state. When a cursor expires, clients read the current list and state and resume from the new cursor. Long polls can occupy at most two of eight connection slots.

Enforce per-user and product-instance identity, request validation, and bounds on frames, queues, images, and resources. Keep PTY drain independent of GUI and slow CLI clients. Preserve reliable delivery or explicit errors for input and lifecycle controls. Use stable object identities, state revisions, reconnect, and full snapshots. Begin with bounded full snapshots and evaluate deltas, scroll patches, and blob deduplication against measurements.

The CLI supports Daemon control, necessary Tab, Group, Pane, and Terminal management, input/output, and events for Agents. With the GUI closed, CLI and Agent callers can create work Terminals that a later GUI connection discovers. Commands, arguments, permissions, output, and error shapes are open. Future interactive single-Terminal Attach and abbreviated commands are tracked in [TODO](todo.md).

The Daemon captures the visible viewport under the Term lock, then compares rows, encodes pages and sends them after releasing the lock. Pages identify the instance, Terminal and capture revision. The native Client updates its render cache after validating all pages. Lease renewal and ordered input run separately from page reads. Releasing the single GUI lease leaves work Terminals in the Registry.

On Windows the Daemon tries to retain a handle to the Named Pipe peer when granting a GUI lease. A fresh attach can reclaim the lease once that handle confirms the old process exited. Lease expiry applies when process identity is unavailable. This check requires no background polling.

## 10. Persistence and system integration

Detach preserves running work. Across Daemon restarts, persist Tabs, Groups, Split Layout, configuration, and launch data such as program and directory. Process and terminal history recovery are outside this contract. Restore only configured launch information and keep one writer. Choose the storage format and atomic write and restore strategies after evaluating existing ELY save and settings code.

Windows users can explicitly select Loomterm as the default Terminal. The COM activation entry point can start the user Daemon, and a running Daemon receives subsequent requests directly. The Daemon owns the adopted ConPTY and Terminal Runtime, adds the session to the Workspace, and returns its pipes to the caller. The active GUI receives an activation event. When no GUI is running, the Daemon starts the paired Client. Verify the default selection and cross-process activation in an isolated Windows user session.

## 11. Extensions and migration

Retain Files, Git, Diff, Settings, and shell integration. Extend Agent features from existing OSC reporting, process discovery, and shell integration. Reader, Previewer, and plugins are future directions. Design interfaces when their features require them. Evaluate old Loomterm's startup locking, product paths, lifecycle, IPC and Surface algorithms, Agent detection, Reader Core, and native test cases against the new ownership model and licenses. [Future features](todo.md) · [Implementation design](design.md)

## 12. Acceptance constraints

- A work Terminal has one authoritative owner. Detach preserves the work process and terminal state.
- Regress inherited native behavior before and after extraction, especially IME, input, wide characters, scrolling, search, clipboard, Kitty, Split Layout, Shell Integration, and default-terminal support.
- Headless Runtime parses output, handles required queries and process exit, and exposes observable CPU, memory, IPC, history, image, and queue bounds.
- Demonstrate end-to-end correctness before optimizing. Use native evidence for native acceptance.
- Preserve pinned sources, provenance, licenses, and acceptance evidence. Release, system default changes, and history migration follow their respective authorization scope.

## 13. Current implementation and open work

`loomterm-runtime` is a standalone Cargo library. It provides PTY ownership, launch and configuration, shell integration, metadata, history maintenance, and logical graphics. Its build script stages the target's bundled ConPTY files. The GUI and Daemon share this Runtime. GPUI, Ely components, GPU textures, and system clipboard integration belong to the Client. CI checks the Runtime dependency closure independently.

| Preflight evidence | Result |
| --- | --- |
| Same-window GUI, Daemon lifecycle, and minimal cross-process Surface (V01, V04, V05) | Passed within POC scope. |
| Original application, full headless extraction, and system default-terminal Handoff (V02, V03, V06) | The independent MSVC baseline subsequently passed native build, tests, and smoke. Full Runtime extraction, physical Windows input and complete desktop interactions, and real system Handoff are assigned to the relevant features. |
| macOS and Linux | Static review. Native regressions are pending. |

Physical crate boundaries, Runtime concurrency, endpoint and protocol details, resource limits, timeouts, and persistence formats follow implementation evidence. [Implementation design](design.md) · [Windows baseline](upstream.md#validation)

## 14. Source references

- [Pinned ELYTerminal tree](https://github.com/ELY-Open-Source/ELYTerminal/tree/f62f081f3f2cad6b779a9a9678be513739206933) · [Upstream product design](https://github.com/ELY-Open-Source/ELYTerminal/blob/f62f081f3f2cad6b779a9a9678be513739206933/PRD.md)
- [Cargo manifest](../../Cargo.toml) · [Pty](../../src/term/pty.rs) · [TerminalView](../../src/term/view.rs) · [Event handling](../../src/term/view/events.rs) · [Frame](../../src/term/frame.rs) · [Graphics](../../src/term/graphics)
- [Session model](../../src/sessions.rs) · [Groups](../../src/workspace/groups.rs) · [Persistence](../../src/sessions/saved.rs) · [Control](../../src/control.rs) · [Windows Handoff](../../src/defterm.rs)
- [Ely-GPUI-Components](https://github.com/ELY-Open-Source/Ely-GPUI-Components/tree/54d80b58ab78619cac552e7f88fa4f3172e39bcd) · [gpui-kit documentation](https://gpui-kit.com/docs/) · [Legacy Window draft PR](https://github.com/Mahjong404/Loomterm/pull/1)
