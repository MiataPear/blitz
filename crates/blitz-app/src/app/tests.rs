//! Bolt's tasks with everything of the app but its window. The test plays the model, the pages and
//! the person.

use std::collections::VecDeque;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::mpsc::{Receiver, channel};
use std::thread;
use std::time::{Duration, Instant};

use blitz_agent::{Browse, Input, Output, Shown};
use blitz_assistant::{Assistant, KeyStore, News, Secret, StoreFailed};
use blitz_runtime::blitz_config::BlitzConfig;
use blitz_runtime::blitz_core::page::{
    ControlId, DialogKind, HeldId, HeldWhat, Item, ItemKind, ItemRef, PageAnswer, PageNews,
    PageReading, PageRect, PageRequest, RequestId, Seen, Submits,
};
use blitz_runtime::blitz_core::{AddressState, TabId};
use blitz_runtime::blitz_engine::{EngineEvent, MockCall};
use blitz_runtime::{BrowserCommand, EngineSync};
use blitz_ui::geometry::Rect;
use blitz_ui::{
    AiNotice, ChatCommand, ConnectRequest, ConnectStatus, PageCommand, PageDialog, PageDropdown,
    Target, Task, TaskStatus, Ui, UiCommand,
};
use serde_json::{Value, json};

use super::agents::{Bolt, Runner, Step};
use super::pass::{Host, can_paint, wake_up};
use crate::backend::{Backend, in_memory};

const PATIENCE: Duration = Duration::from_secs(20);
const SHOP: &str = "https://shop.example/";
const KEY: &str = "sk-very-secret";

// --- Everything but the window ------------------------------------------------------------------

/// Keeps no keys.
struct NoStore;

impl KeyStore for NoStore {
    fn save(&self, _: &str, _: &Secret) -> Result<(), StoreFailed> {
        Ok(())
    }

    fn load(&self, _: &str) -> Result<Option<Secret>, StoreFailed> {
        Ok(None)
    }

    fn delete(&self, _: &str) -> Result<(), StoreFailed> {
        Ok(())
    }
}

/// What the app has, without its window.
pub(super) struct Rig {
    pub backend: Backend,
    pub ui: Ui,
    assistant: Assistant,
    runner: Runner,
    dialogs: Vec<PageDialog>,
    #[cfg(feature = "capture")]
    demo: crate::demo::Demo,
    stale: bool,
    news: Receiver<News>,
    /// How far the clock is ahead, so that nothing has to be waited for.
    ahead: Duration,
}

impl Rig {
    pub fn new(backend: Backend) -> Self {
        let (send, news) = channel();
        let assistant = Assistant::new(NoStore, move |news| {
            let _ = send.send(news);
        });
        let mut rig = Self {
            backend,
            ui: Ui::new(),
            assistant,
            runner: Runner::default(),
            dialogs: Vec::new(),
            #[cfg(feature = "capture")]
            demo: crate::demo::Demo::default(),
            stale: false,
            news,
            ahead: Duration::ZERO,
        };
        rig.ui.state.ai_open = true;
        rig.bolt().resume_chat();
        if rig.backend.model.tabs.is_empty() {
            rig.backend.open_new_tab();
        }
        rig.layout();
        rig
    }

    fn layout(&mut self) {
        self.bolt().choose_dialog();
        self.ui.layout(1440.0, 900.0, &self.backend.model);
        self.bolt().settle_dropdown();
    }

    /// One round of the event loop.
    pub fn turn(&mut self) {
        while let Ok(news) = self.news.try_recv() {
            self.bolt().chat_news(news);
        }
        self.sync_engine();
        self.pass();
        self.layout();
    }

    pub fn until(&mut self, what: &str, done: impl Fn(&Self) -> bool) {
        let started = Instant::now();
        while !done(self) {
            let is_late = started.elapsed() > PATIENCE;
            assert!(!is_late, "waited too long for {what}: {}", self.recent());
            self.turn();
            thread::sleep(Duration::from_millis(1));
        }
    }

    /// What the panel says, and what tasks were told and asked for last.
    fn recent(&self) -> String {
        let log = &self.runner.log;
        let last = &log[log.len().saturating_sub(12)..];
        format!("{}\n{last:#?}", self.panel())
    }

    pub fn run(&mut self, command: UiCommand) {
        assert_eq!(self.bolt().run(command), None);
    }

    /// The person clicks something of Blitz's own.
    pub fn press(&mut self, target: Target) {
        self.layout();
        let now = Instant::now() + self.ahead;
        for command in self.ui.activate(target, &self.backend.model, now) {
            self.run(command);
        }
        self.bolt().tabs_changed();
    }

    pub fn say(&mut self, text: &str) {
        self.ui.state.prompt.set(text);
        self.press(Target::Send);
    }

    pub fn connect(&mut self, address: &str, model: &str, key: &str) {
        self.run(UiCommand::Chat(ChatCommand::Connect(ConnectRequest {
            address: address.to_string(),
            model: model.to_string(),
            key: key.to_string(),
            keep_key: false,
        })));
        self.until("the connection", |rig| rig.backend.model.ai_connected);
    }

    pub fn tab(&self) -> TabId {
        self.backend.model.active_tab.expect("a tab")
    }

    pub fn task(&self) -> &Task {
        self.ui.state.tasks.last().expect("a task")
    }

    /// The number of the card that shows, and all it says.
    pub fn card(&self) -> Option<(u64, String)> {
        let card = self.ui.state.active_task()?.approval()?;
        let words = format!("{}\n{}\n{}", card.title, card.detail, card.confirm);
        Some((card.id, words))
    }

    /// Everything that the panel says.
    pub fn panel(&self) -> String {
        let said = self.ui.state.conversation.iter().map(|one| &one.text);
        let mut all: Vec<String> = said.cloned().collect();
        all.extend(self.ui.state.tasks.iter().map(|task| format!("{task:?}")));
        let notices = &self.ui.state.ai_notices;
        all.extend(notices.iter().map(|notice| format!("{notice:?}")));
        all.join("\n")
    }

    /// What is kept in the chat.
    pub fn kept(&self) -> String {
        format!("{:?}", self.assistant.turns())
    }

    /// Let time go by without waiting for it.
    pub fn later(&mut self, by: Duration) {
        self.ahead += by;
        self.turn();
    }

    fn place(&self, what: &str, is_it: impl Fn(&Step) -> bool) -> usize {
        let mut log = self.runner.log.iter();
        log.position(|(_, step)| is_it(step))
            .unwrap_or_else(|| panic!("no {what} in {:#?}", self.runner.log))
    }

    fn was_told(&self, task: u64, is_it: impl Fn(&Input) -> bool) -> bool {
        let mut log = self.runner.log.iter();
        log.any(|(id, step)| *id == task && matches!(step, Step::Told(input) if is_it(input)))
    }
}

impl Host for Rig {
    fn bolt(&mut self) -> Bolt<'_> {
        Bolt {
            backend: &mut self.backend,
            ui: &mut self.ui,
            assistant: &mut self.assistant,
            runner: &mut self.runner,
            dialogs: &mut self.dialogs,
            #[cfg(feature = "capture")]
            demo: &mut self.demo,
            stale: &mut self.stale,
            now: Instant::now() + self.ahead,
        }
    }

    fn refresh(&mut self) {
        self.stale = false;
        self.layout();
    }

    fn show_page(&mut self, _: &EngineSync) {}

    fn paints_page(&self) -> bool {
        false
    }
}

/// For real pages.
#[cfg(feature = "servo-backend")]
impl Rig {
    /// Whether the last task has ended, for the person at least.
    pub fn is_over(&self) -> bool {
        self.ui.state.active_task().is_none() && !self.ui.state.tasks.is_empty()
    }

    /// Whether no task is left, not even a stopped one.
    pub fn is_idle(&self) -> bool {
        self.runner.count() == 0
    }

    /// Forget the chat, and what tasks were told and asked for so far.
    pub fn begin_anew(&mut self) {
        self.run(UiCommand::Chat(ChatCommand::New));
        self.ui.state.tasks.clear();
        self.ui.state.conversation.clear();
        self.runner.log.clear();
    }

    /// How many different cards there were.
    pub fn cards(&self) -> usize {
        let log = self.runner.log.iter();
        let mut cards: Vec<u64> = log
            .filter_map(|(_, step)| match step {
                Step::Asked(Output::Show(Shown::Approval { id, .. })) => Some(*id),
                _ => None,
            })
            .collect();
        cards.dedup();
        cards.len()
    }

