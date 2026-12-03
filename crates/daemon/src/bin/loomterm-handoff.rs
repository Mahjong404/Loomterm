#![cfg_attr(windows, windows_subsystem = "windows")]

#[cfg(windows)]
fn main() -> std::process::ExitCode {
    let mut args = std::env::args_os().skip(1);
    if !args
        .next()
        .is_some_and(|arg| arg.eq_ignore_ascii_case("-Embedding"))
        || args.next().is_some()
    {
        return std::process::ExitCode::FAILURE;
    }
    match loomterm_daemon::serve_com() {
        Ok(()) => std::process::ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("loomterm-handoff: {error:#}");
            std::process::ExitCode::FAILURE
        }
    }
}

#[cfg(not(windows))]
fn main() {
    std::process::exit(1);
}
