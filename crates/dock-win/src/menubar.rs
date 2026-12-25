use std::cell::RefCell;

use dock_core::{DockPalette, MenuBarConfig, Spring, SpringParams, weekday_zh_short};
use windows::Win32::Foundation::{HINSTANCE, HWND, LPARAM, LRESULT, POINT, WPARAM};
use windows::Win32::Graphics::Direct2D::Common::D2D_RECT_F;
use windows::Win32::Graphics::Direct2D::{
    D2D1_DRAW_TEXT_OPTIONS_CLIP, D2D1_ELLIPSE, D2D1_ROUNDED_RECT,
};
use windows::Win32::Graphics::DirectWrite::{
    DWRITE_FONT_STRETCH_NORMAL, DWRITE_FONT_STYLE_NORMAL, DWRITE_FONT_WEIGHT_MEDIUM,
    DWRITE_FONT_WEIGHT_SEMI_BOLD, DWRITE_MEASURING_MODE_NATURAL, DWRITE_PARAGRAPH_ALIGNMENT_CENTER,
    DWRITE_TEXT_ALIGNMENT_CENTER, DWRITE_TEXT_ALIGNMENT_LEADING, DWRITE_TEXT_ALIGNMENT_TRAILING,
    DWRITE_WORD_WRAPPING_NO_WRAP, IDWriteTextFormat,
};
use windows::Win32::System::Power::{GetSystemPowerStatus, SYSTEM_POWER_STATUS};
use windows::Win32::System::SystemInformation::GetLocalTime;
use windows::Win32::UI::WindowsAndMessaging::{
    AppendMenuW, CreatePopupMenu, CreateWindowExW, DefWindowProcW, DestroyMenu, DestroyWindow,
    GetCursorPos, HWND_TOPMOST, IDC_ARROW, LoadCursorW, MF_CHECKED, MF_SEPARATOR, MF_STRING,
    MF_UNCHECKED, RegisterClassW, SW_HIDE, SW_SHOWNA, SWP_NOACTIVATE, SWP_SHOWWINDOW,
    SetForegroundWindow, SetWindowPos, ShowWindow, TPM_LEFTALIGN, TPM_NONOTIFY, TPM_RETURNCMD,
    TPM_TOPALIGN, TrackPopupMenu, WM_LBUTTONDOWN, WNDCLASSW, WS_EX_LAYERED, WS_EX_NOACTIVATE,
    WS_EX_NOREDIRECTIONBITMAP, WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_EX_TRANSPARENT, WS_POPUP,
};
use windows::core::{HSTRING, PCWSTR, Result, w};
use windows_numerics::Vector2;

use crate::compositor::{make_brush, make_vertical_gradient};
use crate::graphics::{GlassSurface, GraphicsCore, best_ui_font_family};
use crate::win_util::{MonitorMetrics, set_window_click_through};

pub enum MenuBarAction {
    OpenSystemMenu,
    OpenSpotlight,
    ToggleControlCenter,
    FocusNotification(String),
    ToggleNativeTaskbar,
    ToggleDesktopIcons,
    ToggleWidget,
    ReloadConfig,
    OpenConfigDir,
    LockScreen,
    OpenSettings,
    Exit,
}

const MENU_SPOTLIGHT: usize = 2001;
const MENU_TASKBAR: usize = 2002;
const MENU_DESKTOP_ICONS: usize = 2003;
const MENU_WIDGET: usize = 2004;
const MENU_RELOAD: usize = 2005;
const MENU_CONFIG_DIR: usize = 2006;
const MENU_SETTINGS: usize = 2007;
const MENU_LOCK: usize = 2008;
const MENU_EXIT: usize = 2009;

thread_local! {
    static PENDING_CLICK: RefCell<Option<(isize, i32, i32)>> = const { RefCell::new(None) };
}

pub struct TopMenuBar {
    hwnd: HWND,
    surface: GlassSurface,
    bold_format: IDWriteTextFormat,
    regular_format: IDWriteTextFormat,
    right_format: IDWriteTextFormat,
    center_format: IDWriteTextFormat,
    monitor: MonitorMetrics,
    height_logical: f32,
    visibility_spring: Spring,
    fade_spring: Spring,
    revealed_over_max: bool,
    is_click_through: bool,
    visible_window: bool,
    active_app: String,
    last_minute_key: u32,
    last_rendered_app: String,
    last_desktop_hidden: bool,
    last_theme_light: bool,
    last_usb_count: usize,
    last_alert_text: String,
    spotlight_hit_x: (f32, f32),
    desktop_hit_x: (f32, f32),
    control_center_hit_x: (f32, f32),
    usb_hit_x: (f32, f32),
    notif_hit_x: (f32, f32),
    last_notif_key: Option<String>,
}

