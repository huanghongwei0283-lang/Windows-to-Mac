use std::collections::HashMap;
use std::time::Instant;

use dock_core::{DockPalette, RectF};
use windows::Win32::Foundation::{HINSTANCE, HWND, LPARAM, RECT, WPARAM};
use windows::Win32::Graphics::Direct2D::Common::{
    D2D1_ALPHA_MODE_PREMULTIPLIED, D2D1_PIXEL_FORMAT, D2D_RECT_F, D2D_SIZE_U,
};
use windows::Win32::Graphics::Direct2D::{
    D2D1_ANTIALIAS_MODE_PER_PRIMITIVE, D2D1_BITMAP_PROPERTIES1, D2D1_ELLIPSE,
    D2D1_INTERPOLATION_MODE_HIGH_QUALITY_CUBIC, D2D1_LAYER_OPTIONS1_NONE, D2D1_LAYER_PARAMETERS1,
    D2D1_ROUNDED_RECT, ID2D1Bitmap1, ID2D1DeviceContext, ID2D1Factory1,
};
use windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_B8G8R8A8_UNORM;
use windows::Win32::Graphics::Gdi::{
    BI_RGB, BITMAPINFO, BITMAPINFOHEADER, CreateCompatibleBitmap, CreateCompatibleDC,
    DIB_RGB_COLORS, DeleteDC, DeleteObject, GetDC, GetDIBits, ReleaseDC, SelectObject,
};
use windows::Win32::Storage::Xps::{PRINT_WINDOW_FLAGS, PrintWindow};
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, GetWindowPlacement, GetWindowRect,
    HWND_TOPMOST, PostMessageW, RegisterClassW, SW_HIDE, SW_MINIMIZE, SW_RESTORE, SW_SHOWNA,
    SWP_NOACTIVATE, SetForegroundWindow, SetWindowPos, ShowWindow, WINDOWPLACEMENT, WM_CLOSE,
    WNDCLASSW, WS_EX_LAYERED, WS_EX_NOACTIVATE, WS_EX_NOREDIRECTIONBITMAP, WS_EX_TOOLWINDOW,
    WS_EX_TOPMOST, WS_EX_TRANSPARENT, WS_POPUP,
};
use windows::core::{Result, w};
use windows_numerics::{Matrix3x2, Vector2};

use crate::compositor::{make_brush, make_vertical_gradient};
use crate::graphics::{GraphicsCore, OverlaySurface};
use crate::win_util::MonitorMetrics;

const GENIE_SLICES: usize = 48;
const MAX_SNAPSHOTS: usize = 8;
const CROSSFADE_SECS: f32 = 0.065;

#[derive(Clone, Copy, PartialEq, Eq)]
enum GenieDirection {
    Minimize,
    Restore,
    CloseFade,
    IconLaunchBurst,
}

struct SnapshotEntry {
    bitmap: Option<ID2D1Bitmap1>,
    width: u32,
    height: u32,
    last_used: u64,
}

struct ActiveGenie {
    hwnd: usize,
    direction: GenieDirection,
    win_rect: RectF,
    icon_rect: RectF,
    bitmap: Option<ID2D1Bitmap1>,
    bmp_w: u32,
    bmp_h: u32,
    is_folder: bool,
    is_full_bleed: bool,
    started_at: Instant,
    duration_s: f32,
    restored_shown_at: Option<Instant>,
}

pub struct GenieAnimator {
    hwnd: HWND,
    surface: OverlaySurface,
    d2d_factory: ID2D1Factory1,
    monitor: MonitorMetrics,
    snapshots: HashMap<usize, SnapshotEntry>,
    tick: u64,
    active: Option<ActiveGenie>,
    visible: bool,
}

