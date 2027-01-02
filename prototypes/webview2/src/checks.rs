//! What the prototype has to show, checked by itself: `--check <folder for pictures>`.
//!
//! A small server on this computer notes what reaches it. "Held" only counts if it heard nothing.

use std::cell::RefCell;
use std::error::Error;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::Path;
use std::rc::Rc;
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use blitz_runtime::BrowserCommand;
use blitz_runtime::blitz_adblock::ResourceKind;
use blitz_runtime::blitz_core::TabId;
use blitz_runtime::blitz_core::page::{HeldId, HeldWhat, PageNews};
use blitz_runtime::blitz_engine::WebEngine;
use blitz_ui::PopoverKind;
use windows::Win32::Graphics::Gdi::{
    BI_RGB, BITMAPINFO, BITMAPINFOHEADER, CreateCompatibleBitmap, CreateCompatibleDC,
    DIB_RGB_COLORS, DeleteDC, DeleteObject, GetDC, GetDIBits, ReleaseDC, SelectObject,
};
use windows::Win32::Storage::Xps::{PRINT_WINDOW_FLAGS, PrintWindow};
use windows::Win32::UI::WindowsAndMessaging::{
    DispatchMessageW, MSG, PM_REMOVE, PeekMessageW, TranslateMessage, WM_PAINT,
};
use winit::event::{ElementState, MouseButton};

use crate::App;
use crate::layers::hwnd;

type Outcome<T> = Result<T, Box<dyn Error>>;

const MAGENTA: [u8; 3] = [255, 0, 255];

/// Answers a request for this path. `None` is "not found".
fn page_for(path: &str) -> Option<(&'static str, String)> {
    let html = |body: &str| {
        Some((
            "200 OK",
            format!("<!doctype html><meta charset=utf-8>{body}"),
        ))
    };
    match path.split('?').next()? {
        "/plain" => html(
            "<title>plain</title><style>html{background:#f0f;height:100%}</style>\
             <script>clicks=0;onmousedown=()=>clicks++</script>",
        ),
        "/links" => html(
            "<title>links</title><style>*{margin:0}a,button{display:block;height:40px;width:300px}\
             iframe{height:20px}</style>\
             <a id=link href=/target>link</a>\
             <form method=post action=/posted><button id=post name=secret value=1>post</button></form>\
             <a id=redirect href=/redirect>redirect</a>\
             <a id=popup href=/opened target=_blank>new window</a>\
             <button id=script onclick=\"w=window.open('/opened')\">open()</button>\
             <form method=post action=/posted-away target=_blank><button id=away name=a value=1>post</button></form>\
             <a id=away_redirect href=/redirect target=_blank>redirect</a>\
             <iframe id=frame src=/framed></iframe>",
        ),
        "/framed" => {
            html("<form method=post action=/posted-in-frame><input name=a value=1></form>")
        }
        "/ads" => html(
            "<title>ads</title><script>result={};\
             add=(n,u)=>{let s=document.createElement('script');s.src=u;\
             s.onload=()=>result[n]='loaded';s.onerror=()=>result[n]='blocked';document.head.append(s)};\
             go=()=>{add('ad','https://pagead2.googlesyndication.com/pagead/js/adsbygoogle.js');\
             add('own','/own.js');\
             other='http://127.0.0.1:'+location.port+decodeURIComponent(location.search.slice(1))+'?from=';\
             add('banner',other+'page');\
             fetch(other+'fetch',{mode:'no-cors'})\
             .then(()=>result.fetch='answered',()=>result.fetch='failed');\
             navigator.serviceWorker.register('/worker.js').then(()=>navigator.serviceWorker.ready)\
             .then(r=>{let c=new MessageChannel();c.port1.onmessage=e=>result.worker=e.data;\
             r.active.postMessage(other+'worker',[c.port2])},e=>result.worker='failed: '+e)};go()</script>",
        ),
        "/own.js" => Some(("200 OK", String::from("own=1"))),
        "/worker.js" => Some((
            "200 OK",
            String::from(
                "onmessage=e=>fetch(e.data,{mode:'no-cors'}).then(()=>'answered',()=>'failed')\
                 .then(r=>e.ports[0].postMessage(r))",
            ),
        )),
        "/redirect" => Some(("302 Found", String::new())),
        "/target" | "/landed" | "/posted" | "/posted-in-frame" | "/opened" | "/posted-away" => {
            html(&format!("<title>{path}</title>{path}"))
        }
        path if AD_PATHS.contains(&path) => Some(("200 OK", String::from("banner=1"))),
        _ => None,
    }
}

