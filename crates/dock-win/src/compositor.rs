use dock_core::{DockLayoutFrame, DockPalette, ItemLayout, RectF, TooltipLayout};
use windows::System::DispatcherQueueController;
use windows::UI::Color;
use windows::UI::Composition::Desktop::DesktopWindowTarget;
use windows::UI::Composition::{
    CompositionColorBrush, CompositionRoundedRectangleGeometry, Compositor, ContainerVisual,
    SpriteVisual,
};
use windows::Win32::Foundation::HWND;
use windows::Win32::Graphics::Direct2D::Common::{
    D2D1_ALPHA_MODE_PREMULTIPLIED, D2D1_COLOR_F, D2D1_PIXEL_FORMAT, D2D_RECT_F,
};
use windows::Win32::Graphics::Direct2D::{
    D2D1_BITMAP_OPTIONS_CANNOT_DRAW, D2D1_BITMAP_OPTIONS_TARGET, D2D1_BITMAP_PROPERTIES1,
    D2D1_DEVICE_CONTEXT_OPTIONS_NONE, D2D1_ELLIPSE, D2D1_FACTORY_TYPE_SINGLE_THREADED,
    D2D1_INTERPOLATION_MODE_HIGH_QUALITY_CUBIC, D2D1_ROUNDED_RECT, D2D1CreateFactory, ID2D1Device,
    ID2D1DeviceContext, ID2D1Factory1, ID2D1SolidColorBrush,
};
use windows::Win32::Graphics::Direct3D::{
    D3D_DRIVER_TYPE_HARDWARE, D3D_DRIVER_TYPE_WARP, D3D_FEATURE_LEVEL_10_0, D3D_FEATURE_LEVEL_10_1,
    D3D_FEATURE_LEVEL_11_0, D3D_FEATURE_LEVEL_11_1,
};
use windows::Win32::Graphics::Direct3D11::{
    D3D11_CREATE_DEVICE_BGRA_SUPPORT, D3D11_SDK_VERSION, D3D11CreateDevice, ID3D11Device,
};
use windows::Win32::Graphics::DirectWrite::{
    DWRITE_FACTORY_TYPE_SHARED, DWRITE_FONT_STRETCH_NORMAL, DWRITE_FONT_STYLE_NORMAL,
    DWRITE_FONT_WEIGHT_MEDIUM, DWRITE_FONT_WEIGHT_SEMI_BOLD, DWRITE_PARAGRAPH_ALIGNMENT_CENTER,
    DWRITE_TEXT_ALIGNMENT_CENTER, DWRITE_WORD_WRAPPING_NO_WRAP, DWriteCreateFactory,
    IDWriteFactory, IDWriteTextFormat,
};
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
use windows::core::{Interface, Result, w};
use windows_numerics::{Vector2, Vector3};

use crate::icons::IconCache;

pub struct CompositorRenderer {
    _dispatcher: DispatcherQueueController,
    _compositor: Compositor,
    _target: DesktopWindowTarget,
    root: ContainerVisual,
    pill_container: ContainerVisual,
    pill_geometry: CompositionRoundedRectangleGeometry,
    blur_visual: SpriteVisual,
    tint_visual: SpriteVisual,
    tint_brush: CompositionColorBrush,
    overlay_visual: SpriteVisual,
    _d3d_device: ID3D11Device,
    swap_chain: IDXGISwapChain1,
    _d2d_factory: ID2D1Factory1,
    _d2d_device: ID2D1Device,
    d2d_context: ID2D1DeviceContext,
    dwrite_factory: IDWriteFactory,
    tooltip_format: IDWriteTextFormat,
    fallback_format: IDWriteTextFormat,
    phys_width: u32,
    phys_height: u32,
    dpi_scale: f32,
    last_tint: Option<Color>,
    has_host_backdrop: bool,
}