impl GenieAnimator {
    pub fn new(
        core: &GraphicsCore,
        hinstance: HINSTANCE,
        monitor: MonitorMetrics,
    ) -> Result<Self> {
        let class_name = w!("SilkDockGenieClass");
        let wc = WNDCLASSW {
            lpfnWndProc: Some(genie_wnd_proc),
            hInstance: hinstance,
            lpszClassName: class_name,
            ..Default::default()
        };
        unsafe {
            let _ = RegisterClassW(&wc);
        }

        let hwnd = unsafe {
            CreateWindowExW(
                WS_EX_NOREDIRECTIONBITMAP
                    | WS_EX_LAYERED
                    | WS_EX_TOOLWINDOW
                    | WS_EX_NOACTIVATE
                    | WS_EX_TOPMOST
                    | WS_EX_TRANSPARENT,
                class_name,
                w!("SilkDock Genie Overlay"),
                WS_POPUP,
                monitor.left,
                monitor.top,
                monitor.width,
                monitor.height,
                None,
                None,
                Some(hinstance),
                None,
            )?
        };

        let surface = OverlaySurface::new(
            core,
            hwnd,
            monitor.width as u32,
            monitor.height as u32,
            monitor.scale,
        )?;

        Ok(Self {
            hwnd,
            surface,
            d2d_factory: core.d2d_factory.clone(),
            monitor,
            snapshots: HashMap::new(),
            tick: 0,
            active: None,
            visible: false,
        })
    }

    pub fn resize(&mut self, monitor: MonitorMetrics) {
        self.monitor = monitor;
        self.active = None;
        self.snapshots.clear();
        unsafe {
            let _ = SetWindowPos(
                self.hwnd,
                Some(HWND_TOPMOST),
                monitor.left,
                monitor.top,
                monitor.width,
                monitor.height,
                SWP_NOACTIVATE,
            );
            let _ = ShowWindow(self.hwnd, SW_HIDE);
        }
        self.visible = false;
        let _ = self.surface.resize(
            monitor.width as u32,
            monitor.height as u32,
            monitor.scale,
        );
    }

    pub fn ensure_monitor(&mut self, monitor: MonitorMetrics) {
        if self.monitor != monitor {
            self.monitor = monitor;
            unsafe {
                let _ = SetWindowPos(
                    self.hwnd,
                    Some(HWND_TOPMOST),
                    monitor.left,
                    monitor.top,
                    monitor.width,
                    monitor.height,
                    SWP_NOACTIVATE,
                );
            }
            let _ = self.surface.resize(
                monitor.width as u32,
                monitor.height as u32,
                monitor.scale,
            );
        }
    }

    pub fn is_animating(&self) -> bool {
        self.active.is_some()
    }

    pub fn start_minimize(
        &mut self,
        monitor: MonitorMetrics,
        target_hwnd: usize,
        icon_screen_rect: RectF,
        duration_ms: u32,
        palette: &DockPalette,
    ) {
        let hwnd = HWND(target_hwnd as *mut _);
        let mut rect = RECT::default();
        if unsafe { GetWindowRect(hwnd, &mut rect) }.is_err() {
            unsafe {
                let _ = ShowWindow(hwnd, SW_MINIMIZE);
            }
            return;
        }
        self.ensure_monitor(monitor);
        let s = self.monitor.scale;
        let win_rect = RectF::new(
            (rect.left - self.monitor.left) as f32 / s,
            (rect.top - self.monitor.top) as f32 / s,
            (rect.right - rect.left).max(60) as f32 / s,
            (rect.bottom - rect.top).max(60) as f32 / s,
        );

        // Capture snapshot FIRST before starting the timer so Frame 0 never jumps ahead.
        let (bitmap, bmp_w, bmp_h) = match capture_window_snapshot(self.surface.d2d(), hwnd, rect) {
            Some((b, w, h)) => {
                self.store_snapshot(target_hwnd, Some(b.clone()), w, h);
                (Some(b), w, h)
            }
            None => (None, 1, 1),
        };

        let anim = ActiveGenie {
            hwnd: target_hwnd,
            direction: GenieDirection::Minimize,
            win_rect,
            icon_rect: icon_screen_rect,
            bitmap,
            bmp_w,
            bmp_h,
            is_folder: false,
            is_full_bleed: true,
            started_at: Instant::now(),
            duration_s: (duration_ms as f32 / 1000.0).clamp(0.16, 0.55),
            restored_shown_at: None,
        };

        // Pre-present Frame 0 BEFORE hiding the real window so there is zero blank flash.
        self.surface.begin_draw();
        draw_genie_warp(self.surface.d2d(), &anim, 0.0, 1.0, palette);
        let _ = self.surface.end_draw_and_present();

        unsafe {
            let _ = ShowWindow(self.hwnd, SW_SHOWNA);
            let _ = SetWindowPos(
                self.hwnd,
                Some(HWND_TOPMOST),
                self.monitor.left,
                self.monitor.top,
                self.monitor.width,
                self.monitor.height,
                SWP_NOACTIVATE,
            );
            let _ = ShowWindow(hwnd, SW_MINIMIZE);
        }
        self.visible = true;
        self.active = Some(anim);
    }

