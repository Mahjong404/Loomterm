use std::{
    collections::BTreeMap,
    io,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
        mpsc::{self, SyncSender},
    },
    thread::{self, JoinHandle},
    time::{Duration, Instant},
};

use anyhow::{Context, ensure};
use loomterm_daemon::{
    Client,
    protocol::{Reply, Request},
    surface::ImageRef,
};

use super::{Publisher, Update};

pub(super) struct Loader {
    state: Arc<Mutex<State>>,
    closed: Arc<AtomicBool>,
    wake: SyncSender<()>,
}

#[derive(Clone, Default)]
struct View {
    terminal: String,
    revision: u64,
    images: BTreeMap<u64, ImageRef>,
    updates: Option<Publisher>,
}

#[derive(Default)]
struct State {
    view: View,
    generation: u64,
}

impl Loader {
    pub(super) fn start(client: Arc<Client>) -> io::Result<(Self, JoinHandle<()>)> {
        let state = Arc::new(Mutex::new(State::default()));
        let closed = Arc::new(AtomicBool::new(false));
        let (wake, pending) = mpsc::sync_channel(1);
        let worker_state = state.clone();
        let worker_closed = closed.clone();
        let join = thread::Builder::new()
            .name("loomterm-remote-images".into())
            .spawn(move || {
                let mut pixels = BTreeMap::new();
                let mut previous_terminal = String::new();
                let mut failures = BTreeMap::<u64, u8>::new();
                let mut retry = false;
                loop {
                    if retry {
                        if pending
                            .recv_timeout(Duration::from_millis(150))
                            .is_err_and(|error| error == mpsc::RecvTimeoutError::Disconnected)
                        {
                            break;
                        }
                    } else if pending.recv().is_err() {
                        break;
                    }
                    if worker_closed.load(Ordering::Acquire) {
                        break;
                    }
                    let (view, generation) = {
                        let state = worker_state.lock().unwrap();
                        (state.view.clone(), state.generation)
                    };
                    if previous_terminal != view.terminal {
                        pixels.clear();
                        failures.clear();
                        previous_terminal.clone_from(&view.terminal);
                    }
                    pixels.retain(|version, _| view.images.contains_key(version));
                    failures.retain(|version, _| view.images.contains_key(version));
                    retry = false;
                    let Some(mut updates) = view.updates.clone() else {
                        continue;
                    };
                    for (&version, &image) in &view.images {
                        let current = || {
                            let state = worker_state.lock().unwrap();
                            !worker_closed.load(Ordering::Acquire)
                                && state.generation == generation
                                && state.view.images.contains_key(&version)
                        };
                        if !current() || failures.get(&version).is_some_and(|&n| n >= 3) {
                            continue;
                        }
                        if let std::collections::btree_map::Entry::Vacant(entry) =
                            pixels.entry(version)
                        {
                            let deadline = Instant::now() + Duration::from_secs(8);
                            match fetch(&client, &view, image, deadline, current) {
                                Ok(bytes) if current() => {
                                    entry.insert(Arc::new(crate::term::graphics::render_image(
                                        image.width,
                                        image.height,
                                        bytes,
                                    )));
                                    failures.remove(&version);
                                    let state = worker_state.lock().unwrap();
                                    if state.generation == generation {
                                        let visible = pixels
                                            .iter()
                                            .filter(|(version, _)| {
                                                state.view.images.contains_key(version)
                                            })
                                            .map(|(&version, bytes)| (version, Arc::clone(bytes)))
                                            .collect();
                                        updates.publish(Update::Images {
                                            terminal: view.terminal.clone(),
                                            pictures: visible,
                                        });
                                    }
                                }
                                Err(_) if current() => {
                                    let failed = failures.entry(version).or_default();
                                    *failed += 1;
                                    retry |= *failed < 3;
                                }
                                _ => {}
                            }
                        }
                    }
                }
            })?;
        Ok((
            Self {
                state,
                closed,
                wake,
            },
            join,
        ))
    }

    pub(super) fn load(
        &self,
        terminal: &str,
        revision: u64,
        images: impl Iterator<Item = ImageRef>,
        updates: Publisher,
    ) {
        let images: BTreeMap<_, _> = images.map(|image| (image.version, image)).collect();
        let mut state = self.state.lock().unwrap();
        if state.view.terminal != terminal {
            state.generation += 1;
        } else if state.view.images == images
            && (state.view.revision == revision || images.is_empty())
        {
            return;
        }
        state.view = View {
            terminal: terminal.into(),
            revision,
            images,
            updates: Some(updates),
        };
        let _ = self.wake.try_send(());
    }
}

impl Drop for Loader {
    fn drop(&mut self) {
        self.closed.store(true, Ordering::Release);
        let _ = self.wake.try_send(());
    }
}

fn fetch(
    client: &Client,
    view: &View,
    image: ImageRef,
    deadline: Instant,
    current: impl Fn() -> bool,
) -> anyhow::Result<Vec<u8>> {
    let length = image.byte_len()?;
    let mut pixels = Vec::with_capacity(length);
    let instance = view
        .terminal
        .split_once(':')
        .context("invalid Terminal ID")?
        .0;
    while pixels.len() < length {
        ensure!(
            current() && Instant::now() < deadline,
            "image transfer cancelled"
        );
        let offset = pixels.len();
        let response = client.request(Request::ImagePage {
            terminal: view.terminal.clone(),
            revision: view.revision,
            version: image.version,
            offset,
        })?;
        ensure!(
            response.instance.id == instance,
            "Loomterm Daemon restarted"
        );
        let Reply::ImagePage { page } = response.reply else {
            anyhow::bail!("image no longer belongs to this surface");
        };
        pixels.extend_from_slice(&page.decode(image, offset)?);
    }
    Ok(pixels)
}
