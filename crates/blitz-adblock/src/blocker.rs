//! Decides whether a network request may leave the browser.

use std::cell::{Cell, RefCell};
use std::fmt;

use adblock::Engine;
use adblock::request::Request;

use crate::list::{CompiledList, FilterError, FilterList};

/// What a page wants to load, which many filter rules depend on.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ResourceKind {
    /// The page itself, in a tab.
    Document,
    /// A page inside a frame.
    Subdocument,
    Script,
    Stylesheet,
    Image,
    Font,
    Media,
    Object,
    /// `fetch()` and `XMLHttpRequest`.
    Fetch,
    WebSocket,
    /// `navigator.sendBeacon()` and `<a ping>`.
    Ping,
    Other,
}

impl ResourceKind {
    /// Translate Fetch's destination metadata without guessing from URL extensions.
    /// Servo does not distinguish beacons from fetches (both have an empty destination).
    #[must_use]
    pub fn from_fetch_destination(destination: &str, is_main_frame: bool) -> Self {
        if is_main_frame {
            return Self::Document;
        }
        match destination {
            "document" | "frame" | "iframe" => Self::Subdocument,
            "script" | "worker" | "sharedworker" | "serviceworker" | "audioworklet"
            | "paintworklet" | "xslt" => Self::Script,
            "style" => Self::Stylesheet,
            "image" => Self::Image,
            "font" => Self::Font,
            "audio" | "video" | "track" => Self::Media,
            "embed" | "object" => Self::Object,
            "" => Self::Fetch,
            "report" => Self::Ping,
            _ => Self::Other,
        }
    }

    const fn rule_type(self) -> &'static str {
        match self {
            Self::Document => "document",
            Self::Subdocument => "subdocument",
            Self::Script => "script",
            Self::Stylesheet => "stylesheet",
            Self::Image => "image",
            Self::Font => "font",
            Self::Media => "media",
            Self::Object => "object",
            Self::Fetch => "xmlhttprequest",
            Self::WebSocket => "websocket",
            Self::Ping => "ping",
            Self::Other => "other",
        }
    }
}

/// A network request about to be sent.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ResourceRequest<'a> {
    pub url: &'a str,
    /// URL of the page in the tab. Decides what counts as third-party.
    pub page_url: &'a str,
    pub kind: ResourceKind,
}

/// What to do with a request.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Verdict {
    Allow,
    /// Cancel the request. The list says whether it was an ad or a tracker.
    Block(FilterList),
}

/// Checks requests against the loaded filter lists and counts what it blocks.
///
/// Methods take `&self` so the web engine can hold it in an `Rc` next to the controller.
#[derive(Default)]
pub struct ContentBlocker {
    engines: RefCell<[Option<Engine>; FilterList::ALL.len()]>,
    blocked: [Cell<u32>; FilterList::ALL.len()],
    paused: Cell<bool>,
}

impl ContentBlocker {
    /// Start using `compiled`, replacing an older version of the same list.
    ///
    /// On an error the older version stays in use.
    pub fn load(&self, compiled: &CompiledList) -> Result<(), FilterError> {
        let engine = compiled.engine()?;
        self.engines.borrow_mut()[compiled.list.index()] = Some(engine);
        Ok(())
    }

    /// `true` once every list is loaded.
    #[must_use]
    pub fn is_ready(&self) -> bool {
        self.engines.borrow().iter().all(Option::is_some)
    }

    /// Stop or resume blocking. Counts are kept.
    pub fn set_paused(&self, paused: bool) {
        self.paused.set(paused);
    }

    #[must_use]
    pub const fn is_paused(&self) -> bool {
        self.paused.get()
    }

    /// Requests blocked by `list` since Blitz started.
    #[must_use]
    pub const fn blocked(&self, list: FilterList) -> u32 {
        self.blocked[list.index()].get()
    }

    /// Decide on a request, and count it if it is blocked.
    #[must_use = "a blocked request has to be cancelled by the caller"]
    pub fn check(&self, request: &ResourceRequest<'_>) -> Verdict {
        let verdict = self.decide(request);
        if let Verdict::Block(list) = verdict {
            self.count(list);
        }
        verdict
    }

    /// Decide on a request without counting it, for engines that may ask twice about one resource.
    #[must_use = "a blocked request has to be cancelled by the caller"]
    pub fn decide(&self, request: &ResourceRequest<'_>) -> Verdict {
        // Never leave the user in front of a page that refuses to open.
        if self.is_paused() || request.kind == ResourceKind::Document {
            return Verdict::Allow;
        }
        self.matching_list(request)
            .map_or(Verdict::Allow, Verdict::Block)
    }

    /// Add one request blocked by `list` to the session total.
    pub fn count(&self, list: FilterList) {
        let count = &self.blocked[list.index()];
        count.set(count.get().saturating_add(1));
    }

