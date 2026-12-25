use windows::System::DispatcherQueueController;
use windows::UI::Color;
use windows::UI::Composition::Desktop::DesktopWindowTarget;
use windows::UI::Composition::{
    CompositionColorBrush, CompositionRoundedRectangleGeometry, Compositor, ContainerVisual,
    SpriteVisual,
};
use windows::Win32::Foundation::{HMODULE, HWND};
use windows::Win32::Graphics::Direct2D::Common::{
    D2D1_ALPHA_MODE_PREMULTIPLIED, D2D1_COLOR_F, D2D1_PIXEL_FORMAT,
};
use windows::Win32::Graphics::Direct2D::{
    D2D1_BITMAP_OPTIONS_CANNOT_DRAW, D2D1_BITMAP_OPTIONS_TARGET, D2D1_BITMAP_PROPERTIES1,
    D2D1_DEVICE_CONTEXT_OPTIONS_NONE, D2D1_FACTORY_TYPE_SINGLE_THREADED,
    D2D1_TEXT_ANTIALIAS_MODE_GRAYSCALE, D2D1CreateFactory, ID2D1Device, ID2D1DeviceContext,
    ID2D1Factory1,
};
use windows::Win32::Graphics::Direct3D::{
    D3D_DRIVER_TYPE_HARDWARE, D3D_DRIVER_TYPE_WARP, D3D_FEATURE_LEVEL_10_0, D3D_FEATURE_LEVEL_10_1,
    D3D_FEATURE_LEVEL_11_0, D3D_FEATURE_LEVEL_11_1,
};
use windows::Win32::Graphics::Direct3D11::{
    D3D11_CREATE_DEVICE_BGRA_SUPPORT, D3D11_SDK_VERSION, D3D11CreateDevice, ID3D11Device,
};
use windows::Win32::Graphics::DirectWrite::{
    DWRITE_FACTORY_TYPE_SHARED, DWriteCreateFactory, IDWriteFactory, IDWriteFontCollection,
};
use windows::Win32::Graphics::Dwm::{DWMWA_USE_HOSTBACKDROPBRUSH, DwmSetWindowAttribute};
use windows::Win32::Graphics::Dxgi::Common::{
    DXGI_ALPHA_MODE_PREMULTIPLIED, DXGI_FORMAT_B8G8R8A8_UNORM, DXGI_SAMPLE_DESC,
};
use windows::Win32::Graphics::Dxgi::{
    DXGI_ERROR_DEVICE_REMOVED, DXGI_ERROR_DEVICE_RESET, DXGI_PRESENT, DXGI_SCALING_STRETCH,
    DXGI_SWAP_CHAIN_DESC1, DXGI_SWAP_CHAIN_FLAG, DXGI_SWAP_EFFECT_FLIP_DISCARD,
    DXGI_USAGE_RENDER_TARGET_OUTPUT, IDXGIDevice, IDXGIFactory2, IDXGISurface, IDXGISwapChain1,
};
use windows::Win32::System::WinRT::Composition::{ICompositorDesktopInterop, ICompositorInterop};
use windows::Win32::System::WinRT::{
    CreateDispatcherQueueController, DQTAT_COM_STA, DQTYPE_THREAD_CURRENT, DispatcherQueueOptions,
};
use windows::core::{BOOL, HSTRING, Interface, PCWSTR, Result};
use windows_numerics::{Vector2, Vector3};

/// Single shared GPU/Composition/Direct2D/DirectWrite device context for all SilkDock surfaces.
/// Keeping one instance keeps total resident memory around ~18-32 MB across Dock, MenuBar,
/// Preview, Genie overlay, Spotlight, and Desktop Widget.
pub struct GraphicsCore {
    _dispatcher: DispatcherQueueController,
    pub compositor: Compositor,
    pub d3d_device: ID3D11Device,
    pub dxgi_factory: IDXGIFactory2,
    pub d2d_factory: ID2D1Factory1,
    pub d2d_device: ID2D1Device,
    pub dwrite_factory: IDWriteFactory,
}

