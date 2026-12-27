//! Headless client. Only new can start the sibling service.
#![forbid(unsafe_code)]
mod parse;
use parse::parse;
mod attach;
mod discovery;
mod streams;

use loom_client as client;
use loom_core::{ErrorCode, LoomError};
use loom_protocol::{Action, RESULT_LIMIT, RESULT_SECS, Response, Result};
use serde_json::{Value, json};
use std::{
    io::IsTerminal,
    path::{Path, PathBuf},
    process::ExitCode,
    time::{Duration, Instant},
};

fn main() -> ExitCode {
    match run(std::env::args_os()
        .skip(1)
        .map(|s| s.into_string().map_err(|_| invalid()))
        .collect())
    {
        Ok(value) => {
            if let Some(value) = value {
                let failed = value["items"]
                    .as_array()
                    .is_some_and(|items| items.iter().any(|item| item.get("error").is_some()));
                println!("{value}");
                if failed {
                    return ExitCode::FAILURE;
                }
            }
            ExitCode::SUCCESS
        }
        Err(error) => {
            println!(
                "{}",
                serde_json::to_string(&error).expect("serializable machine error")
            );
            ExitCode::FAILURE
        }
    }
}

fn invalid() -> LoomError {
    LoomError::new(ErrorCode::Conflict, "invalid_arguments")
}

fn flag(args: &mut Vec<String>, key: &str) -> bool {
    args.iter().position(|s| s == key).is_some_and(|at| {
        args.remove(at);
        true
    })
}

fn option(args: &mut Vec<String>, key: &str) -> Result<Option<String>> {
    let Some(index) = args.iter().position(|s| s == key) else {
        return Ok(None);
    };
    args.remove(index);
    if index == args.len() {
        return Err(invalid());
    }
    Ok(Some(args.remove(index)))
}

fn duration(v: String) -> Result<Duration> {
    let (n, scale) = if let Some(ms) = v.strip_suffix("ms") {
        (ms, 1)
    } else {
        (v.strip_suffix('s').unwrap_or(&v), 1000)
    };
    let ms = n
        .parse::<u64>()
        .ok()
        .and_then(|n| n.checked_mul(scale))
        .ok_or_else(invalid)?;
    Ok(Duration::from_millis(ms))
}

fn retention() -> Value {
    json!({"scope":"current_instance_memory","max_completed":RESULT_LIMIT,"ttl_seconds":RESULT_SECS,
           "default_idle_exit_seconds":60,"expires_on_service_exit":true})
}

fn root(path: Option<&Path>, environment: Option<String>) -> Result<PathBuf> {
    let root = loom_platform::resolve_root(path)?;
    if let Some(env) = environment {
        let matches = loom_platform::probe(&root)?.is_some_and(|p| p.identity.env_id == env);
        if !matches {
            let mut e = LoomError::new(ErrorCode::NotFound, "environment_identity");
            e.target = Some(env);
            return Err(e);
        }
    }
    Ok(root)
}

fn number<T: std::str::FromStr>(s: String) -> Result<T> {
    s.parse().map_err(|_| invalid())
}

fn request(root: &Path, action: Action, id: Option<&str>) -> Response {
    match id {
        Some(id) => client::call_with_request_id(root, action, id),
        None => client::call(root, action),
    }
}

