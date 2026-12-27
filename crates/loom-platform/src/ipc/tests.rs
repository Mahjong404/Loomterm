use super::*;
use std::{
    env,
    io::{Read, Write},
    process::{Command, Stdio},
    time::Duration,
};

fn label() -> String {
    let id = getrandom::u64().unwrap();
    format!("loomterm-v1-{id:024x}")
}

fn deadline() -> Instant {
    Instant::now() + Duration::from_secs(15)
}

#[cfg(windows)]
#[test]
fn queued_wake_interrupts_accept_without_losing_the_next_peer() {
    let endpoint = Endpoint::new(&label()).unwrap();
    let mut listener = endpoint.bind().unwrap();
    let wake = listener.inbox_waker();
    wake.wake_by_ref();
    let start = Instant::now();
    assert!(listener.accept(deadline()).unwrap().is_none());
    assert!(start.elapsed() < Duration::from_secs(2));
    let _client = endpoint.connect(deadline()).unwrap();
    assert!(listener.accept(deadline()).unwrap().is_some());
    drop(listener);
    wake.wake();
}

#[test]
fn names_are_v1_only_and_read_only_probes_do_not_create_endpoints() {
    for name in [
        "",
        "../server",
        "loomterm-v1-abc",
        "loomterm-v1-00000000000000000000000/",
        "Loomterm.Daemon.0000",
    ] {
        assert!(Endpoint::new(name).is_err());
    }
    let ep = Endpoint::new(&label()).unwrap();
    assert!(matches!(ep.connect(deadline()),Err(e) if e.kind()==io::ErrorKind::NotFound));
    let listener = ep.bind().unwrap();
    assert!(matches!(ep.bind(),Err(e) if e.kind()==io::ErrorKind::AddrInUse));
    drop(listener);
    assert!(matches!(ep.connect(deadline()),Err(e) if e.kind()==io::ErrorKind::NotFound));
}

#[test]
fn listener_can_poll_and_io_has_absolute_deadlines() {
    let ep = Endpoint::new(&label()).unwrap();
    let mut listener = ep.bind().unwrap();
    assert!(
        listener
            .accept(Instant::now() + Duration::from_millis(15))
            .unwrap()
            .is_none()
    );
    let mut client = ep.connect(deadline()).unwrap();
    let mut server = listener.accept(deadline()).unwrap().unwrap();
    server.set_deadline(Instant::now() + Duration::from_millis(25));
    assert_eq!(
        server.read(&mut [0]).unwrap_err().kind(),
        io::ErrorKind::TimedOut
    );
    server.set_deadline(deadline());
    client.write_all(b"a").unwrap();
    let mut frame = [0];
    server.read_exact(&mut frame).unwrap();
    assert_eq!(&frame, b"a");
    server.write_all(b"r").unwrap();
    client.read_exact(&mut frame).unwrap();
    assert_eq!(&frame, b"r");
    client.set_deadline(Instant::now() + Duration::from_millis(30));
    assert_eq!(
        client
            .write_all(&vec![0; 8 * 1024 * 1024])
            .unwrap_err()
            .kind(),
        io::ErrorKind::TimedOut
    );
}

const CHILD_ENDPOINT: &str = "LOOMTERM_IPC_TEST_ENDPOINT";

#[test]
#[ignore = "subprocess launched by the identity tests"]
fn probe() {
    assert!(ProcessIdentity::parent().unwrap().is_live());
    let mut byte = [0];
    io::stdin().read_exact(&mut byte).unwrap();
    let ep = Endpoint::new(&env::var(CHILD_ENDPOINT).unwrap()).unwrap();
    let mut client = ep.connect(deadline()).unwrap();
    client.read_exact(&mut byte).unwrap();
    assert_eq!(byte, [7]);
}

fn exercise(managed: bool) {
    let label = label();
    let mut server = Endpoint::new(&label).unwrap().bind().unwrap();
    let trusted = ProcessIdentity::current().unwrap();
    assert!(trusted.is_live());
    let mut cmd = Command::new(env::current_exe().unwrap());
    cmd.args(["--exact", "ipc::tests::probe", "--ignored"])
        .env_clear()
        .env(CHILD_ENDPOINT, label)
        .stdin(Stdio::piped());
    #[cfg(unix)]
    if managed {
        use std::os::unix::process::CommandExt;
        // SAFETY: only async-signal-safe setsid and errno access before exec.
        unsafe {
            cmd.pre_exec(|| {
                if libc::setsid() == -1 {
                    Err(io::Error::last_os_error())
                } else {
                    Ok(())
                }
            });
        }
    }
    let mut child = cmd.spawn().unwrap();
    let origin = managed.then(|| attach(&child));
    child.stdin.take().unwrap().write_all(b"x").unwrap();
    let mut channel = server.accept(deadline()).unwrap().unwrap();
    let peer = channel.peer().unwrap();
    let origins = || origin.iter().map(|source| ("A", source));
    assert_eq!(peer.principal(None, []), Principal::UnknownPrincipal);
    assert_eq!(
        peer.principal(
            Some(&ProcessIdentity {
                started: trusted.started.wrapping_add(1),
                ..trusted
            }),
            []
        ),
        Principal::UnknownPrincipal
    );
    if let Some(source) = &origin {
        assert_eq!(
            peer.principal(None, origins()),
            Principal::TerminalPrincipal("A".into())
        );
        assert_eq!(
            peer.principal(None, [("A", source), ("B", source)]),
            Principal::UnknownPrincipal
        );
        assert_eq!(
            peer.principal(Some(&trusted), origins()),
            Principal::UnknownPrincipal
        );
    } else {
        assert_eq!(peer.principal(Some(&trusted), origins()), Principal::Owner);
    }
    channel.set_deadline(deadline());
    channel.write_all(&[7]).unwrap();
    channel.finish_response().unwrap();
    assert!(child.wait().unwrap().success());
    assert_eq!(
        channel.peer().unwrap().principal(Some(&trusted), origins()),
        Principal::UnknownPrincipal
    );
}

#[cfg(windows)]
fn attach(child: &std::process::Child) -> Origin {
    use std::os::windows::io::AsRawHandle;
    use windows_sys::Win32::System::JobObjects::AssignProcessToJobObject;
    let origin = Origin::new().unwrap();
    // SAFETY: the dedicated test child blocks on the stdin gate until
    // membership is established. Real Terminals use creation-time binding.
    assert_ne!(
        unsafe {
            AssignProcessToJobObject(origin.job_handle().as_raw_handle(), child.as_raw_handle())
        },
        0
    );
    origin
}

#[cfg(unix)]
fn attach(child: &std::process::Child) -> Origin {
    let mut origin = Origin::new().unwrap();
    origin.attach_session(child.id()).unwrap();
    origin
}

#[test]
fn only_the_live_registered_parent_can_prove_external_origin() {
    exercise(false);
}

#[test]
fn managed_or_ambiguous_peers_never_gain_owner() {
    exercise(true);
}
