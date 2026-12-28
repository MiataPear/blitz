//! Zero-dependency interactive local Web Demo and CLI REPL for the Blitz Core Backend.
//!
//! Runs against the live [`BrowserController`], SQLite [`Storage`], [`TabManager`],
//! [`BoundedCache`], and [`MockEngine`] without pulling any GUI/web framework crates.

use std::collections::VecDeque;
use std::fmt::Write as _;
use std::io::{self, BufRead, BufReader, Write};
use std::net::{TcpListener, TcpStream};
use std::time::{SystemTime, UNIX_EPOCH};

use blitz_config::BlitzConfig;
use blitz_core::TabId;
use blitz_engine::{EngineConfig, MockEngine};
use blitz_runtime::{BrowserCommand, BrowserController, BrowserEvent};
use blitz_storage::Storage;

const DEMO_HTML: &str = include_str!("demo_ui.html");
const MAX_LOG_LINES: usize = 30;

struct DemoState {
    controller: BrowserController<MockEngine>,
    clock_offset_secs: u64,
    cache_seq: u64,
    events: VecDeque<String>,
    last_scroll_y: f32,
}

impl DemoState {
    fn new() -> Self {
        let config = BlitzConfig::default();
        let storage = Storage::open_in_memory().expect("initialize in-memory sqlite");
        let engine = MockEngine::new(EngineConfig::from(&config.security));
        let mut controller = BrowserController::new(config.clone(), storage, engine);

        let now = unix_now_secs();
        let _ = controller.dispatch(
            BrowserCommand::OpenTab {
                url: config.general.homepage.clone(),
                title: Some("Servo Engine".to_string()),
                activate: true,
            },
            now,
        );
        let _ = controller.dispatch(
            BrowserCommand::OpenTab {
                url: "https://doc.rust-lang.org".to_string(),
                title: Some("Rust Docs".to_string()),
                activate: false,
            },
            now + 1,
        );
        let _ = controller.dispatch(
            BrowserCommand::OpenTab {
                url: "https://github.com/MiataPear/blitz".to_string(),
                title: Some("MiataPear/blitz".to_string()),
                activate: false,
            },
            now + 2,
        );

        let mut state = Self {
            controller,
            clock_offset_secs: 0,
            cache_seq: 0,
            events: VecDeque::with_capacity(MAX_LOG_LINES),
            last_scroll_y: 0.0,
        };
        state.push_log("Blitz Core Backend initialized (1 active tab, 2 lazy tabs, SQLite WAL)");
        state
    }

    fn now(&self) -> u64 {
        unix_now_secs().saturating_add(self.clock_offset_secs)
    }

    fn push_log(&mut self, msg: impl Into<String>) {
        if self.events.len() >= MAX_LOG_LINES {
            self.events.pop_back();
        }
        self.events.push_front(msg.into());
    }

    fn dispatch_and_log(&mut self, cmd: BrowserCommand) {
        let now = self.now();
        match self.controller.dispatch(cmd, now) {
            Ok(events) => {
                for ev in events {
                    if let BrowserEvent::TabActivated {
                        restored_scroll_y, ..
                    } = ev
                    {
                        self.last_scroll_y = restored_scroll_y;
                    }
                    self.push_log(format!("{ev:?}"));
                }
            }
            Err(err) => self.push_log(format!("Error: {err}")),
        }
    }

    fn simulate_restart(&mut self) {
        let saved = match self.controller.saved_session_tabs() {
            Ok(tabs) => tabs,
            Err(err) => {
                self.push_log(format!("Restart error: {err}"));
                return;
            }
        };
        let bookmarks = self.controller.list_bookmarks().unwrap_or_default();
        let history = self.controller.recent_history(50).unwrap_or_default();

        let mut fresh_storage = Storage::open_in_memory().expect("fresh sqlite");
        if let Err(err) = fresh_storage.save_session_tabs(&saved) {
            self.push_log(format!("Session seed error: {err}"));
            return;
        }
        for bm in bookmarks {
            let _ = fresh_storage.upsert_bookmark(&bm.url, &bm.title, &bm.folder, bm.created_at);
        }
        for row in history {
            let _ = fresh_storage.record_visit(&row.url, &row.title, row.visited_at);
        }

        let config = self.controller.config().clone();
        let engine = MockEngine::new(EngineConfig::from(&config.security));
        self.controller = BrowserController::new(config, fresh_storage, engine);
        let now = self.now();
        match self.controller.restore_session(now) {
            Ok(count) => {
                self.push_log(format!(
                    "Simulated restart: restored {count} tab(s) lazily (1 active, rest Unloaded)"
                ));
            }
            Err(err) => self.push_log(format!("Restore error: {err}")),
        }
    }

