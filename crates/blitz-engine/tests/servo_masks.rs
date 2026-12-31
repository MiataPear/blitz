//! Icons that pages cut out of a coloured box with `mask-image`, drawn by a real, windowless Servo.
//!
//! Servo starts once per process, so this has a test program of its own.

use std::rc::Rc;
use std::thread;
use std::time::{Duration, Instant};

use blitz_core::TabId;
use blitz_engine::servo::{
    DeviceIntPoint, DeviceIntRect, DeviceIntSize, EventLoopWaker, RenderingContext,
    SoftwareRenderingContext,
};
use blitz_engine::{EngineConfig, IsolationMode, ServoEngine, ViewportRect, WebEngine, dpi};

const PATIENCE: Duration = Duration::from_secs(15);
const VIEW: ViewportRect = ViewportRect {
    x: 0,
    y: 0,
    width: 400,
    height: 200,
};

/// Boxes of 40 by 40 pixels, side by side. The masks are black where they let the colour through.
const PAGE: &str = r##"<!doctype html><style>
body { margin: 0; background: white }
i { position: absolute; top: 0; width: 40px; height: 40px; background-color: rgb(255, 0, 0) }
#half { left: 0; mask-image: url("data:image/svg+xml,%3Csvg xmlns='http://www.w3.org/2000/svg' width='40' height='40'%3E%3Cpath d='M0 0h40v20H0z'/%3E%3C/svg%3E") }
#placed { left: 50px; -webkit-mask: url("data:image/svg+xml,%3Csvg xmlns='http://www.w3.org/2000/svg' width='40' height='40'%3E%3Cpath d='M0 0h40v40H0z'/%3E%3C/svg%3E") no-repeat right bottom / 20px }
#empty { left: 100px; mask-image: url("data:image/svg+xml,%3Csvg xmlns='http://www.w3.org/2000/svg' width='40' height='40'/%3E") }
#plain { left: 150px }
#element { left: 200px; mask-image: url("#nothing") }
#guarded { left: 250px; background-color: rgb(0, 0, 255) }
@supports (mask-image: none) { #guarded { background-color: rgb(0, 128, 0) } }
</style><i id=half></i><i id=placed></i><i id=empty></i><i id=plain></i><i id=element></i><i id=guarded></i>"##;

const RED: [u8; 3] = [255, 0, 0];
const WHITE: [u8; 3] = [255, 255, 255];
const GREEN: [u8; 3] = [0, 128, 0];

/// What a place on the page shows, by a name for it.
const EXPECTED: [(&str, (usize, usize), [u8; 3]); 9] = [
    ("the kept half", (20, 10), RED),
    ("the half that is cut away", (20, 30), WHITE),
    ("a corner without the small mask", (60, 10), WHITE),
    ("the small mask in its corner", (80, 30), RED),
    ("beside the small mask, not repeated", (60, 30), WHITE),
    ("a mask with nothing in it", (120, 20), WHITE),
    ("a box without a mask", (170, 20), RED),
    ("a mask that isn't a picture", (220, 20), RED),
    ("what a page does if masks work", (270, 20), GREEN),
];

struct NoWaker;

impl EventLoopWaker for NoWaker {
    fn clone_box(&self) -> Box<dyn EventLoopWaker> {
        Box::new(Self)
    }

    fn wake(&self) {}
}

#[test]
#[ignore = "starts Servo"]
fn icons_are_cut_out_of_their_boxes() {
    let size = dpi::PhysicalSize::new(VIEW.width, VIEW.height);
    let context: Rc<dyn RenderingContext> =
        Rc::new(SoftwareRenderingContext::new(size).expect("a software renderer"));
    let config = EngineConfig {
        isolation: IsolationMode::SingleProcess,
        enable_sandbox: false,
        https_first: false,
        http_disk_cache_path: None,
    };
    let mut engine = ServoEngine::headless(config, Rc::clone(&context), Box::new(NoWaker));
    let page = PAGE.replace('%', "%25").replace('#', "%23");
    engine
        .create_webview(TabId(1), &format!("data:text/html,{page}"), VIEW)
        .expect("a web view");

    let whole = DeviceIntRect::from_origin_and_size(
        DeviceIntPoint::zero(),
        DeviceIntSize::new(VIEW.width.cast_signed(), VIEW.height.cast_signed()),
    );
    let started = Instant::now();
    let mut wrong = vec!["nothing was drawn".to_string()];
    // Pictures come later than the page, so look again until all is right.
    while !wrong.is_empty() && started.elapsed() < PATIENCE {
        engine.spin_event_loop();
        if engine.paint_active() {
            let image = context.read_to_image(whole).expect("a picture");
            wrong = EXPECTED
                .iter()
                .filter_map(|(what, (x, y), wanted)| {
                    let at = (y * VIEW.width as usize + x) * 4;
                    let found = &image.as_raw()[at..at + 3];
                    (found != wanted).then(|| format!("{what}: {found:?}, not {wanted:?}"))
                })
                .collect();
        }
        thread::sleep(Duration::from_millis(5));
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
}
