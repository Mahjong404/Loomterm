use std::sync::Arc;

use serde::{Deserialize, Serialize};

use crate::term::{clipboard::Packet, notify::Ask};

#[derive(Debug, Deserialize, Serialize)]
#[serde(tag = "kind", content = "data", rename_all = "snake_case")]
pub enum DesktopEvent {
    Clipboard(Packet),
    Store { primary: bool, text: String },
    Notice { ask: Ask, title: String },
}

/// Called from the PTY worker. A sink must enqueue without waiting on the Client.
pub type DesktopSink = Arc<dyn Fn(DesktopEvent) -> Option<Vec<u8>> + Send + Sync>;