impl TopMenuBar {
    pub fn new(
        core: &GraphicsCore,
        hinstance: HINSTANCE,
        monitor: MonitorMetrics,
        config: &MenuBarConfig,
    ) -> Result<Self> {
        let class_name = w!("SilkDockMenuBarClass");
        let wc = WNDCLASSW {
            lpfnWndProc: Some(menubar_wnd_proc),
            hInstance: hinstance,
            lpszClassName: class_name,
            hCursor: unsafe { LoadCursorW(None, IDC_ARROW)? },
            ..Default::default()
        };
        unsafe {
            let _ = RegisterClassW(&wc);
        }

        let bar_h_phys = (config.height * monitor.scale).ceil().max(24.0) as i32;
        let hwnd = unsafe {
            CreateWindowExW(
                WS_EX_NOREDIRECTIONBITMAP
                    | WS_EX_LAYERED
                    | WS_EX_TOOLWINDOW
                    | WS_EX_NOACTIVATE
                    | WS_EX_TOPMOST
                    | WS_EX_TRANSPARENT,
                class_name,
                w!("SilkDock MenuBar"),
                WS_POPUP,
                monitor.left,
                monitor.top,
                monitor.width,
                bar_h_phys,
                None,
                None,
                Some(hinstance),
                None,
            )?
        };

        let surface = GlassSurface::new(
            core,
            hwnd,
            monitor.width as u32,
            bar_h_phys as u32,
            monitor.scale,
        )?;

        let bold_format =
            make_format(core, 12.5, DWRITE_FONT_WEIGHT_SEMI_BOLD, DWRITE_TEXT_ALIGNMENT_LEADING)?;
        let regular_format =
            make_format(core, 12.5, DWRITE_FONT_WEIGHT_MEDIUM, DWRITE_TEXT_ALIGNMENT_LEADING)?;
        let right_format =
            make_format(core, 12.0, DWRITE_FONT_WEIGHT_MEDIUM, DWRITE_TEXT_ALIGNMENT_TRAILING)?;
        let center_format =
            make_format(core, 11.5, DWRITE_FONT_WEIGHT_MEDIUM, DWRITE_TEXT_ALIGNMENT_CENTER)?;

        if config.enabled {
            unsafe {
                let _ = ShowWindow(hwnd, SW_SHOWNA);
            }
        }

        Ok(Self {
            hwnd,
            surface,
            bold_format,
            regular_format,
            right_format,
            center_format,
            monitor,
            height_logical: config.height,
            visibility_spring: Spring::new(if config.enabled { 1.0 } else { 0.0 }),
            fade_spring: Spring::new(1.0),
            revealed_over_max: false,
            is_click_through: true,
            visible_window: config.enabled,
            active_app: "桌面".to_string(),
            last_minute_key: u32::MAX,
            last_rendered_app: String::new(),
            last_desktop_hidden: false,
            last_theme_light: true,
            last_usb_count: usize::MAX,
            last_alert_text: String::new(),
            spotlight_hit_x: (0.0, 0.0),
            desktop_hit_x: (0.0, 0.0),
            control_center_hit_x: (0.0, 0.0),
            usb_hit_x: (0.0, 0.0),
            notif_hit_x: (0.0, 0.0),
            last_notif_key: None,
        })
    }

    pub fn resize(&mut self, monitor: MonitorMetrics, config: &MenuBarConfig) {
        self.monitor = monitor;
        self.height_logical = config.height;
        let bar_h_phys = (config.height * monitor.scale).ceil().max(24.0) as i32;
        unsafe {
            let _ = SetWindowPos(
                self.hwnd,
                Some(HWND_TOPMOST),
                monitor.left,
                monitor.top,
                monitor.width,
                bar_h_phys,
                SWP_NOACTIVATE
                    | if config.enabled {
                        SWP_SHOWWINDOW
                    } else {
                        Default::default()
                    },
            );
        }
        let _ = self
            .surface
            .resize(monitor.width as u32, bar_h_phys as u32, monitor.scale);
        self.last_minute_key = u32::MAX;
    }

