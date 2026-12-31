//! Page requests against real pages in a real, windowless Servo.
//!
//! Servo starts once per process, so there is one test with a function per scenario.

use std::collections::{HashMap, VecDeque};
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::Path;
use std::rc::Rc;
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use blitz_adblock::{CompiledList, ContentBlocker, FilterList};
use blitz_core::TabId;
use blitz_core::page::{
    Choice, ControlId, DialogAnswer, DialogKind, HeldId, HeldWhat, Item, ItemKind, ItemRef,
    PageAction, PageAnswer, PageFailure, PageKey, PageNews, PageReading, PageRect, PageRequest,
    RequestId, Seen, Submits,
};
use blitz_core::secrets::{CARD_EXPIRY, field_entries, field_substrings};
use blitz_engine::servo::{
    Code, DevicePoint, EventLoopWaker, ImeEvent, InputEvent, Key, KeyState, KeyboardEvent,
    Location, Modifiers, MouseButton, MouseButtonAction, MouseButtonEvent, MouseMoveEvent,
    NamedKey, RenderingContext, SoftwareRenderingContext, WheelDelta, WheelEvent, WheelMode,
};
use blitz_engine::{
    EngineConfig, EngineEvent, IsolationMode, ServoEngine, ViewportRect, WebEngine, dpi,
};

const TAB: TabId = TabId(1);
const PATIENCE: Duration = Duration::from_secs(15);
/// How long to look for something that must not happen.
const QUIET: Duration = Duration::from_millis(250);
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

/// What the servers were asked for, as `POST http://127.0.0.1:20000/sent name=Ada`.
type Log = Arc<Mutex<Vec<String>>>;

/// Serve `tests/pages` on a free port of this PC, and give its address.
fn serve(log: &Log) -> String {
    // Browsers refuse a few ports, the highest of which is 10080. Asking for any port can give those.
    let listener = (20_000..30_000)
        .find_map(|port| TcpListener::bind(("127.0.0.1", port)).ok())
        .expect("a free port");
    let address = format!("http://{}", listener.local_addr().expect("an address"));
    let (log, site) = (Arc::clone(log), address.clone());
    thread::spawn(move || {
        for stream in listener.incoming().flatten() {
            let (log, site) = (Arc::clone(&log), site.clone());
            thread::spawn(move || reply(stream, &site, &log));
        }
    });
    address
}

fn reply(mut stream: TcpStream, site: &str, log: &Log) {
    let mut reader = BufReader::new(&stream);
    let mut lines = reader.by_ref().lines().map_while(Result::ok);
    let request = lines.next().unwrap_or_default();
    let length = lines
        .take_while(|line| !line.is_empty())
        .filter_map(|line| {
            line.to_lowercase()
                .strip_prefix("content-length:")?
                .trim()
                .parse()
                .ok()
        })
        .last();
    let mut body = vec![0; length.unwrap_or(0)];
    let _ = reader.read_exact(&mut body);
    let mut words = request.split(' ');
    let method = words.next().unwrap_or_default();
    let address = words.next().unwrap_or_default();
    let body = String::from_utf8_lossy(&body);
    let entry = format!("{method} {site}{address} {body}");
    log.lock()
        .expect("the log")
        .push(entry.trim_end().to_string());

    let (path, query) = address.split_once('?').unwrap_or((address, ""));
    if path == "/moved" {
        let head = format!(
            "HTTP/1.1 302 Found\r\nLocation: {query}\r\nContent-Length: 0\r\n\
             Connection: close\r\n\r\n"
        );
        let _ = stream.write_all(head.as_bytes());
        return;
    }
    if path == "/slow" {
        thread::sleep(PATIENCE);
        return;
    }
    if path == "/listed.html" {
        let page = listed_secrets();
        let head = format!(
            "HTTP/1.1 200 OK\r\nContent-Type: text/html; charset=utf-8\r\nContent-Length: {}\r\n\
             Connection: close\r\n\r\n",
            page.len()
        );
        let _ = stream.write_all(head.as_bytes());
        let _ = stream.write_all(page.as_bytes());
        return;
    }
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
    log: Log,
    last_request: u64,
    /// Loads that Blitz reported to be holding, and who opened new windows. They can come together
    /// with something else that was waited for.
    held: VecDeque<(TabId, HeldId, HeldWhat)>,
    opened: VecDeque<Option<TabId>>,
    /// The address that each tab has, or `None` if Blitz can't tell.
    addresses: HashMap<TabId, Option<String>>,
    /// How often an address came into doubt.
    doubts: usize,
}

impl Browser {
    fn start() -> Self {
        let size = dpi::PhysicalSize::new(VIEW.width, VIEW.height);
        let context = SoftwareRenderingContext::new(size).expect("a software renderer");
        let config = EngineConfig {
            isolation: IsolationMode::SingleProcess,
            enable_sandbox: false,
            https_first: false,
            http_disk_cache_path: None,
        };
        let context: Rc<dyn RenderingContext> = Rc::new(context);
        let log = Log::default();
        Self {
            engine: ServoEngine::headless(config, context, Box::new(NoWaker)),
            site: serve(&log),
            other_site: serve(&log),
            log,
            last_request: 0,
            held: VecDeque::new(),
            opened: VecDeque::new(),
            addresses: HashMap::new(),
            doubts: 0,
        }
    }

    fn spin(&mut self) -> Vec<EngineEvent> {
        self.engine.spin_event_loop();
        let events = self.engine.drain_events();
        for event in &events {
            match event {
                EngineEvent::Page(PageNews::Held { tab, id, what }) => {
                    self.held.push_back((*tab, *id, what.clone()));
                }
                EngineEvent::WebViewOpened { opener, .. } => self.opened.push_back(*opener),
                EngineEvent::UrlChanged { tab_id, url, .. } => {
                    self.addresses.insert(*tab_id, Some(url.clone()));
                }
                EngineEvent::AddressInDoubt { tab_id, .. } => {
                    self.addresses.insert(*tab_id, None);
                    self.doubts += 1;
                }
                _ => {}
            }
        }
        events
    }

    /// Spin Servo until `check` finds what it wants in an event.
    fn wait<T>(&mut self, what: &str, mut check: impl FnMut(&EngineEvent) -> Option<T>) -> T {
        let started = Instant::now();
        while started.elapsed() < PATIENCE {
            for event in self.spin() {
                if let Some(found) = check(&event) {
                    return found;
                }
            }
            thread::sleep(Duration::from_millis(1));
        }
        panic!("waited too long for {what}");
    }

    /// Spin for a moment, in which nothing should come of what was done before.
    fn stay_quiet(&mut self) {
        self.spin_for(QUIET);
    }

    fn spin_for(&mut self, time: Duration) -> Vec<EngineEvent> {
        let started = Instant::now();
        let mut events = Vec::new();
        while started.elapsed() < time {
            events.extend(self.spin());
            thread::sleep(Duration::from_millis(1));
        }
        events
    }

    /// The next load that Blitz holds in `tab`.
    fn next_held(&mut self, tab: TabId) -> (HeldId, HeldWhat) {
        let started = Instant::now();
        while self.held.is_empty() {
            assert!(started.elapsed() < PATIENCE, "nothing was held");
            self.spin();
            thread::sleep(Duration::from_millis(1));
        }
        let (held_in, id, what) = self.held.pop_front().expect("a held load");
        assert_eq!(held_in, tab);
        (id, what)
    }

    fn refuse(&mut self, tab: TabId, id: HeldId) {
        self.spin();
        self.engine.answer_held(id, false);
        let stopped = EngineEvent::LoadStatusChanged {
            tab_id: tab,
            loading: false,
        };
        assert!(self.engine.drain_events().contains(&stopped));
    }

    /// What the servers were asked for at a path, on either site.
    fn asked(&self, path: &str) -> Vec<String> {
        let log = self.log.lock().expect("the log");
        let is_wanted = |entry: &&String| {
            let address = entry.split(' ').nth(1).unwrap_or_default();
            [&self.site, &self.other_site]
                .iter()
                .any(|site| address.strip_prefix(site.as_str()) == Some(path))
        };
        log.iter().filter(is_wanted).cloned().collect()
    }

    fn wait_until_asked(&mut self, path: &str) -> String {
        let started = Instant::now();
        loop {
            if let Some(entry) = self.asked(path).pop() {
                return entry;
            }
            assert!(started.elapsed() < PATIENCE, "{path} was never asked for");
            self.spin();
            thread::sleep(Duration::from_millis(1));
        }
    }