/// Addresses that filter lists tend to block on any site.
const AD_PATHS: [&str; 3] = ["/adlogger.php", "/adds/counter.js", "/adm_tracking.js"];

struct Server {
    port: u16,
    heard: Arc<Mutex<Vec<String>>>,
}

impl Server {
    fn start() -> Outcome<Self> {
        let listener = TcpListener::bind("127.0.0.1:0")?;
        let port = listener.local_addr()?.port();
        let heard = Arc::new(Mutex::new(Vec::new()));
        let notes = Arc::clone(&heard);
        thread::spawn(move || {
            for stream in listener.incoming().flatten() {
                let notes = Arc::clone(&notes);
                thread::spawn(move || serve(stream, &notes));
            }
        });
        Ok(Self { port, heard })
    }

    fn url(&self, path: &str) -> String {
        format!("http://localhost:{}{path}", self.port)
    }

    /// How often something asked for this path.
    fn hits(&self, path: &str) -> usize {
        let heard = self.heard.lock().expect("no panic");
        heard.iter().filter(|line| line.ends_with(path)).count()
    }
}

fn serve(stream: TcpStream, notes: &Mutex<Vec<String>>) -> Option<()> {
    let mut reader = BufReader::new(stream);
    let mut first = String::new();
    reader.read_line(&mut first).ok()?;
    let mut length = 0;
    loop {
        let mut line = String::new();
        if reader.read_line(&mut line).ok()? == 0 || line.trim().is_empty() {
            break;
        }
        if let Some(value) = line.to_ascii_lowercase().strip_prefix("content-length:") {
            length = value.trim().parse().ok()?;
        }
    }
    let mut body = vec![0; length];
    reader.read_exact(&mut body).ok()?;
    let mut words = first.split_whitespace();
    let (method, path) = (words.next()?, words.next()?);
    notes.lock().ok()?.push(format!("{method} {path}"));
    let (status, body) = page_for(path).unwrap_or(("404 Not Found", String::new()));
    let kind = if path.ends_with(".js") || AD_PATHS.iter().any(|ad| path.starts_with(ad)) {
        "text/javascript"
    } else {
        "text/html"
    };
    // To another host than the first, as redirects of logins go.
    let to = if path == "/redirect" {
        "Location: /landed\r\n"
    } else {
        ""
    };
    write!(
        reader.get_mut(),
        "HTTP/1.1 {status}\r\nContent-Type: {kind}\r\nContent-Length: {}\r\n{to}Connection: close\r\n\r\n{body}",
        body.len()
    )
    .ok()
}

pub struct Picture {
    width: usize,
    height: usize,
    rgb: Vec<u8>,
}

impl Picture {
    fn at(&self, x: f32, y: f32) -> [u8; 3] {
        let at = (y as usize * self.width + x as usize) * 3;
        self.rgb
            .get(at..at + 3)
            .map_or([0; 3], |p| [p[0], p[1], p[2]])
    }

    pub fn save(&self, path: &Path) -> Outcome<()> {
        let file = std::fs::File::create(path)?;
        let mut encoder = png::Encoder::new(file, self.width as u32, self.height as u32);
        encoder.set_color(png::ColorType::Rgb);
        encoder.write_header()?.write_image_data(&self.rgb)?;
        Ok(())
    }
}

