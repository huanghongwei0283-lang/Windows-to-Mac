use std::time::{Duration, Instant};

use dock_core::RectF;
use windows::Win32::Foundation::{HINSTANCE, HWND, LPARAM, RECT, WPARAM};
use windows::Win32::Graphics::Direct2D::Common::D2D_RECT_F;
use windows::Win32::Graphics::Direct2D::{
    D2D1_ANTIALIAS_MODE_PER_PRIMITIVE, D2D1_ELLIPSE, D2D1_INTERPOLATION_MODE_HIGH_QUALITY_CUBIC,
    D2D1_LAYER_OPTIONS1_NONE, D2D1_LAYER_PARAMETERS1, D2D1_ROUNDED_RECT, ID2D1Bitmap1,
    ID2D1DeviceContext, ID2D1Factory1,
};
use windows::Win32::Graphics::Dwm::{
    DWM_THUMBNAIL_PROPERTIES, DWM_TNP_OPACITY, DWM_TNP_RECTDESTINATION,
    DWM_TNP_SOURCECLIENTAREAONLY, DWM_TNP_VISIBLE, DWMWA_TRANSITIONS_FORCEDISABLED, DwmFlush,
    DwmQueryThumbnailSourceSize, DwmRegisterThumbnail, DwmSetWindowAttribute,
    DwmUnregisterThumbnail, DwmUpdateThumbnailProperties,
};
use windows::Win32::Graphics::Gdi::{
    GetMonitorInfoW, MONITOR_DEFAULTTONEAREST, MONITORINFO, MonitorFromRect, MonitorFromWindow,
};
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, GetWindowPlacement, GetWindowRect,
    HWND_TOPMOST, RegisterClassW, SW_HIDE, SW_MINIMIZE, SW_SHOWNA, SWP_NOACTIVATE, SetWindowPos,
    ShowWindow, ShowWindowAsync, WINDOWPLACEMENT, WNDCLASSW, WPF_RESTORETOMAXIMIZED, WS_EX_LAYERED,
    WS_EX_NOACTIVATE, WS_EX_NOREDIRECTIONBITMAP, WS_EX_TOOLWINDOW, WS_EX_TOPMOST,
    WS_EX_TRANSPARENT, WS_POPUP,
};
use windows::core::{BOOL, Result, w};
use windows_numerics::{Matrix3x2, Vector2};

use crate::compositor::make_vertical_gradient;
use crate::compositor::make_brush;
use crate::graphics::{GraphicsCore, OverlaySurface};
use crate::win_util::MonitorMetrics;

const REVEAL_HOLD_MS: u64 = 45;

#[derive(Clone, Copy, PartialEq, Eq)]
enum AnimKind {
    DwmMinimize,
    DwmRestore,
    IconLaunchBurst,
}

struct ActiveAnim {
    kind: AnimKind,
    hwnd: usize,
    thumb_id: isize,
    transitions_disabled: bool,
    src_rect_phys: RECT,
    dst_rect_phys: RECT,
    icon_rect: RectF,
    bitmap: Option<ID2D1Bitmap1>,
    is_folder: bool,
    is_full_bleed: bool,
    started_at: Instant,
    duration_s: f32,
    reveal_hold_until: Option<Instant>,
}

pub struct GenieAnimator {
    hwnd: HWND,
    surface: OverlaySurface,
    d2d_factory: ID2D1Factory1,
    monitor: MonitorMetrics,
    active: Option<ActiveAnim>,
    visible: bool,
}

