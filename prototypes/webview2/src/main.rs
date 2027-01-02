//! A trial of WebView2 as Blitz's engine: Blitz's own tabs, ad blocker and interface, with
//! Chromium's pages under it. `README.md` says what it is for and what it lacks.
#![cfg(windows)]

mod checks;
mod engine;
mod layers;

use std::error::Error;
use std::path::PathBuf;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use blitz_runtime::blitz_adblock::{FilterStore, FilterUpdate, FilterUpdater, HttpSource};
use blitz_runtime::blitz_config::BlitzConfig;
use blitz_runtime::blitz_core::page::PageNews;
use blitz_runtime::blitz_engine::{PageCursor, ViewportRect};
use blitz_runtime::blitz_storage::Storage;
use blitz_runtime::{BrowserCommand, BrowserController};
use blitz_ui::{
    Artwork, Key as UiKey, Modifiers, NEW_TAB_URL, Ui, UiCommand, UiModel, WindowCommand,
};
use engine::WebView2Engine;
use layers::{Layers, hwnd};
use webview2_com::Microsoft::Web::WebView2::Win32::*;
use windows::Win32::UI::Input::KeyboardAndMouse::SetFocus;
use winit::application::ApplicationHandler;
use winit::dpi::{LogicalSize, PhysicalPosition};
use winit::event::{ElementState, KeyEvent, MouseButton, MouseScrollDelta, WindowEvent};
use winit::event_loop::{ActiveEventLoop, ControlFlow, EventLoop, EventLoopProxy};
use winit::keyboard::{Key, ModifiersState, NamedKey};
use winit::window::{CursorIcon, ResizeDirection, Window, WindowId};

pub enum UserEvent {
    /// The engine has news.
    Wake,
    Filters(FilterUpdate),
}

struct Options {
    url: Option<String>,
    checks: Option<PathBuf>,
    profile: PathBuf,
    /// Run as usual but out of sight, and save what shows after ten seconds.
    picture: Option<PathBuf>,
    /// Draw through main memory, to compare.
    copy: bool,
}

// Field order matters: what draws goes before the window.
pub struct Shell {
    artwork: Artwork,
    layers: Layers,
    window: Window,
}

pub struct App {
    options: Options,
    proxy: EventLoopProxy<UserEvent>,
    controller: Option<BrowserController<WebView2Engine>>,
    ui: Ui,
    model: UiModel,
    shell: Option<Shell>,
    _filters: Option<FilterUpdater>,
    viewport: Option<ViewportRect>,
    modifiers: ModifiersState,
    pointer: (f32, f32),
    in_page: bool,
    /// A press that began on the page.
    page_drag: bool,
    buttons: i32,
    page_cursor: PageCursor,
    /// The page has the keyboard.
    page_focused: bool,
    news: Vec<PageNews>,
    next_paint: Option<Instant>,
    started: Instant,
    /// How often the interface was drawn, and for how long.
    painted: (u32, Duration),
    error: Option<Box<dyn Error>>,
}

fn now_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |time| time.as_secs())
}

impl App {
    fn controller(&mut self) -> &mut BrowserController<WebView2Engine> {
        self.controller.as_mut().expect("started")
    }

    fn engine(&self) -> &WebView2Engine {
        self.controller.as_ref().expect("started").engine()
    }

    fn scale(&self) -> f32 {
        self.shell
            .as_ref()
            .map_or(1.0, |shell| shell.window.scale_factor() as f32)
    }

    pub fn dispatch(&mut self, command: BrowserCommand) {
        if let Err(error) = self.controller().dispatch(command, now_secs()) {
            eprintln!("prototype: {error}");
        }
        self.refresh();
    }

    /// Lay the interface out again.
    fn refresh(&mut self) {
        let scale = self.scale();
        let Some(shell) = &self.shell else { return };
        let size = shell.window.inner_size();
        if size.width == 0 || size.height == 0 {
            return;
        }
        if let Some(controller) = &self.controller {
            self.model.apply_snapshot(controller.snapshot());
        }
        self.ui.set_scale(scale);
        self.ui.layout(
            size.width as f32 / scale,
            size.height as f32 / scale,
            &self.model,
        );
        let page = self.ui.scene().page;
        let physical = |value: f32| (value * scale).round() as u32;
        let viewport = ViewportRect {
            x: physical(page.x),
            y: physical(page.y),
            width: physical(page.w),
            height: physical(page.h),
        };
        if self.controller.is_some() && self.viewport != Some(viewport) {
            self.viewport = Some(viewport);
            let _ = self
                .controller()
                .dispatch(BrowserCommand::ResizeViewport(viewport), now_secs());
        }
        self.next_paint = Some(Instant::now());
    }

