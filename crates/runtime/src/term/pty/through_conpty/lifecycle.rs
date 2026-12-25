use std::{
    fs, io,
    io::{Read, Write},
    os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle},
    path::PathBuf,
    process::{Child, Command, Stdio},
    ptr,
    sync::Barrier,
    thread,
};

use windows_sys::Win32::{
    Foundation::{HANDLE, INVALID_HANDLE_VALUE, WAIT_OBJECT_0},
    System::{
        Diagnostics::ToolHelp::{
            CreateToolhelp32Snapshot, TH32CS_SNAPTHREAD, THREADENTRY32, Thread32First, Thread32Next,
        },
        JobObjects::{
            AssignProcessToJobObject, CreateJobObjectW, JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE,
            JOBOBJECT_EXTENDED_LIMIT_INFORMATION, JobObjectExtendedLimitInformation,
            SetInformationJobObject,
        },
        Threading::{
            GetCurrentProcess, GetProcessHandleCount, OpenProcess, PROCESS_SYNCHRONIZE,
            WaitForSingleObject,
        },
    },
};

use super::*;

const CHILD_PROBE: &str = "LOOMTERM_TEST_RUNTIME_LIFECYCLE";
const TEST_NAME: &str = "term::pty::through_conpty::lifecycle::windows_runtime_lifecycle";
const TIMEOUT: Duration = Duration::from_secs(8);

#[test]
fn windows_runtime_lifecycle() {
    isolated(TEST_NAME, run_lifecycle);
}

pub(in crate::term::pty) fn isolated(test: &str, run: fn()) {
    if std::env::var(CHILD_PROBE).as_deref() == Ok(test) {
        io::stdin().read_exact(&mut [0]).unwrap();
        run();
        return;
    }
    let name = test.rsplit("::").next().unwrap();
    let folder = std::env::temp_dir().join(format!("loomterm-{name}-{}", std::process::id()));
    fs::create_dir(&folder).unwrap();
    let mut probe = Probe {
        folder,
        job: Some(kill_on_close_job()),
        child: None,
    };
    let exe = probe.folder.join("runtime-test.exe");
    fs::copy(std::env::current_exe().unwrap(), &exe).unwrap();
    let child = probe.child.insert(
        Command::new(exe)
            .args(["--exact", test, "--nocapture"])
            .env(CHILD_PROBE, test)
            .stdin(Stdio::piped())
            .spawn()
            .unwrap(),
    );
    // The child waits on stdin before it can create any terminals.
    win(unsafe {
        AssignProcessToJobObject(
            probe.job.as_ref().unwrap().as_raw_handle(),
            child.as_raw_handle(),
        )
    });
    child.stdin.take().unwrap().write_all(b"g").unwrap();
    assert_eq!(
        unsafe { WaitForSingleObject(child.as_raw_handle(), 120_000) },
        WAIT_OBJECT_0,
        "lifecycle probe exceeded its deadline"
    );
    let status = child.wait().expect("collect lifecycle probe exit status");
    assert!(status.success(), "lifecycle probe exited with {status}");
}

struct Probe {
    folder: PathBuf,
    job: Option<OwnedHandle>,
    child: Option<Child>,
}

impl Drop for Probe {
    fn drop(&mut self) {
        drop(self.job.take());
        if let Some(child) = &mut self.child {
            let _ = child.kill();
            let _ = child.wait();
        }
        let _ = fs::remove_dir_all(&self.folder);
    }
}

fn kill_on_close_job() -> OwnedHandle {
    let job = owned(unsafe { CreateJobObjectW(ptr::null(), ptr::null()) });
    let mut limits = JOBOBJECT_EXTENDED_LIMIT_INFORMATION::default();
    limits.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
    win(unsafe {
        SetInformationJobObject(
            job.as_raw_handle(),
            JobObjectExtendedLimitInformation,
            ptr::from_ref(&limits).cast(),
            size_of_val(&limits) as u32,
        )
    });
    job
}

fn win(value: i32) {
    assert_ne!(value, 0, "{}", io::Error::last_os_error());
}

fn owned(handle: HANDLE) -> OwnedHandle {
    assert!(
        !handle.is_null() && handle != INVALID_HANDLE_VALUE,
        "{}",
        io::Error::last_os_error()
    );
    // SAFETY: the checked handle was created for the caller.
    unsafe { OwnedHandle::from_raw_handle(handle) }
}

pub(super) fn process_handle(pid: u32) -> OwnedHandle {
    owned(unsafe { OpenProcess(PROCESS_SYNCHRONIZE, 0, pid) })
}

