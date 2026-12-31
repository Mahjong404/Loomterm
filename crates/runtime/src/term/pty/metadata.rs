use std::{
    borrow::Cow,
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};

use alacritty_terminal::event_loop::Msg;
use futures::channel::mpsc::UnboundedSender;

use super::{Listener, Pty, PtyEvent};
use crate::term::{
    marks::{Click, Mark},
    notify::Ask,
    status::{self, Holder, Record, Records, State, Status},
};

/// Where the shell stands, as its OSC 133 marks say.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Shell {
    #[default]
    Busy,
    Prompting(Click),
    Reading(Click),
}

impl Shell {
    pub fn reads(self) -> Self {
        match self {
            Self::Prompting(click) | Self::Reading(click) => Self::Reading(click),
            Self::Busy => Self::Reading(Click::Arrows),
        }
    }
}

/// Ordered terminal state, which can be read after the worker has joined.
#[derive(Default)]
pub struct Metadata {
    pub(super) commands: super::ShellCommands,
    published_status: Option<State>,
    revision: u64,
    pub title: Arc<str>,
    pub launch_folder: PathBuf,
    local: Option<PathBuf>,
    #[cfg(windows)]
    reported_only: Option<PathBuf>,
    remote: Option<(String, PathBuf)>,
    external: Option<PathBuf>,
    pub folder_reports: u64,
    pub shell: Shell,
    pub started_at: Option<Instant>,
    pub ended: Option<i32>,
    pub command_duration: Option<Duration>,
    pub records: Records,
    pub win32_input: bool,
    pub mouse: crate::term::mouse::MouseMode,
    pub(crate) mouse_epoch: Arc<std::sync::atomic::AtomicU64>,
}

#[derive(Debug, Default)]
pub struct MetadataChange {
    pub blocked: bool,
    pub notice: Option<MetadataNotice>,
}

#[derive(Debug)]
pub enum MetadataNotice {
    Agent {
        title: Arc<str>,
        app: Option<String>,
        record: Record,
    },
    Command {
        title: Arc<str>,
        status: Option<i32>,
        elapsed: Duration,
    },
}

impl Metadata {
    pub fn revision(&self) -> u64 {
        self.revision
    }

    fn changed(&mut self) {
        self.revision = self.revision.wrapping_add(1);
    }

    pub(super) fn new(launch_folder: PathBuf) -> Self {
        Self {
            launch_folder,
            ..Self::default()
        }
    }

    /// The last shell report, with a remote host when one was named.
    pub fn reported_folder(&self) -> Option<(&Path, Option<&str>)> {
        self.remote
            .as_ref()
            .map(|(host, path)| (path.as_path(), Some(host.as_str())))
            .or_else(|| {
                #[cfg(windows)]
                if let Some(path) = &self.reported_only {
                    return Some((path.as_path(), None));
                }
                self.local.as_deref().map(|path| (path, None))
            })
    }

    pub fn external_folder(&self) -> Option<&Path> {
        self.external.as_deref()
    }

    /// The local folder and optional remote location that Files and Git follow.
    pub fn effective_folder(&self) -> (&Path, Option<(&str, &Path)>) {
        if let Some(path) = self.external_folder() {
            return (path, None);
        }
        (
            self.local.as_deref().unwrap_or(&self.launch_folder),
            self.remote
                .as_ref()
                .map(|(host, path)| (host.as_str(), path.as_path())),
        )
    }

    fn folder(&mut self, folder: PathBuf, host: Option<String>) {
        self.changed();
        self.folder_reports += 1;
        self.external = None;
        match host {
            Some(host) => self.remote = Some((host, folder)),
            None => {
                self.remote = None;
                #[cfg(windows)]
                {
                    if !can_follow_folder(&folder, &self.launch_folder, local_drive) {
                        self.reported_only = Some(folder);
                        return;
                    }
                    self.reported_only = None;
                }
                self.local = Some(folder);
            }
        }
    }

    fn publish_status(&mut self) {
        let mut state = self.records.shows();
        // Codex can keep working with an unanswered queued question.
        // Both phases of its blinking title describe the same wait.
        if state == Some(State::Working)
            && let Some((indicator, title)) = self.title.split_once("] ")
            && matches!(indicator, "[ ! " | "[ . " | "[!" | "[.")
            && (title == "Action Required" || title.starts_with("Action Required | "))
        {
            state = Some(State::Blocked);
        }
        if self.published_status != state {
            self.published_status = state;
            self.commands.status(state);
        }
    }

