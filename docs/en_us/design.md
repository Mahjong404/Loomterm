# Loomterm Active Design

[简体中文](../zh_cn/design.md) · English

This is the workspace for technical designs under discussion, awaiting approval, or approved for implementation. When an implementation takes effect, move the durable rationale to [ADR](adr/README.md), document the adopted boundaries in [Architecture](architecture.md), and remove the completed topic here. PRs, issues, and Git retain implementation and validation evidence.

---

# Loomterm v0.1.0 Refactoring Design Specification

Status: R0 technical validation kickoff baseline (pending implementation; does not constitute merge or release authorization)

Loomterm is a native Terminal Workspace for developers, power terminal users, and AI Coding Agent workflows. It is Terminal-first, Windows-first, and cross-platform across four target platforms. This document is the single authoritative design specification for the v0.1.0 breaking refactoring.

**Freeze & reading conventions**: Contracts freeze in three stages (see §16.1)—externally observable behavioral invariants and state ownership freeze at R0 kickoff; cross-module contracts freeze after R0–R2 real-process experiments; public CLI, IPC, and storage schemas freeze after dual-provider verification. Internal crate layout, lock structures, and buffer thresholds may adapt to measurements without weakening committed semantics. P2/P3 deferred items must not be promoted into v0.1.0 release gates.

---

## 01 · Core Decisions Summary

| Topic | Adopted Decision | Section |
| --- | --- | --- |
| Compatibility & release cadence | Full breaking refactoring from v0.0.1 to v0.1.0; no legacy data migration (while protecting legacy data and running legacy instances from corruption or accidental termination); no Stable or prior-protocol promise before 1.x; no Alpha/Beta/RC releases before v0.1.0 | 02, 14, 15 |
| Entry points & runtime modes | Desktop, CLI, and Service are separate entry points; each environment runs strictly Local or Service (mutually exclusive); full installers enable Service by default; any online instance owns routing until cleanly stopped | 03, 04 |
| Windows binary layout | Install root holds `loomterm-desktop.exe`, `loomterm-service.exe`, `loomterm-handoff.exe`, `loomterm-updater.exe`, and the bundled ConPTY trio (not on PATH); `bin/` holds only `loomterm.exe` (and optional `ltm.exe`) on user PATH | 07, 09, 15 |
| Windows portable ZIP | Portable ZIP distribution and removable-media mode are deferred to P2 (post-v0.1.0); v0.1.0 retains environment identity, per-file `SafeStore` fencing, and `LOOMTERM_ROOT` isolation (cross-environment isolation remains mandatory) | 05, 15 |
| Tray & exit semantics | Tray toggle lives in `service_ui.show_tray_icon`, default off; background work, errors, or alerts never auto-enable it. Local window close warns and terminates orderly; Service window close detaches by default | 04, 05 |
| Policy single source of truth | Runtime mode, workspace CLI access, tray, and recovery settings live in `<data_root>/policy.toml`; v0.1.0 provides no toggle to disable the last local Owner management path; external edits support hot reload and malformed-file protection | 05, 11 |
| Threat model & 3-state auth | Same-user defense against AI misrouting and prompt-injection blast radius (not an OS kernel sandbox). Server classifies callers fail-closed by OS origin: `Owner` / `TerminalPrincipal` / `UnknownPrincipal` (restricted by default, never auto-escalated); cross-terminal read & session trust use GUI approval | 10 |
| Input commit & revocation barrier | Per-terminal control transfer, write admission, and Resize share a single-writer commit order and revocation barrier; revocation ack guarantees zero new commits under old authority, and partial writes report honest progress or `DeliveryUnknown` | 07, 10 |
| Workspace & repository grouping | `Workspace → optional Group → Tab → Split Layout → Pane → TerminalView / Terminal` are decoupled. Default grouping inspects all Panes in a Tab (multiple logical repos go to Mixed Repositories, P0); manual Group keeps Core model and minimal CLI while hiding Desktop UI | 06, 08 |
| Agent states & filtering | Internal facts `Working / Blocked / Error / Done` (auxiliary `Idle / Unknown`), ordered by `(TerminalId, AgentSessionId, task_id, source_seq)` to prevent late-event clobbering. Attention filter = `Blocked ∪ unread Error ∪ unread Done` (read Error remains in Failed filter) | 08 |
| Visual & motion scope | v0.1.0 implements only the identity-fused status badge and reduced-motion static states with standard easing tokens; v0.2.0 UI/UX redesign (Winc card frame, linked layered glass, independent settings window, everyday UX) lives in §8.1; matrix-dot/linear-icon alternatives and LUMEN physics are deferred references | 08, 13 |
| Files / Git boundary | v0.1.0 provides a read-only lightweight right panel (autonomous browsing + current repo branch and `git status`), queried asynchronously with limits on the target Host Provider | 08, 11, 12 |
| GPUI & dependency stack | R0 removes zero-reference `gpui-kit`, migrates to official `zed-industries/gpui` 0.3.0 and migrated `Ely-GPUI-Components`, and audits toolchain MSRV (pinned `1.98.1` vs upstream `1.100`) and ELY platform patch diffs | 13 |
| Auto-update boundary | Windows installer full auto-update (cross-env coordination + rollback) is P0; macOS/Linux version check and verified download guidance is P0, with native notarized auto-update and DEB/RPM repos deferred to v0.2.0 | 15 |
| Execution & release boundary | Headless CLI, origin auth, and Agent loop (R3) precede Desktop UI (R4); SSH multi-Host, Home, and 3rd-party extension PoCs move to R5 optional research off the local release critical path | 12, 16 |

---

## 02 · Baseline, Retained Assets, and Pre-R0 Steps

Anchor commit: `main` `b9e5bb6` (v0.0.1 release `e438365`). From v0.1.0 onward, Loomterm evolves independently of ELYTerminal while retaining provenance, attribution, and MIT / Apache-2.0 / Ghostty licenses (see [Upstream](upstream.md)).

### 2.1 Pre-R0 Repository Cleanup (Completed on `main` before cutting `stage/r0`)

> Repository governance prerequisites; not part of R0 code deliverables.

1. **`#43` (combined validation)**: Close without merging.
2. **`#38` (Loom Visual Identity 1.0 icons)**: Merge into `main` first to lock brand/packaging assets as the baseline.
3. **`#42` (regression fixes `#35/#36/#37/#39/#40/#41`)**:
   - If CI is green and conflict-free, merge into `main` so `crates/runtime` and Shell Hook fixes enter the baseline directly;
   - Otherwise close `#42`, port `#35` (sync-update final line on exit), `#37` (Bash `PROMPT_COMMAND`), `#40` (Shell CWD reporting), and `#41` (Surface metadata budget) into `loom-runtime` during R0, and carry `#36/#39` over as regression intent.

### 2.2 Retained Assets and Verified Codebase Constraints

- **Legacy protection vs legacy migration**: v0.1.0 does not migrate v0.0.1 data or protocols, but new endpoints and storage paths must remain distinct so legacy files and running legacy instances are preserved untouched and clearly reported.
- **Reuse verified engine, replace blocking adapters**: Expanding rewrite scope requires identifying which new behavioral acceptance criterion fails under reuse.

| Asset / Verified Source Fact | Refactoring Treatment & R0 Verification Points |
| --- | --- |
| `crates/runtime` | Retain core engine (PTY/ConPTY/OpenConsole DA1 handshake & drain, Alacritty VTE, Grid, 2s idle scrollback compaction, Kitty logical graphics & replies). Address four verified facts: (1) `crates/runtime/src/term/pty.rs:445–483` enforces `conpty.dll`/`OpenConsole.exe` beside the current exe (satisfied by the new install-root layout); (2) `crates/runtime/src/term/pty/metadata.rs:325–347` implicitly calls `records.seen()` on `accept_user_input`, which must move to explicit `FocusReport` / `mark-read`; (3) `vendor/alacritty_terminal/src/event_loop.rs:206` and Windows `blocking.rs:204` perform multi-stage partial writes, requiring a single-writer revocation barrier (§10.3); (4) `crates/runtime/src/term/graphics/media.rs:25` performs synchronous `std::fs` reads while holding `Term` lock, requiring slow-I/O isolation. |
| `crates/daemon/src/registry.rs:240` | Drop shared scroll offset: legacy `scroll_to` mutates `Term`'s shared `display_offset`; multi-observer views must never mutate shared Grid scroll offset (§07.1). |
| Shell Integration (`assets/shell-integration/`) | Retain with tiered capability declarations (PowerShell 5.1/7, Bash, Zsh, Fish); refuse automatic `run` into interactive shells when safe idle state cannot be verified. |
| `crates/daemon` & `src/control/` | Breaking rewrite: legacy `src/control/daemon.rs:46–50` only checks `settings.control` client-side (default `false`); legacy 64 KiB JSON-RPC short connections and `MAX_CLIENTS = 8` are replaced. |
| `packaging/windows/installer.nsi` | Rewrite and fix `ELYTerminal #155`: `ElyFree` (L60–68) maps every `FileOpen ... a` failure to `Busy`; distinguish missing path, access denied, sharing violation, and running processes. |
| Direct removals | `gpui-kit` (0 references across the workspace), legacy `--embedded` path (`src/workspace.rs`), legacy short-lived JSON-RPC control protocol, disabled upstream ELY updater (`src/updates.rs`). |

