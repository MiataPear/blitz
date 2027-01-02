//! What the window shows, as layers that Windows stacks: the web page, and Blitz's interface over it.
//!
//! `WebView2` never hands out its picture, so Blitz can't draw it as it does with Servo's. It draws
//! into a layer of `DirectComposition` instead. `FemtoVG` still draws the interface with OpenGL, into
//! a texture that `Direct3D` shares, and only when the interface changes. A page that scrolls or
//! plays a video costs Blitz nothing.
#![allow(unsafe_code)] // OpenGL, Direct3D and DirectComposition are foreign code.

use std::error::Error;
use std::ffi::{CStr, CString, c_void};

use blitz_runtime::blitz_engine::Stage;
use femtovg::renderer::OpenGl;
use femtovg::{Canvas, ImageFlags, ImageId, PixelFormat, RenderTarget, TextContext};
use glow::HasContext;
use glutin::config::ConfigTemplateBuilder;
use glutin::context::{ContextAttributesBuilder, PossiblyCurrentContext};
use glutin::display::{Display, DisplayApiPreference};
use glutin::prelude::{GlDisplay, NotCurrentGlContext, PossiblyCurrentGlContext};
use glutin::surface::{Surface, SurfaceAttributesBuilder, WindowSurface};
use glutin_winit::GlWindow;
use raw_window_handle::{HasDisplayHandle, HasWindowHandle, RawWindowHandle};
use windows::Win32::Foundation::{HANDLE, HMODULE, HWND, POINT};
use windows::Win32::Graphics::Direct3D::D3D_DRIVER_TYPE_HARDWARE;
use windows::Win32::Graphics::Direct3D11::{
    D3D11_BIND_RENDER_TARGET, D3D11_BIND_SHADER_RESOURCE, D3D11_BOX,
    D3D11_CREATE_DEVICE_BGRA_SUPPORT, D3D11_SDK_VERSION, D3D11_TEXTURE2D_DESC, D3D11_USAGE_DEFAULT,
    D3D11CreateDevice, ID3D11Device, ID3D11DeviceContext, ID3D11Texture2D,
};
use windows::Win32::Graphics::DirectComposition::{
    DCompositionCreateDevice, IDCompositionDevice, IDCompositionTarget, IDCompositionVisual,
};
use windows::Win32::Graphics::Dxgi::Common::{
    DXGI_ALPHA_MODE_IGNORE, DXGI_ALPHA_MODE_PREMULTIPLIED, DXGI_FORMAT_B8G8R8A8_UNORM,
    DXGI_FORMAT_R8G8B8A8_UNORM, DXGI_SAMPLE_DESC,
};
use windows::Win32::Graphics::Dxgi::{
    DXGI_PRESENT, DXGI_SCALING_STRETCH, DXGI_SWAP_CHAIN_DESC1, DXGI_SWAP_CHAIN_FLAG,
    DXGI_SWAP_EFFECT_FLIP_SEQUENTIAL, DXGI_USAGE_RENDER_TARGET_OUTPUT, IDXGIAdapter, IDXGIDevice,
    IDXGIFactory2, IDXGISwapChain1,
};
use windows::core::Interface;
use winit::event_loop::ActiveEventLoop;
use winit::window::{Window, WindowAttributes};

use crate::shaders;

type Shown<T> = Result<T, Box<dyn Error>>;

/// `WGL_NV_DX_interop2`, which lets OpenGL draw into a `Direct3D` texture. Despite its name AMD and
/// Intel have it too.
struct Interop {
    open: unsafe extern "system" fn(*mut c_void) -> HANDLE,
    register: unsafe extern "system" fn(HANDLE, *mut c_void, u32, u32, u32) -> HANDLE,
    unregister: unsafe extern "system" fn(HANDLE, HANDLE) -> i32,
    lock: unsafe extern "system" fn(HANDLE, i32, *mut HANDLE) -> i32,
    unlock: unsafe extern "system" fn(HANDLE, i32, *mut HANDLE) -> i32,
    device: HANDLE,
}

const WRITE_DISCARD: u32 = 2;

impl Interop {
    fn new(display: &Display, device: &ID3D11Device) -> Option<Self> {
        let find = |name: &str| {
            let address = display.get_proc_address(&CString::new(name).ok()?);
            (!address.is_null()).then_some(address)
        };
        #[expect(
            clippy::missing_transmute_annotations,
            reason = "the fields say the types"
        )]
        // SAFETY: the extension gives these functions these types.
        let mut this = unsafe {
            Self {
                open: std::mem::transmute::<*const c_void, _>(find("wglDXOpenDeviceNV")?),
                register: std::mem::transmute::<*const c_void, _>(find("wglDXRegisterObjectNV")?),
                unregister: std::mem::transmute::<*const c_void, _>(find(
                    "wglDXUnregisterObjectNV",
                )?),
                lock: std::mem::transmute::<*const c_void, _>(find("wglDXLockObjectsNV")?),
                unlock: std::mem::transmute::<*const c_void, _>(find("wglDXUnlockObjectsNV")?),
                device: HANDLE::default(),
            }
        };
        // SAFETY: the device lives as long as the layers.
        this.device = unsafe { (this.open)(device.as_raw()) };
        (!this.device.0.is_null()).then_some(this)
    }
}

