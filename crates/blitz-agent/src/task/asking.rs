//! What pages wait with because of an agent's act, and what the person is asked about.
//!
//! Each held load and pop-up is answered exactly once: at once, after its card, or when it is
//! refused with all others.

use std::collections::VecDeque;
use std::sync::atomic::Ordering;
use std::time::Instant;

use blitz_core::TabId;
use blitz_core::page::{
    ControlId, DialogAnswer, DialogKind, HeldId, HeldWhat, PageNews, RequestId,
};

use super::{
    CARD_REST, Card, Guarded, LAST_CARD, MAX_QUESTIONS, MAX_REPLIES, MAX_SAID, MAX_WHY, Output,
    PAGE_PATIENCE, Question, Shown, State, Task, Went,
};
use crate::card::{self, Words};
use crate::rules::{Reason, Verdict, on_address, shown};
use crate::sites::{Site, bare, site};
use crate::talk::Text;
use crate::turn::Turn;

impl Task {
    // Guards, and what they hold

    /// Hold what a tab loads from now on, as an agent is about to act there.
    pub(crate) fn guard(&mut self, agent: usize, tab: TabId, act: Option<RequestId>, now: Instant) {
        if self.guards.get(&tab).is_some_and(|old| old.agent != agent) {
            self.refuse_about(tab, now);
        }
        let guard = Guarded {
            agent,
            act: act.map(|request| (request, now + PAGE_PATIENCE)),
            last: now,
            is_ending: false,
            is_open: true,
        };
        self.guards.insert(tab, guard);
        self.out.push(Output::Guard { tab, on: true });
    }

    /// Turn off the guards that have to end, once nothing can follow from an agent's act.
    pub(super) fn end_guards(&mut self, now: Instant) -> bool {
        let is_closed = |tab: TabId, guard: &Guarded| {
            guard.is_open && !self.tabs.iter().any(|one| one.id == tab)
        };
        let mut over: Vec<TabId> = self
            .guards
            .iter()
            .filter(|(tab, guard)| {
                guard.is_ending && (now >= guard.ends_at() || is_closed(**tab, guard))
            })
            .map(|(tab, _)| *tab)
            .collect();
        over.sort_by_key(|tab| tab.0);
        for tab in &over {
            self.guards.remove(tab);
            self.out.push(Output::Guard {
                tab: *tab,
                on: false,
            });
        }
        !over.is_empty()
    }

    pub(super) fn on_held(&mut self, tab: TabId, id: HeldId, what: HeldWhat, now: Instant) {
        let is_it =
            |question: &Question| matches!(question, Question::Load { id: one, .. } if *one == id);
        if self.questions.iter().any(is_it)
            || self.card.as_ref().is_some_and(|card| is_it(&card.question))
        {
            return;
        }
        // An OK is for the first form after the act, whatever becomes of that one.
        let guard = self.guards.get(&tab).filter(|guard| !guard.is_ending);
        let Some(agent) = guard.map(|guard| guard.agent) else {
            return self.answer_held(id, false);
        };
        let is_covered =
            matches!(what, HeldWhat::Submission { .. }) && self.take_cover(agent, tab, now);
        if self.is_over || self.is_paused || !self.is_shared(tab) {
            self.answer_held(id, false);
            return self.tell(
                agent,
                tab,
                &refused(&what, "it came at a time when you may not act"),
            );
        }
        match self.judge_load(&what, is_covered) {
            Verdict::Allow => self.let_go(agent, tab, id, now),
            Verdict::Refuse(why) => {
                self.answer_held(id, false);
                self.tell(agent, tab, &refused(&what, &why));
            }
            Verdict::Ask(_) if self.questions.len() >= MAX_QUESTIONS => {
                self.answer_held(id, false);
                self.tell(
                    agent,
                    tab,
                    &refused(&what, "too many others wait for an answer"),
                );
            }
            Verdict::Ask(_) => self.questions.push_back(Question::Load {
                id,
                tab,
                agent,
                what,
            }),
        }
    }

