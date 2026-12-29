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

## R4 · Native desktop and dual hosting

### Instances, leases and capabilities

Desktop acquires a GUI lease before subscribing to any terminal so it can manage work even when the business CLI is disabled. A live instance retains routing authority. Otherwise, Desktop opens Local in process or starts Service on demand according to policy. After checking the user, process identity and managed origins, IPC can recognize the Desktop executable in the same installation as an external Owner. Normal desktop startup requires no pre-existing `.owner.json`. The three-way origin rules still govern managed callers and conflicting evidence.

The desktop worker uses `WorkspaceRead` and `WorkspaceAdmin` for workspace reads, pane creation and closure, approvals and policy changes. Layout mutations carry `expected_layout_rev`. LocalBackend and RemoteBackend both implement `TerminalViewSurface` and `TerminalControl`. `UiTerminalView` borrows only these capabilities and a view key. The canvas receives projected frames and sends messages for keys, revision-bound paste, scrolling and control-view resizing. Window management commands handle termination.

### Presentation, focus and approval

Local drives the host event loop. A separate Watch long poll serves remote connections. The worker coalesces dirty views, publishes the latest state through a single-slot channel to GPUI and periodically refreshes metadata. The side panels and pane tree respond independently to window width. The canvas uses measured font metrics, column-row cursor coordinates, ANSI styles, IME preedit and Kitty images. Desktop caches textures by image version.

The sidebar groups each tab using all its panes and relies on the domain model to filter and select representative agents. On the next frame, Desktop rechecks focus, occlusion and the binding before acknowledging presentation. The provider validates the lease, layout and focus sequence and consumes unread state by terminal, session and publication epoch. The focus sequence is independent of the publication epoch.

A live desktop can receive approval events. One-time access covers frozen output or a single command stream for a specific command. Users can revoke individual or all session trusts and must explicitly hand back human control. Losing the desktop lease clears pending and unclaimed requests. Closing Local with work or active clients requires confirmation before host shutdown. Closing a Service window detaches it. Reopening shows a pending shutdown and allows cancellation or forced termination.

### Storage and read-only panels

The provider holding `.lock` checks the policy revision and file digest before atomic replacement. Only authorization changes advance `auth_epoch`. On parse failure, cold startup uses restricted policy and a running provider retains its last valid snapshot. Both block business CLI access and preserve the draft. Desktop stores preferences such as language, reduced motion and automatic update checks separately in `desktop.json`. Update checks query the latest GitHub release.

To keep directory traversal and Git commands off the input path, the provider dispatches repository discovery and Files/Git queries to at most three concurrent workers. Repository results have a short per-directory cache. Panel generations support cancellation and rejection of stale results. Files checks the navigation root. Git runs with optional locks disabled after directory and repository configuration checks. Conservative checks can make some mounts or legitimate repositories with external configuration unavailable.

### Windows handoff and tray

The COM relay selects a live instance first. For offline Local it launches Desktop with `--handoff-launch` and waits for the instance before offering handles. Following Service admission, the relay attempts to activate or launch Desktop. Work survives a launch failure. The provider creates the terminal from six transferred ConPTY handles. Isolated experiments use cross-process COM with a private CLSID derived from the data root and leave the system default terminal registration untouched.

Windows Service manages the Shell icon on its shutdown notification window thread. The `service_ui.show_tray_icon` setting defaults to off and is independent of workload and desktop connections. The menu opens Desktop, shows the active workload count and offers a full exit. Hiding the icon keeps Service running. Shutdown removes the icon. Other platforms do not provide this Win32 tray and COM integration.

## R5

### Environment identity and recovery

Moving an environment preserves its identity. After explicit copy confirmation, the writer records the redo operation, removes the copy's launcher enrollment and commits the same new environment ID to both documents. Read-only discovery returns `StartUnknown` during recovery. Desktop can resume the transaction under the startup and writer locks even after enrollment has been cleared. Recovery checks both headers and previously published contents before proceeding. Independent changes preserve the evidence. Legacy roots are rejected before lock creation.

Layout commits check the environment and layout headers together. If persistence fails after PTY creation, the work remains discoverable in memory and the receipt carries the terminal ID, `layout_saved=false` and the storage error. The first foreground launch checks the layout revision. Replay uses the principal, request ID and launch arguments so a revision advanced by the launch itself is safe. A timeout or storage fault retains surviving IDs and the failure reason. Storage retries require the original commit. Forced exit with an unsettled marker requires zero survivors. Invalid policy drafts are preserved and a cold start limits access to management.

### Dual connections and resource budgets

On Windows, queued control and media requests signal a coalescing event to wake the host waiting for a new pipe connection. A successful connection racing cancellation is still accepted. Viewport projection is capped at 64 MiB and the remote client's receive budget at 96 MiB. Releasing references restores capacity after an oversized request is refused. The opt-in [Windows baseline](../../scripts/r5-baseline.py) and `r5_dual_connection` measure CLI round trips, host processing, input under backpressure, draining, reconnects and process resources. ConPTY and shell costs are accounted for separately. Reference timings support comparisons. Visible presentation needs separate validation.

### Windows whole-package updates

The installation directory defines the replacement boundary. Installed hosts authenticate the updater image and check managed origins over a same-user pipe restricted to status and explicit wait requests. The updater checks colocated processes and shared ConPTY files and returns occupancy details by default. `apply <package> --drain` requests orderly waiting and preserves live work. Apply again once those processes exit. An exclusive installation lock and a persistent transaction marker gate startup and COM handoff.

