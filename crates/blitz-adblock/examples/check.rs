//! Shows what the real filter lists would block.
//!
//! `cargo run --release -p blitz-adblock --example check [-- <url> [page-url] [kind]]`

use std::error::Error;
use std::sync::mpsc;
use std::time::Instant;

use blitz_adblock::{
    ContentBlocker, FilterStore, FilterUpdater, HttpSource, ResourceKind, ResourceRequest, Verdict,
};

const PAGE: &str = "https://www.example-news.com/story";

const SAMPLES: [(&str, ResourceKind); 10] = [
    (
        "https://pagead2.googlesyndication.com/pagead/js/adsbygoogle.js",
        ResourceKind::Script,
    ),
    (
        "https://securepubads.g.doubleclick.net/tag/js/gpt.js",
        ResourceKind::Script,
    ),
    ("https://ib.adnxs.com/ut/v3/prebid", ResourceKind::Fetch),
    (
        "https://www.google-analytics.com/analytics.js",
        ResourceKind::Script,
    ),
    (
        "https://connect.facebook.net/en_US/fbevents.js",
        ResourceKind::Script,
    ),
    (
        "https://static.hotjar.com/c/hotjar-1.js",
        ResourceKind::Script,
    ),
    ("https://www.example-news.com/app.js", ResourceKind::Script),
    (
        "https://code.jquery.com/jquery-3.7.1.min.js",
        ResourceKind::Script,
    ),
    (
        "https://fonts.gstatic.com/s/inter/v13/a.woff2",
        ResourceKind::Font,
    ),
    (
        "https://upload.wikimedia.org/wikipedia/commons/a/a9/Example.jpg",
        ResourceKind::Image,
    ),
];

fn main() -> Result<(), Box<dyn Error>> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let blocker = ContentBlocker::default();
    let store = FilterStore::new(std::env::temp_dir().join("blitz-filters"));
    let (sender, updates) = mpsc::channel();
    let started = Instant::now();
    let _updater = FilterUpdater::start(HttpSource::default(), Some(store), move |update| {
        let _ = sender.send(update);
    })?;
    while !blocker.is_ready() {
        let compiled = updates.recv()??;
        let received = Instant::now();
        blocker.load(&compiled)?;
        println!("{compiled:?} loaded in {:?}", received.elapsed());
    }
    println!("Ready after {:?}\n", started.elapsed());

    if let Some(url) = args.first() {
        let page = args.get(1).map_or(PAGE, String::as_str);
        let kind = args
            .get(2)
            .map_or(Ok(ResourceKind::Script), |name| kind(name))?;
        report(&blocker, url, page, kind);
    } else {
        for (url, kind) in SAMPLES {
            report(&blocker, url, PAGE, kind);
        }
    }
    Ok(())
}

fn report(blocker: &ContentBlocker, url: &str, page_url: &str, kind: ResourceKind) {
    let request = ResourceRequest {
        url,
        page_url,
        kind,
    };
    let started = Instant::now();
    let verdict = match blocker.check(&request) {
        Verdict::Allow => "allow".to_string(),
        Verdict::Block(list) => format!("BLOCK {list}"),
    };
    let micros = started.elapsed().as_micros();
    println!("{verdict:<14} {micros:>4} us  {url}");
}

fn kind(name: &str) -> Result<ResourceKind, String> {
    Ok(match name {
        "document" => ResourceKind::Document,
        "subdocument" => ResourceKind::Subdocument,
        "script" => ResourceKind::Script,
        "stylesheet" => ResourceKind::Stylesheet,
        "image" => ResourceKind::Image,
        "font" => ResourceKind::Font,
        "media" => ResourceKind::Media,
        "object" => ResourceKind::Object,
        "fetch" => ResourceKind::Fetch,
        "websocket" => ResourceKind::WebSocket,
        "ping" => ResourceKind::Ping,
        "other" => ResourceKind::Other,
        _ => return Err(format!("unknown kind '{name}'")),
    })
}
