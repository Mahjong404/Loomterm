use std::{
    borrow::Cow,
    collections::HashMap,
    path::PathBuf,
    sync::{Arc, Mutex},
};

#[cfg(windows)]
use alacritty_terminal::tty;
use alacritty_terminal::{
    event::{Event, WindowSize},
    event_loop::{EventLoop, Msg},
    sync::FairMutex,
    term::{Term, test::TermSize},
};
use futures::channel::mpsc::{UnboundedReceiver, unbounded};

use super::{
    Quote, TerminalPalette,
    agent_signals::AgentEvent,
    clipboard::Packet,
    graphics::{Graphics, Shared},
    marks::Mark,
    mouse::MouseMode,
    notify::Ask,
    status::{Holder, Status},
    tap::{Tapped, wake::Wake},
};
mod config;
pub use config::{ConfigUpdate, RuntimeConfig};
mod desktop;
mod input;
pub use alacritty_terminal::input::{CommitCheck, CommitDenial, InputOutcome, PendingInput};
pub use desktop::{DesktopEvent, DesktopSink};
mod listener;
pub use listener::Listener;
mod metadata;
pub use super::agent_signals::{CommandCompletion, CommandSnapshot, RunPermit, ShellCommands};
pub use metadata::{HerdrTarget, MetadataNotice};
pub use metadata::{Metadata, MetadataChange, Shell};
mod resize;
mod shutdown;
pub use shutdown::ShutdownOutcome;
use shutdown::Worker;
pub use shutdown::{Stopping, stop_all};

#[derive(Debug)]
pub enum PtyEvent {
    Term(Event),
    Closed(ShutdownOutcome),
    /// A folder, and the host it lies on when another.
    Folder(PathBuf, Option<String>),
    #[cfg(not(test))]
    FolderChanged,
    Mouse(MouseMode),
    /// An OSC 133 mark, and who held the terminal then.
    Mark(Mark, Holder),
    /// OSC 7501 status, with the group holding the terminal then.
    Status(Status, Option<i32>),
    /// OSC 9, 777 or 99, with the terminal's group then.
    Ask(Ask, Option<i32>),
    Desktop(Ask, Arc<str>),
    Metadata(MetadataChange),
    /// A title a program set, in the output's order: OSC 0 or 2, or the title stack's pop.
    Title(Arc<str>),
    /// A full reset, `ESC c`.
    Reset,
    /// kitty's clipboard protocol, OSC 5522.
    Clipboard(Packet),
    /// win32-input-mode set or reset.
    #[cfg(windows)]
    Win32(bool),
}

/// A program, the folder it starts in, and variables over the app's own.
#[derive(Clone, Debug)]
pub struct Launch {
    /// None runs the login shell.
    pub program: Option<(String, Vec<String>)>,
    pub cwd: PathBuf,
    pub env: Vec<(String, String)>,
    /// Shell integration makes it report its folder.
    pub reports: bool,
    /// How its shell reads a path dropped on it.
    pub quote: Quote,
}

/// A running program on a pseudo-terminal and the grid it draws into.
pub struct Pty {
    pub term: Arc<FairMutex<Term<Listener>>>,
    pub pid: u32,
    pub quote: Quote,
    /// Its kitty graphics: the parser writes them, the view draws.
    pub graphics: Arc<Mutex<Shared>>,
    worker: Arc<Worker>,
    activity: Arc<std::sync::OnceLock<std::task::Waker>>,
    reset: Arc<Wake>,
    reply_size: Arc<Mutex<WindowSize>>,
    palette: Arc<Mutex<TerminalPalette>>,
    metadata: Arc<Mutex<Metadata>>,
    commands: ShellCommands,
    #[cfg(unix)]
    master: Arc<Mutex<Option<std::fs::File>>>,
    /// macOS's `login` runs it, whose child is the session's shell.
    #[cfg(target_os = "macos")]
    pub login: bool,
    /// A handed session's launcher, which may exit while the console lives on.
    #[cfg(windows)]
    pub launcher: Option<std::sync::Weak<std::os::windows::io::OwnedHandle>>,
}

/// What a pty reports, in order.
pub type Events = UnboundedReceiver<PtyEvent>;

#[cfg(unix)]
type Raw = super::unix::Pty;
#[cfg(windows)]
pub type Raw = tty::Pty;

/// What every session's environment says of the terminal.
const NAMES: [(&str, &str); 4] = [
    ("TERM", "xterm-256color"),
    ("COLORTERM", "truecolor"),
    ("TERM_PROGRAM", "loomterm"),
    ("TERM_PROGRAM_VERSION", env!("CARGO_PKG_VERSION")),
];

