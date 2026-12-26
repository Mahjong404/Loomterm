use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum RepositoryKind {
    Single,
    Mixed,
    Unassociated,
    Unknown,
    Stale,
}
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct RepositoryGroup {
    pub key: String,
    pub label: String,
    pub kind: RepositoryKind,
    pub panes: Vec<String>,
}
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct RepositoryProbe {
    pub root: PathBuf,
    pub branch: Option<String>,
    pub stale: bool,
}

pub fn group_panes(
    panes: impl IntoIterator<Item = (String, Option<RepositoryProbe>)>,
) -> Vec<RepositoryGroup> {
    let mut groups: HashMap<String, RepositoryGroup> = HashMap::new();
    for (pane, probe) in panes {
        let (key, label, kind) = match probe {
            Some(p) if p.stale => (
                p.root.to_string_lossy().into_owned(),
                p.root.to_string_lossy().into_owned(),
                RepositoryKind::Stale,
            ),
            Some(p) => (
                p.root.to_string_lossy().into_owned(),
                p.root.to_string_lossy().into_owned(),
                RepositoryKind::Single,
            ),
            None => (
                "<unassociated>".into(),
                "Unassociated terminals".into(),
                RepositoryKind::Unassociated,
            ),
        };
        groups
            .entry(key.clone())
            .or_insert_with(|| RepositoryGroup {
                key,
                label,
                kind,
                panes: Vec::new(),
            })
            .panes
            .push(pane);
    }
    let mut result: Vec<_> = groups.into_values().collect();
    result.sort_by(|a, b| a.key.cmp(&b.key));
    if result.len() > 1 {
        for group in &mut result {
            if group.kind == RepositoryKind::Single {
                group.kind = RepositoryKind::Mixed;
            }
        }
    }
    result
}

#[derive(Default)]
pub struct ProbeCache {
    entries: HashMap<PathBuf, (Option<RepositoryProbe>, Instant)>,
}
impl ProbeCache {
    pub fn get(&self, path: &Path, now: Instant, ttl: Duration) -> Option<Option<RepositoryProbe>> {
        self.entries
            .get(path)
            .and_then(|(value, at)| (now.duration_since(*at) <= ttl).then(|| value.clone()))
    }
    pub fn insert(&mut self, path: PathBuf, value: Option<RepositoryProbe>, now: Instant) {
        self.entries.insert(path, (value, now));
    }
    pub fn len(&self) -> usize {
        self.entries.len()
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn groups_and_marks_mixed_repositories() {
        let groups = group_panes([
            (
                "a".into(),
                Some(RepositoryProbe {
                    root: PathBuf::from("/r"),
                    branch: None,
                    stale: false,
                }),
            ),
            ("b".into(), None),
        ]);
        assert_eq!(groups.len(), 2);
        assert!(groups.iter().any(|g| g.kind == RepositoryKind::Mixed));
        assert!(
            groups
                .iter()
                .any(|g| g.kind == RepositoryKind::Unassociated)
        );
    }
    #[test]
    fn cache_expires_without_io() {
        let mut cache = ProbeCache::default();
        let t = Instant::now();
        cache.insert(PathBuf::from("/r"), None, t);
        assert!(
            cache
                .get(
                    Path::new("/r"),
                    t + Duration::from_millis(10),
                    Duration::from_secs(1)
                )
                .is_some()
        );
        assert!(
            cache
                .get(
                    Path::new("/r"),
                    t + Duration::from_secs(2),
                    Duration::from_secs(1)
                )
                .is_none()
        );
    }
}