/// The checks and what came out of them.
struct Report {
    failed: usize,
}

impl Report {
    fn note(&mut self, name: &str, passed: bool, detail: impl AsRef<str>) {
        self.failed += usize::from(!passed);
        let word = if passed { "PASS" } else { "FAIL" };
        println!("{word}  {name}: {}", detail.as_ref());
    }
}

impl App {
    /// Let Windows, WebView2 and Blitz work until this is so.
    fn until(&mut self, limit: Duration, mut done: impl FnMut(&mut Self) -> bool) -> bool {
        let started = Instant::now();
        loop {
            let mut message = MSG::default();
            // SAFETY: the usual message loop.
            unsafe {
                while PeekMessageW(&mut message, None, 0, 0, PM_REMOVE).as_bool() {
                    let _ = TranslateMessage(&message);
                    DispatchMessageW(&message);
                    // winit asks for another one at once while it is busy with us.
                    if message.message == WM_PAINT {
                        break;
                    }
                }
            }
            self.sync();
            if self.next_paint.is_some_and(|at| at <= Instant::now())
                && let Err(error) = self.paint()
            {
                eprintln!("prototype: {error}");
            }
            if done(self) {
                return true;
            }
            if started.elapsed() > limit {
                return false;
            }
            thread::sleep(Duration::from_millis(3));
        }
    }

    fn pause(&mut self, millis: u64) {
        self.until(Duration::from_millis(millis), |_| false);
    }

    fn eval(&mut self, script: &str) -> String {
        let answer = Rc::new(RefCell::new(None));
        let to = Rc::clone(&answer);
        self.engine()
            .evaluate(script, move |text| *to.borrow_mut() = Some(text));
        self.until(Duration::from_secs(5), |_| answer.borrow().is_some());
        answer.take().unwrap_or_default()
    }

    /// Wait until a script answers `true`.
    fn eval_until(&mut self, limit: u64, script: &str) -> bool {
        let started = Instant::now();
        while started.elapsed() < Duration::from_secs(limit) {
            if self.eval(script) == "true" {
                return true;
            }
            self.pause(100);
        }
        false
    }

    fn tab(&self) -> TabId {
        self.model.active_tab.expect("a tab shows")
    }

    fn url(&self) -> String {
        self.model
            .active()
            .map_or_else(String::new, |tab| tab.url.clone())
    }

    fn load(&mut self, url: &str) -> bool {
        let tab = self.tab();
        self.dispatch(BrowserCommand::Navigate {
            tab_id: tab,
            input: url.to_string(),
        });
        self.pause(100);
        self.until(Duration::from_secs(25), |app| {
            !app.model.loading_tabs.contains(&tab)
        })
    }

    fn click(&mut self, x: f32, y: f32) {
        self.pointer_moved(x, y);
        self.pointer_button(MouseButton::Left, ElementState::Pressed, None);
        self.pause(30);
        self.pointer_button(MouseButton::Left, ElementState::Released, None);
        self.pause(150);
    }

    /// Click the middle of something in the page, as a person would.
    fn click_on(&mut self, id: &str) {
        let place = self.eval(&format!(
            "(()=>{{let r={id}.getBoundingClientRect();\
             return (r.x+r.width/2)+' '+(r.y+r.height/2)}})()"
        ));
        let mut numbers = place
            .trim_matches('"')
            .split(' ')
            .filter_map(|n| n.parse::<f32>().ok());
        let (Some(x), Some(y)) = (numbers.next(), numbers.next()) else {
            return;
        };
        let page = self.ui.scene().page;
        self.click(page.x + x, page.y + y);
    }

    fn held(&mut self) -> Option<(HeldId, HeldWhat)> {
        self.until(Duration::from_secs(3), |app| {
            app.news
                .iter()
                .any(|news| matches!(news, PageNews::Held { .. }))
        });
        let at = self
            .news
            .iter()
            .position(|news| matches!(news, PageNews::Held { .. }))?;
        match self.news.remove(at) {
            PageNews::Held { id, what, .. } => Some((id, what)),
            _ => None,
        }
    }

