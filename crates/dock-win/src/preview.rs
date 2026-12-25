use std::time::{Duration, Instant};

use dock_core::{DockPalette, RectF, Spring, SpringParams};
use windows::Win32::Foundation::{HINSTANCE, HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
use windows::Win32::Graphics::Direct2D::Common::D2D_RECT_F;
use windows::Win32::Graphics::Direct2D::{
    D2D1_DRAW_TEXT_OPTIONS_CLIP, D2D1_ELLIPSE, D2D1_ROUNDED_RECT,
};
use windows::Win32::Graphics::DirectWrite::{
    DWRITE_FONT_STRETCH_NORMAL, DWRITE_FONT_STYLE_NORMAL, DWRITE_FONT_WEIGHT_MEDIUM,
    DWRITE_FONT_WEIGHT_SEMI_BOLD, DWRITE_MEASURING_MODE_NATURAL, DWRITE_PARAGRAPH_ALIGNMENT_CENTER,
    DWRITE_TEXT_ALIGNMENT_CENTER, DWRITE_TEXT_ALIGNMENT_LEADING, DWRITE_WORD_WRAPPING_NO_WRAP,
    IDWriteTextFormat,
};
use windows::Win32::Graphics::Dwm::{
    DWM_THUMBNAIL_PROPERTIES, DWM_TNP_OPACITY, DWM_TNP_RECTDESTINATION,
    DWM_TNP_SOURCECLIENTAREAONLY, DWM_TNP_VISIBLE, DwmQueryThumbnailSourceSize,
    DwmRegisterThumbnail, DwmUnregisterThumbnail, DwmUpdateThumbnailProperties,
};
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, GetCursorPos, GetWindowTextLengthW,
    GetWindowTextW, HWND_TOPMOST, PostMessageW, RegisterClassW, SW_HIDE,
    SWP_NOACTIVATE, SWP_SHOWWINDOW, SetWindowPos, ShowWindow, WM_CLOSE, WM_LBUTTONDOWN,
    WNDCLASSW, WS_EX_NOACTIVATE, WS_EX_NOREDIRECTIONBITMAP, WS_EX_TOOLWINDOW, WS_EX_TOPMOST,
    WS_POPUP,
};
use windows::core::{BOOL, Result, w};
use windows_numerics::Vector2;

use crate::compositor::{make_brush, make_vertical_gradient};
use crate::graphics::{GlassSurface, GraphicsCore};
use crate::win_util::MonitorMetrics;

const CARD_W: f32 = 214.0;
const CARD_H: f32 = 164.0;
const CARD_GAP: f32 = 10.0;
const OUTER_PAD: f32 = 10.0;
const HEADER_H: f32 = 28.0;
const POPUP_RADIUS: f32 = 14.0;
const MAX_CARDS: usize = 6;

pub enum PreviewAction {
    ActivateWindow { hwnd: usize, anchor_rect: RectF },
    ClosedWindow,
}

struct ThumbCard {
    src_hwnd: usize,
    title: String,
    thumb_id: isize,
    card_rect: RectF,
    close_rect: RectF,
}

thread_local! {
    static PENDING_PREVIEW_CLICK: std::cell::Cell<Option<(i32, i32)>> = const { std::cell::Cell::new(None) };
}

pub struct WindowPreviewPopup {
    hwnd: HWND,
    surface: GlassSurface,
    title_format: IDWriteTextFormat,
    close_format: IDWriteTextFormat,
    monitor: MonitorMetrics,
    cards: Vec<ThumbCard>,
    popup_rect_phys: RECT,
    alpha_spring: Spring,
    window_shown: bool,
    active_item_id: Option<u64>,
    pending_item_id: Option<u64>,
    pending_since: Option<Instant>,
    anchor_icon_rect: RectF,
    hovered_card: Option<usize>,
    last_alpha: f32,
}