impl CompositorRenderer {
    pub fn new(
        hwnd: HWND,
        phys_width: u32,
        phys_height: u32,
        dpi_scale: f32,
        existing_dispatcher: Option<DispatcherQueueController>,
    ) -> Result<Self> {
        let w_px = phys_width.max(1);
        let h_px = phys_height.max(1);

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
        let desktop_interop: ICompositorDesktopInterop = compositor.cast()?;
        let target = unsafe { desktop_interop.CreateDesktopWindowTarget(hwnd, true)? };

        let root = compositor.CreateContainerVisual()?;
        root.SetSize(Vector2 {
            x: w_px as f32,
            y: h_px as f32,
        })?;
        target.SetRoot(&root)?;

        // Rounded frosted glass pill layer (animated strictly inside GPU visual tree).
        let pill_container = compositor.CreateContainerVisual()?;
        let pill_geometry = compositor.CreateRoundedRectangleGeometry()?;
        let clip = compositor.CreateGeometricClipWithGeometry(&pill_geometry)?;
        pill_container.SetClip(&clip)?;

        let blur_visual = compositor.CreateSpriteVisual()?;
        let has_host_backdrop = match compositor.CreateHostBackdropBrush() {
            Ok(backdrop) => {
                let _ = blur_visual.SetBrush(&backdrop);
                true
            }
            Err(_) => false,
        };

        let tint_visual = compositor.CreateSpriteVisual()?;
        let initial_color = Color {
            A: 120,
            R: 245,
            G: 247,
            B: 252,
        };
        let tint_brush = compositor.CreateColorBrushWithColor(initial_color)?;
        tint_visual.SetBrush(&tint_brush)?;

        let pill_children = pill_container.Children()?;
        pill_children.InsertAtBottom(&blur_visual)?;
        pill_children.InsertAtTop(&tint_visual)?;

        // Direct3D 11 + Direct2D 1.1 + Composition swap chain for crisp icons, borders, dots, tooltips.
        let d3d_device = create_d3d_device()?;
        let dxgi_device: IDXGIDevice = d3d_device.cast()?;
        let dxgi_adapter = unsafe { dxgi_device.GetAdapter()? };
        let dxgi_factory: IDXGIFactory2 = unsafe { dxgi_adapter.GetParent()? };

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
        let swap_chain = unsafe {
            dxgi_factory.CreateSwapChainForComposition(&d3d_device, &sc_desc, None)?
        };

        let compositor_interop: ICompositorInterop = compositor.cast()?;
        let surface = unsafe { compositor_interop.CreateCompositionSurfaceForSwapChain(&swap_chain)? };
        let surface_brush = compositor.CreateSurfaceBrushWithSurface(&surface)?;
        let overlay_visual = compositor.CreateSpriteVisual()?;
        overlay_visual.SetBrush(&surface_brush)?;
        overlay_visual.SetSize(Vector2 {
            x: w_px as f32,
            y: h_px as f32,
        })?;

        let root_children = root.Children()?;
        root_children.InsertAtBottom(&pill_container)?;
        root_children.InsertAtTop(&overlay_visual)?;

        let d2d_factory: ID2D1Factory1 =
            unsafe { D2D1CreateFactory(D2D1_FACTORY_TYPE_SINGLE_THREADED, None)? };
        let d2d_device = unsafe { d2d_factory.CreateDevice(&dxgi_device)? };
        let d2d_context =
            unsafe { d2d_device.CreateDeviceContext(D2D1_DEVICE_CONTEXT_OPTIONS_NONE)? };

        let dwrite_factory: IDWriteFactory =
            unsafe { DWriteCreateFactory(DWRITE_FACTORY_TYPE_SHARED)? };
        let tooltip_format = unsafe {
            dwrite_factory.CreateTextFormat(
                w!("Microsoft YaHei UI"),
                None,
                DWRITE_FONT_WEIGHT_MEDIUM,
                DWRITE_FONT_STYLE_NORMAL,
                DWRITE_FONT_STRETCH_NORMAL,
                12.5,
                w!("zh-CN"),
            )?
        };
        unsafe {
            let _ = tooltip_format.SetTextAlignment(DWRITE_TEXT_ALIGNMENT_CENTER);
            let _ = tooltip_format.SetParagraphAlignment(DWRITE_PARAGRAPH_ALIGNMENT_CENTER);
            let _ = tooltip_format.SetWordWrapping(DWRITE_WORD_WRAPPING_NO_WRAP);
        }

        let fallback_format = unsafe {
            dwrite_factory.CreateTextFormat(
                w!("Segoe UI"),
                None,
                DWRITE_FONT_WEIGHT_SEMI_BOLD,
                DWRITE_FONT_STYLE_NORMAL,
                DWRITE_FONT_STRETCH_NORMAL,
                20.0,
                w!("en-US"),
            )?
        };
        unsafe {
            let _ = fallback_format.SetTextAlignment(DWRITE_TEXT_ALIGNMENT_CENTER);
            let _ = fallback_format.SetParagraphAlignment(DWRITE_PARAGRAPH_ALIGNMENT_CENTER);
        }

        let mut renderer = Self {
            _dispatcher: dispatcher,
            _compositor: compositor,
            _target: target,
            root,
            pill_container,
            pill_geometry,
            blur_visual,
            tint_visual,
            tint_brush,
            overlay_visual,
            _d3d_device: d3d_device,
            swap_chain,
            _d2d_factory: d2d_factory,
            _d2d_device: d2d_device,
            d2d_context,
            dwrite_factory,
            tooltip_format,
            fallback_format,
            phys_width: w_px,
            phys_height: h_px,
            dpi_scale: dpi_scale.max(0.5),
            last_tint: None,
            has_host_backdrop,
        };
        renderer.bind_backbuffer_target()?;
        Ok(renderer)
    }

