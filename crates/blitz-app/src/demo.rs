//! A scripted expenses task, standing in for real agents.
//!
//! It speaks to the panel only through [`AgentEvent`]s, exactly as real agents will. Clicks on
//! the sample page change it through [`Cue::Page`], as a website would react.

use std::collections::VecDeque;
use std::time::{Duration, Instant};

use blitz_runtime::blitz_core::TabId;
use blitz_ui::{
    Agent, AgentCommand, AgentEvent, Approval, CursorStyle, ExpensesPage, StepState, TaskFile,
};

/// The message the demo suggests.
pub const SAMPLE_TASK: &str = "Check our Q4 receipts against the travel policy, export a CSV, \
                               and flag anything over $400.";

const VERIFIER: usize = 0;
const EXPORTER: usize = 1;

/// Said when the task cannot start, because its page was not shared.
const NOT_SHARED: &str = "This demo works on the Expense drafts tab. Open it, share it with Bolt, \
                          then send again.";
/// Said when the page goes away during the task.
pub const TAB_GONE: &str = "Bolt stopped, because it can’t use the Expense drafts tab any more. \
                            Nothing was submitted.";

/// How the sample page reacts to a click.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PageChange {
    Reset,
    Matched(usize),
    Flagged(usize),
    Exported,
    Submitted,
}

impl PageChange {
    pub fn apply(self, page: &mut ExpensesPage) {
        match self {
            Self::Reset => *page = ExpensesPage::default(),
            Self::Matched(row) => page.rows[row].matched = true,
            Self::Flagged(row) => page.rows[row].flagged = true,
            Self::Exported => page.exported = true,
            Self::Submitted => page.submitted = true,
        }
    }
}

/// One thing that happens in the script.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Cue {
    Agent(AgentEvent),
    Page(PageChange),
}

type Timed = (Duration, Cue);

/// `event`, `millis` after the one before it.
const fn cue(millis: u64, event: AgentEvent) -> Timed {
    (Duration::from_millis(millis), Cue::Agent(event))
}

const fn page(millis: u64, change: PageChange) -> Timed {
    (Duration::from_millis(millis), Cue::Page(change))
}

fn step(index: usize, label: &str, state: StepState) -> AgentEvent {
    AgentEvent::Step {
        index,
        label: label.to_string(),
        state,
    }
}

fn does(agent: usize, text: &str) -> AgentEvent {
    AgentEvent::Activity {
        agent,
        text: text.to_string(),
    }
}

fn point(tab: TabId, agent: usize, element: &str, click: bool) -> AgentEvent {
    AgentEvent::Point {
        agent,
        tab,
        element: element.to_string(),
        click,
    }
}

/// Everything up to the question. A cursor needs [`blitz_ui::TRAVEL`] to reach its element, so
/// whatever a click causes comes later than that. `card` is the number of the question.
pub fn work(tab: TabId, card: u64) -> Vec<Timed> {
    use StepState::{Done, Flagged, Running};
    let agent = |name: &str, activity: &str, cursor| Agent {
        name: name.to_string(),
        activity: activity.to_string(),
        cursor,
    };
    let go = |agent, element| point(tab, agent, element, false);
    let click = |agent, element| point(tab, agent, element, true);
    vec![
        page(0, PageChange::Reset),
        cue(
            500,
            AgentEvent::Planned {
                agents: vec![
                    agent("Verifier", "Opening the expenses", CursorStyle::Solid),
                    agent("Exporter", "Waiting for receipts", CursorStyle::Outlined),
                ],
                steps: [
                    "Match the receipts",
                    "Check the $400 limit",
                    "Export a summary",
                    "Submit",
                ]
                .map(str::to_string)
                .to_vec(),
            },
        ),
        cue(500, step(0, "Matching receipts", Running)),
        cue(0, does(VERIFIER, "Reading 12 receipts")),
        cue(0, click(VERIFIER, "receipts:0")),
        page(750, PageChange::Matched(0)),
        cue(150, click(VERIFIER, "receipts:1")),
        page(700, PageChange::Matched(1)),
        cue(150, click(VERIFIER, "receipts:2")),
        page(700, PageChange::Matched(2)),
        cue(150, click(VERIFIER, "receipts:3")),
        page(700, PageChange::Matched(3)),
        cue(150, step(0, "Matched 12 receipts", Done)),
        cue(200, step(1, "Checking the $400 limit", Running)),
        cue(0, does(VERIFIER, "Comparing with the policy")),
        cue(0, go(VERIFIER, "amount:0")),
        cue(300, does(EXPORTER, "Reading categories")),
        cue(0, step(2, "Exporting a summary", Running)),
        cue(0, go(EXPORTER, "category:0")),
        cue(700, go(VERIFIER, "amount:1")),
        cue(300, go(EXPORTER, "category:2")),
        page(500, PageChange::Flagged(1)),
        cue(0, step(1, "Flagged United Airlines, $412.50", Flagged)),
        cue(500, does(EXPORTER, "Exporting the CSV")),
        cue(0, click(EXPORTER, "export")),
        cue(300, does(VERIFIER, "Checking the total")),
        cue(0, go(VERIFIER, "total")),
        page(450, PageChange::Exported),
        cue(300, step(2, "Exported the summary", Done)),
        cue(
            100,
            AgentEvent::FileReady(TaskFile {
                name: "Q4_Expenses_Draft.csv".to_string(),
                detail: "12 rows, 4.2 KB".to_string(),
            }),
        ),
        cue(0, does(EXPORTER, "Finished")),
        cue(600, step(3, "Preparing to submit", Running)),
        cue(0, go(VERIFIER, "submit")),
        cue(900, does(VERIFIER, "Waiting for you")),
        cue(
            100,
            AgentEvent::ApprovalNeeded(Approval {
                id: card,
                title: "Submit 12 expenses?".to_string(),
                detail: "$842.50 on Brex. One is over your $400 limit.".to_string(),
                confirm: "Submit".to_string(),
            }),
        ),
    ]
}