    fn answer(&mut self, id: HeldId, allow: bool) {
        self.controller().engine_mut().answer_held(id, allow);
        self.pause(600);
    }

    /// What Windows shows for the window: all layers together.
    pub fn picture(&mut self) -> Outcome<Picture> {
        self.pause(300);
        let shell = self.shell.as_ref().ok_or("no window")?;
        let size = shell.window.inner_size();
        let (width, height) = (size.width.cast_signed(), size.height.cast_signed());
        let window = hwnd(&shell.window);
        // SAFETY: the usual way to copy a window; all handles are released.
        unsafe {
            let screen = GetDC(None);
            let memory = CreateCompatibleDC(Some(screen));
            let bitmap = CreateCompatibleBitmap(screen, width, height);
            let before = SelectObject(memory, bitmap.into());
            // 2 is PW_RENDERFULLCONTENT, which includes the layers.
            let copied = PrintWindow(window, memory, PRINT_WINDOW_FLAGS(2)).as_bool();
            let mut info = BITMAPINFO {
                bmiHeader: BITMAPINFOHEADER {
                    biSize: size_of::<BITMAPINFOHEADER>() as u32,
                    biWidth: width,
                    biHeight: -height,
                    biPlanes: 1,
                    biBitCount: 32,
                    biCompression: BI_RGB.0,
                    ..Default::default()
                },
                ..Default::default()
            };
            let mut pixels = vec![0u8; (width * height * 4) as usize];
            SelectObject(memory, before);
            GetDIBits(
                memory,
                bitmap,
                0,
                size.height,
                Some(pixels.as_mut_ptr().cast()),
                &mut info,
                DIB_RGB_COLORS,
            );
            let _ = DeleteObject(bitmap.into());
            let _ = DeleteDC(memory);
            ReleaseDC(None, screen);
            if !copied {
                return Err("Windows gave no picture".into());
            }
            Ok(Picture {
                width: width as usize,
                height: height as usize,
                rgb: pixels
                    .chunks_exact(4)
                    .flat_map(|p| [p[2], p[1], p[0]])
                    .collect(),
            })
        }
    }
}

pub fn run(app: &mut App, folder: &Path) -> Outcome<()> {
    std::fs::create_dir_all(folder)?;
    let server = Server::start()?;
    let mut report = Report { failed: 0 };
    let only = std::env::var("BLITZ_CHECKS").unwrap_or_else(|_| "layers,guard,ads,sites".into());
    let wants = |name: &str| only.split(',').any(|part| part == name);
    let ready = app.until(Duration::from_secs(20), |app| {
        app.engine().process().is_some()
    }) || {
        // The new tab page has no WebView.
        app.load(&server.url("/plain"))
    };
    println!("ready: {ready}");
    if wants("layers") {
        layers(app, &server, folder, &mut report)?;
    }
    if wants("guard") {
        guard(app, &server, &mut report);
    }
    if wants("ads") {
        ads(app, &server, &mut report);
    }
    if wants("sites") {
        sites(app, &server, folder, &mut report)?;
    }
    let (requests, time) = app.engine().checked();
    println!("INFO  ad blocker: {requests} requests checked in {time:?}");
    let (frames, time) = app.painted;
    println!("INFO  interface: drawn {frames} times in {time:?}");
    if report.failed > 0 {
        return Err(format!("{} checks failed", report.failed).into());
    }
    Ok(())
}

