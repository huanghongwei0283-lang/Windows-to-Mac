use dock_core::{
    DockItemKind, DockLayoutFrame, DockPalette, IconStyle, ItemLayout, RectF, ResolvedTheme,
    TooltipLayout,
};
use windows::Win32::Foundation::HWND;
use windows::Win32::Graphics::Direct2D::Common::{
    D2D1_COLOR_F, D2D1_GRADIENT_STOP, D2D_RECT_F,
};
use windows::Win32::Graphics::Direct2D::{
    D2D1_DRAW_TEXT_OPTIONS_CLIP, D2D1_ELLIPSE, D2D1_EXTEND_MODE_CLAMP, D2D1_GAMMA_2_2,
    D2D1_INTERPOLATION_MODE_HIGH_QUALITY_CUBIC, D2D1_LAYER_OPTIONS1_NONE, D2D1_LAYER_PARAMETERS1,
    D2D1_LINEAR_GRADIENT_BRUSH_PROPERTIES, D2D1_ROUNDED_RECT, ID2D1DeviceContext, ID2D1Factory1,
    ID2D1LinearGradientBrush, ID2D1RenderTarget, ID2D1SolidColorBrush,
};
use windows::Win32::Graphics::DirectWrite::{
    DWRITE_FONT_STRETCH_NORMAL, DWRITE_FONT_STYLE_NORMAL, DWRITE_FONT_WEIGHT_MEDIUM,
    DWRITE_FONT_WEIGHT_SEMI_BOLD, DWRITE_MEASURING_MODE_NATURAL, DWRITE_PARAGRAPH_ALIGNMENT_CENTER,
    DWRITE_TEXT_ALIGNMENT_CENTER, DWRITE_TEXT_METRICS, DWRITE_WORD_WRAPPING_NO_WRAP,
    IDWriteFactory, IDWriteTextFormat,
};
use windows::core::{Result, w};
use windows_numerics::Vector2;

use crate::graphics::{GlassSurface, GraphicsCore};
use crate::icons::IconCache;

pub struct CompositorRenderer {
    surface: GlassSurface,
    d2d_factory: ID2D1Factory1,
    dwrite_factory: IDWriteFactory,
    tooltip_format: IDWriteTextFormat,
    fallback_format: IDWriteTextFormat,
    dpi_scale: f32,
}

