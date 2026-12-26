use std::{
    borrow::Cow,
    io,
    panic::{AssertUnwindSafe, catch_unwind},
    process::ExitStatus,
    sync::{Arc, Condvar, Mutex, OnceLock, Weak},
    task::Waker,
    thread::{self, JoinHandle},
    time::{Duration, Instant},
};

use alacritty_terminal::event_loop::{EventLoopSender, LoopExit, Msg};
use futures::channel::mpsc::UnboundedSender;

use super::{Pty, PtyEvent};

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ShutdownOutcome {
    Exited(Option<ExitStatus>),
    Stopped,
    Failed(String),
}

#[derive(Default)]
struct State {
    channel: Option<EventLoopSender>,
    thread: Option<JoinHandle<()>>,
    outcome: Option<ShutdownOutcome>,
    completion_waker: Option<Waker>,
}

#[derive(Default)]
pub(crate) struct Worker {
    #[cfg(test)]
    pub(super) probe: OnceLock<super::writer_probe::Route>,
    #[cfg(test)]
    pub(super) capture: OnceLock<std::sync::mpsc::SyncSender<Vec<u8>>>,
    state: Mutex<State>,
    finished: Condvar,
}

static WORKERS: OnceLock<Mutex<Vec<Weak<Worker>>>> = OnceLock::new();

impl Worker {
    pub(super) fn start(
        self: &Arc<Self>,
        channel: EventLoopSender,
        pid: u32,
        events: UnboundedSender<PtyEvent>,
        run: impl FnOnce() -> io::Result<LoopExit> + Send + 'static,
    ) -> io::Result<()> {
        let mut state = self.state.lock().unwrap();
        let worker = self.clone();
        state.thread = Some(thread::Builder::new().name("loomterm-pty".into()).spawn(
            move || {
                let outcome = match catch_unwind(AssertUnwindSafe(run)) {
                    Ok(Ok(LoopExit::Exited(status))) => ShutdownOutcome::Exited(status),
                    Ok(Ok(LoopExit::Stopped)) => ShutdownOutcome::Stopped,
                    Ok(Err(error)) => ShutdownOutcome::Failed(error.to_string()),
                    Err(_) => ShutdownOutcome::Failed("PTY worker panicked".into()),
                };
                match &outcome {
                    ShutdownOutcome::Failed(error) => {
                        log::error!("pty {pid}: shutdown failed: {error}")
                    }
                    _ => log::info!("pty {pid}: runtime released: {outcome:?}"),
                }
                let _ = events.unbounded_send(PtyEvent::Closed(outcome.clone()));
                let waker = {
                    let mut state = worker.state.lock().unwrap();
                    state.channel.take();
                    state.outcome = Some(outcome);
                    worker.finished.notify_all();
                    state.completion_waker.take()
                };
                if let Some(waker) = waker {
                    waker.wake();
                }
            },
        )?);
        state.channel = Some(channel);
        drop(state);
        let mut workers = WORKERS.get_or_init(Mutex::default).lock().unwrap();
        workers.retain(|worker| worker.strong_count() != 0);
        workers.push(Arc::downgrade(self));
        Ok(())
    }

    pub(super) fn send(&self, message: Msg) {
        if let Some(channel) = &self.state.lock().unwrap().channel {
            let _ = channel.send(message);
        }
    }

    pub(super) fn disable(&self) {
        self.state.lock().unwrap().channel.take();
    }

    /// Callers holding Term take this lock second, as the parser does for replies.
    pub(super) fn while_running<T>(
        &self,
        operation: impl FnOnce(&EventLoopSender) -> T,
    ) -> Option<T> {
        self.state.lock().unwrap().channel.as_ref().map(operation)
    }

    pub(super) fn write(&self, bytes: impl Into<Cow<'static, [u8]>>) {
        let bytes = bytes.into();
        if !bytes.is_empty() {
            #[cfg(test)]
            if let Some(probe) = self.probe.get() {
                probe.reply(bytes.into_owned());
                return;
            }
            #[cfg(test)]
            if let Some(tx) = self.capture.get() {
                let _ = tx.try_send(bytes.to_vec());
            }
            self.send(Msg::Input(bytes));
        }
    }

    /// After this takes the channel, further input and resize messages are ignored.
    pub(crate) fn stop(&self) -> bool {
        let mut state = self.state.lock().unwrap();
        state
            .channel
            .take()
            .is_some_and(|channel| channel.send(Msg::Shutdown).is_ok())
    }

    pub(crate) fn wait(&self, timeout: Duration) -> Option<ShutdownOutcome> {
        let (mut state, _) = self
            .finished
            .wait_timeout_while(self.state.lock().unwrap(), timeout, |state| {
                state.outcome.is_none()
            })
            .unwrap();
        let result = state.outcome.clone()?;
        // The worker has released its resources and will not access state again.
        if let Some(thread) = state.thread.take()
            && thread.join().is_err()
        {
            let failed = ShutdownOutcome::Failed("PTY worker panicked after cleanup".into());
            state.outcome = Some(failed.clone());
            return Some(failed);
        }
        Some(result)
    }

    fn needs_join(&self) -> bool {
        self.state.lock().unwrap().thread.is_some()
    }
}

impl Pty {
    /// Requests shutdown once. Resource reclamation continues on the PTY worker.
    pub fn stop(&self) -> bool {
        self.worker.stop()
    }

    /// Waits for resource release and joins the worker. A timeout leaves cleanup in progress.
    pub fn wait_for_shutdown(&self, timeout: Duration) -> Option<ShutdownOutcome> {
        self.worker.wait(timeout)
    }

    /// Registers one completion wakeup; the latest registration replaces the previous one.
    /// The wakeup may run on the PTY worker. It must return promptly without accessing
    /// this worker, since a concurrent shutdown waiter can be joining it.
    pub fn wake_on_shutdown(&self, waker: Waker) {
        let mut state = self.worker.state.lock().unwrap();
        if state.outcome.is_none() {
            let replaced = state.completion_waker.replace(waker);
            drop(state);
            drop(replaced);
        } else {
            drop(state);
            waker.wake();
        }
    }
}

impl Drop for Pty {
    fn drop(&mut self) {
        self.stop();
    }
}

/// Workers whose shutdown has been requested from this process.
pub struct Stopping(Vec<Arc<Worker>>);

pub fn stop_all() -> Stopping {
    let Some(workers) = WORKERS.get() else {
        return Stopping(Vec::new());
    };
    let mut workers = workers.lock().unwrap();
    let mut live = Vec::new();
    workers.retain(|weak| {
        if let Some(worker) = weak.upgrade() {
            if worker.needs_join() {
                worker.stop();
                live.push(worker);
                true
            } else {
                false
            }
        } else {
            false
        }
    });
    Stopping(live)
}

impl Stopping {
    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    /// Joins all stopped workers within a shared time budget.
    pub fn wait(&self, timeout: Duration) -> bool {
        let deadline = Instant::now() + timeout;
        self.0.iter().all(|worker| {
            worker
                .wait(deadline.saturating_duration_since(Instant::now()))
                .is_some()
        })
    }
}