impl GraphicsCore {
    pub fn new(existing_dispatcher: Option<DispatcherQueueController>) -> Result<Self> {
        let dispatcher = match existing_dispatcher {
            Some(d) => d,
            None => unsafe {
                let opts = DispatcherQueueOptions {
                    dwSize: size_of::<DispatcherQueueOptions>() as u32,
                    threadType: DQTYPE_THREAD_CURRENT,
                    apartmentType: DQTAT_COM_STA,
                };
                CreateDispatcherQueueController(opts)?
            },
        };

        let compositor = Compositor::new()?;
        let d3d_device = create_d3d_device()?;
        let dxgi_device: IDXGIDevice = d3d_device.cast()?;
        let dxgi_adapter = unsafe { dxgi_device.GetAdapter()? };
        let dxgi_factory: IDXGIFactory2 = unsafe { dxgi_adapter.GetParent()? };

        let d2d_factory: ID2D1Factory1 =
            unsafe { D2D1CreateFactory(D2D1_FACTORY_TYPE_SINGLE_THREADED, None)? };
        let d2d_device = unsafe { d2d_factory.CreateDevice(&dxgi_device)? };
        let dwrite_factory: IDWriteFactory =
            unsafe { DWriteCreateFactory(DWRITE_FACTORY_TYPE_SHARED)? };

        Ok(Self {
            _dispatcher: dispatcher,
            compositor,
            d3d_device,
            dxgi_factory,
            d2d_factory,
            d2d_device,
            dwrite_factory,
        })
    }

    pub fn clone_dispatcher(&self) -> DispatcherQueueController {
        self._dispatcher.clone()
    }
}

/// Picks the sharpest installed macOS-grade Chinese/UI font family on Windows.
pub fn best_ui_font_family(core: &GraphicsCore) -> String {
    const CANDIDATES: &[&str] = &[
        "PingFang SC",
        "HarmonyOS Sans SC",
        "MiSans",
        "Noto Sans SC",
        "Segoe UI Variable Text",
        "Microsoft YaHei UI",
    ];
    let mut collection: Option<IDWriteFontCollection> = None;
    let got = unsafe {
        core.dwrite_factory
            .GetSystemFontCollection(&mut collection, false)
    };
    if got.is_ok()
        && let Some(col) = collection
    {
        for &name in CANDIDATES {
            let wide = HSTRING::from(name);
            let mut idx: u32 = 0;
            let mut exists = BOOL(0);
            if unsafe { col.FindFamilyName(PCWSTR(wide.as_ptr()), &mut idx, &mut exists) }.is_ok()
                && exists.as_bool()
            {
                return name.to_string();
            }
        }
    }
    "Microsoft YaHei UI".to_string()
}

/// Reusable frosted-glass `Windows.UI.Composition` surface with a Direct2D 1.1 overlay swapchain.
pub struct GlassSurface {
    _target: DesktopWindowTarget,
    root: ContainerVisual,
    glass_container: ContainerVisual,
    glass_geometry: CompositionRoundedRectangleGeometry,
    blur_visual: SpriteVisual,
    tint_visual: SpriteVisual,
    tint_brush: CompositionColorBrush,
    overlay_visual: SpriteVisual,
    swap_chain: IDXGISwapChain1,
    d2d_context: ID2D1DeviceContext,
    phys_width: u32,
    phys_height: u32,
    dpi_scale: f32,
    last_tint: Option<Color>,
    last_opacity: f32,
    pub has_host_backdrop: bool,
}

