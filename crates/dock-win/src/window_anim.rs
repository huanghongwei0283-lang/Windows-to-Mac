use std::collections::HashMap;
use std::time::Instant;

use dock_core::{DockPalette, RectF};
use windows::Win32::Foundation::{HINSTANCE, HWND, RECT};
use windows::Win32::Graphics::Direct2D::Common::{
    D2D1_ALPHA_MODE_PREMULTIPLIED, D2D1_PIXEL_FORMAT, D2D_RECT_F, D2D_SIZE_U,
};
use windows::Win32::Graphics::Direct2D::{
    D2D1_BITMAP_PROPERTIES1, D2D1_INTERPOLATION_MODE_LINEAR, D2D1_ROUNDED_RECT, ID2D1Bitmap1,
    ID2D1DeviceContext,
};
use windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_B8G8R8A8_UNORM;
use windows::Win32::Graphics::Gdi::{
    BI_RGB, BITMAPINFO, BITMAPINFOHEADER, CreateCompatibleBitmap, CreateCompatibleDC,
    DIB_RGB_COLORS, DeleteDC, DeleteObject, GetDC, GetDIBits, ReleaseDC, SelectObject,
};
use windows::Win32::Storage::Xps::{PRINT_WINDOW_FLAGS, PrintWindow};
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, GetWindowPlacement, GetWindowRect,
    HWND_TOPMOST, RegisterClassW, SW_HIDE, SW_MINIMIZE, SW_RESTORE, SW_SHOWNA, SWP_NOACTIVATE,
    SetForegroundWindow, SetWindowPos, ShowWindow, WINDOWPLACEMENT, WNDCLASSW, WS_EX_LAYERED,
    WS_EX_NOACTIVATE, WS_EX_NOREDIRECTIONBITMAP, WS_EX_TOOLWINDOW, WS_EX_TOPMOST,
    WS_EX_TRANSPARENT, WS_POPUP,
};
use windows::core::{Result, w};

use crate::compositor::make_brush;
use crate::graphics::{GraphicsCore, OverlaySurface};
use crate::win_util::MonitorMetrics;

const GENIE_SLICES: usize = 24;
const MAX_SNAPSHOTS: usize = 6;
const MAX_SNAP_WIDTH: i32 = 720;

#[derive(Clone, Copy, PartialEq, Eq)]
enum GenieDirection {
    Minimize,
    Restore,
    OpenZoom,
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
    started_at: Instant,
    duration_s: f32,
}