impl WindowPreviewPopup {
    pub fn new(
        core: &GraphicsCore,
        hinstance: HINSTANCE,
        monitor: MonitorMetrics,
    ) -> Result<Self> {
        let class_name = w!("SilkDockPreviewClass");
        let wc = WNDCLASSW {
            lpfnWndProc: Some(preview_wnd_proc),
            hInstance: hinstance,
            lpszClassName: class_name,
            ..Default::default()
        };
        unsafe {
            let _ = RegisterClassW(&wc);
        }

        let init_w = (CARD_W * monitor.scale).ceil() as i32;
        let init_h = (CARD_H * monitor.scale).ceil() as i32;
        let hwnd = unsafe {
            CreateWindowExW(
                WS_EX_NOREDIRECTIONBITMAP | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE | WS_EX_TOPMOST,
                class_name,
                w!("SilkDock Preview"),
                WS_POPUP,
                0,
                0,
                init_w,
                init_h,
                None,
                None,
                Some(hinstance),
                None,
            )?
        };

        let surface = GlassSurface::new(core, hwnd, init_w as u32, init_h as u32, monitor.scale)?;

        let title_format = unsafe {
            core.dwrite_factory.CreateTextFormat(
                w!("Microsoft YaHei UI"),
                None,
                DWRITE_FONT_WEIGHT_SEMI_BOLD,
                DWRITE_FONT_STYLE_NORMAL,
                DWRITE_FONT_STRETCH_NORMAL,
                11.5,
                w!("zh-CN"),
            )?
        };
        unsafe {
            let _ = title_format.SetTextAlignment(DWRITE_TEXT_ALIGNMENT_LEADING);
            let _ = title_format.SetParagraphAlignment(DWRITE_PARAGRAPH_ALIGNMENT_CENTER);
            let _ = title_format.SetWordWrapping(DWRITE_WORD_WRAPPING_NO_WRAP);
        }

        let close_format = unsafe {
            core.dwrite_factory.CreateTextFormat(
                w!("Segoe UI"),
                None,
                DWRITE_FONT_WEIGHT_MEDIUM,
                DWRITE_FONT_STYLE_NORMAL,
                DWRITE_FONT_STRETCH_NORMAL,
                12.0,
                w!("en-US"),
            )?
        };
        unsafe {
            let _ = close_format.SetTextAlignment(DWRITE_TEXT_ALIGNMENT_CENTER);
            let _ = close_format.SetParagraphAlignment(DWRITE_PARAGRAPH_ALIGNMENT_CENTER);
        }

        Ok(Self {
            hwnd,
            surface,
            title_format,
            close_format,
            monitor,
            cards: Vec::new(),
            popup_rect_phys: RECT::default(),
            alpha_spring: Spring::new(0.0),
            window_shown: false,
            active_item_id: None,
            pending_item_id: None,
            pending_since: None,
            anchor_icon_rect: RectF::default(),
            hovered_card: None,
            last_alpha: -1.0,
        })
    }

    pub fn set_monitor(&mut self, monitor: MonitorMetrics) {
        self.monitor = monitor;
        self.hide_immediately();
    }

    pub fn ensure_monitor(&mut self, monitor: MonitorMetrics) {
        if self.monitor != monitor {
            self.set_monitor(monitor);
        }
    }

    pub fn is_cursor_inside(&self, cursor_phys: (i32, i32)) -> bool {
        if !self.window_shown || self.alpha_spring.value < 0.1 {
            return false;
        }
        let r = self.popup_rect_phys;
        cursor_phys.0 >= r.left - 8
            && cursor_phys.0 <= r.right + 8
            && cursor_phys.1 >= r.top - 8
            && cursor_phys.1 <= r.bottom + 20
    }

    pub fn hide_immediately(&mut self) {
        self.clear_thumbnails();
        self.active_item_id = None;
        self.pending_item_id = None;
        self.pending_since = None;
        self.alpha_spring.snap(0.0);
        if self.window_shown {
            unsafe {
                let _ = ShowWindow(self.hwnd, SW_HIDE);
            }
            self.window_shown = false;
        }
    }

