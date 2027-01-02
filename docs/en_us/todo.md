# Future features

[简体中文](../zh_cn/todo.md) · English

## Terminal

- Restore terminal history.
- Adapt the Terminal scrollbar for Agent tool views such as Codex that lack their own scrollbar. Keep the native scrollbar in tools such as Pi.
- Expose read-only terminal `Quote` metadata via Provider/Protocol so drag-and-drop paths reuse `crates/runtime/src/term/quote.rs::typed` when the receiving shell is known.
- Wake the active blinking cursor on `500ms / 530ms` flip deadlines instead of requesting animation frames continuously while idle.

## Workspace and task recovery

- Restore the work environment and tasks after a Daemon crash, external termination, or restart, in conjunction with Terminal History recovery.
- Support recoverable AI Coding Agent sessions, task context, and progress to reduce dependence on the original process staying alive.
- Restore manual Group management controls and advanced organization rules while retaining single membership.
- Offer Repository assignment by active Pane. Keep all Panes in the Tab as the default basis for assignment.
- Add confirmation and atomic host-side validation for GUI `StopTerminate`, binding host instance, drain phase, and task set, and rejecting safely on older hosts without guard support.

## Distribution and portable edition

- Defer portable Windows ZIP and Linux tar.gz releases. Continue shipping DEB and AppImage on Linux. The Client discovers, starts, and connects to the Daemon automatically, without a Windows lifecycle choice, login entry, system service, or prestarted Daemon. Refine data classification in portable and safe modes, protect against storage media failures and support in-place automatic updates for portable installations.
- Register named environments, manage defaults, resolve alias conflicts and locate environments and versions.
- Support native macOS notarization and silent updates, trusted official DEB/RPM repositories and AppImage updates on Linux. Evaluate winget, Homebrew, npm and other distribution channels.
- From 1.x onward, assess Stable interfaces and support windows for previous protocols based on stability. Leave compatibility periods open until then.

## CLI

- Interactive attachment to a single Terminal.
- Simplified commands. The user will design the details later.

## Tab

- Improve Agent detection and display in tabs and refine the presentation of Agent status.

## GUI

- Refine the visuals and interactions of the new native desktop interface to progressively match the target UI/UX guidelines and motion quality.
- Offer a left sidebar layout combining Files and Git. Improve working directory tracking and manual navigation.
- Improve native file management and Markdown and file previews, drawing on omni-previewer and Arke.
- Extract LoomUI as a shared design system from Loomterm, Loomtable and related products. Maintain it independently when appropriate, with examples and a showcase site. Explore motion design including dot-matrix and linear Agent status animations and LUMEN physical damping.
- Revisit the temporarily disabled pet module after Client and Daemon separation.
- Add a three-state preference save ACK flow (desired, sent, persisted) so stale acknowledgements cannot overwrite newer values and the same value can retry after write failures recover.

### Settings / About

- Use a centered, rounded card at the top of About, following Winc’s Settings layout. Show the app icon, Loomterm name, version and architecture.
- Add an Updates card below it. Explain that the automatic update toggle enables checks at startup and periodically, with a prompt when a new version is available. Include a Software Update status row and a Check for Updates button.
- Keep the current Loomterm Links section styling.

### Desktop Notifications

- Clear the Windows taskbar Requesting Attention state associated with a desktop notification after the user clicks the notification banner and successfully navigates to its originating Terminal or page.

### Terminal Search

- Fix click-through and focus in the search field. A click may reach the Terminal content beneath the field and leave it unfocused. Investigate and fix after Client and Daemon separation.
- Fix intermittent failure to open search with Ctrl+Shift+F. The trigger conditions and cause are still unknown. Investigate and fix after Client and Daemon separation.
- Coalesce superseded unexecuted find queries per target and binding in the Worker (without reordering past keys, clear, close, or switches), and record 10,000-line no-match search latency benchmarks.

## Agents, permissions and extensions

- Explore low-interruption Approve-for-me authorization, limited task-scoped memory, revocation and safeguards against exceeding permissions.
- Offer two independent optional official extensions. The AI Reviewer must never override deterministic denials. The curated MCP extension shares the CLI authorization, command and error models.
- Add basic, enhanced and native integrations for mainstream Agents according to demonstrated value.

## Remote and multi-device use

- Control multiple Hosts over SSH, identify logical repositories across Hosts, organize lightweight cross-Host Groups in Home and recover after disconnections. Avoid grouping repositories by folder name alone.
- Improve Desktop Client control of remote Services and usability on poor connections.
- Control a computer’s Client or Service from phones and tablets with touch, zoom and input support.

## Maintenance

- Group future feature ideas by function.
- Obtain the user's explicit agreement for every addition or expansion.
- Match the level of detail the user described or accepted.
- Record only confirmed feature scope and implementation details.
- Track priority, sequencing, delivery stages, ownership, and estimates in the appropriate engineering documents.
- Record product defects here when the user explicitly defers them. Track ordinary engineering defects, technical debt, and temporary development work in their own records.
- Keep this file independent of active architecture design, implementation planning, and ordinary development.
- Design and abstract for future features after they are authorized for implementation.
