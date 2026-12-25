use dock_core::{
    DockItemKind, DockLayoutFrame, DockPalette, IconStyle, ItemLayout, RectF, TooltipLayout,
};
use windows::Win32::Foundation::HWND;
use windows::Win32::Graphics::Direct2D::Common::{
    D2D1_BEZIER_SEGMENT, D2D1_COLOR_F, D2D1_FIGURE_BEGIN_FILLED, D2D1_FIGURE_BEGIN_HOLLOW,
    D2D1_FIGURE_END_CLOSED, D2D1_FIGURE_END_OPEN, D2D1_GRADIENT_STOP, D2D_RECT_F,
};
use windows::Win32::Graphics::Direct2D::{
    D2D1_ANTIALIAS_MODE_PER_PRIMITIVE, D2D1_CAP_STYLE_ROUND, D2D1_DASH_STYLE_SOLID,
    D2D1_DRAW_TEXT_OPTIONS_CLIP, D2D1_ELLIPSE, D2D1_EXTEND_MODE_CLAMP, D2D1_GAMMA_2_2,
    D2D1_INTERPOLATION_MODE_HIGH_QUALITY_CUBIC, D2D1_LAYER_OPTIONS1_NONE, D2D1_LAYER_PARAMETERS1,
    D2D1_LINE_JOIN_ROUND, D2D1_LINEAR_GRADIENT_BRUSH_PROPERTIES, D2D1_ROUNDED_RECT,
    D2D1_STROKE_STYLE_PROPERTIES, ID2D1DeviceContext, ID2D1Factory1, ID2D1LinearGradientBrush,
    ID2D1RenderTarget, ID2D1SolidColorBrush, ID2D1StrokeStyle,
};
use windows::Win32::Graphics::DirectWrite::{
    DWRITE_FONT_STRETCH_NORMAL, DWRITE_FONT_STYLE_NORMAL, DWRITE_FONT_WEIGHT_BOLD,
    DWRITE_FONT_WEIGHT_MEDIUM, DWRITE_FONT_WEIGHT_SEMI_BOLD, DWRITE_MEASURING_MODE_NATURAL,
    DWRITE_PARAGRAPH_ALIGNMENT_CENTER, DWRITE_TEXT_ALIGNMENT_CENTER, DWRITE_TEXT_METRICS,
    DWRITE_WORD_WRAPPING_NO_WRAP, IDWriteFactory, IDWriteTextFormat,
};
use windows::core::{HSTRING, PCWSTR, Result, w};
use windows_numerics::{Matrix3x2, Vector2};

use crate::graphics::{GlassSurface, GraphicsCore, best_ui_font_family};
use crate::icons::IconCache;

pub struct CompositorRenderer {
    surface: GlassSurface,
    d2d_factory: ID2D1Factory1,
    dwrite_factory: IDWriteFactory,
    tooltip_format: IDWriteTextFormat,
    fallback_format: IDWriteTextFormat,
    badge_format: IDWriteTextFormat,
    round_stroke: Option<ID2D1StrokeStyle>,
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
        let ui_font = HSTRING::from(best_ui_font_family(core));

