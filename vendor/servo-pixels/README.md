# servo-pixels 0.9.0, patched for Blitz

A copy of [`servo-pixels` 0.9.0](https://crates.io/crates/servo-pixels/0.9.0) (MPL-2.0), without its
tests and benchmarks, with two changes for large pictures. `animations.rs` has nothing to do with
pictures: it lets `servo-layout` and `servo-paint` tell each other about animations, because both use this crate.

## Smaller than the original

Servo keeps every picture at full size for as long as the page is open, 4 bytes for each pixel. A
47-megapixel photo takes 183 MB, however small it is on the page. Here the shorter side is kept at
1600 pixels at most, which still fills a large window. The page sees the original size, so its layout
does not change, and a canvas gets the picture stretched back. Animated pictures are left alone.

## Decoded only when drawn

Servo also keeps every picture decoded, even far outside the window. Here a picture of more than 1 MiB
of pixels is kept as the file it came in (`pictures.rs`). WebRender gets the pixels when it draws the
picture, through `pictures.rs` in `vendor/servo-paint`, which shows the picture's average color for the
moment it takes to decode. The 64 MiB of pixels used last stay ready, all pages together.

This needs Servo's single-process mode, the only one Blitz uses.

Every change is marked `BLITZ` in `lib.rs`, `decoding.rs` and `pictures.rs`. To move to a new Servo version, copy the
published crate over this folder, keep `animations.rs` and `pictures.rs`, and make them again.