impl CompositorRenderer {
    pub fn new(
        core: &GraphicsCore,
        hwnd: HWND,
        phys_width: u32,
        phys_height: u32,
        dpi_scale: f32,
    ) -> Result<Self> {
        let surface = GlassSurface::new(core, hwnd, phys_width, phys_height, dpi_scale)?;

        let tooltip_format = unsafe {
            core.dwrite_factory.CreateTextFormat(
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
            core.dwrite_factory.CreateTextFormat(
                w!("Segoe UI"),
                None,
                DWRITE_FONT_WEIGHT_SEMI_BOLD,
                DWRITE_FONT_STYLE_NORMAL,
                DWRITE_FONT_STRETCH_NORMAL,
                19.0,
                w!("en-US"),
            )?
        };
        unsafe {
            let _ = fallback_format.SetTextAlignment(DWRITE_TEXT_ALIGNMENT_CENTER);
            let _ = fallback_format.SetParagraphAlignment(DWRITE_PARAGRAPH_ALIGNMENT_CENTER);
        }

        Ok(Self {
            surface,
            d2d_factory: core.d2d_factory.clone(),
            dwrite_factory: core.dwrite_factory.clone(),
            tooltip_format,
            fallback_format,
            dpi_scale: dpi_scale.max(0.5),
        })
    }

    pub fn resize(&mut self, phys_width: u32, phys_height: u32, dpi_scale: f32) -> Result<()> {
        self.dpi_scale = dpi_scale.max(0.5);
        self.surface.resize(phys_width, phys_height, dpi_scale)
    }

    /// Returns `Ok(true)` normally, `Ok(false)` if GPU device was lost.
    pub fn render_frame(
        &mut self,
        frame: &DockLayoutFrame,
        palette: &DockPalette,
        icon_style: IconStyle,
        icons: &mut IconCache,
        item_sources: &[(u64, String, Option<usize>)],
    ) -> Result<bool> {
        let s = self.dpi_scale;
        let pill = frame.pill_rect;
        let pill_visible = frame.visibility > 0.01 && pill.w > 2.0 && pill.h > 2.0;

        if pill_visible {
            self.surface.update_glass_rect(
                pill.x * s,
                pill.y * s,
                pill.w * s,
                pill.h * s,
                frame.pill_corner_radius * s,
                palette.pill_tint_rgba,
                1.0,
            )?;
        } else {
            self.surface.hide_glass()?;
        }

        self.surface.begin_draw();
        if pill_visible {
            let ctx = self.surface.d2d();
            self.draw_pill_borders(ctx, pill, frame.pill_corner_radius, palette);

            if let Some(sep_x) = frame.separator_x {
                self.draw_separator(ctx, sep_x, pill, palette);
            }

            for item in &frame.items {
                let (exe_path, first_hwnd) = item_sources
                    .iter()
                    .find(|(id, _, _)| *id == item.id)
                    .map(|(_, path, hwnd)| (path.as_str(), *hwnd))
                    .unwrap_or(("", None));
                self.draw_item(ctx, item, exe_path, first_hwnd, palette, icon_style, icons);
            }

            if let Some(ref tooltip) = frame.tooltip {
                self.draw_tooltip(ctx, tooltip, frame.strip_width, palette);
            }
        }
        self.surface.end_draw_and_present()
    }

    fn draw_pill_borders(
        &self,
        ctx: &ID2D1DeviceContext,
        pill: RectF,
        corner_radius: f32,
        palette: &DockPalette,
    ) {
        let r = corner_radius.min(pill.h * 0.5);
        if let Ok(shadow_brush) = make_brush(ctx, palette.pill_shadow) {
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
                ctx.DrawRoundedRectangle(&shadow_rr, &shadow_brush, 1.6, None);
            }
        }

        if let Ok(outer_brush) = make_brush(ctx, palette.pill_border_outer) {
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
                ctx.DrawRoundedRectangle(&outer_rr, &outer_brush, 1.0, None);
            }
        }

