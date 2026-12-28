//! OpenGL window setup.
#![allow(unsafe_code)] // Creating GL contexts and loading GL functions is inherently unsafe FFI.

use std::error::Error;
use std::num::NonZeroU32;

use femtovg::renderer::OpenGl;
use femtovg::{Canvas, TextContext};
use glutin::config::{Config, ConfigTemplateBuilder, GlConfig};
use glutin::context::{ContextApi, ContextAttributesBuilder, PossiblyCurrentContext};
use glutin::display::{GetGlDisplay, GlDisplay};
use glutin::prelude::{GlSurface, NotCurrentGlContext};
use glutin::surface::{Surface, SurfaceAttributesBuilder, SwapInterval, WindowSurface};
use glutin_winit::{DisplayBuilder, GlWindow};
use raw_window_handle::HasWindowHandle;
use winit::event_loop::ActiveEventLoop;
use winit::window::{Window, WindowAttributes};

/// The GPU objects behind a window. Field order matters: the canvas must drop before the context.
pub struct Gpu {
    pub canvas: Canvas<OpenGl>,
    surface: Surface<WindowSurface>,
    context: PossiblyCurrentContext,
}

impl Gpu {
    /// Create a window together with an OpenGL canvas that fills it.
    pub fn create(
        event_loop: &ActiveEventLoop,
        attributes: WindowAttributes,
        text: TextContext,
    ) -> Result<(Window, Self), Box<dyn Error>> {
        // FemtoVG antialiases on its own and needs a stencil buffer, so skip multisampling.
        let template = ConfigTemplateBuilder::new().with_stencil_size(8);
        let (window, config) = DisplayBuilder::new()
            .with_window_attributes(Some(attributes))
            .build(event_loop, template, pick_config)?;
        let window = window.ok_or("the display did not provide a window")?;
        let handle = window.window_handle()?.as_raw();
        let display = config.display();

        let desktop = ContextAttributesBuilder::new().build(Some(handle));
        let embedded = ContextAttributesBuilder::new()
            .with_context_api(ContextApi::Gles(None))
            .build(Some(handle));
        // SAFETY: `handle` comes from `window`, which outlives the context (the app drops `Gpu`
        // first).
        let context = unsafe {
            display
                .create_context(&config, &desktop)
                .or_else(|_| display.create_context(&config, &embedded))?
        };

        let surface_attributes =
            window.build_surface_attributes(SurfaceAttributesBuilder::default())?;
        // SAFETY: the attributes were built from the same live window.
        let surface = unsafe { display.create_window_surface(&config, &surface_attributes)? };
        let context = context.make_current(&surface)?;
        // Vsync is a preference; drivers that refuse it still work.
        let _ = surface.set_swap_interval(&context, SwapInterval::Wait(NonZeroU32::MIN));

        // SAFETY: the context is current on this thread, so the loaded pointers match it.
        let renderer =
            unsafe { OpenGl::new_from_function_cstr(|name| display.get_proc_address(name))? };
        let canvas = Canvas::new_with_text_context(renderer, text)?;
        Ok((
            window,
            Self {
                canvas,
                surface,
                context,
            },
        ))
    }

    pub fn resize(&self, width: u32, height: u32) {
        if let (Some(width), Some(height)) = (NonZeroU32::new(width), NonZeroU32::new(height)) {
            self.surface.resize(&self.context, width, height);
        }
    }

    pub fn present(&self) -> Result<(), glutin::error::Error> {
        self.surface.swap_buffers(&self.context)
    }
}

/// Prefer the configuration with the fewest samples: extra ones only cost memory.
fn pick_config(configs: Box<dyn Iterator<Item = Config> + '_>) -> Config {
    configs
        .min_by_key(GlConfig::num_samples)
        .expect("the display offers at least one OpenGL configuration")
}
