//! Compatibility entry point for the original control commands.

use std::{collections::BTreeMap, io::ErrorKind};

use alacritty_terminal::term::TermMode;
use anyhow::{Context as _, bail, ensure};
use gpui::Keystroke;
use loomterm_daemon::{
    Client, default_root,
    protocol::{Phase, Reply, Request, TerminalState, TerminalStatus},
};

use crate::term::keys::{self, Action, Key, Kitty};

use super::{LONGEST, USAGE};

/// None means there is no Daemon endpoint and the embedded comparison can try its own door.
pub(super) fn ask(words: &[String]) -> Option<anyhow::Result<String>> {
    let client = match default_root().and_then(|root| Ok(Client::new(root)?)) {
        Ok(client) => client,
        Err(error) => return Some(Err(error)),
    };
    let response = match client.request(Request::Status) {
        Ok(response) => response,
        Err(error)
            if matches!(
                error.kind(),
                ErrorKind::NotFound | ErrorKind::ConnectionRefused
            ) =>
        {
            return None;
        }
        Err(error) => return Some(Err(error).context("contact Loomterm Daemon")),
    };
    Some((|| {
        ensure!(
            matches!(
                response.reply,
                Reply::Status {
                    phase: Phase::Ready,
                    ..
                }
            ),
            "Loomterm Daemon is not ready"
        );
        let settings = crate::settings::load(&super::folder()?.join("settings.json"))?;
        ensure!(
            settings.control,
            "Settings › Terminal › Command line control is off"
        );
        let control = Control {
            client,
            instance: response.instance.id,
            natural_text_editing: cfg!(target_os = "macos") && settings.natural_text_editing,
        };
        ensure!(
            matches!(control.call(Request::Hello)?, Reply::Hello { .. }),
            "Unexpected Loomterm Daemon handshake response"
        );
        control.dispatch(words)
    })())
}

struct Control {
    client: Client,
    instance: String,
    natural_text_editing: bool,
}

impl Control {
    fn call(&self, request: Request) -> anyhow::Result<Reply> {
        let response = self.client.request(request)?;
        ensure!(
            response.instance.id == self.instance,
            "Loomterm Daemon restarted"
        );
        match response.reply {
            Reply::Error { code, message } => bail!("RPC {code}: {message}"),
            reply => Ok(reply),
        }
    }

    fn dispatch(&self, words: &[String]) -> anyhow::Result<String> {
        let (verb, args) = words
            .split_first()
            .with_context(|| format!("no command\n{USAGE}"))?;
        let mut terminals = self.terminals()?;
        if verb == "sessions" && args.is_empty() {
            return self.listed(terminals);
        }
        let (pid, args) = args
            .split_first()
            .with_context(|| format!("{verb} of which session?\n{USAGE}"))?;
        let pid = pid
            .parse::<u32>()
            .with_context(|| format!("{pid} is no session's number"))?;
        terminals.retain(|_, status| status.pid == pid);
        ensure!(terminals.len() <= 1, "Ambiguous session {pid}");
        let terminal = terminals.into_keys().next().with_context(|| {
            format!("no live session {pid}; `loomterm ctl sessions` lists them")
        })?;
        match (verb.as_str(), args) {
            ("read", []) => self.read(&terminal, None),
            ("read", [count]) => {
                let count = count
                    .parse()
                    .with_context(|| format!("{count} is no count of lines"))?;
                self.read(&terminal, Some(count))
            }
            ("send", [text]) => {
                let mut bytes = text.as_bytes().to_vec();
                bytes.push(b'\r');
                self.input(terminal, bytes)
            }
            ("key", keys) if !keys.is_empty() => {
                let Reply::InputModes { modes, win32 } = self.call(Request::InputModes {
                    terminal: terminal.clone(),
                })?
                else {
                    bail!("Unexpected Daemon input mode response");
                };
                let mode = TermMode::from_bits_truncate(modes);
                self.input(
                    terminal,
                    encode_keys(keys, mode, win32, self.natural_text_editing)?,
                )
            }
            _ => bail!("{verb} does not take that\n{USAGE}"),
        }
    }

    fn terminals(&self) -> anyhow::Result<BTreeMap<String, TerminalStatus>> {
        let mut after = 0;
        let mut sessions = BTreeMap::new();
        loop {
            let Reply::Terminals { terminals, next } =
                self.call(Request::List { after, limit: 8 })?
            else {
                bail!("Unexpected Daemon terminal list response");
            };
            sessions.extend(terminals.into_iter().filter_map(|status| {
                matches!(status.state, TerminalState::Running)
                    .then(|| (status.terminal.clone(), status))
            }));
            let Some(next) = next else {
                return Ok(sessions);
            };
            ensure!(next > after, "Daemon terminal page did not advance");
            after = next;
        }
    }

