//! Shared, single-owner admission loop. Transport workers never hold
//! a borrow into the terminal map or the storage transaction.
mod ids;
mod layout;
mod ledger;
mod state;
mod terminal;
use loom_core::{ErrorCode, LoomError, ProviderMode};
use loom_platform::{
    SafeStore, endpoint,
    ipc::{Connection, Endpoint, ProcessIdentity, Server},
};
use loom_protocol::{
    Hello, Open, Request, Response, Result, VERSION, receive, receive_open, reject_legacy, send,
};
pub use state::PolicyAuthSnapshot;
use state::State;
use std::{
    path::{Path, PathBuf},
    sync::{Arc, mpsc},
    thread,
    time::{Duration, Instant},
};
use uuid::Uuid;

pub struct ServiceHost(Host);
pub struct LocalBackend(Host);

pub struct Host {
    state: State,
    server: Option<Server>,
    hello: Hello,
    clients: Vec<thread::JoinHandle<()>>,
    queue: mpsc::SyncSender<Pending>,
    inbox: mpsc::Receiver<Pending>,
}

impl LocalBackend {
    pub fn open(root: &Path) -> Result<Self> {
        let _guard = loom_platform::StartupGuard::acquire(root, Duration::from_secs(5))?;
        Host::open(root, ProviderMode::Local).map(Self)
    }
    pub fn host(&mut self) -> &mut Host {
        &mut self.0
    }
    pub fn request(&mut self, req: Request) -> Response {
        self.0.state.connections = self.0.clients.len() + 1;
        self.0.state.local(req)
    }
    pub fn close(&mut self) {
        self.0.state.terminate();
    }
}
impl ServiceHost {
    pub fn open(root: &Path) -> Result<Self> {
        Host::open(root, ProviderMode::Service).map(Self)
    }
    pub fn host(&mut self) -> &mut Host {
        &mut self.0
    }
}

pub fn service_entry() -> std::process::ExitCode {
    entry(ProviderMode::Service)
}
pub fn local_entry() -> std::process::ExitCode {
    entry(ProviderMode::Local)
}
fn entry(mode: ProviderMode) -> std::process::ExitCode {
    match run(mode) {
        Ok(()) => std::process::ExitCode::SUCCESS,
        Err(err) => {
            eprintln!("{}", serde_json::to_string(&err).expect("machine error"));
            std::process::ExitCode::FAILURE
        }
    }
}

fn transport(_: std::io::Error) -> LoomError {
    LoomError::new(ErrorCode::ProviderUnavailable, "control_endpoint")
}

fn run(mode: ProviderMode) -> Result<()> {
    let args = std::env::args_os().skip(1).collect::<Vec<_>>();
    if args.len() == 1 && args[0] == "--launcher-identity" {
        // Print evidence for independent offline provisioning only. Never
        // write an enrollment from a CLI request or the online service.
        let id = ProcessIdentity::parent().map_err(transport)?;
        println!("{}", serde_json::json!(id));
        return Ok(());
    }
    if args.len() != 2 || args[0] != "--data-root" || args[1].is_empty() {
        return Err(LoomError::new(ErrorCode::Conflict, "missing_root"));
    }
    let root = loom_platform::resolve_root(Some(&PathBuf::from(&args[1])))?;
    match mode {
        ProviderMode::Local => LocalBackend::open(&root)?.host().run(),
        ProviderMode::Service => ServiceHost::open(&root)?.host().run(),
    }
}

