//! Runs the tasks of Bolt's agents: carries out what a [`Task`] asks for, and tells it what happens.
//!
//! The safety rules are in `blitz-agent`, but they only hold if it hears of things in the right
//! order. So everything goes through [`Bolt`], which keeps that order: a change of the tabs comes
//! before whatever else is news, and what the person does to a page is told before it gets there.

use std::collections::{HashMap, VecDeque};
use std::time::{Duration, Instant};

use blitz_agent::{Browse, Call, Input, Output, Setup, Shown, StepMark, TabInfo, Task, Travel};
use blitz_assistant::{Assistant, Line, Problem, Reply, ToolCall};
use blitz_runtime::blitz_core::TabId;
use blitz_runtime::blitz_core::page::{
    ItemRef, PageAnswer, PageFailure, PageNews, PageRect, PageRequest, RequestId,
};
use blitz_runtime::{BrowserCommand, EngineSync};
use blitz_ui::geometry::Rect;
use blitz_ui::{
    Agent, AgentCommand, AgentEvent, Approval, ChatEvent, CursorStyle, PageDialog, PageItem,
    StepState, Ui, UiCommand, UiModel,
};

use crate::backend::Backend;

/// Page requests from here on are the app's own. Tasks count theirs from 1.
const OWN_REQUESTS: u64 = 1 << 63;
/// How often the places of the items under the agents' cursors are looked up while the page moves.
const LOOK_EVERY: Duration = Duration::from_millis(100);
/// How many calls in a row that start nothing are answered before giving up.
const MAX_REFUSALS: usize = 3;
/// How long after the person's last keystroke they count as still typing.
const TYPING_IDLE: Duration = Duration::from_secs(2);
/// The one tool that Bolt itself has.
const START_TASK: &str = "start_task";

const HAS_RUN: &str = "Nothing was started. A task starts only from a new message of the user, and \
     only once for each. Answer in words now. If there is more to do, say what, and ask the user to \
     send a message about it.";
const NOT_STARTED: &str = "Bolt couldn’t start the task";
const NOT_STARTED_WHY: &str = "The model asked three times for something that Blitz can’t do. Try \
     again, or use another model.";
const NO_TOOLS: &str = "The model can't use tools.";
const NO_MODEL: &str = "No model is connected.";

/// All that Bolt works with. Borrowed from the app, so that none of it needs a window.
pub(super) struct Bolt<'a> {
    pub backend: &'a mut Backend,
    pub ui: &'a mut Ui,
    pub assistant: &'a mut Assistant,
    pub runner: &'a mut Runner,
    /// Pop-ups of web pages that wait to be shown, in the order they came up.
    pub dialogs: &'a mut Vec<PageDialog>,
    #[cfg(feature = "capture")]
    pub demo: &'a mut crate::demo::Demo,
    /// Something changed that is not on screen yet.
    pub stale: &'a mut bool,
    pub now: Instant,
}

struct Running {
    id: u64,
    task: Task,
}

/// The tasks at work.
#[derive(Default)]
pub(super) struct Runner {
    /// The oldest first. All but the current one were stopped, and end once nothing can follow any
    /// more from what they did.
    tasks: Vec<Running>,
    /// The task that the panel shows.
    current: Option<u64>,
    last_id: u64,
    /// The replies that the current task waits for, and for which of its agents.
    lines: HashMap<Line, usize>,
    /// What is still to be told, and to which task. `None` means all of them.
    inputs: VecDeque<(Option<u64>, Input)>,
    /// The labels of the current task's steps.
    steps: Vec<String>,
    /// The tabs as the tasks know them, and the active one.
    told: Option<(Vec<TabInfo>, Option<TabId>)>,
    /// The person's last message, as they typed it.
    request: String,
    /// Whether that message may still become a task.
    may_start: bool,
    /// Calls in a row that started nothing.
    refusals: usize,
    /// When the person stops counting as typing.
    typing_until: Option<Instant>,
    places: Places,
    #[cfg(test)]
    pub(super) log: Vec<(u64, Step)>,
}

/// What a task was told, or asked for.
#[cfg(test)]
#[derive(Debug, Clone, PartialEq)]
pub(super) enum Step {
    Told(Input),
    Asked(Output),
}