---

## 03 · State Ownership, Modularity, and Concurrency

### 3.1 State Ownership Matrix (One Authority per State Class)

Any module may cache read views, but only the owner listed below may commit state transitions:

| State / Resource | Authority | Cross-Module Boundary |
| --- | --- | --- |
| Domain rules, auth predicates, layout rules, repo grouping, Agent state machine | `loom-core` defines pure rules; Provider holds live state | Pure functions taking explicit facts, timestamps, and principals; Core holds no OS handles or clocks |
| Environment instance, terminal registry, layout, policy, grants, control leases, dedup & result cache | Single Provider per environment | Local calls, Service IPC, CLI, Desktop, and Handoff go through one admission and commit path |
| Per-terminal PTY, parser, Grid, terminal modes, actual byte submission, Resize, exit & reclamation | Respective `loom-runtime` instance | Provider submits bounded authorized operations; Runtime returns commit progress, confirmed size, final output, and reclamation outcome |
| Viewport, reading anchor, scroll, search, selection, IME preedit, GPU resources | Each observer holds intent; Provider tracks subscriptions; Runtime serves consistent snapshots | Bound by `ViewId`, history anchor, and surface revision; dropping a view frees only its own resources |
| OS identity evidence, process handles, single-instance lock, atomic file writes | `loom-platform` | Returns verifiable OS facts and failure causes; Core decides policy, Provider (or restricted offline tool) executes |
| Directory probe, Git status, logical repository identity | Provider schedules async probes; Core groups from evidence | Tagged with target and request version; stale drops, errors keep last trusted state, initial unknown shown distinctly |
| All binaries and shared ConPTY files in an install directory | Installer or standalone `loomterm-updater.exe` | Coordinates all environments sharing that install root; each Provider handles only its own orderly shutdown |

### 3.2 Candidate Workspace Topology and Capability-Sliced `loom-api`

> Candidate physical layout (5 apps + 9 crates); internal modules may merge or adjust during R0–R2 while preserving dependency direction, INV-01 (zero GUI in headless crates), and INV-08 (`TerminalView` holds no termination power).

```text
apps/ (5 executables)
  loomterm-desktop   ──► loom-ui, loom-api, loom-client, loom-provider, loom-core, loom-platform, loom-updater
  loomterm-service   ──► loom-api, loom-provider, loom-protocol, loom-core, loom-platform
  loomterm-cli       ──► loom-api, loom-client, loom-protocol, loom-core             (zero GPUI / zero Runtime)
  loomterm-handoff   ──► loom-platform, loom-client, loom-core                        (Windows COM LocalServer relay, zero GPUI)
  loomterm-updater   ──► loom-updater, loom-platform, loom-core                       (standalone swap & health-check helper, zero GPUI)

crates/ (9 libraries)
  loom-core          ──► (Sans-IO: zero disk I/O / network / OS handles / GUI)
  loom-api           ──► loom-core
                         Capability-sliced traits:
                         - WorkspaceRead       (list / layout / metadata / Agent states)
                         - TerminalViewSurface (snapshots / row deltas / image chunks / reading anchor / FocusReport)
                         - TerminalControl     (authorized input / Resize / control transfer; NO kill)
                         - WorkspaceAdmin      (create / close / kill / approval decisions / policy edits)
                         plus ViewportSnapshot, RowDelta, ImageRef, ModeSnapshot value types
  loom-protocol      ──► loom-core, loom-api (dual-connection bounded framing, version negotiation, CLI JSON Schema)
  loom-platform      ──► loom-core           (Named Pipe ACL / UDS, OS origin evidence, path canonicalization, SafeStore, shutdown window, COM)
  loom-runtime       ──► loom-core, loom-platform (PTY/ConPTY, VT, Grid, Scrollback, logical graphics, Shell/OSC metadata)
  loom-provider      ──► loom-core, loom-api, loom-runtime, loom-platform, loom-protocol
                         LocalBackend (in-process zero-copy) + ServiceHost + test-only `loom-local-harness` binary
  loom-client        ──► loom-core, loom-api, loom-protocol, loom-platform (discovery, cold start, dual connection, RemoteBackend, reconnect)
  loom-ui            ──► loom-core, loom-api, gpui, ely-gpui-component
                         TerminalView holds only TerminalViewSurface + TerminalControl (cannot invoke kill/stop by type)
  loom-updater       ──► loom-core, loom-platform (manifest verification, staging, multi-env safe window, rollback state machine)
```

**Boundary test**: Swapping IPC encoding leaves Core, `TerminalView`, and CLI outputs unchanged; swapping GPUI components leaves headless tests green; changing an approval scope takes effect simultaneously in Local and Service. No global event bus, full Actor rewrite, or generic plugin scheduler is introduced.

### 3.3 Concurrency Discipline, Version Separation, and Candidate Lock Order

- **Scoped serialization**: Layout edits serialize per environment; input, revocation barriers, and Resize serialize per Terminal; disk I/O, Git/dir probes, IPC sends, and GPU submits stay outside locks and re-check target/version on completion.
- **Lock-free `PolicyAuth` with separated versions**:
  - `PolicyAuthSnapshot` lives outside the lock hierarchy via `ArcSwap`;
  - Separate **`policy_rev`** (config content, display/tray settings, UI sync) from **`auth_epoch`** (access grants, `cli_workspace_api`, session trust). Pure display/tray edits bump only `policy_rev` and never bump `auth_epoch` or disrupt active typing;
  - When `auth_epoch` increments, re-validate affected queued/in-flight requests against their original principal, target, and grant without dropping unrelated terminals; a revoked grant/lease can never revive previously queued writes via a later re-grant.
- **Candidate 5-level lock order** (validated by deadlock checks and blocking tests):

```text
[Lock-free snapshot] PolicyAuthSnapshot (ArcSwap + AtomicU64 policy_rev + AtomicU64 auth_epoch)

L1: WorkspaceLock   (Workspace / Group / Tab / SplitLayout / Pane & layout_rev)
 ▼
L2: TermLock        (Per-terminal VT Grid / Scrollback / terminal modes)
 ▼
L3: GraphicsLock    (Per-terminal logical image data, Placements, pixel versions)
 ▼
L4: MetadataLock    (Shell CWD / cmd_id / Agent session facts)
 ▼
L5: WriterQueue     (Per-terminal single writer queue ordering writes, Resize, and revocation barriers)
```

> Verified compatible with existing `crates/runtime` (`pty.rs:496` `Term → Graphics`, `metadata.rs:340` `Term → Metadata → Worker`); reusing Kitty file media requires moving `graphics/media.rs:25` synchronous file I/O out of the hot `Term` lock.

---

## 04 · Provider, Instance, and Process Lifecycle

### 4.1 Local vs Service Comparison (Strictly Mutually Exclusive per Environment)

| Dimension | Local (In-Process Host) | Service (Standalone Background Host, Installer Default) |
| --- | --- | --- |
| Startup | Started explicitly by opening Desktop; CLI never launches GUI | Mutex-coordinated on-demand cold start on work requests; read-only probes never create env or start |
| Control endpoint | Hosted in-process by Desktop using the same local protocol | Hosted independently by `loomterm-service.exe` |
| Window close / Desktop exit | Warns of active work & Local CLI disconnect (cancellable); orderly teardown releases `.lock` | Detaches by default: releases GUI lease only, work & Service continue, tray stays off |
| GUI crash | No survival guarantee; next launch detects abnormal exit and runs recovery | Service survives, reclaims stale GUI lease via process handle or expiry, allows re-attach |
| Remote & multi-Host | Cross-Host management forbidden (ordinary `ssh` in shell unaffected) | Retains `host_id`; multi-Host aggregation is optional R5 research (§12) |
| Mode switch & routing | Separate `pending_mode` from live mode: any online instance owns routing (CLI, Desktop, Handoff share this rule—never spawning two hosts); new mode takes effect after clean shutdown releases `.lock` | Same |

### 4.2 Authoritative Lifecycle State Machine

```text
[Stopped] ──(first work request + cold-start mutex)──► [Starting]
[Starting] ──(endpoint bound + handshake ready)──────► [Ready]
[Starting] ──(child confirmed exited before ready)───► [Stopped] (release mutex)
[Starting] ──(caller handshake timeout, child alive)─► Error::StartUnknown (never report Stopped; mutex tracks child handle)

[Ready] ──(Service: zero active terminals & zero active clients)──► [IdleCountdown(60s)]
[IdleCountdown] ──(new work or active client)─────────────────────► [Ready] (read-only probes do not extend)
[IdleCountdown] ──(timer expires)─────────────────────────────────► [Draining(IfIdle)]

[Ready / IdleCountdown] ──(service stop --if-idle)──► atomic idle check (excluding caller):
   ├─ idle ──► [Draining(IfIdle)]
   └─ busy ──► remain in state, return Error::Busy { active_terminals, active_clients }

[Draining(IfIdle)] ──(new work before endpoint-close point-of-no-return)──► [Ready] (atomic rollback)
[Draining(IfIdle)] ──(new work after point-of-no-return)──────────────────► Error::ProviderStopping (bounded retry after release)

[Ready / IdleCountdown] ──(full quit: Wait | Terminate)──► [Draining(Wait | Terminate)]
[Draining(Wait)] ──(reject new/run; allow existing terminal I/O, reads, view restore, and Owner attach to blocked terminals; cap new long subscriptions):
   ├─ any Owner cancels (GUI / `loomterm service stop --cancel` / tray) ──► [Ready]
   ├─ all PTYs reclaimed + final output flushed + SafeStore atomic save + `.lock` released ──► [Stopped]
   └─ timeout / storage error ──► [DrainFailed { surviving_ids, layout_saved, storage_err }] (never report false success)
[Draining(Terminate)] ──(reject new/run/new attach; orderly terminate & reclaim)──► [Stopped] | [DrainFailed]
```

