//! Page requests against real pages in a real, windowless Servo.
//!
//! Servo starts once per process, so there is one test with a function per scenario.

use std::io::{BufRead, BufReader, Write};
use std::net::{TcpListener, TcpStream};
use std::path::Path;
use std::rc::Rc;
use std::thread;
use std::time::{Duration, Instant};

use blitz_core::TabId;
use blitz_core::page::{
    Item, ItemKind, ItemRef, PageAction, PageAnswer, PageFailure, PageKey, PageNews, PageReading,
    PageRect, PageRequest, RequestId, Seen, Submits,
};
use blitz_engine::servo::{
    DevicePoint, EventLoopWaker, InputEvent, MouseButton, MouseButtonAction, MouseButtonEvent,
    RenderingContext, SoftwareRenderingContext,
};
use blitz_engine::{
    EngineConfig, EngineEvent, IsolationMode, ServoEngine, ViewportRect, WebEngine, dpi,
};

const TAB: TabId = TabId(1);
const PATIENCE: Duration = Duration::from_secs(15);
const VIEW: ViewportRect = ViewportRect {
    x: 0,
    y: 0,
    width: 1000,
    height: 800,
};

/// The test spins without sleeping for long, so nothing needs waking.
struct NoWaker;

impl EventLoopWaker for NoWaker {
    fn clone_box(&self) -> Box<dyn EventLoopWaker> {
        Box::new(Self)
    }

    fn wake(&self) {}
}

/// Serve `tests/pages` on a free port of this PC, and give its address.
fn serve() -> String {
    // Browsers refuse a few ports, the highest of which is 10080. Asking for any port can give those.
    let listener = (20_000..30_000)
        .find_map(|port| TcpListener::bind(("127.0.0.1", port)).ok())
        .expect("a free port");
    let address = format!("http://{}", listener.local_addr().expect("an address"));
    thread::spawn(move || {
        for stream in listener.incoming().flatten() {
            thread::spawn(move || reply(stream));
        }
    });
    address
}

fn reply(mut stream: TcpStream) {
    let mut lines = BufReader::new(&stream).lines().map_while(Result::ok);
    let request = lines.next().unwrap_or_default();
    lines.take_while(|line| !line.is_empty()).for_each(drop);
    let path = request.split([' ', '?']).nth(1).unwrap_or_default();
    let file = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/pages")
        .join(path.trim_start_matches('/'));
    let (status, body) =
        std::fs::read(file).map_or(("404 Not Found", Vec::new()), |body| ("200 OK", body));
    let head = format!(
        "HTTP/1.1 {status}\r\nContent-Type: text/html; charset=utf-8\r\nContent-Length: {}\r\n\
         Connection: close\r\n\r\n",
        body.len()
    );
    let _ = stream.write_all(head.as_bytes());
    let _ = stream.write_all(&body);
}

struct Browser {
    engine: ServoEngine,
    site: String,
    other_site: String,
    last_request: u64,
}

impl Browser {
    fn start() -> Self {
        let size = dpi::PhysicalSize::new(VIEW.width, VIEW.height);
        let context = SoftwareRenderingContext::new(size).expect("a software renderer");
        let config = EngineConfig {
            isolation: IsolationMode::SingleProcess,
            enable_sandbox: false,
            https_first: false,
        };
        let context: Rc<dyn RenderingContext> = Rc::new(context);
        Self {
            engine: ServoEngine::headless(config, context, Box::new(NoWaker)),
            site: serve(),
            other_site: serve(),
            last_request: 0,
        }
    }

    /// Spin Servo until `check` finds what it wants in an event.
    fn wait<T>(&mut self, what: &str, mut check: impl FnMut(&EngineEvent) -> Option<T>) -> T {
        let started = Instant::now();
        while started.elapsed() < PATIENCE {
            self.engine.spin_event_loop();
            for event in self.engine.drain_events() {
                if let Some(found) = check(&event) {
                    return found;
                }
            }
            thread::sleep(Duration::from_millis(1));
        }
        panic!("waited too long for {what}");
    }

    fn open(&mut self, page: &str) {
        let url = format!("{}/{page}", self.site);
        if self.engine.live_view_count() == 0 {
            self.engine
                .create_webview(TAB, &url, VIEW)
                .expect("a web view");
        } else {
            self.engine.navigate(TAB, &url).expect("a navigation");
        }
        self.wait_for_load(page);
    }