    #[allow(clippy::too_many_arguments)]
    pub fn tick(
        &mut self,
        dt: f32,
        now: Instant,
        enabled: bool,
        hover_delay_ms: u32,
        hovered_dock_item: Option<(u64, &[usize], RectF)>,
        cursor_phys: (i32, i32),
        palette: &DockPalette,
    ) -> (bool /* animating */, Option<PreviewAction>) {
        if !enabled {
            self.hide_immediately();
            return (false, None);
        }

        let cursor_in_popup = self.is_cursor_inside(cursor_phys);
        if let Some((item_id, hwnds, anchor_screen_rect)) = hovered_dock_item {
            if !hwnds.is_empty() {
                if self.active_item_id != Some(item_id) {
                    if self.pending_item_id != Some(item_id) {
                        self.pending_item_id = Some(item_id);
                        self.pending_since = Some(now);
                    }
                    let delay = Duration::from_millis(hover_delay_ms as u64);
                    if self.pending_since.is_some_and(|t| now.duration_since(t) >= delay) {
                        self.open_for(item_id, hwnds, anchor_screen_rect);
                    }
                } else {
                    self.alpha_spring.set_target(1.0);
                }
            } else if !cursor_in_popup {
                self.pending_item_id = None;
                self.pending_since = None;
                self.alpha_spring.set_target(0.0);
            }
        } else if !cursor_in_popup {
            self.pending_item_id = None;
            self.pending_since = None;
            self.alpha_spring.set_target(0.0);
        }

        let prev_hover = self.hovered_card;
        if self.window_shown && cursor_in_popup {
            let lx = (cursor_phys.0 - self.popup_rect_phys.left) as f32 / self.monitor.scale;
            let ly = (cursor_phys.1 - self.popup_rect_phys.top) as f32 / self.monitor.scale;
            self.hovered_card = self.cards.iter().position(|c| c.card_rect.contains(lx, ly));
        } else {
            self.hovered_card = None;
        }

        let mut action = None;
        if let Some((sx, sy)) = PENDING_PREVIEW_CLICK.take()
            && self.window_shown
        {
            let lx = (sx - self.popup_rect_phys.left) as f32 / self.monitor.scale;
            let ly = (sy - self.popup_rect_phys.top) as f32 / self.monitor.scale;
            if let Some(idx) = self.cards.iter().position(|c| c.card_rect.contains(lx, ly)) {
                let card = &self.cards[idx];
                if card.close_rect.contains(lx, ly) {
                    unsafe {
                        let _ = PostMessageW(
                            Some(HWND(card.src_hwnd as *mut _)),
                            WM_CLOSE,
                            WPARAM(0),
                            LPARAM(0),
                        );
                    }
                    self.hide_immediately();
                    return (false, Some(PreviewAction::ClosedWindow));
                } else {
                    let target = card.src_hwnd;
                    let anchor = self.anchor_icon_rect;
                    self.hide_immediately();
                    action = Some(PreviewAction::ActivateWindow {
                        hwnd: target,
                        anchor_rect: anchor,
                    });
                }
            }
        }

        let animating = self.alpha_spring.step(dt, SpringParams::new(420.0, 34.0));
        let alpha = self.alpha_spring.value.clamp(0.0, 1.0);

        if alpha <= 0.01 && self.alpha_spring.target == 0.0 {
            if self.window_shown {
                self.clear_thumbnails();
                self.active_item_id = None;
                unsafe {
                    let _ = ShowWindow(self.hwnd, SW_HIDE);
                }
                self.window_shown = false;
            }
            return (false, action);
        }

        if self.window_shown
            && ((alpha - self.last_alpha).abs() > 0.005 || prev_hover != self.hovered_card)
        {
            self.last_alpha = alpha;
            self.render_and_update_thumbnails(alpha, palette);
        }

        (animating, action)
    }

