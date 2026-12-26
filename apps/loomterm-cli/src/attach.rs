use crossterm::{
    cursor::{Hide, Show},
    event::{self, Event, KeyCode, KeyEvent, KeyEventKind, KeyModifiers},
    execute,
    terminal::{self, EnterAlternateScreen, LeaveAlternateScreen},
};
use loom_client::ControlSession;
use loom_core::{ErrorCode, LoomError};
use loom_protocol::{Action, Response, Result};
use serde_json::Value;
use std::{
    fmt::Write as _,
    io::{self, IsTerminal, Write},
    path::Path,
    time::Duration,
};

const VIEW: &str = "cli_attach";

fn unavailable(_: io::Error) -> LoomError {
    LoomError::new(ErrorCode::ProviderUnavailable, "terminal_io")
}

fn malformed() -> LoomError {
    LoomError::new(ErrorCode::ProtocolMismatch, "attach_projection")
}

struct Screen;

impl Screen {
    fn open() -> Result<Self> {
        terminal::enable_raw_mode().map_err(unavailable)?;
        let screen = Screen;
        execute!(io::stdout(), EnterAlternateScreen, Hide).map_err(unavailable)?;
        Ok(screen)
    }
}

impl Drop for Screen {
    fn drop(&mut self) {
        let _ = execute!(io::stdout(), Show, LeaveAlternateScreen);
        let _ = terminal::disable_raw_mode();
    }
}

fn attach(session: &mut ControlSession, target: &str, mode: &str) -> Result<String> {
    let reply = session.request(Action::AttachView {
        target: target.into(),
        view_id: VIEW.into(),
        mode: mode.into(),
    })?;
    reply["terminal_id"]
        .as_str()
        .map(str::to_owned)
        .ok_or_else(malformed)
}

fn snapshot(session: &mut ControlSession, target: &str) -> Response {
    let mut reply = session.request(Action::AttachSnapshot {
        target: target.into(),
        view_id: VIEW.into(),
    })?;
    Ok(if reply.get("snapshot").is_some() {
        reply["snapshot"].take()
    } else {
        reply
    })
}

fn resize(session: &mut ControlSession, target: &str, (columns, rows): (u16, u16)) -> Result<()> {
    session.request(Action::Resize {
        target: target.into(),
        view_id: VIEW.into(),
        columns,
        rows,
    })?;
    Ok(())
}

pub(super) fn run(
    root: &Path,
    target: &str,
    read_only: bool,
    takeover: bool,
    json: bool,
) -> Result<Option<Value>> {
    let interactive = !json && io::stdin().is_terminal() && io::stdout().is_terminal();
    if !read_only {
        eprintln!(
            "Interactive control can interrupt Agent input. A takeover locks Agent writes until explicit handback. Ctrl+] detaches."
        );
    }
    let mode = if read_only {
        "read_only"
    } else if takeover {
        "takeover"
    } else {
        "request"
    };
    let mut session = ControlSession::connect(root)?;
    let target = attach(&mut session, target, mode)?;
    if !interactive {
        let frame = snapshot(&mut session, &target)?;
        session.request(Action::Unsubscribe {
            view_id: VIEW.into(),
        })?;
        return Ok(Some(frame));
    }
    let _screen = Screen::open()?;
    let mut size = terminal::size().map_err(unavailable)?;
    if !read_only {
        resize(&mut session, &target, size)?;
    }
    let mut previous = String::new();
    loop {
        let frame = match snapshot(&mut session, &target) {
            Err(e)
                if matches!(
                    e.code,
                    ErrorCode::DeliveryUnknown | ErrorCode::ProviderUnavailable
                ) =>
            {
                // Reconnect after a lost read only. Never reissue an input
                // or silently steal control from a new holder.
                let mut fresh = ControlSession::connect(root)?;
                if fresh.instance_id() != session.instance_id() {
                    return Err(LoomError::new(
                        ErrorCode::InstanceChanged,
                        "attach_instance",
                    ));
                }
                let mode = if read_only { "read_only" } else { "request" };
                if attach(&mut fresh, &target, mode)? != target {
                    return Err(malformed());
                }
                session = fresh;
                snapshot(&mut session, &target)?
            }
            reply => reply?,
        };
        let vt = paint(&frame, size)?;
        if vt != previous {
            let mut out = io::stdout().lock();
            out.write_all(vt.as_bytes())
                .and_then(|_| out.flush())
                .map_err(unavailable)?;
            previous = vt;
        }
        if !event::poll(Duration::from_millis(65)).map_err(unavailable)? {
            continue;
        }
        match event::read().map_err(unavailable)? {
            Event::Key(key) if key.kind != KeyEventKind::Release => {
                if detach_key(key) {
                    break;
                }
                if !read_only && let Some((key, modifiers)) = logical(key) {
                    session.request(Action::Key {
                        target: target.clone(),
                        view_id: VIEW.into(),
                        key,
                        modifiers,
                    })?;
                }
            }
            Event::Resize(columns, rows) => {
                size = (columns, rows);
                if !read_only {
                    resize(&mut session, &target, size)?;
                }
                previous.clear();
            }
            _ => {}
        }
    }
    session.request(Action::Unsubscribe {
        view_id: VIEW.into(),
    })?;
    Ok(None)
}