/// Keeps the agents' cursors on their items while the page moves.
#[derive(Default)]
struct Places {
    /// Each agent's item. The first is the next to be looked up.
    items: VecDeque<(usize, TabId, ItemRef)>,
    waiting: Option<(RequestId, TabId, ItemRef)>,
    /// The page has drawn itself anew since the last look.
    has_moved: bool,
    looked: Option<Instant>,
    count: u64,
}

impl Places {
    fn wakes_at(&self) -> Option<Instant> {
        let looks = self.has_moved && self.waiting.is_none();
        self.looked.filter(|_| looks).map(|at| at + LOOK_EVERY)
    }

    fn clear(&mut self) {
        self.items.clear();
        self.waiting = None;
        self.has_moved = false;
        self.looked = None;
    }
}

impl Runner {
    /// The person sent a message, which may become a task.
    pub(super) fn message_sent(&mut self, text: &str) {
        self.request = text.to_string();
        self.may_start = true;
        self.refusals = 0;
    }

    /// The person wants another answer to the last message. If it has been a task, it won't be one
    /// again.
    pub(super) const fn answer_wanted_again(&mut self) {
        self.refusals = 0;
    }

    /// Another chat is showing. Nobody can tell what its last message has led to.
    pub(super) fn chat_changed(&mut self) {
        self.request.clear();
        self.may_start = false;
        self.refusals = 0;
    }

    /// When to call [`Bolt::catch_up`] next, if nothing else happens before.
    pub(super) fn next_wake(&self) -> Option<Instant> {
        let tasks = self.tasks.iter().filter_map(|one| one.task.next_wake());
        tasks
            .chain(self.places.wakes_at())
            .chain(self.typing_until)
            .min()
    }

    /// How many tasks aren't over yet, the stopped ones included.
    #[cfg(test)]
    pub(super) fn count(&self) -> usize {
        self.tasks.len()
    }

    fn task(&self, id: u64) -> Option<&Task> {
        let mut tasks = self.tasks.iter();
        tasks.find(|one| one.id == id).map(|one| &one.task)
    }

    /// The task that a page's news from `tab` is for. A stopped one refuses it, so it goes first.
    fn guardian(&self, tab: TabId) -> Option<u64> {
        let mut tasks = self.tasks.iter();
        tasks.find(|one| one.task.guards(tab)).map(|one| one.id)
    }
}