    /// A stopped task still guarded `tab` and refused a load belonging to this task.
    pub(super) fn on_load_refused(&mut self, tab: TabId, what: &HeldWhat) {
        let text = refused(
            what,
            "a previous task was still shutting down on this tab; you can try again",
        );
        if let Some(turn) = self
            .turn
            .as_mut()
            .filter(|turn| turn.tab == tab && turn.has_acted())
        {
            turn.note(&text);
        } else if let Some(agent) = self.guards.get(&tab).map(|guard| guard.agent) {
            self.tell(agent, tab, &text);
        } else {
            for agent in &mut self.agents {
                if agent.tab == tab {
                    agent.talk.note(&text, Some(tab));
                }
            }
        }
    }

    /// Judge a held load. `is_covered` is whether the person has just approved sending a form.
    fn judge_load(&self, what: &HeldWhat, is_covered: bool) -> Verdict {
        let (HeldWhat::Page { url } | HeldWhat::Submission { url }) = what;
        if url.is_empty() {
            return Verdict::Ask(Reason::Held);
        }
        let verdict = on_address(url, &self.known);
        if verdict == Verdict::Allow && matches!(what, HeldWhat::Submission { .. }) && !is_covered {
            return Verdict::Ask(Reason::Held);
        }
        verdict
    }

    /// Use up the OK for a form that the current action sends. Gives whether there was one.
    fn take_cover(&mut self, agent: usize, tab: TabId, now: Instant) -> bool {
        let turn = self
            .turn
            .as_mut()
            .filter(|turn| turn.agent == agent && turn.tab == tab);
        turn.and_then(|turn| turn.covers_until.take())
            .is_some_and(|until| now < until)
    }

    pub(super) fn answer_held(&mut self, id: HeldId, allow: bool) {
        self.out.push(Output::AnswerHeld { id, allow });
    }

    /// Allow a held load. More can follow from it, such as a redirect.
    fn let_go(&mut self, agent: usize, tab: TabId, id: HeldId, now: Instant) {
        self.answer_held(id, true);
        self.stir(tab, now);
        // What the next page sends is none of what was approved here.
        self.take_cover(agent, tab, now);
    }

    /// Note that a page can go on with what an agent's act began. It can't put off the end of a
    /// guard with it.
    fn stir(&mut self, tab: TabId, now: Instant) {
        if let Some(guard) = self.guards.get_mut(&tab).filter(|guard| !guard.is_ending) {
            guard.last = now;
        }
    }

    fn answer_dialog(&mut self, tab: TabId, id: ControlId, answer: DialogAnswer, now: Instant) {
        self.out.push(Output::AnswerDialog { id, answer });
        self.stir(tab, now);
    }

    pub(super) fn on_dialog(
        &mut self,
        tab: TabId,
        id: ControlId,
        site: String,
        kind: DialogKind,
        message: String,
        now: Instant,
    ) {
        let Some(guard) = self.guards.get(&tab) else {
            // The person's own doing.
            return self.out.push(Output::ShowDialog(PageNews::Dialog {
                tab,
                id,
                site,
                kind,
                message,
            }));
        };
        let agent = guard.agent;
        let may_ask = !guard.is_ending && !self.is_over && !self.is_paused && self.is_shared(tab);
        let words = shown(&message, MAX_SAID);
        match kind {
            DialogKind::Prompt { .. } if !self.is_over => {
                self.out.push(Output::ShowDialog(PageNews::Dialog {
                    tab,
                    id,
                    site,
                    kind,
                    message,
                }));
                let text = "The page asks for something in a pop-up. Only the user can answer it.";
                self.tell(agent, tab, &Text::new(text, words));
            }
            DialogKind::Alert => {
                self.answer_dialog(tab, id, DialogAnswer::Ok(None), now);
                self.tell(agent, tab, &Text::new("The page showed a message.", words));
            }
            DialogKind::Confirm if may_ask && self.questions.len() < MAX_QUESTIONS => {
                self.questions.push_back(Question::Dialog {
                    id,
                    tab,
                    agent,
                    site,
                    words,
                });
            }
            DialogKind::Confirm | DialogKind::Prompt { .. } => {
                self.answer_dialog(tab, id, DialogAnswer::Cancel, now);
                let text = "The page asked for a confirmation, which was answered with Cancel.";
                self.tell(agent, tab, &Text::new(text, words));
            }
        }
    }

