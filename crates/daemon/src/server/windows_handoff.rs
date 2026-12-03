use std::{
    process::Child,
    sync::{
        Arc, Mutex,
        atomic::{AtomicU8, Ordering},
        mpsc::{self, Receiver, RecvTimeoutError, SyncSender},
    },
    time::{Duration, Instant},
};

use anyhow::{Context, bail};
use loomterm_runtime::term::{Pty, pty};

use super::desktop::Desktop;
use crate::{
    events::Journal,
    handoff::{Handoff, Packed, Pipes, Registration},
    platform::WakeHandle,
    protocol::EventKind,
    registry::Registry,
    windows_default_terminal::Application,
    workspace::Workspace,
};

const MAX_PENDING: usize = 4;
const HANDOFF_TIME: Duration = Duration::from_secs(5);
const PENDING: u8 = 0;
const COMMITTED: u8 = 1;
const CANCELLED: u8 = 2;

pub(super) struct Admission {
    incoming: Receiver<Request>,
    wake: WakeHandle,
    outgoing: Arc<Mutex<Option<SyncSender<Request>>>>,
    application: Application,
    gui_start: Option<Child>,
    _registration: Registration,
}

struct Request {
    handoff: Handoff,
    reply: SyncSender<anyhow::Result<Pipes>>,
    state: Arc<AtomicU8>,
    deadline: Instant,
}

impl Admission {
    pub(super) fn register(wake: WakeHandle, application: Application) -> anyhow::Result<Self> {
        let (outgoing, incoming) = mpsc::sync_channel(MAX_PENDING);
        let callback_wake = wake.clone();
        let outgoing = Arc::new(Mutex::new(Some(outgoing)));
        let callback_outgoing = outgoing.clone();
        let selected = application.clone();
        let registration = Registration::register(move |handoff| {
            anyhow::ensure!(
                selected.enabled()?,
                "Loomterm is not the user's default terminal"
            );
            accept(handoff, &callback_outgoing, &callback_wake)
        })?;
        Ok(Self {
            incoming,
            wake,
            outgoing,
            application,
            gui_start: None,
            _registration: registration,
        })
    }

    pub(super) fn drain(
        &mut self,
        registry: &mut Registry,
        workspace: &mut Workspace,
        desktop: &Arc<Desktop>,
        journal: &Journal,
        has_gui: impl FnOnce() -> bool,
    ) -> bool {
        let mut count = 0;
        let mut adopted = false;
        for request in self.incoming.try_iter().take(MAX_PENDING) {
            adopted |= request.apply(registry, workspace, desktop, journal);
            count += 1;
        }
        if adopted && !has_gui() {
            self.open_gui();
        }
        if count == MAX_PENDING {
            self.wake.wake();
        }
        count != 0
    }

    pub(super) fn close_if_empty(
        &mut self,
        registry: &mut Registry,
        workspace: &mut Workspace,
        desktop: &Arc<Desktop>,
        journal: &Journal,
    ) -> bool {
        let request = {
            let mut outgoing = self
                .outgoing
                .lock()
                .unwrap_or_else(|error| error.into_inner());
            match self.incoming.try_recv() {
                Ok(request) => request,
                Err(_) => {
                    outgoing.take();
                    return true;
                }
            }
        };
        if request.apply(registry, workspace, desktop, journal) {
            self.open_gui();
        }
        self.drain(registry, workspace, desktop, journal, || false);
        false
    }

    fn open_gui(&mut self) {
        if let Some(child) = &mut self.gui_start {
            match child.try_wait() {
                Ok(None) => return,
                Ok(Some(_)) => {}
                Err(error) => {
                    eprintln!("loomterm-daemon: check Handoff GUI startup: {error}");
                    return;
                }
            }
        }
        match self.application.launch_gui() {
            Ok(child) => self.gui_start = Some(child),
            Err(error) => eprintln!("loomterm-daemon: open the Handoff GUI: {error}"),
        }
    }
}

