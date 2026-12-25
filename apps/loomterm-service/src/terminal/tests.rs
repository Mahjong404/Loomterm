use super::*;
use std::{thread, time::Instant};

const TIMEOUT: Duration = Duration::from_secs(20);

fn spawn(args: &[&str]) -> Terminal {
    #[cfg(windows)]
    pty::beside_test().unwrap();
    Terminal::spawn(
        &args.iter().map(|s| s.to_string()).collect::<Vec<_>>(),
        &std::env::temp_dir(),
    )
    .unwrap()
}

fn wait(t: &mut Terminal) -> Option<i32> {
    let deadline = Instant::now() + TIMEOUT;
    loop {
        if let Some(status) = t.poll() {
            return status;
        }
        assert!(Instant::now() < deadline, "PTY did not join");
        thread::sleep(Duration::from_millis(5));
    }
}

fn expect(t: &mut Terminal, text: &str) {
    let deadline = Instant::now() + TIMEOUT;
    while !t.tail().contains(text) {
        assert!(
            Instant::now() < deadline,
            "missing {text} in {:?}",
            t.tail()
        );
        thread::sleep(Duration::from_millis(5));
    }
}

fn shell() -> Terminal {
    #[cfg(windows)]
    let args = ["cmd.exe", "/d", "/q", "/k", "echo R1_READY"];
    #[cfg(unix)]
    let args = [
        "/bin/sh",
        "-c",
        "stty -echo; echo R1_READY; exec /bin/sh -s",
    ];
    let mut t = spawn(&args);
    expect(&mut t, "R1_READY");
    t
}

#[test]
fn command_failure_does_not_stop_the_shell() {
    let mut t = shell();
    let oversized = "x".repeat(INPUT_BYTES);
    assert_eq!(t.send(&oversized, true).unwrap_err().code, ErrorCode::Busy);
    #[cfg(windows)]
    let commands = ["cmd.exe /d /c exit 7", "echo RET_%errorlevel%"];
    #[cfg(unix)]
    let commands = ["/bin/sh -c 'exit 7'", "echo RET_$?"];
    t.send(commands[0], true).unwrap();
    t.send(commands[1], false).unwrap();
    t.send("", true).unwrap();
    expect(&mut t, "RET_7");
    assert!(t.poll().is_none());
    t.send("exit 13", true).unwrap();
    assert_eq!(wait(&mut t), Some(13));
    assert!(t.tail().contains("RET_7"));
    assert!(t.send("ignored", true).is_err());
}

#[test]
fn explicit_stop_releases_the_worker_without_claiming_exit_success() {
    let mut t = shell();
    t.stop();
    t.stop();
    assert_eq!(wait(&mut t), None);
    assert_eq!(t.poll(), Some(None));
}

#[test]
fn immediate_exit_preserves_final_output_and_status() {
    #[cfg(windows)]
    let mut t = spawn(&["cmd.exe", "/d", "/c", "echo SHORT_EXIT&exit 17"]);
    #[cfg(unix)]
    let mut t = spawn(&["/bin/sh", "-c", "echo SHORT_EXIT; exit 17"]);
    assert_eq!(wait(&mut t), Some(17));
    assert!(t.tail().contains("SHORT_EXIT"));
}

#[test]
fn long_history_preserves_the_tail_with_a_byte_limit() {
    #[cfg(windows)]
    let mut t = spawn(&[
        "powershell.exe",
        "-NoProfile",
        "-NonInteractive",
        "-Command",
        "1..450 | ForEach-Object { [Console]::WriteLine('x' * 92) }; [Console]::WriteLine('R1_FINAL')",
    ]);
    #[cfg(unix)]
    let mut t = spawn(&[
        "/bin/sh",
        "-c",
        r#"i=0; while [ "$i" -lt 450 ]; do printf '%092d\n' "$i"; i=$((i+1)); done; echo R1_FINAL"#,
    ]);
    assert_eq!(wait(&mut t), Some(0));
    let tail = t.tail();
    assert!(
        tail.ends_with("R1_FINAL"),
        "last bytes {:?}",
        &tail[tail.len().saturating_sub(30)..]
    );
    assert_eq!(tail.len(), TAIL_BYTES);
}

#[test]
fn tail_budget_even_for_a_single_cell_with_very_many_combining_marks() {
    use alacritty_terminal::{
        grid::Grid,
        index::{Column, Line},
        term::cell::Cell,
    };
    let mut grid = Grid::<Cell>::new(2, 10, 0);
    let cell = &mut grid[Line(0)][Column(0)];
    cell.c = 'e';
    for _ in 0..TAIL_BYTES {
        cell.push_zerowidth('\u{301}')
    }
    grid[Line(0)][Column(1)].c = '文';
    let mut bytes = Vec::with_capacity(TAIL_BYTES);
    read_backwards(&grid, &mut bytes);
    assert_eq!(bytes.len(), TAIL_BYTES - 1);
    bytes.reverse();
    let tail = String::from_utf8(bytes).unwrap();
    assert!(tail.ends_with("\u{301}文"));
}