    pub fn start_restore(
        &mut self,
        monitor: MonitorMetrics,
        target_hwnd: usize,
        icon_screen_rect: RectF,
        duration_ms: u32,
        palette: &DockPalette,
    ) {
        self.ensure_monitor(monitor);
        let hwnd = HWND(target_hwnd as *mut _);
        let mut wp = WINDOWPLACEMENT {
            length: size_of::<WINDOWPLACEMENT>() as u32,
            ..Default::default()
        };
        let win_rect = if unsafe { GetWindowPlacement(hwnd, &mut wp) }.is_ok() {
            let r = wp.rcNormalPosition;
            let s = self.monitor.scale;
            RectF::new(
                (r.left - self.monitor.left) as f32 / s,
                (r.top - self.monitor.top) as f32 / s,
                (r.right - r.left).max(80) as f32 / s,
                (r.bottom - r.top).max(60) as f32 / s,
            )
        } else {
            let lw = self.monitor.width as f32 / self.monitor.scale;
            let lh = self.monitor.height as f32 / self.monitor.scale;
            RectF::new(lw * 0.2, lh * 0.15, lw * 0.6, lh * 0.65)
        };

        let (bitmap, bmp_w, bmp_h) = self
            .snapshots
            .get(&target_hwnd)
            .map(|e| (e.bitmap.clone(), e.width, e.height))
            .unwrap_or((None, 1, 1));

        let anim = ActiveGenie {
            hwnd: target_hwnd,
            direction: GenieDirection::Restore,
            win_rect,
            icon_rect: icon_screen_rect,
            bitmap,
            bmp_w,
            bmp_h,
            is_folder: false,
            is_full_bleed: true,
            started_at: Instant::now(),
            duration_s: (duration_ms as f32 / 1000.0).clamp(0.16, 0.55),
            restored_shown_at: None,
        };

        self.surface.begin_draw();
        draw_genie_warp(self.surface.d2d(), &anim, 1.0, 1.0, palette);
        let _ = self.surface.end_draw_and_present();

        unsafe {
            let _ = ShowWindow(self.hwnd, SW_SHOWNA);
            let _ = SetWindowPos(
                self.hwnd,
                Some(HWND_TOPMOST),
                self.monitor.left,
                self.monitor.top,
                self.monitor.width,
                self.monitor.height,
                SWP_NOACTIVATE,
            );
        }
        self.visible = true;
        self.active = Some(anim);
    }

    /// Silky 190ms macOS scale-down fade when closing a window from Preview `×` or Dock menu.
    pub fn start_close(
        &mut self,
        monitor: MonitorMetrics,
        target_hwnd: usize,
        palette: &DockPalette,
    ) {
        let hwnd = HWND(target_hwnd as *mut _);
        let mut rect = RECT::default();
        if unsafe { GetWindowRect(hwnd, &mut rect) }.is_err() {
            unsafe {
                let _ = PostMessageW(Some(hwnd), WM_CLOSE, WPARAM(0), LPARAM(0));
            }
            return;
        }
        self.ensure_monitor(monitor);
        let s = self.monitor.scale;
        let win_rect = RectF::new(
            (rect.left - self.monitor.left) as f32 / s,
            (rect.top - self.monitor.top) as f32 / s,
            (rect.right - rect.left).max(60) as f32 / s,
            (rect.bottom - rect.top).max(60) as f32 / s,
        );
        let (bitmap, bmp_w, bmp_h) = match capture_window_snapshot(self.surface.d2d(), hwnd, rect) {
            Some((b, w, h)) => (Some(b), w, h),
            None => (None, 1, 1),
        };

        let anim = ActiveGenie {
            hwnd: target_hwnd,
            direction: GenieDirection::CloseFade,
            win_rect,
            icon_rect: win_rect,
            bitmap,
            bmp_w,
            bmp_h,
            is_folder: false,
            is_full_bleed: true,
            started_at: Instant::now(),
            duration_s: 0.19,
            restored_shown_at: None,
        };

        self.surface.begin_draw();
        draw_close_fade(self.surface.d2d(), &anim, 0.0, palette);
        let _ = self.surface.end_draw_and_present();

        unsafe {
            let _ = ShowWindow(self.hwnd, SW_SHOWNA);
            let _ = SetWindowPos(
                self.hwnd,
                Some(HWND_TOPMOST),
                self.monitor.left,
                self.monitor.top,
                self.monitor.width,
                self.monitor.height,
                SWP_NOACTIVATE,
            );
            let _ = PostMessageW(Some(hwnd), WM_CLOSE, WPARAM(0), LPARAM(0));
        }
        self.snapshots.remove(&target_hwnd);
        self.visible = true;
        self.active = Some(anim);
    }