    /// Open the page to leave from, with nobody asked yet, and guard its tab.
    fn open_guarded(&mut self) {
        self.engine.set_guarded(TAB, false);
        self.open(&format!("leave.html?other={}/form.html", self.other_site));
        self.log.lock().expect("the log").clear();
        self.engine.set_guarded(TAB, true);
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

    /// Submit the form, and close the tab before Blitz has even heard of that.
    fn submit_and_close(&mut self) {
        for _ in 0..20 {
            self.click_by_hand("Send");
            // One spin lets the page submit. The request comes after it, and mostly stays unheard of.
            thread::sleep(QUIET);
            self.spin();
            let Some((tab, id, _)) = self.held.pop_front() else {
                thread::sleep(QUIET);
                self.engine.destroy_webview(TAB);
                return;
            };
            // It came during that very spin.
            self.refuse(tab, id);
        }
        panic!("Blitz always heard of the submission");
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
    every_listed_secret_is_known_to_the_script(&mut browser);
    a_long_page_is_read_in_parts(&mut browser);
    old_items_are_gone(&mut browser);
    junk_never_panics(&mut browser);
    fields_are_typed_in(&mut browser);
    options_are_chosen(&mut browser);
    clicks_are_real(&mut browser);
    keys_are_pressed(&mut browser);
    pages_and_panes_scroll(&mut browser);
    a_hidden_tab_is_worked_in(&mut browser);
    secrets_are_never_typed(&mut browser);
    an_item_that_changed_is_left_alone(&mut browser);
    typing_never_lands_elsewhere(&mut browser);
    text_that_missed_its_field_is_no_success(&mut browser);
    another_site_hears_nothing(&mut browser);
    a_click_that_never_came_is_no_success(&mut browser);
    a_key_is_guarded_too(&mut browser);
    a_point_that_is_not_on_its_item_is_never_pressed(&mut browser);
    typing_goes_on_after_a_rest(&mut browser);
    a_sharp_screen_changes_nothing(&mut browser);
    a_form_too_long_to_show_is_left_alone(&mut browser);
    leaving_a_page_counts_as_done(&mut browser);
    a_reload_gives_up_requests(&mut browser);
    no_request_is_lost(&mut browser);
    closing_an_unguarded_tab_still_sends(&mut browser);
    a_submission_waits_for_an_answer(&mut browser);
    pages_wait_for_an_answer(&mut browser);
    only_leaving_a_page_is_held(&mut browser);
    going_elsewhere_refuses_what_is_held(&mut browser);
    a_page_after_a_refusal_opens_once(&mut browser);
    a_refused_page_leaves_the_history_alone(&mut browser);
    a_pestering_frame_is_cut_short(&mut browser);
    an_address_too_long_to_show_is_refused(&mut browser);
    other_tabs_load_while_one_waits(&mut browser);
    a_new_window_is_guarded_too(&mut browser);
    a_new_tab_is_guarded_from_its_first_page(&mut browser);
    closing_a_tab_refuses_what_is_held(&mut browser);
    a_tab_that_is_not_guarded_holds_nothing(&mut browser);
    dropdowns_are_reported_and_answered(&mut browser);
    a_dropdown_is_reported_where_it_is(&mut browser);
    a_dropdown_goes_with_its_page(&mut browser);
    typed_text_stays_ahead_of_a_press(&mut browser);
    a_dropdown_opens_from_the_keyboard(&mut browser);
    agents_never_open_dropdowns(&mut browser);
    keys_on_other_things_do_as_before(&mut browser);
    a_list_opened_by_key_touches_nothing_but_its_dropdown(&mut browser);
    a_list_opened_by_key_is_dropped_when_it_is_stale(&mut browser);
    a_page_can_not_make_blitz_press_anything(&mut browser);
    pop_ups_are_reported_and_answered(&mut browser);
    a_pop_up_names_the_site_that_asked(&mut browser);
    an_old_page_never_has_the_name_of_the_new_one(&mut browser);
    a_page_that_servo_leaves_out_never_has_another_name(&mut browser);
    a_page_cannot_take_over_the_history_of_another(&mut browser);
    a_disguised_confirm_shows_nothing(&mut browser);
    an_unreported_page_never_has_the_address_before(&mut browser);
    a_page_never_has_the_address_it_took_over(&mut browser);
    ordinary_browsing_shows_no_doubt(&mut browser);
    a_page_cannot_keep_blitz_from_leaving(&mut browser);
    a_page_that_never_comes_leaves_the_address(&mut browser);
    a_blank_page_never_has_the_address_before(&mut browser);
    hostile_pop_ups_are_cut_and_cleaned(&mut browser);
    leaving_a_page_answers_its_pop_up(&mut browser);
    a_pestering_page_can_be_left(&mut browser);
    a_waiting_pop_up_holds_up_nothing_else(&mut browser);
    your_click_cancels_a_running_agent_act(&mut browser);
    mouse_move_and_wheel_do_not_cancel_a_running_agent_act(&mut browser);
    liar_truncated_form_action_and_get_forms(&mut browser);
    the_last_tab_can_be_closed_and_opened_again(&mut browser);
    adverts_are_blocked_while_an_order_waits(&mut browser);
    closing_the_browser_refuses_what_is_held(browser);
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

/// Fields that agents can use, as nothing about them is secret.
const ORDINARY: [&str; 12] = [
    "Postal code",
    "Promo code",
    "Country code",
    "Email",
    "Username",
    "Compass",
    "Order number",
    "Company",
    "Phone number",
    "Account name",
    "Card title",
    "Spin",
];

/// A page with two fields for everything that `blitz_core` knows as secret: one with a label, and
/// one that only its name in the code gives away. After them come ordinary fields, and expiry dates.
fn listed_secrets() -> String {
    use std::fmt::Write as _;

    let mut page = String::from("<!doctype html><meta charset=utf-8><title>Listed</title>");
    let entries = field_entries().map(|(entry, _)| (entry, entry.replace(' ', "_")));
    let anywhere = field_substrings().map(|entry| (entry, format!("x{entry}x")));
    for (at, (entry, code)) in entries.chain(anywhere).enumerate() {
        let _ = write!(
            page,
            "<label>{entry} <input value=leaked></label>\
             <input aria-label='Field {at}' name='{code}' value=leaked>"
        );
    }
    for (name, attributes) in [
        ("A", "id=oneTimeCode"),
        ("B", "id=cardNo"),
        ("C", "name=cc-number"),
        ("D", "name=ccnum"),
        ("E", "placeholder='Card no.'"),
        ("F", "title='OTPCode'"),
        ("G", "id=password2"),
        ("H", "placeholder='рassword'"),
        ("I", "placeholder='2FA'"),
        ("J", "id=creditcardnumber"),
        ("K", "name=otpcode"),
        ("L", "name=cardcvc2"),
    ] {
        let _ = write!(
            page,
            "<input aria-label='Field {name}' {attributes} value=leaked>"
        );
    }
    for entry in ORDINARY {
        let _ = write!(
            page,
            "<label>{entry} <input id='{entry}' value='open'></label>"
        );
    }
    for expiry in CARD_EXPIRY {
        let _ = write!(
            page,
            "<form><input placeholder='Card no.' value=leaked><input aria-label='{expiry}' \
             value=leaked></form><form><input name=passport aria-label=Passport value=open>\
             <input aria-label='{expiry}' value=open></form>"
        );
    }
    page
}

/// `page.js` must know everything that `blitz_core::secrets` does.
fn every_listed_secret_is_known_to_the_script(browser: &mut Browser) {
    browser.open("listed.html");
    let (mut from, mut open) = (0, Vec::new());
    loop {
        let reading = browser.read(from);
        assert!(!format!("{reading:?}").contains("leaked"), "{reading:#?}");
        for item in reading.items {
            assert_eq!(item.secret, item.value.is_none(), "{item:?}");
            open.extend(item.value.map(|_| item.name));
        }
        let Some(next) = reading.next else { break };
        from = next;
    }
    let mut usable: Vec<&str> = ORDINARY.to_vec();
    for expiry in CARD_EXPIRY {
        usable.extend(["Passport", expiry]);
    }
    assert_eq!(open, usable);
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
    let text = browser.read(0).text;
    assert!(text.contains("Counted 2"), "{text}");
}

/// Agents work while the person looks at another tab, and neither gets in the other's way.
fn a_hidden_tab_is_worked_in(browser: &mut Browser) {
    const FRONT: TabId = TabId(5);
    browser.open("tricky.html");
    let url = format!("{}/keys.html", browser.site);
    let made = browser.engine.create_webview(FRONT, &url, VIEW);
    made.expect("a web view");
    browser.wait_for_load("keys.html");

    assert_eq!(browser.act("Count", PageAction::Click), PageAnswer::Acted);
    assert_eq!(browser.act("Count", PageAction::Click), PageAnswer::Acted);
    let text = browser.read(0).text;
    assert!(text.contains("Counted 2"), "{text}");

    // The person's click in front leaves the agent's action alone.
    let act = PageRequest::Act {
        seen: browser.see("Count"),
        action: PageAction::Click,
    };
    let request = browser.send(act.clone());
    let corner = DevicePoint::new(2.0, 2.0).into();
    for action in [MouseButtonAction::Down, MouseButtonAction::Up] {
        let event = MouseButtonEvent::new(action, MouseButton::Primary, corner);
        browser
            .engine
            .send_input_event(InputEvent::MouseButton(event));
    }
    assert_eq!(browser.answer_to(request), PageAnswer::Acted);

    // Nor does it matter if the person comes to look, or goes away again.
    let request = browser.send(act.clone());
    browser.engine.set_active_tab(Some(TAB));
    assert_eq!(browser.answer_to(request), PageAnswer::Acted);
    let request = browser.send(act);
    browser.engine.set_active_tab(None);
    assert_eq!(browser.answer_to(request), PageAnswer::Acted);
    let text = browser.read(0).text;
    assert!(text.contains("Counted 5"), "{text}");

    browser.engine.set_active_tab(Some(FRONT));
    browser.open("form.html");
    let typed = browser.act("Name", type_in("Ada Lovelace", true));
    assert_eq!(typed, PageAnswer::Acted);
    assert_eq!(browser.value("Name"), "Ada Lovelace");
    let chosen = browser.act("Country", choose("Japan"));
    assert_eq!(chosen, PageAnswer::Acted);
    assert_eq!(browser.value("Country"), "Japan");

    browser.engine.destroy_webview(FRONT);
    browser.engine.set_active_tab(Some(TAB));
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
        form_action: None,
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

fn a_point_that_is_not_on_its_item_is_never_pressed(browser: &mut Browser) {
    browser.open("liar.html");
    let seen = browser.see("Harmless");
    let harmless = seen.item.at;
    let act = PageRequest::Act {
        seen,
        action: PageAction::Click,
    };
    // Where the page says that the mouse goes is told before it goes there.
    let mut told = Vec::new();
    let request = browser.send(act);
    let answer = browser.wait("an answer", |event| match event {
        EngineEvent::Page(PageNews::Pressing { item, .. }) => {
            told.push(*item);
            None
        }
        EngineEvent::Page(PageNews::Answer {
            request: one,
            answer,
            ..
        }) if *one == request => Some(answer.clone()),
        _ => None,
    });
    assert_eq!(answer, failed(PageFailure::Changed));
    assert!(told.is_empty());
    let text = browser.read(0).text;
    assert!(text.contains("Pressed: nothing"), "{text}");

    // Without the lie, the box that is told is where the item is.
    browser.click_by_hand("Be honest");
    browser.wait_to_read("honest now");
    let (seen, place) = browser.locate(harmless);
    let action = PageAction::Click;
    let request = browser.send(PageRequest::Act { seen, action });
    let pressed = browser.wait("where it goes", |event| match event {
        EngineEvent::Page(PageNews::Pressing { item, rect, .. }) if *item == harmless => {
            Some(rect.clone())
        }
        _ => None,
    });
    assert_eq!(pressed, place);
    assert_eq!(browser.answer_to(request), PageAnswer::Acted);
    browser.wait_to_read("Pressed: harmless");
}

/// Whatever else happens, the engine says when it has to be looked after again.
fn typing_goes_on_after_a_rest(browser: &mut Browser) {
    browser.open("tricky.html");
    let seen = browser.see("Name");
    let action = type_in("Ada", true);
    assert_eq!(browser.engine.wakes_at(), None);
    browser.send(PageRequest::Act { seen, action });
    let started = Instant::now();
    let wakes_at = loop {
        assert!(started.elapsed() < PATIENCE, "it never rested");
        browser.spin();
        if let Some(at) = browser.engine.wakes_at() {
            break at;
        }
        thread::sleep(Duration::from_millis(1));
    };
    assert!(wakes_at <= Instant::now() + Duration::from_millis(50));
    // Nothing else wakes the engine now.
    thread::sleep(Duration::from_millis(60));
    browser.wait("the text", |event| {
        matches!(event, EngineEvent::Page(PageNews::Answer { answer, .. }) if *answer == PageAnswer::Acted)
            .then_some(())
    });
    assert_eq!(browser.engine.wakes_at(), None);
    assert_eq!(browser.value("Name"), "Ada");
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

fn click(browser: &mut Browser, name: &str) {
    let answer = browser.act(name, PageAction::Click);
    assert_eq!(answer, PageAnswer::Acted, "{name}");
}

fn submission(url: String) -> HeldWhat {
    HeldWhat::Submission { url }
}

const fn page(url: String) -> HeldWhat {
    HeldWhat::Page { url }
}

fn a_submission_waits_for_an_answer(browser: &mut Browser) {
    browser.open_guarded();
    let sent = format!("{}/sent", browser.site);
    browser.act("Name", type_in("Ada", true));
    click(browser, "Send");
    let (first, what) = browser.next_held(TAB);
    assert_eq!(what, submission(sent.clone()));

    // The page goes on meanwhile. Not guarding the tab any more lets nothing go.
    click(browser, "Count");
    browser.engine.set_guarded(TAB, false);
    browser.stay_quiet();
    browser.engine.set_guarded(TAB, true);
    assert_eq!(browser.asked("/sent"), [""; 0]);

    browser.refuse(TAB, first);
    browser.stay_quiet();
    assert_eq!(browser.value("Name"), "Ada");
    browser.wait_to_read("Counted 1");
    // It was answered once and for all.
    browser.engine.answer_held(first, true);
    browser.stay_quiet();
    assert_eq!(browser.asked("/sent"), [""; 0]);
    assert!(browser.held.is_empty());

    click(browser, "Send");
    let (second, what) = browser.next_held(TAB);
    assert_eq!(what, submission(sent.clone()));
    assert_ne!(second, first);
    browser.engine.answer_held(second, true);
    browser.wait_until_asked("/sent");
    browser.stay_quiet();
    assert_eq!(browser.asked("/sent"), [format!("POST {sent} name=Ada")]);
    assert_ne!(browser.read(0).title, "Leave");
}

/// Without a tab the surface that pages are painted on shrinks, and it has to grow back.
fn the_last_tab_can_be_closed_and_opened_again(browser: &mut Browser) {
    browser.engine.set_guarded(TAB, false);
    for tab in 1..10 {
        browser.engine.destroy_webview(TabId(tab));
    }
    for _ in 0..3 {
        assert_eq!(browser.engine.live_view_count(), 0);
        browser.stay_quiet();
        browser.open("leave.html?other=/form.html");
        click(browser, "Count");
        browser.wait_to_read("Counted 1");
        browser.engine.destroy_webview(TAB);
    }
    browser.open("form.html");
}

/// The ad blocker and the check of what agents send see the same requests.
fn adverts_are_blocked_while_an_order_waits(browser: &mut Browser) {
    const ADVERTS: [&str; 4] = [
        "/ads/banner.js",
        "/ads/pixel.png",
        "/ads/frame.html",
        "/ads/track",
    ];
    let blocker = Rc::new(ContentBlocker::default());
    for (list, rules) in [(FilterList::Ads, "/ads/*"), (FilterList::Trackers, "")] {
        let compiled = CompiledList::compile(list, rules.to_string());
        blocker.load(&compiled).expect("the rules");
    }
    browser.engine.attach_blocker(Rc::clone(&blocker));
    browser.engine.set_guarded(TAB, false);
    browser.log.lock().expect("the log").clear();
    browser.open("adverts.html");
    browser.engine.set_guarded(TAB, true);
    click(browser, "Track");
    browser.wait_to_read("Was not tracked");
    browser.wait_until_asked("/picture.png");
    for advert in ADVERTS {
        assert_eq!(browser.asked(advert), [""; 0], "{advert}");
    }
    // Servo can ask twice for a script: once ahead of time, and again when it gets there.
    let count = blocker.blocked(FilterList::Ads);
    assert!((4..=6).contains(&count), "{count}");

    // The rules match the order's address too, but where a tab goes is not up to them. It waits.
    let order = format!("{}/ads/order", browser.site);
    browser.act("Item", type_in("Lamp", true));
    click(browser, "Order");
    let (refused, what) = browser.next_held(TAB);
    assert_eq!(what, submission(order.clone()));
    browser.stay_quiet();
    browser.refuse(TAB, refused);
    browser.stay_quiet();
    assert_eq!(browser.asked("/ads/order"), [""; 0]);

    click(browser, "Order");
    let (allowed, what) = browser.next_held(TAB);
    assert_eq!(what, submission(order.clone()));
    browser.engine.answer_held(allowed, true);
    browser.wait_until_asked("/ads/order");
    browser.stay_quiet();
    assert_eq!(
        browser.asked("/ads/order"),
        [format!("POST {order} item=Lamp")]
    );
    assert_eq!(blocker.blocked(FilterList::Ads), count);

    // The tab still opens pages, and a pause lets everything through.
    browser.engine.set_guarded(TAB, false);
    blocker.set_paused(true);
    browser.open("adverts.html");
    browser.engine.set_guarded(TAB, true);
    click(browser, "Track");
    browser.wait_to_read("Was tracked");
    for advert in ADVERTS {
        browser.wait_until_asked(advert);
    }
    assert_eq!(blocker.blocked(FilterList::Ads), count);
    browser.engine.set_guarded(TAB, false);
    browser.engine.attach_blocker(Rc::default());
}

fn pages_wait_for_an_answer(browser: &mut Browser) {
    browser.open_guarded();
    let other = format!("{}/form.html", browser.other_site);
    click(browser, "Elsewhere");
    let (id, what) = browser.next_held(TAB);
    assert_eq!(what, page(other.clone()));
    browser.refuse(TAB, id);

    click(browser, "Moved");
    let moved = format!("{}/moved?{other}", browser.site);
    let (id, what) = browser.next_held(TAB);
    assert_eq!(what, page(moved));
    browser.engine.answer_held(id, true);
    // Where that leads is a new question. Servo doesn't say where it is, so neither does Blitz.
    let (id, what) = browser.next_held(TAB);
    assert_eq!(what, page(String::new()));
    browser.stay_quiet();
    assert_eq!(browser.asked("/form.html"), [""; 0]);
    assert_eq!(browser.read(0).title, "Leave");
    browser.refuse(TAB, id);

    click(browser, "Moved");
    for _ in 0..2 {
        let (id, _) = browser.next_held(TAB);
        browser.engine.answer_held(id, true);
    }
    browser.wait_to_read("Parcels arrive");
    assert_eq!(browser.read(0).url, other);
}

fn only_leaving_a_page_is_held(browser: &mut Browser) {
    browser.open_guarded();
    click(browser, "Send framed");
    let (id, what) = browser.next_held(TAB);
    assert_eq!(what, submission(format!("{}/sent-framed", browser.site)));
    browser.refuse(TAB, id);
    // Servo takes a link inside a frame for one of the whole tab, so it is held to be safe.
    click(browser, "Framed link");
    let (id, what) = browser.next_held(TAB);
    let framed = format!("{}/form.html?framed", browser.site);
    assert_eq!(what, page(framed));
    browser.refuse(TAB, id);

    click(browser, "Show an advert");
    browser.wait_until_asked("/form.html");
    click(browser, "Send quietly");
    browser.wait_to_read("sent quietly 1");
    browser.wait_until_asked("/beacon");
    assert_eq!(browser.asked("/sent-framed"), [""; 0]);
    named(&browser.read(0).items, "Send framed");
    assert!(browser.held.is_empty(), "{:?}", browser.held);
}

fn going_elsewhere_refuses_what_is_held(browser: &mut Browser) {
    let form = format!("{}/form.html", browser.site);
    browser.open_guarded();
    let here = browser.read(0).url;
    click(browser, "Send");
    let (sent, _) = browser.next_held(TAB);
    browser.engine.navigate(TAB, &form).expect("a navigation");
    let (id, what) = browser.next_held(TAB);
    assert_eq!(what, page(form.clone()));
    browser.engine.answer_held(sent, true);
    // Straight after a refusal, too.
    browser.refuse(TAB, id);
    browser.engine.navigate(TAB, &form).expect("a navigation");
    let (id, what) = browser.next_held(TAB);
    assert_eq!(what, page(form));
    browser.engine.answer_held(id, true);
    browser.wait_to_read("Parcels arrive");
    assert_eq!(browser.asked("/sent"), [""; 0]);

    browser.open_guarded();
    click(browser, "Send");
    browser.next_held(TAB);
    browser.engine.reload(TAB, &here).expect("a reload");
    let (id, what) = browser.next_held(TAB);
    assert_eq!(what, page(here));
    browser.engine.answer_held(id, true);
    browser.wait_for_load("the page again");
    assert_eq!(browser.value("Name"), "");

    click(browser, "Send");
    let (id, _) = browser.next_held(TAB);
    browser.engine.stop(TAB);
    browser.engine.answer_held(id, true);
    browser.stay_quiet();
    assert_eq!(browser.asked("/sent"), [""; 0]);
    assert!(browser.held.is_empty(), "{:?}", browser.held);
}

fn a_new_window_is_guarded_too(browser: &mut Browser) {
    const WINDOW: TabId = TabId(2);
    browser.open_guarded();
    let sent = format!("{}/sent-window", browser.site);
    for allow in [false, true] {
        browser.opened.clear();
        click(browser, "Send in a window");
        // It can't be said where the load is held before the window has a tab.
        browser.stay_quiet();
        assert_eq!(browser.opened, [Some(TAB)]);
        assert!(browser.held.is_empty(), "{:?}", browser.held);
        browser.engine.adopt_webview(WINDOW, VIEW);
        let (id, what) = browser.next_held(WINDOW);
        assert_eq!(what, submission(sent.clone()));
        assert_eq!(browser.asked("/sent-window"), [""; 0]);
        if allow {
            browser.engine.answer_held(id, true);
            browser.wait_until_asked("/sent-window");
        }
        browser.engine.destroy_webview(WINDOW);
        browser.stay_quiet();
    }
    assert_eq!(browser.asked("/sent-window"), [format!("POST {sent}")]);
}

fn a_new_tab_is_guarded_from_its_first_page(browser: &mut Browser) {
    const NEW: TabId = TabId(3);
    browser.open_guarded();
    let url = format!("{}/form.html", browser.site);
    browser.engine.set_guarded(NEW, true);
    let made = browser.engine.create_webview(NEW, &url, VIEW);
    made.expect("a web view");
    let (id, what) = browser.next_held(NEW);
    assert_eq!(what, page(url.clone()));
    browser.stay_quiet();
    assert_eq!(browser.asked("/form.html"), [""; 0]);
    browser.refuse(NEW, id);
    browser.engine.navigate(NEW, &url).expect("a navigation");
    let (id, what) = browser.next_held(NEW);
    assert_eq!(what, page(url.clone()));
    browser.engine.answer_held(id, true);
    browser.wait_until_asked("/form.html");
    browser.engine.destroy_webview(NEW);
    browser.engine.set_active_tab(Some(TAB));
}

/// Only the tab's own guard counts, not that of others.
fn closing_an_unguarded_tab_still_sends(browser: &mut Browser) {
    const OTHER: TabId = TabId(4);
    browser.open_guarded();
    browser.engine.set_guarded(TAB, false);
    browser.engine.set_guarded(OTHER, true);
    browser.submit_and_close();
    browser.wait_until_asked("/sent");
    browser.stay_quiet();
    assert_eq!(browser.asked("/sent").len(), 1);
    browser.engine.set_guarded(OTHER, false);
}

fn a_pestering_frame_is_cut_short(browser: &mut Browser) {
    const MOST: usize = 8;
    browser.open_guarded();
    click(browser, "Pester");
    browser.wait_to_read("Pestered enough");
    browser.stay_quiet();
    assert_eq!(browser.held.len(), MOST);
    for (tab, _, what) in &browser.held {
        assert_eq!(*tab, TAB);
        assert_eq!(*what, submission(format!("{}/pestered", browser.site)));
    }

    // It can't keep Blitz from leaving, not even straight after a refusal.
    let form = format!("{}/form.html", browser.site);
    for allow in [false, true] {
        browser.engine.navigate(TAB, &form).expect("a navigation");
        browser.held.clear();
        let id = loop {
            let (id, what) = browser.next_held(TAB);
            if what == page(form.clone()) {
                break id;
            }
        };
        browser.engine.answer_held(id, allow);
    }
    browser.wait_to_read("Parcels arrive");
    browser.stay_quiet();
    assert_eq!(browser.asked("/pestered"), [""; 0]);
    browser.held.clear();
}

fn an_address_too_long_to_show_is_refused(browser: &mut Browser) {
    browser.open_guarded();
    click(browser, "Long address");
    browser.stay_quiet();
    assert!(browser.held.is_empty(), "{:?}", browser.held);
    assert_eq!(browser.read(0).title, "Leave");
    let log = browser.log.lock().expect("the log");
    assert!(!log.iter().any(|entry| entry.contains("xxx")));
}

/// Right after a refusal Blitz asks for a page again and again, until Servo opens it.
fn a_page_after_a_refusal_opens_once(browser: &mut Browser) {
    browser.open_guarded();
    let here = browser.read(0).url;
    click(browser, "Send");
    let (id, _) = browser.next_held(TAB);
    browser.refuse(TAB, id);
    browser.engine.set_guarded(TAB, false);
    // Servo loads the page anew, even for a part of it.
    let part = format!("{here}#count");
    browser.engine.navigate(TAB, &part).expect("a navigation");
    let opened =
        |event: &EngineEvent| matches!(event, EngineEvent::UrlChanged { url, .. } if *url == part);
    browser.wait("the part", |event| opened(event).then_some(()));
    // Servo tells twice of one page.
    let again = browser.spin_for(QUIET);
    assert!(again.iter().filter(|event| opened(event)).count() <= 1);
    let path = here.strip_prefix(&browser.site).expect("a path");
    assert_eq!(browser.asked(path).len(), 1);
}

fn a_refused_page_leaves_the_history_alone(browser: &mut Browser) {
    browser.open_guarded();
    let form = format!("{}/form.html", browser.site);
    browser.engine.navigate(TAB, &form).expect("a navigation");
    let (id, _) = browser.next_held(TAB);
    browser.refuse(TAB, id);
    // The page goes elsewhere by itself, so Back has to lead to it again.
    click(browser, "Elsewhere");
    let (id, _) = browser.next_held(TAB);
    browser.engine.answer_held(id, true);
    let replaced = browser.wait("the page", |event| match event {
        EngineEvent::UrlChanged {
            replace_current, ..
        } => Some(*replace_current),
        _ => None,
    });
    browser.wait_to_read("Parcels arrive");
    assert!(!replaced);
}

fn other_tabs_load_while_one_waits(browser: &mut Browser) {
    const NEW: TabId = TabId(5);
    browser.open_guarded();
    click(browser, "Send");
    let (id, _) = browser.next_held(TAB);
    let url = format!("{}/form.html", browser.site);
    let made = browser.engine.create_webview(NEW, &url, VIEW);
    made.expect("a web view");
    browser.wait("the other tab", |event| {
        let loaded = EngineEvent::LoadStatusChanged {
            tab_id: NEW,
            loading: false,
        };
        (*event == loaded).then_some(())
    });
    assert_eq!(browser.asked("/form.html").len(), 1);
    assert_eq!(browser.asked("/sent"), [""; 0]);
    browser.engine.destroy_webview(NEW);
    browser.engine.set_active_tab(Some(TAB));
    browser.refuse(TAB, id);
}

fn closing_a_tab_refuses_what_is_held(browser: &mut Browser) {
    browser.open_guarded();
    click(browser, "Send");
    let (id, _) = browser.next_held(TAB);
    browser.engine.destroy_webview(TAB);
    browser.engine.answer_held(id, true);
    browser.stay_quiet();

    // Before Blitz has even heard of the submission, too.
    let url = format!("{}/leave.html", browser.site);
    browser.engine.set_guarded(TAB, false);
    let made = browser.engine.create_webview(TAB, &url, VIEW);
    made.expect("a web view");
    browser.wait_for_load("the page");
    browser.engine.set_guarded(TAB, true);
    browser.submit_and_close();
    browser.stay_quiet();
    assert_eq!(browser.asked("/sent"), [""; 0]);
    assert!(browser.held.is_empty(), "{:?}", browser.held);
}

fn a_tab_that_is_not_guarded_holds_nothing(browser: &mut Browser) {
    browser.open_guarded();
    browser.engine.set_guarded(TAB, false);
    click(browser, "Send");
    browser.wait_until_asked("/sent");
    browser.stay_quiet();
    assert_eq!(browser.asked("/sent").len(), 1);
    assert!(browser.held.is_empty(), "{:?}", browser.held);
}

struct Dropdown {
    id: ControlId,
    at: PageRect,
    choices: Vec<Choice>,
    chosen: Vec<usize>,
    several: bool,
}

impl Browser {
    /// Click an item by hand, on a screen with `scale` device pixels to each logical one.
    fn press(&mut self, name: &str, scale: f32) -> (PageRect, Dropdown) {
        let at = named(&self.read(0).items, name).at;
        let rect = self.locate(at).1;
        let point = DevicePoint::new(
            (rect.x + rect.w / 2.0) * scale,
            (rect.y + rect.h / 2.0) * scale,
        );
        for action in [MouseButtonAction::Down, MouseButtonAction::Up] {
            let event = MouseButtonEvent::new(action, MouseButton::Primary, point.into());
            self.engine.send_input_event(InputEvent::MouseButton(event));
        }
        (rect, self.next_dropdown())
    }

    fn next_dropdown(&mut self) -> Dropdown {
        self.wait("a dropdown", |event| match event {
            EngineEvent::Page(PageNews::Dropdown {
                tab: TAB,
                id,
                at,
                choices,
                chosen,
                several,
            }) => Some(Dropdown {
                id: *id,
                at: at.clone(),
                choices: choices.clone(),
                chosen: chosen.clone(),
                several: *several,
            }),
            _ => None,
        })
    }

    fn wait_until_gone(&mut self, id: ControlId) {
        self.wait("the dropdown to go", |event| {
            let gone = EngineEvent::Page(PageNews::ControlGone { tab: TAB, id });
            (*event == gone).then_some(())
        });
    }

    fn expect_value(&mut self, name: &str, wanted: &str) {
        let started = Instant::now();
        while self.value(name) != wanted {
            assert!(started.elapsed() < PATIENCE, "{name} is not {wanted}");
            self.spin();
        }
    }
}

fn assert_close(one: &PageRect, other: &PageRect) {
    let off = [
        one.x - other.x,
        one.y - other.y,
        one.w - other.w,
        one.h - other.h,
    ];
    assert!(off.iter().all(|by| by.abs() <= 1.5), "{one:?} {other:?}");
}

fn dropdowns_are_reported_and_answered(browser: &mut Browser) {
    browser.engine.set_active_tab(Some(TAB));
    browser.open("form.html");
    let (rect, first) = browser.press("Country", 1.0);
    assert_close(&first.at, &rect);
    let labels: Vec<&str> = first.choices.iter().map(|c| c.label.as_str()).collect();
    assert_eq!(labels, ["France", "Japan", "Peru"]);
    assert_eq!((first.chosen.as_slice(), first.several), (&[0][..], false));
    // It stays open while Blitz takes the keyboard, as for its own list, and the page gets the
    // keyboard back right after the answer.
    browser.engine.set_active_focused(false);
    let events = browser.spin_for(QUIET);
    let gone =
        |event: &EngineEvent| matches!(event, EngineEvent::Page(PageNews::ControlGone { .. }));
    assert!(!events.iter().any(gone), "{events:?}");

    browser.engine.answer_dropdown(first.id, Some(vec![2]));
    browser.engine.set_active_focused(true);
    browser.expect_value("Country", "Peru");
    // Once only.
    browser.engine.answer_dropdown(first.id, Some(vec![1]));
    browser.stay_quiet();
    assert_eq!(browser.value("Country"), "Peru");

    // Nothing, a choice that isn't there, and no choice at all keep the value.
    for answer in [None, Some(vec![9]), Some(Vec::new())] {
        let (_, next) = browser.press("Country", 1.0);
        assert_ne!(next.id, first.id);
        assert_eq!(next.chosen, [2]);
        browser.engine.answer_dropdown(next.id, answer);
        browser.stay_quiet();
        assert_eq!(browser.value("Country"), "Peru");
    }
}

fn a_dropdown_is_reported_where_it_is(browser: &mut Browser) {
    for scale in [1.0, 2.0] {
        browser.engine.set_scale_factor(scale);
        browser.open("choices.html");
        // Finding the item scrolls the page to it.
        let (rect, list) = browser.press("Toppings", scale);
        assert_close(&list.at, &rect);
        let choice = |id, label: &str, group: Option<&str>, enabled| Choice {
            id,
            label: label.to_string(),
            group: group.map(str::to_string),
            enabled,
        };
        assert_eq!(
            list.choices,
            [
                choice(0, "Basil", None, true),
                choice(1, "Brie", Some("Cheese"), true),
                choice(2, "Feta", Some("Cheese"), false),
                choice(3, "Olives", None, true),
            ]
        );
        assert_eq!((list.chosen.as_slice(), list.several), (&[0][..], true));
        browser.engine.answer_dropdown(list.id, Some(vec![1, 3]));
        browser.stay_quiet();
        let (_, again) = browser.press("Toppings", scale);
        assert_eq!(again.chosen, [1, 3]);
        browser.engine.answer_dropdown(again.id, None);

        let (rect, framed) = browser.press("Framed", scale);
        assert_close(&framed.at, &rect);
        browser.engine.answer_dropdown(framed.id, None);
    }
    browser.engine.set_scale_factor(1.0);

    // A page decides how much there is to show, so it is cut short.
    let (_, many) = browser.press("Many", 1.0);
    assert_eq!(many.choices.len(), 2000);
    assert_eq!(many.choices[0].label.chars().count(), 200);
    assert!(many.choices[0].label.starts_with("A very long "));
    assert_eq!(many.chosen, [0usize; 0], "the current one is not shown");
    browser.engine.answer_dropdown(many.id, None);
    browser.stay_quiet();
    let (_, after) = browser.press("Many", 1.0);
    assert_eq!(after.chosen, [0usize; 0]);
    browser.engine.answer_dropdown(after.id, Some(vec![5]));
    browser.expect_value("Many", "Number 5");
}

fn a_dropdown_goes_with_its_page(browser: &mut Browser) {
    browser.open("form.html");
    let (_, list) = browser.press("Country", 1.0);
    let url = format!("{}/choices.html", browser.site);
    browser.engine.navigate(TAB, &url).expect("a navigation");
    browser.wait_until_gone(list.id);
    browser.engine.answer_dropdown(list.id, Some(vec![1]));

    browser.open("form.html");
    let (_, list) = browser.press("Country", 1.0);
    browser.engine.destroy_webview(TAB);
    browser.wait_until_gone(list.id);
    browser.engine.answer_dropdown(list.id, Some(vec![1]));
    browser.stay_quiet();
    browser.open("form.html");
    assert_eq!(browser.value("Country"), "France");
}

impl Browser {
    /// Press a key down and let it up, as the app does for a person.
    fn key(&mut self, key: &Key, code: Code, modifiers: Modifiers) {
        for state in [KeyState::Down, KeyState::Up] {
            let event = KeyboardEvent::new_without_event(
                state,
                key.clone(),
                code,
                Location::Standard,
                modifiers,
                false,
                false,
            );
            self.engine.send_input_event(InputEvent::Keyboard(event));
        }
    }

    fn assert_no_dropdown(&mut self) {
        let events = self.spin_for(QUIET);
        let dropdown =
            |event: &EngineEvent| matches!(event, EngineEvent::Page(PageNews::Dropdown { .. }));
        assert!(!events.iter().any(dropdown), "{events:?}");
    }
}

fn typed_text_stays_ahead_of_a_press(browser: &mut Browser) {
    browser.open("form.html");
    browser.click_by_hand("Name");
    browser.stay_quiet();
    let at = named(&browser.read(0).items, "Country").at;
    let rect = browser.locate(at).1;
    let point = DevicePoint::new(rect.x + rect.w / 2.0, rect.y + rect.h / 2.0).into();
    // Text and a press with no time between them.
    let text = "abcdefghij";
    for letter in text.chars() {
        let commit = ImeEvent::Commit(letter.to_string());
        browser.engine.send_input_event(InputEvent::Ime(commit));
    }
    for action in [MouseButtonAction::Down, MouseButtonAction::Up] {
        let event = MouseButtonEvent::new(action, MouseButton::Primary, point);
        browser
            .engine
            .send_input_event(InputEvent::MouseButton(event));
    }
    let list = browser.next_dropdown();
    browser.engine.answer_dropdown(list.id, None);
    browser.expect_value("Name", text);
}

fn a_dropdown_opens_from_the_keyboard(browser: &mut Browser) {
    let space = Key::Character(" ".to_string());
    let enter = Key::Named(NamedKey::Enter);
    let down = Key::Named(NamedKey::ArrowDown);

    // In a text field the keys do what they always did.
    browser.open("form.html");
    browser.click_by_hand("Name");
    browser.stay_quiet();
    browser.key(
        &Key::Character("a".to_string()),
        Code::KeyA,
        Modifiers::empty(),
    );
    browser.key(&space, Code::Space, Modifiers::empty());
    browser.key(
        &Key::Character("b".to_string()),
        Code::KeyB,
        Modifiers::empty(),
    );
    browser.key(&down, Code::ArrowDown, Modifiers::ALT);
    browser.assert_no_dropdown();
    assert_eq!(browser.value("Name"), "a b");

    // Reached with the keyboard alone.
    browser.log.lock().expect("the log").clear();
    let tab = Key::Named(NamedKey::Tab);
    browser.key(&tab, Code::Tab, Modifiers::empty());
    browser.key(&tab, Code::Tab, Modifiers::empty());
    for (key, code, modifiers, index, value) in [
        (&space, Code::Space, Modifiers::empty(), 1, "Japan"),
        (&enter, Code::Enter, Modifiers::empty(), 2, "Peru"),
        (&down, Code::ArrowDown, Modifiers::ALT, 0, "France"),
    ] {
        // It is as wide as what is chosen.
        let at = named(&browser.read(0).items, "Country").at;
        let rect = browser.locate(at).1;
        browser.key(key, code, modifiers);
        let list = browser.next_dropdown();
        assert_close(&list.at, &rect);
        browser.engine.answer_dropdown(list.id, Some(vec![index]));
        browser.expect_value("Country", value);
    }
    assert!(!browser.read(0).text.contains("Thank"), "nothing was sent");
    assert!(browser.asked("/sent").is_empty());

    browser.open("choices.html");
    // A page that takes the key for itself keeps it.
    let (_, kept) = browser.press("Kept", 1.0);
    browser.engine.answer_dropdown(kept.id, None);
    browser.stay_quiet();
    for (key, code) in [(&space, Code::Space), (&enter, Code::Enter)] {
        browser.key(key, code, Modifiers::empty());
        browser.assert_no_dropdown();
    }
    // In a frame, and on a page that has scrolled, where Space must not scroll it further.
    for name in ["Framed", "Toppings"] {
        let (rect, first) = browser.press(name, 1.0);
        browser.engine.answer_dropdown(first.id, None);
        browser.stay_quiet();
        browser.key(&space, Code::Space, Modifiers::empty());
        let list = browser.next_dropdown();
        assert_close(&list.at, &rect);
        browser.engine.answer_dropdown(list.id, None);
    }
}

fn agents_never_open_dropdowns(browser: &mut Browser) {
    browser.open("form.html");
    for action in [
        PageAction::Click,
        PageAction::Press(PageKey::Space),
        PageAction::Press(PageKey::Enter),
    ] {
        assert_eq!(browser.act("Country", action), failed(PageFailure::Broken));
    }
    browser.assert_no_dropdown();
    assert_eq!(browser.act("Country", choose("Peru")), PageAnswer::Acted);
}

impl Browser {
    fn tab_forward(&mut self, times: usize) {
        for _ in 0..times {
            self.key(&Key::Named(NamedKey::Tab), Code::Tab, Modifiers::empty());
        }
    }

    fn press_space(&mut self) {
        let space = Key::Character(" ".to_string());
        self.key(&space, Code::Space, Modifiers::empty());
    }

    fn logged(&mut self, what: &str) -> usize {
        self.read(0).text.matches(what).count()
    }
}

fn keys_on_other_things_do_as_before(browser: &mut Browser) {
    let enter = Key::Named(NamedKey::Enter);
    browser.open("keys.html");
    browser.tab_forward(1);
    browser.key(&enter, Code::Enter, Modifiers::empty());
    browser.wait_to_read("submitted;");
    browser.tab_forward(1);
    browser.key(&enter, Code::Enter, Modifiers::empty());
    browser.press_space();
    browser.assert_no_dropdown();
    assert_eq!(browser.logged("tapped;"), 2);
    assert_eq!(browser.logged("submitted;"), 1);
}

fn a_list_opened_by_key_touches_nothing_but_its_dropdown(browser: &mut Browser) {
    browser.open("keys.html");
    browser.tab_forward(3);
    browser.press_space();
    let list = browser.next_dropdown();
    let labels: Vec<&str> = list.choices.iter().map(|c| c.label.as_str()).collect();
    assert_eq!(labels, ["One", "Two", "Three"]);
    assert_eq!((list.chosen.as_slice(), list.several), (&[0][..], false));
    browser.assert_no_dropdown();
    assert_eq!(browser.logged("saw-"), 0);
    assert_eq!(browser.logged("input;"), 0);

    browser.engine.answer_dropdown(list.id, Some(vec![1]));
    browser.expect_value("Pick", "Two");
    browser.engine.answer_dropdown(list.id, Some(vec![2]));
    browser.stay_quiet();
    assert_eq!(browser.value("Pick"), "Two");
    assert_eq!(browser.logged("input;"), 1);
    assert_eq!(browser.logged("change;"), 1);
    assert_eq!(browser.logged("saw-"), 0);
}

fn a_list_opened_by_key_is_dropped_when_it_is_stale(browser: &mut Browser) {
    for button in ["Grow", "Shut", "Take away"] {
        browser.open("keys.html");
        browser.tab_forward(3);
        browser.press_space();
        let list = browser.next_dropdown();
        browser.click_by_hand(button);
        browser.stay_quiet();
        browser.engine.answer_dropdown(list.id, Some(vec![2]));
        browser.stay_quiet();
        assert_eq!(browser.logged("input;"), 0, "{button}");
        assert_eq!(browser.logged("change;"), 0, "{button}");
    }

    browser.open("keys.html");
    browser.tab_forward(3);
    browser.press_space();
    let list = browser.next_dropdown();
    browser.open("keys.html");
    browser.engine.answer_dropdown(list.id, Some(vec![2]));
    browser.stay_quiet();
    assert_eq!(browser.value("Pick"), "One");
    assert_eq!(browser.logged("input;"), 0);
}

fn a_page_can_not_make_blitz_press_anything(browser: &mut Browser) {
    let target = format!("{}/forge-target.html", browser.other_site);
    // Over the frame of another site, and over the page's own button.
    for x in [200, 500] {
        browser.open(&format!("forge.html?x={x}&wait=0&other={target}"));
        browser.stay_quiet();
        browser.log.lock().expect("the log").clear();
        // An ordinary click on nothing, then a key.
        let blank = DevicePoint::new(20.0, 500.0).into();
        for action in [MouseButtonAction::Down, MouseButtonAction::Up] {
            let event = MouseButtonEvent::new(action, MouseButton::Primary, blank);
            browser
                .engine
                .send_input_event(InputEvent::MouseButton(event));
        }
        browser.assert_no_dropdown();
        browser.press_space();
        // All it can do is list what it likes for itself, within limits.
        let list = browser.next_dropdown();
        assert_eq!(list.choices.len(), 2000);
        assert!(list.choices[0].label.chars().count() <= 200);
        assert_eq!(list.chosen, [0]);
        let at = list.at;
        assert!(at.x >= 0.0 && at.y >= 0.0, "{at:?}");
        assert!(at.x + at.w <= 1000.0 && at.y + at.h <= 800.0, "{at:?}");
        browser.engine.answer_dropdown(list.id, Some(vec![1]));
        browser.stay_quiet();
        let log = browser.log.lock().expect("the log").clone();
        assert!(
            !log.iter().any(|entry| entry.contains("/clicked")),
            "{log:?}"
        );
    }

    // An answer that comes late is not shown.
    browser.open(&format!("forge.html?x=200&wait=1500&other={target}"));
    browser.press_space();
    let events = browser.spin_for(Duration::from_secs(5));
    let dropdown =
        |event: &EngineEvent| matches!(event, EngineEvent::Page(PageNews::Dropdown { .. }));
    assert!(!events.iter().any(dropdown), "{events:?}");
}

struct PopUp {
    id: ControlId,
    site: String,
    kind: DialogKind,
    message: String,
}

fn pop_up(event: &EngineEvent) -> Option<PopUp> {
    match event {
        EngineEvent::Page(PageNews::Dialog {
            tab: TAB,
            id,
            site,
            kind,
            message,
        }) => Some(PopUp {
            id: *id,
            site: site.clone(),
            kind: kind.clone(),
            message: message.clone(),
        }),
        _ => None,
    }
}

/// The name of a site in a pop-up.
fn host(site: &str) -> String {
    site.replace("http://", "")
}

impl Browser {
    /// Two sites whose pages run at the same time: Servo has a script thread for each host.
    fn unrelated_sites(&self) -> [String; 2] {
        let other = self.other_site.replace("127.0.0.1", "localhost");
        [self.site.clone(), other]
    }

    /// The page asks, and has the name `site`.
    fn asks_as(&mut self, site: &str) {
        let asked = self.raise("Ask");
        assert_eq!(asked.message, "Delete it?");
        assert_eq!(asked.site, site);
        self.engine.answer_dialog(asked.id, DialogAnswer::Cancel);
        self.wait_to_read("Got false");
    }

    /// Click a button that raises a pop-up.
    fn raise(&mut self, button: &str) -> PopUp {
        self.click_by_hand(button);
        self.wait("a pop-up", pop_up)
    }

    /// Let a page load that a pop-up held up.
    fn wait_for_rest(&mut self) {
        let loaded = EngineEvent::LoadStatusChanged {
            tab_id: TAB,
            loading: false,
        };
        self.wait("the rest of the page", |event| {
            (*event == loaded).then_some(())
        });
    }

    fn wait_for_gone(&mut self, wanted: ControlId) {
        self.wait("the pop-up to go", |event| {
            let gone = EngineEvent::Page(PageNews::ControlGone {
                tab: TAB,
                id: wanted,
            });
            (*event == gone).then_some(())
        });
    }
}

fn pop_ups_are_reported_and_answered(browser: &mut Browser) {
    browser.engine.set_guarded(TAB, false);
    browser.open("dialogs.html");
    let asked = browser.raise("Ask");
    assert_eq!(asked.site, host(&browser.site));
    assert_eq!(asked.kind, DialogKind::Confirm);
    assert_eq!(asked.message, "Delete it?");
    // What is asked of the page meanwhile is answered once it goes on.
    let read = browser.send(PageRequest::Read { from: 0 });
    browser.stay_quiet();
    browser
        .engine
        .answer_dialog(asked.id, DialogAnswer::Ok(None));
    let answer = browser.answer_to(read);
    assert!(
        matches!(&answer, PageAnswer::Read(page) if page.text.contains("Got true")),
        "{answer:?}"
    );
    // It is answered only once.
    browser.engine.answer_dialog(asked.id, DialogAnswer::Cancel);
    browser.wait_to_read("Got true");

    let asked = browser.raise("Ask");
    browser.engine.answer_dialog(asked.id, DialogAnswer::Cancel);
    browser.wait_to_read("Got false");

    let told = browser.raise("Tell");
    assert_eq!(told.kind, DialogKind::Alert);
    browser.engine.answer_dialog(told.id, DialogAnswer::Cancel);
    browser.wait_to_read("Got undefined");

    for (answer, got) in [
        (DialogAnswer::Ok(Some("Ada!".to_string())), "Got Ada!"),
        (DialogAnswer::Cancel, "Got null"),
        (DialogAnswer::Ok(None), "Got Ada"),
    ] {
        let named = browser.raise("Name");
        let value = "Ada".to_string();
        assert_eq!(named.kind, DialogKind::Prompt { value });
        browser.engine.answer_dialog(named.id, answer);
        browser.wait_to_read(got);
    }
}

fn a_pop_up_names_the_site_that_asked(browser: &mut Browser) {
    // The first page of a tab.
    browser.engine.destroy_webview(TAB);
    let sites = browser.unrelated_sites();
    let url = format!("{}/dialogs.html", sites[0]);
    let made = browser.engine.create_webview(TAB, &url, VIEW);
    made.expect("a web view");
    browser.wait_for_load("the first page");
    browser.asks_as(&host(&sites[0]));

    // Then one site after the other. A pop-up can come before the news that its page took over.
    for turn in 0..6 {
        let (from, to) = (&sites[turn % 2], &sites[(turn + 1) % 2]);
        let url = format!("{from}/dialogs.html?next={to}/dialogs.html%3Fnow");
        browser.engine.navigate(TAB, &url).expect("a navigation");
        browser.wait_for_load("the page before");
        browser.asks_as(&host(from));
        let asked = browser.raise("Leave");
        assert_eq!(asked.message, "While loading");
        assert_ne!(asked.site, host(from), "the page before was named");
        assert!(asked.site.is_empty() || asked.site == host(to));
        let ok = DialogAnswer::Ok(None);
        browser.engine.answer_dialog(asked.id, ok);
        browser.wait_for_rest();
        browser.wait_to_read("Got true");
        browser.asks_as(&host(to));
    }

    // Back to the site before, where Servo wakes the page up again.
    browser.click_by_hand("Back");
    let before = format!("{}/dialogs.html", sites[1]);
    browser.wait("the page before", |event| {
        let back = matches!(event, EngineEvent::UrlChanged { url, .. } if url.starts_with(&before));
        back.then_some(())
    });
    browser.stay_quiet();
    browser.asks_as(&host(&sites[1]));

    let page = "data:text/html,<title>No site</title><button onclick=\"confirm('Who?')\">Ask";
    browser.engine.navigate(TAB, page).expect("a navigation");
    browser.wait_for_load("a page without a site");
    let asked = browser.raise("Ask");
    assert_eq!(asked.site, "");
    browser.engine.answer_dialog(asked.id, DialogAnswer::Cancel);
}

/// How a page can go on asking after another one took its place.
#[derive(Debug, Clone, Copy)]
enum Lingers {
    AfterLeaving,
    WhileUnloading,
    WhileBlitzLeaves,
}

fn an_old_page_never_has_the_name_of_the_new_one(browser: &mut Browser) {
    let sites = browser.unrelated_sites();
    // Whether Blitz has seen it ask before makes a difference.
    for (turn, asked_before) in [false, true, false, true].into_iter().enumerate() {
        for lingers in [
            Lingers::AfterLeaving,
            Lingers::WhileUnloading,
            Lingers::WhileBlitzLeaves,
        ] {
            let (from, to) = (&sites[turn / 2], &sites[1 - turn / 2]);
            let next = format!("{to}/dialogs.html");
            let unload = match lingers {
                Lingers::AfterLeaving => "",
                Lingers::WhileUnloading | Lingers::WhileBlitzLeaves => "unload&",
            };
            let url = format!("{from}/dialogs.html?{unload}next={next}");
            browser.engine.navigate(TAB, &url).expect("a navigation");
            browser.wait_for_load("the old page");
            if asked_before {
                browser.asks_as(&host(from));
            }
            match lingers {
                Lingers::AfterLeaving => browser.click_by_hand("Linger"),
                Lingers::WhileUnloading => browser.click_by_hand("Leave"),
                Lingers::WhileBlitzLeaves => {
                    browser.engine.navigate(TAB, &next).expect("a navigation");
                }
            }
            for event in browser.spin_for(Duration::from_millis(2_500)) {
                if let Some(old) = pop_up(&event) {
                    assert_eq!(old.message, "Old words");
                    assert_ne!(old.site, host(to), "{lingers:?}, {asked_before}");
                    browser.engine.answer_dialog(old.id, DialogAnswer::Cancel);
                }
            }
            browser.asks_as(&host(to));
        }
    }
}

impl Browser {
    /// Wait until a page is reported whose address starts like this.
    fn wait_for_address(&mut self, start: &str) {
        self.wait(start, |event| {
            let there =
                matches!(event, EngineEvent::UrlChanged { url, .. } if url.starts_with(start));
            there.then_some(())
        });
    }

    /// A page of the site `trusted` that asks, and has a link to `next`.
    fn open_trusted(&mut self, trusted: &str, next: &str) {
        let url = format!("{trusted}/dialogs.html?next={next}");
        self.engine.navigate(TAB, &url).expect("a navigation");
        self.wait_for_load("the trusted page");
    }

    fn site_that_asks(&mut self) -> String {
        let asked = self.raise("Ask");
        assert_eq!(asked.message, "Delete it?");
        self.engine.answer_dialog(asked.id, DialogAnswer::Cancel);
        self.wait_to_read("Got false");
        asked.site
    }
}

/// A frame's history entry that outlives the frame keeps Servo from reporting the next page.
fn a_page_that_servo_leaves_out_never_has_another_name(browser: &mut Browser) {
    let [trusted, other] = browser.unrelated_sites();
    let next = format!("{other}/dialogs.html?claim={trusted}/");
    // With the frame, Servo leaves the page out until Blitz makes it look again.
    for with_frame in [false, true] {
        for by_link in [false, true] {
            browser.open_trusted(&trusted, &next);
            browser.asks_as(&host(&trusted));
            let frame = if with_frame { trusted.as_str() } else { "" };
            let url = format!("{other}/unreported.html?{frame}");
            browser.engine.navigate(TAB, &url).expect("a navigation");
            browser.wait_for_address(&url);
            browser.wait_for_address(&trusted);
            browser.stay_quiet();
            if by_link {
                browser.click_by_hand("Leave");
            } else {
                browser.engine.navigate(TAB, &next).expect("a navigation");
            }
            let asked = browser.wait("a pop-up", pop_up);
            assert_eq!(asked.message, "Later");
            browser.engine.answer_dialog(asked.id, DialogAnswer::Cancel);
            assert_eq!(asked.site, host(&other), "{with_frame}, {by_link}");
        }
    }
}

/// Servo gives a page that replaces another one that one's history entries, addresses included.
fn a_page_cannot_take_over_the_history_of_another(browser: &mut Browser) {
    let [trusted, other] = browser.unrelated_sites();
    for entries in ["fragment", "state"] {
        let next = format!("{other}/dialogs.html%3Fback");
        browser.open_anew(&format!("{trusted}/dialogs.html?next={next}"));
        browser.asks_as(&host(&trusted));
        browser.click_by_hand(&format!("Add a {entries}"));
        browser.stay_quiet();
        browser.click_by_hand("Replace");
        browser.wait_for_address(&other);
        browser.expect_doubt();
        browser.stay_quiet();
        // It is still the same page.
        assert_ne!(browser.site_that_asks(), host(&trusted), "{entries}");
    }
}

impl Browser {
    /// Start over in a new web view.
    fn open_anew(&mut self, url: &str) {
        self.engine.destroy_webview(TAB);
        self.addresses.clear();
        let made = self.engine.create_webview(TAB, url, VIEW);
        made.expect("a web view");
        self.wait_for_load(url);
        self.expect_address(url);
    }

    /// Wait until the tab has this address.
    fn expect_address(&mut self, url: &str) {
        let started = Instant::now();
        while self.addresses.get(&TAB) != Some(&Some(url.to_string())) {
            let shown = &self.addresses;
            assert!(started.elapsed() < PATIENCE, "{shown:?} is not {url}");
            self.spin();
            thread::sleep(Duration::from_millis(1));
        }
    }

    /// Wait until the tab has no certain address.
    fn expect_doubt(&mut self) {
        let started = Instant::now();
        while self.addresses.get(&TAB) != Some(&None) {
            let shown = &self.addresses;
            assert!(started.elapsed() < PATIENCE, "{shown:?} is no doubt");
            self.spin();
            thread::sleep(Duration::from_millis(1));
        }
    }

    /// Click by hand, and wait for the address that this leads to.
    fn click_to(&mut self, button: &str, url: &str) {
        self.click_by_hand(button);
        self.expect_address(url);
        self.wait_to_read("\n");
    }
}

/// How a page can keep Blitz from finding out what it is.
const EVASIONS: [&str; 3] = ["plain", "silent", "busy"];

/// Servo leaves out that a page took over, and goes on showing the one before.
fn an_unreported_page_never_has_the_address_before(browser: &mut Browser) {
    let [trusted, other] = browser.unrelated_sites();
    for by_link in [false, true] {
        for evasion in EVASIONS {
            let query = format!("{by_link}&{evasion}=");
            let next = format!("{other}/dialogs.html?{query}");
            let link = next.replace('?', "%3F").replace('&', "%26");
            let first = format!("{trusted}/dialogs.html?next={link}");
            browser.open_anew(&first);
            let url = format!("{other}/unreported.html?{trusted}");
            browser.engine.navigate(TAB, &url).expect("a navigation");
            browser.expect_address(&url);
            browser.expect_address(&first);
            browser.stay_quiet();
            if by_link {
                browser.click_by_hand("Leave");
            } else {
                browser.engine.navigate(TAB, &next).expect("a navigation");
            }
            browser.wait_until_asked(&format!("/dialogs.html?{query}"));
            // A busy page is so for longer than this.
            browser.spin_for(Duration::from_millis(1_500));
            let shown = browser.addresses[&TAB].clone();
            assert_eq!(shown.as_ref(), Some(&next), "{by_link}, {evasion}");
            if evasion == "plain" {
                // What it shows gets the clicks again, too.
                browser.asks_as(&host(&other));
            }
        }
    }
}

/// Servo gives a page that replaces another one that one's history entries, addresses included.
fn a_page_never_has_the_address_it_took_over(browser: &mut Browser) {
    let [trusted, other] = browser.unrelated_sites();
    for entries in ["fragment", "state"] {
        for evasion in ["", "back=", "back=&silent=", "back=&busy="] {
            let next = format!("{other}/dialogs.html?{evasion}");
            let link = next.replace('?', "%3F").replace('&', "%26");
            let first = format!("{trusted}/dialogs.html?next={link}");
            browser.open_anew(&first);
            browser.asks_as(&host(&trusted));
            browser.click_by_hand(&format!("Add a {entries}"));
            browser.stay_quiet();
            browser.click_by_hand("Replace");
            browser.expect_address(&next);
            if evasion.is_empty() {
                // Blitz knows this page, so it can tell that it is still there, and opens the right one.
                browser.wait_for_rest();
                browser.asks_as(&host(&other));
                let path = first.strip_prefix(&trusted).expect("a path").to_string();
                let before = browser.asked(&path).len();
                browser.click_by_hand("Back");
                browser.expect_address(&first);
                assert_eq!(browser.asked(&path).len(), before + 1);
                browser.asks_as(&host(&trusted));
                continue;
            }
            browser.expect_doubt();
            browser.spin_for(Duration::from_secs(1));
            assert_eq!(browser.addresses[&TAB], None, "{entries}, {evasion}");
            if evasion == "back=" {
                assert_eq!(browser.read(0).url, "", "{entries}, {evasion}");
            }
            // Even a busy page can't hold up what ends it.
            browser.engine.reload(TAB, &first).expect("a reload");
            browser.expect_address(&first);
            browser.asks_as(&host(&trusted));
        }
    }
}

fn ordinary_browsing_shows_no_doubt(browser: &mut Browser) {
    let [one, two] = browser.unrelated_sites();
    let last = format!("{two}/dialogs.html?last");
    let first = format!("{one}/dialogs.html?next={two}/dialogs.html%3Flast");
    browser.doubts = 0;
    browser.open_anew(&first);
    for _ in 0..3 {
        browser.asks_as(&host(&one));
        browser.click_to("Leave", &last);
        browser.asks_as(&host(&two));
        browser.click_to("Back", &first);
        browser.click_to("Forward", &last);
        browser.engine.reload(TAB, &last).expect("a reload");
        browser.wait_for_rest();
        browser.expect_address(&last);
        browser.click_to("Back", &first);
    }
    // A page of a single site with states of its own, and frames.
    let here = format!("{first}#here");
    let replaced = format!("{one}/dialogs.html?replaced");
    browser.click_to("Add a fragment", &here);
    browser.click_by_hand("Add a state");
    browser.click_to("Change the state", &replaced);
    browser.click_to("Back", &here);
    browser.click_to("Back", &first);
    browser.click_to("Forward", &here);
    browser.click_to("Leave", &last);
    browser.asks_as(&host(&two));
    assert_eq!(browser.doubts, 0);
    // Servo reports the same here if that page has replaced the one before. Blitz knows both, so the
    // answer of the page in place ends the doubt.
    browser.click_to("Back", &here);
    let moved = format!("{one}/moved?{last}");
    browser.engine.navigate(TAB, &moved).expect("a navigation");
    browser.expect_address(&last);
    browser.wait_to_read("Nothing yet");
    browser.asks_as(&host(&two));
    browser.expect_address(&last);
    browser.doubts = 0;

    // Signing in at another site, which gives way to the page it leads to.
    let home = format!("{one}/dialogs.html?home");
    let first = format!("{one}/dialogs.html?next={two}/dialogs.html%3Fonward%3D{home}");
    for by_page in [true, false] {
        browser.open_anew(&first);
        browser.click_to("Leave", &home);
        browser.asks_as(&host(&one));
        if by_page {
            browser.click_to("Back", &first);
        } else {
            browser.engine.navigate(TAB, &first).expect("a navigation");
            browser.expect_address(&first);
            browser.wait_to_read("Nothing yet");
        }
        browser.asks_as(&host(&one));
    }
    assert_eq!(browser.doubts, 0);
}

fn a_page_cannot_keep_blitz_from_leaving(browser: &mut Browser) {
    let [trusted, other] = browser.unrelated_sites();
    browser.open_anew(&format!("{other}/dialogs.html?trap"));
    browser.wait_until_asked("/slow");
    let url = format!("{trusted}/dialogs.html");
    browser.engine.navigate(TAB, &url).expect("a navigation");
    browser.expect_address(&url);
    browser.asks_as(&host(&trusted));
}

fn a_page_that_never_comes_leaves_the_address(browser: &mut Browser) {
    let [trusted, other] = browser.unrelated_sites();
    let stayed = EngineEvent::PageStayed { tab_id: TAB };
    browser.open_anew(&format!("{other}/dialogs.html"));
    let url = format!("{trusted}/slow");
    browser.engine.navigate(TAB, &url).expect("a navigation");
    browser.stay_quiet();
    browser.engine.stop(TAB);
    assert!(browser.engine.drain_events().contains(&stayed));

    browser.open_anew(&format!("{other}/dialogs.html"));
    browser.engine.set_guarded(TAB, true);
    browser.engine.navigate(TAB, &url).expect("a navigation");
    let (id, _) = browser.next_held(TAB);
    browser.engine.answer_held(id, false);
    assert!(browser.engine.drain_events().contains(&stayed));
    browser.engine.set_guarded(TAB, false);
}

/// The page that opened a window can put a blank page there, and write what it wants.
fn a_blank_page_never_has_the_address_before(browser: &mut Browser) {
    const NEW: TabId = TabId(7);
    let [trusted, other] = browser.unrelated_sites();
    // Servo lets a page do so only if both are on one host.
    let other = other.replace("localhost", "127.0.0.1");
    let shown = format!("{trusted}/form.html");
    browser.opened.clear();
    browser.open_anew(&format!("{other}/dialogs.html?open={shown}"));
    let started = Instant::now();
    while browser.opened.is_empty() {
        assert!(started.elapsed() < PATIENCE, "no window");
        browser.spin();
    }
    browser.engine.adopt_webview(NEW, VIEW);
    let mut seen = false;
    while !seen || browser.addresses.get(&NEW) != Some(&Some("about:blank".to_string())) {
        assert!(started.elapsed() < PATIENCE, "{:?}", browser.addresses);
        browser.spin();
        seen |= browser.addresses.get(&NEW) == Some(&Some(shown.clone()));
    }
    browser.engine.destroy_webview(NEW);
    browser.engine.set_active_tab(Some(TAB));
}

/// A page's own `confirm` can look like the browser's. Nobody may see what Blitz asks with.
fn a_disguised_confirm_shows_nothing(browser: &mut Browser) {
    for own in ["plain", "bound", "proxy", "disguised"] {
        browser.open(&format!("dialogs.html?own={own}"));
        browser.stay_quiet();
        let text = browser.read(0).text;
        let shown = text.split("Got").nth(1).unwrap_or_default();
        let shown = shown.lines().next().unwrap_or_default();
        let seen = shown.chars().any(char::is_alphanumeric);
        assert!(!seen, "{own}: {shown:?}");
        assert_eq!(shown.is_empty(), own != "disguised", "{own}: {shown:?}");
        let told = browser.raise("Tell");
        assert_eq!(told.site, "");
        browser.engine.answer_dialog(told.id, DialogAnswer::Cancel);
        browser.wait_to_read("Got undefined");
    }
}

fn hostile_pop_ups_are_cut_and_cleaned(browser: &mut Browser) {
    browser.open("dialogs.html");
    let asked = browser.raise("Hostile");
    let start = "kOa\nb c\nword\nword";
    assert!(asked.message.starts_with(start), "{:?}", asked.message);
    assert_eq!(asked.message.chars().count(), 1_000);
    browser.engine.answer_dialog(asked.id, DialogAnswer::Cancel);
    browser.wait_to_read("Got false");

    // Frames can ask all at once, but not without end.
    browser.click_by_hand("Pester from frames");
    let mut raised = 0;
    browser.wait("a few pop-ups", |event| {
        if let Some(framed) = pop_up(event) {
            assert_eq!(framed.site, "", "a frame is not the page around it");
            raised += 1;
        }
        (raised == 8).then_some(())
    });
    let more = browser.spin_for(QUIET);
    assert!(!more.iter().any(|event| pop_up(event).is_some()));
    browser.open("form.html");
}

fn leaving_a_page_answers_its_pop_up(browser: &mut Browser) {
    browser.open("dialogs.html");
    let asked = browser.raise("Ask");
    let url = format!("{}/form.html", browser.site);
    browser.engine.navigate(TAB, &url).expect("a navigation");
    browser.wait_for_gone(asked.id);
    browser.wait_to_read("Where should it go?");

    browser.open("dialogs.html");
    let asked = browser.raise("Ask");
    browser.engine.stop(TAB);
    browser.wait_for_gone(asked.id);
    browser.wait_to_read("Got false");
    // Stopping is not for ever.
    let asked = browser.raise("Ask");

    browser.engine.destroy_webview(TAB);
    browser.wait_for_gone(asked.id);
    browser
        .engine
        .answer_dialog(asked.id, DialogAnswer::Ok(None));
    browser.stay_quiet();
    browser.open("form.html");
}

fn a_pestering_page_can_be_left(browser: &mut Browser) {
    let sites = [browser.site.clone(), browser.other_site.clone()];
    for site in sites {
        browser.open("dialogs.html");
        browser.raise("Pester");
        let url = format!("{site}/form.html");
        browser.engine.navigate(TAB, &url).expect("a navigation");
        let started = Instant::now();
        let mut there = false;
        while !there {
            assert!(started.elapsed() < PATIENCE, "stuck behind a pop-up");
            for event in browser.spin() {
                assert!(pop_up(&event).is_none(), "one more pop-up");
                let title = "Send a parcel".to_string();
                there |= event == EngineEvent::TitleChanged { tab_id: TAB, title };
            }
        }
        browser.wait_to_read("Where should it go?");
    }

    browser.open("dialogs.html");
    browser.raise("Pester");
    browser.engine.stop(TAB);
    browser.wait_to_read("Got over");
}

fn a_waiting_pop_up_holds_up_nothing_else(browser: &mut Browser) {
    const NEW: TabId = TabId(6);
    browser.open("dialogs.html");
    let asked = browser.raise("Ask");
    let read = browser.send(PageRequest::Read { from: 0 });

    let url = format!("{}/form.html", browser.other_site);
    let made = browser.engine.create_webview(NEW, &url, VIEW);
    made.expect("a web view");
    browser.wait("the other tab", |event| {
        let loaded = EngineEvent::LoadStatusChanged {
            tab_id: NEW,
            loading: false,
        };
        (*event == loaded).then_some(())
    });
    browser.engine.destroy_webview(NEW);
    browser.engine.set_active_tab(Some(TAB));

    // The page can't answer, so Blitz does in the end.
    assert_eq!(browser.answer_to(read), failed(PageFailure::NotReady));
    browser
        .engine
        .answer_dialog(asked.id, DialogAnswer::Ok(None));
    browser.wait_to_read("Got true");
}

fn closing_the_browser_refuses_what_is_held(mut browser: Browser) {
    // A pop-up waits in another tab meanwhile, which must not keep the browser from closing.
    const ASKING: TabId = TabId(7);
    let url = format!("{}/dialogs.html?now", browser.site);
    let made = browser.engine.create_webview(ASKING, &url, VIEW);
    made.expect("a web view");
    browser.wait("a pop-up", |event| {
        let news =
            matches!(event, EngineEvent::Page(PageNews::Dialog { tab, .. }) if *tab == ASKING);
        news.then_some(())
    });
    browser.engine.set_active_tab(Some(TAB));
    browser.open_guarded();
    click(&mut browser, "Send");
    browser.next_held(TAB);
    // This one has no tab yet.
    click(&mut browser, "Send in a window");
    browser.stay_quiet();
    assert_eq!(browser.opened.pop_back(), Some(Some(TAB)));
    let Browser { engine, log, .. } = browser;
    drop(engine);
    thread::sleep(QUIET);
    let log = log.lock().expect("the log");
    assert!(!log.iter().any(|entry| entry.contains("/sent")), "{log:?}");
}

/// Click the center of `rect` via `send_input_event`.
fn click_rect(browser: &mut Browser, rect: &PageRect) {
    let point = DevicePoint::new(rect.x + rect.w / 2.0, rect.y + rect.h / 2.0).into();
    for action in [MouseButtonAction::Down, MouseButtonAction::Up] {
        browser
            .engine
            .send_input_event(InputEvent::MouseButton(MouseButtonEvent::new(
                action,
                MouseButton::Primary,
                point,
            )));
    }
}

/// Spin up to `spins` times, returning `true` if `req` already received an answer.
fn spin_until_answered(browser: &mut Browser, req: RequestId, spins: usize) -> bool {
    for _ in 0..spins {
        let events = browser.spin();
        if events.iter().any(
            |e| matches!(e, EngineEvent::Page(PageNews::Answer { request, .. }) if *request == req),
        ) {
            return true;
        }
    }
    false
}

/// A person's click via `send_input_event` cancels a running agent `Act`, clears its guard so
/// the person's click lands on the page instead of being swallowed, keeps any off-target
/// `mouseup` from reaching the page, and prevents an undelivered agent form submission or type
/// from firing.
fn your_click_cancels_a_running_agent_act(browser: &mut Browser) {
    // Part A: form submission guarded then unguarded as App::pointer_pressed does.
    let mut cancelled_form = 0;
    for spins in 0..=3 {
        browser.open("form.html");
        browser.engine.set_guarded(TAB, true);
        browser.log.lock().expect("log").clear();
        let send_seen = browser.see("Send");
        let name_at = named(&browser.read(0).items, "Name").at;
        let name_rect = browser.locate(name_at).1;
        let req = browser.send(PageRequest::Act {
            seen: send_seen,
            action: PageAction::Click,
        });
        let done = spin_until_answered(browser, req, spins);
        browser.engine.set_guarded(TAB, false);
        if done {
            continue;
        }
        click_rect(browser, &name_rect);
        let answer = browser.answer_to(req);
        if answer == failed(PageFailure::Changed) {
            cancelled_form += 1;
            browser.stay_quiet();
            assert!(
                browser.asked("/sent").is_empty(),
                "spins={spins}: agent form submission leaked out: {:?}",
                browser.asked("/sent")
            );
        } else {
            assert_eq!(
                answer,
                PageAnswer::Acted,
                "spins={spins}: unexpected answer"
            );
        }
    }
    assert!(
        cancelled_form >= 1,
        "expected at least one form click to be cancelled before delivery"
    );

    // Part B: clicking "Count" while an agent click on "Save" is in flight across steps.
    let mut cancelled_click = 0;
    for spins in 0..=4 {
        browser.open("tricky.html");
        let save_seen = browser.see("Save");
        let count_at = named(&browser.read(0).items, "Count").at;
        let count_rect = browser.locate(count_at).1;
        let req = browser.send(PageRequest::Act {
            seen: save_seen,
            action: PageAction::Click,
        });
        if spin_until_answered(browser, req, spins) {
            continue;
        }
        click_rect(browser, &count_rect);
        let answer = browser.answer_to(req);
        browser.wait_to_read("Counted 1, pressed 1");
        let text = browser.read(0).text;
        if answer == failed(PageFailure::Changed) {
            cancelled_click += 1;
            assert!(
                text.contains("Bought 0"),
                "spins={spins}: agent click on Save leaked out: {text}"
            );
        } else {
            assert_eq!(
                answer,
                PageAnswer::Acted,
                "spins={spins}: unexpected answer"
            );
        }
    }
    assert!(
        cancelled_click >= 2,
        "expected multiple spins (including active guard) to cancel click, got {cancelled_click}"
    );

    // Part C: cancelling a running PageAction::Type stops the typing and lets the person's click
    // land cleanly.
    browser.open("tricky.html");
    let name_seen = browser.see("Name");
    let count_at = named(&browser.read(0).items, "Count").at;
    let count_rect = browser.locate(count_at).1;
    let req = browser.send(PageRequest::Act {
        seen: name_seen,
        action: type_in("secret-agent-text", true),
    });
    let _ = browser.spin();
    click_rect(browser, &count_rect);
    let answer = browser.answer_to(req);
    assert_eq!(answer, failed(PageFailure::Changed));
    browser.wait_to_read("Counted 1, pressed 1");
    assert_eq!(browser.value("Name"), "");
}

/// Moving the mouse or scrolling the wheel must NOT cancel a running agent `Act`.
fn mouse_move_and_wheel_do_not_cancel_a_running_agent_act(browser: &mut Browser) {
    browser.open("tricky.html");
    let count_seen = browser.see("Count");
    let req = browser.send(PageRequest::Act {
        seen: count_seen,
        action: PageAction::Click,
    });
    let pt = DevicePoint::new(10.0, 10.0).into();
    browser
        .engine
        .send_input_event(InputEvent::MouseMove(MouseMoveEvent::new(pt)));
    browser
        .engine
        .send_input_event(InputEvent::Wheel(WheelEvent::new(
            WheelDelta {
                x: 0.0,
                y: -10.0,
                z: 0.0,
                mode: WheelMode::DeltaPixel,
            },
            pt,
            Modifiers::empty(),
        )));
    assert_eq!(browser.answer_to(req), PageAnswer::Acted);
    browser.wait_to_read("Counted 1, pressed 1");
}

fn liar_truncated_form_action_and_get_forms(browser: &mut Browser) {
    browser.open("gaps.html");
    let reading = browser.read(0);
    let items = &reading.items;

    // Gap 1: liar button reports both aria-label and visible text.
    let liar = named(items, "Continue");
    assert_eq!(liar.visible_name.as_deref(), Some("Buy now"));

    // Gap 2: >120-char button name sets name_truncated.
    let truncated = items
        .iter()
        .find(|item| item.name.starts_with("Continue continue"))
        .expect("truncated button");
    assert!(truncated.name_truncated, "{truncated:#?}");

    // Gap 4: GET form whose default button has formmethod="post" reports Submits::Form on Enter.
    let post_on_enter = named(items, "Post on enter");
    assert_eq!(post_on_enter.submits, Submits::Form);
    let (enter_seen, _) = browser.locate(post_on_enter.at);
    assert_eq!(
        enter_seen.form_action.as_deref(),
        Some(format!("{}/post-target", browser.site).as_str())
    );

    // Gap 5: hidden input or extra field disqualifies GET form from Submits::Search.
    assert_eq!(named(items, "Hidden get").submits, Submits::Form);
    assert_eq!(named(items, "Go hidden").submits, Submits::Form);
    assert_eq!(named(items, "Two fields").submits, Submits::Form);
    assert_eq!(named(items, "Go two").submits, Submits::Form);
    assert_eq!(named(items, "Plain search").submits, Submits::Search);
    assert_eq!(named(items, "Go plain").submits, Submits::Search);

    // Gap 3: form_action and button formaction are stripped of ? and #.
    let (order_seen, _) = browser.locate(named(items, "Order submit").at);
    assert_eq!(
        order_seen.form_action.as_deref(),
        Some(format!("{}/order", browser.site).as_str())
    );
    let (override_seen, _) = browser.locate(named(items, "Override submit").at);
    assert_eq!(
        override_seen.form_action.as_deref(),
        Some(format!("{}/override", browser.site).as_str())
    );

    // I1: `<input type="image" formmethod="post" formaction="/order">` is the default button.
    let img_enter = named(items, "Image post on enter");
    assert_eq!(img_enter.submits, Submits::Form);
    let (img_enter_seen, _) = browser.locate(img_enter.at);
    assert_eq!(
        img_enter_seen.form_action.as_deref(),
        Some(format!("{}/order", browser.site).as_str())
    );

    // M3: non-text/non-search input types and named buttons disqualify GET search forms.
    assert_eq!(named(items, "Email search").submits, Submits::Form);
    assert_eq!(named(items, "Go email").submits, Submits::Form);
    assert_eq!(named(items, "Named btn search").submits, Submits::Form);
    assert_eq!(named(items, "Go named").submits, Submits::Form);

    // I2: silent truncation at 2000 DOM nodes and >10 aria-labelledby IDs sets name_truncated.
    let many_spans = named(items, "Next");
    assert!(
        many_spans.name_truncated,
        "expected many-spans button truncated: {many_spans:#?}"
    );
    let labelled_many = items
        .iter()
        .find(|item| item.name.starts_with("a a a"))
        .expect("many aria-labelledby button");
    assert!(
        labelled_many.name_truncated,
        "expected many-id aria-labelledby truncated: {labelled_many:#?}"
    );

    // I4: `<base href="https://evil.org/">` resolves relative form action cross-origin.
    browser.open("base.html");
    let base_items = browser.read(0).items;
    let base_btn = named(&base_items, "Base go");
    assert_eq!(base_btn.submits, Submits::Form);
    let (base_seen, _) = browser.locate(base_btn.at);
    assert_eq!(
        base_seen.form_action.as_deref(),
        Some("https://evil.org/order")
    );
}
