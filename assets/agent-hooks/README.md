# Loomterm Agent hook templates

Merge the hooks from [Claude Code](claude-code.json) into Claude Code settings or use [Codex](codex.json) in the Codex hooks configuration. Replace the placeholder command with absolute paths to Python 3 and [the adapter](loomterm-agent-emit.py). Quote paths with spaces. Set LOOMTERM to the full CLI executable path if loomterm is absent from PATH. Run the agent inside a managed terminal with cli_workspace_api enabled. The CLI uses @current and the provider checks the caller identity.

Prompt submission and tool starts report Working. Stop reports Done for the turn. The Claude Code template also reports Blocked on a permission request and Error on StopFailure. These facts describe hook events. A Stop event alone cannot establish whether every tool succeeded. The adapter uses a native turn ID when available, and otherwise reports session-wide facts. Keep task ID availability consistent within a session. Missing, rejected and timed-out reports leave the hook successful so they cannot block tools or override approvals.

Only the event name, optional turn ID and monotonic sequence are passed to the CLI. Prompt text, tool arguments and terminal output stay out of the report.

See the [Claude Code hook reference](https://code.claude.com/docs/en/hooks) and [Codex hook reference](https://developers.openai.com/codex/hooks/).

### Windows troubleshooting

Use a JSON command such as `"\"C:\\Program Files\\Python\\python.exe\" \"C:\\My Tools\\loomterm-agent-emit.py\""` or `"py -3 \"C:\\My Tools\\loomterm-agent-emit.py\""` for each hook. In PowerShell set LOOMTERM to the absolute path of loomterm-cli.exe if needed.

Starting Codex alone leaves the tab Idle. Set $env:LOOMTERM_HOOK_DEBUG='1' in the managed shell before starting Codex and submit a prompt. Check hook stderr for the event, state, sequence, task ID presence and result. No diagnostic suggests checking hook registration and interpreter paths. FileNotFoundError indicates a missing executable. For a timeout or nonzero exit, run loomterm agent list and check the managed terminal identity and cli_workspace_api policy. Compare the terminal and session in the list with the target tab. Remove the variable after diagnosis. Diagnostics are silent by default.
