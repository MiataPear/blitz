//! Downloads filter lists and keeps them fresh on a background thread.

use std::io;
use std::sync::mpsc::{self, RecvTimeoutError};
use std::thread;
use std::time::{Duration, SystemTime};

use thiserror::Error;

use crate::list::{CompiledList, FilterList};
use crate::store::FilterStore;

/// Both lists ask to be refreshed every four days.
const REFRESH_AFTER: Duration = Duration::from_secs(4 * 24 * 60 * 60);
/// How often to look for lists that are due while Blitz stays open.
const CHECK_EVERY: Duration = Duration::from_secs(60 * 60);
/// Try again sooner when there is no older copy to protect the user meanwhile.
const RETRY_MISSING: Duration = Duration::from_secs(5 * 60);

const REQUEST_TIMEOUT: Duration = Duration::from_secs(60);
/// Several times the size of the real lists.
const MAX_LIST_BYTES: u64 = 16 * 1024 * 1024;
/// The real lists have tens of thousands of rules. Far fewer means something went wrong.
const MIN_RULES: usize = 1_000;

/// Why a list could not be refreshed. The previous copy stays in use.
#[derive(Debug, Error)]
pub enum UpdateError {
    #[error("could not download the {list} filters: {source}")]
    Download {
        list: FilterList,
        #[source]
        source: Box<ureq::Error>,
    },
    #[error("the downloaded {0} filters are not a filter list")]
    NotAList(FilterList),
    /// The new list is in use, but will be downloaded again after a restart.
    #[error("could not save the {list} filters: {source}")]
    Save {
        list: FilterList,
        #[source]
        source: io::Error,
    },
}

/// A list ready to use, or why it could not be refreshed.
pub type FilterUpdate = Result<CompiledList, UpdateError>;

/// Where lists come from.
pub trait ListSource {
    /// Get the current text of `list`.
    fn fetch(&self, list: FilterList) -> Result<String, UpdateError>;
}

/// Downloads lists from their publisher over HTTPS.
#[derive(Debug, Clone)]
pub struct HttpSource {
    agent: ureq::Agent,
}

impl Default for HttpSource {
    fn default() -> Self {
        let config = ureq::Agent::config_builder()
            .https_only(true)
            .timeout_global(Some(REQUEST_TIMEOUT))
            .user_agent(concat!("Blitz/", env!("CARGO_PKG_VERSION")))
            .build();
        Self {
            agent: config.new_agent(),
        }
    }
}

impl ListSource for HttpSource {
    fn fetch(&self, list: FilterList) -> Result<String, UpdateError> {
        self.agent
            .get(list.url())
            .call()
            .and_then(|mut response| {
                response
                    .body_mut()
                    .with_config()
                    .limit(MAX_LIST_BYTES)
                    .read_to_string()
            })
            .map_err(|source| UpdateError::Download {
                list,
                source: Box::new(source),
            })
    }
}

/// Keeps the filter lists fresh until it is dropped.
#[derive(Debug)]
pub struct FilterUpdater {
    /// Never sent on: dropping it wakes the thread and ends it.
    _stop: mpsc::Sender<()>,
}

impl FilterUpdater {
    /// Deliver saved lists right away, then download those that are missing or due.
    ///
    /// `deliver` runs on the background thread. Without a `store`, lists are kept in memory only.
    pub fn start(
        source: impl ListSource + Send + 'static,
        store: Option<FilterStore>,
        deliver: impl FnMut(FilterUpdate) + Send + 'static,
    ) -> io::Result<Self> {
        let (stop, stopped) = mpsc::channel::<()>();
        thread::Builder::new()
            .name("blitz-filters".to_string())
            .spawn(move || {
                let mut worker = Worker::new(source, store, deliver);
                worker.load_saved();
                loop {
                    let wait = worker.refresh_due(SystemTime::now());
                    if stopped.recv_timeout(wait) != Err(RecvTimeoutError::Timeout) {
                        break;
                    }
                }
            })?;
        Ok(Self { _stop: stop })
    }
}

struct Worker<S, D> {
    source: S,
    store: Option<FilterStore>,
    deliver: D,
    /// When each list was last downloaded, or `None` if there is no usable copy.
    downloaded: [Option<SystemTime>; FilterList::ALL.len()],
}

