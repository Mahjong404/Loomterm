#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]
#![forbid(unsafe_code)]

mod backend;

use backend::discover_terminal;
use gpui::{
    App, AppContext, TitlebarOptions, WindowBounds, WindowDecorations, WindowOptions, bounds, px,
    size,
};
use loom_ui::WorkspaceView;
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
        let handoff_launch = std::env::args().any(|arg| arg == "--handoff-launch");
        let discovery = cx
            .background_executor()
            .spawn(async move { discover_terminal(handoff_launch) });
        let lifetime = local_stop;
        cx.spawn(async move |cx| {
            let Ok(window) = opening.await else { return };
            let backend::Discovery {
                status,
                terminal,
                stop,
                updates,
                input,
            } = discovery.await;
            if let Some(stop) = stop
                && let Ok(mut slot) = lifetime.lock()
            {
                *slot = Some(stop);
            }
            let _ = window.update(cx, |view, _, cx| {
                view.set_terminal_snapshot(status, terminal, cx);
                if let Some(input) = input {
                    view.set_terminal_input(input);
                }
            });
            let Some(updates) = updates else {
                return;
            };
            loop {
                cx.background_executor()
                    .timer(std::time::Duration::from_millis(200))
                    .await;
                if let Ok(terminal) = updates.try_recv() {
                    let _ = window.update(cx, |view, _, cx| {
                        view.set_terminal_snapshot("Provider · live read view", terminal, cx);
                    });
                }
            }
        })
        .detach();
    });
}
