//! What agents do between two actions: their models are asked, and their calls are run.

use std::fmt::Write as _;
use std::time::Instant;

use blitz_core::page::PageRequest;
use blitz_core::{AddressState, TabId};
use serde_json::Value;

use super::{
    Call, Look, MAX_CALLS, MAX_FAILURES, MAX_RESULT, MAX_SAID, MAX_WHY, Output, PAGE_PATIENCE,
    Poll, Question, RETRY_AFTER, Roam, Shown, State, Task, Went, late, new_request, out_of_reach,
    settles,
};
use crate::card::quoted;
use crate::rules::{asks_for_secret, shown, shown_lines};
use crate::talk::{Text, tab_line};
use crate::tools::{StepMark, Tool, definitions, parse};
use crate::turn::{Turn, Work};

/// Why an agent's words were kept from the person.
const NO_SECRETS: &str = "never ask the user for passwords, card details, security codes, PINs, \
    one-time codes, or API keys in chat, because replies are sent to the model. If the user needs \
    to enter one on the page, tell them to type it directly into the page (not in chat) using \
    finish, or continue without asking here.";

impl Task {
    pub(super) fn move_agent(&mut self, index: usize, now: Instant) -> bool {
        let is_paused = self.is_paused;
        let Some(agent) = self.agents.get_mut(index) else {
            return false;
        };
        match &mut agent.state {
            State::Ready if !is_paused => {
                if let Some((id, call)) = agent.calls.pop_front() {
                    self.run(index, id, &call, now);
                } else {
                    self.ask(index, false);
                }
                true
            }
            State::Retrying { at } if !is_paused && now >= *at => {
                self.ask(index, true);
                true
            }
            State::Looking { until, .. } if now >= *until => {
                self.answer(index, Went::Failed, &late(), None);
                true
            }
            State::Awaiting {
                tab,
                text,
                gone,
                look,
                until,
            } => {
                if now >= *until {
                    let what = if *gone { "still there" } else { "not there" };
                    let text = format!("{} is {what} after 15 seconds.", quoted(text, MAX_WHY));
                    self.answer(index, Went::Failed, &Text::ours(text), None);
                    return true;
                }
                let Poll::At(at) = *look else {
                    return false;
                };
                if now < at {
                    return false;
                }
                let request = new_request();
                *look = Poll::Sent(request);
                let (tab, what) = (*tab, PageRequest::Find(text.clone()));
                self.out.push(Output::Page { tab, request, what });
                true
            }
            State::Loading { tab, quiet, until } => {
                let is_late = now >= *until;
                let is_settled = settles(&self.tabs, *tab, quiet, now);
                if is_settled {
                    self.answer(index, Went::Read, &Text::ours("The page has loaded."), None);
                } else if is_late {
                    self.answer(index, Went::Failed, &late(), None);
                }
                is_settled || is_late
            }
            _ => false,
        }
    }

    /// Ask an agent's model for its next reply.
    fn ask(&mut self, index: usize, again: bool) {
        let Some(agent) = self.agents.get_mut(index) else {
            return;
        };
        if agent.asked >= agent.allowed {
            agent.state = State::Spent;
            self.questions.push_back(Question::Replies(index));
            return;
        }
        agent.asked += 1;
        agent.state = State::Thinking { again };
        agent.is_stale = false;
        agent.went_wrong = false;
        let messages = agent.talk.messages();
        let tab = agent.tab;
        self.show_activity(index, "Thinking");
        self.roam(index, tab, Roam::Thinking);
        self.out.push(Output::Ask {
            agent: index,
            messages,
            tools: offered(),
        });
    }