    fn restate(&mut self, observe: bool) -> MetadataChange {
        self.changed();
        let mut change = MetadataChange::default();
        if self.records.restate() {
            self.publish_status();
            change.blocked = self.records.shows() == Some(State::Blocked);
            if observe
                && let Some((id, record)) = self.records.shown()
                && record.state.notifies()
            {
                change.notice = Some(MetadataNotice::Agent {
                    title: self.title.clone(),
                    app: self.records.app(id).map(str::to_owned),
                    record: record.clone(),
                });
            }
        }
        change
    }

    fn mark(
        &mut self,
        mark: Mark,
        holder: Holder,
        now: Instant,
        observe: bool,
    ) -> Option<MetadataChange> {
        self.records.mark(&mark, holder);
        match mark {
            Mark::Prompt(click) => {
                self.shell = Shell::Prompting(click);
                Some(self.restate(observe))
            }
            Mark::Input => {
                self.shell = self.shell.reads();
                self.changed();
                None
            }
            Mark::Output => {
                self.started_at = Some(now);
                self.shell = Shell::Busy;
                self.changed();
                self.ended.take().map(|_| MetadataChange::default())
            }
            Mark::Done(status) => {
                let changed = self.ended != status;
                self.ended = status;
                if changed {
                    self.changed();
                }
                self.command_duration = self
                    .started_at
                    .take()
                    .map(|start| now.duration_since(start));
                let notice = self.command_duration.filter(|_| observe).map(|elapsed| {
                    MetadataNotice::Command {
                        title: self.title.clone(),
                        status,
                        elapsed,
                    }
                });
                (changed || notice.is_some()).then_some(MetadataChange {
                    blocked: false,
                    notice,
                })
            }
        }
    }

    /// Applies only parsed events. Ordinary text never enters this path.
    pub(in crate::term) fn publish(
        shared: &Mutex<Self>,
        listener: Option<&Listener>,
        events: &UnboundedSender<PtyEvent>,
        event: PtyEvent,
    ) {
        let observed = !events.is_closed();
        let send = |event| {
            let _ = events.unbounded_send(event);
        };
        let metadata = || shared.lock().expect("pty: metadata");
        let change = match event {
            PtyEvent::Title(title) => {
                {
                    let mut metadata = metadata();
                    if metadata.title != title {
                        metadata.title.clone_from(&title);
                        metadata.publish_status();
                        metadata.changed();
                    }
                }
                send(PtyEvent::Title(title));
                return;
            }
            PtyEvent::Folder(path, host) => {
                #[cfg(test)]
                let event = PtyEvent::Folder(path.clone(), host.clone());
                metadata().folder(path, host);
                #[cfg(test)]
                send(event);
                #[cfg(not(test))]
                send(PtyEvent::FolderChanged);
                return;
            }
            PtyEvent::Mark(mark, holder) => {
                let change = metadata().mark(mark, holder, Instant::now(), observed);
                #[cfg(test)]
                send(PtyEvent::Mark(mark, holder));
                change
            }
            PtyEvent::Status(status, owner) => {
                #[cfg(test)]
                let observed_event = PtyEvent::Status(status.clone(), owner);
                let change = match status {
                    Status::Query => {
                        if let Some(listener) = listener {
                            listener.write(status::REPLY.as_bytes());
                        }
                        None
                    }
                    status => {
                        let mut metadata = metadata();
                        match status {
                            Status::Report(id, record) => {
                                metadata.records.report(id, record, owner)
                            }
                            Status::Clear(id) => metadata.records.clear(id.as_deref()),
                            Status::Query => unreachable!(),
                        }
                        Some(metadata.restate(observed))
                    }
                };
                #[cfg(test)]
                send(observed_event);
                change
            }
            PtyEvent::Ask(Ask::Progress(progress), owner) => {
                #[cfg(test)]
                send(PtyEvent::Ask(Ask::Progress(progress), owner));
                let mut metadata = metadata();
                metadata.records.progress(progress, owner);
                Some(metadata.restate(observed))
            }
            PtyEvent::Ask(ask, _owner) => {
                if let Some(listener) = listener.filter(|listener| listener.desktop.is_some()) {
                    let title = if matches!(ask, Ask::Show(_)) {
                        metadata().title.to_string()
                    } else {
                        String::new()
                    };
                    listener.desktop(super::DesktopEvent::Notice { ask, title });
                } else if observed {
                    let title = if matches!(ask, Ask::Show(_)) {
                        metadata().title.clone()
                    } else {
                        Arc::default()
                    };
                    #[cfg(test)]
                    send(PtyEvent::Ask(ask.clone(), _owner));
                    send(PtyEvent::Desktop(ask, title));
                }
                None
            }
            PtyEvent::Reset => {
                let mut metadata = metadata();
                metadata.title = Arc::default();
                metadata.records.reset();
                let change = metadata.restate(observed);
                drop(metadata);
                #[cfg(test)]
                send(PtyEvent::Reset);
                Some(change)
            }
            PtyEvent::Clipboard(packet)
                if listener.is_some_and(|listener| listener.desktop.is_some()) =>
            {
                listener
                    .expect("desktop sink")
                    .desktop(super::DesktopEvent::Clipboard(packet));
                return;
            }
            event => {
                send(event);
                None
            }
        };
        if observed && let Some(change) = change {
            send(PtyEvent::Metadata(change));
        }
    }
}