impl Bolt<'_> {
    /// Carry out what the person asked for in the interface. Gives back what isn't for Bolt or a
    /// page.
    pub(super) fn run(&mut self, command: UiCommand) -> Option<UiCommand> {
        match command {
            UiCommand::Browser(command) => self.browser_command(command),
            #[cfg(feature = "capture")]
            UiCommand::Agent(command) if self.backend.model.agents_ready => {
                self.demo_command(&command);
            }
            UiCommand::Agent(command) => self.agent_command(command),
            UiCommand::Chat(command) => self.chat_command(command),
            UiCommand::Page(command) => self.page_command(command),
            other => return Some(other),
        }
        self.tabs_changed();
        None
    }

    fn browser_command(&mut self, command: BrowserCommand) {
        if let BrowserCommand::Navigate { tab_id: tab, .. }
        | BrowserCommand::GoBack(tab)
        | BrowserCommand::GoForward(tab)
        | BrowserCommand::Reload(tab)
        | BrowserCommand::Stop(tab) = command
        {
            self.person_acts(tab);
        }
        self.backend.dispatch(command);
    }

    /// The person is about to do something to the page in a tab. Call this before the page gets it:
    /// agents then let go of the page, and nothing of the person's is held or taken for theirs.
    pub(super) fn person_acts(&mut self, tab: TabId) {
        self.agent_input(Input::PersonActed(tab));
    }

    /// Note that the person is typing. Agents won't switch tabs until they pause.
    pub(super) fn note_typing(&mut self) {
        if self.runner.tasks.is_empty() {
            return;
        }
        let was = self.runner.typing_until.is_some();
        self.runner.typing_until = Some(self.now + TYPING_IDLE);
        if !was {
            self.agent_input(Input::Typing(true));
        }
    }

    /// Note that the person stopped typing (Enter, Escape, blur, etc.).
    pub(super) fn stop_typing(&mut self) {
        if self.runner.typing_until.take().is_some() {
            self.agent_input(Input::Typing(false));
        }
    }

    fn agent_command(&mut self, command: AgentCommand) {
        match command {
            AgentCommand::Steer { text, .. } => {
                self.stop_typing();
                self.agent_input(Input::Steer(text));
            }
            AgentCommand::Pause => self.agent_input(Input::Pause),
            AgentCommand::Resume => {
                self.stop_typing();
                self.agent_input(Input::Resume);
            }
            AgentCommand::Approve(id) => self.agent_input(Input::Approve(id)),
            AgentCommand::Decline(id) => self.agent_input(Input::Decline(id)),
            // The panel has said already that it stopped.
            AgentCommand::Stop => self.stop_task(""),
            // Only the demo starts tasks from the panel, and has files.
            AgentCommand::Start { .. } | AgentCommand::OpenFile(_) => {}
        }
    }

    // --- Telling tasks -------------------------------------------------------------------------

    /// Tell the tasks that something happened, and carry out all that follows.
    pub(super) fn agent_input(&mut self, input: Input) {
        if self.runner.tasks.is_empty() {
            return;
        }
        self.tell_tabs(false);
        let to = match input {
            Input::Page(_)
            | Input::Tabs { .. }
            | Input::PersonActed(_)
            | Input::Typing(_)
            | Input::Tick => None,
            // From the panel or a model, which only the current task has.
            _ => match self.runner.current {
                Some(id) => Some(id),
                None => return self.settle(),
            },
        };
        self.runner.inputs.push_back((to, input));
        self.settle();
    }

    /// Tell the tasks if a tab, what is shared, or the active tab has changed.
    pub(super) fn tabs_changed(&mut self) {
        self.tell_tabs(false);
        self.settle();
    }

    fn tell_tabs(&mut self, always: bool) {
        if self.runner.tasks.is_empty() {
            self.runner.told = None;
            return;
        }
        let model = &self.backend.model;
        let now = (
            tab_infos(model, &self.ui.state.shared_tabs),
            model.active_tab,
        );
        if always || self.runner.told.as_ref() != Some(&now) {
            self.runner.told = Some(now.clone());
            let (tabs, active) = now;
            let input = Input::Tabs { tabs, active };
            self.runner.inputs.push_back((None, input));
        }
    }

    /// Pass on everything that is still to be told. The outputs of one input are carried out before
    /// the next is told, also when that comes from one of them.
    fn settle(&mut self) {
        while let Some((to, input)) = self.runner.inputs.pop_front() {
            let ids: Vec<u64> = match to {
                Some(id) => vec![id],
                None => self.runner.tasks.iter().map(|one| one.id).collect(),
            };
            for id in ids {
                let mut tasks = self.runner.tasks.iter_mut();
                if let Some(one) = tasks.find(|one| one.id == id) {
                    #[cfg(test)]
                    self.runner.log.push((id, Step::Told(input.clone())));
                    let outputs = one.task.handle(input.clone(), self.now);
                    self.carry_out(id, outputs);
                }
            }
        }
        let current = self.runner.current.and_then(|id| self.runner.task(id));
        let used = current.map(Task::used_tabs).unwrap_or_default();
        self.backend.keep_awake(used);
        // Without a task of the runner's, a card is the demo's.
        if current.is_some_and(|task| !task.is_asking()) {
            self.ui.clear_approval();
        }
    }

    pub(super) fn carry_out(&mut self, id: u64, outputs: Vec<Output>) {
        *self.stale |= !outputs.is_empty();
        for output in outputs {
            #[cfg(test)]
            self.runner.log.push((id, Step::Asked(output.clone())));
            match output {
                Output::Ask {
                    agent,
                    messages,
                    tools,
                } => {
                    if let Some(line) = self.assistant.converse(messages, tools) {
                        self.runner.lines.insert(line, agent);
                    } else {
                        self.reply_failed(agent, NO_MODEL.to_string(), false);
                    }
                }
                Output::HangUp { agent } => {
                    let assistant = &mut *self.assistant;
                    self.runner.lines.retain(|line, of| {
                        if *of == agent {
                            assistant.hang_up(*line);
                        }
                        *of != agent
                    });
                }
                Output::Page { tab, request, what } => {
                    self.backend.page_request(tab, request, what);
                }
                Output::Guard { tab, on } => {
                    // A stopped task and a new one can both be at work in a tab.
                    let mut others = self.runner.tasks.iter().filter(|one| one.id != id);
                    if on || !others.any(|one| one.task.guards(tab)) {
                        self.backend.set_guarded(tab, on);
                    }
                }
                Output::AnswerHeld { id, allow } => self.backend.answer_held(id, allow),
                Output::AnswerDialog { id, answer } => self.backend.answer_dialog(id, answer),
                Output::ShowDialog(news) => self.show(news),
                Output::Browse(browse) => {
                    self.browse(id, browse);
                    self.tell_tabs(true);
                }
                Output::Show(shown) => {
                    if self.runner.current == Some(id) {
                        self.show_agents(shown);
                    }
                }
                Output::Done { result, record } => {
                    self.runner.tasks.retain(|one| one.id != id);
                    if self.runner.tasks.is_empty() {
                        self.runner.typing_until = None;
                    }
                    if self.runner.current == Some(id) {
                        self.runner.current = None;
                        self.runner.lines.clear();
                        self.finished(&result, &record);
                    }
                }
            }
        }
    }

    fn browse(&mut self, task_id: u64, browse: Browse) {
        let is_current = self.runner.current == Some(task_id);
        match browse {
            Browse::Open { tab, url } => self.backend.dispatch(BrowserCommand::Navigate {
                tab_id: tab,
                input: url,
            }),
            Browse::Travel { tab, how } => self.backend.dispatch(match how {
                Travel::Back => BrowserCommand::GoBack(tab),
                Travel::Forward => BrowserCommand::GoForward(tab),
                Travel::Reload => BrowserCommand::Reload(tab),
            }),
            Browse::Close(tab) => self.backend.dispatch(BrowserCommand::CloseTab(tab)),
            Browse::NewTab(url) => {
                if !is_current || blitz_agent::site(&url).is_none() {
                    return;
                }
                let before: Vec<TabId> = self.backend.model.tabs.iter().map(|tab| tab.id).collect();
                // Open lazy so no webview loads before the guard is turned on.
                self.backend.dispatch(BrowserCommand::OpenTab {
                    url,
                    title: None,
                    activate: false,
                });
                let new_tab = self
                    .backend
                    .model
                    .tabs
                    .iter()
                    .map(|tab| tab.id)
                    .find(|id| !before.contains(id));
                if let Some(new_tab) = new_tab {
                    self.backend.set_guarded(new_tab, true);
                    self.ui.share_tab(new_tab);
                    self.backend.dispatch(BrowserCommand::ActivateTab(new_tab));
                }
            }
            Browse::Switch(tab) => {
                if !is_current
                    || self.backend.model.tab(tab).is_none()
                    || !self.ui.state.shared_tabs.contains(&tab)
                {
                    return;
                }
                self.backend.dispatch(BrowserCommand::ActivateTab(tab));
            }
        }
    }

    fn show_agents(&mut self, shown: Shown) {
        if let Shown::Planned { steps, .. } = &shown {
            self.runner.steps.clone_from(steps);
        }
        if let Shown::Point {
            agent,
            tab,
            item,
            rect,
            ..
        } = &shown
        {
            // The cursor needs to know where it goes.
            self.point(*agent, *tab, *item, rect);
        }
        let event = event(shown, &self.runner.steps);
        self.ui.agent_event(event, self.now);
    }

    /// Do what has come due.
    pub(super) fn catch_up(&mut self) {
        if self
            .runner
            .typing_until
            .is_some_and(|until| self.now >= until)
        {
            self.stop_typing();
        }
        let is_due = |one: &Running| one.task.next_wake().is_some_and(|at| at <= self.now);
        let due: Vec<u64> = self
            .runner
            .tasks
            .iter()
            .filter(|one| is_due(one))
            .map(|one| one.id)
            .collect();
        self.tell_tabs(false);
        for id in due {
            self.runner.inputs.push_back((Some(id), Input::Tick));
        }
        self.settle();
        self.look_up_places();
    }

    // --- Beginning and end ---------------------------------------------------------------------

    /// Bolt wants to use a tool. The only one it has starts a task.
    pub(super) fn called(&mut self, call: &ToolCall) {
        let Err(why) = self.start_task(call) else {
            self.runner.refusals = 0;
            return;
        };
        self.runner.refusals += 1;
        if self.runner.refusals < MAX_REFUSALS {
            self.assistant.answer_call(&why, "");
            self.ui.await_reply();
            return;
        }
        self.assistant.stop();
        self.save_chat(false);
        let event = ChatEvent::Failed {
            title: NOT_STARTED.to_string(),
            detail: NOT_STARTED_WHY.to_string(),
            needs_edit: false,
        };
        self.ui.chat_event(event, self.now);
    }

    /// The error is for the model.
    fn start_task(&mut self, call: &ToolCall) -> Result<(), String> {
        if call.name != START_TASK {
            return Err(format!(
                "There is no such tool. The only one is {START_TASK}."
            ));
        }
        if !self.runner.may_start {
            return Err(HAS_RUN.to_string());
        }
        let plan = blitz_agent::plan(&call.arguments)?;
        self.tabs_changed();
        let model = &self.backend.model;
        let tabs = tab_infos(model, &self.ui.state.shared_tabs);
        let setup = Setup {
            request: self.runner.request.clone(),
            plan,
            tabs: tabs.clone(),
            active: model.active_tab,
            search: model.search_engine.template().to_string(),
        };
        let told = (tabs, model.active_tab);
        let (task, outputs) = Task::start(setup, self.now);
        if let [Output::Done { result, .. }] = outputs.as_slice() {
            return Err(result.clone());
        }
        self.runner.last_id += 1;
        let id = self.runner.last_id;
        self.runner.tasks.push(Running { id, task });
        self.runner.current = Some(id);
        self.runner.may_start = false;
        self.runner.told = Some(told);
        self.backend.model.page_items.clear();
        let commands = self.ui.start_task(self.now);
        self.carry_out(id, outputs);
        self.settle();
        for command in commands {
            self.run(command);
        }
        Ok(())
    }

    /// The current task ended by itself. Bolt writes the closing words.
    fn finished(&mut self, result: &str, record: &str) {
        self.runner.places.clear();
        // The steps show already.
        let reports: Vec<&str> = record.lines().skip(self.runner.steps.len()).collect();
        let event = AgentEvent::Finished {
            result: reports.join("\n"),
        };
        self.ui.agent_event(event, self.now);
        self.assistant.answer_call(result, record);
        self.ui.await_reply();
    }

    /// Stop the current task, if there is one, and say `why`. It lives on, unseen, until nothing can
    /// follow any more from what it did.
    pub(super) fn stop_task(&mut self, why: &str) {
        let Some(id) = self.runner.current else {
            return;
        };
        self.tabs_changed();
        // What it says from now on isn't shown.
        self.runner.current = None;
        self.runner.places.clear();
        let mut tasks = self.runner.tasks.iter_mut();
        let Some(one) = tasks.find(|one| one.id == id) else {
            return;
        };
        #[cfg(test)]
        self.runner.log.push((id, Step::Told(Input::Stop)));
        let outputs = one.task.handle(Input::Stop, self.now);
        let outcome = one.task.outcome();
        self.carry_out(id, outputs);
        self.settle();
        if let Some((result, record)) = outcome {
            // In this order, or what was done isn't kept. The closing words aren't wanted.
            self.assistant.answer_call(&result, &record);
        }
        self.assistant.stop();
        self.save_chat(false);
        let event = AgentEvent::Finished {
            result: why.to_string(),
        };
        self.ui.agent_event(event, self.now);
        *self.stale = true;
    }

    // --- Models --------------------------------------------------------------------------------

    pub(super) fn replied(&mut self, line: Line, reply: Reply) {
        if let Some(agent) = self.runner.lines.remove(&line) {
            let calls = reply.calls.into_iter().map(|call| Call {
                id: call.id,
                name: call.name,
                arguments: call.arguments,
            });
            self.agent_input(Input::Replied {
                agent,
                text: reply.text,
                calls: calls.collect(),
            });
        }
    }

    pub(super) fn line_failed(&mut self, line: Line, problem: &Problem) {
        if let Some(agent) = self.runner.lines.remove(&line) {
            let why = super::chat::in_full(problem);
            self.reply_failed(agent, why, can_pass(problem));
            self.settle();
        }
    }

    /// The model turned out to have no tools, without which agents can do nothing.
    pub(super) fn no_tools(&mut self) {
        let mut lines: Vec<(Line, usize)> = self.runner.lines.drain().collect();
        lines.sort_by_key(|(_, agent)| *agent);
        for (line, agent) in lines {
            self.assistant.hang_up(line);
            self.reply_failed(agent, NO_TOOLS.to_string(), false);
        }
        self.settle();
    }

    /// Queue this, after the tabs if they have changed.
    fn reply_failed(&mut self, agent: usize, why: String, again: bool) {
        self.tell_tabs(false);
        if let Some(id) = self.runner.current {
            let input = Input::ReplyFailed { agent, why, again };
            self.runner.inputs.push_back((Some(id), input));
        }
    }

    // --- Pages ---------------------------------------------------------------------------------

    /// Take the page's new frame for a task when no window will. Servo keeps every frame that
    /// nobody takes, and reports it over and over. Without a task the page may as well rest.
    pub(super) fn take_frame(&self) {
        if !self.runner.tasks.is_empty() {
            let _ = self.backend.paint_active_webview();
        }
    }

    /// Take in what the engine reported.
    pub(super) fn take_in(&mut self, sync: &mut EngineSync) {
        let before = self.backend.front();
        self.tabs_changed();
        for news in std::mem::take(&mut sync.page) {
            self.page_news(news, before);
        }
        if sync.frame_ready && !self.runner.places.items.is_empty() {
            self.runner.places.has_moved = true;
        }
    }

    /// `before` is the tab that showed last before a page opened another.
    fn page_news(&mut self, news: PageNews, before: Option<TabId>) {
        let to = match &news {
            PageNews::Answer {
                request, answer, ..
            } if request.0 >= OWN_REQUESTS => return self.place_found(*request, answer),
            PageNews::Answer { .. } => None,
            PageNews::Pressing { tab, item, rect } => return self.pressing(*tab, *item, rect),
            PageNews::ControlGone { .. } => {
                self.show(news.clone());
                None
            }
            PageNews::Opened { tab, .. } => {
                let tab = *tab;
                self.agent_input(Input::Page(news));
                return self.opened(tab, before);
            }
            PageNews::Held { tab, id, what } => match self.runner.guardian(*tab) {
                // Only agents have loads held, and the one it was for is gone.
                None => return self.backend.answer_held(*id, false),
                Some(task_id) => {
                    let notify = self.runner.current.filter(|&current| {
                        current != task_id
                            && self
                                .runner
                                .task(current)
                                .is_some_and(|task| task.guards(*tab))
                    });
                    self.tell_tabs(false);
                    self.runner
                        .inputs
                        .push_back((Some(task_id), Input::Page(news.clone())));
                    if let Some(current) = notify {
                        self.runner.inputs.push_back((
                            Some(current),
                            Input::LoadRefused {
                                tab: *tab,
                                what: what.clone(),
                            },
                        ));
                    }
                    self.settle();
                    return;
                }
            },
            PageNews::Dialog { tab, .. } | PageNews::Dropdown { tab, .. } => {
                match self.runner.guardian(*tab) {
                    None => return self.show(news),
                    task => task,
                }
            }
        };
        self.tell_tabs(false);
        self.runner.inputs.push_back((to, Input::Page(news)));
        self.settle();
    }

    /// See to a window that a page opened, after the tasks have heard of it.
    fn opened(&mut self, tab: TabId, before: Option<TabId>) {
        let is_agents = self.runner.guardian(tab).is_some();
        let is_closed = self.backend.model.tab(tab).is_none();
        let current_owns = self
            .runner
            .current
            .and_then(|id| self.runner.task(id))
            .is_some_and(|task| task.owns(tab));
        if !is_agents {
            // The engine guards it if its opener was guarded, but nobody will look after it. What it
            // waits with is refused as it is reported.
            self.backend.set_guarded(tab, false);
        } else if current_owns && !is_closed {
            self.ui.share_tab(tab);
        }
        // Agents go on in the tab where they were, and keep the user's tab showing.
        if (is_agents || is_closed)
            && let Some(before) = before
            && self.backend.model.tab(before).is_some()
            && self.backend.model.active_tab != Some(before)
        {
            self.backend.dispatch(BrowserCommand::ActivateTab(before));
            *self.stale = true;
            self.tabs_changed();
        } else if current_owns && !is_closed {
            *self.stale = true;
            self.tabs_changed();
        }
    }

    // --- Where the cursors are -----------------------------------------------------------------

    fn point(&mut self, agent: usize, tab: TabId, item: ItemRef, rect: &PageRect) {
        let places = &mut self.runner.places;
        places.items.retain(|(of, ..)| *of != agent);
        places.items.push_back((agent, tab, item));
        let items = &mut self.backend.model.page_items;
        items.retain(|one| {
            let is_it = |(_, tab, item): &(usize, TabId, ItemRef)| {
                *tab == one.tab && element(*item) == one.element
            };
            places.items.iter().any(is_it)
        });
        self.place(tab, item, Some(rect));
    }

    /// The cursor shows where the mouse goes down, also if the item has moved since the last look.
    fn pressing(&mut self, tab: TabId, item: ItemRef, rect: &PageRect) {
        let mut places = self.runner.places.items.iter();
        if places.any(|(_, at, one)| (*at, *one) == (tab, item)) {
            self.place(tab, item, Some(rect));
        }
    }

    fn place(&mut self, tab: TabId, item: ItemRef, rect: Option<&PageRect>) {
        let element = element(item);
        let items = &mut self.backend.model.page_items;
        items.retain(|one| one.tab != tab || one.element != element);
        if let Some(&PageRect { x, y, w, h }) = rect {
            items.push(PageItem {
                tab,
                element,
                rect: Rect::new(x, y, w, h),
            });
        }
        *self.stale = true;
    }

    /// Look up where a cursor's item is now, if its page has moved. One at a time, since it can take
    /// long on a large page.
    fn look_up_places(&mut self) {
        let active = self.backend.model.active_tab;
        let places = &mut self.runner.places;
        let has_rested = places.looked.is_none_or(|at| self.now >= at + LOOK_EVERY);
        if !places.has_moved || places.waiting.is_some() || !has_rested {
            return;
        }
        places.has_moved = false;
        let next = places
            .items
            .iter()
            .position(|(_, tab, _)| Some(*tab) == active);
        let Some((agent, tab, item)) = next.and_then(|at| places.items.remove(at)) else {
            return;
        };
        places.items.push_back((agent, tab, item));
        let request = RequestId(OWN_REQUESTS + places.count);
        places.count += 1;
        places.waiting = Some((request, tab, item));
        places.looked = Some(self.now);
        self.backend
            .page_request(tab, request, PageRequest::Locate(item));
    }

    fn place_found(&mut self, request: RequestId, answer: &PageAnswer) {
        let places = &mut self.runner.places;
        let Some((_, tab, item)) = places.waiting.take_if(|(asked, ..)| *asked == request) else {
            return;
        };
        let is_known = |(_, at, one): &(usize, TabId, ItemRef)| (*at, *one) == (tab, item);
        if !places.items.iter().any(is_known) {
            return;
        }
        let rect = match answer {
            PageAnswer::Located { seen, rect } if seen.item.at == item => Some(rect.clone()),
            PageAnswer::Failed(PageFailure::Asleep | PageFailure::Gone | PageFailure::Changed) => {
                places.items.retain(|one| !is_known(one));
                None
            }
            _ => None,
        };
        self.place(tab, item, rect.as_ref());
    }
}