`loom-updater` verifies the Ed25519 manifest signature with the installed public key, strict SemVer precedence, the fixed inventory and SHA-256 hashes. The optional alias follows the installed selection. An external executor checks occupancy again and verifies a full backup before atomically replacing each file, including the updater. Health checks run before environment discovery. Desktop and Service exercise the terminal parser in memory. Failure restores the complete previous batch. Removing the transaction marker reopens admission. Use `recover` after interruption or run the retained external executor with `recover <install>` if the new updater cannot start. Callers read the inherited output pipe through EOF and use the final JSON result. Settings presents download URLs and SHA-256 from GitHub release metadata. Windows users select an extracted package folder to launch Apply. macOS and Linux provide download and hash-verification guidance only. Production release keys, package signing, and complete installation acceptance remain release-environment work.

## R6 · Release integration boundary

R6 retains the 15-member Cargo workspace and the Rust 1.100.1 MSVC baseline. It introduces no second GPUI runtime or update-download implementation. Full build triggers remain in `ci.yml`. Windows ZIP/NSIS and Linux packages have separate build scripts and checks. There is no general Release workflow in the current workflow set, so manual packaging does not establish publication or signing acceptance.

Installed Windows Handoff and isolated data-root activation use different CLSIDs. NSIS writes the exact LocalServer command for Loomterm's private CLSID and conditionally removes it by install ownership. Windows default-terminal delegation, cross-process Handoff, real HKCU selection, and install/removal behavior still need an isolated-account smoke check. Update Settings parses the platform asset URL and GitHub SHA-256, displays the hash, and opens the direct download. Users download the ZIP, verify its hash, extract it, and explicitly choose the package directory. Windows Apply launches `loomterm-updater.exe apply <package> --drain`. The updater validates the installed-key signature, version, and inventory before asking Providers to drain. It never force-terminates user terminals and does not silently download or apply updates. macOS and Linux provide download and hash-verification guidance only.

The Windows update transaction is limited to a candidate installed layout. The installation directory is the boundary for shared executables and ConPTY. Installed providers expose only authenticated status and explicit drain requests. The updater cannot force-terminate user work. A release installer must configure a trusted public key, register the actual installed inventory, and validate upgrade and rollback before claiming production automatic update support.

The macOS and Linux product boundary is a version check and download guidance with SHA-256 verification. It does not silently replace a running application. Source code and four-platform CI do not establish notarization, production package signatures, or release repository configuration. Installation, upgrade, rollback, and removal require separate platform release acceptance evidence.

## v0.2.0 · UI/UX and everyday terminal experience decisions

### Adopt a Winc-inspired card frame with linked layered glass (supersedes R4 blue-purple shell tokens)

The `v0.1.0` R4 native UI used text-only geometry specs, flat `#363B58` blue-purple fills, an always-visible divider handle, and a zero-padding terminal canvas. For `v0.2.0`, design is verified first via an interactive HTML prototype and implemented with restrained `Loom Neutral Dark / Light` defaults paired with `Acrylic` / `Mica` / `Mica Alt` backdrops and a user-adjustable opacity slider. Progressive surface alpha flows from `bg_window` (most translucent) → `bg_rail` (medium) → `bg_terminal` (slightly denser with `1px` subtle borders), degrading to opaque Winc cards at `100%`. All 14 bundled terminal presets sync with `ely_gpui_component::theme::Theme`.

### Move Settings to an independent auxiliary window (supersedes R4 in-window popover)

Adding material, opacity, theme, typography, shell/start-directory, mouse/clipboard, and Winc-style About/Updates controls outgrew a `610px` centered popover that occluded the terminal during adjustments. `v0.2.0` promotes Settings to a single-instance auxiliary `SettingsWindow` (six-section left nav + right cards), aligning with the single-main-window plus auxiliary-windows boundary while simplifying the main window's Esc stack to include the terminal find bar.

### Isolate backdrop and shell-detection FFI inside `loom-platform`

To keep `#![forbid(unsafe_code)]` on `crates/loom-ui` and `apps/loomterm-desktop` and preserve the GPUI-free headless closure (`INV-01`), Windows 11 Mica detection, the Windows 10 Acrylic drag-smoothing hook (accepting a raw `isize` window handle), cross-platform shell detection, and home directory resolution live in `crates/loom-platform::{backdrop, shells}` behind safe APIs.

### Limit protocol and snapshot changes to backward-compatible minimal extensions

Everyday terminal UX reuses the existing dual-host, three-state origin auth, and single-writer commit barrier architecture without rework. Supporting scrollbars, rich text flags, cursor shapes, and full-history search requires only `#[serde(default)]` additions to `ViewportSnapshot` (`history_size`, `cursor_shape`) and `Style` (`flags`), new `Action::ScrollAbsolute` and `Action::Search` operations, and raising `loom-provider`'s default scrollback `HISTORY` to `10_000` lines while keeping single-frame projection and media budgets unchanged.

### v0.2.1 · Unified frosted tokens, spring-damped motion, and five compact Agent status styles

Hands-on review of `v0.2.0` identified opaque popovers over glass, scattered radii/font sizes, minimal UI motion, and bulky `28×28` sidebar monogram badges. `v0.2.1` standardizes on `12/8/6px` radii, `11/12/13px` type sizes, `88%` frosted overlays, and floating-capsule active states; adds `180–240ms` interruptible spring-damped motion (zero animation on terminal grid output); recalibrates light-mode status colors to separate red and amber; and replaces the bulky badge with five pill-free, animated Agent status styles selectable in Settings (defaulting to `18px` geometric glyphs).