    pub(super) fn replied(&mut self, index: usize, text: &str, mut calls: Vec<Call>) {
        let Some(agent) = self.agents.get_mut(index) else {
            return;
        };
        if !matches!(agent.state, State::Thinking { .. }) || self.is_over {
            return;
        }
        agent.state = State::Ready;
        let left_out = calls.len().saturating_sub(MAX_CALLS);
        calls.truncate(MAX_CALLS);
        let ids = agent.talk.replied(text, &calls);
        agent.calls = ids.into_iter().zip(calls).collect();
        if left_out > 0 {
            agent.talk.note(
                &Text::ours(format!(
                    "Only the first {MAX_CALLS} of your calls were taken. The other {left_out} did \
                     nothing."
                )),
                None,
            );
        }
        let line = shown(text, MAX_SAID);
        if !agent.calls.is_empty() {
            agent.said_nothing = false;
        } else if agent.said_nothing {
            // Twice only words: that is all it has to say.
            let result = if line.is_empty() {
                "Stopped: it gave no answer.".to_string()
            } else {
                shown_lines(text, MAX_RESULT)
            };
            self.end(index, result, false);
            return;
        } else {
            agent.said_nothing = true;
            agent.talk.note(
                &Text::ours(
                    "Go on with a tool. If the job is done or can't be done, call finish with the \
                     result.",
                ),
                None,
            );
        }
        if line.is_empty() {
            return;
        }
        if asks_for_secret(text) {
            agent.talk.note(
                &Text::ours(format!("Not shown to the user: {NO_SECRETS}")),
                None,
            );
            return;
        }
        let line = format!("{} says: {line}", agent.name);
        self.out.push(Output::Show(Shown::Said(line)));
    }

    pub(super) fn reply_failed(&mut self, index: usize, why: &str, again: bool, now: Instant) {
        let Some(agent) = self.agents.get_mut(index) else {
            return;
        };
        let State::Thinking { again: is_second } = agent.state else {
            return;
        };
        if again && !is_second {
            agent.state = State::Retrying {
                at: now + RETRY_AFTER,
            };
            return;
        }
        let why = shown(why, MAX_WHY);
        self.end(
            index,
            format!("Stopped: the model gave no reply. {why}"),
            false,
        );
    }

    /// End an agent's job, freeing any turn, queue entries, or pending reply card it holds.
    pub(super) fn end(&mut self, index: usize, result: String, is_done: bool) {
        let Some(agent) = self.agents.get_mut(index) else {
            return;
        };
        agent.state = State::Ended;
        agent.calls.clear();
        agent.running = None;
        let activity = if is_done {
            "Done".to_string()
        } else if result.starts_with("Stopped: ") {
            shown(&result, 120)
        } else {
            "Not finished".to_string()
        };
        agent.result = (result, is_done);
        self.queue.retain(|turn| turn.agent != index);
        if self
            .turn
            .as_ref()
            .is_some_and(|turn| turn.agent == index && !turn.has_acted())
        {
            self.turn = None;
            self.forget_act();
        }
        self.drop_replies_question(index);
        self.show_activity(index, &activity);
        self.out.push(Output::Show(Shown::Left { agent: index }));
    }

    /// Run a call. It ends in [`Task::answer`], now or later.
    fn run(&mut self, index: usize, id: String, call: &Call, now: Instant) {
        let Some(agent) = self.agents.get_mut(index) else {
            return;
        };
        let tool = parse(&call.name, &call.arguments);
        agent.running = Some((id, attempt(&call.name, tool.as_ref().ok())));
        let tool = match tool {
            Ok(tool) => tool,
            Err(why) => return self.answer(index, Went::Failed, &Text::ours(why), None),
        };
        let own = agent.tab;
        let work = match tool {
            Tool::ReadPage { tab, from } => {
                let (tab, look) = (tab.unwrap_or(own), Look::Read { from });
                return self.look(index, tab, PageRequest::Read { from }, look, now);
            }
            Tool::Find { tab, text } => {
                let tab = tab.unwrap_or(own);
                return self.look(index, tab, PageRequest::Find(text), Look::Find, now);
            }
            Tool::WaitFor { text, gone } => return self.wait(index, text, gone, now),
            Tool::ListTabs => {
                let text = self.list_tabs(own);
                return self.answer(index, Went::Read, &text, None);
            }
            Tool::UpdateStep { step, state } => return self.mark(index, step, state),
            Tool::AskUser(question) => return self.ask_user(index, &question),
            Tool::Finish { result, done } => {
                if agent.went_wrong {
                    let text = "An earlier call of this reply didn't work, so the result may be \
                                different. Look at it, then call finish on its own.";
                    // It isn't the call that is wrong.
                    return self.answer(index, Went::Dropped, &Text::ours(text), None);
                }
                return self.end(index, shown_lines(&result, MAX_RESULT), done);
            }
            tool => Work::of(tool),
        };
        self.queue_up(index, work);
    }

