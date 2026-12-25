//! R0 decision probe. Production keeps its v0.0.1 input and read semantics.
//! Neither enqueue nor a pipe write means the application consumed a command.
use std::{
    io::{self, Write},
    sync::mpsc::{self, Receiver, Sender},
    thread,
    time::{Duration, Instant},
};

use super::{Pty, ShutdownOutcome, WindowSize, fit};

mod native;
mod reading;

const WAIT: Duration = Duration::from_secs(12);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Lease {
    principal: u32,
    auth_epoch: u64,
    control_epoch: u64,
}

const FIRST: Lease = Lease {
    principal: 1,
    auth_epoch: 1,
    control_epoch: 1,
};

enum Operation {
    Input(Vec<u8>),
    Protocol(Vec<u8>),
    Resize(WindowSize),
}

struct Request {
    id: u64,
    lease: Option<Lease>,
    operation: Operation,
}

#[derive(Debug, PartialEq, Eq)]
enum Result {
    Written(usize),
    Revoked(usize),
    DeliveryUnknown { confirmed: usize },
    Resized(i32),
}

enum Control {
    Revoke(Sender<Stamp>),
    Grant(Lease, Sender<()>),
    Policy(u64, Sender<()>),
    Stop,
}

#[derive(Clone, Copy, Debug)]
struct Stamp {
    last: Option<Instant>,
    barrier: Instant,
}

struct Pump {
    queue: Receiver<Request>,
    control: Receiver<Control>,
    results: Sender<(u64, Result)>,
    lease: Option<Lease>,
    last: Option<Instant>,
    policy_rev: u64,
    // A deterministic scheduler seam. The test resumes only after queuing
    // control work at a known boundary, without simulating successful I/O.
    checkpoint: Sender<usize>,
    resume: Receiver<usize>,
}

impl Pump {
    fn controls(&mut self) -> bool {
        loop {
            match self.control.try_recv() {
                Ok(Control::Revoke(ack)) => {
                    self.lease = None;
                    ack.send(Stamp {
                        last: self.last.take(),
                        barrier: Instant::now(),
                    })
                    .unwrap();
                }
                Ok(Control::Grant(lease, ack)) => {
                    assert!(self.lease.is_none());
                    self.lease = Some(lease);
                    ack.send(()).unwrap();
                }
                Ok(Control::Policy(rev, ack)) => {
                    assert!(rev > self.policy_rev);
                    self.policy_rev = rev;
                    ack.send(()).unwrap();
                }
                Ok(Control::Stop) | Err(mpsc::TryRecvError::Disconnected) => return false,
                Err(mpsc::TryRecvError::Empty) => return true,
            }
        }
    }

    fn run(mut self, sink: &mut dyn Write, resize: &dyn Fn(WindowSize) -> i32) {
        while self.controls() {
            let req = match self.queue.recv_timeout(Duration::from_millis(2)) {
                Ok(req) => req,
                Err(mpsc::RecvTimeoutError::Timeout) => continue,
                Err(_) => break,
            };
            let mut sent = 0;
            let outcome = loop {
                self.checkpoint.send(sent).unwrap();
                let budget = self.resume.recv_timeout(WAIT).unwrap();
                if !self.controls() {
                    return;
                }
                if !matches!(req.operation, Operation::Protocol(_))
                    && (self.lease.is_none() || req.lease != self.lease)
                {
                    break Result::Revoked(sent);
                }
                let bytes = match &req.operation {
                    Operation::Resize(size) => {
                        let rc = resize(*size);
                        if rc == 0 {
                            self.last = Some(Instant::now());
                        }
                        break Result::Resized(rc);
                    }
                    Operation::Protocol(bytes) | Operation::Input(bytes) => bytes,
                };
                let end = bytes.len().min(sent.saturating_add(budget));
                match sink.write(&bytes[sent..end]) {
                    Ok(0) => break Result::DeliveryUnknown { confirmed: sent },
                    Ok(n) => {
                        if req.lease.is_some() {
                            self.last = Some(Instant::now());
                        }
                        sent += n;
                        if sent == bytes.len() {
                            break Result::Written(sent);
                        }
                    }
                    Err(e) if e.kind() == io::ErrorKind::WouldBlock => continue,
                    Err(_) => break Result::DeliveryUnknown { confirmed: sent },
                }
            };
            self.results.send((req.id, outcome)).unwrap();
        }
    }
}