    /// Iconic 260ms macOS Finder desktop-icon open burst zooming out from the clicked icon.
    pub fn start_icon_launch_burst(
        &mut self,
        monitor: MonitorMetrics,
        icon_screen_rect: RectF,
        is_folder: bool,
        bitmap: Option<ID2D1Bitmap1>,
        is_full_bleed: bool,
    ) {
        self.ensure_monitor(monitor);
        let anim = ActiveGenie {
            hwnd: 0,
            direction: GenieDirection::IconLaunchBurst,
            win_rect: icon_screen_rect,
            icon_rect: icon_screen_rect,
            bitmap,
            bmp_w: 1,
            bmp_h: 1,
            is_folder,
            is_full_bleed,
            started_at: Instant::now(),
            duration_s: 0.26,
            restored_shown_at: None,
        };

        self.surface.begin_draw();
        draw_icon_launch_burst(self.surface.d2d(), &self.d2d_factory, &anim, 0.0);
        let _ = self.surface.end_draw_and_present();

        unsafe {
            let _ = ShowWindow(self.hwnd, SW_SHOWNA);
            let _ = SetWindowPos(
                self.hwnd,
                Some(HWND_TOPMOST),
                self.monitor.left,
                self.monitor.top,
                self.monitor.width,
                self.monitor.height,
                SWP_NOACTIVATE,
            );
        }
        self.visible = true;
        self.active = Some(anim);
    }

    pub fn tick(&mut self, now: Instant, palette: &DockPalette) -> bool {
        let Some(ref mut anim) = self.active else {
            return false;
        };

        if let Some(shown_at) = anim.restored_shown_at {
            // Smooth 65ms crossfade after revealing the live restored window.
            let fade_t = (now.duration_since(shown_at).as_secs_f32() / CROSSFADE_SECS).clamp(0.0, 1.0);
            self.surface.begin_draw();
            draw_genie_warp(self.surface.d2d(), anim, 0.0, 1.0 - fade_t, palette);
            let _ = self.surface.end_draw_and_present();

            if fade_t >= 1.0 {
                let finished = self.active.take().unwrap();
                self.snapshots.remove(&finished.hwnd);
                if self.visible {
                    unsafe {
                        let _ = ShowWindow(self.hwnd, SW_HIDE);
                    }
                    self.visible = false;
                }
                return false;
            }
            return true;
        }

        let raw_t =
            (now.duration_since(anim.started_at).as_secs_f32() / anim.duration_s).clamp(0.0, 1.0);

        self.surface.begin_draw();
        let ctx = self.surface.d2d();
        match anim.direction {
            GenieDirection::Minimize => {
                draw_genie_warp(ctx, anim, ease_in_out_quart(raw_t), 1.0, palette);
            }
            GenieDirection::Restore => {
                draw_genie_warp(ctx, anim, 1.0 - ease_out_quint(raw_t), 1.0, palette);
            }
            GenieDirection::CloseFade => {
                draw_close_fade(ctx, anim, ease_out_cubic(raw_t), palette);
            }
            GenieDirection::IconLaunchBurst => {
                draw_icon_launch_burst(ctx, &self.d2d_factory, anim, ease_out_quint(raw_t));
            }
        }
        let _ = self.surface.end_draw_and_present();

        if raw_t >= 1.0 {
            if anim.direction == GenieDirection::Restore {
                let target = HWND(anim.hwnd as *mut _);
                unsafe {
                    let _ = ShowWindow(target, SW_RESTORE);
                    let _ = SetForegroundWindow(target);
                }
                anim.restored_shown_at = Some(now);
                return true;
            }
            self.active = None;
            if self.visible {
                unsafe {
                    let _ = ShowWindow(self.hwnd, SW_HIDE);
                }
                self.visible = false;
            }
            return false;
        }
        true
    }

