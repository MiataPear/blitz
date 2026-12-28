//! Headless verification, DHAT profiling, and interactive demo binary for Blitz Core Backend.

mod demo;

use std::env;
use std::time::{SystemTime, UNIX_EPOCH};

use blitz_config::BlitzConfig;
use blitz_engine::{EngineConfig, MockEngine};
use blitz_runtime::{BrowserCommand, BrowserController};
use blitz_storage::Storage;

#[cfg(feature = "dhat-heap")]
#[global_allocator]
static ALLOC: dhat::Alloc = dhat::Alloc;

fn unix_now_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs())
}

fn main() {
    #[cfg(feature = "dhat-heap")]
    let _profiler = dhat::Profiler::new_heap();

    let args: Vec<String> = env::args().collect();
    if args.iter().any(|arg| arg == "--help" || arg == "-h") {
        println!(
            "blitz-backend: Blitz Core Backend verification, DHAT profiler, & interactive demo"
        );
        println!("Usage:");
        println!("  blitz-backend --smoke              Run headless backend verification");
        println!("  blitz-backend --demo [--port 7878] Start interactive web demo on localhost");
        println!("  blitz-backend --cli                Start interactive terminal REPL");
        return;
    }

    if args.iter().any(|arg| arg == "--demo") {
        let port = args
            .iter()
            .position(|arg| arg == "--port")
            .and_then(|idx| args.get(idx + 1))
            .and_then(|raw| raw.parse::<u16>().ok())
            .unwrap_or(7878);
        if let Err(err) = demo::run_web_demo(port) {
            eprintln!("blitz-backend demo failed: {err}");
            std::process::exit(1);
        }
        return;
    }

    if args.iter().any(|arg| arg == "--cli") {
        demo::run_cli_repl();
        return;
    }

    run_smoke();
}

fn run_smoke() {
    let now = unix_now_secs();
    let config = BlitzConfig::default();
    let storage = Storage::open_in_memory().expect("initialize in-memory sqlite");
    let engine = MockEngine::new(EngineConfig::from(&config.security));
    let mut controller = BrowserController::new(config.clone(), storage, engine);

    controller
        .dispatch(
            BrowserCommand::OpenTab {
                url: config.general.homepage.clone(),
                title: Some("Servo Engine".to_string()),
                activate: true,
            },
            now,
        )
        .expect("open active tab");

    controller
        .dispatch(
            BrowserCommand::OpenTab {
                url: "https://doc.rust-lang.org".to_string(),
                title: Some("Rust Docs".to_string()),
                activate: false,
            },
            now + 1,
        )
        .expect("open lazy background tab");

    controller
        .dispatch(
            BrowserCommand::OpenTab {
                url: "https://github.com/MiataPear/blitz".to_string(),
                title: Some("MiataPear/blitz".to_string()),
                activate: true,
            },
            now + 2,
        )
        .expect("open third tab");

    let first_tab = controller.snapshot().tabs[0].id;
    controller
        .dispatch(BrowserCommand::ActivateTab(first_tab), now + 5)
        .expect("activate first tab");
    controller
        .dispatch(
            BrowserCommand::TickHibernation,
            now + config.performance.hibernate_after_secs + 30,
        )
        .expect("run idle hibernation sweep");

    controller.cache_put("favicon:servo.org", vec![0_u8; 512]);
    controller
        .dispatch(BrowserCommand::SaveSession, now + 400)
        .expect("persist lazy session");
    controller.spin_engine();

    let snap = controller.snapshot();
    println!(
        "blitz-backend smoke OK | backend='{}' | isolation={:?} | tabs={} (live={}, webviews={}) | \
         cache={}/{} bytes",
        snap.engine_backend,
        snap.isolation_mode,
        snap.tabs.len(),
        snap.live_tab_count,
        snap.live_webview_count,
        snap.cache_bytes,
        snap.cache_max_bytes,
    );
}
