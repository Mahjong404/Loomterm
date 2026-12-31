use super::*;
use crate::term::keys::{self, Action, Key, Kitty};
use crate::term::pty::{CommitCheck, PendingInput};
use alacritty_terminal::term::TermMode;

const INPUT_LIMIT: usize = 64 * 1024;

#[cfg(windows)]
fn win32_key_records(name: &str, modifiers: u8) -> Option<&'static [u8]> {
    // ConPTY drops modifyOtherKeys for Shift+Enter and decodes LF as Ctrl+Enter.
    // A logical press supplies both records (Vk;Sc;Uc;Kd;Cs;Rc) in one write.
    match (name, modifiers) {
        // Keep a standalone Escape distinct from the prefix of a VT sequence.
        ("escape", 0) => Some(b"\x1b[27;1;27;1;0;1_\x1b[27;1;27;0;0;1_"),
        ("enter", 1) => Some(b"\x1b[13;28;13;1;16;1_\x1b[13;28;13;0;16;1_"),
        ("j" | "J", 4) => Some(b"\x1b[74;36;10;1;8;1_\x1b[74;36;10;0;8;1_"),
        _ => None,
    }
}

fn key_bytes(_pty: &Pty, name: &str, modifiers: u8, mode: TermMode) -> io::Result<Vec<u8>> {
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
    #[cfg(windows)]
    if let Some(records) = win32_key_records(name, modifiers)
        && _pty.with_metadata(|m| m.win32_input)
    {
        return Ok(records.to_vec());
    }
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
        self.submit_input(key_bytes(self, key, modifiers, *term.mode())?, check)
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
        self.submit(pty, id, None, check, |mode| {
            key_bytes(pty, key, modifiers, mode)
        })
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

impl Views {
    /// Drop obsolete viewports and never reinterpret a mouse wheel as shell input.
    pub fn submit_mouse(
        &self,
        pty: &Pty,
        id: &str,
        event: loom_api::MouseInput,
        check: CommitCheck,
    ) -> io::Result<Option<PendingInput>> {
        self.check(pty)?;
        let term = pty.term.lock();
        if usize::from(event.column) >= term.columns()
            || usize::from(event.row) >= term.screen_lines()
        {
            return Ok(None);
        }
        let (mouse, epoch, expected) = pty.with_metadata(|m| {
            (
                m.mouse,
                m.mouse_epoch.clone(),
                m.mouse_epoch.load(Ordering::Acquire),
            )
        });
        {
            let graphics = pty.graphics();
            let view = graphics.observers.lookup(id)?;
            let wheel = matches!(event.gesture, loom_api::MouseGesture::Wheel { .. });
            if view.mouse_epoch != expected
                || (view.revision != Some(event.revision)
                    && !(wheel
                        && event.revision != 0
                        && view.wheel_revisions.contains(&event.revision)))
            {
                return Ok(None);
            }
        }
        let Some(bytes) = mouse_bytes(event, mouse, *term.mode(), term.screen_lines()) else {
            return Ok(None);
        };
        // A queued write can outlive the mode. CommitCheck cannot lock the parser.
        let guarded = Arc::new(move || {
            if epoch.load(Ordering::Acquire) != expected {
                return Err(crate::term::pty::CommitDenial::ControlRevoked);
            }
            check()
        });
        pty.submit_input(bytes, guarded).map(Some)
    }
}

fn mouse_bytes(
    event: loom_api::MouseInput,
    mouse: crate::term::mouse::MouseMode,
    mode: TermMode,
    rows: usize,
) -> Option<Vec<u8>> {
    use crate::term::mouse::{self, Button, Gesture, Report, Tracking};
    use loom_api::{MouseButton as B, MouseGesture::*};
    let button = |b| match b {
        B::Left => Button::Left,
        B::Middle => Button::Middle,
        B::Right => Button::Right,
    };
    if event.modifiers & !14 != 0 {
        return None;
    }
    let (button, gesture, count) = match event.gesture {
        Press(b) => (Some(button(b)), Gesture::Press, 1),
        Release(b) => (Some(button(b)), Gesture::Release, 1),
        Motion(b) => (b.map(button), Gesture::Motion, 1),
        Wheel { steps, alternate } => {
            let count = usize::from(steps.unsigned_abs());
            if count == 0 || count > rows.min(1024) {
                return None;
            }
            if alternate {
                if mouse.tracking != Tracking::Off
                    || !mode.contains(TermMode::ALT_SCREEN | TermMode::ALTERNATE_SCROLL)
                {
                    return None;
                }
                let prefix = if mode.contains(TermMode::APP_CURSOR) {
                    b'O'
                } else {
                    b'['
                };
                return Some([0x1b, prefix, if steps > 0 { b'A' } else { b'B' }].repeat(count));
            }
            (
                Some(if steps > 0 {
                    Button::WheelUp
                } else {
                    Button::WheelDown
                }),
                Gesture::Press,
                count,
            )
        }
    };
    let report = Report {
        button,
        gesture,
        cell: (event.column.into(), event.row.into()),
        shift: false,
        alt: event.modifiers & 2 != 0,
        ctrl: event.modifiers & 4 != 0,
    };
    let bytes = mouse::encode(&report, mouse)?;
    Some(if count == 1 {
        bytes
    } else {
        bytes.repeat(count)
    })
}

#[test]
fn mouse_reports_are_atomic_and_route_specific() {
    use crate::term::mouse::{Format, MouseMode, Tracking};
    use loom_api::{MouseButton, MouseGesture::*, MouseInput};
    let mouse = MouseMode {
        tracking: Tracking::Normal,
        format: Format::Sgr,
    };
    let alt = TermMode::ALT_SCREEN | TermMode::ALTERNATE_SCROLL;
    let wheel = |steps| Wheel {
        steps,
        alternate: false,
    };
    let e = MouseInput {
        column: 2,
        row: 3,
        revision: 1,
        modifiers: 0,
        gesture: wheel(1),
    };
    let encode = |event, m| mouse_bytes(event, m, alt, 24);
    assert_eq!(encode(e, mouse).unwrap(), b"\x1b[<64;3;4M");
    assert_eq!(
        encode(
            MouseInput {
                gesture: wheel(-2),
                ..e
            },
            mouse
        )
        .unwrap(),
        b"\x1b[<65;3;4M\x1b[<65;3;4M"
    );
    assert_eq!(
        encode(MouseInput { modifiers: 6, ..e }, mouse).unwrap(),
        b"\x1b[<88;3;4M"
    );
    for gesture in [wheel(1), Release(MouseButton::Left)] {
        assert!(
            encode(
                MouseInput { gesture, ..e },
                MouseMode {
                    tracking: Tracking::X10,
                    ..mouse
                }
            )
            .is_none()
        );
        assert!(encode(MouseInput { gesture, ..e }, MouseMode::default()).is_none());
    }
    assert!(
        encode(
            MouseInput { column: 223, ..e },
            MouseMode {
                format: Format::X10,
                ..mouse
            }
        )
        .is_none()
    );
    assert!(
        encode(
            MouseInput {
                gesture: wheel(10000),
                ..e
            },
            mouse
        )
        .is_none()
    );
    assert!(encode(MouseInput { modifiers: 1, ..e }, mouse).is_none());
}