/// Everything that has the size of the window.
struct Sized {
    size: (u32, u32),
    /// What `FemtoVG` draws into.
    image: ImageId,
    read: glow::Framebuffer,
    /// The same picture for `Direct3D`.
    shared: ID3D11Texture2D,
    /// How OpenGL reaches `shared`, if it can.
    gl: Option<(glow::Texture, glow::Framebuffer, HANDLE)>,
}

pub struct Layers {
    pub canvas: Canvas<OpenGl>,
    sized: Option<Sized>,
    gl: glow::Context,
    interop: Option<Interop>,
    swap_chain: IDXGISwapChain1,
    d3d: ID3D11Device,
    d3d_context: ID3D11DeviceContext,
    composition: IDCompositionDevice,
    /// Holds the layers of web pages, under the interface.
    pages: IDCompositionVisual,
    _target: IDCompositionTarget,
    _surface: Surface<WindowSurface>,
    context: PossiblyCurrentContext,
    /// OpenGL insists on a window, which stays hidden.
    _hidden: Window,
}

fn hwnd(window: &Window) -> HWND {
    match window.window_handle().map(|handle| handle.as_raw()) {
        Ok(RawWindowHandle::Win32(handle)) => HWND(handle.hwnd.get() as *mut c_void),
        _ => HWND::default(),
    }
}

/// What shows where nothing else does, such as before the first page is there: Blitz's dark gray. The
/// window has no picture of its own, so one would look through it.
fn ground(
    composition: &IDCompositionDevice,
    context: &ID3D11DeviceContext,
) -> Shown<IDCompositionVisual> {
    // SAFETY: plain calls. The pixel is four bytes, as the format says.
    unsafe {
        let pixel =
            composition.CreateSurface(1, 1, DXGI_FORMAT_B8G8R8A8_UNORM, DXGI_ALPHA_MODE_IGNORE)?;
        let mut at = POINT::default();
        let texture: ID3D11Texture2D = pixel.BeginDraw(None, &raw mut at)?;
        let (left, top) = (at.x.cast_unsigned(), at.y.cast_unsigned());
        let place = D3D11_BOX {
            left,
            top,
            front: 0,
            right: left + 1,
            bottom: top + 1,
            back: 1,
        };
        let color = [23_u8, 21, 20, 255];
        context.UpdateSubresource(
            &texture,
            0,
            Some(&raw const place),
            color.as_ptr().cast(),
            4,
            0,
        );
        pixel.EndDraw()?;
        // Bigger than any window.
        let scale = composition.CreateScaleTransform()?;
        scale.SetScaleX2(32_768.0)?;
        scale.SetScaleY2(32_768.0)?;
        let visual = composition.CreateVisual()?;
        visual.SetContent(&pixel)?;
        visual.SetTransform(&scale)?;
        Ok(visual)
    }
}

