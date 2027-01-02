//! OpenGL window setup and zero-copy GPU compositor.
//!
//! - With `servo-backend` enabled (default): creates a single shared OpenGL 3.2 context via
//!   Servo's `WindowRenderingContext` (`surfman`). `FemtoVG` renders Blitz's chrome and popovers
//!   into its own offscreen RGBA8+stencil texture, Servo renders web content into its shared
//!   `OffscreenRenderingContext` FBO, and a lightweight fullscreen GPU pass alpha-composites
//!   Blitz chrome over the live web page directly onto the window FBO (0 CPU pixel copies).
//! - Without `servo-backend`: creates a lightweight `glutin` OpenGL context for fast UI-only
//!   testing and headless design review.
#![allow(unsafe_code)] // Creating GL contexts and loading GL functions is inherently unsafe FFI.

#[cfg(feature = "servo-backend")]
mod servo_gl {
    use std::error::Error;
    use std::rc::Rc;

    use blitz_runtime::blitz_engine::dpi::PhysicalSize as ServoPhysicalSize;
    use blitz_runtime::blitz_engine::servo::{
        OffscreenRenderingContext, RenderingContext, WindowRenderingContext,
    };
    use femtovg::renderer::OpenGl;
    use femtovg::{Canvas, ImageFlags, ImageId, PixelFormat, RenderTarget, TextContext};
    use raw_window_handle::{HasDisplayHandle, HasWindowHandle};
    use winit::event_loop::ActiveEventLoop;
    use winit::window::{Window, WindowAttributes};

    use crate::shaders;

    const GL_VERTEX_SHADER: u32 = 0x8B31;
    const GL_FRAGMENT_SHADER: u32 = 0x8B30;
    const GL_COMPILE_STATUS: u32 = 0x8B81;
    const GL_LINK_STATUS: u32 = 0x8B82;
    const GL_TEXTURE0: u32 = 0x84C0;
    const GL_TEXTURE_2D: u32 = 0x0DE1;
    const GL_BLEND: u32 = 0x0BE2;
    const GL_ONE: u32 = 1;
    const GL_ONE_MINUS_SRC_ALPHA: u32 = 0x0303;
    const GL_SCISSOR_TEST: u32 = 0x0C11;
    const GL_DEPTH_TEST: u32 = 0x0B71;
    const GL_STENCIL_TEST: u32 = 0x0B90;
    const GL_CULL_FACE: u32 = 0x0B44;
    const GL_COLOR_BUFFER_BIT: u32 = 0x0000_4000;
    const GL_TRIANGLES: u32 = 0x0004;
    const GL_FRAMEBUFFER: u32 = 0x8D40;
    const GL_RENDERBUFFER: u32 = 0x8D41;
    const GL_DEPTH_ATTACHMENT: u32 = 0x8D00;
    #[cfg(target_os = "macos")]
    const GL_DEPTH_STENCIL_ATTACHMENT: u32 = 0x821A;
    const GL_ATTACHMENT_OBJECT_TYPE: u32 = 0x8CD0;
    const GL_ATTACHMENT_OBJECT_NAME: u32 = 0x8CD1;
    const GL_DEPTH_COMPONENT24: u32 = 0x81A6;
    #[cfg(target_os = "macos")]
    const GL_DEPTH24_STENCIL8: u32 = 0x88F0;

    const COMPOSITE_VS: &str = "#version 150 core\n\
out vec2 v_uv;\n\
void main() {\n\
    vec2 pos = vec2((gl_VertexID == 1) ? 3.0 : -1.0, (gl_VertexID == 2) ? 3.0 : -1.0);\n\
    v_uv = pos * 0.5 + 0.5;\n\
    gl_Position = vec4(pos, 0.0, 1.0);\n\
}\n";

    const COMPOSITE_FS: &str = "#version 150 core\n\
in vec2 v_uv;\n\
uniform sampler2D u_tex;\n\
out vec4 o_color;\n\
void main() {\n\
    o_color = texture(u_tex, v_uv);\n\
}\n";

