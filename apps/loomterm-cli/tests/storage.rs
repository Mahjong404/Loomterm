//! Exercise discovery and offline transitions through the real CLI. Fixtures
//! enroll only the test host and keep all roots inside isolated directories.
mod support;

use loom_core::Policy;
use loom_platform::SafeStore;
use serde_json::Value;
use std::{
    fs,
    path::Path,
    thread,
    time::{Duration, Instant},
};
use support::{Root, enroll, err, ok, start, stop};

const STATUS: &[&str] = &["service", "status"];
const NEW: &[&str] = &["new", "--background"];

#[test]
fn discovery_never_creates_state_or_repurposes_legacy_files() {
    let fixture = Root::new();
    let fresh = fixture.join("not-created");
    assert_eq!(ok(&fresh, STATUS)["state"], "uninitialized");
    ok(&fresh, &["list"]);
    assert!(!fresh.exists());

    let file = fixture.join("not-a-directory");
    fs::write(&file, b"intact").unwrap();
    err(&file, STATUS, "StorageFault");
    err(&file, NEW, "StorageFault");
    assert_eq!(fs::read(file).unwrap(), b"intact");

    for name in [
        "data/Loomterm/daemon/workspace.json",
        "config/Loomterm/sessions.json",
        "cache/Loomterm/updates/package.zip",
        "workspace.json",
    ] {
        let legacy = Root::new();
        let path = legacy.join(name);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        let contents = br#"{"version":1,"layout":{}}"#;
        fs::write(&path, contents).unwrap();
        err(&legacy, STATUS, "StorageFault");
        err(&legacy, NEW, "StorageFault");
        assert_eq!(fs::read(&path).unwrap(), contents);
        for file in [".startup.lock", ".lock", "env.meta.json", "policy.toml"] {
            assert!(!legacy.join(file).exists(), "{name}: {file}");
        }
    }
}

#[test]
fn v001_fixture_rejects_cli_bootstrap_and_identity_commands() {
    let root = Root::new();
    let files = [
        (
            "data/Loomterm/daemon/workspace.json",
            r#"{"version":1,"layout":{"tabs":[],"groups":[],"launches":{},"selected":null,"next":1}}"#,
        ),
        ("data/Loomterm/daemon/instance.lock", "old instance"),
        ("config/Loomterm/settings.json", "{}"),
        (
            "config/Loomterm/sessions.json",
            r#"{"sessions":[],"groups":[],"shown":0}"#,
        ),
    ];
    for (name, data) in files {
        let path = root.join(name);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, data).unwrap();
    }
    let count = root.read_dir().unwrap().count();
    for args in [
        STATUS,
        NEW,
        &["list"],
        &["env", "confirm-copy"],
        &["env", "confirm-move"],
    ] {
        err(&root, args, "StorageFault");
    }
    assert_eq!(root.read_dir().unwrap().count(), count);
    for (name, data) in files {
        assert_eq!(fs::read_to_string(root.join(name)).unwrap(), data);
    }
}

#[test]
fn interrupted_ownership_is_not_reported_as_an_empty_workspace() {
    let root = Root::new();
    let mut store = SafeStore::open(&root).unwrap();
    store.mark_running("interrupted-instance").unwrap();
    drop(store);
    err(&root, STATUS, "StartUnknown");
    err(&root, &["list"], "StartUnknown");
    let mut store = SafeStore::open(&root).unwrap();
    assert_eq!(store.running_instance(), Some("interrupted-instance"));
    store.mark_stopped().unwrap();
    drop(store);
    assert_eq!(ok(&root, STATUS)["state"], "stopped");
    assert_eq!(ok(&root, &["list"])["terminals"], serde_json::json!([]));
}

#[test]
fn confirmed_copy_has_its_own_service_and_no_inherited_enrollment() {
    let source = Root::new();
    let copy = Root::new();
    start(&source);
    let original = ok(&source, STATUS);
    stop(&source);
    let path = source.join("env.meta.json");
    let mut env: Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
    env["value"]["credential_refs"] = serde_json::json!(["fixture-ref"]);
    fs::write(path, env.to_string()).unwrap();
    let files = ["env.meta.json", "workspace.json", "policy.toml"];
    let before = files.map(|name| fs::read(source.join(name)).unwrap());
    for (name, contents) in files.iter().zip(&before) {
        fs::write(copy.join(name), contents).unwrap();
    }
    err(&copy, STATUS, "Ambiguous");
    err(&copy, NEW, "Ambiguous");
    err(&copy, &["env", "confirm-move"], "Ambiguous");
    assert_eq!(fs::read(copy.join(files[0])).unwrap(), before[0]);
    let copied = ok(&copy, &["env", "confirm-copy"]);
    for name in [files[0], files[1]] {
        let doc: Value = serde_json::from_slice(&fs::read(copy.join(name)).unwrap()).unwrap();
        assert_eq!(doc["header"]["env_id"], copied["env_id"]);
        if name == files[0] {
            assert_eq!(doc["value"]["credential_refs"], serde_json::json!([]));
            assert_ne!(doc["value"]["host_id"], env["value"]["host_id"]);
        }
    }
    assert!(!copy.join(".owner.json").exists());
    for (name, contents) in files.iter().zip(&before) {
        assert_eq!(fs::read(source.join(name)).unwrap(), *contents);
    }
    enroll(&copy);
    start(&source);
    start(&copy);
    let a = ok(&source, STATUS);
    let b = ok(&copy, STATUS);
    assert_eq!(a["env_id"], original["env_id"]);
    assert_ne!(a["env_id"], b["env_id"]);
    assert_ne!(a["instance_id"], b["instance_id"]);
    for (root, foreign) in [(&source, &b), (&copy, &a)] {
        let id = foreign["env_id"].as_str().unwrap();
        err(root, &["--env", id, "list"], "NotFound");
        err(
            root,
            &["--env", id, "service", "stop", "--if-idle"],
            "NotFound",
        );
    }
    assert_eq!(ok(&copy, STATUS)["instance_id"], b["instance_id"]);
    stop(&copy);
    assert_eq!(ok(&source, STATUS)["instance_id"], a["instance_id"]);
    stop(&source);
}

