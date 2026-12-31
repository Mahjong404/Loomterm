use crate::{Preferences, TerminalInput};
use loom_api::{SearchResult, ViewportSnapshot};
use loom_core::{AgentStateRecord, FocusReport, Policy, ReadKey, RepositoryGroup, Workspace};
use loom_protocol::Action;
use serde_json::Value;
use std::{
    collections::BTreeMap,
    path::PathBuf,
    sync::{Arc, mpsc},
};

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ShellOption {
    pub id: String,
    pub name: String,
    pub argv: Vec<String>,
}

#[derive(Clone, Debug)]
pub struct DesktopEnv {
    pub home_dir: PathBuf,
    pub shells: Vec<ShellOption>,
    pub supports_mica: bool,
}

impl Default for DesktopEnv {
    fn default() -> Self {
        Self {
            home_dir: PathBuf::from(if cfg!(windows) { r"C:\" } else { "/" }),
            shells: Vec::new(),
            supports_mica: false,
        }
    }
}

#[derive(Debug)]
pub struct Frame {
    pub target: String,
    /// Even a same-target resubscription invalidates the previous focus proof.
    pub binding_epoch: u64,
    pub grid: ViewportSnapshot,
    pub pixels: BTreeMap<u64, Arc<Vec<u8>>>,
    pub control: bool,
}

#[derive(Clone, Default)]
pub struct DesktopState {
    pub status: Value,
    pub metadata: Value,
    pub access: Value,
    pub panel: Value,
    pub workspace: Workspace,
    pub agents: Vec<AgentStateRecord>,
    /// Provider monotonic time sampled with agents. Older providers omit it.
    pub agent_now_ms: Option<u64>,
    pub agent_sample: Option<std::time::Instant>,
    pub groups: BTreeMap<String, RepositoryGroup>,
    pub frames: BTreeMap<String, Arc<Frame>>,
    pub search: BTreeMap<String, SearchResult>,
    pub policy: Policy,
    pub policy_rev: u64,
    pub policy_error: Option<String>,
    pub error: Option<String>,
    pub error_sequence: u64,
    pub gui_lease_id: String,
    pub selection: Option<(u64, String)>,
}

pub enum Command {
    Action(Action),
    Input(String, TerminalInput),
    Search {
        target: String,
        query: String,
        case_sensitive: bool,
        index: Option<usize>,
    },
    Focus(FocusReport, ReadKey),
    Visible(Vec<String>),
    Preferences(Preferences),
    TakeControl(String),
    Wake,
    Shutdown,
}

#[derive(Clone)]
pub struct Dispatch(pub mpsc::Sender<Command>);
impl Dispatch {
    pub fn send(&self, command: Command) {
        let _ = self.0.send(command);
    }
}