    /// Queue an action.
    fn queue_up(&mut self, index: usize, work: Result<Work, String>) {
        let Some(agent) = self.agents.get_mut(index) else {
            return;
        };
        let work = match work {
            _ if agent.is_stale => {
                let text = "Not done: the user has taken over since you asked for it. Read the \
                            page again first.";
                return self.answer(index, Went::Dropped, &Text::ours(text), None);
            }
            Ok(work) => work,
            Err(why) => return self.answer(index, Went::Failed, &Text::ours(why), None),
        };
        let tab = agent.tab;
        let document = agent
            .read
            .filter(|(read, _)| *read == tab)
            .map(|(_, document)| document);
        if work.needs_items() && document.is_none() {
            let text = format!(
                "You haven't read the page in tab {}, where you work, since it last changed. Call \
                 read_page first: its numbers are the ones that count.",
                tab.0
            );
            return self.answer(index, Went::Failed, &Text::ours(text), None);
        }
        if !self.is_shared(tab) {
            return self.answer(index, Went::Failed, &out_of_reach(tab), None);
        }
        if let Some(agent) = self.agents.get_mut(index) {
            agent.state = State::Acting;
        }
        self.queue
            .push_back(Turn::new(index, tab, document.unwrap_or_default(), work));
        if self.turn.is_some() || self.has_card() || self.queue.len() > 1 {
            self.show_activity(index, "Waiting for its turn");
        }
    }

    fn look(&mut self, index: usize, tab: TabId, what: PageRequest, look: Look, now: Instant) {
        if !self.is_shared(tab) {
            return self.answer(index, Went::Failed, &out_of_reach(tab), None);
        }
        let request = new_request();
        let title = shown(self.info(tab).map_or("", |tab| &tab.title), 60);
        if let Some(agent) = self.agents.get_mut(index) {
            agent.state = State::Looking {
                tab,
                request,
                look,
                until: now + PAGE_PATIENCE,
            };
        }
        let title = if title.is_empty() { "a page" } else { &title };
        self.show_activity(index, &format!("Reading {title}"));
        self.roam(index, tab, Roam::Reading);
        self.out.push(Output::Page { tab, request, what });
    }

    fn wait(&mut self, index: usize, text: Option<String>, gone: bool, now: Instant) {
        let Some(tab) = self.agents.get(index).map(|agent| agent.tab) else {
            return;
        };
        if !self.is_shared(tab) {
            return self.answer(index, Went::Failed, &out_of_reach(tab), None);
        }
        let until = now + PAGE_PATIENCE;
        let state = match text {
            Some(text) => State::Awaiting {
                tab,
                text,
                gone,
                look: Poll::At(now),
                until,
            },
            None => State::Loading {
                tab,
                quiet: None,
                until,
            },
        };
        if let Some(agent) = self.agents.get_mut(index) {
            agent.state = state;
        }
        self.show_activity(index, "Waiting for the page");
    }

    fn list_tabs(&self, own: TabId) -> Text {
        let mut ours = String::from("These are the numbers of the tabs you may use.");
        let mut page = Vec::new();
        for tab in self.tabs.iter().filter(|tab| tab.shared).take(50) {
            let id = tab.id.0;
            let url = match tab.address {
                AddressState::Doubtful => "",
                AddressState::Confirmed | AddressState::Requested => &tab.url,
            };
            page.push(format!("Tab {id}: {}", tab_line(&tab.title, url)));
            if tab.loading || tab.address == AddressState::Requested {
                let _ = write!(ours, " Tab {id} is loading.");
            }
            if tab.id == own {
                let _ = write!(ours, " You work in tab {id}.");
            }
        }
        if page.is_empty() {
            return Text::ours("No tab is shared with you any more. Call finish.");
        }
        Text::new(ours, page.join("\n"))
    }

