use super::*;
use sha2::{Digest, Sha256};
use std::{fs, time::Duration};
use tempfile::tempdir;

fn duplicate(from: &Path, to: &Path) {
    fs::create_dir_all(to).unwrap();
    for name in [META, WORKSPACE, "policy.toml", ".owner.json"] {
        if from.join(name).exists() {
            fs::copy(from.join(name), to.join(name)).unwrap();
        }
    }
}

fn rejected<T>(result: Result<T>, code: ErrorCode) {
    assert_eq!(result.err().expect("must not succeed").code, code);
}

#[test]
fn probes_are_read_only_and_locks_serialize_boot_and_ownership() {
    let tmp = tempdir().unwrap();
    let root = tmp.path().join("new");
    assert!(probe(&root).unwrap().is_none());
    assert!(!root.exists());
    fs::create_dir(&root).unwrap();
    fs::write(root.join(".owner.json"), "registration").unwrap();
    assert!(probe(&root).unwrap().is_none());
    assert_eq!(root.read_dir().unwrap().count(), 1);
    let guard = StartupGuard::acquire(&root, Duration::ZERO).unwrap();
    rejected(
        StartupGuard::acquire(&root, Duration::ZERO),
        ErrorCode::StartUnknown,
    );
    let mut s = SafeStore::open(&root).unwrap();
    rejected(SafeStore::open(&root), ErrorCode::Busy);
    let id = s.identity().clone();
    let host = s.host_id().to_owned();
    assert_eq!(id.last_known_path, root.canonicalize().unwrap());
    assert_eq!(
        id.path_hash,
        Sha256::digest(id.last_known_path.as_os_str().as_encoded_bytes())[..16]
    );
    assert_eq!(
        endpoint(&id).strip_prefix("loomterm-v1-").unwrap().len(),
        24
    );
    s.mark_running("instance").unwrap();
    let live = probe(&root).unwrap().unwrap();
    assert!(live.active && !live.interrupted);
    assert_eq!(live.running_instance.as_deref(), Some("instance"));
    drop(s);
    drop(guard);
    assert!(probe(&root).unwrap().unwrap().interrupted);
    let mut reopened = SafeStore::open(&root).unwrap();
    assert_eq!(reopened.identity(), &id);
    assert_eq!(reopened.host_id(), host);
    reopened.mark_stopped().unwrap();
    drop(reopened);
    let offline = probe(&root).unwrap().unwrap();
    assert!(!offline.active && !offline.interrupted);
    assert_eq!(fs::read(root.join(".owner.json")).unwrap(), b"registration");
}

#[test]
fn invalid_and_legacy_roots_are_never_initialized() {
    rejected(
        resolve_root(Some(Path::new("relative"))),
        ErrorCode::StorageFault,
    );
    let tmp = tempdir().unwrap();
    let file = tmp.path().join("file");
    fs::write(&file, "old").unwrap();
    rejected(SafeStore::open(&file), ErrorCode::StorageFault);
    for (n, marker) in [
        "data/Loomterm/daemon/workspace.json",
        "config/Loomterm/sessions.json",
        "settings.json",
        WORKSPACE,
        "instance.lock",
    ]
    .iter()
    .enumerate()
    {
        let root = tmp.path().join(n.to_string());
        let path = root.join(marker);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(&path, b"legacy").unwrap();
        rejected(probe(&root), ErrorCode::StorageFault);
        rejected(
            StartupGuard::acquire(&root, Duration::ZERO),
            ErrorCode::StorageFault,
        );
        rejected(SafeStore::open(&root), ErrorCode::StorageFault);
        assert_eq!(fs::read(path).unwrap(), b"legacy");
        for name in [META, ".lock", ".startup.lock", "policy.toml"] {
            assert!(!root.join(name).exists());
        }
    }
}

#[test]
fn relocation_preserves_identity_and_rewrites_only_changed_metadata() {
    let tmp = tempdir().unwrap();
    let a = tmp.path().join("a");
    let b = tmp.path().join("b");
    let s = SafeStore::open(&a).unwrap();
    let saved = s.identity().clone();
    let before = s.env.header.clone();
    let layout = fs::read(a.join(WORKSPACE)).unwrap();
    drop(s);
    fs::rename(a, &b).unwrap();
    let q = probe(&b).unwrap().unwrap();
    assert_eq!(q.identity.env_id, saved.env_id);
    assert_ne!(endpoint(&q.identity), endpoint(&saved));
    let s = SafeStore::open(&b).unwrap();
    assert_eq!(s.identity(), &q.identity);
    assert_eq!(s.env.header.file_epoch, before.file_epoch + 1);
    assert_ne!(s.env.header.write_nonce, before.write_nonce);
    assert_eq!(fs::read(b.join(WORKSPACE)).unwrap(), layout);
    drop(s);
    let nested = tmp.path().join("other/nested");
    fs::create_dir(nested.parent().unwrap()).unwrap();
    fs::rename(&b, &nested).unwrap();
    rejected(SafeStore::open(&nested), ErrorCode::Ambiguous);
    assert_eq!(
        SafeStore::confirm_move(&nested).unwrap().identity().env_id,
        saved.env_id
    );
}

