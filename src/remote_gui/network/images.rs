use std::{
    collections::{BTreeMap, BTreeSet},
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

const RETAINED_BYTES: usize = 32 * 1024 * 1024;
const RETAINED_FRAMES: usize = 64;

struct CachedFrame {
    texture: Arc<gpui::RenderImage>,
    image: ImageRef,
    used: u64,
}

fn retain_frames(
    cache: &mut BTreeMap<u64, CachedFrame>,
    visible: &BTreeMap<u64, ImageRef>,
    stamp: u64,
) {
    let animations: BTreeSet<_> = visible
        .values()
        .filter_map(|image| image.animation)
        .collect();
    let mut hidden = Vec::new();
    cache.retain(|version, frame| {
        if let Some(&image) = visible.get(version) {
            frame.image = image;
            frame.used = stamp;
            true
        } else if frame
            .image
            .animation
            .is_some_and(|id| animations.contains(&id))
        {
            hidden.push((
                frame.used,
                *version,
                frame.image.byte_len().expect("cached dimensions"),
            ));
            true
        } else {
            false
        }
    });
    let mut bytes = RETAINED_BYTES;
    hidden.sort_unstable_by(|left, right| right.cmp(left));
    for (index, (_, version, length)) in hidden.into_iter().enumerate() {
        match bytes.checked_sub(length) {
            Some(left) if index < RETAINED_FRAMES => bytes = left,
            _ => {
                cache.remove(&version);
            }
        }
    }
}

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
                let mut previous_generation = None;
                let mut failures = BTreeMap::<u64, u8>::new();
                let mut retry = false;
                let mut stamp = 0;
                let mut last_published = None;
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
                        previous_terminal.clone_from(&view.terminal);
                    }
                    if previous_generation != Some(generation) {
                        failures.clear();
                        last_published = None;
                        previous_generation = Some(generation);
                    }
                    stamp += 1;
                    retain_frames(&mut pixels, &view.images, stamp);
                    failures.retain(|version, _| view.images.contains_key(version));
                    retry = false;
                    let Some(mut updates) = view.updates.clone() else {
                        continue;
                    };
                    let mut publish = |pixels: &BTreeMap<u64, CachedFrame>| {
                        let state = worker_state.lock().unwrap();
                        if state.generation != generation {
                            return;
                        }
                        let versions: Vec<_> = state
                            .view
                            .images
                            .keys()
                            .copied()
                            .filter(|version| pixels.contains_key(version))
                            .collect();
                        let revision = state.view.revision;
                        if last_published.as_ref().is_some_and(|(prior, visible)| {
                            *prior == (generation, revision) && *visible == versions
                        }) {
                            return;
                        }
                        let pictures = versions
                            .iter()
                            .map(|&version| (version, Arc::clone(&pixels[&version].texture)))
                            .collect();
                        last_published = Some(((generation, revision), versions));
                        updates.publish(Update::Images {
                            terminal: view.terminal.clone(),
                            pictures,
                        });
                    };
                    publish(&pixels);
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
                                    entry.insert(CachedFrame {
                                        texture: Arc::new(crate::term::graphics::render_image(
                                            image.width,
                                            image.height,
                                            bytes,
                                        )),
                                        image,
                                        used: stamp,
                                    });
                                    failures.remove(&version);
                                    publish(&pixels);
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

    pub(super) fn activate(&self, terminal: &str, updates: Publisher) {
        let mut state = self.state.lock().unwrap();
        state.generation += 1;
        state.view = View {
            terminal: terminal.into(),
            updates: Some(updates),
            ..View::default()
        };
        let _ = self.wake.try_send(());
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_loop_reuses_pixels_until_its_animation_leaves_the_view() {
        let frame = |version| ImageRef {
            version,
            animation: Some(7),
            width: 1,
            height: 1,
        };
        let texture = Arc::new(crate::term::graphics::render_image(1, 1, vec![0; 4]));
        let mut cache = BTreeMap::from([(
            1,
            CachedFrame {
                texture: texture.clone(),
                image: frame(1),
                used: 1,
            },
        )]);
        retain_frames(&mut cache, &BTreeMap::from([(2, frame(2))]), 2);
        retain_frames(&mut cache, &BTreeMap::from([(1, frame(1))]), 3);
        assert!(Arc::ptr_eq(&cache[&1].texture, &texture));
        let replacement = ImageRef {
            animation: Some(8),
            ..frame(3)
        };
        retain_frames(&mut cache, &BTreeMap::from([(3, replacement)]), 4);
        assert!(cache.is_empty());
    }
}