    /// Read the page itself, past all agents, returning the raw [`PageAnswer`].
    pub fn read_page_answer(&mut self, tab: TabId) -> PageAnswer {
        const MINE: RequestId = RequestId(u64::MAX);
        let read = PageRequest::Read { from: 0 };
        self.backend.page_request(tab, MINE, read);
        let started = Instant::now();
        loop {
            assert!(started.elapsed() < PATIENCE, "the page doesn't answer");
            for news in self.backend.spin_and_sync().page {
                if let PageNews::Answer {
                    request: MINE,
                    answer,
                    ..
                } = news
                {
                    return answer;
                }
            }
            thread::sleep(Duration::from_millis(1));
        }
    }

    /// Read the page itself, past all agents.
    pub fn read_page(&mut self, tab: TabId) -> PageReading {
        match self.read_page_answer(tab) {
            PageAnswer::Read(reading) => reading,
            other => panic!("expected Read, got {other:?}"),
        }
    }
}

// --- The model ----------------------------------------------------------------------------------

struct Asked {
    body: Value,
    stream: TcpStream,
}

impl Asked {
    fn send(mut self, delta: &Value) {
        let chunk = json!({ "choices": [{ "delta": delta }] });
        let body = format!("data: {chunk}\n\ndata: [DONE]\n\n");
        respond(&mut self.stream, "200 OK", "text/event-stream", &body);
    }

    fn say(self, text: &str) {
        self.send(&json!({ "content": text }));
    }

    fn call(self, name: &str, arguments: &Value) {
        let function = json!({ "name": name, "arguments": arguments.to_string() });
        self.send(&json!({ "tool_calls": [{ "index": 0, "id": "c", "function": function }] }));
    }

    fn refuse(self, why: &str) {
        self.fail("400 Bad Request", why);
    }

    fn fail(mut self, status: &str, why: &str) {
        let body = json!({ "error": { "message": why } }).to_string();
        respond(&mut self.stream, status, "application/json", &body);
    }

    /// The last thing that it was told.
    fn last(&self) -> &str {
        let messages = self.body["messages"].as_array().expect("messages");
        messages.last().expect("one")["content"]
            .as_str()
            .expect("text")
    }

    fn is_agent(&self) -> bool {
        self.body["tools"].to_string().contains("read_page")
    }
}

fn respond(stream: &mut TcpStream, status: &str, kind: &str, body: &str) {
    let length = body.len();
    let _ = write!(
        stream,
        "HTTP/1.1 {status}\r\nContent-Type: {kind}\r\nContent-Length: {length}\r\n\
         Connection: close\r\n\r\n{body}"
    );
}

fn read(stream: &TcpStream) -> (String, Value) {
    let mut reader = BufReader::new(stream);
    let mut line = String::new();
    reader.read_line(&mut line).expect("a request");
    let mut length = 0;
    loop {
        let mut header = String::new();
        reader.read_line(&mut header).expect("a header");
        let Some((name, value)) = header.trim().split_once(": ") else {
            break;
        };
        if name.eq_ignore_ascii_case("content-length") {
            length = value.parse().expect("a length");
        }
    }
    let mut body = vec![0; length];
    reader.read_exact(&mut body).expect("a body");
    (line, serde_json::from_slice(&body).unwrap_or_default())
}

/// A server that leaves all that comes with tools to the test.
fn model() -> (String, Receiver<Asked>) {
    let listener = TcpListener::bind("127.0.0.1:0").expect("a free port");
    let address = format!("http://{}/v1", listener.local_addr().expect("an address"));
    let (send, asked) = channel();
    thread::spawn(move || {
        for mut stream in listener.incoming().flatten() {
            let (line, body) = read(&stream);
            if line.starts_with("GET") {
                let models = r#"{"data":[{"id":"small"},{"id":"large"}]}"#;
                respond(&mut stream, "200 OK", "application/json", models);
            } else if body.get("tools").is_some() {
                if send.send(Asked { body, stream }).is_err() {
                    return;
                }
            } else {
                Asked { body, stream }.say("Fine");
            }
        }
    });
    (address, asked)
}

// --- The page -----------------------------------------------------------------------------------

fn item(number: u32) -> ItemRef {
    ItemRef {
        document: 1,
        number,
    }
}

fn thing(number: u32, kind: ItemKind, name: &str) -> Item {
    Item {
        at: item(number),
        kind,
        name: name.to_string(),
        visible_name: None,
        name_truncated: false,
        value: None,
        options: Vec::new(),
        secret: false,
        submits: Submits::No,
        destination: None,
    }
}

const PLACE: PageRect = PageRect {
    x: 10.0,
    y: 20.0,
    w: 30.0,
    h: 40.0,
};

fn answer(what: &PageRequest) -> PageAnswer {
    let items = vec![
        thing(1, ItemKind::Button, "More"),
        thing(2, ItemKind::Button, "Buy now"),
    ];
    match what {
        PageRequest::Read { .. } => PageAnswer::Read(PageReading {
            document: 1,
            url: SHOP.to_string(),
            title: "Shop".to_string(),
            text: "[1 button] More\n[2 button] Buy now".to_string(),
            items,
            next: None,
            hidden_frames: Vec::new(),
        }),
        PageRequest::Locate(at) => PageAnswer::Located {
            seen: Seen {
                item: items[at.number as usize - 1].clone(),
                form: Vec::new(),
                form_action: None,
            },
            rect: PLACE,
        },
        PageRequest::Act { .. } | PageRequest::ScrollPage { .. } => PageAnswer::Acted,
        PageRequest::Find { .. } => PageAnswer::Found(items),
    }
}

fn backend() -> Backend {
    Backend::with(BlitzConfig::default(), in_memory(), None)
}

/// A connected Bolt with the shop shared, and a page that the test plays.
struct Play {
    rig: Rig,
    asked: Receiver<Asked>,
    waiting: VecDeque<Asked>,
    tab: TabId,
    /// What the engine was told.
    engine: Vec<MockCall>,
    /// Whether the page answers what it is asked, and whether it says when something was done.
    answers: bool,
    answers_acts: bool,
}

impl Play {
    fn new() -> Self {
        let (address, asked) = model();
        let mut rig = Rig::new(backend());
        rig.connect(&address, "small", KEY);
        let tab = rig.tab();
        rig.run(UiCommand::Browser(BrowserCommand::Navigate {
            tab_id: tab,
            input: SHOP.to_string(),
        }));
        rig.backend.mock().keep_journal();
        rig.turn();
        rig.press(Target::AiTabCheck(tab));
        assert_eq!(rig.ui.state.shared_tabs, [tab]);
        Self {
            rig,
            asked,
            waiting: VecDeque::new(),
            tab,
            engine: Vec::new(),
            answers: true,
            answers_acts: true,
        }
    }

    /// At work, after its agent has read the page.
    fn working() -> Self {
        let mut play = Self::new();
        play.start();
        play.reply("read_page", &json!({}));
        play.until_asked();
        play
    }

    fn start(&mut self) {
        self.rig.say("Look at the shop");
        self.plan();
        self.until_asked();
        assert!(self.waiting[0].is_agent());
    }

    fn plan(&mut self) {
        let agents = json!([{ "name": "Buyer", "work": "Look" }]);
        let plan = json!({ "agents": agents, "steps": ["Look around"] });
        self.reply("start_task", &plan);
    }

    fn turn(&mut self) {
        self.rig.turn();
        self.waiting.extend(self.asked.try_iter());
        let calls = self.rig.backend.mock().take_journal();
        for call in &calls {
            if let MockCall::Page(tab, request, what) = call
                && self.answers
                && (self.answers_acts || !matches!(what, PageRequest::Act { .. }))
            {
                self.page_says(*tab, *request, answer(what));
            }
        }
        self.engine.extend(calls);
    }

    fn page_says(&mut self, tab: TabId, request: RequestId, answer: PageAnswer) {
        self.report(PageNews::Answer {
            tab,
            request,
            answer,
        });
    }

    fn report(&mut self, news: PageNews) {
        self.rig.backend.mock().report([EngineEvent::Page(news)]);
    }

    fn until(&mut self, what: &str, done: impl Fn(&Self) -> bool) {
        let started = Instant::now();
        while !done(self) {
            assert!(started.elapsed() < PATIENCE, "waited too long for {what}");
            self.turn();
            thread::sleep(Duration::from_millis(1));
        }
    }

    fn until_asked(&mut self) {
        self.until("a question to the model", |play| !play.waiting.is_empty());
    }

    fn next(&mut self) -> Asked {
        self.until_asked();
        self.waiting.pop_front().expect("one")
    }

    fn reply(&mut self, name: &str, arguments: &Value) {
        self.next().call(name, arguments);
    }