fn detach_key(key: KeyEvent) -> bool {
    (key.code == KeyCode::Char(']') && key.modifiers.contains(KeyModifiers::CONTROL))
        || key.code == KeyCode::Char('\u{1d}')
}

fn logical(key: KeyEvent) -> Option<(String, u8)> {
    let name = match key.code {
        KeyCode::Char(c) if !c.is_control() => c.to_string(),
        KeyCode::F(n) => format!("f{n}"),
        KeyCode::PageUp => "pageup".into(),
        KeyCode::PageDown => "pagedown".into(),
        KeyCode::BackTab | KeyCode::Tab => "tab".into(),
        KeyCode::Esc => "escape".into(),
        code @ (KeyCode::Enter
        | KeyCode::Backspace
        | KeyCode::Insert
        | KeyCode::Delete
        | KeyCode::Home
        | KeyCode::End
        | KeyCode::Up
        | KeyCode::Down
        | KeyCode::Right
        | KeyCode::Left) => format!("{code:?}").to_ascii_lowercase(),
        _ => return None,
    };
    let m = key.modifiers;
    let bits = u8::from(m.contains(KeyModifiers::SHIFT) || key.code == KeyCode::BackTab)
        | (u8::from(m.contains(KeyModifiers::ALT)) << 1)
        | (u8::from(m.contains(KeyModifiers::CONTROL)) << 2)
        | (u8::from(m.contains(KeyModifiers::SUPER)) << 3);
    Some((name, bits))
}

fn color(out: &mut String, field: &Value, code: u8) -> Result<()> {
    if field.is_null() {
        return Ok(());
    }
    match field.as_u64().ok_or_else(malformed)? {
        n @ 0..=255 => write!(out, "\x1b[{code};5;{n}m"),
        n @ 0x0100_0000..=0x01ff_ffff => write!(
            out,
            "\x1b[{code};2;{};{};{}m",
            (n >> 16) & 255,
            (n >> 8) & 255,
            n & 255
        ),
        _ => return Err(malformed()),
    }
    .expect("String formatting");
    Ok(())
}

fn text(out: &mut String, slice: &str) {
    // All VT control bytes are generated here. Terminal content is data,
    // including a malicious OSC/CSI-like sequence in a projected cell.
    out.extend(slice.chars().filter(|c| !c.is_control()));
}

fn paint(frame: &Value, (columns, lines): (u16, u16)) -> Result<String> {
    let mut out = String::from("\x1b[?25l\x1b[0m\x1b[2J\x1b[?7l");
    let rows = frame["rows"].as_array().ok_or_else(malformed)?;
    let mut styles = frame["styles"].as_array().into_iter().flatten().peekable();
    for (i, row) in rows.iter().take(lines.into()).enumerate() {
        let row = row.as_str().ok_or_else(malformed)?;
        write!(out, "\x1b[{};1H", i + 1).expect("String formatting");
        let mut offset = 0;
        while let Some(style) = styles.peek() {
            if style["row"].as_u64() != Some(i as u64) {
                break;
            }
            let start = usize::try_from(style["start"].as_u64().ok_or_else(malformed)?)
                .map_err(|_| malformed())?;
            let end = usize::try_from(style["end"].as_u64().ok_or_else(malformed)?)
                .map_err(|_| malformed())?;
            text(&mut out, row.get(offset..start).ok_or_else(malformed)?);
            color(&mut out, &style["fg"], 38)?;
            color(&mut out, &style["bg"], 48)?;
            if style["inverse"] == true {
                out.push_str("\x1b[7m");
            }
            text(&mut out, row.get(start..end).ok_or_else(malformed)?);
            out.push_str("\x1b[0m");
            offset = end;
            styles.next();
        }
        text(&mut out, row.get(offset..).ok_or_else(malformed)?);
    }
    out.push_str("\x1b[?7h");
    if let (Some(x), Some(y)) = (frame["cursor"][0].as_u64(), frame["cursor"][1].as_u64())
        && x < columns.into()
        && y < lines.into()
    {
        write!(out, "\x1b[{};{}H\x1b[?25h", y + 1, x + 1).expect("String formatting");
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn paint_handles_wide_text_colors_and_cursor_without_emitting_control_content() {
        let mut frame = json!({"rows":["宽字a\u{1b}]52;bad\u{7}","below"], "cursor":[2,0],
            "styles":[{"row":0,"start":0,"end":6,"fg":1,"bg":0x0100ff00}]});
        let vt = paint(&frame, (24, 1)).unwrap();
        assert!(vt.contains("宽字"));
        assert!(vt.contains("\x1b[38;5;1m\x1b[48;2;0;255;0m"));
        assert!(vt.ends_with("\x1b[1;3H\x1b[?25h"));
        assert!(!vt.contains("\x1b]52") && !vt.contains("below"));
        frame["styles"][0]["end"] = json!(1);
        assert_eq!(
            paint(&frame, (24, 1)).unwrap_err().code,
            ErrorCode::ProtocolMismatch
        );
    }

    #[test]
    fn detach_key_is_not_forwarded_as_text() {
        let control = KeyModifiers::CONTROL;
        assert!(detach_key(KeyEvent::new(KeyCode::Char(']'), control)));
        assert!(!detach_key(KeyEvent::new(
            KeyCode::Char(']'),
            KeyModifiers::NONE
        )));
        assert_eq!(
            logical(KeyEvent::new(KeyCode::Up, control)),
            Some(("up".to_owned(), 4))
        );
    }
}
