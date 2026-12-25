use std::time::{Duration, Instant};

use dock_core::{
    AppKey, DockPalette, MenuBarConfig, MenuBarPosition, RectF, ResolvedTheme, Spring, SpringParams,
};
use windows::Win32::Foundation::{HINSTANCE, HWND, LPARAM, LRESULT, POINT, WPARAM};
use windows::Win32::Graphics::Direct2D::Common::D2D_RECT_F;
use windows::Win32::Graphics::Direct2D::{
    D2D1_DRAW_TEXT_OPTIONS_CLIP, D2D1_ELLIPSE, D2D1_ROUNDED_RECT,
};
use windows::Win32::Graphics::DirectWrite::{
    DWRITE_FONT_STRETCH_NORMAL, DWRITE_FONT_STYLE_NORMAL, DWRITE_FONT_WEIGHT_BOLD,
    DWRITE_FONT_WEIGHT_MEDIUM, DWRITE_FONT_WEIGHT_SEMI_BOLD, DWRITE_MEASURING_MODE_NATURAL,
    DWRITE_PARAGRAPH_ALIGNMENT_CENTER, DWRITE_TEXT_ALIGNMENT_CENTER,
    DWRITE_TEXT_ALIGNMENT_LEADING, DWRITE_TEXT_ALIGNMENT_TRAILING, DWRITE_WORD_WRAPPING_NO_WRAP,
    IDWriteTextFormat,
};
use windows::Win32::UI::Input::KeyboardAndMouse::VK_ESCAPE;
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, GetCursorPos, HWND_TOPMOST, IDC_ARROW,
    LoadCursorW, RegisterClassW, SW_HIDE, SW_SHOW, SWP_SHOWWINDOW, SetForegroundWindow,
    SetWindowPos, ShowWindow, WA_INACTIVE, WM_ACTIVATE, WM_KEYDOWN, WM_LBUTTONDOWN, WNDCLASSW,
    WS_EX_NOREDIRECTIONBITMAP, WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_POPUP,
};
use windows::core::{HSTRING, PCWSTR, Result, w};
use windows_numerics::Vector2;

use crate::compositor::make_brush;
use crate::devices::{BackgroundApp, RemovableDrive};
use crate::graphics::{GlassSurface, GraphicsCore, best_ui_font_family};
use crate::win_util::MonitorMetrics;

const PANEL_W: f32 = 332.0;
const MAX_PANEL_H: f32 = 540.0;
const PANEL_RADIUS: f32 = 18.0;
const PAD: f32 = 14.0;
const TILE_H: f32 = 46.0;
const TILE_GAP: f32 = 8.0;
const ROW_H: f32 = 36.0;

#[derive(Debug, Clone)]
pub struct NotificationAlert {
    pub key: AppKey,
    pub app_name: String,
    pub exe_path: String,
    pub hwnd: Option<usize>,
    pub unread_count: u32,
    pub updated_at: Instant,
}

#[derive(Debug, Clone)]
pub enum ControlCenterAction {
    OpenQuickSettings,
    OpenSystemTray,
    ToggleDesktopIcons,
    ToggleNativeTaskbar,
    EjectDrive(char),
    OpenSafeRemoveDialog,
    ActivateBackgroundApp { exe_path: String, exe_name: String },
    FocusNotification(AppKey),
}

struct HitZone {
    rect: RectF,
    action: ControlCenterAction,
}

#[derive(Default)]
struct CcEvents {
    click_pos: Option<(i32, i32)>,
    dismiss: bool,
}

thread_local! {
    static CC_EVENTS: std::cell::RefCell<CcEvents> = std::cell::RefCell::new(CcEvents::default());
}

