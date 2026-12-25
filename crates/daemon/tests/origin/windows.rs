use super::*;
use std::{
    fs::{File, OpenOptions},
    io::{self, Read},
    os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle},
    path::PathBuf,
    ptr::{null, null_mut},
};
use windows_sys::Win32::{
    Foundation::{
        ERROR_PIPE_CONNECTED, ERROR_PIPE_LISTENING, INVALID_HANDLE_VALUE, WAIT_OBJECT_0,
        WAIT_TIMEOUT,
    },
    Storage::FileSystem::PIPE_ACCESS_DUPLEX,
    System::{
        JobObjects::{
            CreateJobObjectW, IsProcessInJob, JOB_OBJECT_LIMIT_ACTIVE_PROCESS,
            JOBOBJECT_EXTENDED_LIMIT_INFORMATION, JobObjectExtendedLimitInformation,
            SetInformationJobObject,
        },
        Pipes::{
            ConnectNamedPipe, CreateNamedPipeW, GetNamedPipeClientProcessId, PIPE_NOWAIT,
            PIPE_REJECT_REMOTE_CLIENTS,
        },
        Threading::{
            GetCurrentProcess, GetExitCodeProcess, GetProcessId, OpenProcess,
            PROCESS_QUERY_LIMITED_INFORMATION, PROCESS_SYNCHRONIZE, WaitForSingleObject,
        },
    },
};

#[path = "conpty.rs"]
mod conpty;

fn job(limit: Option<u32>) -> OwnedHandle {
    // SAFETY: unnamed non-inheritable Job, no breakaway or kill-on-close flags.
    unsafe {
        let raw = CreateJobObjectW(null(), null());
        assert!(!raw.is_null());
        let handle = OwnedHandle::from_raw_handle(raw);
        if let Some(limit) = limit {
            let mut config = JOBOBJECT_EXTENDED_LIMIT_INFORMATION::default();
            config.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_ACTIVE_PROCESS;
            config.BasicLimitInformation.ActiveProcessLimit = limit;
            assert_ne!(
                SetInformationJobObject(
                    raw,
                    JobObjectExtendedLimitInformation,
                    (&raw const config).cast(),
                    size_of_val(&config) as u32
                ),
                0
            );
        }
        handle
    }
}

fn open(pid: u32, rights: u32) -> Option<OwnedHandle> {
    // SAFETY: only a non-null result transfers a handle.
    unsafe {
        let raw = OpenProcess(rights, 0, pid);
        (!raw.is_null()).then(|| OwnedHandle::from_raw_handle(raw))
    }
}

fn member(process: &OwnedHandle, job: &OwnedHandle) -> Option<bool> {
    let mut flag = 0;
    // SAFETY: caller retains both handles. Exited and unqueryable peers fail closed.
    unsafe {
        if WaitForSingleObject(process.as_raw_handle(), 0) != WAIT_TIMEOUT
            || IsProcessInJob(process.as_raw_handle(), job.as_raw_handle(), &mut flag) == 0
        {
            return None;
        }
    }
    Some(flag != 0)
}

fn inspect(process: &OwnedHandle, job: &OwnedHandle) -> Principal {
    classify((member(process, job) == Some(true)).then_some("A"), false)
}

struct Endpoint(File);

impl Endpoint {
    fn new(root: &Roots, label: &str) -> Self {
        let name = format!("loom-a29-{:x}", getrandom::u64().unwrap());
        fs::write(root.0.join(label).join("pipe"), &name).unwrap();
        let path = format!(r"\\.\pipe\{name}")
            .encode_utf16()
            .chain([0])
            .collect::<Vec<_>>();
        // SAFETY: a private local test endpoint, polled with a bounded deadline.
        unsafe {
            let raw = CreateNamedPipeW(
                path.as_ptr(),
                PIPE_ACCESS_DUPLEX,
                PIPE_NOWAIT | PIPE_REJECT_REMOTE_CLIENTS,
                1,
                32,
                32,
                0,
                null(),
            );
            assert_ne!(raw, INVALID_HANDLE_VALUE);
            Self(File::from_raw_handle(raw))
        }
    }
    fn accept(&self) -> (u32, OwnedHandle) {
        let raw = self.0.as_raw_handle();
        // SAFETY: the file owns a synchronous, nonblocking pipe across both calls.
        let mut pid = 0;
        unsafe {
            poll(|| {
                if ConnectNamedPipe(raw, null_mut()) != 0 {
                    return Some(());
                }
                let error = io::Error::last_os_error();
                match error.raw_os_error().map(|e| e as u32) {
                    Some(ERROR_PIPE_CONNECTED) => Some(()),
                    Some(ERROR_PIPE_LISTENING) => None,
                    _ => panic!("connect: {error}"),
                }
            });
            assert_ne!(GetNamedPipeClientProcessId(raw, &mut pid), 0);
        }
        (
            pid,
            open(pid, PROCESS_QUERY_LIMITED_INFORMATION | PROCESS_SYNCHRONIZE).unwrap(),
        )
    }
    fn release(mut self) {
        self.0.write_all(b"x").unwrap();
    }
}