fn process_handle_if_alive(pid: u32) -> Option<OwnedHandle> {
    let handle = unsafe { OpenProcess(PROCESS_SYNCHRONIZE, 0, pid) };
    if handle.is_null() {
        assert_eq!(
            io::Error::last_os_error().raw_os_error(),
            Some(windows_sys::Win32::Foundation::ERROR_INVALID_PARAMETER as i32)
        );
        return None;
    }
    Some(owned(handle))
}

#[track_caller]
pub(super) fn assert_exited(handle: &OwnedHandle) {
    assert_eq!(
        unsafe { WaitForSingleObject(handle.as_raw_handle(), 0) },
        WAIT_OBJECT_0
    );
}

#[track_caller]
fn assert_server_exited(handle: &OwnedHandle) {
    // EOF precedes the console host's final process teardown.
    assert_eq!(
        unsafe { WaitForSingleObject(handle.as_raw_handle(), TIMEOUT.as_millis() as u32) },
        WAIT_OBJECT_0,
        "OpenConsole did not exit"
    );
}

fn latest_console() -> Option<OwnedHandle> {
    let processes = crate::term::procs::processes().unwrap();
    let mut servers = processes.into_iter().filter(|(_, parent, name)| {
        *parent == std::process::id() && name.eq_ignore_ascii_case("openconsole.exe")
    });
    let (pid, ..) = servers.next()?;
    assert!(
        servers.next().is_none(),
        "a previous OpenConsole is still present"
    );
    process_handle_if_alive(pid)
}

pub(super) fn cmd() -> Launch {
    let system = PathBuf::from(std::env::var_os("SystemRoot").unwrap()).join("System32");
    Launch {
        program: Some((
            system.join("cmd.exe").to_string_lossy().into_owned(),
            ["/d", "/q", "/k", "echo RUNTIME_READY"]
                .map(String::from)
                .into(),
        )),
        cwd: std::env::temp_dir(),
        env: Vec::new(),
        reports: false,
        quote: Quote::Cmd,
    }
}

fn start(launch: &Launch) -> (Pty, Events, OwnedHandle, OwnedHandle) {
    let (pty, events) = spawn(
        launch,
        (80, 24),
        (8, 16),
        RuntimeConfig::default(),
        crate::term::TerminalPalette::default(),
    )
    .unwrap();
    let child = process_handle(pty.pid);
    let server = latest_console().expect("one OpenConsole belongs to this test process");
    (pty, events, child, server)
}

pub(super) fn until(what: &str, mut condition: impl FnMut() -> bool) {
    let deadline = Instant::now() + TIMEOUT;
    while !condition() {
        assert!(Instant::now() < deadline, "timed out waiting for {what}");
        thread::sleep(Duration::from_millis(5));
    }
}

pub(super) fn grid_contains(pty: &Pty, marker: &str) -> bool {
    pty.term
        .lock()
        .grid()
        .display_iter()
        .map(|cell| cell.c)
        .collect::<String>()
        .contains(marker)
}

fn counts() -> (u32, usize) {
    let mut handles = 0;
    win(unsafe { GetProcessHandleCount(GetCurrentProcess(), &mut handles) });
    let snapshot = owned(unsafe { CreateToolhelp32Snapshot(TH32CS_SNAPTHREAD, 0) });
    let mut entry = THREADENTRY32 {
        dwSize: size_of::<THREADENTRY32>() as u32,
        ..Default::default()
    };
    let mut present = unsafe { Thread32First(snapshot.as_raw_handle(), &mut entry) };
    let mut threads = 0;
    while present != 0 {
        threads += usize::from(entry.th32OwnerProcessID == std::process::id());
        entry.dwSize = size_of::<THREADENTRY32>() as u32;
        present = unsafe { Thread32Next(snapshot.as_raw_handle(), &mut entry) };
    }
    (handles, threads)
}