- **Window close during `Draining(Wait)` & Headless access**: Closing Desktop in Service mode keeps Service in `Draining(Wait)`; reopening Desktop restores progress and cancel/force-stop controls. Headless `Owner` CLI can query `service status`, run `service stop --cancel`, and (when `cli_workspace_api` is enabled) `attach` to blocked terminals (even with `cli_workspace_api` off, Owner status & cancel remain available). Local waiting requires Desktop to remain alive.
- **`DrainFailed` / `StorageFault` exits**: Distinguish surviving live terminals, exited work with unsaved layout, and unavailable storage; offer listing/handling survivors, retrying save, restricted recovery, or explicit confirmed exit without faking exited processes as alive.
- **OS shutdown / logoff**:
  - Windows: `loomterm-service.exe` creates a hidden normal top-level window (**never `HWND_MESSAGE`**, which misses shutdown broadcasts) handling `WM_QUERYENDSESSION` / `WM_ENDSESSION` with `SetProcessShutdownParameters` for bounded essential persistence.
  - Unix: Handles `SIGTERM` / `SIGHUP` into controlled `Draining`.
- **Tray ownership**: Default off; when explicitly enabled via `service_ui.show_tray_icon` and Desktop exits, the active local Service owns the lightweight tray entry (no second permanent daemon) and destroys it upon reaching `Stopped`.

### 4.3 Installation Mode × Request Matrix

| Selected Environment | `schema` / `help` | `service status` / `list` (read-only probe) | Create background work (`new --background`) |
| --- | --- | --- | --- |
| Installer, Service enabled, stopped | CLI local | Reports stopped / empty cleanly; never creates env or starts | Mutex-initializes & cold-starts Service |
| Portable ZIP (P2 deferred), installer running | Bundled CLI local | Reports portable instance only | Starts isolated portable instance |
| Local, Desktop online | CLI local | Reports Service off, Local available | Creates in Desktop host; close warns |
| Local, Desktop closed | CLI local | Reports closed | `ProviderUnavailable`; never pops GUI or starts Service |
| Headless (CLI + Service) | CLI local | Reports installed, stopped | On-demand headless Service start |
| CLI-only, explicit `--host dev` (optional remote) | CLI local | Queries remote Service | Executes on remote; no local start |
| CLI-only, no available host | CLI local | Reports uninstalled / no target | `ProviderUnavailable`; never downloads or creates temp host |

### 4.4 Exit & Reconnect Decision Matrix

| Previous State | `new` | `list` | `attach t_01` |
| --- | --- | --- | --- |
| Local closed cleanly | `ProviderUnavailable` (explicit `open` required) | Reports Local closed | `NotFound` / `InstanceChanged` |
| Local abnormal exit, unverified | Rejects creation, keeps recovery clues | Reports abnormal/unknown (not empty) | Rejects; never switches to Service |
| GUI closed only, Service alive | Creates in same instance | Lists existing work | Attaches to same `t_01` |
| Verified clean Service idle exit | Cold-starts new instance in same env | Returns empty + stopped; never starts | Rejects stale ID (`InstanceChanged`); never starts |
| Service handshake timed out | `StartUnknown` | `StartUnknown` (never empty) | `StartUnknown` |
| Online Service protocol incompatible | `ProtocolMismatch`; never replaces | `ProtocolMismatch` | Preserves old work; rejects attach |

---

## 05 · Environment Identity, Policy, SafeStore, and Recovery

### 5.1 Environment Identity, Path Canonicalization, and Copy Initialization

Paths, PIDs, process names, and aliases are never authoritative identities:

```rust
pub struct EnvIdentity {
    pub env_id: Uuid,               // Persisted in <data_root>/env.meta.json
    pub path_hash: [u8; 16],        // First 16 bytes of SHA-256(canonical data_root) (hint)
    pub volume_fingerprint: String, // Volume serial / st_dev (hint only)
    pub last_known_path: PathBuf,   // Move vs copy detection anchor
}

pub struct FileCommitHeader {
    pub schema_version: u32,
    pub env_id: Uuid,
    pub file_epoch: u64,            // Monotonic per file
    pub write_nonce: Uuid,          // Random per commit to catch clones
}

pub struct InstanceIdentity {
    pub instance_id: Uuid,          // UUIDv7 per Provider startup
    pub host_id: Uuid,              // Persisted machine Host UUID
    pub mode: ProviderMode,         // Local | Service
}
```

- **Path canonicalization**: Windows uses `GetFinalPathNameByHandleW`; Unix uses `realpath` to prevent dual endpoints across junctions, `subst`, 8.3 short names, case differences, or symlinks.
- **Endpoint naming & peer user checks**: `endpoint = "loomterm-v1-" + hex(sha256(env_id || path_hash)[..12])`. If `<data_root>/env.meta.json` does not exist during a read-only probe, report uninitialized directly without creating files. Windows uses current-user SID Named Pipe ACLs; Linux uses `0700` UDS with `SO_PEERCRED`; macOS uses `0700` UDS with `getpeereid()` for UID/GID (process PID via §10.2).
- **Single writer & per-file `SafeStore` CAS**:
  - Active Provider holds `<data_root>/.lock`; data splits into `env.meta.json`, `workspace.json`, and `policy.toml`.
  - Hard fencing applies only to `env.meta.json` and `workspace.json`: verify on-disk `(env_id, file_epoch, write_nonce)` → temp file in same dir → `fsync` → atomic rename. Failure or missing root enters read-only `StorageFault` without switching roots or overwriting data.
  - `volume_fingerprint` and `path_hash` are hints only (never falsely locking System mode on SSD clone or Linux `st_dev` change). Confirmed copies re-issue `env_id` across `env.meta.json` and `workspace.json` atomically (clearing credentials, refusing mixed-identity startup on interruption); ambiguous move vs copy prompts the user instead of auto-wiping credentials.

### 5.2 Unified Policy Kernel (`<data_root>/policy.toml`)

```toml
schema_version = 1

[provider]
mode = "service"             # "service" | "local" (desired mode; takes effect after online stop)
idle_exit_secs = 60

[access]
cli_workspace_api = true     # Workspace CLI query/read/input/Agent API (controlled by Desktop CLI extension)
# No toggle to disable local Owner Control Plane in v0.1.0, preventing Headless + no-tray + no-GUI lockout

[service_ui]
show_tray_icon = false       # Strictly false by default

[recovery]
restore_workspace_layout = true

[storage]
strategy = "system"          # Default "system" in v0.1.0; "safe" / "portable" reserved for P2
```

- **Version bumps & offline edits**: Live edits go through Control Plane and bump `policy_rev`; `auth_epoch` increments **only** when access/grant fields change. Offline edits acquire `.lock` for write mutual exclusion (same-user direct file edits lie within the stated same-user trust boundary).
- **External edit fault tolerance**: Valid live edits hot-reload cleanly; malformed live edits retain the last valid in-memory snapshot and report `PolicyReloadFailed` without overwriting user edits. Malformed `policy.toml` on cold start enters restricted management mode (`cli_workspace_api` off, never loosening permissions) and prompts repair without overwriting.
- Supports `LOOMTERM_ROOT` / `--data-root` for isolated testing and multi-environment coexistence.

### 5.3 Three-Switch Eight-Combination Matrix

| Service Mode | Layout Restore | Workspace CLI | After Closing Desktop Window | After System Reboot & Reopen |
| --- | --- | --- | --- | --- |
| On | On | On | Work continues; Workspace CLI allowed | Restores saved layout (pending launch) |
| On | On | Off | Work continues; Workspace CLI denied (Owner Control Plane works) | Restores saved layout |
| On | Off | On | Work continues; same-instance reconnect | Starts fresh workspace |
| On | Off | Off | Work continues; authorized/Owner entries only | Starts fresh workspace |
| Off (Local) | On | On | Confirmed close ends local work & endpoint | Restores layout (old processes ended) |
| Off (Local) | On | Off | Confirmed close ends work; Workspace CLI off | Restores layout |
| Off (Local) | Off | On | Confirmed close ends work; no running host | Starts fresh workspace |
| Off (Local) | Off | Off | Confirmed close ends work; Workspace CLI off | Starts fresh workspace |

### 5.4 Four Continuity Layers & Background Result Lifetime

