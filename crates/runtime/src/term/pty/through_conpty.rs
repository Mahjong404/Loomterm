use std::time::{Duration, Instant};

use base64::Engine;
use futures::StreamExt;

use super::*;
use crate::term::{
    Quote,
    mouse::{Format, Tracking},
};

mod colors;
pub(super) mod console_probe;
mod history;
mod launch_config;
pub(super) mod lifecycle;
mod metadata;
mod readiness;

fn start_powershell(script: &str, size: (usize, usize), cell: (u16, u16)) -> (Pty, Events) {
    start_powershell_with_palette(script, size, cell, TerminalPalette::default())
}

fn start_powershell_with_palette(
    script: &str,
    size: (usize, usize),
    cell: (u16, u16),
    palette: TerminalPalette,
) -> (Pty, Events) {
    crate::testlog::init();
    let wide: Vec<u8> = script.encode_utf16().flat_map(u16::to_le_bytes).collect();
    let encoded = base64::engine::general_purpose::STANDARD.encode(wide);
    let launch = Launch {
        program: Some((
            "powershell.exe".into(),
            vec!["-NoProfile".into(), "-EncodedCommand".into(), encoded],
        )),
        cwd: std::env::temp_dir(),
        env: Vec::new(),
        reports: false,
        quote: Quote::PowerShell,
    };
    spawn(&launch, size, cell, RuntimeConfig::default(), palette)
        .expect("powershell starts under the bundled ConPTY")
}

/// A PowerShell script under the bundled ConPTY: pid and events.
fn powershell(script: &str) -> (u32, Vec<PtyEvent>) {
    let (pty, mut events) = start_powershell(script, (80, 24), (8, 16));
    let events = futures::executor::block_on(async {
        let mut seen = Vec::new();
        while let Some(event) = events.next().await {
            if let PtyEvent::Term(Event::Exit) = event {
                break;
            }
            seen.push(event);
        }
        seen
    });
    (pty.pid, events)
}

#[test]
fn modified_newlines_and_escape_reach_windows_as_distinct_console_keys() {
    let (pty, mut events) = start_powershell(
        r#"
        [Console]::Title = 'runtime-ready'
        $keys = foreach ($i in 1..5) {
            $key = [Console]::ReadKey($true)
            "$($key.Key)/$($key.Modifiers)"
        }
        [Console]::Title = 'runtime-' + ($keys -join ',')
        # Keep the console alive until the parent observes the final title.
        [void][Console]::ReadKey($true)
        "#,
        (80, 24),
        (8, 16),
    );
    expect_reply_title(&mut events, "runtime-ready");
    let inputs = [("return", 1), ("j", 4), ("enter", 0), ("esc", 0), ("x", 0)];
    let receipts =
        inputs.map(|(key, modifiers)| pty.submit_key(key, modifiers, Arc::new(|| Ok(()))).unwrap());
    for ((key, _), receipt) in inputs.into_iter().zip(receipts) {
        let outcome = receipt.wait(Duration::from_secs(3));
        assert!(
            matches!(outcome, InputOutcome::Committed { bytes } if bytes > 0),
            "{key}: {outcome:?}"
        );
    }
    expect_reply_title(
        &mut events,
        "runtime-Enter/Shift,J/Control,Enter/0,Escape/0,X/0",
    );
    pty.write(&b"g"[..]);
}

#[test]
fn a_program_s_mouse_mode_reaches_the_tap_through_conpty() {
    let (_, events) = powershell(
        "$e = [char]27; [Console]::Out.Write(\"$e[?1049h$e[?1002h$e[?1006h\"); \
         Start-Sleep -Milliseconds 500",
    );
    let modes: Vec<_> = events
        .iter()
        .filter_map(|event| match event {
            PtyEvent::Mouse(mode) => Some((mode.tracking, mode.format)),
            _ => None,
        })
        .collect();
    assert_eq!(
        modes.last(),
        Some(&(Tracking::Button, Format::Sgr)),
        "{modes:?}"
    );
}

#[test]
fn manual_reset_wakes_a_quiet_conpty() {
    use alacritty_terminal::term::TermMode;
    let (pty, _events) = start_powershell(
        "$e = [char]27; [Console]::Out.Write(\"$e[?1002h$e[?2004h$e[?25l\"); Start-Sleep 12",
        (80, 24),
        (8, 16),
    );
    let wait = |predicate: fn(TermMode) -> bool| {
        let deadline = Instant::now() + Duration::from_secs(8);
        loop {
            if predicate(*pty.term.lock().mode()) {
                return;
            }
            assert!(
                Instant::now() < deadline,
                "terminal modes: {:?}",
                pty.term.lock().mode()
            );
            std::thread::sleep(Duration::from_millis(10));
        }
    };
    wait(|modes| {
        modes.contains(TermMode::MOUSE_DRAG | TermMode::BRACKETED_PASTE)
            && !modes.contains(TermMode::SHOW_CURSOR)
    });
    pty.reset_input_modes().expect("request reset");
    wait(|modes| {
        modes.contains(TermMode::SHOW_CURSOR | TermMode::BRACKETED_PASTE)
            && !modes.contains(TermMode::MOUSE_DRAG)
    });
}

#[test]
fn a_kitty_graphics_command_passes_conpty_to_its_handler() {
    let (pid, _) = powershell(
        "$e = [char]27; [Console]::Out.Write(\"ab${e}_Gi=31,a=q,q=2;AAAA${e}\\cd\"); \
         Start-Sleep -Milliseconds 500",
    );
    let seen = format!("graphics {pid}: 17 bytes at 0, 2: i=31,a=q,q=2;AAAA");
    assert!(crate::testlog::logged(&seen), "{seen}");
}

