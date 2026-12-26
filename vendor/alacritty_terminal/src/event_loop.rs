//! The main event loop which performs I/O on the pseudoterminal.
//! Loomterm adds a synchronous entry point and an explicit exit result.

use std::borrow::Cow;
use std::collections::VecDeque;
use std::fmt::{self, Display, Formatter};
use std::fs::File;
use std::io::{self, ErrorKind, Read, Write};
use std::num::NonZeroUsize;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::mpsc::{self, Receiver, Sender, TryRecvError};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use log::error;
use polling::{Event as PollingEvent, Events, PollMode, Poller};

use crate::event::{self, Event, EventListener, WindowSize};
use crate::grid::{Dimensions, HistoryActivity};
use crate::input::{CommitCheck, CommitWork, PendingInput, Step};
use crate::sync::FairMutex;
use crate::term::Term;
use crate::{thread, tty};
use vte::ansi;

/// Max bytes to read from the PTY before forced terminal synchronization.
pub(crate) const READ_BUFFER_SIZE: usize = 0x10_0000;

/// Max bytes to read from the PTY while the terminal is locked.
const MAX_LOCKED_READ: usize = u16::MAX as usize;
const HISTORY_IDLE: Duration = Duration::from_secs(2);
const HISTORY_BATCH_DELAY: Duration = Duration::from_millis(1);
const HISTORY_LOCK_RETRY: Duration = Duration::from_millis(10);
const HISTORY_BATCH_ROWS: usize = 64;
const HISTORY_BATCH_CELLS: usize = 8192;

/// Messages that may be sent to the `EventLoop`.
#[derive(Debug)]
pub enum Msg {
    /// Data that should be written to the PTY.
    Input(Cow<'static, [u8]>),
    BoundedInput(BoundedInput),
    Commit(CommitWork),

    /// Indicates that the `EventLoop` should shut down, as Alacritty is shutting down.
    Shutdown,

    /// Instruction to resize the PTY.
    Resize(WindowSize),
    ResizeChecked(CheckedResize),
}

pub use crate::input::CheckedResize;

/// Terminal process exit or an explicit stop request.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LoopExit {
    Stopped,
    Exited(Option<std::process::ExitStatus>),
}

/// The main event loop.
///
/// Handles all the PTY I/O and runs the PTY parser which updates terminal
/// state.
pub struct EventLoop<T: tty::EventedPty, U: EventListener> {
    poll: Arc<Poller>,
    pty: T,
    rx: PeekableReceiver<Msg>,
    tx: Sender<Msg>,
    queued_input: Arc<AtomicUsize>,
    terminal: Arc<FairMutex<Term<U>>>,
    event_proxy: U,
    history: Arc<HistoryActivity>,
    drain_on_exit: bool,
    ref_test: bool,
}