impl GlassSurface {
    pub fn new(
        core: &GraphicsCore,
        hwnd: HWND,
        phys_width: u32,
        phys_height: u32,
        dpi_scale: f32,
    ) -> Result<Self> {
        let use_host_backdrop = BOOL(1);
        unsafe {
            let _ = DwmSetWindowAttribute(
                hwnd,
                DWMWA_USE_HOSTBACKDROPBRUSH,
                (&use_host_backdrop as *const BOOL).cast(),
                size_of::<BOOL>() as u32,
            );
        }

        let w_px = phys_width.max(1);
        let h_px = phys_height.max(1);

        let desktop_interop: ICompositorDesktopInterop = core.compositor.cast()?;
        let target = unsafe { desktop_interop.CreateDesktopWindowTarget(hwnd, true)? };

        let root = core.compositor.CreateContainerVisual()?;
        root.SetSize(Vector2 {
            x: w_px as f32,
            y: h_px as f32,
        })?;
        target.SetRoot(&root)?;

        let glass_container = core.compositor.CreateContainerVisual()?;
        let glass_geometry = core.compositor.CreateRoundedRectangleGeometry()?;
        let clip = core
            .compositor
            .CreateGeometricClipWithGeometry(&glass_geometry)?;
        glass_container.SetClip(&clip)?;

        let blur_visual = core.compositor.CreateSpriteVisual()?;
        let has_host_backdrop = match core.compositor.CreateHostBackdropBrush() {
            Ok(backdrop) => {
                let _ = blur_visual.SetBrush(&backdrop);
                true
            }
            Err(_) => false,
        };

        let tint_visual = core.compositor.CreateSpriteVisual()?;
        let tint_brush = core.compositor.CreateColorBrushWithColor(Color {
            A: 110,
            R: 245,
            G: 247,
            B: 252,
        })?;
        tint_visual.SetBrush(&tint_brush)?;

        let glass_children = glass_container.Children()?;
        glass_children.InsertAtBottom(&blur_visual)?;
        glass_children.InsertAtTop(&tint_visual)?;

        let swap_chain = create_composition_swap_chain(core, w_px, h_px)?;
        let compositor_interop: ICompositorInterop = core.compositor.cast()?;
        let surface =
            unsafe { compositor_interop.CreateCompositionSurfaceForSwapChain(&swap_chain)? };
        let surface_brush = core.compositor.CreateSurfaceBrushWithSurface(&surface)?;
        let overlay_visual = core.compositor.CreateSpriteVisual()?;
        overlay_visual.SetBrush(&surface_brush)?;
        overlay_visual.SetSize(Vector2 {
            x: w_px as f32,
            y: h_px as f32,
        })?;

        let root_children = root.Children()?;
        root_children.InsertAtBottom(&glass_container)?;
        root_children.InsertAtTop(&overlay_visual)?;

        let d2d_context =
            unsafe { core.d2d_device.CreateDeviceContext(D2D1_DEVICE_CONTEXT_OPTIONS_NONE)? };

        let mut this = Self {
            _target: target,
            root,
            glass_container,
            glass_geometry,
            blur_visual,
            tint_visual,
            tint_brush,
            overlay_visual,
            swap_chain,
            d2d_context,
            phys_width: w_px,
            phys_height: h_px,
            dpi_scale: dpi_scale.max(0.5),
            last_tint: None,
            last_opacity: 1.0,
            has_host_backdrop,
        };
        this.bind_backbuffer_target()?;
        Ok(this)
    }

    pub fn set_opacity(&mut self, opacity: f32) -> Result<()> {
        let op = opacity.clamp(0.0, 1.0);
        if (op - self.last_opacity).abs() > 0.002 {
            self.root.SetOpacity(op)?;
            self.last_opacity = op;
        }
        Ok(())
    }

    pub fn d2d(&self) -> &ID2D1DeviceContext {
        &self.d2d_context
    }

    pub fn resize(&mut self, phys_width: u32, phys_height: u32, dpi_scale: f32) -> Result<()> {
        let w_px = phys_width.max(1);
        let h_px = phys_height.max(1);
        self.dpi_scale = dpi_scale.max(0.5);

        if w_px == self.phys_width && h_px == self.phys_height {
            let dpi = self.dpi_scale * 96.0;
            unsafe {
                self.d2d_context.SetDpi(dpi, dpi);
            }
            return Ok(());
        }

        unsafe {
            self.d2d_context.SetTarget(None);
            self.swap_chain.ResizeBuffers(
                2,
                w_px,
                h_px,
                DXGI_FORMAT_B8G8R8A8_UNORM,
                DXGI_SWAP_CHAIN_FLAG(0),
            )?;
        }
        self.phys_width = w_px;
        self.phys_height = h_px;
        let sz = Vector2 {
            x: w_px as f32,
            y: h_px as f32,
        };
        self.root.SetSize(sz)?;
        self.overlay_visual.SetSize(sz)?;
        self.bind_backbuffer_target()?;
        Ok(())
    }

