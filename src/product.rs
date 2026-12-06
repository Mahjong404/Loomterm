//! Product identities used by the initialization baseline.

use std::{ffi::OsString, path::PathBuf};

use anyhow::{Context as _, ensure};

const DIRECTORY: &str = "Loomterm";

/// The ELYTerminal release recorded in docs/zh_cn/upstream.md.
pub(crate) const UPSTREAM_VERSION: &str = "0.2.8";

// These inherited services refer to ELYTerminal's releases and Windows registrations.
pub const UPSTREAM_SERVICES_ENABLED: bool = false;

pub(crate) fn directory(platform: fn() -> Option<PathBuf>, kind: &str) -> anyhow::Result<PathBuf> {
    directory_for(std::env::var_os("LOOMTERM_ROOT"), platform, kind)
}

fn directory_for(
    test_root: Option<OsString>,
    platform: fn() -> Option<PathBuf>,
    kind: &str,
) -> anyhow::Result<PathBuf> {
    let base = if let Some(root) = test_root {
        let root = PathBuf::from(root);
        ensure!(root.is_absolute(), "LOOMTERM_ROOT must be an absolute path");
        root.join(kind)
    } else {
        platform().with_context(|| format!("platform has no {kind} directory"))?
    };
    Ok(base.join(DIRECTORY))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn product_paths_have_an_independent_namespace() {
        let fallback = || Some(PathBuf::from("platform"));
        assert_eq!(
            directory_for(None, fallback, "config").unwrap(),
            PathBuf::from("platform").join("Loomterm"),
        );
        let root = std::env::temp_dir();
        for kind in ["config", "data", "cache"] {
            assert_eq!(
                directory_for(Some(root.clone().into_os_string()), fallback, kind).unwrap(),
                root.join(kind).join("Loomterm"),
            );
        }
        assert!(directory_for(Some("relative".into()), fallback, "config").is_err());
    }
}