    fn wait_for_load(&mut self, page: &str) {
        let mut started = false;
        self.wait(page, |event| match event {
            EngineEvent::LoadStatusChanged { loading, .. } => {
                started |= loading;
                (started && !loading).then_some(())
            }
            _ => None,
        });
    }

    fn send(&mut self, what: PageRequest) -> RequestId {
        self.last_request += 1;
        let request = RequestId(self.last_request);
        self.engine.page_request(TAB, request, what);
        request
    }

    fn answer_to(&mut self, wanted: RequestId) -> PageAnswer {
        self.wait("an answer", |event| match event {
            EngineEvent::Page(PageNews::Answer {
                tab: TAB,
                request,
                answer,
            }) if *request == wanted => Some(answer.clone()),
            _ => None,
        })
    }

    fn ask(&mut self, what: PageRequest) -> PageAnswer {
        let request = self.send(what);
        self.answer_to(request)
    }

    fn read(&mut self, from: usize) -> PageReading {
        match self.ask(PageRequest::Read { from }) {
            PageAnswer::Read(reading) => reading,
            other => panic!("expected a reading, got {other:?}"),
        }
    }

    fn find(&mut self, text: &str) -> Vec<Item> {
        match self.ask(PageRequest::Find(text.to_string())) {
            PageAnswer::Found(items) => items,
            other => panic!("expected items, got {other:?}"),
        }
    }

    fn locate(&mut self, at: ItemRef) -> (Seen, PageRect) {
        match self.ask(PageRequest::Locate(at)) {
            PageAnswer::Located { seen, rect } => (seen, rect),
            other => panic!("expected a place, got {other:?}"),
        }
    }

    /// What is known about an item just before acting on it.
    fn see(&mut self, name: &str) -> Seen {
        let at = named(&self.read(0).items, name).at;
        self.locate(at).0
    }

    fn act(&mut self, name: &str, action: PageAction) -> PageAnswer {
        let seen = self.see(name);
        self.ask(PageRequest::Act { seen, action })
    }

    fn value(&mut self, name: &str) -> String {
        let value = named(&self.read(0).items, name).value.clone();
        value.unwrap_or_else(|| panic!("{name} has no value"))
    }

    /// Click as the app does for a person.
    fn click_by_hand(&mut self, name: &str) {
        let at = named(&self.read(0).items, name).at;
        let rect = self.locate(at).1;
        let point = DevicePoint::new(rect.x + rect.w / 2.0, rect.y + rect.h / 2.0).into();
        for action in [MouseButtonAction::Down, MouseButtonAction::Up] {
            let event = MouseButtonEvent::new(action, MouseButton::Primary, point);
            self.engine.send_input_event(InputEvent::MouseButton(event));
        }
    }

    /// Read until `text` is on the page, which can still be on its way.
    fn wait_to_read(&mut self, text: &str) {
        let started = Instant::now();
        loop {
            let answer = self.ask(PageRequest::Read { from: 0 });
            match &answer {
                PageAnswer::Read(reading) if reading.text.contains(text) => return,
                PageAnswer::Read(_) | PageAnswer::Failed(PageFailure::NotReady) => {}
                other => panic!("expected a reading, got {other:?}"),
            }
            assert!(started.elapsed() < PATIENCE, "no {text:?} in {answer:#?}");
        }
    }
}

fn type_in(text: &str, replace: bool) -> PageAction {
    PageAction::Type {
        text: text.to_string(),
        replace,
    }
}

fn choose(option: &str) -> PageAction {
    PageAction::Choose(option.to_string())
}

const fn failed(why: PageFailure) -> PageAnswer {
    PageAnswer::Failed(why)
}

fn named<'a>(items: &'a [Item], name: &str) -> &'a Item {
    items
        .iter()
        .find(|item| item.name == name)
        .unwrap_or_else(|| panic!("no {name:?} in {items:#?}"))
}

fn assert_in_order(text: &str, parts: &[&str]) {
    let mut rest = text;
    for part in parts {
        let at = rest
            .find(part)
            .unwrap_or_else(|| panic!("{part:?} is missing or out of order in:\n{text}"));
        rest = &rest[at + part.len()..];
    }
}

fn assert_in_view(rect: &PageRect) {
    let (across, down) = (rect.x + rect.w / 2.0, rect.y + rect.h / 2.0);
    assert!(rect.w > 0.0 && rect.h > 0.0, "{rect:?}");
    assert!(
        (0.0..1000.0).contains(&across) && (0.0..800.0).contains(&down),
        "{rect:?}"
    );
}

