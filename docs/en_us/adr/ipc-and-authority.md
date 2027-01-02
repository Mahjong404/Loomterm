# IPC, authority, and collaboration

[简体中文](../../zh_cn/adr/ipc-and-authority.md) · English · [Back to ADR index](README.md)

## Three-state principal origin and management access

The server classifies callers fail-closed from OS peer evidence: Windows places managed child processes in dedicated Jobs, and Unix verifies local peer credentials and managed session membership. Only verifiable positive evidence is accepted; missing or conflicting evidence resolves to `UnknownPrincipal` (restricted by default, never auto-escalated). Granting `Owner` requires independent proof of external origin:

- **Standard Desktop launch**: After verifying user, process identity, and managed origin, IPC recognizes the Desktop executable from the same installation directory as an external Owner without requiring a pre-created `.owner.json`.
- **Enrolled headless launcher**: In an empty isolated root or verified stopped environment, a trusted operator runs `loomterm-service --launcher-identity` directly from the external launcher and saves the output as `.owner.json`. Neither the CLI nor an online service enrolls callers. Each connection validates direct parent process, creation timestamp, and managed membership; changing launchers or confirming an environment copy requires re-enrollment (deliberate edits by the same OS user are outside this boundary).

## Dual connections (control + media) and bounded event journals

Workspace Terminal metadata evolves independently of visible Surface updates so hidden Tabs receive status changes without fetching hidden viewports. Directory projection distinguishes local paths from SSH origins so local Files and Git commands run only against explicit local directories.

- **Control vs. media separation**: An independent control connection owns the GUI lease, and the server issues one-use tickets for authorized views (binding instance, lease, subscription, view, and OS peer verification). Each media connection pulls a complete projection or revision-matched raw image, rechecking lease liveness between chunks; dropped or mismatched frames trigger refetch, and reconnection restores subscriptions only. On Windows, queued control and media requests signal a coalescing event to wake the host while accepting connections racing cancellation.
- **Bounded events and request receipts**: Events use long polling with separate connection limits and a bounded cursor journal; PTY Workers emit coalesced wakeups, and expired cursors require fresh snapshot recovery. The service serializes admission while keeping blocking transport I/O on bounded workers. Creation deduplication records persist until work completes (replays match principal, request ID, and launch arguments so a first-launch layout revision advance stays safe), and completed records expire on a timer; at capacity, new writes are rejected while keeping the stop path open. Querying a request ID returns the original receipt and waiting on the terminal ID yields the outcome; exited terminals keep bounded tail text and exit status only, with no cross-restart recovery.

*Supersession: Provisional R1 wire formats and capacity limits were finalized under the dual-connection and budget contracts validated by R5 baselines.*

## Write ordering, human control lock, revocation barrier, and approvals

- **Single-writer ordering and revocation barrier**: Input, protocol replies, and Resize per terminal share a bounded commit order. Authority, control generation, and expiry are rechecked at the actual writer (native write thread on Windows, PTY event loop on Unix). Revocation invalidates affected grants before waiting on a writer barrier so queued stale input cannot execute after handback. Display preferences and unrelated revocations preserve valid writes. Partial writes or lost receipts report confirmed bytes or `DeliveryUnknown` without automatic replay; callers query only the original request ID. Queue acceptance never proves child consumption.
- **Human control lock**: Human takeover locks out agent writes immediately; detach, disconnect, or expiry releases only the holder, and explicit handback is required to clear the lock.
- **Approval scope and lifecycle**: Requests resolve their target at submission and bind source terminal, instance, business request, action, scope, and expiry. One-time grants freeze a specific command's output for a single claim or bind a single command stream (ending on completion, timeout, or revocation), never replaying writes. Workspace session trust ends with the source terminal or instance, supports individual or full revocation, and respects human locks and management boundaries. Live Desktop receives approval events and clears pending or unclaimed grants on lease loss; headless mode requires the Owner to explicitly enable simulated approvals, otherwise cross-terminal requests return `approval_required_no_gui`.

## Agent fact binding and read-receipt consumption

Workspace CLI policy gates L1 reporting while the terminal parses L2 independently. Active L1 bindings suppress lower-priority sources until command or terminal exit, with late events arbitrated by session, task, and source sequence.

Inputs, automatic replies, and queries on new hosts preserve unread state. Desktop rechecks window focus, occlusion, and view binding on the next frame before emitting a positive focus acknowledgement; the Provider validates the active desktop lease, layout, visible pane, and focus sequence (independent of publication epoch) and consumes unread state by terminal, session, and publication epoch, or via explicit acknowledgement.