fn early_stops(launch: &Launch, during_initialization: bool, runs: usize) {
    let before = counts();
    let batch = Instant::now();
    let mut timings = Vec::new();
    for lap in 1..=runs {
        let started = Instant::now();
        let (pty, events) = spawn(
            launch,
            (80, 24),
            (8, 16),
            RuntimeConfig::default(),
            crate::term::TerminalPalette::default(),
        )
        .expect("start early-stop probe");
        let launched = started.elapsed();
        let initializing = during_initialization.then(|| {
            until("shell blocked in initialization", || {
                grid_contains(&pty, "RUNTIME_INITIALIZING")
            });
            assert!(!grid_contains(&pty, "RUNTIME_READY"));
            (
                process_handle(pty.pid),
                latest_console().expect("the initializing shell's console"),
            )
        });
        let requested = started.elapsed();
        assert!(pty.stop());
        let (child, server) = initializing.map_or_else(
            || (process_handle_if_alive(pty.pid), latest_console()),
            |(child, server)| (Some(child), Some(server)),
        );
        drop(events);
        assert_eq!(
            pty.wait_for_shutdown(TIMEOUT),
            Some(ShutdownOutcome::Stopped),
            "early stop {lap}/{runs}, initialization={during_initialization}, child PID {}",
            pty.pid
        );
        let joined = started.elapsed();
        if let Some(child) = child {
            assert_exited(&child);
        }
        if let Some(server) = server {
            assert_server_exited(&server);
        }
        timings.push((
            launched,
            requested - launched,
            joined - requested,
            started.elapsed() - joined,
        ));
    }
    let after = counts();
    let mut stops: Vec<_> = timings
        .iter()
        .map(|&(_, _, joined, exited)| joined + exited)
        .collect();
    stops.sort_unstable();
    let p50 = stops[runs.div_ceil(2) - 1];
    let p95 = stops[(runs * 95).div_ceil(100) - 1];
    let max = stops[runs - 1];
    eprintln!(
        "Early stop initialization={during_initialization} runs={runs} total={:?} stop p50/p95/max={p50:?}/{p95:?}/{max:?} resource counts {before:?} -> {after:?}; per-run (launch, until stop, until join, until process exit) {timings:?}",
        batch.elapsed()
    );
    // Leave room for contended runners while detecting OpenConsole's recurring 3 s wait.
    assert!(p50 < Duration::from_secs(2), "slow ConPTY stop: {stops:?}");
    assert!(after.0 <= before.0 + 2 && after.1 <= before.1 + 2);
}