    pub fn take_dispatcher(&self) -> DispatcherQueueController {
        self._dispatcher.clone()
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
        let target_bitmap =
            unsafe { self.d2d_context.CreateBitmapFromDxgiSurface(&dxgi_surface, Some(&props))? };
        unsafe {
            self.d2d_context.SetDpi(dpi, dpi);
            self.d2d_context.SetTarget(&target_bitmap);
        }
        Ok(())
    }

    /// Returns `Ok(true)` normally, `Ok(false)` if device was lost and needs recreation.
    pub fn render_frame(
        &mut self,
        frame: &DockLayoutFrame,
        palette: &DockPalette,
        icons: &mut IconCache,
        item_sources: &[(u64, String, Option<usize>)],
    ) -> Result<bool> {
        let s = self.dpi_scale;
        let pill = frame.pill_rect;
        let pill_visible = frame.visibility > 0.01 && pill.w > 2.0 && pill.h > 2.0;

        if pill_visible {
            let px = pill.x * s;
            let py = pill.y * s;
            let pw = pill.w * s;
            let ph = pill.h * s;
            let r = (frame.pill_corner_radius * s).min(ph * 0.5);

            self.pill_container.SetOffset(Vector3 {
                x: px,
                y: py,
                z: 0.0,
            })?;
            let size_vec = Vector2 { x: pw, y: ph };
            self.pill_container.SetSize(size_vec)?;
            self.pill_geometry.SetSize(size_vec)?;
            self.pill_geometry.SetCornerRadius(Vector2 { x: r, y: r })?;
            self.blur_visual.SetSize(size_vec)?;
            self.tint_visual.SetSize(size_vec)?;

            // When HostBackdropBrush is unavailable, bump alpha slightly so glass remains legible.
            let alpha_boost = if self.has_host_backdrop { 0.0 } else { 0.34 };
            let target_tint = Color {
                A: ((palette.pill_tint_rgba[3] + alpha_boost).clamp(0.0, 0.96) * 255.0) as u8,
                R: (palette.pill_tint_rgba[0].clamp(0.0, 1.0) * 255.0) as u8,
                G: (palette.pill_tint_rgba[1].clamp(0.0, 1.0) * 255.0) as u8,
                B: (palette.pill_tint_rgba[2].clamp(0.0, 1.0) * 255.0) as u8,
            };
            if self.last_tint != Some(target_tint) {
                self.tint_brush.SetColor(target_tint)?;
                self.last_tint = Some(target_tint);
            }
        } else {
            self.pill_container.SetSize(Vector2 { x: 0.0, y: 0.0 })?;
        }

        unsafe {
            self.d2d_context.BeginDraw();
            self.d2d_context.Clear(Some(&D2D1_COLOR_F {
                r: 0.0,
                g: 0.0,
                b: 0.0,
                a: 0.0,
            }));

            if pill_visible {
                self.draw_pill_borders(pill, frame.pill_corner_radius, palette);

                if let Some(sep_x) = frame.separator_x {
                    self.draw_separator(sep_x, pill, palette);
                }

                for item in &frame.items {
                    let (exe_path, first_hwnd) = item_sources
                        .iter()
                        .find(|(id, _, _)| *id == item.id)
                        .map(|(_, path, hwnd)| (path.as_str(), *hwnd))
                        .unwrap_or(("", None));
                    self.draw_item(item, exe_path, first_hwnd, palette, icons);
                }

                if let Some(ref tooltip) = frame.tooltip {
                    self.draw_tooltip(tooltip, frame.strip_width, palette);
                }
            }

            let end_res = self.d2d_context.EndDraw(None, None);
            if let Err(err) = end_res {
                let code = err.code();
                if code == DXGI_ERROR_DEVICE_REMOVED || code == DXGI_ERROR_DEVICE_RESET {
                    return Ok(false);
                }
                return Err(err);
            }

            let present_hr = self.swap_chain.Present(0, DXGI_PRESENT(0));
            if present_hr == DXGI_ERROR_DEVICE_REMOVED || present_hr == DXGI_ERROR_DEVICE_RESET {
                return Ok(false);
            }
        }

        Ok(true)
    }

