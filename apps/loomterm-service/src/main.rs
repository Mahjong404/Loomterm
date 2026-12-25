//! One exclusive provider. Bounded workers perform transport I/O.
mod ledger;
mod state;
mod terminal;

use loom_core::{ErrorCode, LoomError, ProviderMode};
use loom_platform::{
    SafeStore, endpoint,
    ipc::{Connection, Endpoint, ProcessIdentity},
};
use loom_protocol::{Hello, Request, Response, Result, VERSION, receive, send};
use state::State;
use std::{
    path::PathBuf,
    sync::mpsc,
    thread,
    time::{Duration, Instant},
};
use uuid::Uuid;

fn main() -> std::process::ExitCode {
    match run() {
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

fn run() -> Result<()> {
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
    loom_platform::launcher(&root)?;
    let mut store = SafeStore::open(&root)?;
    let owner = loom_platform::launcher(&root)?;
    if store.running_instance().is_some() {
        return Err(LoomError::new(
            ErrorCode::StartUnknown,
            "interrupted_instance",
        ));
    }
    if store.policy().provider.mode != ProviderMode::Service {
        return Err(LoomError::new(ErrorCode::ProviderUnavailable, "local_mode"));
    }
    let hello = Hello {
        version: VERSION,
        env_id: store.identity().env_id.clone(),
        instance_id: Uuid::now_v7().to_string(),
    };
    let mut server = Endpoint::new(&endpoint(store.identity()))
        .and_then(|e| e.bind())
        .map_err(transport)?;
    store.mark_running(&hello.instance_id)?;
    let mut state = State::new(store, hello.clone(), owner);
    // State is owned only by the admission loop. No mutex spans storage,
    // process creation or socket I/O. A worker carries at most one request.
    let (queue, inbox) = mpsc::sync_channel::<Pending>(MAX_CLIENTS);
    thread::scope(|scope| -> Result<()> {
        let mut clients: Vec<thread::ScopedJoinHandle<'_, ()>> = Vec::new();
        loop {
            clients.retain(|t| !t.is_finished());
            state.connections = clients.len();
            state.tick();
            if state.draining {
                break;
            }
            if let Ok(pending) = inbox.try_recv() {
                let Pending {
                    conn,
                    request,
                    return_to,
                } = pending;
                let reply = state.handle(conn.peer(), request);
                let _ = return_to.send((conn, reply));
                continue;
            }
            if clients.len() >= MAX_CLIENTS {
                thread::sleep(Duration::from_millis(2));
                continue;
            }
            let timeout = if clients.is_empty() { 25 } else { 5 };
            if let Some(conn) = server
                .accept(Instant::now() + Duration::from_millis(timeout))
                .map_err(transport)?
            {
                clients.push(scope.spawn(|| {
                    let _ = exchange(conn, &hello, &queue);
                }));
            }
        }
        Ok(())
    })?;
    drop(server);
    state.store.mark_stopped()
}

const MAX_CLIENTS: usize = 32;
struct Pending {
    conn: Connection,
    request: Request,
    return_to: mpsc::Sender<(Connection, Response)>,
}

fn exchange(mut conn: Connection, hello: &Hello, queue: &mpsc::SyncSender<Pending>) -> Result<()> {
    conn.set_deadline(Instant::now() + Duration::from_secs(4));
    let verified = receive::<Hello>(&mut conn)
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
