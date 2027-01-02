# Platform and upstream

[简体中文](../../zh_cn/adr/platform-and-upstream.md) · English · [Back to ADR index](README.md)

## Adopt ELYTerminal as the native terminal baseline

Loomterm needs mature terminal interaction, GPU rendering, and Windows system integration. It adopts the pinned ELYTerminal source, its Alacritty/VTE forks, ConPTY, and GPUI platform forks. The previous project supplies lifecycle and test experience, and work is ported only where it fits the new ownership boundary, licensing, and practical benefit. [Upstream and versions](../upstream.md)

## Keep a single GPUI type system

The root workspace pins one patched GPUI 0.3.0 source matching Ely's commit together with Ely-GPUI-Components to preserve a single type graph and GUI-free headless dependency checks. Upstream GPUI 0.3.0 drops files on Windows clipboard writes and leaks clicks through dialogs to underlying controls; replacing only platform backends causes incompatible AccessKit types, and minimal patch trials did not cover all reachable paths. Reassess each retained patch on upgrades. [Upstream and versions](../upstream.md)

The command palette reuses existing keyboard actions, and terminal commands and shell input-mode resets execute in the Daemon Runtime so manual actions and shell integration share one terminal state.

*Supersession: This replaces the earlier supplemental `gpui-kit` plan; the unused `gpui-kit` dependency was removed in v0.1.0.*

## Prefer MSVC on Windows

Windows native development uses MSVC and Visual Studio Build Tools so compilation, execution, and system-integration validation share one toolchain. GNU and MinGW remain as a fallback path. [Build and validation](../develop.md#build-and-check)

## Isolate backdrop and shell-detection FFI inside `loom-platform`

To keep `#![forbid(unsafe_code)]` on `crates/loom-ui` and `apps/loomterm-desktop` and preserve the GPUI-free headless closure (`INV-01`), Windows 11 Mica detection, window rounding and frame configuration, cross-platform shell detection, and home directory resolution live in `crates/loom-platform::{backdrop, shells}` behind safe APIs.
