use super::*;
use crate::term::keys::{self, Action, Key, Kitty};
use crate::term::pty::{CommitCheck, PendingInput};
use alacritty_terminal::term::TermMode;

const INPUT_LIMIT: usize = 64 * 1024;

fn key_bytes(name: &str, modifiers: u8, mode: TermMode) -> io::Result<Vec<u8>> {
    if name.is_empty()
        || name.len() > 32
        || modifiers & !15 != 0
        || name.chars().any(char::is_control)
    {
        return Err(invalid("invalid logical key"));
    }
    let normalized;
    let name = if name.chars().count() == 1 {
        name
    } else {
        normalized = name.to_ascii_lowercase();
        match normalized.as_str() {
            "arrowleft" => "left",
            "arrowright" => "right",
            "arrowup" => "up",
            "arrowdown" => "down",
            "return" => "enter",
            "esc" => "escape",
            other => other,
        }
    };
    let shift = modifiers & 1 != 0;
    let text = match name {
        "space" => " ".to_owned(),
        other if other.chars().count() == 1 => {
            if shift {
                other.to_ascii_uppercase()
            } else {
                other.to_owned()
            }
        }
        _ => String::new(),
    };
    let key = Key {
        name,
        text: &text,
        shift,
        ctrl: modifiers & 4 != 0,
        alt: modifiers & 2 != 0,
        platform: modifiers & 8 != 0,
        action: Action::Press,
        unshifted: None,
    };
    let kitty = Kitty {
        disambiguate: mode.contains(TermMode::DISAMBIGUATE_ESC_CODES),
        events: mode.contains(TermMode::REPORT_EVENT_TYPES),
        alternates: mode.contains(TermMode::REPORT_ALTERNATE_KEYS),
        all: mode.contains(TermMode::REPORT_ALL_KEYS_AS_ESC),
        text: mode.contains(TermMode::REPORT_ASSOCIATED_TEXT),
    };
    keys::encode(&key, mode.contains(TermMode::APP_CURSOR), kitty)
        .or_else(|| keys::types(&key).then(|| text.as_bytes().to_vec()))
        .ok_or_else(|| invalid("unsupported logical key"))
}

impl Pty {
    /// Non-visual CLI input still uses the authority's current keyboard mode.
    pub fn submit_key(
        &self,
        key: &str,
        modifiers: u8,
        check: CommitCheck,
    ) -> io::Result<PendingInput> {
        let term = self.term.lock();
        self.submit_input(key_bytes(key, modifiers, *term.mode())?, check)
    }
}

impl Views {
    /// Accepts a key press, with Shift=1, Alt=2, Ctrl=4 and Super=8.
    pub fn key(&self, pty: &Pty, id: &str, key: &str, modifiers: u8) -> io::Result<()> {
        self.submit_key(pty, id, key, modifiers, Arc::new(|| Ok(())))
            .map(drop)
    }

    pub fn paste(&self, pty: &Pty, id: &str, text: &str, revision: u64) -> io::Result<()> {
        self.submit_paste(pty, id, text, revision, Arc::new(|| Ok(())))
            .map(drop)
    }

    pub fn submit_key(
        &self,
        pty: &Pty,
        id: &str,
        key: &str,
        modifiers: u8,
        check: CommitCheck,
    ) -> io::Result<PendingInput> {
        self.submit(pty, id, None, check, |mode| key_bytes(key, modifiers, mode))
    }

    pub fn submit_paste(
        &self,
        pty: &Pty,
        id: &str,
        text: &str,
        revision: u64,
        check: CommitCheck,
    ) -> io::Result<PendingInput> {
        if text.is_empty() || text.len() > INPUT_LIMIT {
            return Err(invalid("invalid paste length"));
        }
        self.submit(pty, id, Some(revision), check, |mode| {
            let bytes = keys::paste(text, mode.contains(TermMode::BRACKETED_PASTE));
            if bytes.len() > INPUT_LIMIT {
                return Err(invalid("encoded paste exceeds input budget"));
            }
            Ok(bytes)
        })
    }

    // Sample mode and enqueue atomically with respect to the PTY parser.
    // Successful admission does not imply a completed write or a read receipt.
    fn submit(
        &self,
        pty: &Pty,
        id: &str,
        revision: Option<u64>,
        check: CommitCheck,
        encode: impl FnOnce(TermMode) -> io::Result<Vec<u8>>,
    ) -> io::Result<PendingInput> {
        self.check(pty)?;
        let term = pty.term.lock();
        {
            let graphics = pty.graphics();
            let view = graphics.observers.lookup(id)?;
            if revision.is_some() && revision != view.revision {
                return Err(invalid("stale paste revision"));
            }
        }
        let bytes = encode(*term.mode())?;
        pty.submit_input(bytes, check)
    }
}