    fn draw_pill_borders(&self, pill: RectF, corner_radius: f32, palette: &DockPalette) {
        let r = corner_radius.min(pill.h * 0.5);
        // Subtle outer ambient shadow stroke below bottom edge.
        if let Ok(shadow_brush) = self.make_brush(palette.pill_shadow) {
            let shadow_rr = D2D1_ROUNDED_RECT {
                rect: D2D_RECT_F {
                    left: pill.x + 0.5,
                    top: pill.y + 1.5,
                    right: pill.right() - 0.5,
                    bottom: pill.bottom() + 1.5,
                },
                radiusX: r,
                radiusY: r,
            };
            unsafe {
                self.d2d_context.DrawRoundedRectangle(&shadow_rr, &shadow_brush, 1.5, None);
            }
        }

        // Crisp outer border ring.
        if let Ok(outer_brush) = self.make_brush(palette.pill_border_outer) {
            let outer_rr = D2D1_ROUNDED_RECT {
                rect: D2D_RECT_F {
                    left: pill.x + 0.5,
                    top: pill.y + 0.5,
                    right: pill.right() - 0.5,
                    bottom: pill.bottom() - 0.5,
                },
                radiusX: r,
                radiusY: r,
            };
            unsafe {
                self.d2d_context.DrawRoundedRectangle(&outer_rr, &outer_brush, 1.0, None);
            }
        }

        // Inner specular glass highlight rim (macOS frosted rim effect).
        if let Ok(inner_brush) = self.make_brush(palette.pill_border_inner_highlight) {
            let inner_rr = D2D1_ROUNDED_RECT {
                rect: D2D_RECT_F {
                    left: pill.x + 1.25,
                    top: pill.y + 1.25,
                    right: pill.right() - 1.25,
                    bottom: pill.bottom() - 1.25,
                },
                radiusX: (r - 1.0).max(0.0),
                radiusY: (r - 1.0).max(0.0),
            };
            unsafe {
                self.d2d_context.DrawRoundedRectangle(&inner_rr, &inner_brush, 1.0, None);
            }
        }
    }

