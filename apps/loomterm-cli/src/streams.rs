use crate::{ErrorCode, LoomError, client};
use loom_protocol::{Action, Response, Result};
use serde_json::Value;
use std::{
    io::{self, Write},
    path::Path,
    time::{Duration, Instant},
};

pub(super) fn wait_approval(
    root: &Path,
    mut result: Response,
    timeout: Option<Duration>,
) -> Response {
    let start = Instant::now();
    let limit = timeout.unwrap_or(Duration::from_secs(30));
    loop {
        let error = match result {
            Err(e)
                if e.code == ErrorCode::AccessDenied
                    && matches!(e.detail.as_str(), "approval_required" | "approval_pending") =>
            {
                e
            }
            other => return other,
        };
        let Some(id) = error.request_id else {
            return Err(LoomError::new(ErrorCode::ProtocolMismatch, "approval_id"));
        };
        if start.elapsed() >= limit {
            let mut timeout = LoomError::new(ErrorCode::WaitTimeout, "approval_pending");
            timeout.request_id = Some(id);
            return Err(timeout);
        }
        let delay = Duration::from_millis(100).min(limit.saturating_sub(start.elapsed()));
        std::thread::sleep(delay);
        // Never repeat a business request. Claim is restricted to the
        // approved scope and is the only action sent while waiting.
        result = client::call(root, Action::ApprovalClaim { target: id });
    }
}

pub(super) fn watch(
    root: &Path,
    mut target: Option<String>,
    mut cursor: Option<String>,
    timeout: Option<Duration>,
    wait: bool,
) -> Result<()> {
    let start = Instant::now();
    let mut out = io::stdout().lock();
    let mut initial = true;
    loop {
        let remaining = timeout.map(|d| d.saturating_sub(start.elapsed()));
        if !initial && remaining.is_some_and(|d| d.is_zero()) {
            return Ok(());
        }
        let budget = Duration::from_secs(4);
        let timeout_ms = remaining.unwrap_or(budget).min(budget).as_millis() as u64;
        let response = client::call(
            root,
            Action::Watch {
                target: target.clone(),
                cursor: cursor.clone(),
                timeout_ms,
            },
        );
        let reply = if wait && initial {
            wait_approval(root, response, remaining)?
        } else {
            response?
        };
        initial = false;
        if let Some(id) = reply["stream"].as_str() {
            target = Some(id.into());
            continue;
        }
        if reply["trust_id"].is_string() {
            // A session grant is a new authorization decision, not an
            // instruction to replay an earlier request on a moving target.
            write_line(&mut out, &reply)?;
            return Ok(());
        }
        let (next, events) = page(&reply)?;
        cursor = Some(next.to_owned());
        for item in events {
            if target.as_deref().is_some_and(|id| id.starts_with('@'))
                && let Some(id) = item["terminal_id"].as_str()
            {
                // A renewed long poll must stay on the resolved terminal
                // even if the focused pane changes between two requests.
                target = Some(id.to_owned());
            }
            if !write_line(&mut out, item)? {
                return Ok(());
            }
        }
        if reply["closed"] == true {
            return Ok(());
        }
    }
}

fn page(reply: &Value) -> Result<(&str, &[Value])> {
    let invalid = || LoomError::new(ErrorCode::ProtocolMismatch, "watch_page");
    let cursor = reply["cursor"]
        .as_str()
        .filter(|s| !s.is_empty())
        .ok_or_else(invalid)?;
    let events = reply["events"].as_array().ok_or_else(invalid)?;
    Ok((cursor, events))
}

fn write_line(out: &mut impl Write, value: &Value) -> Result<bool> {
    match writeln!(out, "{value}").and_then(|_| out.flush()) {
        Ok(()) => Ok(true),
        Err(e) if e.kind() == io::ErrorKind::BrokenPipe => Ok(false),
        Err(_) => Err(LoomError::new(ErrorCode::DeliveryUnknown, "watch_output")),
    }
}

#[test]
fn each_watch_event_is_a_json_line() {
    use serde_json::json;
    let reply = json!({"cursor":"s:2","events":[{"cursor":"s:1","text":"a\nb"},{"cursor":"s:2"}]});
    let (cursor, events) = page(&reply).unwrap();
    assert_eq!(cursor, "s:2");
    let mut bytes = Vec::new();
    for item in events {
        assert!(write_line(&mut bytes, item).unwrap());
    }
    assert_eq!(bytes.iter().filter(|c| **c == b'\n').count(), 2);
    assert_eq!(
        page(&json!({"events":[]})).unwrap_err().code,
        ErrorCode::ProtocolMismatch
    );
}
