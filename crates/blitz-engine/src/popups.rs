//! Pop-ups that pages raise with `alert`, `confirm` and `prompt`, until they are answered.
//!
//! A page's script stands still while its pop-up waits. Dropping a pop-up answers it: Cancel, or OK
//! for an alert.
//!
//! Servo names the document that asks only by a number, and says apart from that when a page takes
//! the place of another. So a pop-up raised around that time could be of either page. Rather than
//! give one page's words the name of another, Blitz then names neither.

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::time::{Duration, Instant};

use blitz_core::TabId;
use blitz_core::page::{
    ControlId, DialogAnswer, DialogKind, MAX_DIALOG_CHARS, PageNews, plain_words,
};
use servo::{EmbedderControlId, SimpleDialog, WebViewId};
use url::Url;

/// How many pop-ups wait for a WebView. A page raises one at a time, but its frames can add theirs.
const MAX_WAITING: usize = 8;

/// How long the news that a page took over can lag behind that page's first pop-up, or an old page's
/// last pop-up behind that news.
const LAG: Duration = Duration::from_millis(100);

/// How long a page that is being left has its pop-ups answered unseen, if no other page comes.
const LEAVING: Duration = Duration::from_secs(15);

/// How many documents that raised pop-ups are remembered.
const MAX_ASKERS: usize = 256;

struct PopUp {
    from: EmbedderControlId,
    dialog: SimpleDialog,
    since: Instant,
    /// Raised when no other page could be about to take over.
    sure: bool,
    /// What it was reported as, once it was.
    told: Option<(TabId, ControlId)>,
}

/// A document that raised a pop-up before.
struct Asker {
    document: EmbedderControlId,
    /// Decided once, so that a page can't change its name by staying on after the next one came.
    site: Option<String>,
    quiet: Quiet,
}

/// Whether a document's pop-ups are answered unseen, as its page was or is being left.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Quiet {
    No,
    Until(Instant),
    ForGood,
}

/// What a WebView shows.
struct Place {
    site: Option<String>,
    /// When it last got another site.
    changed: Option<Instant>,
}

/// The pop-ups of all WebViews. What was reported and is now gone is returned as news.
#[derive(Default)]
pub struct PopUps {
    waiting: RefCell<Vec<PopUp>>,
    askers: RefCell<Vec<Asker>>,
    places: RefCell<HashMap<WebViewId, Place>>,
    /// Whether the browser is closing.
    closing: Cell<bool>,
}

impl PopUps {
    /// Take in a pop-up. `sure` if its WebView is not about to show another page.
    pub fn raise(&self, from: EmbedderControlId, dialog: SimpleDialog, sure: bool) {
        let now = Instant::now();
        let quiet = self.askers.borrow().iter().any(|one| {
            same_document(one.document, from)
                && match one.quiet {
                    Quiet::No => false,
                    Quiet::Until(end) => now < end,
                    Quiet::ForGood => true,
                }
        });
        let mut waiting = self.waiting.borrow_mut();
        let already = waiting
            .iter()
            .filter(|one| one.from.webview_id == from.webview_id)
            .count();
        if quiet || already >= MAX_WAITING || self.closing.get() {
            return;
        }
        waiting.push(PopUp {
            from,
            dialog,
            since: now,
            sure,
            told: None,
        });
    }

    /// Whether some pop-up is still to be reported.
    pub fn has_unreported(&self) -> bool {
        self.waiting.borrow().iter().any(|one| one.told.is_none())
    }

