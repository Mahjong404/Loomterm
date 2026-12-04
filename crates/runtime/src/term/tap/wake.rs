use std::{
    io,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, Instant},
};

#[cfg(unix)]
use std::{
    io::{Read, Write},
    os::unix::net::UnixStream,
};

use alacritty_terminal::tty::EventedReadWrite;

use super::{RESET, Tapped};

const QUIET: Duration = Duration::from_millis(300);

/// Wakes the PTY reader when a Client requests a reset while the program is idle.
pub(in crate::term) struct Wake {
    request: Mutex<Request>,
    pending: AtomicBool,
    #[cfg(unix)]
    pub(super) pipe: (UnixStream, UnixStream),
    #[cfg(windows)]
    pub(super) poller: Mutex<Option<Arc<polling::Poller>>>,
}

#[derive(Default)]
struct Request {
    at: Option<Instant>,
    timer: bool,
}

impl Wake {
    pub(in crate::term) fn new() -> io::Result<Self> {
        Ok(Self {
            request: Mutex::default(),
            pending: AtomicBool::new(false),
            #[cfg(unix)]
            pipe: {
                let pair = UnixStream::pair()?;
                pair.0.set_nonblocking(true)?;
                pair.1.set_nonblocking(true)?;
                pair
            },
            #[cfg(windows)]
            poller: Mutex::new(None),
        })
    }

    pub(in crate::term) fn request(self: &Arc<Self>) -> io::Result<()> {
        let mut request = self.request.lock().expect("pty: reset request");
        if request.at.is_some() {
            return Ok(());
        }
        if !request.timer {
            let wake = Arc::downgrade(self);
            std::thread::Builder::new()
                .name("pty-reset".into())
                .spawn(move || {
                    let mut delay = QUIET;
                    loop {
                        std::thread::sleep(delay);
                        let Some(wake) = wake.upgrade() else { return };
                        let mut request = wake.request.lock().expect("pty: reset request");
                        if let Some(at) = request.at {
                            delay = QUIET.saturating_sub(at.elapsed());
                            if !delay.is_zero() {
                                continue;
                            }
                            wake.ring();
                        }
                        request.timer = false;
                        return;
                    }
                })?;
            request.timer = true;
        }
        request.at = Some(Instant::now());
        self.pending.store(true, Ordering::Release);
        drop(request);
        self.ring();
        Ok(())
    }

    pub(super) fn ring(&self) {
        #[cfg(unix)]
        if let Err(error) = (&self.pipe.1).write(&[0])
            && error.kind() != io::ErrorKind::WouldBlock
        {
            log::debug!("pty: reset wake failed: {error}");
        }
        #[cfg(windows)]
        {
            use polling::os::iocp::{CompletionPacket, PollerIocpExt};
            if let Some(poller) = &*self.poller.lock().expect("pty: reset poller")
                && let Err(error) = poller.post(CompletionPacket::new(polling::Event::readable(
                    alacritty_terminal::tty::PTY_READ_WRITE_TOKEN,
                )))
            {
                log::debug!("pty: reset wake failed: {error}");
            }
        }
    }

    fn write(&self, buf: &mut [u8], cancel: bool) -> usize {
        let cancelled = usize::from(cancel);
        let count = cancelled + RESET.len();
        if buf.len() < count || !self.pending.load(Ordering::Acquire) {
            return 0;
        }
        let mut request = self.request.lock().expect("pty: reset request");
        if !request
            .at
            .is_some_and(|asked| !cancel || asked.elapsed() >= QUIET)
        {
            return 0;
        }
        request.at = None;
        self.pending.store(false, Ordering::Release);
        if cancel {
            buf[0] = 0x18; // CAN ends the pending control sequence.
        }
        buf[cancelled..count].copy_from_slice(RESET);
        count
    }
}

/// Tracks partial UTF-8 and escape intermediates in parser input between reads.
#[derive(Default)]
pub(super) struct Edge {
    wants: u8,
    escape: bool,
}

impl Edge {
    pub(super) fn feed(&mut self, mut bytes: &[u8]) {
        // Printable ASCII in ground needs no state update.
        if self.wants == 0
            && !self.escape
            && let Some(first) = bytes.iter().position(|&b| b == 0x1b || b >= 0x80)
        {
            bytes = &bytes[first..];
        } else if self.wants == 0 && !self.escape {
            return;
        }
        for &byte in bytes {
            match byte {
                0x1b => (self.escape, self.wants) = (true, 0),
                0x18 | 0x1a => (self.escape, self.wants) = (false, 0),
                0x00..=0x1f => self.wants = 0,
                0x20..=0x2f if self.escape => {}
                0x20..=0x7f => (self.escape, self.wants) = (false, 0),
                0x80..=0xbf => self.wants = self.wants.saturating_sub(1),
                0xc0..=0xdf => (self.escape, self.wants) = (false, 1),
                0xe0..=0xef => (self.escape, self.wants) = (false, 2),
                _ => (self.escape, self.wants) = (false, 3),
            }
        }
    }
}

impl<P: EventedReadWrite> Tapped<P> {
    pub(super) fn ground(&self) -> bool {
        self.scanner.ground()
            && self.modes.ground()
            && self.prompts.ground()
            && self.edge.wants == 0
            && !self.edge.escape
    }

    pub(super) fn fill_resetting(&mut self, buf: &mut [u8]) -> io::Result<(usize, bool)> {
        let Some(wake) = self.wake.clone() else {
            return self.fill(buf);
        };
        #[cfg(unix)]
        {
            let mut drained = [0; 64];
            while matches!((&wake.pipe.0).read(&mut drained), Ok(got) if got > 0) {}
        }
        let lead = if self.ground() {
            wake.write(buf, false)
        } else {
            0
        };
        match self.fill(&mut buf[lead..]) {
            Ok((count, dry)) if lead + count != 0 => Ok((lead + count, dry)),
            Err(_) if lead > 0 => Ok((lead, true)),
            Ok((0, dry)) => Ok((wake.write(buf, true), dry)),
            Err(error) if error.kind() == io::ErrorKind::WouldBlock => {
                match wake.write(buf, true) {
                    0 => Err(error),
                    count => Ok((count, true)),
                }
            }
            Ok(other) => Ok(other),
            Err(error) => Err(error),
        }
    }

    pub(super) fn settle_reset(&mut self, bytes: &[u8]) {
        self.edge.feed(bytes);
        if let Some(wake) = &self.wake
            && wake.pending.load(Ordering::Acquire)
            && self.ground()
        {
            wake.ring();
        }
    }
}
