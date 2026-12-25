use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::time::{Duration, Instant};

use dock_core::{
    AppKey, BounceMode, CornerAction, DockConfig, DockItemKind, DockModel, DockPalette, RectF,
    ResolvedTheme, RunningWindowGroup, SpotlightAction, SystemCommand,
    parse_unread_count_from_title,
};
use windows::Win32::Foundation::{HINSTANCE, HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
use windows::Win32::Graphics::Dwm::DwmFlush;
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::Input::KeyboardAndMouse::{
    GetAsyncKeyState, MOD_ALT, MOD_CONTROL, MOD_NOREPEAT, MOD_SHIFT, RegisterHotKey,
    UnregisterHotKey, VK_LBUTTON, VK_SPACE,
};
use windows::Win32::UI::WindowsAndMessaging::{
    AppendMenuW, CreatePopupMenu, CreateWindowExW, DefWindowProcW, DestroyMenu, DestroyWindow,
    DispatchMessageW, GetCursorPos, GetForegroundWindow, GetMessageW, GetWindowTextLengthW,
    GetWindowTextW, HWND_TOPMOST, IsIconic, KillTimer, LoadCursorW, MF_SEPARATOR, MF_STRING, MSG,
    PM_REMOVE, PeekMessageW, PostMessageW, PostQuitMessage, RegisterClassW,
    RegisterShellHookWindow, RegisterWindowMessageW, SW_RESTORE, SW_SHOW, SWP_NOACTIVATE,
    SWP_SHOWWINDOW, SetForegroundWindow, SetTimer, SetWindowPos, ShowWindow, TPM_BOTTOMALIGN,
    TPM_LEFTALIGN, TPM_NONOTIFY, TPM_RETURNCMD, TrackPopupMenu, TranslateMessage, WM_APP, WM_CLOSE,
    WM_COMMAND, WM_DESTROY, WM_DEVICECHANGE, WM_DISPLAYCHANGE, WM_DPICHANGED, WM_ENDSESSION,
    WM_HOTKEY, WM_LBUTTONDOWN, WM_QUERYENDSESSION, WM_QUIT, WM_RBUTTONDOWN, WM_RBUTTONUP,
    WM_SETTINGCHANGE, WM_TIMER, WNDCLASSW, WS_EX_LAYERED, WS_EX_NOACTIVATE,
    WS_EX_NOREDIRECTIONBITMAP, WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_EX_TRANSPARENT, WS_POPUP,
    WS_VISIBLE,
};
use windows::core::{HSTRING, PCWSTR, Result, w};

use crate::compositor::CompositorRenderer;
use crate::control_center::{ControlCenterAction, ControlCenterPopup, NotificationAlert};
use crate::desktop::{
    is_desktop_icons_hidden, restore_desktop_icons_if_hidden, set_desktop_icons_hidden,
};
use crate::devices::{self, BackgroundApp, RemovableDrive};
use crate::fullscreen::{is_foreground_fullscreen, is_monitor_window_maximized};
use crate::graphics::GraphicsCore;
use crate::hot_corners::HotCornersTracker;
use crate::icons::IconCache;
use crate::input_sim;
use crate::menubar::{MenuBarAction, TopMenuBar};
use crate::preview::{PreviewAction, WindowPreviewPopup};
use crate::spotlight::SpotlightModal;
use crate::taskbar::{
    TaskbarGuard, is_native_taskbar_hidden, restore_native_taskbar_always,
    set_native_taskbar_hidden, set_os_window_animation_disabled,
};
use crate::tray::{
    CMD_EXIT, CMD_OPEN_CONFIG_DIR, CMD_OPEN_SPOTLIGHT, CMD_RELOAD_CONFIG, CMD_TOGGLE_AUTO_HIDE,
    CMD_TOGGLE_DESKTOP_ICONS, CMD_TOGGLE_MENUBAR, CMD_TOGGLE_TASKBAR, CMD_TOGGLE_WIDGET, TrayIcon,
    TrayMenuState, WM_TRAY_CALLBACK,
};
use crate::widgets::DesktopWidget;
use crate::win_util::{
    MonitorMetrics, default_config_path, detect_default_pinned_apps, enumerate_all_monitors,
    is_system_light_theme, monitor_containing_point, monitor_index_for_hwnd,
    set_window_click_through,
};
use crate::window_anim::GenieAnimator;
use crate::windows_tracker::{
    WM_APP_WINDOW_MINIMIZED, WM_APP_WINDOWS_CHANGED, WindowEventHooks, activate_or_toggle_group,
    clear_windows_dirty, enumerate_running_groups, get_window_title_and_rect, is_desktop_window,
    launch_app, query_hwnd_exe_and_title,
};

const WM_CONTEXTMENU_MSG: u32 = 0x007B;
const HSHELL_FLASH: usize = 0x8006;
const HOTKEY_TOGGLE_TASKBAR: i32 = 9001;
const HOTKEY_SPOTLIGHT: i32 = 9002;
const TIMER_IDLE_POLL: usize = 1;
const IDLE_POLL_MS: u32 = 60;
const WM_APP_WAKE_LOOP: u32 = WM_APP + 30;

const DOCK_CTX_FOCUS: usize = 3001;
const DOCK_CTX_NEW: usize = 3002;
const DOCK_CTX_CLOSE_ALL: usize = 3003;

thread_local! {
    static PENDING_EVENTS: RefCell<PendingEvents> = RefCell::new(PendingEvents::default());
}

#[derive(Default)]
struct PendingEvents {
    windows_dirty: bool,
    display_dirty: bool,
    theme_dirty: bool,
    devices_dirty: bool,
    minimized_hwnds: Vec<usize>,
    flashed_hwnds: Vec<usize>,
    left_click: Option<(isize, i32, i32)>,
    right_click: Option<(isize, i32, i32)>,
    tray_menu_requested: bool,
    toggle_taskbar_hotkey: bool,
    toggle_spotlight_hotkey: bool,
    quit: bool,
    shell_hook_msg: u32,
}

struct MonitorSurface {
    monitor: MonitorMetrics,
    dock_hwnd: HWND,
    model: DockModel,
    renderer: CompositorRenderer,
    menubar: TopMenuBar,
    strip_origin: (i32, i32, i32, i32),
    is_click_through: bool,
    was_fullscreen: bool,
    was_maximized: bool,
    last_cursor_local: Option<(f32, f32)>,
}

impl MonitorSurface {
    fn new(
        gfx: &GraphicsCore,
        hinstance: HINSTANCE,
        dock_class: PCWSTR,
        monitor: MonitorMetrics,
        config: &DockConfig,
    ) -> Result<Self> {
        let model = DockModel::new(config.clone(), monitor.logical_size());
        let strip_h_phys = (model.strip_logical_height() * monitor.scale).ceil().max(120.0) as i32;
        let strip_top = monitor.top + monitor.height - strip_h_phys;

        let dock_hwnd = unsafe {
            CreateWindowExW(
                WS_EX_NOREDIRECTIONBITMAP
                    | WS_EX_LAYERED
                    | WS_EX_TOOLWINDOW
                    | WS_EX_NOACTIVATE
                    | WS_EX_TOPMOST
                    | WS_EX_TRANSPARENT,
                dock_class,
                w!("SilkDock"),
                WS_POPUP | WS_VISIBLE,
                monitor.left,
                strip_top,
                monitor.width,
                strip_h_phys,
                None,
                None,
                Some(hinstance),
                None,
            )?
        };

        let renderer = CompositorRenderer::new(
            gfx,
            dock_hwnd,
            monitor.width as u32,
            strip_h_phys as u32,
            monitor.scale,
        )?;
        let menubar = TopMenuBar::new(gfx, hinstance, monitor, &config.menubar)?;

        Ok(Self {
            monitor,
            dock_hwnd,
            model,
            renderer,
            menubar,
            strip_origin: (monitor.left, strip_top, monitor.width, strip_h_phys),
            is_click_through: true,
            was_fullscreen: false,
            was_maximized: false,
            last_cursor_local: None,
        })
    }

    fn update_geometry(&mut self) {
        let strip_h_phys =
            (self.model.strip_logical_height() * self.monitor.scale).ceil().max(120.0) as i32;
        let strip_top = self.monitor.top + self.monitor.height - strip_h_phys;
        unsafe {
            let _ = SetWindowPos(
                self.dock_hwnd,
                Some(HWND_TOPMOST),
                self.monitor.left,
                strip_top,
                self.monitor.width,
                strip_h_phys,
                SWP_NOACTIVATE | SWP_SHOWWINDOW,
            );
        }
        self.strip_origin = (self.monitor.left, strip_top, self.monitor.width, strip_h_phys);
        let _ = self.renderer.resize(
            self.monitor.width as u32,
            strip_h_phys as u32,
            self.monitor.scale,
        );
        self.menubar.resize(self.monitor, &self.model.config.menubar);
    }
}

impl Drop for MonitorSurface {
    fn drop(&mut self) {
        if !self.dock_hwnd.is_invalid() {
            unsafe {
                let _ = DestroyWindow(self.dock_hwnd);
            }
        }
    }
}

pub fn load_or_create_config() -> (DockConfig, PathBuf) {
    let path = default_config_path();
    if let Ok(content) = std::fs::read_to_string(&path)
        && let Ok(cfg) = DockConfig::from_toml_str(&content)
    {
        return (cfg, path);
    }

    let cfg = DockConfig {
        pinned: detect_default_pinned_apps(),
        ..Default::default()
    };
    if let Some(parent) = path.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    if let Ok(toml_text) = cfg.to_toml_string() {
        let header = "# SilkDock v0.3 配置文件 — 修改后可通过托盘菜单「重新加载配置文件」即时生效\n# 快捷键: Ctrl+Alt+Shift+T 切换原生任务栏 | Alt+Space 打开 Spotlight 搜索\n\n";
        let _ = std::fs::write(&path, format!("{header}{toml_text}"));
    }
    (cfg, path)
}

pub fn run() -> Result<()> {
    let (mut config, config_path) = load_or_create_config();
    let _taskbar_guard = TaskbarGuard::new(
        config.behavior.hide_native_taskbar,
        config.behavior.expand_work_area,
        config.behavior.disable_os_window_anim,
    );
    if config.widgets.hide_desktop_icons {
        set_desktop_icons_hidden(true);
    }

    let own_pid = std::process::id();
    let hinstance = unsafe { GetModuleHandleW(None)? };

    let host_class = w!("SilkDockHostClass");
    let host_wc = WNDCLASSW {
        lpfnWndProc: Some(host_wnd_proc),
        hInstance: hinstance.into(),
        lpszClassName: host_class,
        ..Default::default()
    };
    unsafe {
        let _ = RegisterClassW(&host_wc);
    }

    let dock_class = w!("SilkDockOverlayClass");
    let dock_wc = WNDCLASSW {
        lpfnWndProc: Some(dock_wnd_proc),
        hInstance: hinstance.into(),
        lpszClassName: dock_class,
        hCursor: unsafe { LoadCursorW(None, windows::Win32::UI::WindowsAndMessaging::IDC_ARROW)? },
        ..Default::default()
    };
    unsafe {
        let _ = RegisterClassW(&dock_wc);
    }

    let host_hwnd = unsafe {
        CreateWindowExW(
            WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE,
            host_class,
            w!("SilkDock Host"),
            WS_POPUP,
            0,
            0,
            1,
            1,
            None,
            None,
            Some(hinstance.into()),
            None,
        )?
    };

    let shell_hook_msg = unsafe { RegisterWindowMessageW(w!("SHELLHOOK")) };
    PENDING_EVENTS.with(|ev| {
        ev.borrow_mut().shell_hook_msg = shell_hook_msg;
    });
    unsafe {
        let _ = RegisterShellHookWindow(host_hwnd);
        let _ = RegisterHotKey(
            Some(host_hwnd),
            HOTKEY_TOGGLE_TASKBAR,
            MOD_CONTROL | MOD_ALT | MOD_SHIFT,
            'T' as u32,
        );
        if config.spotlight.enabled && config.spotlight.hotkey_alt_space {
            let _ = RegisterHotKey(
                Some(host_hwnd),
                HOTKEY_SPOTLIGHT,
                MOD_ALT | MOD_NOREPEAT,
                VK_SPACE.0 as u32,
            );
        }
    }

    let _win_hooks = WindowEventHooks::install(host_hwnd);
    let tray = TrayIcon::new(host_hwnd);

    // Single shared GPU/Composition/Direct2D/DirectWrite device across ALL monitors & overlays.
    let mut gfx = GraphicsCore::new(None)?;
    let monitors = enumerate_all_monitors();
    let mut surfaces = build_monitor_surfaces(&gfx, hinstance.into(), dock_class, &monitors, &config)?;
    let primary_mon = surfaces[0].monitor;

    let mut preview = WindowPreviewPopup::new(&gfx, hinstance.into(), primary_mon)?;
    let mut genie = GenieAnimator::new(&gfx, hinstance.into(), primary_mon)?;
    let mut spotlight = SpotlightModal::new(&gfx, hinstance.into(), primary_mon)?;
    let mut control_center = ControlCenterPopup::new(&gfx, hinstance.into(), primary_mon)?;
    let mut widget = DesktopWidget::new(
        &gfx,
        hinstance.into(),
        primary_mon,
        &config.widgets,
        config.menubar.height,
    )?;
    let mut hot_corners = HotCornersTracker::new();
    let mut icons = IconCache::new();

    let mut system_is_light = is_system_light_theme();
    let mut last_frame_time = Instant::now();
    let mut idle_timer_running = false;
    let mut needs_render = true;
    let mut animating = false;
    let mut prev_lbutton_down = false;

    let mut usb_drives: Vec<RemovableDrive> = devices::list_removable_drives();
    let mut bg_apps: Vec<BackgroundApp> = Vec::new();
    let mut alerts: Vec<NotificationAlert> = Vec::new();
    let mut last_bounce_at: HashMap<AppKey, Instant> = HashMap::new();
    let mut known_hwnds: HashSet<usize> = HashSet::new();
    let mut last_window_rects: HashMap<usize, RECT> = HashMap::new();
    let mut last_desktop_click: Option<((i32, i32), Instant)> = None;
    let mut last_self_anim: Option<(usize, Instant)> = None;

    let (mut groups, mut focused_hwnd) = enumerate_running_groups(own_pid);
    for g in &groups {
        for &raw in &g.hwnds {
            known_hwnds.insert(raw);
            let (_, rect) = get_window_title_and_rect(raw);
            if let Some(r) = rect {
                last_window_rects.insert(raw, r);
            }
        }
    }
    sync_all_surfaces(&mut surfaces, &groups, focused_hwnd, &alerts);

    let init_palette = build_palette(&config, system_is_light);
    for surf in &mut surfaces {
        let (frame, _) = surf.model.step(0.0);
        let sources = collect_item_sources(&surf.model);
        let _ = surf.renderer.render_frame(
            &frame,
            &init_palette,
            surf.model.config.appearance.icon_style,
            surf.model.config.appearance.apple_builtin_icons,
            &mut icons,
            &sources,
        );
    }

    let mut msg = MSG::default();

    loop {
        if animating || needs_render {
            while unsafe { PeekMessageW(&mut msg, None, 0, 0, PM_REMOVE) }.as_bool() {
                if msg.message == WM_QUIT {
                    cleanup_before_exit(host_hwnd, config.behavior.restore_desktop_icons_on_exit);
                    return Ok(());
                }
                unsafe {
                    let _ = TranslateMessage(&msg);
                    DispatchMessageW(&msg);
                }
            }
        } else {
            if !idle_timer_running {
                unsafe {
                    let _ = SetTimer(Some(host_hwnd), TIMER_IDLE_POLL, IDLE_POLL_MS, None);
                }
                idle_timer_running = true;
            }
            let got = unsafe { GetMessageW(&mut msg, None, 0, 0) };
            if got.0 <= 0 {
                cleanup_before_exit(host_hwnd, config.behavior.restore_desktop_icons_on_exit);
                return Ok(());
            }
            unsafe {
                let _ = TranslateMessage(&msg);
                DispatchMessageW(&msg);
            }
            while unsafe { PeekMessageW(&mut msg, None, 0, 0, PM_REMOVE) }.as_bool() {
                if msg.message == WM_QUIT {
                    cleanup_before_exit(host_hwnd, config.behavior.restore_desktop_icons_on_exit);
                    return Ok(());
                }
                unsafe {
                    let _ = TranslateMessage(&msg);
                    DispatchMessageW(&msg);
                }
            }
        }

        let ev = PENDING_EVENTS.with(|cell| {
            let mut e = cell.borrow_mut();
            let taken = PendingEvents {
                windows_dirty: e.windows_dirty,
                display_dirty: e.display_dirty,
                theme_dirty: e.theme_dirty,
                devices_dirty: e.devices_dirty,
                minimized_hwnds: std::mem::take(&mut e.minimized_hwnds),
                flashed_hwnds: std::mem::take(&mut e.flashed_hwnds),
                left_click: e.left_click.take(),
                right_click: e.right_click.take(),
                tray_menu_requested: e.tray_menu_requested,
                toggle_taskbar_hotkey: e.toggle_taskbar_hotkey,
                toggle_spotlight_hotkey: e.toggle_spotlight_hotkey,
                quit: e.quit,
                shell_hook_msg: e.shell_hook_msg,
            };
            e.windows_dirty = false;
            e.display_dirty = false;
            e.theme_dirty = false;
            e.devices_dirty = false;
            e.tray_menu_requested = false;
            e.toggle_taskbar_hotkey = false;
            e.toggle_spotlight_hotkey = false;
            taken
        });

        if ev.quit {
            break;
        }

        let now = Instant::now();
        let dt = now.duration_since(last_frame_time).as_secs_f32().min(0.05);
        last_frame_time = now;

        let mut cursor_pt = POINT::default();
        let cursor_phys = if unsafe { GetCursorPos(&mut cursor_pt) }.is_ok() {
            (cursor_pt.x, cursor_pt.y)
        } else {
            (-1000, -1000)
        };
        let all_monitors: Vec<MonitorMetrics> = surfaces.iter().map(|s| s.monitor).collect();
        let cursor_mon_idx = monitor_containing_point(&all_monitors, cursor_phys);

        // Detect desktop icon double-clicks so newly launched folders zoom out from click spot!
        let lbutton_down = (unsafe { GetAsyncKeyState(VK_LBUTTON.0 as i32) } as u16 & 0x8000) != 0;
        if lbutton_down && !prev_lbutton_down {
            let fg = unsafe { GetForegroundWindow() };
            if is_desktop_window(fg) {
                last_desktop_click = Some((cursor_phys, now));
            }
        }
        prev_lbutton_down = lbutton_down;

        if ev.toggle_taskbar_hotkey {
            let hide = !is_native_taskbar_hidden();
            set_native_taskbar_hidden(hide, config.behavior.expand_work_area);
            needs_render = true;
        }

        if ev.toggle_spotlight_hotkey && config.spotlight.enabled {
            preview.hide_immediately();
            control_center.close();
            spotlight.set_monitor(surfaces[cursor_mon_idx].monitor);
            let rw = collect_window_titles(&groups);
            spotlight.toggle(&config, &rw, now);
            needs_render = true;
        }

        if ev.devices_dirty {
            usb_drives = devices::list_removable_drives();
            needs_render = true;
        }

        if ev.tray_menu_requested {
            let state = TrayMenuState {
                native_taskbar_hidden: is_native_taskbar_hidden(),
                auto_hide: config.behavior.auto_hide,
                menubar_enabled: config.menubar.enabled,
                desktop_icons_hidden: is_desktop_icons_hidden(),
                widget_enabled: config.widgets.enabled,
            };
            if let Some(cmd) = tray.show_context_menu(&state) {
                match cmd {
                    CMD_OPEN_SPOTLIGHT => {
                        spotlight.set_monitor(surfaces[cursor_mon_idx].monitor);
                        let rw = collect_window_titles(&groups);
                        spotlight.open(&config, &rw, now);
                    }
                    CMD_TOGGLE_TASKBAR => {
                        set_native_taskbar_hidden(
                            !is_native_taskbar_hidden(),
                            config.behavior.expand_work_area,
                        );
                    }
                    CMD_TOGGLE_AUTO_HIDE => {
                        config.behavior.auto_hide = !config.behavior.auto_hide;
                        apply_config_to_surfaces(&mut surfaces, &config);
                        save_config_quiet(&config, &config_path);
                    }
                    CMD_TOGGLE_MENUBAR => {
                        config.menubar.enabled = !config.menubar.enabled;
                        apply_config_to_surfaces(&mut surfaces, &config);
                        save_config_quiet(&config, &config_path);
                    }
                    CMD_TOGGLE_DESKTOP_ICONS => {
                        let next = !is_desktop_icons_hidden();
                        set_desktop_icons_hidden(next);
                        config.widgets.hide_desktop_icons = next;
                        apply_config_to_surfaces(&mut surfaces, &config);
                        save_config_quiet(&config, &config_path);
                    }
                    CMD_TOGGLE_WIDGET => {
                        config.widgets.enabled = !config.widgets.enabled;
                        apply_config_to_surfaces(&mut surfaces, &config);
                        save_config_quiet(&config, &config_path);
                    }
                    CMD_RELOAD_CONFIG => {
                        if let Some(new_cfg) = reload_config(
                            host_hwnd,
                            &config_path,
                            &gfx,
                            hinstance.into(),
                            dock_class,
                            &mut surfaces,
                            &mut preview,
                            &mut genie,
                            &mut spotlight,
                            &mut control_center,
                            &mut widget,
                            &mut icons,
                        ) {
                            config = new_cfg;
                            sync_all_surfaces(&mut surfaces, &groups, focused_hwnd, &alerts);
                        }
                    }
                    CMD_OPEN_CONFIG_DIR => open_config_dir(&config_path),
                    CMD_EXIT => break,
                    _ => {}
                }
                needs_render = true;
            }
        }

        if ev.display_dirty {
            let new_monitors = enumerate_all_monitors();
            if is_native_taskbar_hidden() && config.behavior.expand_work_area {
                crate::taskbar::set_expand_work_area(true);
            }
            if let Ok(rebuilt) =
                build_monitor_surfaces(&gfx, hinstance.into(), dock_class, &new_monitors, &config)
            {
                surfaces = rebuilt;
                sync_all_surfaces(&mut surfaces, &groups, focused_hwnd, &alerts);
                let pm = surfaces[0].monitor;
                preview.set_monitor(pm);
                genie.resize(pm);
                spotlight.set_monitor(pm);
                control_center.set_monitor(pm);
                widget.update_layout(pm, &config.widgets, config.menubar.height);
                icons.clear();
            }
            needs_render = true;
        }

        let theme_changed = ev.theme_dirty;
        if theme_changed {
            system_is_light = is_system_light_theme();
            needs_render = true;
        }

        // System-wide minimize Genie animation (even when minimized via titlebar `—` button!).
        if config.window_animation.enabled {
            for min_hwnd in ev.minimized_hwnds {
                let is_self = last_self_anim
                    .is_some_and(|(h, t)| h == min_hwnd && now.duration_since(t) < Duration::from_millis(500));
                if is_self || genie.is_animating() {
                    continue;
                }
                if let Some(&cached_rect) = last_window_rects.get(&min_hwnd) {
                    let center = (
                        (cached_rect.left + cached_rect.right) / 2,
                        (cached_rect.top + cached_rect.bottom) / 2,
                    );
                    let m_idx = monitor_containing_point(&all_monitors, center);
                    let surf = &surfaces[m_idx];
                    let icon_rect = surf
                        .model
                        .item_rect_by_hwnd(min_hwnd)
                        .map(|r| local_to_monitor_rect(r, surf.strip_origin, surf.monitor))
                        .unwrap_or_else(|| default_bottom_anchor(surf.monitor));
                    genie.start_minimize_from_rect(
                        surf.monitor,
                        min_hwnd,
                        cached_rect,
                        icon_rect,
                        true,
                        config.window_animation.duration_ms,
                        now,
                    );
                    needs_render = true;
                }
            }
        }

        // Incoming message flash alerts (QQ / WeChat / IM taskbar flash via HSHELL_FLASH).
        if config.notifications.enabled && !ev.flashed_hwnds.is_empty() {
            for flash_hwnd in ev.flashed_hwnds {
                if Some(flash_hwnd) == focused_hwnd {
                    continue;
                }
                if let Some((exe_path, app_name)) =
                    query_hwnd_exe_and_title(HWND(flash_hwnd as *mut _))
                {
                    let key = AppKey::from_exe_path(&exe_path);
                    let (title, _) = get_window_title_and_rect(flash_hwnd);
                    let parsed_count = parse_unread_count_from_title(&title).unwrap_or(0);
                    upsert_alert(
                        &mut alerts,
                        key.clone(),
                        app_name,
                        exe_path,
                        Some(flash_hwnd),
                        parsed_count,
                        now,
                    );
                    maybe_bounce_for_alert(&mut surfaces, &mut last_bounce_at, &key, now);
                    needs_render = true;
                }
            }
        }

        if ev.windows_dirty {
            clear_windows_dirty();
            let (new_groups, new_focus) = enumerate_running_groups(own_pid);
            let mut new_known: HashSet<usize> = HashSet::new();
            let mut newly_opened: Option<(usize, AppKey, RECT)> = None;

            for g in &new_groups {
                for &raw in &g.hwnds {
                    new_known.insert(raw);
                    let (title, rect_opt) = get_window_title_and_rect(raw);
                    if let Some(r) = rect_opt {
                        last_window_rects.insert(raw, r);
                        if !known_hwnds.contains(&raw)
                            && newly_opened.is_none()
                            && !unsafe { IsIconic(HWND(raw as *mut _)) }.as_bool()
                        {
                            newly_opened = Some((raw, g.key.clone(), r));
                        }
                    }

                    // Title unread-count parsing (e.g. `(3) 微信`, `QQ (12)`, `[5条新消息]`).
                    if config.notifications.enabled
                        && Some(raw) != new_focus
                        && let Some(count) = parse_unread_count_from_title(&title)
                    {
                        let prev = alerts
                            .iter()
                            .find(|a| a.key == g.key)
                            .map(|a| a.unread_count)
                            .unwrap_or(0);
                        upsert_alert(
                            &mut alerts,
                            g.key.clone(),
                            g.label.clone(),
                            g.exe_path.clone(),
                            Some(raw),
                            count,
                            now,
                        );
                        if count > prev {
                            maybe_bounce_for_alert(&mut surfaces, &mut last_bounce_at, &g.key, now);
                        }
                    }
                }
            }
            known_hwnds = new_known;

            // Clear alerts when the user focuses that app.
            if let Some(fh) = new_focus
                && let Some(fg_group) = new_groups.iter().find(|g| g.hwnds.contains(&fh))
            {
                alerts.retain(|a| a.key != fg_group.key);
            }

            groups = new_groups;
            focused_hwnd = new_focus;
            sync_all_surfaces(&mut surfaces, &groups, focused_hwnd, &alerts);

            // Silky macOS Finder open-zoom bloom for desktop folders and new windows!
            if config.window_animation.enabled
                && !genie.is_animating()
                && let Some((new_hwnd, ref app_key, target_rect)) = newly_opened
            {
                let cur_mons: Vec<MonitorMetrics> = surfaces.iter().map(|s| s.monitor).collect();
                let m_idx = monitor_index_for_hwnd(&cur_mons, HWND(new_hwnd as *mut _))
                    .unwrap_or(cursor_mon_idx);
                let surf = &surfaces[m_idx];
                let mon = surf.monitor;
                let origin_rect = if let Some(pt) = last_desktop_click
                    .filter(|(_, t)| now.duration_since(*t) < Duration::from_millis(1800))
                    .map(|(pt, _)| pt)
                    && mon.contains_point(pt)
                {
                    let lx = (pt.0 - mon.left) as f32 / mon.scale;
                    let ly = (pt.1 - mon.top) as f32 / mon.scale;
                    RectF::new(lx - 32.0, ly - 32.0, 64.0, 64.0)
                } else {
                    surf.model
                        .item_rect_by_key(app_key)
                        .map(|r| local_to_monitor_rect(r, surf.strip_origin, mon))
                        .unwrap_or_else(|| default_bottom_anchor(mon))
                };
                genie.start_open_zoom(mon, new_hwnd, origin_rect, target_rect, 220, now);
            }
            needs_render = true;
        }

        // Handle Dock left clicks routed to the exact monitor's dock_hwnd.
        if let Some((target_hwnd_raw, sx, sy)) = ev.left_click
            && let Some(surf) = surfaces
                .iter_mut()
                .find(|s| s.dock_hwnd.0 as isize == target_hwnd_raw)
        {
            let local_x = (sx - surf.strip_origin.0) as f32 / surf.monitor.scale;
            let local_y = (sy - surf.strip_origin.1) as f32 / surf.monitor.scale;
            if let Some(layout_idx) = surf.model.last_frame().hit_test(local_x, local_y) {
                let item_id = surf.model.last_frame().items[layout_idx].id;
                let item_icon_rect = surf.model.last_frame().items[layout_idx].icon_rect;
                if let Some(pos) = surf.model.items.iter().position(|i| i.id == item_id) {
                    preview.hide_immediately();
                    let clicked_key = surf.model.items[pos].key.clone();
                    alerts.retain(|a| a.key != clicked_key);
                    surf.model.clear_unread_badge(&clicked_key);

                    if surf.model.items[pos].kind == DockItemKind::StartButton {
                        input_sim::send_win_key();
                        surf.model.trigger_bounce(pos, BounceMode::Tap);
                    } else if surf.model.items[pos].is_running() {
                        let hwnds = surf.model.items[pos].window_handles.clone();
                        let focused = surf.model.items[pos].focused;
                        let first_hwnd = hwnds[0];
                        let icon_screen_rect =
                            local_to_monitor_rect(item_icon_rect, surf.strip_origin, surf.monitor);
                        if config.window_animation.enabled
                            && hwnds.len() == 1
                            && focused
                            && !unsafe { IsIconic(HWND(first_hwnd as *mut _)) }.as_bool()
                        {
                            last_self_anim = Some((first_hwnd, now));
                            genie.start_minimize(
                                surf.monitor,
                                first_hwnd,
                                icon_screen_rect,
                                config.window_animation.duration_ms,
                                now,
                            );
                        } else if config.window_animation.enabled
                            && unsafe { IsIconic(HWND(first_hwnd as *mut _)) }.as_bool()
                        {
                            genie.start_restore(
                                surf.monitor,
                                first_hwnd,
                                icon_screen_rect,
                                config.window_animation.duration_ms,
                                now,
                            );
                        } else {
                            activate_or_toggle_group(&hwnds, focused);
                        }
                        surf.model.trigger_bounce(pos, BounceMode::Tap);
                    } else {
                        let target = surf.model.items[pos].target.clone();
                        let args = surf.model.items[pos].args.clone();
                        launch_app(&target, args.as_deref());
                        surf.model.trigger_bounce(pos, BounceMode::Launch);
                    }
                    needs_render = true;
                }
            }
        }

        // Handle Dock right clicks.
        if let Some((target_hwnd_raw, sx, sy)) = ev.right_click
            && let Some(surf) = surfaces
                .iter()
                .find(|s| s.dock_hwnd.0 as isize == target_hwnd_raw)
        {
            let local_x = (sx - surf.strip_origin.0) as f32 / surf.monitor.scale;
            let local_y = (sy - surf.strip_origin.1) as f32 / surf.monitor.scale;
            if let Some(layout_idx) = surf.model.last_frame().hit_test(local_x, local_y) {
                let item_id = surf.model.last_frame().items[layout_idx].id;
                if let Some(pos) = surf.model.items.iter().position(|i| i.id == item_id) {
                    preview.hide_immediately();
                    if surf.model.items[pos].kind == DockItemKind::StartButton {
                        input_sim::open_power_user_menu();
                    } else {
                        let hwnds = surf.model.items[pos].window_handles.clone();
                        let target = surf.model.items[pos].target.clone();
                        let args = surf.model.items[pos].args.clone();
                        let focused = surf.model.items[pos].focused;
                        handle_dock_item_context_menu(
                            surf.dock_hwnd,
                            sx,
                            sy,
                            &hwnds,
                            focused,
                            &target,
                            args.as_deref(),
                        );
                    }
                    needs_render = true;
                }
            }
        }

        // Hot Corners evaluated on whichever monitor currently holds the cursor.
        let cursor_mon = surfaces[cursor_mon_idx].monitor;
        let cursor_mon_fs = is_foreground_fullscreen(own_pid, &cursor_mon);
        if !spotlight.is_open()
            && !control_center.is_open()
            && let Some(action) =
                hot_corners.update(cursor_phys, &cursor_mon, &config.hot_corners, cursor_mon_fs, now)
        {
            match action {
                CornerAction::MissionControl => input_sim::open_mission_control(),
                CornerAction::ShowDesktop => input_sim::toggle_show_desktop(),
                CornerAction::Spotlight => {
                    if config.spotlight.enabled {
                        spotlight.set_monitor(cursor_mon);
                        let rw = collect_window_titles(&groups);
                        spotlight.open(&config, &rw, now);
                    }
                }
                CornerAction::LockScreen => input_sim::lock_workstation(),
                CornerAction::StartMenu => input_sim::send_win_key(),
                CornerAction::None => {}
            }
            needs_render = true;
        }

        let palette = build_palette(&config, system_is_light);

        // Compute top menubar notification alert summary & urgent toast state.
        let top_alert_owned: Option<(String, String, bool)> = alerts.iter().max_by_key(|a| a.updated_at).map(|a| {
            let label = if a.unread_count > 0 {
                format!("{} · {}条", a.app_name, a.unread_count)
            } else {
                format!("{} · 新消息", a.app_name)
            };
            let urgent = now.duration_since(a.updated_at)
                < Duration::from_secs(config.notifications.menubar_toast_secs as u64);
            (a.key.0.clone(), label, urgent)
        });
        let top_alert_ref = top_alert_owned
            .as_ref()
            .map(|(k, l, u)| (k.as_str(), l.as_str(), *u));

        let mut any_menubar_anim = false;
        let mut any_dock_anim = false;
        let mut any_interactive = false;
        let mut device_lost = false;
        let mut pending_mb_action: Option<(usize, MenuBarAction)> = None;
        let mut hovered_dock_info: Option<(MonitorMetrics, u64, Vec<usize>, RectF)> = None;

        for (idx, surf) in surfaces.iter_mut().enumerate() {
            let cursor_local = read_cursor_in_strip(cursor_phys, surf.strip_origin, surf.monitor.scale);
            if cursor_local != surf.last_cursor_local {
                surf.last_cursor_local = cursor_local;
                needs_render = true;
            }

            let in_fs = is_foreground_fullscreen(own_pid, &surf.monitor);
            if in_fs != surf.was_fullscreen {
                surf.was_fullscreen = in_fs;
                needs_render = true;
            }
            let has_max = !in_fs && is_monitor_window_maximized(own_pid, &surf.monitor);
            if has_max != surf.was_maximized {
                surf.was_maximized = has_max;
                needs_render = true;
            }

            let (mb_anim, mb_act) = surf.menubar.step_and_render(
                dt,
                &config.menubar,
                &palette,
                in_fs,
                has_max,
                cursor_phys,
                is_desktop_icons_hidden(),
                usb_drives.len(),
                top_alert_ref,
                control_center.is_open(),
                needs_render || theme_changed,
            );
            any_menubar_anim |= mb_anim;
            if let Some(a) = mb_act {
                pending_mb_action = Some((idx, a));
            }

            surf.model.update_cursor(cursor_local, in_fs, has_max);

            let want_interactive = surf.model.is_cursor_interactive(cursor_local)
                && !(lbutton_down && surf.is_click_through);
            if want_interactive == surf.is_click_through {
                surf.is_click_through = !want_interactive;
                set_window_click_through(surf.dock_hwnd, surf.is_click_through);
            }
            any_interactive |= want_interactive;

            if animating || needs_render {
                let (frame, still_active) = surf.model.step(dt);
                let sources = collect_item_sources(&surf.model);
                match surf.renderer.render_frame(
                    &frame,
                    &palette,
                    surf.model.config.appearance.icon_style,
                    surf.model.config.appearance.apple_builtin_icons,
                    &mut icons,
                    &sources,
                ) {
                    Ok(true) => {}
                    Ok(false) => device_lost = true,
                    Err(_) => {}
                }
                any_dock_anim |= still_active;
            }

            if hovered_dock_info.is_none()
                && let Some(hidx) = surf.model.last_frame().hovered_index
                && let Some(item) = surf.model.items.get(hidx)
                && item.kind == DockItemKind::App
                && item.is_running()
                && let Some(rect) = surf.model.item_rect_by_id(item.id)
            {
                hovered_dock_info = Some((
                    surf.monitor,
                    item.id,
                    item.window_handles.clone(),
                    local_to_monitor_rect(rect, surf.strip_origin, surf.monitor),
                ));
            }
        }
        needs_render = false;

        // Handle menu bar actions after releasing mutable borrow on `surfaces`.
        if let Some((idx, mb_act)) = pending_mb_action {
            let mon = surfaces[idx].monitor;
            let final_act = if matches!(mb_act, MenuBarAction::OpenSystemMenu) {
                surfaces[idx].menubar.show_system_menu(
                    is_native_taskbar_hidden(),
                    is_desktop_icons_hidden(),
                    config.widgets.enabled,
                )
            } else {
                Some(mb_act)
            };
            if let Some(act) = final_act {
                match act {
                    MenuBarAction::OpenSpotlight => {
                        control_center.close();
                        spotlight.set_monitor(mon);
                        let rw = collect_window_titles(&groups);
                        spotlight.open(&config, &rw, now);
                    }
                    MenuBarAction::ToggleControlCenter => {
                        spotlight.close();
                        usb_drives = devices::list_removable_drives();
                        let vis_keys: HashSet<String> =
                            groups.iter().map(|g| g.key.0.clone()).collect();
                        bg_apps = devices::list_background_tray_apps(&vis_keys);
                        control_center.toggle(mon, config.menubar.height, now);
                    }
                    MenuBarAction::FocusNotification(key_str) => {
                        focus_alert(&mut alerts, &mut surfaces, &AppKey(key_str));
                    }
                    MenuBarAction::ToggleNativeTaskbar => {
                        set_native_taskbar_hidden(
                            !is_native_taskbar_hidden(),
                            config.behavior.expand_work_area,
                        );
                    }
                    MenuBarAction::ToggleDesktopIcons => {
                        let next = !is_desktop_icons_hidden();
                        set_desktop_icons_hidden(next);
                        config.widgets.hide_desktop_icons = next;
                        apply_config_to_surfaces(&mut surfaces, &config);
                        save_config_quiet(&config, &config_path);
                    }
                    MenuBarAction::ToggleWidget => {
                        config.widgets.enabled = !config.widgets.enabled;
                        apply_config_to_surfaces(&mut surfaces, &config);
                        save_config_quiet(&config, &config_path);
                    }
                    MenuBarAction::ReloadConfig => {
                        if let Some(new_cfg) = reload_config(
                            host_hwnd,
                            &config_path,
                            &gfx,
                            hinstance.into(),
                            dock_class,
                            &mut surfaces,
                            &mut preview,
                            &mut genie,
                            &mut spotlight,
                            &mut control_center,
                            &mut widget,
                            &mut icons,
                        ) {
                            config = new_cfg;
                            sync_all_surfaces(&mut surfaces, &groups, focused_hwnd, &alerts);
                        }
                    }
                    MenuBarAction::OpenConfigDir => open_config_dir(&config_path),
                    MenuBarAction::OpenSettings => input_sim::open_windows_settings(),
                    MenuBarAction::LockScreen => input_sim::lock_workstation(),
                    MenuBarAction::Exit => break,
                    MenuBarAction::OpenSystemMenu => {}
                }
                needs_render = true;
            }
        }

        // Control Center tick.
        let (cc_anim, cc_action) = control_center.tick(
            dt,
            now,
            &usb_drives,
            &bg_apps,
            &alerts,
            is_desktop_icons_hidden(),
            is_native_taskbar_hidden(),
            &palette,
        );
        if let Some(act) = cc_action {
            match act {
                ControlCenterAction::OpenQuickSettings => input_sim::open_quick_settings(),
                ControlCenterAction::OpenSystemTray => input_sim::open_system_tray_overflow(),
                ControlCenterAction::ToggleDesktopIcons => {
                    let next = !is_desktop_icons_hidden();
                    set_desktop_icons_hidden(next);
                    config.widgets.hide_desktop_icons = next;
                    apply_config_to_surfaces(&mut surfaces, &config);
                    save_config_quiet(&config, &config_path);
                }
                ControlCenterAction::ToggleNativeTaskbar => {
                    set_native_taskbar_hidden(
                        !is_native_taskbar_hidden(),
                        config.behavior.expand_work_area,
                    );
                }
                ControlCenterAction::EjectDrive(letter) => match devices::eject_drive(letter) {
                    Ok(msg) => {
                        control_center.set_status_toast(msg, now);
                        usb_drives = devices::list_removable_drives();
                    }
                    Err(err) => {
                        control_center.set_status_toast(err, now);
                        input_sim::open_safe_remove_hardware();
                    }
                },
                ControlCenterAction::OpenSafeRemoveDialog => input_sim::open_safe_remove_hardware(),
                ControlCenterAction::ActivateBackgroundApp { exe_path, exe_name } => {
                    if let Some(g) = groups.iter().find(|g| g.key.0 == exe_name) {
                        activate_or_toggle_group(&g.hwnds, false);
                    } else if !exe_path.is_empty() {
                        launch_app(&exe_path, None);
                    }
                }
                ControlCenterAction::FocusNotification(key) => {
                    focus_alert(&mut alerts, &mut surfaces, &key);
                }
            }
            needs_render = true;
        }

        // Desktop Widget tick (primary monitor).
        if let Some((wx, wy)) = widget.tick(&config.widgets, &palette, theme_changed) {
            config.widgets.x = Some(wx);
            config.widgets.y = Some(wy);
            apply_config_to_surfaces(&mut surfaces, &config);
            save_config_quiet(&config, &config_path);
        }

        // Spotlight tick.
        let rw_for_spotlight = if spotlight.is_open() {
            collect_window_titles(&groups)
        } else {
            Vec::new()
        };
        let (spot_anim, spot_action) =
            spotlight.tick(dt, now, &config, &rw_for_spotlight, &palette);
        if let Some(s_act) = spot_action {
            match s_act {
                SpotlightAction::Launch { target, args } => launch_app(&target, args.as_deref()),
                SpotlightAction::FocusWindow { hwnd: target_raw } => {
                    if config.window_animation.enabled
                        && unsafe { IsIconic(HWND(target_raw as *mut _)) }.as_bool()
                    {
                        let surf = &surfaces[cursor_mon_idx];
                        let anchor = surf
                            .model
                            .item_rect_by_hwnd(target_raw)
                            .map(|r| local_to_monitor_rect(r, surf.strip_origin, surf.monitor))
                            .unwrap_or_else(|| default_bottom_anchor(surf.monitor));
                        genie.start_restore(
                            surf.monitor,
                            target_raw,
                            anchor,
                            config.window_animation.duration_ms,
                            now,
                        );
                    } else {
                        activate_or_toggle_group(&[target_raw], false);
                    }
                }
                SpotlightAction::CopyText(text) => input_sim::copy_text_to_clipboard(host_hwnd, &text),
                SpotlightAction::Command(cmd) => match cmd {
                    SystemCommand::LockScreen => input_sim::lock_workstation(),
                    SystemCommand::ShowDesktop => input_sim::toggle_show_desktop(),
                    SystemCommand::MissionControl => input_sim::open_mission_control(),
                    SystemCommand::ToggleTaskbar => {
                        set_native_taskbar_hidden(
                            !is_native_taskbar_hidden(),
                            config.behavior.expand_work_area,
                        );
                    }
                    SystemCommand::ToggleDesktopIcons => {
                        let next = !is_desktop_icons_hidden();
                        set_desktop_icons_hidden(next);
                        config.widgets.hide_desktop_icons = next;
                        apply_config_to_surfaces(&mut surfaces, &config);
                        save_config_quiet(&config, &config_path);
                    }
                    SystemCommand::ToggleWidget => {
                        config.widgets.enabled = !config.widgets.enabled;
                        apply_config_to_surfaces(&mut surfaces, &config);
                        save_config_quiet(&config, &config_path);
                    }
                    SystemCommand::ReloadConfig => {
                        if let Some(new_cfg) = reload_config(
                            host_hwnd,
                            &config_path,
                            &gfx,
                            hinstance.into(),
                            dock_class,
                            &mut surfaces,
                            &mut preview,
                            &mut genie,
                            &mut spotlight,
                            &mut control_center,
                            &mut widget,
                            &mut icons,
                        ) {
                            config = new_cfg;
                            sync_all_surfaces(&mut surfaces, &groups, focused_hwnd, &alerts);
                        }
                    }
                    SystemCommand::OpenSettings => input_sim::open_windows_settings(),
                    SystemCommand::ExitSilkDock => break,
                },
            }
            needs_render = true;
        }

        // Hover live window thumbnail preview tick (routed to the hovered monitor).
        let pv_arg = if let Some((mon, id, ref hwnds, rect)) = hovered_dock_info {
            preview.ensure_monitor(mon);
            Some((id, hwnds.as_slice(), rect))
        } else {
            None
        };
        let (preview_anim, preview_action) = preview.tick(
            dt,
            now,
            config.preview.enabled && !spotlight.is_open() && !control_center.is_open() && !genie.is_animating(),
            config.preview.hover_delay_ms,
            pv_arg,
            cursor_phys,
            &palette,
        );
        if let Some(p_act) = preview_action {
            match p_act {
                PreviewAction::ActivateWindow {
                    hwnd: target_raw,
                    anchor_rect,
                } => {
                    if config.window_animation.enabled
                        && unsafe { IsIconic(HWND(target_raw as *mut _)) }.as_bool()
                    {
                        let mon = hovered_dock_info
                            .as_ref()
                            .map(|(m, _, _, _)| *m)
                            .unwrap_or(surfaces[0].monitor);
                        genie.start_restore(
                            mon,
                            target_raw,
                            anchor_rect,
                            config.window_animation.duration_ms,
                            now,
                        );
                    } else {
                        activate_or_toggle_group(&[target_raw], false);
                    }
                }
                PreviewAction::ClosedWindow => {
                    PENDING_EVENTS.with(|c| c.borrow_mut().windows_dirty = true);
                }
            }
            needs_render = true;
        }

        // GPU device lost recovery across shared GraphicsCore and all monitors.
        if device_lost {
            let dispatcher = gfx.clone_dispatcher();
            icons.clear();
            if let Ok(new_gfx) = GraphicsCore::new(Some(dispatcher)) {
                gfx = new_gfx;
                let mons = enumerate_all_monitors();
                if let Ok(rebuilt) =
                    build_monitor_surfaces(&gfx, hinstance.into(), dock_class, &mons, &config)
                {
                    surfaces = rebuilt;
                    sync_all_surfaces(&mut surfaces, &groups, focused_hwnd, &alerts);
                    let pm = surfaces[0].monitor;
                    if let Ok(pv) = WindowPreviewPopup::new(&gfx, hinstance.into(), pm) {
                        preview = pv;
                    }
                    if let Ok(ga) = GenieAnimator::new(&gfx, hinstance.into(), pm) {
                        genie = ga;
                    }
                    if let Ok(sp) = SpotlightModal::new(&gfx, hinstance.into(), pm) {
                        spotlight = sp;
                    }
                    if let Ok(cc) = ControlCenterPopup::new(&gfx, hinstance.into(), pm) {
                        control_center = cc;
                    }
                    if let Ok(wg) = DesktopWidget::new(
                        &gfx,
                        hinstance.into(),
                        pm,
                        &config.widgets,
                        config.menubar.height,
                    ) {
                        widget = wg;
                    }
                }
            }
        }

        let genie_anim = genie.tick(now, &palette);

        animating = any_dock_anim
            || any_menubar_anim
            || preview_anim
            || genie_anim
            || spot_anim
            || cc_anim
            || any_interactive;

        if animating {
            if idle_timer_running {
                unsafe {
                    let _ = KillTimer(Some(host_hwnd), TIMER_IDLE_POLL);
                }
                idle_timer_running = false;
            }
            unsafe {
                let _ = DwmFlush();
            }
        }
    }

    cleanup_before_exit(host_hwnd, config.behavior.restore_desktop_icons_on_exit);
    Ok(())
}

fn build_monitor_surfaces(
    gfx: &GraphicsCore,
    hinstance: HINSTANCE,
    dock_class: PCWSTR,
    monitors: &[MonitorMetrics],
    config: &DockConfig,
) -> Result<Vec<MonitorSurface>> {
    let mut out = Vec::with_capacity(monitors.len());
    for &mon in monitors {
        out.push(MonitorSurface::new(gfx, hinstance, dock_class, mon, config)?);
    }
    Ok(out)
}

fn apply_config_to_surfaces(surfaces: &mut [MonitorSurface], config: &DockConfig) {
    for surf in surfaces {
        surf.model.set_config(config.clone());
    }
}

fn sync_all_surfaces(
    surfaces: &mut [MonitorSurface],
    groups: &[RunningWindowGroup],
    focused_hwnd: Option<usize>,
    alerts: &[NotificationAlert],
) {
    let active_app_name = focused_hwnd
        .and_then(|fh| groups.iter().find(|g| g.hwnds.contains(&fh)))
        .map(|g| g.label.clone())
        .unwrap_or_else(|| "桌面".to_string());

    for surf in surfaces {
        surf.model.sync_running_windows(groups, focused_hwnd);
        for a in alerts {
            surf.model.set_unread_badge(&a.key, Some(a.unread_count));
        }
        surf.menubar.set_active_app(active_app_name.clone());
    }
}

fn upsert_alert(
    alerts: &mut Vec<NotificationAlert>,
    key: AppKey,
    app_name: String,
    exe_path: String,
    hwnd: Option<usize>,
    unread_count: u32,
    now: Instant,
) {
    if let Some(existing) = alerts.iter_mut().find(|a| a.key == key) {
        if unread_count > existing.unread_count || existing.unread_count == 0 {
            existing.unread_count = unread_count;
        }
        if hwnd.is_some() {
            existing.hwnd = hwnd;
        }
        if !exe_path.is_empty() {
            existing.exe_path = exe_path;
        }
        existing.updated_at = now;
    } else {
        alerts.push(NotificationAlert {
            key,
            app_name,
            exe_path,
            hwnd,
            unread_count,
            updated_at: now,
        });
    }
}

fn maybe_bounce_for_alert(
    surfaces: &mut [MonitorSurface],
    last_bounce_at: &mut HashMap<AppKey, Instant>,
    key: &AppKey,
    now: Instant,
) {
    let allow_bounce = last_bounce_at
        .get(key)
        .is_none_or(|t| now.duration_since(*t) >= Duration::from_secs(4));
    if allow_bounce {
        last_bounce_at.insert(key.clone(), now);
        for surf in surfaces {
            surf.model.trigger_attention_bounce_by_key(key);
        }
    }
}

fn focus_alert(alerts: &mut Vec<NotificationAlert>, surfaces: &mut [MonitorSurface], key: &AppKey) {
    let alert_opt = alerts.iter().position(|a| a.key == *key).map(|i| alerts.remove(i));
    for surf in surfaces {
        surf.model.clear_unread_badge(key);
    }
    if let Some(alert) = alert_opt {
        if let Some(hwnd_raw) = alert.hwnd {
            let h = HWND(hwnd_raw as *mut _);
            unsafe {
                if IsIconic(h).as_bool() {
                    let _ = ShowWindow(h, SW_RESTORE);
                } else {
                    let _ = ShowWindow(h, SW_SHOW);
                }
                let _ = SetForegroundWindow(h);
            }
        } else if !alert.exe_path.is_empty() {
            launch_app(&alert.exe_path, None);
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn reload_config(
    host_hwnd: HWND,
    config_path: &PathBuf,
    gfx: &GraphicsCore,
    hinstance: HINSTANCE,
    dock_class: PCWSTR,
    surfaces: &mut Vec<MonitorSurface>,
    preview: &mut WindowPreviewPopup,
    genie: &mut GenieAnimator,
    spotlight: &mut SpotlightModal,
    control_center: &mut ControlCenterPopup,
    widget: &mut DesktopWidget,
    icons: &mut IconCache,
) -> Option<DockConfig> {
    let content = std::fs::read_to_string(config_path).ok()?;
    let new_cfg = DockConfig::from_toml_str(&content).ok()?;

    set_native_taskbar_hidden(
        new_cfg.behavior.hide_native_taskbar,
        new_cfg.behavior.expand_work_area,
    );
    set_os_window_animation_disabled(new_cfg.behavior.disable_os_window_anim);
    set_desktop_icons_hidden(new_cfg.widgets.hide_desktop_icons);

    let spotlight_hotkey = new_cfg.spotlight.enabled && new_cfg.spotlight.hotkey_alt_space;
    unsafe {
        let _ = UnregisterHotKey(Some(host_hwnd), HOTKEY_SPOTLIGHT);
        if spotlight_hotkey {
            let _ = RegisterHotKey(
                Some(host_hwnd),
                HOTKEY_SPOTLIGHT,
                MOD_ALT | MOD_NOREPEAT,
                VK_SPACE.0 as u32,
            );
        }
    }

    let monitors = enumerate_all_monitors();
    if monitors.len() != surfaces.len() {
        if let Ok(rebuilt) = build_monitor_surfaces(gfx, hinstance, dock_class, &monitors, &new_cfg) {
            *surfaces = rebuilt;
        }
    } else {
        for (surf, mon) in surfaces.iter_mut().zip(monitors.iter()) {
            surf.monitor = *mon;
            surf.model.set_config(new_cfg.clone());
            surf.model.set_monitor_logical_size(mon.logical_size());
            surf.update_geometry();
        }
    }
    let pm = surfaces[0].monitor;
    preview.set_monitor(pm);
    genie.resize(pm);
    spotlight.invalidate_app_cache();
    spotlight.set_monitor(pm);
    control_center.set_monitor(pm);
    widget.update_layout(pm, &new_cfg.widgets, new_cfg.menubar.height);
    icons.clear();
    Some(new_cfg)
}

fn handle_dock_item_context_menu(
    hwnd: HWND,
    sx: i32,
    sy: i32,
    hwnds: &[usize],
    focused: bool,
    target: &str,
    args: Option<&str>,
) {
    let Ok(menu) = (unsafe { CreatePopupMenu() }) else {
        return;
    };
    unsafe {
        if !hwnds.is_empty() {
            let _ = AppendMenuW(menu, MF_STRING, DOCK_CTX_FOCUS, w!("切换到窗口"));
        }
        if !target.is_empty() {
            let _ = AppendMenuW(menu, MF_STRING, DOCK_CTX_NEW, w!("打开新窗口"));
        }
        if !hwnds.is_empty() {
            let _ = AppendMenuW(menu, MF_SEPARATOR, 0, None);
            let _ = AppendMenuW(menu, MF_STRING, DOCK_CTX_CLOSE_ALL, w!("关闭全部窗口"));
        }
        let _ = SetForegroundWindow(hwnd);
        let cmd = TrackPopupMenu(
            menu,
            TPM_LEFTALIGN | TPM_BOTTOMALIGN | TPM_NONOTIFY | TPM_RETURNCMD,
            sx,
            sy - 6,
            Some(0),
            hwnd,
            None,
        );
        let _ = DestroyMenu(menu);
        match cmd.0 as usize {
            DOCK_CTX_FOCUS => activate_or_toggle_group(hwnds, focused),
            DOCK_CTX_NEW => launch_app(target, args),
            DOCK_CTX_CLOSE_ALL => {
                for &raw in hwnds {
                    let _ = PostMessageW(Some(HWND(raw as *mut _)), WM_CLOSE, WPARAM(0), LPARAM(0));
                }
            }
            _ => {}
        }
    }
}

fn open_config_dir(config_path: &std::path::Path) {
    if let Some(dir) = config_path.parent() {
        let dir_h = HSTRING::from(dir.to_string_lossy().as_ref());
        unsafe {
            let _ = windows::Win32::UI::Shell::ShellExecuteW(
                None,
                w!("open"),
                PCWSTR(dir_h.as_ptr()),
                PCWSTR::null(),
                PCWSTR::null(),
                SW_SHOW,
            );
        }
    }
}

fn collect_window_titles(groups: &[RunningWindowGroup]) -> Vec<(String, usize)> {
    let mut list = Vec::new();
    for g in groups {
        for &raw in &g.hwnds {
            let hwnd = HWND(raw as *mut _);
            let len = unsafe { GetWindowTextLengthW(hwnd) };
            let title = if len > 0 {
                let mut buf = vec![0u16; (len as usize) + 1];
                let copied = unsafe { GetWindowTextW(hwnd, &mut buf) };
                if copied > 0 {
                    String::from_utf16_lossy(&buf[..copied as usize])
                } else {
                    g.label.clone()
                }
            } else {
                g.label.clone()
            };
            list.push((title, raw));
        }
    }
    list
}

fn local_to_monitor_rect(
    local: RectF,
    strip_origin: (i32, i32, i32, i32),
    monitor: MonitorMetrics,
) -> RectF {
    let dy = (strip_origin.1 - monitor.top) as f32 / monitor.scale;
    RectF::new(local.x, local.y + dy, local.w, local.h)
}

fn default_bottom_anchor(monitor: MonitorMetrics) -> RectF {
    let lw = monitor.width as f32 / monitor.scale;
    let lh = monitor.height as f32 / monitor.scale;
    RectF::new(lw * 0.5 - 24.0, lh - 56.0, 48.0, 48.0)
}

fn cleanup_before_exit(host_hwnd: HWND, restore_desktop: bool) {
    restore_native_taskbar_always();
    if restore_desktop {
        restore_desktop_icons_if_hidden();
    }
    unsafe {
        let _ = KillTimer(Some(host_hwnd), TIMER_IDLE_POLL);
        let _ = UnregisterHotKey(Some(host_hwnd), HOTKEY_TOGGLE_TASKBAR);
        let _ = UnregisterHotKey(Some(host_hwnd), HOTKEY_SPOTLIGHT);
        let _ = DestroyWindow(host_hwnd);
    }
}

fn save_config_quiet(config: &DockConfig, path: &PathBuf) {
    if let Ok(text) = config.to_toml_string() {
        let _ = std::fs::write(path, text);
    }
}

fn build_palette(config: &DockConfig, system_is_light: bool) -> DockPalette {
    let resolved = ResolvedTheme::resolve(config.appearance.theme, system_is_light);
    DockPalette::for_theme(resolved, config.appearance.glass_opacity)
}

fn collect_item_sources(model: &DockModel) -> Vec<(u64, String, Option<usize>)> {
    model
        .items
        .iter()
        .map(|i| {
            let icon_path = i.icon_override.clone().unwrap_or_else(|| i.target.clone());
            (i.id, icon_path, i.window_handles.first().copied())
        })
        .collect()
}

fn read_cursor_in_strip(
    cursor_phys: (i32, i32),
    origin: (i32, i32, i32, i32),
    scale: f32,
) -> Option<(f32, f32)> {
    let (ox, oy, ow, oh) = origin;
    if cursor_phys.0 >= ox - 24
        && cursor_phys.0 <= ox + ow + 24
        && cursor_phys.1 >= oy - 48
        && cursor_phys.1 <= oy + oh + 8
    {
        let s = scale.max(0.5);
        Some((
            (cursor_phys.0 - ox) as f32 / s,
            (cursor_phys.1 - oy) as f32 / s,
        ))
    } else {
        None
    }
}

unsafe extern "system" fn host_wnd_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    let shell_msg = PENDING_EVENTS.with(|c| c.borrow().shell_hook_msg);
    if shell_msg != 0 && msg == shell_msg {
        if wparam.0 == HSHELL_FLASH && lparam.0 != 0 {
            PENDING_EVENTS.with(|c| c.borrow_mut().flashed_hwnds.push(lparam.0 as usize));
        }
        PENDING_EVENTS.with(|c| c.borrow_mut().windows_dirty = true);
        return LRESULT(0);
    }

    match msg {
        WM_APP_WINDOWS_CHANGED => {
            PENDING_EVENTS.with(|c| c.borrow_mut().windows_dirty = true);
            LRESULT(0)
        }
        WM_APP_WINDOW_MINIMIZED => {
            if wparam.0 != 0 {
                PENDING_EVENTS.with(|c| c.borrow_mut().minimized_hwnds.push(wparam.0));
            }
            PENDING_EVENTS.with(|c| c.borrow_mut().windows_dirty = true);
            LRESULT(0)
        }
        WM_DEVICECHANGE => {
            PENDING_EVENTS.with(|c| c.borrow_mut().devices_dirty = true);
            LRESULT(0)
        }
        WM_DISPLAYCHANGE | WM_DPICHANGED => {
            PENDING_EVENTS.with(|c| c.borrow_mut().display_dirty = true);
            LRESULT(0)
        }
        WM_SETTINGCHANGE => {
            PENDING_EVENTS.with(|c| c.borrow_mut().theme_dirty = true);
            LRESULT(0)
        }
        WM_TRAY_CALLBACK => {
            let event = (lparam.0 & 0xFFFF) as u32;
            if event == WM_RBUTTONUP || event == WM_CONTEXTMENU_MSG {
                PENDING_EVENTS.with(|c| c.borrow_mut().tray_menu_requested = true);
            }
            LRESULT(0)
        }
        WM_HOTKEY => {
            match wparam.0 as i32 {
                HOTKEY_TOGGLE_TASKBAR => {
                    PENDING_EVENTS.with(|c| c.borrow_mut().toggle_taskbar_hotkey = true);
                }
                HOTKEY_SPOTLIGHT => {
                    PENDING_EVENTS.with(|c| c.borrow_mut().toggle_spotlight_hotkey = true);
                }
                _ => {}
            }
            LRESULT(0)
        }
        WM_TIMER => LRESULT(0),
        WM_COMMAND => {
            if wparam.0 == WM_APP_WAKE_LOOP as usize {
                return LRESULT(0);
            }
            unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) }
        }
        WM_QUERYENDSESSION => {
            restore_native_taskbar_always();
            restore_desktop_icons_if_hidden();
            LRESULT(1)
        }
        WM_ENDSESSION => {
            restore_native_taskbar_always();
            restore_desktop_icons_if_hidden();
            LRESULT(0)
        }
        WM_DESTROY => {
            restore_native_taskbar_always();
            restore_desktop_icons_if_hidden();
            PENDING_EVENTS.with(|c| c.borrow_mut().quit = true);
            unsafe { PostQuitMessage(0) };
            LRESULT(0)
        }
        _ => unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) },
    }
}

unsafe extern "system" fn dock_wnd_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    match msg {
        WM_LBUTTONDOWN => {
            let mut pt = POINT::default();
            if unsafe { GetCursorPos(&mut pt) }.is_ok() {
                PENDING_EVENTS.with(|c| {
                    c.borrow_mut().left_click = Some((hwnd.0 as isize, pt.x, pt.y));
                });
            }
            LRESULT(0)
        }
        WM_RBUTTONDOWN => {
            let mut pt = POINT::default();
            if unsafe { GetCursorPos(&mut pt) }.is_ok() {
                PENDING_EVENTS.with(|c| {
                    c.borrow_mut().right_click = Some((hwnd.0 as isize, pt.x, pt.y));
                });
            }
            LRESULT(0)
        }
        _ => unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) },
    }
}
