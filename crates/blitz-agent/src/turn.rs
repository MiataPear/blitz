//! One action, from an agent's call to the page and back.
//!
//! An action on an item is located, judged, shown and only then done: `Locate`, the rules,
//! [`Shown::Point`], a moment for the cursor to travel, `Guard`, `Act`. Then the page settles and is
//! read again, and the agent hears what changed. Whatever interrupts it before `Act` sends it back to
//! the beginning, so nothing is done that wasn't looked at just before.

use std::time::{Duration, Instant};

use blitz_core::AddressState;
use blitz_core::TabId;
use blitz_core::page::{
    ItemRef, PageAction, PageAnswer, PageFailure, PageReading, PageRect, PageRequest, RequestId,
    Seen,
};

use crate::card::{self, Words};
use crate::rules::{Reason, Verdict, on_address, on_item_on_page, shown};
use crate::talk::{Text, changed};
use crate::task::{
    ActQuestion, Browse, MAX_GUARDS, Output, PAGE_PATIENCE, QUIET, Question, Shown, Task, Went,
    failure, new_request, out_of_reach, settles,
};
use crate::tools::{Tool, Travel};

/// How long the cursor travels to an item before the agent acts on it.
const TRAVEL: Duration = Duration::from_millis(600);
/// How long after an approved act a form can be the one that was approved.
const COVERS: Duration = Duration::from_secs(3);
/// Most things a page does meanwhile that the agent is told of.
const MAX_NOTES: usize = 10;

/// What an agent wants done.
#[derive(Debug)]
pub(crate) enum Work {
    /// On items, one after the other: their numbers, and whether the agent calls it consequential.
    Items(Vec<(u32, PageAction, bool)>),
    Scroll(f32),
    Open(String),
    Travel(Travel),
    OpenTab(String),
    SwitchTab(TabId),
    CloseTab(TabId),
}

impl Work {
    /// The error is for the model.
    pub fn of(tool: Tool) -> Result<Self, String> {
        let one = |item, action, says| Ok(Self::Items(vec![(item, action, says)]));
        match tool {
            Tool::Click {
                item,
                consequential,
            } => one(item, PageAction::Click, consequential),
            Tool::Type {
                item,
                text,
                replace,
            } => one(item, PageAction::Type { text, replace }, false),
            Tool::FillForm(entries) => Ok(Self::Items(
                entries
                    .into_iter()
                    .map(|entry| {
                        let (text, replace) = (entry.text, true);
                        (entry.item, PageAction::Type { text, replace }, false)
                    })
                    .collect(),
            )),
            Tool::Choose {
                item,
                option,
                consequential,
            } => one(item, PageAction::Choose(option), consequential),
            Tool::PressKey {
                item,
                key,
                consequential,
            } => one(item, PageAction::Press(key), consequential),
            Tool::Scroll {
                item: Some(item),
                down,
            } => one(item, PageAction::Scroll { down }, false),
            Tool::Scroll { item: None, down } => Ok(Self::Scroll(down)),
            Tool::OpenAddress(url) => Ok(Self::Open(url)),
            Tool::History(how) => Ok(Self::Travel(how)),
            Tool::OpenTab(url) => Ok(Self::OpenTab(url)),
            Tool::SwitchTab(tab) => Ok(Self::SwitchTab(tab)),
            Tool::CloseTab(tab) => Ok(Self::CloseTab(tab)),
            _ => Err("This tool isn't available.".to_string()),
        }
    }

    pub const fn needs_items(&self) -> bool {
        matches!(self, Self::Items(_))
    }
}

/// One OK covers one action by one agent.
#[derive(Debug, Clone)]
struct OkGrant {
    #[allow(dead_code)] // Retained for auditability of which card issued this grant.
    card: u64,
    agent: usize,
    action: PageAction,
    seen: Seen,
    reason: Reason,
}

/// One thing to do to one item.
#[derive(Debug)]
struct Deed {
    at: ItemRef,
    action: PageAction,
    says: bool,
    /// The person's OK, bound to `(card, agent, action, seen)`. It is used up by the act.
    ok: Option<OkGrant>,
}

#[derive(Debug)]
enum Kind {
    Items(Vec<Deed>),
    Scroll(f32),
    Open(String),
    Travel(Travel),
    OpenTab(String),
    SwitchTab(TabId),
    CloseTab(TabId),
}

#[derive(Debug)]
enum Phase {
    /// Until the tab can be acted in.
    Start,
    Locating {
        request: RequestId,
    },
    /// Its question waits for the person.
    Asking {
        reason: Reason,
        seen: Option<Seen>,
        again: bool,
    },
    /// The cursor is on its way.
    Pointing {
        seen: Seen,
        at: Instant,
    },
    /// Waiting for `Input::Tabs` to report the new tab created by `Browse::NewTab`.
    OpeningTab,
    Acting {
        request: RequestId,
        until: Instant,
    },
    Settling {
        quiet: Option<Instant>,
        until: Instant,
    },
    Rereading {
        request: RequestId,
        until: Instant,
    },
}