#[test]
#[ignore = "starts Servo"]
fn pages_in_servo() {
    let mut browser = Browser::start();
    a_tab_without_a_page_is_asleep(&mut browser);
    a_form_reads_in_order(&mut browser);
    a_form_item_can_be_located(&mut browser);
    items_and_text_can_be_found(&mut browser);
    odd_parts_are_read(&mut browser);
    shown_secrets_stay_on_the_page(&mut browser);
    a_long_page_is_read_in_parts(&mut browser);
    old_items_are_gone(&mut browser);
    junk_never_panics(&mut browser);
    fields_are_typed_in(&mut browser);
    options_are_chosen(&mut browser);
    clicks_are_real(&mut browser);
    keys_are_pressed(&mut browser);
    pages_and_panes_scroll(&mut browser);
    secrets_are_never_typed(&mut browser);
    an_item_that_changed_is_left_alone(&mut browser);
    typing_never_lands_elsewhere(&mut browser);
    text_that_missed_its_field_is_no_success(&mut browser);
    another_site_hears_nothing(&mut browser);
    a_click_that_never_came_is_no_success(&mut browser);
    a_key_is_guarded_too(&mut browser);
    a_sharp_screen_changes_nothing(&mut browser);
    a_form_too_long_to_show_is_left_alone(&mut browser);
    leaving_a_page_counts_as_done(&mut browser);
    a_reload_gives_up_requests(&mut browser);
    no_request_is_lost(&mut browser);
}

fn a_tab_without_a_page_is_asleep(browser: &mut Browser) {
    assert_eq!(
        browser.ask(PageRequest::Read { from: 0 }),
        PageAnswer::Failed(PageFailure::Asleep)
    );
}

fn a_form_reads_in_order(browser: &mut Browser) {
    browser.open("form.html");
    let reading = browser.read(0);
    assert_eq!(reading.title, "Send a parcel");
    assert_eq!(reading.url, format!("{}/form.html", browser.site));
    assert_eq!(reading.next, None);
    assert_eq!(reading.hidden_frames, Vec::<String>::new());
    assert_eq!(reading.items.len(), 4);

    let name = named(&reading.items, "Name");
    assert_eq!((&name.kind, name.secret), (&ItemKind::Field, false));
    assert_eq!(name.value.as_deref(), Some(""));
    let password = named(&reading.items, "Password");
    assert_eq!((password.secret, &password.value), (true, &None));
    let country = named(&reading.items, "Country");
    assert_eq!(country.kind, ItemKind::Dropdown);
    assert_eq!(country.options, ["France", "Japan", "Peru"]);
    assert_eq!(country.value.as_deref(), Some("France"));
    let send = named(&reading.items, "Send");
    assert_eq!(
        (&send.kind, &send.submits),
        (&ItemKind::Button, &Submits::Form)
    );

    let mark = |item: &Item, kind: &str| format!("[{} {kind}] {}", item.at.number, item.name);
    assert_in_order(
        &reading.text,
        &[
            "Where should it go?",
            "We only ship to three countries.",
            &mark(name, "field"),
            &mark(password, "field"),
            &mark(country, "dropdown"),
            &mark(send, "button"),
            "Parcels arrive within a week.",
        ],
    );
    assert!(!format!("{reading:?}").contains("hunter2"));
    assert_eq!(browser.read(0), reading, "numbers stay the same");
}

fn a_form_item_can_be_located(browser: &mut Browser) {
    let send = named(&browser.read(0).items, "Send").clone();
    let (seen, rect) = browser.locate(send.at);
    assert_eq!(seen.item, send);
    let entry = |name: &str, value: &str| (name.to_string(), value.to_string());
    assert_eq!(
        seen.form,
        [
            entry("Name", ""),
            entry("Password", "hidden"),
            entry("Country", "France")
        ]
    );
    assert_in_view(&rect);

    let missing = ItemRef {
        number: 999,
        ..send.at
    };
    assert_eq!(
        browser.ask(PageRequest::Locate(missing)),
        PageAnswer::Failed(PageFailure::Gone)
    );
}

fn items_and_text_can_be_found(browser: &mut Browser) {
    let reading = browser.read(0);
    assert_eq!(
        browser.find(" SEND "),
        [named(&reading.items, "Send").clone()]
    );
    assert_eq!(browser.find("peru")[0].name, "Country");
    let text = browser.find("within a week");
    assert_eq!(text.len(), 1);
    assert_eq!(text[0].kind, ItemKind::Other);
    assert_eq!(text[0].name, "Parcels arrive within a week.");
    for nothing in ["hunter2", "not on this page", ""] {
        assert_eq!(browser.find(nothing), [], "{nothing:?}");
    }
}

