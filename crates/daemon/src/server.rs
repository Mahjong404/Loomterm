use std::{
    fmt::Write as _,
    io,
    path::PathBuf,
    sync::mpsc::{self, Receiver, Sender, SyncSender},
    thread::{self, Scope},
    time::{Duration, Instant},
};

use anyhow::Context;

use crate::{
    REQUEST_TIME,
    platform::{Accept, Connection, Endpoint, Server, WakeHandle},
    protocol::{self, Instance, Phase, Reply, Request, Response},
    registry::{Registry, bounded},
};

#[cfg(all(test, windows))]
mod supervised_tests;

pub(crate) const STOP_TIME: Duration = Duration::from_secs(10);
const MAX_CLIENTS: usize = 8;

struct Stop {
    reply: SyncSender<Reply>,
    deadline: Instant,
}

enum Message {
    Request(Request, SyncSender<Reply>),
    Closed,
}

struct Clients {
    active: usize,
    wake: WakeHandle,
    outgoing: Sender<Message>,
    incoming: Receiver<Message>,
}

struct Client {
    wake: WakeHandle,
    messages: Sender<Message>,
    instance: Instance,
}

pub(crate) fn run(
    endpoint: &Endpoint,
    integration_dir: PathBuf,
    idle: Duration,
) -> anyhow::Result<()> {
    let mut listener = match endpoint.bind() {
        Ok(listener) => listener,
        Err(error) if error.kind() == io::ErrorKind::AddrInUse => return Ok(()),
        Err(error) => return Err(error).context("bind Daemon endpoint"),
    };
    let instance = identity()?;
    let registry = Registry::new(instance.id.clone(), listener.wake_handle(), integration_dir);
    thread::scope(|scope| serve(scope, &mut listener, instance, registry, idle))
}

fn serve<'scope>(
    scope: &'scope Scope<'scope, '_>,
    listener: &mut Server,
    instance: Instance,
    mut registry: Registry,
    idle: Duration,
) -> anyhow::Result<()> {
    let mut clients = Clients::new(listener.wake_handle());
    let mut idle_deadline = Some(Instant::now() + idle);
    let mut stopping = false;
    let mut current_stop: Option<Stop> = None;
    let mut cleanup_error = None;

    loop {
        let failure = registry.finish_completed();
        if stopping && let Some(failure) = failure {
            cleanup_error.get_or_insert(failure);
        }
        let now = Instant::now();
        if stopping && registry.len() == 0 {
            if let Some(stop) = current_stop.take() {
                let reply = match cleanup_error {
                    Some(message) => Reply::Error { message },
                    None => Reply::Status {
                        phase: Phase::Stopped,
                        terminals: 0,
                    },
                };
                let _ = stop.reply.send(reply);
            }
            return Ok(());
        }
        if current_stop
            .as_ref()
            .is_some_and(|stop| stop.deadline <= now)
        {
            let stop = current_stop.take().unwrap();
            let _ = stop
                .reply
                .send(error("Daemon is still reclaiming Terminal resources"));
        }

        while let Ok(message) = clients.incoming.try_recv() {
            let (request, response) = match message {
                Message::Request(request, response) => (request, response),
                Message::Closed => {
                    clients.active -= 1;
                    continue;
                }
            };
            let reply = match request {
                Request::Status => Reply::Status {
                    phase: if stopping {
                        Phase::Stopping
                    } else {
                        Phase::Ready
                    },
                    terminals: registry.len(),
                },
                Request::Create { .. } if stopping => error("Daemon is stopping"),
                Request::Create { cwd, program } => terminal(registry.create(cwd, &program)),
                Request::Inspect { terminal: id } => terminal(registry.inspect(&id)),
                Request::Close { terminal: id } => terminal(registry.close(&id)),
                Request::Stop if current_stop.is_some() => error("Daemon stop already in progress"),
                Request::Stop => {
                    stopping = true;
                    idle_deadline = None;
                    registry.stop_all();
                    current_stop = Some(Stop {
                        reply: response,
                        deadline: Instant::now() + STOP_TIME,
                    });
                    continue;
                }
            };
            let _ = response.send(reply);
        }

        if stopping && registry.len() == 0 {
            continue;
        }
        if !stopping {
            if registry.len() == 0 && clients.active == 0 {
                idle_deadline.get_or_insert_with(|| Instant::now() + idle);
            } else {
                idle_deadline = None;
            }
        }
        let deadline = if stopping {
            current_stop.as_ref().map(|stop| stop.deadline)
        } else {
            idle_deadline
        };
        let connection = match listener.accept(deadline, clients.active < MAX_CLIENTS) {
            Ok(connection) => connection,
            Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
            Err(error) => {
                if let Some(stop) = current_stop.take() {
                    let _ = stop.reply.send(Reply::Error {
                        message: format!("Daemon listener failed during shutdown: {error}"),
                    });
                }
                registry.stop_all();
                registry
                    .wait_after_endpoint_loss(STOP_TIME)
                    .context("Terminal cleanup after losing the Daemon endpoint")?;
                return Err(error).context("accept Daemon connection");
            }
        };
        match connection {
            Accept::Connection(connection) => {
                clients.start(scope, connection, &instance);
                idle_deadline = None;
            }
            Accept::TimedOut if !stopping => return Ok(()),
            Accept::TimedOut | Accept::Woken => (),
        }
    }
}