#[cfg(windows)]
fn can_follow_folder(folder: &Path, launch: &Path, local_drive: impl Fn(u8) -> bool) -> bool {
    use std::path::{Component, Prefix};

    fn prefix(path: &Path) -> Option<Prefix<'_>> {
        match path.components().next()? {
            Component::Prefix(prefix) if path.is_absolute() => Some(prefix.kind()),
            _ => None,
        }
    }

    fn share(prefix: Prefix<'_>) -> Option<(&std::ffi::OsStr, &std::ffi::OsStr)> {
        match prefix {
            Prefix::UNC(host, name) | Prefix::VerbatimUNC(host, name) => Some((host, name)),
            _ => None,
        }
    }

    match prefix(folder) {
        Some(Prefix::Disk(letter) | Prefix::VerbatimDisk(letter)) => {
            matches!(prefix(launch), Some(Prefix::Disk(start) | Prefix::VerbatimDisk(start)) if start == letter)
                || local_drive(letter)
        }
        Some(network @ (Prefix::UNC(..) | Prefix::VerbatimUNC(..))) => {
            // WSL's provider is local. A normal share needs an explicitly selected launch root.
            crate::term::wsl::split(folder).is_some()
                || prefix(launch)
                    .and_then(share)
                    .zip(share(network))
                    .is_some_and(|((start_host, start_name), (host, name))| {
                        start_host.eq_ignore_ascii_case(host)
                            && start_name.eq_ignore_ascii_case(name)
                    })
        }
        _ => false,
    }
}

#[cfg(windows)]
fn local_drive(letter: u8) -> bool {
    use windows_sys::Win32::{
        Storage::FileSystem::GetDriveTypeW,
        System::WindowsProgramming::{DRIVE_CDROM, DRIVE_FIXED, DRIVE_RAMDISK, DRIVE_REMOVABLE},
    };

    let root = [u16::from(letter), b':' as u16, b'\\' as u16, 0];
    // SAFETY: root is a NUL-terminated UTF-16 drive root.
    matches!(
        unsafe { GetDriveTypeW(root.as_ptr()) },
        DRIVE_FIXED | DRIVE_REMOVABLE | DRIVE_CDROM | DRIVE_RAMDISK
    )
}

impl Pty {
    /// Read only what the caller needs. The callback must not acquire another Runtime lock.
    pub fn with_metadata<T>(&self, read: impl FnOnce(&Metadata) -> T) -> T {
        read(&self.metadata.lock().expect("pty: metadata"))
    }

    /// Application/CLI input acknowledges finished records. Automatic replies use write instead.
    pub fn user_input(&self, bytes: impl Into<Cow<'static, [u8]>>) -> Option<MetadataChange> {
        self.accept_user_input(bytes, None).ok().flatten()
    }

