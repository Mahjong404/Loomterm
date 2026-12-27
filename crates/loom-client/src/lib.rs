//! Discovery, launch arbitration and bounded remote terminal views.
#![forbid(unsafe_code)]
mod remote;
mod snapshot;
mod surface;
pub use remote::RemoteBackend;

use loom_core::{ErrorCode, LoomError, ProviderMode};
use loom_platform::{
    Probe, SafeStore, StartupGuard, endpoint,
    ipc::{Connection, Endpoint, ProcessIdentity},
    probe,
};
use loom_protocol::{Action, Hello, Request, Response, Result, VERSION, receive, send};
use serde_json::json;
use std::{
    path::{Path, PathBuf},
    time::{Duration, Instant},
};
use uuid::Uuid;
const START: Duration = Duration::from_secs(10);

fn unavailable() -> LoomError {
    LoomError::new(ErrorCode::ProviderUnavailable, "service_unavailable")
}
fn unknown() -> LoomError {
    LoomError::new(ErrorCode::StartUnknown, "service_unconfirmed")
}
fn denied() -> LoomError {
    LoomError::new(ErrorCode::AccessDenied, "unverified_parent")
}

// Offline bootstrap is restricted to direct children of the independently
// provisioned launcher. Live requests are always authorized again by Service.
fn require_launcher(root: &Path) -> Result<()> {
    let owner = loom_platform::launcher(root)?;
    if ProcessIdentity::parent().ok() != Some(owner) {
        return Err(denied());
    }
    Ok(())
}

pub fn confirm(root: &Path, copy: bool) -> Response {
    require_launcher(root)?;
    let _guard = StartupGuard::acquire(root, START)?;
    let store = if copy {
        SafeStore::confirm_copy(root)?
    } else {
        SafeStore::confirm_move(root)?
    };
    Ok(json!({"env_id":store.identity().env_id}))
}

#[cfg(windows)]
use loom_platform::service_process::ServiceProcess;
#[cfg(unix)]
type ServiceProcess = std::process::Child;

#[cfg(windows)]
fn installation() -> Result<PathBuf> {
    loom_platform::install::root().map_err(|_| unavailable())
}

#[cfg(unix)]
fn installation() -> Result<PathBuf> {
    let exe = std::env::current_exe().map_err(|_| unavailable())?;
    let bin = exe.parent().ok_or_else(unavailable)?;
    let install = if bin.ends_with("bin") && exe.file_stem().is_some_and(|s| s == "loomterm-cli") {
        bin.parent().ok_or_else(unavailable)?
    } else {
        bin
    };
    Ok(install.to_owned())
}

fn service_path() -> Result<PathBuf> {
    Ok(installation()?.join(format!("loomterm-service{}", std::env::consts::EXE_SUFFIX)))
}

fn launch(root: &Path, service: &Path) -> Result<ServiceProcess> {
    #[cfg(windows)]
    let child = ServiceProcess::spawn(
        service.as_os_str(),
        [std::ffi::OsStr::new("--data-root"), root.as_os_str()].into_iter(),
        0x08000000,
    );
    #[cfg(unix)]
    let child = {
        use std::os::unix::process::CommandExt;
        use std::process::{Command, Stdio};
        Command::new(service)
            .arg("--data-root")
            .arg(root)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .process_group(0)
            .spawn()
    };
    child.map_err(|_| unavailable())
}
fn connect(p: &Probe) -> Result<Connection> {
    let hello = Hello {
        version: VERSION,
        env_id: p.identity.env_id.clone(),
        instance_id: p.running_instance.clone().ok_or_else(unknown)?,
    };
    let mut conn = Endpoint::new(&endpoint(&p.identity))
        .map_err(|_| unknown())?
        .connect(Instant::now() + Duration::from_secs(2))
        .map_err(|e| {
            if e.kind() == std::io::ErrorKind::PermissionDenied {
                denied()
            } else {
                unknown()
            }
        })?;
    conn.set_deadline(Instant::now() + Duration::from_secs(3));
    send(&mut conn, &hello).map_err(|_| unknown())?;
    let reply: Result<Hello> = receive(&mut conn).map_err(|e| {
        if e.code == ErrorCode::DeliveryUnknown {
            unknown()
        } else {
            e
        }
    })?;
    hello.verify(&reply?)?;
    Ok(conn)
}
#[derive(Clone, Copy)]
enum Bootstrap {
    Desktop,
    Work,
    #[cfg(windows)]
    Relay,
}

impl Bootstrap {
    fn verify(self, root: &Path) -> Result<()> {
        match self {
            Self::Work => require_launcher(root),
            Self::Desktop => {
                let exe = std::env::current_exe().map_err(|_| denied())?;
                if exe.file_stem().is_some_and(|s| s == "loomterm-desktop") {
                    Ok(())
                } else {
                    Err(denied())
                }
            }
            #[cfg(windows)]
            // Relay admission is image-verified on both pipe ends. It never
            // enrolls a launcher or gains permission to run Owner operations.
            Self::Relay => Ok(()),
        }
    }
}

