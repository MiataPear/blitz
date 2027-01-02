//! Blitz's [`WebEngine`] on top of WebView2, the Chromium that Windows brings along.

use std::cell::{Cell, RefCell};
use std::collections::{HashMap, HashSet};
use std::path::Path;
use std::rc::Rc;
use std::sync::mpsc;
use std::time::{Duration, Instant};

use blitz_runtime::blitz_adblock::{ContentBlocker, ResourceKind, ResourceRequest, Verdict};
use blitz_runtime::blitz_core::TabId;
use blitz_runtime::blitz_core::page::{HeldId, HeldWhat, PageNews};
use blitz_runtime::blitz_engine::{
    EngineError, EngineEvent, IsolationMode, PageCursor, ViewportRect, WebEngine,
};
use webview2_com::Microsoft::Web::WebView2::Win32::*;
use webview2_com::{
    AcceleratorKeyPressedEventHandler, CallDevToolsProtocolMethodCompletedHandler,
    CreateCoreWebView2CompositionControllerCompletedHandler,
    CreateCoreWebView2EnvironmentCompletedHandler, CursorChangedEventHandler,
    DevToolsProtocolEventReceivedEventHandler, DocumentTitleChangedEventHandler,
    ExecuteScriptCompletedHandler, NavigationCompletedEventHandler, NavigationStartingEventHandler,
    NewWindowRequestedEventHandler, SourceChangedEventHandler, WebResourceRequestedEventHandler,
    take_pwstr, wait_with_pump,
};
use windows::Win32::Foundation::{HWND, POINT, RECT};
use windows::Win32::Graphics::DirectComposition::{IDCompositionDevice, IDCompositionVisual};
use windows::Win32::UI::Input::KeyboardAndMouse::{GetKeyState, VK_CONTROL, VK_MENU, VK_SHIFT};
use windows::core::{BOOL, HSTRING, Interface, PCWSTR, PWSTR, Result as WinResult};

/// Ask WebView2 for a text.
fn text(ask: impl FnOnce(*mut PWSTR) -> WinResult<()>) -> String {
    let mut text = PWSTR::null();
    if ask(&mut text).is_ok() {
        take_pwstr(text)
    } else {
        String::new()
    }
}

/// A shortcut of Blitz that was pressed while the page had the keyboard.
#[derive(Debug, Clone, Copy)]
pub struct PageShortcut {
    pub key: u32,
    pub shift: bool,
}

/// A request that waits for an answer. Dropped without one, it is refused.
struct Held {
    tab: TabId,
    args: ICoreWebView2WebResourceRequestedEventArgs,
    deferral: ICoreWebView2Deferral,
    environment: ICoreWebView2Environment,
    allowed: bool,
}

impl Drop for Held {
    fn drop(&mut self) {
        // SAFETY: plain calls, on the thread that all of this lives on.
        unsafe {
            if !self.allowed {
                // As with Servo: to a "204 No Content" the page before stays in place.
                let _ = respond(&self.environment, &self.args, 204, "No Content");
            }
            let _ = self.deferral.Complete();
        }
    }
}

unsafe fn respond(
    environment: &ICoreWebView2Environment,
    args: &ICoreWebView2WebResourceRequestedEventArgs,
    status: i32,
    reason: &str,
) -> WinResult<()> {
    unsafe {
        let response = environment.CreateWebResourceResponse(
            None,
            status,
            &HSTRING::from(reason),
            &HSTRING::from("Access-Control-Allow-Origin: *"),
        )?;
        args.SetResponse(&response)
    }
}

/// A window that a page opened and that waits for its tab.
struct Popup {
    args: ICoreWebView2NewWindowRequestedEventArgs,
    deferral: ICoreWebView2Deferral,
    guarded: bool,
    opened: bool,
}

impl Popup {
    /// Give the new window to this WebView.
    fn enter(mut self, core: &ICoreWebView2) -> WinResult<()> {
        // SAFETY: plain calls, on the thread that all of this lives on.
        unsafe {
            self.args.SetNewWindow(core)?;
            self.args.SetHandled(true)?;
        }
        self.opened = true;
        Ok(())
    }
}