/// Starts `launch` on a pty of `columns` by `lines` cells, each `cell` pixels.
pub fn spawn(
    launch: &Launch,
    (columns, lines): (usize, usize),
    cell: (u16, u16),
    config: RuntimeConfig,
    palette: TerminalPalette,
) -> anyhow::Result<(Pty, Events)> {
    spawn_with_desktop(launch, (columns, lines), cell, config, palette, None)
}

/// Start a self-created ConPTY session inside its origin Job. Keep the
/// Job alive for later membership queries. Failure never retries unbound.
#[cfg(windows)]
pub fn spawn_in_job(
    launch: &Launch,
    grid: (usize, usize),
    cell: (u16, u16),
    config: RuntimeConfig,
    palette: TerminalPalette,
    job: std::os::windows::io::BorrowedHandle<'_>,
) -> anyhow::Result<(Pty, Events)> {
    spawn_configured(launch, grid, cell, config, palette, None, Some(job))
}

pub fn spawn_with_desktop(
    launch: &Launch,
    grid: (usize, usize),
    cell: (u16, u16),
    config: RuntimeConfig,
    palette: TerminalPalette,
    desktop: Option<DesktopSink>,
) -> anyhow::Result<(Pty, Events)> {
    spawn_configured(
        launch,
        grid,
        cell,
        config,
        palette,
        desktop,
        #[cfg(windows)]
        None,
    )
}

fn spawn_configured(
    launch: &Launch,
    (columns, lines): (usize, usize),
    cell: (u16, u16),
    config: RuntimeConfig,
    palette: TerminalPalette,
    desktop: Option<DesktopSink>,
    #[cfg(windows)] job: Option<std::os::windows::io::BorrowedHandle<'_>>,
) -> anyhow::Result<(Pty, Events)> {
    // Windows reads the registry afresh, so a folder added since this process opened still reaches a session.
    #[cfg(windows)]
    let env = {
        let mut env = super::env::fresh()?;
        for (name, value) in NAMES {
            env.set(name, value.into());
        }
        if env.get("LANG").is_none() {
            env.set("LANG", "en_US.UTF-8".into());
        }
        for (name, value) in &launch.env {
            env.set(name, value.clone());
        }
        env.into_map()
    };
    #[cfg(not(windows))]
    let env = {
        let mut env: HashMap<String, String> =
            HashMap::from(NAMES.map(|(name, value)| (name.into(), value.into())));
        if std::env::var_os("LANG").is_none() {
            env.insert("LANG".into(), "en_US.UTF-8".into());
        }
        env.extend(launch.env.iter().cloned());
        env
    };
    let size = fit(columns, lines, cell);
    let raw = start(
        launch,
        env,
        size,
        #[cfg(windows)]
        job,
    )
    .map_err(|error| {
        anyhow::anyhow!(
            "pty: cannot start {:?} in {}: {error}",
            launch.program,
            launch.cwd.display()
        )
    })?;
    let pid = child_id(&raw)?;
    log::info!(
        "pty {pid}: started {:?} in {}",
        launch.program,
        launch.cwd.display()
    );
    #[cfg_attr(not(target_os = "macos"), allow(unused_mut))]
    let (mut pty, events) = run(
        raw,
        pid,
        launch,
        Services {
            size,
            config,
            palette,
            desktop,
            title: String::new(),
        },
        #[cfg(windows)]
        None,
    )?;
    #[cfg(target_os = "macos")]
    {
        pty.login = launch.program.is_none();
    }
    Ok((pty, events))
}

/// A session Windows handed over: its program and its folder unknown, home stands for both.
#[cfg(windows)]
pub fn adopt(
    raw: Raw,
    launcher: std::os::windows::io::OwnedHandle,
    pid: u32,
    name: Option<&str>,
    title: String,
    config: RuntimeConfig,
    palette: TerminalPalette,
) -> anyhow::Result<(Pty, Events, Launch)> {
    run_adopted(
        raw,
        launcher,
        pid,
        name,
        Services {
            size: fit(80, 24, (8, 16)),
            config,
            palette,
            desktop: None,
            title,
        },
    )
}

#[cfg(windows)]
pub fn adopt_with_desktop(
    raw: Raw,
    launcher: std::os::windows::io::OwnedHandle,
    pid: u32,
    name: Option<&str>,
    title: String,
    desktop: DesktopSink,
) -> anyhow::Result<(Pty, Events, Launch)> {
    run_adopted(
        raw,
        launcher,
        pid,
        name,
        Services {
            size: fit(80, 24, (8, 16)),
            config: RuntimeConfig::default(),
            palette: TerminalPalette::default(),
            desktop: Some(desktop),
            title,
        },
    )
}