    /// Take in what the engine did.
    pub fn sync(&mut self) {
        let Some(controller) = &mut self.controller else {
            return;
        };
        let shortcuts = controller.engine().take_shortcuts();
        match controller.spin_and_sync(now_secs()) {
            Ok(sync) => {
                self.news.extend(sync.page);
                if let Some(cursor) = sync.cursor {
                    self.page_cursor = cursor;
                    self.update_cursor();
                }
                if sync.ui_changed {
                    self.refresh();
                }
            }
            Err(error) => eprintln!("prototype: {error}"),
        }
        for shortcut in shortcuts {
            let key = if shortcut.key == 9 {
                UiKey::Tab
            } else {
                UiKey::Char(char::from(shortcut.key as u8).to_ascii_lowercase())
            };
            let modifiers = Modifiers {
                primary: true,
                ctrl: true,
                shift: shortcut.shift,
                alt: false,
            };
            let commands = self
                .ui
                .browser_shortcut(key, modifiers, &self.model, Instant::now());
            if let Some(commands) = commands {
                self.run(commands, None);
                self.settle_focus();
            }
        }
    }

    pub fn paint(&mut self) -> Result<(), Box<dyn Error>> {
        self.next_paint = None;
        let scale = self.scale();
        let Some(shell) = &mut self.shell else {
            return Ok(());
        };
        let size = shell.window.inner_size();
        if size.width == 0 || size.height == 0 {
            return Ok(());
        }
        let now = Instant::now();
        self.ui.tick(&self.model, now);
        let target = shell.layers.target(size.width, size.height)?;
        let canvas = &mut shell.layers.canvas;
        if (canvas.width(), canvas.height()) != (size.width, size.height) {
            canvas.set_size(size.width, size.height, scale);
            shell.artwork.repaint();
        }
        let changed = self
            .ui
            .paint_to(canvas, &mut shell.artwork, &self.model, scale, now, target);
        if changed {
            canvas.flush();
            shell.layers.present()?;
            self.painted.0 += 1;
            self.painted.1 += now.elapsed();
        }
        self.next_paint = self.ui.next_frame(now);
        Ok(())
    }

    fn run(&mut self, commands: Vec<UiCommand>, event_loop: Option<&ActiveEventLoop>) {
        for command in commands {
            match command {
                UiCommand::Browser(command) => self.dispatch(command),
                UiCommand::Window(command) => self.window_command(command, event_loop),
                UiCommand::ShowBookmarksBar(show) => self.model.show_bookmarks_bar = show,
                other => eprintln!("prototype: not connected: {other:?}"),
            }
        }
        if self.model.tabs.is_empty()
            && let Some(event_loop) = event_loop
        {
            event_loop.exit();
        }
        self.refresh();
    }

    fn window_command(&mut self, command: WindowCommand, event_loop: Option<&ActiveEventLoop>) {
        let Some(shell) = &self.shell else { return };
        match command {
            WindowCommand::Minimize => shell.window.set_minimized(true),
            WindowCommand::ToggleMaximize => {
                let next = !shell.window.is_maximized();
                shell.window.set_maximized(next);
                self.model.maximized = next;
            }
            WindowCommand::Drag => {
                let _ = shell.window.drag_window();
            }
            WindowCommand::Close => {
                if let Some(event_loop) = event_loop {
                    event_loop.exit();
                }
            }
        }
    }

    // --- Input ---------------------------------------------------------------------------------

    /// Where in the page the mouse is, unless the interface is in between.
    fn page_point(&self) -> Option<(f32, f32)> {
        let scene = self.ui.scene();
        let popover = self.ui.state.open_popover().is_some() && !self.page_drag;
        if !scene.shows_web_page() || popover {
            return None;
        }
        let (x, y) = self.pointer;
        let page = scene.visible_page();
        if !self.page_drag && (scene.hit(x, y).is_some() || !page.contains(x, y)) {
            return None;
        }
        let scale = self.scale();
        Some(((x - page.x) * scale, (y - page.y) * scale))
    }