fn connect(label: &str) {
    let name = fs::read_to_string(format!("{label}/pipe")).unwrap();
    let mut pipe = OpenOptions::new()
        .read(true)
        .write(true)
        .open(format!(r"\\.\pipe\{name}"))
        .unwrap();
    pipe.read_exact(&mut [0]).unwrap();
}

#[test]
#[ignore = "subprocess of the origin test"]
fn cli() {
    if env::var_os("LOOMTERM_ROOT").is_none() {
        connect("a");
        connect("b");
    } else {
        connect("b");
    }
}

#[test]
#[ignore = "subprocess of the ConPTY Shell"]
fn direct() {
    connect("a");
    let child = helper("platform::cli").env_clear().status().unwrap();
    assert!(child.success());
}

#[test]
fn external_process_and_missing_handles_are_not_proof() {
    let roots = Roots::new();
    let endpoint = Endpoint::new(&roots, "b");
    let mut child = roots.command("platform::cli").spawn().unwrap();
    let (pid, peer) = endpoint.accept();
    assert_eq!(pid, child.id());
    let a = job(None);
    assert_eq!(member(&peer, &a), Some(false));
    assert_eq!(inspect(&peer, &a), Principal::Unknown);
    assert!(open(0, PROCESS_QUERY_LIMITED_INFORMATION).is_none());
    endpoint.release();
    assert!(child.wait().unwrap().success());
    assert_eq!(member(&peer, &a), None);
    assert_eq!(inspect(&peer, &a), Principal::Unknown);
    evidence(format_args!(
        "external=Unknown, exited=Unknown, unavailable=Unknown"
    ));
}

fn powershell() -> PathBuf {
    env::var_os("LOOMTERM_TEST_POWERSHELL")
        .map(PathBuf::from)
        .unwrap_or_else(|| {
            PathBuf::from(env::var_os("SystemRoot").unwrap())
                .join("System32/WindowsPowerShell/v1.0/powershell.exe")
        })
}

fn complete(process: &OwnedHandle) {
    let mut status = 0;
    // SAFETY: the owned Shell handle survives the finite wait and exit query.
    unsafe {
        assert_eq!(
            WaitForSingleObject(process.as_raw_handle(), 30000),
            WAIT_OBJECT_0
        );
        assert_ne!(GetExitCodeProcess(process.as_raw_handle(), &mut status), 0);
    }
    assert_eq!(status, 0);
}

// Counterexample for late adoption: even a known live launcher PID does
// not prove membership when the Shell predates the Provider's Job. This
// fixture never registers as the default Terminal or reassigns live work.
#[test]
fn already_running_console_is_not_owned_by_a_later_job() {
    let roots = Roots::new();
    let endpoint = Endpoint::new(&roots, "b");
    let console = conpty::Console::new();
    fs::write(
        roots.0.join("shell.ps1"),
        r#"
$ErrorActionPreference='Stop'
$name = [IO.File]::ReadAllText((Join-Path (Get-Location) 'b/pipe'))
$pipe = [IO.Pipes.NamedPipeClientStream]::new('.', $name, [IO.Pipes.PipeDirection]::InOut)
$pipe.Connect(10000)
[void]$pipe.ReadByte()
$pipe.Dispose()
"#,
    )
    .unwrap();
    let process = console.launch(&roots.0, &powershell(), &[]).unwrap();
    let (pid, peer) = endpoint.accept();
    // SAFETY: query the live Shell handle returned by CreateProcessW.
    assert_eq!(pid, unsafe { GetProcessId(process.as_raw_handle()) });
    let later = job(None);
    assert_eq!(member(&peer, &later), Some(false));
    assert_eq!(inspect(&peer, &later), Principal::Unknown);
    endpoint.release();
    complete(&process);
    evidence(format_args!(
        "pre-existing Shell={pid} without origin Job: Unknown"
    ));
}

