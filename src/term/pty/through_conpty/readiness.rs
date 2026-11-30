use std::{
    fs,
    path::{Path, PathBuf},
};

use alacritty_terminal::{
    grid::Dimensions,
    index::{Column, Line},
    vte::ansi::Rgb,
};

use super::{
    console_probe::Console,
    lifecycle::{assert_exited, grid_contains, isolated, process_handle, until},
    *,
};
use crate::term::{Shell, State, drop, shell};

const ROLE: &str = "LOOMTERM_READINESS_ROLE";
const PRIMARY: &str = "primary";
const SECONDARY: &str = "secondary";
const PROBE_EXIT: i32 = 19;
const SHELL_EXIT: i32 = 31;
const DEADLINE: Duration = Duration::from_secs(12);

#[test]
fn windows_headless_runtime_combines_shell_protocol_history_and_shutdown() {
    isolated(
        "term::pty::through_conpty::readiness::windows_headless_runtime_combines_shell_protocol_history_and_shutdown",
        check_runtime,
    );
}

fn check_runtime() {
    crate::testlog::init();
    let root = std::env::current_exe().unwrap().with_file_name("readiness");
    let cwd = root.join("Headless \u{914d}\u{7f6e}'s project");
    let other_cwd = root.join(SECONDARY);
    for (folder, role) in [(&cwd, PRIMARY), (&other_cwd, SECONDARY)] {
        fs::create_dir_all(folder).unwrap();
        fs::write(folder.join("cwd marker.txt"), role).unwrap();
    }

    let (launch, command) = integrated_shell(&cwd, &root.join("integration"));
    let mut palette = TerminalPalette {
        foreground: Rgb { r: 1, g: 2, b: 3 },
        ..TerminalPalette::default()
    };
    let mut config = RuntimeConfig {
        scrollback: 240,
        ..RuntimeConfig::default()
    };
    let (mut pty, events) = spawn(&launch, (76, 18), (7, 14), config, palette).unwrap();
    let process = process_handle(pty.pid);

    until(
        "the integrated PowerShell prompt without an event reader",
        || pty.with_metadata(|m| m.folder_reports > 0 && matches!(m.shell, Shell::Reading(_))),
    );
    let folder = pty.with_metadata(|m| {
        let (folder, host) = m.reported_folder().unwrap();
        assert!(host.is_none());
        folder.to_path_buf()
    });
    assert_eq!(folder.canonicalize().unwrap(), cwd.canonicalize().unwrap());
    drop(events);

    let launch = probe(&other_cwd, SECONDARY);
    let (other, _) = spawn(
        &launch,
        (82, 19),
        (8, 16),
        RuntimeConfig {
            scrollback: 48,
            ..RuntimeConfig::default()
        },
        TerminalPalette {
            foreground: Rgb { r: 4, g: 5, b: 6 },
            ..TerminalPalette::default()
        },
    )
    .unwrap();
    let other_process = process_handle(other.pid);

    pty.write(command.into_bytes());
    until(
        "the primary command's launch checks and initial replies",
        || grid_contains(&pty, "READINESS_INITIAL"),
    );
    pty.with_metadata(|m| {
        assert_eq!(&*m.title, PRIMARY);
        assert_eq!(m.shell, Shell::Busy);
        assert!(m.started_at.is_some());
        assert_eq!(
            m.records.shown().map(|(id, r)| (id, r.state)),
            Some((PRIMARY, State::Working))
        );
    });

    pty.resize((88, 20), (9, 18));
    pty.write(&b"g"[..]);
    until("the resized dimensions and color override replies", || {
        grid_contains(&pty, "READINESS_RESIZED")
    });
    pty.resize((88, 20), (11, 19));
    config.scrollback = 180;
    assert_eq!(pty.update_config(config), ConfigUpdate::Applied);
    palette.foreground = Rgb { r: 7, g: 8, b: 9 };
    assert_eq!(pty.update_palette(palette), ConfigUpdate::Applied);
    pty.write(&b"g"[..]);

    until(
        "the other runtime's distinct dimensions, palette and output",
        || grid_contains(&other, "READINESS_OTHER"),
    );
    assert_eq!(other.term.lock().grid().history_size(), 48);
    other.with_metadata(|m| {
        assert_eq!(&*m.title, SECONDARY);
        assert_eq!(m.folder_reports, 0);
        assert_eq!(
            m.records.shown().map(|(id, r)| (id, r.state)),
            Some((SECONDARY, State::Working))
        );
    });
    assert!(other.stop());
    assert_eq!(
        other.wait_for_shutdown(DEADLINE),
        Some(ShutdownOutcome::Stopped)
    );
    assert_exited(&other_process);

    until("history output and interleaved replies", || {
        grid_contains(&pty, "READINESS_HISTORY")
    });
    let line = Line(-100);
    until("packed headless history with the receiver released", || {
        pty.term.lock().grid().history_row_is_compact(line)
    });
    let row = {
        let term = pty.term.lock();
        assert_eq!((term.columns(), term.screen_lines()), (88, 20));
        assert_eq!(term.grid().history_size(), 180);
        let row = term.grid()[line].clone();
        assert_eq!(row[Column(8)].c, '\u{4e2d}');
        assert_eq!(row[Column(10)].c, '\u{1f642}');
        assert_eq!(row[Column(12)].zerowidth().unwrap(), ['\u{301}']);
        assert!(!term.grid().history_row_is_compact(line));
        row
    };
    until("repacking the accessed history row", || {
        pty.term.lock().grid().history_row_is_compact(line)
    });
    assert_eq!(pty.term.lock().grid()[line], row);

    pty.write(&b"g"[..]);
    until(
        "the integrated shell records its native command exit",
        || {
            pty.with_metadata(|m| m.ended.is_some() && matches!(m.shell, Shell::Reading(_)))
                && grid_contains(&pty, "READINESS_FINAL")
        },
    );
    pty.with_metadata(|m| {
        assert_eq!(m.ended, Some(PROBE_EXIT));
        assert!(m.command_duration.is_some());
        assert_eq!(
            m.records.shown().map(|(id, r)| (id, r.state)),
            Some((PRIMARY, State::Done))
        );
    });

    pty.write(format!("exit {SHELL_EXIT}\r").into_bytes());
    let outcome = pty.wait_for_shutdown(DEADLINE);
    assert!(
        matches!(outcome, Some(ShutdownOutcome::Exited(Some(status))) if status.code() == Some(SHELL_EXIT)),
        "{outcome:?}"
    );
    assert_exited(&process);
    assert_eq!(pty.update_config(config), ConfigUpdate::Stopping);
    assert_eq!(pty.update_palette(palette), ConfigUpdate::Stopping);
    pty.with_metadata(|m| {
        assert_eq!(
            m.records.shown().map(|(id, r)| (id, r.state)),
            Some((PRIMARY, State::Done))
        );
        assert!(m.reported_folder().is_some());
    });
}