/// Blitz's interface over the page, and the mouse going to the right one of them.
fn layers(app: &mut App, server: &Server, folder: &Path, report: &mut Report) -> Outcome<()> {
    app.load(&server.url("/plain"));
    app.pause(500);
    let scale = app.scale();
    let page = app.ui.scene().page;
    let middle = (
        (page.x + page.w / 2.0) * scale,
        (page.y + page.h / 2.0) * scale,
    );
    let plain = app.picture()?;
    plain.save(&folder.join("page.png"))?;
    report.note(
        "page shows",
        plain.at(middle.0, middle.1) == MAGENTA,
        format!("middle of the page is {:?}", plain.at(middle.0, middle.1)),
    );
    report.note(
        "interface shows around it",
        plain.at(middle.0, 20.0 * scale) != MAGENTA,
        format!("tab bar is {:?}", plain.at(middle.0, 20.0 * scale)),
    );

    app.ui.open_popover(PopoverKind::Menu, Instant::now());
    app.refresh();
    app.pause(500);
    let menu = app.picture()?;
    menu.save(&folder.join("menu.png"))?;
    // Blitz's items that lie over the page.
    let over: Vec<(f32, f32)> = app
        .ui
        .scene()
        .regions
        .iter()
        .map(|region| region.rect)
        .filter(|r| r.y > page.y + 10.0 && r.h < 80.0 && r.w < 500.0)
        .map(|r| (r.x + r.w / 2.0, r.y + r.h / 2.0))
        .collect();
    let covered = over
        .iter()
        .filter(|(x, y)| menu.at(x * scale, y * scale) != MAGENTA)
        .count();
    report.note(
        "menu over the page",
        !over.is_empty() && covered == over.len(),
        format!("{covered} of {} menu items cover the page", over.len()),
    );
    report.note(
        "page beside the menu",
        menu.at((page.x + 30.0) * scale, middle.1) == MAGENTA,
        "still shows",
    );

    if let Some((x, y)) = over.first() {
        app.pointer_moved(*x, *y);
        app.pointer_button(MouseButton::Right, ElementState::Pressed, None);
        app.pointer_button(MouseButton::Right, ElementState::Released, None);
        app.pause(200);
    }
    let through = app.eval("clicks");
    report.note(
        "clicks on the menu",
        through == "0",
        format!("{through} reached the page"),
    );
    // The first click closes the menu.
    app.click(page.x + 40.0, page.y + 40.0);
    app.click(page.x + 40.0, page.y + 40.0);
    let clicks = app.eval("clicks");
    report.note(
        "clicks on the page",
        clicks != "0",
        format!("{clicks} reached the page"),
    );
    Ok(())
}