// Test-only adapter bound to one authorization grant. Both protocol
// replies and application input enter the same native writer queue.
pub(super) struct Route {
    queue: Sender<Request>,
    lease: Lease,
    inputs: std::sync::atomic::AtomicU64,
    replies: std::sync::atomic::AtomicU64,
}

impl Route {
    pub(super) fn input(&self, bytes: Vec<u8>, limit: Option<usize>) -> io::Result<()> {
        if limit.is_some_and(|limit| bytes.len() > limit) {
            return Err(io::ErrorKind::WouldBlock.into());
        }
        self.queue
            .send(Request {
                id: self
                    .inputs
                    .fetch_add(1, std::sync::atomic::Ordering::Relaxed),
                lease: Some(self.lease),
                operation: Operation::Input(bytes),
            })
            .map_err(|_| io::ErrorKind::BrokenPipe.into())
    }

    pub(super) fn reply(&self, bytes: Vec<u8>) {
        self.queue
            .send(Request {
                id: self
                    .replies
                    .fetch_add(1, std::sync::atomic::Ordering::Relaxed),
                lease: None,
                operation: Operation::Protocol(bytes),
            })
            .unwrap();
    }
}

struct Driver {
    pty: Pty,
    queue: Sender<Request>,
    control: Sender<Control>,
    results: Receiver<(u64, Result)>,
    checkpoint: Receiver<usize>,
    resume: Sender<usize>,
    start: Instant,
    worker: native::Worker,
}

fn receive<T>(rx: &Receiver<T>) -> T {
    rx.recv_timeout(WAIT).expect("bounded writer probe")
}

impl Driver {
    fn start(block: bool) -> Self {
        let (queue, requests) = mpsc::channel();
        let (control, commands) = mpsc::channel();
        let (response, results) = mpsc::channel();
        let (progress, checkpoint) = mpsc::channel();
        let (resume, schedule) = mpsc::channel();
        let pump = Pump {
            queue: requests,
            control: commands,
            results: response,
            lease: Some(FIRST),
            last: None,
            policy_rev: 0,
            checkpoint: progress,
            resume: schedule,
        };
        let (pty, worker) = native::start(pump, block);
        let driver = Self {
            pty,
            worker,
            queue,
            control,
            results,
            checkpoint,
            resume,
            start: Instant::now(),
        };
        let end = Instant::now() + WAIT;
        while !driver.has("WRITER_READY") {
            assert!(Instant::now() < end, "probe child not ready");
            thread::sleep(Duration::from_millis(5));
        }
        driver
    }

    fn has(&self, text: &str) -> bool {
        self.pty
            .term
            .lock()
            .grid()
            .display_iter()
            .map(|c| c.c)
            .collect::<String>()
            .contains(text)
    }

    fn submit(&self, id: u64, lease: Lease, operation: Operation) {
        self.queue
            .send(Request {
                id,
                lease: Some(lease),
                operation,
            })
            .unwrap();
    }

    fn next(&self, id: u64, result: Result) {
        assert_eq!(receive(&self.checkpoint), 0);
        self.resume.send(usize::MAX).unwrap();
        assert_eq!(receive(&self.results), (id, result));
    }

    fn revoke(&self) -> (Instant, Receiver<Stamp>) {
        let (tx, rx) = mpsc::channel();
        let entered = Instant::now();
        self.control.send(Control::Revoke(tx)).unwrap();
        (entered, rx)
    }

    fn stamp(&self, case: &str, pending: (Instant, Receiver<Stamp>)) -> Stamp {
        let (entered, rx) = pending;
        let stamp = receive(&rx);
        assert!(entered <= stamp.barrier);
        assert!(stamp.last.is_none_or(|last| last <= stamp.barrier));
        let micros = |t: Instant| t.duration_since(self.start).as_micros();
        eprintln!(
            "R0d {case} us revoke={} last={:?} ack={}",
            micros(entered),
            stamp.last.map(micros),
            micros(stamp.barrier)
        );
        stamp
    }