    fn store_snapshot(
        &mut self,
        hwnd: usize,
        bitmap: Option<ID2D1Bitmap1>,
        width: u32,
        height: u32,
    ) {
        self.tick = self.tick.wrapping_add(1);
        if self.snapshots.len() >= MAX_SNAPSHOTS
            && let Some(oldest) = self
                .snapshots
                .iter()
                .min_by_key(|(_, e)| e.last_used)
                .map(|(k, _)| *k)
        {
            self.snapshots.remove(&oldest);
        }
        self.snapshots.insert(
            hwnd,
            SnapshotEntry {
                bitmap,
                width,
                height,
                last_used: self.tick,
            },
        );
    }
}

impl Drop for GenieAnimator {
    fn drop(&mut self) {
        if !self.hwnd.is_invalid() {
            unsafe {
                let _ = DestroyWindow(self.hwnd);
            }
        }
    }
}

fn draw_close_fade(
    ctx: &ID2D1DeviceContext,
    anim: &ActiveGenie,
    eased_t: f32,
    palette: &DockPalette,
) {
    let t = eased_t.clamp(0.0, 1.0);
    let scale = lerp(1.0, 0.90, t);
    let opacity = (1.0 - t).clamp(0.0, 1.0);
    let wr = anim.win_rect;
    let cx = wr.center_x();
    let cy = wr.y + wr.h * 0.5;
    let w = wr.w * scale;
    let h = wr.h * scale;
    let dst = D2D_RECT_F {
        left: cx - w * 0.5,
        top: cy - h * 0.5,
        right: cx + w * 0.5,
        bottom: cy + h * 0.5,
    };

    if let Some(ref bmp) = anim.bitmap {
        unsafe {
            ctx.DrawBitmap(
                bmp,
                Some(&dst),
                opacity,
                D2D1_INTERPOLATION_MODE_HIGH_QUALITY_CUBIC,
                None,
                None,
            );
        }
    } else {
        let mut col = palette.preview_bg;
        col[3] = (0.55 * opacity).clamp(0.0, 0.8);
        if let Ok(br) = make_brush(ctx, col) {
            let rr = D2D1_ROUNDED_RECT {
                rect: dst,
                radiusX: 10.0,
                radiusY: 10.0,
            };
            unsafe {
                ctx.FillRoundedRectangle(&rr, &br);
            }
        }
    }
}

fn draw_icon_launch_burst(
    ctx: &ID2D1DeviceContext,
    factory: &ID2D1Factory1,
    anim: &ActiveGenie,
    eased_t: f32,
) {
    let t = eased_t.clamp(0.0, 1.0);
    let base = anim.icon_rect;
    let scale = lerp(1.0, 2.15, t);
    let alpha = (0.88 * (1.0 - t).powf(1.15)).clamp(0.0, 0.92);
    let cx = base.center_x();
    let cy = base.y + base.h * 0.5;
    let size = base.w.max(base.h) * scale;
    let ir = RectF::new(cx - size * 0.5, cy - size * 0.5, size, size);

    // Subtle expanding frosted glass halo ring.
    let ring_r = base.w.max(base.h) * lerp(0.55, 1.38, t);
    if let Ok(ring_brush) = make_brush(ctx, [1.0, 1.0, 1.0, (0.42 * (1.0 - t)).clamp(0.0, 0.5)]) {
        let el = D2D1_ELLIPSE {
            point: Vector2 { x: cx, y: cy },
            radiusX: ring_r,
            radiusY: ring_r,
        };
        unsafe {
            ctx.DrawEllipse(&el, &ring_brush, lerp(2.2, 0.8, t), None);
        }
    }

    if anim.is_folder {
        draw_apple_folder_vector(ctx, ir, alpha);
    } else if let Some(ref bmp) = anim.bitmap {
        let rect = D2D_RECT_F {
            left: ir.x,
            top: ir.y,
            right: ir.right(),
            bottom: ir.bottom(),
        };
        let radius = size * 0.224;
        let rr = D2D1_ROUNDED_RECT {
            rect,
            radiusX: radius,
            radiusY: radius,
        };
        let geom = unsafe { factory.CreateRoundedRectangleGeometry(&rr) }.ok();
        let pushed = if let Some(ref g) = geom {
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
        };
        let dest = if anim.is_full_bleed {
            rect
        } else {
            if let Ok(plate) = make_vertical_gradient(
                ctx,
                rect.top,
                rect.bottom,
                [1.0, 1.0, 1.0, 0.92 * alpha],
                [0.94, 0.96, 0.98, 0.92 * alpha],
            ) {
                unsafe {
                    ctx.FillRoundedRectangle(&rr, &plate);
                }
            }
            let inset = size * 0.11;
            D2D_RECT_F {
                left: rect.left + inset,
                top: rect.top + inset,
                right: rect.right - inset,
                bottom: rect.bottom - inset,
            }
        };
        unsafe {
            ctx.DrawBitmap(
                bmp,
                Some(&dest),
                alpha,
                D2D1_INTERPOLATION_MODE_HIGH_QUALITY_CUBIC,
                None,
                None,
            );
        }
        if pushed {
            unsafe {
                ctx.PopLayer();
            }
        }
    } else {
        let rr = D2D1_ROUNDED_RECT {
            rect: D2D_RECT_F {
                left: ir.x,
                top: ir.y,
                right: ir.right(),
                bottom: ir.bottom(),
            },
            radiusX: size * 0.224,
            radiusY: size * 0.224,
        };
        if let Ok(card) = make_vertical_gradient(
            ctx,
            ir.y,
            ir.bottom(),
            [1.0, 1.0, 1.0, 0.92 * alpha],
            [0.90, 0.93, 0.97, 0.92 * alpha],
        ) {
            unsafe {
                ctx.FillRoundedRectangle(&rr, &card);
            }
        }
    }
}