    fn to_json(&self, history_query: &str) -> String {
        let snap = self.controller.snapshot();
        let bookmarks = self.controller.list_bookmarks().unwrap_or_default();
        let history = if history_query.trim().is_empty() {
            self.controller.recent_history(20).unwrap_or_default()
        } else {
            self.controller
                .search_history(history_query.trim(), 20)
                .unwrap_or_default()
        };

        let mut out = String::with_capacity(2048);
        out.push('{');
        let _ = write!(
            out,
            "\"active_tab\":{},\"active_url\":{},\"active_scroll_y\":{:.1},\"live_tab_count\":{},\"live_webview_count\":{},\"engine_backend\":{},\"isolation_mode\":{},\"cache_entries\":{},\"cache_bytes\":{},\"cache_max_bytes\":{},",
            snap.active_tab
                .map_or_else(|| "null".to_string(), |id| id.0.to_string()),
            json_str(&snap.active_url),
            self.last_scroll_y,
            snap.live_tab_count,
            snap.live_webview_count,
            json_str(snap.engine_backend),
            json_str(&format!("{:?}", snap.isolation_mode)),
            snap.cache_entries,
            snap.cache_bytes,
            snap.cache_max_bytes,
        );

        out.push_str("\"tabs\":[");
        for (idx, tab) in snap.tabs.iter().enumerate() {
            if idx > 0 {
                out.push(',');
            }
            let _ = write!(
                out,
                "{{\"id\":{},\"url\":{},\"title\":{},\"state\":{},\"pinned\":{},\"can_go_back\":{},\"can_go_forward\":{}}}",
                tab.id.0,
                json_str(&tab.url),
                json_str(&tab.title),
                json_str(&format!("{:?}", tab.state)),
                tab.pinned,
                tab.can_go_back,
                tab.can_go_forward,
            );
        }
        out.push_str("],\"bookmarks\":[");
        for (idx, bm) in bookmarks.iter().enumerate() {
            if idx > 0 {
                out.push(',');
            }
            let _ = write!(
                out,
                "{{\"url\":{},\"title\":{},\"folder\":{}}}",
                json_str(&bm.url),
                json_str(&bm.title),
                json_str(&bm.folder),
            );
        }
        out.push_str("],\"history\":[");
        for (idx, entry) in history.iter().enumerate() {
            if idx > 0 {
                out.push(',');
            }
            let _ = write!(
                out,
                "{{\"url\":{},\"title\":{},\"visit_count\":{}}}",
                json_str(&entry.url),
                json_str(&entry.title),
                entry.visit_count,
            );
        }
        out.push_str("],\"events\":[");
        for (idx, ev) in self.events.iter().enumerate() {
            if idx > 0 {
                out.push(',');
            }
            out.push_str(&json_str(ev));
        }
        out.push_str("]}");
        out
    }
}

/// Start the interactive local Web Demo server bound to `127.0.0.1:<port>`.
pub fn run_web_demo(port: u16) -> io::Result<()> {
    let addr = format!("127.0.0.1:{port}");
    let listener = TcpListener::bind(&addr)?;
    println!("Blitz Core Backend interactive demo running at http://{addr}");
    println!("Press Ctrl+C to stop.");

    let mut state = DemoState::new();
    for mut stream in listener.incoming().flatten() {
        handle_http_connection(&mut stream, &mut state);
    }
    Ok(())
}