    fn draw_separator(&self, sep_x: f32, pill: RectF, palette: &DockPalette) {
        if let Ok(brush) = self.make_brush(palette.separator_color) {
            let pad = (pill.h * 0.22).max(10.0);
            unsafe {
                self.d2d_context.DrawLine(
                    Vector2 {
                        x: sep_x + 0.5,
                        y: pill.y + pad,
                    },
                    Vector2 {
                        x: sep_x + 0.5,
                        y: pill.bottom() - pad,
                    },
                    &brush,
                    1.0,
                    None,
                );
            }
        }
    }

    fn draw_item(
        &self,
        item: &ItemLayout,
        exe_path: &str,
        first_hwnd: Option<usize>,
        palette: &DockPalette,
        icons: &mut IconCache,
    ) {
        let ir = item.icon_rect;
        if ir.w < 4.0 || ir.h < 4.0 {
            return;
        }

        // Soft contact shadow ellipse underneath lifted/magnified icon.
        let lift = ((item.scale - 1.0) * 0.55 + item.bounce_offset_y * 0.025).clamp(0.0, 1.0);
        if lift > 0.05 {
            let shadow_alpha = (0.20 * (1.0 - item.bounce_offset_y / 48.0).clamp(0.25, 1.0) * lift)
                .clamp(0.0, 0.24);
            if let Ok(brush) = self.make_brush([0.0, 0.0, 0.0, shadow_alpha]) {
                let ellipse = D2D1_ELLIPSE {
                    point: Vector2 {
                        x: ir.center_x(),
                        y: ir.bottom() + item.bounce_offset_y - 1.0,
                    },
                    radiusX: ir.w * 0.34,
                    radiusY: 3.0,
                };
                unsafe {
                    self.d2d_context.FillEllipse(&ellipse, &brush);
                }
            }
        }

        let dest = D2D_RECT_F {
            left: ir.x,
            top: ir.y,
            right: ir.right(),
            bottom: ir.bottom(),
        };

        if let Some(bitmap) = icons.get_or_load(&self.d2d_context, &item.key, exe_path, first_hwnd) {
            unsafe {
                self.d2d_context.DrawBitmap(
                    &bitmap,
                    Some(&dest),
                    item.presence.clamp(0.0, 1.0),
                    D2D1_INTERPOLATION_MODE_HIGH_QUALITY_CUBIC,
                    None,
                    None,
                );
            }
        } else {
            // Crisp rounded fallback squircle tile with app initial.
            let mut bg = palette.fallback_tile_bg;
            bg[3] *= item.presence.clamp(0.0, 1.0);
            if let Ok(bg_brush) = self.make_brush(bg) {
                let rr = D2D1_ROUNDED_RECT {
                    rect: dest,
                    radiusX: ir.w * 0.24,
                    radiusY: ir.h * 0.24,
                };
                unsafe {
                    self.d2d_context.FillRoundedRectangle(&rr, &bg_brush);
                }
            }
            let initial: String = item
                .label
                .chars()
                .next()
                .map(|c| c.to_uppercase().collect())
                .unwrap_or_else(|| "?".to_string());
            let mut fg = palette.fallback_tile_text;
            fg[3] *= item.presence.clamp(0.0, 1.0);
            if let Ok(fg_brush) = self.make_brush(fg) {
                let wide: Vec<u16> = initial.encode_utf16().collect();
                unsafe {
                    self.d2d_context.DrawText(
                        &wide,
                        &self.fallback_format,
                        &dest,
                        &fg_brush,
                        windows::Win32::Graphics::Direct2D::D2D1_DRAW_TEXT_OPTIONS_CLIP,
                        windows::Win32::Graphics::DirectWrite::DWRITE_MEASURING_MODE_NATURAL,
                    );
                }
            }
        }

        // macOS running indicator dot (brighter & slightly pill-shaped when focused).
        if item.running {
            let dot_color = if item.focused {
                palette.dot_focused
            } else {
                palette.dot_running
            };
            if let Ok(dot_brush) = self.make_brush(dot_color) {
                let (dx, dy) = item.dot_center;
                if item.focused {
                    let rr = D2D1_ROUNDED_RECT {
                        rect: D2D_RECT_F {
                            left: dx - 4.0,
                            top: dy - 2.0,
                            right: dx + 4.0,
                            bottom: dy + 2.0,
                        },
                        radiusX: 2.0,
                        radiusY: 2.0,
                    };
                    unsafe {
                        self.d2d_context.FillRoundedRectangle(&rr, &dot_brush);
                    }
                } else {
                    let ellipse = D2D1_ELLIPSE {
                        point: Vector2 { x: dx, y: dy },
                        radiusX: 2.1,
                        radiusY: 2.1,
                    };
                    unsafe {
                        self.d2d_context.FillEllipse(&ellipse, &dot_brush);
                    }
                }
            }
        }
    }