impl<T, U> EventLoop<T, U>
where
    T: tty::EventedPty + event::OnResize + Send + 'static,
    U: EventListener + Send + 'static,
{
    /// Create a new event loop.
    pub fn new(
        terminal: Arc<FairMutex<Term<U>>>,
        event_proxy: U,
        pty: T,
        drain_on_exit: bool,
        ref_test: bool,
    ) -> io::Result<EventLoop<T, U>> {
        let (tx, rx) = mpsc::channel();
        let poll = Arc::new(Poller::new()?);
        let history = Arc::new(HistoryActivity::new(&poll));
        terminal.lock().attach_history(history.clone());
        Ok(EventLoop {
            poll,
            pty,
            tx,
            queued_input: Arc::default(),
            rx: PeekableReceiver::new(rx),
            terminal,
            event_proxy,
            history,
            drain_on_exit,
            ref_test,
        })
    }

    pub fn channel(&self) -> EventLoopSender {
        EventLoopSender {
            sender: self.tx.clone(),
            poller: self.poll.clone(),
            queued_input: self.queued_input.clone(),
        }
    }

    /// Drain the channel.
    ///
    /// Returns `false` when a shutdown message was received.
    fn drain_recv_channel(&mut self, state: &mut State) -> io::Result<bool> {
        let mut try_commit = false;
        while let Some(msg) = self.rx.recv() {
            match msg {
                Msg::Input(input) => state.write_list.push_back(QueuedInput::Direct(input)),
                Msg::BoundedInput(input) => state.write_list.push_back(QueuedInput::Bounded(input)),
                Msg::Resize(window_size) => self.pty.on_resize(window_size),
                Msg::ResizeChecked(request) => {
                    state.write_list.push_back(QueuedInput::Commit(CommitWork::resize(request)));
                    try_commit = true;
                },
                Msg::Commit(work) => {
                    state.write_list.push_back(QueuedInput::Commit(work));
                    try_commit = true;
                },
                Msg::Shutdown => return Ok(false),
            }
        }

        // A barrier or a now-denied pending write can advance on notification
        // even when the Unix descriptor remains full.
        if try_commit {
            self.pty_write(state)?;
        }
        Ok(true)
    }

    #[inline]
    fn pty_read<X>(
        &mut self,
        state: &mut State,
        buf: &mut [u8],
        mut writer: Option<&mut X>,
    ) -> io::Result<()>
    where
        X: Write,
    {
        let mut unprocessed = 0;
        let mut processed = 0;

        // Reserve the next terminal lock for PTY reading.
        let _terminal_lease = Some(self.terminal.lease());
        let mut terminal = None;

        loop {
            // Read from the PTY.
            match self.pty.reader().read(&mut buf[unprocessed..]) {
                // This is received on Windows/macOS when no more data is readable from the PTY.
                Ok(0) if unprocessed == 0 => break,
                Ok(got) => unprocessed += got,
                Err(err) => match err.kind() {
                    ErrorKind::Interrupted | ErrorKind::WouldBlock => {
                        // Go back to mio if we're caught up on parsing and the PTY would block.
                        if unprocessed == 0 {
                            break;
                        }
                    },
                    _ => return Err(err),
                },
            }

            // Attempt to lock the terminal.
            let terminal = match &mut terminal {
                Some(terminal) => terminal,
                None => terminal.insert(match self.terminal.try_lock_unfair() {
                    // Force block if we are at the buffer size limit.
                    None if unprocessed >= READ_BUFFER_SIZE => self.terminal.lock_unfair(),
                    None => continue,
                    Some(terminal) => terminal,
                }),
            };

            // Write a copy of the bytes to the ref test file.
            if let Some(writer) = &mut writer {
                writer.write_all(&buf[..unprocessed]).unwrap();
            }

            // Parse the incoming bytes.
            state.parser.advance(&mut **terminal, &buf[..unprocessed]);

            processed += unprocessed;
            unprocessed = 0;

            // Assure we're not blocking the terminal too long unnecessarily.
            if processed >= MAX_LOCKED_READ {
                break;
            }
        }

        if processed > 0 {
            let pending = terminal.as_mut().is_some_and(|term| term.history_pending());
            state.history_due = pending.then(|| Instant::now() + HISTORY_IDLE);
        }

        // Queue terminal redraw unless all processed bytes were synchronized.
        if state.parser.sync_bytes_count() < processed && processed > 0 {
            self.event_proxy.send_event(Event::Wakeup);
        }

        Ok(())
    }

    #[inline]
    fn pty_write(&mut self, state: &mut State) -> io::Result<()> {
        state.ensure_next();

        'write_many: while let Some(mut current) = state.take_current() {
            if let QueuedInput::Commit(work) = current.source {
                if let Err(work) = self.pty.queue_commit(work) {
                    match work.into_resize() {
                        Ok(request) => request.commit(|size| self.pty.resize_checked(size)),
                        Err(mut work) => loop {
                            match work.advance_input(self.pty.writer()) {
                                Step::Progress => continue,
                                Step::Complete => break,
                                Step::Pending => {
                                    state.set_current(Some(Writing::new(QueuedInput::Commit(work))));
                                    break 'write_many;
                                },
                            }
                        },
                    }
                }
                state.goto_next();
                continue;
            }
            'write_one: loop {
                match self.pty.writer().write(current.remaining_bytes()) {
                    Ok(0) => {
                        state.set_current(Some(current));
                        break 'write_many;
                    },
                    Ok(n) => {
                        current.advance(n);
                        if current.finished() {
                            state.goto_next();
                            break 'write_one;
                        }
                    },
                    Err(err) => {
                        state.set_current(Some(current));
                        match err.kind() {
                            ErrorKind::Interrupted | ErrorKind::WouldBlock => break 'write_many,
                            _ => return Err(err),
                        }
                    },
                }
            }
        }

        Ok(())
    }

    pub fn spawn(self) -> JoinHandle<(Self, State)> {
        thread::spawn_named("PTY reader", move || {
            let (event_loop, state, outcome) = self.run();
            if let Err(error) = outcome {
                error!("PTY event loop: {error}");
            }
            (event_loop, state)
        })
    }

    fn maintain_history(&self, state: &mut State) {
        let now = Instant::now();
        if self.history.take() {
            state.history_due = Some(now + HISTORY_IDLE);
        }
        if state.history_due.is_none_or(|due| now < due) {
            return;
        }
        let Some(mut terminal) = self.terminal.try_lock() else {
            state.history_due = Some(now + HISTORY_LOCK_RETRY);
            return;
        };
        // Access may arrive while the poller is waking or before this lock is acquired.
        if self.history.take() {
            state.history_due = Some(Instant::now() + HISTORY_IDLE);
            return;
        }
        let limit = (HISTORY_BATCH_CELLS / terminal.columns()).clamp(1, HISTORY_BATCH_ROWS);
        terminal.compact_history_batch(limit);
        state.history_due = terminal.history_pending().then(|| Instant::now() + HISTORY_BATCH_DELAY);
    }

    /// Run on the calling worker and return the still-owned PTY with its exit reason.
    pub fn run(mut self) -> (Self, State, io::Result<LoopExit>) {
        let mut state = State::default();
        let mut buf = [0u8; READ_BUFFER_SIZE];

        let poll_opts = PollMode::Level;
        let mut interest = PollingEvent::readable(0);

        // Register TTY through EventedRW interface.
        if let Err(err) = unsafe { self.pty.register(&self.poll, interest, poll_opts) } {
            return (self, state, Err(err));
        }

        let mut events = Events::with_capacity(NonZeroUsize::new(1024).unwrap());

        let mut pipe = if self.ref_test {
            Some(File::create("./alacritty.recording").expect("create alacritty recording"))
        } else {
            None
        };

        let outcome = 'event_loop: loop {
            let sync = state.parser.sync_timeout().sync_timeout();
            let timeout = sync.or(state.history_due)
                .map(|due| due.saturating_duration_since(Instant::now()));

            events.clear();
            if let Err(err) = self.poll.wait(&mut events, timeout) {
                match err.kind() {
                    ErrorKind::Interrupted => continue,
                    _ => break 'event_loop Err(err),
                }
            }

            // Handle channel events, if there are any.
            match self.drain_recv_channel(&mut state) {
                Ok(true) => (),
                Ok(false) => break Ok(LoopExit::Stopped),
                Err(err) => break Err(err),
            }

            for event in events.iter() {
                match event.key {
                    tty::PTY_CHILD_EVENT_TOKEN => {
                        if let Some(tty::ChildEvent::Exited(status)) =
                            self.pty.next_child_event()
                        {
                            if self.drain_on_exit {
                                let _ = self.pty_read(&mut state, &mut buf, pipe.as_mut());
                            }
                            let mut terminal = self.terminal.lock();
                            // No further poll will expire a synchronized update after the child exits.
                            if state.parser.sync_timeout().sync_timeout().is_some() {
                                state.parser.stop_sync(&mut *terminal);
                            }
                            if let Some(status) = status {
                                self.event_proxy.send_event(Event::ChildExit(status));
                            }
                            terminal.exit();
                            drop(terminal);
                            self.event_proxy.send_event(Event::Wakeup);
                            break 'event_loop Ok(LoopExit::Exited(status));
                        }
                    },

                    tty::PTY_READ_WRITE_TOKEN => {
                        if event.is_interrupt() {
                            // Don't try to do I/O on a dead PTY.
                            continue;
                        }

                        if event.readable {
                            if let Err(err) = self.pty_read(&mut state, &mut buf, pipe.as_mut())
                            {
                                // On Linux, a `read` on the master side of a PTY can fail
                                // with `EIO` if the client side hangs up.  In that case,
                                // just loop back round for the inevitable `Exited` event.
                                // This sucks, but checking the process is either racy or
                                // blocking.
                                #[cfg(target_os = "linux")]
                                if err.raw_os_error() == Some(libc::EIO) {
                                    continue;
                                }

                                break 'event_loop Err(err);
                            }
                        }

                        if event.writable {
                            if let Err(err) = self.pty_write(&mut state) {
                                break 'event_loop Err(err);
                            }
                        }
                    },
                    _ => (),
                }
            }

            if state.parser.sync_timeout().sync_timeout().is_some_and(|due| due <= Instant::now()) {
                let mut terminal = self.terminal.lock();
                state.parser.stop_sync(&mut *terminal);
                state.history_due = terminal.history_pending().then(|| Instant::now() + HISTORY_IDLE);
                self.event_proxy.send_event(Event::Wakeup);
            }

            if self.rx.peek().is_none() && state.parser.sync_timeout().sync_timeout().is_none() {
                self.maintain_history(&mut state);
            }

            // Register write interest if necessary.
            let needs_write = state.needs_write();
            if needs_write != interest.writable {
                interest.writable = needs_write;

                // Re-register with new interest.
                if let Err(err) = self.pty.reregister(&self.poll, interest, poll_opts) {
                    break Err(err);
                }
            }
        };

        let deregistered = self.pty.deregister(&self.poll);
        let outcome = outcome.and_then(|exit| deregistered.map(|()| exit));
        (self, state, outcome)
    }
}

