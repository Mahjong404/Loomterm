//! The admission loop owns the cache. Workers receive immutable paths and
//! cancellation flags only, never Workspace, Runtime or view locks.
use super::*;
use loom_core::{RepositoryGroup, RepositoryProbe};
use serde_json::Value;
use std::{
    collections::BTreeSet,
    path::{Path, PathBuf},
    sync::atomic::{AtomicBool, Ordering},
    thread::{self, JoinHandle},
};

mod disk;

const TTL: Duration = Duration::from_secs(5);
const TIMEOUT: Duration = Duration::from_secs(3);
const WORKERS: usize = 3;

#[derive(Clone, PartialEq, Eq, PartialOrd, Ord)]
enum Query {
    Repo(PathBuf),
    Files(PathBuf, PathBuf, u64),
    Git(PathBuf, u64),
}

impl Query {
    fn panel(&self) -> Option<(&Path, u64)> {
        match self {
            Self::Repo(_) => None,
            Self::Files(path, _, generation) | Self::Git(path, generation) => {
                Some((path, *generation))
            }
        }
    }
}

enum Output {
    Repo(RepositoryProbe),
    Panel(Value),
}

struct Worker {
    key: Query,
    started: Instant,
    stop: Arc<AtomicBool>,
    handle: JoinHandle<Output>,
}

#[derive(Default)]
pub(super) struct Probes {
    active: Vec<Worker>,
    queued: VecDeque<(Query, Instant)>,
    cache: BTreeMap<Query, (Instant, Output)>,
    groups: BTreeMap<String, RepositoryGroup>,
    panel: Option<Query>,
}

impl Drop for Probes {
    fn drop(&mut self) {
        for worker in &self.active {
            worker.stop.store(true, Ordering::Release);
        }
        for worker in self.active.drain(..) {
            if worker.handle.is_finished() {
                let _ = worker.handle.join();
            }
        }
    }
}

impl Probes {
    fn enqueue(&mut self, key: Query) {
        if self
            .active
            .iter()
            .any(|w| w.key == key && !w.stop.load(Ordering::Acquire))
            || self.queued.iter().any(|(k, _)| *k == key)
        {
            return;
        }
        let ready = Instant::now() + Duration::from_millis(85);
        if key.panel().is_some() {
            self.queued.push_front((key, ready));
        } else {
            self.queued.push_back((key, ready));
        }
    }

    fn retain(&mut self, keep: impl Fn(&Query) -> bool) {
        self.queued.retain(|(key, _)| keep(key));
        self.cache.retain(|key, _| keep(key));
        for worker in &self.active {
            if !keep(&worker.key) {
                worker.stop.store(true, Ordering::Release);
            }
        }
    }

    fn complete(&mut self, key: Query, output: Option<Output>, journal: &mut watch::Journal) {
        let value = if let Some((_, generation)) = key.panel() {
            journal.publish("panel", "", Some(generation.to_string()));
            output.unwrap_or_else(|| Output::Panel(json!({"error":"timeout"})))
        } else {
            journal.publish("repository", "", None);
            output.unwrap_or(Output::Repo(RepositoryProbe::Unavailable))
        };
        self.cache.insert(key, (Instant::now(), value));
    }
}

