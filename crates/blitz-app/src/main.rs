//! The Blitz desktop browser: a native window around `blitz-ui`, driven by `blitz-runtime`
//! and Servo + SpiderMonkey (`servo-backend`).
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod app;
mod backend;
#[cfg(feature = "capture")]
mod capture;
#[cfg(feature = "capture")]
mod demo;
mod gl;
#[cfg(feature = "servo-backend")]
mod input;
mod pace;
#[cfg(feature = "capture")]
mod picker;
mod shaders;

use std::error::Error;

use winit::event_loop::EventLoop;

use crate::app::{App, UserEvent};
use crate::backend::Backend;

#[cfg(all(feature = "dhat-heap", not(feature = "servo-backend")))]
#[global_allocator]
static ALLOC: dhat::Alloc = dhat::Alloc;

const HELP: &str = "Usage: blitz [--version] [--help]

Set BLITZ_PROFILE to a folder to keep settings, history, and bookmarks there.";

fn main() -> Result<(), Box<dyn Error>> {
    #[cfg(all(feature = "dhat-heap", not(feature = "servo-backend")))]
    let _profiler = dhat::Profiler::new_heap();

    let args: Vec<String> = std::env::args().skip(1).collect();

    // Servo multiprocess content worker entry point (when multiprocess mode is enabled).
    #[cfg(feature = "servo-backend")]
    if let Some(pos) = args.iter().position(|arg| arg == "--content-process")
        && let Some(token) = args.get(pos + 1)
    {
        blitz_runtime::blitz_engine::servo_backend::ensure_crypto_provider();
        blitz_runtime::blitz_engine::servo::run_content_process(token.clone());
        return Ok(());
    }

    let has = |flag: &str| args.iter().any(|arg| arg == flag);
    if has("--help") || has("-h") {
        println!("{HELP}");
        return Ok(());
    }
    if has("--version") {
        println!("blitz {}", env!("CARGO_PKG_VERSION"));
        return Ok(());
    }

    #[cfg(feature = "servo-backend")]
    blitz_runtime::blitz_engine::servo_backend::ensure_crypto_provider();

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