#[cfg(windows)]
fn run_adopted(
    raw: Raw,
    launcher: std::os::windows::io::OwnedHandle,
    pid: u32,
    name: Option<&str>,
    services: Services,
) -> anyhow::Result<(Pty, Events, Launch)> {
    let quote = match name {
        Some(name) => super::shell::quote_for(name.as_ref()),
        None => {
            log::warn!("pty {pid}: the handed program is unnamed; paths drop as cmd reads them");
            Quote::Cmd
        }
    };
    let launch = Launch {
        program: None,
        cwd: dirs::home_dir().ok_or_else(|| anyhow::anyhow!("pty {pid}: no home folder"))?,
        env: Vec::new(),
        reports: false,
        quote,
    };
    log::info!("pty {pid}: Windows handed over {name:?}");
    let (pty, events) = run(raw, pid, &launch, services, Some(launcher))?;
    Ok((pty, events, launch))
}

struct Services {
    size: WindowSize,
    config: RuntimeConfig,
    palette: TerminalPalette,
    desktop: Option<DesktopSink>,
    title: String,
}

/// Runs the grid and its event loop on a started pty.
fn run(
    raw: Raw,
    pid: u32,
    launch: &Launch,
    Services {
        size,
        config,
        palette,
        desktop,
        title,
    }: Services,
    #[cfg(windows)] launcher: Option<std::os::windows::io::OwnedHandle>,
) -> anyhow::Result<(Pty, Events)> {
    #[cfg(unix)]
    let master = Arc::new(Mutex::new(Some(raw.master().map_err(|error| {
        anyhow::anyhow!("pty {pid}: no copy of the master: {error}")
    })?)));
    #[cfg(windows)]
    let launcher = launcher.map(Arc::new);
    #[cfg(windows)]
    let launcher_ref = launcher.as_ref().map(Arc::downgrade);
    let (sender, events) = unbounded();
    let reply_size = Arc::new(Mutex::new(size));
    let palette = Arc::new(Mutex::new(palette));
    let worker = Arc::new(Worker::default());
    let activity = Arc::new(std::sync::OnceLock::new());
    let mut metadata = Metadata::new(launch.cwd.clone());
    let commands = metadata.commands.clone();
    if !title.is_empty() {
        metadata.title = title.into();
    }
    let metadata = Arc::new(Mutex::new(metadata));
    let listener = Listener {
        activity: activity.clone(),
        sender: sender.clone(),
        reply_size: reply_size.clone(),
        palette: palette.clone(),
        desktop,
        worker: Arc::downgrade(&worker),
        pid,
    };
    let grid = TermSize::new(size.num_cols.into(), size.num_lines.into());
    let mut term = Term::new(config.engine(), &grid, listener.clone());
    let graphics = Graphics::new(
        pid,
        (size.num_cols.into(), size.num_lines.into()),
        (size.cell_width, size.cell_height),
    );
    let shared = graphics.shared();
    term.set_graphics(Box::new(graphics));
    let term = Arc::new(FairMutex::new(term));
    let shell_started = launch.reports
        || match &launch.program {
            Some((program, args)) => super::shell::options(program.as_ref())
                .is_some_and(|options| options.interactive(args)),
            None => cfg!(unix),
        };
    let reset = Arc::new(Wake::new()?);
    let tapped = Tapped::new(
        raw,
        sender.clone(),
        pid,
        metadata.clone(),
        commands.clone(),
        Some(listener.clone()),
    )
    .started(
        shell_started,
        cfg!(target_os = "macos") && launch.program.is_none(),
    )
    .with_wake(reset.clone());
    #[cfg(unix)]
    let tapped = tapped.holding(super::unix::TapMaster(master.clone()));
    let event_loop = EventLoop::new(term.clone(), listener, tapped, true, false)?;
    let control = worker.clone();
    worker.start(event_loop.channel(), pid, sender, move || {
        let (event_loop, state, outcome) = event_loop.run();
        control.disable();
        drop(event_loop);
        drop(state);
        #[cfg(windows)]
        drop(launcher);
        outcome
    })?;
    Ok((
        Pty {
            term,
            pid,
            quote: launch.quote,
            graphics: shared,
            worker,
            activity,
            reset,
            reply_size,
            palette,
            metadata,
            commands,
            #[cfg(unix)]
            master,
            #[cfg(target_os = "macos")]
            login: false,
            #[cfg(windows)]
            launcher: launcher_ref,
        },
        events,
    ))
}