    /// The page draws itself anew.
    fn draw(&mut self) {
        let frame = EngineEvent::NewFrameReady { tab_id: self.tab };
        self.rig.backend.mock().report([frame]);
    }

    /// Nothing more comes, for a moment.
    fn quiet(&mut self) {
        for _ in 0..200 {
            self.turn();
            thread::sleep(Duration::from_millis(1));
        }
        assert!(self.waiting.is_empty(), "the model was asked again");
    }

    fn click(&mut self, number: u32) {
        self.reply("click", &json!({ "item": number }));
    }

    fn until_card(&mut self) -> u64 {
        self.until("a card", |play| play.rig.card().is_some());
        self.rig.card().expect("a card").0
    }

    fn acts(&self) -> usize {
        let is_act =
            |call: &&MockCall| matches!(call, MockCall::Page(_, _, PageRequest::Act { .. }));
        self.engine.iter().filter(is_act).count()
    }

    fn finish(&mut self) {
        self.reply("finish", &json!({ "result": "All seen.", "done": true }));
        self.until("the end", |play| play.rig.ui.state.active_task().is_none());
    }

    fn status(&self) -> TaskStatus {
        self.rig.task().status()
    }

    fn go(&mut self, url: &str) {
        self.rig.run(UiCommand::Browser(BrowserCommand::Navigate {
            tab_id: self.tab,
            input: url.to_string(),
        }));
    }
}

// --- Tests --------------------------------------------------------------------------------------

#[test]
fn a_message_becomes_a_task_and_ends_with_closing_words() {
    let mut play = Play::new();
    assert!(play.rig.backend.model.pages_ready);
    play.start();
    assert_eq!(play.status(), TaskStatus::Working);
    let request = play.waiting[0].body.to_string();
    assert!(request.contains("Look at the shop"));
    play.reply("read_page", &json!({}));
    play.finish();

    let closing = play.next();
    assert!(!closing.is_agent());
    assert!(closing.last().contains("All seen."), "{}", closing.last());
    closing.say("There you go.");
    play.until("the closing words", |play| {
        play.rig.kept().contains("There you go.")
    });
    assert!(play.rig.panel().contains("All seen."));
    // What was done stays with the chat.
    let kept = play.rig.kept();
    assert!(kept.contains("All seen.") && kept.contains("There you go."));
    assert_eq!(play.rig.runner.count(), 0);
}

#[test]
fn without_a_task_nothing_is_asked_of_pages_and_nothing_wakes() {
    let mut play = Play::new();
    play.draw();
    play.quiet();
    let asks = |call: &MockCall| matches!(call, MockCall::Page(..));
    assert!(!play.engine.iter().any(asks));
    assert_eq!(play.rig.runner.next_wake(), None);
    assert_eq!(play.rig.backend.wakes_at(), None);
}

#[test]
fn nothing_is_clicked_before_the_person_says_yes() {
    let mut play = Play::working();
    play.click(2);
    let card = play.until_card();
    play.quiet();
    assert_eq!(play.acts(), 0);
    play.rig.later(Duration::from_secs(1));
    play.rig.press(Target::AiApprove(card));
    play.until("the click", |play| play.acts() == 1);
    // The tab was held before the click could lead anywhere.
    let guard = MockCall::Guard(play.tab, true);
    let guard = play.engine.iter().position(|call| *call == guard);
    let act = |call: &MockCall| matches!(call, MockCall::Page(_, _, PageRequest::Act { .. }));
    let act = play.engine.iter().position(act);
    assert!(guard.expect("a guard") < act.expect("an act"));
}

#[test]
fn an_answer_to_an_old_card_does_nothing() {
    let mut play = Play::working();
    play.click(2);
    let old = play.until_card();
    play.rig.press(Target::AiDecline(old));
    assert_eq!(play.rig.card(), None);
    play.quiet();
    play.rig.press(Target::AiPause);
    let elsewhere = json!({ "address": "https://elsewhere.example/" });
    play.reply("open_address", &elsewhere);
    let new = play.until_card();
    assert_ne!(old, new);
    play.rig.later(Duration::from_secs(1));
    // Neither from the panel, nor when it is late on its way here.
    play.rig.press(Target::AiApprove(old));
    let late = blitz_ui::AgentCommand::Approve(old);
    play.rig.run(UiCommand::Agent(late));
    play.quiet_acts();
    assert_eq!(play.rig.card().expect("the new card").0, new);
}

impl Play {
    fn quiet_acts(&mut self) {
        self.quiet();
        let left = |call: &MockCall| matches!(call, MockCall::Navigate(..));
        assert!(!self.engine.iter().any(left), "a page was opened");
        assert_eq!(self.acts(), 0, "something was clicked");
    }
}

#[test]
fn a_card_goes_when_its_task_stops_asking() {
    let mut play = Play::working();
    play.click(2);
    let card = play.until_card();
    // The page is another one now, so what the card is about is gone.
    play.go("https://elsewhere.example/");
    assert_eq!(play.rig.card(), None);
    play.turn();
    play.engine.clear();
    play.rig.later(Duration::from_secs(1));
    play.rig.press(Target::AiApprove(card));
    play.quiet_acts();
}

#[test]
fn the_person_comes_before_the_page() {
    let mut play = Play::working();
    // The page never says what became of the click, so its tab stays held.
    play.answers_acts = false;
    play.click(1);
    play.until("the click", |play| play.acts() == 1);
    play.engine.clear();

    play.go("https://elsewhere.example/");
    play.turn();
    let unguarded = MockCall::Guard(play.tab, false);
    let unguarded = play.engine.iter().position(|call| *call == unguarded);
    let left = |call: &MockCall| matches!(call, MockCall::Navigate(..));
    let left = play.engine.iter().position(left);
    let order = (unguarded.expect("let go"), left.expect("left"));
    assert!(order.0 < order.1, "{:?}", play.engine);
    // The person has taken over.
    assert_eq!(play.status(), TaskStatus::Paused);

    // For each way to take a page elsewhere.
    let tab = play.tab;
    for command in [
        BrowserCommand::GoBack(tab),
        BrowserCommand::GoForward(tab),
        BrowserCommand::Reload(tab),
        BrowserCommand::Stop(tab),
    ] {
        play.rig.runner.log.clear();
        play.rig.run(UiCommand::Browser(command));
        play.rig.place("person", |step| {
            *step == Step::Told(Input::PersonActed(tab))
        });
    }
}

#[test]
fn tasks_hear_of_the_tabs_right_after_going_somewhere() {
    let mut play = Play::working();
    let to = "https://elsewhere.example/";
    play.reply("open_address", &json!({ "address": to }));
    let card = play.until_card();
    play.rig.later(Duration::from_secs(1));
    play.rig.press(Target::AiApprove(card));
    play.until_asked();
    let went = play.rig.place("way there", |step| {
        matches!(step, Step::Asked(Output::Browse(Browse::Open { .. })))
    });
    // Nothing else is told in between, and it is about the new address.
    let mut after = play.rig.runner.log[went..].iter();
    let told = after.find_map(|(_, step)| match step {
        Step::Told(input) => Some(input),
        Step::Asked(_) => None,
    });
    let Some(Input::Tabs { tabs, .. }) = told else {
        panic!("told {told:?} first");
    };
    assert_eq!(tabs[0].url, to);
}

#[test]
fn sharing_and_leaving_tabs_is_told_at_once() {
    let mut play = Play::working();
    let last_shared = |play: &Play| {
        let mut log = play.rig.runner.log.iter().rev();
        log.find_map(|(_, step)| match step {
            Step::Told(Input::Tabs { tabs, active }) => Some((tabs[0].shared, *active)),
            _ => None,
        })
    };
    play.rig.press(Target::AiRemoveTab(play.tab));
    assert_eq!(last_shared(&play), Some((false, Some(play.tab))));
    play.rig.press(Target::AiTabCheck(play.tab));
    assert_eq!(last_shared(&play), Some((true, Some(play.tab))));
    let open = BrowserCommand::OpenTab {
        url: "https://news.example/".to_string(),
        title: None,
        activate: true,
    };
    play.rig.run(UiCommand::Browser(open));
    let active = play.rig.tab();
    assert_ne!(active, play.tab);
    assert_eq!(last_shared(&play), Some((true, Some(active))));
}

#[test]
fn tasks_hear_of_the_tabs_also_if_nothing_came_of_it() {
    let mut play = Play::working();
    play.rig.runner.log.clear();
    let nothing = Output::Browse(Browse::Close(TabId(99)));
    play.rig.bolt().carry_out(1, vec![nothing]);
    play.rig.bolt().tabs_changed();
    let told = &play.rig.runner.log[1].1;
    assert!(matches!(told, Step::Told(Input::Tabs { .. })), "{told:?}");
}

