//! A14 lab. Only fixture executables in fresh temporary roots.
#![cfg(windows)]
use sha2::{Digest, Sha256};
use std::{
    env,
    fs::{self, File, OpenOptions},
    io::{self, Write},
    os::windows::{fs::OpenOptionsExt, io::AsRawHandle},
    path::{Path, PathBuf},
    process::{self, Child, Command, Stdio},
    thread,
    time::{Duration, Instant},
};
use windows_sys::Win32::System::Threading::QueryFullProcessImageNameW;
const PARTS: [&str; 9] = [
    "loomterm-desktop.exe",
    "loomterm-service.exe",
    "loomterm-handoff.exe",
    "loomterm-updater.exe",
    "bin/loomterm.exe",
    "bin/ltm.exe",
    "conpty.dll",
    "OpenConsole.exe",
    "OpenConsoleProxy.dll",
];
struct Lab(PathBuf);
impl Drop for Lab {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}
fn hash(path: &Path) -> io::Result<[u8; 32]> {
    let mut h = Sha256::new();
    io::copy(&mut File::open(path)?, &mut h)?;
    Ok(h.finalize().into())
}
fn matches(root: &Path, version: &str) -> bool {
    PARTS.iter().all(|part| {
        hash(&root.join("install").join(part)).is_ok_and(|h| {
            fs::read(root.join(version).join(format!("{part}.hash")))
                .is_ok_and(|expected| expected == h)
        })
    })
}
fn replace(root: &Path, version: &str, part: &str) {
    let src = root.join(version).join(part);
    assert_eq!(
        hash(&src).unwrap().as_slice(),
        fs::read(root.join(version).join(format!("{part}.hash"))).unwrap()
    );
    fs::copy(src, root.join("install").join(part)).unwrap();
}
fn prepare() -> Lab {
    let root = env::temp_dir().join(format!("update-{:x}", getrandom::u64().unwrap()));
    fs::create_dir(&root).unwrap();
    let lab = Lab(root);
    let root = &lab.0;
    for dir in ["install/bin", "old/bin", "new/bin", "a", "b"] {
        fs::create_dir_all(root.join(dir)).unwrap();
    }
    for data in ["a", "b"] {
        fs::write(root.join(data).join("state"), data).unwrap();
    }
    File::create(root.join("gate")).unwrap();
    let exe = env::current_exe().unwrap();
    for version in ["old", "new"] {
        for (i, part) in PARTS.iter().enumerate() {
            let dst = root.join(version).join(part);
            if i < 6 {
                fs::copy(&exe, &dst).unwrap();
                // Distinct PE overlay markers for the old and new test roles.
                write!(
                    OpenOptions::new().append(true).open(&dst).unwrap(),
                    "{part}-{version}"
                )
                .unwrap();
            } else {
                let vendor = Path::new(env!("CARGO_MANIFEST_DIR"))
                    .join("../../vendor/conpty")
                    .join(env::consts::ARCH);
                fs::copy(vendor.join(part), &dst).unwrap();
            }
            fs::write(
                root.join(version).join(format!("{part}.hash")),
                hash(&dst).unwrap(),
            )
            .unwrap();
            if version == "old" {
                replace(root, version, part);
            }
        }
    }
    fs::copy(&exe, root.join("installer.exe")).unwrap();
    fs::copy(root.join("new").join(PARTS[3]), root.join("stage.exe")).unwrap();
    assert!(matches(root, "old"));
    lab
}
// Parse a fixed VT sequence entirely in memory, without launching a user shell.
fn engine_healthy(fault: bool) -> bool {
    use alacritty_terminal::{
        Term,
        event::VoidListener,
        index::{Column, Line},
        term::{Config, test::TermSize},
        vte::ansi::Processor,
    };
    let mut term = Term::new(Config::default(), &TermSize::new(12, 3), VoidListener);
    let mut parser: Processor = Processor::new();
    parser.advance(&mut term, if fault { b"FAIL" } else { b"\x1b[2;3HOK" });
    let row = &term.grid()[Line(1)];
    row[Column(2)].c == 'O' && row[Column(3)].c == 'K'
}
fn worker(root: &Path, name: &str, role: &str, data: &str) -> Command {
    let mut cmd = Command::new(root.join(name));
    cmd.current_dir(root)
        .env("LOOMTERM_ROOT", root.join(data))
        .env("R0_UPDATE_ROLE", role)
        .args(["--exact", "fixture_process", "--ignored", "--nocapture"])
        .stdout(Stdio::null());
    cmd
}
fn gate(root: &Path) -> File {
    OpenOptions::new()
        .read(true)
        .write(true)
        .open(root.join("gate"))
        .unwrap()
}
#[test]
#[ignore = "only in a temporary installation"]
fn fixture_process() {
    let role = env::var("R0_UPDATE_ROLE").unwrap();
    let root = env::current_dir().unwrap();
    assert!(env::current_exe().unwrap().starts_with(&root) && root.starts_with(env::temp_dir()));
    assert!(
        root.file_name()
            .unwrap()
            .to_string_lossy()
            .starts_with("update-")
    );
    let lease = gate(&root);
    match role.as_str() {
        "hold" | "activate" => {
            if lease.try_lock_shared().is_err() || root.join("journal").exists() {
                process::exit(23)
            }
            if role == "activate" {
                process::exit(0)
            }
            let _pty = File::open(root.join("install/conpty.dll")).unwrap();
            File::create(root.join(process::id().to_string())).unwrap();
            io::stdin().read_line(&mut String::new()).unwrap();
        }
        "check" | "core-fault" => process::exit(
            if matches(&root, "new") && engine_healthy(role == "core-fault") {
                0
            } else {
                24
            },
        ),
        fault => {
            if lease.try_lock().is_err() {
                process::exit(22)
            }
            if occupancy(&root, &[]).is_some() {
                process::exit(21)
            }
            if fault == "handover" {
                process::exit(30)
            }
            let journal = root.join("journal");
            File::create_new(&journal).unwrap().sync_all().unwrap();
            if fault == "before" {
                process::exit(31)
            }
            for (i, part) in PARTS.iter().enumerate() {
                replace(&root, "new", part);
                if i == 3 && fault == "half" {
                    process::exit(32)
                }
            }
            let desktop = "install/loomterm-desktop.exe";
            match fault {
                "start" => fs::write(root.join(desktop), b"invalid PE").unwrap(),
                "missing" => fs::remove_file(root.join("install/conpty.dll")).unwrap(),
                "mismatch" => {
                    fs::write(root.join("install/OpenConsoleProxy.dll"), b"wrong").unwrap()
                }
                "health" => replace(&root, "old", PARTS[1]),
                "restart" => process::exit(33),
                "core" | "ok" => {}
                _ => panic!("unknown fault"),
            }
            match worker(
                &root,
                desktop,
                if fault == "core" {
                    "core-fault"
                } else {
                    "check"
                },
                "a",
            )
            .status()
            {
                Err(e) if fault == "start" && matches!(e.raw_os_error(), Some(193 | 216)) => {
                    process::exit(34)
                }
                Err(e) => panic!("unexpected launch failure {e}"),
                Ok(s) if s.code() == Some(24) => process::exit(35),
                Ok(s) => assert!(s.success()),
            }
            assert!(matches(&root, "new"));
            fs::remove_file(journal).unwrap();
            process::exit(0)
        }
    }
}
fn code(cmd: &mut Command) -> i32 {
    cmd.status().unwrap().code().unwrap()
}
fn recover(root: &Path) {
    let guard = gate(root);
    guard.try_lock().unwrap();
    let journal = root.join("journal");
    if journal.exists() {
        for part in PARTS {
            replace(root, "old", part);
        }
        assert!(matches(root, "old"));
        fs::remove_file(journal).unwrap();
    }
}
#[test]
fn interrupted_whole_package_and_self_replacement() {
    for helper in ["stage.exe", "installer.exe"] {
        let lab = prepare();
        let root = &lab.0;
        let service = hold(root, PARTS[1], "b");
        assert_eq!(code(&mut worker(root, helper, "ok", "a")), 22);
        assert!(matches(root, "old") && !root.join("journal").exists());
        drain(service);
        let unknown = OpenOptions::new()
            .read(true)
            .share_mode(0)
            .open(root.join("install/OpenConsole.exe"))
            .unwrap();
        assert_eq!(code(&mut worker(root, helper, "ok", "a")), 21);
        drop(unknown);
        assert!(matches(root, "old") && !root.join("journal").exists());
        for (fault, expected) in [
            ("handover", 30),
            ("before", 31),
            ("half", 32),
            ("start", 34),
            ("missing", 35),
            ("mismatch", 35),
            ("health", 35),
            ("core", 35),
            ("restart", 33),
            ("ok", 0),
        ] {
            // The installer stand-in verifies the whole package before handing off.
            // The staged worker verifies each part as it copies. No signature trust is modeled.
            let trusted = if helper == "installer.exe" {
                for part in PARTS {
                    assert_eq!(
                        hash(&root.join("new").join(part)).unwrap().as_slice(),
                        fs::read(root.join("new").join(format!("{part}.hash"))).unwrap()
                    );
                }
                env::current_exe().unwrap()
            } else {
                root.join("new").join(PARTS[3])
            };
            assert_eq!(hash(&root.join(helper)).unwrap(), hash(&trusted).unwrap());
            assert_eq!(
                code(&mut worker(root, helper, fault, "b")),
                expected,
                "{helper} {fault}"
            );
            if expected != 0 {
                if fault != "handover" {
                    assert_eq!(
                        code(&mut worker(
                            root,
                            "install/bin/loomterm.exe",
                            "activate",
                            "b"
                        )),
                        23
                    );
                }
                recover(root);
                recover(root);
                assert!(matches(root, "old"));
            } else {
                assert!(matches(root, "new"));
            }
            for data in ["a", "b"] {
                let dir = root.join(data);
                assert_eq!(fs::read_dir(&dir).unwrap().count(), 1);
                assert_eq!(fs::read_to_string(dir.join("state")).unwrap(), data);
            }
            eprintln!("A14 {helper} {fault} exit={expected} coherent");
        }
    }
}

