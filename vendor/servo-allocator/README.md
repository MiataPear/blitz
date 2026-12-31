# servo-allocator 0.9.0, patched for Blitz

A copy of [`servo-allocator` 0.9.0](https://crates.io/crates/servo-allocator/0.9.0) (MPL-2.0) with one
change: on macOS, blocks of 1 MiB and more are mapped straight from the system (`large_blocks.rs`).

The system's `malloc` keeps large freed blocks for a while, and they still count as memory in use. On
nasa.gov that was 585 MB of 1,107 MB. A mapping is gone as soon as it is freed.

Every change is marked `BLITZ`. To move to a new Servo version, copy the published crate over this
folder and make them again.