#[test]
fn a_card_goes_with_its_tab() {
    let mut play = Play::working();
    let open = BrowserCommand::OpenTab {
        url: "https://news.example/".to_string(),
        title: None,
        activate: false,
    };
    play.rig.run(UiCommand::Browser(open));
    let tabs = &play.rig.backend.model.tabs;
    let other = tabs.iter().map(|tab| tab.id).find(|id| *id != play.tab);
    play.rig.press(Target::AiTabCheck(other.expect("a tab")));
    play.click(2);
    play.until_card();
    play.rig.press(Target::AiRemoveTab(play.tab));
    assert_eq!(play.rig.card(), None);
    assert_eq!(play.status(), TaskStatus::Working, "nobody paused it");
    play.quiet_or_asked();
    assert_eq!(play.acts(), 0);
}

#[test]
fn a_late_word_of_an_old_task_stays_unseen() {
    let mut play = Play::working();
    play.click(1);
    play.until("the click", |play| play.acts() == 1);
    play.rig.press(Target::AiStop);
    let panel = play.rig.panel();
    let late = || vec![Output::Show(Shown::Said("Too late".to_string()))];
    play.rig.bolt().carry_out(1, late());
    assert_eq!(play.rig.panel(), panel);
    play.waiting.clear();
    play.start();
    play.rig.bolt().carry_out(1, late());
    assert!(!play.rig.panel().contains("Too late"));
    play.rig.bolt().carry_out(2, late());
    assert!(play.rig.panel().contains("Too late"));
}

#[test]
fn an_old_task_leaves_the_guard_of_a_new_one_on() {
    let mut play = Play::working();
    play.click(1);
    play.until("the click", |play| play.acts() == 1);
    play.rig.press(Target::AiStop);
    play.waiting.clear();
    play.start();
    play.reply("read_page", &json!({}));
    play.answers_acts = false;
    play.click(1);
    play.until("the second click", |play| play.acts() == 2);
    play.engine.clear();
    play.rig.later(Duration::from_secs(5));
    play.turn();
    assert_eq!(play.rig.runner.count(), 1, "the old one is gone");
    let off = MockCall::Guard(play.tab, false);
    assert!(!play.engine.contains(&off), "{:?}", play.engine);
}

/// Clicks something harmless, and has the page open a window.
fn with_a_new_window(play: &mut Play) -> TabId {
    play.click(1);
    play.until("the click", |play| play.acts() == 1);
    open_window(play)
}

fn open_window(play: &mut Play) -> TabId {
    let news: Vec<TabId> = play.rig.backend.model.tabs.iter().map(|t| t.id).collect();
    let next = TabId(news.iter().map(|tab| tab.0).max().expect("a tab") + 1);
    let opener = Some(play.tab);
    let url = String::new();
    // Like the engine, which holds what a window begins with.
    let what = HeldWhat::Page {
        url: "https://ads.example/".to_string(),
    };
    play.rig.backend.mock().report([
        EngineEvent::WebViewOpened { url, opener },
        EngineEvent::Page(PageNews::Held {
            tab: next,
            id: HeldId(5),
            what,
        }),
    ]);
    play.turn();
    next
}

#[test]
fn a_window_that_an_agents_click_opened_stays_empty_and_behind() {
    let mut play = Play::working();
    let window = with_a_new_window(&mut play);
    play.turn();
    assert!(play.rig.ui.state.shared_tabs.contains(&window));
    assert!(!play.engine.contains(&MockCall::AnswerHeld(HeldId(5), true)));
    assert!(!play.engine.contains(&MockCall::Guard(window, false)));
    // The person sees the same tab as before.
    assert_eq!(play.rig.tab(), play.tab);
    // Declining the held new-site load refuses it explicitly.
    let card = play.until_card();
    assert!(play.rig.card().expect("card").1.contains("ads.example"));
    play.rig.press(Target::AiDecline(card));
    play.turn();
    let refused = MockCall::AnswerHeld(HeldId(5), false);
    assert!(play.engine.contains(&refused), "{:?}", play.engine);
}

#[test]
fn a_window_too_many_is_closed_before_it_is_let_go() {
    let mut play = Play::working();
    let mut window = with_a_new_window(&mut play);
    for _ in 0..40 {
        if play.rig.backend.model.tab(window).is_none() {
            break;
        }
        play.engine.clear();
        play.rig.runner.log.clear();
        window = open_window(&mut play);
    }
    play.turn();
    assert!(play.rig.backend.model.tab(window).is_none(), "still open");
    let find = |what: MockCall| {
        let at = play.engine.iter().position(|call| *call == what);
        at.unwrap_or_else(|| panic!("no {what:?} in {:?}", play.engine))
    };
    assert!(find(MockCall::Close(window)) < find(MockCall::Guard(window, false)));
    find(MockCall::AnswerHeld(HeldId(5), false));
    assert_eq!(play.rig.tab(), play.tab);
    let tabs = play.rig.place("tabs", |step| match step {
        Step::Told(Input::Tabs { tabs, .. }) => tabs.iter().any(|tab| tab.id == window),
        _ => false,
    });
    let opened = play.rig.place("window", |step| {
        matches!(step, Step::Told(Input::Page(PageNews::Opened { .. })))
    });
    assert!(tabs < opened, "a task has to know the tab first");
}

#[test]
fn nothing_stays_held_after_the_last_task() {
    let mut play = Play::working();
    play.finish();
    play.until("its last guard", |play| play.rig.runner.count() == 0);
    play.engine.clear();
    let window = open_window(&mut play);
    play.turn();
    let calls = &play.engine;
    assert!(calls.contains(&MockCall::Guard(window, false)), "{calls:?}");
    let refused = MockCall::AnswerHeld(HeldId(5), false);
    assert!(calls.contains(&refused), "{calls:?}");
}

#[test]
fn a_stopped_task_hears_on_but_says_nothing_more() {
    let mut play = Play::working();
    play.click(1);
    play.until("the click", |play| play.acts() == 1);
    play.rig.press(Target::AiStop);
    assert_eq!(play.status(), TaskStatus::Finished);
    assert_eq!(play.rig.runner.count(), 1, "something may still follow");
    let guards = |play: &Play| {
        let guard = |call: &&MockCall| matches!(call, MockCall::Guard(..));
        play.engine.iter().rfind(guard).cloned()
    };
    assert_eq!(guards(&play), Some(MockCall::Guard(play.tab, true)));
    // The next one starts while the first is still leaving.
    while !play.waiting.is_empty() {
        play.waiting.pop_front();
    }
    play.start();
    assert_eq!(play.rig.runner.count(), 2);
    let panel = play.rig.panel();

    // What the first one's click led to is refused, and nothing of it shows.
    let what = HeldWhat::Page {
        url: "https://elsewhere.example/".to_string(),
    };
    play.report(PageNews::Held {
        tab: play.tab,
        id: HeldId(8),
        what,
    });
    play.turn();
    play.turn();
    let refused = MockCall::AnswerHeld(HeldId(8), false);
    assert!(play.engine.contains(&refused), "{:?}", play.engine);
    let is_held = |input: &Input| matches!(input, Input::Page(PageNews::Held { .. }));
    assert!(play.rig.was_told(1, is_held) && !play.rig.was_told(2, is_held));
    assert_eq!(play.rig.panel(), panel);
    assert_eq!(play.rig.card(), None);

    // At the end it goes by itself, and leaves the new one alone.
    play.rig.later(Duration::from_secs(17));
    assert_eq!(play.rig.runner.count(), 1);
    assert_eq!(play.status(), TaskStatus::Working);
    play.turn();
    assert_eq!(guards(&play), Some(MockCall::Guard(play.tab, false)));
}