#[test]
fn copy_needs_consent_and_rekeys_both_files_without_mutating_source() {
    let tmp = tempdir().unwrap();
    let a = tmp.path().join("a");
    let b = tmp.path().join("b");
    let mut source = SafeStore::open(&a).unwrap();
    source.mark_running("source").unwrap();
    fs::write(a.join(".owner.json"), b"old").unwrap();
    let original = fs::read(a.join(META)).unwrap();
    duplicate(&a, &b);
    rejected(probe(&b), ErrorCode::Ambiguous);
    rejected(SafeStore::open(&b), ErrorCode::Ambiguous);
    rejected(SafeStore::confirm_move(&b), ErrorCode::Ambiguous);
    assert_eq!(fs::read(b.join(META)).unwrap(), original);
    let copy = SafeStore::confirm_copy(&b).unwrap();
    assert_ne!(copy.identity().env_id, source.identity().env_id);
    assert_eq!(copy.layout.header.env_id, copy.identity().env_id);
    assert_eq!(
        copy.layout.header.file_epoch,
        source.layout.header.file_epoch + 1
    );
    assert_eq!(copy.running_instance(), None);
    assert!(!b.join(".owner.json").exists());
    assert_eq!(fs::read(a.join(".owner.json")).unwrap(), b"old");
    assert_eq!(fs::read(a.join(META)).unwrap(), original);
    drop(copy);
    rejected(SafeStore::confirm_copy(&b), ErrorCode::Conflict);
}

#[test]
fn interrupted_transaction_requires_recovery_and_is_idempotent() {
    let tmp = tempdir().unwrap();
    let a = tmp.path().join("a");
    let b = tmp.path().join("b");
    let source = SafeStore::open(&a).unwrap();
    duplicate(&a, &b);
    let writer = Writer::acquire(b.canonicalize().unwrap()).unwrap();
    let tx = Transaction::begin(&writer, Some((&source.env, &source.layout))).unwrap();
    tx.interrupt_after_metadata(&writer).unwrap();
    drop(writer);
    let changed = document::<Environment>(&b, META).unwrap().unwrap().header;
    assert_ne!(changed.env_id, source.identity().env_id);
    rejected(load(&b), ErrorCode::StorageFault);
    rejected(probe(&b), ErrorCode::StartUnknown);
    for _ in 0..2 {
        SafeStore::recover(&b).unwrap();
    }
    let copy = SafeStore::open(&b).unwrap();
    assert_eq!(copy.env.header, changed);
    assert_eq!(copy.layout.header.env_id, changed.env_id);
    assert!(!b.join(JOURNAL).exists());
    assert_eq!(copy.workspace(), source.workspace());
}

#[test]
fn recovery_preserves_new_enrollment_and_rejects_reintroduced_credentials() {
    let tmp = tempdir().unwrap();
    let a = tmp.path().join("original");
    let b = tmp.path().join("copy");
    let source = SafeStore::open(&a).unwrap();
    fs::write(a.join(".owner.json"), b"old").unwrap();
    duplicate(&a, &b);
    let writer = Writer::acquire(b.canonicalize().unwrap()).unwrap();
    let tx = Transaction::begin(&writer, Some((&source.env, &source.layout))).unwrap();
    tx.interrupt_after_metadata(&writer).unwrap();
    drop(writer);
    let after = fs::read(b.join(META)).unwrap();
    fs::write(b.join(".owner.json"), b"unrelated").unwrap();
    rejected(SafeStore::recover(&b), ErrorCode::StorageFault);
    assert_eq!(fs::read(b.join(".owner.json")).unwrap(), b"unrelated");
    fs::write(b.join(".owner.json"), b"old").unwrap();
    let mut altered: serde_json::Value = serde_json::from_slice(&after).unwrap();
    altered["value"]["credential_refs"] = serde_json::json!(["stale"]);
    fs::write(b.join(META), altered.to_string()).unwrap();
    rejected(SafeStore::open(&b), ErrorCode::StorageFault);
    assert_eq!(fs::read(b.join(".owner.json")).unwrap(), b"old");
    assert_eq!(
        fs::read(b.join(WORKSPACE)).unwrap(),
        fs::read(a.join(WORKSPACE)).unwrap()
    );
    rejected(probe(&b), ErrorCode::StartUnknown);
    fs::write(b.join(META), after).unwrap();
    SafeStore::recover(&b).unwrap();
    let copy = SafeStore::open(&b).unwrap();
    assert!(copy.env.value.credential_refs.is_empty());
    assert!(!b.join(".owner.json").exists());
    assert_eq!(fs::read(a.join(".owner.json")).unwrap(), b"old");
}

