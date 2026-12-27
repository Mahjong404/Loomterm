//! Shared, single-owner admission loop. Transport workers never hold
//! a borrow into the terminal map or the storage transaction.
mod surface;
mod transport;
pub use state::views::{LocalFrame, LocalImage};
use transport::{Lease, Pending, exchange};
#[cfg(windows)]
mod handoff;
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
    #[cfg(windows)]
    updates: Option<loom_platform::install::UpdateListener>,
    signal: Option<loom_platform::shutdown::Shutdown>,
    state: State,
    local: Lease,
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
        self.0.state.local(&self.0.local, req)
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

/// Verify the terminal parser in memory before any environment discovery.
#[cfg(windows)]
pub fn health_check() -> Result<()> {
    use alacritty_terminal::{
        Term,
        event::VoidListener,
        index::{Column, Line},
        term::{Config, test::TermSize},
        vte::ansi::Processor,
    };
    let mut term = Term::new(Config::default(), &TermSize::new(12, 3), VoidListener);
    let mut parser: Processor = Processor::new();
    parser.advance(&mut term, b"\x1b[2;3HOK");
    let row = &term.grid()[Line(1)];
    if row[Column(2)].c != 'O' || row[Column(3)].c != 'K' {
        return Err(LoomError::new(
            ErrorCode::ProviderUnavailable,
            "parser_self_test",
        ));
    }
    Ok(())
}

fn run(mode: ProviderMode) -> Result<()> {
    let args = std::env::args_os().skip(1).collect::<Vec<_>>();
    #[cfg(windows)]
    if args.len() == 1 && args[0] == "--loom-health" {
        return health_check();
    }
    #[cfg(windows)]
    loom_platform::install::admit()
        .map_err(|_| LoomError::new(ErrorCode::Busy, "installation_unavailable"))?;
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
        let mut store = SafeStore::open(root)?;
        // Enrollment only authenticates external CLI children. In its absence
        // the OS-verified Desktop remains usable and no launcher is trusted.
        let owner = loom_platform::launcher(root).ok();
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
        #[cfg(windows)]
        let updates = loom_platform::install::UpdateListener::start().map_err(transport)?;
        if !store.policy().recovery.restore_workspace_layout {
            store.save_workspace(&Default::default())?;
        }
        store.mark_running(&hello.instance_id)?;
        let (queue, inbox) = mpsc::sync_channel(MAX_CLIENTS);
        Ok(Self {
            #[cfg(windows)]
            updates,
            signal: None,
            server: Some(server),
            local: Lease::new(),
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
        #[cfg(windows)]
        if let Some(req) = self.updates.as_ref().and_then(|listener| listener.poll()) {
            self.state.coordinate_install(req);
        }
        if let Some(signal) = &self.signal {
            self.state.sync_tray(signal);
        }
        if let Ok(pending) = self.inbox.try_recv() {
            pending.dispatch(&mut self.state);
            return Ok(());
        }
        self.state.settle();
        if self.stopped() {
            self.state.revoke_all();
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
            let queue = transport::Inbox {
                tx: self.queue.clone(),
                #[cfg(windows)]
                wake: server.inbox_waker(),
            };
            self.clients.push(thread::spawn(move || {
                let _ = exchange(conn, &hello, &queue);
            }));
        }
        Ok(())
    }
    pub fn run(&mut self) -> Result<()> {
        self.signal = if self.state.mode == ProviderMode::Service {
            Some(
                loom_platform::shutdown::Shutdown::for_root(
                    &self.state.store.identity().last_known_path,
                )
                .map_err(transport)?,
            )
        } else {
            None
        };
        let mut shutting_down = false;
        let local_deadline = (self.state.mode == ProviderMode::Local && self.state.terminating())
            .then(|| Instant::now() + Duration::from_secs(12));
        let mut outcome = Ok(());
        while !self.stopped() {
            if !shutting_down && self.signal.as_ref().is_some_and(|s| s.requested()) {
                shutting_down = true;
                self.terminate();
            }
            if local_deadline.is_some_and(|deadline| Instant::now() >= deadline) {
                // Keep the running marker. Recovery must distinguish this from a clean stop.
                outcome = Err(LoomError::new(
                    ErrorCode::ProviderStopping,
                    "local_drain_timeout",
                ));
                break;
            }
            if let Err(error) = self.step() {
                outcome = Err(error);
                break;
            }
        }
        self.state.revoke_all();
        self.server.take();
        // Disconnect outstanding RPC reply waiters before joining workers.
        self.inbox = mpsc::sync_channel(0).1;
        if let Some(s) = self.signal.take() {
            s.complete();
        }
        for worker in self.clients.drain(..) {
            let _ = worker.join();
        }
        outcome
    }
}

const MAX_CLIENTS: usize = 32;
#[cfg(test)]
mod tests;