#[test]
fn a_new_task_is_told_when_a_stopped_task_refuses_its_load() {
    let mut play = Play::working();
    // The page never says what came of the click, so the stopped task keeps its guard, however
    // long this test takes.
    play.answers_acts = false;
    play.click(1);
    play.until("the click", |play| play.acts() == 1);
    play.rig.press(Target::AiStop);
    play.answers_acts = true;
    assert_eq!(play.rig.runner.count(), 1);
    while !play.waiting.is_empty() {
        play.waiting.pop_front();
    }

    // The new task starts, reads, and acts on the same tab while the old stopped task still guards it.
    play.start();
    assert_eq!(play.rig.runner.count(), 2);
    play.reply("read_page", &json!({}));
    play.until_asked();
    play.click(1);
    play.until("the second task's click", |play| play.acts() == 2);

    let what = HeldWhat::Page {
        url: "https://shop.example/next".to_string(),
    };
    play.report(PageNews::Held {
        tab: play.tab,
        id: HeldId(8),
        what,
    });
    play.turn();
    play.turn();

    let refused = MockCall::AnswerHeld(HeldId(8), false);
    assert!(play.engine.contains(&refused), "{:?}", play.engine);
    let told_refused =
        |input: &Input| matches!(input, Input::LoadRefused { tab, .. } if *tab == play.tab);
    assert!(
        play.rig.was_told(2, told_refused),
        "new task was not told its load was refused: {:#?}",
        play.rig.runner.log
    );

    // The new agent sees the explanation on its next model request.
    play.rig.later(Duration::from_secs(1));
    let next = play.next();
    let seen = next.body["messages"].to_string();
    assert!(
        seen.contains("previous task was still shutting down") && seen.contains("try again"),
        "{seen}"
    );
}

#[test]
fn a_stopped_task_stays_in_the_chat() {
    let mut play = Play::working();
    play.click(1);
    play.until("the click", |play| play.acts() == 1);
    play.until_asked();
    play.waiting.clear();
    play.rig.press(Target::AiStop);
    let kept = play.rig.kept();
    assert!(kept.contains("Look around"), "{kept}");
    // No closing words were asked for.
    play.quiet();
}

#[test]
fn trying_again_never_does_a_task_again() {
    for stops in [false, true] {
        let mut play = Play::working();
        if stops {
            play.waiting.clear();
            play.rig.press(Target::AiStop);
        } else {
            play.finish();
            play.next().say("There you go.");
            play.until("the closing words", |play| {
                play.rig.kept().contains("There you go.")
            });
        }
        let last = play.rig.ui.state.conversation.len() - 1;
        play.rig.press(Target::AiRetry(last));
        if play.next_is_none() {
            // The panel offers no way to try again here.
            play.rig.run(UiCommand::Chat(ChatCommand::Retry));
        }
        // The model wants to do it all over again.
        play.plan();
        let again = play.next();
        assert!(!again.is_agent());
        assert!(again.last().contains("new message"), "{}", again.last());
        assert_eq!(play.rig.ui.state.tasks.len(), 1);
        again.say("It’s done already.");
        play.until("words", |play| play.rig.kept().contains("done already"));
        assert!(
            play.rig.kept().contains("Look around"),
            "the record is lost"
        );

        // Asking for it anew is something else.
        play.start();
        assert_eq!(play.rig.ui.state.tasks.len(), 2);
    }
}

impl Play {
    fn next_is_none(&mut self) -> bool {
        for _ in 0..300 {
            self.turn();
            if !self.waiting.is_empty() {
                return false;
            }
            thread::sleep(Duration::from_millis(1));
        }
        true
    }
}

#[test]
fn three_bad_plans_are_enough() {
    let mut play = Play::new();
    play.rig.say("Look at the shop");
    for count in 0..3 {
        assert_eq!(play.rig.ui.state.ai_notices, []);
        let asked = play.next();
        if count > 0 {
            assert!(asked.last().contains("agents"), "{}", asked.last());
        }
        asked.call("start_task", &json!({ "agents": [], "steps": [] }));
    }
    play.until("the message", |play| {
        !play.rig.ui.state.ai_notices.is_empty()
    });
    let [AiNotice::Failed { title, .. }] = play.rig.ui.state.ai_notices.as_slice() else {
        panic!("{:?}", play.rig.ui.state.ai_notices);
    };
    assert_eq!(title, "Bolt couldn’t start the task");
    play.quiet();
    assert_eq!(play.rig.ui.state.tasks.len(), 0);
}

#[test]
fn without_a_shared_tab_the_model_has_to_ask_for_one() {
    let mut play = Play::new();
    play.rig.press(Target::AiRemoveTab(play.tab));
    play.rig.say("Look at the shop");
    play.plan();
    let again = play.next();
    let told = again.last();
    assert!(told.contains("share"), "{told}");
    again.say("Please share the tab with me.");
    play.until("the words", |play| {
        play.rig.panel().contains("Please share")
    });
    assert_eq!(play.rig.ui.state.tasks.len(), 0);
    assert_eq!(play.rig.runner.count(), 0);
}

#[test]
fn a_model_without_tools_ends_the_task_plainly() {
    let mut play = Play::new();
    play.start();
    play.next().refuse("this model does not support tools");
    play.until("the end", |play| play.rig.ui.state.active_task().is_none());
    assert!(!play.rig.backend.model.pages_ready);
    assert!(play.rig.panel().contains("tools"), "{}", play.rig.panel());
    // It is still known after connecting to the same model again.
    let details = play.rig.backend.assistant().expect("a connection");
    play.rig.connect(&details.address, "small", KEY);
    assert!(!play.rig.backend.model.pages_ready);
    // Another one may have them.
    let other = ChatCommand::UseModel("large".to_string());
    play.rig.run(UiCommand::Chat(other));
    assert!(play.rig.backend.model.pages_ready);
}

#[test]
fn leaving_the_model_or_the_chat_stops_the_task_first() {
    let commands = [
        ChatCommand::Disconnect,
        ChatCommand::UseModel("large".to_string()),
        ChatCommand::New,
    ];
    for command in commands {
        let mut play = Play::working();
        play.rig.run(UiCommand::Chat(command.clone()));
        assert!(
            play.rig.was_told(1, |input| *input == Input::Stop),
            "{command:?}"
        );
        assert_eq!(play.rig.ui.state.active_task().map(Task::status), None);
    }
    // Quitting puts the chat away.
    let mut play = Play::working();
    play.rig.bolt().put_chat_away();
    assert!(play.rig.was_told(1, |input| *input == Input::Stop));
}

#[test]
fn a_cursor_stays_on_its_item_one_question_at_a_time() {
    let mut play = Play::working();
    play.click(1);
    play.until("the click", |play| play.acts() == 1);
    let places = &play.rig.backend.model.page_items;
    assert_eq!(places.len(), 1);
    assert_eq!(places[0].element, "1:1");
    play.answers = false;
    play.turn();
    play.engine.clear();
    let own = |play: &Play| -> Vec<RequestId> {
        let own = |call: &MockCall| match call {
            MockCall::Page(_, request, PageRequest::Locate(_)) if request.0 >= 1 << 63 => {
                Some(*request)
            }
            _ => None,
        };
        play.engine.iter().filter_map(own).collect()
    };
    for _ in 0..3 {
        play.draw();
        play.rig.later(Duration::from_millis(200));
        play.turn();
    }
    let asked = own(&play);
    assert_eq!(asked.len(), 1, "it waits for the answer");
    let mut moved = answer(&PageRequest::Locate(item(1)));
    if let PageAnswer::Located { rect, .. } = &mut moved {
        rect.y = 300.0;
    }
    play.page_says(play.tab, asked[0], moved);
    play.rig.later(Duration::from_millis(200));
    assert!((play.rig.backend.model.page_items[0].rect.y - 300.0).abs() < 0.01);
    play.turn();
    assert_eq!(own(&play).len(), 2, "the page had moved again since");
}

#[test]
fn the_key_shows_nowhere() {
    let mut play = Play::new();
    play.start();
    let agent = play.next();
    agent.refuse(&format!("bad key {KEY} for this call"));
    play.until("another try or the end", |play| {
        !play.waiting.is_empty() || play.rig.ui.state.active_task().is_none()
    });
    if !play.waiting.is_empty() {
        play.next().refuse(&format!("bad key {KEY} for this call"));
        play.until("the end", |play| play.rig.ui.state.active_task().is_none());
    }
    play.quiet_or_asked();
    let all = format!("{}{}", play.rig.panel(), play.rig.kept());
    assert!(!all.contains(KEY), "{all}");
    for asked in &play.waiting {
        assert!(!asked.body.to_string().contains(KEY));
    }
}

impl Play {
    fn quiet_or_asked(&mut self) {
        for _ in 0..100 {
            self.turn();
            thread::sleep(Duration::from_millis(1));
        }
    }
}