impl Drop for Popup {
    fn drop(&mut self) {
        // SAFETY: plain calls, on the thread that all of this lives on.
        unsafe {
            if !self.opened {
                // Handled without a window: none opens.
                let _ = self.args.SetHandled(true);
            }
            let _ = self.deferral.Complete();
        }
    }
}

/// What the page in a tab is up to. The handlers of its events share it.
struct View {
    tab: TabId,
    visual: IDCompositionVisual,
    controller: RefCell<Option<ICoreWebView2CompositionController>>,
    viewport: Cell<ViewportRect>,
    /// What to load once the controller is there.
    wanted: RefCell<Option<String>>,
    /// The page in place, for the rules of the ad blocker.
    page: RefCell<String>,
    /// The page that is on its way.
    coming: RefCell<String>,
    /// Pages on their way in frames.
    frames: RefCell<HashSet<String>>,
    /// Whether Blitz asked for the page that is on its way.
    ours: Cell<bool>,
    /// `WebResourceRequested` was told about a page of its own.
    seen: Cell<bool>,
    /// Closed before its controller was there.
    closed: Cell<bool>,
}

impl View {
    fn base(&self) -> Option<ICoreWebView2Controller> {
        self.controller.borrow().as_ref()?.cast().ok()
    }

    fn core(&self) -> Option<ICoreWebView2> {
        // SAFETY: a plain call.
        unsafe { self.base()?.CoreWebView2().ok() }
    }
}

struct Shared {
    environment: ICoreWebView2Environment,
    window: HWND,
    composition: IDCompositionDevice,
    pages: IDCompositionVisual,
    wake: Box<dyn Fn()>,
    events: RefCell<Vec<EngineEvent>>,
    blocker: RefCell<Rc<ContentBlocker>>,
    guarded: RefCell<HashSet<TabId>>,
    held: RefCell<HashMap<HeldId, Held>>,
    last_held: Cell<u64>,
    popups: RefCell<Vec<Popup>>,
    shortcuts: RefCell<Vec<PageShortcut>>,
    active: Cell<Option<TabId>>,
    requests: Cell<u32>,
    /// Time spent on looking at requests.
    checking: Cell<Duration>,
    /// Requests for pages, for the report.
    log: RefCell<Vec<String>>,
}

impl Shared {
    fn tell(&self, event: EngineEvent) {
        self.events.borrow_mut().push(event);
        (self.wake)();
    }
}

pub struct WebView2Engine {
    shared: Rc<Shared>,
    views: HashMap<TabId, Rc<View>>,
}

impl WebView2Engine {
    /// Start WebView2. Its files, such as cookies, go into `profile`.
    pub fn start(
        window: HWND,
        (composition, pages): (IDCompositionDevice, IDCompositionVisual),
        profile: &Path,
        wake: Box<dyn Fn()>,
    ) -> Result<Self, Box<dyn std::error::Error>> {
        let (send, receive) = mpsc::channel();
        // SAFETY: COM is ready on this thread, as winit needs it too.
        unsafe {
            CreateCoreWebView2EnvironmentWithOptions(
                PCWSTR::null(),
                &HSTRING::from(profile),
                None,
                &CreateCoreWebView2EnvironmentCompletedHandler::create(Box::new(
                    move |result, environment| {
                        let _ = send.send(result.map(|()| environment));
                        Ok(())
                    },
                )),
            )?;
        }
        let environment = wait_with_pump(receive)
            .map_err(|error| format!("{error:?}"))??
            .ok_or("no environment")?;
        Ok(Self {
            shared: Rc::new(Shared {
                environment,
                window,
                composition,
                pages,
                wake,
                events: RefCell::default(),
                blocker: RefCell::default(),
                guarded: RefCell::default(),
                held: RefCell::default(),
                last_held: Cell::default(),
                popups: RefCell::default(),
                shortcuts: RefCell::default(),
                active: Cell::default(),
                requests: Cell::default(),
                checking: Cell::default(),
                log: RefCell::default(),
            }),
            views: HashMap::new(),
        })
    }

