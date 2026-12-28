//! Servo + SpiderMonkey embedding integration boundary.
//!
//! When the `servo` crate and its platform build prerequisites are wired in
//! (Xcode CLT on macOS; MSVC v143 + Windows SDK + ATL on Windows; `uv` + Servo deps),
//! this module implements [`crate::WebEngine`] using:
//!
//! 1. `EventLoopWaker` bridged to `winit::event_loop::EventLoopProxy` to drive
//!    `Servo::spin_event_loop()` on demand without busy polling.
//! 2. `ServoBuilder` configured with `--multiprocess` / sandboxing based on [`crate::EngineConfig`].
//! 3. `RenderingContext` (`OffscreenRenderingContext` / `WindowRenderingContext` or
//!    `SoftwareRenderingContext` in headless Docker CI) composited beneath Blitz's
//!    `FemtoVG` UI chrome.
//! 4. One Servo `WebView` per live (non-hibernated) [`blitz_core::TabId`], destroyed cleanly
//!    when [`blitz_core::TabManager`] hibernates or closes a tab.
//! 5. `WebViewDelegate::load_web_resource` asking the attached [`blitz_adblock::ContentBlocker`]
//!    about every request and cancelling what it blocks. `docs/adblock.md` has the steps.

use crate::{EngineConfig, EngineError};

/// Placeholder handle documenting the future `servo::Servo` embedder entry point.
#[derive(Debug)]
pub struct ServoEmbedderPlaceholder {
    config: EngineConfig,
}

impl ServoEmbedderPlaceholder {
    /// Attempt to initialize the Servo engine backend.
    pub fn try_new(config: EngineConfig) -> Result<Self, EngineError> {
        let _ = config;
        Err(EngineError::ServoUnavailable)
    }

    #[must_use]
    pub const fn config(&self) -> &EngineConfig {
        &self.config
    }
}
