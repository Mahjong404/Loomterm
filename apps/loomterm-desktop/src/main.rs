#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]
#![forbid(unsafe_code)]
mod backend;
use gpui::{
    App, AppContext, TitlebarOptions, WindowBounds, WindowDecorations, WindowOptions, bounds, px,
    size,
};
use loom_protocol::Action;
use loom_ui::{TerminalGrid, TerminalInput, WorkspaceView};
use std::{sync::mpsc, time::Duration};

#[cfg(target_os = "linux")]
fn application() -> gpui::Application {
    gpui_platform::linux(gpui::WindowingModes::WAYLAND | gpui::WindowingModes::X11)
}
#[cfg(not(target_os = "linux"))]
fn application() -> gpui::Application {
    gpui_platform::application()
}

fn main() {
    let (input, events) = mpsc::channel();
    let (publish, updates) = async_channel::bounded(1);
    let worker = std::thread::spawn(move || {
        let root = loom_platform::resolve_root(None)?;
        let mut host = backend::Backend::open(&root)?;
        let mode = if matches!(host, backend::Backend::Local(_)) {
            "Local"
        } else {
            "Service"
        };
        let mut cursor = None;
        let mut key = None;
        let mut extent = None;
        let mut dirty = true;
        let mut changed = true;
        while host.step()? && !publish.is_closed() {
            if changed {
                let layout = host.request(Action::Layout)?;
                let target = layout["metadata"].as_object().and_then(|m| m.keys().next());
                if target != key.as_ref().map(|k: &loom_api::ViewKey| &k.terminal_id) {
                    key = target.map(|t| host.subscribe(t, true)).transpose()?;
                    extent = None;
                }
                changed = false;
                dirty = true;
            }
            if dirty {
                let grid = if let Some(k) = &key {
                    let f = host.view(k).snapshot()?;
                    TerminalGrid {
                        rows: f.rows,
                        cursor: f.cursor,
                        columns: f.columns,
                        lines: f.lines,
                    }
                } else {
                    TerminalGrid::default()
                };
                let _ = publish.force_send((mode, grid));
                dirty = false;
            }
            match events.recv_timeout(Duration::from_millis(10)) {
                Ok(event) => {
                    if let Some(k) = &key {
                        let mut view = host.view(k);
                        match event {
                            TerminalInput::Key { key, modifiers } => {
                                view.key(key, modifiers)?;
                                dirty = true;
                            }
                            TerminalInput::Resize(e) if extent != Some(e) => {
                                view.resize(e.columns, e.rows)?;
                                extent = Some(e);
                                dirty = true;
                            }
                            _ => {}
                        }
                    }
                }
                Err(mpsc::RecvTimeoutError::Disconnected) => break,
                Err(mpsc::RecvTimeoutError::Timeout) => {}
            }
            let page = host.request(Action::Watch {
                target: None,
                cursor,
                timeout_ms: 0,
            })?;
            cursor = page["cursor"].as_str().map(str::to_owned);
            for event in page["events"].as_array().into_iter().flatten() {
                if event["kind"] == "frame" {
                    dirty = true
                } else {
                    changed = true
                }
            }
        }
        Ok::<_, loom_core::LoomError>(())
    });
    application().run(move |cx: &mut App| {
        cx.on_window_closed(|cx, _| cx.quit()).detach();
        let options = WindowOptions {
            window_bounds: Some(WindowBounds::Windowed(bounds(
                gpui::point(px(80.), px(80.)),
                size(px(1440.), px(900.)),
            ))),
            window_min_size: Some(size(px(420.), px(320.))),
            titlebar: Some(TitlebarOptions {
                title: Some("Loomterm".into()),
                appears_transparent: true,
                traffic_light_position: None,
            }),
            window_decorations: Some(WindowDecorations::Client),
            ..Default::default()
        };
        let opening = cx.open_window(options, move |window, cx| {
            window.set_app_id("io.loomterm.Loomterm");
            cx.new(|cx| {
                let mut view = WorkspaceView::new(window, cx);
                view.set_terminal_input(input);
                view
            })
        });
        cx.spawn(async move |cx| {
            let Ok(window) = opening.await else { return };
            while let Ok((mode, grid)) = updates.recv().await {
                if window
                    .update(cx, |view, _, cx| view.set_terminal_snapshot(mode, grid, cx))
                    .is_err()
                {
                    break;
                }
            }
        })
        .detach();
    });
    if let Ok(Err(e)) = worker.join() {
        eprintln!("Desktop: {}", e.detail);
    }
}