    #[allow(clippy::too_many_arguments)]
    pub fn update_glass_rect(
        &mut self,
        x_phys: f32,
        y_phys: f32,
        w_phys: f32,
        h_phys: f32,
        radius_phys: f32,
        tint_rgba: [f32; 4],
        opacity_mul: f32,
    ) -> Result<()> {
        if w_phys <= 1.0 || h_phys <= 1.0 || opacity_mul <= 0.01 {
            return self.hide_glass();
        }
        let r = radius_phys.min(h_phys * 0.5).max(0.0);
        let sz = Vector2 {
            x: w_phys,
            y: h_phys,
        };
        self.glass_container.SetOffset(Vector3 {
            x: x_phys,
            y: y_phys,
            z: 0.0,
        })?;
        self.glass_container.SetSize(sz)?;
        self.glass_geometry.SetSize(sz)?;
        self.glass_geometry.SetCornerRadius(Vector2 { x: r, y: r })?;
        self.blur_visual.SetSize(sz)?;
        self.tint_visual.SetSize(sz)?;

        let alpha_boost = if self.has_host_backdrop { 0.0 } else { 0.34 };
        let target_tint = Color {
            A: (((tint_rgba[3] + alpha_boost) * opacity_mul).clamp(0.0, 0.96) * 255.0) as u8,
            R: (tint_rgba[0].clamp(0.0, 1.0) * 255.0) as u8,
            G: (tint_rgba[1].clamp(0.0, 1.0) * 255.0) as u8,
            B: (tint_rgba[2].clamp(0.0, 1.0) * 255.0) as u8,
        };
        if self.last_tint != Some(target_tint) {
            self.tint_brush.SetColor(target_tint)?;
            self.last_tint = Some(target_tint);
        }
        Ok(())
    }

    pub fn hide_glass(&mut self) -> Result<()> {
        self.glass_container
            .SetSize(Vector2 { x: 0.0, y: 0.0 })
    }

    pub fn begin_draw(&self) {
        unsafe {
            self.d2d_context.BeginDraw();
            self.d2d_context.Clear(Some(&D2D1_COLOR_F {
                r: 0.0,
                g: 0.0,
                b: 0.0,
                a: 0.0,
            }));
        }
    }

    /// Returns `Ok(true)` normally, `Ok(false)` if GPU device was lost and needs recreation.
    pub fn end_draw_and_present(&self) -> Result<bool> {
        unsafe {
            if let Err(err) = self.d2d_context.EndDraw(None, None) {
                let code = err.code();
                if code == DXGI_ERROR_DEVICE_REMOVED || code == DXGI_ERROR_DEVICE_RESET {
                    return Ok(false);
                }
                return Err(err);
            }
            let hr = self.swap_chain.Present(0, DXGI_PRESENT(0));
            if hr == DXGI_ERROR_DEVICE_REMOVED || hr == DXGI_ERROR_DEVICE_RESET {
                return Ok(false);
            }
        }
        Ok(true)
    }

    fn bind_backbuffer_target(&mut self) -> Result<()> {
        let dxgi_surface: IDXGISurface = unsafe { self.swap_chain.GetBuffer(0)? };
        let dpi = self.dpi_scale * 96.0;
        let props = D2D1_BITMAP_PROPERTIES1 {
            pixelFormat: D2D1_PIXEL_FORMAT {
                format: DXGI_FORMAT_B8G8R8A8_UNORM,
                alphaMode: D2D1_ALPHA_MODE_PREMULTIPLIED,
            },
            dpiX: dpi,
            dpiY: dpi,
            bitmapOptions: D2D1_BITMAP_OPTIONS_TARGET | D2D1_BITMAP_OPTIONS_CANNOT_DRAW,
            ..Default::default()
        };
        let target_bitmap = unsafe {
            self.d2d_context
                .CreateBitmapFromDxgiSurface(&dxgi_surface, Some(&props))?
        };
        unsafe {
            self.d2d_context.SetDpi(dpi, dpi);
            self.d2d_context.SetTarget(&target_bitmap);
            self.d2d_context
                .SetTextAntialiasMode(D2D1_TEXT_ANTIALIAS_MODE_GRAYSCALE);
        }
        Ok(())
    }
}

