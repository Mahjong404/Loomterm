# Loomterm features

[简体中文](../zh_cn/features.md) · English

## Workspace

- Organize shells in tabs, groups, and split panes. Profiles can specify a name, launch command, and working directory. Run actions from the Commands palette and pin frequent actions in shortcut settings.
- The Daemon retains work terminals after the main window closes. Reopen the GUI to return to any live shells, programs, and scrollback. After a Daemon restart, Loomterm restores saved layout and launch details. Opening a Pane starts a new Terminal with its saved launch configuration.
- Collapse the sidebars or drag their edges to resize them. Files follows the working directory reported by the active Pane. Git operates on the local repository. When Loomterm recognizes a remote OSC 7 directory report and its SSH route, Files can try to browse the directory through a separate, non-interactive SSH connection. End-to-end validation against a live SSH environment is pending.
- Customize themes, interface and terminal fonts, background images, and opacity. Blur and window material depend on the OS and compositor.

## Terminal

- The terminal supports 256 colors, truecolor, wide characters, combining marks, IME, and xterm and Kitty input protocols. Use the [shortcuts](keys.md) to search scrollback, select, copy, and paste. You can keep a selection while scrolling. Adjust terminal font size in Settings.
- Kitty graphics and animation, OSC notifications, and clipboard protocols are supported. The active Client handles clipboard requests. Clipboard content reads check user permission, and writes are scoped to the active Pane and the request deadline. Notification capabilities depend on the OS.
- Supported shell integration reports directory, title, and command status. The Runtime resets leftover input modes at supported command boundaries. You can also invoke Reset Input Modes manually.
- A tab displays command and Agent state from its active Pane. Programs can report status with supported OSC signals. An optional Herdr integration provides external records.

## Tools and system integration

- Enable command-line control in Settings for `loomterm ctl sessions`, `read`, `send`, and `key`. These commands reach work terminals through the same-user Daemon. On Windows, pipe or redirect CLI output from the GUI release executable.
- Open a directory with `loomterm -d FOLDER`, or launch a program with `loomterm -e PROGRAM [ARG...]`.
- On Windows, choose Loomterm as the default Terminal in Settings. The Daemon owns adopted console sessions. See [Install](install.md) for installation and updates.
