//! Which site a pop-up is from, and whether the address of a tab is certain.
//!
//! Servo names the document that asks only by a number, and says apart from that, over another
//! channel, when a page takes the place of another. An old page can go on asking for as long as it
//! likes after that, and a new page can ask before it is known. So the time at which a pop-up comes
//! says nothing about whose it is.
//!
//! Blitz finds out by asking first. It has the page of a WebView raise a pop-up with a text that
//! nobody can guess, which ties the number of that document to the question. Servo gives the question
//! to the page that is in place, and its result comes over the same channel as the news of another
//! page, in order. How slow a page is makes no difference. The most a page can do is not to answer,
//! and then its pop-ups have no name.
//!
//! That no other site was reported between the question and its result is not enough, as Servo can
//! leave out that a page took over. So the result also says at which address the document is, and that
//! has to be of the site that Blitz shows. A page can't change what it says.
//!
//! But the address can be untrue. Servo gives a page that replaces another one the history entries of
//! that one, and when the page goes back to such an entry, it gets the address of it. Servo always
//! reports both steps. So once a page may have replaced one of another site, a document that was not
//! named before the WebView went through its history gets no name, until a page of another site has
//! certainly been loaded.
//!
//! The same goes for the address of the WebView. It is in doubt in that last case, until the page in
//! place turns out to be none that replaced another. It is also in doubt when a page started where
//! Servo can leave out that it took over, until Servo says where the WebView is or the page does. A
//! page that doesn't answer stays in doubt.

use std::collections::HashMap;
use std::collections::hash_map::RandomState;
use std::hash::{BuildHasher, Hash};

/// How many documents of a WebView keep their name. Only the last is in place, but those before it
/// can be woken up again.
const MAX_NAMED: usize = 8;

/// How many questions wait for their result. A page that went away never gives one.
const MAX_ASKED: usize = 256;

/// What a WebView shows.
#[allow(clippy::struct_excessive_bools)] // Each is a doubt of its own.
struct Place<D> {
    site: Option<String>,
    /// How often it got another site, went through its history, or got a page to suspect.
    moves: u64,
    /// Documents whose site is known. A document never gets another one.
    named: Vec<(D, Option<String>)>,
    history: History,
    /// Whether an unknown page may have replaced one of another site, and so may have its history
    /// entries.
    mixed: bool,
    /// Whether the page in place may have done so and is still to be named. If it is not named before
    /// another one comes, it stays unknown.
    suspected: bool,
    /// The named documents that may have done so.
    suspects: Vec<D>,
    /// Whether the page in place may be one of those. A page that replaces it inherits its entries.
    inherits: bool,
    /// Whether the page in place may have the address of such an entry.
    doubtful: bool,
    /// Whether some page had more than one history entry. Only then does one that replaces a page get
    /// entries besides its own.
    shared: bool,
    /// Whether a page started where Servo can leave out that it took over.
    started: bool,
    /// Whether that is still open although Servo was asked, or a page says that it is of another site.
    missed: bool,
    /// Whether the page in place is known to be of another site.
    wrong: bool,
}

/// What Servo reports of a WebView's history.
#[derive(Default)]
pub struct History {
    current: usize,
    len: usize,
    /// The address of the last entry.
    last: String,
    /// Whether an entry after the current one has the address of the entry before it. The entries of
    /// frames and those of `pushState` do. Only if there is one can Servo leave a page out.
    repeats: bool,
    /// Whether the page of the current entry may have the one before or after it as well.
    shared: bool,
}

impl History {
    pub fn new<T: AsRef<str>>(entries: &[T], current: usize) -> Self {
        let later = entries.get(current..).unwrap_or_default();
        Self {
            current,
            len: entries.len(),
            last: entries
                .last()
                .map(|one| one.as_ref().to_string())
                .unwrap_or_default(),
            repeats: later
                .windows(2)
                .any(|two| two[0].as_ref() == two[1].as_ref()),
            // An entry of `pushState` has the address of the one after it, at first.
            shared: entries
                .get(current.saturating_sub(1)..)
                .unwrap_or_default()
                .windows(2)
                .take(2)
                .any(|two| same_page(two[0].as_ref(), two[1].as_ref())),
        }
    }

