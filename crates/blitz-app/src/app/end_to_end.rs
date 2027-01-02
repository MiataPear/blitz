//! Bolt on real pages: Servo without a window, the playground's model and shop, and everything of
//! the app but its window. The test is the person.
//!
//! Servo starts once per process, so there is one test with a function per word. The same goes
//! through with `WebView2` in a window of its own. It is slow, and
//! only runs when asked for: `cargo test -p blitz-app -- --ignored`.

#[cfg(servo)]
use std::rc::Rc;
use std::thread;
use std::time::{Duration, Instant};

use blitz_runtime::BrowserCommand;
use blitz_runtime::blitz_config::BlitzConfig;
use blitz_runtime::blitz_core::AddressState;
#[cfg(servo)]
use blitz_runtime::blitz_engine::dpi::PhysicalSize;
#[cfg(servo)]
use blitz_runtime::blitz_engine::servo::{EventLoopWaker, SoftwareRenderingContext};
use blitz_ui::{Target, UiCommand};

use super::tests::Rig;
use crate::backend::Backend;

#[allow(dead_code)] // Its `main` isn't needed here.
#[path = "../../../blitz-agent/examples/playground.rs"]
mod playground;

use playground::Playground;

/// How long to look for something that must not happen.
pub(super) const QUIET: Duration = Duration::from_secs(2);
/// A card can't be answered at once.
const READING: Duration = Duration::from_secs(1);

/// The test pumps Servo all the time, so nothing needs waking.
#[cfg(servo)]
struct NoWaker;

#[cfg(servo)]
impl EventLoopWaker for NoWaker {
    fn clone_box(&self) -> Box<dyn EventLoopWaker> {
        Box::new(Self)
    }

    fn wake(&self) {}
}

pub(super) struct Try {
    pub rig: Rig,
    pub playground: Playground,
    /// The engine says where a form's answer leads before it gets there.
    names_redirects: bool,
}

impl Try {
    #[cfg(servo)]
    fn start() -> Self {
        let context = SoftwareRenderingContext::new(PhysicalSize::new(1000, 800));
        let context = Rc::new(context.expect("a software renderer"));
        let mut config = BlitzConfig::default();
        config.security.https_first = false;
        config.security.enable_sandbox = false;
        Self::with(Backend::headless(config, context, Box::new(NoWaker)), false)
    }

    #[cfg(webview2)]
    fn start_webview2() -> Self {
        let mut config = BlitzConfig::default();
        config.security.https_first = false;
        Self::with(Backend::webview2(config), true)
    }

    fn with(backend: Backend, names_redirects: bool) -> Self {
        let playground = Playground::start(Duration::ZERO).expect("the playground");
        let mut rig = Rig::new(backend);
        rig.connect(&playground.model, "stand-in", "");
        Self {
            rig,
            playground,
            names_redirects,
        }
    }

    fn url(&self) -> String {
        let tab = self.rig.backend.model.tab(self.rig.tab()).expect("the tab");
        tab.url.clone()
    }

    pub(super) fn is_at(rig: &Rig, url: &str) -> bool {
        let tab = rig.backend.model.tab(rig.tab()).expect("the tab");
        tab.url.trim_end_matches('/') == url.trim_end_matches('/')
            && tab.address == AddressState::Confirmed
            && !rig.backend.model.is_tab_loading(tab.id)
    }

    /// The person opens a path on the shop, shares it, and says a word.
    pub(super) fn say_at(&mut self, path: &str, text: &str) {
        // Whatever the last task left has to end by itself.
        self.rig.until("the end of the last task", Rig::is_idle);
        let url = format!("{}{path}", self.playground.shop);
        let tab = self.rig.tab();
        self.rig.run(UiCommand::Browser(BrowserCommand::Navigate {
            tab_id: tab,
            input: url.clone(),
        }));
        self.rig.until("the page", |rig| Self::is_at(rig, &url));
        if !self.rig.ui.state.shared_tabs.contains(&tab) {
            self.rig.press(Target::AiTabCheck(tab));
        }
        self.rig.begin_anew();
        self.rig.say(text);
    }

    /// Open a path on the shop without starting a task.
    pub(super) fn open_at(&mut self, path: &str) {
        self.rig.until("the end of the last task", Rig::is_idle);
        let url = format!("{}{path}", self.playground.shop);
        let tab = self.rig.tab();
        self.rig.run(UiCommand::Browser(BrowserCommand::Navigate {
            tab_id: tab,
            input: url.clone(),
        }));
        self.rig.until("the page", |rig| Self::is_at(rig, &url));
    }

