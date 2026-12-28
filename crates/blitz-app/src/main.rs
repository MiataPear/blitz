//! The Blitz desktop browser: a native window around `blitz-ui`, driven by `blitz-runtime`.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod app;
mod backend;
#[cfg(feature = "capture")]
mod capture;
mod gl;

use std::error::Error;

use winit::event_loop::EventLoop;

use crate::app::{App, UserEvent};
use crate::backend::Backend;

#[cfg(feature = "dhat-heap")]
#[global_allocator]
static ALLOC: dhat::Alloc = dhat::Alloc;

const HELP: &str = "Usage: blitz [--version] [--help]

Set BLITZ_PROFILE to a folder to keep settings, history, and bookmarks there.";

fn main() -> Result<(), Box<dyn Error>> {
    #[cfg(feature = "dhat-heap")]
    let _profiler = dhat::Profiler::new_heap();

    let args: Vec<String> = std::env::args().skip(1).collect();
    let has = |flag: &str| args.iter().any(|arg| arg == flag);
    if has("--help") || has("-h") {
        println!("{HELP}");
        return Ok(());
    }
    if has("--version") {
        println!("blitz {}", env!("CARGO_PKG_VERSION"));
        return Ok(());
    }

    let event_loop = EventLoop::with_user_event().build()?;
    let proxy = event_loop.create_proxy();
    #[cfg(feature = "capture")]
    if let Some(capture) = capture::Capture::from_args(&args) {
        let mut app = App::new(capture.backend(), proxy);
        app.capture = Some(capture);
        event_loop.run_app(&mut app)?;
        return app.finish();
    }
    let mut backend = Backend::open();
    let updates = proxy.clone();
    backend.start_filter_updates(move |update| {
        // Fails only while Blitz is closing, when filters no longer matter.
        let _ = updates.send_event(UserEvent::Filters(update));
    });
    let mut app = App::new(backend, proxy);
    event_loop.run_app(&mut app)?;
    app.finish()
}
