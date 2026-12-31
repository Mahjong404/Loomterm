//! Bounded PTY sideband for Agent reports and shell command boundaries.

use std::{
    collections::VecDeque,
    sync::{Arc, Mutex},
};

use super::marks::Mark;

const EVENT_LIMIT: usize = 64;
pub const TASK_LIMIT: usize = 128;
pub const REASON_LIMIT: usize = 512;
const OUTPUT_LIMIT: usize = 64 * 1024;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum AgentFact {
    Working,
    Blocked,
    Error,
    Done,
    Idle,
    Unknown,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct AgentReport {
    pub fact: AgentFact,
    pub task_id: Option<String>,
    pub source_seq: Option<u64>,
    pub reason: Option<String>,
}

impl AgentReport {
    pub(super) fn parse(body: &[u8]) -> Option<Self> {
        let mut fact = None;
        let mut task_id = None;
        let mut source_seq = None;
        let mut reason = None;
        for field in std::str::from_utf8(body).ok()?.split(';') {
            let (key, value) = field.split_once('=')?;
            if value.is_empty() || value.chars().any(char::is_control) {
                return None;
            }
            match key {
                "state" if fact.is_none() => {
                    fact = Some(match value.to_ascii_lowercase().as_str() {
                        "working" => AgentFact::Working,
                        "blocked" => AgentFact::Blocked,
                        "error" => AgentFact::Error,
                        "done" => AgentFact::Done,
                        "idle" => AgentFact::Idle,
                        "unknown" => AgentFact::Unknown,
                        _ => return None,
                    })
                }
                "task" if task_id.is_none() && value.len() <= TASK_LIMIT => {
                    task_id = Some(value.to_owned())
                }
                "seq" if source_seq.is_none() && value.bytes().all(|b| b.is_ascii_digit()) => {
                    source_seq = Some(value.parse().ok()?);
                }
                "reason" if reason.is_none() && value.len() <= REASON_LIMIT => {
                    reason = Some(value.to_owned())
                }
                _ => return None,
            }
        }
        Some(Self {
            fact: fact?,
            task_id,
            source_seq,
            reason,
        })
    }
}

#[derive(Debug, Eq, PartialEq)]
pub enum AgentEvent {
    /// Aggregate of OSC 7501, OSC 9;4 and herdr, in command order.
    Status {
        command_id: Option<u64>,
        state: Option<super::status::State>,
    },
    Report {
        command_id: Option<u64>,
        report: AgentReport,
    },
    CommandEnded {
        command_id: u64,
    },
    /// The provider can no longer prove an exit matches an observed signal.
    Gap,
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct CommandSnapshot {
    pub active: Option<u64>,
    pub latest: u64,
    pub last_completed: Option<CommandCompletion>,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct CommandCompletion {
    pub command_id: u64,
    pub exit_code: Option<i32>,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct RunPermit {
    prompt: u64,
    command_id: u64,
}

impl RunPermit {
    /// The next positively observed command boundary from this prompt.
    pub fn command_id(self) -> u64 {
        self.command_id
    }
}

#[derive(Default)]
struct State {
    command: CommandSnapshot,
    prompt: u64,
    awaiting_input_mark: bool,
    idle: bool,
    alternate_screen: bool,
    events: VecDeque<AgentEvent>,
    output: Vec<u8>,
    output_command: Option<u64>,
    output_revision: u64,
    output_lost: bool,
}

#[derive(Clone, Default)]
pub struct ShellCommands(Arc<Mutex<State>>);

impl ShellCommands {
    fn state(&self) -> std::sync::MutexGuard<'_, State> {
        self.0.lock().expect("pty: shell sideband")
    }

    pub fn progress(&self) -> (u64, Option<u64>, u64) {
        let state = self.state();
        (
            state.command.latest,
            state.command.active,
            state.output_revision,
        )
    }
    pub fn snapshot(&self) -> CommandSnapshot {
        self.state().command
    }

    pub fn arm_run(&self) -> Option<RunPermit> {
        let state = self.state();
        if !state.idle || state.alternate_screen || state.command.active.is_some() {
            return None;
        }
        Some(RunPermit {
            prompt: state.prompt,
            command_id: state.command.latest.checked_add(1)?,
        })
    }

    /// Use in the writer's first successful authority check. A failed OS
    /// write leaves the prompt fenced until the integration confirms another.
    pub fn commit_run(&self, permit: RunPermit) -> bool {
        let mut state = self.state();
        if !state.idle
            || state.alternate_screen
            || state.command.active.is_some()
            || state.prompt != permit.prompt
            || state.command.latest.checked_add(1) != Some(permit.command_id)
        {
            return false;
        }
        state.idle = false;
        true
    }

    /// The writer cannot prove the shell accepted or discarded a partial
    /// line. Only a new, matched prompt authorizes another run.
    pub fn commit_user_input(&self) {
        let mut state = self.state();
        state.idle = false;
        state.awaiting_input_mark = false;
    }

    /// Text exists only for the current or most recently completed command.
    /// A budget overrun makes the result unavailable rather than truncated.
    pub fn output(&self, command_id: u64) -> Option<String> {
        let state = self.state();
        if state.command.active != Some(command_id)
            && !state
                .command
                .last_completed
                .is_some_and(|v| v.command_id == command_id)
        {
            return None;
        }
        if state.output_lost || state.output_command != Some(command_id) {
            return None;
        }
        // Decode on demand, without holding the reader's lock. Parsing only
        // the command slice ensures no prior grid rows enter a scoped grant.
        let bytes = state.output.clone();
        drop(state);
        let mut text = Transcript(String::new());
        alacritty_terminal::vte::Parser::new().advance(&mut text, &bytes);
        Some(text.0)
    }

    pub(crate) fn capture(&self, bytes: &[u8]) {
        if bytes.is_empty() {
            return;
        }
        let mut state = self.state();
        // Unmarked shells and TUIs still wake ordinary watch cursors.
        // Only command-scoped bytes enter the transcript.
        state.output_revision = state.output_revision.wrapping_add(1);
        if state.command.active.is_none() || state.output_lost {
            return;
        }
        if bytes.len() > OUTPUT_LIMIT - state.output.len() {
            state.output_lost = true;
            state.output.clear();
            return;
        }
        state.output.extend_from_slice(bytes);
    }

    pub(crate) fn mark(&self, mark: Mark, trusted: bool) {
        let mut state = self.state();
        state.idle = false;
        match mark {
            Mark::Prompt(_) => {
                state.awaiting_input_mark = trusted && !state.alternate_screen;
                if !trusted {
                    return;
                }
                // Some shells only report a prompt after leaving a command.
                // This proves completion of that command, but gives no code.
                if let Some(id) = state.command.active.take() {
                    state.complete(id, None);
                }
            }
            Mark::Input => {
                let was_awaiting = std::mem::take(&mut state.awaiting_input_mark);
                if was_awaiting
                    && !state.alternate_screen
                    && let Some(next) = state.prompt.checked_add(1)
                {
                    state.prompt = next;
                    state.idle = true;
                }
            }
            Mark::Output => {
                state.awaiting_input_mark = false;
                if trusted
                    && state.command.active.is_none()
                    && let Some(next) = state.command.latest.checked_add(1)
                {
                    state.output.clear();
                    state.output_command = Some(next);
                    state.output_lost = false;
                    state.command.latest = next;
                    state.command.active = Some(next);
                }
            }
            Mark::Done(code) => {
                state.awaiting_input_mark = false;
                if trusted && let Some(id) = state.command.active.take() {
                    state.complete(id, code);
                }
            }
        }
    }

    pub(crate) fn screen(&self, alternate: bool) {
        let mut state = self.state();
        if alternate == state.alternate_screen {
            return;
        }
        state.alternate_screen = alternate;
        state.idle = false;
        state.awaiting_input_mark = false;
    }

    pub(crate) fn report(&self, report: AgentReport) {
        let mut state = self.state();
        let command_id = state.command.active;
        state.push(AgentEvent::Report { command_id, report });
    }

    pub(crate) fn status(&self, shown: Option<super::status::State>) {
        let mut state = self.state();
        let command_id = state.command.active;
        state.push(AgentEvent::Status {
            command_id,
            state: shown,
        });
    }

    pub(crate) fn take_agent_events(&self) -> VecDeque<AgentEvent> {
        std::mem::take(&mut self.state().events)
    }
}

struct Transcript(String);

impl alacritty_terminal::vte::Perform for Transcript {
    fn print(&mut self, c: char) {
        if !c.is_control() {
            self.0.push(c);
        }
    }
    fn execute(&mut self, byte: u8) {
        if matches!(byte, b'\n' | b'\t') {
            self.0.push(char::from(byte));
        }
    }
}

impl State {
    fn complete(&mut self, command_id: u64, exit_code: Option<i32>) {
        self.command.last_completed = Some(CommandCompletion {
            command_id,
            exit_code,
        });
        self.push(AgentEvent::CommandEnded { command_id });
    }

    fn push(&mut self, event: AgentEvent) {
        if self.events.len() >= EVENT_LIMIT {
            // No later completion may be matched to a report that was lost.
            self.events.clear();
            self.events.push_back(AgentEvent::Gap);
        }
        self.events.push_back(event);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::term::marks::Click;

    #[test]
    fn rejects_unpaired_idle_drafts_and_stale_prompt_permits() {
        let shell = ShellCommands::default();
        shell.mark(Mark::Input, false);
        assert!(shell.arm_run().is_none());
        shell.mark(Mark::Prompt(Click::Arrows), true);
        shell.commit_user_input();
        shell.mark(Mark::Input, false);
        assert!(shell.arm_run().is_none());
        let prompt = || {
            shell.mark(Mark::Prompt(Click::Arrows), true);
            shell.mark(Mark::Input, false);
        };
        prompt();
        let old = shell.arm_run().unwrap();
        shell.screen(true);
        prompt();
        assert!(shell.arm_run().is_none());
        shell.screen(false);
        prompt();
        assert!(!shell.commit_run(old));
        let permit = shell.arm_run().unwrap();
        assert!(shell.commit_run(permit));
        assert!(shell.arm_run().is_none());
        shell.mark(Mark::Output, true);
        assert_eq!(shell.snapshot().active, Some(permit.command_id()));
        shell.mark(Mark::Done(Some(19)), false);
        assert_eq!(shell.snapshot().active, Some(permit.command_id()));
        shell.mark(Mark::Done(Some(9)), true);
        assert_eq!(
            shell.snapshot().last_completed,
            Some(CommandCompletion {
                command_id: permit.command_id(),
                exit_code: Some(9),
            })
        );
    }

    #[test]
    fn validates_fields_and_preserves_command_order() {
        for malformed in [
            &b"reason=need it"[..],
            b"state=Working;state=Done",
            b"state=Done;seq=+1",
            b"state=Done;reason=\x07",
            b"state=Done;task=",
            b"state=Done;unknown=a",
        ] {
            assert!(AgentReport::parse(malformed).is_none());
        }
        let shell = ShellCommands::default();
        let report = AgentReport::parse(b"state=blocked;task=T;seq=2;reason=waiting=2").unwrap();
        assert_eq!(report.source_seq, Some(2));
        assert_eq!(report.reason.as_deref(), Some("waiting=2"));
        shell.mark(Mark::Output, true);
        shell.report(report.clone());
        shell.mark(Mark::Done(Some(0)), true);
        shell.mark(Mark::Output, true);
        shell.report(report.clone());
        assert_eq!(
            shell.take_agent_events(),
            VecDeque::from([
                AgentEvent::Report {
                    command_id: Some(1),
                    report: report.clone(),
                },
                AgentEvent::CommandEnded { command_id: 1 },
                AgentEvent::Report {
                    command_id: Some(2),
                    report,
                },
            ])
        );
    }
}
