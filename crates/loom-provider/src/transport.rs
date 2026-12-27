//! One transport worker per accepted connection. Never perform pipe writes
//! or snapshot serialization on the admission thread.
use super::*;
use crate::state::views::{Frame, Payload};
use loom_protocol::{Action, MediaRequest, send_chunks, send_media_header};
use std::{
    io::{ErrorKind, Read},
    sync::atomic::{AtomicBool, Ordering},
};

#[derive(Clone)]
pub(crate) struct Lease {
    #[cfg(windows)]
    pub pid: u32,
    pub id: String,
    active: Arc<AtomicBool>,
}
impl Lease {
    pub fn new() -> Self {
        Self {
            #[cfg(windows)]
            pid: std::process::id(),
            id: Uuid::now_v7().to_string(),
            active: Arc::new(AtomicBool::new(true)),
        }
    }
    pub fn live(&self) -> bool {
        self.active.load(Ordering::Acquire)
    }
    pub fn revoke(&self) {
        self.active.store(false, Ordering::Release)
    }
}
struct Control(Lease);
impl Drop for Control {
    fn drop(&mut self) {
        self.0.revoke();
    }
}

pub(super) enum Pending {
    Control(
        Connection,
        Lease,
        Request,
        mpsc::Sender<(Connection, Response)>,
    ),
    Media(
        Connection,
        MediaRequest,
        mpsc::Sender<(Connection, Result<Frame>)>,
    ),
}
pub(crate) struct Reply {
    pub conn: Connection,
    pub lease: Lease,
    pub tx: mpsc::Sender<(Connection, Response)>,
}
impl Reply {
    pub fn finish(self, reply: Response) {
        let _ = self.tx.send((self.conn, reply));
    }
}
impl Pending {
    pub fn dispatch(self, state: &mut State) {
        match self {
            Self::Control(conn, lease, req, tx) => {
                let principal = state.principal(conn.peer());
                let reply = Reply { conn, lease, tx };
                state.remote(principal, req, reply);
            }
            Self::Media(conn, req, tx) => {
                let frame = conn
                    .peer()
                    .ok_or_else(|| LoomError::new(ErrorCode::AccessDenied, "unknown_peer"))
                    .and_then(|peer| state.media(peer, req));
                let _ = tx.send((conn, frame));
            }
        }
    }
}
fn disconnected() -> LoomError {
    LoomError::new(ErrorCode::DeliveryUnknown, "transport_closed")
}
fn complete(mut conn: Connection) {
    conn.set_deadline(Instant::now() + Duration::from_millis(500));
    let _ = conn.finish_response();
}
pub(super) struct Inbox {
    pub tx: mpsc::SyncSender<Pending>,
    #[cfg(windows)]
    pub wake: std::task::Waker,
}

impl Inbox {
    fn send(&self, request: Pending) -> Result<()> {
        self.tx.send(request).map_err(|_| disconnected())?;
        #[cfg(windows)]
        self.wake.wake_by_ref();
        Ok(())
    }
}

fn transfer(conn: Connection, request: MediaRequest, queue: &Inbox) -> Result<()> {
    let (tx, rx) = mpsc::channel();
    queue.send(Pending::Media(conn, request, tx))?;
    let (mut conn, result) = rx
        .recv_timeout(Duration::from_secs(5))
        .map_err(|_| disconnected())?;
    conn.set_deadline(Instant::now() + Duration::from_secs(3));
    match result {
        Err(e) => send_media_header(&mut conn, &Err(e))?,
        Ok(mut frame) => {
            let encoded;
            let bytes = match &frame.payload {
                Payload::Pixels(p) => p.as_slice(),
                Payload::Grid(grid) => {
                    encoded = serde_json::to_vec(grid).map_err(|_| disconnected())?;
                    encoded.as_slice()
                }
            };
            let live = || frame.lease.live() && frame.current.load(Ordering::Acquire);
            if !live() {
                return Err(disconnected());
            }
            frame.header.total = bytes.len();
            send_media_header(&mut conn, &Ok(frame.header))?;
            send_chunks(&mut conn, bytes, live)?;
        }
    }
    complete(conn);
    Ok(())
}

// Only the idle first byte is retried. A partial frame must never be
// reinterpreted as the prefix of the next request after a timeout.
fn next(conn: &mut Connection, lease: &Lease, timeout: u64) -> Result<Request> {
    let until = Instant::now() + Duration::from_secs(timeout);
    let mut first = [0u8; 1];
    while lease.live() && Instant::now() < until {
        conn.set_deadline(Instant::now() + Duration::from_millis(35));
        match conn.read(&mut first) {
            Ok(1) => {
                conn.set_deadline(Instant::now() + Duration::from_secs(3));
                return receive(&mut first.as_slice().chain(conn));
            }
            Err(e) if e.kind() == ErrorKind::TimedOut => continue,
            _ => break,
        }
    }
    Err(disconnected())
}
pub(super) fn exchange(mut conn: Connection, hello: &Hello, queue: &Inbox) -> Result<()> {
    conn.set_deadline(Instant::now() + Duration::from_secs(3));
    let verified = match receive_open(&mut conn)? {
        Open::Control(h) => h.verify(hello).map(|_| hello),
        Open::Legacy => return reject_legacy(&mut conn),
        Open::Media(req) => return transfer(conn, req, queue),
    };
    send(&mut conn, &verified)?;
    if verified.is_ok() {
        #[cfg(windows)]
        let control = Control(Lease {
            pid: conn.peer().map_or(0, |p| p.identity().pid),
            ..Lease::new()
        });
        #[cfg(not(windows))]
        let control = Control(Lease::new());
        let mut persistent = false;
        loop {
            let request = next(&mut conn, &control.0, if persistent { 30 } else { 4 })?;
            let subscribe = matches!(
                request.action,
                Action::Layout
                    | Action::DesktopLease
                    | Action::Subscribe { .. }
                    | Action::AttachView { .. }
            );
            let (tx, rx) = mpsc::channel();
            queue.send(Pending::Control(conn, control.0.clone(), request, tx))?;
            let (connection, reply) = rx
                .recv_timeout(Duration::from_secs(10))
                .map_err(|_| disconnected())?;
            conn = connection;
            conn.set_deadline(Instant::now() + Duration::from_secs(3));
            send(&mut conn, &reply)?;
            persistent |= subscribe && reply.is_ok();
            if !persistent || !control.0.live() {
                break;
            }
        }
    }
    complete(conn);
    Ok(())
}
