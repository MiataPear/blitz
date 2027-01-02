//! What draws the window. Which one depends on the web engine, as that decides who puts the page and
//! the interface together.

use std::error::Error;

use femtovg::renderer::OpenGl;
use femtovg::{Canvas, RenderTarget};

use crate::gl::Gpu;
#[cfg(webview2)]
use crate::layers::Layers;

pub enum Screen {
    /// Blitz draws the page, which Servo hands over, and the interface over it.
    Gpu(Box<Gpu>),
    /// Blitz draws the interface only, and Windows lays it over `WebView2`'s page.
    #[cfg(webview2)]
    Layers(Box<Layers>),
}

impl Screen {
    pub const fn canvas(&mut self) -> &mut Canvas<OpenGl> {
        match self {
            Self::Gpu(gpu) => &mut gpu.canvas,
            #[cfg(webview2)]
            Self::Layers(layers) => &mut layers.canvas,
        }
    }

    /// What `FemtoVG` should draw the interface into.
    #[cfg_attr(
        not(webview2),
        allow(clippy::unnecessary_wraps) // Only the other kind of screen can say no.
    )]
    pub fn chrome_target(
        &mut self,
        width: u32,
        height: u32,
    ) -> Result<RenderTarget, Box<dyn Error>> {
        match self {
            Self::Gpu(gpu) => Ok(gpu.chrome_target(width, height)),
            #[cfg(webview2)]
            Self::Layers(layers) => layers.target(width, height),
        }
    }

    /// Free what the interface is drawn into while nobody sees it.
    pub fn release_chrome_target(&mut self) {
        match self {
            Self::Gpu(gpu) => gpu.release_chrome_target(),
            #[cfg(webview2)]
            Self::Layers(layers) => layers.release(),
        }
    }

    /// Size of the surface behind a window of this size.
    pub fn surface_size(&self, width: u32, height: u32) -> (u32, u32) {
        match self {
            Self::Gpu(gpu) => gpu.surface_size(width, height),
            #[cfg(webview2)]
            Self::Layers(_) => (width, height),
        }
    }

    pub fn resize(&self, width: u32, height: u32) {
        match self {
            Self::Gpu(gpu) => gpu.resize(width, height),
            // The layers follow when the interface is drawn next.
            #[cfg(webview2)]
            Self::Layers(_) => {}
        }
    }

    /// The part that draws pages too, if Blitz does that itself.
    #[cfg_attr(
        not(webview2),
        allow(clippy::unnecessary_wraps) // Only the other kind of screen can say no.
    )]
    pub const fn draws_pages(&self) -> Option<&Gpu> {
        match self {
            Self::Gpu(gpu) => Some(gpu),
            #[cfg(webview2)]
            Self::Layers(_) => None,
        }
    }

    pub fn present(&self) -> Result<(), Box<dyn Error>> {
        match self {
            Self::Gpu(gpu) => gpu.present(),
            #[cfg(webview2)]
            Self::Layers(layers) => layers.present(),
        }
    }
}