#[test]
fn metadata_conflict_blocks_policy_and_layout_until_explicit_retry() {
    let tmp = tempdir().unwrap();
    let root = tmp.path();
    let mut store = SafeStore::open(root).unwrap();
    let snapshot = |name| fs::read(root.join(name)).unwrap();
    let policy = snapshot("policy.toml");
    let layout = snapshot(WORKSPACE);
    let env = snapshot(META);
    let mut altered: serde_json::Value = serde_json::from_slice(&env).unwrap();
    altered["header"]["write_nonce"] = Uuid::new_v4().to_string().into();
    fs::write(root.join(META), altered.to_string()).unwrap();
    rejected(store.mark_stopped(), ErrorCode::StorageFault);
    assert!(store.is_faulted());
    rejected(
        store.retry_workspace(&Workspace::default()),
        ErrorCode::StorageFault,
    );
    fs::write(root.join(META), &env).unwrap();
    rejected(store.mark_stopped(), ErrorCode::StorageFault);
    assert_eq!(snapshot(WORKSPACE), layout);
    store.retry_workspace(&Workspace::default()).unwrap();
    fs::write(root.join(META), altered.to_string()).unwrap();
    rejected(
        store.save_policy(1, &Policy::restricted()),
        ErrorCode::StorageFault,
    );
    assert_eq!(snapshot("policy.toml"), policy);
    assert!(store.is_faulted());
}

#[test]
fn recovery_stops_on_a_third_commit_and_leaves_evidence_intact() {
    let tmp = tempdir().unwrap();
    let root = tmp.path().canonicalize().unwrap();
    let writer = Writer::acquire(root.clone()).unwrap();
    Transaction::begin(&writer, None).unwrap();
    fs::write(root.join(WORKSPACE), b"unrelated").unwrap();
    drop(writer);
    rejected(SafeStore::recover(&root), ErrorCode::StorageFault);
    assert_eq!(fs::read(root.join(WORKSPACE)).unwrap(), b"unrelated");
    assert!(!root.join(META).exists());
    assert!(root.join(JOURNAL).exists());
}

#[test]
fn independent_headers_are_fenced_and_faults_latch() {
    for field in ["env_id", "file_epoch", "write_nonce"] {
        let tmp = tempdir().unwrap();
        let root = tmp.path();
        let mut s = SafeStore::open(root).unwrap();
        let before = s.env.header.clone();
        let mut w = Workspace::default();
        w.create_group("g".into(), "group".into()).unwrap();
        s.save_workspace(&w).unwrap();
        assert_eq!(s.workspace(), &w);
        assert_eq!(s.env.header, before);
        let path = root.join(WORKSPACE);
        let mut disk: serde_json::Value =
            serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
        disk["header"][field] = if field == "file_epoch" {
            99.into()
        } else {
            Uuid::new_v4().to_string().into()
        };
        let raw = serde_json::to_vec(&disk).unwrap();
        fs::write(&path, &raw).unwrap();
        rejected(s.mark_running("new"), ErrorCode::StorageFault);
        assert!(s.is_faulted());
        rejected(
            s.save_policy(1, &Policy::default()),
            ErrorCode::StorageFault,
        );
        assert_eq!(fs::read(path).unwrap(), raw);
    }
}

#[test]
fn missing_root_is_not_recreated_during_commit() {
    let tmp = tempdir().unwrap();
    let root = tmp.path().join("before");
    let mut s = SafeStore::open(&root).unwrap();
    let missing = tmp.path().join("missing");
    #[cfg(unix)]
    fs::rename(&root, tmp.path().join("after")).unwrap();
    // Windows prevents a rename while the lock denies delete sharing.
    // Inject the unavailable path while retaining the same live handle.
    #[cfg(windows)]
    {
        s.writer.root = missing.clone();
    }
    rejected(s.mark_stopped(), ErrorCode::StorageFault);
    assert!(s.is_faulted());
    assert!(!missing.exists());
    #[cfg(unix)]
    assert!(!root.exists());
}