pub struct ControlCenterPopup {
    hwnd: HWND,
    surface: GlassSurface,
    title_fmt: IDWriteTextFormat,
    section_fmt: IDWriteTextFormat,
    item_fmt: IDWriteTextFormat,
    small_fmt: IDWriteTextFormat,
    pill_fmt: IDWriteTextFormat,
    right_fmt: IDWriteTextFormat,
    monitor: MonitorMetrics,
    open: bool,
    window_shown: bool,
    open_spring: Spring,
    opened_at: Instant,
    pos_phys: (i32, i32),
    current_h: f32,
    hit_zones: Vec<HitZone>,
    status_toast: Option<(String, Instant)>,
    last_render_key: u64,
}

impl ControlCenterPopup {
    pub fn new(
        core: &GraphicsCore,
        hinstance: HINSTANCE,
        monitor: MonitorMetrics,
    ) -> Result<Self> {
        let class_name = w!("SilkDockControlCenterClass");
        let wc = WNDCLASSW {
            lpfnWndProc: Some(cc_wnd_proc),
            hInstance: hinstance,
            lpszClassName: class_name,
            hCursor: unsafe { LoadCursorW(None, IDC_ARROW)? },
            ..Default::default()
        };
        unsafe {
            let _ = RegisterClassW(&wc);
        }

        let w_px = (PANEL_W * monitor.scale).ceil() as i32;
        let h_px = (MAX_PANEL_H * monitor.scale).ceil() as i32;
        let hwnd = unsafe {
            CreateWindowExW(
                WS_EX_NOREDIRECTIONBITMAP | WS_EX_TOOLWINDOW | WS_EX_TOPMOST,
                class_name,
                w!("SilkDock ControlCenter"),
                WS_POPUP,
                0,
                0,
                w_px,
                h_px,
                None,
                None,
                Some(hinstance),
                None,
            )?
        };
        let surface = GlassSurface::new(core, hwnd, w_px as u32, h_px as u32, monitor.scale)?;

        let title_fmt = make_fmt(core, 13.0, DWRITE_FONT_WEIGHT_BOLD, DWRITE_TEXT_ALIGNMENT_LEADING)?;
        let section_fmt =
            make_fmt(core, 11.0, DWRITE_FONT_WEIGHT_SEMI_BOLD, DWRITE_TEXT_ALIGNMENT_LEADING)?;
        let item_fmt = make_fmt(core, 12.0, DWRITE_FONT_WEIGHT_MEDIUM, DWRITE_TEXT_ALIGNMENT_LEADING)?;
        let small_fmt =
            make_fmt(core, 10.5, DWRITE_FONT_WEIGHT_MEDIUM, DWRITE_TEXT_ALIGNMENT_LEADING)?;
        let pill_fmt =
            make_fmt(core, 10.5, DWRITE_FONT_WEIGHT_SEMI_BOLD, DWRITE_TEXT_ALIGNMENT_CENTER)?;
        let right_fmt =
            make_fmt(core, 10.5, DWRITE_FONT_WEIGHT_MEDIUM, DWRITE_TEXT_ALIGNMENT_TRAILING)?;

        Ok(Self {
            hwnd,
            surface,
            title_fmt,
            section_fmt,
            item_fmt,
            small_fmt,
            pill_fmt,
            right_fmt,
            monitor,
            open: false,
            window_shown: false,
            open_spring: Spring::new(0.0),
            opened_at: Instant::now(),
            pos_phys: (0, 0),
            current_h: 260.0,
            hit_zones: Vec::new(),
            status_toast: None,
            last_render_key: 0,
        })
    }

    pub fn is_open(&self) -> bool {
        self.open
    }

    pub fn hide_immediately(&mut self) {
        self.open = false;
        self.open_spring.snap(0.0);
        CC_EVENTS.with(|e| *e.borrow_mut() = CcEvents::default());
        if self.window_shown {
            unsafe {
                let _ = ShowWindow(self.hwnd, SW_HIDE);
            }
            self.window_shown = false;
        }
    }

    pub fn set_status_toast(&mut self, msg: String, now: Instant) {
        self.status_toast = Some((msg, now + Duration::from_secs(4)));
        self.last_render_key = 0;
    }