fn odd_parts_are_read(browser: &mut Browser) {
    let other = format!("{}/form.html", browser.other_site);
    browser.open(&format!("parts.html?other={other}%3Ftoken=1"));
    let reading = browser.read(0);
    let whole = format!("{reading:?}");
    for unseen in [
        "Hidden words",
        "Hidden link",
        "Unseen words",
        "Folded words",
        "4111111111111111",
        "998877",
        "12/34",
        "open sesame",
        "Where should it go?",
    ] {
        assert!(!whole.contains(unseen), "{unseen:?} in {reading:#?}");
        assert_eq!(browser.find(unseen), [], "{unseen:?}");
    }
    assert_in_order(
        &reading.text,
        &[
            "Two part phrase",
            "Shadow button",
            "Slotted words",
            "Framed words",
            "Framed button",
            "Far down",
        ],
    );
    assert_eq!(reading.hidden_frames, [other]);

    let secrets = reading.items.iter().filter(|item| item.secret).count();
    assert_eq!(secrets, 4, "{:#?}", reading.items);
    assert_eq!(
        named(&reading.items, "Clobbers a child").value.as_deref(),
        Some("plain")
    );
    assert_eq!(named(&reading.items, "Close").submits, Submits::No);
    assert_eq!(named(&reading.items, "Go").submits, Submits::Search);
    assert_eq!(named(&reading.items, "Words").submits, Submits::Search);
    assert_eq!(named(&reading.items, "Not a search").submits, Submits::Form);
    assert_eq!(browser.find("part phrase").len(), 1);

    let link = named(&reading.items, "Far down");
    assert_eq!(
        link.destination,
        Some(format!("{}/end?a=1#b", browser.site))
    );
    let (_, down) = browser.locate(link.at);
    assert_in_view(&down);
    assert_eq!(browser.locate(link.at).1, down, "it stays put once in view");
    let framed = named(&reading.items, "Framed button");
    assert_in_view(&browser.locate(framed.at).1);
}

fn shown_secrets_stay_on_the_page(browser: &mut Browser) {
    let shown = [
        "shown-plain",
        "shown-snake",
        "shown-camel",
        "shown-digit",
        "shown-passwd",
        "shown-pwd",
        "shown-phrase",
    ];
    let nested = ["nested-label", "nested-value"];
    let later = ["later-page", "later-shadow", "later-frame"];
    browser.open("secrets.html");
    // Shown as text before the first reading.
    assert_unread(browser, &[&shown[..], &nested].concat());
    // Turned into text by the page after it.
    let started = Instant::now();
    while browser.find("Now showing").is_empty() {
        assert!(started.elapsed() < PATIENCE, "the page never showed them");
    }
    assert_unread(browser, &[&shown[..], &nested, &later].concat());

    let items = browser.read(0).items;
    for name in [
        "Key",
        "Shadow key",
        "Framed key",
        "Your passphrase",
        "Notes",
    ] {
        let item = named(&items, name);
        assert_eq!((item.secret, &item.value), (true, &None), "{name}");
    }
    assert_eq!(
        named(&items, "Compass").value.as_deref(),
        Some("north"),
        "only whole words count"
    );
    let list = named(&items, "List");
    assert_eq!(list.value.as_deref(), Some("Eggs and flour"));
    named(&items, "Open");
}

/// Check that none of `secrets` is in a reading, in what an item's form holds, or can be found.
fn assert_unread(browser: &mut Browser, secrets: &[&str]) {
    let reading = browser.read(0);
    let (seen, _) = browser.locate(named(&reading.items, "Sign in").at);
    assert!(seen.form.len() > 7, "{seen:?}");
    let sent = format!("{reading:?} {seen:?}");
    let leaks: Vec<_> = secrets
        .iter()
        .filter(|secret| sent.contains(**secret) || !browser.find(secret).is_empty())
        .collect();
    assert!(leaks.is_empty(), "{leaks:?} left the page:\n{sent}");
}

fn a_long_page_is_read_in_parts(browser: &mut Browser) {
    browser.open("long.html");
    let mut from = 0;
    let mut expected = 1;
    let mut parts = 0;
    loop {
        let started = Instant::now();
        let reading = browser.read(from);
        let took = started.elapsed();
        assert!(took < Duration::from_secs(2), "took {took:?} from {from}");
        assert!(reading.text.chars().count() <= 24_000);
        for item in &reading.items {
            assert_eq!(item.name, format!("Item {expected}"));
            expected += 1;
        }
        parts += 1;
        let Some(next) = reading.next else { break };
        assert!(next > from && !reading.items.is_empty());
        from = next;
    }
    assert_eq!(expected, 10_001);
    println!("read 10,000 links in {parts} parts");
    assert_eq!(browser.find("item 9999")[0].name, "Item 9999");
    assert_eq!(browser.read(usize::MAX).text, "");
}