impl GenieAnimator {
    pub fn new(core: &GraphicsCore, hinstance: HINSTANCE, monitor: MonitorMetrics) -> Result<Self> {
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
                w!("SilkDock Transition Overlay"),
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
            active: None,
            visible: false,
        })
    }

    pub fn resize(&mut self, monitor: MonitorMetrics) {
        self.cleanup_active();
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
        let _ = self
            .surface
            .resize(monitor.width as u32, monitor.height as u32, monitor.scale);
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
            let _ = self
                .surface
                .resize(monitor.width as u32, monitor.height as u32, monitor.scale);
        }
    }

    pub fn is_animating(&self) -> bool {
        self.active.is_some()
    }

    fn cleanup_active(&mut self) {
        if let Some(anim) = self.active.take() {
            if anim.thumb_id != 0 {
                unsafe {
                    let _ = DwmUnregisterThumbnail(anim.thumb_id);
                }
            }
            if anim.transitions_disabled && anim.hwnd != 0 {
                let _ = set_window_transitions_disabled(HWND(anim.hwnd as *mut _), false);
            }
        }
        if self.visible {
            unsafe {
                let _ = ShowWindow(self.hwnd, SW_HIDE);
            }
            self.visible = false;
        }
    }

    fn clear_surface_transparent(&self) {
        self.surface.begin_draw();
        let _ = self.surface.end_draw_and_present();
    }

    fn show_overlay_topmost(&mut self) {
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
    }

    /// Zero-copy GPU DWM thumbnail minimize transition.
    /// Falls back cleanly to native Windows 11 minimize with zero placeholder flash.
    pub fn start_minimize(
        &mut self,
        monitor: MonitorMetrics,
        target_hwnd: usize,
        icon_screen_rect: RectF,
        duration_ms: u32,
    ) {
        self.cleanup_active();
        let hwnd = HWND(target_hwnd as *mut _);
        let mut rect = RECT::default();
        if unsafe { GetWindowRect(hwnd, &mut rect) }.is_err()
            || (rect.right - rect.left) < 40
            || (rect.bottom - rect.top) < 40
        {
            unsafe {
                let _ = ShowWindowAsync(hwnd, SW_MINIMIZE);
            }
            return;
        }

        self.ensure_monitor(monitor);
        let thumb_id = unsafe { DwmRegisterThumbnail(self.hwnd, hwnd) }.unwrap_or(0);
        let src_size = if thumb_id != 0 {
            unsafe { DwmQueryThumbnailSourceSize(thumb_id) }.ok()
        } else {
            None
        };
        let Some(sz) = src_size.filter(|s| s.cx >= 32 && s.cy >= 32) else {
            if thumb_id != 0 {
                unsafe {
                    let _ = DwmUnregisterThumbnail(thumb_id);
                }
            }
            unsafe {
                let _ = ShowWindowAsync(hwnd, SW_MINIMIZE);
            }
            return;
        };

        let disabled_ok = set_window_transitions_disabled(hwnd, true);
        if !disabled_ok {
            unsafe {
                let _ = DwmUnregisterThumbnail(thumb_id);
                let _ = ShowWindowAsync(hwnd, SW_MINIMIZE);
            }
            return;
        }

        let src_rect_phys = RECT {
            left: rect.left - self.monitor.left,
            top: rect.top - self.monitor.top,
            right: rect.right - self.monitor.left,
            bottom: rect.bottom - self.monitor.top,
        };
        let icon_phys = local_rect_to_phys(icon_screen_rect, self.monitor.scale);
        let dst_rect_phys = aspect_fit_rect(sz.cx, sz.cy, icon_phys);

        self.clear_surface_transparent();
        self.show_overlay_topmost();
        if !update_thumbnail(thumb_id, src_rect_phys, 255) {
            unsafe {
                let _ = DwmUnregisterThumbnail(thumb_id);
                let _ = set_window_transitions_disabled(hwnd, false);
                let _ = ShowWindow(self.hwnd, SW_HIDE);
                let _ = ShowWindowAsync(hwnd, SW_MINIMIZE);
            }
            self.visible = false;
            return;
        }
        unsafe {
            let _ = DwmFlush();
            let _ = ShowWindowAsync(hwnd, SW_MINIMIZE);
        }

        self.active = Some(ActiveAnim {
            kind: AnimKind::DwmMinimize,
            hwnd: target_hwnd,
            thumb_id,
            transitions_disabled: true,
            src_rect_phys,
            dst_rect_phys,
            icon_rect: icon_screen_rect,
            bitmap: None,
            is_folder: false,
            is_full_bleed: false,
            started_at: Instant::now(),
            duration_s: (duration_ms as f32 / 1000.0).clamp(0.14, 0.36),
            reveal_hold_until: None,
        });
    }

    /// Zero-copy GPU DWM thumbnail restore transition.
    /// Eliminates blurry placeholder flashes by falling back straight to async native restore
    /// whenever a real DWM thumbnail cannot be bound.
    pub fn start_restore(
        &mut self,
        monitor: MonitorMetrics,
        target_hwnd: usize,
        icon_screen_rect: RectF,
        duration_ms: u32,
    ) {
        self.cleanup_active();
        let hwnd = HWND(target_hwnd as *mut _);
        self.ensure_monitor(monitor);

        let thumb_id = unsafe { DwmRegisterThumbnail(self.hwnd, hwnd) }.unwrap_or(0);
        let src_size = if thumb_id != 0 {
            unsafe { DwmQueryThumbnailSourceSize(thumb_id) }.ok()
        } else {
            None
        };
        let Some(sz) = src_size.filter(|s| s.cx >= 32 && s.cy >= 32) else {
            if thumb_id != 0 {
                unsafe {
                    let _ = DwmUnregisterThumbnail(thumb_id);
                }
            }
            crate::windows_tracker::force_activate_window(hwnd);
            return;
        };

        let disabled_ok = set_window_transitions_disabled(hwnd, true);
        if !disabled_ok {
            unsafe {
                let _ = DwmUnregisterThumbnail(thumb_id);
            }
            crate::windows_tracker::force_activate_window(hwnd);
            return;
        }

        let Some(dst_rect_phys) = compute_restore_target_rect_phys(hwnd, self.monitor) else {
            unsafe {
                let _ = DwmUnregisterThumbnail(thumb_id);
            }
            let _ = set_window_transitions_disabled(hwnd, false);
            crate::windows_tracker::force_activate_window(hwnd);
            return;
        };
        let icon_phys = local_rect_to_phys(icon_screen_rect, self.monitor.scale);
        let src_rect_phys = aspect_fit_rect(sz.cx, sz.cy, icon_phys);

        self.clear_surface_transparent();
        self.show_overlay_topmost();
        if !update_thumbnail(thumb_id, src_rect_phys, 215) {
            unsafe {
                let _ = DwmUnregisterThumbnail(thumb_id);
                let _ = ShowWindow(self.hwnd, SW_HIDE);
            }
            self.visible = false;
            let _ = set_window_transitions_disabled(hwnd, false);
            crate::windows_tracker::force_activate_window(hwnd);
            return;
        }

        self.active = Some(ActiveAnim {
            kind: AnimKind::DwmRestore,
            hwnd: target_hwnd,
            thumb_id,
            transitions_disabled: true,
            src_rect_phys,
            dst_rect_phys,
            icon_rect: icon_screen_rect,
            bitmap: None,
            is_folder: false,
            is_full_bleed: false,
            started_at: Instant::now(),
            duration_s: (duration_ms as f32 / 1000.0).clamp(0.14, 0.36),
            reveal_hold_until: None,
        });
    }

    /// Crisp 220ms macOS Finder desktop-icon open burst zooming out from the clicked icon.
    pub fn start_icon_launch_burst(
        &mut self,
        monitor: MonitorMetrics,
        icon_screen_rect: RectF,
        is_folder: bool,
        bitmap: Option<ID2D1Bitmap1>,
        is_full_bleed: bool,
    ) {
        self.cleanup_active();
        if !is_folder && bitmap.is_none() {
            return;
        }
        self.ensure_monitor(monitor);
        let anim = ActiveAnim {
            kind: AnimKind::IconLaunchBurst,
            hwnd: 0,
            thumb_id: 0,
            transitions_disabled: false,
            src_rect_phys: RECT::default(),
            dst_rect_phys: RECT::default(),
            icon_rect: icon_screen_rect,
            bitmap,
            is_folder,
            is_full_bleed,
            started_at: Instant::now(),
            duration_s: 0.22,
            reveal_hold_until: None,
        };

        self.surface.begin_draw();
        draw_icon_launch_burst(self.surface.d2d(), &self.d2d_factory, &anim, 0.0);
        let _ = self.surface.end_draw_and_present();
        self.show_overlay_topmost();
        self.active = Some(anim);
    }

    pub fn tick(&mut self, now: Instant) -> bool {
        let Some(ref mut anim) = self.active else {
            return false;
        };

        if let Some(hold_until) = anim.reveal_hold_until {
            if now >= hold_until {
                self.cleanup_active();
                return false;
            }
            return true;
        }

        let raw_t =
            (now.duration_since(anim.started_at).as_secs_f32() / anim.duration_s).clamp(0.0, 1.0);

        match anim.kind {
            AnimKind::DwmMinimize => {
                let eased = ease_in_out_cubic(raw_t);
                let cur = lerp_rect(anim.src_rect_phys, anim.dst_rect_phys, eased);
                let opacity = if raw_t > 0.72 {
                    let fade = ((1.0 - raw_t) / 0.28).clamp(0.0, 1.0);
                    (fade * 255.0).round() as u8
                } else {
                    255
                };
                update_thumbnail(anim.thumb_id, cur, opacity);
                if raw_t >= 1.0 {
                    self.cleanup_active();
                    return false;
                }
                true
            }
            AnimKind::DwmRestore => {
                let eased = ease_out_quint(raw_t);
                let cur = lerp_rect(anim.src_rect_phys, anim.dst_rect_phys, eased);
                let opacity = if raw_t < 0.14 {
                    let fade = (raw_t / 0.14).clamp(0.0, 1.0);
                    lerp(215.0, 255.0, fade).round() as u8
                } else {
                    255
                };
                update_thumbnail(anim.thumb_id, cur, opacity);
                if raw_t >= 1.0 {
                    // Activate the real window while DWMWA_TRANSITIONS_FORCEDISABLED is still active
                    // and hold the crisp live thumbnail for 35ms for zero-flicker handoff.
                    let target = HWND(anim.hwnd as *mut _);
                    crate::windows_tracker::force_activate_window(target);
                    anim.reveal_hold_until = Some(now + Duration::from_millis(REVEAL_HOLD_MS));
                }
                true
            }
            AnimKind::IconLaunchBurst => {
                self.surface.begin_draw();
                draw_icon_launch_burst(
                    self.surface.d2d(),
                    &self.d2d_factory,
                    anim,
                    ease_out_quint(raw_t),
                );
                let _ = self.surface.end_draw_and_present();
                if raw_t >= 1.0 {
                    self.cleanup_active();
                    return false;
                }
                true
            }
        }
    }
}

