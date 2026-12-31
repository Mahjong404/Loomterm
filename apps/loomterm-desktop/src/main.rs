#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]
#![forbid(unsafe_code)]
mod backend;
use gpui::{
    App, AppContext, TitlebarOptions, WindowBounds, WindowDecorations, WindowOptions, bounds, px,
    size,
};
mod worker;
use loom_ui::{
    Command, DesktopEnv, Dispatch, Preferences, ShellOption, WorkspaceView,
    resolve_window_background,
};
use std::sync::{Arc, Mutex, mpsc};

struct WorkerStop {
    commands: mpsc::Sender<Command>,
    handle: Mutex<Option<std::thread::JoinHandle<()>>>,
}

impl WorkerStop {
    fn finish(&self) {
        // Serialize the normal close, OS quit and event-loop return paths.
        // This thread only sends nonblocking updates and never waits for GPUI.
        let mut handle = self.handle.lock().expect("worker shutdown lock");
        if let Some(worker) = handle.take() {
            let _ = self.commands.send(Command::Shutdown);
            if worker.join().is_err() {
                eprintln!("Desktop provider worker panicked");
            }
        }
    }
}

#[cfg(target_os = "linux")]
fn application() -> gpui::Application {
    gpui_platform::linux(gpui::WindowingModes::WAYLAND | gpui::WindowingModes::X11)
}
#[cfg(not(target_os = "linux"))]
fn application() -> gpui::Application {
    gpui_platform::application()
}

#[cfg(windows)]
fn apply_platform_chrome(window: &mut gpui::Window) {
    use raw_window_handle::{HasWindowHandle, RawWindowHandle};
    if let Ok(handle) = HasWindowHandle::window_handle(window)
        && let RawWindowHandle::Win32(win32) = handle.as_raw()
    {
        let _ = loom_platform::backdrop::apply_win11_frameless_chrome(win32.hwnd.get());
    }
}

fn main() {
    #[cfg(windows)]
    if std::env::args_os()
        .skip(1)
        .eq([std::ffi::OsString::from("--loom-health")])
    {
        loom_provider::health_check().expect("terminal self-test");
        return;
    }
    #[cfg(windows)]
    if let Err(error) = loom_platform::install::admit() {
        eprintln!("Desktop installation unavailable: {error}");
        std::process::exit(1);
    }
    let explicit = std::env::args_os()
        .skip_while(|a| a != "--data-root")
        .nth(1)
        .map(std::path::PathBuf::from);
    let root = loom_platform::resolve_root(explicit.as_deref());
    let prefs: Preferences = root
        .as_ref()
        .ok()
        .and_then(|r| std::fs::read(r.join("desktop.json")).ok())
        .and_then(|bytes| serde_json::from_slice(&bytes).ok())
        .unwrap_or_default();
    let supports_mica = loom_platform::backdrop::supports_mica();
    let initial_bg = resolve_window_background(
        prefs.background_opacity,
        prefs.background_blur,
        prefs.backdrop,
        supports_mica,
    );
    let desktop_env = DesktopEnv {
        home_dir: loom_platform::shells::home_dir(),
        shells: loom_platform::shells::detect_shells()
            .into_iter()
            .map(|s| ShellOption {
                id: s.id,
                name: s.name,
                argv: s.argv,
            })
            .collect(),
        supports_mica,
    };
    let (input, events) = mpsc::channel();
    let (publish, updates) = async_channel::bounded(1);
    let wake = input.clone();
    let worker = std::thread::spawn(move || worker::run(root, events, wake, publish));
    let stop = Arc::new(WorkerStop {
        commands: input.clone(),
        handle: Mutex::new(Some(worker)),
    });
    let close = stop.clone();
    application()
        .with_quit_mode(gpui::QuitMode::Explicit)
        .with_assets(loom_ui::Assets)
        .run(move |cx: &mut App| {
            cx.set_app_identity("io.loomterm.Loomterm", "Loomterm");
            loom_ui::init_components(cx).expect("initialize Ely components");
            loom_ui::register_fonts(cx);
            #[cfg(windows)]
            loom_ui::set_window_chrome_hook(apply_platform_chrome);
            cx.on_system_notification_response(|response, cx| {
                for handle in cx
                    .windows()
                    .into_iter()
                    .filter_map(|w| w.downcast::<WorkspaceView>())
                {
                    let _ = handle.update(cx, |view, window, cx| {
                        view.open_alert(&response.tag, window, cx)
                    });
                }
            });
            // NSApplication termination may never unwind Application::run.
            // Release the Local writer lock before asking the OS to quit.
            let quitting = close.clone();
            cx.on_app_quit(move |_| {
                quitting.finish();
                std::future::ready(())
            })
            .detach();
            cx.on_window_closed(move |cx, _| {
                let has_main = cx
                    .windows()
                    .into_iter()
                    .any(|w| w.downcast::<WorkspaceView>().is_some());
                if !has_main {
                    for w in cx.windows() {
                        if let Some(settings) = w.downcast::<loom_ui::SettingsWindow>() {
                            let _ = settings.update(cx, |_, window, _| window.remove_window());
                        }
                    }
                }
                if !cx.windows().is_empty() {
                    return;
                }
                let close = close.clone();
                let finished = cx
                    .background_executor()
                    .spawn(async move { close.finish() });
                cx.spawn(async move |cx| {
                    finished.await;
                    cx.update(|cx| cx.quit());
                })
                .detach();
            })
            .detach();
            let options = WindowOptions {
                window_bounds: Some(WindowBounds::Windowed(bounds(
                    gpui::point(px(80.), px(80.)),
                    size(px(1440.), px(900.)),
                ))),
                window_min_size: Some(size(px(420.), px(320.))),
                window_background: initial_bg,
                titlebar: Some(TitlebarOptions {
                    title: Some("Loomterm".into()),
                    appears_transparent: true,
                    traffic_light_position: cfg!(target_os = "macos")
                        .then(|| gpui::point(px(14.), px(16.))),
                }),
                window_decorations: Some(WindowDecorations::Client),
                ..Default::default()
            };
            let opening = cx.open_window(options, move |window, cx| {
                window.set_app_id("io.loomterm.Loomterm");
                cx.new(|cx| WorkspaceView::new(Dispatch(input), prefs, desktop_env, window, cx))
            });
            cx.spawn(async move |cx| {
                let window = opening.await.expect("open Loomterm Desktop");
                while let Ok(state) = updates.recv().await {
                    if window
                        .update(cx, |view, window, cx| {
                            if state.status["provider_mode"] == "local"
                                && state.status["state"] == "stopped"
                            {
                                window.remove_window();
                            } else {
                                view.apply(state, cx);
                            }
                        })
                        .is_err()
                    {
                        break;
                    }
                }
            })
            .detach();
        });
    stop.finish();
}