    pub fn version(&self) -> String {
        // SAFETY: a plain call.
        text(|to| unsafe { self.shared.environment.BrowserVersionString(to) })
    }

    /// How many requests the ad blocker looked at, and for how long.
    pub fn checked(&self) -> (u32, Duration) {
        (self.shared.requests.get(), self.shared.checking.get())
    }

    /// Whether the ad blocker would stop this.
    pub fn blocks(&self, url: &str, page_url: &str, kind: ResourceKind) -> bool {
        let blocker = self.shared.blocker.borrow();
        let verdict = blocker.check(&ResourceRequest {
            url,
            page_url,
            kind,
        });
        matches!(verdict, Verdict::Block(_))
    }

    /// Requests for pages since the last call.
    pub fn take_log(&self) -> Vec<String> {
        self.shared.log.take()
    }

    pub fn take_shortcuts(&self) -> Vec<PageShortcut> {
        self.shared.shortcuts.take()
    }

    fn active(&self) -> Option<&Rc<View>> {
        self.views.get(&self.shared.active.get()?)
    }

    /// Run a script in the page that shows. The answer is JSON.
    pub fn evaluate(&self, script: &str, answer: impl FnOnce(String) + 'static) {
        let Some(core) = self.active().and_then(|view| view.core()) else {
            return answer(String::new());
        };
        // SAFETY: plain calls.
        let _ = unsafe {
            core.ExecuteScript(
                &HSTRING::from(script),
                &ExecuteScriptCompletedHandler::create(Box::new(move |_, result| {
                    answer(result);
                    Ok(())
                })),
            )
        };
    }

    /// Pass on what the mouse does, at a place in the page.
    pub fn mouse(
        &self,
        kind: COREWEBVIEW2_MOUSE_EVENT_KIND,
        keys: COREWEBVIEW2_MOUSE_EVENT_VIRTUAL_KEYS,
        data: u32,
        (x, y): (f32, f32),
    ) {
        let Some(view) = self.active() else { return };
        if let Some(controller) = &*view.controller.borrow() {
            let point = POINT {
                x: x as i32,
                y: y as i32,
            };
            // SAFETY: a plain call.
            let _ = unsafe { controller.SendMouseInput(kind, keys, data, point) };
        }
    }

    /// Give the page the keyboard.
    pub fn focus(&self) {
        if let Some(base) = self.active().and_then(|view| view.base()) {
            // SAFETY: a plain call.
            let _ = unsafe { base.MoveFocus(COREWEBVIEW2_MOVE_FOCUS_REASON_PROGRAMMATIC) };
        }
    }

    /// The browser process, whose children are all the others.
    pub fn process(&self) -> Option<u32> {
        let core = self.active()?.core()?;
        let mut id = 0;
        // SAFETY: a plain call.
        unsafe { core.BrowserProcessId(&mut id).ok()? };
        Some(id)
    }

    fn open(
        &mut self,
        tab: TabId,
        url: Option<&str>,
        viewport: ViewportRect,
        popup: Option<Popup>,
    ) {
        self.destroy_webview(tab);
        // SAFETY: a plain call.
        let Ok(visual) = (unsafe { self.shared.composition.CreateVisual() }) else {
            return;
        };
        let view = Rc::new(View {
            tab,
            visual,
            controller: RefCell::default(),
            viewport: Cell::new(viewport),
            wanted: RefCell::new(url.map(str::to_string)),
            page: RefCell::default(),
            coming: RefCell::default(),
            frames: RefCell::default(),
            ours: Cell::new(url.is_some()),
            seen: Cell::default(),
            closed: Cell::default(),
        });
        self.views.insert(tab, Rc::clone(&view));
        let shared = Rc::clone(&self.shared);
        let ready = CreateCoreWebView2CompositionControllerCompletedHandler::create(Box::new(
            move |result, controller| {
                result?;
                if let Some(controller) = controller {
                    // SAFETY: plain calls, on the thread that all of this lives on.
                    unsafe { attach(&shared, &view, controller, popup) }
                        .inspect_err(|error| eprintln!("prototype: {error}"))?;
                }
                Ok(())
            },
        ));
        // SAFETY: plain calls.
        let asked = unsafe {
            self.shared
                .environment
                .cast::<ICoreWebView2Environment3>()
                .and_then(|environment| {
                    environment.CreateCoreWebView2CompositionController(self.shared.window, &ready)
                })
        };
        if let Err(error) = asked {
            eprintln!("prototype: no view: {error}");
        }
    }
}