impl<S, D> Worker<S, D>
where
    S: ListSource,
    D: FnMut(FilterUpdate),
{
    const fn new(source: S, store: Option<FilterStore>, deliver: D) -> Self {
        Self {
            source,
            store,
            deliver,
            downloaded: [None; FilterList::ALL.len()],
        }
    }

    fn load_saved(&mut self) {
        let Some(store) = &self.store else {
            return;
        };
        for list in FilterList::ALL {
            if let Some((compiled, downloaded)) = store.load(list) {
                self.downloaded[list.index()] = Some(downloaded);
                (self.deliver)(Ok(compiled));
            }
        }
    }

    /// Download every list that is due and return how long to wait before looking again.
    fn refresh_due(&mut self, now: SystemTime) -> Duration {
        for list in FilterList::ALL {
            let fresh = self.downloaded[list.index()]
                // A download time in the future means the clock changed, so do not trust it.
                .and_then(|downloaded| now.duration_since(downloaded).ok())
                .is_some_and(|age| age < REFRESH_AFTER);
            if !fresh && let Err(error) = self.refresh(list, now) {
                (self.deliver)(Err(error));
            }
        }
        if self.downloaded.iter().all(Option::is_some) {
            CHECK_EVERY
        } else {
            RETRY_MISSING
        }
    }

    fn refresh(&mut self, list: FilterList, now: SystemTime) -> Result<(), UpdateError> {
        let text = self.source.fetch(list)?;
        if !is_filter_list(&text) {
            return Err(UpdateError::NotAList(list));
        }
        let compiled = CompiledList::compile(list, text.clone());
        let saved = self
            .store
            .as_ref()
            .map_or(Ok(()), |store| store.save(&text, &compiled));
        self.downloaded[list.index()] = Some(now);
        (self.deliver)(Ok(compiled));
        saved.map_err(|source| UpdateError::Save { list, source })
    }
}

/// Reject error pages and cut-off files, which would otherwise replace a working list.
fn is_filter_list(text: &str) -> bool {
    text.starts_with("[Adblock")
        && text
            .lines()
            .skip(1)
            .filter(|line| !line.is_empty() && !line.starts_with('!'))
            .nth(MIN_RULES - 1)
            .is_some()
}

#[cfg(test)]
mod tests {
    use std::cell::{Cell, RefCell};
    use std::fmt::Write;

    use super::*;
    use crate::store::tests::TempStore;
    use crate::{ContentBlocker, ResourceKind, ResourceRequest, Verdict};

    /// A valid list whose last rule blocks `domain`.
    fn list_blocking(domain: &str) -> String {
        let mut text = "[Adblock Plus 2.0]\n! Title: Test\n".to_string();
        for index in 1..MIN_RULES {
            let _ = writeln!(text, "||filler-{index}.example^");
        }
        let _ = writeln!(text, "||{domain}^");
        text
    }

    #[derive(Default)]
    struct FakeSource {
        text: RefCell<String>,
        offline: Cell<bool>,
        fetches: Cell<u32>,
    }

    impl ListSource for &FakeSource {
        fn fetch(&self, list: FilterList) -> Result<String, UpdateError> {
            self.fetches.set(self.fetches.get() + 1);
            if self.offline.get() {
                return Err(UpdateError::Download {
                    list,
                    source: Box::new(ureq::Error::HostNotFound),
                });
            }
            Ok(self.text.borrow().clone())
        }
    }

    impl FakeSource {
        fn blocking(domain: &str) -> Self {
            Self {
                text: RefCell::new(list_blocking(domain)),
                ..Self::default()
            }
        }
    }

    /// Stands in for the app: loads what arrives and counts what fails.
    #[derive(Default)]
    struct Received {
        blocker: ContentBlocker,
        lists: Cell<u32>,
        errors: Cell<u32>,
    }

    impl Received {
        fn take(&self, update: FilterUpdate) {
            match update {
                Ok(compiled) => {
                    self.blocker.load(&compiled).expect("load filters");
                    self.lists.set(self.lists.get() + 1);
                }
                Err(_) => self.errors.set(self.errors.get() + 1),
            }
        }

        fn blocks(&self, domain: &str) -> bool {
            let request = ResourceRequest {
                url: &format!("https://{domain}/x.js"),
                page_url: "https://news.example/",
                kind: ResourceKind::Script,
            };
            self.blocker.check(&request) != Verdict::Allow
        }
    }

    const DAY: Duration = Duration::from_secs(24 * 60 * 60);

    #[test]
    fn first_run_downloads_then_waits_until_the_lists_are_due() {
        let (temp, source) = (TempStore::new(), FakeSource::blocking("old.example"));
        let got = Received::default();
        let mut worker = Worker::new(&source, Some(temp.store.clone()), |u| got.take(u));
        let now = SystemTime::now();

        worker.load_saved();
        assert_eq!(got.lists.get(), 0);
        assert_eq!(worker.refresh_due(now), CHECK_EVERY);
        assert!(got.blocker.is_ready() && got.blocks("old.example"));
        assert_eq!(source.fetches.get(), 2);

        worker.refresh_due(now + 3 * DAY);
        assert_eq!(source.fetches.get(), 2, "still fresh");

        source.text.replace(list_blocking("new.example"));
        worker.refresh_due(now + 4 * DAY);
        assert_eq!(source.fetches.get(), 4);
        assert!(got.blocks("new.example") && !got.blocks("old.example"));
        assert_eq!(got.errors.get(), 0);
    }

