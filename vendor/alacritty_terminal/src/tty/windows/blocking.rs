//! Code for running a reader/writer on another thread while driving it through `polling`.
//! Loomterm joins the helpers and drains the output pipe through console closure.

use std::collections::VecDeque;
use std::io::prelude::*;
use std::marker::PhantomData;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::Sender;
use std::sync::{Arc, Mutex};
use std::task::{Context, Poll, Wake, Waker};
use std::thread::JoinHandle;
use std::{io, thread};

use piper::{Reader, pipe};
use polling::os::iocp::{CompletionPacket, PollerIocpExt};
use polling::{Event, PollMode, Poller};

use crate::event::WindowSize;
use crate::input::{CommitWork, Step};

use super::startup::{self, Reply};

struct Registration {
    interest: Mutex<Option<Interest>>,
    end: PipeEnd,
}

#[derive(Copy, Clone)]
enum PipeEnd {
    Reader,
    Writer,
}

struct Interest {
    /// The event to send about completion.
    event: Event,

    /// The poller to send the event to.
    poller: Arc<Poller>,

    /// The mode that we are in.
    mode: PollMode,
}

/// Poll a reader in another thread.
pub struct UnblockedReader<R> {
    /// The event to send about completion.
    interest: Arc<Registration>,

    /// The pipe that we are reading from.
    pipe: Option<Reader>,
    drain: Arc<AtomicBool>,
    worker: Option<JoinHandle<()>>,

    /// Is this the first time registering?
    first_register: bool,

    /// We logically own the reader, but we don't actually use it.
    _reader: PhantomData<R>,
}

impl<R: Read + Send + 'static> UnblockedReader<R> {
    /// Spawn a new unblocked reader.
    pub(super) fn new(
        mut source: R,
        pipe_capacity: usize,
        startup: Option<Sender<()>>,
    ) -> io::Result<Self> {
        // Create a new pipe.
        let (reader, mut writer) = pipe(pipe_capacity);
        let interest = Arc::new(Registration {
            interest: Mutex::<Option<Interest>>::new(None),
            end: PipeEnd::Reader,
        });

        // Spawn the reader thread.
        let drain = Arc::new(AtomicBool::new(false));
        let drain_on_close = drain.clone();
        let worker = thread::Builder::new().name("alacritty-tty-reader-thread".into()).spawn(move || {
            let waker = Waker::from(Arc::new(ThreadWaker(thread::current())));
            let mut context = Context::from_waker(&waker);
            if let Some(request) = startup {
                let mut prefix = [0; startup::PREFIX_LEN];
                let len = startup::read_prefix(&mut source, &mut prefix, request);
                if len != 0 {
                    // The empty buffer can hold the entire prefix unless teardown closed it.
                    debug_assert!(pipe_capacity >= len);
                    let _ = writer.poll_fill_bytes(&mut context, &prefix[..len]);
                }
            }

            loop {
                // Read from the reader into the pipe.
                match writer.poll_fill(&mut context, &mut source) {
                    Poll::Ready(Ok(0)) => {
                        // Keep the OS pipe draining while ClosePseudoConsole is in progress.
                        if drain_on_close.load(Ordering::Acquire) {
                            let _ = io::copy(&mut source, &mut io::sink());
                        }
                        // In any case, we are done.
                        return;
                    },

                    Poll::Ready(Ok(_)) => {
                        // Keep reading.
                        continue;
                    },

                    Poll::Ready(Err(e)) if e.kind() == io::ErrorKind::Interrupted => {
                        // We were interrupted; continue.
                        continue;
                    },

                    Poll::Ready(Err(e)) if e.kind() == io::ErrorKind::BrokenPipe => return,

                    Poll::Ready(Err(e)) => {
                        log::error!("error reading console output: {}", e);
                        return;
                    },

                    Poll::Pending => {
                        // We are now waiting on the other end to advance. Park the
                        // thread until they do.
                        thread::park();
                    },
                }
            }
        })?;

        Ok(Self {
            interest,
            pipe: Some(reader),
            drain,
            worker: Some(worker),
            first_register: true,
            _reader: PhantomData,
        })
    }

    /// Register interest in the reader.
    pub fn register(&mut self, poller: &Arc<Poller>, event: Event, mode: PollMode) {
        let mut interest = self.interest.interest.lock().unwrap();
        *interest = Some(Interest { event, poller: poller.clone(), mode });

        // Send the event to start off with if we have any data.
        if (!self.pipe.as_ref().unwrap().is_empty() && event.readable) || self.first_register {
            self.first_register = false;
            poller.post(CompletionPacket::new(event)).ok();
        }
    }

    /// Deregister interest in the reader.
    pub fn deregister(&self) {
        let mut interest = self.interest.interest.lock().unwrap();
        *interest = None;
    }

    /// Try to read from the reader.
    pub fn try_read(&mut self, buf: &mut [u8]) -> usize {
        let waker = Waker::from(self.interest.clone());

        match self.pipe.as_mut().unwrap().poll_drain_bytes(&mut Context::from_waker(&waker), buf) {
            Poll::Pending => 0,
            Poll::Ready(n) => n,
        }
    }

    pub(super) fn drain_on_close(&mut self) {
        self.drain.store(true, Ordering::Release);
        drop(self.pipe.take());
    }
}