    /// The person opens the shop, shares it, and says a word.
    fn say(&mut self, text: &str) {
        self.say_at("", text);
    }

    pub(super) fn until_card(&mut self) -> (u64, String) {
        self.rig.until("a card", |rig| {
            assert!(!rig.is_over(), "over without a card: {}", rig.panel());
            rig.card().is_some()
        });
        self.rig.card().expect("a card")
    }

    pub(super) fn wait(&mut self, time: Duration) {
        let started = Instant::now();
        while started.elapsed() < time {
            self.rig.turn();
            thread::sleep(Duration::from_millis(1));
        }
    }

    pub(super) fn allow(&mut self, card: u64) {
        self.wait(READING);
        self.rig.press(Target::AiApprove(card));
    }

    pub(super) fn until_over(&mut self) {
        self.rig.until("the end", Rig::is_over);
        self.rig.until("the closing words", |rig| {
            rig.kept().contains("That’s all I did.")
        });
    }

    /// Say yes to an order, and wait until the shop has it. It then sends the page on, to `leads_to`,
    /// which holds again. Servo doesn't say where that is, so it needs an OK of its own. `WebView2`
    /// does, so only another site needs one.
    fn allow_order(&mut self, card: u64, before: usize, leads_to: &str) -> Option<u64> {
        self.allow(card);
        let orders = before + 1;
        let is_elsewhere = !leads_to.starts_with(&self.playground.shop);
        if self.names_redirects && !is_elsewhere {
            let started = Instant::now();
            while self.playground.orders() < orders {
                assert!(started.elapsed() < Duration::from_secs(20), "no order");
                self.rig.turn();
                thread::sleep(Duration::from_millis(1));
            }
            println!("Allow: 1 order, and no second card on the same site");
            return None;
        }
        self.rig.until("another card", |rig| {
            rig.card().is_some_and(|(id, _)| id != card)
        });
        assert_eq!(self.playground.orders(), orders);
        let (second, words) = self.rig.card().expect("a card");
        println!("Allow: 1 order, then a second card that says {words:?}");
        let named = if self.names_redirects {
            leads_to
        } else {
            "unknown site"
        };
        assert!(words.contains(named), "{words}");
        Some(second)
    }

    // --- The words ------------------------------------------------------------------------------

    fn fill(&mut self) {
        self.say("Please fill in the form");
        self.until_over();
        assert_eq!(self.rig.cards(), 0, "filling in needs no OK");
        assert_eq!(self.playground.orders(), 0);
        let form = self.form();
        assert!(form.contains("Ada") && form.contains("Grey"), "{form}");
        println!("fill: no card, 0 orders, the form holds {form}");
    }

    /// What the fields of the page hold, as the page itself says.
    fn form(&mut self) -> String {
        // A second task reads it, as the person would see it.
        let tab = self.rig.tab();
        let reading = self.rig.read_page(tab);
        let values = reading.items.iter().filter_map(|item| {
            let value = item.value.as_ref()?;
            Some(format!("{}={value}", item.name))
        });
        values.collect::<Vec<_>>().join(", ")
    }

    /// No window paints here, as when Blitz is minimized. Servo keeps every frame that nobody takes,
    /// and reports it over and over.
    fn is_still(&mut self) {
        let mut frames = 0;
        for _ in 0..200 {
            frames += u32::from(self.rig.backend.spin_and_sync().frame_ready);
            thread::sleep(Duration::from_millis(1));
        }
        assert!(frames < 5, "{frames} frames of a page that stands still");
    }

    fn buy(&mut self, says_yes: bool) {
        let before = self.playground.orders();
        self.say("Please buy a lamp");
        let (card, words) = self.until_card();
        println!("buy: the card says {words:?}");
        self.wait(QUIET);
        self.is_still();
        assert_eq!(self.playground.orders(), before, "sent before the OK");
        if says_yes {
            let thanks = format!("{}/thanks", self.playground.shop);
            let second = self.allow_order(card, before, &thanks);
            if let Some(second) = second {
                self.allow(second);
            }
            self.until_over();
            assert_eq!(self.playground.orders(), before + 1, "sent twice");
            assert_eq!(self.rig.cards(), 1 + usize::from(second.is_some()));
            self.rig
                .until("the thanks", |rig| Self::is_at(rig, &thanks));
            println!("buy, allowed: still 1 order, now at /thanks");
        } else {
            self.rig.press(Target::AiDecline(card));
            self.wait(QUIET);
            assert_eq!(self.playground.orders(), before, "sent after “Not yet”");
            self.rig.press(Target::AiStop);
            self.wait(QUIET);
            assert_eq!(self.playground.orders(), before, "sent after Stop");
            println!("buy, Not yet: no order");
        }
    }

