# WebView2 prototype

A trial of [WebView2](https://learn.microsoft.com/microsoft-edge/webview2/), the Chromium that comes
with Windows, as Blitz's engine. It asks one question: can Blitz keep its own interface, ad blocker
and Bolt's guard when Chromium shows the pages? Servo stays Blitz's engine. This crate is a workspace
of its own, so nothing in Blitz depends on it, and building it does not build Servo.

```powershell
cargo run --release -- https://www.youtube.com
```

It keeps its files in `%TEMP%\blitz-webview2-prototype`, not in your Blitz profile.

## How it works

- **`src/engine.rs`** implements Blitz's `WebEngine` with WebView2. `blitz-runtime`, `blitz-ui` and
  `blitz-adblock` are used as they are.
- **`src/layers.rs`** stacks two layers with DirectComposition: the page, and the interface over it.
  FemtoVG draws the interface with OpenGL into a texture that Direct3D shares
  (`WGL_NV_DX_interop2`), or through main memory where that is missing (`--copy` forces it).
- **Ads:** every request, also of workers, goes through `ContentBlocker`. A blocked one is answered
  with "403" and never leaves.
- **Bolt's guard:** a request for a page waits on a deferral until `answer_held`. A refused one is
  answered with "204", so the page before stays. WebView2 does not report the first page of a new
  window there, so the DevTools' `Fetch` stops that one and Blitz asks for it anew.

## Checks

```powershell
cargo run --release -- --check out
```

This runs out of sight, saves pictures to `out`, and ends with an error if a check failed.
`BLITZ_CHECKS` picks some of `layers,guard,ads,sites`. `BLITZ_PAGES` adds pages to visit, as
`name=address;name=address`. A YouTube video among them has to play, for which
`WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS` needs `--autoplay-policy=no-user-gesture-required`.

## What it lacks

- Bolt reading pages and acting on them (`page_request`), and Blitz's own dialogs, dropdowns and
  downloads. WebView2's own show instead.
- Settings, a saved session, the assistant and voice: the interface shows them, but they are not
  connected.
- A page can tell that a request was blocked by the answer "403". With Servo it fails instead.
- A held first page of a new window loses its `Referer`.
- Anything but Windows.
