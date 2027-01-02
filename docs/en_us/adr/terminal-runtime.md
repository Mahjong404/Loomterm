# Terminal runtime and protocols

[简体中文](../../zh_cn/adr/terminal-runtime.md) · English · [Back to ADR index](README.md)

## Compile the Terminal Runtime independently

The terminal engine that runs without a GPUI Application lives in `loomterm-runtime`, depended on directly by both GUI and Daemon. A standalone crate lets CI verify the actual headless dependency closure against the workspace lockfile. Shell quoting, prompt marks, clipboard protocol data, and logical graphics belong to the Runtime; drag and drop, navigation, consent UI, and GPU textures belong to the Client.

## Use the PTY input channel for core protocol replies

Handling core writes and pixel-size replies in the Runtime Listener keeps replies working while the View event pump is paused or absent. Startup and resize use the same fitted dimensions. The Listener runs during parsing and reads a resize-updated size snapshot, avoiding a second Term lock acquisition; reusing the EventLoop write channel preserves reply ordering with no extra thread. [Runtime and rendering](../architecture.md#6-runtime-and-rendering)

Color queries also receive replies during parsing. Alacritty passes each query's visible OSC override to the Runtime Listener so sets, queries, and resets take effect in stream order within a single output batch. The Listener falls back to the RGB default snapshot only when no override applies. Palette updates share the Term lock with parsing and reuse the existing input channel, while Alacritty's default callback still emits the original color request event for other consumers. [Runtime and rendering](../architecture.md#6-runtime-and-rendering)

## Release the PTY on the Worker before publishing completion

The pinned Alacritty EventLoop returns ownership of the raw PTY. The existing I/O Worker drops the returned EventLoop and parser state before signalling completion and permitting join, keeping native blocking teardown off the GUI thread without per-terminal cleanup threads. Windows startup handle and pipe fixes live in the pinned fork source while keeping its terminal protocol and Handoff paths intact. [Runtime and rendering](../architecture.md#6-runtime-and-rendering) · [Upstream provenance](../upstream.md)

The pinned OpenConsole emits DA1 at startup and waits up to three seconds; on early teardown HPCON closure returns first while the output pipe and worker process linger until timeout. Existing pipe threads match the startup sequence and complete that reply independently of EventLoop shutdown, and teardown waits with a deadline for the reply before reclaiming resources under the existing contract. System ConPTY fallback and external Adopt keep their standard protocol path. [OpenConsole startup source](https://github.com/microsoft/terminal/blob/v1.24.12741.0/src/host/VtIo.cpp#L179-L218)

## Pass Runtime configuration by value

SettingsStore persists application settings while Runtime launch and live updates share a value snapshot of user-configurable fields. Alacritty retains the applied defaults and compares fields before updating; its dedicated update path reuses primary-grid history resizing, preserves VT-controlled cursor and keyboard modes, and avoids redundant title events or full redraws while following the existing Term-to-Worker lock order with resize, protocol output, and stop. [Runtime and rendering](../architecture.md#6-runtime-and-rendering)

## Aggregate metadata and command state during the output scan

Reuse `Tapped` protocol recognition and holder detection to parse OSC 133, alternate-screen transitions, and OSC 7502 in stream order as the Worker reads complete sequences, updating Shell and Agent state. Metadata uses its own lock while ordinary text follows the existing scanner and VTE path. The Client coalesces display changes and retains trigger titles, statuses, or command durations. On-demand field borrowing preserves record limits and lets headless callers read state without an event consumer. [Runtime and rendering](../architecture.md#6-runtime-and-rendering)

`run` submission requires a confirmed idle prompt, no active draft, and input authority. Callers wait by command ID; the runtime keeps bounded text for the current or most recent command and fails explicitly when output is unavailable.

## Maintain history in batches on the PTY Worker

Reuse the EventLoop and two-second idle policy so headless sessions also compact scrollback. Both grids track pending maintenance bits by physical ring slot—scrolling marks rows entering history and decoding marks materialized slots—rebuilding indices after resize, reflow, or layout changes. Maintenance tries the fair Term lock without blocking and inspects up to 64 rows per batch (scaled down for wider grids), preserving PackedRow encoding, viewport protection, and on-demand recovery while bounding lock hold time. Once both grids drain pending work, the Worker returns to waiting on PTY or history activity. [Runtime and rendering](../architecture.md#6-runtime-and-rendering)

## Limit protocol and snapshot changes to backward-compatible minimal extensions

Everyday terminal improvements build on the existing dual-host, three-state origin auth, and single-writer commit barrier without rework. Supporting scrollbars, rich text flags, cursor shapes, and full-history search uses only `#[serde(default)]` additions to `ViewportSnapshot` (`history_size`, `cursor_shape`) and `Style` (`flags`), adds `Action::ScrollAbsolute` and `Action::Search`, and raises `loom-provider`'s default scrollback `HISTORY` to `10_000` lines while leaving single-frame projection and media budgets unchanged.
