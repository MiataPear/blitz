# servo-paint 0.9.0, patched for Blitz

A copy of [`servo-paint` 0.9.0](https://crates.io/crates/servo-paint/0.9.0) (Servo commit
`d3c09dcb1e33f1106af961a2bb2e9db953b1edf8`, MPL-2.0) with four changes.

**`request_memory_release()`.** Servo never tells WebRender to free its caches, and has no way to ask.

When asked, a painter with no frame
under way sends WebRender's memory-pressure message and frees the textures. WebRender drops its
current frame too, so the painter keeps the picture already in the rendering context until the page
draws again.

**Paused animations.** A page with one endless CSS animation redraws forever and never gets to free
anything. CSS animations stop 20 seconds after the last input to the page. They go on at the next
input, or for 5 seconds when the page changes and something in it moves that will stop by itself, such as
a fade. A new page gets the full 20 seconds. Before
the next memory release, one more frame is drawn, so nothing that was fading in stays invisible. Pages that use `requestAnimationFrame` are left alone. While paused, the
painter does not ask the script for the cursor either: that alone makes it draw the animations again.

**Large pictures on demand.** `pictures.rs` gives WebRender the pixels of large pictures only when it
draws them. See `vendor/servo-pixels/README.md`.

**Smaller shared textures.** WebRender collects glyphs and small images in textures 1024 pixels wide
instead of 2048. Pages that need more get more of them.

Every change is marked `BLITZ` in `Cargo.toml`, `lib.rs`, `painter.rs`, `pictures.rs` and `refresh_driver.rs`.

To move to a new Servo version, copy the published crate over this folder, make the `BLITZ` changes
again, and check them with `scripts/memory.py`. Delete the folder and the `[patch.crates-io]` entry
if Servo gains the same features.