    /// Shared GPU resources. Field order matters: `canvas` and `offscreen` drop before `window_context`.
    pub struct Gpu {
        pub canvas: Canvas<OpenGl>,
        chrome_image: Option<(ImageId, u32, u32)>,
        composite_program: u32,
        composite_vao: u32,
        composite_tex_loc: i32,
        /// The page's depth buffer, while it is taken away to save memory.
        page_depth: Option<u32>,
        back_buffer_dropped: bool,
        offscreen: Rc<OffscreenRenderingContext>,
        window_context: Rc<WindowRenderingContext>,
    }

    // Lets macOS throw away what is in the window's back buffer, and with it its memory.
    #[cfg(target_os = "macos")]
    #[link(name = "IOSurface", kind = "framework")]
    unsafe extern "C" {
        fn IOSurfaceSetPurgeable(
            surface: *const std::ffi::c_void,
            state: u32,
            before: *mut u32,
        ) -> i32;
    }
    #[cfg(target_os = "macos")]
    const KEEP_CONTENT: u32 = 0;
    #[cfg(target_os = "macos")]
    const DROP_CONTENT: u32 = 2;

    /// Take a buffer away from the framebuffer of `context`, and free its memory. Returns its name.
    ///
    /// The buffer itself belongs to Servo, which deletes it. Until then it holds a single pixel.
    fn take_buffer(context: &dyn RenderingContext, attachment: u32, format: u32) -> Option<u32> {
        context.prepare_for_rendering();
        let gl = context.gleam_gl_api();
        let about =
            |what| gl.get_framebuffer_attachment_parameter_iv(GL_FRAMEBUFFER, attachment, what);
        if about(GL_ATTACHMENT_OBJECT_TYPE).cast_unsigned() != GL_RENDERBUFFER {
            return None;
        }
        let buffer = about(GL_ATTACHMENT_OBJECT_NAME).cast_unsigned();
        gl.framebuffer_renderbuffer(GL_FRAMEBUFFER, attachment, GL_RENDERBUFFER, 0);
        gl.bind_renderbuffer(GL_RENDERBUFFER, buffer);
        gl.renderbuffer_storage(GL_RENDERBUFFER, format, 1, 1);
        gl.bind_renderbuffer(GL_RENDERBUFFER, 0);
        Some(buffer)
    }

    impl Drop for Gpu {
        fn drop(&mut self) {
            let _ = self.window_context.make_current();
            if let Some((id, _, _)) = self.chrome_image.take() {
                self.canvas.delete_image(id);
            }
            let gl = self.window_context.gleam_gl_api();
            if self.composite_program != 0 {
                gl.delete_program(self.composite_program);
            }
            if self.composite_vao != 0 {
                gl.delete_vertex_arrays(&[self.composite_vao]);
            }
        }
    }