    fn control(&self, command: impl FnOnce(Sender<()>) -> Control) {
        let (tx, rx) = mpsc::channel();
        self.control.send(command(tx)).unwrap();
        receive(&rx);
    }
}

#[test]
fn writer_barriers_and_explicit_read() {
    native::isolated(matrix);
}

fn matrix() {
    let d = Driver::start(false);
    let other = Driver::start(true);
    d.submit(1, FIRST, Operation::Input(b"discard".to_vec()));
    assert_eq!(receive(&d.checkpoint), 0);
    let pending = d.revoke();
    d.resume.send(64).unwrap();
    assert!(d.stamp("1-before", pending).last.is_none());
    assert_eq!(receive(&d.results), (1, Result::Revoked(0)));

    let second = Lease {
        auth_epoch: 2,
        ..FIRST
    };
    d.control(|ack| Control::Grant(second, ack));
    d.submit(2, second, Operation::Input(b"abDISCARD".to_vec()));
    d.submit(4, second, Operation::Input(b"stale".to_vec()));
    d.submit(5, second, Operation::Resize(fit(72, 20, (8, 16))));
    assert_eq!(receive(&d.checkpoint), 0);
    d.resume.send(2).unwrap();
    assert_eq!(receive(&d.checkpoint), 2);
    let pending = d.revoke();
    assert!(pending.1.try_recv().is_err());
    d.resume.send(64).unwrap();
    let partial = d.stamp("2-partial", pending);
    assert!(partial.last.is_some());
    assert_eq!(receive(&d.results), (2, Result::Revoked(2)));

    // The queued request has reached the real writer but has not yet
    // checked authority. Grant on that writer, then re-check both epochs.
    assert_eq!(receive(&d.checkpoint), 0);
    let third = Lease {
        control_epoch: 2,
        ..second
    };
    let (ack, ready) = mpsc::channel();
    d.control.send(Control::Grant(third, ack)).unwrap();
    d.resume.send(64).unwrap();
    receive(&ready);
    assert_eq!(receive(&d.results), (4, Result::Revoked(0)));
    d.next(5, Result::Revoked(0));
    eprintln!("R0d 4-regrant + 5-queued-resize share barrier 2");
    for (id, lease) in [
        (
            40,
            Lease {
                principal: 9,
                ..third
            },
        ),
        (
            41,
            Lease {
                auth_epoch: 1,
                ..third
            },
        ),
    ] {
        d.submit(id, lease, Operation::Input(b"stale".to_vec()));
        d.next(id, Result::Revoked(0));
    }

    d.control(|ack| Control::Policy(7, ack));
    assert!(
        d.pty
            .worker
            .probe
            .set(Route {
                queue: d.queue.clone(),
                lease: third,
                inputs: 6.into(),
                replies: 80.into(),
            })
            .is_ok()
    );
    let publication = reading::publish(&d);
    reading::user_input(&d);
    assert!(other.stamp("7-other", other.revoke()).last.is_none());
    d.submit(60, third, Operation::Resize(fit(84, 24, (8, 16))));
    d.next(60, Result::Resized(0));
    reading::try_user_input(&d);
    // Native child asks DA1, waits for it, then asks OSC 7501.
    for (id, expected) in [
        (80, alacritty_terminal::term::PRIMARY_DEVICE_ATTRIBUTES),
        (81, crate::term::status::REPLY),
    ] {
        d.next(id, Result::Written(expected.len()));
    }
    reading::check(&d, publication);
    d.submit(9, third, Operation::Input(b"g".to_vec()));
    d.next(9, Result::Written(1));
    assert!(
        d.stamp("6-policy+7-isolation+8-protocol+9-final", d.revoke())
            .last
            .is_some()
    );
    d.control.send(Control::Stop).unwrap();
    assert!(
        matches!(d.pty.wait_for_shutdown(WAIT),Some(ShutdownOutcome::Exited(Some(status))) if status.success())
    );
    assert!(d.has("WRITER_FINAL"));
    native::finish(d.worker);

    other.control(|ack| Control::Grant(second, ack));
    native::blocked_stop(other, second);
}
