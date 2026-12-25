use std::{env, fs, path::PathBuf};

fn main() {
    println!("cargo:rerun-if-changed=../../vendor/conpty");
    if env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows") {
        conpty();
    }
}

/// Copies the target's ConPTY files where its executables land.
fn conpty() {
    let arch = env::var("CARGO_CFG_TARGET_ARCH").expect("build: cargo names no target arch");
    let from = PathBuf::from("../../vendor/conpty").join(&arch);
    let full =
        fs::canonicalize(&from).unwrap_or_else(|e| panic!("build: {} unread: {e}", from.display()));
    // Tests copy it beside themselves.
    println!("cargo:rustc-env=LOOMTERM_CONPTY={}", full.display());
    let out = PathBuf::from(env::var("OUT_DIR").expect("build: cargo names no OUT_DIR"));
    let up = |n: usize| {
        out.ancestors()
            .nth(n)
            .expect("build: OUT_DIR is too shallow")
    };
    let named = |n: usize| out.ancestors().nth(n).and_then(|dir| dir.file_name());
    let build = Some("build".as_ref());
    let profile = if named(1) == Some("script".as_ref()) && named(2) == build {
        // huacnlee's cargo: PROFILE/build/PACKAGE/HASH/build/script/out.
        Some(up(6))
    } else if named(2) == build {
        None
    } else if named(3) == build {
        // Cargo 1.100: PROFILE/build/PACKAGE/HASH/out. Tests stage their own files.
        Some(up(4))
    } else {
        panic!(
            "build: OUT_DIR {} lies under no PROFILE/build",
            out.display()
        )
    };
    let dirs = match profile {
        // Cargo's own: PROFILE/build/PACKAGE-HASH/out.
        None => {
            let profile = up(3);
            vec![
                profile.to_path_buf(),
                profile.join("deps"),
                profile.join("examples"),
            ]
        }
        Some(profile) => {
            let target = env::var("TARGET").expect("build: cargo names no TARGET");
            let mut place = PathBuf::new();
            if profile.parent().and_then(|dir| dir.file_name()) == Some(target.as_ref()) {
                place.push(&target);
            }
            place.push(profile.file_name().expect("a profile name"));
            // Shared build caches may be separate from the executable target directory.
            let manifest = env::var("CARGO_MANIFEST_DIR").expect("build: no manifest folder");
            let root = PathBuf::from(manifest).join("../..");
            let target_dir = env::var_os("CARGO_TARGET_DIR").unwrap_or_else(|| "target".into());
            let profile = root.join(target_dir).join(place);
            vec![profile.clone(), profile.join("examples")]
        }
    };
    for dir in dirs {
        fs::create_dir_all(&dir)
            .unwrap_or_else(|e| panic!("build: {} not made: {e}", dir.display()));
        for file in ["conpty.dll", "OpenConsole.exe", "OpenConsoleProxy.dll"] {
            fs::copy(from.join(file), dir.join(file)).unwrap_or_else(|e| {
                panic!(
                    "build: {file} for {arch} not copied to {}: {e}",
                    dir.display()
                )
            });
        }
    }
}
