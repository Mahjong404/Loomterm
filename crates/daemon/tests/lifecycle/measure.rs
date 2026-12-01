use std::{
    fs, io, mem,
    os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle},
    process::{Command, Output},
    thread,
    time::{Duration, Instant},
};

use windows_sys::Win32::{
    Foundation::{FILETIME, WAIT_OBJECT_0},
    System::{
        ProcessStatus::{K32GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS_EX},
        Threading::{
            GetProcessHandleCount, GetProcessTimes, OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION,
            PROCESS_SYNCHRONIZE, WaitForSingleObject,
        },
    },
};

use serde_json::Value;

use super::{Instance, TIMEOUT, hold_shell, response, terminal_id, wait};

const SAMPLES: usize = 7;
const IDLE_SAMPLE: Duration = Duration::from_secs(1);

#[test]
#[ignore = "run explicitly on a Windows release-capable host"]
fn windows_release_daemon_resources() {
    let mut lifecycle = None;
    let mut startup = Vec::new();
    let mut shutdown = Vec::new();
    let mut empty_private_bytes = Vec::new();
    let mut active_private_bytes = Vec::new();
    let mut idle_cpu = Vec::new();
    let mut empty_handles = Vec::new();
    let mut active_handles = Vec::new();
    for _ in 0..SAMPLES {
        let instance = Instance::new();
        let start = Instant::now();
        let reply = request(&instance, &mut instance.command(&["start"]));
        startup.push(start.elapsed());
        assert_eq!(reply["phase"], "ready");
        let actual = reply["instance"]["lifecycle"].as_str().unwrap();
        assert_eq!(lifecycle.get_or_insert_with(|| actual.to_owned()), actual);
        let pid = &reply["instance"]["pid"];
        let daemon = Process::open(u32::try_from(pid.as_u64().unwrap()).unwrap());
        empty_private_bytes.push(daemon.private_bytes());
        empty_handles.push(daemon.handle_count());
        let cpu = daemon.cpu();
        thread::sleep(IDLE_SAMPLE);
        idle_cpu.push(daemon.cpu() - cpu);

        let launch = || {
            request(
                &instance,
                instance
                    .command(&["new", "--cwd"])
                    .arg(&instance.root)
                    .arg("--")
                    .args(hold_shell()),
            )
        };
        let shells = [launch(), launch()].map(|worker| {
            super::until("real Shell output", || {
                let reply = request(
                    &instance,
                    &mut instance.command(&["inspect", terminal_id(&worker)]),
                );
                super::screen_contains(&reply, "PROBE_READY").then_some(())
            });
            Process::open(u32::try_from(worker["status"]["pid"].as_u64().unwrap()).unwrap())
        });
        active_private_bytes.push(daemon.private_bytes());
        active_handles.push(daemon.handle_count());

        let stop = Instant::now();
        assert_eq!(
            request(&instance, &mut instance.command(&["stop"]))["phase"],
            "stopped"
        );
        daemon.wait_for_exit();
        for shell in shells {
            shell.wait_for_exit();
        }
        shutdown.push(stop.elapsed());
    }
    eprintln!(
        "Release lifecycle={}, samples={SAMPLES}; idle CPU sampled after {IDLE_SAMPLE:?} without requests",
        lifecycle.unwrap()
    );
    summarize("start CLI to ready", &mut startup);
    summarize("stop CLI to daemon and both Shells exiting", &mut shutdown);
    summarize("empty daemon private bytes", &mut empty_private_bytes);
    summarize(
        "daemon private bytes with two Terminals",
        &mut active_private_bytes,
    );
    summarize("empty daemon handles", &mut empty_handles);
    summarize("daemon handles with two Terminals", &mut active_handles);
    summarize("empty daemon idle CPU time", &mut idle_cpu);
}

fn request(instance: &Instance, command: &mut Command) -> Value {
    let stdout = instance.root.join("measure.stdout");
    let stderr = instance.root.join("measure.stderr");
    let mut child = command
        .stdout(fs::File::create(&stdout).unwrap())
        .stderr(fs::File::create(&stderr).unwrap())
        .spawn()
        .unwrap();
    wait(&mut child).expect("bounded measurement command");
    response(Output {
        status: child.wait().unwrap(),
        stdout: fs::read(stdout).unwrap(),
        stderr: fs::read(stderr).unwrap(),
    })
}

fn summarize<T: Ord + std::fmt::Debug>(name: &str, values: &mut [T]) {
    values.sort_unstable();
    eprintln!(
        "{name}: P50={:?}, P95={:?}; samples={values:?}",
        values[(values.len() - 1) / 2],
        values[(values.len() * 95).div_ceil(100) - 1]
    );
}

struct Process(OwnedHandle);

impl Process {
    fn open(pid: u32) -> Self {
        // SAFETY: a successful OpenProcess call returns an owned process handle.
        let handle = unsafe {
            OpenProcess(
                PROCESS_QUERY_LIMITED_INFORMATION | PROCESS_SYNCHRONIZE,
                0,
                pid,
            )
        };
        assert!(
            !handle.is_null(),
            "open process {pid}: {}",
            io::Error::last_os_error()
        );
        Self(unsafe { OwnedHandle::from_raw_handle(handle) })
    }

    fn cpu(&self) -> Duration {
        let [mut created, mut exited, mut kernel, mut user] = [FILETIME::default(); 4];
        // SAFETY: the handle remains live and GetProcessTimes writes these four output slots.
        assert_ne!(
            unsafe {
                GetProcessTimes(
                    self.0.as_raw_handle(),
                    &mut created,
                    &mut exited,
                    &mut kernel,
                    &mut user,
                )
            },
            0,
            "GetProcessTimes: {}",
            io::Error::last_os_error()
        );
        let ticks =
            |time: FILETIME| u64::from(time.dwHighDateTime) << 32 | u64::from(time.dwLowDateTime);
        Duration::from_nanos((ticks(kernel) + ticks(user)) * 100)
    }

    fn private_bytes(&self) -> usize {
        let mut counters = PROCESS_MEMORY_COUNTERS_EX {
            cb: mem::size_of::<PROCESS_MEMORY_COUNTERS_EX>() as u32,
            ..Default::default()
        };
        // SAFETY: cb declares the EX buffer size and the process handle stays live.
        assert_ne!(
            unsafe {
                K32GetProcessMemoryInfo(
                    self.0.as_raw_handle(),
                    (&raw mut counters).cast(),
                    counters.cb,
                )
            },
            0,
            "GetProcessMemoryInfo: {}",
            io::Error::last_os_error()
        );
        counters.PrivateUsage
    }

    fn handle_count(&self) -> u32 {
        let mut count = 0;
        // SAFETY: the handle remains live and count is writable for one DWORD.
        assert_ne!(
            unsafe { GetProcessHandleCount(self.0.as_raw_handle(), &mut count) },
            0,
            "GetProcessHandleCount: {}",
            io::Error::last_os_error()
        );
        count
    }

    fn wait_for_exit(&self) {
        // SAFETY: the SYNCHRONIZE process handle is live throughout the bounded wait.
        let wait =
            unsafe { WaitForSingleObject(self.0.as_raw_handle(), TIMEOUT.as_millis() as u32) };
        assert_eq!(wait, WAIT_OBJECT_0, "process exit");
    }
}