        // Top-to-bottom specular inner rim around the frosted glass pill.
        let inner_rect = D2D_RECT_F {
            left: pill.x + 1.25,
            top: pill.y + 1.25,
            right: pill.right() - 1.25,
            bottom: pill.bottom() - 1.25,
        };
        let inner_rr = D2D1_ROUNDED_RECT {
            rect: inner_rect,
            radiusX: (r - 1.0).max(0.0),
            radiusY: (r - 1.0).max(0.0),
        };
        let hi = palette.pill_border_inner_highlight;
        if let Ok(rim_brush) = make_vertical_gradient(
            ctx,
            inner_rect.top,
            inner_rect.bottom,
            hi,
            [hi[0], hi[1], hi[2], hi[3] * 0.25],
        ) {
            unsafe {
                ctx.DrawRoundedRectangle(&inner_rr, &rim_brush, 1.0, None);
            }
        }
    }

    fn draw_separator(
        &self,
        ctx: &ID2D1DeviceContext,
        sep_x: f32,
        pill: RectF,
        palette: &DockPalette,
    ) {
        if let Ok(brush) = make_brush(ctx, palette.separator_color) {
            let pad = (pill.h * 0.22).max(10.0);
            unsafe {
                ctx.DrawLine(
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

    #[allow(clippy::too_many_arguments)]
    fn draw_item(
        &self,
        ctx: &ID2D1DeviceContext,
        item: &ItemLayout,
        exe_path: &str,
        first_hwnd: Option<usize>,
        palette: &DockPalette,
        icon_style: IconStyle,
        icons: &mut IconCache,
    ) {
        let ir = item.icon_rect;
        if ir.w < 4.0 || ir.h < 4.0 {
            return;
        }
        let presence = item.presence.clamp(0.0, 1.0);
        let hover_t = ((item.scale - 1.0) / 0.62).clamp(0.0, 1.0);

        // Multi-layer soft grounded shadow under squircle icon.
        let bounce_fade = (1.0 - item.bounce_offset_y / 48.0).clamp(0.32, 1.0);
        let base_shadow = (0.14 + 0.14 * hover_t) * bounce_fade * presence;
        if let Ok(amb_brush) = make_brush(ctx, [0.0, 0.0, 0.0, base_shadow * 0.62]) {
            let r = ir.w * 0.23;
            let amb_rr = D2D1_ROUNDED_RECT {
                rect: D2D_RECT_F {
                    left: ir.x + 1.0,
                    top: ir.y + 3.0 + hover_t * 2.0 + item.bounce_offset_y * 0.45,
                    right: ir.right() - 1.0,
                    bottom: ir.bottom() + 3.0 + hover_t * 2.0 + item.bounce_offset_y * 0.45,
                },
                radiusX: r,
                radiusY: r,
            };
            unsafe {
                ctx.FillRoundedRectangle(&amb_rr, &amb_brush);
            }
        }
        if let Ok(contact_brush) = make_brush(ctx, [0.0, 0.0, 0.0, base_shadow * 0.85]) {
            let ellipse = D2D1_ELLIPSE {
                point: Vector2 {
                    x: ir.center_x(),
                    y: ir.bottom() + item.bounce_offset_y - 0.5,
                },
                radiusX: ir.w * 0.36,
                radiusY: 2.6 + hover_t * 0.8,
            };
            unsafe {
                ctx.FillEllipse(&ellipse, &contact_brush);
            }
        }

        if item.kind == DockItemKind::StartButton {
            self.draw_glossy_start_button(ctx, ir, hover_t, presence);
        } else {
            let cached = icons.get_or_load(ctx, &item.key, exe_path, first_hwnd);
            match icon_style {
                IconStyle::MacosGloss => {
                    self.draw_macos_gloss_icon(ctx, item, &cached, palette, hover_t, presence);
                }
                IconStyle::Raw => {
                    let dest = to_d2d_rect(ir);
                    if let Some(ref bitmap) = cached.bitmap {
                        unsafe {
                            ctx.DrawBitmap(
                                bitmap,
                                Some(&dest),
                                presence,
                                D2D1_INTERPOLATION_MODE_HIGH_QUALITY_CUBIC,
                                None,
                                None,
                            );
                        }
                    } else {
                        self.draw_fallback_tile(ctx, item, palette, dest, presence);
                    }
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
            if let Ok(dot_brush) = make_brush(ctx, dot_color) {
                let (dx, dy) = item.dot_center;
                if item.focused {
                    let rr = D2D1_ROUNDED_RECT {
                        rect: D2D_RECT_F {
                            left: dx - 4.2,
                            top: dy - 2.0,
                            right: dx + 4.2,
                            bottom: dy + 2.0,
                        },
                        radiusX: 2.0,
                        radiusY: 2.0,
                    };
                    unsafe {
                        ctx.FillRoundedRectangle(&rr, &dot_brush);
                    }
                } else {
                    let ellipse = D2D1_ELLIPSE {
                        point: Vector2 { x: dx, y: dy },
                        radiusX: 2.1,
                        radiusY: 2.1,
                    };
                    unsafe {
                        ctx.FillEllipse(&ellipse, &dot_brush);
                    }
                }
            }
        }
    }

    fn draw_macos_gloss_icon(
        &self,
        ctx: &ID2D1DeviceContext,
        item: &ItemLayout,
        cached: &crate::icons::CachedIcon,
        palette: &DockPalette,
        hover_t: f32,
        presence: f32,
    ) {
        let ir = item.icon_rect;
        let rect = to_d2d_rect(ir);
        let radius = ir.w * 0.225;
        let tile_rr = D2D1_ROUNDED_RECT {
            rect,
            radiusX: radius,
            radiusY: radius,
        };

        // 1. Squircle gradient plate blended subtly with the icon's dominant accent hue.
        let [ar, ag, ab] = cached.accent_rgb;
        let (top_color, bottom_color) = match palette.theme {
            ResolvedTheme::Light => (
                [
                    lerp(0.99, ar, 0.14),
                    lerp(0.99, ag, 0.14),
                    lerp(1.00, ab, 0.14),
                    0.96 * presence,
                ],
                [
                    lerp(0.87, ar, 0.24),
                    lerp(0.89, ag, 0.24),
                    lerp(0.93, ab, 0.24),
                    0.96 * presence,
                ],
            ),
            ResolvedTheme::Dark => (
                [
                    lerp(0.28, ar, 0.22),
                    lerp(0.30, ag, 0.22),
                    lerp(0.34, ab, 0.22),
                    0.94 * presence,
                ],
                [
                    lerp(0.14, ar, 0.18),
                    lerp(0.16, ag, 0.18),
                    lerp(0.20, ab, 0.18),
                    0.96 * presence,
                ],
            ),
        };

        if let Ok(plate_brush) =
            make_vertical_gradient(ctx, rect.top, rect.bottom, top_color, bottom_color)
        {
            unsafe {
                ctx.FillRoundedRectangle(&tile_rr, &plate_brush);
            }
        }

        // 2. Clip inner content + curved Apple glass specular sheen to squircle geometry.
        let geom = unsafe { self.d2d_factory.CreateRoundedRectangleGeometry(&tile_rr) }.ok();
        let pushed_layer = if let Some(ref g) = geom {
            let params = D2D1_LAYER_PARAMETERS1 {
                contentBounds: rect,
                geometricMask: std::mem::ManuallyDrop::new(Some(g.clone().into())),
                maskAntialiasMode:
                    windows::Win32::Graphics::Direct2D::D2D1_ANTIALIAS_MODE_PER_PRIMITIVE,
                maskTransform: windows_numerics::Matrix3x2::identity(),
                opacity: 1.0,
                opacityBrush: std::mem::ManuallyDrop::new(None),
                layerOptions: D2D1_LAYER_OPTIONS1_NONE,
            };
            unsafe {
                ctx.PushLayer(&params, None);
            }
            true
        } else {
            false
        };

        if let Some(ref bitmap) = cached.bitmap {
            let inset_ratio = if cached.is_full_bleed { 0.045 } else { 0.13 };
            let inset = ir.w * inset_ratio;
            let icon_dest = D2D_RECT_F {
                left: rect.left + inset,
                top: rect.top + inset,
                right: rect.right - inset,
                bottom: rect.bottom - inset,
            };
            unsafe {
                ctx.DrawBitmap(
                    bitmap,
                    Some(&icon_dest),
                    presence,
                    D2D1_INTERPOLATION_MODE_HIGH_QUALITY_CUBIC,
                    None,
                    None,
                );
            }
        } else {
            self.draw_fallback_tile(ctx, item, palette, rect, presence);
        }

        // Curved upper-half glossy specular glass sheen.
        self.draw_curved_sheen(ctx, ir, (0.28 + hover_t * 0.12) * presence);

        if pushed_layer {
            unsafe {
                ctx.PopLayer();
            }
        }

        // 3. Crisp 1px vertical gradient inner specular rim + subtle outer dark contour.
        self.draw_squircle_rims(ctx, rect, radius, 0.56 * presence, 0.22 * presence);
    }

    fn draw_glossy_start_button(
        &self,
        ctx: &ID2D1DeviceContext,
        ir: RectF,
        hover_t: f32,
        presence: f32,
    ) {
        let rect = to_d2d_rect(ir);
        let radius = ir.w * 0.225;
        let tile_rr = D2D1_ROUNDED_RECT {
            rect,
            radiusX: radius,
            radiusY: radius,
        };

        // Vibrant macOS sapphire-to-azure glass squircle.
        let top_boost = hover_t * 0.07;
        let top_col = [
            (0.22 + top_boost).min(1.0),
            (0.71 + top_boost).min(1.0),
            1.0,
            0.98 * presence,
        ];
        let bot_col = [
            (0.08 + top_boost * 0.5).min(1.0),
            (0.38 + top_boost * 0.5).min(1.0),
            0.90,
            0.98 * presence,
        ];
        if let Ok(bg_brush) = make_vertical_gradient(ctx, rect.top, rect.bottom, top_col, bot_col) {
            unsafe {
                ctx.FillRoundedRectangle(&tile_rr, &bg_brush);
            }
        }

        let geom = unsafe { self.d2d_factory.CreateRoundedRectangleGeometry(&tile_rr) }.ok();
        let pushed = if let Some(ref g) = geom {
            let params = D2D1_LAYER_PARAMETERS1 {
                contentBounds: rect,
                geometricMask: std::mem::ManuallyDrop::new(Some(g.clone().into())),
                maskAntialiasMode:
                    windows::Win32::Graphics::Direct2D::D2D1_ANTIALIAS_MODE_PER_PRIMITIVE,
                maskTransform: windows_numerics::Matrix3x2::identity(),
                opacity: 1.0,
                opacityBrush: std::mem::ManuallyDrop::new(None),
                layerOptions: D2D1_LAYER_OPTIONS1_NONE,
            };
            unsafe {
                ctx.PushLayer(&params, None);
            }
            true
        } else {
            false
        };

        // Subtle inner ambient glow behind panes.
        if let Ok(glow_brush) = make_brush(ctx, [1.0, 1.0, 1.0, (0.12 + hover_t * 0.06) * presence]) {
            let glow = D2D1_ELLIPSE {
                point: Vector2 {
                    x: ir.center_x(),
                    y: ir.y + ir.h * 0.52,
                },
                radiusX: ir.w * 0.34,
                radiusY: ir.h * 0.34,
            };
            unsafe {
                ctx.FillEllipse(&glow, &glow_brush);
            }
        }

        // 4 crisp frosted-white rounded Fluent window panes.
        let grid_size = ir.w * 0.50;
        let gap = (ir.w * 0.055).max(2.0);
        let pane_size = (grid_size - gap) * 0.5;
        let start_x = ir.x + (ir.w - grid_size) * 0.5;
        let start_y = ir.y + (ir.h - grid_size) * 0.5;
        let pane_r = (pane_size * 0.16).max(1.5);

        if let Ok(pane_shadow) = make_brush(ctx, [0.0, 0.08, 0.28, 0.22 * presence]) {
            for row in 0..2 {
                for col in 0..2 {
                    let px = start_x + col as f32 * (pane_size + gap);
                    let py = start_y + row as f32 * (pane_size + gap) + 1.0;
                    let rr = D2D1_ROUNDED_RECT {
                        rect: D2D_RECT_F {
                            left: px,
                            top: py,
                            right: px + pane_size,
                            bottom: py + pane_size,
                        },
                        radiusX: pane_r,
                        radiusY: pane_r,
                    };
                    unsafe {
                        ctx.FillRoundedRectangle(&rr, &pane_shadow);
                    }
                }
            }
        }

        if let Ok(pane_brush) = make_vertical_gradient(
            ctx,
            start_y,
            start_y + grid_size,
            [1.0, 1.0, 1.0, 0.98 * presence],
            [0.86, 0.94, 1.0, 0.92 * presence],
        ) {
            for row in 0..2 {
                for col in 0..2 {
                    let px = start_x + col as f32 * (pane_size + gap);
                    let py = start_y + row as f32 * (pane_size + gap);
                    let rr = D2D1_ROUNDED_RECT {
                        rect: D2D_RECT_F {
                            left: px,
                            top: py,
                            right: px + pane_size,
                            bottom: py + pane_size,
                        },
                        radiusX: pane_r,
                        radiusY: pane_r,
                    };
                    unsafe {
                        ctx.FillRoundedRectangle(&rr, &pane_brush);
                    }
                }
            }
        }

        self.draw_curved_sheen(ctx, ir, (0.34 + hover_t * 0.12) * presence);

        if pushed {
            unsafe {
                ctx.PopLayer();
            }
        }

        self.draw_squircle_rims(ctx, rect, radius, 0.64 * presence, 0.24 * presence);
    }

    fn draw_curved_sheen(&self, ctx: &ID2D1DeviceContext, ir: RectF, top_alpha: f32) {
        let sheen_ellipse = D2D1_ELLIPSE {
            point: Vector2 {
                x: ir.center_x(),
                y: ir.y + ir.h * 0.04,
            },
            radiusX: ir.w * 0.72,
            radiusY: ir.h * 0.44,
        };
        if let Ok(sheen_brush) = make_vertical_gradient(
            ctx,
            ir.y,
            ir.y + ir.h * 0.48,
            [1.0, 1.0, 1.0, top_alpha.clamp(0.0, 0.65)],
            [1.0, 1.0, 1.0, 0.0],
        ) {
            unsafe {
                ctx.FillEllipse(&sheen_brush_ellipse_ref(&sheen_ellipse), &sheen_brush);
            }
        }
    }

    fn draw_squircle_rims(
        &self,
        ctx: &ID2D1DeviceContext,
        rect: D2D_RECT_F,
        radius: f32,
        inner_alpha: f32,
        outer_alpha: f32,
    ) {
        let inner_rr = D2D1_ROUNDED_RECT {
            rect: D2D_RECT_F {
                left: rect.left + 0.75,
                top: rect.top + 0.75,
                right: rect.right - 0.75,
                bottom: rect.bottom - 0.75,
            },
            radiusX: (radius - 0.75).max(0.0),
            radiusY: (radius - 0.75).max(0.0),
        };
        if let Ok(rim_brush) = make_vertical_gradient(
            ctx,
            rect.top,
            rect.bottom,
            [1.0, 1.0, 1.0, inner_alpha],
            [1.0, 1.0, 1.0, inner_alpha * 0.14],
        ) {
            unsafe {
                ctx.DrawRoundedRectangle(&inner_rr, &rim_brush, 1.0, None);
            }
        }

        let outer_rr = D2D1_ROUNDED_RECT {
            rect: D2D_RECT_F {
                left: rect.left + 0.25,
                top: rect.top + 0.25,
                right: rect.right - 0.25,
                bottom: rect.bottom - 0.25,
            },
            radiusX: radius,
            radiusY: radius,
        };
        if let Ok(edge_brush) = make_brush(ctx, [0.0, 0.0, 0.0, outer_alpha]) {
            unsafe {
                ctx.DrawRoundedRectangle(&outer_rr, &edge_brush, 0.75, None);
            }
        }
    }

    fn draw_fallback_tile(
        &self,
        ctx: &ID2D1DeviceContext,
        item: &ItemLayout,
        palette: &DockPalette,
        dest: D2D_RECT_F,
        presence: f32,
    ) {
        let mut bg = palette.fallback_tile_bg;
        bg[3] *= presence;
        if let Ok(bg_brush) = make_brush(ctx, bg) {
            let rr = D2D1_ROUNDED_RECT {
                rect: dest,
                radiusX: (dest.right - dest.left) * 0.22,
                radiusY: (dest.bottom - dest.top) * 0.22,
            };
            unsafe {
                ctx.FillRoundedRectangle(&rr, &bg_brush);
            }
        }
        let initial: String = item
            .label
            .chars()
            .next()
            .map(|c| c.to_uppercase().collect())
            .unwrap_or_else(|| "?".to_string());
        let mut fg = palette.fallback_tile_text;
        fg[3] *= presence;
        if let Ok(fg_brush) = make_brush(ctx, fg) {
            let wide: Vec<u16> = initial.encode_utf16().collect();
            unsafe {
                ctx.DrawText(
                    &wide,
                    &self.fallback_format,
                    &dest,
                    &fg_brush,
                    D2D1_DRAW_TEXT_OPTIONS_CLIP,
                    DWRITE_MEASURING_MODE_NATURAL,
                );
            }
        }
    }

    fn draw_tooltip(
        &self,
        ctx: &ID2D1DeviceContext,
        tooltip: &TooltipLayout,
        strip_width: f32,
        palette: &DockPalette,
    ) {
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
                    let mut metrics = DWRITE_TEXT_METRICS::default();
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

        if let Ok(bg_brush) = make_brush(ctx, bg) {
            unsafe {
                ctx.FillRoundedRectangle(&rr, &bg_brush);
            }
        }
        if let Ok(border_brush) = make_brush(ctx, border) {
            unsafe {
                ctx.DrawRoundedRectangle(&rr, &border_brush, 1.0, None);
            }
        }
        if let Ok(fg_brush) = make_brush(ctx, fg) {
            unsafe {
                ctx.DrawText(
                    &wide,
                    &self.tooltip_format,
                    &rect,
                    &fg_brush,
                    D2D1_DRAW_TEXT_OPTIONS_CLIP,
                    DWRITE_MEASURING_MODE_NATURAL,
                );
            }
        }
    }
}

fn lerp(a: f32, b: f32, t: f32) -> f32 {
    a + (b - a) * t
}

fn sheen_brush_ellipse_ref(e: &D2D1_ELLIPSE) -> D2D1_ELLIPSE {
    *e
}

fn to_d2d_rect(r: RectF) -> D2D_RECT_F {
    D2D_RECT_F {
        left: r.x,
        top: r.y,
        right: r.right(),
        bottom: r.bottom(),
    }
}

pub fn make_brush(ctx: &ID2D1DeviceContext, rgba: [f32; 4]) -> Result<ID2D1SolidColorBrush> {
    unsafe {
        ctx.CreateSolidColorBrush(
            &D2D1_COLOR_F {
                r: rgba[0],
                g: rgba[1],
                b: rgba[2],
                a: rgba[3],
            },
            None,
        )
    }
}

pub fn make_vertical_gradient(
    ctx: &ID2D1DeviceContext,
    top_y: f32,
    bottom_y: f32,
    top_rgba: [f32; 4],
    bottom_rgba: [f32; 4],
) -> Result<ID2D1LinearGradientBrush> {
    let stops = [
        D2D1_GRADIENT_STOP {
            position: 0.0,
            color: D2D1_COLOR_F {
                r: top_rgba[0],
                g: top_rgba[1],
                b: top_rgba[2],
                a: top_rgba[3],
            },
        },
        D2D1_GRADIENT_STOP {
            position: 1.0,
            color: D2D1_COLOR_F {
                r: bottom_rgba[0],
                g: bottom_rgba[1],
                b: bottom_rgba[2],
                a: bottom_rgba[3],
            },
        },
    ];
    unsafe {
        let collection = ID2D1RenderTarget::CreateGradientStopCollection(
            ctx,
            &stops,
            D2D1_GAMMA_2_2,
            D2D1_EXTEND_MODE_CLAMP,
        )?;
        ctx.CreateLinearGradientBrush(
            &D2D1_LINEAR_GRADIENT_BRUSH_PROPERTIES {
                startPoint: Vector2 { x: 0.0, y: top_y },
                endPoint: Vector2 { x: 0.0, y: bottom_y },
            },
            None,
            &collection,
        )
    }
}