/// The action that is happening, or one that waits in the queue.
#[derive(Debug)]
#[allow(clippy::struct_excessive_bools)]
pub(crate) struct Turn {
    pub agent: usize,
    pub tab: TabId,
    /// When it ends if the deed at hand hasn't reached the page. Only the person's answer to a card
    /// moves it, and a deed that is done: whatever a page does, it can't.
    act_by: Option<Instant>,
    /// Until when the person's OK for the act counts for the form that it sends.
    pub covers_until: Option<Instant>,
    /// The person paused after its act, so nothing more is done.
    pub is_stopped: bool,
    /// Its tab was asked for once already.
    has_switched: bool,
    kind: Kind,
    /// The deed at hand.
    at: usize,
    /// Every deed has been judged, so the first may happen.
    is_judged: bool,
    done: usize,
    phase: Phase,
    /// What the agent will hear.
    heard: Text,
    notes: usize,
    has_failed: bool,
}

impl Turn {
    pub fn new(agent: usize, tab: TabId, document: u64, work: Work) -> Self {
        let kind = match work {
            Work::Items(items) => Kind::Items(
                items
                    .into_iter()
                    .map(|(number, action, says)| Deed {
                        at: ItemRef { document, number },
                        action,
                        says,
                        ok: None,
                    })
                    .collect(),
            ),
            Work::Scroll(down) => Kind::Scroll(down),
            Work::Open(url) => Kind::Open(url),
            Work::Travel(how) => Kind::Travel(how),
            Work::OpenTab(url) => Kind::OpenTab(url),
            Work::SwitchTab(tab) => Kind::SwitchTab(tab),
            Work::CloseTab(tab) => Kind::CloseTab(tab),
        };
        Self {
            agent,
            tab,
            act_by: None,
            covers_until: None,
            is_stopped: false,
            has_switched: false,
            kind,
            at: 0,
            is_judged: false,
            done: 0,
            phase: Phase::Start,
            heard: Text::default(),
            notes: 0,
            has_failed: false,
        }
    }

    fn deed(&self) -> Option<&Deed> {
        match &self.kind {
            Kind::Items(deeds) => deeds.get(self.at),
            _ => None,
        }
    }

    fn deed_mut(&mut self) -> Option<&mut Deed> {
        match &mut self.kind {
            Kind::Items(deeds) => deeds.get_mut(self.at),
            _ => None,
        }
    }

    const fn count(&self) -> usize {
        match &self.kind {
            Kind::Items(deeds) => deeds.len(),
            _ => 1,
        }
    }

    pub fn waits_for(&self, asked: RequestId) -> bool {
        matches!(self.phase, Phase::Locating { request, .. } | Phase::Acting { request, .. }
            | Phase::Rereading { request, .. } if request == asked)
    }

    /// Whether the deed at hand may have reached the page.
    pub const fn has_acted(&self) -> bool {
        matches!(
            self.phase,
            Phase::OpeningTab
                | Phase::Acting { .. }
                | Phase::Settling { .. }
                | Phase::Rereading { .. }
        )
    }

    /// Stand still while the person is asked about something else.
    pub fn hold(&mut self) {
        if !self.has_acted() && !matches!(self.phase, Phase::Asking { .. }) {
            self.phase = Phase::Start;
        }
    }

    /// Look anew whether the page is at rest, after a card that went away by itself. The time that
    /// it took isn't given back, or a page could go on with such cards for ever.
    pub fn looks_anew(&mut self) {
        if let Phase::Settling { quiet, .. } = &mut self.phase {
            *quiet = None;
        }
    }

    /// Whether its time is up. It isn't while the question of its own deed waits for the person.
    fn is_late(&self, now: Instant) -> bool {
        match self.phase {
            Phase::Start | Phase::Locating { .. } | Phase::Pointing { .. } | Phase::OpeningTab => {
                self.act_by.is_some_and(|until| now >= until)
            }
            Phase::Asking { .. } => false,
            Phase::Acting { until, .. }
            | Phase::Settling { until, .. }
            | Phase::Rereading { until, .. } => now >= until,
        }
    }

    /// The act is over, so the form that it sends has to come soon.
    fn covers_no_longer_than(&mut self, until: Instant) {
        self.covers_until = self.covers_until.map(|old| old.min(until));
    }