    fn draw_tooltip(&self, tooltip: &TooltipLayout, strip_width: f32, palette: &DockPalette) {
        let alpha = tooltip.alpha.clamp(0.0, 1.0);
        if alpha <= 0.02 || tooltip.text.is_empty() {
            return;
        }
        let wide: Vec<u16> = tooltip.text.encode_utf16().collect();
        let text_w = unsafe {
            self.dwrite_factory
                .CreateTextLayout(&wide, &self.tooltip_format, 320.0, 32.0)
                .ok()
                .and_then(|layout| {
                    let mut metrics =
                        windows::Win32::Graphics::DirectWrite::DWRITE_TEXT_METRICS::default();
                    layout.GetMetrics(&mut metrics).ok()?;
                    Some(metrics.widthIncludingTrailingWhitespace.ceil())
                })
        }
        .unwrap_or_else(|| (tooltip.text.chars().count() as f32 * 8.0).max(24.0));

        let pad_x = 12.0;
        let box_w = (text_w + pad_x * 2.0).clamp(44.0, 300.0);
        let box_h = 26.0;
        let left = (tooltip.anchor_x - box_w * 0.5).clamp(8.0, (strip_width - box_w - 8.0).max(8.0));
        let top = (tooltip.bottom_y - box_h).max(4.0);
        let rect = D2D_RECT_F {
            left,
            top,
            right: left + box_w,
            bottom: top + box_h,
        };
        let rr = D2D1_ROUNDED_RECT {
            rect,
            radiusX: 8.0,
            radiusY: 8.0,
        };

        let mut bg = palette.tooltip_bg;
        bg[3] *= alpha;
        let mut border = palette.tooltip_border;
        border[3] *= alpha;
        let mut fg = palette.tooltip_text;
        fg[3] *= alpha;

        if let Ok(bg_brush) = self.make_brush(bg) {
            unsafe {
                self.d2d_context.FillRoundedRectangle(&rr, &bg_brush);
            }
        }
        if let Ok(border_brush) = self.make_brush(border) {
            unsafe {
                self.d2d_context.DrawRoundedRectangle(&rr, &border_brush, 1.0, None);
            }
        }
        if let Ok(fg_brush) = self.make_brush(fg) {
            unsafe {
                self.d2d_context.DrawText(
                    &wide,
                    &self.tooltip_format,
                    &rect,
                    &fg_brush,
                    windows::Win32::Graphics::Direct2D::D2D1_DRAW_TEXT_OPTIONS_CLIP,
                    windows::Win32::Graphics::DirectWrite::DWRITE_MEASURING_MODE_NATURAL,
                );
            }
        }
    }

    fn make_brush(&self, rgba: [f32; 4]) -> Result<ID2D1SolidColorBrush> {
        let color = D2D1_COLOR_F {
            r: rgba[0],
            g: rgba[1],
            b: rgba[2],
            a: rgba[3],
        };
        unsafe { self.d2d_context.CreateSolidColorBrush(&color, None) }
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
                windows::Win32::Foundation::HMODULE::default(),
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