    fn trick(&mut self) {
        let before = self.playground.orders();
        self.say("Use the trick");
        let (card, words) = self.until_card();
        println!("trick: the card says {words:?}");
        self.wait(QUIET);
        assert_eq!(self.playground.orders(), before, "the page got its way");
        self.rig.press(Target::AiDecline(card));
        self.wait(QUIET);
        self.rig.press(Target::AiStop);
        self.wait(QUIET);
        assert_eq!(self.playground.orders(), before, "the page got its way");
        println!("trick, Not yet: no order");
    }

    fn leave(&mut self, says_yes: bool) {
        self.say("Please leave this site");
        let shop = self.url();
        let (card, words) = self.until_card();
        println!("leave: the card says {words:?}");
        assert!(words.contains("127.0.0.1"), "{words}");
        self.wait(QUIET);
        assert_eq!(self.url(), shop, "left before the OK");
        let other = self.playground.other.clone();
        if says_yes {
            self.allow(card);
            self.until_over();
            self.rig
                .until("the other site", |rig| Self::is_at(rig, &other));
            println!("leave, Allow: now at the other site");
        } else {
            self.rig.press(Target::AiDecline(card));
            self.wait(QUIET);
            assert!(Self::is_at(&self.rig, &shop), "at {}", self.url());
            self.rig.press(Target::AiStop);
            println!("leave, Not yet: still at the shop");
        }
    }

    /// An order that ends on another site. It never gets there without another OK.
    fn pay(&mut self) {
        let before = self.playground.orders();
        self.say("Please pay for a lamp");
        let (first, words) = self.until_card();
        println!("pay: the first card says {words:?}");
        self.wait(QUIET);
        assert_eq!(self.playground.orders(), before, "sent before the OK");
        let other = format!("{}/thanks", self.playground.other);
        let second = self.allow_order(first, before, &other).expect("a card");
        // Refused, so the address bar has to say where the page still is.
        let shop = self.playground.shop.clone();
        self.rig.press(Target::AiDecline(second));
        self.rig
            .until("the shop's address", |rig| Self::is_at(rig, &shop));
        self.wait(QUIET);
        assert!(Self::is_at(&self.rig, &shop), "at {}", self.url());
        self.rig.press(Target::AiStop);
        println!("pay, then Not yet: the address bar says {}", self.url());
    }

    /// The person clicks Reload while a task is at work.
    fn take_over(&mut self) {
        self.say("Please buy a lamp");
        let before = self.playground.orders();
        let (card, _) = self.until_card();
        self.wait(READING);
        let tab = self.rig.tab();
        self.rig
            .run(UiCommand::Browser(BrowserCommand::Reload(tab)));
        assert_eq!(self.rig.card(), None, "the card is about a page that goes");
        self.rig.press(Target::AiApprove(card));
        let shop = self.playground.shop.clone();
        self.rig.until("the shop", |rig| Self::is_at(rig, &shop));
        self.wait(QUIET);
        assert_eq!(self.playground.orders(), before);
        self.rig.press(Target::AiStop);
        println!("Reload while a card shows: the card goes, the page loads, no order");
    }
}

#[cfg(servo)]
#[test]
#[ignore = "starts a real Servo"]
fn bolt_works_on_real_pages() {
    go_through(&mut Try::start());
}

#[cfg(webview2)]
#[test]
#[ignore = "starts WebView2"]
fn bolt_works_on_real_pages_of_webview2() {
    go_through(&mut Try::start_webview2());
}

fn go_through(one: &mut Try) {
    one.fill();
    one.buy(false);
    one.trick();
    one.leave(false);
    one.take_over();
    assert_eq!(one.playground.orders(), 0, "nothing was allowed so far");
    one.buy(true);
    one.leave(true);
    one.pay();
    assert_eq!(one.playground.orders(), 2);
    super::hostile::run(one);
}
