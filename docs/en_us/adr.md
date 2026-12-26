# Loomterm architecture decision records

[简体中文](../zh_cn/adr.md) · English

## Platform and upstream

### Adopt ELYTerminal as the native terminal baseline

Loomterm needs mature terminal interaction, GPU drawing, and Windows system integration. Use the pinned ELYTerminal source, its Alacritty/VTE forks, ConPTY, and GPUI platform forks. The previous project supplies lifecycle and test experience. Port work when it fits the new ownership boundary, licensing, and practical benefit. [Upstream and versions](upstream.md)

### Keep a single GPUI type system

Use Ely-GPUI-Components first and gpui-kit where needed. In preflight, both component libraries and a real terminal drew in one GPUI 0.3.8 window, including overlays and focus restoration. Kit 0.7.2 is compatible with the pin. Retaining the platform forks preserves DirectWrite, mixed clipboard, and window fixes. Initialize Kit assets and themes when a Kit component is adopted. [Dependency boundaries](upstream.md)

The 0.2.8 port aligns Ely and Kit on GPUI 0.3.14. The Commands palette reuses keyboard actions. Terminal commands and shell input-mode resets run in the Daemon Runtime. Record the upstream release SHA separately so future ports can compare against the last imported version. [Upstream and versions](upstream.md)

In v0.1.0 R0, removal of the unused `gpui-kit` dependency supersedes the supplemental component choice above.

R0.2 moves to GPUI 0.3.0. The upstream implementation drops files on Windows clipboard writes and delivers clicks through a dialog to a lower control. Replacing only the platform backends produces incompatible AccessKit types. The root workspace therefore pins the [same patches](upstream.md) as Ely to preserve a single type system.

### Prefer MSVC on Windows

