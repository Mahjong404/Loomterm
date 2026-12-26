//! Provider input is independent of the legacy desktop's read receipts.
use std::io::{self, ErrorKind};

use super::{CommitCheck, PendingInput, Pty};

const INPUT_LIMIT: usize = 64 * 1024;
// Leave room for revocation when the ordinary input byte budget is exhausted.
const BARRIER_LIMIT: usize = INPUT_LIMIT + 256;

#[cfg(test)]
mod tests;

impl Pty {
    /// Queue a guarded input. Wait for confirmation outside all provider and
    /// Runtime locks. The application may not have consumed committed bytes.
    pub fn submit_input(&self, bytes: Vec<u8>, check: CommitCheck) -> io::Result<PendingInput> {
        #[cfg(test)]
        if let Some(tx) = self.worker.capture.get() {
            let _ = tx.try_send(bytes.clone());
        }
        self.worker
            .while_running(|channel| channel.send_commit(bytes, Some(check), INPUT_LIMIT))
            .ok_or(ErrorKind::BrokenPipe)?
    }

    /// Publish invalidated permissions before scheduling this fence. A
    /// successful receipt orders the transition after the last native write.
    pub fn input_barrier(&self) -> io::Result<PendingInput> {
        self.worker
            .while_running(|channel| channel.send_commit(Vec::new(), None, BARRIER_LIMIT))
            .ok_or(ErrorKind::BrokenPipe)?
    }
}
