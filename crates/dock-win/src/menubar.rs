use std::cell::RefCell;

use dock_core::{
    DockPalette, MenuBarConfig, MenuBarPosition, RectF, Spring, SpringParams, weekday_zh_short,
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
use windows::Win32::System::Power::{GetSystemPowerStatus, SYSTEM_POWER_STATUS};
use windows::Win32::System::SystemInformation::GetLocalTime;
use windows::Win32::UI::WindowsAndMessaging::{
    AppendMenuW, CreatePopupMenu, CreateWindowExW, DefWindowProcW, DestroyMenu, DestroyWindow,
    GetCursorPos, HWND_TOPMOST, IDC_ARROW, LoadCursorW, MF_CHECKED, MF_SEPARATOR, MF_STRING,
    MF_UNCHECKED, RegisterClassW, SW_HIDE, SW_SHOWNA, SWP_NOACTIVATE, SWP_SHOWWINDOW,
    SetForegroundWindow, SetWindowPos, ShowWindow, TPM_LEFTALIGN, TPM_NONOTIFY, TPM_RETURNCMD,
    TPM_RIGHTALIGN, TPM_TOPALIGN, TrackPopupMenu, WM_LBUTTONDOWN, WNDCLASSW, WS_EX_LAYERED,
    WS_EX_NOACTIVATE, WS_EX_NOREDIRECTIONBITMAP, WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_EX_TRANSPARENT,
    WS_POPUP,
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
    TogglePosition,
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
const MENU_TOGGLE_POS: usize = 2010;
const MENU_RELOAD: usize = 2005;
const MENU_CONFIG_DIR: usize = 2006;
const MENU_SETTINGS: usize = 2007;
const MENU_LOCK: usize = 2008;
const MENU_EXIT: usize = 2009;

const RIGHT_MARGIN_X: f32 = 6.0;
const RIGHT_PAD_LEFT: f32 = 8.0;
const RIGHT_PAD_Y: f32 = 8.0;
const RIGHT_RADIUS: f32 = 18.0;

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
    clock_big_format: IDWriteTextFormat,
    clock_small_format: IDWriteTextFormat,
    monitor: MonitorMetrics,
    position: MenuBarPosition,
    side_width_logical: f32,
    height_logical: f32,
    win_origin_phys: (i32, i32),
    win_size_phys: (i32, i32),
    capsule_local: RectF,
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
    orb_hit: RectF,
    spotlight_hit: RectF,
    desktop_hit: RectF,
    cc_hit: RectF,
    usb_hit: RectF,
    notif_hit: RectF,
    last_notif_key: Option<String>,
}

fn empty_rect() -> RectF {
    RectF::new(-10.0, -10.0, 0.0, 0.0)
}

/// Computes `(x_phys, y_phys, w_phys, h_phys, capsule_rect_local)`.
fn compute_bar_window_rect(
    monitor: MonitorMetrics,
    config: &MenuBarConfig,
) -> (i32, i32, i32, i32, RectF) {
    let s = monitor.scale.max(0.5);
    match config.position {
        MenuBarPosition::Right => {
            let bar_w = config.side_width.clamp(36.0, 64.0);
            let mon_lh = monitor.height as f32 / s;
            let capsule_h = 430.0_f32.min((mon_lh - 160.0).max(280.0));
            let win_lw = bar_w + RIGHT_MARGIN_X + RIGHT_PAD_LEFT;
            let win_lh = capsule_h + RIGHT_PAD_Y * 2.0;
            let w_px = (win_lw * s).ceil() as i32;
            let h_px = (win_lh * s).ceil() as i32;
            let x = monitor.left + monitor.width - w_px;
            let y = monitor.top + (monitor.height - h_px) / 2;
            let cap = RectF::new(RIGHT_PAD_LEFT, RIGHT_PAD_Y, bar_w, capsule_h);
            (x, y, w_px, h_px, cap)
        }
        MenuBarPosition::Top => {
            let bar_h = config.height.clamp(22.0, 44.0);
            let bar_h_phys = (bar_h * s).ceil().max(24.0) as i32;
            let cap = RectF::new(0.0, 0.0, monitor.width as f32 / s, bar_h);
            (monitor.left, monitor.top, monitor.width, bar_h_phys, cap)
        }
    }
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

        let (wx, wy, ww, wh, capsule_local) = compute_bar_window_rect(monitor, config);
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
                wx,
                wy,
                ww,
                wh,
                None,
                None,
                Some(hinstance),
                None,
            )?
        };

        let surface = GlassSurface::new(core, hwnd, ww as u32, wh as u32, monitor.scale)?;

        let bold_format =
            make_format(core, 12.5, DWRITE_FONT_WEIGHT_SEMI_BOLD, DWRITE_TEXT_ALIGNMENT_LEADING)?;
        let regular_format =
            make_format(core, 12.5, DWRITE_FONT_WEIGHT_MEDIUM, DWRITE_TEXT_ALIGNMENT_LEADING)?;
        let right_format =
            make_format(core, 12.0, DWRITE_FONT_WEIGHT_MEDIUM, DWRITE_TEXT_ALIGNMENT_TRAILING)?;
        let center_format =
            make_format(core, 11.0, DWRITE_FONT_WEIGHT_MEDIUM, DWRITE_TEXT_ALIGNMENT_CENTER)?;
        let clock_big_format =
            make_format(core, 13.5, DWRITE_FONT_WEIGHT_BOLD, DWRITE_TEXT_ALIGNMENT_CENTER)?;
        let clock_small_format =
            make_format(core, 9.5, DWRITE_FONT_WEIGHT_MEDIUM, DWRITE_TEXT_ALIGNMENT_CENTER)?;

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
            clock_big_format,
            clock_small_format,
            monitor,
            position: config.position,
            side_width_logical: config.side_width,
            height_logical: config.height,
            win_origin_phys: (wx, wy),
            win_size_phys: (ww, wh),
            capsule_local,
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
            orb_hit: empty_rect(),
            spotlight_hit: empty_rect(),
            desktop_hit: empty_rect(),
            cc_hit: empty_rect(),
            usb_hit: empty_rect(),
            notif_hit: empty_rect(),
            last_notif_key: None,
        })
    }

    pub fn resize(&mut self, monitor: MonitorMetrics, config: &MenuBarConfig) {
        self.monitor = monitor;
        self.position = config.position;
        self.side_width_logical = config.side_width;
        self.height_logical = config.height;
        let (wx, wy, ww, wh, capsule_local) = compute_bar_window_rect(monitor, config);
        self.win_origin_phys = (wx, wy);
        self.win_size_phys = (ww, wh);
        self.capsule_local = capsule_local;
        unsafe {
            let _ = SetWindowPos(
                self.hwnd,
                Some(HWND_TOPMOST),
                wx,
                wy,
                ww,
                wh,
                SWP_NOACTIVATE
                    | if config.enabled {
                        SWP_SHOWWINDOW
                    } else {
                        Default::default()
                    },
            );
        }
        let _ = self.surface.resize(ww as u32, wh as u32, monitor.scale);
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
        if config.position != self.position
            || (config.side_width - self.side_width_logical).abs() > 0.5
            || (config.height - self.height_logical).abs() > 0.5
        {
            self.resize(self.monitor, config);
        }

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

        let s = self.monitor.scale.max(0.5);
        let (at_edge, inside_bar, inside_bar_keep) = match self.position {
            MenuBarPosition::Right => {
                let (wx, wy) = self.win_origin_phys;
                let (ww, wh) = self.win_size_phys;
                let cap_left = wx + (self.capsule_local.x * s) as i32;
                let cap_right = cap_left + (self.capsule_local.w * s) as i32;
                let cap_top = wy + (self.capsule_local.y * s) as i32;
                let cap_bottom = cap_top + (self.capsule_local.h * s) as i32;
                let in_y = cursor_phys.1 >= wy && cursor_phys.1 <= wy + wh;
                let edge = in_y && cursor_phys.0 >= self.monitor.left + self.monitor.width - 4;
                let inside = cursor_phys.0 >= cap_left
                    && cursor_phys.0 <= wx + ww
                    && cursor_phys.1 >= cap_top
                    && cursor_phys.1 <= cap_bottom;
                let keep = cursor_phys.0 >= cap_left - 14
                    && cursor_phys.0 <= cap_right + 10
                    && cursor_phys.1 >= cap_top - 12
                    && cursor_phys.1 <= cap_bottom + 12;
                (edge, inside, keep)
            }
            MenuBarPosition::Top => {
                let bar_h_phys = (config.height * s).ceil().max(24.0) as i32;
                let in_mon_x = cursor_phys.0 >= self.monitor.left
                    && cursor_phys.0 <= self.monitor.left + self.monitor.width;
                let edge = in_mon_x
                    && cursor_phys.1 >= self.monitor.top
                    && cursor_phys.1 <= self.monitor.top + 3;
                let inside = in_mon_x
                    && cursor_phys.1 >= self.monitor.top
                    && cursor_phys.1 <= self.monitor.top + bar_h_phys;
                let keep = in_mon_x
                    && cursor_phys.1 >= self.monitor.top
                    && cursor_phys.1 <= self.monitor.top + bar_h_phys + 8;
                (edge, inside, keep)
            }
        };

        let target_vis = if in_fullscreen
            && config.hide_on_fullscreen
            && !at_edge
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
            if at_edge || control_center_open {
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

        let cursor_lx = (cursor_phys.0 - self.win_origin_phys.0) as f32 / s;
        let cursor_ly = (cursor_phys.1 - self.win_origin_phys.1) as f32 / s;
        let cursor_in_notif = active_alert.is_some()
            && inside_bar
            && self.notif_hit.contains(cursor_lx, cursor_ly);

        // Keep maximized caption buttons & scrollbars clickable while faded.
        let want_interactive = self.visibility_spring.value > 0.35
            && inside_bar
            && (!has_maximized
                || self.revealed_over_max
                || (urgent_toast && cursor_in_notif));
        if want_interactive == self.is_click_through {
            self.is_click_through = !want_interactive;
            set_window_click_through(self.hwnd, self.is_click_through);
        }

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
        if let Some((sx, sy)) = click
            && self.visibility_spring.value > 0.5
        {
            let lx = (sx - self.win_origin_phys.0) as f32 / s;
            let ly = (sy - self.win_origin_phys.1) as f32 / s;
            if let Some(ref nkey) = self.last_notif_key
                && self.notif_hit.contains(lx, ly)
            {
                action = Some(MenuBarAction::FocusNotification(nkey.clone()));
            } else if self.orb_hit.contains(lx, ly) {
                action = Some(MenuBarAction::OpenSystemMenu);
            } else if (config.show_control_center && self.cc_hit.contains(lx, ly))
                || (config.show_usb_eject && usb_count > 0 && self.usb_hit.contains(lx, ly))
            {
                action = Some(MenuBarAction::ToggleControlCenter);
            } else if self.spotlight_hit.contains(lx, ly) {
                action = Some(MenuBarAction::OpenSpotlight);
            } else if self.desktop_hit.contains(lx, ly) {
                action = Some(MenuBarAction::ToggleDesktopIcons);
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
            match self.position {
                MenuBarPosition::Right => self.render_right_capsule(
                    config,
                    palette,
                    st,
                    desktop_icons_hidden,
                    usb_count,
                    active_alert,
                ),
                MenuBarPosition::Top => self.render_top_bar(
                    config,
                    palette,
                    st,
                    desktop_icons_hidden,
                    usb_count,
                    active_alert,
                ),
            }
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
        let pos_label = match self.position {
            MenuBarPosition::Right => w!("切换状态栏位置（当前：右侧）"),
            MenuBarPosition::Top => w!("切换状态栏位置（当前：顶部）"),
        };

        unsafe {
            let _ = AppendMenuW(menu, MF_STRING, MENU_SPOTLIGHT, w!("Spotlight 搜索… (Alt+Space)"));
            let _ = AppendMenuW(menu, MF_SEPARATOR, 0, None);
            let _ = AppendMenuW(menu, tb_flags, MENU_TASKBAR, w!("隐藏 Windows 原生任务栏"));
            let _ = AppendMenuW(menu, di_flags, MENU_DESKTOP_ICONS, w!("隐藏桌面图标"));
            let _ = AppendMenuW(menu, wg_flags, MENU_WIDGET, w!("显示桌面时钟日历组件"));
            let _ = AppendMenuW(menu, MF_STRING, MENU_TOGGLE_POS, pos_label);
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
            let s = self.monitor.scale.max(0.5);
            let (flags, ax, ay) = match self.position {
                MenuBarPosition::Right => (
                    TPM_RIGHTALIGN | TPM_TOPALIGN | TPM_NONOTIFY | TPM_RETURNCMD,
                    self.win_origin_phys.0 - 4,
                    self.win_origin_phys.1 + (10.0 * s) as i32,
                ),
                MenuBarPosition::Top => (
                    TPM_LEFTALIGN | TPM_TOPALIGN | TPM_NONOTIFY | TPM_RETURNCMD,
                    self.monitor.left + 8,
                    self.monitor.top + (self.height_logical * s) as i32 + 2,
                ),
            };
            let cmd = TrackPopupMenu(menu, flags, ax, ay, Some(0), self.hwnd, None);
            let _ = DestroyMenu(menu);
            let _ = pt;
            match cmd.0 as usize {
                MENU_SPOTLIGHT => Some(MenuBarAction::OpenSpotlight),
                MENU_TASKBAR => Some(MenuBarAction::ToggleNativeTaskbar),
                MENU_DESKTOP_ICONS => Some(MenuBarAction::ToggleDesktopIcons),
                MENU_WIDGET => Some(MenuBarAction::ToggleWidget),
                MENU_TOGGLE_POS => Some(MenuBarAction::TogglePosition),
                MENU_CONFIG_DIR => Some(MenuBarAction::OpenConfigDir),
                MENU_RELOAD => Some(MenuBarAction::ReloadConfig),
                MENU_SETTINGS => Some(MenuBarAction::OpenSettings),
                MENU_LOCK => Some(MenuBarAction::LockScreen),
                MENU_EXIT => Some(MenuBarAction::Exit),
                _ => None,
            }
        }
    }

    fn render_right_capsule(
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
        let s = self.monitor.scale.max(0.5);
        let cap = self.capsule_local;
        let slide_x = (1.0 - vis) * (cap.w + RIGHT_MARGIN_X + 6.0);
        let x0 = cap.x + slide_x;
        let y0 = cap.y;
        let x1 = x0 + cap.w;
        let y1 = y0 + cap.h;
        let cx = (x0 + x1) * 0.5;

        let _ = self.surface.set_opacity((vis * fade).clamp(0.0, 1.0));
        let _ = self.surface.update_glass_rect(
            x0 * s,
            y0 * s,
            cap.w * s,
            cap.h * s,
            RIGHT_RADIUS * s,
            palette.menubar_bg,
            vis,
        );

        self.surface.begin_draw();
        if vis > 0.02 && fade > 0.01 {
            let ctx = self.surface.d2d();
            let is_light = palette.theme == dock_core::ResolvedTheme::Light;
            let capsule_rr = D2D1_ROUNDED_RECT {
                rect: D2D_RECT_F {
                    left: x0 + 0.5,
                    top: y0 + 0.5,
                    right: x1 - 0.5,
                    bottom: y1 - 0.5,
                },
                radiusX: RIGHT_RADIUS,
                radiusY: RIGHT_RADIUS,
            };
            if let Ok(border_brush) = make_brush(ctx, palette.menubar_border) {
                unsafe {
                    ctx.DrawRoundedRectangle(&capsule_rr, &border_brush, 1.0, None);
                }
            }
            if let Ok(spec) = make_vertical_gradient(
                ctx,
                y0,
                y0 + 36.0,
                [1.0, 1.0, 1.0, if is_light { 0.42 } else { 0.14 }],
                [1.0, 1.0, 1.0, 0.0],
            ) {
                let srr = D2D1_ROUNDED_RECT {
                    rect: D2D_RECT_F {
                        left: x0 + 1.0,
                        top: y0 + 1.0,
                        right: x1 - 1.0,
                        bottom: y0 + 38.0,
                    },
                    radiusX: RIGHT_RADIUS,
                    radiusY: RIGHT_RADIUS,
                };
                unsafe {
                    ctx.FillRoundedRectangle(&srr, &spec);
                }
            }

            let mut cy = y0 + 24.0;
            // 1. Glossy SilkDock Orb.
            self.orb_hit = RectF::new(cap.x, cy - 16.0, cap.w, 32.0);
            if let Ok(orb_brush) = make_vertical_gradient(
                ctx,
                cy - 8.5,
                cy + 8.5,
                [0.24, 0.72, 1.0, 0.98],
                [0.10, 0.42, 0.92, 0.98],
            ) {
                let orb = D2D1_ELLIPSE {
                    point: Vector2 { x: cx, y: cy },
                    radiusX: 8.5,
                    radiusY: 8.5,
                };
                unsafe {
                    ctx.FillEllipse(&orb, &orb_brush);
                }
            }
            if let Ok(dot) = make_brush(ctx, [1.0, 1.0, 1.0, 0.65]) {
                let hi = D2D1_ELLIPSE {
                    point: Vector2 {
                        x: cx - 2.6,
                        y: cy - 3.0,
                    },
                    radiusX: 2.2,
                    radiusY: 1.5,
                };
                unsafe {
                    ctx.FillEllipse(&hi, &dot);
                }
            }
            cy += 22.0;

            // Subtle divider.
            draw_h_divider(ctx, x0 + 9.0, x1 - 9.0, cy, is_light);
            cy += 20.0;

            // 2. Control Center two-toggle icon.
            if config.show_control_center {
                self.cc_hit = RectF::new(cap.x, cy - 15.0, cap.w, 30.0);
                if let Ok(tb) = make_brush(ctx, palette.menubar_text) {
                    for (dy, dot_left) in [(-3.8_f32, true), (3.8_f32, false)] {
                        let py = cy + dy;
                        let pill_rr = D2D1_ROUNDED_RECT {
                            rect: D2D_RECT_F {
                                left: cx - 9.5,
                                top: py - 2.7,
                                right: cx + 9.5,
                                bottom: py + 2.7,
                            },
                            radiusX: 2.7,
                            radiusY: 2.7,
                        };
                        unsafe {
                            ctx.DrawRoundedRectangle(&pill_rr, &tb, 1.0, None);
                        }
                        let knob = D2D1_ELLIPSE {
                            point: Vector2 {
                                x: if dot_left { cx - 5.8 } else { cx + 5.8 },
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
                cy += 34.0;
            } else {
                self.cc_hit = empty_rect();
            }

            // 3. Spotlight magnifying glass.
            self.spotlight_hit = RectF::new(cap.x, cy - 15.0, cap.w, 30.0);
            if let Ok(tb) = make_brush(ctx, palette.menubar_text) {
                let lx = cx - 1.2;
                let ly = cy - 1.2;
                let lens = D2D1_ELLIPSE {
                    point: Vector2 { x: lx, y: ly },
                    radiusX: 5.2,
                    radiusY: 5.2,
                };
                unsafe {
                    ctx.DrawEllipse(&lens, &tb, 1.4, None);
                    ctx.DrawLine(
                        Vector2 {
                            x: lx + 3.8,
                            y: ly + 3.8,
                        },
                        Vector2 {
                            x: lx + 7.4,
                            y: ly + 7.4,
                        },
                        &tb,
                        1.55,
                        None,
                    );
                }
            }
            cy += 32.0;

            // 4. Desktop icons toggle pill.
            self.desktop_hit = RectF::new(cap.x + 5.0, cy - 12.0, cap.w - 10.0, 24.0);
            let desk_bg = if desktop_icons_hidden {
                [0.16, 0.52, 0.98, 0.30]
            } else {
                [0.5, 0.5, 0.5, 0.14]
            };
            if let Ok(pb) = make_brush(ctx, desk_bg) {
                let rr = D2D1_ROUNDED_RECT {
                    rect: D2D_RECT_F {
                        left: x0 + 6.0,
                        top: cy - 11.0,
                        right: x1 - 6.0,
                        bottom: cy + 11.0,
                    },
                    radiusX: 7.0,
                    radiusY: 7.0,
                };
                unsafe {
                    ctx.FillRoundedRectangle(&rr, &pb);
                }
            }
            if let Ok(tb) = make_brush(ctx, palette.menubar_text) {
                let wide: Vec<u16> = if desktop_icons_hidden { "隐" } else { "桌" }
                    .encode_utf16()
                    .collect();
                let tr = D2D_RECT_F {
                    left: x0 + 6.0,
                    top: cy - 11.0,
                    right: x1 - 6.0,
                    bottom: cy + 11.0,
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
            cy += 30.0;

            // 5. Dynamic USB eject blue pill.
            if config.show_usb_eject && usb_count > 0 {
                self.usb_hit = RectF::new(cap.x + 5.0, cy - 12.0, cap.w - 10.0, 24.0);
                if let Ok(pb) = make_brush(ctx, [0.08, 0.46, 0.98, 0.24]) {
                    let rr = D2D1_ROUNDED_RECT {
                        rect: D2D_RECT_F {
                            left: x0 + 6.0,
                            top: cy - 11.0,
                            right: x1 - 6.0,
                            bottom: cy + 11.0,
                        },
                        radiusX: 7.0,
                        radiusY: 7.0,
                    };
                    unsafe {
                        ctx.FillRoundedRectangle(&rr, &pb);
                    }
                }
                if let Ok(tb) = make_brush(ctx, palette.menubar_text) {
                    let label = format!("⏏{usb_count}");
                    let wide: Vec<u16> = label.encode_utf16().collect();
                    let tr = D2D_RECT_F {
                        left: x0 + 4.0,
                        top: cy - 11.0,
                        right: x1 - 4.0,
                        bottom: cy + 11.0,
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
                cy += 30.0;
            } else {
                self.usb_hit = empty_rect();
            }

            // 6. Dynamic crimson QQ / WeChat unread notification dot + badge.
            if let Some((nkey, label, _urgent)) = active_alert {
                self.notif_hit = RectF::new(cap.x + 4.0, cy - 14.0, cap.w - 8.0, 28.0);
                self.last_notif_key = Some(nkey.to_string());
                let badge_rr = D2D1_ROUNDED_RECT {
                    rect: D2D_RECT_F {
                        left: x0 + 6.0,
                        top: cy - 12.0,
                        right: x1 - 6.0,
                        bottom: cy + 12.0,
                    },
                    radiusX: 10.0,
                    radiusY: 10.0,
                };
                if let Ok(nb) = make_brush(ctx, [1.0, 0.23, 0.19, 0.22]) {
                    unsafe {
                        ctx.FillRoundedRectangle(&badge_rr, &nb);
                    }
                }
                if let Ok(nr) = make_brush(ctx, [1.0, 0.23, 0.19, 0.50]) {
                    unsafe {
                        ctx.DrawRoundedRectangle(&badge_rr, &nr, 0.85, None);
                    }
                }
                if let Ok(dot) = make_brush(ctx, [1.0, 0.23, 0.19, 0.98]) {
                    let el = D2D1_ELLIPSE {
                        point: Vector2 {
                            x: cx - 7.5,
                            y: cy,
                        },
                        radiusX: 3.0,
                        radiusY: 3.0,
                    };
                    unsafe {
                        ctx.FillEllipse(&el, &dot);
                    }
                }
                let short_badge = extract_compact_badge(label);
                if let Ok(tb) = make_brush(ctx, palette.menubar_text) {
                    let wide: Vec<u16> = short_badge.encode_utf16().collect();
                    let tr = D2D_RECT_F {
                        left: cx - 3.0,
                        top: cy - 12.0,
                        right: x1 - 6.0,
                        bottom: cy + 12.0,
                    };
                    unsafe {
                        ctx.DrawText(
                            &wide,
                            &self.clock_small_format,
                            &tr,
                            &tb,
                            D2D1_DRAW_TEXT_OPTIONS_CLIP,
                            DWRITE_MEASURING_MODE_NATURAL,
                        );
                    }
                }
            } else {
                self.notif_hit = empty_rect();
                self.last_notif_key = None;
            }

            // Bottom anchored section: Battery + Stacked Vertical Apple Clock.
            let mut by = y1 - 16.0;
            let wk = weekday_zh_short(st.wYear, st.wMonth as u8, st.wDay as u8);
            let date_str = format!("{}/{}", st.wMonth, st.wDay);
            if let Ok(mb) = make_brush(ctx, palette.menubar_muted_text) {
                let wk_w: Vec<u16> = wk.encode_utf16().collect();
                let wr = D2D_RECT_F {
                    left: x0,
                    top: by - 12.0,
                    right: x1,
                    bottom: by + 2.0,
                };
                unsafe {
                    ctx.DrawText(
                        &wk_w,
                        &self.clock_small_format,
                        &wr,
                        &mb,
                        D2D1_DRAW_TEXT_OPTIONS_CLIP,
                        DWRITE_MEASURING_MODE_NATURAL,
                    );
                }
                by -= 13.0;
                let dt_w: Vec<u16> = date_str.encode_utf16().collect();
                let dr = D2D_RECT_F {
                    left: x0,
                    top: by - 12.0,
                    right: x1,
                    bottom: by + 2.0,
                };
                unsafe {
                    ctx.DrawText(
                        &dt_w,
                        &self.clock_small_format,
                        &dr,
                        &mb,
                        D2D1_DRAW_TEXT_OPTIONS_CLIP,
                        DWRITE_MEASURING_MODE_NATURAL,
                    );
                }
                by -= 16.0;
            }

            if let Ok(tb) = make_brush(ctx, palette.menubar_text) {
                let mm_str = format!("{:02}", st.wMinute);
                let mm_w: Vec<u16> = mm_str.encode_utf16().collect();
                let mr = D2D_RECT_F {
                    left: x0,
                    top: by - 16.0,
                    right: x1,
                    bottom: by + 2.0,
                };
                unsafe {
                    ctx.DrawText(
                        &mm_w,
                        &self.clock_big_format,
                        &mr,
                        &tb,
                        D2D1_DRAW_TEXT_OPTIONS_CLIP,
                        DWRITE_MEASURING_MODE_NATURAL,
                    );
                }
                by -= 16.0;
                let hh_str = format!("{:02}", st.wHour);
                let hh_w: Vec<u16> = hh_str.encode_utf16().collect();
                let hr = D2D_RECT_F {
                    left: x0,
                    top: by - 16.0,
                    right: x1,
                    bottom: by + 2.0,
                };
                unsafe {
                    ctx.DrawText(
                        &hh_w,
                        &self.clock_big_format,
                        &hr,
                        &tb,
                        D2D1_DRAW_TEXT_OPTIONS_CLIP,
                        DWRITE_MEASURING_MODE_NATURAL,
                    );
                }
                by -= 22.0;
            }

            // Optional compact Battery capsule + percentage above clock.
            if config.show_battery {
                let mut sps = SYSTEM_POWER_STATUS::default();
                if unsafe { GetSystemPowerStatus(&mut sps) }.is_ok()
                    && (sps.BatteryFlag & 128) == 0
                    && sps.BatteryLifePercent <= 100
                {
                    let pct = sps.BatteryLifePercent;
                    let bat_str = format!("{pct}%");
                    if let Ok(tb) = make_brush(ctx, palette.menubar_muted_text) {
                        let wide: Vec<u16> = bat_str.encode_utf16().collect();
                        let tr = D2D_RECT_F {
                            left: x0,
                            top: by - 12.0,
                            right: x1,
                            bottom: by + 2.0,
                        };
                        unsafe {
                            ctx.DrawText(
                                &wide,
                                &self.clock_small_format,
                                &tr,
                                &tb,
                                D2D1_DRAW_TEXT_OPTIONS_CLIP,
                                DWRITE_MEASURING_MODE_NATURAL,
                            );
                        }
                    }
                    let bw = 20.0;
                    let bh = 9.0;
                    let bx = cx - bw * 0.5;
                    let b_top = by - 22.0;
                    if let Ok(tb) = make_brush(ctx, palette.menubar_text) {
                        let outline = D2D1_ROUNDED_RECT {
                            rect: D2D_RECT_F {
                                left: bx,
                                top: b_top,
                                right: bx + bw,
                                bottom: b_top + bh,
                            },
                            radiusX: 2.2,
                            radiusY: 2.2,
                        };
                        unsafe {
                            ctx.DrawRoundedRectangle(&outline, &tb, 0.9, None);
                        }
                    }
                    let fill_color = if pct <= 20 {
                        [0.95, 0.25, 0.25, 0.95]
                    } else if sps.ACLineStatus == 1 {
                        [0.20, 0.78, 0.36, 0.95]
                    } else {
                        palette.menubar_text
                    };
                    if let Ok(fb) = make_brush(ctx, fill_color) {
                        let inner_w = ((bw - 3.6) * (pct as f32 / 100.0)).max(2.0);
                        let fill_rr = D2D1_ROUNDED_RECT {
                            rect: D2D_RECT_F {
                                left: bx + 1.8,
                                top: b_top + 1.8,
                                right: bx + 1.8 + inner_w,
                                bottom: b_top + bh - 1.8,
                            },
                            radiusX: 0.9,
                            radiusY: 0.9,
                        };
                        unsafe {
                            ctx.FillRoundedRectangle(&fill_rr, &fb);
                        }
                    }
                    by -= 30.0;
                }
            }

            draw_h_divider(ctx, x0 + 9.0, x1 - 9.0, by, is_light);
        }
        let _ = self.surface.end_draw_and_present();
    }

    fn render_top_bar(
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
        let s = self.monitor.scale.max(0.5);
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
            self.orb_hit = RectF::new(0.0, 0.0, 42.0, bar_h);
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

            if config.show_control_center {
                let cc_w = 24.0;
                let cc_left = right_x - cc_w;
                self.cc_hit = RectF::new(cc_left - 2.0, 0.0, cc_w + 4.0, bar_h);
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
                self.cc_hit = empty_rect();
            }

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

            if config.show_usb_eject && usb_count > 0 {
                let usb_w = 34.0;
                let usb_left = right_x - usb_w;
                self.usb_hit = RectF::new(usb_left - 2.0, 0.0, usb_w + 4.0, bar_h);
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
                self.usb_hit = empty_rect();
            }

            let desk_w = 42.0;
            let desk_left = right_x - desk_w;
            self.desktop_hit = RectF::new(desk_left, 0.0, desk_w, bar_h);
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

            let spot_w = 24.0;
            let spot_left = right_x - spot_w;
            self.spotlight_hit = RectF::new(spot_left - 2.0, 0.0, spot_w + 4.0, bar_h);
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

            if let Some((nkey, label, _urgent)) = active_alert {
                let approx_w = (label.chars().count() as f32 * 10.5 + 30.0).clamp(78.0, 178.0);
                let nleft = (right_x - approx_w).max(350.0);
                if right_x - nleft >= 64.0 {
                    self.notif_hit = RectF::new(nleft, 0.0, right_x - nleft, bar_h);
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
                    self.notif_hit = empty_rect();
                    self.last_notif_key = None;
                }
            } else {
                self.notif_hit = empty_rect();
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

fn draw_h_divider(
    ctx: &windows::Win32::Graphics::Direct2D::ID2D1DeviceContext,
    x0: f32,
    x1: f32,
    y: f32,
    is_light: bool,
) {
    let color = if is_light {
        [0.0, 0.0, 0.0, 0.10]
    } else {
        [1.0, 1.0, 1.0, 0.12]
    };
    if let Ok(br) = make_brush(ctx, color) {
        unsafe {
            ctx.DrawLine(
                Vector2 { x: x0, y },
                Vector2 { x: x1, y },
                &br,
                0.8,
                None,
            );
        }
    }
}

fn extract_compact_badge(label: &str) -> String {
    let digits: String = label.chars().filter(|c| c.is_ascii_digit()).collect();
    if digits.is_empty() {
        "新".to_string()
    } else if digits.len() > 2 {
        "99".to_string()
    } else {
        digits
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
