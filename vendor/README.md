# Altered copies of Servo 0.9.0

Blitz uses Servo as it is, except for these two crates. `[patch.crates-io]` in the main `Cargo.toml`
puts them in place of the published ones. Both stay under the MPL-2.0, like the originals. Every
change has a comment that starts with `Blitz:`.

| Crate | Change | Why |
|---|---|---|
| `servo-layout` | `display_list/background.rs` paints boxes that have a background color and a `mask-image` that is a picture, and `display_list/mod.rs` calls it | Servo has no masks. Icons made this way, as on Wikipedia, didn't show |
| `servo-paint` | `webview_renderer.rs` lets clicks and keys reach a page that is hidden | Bolt's agents work in tabs that you don't look at |
| `servo-paint` | `lib.rs` allows unused imports | Cargo shows warnings of crates in this folder |

Masks that are gradients or `<mask>` elements, and masks on boxes with a background picture, are
still ignored, as in Servo itself. Pages can only use masks
because `servo_backend.rs` turns on `layout.css.masking.enabled`.

## With a new Servo version

1. See whether Servo does it itself by now. If so, delete the copy and its line in `Cargo.toml`.
2. Otherwise replace the copy with the new published crate, without `.cargo-ok`,
   `.cargo_vcs_info.json`, `Cargo.lock` and `Cargo.toml.orig`, and make the changes again.
3. Run the tests `servo_masks` and `servo_page` of `blitz-engine`. They fail without the changes.
