use crate::{Pane, Tab};
use std::path::PathBuf;

/// The provider supplies Git facts for each worktree. Never compare basenames.
#[derive(serde::Serialize, serde::Deserialize, Clone, Debug, Eq, PartialEq)]
pub enum LogicalRepository {
    Remote {
        authority: String,
        path: String,
    },
    Local {
        host_id: String,
        canonical_git_common_dir: PathBuf,
    },
}

impl LogicalRepository {
    /// An unsupported or malformed configured remote is unknown. In particular,
    /// do not log it or silently fall through to another repository identity.
    pub fn resolve<'a>(
        remotes: impl IntoIterator<Item = (&'a str, &'a str)>,
        host_id: &str,
        canonical_git_common_dir: PathBuf,
    ) -> Option<Self> {
        let selected = remotes
            .into_iter()
            .min_by_key(|(name, _)| (*name != "origin", *name));
        if let Some((_, url)) = selected {
            return remote(url);
        }
        if host_id.is_empty() || !canonical_git_common_dir.is_absolute() {
            return None;
        }
        Some(Self::Local {
            host_id: host_id.to_owned(),
            canonical_git_common_dir,
        })
    }
}

// Common Git network transports use the same repository path. Strip userinfo,
// signed query and fragment before forming an identity. Preserve path case and
// nonstandard ports so two namespaces are not silently merged.
fn remote(url: &str) -> Option<LogicalRepository> {
    let raw = url.trim().split(['?', '#']).next()?;
    let (authority, path, default_port) = if let Some((scheme, rest)) = raw.split_once("://") {
        let port = match scheme.to_ascii_lowercase().as_str() {
            "https" => 443,
            "http" => 80,
            "ssh" => 22,
            "git" => 9418,
            _ => return None,
        };
        let (host, path) = rest.split_once('/')?;
        (host, path, port)
    } else {
        // SCP-like [user@]host:path, including bracketed IPv6.
        let address = if let Some((user, host_path)) = raw.split_once('@') {
            if user.contains(['/', ':', '\\']) || host_path.contains('@') {
                return None;
            }
            host_path
        } else {
            raw
        };
        let index = if address.starts_with('[') {
            address.find("]:")? + 1
        } else {
            address.find(':')?
        };
        if index == 1 && !raw.contains('@') {
            return None;
        }
        (&address[..index], &address[index + 1..], 22)
    };
    let host = authority.rsplit('@').next()?;
    let (host, port) = if let Some((host, port)) = host.rsplit_once(':')
        && !port.contains(']')
    {
        let port = port.parse::<u16>().ok()?;
        (host, port)
    } else {
        (host, default_port)
    };
    if host.is_empty()
        || host.contains(['/', '\\'])
        || host.contains(char::is_whitespace)
        || port == 0
    {
        return None;
    }
    let mut authority = host.to_ascii_lowercase();
    if port != default_port {
        authority.push_str(&format!(":{port}"))
    }
    let path = path.trim_matches('/');
    let path = path.strip_suffix(".git").unwrap_or(path);
    if path.is_empty() || path.contains(['@', '\\']) || path.contains(char::is_control) {
        return None;
    }
    Some(LogicalRepository::Remote {
        authority,
        path: path.to_owned(),
    })
}

#[derive(serde::Serialize, serde::Deserialize, Clone, Debug, Eq, PartialEq)]
pub enum RepositoryProbe {
    Unavailable,
    Unassociated,
    Found(LogicalRepository),
}

#[derive(serde::Serialize, serde::Deserialize, Clone, Debug, Eq, PartialEq)]
pub enum Association {
    Unassociated,
    Single(LogicalRepository),
    Mixed,
}

#[derive(serde::Serialize, serde::Deserialize, Clone, Debug, Default, Eq, PartialEq)]
pub enum RepositoryGroup {
    #[default]
    Unknown,
    Current(Association),
    Stale(Association),
}

impl Tab {
    /// Supply cached results for this layout revision. Focus and manual group
    /// membership cannot influence the automatic grouping.
    pub fn repository_group(
        &self,
        previous: &RepositoryGroup,
        mut probe: impl FnMut(&Pane) -> RepositoryProbe,
    ) -> RepositoryGroup {
        let mut result = Association::Unassociated;
        let inspected = self.layout.visit(&mut |p| {
            match probe(p) {
                RepositoryProbe::Unavailable => return Err(()),
                RepositoryProbe::Unassociated => {}
                RepositoryProbe::Found(repo) => match &result {
                    Association::Unassociated => result = Association::Single(repo),
                    Association::Single(known) if *known != repo => result = Association::Mixed,
                    _ => {}
                },
            }
            Ok(())
        });
        if inspected.is_ok() {
            return RepositoryGroup::Current(result);
        }
        match previous {
            RepositoryGroup::Unknown => RepositoryGroup::Unknown,
            RepositoryGroup::Current(known) | RepositoryGroup::Stale(known) => {
                RepositoryGroup::Stale(known.clone())
            }
        }
    }
}