    impl Gpu {
        /// Create a window together with a shared Surfman/OpenGL context for both Servo and FemtoVG.
        pub fn create(
            event_loop: &ActiveEventLoop,
            attributes: WindowAttributes,
            text: TextContext,
        ) -> Result<(Window, Self), Box<dyn Error>> {
            let window = event_loop.create_window(attributes)?;
            let display_handle = event_loop.display_handle()?;
            let window_handle = window.window_handle()?;
            let size = window.inner_size();
            let phys = ServoPhysicalSize::new(size.width.max(1), size.height.max(1));

            let window_context = Rc::new(
                WindowRenderingContext::new(display_handle, window_handle, phys)
                    .map_err(|error| format!("could not create Surfman GL context: {error:?}"))?,
            );
            window_context
                .make_current()
                .map_err(|error| format!("could not activate Surfman GL context: {error:?}"))?;

            // Start offscreen Servo surface at 1x1 so `about:newtab` allocates ~0 GPU bytes
            // until the first live WebView resizes it to the viewport.
            let offscreen = Rc::new(window_context.offscreen_context(ServoPhysicalSize::new(1, 1)));

            let renderer = {
                let (device, context) = window_context.surfman_details();
                // SAFETY: `window_context` is current on this thread and outlives `canvas`, the only
                // canvas here.
                unsafe {
                    let renderer = OpenGl::new_from_function_cstr(shaders::stand_in(|name| {
                        name.to_str()
                            .map_or(std::ptr::null(), |s| device.get_proc_address(&context, s))
                    }))?;
                    shaders::start();
                    renderer
                }
            };
            let canvas = Canvas::new_with_text_context(renderer, text)?;

            let gl = window_context.gleam_gl_api();
            let vs = gl.create_shader(GL_VERTEX_SHADER);
            gl.shader_source(vs, &[COMPOSITE_VS.as_bytes()]);
            gl.compile_shader(vs);
            let mut status = [0i32];
            unsafe { gl.get_shader_iv(vs, GL_COMPILE_STATUS, &mut status) };
            if status[0] == 0 {
                let log = gl.get_shader_info_log(vs);
                gl.delete_shader(vs);
                return Err(format!("compositor VS compile failed: {log}").into());
            }

            let fs = gl.create_shader(GL_FRAGMENT_SHADER);
            gl.shader_source(fs, &[COMPOSITE_FS.as_bytes()]);
            gl.compile_shader(fs);
            unsafe { gl.get_shader_iv(fs, GL_COMPILE_STATUS, &mut status) };
            if status[0] == 0 {
                let log = gl.get_shader_info_log(fs);
                gl.delete_shader(vs);
                gl.delete_shader(fs);
                return Err(format!("compositor FS compile failed: {log}").into());
            }

            let composite_program = gl.create_program();
            gl.attach_shader(composite_program, vs);
            gl.attach_shader(composite_program, fs);
            gl.link_program(composite_program);
            gl.delete_shader(vs);
            gl.delete_shader(fs);
            unsafe { gl.get_program_iv(composite_program, GL_LINK_STATUS, &mut status) };
            if status[0] == 0 {
                let log = gl.get_program_info_log(composite_program);
                gl.delete_program(composite_program);
                return Err(format!("compositor link failed: {log}").into());
            }

            let composite_tex_loc = gl.get_uniform_location(composite_program, "u_tex");
            let composite_vao = *gl
                .gen_vertex_arrays(1)
                .first()
                .ok_or("could not allocate compositor VAO")?;

            let mut gpu = Self {
                canvas,
                chrome_image: None,
                composite_program,
                composite_vao,
                composite_tex_loc,
                page_depth: None,
                back_buffer_dropped: false,
                offscreen,
                window_context,
            };
            gpu.drop_window_depth();
            gpu.let_canvas_reach_window();
            Ok((window, gpu))
        }

        /// Have `RenderTarget::Screen` mean the window. On macOS its framebuffer is not number 0.
        fn let_canvas_reach_window(&mut self) {
            let (device, context) = self.window_context.surfman_details();
            let window = device
                .context_surface_info(&context)
                .ok()
                .flatten()
                .and_then(|info| info.framebuffer_object)
                .map(|framebuffer| glow::NativeFramebuffer(framebuffer.0));
            self.canvas.renderer_mut().set_screen_target(window);
        }

        /// Get ready to draw a frame that only copies images straight to the window, without
        /// [`Self::chrome_target`]. The window has no stencil buffer for anything else.
        pub fn window_target(&mut self) -> RenderTarget {
            let _ = self.window_context.make_current();
            self.release_chrome_target();
            self.take_back_buffer_back();
            // FemtoVG only binds a framebuffer when its own target changes. Servo may have bound
            // another one since the last frame.
            self.window_context.prepare_for_rendering();
            RenderTarget::Screen
        }

        fn take_back_buffer_back(&mut self) {
            if std::mem::take(&mut self.back_buffer_dropped) {
                self.set_back_buffer(true);
            }
        }

        /// Free the depth and stencil buffer that comes with the window. Everything is drawn into
        /// other framebuffers, and only copied to this one.
        ///
        /// Elsewhere than on macOS, these buffers are not separate objects.
        #[allow(clippy::unused_self)]
        fn drop_window_depth(&self) {
            #[cfg(target_os = "macos")]
            take_buffer(
                &*self.window_context,
                GL_DEPTH_STENCIL_ATTACHMENT,
                GL_DEPTH24_STENCIL8,
            );
        }

        /// Free what is only needed while drawing. What the window shows stays there. The frame
        /// after this one has to draw all of the interface again.
        pub fn release_drawing_buffers(&mut self) {
            let _ = self.window_context.make_current();
            self.release_chrome_target();
            self.canvas.flush(); // Until then, FemtoVG only notes which images to delete.
            if self.page_depth.is_none() {
                self.page_depth =
                    take_buffer(&*self.offscreen, GL_DEPTH_ATTACHMENT, GL_DEPTH_COMPONENT24);
            }
            // The driver keeps the textures of the last draw call, deleted or not, until the next.
            self.take_back_buffer_back();
            self.window_context.prepare_for_rendering();
            self.draw_composite(0);
            self.back_buffer_dropped = self.set_back_buffer(false);
            // The driver frees nothing before it has been told about it.
            self.window_context.gleam_gl_api().finish();
        }