impl Host {
    fn open(root: &Path, mode: ProviderMode) -> Result<Self> {
        loom_platform::launcher(root)?;
        let mut store = SafeStore::open(root)?;
        let owner = loom_platform::launcher(root)?;
        if store.running_instance().is_some() {
            return Err(LoomError::new(
                ErrorCode::StartUnknown,
                "interrupted_instance",
            ));
        }
        if store.policy().provider.mode != mode {
            return Err(LoomError::new(
                ErrorCode::ProviderUnavailable,
                "mode_mismatch",
            ));
        }
        let hello = Hello {
            version: VERSION,
            env_id: store.identity().env_id.clone(),
            instance_id: Uuid::now_v7().to_string(),
        };
        let server = Endpoint::new(&endpoint(store.identity()))
            .and_then(|e| e.bind())
            .map_err(transport)?;
        if !store.policy().recovery.restore_workspace_layout {
            store.save_workspace(&Default::default())?;
        }
        store.mark_running(&hello.instance_id)?;
        let (queue, inbox) = mpsc::sync_channel(MAX_CLIENTS);
        Ok(Self {
            server: Some(server),
            state: State::new(store, hello.clone(), owner),
            hello,
            clients: Vec::new(),
            queue,
            inbox,
        })
    }
    pub fn policy(&self) -> Arc<PolicyAuthSnapshot> {
        self.state.snapshot.load_full()
    }
    pub fn identity(&self) -> &Hello {
        &self.hello
    }
    #[cfg(test)]
    fn direct(&mut self, request: Request) -> Response {
        self.state.connections = self.clients.len() + 1;
        self.state.handle(loom_core::Principal::Owner, request)
    }
    pub fn terminate(&mut self) {
        self.state.terminate()
    }
    pub fn stopped(&self) -> bool {
        self.state.closed()
    }

    /// One bounded poll lets a local host interleave direct calls and IPC.
    pub fn step(&mut self) -> Result<()> {
        if self.stopped() {
            return Ok(());
        }
        self.clients.retain(|h| !h.is_finished());
        self.state.connections = self.clients.len();
        self.state.tick();
        if let Ok(pending) = self.inbox.try_recv() {
            let Pending {
                conn,
                request,
                return_to,
            } = pending;
            let principal = self.state.principal(conn.peer());
            let reply = self.state.handle(principal, request);
            let _ = return_to.send((conn, reply));
            return Ok(());
        }
        self.state.settle();
        if self.stopped() {
            self.server.take();
            return Ok(());
        }
        if self.clients.len() >= MAX_CLIENTS {
            thread::sleep(Duration::from_millis(2));
            return Ok(());
        }
        let timeout = if self.clients.is_empty() { 15 } else { 3 };
        let server = self.server.as_mut().expect("open provider");
        if let Some(conn) = server
            .accept(Instant::now() + Duration::from_millis(timeout))
            .map_err(transport)?
        {
            let hello = self.hello.clone();
            let queue = self.queue.clone();
            self.clients.push(thread::spawn(move || {
                let _ = exchange(conn, &hello, &queue);
            }));
        }
        Ok(())
    }
    pub fn run(&mut self) -> Result<()> {
        while !self.stopped() {
            self.step()?;
        }
        for worker in self.clients.drain(..) {
            let _ = worker.join();
        }
        Ok(())
    }
}

const MAX_CLIENTS: usize = 32;
struct Pending {
    conn: Connection,
    request: Request,
    return_to: mpsc::Sender<(Connection, Response)>,
}

fn exchange(mut conn: Connection, hello: &Hello, queue: &mpsc::SyncSender<Pending>) -> Result<()> {
    conn.set_deadline(Instant::now() + Duration::from_secs(4));
    let verified = match receive_open(&mut conn)? {
        Open::Control(h) => Ok(h),
        Open::Legacy => return reject_legacy(&mut conn),
        Open::Media(_) => {
            return loom_protocol::send_media_header(
                &mut conn,
                &Err(LoomError::new(ErrorCode::AccessDenied, "ticket_required")),
            );
        }
    }
    .and_then(|v| v.verify(hello))
    .map(|_| hello);
    send(&mut conn, &verified)?;
    if verified.is_ok() {
        let answer = match receive::<Request>(&mut conn) {
            Ok(request) => {
                let (return_to, client) = mpsc::channel();
                let disconnected =
                    || LoomError::new(ErrorCode::DeliveryUnknown, "service_unavailable");
                queue
                    .send(Pending {
                        conn,
                        request,
                        return_to,
                    })
                    .map_err(|_| disconnected())?;
                let (connection, reply) = client
                    .recv_timeout(Duration::from_secs(10))
                    .map_err(|_| disconnected())?;
                conn = connection;
                reply
            }
            Err(error) => Err(error),
        };
        conn.set_deadline(Instant::now() + Duration::from_secs(3));
        send(&mut conn, &answer)?;
    }
    conn.set_deadline(Instant::now() + Duration::from_secs(1));
    let _ = conn.finish_response();
    Ok(())
}

#[cfg(test)]
mod tests;