/// Shared iconic macOS Sonoma/Sequoia Sky-Blue Aqua Folder renderer.
pub fn draw_apple_folder_vector(ctx: &ID2D1DeviceContext, ir: RectF, alpha: f32) {
    let x = ir.x;
    let y = ir.y + ir.h * 0.12;
    let w = ir.w;
    let h = ir.h * 0.78;
    let r = (w * 0.11).max(4.0);

    // Back tab
    let tab_w = w * 0.42;
    let tab_h = h * 0.24;
    let tab_rr = D2D1_ROUNDED_RECT {
        rect: D2D_RECT_F {
            left: x,
            top: y,
            right: x + tab_w,
            bottom: y + tab_h + r,
        },
        radiusX: (r * 0.85).max(3.0),
        radiusY: (r * 0.85).max(3.0),
    };
    if let Ok(back_grad) = make_vertical_gradient(
        ctx,
        y,
        y + h * 0.45,
        [0.20, 0.64, 0.96, alpha],
        [0.09, 0.49, 0.88, alpha],
    ) {
        unsafe {
            ctx.FillRoundedRectangle(&tab_rr, &back_grad);
        }
    }

    // Back body shoulder
    let back_body = D2D1_ROUNDED_RECT {
        rect: D2D_RECT_F {
            left: x,
            top: y + h * 0.10,
            right: x + w,
            bottom: y + h,
        },
        radiusX: r,
        radiusY: r,
    };
    if let Ok(back_grad) = make_vertical_gradient(
        ctx,
        y + h * 0.10,
        y + h,
        [0.22, 0.66, 0.97, alpha],
        [0.09, 0.47, 0.86, alpha],
    ) {
        unsafe {
            ctx.FillRoundedRectangle(&back_body, &back_grad);
        }
    }

    // Subtle paper sheet peeking inside the folder lip
    let sheet_rr = D2D1_ROUNDED_RECT {
        rect: D2D_RECT_F {
            left: x + w * 0.06,
            top: y + h * 0.16,
            right: x + w * 0.94,
            bottom: y + h * 0.34,
        },
        radiusX: 2.5,
        radiusY: 2.5,
    };
    if let Ok(sheet) = make_brush(ctx, [0.95, 0.98, 1.0, 0.82 * alpha]) {
        unsafe {
            ctx.FillRoundedRectangle(&sheet_rr, &sheet);
        }
    }

    // Front luminous Aqua flap
    let front_top = y + h * 0.21;
    let front_rr = D2D1_ROUNDED_RECT {
        rect: D2D_RECT_F {
            left: x,
            top: front_top,
            right: x + w,
            bottom: y + h,
        },
        radiusX: r,
        radiusY: r,
    };
    if let Ok(front_grad) = make_vertical_gradient(
        ctx,
        front_top,
        y + h,
        [0.42, 0.80, 1.0, alpha],
        [0.14, 0.57, 0.97, alpha],
    ) {
        unsafe {
            ctx.FillRoundedRectangle(&front_rr, &front_grad);
        }
    }

    // Crisp 1px top specular bevel lip
    if let Ok(lip) = make_brush(ctx, [1.0, 1.0, 1.0, 0.65 * alpha]) {
        unsafe {
            ctx.DrawLine(
                Vector2 {
                    x: x + r * 0.7,
                    y: front_top + 0.7,
                },
                Vector2 {
                    x: x + w - r * 0.7,
                    y: front_top + 0.7,
                },
                &lip,
                1.0,
                None,
            );
        }
    }

    // Subtle bottom ridge outline
    if let Ok(outline) = make_brush(ctx, [0.04, 0.28, 0.62, 0.20 * alpha]) {
        unsafe {
            ctx.DrawRoundedRectangle(&front_rr, &outline, 0.7, None);
        }
    }
}