#[cfg(unix)]
fn start(launch: &Launch, env: HashMap<String, String>, size: WindowSize) -> std::io::Result<Raw> {
    super::unix::spawn(launch.program.as_ref(), &launch.cwd, &env, size)
}

#[cfg(windows)]
fn start(
    launch: &Launch,
    env: HashMap<String, String>,
    size: WindowSize,
    job: Option<std::os::windows::io::BorrowedHandle<'_>>,
) -> std::io::Result<Raw> {
    let options = tty::Options {
        shell: launch.program.clone().map(|(program, args)| {
            // alacritty puts the program into the command line as it is, and Windows reads the first word of it, so a path with a space needs its quotes.
            let program = if program.contains(' ') {
                format!("\"{program}\"")
            } else {
                program
            };
            tty::Shell::new(program, args)
        }),
        working_directory: Some(launch.cwd.clone()),
        drain_on_exit: true,
        env,
        escape_args: true,
    };
    #[cfg(test)]
    beside_test()?;
    // fresh() already resolved NO_COLOR. Do not merge a removed value back in.
    let pty = tty::new_with_env_exclusions(&options, size, job, &["NO_COLOR"])?;
    let dll = conpty()?;
    log::info!("pty: ConPTY is {}", dll.display());
    Ok(pty)
}

/// A test runs from a folder of its own; ConPTY goes beside it once.
#[cfg(all(windows, any(test, feature = "test-conpty")))]
pub fn beside_test() -> std::io::Result<()> {
    static COPIED: std::sync::OnceLock<Result<(), String>> = std::sync::OnceLock::new();
    COPIED
        .get_or_init(|| {
            let exe = std::env::current_exe().map_err(|e| e.to_string())?;
            for file in ["conpty.dll", "OpenConsole.exe", "OpenConsoleProxy.dll"] {
                let destination = exe.with_file_name(file);
                if destination.is_file() {
                    continue;
                }
                let from = std::path::Path::new(env!("LOOMTERM_CONPTY")).join(file);
                std::fs::copy(&from, destination).map_err(|e| {
                    format!("pty: {} not copied beside the test: {e}", from.display())
                })?;
            }
            Ok(())
        })
        .clone()
        .map_err(std::io::Error::other)
}

/// The `conpty.dll` alacritty loaded; it must be the bundled one.
#[cfg(windows)]
fn conpty() -> std::io::Result<PathBuf> {
    use std::{io, os::windows::ffi::OsStringExt};
    use windows_sys::{
        Win32::System::LibraryLoader::{GetModuleFileNameW, GetModuleHandleW},
        w,
    };
    // SAFETY: a module name, no ownership taken.
    let module = unsafe { GetModuleHandleW(w!("conpty.dll")) };
    if module.is_null() {
        return Err(io::Error::other(
            "pty: Windows' own conhost runs the session; no conpty.dll loaded",
        ));
    }
    let mut name = [0u16; 32768];
    // SAFETY: the buffer's length bounds the write.
    let n = unsafe { GetModuleFileNameW(module, name.as_mut_ptr(), name.len() as u32) } as usize;
    if n == 0 {
        return Err(io::Error::last_os_error());
    }
    let loaded = PathBuf::from(std::ffi::OsString::from_wide(&name[..n]));
    let beside = std::env::current_exe()?.with_file_name("conpty.dll");
    if loaded.canonicalize()? != beside.canonicalize()? {
        return Err(io::Error::other(format!(
            "pty: conpty.dll came from {}, not {}",
            loaded.display(),
            beside.display()
        )));
    }
    let console = loaded.with_file_name("OpenConsole.exe");
    if !console.is_file() {
        return Err(io::Error::other(format!(
            "pty: no {} beside conpty.dll",
            console.display()
        )));
    }
    Ok(loaded)
}

impl Pty {
    pub fn shell_commands(&self) -> ShellCommands {
        self.commands.clone()
    }

    pub fn take_agent_events(&self) -> std::collections::VecDeque<AgentEvent> {
        self.commands.take_agent_events()
    }

    pub fn reset_input_modes(&self) -> std::io::Result<()> {
        self.reset.request()
    }

    /// Installs one nonblocking observer for output and parser-driven state changes.
    /// It can run while the parser holds Term and must not access this Runtime.
    pub fn wake_on_activity(&self, waker: std::task::Waker) {
        let _ = self.activity.set(waker);
    }