impl State {
    pub(super) fn poll_probes(&mut self) {
        let p = &mut self.probes;
        for i in (0..p.active.len()).rev() {
            let worker = &p.active[i];
            if worker.handle.is_finished() {
                let worker = p.active.swap_remove(i);
                let output = worker.handle.join().ok();
                if !worker.stop.load(Ordering::Acquire) {
                    p.complete(worker.key, output, &mut self.journal);
                }
            } else if worker.started.elapsed() >= TIMEOUT
                && !worker.stop.swap(true, Ordering::AcqRel)
            {
                p.complete(worker.key.clone(), None, &mut self.journal);
            }
        }
        while p.active.len() < WORKERS
            && p.queued.front().is_some_and(|(_, t)| *t <= Instant::now())
        {
            let (key, _) = p.queued.pop_front().unwrap();
            let stop = Arc::new(AtomicBool::new(false));
            let cancel = stop.clone();
            let query = key.clone();
            let host = self.store.host_id().to_owned();
            let started = Instant::now();
            let handle = thread::Builder::new()
                .name("loom-probe".into())
                .spawn(move || {
                    disk::run(query, &host, &|| {
                        cancel.load(Ordering::Acquire) || started.elapsed() >= TIMEOUT
                    })
                });
            match handle {
                Ok(handle) => p.active.push(Worker {
                    key,
                    started,
                    stop,
                    handle,
                }),
                Err(_) => p.complete(key, None, &mut self.journal),
            }
        }
    }

    pub(super) fn probe_action(&mut self, action: &Action) -> Response {
        let key = match action {
            Action::RepoStatus => return self.repositories(),
            Action::PanelCancel { generation } => {
                let p = &mut self.probes;
                if p.panel
                    .as_ref()
                    .and_then(Query::panel)
                    .is_some_and(|(_, g)| g == *generation)
                {
                    p.panel = None;
                    p.retain(|k| k.panel().is_none());
                }
                return Ok(json!({"generation":generation,"cancelled":true}));
            }
            Action::GitStatus { path, generation } => Query::Git(path.clone(), *generation),
            Action::FilesList {
                path,
                root,
                generation,
            } => {
                if !path.starts_with(root) {
                    return Err(access::denied("outside_root"));
                }
                Query::Files(path.clone(), root.clone(), *generation)
            }
            _ => return Err(layout::missing()),
        };
        let (path, generation) = key.panel().unwrap();
        let p = &mut self.probes;
        if p.panel.as_ref() != Some(&key) {
            p.retain(|k| k.panel().is_none());
            p.panel = Some(key.clone());
        }
        let mut result = if let Some((_, Output::Panel(value))) = p.cache.get(&key) {
            value.clone()
        } else {
            p.enqueue(key.clone());
            json!({"pending":true})
        };
        result["pending"] = json!(!p.cache.contains_key(&key));
        result["path"] = json!(path);
        result["generation"] = json!(generation);
        Ok(result)
    }

    fn repositories(&mut self) -> Response {
        let w = self.workspace().clone();
        let mut dirs = BTreeMap::new();
        for tab in &w.tabs {
            tab.layout.visit(&mut |pane| {
                let id = layout::terminal(pane);
                if let Some(t) = self.live.get(id) {
                    let path = t.pty.with_metadata(|m| {
                        let (path, remote) = m.effective_folder();
                        remote.is_none().then(|| path.to_owned())
                    });
                    if let Some(path) = path {
                        dirs.insert(id, Query::Repo(path));
                    }
                }
                Ok(())
            })?;
        }
        let p = &mut self.probes;
        let keys = dirs.values().collect::<BTreeSet<_>>();
        p.retain(|k| k.panel().is_some() || keys.contains(k));
        p.groups
            .retain(|id, _| w.tabs.iter().any(|tab| tab.id == *id));
        let mut pending = false;
        for key in keys {
            if !p.cache.get(key).is_some_and(|(at, _)| at.elapsed() < TTL) {
                pending = true;
                p.enqueue(key.clone());
            }
        }
        for tab in &w.tabs {
            let group = p.groups.entry(tab.id.clone()).or_default();
            *group = tab.repository_group(group, |pane| {
                match dirs
                    .get(layout::terminal(pane))
                    .and_then(|k| p.cache.get(k))
                {
                    Some((at, Output::Repo(probe))) if at.elapsed() < TTL => probe.clone(),
                    _ => RepositoryProbe::Unavailable,
                }
            });
        }
        Ok(json!({"layout_rev":w.layout_rev,"pending":pending,"groups":p.groups}))
    }
}
