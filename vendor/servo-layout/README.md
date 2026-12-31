# servo-layout 0.9.0, patched for Blitz

A copy of [`servo-layout` 0.9.0](https://crates.io/crates/servo-layout/0.9.0) (Servo commit
`d3c09dcb1e33f1106af961a2bb2e9db953b1edf8`, MPL-2.0) without its tests, with three changes.

**Icons cut out of a color.** Many sites draw an icon as a background color seen through a picture in
`mask-image`. Servo can read that property but does not draw it, so every such icon was a black square.
Here the picture is drawn in the background color. `mask-size`, `mask-position`, `mask-repeat`,
`mask-clip` and `mask-origin` work as well.

Gradients as masks are not supported, and a mask affects nothing but the background color: not text,
borders or background pictures.

Pages can only use the property because `blitz-engine` turns on `layout.css.masking.enabled`.

**Animations that end.** Layout notes when a page it sends has a transition or animation that stops by
itself. `servo-paint` uses that to decide whether paused animations start again.

**Endless animations stand still.** While `servo-paint` pauses the animations, layout pauses the endless
ones the way `animation-play-state` does. Otherwise each timer of the page would draw their next frame,
and the memory for drawing would fill up again. They go on from where they stopped,
except those the page paused itself.

Every change is marked `BLITZ` in `layout_impl.rs`, `display_list/background.rs` and `display_list/mod.rs`.

To move to a new Servo version, copy the published crate over this folder and make the `BLITZ` changes
again. Delete the folder and the `[patch.crates-io]` entry once Servo draws masks itself.