fn draw_genie_warp(
    ctx: &ID2D1DeviceContext,
    anim: &ActiveGenie,
    progress: f32,
    alpha_mul: f32,
    palette: &DockPalette,
) {
    let p = progress.clamp(0.0, 1.0);
    let wr = anim.win_rect;
    let ir = anim.icon_rect;
    let tail_fade = if p > 0.90 {
        ((1.0 - p) / 0.10).clamp(0.0, 1.0)
    } else {
        1.0
    };
    let opacity = (tail_fade * alpha_mul).clamp(0.0, 1.0);

    let top_y = lerp(wr.y, ir.y + ir.h * 0.25, p * p);
    let bottom_y = lerp(wr.bottom(), ir.bottom(), (p * 1.18).min(1.0).powf(0.8));
    let total_h = (bottom_y - top_y).max(2.0);

    for i in 0..GENIE_SLICES {
        let v0 = i as f32 / GENIE_SLICES as f32;
        let v1 = (i + 1) as f32 / GENIE_SLICES as f32;
        let v_mid = (v0 + v1) * 0.5;

        let local_pinch = (p * (0.65 + 0.95 * v_mid)).clamp(0.0, 1.0);
        let curve = local_pinch * local_pinch * (3.0 - 2.0 * local_pinch);

        let dst_left = lerp(wr.x, ir.x, curve);
        let dst_right = lerp(wr.right(), ir.right(), curve);
        let dst_top = top_y + v0 * total_h;
        let dst_bottom = top_y + v1 * total_h + 0.7;

        let dst = D2D_RECT_F {
            left: dst_left,
            top: dst_top,
            right: dst_right,
            bottom: dst_bottom,
        };

        if let Some(ref bmp) = anim.bitmap {
            let src = D2D_RECT_F {
                left: 0.0,
                top: v0 * anim.bmp_h as f32,
                right: anim.bmp_w as f32,
                bottom: v1 * anim.bmp_h as f32,
            };
            unsafe {
                ctx.DrawBitmap(
                    bmp,
                    Some(&dst),
                    opacity,
                    D2D1_INTERPOLATION_MODE_HIGH_QUALITY_CUBIC,
                    Some(&src),
                    None,
                );
            }
        } else {
            let mut col = palette.preview_bg;
            col[3] = (0.72 * opacity).clamp(0.0, 0.9);
            if let Ok(br) = make_brush(ctx, col) {
                let rr = D2D1_ROUNDED_RECT {
                    rect: dst,
                    radiusX: 4.0,
                    radiusY: 4.0,
                };
                unsafe {
                    ctx.FillRoundedRectangle(&rr, &br);
                }
            }
        }
    }
}

