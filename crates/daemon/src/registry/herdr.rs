use std::{
    io,
    sync::{
        Arc, Weak,
        atomic::{AtomicBool, Ordering},
        mpsc::{self, Receiver, RecvTimeoutError, Sender},
    },
    thread::{self, JoinHandle},
    time::Instant,
};

use loomterm_runtime::term::{
    herdr::{CHECK, Follow, Scan},
    pty::HerdrTarget,
};

use super::Activity;

struct Entry {
    target: HerdrTarget,
    activity: Weak<Activity>,
    follow: Follow,
}

pub(super) struct Monitor {
    register: Option<Sender<Entry>>,
    stopping: Arc<AtomicBool>,
    worker: Option<JoinHandle<()>>,
}

impl Monitor {
    pub(super) fn start() -> io::Result<Self> {
        let (register, entries) = mpsc::channel();
        let stopping = Arc::new(AtomicBool::new(false));
        let done = stopping.clone();
        let worker = thread::Builder::new()
            .name("loomterm-herdr".into())
            .spawn(move || run(entries, &done))?;
        Ok(Self {
            register: Some(register),
            stopping,
            worker: Some(worker),
        })
    }

    pub(super) fn follow(&self, target: HerdrTarget, activity: &Arc<Activity>) {
        let _ = self
            .register
            .as_ref()
            .expect("monitor is live")
            .send(Entry {
                target,
                activity: Arc::downgrade(activity),
                follow: Follow::default(),
            });
    }
}

impl Drop for Monitor {
    fn drop(&mut self) {
        self.stopping.store(true, Ordering::Release);
        self.register.take();
        if let Some(worker) = self.worker.take() {
            let _ = worker.join();
        }
    }
}

fn run(register: Receiver<Entry>, stopping: &AtomicBool) {
    let mut entries = Vec::new();
    let mut next = Instant::now();
    while !stopping.load(Ordering::Acquire) {
        let received = if entries.is_empty() {
            register.recv().map_err(|_| RecvTimeoutError::Disconnected)
        } else {
            register.recv_timeout(next.saturating_duration_since(Instant::now()))
        };
        match received {
            Ok(entry) => entries.push(entry),
            Err(RecvTimeoutError::Disconnected) => return,
            Err(RecvTimeoutError::Timeout) => {}
        }
        if Instant::now() < next {
            continue;
        }
        let scan = Scan::capture();
        entries.retain_mut(|entry| {
            if stopping.load(Ordering::Acquire) {
                return false;
            }
            let Some(activity) = entry.activity.upgrade() else {
                return false;
            };
            let Some((_, change)) = entry.follow.poll(&entry.target, &scan) else {
                return false;
            };
            if change.is_some() {
                activity.mark();
            }
            true
        });
        next = Instant::now() + CHECK;
    }
}
