# servo-paint 0.9.0, patched for Blitz

A copy of [`servo-paint` 0.9.0](https://crates.io/crates/servo-paint/0.9.0) (Servo commit
`d3c09dcb1e33f1106af961a2bb2e9db953b1edf8`, MPL-2.0) with one addition: `request_memory_release()`.
Servo never tells WebRender to free its caches, and has no way to ask.

Every change is marked `BLITZ` in `Cargo.toml`, `lib.rs` and `painter.rs`. When asked, a painter with no frame
under way sends WebRender's memory-pressure message and frees the textures. WebRender drops its
current frame too, so the painter keeps the picture already in the rendering context until the page
draws again.

To move to a new Servo version, copy the published crate over this folder, make the `BLITZ` changes
again, and check them with `scripts/memory.py`. Delete the folder and the `[patch.crates-io]` entry
if Servo gains the same feature.