    fn resize_direction(&self) -> Option<ResizeDirection> {
        if self.model.maximized {
            return None;
        }
        let ((width, height), (x, y)) = (self.ui.scene().size, self.pointer);
        let edge = 5.0;
        match (x < edge, x >= width - edge, y < edge, y >= height - edge) {
            (true, _, true, _) => Some(ResizeDirection::NorthWest),
            (_, true, true, _) => Some(ResizeDirection::NorthEast),
            (true, _, _, true) => Some(ResizeDirection::SouthWest),
            (_, true, _, true) => Some(ResizeDirection::SouthEast),
            (true, ..) => Some(ResizeDirection::West),
            (_, true, ..) => Some(ResizeDirection::East),
            (_, _, true, _) => Some(ResizeDirection::North),
            (_, _, _, true) => Some(ResizeDirection::South),
            _ => None,
        }
    }

    fn update_cursor(&self) {
        let Some(shell) = &self.shell else { return };
        let cursor = if let Some(direction) = self.resize_direction() {
            direction.into()
        } else if self.ui.wants_text_cursor() {
            CursorIcon::Text
        } else if self.in_page {
            match self.page_cursor {
                PageCursor::Pointer => CursorIcon::Pointer,
                PageCursor::Text => CursorIcon::Text,
                PageCursor::Wait => CursorIcon::Wait,
                PageCursor::Crosshair => CursorIcon::Crosshair,
                PageCursor::Move => CursorIcon::Move,
                PageCursor::NotAllowed => CursorIcon::NotAllowed,
                PageCursor::ResizeEW => CursorIcon::EwResize,
                PageCursor::ResizeNS => CursorIcon::NsResize,
                _ => CursorIcon::Default,
            }
        } else {
            CursorIcon::Default
        };
        shell.window.set_cursor(cursor);
    }

    fn mouse_keys(&self) -> COREWEBVIEW2_MOUSE_EVENT_VIRTUAL_KEYS {
        let mut keys = self.buttons;
        if self.modifiers.shift_key() {
            keys |= COREWEBVIEW2_MOUSE_EVENT_VIRTUAL_KEYS_SHIFT.0;
        }
        if self.modifiers.control_key() {
            keys |= COREWEBVIEW2_MOUSE_EVENT_VIRTUAL_KEYS_CONTROL.0;
        }
        COREWEBVIEW2_MOUSE_EVENT_VIRTUAL_KEYS(keys)
    }

    pub fn pointer_moved(&mut self, x: f32, y: f32) {
        self.pointer = (x, y);
        let changed = self.ui.pointer_moved(x, y, Instant::now());
        if let Some(at) = self.page_point() {
            self.in_page = true;
            let keys = self.mouse_keys();
            self.engine()
                .mouse(COREWEBVIEW2_MOUSE_EVENT_KIND_MOVE, keys, 0, at);
        } else if std::mem::take(&mut self.in_page) {
            self.leave_page();
        }
        self.update_cursor();
        if self.ui.wants_layout() {
            self.refresh();
        } else if changed {
            self.next_paint = Some(Instant::now());
        }
    }

    fn leave_page(&self) {
        self.engine().mouse(
            COREWEBVIEW2_MOUSE_EVENT_KIND_LEAVE,
            COREWEBVIEW2_MOUSE_EVENT_VIRTUAL_KEYS_NONE,
            0,
            (0.0, 0.0),
        );
    }

    /// Give the keyboard to whoever should have it.
    fn settle_focus(&mut self) {
        let page = self.ui.scene().shows_web_page() && self.ui.leaves_keyboard_to_page();
        if page {
            self.engine().focus();
        } else if self.page_focused
            && let Some(shell) = &self.shell
        {
            // SAFETY: the window is alive.
            let _ = unsafe { SetFocus(Some(hwnd(&shell.window))) };
        }
        self.page_focused = page;
    }