/// Whether a page painted by the engine is showing.
pub(super) fn page_is_live(ui: &Ui, backend: &Backend) -> bool {
    ui.scene().shows_web_page() && backend.has_live_webview()
}

/// What a problem with a model's reply says about asking once more.
const fn can_pass(problem: &Problem) -> bool {
    matches!(
        problem,
        Problem::Unreachable
            | Problem::Busy
            // Some servers refuse a call that their own model got wrong.
            | Problem::Refused(_)
            | Problem::ServerFailed(_)
            | Problem::TimedOut
            | Problem::CutOff
            | Problem::Empty
    )
}

/// The open tabs, as tasks see them.
fn tab_infos(model: &UiModel, shared: &[TabId]) -> Vec<TabInfo> {
    let tabs = model.tabs.iter().map(|tab| TabInfo {
        id: tab.id,
        title: tab.title.clone(),
        url: tab.url.clone(),
        address: tab.address,
        shared: shared.contains(&tab.id),
        loading: model.is_tab_loading(tab.id),
    });
    tabs.collect()
}

/// What the panel and the model call an item of a page.
fn element(item: ItemRef) -> String {
    format!("{}:{}", item.document, item.number)
}

/// How the panel shows what a task shows. `steps` are the labels of its steps.
fn event(shown: Shown, steps: &[String]) -> AgentEvent {
    match shown {
        Shown::Planned { agents, steps } => {
            let agents = agents.into_iter().enumerate().map(|(index, name)| Agent {
                name,
                activity: String::new(),
                cursor: match index {
                    1 => CursorStyle::Outlined,
                    2 => CursorStyle::Half,
                    _ => CursorStyle::Solid,
                },
            });
            AgentEvent::Planned {
                agents: agents.collect(),
                steps,
            }
        }
        Shown::Activity { agent, text } => AgentEvent::Activity { agent, text },
        Shown::Point {
            agent,
            tab,
            item,
            click,
            ..
        } => AgentEvent::Point {
            agent,
            tab,
            element: element(item),
            click,
        },
        Shown::Step { index, state } => AgentEvent::Step {
            index,
            label: steps.get(index).cloned().unwrap_or_default(),
            state: match state {
                StepMark::Running => StepState::Running,
                StepMark::Done => StepState::Done,
                StepMark::Flagged => StepState::Flagged,
            },
        },
        Shown::Approval {
            id,
            title,
            detail,
            confirm,
        } => AgentEvent::ApprovalNeeded(Approval {
            id,
            title,
            detail,
            confirm,
        }),
        Shown::Said(text) => AgentEvent::Said(text),
        Shown::Paused => AgentEvent::Paused,
    }
}