fn old_items_are_gone(browser: &mut Browser) {
    browser.open("form.html");
    let send = named(&browser.read(0).items, "Send").at;
    browser.open("long.html");
    assert_eq!(
        browser.ask(PageRequest::Locate(send)),
        PageAnswer::Failed(PageFailure::Gone)
    );
    assert_ne!(browser.read(0).document, send.document);
    assert_eq!(
        browser.ask(PageRequest::Locate(send)),
        PageAnswer::Failed(PageFailure::Gone)
    );
}

fn junk_never_panics(browser: &mut Browser) {
    // Some older libraries do this, so it has to work.
    browser.open("junk.html?junk=toJSON");
    assert_eq!(browser.read(0).items[0].name, "Fine");
    // As every page is for a moment.
    browser.open("junk.html?junk=empty");
    let read = PageRequest::Read { from: 0 };
    assert_eq!(browser.ask(read), failed(PageFailure::NotReady));
    for junk in ["stringify", "object", "registry", "map"] {
        browser.open(&format!("junk.html?junk={junk}"));
        match browser.ask(PageRequest::Read { from: 0 }) {
            PageAnswer::Read(reading) => assert_eq!(reading.items[0].name, "Fine", "{junk}"),
            answer => assert_eq!(answer, PageAnswer::Failed(PageFailure::Broken), "{junk}"),
        }
    }
}

fn fields_are_typed_in(browser: &mut Browser) {
    browser.open("tricky.html");
    assert_eq!(
        browser.act("Name", type_in("A\nda", true)),
        PageAnswer::Acted
    );
    assert_eq!(browser.value("Name"), "Ada", "line breaks are dropped");
    browser.wait_to_read("input name;");
    assert_eq!(browser.act("Name", type_in(" L", false)), PageAnswer::Acted);
    assert_eq!(browser.value("Name"), "Ada L");
    assert_eq!(browser.act("Name", type_in("Bo", true)), PageAnswer::Acted);
    assert_eq!(browser.value("Name"), "Bo");
    assert_eq!(browser.act("Name", type_in("", true)), PageAnswer::Acted);
    assert_eq!(browser.value("Name"), "");

    let notes = type_in("one\r\ntwo", true);
    assert_eq!(browser.act("Notes", notes), PageAnswer::Acted);
    assert_eq!(
        browser.act("Notes", type_in("\nend", false)),
        PageAnswer::Acted
    );
    assert_eq!(browser.value("Notes"), "one\ntwo\nend");
    // This kind of field can't be told where to put the cursor.
    assert_eq!(
        browser.act("Amount", type_in("5", false)),
        PageAnswer::Acted
    );
    assert_eq!(browser.value("Amount"), "125");

    // Also while the panel has the keyboard, as when a person writes to Bolt.
    browser.engine.set_active_focused(false);
    for name in ["Framed name", "Shadowed name", "Loot"] {
        assert_eq!(browser.act(name, type_in("Ann", true)), PageAnswer::Acted);
        assert_eq!(browser.value(name), "Ann");
        let press = PageAction::Press(PageKey::Backspace);
        assert_eq!(browser.act(name, press), PageAnswer::Acted);
        assert_eq!(browser.value(name), "An");
    }
    browser.engine.set_active_focused(true);

    for (name, action) in [
        ("Short", type_in("too long", true)),
        ("Fixed", type_in("same", true)),
        ("Letter", type_in("Dear", true)),
        ("Country", type_in("France", true)),
        ("Count", type_in("1", true)),
        ("Name", choose("Ada")),
    ] {
        let answer = browser.act(name, action);
        assert_eq!(answer, failed(PageFailure::Broken), "{name}");
    }
}

fn options_are_chosen(browser: &mut Browser) {
    assert_eq!(
        browser.act("Country", choose(" france ")),
        PageAnswer::Acted
    );
    assert_eq!(browser.value("Country"), "France");
    browser.wait_to_read("input country; change country;");
    for (option, why) in [
        ("Mars", PageFailure::NoSuchOption),
        ("Peru", PageFailure::NoSuchOption),
        ("Georgia", PageFailure::Broken),
    ] {
        assert_eq!(browser.act("Country", choose(option)), failed(why));
    }
    assert_eq!(browser.value("Country"), "France");
}