    /// Give the page its whole time again, after it had to wait for the person.
    pub fn starts_waiting_anew(&mut self, now: Instant) {
        self.act_by = None;
        match &mut self.phase {
            Phase::Settling { quiet, until } => {
                *quiet = None;
                *until = now + PAGE_PATIENCE;
            }
            Phase::Acting { until, .. } | Phase::Rereading { until, .. } => {
                *until = now + PAGE_PATIENCE;
            }
            Phase::Start
            | Phase::Locating { .. }
            | Phase::Asking { .. }
            | Phase::Pointing { .. }
            | Phase::OpeningTab => {}
        }
    }

    pub fn wakes_at(&self) -> Option<Instant> {
        match &self.phase {
            Phase::Start | Phase::Locating { .. } | Phase::OpeningTab => self.act_by,
            Phase::Asking { .. } => None,
            Phase::Pointing { at, .. } => Some(*at),
            Phase::Settling { quiet, until } => {
                Some(quiet.map_or(*until, |quiet| *until.min(&(quiet + QUIET))))
            }
            Phase::Acting { until, .. } | Phase::Rereading { until, .. } => Some(*until),
        }
    }

    /// Something else to tell the agent.
    pub fn note(&mut self, text: &Text) {
        if self.notes < MAX_NOTES {
            self.notes += 1;
            self.heard.add(text);
        }
    }

    /// What there is to tell if it ends here.
    pub fn so_far(&self) -> Text {
        let mut text = Text::default();
        let count = self.count();
        if count > 1 {
            text.add(&Text::ours(format!(
                "{} of {count} fields were filled.",
                self.done
            )));
        }
        text.add(&self.heard);
        text
    }
}

impl Task {
    /// End what the turn waits for, if its time is up. Before the next card shows: a page that
    /// always has another would keep the turn from its end.
    pub(crate) fn end_late(&mut self, now: Instant) -> bool {
        let Some(turn) = self.turn.as_mut().filter(|turn| turn.is_late(now)) else {
            return false;
        };
        if matches!(turn.phase, Phase::Pointing { .. }) {
            turn.phase = Phase::Start;
        }
        self.move_turn(now)
    }

    /// Take the next step of the action at hand, or begin the next action.
    pub(crate) fn move_turn(&mut self, now: Instant) -> bool {
        // While the person is asked, nobody touches the page.
        if self.has_card() || self.is_closing {
            return false;
        }
        let Some(turn) = &mut self.turn else {
            if self.is_paused {
                return false;
            }
            self.turn = self.queue.pop_front();
            return self.turn.is_some();
        };
        let (tab, agent) = (turn.tab, turn.agent);
        let is_start = matches!(turn.phase, Phase::Start);
        let is_tab_tool = matches!(
            turn.kind,
            Kind::OpenTab(_) | Kind::SwitchTab(_) | Kind::CloseTab(_)
        );
        if is_start && is_tab_tool {
            return self.move_tab_turn(now);
        }
        let has_switched = turn.has_switched;
        if is_start && let Some(title) = self.hidden_title(tab) {
            if self.user_moved_away || !self.agents_moved {
                let what = format!("Waiting for you to return to {title}");
                return self.wait_for_person(agent, &what);
            }
            if !has_switched {
                return self.bring_tab_back(agent, tab, now);
            }
            // It didn't come, so the time of the act runs out.
        }
        let can_act = self.can_act(tab);
        let Some(turn) = &mut self.turn else {
            return false;
        };
        turn.act_by.get_or_insert(now + PAGE_PATIENCE);
        let is_late = turn.is_late(now);
        match &mut turn.phase {
            Phase::Start if is_late => {
                let text = if can_act {
                    "Not done: for 15 seconds the page kept asking for other things."
                } else {
                    "Not done: for 15 seconds the tab wasn't showing, or its page wasn't in place."
                };
                self.fail(&Text::ours(text));
                true
            }
            Phase::Start if can_act => {
                self.begin(now);
                true
            }
            Phase::Locating { .. } if is_late => {
                self.fail(&Text::ours("Not done: the page gave no answer."));
                true
            }
            Phase::Pointing { at, .. } if now >= *at => {
                self.act(now);
                true
            }
            Phase::Acting { until, .. } if now >= *until => {
                self.act_failed(&PageFailure::NotReady, now);
                true
            }
            Phase::OpeningTab if is_late => {
                self.opening_tab = None;
                self.fail(&Text::ours("Not done: the new tab didn't open."));
                true
            }
            Phase::Settling { quiet, .. } => {
                let is_settled = settles(&self.tabs, tab, quiet, now);
                if !is_settled && !is_late {
                    return false;
                }
                if !is_settled {
                    turn.note(&Text::ours("The page still wasn't ready after 15 seconds."));
                }
                let request = new_request();
                turn.phase = Phase::Rereading {
                    request,
                    until: now + PAGE_PATIENCE,
                };
                let what = PageRequest::Read { from: 0 };
                self.out.push(Output::Page { tab, request, what });
                true
            }
            Phase::Rereading { until, .. } if now >= *until => {
                self.finish_turn(None);
                true
            }
            _ => false,
        }
    }

