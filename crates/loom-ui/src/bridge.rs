use crate::{Preferences, TerminalInput};
use loom_api::ViewportSnapshot;
use loom_core::{AgentStateRecord, FocusReport, Policy, ReadKey, RepositoryGroup, Workspace};
use loom_protocol::Action;
use serde_json::Value;
use std::{
    collections::BTreeMap,
    sync::{Arc, mpsc},
};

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
    pub groups: BTreeMap<String, RepositoryGroup>,
    pub frames: BTreeMap<String, Arc<Frame>>,
    pub policy: Policy,
    pub policy_rev: u64,
    pub policy_error: Option<String>,
    pub error: Option<String>,
    pub gui_lease_id: String,
    pub selection: Option<(u64, String)>,
}

pub enum Command {
    Action(Action),
    Input(String, TerminalInput),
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