    /// Report the pop-ups that are in a tab and whose site is known.
    pub fn report(
        &self,
        tab_of: impl Fn(WebViewId) -> Option<TabId>,
        mut next_id: impl FnMut() -> ControlId,
    ) -> Vec<PageNews> {
        let mut news = Vec::new();
        for one in self.waiting.borrow_mut().iter_mut() {
            if one.told.is_some() {
                continue;
            }
            let Some(tab) = tab_of(one.from.webview_id) else {
                continue;
            };
            let Some(site) = self.site_of(one) else {
                continue;
            };
            let id = next_id();
            one.told = Some((tab, id));
            let kind = match &one.dialog {
                SimpleDialog::Alert(_) => DialogKind::Alert,
                SimpleDialog::Confirm(_) => DialogKind::Confirm,
                SimpleDialog::Prompt(prompt) => DialogKind::Prompt {
                    value: plain_words(prompt.current_value(), MAX_DIALOG_CHARS).replace('\n', " "),
                },
            };
            news.push(PageNews::Dialog {
                tab,
                id,
                site,
                kind,
                message: plain_words(one.dialog.message(), MAX_DIALOG_CHARS),
            });
        }
        news
    }

    /// The site to name for a pop-up, or `None` if it is too early to tell.
    fn site_of(&self, one: &PopUp) -> Option<String> {
        let mut askers = self.askers.borrow_mut();
        let known = askers
            .iter()
            .find(|asker| same_document(asker.document, one.from));
        let site = if let Some(asker) = known {
            asker.site.clone()
        } else {
            if !one.sure && one.since.elapsed() < LAG {
                return None;
            }
            let places = self.places.borrow();
            let site = places
                .get(&one.from.webview_id)
                .filter(|place| {
                    place
                        .changed
                        .is_none_or(|at| one.since.saturating_duration_since(at) >= LAG)
                })
                .and_then(|place| place.site.clone());
            remember(&mut askers, one.from, site.clone(), Quiet::No);
            site
        };
        Some(site.unwrap_or_default())
    }

    /// Answer a pop-up, if it is still there.
    pub fn answer(&self, id: ControlId, answer: DialogAnswer) {
        let mut waiting = self.waiting.borrow_mut();
        let Some(at) = waiting
            .iter()
            .position(|one| one.told.is_some_and(|(_, told)| told == id))
        else {
            return;
        };
        let mut dialog = waiting.remove(at).dialog;
        match answer {
            DialogAnswer::Cancel => dialog.dismiss(),
            DialogAnswer::Ok(text) => {
                if let (SimpleDialog::Prompt(prompt), Some(text)) = (&mut dialog, text) {
                    prompt.set_current_value(&text);
                }
                dialog.confirm();
            }
        }
    }

    /// A page opened a WebView, and can write in it before anything is loaded there.
    pub fn opened(&self, view: WebViewId) {
        let place = Place {
            site: None,
            changed: None,
        };
        self.places.borrow_mut().insert(view, place);
    }

    /// Blitz leaves a page, or stops it. Its pop-ups would only get in the way, and a page can raise
    /// the next as soon as one is answered.
    pub fn leave(&self, view: WebViewId) -> Vec<PageNews> {
        self.silence(view, Quiet::Until(Instant::now() + LEAVING))
    }

    /// The page stays after all.
    pub fn stay(&self, view: WebViewId) {
        for one in self.askers.borrow_mut().iter_mut() {
            if one.document.webview_id == view && one.quiet != Quiet::ForGood {
                one.quiet = Quiet::No;
            }
        }
    }

    /// A new page is in place. The old one can still be running.
    pub fn page_started(&self, view: WebViewId) -> Vec<PageNews> {
        self.silence(view, Quiet::ForGood)
    }

    /// A WebView's history changed. `starting` if its page is still loading its first part, `back` if
    /// it went to an earlier entry, `ours` if Blitz asked for the page.
    pub fn arrived(
        &self,
        view: WebViewId,
        url: &Url,
        starting: bool,
        back: bool,
        ours: bool,
    ) -> Vec<PageNews> {
        let site = site(url);
        let moved = {
            let mut places = self.places.borrow_mut();
            match places.get_mut(&view) {
                Some(place) if place.site == site => false,
                Some(place) => {
                    place.site = site;
                    place.changed = Some(Instant::now());
                    true
                }
                // What a new tab shows before its first page.
                None if url.as_str() == "about:blank" => return Vec::new(),
                None => {
                    let place = Place {
                        site,
                        changed: None,
                    };
                    places.insert(view, place);
                    false
                }
            }
        };
        if back && !starting {
            // An earlier page can be woken up again, and may ask as before.
            let gone = self.drop_reported(view);
            self.askers
                .borrow_mut()
                .retain(|one| one.document.webview_id != view);
            gone
        } else if moved || (ours && starting) {
            // Servo doesn't report the start of a page if the one before had only started too.
            // What is unreported can be from the new page.
            let gone = self.drop_reported(view);
            for one in self.askers.borrow_mut().iter_mut() {
                if one.document.webview_id == view {
                    one.quiet = Quiet::ForGood;
                }
            }
            gone
        } else {
            if ours {
                // Only another place on the same page.
                self.stay(view);
            }
            Vec::new()
        }
    }