fn capture_window_snapshot(
    ctx: &ID2D1DeviceContext,
    hwnd: HWND,
    rect: RECT,
) -> Option<(ID2D1Bitmap1, u32, u32)> {
    let w = (rect.right - rect.left).clamp(1, 3840);
    let h = (rect.bottom - rect.top).clamp(1, 2160);
    if w < 16 || h < 16 {
        return None;
    }

    unsafe {
        let screen_dc = GetDC(None);
        if screen_dc.is_invalid() {
            return None;
        }
        let mem_dc = CreateCompatibleDC(Some(screen_dc));
        let bmp = CreateCompatibleBitmap(screen_dc, w, h);
        let old = SelectObject(mem_dc, bmp.into());

        let ok = PrintWindow(hwnd, mem_dc, PRINT_WINDOW_FLAGS(2)).as_bool();
        if !ok {
            SelectObject(mem_dc, old);
            let _ = DeleteObject(bmp.into());
            let _ = DeleteDC(mem_dc);
            let _ = ReleaseDC(None, screen_dc);
            return None;
        }

        let mut bmi = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: w,
                biHeight: -h,
                biPlanes: 1,
                biBitCount: 32,
                biCompression: BI_RGB.0,
                ..Default::default()
            },
            ..Default::default()
        };

        let mut pixels = vec![0u8; (w as usize) * (h as usize) * 4];
        let lines = GetDIBits(
            mem_dc,
            bmp,
            0,
            h as u32,
            Some(pixels.as_mut_ptr().cast()),
            &mut bmi,
            DIB_RGB_COLORS,
        );

        SelectObject(mem_dc, old);
        let _ = DeleteObject(bmp.into());
        let _ = DeleteDC(mem_dc);
        let _ = ReleaseDC(None, screen_dc);

        if lines == 0 {
            return None;
        }

        let first_px = [pixels[0], pixels[1], pixels[2]];
        let step = ((w * h) / 64).max(1) as usize;
        let has_variance = (0..(w as usize * h as usize)).step_by(step).any(|i| {
            let off = i * 4;
            pixels[off].abs_diff(first_px[0]) > 10
                || pixels[off + 1].abs_diff(first_px[1]) > 10
                || pixels[off + 2].abs_diff(first_px[2]) > 10
        });
        if !has_variance {
            return None;
        }

        // Skip CPU downscale for <= 1440px (Direct2D scales cleanly on GPU); fast 2x decimate above.
        let (dw, dh, final_bgra) = if w > 1440 {
            let nw = (w / 2).max(1) as u32;
            let nh = (h / 2).max(1) as u32;
            let mut dst = vec![0u8; (nw * nh * 4) as usize];
            let src_stride = (w * 4) as usize;
            for y in 0..nh as usize {
                let srow = y * 2 * src_stride;
                let drow = y * nw as usize * 4;
                for x in 0..nw as usize {
                    let s_off = srow + x * 8;
                    let d_off = drow + x * 4;
                    dst[d_off] = pixels[s_off];
                    dst[d_off + 1] = pixels[s_off + 1];
                    dst[d_off + 2] = pixels[s_off + 2];
                    dst[d_off + 3] = 255;
                }
            }
            (nw, nh, dst)
        } else {
            for px in pixels.as_chunks_mut::<4>().0 {
                px[3] = 255;
            }
            (w as u32, h as u32, pixels)
        };

        let props = D2D1_BITMAP_PROPERTIES1 {
            pixelFormat: D2D1_PIXEL_FORMAT {
                format: DXGI_FORMAT_B8G8R8A8_UNORM,
                alphaMode: D2D1_ALPHA_MODE_PREMULTIPLIED,
            },
            dpiX: 96.0,
            dpiY: 96.0,
            ..Default::default()
        };
        let d2d_bmp = ctx
            .CreateBitmap(
                D2D_SIZE_U {
                    width: dw,
                    height: dh,
                },
                Some(final_bgra.as_ptr().cast()),
                dw * 4,
                &props,
            )
            .ok()?;

        Some((d2d_bmp, dw, dh))
    }
}

fn lerp(a: f32, b: f32, t: f32) -> f32 {
    a + (b - a) * t
}

fn ease_in_out_quart(t: f32) -> f32 {
    if t < 0.5 {
        8.0 * t * t * t * t
    } else {
        1.0 - (-2.0 * t + 2.0).powi(4) * 0.5
    }
}

fn ease_out_quint(t: f32) -> f32 {
    1.0 - (1.0 - t).powi(5)
}

fn ease_out_cubic(t: f32) -> f32 {
    1.0 - (1.0 - t).powi(3)
}

unsafe extern "system" fn genie_wnd_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> windows::Win32::Foundation::LRESULT {
    unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) }
}