1. **Reconnect (P0)**: Same `instance_id` alive; reuses live PTY, Grid, graphics, and Agent state.
2. **Workspace layout restore (P1)**: Restores Tabs, Splits, launch specs, and valid local CWDs as pending Panes; never replays saved commands silently.
3. **Background result lifetime (v0.1.0 trade-off)**: Completed tail output and dedup records are bounded in memory within the originating instance (subject to capacity, TTL, and 60s Service idle shutdown). Once the last job finishes and Service idle-exits, a new instance cannot retrieve the old result—CLI timeout output and help must state this explicitly, distinguishing `ResultExpired` (same instance), `InstanceChanged` (restarted), and `ProviderUnavailable`/`StartUnknown`, never re-running commands to fetch results.
4. **History & Agent session resume (P3)**: Read-only context and native Agent resume; never fabricates exited OS processes as alive.

---

## 06 · Workspace, Tab, Pane, and Repository Organization

### 6.1 Domain Model & Scoped Optimistic Concurrency

Hierarchy: `Workspace → optional Group → Tab → SplitLayout → Pane → TerminalView / Terminal`.

- `Pane` holds `ContentRef::Terminal(TerminalRef)`; `TerminalView` holds only `TerminalViewSurface + TerminalControl` and cannot own or kill a PTY (INV-08). Background Terminals survive without Panes.
- **Scoped version checks**:
  - `layout_rev` applies only to layout edits and layout-resolved dynamic targets (`@focused`);
  - `policy_rev` tracks config sync and never rejects terminal input;
  - Inputs/Resizes/reads bound to a stable `TerminalId` check `(expected_instance_id, auth_epoch, control_epoch)`, re-verifying grants on `auth_epoch` changes so unrelated tray edits or sibling revocations never drop keystrokes;
  - Pending approvals stay pinned to the resolved target ID even if `@focused` moves.

### 6.2 Repository Grouping (P0) & Manual Group Policy

- **Three-level model**:
  1. `LogicalRepository`: deterministic priority—(1) normalized `origin` remote (credentials stripped) → (2) first remote alphabetically → (3) `(host_id, canonical_git_common_dir)` when no remote exists. Never merge by folder name or identically named forks.
  2. `Clone`: common `.git` dir on the execution host (prefer in-process `gix`, fallback `git rev-parse --git-common-dir`).
  3. `Worktree`: worktree top-level directory preserving path, branch, status, and CWD.
- **All-Pane default grouping (P0)**: all non-repo → Unassociated; single logical repo (even across Clones/Worktrees or mixed with plain Panes) → that repo; 2+ logical repos → **Mixed Repositories** (focus switches never move the Tab); first probe failure → Unknown; subsequent failure/offline → stale cached state. Probes run async with debounce, timeout, concurrency cap, cache, and cancellation outside L1–L4 locks.
- **Manual Group**: Core keeps single-membership `Group`; Desktop UI hides manual management in v0.1.0; CLI exposes minimal `loomterm group create/assign/list/delete`. Active-Pane grouping stays deferred.

---

## 07 · Terminal Runtime, Multi-View, Dual-Connection Protocol, and Platform Behavior

### 7.1 Single Authoritative Grid & Independent Multi-Observer Views

- Each Terminal owns one PTY, VT parser, Grid, and active PTY size.
- **No shared scroll mutation**: Each observer maintains its own `ViewId` and reading anchor without mutating `Term`'s shared `display_offset`, and receives explicit invalidation when scrollback eviction or reflow drops its anchor.
- Only the active interactive controller submits PTY Resize; non-controller views clip or pad to PTY size without sending Resize.

### 7.2 Dual-Connection Protocol, Input Mode Consistency, and Budgets

- **Local fast path**: `LocalBackend` passes immutable `Arc<ViewportSnapshot>` and row deltas in-process (zero serialization, zero Base64, zero IPC copy).
- **Service dual connections (no HoL blocking)**:
  - Control Connection (low-latency RPC, input, Resize, approvals, lifecycle, ordered events, mode notifications; ~256 KiB cap);
  - Viewport/Media Connection (snapshots, row deltas, raw binary image chunks without Base64; ~1 MiB cap with chunked reassembly). CLI uses Control only.
  - Viewport/Media binds to `gui_lease_id` via a one-time `media_session_ticket` issued on Control handshake; lease loss kills media connection, while media-only disconnects rebuild subscriptions without restarting Terminals.
  - **Input mode ordering**: R2 prioritizes encoding logical keys on the authoritative side using live `TermMode` (Desktop handles OS keys, shortcuts, and IME), eliminating client-side mode lag; paste, mouse coordinates, and selection still validate viewport context.
  - Deltas bind `(instance_id, subscription_id, view_id, base_rev)` and swap only after full validation; slow images, Watch, and CLI Attach redraw obey total memory/bandwidth budgets without starving input or stop requests.
  - **Interactive `attach` (P1)**: Server-side Viewport → VT redraw supporting core text, color, cursor, wide chars, size, detach key, and reconnect (explicitly documenting graphics/mouse/protocol boundaries). Distinguishes `--read-only` observation, control request, and Owner takeover (warning before taking over).

### 7.3 Retained Terminal Budgets & Windows COM Handoff

- **Baseline budgets (tunable by R0/R2 measurement)**: 2s idle batched scrollback compaction (viewport + 1 screen above); visible text snapshots + up to 4 hidden snapshots; 128 Placements / 64 MiB deduplicated pixels per viewport; 64 animation frames / 32 MiB; up to 1 Windows GUI process handle per lease.
- **VT & desktop safety**: Internal VT replies (DA1, size, OSC 4/10/11/12/7501) keep ordering and never inherit CLI auth lifecycles; theme switches preserve app OSC overrides; OSC 52 clipboard re-verifies lease, focus, and expiry before OS access; OSC 99 queues bounded and reports `untracked` without OS close callbacks; Sync Update final lines survive immediate exit.
- **Windows Default Terminal (COM Handoff · P0)**:
  - Install root permanently registers a single `loomterm-handoff.exe` COM LocalServer that obeys online-instance routing authority and reads `policy.toml` when cold-starting Service or `loomterm-desktop.exe --handoff-launch` (switching modes requires no HKCU registry edits).
  - **Interactive visibility**: When Service adopts an interactive Windows default-terminal request, Service activates an existing Desktop window or launches Desktop to present it (covering headless Service, minimized window, both stopped, and expiring old GUI lease); if Desktop launch fails, the adopted terminal stays discoverable in Service. Background CLI `new` remains headless.
  - Only official installs touch `HKCU\Console\%%Startup`; dev and `LOOMTERM_ROOT` environments never modify system registration.

---

## 08 · Desktop UI, GPUI 0.3.0 Visual Spec, and Agent State Machine

### 8.1 Winc-Inspired Card Frame, Linked Layered Glass & GPUI 0.3.0 Mapping (v0.2.0 Approved · Supersedes R4 v0.1.0 Visual Spec)

> This section supersedes the `v0.1.0` acceptance-shell visual spec (flat `#363B58` blue-purple fills, always-visible `3×34px` divider handle, default-shown `32px` status bar, and in-window settings popover). Underlying security, concurrency, and dependency invariants remain unchanged.

- **Frame & linked layered glass**:
  - Preserve user-adjustable background opacity (`0.40–1.0`), blur toggle, and backdrop selection (`Acrylic` live blur, `Mica` wallpaper-tinted glass, `Mica Alt` stronger tint). Window radius `16px` (`4px` maximized), outer margin `6px`, retaining `WindowDecorations::Client`, `client_inset`, and `ResizeBorder`.
  - **Linked layered glass formula**: at `opacity ≥ 0.995` render opaque Winc cards (`WindowBackgroundAppearance::Opaque`); below `0.995` apply the selected OS backdrop and progressive surface alpha: `bg_window` (most translucent) → `bg_rail` (medium, sidebars & settings window) → `bg_terminal` (slightly denser with `1px` subtle borders for contrast).
- **Decluttered title bar, sidebar, status bar & dividers**:
  - Fixed `44px` top bar (`WindowControlArea::Drag` bound to free space only, unified `32×32px` toolbar and caption buttons, no app logo/name clutter): left side holds sidebar toggle; right side holds quiet conditional security shield, Files, Git, Settings gear (opens independent window), and window controls.
  - **Security & service entry**: When `trusts == 0 && pending == 0`, the titlebar shield stays hidden and expands whenever trusts or pending approvals exist; drain-wait (`StopWait` / `CancelWait` / `StopTerminate`) and manual `HandBack` controls remain reachable inside Settings → Provider & Security.
  - **Left sidebar** (default `266px`, `204–360px`, ≤ `42%`): remove the duplicate full-width `+ New terminal` button; use a **single-row compact persistent filter bar** (`All` / `Attention (N)` pills + `State ⌄` dropdown for Blocked / Error / Unread Done); tab rows expose hover close `×` and a context menu (split right/down, detach to background, close tab).
  - **Drag gutters** (`7px`): transparent by default, fading in a centered `3×36px` pill on hover or drag.
  - **Bottom status bar** (`26px`): **hidden by default** to maximize terminal height; toggleable in Settings and via shortcut. While hidden, resizing flashes a transient `cols × rows` pill in the bottom-right corner for `1.2s`.
