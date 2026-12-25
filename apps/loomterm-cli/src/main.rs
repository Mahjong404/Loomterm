//! Headless client. Only New can start the sibling service.
#![forbid(unsafe_code)]
use loom_client as client;

use loom_core::{ErrorCode, LoomError};
use loom_protocol::{Action, RESULT_LIMIT, RESULT_SECS, Response, Result};
use serde_json::{Value, json};
use std::{
    path::PathBuf,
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
            println!("{value}");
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
    if let Some(index) = args.iter().position(|s| s == key) {
        args.remove(index);
        true
    } else {
        false
    }
}

fn option(args: &mut Vec<String>, key: &str) -> Result<Option<String>> {
    if let Some(index) = args.iter().position(|s| s == key) {
        args.remove(index);
        if index == args.len() {
            return Err(invalid());
        }
        Ok(Some(args.remove(index)))
    } else {
        Ok(None)
    }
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

fn run(args: Result<Vec<String>>) -> Response {
    let mut args = args?;
    let argv = args
        .iter()
        .position(|s| s == "--")
        .map(|at| args.drain(at..).skip(1).collect::<Vec<_>>());
    flag(&mut args, "--json"); // R1 always emits JSON, including failures.
    let root = option(&mut args, "--data-root")?.map(PathBuf::from);
    let timeout = option(&mut args, "--timeout")?.map(duration).transpose()?;
    // "stop --wait" and "stop --terminate" are distinct operations,
    // not modifiers of the new/close commands.
    let stop =
        args.first().is_some_and(|v| v == "service") && args.get(1).is_some_and(|v| v == "stop");
    let wait = !stop && flag(&mut args, "--wait");
    let background = flag(&mut args, "--background");
    let enter = flag(&mut args, "--enter");
    let terminate = !stop && flag(&mut args, "--terminate");
    let words = args.iter().map(String::as_str).collect::<Vec<_>>();
    let new = words == ["new"];
    if (!new && (wait || background || argv.is_some()))
        || (timeout.is_some() && !(wait || words.first() == Some(&"wait")))
        || (enter && words.first() != Some(&"send"))
        || (terminate && words.first() != Some(&"close") && !words.starts_with(&["tab", "close"]))
        || (wait && background)
    {
        return Err(invalid());
    }
    let action = match words.as_slice() {
        ["version" | "--version"] => {
            return Ok(
                json!({"version":env!("CARGO_PKG_VERSION"),"protocol":loom_protocol::VERSION}),
            );
        }
        ["help" | "--help" | "schema"] => {
            return Ok(json!({
                "commands":["service status","service stop --if-idle","policy","group list","list",
                            "inspect ID","inspect --request-id UUID","new [--background | --wait [--timeout 2s]] [-- PROGRAM ARG...]",
                            "read ID","send ID TEXT [--enter]","wait ID [--timeout 100ms]","close ID [--terminate]",
                            "kill ID","service stop --wait | --cancel | --terminate | --retry | --force",
                            "layout","pane detach PANE","tab detach TAB","tab close TAB --terminate",
                            "split TAB OTHER_TAB","attach ID","detach ID","interrupt ID","env confirm-copy","env confirm-move"],
                "output":"json","options":["--json","--data-root PATH"],"timeout_unit":"seconds",
                "result_retention":retention()
            }));
        }
        ["service", "status"] => Action::Status,
        ["service", "stop", "--if-idle"] => Action::StopIfIdle,
        ["service", "stop", "--wait"] => Action::StopWait,
        ["service", "stop", "--terminate"] => Action::StopTerminate,
        ["service", "stop", "--cancel"] => Action::StopCancel,
        ["service", "stop", "--retry"] => Action::StopRetry,
        ["service", "stop", "--force"] => Action::StopForce,
        ["layout"] => Action::Layout,
        ["pane", "detach", id] => Action::PaneDetach {
            target: id.to_string(),
        },
        ["tab", "detach", id] => Action::TabDetach {
            target: id.to_string(),
        },
        ["tab", "close", id] if terminate => Action::TabClose {
            target: id.to_string(),
        },
        ["split", id, other] => Action::Split {
            target: id.to_string(),
            other: other.to_string(),
        },
        ["interrupt", id] => Action::Interrupt {
            target: id.to_string(),
        },
        ["attach", id] => Action::Attach {
            target: id.to_string(),
        },
        ["detach", id] => Action::Detach {
            target: id.to_string(),
        },
        ["policy"] | ["policy", "show"] => Action::Policy,
        ["group", "list"] => Action::Groups,
        ["env", op @ ("confirm-copy" | "confirm-move")] => {
            return client::confirm(
                &loom_platform::resolve_root(root.as_deref())?,
                *op == "confirm-copy",
            );
        }
        ["inspect", "--request-id", id] => Action::Receipt { id: id.to_string() },
        ["list"] => Action::List,
        ["new"] => Action::New {
            argv: argv.unwrap_or_default(),
            cwd: std::env::current_dir().map_err(|_| invalid())?,
            background,
        },
        ["read", t] => Action::Read {
            target: t.to_string(),
        },
        ["inspect", t] => Action::Inspect {
            target: t.to_string(),
        },
        ["send", t, text] => Action::Send {
            target: t.to_string(),
            text: text.to_string(),
            enter,
        },
        ["wait", t] => Action::Wait {
            target: t.to_string(),
        },
        [op @ ("kill" | "close"), t] => Action::Close {
            target: t.to_string(),
            terminate: terminate || *op == "kill",
        },
        _ => return Err(invalid()),
    };
    let root = loom_platform::resolve_root(root.as_deref())?;
    let should_wait = wait || matches!(action, Action::Wait { .. });
    let mut reply = client::call(&root, action)?;
    if !should_wait || reply.get("storage_err").is_some() {
        return Ok(reply);
    }
    let start = Instant::now();
    let target = reply["terminal_id"]
        .as_str()
        .ok_or_else(invalid)?
        .to_owned();
    let original = reply["request_id"].as_str().map(str::to_owned);
    while reply["running"] == true {
        if timeout.is_some_and(|limit| start.elapsed() >= limit) {
            // The error stays a four-field LoomError. Retention is separate CLI metadata.
            let mut e = LoomError::new(ErrorCode::WaitTimeout, "instance_memory_result");
            e.target = Some(target);
            e.request_id = original;
            eprintln!("{}", json!({"result_retention":retention()}));
            return Err(e);
        }
        let pause = Duration::from_millis(50);
        std::thread::sleep(timeout.map_or(pause, |d| pause.min(d.saturating_sub(start.elapsed()))));
        reply = client::call(
            &root,
            Action::Wait {
                target: target.clone(),
            },
        )
        .map_err(|mut e| {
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
