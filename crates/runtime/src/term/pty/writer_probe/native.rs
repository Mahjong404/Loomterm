use super::*;
use crate::term::pty::{RuntimeConfig, TerminalPalette, spawn};

#[cfg(windows)]
use crate::term::pty::through_conpty::{console_probe, lifecycle};

#[cfg(windows)]
pub(super) type Worker = std::os::windows::io::OwnedHandle;

#[cfg(unix)]
pub(super) type Worker = thread::JoinHandle<()>;

pub(super) fn isolated(run: fn()) {
    #[cfg(windows)]
    lifecycle::isolated(
        "term::pty::writer_probe::writer_barriers_and_explicit_read",
        run,
    );
    #[cfg(unix)]
    run();
}

#[cfg(windows)]
pub(super) fn start(pump: Pump, block: bool) -> (Pty, Worker) {
    use std::os::windows::io::{BorrowedHandle, OwnedHandle};
    use windows_sys::Win32::System::Threading::GetCurrentThread;
    let (tx, rx) = mpsc::channel::<OwnedHandle>();
    let launch = console_probe::launch(
        if block { "writer-block" } else { "writer" },
        &std::env::temp_dir(),
        None,
    );
    alacritty_terminal::tty::writer_probe::on_next_console(move |sink, resize| {
        // SAFETY: duplicate the writer thread's pseudo-handle on that thread.
        let current = unsafe { BorrowedHandle::borrow_raw(GetCurrentThread()) };
        tx.send(current.try_clone_to_owned().unwrap()).unwrap();
        pump.run(sink, resize);
    });
    let (pty, _) = spawn(
        &launch,
        (80, 24),
        (8, 16),
        RuntimeConfig::default(),
        TerminalPalette::default(),
    )
    .unwrap();
    (pty, receive(&rx))
}

#[cfg(unix)]
pub(super) fn start(pump: Pump, block: bool) -> (Pty, Worker) {
    use crate::term::{Quote, pty::Launch};
    use alacritty_terminal::tty::ToWinsize;
    use std::os::fd::AsRawFd;
    let script = if block {
        r#"stty raw -echo; printf 'WRITER_READY\r\n'; exec sleep 30"#
    } else {
        // Raw mode makes the application distinguish rejected input, DA1
        // and OSC replies precisely. Command substitution keeps ESC and BEL.
        r#"set -e
stty raw -echo
read_n() { dd bs=1 count="$1" 2>/dev/null; }
printf '\033]7501;state=done:id=job\007WRITER_READY\r\n'
test "$(read_n 4)" = abcg
printf '\033[c'
test "$(read_n 5)" = "$(printf '\033[?6c')"
printf '\033]7501;?\007'
test "$(read_n "$SIZE")" = "$EXPECTED"
test "$(read_n 1)" = g
printf '\033[?2026hWRITER_FINAL\r\n'"#
    };
    let reply = crate::term::status::REPLY;
    let launch = Launch {
        program: Some(("/bin/sh".into(), vec!["-c".into(), script.into()])),
        cwd: std::env::temp_dir(),
        env: vec![
            ("SIZE".into(), reply.len().to_string()),
            ("EXPECTED".into(), reply.into()),
        ],
        reports: false,
        quote: Quote::Posix,
    };
    let (pty, _) = spawn(
        &launch,
        (80, 24),
        (8, 16),
        RuntimeConfig::default(),
        TerminalPalette::default(),
    )
    .unwrap();
    let mut master = pty
        .master
        .lock()
        .unwrap()
        .as_ref()
        .unwrap()
        .try_clone()
        .unwrap();
    let worker = thread::spawn(move || {
        let fd = master.as_raw_fd();
        // SAFETY: master owns fd throughout pump.run, with a valid winsize.
        pump.run(&mut master, &|size| unsafe {
            libc::ioctl(fd, libc::TIOCSWINSZ as _, &size.to_winsize())
        });
    });
    (pty, worker)
}

#[cfg(unix)]
pub(super) fn finish(worker: Worker) {
    worker.join().unwrap()
}

#[cfg(windows)]
pub(super) fn finish(worker: Worker) {
    // The existing backend joins this thread on teardown.
    drop(worker);
}

#[cfg(windows)]
pub(super) fn blocked_stop(d: Driver, lease: Lease) {
    use std::os::windows::io::AsRawHandle;
    use windows_sys::Win32::System::{IO::CancelSynchronousIo, Threading::GetThreadIOPendingFlag};
    d.submit(3, lease, Operation::Input(vec![b'x'; 4 * 1024 * 1024]));
    assert_eq!(receive(&d.checkpoint), 0);
    d.resume.send(usize::MAX).unwrap();
    // Wait for a real pending syscall, even on a heavily scheduled runner.
    let deadline = Instant::now() + WAIT;
    loop {
        let mut outstanding = 0;
        // SAFETY: the probe owns a duplicate of this dedicated thread handle.
        assert_ne!(
            unsafe { GetThreadIOPendingFlag(d.worker.as_raw_handle(), &mut outstanding) },
            0
        );
        if outstanding != 0 {
            break;
        }
        assert!(Instant::now() < deadline, "write did not block");
        thread::sleep(Duration::from_millis(1));
    }
    let pending = d.revoke();
    assert!(pending.1.try_recv().is_err());
    // Only this test's actual ConPTY writer can receive cancellation. A
    // successful cancellation request is not a completion notification.
    let stop = Instant::now();
    assert_ne!(
        unsafe { CancelSynchronousIo(d.worker.as_raw_handle()) },
        0,
        "{}",
        io::Error::last_os_error()
    );
    assert_eq!(
        receive(&d.results),
        (3, Result::DeliveryUnknown { confirmed: 0 })
    );
    assert!(d.stamp("3-cancel-unknown", pending).last.is_none());
    d.control.send(Control::Stop).unwrap();
    assert!(d.pty.stop());
    assert_eq!(
        d.pty.wait_for_shutdown(WAIT),
        Some(ShutdownOutcome::Stopped)
    );
    eprintln!("R0d blocked writer stop + drain {:?}", stop.elapsed());
}

#[cfg(unix)]
pub(super) fn blocked_stop(d: Driver, lease: Lease) {
    d.submit(3, lease, Operation::Input(vec![b'x'; 4 * 1024 * 1024]));
    let mut n = receive(&d.checkpoint);
    assert_eq!(n, 0);
    for _ in 0..100 {
        d.resume.send(usize::MAX).unwrap();
        let after = receive(&d.checkpoint);
        if after == n && after > 0 {
            let pending = d.revoke();
            d.resume.send(usize::MAX).unwrap();
            assert_eq!(receive(&d.results), (3, Result::Revoked(after)));
            assert!(d.stamp("3-EAGAIN", pending).last.is_some());
            d.control.send(Control::Stop).unwrap();
            finish(d.worker);
            assert!(d.pty.stop());
            assert_eq!(
                d.pty.wait_for_shutdown(WAIT),
                Some(ShutdownOutcome::Stopped)
            );
            return;
        }
        n = after;
    }
    panic!("nonblocking PTY did not reach backpressure");
}