impl Layers {
    #[allow(clippy::too_many_lines)] // One step after the other.
    pub fn create(
        event_loop: &ActiveEventLoop,
        attributes: WindowAttributes,
        text: TextContext,
    ) -> Shown<(Window, Self)> {
        use winit::platform::windows::WindowAttributesExtWindows;
        // The window itself has no picture, only layers.
        let window = event_loop.create_window(attributes.with_no_redirection_bitmap(true))?;
        let size = window.inner_size();
        let hidden = event_loop.create_window(
            Window::default_attributes()
                .with_visible(false)
                .with_decorations(false),
        )?;

        // OpenGL, for `FemtoVG`.
        let handle = hidden.window_handle()?.as_raw();
        let template = ConfigTemplateBuilder::new()
            .with_stencil_size(8)
            .compatible_with_native_window(handle)
            .build();
        // SAFETY: `hidden` outlives everything made from it, as it is the last field.
        let (display, surface, context) = unsafe {
            let display = Display::new(
                event_loop.display_handle()?.as_raw(),
                DisplayApiPreference::Wgl(None),
            )?;
            let config = display
                .find_configs(template)?
                .next()
                .ok_or("the display does not offer OpenGL")?;
            let context = display.create_context(
                &config,
                &ContextAttributesBuilder::new().build(Some(handle)),
            )?;
            let attributes = hidden.build_surface_attributes(SurfaceAttributesBuilder::default())?;
            let surface = display.create_window_surface(&config, &attributes)?;
            let context = context.make_current(&surface)?;
            (display, surface, context)
        };
        // SAFETY: the context is current.
        let (renderer, gl) = unsafe {
            (
                {
                    let find = |name: &CStr| display.get_proc_address(name);
                    let renderer = OpenGl::new_from_function_cstr(shaders::stand_in(find))?;
                    shaders::start();
                    renderer
                },
                glow::Context::from_loader_function_cstr(|name| display.get_proc_address(name)),
            )
        };
        let canvas = Canvas::new_with_text_context(renderer, text)?;

        // Direct3D and the layers.
        // SAFETY: plain calls with valid arguments.
        unsafe {
            let (mut d3d, mut d3d_context) = (None, None);
            D3D11CreateDevice(
                None,
                D3D_DRIVER_TYPE_HARDWARE,
                HMODULE::default(),
                D3D11_CREATE_DEVICE_BGRA_SUPPORT,
                None,
                D3D11_SDK_VERSION,
                Some(&raw mut d3d),
                None,
                Some(&raw mut d3d_context),
            )?;
            let d3d = d3d.ok_or("no Direct3D device")?;
            let d3d_context = d3d_context.ok_or("no Direct3D context")?;
            let dxgi: IDXGIDevice = d3d.cast()?;
            let adapter: IDXGIAdapter = dxgi.GetAdapter()?;
            let factory: IDXGIFactory2 = adapter.GetParent()?;
            let swap_chain = factory.CreateSwapChainForComposition(
                &d3d,
                &DXGI_SWAP_CHAIN_DESC1 {
                    Width: size.width.max(1),
                    Height: size.height.max(1),
                    Format: DXGI_FORMAT_R8G8B8A8_UNORM,
                    SampleDesc: DXGI_SAMPLE_DESC {
                        Count: 1,
                        Quality: 0,
                    },
                    BufferUsage: DXGI_USAGE_RENDER_TARGET_OUTPUT,
                    BufferCount: 2,
                    Scaling: DXGI_SCALING_STRETCH,
                    SwapEffect: DXGI_SWAP_EFFECT_FLIP_SEQUENTIAL,
                    AlphaMode: DXGI_ALPHA_MODE_PREMULTIPLIED,
                    ..Default::default()
                },
                None,
            )?;

            let composition: IDCompositionDevice = DCompositionCreateDevice(&dxgi)?;
            let target = composition.CreateTargetForHwnd(hwnd(&window), true)?;
            let (root, pages, interface) = (
                composition.CreateVisual()?,
                composition.CreateVisual()?,
                composition.CreateVisual()?,
            );
            interface.SetContent(&swap_chain)?;
            let ground = ground(&composition, &d3d_context)?;
            root.AddVisual(&ground, false, None)?;
            root.AddVisual(&pages, true, &ground)?;
            root.AddVisual(&interface, true, &pages)?;
            target.SetRoot(&root)?;
            composition.Commit()?;

            let interop = Interop::new(&display, &d3d);
            Ok((
                window,
                Self {
                    canvas,
                    sized: None,
                    gl,
                    interop,
                    swap_chain,
                    d3d,
                    d3d_context,
                    composition,
                    pages,
                    _target: target,
                    _surface: surface,
                    context,
                    _hidden: hidden,
                },
            ))
        }
    }

    /// Where the engine puts its pages.
    pub fn stage(&self, window: &Window) -> Stage {
        Stage {
            window: hwnd(window),
            composition: self.composition.clone(),
            pages: self.pages.clone(),
        }
    }

    /// What `FemtoVG` should draw the interface into.
    pub fn target(&mut self, width: u32, height: u32) -> Shown<RenderTarget> {
        if self.sized.as_ref().map(|sized| sized.size) != Some((width, height)) {
            self.release();
            self.sized = Some(self.resize(width, height)?);
        }
        let sized = self.sized.as_ref().ok_or("no picture")?;
        Ok(RenderTarget::Image(sized.image))
    }