    pub fn set_monitor(&mut self, monitor: MonitorMetrics) {
        if self.monitor != monitor {
            self.monitor = monitor;
            let w_px = (PANEL_W * monitor.scale).ceil() as i32;
            let h_px = (MAX_PANEL_H * monitor.scale).ceil() as i32;
            let _ = self.surface.resize(w_px as u32, h_px as u32, monitor.scale);
            self.last_render_key = 0;
        }
    }

    pub fn toggle(&mut self, monitor: MonitorMetrics, menubar: &MenuBarConfig, now: Instant) {
        if self.open {
            self.close();
        } else {
            self.open(monitor, menubar, now);
        }
    }

    pub fn open(&mut self, monitor: MonitorMetrics, menubar: &MenuBarConfig, now: Instant) {
        self.set_monitor(monitor);
        self.open = true;
        self.window_shown = true;
        self.opened_at = now;
        self.open_spring.snap(0.0);
        self.open_spring.set_target(1.0);
        self.last_render_key = 0;
        CC_EVENTS.with(|e| *e.borrow_mut() = CcEvents::default());

        let w_px = (PANEL_W * monitor.scale).ceil() as i32;
        let h_px = (MAX_PANEL_H * monitor.scale).ceil() as i32;
        let (x, y) = match menubar.position {
            MenuBarPosition::Right => {
                let rx = monitor.left
                    + monitor.width
                    - w_px
                    - ((menubar.side_width + 18.0) * monitor.scale) as i32;
                let ry = (monitor.top + (monitor.height - h_px) / 2)
                    .max(monitor.top + (16.0 * monitor.scale) as i32);
                (rx, ry)
            }
            MenuBarPosition::Top => (
                monitor.left + monitor.width - w_px - (10.0 * monitor.scale) as i32,
                monitor.top + ((menubar.height + 6.0) * monitor.scale) as i32,
            ),
        };
        self.pos_phys = (x, y);
        unsafe {
            let _ = SetWindowPos(self.hwnd, Some(HWND_TOPMOST), x, y, w_px, h_px, SWP_SHOWWINDOW);
            let _ = ShowWindow(self.hwnd, SW_SHOW);
            let _ = SetForegroundWindow(self.hwnd);
        }
    }

    pub fn close(&mut self) {
        if !self.open {
            return;
        }
        self.open = false;
        self.open_spring.set_target(0.0);
        CC_EVENTS.with(|e| *e.borrow_mut() = CcEvents::default());
    }

    #[allow(clippy::too_many_arguments)]
    pub fn tick(
        &mut self,
        dt: f32,
        now: Instant,
        drives: &[RemovableDrive],
        bg_apps: &[BackgroundApp],
        alerts: &[NotificationAlert],
        desktop_icons_hidden: bool,
        native_taskbar_hidden: bool,
        palette: &DockPalette,
    ) -> (bool /* animating */, Option<ControlCenterAction>) {
        if let Some((_, until)) = self.status_toast
            && now >= until
        {
            self.status_toast = None;
            self.last_render_key = 0;
        }

        let (click_pos, dismiss) = CC_EVENTS.with(|e| {
            let mut ev = e.borrow_mut();
            let c = ev.click_pos.take();
            let d = ev.dismiss;
            ev.dismiss = false;
            (c, d)
        });

        if dismiss && self.open && now.duration_since(self.opened_at) > Duration::from_millis(180) {
            self.close();
        }

        let mut action = None;
        if let Some((sx, sy)) = click_pos
            && self.open
        {
            let lx = (sx - self.pos_phys.0) as f32 / self.monitor.scale;
            let ly = (sy - self.pos_phys.1) as f32 / self.monitor.scale;
            if let Some(zone) = self.hit_zones.iter().find(|z| z.rect.contains(lx, ly)) {
                action = Some(zone.action.clone());
                let keep_open = matches!(action, Some(ControlCenterAction::EjectDrive(_)));
                if !keep_open {
                    self.close();
                }
            } else if ly > self.current_h {
                self.close();
            }
        }

        let animating = self
            .open_spring
            .step(dt, SpringParams::new(420.0, 32.0));
        let alpha = self.open_spring.value.clamp(0.0, 1.0);

        if !self.open && alpha <= 0.02 {
            if self.window_shown {
                unsafe {
                    let _ = ShowWindow(self.hwnd, SW_HIDE);
                }
                self.window_shown = false;
            }
            return (false, action);
        }

        let render_key = compute_render_key(
            (alpha * 100.0) as u64,
            drives,
            bg_apps,
            alerts,
            desktop_icons_hidden,
            native_taskbar_hidden,
            palette.theme == ResolvedTheme::Light,
            self.status_toast.as_ref().map(|(s, _)| s.as_str()),
        );
        if render_key != self.last_render_key || animating {
            self.last_render_key = render_key;
            self.render(
                alpha,
                drives,
                bg_apps,
                alerts,
                desktop_icons_hidden,
                native_taskbar_hidden,
                palette,
            );
        }

        (animating, action)
    }