#[test]
fn protocol_replies_follow_runtime_dimensions_through_conpty() {
    lifecycle::isolated(
        "term::pty::through_conpty::protocol_replies_follow_runtime_dimensions_through_conpty",
        runtime_dimensions,
    );
}

fn runtime_dimensions() {
    let (mut pty, mut events) =
        console_probe::start("dimensions", (77, 21), (7, 14), TerminalPalette::default());
    expect_reply_title(
        &mut events,
        "runtime-0: ^[?6c ^[8;21;77t ^[4;294;539t ^[6;14;7t",
    );
    pty.resize((92, 27), (10, 20));
    pty.write(&b"g"[..]);
    expect_reply_title(
        &mut events,
        "runtime-1: ^[?6c ^[8;27;92t ^[4;540;920t ^[6;20;10t",
    );
    pty.resize((92, 27), (12, 22));
    pty.write(&b"g"[..]);
    expect_reply_title(
        &mut events,
        "runtime-2: ^[?6c ^[8;27;92t ^[4;594;1104t ^[6;22;12t",
    );
    assert!(matches!(
        pty.wait_for_shutdown(Duration::from_secs(12)),
        Some(ShutdownOutcome::Exited(Some(status))) if status.success()
    ));
}

fn expect_reply_title(events: &mut Events, expected: &str) {
    let deadline = Instant::now() + Duration::from_secs(12);
    while Instant::now() < deadline {
        match events.try_recv() {
            Ok(PtyEvent::Title(title)) if title.starts_with("runtime-") => {
                assert_eq!(&*title, expected);
                return;
            }
            Ok(PtyEvent::Term(Event::ChildExit(status))) => {
                assert!(status.success(), "child exited before {expected}: {status}");
            }
            Ok(PtyEvent::Term(Event::Exit)) => panic!("PTY exited before {expected}"),
            Ok(_) => {}
            Err(error) if error.is_empty() => std::thread::sleep(Duration::from_millis(10)),
            Err(error) => panic!("PTY event channel closed before {expected}: {error}"),
        }
    }
    panic!("no reply received before deadline: {expected}");
}

#[test]
fn e_runs_its_program_as_written_and_the_session_ends_with_it() {
    crate::testlog::init();
    for (code, well) in [("0", true), ("3", false)] {
        let args = ["/c".to_string(), format!("exit {code}")];
        let launch = crate::term::shell::command("cmd", &args, std::env::temp_dir()).expect("cmd");
        assert!(!launch.reports, "no integration");
        let (_pty, mut events) = spawn(
            &launch,
            (80, 24),
            (8, 16),
            RuntimeConfig::default(),
            crate::term::TerminalPalette::default(),
        )
        .expect("cmd starts");
        let ended = futures::executor::block_on(async {
            let mut ended = None;
            while let Some(event) = events.next().await {
                match event {
                    PtyEvent::Term(Event::ChildExit(status)) => ended = Some(status.success()),
                    PtyEvent::Term(Event::Exit) => break,
                    _ => {}
                }
            }
            ended
        });
        assert_eq!(ended, Some(well), "exit {code}");
    }
}

#[test]
fn e_finds_a_relative_program_in_the_session_s_folder() {
    crate::testlog::init();
    // A semicolon in the folder must not split it.
    let folder = std::env::temp_dir().join(format!("ely-e;{}", std::process::id()));
    std::fs::create_dir_all(&folder).expect("a folder");
    let cmd = std::path::Path::new(&std::env::var("SystemRoot").expect("Windows"))
        .join(r"System32\cmd.exe");
    std::fs::copy(cmd, folder.join("tool.exe")).expect("a copy");
    let args = ["/c".to_string(), "exit 0".to_string()];
    // A bare name finds the session's folder first, as cmd would.
    for named in [r".\tool.exe", "tool.exe", "tool"] {
        let launch = crate::term::shell::command(named, &args, folder.clone()).expect(named);
        let program = &launch.program.as_ref().expect("a program").0;
        assert!(
            program.starts_with(&*folder.to_string_lossy()),
            "{named}: {program}"
        );
    }
    let launch = crate::term::shell::command("tool", &args, folder.clone()).expect("found");
    let (pty, mut events) = spawn(
        &launch,
        (80, 24),
        (8, 16),
        RuntimeConfig::default(),
        crate::term::TerminalPalette::default(),
    )
    .expect("it starts");
    let ended = futures::executor::block_on(async {
        let mut ended = None;
        while let Some(event) = events.next().await {
            match event {
                PtyEvent::Term(Event::ChildExit(status)) => ended = Some(status.success()),
                PtyEvent::Term(Event::Exit) => break,
                _ => {}
            }
        }
        ended
    });
    assert_eq!(ended, Some(true));
    drop(pty);
}

#[test]
fn e_finds_a_bare_program_on_a_relative_path_entry() {
    crate::testlog::init();
    let folder = std::env::temp_dir().join(format!("ely-e-path-{}", std::process::id()));
    std::fs::create_dir_all(folder.join("bin")).expect("a folder");
    let cmd = std::path::Path::new(&std::env::var("SystemRoot").expect("Windows"))
        .join(r"System32\cmd.exe");
    std::fs::copy(cmd, folder.join(r"bin\relative-tool.exe")).expect("a copy");
    // The session's PATH holds `bin`, read in its folder.
    unsafe {
        std::env::set_var(
            "PATH",
            format!("bin;{}", std::env::var("PATH").expect("PATH")),
        )
    };
    let args = ["/c".to_string(), "exit 0".to_string()];
    let launch =
        crate::term::shell::command("relative-tool", &args, folder.clone()).expect("found");
    let program = &launch.program.as_ref().expect("a program").0;
    assert!(program.ends_with(r"bin\relative-tool.exe"), "{program}");
}