/// Helper type which tracks how much of a buffer has been written.
struct Writing {
    source: QueuedInput,
    written: usize,
}

enum QueuedInput {
    Direct(Cow<'static, [u8]>),
    Bounded(BoundedInput),
    Commit(CommitWork),
}

impl AsRef<[u8]> for QueuedInput {
    fn as_ref(&self) -> &[u8] {
        match self {
            Self::Direct(bytes) => bytes.as_ref(),
            Self::Bounded(input) => input.as_ref(),
            Self::Commit(_) => unreachable!(),
        }
    }
}

#[derive(Debug)]
pub struct BoundedInput {
    bytes: Cow<'static, [u8]>,
    queued: Arc<AtomicUsize>,
}

impl AsRef<[u8]> for BoundedInput {
    fn as_ref(&self) -> &[u8] {
        self.bytes.as_ref()
    }
}

impl BoundedInput {
    fn reserve(
        bytes: Cow<'static, [u8]>,
        queued: &Arc<AtomicUsize>,
        limit: usize,
    ) -> io::Result<Self> {
        queued
            .try_update(Ordering::Relaxed, Ordering::Relaxed, |used| {
                used.checked_add(bytes.len().max(1)).filter(|next| *next <= limit)
            })
            .map_err(|_| io::Error::new(ErrorKind::WouldBlock, "Terminal input queue is full"))?;
        Ok(Self { bytes, queued: queued.clone() })
    }
}

impl Drop for BoundedInput {
    fn drop(&mut self) {
        // The budget follows the allocation through both worker queues and partial PTY writes.
        self.queued.fetch_sub(self.bytes.len().max(1), Ordering::Relaxed);
    }
}

pub struct Notifier(pub EventLoopSender);

impl event::Notify for Notifier {
    fn notify<B>(&self, bytes: B)
    where
        B: Into<Cow<'static, [u8]>>,
    {
        let bytes = bytes.into();
        // Terminal hangs if we send 0 bytes through.
        if bytes.is_empty() {
            return;
        }

        let _ = self.0.send(Msg::Input(bytes));
    }
}

impl event::OnResize for Notifier {
    fn on_resize(&mut self, window_size: WindowSize) {
        let _ = self.0.send(Msg::Resize(window_size));
    }
}

#[derive(Debug)]
pub enum EventLoopSendError {
    /// Error polling the event loop.
    Io(io::Error),