/// Interactive terminal REPL for testing `BrowserController` directly in the shell.
pub fn run_cli_repl() {
    let mut state = DemoState::new();
    println!("Blitz Core Backend interactive CLI (type 'help' for commands, 'quit' to exit)");
    print_cli_tabs(&state);

    let stdin = io::stdin();
    let mut stdout = io::stdout();
    for line in stdin.lock().lines() {
        let Ok(raw) = line else { break };
        let trimmed = raw.trim();
        if trimmed.is_empty() {
            let _ = write!(stdout, "blitz> ");
            let _ = stdout.flush();
            continue;
        }
        if !handle_cli_line(&mut state, trimmed) {
            break;
        }
        let _ = write!(stdout, "blitz> ");
        let _ = stdout.flush();
    }
}

fn handle_cli_line(state: &mut DemoState, line: &str) -> bool {
    let mut parts = line.splitn(2, char::is_whitespace);
    let cmd = parts.next().unwrap_or("");
    let arg = parts.next().unwrap_or("").trim();

    match cmd {
        "quit" | "exit" | "q" => return false,
        "help" | "?" => {
            println!("Commands: tabs | open <url> | lazy <url> | switch <id> | close <id>");
            println!(
                "          go <url/query> | back | forward | bookmark | hibernate | save | restart | quit"
            );
        }
        "tabs" => print_cli_tabs(state),
        "open" => {
            state.dispatch_and_log(BrowserCommand::OpenTab {
                url: arg.to_string(),
                title: None,
                activate: true,
            });
            print_cli_tabs(state);
        }
        "lazy" => {
            state.dispatch_and_log(BrowserCommand::OpenTab {
                url: arg.to_string(),
                title: None,
                activate: false,
            });
            print_cli_tabs(state);
        }
        "switch" => {
            if let Ok(id) = arg.parse::<u64>() {
                state.dispatch_and_log(BrowserCommand::ActivateTab(TabId(id)));
            }
            print_cli_tabs(state);
        }
        "close" => {
            if let Ok(id) = arg.parse::<u64>() {
                state.dispatch_and_log(BrowserCommand::CloseTab(TabId(id)));
            }
            print_cli_tabs(state);
        }
        "go" => {
            if let Some(id) = state.controller.snapshot().active_tab {
                state.dispatch_and_log(BrowserCommand::Navigate {
                    tab_id: id,
                    input: arg.to_string(),
                });
            }
            print_cli_tabs(state);
        }
        "back" => {
            if let Some(id) = state.controller.snapshot().active_tab {
                state.dispatch_and_log(BrowserCommand::GoBack(id));
            }
            print_cli_tabs(state);
        }
        "forward" => {
            if let Some(id) = state.controller.snapshot().active_tab {
                state.dispatch_and_log(BrowserCommand::GoForward(id));
            }
            print_cli_tabs(state);
        }
        "bookmark" => {
            let url = state.controller.snapshot().active_url;
            state.dispatch_and_log(BrowserCommand::ToggleBookmark {
                title: url.clone(),
                url,
                folder: "default".to_string(),
            });
        }
        "hibernate" => {
            state.clock_offset_secs += 360;
            state.dispatch_and_log(BrowserCommand::TickHibernation);
            print_cli_tabs(state);
        }
        "save" => state.dispatch_and_log(BrowserCommand::SaveSession),
        "restart" => {
            state.simulate_restart();
            print_cli_tabs(state);
        }
        other => println!("Unknown command '{other}'. Type 'help'."),
    }
    true
}

fn print_cli_tabs(state: &DemoState) {
    let snap = state.controller.snapshot();
    println!(
        "Tabs ({} total, {} live, {} webviews):",
        snap.tabs.len(),
        snap.live_tab_count,
        snap.live_webview_count
    );
    for tab in snap.tabs {
        let marker = if snap.active_tab == Some(tab.id) {
            "*"
        } else {
            " "
        };
        println!(
            "  {marker} [{}] {:?}  {} ({})",
            tab.id.0, tab.state, tab.title, tab.url
        );
    }
}

