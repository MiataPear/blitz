//! Servo startup preferences, kept separate so policy is testable without a GPU.

use crate::EngineConfig;
#[cfg(feature = "servo-backend")]
use servo::Preferences;
#[cfg(not(feature = "servo-backend"))]
use servo_config::prefs::Preferences;

/// Shown behind pages that set no background. Their default text is black, so it must be light.
const PAGE_BACKGROUND_RGBA: [f64; 4] = [1.0, 1.0, 1.0, 1.0];

pub(crate) fn build_low_ram_preferences(config: EngineConfig) -> Preferences {
    // Aggressive, layout-safe SpiderMonkey GC limits (keep compacting GC off per servo#47577),
    // lean HTTP memory cache, bounded worker pools, and a Servo 0.9 feature-accurate desktop
    // User-Agent (`Firefox/109.0`, the last release prior to CSS `@container` queries, which
    // Servo 0.9 does not yet evaluate in layout — preventing broken `@container`-gated layouts
    // such as Google Search's overlapping left AI-mode rail).
    let mut prefs = Preferences {
        js_mem_gc_empty_chunk_count_min: 0,
        js_mem_gc_high_frequency_heap_growth_max: 200,
        js_mem_gc_high_frequency_high_limit_mb: 256,
        js_mem_gc_high_frequency_low_limit_mb: 64,
        js_mem_gc_malloc_threshold_base_mb: 24,
        network_http_cache_size: 2000,
        network_enforce_tls_enabled: config.https_first,
        thread_pool_async_runtime_workers_max: 4,
        thread_pool_canvas_workers: 2,
        embedder_name: "Blitz".to_string(),
        user_agent: compatibility_user_agent().to_string(),
        shell_background_color_rgba: PAGE_BACKGROUND_RGBA,
        ..Preferences::default()
    };
    if config.privacy.reduce_device_exposure {
        // Apply at the engine boundary so pages and workers see the same capabilities.
        // Keep canvas/WebGL/audio intact; hiding these APIs is not fingerprint randomization.
        prefs.dom_gamepad_enabled = false;
        prefs.dom_webxr_enabled = false;
        prefs.dom_bluetooth_enabled = false;
        prefs.dom_webrtc_enabled = false;
        prefs.dom_webrtc_transceiver_enabled = false;
        prefs.dom_geolocation_enabled = false;
    }
    if let Ok(ua) = std::env::var("BLITZ_USER_AGENT")
        && !ua.trim().is_empty()
    {
        prefs.user_agent = ua;
    }
    prefs
}

const fn compatibility_user_agent() -> &'static str {
    if cfg!(target_os = "macos") {
        "Mozilla/5.0 (Macintosh; Intel Mac OS X 10.15; rv:109.0) Gecko/20100101 Firefox/109.0"
    } else if cfg!(target_os = "windows") {
        "Mozilla/5.0 (Windows NT 10.0; Win64; x64; rv:109.0) Gecko/20100101 Firefox/109.0"
    } else {
        "Mozilla/5.0 (X11; Linux x86_64; rv:109.0) Gecko/20100101 Firefox/109.0"
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use blitz_config::BlitzConfig;

    #[test]
    fn pages_without_a_background_are_white() {
        let prefs = build_low_ram_preferences(EngineConfig::from(&BlitzConfig::default()));
        assert_eq!(
            prefs.shell_background_color_rgba.map(f64::to_bits),
            [1.0_f64.to_bits(); 4]
        );
    }

    #[test]
    fn privacy_defaults_disable_device_enumeration_at_the_engine_boundary() {
        let config = BlitzConfig::default();
        let prefs = build_low_ram_preferences(EngineConfig::from(&config));
        assert!(!prefs.dom_gamepad_enabled);
        assert!(!prefs.dom_webxr_enabled);
        assert!(!prefs.dom_bluetooth_enabled);
        assert!(!prefs.dom_webrtc_enabled);
        assert!(prefs.network_enforce_tls_enabled);
    }

    #[test]
    fn device_privacy_can_be_disabled_without_changing_engine_defaults() {
        let mut config = BlitzConfig::default();
        config.privacy.reduce_device_exposure = false;
        let prefs = build_low_ram_preferences(EngineConfig::from(&config));
        let defaults = Preferences::default();
        assert_eq!(prefs.dom_gamepad_enabled, defaults.dom_gamepad_enabled);
        assert_eq!(prefs.dom_webxr_enabled, defaults.dom_webxr_enabled);
    }
}