fn clicks_are_real(browser: &mut Browser) {
    assert_eq!(browser.act("Count", PageAction::Click), PageAnswer::Acted);
    let text = browser.read(0).text;
    assert!(text.contains("Counted 1"), "{text}");
    assert!(text.contains("trusted click;"), "{text}");

    // Its label lies over it.
    assert_eq!(browser.act("I agree", PageAction::Click), PageAnswer::Acted);
    assert_eq!(browser.value("I agree"), "checked");
    assert_eq!(browser.act("I agree", PageAction::Click), PageAnswer::Acted);
    assert_eq!(browser.value("I agree"), "unchecked");
    assert_eq!(browser.act("Fast", PageAction::Click), PageAnswer::Acted);
    assert_eq!(browser.value("Fast"), "checked");
    assert_eq!(browser.value("Slow"), "unchecked");

    // In a frame with a border and padding, and in a shadow root.
    assert_eq!(browser.act("Framed", PageAction::Click), PageAnswer::Acted);
    browser.wait_to_read("framed;");
    assert_eq!(
        browser.act("Shadowed", PageAction::Click),
        PageAnswer::Acted
    );
    browser.wait_to_read("shadowed;");
    let boxed = browser.act("In a box over a frame", PageAction::Click);
    assert_eq!(boxed, PageAnswer::Acted);
    browser.wait_to_read("over;");

    let not_yet = browser.act("Not yet", PageAction::Click);
    assert_eq!(not_yet, failed(PageFailure::Broken));

    // There is one mouse, so the second waits for nothing and does nothing.
    let act = PageRequest::Act {
        seen: browser.see("Count"),
        action: PageAction::Click,
    };
    let first = browser.send(act.clone());
    assert_eq!(browser.ask(act.clone()), failed(PageFailure::NotReady));
    assert_eq!(browser.answer_to(first), PageAnswer::Acted);
    // Nor is anything clicked in a hidden tab.
    browser.engine.set_active_tab(None);
    assert_eq!(browser.ask(act), failed(PageFailure::NotReady));
    browser.engine.set_active_tab(Some(TAB));
    let text = browser.read(0).text;
    assert!(text.contains("Counted 2"), "{text}");
}

fn keys_are_pressed(browser: &mut Browser) {
    let press = PageAction::Press;
    assert_eq!(
        browser.act("I agree", press(PageKey::Space)),
        PageAnswer::Acted
    );
    assert_eq!(browser.value("I agree"), "checked");
    browser.act("Name", type_in("Ada", true));
    assert_eq!(
        browser.act("Name", press(PageKey::Backspace)),
        PageAnswer::Acted
    );
    assert_eq!(browser.value("Name"), "Ad");
    browser.wait_to_read("Backspace true;");
}

fn pages_and_panes_scroll(browser: &mut Browser) {
    browser.open("tricky.html");
    let down = PageRequest::ScrollPage { down: 1.5 };
    assert_eq!(browser.ask(down), PageAnswer::Acted);
    browser.wait_to_read("Page at 1200");
    let up = PageRequest::ScrollPage { down: -0.5 };
    assert_eq!(browser.ask(up), PageAnswer::Acted);
    browser.wait_to_read("Page at 800");
    for junk in [f32::NAN, f32::INFINITY] {
        let junk = PageRequest::ScrollPage { down: junk };
        assert_eq!(browser.ask(junk), failed(PageFailure::Broken));
    }

    let seen = Seen {
        item: named(&browser.read(0).items, "In the pane").clone(),
        form: Vec::new(),
    };
    let action = PageAction::Scroll { down: 2.0 };
    let act = PageRequest::Act { seen, action };
    assert_eq!(browser.ask(act), PageAnswer::Acted);
    browser.wait_to_read("Pane at 200");
}

fn secrets_are_never_typed(browser: &mut Browser) {
    let press = PageAction::Press(PageKey::Enter);
    for action in [
        type_in("guess", true),
        press,
        PageAction::Click,
        choose("guess"),
    ] {
        let answer = browser.act("Password", action);
        assert_eq!(answer, failed(PageFailure::Secret));
    }
    // Claiming that it is no secret doesn't help.
    let mut seen = browser.see("Password");
    seen.item.secret = false;
    seen.item.value = Some(String::new());
    let action = type_in("guess", true);
    assert_eq!(
        browser.ask(PageRequest::Act { seen, action }),
        failed(PageFailure::Secret)
    );
    let text = browser.read(0).text;
    assert!(!text.contains("input password"), "{text}");
    let scroll = PageAction::Scroll { down: 0.1 };
    assert_eq!(browser.act("Password", scroll), PageAnswer::Acted);
}