    /// Whether there is something to go forward to.
    fn has_later(&self) -> bool {
        self.current + 1 < self.len
    }

    /// Whether the WebView can have come here from `before` by going through its history. That keeps
    /// all entries, so there are later ones here, or there were and the last is the same.
    fn may_be_travelled(&self, before: &Self) -> bool {
        self.has_later() || (before.has_later() && (before.repeats || self.last == before.last))
    }

    /// Whether a page can have replaced the one in place since `before`. The entries of a frame go
    /// away with it unreported, so the current one can have moved to the front.
    fn may_be_replaced(&self, before: &Self) -> bool {
        let added = !self.has_later() && self.current > before.current && !before.repeats;
        let travelled =
            self.has_later() && self.len == before.len && self.current != before.current;
        !added && !travelled
    }
}

/// Whether two addresses differ at most in their fragment.
fn same_page(one: &str, other: &str) -> bool {
    one.split('#').next() == other.split('#').next()
}

struct Question<V, D> {
    view: V,
    text: String,
    /// `Place::moves` when it was asked. `None` if the WebView showed nothing yet.
    moves: Option<u64>,
    /// The document that raised it.
    by: Option<D>,
}

/// The sites of WebViews (`V`) and of the documents (`D`) in them.
pub struct Naming<V, D> {
    places: HashMap<V, Place<D>>,
    asked: Vec<Question<V, D>>,
    /// WebViews in which a page started that was not in place yet.
    starting: Vec<V>,
    /// WebViews that can have another document than before.
    unasked: Vec<V>,
    /// Makes texts that can't be guessed.
    secret: RandomState,
    last_question: u64,
}

impl<V, D> Default for Naming<V, D> {
    fn default() -> Self {
        Self {
            places: HashMap::new(),
            asked: Vec::new(),
            starting: Vec::new(),
            unasked: Vec::new(),
            secret: RandomState::new(),
            last_question: 0,
        }
    }
}

impl<V: Copy + Eq + Hash, D: Copy + PartialEq> Naming<V, D> {
    /// A page opened a WebView, and can write in it before anything is loaded there.
    pub fn opened(&mut self, view: V) {
        self.show(view, None, History::default());
    }

    /// A page started. It may be in place already, or not yet.
    pub fn started(&mut self, view: V) {
        note(&mut self.starting, view);
        note(&mut self.unasked, view);
        if let Some(place) = self.places.get_mut(&view) {
            place.started |= place.history.repeats;
        }
    }

    /// Servo was asked where a WebView is after its last page had started, and has answered.
    pub fn checked(&mut self, view: V) {
        if let Some(place) = self.places.get_mut(&view) {
            place.missed |= place.started;
        }
    }

    /// Whether Servo can leave out that a page takes over in a WebView.
    pub fn can_miss(&self, view: V) -> bool {
        self.places
            .get(&view)
            .is_some_and(|place| place.history.repeats)
    }

    /// Whether the page in place may be of another site than Servo says.
    pub fn is_doubtful(&self, view: V) -> bool {
        self.places
            .get(&view)
            .is_some_and(|place| place.doubtful || place.missed || place.wrong)
    }

    /// Whether the page in place is certainly of another site than Servo says.
    pub fn is_wrong(&self, view: V) -> bool {
        self.places.get(&view).is_some_and(|place| place.wrong)
    }

    /// Whether a WebView certainly shows a page of `site`.
    pub fn is_at(&self, view: V, site: Option<&str>) -> bool {
        let place = self.places.get(&view);
        !self.is_doubtful(view) && place.is_some_and(|place| place.site.as_deref() == site)
    }

