const WHITE: [u8; 3] = [255, 255, 255];

#[test]
#[ignore = "requires a local display/GL connection; run explicitly with --ignored"]
fn servo_pages_default_to_white_and_new_tabs_do_not_flash() {
    ensure_crypto_provider();
    let servo = ServoBuilder::default()
        .opts(build_low_ram_opts())
        .preferences(build_low_ram_preferences(EngineConfig::from(
            &BlitzConfig::default(),
        )))
        .event_loop_waker(Box::new(TestWaker))
        .build();
    let shared = Rc::new(SharedState::new());
    let delegate = Rc::new(BlitzWebViewDelegate {
        shared: Rc::clone(&shared),
        on_frame_ready: Rc::new(|| {}),
    });
    // Tabs share one surface, as they do in Blitz, so each one also hears of the others' frames.
    let size = dpi::PhysicalSize::new(320, 240);
    let surface = Rc::new(servo::SoftwareRenderingContext::new(size).unwrap());
    let page = |body: &str| Url::parse(&format!("data:text/html,<!doctype html>{body}")).unwrap();
    let open = |body: &str| {
        let webview = WebViewBuilder::new(&servo, Rc::clone(&surface) as Rc<dyn RenderingContext>)
            .url(page(body))
            .delegate(Rc::clone(&delegate) as Rc<dyn WebViewDelegate>)
            .build();
        let blank = BlankTab::default();
        shared.blank_tabs.borrow_mut().insert(webview.id(), blank);
        webview.show();
        webview
    };
    // Colors a person would see at the corner of the page, until `last` appears.
    let watch = |webview: &WebView, last: [u8; 3]| {
        let deadline = Instant::now() + Duration::from_secs(20);
        let mut seen: Vec<[u8; 3]> = Vec::new();
        while seen.last() != Some(&last) {
            assert!(Instant::now() < deadline, "never saw {last:?}: {seen:?}");
            servo.spin_event_loop();
            surface.make_current().unwrap();
            webview.paint();
            if shared.shows_page(webview, surface.as_ref()) {
                let corner = Box2D::from_origin_and_size(
                    euclid::Point2D::new(300, 10),
                    euclid::Size2D::new(1, 1),
                );
                let [r, g, b, _] = surface.read_to_image(corner).unwrap().get_pixel(0, 0).0;
                if seen.last() != Some(&[r, g, b]) {
                    seen.push([r, g, b]);
                }
            }
            thread::sleep(Duration::from_millis(1));
        }
        seen
    };

    let blue = [0x12, 0x34, 0x56];
    let blue_page = "<style>html{background:rgb(18,52,86)}</style><p>Blue";
    let plain = open("<p>No background");
    assert_eq!(watch(&plain, WHITE), [WHITE]);
    plain.hide();
    let empty = open("");
    assert_eq!(watch(&empty, WHITE), [WHITE], "blank pages still appear");
    empty.hide();
    let colored = open(blue_page);
    assert_eq!(watch(&colored, blue), [blue], "a new tab must not flash");
    colored.load(page("<p>No background"));
    assert_eq!(watch(&colored, WHITE), [blue, WHITE]);
}