#[test]
fn the_app_wakes_for_what_pages_owe_an_answer_to() {
    let mut backend = backend();
    backend.open_new_tab();
    let tab = backend.model.active_tab.expect("a tab");
    let ask = |backend: &mut Backend, number| {
        backend.page_request(tab, RequestId(number), PageRequest::Read { from: 0 });
        assert!(backend.needs_sync(), "it can have answered at once");
        backend.spin_and_sync().page
    };
    // Without real pages, the answer comes at once, and nothing is left to wait for.
    let news = ask(&mut backend, 1);
    assert!(
        matches!(news.as_slice(), [PageNews::Answer { .. }]),
        "{news:?}"
    );
    assert!(!backend.needs_sync());
    assert_eq!(backend.wakes_at(), None);

    // A page that says nothing is given up after 15 seconds, for which something has to wake.
    backend.mock().keep_journal();
    assert_eq!(ask(&mut backend, 2), []);
    let wake = backend.wakes_at().expect("a wake-up") - Instant::now();
    assert!(wake > Duration::from_secs(14) && wake < Duration::from_secs(16));

    // Each of these can bring about news without a word from the engine.
    backend.answer_held(HeldId(1), true);
    assert!(backend.needs_sync());
    backend.spin_and_sync();
    backend.set_guarded(tab, false);
    assert!(backend.needs_sync());
}

// --- What a chat keeps ---------------------------------------------------------------------------

impl Play {
    /// Leave the chat and open it again, as after a restart.
    fn reopen(&mut self) {
        let chat = self.rig.backend.model.chat.expect("a saved chat");
        self.rig.run(UiCommand::Chat(ChatCommand::New));
        self.rig.run(UiCommand::Chat(ChatCommand::Open(chat)));
        self.rig.layout();
        assert!(!self.rig.ui.state.conversation.is_empty());
    }

    fn close_with(&mut self, words: &str) {
        self.next().say(words);
        self.until("the closing words", |play| play.rig.kept().contains(words));
    }

    /// What the last reply offers.
    fn offers_retry(&self) -> bool {
        let last = self.rig.ui.state.conversation.len() - 1;
        let scene = self.rig.ui.scene();
        scene.region(Target::AiRetry(last)).is_some()
    }

    /// Try again in every way there is.
    fn retry_everywhere(&mut self) {
        let last = self.rig.ui.state.conversation.len() - 1;
        self.rig.press(Target::AiRetry(last));
        self.rig.press(Target::AiRetry(0));
        self.rig.ui.state.ai_notices.push(AiNotice::Failed {
            title: String::new(),
            detail: String::new(),
            needs_edit: false,
        });
        self.rig.press(Target::AiNoticeAction(0, 0));
        self.rig.ui.state.ai_notices.clear();
        self.rig.run(UiCommand::Chat(ChatCommand::Retry));
    }
}

#[test]
fn a_reopened_chat_keeps_the_record_of_its_task() {
    for stops in [false, true] {
        let mut play = Play::working();
        if stops {
            play.waiting.clear();
            play.rig.press(Target::AiStop);
        } else {
            play.finish();
            play.close_with("There you go.");
        }
        play.reopen();
        let shown = play.rig.ui.state.conversation.clone();
        play.retry_everywhere();
        assert!(play.next_is_none(), "the model was asked again");
        assert!(
            play.rig.kept().contains("Look around"),
            "{}",
            play.rig.kept()
        );
        assert_eq!(play.rig.ui.state.conversation, shown);
        assert!(!play.rig.ui.state.ai_status.is_answering());
        assert!(!play.offers_retry());

        // On the disk too, and the model gets it with the next message.
        play.reopen();
        play.rig.say("Was that done?");
        let asked = play.next();
        let sent = asked.body["messages"].to_string();
        assert!(sent.contains("Look around"), "{sent}");
        asked.say("Yes, it was.");
        play.until("the answer", |play| {
            play.rig.kept().contains("Yes, it was.")
        });
        play.reopen();
        assert!(play.rig.kept().contains("Look around"));
        assert!(play.offers_retry(), "this answer has no record");
    }
}

#[test]
fn trying_again_keeps_the_saved_record_until_there_is_a_new_answer() {
    let mut play = Play::working();
    play.finish();
    play.close_with("There you go.");
    let last = play.rig.ui.state.conversation.len() - 1;
    play.rig.press(Target::AiRetry(last));
    play.until_asked();
    // Blitz could crash here.
    let chat = play.rig.backend.model.chat.expect("a saved chat");
    let saved = format!("{:?}", play.rig.backend.open_chat(chat));
    assert!(saved.contains("Look around"), "{saved}");
}

#[test]
fn the_last_message_of_a_reopened_chat_starts_no_task() {
    let mut play = Play::new();
    play.rig.say("Look at the shop");
    play.close_with("What for?");
    play.reopen();
    assert!(play.offers_retry());
    let last = play.rig.ui.state.conversation.len() - 1;
    play.rig.press(Target::AiRetry(last));
    play.plan();
    let again = play.next();
    assert!(!again.is_agent());
    assert!(again.last().contains("new message"), "{}", again.last());
    assert_eq!(play.rig.runner.count(), 0);
}

// --- What a task gets to know --------------------------------------------------------------------

#[test]
fn a_task_gets_only_what_the_person_typed_as_their_request() {
    let mut play = Play::new();
    let open = BrowserCommand::OpenTab {
        url: "https://news.example/".to_string(),
        title: None,
        activate: false,
    };
    play.rig.run(UiCommand::Browser(open));
    let typed = "Compare with https://typed.example/";
    play.rig.say(typed);
    play.plan();
    let agent = play.next();
    assert!(agent.is_agent());
    let messages = agent.body["messages"].as_array().expect("messages");
    let job = messages[1]["content"].as_str().expect("text");
    let request = format!("The user's request:\n{typed}\n\nYour job:");
    assert!(job.starts_with(&request), "{job}");
    // What they typed counts as a yes to going there. Nothing else does.
    agent.call(
        "open_address",
        &json!({ "address": "https://typed.example/" }),
    );
    let went = |call: &MockCall| matches!(call, MockCall::Navigate(..));
    play.until("the way there", |play| play.engine.iter().any(went));
    assert_eq!(play.rig.card(), None);
    play.reply(
        "open_address",
        &json!({ "address": "https://news.example/" }),
    );
    play.until_card();
}

#[test]
fn a_task_hears_when_an_address_is_in_doubt() {
    let mut play = Play::working();
    let doubt = EngineEvent::AddressInDoubt {
        tab_id: play.tab,
        claimed: "https://bank.example/".to_string(),
        replace_current: true,
    };
    play.rig.backend.mock().report([doubt]);
    play.turn();
    let mut log = play.rig.runner.log.iter().rev();
    let told = log.find_map(|(_, step)| match step {
        Step::Told(Input::Tabs { tabs, .. }) => Some(tabs[0].address),
        _ => None,
    });
    assert_eq!(told, Some(AddressState::Doubtful));
}

#[test]
fn a_task_that_nobody_can_see_starts_paused() {
    let mut play = Play::new();
    play.rig.say("Look at the shop");
    play.until_asked();
    play.rig.ui.state.connect.editing = true;
    play.plan();
    play.until("the task", |play| !play.rig.ui.state.tasks.is_empty());
    assert_eq!(play.status(), TaskStatus::Paused);
    assert!(play.rig.was_told(1, |input| *input == Input::Pause));
}

#[test]
fn what_pops_up_after_an_agents_click_goes_to_its_task() {
    let mut play = Play::working();
    play.answers_acts = false;
    play.click(1);
    play.until("the click", |play| play.acts() == 1);
    play.report(PageNews::Dialog {
        tab: play.tab,
        id: ControlId(3),
        site: "shop.example".to_string(),
        kind: DialogKind::Confirm,
        message: "Really?".to_string(),
    });
    play.report(PageNews::Dropdown {
        tab: play.tab,
        id: ControlId(4),
        at: PLACE,
        choices: Vec::new(),
        chosen: Vec::new(),
        several: false,
    });
    play.turn();
    let is_dialog = |input: &Input| matches!(input, Input::Page(PageNews::Dialog { .. }));
    let is_list = |input: &Input| matches!(input, Input::Page(PageNews::Dropdown { .. }));
    assert!(play.rig.was_told(1, is_dialog) && play.rig.was_told(1, is_list));
    assert!(play.rig.dialogs.is_empty() && play.rig.backend.model.dialog.is_none());
}

#[test]
fn a_choice_in_a_pages_list_is_the_persons_act() {
    let mut play = Play::working();
    play.answers_acts = false;
    play.click(1);
    play.until("the click", |play| play.acts() == 1);
    play.engine.clear();
    let id = ControlId(4);
    play.rig.backend.model.dropdown = Some(PageDropdown {
        id,
        at: Rect::new(0.0, 0.0, 10.0, 10.0),
        choices: Vec::new(),
        chosen: Vec::new(),
        several: false,
    });
    let chosen = Some(vec![0]);
    let choose = PageCommand::Choose {
        id,
        chosen: chosen.clone(),
    };
    play.rig.run(UiCommand::Page(choose));
    let tab = play.tab;
    assert!(
        play.rig
            .was_told(1, |input| *input == Input::PersonActed(tab))
    );
    play.turn();
    let find = |what: MockCall| play.engine.iter().position(|call| *call == what);
    let unguarded = find(MockCall::Guard(tab, false)).expect("let go");
    let answered = find(MockCall::AnswerDropdown(id, chosen)).expect("an answer");
    assert!(unguarded < answered, "{:?}", play.engine);
}

