//! Picks the web engine: `WebView2` on Windows, Servo everywhere else. Cargo's own default features
//! can't depend on the system.
//!
//! The code asks for `servo`, `webview2`, or `pages` for either.

use std::env;

fn main() {
    println!("cargo::rerun-if-changed=build.rs");
    for name in ["pages", "servo", "webview2"] {
        println!("cargo::rustc-check-cfg=cfg({name})");
    }
    let has = |feature: &str| env::var_os(format!("CARGO_FEATURE_{feature}")).is_some();
    let on_windows = env::var("CARGO_CFG_TARGET_OS").is_ok_and(|os| os == "windows");
    let webview2 = has("WEB_ENGINE") && on_windows;
    let servo = has("SERVO_BACKEND") || (has("WEB_ENGINE") && !on_windows);
    for (name, is_on) in [
        ("pages", servo || webview2),
        ("servo", servo),
        ("webview2", webview2),
    ] {
        if is_on {
            println!("cargo::rustc-cfg={name}");
        }
    }
}
