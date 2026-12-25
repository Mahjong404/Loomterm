// A release build on Windows opens no console window.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

use anyhow::Context as _;
use ely_gpui_component::Assets;
use futures::StreamExt as _;
use gpui::App;
use loomterm::{
    app,
    sessions::{
        Program,
        saved::{self, Saved},
    },
    settings::{self, SettingsStore, StartIn},
    term::shell::{Start, command, launch},
    workspace::Keeps,
};

/// A Linux app with no display server fails at start instead of running headless.
#[cfg(target_os = "linux")]
fn application() -> gpui::Application {
    gpui_platform::linux(gpui::WindowingModes::WAYLAND | gpui::WindowingModes::X11)
}

#[cfg(not(target_os = "linux"))]
fn application() -> gpui::Application {
    gpui_platform::application()
}

/// Starts the app; on macOS a folder `dropped` on the icon before it started names the first session's.
fn run(dropped: &mut Vec<String>, cx: &mut App) -> app::Startup {
    let mode = std::env::args_os().nth(1);
    let workspace_flag = mode.as_deref() == Some(std::ffi::OsStr::new("--workspace"));
    let embedded = mode.as_deref() == Some(std::ffi::OsStr::new("--embedded"));
    if mode.as_deref() == Some(std::ffi::OsStr::new("--remote")) {
        let root = loomterm::remote_gui::state_dir(std::env::args_os().skip(2))?;
        return loomterm::remote_gui::open(root, cx);
    }
    #[cfg(windows)]
    if app::args::embedded(std::env::args_os().skip(1)) {
        anyhow::ensure!(
            loomterm::product::UPSTREAM_SERVICES_ENABLED,
            "Windows terminal handoff is disabled in this baseline"
        );
        log::info!("app: COM started this copy for a console session");
        app::start(cx)?;
        loomterm::defterm::listen(cx)?;
        return Ok(gpui::Task::ready(wait_for_handoff(cx)));
    }
    let (root, mut asked) = if !embedded {
        let args = std::env::args_os().skip(1 + usize::from(workspace_flag));
        let (root, asked) = loomterm::remote_gui::workspace_args(args)?;
        (Some(root), asked)
    } else {
        (None, app::args::parse(std::env::args_os().skip(2))?)
    };
    if asked.folder.is_none() && !dropped.is_empty() {
        let url = dropped.remove(0);
        match app::dropped_folder(&url) {
            Ok(folder) => {
                log::info!("app: starts in {}, dropped on the icon", folder.display());
                asked.folder = Some(folder);
            }
            Err(error) => log::error!("{error:#}"),
        }
    }
    if let Some(root) = root {
        return loomterm::remote_gui::open_workspace(root, asked, cx);
    }
    app::start(cx)?;
    #[cfg(windows)]
    if loomterm::product::UPSTREAM_SERVICES_ENABLED
        && let Err(error) = loomterm::defterm::listen(cx)
    {
        log::error!("{error:#}");
    }
    // Explicit startup arguments request a fresh session.
    let keeps = asked.folder.is_none() && asked.command.is_none() && asked.title.is_none();
    let left = match keeps.then(|| left(cx)).transpose() {
        Ok(left) => left.flatten(),
        Err(error) => {
            log::error!("{error:#}; this run keeps no sessions");
            cx.set_global(Keeps(false));
            None
        }
    };
    cx.try_global::<Keeps>()
        .is_none()
        .then(|| cx.set_global(Keeps(keeps)));
    if let Some((saved, first)) = left {
        match launch(
            first.0.as_str(),
            &first.1,
            Start::In(first.2),
            app::shell_integration(cx),
        ) {
            Ok(started) => {
                let program = Program {
                    shell: first.0,
                    args: first.1,
                    written: false,
                };
                let main = app::open(started, program, cx)?;
                return Ok(cx.spawn(async move |cx| {
                    main.await?.update(cx, |workspace, window, cx| {
                        workspace.restore(saved, window, cx)
                    })?;
                    cx.update(|cx| cx.activate(true));
                    Ok(())
                }));
            }
            Err(error) => log::error!("sessions: the first pane left does not start: {error:#}"),
        }
    }
    let settings = SettingsStore::get(cx);
    let (launch, program) = if let Some((shell, args)) = asked.command {
        let folder = match asked.folder {
            Some(folder) => folder,
            None => std::env::current_dir().context("app: no current folder for -e")?,
        };
        let launch = command(&shell, &args, folder)?;
        let program = Program {
            shell,
            args,
            written: true,
        };
        (launch, program)
    } else {
        // No session shows yet, so Session's folder means home.
        let start = match (asked.folder, settings.start_in) {
            (Some(folder), _) => Start::In(folder),
            (None, StartIn::Folder) => Start::In(settings::start_folder(&settings.start_folder)?),
            (None, StartIn::Home | StartIn::Session) => Start::Home,
        };
        let launch = launch(&settings.shell, &[], start, app::shell_integration(cx))?;
        let program = Program {
            shell: settings.shell.clone(),
            ..Program::default()
        };
        (launch, program)
    };
    let main = app::open(launch, program, cx)?;
    Ok(cx.spawn(async move |cx| {
        let main = main.await?;
        if let Some(title) = asked.title {
            main.update(cx, |workspace, window, cx| {
                workspace.name_shown(title, window, cx)
            })?;
        }
        cx.update(|cx| cx.activate(true));
        Ok(())
    }))
}

