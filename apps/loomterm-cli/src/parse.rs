use super::{flag, invalid, number, option};
use loom_core::AgentFact;
use loom_protocol::{Action, ApprovalScope, Result};
use std::io::Read;

fn action_targets(words: &[&str], f: impl Fn(&str) -> Action) -> Result<Vec<Action>> {
    if words.is_empty()
        || words.len() > 128
        || words.iter().any(|t| t.is_empty() || t.starts_with('-'))
    {
        return Err(invalid());
    }
    Ok(words.iter().map(|t| f(t)).collect())
}

pub(crate) fn parse(mut args: Vec<String>, argv: Option<Vec<String>>) -> Result<Vec<Action>> {
    let verb = args.first().ok_or_else(invalid)?.clone();
    let stop = args.starts_with(&["service".to_owned(), "stop".to_owned()]);
    let background = flag(&mut args, "--background");
    let enter = flag(&mut args, "--enter");
    let terminate = !stop && flag(&mut args, "--terminate");
    let stdin = flag(&mut args, "--stdin");
    let modifiers = option(&mut args, "--modifiers")?
        .map(parse_modifiers)
        .transpose()?;
    let command_id = option(&mut args, "--command-id")?;
    if (background && verb != "new")
        || (enter && verb != "send")
        || (stdin && verb != "run")
        || (terminate
            && verb != "close"
            && !args.starts_with(&["tab".to_owned(), "close".to_owned()]))
        || (modifiers.is_some() && verb != "key")
        || (command_id.is_some() && !matches!(verb.as_str(), "read" | "wait"))
        || (argv.is_some() && !matches!(verb.as_str(), "new" | "run" | "send"))
    {
        return Err(invalid());
    }
    let state = option(&mut args, "--state")?;
    let list_options = if verb == "list" {
        let limit = option(&mut args, "--limit")?
            .map(number::<u32>)
            .transpose()?;
        let cursor = option(&mut args, "--cursor")?;
        if limit.is_some_and(|limit| !(1..=128).contains(&limit))
            || !matches!(
                state.as_deref(),
                None | Some("running" | "completed" | "exited" | "all")
            )
        {
            return Err(invalid());
        }
        Some((limit, cursor))
    } else {
        None
    };
    if state.is_some() && !matches!(verb.as_str(), "agent" | "list") {
        return Err(invalid());
    }
    let agent_action = (verb == "agent")
        .then(|| parse_agent(&mut args, state.as_deref()))
        .transpose()?;
    let access_action = (verb == "access")
        .then(|| parse_access(&mut args))
        .transpose()?;
    let words = args.iter().map(String::as_str).collect::<Vec<_>>();
    let action = match words.as_slice() {
        ["service", "status"] | ["env", "status"] => Action::Status,
        ["service", "stop", "--if-idle"] => Action::StopIfIdle,
        ["service", "stop", "--wait"] => Action::StopWait,
        ["service", "stop", "--terminate"] => Action::StopTerminate,
        ["service", "stop", "--cancel"] => Action::StopCancel,
        ["service", "stop", "--retry"] => Action::StopRetry,
        ["service", "stop", "--force"] => Action::StopForce,
        ["layout"] | ["tab" | "pane", "list"] => Action::Layout,
        ["pane", "detach", id] => Action::PaneDetach {
            expected_layout_rev: u64::MAX,
            target: (*id).into(),
        },
        ["tab", "detach", id] => Action::TabDetach {
            expected_layout_rev: u64::MAX,
            target: (*id).into(),
        },
        ["tab", "close", id] if terminate => Action::TabClose {
            expected_layout_rev: u64::MAX,
            target: (*id).into(),
        },
        ["split", id, other] | ["tab", "split", id, other] => Action::Split {
            expected_layout_rev: u64::MAX,
            target: (*id).into(),
            other: (*other).into(),
        },
        ["policy"] | ["policy", "show"] => Action::Policy,
        ["group", "list"] => Action::Groups,
        ["group", "create", name] => Action::GroupCreate {
            expected_layout_rev: u64::MAX,
            name: (*name).into(),
        },
        ["group", "assign", target] => Action::GroupAssign {
            expected_layout_rev: u64::MAX,
            target: (*target).into(),
            group: None,
        },
        ["group", "assign", target, group] => Action::GroupAssign {
            expected_layout_rev: u64::MAX,
            target: (*target).into(),
            group: Some((*group).into()),
        },
        ["group", "delete", target] => Action::GroupDelete {
            expected_layout_rev: u64::MAX,
            target: (*target).into(),
        },
        ["agent", ..] => agent_action.ok_or_else(invalid)?,
        ["access", ..] => access_action.ok_or_else(invalid)?,
        ["inspect", "--request-id", id] => Action::Receipt { id: (*id).into() },
        ["list"] => {
            let (limit, cursor) = list_options.ok_or_else(invalid)?;
            if limit.is_some() || cursor.is_some() || state.is_some() {
                Action::ListPage {
                    state,
                    limit: limit.unwrap_or(64),
                    cursor,
                }
            } else {
                Action::List
            }
        }
        ["new"] => Action::New {
            expected_layout_rev: u64::MAX,
            argv: argv.unwrap_or_default(),
            cwd: std::env::current_dir().map_err(|_| invalid())?,
            background,
        },
        ["wait", target] => match command_id {
            Some(command_id) => Action::ResultWait {
                target: (*target).into(),
                command_id,
            },
            None => Action::Wait {
                target: (*target).into(),
            },
        },
        ["inspect", targets @ ..] => {
            return action_targets(targets, |target| Action::Inspect {
                target: target.into(),
            });
        }
        ["read", targets @ ..] => {
            return action_targets(targets, |target| match command_id.clone() {
                Some(command_id) => Action::ReadResult {
                    target: target.into(),
                    command_id,
                },
                None => Action::Read {
                    target: target.into(),
                },
            });
        }
        [
            op @ ("detach" | "interrupt" | "close" | "kill"),
            targets @ ..,
        ] => {
            return action_targets(targets, |target| match *op {
                "detach" => Action::Detach {
                    target: target.into(),
                },
                "interrupt" => Action::Interrupt {
                    target: target.into(),
                },
                "close" => Action::Close {
                    target: target.into(),
                    terminate,
                },
                _ => Action::Kill {
                    target: target.into(),
                },
            });
        }
        ["key", targets @ .., key] => {
            let key = (*key).to_owned();
            return action_targets(targets, |target| Action::TerminalKey {
                target: target.into(),
                key: key.clone(),
                modifiers: modifiers.unwrap_or_default(),
            });
        }
        ["send", values @ ..] | ["run", values @ ..] => {
            let (targets, text) = match (stdin, argv) {
                (true, None) => (values, read_command()?),
                (false, Some(tail)) if tail.len() == 1 => {
                    (values, tail.into_iter().next().ok_or_else(invalid)?)
                }
                (false, None) => {
                    let (text, targets) = values.split_last().ok_or_else(invalid)?;
                    (targets, (*text).into())
                }
                _ => return Err(invalid()),
            };
            return action_targets(targets, |target| {
                if verb == "run" {
                    Action::Run {
                        target: target.into(),
                        command: text.clone(),
                    }
                } else {
                    Action::Send {
                        target: target.into(),
                        text: text.clone(),
                        enter,
                    }
                }
            });
        }
        _ => return Err(invalid()),
    };
    Ok(vec![action])
}