#[cfg(test)]
mod tests {
    use blitz_runtime::blitz_config::BlitzConfig;

    use super::*;

    const ITEM: ItemRef = ItemRef {
        document: 7,
        number: 3,
    };

    #[test]
    fn every_shown_thing_has_an_event() {
        let steps = ["Read".to_string(), "Buy".to_string()];
        let shown = Shown::Planned {
            agents: ["A", "B", "C"].map(String::from).to_vec(),
            steps: steps.to_vec(),
        };
        let AgentEvent::Planned { agents, steps: got } = event(shown, &[]) else {
            panic!("no plan");
        };
        assert_eq!(got, steps);
        let looks: Vec<CursorStyle> = agents.iter().map(|agent| agent.cursor).collect();
        assert_eq!(looks[0], CursorStyle::Solid);
        assert_eq!(
            looks[1],
            CursorStyle::Outlined,
            "two at work look different"
        );
        assert_eq!(looks[2], CursorStyle::Half, "three at work look different");

        let marks = [
            (StepMark::Running, StepState::Running),
            (StepMark::Done, StepState::Done),
            (StepMark::Flagged, StepState::Flagged),
        ];
        for (mark, state) in marks {
            let shown = Shown::Step {
                index: 1,
                state: mark,
            };
            let label = "Buy".to_string();
            let expected = AgentEvent::Step {
                index: 1,
                label,
                state,
            };
            assert_eq!(event(shown, &steps), expected);
        }

        let text = || "words".to_string();
        let shown = Shown::Activity {
            agent: 2,
            text: text(),
        };
        let expected = AgentEvent::Activity {
            agent: 2,
            text: text(),
        };
        assert_eq!(event(shown, &steps), expected);
        let shown = Shown::Approval {
            id: 9,
            title: "Send?".into(),
            detail: text(),
            confirm: "Send".into(),
        };
        let expected = AgentEvent::ApprovalNeeded(Approval {
            id: 9,
            title: "Send?".into(),
            detail: text(),
            confirm: "Send".into(),
        });
        assert_eq!(event(shown, &steps), expected);
        assert_eq!(event(Shown::Said(text()), &steps), AgentEvent::Said(text()));
        assert_eq!(event(Shown::Paused, &steps), AgentEvent::Paused);
    }

