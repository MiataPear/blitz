//! A task that Bolt's agents work on together.
//!
//! Whoever runs the agents (a demo script today, real agents later) describes progress with
//! [`AgentEvent`]s. What the person does in the panel leaves as [`AgentCommand`]s.

use blitz_runtime::blitz_core::TabId;
use blitz_runtime::blitz_core::page::plain_words;

use crate::cursor::Roam;
use crate::voice::Attachment;

/// The longest name, label or activity that is kept, in characters. All of them come from a model.
const MAX_LINE: usize = 200;
/// The longest result, or thing that Bolt says.
const MAX_WORDS: usize = 8_000;

/// A model's words, cut visibly if there are too many of them.
pub(crate) fn words(text: &str) -> String {
    cut(plain_words(text, MAX_WORDS + 1), MAX_WORDS)
}

/// A model's words where the layout has one line for them.
fn one_line(text: &str) -> String {
    // Enough for one line even if most of it is space.
    let text = plain_words(text, MAX_WORDS);
    let words: Vec<&str> = text.split_whitespace().collect();
    cut(words.join(" "), MAX_LINE)
}

fn cut(mut text: String, most: usize) -> String {
    if let Some((end, _)) = text.char_indices().nth(most) {
        text.truncate(end);
        text.push('…');
    }
    text
}

/// How an agent's cursor is drawn, so agents can be told apart without colour.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CursorStyle {
    Solid,
    Outlined,
    Half,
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
    /// Tells this question from every other one. An answer carries it back.
    pub id: u64,
    pub title: String,
    pub detail: String,
    /// What the button that agrees says.
    pub confirm: String,
}

impl Approval {
    /// The same words, without anything that could hide or rearrange some of them. None are cut.
    fn cleaned(self) -> Self {
        let plain = |text: &str| plain_words(text, usize::MAX);
        Self {
            id: self.id,
            title: plain(&self.title).trim_end().to_string(),
            detail: plain(&self.detail).trim_end().to_string(),
            confirm: one_line(&self.confirm),
        }
    }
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
    /// The agent has ended, and its cursor goes.
    Left {
        agent: usize,
    },
    /// The agent's cursor moves over a page without going to an element.
    Roam {
        agent: usize,
        tab: TabId,
        how: Roam,
    },
    Step {
        index: usize,
        label: String,
        state: StepState,
    },
    FileReady(TaskFile),
    /// A question for the person. It replaces any other. One that comes again keeps its number.
    ApprovalNeeded(Approval),
    /// The agents have paused by themselves. Any question is gone.
    Paused,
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
    /// Yes to the [`Approval`] with this number.
    Approve(u64),
    /// "Not yet" to the [`Approval`] with this number: nothing is submitted and the task pauses.
    Decline(u64),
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
                self.agents = agents
                    .into_iter()
                    .map(|agent| Agent {
                        name: one_line(&agent.name),
                        activity: one_line(&agent.activity),
                        cursor: agent.cursor,
                    })
                    .collect();
                self.steps = steps
                    .into_iter()
                    .map(|label| Step {
                        label: one_line(&label),
                        state: StepState::Waiting,
                    })
                    .collect();
            }
            AgentEvent::Activity { agent, text } => {
                if let Some(agent) = self.agents.get_mut(agent) {
                    agent.activity = one_line(&text);
                }
            }
            AgentEvent::Step {
                index,
                label,
                state,
            } => {
                if let Some(step) = self.steps.get_mut(index) {
                    *step = Step {
                        label: one_line(&label),
                        state,
                    };
                }
            }
            AgentEvent::FileReady(file) => self.files.push(TaskFile {
                name: one_line(&file.name),
                detail: one_line(&file.detail),
            }),
            AgentEvent::ApprovalNeeded(approval) => {
                self.approval = Some(approval.cleaned());
            }
            AgentEvent::Paused => {
                self.paused = true;
                self.approval = None;
            }
            AgentEvent::Finished { result } => self.finish(&result),
            // Kept with the conversation and the page.
            AgentEvent::Said(_)
            | AgentEvent::Point { .. }
            | AgentEvent::Roam { .. }
            | AgentEvent::Left { .. } => {}
        }
    }

    pub(crate) const fn set_paused(&mut self, paused: bool) {
        self.paused = paused;
    }

    /// Whether the question on screen is the one with this number.
    fn asks(&self, id: u64) -> bool {
        self.approval().is_some_and(|approval| approval.id == id)
    }

    /// Say yes to a question, which can be done exactly once. Returns `false` if it isn't the one
    /// that waits.
    pub(crate) fn approve(&mut self, id: u64) -> bool {
        let asks = self.asks(id);
        if asks {
            self.approval = None;
        }
        asks
    }

    /// Say "Not yet" to a question. Returns `false` if it isn't the one that waits.
    pub(crate) fn decline(&mut self, id: u64) -> bool {
        let asks = self.asks(id);
        self.paused |= asks;
        asks
    }

    pub(crate) fn clear_approval(&mut self) {
        self.approval = None;
    }

    pub(crate) fn finish(&mut self, result: &str) {
        self.result = Some(words(result));
        self.approval = None;
        self.paused = false;
    }
}