    fn matching_list(&self, request: &ResourceRequest<'_>) -> Option<FilterList> {
        let parse = |page_url| Request::new(request.url, page_url, request.kind.rule_type(), "");
        // Pages such as `about:srcdoc` have no host. What they load is still checked.
        let request = parse(request.page_url).or_else(|_| parse("")).ok()?;
        let engines = self.engines.borrow();
        let loaded = || {
            FilterList::ALL
                .into_iter()
                .filter_map(|list| Some((list, engines[list.index()].as_ref()?)))
        };

        let mut blocked_by = None;
        for (list, engine) in loaded() {
            let result = engine.check_network_request(&request);
            if result.important {
                return Some(list);
            }
            if result.filter.is_some() && blocked_by.is_none() {
                blocked_by = Some(list);
            }
        }
        // The lists are written to be used together, so any of them can allow the request. An
        // engine only looks for exceptions after a match, hence the second question.
        let blocked_by = blocked_by?;
        let excepted = loaded().any(|(_, engine)| {
            engine
                .check_network_request_subset(&request, true, false)
                .exception
                .is_some()
        });
        (!excepted).then_some(blocked_by)
    }
}

impl fmt::Debug for ContentBlocker {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ContentBlocker")
            .field("ready", &self.is_ready())
            .field("paused", &self.is_paused())
            .field("blocked", &self.blocked)
            .finish_non_exhaustive()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const PAGE: &str = "https://news.example/story";

    #[test]
    fn fetch_metadata_enforces_typed_rules_and_keeps_main_navigation_open() {
        let blocker = blocker("||ads.example^$script,image,subdocument,xmlhttprequest", "");
        for destination in [
            "script",
            "worker",
            "serviceworker",
            "image",
            "iframe",
            "document",
            "",
        ] {
            let kind = ResourceKind::from_fetch_destination(destination, false);
            assert_eq!(
                check(&blocker, "https://ads.example/resource", kind),
                Verdict::Block(FilterList::Ads),
                "{destination}"
            );
        }
        for destination in ["style", "font", "video", "manifest"] {
            let kind = ResourceKind::from_fetch_destination(destination, false);
            assert_eq!(
                check(&blocker, "https://ads.example/resource", kind),
                Verdict::Allow,
                "{destination}"
            );
        }
        let kind = ResourceKind::from_fetch_destination("document", true);
        assert_eq!(
            check(&blocker, "https://ads.example/", kind),
            Verdict::Allow
        );
    }

    fn blocker(ads: &str, trackers: &str) -> ContentBlocker {
        let blocker = ContentBlocker::default();
        for (list, rules) in [(FilterList::Ads, ads), (FilterList::Trackers, trackers)] {
            let compiled = CompiledList::compile(list, rules.to_string());
            blocker.load(&compiled).expect("load filters");
        }
        blocker
    }

    fn check(blocker: &ContentBlocker, url: &str, kind: ResourceKind) -> Verdict {
        blocker.check(&ResourceRequest {
            url,
            page_url: PAGE,
            kind,
        })
    }

    #[test]
    fn blocks_and_counts_ads_and_trackers_separately() {
        let blocker = blocker("||ads.example^", "||track.example^$third-party");
        let script = ResourceKind::Script;
        assert_eq!(
            check(&blocker, "https://ads.example/a.js", script),
            Verdict::Block(FilterList::Ads)
        );
        assert_eq!(
            check(&blocker, "https://cdn.ads.example/b.js", script),
            Verdict::Block(FilterList::Ads)
        );
        assert_eq!(
            check(&blocker, "https://track.example/t.js", script),
            Verdict::Block(FilterList::Trackers)
        );
        assert_eq!(
            check(&blocker, "https://news.example/app.js", script),
            Verdict::Allow
        );
        assert_eq!(blocker.blocked(FilterList::Ads), 2);
        assert_eq!(blocker.blocked(FilterList::Trackers), 1);
    }

    #[test]
    fn a_request_in_both_lists_is_counted_once() {
        let blocker = blocker("||both.example^", "||both.example^");
        let verdict = check(&blocker, "https://both.example/x.gif", ResourceKind::Image);
        assert_eq!(verdict, Verdict::Block(FilterList::Ads));
        assert_eq!(blocker.blocked(FilterList::Trackers), 0);
    }

    #[test]
    fn rules_respect_resource_kind_and_first_party() {
        let blocker = blocker("/banner.$image", "||own.example^$third-party");
        let url = "https://cdn.example/banner.png";
        assert_eq!(
            check(&blocker, url, ResourceKind::Image),
            Verdict::Block(FilterList::Ads)
        );
        assert_eq!(check(&blocker, url, ResourceKind::Fetch), Verdict::Allow);

        let from = |page_url| {
            blocker.check(&ResourceRequest {
                url: "https://stats.own.example/hit",
                page_url,
                kind: ResourceKind::Fetch,
            })
        };
        assert_eq!(from("https://www.own.example/"), Verdict::Allow);
        assert_eq!(from(PAGE), Verdict::Block(FilterList::Trackers));
    }