    #[test]
    fn a_restart_uses_the_saved_lists_without_the_network() {
        let (temp, source) = (TempStore::new(), FakeSource::blocking("ads.example"));
        Worker::new(&source, Some(temp.store.clone()), |_| {}).refresh_due(SystemTime::now());

        source.offline.set(true);
        let got = Received::default();
        let mut worker = Worker::new(&source, Some(temp.store.clone()), |u| got.take(u));
        worker.load_saved();
        assert!(got.blocks("ads.example"));
        worker.refresh_due(SystemTime::now());
        assert_eq!((source.fetches.get(), got.errors.get()), (2, 0));

        // Once due, a failed refresh is reported and the old lists keep working.
        assert_eq!(worker.refresh_due(SystemTime::now() + 5 * DAY), CHECK_EVERY);
        assert_eq!(got.errors.get(), 2);
        assert!(got.blocks("ads.example"));
    }

    #[test]
    fn a_first_run_without_network_retries_soon() {
        let source = FakeSource::blocking("ads.example");
        source.offline.set(true);
        let got = Received::default();
        let mut worker = Worker::new(&source, None, |u| got.take(u));
        let now = SystemTime::now();
        assert_eq!(worker.refresh_due(now), RETRY_MISSING);
        source.offline.set(false);
        assert_eq!(worker.refresh_due(now + RETRY_MISSING), CHECK_EVERY);
        assert!(got.blocker.is_ready());
    }

    #[test]
    fn a_page_that_is_not_a_list_never_replaces_one() {
        let (temp, source) = (TempStore::new(), FakeSource::blocking("ads.example"));
        let got = Received::default();
        let mut worker = Worker::new(&source, Some(temp.store.clone()), |u| got.take(u));
        let now = SystemTime::now();
        worker.refresh_due(now);
        let good = temp.store.load(FilterList::Ads).expect("saved").0;

        for bad in [
            String::new(),
            "<!DOCTYPE html><title>Sign in to Wi-Fi</title>".to_string(),
            "[Adblock Plus 2.0]\n||cut-off.example^\n".to_string(),
        ] {
            source.text.replace(bad);
            worker.refresh_due(now + 5 * DAY);
            assert!(got.blocks("ads.example"));
            assert_eq!(temp.store.load(FilterList::Ads).expect("saved").0, good);
        }
        assert_eq!(got.errors.get(), 6);
    }

    #[test]
    fn a_clock_set_back_does_not_stop_refreshes() {
        let source = FakeSource::blocking("ads.example");
        let mut worker = Worker::new(&source, None, |_| {});
        let now = SystemTime::now();
        worker.refresh_due(now + 365 * DAY);
        worker.refresh_due(now);
        assert_eq!(source.fetches.get(), 4);
    }

    #[test]
    fn lists_still_work_when_they_cannot_be_saved() {
        let temp = TempStore::new();
        let source = FakeSource::blocking("ads.example");
        Worker::new(&source, Some(temp.store.clone()), |_| {}).refresh_due(SystemTime::now());
        // A file where the folder should be.
        let blocked =
            std::env::temp_dir().join(format!("blitz-not-a-folder-{}", std::process::id()));
        std::fs::write(&blocked, "").expect("write file");

        let got = Received::default();
        let mut worker = Worker::new(&source, Some(FilterStore::new(&blocked)), |u| got.take(u));
        assert_eq!(worker.refresh_due(SystemTime::now()), CHECK_EVERY);
        assert!(got.blocks("ads.example"));
        assert_eq!(got.errors.get(), 2);
        std::fs::remove_file(blocked).expect("clean up");
    }

    #[test]
    fn dropping_the_updater_ends_its_thread() {
        struct Once;
        impl ListSource for Once {
            fn fetch(&self, _: FilterList) -> Result<String, UpdateError> {
                Ok(list_blocking("ads.example"))
            }
        }
        let (sender, receiver) = mpsc::channel();
        let updater = FilterUpdater::start(Once, None, move |update| {
            let _ = sender.send(update.is_ok());
        })
        .expect("start");
        assert_eq!(receiver.recv(), Ok(true));
        assert_eq!(receiver.recv(), Ok(true));
        drop(updater);
        // The channel closes only when the thread drops its sender.
        assert_eq!(
            receiver.recv_timeout(Duration::from_secs(10)),
            Err(RecvTimeoutError::Disconnected)
        );
    }
}
