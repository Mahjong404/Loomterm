//! R0 probes. Install each adapter only on the private test PTY, after the
//! child reports readiness. Neither adapter is selected by a product launch.

use std::{
    ops::Range,
    sync::{Arc, Mutex},
    thread,
    time::{Duration, Instant},
};

use alacritty_terminal::{
    grid::Dimensions,
    index::{Column, Line, Point},
    term::{Answer, Change, Graphics as Callback, Term},
};

use crate::term::{
    Quote, TerminalPalette,
    pty::{self, Launch, Pty, RuntimeConfig, ShutdownOutcome},
};

mod mapping;
mod media;
mod projection;

const WAIT: Duration = Duration::from_secs(20);
const CELL: (u16, u16) = (8, 16);
const SIZE: (usize, usize) = (64, 8);

pub(in crate::term) fn child() -> Pty {
    with_apc(String::new())
}

fn with_apc(apc: String) -> Pty {
    // Return a distinct marker after processing the input, never accept the
    // console's own echo. The burst command pushes the anchor out of history.
    #[cfg(windows)]
    let launch = Launch {
        program: Some((
            std::env::var("LOOMTERM_TEST_POWERSHELL").unwrap_or_else(|_| "powershell.exe".into()),
            vec![
                "-NoProfile".into(),
                "-NonInteractive".into(),
                "-Command".into(),
                r#"
[Console]::WriteLine('R0_READY')
while ($null -ne ($line = [Console]::ReadLine())) {
    if ($line -eq 'apc') { [Console]::Write($env:LOOM_R0_APC) }
    if ($line -eq 'burst') { 1..100 | ForEach-Object { [Console]::WriteLine("row$_") } }
    [Console]::WriteLine("DONE_$line!")
}"#
                .into(),
            ],
        )),
        quote: Quote::PowerShell,
        cwd: std::env::temp_dir(),
        env: vec![("LOOM_R0_APC".into(), apc)],
        reports: false,
    };
    #[cfg(unix)]
    let launch = Launch {
        program: Some((
            "/bin/sh".into(),
            vec![
                "-c".into(),
                r#"
stty -echo || exit 1
echo R0_READY
while IFS= read -r line; do
    if [ "$line" = apc ]; then printf '%s' "$LOOM_R0_APC"; fi
    if [ "$line" = burst ]; then
        i=0
        while [ "$i" -lt 100 ]; do i=$((i+1)); echo "row$i"; done
    fi
    echo "DONE_$line!"
done"#
                    .into(),
            ],
        )),
        quote: Quote::Posix,
        cwd: std::env::temp_dir(),
        env: vec![("LOOM_R0_APC".into(), apc)],
        reports: false,
    };
    let (pty, _) = pty::spawn(
        &launch,
        SIZE,
        CELL,
        RuntimeConfig {
            scrollback: 48,
            ..Default::default()
        },
        TerminalPalette::default(),
    )
    .unwrap();
    wait_for(&pty, "R0_READY");
    pty
}

fn row<T>(term: &Term<T>, y: i32) -> String {
    term.grid()[Line(y)]
        .into_iter()
        .map(|cell| cell.c)
        .collect()
}

pub(in crate::term) fn wait_for(pty: &Pty, expected: &str) {
    let deadline = Instant::now() + WAIT;
    loop {
        {
            let term = pty.term.lock();
            assert_eq!(term.grid().display_offset(), 0);
            if (0..term.screen_lines() as i32).any(|n| row(&term, n).contains(expected)) {
                return;
            }
            assert!(
                Instant::now() < deadline,
                "waiting for {expected}: {:?}",
                (0..term.screen_lines() as i32)
                    .map(|n| row(&term, n))
                    .collect::<Vec<_>>()
            );
        }
        thread::sleep(Duration::from_millis(1));
    }
}

pub(in crate::term) fn input(pty: &Pty, text: &str) {
    let end = if cfg!(windows) { '\r' } else { '\n' };
    pty.try_user_input(format!("{text}{end}").into_bytes(), 65536)
        .unwrap();
    wait_for(pty, &format!("DONE_{text}!"));
}

pub(in crate::term) fn stop(pty: &Pty) {
    assert!(pty.stop());
    assert_eq!(pty.wait_for_shutdown(WAIT), Some(ShutdownOutcome::Stopped));
}