/// Loads of a guarded tab wait for an answer, and the site hears nothing until then.
fn guard(app: &mut App, server: &Server, report: &mut Report) {
    let links = server.url("/links");
    let mut try_one = |name: &str, act: &dyn Fn(&mut App), path: &str| {
        app.load(&links);
        let tab = app.tab();
        app.controller().engine_mut().set_guarded(tab, true);
        app.engine().take_log();
        app.news.clear();
        let before = server.hits(path);
        act(app);
        let Some((id, what)) = app.held() else {
            let log = app.engine().take_log();
            report.note(name, false, format!("not held; {log:?}"));
            app.controller().engine_mut().set_guarded(tab, false);
            return;
        };
        app.pause(400);
        let quiet = server.hits(path) == before;
        app.answer(id, false);
        let stayed = app.url() == links && server.hits(path) == before;
        app.news.clear();
        act(app);
        let went = app.held().is_some_and(|(id, _)| {
            app.answer(id, true);
            server.hits(path) == before + 1
        });
        report.note(
            name,
            quiet && stayed && went,
            format!("{what:?}; quiet while held: {quiet}, refused: {stayed}, allowed: {went}"),
        );
        app.controller().engine_mut().set_guarded(tab, false);
    };
    try_one("hold a link", &|app| app.click_on("link"), "/target");
    try_one(
        "hold a script's navigation",
        &|app| {
            app.eval("setTimeout(()=>location='/target');0");
        },
        "/target",
    );
    try_one("hold a form", &|app| app.click_on("post"), "/posted");
    try_one(
        "hold a form in a frame",
        &|app| {
            app.eval("frame.contentDocument.forms[0].submit();0");
        },
        "/posted-in-frame",
    );

    // A redirect of an allowed load must ask again.
    app.load(&links);
    let tab = app.tab();
    app.controller().engine_mut().set_guarded(tab, true);
    app.engine().take_log();
    app.news.clear();
    app.click_on("redirect");
    if let Some((id, _)) = app.held() {
        app.answer(id, true);
    }
    let second = app.held();
    let landed = server.hits("/landed");
    report.note(
        "hold where a redirect goes",
        second.is_some() && landed == 0,
        format!(
            "held again: {second:?}, reached the site: {landed} times; {:?}",
            app.engine().take_log()
        ),
    );
    if let Some((id, _)) = second {
        app.answer(id, true);
    }
    app.controller().engine_mut().set_guarded(tab, false);

    // A new window waits too, however it opens.
    for (id, path) in [
        ("popup", "/opened"),
        ("script", "/opened"),
        ("away", "/posted-away"),
        ("away_redirect", "/redirect"),
    ] {
        app.load(&links);
        let tab = app.tab();
        app.controller().engine_mut().set_guarded(tab, true);
        app.engine().take_log();
        app.news.clear();
        let (before, landed) = (server.hits(path), server.hits("/landed"));
        app.click_on(id);
        let held = app.held();
        if id == "away" {
            let submits = matches!(held, Some((_, HeldWhat::Submission { .. })));
            report.note(
                "see that a form sends something",
                submits,
                format!("{held:?}"),
            );
        }
        app.pause(300);
        if id == "script" {
            app.dispatch(BrowserCommand::ActivateTab(tab));
            let alive = app.eval("1+1") == "2";
            report.note(
                "the page that called open() runs on",
                alive,
                "while the new one waits",
            );
        }
        let quiet = server.hits(path) == before;
        let tabs = app.model.tabs.len();
        if let Some((held, _)) = held {
            app.answer(held, true);
        }
        let went = server.hits(path) == before + 1;
        // Where its redirect goes has to wait again.
        let second = (id == "away_redirect").then(|| app.held().is_some());
        let slipped = server.hits("/landed") - landed;
        report.note(
            &format!("hold a new window ({id})"),
            held.is_some() && quiet && went && tabs == 2 && second != Some(false) && slipped == 0,
            format!(
                "quiet while held: {quiet}, allowed: {went}, slipped: {slipped}, tabs: {tabs}, redirect held: {second:?}, \
                 at {}; {:?}",
                app.url(),
                app.engine().take_log()
            ),
        );
        let others: Vec<TabId> = app.model.tabs.iter().map(|tab| tab.id).collect();
        for other in others.into_iter().filter(|other| *other != tab) {
            app.dispatch(BrowserCommand::CloseTab(other));
        }
        app.controller().engine_mut().set_guarded(tab, false);
    }
}