    /// A WebView shows a page of `site`. Returns whether it was of another site before.
    pub fn arrived(&mut self, view: V, site: Option<String>, history: History) -> bool {
        let started = self.starting.iter().position(|one| *one == view);
        if let Some(at) = started {
            self.starting.swap_remove(at);
        }
        let Some(place) = self.places.get_mut(&view) else {
            self.show(view, site, history);
            return false;
        };
        let moved = place.site != site;
        let before = &place.history;
        let elsewhere = history.current != before.current || history.len != before.len;
        let changed = moved || elsewhere;
        // Otherwise only the entry in place has changed.
        let travelled = changed && history.may_be_travelled(before);
        if travelled {
            // As it was before this: a page that has just replaced another has its own address.
            place.doubtful |= place.mixed || place.suspected || !place.suspects.is_empty();
        } else if moved {
            place.doubtful = false;
        }
        if changed {
            place.mixed |= std::mem::take(&mut place.suspected);
        }
        let replaced = history.may_be_replaced(before);
        // Servo can leave out an entry that was added just before.
        let shared = place.shared || before.repeats;
        let suspicious = replaced && (place.inherits || (shared && moved && place.site.is_some()));
        place.suspected |= suspicious;
        place.inherits = suspicious
            || (place.inherits && !changed)
            || (travelled && (place.mixed || !place.suspects.is_empty()));
        place.shared |= history.shared;
        if changed && !history.repeats {
            place.started = false;
            place.missed = false;
        }
        if moved || travelled {
            place.wrong = false;
            place.site = site;
        }
        let changed = moved || travelled || suspicious;
        if changed {
            place.moves += 1;
        }
        place.history = history;
        if changed || started.is_some() {
            note(&mut self.unasked, view);
        }
        moved
    }

    fn show(&mut self, view: V, site: Option<String>, history: History) {
        let shared = history.shared;
        let place = Place {
            site,
            moves: 0,
            named: Vec::new(),
            history,
            mixed: false,
            suspected: false,
            suspects: Vec::new(),
            inherits: false,
            doubtful: false,
            shared,
            started: false,
            missed: false,
            wrong: false,
        };
        self.places.insert(view, place);
        note(&mut self.unasked, view);
    }

    /// Whether a WebView showed something before.
    pub fn shows(&self, view: V) -> bool {
        self.places.contains_key(&view)
    }

    /// Whether the document of a WebView is to be asked for. Says so once.
    pub fn is_unasked(&mut self, view: V) -> bool {
        let at = self.unasked.iter().position(|one| *one == view);
        at.map(|at| self.unasked.swap_remove(at)).is_some()
    }

    /// The text for a pop-up that the page of a WebView is now to raise.
    pub fn ask(&mut self, view: V) -> String {
        self.last_question += 1;
        let half = |half: u8| self.secret.hash_one((self.last_question, half));
        let number = u128::from(half(0)) << 64 | u128::from(half(1));
        // Zero-width characters, for a page that shows it.
        let text: String = (0..u128::BITS)
            .map(|bit| match number >> bit & 1 {
                0 => '\u{200b}',
                _ => '\u{200c}',
            })
            .collect();
        if self.asked.len() >= MAX_ASKED {
            self.asked.remove(0);
        }
        self.asked.push(Question {
            view,
            text: text.clone(),
            moves: self.places.get(&view).map(|place| place.moves),
            by: None,
        });
        text
    }

    /// Whether a pop-up is one that Blitz asked for. Its document is noted.
    pub fn is_ours(&mut self, view: V, document: D, text: &str) -> bool {
        let question = self
            .asked
            .iter_mut()
            .find(|one| one.view == view && one.text == text);
        if let Some(question) = question {
            question.by.get_or_insert(document);
            return true;
        }
        false
    }