fn handle_http_connection(stream: &mut TcpStream, state: &mut DemoState) {
    let mut reader = BufReader::new(&*stream);
    let mut request_line = String::new();
    if reader.read_line(&mut request_line).is_err() {
        return;
    }

    let mut parts = request_line.split_whitespace();
    let method = parts.next().unwrap_or("GET");
    let raw_target = parts.next().unwrap_or("/");
    let (path, query) = raw_target.split_once('?').unwrap_or((raw_target, ""));

    // Drain HTTP request headers.
    loop {
        let mut header_line = String::new();
        if reader.read_line(&mut header_line).is_err() || header_line.trim().is_empty() {
            break;
        }
    }

    if method == "GET" && path == "/" {
        write_response(stream, "200 OK", "text/html; charset=utf-8", DEMO_HTML);
        return;
    }

    let history_query = query_param(query, "q").unwrap_or_default();
    if method == "POST" {
        apply_api_action(state, path, query);
    }

    if path.starts_with("/api/") {
        let body = state.to_json(&history_query);
        write_response(stream, "200 OK", "application/json", &body);
    } else {
        write_response(stream, "404 Not Found", "text/plain", "Not Found");
    }
}

fn apply_api_action(state: &mut DemoState, path: &str, query: &str) {
    match path {
        "/api/open" => {
            let url = query_param(query, "url").unwrap_or_else(|| "https://servo.org".to_string());
            let activate = query_param(query, "activate").is_none_or(|v| v != "0");
            state.dispatch_and_log(BrowserCommand::OpenTab {
                url,
                title: None,
                activate,
            });
        }
        "/api/activate" => {
            if let Some(id) = query_param(query, "id").and_then(|s| s.parse::<u64>().ok()) {
                state.dispatch_and_log(BrowserCommand::ActivateTab(TabId(id)));
            }
        }
        "/api/close" => {
            if let Some(id) = query_param(query, "id").and_then(|s| s.parse::<u64>().ok()) {
                state.dispatch_and_log(BrowserCommand::CloseTab(TabId(id)));
            }
        }
        "/api/navigate" => {
            if let (Some(id), Some(input)) = (
                state.controller.snapshot().active_tab,
                query_param(query, "input"),
            ) {
                state.dispatch_and_log(BrowserCommand::Navigate { tab_id: id, input });
            }
        }
        "/api/back" => {
            if let Some(id) = state.controller.snapshot().active_tab {
                state.dispatch_and_log(BrowserCommand::GoBack(id));
            }
        }
        "/api/forward" => {
            if let Some(id) = state.controller.snapshot().active_tab {
                state.dispatch_and_log(BrowserCommand::GoForward(id));
            }
        }
        "/api/reload" => {
            if let Some(id) = state.controller.snapshot().active_tab {
                state.dispatch_and_log(BrowserCommand::Reload(id));
            }
        }
        "/api/pin" => toggle_active_pin(state),
        "/api/scroll" => update_active_scroll(state, query),
        "/api/bookmark" => {
            if let Some(url) = query_param(query, "url") {
                let title = query_param(query, "title").unwrap_or_else(|| url.clone());
                state.dispatch_and_log(BrowserCommand::ToggleBookmark {
                    url,
                    title,
                    folder: "bookmarks".to_string(),
                });
            }
        }
        "/api/hibernate" => {
            let advance = query_param(query, "advance")
                .and_then(|s| s.parse::<u64>().ok())
                .unwrap_or(360);
            state.clock_offset_secs = state.clock_offset_secs.saturating_add(advance);
            state.dispatch_and_log(BrowserCommand::TickHibernation);
        }
        "/api/save-session" => state.dispatch_and_log(BrowserCommand::SaveSession),
        "/api/restart" => state.simulate_restart(),
        "/api/cache" => insert_demo_cache(state, query),
        _ => {}
    }
}

fn toggle_active_pin(state: &mut DemoState) {
    let snap = state.controller.snapshot();
    if let Some(active_id) = snap.active_tab
        && let Some(tab) = snap.tabs.iter().find(|t| t.id == active_id)
    {
        let next_pinned = !tab.pinned;
        state.dispatch_and_log(BrowserCommand::SetPinned {
            tab_id: active_id,
            pinned: next_pinned,
        });
        state.push_log(format!(
            "Tab {} {}",
            active_id.0,
            if next_pinned { "pinned" } else { "unpinned" }
        ));
    }
}

