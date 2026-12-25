# Future features

[简体中文](../zh_cn/todo.md) · English

## Terminal

- Restore terminal history.
- Adapt the Terminal scrollbar for Agent tool views such as Codex that lack their own scrollbar. Keep the native scrollbar in tools such as Pi.

## Workspace and task recovery

- Restore the work environment and tasks after a Daemon crash, external termination, or restart, in conjunction with Terminal History recovery.
- Support recoverable AI Coding Agent sessions, task context, and progress to reduce dependence on the original process staying alive.

## Distribution and portable edition

- Support a portable Loomterm edition. The Client discovers, starts, and connects to the Daemon automatically, without a Windows lifecycle choice, login entry, system service, or prestarted Daemon.

## CLI

- Interactive attachment to a single Terminal.
- Simplified commands. The user will design the details later.

## Tab

- Improve Agent detection and display in tabs and refine the presentation of Agent status.

## GUI

- Revisit the temporarily disabled pet module after Client and Daemon separation.

### Settings / About

- Use a centered, rounded card at the top of About, following Winc’s Settings layout. Show the app icon, Loomterm name, version and architecture.
- Add an Updates card below it. Explain that the automatic update toggle enables checks at startup and periodically, with a prompt when a new version is available. Include a Software Update status row and a Check for Updates button.
- Keep the current Loomterm Links section styling.

### Desktop Notifications

- Clear the Windows taskbar Requesting Attention state associated with a desktop notification after the user clicks the notification banner and successfully navigates to its originating Terminal or page.

### Terminal Search

- Fix click-through and focus in the search field. A click may reach the Terminal content beneath the field and leave it unfocused. Investigate and fix after Client and Daemon separation.
- Fix intermittent failure to open search with Ctrl+Shift+F. The trigger conditions and cause are still unknown. Investigate and fix after Client and Daemon separation.

## Maintenance

- Group future feature ideas by function.
- Obtain the user's explicit agreement for every addition or expansion.
- Match the level of detail the user described or accepted.
- Record only confirmed feature scope and implementation details.
- Track priority, sequencing, delivery stages, ownership, and estimates in the appropriate engineering documents.
- Record product defects here when the user explicitly defers them. Track ordinary engineering defects, technical debt, and temporary development work in their own records.
- Keep this file independent of active architecture design, implementation planning, and ordinary development.
- Design and abstract for future features after they are authorized for implementation.
