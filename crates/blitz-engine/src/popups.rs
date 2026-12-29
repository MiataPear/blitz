//! Pop-ups that pages raise with `alert`, `confirm` and `prompt`, until they are answered.
//!
//! A page's script stands still while its pop-up waits. Dropping a pop-up answers it: Cancel, or OK
//! for an alert.
//!
//! A pop-up has the name of a site only if [`Naming`] is certain of it. Otherwise it has none.

use std::cell::{Cell, RefCell};
use std::time::{Duration, Instant};

use blitz_core::TabId;
use blitz_core::page::{
    ControlId, DialogAnswer, DialogKind, MAX_DIALOG_CHARS, PageNews, plain_words,
};
use servo::{EmbedderControlId, SimpleDialog, WebViewId};
use url::Url;

use crate::naming::{History, Naming};

/// How many pop-ups wait for a WebView. A page raises one at a time, but its frames can add theirs.
const MAX_WAITING: usize = 8;

/// How long to hold a pop-up back that comes while a page starts. The news that this page took over
/// is mostly there by then, which answers what the page before still asked. No name depends on it.
const LAG: Duration = Duration::from_millis(100);

/// How long to wait for the result of a question that a document has raised already.
const RESULT: Duration = Duration::from_secs(1);

/// How long a page that is being left has its pop-ups answered unseen, if no other page comes.
const LEAVING: Duration = Duration::from_secs(15);

/// How many documents that asked or were asked are remembered.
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
    document: Document,
    quiet: Quiet,
}

/// Whether a document's pop-ups are answered unseen, as its page was or is being left.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Quiet {
    No,
    Until(Instant),
    ForGood,
}

/// A document that raises pop-ups. Its other pop-ups have the same number.
#[derive(Debug, Clone, Copy)]
struct Document(EmbedderControlId);

impl PartialEq for Document {
    fn eq(&self, other: &Self) -> bool {
        self.0.webview_id == other.0.webview_id && self.0.pipeline_id == other.0.pipeline_id
    }
}

/// The pop-ups of all WebViews. What was reported and is now gone is returned as news.
#[derive(Default)]
pub struct PopUps {
    waiting: RefCell<Vec<PopUp>>,
    askers: RefCell<Vec<Asker>>,
    naming: RefCell<Naming<WebViewId, Document>>,
    /// Whether the browser is closing.
    closing: Cell<bool>,
}