    /// Show the tab of the turn again, after agents have worked in another.
    fn bring_tab_back(&mut self, agent: usize, tab: TabId, now: Instant) -> bool {
        let Some(turn) = &mut self.turn else {
            return false;
        };
        if self.is_typing {
            turn.act_by = None;
            return self.wait_for_person(agent, "Waiting for you to finish typing");
        }
        turn.has_switched = true;
        turn.act_by = Some(now + PAGE_PATIENCE);
        self.switching_to = Some(tab);
        self.show_activity(agent, "Switching tab");
        self.out.push(Output::Browse(Browse::Switch(tab)));
        true
    }

    /// Say what the turn waits for, unless another can go first. Gives whether one can.
    fn wait_for_person(&mut self, agent: usize, what: &str) -> bool {
        // Neither the time that people take is the turn's, nor that of another that goes first.
        if let Some(turn) = &mut self.turn {
            turn.act_by = None;
        }
        self.show_activity(agent, what);
        self.let_showing_tab_go_first()
    }

    /// Whether a turn that waits in the queue would only wait for the person too.
    fn would_wait(&self, turn: &Turn) -> bool {
        let is_free = !self.is_typing && !self.user_moved_away;
        match turn.kind {
            Kind::OpenTab(_) => !is_free,
            Kind::SwitchTab(target) => !is_free && self.active != Some(target),
            Kind::CloseTab(target) => self.is_typing && self.active == Some(target),
            _ => false,
        }
    }

    /// Put a turn that waits for the person behind one that can go on without them, if nothing of
    /// it is done.
    fn let_showing_tab_go_first(&mut self) -> bool {
        let is_new = self
            .turn
            .as_ref()
            .is_some_and(|turn| turn.done == 0 && turn.deed().is_none_or(|deed| deed.ok.is_none()));
        if !is_new || self.is_paused {
            return false;
        }
        let active = self.active;
        let Some(next) = self.queue.iter().position(|turn| {
            let needs_no_tab = match turn.kind {
                Kind::SwitchTab(target) => active == Some(target),
                Kind::CloseTab(_) => true,
                _ => false,
            };
            (needs_no_tab || Some(turn.tab) == active) && !self.would_wait(turn)
        }) else {
            return false;
        };
        let next = self.queue.remove(next);
        let waiting = std::mem::replace(&mut self.turn, next);
        if let Some(waiting) = waiting {
            self.queue.push_front(waiting);
        }
        true
    }

    fn move_tab_turn(&mut self, now: Instant) -> bool {
        enum TabOp {
            Open(String),
            Switch(TabId),
            Close(TabId),
        }
        let Some(turn) = self.turn.as_ref() else {
            return false;
        };
        let agent = turn.agent;
        let op = match &turn.kind {
            Kind::OpenTab(url) => TabOp::Open(url.clone()),
            Kind::SwitchTab(target) => TabOp::Switch(*target),
            Kind::CloseTab(target) => TabOp::Close(*target),
            _ => return false,
        };
        match op {
            TabOp::Close(target) => self.close_tab(agent, target, now),
            TabOp::Switch(target) => self.switch_tab_turn(agent, target, now),
            TabOp::Open(url) => self.open_tab_turn(agent, url, now),
        }
    }

    /// What a tool that changes the tab that shows has to wait for.
    fn before_changing_tab(&self) -> Option<String> {
        if self.is_typing {
            return Some("Waiting for you to finish typing".to_string());
        }
        if !self.user_moved_away {
            return None;
        }
        // The tab of the agent can be another, or even the one that shows.
        let title = self
            .expected_active
            .and_then(|tab| self.info(tab))
            .map(|tab| shown(&tab.title, 60))
            .filter(|title| !title.is_empty());
        let title = title.as_deref().unwrap_or("the tab you left");
        Some(format!("Waiting for you to return to {title}"))
    }

    fn switch_tab_turn(&mut self, agent: usize, target: TabId, now: Instant) -> bool {
        if !self.is_shared(target) {
            self.fail(&out_of_reach(target));
            return true;
        }
        if self.active == Some(target) {
            // Do not clear `user_moved_away` here: only the user returning to `expected_active`
            // or pressing Resume clears it.
            if let Some(a) = self.agents.get_mut(agent) {
                a.tab = target;
            }
            if let Some(turn) = self.turn.take() {
                let text = Text::ours(format!("You are now working in tab {}.", target.0));
                self.answer(turn.agent, Went::Acted, &text, None);
            }
            return true;
        }
        if let Some(what) = self.before_changing_tab() {
            return self.wait_for_person(agent, &what);
        }
        self.switching_to = Some(target);
        if let Some(a) = self.agents.get_mut(agent) {
            a.tab = target;
        }
        if let Some(turn) = &mut self.turn {
            turn.tab = target;
            turn.tell_first(&Text::ours(format!(
                "Switched to tab {}. Read it before acting.",
                target.0
            )));
            turn.settle(now);
        }
        self.show_activity(agent, "Switching tab");
        self.out.push(Output::Browse(Browse::Switch(target)));
        true
    }