impl Drop for GenieAnimator {
    fn drop(&mut self) {
        self.cleanup_active();
        if !self.hwnd.is_invalid() {
            unsafe {
                let _ = DestroyWindow(self.hwnd);
            }
        }
    }
}

fn set_window_transitions_disabled(hwnd: HWND, disabled: bool) -> bool {
    let val = BOOL::from(disabled);
    unsafe {
        DwmSetWindowAttribute(
            hwnd,
            DWMWA_TRANSITIONS_FORCEDISABLED,
            (&val as *const BOOL).cast(),
            size_of::<BOOL>() as u32,
        )
        .is_ok()
    }
}

fn update_thumbnail(thumb_id: isize, dest: RECT, opacity: u8) -> bool {
    if thumb_id == 0 {
        return false;
    }
    let props = DWM_THUMBNAIL_PROPERTIES {
        dwFlags: DWM_TNP_RECTDESTINATION
            | DWM_TNP_OPACITY
            | DWM_TNP_VISIBLE
            | DWM_TNP_SOURCECLIENTAREAONLY,
        rcDestination: dest,
        opacity,
        fVisible: BOOL(1),
        fSourceClientAreaOnly: BOOL(0),
        ..Default::default()
    };
    unsafe { DwmUpdateThumbnailProperties(thumb_id, &props) }.is_ok()
}