    pub fn pointer_button(
        &mut self,
        button: MouseButton,
        state: ElementState,
        event_loop: Option<&ActiveEventLoop>,
    ) {
        let now = Instant::now();
        let pressed = state == ElementState::Pressed;
        let (flag, down, up) = match button {
            MouseButton::Left => (
                COREWEBVIEW2_MOUSE_EVENT_VIRTUAL_KEYS_LEFT_BUTTON,
                COREWEBVIEW2_MOUSE_EVENT_KIND_LEFT_BUTTON_DOWN,
                COREWEBVIEW2_MOUSE_EVENT_KIND_LEFT_BUTTON_UP,
            ),
            MouseButton::Right => (
                COREWEBVIEW2_MOUSE_EVENT_VIRTUAL_KEYS_RIGHT_BUTTON,
                COREWEBVIEW2_MOUSE_EVENT_KIND_RIGHT_BUTTON_DOWN,
                COREWEBVIEW2_MOUSE_EVENT_KIND_RIGHT_BUTTON_UP,
            ),
            MouseButton::Middle => (
                COREWEBVIEW2_MOUSE_EVENT_VIRTUAL_KEYS_MIDDLE_BUTTON,
                COREWEBVIEW2_MOUSE_EVENT_KIND_MIDDLE_BUTTON_DOWN,
                COREWEBVIEW2_MOUSE_EVENT_KIND_MIDDLE_BUTTON_UP,
            ),
            _ => return,
        };
        if pressed
            && button == MouseButton::Left
            && let (Some(direction), Some(shell)) = (self.resize_direction(), &self.shell)
        {
            let _ = shell.window.drag_resize_window(direction);
            return;
        }
        if let Some(at) = self.page_point() {
            if pressed {
                self.buttons |= flag.0;
                self.page_drag = true;
                // Takes the focus from the address bar.
                let commands =
                    self.ui
                        .pointer_down(1, self.modifiers.shift_key(), &self.model, now);
                self.run(commands, event_loop);
                self.engine().focus();
                self.page_focused = true;
            } else {
                self.buttons &= !flag.0;
                self.page_drag = false;
            }
            let keys = self.mouse_keys();
            self.engine()
                .mouse(if pressed { down } else { up }, keys, 0, at);
            if pressed {
                return;
            }
        }
        let shift = self.modifiers.shift_key();
        let commands = match (button, pressed) {
            (MouseButton::Left, true) => self.ui.pointer_down(1, shift, &self.model, now),
            (MouseButton::Left, false) => self.ui.pointer_up(&self.model, now),
            (MouseButton::Middle, false) => self.ui.middle_click(&self.model),
            _ => return,
        };
        self.run(commands, event_loop);
        self.settle_focus();
    }

    fn wheel(&mut self, delta: MouseScrollDelta) {
        if let Some(at) = self.page_point() {
            let notches = match delta {
                MouseScrollDelta::LineDelta(_, lines) => lines * 120.0,
                MouseScrollDelta::PixelDelta(by) => by.y as f32,
            };
            let data = i32::cast_unsigned(notches as i32);
            let keys = self.mouse_keys();
            self.engine()
                .mouse(COREWEBVIEW2_MOUSE_EVENT_KIND_WHEEL, keys, data, at);
            return;
        }
        let distance = match delta {
            MouseScrollDelta::LineDelta(_, lines) => -lines * 64.0,
            MouseScrollDelta::PixelDelta(by) => -(by.y as f32) / self.scale(),
        };
        if self.ui.scroll(distance) {
            self.refresh();
        }
    }