fn image(child: &Child) -> PathBuf {
    let mut buf = vec![0u16; 32768];
    let mut len = buf.len() as u32;
    // SAFETY: Child retains the process handle. len bounds the writable UTF-16 buffer.
    assert_ne!(
        unsafe { QueryFullProcessImageNameW(child.as_raw_handle(), 0, buf.as_mut_ptr(), &mut len) },
        0
    );
    PathBuf::from(String::from_utf16(&buf[..len as usize]).unwrap())
        .canonicalize()
        .unwrap()
}

fn hold(root: &Path, part: &str, data: &str) -> Child {
    let mut child = worker(root, &format!("install/{part}"), "hold", data)
        .stdin(Stdio::piped())
        .spawn()
        .unwrap();
    let start = Instant::now();
    while !root.join(child.id().to_string()).exists() {
        assert!(child.try_wait().unwrap().is_none() && start.elapsed() < Duration::from_secs(20));
        thread::sleep(Duration::from_millis(5));
    }
    child
}
fn drain(mut child: Child) {
    drop(child.stdin.take());
    assert!(child.wait().unwrap().success());
}
#[test]
fn two_environments_and_cold_start_barrier() {
    let lab = prepare();
    let root = &lab.0;
    let gate_a = gate(root);
    let mut group = Vec::new();
    for (i, part) in PARTS[..6].iter().enumerate() {
        let child = hold(root, part, if i == 1 { "b" } else { "a" });
        assert_eq!(
            image(&child),
            root.join("install").join(part).canonicalize().unwrap()
        );
        group.push(child);
    }
    assert!(gate_a.try_lock().is_err());
    assert!(
        OpenOptions::new()
            .write(true)
            .open(root.join("install").join(PARTS[3]))
            .is_err()
    );
    assert_eq!(
        probe(&root.join("install/conpty.dll"), false),
        Some(Block::Sharing)
    );
    let service = group.remove(1);
    for child in group {
        drain(child);
    }
    assert_eq!(occupancy(root, &[&service]), Some(Block::Working));
    assert!(matches(root, "old"));
    drain(service);
    gate_a.try_lock().unwrap();
    assert!(gate(root).try_lock().is_err());
    for part in &PARTS[..6] {
        assert_eq!(
            code(&mut worker(
                root,
                &format!("install/{part}"),
                "activate",
                "b"
            )),
            23
        );
    }
    drop(gate_a);
    assert_eq!(
        code(&mut worker(
            root,
            "install/loomterm-handoff.exe",
            "activate",
            "b"
        )),
        0
    );
    assert_eq!(occupancy(root, &[]), None);
}