    pub fn set_active_app(&mut self, app_name: String) {
        if !app_name.is_empty() && self.active_app != app_name {
            self.active_app = app_name;
        }
    }

    #[allow(clippy::too_many_arguments)]
    pub fn step_and_render(
        &mut self,
        dt: f32,
        config: &MenuBarConfig,
        palette: &DockPalette,
        in_fullscreen: bool,
        has_maximized: bool,
        cursor_phys: (i32, i32),
        desktop_icons_hidden: bool,
        usb_count: usize,
        active_alert: Option<(&str, &str, bool /* urgent_toast */)>,
        control_center_open: bool,
        force_redraw: bool,
    ) -> (bool /* animating */, Option<MenuBarAction>) {
        if !config.enabled {
            if self.visible_window {
                unsafe {
                    let _ = ShowWindow(self.hwnd, SW_HIDE);
                }
                self.visible_window = false;
            }
            return (false, None);
        } else if !self.visible_window {
            unsafe {
                let _ = ShowWindow(self.hwnd, SW_SHOWNA);
            }
            self.visible_window = true;
            self.last_minute_key = u32::MAX;
        }

        let bar_h = config.height;
        let bar_h_phys = (bar_h * self.monitor.scale).ceil().max(24.0) as i32;
        let in_mon_x = cursor_phys.0 >= self.monitor.left
            && cursor_phys.0 <= self.monitor.left + self.monitor.width;
        let at_top_edge =
            in_mon_x && cursor_phys.1 >= self.monitor.top && cursor_phys.1 <= self.monitor.top + 3;
        let inside_bar = in_mon_x
            && cursor_phys.1 >= self.monitor.top
            && cursor_phys.1 <= self.monitor.top + bar_h_phys;
        let inside_bar_keep = in_mon_x
            && cursor_phys.1 >= self.monitor.top
            && cursor_phys.1 <= self.monitor.top + bar_h_phys + 8;

        let target_vis = if in_fullscreen
            && config.hide_on_fullscreen
            && !at_top_edge
            && !(inside_bar && self.visibility_spring.value > 0.3)
        {
            0.0
        } else {
            1.0
        };
        self.visibility_spring.set_target(target_vis);
        let vis_anim = self
            .visibility_spring
            .step(dt, SpringParams::new(320.0, 30.0));

        let urgent_toast = active_alert.is_some_and(|(_, _, u)| u);
        if has_maximized && !in_fullscreen {
            if at_top_edge || control_center_open {
                self.revealed_over_max = true;
            } else if self.revealed_over_max && !inside_bar_keep && !control_center_open {
                self.revealed_over_max = false;
            }
            let target_fade = if self.revealed_over_max {
                1.0
            } else if urgent_toast {
                0.92
            } else {
                config.maximized_opacity
            };
            self.fade_spring.set_target(target_fade);
        } else {
            self.revealed_over_max = false;
            self.fade_spring.set_target(1.0);
        }
        let fade_anim = self.fade_spring.step(dt, SpringParams::new(300.0, 28.0));
        let animating = vis_anim || fade_anim;

        let cursor_lx = (cursor_phys.0 - self.monitor.left) as f32 / self.monitor.scale;
        let cursor_in_notif = active_alert.is_some()
            && inside_bar
            && cursor_lx >= self.notif_hit_x.0
            && cursor_lx <= self.notif_hit_x.1;

        // Keep top-right window caption buttons (`— □ ×`) 100% clickable while bar is faded over a maximized window.
        let want_interactive = self.visibility_spring.value > 0.35
            && inside_bar
            && (!has_maximized
                || self.revealed_over_max
                || (urgent_toast && cursor_in_notif));
        if want_interactive == self.is_click_through {
            self.is_click_through = !want_interactive;
            set_window_click_through(self.hwnd, self.is_click_through);
        }

        // Consume click only if directed to THIS monitor's menubar HWND.
        let my_hwnd = self.hwnd.0 as isize;
        let click = PENDING_CLICK.with(|cell| {
            let mut opt = cell.borrow_mut();
            if let Some((target_h, sx, sy)) = *opt
                && target_h == my_hwnd
            {
                *opt = None;
                return Some((sx, sy));
            }
            None
        });

        let mut action = None;
        if let Some((sx, sy)) = click {
            let lx = (sx - self.monitor.left) as f32 / self.monitor.scale;
            let ly = (sy - self.monitor.top) as f32 / self.monitor.scale;
            if ly >= 0.0 && ly <= bar_h && self.visibility_spring.value > 0.5 {
                if let Some(ref nkey) = self.last_notif_key
                    && lx >= self.notif_hit_x.0
                    && lx <= self.notif_hit_x.1
                {
                    action = Some(MenuBarAction::FocusNotification(nkey.clone()));
                } else if lx <= 42.0 {
                    action = Some(MenuBarAction::OpenSystemMenu);
                } else if (config.show_control_center
                    && lx >= self.control_center_hit_x.0
                    && lx <= self.control_center_hit_x.1)
                    || (config.show_usb_eject
                        && usb_count > 0
                        && lx >= self.usb_hit_x.0
                        && lx <= self.usb_hit_x.1)
                {
                    action = Some(MenuBarAction::ToggleControlCenter);
                } else if lx >= self.spotlight_hit_x.0 && lx <= self.spotlight_hit_x.1 {
                    action = Some(MenuBarAction::OpenSpotlight);
                } else if lx >= self.desktop_hit_x.0 && lx <= self.desktop_hit_x.1 {
                    action = Some(MenuBarAction::ToggleDesktopIcons);
                }
            }
        }

        let st = unsafe { GetLocalTime() };
        let minute_key = (st.wDay as u32) * 10000 + (st.wHour as u32) * 100 + st.wMinute as u32;
        let theme_is_light = palette.theme == dock_core::ResolvedTheme::Light;
        let alert_text = active_alert.map(|(_, t, _)| t).unwrap_or("");
        let dirty = force_redraw
            || animating
            || minute_key != self.last_minute_key
            || self.last_rendered_app != self.active_app
            || self.last_desktop_hidden != desktop_icons_hidden
            || self.last_theme_light != theme_is_light
            || self.last_usb_count != usb_count
            || self.last_alert_text != alert_text;

        if dirty {
            self.last_minute_key = minute_key;
            self.last_rendered_app = self.active_app.clone();
            self.last_desktop_hidden = desktop_icons_hidden;
            self.last_theme_light = theme_is_light;
            self.last_usb_count = usb_count;
            self.last_alert_text = alert_text.to_string();
            self.render(config, palette, st, desktop_icons_hidden, usb_count, active_alert);
        }

        (animating, action)
    }