    /// Its kitty graphics, locked after the term, as the parser.
    pub fn graphics(&self) -> std::sync::MutexGuard<'_, Shared> {
        self.graphics.lock().expect("graphics: a holder panicked")
    }

    /// Sends bytes to the program, as typing does.
    pub fn write(&self, bytes: impl Into<Cow<'static, [u8]>>) {
        self.worker.write(bytes);
    }

    #[cfg(test)]
    pub(super) fn capture_input(&self) -> std::sync::mpsc::Receiver<Vec<u8>> {
        let (tx, rx) = std::sync::mpsc::sync_channel(16);
        self.worker.capture.set(tx).unwrap();
        rx
    }

    pub fn try_protocol_reply(&self, bytes: Vec<u8>, limit: usize) -> std::io::Result<()> {
        self.try_view_input(bytes, limit)
    }

    // Protocol replies and view input do not consume unread records.
    pub(super) fn try_view_input(&self, bytes: Vec<u8>, limit: usize) -> std::io::Result<()> {
        #[cfg(test)]
        if let Some(tx) = self.worker.capture.get() {
            let _ = tx.try_send(bytes.clone());
        }
        self.worker
            .while_running(|channel| channel.send_bounded_input(bytes.into(), limit))
            .ok_or_else(|| {
                std::io::Error::new(std::io::ErrorKind::BrokenPipe, "Terminal is stopping")
            })?
    }

    /// Fits the grid and tells the program its new size; both get the same counts.
    pub fn resize(&mut self, (columns, lines): (usize, usize), cell: (u16, u16)) {
        self.try_resize((columns, lines), cell);
    }

    pub fn try_resize(&mut self, (columns, lines): (usize, usize), cell: (u16, u16)) -> bool {
        let size = fit(columns, lines, cell);
        let mut term = self.term.lock();
        self.worker
            .while_running(|channel| {
                let kept = super::prompts::keep(&mut term, size.num_cols.into());
                term.resize(TermSize::new(size.num_cols.into(), size.num_lines.into()));
                if let Some(kept) = kept {
                    super::prompts::restore(&mut term, kept);
                }
                // Publish dimensions and queue the resize before the parser can answer another query.
                *self.reply_size.lock().expect("pty: reply size") = size;
                channel.send(Msg::Resize(size)).is_ok()
            })
            .unwrap_or(false)
    }
}

#[cfg(unix)]
impl Pty {
    /// The foreground process group; none once none holds the terminal.
    pub fn foreground(&self) -> std::io::Result<Option<i32>> {
        match self.master.lock().unwrap().as_ref() {
            Some(master) => super::unix::foreground(master),
            None => Ok(None),
        }
    }
}

#[cfg(all(test, unix))]
impl Pty {
    /// Whether the program reads raw keys, canonical mode off.
    pub(crate) fn reads_keys(&self) -> bool {
        use rustix_openpty::rustix::termios::{LocalModes, tcgetattr};
        let master = self.master.lock().unwrap();
        let modes =
            tcgetattr(master.as_ref().expect("the pty is running")).expect("the pty's modes");
        !modes.local_modes.contains(LocalModes::ICANON)
    }
}

#[cfg(unix)]
fn child_id(pty: &Raw) -> anyhow::Result<u32> {
    Ok(pty.id())
}

#[cfg(windows)]
fn child_id(pty: &Raw) -> anyhow::Result<u32> {
    pty.child_watcher()
        .pid()
        .map(u32::from)
        .ok_or_else(|| anyhow::anyhow!("pty: Windows gave the program no id"))
}

/// A pty's size, at least 2 by 1; counts past what the kernel holds are cut and logged.
pub fn fit(columns: usize, lines: usize, cell: (u16, u16)) -> WindowSize {
    let cells = |count: usize, side: u16| {
        let most = (i16::MAX as u16).min(u16::MAX / side.max(1));
        let kept = u16::try_from(count).unwrap_or(u16::MAX).min(most);
        if usize::from(kept) < count {
            log::error!("pty: {count} cells of {side} px pass what a pty holds; {kept} kept");
        }
        kept
    };
    WindowSize {
        num_lines: cells(lines.max(1), cell.1),
        num_cols: cells(columns.max(2), cell.0),
        cell_width: cell.0,
        cell_height: cell.1,
    }
}

#[cfg(all(test, unix))]
mod tests;

#[cfg(test)]
mod history_tests;

#[cfg(test)]
mod writer_probe;

#[cfg(all(test, windows))]
mod through_conpty;