/// Pure transparent swapchain overlay surface without HostBackdropBrush (for Genie animations).
pub struct OverlaySurface {
    _target: DesktopWindowTarget,
    root: ContainerVisual,
    overlay_visual: SpriteVisual,
    swap_chain: IDXGISwapChain1,
    d2d_context: ID2D1DeviceContext,
    phys_width: u32,
    phys_height: u32,
    dpi_scale: f32,
}

impl OverlaySurface {
    pub fn new(
        core: &GraphicsCore,
        hwnd: HWND,
        phys_width: u32,
        phys_height: u32,
        dpi_scale: f32,
    ) -> Result<Self> {
        let w_px = phys_width.max(1);
        let h_px = phys_height.max(1);
        let desktop_interop: ICompositorDesktopInterop = core.compositor.cast()?;
        let target = unsafe { desktop_interop.CreateDesktopWindowTarget(hwnd, true)? };
        let root = core.compositor.CreateContainerVisual()?;
        let sz = Vector2 {
            x: w_px as f32,
            y: h_px as f32,
        };
        root.SetSize(sz)?;
        target.SetRoot(&root)?;

        let swap_chain = create_composition_swap_chain(core, w_px, h_px)?;
        let compositor_interop: ICompositorInterop = core.compositor.cast()?;
        let surface =
            unsafe { compositor_interop.CreateCompositionSurfaceForSwapChain(&swap_chain)? };
        let surface_brush = core.compositor.CreateSurfaceBrushWithSurface(&surface)?;
        let overlay_visual = core.compositor.CreateSpriteVisual()?;
        overlay_visual.SetBrush(&surface_brush)?;
        overlay_visual.SetSize(sz)?;
        root.Children()?.InsertAtTop(&overlay_visual)?;

        let d2d_context =
            unsafe { core.d2d_device.CreateDeviceContext(D2D1_DEVICE_CONTEXT_OPTIONS_NONE)? };

        let mut this = Self {
            _target: target,
            root,
            overlay_visual,
            swap_chain,
            d2d_context,
            phys_width: w_px,
            phys_height: h_px,
            dpi_scale: dpi_scale.max(0.5),
        };
        this.bind_backbuffer_target()?;
        Ok(this)
    }

    pub fn d2d(&self) -> &ID2D1DeviceContext {
        &self.d2d_context
    }

    pub fn resize(&mut self, phys_width: u32, phys_height: u32, dpi_scale: f32) -> Result<()> {
        let w_px = phys_width.max(1);
        let h_px = phys_height.max(1);
        self.dpi_scale = dpi_scale.max(0.5);
        if w_px == self.phys_width && h_px == self.phys_height {
            let dpi = self.dpi_scale * 96.0;
            unsafe {
                self.d2d_context.SetDpi(dpi, dpi);
            }
            return Ok(());
        }
        unsafe {
            self.d2d_context.SetTarget(None);
            self.swap_chain.ResizeBuffers(
                2,
                w_px,
                h_px,
                DXGI_FORMAT_B8G8R8A8_UNORM,
                DXGI_SWAP_CHAIN_FLAG(0),
            )?;
        }
        self.phys_width = w_px;
        self.phys_height = h_px;
        let sz = Vector2 {
            x: w_px as f32,
            y: h_px as f32,
        };
        self.root.SetSize(sz)?;
        self.overlay_visual.SetSize(sz)?;
        self.bind_backbuffer_target()?;
        Ok(())
    }

    pub fn begin_draw(&self) {
        unsafe {
            self.d2d_context.BeginDraw();
            self.d2d_context.Clear(Some(&D2D1_COLOR_F {
                r: 0.0,
                g: 0.0,
                b: 0.0,
                a: 0.0,
            }));
        }
    }

