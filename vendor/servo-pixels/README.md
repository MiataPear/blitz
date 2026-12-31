# servo-pixels 0.9.0, patched for Blitz

A copy of [`servo-pixels` 0.9.0](https://crates.io/crates/servo-pixels/0.9.0) (MPL-2.0), without its
tests and benchmarks, with one change: a large picture is made smaller right after it is decoded.

Servo keeps every picture at full size for as long as the page is open, 4 bytes for each pixel. A
47-megapixel photo takes 183 MB, however small it is on the page. Here the shorter side is kept at
1600 pixels at most, which still fills a large window. The page sees the original size, so its layout
does not change, and a canvas gets the picture stretched back. Animated pictures are left alone.

Every change is marked `BLITZ` in `lib.rs` and `decoding.rs`. To move to a new Servo version, copy the
published crate over this folder and make them again.