#[derive(Debug, PartialEq)]
enum Block {
    Missing,
    Directory,
    Denied,
    Sharing,
    Working,
    Unknown,
}
fn classify(error: io::Error, directory: bool) -> Block {
    match error.raw_os_error() {
        Some(2 | 3) => Block::Missing,
        Some(5 | 19) if directory => Block::Directory,
        Some(5) => Block::Denied,
        Some(32 | 33) => Block::Sharing,
        _ => Block::Unknown,
    }
}
fn probe(path: &Path, directory: bool) -> Option<Block> {
    let mut access = OpenOptions::new();
    access.write(true).share_mode(0);
    if directory {
        access.create_new(true);
    }
    access.open(path).err().map(|e| classify(e, directory))
}
fn occupancy(root: &Path, known: &[&Child]) -> Option<Block> {
    let install = root.join("install").canonicalize().unwrap();
    if known.iter().any(|c| image(c).starts_with(&install)) {
        return Some(Block::Working);
    }
    PARTS
        .iter()
        .find_map(|part| match probe(&install.join(part), false) {
            Some(Block::Sharing) => Some(Block::Unknown),
            v => v,
        })
}
#[test]
fn distinguish_sharing_denial_and_unknown_occupant() {
    let lab = prepare();
    let root = &lab.0;
    assert_eq!(probe(&root.join("absent"), false), Some(Block::Missing));
    // Inject the OS error for the directory probe without changing ACLs.
    assert_eq!(
        classify(io::Error::from_raw_os_error(5), true),
        Block::Directory
    );
    let file = root.join("denied");
    File::create(&file).unwrap();
    let original = file.metadata().unwrap().permissions();
    let mut denied = original.clone();
    denied.set_readonly(true);
    fs::set_permissions(&file, denied).unwrap();
    let result = probe(&file, false);
    fs::set_permissions(&file, original).unwrap();
    assert_eq!(result, Some(Block::Denied));
    for part in &PARTS[6..] {
        let path = root.join("install").join(part);
        let lock = OpenOptions::new()
            .read(true)
            .share_mode(0)
            .open(&path)
            .unwrap();
        assert_eq!(probe(&path, false), Some(Block::Sharing));
        assert_eq!(occupancy(root, &[]), Some(Block::Unknown));
        drop(lock);
    }
    assert!(matches(root, "old"));
}