    /// The result of a question is there. `site` is that of the address which the document has.
    /// Returns the document if it is in place.
    pub fn answered(&mut self, text: &str, site: Option<String>) -> Option<D> {
        let at = self.asked.iter().position(|one| one.text == text)?;
        let question = self.asked.remove(at);
        let place = self.places.get_mut(&question.view)?;
        if question.moves != Some(place.moves) {
            return None;
        }
        if site.is_some() && site != place.site {
            // Servo would have said so before, had it not left it out.
            place.missed = true;
        }
        let document = question.by?;
        let known = place.named.iter().position(|(one, _)| *one == document);
        if let Some(at) = known.filter(|at| place.named[*at].1.is_some()) {
            // It is the last to be forgotten.
            let known = place.named.remove(at);
            // It was there before, so it has replaced nothing now. One that Servo left out would be new.
            place.suspected = false;
            place.inherits = place.suspects.contains(&document);
            if known.1 == place.site {
                place.doubtful = false;
            } else {
                place.wrong = true;
            }
            place.named.push(known);
        } else if site == place.site && !(place.doubtful && place.mixed) {
            // All that may have the address of another page are known, and it is none of them. If it
            // has only just replaced one itself, it has its own.
            place.doubtful = false;
            if let Some(at) = known {
                place.named.remove(at);
            }
            // It is new, so it is the page that started.
            place.started = false;
            place.missed = false;
            if place.named.len() >= MAX_NAMED {
                let (oldest, _) = place.named.remove(0);
                place.mixed |= place.suspects.contains(&oldest);
            }
            // One that Servo left out could answer for the one in place.
            if site.is_some() && !place.history.repeats {
                place.inherits = std::mem::take(&mut place.suspected);
                if place.inherits {
                    place.suspects.push(document);
                }
            }
            place.named.push((document, site));
        }
        Some(document)
    }

    /// Whether a document raised what Blitz asked for, and only the result is still to come.
    pub fn is_almost_named(&self, document: D) -> bool {
        self.asked.iter().any(|one| one.by == Some(document))
    }

    /// Whether a document is known to be of the site that its WebView shows.
    pub fn is_named(&self, view: V, document: D) -> bool {
        self.places.get(&view).is_some_and(|place| {
            place
                .named
                .iter()
                .any(|(one, site)| *one == document && *site == place.site)
        })
    }

    /// The site to name for what a document asks. `None` if it is not certain or has no host.
    pub fn site_of(&self, view: V, document: D) -> Option<&str> {
        let place = self.places.get(&view)?;
        self.is_named(view, document).then_some(())?;
        place.site.as_deref()
    }

    pub fn close(&mut self, view: V) {
        self.places.remove(&view);
        self.asked.retain(|one| one.view != view);
        self.starting.retain(|one| *one != view);
        self.unasked.retain(|one| *one != view);
    }
}