- **Pane header modes**:
  - Split panes have `11px` radius and `1px` border (plus `160ms` non-interactive `2px` focus flash `0.86 → 0`).
  - `PaneHeaderMode::{Auto, Always, FloatingPill, Off}` (default `Auto`): neither single nor split panes reserve a horizontal top bar; instead a transparent no-blur top-right mini pill reveals on proximity hover (`Auto` on multi-pane, `Always` persistent, `Off` disabled), with all actions mirrored in the terminal context menu.
- **Independent `SettingsWindow` & Winc About/Updates page**:
  - Replace the in-window settings popover with an **independent auxiliary window** (`~860 × 620`, single-instance, matching client decorations and layered glass), synced live with `WorkspaceView` for real-time material, opacity, theme, and typography preview.
  - Six left-nav sections: `Appearance & Material` / `Terminal & Shell` / `Layout & Interaction` / `Shortcuts` (read-only cheatsheet in `v0.2.0`) / `Provider & Security` / `About & Updates`.
  - About & Updates follows Winc’s layout: centered rounded hero card (dynamic theme SVG icon, `Loomterm`, version & arch), Updates card (auto-check toggle & description, status row, Check/Apply button), and Loomterm-styled Links section.
- **Breakpoints & updated Esc stack**:
  - Breakpoints unchanged: window `≤875px` right overlay; `≤620px` left overlay mutually exclusive with right; sidebar `≤259px` (`≤305px` single-line) hides status text; workspace `≤539px` auto-stacks.
  - **Esc stack** (top-down, one layer per press; Settings is now a separate window): `Approval Modal → Confirm Dialog → Security Panel → Terminal Find Bar → Zoomed Pane → Right Panel → Narrow Left Overlay`. Focused overlays and find bars never leak keys to Shell; closing restores valid focus.
- **Terminal canvas, everyday UX, shells & start directory**:
  - **Typography & padding**: inner padding `12px` horizontal / `10px` vertical subtracted before integer `(cols, rows)` sizing; configurable font family, size, line height, `Bar / Block / Underline` cursor, and bold/italic/underline/dim/strikethrough flags.
  - **Mouse & clipboard**: drag selection, double-click word, triple-click line, `Ctrl+Hover` underline & `Ctrl+Click` link open; default right-click context menu and smart `Ctrl+C` (copy when selected, interrupt otherwise) alongside `Ctrl+Shift+C/V` and `Ctrl/Shift+Insert`; optional toggles for copy-on-select and quick right-click copy/paste.
  - **Search & scrollbar**: `Ctrl+Shift+F` (macOS `Cmd+F`) opens an overlay find bar in the active pane (no focus loss or click-through) with match counts, prev/next navigation, case toggle, and `Esc` focus return; auto-fading thin scrollbar on the right supports track click and thumb drag via `ScrollAbsolute`.
  - **Start directory & shells**: remove `std::env::current_dir()` hardcoding; new tabs default to user home directory (configurable to active CWD or custom folder), splits inherit the active pane’s valid local CWD; `+ ⌄` lists detected shells (Windows: `pwsh`, `powershell`, `cmd`, `Git Bash`, WSL distros excluding `docker-desktop`; Unix: login shell plus common zsh/bash/fish).
  - **`v0.2.0` boundary**: custom background images and interactive keybinding editor are deferred to `v0.2.x`.
- **Neutral default `ThemeTokens` & 14+ theme presets (`crates/loom-ui`)**:
  - Default to restrained `Loom Neutral Light / Dark` (following OS appearance), replacing old `#363B58` blue-purple fills; include 12 bundled Ghostty presets plus `Ely Dark / Light` (14 built-in + 2 neutral defaults) synced into `ely_gpui_component::theme::Theme`.
  - Neutral tokens: `bg_window` `#E8ECF2`/`#141518`, `bg_surface` `#F6F7FA`/`#1B1C20`, `bg_terminal` `#FCFDFF`/`#16171B`, `border_subtle` `#DDE1E8`/`#2A2C33`, `border_active` `#B7C4DC`/`#444A58`, `text_primary` `#1F232C`/`#E6E7EB`, `text_secondary` `#646B7A`/`#9499A6`, `accent_primary` `#3B6FD4`/`#6E9BF2`, `accent_selected` `#E3ECFB`/`#252E40`, `state_working` `#146995`/`#60A5FA`, `state_blocked` `#A4590C`/`#E9B872`, `state_done` `#167856`/`#34D399`, `state_error` `#B33753`/`#F0808A`.
- **Security & minimal protocol extensions**:
  - OS FFI (Win11 Mica detection, Win11 window corners and borders, shell detection, home dir) lives in `crates/loom-platform::{backdrop, shells}`, keeping `crates/loom-ui` and `apps/loomterm-desktop` on `#![forbid(unsafe_code)]` and preserving `INV-01` headless closure.
  - Backward-compatible extensions (`#[serde(default)]`): `ViewportSnapshot` adds `history_size` and `cursor_shape`; `Style` adds `flags`; `loom-protocol` adds `Action::ScrollAbsolute` and `Action::Search`; `loom-provider` raises default scrollback `HISTORY` to `10_000` lines while keeping single-frame projection and media budgets unchanged.
- **Unified radii, type scale & frosted overlays (v0.2.1)**:
  - Three radii: `12px` (surfaces & cards), `8px` (popovers, menus, buttons, active rows), `6px` (badges & inline tags); three text sizes: `11 / 12 / 13px`.
  - **High-density solid-tinted overlays**: Because GPUI `0.3.0` lacks per-element `backdrop_filter`, all dropdowns, context menus, find bar, approval modal, security panel, confirm dialogs, and resize pills share a `97%` dark / `98%` light tinted surface with highlight border and deep shadow (opaque at `opacity = 100%`).
  - **Active items (sidebar tabs & settings nav)**: Unified floating capsule style (elevated translucent fill + highlight border + soft shadow).
- **Interruptible motion**
  - Reuse `ely-gpui-component` `SegmentedControl` (sliding indicator) and motion primitives across reversible sidebar/right-panel slides, bottom status bar reveal (`420ms`), popover fade+scale entrances, modal transitions, button press feedback, and Agent status transitions. **Settings page switches are instant (no animation), and terminal grid output stays zero-animation.**
  - Visible sidebar and bottom bar animations run while the main window or Settings is active. Stop animations when both lose focus, the surface is hidden or reduced motion is enabled. Settings cannot confer terminal focus.
- **Selectable Agent status styles (5 options, no right-side pills) & light-mode calibration**:
  - Replace the bulky `28×28` monogram badge and right-side status pills with compact tinted timestamps (`Blocked`/`Error`, plus `Done` for Status Rail) and an optional compact branch tag.
  - Five animated styles selectable in Settings: **`Glyphs` (default, `18px` bold rounded geometric strokes: spinning C-arc, nudging enter-arrow, halo check, dashed-ring cross, dashed idle ring)**, **`Lattice` (3×3, `12px`)**, **`Matrix` (5×5, `16px` crisp `?` / `✓` / `✕`)**, **`PulseBars` (original 3-bar EQ)**, and **`StatusRail` (`3px` left flowing rail)**.
  - High-contrast light-mode status tokens separating red and amber: `state_working = 0x1D4ED8`, `state_blocked = 0xD97706`, `state_error = 0xDC2626`, `state_done = 0x059669`, `text_secondary = 0x64748B`.
- **Motion timing** uses 100ms for presses, 180ms for popovers, 220ms for side panels and 240ms for segmented controls. The bottom bar eases in and out over 420ms and commits terminal dimensions when settled.
- **Agent indicators and elapsed time** use a 140ms exit and 300ms entrance with independent glyph stroke timing. Repeated publications of the same state preserve animation progress. Both rails use three logical pixels and the working highlight moves continuously in both directions. Elapsed time uses the provider's monotonic sample and local elapsed time. Seconds advance every second and label changes crossfade over 180ms.
- **Focus and notices** ignore receipts for superseded publications in the same session without consuming newer results. Lease, sequence and target checks remain mandatory. While ready, busy, timeout, missing target and control change notices expire after 2.8 seconds. Other errors use a dismissible overlay with retry for failed saves. Service shutdown controls remain separate.
- **Domain sliders** round the hatched left cap. A drag tracks horizontal movement within the window even outside the track, snapping and clamping to the allowed range.
- **v0.2.2 Desktop Polish & Interaction Unification**:
  - **Arke-proportioned titlebar & window controls**: Main and Settings windows share a `44px` header (`8px` horizontal inset) with unified `32×32px` (`8px` radius, `2px` gap) toolbar and caption buttons separated by a `1×16px` hairline divider; soft-red close hover; maximized edge Fitts's-law hitboxes preserving Win11 Snap Layouts.
  - **Mantine Domain sliders & elevation fix**: `sync_ely_theme` recesses `sunken` and elevates `surface` to eliminate figure-ground inversion in `SegmentedControl` and `Slider`; `Background opacity` shows a `0%–100%` track with a striped `0%–40%` locked zone, `40% min` mark, and touch-floor notice; font size and line height display `min/max` end marks; all sliders use `168px` width, bright knob, and neutral readout.
  - **Headerless 3-layer sticky Files / Git tree**: Removes panel header text, `↑ / ↻ / ×` icon group, and right-side copy buttons. Uses lazy cached multi-level trees (virtual tree for Git changes), **max 3 sticky ancestor layers** with `… /` overflow ellipsis, on-demand indent guides, `240ms` smooth expand/collapse, and 13 semantic `ely-gpui-component` file icons. Paths are dragged directly into any terminal (auto-escaped) or accessed via right-click menu.
  - **Grouped theme cards & clean localization**: Materials localize to `亚克力 / 云母 / 云母 Alt`; deduplicated `Material & appearance / Background material` labels; 16 presets split Dark/Light in 3-column fluid mini-terminal cards with a single `Active` highlight (paired opposite default uses dashed outline + badge); Chinese names preserve `Loom` (`Loom 中性深/浅`) and follow `中文（English）`.
  - **Custom folder `PathInput` & unified context menus**: `Custom` start directory uses `ely_gpui_component::forms::PathInput` (editable + OS folder picker); default shell highlights the resolved system default; Terminal, Tab, and File/Git context menus share `97%` high-density solid-tinted surfaces, icons, right-aligned monospace shortcuts, and soft-red destructive hover.
