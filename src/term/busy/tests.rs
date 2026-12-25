use std::{
    thread,
    time::{Duration, Instant},
};

use super::running;
use crate::term::{Launch, Pty, Quote, RuntimeConfig, spawn};

#[test]
fn a_reused_parent_id_does_not_hide_the_shells_child() {
    let processes = vec![
        (8, 4, "protected.exe".into()),
        (9, 4, "earlier.exe".into()),
        (10, 4, "current.exe".into()),
        (11, 3, "unrelated.exe".into()),
    ];
    let started = |pid| match pid {
        9 => Some(99),
        10 | 11 => Some(101),
        _ => None,
    };
    assert_eq!(
        super::first_child(processes, 4, 100, started).as_deref(),
        Some("current.exe")
    );
}

fn launched(program: &str, args: &[&str]) -> Pty {
    #[cfg(windows)]
    loomterm_runtime::term::pty::beside_test().expect("stage ConPTY beside the test executable");
    let launch = Launch {
        program: Some((
            program.into(),
            args.iter().map(|arg| arg.to_string()).collect(),
        )),
        cwd: std::env::temp_dir(),
        env: Vec::new(),
        reports: false,
        quote: if cfg!(windows) {
            Quote::Cmd
        } else {
            Quote::Posix
        },
    };
    let (pty, _events) = spawn(
        &launch,
        (80, 24),
        (8, 16),
        RuntimeConfig::default(),
        crate::term::TerminalPalette::default(),
    )
    .expect("the shell starts");
    pty
}

/// What the terminal runs within 10 seconds, once it runs something.
#[cfg(unix)]
fn first_run(pty: &Pty) -> Option<String> {
    let start = Instant::now();
    while start.elapsed() < Duration::from_secs(10) {
        if let Some(name) = running(pty).expect("the foreground reads") {
            return Some(name);
        }
        thread::sleep(Duration::from_millis(50));
    }
    None
}

/// What the terminal runs once it is `want`, within 10 seconds; a job between its fork and exec still bears the shell's name.
fn runs(pty: &Pty, want: &str) -> Option<String> {
    let start = Instant::now();
    let mut seen = None;
    while start.elapsed() < Duration::from_secs(10) {
        seen = running(pty).expect("the foreground reads");
        if seen
            .as_deref()
            .is_some_and(|name| name.eq_ignore_ascii_case(want))
        {
            break;
        }
        thread::sleep(Duration::from_millis(50));
    }
    seen
}

#[test]
fn a_program_the_shell_runs_is_running() {
    #[cfg(unix)]
    let (pty, want) = (launched("/bin/sh", &["-c", "set -m; sleep 20; :"]), "sleep");
    #[cfg(windows)]
    let (pty, want) = (
        launched("cmd.exe", &["/c", "ping -n 20 127.0.0.1 >nul"]),
        "PING.EXE",
    );
    let name = runs(&pty, want).expect("the program runs");
    assert!(name.eq_ignore_ascii_case(want), "{name}");
}

#[test]
fn a_program_the_terminal_runs_itself_is_running() {
    #[cfg(unix)]
    let (pty, want) = (launched("/bin/sleep", &["20"]), "sleep");
    #[cfg(windows)]
    let (pty, want) = (launched("PING.EXE", &["-n", "20", "127.0.0.1"]), "PING.EXE");
    let name = runs(&pty, want).expect("the program runs");
    assert!(name.eq_ignore_ascii_case(want), "{name}");
}

#[cfg(unix)]
#[test]
fn a_shell_beside_its_job_is_running() {
    let pty = launched("/bin/sh", &["-c", "sleep 20; :"]);
    let name = first_run(&pty).expect("the shell runs its job");
    assert!(super::shell(name.as_ref()), "{name}");
}

#[test]
fn a_shell_waiting_for_a_line_runs_nothing() {
    #[cfg(unix)]
    let pty = launched("/bin/sh", &["-c", "set -m; read line"]);
    #[cfg(windows)]
    let pty = launched("cmd.exe", &["/c", "set /p line="]);
    thread::sleep(Duration::from_secs(1));
    for _ in 0..10 {
        assert_eq!(running(&pty).expect("the foreground reads"), None);
        thread::sleep(Duration::from_millis(50));
    }
}

/// The login shell through macOS's `login`, in an empty `ZDOTDIR` it keeps no history in.
#[cfg(target_os = "macos")]
fn login() -> (Pty, std::path::PathBuf) {
    static MADE: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
    let made = MADE.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let dotdir = std::env::temp_dir().join(format!("ely-login-{}-{made}", std::process::id()));
    std::fs::create_dir(&dotdir).expect("an empty ZDOTDIR");
    let launch = Launch {
        program: None,
        cwd: std::env::temp_dir(),
        env: vec![
            ("ZDOTDIR".into(), dotdir.display().to_string()),
            ("HISTFILE".into(), String::new()),
        ],
        reports: false,
        quote: Quote::Posix,
    };
    let (pty, _events) = spawn(
        &launch,
        (80, 24),
        (8, 16),
        RuntimeConfig::default(),
        crate::term::TerminalPalette::default(),
    )
    .expect("login starts");
    thread::sleep(Duration::from_secs(2));
    (pty, dotdir)
}

#[cfg(target_os = "macos")]
#[test]
fn the_login_shell_at_its_prompt_runs_nothing() {
    let (pty, dotdir) = login();
    for _ in 0..10 {
        assert_eq!(running(&pty).expect("the foreground reads"), None);
        thread::sleep(Duration::from_millis(50));
    }
    std::fs::remove_dir(dotdir).expect("the ZDOTDIR goes");
}

#[cfg(target_os = "macos")]
#[test]
fn a_program_or_a_shell_inside_the_login_shell_runs() {
    let (pty, dotdir) = login();
    pty.write(&b"sleep 20\n"[..]);
    assert_eq!(runs(&pty, "sleep").as_deref(), Some("sleep"), "a program");
    let (inner, dotdir2) = login();
    inner.write(&b"/bin/sh\n"[..]);
    let name = first_run(&inner).expect("a shell inside it runs");
    assert!(super::shell(name.as_ref()), "{name}");
    std::fs::remove_dir(dotdir).expect("the ZDOTDIR goes");
    std::fs::remove_dir(dotdir2).expect("the ZDOTDIR goes");
}