fn read_command() -> Result<String> {
    const LIMIT: u64 = 64 * 1024;
    let mut command = String::new();
    std::io::stdin()
        .lock()
        .take(LIMIT + 1)
        .read_to_string(&mut command)
        .map_err(|_| invalid())?;
    if command.len() > LIMIT as usize {
        return Err(invalid());
    }
    // Preserve deliberate whitespace and strip the final line terminator
    // conventional printers append. The Provider validates command bytes.
    if command.ends_with('\n') {
        command.pop();
        if command.ends_with('\r') {
            command.pop();
        }
    }
    Ok(command)
}

fn parse_modifiers(s: String) -> Result<u8> {
    s.split('+').try_fold(0, |bits, part| {
        let bit = match part {
            "shift" => 1,
            "alt" => 2,
            "ctrl" => 4,
            "super" => 8,
            _ => return Err(invalid()),
        };
        if bits & bit != 0 {
            return Err(invalid());
        }
        Ok(bits | bit)
    })
}

fn parse_agent(args: &mut Vec<String>, state: Option<&str>) -> Result<Action> {
    let sequence = option(args, "--seq")?.map(number).transpose()?;
    let reason = option(args, "--reason")?;
    let task_id = option(args, "--task-id")?;
    let session_id = option(args, "--session-id")?;
    let published_epoch = option(args, "--published-epoch")?.map(number).transpose()?;
    let words = args.iter().map(String::as_str).collect::<Vec<_>>();
    match words.as_slice() {
        ["agent", "emit", rest @ ..]
            if rest.len() <= 1 && session_id.is_none() && published_epoch.is_none() =>
        {
            let fact = match state.ok_or_else(invalid)?.to_ascii_lowercase().as_str() {
                "working" => AgentFact::Working,
                "blocked" => AgentFact::Blocked,
                "error" => AgentFact::Error,
                "done" => AgentFact::Done,
                "idle" => AgentFact::Idle,
                "unknown" => AgentFact::Unknown,
                _ => return Err(invalid()),
            };
            Ok(Action::AgentEmit {
                target: rest.first().copied().unwrap_or("@current").into(),
                fact,
                task_id,
                source_seq: sequence,
                reason: reason.ok_or_else(invalid)?,
            })
        }
        ["agent", "list" | "status", rest @ ..]
            if rest.len() <= 1
                && state.is_none()
                && reason.is_none()
                && sequence.is_none()
                && task_id.is_none()
                && session_id.is_none()
                && published_epoch.is_none() =>
        {
            Ok(Action::AgentList {
                target: rest.first().map(|x| (*x).into()),
            })
        }
        ["agent", "mark-read", target]
            if state.is_none() && reason.is_none() && sequence.is_none() && task_id.is_none() =>
        {
            Ok(Action::AgentMarkRead {
                target: (*target).into(),
                session_id: session_id.ok_or_else(invalid)?,
                published_epoch: published_epoch.ok_or_else(invalid)?,
            })
        }
        _ => Err(invalid()),
    }
}

