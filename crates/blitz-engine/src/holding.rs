//! Holds the page loads and form submissions of guarded tabs until they are allowed or refused.
//!
//! Servo lets a load through when its [`WebResourceLoad`] is dropped. Here it is the other way
//! round: a held load that is dropped, for whatever reason, is refused.

use std::cell::{Cell, RefCell};
use std::collections::{HashMap, HashSet};
use std::time::{Duration, Instant};

use blitz_core::TabId;
use blitz_core::page::{HeldId, HeldWhat};
use servo::{ServoDelegate, WebResourceLoad, WebResourceRequest, WebResourceResponse, WebViewId};
use url::Url;

const NO_CONTENT: u16 = 204;

/// A load that waits for an answer.
struct Held {
    id: HeldId,
    view: WebViewId,
    what: HeldWhat,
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
    /// WebViews that have asked for no page since one was refused. Servo ignores new pages until it
    /// is done with a refused one, and doesn't say when that is.
    settling: RefCell<HashSet<WebViewId>>,
    /// Pages that Blitz opens in those WebViews, asked for again and again until Servo listens.
    wanted: RefCell<HashMap<WebViewId, (Url, Instant)>>,
}

impl Holding {
    pub fn set_guarded(&self, tab: TabId, guarded: bool) {
        let mut tabs = self.guarded_tabs.borrow_mut();
        if guarded {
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

    /// Note that Servo has turned to a new page.
    pub fn page_requested(&self, view: WebViewId) {
        self.settling.borrow_mut().remove(&view);
        self.wanted.borrow_mut().remove(&view);
    }

    pub fn hold(&self, view: WebViewId, what: HeldWhat, load: WebResourceLoad) -> HeldId {
        let id = HeldId(self.last_id.get() + 1);
        self.last_id.set(id.0);
        self.held.borrow_mut().push(Held {
            id,
            view,
            what,
            load: Some(load),
        });
        id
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
        self.settling.borrow_mut().insert(one.view);
        Some(one.view)
    }

    /// Refuse all that is held for a WebView. Returns whether there was anything.
    pub fn refuse_all(&self, view: WebViewId) -> bool {
        let mut held = self.held.borrow_mut();
        let before = held.len();
        held.retain(|one| one.view != view);
        let any = held.len() < before;
        if any {
            self.settling.borrow_mut().insert(view);
        }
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
    pub fn close(&self, view: WebViewId) {
        self.refuse_all(view);
        self.page_requested(view);
        self.guarded_windows.borrow_mut().remove(&view);
    }

    /// The browser is about to close.
    pub fn close_all(&self) {
        self.held.borrow_mut().clear();
    }
}

/// What a request is held as in a guarded tab, or `None` if it goes through at once.
pub fn held_as(request: &WebResourceRequest) -> Option<HeldWhat> {
    let leaves_page = matches!(
        request.destination.as_str(),
        "document" | "iframe" | "frame"
    );
    // After a redirect Servo still gives the first address. That must not pass for where the load goes.
    let url = if request.is_redirect {
        String::new()
    } else {
        request.url.to_string()
    };
    if leaves_page && request.method != "GET" {
        Some(HeldWhat::Submission { url })
    } else {
        request.is_for_main_frame.then_some(HeldWhat::Page { url })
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

/// Hears of loads whose WebView has closed. It may have been guarded, and no page is left that
/// could show what comes back.
pub struct Leftovers;

impl ServoDelegate for Leftovers {
    fn load_web_resource(&self, load: WebResourceLoad) {
        if held_as(load.request()).is_some() {
            refuse(load);
        }
    }
}