    /// Keys only come here while the interface has the keyboard.
    fn key(&mut self, event: &KeyEvent, event_loop: &ActiveEventLoop) {
        if event.state == ElementState::Released {
            return;
        }
        let modifiers = Modifiers {
            primary: self.modifiers.control_key(),
            shift: self.modifiers.shift_key(),
            alt: self.modifiers.alt_key(),
            ctrl: self.modifiers.control_key(),
        };
        let shortcut = modifiers.primary && !modifiers.alt;
        let key = match &event.logical_key {
            Key::Named(named) => match named {
                NamedKey::Enter => Some(UiKey::Enter),
                NamedKey::Escape => Some(UiKey::Escape),
                NamedKey::Tab => Some(UiKey::Tab),
                NamedKey::Space => Some(UiKey::Space),
                NamedKey::Backspace => Some(UiKey::Backspace),
                NamedKey::Delete => Some(UiKey::Delete),
                NamedKey::ArrowLeft => Some(UiKey::Left),
                NamedKey::ArrowRight => Some(UiKey::Right),
                NamedKey::ArrowUp => Some(UiKey::Up),
                NamedKey::ArrowDown => Some(UiKey::Down),
                NamedKey::Home => Some(UiKey::Home),
                NamedKey::End => Some(UiKey::End),
                NamedKey::F5 => Some(UiKey::F5),
                _ => None,
            },
            Key::Character(text) if shortcut => text
                .chars()
                .next()
                .map(|c| UiKey::Char(c.to_ascii_lowercase())),
            _ => None,
        };
        let now = Instant::now();
        let commands = key.map_or_else(Vec::new, |key| {
            self.ui.key(key, modifiers, &self.model, now)
        });
        let types = !shortcut && matches!(key, None | Some(UiKey::Space));
        if commands.is_empty()
            && types
            && let Some(text) = &event.text
        {
            self.ui.text_input(text, &self.model, now);
        }
        self.run(commands, Some(event_loop));
        self.settle_focus();
    }

    fn start(&mut self, event_loop: &ActiveEventLoop) -> Result<(), Box<dyn Error>> {
        use winit::platform::windows::{CornerPreference, WindowAttributesExtWindows};
        blitz_ui::warm_up();
        let mut attributes = Window::default_attributes()
            .with_title("Blitz on WebView2 (prototype)")
            .with_inner_size(LogicalSize::new(1200, 800))
            .with_decorations(false)
            .with_undecorated_shadow(true)
            .with_corner_preference(CornerPreference::Round);
        if self.options.checks.is_some() || self.options.picture.is_some() {
            // Out of the way of whoever is at the computer.
            attributes = attributes
                .with_active(false)
                .with_skip_taskbar(true)
                .with_position(PhysicalPosition::new(-6000, 100));
        }
        let (window, layers) = Layers::create(
            event_loop,
            attributes,
            self.ui.text_context(),
            !self.options.copy,
        )?;
        std::fs::create_dir_all(&self.options.profile)?;
        let proxy = self.proxy.clone();
        let engine = WebView2Engine::start(
            hwnd(&window),
            layers.for_pages(),
            &self.options.profile.join("webview2"),
            Box::new(move || {
                let _ = proxy.send_event(UserEvent::Wake);
            }),
        )?;
        println!(
            "WebView2 {}, interface {}",
            engine.version(),
            if layers.shares_textures() {
                "shared with Direct3D"
            } else {
                "copied through main memory"
            }
        );
        self.shell = Some(Shell {
            artwork: Artwork::default(),
            layers,
            window,
        });
        self.model.engine_paints_page = true;
        self.controller = Some(BrowserController::new(
            BlitzConfig::default(),
            Storage::open_in_memory()?,
            engine,
        ));
        let updates = self.proxy.clone();
        self._filters = Some(FilterUpdater::start(
            HttpSource::default(),
            Some(FilterStore::new(self.options.profile.join("filters"))),
            move |update| {
                let _ = updates.send_event(UserEvent::Filters(update));
            },
        )?);
        self.refresh();
        let url = self.options.url.clone();
        self.dispatch(BrowserCommand::OpenTab {
            url: url.unwrap_or_else(|| NEW_TAB_URL.to_string()),
            title: None,
            activate: true,
        });
        Ok(())
    }

    fn fail(&mut self, error: Box<dyn Error>, event_loop: &ActiveEventLoop) {
        self.error = Some(error);
        event_loop.exit();
    }

    fn take_filters(&mut self, update: FilterUpdate) {
        match update {
            Ok(list) => {
                if let Err(error) = self.controller().load_filters(&list) {
                    eprintln!("prototype: {error}");
                }
                self.refresh();
            }
            Err(error) => eprintln!("prototype: {error}"),
        }
    }
}

impl ApplicationHandler<UserEvent> for App {
    fn resumed(&mut self, event_loop: &ActiveEventLoop) {
        if self.shell.is_none()
            && let Err(error) = self.start(event_loop)
        {
            self.fail(error, event_loop);
        }
    }

    fn user_event(&mut self, _: &ActiveEventLoop, event: UserEvent) {
        match event {
            UserEvent::Wake => self.sync(),
            UserEvent::Filters(update) => self.take_filters(update),
        }
    }