        /// Give the memory of the window's back buffer to the system, or take it back. What was in
        /// it is lost, which is fine because every frame is drawn in full. Returns whether that
        /// worked.
        #[allow(clippy::unused_self)]
        fn set_back_buffer(&self, keep: bool) -> bool {
            #[cfg(target_os = "macos")]
            {
                let (device, mut context) = self.window_context.surfman_details();
                let Ok(Some(surface)) = device.unbind_surface_from_context(&mut context) else {
                    return false;
                };
                let native = device.native_surface(&surface);
                let state = if keep { KEEP_CONTENT } else { DROP_CONTENT };
                // SAFETY: `native` keeps the surface alive, and a null pointer means that the state
                // before is not wanted.
                let result = unsafe {
                    IOSurfaceSetPurgeable(
                        std::ptr::from_ref(&*native.0).cast(),
                        state,
                        std::ptr::null_mut(),
                    )
                };
                if let Err((_, mut surface)) = device.bind_surface_to_context(&mut context, surface)
                {
                    let _ = device.destroy_surface(&mut context, &mut surface);
                }
                result == 0
            }
            #[cfg(not(target_os = "macos"))]
            {
                let _ = keep;
                false
            }
        }

        /// Undo [`Self::release_drawing_buffers`] for the page, which is about to be drawn.
        pub fn prepare_page(&mut self) {
            let Some(buffer) = self.page_depth.take() else {
                return;
            };
            let _ = self.window_context.make_current();
            self.offscreen.prepare_for_rendering();
            let gl = self.window_context.gleam_gl_api();
            let kind = gl.get_framebuffer_attachment_parameter_iv(
                GL_FRAMEBUFFER,
                GL_DEPTH_ATTACHMENT,
                GL_ATTACHMENT_OBJECT_TYPE,
            );
            if kind != 0 {
                return; // The page was resized since. That made a new framebuffer with all it needs.
            }
            let size = self.offscreen.size().cast::<i32>();
            gl.bind_renderbuffer(GL_RENDERBUFFER, buffer);
            gl.renderbuffer_storage(
                GL_RENDERBUFFER,
                GL_DEPTH_COMPONENT24,
                size.width,
                size.height,
            );
            gl.bind_renderbuffer(GL_RENDERBUFFER, 0);
            gl.framebuffer_renderbuffer(
                GL_FRAMEBUFFER,
                GL_DEPTH_ATTACHMENT,
                GL_RENDERBUFFER,
                buffer,
            );
        }

        /// Borrow the shared offscreen GPU context used by all Servo WebViews.
        #[must_use]
        pub fn offscreen_context(&self) -> Rc<OffscreenRenderingContext> {
            Rc::clone(&self.offscreen)
        }

        /// Ensure the FemtoVG chrome render target matches the physical window dimensions
        /// and return it for `Ui::paint_to`.
        pub fn chrome_target(&mut self, width: u32, height: u32) -> RenderTarget {
            let _ = self.window_context.make_current();
            if let Some((id, w, h)) = self.chrome_image {
                if w == width && h == height {
                    return RenderTarget::Image(id);
                }
                self.canvas.delete_image(id);
                self.chrome_image = None;
            }
            if let Ok(id) = self.canvas.create_image_empty(
                width as usize,
                height as usize,
                PixelFormat::Rgba8,
                ImageFlags::PREMULTIPLIED,
            ) {
                self.chrome_image = Some((id, width, height));
                RenderTarget::Image(id)
            } else {
                RenderTarget::Screen
            }
        }

        /// Free the fullscreen FemtoVG chrome FBO when the window is occluded or minimized.
        pub fn release_chrome_target(&mut self) {
            if let Some((id, _, _)) = self.chrome_image.take() {
                let _ = self.window_context.make_current();
                self.canvas.delete_image(id);
            }
        }

