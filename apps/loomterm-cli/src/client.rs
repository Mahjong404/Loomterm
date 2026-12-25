use loom_core::{ErrorCode, LoomError, ProviderMode};
use loom_platform::{
    Probe, SafeStore, StartupGuard, endpoint,
    ipc::{Connection, Endpoint, ProcessIdentity},
    probe,
};
use loom_protocol::{Action, Hello, Request, Response, Result, VERSION, receive, send};
use serde_json::json;
use std::{
    path::Path,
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

fn launch(root: &Path) -> Result<ServiceProcess> {
    let exe = std::env::current_exe().map_err(|_| unavailable())?;
    let bin = exe.parent().ok_or_else(unavailable)?;
    let install = if bin.ends_with("bin") {
        bin.parent().ok_or_else(unavailable)?
    } else {
        bin
    };
    let service = install.join(format!("loomterm-service{}", std::env::consts::EXE_SUFFIX));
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
fn cold(root: &Path) -> Result<Connection> {
    if let Err(e) = probe(root)
        && e.code != ErrorCode::StartUnknown
    {
        return Err(e);
    }
    require_launcher(root)?;
    let _guard = StartupGuard::acquire(root, START)?;
    SafeStore::recover(root)?;
    // A pending copy transaction can invalidate the old launcher.
    require_launcher(root)?;
    if let Some(p) = probe(root)? {
        if p.active {
            return connect(&p);
        }
        if p.interrupted {
            return Err(unknown());
        }
        if p.policy.provider.mode != ProviderMode::Service {
            return Err(unavailable());
        }
    }
    let child = launch(root)?;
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
    let Some(p) = state else {
        return match action {
            Action::Status | Action::List => Ok(json!({"state":"uninitialized"})),
            _ => Err(unavailable()),
        };
    };
    require_launcher(root)?;
    if p.interrupted {
        return Err(unknown());
    }
    let env_id = p.identity.env_id;
    match action {
        Action::Status => {
            Ok(json!({"state":"stopped","env_id":env_id,"policy_error":p.policy_error}))
        }
        Action::List if !p.policy.access.cli_workspace_api => Err(denied()),
        Action::List => Ok(json!({"state":"stopped","env_id":env_id,"terminals":[]})),
        _ if action.target().is_some_and(|s| s.starts_with("t_")) => {
            Err(LoomError::new(ErrorCode::InstanceChanged, "instance_ended"))
        }
        _ => Err(unavailable()),
    }
}

pub fn call(root: &Path, action: Action) -> Response {
    let mut conn = if matches!(action, Action::New { .. }) {
        cold(root)?
    } else {
        match probe(root)? {
            Some(p) if p.active => connect(&p)?,
            p => return offline(root, p, action),
        }
    };
    conn.set_deadline(Instant::now() + START);
    let request = Request {
        request_id: Uuid::now_v7().to_string(),
        action,
    };
    // Never replay after writing the first request byte, even if the response is lost.
    send(&mut conn, &request)
        .and_then(|_| receive::<Response>(&mut conn))
        .map_err(|mut e| {
            e.request_id = Some(request.request_id);
            e
        })?
}