    pub fn show_system_menu(
        &self,
        native_taskbar_hidden: bool,
        desktop_icons_hidden: bool,
        widget_enabled: bool,
    ) -> Option<MenuBarAction> {
        let menu = unsafe { CreatePopupMenu() }.ok()?;
        let tb_flags = MF_STRING | if native_taskbar_hidden { MF_CHECKED } else { MF_UNCHECKED };
        let di_flags = MF_STRING | if desktop_icons_hidden { MF_CHECKED } else { MF_UNCHECKED };
        let wg_flags = MF_STRING | if widget_enabled { MF_CHECKED } else { MF_UNCHECKED };

        unsafe {
            let _ = AppendMenuW(menu, MF_STRING, MENU_SPOTLIGHT, w!("Spotlight 搜索… (Alt+Space)"));
            let _ = AppendMenuW(menu, MF_SEPARATOR, 0, None);
            let _ = AppendMenuW(menu, tb_flags, MENU_TASKBAR, w!("隐藏 Windows 原生任务栏"));
            let _ = AppendMenuW(menu, di_flags, MENU_DESKTOP_ICONS, w!("隐藏桌面图标"));
            let _ = AppendMenuW(menu, wg_flags, MENU_WIDGET, w!("显示桌面时钟日历组件"));
            let _ = AppendMenuW(menu, MF_SEPARATOR, 0, None);
            let _ = AppendMenuW(menu, MF_STRING, MENU_CONFIG_DIR, w!("打开配置目录"));
            let _ = AppendMenuW(menu, MF_STRING, MENU_RELOAD, w!("重新加载配置 (config.toml)"));
            let _ = AppendMenuW(menu, MF_STRING, MENU_SETTINGS, w!("Windows 系统设置…"));
            let _ = AppendMenuW(menu, MF_SEPARATOR, 0, None);
            let _ = AppendMenuW(menu, MF_STRING, MENU_LOCK, w!("锁定屏幕"));
            let _ = AppendMenuW(menu, MF_STRING, MENU_EXIT, w!("退出 SilkDock"));

            let mut pt = POINT::default();
            let _ = GetCursorPos(&mut pt);
            let _ = SetForegroundWindow(self.hwnd);
            let cmd = TrackPopupMenu(
                menu,
                TPM_LEFTALIGN | TPM_TOPALIGN | TPM_NONOTIFY | TPM_RETURNCMD,
                self.monitor.left + 8,
                self.monitor.top + (self.height_logical * self.monitor.scale) as i32 + 2,
                Some(0),
                self.hwnd,
                None,
            );
            let _ = DestroyMenu(menu);
            let _ = pt;
            match cmd.0 as usize {
                MENU_SPOTLIGHT => Some(MenuBarAction::OpenSpotlight),
                MENU_TASKBAR => Some(MenuBarAction::ToggleNativeTaskbar),
                MENU_DESKTOP_ICONS => Some(MenuBarAction::ToggleDesktopIcons),
                MENU_WIDGET => Some(MenuBarAction::ToggleWidget),
                MENU_CONFIG_DIR => Some(MenuBarAction::OpenConfigDir),
                MENU_RELOAD => Some(MenuBarAction::ReloadConfig),
                MENU_SETTINGS => Some(MenuBarAction::OpenSettings),
                MENU_LOCK => Some(MenuBarAction::LockScreen),
                MENU_EXIT => Some(MenuBarAction::Exit),
                _ => None,
            }
        }
    }