    #[allow(clippy::too_many_arguments)]
    fn render(
        &mut self,
        alpha: f32,
        drives: &[RemovableDrive],
        bg_apps: &[BackgroundApp],
        alerts: &[NotificationAlert],
        desktop_icons_hidden: bool,
        native_taskbar_hidden: bool,
        palette: &DockPalette,
    ) {
        self.hit_zones.clear();
        let s = self.monitor.scale;
        let is_light = palette.theme == ResolvedTheme::Light;
        let text_col = palette.menubar_text;
        let muted_col = palette.menubar_muted_text;
        let card_bg = if is_light {
            [1.0, 1.0, 1.0, 0.56 * alpha]
        } else {
            [1.0, 1.0, 1.0, 0.11 * alpha]
        };
        let active_tile_bg = [0.08, 0.46, 0.98, 0.88 * alpha];

        let mut y = PAD;
        // Title row height
        let header_bottom = y + 22.0;
        y = header_bottom + 10.0;
        // 2x2 quick tiles
        let tiles_top = y;
        y += TILE_H * 2.0 + TILE_GAP + 14.0;
        // Toast space
        let toast_h = if self.status_toast.is_some() { 26.0 } else { 0.0 };
        // USB section
        let usb_rows = drives.len().max(1);
        let usb_sec_h = 20.0 + usb_rows as f32 * ROW_H + 10.0;
        y += toast_h + usb_sec_h;
        // Alerts section (if any)
        let alert_rows = alerts.len().min(3);
        let alerts_sec_h = if alert_rows > 0 {
            20.0 + alert_rows as f32 * ROW_H + 10.0
        } else {
            0.0
        };
        y += alerts_sec_h;
        // Background apps section
        let bg_rows = bg_apps.len().clamp(1, 6);
        let bg_sec_h = 20.0 + bg_rows as f32 * 30.0 + PAD;
        let total_h = (y + bg_sec_h).min(MAX_PANEL_H);
        self.current_h = total_h;

        let slide_y = (1.0 - alpha) * -10.0;
        let _ = self.surface.set_opacity(alpha);
        let _ = self.surface.update_glass_rect(
            0.0,
            slide_y * s,
            PANEL_W * s,
            total_h * s,
            PANEL_RADIUS * s,
            palette.preview_bg,
            alpha,
        );

        self.surface.begin_draw();
        let ctx = self.surface.d2d();

        let panel_rect = D2D_RECT_F {
            left: 0.5,
            top: slide_y + 0.5,
            right: PANEL_W - 0.5,
            bottom: slide_y + total_h - 0.5,
        };
        let panel_rr = D2D1_ROUNDED_RECT {
            rect: panel_rect,
            radiusX: PANEL_RADIUS,
            radiusY: PANEL_RADIUS,
        };
        if let Ok(border) = make_brush(ctx, palette.pill_border_outer) {
            unsafe {
                ctx.DrawRoundedRectangle(&panel_rr, &border, 1.0, None);
            }
        }

        // Header
        draw_text(
            ctx,
            "控制中心",
            &self.title_fmt,
            RectF::new(PAD, slide_y + PAD, 200.0, 22.0),
            text_col,
        );

        // 2x2 Quick Tiles
        let tile_w = (PANEL_W - PAD * 2.0 - TILE_GAP) * 0.5;
        let tiles: [(&str, &str, bool, ControlCenterAction); 4] = [
            (
                "快捷设置",
                "Wi-Fi / 音量 · Win+A",
                false,
                ControlCenterAction::OpenQuickSettings,
            ),
            (
                "系统托盘",
                "隐藏后台图标 · Win+B",
                false,
                ControlCenterAction::OpenSystemTray,
            ),
            (
                "桌面图标",
                if desktop_icons_hidden { "已隐藏" } else { "显示中" },
                desktop_icons_hidden,
                ControlCenterAction::ToggleDesktopIcons,
            ),
            (
                "原生任务栏",
                if native_taskbar_hidden { "已隐藏" } else { "显示中" },
                native_taskbar_hidden,
                ControlCenterAction::ToggleNativeTaskbar,
            ),
        ];
        for (i, (label, sub, active, act)) in tiles.into_iter().enumerate() {
            let col = (i % 2) as f32;
            let row = (i / 2) as f32;
            let r = RectF::new(
                PAD + col * (tile_w + TILE_GAP),
                slide_y + tiles_top + row * (TILE_H + TILE_GAP),
                tile_w,
                TILE_H,
            );
            let rr = D2D1_ROUNDED_RECT {
                rect: to_d2d(r),
                radiusX: 11.0,
                radiusY: 11.0,
            };
            if let Ok(br) = make_brush(ctx, if active { active_tile_bg } else { card_bg }) {
                unsafe {
                    ctx.FillRoundedRectangle(&rr, &br);
                }
            }
            let title_c = if active {
                [1.0, 1.0, 1.0, 0.98]
            } else {
                text_col
            };
            let sub_c = if active {
                [1.0, 1.0, 1.0, 0.80]
            } else {
                muted_col
            };
            draw_text(
                ctx,
                label,
                &self.item_fmt,
                RectF::new(r.x + 11.0, r.y + 6.0, r.w - 18.0, 18.0),
                title_c,
            );
            draw_text(
                ctx,
                sub,
                &self.small_fmt,
                RectF::new(r.x + 11.0, r.y + 23.0, r.w - 18.0, 16.0),
                sub_c,
            );
            self.hit_zones.push(HitZone {
                rect: RectF::new(r.x, r.y - slide_y, r.w, r.h),
                action: act,
            });
        }

        let mut cy = slide_y + tiles_top + TILE_H * 2.0 + TILE_GAP + 14.0;

        // Status Toast
        if let Some((ref msg, _)) = self.status_toast {
            let tr = RectF::new(PAD, cy, PANEL_W - PAD * 2.0, 22.0);
            if let Ok(tb) = make_brush(ctx, [0.16, 0.56, 0.98, 0.20]) {
                let rr = D2D1_ROUNDED_RECT {
                    rect: to_d2d(tr),
                    radiusX: 7.0,
                    radiusY: 7.0,
                };
                unsafe {
                    ctx.FillRoundedRectangle(&rr, &tb);
                }
            }
            draw_text(ctx, msg, &self.pill_fmt, tr, text_col);
            cy += 26.0;
        }

        // USB 可移动设备 Section
        draw_text(
            ctx,
            "可移动设备 (USB)",
            &self.section_fmt,
            RectF::new(PAD, cy, 180.0, 18.0),
            muted_col,
        );
        let safe_btn = RectF::new(PANEL_W - PAD - 92.0, cy - 1.0, 92.0, 20.0);
        draw_text(
            ctx,
            "安全删除硬件…",
            &self.right_fmt,
            safe_btn,
            [0.08, 0.46, 0.98, 0.95],
        );
        self.hit_zones.push(HitZone {
            rect: RectF::new(safe_btn.x, safe_btn.y - slide_y, safe_btn.w, safe_btn.h),
            action: ControlCenterAction::OpenSafeRemoveDialog,
        });
        cy += 20.0;

        if drives.is_empty() {
            let rr = D2D1_ROUNDED_RECT {
                rect: to_d2d(RectF::new(PAD, cy, PANEL_W - PAD * 2.0, ROW_H - 4.0)),
                radiusX: 10.0,
                radiusY: 10.0,
            };
            if let Ok(br) = make_brush(ctx, card_bg) {
                unsafe {
                    ctx.FillRoundedRectangle(&rr, &br);
                }
            }
            draw_text(
                ctx,
                "未检测到 U 盘或移动存储",
                &self.small_fmt,
                RectF::new(PAD + 12.0, cy, PANEL_W - PAD * 2.0 - 20.0, ROW_H - 4.0),
                muted_col,
            );
            cy += ROW_H + 10.0;
        } else {
            for d in drives {
                let row = RectF::new(PAD, cy, PANEL_W - PAD * 2.0, ROW_H - 4.0);
                let rr = D2D1_ROUNDED_RECT {
                    rect: to_d2d(row),
                    radiusX: 10.0,
                    radiusY: 10.0,
                };
                if let Ok(br) = make_brush(ctx, card_bg) {
                    unsafe {
                        ctx.FillRoundedRectangle(&rr, &br);
                    }
                }
                let title = format!("{} ({}:)", d.label, d.letter);
                draw_text(
                    ctx,
                    &title,
                    &self.item_fmt,
                    RectF::new(row.x + 12.0, row.y, row.w - 86.0, row.h),
                    text_col,
                );
                let eject_rect = RectF::new(row.right() - 68.0, row.y + 5.0, 60.0, row.h - 10.0);
                let ej_rr = D2D1_ROUNDED_RECT {
                    rect: to_d2d(eject_rect),
                    radiusX: 6.0,
                    radiusY: 6.0,
                };
                if let Ok(eb) = make_brush(ctx, [0.08, 0.46, 0.98, 0.92]) {
                    unsafe {
                        ctx.FillRoundedRectangle(&ej_rr, &eb);
                    }
                }
                draw_text(ctx, "⏏ 弹出", &self.pill_fmt, eject_rect, [1.0, 1.0, 1.0, 0.98]);
                self.hit_zones.push(HitZone {
                    rect: RectF::new(
                        eject_rect.x,
                        eject_rect.y - slide_y,
                        eject_rect.w,
                        eject_rect.h,
                    ),
                    action: ControlCenterAction::EjectDrive(d.letter),
                });
                cy += ROW_H;
            }
            cy += 10.0;
        }

        // 未读消息 Section
        if alert_rows > 0 {
            draw_text(
                ctx,
                "未读消息",
                &self.section_fmt,
                RectF::new(PAD, cy, 180.0, 18.0),
                muted_col,
            );
            cy += 20.0;
            for alert in alerts.iter().take(3) {
                let row = RectF::new(PAD, cy, PANEL_W - PAD * 2.0, ROW_H - 4.0);
                let rr = D2D1_ROUNDED_RECT {
                    rect: to_d2d(row),
                    radiusX: 10.0,
                    radiusY: 10.0,
                };
                if let Ok(br) = make_brush(ctx, [1.0, 0.23, 0.19, 0.14]) {
                    unsafe {
                        ctx.FillRoundedRectangle(&rr, &br);
                    }
                }
                if let Ok(dot) = make_brush(ctx, [1.0, 0.23, 0.19, 0.98]) {
                    let el = D2D1_ELLIPSE {
                        point: Vector2 {
                            x: row.x + 14.0,
                            y: row.y + row.h * 0.5,
                        },
                        radiusX: 4.0,
                        radiusY: 4.0,
                    };
                    unsafe {
                        ctx.FillEllipse(&el, &dot);
                    }
                }
                let txt = if alert.unread_count > 0 {
                    format!("{} · {} 条未读", alert.app_name, alert.unread_count)
                } else {
                    format!("{} · 有新消息", alert.app_name)
                };
                draw_text(
                    ctx,
                    &txt,
                    &self.item_fmt,
                    RectF::new(row.x + 26.0, row.y, row.w - 86.0, row.h),
                    text_col,
                );
                draw_text(
                    ctx,
                    "打开 ›",
                    &self.right_fmt,
                    RectF::new(row.right() - 56.0, row.y, 46.0, row.h),
                    [1.0, 0.23, 0.19, 0.95],
                );
                self.hit_zones.push(HitZone {
                    rect: RectF::new(row.x, row.y - slide_y, row.w, row.h),
                    action: ControlCenterAction::FocusNotification(alert.key.clone()),
                });
                cy += ROW_H;
            }
            cy += 10.0;
        }

        // 后台运行任务 Section
        draw_text(
            ctx,
            "后台运行任务",
            &self.section_fmt,
            RectF::new(PAD, cy, 180.0, 18.0),
            muted_col,
        );
        cy += 20.0;
        if bg_apps.is_empty() {
            draw_text(
                ctx,
                "暂无常见后台任务（点击上方「系统托盘」查看全部）",
                &self.small_fmt,
                RectF::new(PAD, cy, PANEL_W - PAD * 2.0, 26.0),
                muted_col,
            );
        } else {
            for app in bg_apps.iter().take(6) {
                let row = RectF::new(PAD, cy, PANEL_W - PAD * 2.0, 26.0);
                let rr = D2D1_ROUNDED_RECT {
                    rect: to_d2d(row),
                    radiusX: 8.0,
                    radiusY: 8.0,
                };
                if let Ok(br) = make_brush(ctx, card_bg) {
                    unsafe {
                        ctx.FillRoundedRectangle(&rr, &br);
                    }
                }
                let dot_c = if app.has_window {
                    [0.20, 0.78, 0.36, 0.96]
                } else {
                    [0.18, 0.56, 0.98, 0.90]
                };
                if let Ok(dot) = make_brush(ctx, dot_c) {
                    let el = D2D1_ELLIPSE {
                        point: Vector2 {
                            x: row.x + 12.0,
                            y: row.y + row.h * 0.5,
                        },
                        radiusX: 3.2,
                        radiusY: 3.2,
                    };
                    unsafe {
                        ctx.FillEllipse(&el, &dot);
                    }
                }
                draw_text(
                    ctx,
                    &app.display_name,
                    &self.item_fmt,
                    RectF::new(row.x + 22.0, row.y, row.w - 92.0, row.h),
                    text_col,
                );
                let state = if app.has_window { "前台/打开" } else { "后台驻留" };
                draw_text(
                    ctx,
                    state,
                    &self.right_fmt,
                    RectF::new(row.right() - 72.0, row.y, 62.0, row.h),
                    muted_col,
                );
                if !app.exe_path.is_empty() {
                    self.hit_zones.push(HitZone {
                        rect: RectF::new(row.x, row.y - slide_y, row.w, row.h),
                        action: ControlCenterAction::ActivateBackgroundApp {
                            exe_path: app.exe_path.clone(),
                            exe_name: app.exe_name.clone(),
                        },
                    });
                }
                cy += 30.0;
            }
        }

        let _ = self.surface.end_draw_and_present();
    }
}