impl<R> UnblockedReader<R> {
    pub(super) fn finish(&mut self) {
        drop(self.pipe.take());
        if let Some(worker) = self.worker.take() {
            let _ = worker.join();
        }
    }
}

impl<R> Drop for UnblockedReader<R> {
    fn drop(&mut self) {
        self.finish();
    }
}

impl<R: Read + Send + 'static> Read for UnblockedReader<R> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        Ok(self.try_read(buf))
    }
}

/// Poll an ordered writer in another thread.
pub struct UnblockedWriter<W> {
    interest: Arc<Registration>,
    queue: Arc<Mutex<WriterQueue>>,
    worker: Option<JoinHandle<()>>,
    capacity: usize,
    _writer: PhantomData<W>,
}

#[derive(Default)]
struct WriterQueue {
    work: VecDeque<WriteItem>,
    bytes: usize,
    startup_done: bool,
    closed: bool,
}

enum WriteItem {
    Direct(Vec<u8>),
    Commit(CommitWork),
}

impl WriterQueue {
    fn close(&mut self) {
        self.closed = true;
        self.work.clear();
    }
}

impl<W: Write + Send + 'static> UnblockedWriter<W> {
    pub(super) fn new(
        mut sink: W,
        capacity: usize,
        startup: Option<Reply>,
        resize: impl Fn(WindowSize) -> io::Result<()> + Send + 'static,
        #[cfg(feature = "writer-probe")] probe: Option<super::writer_probe::Bound>,
    ) -> io::Result<Self> {
        let interest = Arc::new(Registration {
            interest: Mutex::new(None),
            end: PipeEnd::Writer,
        });
        let queue = Arc::new(Mutex::new(WriterQueue::default()));
        let pending = Arc::clone(&queue);
        let ready = Arc::clone(&interest);
        let worker = thread::Builder::new().name("alacritty-tty-writer-thread".into()).spawn(move || {
            if let Some(startup) = startup {
                startup.write(&mut sink);
            }
            pending.lock().unwrap().startup_done = true;
            #[cfg(feature = "writer-probe")]
            if let Some(probe) = probe {
                probe.run(&mut sink);
                pending.lock().unwrap().close();
                return;
            }
            loop {
                let work = {
                    let mut queue = pending.lock().unwrap();
                    if queue.closed {
                        break;
                    }
                    queue.work.pop_front()
                };
                match work {
                    None => thread::park(),
                    Some(WriteItem::Direct(bytes)) => {
                        let written = sink.write_all(&bytes);
                        let was_full = {
                            let mut queue = pending.lock().unwrap();
                            let was_full = queue.bytes == capacity;
                            queue.bytes -= bytes.len();
                            was_full
                        };
                        if was_full {
                            ready.wake_by_ref();
                        }
                        if let Err(err) = written {
                            if err.kind() != io::ErrorKind::BrokenPipe {
                                log::error!("error writing to console: {err}");
                            }
                            break;
                        }
                    },
                    Some(WriteItem::Commit(work)) => match work.into_resize() {
                        Ok(request) => request.commit(&resize),
                        Err(mut work) => {
                            while !pending.lock().unwrap().closed {
                                match work.advance_input(&mut sink) {
                                    Step::Progress => (),
                                    // The console sink is synchronous. An unexpected WouldBlock
                                    // counts as unknown delivery to the caller.
                                    Step::Pending | Step::Complete => break,
                                }
                            }
                        },
                    },
                }
            }
            pending.lock().unwrap().close();
        })?;

        Ok(Self { interest, queue, worker: Some(worker), capacity, _writer: PhantomData })
    }

    /// Register interest in the writer.
    pub fn register(&self, poller: &Arc<Poller>, event: Event, mode: PollMode) {
        let mut interest = self.interest.interest.lock().unwrap();
        *interest = Some(Interest { event, poller: poller.clone(), mode });
        let queue = self.queue.lock().unwrap();
        if event.writable && !queue.closed && queue.bytes < self.capacity {
            poller.post(CompletionPacket::new(event)).ok();
        }
    }

    pub fn deregister(&self) {
        *self.interest.interest.lock().unwrap() = None;
    }

    pub(super) fn submit(&self, work: CommitWork) {
        let mut queue = self.queue.lock().unwrap();
        if !queue.closed {
            queue.work.push_back(WriteItem::Commit(work));
            self.wake();
        }
    }
}

