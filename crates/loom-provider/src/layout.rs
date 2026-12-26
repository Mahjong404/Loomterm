//! Layout transactions never own a process. Detaching a pane contracts
//! its parent split. Exited work is removed by terminal, not by tab ID.
use loom_core::{Axis, ContentRef, ErrorCode, LoomError, Pane, SplitLayout, Tab, Workspace};
use loom_protocol::Result;

fn conflict() -> LoomError {
    LoomError::new(ErrorCode::Conflict, "layout_conflict")
}
pub fn missing() -> LoomError {
    LoomError::new(ErrorCode::NotFound, "layout_target")
}
pub fn terminal(p: &Pane) -> &str {
    let ContentRef::Terminal(t) = &p.content;
    &t.terminal_id
}

fn prune(
    layout: SplitLayout,
    remove: &impl Fn(&Pane) -> bool,
    changed: &mut bool,
) -> Option<SplitLayout> {
    match layout {
        SplitLayout::Leaf(p) if remove(&p) => {
            *changed = true;
            None
        }
        leaf @ SplitLayout::Leaf(_) => Some(leaf),
        SplitLayout::Split {
            axis,
            first,
            second,
        } => {
            match (
                prune(*first, remove, changed),
                prune(*second, remove, changed),
            ) {
                (Some(a), Some(b)) => Some(SplitLayout::Split {
                    axis,
                    first: Box::new(a),
                    second: Box::new(b),
                }),
                (one, None) | (None, one) => one,
            }
        }
    }
}

pub fn remove(w: &mut Workspace, remove: impl Fn(&Pane) -> bool) -> Result<()> {
    let mut changed = false;
    w.tabs = std::mem::take(&mut w.tabs)
        .into_iter()
        .filter_map(|t| {
            let layout = prune(t.layout, &remove, &mut changed)?;
            Some(Tab { layout, ..t })
        })
        .collect();
    if !changed {
        return Err(missing());
    }
    w.layout_rev = w.layout_rev.checked_add(1).ok_or_else(conflict)?;
    Ok(())
}

pub fn work(w: &Workspace, id: &str) -> Result<Vec<String>> {
    let t = w.tabs.iter().find(|t| t.id == id).ok_or_else(missing)?;
    let mut ids = Vec::new();
    t.layout.visit(&mut |p| {
        ids.push(terminal(p).to_owned());
        Ok(())
    })?;
    ids.sort();
    ids.dedup();
    Ok(ids)
}

pub fn split(w: &mut Workspace, target: &str, other: &str) -> Result<()> {
    if target == other {
        return Err(conflict());
    }
    let other = w.remove_tab(other).map_err(|_| missing())?;
    let t = w
        .tabs
        .iter_mut()
        .find(|t| t.id == target)
        .ok_or_else(missing)?;
    // Keep persisted layouts within the JSON decoder's nesting limit.
    fn depth(node: &SplitLayout) -> usize {
        match node {
            SplitLayout::Leaf(_) => 1,
            SplitLayout::Split { first, second, .. } => 1 + depth(first).max(depth(second)),
        }
    }
    if depth(&other.layout).max(depth(&t.layout)) >= 32 {
        return Err(conflict());
    }
    t.layout = SplitLayout::Split {
        axis: Axis::Horizontal,
        first: Box::new(t.layout.clone()),
        second: Box::new(other.layout),
    };
    Ok(())
}
