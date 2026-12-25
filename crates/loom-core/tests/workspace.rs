use loom_core::*;
use std::path::PathBuf;

#[test]
fn manual_assignment_is_atomic_single_owner_without_duplicate_memberships() {
    let mut w = Workspace::default();
    w.add_tab(Tab::terminal("tab".into(), "p".into(), "t".into()))
        .unwrap();
    for id in ["one", "two"] {
        w.create_group(id.into(), id.into()).unwrap();
        w.assign_group("tab", Some(id)).unwrap();
        assert_eq!(w.tabs[0].group_id.as_deref(), Some(id));
    }
    assert_eq!(w.list_groups().len(), 2);
    assert_eq!(w.layout_rev, 5);
    let previous = w.clone();
    w.assign_group("tab", Some("two")).unwrap();
    assert_eq!(
        w.create_group("one".into(), "x".into()),
        Err(ErrorCode::Conflict)
    );
    assert_eq!(w.assign_group("tab", Some("bad")), Err(ErrorCode::NotFound));
    assert_eq!(
        w.add_tab(Tab::terminal("y".into(), "p".into(), "z".into())),
        Err(ErrorCode::Conflict)
    );
    assert_eq!(w, previous);
    let mut raw = serde_json::to_value(&w).unwrap();
    assert_eq!(serde_json::from_value::<Workspace>(raw.clone()).unwrap(), w);
    raw["tabs"][0]["group_id"] = "missing".into();
    assert!(serde_json::from_value::<Workspace>(raw).is_err());
    w.delete_group("two").unwrap();
    assert!(w.tabs[0].group_id.is_none());
    assert_eq!(w.layout_rev, 6);
    w.layout_rev = u64::MAX;
    assert_eq!(w.remove_tab("tab"), Err(ErrorCode::Conflict));
    assert_eq!(w.tabs.len(), 1);
}

fn local(host: &str) -> LogicalRepository {
    let path = if cfg!(windows) {
        r"C:\git\.git"
    } else {
        "/git/.git"
    };
    LogicalRepository::resolve([], host, PathBuf::from(path)).unwrap()
}

#[test]
fn remote_priority_normalization_and_redaction() {
    let resolve = |pairs: &[(&str, &str)]| {
        LogicalRepository::resolve(pairs.iter().copied(), "h", PathBuf::new())
    };
    let git = "git@Git.EXAMPLE:owner/App.git";
    let other = "ssh://git@git.example/fork/App.git";
    let repo = resolve(&[("origin", git)]).unwrap();
    assert_eq!(
        repo,
        LogicalRepository::Remote {
            authority: "git.example".into(),
            path: "owner/App".into()
        }
    );
    assert_eq!(Some(repo.clone()), resolve(&[("b", other), ("a", git)]));
    for uri in [
        "https://me:secret@git.example:443/owner/App.git/?token=secret#secret",
        "ssh://me@Git.example:22/owner/App",
        "git://git.example/owner/App",
    ] {
        let id = resolve(&[("a", other), ("origin", uri)]).unwrap();
        assert_eq!(repo, id);
        assert!(!format!("{id:?}").contains("secret"));
    }
    for uri in [
        other,
        "ssh://me@git.example:100/owner/App",
        "git@else.example:owner/App",
    ] {
        assert_ne!(Some(&repo), resolve(&[("origin", uri)]).as_ref());
    }
    assert_ne!(local("host1"), local("host2"));
    assert_eq!(resolve(&[("origin", "https://secret@"), ("a", git)]), None);
}

#[test]
fn all_panes_contribute_once_and_probe_failure_preserves_last_trusted_group() {
    use RepositoryGroup::*;
    use RepositoryProbe::*;
    let mut t = Tab::terminal("tab".into(), "left".into(), "a".into());
    t.layout = SplitLayout::Split {
        axis: Axis::Horizontal,
        first: Box::new(t.layout),
        second: Box::new(Tab::terminal("t".into(), "right".into(), "b".into()).layout),
    };
    let probes = [
        Unassociated,
        Found(local("a")),
        Found(local("b")),
        Unavailable,
    ];
    for l in &probes {
        for r in &probes {
            let expected = match (l, r) {
                (Unavailable, _) | (_, Unavailable) => Unknown,
                (Unassociated, Unassociated) => Current(Association::Unassociated),
                (Found(a), Found(b)) if a != b => Current(Association::Mixed),
                (Found(repo), _) | (_, Found(repo)) => Current(Association::Single(repo.clone())),
            };
            let select = |p: &Pane| if p.id == "left" { l.clone() } else { r.clone() };
            assert_eq!(t.repository_group(&Unknown, select), expected);
            if let Current(known) = &expected {
                let stale = Stale(known.clone());
                assert_eq!(t.repository_group(&expected, |_| Unavailable), stale);
                assert_eq!(t.repository_group(&stale, |_| Unavailable), stale);
                assert_eq!(t.repository_group(&stale, select), expected);
            }
        }
    }
}