fn accept(
    handoff: Handoff,
    outgoing: &Mutex<Option<SyncSender<Request>>>,
    wake: &WakeHandle,
) -> anyhow::Result<Pipes> {
    let deadline = Instant::now() + HANDOFF_TIME;
    let (reply, replied) = mpsc::sync_channel(1);
    let state = Arc::new(AtomicU8::new(PENDING));
    outgoing
        .lock()
        .map_err(|_| anyhow::anyhow!("Terminal Handoff admission lock poisoned"))?
        .as_ref()
        .context("Daemon stopped accepting Terminal Handoffs")?
        .try_send(Request {
            handoff,
            reply,
            state: Arc::clone(&state),
            deadline,
        })
        .map_err(|_| anyhow::anyhow!("Daemon is unavailable for Terminal Handoff"))?;
    wake.wake();
    match replied.recv_timeout(deadline.saturating_duration_since(Instant::now())) {
        Ok(result) => result,
        Err(RecvTimeoutError::Timeout)
            if state
                .compare_exchange(PENDING, CANCELLED, Ordering::AcqRel, Ordering::Acquire)
                .is_err() =>
        {
            // The daemon has claimed the admission and will reply from the same loop turn.
            replied
                .recv()
                .context("Daemon cancelled committed Terminal Handoff")?
        }
        Err(RecvTimeoutError::Timeout) => bail!("Terminal Handoff admission expired"),
        Err(RecvTimeoutError::Disconnected) => bail!("Daemon stopped accepting Terminal Handoffs"),
    }
}

impl Request {
    fn apply(
        self,
        registry: &mut Registry,
        workspace: &mut Workspace,
        desktop: &Arc<Desktop>,
        journal: &Journal,
    ) -> bool {
        if Instant::now() >= self.deadline || self.state.load(Ordering::Acquire) != PENDING {
            let _ = self
                .reply
                .send(Err(anyhow::anyhow!("Terminal Handoff admission expired")));
            return false;
        }
        let identity = match registry.next_identity() {
            Ok(identity) => identity,
            Err(error) => {
                let _ = self.reply.send(Err(error));
                return false;
            }
        };
        let terminal = registry.make_id(identity.0);
        let (pty, pipes, cwd) = match prepare(self.handoff, desktop.sink(terminal.clone())) {
            Ok(prepared) => prepared,
            Err(error) => {
                let _ = self.reply.send(Err(error));
                return false;
            }
        };
        // Track the worker even if the caller expired while its PTY was being prepared.
        let status = registry.track(identity, pty);
        let attachment = match workspace.prepare_handoff(terminal, cwd) {
            Ok(attachment) => attachment,
            Err(error) => {
                let _ = registry.close(&status.terminal);
                let _ = self.reply.send(Err(error));
                return false;
            }
        };
        let committed = Instant::now() < self.deadline
            && self
                .state
                .compare_exchange(PENDING, COMMITTED, Ordering::AcqRel, Ordering::Acquire)
                .is_ok();
        if committed {
            if self.reply.send(Ok(pipes)).is_ok() {
                workspace.commit_handoff(attachment);
                journal.push(
                    Some(status.terminal.clone()),
                    EventKind::Created,
                    Some(status.state),
                );
                journal.push(Some(status.terminal), EventKind::Handoff, None);
                return true;
            }
        } else {
            drop(pipes);
            let _ = self
                .reply
                .send(Err(anyhow::anyhow!("Terminal Handoff admission expired")));
        }
        let _ = registry.close(&status.terminal);
        false
    }
}

fn prepare(
    handoff: Handoff,
    desktop: pty::DesktopSink,
) -> anyhow::Result<(Pty, Pipes, std::path::PathBuf)> {
    let Packed {
        pipes,
        pty: raw,
        launcher,
        pid,
        name,
        title,
    } = handoff.pack()?;
    let (pty, events, launch) =
        pty::adopt_with_desktop(raw, launcher, pid, name.as_deref(), title, desktop)?;
    drop(events);
    Ok((pty, pipes, launch.cwd))
}

#[cfg(test)]
mod tests {
    use std::{
        io::Write,
        os::windows::io::AsRawHandle,
        process::{Child, Command, Stdio},
        thread,
    };

    use super::*;
    use crate::{platform::Endpoint, protocol::Reply};
    use loomterm_runtime::term::{notify::Ask, pty::DesktopEvent};

    struct Host(Child);

    impl Drop for Host {
        fn drop(&mut self) {
            let _ = self.0.kill();
            let _ = self.0.wait();
        }
    }

