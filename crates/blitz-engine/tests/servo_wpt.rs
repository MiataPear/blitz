//! The official browser tests for container queries, in a real, windowless Servo.
//!
//! `tests/wpt/expected-failures.txt` lists what is known to fail. Anything else that fails is an
//! error, and so is a listed test that passes.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write as _;
use std::io::{BufRead as _, BufReader, Write as _};
use std::net::{TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::thread;
use std::time::{Duration, Instant};
use std::{env, fs};

use blitz_core::TabId;
use blitz_engine::servo::{EventLoopWaker, RenderingContext, SoftwareRenderingContext};
use blitz_engine::{
    EngineConfig, EngineEvent, IsolationMode, ServoEngine, ViewportRect, WebEngine, dpi,
};

const TAB: TabId = TabId(1);
const PATIENCE: Duration = Duration::from_secs(20);
const FOLDER: &str = "css/css-conditional/container-queries";
const VIEW: ViewportRect = ViewportRect {
    x: 0,
    y: 0,
    width: 800,
    height: 600,
};

/// Takes the place of `testharnessreport.js`: puts the failed tests, a line each, into the title.
/// `0` is a pass there.
const REPORT: &str = r"
    setup({ output: false });
    add_completion_callback((tests, harness) => {
        const flat = text => String(text).replace(/\s+/g, ' ').trim();
        const failed = tests.filter(test => test.status !== 0)
            .map(test => flat(test.name) + '\t' + flat(test.message));
        if (harness.status !== 0) failed.push('the page itself\t' + flat(harness.message));
        document.title = '=' + JSON.stringify([tests.length, ...failed]);
    });
";

struct NoWaker;

impl EventLoopWaker for NoWaker {
    fn clone_box(&self) -> Box<dyn EventLoopWaker> {
        Box::new(Self)
    }

    fn wake(&self) {}
}

fn folder() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/wpt")
}

fn has_ending(name: &str, ending: &str) -> bool {
    Path::new(name)
        .extension()
        .is_some_and(|found| found == ending)
}

/// Serve the files, and return the address.
fn serve() -> String {
    // Browsers refuse a few ports, the highest of which is 10080. Asking for any port can give those.
    let listener = (20_000..30_000)
        .find_map(|port| TcpListener::bind(("127.0.0.1", port)).ok())
        .expect("a free port");
    let address = format!("http://{}", listener.local_addr().expect("an address"));
    thread::spawn(move || {
        for stream in listener.incoming().flatten() {
            thread::spawn(move || reply(stream));
        }
    });
    address
}

fn reply(mut stream: TcpStream) {
    let mut lines = BufReader::new(&stream).lines().map_while(Result::ok);
    let request = lines.next().unwrap_or_default();
    lines.take_while(|line| !line.is_empty()).for_each(drop);
    let path = request.split(' ').nth(1).unwrap_or_default();
    let body = if path == "/resources/testharnessreport.js" {
        Some(REPORT.as_bytes().to_vec())
    } else {
        fs::read(folder().join(path.trim_start_matches('/'))).ok()
    };
    let status = if body.is_some() {
        "200 OK"
    } else {
        "404 Not Found"
    };
    let kind = if has_ending(path, "js") {
        "text/javascript"
    } else {
        "text/html"
    };
    let body = body.unwrap_or_default();
    let _ = write!(
        stream,
        "HTTP/1.1 {status}\r\nContent-Type: {kind}; charset=utf-8\r\nContent-Length: {}\r\n\
         Connection: close\r\n\r\n",
        body.len()
    );
    let _ = stream.write_all(&body);
}

/// How many tests the page has, and the name and message of those that failed.
fn run(engine: &mut ServoEngine, address: &str) -> (u64, BTreeMap<String, String>) {
    engine
        .create_webview(TAB, address, VIEW)
        .expect("a web view");
    let started = Instant::now();
    let mut found = None;
    while found.is_none() && started.elapsed() < PATIENCE {
        engine.spin_event_loop();
        let _ = engine.paint_active();
        found = engine
            .drain_events()
            .into_iter()
            .find_map(|event| match event {
                EngineEvent::TitleChanged { title, .. } => {
                    serde_json::from_str::<Vec<serde_json::Value>>(title.strip_prefix('=')?).ok()
                }
                _ => None,
            });
        thread::sleep(Duration::from_millis(2));
    }
    engine.destroy_webview(TAB);
    let Some(found) = found else {
        let silence = ("the page itself".to_string(), "no answer".to_string());
        return (0, BTreeMap::from([silence]));
    };
    let failed = found[1..]
        .iter()
        .filter_map(|line| line.as_str()?.split_once('\t'))
        .map(|(name, message)| (name.to_string(), message.to_string()))
        .collect();
    (found[0].as_u64().unwrap_or(0), failed)
}

#[test]
#[ignore = "starts Servo"]
fn official_tests_pass() {
    // To look into single files: a part of their names.
    let only = env::var("BLITZ_WPT").unwrap_or_default();
    let list = fs::read_to_string(folder().join("expected-failures.txt")).expect("the list");
    let mut listed: BTreeSet<(String, String)> = list
        .lines()
        .filter(|line| !line.is_empty() && !line.starts_with('#'))
        .map(|line| {
            let (file, rest) = line.split_once(" | ").expect("file | test | reason");
            let (name, _reason) = rest.rsplit_once(" | ").expect("file | test | reason");
            (file.to_string(), name.to_string())
        })
        .filter(|(file, _)| file.contains(&only))
        .collect();

    let mut files: Vec<String> = fs::read_dir(folder().join(FOLDER))
        .expect("the tests")
        .flatten()
        .filter_map(|entry| entry.file_name().into_string().ok())
        .filter(|name| has_ending(name, "html") && name.contains(&only))
        .collect();
    files.sort();
    assert!(!files.is_empty(), "no such tests");

    let size = dpi::PhysicalSize::new(VIEW.width, VIEW.height);
    let context: Rc<dyn RenderingContext> =
        Rc::new(SoftwareRenderingContext::new(size).expect("a software renderer"));
    let config = EngineConfig {
        isolation: IsolationMode::SingleProcess,
        enable_sandbox: false,
        https_first: false,
        http_disk_cache_path: None,
    };
    let mut engine = ServoEngine::headless(config, context, Box::new(NoWaker));
    let address = serve();
    let (mut total, mut known, mut wrong) = (0, 0, String::new());
    for file in &files {
        let (count, failed) = run(&mut engine, &format!("{address}/{FOLDER}/{file}"));
        println!("{file}: {} of {count} failed", failed.len());
        total += count;
        for (name, message) in failed {
            if listed.remove(&(file.clone(), name.clone())) {
                known += 1;
            } else {
                let _ = writeln!(wrong, "FAILED {file} | {name} | {message}");
            }
        }
    }
    for (file, name) in &listed {
        let _ = writeln!(wrong, "PASSES {file} | {name}");
    }
    println!("{total} tests, {known} of them known to fail");
    assert!(wrong.is_empty(), "\n{wrong}");
}