Use MSVC and Visual Studio Build Tools to align Windows compilation, execution, and system integration validation. Retain GNU and MinGW as a fallback. [Build and validation](develop.md#build-and-check)

## Runtime and product model

### Give the per-user Daemon ownership of work terminals

GUI and automation caller exit are connection lifecycle events. The Daemon owns the sole PTY, parser, and process, so Detach preserves real Shell state. On-demand startup and idle shutdown limit resident cost and let normal startup run without login configuration. Recovery of the work environment and tasks provides reliability after external termination. [Lifecycle](architecture.md#7-daemon-lifecycle)

### Use the PTY input channel for core protocol replies

Handling core writes and pixel-size replies in the Runtime Listener keeps them available while the View event pump is paused or absent. Startup and resize use the same fitted dimensions. The Listener runs during parsing and reads a size snapshot updated by resize, avoiding a second acquisition of the Term lock. The existing EventLoop input channel preserves reply order without another thread. [Runtime and rendering](architecture.md#6-runtime-and-rendering)

Color queries also receive replies during parsing. Alacritty passes the OSC override visible to each query to the Runtime Listener, so sets, queries, and resets take effect in stream order within a single output batch. The Listener uses the RGB snapshot when there is no override. Palette updates share the Term lock with parsing, and replies reuse the existing input channel. Alacritty's default callback still emits the existing color request event for other consumers. [Runtime and rendering](architecture.md#6-runtime-and-rendering)

### Release the PTY on the Worker before publishing completion

The pinned Alacritty EventLoop returns ownership of the raw PTY. Use the existing I/O Worker to drop the returned EventLoop and parser state before signalling completion and making a join available. Pane and window closure stay free of native blocking waits, with no extra cleanup thread per Terminal. Apply Windows startup handle and pipe fixes to the pinned fork source while retaining its terminal protocol and Handoff path. [Runtime and rendering](architecture.md#6-runtime-and-rendering) · [Upstream provenance](upstream.md)

The pinned OpenConsole emits DA1 at startup and waits for up to three seconds. A native probe observed HPCON closure returning first while the output pipe and work process stayed open until handshake timeout. The existing pipe threads match the startup sequence and complete that reply independently of EventLoop shutdown. Teardown waits with a deadline for the reply to be written and then reclaims resources under the existing contract. The system ConPTY fallback and external Adopt continue using their regular protocol path. [OpenConsole startup source](https://github.com/microsoft/terminal/blob/v1.24.12741.0/src/host/VtIo.cpp#L179-L218)

### Pass Runtime configuration by value

SettingsStore persists application settings. Runtime launch and live updates share a snapshot of the fields users can change. Alacritty continues to own the applied defaults and compares fields before updating them. The dedicated update path reuses primary-grid history handling, preserves VT-controlled cursor and keyboard state, and avoids repeated title events or redraws. The existing Term and Worker lock order coordinates it with resize, protocol output, and stop. [Runtime and rendering](architecture.md#6-runtime-and-rendering)

### Aggregate metadata during the output scan

Reuse `Tapped` for protocol recognition and holder detection. Apply shell and agent state as the Worker reads each complete sequence. Metadata has its own lock, while ordinary text follows the existing scanner and VTE path. The Client coalesces display changes and retains the title, state, or command duration associated with notification triggers. Borrowing fields on demand preserves the existing record capacity and allows headless callers to read state with no event consumer. [Runtime and rendering](architecture.md#6-runtime-and-rendering)

### Maintain history in batches on the PTY Worker

Reuse the EventLoop and two-second idle policy so headless sessions can compact their history. Each grid tracks pending bits by physical ring slot. Scrolling marks rows entering history, and decoding marks slots with newly materialized copies. Resize, reflow, and storage layout changes rebuild the index against the new bounds. Maintenance tries the fair Term lock without blocking and examines up to 64 rows per batch, with smaller batches for wider grids. This preserves the PackedRow encoding, viewport protection, and on-demand recovery while shortening individual lock holds for long histories. When both grids have no eligible work, the Worker waits for PTY or history activity. [Runtime and rendering](architecture.md#6-runtime-and-rendering)

### Compile the Terminal Runtime independently

Put the terminal engine that already runs without a GPUI Application in `loomterm-runtime`. The GUI and Daemon both depend directly on this implementation. A separate package lets CI verify the actual dependency closure against the workspace lockfile. Shell quoting, prompt marks, clipboard protocol data, and logical graphics belong to the Runtime. Drag and drop, navigation, permission UI, and GPU textures belong to the Client.

### Identify the Daemon through its local endpoint

Launchers read readiness and a randomly generated instance ID from the same-user control endpoint. Windows retains ownership of the first named pipe instance. Unix holds an exclusive file lock across socket binding and cleanup. OS-owned resources arbitrate startup, shutdown, and crash recovery. Terminal IDs identify their owning instance, and Runtime Workers wake the Registry after shutdown. The Daemon waits for connections, completions, and idle deadlines.

### Verify Windows service behavior and process independence separately

V04 observed a Shell inside a Job retain its variables and working directory across Client exit. Closing the final handle to a controlled kill-on-close Job terminates its members. A three-level test also showed that explicit breakaway can leave a process in an ancestor Job. WezTerm uses `DETACHED_PROCESS` for console isolation and permits its server to run within a Job. [Windows Jobs](https://learn.microsoft.com/en-us/windows/win32/procthread/job-objects) · [WezTerm startup source](https://github.com/wezterm/wezterm/blob/20240203-110809-5046fc22/wezterm-mux-server/src/main.rs#L145-L154)

Loomterm first reuses a ready same-user instance. Startup prefers breakaway when immediate Job permissions allow it and can attempt ordinary background creation if the query fails or the OS denies explicit breakaway. Herdr CLI includes immediate Job kill-on-close in its readiness check, while Herdr Core permits ordinary background creation in general environments. Historical measurements and production process regressions show that Job membership and Shell survival across Client exit are distinct. The unified startup and status contract describes instance identity, readiness, and connection outcome. It supports ordinary operation under a host and portable use without login startup. Herdr's `ExecGroup` owns a separate Job for work process cleanup. Loomterm retains ConPTY close, drain, and reap ordering and the Handoff ownership boundary. [Herdr CLI](https://github.com/herdrdev/herdr/blob/e8d7d9705a7a2c89cef4dd42079379f05685af87/src/platform/windows.rs#L1656-L1701) · [Herdr Core](https://github.com/herdrdev/herdr-core/blob/d21484342a1431b018f41e753b328ad049983649/crates/herdr-core/src/platform/windows.rs#L574-L674) · [ExecGroup](https://github.com/herdrdev/herdr-core/blob/d21484342a1431b018f41e753b328ad049983649/crates/herdr-core/src/platform/windows_exec.rs#L124-L176)

Windows startup disables handle inheritance in `CreateProcessW`. This lets CLI callers see EOF after the launcher exits while the Daemon remains live.

### Reuse tabs and splits with separate Pane and Terminal identities

Preserve optional grouping and split layout while separating work identity from layout leaves and GPUI entities. Move, group, and rename operations retain the Terminal. The product uses one active GUI and a shared control and events boundary for multiple CLI callers. [Domain model](architecture.md#4-domain-model)

The Daemon is the sole writer of the layout. Revision checks reject edits based on stale views, and atomic replacement keeps a complete snapshot available. The recoverable layout stores launch details. Opening a Pane explicitly starts a process, so restarting does not rerun work from the previous instance.

### Let the Daemon adopt Windows Handoff sessions

System COM activation can arrive before the GUI exists. The activation entry point starts or connects to the Daemon, which adopts the ConPTY and adds the layout object before returning the communication pipes. Session ownership is independent of the GUI lease. Adopted Windows processes and handles stay out of the persisted layout. Users can restore the default-terminal selection registered by the current Loomterm installation. [Persistence and system integration](architecture.md#10-persistence-and-system-integration)

### Deliver control events through a bounded journal

Workspace Terminal metadata progresses independently of visible Surface updates. Hidden Tabs can receive status changes without fetching their viewports. Directory projection distinguishes the local path from the SSH source so that local Files and Git operations use the explicit local directory.

Short-lived connections share one request protocol. Events use long polling with a separate capacity limit and a bounded journal. The PTY Worker emits coalesced state-change wakeups. An expired cursor explicitly requires recovery from current state. This bounds the cost of paused subscriptions and recovery while reserving connection capacity for regular control requests.

### Commit viewport pages at a single revision

The Daemon retains one capture per visible Terminal and up to four recent hidden captures under a shared memory budget. Visibility and keyboard focus are tracked separately under one GUI lease. Pages identify the instance, Terminal, and revision. Row deltas also identify the base revision. The Client validates pages before replacing a render cache and fetches a fresh snapshot on expiry. One watcher rotates visible views and interleaves layout pages with Terminal updates. A separate worker fetches pixels. Releasing the lease leaves Terminals in the Registry.

Windows can reclaim a GUI lease on the next attach after the peer's process handle signals exit. This avoids waiting for expiry after a crash and permits a single handle per owner. The Daemon obtains the identity from the pipe, then retains the handle across requests. It relies on expiry if it cannot obtain a handle.

### Version image pixels and page them separately

The Daemon projects placements and immutable pixel references under the existing Term-to-Graphics lock order. Placements can share a pixel version. Surface updates carry references, and a separate Client worker fetches and validates 36 KiB pixel pages. Text updates can reuse the same version. Replacement, deletion, and Terminal switches invalidate old work. Each viewport can project up to 128 placements and 64 MiB of distinct pixels, with pages carried by the existing 64 KiB control frame. Large-image measurements inform further changes to base64 and short-lived connections.

The Client tracks image publication for each view attachment so switching back to the same Terminal can publish valid cached pixels again. Search ranges travel with the corresponding Surface revision. The Daemon projects bounded visible matches from the active Grid, invalidates the selected match coordinates when the Grid changes, and the Client draws matches for its current query.

Clipboard requests are scoped to the GUI lease, active Terminal, and request identifier. The Client reuses the existing consent interaction and claims authorization once before committing an OS clipboard write. The Daemon bounds the queue and request lifetime. Read replies are delivered as complete OSC frames, and extended-protocol writes use the existing pending input budget.

The Client retains recent pixel versions for visible animations, with an additional budget of 64 frames and 32 MiB. Stopping, hiding, or replacing an animation clears those frames. GPUI releases invisible textures according to the current viewport. OSC 99 notifications use a bounded queue, with IDs and active lists scoped to each Terminal. Replies validate the GUI lease and source Terminal. Without a system close callback the Client reports `untracked`.

## R0 decisions for the v0.1.0 redesign

These findings inform the next interface review under the [design](design.md). Probes stay in tests and benchmark scripts. Production retains its existing behavior.

- **Dependencies**. The upstream GPUI and minimal patch trials did not cover all reachable paths. Pin one patched GPUI 0.3.0 source with the updated Ely components. Check for a single type graph and GUI-free headless dependencies. Reassess each patch at upgrades.
- **Principal origin**. Assign a dedicated Job at process creation on Windows. Check local peer credentials and managed session membership on Unix. Another environment may lack the ownership index. Existing consoles and new sessions can fall outside the evidence. Require positive proof and classify missing or conflicting evidence as `UnknownPrincipal`. Granting `Owner` requires independent proof of external origin.
- **Input and reading**. Retain PTY reads, parsing and exit draining. Serialize input, protocol replies and resize per Terminal. Check authority at the actual writer and wait for pending I/O to settle before acknowledging revocation. Count only confirmed bytes and never automatically retry uncertain deliveries. Require a separate read receipt matching the current work identity, publication epoch and binding.
- **Views and media**. Keep one Grid and one effective size. Resolve each observer's anchor to a read range, remap it on reflow and invalidate it explicitly on eviction. Move media reads and decoding to bounded background work. Recheck instance, image, generation and screen state before publishing so slow reads do not stall input or shutdown.
- **Windows updates**. Prioritize a staged executor outside the installation. Drain all environments and take an exclusive installation lock. Defer replacement on unknown occupancy. Held factory references remain usable after COM suspension. Explicitly reject new work, revoke registration and register from a fresh process after rollback. Retain the journal through package health checks. Real signatures, cold activation and power loss recovery require release environment tests.

## R1 decisions for the v0.1.0 refactor

- **Management access.** A missing match in one provider's job or session index cannot prove external origin across environments. R1 headless validation uses an independently enrolled local launcher. In an empty isolated root or a verified stopped environment, a trusted operator saves the output of `loomterm-service --launcher-identity` as `.owner.json` separately. Run the command directly from the same external launcher. It only prints OS evidence. Neither the CLI nor the online service can enroll a caller. The service checks the peer's direct parent, creation stamp and managed membership on each connection. Enroll again after changing launchers or confirming a copy. Unverifiable callers stay restricted. Deliberate edits by the same OS user are outside this boundary.
- **Work and receipts.** The service serializes admission and keeps blocking transport I/O on bounded workers. A creation receipt stays live until work completes. The instance retains completed receipts for a limited time. At capacity it refuses new writes while retaining the stop path. A request ID retrieves the original receipt. Waiting on the terminal ID retrieves the outcome. Only bounded text and exit results survive terminal completion. Unknown delivery never causes automatic replay. Results expire when the service stops.
- **Scope.** The existing Desktop, Daemon and Runtime remain. The new headless programs use separate versioned endpoints and explicitly selected environments, leaving legacy state untouched. Wire formats and limits remain provisional pending dual-host and approval testing.

## R2 decisions for dual hosting and two connections

- **Ownership.** Only the lock holder accepts work in an environment. A policy change records a desired mode. The live host retains routing, with Local declining new work until the user ends existing work. Service survives a detached frontend. The next host starts under the new policy after lock release. Both hosts share admission, receipts, layout transactions and draining. The windowless Local test driver `loom-local-harness` stays out of release packages.
- **Results and persistence.** Each instance records a contiguous range of successfully issued work IDs to distinguish never-issued, evicted and prior-instance results. Track the process before saving layout. On failure retain the live object and pending layout and report the storage error. A stop acknowledgement and a confirmed exit are separate events. Restoring a layout never replays a command.
- **Control and media.** The control connection owns the lease. A one-use ticket for an authorized view binds the instance, lease, subscription and view, with a separate OS peer check. Each media connection pulls a complete projection or raw image for a revision. Recheck liveness between chunks. Refetch lost or mismatched frames and restore only subscriptions on reconnect. Hidden snapshots, reassembly and completed objects share the client budget. The server limits parallel transfers and outbound memory separately. Local uses shared references with budget reservations.
- **Presentation and input.** A terminal has one Grid and effective size. Views own independent anchors with explicit eviction. Only the controlling view can resize. Publish the size after platform confirmation. The authority encodes logical keys and paste against live modes independently of delayed client notifications. Queue acceptance does not establish that the child read the input.
- **System boundary.** The Windows relay uses a verified host in the same installation. Service duplicates handles from the verified relay process. Build the legacy Daemon host separately and retain its historical filename in the legacy packaging area. A hidden top-level window or Unix signal requests host draining. In-memory registration leaves the default terminal untouched. Desktop activation and actual installation remain future checks.

## R3 decisions for headless collaboration, approval and write ordering

- **Submission and revocation.** Each terminal orders input and resize operations in a bounded queue. Recheck authorization, control generation and expiry at the native writer on Windows or the PTY event loop on Unix. Invalidate affected grants before waiting on a writer barrier so handback cannot revive queued input. Human takeover locks out agent writes. Detach, disconnect and expiry release the holder. Explicit handback clears the lock. Display settings and unrelated revocations preserve valid writes. Report confirmed progress or `DeliveryUnknown` on partial writes or lost receipts. Clients can query the original request ID without replay.
- **Approval scope.** Continue to verify OS peer identity. In headless mode the Owner explicitly enables simulated approvals. Otherwise cross-terminal requests return `approval_required_no_gui`. Resolve the target at request time and bind the source terminal, instance, business request, action, scope and expiry. Freeze one command's output at approval for a single claim. End command streams on completion, timeout or revocation. Approval never replays writes. Workspace trust ends with the source terminal or instance and respects human locks and the control plane boundary.
- **Commands and events.** The runtime observes OSC 133, alternate screen transitions and OSC 7502 in order. Require a confirmed idle prompt, no draft and input authority for `run`. Wait by command ID and retain bounded text for the current or most recent command. Fail explicitly on unavailable output. Long polls retain bounded cursor history and connections. A gap requires a fresh snapshot. CLI views render server text projections. Reconnection restores observation or requests control again.
- **Agent facts and read receipts.** Workspace CLI policy gates L1. The terminal continues to parse L2 independently. An L1 binding suppresses lower priority reports until the command or terminal ends. Check session, task and source sequence before accepting updates. Input, automatic replies and queries on the new hosts preserve unread state. Consumption requires an explicit acknowledgement or a focus report matching the current desktop lease, visible pane and publication generation.

### R4 Native desktop surfaces, capability slices, and the security entry

R4 uses a GPUI Canvas in `loom-ui` as the Desktop terminal surface. The Canvas accepts a `TerminalGrid` snapshot and `TerminalInput`, rounds the viewport to the measured cell grid, and keeps the scroll anchor separate from control capability. `UiTerminalView<S, C>` stores only the `TerminalViewSurface` and `TerminalControl` slices. Its type has no PTY ownership or terminate/stop capability. The window host is split between the entry point and a Provider backend module. LocalBackend and RemoteBackend use the same snapshot and input path.

The sidebar, approval modal, read-only Files/Git panel, settings, and tray use side-effect-free models. Repository groups use all Pane probe results with a TTL cache. Agent FocusReport is consumed only when the lease, focus, non-occlusion, and ready surface conditions all hold, with a monotonic epoch. Approval requests require a matching lease and a live expiry. Human takeover requires an explicit handback. The read-only panel stays under its root and rejects stale asynchronous results. A damaged `policy.toml` produces restricted effective values while preserving the user draft. The tray defaults to off. The non-hideable 40px security entry reports trusted sessions, pending approvals, and `Draining(Wait)`.

The consequence is a separately compilable and testable three-surface Desktop skeleton with explicit security boundaries. The GPUI Canvas currently paints text and a cursor. Kitty textures and physical window interaction remain V5 review boundaries.

### R4 Windows Handoff routing and isolated validation

Default-terminal activation first reuses an online instance. Without one, Service mode routes to Service, and work remains discoverable in Service if Desktop activation fails. Local mode routes only to Desktop Local and never starts Service implicitly. The pure `loom-platform::route_handoff` function records these decisions. Isolated validation uses a deterministic private CLSID string derived from `LOOMTERM_ROOT` and never writes the real `HKCU\Console\%%Startup` key. Desktop accepts `--handoff-launch` and explicitly creates a terminal through Local Provider.

This preserves the existing `loomterm-handoff.exe` Service COM adoption and single-online-instance authority while making the Local entry point testable. Real Chinese IME, cross-display DPI, a physical tray icon, and the final COM registration boundary remain V5 manual review boundaries.
