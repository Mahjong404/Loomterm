# Keys

English / [中文](../zh_cn/keys.md)

Settings › Terminal › Shortcuts lists them all, as this platform binds them, and changes any: Change takes the next key you press for that command, Escape keeps its keys, Backspace leaves it without one, and the arrow beside a changed one brings its own keys back. `shortcuts` in `settings.json` holds the same, a list of keys by command, such as `"shortcuts": {"clear": ["ctrl-alt-l"]}`. A key you give one command takes it from another command's own keys. Tab, Shift-Tab, F6 and Shift-F6 cannot be taken: they move the focus, and in the terminal they go to the program.

| | macOS | Windows and Linux |
|---|---|---|
| New Tab | Cmd-T | Ctrl-Shift-T |
| Close the Pane and close its Tab when the last Pane closes | Cmd-W | Ctrl-Shift-W |
| Split right, split down | Cmd-D, Cmd-Shift-D | Ctrl-Shift-E, Ctrl-Shift-O |
| Next, previous Pane | Cmd-], Cmd-[ | Ctrl-Shift-N, Ctrl-Shift-P |
| Move the Pane left, right, up, down | Cmd-Option-arrows | Ctrl-Shift-Alt-arrows |
| Tab 1 to 8, last | Cmd-1 to Cmd-8, Cmd-9 | Alt-1 to Alt-8, Alt-9 |
| Next, previous Tab | Ctrl-Tab, Ctrl-Shift-Tab | Ctrl-Tab, Ctrl-Shift-Tab |
| Tab sidebar | Cmd-B | Ctrl-Shift-B |
| Right column | Cmd-Alt-B | Ctrl-Shift-Alt-B |
| Copy, paste | Cmd-C, Cmd-V | Ctrl-Shift-C, Ctrl-Shift-V; on Windows Ctrl-V pastes too, and Ctrl-Insert copies and Shift-Insert pastes |
| Copy the selection, or paste when none | Right press, with Settings › Terminal › Right click pastes on | Right press, with that switch on; on by default on Windows |
| Select all | Cmd-A | Ctrl-Shift-A |
| Find | Cmd-F | Ctrl-Shift-F |
| Reset input modes | Cmd-R | Ctrl-Shift-R |
| Previous or next prompt | Cmd-Up or Cmd-Down | Ctrl-Shift-Up or Ctrl-Shift-Down |
| Clear the history and the screen above the prompt | Cmd-K | Ctrl-Shift-K; on Windows the history alone |
| Zoom in, zoom out, reset zoom (Embedded reference entry point) | Cmd-=, Cmd-minus, Cmd-0; Ctrl with the wheel | Ctrl-=, Ctrl-minus, Ctrl-0; Ctrl with the wheel |
| Open a link, underlined while the pointer is over it | Cmd-press | Ctrl-press |
| Full screen | Ctrl-Cmd-F | F11 |
| Settings | Cmd-, | Ctrl-, |
| Minimize | Cmd-M | |
| Quit | Cmd-Q | Ctrl-Shift-Q |