fn parse_access(args: &mut Vec<String>) -> Result<Action> {
    let mode = option(args, "--mode")?;
    let scope = option(args, "--scope")?;
    let words = args.iter().map(String::as_str).collect::<Vec<_>>();
    Ok(match words.as_slice() {
        ["access", "status"] if mode.is_none() && scope.is_none() => Action::AccessStatus,
        ["access", "revoke", target] if mode.is_none() && scope.is_none() => Action::AccessRevoke {
            target: (*target).into(),
        },
        ["access", "handback", target] if mode.is_none() && scope.is_none() => {
            Action::AccessHandback {
                target: (*target).into(),
            }
        }
        ["access", "approve", target] if scope.is_none() => {
            let mode = mode
                .filter(|v| matches!(v.as_str(), "once" | "session"))
                .ok_or_else(invalid)?;
            Action::AccessApprove {
                target: (*target).into(),
                mode,
            }
        }
        ["access", "deny", target] if mode.is_none() && scope.is_none() => Action::AccessDeny {
            target: (*target).into(),
        },
        ["access", "claim", target] if mode.is_none() && scope.is_none() => Action::ApprovalClaim {
            target: (*target).into(),
        },
        ["access", "request", target] if mode.is_none() => {
            let scope = match scope.as_deref() {
                Some("output-snapshot") => ApprovalScope::OutputSnapshot,
                Some("command-stream") => ApprovalScope::CommandStream,
                Some("send") => ApprovalScope::Send,
                Some("run") => ApprovalScope::Run,
                Some("kill") => ApprovalScope::Kill,
                _ => return Err(invalid()),
            };
            Action::ApprovalRequest {
                target: (*target).into(),
                scope,
            }
        }
        ["access", "simulate", mode_value @ ("on" | "off")]
            if mode.is_none() && scope.is_none() =>
        {
            Action::ApprovalSimulator {
                enabled: *mode_value == "on",
            }
        }
        _ => return Err(invalid()),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn actions(words: &[&str]) -> Result<Vec<Action>> {
        parse(words.iter().map(|s| (*s).to_owned()).collect(), None)
    }

    #[test]
    fn batch_preserves_order_and_submission_is_explicit() {
        let batch = actions(&["send", "t_second", "t_first", "text"]).unwrap();
        assert_eq!(batch.len(), 2);
        for (item, expected) in batch.iter().zip(["t_second", "t_first"]) {
            assert_eq!(item.target(), Some(expected));
            assert!(matches!(item, Action::Send { enter: false, .. }));
        }
        let submitted = parse(
            vec!["send".into(), "t_first".into(), "--enter".into()],
            Some(vec!["--enter".into()]),
        )
        .unwrap();
        assert!(matches!(&submitted[0],Action::Send { enter:true, text, .. } if text=="--enter"));
        assert!(actions(&["run", "t_first", "text", "--enter"]).is_err());
        assert!(actions(&["send", "text"]).is_err());
        assert!(actions(&["list", "--limit", "129"]).is_err());
        assert!(actions(&["list", "--state", "bad"]).is_err());
    }

    #[test]
    fn context_and_grant_are_explicitly_bound() {
        let event = actions(&[
            "agent",
            "emit",
            "--state",
            "blocked",
            "--task-id",
            "build",
            "--seq",
            "8",
            "--reason",
            "approval",
        ])
        .unwrap();
        assert!(
            matches!(&event[0],Action::AgentEmit { target,fact:AgentFact::Blocked,source_seq:Some(8),task_id:Some(id), .. } if target=="@current" && id=="build")
        );
        let claim =
            actions(&["access", "request", "@focused", "--scope", "command-stream"]).unwrap();
        assert!(
            matches!(&claim[0],Action::ApprovalRequest {target,scope:ApprovalScope::CommandStream} if target=="@focused")
        );
        assert!(actions(&["access", "approve", "a_missing_mode"]).is_err());
        assert!(actions(&["agent", "mark-read", "t_1", "--session-id", "old"]).is_err());
    }
}