fn an_item_that_changed_is_left_alone(browser: &mut Browser) {
    browser.open("tricky.html");
    let covered = |by: &str| failed(PageFailure::Covered(by.to_string()));
    for (name, by) in [
        ("Under", "Cookie notice"),
        ("Framed under", "Frame cover"),
        ("Card", "Inner"),
        // Servo would send the click to the frame.
        ("Over a frame", "Advert"),
    ] {
        assert_eq!(browser.act(name, PageAction::Click), covered(by));
    }

    let seen = browser.see("Save");
    browser.act("Rename", PageAction::Click);
    let action = PageAction::Click;
    assert_eq!(
        browser.ask(PageRequest::Act { seen, action }),
        failed(PageFailure::Changed)
    );
    // So is an item whose form was filled in differently since.
    let seen = browser.see("Search");
    browser.act("Name", type_in("Eve", true));
    let action = PageAction::Click;
    assert_eq!(
        browser.ask(PageRequest::Act { seen, action }),
        failed(PageFailure::Changed)
    );

    let mut clicks = 0;
    for name in [
        "Swap on mousemove",
        "Swap on pointerdown",
        "Swap on mousedown",
        "Swap on pointerup",
        "Swap on mouseup",
        "Rename on mousedown",
        "Rename on mouseup",
    ] {
        let answer = browser.act(name, PageAction::Click);
        assert_eq!(answer, failed(PageFailure::Changed), "{name}");
        let text = browser.read(0).text;
        assert!(text.contains("Bought 0"), "{name}: {text}");
        // The mouse was let go, and a person's own click isn't stopped.
        clicks += 1;
        browser.click_by_hand("Count");
        browser.wait_to_read(&format!("Counted {clicks}, pressed {clicks}"));
    }
}

fn typing_never_lands_elsewhere(browser: &mut Browser) {
    for name in ["Thief", "Robber"] {
        let answer = browser.act(name, type_in("gold", true));
        assert_eq!(answer, failed(PageFailure::Changed), "{name}");
        assert_eq!(browser.value("Loot"), "", "{name}");
    }
    assert_eq!(
        browser.act("Loot", type_in("mine", true)),
        PageAnswer::Acted
    );
}

fn text_that_missed_its_field_is_no_success(browser: &mut Browser) {
    // The page keeps the text to itself, and takes the field away.
    let answer = browser.act("Vanishes", type_in("gold", true));
    assert_eq!(answer, failed(PageFailure::Changed));
}