    fn listed(&self, mut sessions: BTreeMap<String, TerminalStatus>) -> anyhow::Result<String> {
        let mut lines = String::new();
        let mut revision = None;
        let mut offset = 0;
        while !sessions.is_empty() {
            let Reply::Workspace { page } = self.call(Request::Workspace {
                offset,
                revision,
                instance: revision.map(|_| self.instance.clone()),
            })?
            else {
                bail!("Unexpected Daemon workspace response");
            };
            let Some(tab) = page.tab else { break };
            for pane in tab.layout.order() {
                if let Some(state) = page.panes.iter().find(|state| state.id == pane)
                    && let Some(id) = &state.terminal
                    && let Some(status) = sessions.remove(id)
                {
                    let active = page.selected == Some(tab.id) && tab.focused == pane;
                    append(&mut lines, &status, active, &tab.name);
                }
            }
            offset += 1;
            if offset >= page.count {
                break;
            }
            revision = Some(page.revision);
        }
        for status in sessions.into_values() {
            append(&mut lines, &status, false, &status.title);
        }
        ensure!(
            lines.len() <= LONGEST,
            "Terminal list exceeds the control reply limit"
        );
        Ok(lines)
    }

    fn read(&self, terminal: &str, lines: Option<usize>) -> anyhow::Result<String> {
        let Reply::Text { mut text } = self.call(Request::Tail {
            terminal: terminal.into(),
            lines,
        })?
        else {
            bail!("Unexpected Daemon tail response");
        };
        text.push('\n');
        Ok(text)
    }

    fn input(&self, terminal: String, bytes: Vec<u8>) -> anyhow::Result<String> {
        ensure!(
            matches!(
                self.call(Request::Input {
                    terminal,
                    bytes,
                    gui: None
                })?,
                Reply::Ok
            ),
            "Unexpected Daemon input response"
        );
        Ok(String::new())
    }
}

fn append(lines: &mut String, status: &TerminalStatus, active: bool, name: &str) {
    use std::fmt::Write as _;
    let shown = if active { "*" } else { "" };
    let name = if name.is_empty() { &status.title } else { name };
    let _ = writeln!(lines, "{}\t{shown}\t{name}\t{}", status.pid, status.cwd);
}

fn encode_keys(
    words: &[String],
    mode: TermMode,
    #[cfg_attr(not(windows), expect(unused_variables))] win32: bool,
    natural_text_editing: bool,
) -> anyhow::Result<Vec<u8>> {
    let mut bytes = Vec::new();
    let kitty = Kitty {
        disambiguate: mode.contains(TermMode::DISAMBIGUATE_ESC_CODES),
        events: mode.contains(TermMode::REPORT_EVENT_TYPES),
        alternates: mode.contains(TermMode::REPORT_ALTERNATE_KEYS),
        all: mode.contains(TermMode::REPORT_ALL_KEYS_AS_ESC),
        text: mode.contains(TermMode::REPORT_ASSOCIATED_TEXT),
    };
    let app_cursor = mode.contains(TermMode::APP_CURSOR);
    for word in words {
        let stroke = Keystroke::parse_with_os(word, crate::menus::OS)
            .map_err(|_| anyhow::anyhow!("{word} is no key"))?;
        let mods = stroke.modifiers;
        ensure!(
            mods.control || mods.alt || mods.platform || stroke.key.chars().count() != 1,
            "{word} types text: use send for text"
        );
        let mut key = Key {
            name: &stroke.key,
            text: stroke.key_char.as_deref().unwrap_or_default(),
            shift: mods.shift,
            ctrl: mods.control,
            alt: mods.alt,
            platform: mods.platform,
            action: Action::Press,
            unshifted: None,
        };
        if natural_text_editing && let Some(edit) = keys::natural(&key, mods.alt) {
            bytes.extend_from_slice(edit);
            continue;
        }
        #[cfg(windows)]
        if win32
            && kitty == Kitty::default()
            && !keys::types(&key)
            && let Some(record) = crate::term::win32::record(&stroke, Action::Press)
        {
            bytes.extend(record);
            bytes.extend(crate::term::win32::record(&stroke, Action::Release).unwrap_or_default());
            continue;
        }
        bytes.extend(
            keys::encode(&key, app_cursor, kitty)
                .with_context(|| format!("{word} names no key the terminal sends"))?,
        );
        key.action = Action::Release;
        if let Some(released) = keys::encode(&key, app_cursor, kitty).filter(|_| kitty.events) {
            bytes.extend(released);
        }
    }
    Ok(bytes)
}