/// The sessions the last run left, while the settings ask for them, and their first pane's program, arguments and folder.
#[allow(clippy::type_complexity)]
fn left(cx: &App) -> anyhow::Result<Option<(Saved, (String, Vec<String>, std::path::PathBuf))>> {
    // Read whatever the setting says, so a file that does not read is never written over.
    let Some(saved) = saved::load(&saved::path()?)? else {
        return Ok(None);
    };
    if !SettingsStore::get(cx).restore_sessions {
        return Ok(None);
    }
    let Some(saved) = saved.kept(|folder| folder.is_dir()) else {
        log::info!("sessions: none left opens");
        return Ok(None);
    };
    let (shell, args, folder) = saved.sessions[0].layout.panes()[0];
    let first = (shell.to_string(), args.to_vec(), folder.to_path_buf());
    Ok(Some((saved, first)))
}

/// A copy COM started that gets no session in 30 seconds stops.
#[cfg(windows)]
fn wait_for_handoff(cx: &mut App) -> anyhow::Result<()> {
    cx.spawn(async |cx| {
        cx.background_executor()
            .timer(std::time::Duration::from_secs(30))
            .await;
        if cx.update(|cx| cx.windows().is_empty()) {
            log::error!("app: COM started this copy, and no console session came in 30 seconds");
            std::process::exit(1);
        }
    })
    .detach();
    Ok(())
}

fn main() {
    if let Some(code) = loomterm::control::command_line() {
        std::process::exit(code);
    }
    env_logger::Builder::from_env(
        env_logger::Env::default().default_filter_or("loomterm=info,ely_gpui_component=info"),
    )
    .init();
    let application = application().with_assets(Assets);
    // AppKit hands a folder dropped on the icon over before the app starts, and while it runs.
    let (send, mut urls) = futures::channel::mpsc::unbounded::<String>();
    application.on_open_urls(move |dropped| {
        for url in dropped {
            if let Err(error) = send.unbounded_send(url) {
                log::error!("app: a folder dropped on the icon is lost: {error}");
            }
        }
    });
    application.run(move |cx: &mut App| {
        ely_gpui_component::init(cx).expect("Ely failed to start");
        let mut dropped = Vec::new();
        while let Ok(url) = urls.try_recv() {
            dropped.push(url);
        }
        let startup = run(&mut dropped, cx);
        cx.spawn(async move |cx| {
            let result = match startup {
                Ok(opening) => opening.await,
                Err(error) => Err(error),
            };
            if let Err(error) = result {
                if let Err(shown) = cx.update(|cx| app::refused(&error, cx)).await {
                    log::error!("app: the refusal shows no dialog: {shown:#}");
                    std::process::exit(1);
                }
                return;
            }
            let later = futures::stream::iter(dropped).chain(urls);
            futures::pin_mut!(later);
            while let Some(url) = later.next().await {
                if let Err(error) = cx.update(|cx| {
                    loomterm::remote_gui::open_dropped_folder(&url, cx)
                        .unwrap_or_else(|| app::dropped(&url, cx))
                }) {
                    log::error!("{error:#}");
                }
            }
        })
        .detach();
    });
}