    fn resize(&mut self, width: u32, height: u32) -> Shown<Sized> {
        let image = self.canvas.create_image_empty(
            width as usize,
            height as usize,
            PixelFormat::Rgba8,
            ImageFlags::PREMULTIPLIED,
        )?;
        let texture = self.canvas.get_native_texture(image)?;
        // SAFETY: the OpenGL context is current, and all sizes match.
        unsafe {
            self.swap_chain.ResizeBuffers(
                0,
                width,
                height,
                DXGI_FORMAT_R8G8B8A8_UNORM,
                DXGI_SWAP_CHAIN_FLAG(0),
            )?;
            let mut shared = None;
            self.d3d.CreateTexture2D(
                &D3D11_TEXTURE2D_DESC {
                    Width: width,
                    Height: height,
                    MipLevels: 1,
                    ArraySize: 1,
                    Format: DXGI_FORMAT_R8G8B8A8_UNORM,
                    SampleDesc: DXGI_SAMPLE_DESC {
                        Count: 1,
                        Quality: 0,
                    },
                    Usage: D3D11_USAGE_DEFAULT,
                    BindFlags: (D3D11_BIND_RENDER_TARGET.0 | D3D11_BIND_SHADER_RESOURCE.0)
                        .cast_unsigned(),
                    ..Default::default()
                },
                None,
                Some(&raw mut shared),
            )?;
            let shared: ID3D11Texture2D = shared.ok_or("no texture")?;

            let frame = |gl: &glow::Context, texture| -> Shown<glow::Framebuffer> {
                let frame = gl.create_framebuffer()?;
                gl.bind_framebuffer(glow::FRAMEBUFFER, Some(frame));
                gl.framebuffer_texture_2d(
                    glow::FRAMEBUFFER,
                    glow::COLOR_ATTACHMENT0,
                    glow::TEXTURE_2D,
                    Some(texture),
                    0,
                );
                Ok(frame)
            };
            let read = frame(&self.gl, glow::NativeTexture(texture.0))?;
            let mut link = None;
            if let Some(interop) = &self.interop {
                let texture = self.gl.create_texture()?;
                let object = (interop.register)(
                    interop.device,
                    shared.as_raw(),
                    texture.0.get(),
                    glow::TEXTURE_2D,
                    WRITE_DISCARD,
                );
                if object.0.is_null() {
                    return Err("OpenGL can't draw into Direct3D's texture".into());
                }
                let mut held = object;
                (interop.lock)(interop.device, 1, &raw mut held);
                let write = frame(&self.gl, texture)?;
                (interop.unlock)(interop.device, 1, &raw mut held);
                link = Some((texture, write, object));
            }
            self.gl.bind_framebuffer(glow::FRAMEBUFFER, None);
            Ok(Sized {
                size: (width, height),
                image,
                read,
                shared,
                gl: link,
            })
        }
    }

    pub fn release(&mut self) {
        let Some(sized) = self.sized.take() else {
            return;
        };
        // SAFETY: the context is current, and nothing uses these any more.
        unsafe {
            if let (Some((texture, write, object)), Some(interop)) = (sized.gl, &self.interop) {
                self.gl.delete_framebuffer(write);
                (interop.unregister)(interop.device, object);
                self.gl.delete_texture(texture);
            }
            self.gl.delete_framebuffer(sized.read);
        }
        self.canvas.delete_image(sized.image);
    }

    /// Put what `FemtoVG` drew on screen.
    pub fn present(&self) -> Shown<()> {
        let sized = self.sized.as_ref().ok_or("nothing was drawn")?;
        let (width, height) = (sized.size.0.cast_signed(), sized.size.1.cast_signed());
        shaders::check()?;
        // SAFETY: the context is current, and all textures have the same size and format.
        unsafe {
            let gl = &self.gl;
            gl.disable(glow::SCISSOR_TEST);
            gl.bind_framebuffer(glow::READ_FRAMEBUFFER, Some(sized.read));
            if let (Some((_, write, object)), Some(interop)) = (&sized.gl, &self.interop) {
                let mut object = *object;
                if (interop.lock)(interop.device, 1, &raw mut object) == 0 {
                    return Err("OpenGL lost Direct3D's texture".into());
                }
                gl.bind_framebuffer(glow::DRAW_FRAMEBUFFER, Some(*write));
                // OpenGL counts rows from the bottom, Direct3D from the top.
                gl.blit_framebuffer(
                    0,
                    0,
                    width,
                    height,
                    0,
                    height,
                    width,
                    0,
                    glow::COLOR_BUFFER_BIT,
                    glow::NEAREST,
                );
                (interop.unlock)(interop.device, 1, &raw mut object);
            } else {
                let row = sized.size.0 as usize * 4;
                let mut pixels = vec![0; row * sized.size.1 as usize];
                gl.read_pixels(
                    0,
                    0,
                    width,
                    height,
                    glow::RGBA,
                    glow::UNSIGNED_BYTE,
                    glow::PixelPackData::Slice(Some(&mut pixels)),
                );
                let flipped: Vec<u8> = pixels.chunks_exact(row).rev().flatten().copied().collect();
                self.d3d_context.UpdateSubresource(
                    &sized.shared,
                    0,
                    None,
                    flipped.as_ptr().cast(),
                    sized.size.0 * 4,
                    0,
                );
            }
            gl.bind_framebuffer(glow::FRAMEBUFFER, None);
            let screen: ID3D11Texture2D = self.swap_chain.GetBuffer(0)?;
            self.d3d_context.CopyResource(&screen, &sized.shared);
            self.swap_chain.Present(1, DXGI_PRESENT(0)).ok()?;
        }
        debug_assert!(self.context.is_current());
        Ok(())
    }
}