    /// Error sending a message to the event loop.
    Send(mpsc::SendError<Msg>),
}

impl Display for EventLoopSendError {
    fn fmt(&self, f: &mut Formatter<'_>) -> fmt::Result {
        match self {
            EventLoopSendError::Io(err) => err.fmt(f),
            EventLoopSendError::Send(err) => err.fmt(f),
        }
    }
}

impl std::error::Error for EventLoopSendError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            EventLoopSendError::Io(err) => err.source(),
            EventLoopSendError::Send(err) => err.source(),
        }
    }
}

#[derive(Clone)]
pub struct EventLoopSender {
    sender: Sender<Msg>,
    poller: Arc<Poller>,
    queued_input: Arc<AtomicUsize>,
}

impl EventLoopSender {
    pub fn send_commit(
        &self,
        bytes: Vec<u8>,
        check: Option<CommitCheck>,
        limit: usize,
    ) -> io::Result<PendingInput> {
        let input = BoundedInput::reserve(bytes.into(), &self.queued_input, limit)?;
        let (work, pending) = CommitWork::input(input, check);
        match self.send(Msg::Commit(work)) {
            Ok(()) | Err(EventLoopSendError::Io(_)) => Ok(pending),
            Err(EventLoopSendError::Send(_)) => Err(ErrorKind::BrokenPipe.into()),
        }
    }

