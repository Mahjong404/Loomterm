//! Linux and macOS native A29 probes, driven by the normal workspace tests.
use super::*;
use std::{
    io::{self, Read},
    os::{
        fd::AsRawFd,
        unix::{
            net::{UnixListener, UnixStream},
            process::CommandExt,
        },
    },
    process::Child,
};

type Pid = libc::pid_t;

fn getsid(pid: Pid) -> Option<Pid> {
    // SAFETY: a nonzero peer PID is queried, never a signal target.
    let sid = unsafe { libc::getsid(pid) };
    (sid > 0).then_some(sid)
}

fn option<T>(stream: &UnixStream, level: i32, key: i32, mut value: T) -> io::Result<T> {
    let mut size = libc::socklen_t::try_from(size_of::<T>()).unwrap();
    // SAFETY: all call sites supply the documented integer-only C option
    // record. The kernel may write at most 'size' bytes, checked for truncation.
    if unsafe {
        libc::getsockopt(
            stream.as_raw_fd(),
            level,
            key,
            (&raw mut value).cast(),
            &mut size,
        )
    } != 0
    {
        return Err(io::Error::last_os_error());
    }
    assert_eq!(size as usize, size_of::<T>());
    Ok(value)
}

#[cfg(target_os = "linux")]
fn peer(stream: &UnixStream) -> io::Result<(Pid, u32, u32)> {
    let creds = option(
        stream,
        libc::SOL_SOCKET,
        libc::SO_PEERCRED,
        libc::ucred {
            pid: 0,
            uid: 0,
            gid: 0,
        },
    )?;
    Ok((creds.pid, creds.uid, creds.gid))
}

#[cfg(target_os = "macos")]
fn peer(stream: &UnixStream) -> io::Result<(Pid, u32, u32)> {
    let (mut uid, mut gid) = (0, 0);
    // SAFETY: both credentials have dedicated output slots for a live fd.
    if unsafe { libc::getpeereid(stream.as_raw_fd(), &mut uid, &mut gid) } != 0 {
        return Err(io::Error::last_os_error());
    }
    let pid = option(stream, libc::SOL_LOCAL, libc::LOCAL_PEERPID, 0i32)?;
    // Darwin audit_token_t is eight u32 words. Cross-check the token PID
    // against LOCAL_PEERPID at query time. This does not pin a process.
    let token = option(stream, libc::SOL_LOCAL, libc::LOCAL_PEERTOKEN, [0u32; 8])?;
    if token[5] != pid as u32 || token[1] != uid || token[2] != gid {
        return Err(io::Error::other("inconsistent local peer identity"));
    }
    evidence(format_args!(
        "getpeereid + LOCAL_PEERPID={pid} + LOCAL_PEERTOKEN agree"
    ));
    Ok((pid, uid, gid))
}

fn inspect(pid: Pid, managed: Pid) -> Principal {
    let sid = getsid(pid);
    let verdict = classify((sid == Some(managed)).then_some("A"), false);
    evidence(format_args!(
        "pid={pid} sid={sid:?} managed={managed} -> {verdict:?}"
    ));
    verdict
}