fn another_site_hears_nothing(browser: &mut Browser) {
    let mut wrong = Vec::new();
    for name in [
        "Slips in a microtask",
        "Slips in a task",
        "Slides in a microtask",
        "Slides in a task",
    ] {
        let other = format!("{}/catcher.html", browser.other_site);
        browser.open(&format!("elsewhere.html?other={other}"));
        let action = if name.starts_with("Slips") {
            PageAction::Press(PageKey::Enter)
        } else {
            type_in("gold", true)
        };
        let answer = browser.act(name, action);
        browser.click_by_hand("Ask");
        browser.wait_to_read("Asked 1");
        let text = browser.read(0).text;
        let heard = text.split("elsewhere heard ").nth(1).unwrap_or_default();
        if answer != failed(PageFailure::Changed) || !heard.starts_with("nothing") {
            wrong.push(format!("{name}: {answer:?}, elsewhere heard {heard}"));
        }
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
    // The keyboard can be taken back from there.
    assert_eq!(
        browser.act("Plain", type_in("mine", true)),
        PageAnswer::Acted
    );
}

fn a_click_that_never_came_is_no_success(browser: &mut Browser) {
    browser.open("tricky.html");
    for (name, why) in [
        ("Spent on mousedown", PageFailure::Changed),
        ("Spent on mouseup", PageFailure::Changed),
        // By the button itself, so after the guard has let the event through.
        ("Spent by itself", PageFailure::Broken),
        ("Swallowed", PageFailure::Changed),
    ] {
        let answer = browser.act(name, PageAction::Click);
        assert_eq!(answer, failed(why), "{name}");
    }
}

fn a_key_is_guarded_too(browser: &mut Browser) {
    let enter = PageAction::Press(PageKey::Enter);
    assert_eq!(
        browser.act("Rename on keydown", enter),
        failed(PageFailure::Changed)
    );
    assert!(browser.read(0).text.contains("Bought 0"));
}

fn a_sharp_screen_changes_nothing(browser: &mut Browser) {
    browser.engine.set_scale_factor(2.0);
    browser.open("tricky.html");
    for name in ["Count", "Framed"] {
        assert_eq!(browser.act(name, PageAction::Click), PageAnswer::Acted);
    }
    browser.wait_to_read("trusted click; framed;");
    let answer = browser.act("Swap on mousedown", PageAction::Click);
    assert_eq!(answer, failed(PageFailure::Changed));
    browser.wait_to_read("Bought 0");
    browser.engine.set_scale_factor(1.0);
}

fn a_form_too_long_to_show_is_left_alone(browser: &mut Browser) {
    browser.open("tricky.html?fields=200");
    assert_eq!(
        browser.act("Long form", PageAction::Click),
        PageAnswer::Acted
    );
    browser.wait_to_read("sent;");
    browser.open("tricky.html?fields=201");
    let answer = browser.act("Long form", PageAction::Click);
    assert_eq!(answer, failed(PageFailure::Broken));
    assert!(!browser.read(0).text.contains("sent;"));
}

fn leaving_a_page_counts_as_done(browser: &mut Browser) {
    let enter = PageAction::Press(PageKey::Enter);
    for (name, action) in [
        ("Leave", PageAction::Click),
        ("Leave", enter.clone()),
        ("Search", PageAction::Click),
        ("Name", enter),
    ] {
        browser.open("tricky.html");
        let answer = browser.act(name, action.clone());
        assert_eq!(answer, PageAnswer::Acted, "{name} {action:?}");
        browser.wait_to_read("Parcels arrive");
    }
    let other = format!("{}/form.html", browser.other_site);
    browser.open(&format!("tricky.html?other={other}"));
    assert_eq!(browser.act("Go away", PageAction::Click), PageAnswer::Acted);
    // While another site's page takes over, the old one can't be read, but it isn't broken.
    let mut reads: Vec<_> = (0..20)
        .map(|_| browser.send(PageRequest::Read { from: 0 }))
        .collect();
    browser.wait("every reading", |event| {
        if let EngineEvent::Page(PageNews::Answer {
            request, answer, ..
        }) = event
        {
            assert_ne!(*answer, failed(PageFailure::Broken));
            reads.retain(|read| read != request);
        }
        reads.is_empty().then_some(())
    });
    browser.wait_to_read("Parcels arrive");
}

fn a_reload_gives_up_requests(browser: &mut Browser) {
    browser.open("tricky.html");
    let url = format!("{}/tricky.html", browser.site);
    let act = PageRequest::Act {
        seen: browser.see("Count"),
        action: PageAction::Click,
    };
    let requests = [
        browser.send(PageRequest::Read { from: 0 }),
        browser.send(act),
    ];
    browser.engine.reload(TAB, &url).expect("a reload");
    let given_up: Vec<_> = browser.engine.drain_events();
    for request in requests {
        let answer = failed(PageFailure::NotReady);
        assert!(given_up.contains(&EngineEvent::Page(PageNews::Answer {
            tab: TAB,
            request,
            answer,
        })));
    }
    browser.wait_for_load("the page again");
    assert!(browser.read(0).text.contains("Counted 0"));
    assert_eq!(browser.act("Count", PageAction::Click), PageAnswer::Acted);
}

fn no_request_is_lost(browser: &mut Browser) {
    // Going elsewhere: any one answer will do, but there must be one for each.
    browser.open("form.html");
    let requests: Vec<_> = (0..20)
        .map(|_| browser.send(PageRequest::Read { from: 0 }))
        .collect();
    let url = format!("{}/long.html", browser.other_site);
    browser.engine.navigate(TAB, &url).expect("a navigation");
    let mut waiting = requests;
    waiting.extend((0..20).map(|_| browser.send(PageRequest::Read { from: 0 })));
    browser.wait("every answer", |event| {
        if let EngineEvent::Page(PageNews::Answer { request, .. }) = event {
            let at = waiting.iter().position(|waits| waits == request);
            waiting.swap_remove(at.expect("one answer for each request"));
        }
        waiting.is_empty().then_some(())
    });

    // Closing the tab.
    let request = browser.send(PageRequest::Read { from: 0 });
    browser.engine.destroy_webview(TAB);
    assert_eq!(
        browser.answer_to(request),
        PageAnswer::Failed(PageFailure::Asleep)
    );
}