fn compute_restore_target_rect_phys(hwnd: HWND, overlay_mon: MonitorMetrics) -> Option<RECT> {
    let mut wp = WINDOWPLACEMENT {
        length: size_of::<WINDOWPLACEMENT>() as u32,
        ..Default::default()
    };
    let got_wp = unsafe { GetWindowPlacement(hwnd, &mut wp) }.is_ok();
    let hmon = if got_wp {
        // Minimized windows sit at (-32000, -32000); resolve monitor from rcNormalPosition instead.
        unsafe { MonitorFromRect(&wp.rcNormalPosition, MONITOR_DEFAULTTONEAREST) }
    } else {
        unsafe { MonitorFromWindow(hwnd, MONITOR_DEFAULTTONEAREST) }
    };
    let mut mi = MONITORINFO {
        cbSize: size_of::<MONITORINFO>() as u32,
        ..Default::default()
    };
    let got_mi = unsafe { GetMonitorInfoW(hmon, &mut mi) }.as_bool();
    if got_mi && (mi.rcMonitor.left != overlay_mon.left || mi.rcMonitor.top != overlay_mon.top) {
        return None;
    }

    let screen_rect = if got_wp && (wp.flags.0 & WPF_RESTORETOMAXIMIZED.0) != 0 && got_mi {
        mi.rcWork
    } else if got_wp {
        let mut r = wp.rcNormalPosition;
        if got_mi {
            let dx = mi.rcWork.left - mi.rcMonitor.left;
            let dy = mi.rcWork.top - mi.rcMonitor.top;
            r.left += dx;
            r.right += dx;
            r.top += dy;
            r.bottom += dy;
        }
        if r.right <= r.left + 40 || r.bottom <= r.top + 40 {
            RECT {
                left: overlay_mon.left + overlay_mon.width / 6,
                top: overlay_mon.top + overlay_mon.height / 7,
                right: overlay_mon.left + overlay_mon.width * 5 / 6,
                bottom: overlay_mon.top + overlay_mon.height * 6 / 7,
            }
        } else {
            r
        }
    } else {
        RECT {
            left: overlay_mon.left + overlay_mon.width / 6,
            top: overlay_mon.top + overlay_mon.height / 7,
            right: overlay_mon.left + overlay_mon.width * 5 / 6,
            bottom: overlay_mon.top + overlay_mon.height * 6 / 7,
        }
    };

    Some(RECT {
        left: screen_rect.left - overlay_mon.left,
        top: screen_rect.top - overlay_mon.top,
        right: screen_rect.right - overlay_mon.left,
        bottom: screen_rect.bottom - overlay_mon.top,
    })
}