- **v0.2.4 Rewrite (Review Remediation + 9 Live Desktop Fixes)**:
  - **Target snapshots & work protection**: Terminal context menu snapshots `{tab_id, pane_id, target, layout_rev, running, title, cwd}` and verifies pane identity before acting; file-tree folder launch uses structured `Action::New { cwd }` (`Open folder in new terminal`, never injecting `cd\r`); drag-and-drop rejects control chars/newlines with clipboard fallback; `popup_open()` blocks terminal keystrokes uniformly; selection validates `revision / dims` and `Ctrl+Click` opens only explicit `http://`/`https://` URLs; Settings → Provider & Security exposes `StopWait / CancelWait / StopTerminate` and manual `HandBack` while keeping the empty `0/0` titlebar shield hidden.
  - **Terminal semantics & scrollbar**: Find bar binds to the opening target using Ely `TextInput` (IME, paste, `2048+` cap display, and `cx.intercept_keystrokes` intercepting focused `Enter`/`Shift+Enter` ahead of `TextInput` keybindings); Git mode anchors on `page["root"]` with a top-level root folder row (`▾ 📁 Loomterm`), serializes concurrent directory expands via a queue, and keeps right-click menus reachable on empty dirs/no changes; primary shell sends empty `argv` to preserve shell integration, sidebar splits inherit the clicked pane's CWD, and invalid custom directories show an inline warning; scrollbar follows **`ELYTerminal#130`** (`2px` idle edge → `6px` hover/drag, hidden when no scrollback or single tail line, using window-wide GPUI `on_drag` / `on_drag_move` so dragging continues regardless of cursor X position), replacing the static `↑ N` corner text with a clickable return-to-bottom pill.
  - **Visual polish, motion & Win11 chrome**: Close hover uses Win11 `#C42B1C` with `#FFFFFF` `×`; sidebar drops the `Stale ·` prefix, reserves a normal flex trailing slot so long titles/paths truncate **before** `×`, and sorts inside repository groups as well; bottom status bar animates show/hide (`220ms` `AnimatedToggle`); cursor uses **crisp native blink** (solid on typing, `530ms` idle toggle, hollow unfocused outline, target-scoped amber paste cue, zero frames when cursor absent/unfocused/hidden/reduced-motion); floating pane pill uses a high-legibility frosted backing (`bg_popover` + `border_strong` + `shadow_md`, keeping the compact top-right hover zone) and cross-fades smoothly with the find bar via interruptible `180ms` `find_morph`; Settings removes page-switch animation and adopts `ely_gpui_component::forms::UnitInput` (`px / ×`); `loom-platform::backdrop` invokes `DwmSetWindowAttribute(DWMWA_BORDER_COLOR = DWMWA_COLOR_NONE, DWMWA_WINDOW_CORNER_PREFERENCE = DWMWCP_ROUND)` on Win11 and removes redundant outer border strokes (`8px` native corner clip + `12px` inner cards).
  - **Reconciled baseline**: Header height is `44px` (`32×32px` buttons), popovers use `97%` solid-tinted surfaces, font zoom matches Settings (`10–22px`), all context menus clamp against `window.viewport_size()`, and the 5th sidebar field (`AgentStatus`) is wired.
- **v0.2.6–v0.2.10 Live Polish & Stability**:
  - **Anchored Cascade filter menu & dynamic anchors**: Sidebar filter opens a compact 3-row Cascade menu directly beneath the button with selection summaries, hover/click submenus, viewport auto-flip, gap bridge, and mirrored safe-triangle corridor; the `+ | ⌄` shell picker anchors dynamically beneath its SplitButton.
  - **Split stability, Worker resize retries & transient cleanup**: Split animations use `PendingSplit` + `known_panes` snapshots and stable anchor `SplitKey` tuples (no sibling replay or promoted ratio bleed); PTY `Resize` is deferred during drags and split/zoom/status animations with a single settle flush; the Desktop Worker coalesces `pending_resize` retrying `Busy`/`WaitTimeout` every `25ms`, and suppresses sticky `ControlRevoked`/`NotFound` banners on closing panes while triggering `refresh/reconcile`; the bottom status bar matches `RAIL_MS (220ms)` + `ease_out_cubic` with no top hairline divider.
  - **Window-wide drags & caption controls**: `.on_scroll` queues smooth wheel delta for `prepaint` (fixing Win32 FFI panic & first-frame double-stepping); `NumberUnitInput` and the terminal scrollbar both use GPUI window-wide `on_drag` + `on_drag_move`; omitting `WindowControlArea::Close` eliminates DWM's native yellow close tooltip while restoring unified frosted Ely tooltips across Min/Max/Close (keeping `Min`/`Max` Snap Layouts).
  - **Provider & Security redesign & button semantics**: Reorganized into 3 cards (read-only runtime overview, `SegmentedControl [Local | Service]` with inline confirmation inside Settings, and control hand-back / service stop); blue is reserved for active selection, Switch ON, focus rings, and a single primary CTA, neutral secondary styling covers `Check for updates`/`Hand back`/`Stop when work ends`, and red denotes destructive actions.
  - **Agent icon-draw animations & fast Files panel**: Per-tab transition timestamps drive geometric stroke-draw, dot-pop, and bar-rise animations across `Glyphs`/`Lattice`/`Matrix`/`PulseBars`/`StatusRail` (`3px`), paired with a replayable live preview bar in Settings; `probes.rs` bypasses the `85ms` debounce for interactive `FilesList`/`GitStatus`, `disk.rs` avoids duplicate `canonicalize` when `path == root`, same-CWD pane switches retain the tree with zero reload, an 8-root LRU cache restores prior roots with silent background refresh, and non-repo folders explicitly display `Not a Git repository`.
- **v0.2.11 Interaction Semantics & Scrollback Config**:
  - **Terminal drag selection lifecycle**: `prepaint` uses `selection_alive_for()` so an initial `anchor == head` selection survives while a left-button drag is active (still invalidated on dimension, scroll-offset, or selected-row content changes), fixing the frame-0 wipe that prevented drag selection.
  - **Scroll-to-bottom pill color semantics**: The bottom-right scroll-offset pill (`↓ {offset}`) is a neutral navigation affordance rather than a warning; it drops `state_blocked` amber in favor of `popover_surface` + `border_strong` + `text_secondary` (hover brightens to `text_primary`).
  - **Faster `Glyphs` draw-in**: Retains stroke-draw animation on style switch while tightening `Working`/`Done`/`Error` entrance duration from `420–450ms` down to `180–220ms` starting from `ring >= 0.25` so icons appear immediately crisp.
  - **New session in folder**: Sidebar `+ | ⌄` dropdown appends a divider and `New session in folder…`, invoking `cx.prompt_for_paths` with a re-entrancy guard (matching ELYTerminal) to launch the default shell in the selected directory.
  - **Configurable scrollback (`0–100,000`)**: Retains the `10,000`-line default for memory efficiency and exposes a `number_unit_input` under `Terminal & shell`. Saved in `desktop.json` and pushed live via Owner-only `Action::SetScrollback { lines }` to both new and running terminals.
  - **Split runtime stop and terminal control cards**: Moves service-stop actions into Card 1 (`Runtime status`, service mode only). Card 3 becomes a standalone persistent `Terminal control` card listing every terminal with user/Agent icons and status badges; clicking `Hand back` flips the button in place to `Take over` rather than hiding the row. Handed-back or externally held panes render an inline top control strip with neutral `Take over` (`Command::TakeControl`) and red `Revoke` (exact `origin_terminal_id` → `trust.id` lookup for `Action::AccessRevoke`, keeping the process alive).
