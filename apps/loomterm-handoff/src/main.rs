#![cfg_attr(windows, windows_subsystem = "windows")]

#[cfg(windows)]
fn main() -> std::process::ExitCode {
    use std::process::ExitCode;
    if std::env::args_os()
        .skip(1)
        .eq([std::ffi::OsString::from("--loom-health")])
    {
        return ExitCode::SUCCESS;
    }
    let mut args = std::env::args_os().skip(1);
    if !args
        .next()
        .is_some_and(|arg| arg.eq_ignore_ascii_case("-Embedding"))
        || args.next().is_some()
    {
        return ExitCode::FAILURE;
    }
    match loomterm_handoff::run() {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("loomterm-handoff: {error:#}");
            ExitCode::FAILURE
        }
    }
}

#[cfg(not(windows))]
fn main() {
    std::process::exit(1);
}