#[test]
fn policy_drafts_survive_hot_and_cold_loads_and_stale_saves() {
    let tmp = tempdir().unwrap();
    let root = tmp.path();
    let path = root.join("policy.toml");
    let mut s = SafeStore::open(root).unwrap();
    assert_eq!(s.policy(), &Policy::default());
    let mut tray = s.policy().clone();
    tray.service_ui.show_tray_icon = true;
    s.save_policy(1, &tray).unwrap();
    assert_eq!((s.policy_rev(), s.auth_epoch()), (2, 1));
    let restricted = Policy::restricted();
    let valid = toml::to_string(&restricted).unwrap();
    fs::write(&path, &valid).unwrap();
    rejected(s.save_policy(2, &tray), ErrorCode::Conflict);
    assert!(s.reload_policy().unwrap());
    assert_eq!((s.policy_rev(), s.auth_epoch()), (3, 2));
    fs::write(&path, "schema_version = 1").unwrap();
    rejected(s.reload_policy(), ErrorCode::PolicyReloadFailed);
    assert_eq!(s.policy(), &restricted);
    assert!(!s.is_faulted());
    rejected(s.save_policy(3, &tray), ErrorCode::PolicyReloadFailed);
    drop(s);
    let (offline, warning) = super::offline_policy(root).unwrap();
    assert_eq!(offline, Policy::restricted());
    assert_eq!(warning.unwrap().code, ErrorCode::PolicyReloadFailed);
    let mut cold = SafeStore::open(root).unwrap();
    assert_eq!(
        cold.policy_error().unwrap().code,
        ErrorCode::PolicyReloadFailed
    );
    assert!(!cold.policy().access.cli_workspace_api);
    assert_eq!(fs::read_to_string(&path).unwrap(), "schema_version = 1");
    fs::write(&path, toml::to_string(&tray).unwrap()).unwrap();
    assert!(cold.reload_policy().unwrap());
    assert!(cold.policy_error().is_none());
    assert_eq!(cold.policy(), &tray);
}

#[test]
fn metadata_cas_and_advisory_fingerprint_changes_are_separate() {
    let tmp = tempdir().unwrap();
    let root = tmp.path();
    let store = SafeStore::open(root).unwrap();
    let previous = store.env.header.clone();
    let mut update = store.env.value.clone();
    update.identity.volume_fingerprint = "another_mount".into();
    update.identity.path_hash = [0; 16];
    let changed = atomic::next(Some(&previous), &previous.env_id, update).unwrap();
    atomic::commit(&store.writer, META, Some(&previous), &changed).unwrap();
    rejected(
        atomic::commit(&store.writer, META, Some(&previous), &changed),
        ErrorCode::StorageFault,
    );
    drop(store);
    let reopened = SafeStore::open(root).unwrap();
    assert_eq!(reopened.identity().env_id, previous.env_id);
    assert_eq!(reopened.env.header.file_epoch, previous.file_epoch + 2);
}

#[test]
fn canonical_alias_does_not_create_another_endpoint_or_writer() {
    let tmp = tempdir().unwrap();
    let root = tmp.path().join("canonical");
    let store = SafeStore::open(&root).unwrap();
    #[cfg(windows)]
    let alias = tmp.path().join("CANONICAL");
    #[cfg(unix)]
    let alias = {
        let alias = tmp.path().join("linked");
        std::os::unix::fs::symlink(&root, &alias).unwrap();
        alias
    };
    let other = probe(&alias).unwrap().unwrap();
    assert_eq!(endpoint(&other.identity), endpoint(store.identity()));
    assert!(other.active);
    rejected(SafeStore::open(&alias), ErrorCode::Busy);
}

#[cfg(windows)]
#[test]
fn concurrent_reader_during_atomic_publish() {
    // Hold the exact reader used by atomic::bytes through the first rename.
    let tmp = tempdir().unwrap();
    let mut store = SafeStore::open(tmp.path()).unwrap();
    let reader = fs::File::open(tmp.path().join(WORKSPACE)).unwrap();
    let release = std::thread::spawn(move || {
        std::thread::sleep(Duration::from_millis(40));
        drop(reader);
    });
    let result = store.mark_running("test");
    release.join().unwrap();
    result.unwrap();
    assert_eq!(store.running_instance(), Some("test"));
}
