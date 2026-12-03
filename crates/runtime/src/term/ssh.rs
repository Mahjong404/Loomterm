//! Resolves the route of the SSH process attached to a Terminal.

#[cfg(unix)]
use anyhow::Context as _;

use super::Pty;

#[derive(Clone, Copy, PartialEq, Eq)]
pub struct Probe {
    #[cfg(unix)]
    foreground: Option<i32>,
    #[cfg(windows)]
    root: u32,
}

impl Probe {
    pub fn new(pty: &Pty) -> anyhow::Result<Self> {
        Ok(Self {
            #[cfg(unix)]
            foreground: pty.foreground()?,
            #[cfg(windows)]
            root: pty.pid,
        })
    }

    pub fn resolve(self) -> anyhow::Result<Option<Vec<String>>> {
        Ok(self.args()?.as_deref().and_then(options))
    }

    #[cfg(unix)]
    fn args(self) -> anyhow::Result<Option<Vec<String>>> {
        use super::unix::{args, path};

        let Some(pid) = self.foreground else {
            return Ok(None);
        };
        let executable = path(pid).with_context(|| format!("SSH process {pid}"))?;
        if executable.file_name().is_none_or(|name| name != "ssh") {
            return Ok(None);
        }
        Ok(Some(
            args(pid).with_context(|| format!("SSH process {pid} arguments"))?,
        ))
    }

    #[cfg(windows)]
    fn args(self) -> anyhow::Result<Option<Vec<String>>> {
        use std::collections::{HashMap, HashSet};

        use super::procs::{command_line, processes};

        let mut children = HashMap::<_, Vec<_>>::new();
        let mut root_is_ssh = false;
        for (pid, parent, name) in processes()? {
            let is_ssh = name.eq_ignore_ascii_case("ssh.exe");
            root_is_ssh |= pid == self.root && is_ssh;
            children.entry(parent).or_default().push((pid, is_ssh));
        }
        if root_is_ssh {
            return Ok(Some(command_line(self.root)?));
        }
        let mut pending = vec![self.root];
        let mut seen = HashSet::from([self.root]);
        let mut found = None;
        while let Some(pid) = pending.pop() {
            for &(child, is_ssh) in children.get(&pid).into_iter().flatten() {
                if seen.insert(child) {
                    if is_ssh {
                        if found.replace(child).is_some() {
                            return Ok(None);
                        }
                    } else {
                        pending.push(child);
                    }
                }
            }
        }
        found.map(command_line).transpose().map_err(Into::into)
    }
}

fn destination(value: &str) -> bool {
    !value.is_empty()
        && !value.starts_with('-')
        && value
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || b"-_.@:%[]/".contains(&byte))
}

/// Extract only destination and supported connection options. An unknown option
/// may change how SSH interprets the destination, so decline that route.
fn options(args: &[String]) -> Option<Vec<String>> {
    if args.iter().map(String::len).sum::<usize>() > 8192 {
        return None;
    }
    let mut kept = Vec::new();
    let mut words = args.iter().skip(1);
    while let Some(word) = words.next() {
        let host = if word == "--" {
            words.next()?
        } else if let Some(flags) = word.strip_prefix('-') {
            for (index, flag) in flags.char_indices() {
                match flag {
                    '4' | '6' | 'C' => kept.push(format!("-{flag}")),
                    'A' | 'a' | 'f' | 'g' | 'K' | 'k' | 'M' | 'N' | 'n' | 'q' | 'T' | 't' | 'v'
                    | 'X' | 'x' | 'Y' | 'y' => {}
                    'B' | 'b' | 'c' | 'D' | 'E' | 'e' | 'I' | 'i' | 'J' | 'L' | 'l' | 'm' | 'o'
                    | 'P' | 'p' | 'R' | 'S' => {
                        let inline = &flags[index + 1..];
                        let value = if inline.is_empty() {
                            words.next()?
                        } else {
                            inline
                        };
                        match flag {
                            'D' | 'E' | 'e' | 'L' | 'R' => {}
                            'I' => return None, // Loading a PKCS#11 provider executes local code.
                            'i' | 'S' if !std::path::Path::new(value).is_absolute() => return None,
                            'J' if !value.split(',').all(destination) => return None,
                            'l' if !destination(value) => return None,
                            'o' => {
                                let (key, value) = value.split_once('=')?;
                                match key.to_ascii_lowercase().as_str() {
                                    "user" | "hostname" if destination(value) => {}
                                    "port" if value.parse::<u16>().is_ok_and(|port| port != 0) => {}
                                    "proxyjump" if value.split(',').all(destination) => {}
                                    "batchmode"
                                    | "clearallforwardings"
                                    | "forwardagent"
                                    | "forwardx11"
                                    | "requesttty" => break,
                                    _ => return None,
                                }
                                kept.extend(["-o".to_owned(), format!("{key}={value}")]);
                            }
                            _ => kept.extend([format!("-{flag}"), value.to_owned()]),
                        }
                        break;
                    }
                    _ => return None,
                }
            }
            continue;
        } else {
            word
        };
        // OpenSSH can still parse an option after the host.
        if !destination(host) || words.next().is_some_and(|word| word.starts_with('-')) {
            return None;
        }
        kept.push(host.clone());
        return Some(kept);
    }
    None
}

#[cfg(test)]
mod tests {
    use super::options;

    fn route(command: &str) -> Option<Vec<String>> {
        options(
            &command
                .split_whitespace()
                .map(str::to_owned)
                .collect::<Vec<_>>(),
        )
    }

    #[test]
    fn uses_the_process_destination_and_supported_connection_options() {
        assert_eq!(
            route("ssh -4Cp22 -oUser=me -J jump -L 8080:x:80 -- host uptime").unwrap(),
            [
                "-4", "-C", "-p", "22", "-o", "User=me", "-J", "jump", "host"
            ]
        );
        assert_eq!(route("ssh -oBatchMode=no host").unwrap(), ["host"]);
        assert!(route("ssh -p").is_none());
        assert!(route("ssh -- -host").is_none());
        assert!(route("ssh host -p 2222").is_none());
        assert!(route("ssh -oProxyCommand=command host").is_none());
        assert!(route("ssh -F custom host").is_none());
    }
}