fn kind_of(context: COREWEBVIEW2_WEB_RESOURCE_CONTEXT) -> ResourceKind {
    match context {
        COREWEBVIEW2_WEB_RESOURCE_CONTEXT_STYLESHEET => ResourceKind::Stylesheet,
        COREWEBVIEW2_WEB_RESOURCE_CONTEXT_IMAGE => ResourceKind::Image,
        COREWEBVIEW2_WEB_RESOURCE_CONTEXT_MEDIA => ResourceKind::Media,
        COREWEBVIEW2_WEB_RESOURCE_CONTEXT_FONT => ResourceKind::Font,
        COREWEBVIEW2_WEB_RESOURCE_CONTEXT_SCRIPT => ResourceKind::Script,
        COREWEBVIEW2_WEB_RESOURCE_CONTEXT_XML_HTTP_REQUEST
        | COREWEBVIEW2_WEB_RESOURCE_CONTEXT_FETCH
        | COREWEBVIEW2_WEB_RESOURCE_CONTEXT_EVENT_SOURCE => ResourceKind::Fetch,
        COREWEBVIEW2_WEB_RESOURCE_CONTEXT_WEBSOCKET => ResourceKind::WebSocket,
        COREWEBVIEW2_WEB_RESOURCE_CONTEXT_PING => ResourceKind::Ping,
        _ => ResourceKind::Other,
    }
}

/// Look at a request before it leaves.
unsafe fn requested(
    shared: &Shared,
    view: &View,
    args: &ICoreWebView2WebResourceRequestedEventArgs,
) -> WinResult<()> {
    unsafe {
        let started = Instant::now();
        let request = args.Request()?;
        let url = text(|to| request.Uri(to));
        let mut context = COREWEBVIEW2_WEB_RESOURCE_CONTEXT::default();
        args.ResourceContext(&mut context)?;
        let is_page = context == COREWEBVIEW2_WEB_RESOURCE_CONTEXT_DOCUMENT;
        let in_frame =
            is_page && view.frames.borrow_mut().remove(&url) && *view.coming.borrow() != url;
        let kind = match (is_page, in_frame) {
            (true, true) => ResourceKind::Subdocument,
            (true, false) => ResourceKind::Document,
            _ => kind_of(context),
        };
        shared.requests.set(shared.requests.get() + 1);

        let verdict = shared.blocker.borrow().check(&ResourceRequest {
            url: &url,
            page_url: &view.page.borrow(),
            kind,
        });
        shared
            .checking
            .set(shared.checking.get() + started.elapsed());
        if let Verdict::Block(_) = verdict {
            respond(&shared.environment, args, 403, "Blocked")?;
            shared.tell(EngineEvent::ContentBlocked);
            return Ok(());
        }

        if !is_page {
            return Ok(());
        }
        let method = text(|to| request.Method(to));
        if !in_frame {
            view.seen.set(true);
        }
        let guarded = shared.guarded.borrow().contains(&view.tab);
        shared
            .log
            .borrow_mut()
            .push(format!("{method} {url} frame={in_frame} guarded={guarded}"));
        let submission = method != "GET";
        // As with Servo: pages of the tab wait, and whatever a form sends, from frames too.
        if guarded && (!in_frame || submission) {
            let id = HeldId(shared.last_held.get() + 1);
            shared.last_held.set(id.0);
            shared.held.borrow_mut().insert(
                id,
                Held {
                    tab: view.tab,
                    args: args.clone(),
                    deferral: args.GetDeferral()?,
                    environment: shared.environment.clone(),
                    allowed: false,
                },
            );
            let what = if submission {
                HeldWhat::Submission { url }
            } else {
                HeldWhat::Page { url }
            };
            shared.tell(EngineEvent::Page(PageNews::Held {
                tab: view.tab,
                id,
                what,
            }));
        }
        Ok(())
    }
}