    pub fn try_user_input(&self, bytes: Vec<u8>, limit: usize) -> std::io::Result<()> {
        self.accept_user_input(bytes, Some(limit)).map(|_| ())
    }

    fn accept_user_input(
        &self,
        bytes: impl Into<Cow<'static, [u8]>>,
        limit: Option<usize>,
    ) -> std::io::Result<Option<MetadataChange>> {
        // Exercise the real input entry points without consuming legacy records.
        #[cfg(test)]
        if let Some(probe) = self.worker.probe.get() {
            return probe.input(bytes.into().into_owned(), limit).map(|()| None);
        }
        let mut metadata = self.metadata.lock().expect("pty: metadata");
        let bytes = bytes.into();
        // The scanner can hold Term. Metadata precedes Worker when both are held.
        self.worker
            .while_running(|channel| {
                if !bytes.is_empty() {
                    match limit {
                        Some(limit) => channel.send_bounded_input(bytes, limit)?,
                        None => channel
                            .send(Msg::Input(bytes))
                            .map_err(std::io::Error::other)?,
                    }
                }
                Ok(metadata.records.seen().then(|| metadata.restate(true)))
            })
            .ok_or_else(|| {
                std::io::Error::new(std::io::ErrorKind::BrokenPipe, "Terminal is stopping")
            })?
    }

    /// Publishes a Herdr result only while its shell report count is current.
    /// None for the count clears the external integration on departure.
    pub fn update_herdr(
        &self,
        observed_at: Option<u64>,
        folder: Option<PathBuf>,
        agents: &[(String, Record)],
    ) -> Option<MetadataChange> {
        publish_herdr(&self.metadata, &self.worker, observed_at, folder, agents)
    }

    pub fn herdr_target(&self) -> HerdrTarget {
        HerdrTarget {
            pid: self.pid,
            metadata: Arc::downgrade(&self.metadata),
            worker: Arc::downgrade(&self.worker),
            #[cfg(unix)]
            master: Arc::downgrade(&self.master),
        }
    }
}

/// The information a Herdr monitor needs, without extending the Terminal's lifetime.
pub struct HerdrTarget {
    pid: u32,
    metadata: std::sync::Weak<Mutex<Metadata>>,
    worker: std::sync::Weak<super::Worker>,
    #[cfg(unix)]
    master: std::sync::Weak<Mutex<Option<std::fs::File>>>,
}

impl HerdrTarget {
    pub(crate) fn pid(&self) -> u32 {
        self.pid
    }

    pub(crate) fn folder_reports(&self) -> Option<u64> {
        let metadata = self.metadata.upgrade()?;
        let worker = self.worker.upgrade()?;
        let metadata = metadata.lock().expect("pty: metadata");
        worker.while_running(|_| metadata.folder_reports)
    }

    #[cfg(unix)]
    pub(crate) fn foreground(&self) -> std::io::Result<Option<i32>> {
        let Some(master) = self.master.upgrade() else {
            return Ok(None);
        };
        match master.lock().unwrap().as_ref() {
            Some(master) => crate::term::unix::foreground(master),
            None => Ok(None),
        }
    }

    pub(crate) fn update(
        &self,
        observed_at: Option<u64>,
        folder: Option<PathBuf>,
        agents: &[(String, Record)],
    ) -> Option<MetadataChange> {
        let metadata = self.metadata.upgrade()?;
        let worker = self.worker.upgrade()?;
        publish_herdr(&metadata, &worker, observed_at, folder, agents)
    }
}