#[test]
fn rename_keeps_identity_and_an_unreachable_origin_requires_confirmation() {
    let fixture = Root::new();
    let initial = fixture.join("old");
    let moved = fixture.join("renamed");
    let nested = fixture.join("isolated/relocated");
    fs::create_dir(&initial).unwrap();
    enroll(&initial);
    start(&initial);
    let old = ok(&initial, STATUS);
    stop(&initial);
    fs::rename(&initial, &moved).unwrap();
    start(&moved);
    let current = ok(&moved, STATUS);
    assert_eq!(current["env_id"], old["env_id"]);
    assert_ne!(current["instance_id"], old["instance_id"]);
    stop(&moved);
    fs::create_dir(nested.parent().unwrap()).unwrap();
    fs::rename(&moved, &nested).unwrap();
    let before = fs::read(nested.join("env.meta.json")).unwrap();
    let owner = fs::read(nested.join(".owner.json")).unwrap();
    err(&nested, STATUS, "Ambiguous");
    err(&nested, NEW, "Ambiguous");
    assert_eq!(fs::read(nested.join("env.meta.json")).unwrap(), before);
    assert_eq!(fs::read(nested.join(".owner.json")).unwrap(), owner);
    ok(&nested, &["env", "confirm-move"]);
    assert_eq!(fs::read(nested.join(".owner.json")).unwrap(), owner);
    assert_eq!(ok(&nested, STATUS)["env_id"], old["env_id"]);
}

fn policy_when(root: &Path, predicate: impl Fn(&Value) -> bool) -> Value {
    let end = Instant::now() + Duration::from_secs(5);
    loop {
        let snapshot = ok(root, &["policy"]);
        if predicate(&snapshot) {
            return snapshot;
        }
        assert!(
            Instant::now() < end,
            "policy transition timed out: {snapshot}"
        );
        thread::sleep(Duration::from_millis(20));
    }
}

#[test]
fn manual_policy_edits_preserve_drafts_and_owner_control() {
    let root = Root::new();
    start(&root);
    let initial = ok(&root, &["policy"]);
    let path = root.join("policy.toml");
    let mut edited = Policy::default();
    edited.service_ui.show_tray_icon = true;
    fs::write(&path, toml::to_string(&edited).unwrap()).unwrap();
    let tray = policy_when(&root, |v| {
        v["policy"]["service_ui"]["show_tray_icon"] == true
    });
    assert_ne!(tray["policy_rev"], initial["policy_rev"]);
    assert_eq!(tray["auth_epoch"], initial["auth_epoch"]);

    let draft = "schema_version = 1\n[provider]\nmode = ";
    fs::write(&path, draft).unwrap();
    let warning = policy_when(&root, |v| v["policy_error"]["code"] == "PolicyReloadFailed");
    assert_eq!(warning["policy"], tray["policy"]);
    assert_eq!(warning["policy_rev"], tray["policy_rev"]);
    assert_eq!(warning["cli_enabled"], false);
    err(&root, &["list"], "AccessDenied");
    stop(&root);
    assert_eq!(fs::read_to_string(&path).unwrap(), draft);

    err(&root, NEW, "AccessDenied");
    let restricted = ok(&root, &["policy"]);
    assert_eq!(restricted["policy"]["access"]["cli_workspace_api"], false);
    assert_eq!(restricted["policy_error"]["code"], "PolicyReloadFailed");
    assert_eq!(fs::read_to_string(&path).unwrap(), draft);
    err(&root, &["list"], "AccessDenied");
    fs::write(&path, toml::to_string(&edited).unwrap()).unwrap();
    let repaired = policy_when(&root, |v| {
        v["policy"]["access"]["cli_workspace_api"] == true
    });
    assert_ne!(restricted["auth_epoch"], repaired["auth_epoch"]);
    assert!(repaired["policy_error"].is_null());
    ok(&root, &["list"]);
    stop(&root);
}