/// What follows a click on Submit.
pub fn submit(tab: TabId) -> Vec<Timed> {
    vec![
        cue(100, does(VERIFIER, "Submitting")),
        cue(0, point(tab, VERIFIER, "submit", true)),
        page(700, PageChange::Submitted),
        cue(500, step(3, "Submitted 12 expenses", StepState::Done)),
        cue(0, does(VERIFIER, "Finished")),
        cue(
            400,
            AgentEvent::Finished {
                result: "Submitted 12 expenses, $842.50. This was a demo, so nothing left this PC."
                    .to_string(),
            },
        ),
    ]
}

/// Plays the script, one cue at a time.
#[derive(Debug, Default)]
pub struct Demo {
    queue: VecDeque<Timed>,
    /// The tab the agents work in.
    tab: Option<TabId>,
    /// When the first cue in the queue is due.
    due: Option<Instant>,
    /// Time that was left until then, while paused.
    left: Option<Duration>,
    /// The number of the latest question. Each task has its own.
    card: u64,
}

impl Demo {
    fn play(&mut self, cues: Vec<Timed>, now: Instant) {
        self.queue = cues.into();
        self.left = None;
        self.due = self.queue.front().map(|(delay, _)| now + *delay);
    }

    /// End the script. Its question keeps its number, so no later one gets the same.
    pub fn stop(&mut self) {
        *self = Self {
            card: self.card,
            ..Self::default()
        };
    }

    /// Follow a command. `tab` is the sample page's, if it is shared. Returns what Bolt says
    /// back, if anything.
    pub fn command(
        &mut self,
        command: &AgentCommand,
        tab: Option<TabId>,
        now: Instant,
    ) -> Option<AgentEvent> {
        let mut reply = None;
        match command {
            // An answer to a question that no longer waits.
            AgentCommand::Approve(id) | AgentCommand::Decline(id) if *id != self.card => {}
            AgentCommand::Start { text, .. } => {
                self.stop();
                let Some(tab) = tab else {
                    return Some(AgentEvent::Finished {
                        result: NOT_SHARED.to_string(),
                    });
                };
                self.tab = Some(tab);
                self.card += 1;
                self.play(work(tab, self.card), now);
                if text != SAMPLE_TASK {
                    reply = Some("This demo always runs the same sample expenses task.");
                }
            }
            AgentCommand::Steer { .. } => {
                reply = Some(
                    "Verifier and Exporter have your message. This is a demo, so they’ll keep to \
                     their script.",
                );
            }
            AgentCommand::Pause | AgentCommand::Decline(_) => {
                if let Some(due) = self.due.take() {
                    self.left = Some(due.saturating_duration_since(now));
                }
            }
            AgentCommand::Resume => {
                if let Some(left) = self.left.take() {
                    self.due = Some(now + left);
                }
            }
            AgentCommand::Approve(_) => {
                if let Some(tab) = self.tab {
                    self.play(submit(tab), now);
                }
            }
            AgentCommand::Stop => self.stop(),
            AgentCommand::OpenFile(_) => {}
        }
        reply.map(|text| AgentEvent::Said(text.to_string()))
    }

    /// Cues that are due by `now`.
    pub fn poll(&mut self, now: Instant) -> Vec<Cue> {
        let mut events = Vec::new();
        while let Some(due) = self.due.filter(|due| *due <= now) {
            events.extend(self.queue.pop_front().map(|(_, event)| event));
            self.due = self.queue.front().map(|(delay, _)| due + *delay);
        }
        events
    }

    /// The tab the agents were given.
    pub const fn tab(&self) -> Option<TabId> {
        self.tab
    }