- **v0.2.12 State Machine, Visual Polish & Interaction Refinement**:
  - **Find-bar blur & refocus**: Terminal input acceptance and key interception check actual `find_input_focused` rather than `find.open`; clicking the pane restores live terminal focus and typing while keeping search highlights visible, and pressing `Ctrl+Shift+F` (`Cmd+F` on macOS) refocuses the search box.
  - **`Glyphs` timing restore & immediate sidebar repaint**: Restores the `420–450ms` `Glyphs` draw-in rhythm with lighter dashed-arc tessellation, and calls `cx.refresh_windows()` on style switch in Settings so the unfocused main window's sidebar repaints immediately.
  - **4-state terminal control machine**: The `Terminal control` card classifies each terminal as `LocalOnly` (no external trust/approval/non-shell Agent session; action button disabled), `UserLocked` (`Hand over`), `Agent` (`Take over`), or `WaitingForAgent` (`Take over`).
  - **Bottom floating control pill & flowing rainbow border**: Replaces the square-cornered top bar with a bottom-centered rounded frosted pill (`rounded_full`, no first-line occlusion, zero square corners). Active `Agent` control adds a low-saturation `2px` flowing rainbow perimeter stroke matching the `12px` pane radius while preserving transparent Acrylic/Mica backdrops (gated by `reduced_motion` and window focus).
  - **Cross-screen drag selection & `40ms` edge auto-scroll**: Mirrors ELYTerminal's `overflow` formula and window-wide drag listeners (clamped to one viewport per tick). Selections track `from_bottom` absolute rows with a bounded `BTreeMap` row cache (`10,000` lines) so scrolled lines remain highlighted and copyable without protocol changes.
- **Read-only Files/Git (P0)**: Autonomous directory browsing + repo branch/`git status` + copy/locate; queries are cancellable, timed out, concurrency-capped, and never trigger unauthorized external/network access from terminal output.
- **Terminal mouse and local selection** — Controlling views honor application mouse tracking first. With tracking off, alternate-screen scrolling sends cursor keys when enabled. The client sends structured events with the viewport revision. Runtime checks live modes and grid bounds before single-writer submission and drops stale events. Windows mouse reports count wheel notches. Shift and read-only views use local scrolling and selection. Copy on select defaults to off. When enabled, dragging, double-clicking a word and triple-clicking a line copy once on release for valid selections with nonempty text.

### 8.2 Agent Signal Pipeline & Anti-Late-Event Arbitration

1. **L1 (Authoritative)**: `loomterm agent emit --state <fact> [--task-id <id>] [--seq <n>] --reason <str>` (bundled Claude Code / Codex Hook templates; gated with `cli_workspace_api`, while in-band L2/L3 terminal protocols continue working).
2. **L2 (High)**: In-band `OSC 7502;state=...;task=...;seq=...;reason=... ST`. Without direct reports, each terminal publishes changes in ELY's aggregate state from OSC 7501, OSC 9;4 and any supplied herdr records. The aggregate carries no task identity and returns to Idle on clear. Once a hook or OSC 7502 takes over, the aggregate cannot overwrite that session. Starting a program alone does not imply Working.
3. **L3 (High)**: Shell Integration (`OSC 133`) command boundaries (`cmd_id`) and exit codes, separated from Agent state.
4. **L4 (Low / P2 optional)**: Bounded heuristics falling back to `Unknown` on low confidence, never guessing `Done`.

- **Ordering**: Separate `session_id`, `task_id`, `source_seq`, and `published_epoch`. Late same-source events from an older `task_id` or lower `source_seq` are ignored; binding to L1 suppresses L2/L4 overrides until session termination; fallback exit triggers (OSC 133 end, foreground process exit) only close the matching `task_id`/session.

### 8.3 Agent State Machine, State Filtering, and Trusted Focus Consumption

- Provider stores facts and unread versions per `(TerminalId, AgentSessionId)` so background jobs preserve unread state when mounted later.
- **Exact unread consumption**: Ordinary CLI reads/queries never clear unread; only explicit `mark-read` or a trusted `FocusReport { gui_lease_id, window_id, tab_id, pane_id, window_focused, modal_occluded, surface_ready, focus_epoch }` consumes unread, bound to `(TerminalId, AgentSessionId, published_epoch)` so stale focus reports after Pane rebinding cannot clear unseen updates.
- **Five filters**: All; **Attention** = `Blocked ∪ unread Error ∪ unread Done` (excluding read Error); Blocked; Failed (`Error`, read & unread); Unread Done.
- **Single-Tab representative priority**: Filter first, then `Blocked (keep stable; on clear pick longest waiting)` → `unread Error (latest)` → `unread Done (latest)` → `Working (prefer last focused)` → `read Error` → `Idle / Unknown`.
- **Three hard edge rules**: (1) New task / higher `source_seq` `Working` clears prior unread; (2) L1/L2 `Blocked` never decays on idle, exiting only on explicit clear, matching command/foreground-process exit, terminal exit, or instance change; (3) Instant consumption when a trusted live `FocusReport` matches target with `window_focused && !modal_occluded && surface_ready`.
- The desktop notifies once per new Blocked or Error publication even when focused. Done only notifies when unread. The sidebar computes elapsed time from AgentList `now_ms` and `updated_at` on the same provider clock. A Codex Action Required title can temporarily refine an ELY Working aggregate to Blocked. Blinking does not republish it. Clearing the marker restores the current aggregate. Direct reports retain precedence.
- **Identity-fused status badge visuals**: `28×28px` badge (`9px` radius, circle when Working), `17px` glyph, `15×15px` pin (`-4/-3px`) with `13px` status icon, `2px` `1150ms` working ring, independent `5×5px` unread dot, `160ms/3px` swap, plus reduced-motion static states.

---

## 09 · Standalone CLI, Partial Success, and Error Contract

- **Entry & discovery**: `loomterm` (optional `ltm`, never clobbering existing aliases); `bin\loomterm.exe` resolves `..\loomterm-service.exe` / `..\loomterm-desktop.exe`. Env resolution: `--env/--data-root` → `LOOMTERM_CONTEXT_ID` → owning install → configured default → sole trusted candidate (fail fast on invalid/ambiguous explicit target).
- **Four-layer commands**: (1) Terminal default (`new`, `list`, `inspect`, `read`, `send [--enter]`, `key`, `run <target> <cmd|--stdin>`, `attach [--read-only]`, `detach`, `interrupt`, `close [--terminate]`, `kill`); (2) Generic (`wait`, `watch` JSONL, target refs `@current/@focused/@parent/@children`, owner-side filter/pagination, `--json`); (3) Resources (`tab`, `pane`, `group`, `agent`, `access` incl. `handback`/`revoke`, `host`, `env`, `service` incl. `stop --if-idle`/`stop --cancel`, `extension`); (4) CLI offline (`help`, `version`, `schema`, `skill`).
- **Partial-success launch contract**: Process launch, layout persistence, and RPC reply are distinct outcomes. Once spawned, Provider tracks the live `TerminalId`; if `workspace.json` save fails, return `{ terminal_id, layout_saved: false, storage_err }` rather than a generic failure that invites re-running.
- **Execution modes**: Prefer standalone PTY (`new -- <cmd>`); reusing an existing Shell (`run`) requires verified shell idle/boundary/no-draft/control; non-PTY raw-pipe processes and heterogeneous Batch remain `[uncertain]`. Six close/detach intents match the Chinese spec table.
- **`LoomError` (INV-11)**: `ErrorCode` covers `NotFound`, `Ambiguous`, `InstanceChanged`, `AccessDenied`, `ControlRevoked`, `Conflict`, `ProviderUnavailable`, `ProviderStopping`, `StartUnknown`, `Busy`, `WaitTimeout`, `DeliveryUnknown`, `CursorExpired`, `ResultExpired`, `StorageFault`, `PolicyReloadFailed`, `ProtocolMismatch`. Machine errors never include `suggestion`, `next_step`, or natural-language remediation advice.

---

## 10 · Threat Model, Three-State Origin Auth, and Commit Barrier

### 10.1 Threat Model

Protects same-user workflows against AI misrouting, env-var stripping escalation, input hijacking, and prompt-injection blast radius (plus cross-Host proxy escalation). Explicitly does not claim OS kernel sandboxing against arbitrary same-user malicious code, direct config file edits, or Unix `setsid` double-fork evasion.

### 10.2 Three-State Fail-Closed Origin Auth & Narrowed One-Shot Approval

- **Per-platform peer identity**:
  - **Windows**: `GetNamedPipeClientProcessId` + per-terminal non-breakaway Job Object (without Kill-on-close);
  - **Linux**: UDS `SO_PEERCRED` (`pid/uid/gid`) + `getsid` session check;
  - **macOS**: `getpeereid()` for UID/GID plus `LOCAL_PEERPID` / `LOCAL_PEERTOKEN` (`SOL_LOCAL`) for process identity (verified independently per platform in R0).
- **Three principal states**: `Owner` (proven outside managed terminals; sole Control Plane authority), `TerminalPrincipal(origin_terminal)` (proven inside a managed terminal; stripping `LOOMTERM_CAP_TOKEN` never escalates; defaults to `@current` inspect + own `agent emit`), and `UnknownPrincipal` (missing/ambiguous OS evidence; strictly restricted, never auto-Owner). R0 tests two concurrent environments + adopted Handoff terminals; narrow claims explicitly if global cross-env proof is bounded.
- **Approval closure & v0.1.0 one-shot scope**: Each request binds `approval_id` and `request_id` to `(origin_principal, instance_id, target_id, action, content_scope, expires_at)`. Non-waiting requests returning `AccessDenied` never auto-execute the original write even if approved later. **v0.1.0 one-shot approval covers only read-only snapshots (`max_reads: 1`) and single-command stream subscriptions** (no async claimable one-shot ticket for cross-terminal `send`/`kill`). Timeout, cancel, source exit, GUI lease loss, or target change terminates pending/unused grants; offline Desktop fails fast with `approval_required_no_gui`.
- **Session trust (`Trust this terminal for session`)**: Grants Workspace API only (never Control Plane; human-locked shell writes and `kill` still require confirmation), expires on source terminal exit or Service restart, and stays persistently visible and revocable from the fixed `40px` top control strip and `loomterm access revoke`.

