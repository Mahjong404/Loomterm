# Loomterm features

[简体中文](../zh_cn/features.md) · English

## Workspace

- Organize shells in tabs, groups, and split panes. Profiles can specify a name, launch command, and working directory. Run actions from the Commands palette and pin frequent actions in shortcut settings.
- The Daemon retains work terminals after the main window closes. Reopen the GUI to return to any live shells, programs, and scrollback. After a Daemon restart, Loomterm restores saved layout and launch details. Opening a Pane starts a new shell.
- Collapse the sidebars or drag their edges to resize them. Files follows the working directory reported by the active Pane. Git operates on the local repository. If a remote shell reports its directory over OSC 7, Files can browse it through a separate SSH connection that does not prompt for a password.
- Customize themes, interface and terminal fonts, background images, and opacity. Blur and window material depend on the OS and compositor.

## Terminal

- The terminal supports 256 colors, truecolor, wide characters, combining marks, IME, and xterm and Kitty input protocols. Use the [shortcuts](keys.md) to search scrollback, select, copy, paste, and zoom. You can keep a selection while scrolling.
- Kitty graphics and animation, OSC notifications, and clipboard protocols are supported. Clipboard requests from terminal programs are subject to user approval and an active GUI. Notification capabilities depend on the OS.
- Supported shell integration reports directory, title, and command status. The Runtime resets leftover input modes at supported command boundaries. You can also invoke Reset Input Modes manually.
- A tab displays command and Agent state from its active Pane. Programs can report status with supported OSC signals. An optional Herdr integration provides external records.

## Tools and system integration

- Enable command-line control in Settings for `loomterm ctl sessions`, `read`, `send`, and `key`. These commands reach work terminals through the same-user Daemon. On Windows, pipe or redirect CLI output from the GUI release executable.
- Open a directory with `loomterm -d FOLDER`, or launch a program with `loomterm -e PROGRAM [ARG...]`.
- On Windows, choose Loomterm as the default Terminal in Settings. The Daemon owns adopted console sessions. See [Install](install.md) for installation and updates.
