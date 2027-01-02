# Desktop workspace, rendering, and UX

[简体中文](../../zh_cn/adr/desktop-and-ui.md) · English · [Back to ADR index](README.md)

## Reuse tabs and splits with separate Pane and Terminal identities

Preserve optional grouping and split layouts while separating work identity from layout leaf nodes and GPUI entities so move, group, and rename operations keep the same Terminal. The product uses one active GUI (single main window plus auxiliary windows) alongside shared control and event boundaries for concurrent CLI callers. [Domain model](../architecture.md#4-domain-model)

Desktop acquires an independent GUI lease before subscribing to any terminal so it can manage work even with business CLI disabled. The desktop worker performs reads, mutations, and policy updates via `WorkspaceRead` and `WorkspaceAdmin`; `LocalBackend` and `RemoteBackend` both implement `TerminalViewSurface` and `TerminalControl`, and `UiTerminalView` borrows only those capabilities and a view key. Closing Local with live work or clients requires confirmation before orderly host shutdown; closing a Service window detaches by default, and reopening displays pending-shutdown controls to cancel or force termination.

## Single Grid, revisioned viewport paging, and pixel/animation budgets

Each terminal keeps one Grid and one effective size; only the controlling view commits size changes (published after platform confirmation), and the authority encodes logical keys and paste against live modes independently of delayed client notifications. Independent observer views maintain reading anchors remapped on reflow and explicitly invalidated on eviction.

- **Viewport projection and memory budgets**: Under a shared budget, the Daemon retains one snapshot per visible Terminal and up to four recent hidden captures, capping viewport projection at 64 MiB and total remote client receive budget (hidden snapshots, reassembly, and delivered objects) at 96 MiB; the server bounds concurrent sends and outbound bytes separately, while Local uses budget-reserved shared references. Pages bind instance, Terminal, and revision (row deltas also bind base revision); the Client validates all pages before swapping its render cache and refetches on expiry. Releasing references restores capacity after oversized media is refused.
- **Lease reclamation and update loop**: Local drives the host event loop while Service uses a dedicated Watch long poll, coalescing dirty views across a single-slot channel to GPUI and periodically refreshing metadata. On Windows, a new attach reclaims the prior GUI lease immediately once the old peer's process handle signals exit (retaining at most one handle per lease, falling back to expiry when unavailable). Sustained-load benchmarks live outside default tests via the [Windows baseline](../../../scripts/r5-baseline.py) and `r5_dual_connection`, accounting for ConPTY and shells separately.
- **Images, search, clipboard, and notifications**: Under the Term-to-Graphics lock order, the Daemon projects up to 128 placements and 64 MiB of distinct pixels per viewport as immutable references; a dedicated Client worker fetches and validates 36 KiB pages (rechecking instance, image, generation, and screen state so slow reads never stall input or shutdown). Visible animations cache up to 64 extra frames / 32 MiB and clear on stop, hide, or replacement. Search ranges travel with the Surface revision to project bounded visible matches. Pending clipboard operations bind lease, active terminal, and request ID, claiming one-shot authorization before OS writes; OSC 99 notifications use per-terminal bounded queues and report `untracked` when the OS lacks close callbacks.

## Winc-inspired card frame, layered glass, motion, and compact Agent styles

Native UI changes are verified via interactive HTML prototypes before implementation, shipping restrained `Loom Neutral Dark / Light` defaults alongside 14 bundled terminal presets synced with `ely_gpui_component::theme::Theme`. Paired with `Acrylic` / `Mica` / `Mica Alt` backdrops and a user opacity slider, progressive alpha flows from `bg_window` (most translucent) → `bg_rail` (medium) → `bg_terminal` (denser with `1px` subtle borders), degrading to opaque Winc cards at `100%`.

Visual tokens standardize on `12/8/6px` radii, `11/12/13px` type sizes, `88%` frosted overlays, and floating-capsule active states, with `180–240ms` interruptible spring-damped motion (zero animation on terminal grid output) and recalibrated light-mode status colors separating red and amber. The sidebar groups each tab across all its panes, lets the domain layer select representative agents, and offers five pill-free, animated Agent status styles (defaulting to `18px` geometric glyphs).

*Supersession: This replaces the R4 shell's saturated `#363B58` blue-purple selection fills, always-visible divider handles, zero-padding canvas, and early v0.2.0 `28×28` monogram badges and opaque overlays.*

## Independent auxiliary Settings window and display-preference storage

Settings runs as a single-instance auxiliary `SettingsWindow` (six-section left nav + right cards), keeping the terminal visible for live material, theme, and Agent indicator previews while honoring the single-main-window plus auxiliary-windows boundary and streamlining the main window's Esc stack with the terminal find bar. Display preferences such as language, reduced motion, and automatic update checks live in `desktop.json`, separate from `policy.toml`.

*Supersession: This replaces the R4 `610px` single-column centered Settings popover inside the main window.*

## Concurrency and safety boundaries for read-only Files and Git panels

To keep directory scans and Git commands off the terminal input path, the Provider dispatches repository discovery and Files/Git queries to at most three concurrent workers, caching repository roots briefly per directory and canceling stale results by panel generation. Files enforces the navigation root, and Git runs with optional locks disabled after directory and repository config checks (conservative checks may mark unusual mounts or externally configured repositories unavailable).