// --- When a task ends or waits -------------------------------------------------------------------

#[test]
fn connecting_or_deleting_the_chat_stops_the_task_first() {
    let mut play = Play::working();
    let nowhere = ConnectRequest {
        address: "http://127.0.0.1:1/v1".to_string(),
        model: "small".to_string(),
        key: String::new(),
        keep_key: false,
    };
    play.rig.run(UiCommand::Chat(ChatCommand::Connect(nowhere)));
    assert!(play.rig.was_told(1, |input| *input == Input::Stop));
    assert_eq!(play.status(), TaskStatus::Finished);
    play.until("the failure", |play| {
        matches!(play.rig.ui.state.connect.status, ConnectStatus::Failed(_))
    });
    let panel = play.rig.panel();
    assert!(!panel.contains("was changed"), "nothing was: {panel}");
    assert!(panel.contains("Connect"), "it says why: {panel}");

    let mut play = Play::working();
    let chat = play.rig.backend.model.chat.expect("a saved chat");
    // Another chat has nothing to do with it.
    play.rig.run(UiCommand::Chat(ChatCommand::Delete(chat + 1)));
    assert!(!play.rig.was_told(1, |input| *input == Input::Stop));
    play.rig.run(UiCommand::Chat(ChatCommand::Delete(chat)));
    assert!(play.rig.was_told(1, |input| *input == Input::Stop));
}

#[test]
fn only_a_failure_that_can_pass_is_tried_again_and_the_app_wakes_for_it() {
    let mut play = Play::new();
    play.start();
    play.next()
        .fail("503 Service Unavailable", "too much to do");
    let failed = |input: &Input| matches!(input, Input::ReplyFailed { .. });
    play.until("the failure", |play| play.rig.was_told(1, failed));
    assert_eq!(play.status(), TaskStatus::Working);
    let bolt = play.rig.bolt();
    let wake = bolt.wakes_at().expect("a wake-up") - bolt.now;
    assert!(wake > Duration::from_secs(3) && wake <= Duration::from_secs(5));
    play.rig.later(Duration::from_secs(5));
    play.until_asked();

    play.next().fail("401 Unauthorized", "no such key");
    play.until("the end", |play| play.rig.ui.state.active_task().is_none());

    // At once, if there is no hope from the start.
    let mut play = Play::new();
    play.start();
    play.next().fail("401 Unauthorized", "no such key");
    play.until("the failure", |play| play.rig.was_told(1, failed));
    assert_eq!(play.status(), TaskStatus::Finished);
}

// --- The order of what is told -------------------------------------------------------------------

#[test]
fn tasks_hear_of_the_tabs_before_a_failed_reply() {
    for (status, why) in [
        ("401 Unauthorized", "no such key"),
        ("400 Bad Request", "this model does not support tools"),
    ] {
        let mut play = Play::new();
        play.start();
        play.rig.runner.log.clear();
        play.next().fail(status, why);
        // Nobody has told the task yet.
        play.rig.backend.open_new_tab();
        let new = play.rig.tab();
        let failed = |input: &Input| matches!(input, Input::ReplyFailed { .. });
        while !play.rig.was_told(1, failed) {
            let news = play.rig.news.recv_timeout(PATIENCE).expect("news");
            play.rig.bolt().chat_news(news);
        }
        let tabs = play.rig.place(
            "tabs",
            |step| matches!(step, Step::Told(Input::Tabs { active, .. }) if *active == Some(new)),
        );
        let failed = play.rig.place(
            "failure",
            |step| matches!(step, Step::Told(input) if failed(input)),
        );
        assert!(tabs < failed, "{why}");
    }
}

#[test]
fn a_window_that_opens_during_a_command_stays_behind() {
    let mut play = Play::working();
    let open = BrowserCommand::OpenTab {
        url: "https://news.example/".to_string(),
        title: None,
        activate: false,
    };
    play.rig.run(UiCommand::Browser(open));
    let tabs = &play.rig.backend.model.tabs;
    let other = tabs.iter().map(|tab| tab.id).find(|id| *id != play.tab);
    let other = other.expect("a tab");
    play.click(1);
    play.until("the click", |play| play.acts() == 1);
    let pin = BrowserCommand::SetPinned {
        tab_id: play.tab,
        pinned: true,
    };
    // The person stays, or goes elsewhere in that moment.
    for (command, showing) in [(pin, play.tab), (BrowserCommand::ActivateTab(other), other)] {
        let tabs = play.rig.backend.model.tabs.len();
        for _ in 0..2 {
            let window = EngineEvent::WebViewOpened {
                url: String::new(),
                opener: Some(play.tab),
            };
            play.rig.backend.mock().report([window]);
        }
        play.rig.run(UiCommand::Browser(command));
        assert_eq!(play.rig.backend.model.tabs.len(), tabs + 2);
        play.turn();
        assert_eq!(play.rig.tab(), showing);
    }
}

// --- The demo ------------------------------------------------------------------------------------

#[cfg(feature = "capture")]
mod demo {
    use blitz_ui::EXPENSES_URL;

    use super::*;
    use crate::capture::Capture;

    /// `blitz --demo` up to its card.
    fn at_the_card() -> (Rig, u64) {
        let capture = Capture::from_args(&["--demo".to_string()]).expect("the demo");
        let mut rig = Rig::new(capture.backend());
        capture.stage(&mut rig.ui, &mut rig.backend);
        let mut tabs = rig.backend.model.tabs.iter();
        let tab = tabs.find(|tab| tab.url == EXPENSES_URL).expect("the page");
        rig.press(Target::AiTabCheck(tab.id));
        rig.press(Target::Send);
        for _ in 0..100 {
            if rig.card().is_some() {
                break;
            }
            rig.later(Duration::from_millis(250));
        }
        // It stays for as long as it takes.
        for _ in 0..5 {
            rig.later(Duration::from_secs(1));
            rig.bolt().tabs_changed();
        }
        assert_eq!(rig.task().status(), TaskStatus::NeedsApproval);
        let (card, _) = rig.card().expect("the card");
        assert!(!is_submitted(&rig));
        (rig, card)
    }

    fn is_submitted(rig: &Rig) -> bool {
        rig.backend
            .model
            .expenses
            .as_ref()
            .expect("a page")
            .submitted
    }

    fn allow(rig: &mut Rig, card: u64) {
        rig.press(Target::AiApprove(card));
        for _ in 0..20 {
            rig.later(Duration::from_millis(250));
        }
        assert_eq!(rig.task().status(), TaskStatus::Finished);
        assert!(is_submitted(rig));
    }

    #[test]
    fn the_demo_waits_at_its_card_and_goes_on_after_allow() {
        let (mut rig, card) = at_the_card();
        allow(&mut rig, card);
    }

    #[test]
    fn the_demo_submits_nothing_after_not_yet() {
        let (mut rig, card) = at_the_card();
        rig.press(Target::AiDecline(card));
        for _ in 0..20 {
            rig.later(Duration::from_secs(1));
        }
        assert_eq!(rig.task().status(), TaskStatus::Paused);
        assert!(!is_submitted(&rig));
        // The question is still there once the person goes on.
        rig.press(Target::AiPause);
        rig.later(Duration::from_secs(1));
        assert_eq!(rig.task().status(), TaskStatus::NeedsApproval);
        allow(&mut rig, card);
    }
}

// --- Task 15: Tabs and questions in the app ----------------------------------------------------

#[test]
fn tabs_are_told_before_page_opened_and_window_is_shared() {
    let mut play = Play::working();
    play.click(1);
    play.until("the click", |play| play.acts() == 1);
    play.engine.clear();
    play.rig.runner.log.clear();

    let window = open_window(&mut play);
    play.turn();

    // Tabs must be told containing the new window BEFORE Page(Opened).
    let tabs_at = play.rig.place("tabs containing window", |step| match step {
        Step::Told(Input::Tabs { tabs, .. }) => tabs.iter().any(|tab| tab.id == window),
        _ => false,
    });
    let opened_at = play.rig.place("page opened", |step| {
        matches!(step, Step::Told(Input::Page(PageNews::Opened { tab, .. })) if *tab == window)
    });
    assert!(tabs_at < opened_at, "Tabs must come before Page(Opened)");

    // Window is shared, guarded, stays behind user's tab, and new site is NOT allowed without OK.
    assert!(
        play.rig.ui.state.shared_tabs.contains(&window),
        "opened window should be shared: {:?}",
        play.rig.ui.state.shared_tabs
    );
    assert!(
        !play.engine.contains(&MockCall::Guard(window, false)),
        "opened window must stay guarded"
    );
    assert!(
        !play.engine.contains(&MockCall::AnswerHeld(HeldId(5), true)),
        "new site on opened window must not load without OK"
    );
    assert_eq!(play.rig.tab(), play.tab, "user's tab must stay showing");
}