    fn open_tab_turn(&mut self, agent: usize, url: String, now: Instant) -> bool {
        match on_address(&url, &self.known) {
            Verdict::Refuse(why) => {
                self.fail(&Text::ours(why));
                return true;
            }
            Verdict::Ask(reason) => {
                self.ask_first(reason, None, false);
                return true;
            }
            Verdict::Allow => {}
        }
        if self.guards.len() >= MAX_GUARDS {
            self.fail(&Text::ours(
                "Too many tabs are open. Close one with close_tab first.",
            ));
            return true;
        }
        if let Some(what) = self.before_changing_tab() {
            return self.wait_for_person(agent, &what);
        }
        let before_ids = self.tabs.iter().map(|t| t.id).collect();
        self.opening_tab = Some((agent, before_ids));
        if let Some(turn) = &mut self.turn {
            turn.act_by = Some(now + PAGE_PATIENCE);
            turn.phase = Phase::OpeningTab;
        }
        self.show_activity(agent, "Opening a new tab");
        self.out.push(Output::Browse(Browse::NewTab(url)));
        true
    }

    fn close_tab(&mut self, agent: usize, target: TabId, now: Instant) -> bool {
        if !self.owned_tabs.contains(&target) {
            let text = format!(
                "You can't close tab {}: you can only close tabs that you opened. The user's own \
                 tabs can't be closed.",
                target.0
            );
            self.fail(&Text::ours(text));
            return true;
        }
        if self.info(target).is_none() {
            self.fail(&Text::ours(format!("Tab {} is already closed.", target.0)));
            return true;
        }
        if self.active == Some(target) && self.is_typing {
            return self.wait_for_person(agent, "Waiting for you to finish typing");
        }
        self.refuse_about(target, now);
        self.owned_tabs.remove(&target);
        self.forget_tab_data(target);
        // Close the tab BEFORE turning its guard off, or a form on its way can still leave.
        self.is_closing = true;
        self.out.push(Output::Browse(Browse::Close(target)));
        if self.guards.remove(&target).is_some() {
            self.out.push(Output::Guard {
                tab: target,
                on: false,
            });
        }
        if let Some(turn) = self.turn.take() {
            let text = Text::ours(format!("Closed tab {}.", target.0));
            self.answer(turn.agent, Went::Acted, &text, None);
        }
        true
    }

    pub(crate) fn finish_opening_tab(&mut self, new_id: TabId, now: Instant) {
        if let Some(turn) = self
            .turn
            .as_mut()
            .filter(|turn| matches!(turn.phase, Phase::OpeningTab))
        {
            turn.tab = new_id;
            turn.tell_first(&Text::ours(format!("Opened tab {}.", new_id.0)));
            turn.settle(now);
        }
    }

    pub(crate) fn fail_opening_tab(&mut self) {
        if self
            .turn
            .as_ref()
            .is_some_and(|turn| matches!(turn.phase, Phase::OpeningTab))
        {
            self.fail(&Text::ours("Not done: could not open a new tab."));
        }
    }

    fn begin(&mut self, now: Instant) {
        let Some(turn) = &mut self.turn else {
            return;
        };
        let (tab, agent) = (turn.tab, turn.agent);
        // Opening another page only leaves this one.
        if matches!(turn.kind, Kind::Items(_) | Kind::Scroll(_)) {
            match self.site_of(tab) {
                Some(site) if self.known.contains(&site) => {}
                Some(site) => return self.ask_first(Reason::NewSite(site), None, false),
                None => {
                    let text = "Not done: this isn't a page of a website, so you can only read it.";
                    return self.fail(&Text::ours(text));
                }
            }
        }
        let Some(turn) = &mut self.turn else {
            return;
        };
        match &turn.kind {
            Kind::Items(deeds) => {
                let Some(at) = deeds.get(turn.at).map(|deed| deed.at) else {
                    return self.fail(&Text::ours("There was nothing to do."));
                };
                let request = new_request();
                turn.phase = Phase::Locating { request };
                let what = PageRequest::Locate(at);
                self.out.push(Output::Page { tab, request, what });
            }
            Kind::Scroll(down) => {
                let what = PageRequest::ScrollPage { down: *down };
                self.show_activity(agent, "Scrolling");
                self.send_act(what, now);
            }
            Kind::Open(url) => match on_address(url, &self.known) {
                Verdict::Allow => {
                    let url = url.clone();
                    self.show_activity(agent, "Opening a page");
                    self.browse(Browse::Open { tab, url }, now);
                }
                Verdict::Ask(reason) => self.ask_first(reason, None, false),
                Verdict::Refuse(why) => self.fail(&Text::ours(why)),
            },
            Kind::Travel(how) => {
                let how = *how;
                self.show_activity(
                    agent,
                    match how {
                        Travel::Back => "Going back",
                        Travel::Forward => "Going forward",
                        Travel::Reload => "Loading the page again",
                    },
                );
                self.browse(Browse::Travel { tab, how }, now);
            }
            Kind::OpenTab(_) | Kind::SwitchTab(_) | Kind::CloseTab(_) => {}
        }
    }

