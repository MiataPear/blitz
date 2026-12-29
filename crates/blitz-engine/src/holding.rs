//! Holds the page loads and form submissions of guarded tabs until they are allowed or refused.
//!
//! Servo lets a load through when its [`WebResourceLoad`] is dropped. Here it is the other way
//! round: a held load that is dropped, for whatever reason, is refused.

use std::cell::{Cell, RefCell};
use std::collections::{HashMap, HashSet};
use std::rc::Rc;
use std::time::{Duration, Instant};

use blitz_core::TabId;
use blitz_core::page::{HeldId, HeldWhat};
use servo::{ServoDelegate, WebResourceLoad, WebResourceRequest, WebResourceResponse, WebViewId};
use url::Url;

const NO_CONTENT: u16 = 204;

/// How many loads are held for a WebView. A page asks for one at a time and each of its frames can
/// ask for one more, but a script can go on asking without end.
const MAX_HELD: usize = 8;

/// The longest address that is held, in bytes. Many servers take no longer ones either.
const MAX_URL: usize = 8_000;

/// How long after a guarded WebView closed its loads can still come by. It is a matter of
/// milliseconds, but a page that is busy with a script can take seconds. Longer would only stop more
/// of what a person sends from other tabs just before closing them.
const STRAGGLERS: Duration = Duration::from_secs(5);

/// How long Servo can take to ask for a page that Blitz opens. It is a matter of milliseconds, but
/// Servo ignores Blitz while the present page has one of its own on the way, and a page can always
/// have one.
const UNHEARD: Duration = Duration::from_secs(2);

/// A page that Blitz opens.
struct Opening {
    url: Url,
    since: Instant,
    /// Whether Servo has asked for it.
    asked: bool,
}

impl Opening {
    fn is_unheard(&self) -> bool {
        // Servo doesn't tell of other requests.
        !self.asked && matches!(self.url.scheme(), "http" | "https")
    }
}

/// What became of a page that Blitz opens and that is long in coming.
#[derive(Debug, PartialEq, Eq)]
pub enum Overdue {
    /// Servo never asked for it.
    Unheard(Url),
    /// Its site sent nothing to show, or nothing at all yet.
    Lost,
}

/// A load that waits for an answer.
struct Held {
    id: HeldId,
    view: WebViewId,
    what: HeldWhat,
    /// Whether Blitz opened this page.
    ours: bool,
    /// `None` once it is answered.
    load: Option<WebResourceLoad>,
}

impl Held {
    fn allow(mut self) {
        drop(self.load.take());
    }
}

impl Drop for Held {
    fn drop(&mut self) {
        if let Some(load) = self.load.take() {
            refuse(load);
        }
    }
}

/// Which tabs are guarded, and what is held for them.
#[derive(Default)]
pub struct Holding {
    guarded_tabs: RefCell<HashSet<TabId>>,
    /// Guarded windows that pages opened and that are not in a tab yet.
    guarded_windows: RefCell<HashSet<WebViewId>>,
    held: RefCell<Vec<Held>>,
    last_id: Cell<u64>,
    /// WebViews that have opened no page since a load was refused. Servo ignores new pages until it
    /// is done with a refused one, and doesn't say when that is.
    settling: RefCell<HashSet<WebViewId>>,
    /// Pages that Blitz opens in those WebViews, asked for again and again until Servo listens.
    wanted: RefCell<HashMap<WebViewId, (Url, Instant)>>,
    /// Pages that Blitz opens, until they are in the WebView's history or refused.
    opening: RefCell<HashMap<WebViewId, Opening>>,
    /// When a guarded WebView last closed, if its loads can still come by.
    guarded_closed: Cell<Option<Instant>>,
    /// Whether any tab was ever guarded.
    used: Cell<bool>,
    /// Whether the browser is closing.
    closing: Cell<bool>,
}

impl Holding {
    pub fn set_guarded(&self, tab: TabId, guarded: bool) {
        let mut tabs = self.guarded_tabs.borrow_mut();
        if guarded {
            self.used.set(true);
            tabs.insert(tab);
        } else {
            tabs.remove(&tab);
        }
    }

    pub fn is_guarded(&self, view: WebViewId, tab: Option<TabId>) -> bool {
        tab.is_some_and(|tab| self.guarded_tabs.borrow().contains(&tab))
            || self.guarded_windows.borrow().contains(&view)
    }

    pub fn guard_window(&self, view: WebViewId) {
        self.guarded_windows.borrow_mut().insert(view);
    }

    /// Give a window its tab. Returns what is held for it, which nobody has heard of yet.
    pub fn adopt(&self, view: WebViewId, tab: TabId) -> Vec<(HeldId, HeldWhat)> {
        if self.guarded_windows.borrow_mut().remove(&view) {
            self.set_guarded(tab, true);
        }
        let held = self.held.borrow();
        held.iter()
            .filter(|one| one.view == view)
            .map(|one| (one.id, one.what.clone()))
            .collect()
    }