fn local_rect_to_phys(r: RectF, scale: f32) -> RECT {
    RECT {
        left: (r.x * scale).round() as i32,
        top: (r.y * scale).round() as i32,
        right: (r.right() * scale).round() as i32,
        bottom: (r.bottom() * scale).round() as i32,
    }
}

fn aspect_fit_rect(src_w: i32, src_h: i32, box_rect: RECT) -> RECT {
    let bw = (box_rect.right - box_rect.left).max(16) as f32;
    let bh = (box_rect.bottom - box_rect.top).max(16) as f32;
    let sw = src_w.max(1) as f32;
    let sh = src_h.max(1) as f32;
    let scale = (bw / sw).min(bh / sh).max(0.01);
    let dw = (sw * scale).round() as i32;
    let dh = (sh * scale).round() as i32;
    let cx = (box_rect.left + box_rect.right) / 2;
    let cy = (box_rect.top + box_rect.bottom) / 2;
    RECT {
        left: cx - dw / 2,
        top: cy - dh / 2,
        right: cx + dw / 2,
        bottom: cy + dh / 2,
    }
}

fn lerp_rect(a: RECT, b: RECT, t: f32) -> RECT {
    RECT {
        left: lerp(a.left as f32, b.left as f32, t).round() as i32,
        top: lerp(a.top as f32, b.top as f32, t).round() as i32,
        right: lerp(a.right as f32, b.right as f32, t).round() as i32,
        bottom: lerp(a.bottom as f32, b.bottom as f32, t).round() as i32,
    }
}

fn draw_icon_launch_burst(
    ctx: &ID2D1DeviceContext,
    factory: &ID2D1Factory1,
    anim: &ActiveAnim,
    eased_t: f32,
) {
    let t = eased_t.clamp(0.0, 1.0);
    let base = anim.icon_rect;
    let scale = lerp(1.0, 1.95, t);
    let alpha = (0.86 * (1.0 - t).powf(1.2)).clamp(0.0, 0.90);
    let cx = base.center_x();
    let cy = base.y + base.h * 0.5;
    let size = base.w.max(base.h) * scale;
    let ir = RectF::new(cx - size * 0.5, cy - size * 0.5, size, size);

    // Subtle expanding frosted glass halo ring.
    let ring_r = base.w.max(base.h) * lerp(0.55, 1.32, t);
    if let Ok(ring_brush) = make_brush(ctx, [1.0, 1.0, 1.0, (0.38 * (1.0 - t)).clamp(0.0, 0.45)]) {
        let el = D2D1_ELLIPSE {
            point: Vector2 { x: cx, y: cy },
            radiusX: ring_r,
            radiusY: ring_r,
        };
        unsafe {
            ctx.DrawEllipse(&el, &ring_brush, lerp(2.0, 0.7, t), None);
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

fn ease_out_quint(t: f32) -> f32 {
    1.0 - (1.0 - t).powi(5)
}

unsafe extern "system" fn genie_wnd_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> windows::Win32::Foundation::LRESULT {
    unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) }
}