fn publish_herdr(
    metadata: &Mutex<Metadata>,
    worker: &super::Worker,
    observed_at: Option<u64>,
    folder: Option<PathBuf>,
    agents: &[(String, Record)],
) -> Option<MetadataChange> {
    let mut metadata = metadata.lock().expect("pty: metadata");
    worker
        .while_running(|_| {
            if observed_at.is_some_and(|count| count != metadata.folder_reports) {
                return None;
            }
            let mut changed = metadata.records.herdr(agents);
            if let Some(folder) = folder {
                if metadata.external.as_ref() != Some(&folder) {
                    metadata.external = Some(folder);
                    changed = true;
                }
            } else if observed_at.is_none() {
                changed |= metadata.external.take().is_some();
            }
            changed.then(|| metadata.restate(true))
        })
        .flatten()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(windows)]
    #[test]
    fn folder_following_honors_local_drives_and_the_selected_share() {
        let launch = Path::new(r"C:\work");
        let local_drive = |letter| letter == b'C';
        let follow = |path| can_follow_folder(Path::new(path), launch, local_drive);
        assert!(follow(r"C:\another"));
        assert!(follow(r"\\wsl.localhost\Ubuntu\home\developer"));
        assert!(!follow(r"C:relative"));
        assert!(!follow(r"Z:\work"));
        assert!(!follow(r"\\workspace.example\team\project"));

        let launch = Path::new(r"\\workspace.example\team\project");
        assert!(can_follow_folder(
            Path::new(r"\\WORKSPACE.EXAMPLE\TEAM\other"),
            launch,
            local_drive
        ));
        assert!(!can_follow_folder(
            Path::new(r"\\workspace.example\another-share\project"),
            launch,
            local_drive
        ));
    }

    #[cfg(windows)]
    #[test]
    fn metadata_keeps_the_report_and_the_effective_folder_separate() {
        let launch = PathBuf::from(r"C:\work");
        let valid = PathBuf::from(r"C:\current");
        let outside = PathBuf::from(r"\\workspace.example\team");
        let mut metadata = Metadata::new(launch);
        metadata.folder(valid.clone(), None);
        metadata.folder(outside.clone(), None);
        assert_eq!(metadata.reported_folder(), Some((outside.as_path(), None)));
        assert_eq!(metadata.effective_folder(), (valid.as_path(), None));
    }

    #[test]
    fn queued_question_refines_only_working_and_deduplicates_blinks() {
        use crate::term::RuntimeAgentEvent;
        let metadata = Mutex::new(Metadata::default());
        let (sender, _events) = futures::channel::mpsc::unbounded();
        let report = |event| Metadata::publish(&metadata, None, &sender, event);
        let title = |s: &str| report(PtyEvent::Title(s.into()));
        title("[!] Action Required | unrelated");
        title("working");
        report(PtyEvent::Ask(
            Ask::Progress(crate::term::notify::Progress::Indeterminate),
            None,
        ));
        title("[ ! ] Action Required | test");
        title("[ . ] Action Required | test");
        title("[!] Action Required | test");
        title("working");
        let events = metadata.lock().unwrap().commands.take_agent_events();
        let states: Vec<_> = events
            .into_iter()
            .map(|event| {
                let RuntimeAgentEvent::Status { state, .. } = event else {
                    panic!()
                };
                state.unwrap()
            })
            .collect();
        assert_eq!(states, [State::Working, State::Blocked, State::Working]);
    }

    #[test]
    fn queued_desktop_effects_keep_their_event_time_title_and_record() {
        let metadata = Mutex::new(Metadata::default());
        let (sender, mut events) = futures::channel::mpsc::unbounded();
        let report = |event| Metadata::publish(&metadata, None, &sender, event);
        let blocked = Record {
            state: State::Blocked,
            kind: None,
            progress: None,
            app: Some("agent".into()),
            title: None,
            msg: Some("waiting".into()),
        };
        report(PtyEvent::Title("first".into()));
        report(PtyEvent::Status(
            Status::Report("job".into(), blocked.clone()),
            Some(10),
        ));
        report(PtyEvent::Title("second".into()));
        report(PtyEvent::Status(
            Status::Clear(Some("job".into())),
            Some(10),
        ));

        let state = metadata.lock().unwrap();
        assert_eq!(&*state.title, "second");
        assert_eq!(state.records.shows(), None);
        drop(state);
        let mut changes = Vec::new();
        while let Ok(event) = events.try_recv() {
            if let PtyEvent::Metadata(change) = event {
                changes.push(change);
            }
        }
        assert_eq!(changes.len(), 2);
        assert!(changes[0].blocked);
        let Some(MetadataNotice::Agent { title, app, record }) = &changes[0].notice else {
            panic!("expected the queued agent notification");
        };
        assert_eq!(&**title, "first");
        assert_eq!(app.as_deref(), Some("agent"));
        assert_eq!(record, &blocked);
        assert!(changes[1].notice.is_none());
    }
}