#[test]
fn open_tab_guards_before_loading_and_shares_tab() {
    let mut play = Play::working();
    let before: Vec<TabId> = play
        .rig
        .backend
        .model
        .tabs
        .iter()
        .map(|tab| tab.id)
        .collect();
    play.engine.clear();
    play.rig.runner.log.clear();

    let url = "https://shop.example/cart";
    play.reply("open_tab", &json!({ "address": url }));
    play.until("new tab", |play| {
        play.rig.backend.model.tabs.len() > before.len()
    });
    play.turn();

    let new_tab = play
        .rig
        .backend
        .model
        .tabs
        .iter()
        .map(|tab| tab.id)
        .find(|id| !before.contains(id))
        .expect("new tab id");
    assert!(
        play.rig.ui.state.shared_tabs.contains(&new_tab),
        "opened tab must be shared"
    );
    let guard_at = play
        .engine
        .iter()
        .position(|call| *call == MockCall::Guard(new_tab, true))
        .expect("guard on new tab");
    let nav_at = play
        .engine
        .iter()
        .position(|call| matches!(call, MockCall::Navigate(tab, _) if *tab == new_tab));
    if let Some(nav_at) = nav_at {
        assert!(
            guard_at < nav_at,
            "guard must be enabled before navigating/loading: {:?}",
            play.engine
        );
    }
    let browse_at = play.rig.place("browse new tab", |step| {
        matches!(step, Step::Asked(Output::Browse(Browse::NewTab(_))))
    });
    let tabs_after = play.rig.runner.log[browse_at..]
        .iter()
        .find_map(|(_, step)| match step {
            Step::Told(Input::Tabs { tabs, .. }) => Some(tabs),
            _ => None,
        });
    assert!(
        tabs_after.is_some_and(|tabs| tabs.iter().any(|tab| tab.id == new_tab)),
        "Tabs must be told right after Browse::NewTab"
    );
}

/// Agents work in tabs that nobody looks at, and the person's own stays where it is.
#[test]
fn agents_go_from_tab_to_tab_without_taking_the_person_along() {
    let mut play = Play::working();
    let mine = play.tab;
    let open = BrowserCommand::OpenTab {
        url: "https://shop.example/other".to_string(),
        title: None,
        activate: false,
    };
    play.rig.run(UiCommand::Browser(open));
    let mut tabs = play.rig.backend.model.tabs.iter().map(|tab| tab.id);
    let other = tabs.find(|id| *id != mine).expect("other tab");
    play.rig.press(Target::AiTabCheck(other));
    play.turn();
    let is_live = |play: &Play, tab: TabId| {
        let tab = play.rig.backend.model.tab(tab).expect("it");
        tab.state.is_live()
    };
    assert!(!is_live(&play, other));

    play.reply("switch_tab", &json!({ "tab": other.0 }));
    play.until("the other tab to load", |play| is_live(play, other));
    assert_eq!(play.rig.tab(), mine);
    play.reply("read_page", &json!({}));
    play.click(1);
    play.until("the click", |play| play.acts() == 1);
    let is_there = |call: &MockCall| matches!(call, MockCall::Page(tab, _, PageRequest::Act { .. }) if *tab == other);
    assert!(play.engine.iter().any(is_there), "{:?}", play.engine);
    assert_eq!(play.rig.tab(), mine);
}

#[test]
fn an_agents_new_tab_stays_behind_yours() {
    let mut play = Play::new();
    play.rig.say("Look at the shop");
    let agents = json!([{ "name": "Buyer", "work": "Look" }, { "name": "Reader", "work": "Read" }]);
    let answer = json!({ "agents": agents, "steps": ["Look around"] });
    play.reply("start_task", &answer);
    let mine = play.tab;
    for _ in 0..2 {
        play.reply("read_page", &json!({}));
    }
    play.until("both to be asked", |play| play.waiting.len() == 2);
    let count = play.rig.backend.model.tabs.len();

    // Whoever is first opens a tab, and the other still has something to do in the first one.
    let url = "https://shop.example/cart";
    play.reply("open_tab", &json!({ "address": url }));
    play.until("the new tab", |play| {
        play.rig.backend.model.tabs.len() > count
    });
    let new = play.rig.backend.model.tabs.last().expect("the new tab");
    assert!(new.state.is_live(), "it loads although nobody looks at it");
    play.click(1);
    play.until("the click", |play| play.acts() == 1);
    assert_eq!(play.rig.tab(), mine);
}

#[test]
fn a_tab_that_agents_use_never_falls_asleep() {
    let mut play = Play::working();
    let is_live = |play: &Play, tab: TabId| {
        let tab = play.rig.backend.model.tab(tab).expect("it");
        tab.state.is_live()
    };
    let open_many = |play: &mut Play| {
        for _ in 0..12 {
            let open = BrowserCommand::OpenTab {
                url: "https://news.example/".to_string(),
                title: None,
                activate: true,
            };
            play.rig.run(UiCommand::Browser(open));
        }
    };
    open_many(&mut play);
    assert!(is_live(&play, play.tab));

    play.finish();
    open_many(&mut play);
    assert!(!is_live(&play, play.tab));
}

#[test]
fn a_window_that_cant_paint_lets_the_app_sleep() {
    let now = Instant::now();
    let due = now + Duration::from_secs(40);
    let past = now.checked_sub(Duration::from_secs(5));
    let soon = now + Duration::from_millis(16);
    let shown = can_paint(true, (1440, 900));
    assert_eq!(wake_up(due, past, shown, now), (due, true));
    assert_eq!(wake_up(due, Some(soon), shown, now), (soon, false));
    assert_eq!(wake_up(due, None, shown, now), (due, false));
    // Minimized or covered, the last frame was long ago and there is no next.
    for (is_visible, size) in [(true, (0, 0)), (true, (1440, 0)), (false, (1440, 900))] {
        let hidden = can_paint(is_visible, size);
        assert_eq!(wake_up(due, past, hidden, now), (due, false));
    }
}

#[test]
fn a_task_is_still_woken_while_the_window_is_minimized() {
    let mut play = Play::working();
    // The page never answers, which the task has to notice by itself.
    play.answers = false;
    play.reply("read_page", &json!({}));
    let wakes = |play: &mut Play| play.rig.bolt().wakes_at();
    play.until("a request to the page", |play| {
        let asked = |call: &MockCall| matches!(call, MockCall::Page(..));
        play.engine.iter().filter(|call| asked(call)).count() >= 2
    });
    play.turn();
    let at = wakes(&mut play).expect("a time to wake up");
    let now = Instant::now();
    assert!(at > now);
    let next_minute = now + Duration::from_secs(60);
    let hidden = can_paint(true, (0, 0));
    let past = now.checked_sub(Duration::from_secs(5));
    let due = next_minute.min(at);
    assert_eq!(wake_up(due, past, hidden, now), (at, false));
    // Woken then, it goes on.
    play.rig.later(at - now + Duration::from_millis(1));
    play.until_asked();
}

#[test]
fn a_cursor_shows_where_the_mouse_goes_down() {
    let mut play = Play::working();
    play.answers_acts = false;
    play.click(1);
    play.until("the click", |play| play.acts() == 1);
    let place = |play: &Play| play.rig.backend.model.page_items[0].rect;
    assert_eq!(place(&play), Rect::new(10.0, 20.0, 30.0, 40.0));
    let pressing = |number| PageNews::Pressing {
        tab: play.tab,
        item: item(number),
        rect: PageRect {
            x: 200.0,
            y: 300.0,
            w: 30.0,
            h: 40.0,
        },
    };
    let (mine, other) = (pressing(1), pressing(2));
    play.report(other);
    play.turn();
    assert_eq!(play.rig.backend.model.page_items.len(), 1);
    assert_eq!(place(&play), Rect::new(10.0, 20.0, 30.0, 40.0));
    play.report(mine);
    play.turn();
    assert_eq!(place(&play), Rect::new(200.0, 300.0, 30.0, 40.0));
}