    fn mark(&mut self, index: usize, step: usize, state: StepMark) {
        let count = self.steps.len();
        let Some((_, mark)) = self.steps.get_mut(step) else {
            let text = match count {
                0 => "The plan has no steps to mark.".to_string(),
                count => format!("The plan has only {count} steps."),
            };
            return self.answer(index, Went::Failed, &Text::ours(text), None);
        };
        *mark = Some(state);
        self.out
            .push(Output::Show(Shown::Step { index: step, state }));
        self.answer(index, Went::Read, &Text::ours("Marked."), None);
    }

    fn ask_user(&mut self, index: usize, question: &str) {
        let cleaned = shown(question, MAX_SAID);
        if cleaned.is_empty() {
            return self.answer(
                index,
                Went::Failed,
                &Text::ours("Not asked: the question is empty."),
                None,
            );
        }
        if asks_for_secret(question) {
            let text = Text::ours(format!("Not asked: {NO_SECRETS}"));
            return self.answer(index, Went::Failed, &text, None);
        }
        let Some(agent) = self.agents.get_mut(index) else {
            return;
        };
        let name = agent.name.clone();
        let said = format!("{name} asks: {cleaned}");
        agent.state = State::AskingUser(cleaned);
        self.show_activity(index, "Waiting for your answer");
        self.out.push(Output::Show(Shown::Said(said)));
    }

    /// Give an agent the outcome of its running call. `about` is the tab that `text` tells of.
    pub(crate) fn answer(&mut self, index: usize, went: Went, text: &Text, about: Option<TabId>) {
        let Some(agent) = self.agents.get_mut(index) else {
            return;
        };
        let Some((id, call)) = agent.running.take() else {
            return;
        };
        agent.talk.answer(id, text, about);
        agent.state = State::Ready;
        match went {
            Went::Read => {}
            Went::Acted => agent.failed = (String::new(), 0),
            Went::Dropped => agent.went_wrong = true,
            Went::Failed => {
                agent.went_wrong = true;
                if agent.failed.0 == call {
                    agent.failed.1 += 1;
                } else {
                    agent.failed = (call, 1);
                }
                if agent.failed.1 >= MAX_FAILURES {
                    let why = shown(&text.ours, MAX_WHY);
                    let result =
                        format!("Stopped: the same action failed {MAX_FAILURES} times. {why}");
                    self.end(index, result, false);
                }
            }
        }
    }

    pub(crate) fn roam(&mut self, agent: usize, tab: TabId, how: Roam) {
        self.out.push(Output::Show(Shown::Roam { agent, tab, how }));
    }

    pub(crate) fn show_activity(&mut self, index: usize, text: &str) {
        if let Some(agent) = self.agents.get_mut(index)
            && agent.activity != text
        {
            agent.activity = text.to_string();
            self.out.push(Output::Show(Shown::Activity {
                agent: index,
                text: text.to_string(),
            }));
        }
    }

    /// Tell every other active agent that read `tab` (and hasn't been notified since) that
    /// another agent changed the page.
    pub(crate) fn notify_page_changed(&mut self, actor: usize, tab: TabId) {
        let notice = Text::ours("Another agent changed this page. Read it again before acting.");
        for (index, agent) in self.agents.iter_mut().enumerate() {
            if index == actor || matches!(agent.state, State::Ended) {
                continue;
            }
            if agent.read_tabs.remove(&tab) {
                agent.talk.note(&notice, Some(tab));
            }
        }
    }
}

/// What a call tries to do, which is the same in other words: the same tool on the same items, with
/// the same option or key, or else with the same arguments.
fn attempt(name: &str, tool: Option<&Tool>) -> String {
    let item = match tool {
        None => return name.to_string(),
        Some(Tool::FillForm(entries)) => {
            let items: Vec<u32> = entries.iter().map(|entry| entry.item).collect();
            return format!("{name} {items:?}");
        }
        Some(Tool::Choose { item, option, .. }) => {
            return format!("{name} {item} {:?}", option.trim());
        }
        Some(Tool::PressKey { item, key, .. }) => return format!("{name} {item} {key:?}"),
        Some(
            Tool::Click { item, .. }
            | Tool::Type { item, .. }
            | Tool::Scroll {
                item: Some(item), ..
            },
        ) => item,
        Some(tool) => return format!("{tool:?}"),
    };
    format!("{name} {item}")
}

/// The definitions of the tools that agents are given.
fn offered() -> Vec<Value> {
    definitions()
}