fn run_lifecycle() {
    use alacritty_terminal::grid::Dimensions;

    env_logger::Builder::from_env(
        env_logger::Env::default().default_filter_or("warn,alacritty_terminal::tty::windows=trace"),
    )
    .init();
    let launch = cmd();
    let mut initializing = launch.clone();
    initializing.program.as_mut().unwrap().1[3] =
        "echo RUNTIME_INITIALIZING & set /p LOOMTERM_TEST_GATE= & echo RUNTIME_READY".into();
    {
        eprintln!("Runtime lifecycle: natural exit");
        let (pty, mut events, child, server) = start(&launch);
        assert_eq!(pty.wait_for_shutdown(Duration::ZERO), None);
        until("shell ready", || grid_contains(&pty, "RUNTIME_READY"));
        pty.write(&b"echo RUNTIME_FINAL & exit /b 17\r"[..]);
        let outcome = pty.wait_for_shutdown(TIMEOUT).expect("natural exit");
        let ShutdownOutcome::Exited(Some(status)) = outcome else {
            panic!("{outcome:?}")
        };
        assert_eq!(status.code(), Some(17));
        assert!(grid_contains(&pty, "RUNTIME_FINAL"));
        assert!(!pty.stop());
        let mut exits = Vec::new();
        while let Ok(event) = events.try_recv() {
            if let PtyEvent::Closed(outcome) = event {
                exits.push(outcome);
            }
        }
        assert_eq!(exits, [ShutdownOutcome::Exited(Some(status))]);
        assert_exited(&child);
        assert_server_exited(&server);
    }
    for runs in [4, 12] {
        early_stops(&launch, false, runs);
        early_stops(&initializing, true, runs);
    }
    {
        eprintln!("Runtime lifecycle: attached child and dropped receiver");
        let (mut pty, events, child, server) = start(&launch);
        drop(events);
        until("idle shell", || grid_contains(&pty, "RUNTIME_READY"));
        pty.write(&b"cmd /d /q /k echo CHILD_READY\r"[..]);
        until("attached child ready", || {
            grid_contains(&pty, "CHILD_READY")
        });
        let mut descendant = None;
        until("attached cmd child", || {
            descendant = crate::term::procs::processes()
                .unwrap()
                .into_iter()
                .find_map(|(pid, parent, name)| {
                    (parent == pty.pid && name.eq_ignore_ascii_case("cmd.exe"))
                        .then(|| process_handle(pid))
                });
            descendant.is_some()
        });
        assert!(pty.stop());
        assert!(!pty.stop());
        pty.resize((99, 30), (8, 16));
        pty.write(&b"echo THIS_MUST_NOT_REACH_THE_GRID\r"[..]);
        assert_eq!(
            pty.wait_for_shutdown(TIMEOUT),
            Some(ShutdownOutcome::Stopped)
        );
        assert_eq!(
            pty.wait_for_shutdown(Duration::ZERO),
            Some(ShutdownOutcome::Stopped)
        );
        assert_eq!(pty.term.lock().columns(), 80);
        assert!(!grid_contains(&pty, "THIS_MUST_NOT_REACH_THE_GRID"));
        assert_exited(&child);
        assert_eq!(
            unsafe {
                WaitForSingleObject(
                    descendant.unwrap().as_raw_handle(),
                    TIMEOUT.as_millis() as u32,
                )
            },
            WAIT_OBJECT_0,
            "attached child did not exit"
        );
        assert_server_exited(&server);
    }
    {
        eprintln!("Runtime lifecycle: sustained output");
        let (pty, events, child, server) = start(&launch);
        drop(events);
        until("shell ready for flood", || {
            grid_contains(&pty, "RUNTIME_READY")
        });
        let line = format!(
            "for /l %i in (1,1,1000000) do @echo RUNTIME_FLOOD{}\r",
            "X".repeat(512)
        );
        pty.write(line.into_bytes());
        until("real console output", || {
            grid_contains(&pty, "RUNTIME_FLOOD")
        });
        thread::sleep(Duration::from_millis(200));
        assert!(pty.stop());
        assert_eq!(
            pty.wait_for_shutdown(TIMEOUT),
            Some(ShutdownOutcome::Stopped)
        );
        assert_exited(&child);
        assert_server_exited(&server);
    }
    eprintln!("Runtime lifecycle: stop/exit race");
    for _ in 0..5 {
        let (pty, events, child, server) = start(&launch);
        drop(events);
        until("shell ready for exit race", || {
            grid_contains(&pty, "RUNTIME_READY")
        });
        let gate = Barrier::new(2);
        thread::scope(|scope| {
            scope.spawn(|| {
                gate.wait();
                pty.stop();
            });
            pty.write(&b"exit /b 23\r"[..]);
            gate.wait();
        });
        match pty.wait_for_shutdown(TIMEOUT) {
            Some(ShutdownOutcome::Exited(Some(status))) => assert_eq!(status.code(), Some(23)),
            Some(ShutdownOutcome::Stopped) => {}
            other => panic!("unexpected exit race outcome: {other:?}"),
        }
        assert_exited(&child);
        assert_server_exited(&server);
    }
    let mut bad = launch.clone();
    bad.program.as_mut().unwrap().0.push_str(".missing");
    let before = counts();
    eprintln!("Runtime lifecycle: failed starts");
    for _ in 0..5 {
        assert!(
            spawn(
                &bad,
                (80, 24),
                (8, 16),
                RuntimeConfig::default(),
                crate::term::TerminalPalette::default()
            )
            .is_err()
        );
    }
    assert!(counts().0 <= before.0 + 2, "failed starts retained handles");
    eprintln!("Runtime lifecycle: stop during startup");
    {
        let (pty, events, child, server) = start(&launch);
        drop(events);
        assert!(pty.stop());
        assert_eq!(
            pty.wait_for_shutdown(TIMEOUT),
            Some(ShutdownOutcome::Stopped)
        );
        assert_exited(&child);
        assert_server_exited(&server);
    }
    let mut start_us = Vec::new();
    let mut stop_us = Vec::new();
    let mut samples = vec![counts()];
    eprintln!("Runtime lifecycle: 50 starts and stops");
    for lap in 1..=50 {
        let started = Instant::now();
        let (pty, events) = spawn(
            &launch,
            (80, 24),
            (8, 16),
            RuntimeConfig::default(),
            crate::term::TerminalPalette::default(),
        )
        .unwrap();
        start_us.push(started.elapsed().as_micros());
        let child = process_handle(pty.pid);
        drop(events);
        until("shell ready before repeated stop", || {
            grid_contains(&pty, "RUNTIME_READY")
        });
        let stopped = Instant::now();
        assert!(pty.stop());
        assert_eq!(
            pty.wait_for_shutdown(TIMEOUT),
            Some(ShutdownOutcome::Stopped)
        );
        stop_us.push(stopped.elapsed().as_micros());
        assert_exited(&child);
        drop((pty, child));
        if lap % 10 == 0 {
            samples.push(counts());
            eprintln!("Runtime lifecycle: completed {lap} stops");
        }
    }
    start_us.sort_unstable();
    stop_us.sort_unstable();
    eprintln!(
        "50 runs: startup p50/p95={} / {} us; stop p50/p95={} / {} us; (handles, threads) {samples:?}",
        start_us[24], start_us[47], stop_us[24], stop_us[47]
    );
    let (handles, threads) = samples[0];
    assert!(
        samples
            .iter()
            .all(|&(h, t)| h <= handles + 2 && t <= threads + 2),
        "{samples:?}"
    );
}
