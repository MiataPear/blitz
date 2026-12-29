//! A task that Bolt's agents work on together.
//!
//! Whoever runs the agents (a demo script today, real agents later) describes progress with
//! [`AgentEvent`]s. What the person does in the panel leaves as [`AgentCommand`]s.

use blitz_runtime::blitz_core::TabId;

use crate::voice::Attachment;

/// How an agent's cursor is drawn, so agents can be told apart without colour.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CursorStyle {
    Solid,
    Outlined,
}

/// One agent and what it is doing right now.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Agent {
    pub name: String,
    pub activity: String,
    pub cursor: CursorStyle,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StepState {
    Waiting,
    Running,
    Done,
    /// Done, but it found something worth a look.
    Flagged,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Step {
    pub label: String,
    pub state: StepState,
}

/// A file an agent produced.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TaskFile {
    pub name: String,
    pub detail: String,
}

/// Something the agents may not do without a click.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Approval {
    pub title: String,
    pub detail: String,
}

/// Progress reported by whoever runs the agents.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AgentEvent {
    /// The task was accepted: who works on it, and the planned steps.
    Planned {
        agents: Vec<Agent>,
        steps: Vec<String>,
    },
    Activity {
        agent: usize,
        text: String,
    },
    /// The agent's cursor goes to an element of a page.
    Point {
        agent: usize,
        tab: TabId,
        element: String,
        /// Click it on arrival.
        click: bool,
    },
    Step {
        index: usize,
        label: String,
        state: StepState,
    },
    FileReady(TaskFile),
    ApprovalNeeded(Approval),
    /// Bolt says something in the conversation.
    Said(String),
    Finished {
        result: String,
    },
}

/// What the person asked for.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AgentCommand {
    Start {
        text: String,
        tabs: Vec<TabId>,
        attachments: Vec<Attachment>,
    },
    /// A message sent while a task is active.
    Steer {
        text: String,
        attachments: Vec<Attachment>,
    },
    Pause,
    Resume,
    Approve,
    /// "Not yet": nothing is submitted and the task pauses.
    Decline,
    Stop,
    /// Open a file of the latest task.
    OpenFile(String),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TaskStatus {
    Working,
    NeedsApproval,
    Paused,
    Finished,
}

/// One task in the conversation.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Task {
    /// Shown before the conversation message with this index.
    pub after: usize,
    pub agents: Vec<Agent>,
    pub steps: Vec<Step>,
    pub files: Vec<TaskFile>,
    pub result: Option<String>,
    approval: Option<Approval>,
    paused: bool,
}

impl Task {
    #[must_use]
    pub fn new(after: usize) -> Self {
        Self {
            after,
            ..Self::default()
        }
    }

    #[must_use]
    pub const fn status(&self) -> TaskStatus {
        if self.result.is_some() {
            TaskStatus::Finished
        } else if self.paused {
            TaskStatus::Paused
        } else if self.approval.is_some() {
            TaskStatus::NeedsApproval
        } else {
            TaskStatus::Working
        }
    }

    /// Not finished yet, whether or not it is paused.
    #[must_use]
    pub const fn is_active(&self) -> bool {
        self.result.is_none()
    }

    /// The question waiting for an answer. Hidden while the task is paused.
    #[must_use]
    pub fn approval(&self) -> Option<&Approval> {
        self.approval
            .as_ref()
            .filter(|_| self.status() == TaskStatus::NeedsApproval)
    }

    #[must_use]
    pub fn steps_done(&self) -> usize {
        let done = |step: &&Step| matches!(step.state, StepState::Done | StepState::Flagged);
        self.steps.iter().filter(done).count()
    }

    /// Apply progress. Finished tasks ignore late events.
    pub fn apply(&mut self, event: AgentEvent) {
        if !self.is_active() {
            return;
        }
        match event {
            AgentEvent::Planned { agents, steps } => {
                self.agents = agents;
                self.steps = steps
                    .into_iter()
                    .map(|label| Step {
                        label,
                        state: StepState::Waiting,
                    })
                    .collect();
            }
            AgentEvent::Activity { agent, text } => {
                if let Some(agent) = self.agents.get_mut(agent) {
                    agent.activity = text;
                }
            }
            AgentEvent::Step {
                index,
                label,
                state,
            } => {
                if let Some(step) = self.steps.get_mut(index) {
                    *step = Step { label, state };
                }
            }
            AgentEvent::FileReady(file) => self.files.push(file),
            AgentEvent::ApprovalNeeded(approval) => self.approval = Some(approval),
            AgentEvent::Finished { result } => self.finish(result),
            // Kept with the conversation and the page.
            AgentEvent::Said(_) | AgentEvent::Point { .. } => {}
        }
    }

    pub(crate) const fn set_paused(&mut self, paused: bool) {
        self.paused = paused;
    }

    /// Take the approval so it can be answered exactly once.
    pub(crate) fn approve(&mut self) -> bool {
        self.approval.take().is_some()
    }

    pub(crate) fn finish(&mut self, result: String) {
        self.result = Some(result);
        self.approval = None;
        self.paused = false;
    }
}
