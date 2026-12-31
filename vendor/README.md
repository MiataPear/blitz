# Altered copies of Servo 0.9.0

Blitz uses Servo as it is, except for these four crates. `[patch.crates-io]` in the main `Cargo.toml`
puts them in place of the published ones. All stay under the MPL-2.0, like the originals. Every
change has a comment that starts with `Blitz:`.

| Crate | Change | Why |
|---|---|---|
| `servo-layout` | `display_list/background.rs` paints boxes that have a background color and a `mask-image` that is a picture, and `display_list/mod.rs` calls it | Servo has no masks. Icons made this way, as on Wikipedia, didn't show |
| `servo-layout` | `container_queries.rs` measures the containers of `@container` rules after each layout, and `layout_impl.rs` styles and lays out again while a size changed. `context.rs` and `traversal.rs` note whether a page has containers | Servo leaves out container queries. Google's results pages need them |
| `servo-layout` | `style_ext.rs`, `layout_box_base.rs` and `formatting_contexts.rs` keep the size of a container independent of its contents | Otherwise a query could change the size that it asks about |
| `stylo` | `rule_parser.rs`, `shorthands.toml`, `shorthands.rs` and `length.rs` accept `@container`, the property `container` and the units `cqw`, `cqh`, `cqi`, `cqb`, `cqmin` and `cqmax`. `data.rs` holds the measured size and tells styles that nobody has seen yet, `sharing/` keeps containers of different sizes from sharing styles, and `longhands.toml` rebuilds a box that becomes a container | The same. Servo builds have the code, but switched off |
| `servo-script` | `servo_dangerous_style_element.rs` hands the measured size to the styles, and rebuilds a box that starts or stops being a container. `cssrule.rs` and `csssupportsrule.rs` show `@container` rules to scripts, as `CSSSupportsRule` | Without this, both stop the page |
| `stylo`, `servo-script` | `lib.rs` allows warnings | Cargo shows warnings of crates in this folder |
| `servo-paint` | `webview_renderer.rs` lets clicks and keys reach a page that is hidden | Bolt's agents work in tabs that you don't look at |
| `servo-paint` | `lib.rs` allows unused imports | Cargo shows warnings of crates in this folder |

Masks that are gradients or `<mask>` elements, and masks on boxes with a background picture, are
still ignored, as in Servo itself. Pages can only use masks
because `servo_backend.rs` turns on `layout.css.masking.enabled`.

Container queries about styles or scrolling, the script interface `CSSContainerRule`, and the
properties `contain` and `content-visibility` are still missing. `servo_backend.rs` turns on
`layout_css_container_queries_enabled`. Once Servo closes
[issue 43346](https://github.com/servo/servo/issues/43346), `stylo` and `servo-script` can go.

## With a new Servo version

1. See whether Servo does it itself by now. If so, delete the copy and its line in `Cargo.toml`.
2. Otherwise replace the copy with the new published crate, without `.cargo-ok`,
   `.cargo_vcs_info.json`, `Cargo.lock` and `Cargo.toml.orig`, and make the changes again.
3. Run the tests `servo_masks`, `servo_containers`, `servo_wpt` and `servo_page` of `blitz-engine`. They fail without the changes.
