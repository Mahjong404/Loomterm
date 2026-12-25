//! Pure domain rules. Providers supply verified evidence, clocks and IDs.
#![forbid(unsafe_code)]

mod agent;
mod error;
mod filter;
mod focus;
mod identity;
mod policy;
mod repository;
mod workspace;

pub use agent::*;
pub use error::*;
pub use filter::*;
pub use focus::*;
pub use identity::*;
pub use policy::*;
pub use repository::*;
pub use workspace::*;

pub type TerminalId = String;
pub type AgentSessionId = String;
pub type TabId = String;
pub type PaneId = String;
pub type GroupId = String;
