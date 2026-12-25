//! Test-only host. Excluded from release packaging.
fn main() -> std::process::ExitCode {
    loom_provider::local_entry()
}
