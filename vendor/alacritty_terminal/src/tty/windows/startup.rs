use std::io::{self, Read, Write};
use std::sync::mpsc::{self, Receiver, Sender};
use std::time::Duration;

use crate::term::PRIMARY_DEVICE_ATTRIBUTES;

const QUERY_LEN: usize = b"\x1b[c".len();
// OpenConsole writes these together before waiting for DA1 in VtIo::StartIfNeeded.
// https://github.com/microsoft/terminal/blob/v1.24.12741.0/src/host/VtIo.cpp#L179-L197
const HANDSHAKE: &[u8] = b"\x1b[c\x1b[?1004h\x1b[?9001h";
const SHOW_WINDOW: &[u8] = b"\x1b[1t";
pub(super) const PREFIX_LEN: usize = SHOW_WINDOW.len() + HANDSHAKE.len();

pub(super) struct Startup(Receiver<()>);

impl Startup {
    pub(super) fn new() -> (Self, Sender<()>, Reply) {
        let (request, query) = mpsc::channel();
        let (complete, wait) = mpsc::channel();
        (Self(wait), request, Reply { query, complete })
    }

    pub(super) fn wait(self) {
        // The fallback still closes the console and drains its output to EOF.
        let _ = self.0.recv_timeout(Duration::from_secs(1));
    }
}

pub(super) struct Reply {
    query: Receiver<()>,
    complete: Sender<()>,
}

impl Reply {
    pub(super) fn write(self, input: &mut impl Write) {
        let result = self.query.recv().map_or(Ok(()), |_| {
            input.write_all(PRIMARY_DEVICE_ATTRIBUTES.as_bytes())
        });
        match result {
            Err(error) if error.kind() != io::ErrorKind::BrokenPipe => {
                log::debug!("writing ConPTY startup reply: {error}");
            }
            _ => (),
        }
        let _ = self.complete.send(());
    }
}

/// Remove only the bundled console's first query. Replay every other byte to the terminal.
pub(super) fn read_prefix(
    output: &mut impl Read,
    buffer: &mut [u8; PREFIX_LEN],
    request: Sender<()>,
) -> usize {
    let mut len = 0;
    loop {
        match output.read(&mut buffer[len..]) {
            Ok(0) => return len,
            Ok(n) => len += n,
            Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
            Err(_) => return len,
        };
        let visibility = if buffer[..len].starts_with(SHOW_WINDOW) {
            SHOW_WINDOW.len()
        } else {
            0
        };
        let prefix = &buffer[visibility..len];
        if prefix.starts_with(HANDSHAKE) {
            buffer.copy_within(visibility + QUERY_LEN..len, visibility);
            let _ = request.send(());
            return len - QUERY_LEN;
        }
        if !HANDSHAKE.starts_with(prefix) && (visibility != 0 || !SHOW_WINDOW.starts_with(prefix)) {
            return len;
        }
    }
}