fn update_active_scroll(state: &mut DemoState, query: &str) {
    if let (Some(id), Some(y)) = (
        state.controller.snapshot().active_tab,
        query_param(query, "y").and_then(|s| s.parse::<f32>().ok()),
    ) {
        state.last_scroll_y = y;
        state.dispatch_and_log(BrowserCommand::SetScrollY {
            tab_id: id,
            scroll_y: y,
        });
        state.push_log(format!("Saved scroll_y={y:.0}px on tab {}", id.0));
    }
}

fn insert_demo_cache(state: &mut DemoState, query: &str) {
    let mb = query_param(query, "mb")
        .and_then(|s| s.parse::<usize>().ok())
        .unwrap_or(16);
    state.cache_seq += 1;
    let key = format!("asset-{}-{mb}mb", state.cache_seq);
    let bytes = mb.saturating_mul(1024 * 1024);
    let inserted = state.controller.cache_put(&key, vec![0_u8; bytes]);
    if inserted {
        state.push_log(format!("Cached {key} ({mb} MiB) with LRU eviction"));
    } else {
        state.push_log(format!(
            "Rejected {key} ({mb} MiB exceeds 64 MiB bounded cache cap)"
        ));
    }
}

fn write_response(stream: &mut TcpStream, status: &str, content_type: &str, body: &str) {
    let header = format!(
        "HTTP/1.1 {status}\r\nContent-Type: {content_type}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
        body.len()
    );
    let _ = stream.write_all(header.as_bytes());
    let _ = stream.write_all(body.as_bytes());
    let _ = stream.flush();
}

fn query_param(query: &str, key: &str) -> Option<String> {
    for pair in query.split('&') {
        let (k, v) = pair.split_once('=')?;
        if k == key {
            return Some(percent_decode(v));
        }
    }
    None
}

fn percent_decode(input: &str) -> String {
    let bytes = input.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        match bytes[i] {
            b'+' => {
                out.push(b' ');
                i += 1;
            }
            b'%' if i + 2 < bytes.len() => {
                if let (Some(hi), Some(lo)) = (hex_val(bytes[i + 1]), hex_val(bytes[i + 2])) {
                    out.push((hi << 4) | lo);
                    i += 3;
                } else {
                    out.push(b'%');
                    i += 1;
                }
            }
            byte => {
                out.push(byte);
                i += 1;
            }
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

const fn hex_val(byte: u8) -> Option<u8> {
    match byte {
        b'0'..=b'9' => Some(byte - b'0'),
        b'a'..=b'f' => Some(byte - b'a' + 10),
        b'A'..=b'F' => Some(byte - b'A' + 10),
        _ => None,
    }
}

fn json_str(value: &str) -> String {
    let mut out = String::with_capacity(value.len() + 2);
    out.push('"');
    for ch in value.chars() {
        match ch {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if c.is_control() => {
                let _ = write!(out, "\\u{:04x}", c as u32);
            }
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

fn unix_now_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn percent_decodes_query_params_and_escapes_json() {
        assert_eq!(
            query_param("url=https%3A%2F%2Fservo.org&q=rust+browser", "url").as_deref(),
            Some("https://servo.org")
        );
        assert_eq!(
            query_param("url=https%3A%2F%2Fservo.org&q=rust+browser", "q").as_deref(),
            Some("rust browser")
        );
        assert_eq!(json_str("a\"b\\c"), "\"a\\\"b\\\\c\"");
    }

    #[test]
    fn demo_state_actions_update_json_snapshot() {
        let mut state = DemoState::new();
        apply_api_action(&mut state, "/api/navigate", "input=servo+rust");
        let json = state.to_json("");
        assert!(json.contains("duckduckgo.com/?q=servo+rust"));

        apply_api_action(&mut state, "/api/cache", "mb=80");
        assert!(state.to_json("").contains("exceeds 64 MiB"));
    }
}
