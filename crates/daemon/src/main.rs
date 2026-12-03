//! User-level owner of Loomterm terminal runtimes.

use std::{env, ffi::OsString, path::PathBuf, process::ExitCode, time::Duration};

use anyhow::{Context, bail, ensure};
use loomterm_daemon::{
    Client, default_root,
    protocol::{GridSize, LaunchSpec, Reply, Request},
};

const USAGE: &str = "loomterm-daemon [--state-dir DIR] [--idle-seconds SECONDS] \
    <start|status|stop|hello|new [--cwd DIR] [--env NAME=VALUE] [-- PROGRAM ARGS...]|list|inspect ID|close ID|send ID TEXT|rpc METHOD [PARAMS_JSON]>";

fn main() -> ExitCode {
    match run() {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("loomterm-daemon: {error:#}");
            ExitCode::FAILURE
        }
    }
}

fn run() -> anyhow::Result<()> {
    let mut root = None;
    let mut idle = Duration::from_secs(60);
    let mut args = env::args_os().skip(1);
    let command = loop {
        match args.next().as_deref().and_then(|arg| arg.to_str()) {
            Some("--state-dir") => {
                root = Some(std::path::absolute(
                    args.next().context("missing state directory")?,
                )?);
            }
            Some("--idle-seconds") => {
                let seconds = argument(&mut args, "idle duration")?.parse()?;
                ensure!(
                    (1..=3600).contains(&seconds),
                    "idle duration must be between 1 and 3600 seconds"
                );
                idle = Duration::from_secs(seconds);
            }
            Some(command) => break command.to_owned(),
            None => bail!("{USAGE}"),
        }
    };
    #[cfg(windows)]
    if matches!(
        command.as_str(),
        "make-default-terminal" | "restore-default-terminal"
    ) {
        ensure!(
            root.is_none(),
            "default terminal commands require the system profile"
        );
        ensure!(args.next().is_none(), "{USAGE}");
        let app = loomterm_daemon::windows_default_terminal::Application::installed()?;
        return if command == "make-default-terminal" {
            app.make_default()
        } else {
            app.restore_if_owned()
        };
    }
    let root = root.map_or_else(default_root, Ok)?;
    if command == "serve" {
        ensure!(args.next().is_none(), "{USAGE}");
        return loomterm_daemon::serve(&root, idle);
    }
    let client = Client::new(root).context("prepare Daemon endpoint")?;
    let executable = env::current_exe()?;
    let request = match command.as_str() {
        "start" => None,
        "hello" => Some(Request::Hello),
        "status" => Some(Request::Status),
        "stop" => Some(Request::Stop),
        "list" => Some(Request::List { after: 0, limit: 4 }),
        "inspect" => Some(Request::Inspect {
            terminal: argument(&mut args, "Terminal ID")?,
        }),
        "close" => Some(Request::Close {
            terminal: argument(&mut args, "Terminal ID")?,
        }),
        "send" => Some(Request::Input {
            terminal: argument(&mut args, "Terminal ID")?,
            bytes: argument(&mut args, "input text")?.into_bytes(),
            gui: None,
        }),
        "new" => Some(Request::Create(parse_launch(&mut args)?)),
        "rpc" => {
            let method = argument(&mut args, "RPC method")?;
            let mut call = serde_json::json!({ "method": method });
            if let Some(params) = args.next() {
                call["params"] =
                    serde_json::from_str(&utf8(params)?).context("parse RPC parameters")?;
            }
            Some(serde_json::from_value(call).context("parse RPC method")?)
        }
        _ => bail!("{USAGE}"),
    };
    ensure!(args.next().is_none(), "unexpected argument; {USAGE}");
    let response = match request {
        Some(request) => {
            if matches!(request, Request::Create(_)) {
                client.start(&executable, idle)?;
            }
            client.request(request).context("contact Loomterm Daemon")?
        }
        None => client.start(&executable, idle)?,
    };
    if let Reply::Error { code, message } = &response.reply {
        bail!("RPC {code}: {message}");
    }
    println!("{}", serde_json::to_string(&response)?);
    Ok(())
}

fn parse_launch(args: &mut impl Iterator<Item = OsString>) -> anyhow::Result<LaunchSpec> {
    let mut cwd: PathBuf = env::current_dir()?;
    let mut program = Vec::new();
    let mut environment = Vec::new();
    if let Some(path) = env::var_os("PATH") {
        environment.push(("PATH".into(), utf8(path)?));
    }
    while let Some(option) = args.next() {
        match option.to_str() {
            Some("--cwd") => {
                cwd = std::path::absolute(args.next().context("missing working directory")?)?
            }
            Some("--env") => {
                let entry = argument(args, "environment assignment")?;
                let (key, value) = entry.split_once('=').context("use --env NAME=VALUE")?;
                ensure!(!key.is_empty(), "environment variable name is empty");
                environment.push((key.to_owned(), value.to_owned()));
            }
            Some("--") => {
                program = args.by_ref().map(utf8).collect::<anyhow::Result<_>>()?;
                ensure!(!program.is_empty(), "missing program after --");
                break;
            }
            _ => bail!("use `new [--cwd DIR] [--env NAME=VALUE] [-- PROGRAM ARGS...]`"),
        }
    }
    Ok(LaunchSpec {
        cwd,
        program,
        env: environment,
        shell_integration: None,
        size: GridSize::default(),
        config: None,
        palette: None,
    })
}

fn argument(args: &mut impl Iterator<Item = OsString>, name: &str) -> anyhow::Result<String> {
    utf8(args.next().with_context(|| format!("missing {name}"))?)
}

fn utf8(argument: OsString) -> anyhow::Result<String> {
    argument
        .into_string()
        .map_err(|_| anyhow::anyhow!("argument is not valid Unicode"))
}