        let tooltip_format = unsafe {
            core.dwrite_factory.CreateTextFormat(
                PCWSTR(ui_font.as_ptr()),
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

        let badge_format = unsafe {
            core.dwrite_factory.CreateTextFormat(
                w!("Segoe UI"),
                None,
                DWRITE_FONT_WEIGHT_BOLD,
                DWRITE_FONT_STYLE_NORMAL,
                DWRITE_FONT_STRETCH_NORMAL,
                10.5,
                w!("en-US"),
            )?
        };
        unsafe {
            let _ = badge_format.SetTextAlignment(DWRITE_TEXT_ALIGNMENT_CENTER);
            let _ = badge_format.SetParagraphAlignment(DWRITE_PARAGRAPH_ALIGNMENT_CENTER);
            let _ = badge_format.SetWordWrapping(DWRITE_WORD_WRAPPING_NO_WRAP);
        }

        let stroke_props = D2D1_STROKE_STYLE_PROPERTIES {
            startCap: D2D1_CAP_STYLE_ROUND,
            endCap: D2D1_CAP_STYLE_ROUND,
            dashCap: D2D1_CAP_STYLE_ROUND,
            lineJoin: D2D1_LINE_JOIN_ROUND,
            miterLimit: 10.0,
            dashStyle: D2D1_DASH_STYLE_SOLID,
            dashOffset: 0.0,
        };
        let round_stroke = unsafe {
            windows::Win32::Graphics::Direct2D::ID2D1Factory::CreateStrokeStyle(
                &core.d2d_factory,
                &stroke_props,
                None,
            )
            .ok()
        };

        Ok(Self {
            surface,
            d2d_factory: core.d2d_factory.clone(),
            dwrite_factory: core.dwrite_factory.clone(),
            tooltip_format,
            fallback_format,
            badge_format,
            round_stroke,
            dpi_scale: dpi_scale.max(0.5),
        })
    }

    pub fn resize(&mut self, phys_width: u32, phys_height: u32, dpi_scale: f32) -> Result<()> {
        self.dpi_scale = dpi_scale.max(0.5);
        self.surface.resize(phys_width, phys_height, dpi_scale)
    }

    /// Returns `Ok(true)` normally, `Ok(false)` if GPU device was lost.
    #[allow(clippy::too_many_arguments)]
    pub fn render_frame(
        &mut self,
        frame: &DockLayoutFrame,
        palette: &DockPalette,
        icon_style: IconStyle,
        apple_builtin_icons: bool,
        icons: &mut IconCache,
        item_sources: &[(u64, String, Option<usize>)],
    ) -> Result<bool> {
        let s = self.dpi_scale;
        let pill = frame.pill_rect;
        let pill_visible =
            frame.visibility > 0.01 && frame.opacity > 0.01 && pill.w > 2.0 && pill.h > 2.0;

        self.surface.set_opacity(frame.opacity)?;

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
                self.draw_item(
                    ctx,
                    item,
                    exe_path,
                    first_hwnd,
                    palette,
                    icon_style,
                    apple_builtin_icons,
                    icons,
                );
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
        apple_builtin_icons: bool,
        icons: &mut IconCache,
    ) {
        let ir = item.icon_rect;
        if ir.w < 4.0 || ir.h < 4.0 {
            return;
        }
        let presence = item.presence.clamp(0.0, 1.0);
        let hover_t = ((item.scale - 1.0) / 0.62).clamp(0.0, 1.0);

        // Soft diffused Apple-style ambient shadow beneath the squircle.
        let bounce_fade = (1.0 - item.bounce_offset_y / 48.0).clamp(0.35, 1.0);
        let shadow_alpha = (0.15 + 0.08 * hover_t) * bounce_fade * presence;
        if let Ok(amb_brush) = make_brush(ctx, [0.0, 0.0, 0.0, shadow_alpha * 0.58]) {
            let r = ir.w * 0.224;
            let drop_y = 2.5 + hover_t * 1.5 + item.bounce_offset_y * 0.4;
            let amb_rr = D2D1_ROUNDED_RECT {
                rect: D2D_RECT_F {
                    left: ir.x + 1.0,
                    top: ir.y + drop_y,
                    right: ir.right() - 1.0,
                    bottom: ir.bottom() + drop_y,
                },
                radiusX: r,
                radiusY: r,
            };
            unsafe {
                ctx.FillRoundedRectangle(&amb_rr, &amb_brush);
            }
        }
        if let Ok(contact_brush) = make_brush(ctx, [0.0, 0.0, 0.0, shadow_alpha * 0.62]) {
            let ellipse = D2D1_ELLIPSE {
                point: Vector2 {
                    x: ir.center_x(),
                    y: ir.bottom() + item.bounce_offset_y - 0.5,
                },
                radiusX: ir.w * 0.34,
                radiusY: 2.0 + hover_t * 0.6,
            };
            unsafe {
                ctx.FillEllipse(&ellipse, &contact_brush);
            }
        }

        if item.kind == DockItemKind::StartButton {
            self.draw_apple_start_button(ctx, ir, hover_t, presence);
        } else if apple_builtin_icons
            && icon_style == IconStyle::MacosGloss
            && self.draw_apple_builtin_icon(ctx, &item.key, ir, hover_t, presence)
        {
            // Bespoke Apple-style vector icon rendered cleanly.
        } else {
            let cached = icons.get_or_load(ctx, &item.key, exe_path, first_hwnd);
            match icon_style {
                IconStyle::MacosGloss => {
                    self.draw_macos_squircle_icon(ctx, item, &cached, palette, presence);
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

        // macOS crimson unread notification badge overlapping top-right corner.
        if let Some(count) = item.unread_badge {
            self.draw_unread_badge(ctx, ir, count, presence);
        }

        // macOS running indicator dot (brighter pill when focused).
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

    fn draw_apple_builtin_icon(
        &self,
        ctx: &ID2D1DeviceContext,
        key: &str,
        ir: RectF,
        hover_t: f32,
        presence: f32,
    ) -> bool {
        match key {
            "explorer.exe" => {
                self.draw_apple_finder_icon(ctx, ir, presence);
                true
            }
            "notepad.exe" => {
                self.draw_apple_notes_icon(ctx, ir, presence);
                true
            }
            "wt.exe" | "powershell.exe" | "pwsh.exe" | "cmd.exe" => {
                let is_pwsh = key == "powershell.exe" || key == "pwsh.exe";
                self.draw_apple_terminal_icon(ctx, ir, is_pwsh, hover_t, presence);
                true
            }
            _ => false,
        }
    }

    /// Iconic macOS Finder-inspired luminous aqua & ice-white smiling squircle.
    fn draw_apple_finder_icon(&self, ctx: &ID2D1DeviceContext, ir: RectF, presence: f32) {
        let rect = to_d2d_rect(ir);
        let radius = ir.w * 0.224;
        let tile_rr = D2D1_ROUNDED_RECT {
            rect,
            radiusX: radius,
            radiusY: radius,
        };

        let pushed = self.push_squircle_clip(ctx, rect, &tile_rr);

        // Right half base: luminous porcelain ice-white gradient.
        if let Ok(white_grad) = make_vertical_gradient(
            ctx,
            rect.top,
            rect.bottom,
            [0.97, 0.985, 1.0, presence],
            [0.86, 0.91, 0.97, presence],
        ) {
            unsafe {
                ctx.FillRoundedRectangle(&tile_rr, &white_grad);
            }
        }

        // Left half: smooth curved Bezier nose split painted in vibrant macOS sky-blue.
        if let Ok(path) = unsafe { self.d2d_factory.CreatePathGeometry() }
            && let Ok(sink) = unsafe { path.Open() }
        {
            let x_top = ir.x + ir.w * 0.56;
            let x_nose = ir.x + ir.w * 0.44;
            let x_mid_out = ir.x + ir.w * 0.555;
            let x_bot = ir.x + ir.w * 0.475;
            unsafe {
                sink.BeginFigure(
                    Vector2 {
                        x: rect.left - 2.0,
                        y: rect.top - 2.0,
                    },
                    D2D1_FIGURE_BEGIN_FILLED,
                );
                sink.AddLine(Vector2 {
                    x: x_top,
                    y: rect.top - 2.0,
                });
                sink.AddBezier(&D2D1_BEZIER_SEGMENT {
                    point1: Vector2 {
                        x: ir.x + ir.w * 0.50,
                        y: ir.y + ir.h * 0.22,
                    },
                    point2: Vector2 {
                        x: x_nose,
                        y: ir.y + ir.h * 0.42,
                    },
                    point3: Vector2 {
                        x: x_nose,
                        y: ir.y + ir.h * 0.56,
                    },
                });
                sink.AddLine(Vector2 {
                    x: x_mid_out,
                    y: ir.y + ir.h * 0.57,
                });
                sink.AddBezier(&D2D1_BEZIER_SEGMENT {
                    point1: Vector2 {
                        x: ir.x + ir.w * 0.525,
                        y: ir.y + ir.h * 0.74,
                    },
                    point2: Vector2 {
                        x: ir.x + ir.w * 0.495,
                        y: ir.y + ir.h * 0.88,
                    },
                    point3: Vector2 {
                        x: x_bot,
                        y: rect.bottom + 2.0,
                    },
                });
                sink.AddLine(Vector2 {
                    x: rect.left - 2.0,
                    y: rect.bottom + 2.0,
                });
                sink.EndFigure(D2D1_FIGURE_END_CLOSED);
                let _ = sink.Close();
            }
            if let Ok(blue_grad) = make_vertical_gradient(
                ctx,
                rect.top,
                rect.bottom,
                [0.235, 0.776, 1.0, presence],
                [0.078, 0.518, 1.0, presence],
            ) {
                unsafe {
                    ctx.FillGeometry(&path, &blue_grad, None);
                }
            }
            // Subtle ridge line along the nose contour for crisp depth.
            if let Ok(ridge_brush) = make_brush(ctx, [0.05, 0.26, 0.58, 0.24 * presence]) {
                unsafe {
                    ctx.DrawGeometry(
                        &path,
                        &ridge_brush,
                        (ir.w * 0.018).max(0.8),
                        self.round_stroke.as_ref(),
                    );
                }
            }
        }

        // Minimalist dark-navy vertical capsule eyes & warm curved smile.
        let ink_color = [0.09, 0.14, 0.24, 0.90 * presence];
        if let Ok(ink) = make_brush(ctx, ink_color) {
            let eye_w = (ir.w * 0.068).max(2.6);
            let eye_h = (ir.h * 0.125).max(5.0);
            let eye_y = ir.y + ir.h * 0.34;
            for rx in [0.275_f32, 0.725_f32] {
                let ex = ir.x + ir.w * rx - eye_w * 0.5;
                let rr = D2D1_ROUNDED_RECT {
                    rect: D2D_RECT_F {
                        left: ex,
                        top: eye_y,
                        right: ex + eye_w,
                        bottom: eye_y + eye_h,
                    },
                    radiusX: eye_w * 0.5,
                    radiusY: eye_w * 0.5,
                };
                unsafe {
                    ctx.FillRoundedRectangle(&rr, &ink);
                }
            }

            if let Ok(smile_path) = unsafe { self.d2d_factory.CreatePathGeometry() }
                && let Ok(sink) = unsafe { smile_path.Open() }
            {
                let sy = ir.y + ir.h * 0.67;
                unsafe {
                    sink.BeginFigure(
                        Vector2 {
                            x: ir.x + ir.w * 0.24,
                            y: sy,
                        },
                        D2D1_FIGURE_BEGIN_HOLLOW,
                    );
                    sink.AddBezier(&D2D1_BEZIER_SEGMENT {
                        point1: Vector2 {
                            x: ir.x + ir.w * 0.39,
                            y: ir.y + ir.h * 0.83,
                        },
                        point2: Vector2 {
                            x: ir.x + ir.w * 0.61,
                            y: ir.y + ir.h * 0.83,
                        },
                        point3: Vector2 {
                            x: ir.x + ir.w * 0.76,
                            y: sy,
                        },
                    });
                    sink.EndFigure(D2D1_FIGURE_END_OPEN);
                    let _ = sink.Close();
                    ctx.DrawGeometry(
                        &smile_path,
                        &ink,
                        (ir.w * 0.052).max(2.0),
                        self.round_stroke.as_ref(),
                    );
                }
            }
        }

        if pushed {
            unsafe {
                ctx.PopLayer();
            }
        }
        self.draw_apple_bevel_rims(ctx, rect, radius, 0.76 * presence, 0.16 * presence);
    }

    /// Iconic macOS Notes-inspired warm golden-amber header + ivory lined paper squircle.
    fn draw_apple_notes_icon(&self, ctx: &ID2D1DeviceContext, ir: RectF, presence: f32) {
        let rect = to_d2d_rect(ir);
        let radius = ir.w * 0.224;
        let tile_rr = D2D1_ROUNDED_RECT {
            rect,
            radiusX: radius,
            radiusY: radius,
        };

        let pushed = self.push_squircle_clip(ctx, rect, &tile_rr);

        // Ivory paper body.
        if let Ok(paper) = make_vertical_gradient(
            ctx,
            rect.top,
            rect.bottom,
            [1.0, 0.992, 0.976, presence],
            [0.955, 0.945, 0.910, presence],
        ) {
            unsafe {
                ctx.FillRoundedRectangle(&tile_rr, &paper);
            }
        }

        // Golden-amber header band (top 28%).
        let band_h = ir.h * 0.28;
        let band_rect = D2D_RECT_F {
            left: rect.left - 1.0,
            top: rect.top - 1.0,
            right: rect.right + 1.0,
            bottom: rect.top + band_h,
        };
        if let Ok(gold) = make_vertical_gradient(
            ctx,
            rect.top,
            rect.top + band_h,
            [1.0, 0.82, 0.22, presence],
            [0.96, 0.635, 0.0, presence],
        ) {
            unsafe {
                ctx.FillRectangle(&band_rect, &gold);
            }
        }

        // Crisp subtle header bottom shadow rule.
        if let Ok(sep) = make_brush(ctx, [0.70, 0.50, 0.12, 0.26 * presence]) {
            unsafe {
                ctx.DrawLine(
                    Vector2 {
                        x: rect.left,
                        y: rect.top + band_h + 0.5,
                    },
                    Vector2 {
                        x: rect.right,
                        y: rect.top + band_h + 0.5,
                    },
                    &sep,
                    1.0,
                    None,
                );
            }
        }

        // Subtle perforated tear dots just below header.
        if let Ok(dot_brush) = make_brush(ctx, [0.74, 0.72, 0.68, 0.55 * presence]) {
            let dot_y = rect.top + band_h + ir.h * 0.075;
            let count = 9;
            let margin = ir.w * 0.12;
            let step = (ir.w - margin * 2.0) / (count - 1) as f32;
            let r = (ir.w * 0.014).max(0.6);
            for i in 0..count {
                let el = D2D1_ELLIPSE {
                    point: Vector2 {
                        x: ir.x + margin + i as f32 * step,
                        y: dot_y,
                    },
                    radiusX: r,
                    radiusY: r,
                };
                unsafe {
                    ctx.FillEllipse(&el, &dot_brush);
                }
            }
        }

        // Clean horizontal ruled writing lines.
        if let Ok(line_brush) = make_brush(ctx, [0.68, 0.67, 0.64, 0.42 * presence]) {
            let x0 = ir.x + ir.w * 0.14;
            let x1 = ir.right() - ir.w * 0.14;
            for ratio in [0.51_f32, 0.65_f32, 0.79_f32] {
                let ly = ir.y + ir.h * ratio;
                unsafe {
                    ctx.DrawLine(
                        Vector2 { x: x0, y: ly },
                        Vector2 { x: x1, y: ly },
                        &line_brush,
                        (ir.w * 0.02).max(0.9),
                        None,
                    );
                }
            }
        }

        if pushed {
            unsafe {
                ctx.PopLayer();
            }
        }
        self.draw_apple_bevel_rims(ctx, rect, radius, 0.78 * presence, 0.16 * presence);
    }

    /// Iconic macOS Terminal-inspired brushed silver bezel + obsidian screen + crisp `>_`.
    fn draw_apple_terminal_icon(
        &self,
        ctx: &ID2D1DeviceContext,
        ir: RectF,
        is_powershell: bool,
        hover_t: f32,
        presence: f32,
    ) {
        let rect = to_d2d_rect(ir);
        let radius = ir.w * 0.224;
        let outer_rr = D2D1_ROUNDED_RECT {
            rect,
            radiusX: radius,
            radiusY: radius,
        };

        // Brushed aluminum outer frame.
        if let Ok(frame_brush) = make_vertical_gradient(
            ctx,
            rect.top,
            rect.bottom,
            [0.91, 0.925, 0.95, presence],
            [0.73, 0.76, 0.81, presence],
        ) {
            unsafe {
                ctx.FillRoundedRectangle(&outer_rr, &frame_brush);
            }
        }

        // Recessed obsidian terminal display.
        let bezel = (ir.w * 0.075).max(2.6);
        let screen_rect = D2D_RECT_F {
            left: rect.left + bezel,
            top: rect.top + bezel,
            right: rect.right - bezel,
            bottom: rect.bottom - bezel,
        };
        let screen_r = (radius - bezel * 0.75).max(2.0);
        let screen_rr = D2D1_ROUNDED_RECT {
            rect: screen_rect,
            radiusX: screen_r,
            radiusY: screen_r,
        };
        let screen_top = if is_powershell {
            [0.09, 0.18 + hover_t * 0.03, 0.34, presence]
        } else {
            [0.14 + hover_t * 0.02, 0.16 + hover_t * 0.02, 0.19 + hover_t * 0.02, presence]
        };
        let screen_bot = if is_powershell {
            [0.04, 0.08, 0.18, presence]
        } else {
            [0.075, 0.086, 0.106, presence]
        };
        if let Ok(screen_brush) =
            make_vertical_gradient(ctx, screen_rect.top, screen_rect.bottom, screen_top, screen_bot)
        {
            unsafe {
                ctx.FillRoundedRectangle(&screen_rr, &screen_brush);
            }
        }

        // Crisp `>_` prompt glyph.
        let glyph_color = if is_powershell {
            [0.44, 0.82, 1.0, 0.98 * presence]
        } else {
            [0.96, 0.97, 1.0, 0.96 * presence]
        };
        let stroke_w = (ir.w * 0.068).max(2.2);
        if let Ok(gb) = make_brush(ctx, glyph_color) {
            let sx = ir.x + ir.w * 0.25;
            let mid_x = ir.x + ir.w * 0.43;
            let top_y = ir.y + ir.h * 0.31;
            let mid_y = ir.y + ir.h * 0.44;
            let bot_y = ir.y + ir.h * 0.57;
            unsafe {
                ctx.DrawLine(
                    Vector2 { x: sx, y: top_y },
                    Vector2 { x: mid_x, y: mid_y },
                    &gb,
                    stroke_w,
                    self.round_stroke.as_ref(),
                );
                ctx.DrawLine(
                    Vector2 { x: mid_x, y: mid_y },
                    Vector2 { x: sx, y: bot_y },
                    &gb,
                    stroke_w,
                    self.round_stroke.as_ref(),
                );
                ctx.DrawLine(
                    Vector2 {
                        x: ir.x + ir.w * 0.49,
                        y: bot_y + ir.h * 0.03,
                    },
                    Vector2 {
                        x: ir.x + ir.w * 0.72,
                        y: bot_y + ir.h * 0.03,
                    },
                    &gb,
                    stroke_w,
                    self.round_stroke.as_ref(),
                );
            }
        }

        self.draw_apple_bevel_rims(ctx, rect, radius, 0.82 * presence, 0.20 * presence);
    }

    /// Clean Apple sapphire-azure Start button with 4 crisp porcelain-white glass panes.
    fn draw_apple_start_button(
        &self,
        ctx: &ID2D1DeviceContext,
        ir: RectF,
        hover_t: f32,
        presence: f32,
    ) {
        let rect = to_d2d_rect(ir);
        let radius = ir.w * 0.224;
        let tile_rr = D2D1_ROUNDED_RECT {
            rect,
            radiusX: radius,
            radiusY: radius,
        };

        let boost = hover_t * 0.05;
        let top_col = [
            (0.204 + boost).min(1.0),
            (0.659 + boost).min(1.0),
            1.0,
            presence,
        ];
        let bot_col = [
            (0.039 + boost * 0.4).min(1.0),
            (0.400 + boost * 0.4).min(1.0),
            1.0,
            presence,
        ];
        if let Ok(bg_brush) = make_vertical_gradient(ctx, rect.top, rect.bottom, top_col, bot_col) {
            unsafe {
                ctx.FillRoundedRectangle(&tile_rr, &bg_brush);
            }
        }

        // 4 ultra-crisp porcelain-white rounded Fluent window panes with delicate micro-shadow.
        let grid_size = ir.w * 0.48;
        let gap = (ir.w * 0.055).max(2.0);
        let pane_size = (grid_size - gap) * 0.5;
        let start_x = ir.x + (ir.w - grid_size) * 0.5;
        let start_y = ir.y + (ir.h - grid_size) * 0.5;
        let pane_r = (pane_size * 0.16).max(1.5);

        if let Ok(pane_shadow) = make_brush(ctx, [0.0, 0.10, 0.36, 0.20 * presence]) {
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
            [1.0, 1.0, 1.0, 0.99 * presence],
            [0.91, 0.955, 1.0, 0.95 * presence],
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

        self.draw_apple_bevel_rims(ctx, rect, radius, 0.78 * presence, 0.18 * presence);
    }

    /// True macOS Sonoma/Sequoia squircle presentation for extracted app icons:
    /// full-bleed icons clip edge-to-edge cleanly; floating logos sit on pure porcelain white
    /// (or obsidian graphite if the logo itself is mostly pale/white). No muddy tint, no foggy oval!
    fn draw_macos_squircle_icon(
        &self,
        ctx: &ID2D1DeviceContext,
        item: &ItemLayout,
        cached: &crate::icons::CachedIcon,
        palette: &DockPalette,
        presence: f32,
    ) {
        let ir = item.icon_rect;
        let rect = to_d2d_rect(ir);
        let radius = ir.w * 0.224;
        let tile_rr = D2D1_ROUNDED_RECT {
            rect,
            radiusX: radius,
            radiusY: radius,
        };

        let pushed = self.push_squircle_clip(ctx, rect, &tile_rr);

        if let Some(ref bitmap) = cached.bitmap {
            if cached.is_full_bleed {
                // Edge-to-edge full-bleed icon clipped straight into the Apple squircle.
                unsafe {
                    ctx.DrawBitmap(
                        bitmap,
                        Some(&rect),
                        presence,
                        D2D1_INTERPOLATION_MODE_HIGH_QUALITY_CUBIC,
                        None,
                        None,
                    );
                }
            } else {
                let (top_c, bot_c) = if cached.is_mostly_light {
                    (
                        [0.180, 0.196, 0.235, 0.99 * presence],
                        [0.106, 0.118, 0.149, 0.99 * presence],
                    )
                } else {
                    (
                        [1.0, 1.0, 1.0, 0.99 * presence],
                        [0.945, 0.957, 0.976, 0.99 * presence],
                    )
                };
                if let Ok(plate_brush) =
                    make_vertical_gradient(ctx, rect.top, rect.bottom, top_c, bot_c)
                {
                    unsafe {
                        ctx.FillRoundedRectangle(&tile_rr, &plate_brush);
                    }
                }
                let inset = ir.w * 0.075;
                let dest = D2D_RECT_F {
                    left: rect.left + inset,
                    top: rect.top + inset,
                    right: rect.right - inset,
                    bottom: rect.bottom - inset,
                };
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
            }
        } else {
            self.draw_fallback_tile(ctx, item, palette, rect, presence);
        }

        if pushed {
            unsafe {
                ctx.PopLayer();
            }
        }

        self.draw_apple_bevel_rims(ctx, rect, radius, 0.78 * presence, 0.16 * presence);
    }

    fn push_squircle_clip(
        &self,
        ctx: &ID2D1DeviceContext,
        rect: D2D_RECT_F,
        tile_rr: &D2D1_ROUNDED_RECT,
    ) -> bool {
        let geom = unsafe { self.d2d_factory.CreateRoundedRectangleGeometry(tile_rr) }.ok();
        if let Some(ref g) = geom {
            let params = D2D1_LAYER_PARAMETERS1 {
                contentBounds: rect,
                geometricMask: std::mem::ManuallyDrop::new(Some(g.clone().into())),
                maskAntialiasMode: D2D1_ANTIALIAS_MODE_PER_PRIMITIVE,
                maskTransform: Matrix3x2::identity(),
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
        }
    }

    /// Crisp Apple top-edge specular bevel rim fading to 0 by 38% height + delicate outer contour.
    fn draw_apple_bevel_rims(
        &self,
        ctx: &ID2D1DeviceContext,
        rect: D2D_RECT_F,
        radius: f32,
        inner_alpha: f32,
        outer_alpha: f32,
    ) {
        let h = rect.bottom - rect.top;
        let inner_rr = D2D1_ROUNDED_RECT {
            rect: D2D_RECT_F {
                left: rect.left + 0.6,
                top: rect.top + 0.6,
                right: rect.right - 0.6,
                bottom: rect.bottom - 0.6,
            },
            radiusX: (radius - 0.6).max(0.0),
            radiusY: (radius - 0.6).max(0.0),
        };
        if let Ok(rim_brush) = make_vertical_gradient(
            ctx,
            rect.top,
            rect.top + h * 0.38,
            [1.0, 1.0, 1.0, inner_alpha],
            [1.0, 1.0, 1.0, 0.0],
        ) {
            unsafe {
                ctx.DrawRoundedRectangle(&inner_rr, &rim_brush, 0.9, None);
            }
        }

        let outer_rr = D2D1_ROUNDED_RECT {
            rect: D2D_RECT_F {
                left: rect.left + 0.2,
                top: rect.top + 0.2,
                right: rect.right - 0.2,
                bottom: rect.bottom - 0.2,
            },
            radiusX: radius,
            radiusY: radius,
        };
        if let Ok(edge_brush) = make_brush(ctx, [0.0, 0.0, 0.0, outer_alpha]) {
            unsafe {
                ctx.DrawRoundedRectangle(&outer_rr, &edge_brush, 0.6, None);
            }
        }
    }

    /// macOS crimson unread badge (`#FF3B30`) overlapping the icon's top-right corner.
    fn draw_unread_badge(
        &self,
        ctx: &ID2D1DeviceContext,
        ir: RectF,
        count: u32,
        presence: f32,
    ) {
        let (pill_w, pill_h, label) = if count == 0 {
            (11.0, 11.0, None)
        } else {
            let text = if count > 99 {
                "99+".to_string()
            } else {
                count.to_string()
            };
            let w = (17.5_f32).max(10.0 + text.len() as f32 * 6.4);
            (w, 17.5, Some(text))
        };

        let cx = ir.right() - 3.5;
        let cy = ir.y + 4.0;
        let rect = D2D_RECT_F {
            left: cx - pill_w * 0.5,
            top: cy - pill_h * 0.5,
            right: cx + pill_w * 0.5,
            bottom: cy + pill_h * 0.5,
        };
        let rr = D2D1_ROUNDED_RECT {
            rect,
            radiusX: pill_h * 0.5,
            radiusY: pill_h * 0.5,
        };

        // Soft drop shadow beneath badge.
        if let Ok(shadow) = make_brush(ctx, [0.0, 0.0, 0.0, 0.28 * presence]) {
            let srr = D2D1_ROUNDED_RECT {
                rect: D2D_RECT_F {
                    left: rect.left,
                    top: rect.top + 1.2,
                    right: rect.right,
                    bottom: rect.bottom + 1.2,
                },
                radiusX: pill_h * 0.5,
                radiusY: pill_h * 0.5,
            };
            unsafe {
                ctx.FillRoundedRectangle(&srr, &shadow);
            }
        }

        if let Ok(grad) = make_vertical_gradient(
            ctx,
            rect.top,
            rect.bottom,
            [1.0, 0.27, 0.22, 0.99 * presence],
            [0.88, 0.14, 0.10, 0.99 * presence],
        ) {
            unsafe {
                ctx.FillRoundedRectangle(&rr, &grad);
            }
        }

        if let Ok(ring) = make_brush(ctx, [1.0, 1.0, 1.0, 0.48 * presence]) {
            unsafe {
                ctx.DrawRoundedRectangle(&rr, &ring, 0.8, None);
            }
        }

        if let Some(text) = label
            && let Ok(fg) = make_brush(ctx, [1.0, 1.0, 1.0, 0.98 * presence])
        {
            let wide: Vec<u16> = text.encode_utf16().collect();
            unsafe {
                ctx.DrawText(
                    &wide,
                    &self.badge_format,
                    &rect,
                    &fg,
                    D2D1_DRAW_TEXT_OPTIONS_CLIP,
                    DWRITE_MEASURING_MODE_NATURAL,
                );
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
                radiusX: (dest.right - dest.left) * 0.224,
                radiusY: (dest.bottom - dest.top) * 0.224,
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
        let left =
            (tooltip.anchor_x - box_w * 0.5).clamp(8.0, (strip_width - box_w - 8.0).max(8.0));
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
                endPoint: Vector2 {
                    x: 0.0,
                    y: bottom_y,
                },
            },
            None,
            &collection,
        )
    }
}