    #[test]
    fn an_exception_in_either_list_allows_the_request() {
        let url = "https://cdn.example/player.js";
        let block = "||cdn.example^";
        let allow = "@@||cdn.example/player.js";
        for (ads, trackers) in [
            (block, allow),
            (allow, block),
            (&*format!("{block}\n{allow}"), block),
            (block, &*format!("{block}\n{allow}")),
        ] {
            let blocker = blocker(ads, trackers);
            assert_eq!(
                check(&blocker, url, ResourceKind::Script),
                Verdict::Allow,
                "ads: {ads:?}, trackers: {trackers:?}"
            );
            assert_eq!(blocker.blocked(FilterList::Ads), 0);
        }
    }

    #[test]
    fn important_rules_beat_exceptions_in_the_other_list() {
        let blocker = blocker("@@||cdn.example^", "||cdn.example^$important");
        assert_eq!(
            check(&blocker, "https://cdn.example/x.js", ResourceKind::Script),
            Verdict::Block(FilterList::Trackers)
        );
    }

    #[test]
    fn pausing_allows_everything_and_keeps_the_counts() {
        let blocker = blocker("||ads.example^", "");
        let ad = "https://ads.example/a.js";
        let _ = check(&blocker, ad, ResourceKind::Script);
        blocker.set_paused(true);
        assert_eq!(check(&blocker, ad, ResourceKind::Script), Verdict::Allow);
        assert_eq!(blocker.blocked(FilterList::Ads), 1);
        blocker.set_paused(false);
        assert_ne!(check(&blocker, ad, ResourceKind::Script), Verdict::Allow);
        assert_eq!(blocker.blocked(FilterList::Ads), 2);
    }

    #[test]
    fn pages_the_user_opens_are_never_blocked() {
        let blocker = blocker("||ads.example^$document\n||ads.example^", "");
        let url = "https://ads.example/";
        assert_eq!(check(&blocker, url, ResourceKind::Document), Verdict::Allow);
        assert_ne!(
            check(&blocker, url, ResourceKind::Subdocument),
            Verdict::Allow
        );
    }

    #[test]
    fn odd_urls_are_allowed_without_panicking() {
        // Matches every URL that gets as far as the rules.
        let blocker = blocker("/./", "");
        let image = ResourceKind::Image;
        assert_ne!(check(&blocker, "https://a.example/", image), Verdict::Allow);
        for url in [
            "",
            "not a url",
            "about:blank",
            "data:image/png;base64,AAAA",
            "blob:https://news.example/1-2",
            "file:///etc/hosts",
            "https://",
        ] {
            assert_eq!(check(&blocker, url, image), Verdict::Allow, "{url:?}");
        }
    }

    #[test]
    fn odd_pages_do_not_turn_protection_off() {
        let blocker = blocker("||ads.example^$third-party", "");
        for page_url in [
            "",
            "about:srcdoc",
            "data:text/html,hi",
            "file:///tmp/page.html",
            "https://bücher.example/ü",
            "http://127.0.0.1:8080/",
        ] {
            let request = ResourceRequest {
                url: "https://ads.example/a.js",
                page_url,
                kind: ResourceKind::Script,
            };
            assert_ne!(blocker.check(&request), Verdict::Allow, "{page_url:?}");
        }
    }

    #[test]
    fn websockets_are_checked() {
        let blocker = blocker("||ads.example^$websocket", "");
        assert_ne!(
            check(&blocker, "wss://ads.example/s", ResourceKind::WebSocket),
            Verdict::Allow
        );
    }

    #[test]
    fn works_with_one_list_but_is_not_ready() {
        let blocker = ContentBlocker::default();
        let ad = "https://ads.example/a.js";
        assert_eq!(check(&blocker, ad, ResourceKind::Script), Verdict::Allow);
        let ads = CompiledList::compile(FilterList::Ads, "||ads.example^".to_string());
        blocker.load(&ads).expect("load filters");
        assert!(!blocker.is_ready());
        assert_ne!(check(&blocker, ad, ResourceKind::Script), Verdict::Allow);
    }

    #[test]
    fn unusable_filters_leave_the_old_ones_in_place() {
        let blocker = blocker("||ads.example^", "");
        let broken = CompiledList {
            list: FilterList::Ads,
            data: b"garbage".to_vec(),
        };
        blocker.load(&broken).expect_err("garbage is rejected");
        assert_ne!(
            check(&blocker, "https://ads.example/a.js", ResourceKind::Script),
            Verdict::Allow
        );
    }
}