    #[test]
    fn only_shared_tabs_are_marked_shared() {
        let storage = crate::backend::in_memory();
        let mut backend = Backend::with(BlitzConfig::default(), storage, None);
        backend.open_new_tab();
        backend.open_new_tab();
        let ids: Vec<TabId> = backend.model.tabs.iter().map(|tab| tab.id).collect();
        assert_eq!(ids.len(), 2);
        // One that is closed by now does no harm.
        let infos = tab_infos(&backend.model, &[ids[1], TabId(99)]);
        let shared: Vec<(TabId, bool)> = infos.iter().map(|tab| (tab.id, tab.shared)).collect();
        assert_eq!(shared, [(ids[0], false), (ids[1], true)]);
        for (info, tab) in infos.iter().zip(&backend.model.tabs) {
            assert_eq!((info.address, &info.url), (tab.address, &tab.url));
        }
    }

    #[test]
    fn an_item_is_named_the_same_in_the_event_and_the_model() {
        let shown = Shown::Point {
            agent: 0,
            tab: TabId(1),
            item: ITEM,
            rect: PageRect {
                x: 1.0,
                y: 2.0,
                w: 3.0,
                h: 4.0,
            },
            click: true,
        };
        let expected = AgentEvent::Point {
            agent: 0,
            tab: TabId(1),
            element: element(ITEM),
            click: true,
        };
        assert_eq!(event(shown, &[]), expected);
        let other = ItemRef {
            document: 73,
            number: 0,
        };
        assert_ne!(element(ITEM), element(other));
    }
}