    #[test]
    fn adopted_runtime_tracks_output_and_desktop_requests_without_a_receiver() {
        let root = std::env::temp_dir().join(format!(
            "loomterm-handoff-{}",
            super::super::identity().unwrap().id
        ));
        let endpoint = Endpoint::new(&root).unwrap();
        let server = endpoint.bind().unwrap();
        let wake = server.wake_handle();
        let desktop = Arc::new(Desktop::new(wake.clone()));
        let host = Host(
            Command::new("cmd.exe")
                .args(["/d", "/q", "/c", "pause"])
                .stdin(Stdio::piped())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .spawn()
                .unwrap(),
        );
        let offer = Handoff::for_test(host.0.as_raw_handle(), "Startup title".into()).unwrap();
        let mut registry = Registry::new("handoff".into(), wake, root.clone());
        std::fs::create_dir_all(&root).unwrap();
        let mut workspace = Workspace::load(&root);
        let journal = Journal::default();
        let (reply, replied) = mpsc::sync_channel(1);
        let request = Request {
            handoff: offer,
            reply,
            state: Arc::new(AtomicU8::new(PENDING)),
            deadline: Instant::now() + HANDOFF_TIME,
        };
        assert!(matches!(replied.try_recv(), Err(mpsc::TryRecvError::Empty)));
        assert!(request.apply(&mut registry, &mut workspace, &desktop, &journal));
        let pipes = replied.recv_timeout(HANDOFF_TIME).unwrap().unwrap();
        let Reply::Events { events, .. } = journal.read(0, 0) else {
            panic!("expected the Created event");
        };
        let terminal = events[0].terminal.as_deref().unwrap();
        assert!(matches!(events[1].kind, EventKind::Handoff));
        assert_eq!(events[1].terminal.as_deref(), Some(terminal));
        let status = registry.inspect(terminal, false).unwrap();
        let page = workspace.page(0, None).unwrap();
        assert_eq!(page.panes[0].terminal.as_deref(), Some(terminal));
        assert!(!root.join("workspace.json").exists());
        assert_eq!(status.title, "Startup title");
        assert_eq!(status.pid, host.0.id());

        desktop.focus(Some(terminal), |_, _| unreachable!());
        let mut output = pipes.test_output().unwrap();
        output
            .write_all(
                b"handoff marker\x1b]2;Runtime title\x07\x1b]52;c;YWJj\x07\x1b]777;notify;Handoff;Detail\x07",
            )
            .unwrap();
        let deadline = Instant::now() + HANDOFF_TIME;
        let mut clipboard = false;
        let mut notification = false;
        loop {
            while let Some(request) = desktop.take(terminal) {
                assert_eq!(request.terminal, terminal);
                match request.event {
                    DesktopEvent::Store {
                        primary: false,
                        text,
                    } => {
                        assert_eq!(text, "abc");
                        clipboard = true;
                    }
                    DesktopEvent::Notice {
                        ask: Ask::Show(notice),
                        title,
                    } => {
                        assert_eq!(title, "Runtime title");
                        assert_eq!(notice.title, "Handoff");
                        assert_eq!(notice.body, "Detail");
                        notification = true;
                    }
                    event => panic!("unexpected desktop request: {event:?}"),
                }
            }
            let status = registry.inspect(terminal, true).unwrap();
            if clipboard
                && notification
                && status.title == "Runtime title"
                && status
                    .screen
                    .is_some_and(|screen| screen.contains("handoff marker"))
            {
                break;
            }
            assert!(
                Instant::now() < deadline,
                "adopted Runtime did not deliver title, screen, clipboard, and notification"
            );
            thread::sleep(Duration::from_millis(5));
        }

        drop(output);
        drop(pipes);
        drop(host);
        let deadline = Instant::now() + HANDOFF_TIME;
        while registry.len() != 0 {
            assert!(registry.finish_completed(|_, _| {}, |_| {}).is_none());
            assert!(
                Instant::now() < deadline,
                "adopted Runtime did not release its pipes"
            );
            thread::sleep(Duration::from_millis(5));
        }
        drop(server);
        assert!(workspace.forget_terminal(terminal));
        assert_eq!(workspace.page(0, None).unwrap().count, 0);
        std::fs::remove_dir(root).unwrap();
    }
}