        /// Prepare the Surfman parent window framebuffer to receive Servo's blitted page and chrome.
        pub fn prepare_window_composite(&mut self, width: u32, height: u32) {
            let _ = self.window_context.make_current();
            self.take_back_buffer_back();
            self.window_context.prepare_for_rendering();
            let gl = self.window_context.gleam_gl_api();
            gl.viewport(0, 0, width.cast_signed(), height.cast_signed());
            gl.disable(GL_SCISSOR_TEST);
            gl.disable(GL_DEPTH_TEST);
            gl.disable(GL_STENCIL_TEST);
            gl.disable(GL_CULL_FACE);
            gl.color_mask(true, true, true, true);
            gl.clear_color(20.0 / 255.0, 21.0 / 255.0, 23.0 / 255.0, 1.0);
            gl.clear(GL_COLOR_BUFFER_BIT);
        }

        /// Alpha-composite the FemtoVG chrome texture on top of the Surfman parent window FBO.
        pub fn composite_chrome(&self, width: u32, height: u32) {
            let Some((image_id, _, _)) = self.chrome_image else {
                return;
            };
            let Ok(native_tex) = self.canvas.get_native_texture(image_id) else {
                return;
            };
            let _ = self.window_context.make_current();
            self.window_context.prepare_for_rendering();
            let gl = self.window_context.gleam_gl_api();
            gl.viewport(0, 0, width.cast_signed(), height.cast_signed());
            gl.disable(GL_SCISSOR_TEST);
            gl.disable(GL_DEPTH_TEST);
            gl.disable(GL_STENCIL_TEST);
            gl.disable(GL_CULL_FACE);
            gl.color_mask(true, true, true, true);
            gl.enable(GL_BLEND);
            gl.blend_func(GL_ONE, GL_ONE_MINUS_SRC_ALPHA);
            self.draw_composite(native_tex.0.get());
        }

        /// Draw `texture` over all of the framebuffer.
        fn draw_composite(&self, texture: u32) {
            let gl = self.window_context.gleam_gl_api();
            gl.use_program(self.composite_program);
            gl.active_texture(GL_TEXTURE0);
            gl.bind_texture(GL_TEXTURE_2D, texture);
            gl.uniform_1i(self.composite_tex_loc, 0);
            gl.bind_vertex_array(self.composite_vao);
            gl.draw_arrays(GL_TRIANGLES, 0, 3);
            gl.bind_vertex_array(0);
            gl.bind_texture(GL_TEXTURE_2D, 0);
            gl.use_program(0);
        }

        /// Read the final composited RGB pixels directly from the Surfman window FBO (for `--capture`).
        #[cfg(feature = "capture")]
        pub fn read_composited_rgb(&self, width: u32, height: u32) -> Option<(u32, u32, Vec<u8>)> {
            use blitz_runtime::blitz_engine::euclid::{Box2D, Point2D, Size2D};
            let _ = self.window_context.make_current();
            let rect = Box2D::from_origin_and_size(
                Point2D::zero(),
                Size2D::new(width.cast_signed(), height.cast_signed()),
            );
            let rgba = self.window_context.read_to_image(rect)?;
            let rgb: Vec<u8> = rgba.pixels().flat_map(|p| [p[0], p[1], p[2]]).collect();
            Some((rgba.width(), rgba.height(), rgb))
        }

        /// Size of the surface behind a window of this size.
        #[allow(clippy::unused_self)]
        pub const fn surface_size(&self, width: u32, height: u32) -> (u32, u32) {
            (width, height)
        }

        pub fn resize(&self, width: u32, height: u32) {
            if width > 0 && height > 0 {
                let _ = self.window_context.make_current();
                self.window_context
                    .resize(ServoPhysicalSize::new(width, height));
                self.drop_window_depth(); // It comes back with every new size.
            }
        }

        pub fn present(&self) -> Result<(), Box<dyn Error>> {
            shaders::check()?;
            self.window_context.present();
            Ok(())
        }
    }
}

#[cfg(not(feature = "servo-backend"))]
mod glutin_gl {
    use std::error::Error;
    use std::ffi::CStr;
    use std::num::NonZeroU32;