    /// Tell an agent what else its action led to: with its outcome, or before its next reply.
    pub(super) fn tell(&mut self, index: usize, tab: TabId, text: &Text) {
        if let Some(turn) = self
            .turn
            .as_mut()
            .filter(|turn| turn.agent == index && turn.tab == tab)
        {
            turn.note(text);
        } else if let Some(agent) = self.agents.get_mut(index) {
            agent.talk.note(text, Some(tab));
        }
    }

    // Questions

    pub(crate) fn has_card(&self) -> bool {
        self.card.is_some()
    }

    pub(crate) fn put_question(&mut self, question: Question) {
        self.questions.push_back(question);
    }

    /// Put up the next card, if none is showing.
    pub(super) fn show_next(&mut self, now: Instant) -> bool {
        if self.card.is_some() || self.is_paused {
            return false;
        }
        if !self.questions.is_empty() && self.end_late(now) {
            return true;
        }
        let Some(question) = self.questions.pop_front() else {
            return false;
        };
        let Some((asking, reason, words)) = self.question_card(&question, now) else {
            return true;
        };
        if !matches!(question, Question::Act(_))
            && let Some(turn) = &mut self.turn
        {
            // What it was about to do has to be looked at again.
            turn.hold();
        }
        self.show_activity(asking, "Waiting for your OK");
        let Words { title, detail } = words;
        let id = LAST_CARD.fetch_add(1, Ordering::Relaxed) + 1;
        let shows = Shown::Approval {
            id,
            title,
            detail,
            confirm: "Allow".to_string(),
        };
        self.out.push(Output::Show(shows.clone()));
        self.card = Some(Card {
            id,
            agent: asking,
            question,
            reason,
            shows,
            since: now,
        });
        true
    }

    fn question_card(
        &mut self,
        question: &Question,
        now: Instant,
    ) -> Option<(usize, Reason, Words)> {
        match question {
            Question::Act(asked) => self
                .turn
                .as_ref()
                .filter(|turn| turn.agent == asked.agent && turn.tab == asked.tab)
                .and_then(|turn| self.card_of(turn, asked))
                .map(|(reason, words)| (asked.agent, reason, words)),
            Question::Load {
                id,
                tab,
                agent,
                what,
            } => {
                let (id, tab, agent, what) = (*id, *tab, *agent, what.clone());
                let is_owner = self
                    .guards
                    .get(&tab)
                    .is_some_and(|guard| !guard.is_ending && guard.agent == agent);
                if !is_owner {
                    self.answer_held(id, false);
                    return None;
                }
                // An answer to another card can have settled this one.
                match self.judge_load(&what, false) {
                    Verdict::Allow => {
                        self.let_go(agent, tab, id, now);
                        None
                    }
                    Verdict::Refuse(_) => {
                        self.answer_held(id, false);
                        None
                    }
                    Verdict::Ask(reason) => {
                        let (HeldWhat::Page { url } | HeldWhat::Submission { url }) = &what;
                        let target = site(url).map(|site| site.to_string());
                        let name = self.agent_name(agent);
                        let from = self.site_name(tab);
                        let words = card::load(&name, &what, &reason, target.as_deref(), &from);
                        Some((agent, reason, words))
                    }
                }
            }
            Question::Dialog {
                id,
                tab,
                agent,
                site,
                words,
            } => {
                let is_owner = self
                    .guards
                    .get(tab)
                    .is_some_and(|guard| !guard.is_ending && guard.agent == *agent);
                if !is_owner {
                    self.answer_dialog(*tab, *id, DialogAnswer::Cancel, now);
                    return None;
                }
                Some((
                    *agent,
                    Reason::PageAsks(words.clone()),
                    card::dialog(&self.agent_name(*agent), site, words),
                ))
            }
            Question::Replies(agent) => {
                let info = self
                    .agents
                    .get(*agent)
                    .filter(|one| !matches!(one.state, State::Ended))?;
                Some((
                    *agent,
                    Reason::MoreReplies,
                    card::more_replies(&info.name, info.asked),
                ))
            }
        }
    }