    fn open_for(&mut self, item_id: u64, hwnds: &[usize], anchor_screen_rect: RectF) {
        self.clear_thumbnails();
        self.active_item_id = Some(item_id);
        self.anchor_icon_rect = anchor_screen_rect;
        self.pending_item_id = None;
        self.pending_since = None;

        let count = hwnds.len().min(MAX_CARDS);
        let logical_w = OUTER_PAD * 2.0 + CARD_W * count as f32 + CARD_GAP * (count.saturating_sub(1)) as f32;
        let logical_h = OUTER_PAD * 2.0 + CARD_H;
        let s = self.monitor.scale;
        let w_px = (logical_w * s).ceil() as i32;
        let h_px = (logical_h * s).ceil() as i32;

        let anchor_cx_phys = anchor_screen_rect.center_x() * s;
        let desired_x = (self.monitor.left as f32 + anchor_cx_phys - w_px as f32 * 0.5) as i32;
        let x = desired_x.clamp(
            self.monitor.left + (8.0 * s) as i32,
            (self.monitor.left + self.monitor.width - w_px - (8.0 * s) as i32).max(self.monitor.left),
        );
        let y = (self.monitor.top as f32 + anchor_screen_rect.y * s - h_px as f32 - 14.0 * s) as i32;
        let y = y.max(self.monitor.top + (36.0 * s) as i32);

        self.popup_rect_phys = RECT {
            left: x,
            top: y,
            right: x + w_px,
            bottom: y + h_px,
        };

        unsafe {
            let _ = SetWindowPos(
                self.hwnd,
                Some(HWND_TOPMOST),
                x,
                y,
                w_px,
                h_px,
                SWP_NOACTIVATE | SWP_SHOWWINDOW,
            );
        }
        let _ = self.surface.resize(w_px as u32, h_px as u32, s);
        self.window_shown = true;

        for (i, &raw_hwnd) in hwnds.iter().take(MAX_CARDS).enumerate() {
            let cx = OUTER_PAD + i as f32 * (CARD_W + CARD_GAP);
            let card_rect = RectF::new(cx, OUTER_PAD, CARD_W, CARD_H);
            let close_rect = RectF::new(card_rect.right() - 25.0, card_rect.y + 4.0, 20.0, 20.0);
            let src_hwnd = HWND(raw_hwnd as *mut _);
            let thumb_id = unsafe { DwmRegisterThumbnail(self.hwnd, src_hwnd) }.unwrap_or(0);
            self.cards.push(ThumbCard {
                src_hwnd: raw_hwnd,
                title: read_window_title(src_hwnd),
                thumb_id,
                card_rect,
                close_rect,
            });
        }

        self.alpha_spring.set_target(1.0);
        self.last_alpha = -1.0;
    }

