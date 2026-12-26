use std::{
    io::{self, ErrorKind},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
        mpsc,
    },
    time::Duration,
};

use alacritty_terminal::event_loop::{CheckedResize, Msg};

use super::{Pty, TermSize, fit};

// Retained by the message until commit, cancellation or channel teardown.
// A timeout never publishes an unconfirmed size.
struct Pending(Arc<AtomicBool>);

impl Drop for Pending {
    fn drop(&mut self) {
        self.0.store(false, Ordering::Release);
    }
}

impl Pty {
    pub(in crate::term) fn resize_confirmed(
        &self,
        columns: u16,
        lines: u16,
        pending: &Arc<AtomicBool>,
        check: Option<super::CommitCheck>,
    ) -> io::Result<()> {
        let old = *self.reply_size.lock().expect("pty: reply size");
        let size = fit(
            columns.into(),
            lines.into(),
            (old.cell_width, old.cell_height),
        );
        if size.num_cols != columns || size.num_lines != lines {
            return Err(io::Error::new(
                ErrorKind::InvalidInput,
                "resize exceeds PTY limits",
            ));
        }

        if pending.swap(true, Ordering::AcqRel) {
            return Err(ErrorKind::WouldBlock.into());
        }
        let reset = Pending(Arc::clone(pending));
        let claimed = Arc::new(AtomicBool::new(false));
        let (tx, rx) = mpsc::sync_channel(1);
        let terminal = Arc::clone(&self.term);
        let reply_size = Arc::clone(&self.reply_size);

        let request = CheckedResize {
            size,
            check,
            claimed: Arc::clone(&claimed),
            complete: Box::new(move |result| {
                if result.is_ok() {
                    let mut term = terminal.lock();
                    let kept = crate::term::prompts::keep(&mut term, columns.into());
                    term.resize(TermSize::new(columns.into(), lines.into()));
                    if let Some(kept) = kept {
                        crate::term::prompts::restore(&mut term, kept);
                    }
                    *reply_size.lock().expect("pty: reply size") = size;
                }
                drop(reset);
                let _ = tx.send(result);
            }),
        };

        let sent = self
            .worker
            .while_running(|channel| channel.send(Msg::ResizeChecked(request)))
            .ok_or(ErrorKind::BrokenPipe)?;
        if sent.is_err() && !claimed.swap(true, Ordering::AcqRel) {
            return Err(ErrorKind::BrokenPipe.into());
        }
        // Wait without holding Worker, Graphics or Term. If dispatch won the
        // race, snapshots stay unavailable until the final callback arrives.
        match rx.recv_timeout(Duration::from_millis(250)) {
            Ok(result) => result,
            Err(mpsc::RecvTimeoutError::Disconnected) => Err(ErrorKind::BrokenPipe.into()),
            Err(mpsc::RecvTimeoutError::Timeout) if !claimed.swap(true, Ordering::AcqRel) => {
                Err(ErrorKind::WouldBlock.into())
            }
            Err(mpsc::RecvTimeoutError::Timeout) => Err(io::Error::new(
                ErrorKind::TimedOut,
                "terminal resize awaiting confirmation",
            )),
        }
    }
}