    fn agent_name(&self, agent: usize) -> String {
        self.agents
            .get(agent)
            .map_or_else(|| "Agent 1".to_string(), |one| one.name.clone())
    }

    /// Take the card away. The turn that stood still meanwhile gets its whole time again if the
    /// person answered: a page can't answer.
    pub(super) fn take_card(&mut self, is_answered: bool, now: Instant) -> Option<Card> {
        let card = self.card.take()?;
        if let Some(turn) = &mut self.turn {
            if is_answered {
                turn.starts_waiting_anew(now);
            } else {
                turn.looks_anew();
            }
        }
        Some(card)
    }

    pub(super) fn approve(&mut self, id: u64, now: Instant) {
        match self.card.as_mut().filter(|card| card.id == id) {
            None => return,
            Some(card) if now < card.since + CARD_REST => {
                // The panel took it away with that press, so it has to come back.
                card.since = now;
                let shows = card.shows.clone();
                return self.out.push(Output::Show(shows));
            }
            Some(_) => {}
        }
        let Some(Card {
            id: card_id,
            agent: card_agent,
            question,
            reason,
            ..
        }) = self.take_card(true, now)
        else {
            return;
        };
        let new_site = match &reason {
            Reason::NewSite(site) => Some(site.clone()),
            _ => None,
        };
        let add_site = |known: &mut Vec<Site>, site: Option<Site>| {
            if let Some(site) = site
                && !known.contains(&site)
            {
                known.push(site);
            }
        };
        match question {
            Question::Act(asked) if asked.agent == card_agent => {
                if self
                    .turn
                    .as_ref()
                    .is_some_and(|turn| turn.agent == asked.agent && turn.tab == asked.tab)
                {
                    add_site(&mut self.known, new_site);
                    self.act_approved(card_id, &asked, reason);
                }
            }
            Question::Load {
                id,
                tab,
                agent,
                what,
            } => {
                let is_owner = agent == card_agent
                    && self
                        .guards
                        .get(&tab)
                        .is_some_and(|guard| !guard.is_ending && guard.agent == agent);
                if is_owner {
                    add_site(&mut self.known, new_site);
                    self.let_go(agent, tab, id, now);
                } else {
                    self.answer_held(id, false);
                    self.tell(agent, tab, &refused(&what, "another agent took this tab"));
                }
            }
            Question::Dialog {
                id,
                tab,
                agent,
                words,
                ..
            } => {
                let is_owner = agent == card_agent
                    && self
                        .guards
                        .get(&tab)
                        .is_some_and(|guard| !guard.is_ending && guard.agent == agent);
                if is_owner {
                    self.answer_dialog(tab, id, DialogAnswer::Ok(None), now);
                } else {
                    self.answer_dialog(tab, id, DialogAnswer::Cancel, now);
                    let text = "The page asked for a confirmation, which was answered with Cancel.";
                    self.tell(agent, tab, &Text::new(text, words));
                }
            }
            Question::Replies(index) if index == card_agent => {
                if let Some(agent) = self.agents.get_mut(index) {
                    agent.allowed += MAX_REPLIES;
                    agent.state = State::Ready;
                }
            }
            Question::Act(_) | Question::Replies(_) => {}
        }
    }

    pub(super) fn decline(&mut self, id: u64, now: Instant) {
        if self.card.as_ref().is_none_or(|card| card.id != id) {
            return;
        }
        let Some(card) = self.take_card(true, now) else {
            return;
        };
        if let Question::Act(asked) = card.question {
            if self
                .turn
                .as_ref()
                .is_some_and(|turn| turn.agent == asked.agent && turn.tab == asked.tab)
                && let Some(turn) = self.turn.take()
            {
                let mut text = turn.so_far();
                text.add(&Text::ours(
                    "Not done: the user said not yet. Don't try to do it in another way. Go on only \
                     with what doesn't need it, or call finish and say what is left.",
                ));
                self.answer(turn.agent, Went::Failed, &text, Some(turn.tab));
            }
        } else {
            self.refuse(card.question, now);
        }
        self.pause(now);
    }