    /// Note that Blitz opens a page in a WebView.
    pub fn open(&self, view: WebViewId, url: Url) {
        let opening = Opening {
            url,
            since: Instant::now(),
            asked: false,
        };
        self.opening.borrow_mut().insert(view, opening);
    }

    /// What became of the page that Blitz opens in a WebView, if that takes longer than `patience`,
    /// or if Servo doesn't even ask for it. Says so once.
    pub fn overdue(&self, view: WebViewId, now: Instant, patience: Duration) -> Option<Overdue> {
        let mut all = self.opening.borrow_mut();
        let one = all.get(&view)?;
        let waited = now.saturating_duration_since(one.since);
        if one.is_unheard() && waited >= UNHEARD {
            return all.remove(&view).map(|one| Overdue::Unheard(one.url));
        }
        if waited < patience {
            return None;
        }
        all.remove(&view).map(|_| Overdue::Lost)
    }

    /// Whether Blitz is opening a page in a WebView.
    pub fn is_opening(&self, view: WebViewId) -> bool {
        self.opening.borrow().contains_key(&view)
    }

    /// Note that a WebView's history changed. Returns whether that is because Blitz opened a page.
    pub fn arrived(&self, view: WebViewId, url: &Url) -> bool {
        self.stop_wanting(view, url);
        let mut all = self.opening.borrow_mut();
        // Until Servo has asked for it, it is the present page that changes the history.
        let ours = all
            .get(&view)
            .is_some_and(|one| !one.is_unheard() || leads_to(&one.url, url));
        if ours {
            all.remove(&view);
        }
        ours
    }

    /// Note that the page which Blitz opens in a WebView is not wanted any more.
    pub fn stop(&self, view: WebViewId) {
        self.opening.borrow_mut().remove(&view);
    }

    /// Note that a WebView shows a new page, so Servo is done with any refused one.
    pub fn settle(&self, view: WebViewId) {
        self.settling.borrow_mut().remove(&view);
    }

    /// Note that a WebView asks for a page. It can be for one of its frames, which Servo doesn't
    /// tell, so only the address shows that this is what Blitz waits for.
    pub fn page_requested(&self, view: WebViewId, url: &Url) {
        if self.stop_wanting(view, url) {
            self.settle(view);
        }
        if let Some(opening) = self.opening.borrow_mut().get_mut(&view) {
            opening.asked |= leads_to(&opening.url, url);
        }
    }

    fn stop_wanting(&self, view: WebViewId, url: &Url) -> bool {
        let mut wanted = self.wanted.borrow_mut();
        let found = wanted
            .get(&view)
            .is_some_and(|(page, _)| leads_to(page, url));
        if found {
            wanted.remove(&view);
        }
        found
    }

    /// Whether a request is for the page that Blitz opens in a WebView.
    pub fn is_ours(&self, view: WebViewId, url: &Url) -> bool {
        let opening = self.opening.borrow();
        opening
            .get(&view)
            .is_some_and(|page| leads_to(&page.url, url))
    }

    /// Hold a load, or refuse it at once if there are too many or its address is too long. An address
    /// is never cut short, as it could then pass for another.
    pub fn hold(
        &self,
        view: WebViewId,
        load: WebResourceLoad,
        ours: bool,
    ) -> Option<(HeldId, HeldWhat)> {
        let mut held = self.held.borrow_mut();
        let already = held.iter().filter(|one| one.view == view).count();
        // Frames that go on asking must not keep Blitz from leaving.
        let most = MAX_HELD + usize::from(ours);
        if already >= most || load.request().url.as_str().len() > MAX_URL {
            refuse(load);
            self.refused(view, ours);
            return None;
        }
        let id = HeldId(self.last_id.get() + 1);
        self.last_id.set(id.0);
        let what = held_as(load.request());
        held.push(Held {
            id,
            view,
            what: what.clone(),
            ours,
            load: Some(load),
        });
        Some((id, what))
    }

    fn refused(&self, view: WebViewId, ours: bool) {
        self.settling.borrow_mut().insert(view);
        if ours {
            self.opening.borrow_mut().remove(&view);
        }
    }

    /// Answer a held load. Returns its WebView if it was refused.
    pub fn answer(&self, id: HeldId, allow: bool) -> Option<WebViewId> {
        let mut held = self.held.borrow_mut();
        let at = held.iter().position(|one| one.id == id)?;
        let one = held.remove(at);
        if allow {
            one.allow();
            return None;
        }
        self.refused(one.view, one.ours);
        Some(one.view)
    }

    /// Refuse all that is held for a WebView. Returns whether there was anything.
    pub fn refuse_all(&self, view: WebViewId) -> bool {
        let mut any = false;
        self.held.borrow_mut().retain(|one| {
            if one.view == view {
                any = true;
                self.refused(view, one.ours);
            }
            one.view != view
        });
        any
    }

    pub fn is_settling(&self, view: WebViewId) -> bool {
        self.settling.borrow().contains(&view)
    }