fn integrated_shell(cwd: &Path, scripts: &Path) -> (Launch, String) {
    let powershell = std::env::var_os("LOOMTERM_TEST_POWERSHELL")
        .map(PathBuf::from)
        .unwrap_or_else(|| {
            PathBuf::from(std::env::var_os("SystemRoot").unwrap())
                .join(r"System32\WindowsPowerShell\v1.0\powershell.exe")
        });
    shell::install(scripts).unwrap();
    let mut launch = shell::launch(
        powershell.to_str().unwrap(),
        &[],
        cwd.to_path_buf(),
        scripts,
    )
    .expect("real PowerShell integration");
    assert!(launch.reports);
    let (_, args) = launch.program.as_mut().unwrap();
    args.insert(0, "-NoProfile".into());
    let init = args.last_mut().unwrap();
    init.insert_str(0, "Import-Module PSReadLine -ErrorAction Stop; Set-PSReadLineOption -HistorySaveStyle SaveNothing; ");
    let native = probe(cwd, PRIMARY);
    let (exe, args) = native.program.unwrap();
    launch.env.extend(native.env);
    let exe = drop::typed(&[exe.into()], Quote::PowerShell).unwrap();
    let command = format!("& {exe}{}\r", args.join(" "));
    (launch, command)
}

fn probe(cwd: &Path, role: &str) -> Launch {
    let mut launch = console_probe::launch("readiness", cwd, Some(role));
    launch.env.push((ROLE.into(), role.into()));
    launch
}

