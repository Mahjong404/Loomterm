//! Ordered PTY operations whose receipts describe native submission.

use std::fmt;
use std::io::{self, ErrorKind, Write};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::mpsc::{self, Receiver, SyncSender};
use std::time::Duration;

use crate::event::WindowSize;
use crate::event_loop::BoundedInput;

// Leave a commit checkpoint between writes, including on synchronous pipes.
const WRITE_CHUNK: usize = 4096;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum CommitDenial {
    AccessDenied,
    ControlRevoked,
    Busy,
}

impl fmt::Display for CommitDenial {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{self:?}")
    }
}

impl std::error::Error for CommitDenial {}

/// A commit check must be nonblocking. It runs immediately before each
/// native write or resize and must not acquire the terminal or provider lock.
pub type CommitCheck = Arc<dyn Fn() -> Result<(), CommitDenial> + Send + Sync>;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum InputOutcome {
    Committed { bytes: usize },
    Denied { reason: CommitDenial, bytes: usize },
    DeliveryUnknown { bytes: usize },
}

pub struct PendingInput {
    complete: Receiver<InputOutcome>,
    confirmed: Arc<AtomicUsize>,
}

impl PendingInput {
    pub fn try_outcome(&self) -> Option<InputOutcome> {
        match self.complete.try_recv() {
            Ok(outcome) => Some(outcome),
            Err(mpsc::TryRecvError::Empty) => None,
            Err(mpsc::TryRecvError::Disconnected) => Some(InputOutcome::DeliveryUnknown {
                bytes: self.confirmed.load(Ordering::Acquire),
            }),
        }
    }

    /// The timeout does not imply zero bytes were submitted. Never replay based on it.
    pub fn wait(self, timeout: Duration) -> InputOutcome {
        self.complete
            .recv_timeout(timeout)
            .unwrap_or_else(|_| InputOutcome::DeliveryUnknown {
                bytes: self.confirmed.load(Ordering::Acquire),
            })
    }
}

pub(crate) enum Step {
    Progress,
    Pending,
    Complete,
}

struct Input {
    data: BoundedInput,
    check: Option<CommitCheck>,
    complete: Option<SyncSender<InputOutcome>>,
    confirmed: Arc<AtomicUsize>,
    written: usize,
}

impl Input {
    fn advance(&mut self, writer: &mut impl Write) -> Step {
        if let Some(check) = &self.check {
            if let Err(reason) = check() {
                self.finish(InputOutcome::Denied {
                    reason,
                    bytes: self.written,
                });
                return Step::Complete;
            }
        }
        let bytes = self.data.as_ref();
        if bytes.len() == self.written {
            self.finish(InputOutcome::Committed {
                bytes: self.written,
            });
            return Step::Complete;
        }
        let end = bytes.len().min(self.written + WRITE_CHUNK);
        match writer.write(&bytes[self.written..end]) {
            Ok(n) if n > 0 => {
                self.written += n;
                self.confirmed.store(self.written, Ordering::Release);
                if self.written == bytes.len() {
                    self.finish(InputOutcome::Committed {
                        bytes: self.written,
                    });
                    Step::Complete
                } else {
                    Step::Progress
                }
            }
            Err(err) if err.kind() == ErrorKind::Interrupted => Step::Progress,
            Err(err) if err.kind() == ErrorKind::WouldBlock => Step::Pending,
            _ => {
                self.finish(InputOutcome::DeliveryUnknown {
                    bytes: self.written,
                });
                Step::Complete
            }
        }
    }

    fn finish(&mut self, result: InputOutcome) {
        if let Some(complete) = self.complete.take() {
            let _ = complete.send(result);
        }
    }
}

impl Drop for Input {
    fn drop(&mut self) {
        self.finish(InputOutcome::DeliveryUnknown {
            bytes: self.written,
        });
    }
}

/// Checked resize commits the Grid only after a successful platform resize.
pub struct CheckedResize {
    pub size: WindowSize,
    pub claimed: Arc<AtomicBool>,
    pub check: Option<CommitCheck>,
    pub complete: Box<dyn FnOnce(io::Result<()>) + Send + Sync>,
}

impl fmt::Debug for CheckedResize {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_tuple("CheckedResize").field(&self.size).finish()
    }
}

impl CheckedResize {
    pub(crate) fn commit(self, resize: impl FnOnce(WindowSize) -> io::Result<()>) {
        if !self.claimed.swap(true, Ordering::AcqRel) {
            let result = self.check.as_ref().map_or(Ok(()), |check| check());
            let result = result
                .map_err(|reason| io::Error::new(ErrorKind::PermissionDenied, reason))
                .and_then(|()| resize(self.size));
            (self.complete)(result);
        }
    }
}

/// An ordered item between ordinary VT writes. On Windows the native writer
/// owns these items, so acceptance by the event loop cannot complete a receipt.
pub struct CommitWork(Work);

enum Work {
    Input(Input),
    Resize(CheckedResize),
}

impl fmt::Debug for CommitWork {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match &self.0 {
            Work::Input(_) => f.write_str("CommitInput"),
            Work::Resize(request) => request.fmt(f),
        }
    }
}

impl CommitWork {
    pub(crate) fn input(data: BoundedInput, check: Option<CommitCheck>) -> (Self, PendingInput) {
        let (sender, complete) = mpsc::sync_channel(1);
        let confirmed = Arc::new(AtomicUsize::new(0));
        let pending = PendingInput {
            complete,
            confirmed: confirmed.clone(),
        };
        let input = Input {
            data,
            check,
            complete: Some(sender),
            confirmed,
            written: 0,
        };
        (Self(Work::Input(input)), pending)
    }

    pub(crate) fn resize(request: CheckedResize) -> Self {
        Self(Work::Resize(request))
    }

    // Keep the input and its byte reservation until the last native write.
    pub(crate) fn advance_input(&mut self, writer: &mut impl Write) -> Step {
        match &mut self.0 {
            Work::Input(input) => input.advance(writer),
            Work::Resize(_) => unreachable!(),
        }
    }

    pub(crate) fn into_resize(self) -> Result<CheckedResize, Self> {
        match self.0 {
            Work::Input(_) => Err(self),
            Work::Resize(request) => Ok(request),
        }
    }
}