    /// Answer a question with no.
    fn refuse(&mut self, question: Question, now: Instant) {
        match question {
            Question::Act(_) => {}
            Question::Load {
                id,
                tab,
                agent,
                what,
            } => {
                self.answer_held(id, false);
                self.tell(agent, tab, &refused(&what, "the user didn't say yes"));
            }
            Question::Dialog {
                id,
                tab,
                agent,
                words,
                ..
            } => {
                self.answer_dialog(tab, id, DialogAnswer::Cancel, now);
                let text = "The page asked for a confirmation. The user didn't say yes, so it \
                            was answered with Cancel.";
                self.tell(agent, tab, &Text::new(text, words));
            }
            Question::Replies(index) => {
                // It asks again as soon as it is its turn.
                if let Some(agent) = self.agents.get_mut(index)
                    && matches!(agent.state, State::Spent)
                {
                    agent.state = State::Ready;
                }
            }
        }
    }

    /// Answer with no what `is_it` picks, the card included.
    pub(super) fn refuse_all(&mut self, now: Instant, is_it: impl Fn(&Question) -> bool) {
        let card = self.card.as_ref();
        if card.is_some_and(|card| is_it(&card.question))
            && let Some(card) = self.take_card(false, now)
        {
            self.refuse(card.question, now);
        }
        let (refused, kept) = std::mem::take(&mut self.questions)
            .into_iter()
            .partition(|question| is_it(question));
        self.questions = kept;
        for question in Vec::from(refused) {
            self.refuse(question, now);
        }
    }

    /// Answer with no all that a tab waits for.
    pub(super) fn refuse_about(&mut self, tab: TabId, now: Instant) {
        self.refuse_all(now, |question| {
            matches!(question, Question::Load { tab: at, .. } | Question::Dialog { tab: at, .. }
                if *at == tab)
        });
    }

    pub(super) fn drop_loads(&mut self, tab: TabId, now: Instant) {
        self.refuse_all(
            now,
            |question| matches!(question, Question::Load { tab: at, .. } if *at == tab),
        );
    }

    /// Take back the question of the current turn, which won't happen.
    pub(super) fn forget_act(&mut self) {
        self.questions
            .retain(|question| !matches!(question, Question::Act(_)));
        self.card
            .take_if(|card| matches!(card.question, Question::Act(_)));
    }

    /// Drop a "keep going?" question for an agent that has ended.
    pub(super) fn drop_replies_question(&mut self, agent: usize) {
        self.questions
            .retain(|question| !matches!(question, Question::Replies(who) if *who == agent));
        self.card
            .take_if(|card| matches!(card.question, Question::Replies(who) if who == agent));
    }

    /// Take actions out of the queue, those in `tab` or all. The current one too, unless it has
    /// reached the page and `even_acted` is false.
    pub(super) fn cancel_turns(
        &mut self,
        tab: Option<TabId>,
        even_acted: bool,
        text: &Text,
        went: Went,
    ) {
        let is_it = |turn: &Turn| tab.is_none_or(|tab| turn.tab == tab);
        let mut cancelled = Vec::new();
        if self
            .turn
            .as_ref()
            .is_some_and(|turn| is_it(turn) && (even_acted || !turn.has_acted()))
        {
            cancelled.extend(self.turn.take());
            self.forget_act();
        }
        let (gone, kept): (VecDeque<_>, VecDeque<_>) =
            std::mem::take(&mut self.queue).into_iter().partition(is_it);
        self.queue = kept;
        cancelled.extend(gone);
        for turn in cancelled {
            let mut all = turn.so_far();
            all.add(text);
            self.answer(turn.agent, went, &all, Some(turn.tab));
        }
    }
}

fn refused(what: &HeldWhat, why: &str) -> Text {
    let (kind, url) = match what {
        HeldWhat::Page { url } => ("The page tried to open another page", url),
        HeldWhat::Submission { url } => ("The page tried to send a form", url),
    };
    let page = if url.is_empty() {
        String::new()
    } else {
        format!("Address: {}", shown(&bare(url), MAX_WHY))
    };
    Text::new(format!("{kind}, but Blitz stopped it: {why}"), page)
}
