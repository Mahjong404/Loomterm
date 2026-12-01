//! The terminal engine, PTY ownership, and protocol state shared by Loomterm processes.

pub mod term;

#[cfg(test)]
#[path = "../../../src/testlog.rs"]
mod testlog;