    pub fn end_draw_and_present(&self) -> Result<bool> {
        unsafe {
            if let Err(err) = self.d2d_context.EndDraw(None, None) {
                let code = err.code();
                if code == DXGI_ERROR_DEVICE_REMOVED || code == DXGI_ERROR_DEVICE_RESET {
                    return Ok(false);
                }
                return Err(err);
            }
            let hr = self.swap_chain.Present(0, DXGI_PRESENT(0));
            if hr == DXGI_ERROR_DEVICE_REMOVED || hr == DXGI_ERROR_DEVICE_RESET {
                return Ok(false);
            }
        }
        Ok(true)
    }

    fn bind_backbuffer_target(&mut self) -> Result<()> {
        let dxgi_surface: IDXGISurface = unsafe { self.swap_chain.GetBuffer(0)? };
        let dpi = self.dpi_scale * 96.0;
        let props = D2D1_BITMAP_PROPERTIES1 {
            pixelFormat: D2D1_PIXEL_FORMAT {
                format: DXGI_FORMAT_B8G8R8A8_UNORM,
                alphaMode: D2D1_ALPHA_MODE_PREMULTIPLIED,
            },
            dpiX: dpi,
            dpiY: dpi,
            bitmapOptions: D2D1_BITMAP_OPTIONS_TARGET | D2D1_BITMAP_OPTIONS_CANNOT_DRAW,
            ..Default::default()
        };
        let target_bitmap = unsafe {
            self.d2d_context
                .CreateBitmapFromDxgiSurface(&dxgi_surface, Some(&props))?
        };
        unsafe {
            self.d2d_context.SetDpi(dpi, dpi);
            self.d2d_context.SetTarget(&target_bitmap);
            self.d2d_context
                .SetTextAntialiasMode(D2D1_TEXT_ANTIALIAS_MODE_GRAYSCALE);
        }
        Ok(())
    }
}

fn create_composition_swap_chain(
    core: &GraphicsCore,
    w_px: u32,
    h_px: u32,
) -> Result<IDXGISwapChain1> {
    let sc_desc = DXGI_SWAP_CHAIN_DESC1 {
        Width: w_px,
        Height: h_px,
        Format: DXGI_FORMAT_B8G8R8A8_UNORM,
        Stereo: false.into(),
        SampleDesc: DXGI_SAMPLE_DESC {
            Count: 1,
            Quality: 0,
        },
        BufferUsage: DXGI_USAGE_RENDER_TARGET_OUTPUT,
        BufferCount: 2,
        Scaling: DXGI_SCALING_STRETCH,
        SwapEffect: DXGI_SWAP_EFFECT_FLIP_DISCARD,
        AlphaMode: DXGI_ALPHA_MODE_PREMULTIPLIED,
        Flags: 0,
    };
    unsafe {
        core.dxgi_factory
            .CreateSwapChainForComposition(&core.d3d_device, &sc_desc, None)
    }
}

fn create_d3d_device() -> Result<ID3D11Device> {
    let levels = [
        D3D_FEATURE_LEVEL_11_1,
        D3D_FEATURE_LEVEL_11_0,
        D3D_FEATURE_LEVEL_10_1,
        D3D_FEATURE_LEVEL_10_0,
    ];
    let flags = D3D11_CREATE_DEVICE_BGRA_SUPPORT;

    for driver in [D3D_DRIVER_TYPE_HARDWARE, D3D_DRIVER_TYPE_WARP] {
        let mut device: Option<ID3D11Device> = None;
        let res = unsafe {
            D3D11CreateDevice(
                None,
                driver,
                HMODULE::default(),
                flags,
                Some(&levels),
                D3D11_SDK_VERSION,
                Some(&mut device),
                None,
                None,
            )
        };
        if res.is_ok()
            && let Some(dev) = device
        {
            return Ok(dev);
        }
    }
    Err(windows::core::Error::from_hresult(windows::core::HRESULT(-1)))
}