    fn render(
        &mut self,
        config: &MenuBarConfig,
        palette: &DockPalette,
        st: windows::Win32::Foundation::SYSTEMTIME,
        desktop_icons_hidden: bool,
        usb_count: usize,
        active_alert: Option<(&str, &str, bool)>,
    ) {
        let vis = self.visibility_spring.value.clamp(0.0, 1.0);
        let fade = self.fade_spring.value.clamp(0.0, 1.0);
        let s = self.monitor.scale;
        let logical_w = self.monitor.width as f32 / s;
        let bar_h = config.height;
        let offset_y = -(1.0 - vis) * (bar_h + 2.0);

        let _ = self.surface.set_opacity((vis * fade).clamp(0.0, 1.0));
        let _ = self.surface.update_glass_rect(
            0.0,
            offset_y * s,
            logical_w * s,
            bar_h * s,
            0.0,
            palette.menubar_bg,
            vis,
        );

        self.surface.begin_draw();
        if vis > 0.02 && fade > 0.01 {
            let ctx = self.surface.d2d();
            let y0 = offset_y;
            let y1 = y0 + bar_h;

            if let Ok(border_brush) = make_brush(ctx, palette.menubar_border) {
                unsafe {
                    ctx.DrawLine(
                        Vector2 { x: 0.0, y: y1 - 0.5 },
                        Vector2 {
                            x: logical_w,
                            y: y1 - 0.5,
                        },
                        &border_brush,
                        1.0,
                        None,
                    );
                }
            }

            // Left: Glossy SilkDock orb.
            let orb_cx = 22.0;
            let orb_cy = y0 + bar_h * 0.5;
            if let Ok(orb_brush) = make_vertical_gradient(
                ctx,
                orb_cy - 7.5,
                orb_cy + 7.5,
                [0.24, 0.72, 1.0, 0.98],
                [0.10, 0.42, 0.92, 0.98],
            ) {
                let orb = D2D1_ELLIPSE {
                    point: Vector2 {
                        x: orb_cx,
                        y: orb_cy,
                    },
                    radiusX: 7.5,
                    radiusY: 7.5,
                };
                unsafe {
                    ctx.FillEllipse(&orb, &orb_brush);
                }
            }

            // Left: Active app name.
            if let Ok(text_brush) = make_brush(ctx, palette.menubar_text) {
                let app_wide: Vec<u16> = self.active_app.encode_utf16().collect();
                let app_rect = D2D_RECT_F {
                    left: 42.0,
                    top: y0,
                    right: 220.0,
                    bottom: y1,
                };
                unsafe {
                    ctx.DrawText(
                        &app_wide,
                        &self.bold_format,
                        &app_rect,
                        &text_brush,
                        D2D1_DRAW_TEXT_OPTIONS_CLIP,
                        DWRITE_MEASURING_MODE_NATURAL,
                    );
                }
            }
            if let Ok(muted_brush) = make_brush(ctx, palette.menubar_muted_text) {
                let tag: Vec<u16> = "窗口   编辑   视图".encode_utf16().collect();
                let tag_rect = D2D_RECT_F {
                    left: 162.0,
                    top: y0,
                    right: 340.0,
                    bottom: y1,
                };
                unsafe {
                    ctx.DrawText(
                        &tag,
                        &self.regular_format,
                        &tag_rect,
                        &muted_brush,
                        D2D1_DRAW_TEXT_OPTIONS_CLIP,
                        DWRITE_MEASURING_MODE_NATURAL,
                    );
                }
            }

            // Right-to-left status items.
            let mut right_x = logical_w - 14.0;
            let wk = weekday_zh_short(st.wYear, st.wMonth as u8, st.wDay as u8);
            let clock_str = format!(
                "{}月{}日 {} {:02}:{:02}",
                st.wMonth, st.wDay, wk, st.wHour, st.wMinute
            );
            let clock_w = 130.0;
            if let Ok(text_brush) = make_brush(ctx, palette.menubar_text) {
                let clock_wide: Vec<u16> = clock_str.encode_utf16().collect();
                let rect = D2D_RECT_F {
                    left: right_x - clock_w,
                    top: y0,
                    right: right_x,
                    bottom: y1,
                };
                unsafe {
                    ctx.DrawText(
                        &clock_wide,
                        &self.right_format,
                        &rect,
                        &text_brush,
                        D2D1_DRAW_TEXT_OPTIONS_CLIP,
                        DWRITE_MEASURING_MODE_NATURAL,
                    );
                }
            }
            right_x -= clock_w + 12.0;

            // Apple Control Center two-toggle icon.
            if config.show_control_center {
                let cc_w = 24.0;
                let cc_left = right_x - cc_w;
                self.control_center_hit_x = (cc_left - 2.0, right_x + 2.0);
                if let Ok(tb) = make_brush(ctx, palette.menubar_text) {
                    let mid_y = y0 + bar_h * 0.5;
                    for (dy, dot_left) in [(-3.6_f32, true), (3.6_f32, false)] {
                        let py = mid_y + dy;
                        let pill_rr = D2D1_ROUNDED_RECT {
                            rect: D2D_RECT_F {
                                left: cc_left + 3.0,
                                top: py - 2.6,
                                right: right_x - 3.0,
                                bottom: py + 2.6,
                            },
                            radiusX: 2.6,
                            radiusY: 2.6,
                        };
                        unsafe {
                            ctx.DrawRoundedRectangle(&pill_rr, &tb, 1.0, None);
                        }
                        let knob = D2D1_ELLIPSE {
                            point: Vector2 {
                                x: if dot_left {
                                    cc_left + 6.5
                                } else {
                                    right_x - 6.5
                                },
                                y: py,
                            },
                            radiusX: 2.2,
                            radiusY: 2.2,
                        };
                        unsafe {
                            ctx.FillEllipse(&knob, &tb);
                        }
                    }
                }
                right_x = cc_left - 12.0;
            } else {
                self.control_center_hit_x = (-10.0, -10.0);
            }

            // Optional Battery indicator.
            if config.show_battery {
                let mut sps = SYSTEM_POWER_STATUS::default();
                if unsafe { GetSystemPowerStatus(&mut sps) }.is_ok()
                    && (sps.BatteryFlag & 128) == 0
                    && sps.BatteryLifePercent <= 100
                {
                    let pct = sps.BatteryLifePercent;
                    let bat_str = format!("{pct}%");
                    let bat_text_w = 34.0;
                    if let Ok(text_brush) = make_brush(ctx, palette.menubar_text) {
                        let wide: Vec<u16> = bat_str.encode_utf16().collect();
                        let tr = D2D_RECT_F {
                            left: right_x - bat_text_w,
                            top: y0,
                            right: right_x,
                            bottom: y1,
                        };
                        unsafe {
                            ctx.DrawText(
                                &wide,
                                &self.right_format,
                                &tr,
                                &text_brush,
                                D2D1_DRAW_TEXT_OPTIONS_CLIP,
                                DWRITE_MEASURING_MODE_NATURAL,
                            );
                        }
                        let bw = 20.0;
                        let bh = 10.0;
                        let bx = right_x - bat_text_w - bw - 4.0;
                        let by = y0 + (bar_h - bh) * 0.5;
                        let outline = D2D1_ROUNDED_RECT {
                            rect: D2D_RECT_F {
                                left: bx,
                                top: by,
                                right: bx + bw,
                                bottom: by + bh,
                            },
                            radiusX: 2.5,
                            radiusY: 2.5,
                        };
                        unsafe {
                            ctx.DrawRoundedRectangle(&outline, &text_brush, 1.0, None);
                        }
                        let fill_color = if pct <= 20 {
                            [0.95, 0.25, 0.25, 0.95]
                        } else if sps.ACLineStatus == 1 {
                            [0.20, 0.78, 0.36, 0.95]
                        } else {
                            palette.menubar_text
                        };
                        if let Ok(fb) = make_brush(ctx, fill_color) {
                            let inner_w = ((bw - 4.0) * (pct as f32 / 100.0)).max(2.0);
                            let fill_rr = D2D1_ROUNDED_RECT {
                                rect: D2D_RECT_F {
                                    left: bx + 2.0,
                                    top: by + 2.0,
                                    right: bx + 2.0 + inner_w,
                                    bottom: by + bh - 2.0,
                                },
                                radiusX: 1.0,
                                radiusY: 1.0,
                            };
                            unsafe {
                                ctx.FillRoundedRectangle(&fill_rr, &fb);
                            }
                        }
                        right_x = bx - 12.0;
                    }
                }
            }

            // Dynamic USB eject indicator (appears automatically when a USB drive is mounted).
            if config.show_usb_eject && usb_count > 0 {
                let usb_w = 34.0;
                let usb_left = right_x - usb_w;
                self.usb_hit_x = (usb_left - 2.0, right_x + 2.0);
                if let Ok(pb) = make_brush(ctx, [0.08, 0.46, 0.98, 0.22]) {
                    let rr = D2D1_ROUNDED_RECT {
                        rect: D2D_RECT_F {
                            left: usb_left,
                            top: y0 + 5.0,
                            right: right_x,
                            bottom: y1 - 5.0,
                        },
                        radiusX: 5.0,
                        radiusY: 5.0,
                    };
                    unsafe {
                        ctx.FillRoundedRectangle(&rr, &pb);
                    }
                }
                if let Ok(tb) = make_brush(ctx, palette.menubar_text) {
                    let label = format!("⏏{usb_count}");
                    let wide: Vec<u16> = label.encode_utf16().collect();
                    let r = D2D_RECT_F {
                        left: usb_left,
                        top: y0,
                        right: right_x,
                        bottom: y1,
                    };
                    unsafe {
                        ctx.DrawText(
                            &wide,
                            &self.center_format,
                            &r,
                            &tb,
                            D2D1_DRAW_TEXT_OPTIONS_CLIP,
                            DWRITE_MEASURING_MODE_NATURAL,
                        );
                    }
                }
                right_x = usb_left - 10.0;
            } else {
                self.usb_hit_x = (-10.0, -10.0);
            }

            // Desktop icons quick toggle pill.
            let desk_w = 42.0;
            let desk_left = right_x - desk_w;
            self.desktop_hit_x = (desk_left, right_x);
            let pill_bg = if desktop_icons_hidden {
                [0.16, 0.52, 0.98, 0.28]
            } else {
                [0.5, 0.5, 0.5, 0.12]
            };
            if let Ok(pb) = make_brush(ctx, pill_bg) {
                let rr = D2D1_ROUNDED_RECT {
                    rect: D2D_RECT_F {
                        left: desk_left,
                        top: y0 + 5.0,
                        right: right_x,
                        bottom: y1 - 5.0,
                    },
                    radiusX: 5.0,
                    radiusY: 5.0,
                };
                unsafe {
                    ctx.FillRoundedRectangle(&rr, &pb);
                }
            }
            if let Ok(tb) = make_brush(ctx, palette.menubar_text) {
                let wide: Vec<u16> = if desktop_icons_hidden { "隐桌" } else { "桌面" }
                    .encode_utf16()
                    .collect();
                let r = D2D_RECT_F {
                    left: desk_left,
                    top: y0,
                    right: right_x,
                    bottom: y1,
                };
                unsafe {
                    ctx.DrawText(
                        &wide,
                        &self.center_format,
                        &r,
                        &tb,
                        D2D1_DRAW_TEXT_OPTIONS_CLIP,
                        DWRITE_MEASURING_MODE_NATURAL,
                    );
                }
            }
            right_x = desk_left - 10.0;

            // Spotlight magnifying glass button.
            let spot_w = 24.0;
            let spot_left = right_x - spot_w;
            self.spotlight_hit_x = (spot_left - 2.0, right_x + 2.0);
            if let Ok(tb) = make_brush(ctx, palette.menubar_text) {
                let cx = spot_left + spot_w * 0.5 - 1.0;
                let cy = y0 + bar_h * 0.5 - 1.0;
                let lens = D2D1_ELLIPSE {
                    point: Vector2 { x: cx, y: cy },
                    radiusX: 4.8,
                    radiusY: 4.8,
                };
                unsafe {
                    ctx.DrawEllipse(&lens, &tb, 1.4, None);
                    ctx.DrawLine(
                        Vector2 {
                            x: cx + 3.5,
                            y: cy + 3.5,
                        },
                        Vector2 {
                            x: cx + 6.8,
                            y: cy + 6.8,
                        },
                        &tb,
                        1.5,
                        None,
                    );
                }
            }
            right_x = spot_left - 12.0;

            // Crimson QQ / WeChat / IM unread notification pill.
            if let Some((nkey, label, _urgent)) = active_alert {
                let approx_w = (label.chars().count() as f32 * 10.5 + 30.0).clamp(78.0, 178.0);
                let nleft = (right_x - approx_w).max(350.0);
                if right_x - nleft >= 64.0 {
                    self.notif_hit_x = (nleft, right_x);
                    self.last_notif_key = Some(nkey.to_string());
                    let rr = D2D1_ROUNDED_RECT {
                        rect: D2D_RECT_F {
                            left: nleft,
                            top: y0 + 4.0,
                            right: right_x,
                            bottom: y1 - 4.0,
                        },
                        radiusX: 9.0,
                        radiusY: 9.0,
                    };
                    if let Ok(nb) = make_brush(ctx, [1.0, 0.23, 0.19, 0.22]) {
                        unsafe {
                            ctx.FillRoundedRectangle(&rr, &nb);
                        }
                    }
                    if let Ok(nr) = make_brush(ctx, [1.0, 0.23, 0.19, 0.45]) {
                        unsafe {
                            ctx.DrawRoundedRectangle(&rr, &nr, 0.8, None);
                        }
                    }
                    if let Ok(dot) = make_brush(ctx, [1.0, 0.23, 0.19, 0.98]) {
                        let el = D2D1_ELLIPSE {
                            point: Vector2 {
                                x: nleft + 11.0,
                                y: y0 + bar_h * 0.5,
                            },
                            radiusX: 3.4,
                            radiusY: 3.4,
                        };
                        unsafe {
                            ctx.FillEllipse(&el, &dot);
                        }
                    }
                    if let Ok(tb) = make_brush(ctx, palette.menubar_text) {
                        let wide: Vec<u16> = label.encode_utf16().collect();
                        let tr = D2D_RECT_F {
                            left: nleft + 18.0,
                            top: y0,
                            right: right_x - 6.0,
                            bottom: y1,
                        };
                        unsafe {
                            ctx.DrawText(
                                &wide,
                                &self.center_format,
                                &tr,
                                &tb,
                                D2D1_DRAW_TEXT_OPTIONS_CLIP,
                                DWRITE_MEASURING_MODE_NATURAL,
                            );
                        }
                    }
                } else {
                    self.notif_hit_x = (-10.0, -10.0);
                    self.last_notif_key = None;
                }
            } else {
                self.notif_hit_x = (-10.0, -10.0);
                self.last_notif_key = None;
            }
        }
        let _ = self.surface.end_draw_and_present();
    }
}

impl Drop for TopMenuBar {
    fn drop(&mut self) {
        if !self.hwnd.is_invalid() {
            unsafe {
                let _ = DestroyWindow(self.hwnd);
            }
        }
    }
}

fn make_format(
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

unsafe extern "system" fn menubar_wnd_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    if msg == WM_LBUTTONDOWN {
        let mut pt = POINT::default();
        if unsafe { GetCursorPos(&mut pt) }.is_ok() {
            PENDING_CLICK.with(|c| *c.borrow_mut() = Some((hwnd.0 as isize, pt.x, pt.y)));
        }
        return LRESULT(0);
    }
    unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) }
}