fn run(outer: Option<&OwnedHandle>) {
    let roots = Roots::new();
    let a = job(None);
    let b = job(None);
    let mut jobs: Vec<_> = outer.iter().map(|j| j.as_raw_handle()).collect();
    jobs.push(a.as_raw_handle());
    let first = Endpoint::new(&roots, "a");
    let remote = Endpoint::new(&roots, "b");
    let console = conpty::Console::new();
    let shell = powershell();
    let exe = env::current_exe()
        .unwrap()
        .display()
        .to_string()
        .replace('\'', "''");
    fs::write(
        roots.0.join("shell.ps1"),
        format!(
            r#"
$ErrorActionPreference='Stop'
$env:LOOMTERM_ROOT = Join-Path (Get-Location) 'a'
$name = [IO.File]::ReadAllText((Join-Path $env:LOOMTERM_ROOT 'pipe'))
$pipe = [IO.Pipes.NamedPipeClientStream]::new('.', $name, [IO.Pipes.PipeDirection]::InOut)
$pipe.Connect(10000)
[void]$pipe.ReadByte()
$pipe.Dispose()
& '{exe}' --exact platform::direct --ignored --nocapture
exit $LASTEXITCODE
"#
        ),
    )
    .unwrap();
    let process = console.launch(&roots.0, &shell, &jobs).unwrap();
    let (pid, root) = first.accept();
    // SAFETY: CreateProcessW supplied a queryable process handle.
    assert_eq!(pid, unsafe { GetProcessId(process.as_raw_handle()) });
    assert_eq!(inspect(&root, &a), Principal::Terminal("A"));
    if let Some(outer) = outer {
        assert_eq!(member(&root, outer), Some(true));
    }
    let limited = open(pid, PROCESS_SYNCHRONIZE).unwrap();
    assert_eq!(inspect(&limited, &a), Principal::Unknown);
    let direct = Endpoint::new(&roots, "a");
    first.release();
    let (direct_pid, child) = direct.accept();
    assert_ne!(direct_pid, pid);
    assert_eq!(inspect(&child, &a), Principal::Terminal("A"));
    let same = Endpoint::new(&roots, "a");
    direct.release();
    let (clean_pid, clean) = same.accept();
    assert_ne!(direct_pid, clean_pid);
    assert_eq!(inspect(&clean, &a), Principal::Terminal("A"));
    same.release();
    let (cross_pid, cross) = remote.accept();
    assert_eq!(cross_pid, clean_pid);
    assert_eq!(inspect(&cross, &b), Principal::Unknown);
    assert_eq!(inspect(&cross, &a), Principal::Terminal("A"));
    // Loss of the origin index across Provider restart. The new empty Job
    // cannot establish external origin, even if the old work is still running.
    drop(a);
    assert_eq!(member(&cross, &job(None)), Some(false));
    assert_eq!(inspect(&root, &job(None)), Principal::Unknown);
    remote.release();
    complete(&process);
    evidence(format_args!(
        "Shell={pid}, direct={direct_pid}, clean={clean_pid} A=Terminal, B(local only)=Unknown, B(with A)=Terminal, restart=Unknown, survived Job close"
    ));
}

#[test]
fn conpty_origin_inherits_through_clean_environment() {
    let mut ambient = 0;
    // SAFETY: null Job asks about any enclosing Job, including CI hosts.
    unsafe {
        assert_ne!(
            IsProcessInJob(GetCurrentProcess(), null_mut(), &mut ambient),
            0
        );
    }
    evidence(format_args!(
        "ambient Job={ambient}, no additional host Job"
    ));
    run(None);
    evidence(format_args!("ordinary nested Job"));
    run(Some(&job(None)));
    evidence(format_args!("nested Job with active process cap=4"));
    run(Some(&job(Some(4))));
}