    fn ask_first(&mut self, reason: Reason, seen: Option<Seen>, again: bool) {
        if let Some(turn) = &mut self.turn {
            let asked = ActQuestion {
                agent: turn.agent,
                tab: turn.tab,
                action: turn.deed().map(|deed| deed.action.clone()),
                seen: seen.clone(),
            };
            turn.phase = Phase::Asking {
                reason,
                seen,
                again,
            };
            self.put_question(Question::Act(asked));
        }
    }

    /// The card for the question of a turn.
    pub(crate) fn card_of(&self, turn: &Turn, asked: &ActQuestion) -> Option<(Reason, Words)> {
        if turn.agent != asked.agent || turn.tab != asked.tab {
            return None;
        }
        let Phase::Asking {
            reason,
            seen,
            again,
        } = &turn.phase
        else {
            return None;
        };
        if *seen != asked.seen || turn.deed().map(|deed| &deed.action) != asked.action.as_ref() {
            return None;
        }
        let name = self
            .agents
            .get(turn.agent)
            .map_or("Agent 1", |agent| &agent.name);
        let words = match (&turn.kind, seen, turn.deed()) {
            (_, Some(seen), Some(deed)) => {
                let site = self.site_name(turn.tab);
                card::act(name, seen, &deed.action, reason, &site, *again)
            }
            (Kind::Open(url) | Kind::OpenTab(url), ..) => card::go(name, url, reason),
            (Kind::Items(_) | Kind::Scroll(_), ..) => match reason {
                Reason::NewSite(site) => card::site(name, site),
                _ => return None,
            },
            _ => return None,
        };
        Some((reason.clone(), words))
    }

    /// The person said OK to the action. It is looked at once more before it happens, and bound to
    /// `(card_id, agent, action, seen)`.
    pub(crate) fn act_approved(&mut self, card_id: u64, asked: &ActQuestion, reason: Reason) {
        let Some(turn) = self.turn.as_mut() else {
            return;
        };
        if turn.agent != asked.agent || turn.tab != asked.tab {
            return;
        }
        let phase = std::mem::replace(&mut turn.phase, Phase::Start);
        // An OK for a site is only that. The rest is judged anew.
        if let Phase::Asking {
            seen: Some(seen), ..
        } = phase
            && !matches!(reason, Reason::NewSite(_))
            && asked.seen.as_ref() == Some(&seen)
            && let Some(deed) = turn.deed_mut()
            && asked.action.as_ref() == Some(&deed.action)
        {
            deed.ok = Some(OkGrant {
                card: card_id,
                agent: asked.agent,
                action: deed.action.clone(),
                seen,
                reason,
            });
        }
    }

    /// The page answered the request that the turn waits for.
    pub(crate) fn turn_answered(&mut self, answer: PageAnswer, now: Instant) {
        let Some(turn) = &mut self.turn else {
            return;
        };
        match (&turn.phase, answer) {
            (Phase::Locating { .. }, PageAnswer::Located { seen, rect }) => {
                let is_it = turn.deed().is_some_and(|deed| deed.at == seen.item.at);
                let is_place = [rect.x, rect.y, rect.w, rect.h]
                    .iter()
                    .all(|one| one.is_finite());
                if is_it && is_place {
                    self.located(seen, rect, now);
                } else {
                    self.fail(&failure(&PageFailure::Broken).0);
                }
            }
            (Phase::Locating { .. }, answer) => {
                let why = match answer {
                    PageAnswer::Failed(why) => why,
                    _ => PageFailure::Broken,
                };
                let mut text = Text::ours("Not done.");
                text.add(&failure(&why).0);
                self.fail(&text);
            }
            (Phase::Acting { .. }, PageAnswer::Acted) => {
                turn.done += 1;
                turn.act_by = None;
                turn.covers_no_longer_than(now + COVERS);
                let count = turn.count();
                if turn.done < count && !turn.is_stopped {
                    turn.at += 1;
                    turn.phase = Phase::Start;
                    return;
                }
                let text = if count == 1 {
                    "Done.".to_string()
                } else if turn.done == count {
                    format!("All {count} fields were filled.")
                } else {
                    turn.has_failed = true;
                    format!(
                        "Only the first {} of {count} fields were filled, as the user paused.",
                        turn.done
                    )
                };
                turn.tell_first(&Text::ours(text));
                turn.settle(now);
            }
            (Phase::Acting { .. }, answer) => {
                let why = match answer {
                    PageAnswer::Failed(why) => why,
                    _ => PageFailure::Broken,
                };
                self.act_failed(&why, now);
            }
            (Phase::Rereading { .. }, PageAnswer::Read(after)) => self.finish_turn(Some(after)),
            (Phase::Rereading { .. }, _) => self.finish_turn(None),
            _ => {}
        }
    }