/// A value of flat JSON from the DevTools, which never escapes the ones asked for here.
fn field(json: &str, name: &str) -> Option<String> {
    let start = json.find(&format!("\"{name}\":\""))? + name.len() + 4;
    let end = start + json[start..].find('"')?;
    Some(json[start..end].to_string())
}

/// Call a method of the DevTools, and do something once it has happened.
unsafe fn devtools(
    core: &ICoreWebView2,
    method: &str,
    parameters: &str,
    then: impl FnOnce() -> WinResult<()> + 'static,
) -> WinResult<()> {
    unsafe {
        core.CallDevToolsProtocolMethod(
            &HSTRING::from(method),
            &HSTRING::from(parameters),
            &CallDevToolsProtocolMethodCompletedHandler::create(Box::new(move |result, _| {
                result?;
                then()
            })),
        )
    }
}

/// `WebResourceRequested` is not told about the first page of a new window, unless a form sends
/// something or a script opened it. The DevTools can stop that request. Then the page is asked for
/// anew, as a request that Blitz can hold.
unsafe fn catch_first(
    core: &ICoreWebView2,
    popup: Popup,
    shared: Rc<Shared>,
    view: Rc<View>,
) -> WinResult<()> {
    unsafe {
        let paused =
            core.GetDevToolsProtocolEventReceiver(&HSTRING::from("Fetch.requestPaused"))?;
        let (page, mut token) = (core.clone(), 0);
        paused.add_DevToolsProtocolEventReceived(
            &DevToolsProtocolEventReceivedEventHandler::create(Box::new(move |_, args| {
                let Some(args) = args else { return Ok(()) };
                let json = text(|to| args.ParameterObjectAsJson(to));
                let Some(id) = field(&json, "requestId") else {
                    return Ok(());
                };
                let (url, seen) = (view.coming.borrow().clone(), view.seen.get());
                shared
                    .log
                    .borrow_mut()
                    .push(format!("paused {url} seen={seen}"));
                let id = format!(r#"{{"requestId":"{id}"}}"#);
                let core = page.clone();
                if !seen {
                    let fail = id.replace('}', r#","errorReason":"Aborted"}"#);
                    devtools(&page, "Fetch.failRequest", &fail, move || {
                        let again = core.clone();
                        devtools(&core, "Fetch.disable", "{}", move || {
                            again.Navigate(&HSTRING::from(url))
                        })
                    })
                } else {
                    devtools(&page, "Fetch.continueRequest", &id, move || {
                        devtools(&core, "Fetch.disable", "{}", || Ok(()))
                    })
                }
            })),
            &mut token,
        )?;
        let page = core.clone();
        let documents = r#"{"patterns":[{"resourceType":"Document"}]}"#;
        devtools(core, "Fetch.enable", documents, move || popup.enter(&page))
    }
}

/// Shortcuts that stay Blitz's while the page has the keyboard.
fn is_ours(key: u32, control: bool, alt: bool) -> bool {
    control && !alt && (b"TWLRNHJDK".contains(&(key as u8)) || key == 9)
}

/// Listen to a new WebView, and load what is wanted.
unsafe fn attach(
    shared: &Rc<Shared>,
    view: &Rc<View>,
    controller: ICoreWebView2CompositionController,
    popup: Option<Popup>,
) -> WinResult<()> {
    unsafe {
        let base: ICoreWebView2Controller = controller.cast()?;
        if view.closed.get() {
            return base.Close();
        }
        let core = base.CoreWebView2()?;
        controller.SetRootVisualTarget(&view.visual)?;
        *view.controller.borrow_mut() = Some(controller.clone());
        let mut token = 0;

        // All requests, also those of workers.
        core.cast::<ICoreWebView2_22>()?
            .AddWebResourceRequestedFilterWithRequestSourceKinds(
                &HSTRING::from("*"),
                COREWEBVIEW2_WEB_RESOURCE_CONTEXT_ALL,
                COREWEBVIEW2_WEB_RESOURCE_REQUEST_SOURCE_KINDS_ALL,
            )?;
        let (s, v) = (Rc::clone(shared), Rc::clone(view));
        core.add_WebResourceRequested(
            &WebResourceRequestedEventHandler::create(Box::new(move |_, args| {
                args.map_or(Ok(()), |args| requested(&s, &v, &args))
            })),
            &mut token,
        )?;

        let (s, v) = (Rc::clone(shared), Rc::clone(view));
        core.add_NavigationStarting(
            &NavigationStartingEventHandler::create(Box::new(move |_, args| {
                if let Some(args) = args {
                    let url = text(|to| args.Uri(to));
                    let mut redirected = BOOL::default();
                    args.IsRedirected(&mut redirected)?;
                    s.log.borrow_mut().push(format!(
                        "starting {url} redirected={}",
                        redirected.as_bool()
                    ));
                    *v.coming.borrow_mut() = url;
                }
                s.tell(EngineEvent::LoadStatusChanged {
                    tab_id: v.tab,
                    loading: true,
                });
                Ok(())
            })),
            &mut token,
        )?;
        let v = Rc::clone(view);
        core.add_FrameNavigationStarting(
            &NavigationStartingEventHandler::create(Box::new(move |_, args| {
                if let Some(args) = args {
                    v.frames.borrow_mut().insert(text(|to| args.Uri(to)));
                }
                Ok(())
            })),
            &mut token,
        )?;

        let (s, v) = (Rc::clone(shared), Rc::clone(view));
        core.add_SourceChanged(
            &SourceChangedEventHandler::create(Box::new(move |core, _| {
                let url = core.map_or_else(String::new, |core| text(|to| core.Source(to)));
                v.page.borrow_mut().clone_from(&url);
                s.tell(EngineEvent::UrlChanged {
                    tab_id: v.tab,
                    url,
                    replace_current: v.ours.take(),
                });
                Ok(())
            })),
            &mut token,
        )?;
        let (s, v) = (Rc::clone(shared), Rc::clone(view));
        core.add_NavigationCompleted(
            &NavigationCompletedEventHandler::create(Box::new(move |_, args| {
                let mut success = BOOL::default();
                if let Some(args) = args {
                    args.IsSuccess(&mut success)?;
                }
                if !success.as_bool() && v.ours.take() {
                    s.tell(EngineEvent::PageStayed { tab_id: v.tab });
                }
                s.tell(EngineEvent::LoadStatusChanged {
                    tab_id: v.tab,
                    loading: false,
                });
                Ok(())
            })),
            &mut token,
        )?;
        let (s, v) = (Rc::clone(shared), Rc::clone(view));
        core.add_DocumentTitleChanged(
            &DocumentTitleChangedEventHandler::create(Box::new(move |core, _| {
                if let Some(core) = core {
                    s.tell(EngineEvent::TitleChanged {
                        tab_id: v.tab,
                        title: text(|to| core.DocumentTitle(to)),
                    });
                }
                Ok(())
            })),
            &mut token,
        )?;

        let (s, v) = (Rc::clone(shared), Rc::clone(view));
        core.add_NewWindowRequested(
            &NewWindowRequestedEventHandler::create(Box::new(move |_, args| {
                let Some(args) = args else { return Ok(()) };
                let url = text(|to| args.Uri(to));
                s.popups.borrow_mut().push(Popup {
                    deferral: args.GetDeferral()?,
                    args,
                    guarded: s.guarded.borrow().contains(&v.tab),
                    opened: false,
                });
                s.tell(EngineEvent::WebViewOpened {
                    url,
                    opener: Some(v.tab),
                });
                Ok(())
            })),
            &mut token,
        )?;

        let (s, v) = (Rc::clone(shared), Rc::clone(view));
        controller.add_CursorChanged(
            &CursorChangedEventHandler::create(Box::new(move |controller, _| {
                let mut id = 0;
                if let Some(controller) = controller {
                    controller.SystemCursorId(&mut id)?;
                }
                let cursor = match id {
                    32_649 => PageCursor::Pointer,
                    32_513 => PageCursor::Text,
                    32_514 | 32_650 => PageCursor::Wait,
                    32_515 => PageCursor::Crosshair,
                    32_646 => PageCursor::Move,
                    32_648 => PageCursor::NotAllowed,
                    32_644 => PageCursor::ResizeEW,
                    32_645 => PageCursor::ResizeNS,
                    _ => PageCursor::Default,
                };
                s.tell(EngineEvent::CursorChanged {
                    tab_id: v.tab,
                    cursor,
                });
                Ok(())
            })),
            &mut token,
        )?;
        let s = Rc::clone(shared);
        base.add_AcceleratorKeyPressed(
            &AcceleratorKeyPressedEventHandler::create(Box::new(move |_, args| {
                let Some(args) = args else { return Ok(()) };
                let (mut key, mut kind) = (0, COREWEBVIEW2_KEY_EVENT_KIND::default());
                args.VirtualKey(&mut key)?;
                args.KeyEventKind(&mut kind)?;
                let down = |key: u16| GetKeyState(key.into()) < 0;
                if kind == COREWEBVIEW2_KEY_EVENT_KIND_KEY_DOWN
                    && is_ours(key, down(VK_CONTROL.0), down(VK_MENU.0))
                {
                    args.SetHandled(true)?;
                    s.shortcuts.borrow_mut().push(PageShortcut {
                        key,
                        shift: down(VK_SHIFT.0),
                    });
                    (s.wake)();
                }
                Ok(())
            })),
            &mut token,
        )?;

        place(shared, view);
        if let Some(popup) = popup {
            if popup.guarded {
                shared.guarded.borrow_mut().insert(view.tab);
                catch_first(&core, popup, Rc::clone(shared), Rc::clone(view))?;
            } else {
                popup.enter(&core)?;
            }
        }
        if let Some(url) = view.wanted.take() {
            core.Navigate(&HSTRING::from(url))?;
        }
        (shared.wake)();
        Ok(())
    }
}

/// Put the page of a view where it belongs, or out of sight.
fn place(shared: &Shared, view: &View) {
    let Some(base) = view.base() else { return };
    let shows = shared.active.get() == Some(view.tab);
    let at = view.viewport.get();
    // SAFETY: plain calls.
    let placed = unsafe {
        base.SetBounds(RECT {
            left: 0,
            top: 0,
            right: at.width.cast_signed(),
            bottom: at.height.cast_signed(),
        })
        .and_then(|()| view.visual.SetOffsetX2(at.x as f32))
        .and_then(|()| view.visual.SetOffsetY2(at.y as f32))
        .and_then(|()| base.SetIsVisible(shows))
        .and_then(|()| {
            // Fails if it isn't there, which is fine.
            let _ = shared.pages.RemoveVisual(&view.visual);
            if shows {
                shared.pages.AddVisual(&view.visual, true, None)?;
            }
            shared.composition.Commit()
        })
    };
    if let Err(error) = placed {
        eprintln!("prototype: could not place a page: {error}");
    }
}

impl WebEngine for WebView2Engine {
    fn backend_name(&self) -> &'static str {
        "WebView2"
    }

    fn isolation_mode(&self) -> IsolationMode {
        IsolationMode::MultiProcessSandboxed
    }

    fn create_webview(
        &mut self,
        tab_id: TabId,
        url: &str,
        viewport: ViewportRect,
    ) -> Result<(), EngineError> {
        self.open(tab_id, Some(url), viewport, None);
        Ok(())
    }

    fn navigate(&mut self, tab_id: TabId, url: &str) -> Result<(), EngineError> {
        let view = self
            .views
            .get(&tab_id)
            .ok_or(EngineError::UnknownTab(tab_id))?;
        view.ours.set(true);
        if let Some(core) = view.core() {
            // SAFETY: a plain call.
            unsafe { core.Navigate(&HSTRING::from(url)) }
                .map_err(|_| EngineError::InvalidUrl(url.to_string()))
        } else {
            *view.wanted.borrow_mut() = Some(url.to_string());
            Ok(())
        }
    }

    fn resize(&mut self, tab_id: TabId, viewport: ViewportRect) -> Result<(), EngineError> {
        let view = self
            .views
            .get(&tab_id)
            .ok_or(EngineError::UnknownTab(tab_id))?;
        view.viewport.set(viewport);
        place(&self.shared, view);
        Ok(())
    }

    fn destroy_webview(&mut self, tab_id: TabId) {
        self.shared.guarded.borrow_mut().remove(&tab_id);
        let left: Vec<_> = {
            let mut held = self.shared.held.borrow_mut();
            held.extract_if(|_, load| load.tab == tab_id).collect()
        };
        drop(left);
        if let Some(view) = self.views.remove(&tab_id) {
            view.closed.set(true);
            // SAFETY: plain calls.
            unsafe {
                let _ = self.shared.pages.RemoveVisual(&view.visual);
                let _ = self.shared.composition.Commit();
                if let Some(base) = view.base() {
                    let _ = base.Close();
                }
            }
            // The handlers hold the view, and the controller holds the handlers.
            view.controller.borrow_mut().take();
        }
    }

    fn reload(&mut self, tab_id: TabId, url: &str) -> Result<(), EngineError> {
        let core = self.views.get(&tab_id).and_then(|view| view.core());
        // SAFETY: a plain call.
        match core.map(|core| unsafe { core.Reload() }) {
            Some(Ok(())) => Ok(()),
            _ => self.navigate(tab_id, url),
        }
    }

    fn stop(&mut self, tab_id: TabId) {
        if let Some(core) = self.views.get(&tab_id).and_then(|view| view.core()) {
            // SAFETY: a plain call.
            let _ = unsafe { core.Stop() };
        }
    }

    fn adopt_webview(&mut self, tab_id: TabId, viewport: ViewportRect) {
        let popup = {
            let mut popups = self.shared.popups.borrow_mut();
            (!popups.is_empty()).then(|| popups.remove(0))
        };
        if popup.is_some() {
            self.open(tab_id, None, viewport, popup);
        }
    }

    fn set_guarded(&mut self, tab: TabId, guarded: bool) {
        let mut tabs = self.shared.guarded.borrow_mut();
        if guarded {
            tabs.insert(tab);
        } else {
            tabs.remove(&tab);
        }
    }

    fn answer_held(&mut self, id: HeldId, allow: bool) {
        let held = self.shared.held.borrow_mut().remove(&id);
        if let Some(mut held) = held {
            held.allowed = allow;
        }
    }

    fn set_active_tab(&mut self, tab_id: Option<TabId>) {
        self.shared.active.set(tab_id);
        for view in self.views.values() {
            place(&self.shared, view);
        }
    }

    fn paints_page(&self) -> bool {
        true
    }

    fn drain_events(&mut self) -> Vec<EngineEvent> {
        self.shared.events.take()
    }

    fn attach_blocker(&mut self, blocker: Rc<ContentBlocker>) {
        *self.shared.blocker.borrow_mut() = blocker;
    }

    fn blocks_requests(&self) -> bool {
        true
    }

    /// Windows' message loop, which winit runs, does this.
    fn spin_event_loop(&mut self) {}

    fn live_view_count(&self) -> usize {
        self.views.len()
    }
}