fn cold(root: &Path, source: Bootstrap) -> Result<Connection> {
    // An active host owns routing and authenticates its callers. Startup
    // arbitration and launcher enrollment only gate offline initialization.
    match probe(root) {
        Ok(Some(p)) if p.active && p.running_instance.is_some() => return connect(&p),
        Err(e) if e.code != ErrorCode::StartUnknown => return Err(e),
        _ => {}
    }
    source.verify(root)?;
    let _guard = StartupGuard::acquire(root, START)?;
    source.verify(root)?;
    SafeStore::recover(root)?;
    // A pending copy transaction can invalidate the old launcher.
    source.verify(root)?;
    let state = probe(root)?;
    if let Some(p) = &state {
        if p.active {
            return connect(p);
        }
        if p.interrupted {
            return Err(unknown());
        }
    }
    let mode = match &state {
        Some(p) => p.policy.provider.mode,
        None => loom_platform::offline_policy(root)?.0.provider.mode,
    };
    if mode != ProviderMode::Service {
        return Err(LoomError::new(
            ErrorCode::ProviderUnavailable,
            "local_offline",
        ));
    }
    let service = service_path()?;
    if !service.is_file() {
        return Err(LoomError::new(
            ErrorCode::ProviderUnavailable,
            "service_not_installed",
        ));
    }
    let child = launch(root, &service)?;
    #[cfg(unix)]
    let mut child = child;
    let deadline = Instant::now() + START;
    loop {
        match probe(root) {
            Ok(Some(p)) if p.active && p.running_instance.is_some() => return connect(&p),
            Err(e) if e.code != ErrorCode::StartUnknown => return Err(e),
            _ => {}
        }
        if child.try_wait().map_err(|_| unknown())?.is_some() {
            return Err(unavailable());
        }
        if Instant::now() >= deadline {
            return Err(unknown());
        }
        std::thread::sleep(Duration::from_millis(20));
    }
}

fn offline(root: &Path, state: Option<Probe>, action: Action) -> Response {
    let installed = service_path()?.is_file();
    let Some(p) = state else {
        return match action {
            Action::Status | Action::List | Action::ListPage { .. } => Ok(
                json!({"state":"uninitialized","service_installed":installed,"provider_mode":loom_platform::offline_policy(root)?.0.provider.mode}),
            ),
            _ => Err(unavailable()),
        };
    };
    require_launcher(root)?;
    if p.interrupted {
        return Err(unknown());
    }
    let env_id = p.identity.env_id;
    match action {
        Action::Status => Ok(
            json!({"state":"stopped","service_installed":installed,"provider_mode":p.policy.provider.mode,"env_id":env_id,"policy_error":p.policy_error}),
        ),
        Action::List | Action::ListPage { .. } if !p.policy.access.cli_workspace_api => {
            Err(denied())
        }
        Action::List | Action::ListPage { .. } => Ok(
            json!({"state":"stopped","service_installed":installed,"provider_mode":p.policy.provider.mode,"env_id":env_id,"terminals":[]}),
        ),
        _ if action.target().is_some_and(|s| s.starts_with("t_")) => {
            Err(LoomError::new(ErrorCode::InstanceChanged, "instance_ended"))
        }
        _ => Err(unavailable()),
    }
}

pub fn call(root: &Path, action: Action) -> Response {
    call_inner(root, action, None)
}

/// Submit an explicit business request ID. A call does not retry after
/// handing any bytes to the transport.
pub fn call_with_request_id(root: &Path, action: Action, request_id: &str) -> Response {
    if request_id.is_empty() || request_id.len() > 256 {
        return Err(LoomError::new(ErrorCode::Conflict, "invalid_request_id"));
    }
    call_inner(root, action, Some(request_id))
}

fn call_inner(root: &Path, action: Action, request_id: Option<&str>) -> Response {
    let mut conn = match &action {
        Action::New { .. } => cold(root, Bootstrap::Work)?,
        #[cfg(windows)]
        Action::Handoff { .. } => {
            let exe = std::env::current_exe().map_err(|_| denied())?;
            if !exe.ends_with("loomterm-handoff.exe") {
                return Err(denied());
            }
            let conn = cold(root, Bootstrap::Relay)?;
            if !conn.is_installed_host(&installation()?) {
                return Err(LoomError::new(
                    ErrorCode::AccessDenied,
                    "unverified_handoff_host",
                ));
            }
            conn
        }
        #[cfg(unix)]
        Action::Handoff { .. } => return Err(unavailable()),
        _ => match probe(root)? {
            Some(p) if p.active => connect(&p)?,
            state => return offline(root, state, action),
        },
    };
    // CLI verbs have no cached layout. Read a revision on this same
    // connection before sending the mutation, without replaying a write.
    let mut action = action;
    if let Some(rev) = action.layout_revision()
        && *rev == u64::MAX
    {
        *rev = request(&mut conn, Action::Layout)?["workspace"]["layout_rev"]
            .as_u64()
            .ok_or_else(unavailable)?;
    }
    request_inner(&mut conn, action, request_id)
}

fn request(conn: &mut Connection, action: Action) -> Response {
    request_inner(conn, action, None)
}

fn request_inner(conn: &mut Connection, action: Action, request_id: Option<&str>) -> Response {
    conn.set_deadline(Instant::now() + START);
    let request = Request {
        request_id: request_id.map_or_else(|| Uuid::now_v7().to_string(), str::to_owned),
        action,
    };
    // Never replay after writing the first request byte, even if the response is lost.
    send(conn, &request)
        .and_then(|_| receive::<Response>(conn))
        .map_err(|mut e| {
            e.request_id = Some(request.request_id);
            e
        })?
}

/// An already running Provider's control connection. Dropping the session
/// disconnects it and releases any connection-owned resources.
pub struct ControlSession {
    connection: Connection,
    instance_id: String,
}

impl ControlSession {
    pub fn connect(root: &Path) -> Result<Self> {
        let state = probe(root)?.ok_or_else(unavailable)?;
        if state.interrupted {
            return Err(unknown());
        }
        if !state.active {
            return Err(unavailable());
        }
        let connection = connect(&state)?;
        let instance_id = state.running_instance.ok_or_else(unknown)?;
        Ok(Self {
            connection,
            instance_id,
        })
    }

    pub fn instance_id(&self) -> &str {
        &self.instance_id
    }

    pub fn request(&mut self, action: Action) -> Response {
        request(&mut self.connection, action)
    }
}

#[cfg(test)]
mod tests;