    /// Judge the item at hand as it is now.
    fn located(&mut self, seen: Seen, rect: PageRect, now: Instant) {
        let Some(turn) = &mut self.turn else {
            return;
        };
        let turn_agent = turn.agent;
        let turn_tab = turn.tab;
        let Some(deed) = turn.deed_mut() else {
            return;
        };
        let page_url = self
            .tabs
            .iter()
            .find(|tab| tab.id == turn_tab)
            .map(|tab| tab.url.as_str());
        let verdict = on_item_on_page(&seen, &deed.action, deed.says, &self.known, page_url);
        let verdict = match (deed.ok.take(), verdict) {
            (_, Verdict::Refuse(why)) => return self.fail(&Text::ours(why)),
            (Some(ok), _)
                if ok.agent == turn_agent && ok.action == deed.action && ok.seen == seen =>
            {
                deed.ok = Some(ok);
                Verdict::Allow
            }
            // A page can make it look harmless once it has the OK, or another agent can't reuse it.
            (Some(ok), Verdict::Allow) if ok.agent == turn_agent && ok.action == deed.action => {
                return self.ask_first(ok.reason, Some(seen), true);
            }
            (Some(_), Verdict::Ask(reason)) => {
                return self.ask_first(reason, Some(seen), true);
            }
            (Some(_), Verdict::Allow) => {
                return self.ask_first(Reason::AgentSaid, Some(seen), true);
            }
            (None, verdict) => verdict,
        };
        if let Verdict::Ask(reason) = verdict {
            return self.ask_first(reason, Some(seen), false);
        }
        // Every field of a form is judged before the first is typed in.
        if !turn.is_judged {
            let count = turn.count();
            turn.at += 1;
            turn.is_judged = turn.at >= count;
            if count > 1 {
                turn.act_by = None;
                if turn.is_judged {
                    turn.at = 0;
                }
                turn.phase = Phase::Start;
                return;
            }
            turn.at = 0;
        }
        let Some(deed) = turn.deed() else {
            return;
        };
        let (agent, tab, item) = (turn.agent, turn.tab, deed.at);
        let click = deed.action == PageAction::Click;
        let (_, going) = card::deed(&seen.item, &deed.action);
        turn.phase = Phase::Pointing {
            seen,
            at: now + TRAVEL,
        };
        self.show_activity(agent, &going);
        self.out.push(Output::Show(Shown::Point {
            agent,
            tab,
            item,
            rect,
            click,
        }));
    }

    /// The cursor has arrived.
    fn act(&mut self, now: Instant) {
        let Some(turn) = &mut self.turn else {
            return;
        };
        let phase = std::mem::replace(&mut turn.phase, Phase::Start);
        let tab = turn.tab;
        let Phase::Pointing { seen, .. } = phase else {
            return;
        };
        // Otherwise it starts again, and is judged again once the tab is back.
        let is_known = self
            .site_of(tab)
            .is_some_and(|site| self.known.contains(&site));
        if !self.can_act(tab) || !is_known {
            return;
        }
        let Some(turn) = &mut self.turn else {
            return;
        };
        let turn_agent = turn.agent;
        let Some(deed) = turn.deed_mut() else {
            return;
        };
        let action = deed.action.clone();
        // From here on the OK is used up.
        let covers = deed.ok.take().is_some_and(|ok| {
            ok.agent == turn_agent
                && ok.action == action
                && ok.seen == seen
                && matches!(ok.reason, Reason::Submits)
        });
        turn.covers_until = covers.then(|| now + PAGE_PATIENCE + COVERS);
        self.send_act(PageRequest::Act { seen, action }, now);
    }