impl Drop for ControlCenterPopup {
    fn drop(&mut self) {
        if !self.hwnd.is_invalid() {
            unsafe {
                let _ = DestroyWindow(self.hwnd);
            }
        }
    }
}

fn to_d2d(r: RectF) -> D2D_RECT_F {
    D2D_RECT_F {
        left: r.x,
        top: r.y,
        right: r.right(),
        bottom: r.bottom(),
    }
}

fn draw_text(
    ctx: &windows::Win32::Graphics::Direct2D::ID2D1DeviceContext,
    text: &str,
    fmt: &IDWriteTextFormat,
    rect: RectF,
    rgba: [f32; 4],
) {
    if let Ok(br) = make_brush(ctx, rgba) {
        let wide: Vec<u16> = text.encode_utf16().collect();
        let d2d_r = to_d2d(rect);
        unsafe {
            ctx.DrawText(
                &wide,
                fmt,
                &d2d_r,
                &br,
                D2D1_DRAW_TEXT_OPTIONS_CLIP,
                DWRITE_MEASURING_MODE_NATURAL,
            );
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn compute_render_key(
    alpha_step: u64,
    drives: &[RemovableDrive],
    bg_apps: &[BackgroundApp],
    alerts: &[NotificationAlert],
    desktop_hidden: bool,
    tb_hidden: bool,
    light: bool,
    toast: Option<&str>,
) -> u64 {
    let mut h = alpha_step
        .wrapping_mul(31)
        .wrapping_add(drives.len() as u64 * 17)
        .wrapping_add(bg_apps.len() as u64 * 23)
        .wrapping_add(alerts.len() as u64 * 41);
    h = h.wrapping_mul(2).wrapping_add(u64::from(desktop_hidden));
    h = h.wrapping_mul(2).wrapping_add(u64::from(tb_hidden));
    h = h.wrapping_mul(2).wrapping_add(u64::from(light));
    for d in drives {
        h = h.wrapping_mul(131).wrapping_add(d.letter as u64);
    }
    for a in alerts {
        h = h.wrapping_mul(131).wrapping_add(a.unread_count as u64);
    }
    if let Some(t) = toast {
        h = h.wrapping_mul(131).wrapping_add(t.len() as u64);
    }
    h
}

fn make_fmt(
    core: &GraphicsCore,
    size: f32,
    weight: windows::Win32::Graphics::DirectWrite::DWRITE_FONT_WEIGHT,
    align: windows::Win32::Graphics::DirectWrite::DWRITE_TEXT_ALIGNMENT,
) -> Result<IDWriteTextFormat> {
    let ui_font = HSTRING::from(best_ui_font_family(core));
    let fmt = unsafe {
        core.dwrite_factory.CreateTextFormat(
            PCWSTR(ui_font.as_ptr()),
            None,
            weight,
            DWRITE_FONT_STYLE_NORMAL,
            DWRITE_FONT_STRETCH_NORMAL,
            size,
            w!("zh-CN"),
        )?
    };
    unsafe {
        let _ = fmt.SetTextAlignment(align);
        let _ = fmt.SetParagraphAlignment(DWRITE_PARAGRAPH_ALIGNMENT_CENTER);
        let _ = fmt.SetWordWrapping(DWRITE_WORD_WRAPPING_NO_WRAP);
    }
    Ok(fmt)
}

unsafe extern "system" fn cc_wnd_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    match msg {
        WM_LBUTTONDOWN => {
            let mut pt = POINT::default();
            if unsafe { GetCursorPos(&mut pt) }.is_ok() {
                CC_EVENTS.with(|e| e.borrow_mut().click_pos = Some((pt.x, pt.y)));
            }
            LRESULT(0)
        }
        WM_KEYDOWN => {
            if wparam.0 == VK_ESCAPE.0 as usize {
                CC_EVENTS.with(|e| e.borrow_mut().dismiss = true);
                return LRESULT(0);
            }
            unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) }
        }
        WM_ACTIVATE => {
            if (wparam.0 & 0xFFFF) == WA_INACTIVE as usize {
                CC_EVENTS.with(|e| e.borrow_mut().dismiss = true);
            }
            LRESULT(0)
        }
        _ => unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) },
    }
}