pub struct GenieAnimator {
    hwnd: HWND,
    surface: OverlaySurface,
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
        now: Instant,
    ) {
        let hwnd = HWND(target_hwnd as *mut _);
        let mut rect = RECT::default();
        if unsafe { GetWindowRect(hwnd, &mut rect) }.is_err() {
            unsafe {
                let _ = ShowWindow(hwnd, SW_MINIMIZE);
            }
            return;
        }
        self.start_minimize_from_rect(
            monitor,
            target_hwnd,
            rect,
            icon_screen_rect,
            false,
            duration_ms,
            now,
        );
    }

    #[allow(clippy::too_many_arguments)]
    pub fn start_minimize_from_rect(
        &mut self,
        monitor: MonitorMetrics,
        target_hwnd: usize,
        cached_rect: RECT,
        icon_screen_rect: RectF,
        already_minimized: bool,
        duration_ms: u32,
        now: Instant,
    ) {
        self.ensure_monitor(monitor);
        let hwnd = HWND(target_hwnd as *mut _);
        let s = self.monitor.scale;
        let win_rect = RectF::new(
            (cached_rect.left - self.monitor.left) as f32 / s,
            (cached_rect.top - self.monitor.top) as f32 / s,
            (cached_rect.right - cached_rect.left).max(60) as f32 / s,
            (cached_rect.bottom - cached_rect.top).max(60) as f32 / s,
        );

        let snap = if already_minimized {
            self.snapshots
                .get(&target_hwnd)
                .and_then(|e| e.bitmap.clone().map(|b| (b, e.width, e.height)))
                .or_else(|| capture_window_snapshot(self.surface.d2d(), hwnd, cached_rect))
        } else {
            capture_window_snapshot(self.surface.d2d(), hwnd, cached_rect)
        };
        let (bitmap, bmp_w, bmp_h) = match snap {
            Some((b, w, h)) => {
                self.store_snapshot(target_hwnd, Some(b.clone()), w, h);
                (Some(b), w, h)
            }
            None => (None, 1, 1),
        };

        unsafe {
            if !already_minimized {
                let _ = ShowWindow(hwnd, SW_MINIMIZE);
            }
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
        self.active = Some(ActiveGenie {
            hwnd: target_hwnd,
            direction: GenieDirection::Minimize,
            win_rect,
            icon_rect: icon_screen_rect,
            bitmap,
            bmp_w,
            bmp_h,
            started_at: now,
            duration_s: (duration_ms as f32 / 1000.0).clamp(0.14, 0.65),
        });
    }

    pub fn start_restore(
        &mut self,
        monitor: MonitorMetrics,
        target_hwnd: usize,
        icon_screen_rect: RectF,
        duration_ms: u32,
        now: Instant,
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
        self.active = Some(ActiveGenie {
            hwnd: target_hwnd,
            direction: GenieDirection::Restore,
            win_rect,
            icon_rect: icon_screen_rect,
            bitmap,
            bmp_w,
            bmp_h,
            started_at: now,
            duration_s: (duration_ms as f32 / 1000.0).clamp(0.14, 0.65),
        });
    }

    /// Silky 220ms macOS Finder zoom-bloom when opening a desktop folder or launching a new window.
    pub fn start_open_zoom(
        &mut self,
        monitor: MonitorMetrics,
        target_hwnd: usize,
        origin_screen_rect: RectF,
        target_win_rect: RECT,
        duration_ms: u32,
        now: Instant,
    ) {
        self.ensure_monitor(monitor);
        let s = self.monitor.scale;
        let win_rect = RectF::new(
            (target_win_rect.left - self.monitor.left) as f32 / s,
            (target_win_rect.top - self.monitor.top) as f32 / s,
            (target_win_rect.right - target_win_rect.left).max(120) as f32 / s,
            (target_win_rect.bottom - target_win_rect.top).max(90) as f32 / s,
        );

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
        self.active = Some(ActiveGenie {
            hwnd: target_hwnd,
            direction: GenieDirection::OpenZoom,
            win_rect,
            icon_rect: origin_screen_rect,
            bitmap: None,
            bmp_w: 1,
            bmp_h: 1,
            started_at: now,
            duration_s: (duration_ms as f32 / 1000.0).clamp(0.18, 0.30),
        });
    }

    pub fn tick(&mut self, now: Instant, palette: &DockPalette) -> bool {
        let Some(ref anim) = self.active else {
            return false;
        };

        let raw_t =
            (now.duration_since(anim.started_at).as_secs_f32() / anim.duration_s).clamp(0.0, 1.0);

        self.surface.begin_draw();
        let ctx = self.surface.d2d();
        match anim.direction {
            GenieDirection::Minimize => {
                draw_genie_warp(ctx, anim, ease_in_out_cubic(raw_t), palette);
            }
            GenieDirection::Restore => {
                draw_genie_warp(ctx, anim, 1.0 - ease_out_cubic(raw_t), palette);
            }
            GenieDirection::OpenZoom => {
                draw_open_zoom_bloom(ctx, anim, ease_out_cubic(raw_t), palette);
            }
        }
        let _ = self.surface.end_draw_and_present();

        if raw_t >= 1.0 {
            let finished = self.active.take().unwrap();
            if finished.direction == GenieDirection::Restore {
                let target = HWND(finished.hwnd as *mut _);
                unsafe {
                    let _ = ShowWindow(target, SW_RESTORE);
                    let _ = SetForegroundWindow(target);
                }
                self.snapshots.remove(&finished.hwnd);
            }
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

fn draw_open_zoom_bloom(
    ctx: &ID2D1DeviceContext,
    anim: &ActiveGenie,
    eased_t: f32,
    palette: &DockPalette,
) {
    let t = eased_t.clamp(0.0, 1.0);
    let or = anim.icon_rect;
    let wr = anim.win_rect;

    let x = lerp(or.x, wr.x, t);
    let y = lerp(or.y, wr.y, t);
    let w = lerp(or.w, wr.w, t);
    let h = lerp(or.h, wr.h, t);
    let r = lerp(14.0, 10.0, t);

    // Smooth fade-in then quick crisp dissolve right as it locks onto the opened window.
    let fade = if t < 0.25 {
        t / 0.25
    } else {
        (1.0 - (t - 0.25) / 0.75).powf(1.35)
    }
    .clamp(0.0, 1.0);

    let rr = D2D1_ROUNDED_RECT {
        rect: D2D_RECT_F {
            left: x,
            top: y,
            right: x + w,
            bottom: y + h,
        },
        radiusX: r,
        radiusY: r,
    };

    let mut fill = palette.preview_bg;
    fill[3] = (0.42 * fade).clamp(0.0, 0.55);
    if let Ok(br) = make_brush(ctx, fill) {
        unsafe {
            ctx.FillRoundedRectangle(&rr, &br);
        }
    }

    if let Ok(rim) = make_brush(ctx, [1.0, 1.0, 1.0, (0.72 * fade).clamp(0.0, 0.85)]) {
        unsafe {
            ctx.DrawRoundedRectangle(&rr, &rim, lerp(2.0, 1.1, t), None);
        }
    }
}

fn draw_genie_warp(
    ctx: &ID2D1DeviceContext,
    anim: &ActiveGenie,
    progress: f32,
    palette: &DockPalette,
) {
    let p = progress.clamp(0.0, 1.0);
    let wr = anim.win_rect;
    let ir = anim.icon_rect;
    let opacity = if p > 0.88 {
        ((1.0 - p) / 0.12).clamp(0.0, 1.0)
    } else {
        1.0
    };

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
        let dst_bottom = top_y + v1 * total_h + 0.6;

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
                    D2D1_INTERPOLATION_MODE_LINEAR,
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

        let (dw, dh, final_bgra) = if w > MAX_SNAP_WIDTH {
            let scale = MAX_SNAP_WIDTH as f32 / w as f32;
            let nw = MAX_SNAP_WIDTH as u32;
            let nh = ((h as f32 * scale).round() as u32).max(1);
            let mut dst = vec![0u8; (nw * nh * 4) as usize];
            for y in 0..nh {
                let sy = ((y as f32 / scale) as usize).min((h - 1) as usize);
                for x in 0..nw {
                    let sx = ((x as f32 / scale) as usize).min((w - 1) as usize);
                    let src_off = (sy * w as usize + sx) * 4;
                    let dst_off = (y as usize * nw as usize + x as usize) * 4;
                    dst[dst_off] = pixels[src_off];
                    dst[dst_off + 1] = pixels[src_off + 1];
                    dst[dst_off + 2] = pixels[src_off + 2];
                    dst[dst_off + 3] = 255;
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

fn ease_in_out_cubic(t: f32) -> f32 {
    if t < 0.5 {
        4.0 * t * t * t
    } else {
        1.0 - (-2.0 * t + 2.0).powi(3) * 0.5
    }
}

fn ease_out_cubic(t: f32) -> f32 {
    1.0 - (1.0 - t).powi(3)
}

unsafe extern "system" fn genie_wnd_proc(
    hwnd: windows::Win32::Foundation::HWND,
    msg: u32,
    wparam: windows::Win32::Foundation::WPARAM,
    lparam: windows::Win32::Foundation::LPARAM,
) -> windows::Win32::Foundation::LRESULT {
    unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) }
}
