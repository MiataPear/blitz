//! Which site a pop-up is from.
//!
//! Servo names the document that asks only by a number, and says apart from that, over another
//! channel, when a page takes the place of another. An old page can go on asking for as long as it
//! likes after that, and a new page can ask before it is known. So the time at which a pop-up comes
//! says nothing about whose it is.
//!
//! Blitz finds out by asking first. It has the page of a WebView raise a pop-up with a text that
//! nobody can guess, which ties the number of that document to the question. Servo gives the question
//! to the page that is in place, and its result comes over the same channel as the news of another
//! page, in order. So if no other site was reported between the question and its result, that
//! document is of the site that Blitz shows. How slow a page is makes no difference. The most a page
//! can do is not to answer, and then its pop-ups have no name.

use std::collections::HashMap;
use std::collections::hash_map::RandomState;
use std::hash::{BuildHasher, Hash};

/// How many documents of a WebView keep their name. Only the last is in place, but those before it
/// can be woken up again.
const MAX_NAMED: usize = 8;

/// How many questions wait for their result. A page that went away never gives one.
const MAX_ASKED: usize = 256;

/// What a WebView shows.
struct Place<D> {
    site: Option<String>,
    /// How often it got another site.
    moves: u64,
    /// Documents that are known to be of this site.
    named: Vec<D>,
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
        self.show(view, None);
    }

    /// A page started. It may be in place already, or not yet.
    pub fn started(&mut self, view: V) {
        note(&mut self.starting, view);
        note(&mut self.unasked, view);
    }

    /// A WebView shows a page of `site`. Returns whether it was of another site before. `back` if it
    /// went to an earlier page, which doesn't start again.
    pub fn arrived(&mut self, view: V, site: Option<String>, back: bool) -> bool {
        let started = self.starting.iter().position(|one| *one == view);
        if let Some(at) = started {
            self.starting.swap_remove(at);
        }
        let Some(place) = self.places.get_mut(&view) else {
            self.show(view, site);
            return false;
        };
        let moved = place.site != site;
        if moved {
            place.site = site;
            place.moves += 1;
            place.named.clear();
        }
        if moved || back || started.is_some() {
            note(&mut self.unasked, view);
        }
        moved
    }

    fn show(&mut self, view: V, site: Option<String>) {
        let place = Place {
            site,
            moves: 0,
            named: Vec::new(),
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
        let text = format!("{:016x}{:016x}", half(0), half(1));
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

    /// The result of a question is there. Returns the document if its site is known now.
    pub fn answered(&mut self, text: &str) -> Option<D> {
        let at = self.asked.iter().position(|one| one.text == text)?;
        let question = self.asked.remove(at);
        let place = self.places.get_mut(&question.view)?;
        if question.moves != Some(place.moves) {
            return None;
        }
        let document = question.by?;
        place.named.retain(|one| *one != document);
        if place.named.len() >= MAX_NAMED {
            place.named.remove(0);
        }
        place.named.push(document);
        Some(document)
    }

    /// Whether a document raised what Blitz asked for, and only the result is still to come.
    pub fn is_almost_named(&self, document: D) -> bool {
        self.asked.iter().any(|one| one.by == Some(document))
    }

    /// Whether a document is known to be of the site that its WebView shows.
    pub fn is_named(&self, view: V, document: D) -> bool {
        self.places
            .get(&view)
            .is_some_and(|place| place.named.contains(&document))
    }

    /// The site to name for what a document asks. `None` if it is not certain or has no host.
    pub fn site_of(&self, view: V, document: D) -> Option<&str> {
        let place = self.places.get(&view)?;
        let site = place.site.as_deref()?;
        place.named.contains(&document).then_some(site)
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

    /// A WebView in which the page `OLD` is known to be of "old.example".
    fn on_old_page() -> Naming<u8, u32> {
        let mut naming = Naming::default();
        naming.started(VIEW);
        assert!(!naming.arrived(VIEW, Some("old.example".into()), false));
        assert!(naming.is_unasked(VIEW));
        assert!(!naming.is_unasked(VIEW));
        let text = naming.ask(VIEW);
        assert!(naming.is_ours(VIEW, OLD, &text));
        assert_eq!(naming.site_of(VIEW, OLD), None, "the result can still fail");
        assert!(naming.is_almost_named(OLD));
        assert_eq!(naming.answered(&text), Some(OLD));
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
        assert!(naming.arrived(VIEW, Some("new.example".into()), false));
        assert_eq!(naming.answered(&text), None);
        assert_eq!(naming.site_of(VIEW, NEW), None);

        assert!(naming.is_unasked(VIEW));
        let text = naming.ask(VIEW);
        assert!(naming.is_ours(VIEW, NEW, &text));
        assert_eq!(naming.answered(&text), Some(NEW));
        assert_eq!(naming.site_of(VIEW, NEW), Some("new.example"));
    }

    #[test]
    fn an_old_page_never_has_the_name_of_the_new_one() {
        let mut naming = on_old_page();
        // It answers a question from before only after another page took over.
        let late = naming.ask(VIEW);
        assert!(naming.arrived(VIEW, Some("new.example".into()), false));
        assert_eq!(naming.site_of(VIEW, OLD), None);
        assert!(naming.is_ours(VIEW, OLD, &late));
        assert_eq!(naming.answered(&late), None);
        assert_eq!(naming.site_of(VIEW, OLD), None);
        // Not even if the first site is back by then.
        let late = naming.ask(VIEW);
        assert!(naming.is_ours(VIEW, NEW, &late));
        assert!(naming.arrived(VIEW, Some("old.example".into()), true));
        assert!(naming.arrived(VIEW, Some("new.example".into()), true));
        assert_eq!(naming.answered(&late), None);
        assert_eq!(naming.site_of(VIEW, NEW), None);
    }

    #[test]
    fn only_what_blitz_asked_for_counts() {
        let mut naming = on_old_page();
        let text = naming.ask(VIEW);
        assert!(!naming.is_ours(VIEW, NEW, "a guess"));
        assert!(!naming.is_ours(VIEW + 1, NEW, &text), "another WebView");
        // A page that raises nothing has no name.
        assert_eq!(naming.answered(&text), None);
        assert!(!naming.is_ours(VIEW, NEW, &text), "it is over");
        assert_ne!(naming.ask(VIEW), text);
    }

    #[test]
    fn a_first_page_shows_before_it_has_a_place() {
        let mut naming = Naming::<u8, u32>::default();
        naming.started(VIEW);
        let text = naming.ask(VIEW);
        assert!(naming.is_ours(VIEW, NEW, &text));
        assert!(!naming.arrived(VIEW, Some("new.example".into()), false));
        // The question can have come before this page.
        assert_eq!(naming.answered(&text), None);
        assert!(naming.is_unasked(VIEW));
    }
}
