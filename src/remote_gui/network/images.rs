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
    budget: usize,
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
    let mut bytes = budget;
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

#[derive(Clone)]
struct View {
    terminal: String,
    generation: u64,
    revision: u64,
    images: BTreeMap<u64, ImageRef>,
    updates: Publisher,
}

type State = BTreeMap<String, View>;

#[derive(Default)]
struct Cache {
    generation: u64,
    pixels: BTreeMap<u64, CachedFrame>,
    failures: BTreeMap<u64, u8>,
    published: Option<(u64, Vec<u64>)>,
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
                let mut caches = BTreeMap::<String, Cache>::new();
                let mut follow_up = None;
                let mut stamp = 0;
                loop {
                    let notified = match follow_up {
                        Some(delay) => !matches!(
                            pending.recv_timeout(delay),
                            Err(mpsc::RecvTimeoutError::Disconnected)
                        ),
                        None => pending.recv().is_ok(),
                    };
                    if !notified || worker_closed.load(Ordering::Acquire) {
                        break;
                    }
                    let views = worker_state.lock().unwrap().clone();
                    caches.retain(|id, cache| {
                        views
                            .get(id)
                            .is_some_and(|view| cache.generation == view.generation)
                    });
                    stamp += 1;
                    follow_up = None;
                    for (terminal, view) in &views {
                        let cache = caches.entry(terminal.clone()).or_insert_with(|| Cache {
                            generation: view.generation,
                            ..Cache::default()
                        });
                        let next = cache.refresh(
                            &client,
                            view,
                            &worker_state,
                            &worker_closed,
                            stamp,
                            views.len(),
                        );
                        follow_up = match (follow_up, next) {
                            (Some(first), Some(second)) => Some(first.min(second)),
                            (one, other) => one.or(other),
                        };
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

    pub(super) fn retain(&self, visible: &BTreeMap<String, u64>) {
        let mut state = self.state.lock().unwrap();
        let before = state.len();
        state.retain(|id, view| visible.get(id) == Some(&view.generation));
        if state.len() != before {
            let _ = self.wake.try_send(());
        }
    }

    pub(super) fn load(
        &self,
        terminal: &str,
        generation: u64,
        revision: u64,
        images: impl Iterator<Item = ImageRef>,
        updates: Publisher,
    ) {
        let images: BTreeMap<_, _> = images.map(|image| (image.version, image)).collect();
        let mut state = self.state.lock().unwrap();
        if state.get(terminal).is_some_and(|view| {
            view.generation == generation
                && view.images == images
                && (view.revision == revision || images.is_empty())
        }) {
            return;
        }
        state.insert(
            terminal.into(),
            View {
                terminal: terminal.into(),
                generation,
                revision,
                images,
                updates,
            },
        );
        let _ = self.wake.try_send(());
    }
}

impl Cache {
    fn refresh(
        &mut self,
        client: &Client,
        view: &View,
        state: &Mutex<State>,
        closed: &AtomicBool,
        stamp: u64,
        visible_count: usize,
    ) -> Option<Duration> {
        retain_frames(
            &mut self.pixels,
            &view.images,
            stamp,
            RETAINED_BYTES / visible_count,
        );
        self.failures
            .retain(|version, _| view.images.contains_key(version));
        self.publish(view);
        let (&version, &image) = view.images.iter().find(|&(&version, _)| {
            !self.pixels.contains_key(&version)
                && self.failures.get(&version).is_none_or(|&n| n < 3)
        })?;
        let current = || {
            !closed.load(Ordering::Acquire)
                && state
                    .lock()
                    .unwrap()
                    .get(&view.terminal)
                    .is_some_and(|next| {
                        next.generation == view.generation && next.images.contains_key(&version)
                    })
                && view
                    .updates
                    .scope
                    .as_ref()
                    .is_some_and(|scope| scope.current(&scope.lock(), false))
        };
        let deadline = Instant::now() + Duration::from_secs(8);
        match fetch(client, view, image, deadline, current) {
            Ok(bytes) if current() => {
                self.pixels.insert(
                    version,
                    CachedFrame {
                        texture: Arc::new(crate::term::graphics::render_image(
                            image.width,
                            image.height,
                            bytes,
                        )),
                        image,
                        used: stamp,
                    },
                );
                self.failures.remove(&version);
                self.publish(view);
                Some(Duration::ZERO)
            }
            Err(_) if current() => {
                *self.failures.entry(version).or_default() += 1;
                Some(Duration::from_millis(150))
            }
            _ => None,
        }
    }

    fn publish(&mut self, view: &View) {
        let versions: Vec<_> = view
            .images
            .keys()
            .copied()
            .filter(|version| self.pixels.contains_key(version))
            .collect();
        if self
            .published
            .as_ref()
            .is_some_and(|(revision, prior)| *revision == view.revision && *prior == versions)
        {
            return;
        }
        let pictures = versions
            .iter()
            .map(|&version| (version, Arc::clone(&self.pixels[&version].texture)))
            .collect();
        self.published = Some((view.revision, versions));
        view.updates.clone().publish(Update::Images {
            terminal: view.terminal.clone(),
            pictures,
        });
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
        retain_frames(
            &mut cache,
            &BTreeMap::from([(2, frame(2))]),
            2,
            RETAINED_BYTES,
        );
        retain_frames(
            &mut cache,
            &BTreeMap::from([(1, frame(1))]),
            3,
            RETAINED_BYTES,
        );
        assert!(Arc::ptr_eq(&cache[&1].texture, &texture));
        let replacement = ImageRef {
            animation: Some(8),
            ..frame(3)
        };
        retain_frames(
            &mut cache,
            &BTreeMap::from([(3, replacement)]),
            4,
            RETAINED_BYTES,
        );
        assert!(cache.is_empty());
    }
}
