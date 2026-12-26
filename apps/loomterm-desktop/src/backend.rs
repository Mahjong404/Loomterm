use loom_client::RemoteBackend;
use loom_core::ProviderMode;
use loom_platform::{offline_policy, resolve_root};
use loom_protocol::{Action, Request};
use loom_provider::LocalBackend;
use loom_ui::{TerminalGrid, TerminalInput};
use serde_json::Value;
use std::sync::{
    atomic::{AtomicU64, Ordering},
    mpsc,
};

static LOCAL_REQUEST_ID: AtomicU64 = AtomicU64::new(1);

pub(crate) struct Discovery {
    pub(crate) status: String,
    pub(crate) terminal: TerminalGrid,
    pub(crate) stop: Option<mpsc::Sender<()>>,
    pub(crate) updates: Option<mpsc::Receiver<TerminalGrid>>,
    pub(crate) input: Option<mpsc::Sender<TerminalInput>>,
}

impl Discovery {
    fn stopped(status: impl Into<String>, rows: Vec<String>) -> Self {
        Self {
            status: status.into(),
            terminal: TerminalGrid {
                rows,
                ..Default::default()
            },
            stop: None,
            updates: None,
            input: None,
        }
    }
}

pub(crate) fn discover_terminal(handoff_launch: bool) -> Discovery {
    let root = match resolve_root(None) {
        Ok(root) => root,
        Err(error) => {
            return Discovery::stopped(format!("Data root unavailable · {error}"), vec![]);
        }
    };
    let policy = match offline_policy(&root) {
        Ok(policy) => policy,
        Err(error) => {
            return Discovery::stopped(
                format!("Policy unavailable · {}", error.detail),
                vec!["The provider policy was not changed.".into()],
            );
        }
    };
    if policy.provider.mode == ProviderMode::Local {
        return start_local_provider(&root, handoff_launch);
    }
    let listing = match loom_client::call(&root, Action::List) {
        Ok(listing) => listing,
        Err(error) => {
            return Discovery::stopped(
                format!("Provider unavailable · {}", error.detail),
                vec!["No active terminal view is available.".into()],
            );
        }
    };
    let Some(target) = listing
        .get("terminals")
        .and_then(Value::as_array)
        .and_then(|items| items.first())
        .and_then(Value::as_str)
        .map(str::to_owned)
    else {
        return Discovery::stopped(
            "Provider connected · no terminal is running",
            vec!["Create a terminal with the Loomterm CLI.".into()],
        );
    };
    let backend = match RemoteBackend::connect(&root) {
        Ok(backend) => backend,
        Err(error) => {
            return Discovery::stopped(
                format!("Provider connected · view unavailable · {}", error.detail),
                vec![],
            );
        }
    };
    let view_id = "loomterm-desktop-main";
    if let Err(error) = backend.subscribe(&target, view_id, true) {
        return Discovery::stopped(
            format!("Terminal {target} · view denied · {}", error.detail),
            vec![],
        );
    }
    match backend.snapshot(view_id) {
        Ok(snapshot) => {
            let terminal = parse_remote_snapshot(snapshot.bytes());
            let (stop, stopped) = mpsc::channel();
            let (publish, updates) = mpsc::channel();
            let (send_input, receive_input) = mpsc::channel();
            let input_target = target.clone();
            std::thread::spawn(move || {
                run_service_view(
                    backend,
                    input_target,
                    view_id,
                    stopped,
                    receive_input,
                    publish,
                )
            });
            Discovery {
                status: format!("Service · {target} · read view active"),
                terminal,
                stop: Some(stop),
                updates: Some(updates),
                input: Some(send_input),
            }
        }
        Err(error) => Discovery::stopped(
            format!(
                "Terminal {target} · snapshot unavailable · {}",
                error.detail
            ),
            vec![],
        ),
    }
}

fn start_local_provider(root: &std::path::Path, handoff_launch: bool) -> Discovery {
    let mut backend = match LocalBackend::open(root) {
        Ok(backend) => backend,
        Err(error) => {
            return Discovery::stopped(
                format!("Local provider unavailable · {}", error.detail),
                vec!["The local provider could not be opened.".into()],
            );
        }
    };
    if handoff_launch {
        let _ = backend.request(Request {
            request_id: "desktop-handoff-launch".into(),
            action: Action::New {
                argv: Vec::new(),
                cwd: root.to_path_buf(),
                background: false,
            },
        });
    }
    let listing = backend.request(Request {
        request_id: "desktop-initial-list".into(),
        action: Action::List,
    });
    let target = listing
        .ok()
        .and_then(|value| value.get("terminals").and_then(Value::as_array).cloned())
        .and_then(|items| items.first().and_then(Value::as_str).map(str::to_owned));
    let view_id = "loomterm-desktop-main";
    let (status, terminal) = if let Some(target) = target.as_ref() {
        let subscribed = backend.request(Request {
            request_id: "desktop-subscribe".into(),
            action: Action::Subscribe {
                target: target.clone(),
                view_id: view_id.into(),
                control: true,
            },
        });
        if subscribed.is_err() {
            return Discovery::stopped(
                format!("Local · {target} · view subscription denied"),
                vec![],
            );
        }
        let terminal = backend
            .snapshot(view_id)
            .map(|snapshot| TerminalGrid {
                rows: snapshot.rows.clone(),
                cursor: snapshot.cursor,
                columns: snapshot.columns,
                lines: snapshot.lines,
            })
            .unwrap_or_default();
        (format!("Local · {target} · view active"), terminal)
    } else {
        (
            "Local · provider ready · no terminal is running".into(),
            TerminalGrid {
                rows: vec!["Create a terminal with the Loomterm CLI.".into()],
                ..Default::default()
            },
        )
    };
    let (stop, stopped) = mpsc::channel();
    let (publish, updates) = mpsc::channel();
    let (send_input, receive_input) = mpsc::channel();
    let input_target = target;
    std::thread::spawn(move || {
        run_local_provider(
            backend,
            input_target,
            view_id,
            stopped,
            receive_input,
            publish,
        )
    });
    Discovery {
        status,
        terminal,
        stop: Some(stop),
        updates: Some(updates),
        input: Some(send_input),
    }
}