fn note<V: PartialEq>(views: &mut Vec<V>, view: V) {
    if !views.contains(&view) {
        views.push(view);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const VIEW: u8 = 1;
    const OLD: u32 = 10;
    const NEW: u32 = 11;

    /// The WebView shows this one of its history entries. An entry is a site, and maybe a path.
    fn go(naming: &mut Naming<u8, u32>, entries: &[&str], current: usize) -> bool {
        let site = entries[current].split(['/', '#']).next().map(String::from);
        naming.arrived(VIEW, site, History::new(entries, current))
    }

    /// The page in place says that it is `document`, at `site`.
    fn say(naming: &mut Naming<u8, u32>, document: u32, site: &str) {
        let text = naming.ask(VIEW);
        assert!(naming.is_ours(VIEW, document, &text));
        naming.answered(&text, Some(site.into()));
    }

    /// A WebView in which the page `OLD` is known to be of "old.example".
    fn on_old_page() -> Naming<u8, u32> {
        let mut naming = Naming::default();
        naming.started(VIEW);
        assert!(!go(&mut naming, &["old.example"], 0));
        assert!(naming.is_unasked(VIEW));
        assert!(!naming.is_unasked(VIEW));
        let text = naming.ask(VIEW);
        assert!(naming.is_ours(VIEW, OLD, &text));
        assert_eq!(naming.site_of(VIEW, OLD), None, "the result can still fail");
        assert!(naming.is_almost_named(OLD));
        assert_eq!(
            naming.answered(&text, Some("old.example".into())),
            Some(OLD)
        );
        assert_eq!(naming.site_of(VIEW, OLD), Some("old.example"));
        naming
    }

    #[test]
    fn a_new_page_has_no_name_while_the_news_of_it_is_late() {
        let mut naming = on_old_page();
        naming.started(VIEW);
        assert_eq!(naming.site_of(VIEW, NEW), None);
        // The question reaches the new page, but it is not known yet that it took over.
        assert!(naming.is_unasked(VIEW));
        let text = naming.ask(VIEW);
        assert!(naming.is_ours(VIEW, NEW, &text));
        assert_eq!(naming.site_of(VIEW, NEW), None);
        // That comes before the result.
        assert!(go(&mut naming, &["old.example", "new.example"], 1));
        assert_eq!(naming.answered(&text, Some("new.example".into())), None);
        assert_eq!(naming.site_of(VIEW, NEW), None);

        assert!(naming.is_unasked(VIEW));
        let text = naming.ask(VIEW);
        assert!(naming.is_ours(VIEW, NEW, &text));
        assert_eq!(
            naming.answered(&text, Some("new.example".into())),
            Some(NEW)
        );
        assert_eq!(naming.site_of(VIEW, NEW), Some("new.example"));
    }

    #[test]
    fn an_old_page_never_has_the_name_of_the_new_one() {
        let mut naming = on_old_page();
        // It answers a question from before only after another page took over.
        let late = naming.ask(VIEW);
        assert!(go(&mut naming, &["old.example", "new.example"], 1));
        assert_eq!(naming.site_of(VIEW, OLD), None);
        assert!(naming.is_ours(VIEW, OLD, &late));
        assert_eq!(naming.answered(&late, Some("new.example".into())), None);
        assert_eq!(naming.site_of(VIEW, OLD), None);
        // Not even if the first site is back by then.
        let late = naming.ask(VIEW);
        assert!(naming.is_ours(VIEW, NEW, &late));
        assert!(go(&mut naming, &["old.example", "new.example"], 0));
        assert!(go(&mut naming, &["old.example", "new.example"], 1));
        assert_eq!(naming.answered(&late, Some("new.example".into())), None);
        assert_eq!(naming.site_of(VIEW, NEW), None);
    }

    #[test]
    fn only_what_blitz_asked_for_counts() {
        let mut naming = on_old_page();
        let text = naming.ask(VIEW);
        assert!(!naming.is_ours(VIEW, NEW, "a guess"));
        assert!(!naming.is_ours(VIEW + 1, NEW, &text), "another WebView");
        // A page that raises nothing has no name.
        assert_eq!(naming.answered(&text, Some("new.example".into())), None);
        assert!(!naming.is_ours(VIEW, NEW, &text), "it is over");
        assert_ne!(naming.ask(VIEW), text);
    }

    #[test]
    fn a_first_page_shows_before_it_has_a_place() {
        let mut naming = Naming::<u8, u32>::default();
        naming.started(VIEW);
        let text = naming.ask(VIEW);
        assert!(naming.is_ours(VIEW, NEW, &text));
        assert!(!go(&mut naming, &["new.example"], 0));
        // The question can have come before this page.
        assert_eq!(naming.answered(&text, Some("new.example".into())), None);
        assert!(naming.is_unasked(VIEW));
    }

    #[test]
    fn a_page_that_took_over_unreported_has_no_name() {
        let mut naming = on_old_page();
        naming.started(VIEW);
        say(&mut naming, NEW, "new.example");
        assert_eq!(naming.site_of(VIEW, NEW), None);
        assert_eq!(naming.site_of(VIEW, OLD), Some("old.example"));
    }

    #[test]
    fn a_page_that_replaced_another_never_has_its_name() {
        let mut naming = on_old_page();
        go(&mut naming, &["old.example", "old.example#a"], 1);
        go(&mut naming, &["old.example", "new.example"], 1);
        // It has not answered yet. Now its address is that of the page before.
        go(&mut naming, &["old.example", "old.example#a"], 0);
        say(&mut naming, NEW, "old.example");
        assert_eq!(naming.site_of(VIEW, NEW), None);
        // Entries that it adds make no difference, and nor does going on and back again.
        go(&mut naming, &["old.example", "old.example#b"], 1);
        say(&mut naming, NEW, "old.example");
        assert_eq!(naming.site_of(VIEW, NEW), None);
        let on = ["old.example", "old.example#b", "third.example"];
        go(&mut naming, &on, 2);
        say(&mut naming, 12, "third.example");
        assert_eq!(naming.site_of(VIEW, 12), Some("third.example"));
        go(&mut naming, &on, 1);
        say(&mut naming, NEW, "old.example");
        assert_eq!(naming.site_of(VIEW, NEW), None);
    }

    #[test]
    fn a_replacement_counts_even_if_frames_or_unreported_entries_hide_it() {
        // The entry of a frame went away with it.
        let mut naming = on_old_page();
        let frame = ["old.example", "old.example#a", "old.example#a"];
        go(&mut naming, &frame, 2);
        go(&mut naming, &["old.example", "new.example"], 1);
        go(&mut naming, &["old.example", "old.example#a"], 0);
        say(&mut naming, NEW, "old.example");
        assert_eq!(naming.site_of(VIEW, NEW), None);

        // An entry that was added was left out.
        let mut naming = on_old_page();
        go(&mut naming, &["old.example", "old.example#a", "x", "x"], 1);
        let now = ["old.example", "old.example#a", "new.example"];
        go(&mut naming, &now, 2);
        go(&mut naming, &now, 0);
        say(&mut naming, NEW, "old.example");
        assert_eq!(naming.site_of(VIEW, NEW), None);
    }

    #[test]
    fn going_back_and_following_another_link_keeps_the_names() {
        let mut naming = on_old_page();
        for (page, site) in [(20, "a.example"), (21, "b.example"), (22, "c.example")] {
            go(&mut naming, &["old.example", site], 1);
            say(&mut naming, page, site);
            assert_eq!(naming.site_of(VIEW, page), Some(site));
            go(&mut naming, &["old.example", site], 0);
            assert_eq!(naming.site_of(VIEW, OLD), Some("old.example"));
            assert_eq!(naming.site_of(VIEW, page), None);
        }
        // Even a page that is new, as Servo had let go of it.
        say(&mut naming, 23, "old.example");
        assert_eq!(naming.site_of(VIEW, 23), Some("old.example"));
    }

    #[test]
    fn a_page_with_the_address_of_another_is_doubtful_until_it_is_known() {
        // Whether it was known before it took the address.
        for known in [false, true] {
            let mut naming = on_old_page();
            go(&mut naming, &["old.example", "old.example#a"], 1);
            go(&mut naming, &["old.example", "new.example"], 1);
            assert!(!naming.is_doubtful(VIEW));
            if known {
                say(&mut naming, NEW, "new.example");
            }
            go(&mut naming, &["old.example", "old.example#a"], 0);
            assert!(naming.is_doubtful(VIEW), "nobody has asked it yet");
            say(&mut naming, NEW, "old.example");
            assert!(naming.is_doubtful(VIEW));
            assert_eq!(naming.is_wrong(VIEW), known);
            assert!(!naming.is_at(VIEW, Some("old.example")));
            // An entry that it adds or changes does not help it.
            go(&mut naming, &["old.example/b", "old.example#a"], 0);
            go(&mut naming, &["old.example", "old.example#b"], 1);
            say(&mut naming, NEW, "old.example");
            assert!(naming.is_doubtful(VIEW));
            // A page of another site does.
            let on = ["old.example", "old.example#b", "third.example"];
            go(&mut naming, &on, 2);
            assert!(naming.is_at(VIEW, Some("third.example")));
            // So does an old page that was known all the time.
            go(&mut naming, &on, 0);
            assert!(naming.is_doubtful(VIEW));
            say(&mut naming, OLD, "old.example");
            assert!(naming.is_at(VIEW, Some("old.example")));
        }
    }

    #[test]
    fn a_page_that_had_one_entry_leaves_nothing_to_its_successor() {
        let mut naming = on_old_page();
        go(&mut naming, &["old.example", "login.example"], 1);
        go(&mut naming, &["old.example", "old.example/home"], 1);
        go(&mut naming, &["old.example", "old.example/home"], 0);
        assert!(!naming.is_doubtful(VIEW));
    }

    #[test]
    fn a_page_that_may_have_been_left_out_is_doubtful() {
        let dead = ["old.example", "x.example", "x.example"];
        let at_risk = || {
            let mut naming = on_old_page();
            go(&mut naming, &dead, 2);
            go(&mut naming, &dead, 0);
            say(&mut naming, OLD, "old.example");
            assert!(naming.can_miss(VIEW));
            naming.checked(VIEW);
            assert!(!naming.is_doubtful(VIEW), "no page has started");
            naming.started(VIEW);
            assert!(!naming.is_doubtful(VIEW), "Servo was not asked yet");
            naming
        };
        // Servo says where it is.
        let mut naming = at_risk();
        go(&mut naming, &["old.example", "new.example"], 1);
        naming.checked(VIEW);
        assert!(naming.is_at(VIEW, Some("new.example")));
        assert!(!naming.can_miss(VIEW));

        // It says nothing new, and the page in place is still the old one.
        let mut naming = at_risk();
        go(&mut naming, &dead, 0);
        naming.checked(VIEW);
        assert!(naming.is_doubtful(VIEW));
        say(&mut naming, OLD, "old.example");
        assert!(naming.is_doubtful(VIEW));
        // A reload.
        say(&mut naming, NEW, "old.example");
        assert!(!naming.is_doubtful(VIEW));

        // The page itself says that it is another one.
        let mut naming = at_risk();
        let text = naming.ask(VIEW);
        naming.answered(&text, Some("new.example".into()));
        assert!(naming.is_doubtful(VIEW));
    }

    #[test]
    fn a_page_inherits_what_the_one_it_replaced_had_taken_over() {
        const NEXT: u32 = 12;
        // Whether the page that is replaced answers only after that.
        for late in [false, true] {
            let mut naming = on_old_page();
            go(&mut naming, &["old.example", "old.example#a"], 1);
            go(&mut naming, &["old.example", "new.example"], 1);
            let text = naming.ask(VIEW);
            naming.is_ours(VIEW, NEW, &text);
            if !late {
                naming.answered(&text, Some("new.example".into()));
            }
            go(&mut naming, &["old.example", "new.example/next"], 1);
            if late {
                naming.answered(&text, Some("new.example".into()));
            }
            go(&mut naming, &["old.example", "old.example#a"], 0);
            say(&mut naming, NEXT, "old.example");
            assert!(naming.is_doubtful(VIEW), "{late}");
        }
    }

    #[test]
    fn pages_that_are_all_known_leave_no_doubt() {
        let mut naming = on_old_page();
        let on = ["old.example", "old.example#a", "new.example"];
        // It may have replaced a page, for all that Servo says.
        go(&mut naming, &["old.example", "old.example#a", "x", "x"], 1);
        go(&mut naming, &on, 2);
        say(&mut naming, NEW, "new.example");
        go(&mut naming, &on, 1);
        assert!(naming.is_doubtful(VIEW), "it could be the new page");
        say(&mut naming, OLD, "old.example");
        assert!(!naming.is_doubtful(VIEW));
        // Going back by no pages, as Blitz does to see where it is, changes nothing.
        let ahead = ["old.example", "old.example#a", "x", "x"];
        go(&mut naming, &ahead, 1);
        say(&mut naming, OLD, "old.example");
        go(&mut naming, &ahead, 1);
        // A new page, for which Servo reports the same as for one from the history.
        go(&mut naming, &on, 2);
        say(&mut naming, 13, "new.example");
        assert!(!naming.is_doubtful(VIEW));
        go(&mut naming, &on, 1);
        say(&mut naming, OLD, "old.example");
        // Another copy of the last page.
        go(&mut naming, &on, 2);
        say(&mut naming, 12, "new.example");
        assert!(!naming.is_doubtful(VIEW));
    }
}