impl PopUps {
    /// Take in a pop-up. `sure` if its WebView is not about to show another page.
    pub fn raise(&self, from: EmbedderControlId, dialog: SimpleDialog, sure: bool) {
        if let SimpleDialog::Confirm(_) = &dialog
            && self.is_ours(from, dialog.message())
        {
            return;
        }
        let now = Instant::now();
        let quiet = self.askers.borrow().iter().any(|one| {
            one.document == Document(from)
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

    fn is_ours(&self, from: EmbedderControlId, text: &str) -> bool {
        let mut naming = self.naming.borrow_mut();
        naming.is_ours(from.webview_id, Document(from), text)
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

    /// The site to name for a pop-up, or `None` if that may still become clear.
    fn site_of(&self, one: &PopUp) -> Option<String> {
        let naming = self.naming.borrow();
        let (view, document) = (one.from.webview_id, Document(one.from));
        let waited = one.since.elapsed();
        let soon = (naming.is_almost_named(document) && waited < RESULT)
            || (!naming.is_named(view, document) && !one.sure && waited < LAG);
        if soon {
            return None;
        }
        self.know(document);
        Some(
            naming
                .site_of(view, document)
                .unwrap_or_default()
                .to_string(),
        )
    }

    /// See [`Naming::is_doubtful`].
    pub fn is_doubtful(&self, view: WebViewId) -> bool {
        self.naming.borrow().is_doubtful(view)
    }

    /// See [`Naming::is_wrong`].
    pub fn is_wrong(&self, view: WebViewId) -> bool {
        self.naming.borrow().is_wrong(view)
    }

    /// See [`Naming::can_miss`].
    pub fn can_miss(&self, view: WebViewId) -> bool {
        self.naming.borrow().can_miss(view)
    }

    /// See [`Naming::checked`].
    pub fn checked(&self, view: WebViewId) {
        self.naming.borrow_mut().checked(view);
    }

    /// Whether an address that a page gave is certainly of the site that its WebView shows.
    pub fn is_at(&self, view: WebViewId, address: &str) -> bool {
        Url::parse(address).is_ok_and(|url| self.naming.borrow().is_at(view, site(&url).as_deref()))
    }

    /// Whether Blitz should ask the page of a WebView to say which document it is.
    pub fn is_unasked(&self, view: WebViewId) -> bool {
        self.naming.borrow_mut().is_unasked(view)
    }

    /// The question for that: a text, and a script that raises a pop-up with it and gives the page's
    /// address.
    ///
    /// A page that has a `confirm` of its own is left alone. What a page makes of the browser's own,
    /// with `bind` or a `Proxy`, has no name in its code. A page can still disguise its `confirm`,
    /// and then gets the text. So the text is of characters that nobody sees.
    ///
    /// The address is the last thing the script does, after all that can run code of the page. No page
    /// can redefine or shadow `location` or its `href`.
    pub fn question(&self, view: WebViewId) -> (String, String) {
        let text = self.naming.borrow_mut().ask(view);
        let script = format!(
            "try {{
                (() => {{
                    const ask = window.confirm;
                    if (typeof ask !== 'function') return;
                    const code = Function.prototype.toString.call(ask);
                    if (code === 'function confirm() {{\\n    [native code]\\n}}')
                        ask.call(window, '{text}');
                }})();
            }} catch {{}}
            location.href"
        );
        (text, script)
    }

    /// The question's script has run. `address` is what it gave, if it did.
    pub fn question_answered(&self, text: &str, address: Option<&str>) {
        let site = address
            .and_then(|address| Url::parse(address).ok())
            .and_then(|url| site(&url));
        let Some(document) = self.naming.borrow_mut().answered(text, site) else {
            return;
        };
        self.know(document);
        for one in self.askers.borrow_mut().iter_mut() {
            // It is in place, or in place again.
            if one.document == document && one.quiet == Quiet::ForGood {
                one.quiet = Quiet::No;
            }
        }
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
        self.naming.borrow_mut().opened(view);
    }

    /// Blitz leaves a page, or stops it. Its pop-ups would only get in the way, and a page can raise
    /// the next as soon as one is answered.
    pub fn leave(&self, view: WebViewId) -> Vec<PageNews> {
        self.silence(view, Quiet::Until(Instant::now() + LEAVING))
    }

    /// The page stays after all.
    pub fn stay(&self, view: WebViewId) {
        for one in self.askers.borrow_mut().iter_mut() {
            if one.document.0.webview_id == view && one.quiet != Quiet::ForGood {
                one.quiet = Quiet::No;
            }
        }
    }

    /// A new page is in place. The old one can still be running.
    pub fn page_started(&self, view: WebViewId) -> Vec<PageNews> {
        self.naming.borrow_mut().started(view);
        self.silence(view, Quiet::ForGood)
    }

    /// A WebView's history changed, and it shows the entry `current`. `starting` if its page is still
    /// loading its first part, `back` if it went to an earlier entry, `ours` if Blitz asked for the
    /// page.
    pub fn arrived(
        &self,
        view: WebViewId,
        entries: &[Url],
        current: usize,
        starting: bool,
        back: bool,
        ours: bool,
    ) -> Vec<PageNews> {
        let Some(url) = entries.get(current) else {
            return Vec::new();
        };
        let mut naming = self.naming.borrow_mut();
        if url.as_str() == "about:blank" && !naming.shows(view) {
            // What a new tab shows before its first page.
            return Vec::new();
        }
        let moved = naming.arrived(view, site(url), History::new(entries, current));
        drop(naming);
        if back && !starting {
            // An earlier page can be woken up again, and may ask as before.
            let gone = self.drop_reported(view);
            self.askers
                .borrow_mut()
                .retain(|one| one.document.0.webview_id != view);
            gone
        } else if moved || (ours && starting) {
            // Servo doesn't report the start of a page if the one before had only started too.
            // What is unreported can be from the new page.
            let gone = self.drop_reported(view);
            for one in self.askers.borrow_mut().iter_mut() {
                if one.document.0.webview_id == view {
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
            .retain(|one| one.document.0.webview_id != view);
        self.naming.borrow_mut().close(view);
        gone
    }

    /// The browser closes.
    pub fn close_all(&self) {
        self.closing.set(true);
        self.waiting.borrow_mut().clear();
    }

    /// Answer all that waits in a WebView, and what the same documents raise after it.
    fn silence(&self, view: WebViewId, quiet: Quiet) -> Vec<PageNews> {
        for one in self.waiting.borrow().iter() {
            if one.from.webview_id == view {
                self.know(Document(one.from));
            }
        }
        for one in self.askers.borrow_mut().iter_mut() {
            if one.document.0.webview_id == view && one.quiet != Quiet::ForGood {
                one.quiet = quiet;
            }
        }
        self.drop_all(view)
    }

    /// Remember a document, unless it is already.
    fn know(&self, document: Document) {
        let mut askers = self.askers.borrow_mut();
        if askers.iter().any(|one| one.document == document) {
            return;
        }
        if askers.len() >= MAX_ASKERS {
            askers.remove(0);
        }
        askers.push(Asker {
            document,
            quiet: Quiet::No,
        });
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