### 10.3 Single-Writer Commit Barrier, Explicit Handback, and Dedup Bounds

- **Single-writer barrier**: Control transfer, revocation barrier, write admission, and Resize serialize on the Terminal's single PTY writer. Revocation completion means zero further commits under old authority; partial writes report honest byte progress or `DeliveryUnknown`; blocked writers still honor stop requests. Subscription revocation `≤100 ms` measures from `auth_epoch` increment to server stopping new frames and closing the stream under normal local load.
- **Explicit handback**: Separate current input holder from anti-regrab lock. Normal Detach, CLI disconnect, GUI crash, or lease expiry releases only the current holder; `human_override_locked` persists until explicit handback (GUI or `loomterm access handback`) or re-authorization, and old queued writes never revive.
- **Dedup bounds & interruption recovery**: In-instance dedup keys `(principal, request_id)` + target/payload hash (first `new` hashes launch spec; mismatched payload returns `Conflict`). Active in-flight registrations are never evicted; read-only `request_id` lookups never spawn new work; evicted entries past retention return expired/unknown, requiring a new `request_id`. Five interruption recovery cases forbid automatic resends on `DeliveryUnknown`.

---

## 11–14 · Extensions, Remote Research, GPUI 0.3.0 Stack, and Compatibility

- **Extensions (§11)**: Core holds runtime, Shell Hook, workspace/repo model, default-terminal toggle, `policy.toml`/auth, layout restore, and read-only Files/Git queries. Bundled static capabilities (Service, CLI toggle, Files/Git panels) distinguish hide, disable/stop, and reset without deleting user data. Optional extensions (Pet, AI Reviewer, MCP) and 3rd-party isolation PoCs do not block v0.1.0 local release.
- **Host/Home/Remote (§12)**: Keep `host_id` in resource refs and clear capability errors; SSH multi-Host, Home cross-Host Group, and 3rd-party extension PoCs are R5 optional research off the local release critical path. Local never resolves remote Services; standalone CLI `--host dev` connects directly.
- **GPUI 0.3.0 & MSRV (§13)**: Remove zero-ref `gpui-kit`; migrate to official `zed-industries/gpui` 0.3.0 and migrated `Ely-GPUI-Components`. **Verified constraint**: pinned `rust-toolchain.toml` is Rust `1.98.1`, whereas upstream migrated `Ely-GPUI-Components` (e.g. `0cc3a837e175`) declares minimum Rust `1.100` with platform patches—R0 tests toolchain + GPUI 0.3.0 + components + patches jointly (decoupled from headless verification), auditing reachable patches with 6-point evidence (official > minimal patch > unified fork). `loom-ui` stays in-repo for v0.1.0.
- **Upstream audit & versioning (§14)**: Low-frequency local-only upstream tracking (real impacts go to GitHub Issues). Four independent version axes: product version, IPC version (same-version handshake first, reject incompatible cleanly), persistence `schema_version`, and CLI `--schema-version`.
- v0.2.16 uses IPC 3 for mouse, search, absolute scroll and scrollback configuration requests. The handshake rejects mixed use with IPC 2 in v0.1.0. Save work and exit the old service before upgrading Desktop, Service and CLI together. The storage format is unchanged.

---

## 15 · Packaging, Auto-Update, and Delivery Scope Matrix

- **Windows layout**: Root (`%LOCALAPPDATA%\Programs\Loomterm\`, not on PATH) holds `loomterm-desktop.exe`, `loomterm-service.exe`, `loomterm-handoff.exe`, `loomterm-updater.exe`, `conpty.dll`, `OpenConsole.exe`, `OpenConsoleProxy.dll`; `bin\` (user PATH) holds `loomterm.exe` and optional `ltm.exe`.
- **Windows P0 auto-update constraints (R0 feasibility, R5 interruption tests, R6 release)**: Coordinate all environments sharing the install directory; block concurrent launches/COM activation during swap; defer by default when busy and drain only upon explicit user action (never force-kill work); cover `loomterm-updater.exe` self-update, `ltm.exe`, and ConPTY atomically; health-check must not execute user commands or write irreversible new-schema data. Fix `#155` in `installer.nsi`.
- **Channel deliverables**: Windows installer (NSIS) full auto-update **P0**; macOS and Linux formal packages + version check and verified download guidance **P0** (notarized silent auto-update & DEB/RPM repos deferred to v0.2.0); Headless **P0**; Windows portable ZIP **P2**.
- **Delivery matrix (P0–P3)**: Matches §15.2 of [docs/zh_cn/design.md](../zh_cn/design.md) exactly.

---

## 16 · Three-Stage Freeze, Invariants (INV-01–INV-12), and R0–R6 Roadmap

- **Three-stage freeze (§16.1)**: Stage 1 (R0 kickoff) freezes behavioral invariants & ownership; Stage 2 (R0 experiments → R2) freezes cross-module contracts (3-state origin, single-writer barrier, partial success, result lifetime, independent views, dedup & Agent task order); Stage 3 (post dual-provider & CLI) freezes public CLI/IPC/storage schemas.
- **Twelve behavioral invariants (INV-01–INV-12)**:
  - `INV-01` Zero GPUI in headless crates/apps (`cargo tree` CI gate);
  - `INV-02` Read-only probes never create envs or cold-start;
  - `INV-03` Single `.lock` writer + per-file CAS (`workspace.json`/`env.meta.json`) + `policy.toml` external reload/malformed-file safety;
  - `INV-04` No deadlock cycles & slow I/O outside hot locks;
  - `INV-05` Scoped versions (`layout_rev`, `policy_rev`, `(instance_id, auth_epoch, control_epoch)`, `(session_id, task_id, source_seq)`);
  - `INV-06` Unknown/timeout/mismatch/denied never collapse to empty list;
  - `INV-07` Transport never auto-retries `DeliveryUnknown` writes;
  - `INV-08` `TerminalView` holds no PTY ownership or `kill`/`stop` capability;
  - `INV-09` Tray stays off unless explicitly enabled by user;
  - `INV-10` Revocation ack guarantees single-writer barrier passed and subscriptions close ≤100 ms under normal load;
  - `INV-11` Machine `LoomError` carries zero `suggestion`/`next_step` fields;
  - `INV-12` Headless-verifiable behaviors committed in R1–R3 pass by the end of R3 (before R4 starts) and stay green across subsequent stages without UI regressions; R5/R6 stress & fault-injection suites remain in their stages; native focus, IME, COM, and windows require real-desktop R4/R6 validation.
- **R0–R6 phases**: R0 (`R0.1` governance/CI bootstrap PR on `main` before cutting `stage/r0`; `R0.2` GPUI 0.3.0 + MSRV; `R0.3` 5 decision-level experiments: per-platform origin, PTY revocation barrier, multi-observer view, `media.rs` slow I/O, Windows rollback feasibility) → R1 (minimal E2E Service + Core + SafeStore) → R2 (Local via `loom-local-harness` + Service dual connections + Handoff Service) → R3 (headless CLI + auth + Agent loop) → R4 (GPUI 0.3.0 Desktop UI + Local Handoff) → R5 (mandatory multi-env hardening, update interruption & soak; optional SSH/Home/3rd-party/cost research) → R6 (4-platform release candidate).
- **Governance, V1–V5 verification tiers, four-axis gates, and performance**: Land `R0.1` (`ci.yml` covering `stage/**` + `AGENTS.md`) on `main` via a bootstrap governance PR first, then branch `stage/rN` with small internal PRs and one user checkpoint + Merge Commit per Rx. Verification tiers V1–V5 define validation depth only (never implying merge authority; build PRs still run 4-platform CI; stage merges to `main` require explicit user approval): **V1** static/format/link checks (plus targeted `cargo check` for code); **V2** crate build, `fmt`, `clippy`, unit tests, and `INV-01` closure; **V3** isolated `LOOMTERM_ROOT` real-process/PTY/IPC & negative-path integration tests; **V4** real-platform experiments, fault injection, resource/perf observation, and stage-candidate 4-platform CI gate (R0 prototypes reach V4 experimental depth without claiming product acceptance); **V5** Release builds, real Windows desktop manual review, and full install/update/uninstall acceptance. Four release gates: Security, Reliability, Stability (1/10/100 terminals), Usability. Performance measurements separate Loomterm process memory/handles from Windows ConPTY/`OpenConsole.exe` child processes.

---

## 17 · Appendix: Acceptance Cases (A01–A32) and Deferred Index

All 32 cross-stage acceptance cases (`A01–A32`) and domain-grouped deferred P2/P3 entries mirror [§17 of the Chinese design specification](../zh_cn/design.md#17--附录a01a32-验收用例与延后项索引) with identical IDs, pass criteria, and stage assignments.
