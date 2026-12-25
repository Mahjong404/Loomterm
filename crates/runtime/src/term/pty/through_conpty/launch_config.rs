use std::{fs, path::PathBuf, sync::Barrier, thread};

use alacritty_terminal::{
    grid::Dimensions,
    vte::ansi::{CursorShape, CursorStyle},
};

use super::{
    lifecycle::{cmd, grid_contains, isolated, until},
    *,
};
use crate::term::shell::{install, launch};

const DEADLINE: Duration = Duration::from_secs(12);

#[test]
fn explicit_job_binds_the_shell_and_never_falls_back_to_unbound_creation() {
    use std::os::windows::io::{AsHandle, AsRawHandle, FromRawHandle, OwnedHandle};
    use windows_sys::Win32::System::{
        JobObjects::{CreateJobObjectW, IsProcessInJob},
        Threading::{OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION},
    };

    let launch = cmd();
    let start = |job| {
        spawn_in_job(
            &launch,
            (80, 24),
            (8, 16),
            RuntimeConfig::default(),
            TerminalPalette::default(),
            job,
        )
    };
    // SAFETY: create a fresh unnamed Job with a single owned handle.
    let raw = unsafe { CreateJobObjectW(std::ptr::null(), std::ptr::null()) };
    assert!(!raw.is_null());
    let job = unsafe { OwnedHandle::from_raw_handle(raw) };
    let (pty, _events) = start(job.as_handle()).unwrap();
    // SAFETY: the command stays active until the test requests exit.
    let process = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pty.pid) };
    assert!(!process.is_null());
    let process = unsafe { OwnedHandle::from_raw_handle(process) };
    let mut member = 0;
    // SAFETY: both handles remain live and the membership slot is writable.
    assert_ne!(
        unsafe { IsProcessInJob(process.as_raw_handle(), job.as_raw_handle(), &mut member) },
        0
    );
    assert_ne!(member, 0);
    until("bound Shell", || grid_contains(&pty, "RUNTIME_READY"));
    pty.user_input(b"exit 9\r".to_vec());
    let Some(ShutdownOutcome::Exited(Some(status))) = pty.wait_for_shutdown(DEADLINE) else {
        panic!("bound Shell did not exit");
    };
    assert_eq!(status.code(), Some(9));
    // A process handle is not a Job. Creation must report the kernel error.
    assert!(start(process.as_handle()).is_err());
}

#[test]
fn windows_headless_launch_and_config() {
    isolated(
        "term::pty::through_conpty::launch_config::windows_headless_launch_and_config",
        || {
            let data = std::env::current_exe()
                .unwrap()
                .with_file_name("Runtime 配置's data");
            fs::create_dir(&data).unwrap();
            let powershell = std::env::var_os("LOOMTERM_TEST_POWERSHELL")
                .map(PathBuf::from)
                .unwrap_or_else(|| {
                    PathBuf::from(std::env::var_os("SystemRoot").unwrap())
                        .join(r"System32\WindowsPowerShell\v1.0\powershell.exe")
                });
            explicit_program(&data);
            integrated_shell(&powershell, &data);
            update_running_terminals();
        },
    );
}

fn explicit_program(data: &std::path::Path) {
    fs::write(data.join("cwd marker.txt"), "isolated runtime cwd").unwrap();
    let argument = "Unicode 配置 with spaces\\";
    let mut launch = console_probe::launch("launch", data, Some(argument));
    launch.env.extend([
        ("LOOMTERM_ARG".into(), argument.into()),
        ("LOOMTERM_TEST_VALUE".into(), "old".into()),
        ("loomterm_test_value".into(), "effective".into()),
    ]);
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
    eprintln!("ConPTY shell integration: {}", powershell.display());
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