    use femtovg::renderer::OpenGl;
    use femtovg::{Canvas, RenderTarget};
    #[cfg(not(windows))]
    use glutin::config::GlConfig;
    use glutin::config::{Config, ConfigTemplateBuilder};
    use glutin::context::{ContextApi, ContextAttributesBuilder, PossiblyCurrentContext};
    use glutin::display::{GetGlDisplay, GlDisplay};
    use glutin::prelude::{GlSurface, NotCurrentGlContext};
    use glutin::surface::{Surface, SurfaceAttributesBuilder, SwapInterval, WindowSurface};
    use glutin_winit::GlWindow;
    use raw_window_handle::HasWindowHandle;
    #[cfg(windows)]
    use winit::dpi::PhysicalSize;
    use winit::event_loop::ActiveEventLoop;
    use winit::window::{Window, WindowAttributes};

    use crate::shaders;

    /// The GPU objects behind a window. Field order matters: the canvas must drop before the context.
    pub struct Gpu {
        pub canvas: Canvas<OpenGl>,
        surface: Surface<WindowSurface>,
        context: PossiblyCurrentContext,
        #[cfg(windows)]
        view: Window,
    }

    impl Gpu {
        /// Create a window together with an OpenGL canvas that fills it.
        pub fn create(
            event_loop: &ActiveEventLoop,
            attributes: WindowAttributes,
            text: femtovg::TextContext,
        ) -> Result<(Window, Self), Box<dyn Error>> {
            // FemtoVG antialiases on its own and needs a stencil buffer, so skip multisampling.
            let template = ConfigTemplateBuilder::new().with_stencil_size(8);
            #[cfg(windows)]
            let (window, view, config) = open(event_loop, attributes, template)?;
            #[cfg(not(windows))]
            let (window, config) = open(event_loop, attributes, template)?;
            #[cfg(not(windows))]
            let view = &window;
            let handle = view.window_handle()?.as_raw();
            let display = config.display();

            let desktop = ContextAttributesBuilder::new().build(Some(handle));
            let embedded = ContextAttributesBuilder::new()
                .with_context_api(ContextApi::Gles(None))
                .build(Some(handle));
            // SAFETY: `handle` comes from a window that outlives the context: the app drops `Gpu` before
            // its window, and `Gpu` drops its view last.
            let context = unsafe {
                display
                    .create_context(&config, &desktop)
                    .or_else(|_| display.create_context(&config, &embedded))?
            };

            let surface_attributes =
                view.build_surface_attributes(SurfaceAttributesBuilder::default())?;
            // SAFETY: the attributes were built from the same live window.
            let surface = unsafe { display.create_window_surface(&config, &surface_attributes)? };
            let context = context.make_current(&surface)?;
            // Vsync is a preference; drivers that refuse it still work.
            let _ = surface.set_swap_interval(&context, SwapInterval::Wait(NonZeroU32::MIN));

            // SAFETY: the context is current on this thread, so the loaded pointers match it. There
            // is no other canvas.
            let renderer = unsafe {
                let find = |name: &CStr| display.get_proc_address(name);
                let renderer = OpenGl::new_from_function_cstr(shaders::stand_in(find))?;
                shaders::start();
                renderer
            };
            let canvas = Canvas::new_with_text_context(renderer, text)?;
            Ok((
                window,
                Self {
                    canvas,
                    surface,
                    context,
                    #[cfg(windows)]
                    view,
                },
            ))
        }

        #[allow(clippy::unused_self)]
        pub const fn chrome_target(&mut self, _width: u32, _height: u32) -> RenderTarget {
            RenderTarget::Screen
        }

        /// The canvas always draws to the window in UI-only mode.
        #[allow(clippy::unused_self)]
        pub const fn window_target(&mut self) -> RenderTarget {
            RenderTarget::Screen
        }

        /// No-op in UI-only mode.
        #[allow(clippy::unused_self)]
        pub const fn prepare_page(&mut self) {}

        #[allow(clippy::unused_self)]
        pub const fn prepare_window_composite(&self, _width: u32, _height: u32) {}

        #[allow(clippy::unused_self)]
        pub const fn composite_chrome(&self, _width: u32, _height: u32) {}

        /// Size of the surface behind a window of this size, which shows the top left of it.
        #[cfg(windows)]
        pub fn surface_size(&self, _width: u32, _height: u32) -> (u32, u32) {
            self.view.inner_size().into()
        }