pub(super) fn child(console: &mut Console) -> i32 {
    let role = std::env::var(ROLE).unwrap();
    assert_eq!(std::env::args().next_back().unwrap(), role);
    assert_eq!(fs::read_to_string("cwd marker.txt").unwrap(), role);
    assert_eq!(std::env::var("TERM").unwrap(), "xterm-256color");
    console.title(&role);
    console.send(&format!(
        "\x1b]7501;state=working:id={role}\x07\x1b[c\x1b[18t\x1b]10;?\x07"
    ));
    assert_eq!(console.read_until(b"c"), "\x1b[?6c");
    if role == SECONDARY {
        assert_eq!(console.read_until(b"t"), "\x1b[8;19;82t");
        assert_eq!(
            console.read_until(b"\x07"),
            "\x1b]10;rgb:0404/0505/0606\x07"
        );
        write_history(console);
        console.send("READINESS_OTHER\r\n");
        console.next();
        return 0;
    }

    assert_eq!(console.read_until(b"t"), "\x1b[8;18;76t");
    assert_eq!(
        console.read_until(b"\x07"),
        "\x1b]10;rgb:0101/0202/0303\x07"
    );
    console.send("READINESS_INITIAL\r\n");
    console.next();
    console.send(
        "\x1b[18t\x1b[16t\x1b]4;1;#123456\x07\x1b]4;1;?\x07\x1b]10;#234567\x07\x1b]10;?;?;?\x07",
    );
    for (end, expected) in [
        (b't', "\x1b[8;20;88t"),
        (b't', "\x1b[6;18;9t"),
        (7, "\x1b]4;1;rgb:1212/3434/5656\x07"),
        (7, "\x1b]10;rgb:2323/4545/6767\x07"),
        (7, "\x1b]11;rgb:0000/0000/0000\x07"),
        (7, "\x1b]12;rgb:ffff/ffff/ffff\x07"),
    ] {
        assert_eq!(console.read_until(&[end]), expected);
    }
    console.send("READINESS_RESIZED\r\n");
    console.next();
    console.send("\x1b[16t\x1b]10;?\x07\x1b]110\x07\x1b]10;?\x07");
    assert_eq!(console.read_until(b"t"), "\x1b[6;19;11t");
    assert_eq!(
        console.read_until(b"\x07"),
        "\x1b]10;rgb:2323/4545/6767\x07"
    );
    assert_eq!(
        console.read_until(b"\x07"),
        "\x1b]10;rgb:0707/0808/0909\x07"
    );
    write_history(console);
    console.send("READINESS_HISTORY\r\n");
    console.next();
    console.send("\x1b]7501;state=done:id=primary\x07\x1b]7501;?\x07\x1b[c");
    assert_eq!(
        console.read_until(b"\x1b\\"),
        "\x1b]7501;?:states=idle,working,done,blocked,error:kinds=permission,question,auth\x1b\\"
    );
    assert_eq!(console.read_until(b"c"), "\x1b[?6c");
    console.send("READINESS_FINAL\r\n");
    PROBE_EXIT
}

fn write_history(console: &mut Console) {
    use std::fmt::Write;

    for batch in 0..4 {
        let mut output = String::new();
        for row in batch * 96..(batch + 1) * 96 {
            write!(
                output,
                "\x1b[31mrow {row:03} \u{4e2d}\u{1f642}e\u{301}\x1b[0m\r\n"
            )
            .unwrap();
        }
        console.send(&output);
        console.send("\x1b[c");
        assert_eq!(console.read_until(b"c"), "\x1b[?6c");
    }
}
