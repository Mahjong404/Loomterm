use std::{fs, path::PathBuf, sync::Barrier, thread};

use alacritty_terminal::{
    grid::Dimensions,
    vte::ansi::{CursorShape, CursorStyle},
};

use super::{
    lifecycle::{cmd, grid_contains, isolated, until},
    *,
};
use crate::term::shell::{command, install, launch};

const DEADLINE: Duration = Duration::from_secs(12);

#[test]
fn windows_headless_launch_and_config() {
    isolated(
        "term::pty::through_conpty::launch_config::windows_headless_launch_and_config",
        || {
            let data = std::env::current_exe()
                .unwrap()
                .with_file_name("Runtime 配置's data");
            fs::create_dir(&data).unwrap();
            let powershell = PathBuf::from(std::env::var_os("SystemRoot").unwrap())
                .join(r"System32\WindowsPowerShell\v1.0\powershell.exe");
            explicit_program(&powershell, &data);
            integrated_shell(&powershell, &data);
            update_running_terminals();
        },
    );
}

fn explicit_program(powershell: &std::path::Path, data: &std::path::Path) {
    let script = data.join("launch check.ps1");
    fs::write(data.join("cwd marker.txt"), "isolated runtime cwd").unwrap();
    fs::write(
        &script,
        r#"param([string]$value)
if ($value -cne $env:LOOMTERM_ARG) { exit 21 }
if ((Get-Content -LiteralPath '.\cwd marker.txt' -Raw -ErrorAction SilentlyContinue) -cne 'isolated runtime cwd') { exit 22 }
if ($env:LOOMTERM_TEST_VALUE -cne 'effective') { exit 23 }
if ($env:TERM -cne 'xterm-256color') { exit 24 }
[Console]::WriteLine('HEADLESS_ARGUMENTS_OK')
exit 19
"#,
    )
    .unwrap();
    let args = [
        "-NoProfile".into(),
        "-ExecutionPolicy".into(),
        "Bypass".into(),
        "-File".into(),
        script.to_str().unwrap().into(),
        "Unicode 配置 with spaces\\".into(),
    ];
    let mut launch = command(powershell.to_str().unwrap(), &args, data.to_path_buf()).unwrap();
    launch.env = vec![
        ("LOOMTERM_ARG".into(), args[5].clone()),
        ("LOOMTERM_TEST_VALUE".into(), "old".into()),
        ("loomterm_test_value".into(), "effective".into()),
    ];
    let (pty, _) = spawn(
        &launch,
        (71, 17),
        (7, 13),
        RuntimeConfig::default(),
        crate::term::TerminalPalette::default(),
    )
    .unwrap();
    let Some(ShutdownOutcome::Exited(Some(status))) = pty.wait_for_shutdown(DEADLINE) else {
        panic!("explicit headless program did not exit");
    };
    assert_eq!(status.code(), Some(19));
    assert!(grid_contains(&pty, "HEADLESS_ARGUMENTS_OK"));
    let term = pty.term.lock();
    assert_eq!((term.columns(), term.screen_lines()), (71, 17));
}

fn integrated_shell(powershell: &std::path::Path, data: &std::path::Path) {
    let scripts = data.join("shell integration");
    install(&scripts).unwrap();
    let launch = launch(
        powershell.to_str().unwrap(),
        &[],
        data.to_path_buf(),
        &scripts,
    )
    .unwrap();
    assert!(launch.reports);
    assert_eq!(launch.quote, Quote::PowerShell);
    let (pty, mut events) = spawn(
        &launch,
        (80, 24),
        (8, 16),
        RuntimeConfig::default(),
        crate::term::TerminalPalette::default(),
    )
    .unwrap();
    let expected = data.canonicalize().unwrap();
    until("PowerShell integration folder report", || {
        let mut found = false;
        while let Ok(event) = events.try_recv() {
            if let PtyEvent::Folder(folder, None) = event {
                found |= folder.canonicalize().is_ok_and(|folder| folder == expected);
            }
        }
        found
    });
    pty.with_metadata(|state| {
        let (folder, host) = state.reported_folder().unwrap();
        assert!(host.is_none());
        assert_eq!(folder.canonicalize().unwrap(), expected);
        assert!(state.folder_reports >= 1);
    });
    pty.write(&b"exit 0\r"[..]);
    let Some(ShutdownOutcome::Exited(Some(status))) = pty.wait_for_shutdown(DEADLINE) else {
        panic!("integrated shell did not exit");
    };
    assert!(status.success());
}

