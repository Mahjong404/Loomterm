use super::*;
use loom_platform::SafeStore;
use loom_provider::ServiceHost;
use serde_json::json;
use std::fs;

#[test]
fn provider_and_desktop_leave_v001_data_untouched() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    let files = [
        (
            "data/Loomterm/daemon/workspace.json",
            json!({"version":1, "layout":{
                "tabs":[], "groups":[], "launches":{}, "selected":null, "next":1
            }}),
        ),
        (
            "config/Loomterm/sessions.json",
            json!({"sessions":[], "groups":[], "shown":0}),
        ),
        ("config/Loomterm/settings.json", json!({})),
    ];
    for (name, data) in &files {
        let path = root.join(name);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, data.to_string()).unwrap();
    }
    for path in [
        root.to_owned(),
        root.join("data/Loomterm"),
        root.join("data/Loomterm/daemon"),
        root.join("config/Loomterm"),
    ] {
        let count = path.read_dir().unwrap().count();
        for error in [
            Backend::open(&path).err(),
            LocalBackend::open(&path).err(),
            ServiceHost::open(&path).err(),
        ] {
            assert_eq!(error.unwrap().code, ErrorCode::StorageFault);
        }
        assert_eq!(path.read_dir().unwrap().count(), count);
    }
    for (name, data) in files {
        assert_eq!(
            fs::read_to_string(root.join(name)).unwrap(),
            data.to_string()
        );
    }
}

fn read(path: &Path) -> Value {
    serde_json::from_slice(&fs::read(path).unwrap()).unwrap()
}

#[test]
fn desktop_recovers_confirmed_copy_without_launcher_before_starting_local() {
    let tmp = tempfile::tempdir().unwrap();
    let source = tmp.path().join("source");
    let copy = tmp.path().join("copy");
    fs::create_dir(&copy).unwrap();
    let mut original = SafeStore::open(&source).unwrap();
    let mut policy = Policy::default();
    policy.provider.mode = ProviderMode::Local;
    original.save_policy(1, &policy).unwrap();
    fs::write(source.join(".owner.json"), b"source").unwrap();
    for name in [
        "env.meta.json",
        "workspace.json",
        "policy.toml",
        ".owner.json",
    ] {
        fs::copy(source.join(name), copy.join(name)).unwrap();
    }
    let env = copy.join("env.meta.json");
    let layout = copy.join("workspace.json");
    let journal = copy.join(".identity.pending");
    let old_env = read(&env);
    let old_layout = read(&layout);
    assert_eq!(
        Backend::open(&copy).err().unwrap().code,
        ErrorCode::Ambiguous
    );
    assert_eq!(fs::read(copy.join(".owner.json")).unwrap(), b"source");

    #[cfg(windows)]
    {
        // Hold just the second destination without delete sharing. The actual
        // commit fails after enrollment removal and the first rename.
        use std::os::windows::fs::OpenOptionsExt;
        let _reader = fs::OpenOptions::new()
            .read(true)
            .share_mode(1)
            .open(&layout)
            .unwrap();
        assert_eq!(
            SafeStore::confirm_copy(&copy).err().unwrap().detail,
            "state_commit_failed"
        );
    }
    #[cfg(unix)]
    {
        // Open files do not prevent Unix rename. Recreate the same boundary
        // with the actual before/after documents of a confirmed copy.
        drop(SafeStore::confirm_copy(&copy).unwrap());
        let redo = json!({
            "before":[old_env["header"], old_layout["header"]],
            "env":read(&env), "layout":read(&layout), "owner_hash":null
        });
        fs::write(&journal, redo.to_string()).unwrap();
        fs::write(&layout, old_layout.to_string()).unwrap();
    }
    let changed = read(&env);
    let id = &changed["header"]["env_id"];
    assert_ne!(*id, old_env["header"]["env_id"]);
    assert_eq!(read(&layout), old_layout);
    assert!(!copy.join(".owner.json").exists());
    assert_eq!(probe(&copy).unwrap_err().detail, "identity_pending");
    assert!(journal.exists());
    let mut backend = Backend::open(&copy).unwrap();
    assert!(matches!(&backend, Backend::Local(_)));
    assert_eq!(backend.request(Action::Status).unwrap()["env_id"], *id);
    assert_eq!(read(&layout)["header"]["env_id"], *id);
    assert!(!journal.exists());
    assert!(!copy.join(".owner.json").exists());
    assert_eq!(fs::read(source.join(".owner.json")).unwrap(), b"source");
    assert_eq!(read(&source.join("env.meta.json")), old_env);
    assert_eq!(read(&source.join("workspace.json")), old_layout);
}
