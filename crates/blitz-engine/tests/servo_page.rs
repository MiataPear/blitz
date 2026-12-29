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
    Item, ItemKind, ItemRef, PageAction, PageAnswer, PageFailure, PageNews, PageReading, PageRect,
    PageRequest, RequestId, Seen, Submits,
};
use blitz_engine::servo::{EventLoopWaker, RenderingContext, SoftwareRenderingContext};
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
    let listener = TcpListener::bind("127.0.0.1:0").expect("a free port");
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
    // Task 3 brings these.
    let act = PageRequest::Act {
        seen,
        action: PageAction::Click,
    };
    for later in [act, PageRequest::ScrollPage { down: 1.0 }] {
        assert_eq!(browser.ask(later), PageAnswer::Failed(PageFailure::Broken));
    }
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
    for junk in ["stringify", "object", "registry", "map"] {
        browser.open(&format!("junk.html?junk={junk}"));
        match browser.ask(PageRequest::Read { from: 0 }) {
            PageAnswer::Read(reading) => assert_eq!(reading.items[0].name, "Fine", "{junk}"),
            answer => assert_eq!(answer, PageAnswer::Failed(PageFailure::Broken), "{junk}"),
        }
    }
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