    /// A WebView closes.
    pub fn close(&self, view: WebViewId) -> Vec<PageNews> {
        let gone = self.drop_all(view);
        self.askers
            .borrow_mut()
            .retain(|one| one.document.webview_id != view);
        self.places.borrow_mut().remove(&view);
        gone
    }

    /// The browser closes.
    pub fn close_all(&self) {
        self.closing.set(true);
        self.waiting.borrow_mut().clear();
    }

    /// Answer all that waits in a WebView, and what the same documents raise after it.
    fn silence(&self, view: WebViewId, quiet: Quiet) -> Vec<PageNews> {
        let mut askers = self.askers.borrow_mut();
        for one in self.waiting.borrow().iter() {
            let known = |asker: &Asker| same_document(asker.document, one.from);
            if one.from.webview_id == view && !askers.iter().any(known) {
                remember(&mut askers, one.from, None, quiet);
            }
        }
        for one in askers.iter_mut() {
            if one.document.webview_id == view && one.quiet != Quiet::ForGood {
                one.quiet = quiet;
            }
        }
        drop(askers);
        self.drop_all(view)
    }

    fn drop_reported(&self, view: WebViewId) -> Vec<PageNews> {
        self.drop_those(|one| one.from.webview_id == view && one.told.is_some())
    }

    fn drop_all(&self, view: WebViewId) -> Vec<PageNews> {
        self.drop_those(|one| one.from.webview_id == view)
    }

    fn drop_those(&self, lost: impl Fn(&PopUp) -> bool) -> Vec<PageNews> {
        let mut gone = Vec::new();
        self.waiting.borrow_mut().retain(|one| {
            let lost = lost(one);
            if let (true, Some((tab, id))) = (lost, one.told) {
                gone.push(PageNews::ControlGone { tab, id });
            }
            !lost
        });
        gone
    }
}

fn same_document(one: EmbedderControlId, other: EmbedderControlId) -> bool {
    one.webview_id == other.webview_id && one.pipeline_id == other.pipeline_id
}

fn remember(
    askers: &mut Vec<Asker>,
    document: EmbedderControlId,
    site: Option<String>,
    quiet: Quiet,
) {
    if askers.len() >= MAX_ASKERS {
        askers.remove(0);
    }
    askers.push(Asker {
        document,
        site,
        quiet,
    });
}

/// A page's host, and its port if that is unusual.
fn site(url: &Url) -> Option<String> {
    let host = url.host_str().filter(|host| !host.is_empty())?;
    Some(match url.port() {
        Some(port) => format!("{host}:{port}"),
        None => host.to_string(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn site_of(url: &str) -> Option<String> {
        site(&Url::parse(url).expect("an address"))
    }

    #[test]
    fn a_site_is_its_host_and_unusual_port() {
        assert_eq!(
            site_of("https://ada:secret@bank.example:443/a?b#c").as_deref(),
            Some("bank.example")
        );
        assert_eq!(
            site_of("http://localhost:8080/").as_deref(),
            Some("localhost:8080")
        );
        // A look-alike shows what it is.
        assert_eq!(
            site_of("https://b\u{430}nk.example/").as_deref(),
            Some("xn--bnk-6cd.example")
        );
        for hostless in [
            "about:blank",
            "data:text/html,bank.example",
            "blob:https://bank.example/1",
            "file:///C:/a.html",
        ] {
            assert_eq!(site_of(hostless), None, "{hostless}");
        }
    }
}