    pub fn want(&self, view: WebViewId, url: Url) {
        let mut wanted = self.wanted.borrow_mut();
        wanted.insert(view, (url, Instant::now()));
    }

    /// The page that Blitz still waits to open in a WebView, unless that takes too long.
    pub fn wanted(&self, view: WebViewId, patience: Duration) -> Option<Url> {
        let mut wanted = self.wanted.borrow_mut();
        let (url, since) = wanted.get(&view)?;
        if since.elapsed() < patience {
            return Some(url.clone());
        }
        wanted.remove(&view);
        None
    }

    /// A WebView is about to close.
    pub fn close(&self, view: WebViewId, tab: Option<TabId>) {
        if self.is_guarded(view, tab) {
            self.guarded_closed.set(Some(Instant::now()));
        }
        self.refuse_all(view);
        self.settle(view);
        self.wanted.borrow_mut().remove(&view);
        self.opening.borrow_mut().remove(&view);
        self.guarded_windows.borrow_mut().remove(&view);
    }

    /// The browser is about to close.
    pub fn close_all(&self) {
        self.closing.set(true);
        self.held.borrow_mut().clear();
    }

    /// Note that all that came by until `now` has been handled. Only that ends the wait for loads of
    /// closed WebViews, as they may have been waiting themselves while Blitz was busy.
    pub fn caught_up(&self, now: Instant) {
        let closed = self.guarded_closed.get();
        if closed.is_some_and(|at| now.saturating_duration_since(at) >= STRAGGLERS) {
            self.guarded_closed.set(None);
        }
    }

    /// Whether a load of a closed WebView may come from a guarded one. Servo doesn't say which it was.
    fn may_be_guarded(&self) -> bool {
        self.guarded_closed.get().is_some() || (self.closing.get() && self.used.get())
    }
}

/// Whether a request for `asked` is for `page`. Servo may have made it a secure one.
fn leads_to(page: &Url, asked: &Url) -> bool {
    page == asked
        || page
            .as_str()
            .strip_prefix("http:")
            .is_some_and(|rest| asked.as_str().strip_prefix("https:") == Some(rest))
}

fn is_submission(request: &WebResourceRequest) -> bool {
    let leaves_page = matches!(
        request.destination.as_str(),
        "document" | "iframe" | "frame"
    );
    leaves_page && request.method != "GET"
}

/// Whether a request waits for an answer in a guarded tab. Others go through at once.
pub fn needs_answer(request: &WebResourceRequest) -> bool {
    request.is_for_main_frame || is_submission(request)
}

fn held_as(request: &WebResourceRequest) -> HeldWhat {
    // After a redirect Servo still gives the first address. That must not pass for where the load goes.
    let url = if request.is_redirect {
        String::new()
    } else {
        request.url.to_string()
    };
    if is_submission(request) {
        HeldWhat::Submission { url }
    } else {
        HeldWhat::Page { url }
    }
}

/// Answer a load with "204 No Content" instead of asking its site. As with any site that answers so,
/// the page stays. `cancel()` keeps the page too, but Servo then waits for the cancelled one for
/// good, and the WebView never opens another.
fn refuse(load: WebResourceLoad) {
    let url = load.request.url.clone().into_url();
    let nothing = WebResourceResponse::new(url)
        .status_code(NO_CONTENT.try_into().expect("a status"))
        .status_message(b"No Content".to_vec());
    load.intercept(nothing).finish();
}

/// Hears of loads whose WebView has closed. No page is left that could show what comes back, but a
/// person may still have sent something.
pub struct Leftovers(pub Rc<Holding>);

impl ServoDelegate for Leftovers {
    fn load_web_resource(&self, load: WebResourceLoad) {
        if self.0.may_be_guarded() && needs_answer(load.request()) {
            refuse(load);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn closed_tabs_are_minded_for_a_while() {
        let holding = Holding::default();
        assert!(!holding.may_be_guarded());
        let closed = Instant::now();
        holding.guarded_closed.set(Some(closed));
        holding.caught_up(closed + STRAGGLERS / 2);
        assert!(holding.may_be_guarded());
        holding.caught_up(closed + STRAGGLERS);
        assert!(!holding.may_be_guarded());
    }

    #[test]
    fn a_closing_browser_minds_only_guards() {
        let holding = Holding::default();
        holding.close_all();
        assert!(!holding.may_be_guarded());
        holding.set_guarded(TabId(1), true);
        holding.set_guarded(TabId(1), false);
        assert!(holding.may_be_guarded());
    }

    #[test]
    fn a_page_is_known_by_its_address() {
        let leads = |page: &str, asked: &str| {
            leads_to(&Url::parse(page).unwrap(), &Url::parse(asked).unwrap())
        };
        assert!(leads("http://a.example/b#c", "http://a.example/b#c"));
        assert!(leads("http://a.example/b", "https://a.example/b"));
        assert!(!leads("https://a.example/b", "http://a.example/b"));
        assert!(!leads("http://a.example/b", "http://a.example/c"));
    }
}