    fn render_and_update_thumbnails(&mut self, alpha: f32, palette: &DockPalette) {
        let s = self.monitor.scale;
        let logical_w = (self.popup_rect_phys.right - self.popup_rect_phys.left) as f32 / s;
        let logical_h = (self.popup_rect_phys.bottom - self.popup_rect_phys.top) as f32 / s;

        let _ = self.surface.update_glass_rect(
            0.0,
            0.0,
            logical_w * s,
            logical_h * s,
            POPUP_RADIUS * s,
            palette.preview_bg,
            alpha,
        );

        self.surface.begin_draw();
        let ctx = self.surface.d2d();

        let outer_rr = D2D1_ROUNDED_RECT {
            rect: D2D_RECT_F {
                left: 0.5,
                top: 0.5,
                right: logical_w - 0.5,
                bottom: logical_h - 0.5,
            },
            radiusX: POPUP_RADIUS,
            radiusY: POPUP_RADIUS,
        };
        let mut border = palette.pill_border_outer;
        border[3] *= alpha;
        if let Ok(b) = make_brush(ctx, border) {
            unsafe {
                ctx.DrawRoundedRectangle(&outer_rr, &b, 1.0, None);
            }
        }
        let hi = palette.pill_border_inner_highlight;
        if let Ok(rim) = make_vertical_gradient(
            ctx,
            0.0,
            logical_h,
            [hi[0], hi[1], hi[2], hi[3] * alpha],
            [hi[0], hi[1], hi[2], hi[3] * 0.2 * alpha],
        ) {
            let inner_rr = D2D1_ROUNDED_RECT {
                rect: D2D_RECT_F {
                    left: 1.25,
                    top: 1.25,
                    right: logical_w - 1.25,
                    bottom: logical_h - 1.25,
                },
                radiusX: POPUP_RADIUS - 1.0,
                radiusY: POPUP_RADIUS - 1.0,
            };
            unsafe {
                ctx.DrawRoundedRectangle(&inner_rr, &rim, 1.0, None);
            }
        }

        let opacity_byte = (alpha * 255.0).clamp(0.0, 255.0) as u8;
        for (i, card) in self.cards.iter().enumerate() {
            let is_hovered = self.hovered_card == Some(i);
            let cr = card.card_rect;
            let card_rr = D2D1_ROUNDED_RECT {
                rect: D2D_RECT_F {
                    left: cr.x,
                    top: cr.y,
                    right: cr.right(),
                    bottom: cr.bottom(),
                },
                radiusX: 9.0,
                radiusY: 9.0,
            };
            let card_bg = if is_hovered {
                [1.0, 1.0, 1.0, 0.14 * alpha]
            } else {
                [0.0, 0.0, 0.0, 0.06 * alpha]
            };
            if let Ok(cb) = make_brush(ctx, card_bg) {
                unsafe {
                    ctx.FillRoundedRectangle(&card_rr, &cb);
                }
            }
            if is_hovered {
                let mut hb = palette.preview_hover_border;
                hb[3] *= alpha;
                if let Ok(hbr) = make_brush(ctx, hb) {
                    unsafe {
                        ctx.DrawRoundedRectangle(&card_rr, &hbr, 1.4, None);
                    }
                }
            }

            // Header title strictly above thumbnail rcDestination (so DWM thumbnail never covers it!).
            let mut tc = palette.menubar_text;
            tc[3] *= alpha;
            if let Ok(tb) = make_brush(ctx, tc) {
                let title_wide: Vec<u16> = card.title.encode_utf16().collect();
                let tr = D2D_RECT_F {
                    left: cr.x + 8.0,
                    top: cr.y,
                    right: card.close_rect.x - 4.0,
                    bottom: cr.y + HEADER_H,
                };
                unsafe {
                    ctx.DrawText(
                        &title_wide,
                        &self.title_format,
                        &tr,
                        &tb,
                        D2D1_DRAW_TEXT_OPTIONS_CLIP,
                        DWRITE_MEASURING_MODE_NATURAL,
                    );
                }
            }

            // Close circle button (×).
            let mut cbg = palette.preview_close_bg;
            cbg[3] *= alpha;
            if is_hovered {
                cbg = [0.92, 0.28, 0.28, 0.85 * alpha];
            }
            if let Ok(cbb) = make_brush(ctx, cbg) {
                let ellipse = D2D1_ELLIPSE {
                    point: Vector2 {
                        x: card.close_rect.center_x(),
                        y: card.close_rect.y + card.close_rect.h * 0.5,
                    },
                    radiusX: 9.0,
                    radiusY: 9.0,
                };
                unsafe {
                    ctx.FillEllipse(&ellipse, &cbb);
                }
            }
            let x_col = if is_hovered {
                [1.0, 1.0, 1.0, 0.98 * alpha]
            } else {
                tc
            };
            if let Ok(xb) = make_brush(ctx, x_col) {
                let xw: Vec<u16> = "×".encode_utf16().collect();
                let xr = D2D_RECT_F {
                    left: card.close_rect.x,
                    top: card.close_rect.y - 1.0,
                    right: card.close_rect.right(),
                    bottom: card.close_rect.bottom(),
                };
                unsafe {
                    ctx.DrawText(
                        &xw,
                        &self.close_format,
                        &xr,
                        &xb,
                        D2D1_DRAW_TEXT_OPTIONS_CLIP,
                        DWRITE_MEASURING_MODE_NATURAL,
                    );
                }
            }

            // Fit DWM live thumbnail strictly inside lower body region below header.
            if card.thumb_id != 0 {
                let body_l = cr.x + 6.0;
                let body_t = cr.y + HEADER_H + 2.0;
                let body_w = cr.w - 12.0;
                let body_h = cr.h - HEADER_H - 8.0;

                let (dst_l, dst_t, dst_r, dst_b) =
                    if let Ok(src_sz) = unsafe { DwmQueryThumbnailSourceSize(card.thumb_id) }
                        && src_sz.cx > 0
                        && src_sz.cy > 0
                    {
                        let aspect = src_sz.cx as f32 / src_sz.cy as f32;
                        let box_aspect = body_w / body_h;
                        let (fw, fh) = if aspect > box_aspect {
                            (body_w, body_w / aspect)
                        } else {
                            (body_h * aspect, body_h)
                        };
                        let ox = body_l + (body_w - fw) * 0.5;
                        let oy = body_t + (body_h - fh) * 0.5;
                        (ox, oy, ox + fw, oy + fh)
                    } else {
                        (body_l, body_t, body_l + body_w, body_t + body_h)
                    };

                let props = DWM_THUMBNAIL_PROPERTIES {
                    dwFlags: DWM_TNP_VISIBLE
                        | DWM_TNP_RECTDESTINATION
                        | DWM_TNP_OPACITY
                        | DWM_TNP_SOURCECLIENTAREAONLY,
                    rcDestination: RECT {
                        left: (dst_l * s).round() as i32,
                        top: (dst_t * s).round() as i32,
                        right: (dst_r * s).round() as i32,
                        bottom: (dst_b * s).round() as i32,
                    },
                    opacity: opacity_byte,
                    fVisible: BOOL(1),
                    fSourceClientAreaOnly: BOOL(0),
                    ..Default::default()
                };
                unsafe {
                    let _ = DwmUpdateThumbnailProperties(card.thumb_id, &props);
                }
            }
        }

        let _ = self.surface.end_draw_and_present();
    }