    /// When the next cue is due.
    pub const fn next(&self) -> Option<Instant> {
        self.due
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use blitz_ui::{TRAVEL, Task, TaskStatus};

    const TAB: Option<TabId> = Some(TabId(3));

    fn start(text: &str) -> AgentCommand {
        AgentCommand::Start {
            text: text.to_string(),
            tabs: Vec::new(),
            attachments: Vec::new(),
        }
    }

    fn feed(demo: &mut Demo, task: &mut Task, page: &mut ExpensesPage, now: Instant) {
        for cue in demo.poll(now) {
            match cue {
                Cue::Agent(event) => task.apply(event),
                Cue::Page(change) => change.apply(page),
            }
        }
    }

    #[test]
    fn script_stops_at_the_question_until_it_is_answered() {
        let now = Instant::now();
        let (mut demo, mut task) = (Demo::default(), Task::new(1));
        let mut page = ExpensesPage::default();
        assert_eq!(demo.command(&start(SAMPLE_TASK), TAB, now), None);
        feed(&mut demo, &mut task, &mut page, now);
        assert!(task.agents.is_empty(), "nothing is due yet");

        let later = now + Duration::from_secs(600);
        feed(&mut demo, &mut task, &mut page, later);
        assert_eq!(task.status(), TaskStatus::NeedsApproval);
        assert_eq!((task.steps_done(), task.steps.len()), (3, 4));
        assert_eq!((page.receipts(), page.flagged()), ((12, 12), 1));
        assert!(page.exported && !page.submitted, "waits for the answer");
        assert_eq!(demo.next(), None, "waits for as long as it takes");

        let id = task.approval().expect("a question").id;
        assert_eq!(
            demo.command(&AgentCommand::Approve(id + 1), TAB, later),
            None
        );
        assert_eq!(demo.next(), None, "an answer to another question");
        demo.command(&AgentCommand::Approve(id), TAB, later);
        feed(
            &mut demo,
            &mut task,
            &mut page,
            later + Duration::from_secs(5),
        );
        assert_eq!(task.status(), TaskStatus::Finished);
        assert_eq!(task.steps_done(), 4);
        assert!(page.submitted);
    }

    #[test]
    fn pausing_holds_the_script_and_stopping_ends_it() {
        let now = Instant::now();
        let mut demo = Demo::default();
        demo.command(&start("Something else"), TAB, now)
            .expect("says it is a sample");
        assert_eq!(demo.poll(now).len(), 1, "the page starts afresh");
        demo.command(&AgentCommand::Pause, TAB, now);
        let later = now + Duration::from_secs(60);
        assert!(demo.poll(later).is_empty());
        demo.command(&AgentCommand::Resume, TAB, later);
        assert!(demo.poll(later).is_empty(), "keeps the time that was left");
        assert_eq!(demo.poll(later + Duration::from_millis(500)).len(), 1);
        demo.command(&AgentCommand::Stop, TAB, later);
        assert_eq!(demo.next(), None);
        demo.command(&AgentCommand::Resume, TAB, later);
        assert_eq!(demo.next(), None);
    }

    #[test]
    fn every_task_asks_with_a_new_number() {
        let now = Instant::now();
        let mut demo = Demo::default();
        let mut asked = Vec::new();
        for _ in 0..2 {
            demo.command(&start(SAMPLE_TASK), TAB, now);
            for cue in demo.poll(now + Duration::from_secs(600)) {
                if let Cue::Agent(AgentEvent::ApprovalNeeded(approval)) = cue {
                    asked.push(approval.id);
                }
            }
            demo.command(&AgentCommand::Stop, TAB, now);
        }
        assert_eq!(asked, [1, 2]);
    }

    #[test]
    fn nothing_starts_unless_the_page_is_shared() {
        let mut demo = Demo::default();
        let said = demo.command(&start(SAMPLE_TASK), None, Instant::now());
        assert!(matches!(said, Some(AgentEvent::Finished { .. })));
        assert_eq!((demo.next(), demo.tab()), (None, None));
    }

    #[test]
    fn cursors_arrive_before_they_move_on_or_the_page_reacts() {
        for script in [work(TabId(1), 1), submit(TabId(1))] {
            let mut at = Duration::ZERO;
            let mut left: [Option<Duration>; 2] = [None; 2];
            let mut clicked: Option<Duration> = None;
            for (delay, cue) in script {
                at += delay;
                match cue {
                    Cue::Agent(AgentEvent::Point { agent, click, .. }) => {
                        assert!(left[agent].is_none_or(|since| at >= since + TRAVEL));
                        left[agent] = Some(at);
                        clicked = if click { Some(at) } else { clicked };
                    }
                    Cue::Page(PageChange::Flagged(_)) => {
                        let since = left[VERIFIER].expect("Verifier found it");
                        assert!(at >= since + TRAVEL);
                    }
                    Cue::Page(PageChange::Reset) | Cue::Agent(_) => {}
                    Cue::Page(change) => {
                        let since = clicked.take().expect("caused by a click");
                        assert!(at >= since + TRAVEL, "{change:?}");
                    }
                }
            }
        }
    }
}