fn update_running_terminals() {
    let settings = RuntimeConfig {
        scrollback: 9,
        cursor: CursorStyle {
            shape: CursorShape::Beam,
            blinking: false,
        },
    };
    let other = RuntimeConfig {
        scrollback: 26,
        cursor: CursorStyle {
            shape: CursorShape::Underline,
            blinking: true,
        },
    };
    let (mut first, _) = spawn(
        &cmd(),
        (79, 8),
        (8, 16),
        settings,
        TerminalPalette::default(),
    )
    .unwrap();
    let (second, _) = spawn(&cmd(), (80, 8), (8, 16), other, TerminalPalette::default()).unwrap();
    for pty in [&first, &second] {
        until("cmd ready for configuration", || {
            grid_contains(pty, "RUNTIME_READY")
        });
        pty.write(&b"for /l %i in (1,1,100) do @echo CONFIG_HISTORY_%i\r"[..]);
        until("cmd finished generating history", || {
            grid_contains(pty, "CONFIG_HISTORY_100")
        });
    }
    assert_eq!(first.term.lock().grid().history_size(), 9);
    assert_eq!(second.term.lock().grid().history_size(), 26);
    assert_eq!(first.term.lock().cursor_style(), settings.cursor);
    assert_eq!(second.term.lock().cursor_style(), other.cursor);
    let changed = RuntimeConfig {
        scrollback: 3,
        ..other
    };
    assert_eq!(first.update_config(changed), ConfigUpdate::Applied);
    assert_eq!(first.update_config(changed), ConfigUpdate::Unchanged);
    assert_eq!(first.term.lock().grid().history_size(), 3);
    assert_eq!(second.term.lock().grid().history_size(), 26);

    first.write(&b"for /l %i in (1,1,1000000) do @echo CONFIG_FLOOD_%i\r"[..]);
    until("cmd streaming output", || {
        grid_contains(&first, "CONFIG_FLOOD_")
    });
    let mut timings = Vec::new();
    for pass in 0..64 {
        let next = RuntimeConfig {
            scrollback: 4 + pass % 2,
            ..changed
        };
        let now = Instant::now();
        assert_eq!(first.update_config(next), ConfigUpdate::Applied);
        timings.push(now.elapsed());
        first.resize((72 + pass % 2, 11), (9, 17));
    }
    timings.sort_unstable();
    eprintln!(
        "64 live updates during output and resize: p50={:?}, p95={:?}",
        timings[31], timings[60]
    );
    let term = first.term.lock();
    assert_eq!((term.columns(), term.screen_lines()), (73, 11));
    assert!(term.grid().history_size() <= 5);
    drop(term);

    let gate = Barrier::new(2);
    thread::scope(|scope| {
        scope.spawn(|| {
            gate.wait();
            assert!(first.stop());
        });
        gate.wait();
        assert!(matches!(
            first.update_config(settings),
            ConfigUpdate::Applied | ConfigUpdate::Stopping
        ));
    });
    assert_eq!(
        first.update_config(RuntimeConfig::default()),
        ConfigUpdate::Stopping
    );
    assert_eq!(
        first.wait_for_shutdown(DEADLINE),
        Some(ShutdownOutcome::Stopped)
    );
    assert_eq!(first.update_config(settings), ConfigUpdate::Stopping);
    assert!(second.stop());
    assert_eq!(
        second.wait_for_shutdown(DEADLINE),
        Some(ShutdownOutcome::Stopped)
    );
}
