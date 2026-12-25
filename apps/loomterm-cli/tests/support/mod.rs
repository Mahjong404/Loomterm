use loom_platform::ipc::ProcessIdentity;
use serde_json::Value;
use std::{
    fs,
    path::Path,
    process::Command,
    time::{Duration, Instant},
};

pub struct Root(tempfile::TempDir);
impl Root {
    pub fn new() -> Self {
        let dir = tempfile::Builder::new()
            .prefix("loom-r1-")
            .tempdir()
            .unwrap();
        enroll(dir.path());
        Self(dir)
    }
}

impl std::ops::Deref for Root {
    type Target = Path;
    fn deref(&self) -> &Path {
        self.0.path()
    }
}

pub fn enroll(root: &Path) {
    fs::create_dir_all(root).unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(root, fs::Permissions::from_mode(0o700)).unwrap();
    }
    let bytes = serde_json::to_vec(&ProcessIdentity::current().unwrap()).unwrap();
    fs::write(root.join(".owner.json"), bytes).unwrap();
}

pub fn cli(root: &Path, args: &[&str]) -> Value {
    let output = Command::new(env!("CARGO_BIN_EXE_loomterm-cli"))
        .arg("--json")
        .args(args)
        .env("LOOMTERM_ROOT", root)
        .output()
        .unwrap();
    let value: Value =
        serde_json::from_slice(&output.stdout).unwrap_or_else(|_| panic!("{args:?} {output:?}"));
    assert_eq!(
        output.status.success(),
        value.get("code").is_none(),
        "{args:?} {value}"
    );
    value
}

pub fn ok(root: &Path, args: &[&str]) -> Value {
    let value = cli(root, args);
    assert!(value.get("code").is_none(), "{args:?} {value}");
    value
}

pub fn err(root: &Path, args: &[&str], code: &str) -> Value {
    let value = cli(root, args);
    assert_eq!(value["code"], code, "{args:?} {value}");
    assert_eq!(value.as_object().unwrap().len(), 4);
    value
}

pub fn start(root: &Path) -> Value {
    #[cfg(windows)]
    let program = ["cmd.exe", "/d", "/c", "echo fixture"];
    #[cfg(unix)]
    let program = ["/bin/echo", "fixture"];
    let mut args = vec!["new", "--wait", "--timeout", "10s", "--"];
    args.extend(program);
    let value = ok(root, &args);
    assert_eq!(value["exit_code"], 0, "{value}");
    value
}

pub fn stop(root: &Path) {
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        let v = cli(root, &["service", "stop", "--if-idle"]);
        if v["state"] == "draining" {
            break;
        }
        assert!(v["code"] == "Busy" && Instant::now() < deadline, "{v}");
        std::thread::sleep(Duration::from_millis(20));
    }
    loop {
        let actual = cli(root, &["service", "status"]);
        if actual["state"] == "stopped" {
            break;
        }
        assert!(
            Instant::now() < deadline,
            "stop outcome {actual}, workspace {:?}",
            fs::read_to_string(root.join("workspace.json"))
        );
        std::thread::sleep(Duration::from_millis(20));
    }
}
