#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]
#![forbid(unsafe_code)]

use gpui::{
    App, AppContext, TitlebarOptions, WindowBounds, WindowDecorations, WindowOptions, bounds, px,
    size,
};
use loom_client::RemoteBackend;
use loom_core::ProviderMode;
use loom_platform::{offline_policy, resolve_root};
use loom_protocol::{Action, Request};
use loom_provider::LocalBackend;
use loom_ui::WorkspaceView;
use serde_json::Value;
use std::sync::{Arc, Mutex, mpsc};

#[cfg(target_os = "linux")]
fn application() -> gpui::Application {
    gpui_platform::linux(gpui::WindowingModes::WAYLAND | gpui::WindowingModes::X11)
}

#[cfg(not(target_os = "linux"))]
fn application() -> gpui::Application {
    gpui_platform::application()
}

fn main() {
    application().run(|cx: &mut App| {
        let local_stop = Arc::new(Mutex::new(None::<mpsc::Sender<()>>));
        let quit_stop = local_stop.clone();
        cx.on_app_quit(move |_| {
            let quit_stop = quit_stop.clone();
            async move {
                if let Ok(mut stop) = quit_stop.lock()
                    && let Some(stop) = stop.take()
                {
                    let _ = stop.send(());
                }
            }
        })
        .detach();

        let options = WindowOptions {
            window_bounds: Some(WindowBounds::Windowed(bounds(
                gpui::point(px(80.0), px(80.0)),
                size(px(1440.0), px(900.0)),
            ))),
            window_min_size: Some(size(px(420.0), px(320.0))),
            titlebar: Some(TitlebarOptions {
                title: Some("Loomterm".into()),
                appears_transparent: true,
                traffic_light_position: None,
            }),
            window_decorations: Some(WindowDecorations::Client),
            ..Default::default()
        };
        let opening = cx.open_window(options, |window, cx| {
            window.set_app_id("io.loomterm.Loomterm");
            cx.new(|cx| WorkspaceView::new(window, cx))
        });
        let discovery = cx
            .background_executor()
            .spawn(async move { discover_terminal() });
        let lifetime = local_stop;
        cx.spawn(async move |cx| {
            let Ok(window) = opening.await else {
                return;
            };
            let Discovery {
                status,
                rows,
                stop,
                updates,
            } = discovery.await;
            if let Some(stop) = stop
                && let Ok(mut slot) = lifetime.lock()
            {
                *slot = Some(stop);
            }
            let _ = window.update(cx, |view, _, cx| {
                view.set_terminal_snapshot(status, rows, cx);
            });
            let Some(updates) = updates else {
                return;
            };
            loop {
                cx.background_executor()
                    .timer(std::time::Duration::from_millis(200))
                    .await;
                if let Ok(rows) = updates.try_recv() {
                    let _ = window.update(cx, |view, _, cx| {
                        view.set_terminal_snapshot("Service · live read view", rows, cx);
                    });
                }
            }
        })
        .detach();
    });
}

struct Discovery {
    status: String,
    rows: Vec<String>,
    stop: Option<mpsc::Sender<()>>,
    updates: Option<mpsc::Receiver<Vec<String>>>,
}

impl Discovery {
    fn stopped(status: impl Into<String>, rows: Vec<String>) -> Self {
        Self {
            status: status.into(),
            rows,
            stop: None,
            updates: None,
        }
    }
}

fn discover_terminal() -> Discovery {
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
        return start_local_provider(&root);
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
            let rows = serde_json::from_slice::<Value>(snapshot.bytes())
                .ok()
                .and_then(|value| value.get("rows").and_then(Value::as_array).cloned())
                .unwrap_or_default()
                .into_iter()
                .filter_map(|row| row.as_str().map(str::to_owned))
                .collect();
            let (stop, stopped) = mpsc::channel();
            let (publish, updates) = mpsc::channel();
            std::thread::spawn(move || run_service_view(backend, view_id, stopped, publish));
            Discovery {
                status: format!("Service · {target} · read view active"),
                rows,
                stop: Some(stop),
                updates: Some(updates),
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

fn start_local_provider(root: &std::path::Path) -> Discovery {
    let mut backend = match LocalBackend::open(root) {
        Ok(backend) => backend,
        Err(error) => {
            return Discovery::stopped(
                format!("Local provider unavailable · {}", error.detail),
                vec!["The local provider could not be opened.".into()],
            );
        }
    };
    let listing = backend.request(Request {
        request_id: "desktop-initial-list".into(),
        action: Action::List,
    });
    let target = listing
        .ok()
        .and_then(|value| value.get("terminals").and_then(Value::as_array).cloned())
        .and_then(|items| items.first().and_then(Value::as_str).map(str::to_owned));
    let (status, rows) = if let Some(target) = target {
        let tail = backend.request(Request {
            request_id: "desktop-initial-read".into(),
            action: Action::Read {
                target: target.clone(),
            },
        });
        let rows = tail
            .ok()
            .and_then(|value| value.get("tail").and_then(Value::as_str).map(str::to_owned))
            .map(|text| text.lines().map(str::to_owned).collect())
            .unwrap_or_default();
        (format!("Local · {target} · read view active"), rows)
    } else {
        (
            "Local · provider ready · no terminal is running".into(),
            vec!["Create a terminal with the Loomterm CLI.".into()],
        )
    };
    let (stop, stopped) = mpsc::channel();
    std::thread::spawn(move || run_local_provider(backend, stopped));
    Discovery {
        status,
        rows,
        stop: Some(stop),
        updates: None,
    }
}

fn run_service_view(
    backend: RemoteBackend,
    view_id: &'static str,
    stop: mpsc::Receiver<()>,
    updates: mpsc::Sender<Vec<String>>,
) {
    let mut previous = Vec::new();
    loop {
        if stop.try_recv().is_ok() {
            break;
        }
        if let Ok(snapshot) = backend.snapshot(view_id) {
            let rows = serde_json::from_slice::<Value>(snapshot.bytes())
                .ok()
                .and_then(|value| value.get("rows").and_then(Value::as_array).cloned())
                .unwrap_or_default()
                .into_iter()
                .filter_map(|row| row.as_str().map(str::to_owned))
                .collect::<Vec<_>>();
            if rows != previous {
                previous.clone_from(&rows);
                if updates.send(rows).is_err() {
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

fn run_local_provider(mut backend: LocalBackend, stop: mpsc::Receiver<()>) {
    loop {
        if stop.try_recv().is_ok() {
            break;
        }
        if backend.host().step().is_err() {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(2));
    }
    backend.close();
}
