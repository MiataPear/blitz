use std::io::{BufRead, BufReader, Write};
use std::net::TcpListener;
use std::sync::{
    Arc, Mutex,
    atomic::{AtomicBool, Ordering},
};
use std::thread;
use std::time::{Duration, Instant};

use blitz_adblock::{CompiledList, FilterList};
use blitz_config::BlitzConfig;

struct LocalSite {
    url: String,
    paths: Arc<Mutex<Vec<String>>>,
    stop: Arc<AtomicBool>,
    worker: Option<thread::JoinHandle<()>>,
}

impl LocalSite {
    fn start() -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        listener.set_nonblocking(true).unwrap();
        let url = format!("http://{}/", listener.local_addr().unwrap());
        let paths = Arc::new(Mutex::new(Vec::new()));
        let stop = Arc::new(AtomicBool::new(false));
        let seen = Arc::clone(&paths);
        let stopped = Arc::clone(&stop);
        let worker = thread::spawn(move || {
            while !stopped.load(Ordering::Relaxed) {
                let Ok((mut stream, _)) = listener.accept() else {
                    thread::sleep(Duration::from_millis(5));
                    continue;
                };
                // macOS sockets inherit the listener's non-blocking mode, which would drop a
                // connection whose request has not arrived yet.
                stream.set_nonblocking(false).unwrap();
                stream
                    .set_read_timeout(Some(Duration::from_secs(2)))
                    .unwrap();
                let mut reader = BufReader::new(stream.try_clone().unwrap());
                let mut request = String::new();
                if reader.read_line(&mut request).unwrap_or(0) == 0 {
                    continue;
                }
                let mut header = String::new();
                loop {
                    header.clear();
                    if reader.read_line(&mut header).unwrap_or(0) == 0 || header == "\r\n" {
                        break;
                    }
                }
                let path = request.split_whitespace().nth(1).unwrap_or("/").to_string();
                seen.lock().unwrap().push(path.clone());
                let (kind, body) = match path.as_str() {
                    "/" => (
                        "text/html",
                        r#"<!doctype html><meta charset="utf-8">
                        <script src="/same-site.js"></script><script src="/blocked.js"></script>
                        <img src="/blocked.png"><iframe src="/blocked-frame"></iframe>
                        <script>new Worker('/worker.js');</script>"#,
                    ),
                    "/worker.js" => (
                        "text/javascript",
                        "fetch('/blocked-fetch').catch(() => {}).then(() => fetch('/worker-done'));",
                    ),
                    "/blocked-frame" => ("text/html", "<!doctype html><p>frame</p>"),
                    _ => ("text/javascript", "/* resource reached the server */"),
                };
                let response = format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: {kind}\r\nContent-Length: {}\r\nReferrer-Policy: no-referrer\r\nCache-Control: no-store\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                );
                let _ = stream.write_all(response.as_bytes());
            }
        });
        Self {
            url,
            paths,
            stop,
            worker: Some(worker),
        }
    }

    fn saw(&self, path: &str) -> bool {
        self.times(path) > 0
    }

    fn times(&self, path: &str) -> usize {
        let paths = self.paths.lock().unwrap();
        paths.iter().filter(|seen| *seen == path).count()
    }
}

impl Drop for LocalSite {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        let _ = self.worker.take().unwrap().join();
    }
}

#[derive(Clone)]
struct TestWaker;

impl EventLoopWaker for TestWaker {
    fn clone_box(&self) -> Box<dyn EventLoopWaker> {
        Box::new(self.clone())
    }
    fn wake(&self) {}
}

fn spin_until(servo: &Servo, site: &LocalSite, condition: impl Fn() -> bool) {
    let deadline = Instant::now() + Duration::from_secs(20);
    while !condition() {
        assert!(
            Instant::now() < deadline,
            "Servo did not finish the local request fixture; the server saw {:?}",
            site.paths.lock().unwrap()
        );
        servo.spin_event_loop();
        thread::sleep(Duration::from_millis(5));
    }
}

#[test]
#[ignore = "requires a local display/GL connection; run explicitly with --ignored"]
fn servo_cancels_ads_before_the_server_receives_them_and_pause_restores_loads() {
    ensure_crypto_provider();
    let site = LocalSite::start();
    let mut config = BlitzConfig::default();
    config.security.https_first = false;
    let servo = ServoBuilder::default()
        .opts(build_low_ram_opts())
        .preferences(build_low_ram_preferences(EngineConfig::from(&config)))
        .event_loop_waker(Box::new(TestWaker))
        .build();
    let shared = Rc::new(SharedState::new());
    let blocker = Rc::new(ContentBlocker::default());
    blocker
        .load(&CompiledList::compile(
            FilterList::Ads,
            "/blocked.js$script\n/blocked.png$image\n/blocked-frame$subdocument\n/blocked-fetch$xmlhttprequest"
                .into(),
        ))
        .unwrap();
    blocker
        .load(&CompiledList::compile(
            FilterList::Trackers,
            "/same-site.js$third-party".into(),
        ))
        .unwrap();
    *shared.blocker.borrow_mut() = Rc::clone(&blocker);
    let delegate = Rc::new(BlitzWebViewDelegate {
        shared,
        on_frame_ready: Rc::new(|| {}),
    });
    servo.set_delegate(Rc::clone(&delegate) as Rc<dyn ServoDelegate>);
    let rendering =
        Rc::new(servo::SoftwareRenderingContext::new(dpi::PhysicalSize::new(320, 240)).unwrap());
    let webview = WebViewBuilder::new(&servo, rendering)
        .url(Url::parse(&site.url).unwrap())
        .delegate(delegate)
        .build();
    let blocked_paths = [
        "/blocked.js",
        "/blocked.png",
        "/blocked-frame",
        "/blocked-fetch",
    ];
    spin_until(&servo, &site, || {
        site.saw("/worker-done") && blocker.blocked(FilterList::Ads) >= 4
    });
    assert!(
        site.saw("/same-site.js"),
        "no-referrer must not make same-site resources third-party"
    );
    for path in blocked_paths {
        assert!(
            !site.saw(path),
            "blocked request reached the server: {path}"
        );
    }
    assert_eq!(blocker.blocked(FilterList::Trackers), 0);
    assert_eq!(
        blocker.blocked(FilterList::Ads),
        4,
        "a prefetched resource must be counted once"
    );
    blocker.set_paused(true);
    webview.reload();
    spin_until(&servo, &site, || {
        site.times("/worker-done") == 2 && blocked_paths.iter().all(|path| site.saw(path))
    });
    assert_eq!(
        blocker.blocked(FilterList::Ads),
        4,
        "paused requests must not increment counters"
    );
    blocker.set_paused(false);
    webview.reload();
    spin_until(&servo, &site, || {
        site.times("/worker-done") == 3 && blocker.blocked(FilterList::Ads) >= 8
    });
    assert_eq!(
        blocker.blocked(FilterList::Ads),
        8,
        "a new page load must be counted again"
    );
    drop(webview);
    drop(servo);
}