    fn window_event(&mut self, event_loop: &ActiveEventLoop, id: WindowId, event: WindowEvent) {
        if self.controller.is_none()
            || self.shell.as_ref().map(|shell| shell.window.id()) != Some(id)
        {
            return;
        }
        match event {
            WindowEvent::CloseRequested => event_loop.exit(),
            WindowEvent::Resized(_) | WindowEvent::ScaleFactorChanged { .. } => {
                if let Some(shell) = &self.shell {
                    self.model.maximized = shell.window.is_maximized();
                }
                self.refresh();
                if let Err(error) = self.paint() {
                    self.fail(error, event_loop);
                }
            }
            WindowEvent::ModifiersChanged(modifiers) => self.modifiers = modifiers.state(),
            WindowEvent::CursorMoved { position, .. } => {
                let scale = f64::from(self.scale());
                self.pointer_moved((position.x / scale) as f32, (position.y / scale) as f32);
            }
            WindowEvent::CursorLeft { .. } => {
                self.ui.pointer_left();
                if std::mem::take(&mut self.in_page) {
                    self.leave_page();
                }
                self.refresh();
            }
            WindowEvent::MouseInput { state, button, .. } => {
                self.pointer_button(button, state, Some(event_loop));
            }
            WindowEvent::MouseWheel { delta, .. } => self.wheel(delta),
            WindowEvent::KeyboardInput { event, .. } => self.key(&event, event_loop),
            WindowEvent::Focused(focused) => {
                self.ui.window_focus(focused, Instant::now());
                if focused && self.page_focused {
                    self.engine().focus();
                }
                self.refresh();
            }
            _ => {}
        }
    }

    fn about_to_wait(&mut self, event_loop: &ActiveEventLoop) {
        if self.controller.is_none() {
            return;
        }
        if let Some(folder) = self.options.checks.take() {
            if let Err(error) = checks::run(self, &folder) {
                self.error = Some(error);
            }
            event_loop.exit();
            return;
        }
        if self.next_paint.is_some_and(|at| at <= Instant::now())
            && let Err(error) = self.paint()
        {
            self.fail(error, event_loop);
        }
        let shot_at = self.started + Duration::from_secs(10);
        if self.options.picture.is_some() {
            if shot_at <= Instant::now() {
                let file = self.options.picture.take().unwrap_or_default();
                if let Err(error) = self.picture().and_then(|picture| picture.save(&file)) {
                    self.error = Some(error);
                }
                println!("protection: {:?}", self.model.protection);
                event_loop.exit();
                return;
            }
            self.next_paint = Some(self.next_paint.map_or(shot_at, |at| at.min(shot_at)));
        }
        event_loop.set_control_flow(self.next_paint.map_or(ControlFlow::Wait, |at| {
            // No faster than the screen.
            ControlFlow::WaitUntil(at.max(Instant::now() + Duration::from_millis(6)))
        }));
    }
}

fn main() -> Result<(), Box<dyn Error>> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let value = |flag: &str| {
        let at = args.iter().position(|arg| arg == flag)?;
        args.get(at + 1).cloned()
    };
    let options = Options {
        url: args.first().filter(|arg| !arg.starts_with("--")).cloned(),
        checks: value("--check").map(PathBuf::from),
        picture: value("--picture").map(PathBuf::from),
        profile: value("--profile").map_or_else(
            || std::env::temp_dir().join("blitz-webview2-prototype"),
            PathBuf::from,
        ),
        copy: args.iter().any(|arg| arg == "--copy"),
    };
    let event_loop = EventLoop::with_user_event().build()?;
    let mut app = App {
        proxy: event_loop.create_proxy(),
        options,
        controller: None,
        ui: Ui::new(),
        model: UiModel::default(),
        shell: None,
        _filters: None,
        viewport: None,
        modifiers: ModifiersState::empty(),
        pointer: (-1.0, -1.0),
        in_page: false,
        page_drag: false,
        buttons: 0,
        page_cursor: PageCursor::Default,
        page_focused: false,
        news: Vec::new(),
        next_paint: None,
        started: Instant::now(),
        painted: (0, Duration::ZERO),
        error: None,
    };
    event_loop.run_app(&mut app)?;
    app.error.take().map_or(Ok(()), Err)
}