        #[cfg(not(windows))]
        #[allow(clippy::unused_self)]
        pub const fn surface_size(&self, width: u32, height: u32) -> (u32, u32) {
            (width, height)
        }

        #[cfg(windows)]
        pub fn resize(&self, width: u32, height: u32) {
            let size = self.view.inner_size();
            if width <= size.width && height <= size.height {
                return;
            }
            // Only a window that spans several screens gets here.
            let (width, height) = (width.max(size.width), height.max(size.height));
            let _ = self
                .view
                .request_inner_size(PhysicalSize::new(width, height));
            if let (Some(width), Some(height)) = (NonZeroU32::new(width), NonZeroU32::new(height)) {
                self.surface.resize(&self.context, width, height);
            }
        }

        #[cfg(not(windows))]
        pub fn resize(&self, width: u32, height: u32) {
            if let (Some(width), Some(height)) = (NonZeroU32::new(width), NonZeroU32::new(height)) {
                self.surface.resize(&self.context, width, height);
            }
        }

        pub fn present(&self) -> Result<(), Box<dyn Error>> {
            shaders::check()?;
            self.surface.swap_buffers(&self.context)?;
            Ok(())
        }
    }

    /// Create a window, the view that fills it, and choose how OpenGL draws in that.
    ///
    /// Drivers take up to half a second to show the first frame after a change of size. So the view
    /// is a window inside the window that is as big as the biggest screen and keeps that size. What
    /// does not fit in the window is cut off at the right and the bottom.
    ///
    /// `DisplayBuilder` would first start the driver for a hidden window, only to look up functions
    /// that Blitz does without. That takes as long as starting it for the real one: about 0.4 s.
    #[cfg(windows)]
    fn open(
        event_loop: &ActiveEventLoop,
        attributes: WindowAttributes,
        template: ConfigTemplateBuilder,
    ) -> Result<(Window, Window, Config), Box<dyn Error>> {
        use glutin::display::{Display, DisplayApiPreference};
        use raw_window_handle::HasDisplayHandle;
        use winit::dpi::PhysicalPosition;
        use winit::platform::windows::{WindowAttributesExtWindows, WindowExtWindows};

        let window = event_loop.create_window(attributes)?;
        let screens = event_loop.available_monitors().map(|screen| screen.size());
        let size = screens.fold(window.inner_size(), |size, screen| {
            PhysicalSize::new(size.width.max(screen.width), size.height.max(screen.height))
        });
        let attributes = Window::default_attributes()
            .with_inner_size(size)
            .with_position(PhysicalPosition::new(0, 0))
            .with_decorations(false)
            .with_active(false)
            .with_drag_and_drop(false);
        let parent = window.window_handle()?.as_raw();
        // SAFETY: the handle comes from `window`, which outlives the view.
        let attributes = unsafe { attributes.with_parent_window(Some(parent)) };
        let view = event_loop.create_window(attributes)?;
        // The mouse and the keyboard are for the window.
        view.set_enable(false);

        let handle = view.window_handle()?.as_raw();
        let template = template.compatible_with_native_window(handle).build();
        // SAFETY: the event loop and the window are alive, and stay so while the config is used.
        let config = unsafe {
            let handle = event_loop.display_handle()?.as_raw();
            let display = Display::new(handle, DisplayApiPreference::Wgl(None))?;
            display.find_configs(template)?.next()
        };
        let config = config.ok_or("the display does not offer OpenGL")?;
        Ok((window, view, config))
    }

    /// Create a window and choose how OpenGL draws in it.
    #[cfg(not(windows))]
    fn open(
        event_loop: &ActiveEventLoop,
        attributes: WindowAttributes,
        template: ConfigTemplateBuilder,
    ) -> Result<(Window, Config), Box<dyn Error>> {
        let (window, config) = glutin_winit::DisplayBuilder::new()
            .with_window_attributes(Some(attributes))
            .build(event_loop, template, |configs| {
                // Extra samples only cost memory.
                configs
                    .min_by_key(GlConfig::num_samples)
                    .expect("the display offers at least one OpenGL configuration")
            })?;
        let window = window.ok_or("the display did not provide a window")?;
        Ok((window, config))
    }
}

#[cfg(not(feature = "servo-backend"))]
pub use glutin_gl::Gpu;
#[cfg(feature = "servo-backend")]
pub use servo_gl::Gpu;
