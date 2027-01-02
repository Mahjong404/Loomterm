# Packaging, updates, and release boundaries

[简体中文](../../zh_cn/adr/packaging-and-updates.md) · English · [Back to ADR index](README.md)

## Workspace packaging and system-integration boundaries

Release integration keeps the 15-member Cargo workspace and Rust 1.100.1 MSVC baseline without introducing a second GPUI runtime or update downloader. Full four-platform builds are gated by `ci.yml` (`scope=full`), while Windows ZIP/NSIS and Linux packages retain dedicated build and verification scripts. The repository has no general automatic Release workflow, so manual or CI packaging outputs do not establish production publication or signing acceptance.

Installed Windows Handoff and isolated data-root experiments use distinct CLSIDs. The NSIS installer writes only the exact LocalServer command for Loomterm's private CLSID and conditionally removes it according to install ownership. Default-terminal delegation, cross-process Handoff, real HKCU selection, and full install/removal flows require separate isolated-account acceptance.

## Windows whole-package transactional updates and rollback

The installation directory is the atomic replacement boundary for shared binaries and ConPTY, enabled only for installed layouts:

- **Occupancy checks and orderly draining**: Installed hosts authenticate the updater executable and managed origin over a dedicated same-user pipe exposing only status queries and explicit wait-to-drain requests, never granting permission to force-terminate user terminals. By default the updater checks colocated processes and shared ConPTY handles and reports occupancy details; `loomterm-updater.exe apply <package> --drain` requests orderly draining, preserves live work, and expects re-application once processes exit. An exclusive install lock and persistent transaction marker block new instances and COM Handoff during updates.
- **Signature and inventory verification**: `loom-updater` validates the Ed25519 manifest signature against the installed public key, strict SemVer precedence, fixed file inventory, and SHA-256 digests (preserving optional short-alias choices).
- **External executor, health checks, and rollback**: A staged executor outside the install directory rechecks occupancy, verifies a complete backup, and atomically replaces every file including the updater itself. After COM suspension, held factory references explicitly reject new work and revoke registration, re-registering from a fresh process on rollback. Health checks run before environment discovery (Desktop and Service exercise terminal parsing in memory); failures restore the full previous batch, and the transaction journal stays until package health checks pass before reopening admission. Interrupted runs support `recover` (or `recover <install>` on the retained external executor if the new updater fails to start), with callers reading the inherited pipe through EOF and inspecting the final JSON result.

Claiming production automatic update support requires configuring a trusted release public key, registering the actual installed inventory, and validating real upgrade and rollback flows.

## Cross-platform update checks and download guidance

Settings parses platform asset URLs and SHA-256 digests from GitHub Release metadata, displays the hash, and opens direct download links without silently downloading or replacing a running application:

- **Windows**: Users download, verify the hash, extract the package, and explicitly choose the package directory to launch `loomterm-updater.exe apply <package> --drain`.
- **macOS and Linux**: The product boundary is version checking and SHA-256 download guidance with no silent in-place replacement. Source builds and four-platform CI do not prove notarization, production package signing, or release-feed configuration; real installation, upgrade, rollback, and removal require separate release-environment acceptance records.