/// Blitz's own filter lists decide, also about what workers ask for.
fn ads(app: &mut App, server: &Server, report: &mut Report) {
    // The lists come over the event loop, which only runs again after the checks.
    let store = blitz_runtime::blitz_adblock::FilterStore::new(app.options.profile.join("filters"));
    let mut loaded = 0;
    let started = Instant::now();
    while loaded < 2 && started.elapsed() < Duration::from_secs(40) {
        loaded = 0;
        for list in blitz_runtime::blitz_adblock::FilterList::ALL {
            if let Some((compiled, _)) = store.load(list) {
                app.take_filters(Ok(compiled));
                loaded += 1;
            }
        }
        app.pause(500);
    }
    report.note("filter lists", loaded == 2, format!("{loaded} loaded"));
    let done = "Object.keys(result).length==5";
    // An address on this computer that the lists block, so that the server can tell what left.
    let address = |path: &str| format!("http://127.0.0.1:{}{path}", server.port);
    let path = AD_PATHS.into_iter().find(|path| {
        [ResourceKind::Script, ResourceKind::Fetch]
            .into_iter()
            .all(|kind| {
                app.engine()
                    .blocks(&address(path), &server.url("/ads"), kind)
            })
    });
    let Some(path) = path else {
        report.note("block ads", false, "the lists block none of the addresses");
        return;
    };
    let reached =
        || ["page", "fetch", "worker"].map(|from| server.hits(&format!("{path}?from={from}")));
    app.load(&server.url(&format!("/ads?{path}")));
    let settled = app.eval_until(15, done);
    let page = app.eval("JSON.stringify(result)");
    let counted = app.model.protection.ads_blocked + app.model.protection.trackers_blocked;
    report.note(
        "block ads",
        settled
            && reached() == [0; 3]
            && page.contains(r#"ad\":\"blocked"#)
            && page.contains(r#"own\":\"loaded"#),
        format!("{path} from page, fetch, worker: {:?} left; the page saw {page}; Blitz counted {counted}", reached()),
    );
    app.dispatch(BrowserCommand::SetBlockingPaused(true));
    app.load(&server.url(&format!("/ads?{path}")));
    app.eval_until(15, done);
    let page = app.eval("JSON.stringify(result)");
    report.note(
        "let ads through while paused",
        reached() == [1; 3],
        format!("{:?} left; {page}", reached()),
    );
    app.dispatch(BrowserCommand::SetBlockingPaused(false));
}

/// Real pages.
fn sites(app: &mut App, server: &Server, folder: &Path, report: &mut Report) -> Outcome<()> {
    app.load(&server.url("/plain"));
    let formats = app.eval(
        "(()=>{let t=x=>MediaSource.isTypeSupported(x);return JSON.stringify({\
         h264:t('video/mp4;codecs=avc1.640028'),aac:t('audio/mp4;codecs=mp4a.40.2'),\
         vp9:t('video/webm;codecs=vp9'),av1:t('video/mp4;codecs=av01.0.05M.08')})})()",
    );
    report.note("video formats", !formats.contains("false"), &formats);
    app.eval(
        "drm='';navigator.requestMediaKeySystemAccess('com.widevine.alpha',[{initDataTypes:['cenc'],\
         videoCapabilities:[{contentType:'video/mp4;codecs=\"avc1.42E01E\"'}]}])\
         .then(()=>drm='yes',e=>drm='no: '+e);0",
    );
    app.pause(1500);
    println!("INFO  protected video (Widevine): {}", app.eval("drm"));

    for (name, url) in std::env::var("BLITZ_PAGES")
        .unwrap_or_default()
        .split(';')
        .filter_map(|page| page.split_once('='))
    {
        let loaded = app.load(url);
        app.pause(4000);
        app.picture()?.save(&folder.join(format!("{name}.png")))?;
        println!("INFO  {name}: loaded {loaded}, at {}", app.url());
        if url.contains("youtube.com/watch") {
            let time = "(document.querySelector('video')||{}).currentTime||0";
            app.eval_until(20, &format!("({time})>1"));
            let first: f64 = app.eval(time).parse().unwrap_or(0.0);
            app.pause(4000);
            let second: f64 = app.eval(time).parse().unwrap_or(0.0);
            let quality = app.eval(
                "(()=>{let v=document.querySelector('video');if(!v)return 'no video';\
                 let q=v.getVideoPlaybackQuality();return v.videoWidth+'x'+v.videoHeight+', '\
                 +q.totalVideoFrames+' frames, '+q.droppedVideoFrames+' dropped'})()",
            );
            app.picture()?
                .save(&folder.join(format!("{name}-later.png")))?;
            report.note(
                "YouTube plays",
                second > first + 2.0,
                format!("from {first:.1} s to {second:.1} s in 4 s; {quality}"),
            );
        }
    }
    Ok(())
}
