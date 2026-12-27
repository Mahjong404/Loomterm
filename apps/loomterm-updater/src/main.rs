//! Run the replacement from a sibling of the installation. The invoking
//! process must release its own image before the executor can take over.
#![forbid(unsafe_code)]
use loom_core::{ErrorCode, LoomError};
use loom_updater::{Download, Result};
use serde_json::{Value, json};
use std::path::Path;

#[cfg(windows)]
mod executor;

fn invalid() -> LoomError {
    LoomError::new(ErrorCode::Conflict, "invalid_arguments")
}

fn run() -> Result<Option<Value>> {
    let args = std::env::args_os().skip(1).collect::<Vec<_>>();
    match args.as_slice() {
        [command] if command == "--loom-health" => Ok(None),
        [command, version, url, sha256, rest @ ..] if command == "check" && rest.len() <= 1 => {
            let text = |v: &std::ffi::OsString| v.clone().into_string().map_err(|_| invalid());
            let guide = Download {
                version: text(version)?.parse().map_err(|_| invalid())?,
                url: text(url)?,
                sha256: text(sha256)?,
            };
            let current = env!("CARGO_PKG_VERSION").parse().map_err(|_| invalid())?;
            let available = guide.available(&current)?;
            if let Some(file) = rest.first() {
                guide.verify(Path::new(file))?;
            }
            Ok(Some(
                json!({"status":"checked","available":available,"download":guide,"verified":!rest.is_empty()}),
            ))
        }
        #[cfg(windows)]
        other => executor::run(other),
        #[cfg(not(windows))]
        _ => Err(invalid()),
    }
}

fn main() -> std::process::ExitCode {
    let value = match run() {
        Ok(None) => return std::process::ExitCode::SUCCESS,
        Ok(Some(value)) => value,
        Err(err) => json!({"status":"error","code":err.code,"detail":err.detail}),
    };
    println!("{value}");
    if matches!(
        value["status"].as_str(),
        Some("busy" | "error" | "rolled_back")
    ) {
        std::process::ExitCode::FAILURE
    } else {
        std::process::ExitCode::SUCCESS
    }
}