    /// Send something to the page that changes it.
    fn send_act(&mut self, what: PageRequest, now: Instant) {
        let request = new_request();
        let Some(turn) = &mut self.turn else {
            return;
        };
        turn.phase = Phase::Acting {
            request,
            until: now + PAGE_PATIENCE,
        };
        let (agent, tab) = (turn.agent, turn.tab);
        self.guard(agent, tab, Some(request), now);
        self.out.push(Output::Page { tab, request, what });
    }

    fn browse(&mut self, browse: Browse, now: Instant) {
        let Some(turn) = &mut self.turn else {
            return;
        };
        turn.settle(now);
        let (agent, tab) = (turn.agent, turn.tab);
        self.guard(agent, tab, None, now);
        // So that the page in place isn't taken for the new one before the app says more.
        if let Some(info) = self.tabs.iter_mut().find(|one| one.id == tab) {
            info.address = AddressState::Requested;
            info.loading = true;
            if let Browse::Open { url, .. } = &browse {
                info.url.clone_from(url);
            }
        }
        self.out.push(Output::Browse(browse));
    }

    /// The page couldn't do it, or didn't say.
    fn act_failed(&mut self, why: &PageFailure, now: Instant) {
        let (mut text, is_open) = failure(why);
        let Some(turn) = &mut self.turn else {
            return;
        };
        turn.covers_no_longer_than(now + COVERS);
        let is_typing = matches!(
            turn.deed().map(|deed| &deed.action),
            Some(PageAction::Type { .. })
        );
        if is_typing && *why == PageFailure::Broken {
            text = Text::ours(
                "Blitz can't type into this part of the page. If it matters, tell the user that \
                 they have to type it themselves.",
            );
        }
        if is_open {
            text.add(&Text::ours(
                "It may have happened all the same: read the page before you try again.",
            ));
        }
        if !is_open && turn.done == 0 {
            return self.fail(&text);
        }
        turn.has_failed = true;
        let (count, done) = (turn.count(), turn.done);
        if count > 1 {
            text.add(&Text::ours(format!(
                "{done} of {count} fields were filled."
            )));
        }
        turn.tell_first(&text);
        turn.settle(now);
    }

    /// End the turn before its deed reached the page.
    fn fail(&mut self, text: &Text) {
        if let Some(turn) = self.turn.take() {
            let mut all = turn.so_far();
            all.add(text);
            self.answer(turn.agent, Went::Failed, &all, Some(turn.tab));
        }
    }

    /// End a turn that acted, and tell the agent what came of it.
    fn finish_turn(&mut self, after: Option<PageReading>) {
        let Some(turn) = self.turn.take() else {
            return;
        };
        let mut text = turn.heard;
        if let Some(after) = after {
            let document = match &turn.kind {
                Kind::Items(deeds) => deeds.first().map_or(0, |deed| deed.at.document),
                _ => 0,
            };
            let before = self.pages.remove(&turn.tab).unwrap_or(PageReading {
                document,
                url: String::new(),
                title: String::new(),
                text: String::new(),
                items: Vec::new(),
                next: None,
                hidden_frames: Vec::new(),
            });
            text.add(&changed(&before, &after));
            let page_changed = before.document != after.document
                || before.url != after.url
                || before.title != after.title
                || before.text != after.text
                || before.items != after.items
                || before.hidden_frames != after.hidden_frames;
            if page_changed {
                self.notify_page_changed(turn.agent, turn.tab);
            }
            for agent in &mut self.agents {
                agent
                    .read
                    .take_if(|(tab, document)| *tab == turn.tab && *document != after.document);
            }
            self.pages.insert(turn.tab, after);
        } else {
            text.add(&Text::ours("The page can't be read right now."));
            self.notify_page_changed(turn.agent, turn.tab);
            for agent in &mut self.agents {
                agent.read.take_if(|(tab, _)| *tab == turn.tab);
            }
        }
        let went = if turn.has_failed {
            Went::Failed
        } else {
            Went::Acted
        };
        self.answer(turn.agent, went, &text, Some(turn.tab));
    }
}

impl Turn {
    fn settle(&mut self, now: Instant) {
        self.phase = Phase::Settling {
            quiet: None,
            until: now + PAGE_PATIENCE,
        };
    }

    /// Put the outcome before what the page did meanwhile.
    fn tell_first(&mut self, text: &Text) {
        let meanwhile = std::mem::replace(&mut self.heard, text.clone());
        self.heard.add(&meanwhile);
    }

    #[cfg(test)]
    pub(crate) fn set_asking_for_test(&mut self, reason: Reason, seen: Option<Seen>) {
        self.phase = Phase::Asking {
            reason,
            seen,
            again: false,
        };
    }

    #[cfg(test)]
    pub(crate) fn has_ok_for_test(&self) -> bool {
        self.deed().is_some_and(|deed| deed.ok.is_some())
    }
}
