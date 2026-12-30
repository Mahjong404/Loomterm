//! Pure tree-list flattening, virtual Git tree builder, and bounded sticky
//! ancestor calculation (max 3 sticky layers with compact ellipsis overflow).
use serde_json::Value;
use std::{
    collections::{BTreeMap, BTreeSet},
    path::{Path, PathBuf},
};

pub const ROW_HEIGHT: f32 = 26.0;
pub const MAX_STICKY_DEPTH: usize = 3;

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct TreeEntry {
    pub name: String,
    pub path: PathBuf,
    pub relative: String,
    pub is_dir: bool,
    pub git_status: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct TreeRow {
    pub entry: TreeEntry,
    pub depth: usize,
    /// Indices (into the flattened `rows` slice) of all ancestor directories.
    pub ancestors: Vec<usize>,
    pub expanded: bool,
    pub loading: bool,
}

/// Flattens cached directory entries starting with the root folder itself
/// at `depth = 0` (e.g. `▾ 📁 Loomterm`) so users always see their root context.
pub(crate) fn flatten_tree(
    root: &Path,
    cache: &BTreeMap<PathBuf, Vec<TreeEntry>>,
    expanded: &BTreeSet<PathBuf>,
    pending: Option<&Path>,
) -> Vec<TreeRow> {
    let mut out = Vec::new();
    let root_name = root
        .file_name()
        .and_then(|n| n.to_str())
        .filter(|s| !s.is_empty())
        .map(str::to_owned)
        .unwrap_or_else(|| root.display().to_string());
    let root_open = expanded.contains(root);
    out.push(TreeRow {
        entry: TreeEntry {
            name: root_name,
            path: root.to_path_buf(),
            relative: ".".into(),
            is_dir: true,
            git_status: None,
        },
        depth: 0,
        ancestors: Vec::new(),
        expanded: root_open,
        loading: root_open && pending == Some(root) && !cache.contains_key(root),
    });
    if root_open {
        let mut stack = vec![0usize];
        push_children(root, 1, cache, expanded, pending, &mut stack, &mut out);
    }
    out
}

fn push_children(
    dir: &Path,
    depth: usize,
    cache: &BTreeMap<PathBuf, Vec<TreeEntry>>,
    expanded: &BTreeSet<PathBuf>,
    pending: Option<&Path>,
    ancestors: &mut Vec<usize>,
    out: &mut Vec<TreeRow>,
) {
    let Some(entries) = cache.get(dir) else {
        return;
    };
    let mut sorted = entries.clone();
    sorted.sort_by(|a, b| {
        b.is_dir.cmp(&a.is_dir).then_with(|| {
            a.name
                .to_ascii_lowercase()
                .cmp(&b.name.to_ascii_lowercase())
        })
    });
    for entry in sorted {
        let is_open = entry.is_dir && expanded.contains(&entry.path);
        let is_loading = entry.is_dir
            && is_open
            && pending == Some(entry.path.as_path())
            && !cache.contains_key(&entry.path);
        let row_idx = out.len();
        out.push(TreeRow {
            entry: entry.clone(),
            depth,
            ancestors: ancestors.clone(),
            expanded: is_open,
            loading: is_loading,
        });
        if is_open {
            ancestors.push(row_idx);
            push_children(
                &entry.path,
                depth + 1,
                cache,
                expanded,
                pending,
                ancestors,
                out,
            );
            ancestors.pop();
        }
    }
}

pub(crate) fn build_git_tree(
    root: &Path,
    changes: &[Value],
) -> (BTreeMap<PathBuf, Vec<TreeEntry>>, BTreeSet<PathBuf>) {
    build_git_tree_with_sep(root, changes, cfg!(windows))
}

/// Builds a virtual directory tree map from flat Git status `changes`.
/// Only treats `\` as a path separator on Windows so Unix filenames containing
/// backslashes remain intact.
pub(crate) fn build_git_tree_with_sep(
    root: &Path,
    changes: &[Value],
    backslash_is_sep: bool,
) -> (BTreeMap<PathBuf, Vec<TreeEntry>>, BTreeSet<PathBuf>) {
    let mut map: BTreeMap<PathBuf, BTreeMap<String, TreeEntry>> = BTreeMap::new();
    let mut expanded = BTreeSet::new();
    expanded.insert(root.to_path_buf());
    for item in changes {
        let Some(rel) = item["path"].as_str() else {
            continue;
        };
        let status = item["status"].as_str().map(str::to_owned);
        let parts: Vec<&str> = rel
            .split(|c| c == '/' || (backslash_is_sep && c == '\\'))
            .filter(|s| !s.is_empty())
            .collect();
        if parts.is_empty() {
            continue;
        }
        let mut cur_dir = root.to_path_buf();
        let mut cur_rel = String::new();
        for (idx, part) in parts.iter().enumerate() {
            if !cur_rel.is_empty() {
                cur_rel.push('/');
            }
            cur_rel.push_str(part);
            let is_dir = idx + 1 < parts.len();
            let entry_path = cur_dir.join(part);
            map.entry(cur_dir.clone())
                .or_default()
                .entry((*part).to_owned())
                .or_insert_with(|| TreeEntry {
                    name: (*part).to_owned(),
                    path: entry_path.clone(),
                    relative: cur_rel.clone(),
                    is_dir,
                    git_status: (!is_dir).then(|| status.clone()).flatten(),
                });
            if is_dir {
                expanded.insert(entry_path.clone());
                cur_dir = entry_path;
            }
        }
    }
    let cache = map
        .into_iter()
        .map(|(k, v)| (k, v.into_values().collect()))
        .collect();
    (cache, expanded)
}

/// Computes bounded sticky ancestor rows for `scroll_y` (at most `max_layers`).
/// When depth exceeds `max_layers`, returns a compact `… /` overflow label
/// plus the innermost `max_layers - 1` ancestors.
pub(crate) fn sticky_ancestors(
    rows: &[TreeRow],
    scroll_y: f32,
    row_h: f32,
    max_layers: usize,
) -> (Option<String>, Vec<TreeRow>) {
    if rows.is_empty() || scroll_y <= 2.0 || max_layers == 0 {
        return (None, Vec::new());
    }
    let first_idx = (scroll_y / row_h).floor() as usize;
    let Some(top_row) = rows.get(first_idx.min(rows.len() - 1)) else {
        return (None, Vec::new());
    };
    let mut chain: Vec<TreeRow> = top_row
        .ancestors
        .iter()
        .filter_map(|&idx| rows.get(idx).cloned())
        .collect();
    if top_row.entry.is_dir && top_row.expanded && (first_idx as f32 + 0.35) * row_h < scroll_y {
        chain.push(top_row.clone());
    }
    if chain.is_empty() {
        return (None, Vec::new());
    }
    if chain.len() <= max_layers {
        return (None, chain);
    }
    let keep = max_layers.saturating_sub(1);
    let dropped = chain.len() - keep;
    let prefix = chain
        .iter()
        .take(dropped)
        .map(|r| r.entry.name.as_str())
        .collect::<Vec<_>>()
        .join(" / ");
    let kept = chain.split_off(dropped);
    (Some(format!("… {prefix}")), kept)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn sticky_ancestors_caps_at_three_layers_with_ellipsis() {
        let root = Path::new("repo");
        let a = root.join("a");
        let b = a.join("b");
        let c = b.join("c");
        let d = c.join("d");
        let mut cache = BTreeMap::new();
        cache.insert(
            root.to_path_buf(),
            vec![TreeEntry {
                name: "a".into(),
                path: a.clone(),
                relative: "a".into(),
                is_dir: true,
                git_status: None,
            }],
        );
        cache.insert(
            a.clone(),
            vec![TreeEntry {
                name: "b".into(),
                path: b.clone(),
                relative: "a/b".into(),
                is_dir: true,
                git_status: None,
            }],
        );
        cache.insert(
            b.clone(),
            vec![TreeEntry {
                name: "c".into(),
                path: c.clone(),
                relative: "a/b/c".into(),
                is_dir: true,
                git_status: None,
            }],
        );
        cache.insert(
            c.clone(),
            vec![TreeEntry {
                name: "d".into(),
                path: d.clone(),
                relative: "a/b/c/d".into(),
                is_dir: true,
                git_status: None,
            }],
        );
        cache.insert(
            d.clone(),
            vec![TreeEntry {
                name: "leaf.rs".into(),
                path: d.join("leaf.rs"),
                relative: "a/b/c/d/leaf.rs".into(),
                is_dir: false,
                git_status: None,
            }],
        );
        let expanded = BTreeSet::from([root.to_path_buf(), a, b, c, d]);
        let rows = flatten_tree(root, &cache, &expanded, None);
        assert_eq!(rows.len(), 6);
        assert_eq!(rows[0].entry.name, "repo");
        let (overflow, kept) = sticky_ancestors(&rows, ROW_HEIGHT * 5.0 + 4.0, ROW_HEIGHT, 3);
        assert_eq!(overflow.as_deref(), Some("… repo / a / b"));
        let names: Vec<_> = kept.iter().map(|r| r.entry.name.as_str()).collect();
        assert_eq!(names, vec!["c", "d"]);
    }

    #[test]
    fn git_tree_groups_nested_changes_and_expands_parents() {
        let changes = vec![
            json!({"path": "crates/loom-ui/src/theme.rs", "status": "M"}),
            json!({"path": "crates/loom-ui/src/lib.rs", "status": "A"}),
        ];
        let (cache, expanded) = build_git_tree(Path::new("repo"), &changes);
        let rows = flatten_tree(Path::new("repo"), &cache, &expanded, None);
        assert_eq!(rows.len(), 6);
        assert_eq!(rows[0].entry.name, "repo");
        assert_eq!(rows[4].entry.git_status.as_deref(), Some("A"));
        assert_eq!(rows[5].entry.git_status.as_deref(), Some("M"));
    }

    #[test]
    fn unix_git_tree_preserves_backslashes_in_filenames() {
        let changes = vec![json!({"path": "dir/a\\b.txt", "status": "M"})];
        let (cache, expanded) = build_git_tree_with_sep(Path::new("repo"), &changes, false);
        let rows = flatten_tree(Path::new("repo"), &cache, &expanded, None);
        assert_eq!(rows.len(), 3);
        assert_eq!(rows[2].entry.name, "a\\b.txt");
    }
}