impl<W> UnblockedWriter<W> {
    fn wake(&self) {
        if let Some(worker) = &self.worker {
            worker.thread().unpark();
        }
    }

    pub(super) fn stop(&self) {
        let startup_done = {
            let mut queue = self.queue.lock().unwrap();
            if queue.closed {
                return;
            }
            queue.close();
            queue.startup_done
        };
        if startup_done && let Some(worker) = &self.worker {
            use std::os::windows::io::AsRawHandle;
            // SAFETY: this live, owned worker performs only this console's
            // synchronous writes. A cancellation request is not completion.
            // The caller closes HPCON and joins even when no call was pending.
            unsafe {
                CancelSynchronousIo(worker.as_raw_handle());
            }
        }
        self.wake();
    }

    pub(super) fn finish(&mut self) {
        self.stop();
        if let Some(worker) = self.worker.take() {
            let _ = worker.join();
        }
    }
}

#[link(name = "kernel32")]
unsafe extern "system" {
    fn CancelSynchronousIo(thread: windows_sys::Win32::Foundation::HANDLE) -> i32;
}

impl<W: Write + Send + 'static> Write for UnblockedWriter<W> {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        let mut queue = self.queue.lock().unwrap();
        if queue.closed {
            return Ok(0);
        }
        let n = buf.len().min(self.capacity - queue.bytes);
        if n != 0 {
            queue.work.push_back(WriteItem::Direct(buf[..n].to_vec()));
            queue.bytes += n;
            self.wake();
        }
        Ok(n)
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

impl<W> Drop for UnblockedWriter<W> {
    fn drop(&mut self) {
        self.finish();
    }
}

struct ThreadWaker(thread::Thread);

impl Wake for ThreadWaker {
    fn wake(self: Arc<Self>) {
        self.0.unpark();
    }

    fn wake_by_ref(self: &Arc<Self>) {
        self.0.unpark();
    }
}

impl Wake for Registration {
    fn wake(self: Arc<Self>) {
        self.wake_by_ref();
    }

    fn wake_by_ref(self: &Arc<Self>) {
        let mut interest_lock = self.interest.lock().unwrap();
        if let Some(interest) = interest_lock.as_ref() {
            // Send the event to the poller.
            let send_event = match self.end {
                PipeEnd::Reader => interest.event.readable,
                PipeEnd::Writer => interest.event.writable,
            };

            if send_event {
                interest.poller.post(CompletionPacket::new(interest.event)).ok();

                // Clear the event if we're in oneshot mode.
                if matches!(interest.mode, PollMode::Oneshot | PollMode::EdgeOneshot) {
                    *interest_lock = None;
                }
            }
        }
    }
}