fn run_service_view(
    backend: RemoteBackend,
    target: String,
    view_id: &'static str,
    stop: mpsc::Receiver<()>,
    input: mpsc::Receiver<TerminalInput>,
    updates: mpsc::Sender<TerminalGrid>,
) {
    let mut previous = TerminalGrid::default();
    let mut last_extent = None;
    loop {
        if stop.try_recv().is_ok() {
            break;
        }
        for command in input.try_iter() {
            if let TerminalInput::Resize(extent) = &command {
                if last_extent == Some(*extent) {
                    continue;
                }
                last_extent = Some(*extent);
            }
            let action = match command {
                TerminalInput::Key { key, modifiers } => Action::Key {
                    target: target.clone(),
                    view_id: view_id.into(),
                    key,
                    modifiers,
                },
                TerminalInput::Resize(extent) => Action::Resize {
                    target: target.clone(),
                    view_id: view_id.into(),
                    columns: extent.columns,
                    rows: extent.rows,
                },
            };
            let _ = backend.request(action);
        }
        if let Ok(snapshot) = backend.snapshot(view_id) {
            let terminal = parse_remote_snapshot(snapshot.bytes());
            if terminal != previous {
                previous.clone_from(&terminal);
                if updates.send(terminal).is_err() {
                    break;
                }
            }
        } else {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(250));
    }
    let _ = backend.unsubscribe(view_id);
}

fn parse_remote_snapshot(bytes: &[u8]) -> TerminalGrid {
    let Ok(value) = serde_json::from_slice::<Value>(bytes) else {
        return TerminalGrid::default();
    };
    let rows = value
        .get("rows")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .map(str::to_owned)
        .collect();
    let cursor = value
        .get("cursor")
        .and_then(Value::as_array)
        .and_then(|pair| {
            Some((
                pair.first()?.as_u64()? as usize,
                pair.get(1)?.as_u64()? as usize,
            ))
        });
    TerminalGrid {
        rows,
        cursor,
        columns: value
            .get("columns")
            .and_then(Value::as_u64)
            .unwrap_or_default() as usize,
        lines: value
            .get("lines")
            .and_then(Value::as_u64)
            .unwrap_or_default() as usize,
    }
}

fn run_local_provider(
    mut backend: LocalBackend,
    target: Option<String>,
    view_id: &'static str,
    stop: mpsc::Receiver<()>,
    input: mpsc::Receiver<TerminalInput>,
    updates: mpsc::Sender<TerminalGrid>,
) {
    let mut last_publish = std::time::Instant::now();
    let mut last_extent = None;
    loop {
        if stop.try_recv().is_ok() {
            break;
        }
        for command in input.try_iter() {
            if let TerminalInput::Resize(extent) = &command {
                if last_extent == Some(*extent) {
                    continue;
                }
                last_extent = Some(*extent);
            }
            let Some(target) = &target else {
                continue;
            };
            let action = match command {
                TerminalInput::Key { key, modifiers } => Action::Key {
                    target: target.clone(),
                    view_id: view_id.into(),
                    key,
                    modifiers,
                },
                TerminalInput::Resize(extent) => Action::Resize {
                    target: target.clone(),
                    view_id: view_id.into(),
                    columns: extent.columns,
                    rows: extent.rows,
                },
            };
            let _ = backend.request(Request {
                request_id: format!(
                    "desktop-local-{}",
                    LOCAL_REQUEST_ID.fetch_add(1, Ordering::Relaxed)
                ),
                action,
            });
        }
        if backend.host().step().is_err() {
            break;
        }
        if last_publish.elapsed() >= std::time::Duration::from_millis(100) {
            if let Ok(snapshot) = backend.snapshot(view_id) {
                let terminal = TerminalGrid {
                    rows: snapshot.rows.clone(),
                    cursor: snapshot.cursor,
                    columns: snapshot.columns,
                    lines: snapshot.lines,
                };
                if updates.send(terminal).is_err() {
                    break;
                }
            }
            last_publish = std::time::Instant::now();
        }
        std::thread::sleep(std::time::Duration::from_millis(2));
    }
    backend.close();
}