fn run(args: Result<Vec<String>>) -> Result<Option<Value>> {
    let mut args = args?;
    #[cfg(windows)]
    if args == ["--loom-health"] {
        discovery::schema()?;
        return Ok(None);
    }
    #[cfg(windows)]
    loom_platform::install::admit()
        .map_err(|_| LoomError::new(ErrorCode::Busy, "installation_unavailable"))?;
    let argv = args
        .iter()
        .position(|s| s == "--")
        .map(|at| args.drain(at..).skip(1).collect::<Vec<_>>());
    let json = flag(&mut args, "--json");
    if option(&mut args, "--schema-version")?.is_some_and(|v| v != discovery::VERSION) {
        return Err(LoomError::new(
            ErrorCode::ProtocolMismatch,
            "schema_version",
        ));
    }
    let path = option(&mut args, "--data-root")?.map(PathBuf::from);
    let env = option(&mut args, "--env")?;
    if args.first().is_some_and(|v| v == "terminal") {
        args.remove(0);
    }
    // inspect --request-id is a read-only lookup. On other commands this
    // option sets the outgoing business ID, and each batch item needs its own.
    let id = if args.first().is_some_and(|v| v == "inspect") {
        None
    } else {
        option(&mut args, "--request-id")?
    };
    let timeout = option(&mut args, "--timeout")?.map(duration).transpose()?;
    let wait_approval = flag(&mut args, "--wait-approval");

    let words = args.iter().map(String::as_str).collect::<Vec<_>>();
    if argv.is_none() && id.is_none() && timeout.is_none() && !wait_approval {
        let local = match words.as_slice() {
            ["version" | "--version"] => Some(Ok(
                json!({"version":env!("CARGO_PKG_VERSION"),"protocol":loom_protocol::VERSION}),
            )),
            [] | ["help" | "--help" | "schema"] => Some(discovery::schema()),
            ["skill"] => Some(discovery::skill(None)),
            ["skill", topic] => Some(discovery::skill(Some(topic))),
            _ => None,
        };
        if let Some(local) = local {
            return local.map(Some);
        }
    }

    let root = root(path.as_deref(), env)?;
    if words.starts_with(&["watch"]) {
        if argv.is_some() || id.is_some() {
            return Err(invalid());
        }
        let cursor = option(&mut args, "--cursor")?;
        let target = match args.as_slice() {
            [_] => None,
            [_, target] => Some(target.clone()),
            _ => return Err(invalid()),
        };
        streams::watch(&root, target, cursor, timeout, wait_approval)?;
        return Ok(None);
    }
    if words.starts_with(&["attach"]) {
        if argv.is_some() || id.is_some() || timeout.is_some() || wait_approval {
            return Err(invalid());
        }
        let read_only = flag(&mut args, "--read-only");
        let takeover = flag(&mut args, "--takeover");
        let [_, target] = args.as_slice() else {
            return Err(invalid());
        };
        if read_only && takeover {
            return Err(invalid());
        }
        if read_only
            || takeover
            || (!json && std::io::stdin().is_terminal() && std::io::stdout().is_terminal())
        {
            return attach::run(&root, target, read_only, takeover, json);
        }
        // Keep the headless, connectionless attach/mount operation callable.
        return request(
            &root,
            Action::Attach {
                target: target.clone(),
            },
            None,
        )
        .map(Some);
    }
    if let ["env", op @ ("confirm-copy" | "confirm-move")] = words.as_slice() {
        if argv.is_some() || id.is_some() || timeout.is_some() || wait_approval {
            return Err(invalid());
        }
        return client::confirm(&root, *op == "confirm-copy").map(Some);
    }

    let get_wait = words.starts_with(&["new"]) && flag(&mut args, "--wait");
    if get_wait && args.iter().any(|a| a == "--background") {
        return Err(invalid());
    }
    let actions = parse(args, argv)?;
    if (actions.len() != 1 && id.is_some())
        || (wait_approval
            && (actions.len() != 1
                || !matches!(
                    actions[0],
                    Action::Read { .. }
                        | Action::ApprovalRequest { .. }
                        | Action::ApprovalClaim { .. }
                )))
        || (timeout.is_some()
            && !(get_wait
                || wait_approval
                || matches!(
                    actions.as_slice(),
                    [Action::Wait { .. } | Action::ResultWait { .. }]
                )))
    {
        return Err(invalid());
    }
    if actions.len() != 1 {
        let items: Vec<_> = actions
            .into_iter()
            .map(|action| {
                let target = action.target().map(str::to_owned);
                match request(&root, action, None) {
                    Ok(result) => json!({"target": target,"result":result}),
                    Err(error) => json!({"target":target,"error":error}),
                }
            })
            .collect();
        return Ok(Some(json!({"items":items})));
    }
    let action = actions.into_iter().next().ok_or_else(invalid)?;
    let should_wait = get_wait || matches!(action, Action::Wait { .. } | Action::ResultWait { .. });
    let command_id = match &action {
        Action::ResultWait { command_id, .. } => Some(command_id.clone()),
        _ => None,
    };
    let result = request(&root, action, id.as_deref());
    let reply = if wait_approval {
        streams::wait_approval(&root, result, timeout)?
    } else {
        result?
    };
    if !should_wait || reply.get("storage_err").is_some() {
        return Ok(Some(reply));
    }
    wait(&root, reply, command_id, timeout).map(Some)
}

fn wait(
    root: &Path,
    mut reply: Value,
    command_id: Option<String>,
    timeout: Option<Duration>,
) -> Response {
    let start = Instant::now();
    let target = reply["terminal_id"]
        .as_str()
        .ok_or_else(invalid)?
        .to_owned();
    let original = reply["request_id"].as_str().map(str::to_owned);
    while reply["running"] == true {
        if timeout.is_some_and(|limit| start.elapsed() >= limit) {
            let mut e = LoomError::new(ErrorCode::WaitTimeout, "instance_memory_result");
            e.target = Some(target);
            e.request_id = original;
            eprintln!("{}", json!({"result_retention":retention()}));
            return Err(e);
        }
        let pause = Duration::from_millis(50);
        std::thread::sleep(timeout.map_or(pause, |d| pause.min(d.saturating_sub(start.elapsed()))));
        let action = match command_id.clone() {
            Some(command_id) => Action::ResultWait {
                target: target.clone(),
                command_id,
            },
            None => Action::Wait {
                target: target.clone(),
            },
        };
        reply = client::call(root, action).map_err(|mut e| {
            e.target = Some(target.clone());
            e.request_id = original.clone();
            e
        })?;
    }
    if let Some(request_id) = original {
        reply["request_id"] = json!(request_id);
    }
    Ok(reply)
}