fn new_session(cmd: &mut Command) {
    // SAFETY: between fork and exec the callback only calls setsid and
    // captures errno. In particular, it does not allocate or take locks.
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

fn connect(endpoint: &str) {
    let mut stream = UnixStream::connect(endpoint).unwrap();
    stream.set_read_timeout(Some(DEADLINE)).unwrap();
    stream.read_exact(&mut [0]).unwrap();
}

#[test]
#[ignore = "subprocess of the origin test"]
fn cli() {
    let clean = env::var_os("LOOMTERM_ROOT").is_none();
    if clean {
        connect("a/s");
    }
    connect("b/s");
}

fn accept(listener: &UnixListener) -> (Pid, UnixStream) {
    listener.set_nonblocking(true).unwrap();
    let stream = poll(|| match listener.accept() {
        Ok((s, _)) => Some(s),
        Err(err) if err.kind() == io::ErrorKind::WouldBlock => None,
        Err(err) => panic!("{err}"),
    });
    let (pid, uid, gid) = peer(&stream).unwrap();
    // SAFETY: no arguments, returns credentials for this test process.
    assert_eq!((uid, gid), unsafe { (libc::geteuid(), libc::getegid()) });
    assert!(pid > 0);
    evidence(format_args!("uid={uid} gid={gid} pid={pid}"));
    (pid, stream)
}

fn finish(mut child: Child, mut stream: UnixStream) {
    stream.write_all(b"x").unwrap();
    assert!(poll(|| child.try_wait().unwrap()).success());
    evidence(format_args!("after exit peer query: {:?}", peer(&stream)));
    assert_eq!(getsid(child.id() as Pid), None);
}

#[test]
fn local_peer_sessions_are_positive_evidence_only() {
    let roots = Roots::new();
    // Keep the pathname below Darwin's sun_path bound, including in CI.
    let a = UnixListener::bind(roots.0.join("a/s")).unwrap();
    let b = UnixListener::bind(roots.0.join("b/s")).unwrap();

    // The Shell holds its session while launching a normal CLI, then
    // execs the same CLI after clearing all environment variables. The
    // final connection comes from the session leader itself.
    let mut command = Command::new("/bin/sh");
    command
        .current_dir(&roots.0)
        .env("LOOMTERM_ROOT", roots.0.join("a"))
        .args([
            "-ec",
            r#"
            "$1" --exact platform::cli --ignored --nocapture
            exec /usr/bin/env -i "$1" --exact platform::cli --ignored --nocapture
        "#,
            "managed",
        ])
        .arg(env::current_exe().unwrap());
    new_session(&mut command);
    let shell = command.spawn().unwrap();
    let sid = shell.id() as Pid;
    let (child, mut conn) = accept(&b);
    assert_ne!(child, sid);
    assert_eq!(inspect(child, sid), Principal::Terminal("A"));

    let external = roots.command("platform::cli").spawn().unwrap();
    let (pid, conn_external) = accept(&b);
    assert_eq!(pid, external.id() as Pid);
    assert_eq!(inspect(pid, sid), Principal::Unknown);
    finish(external, conn_external);
    assert_eq!(inspect(pid, sid), Principal::Unknown);

    conn.write_all(b"x").unwrap();
    let (clean, mut local) = accept(&a);
    assert_eq!(clean, sid);
    assert_eq!(inspect(clean, sid), Principal::Terminal("A"));
    local.write_all(b"x").unwrap();
    let (cross, remote) = accept(&b);
    assert_eq!(cross, sid);
    assert_eq!(inspect(cross, sid), Principal::Terminal("A"));
    assert_eq!(classify(None, false), Principal::Unknown); // B lacks A's index
    finish(shell, remote);
    assert_eq!(inspect(sid, sid), Principal::Unknown);
}

#[test]
#[ignore = "session change subprocess"]
fn session_change() {
    let mut cmd = helper("platform::cli");
    cmd.env_clear();
    new_session(&mut cmd);
    assert!(cmd.status().unwrap().success());
}

#[test]
fn another_session_is_not_positive_external_proof() {
    let roots = Roots::new();
    let a = UnixListener::bind(roots.0.join("a/s")).unwrap();
    let b = UnixListener::bind(roots.0.join("b/s")).unwrap();
    let mut cmd = roots.command("platform::session_change");
    cmd.env("LOOMTERM_ROOT", roots.0.join("a"));
    new_session(&mut cmd);
    let shell = cmd.spawn().unwrap();
    let sid = shell.id() as Pid;
    let (pid, mut local) = accept(&a);
    assert_eq!(getsid(sid), Some(sid));
    assert_eq!(getsid(pid), Some(pid));
    assert_ne!(sid, pid);
    assert_eq!(inspect(pid, sid), Principal::Unknown);
    local.write_all(b"x").unwrap();
    let (cross, remote) = accept(&b);
    assert_eq!(cross, pid);
    assert_eq!(inspect(cross, sid), Principal::Unknown);
    finish(shell, remote);
}
