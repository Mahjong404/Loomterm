use crate::{invalid, retention};
use loom_protocol::Response;
use serde_json::json;
pub(crate) const VERSION: &str = "1";

const TERMINAL: &[&str] = &[
    "new [--background | --wait [--timeout DURATION]] [-- PROGRAM ARG...]",
    "list [--state STATE] [--limit COUNT] [--cursor CURSOR]",
    "inspect TARGET... | inspect --request-id ID",
    "read TARGET... [--command-id ID] | read TARGET --wait-approval [--timeout DURATION]",
    "send TARGET... TEXT [--enter]",
    "key TARGET... KEY [--modifiers MODIFIERS]",
    "run TARGET... COMMAND | run TARGET... --stdin",
    "attach TARGET [--read-only | --takeover]",
    "detach TARGET...",
    "interrupt TARGET...",
    "close TARGET... [--terminate]",
    "kill TARGET...",
];
const COMMON: &[&str] = &[
    "wait TARGET [--command-id ID] [--timeout DURATION]",
    "watch [TARGET] [--cursor CURSOR] [--timeout DURATION] [--wait-approval]",
];
const WORKSPACE: &[&str] = &[
    "tab list | tab detach ID | tab close ID --terminate | tab split ID OTHER_TAB",
    "pane list | pane detach ID",
    "group list | group create NAME | group assign TAB [GROUP] | group delete GROUP",
    "env status | env confirm-copy | env confirm-move",
    "service status | service stop --if-idle | --wait | --cancel | --terminate | --retry | --force",
    "policy show",
];
const AGENT: &[&str] = &[
    "agent emit [TARGET] --state FACT --reason TEXT [--task-id ID] [--seq NUMBER]",
    "agent list [TARGET] | agent status [TARGET]",
    "agent mark-read TARGET --session-id ID --published-epoch NUMBER",
];
const ACCESS: &[&str] = &[
    "access status | access revoke ID | access handback TARGET",
    "access request TARGET --scope output-snapshot|command-stream|send|run|kill [--wait-approval]",
    "access claim ID | access approve ID --mode once|session | access deny ID",
    "access simulate on|off",
];
const OFFLINE: &[&str] = &["help", "version", "schema", "skill [TOPIC]"];
const TOPICS: &[&str] = &["terminal", "agent", "workspace", "remote", "access"];
const ERRORS: &[&str] = &[
    "NotFound",
    "Ambiguous",
    "InstanceChanged",
    "AccessDenied",
    "ControlRevoked",
    "Conflict",
    "ProviderUnavailable",
    "ProviderStopping",
    "StartUnknown",
    "Busy",
    "WaitTimeout",
    "DeliveryUnknown",
    "CursorExpired",
    "ResultExpired",
    "StorageFault",
    "PolicyReloadFailed",
    "ProtocolMismatch",
];

pub(crate) fn schema() -> Response {
    Ok(json!({
        "version":env!("CARGO_PKG_VERSION"),
        "schema_version":VERSION,
        "protocol":loom_protocol::VERSION,
        "command_layers": {
            "terminal":TERMINAL,"common":COMMON,"resources": {
                "workspace":WORKSPACE,"agent":AGENT,"access":ACCESS
            },"offline":OFFLINE
        },
        "commands": TERMINAL.iter().chain(COMMON).chain(WORKSPACE).chain(AGENT).chain(ACCESS).chain(OFFLINE).copied().collect::<Vec<_>>(),
        "output":"json",
        "options":["--json","--data-root PATH","--env ID","--request-id ID","--schema-version VERSION"],
        "list":{"state":["running","exited","completed","all"],"max_limit":128},
        "modifiers":"shift+alt+ctrl+super",
        "batch":"Each item has target and result or error. Any failed item results in a nonzero exit status.",
        "attach":"Interactive VT supports text, basic colors, cursor, wide characters and size. Ctrl+] detaches. No graphics, mouse or advanced keyboard protocols. --json returns a single response.",
        "timeout_unit":"seconds unless suffixed with ms",
        "targets":["stable ID","@current","@focused","@parent","@children"],
        "error":{"fields":["code","target","request_id","detail"],"codes":ERRORS,"contains_recovery_advice":false},
        "result_retention":retention(),
    }))
}

pub(crate) fn skill(topic: Option<&str>) -> Response {
    let result = match topic {
        None => json!({"topics":TOPICS,"schema":"loomterm schema"}),
        Some("terminal") => json!({
            "commands":TERMINAL,"common":COMMON,"result_retention":retention(),
            "notes":[
                "send inserts text; --enter submits it. run requires verified shell integration, idle state and control.",
                "attach supports text, basic foreground/background colors, cursor, wide characters and size. Ctrl+] detaches. Mouse, images and extended keyboard protocols are outside this interface.",
                "attach --read-only keeps input ownership unchanged; --takeover locks Agent input until explicit handback.",
                "DeliveryUnknown leaves delivery unverified. inspect --request-id is a read-only receipt query. watch emits JSONL; a cursor is specific to the current Provider instance."
            ]
        }),
        Some("agent") => json!({
            "commands":AGENT,"facts":["Working","Blocked","Error","Done","Idle","Unknown"],
            "notes":["Use monotonic --seq values and a stable --task-id through one task. L1 CLI reports require Workspace API. L2 uses the terminal's OSC 7502 channel.","Read acknowledgements include the published terminal, session and epoch. Queries have no read side effects."]
        }),
        Some("workspace") => {
            json!({"commands":WORKSPACE,"notes":["Explicit environment selection is verified before making a request. Batch operations report each target separately. Only new can start an offline Provider."]})
        }
        Some("remote") => {
            json!({"remote_hosts_supported":false,"notes":["R3 uses an active local Provider. Local and Service share the same CLI command grammar. Terminal work and receipts are scoped to a Provider instance."]})
        }
        Some("access") => json!({
            "commands":ACCESS,"error_fields":["code","target","request_id","detail"],
            "notes":["Only Owner can manage access. A session grant never includes the Control Plane.","One-time approvals allow a frozen snapshot or a single command stream. An approval never automatically replays an earlier write.","Detaching releases the holder; only handback clears the human override lock."]
        }),
        _ => return Err(invalid()),
    };
    Ok(match topic {
        Some(topic) => json!({"topic":topic,"skill":result}),
        None => result,
    })
}
