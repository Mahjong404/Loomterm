# Dual hosting, lifecycle, and persistence

[简体中文](../../zh_cn/adr/host-and-lifecycle.md) · English · [Back to ADR index](README.md)

## Give the per-user host ownership of work terminals and identify instances by local endpoint

GUI and automation caller exit are connection lifecycle events. Service / Daemon owns the sole PTY, parser, and work process so Detach preserves real shell state. On-demand startup and idle exit bound resident cost without requiring login autostart, and reliability after external termination focuses on recovering the workspace environment and work records. [Lifecycle](../architecture.md#7-daemon-lifecycle)

Launchers read readiness and a randomly generated instance ID from the same-user control endpoint. Windows retains ownership of the first named pipe instance and Unix holds an exclusive file lock across socket binding and cleanup, letting OS-owned resources arbitrate concurrent startup, shutdown, and crash recovery. Terminal IDs include their owning instance, and Runtime Workers wake the Registry upon exit.

## Verify Windows service behavior and process independence separately

Controlled tests show that Job membership and shell survival across Client exit are separate concerns: a shell in an ordinary Job retains variables and working directory across Client exit, whereas closing the last handle of a kill-on-close Job terminates members, and explicit breakaway can still leave a process under an ancestor Job. [Windows Jobs](https://learn.microsoft.com/en-us/windows/win32/procthread/job-objects) · [WezTerm startup source](https://github.com/wezterm/wezterm/blob/20240203-110809-5046fc22/wezterm-mux-server/src/main.rs#L145-L154)

Loomterm reuses a ready same-user instance first. When launching a background host, startup prefers breakaway if immediate Job permissions allow it and falls back to ordinary background creation if the query fails or breakaway is denied. The unified startup and status contract centers on instance identity, readiness, and connection outcome while keeping ConPTY close, drain, and reap order and Handoff ownership intact. [Herdr CLI](https://github.com/herdrdev/herdr/blob/e8d7d9705a7a2c89cef4dd42079379f05685af87/src/platform/windows.rs#L1656-L1701) · [Herdr Core](https://github.com/herdrdev/herdr-core/blob/d21484342a1431b018f41e753b328ad049983649/crates/herdr-core/src/platform/windows.rs#L574-L674) · [ExecGroup](https://github.com/herdrdev/herdr-core/blob/d21484342a1431b018f41e753b328ad049983649/crates/herdr-core/src/platform/windows_exec.rs#L124-L176)

Windows startup disables handle inheritance in `CreateProcessW` so the background host never holds the launcher's stdout/stderr pipes open and CLI callers observe EOF cleanly.

## Exclusive lock ownership and mode switching for dual hosts (Local / Service)

Only the lock-holding instance accepts work in an environment, and any live host retains routing authority. Changing policy records a desired runtime mode: Local declines new work until the user ends existing work, Service stays live after frontend detach, and the next host starts under the new mode only after lock release. When no instance is running, Desktop opens Local in process or launches Service on demand per policy.

Local and Service share admission, receipts, layout transactions, and draining state machines. OS shutdown notices reach the host via a hidden top-level window on Windows or Unix signals. The windowless Local test driver `loom-local-harness` is strictly for testing and excluded from release packages.

*Supersession: This consolidates the provisional R1/R2 versioned headless endpoint boundaries; legacy data roots are rejected before lock creation, and the legacy Daemon binary remains only in historical staging paths.*

## Environment identity, persistence, and crash recovery

- **Work IDs and layout persistence**: Each instance assigns a contiguous range of issued work IDs to distinguish never-issued, evicted, and prior-instance results. Processes are tracked before committing layout. The lock-holding Provider is the sole layout writer, verifying both environment and layout headers together with `expected_layout_rev`. On storage failure, live objects and pending layout remain in memory while the receipt reports the terminal ID, `layout_saved=false`, and the storage error. Stop acknowledgements and confirmed exits are tracked separately, and restored layouts store launch metadata only—never replaying commands.
- **Environment relocation and redo recovery**: Moving an environment preserves its identity. After explicit copy confirmation, the writer persists a redo record, removes the copy's launcher enrollment, and commits the same new environment ID to both documents. Read-only discovery returns `StartUnknown` while recovery is unfinished. Desktop cold start resumes recovery under startup and writer locks, verifying headers and previously published contents and preserving evidence on any independent edit. Forced exit may retain an unsettled marker only when zero work survives.
- **Atomic policy updates and malformed-draft protection**: The Provider holding `.lock` checks policy revision and file digest before atomic replacement; only authorization field changes advance `auth_epoch`. On parse failure, cold start enters restricted policy and a running Provider keeps its last valid snapshot; both block business CLI access and preserve the draft.

## Windows COM Handoff and system tray

System COM activation may arrive before the GUI exists. The relay picks a live instance first (handing off only to a verified host in the same installation, with Service duplicating six ConPTY handles from the verified relay): offline Local launches Desktop via `--handoff-launch` and waits until ready before transferring handles; after Service admission, the relay attempts to activate or launch Desktop while preserving work if launch fails. Adopted processes and handles stay out of persisted layouts. Isolated experiments derive a private CLSID from the data root and use cross-process COM without altering system default-terminal registration; users can undo default-terminal registration made by the current installation. [Persistence and system integration](../architecture.md#10-persistence-and-system-integration)

Windows Service manages its Shell tray icon on the shutdown notification window thread. `service_ui.show_tray_icon` defaults to off independently of active work or desktop connections; the menu opens Desktop, displays active workload count, and requests full exit. Hiding the icon keeps Service running, and shutdown removes it. Other platforms omit Win32 tray and COM integration.