    fn clear_thumbnails(&mut self) {
        for card in self.cards.drain(..) {
            if card.thumb_id != 0 {
                unsafe {
                    let _ = DwmUnregisterThumbnail(card.thumb_id);
                }
            }
        }
    }
}

impl Drop for WindowPreviewPopup {
    fn drop(&mut self) {
        self.clear_thumbnails();
        if !self.hwnd.is_invalid() {
            unsafe {
                let _ = DestroyWindow(self.hwnd);
            }
        }
    }
}

fn read_window_title(hwnd: HWND) -> String {
    let len = unsafe { GetWindowTextLengthW(hwnd) };
    if len <= 0 {
        return "窗口".to_string();
    }
    let mut buf = vec![0u16; (len as usize) + 1];
    let n = unsafe { GetWindowTextW(hwnd, &mut buf) };
    if n <= 0 {
        return "窗口".to_string();
    }
    String::from_utf16_lossy(&buf[..n as usize])
}

unsafe extern "system" fn preview_wnd_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    if msg == WM_LBUTTONDOWN {
        let mut pt = POINT::default();
        if unsafe { GetCursorPos(&mut pt) }.is_ok() {
            PENDING_PREVIEW_CLICK.set(Some((pt.x, pt.y)));
        }
        return LRESULT(0);
    }
    unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) }
}