impl Clients {
    fn new(wake: WakeHandle) -> Self {
        let (outgoing, incoming) = mpsc::channel();
        Self {
            active: 0,
            wake,
            outgoing,
            incoming,
        }
    }

    fn start<'scope>(
        &mut self,
        scope: &'scope Scope<'scope, '_>,
        connection: Connection,
        instance: &Instance,
    ) {
        let client = Client {
            wake: self.wake.clone(),
            messages: self.outgoing.clone(),
            instance: instance.clone(),
        };
        self.active += 1;
        let _ = thread::Builder::new()
            .name("loomterm-control".into())
            .spawn_scoped(scope, move || client.serve(connection));
    }
}

impl Client {
    fn serve(self, mut connection: Connection) {
        connection.set_deadline(Instant::now() + REQUEST_TIME);
        if let Ok(request) = protocol::read(&mut connection) {
            let (response, reply) = mpsc::sync_channel(1);
            self.send(Message::Request(request, response));
            if let Ok(reply) = reply.recv_timeout(STOP_TIME + REQUEST_TIME) {
                respond(connection, &self.instance, reply);
            }
        }
    }

    fn send(&self, message: Message) {
        if self.messages.send(message).is_ok() {
            self.wake.wake();
        }
    }
}

impl Drop for Client {
    fn drop(&mut self) {
        self.send(Message::Closed);
    }
}

fn respond(mut connection: Connection, instance: &Instance, reply: Reply) {
    connection.set_deadline(Instant::now() + REQUEST_TIME);
    let response = Response {
        instance: instance.clone(),
        reply,
    };
    if protocol::write(&mut connection, &response).is_ok() {
        let _ = connection.finish_response();
    }
}

fn terminal(result: anyhow::Result<protocol::TerminalStatus>) -> Reply {
    match result {
        Ok(status) => Reply::Terminal { status },
        Err(cause) => error(format!("{cause:#}")),
    }
}

fn error(message: impl Into<String>) -> Reply {
    Reply::Error {
        message: bounded(message.into(), 1024),
    }
}

fn identity() -> anyhow::Result<Instance> {
    let mut nonce = [0_u8; 16];
    getrandom::fill(&mut nonce)
        .map_err(|error| anyhow::anyhow!("create Daemon identity: {error}"))?;
    let mut id = String::with_capacity(nonce.len() * 2);
    for byte in nonce {
        write!(id, "{byte:02x}").expect("writing a String is infallible");
    }
    Ok(Instance {
        id,
        pid: std::process::id(),
        lifecycle: crate::platform::lifecycle(false)?,
    })
}

#[cfg(test)]
mod tests {
    use std::{
        fs,
        io::Write as _,
        path::{Path, PathBuf},
    };

    use super::*;
    use crate::{exchange, retry, unavailable};

    #[test]
    fn a_stalled_control_client_does_not_block_status_or_stop() {
        let root = TestDirectory::new();
        let endpoint = Endpoint::new(&root.0).unwrap();
        thread::scope(|scope| {
            let server = scope.spawn(|| {
                run(
                    &endpoint,
                    root.0.join("integration"),
                    Duration::from_secs(3),
                )
                .unwrap();
            });
            let deadline = Instant::now() + REQUEST_TIME;
            let mut stalled = loop {
                match endpoint.connect(deadline) {
                    Ok(connection) => break connection,
                    Err(error) if unavailable(&error) => retry(deadline).unwrap(),
                    Err(error) => panic!("control endpoint: {error}"),
                }
            };
            stalled.write_all(&[0]).unwrap();

            let response_time = REQUEST_TIME / 2;
            let ready =
                exchange(&endpoint, &Request::Status, Instant::now() + response_time).unwrap();
            assert!(matches!(
                ready.reply,
                Reply::Status {
                    phase: Phase::Ready,
                    terminals: 0
                }
            ));
            let stopped =
                exchange(&endpoint, &Request::Stop, Instant::now() + response_time).unwrap();
            assert_eq!(ready.instance.id, stopped.instance.id);
            assert!(matches!(
                stopped.reply,
                Reply::Status {
                    phase: Phase::Stopped,
                    terminals: 0
                }
            ));

            drop(stalled);
            server.join().unwrap();
        });
    }

    struct TestDirectory(PathBuf);

    impl TestDirectory {
        fn new() -> Self {
            let id = identity().unwrap().id;
            Self(std::env::temp_dir().join(format!("ld-{}", &id[..12])))
        }
    }

    impl Drop for TestDirectory {
        fn drop(&mut self) {
            let path: &Path = &self.0;
            let _ = fs::remove_dir_all(path);
        }
    }
}
