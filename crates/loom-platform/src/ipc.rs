//! Same-user control transport. A connection pins OS evidence at accept.
//! Reading a frame can take time, so revalidate at the authorization point.
//! Endpoint names and serialized process IDs alone are never credentials.
use std::{io, time::Instant};

use loom_core::Principal;
use serde::{Deserialize, Serialize};

#[cfg(windows)]
mod security;
#[cfg(windows)]
mod windows;
#[cfg(windows)]
use windows as native;
#[cfg(unix)]
mod unix;
#[cfg(unix)]
use unix as native;

pub use native::{Connection, Endpoint, Origin, Server};

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ProcessIdentity {
    pub pid: u32,
    /// OS creation stamp, including a boot discriminator for relative clocks.
    pub started: u64,
}

impl ProcessIdentity {
    pub fn current() -> io::Result<Self> {
        native::identify(std::process::id())
    }

    /// For offline registration by a trusted launcher. A request cannot
    /// nominate its own launcher or supply a substitute for peer credentials.
    pub fn parent() -> io::Result<Self> {
        let current = Self::current()?;
        native::identify(native::parent(current.pid)?)
    }

    pub fn is_live(&self) -> bool {
        native::identify(self.pid).is_ok_and(|live| live == *self)
    }
}

pub struct Peer {
    process: native::Process,
    identity: ProcessIdentity,
    parent: Option<ProcessIdentity>,
}

#[cfg(windows)]
pub(crate) fn installed_process(pid: u32, root: &std::path::Path, image: &str) -> bool {
    native::Process::open(pid).is_ok_and(|p| p.matches_image(root, &[image]))
}

impl Peer {
    #[cfg(windows)]
    pub(crate) fn outside_origins<'a>(
        &self,
        mut origins: impl Iterator<Item = &'a Origin>,
    ) -> bool {
        origins.all(|o| matches!(o.contains(&self.process), Ok(false)))
            && self.process.identity().is_ok_and(|id| id == self.identity)
    }

    pub fn is_desktop(&self) -> bool {
        std::env::current_exe().is_ok_and(|exe| {
            exe.parent().is_some_and(|install| {
                self.process.matches_image(
                    install,
                    &[if cfg!(windows) {
                        "loomterm-desktop.exe"
                    } else {
                        "loomterm-desktop"
                    }],
                )
            })
        }) && self.process.identity().is_ok_and(|id| id == self.identity)
    }
    pub fn identity(&self) -> ProcessIdentity {
        self.identity
    }
    fn capture(pid: u32) -> io::Result<Self> {
        let process = native::Process::open(pid)?;
        let identity = process.identity()?;
        let parent = native::parent(pid).and_then(native::identify).ok();
        Ok(Self {
            process,
            identity,
            parent,
        })
    }

    /// The provider supplies its registered launcher and complete origin
    /// index. Missing or ambiguous evidence never confers external trust.
    pub fn principal<'a>(
        &self,
        owner: Option<&ProcessIdentity>,
        origins: impl IntoIterator<Item = (&'a str, &'a Origin)>,
    ) -> Principal {
        let mut matched = None;
        for (id, origin) in origins {
            match origin.contains(&self.process) {
                Ok(false) => {}
                Ok(true) if matched.is_none() => matched = Some(id),
                _ => return Principal::UnknownPrincipal,
            }
        }

        let external = owner.is_some_and(|identity| {
            identity.pid > 1
                && self.parent == Some(*identity)
                && identity.is_live()
                && native::parent(self.identity.pid).ok() == Some(identity.pid)
                && !parent_reused(identity, &self.identity)
        });
        if !self.process.identity().is_ok_and(|id| id == self.identity) {
            return Principal::UnknownPrincipal;
        }
        match (matched, external) {
            (Some(id), false) => Principal::TerminalPrincipal(id.to_owned()),
            (None, true) => Principal::Owner,
            (None, false) if self.is_desktop() => Principal::Owner,
            _ => Principal::UnknownPrincipal,
        }
    }
}

fn parent_reused(parent: &ProcessIdentity, child: &ProcessIdentity) -> bool {
    // Windows retains the creator PID after exit. A new process with
    // that PID and a later birth time cannot have launched this child.
    cfg!(windows) && parent.started > child.started
}

fn check_name(name: &str) -> io::Result<()> {
    if name.strip_prefix("loomterm-v1-").is_some_and(|suffix| {
        suffix.len() == 24
            && suffix
                .bytes()
                .all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase())
    }) {
        Ok(())
    } else {
        Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "invalid control endpoint",
        ))
    }
}

fn remaining_millis(deadline: Instant, max: u32) -> u32 {
    let remaining = deadline.saturating_duration_since(Instant::now());
    remaining.as_nanos().div_ceil(1_000_000).min(max.into()) as u32
}

#[cfg(test)]
mod tests;