    pub fn send_bounded_input(
        &self,
        bytes: Cow<'static, [u8]>,
        limit: usize,
    ) -> io::Result<()> {
        let input = BoundedInput::reserve(bytes, &self.queued_input, limit)?;
        self.send(Msg::BoundedInput(input)).map_err(io::Error::other)
    }

    pub fn send(&self, msg: Msg) -> Result<(), EventLoopSendError> {
        self.sender.send(msg).map_err(EventLoopSendError::Send)?;
        self.poller.notify().map_err(EventLoopSendError::Io)
    }
}

/// All of the mutable state needed to run the event loop.
///
/// Contains list of items to write, current write state, etc. Anything that
/// would otherwise be mutated on the `EventLoop` goes here.
#[derive(Default)]
pub struct State {
    write_list: VecDeque<QueuedInput>,
    writing: Option<Writing>,
    parser: ansi::Processor,
    history_due: Option<Instant>,
}

impl State {
    #[inline]
    fn ensure_next(&mut self) {
        if self.writing.is_none() {
            self.goto_next();
        }
    }

    #[inline]
    fn goto_next(&mut self) {
        self.writing = self.write_list.pop_front().map(Writing::new);
    }

    #[inline]
    fn take_current(&mut self) -> Option<Writing> {
        self.writing.take()
    }

    #[inline]
    fn needs_write(&self) -> bool {
        self.writing.is_some() || !self.write_list.is_empty()
    }

    #[inline]
    fn set_current(&mut self, new: Option<Writing>) {
        self.writing = new;
    }
}

impl Writing {
    #[inline]
    fn new(c: QueuedInput) -> Writing {
        Writing { source: c, written: 0 }
    }

    #[inline]
    fn advance(&mut self, n: usize) {
        self.written += n;
    }

    #[inline]
    fn remaining_bytes(&self) -> &[u8] {
        &self.source.as_ref()[self.written..]
    }

    #[inline]
    fn finished(&self) -> bool {
        self.written >= self.source.as_ref().len()
    }
}

struct PeekableReceiver<T> {
    rx: Receiver<T>,
    peeked: Option<T>,
}

impl<T> PeekableReceiver<T> {
    fn new(rx: Receiver<T>) -> Self {
        Self { rx, peeked: None }
    }

    fn peek(&mut self) -> Option<&T> {
        if self.peeked.is_none() {
            self.peeked = self.rx.try_recv().ok();
        }

        self.peeked.as_ref()
    }

    fn recv(&mut self) -> Option<T> {
        if self.peeked.is_some() {
            self.peeked.take()
        } else {
            match self.rx.try_recv() {
                Err(TryRecvError::Disconnected) => panic!("event loop channel closed"),
                res => res.ok(),
            }
        }
    }
}
