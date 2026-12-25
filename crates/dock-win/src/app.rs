use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::time::{Duration, Instant};

use dock_core::{
    AppKey, BounceMode, CornerAction, DockConfig, DockItemKind, DockModel, DockPalette,
    MenuBarConfig, MenuBarPosition, PinnedApp, RectF, ResolvedTheme, RunningWindowGroup,
    SpotlightAction, SystemCommand, merge_pinned_apps, parse_unread_count_from_title,
    reconcile_windows_pin_diff,
};
use windows::Win32::Foundation::{HINSTANCE, HWND, LPARAM, LRESULT, POINT, WPARAM};
use windows::Win32::Graphics::Dwm::DwmFlush;
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::Input::KeyboardAndMouse::{
    GetAsyncKeyState, MOD_ALT, MOD_CONTROL, MOD_NOREPEAT, MOD_SHIFT, RegisterHotKey,
    UnregisterHotKey, VK_LBUTTON, VK_SPACE,
};
use windows::Win32::UI::WindowsAndMessaging::{
    AppendMenuW, CreatePopupMenu, CreateWindowExW, DefWindowProcW, DeregisterShellHookWindow,
    DestroyMenu, DestroyWindow, DispatchMessageW, GetCursorPos, GetMessageW, GetWindowTextLengthW,
    GetWindowTextW, HWND_TOPMOST, IsIconic, IsWindowVisible, KillTimer, LoadCursorW, MF_SEPARATOR,
    MF_STRING, MSG, PM_REMOVE, PeekMessageW, PostMessageW, PostQuitMessage, RegisterClassW,
    RegisterShellHookWindow, RegisterWindowMessageW, SW_SHOW, SWP_NOACTIVATE, SWP_SHOWWINDOW,
    SetForegroundWindow, SetTimer, SetWindowPos, TPM_BOTTOMALIGN, TPM_LEFTALIGN, TPM_NONOTIFY,
    TPM_RETURNCMD, TrackPopupMenu, TranslateMessage, WM_APP, WM_CLOSE, WM_COMMAND, WM_DESTROY,
    WM_DEVICECHANGE, WM_DISPLAYCHANGE, WM_DPICHANGED, WM_ENDSESSION, WM_HOTKEY, WM_LBUTTONDOWN,
    WM_QUERYENDSESSION, WM_QUIT, WM_RBUTTONDOWN, WM_RBUTTONUP, WM_SETTINGCHANGE, WM_TIMER,
    WNDCLASSW, WS_EX_LAYERED, WS_EX_NOACTIVATE, WS_EX_NOREDIRECTIONBITMAP, WS_EX_TOOLWINDOW,
    WS_EX_TOPMOST, WS_EX_TRANSPARENT, WS_POPUP, WS_VISIBLE,
};
use windows::core::{HSTRING, PCWSTR, Result, w};

use crate::compositor::CompositorRenderer;
use crate::control_center::{ControlCenterAction, ControlCenterPopup, NotificationAlert};
use crate::desktop::{restore_desktop_icons_if_hidden, set_desktop_icons_hidden};
use crate::devices::{self, BackgroundApp, RemovableDrive};
use crate::fullscreen::{is_foreground_fullscreen, is_monitor_window_maximized};
use crate::graphics::GraphicsCore;
use crate::hot_corners::HotCornersTracker;
use crate::icons::IconCache;
use crate::input_sim;
use crate::launchpad::{LaunchpadAction, LaunchpadOverlay};
use crate::mac_desktop::{DesktopAction, MacDesktopIcons};
use crate::menubar::{MenuBarAction, TopMenuBar};
use crate::preview::{PreviewAction, WindowPreviewPopup};
use crate::spotlight::SpotlightModal;
use crate::taskbar::{
    TaskbarGuard, enforce_native_taskbar_hidden, is_native_taskbar_hidden,
    restore_native_taskbar_always, set_native_taskbar_hidden,
};
use crate::tray::{
    CMD_EXIT, CMD_OPEN_CONFIG_DIR, CMD_OPEN_SPOTLIGHT, CMD_RELOAD_CONFIG, CMD_SYNC_TASKBAR_PINS,
    CMD_TOGGLE_AUTO_HIDE, CMD_TOGGLE_DESKTOP_ICONS, CMD_TOGGLE_MENUBAR, CMD_TOGGLE_MENUBAR_POS,
    CMD_TOGGLE_TASKBAR, CMD_TOGGLE_WIDGET, TrayIcon, TrayMenuState, WM_TRAY_CALLBACK,
};
use crate::widgets::DesktopWidget;
use crate::win_util::{
    MonitorMetrics, TaskbarPinWatcher, WM_APP_PINNED_CHANGED, default_config_path,
    detect_default_pinned_apps, enumerate_all_monitors, is_system_light_theme,
    monitor_containing_point, read_windows_taskbar_pinned_apps, set_window_click_through,
    taskbar_pin_fingerprint,
};
use crate::window_anim::GenieAnimator;
use crate::windows_tracker::{
    WM_APP_WINDOWS_CHANGED, WindowEventHooks, activate_or_toggle_group,
    activate_running_app_by_exe, clear_windows_dirty, enumerate_running_groups, exe_matches_alias,
    force_activate_window, get_window_title_and_rect, has_valid_normal_placement,
    is_multi_instance_risk_im, is_process_running_by_exe, is_qt_or_electron_tray_app, launch_app,
    query_hwnd_exe_and_title, restore_minimized_window_safe, spawn_open_system_tray_overflow,
};

const WM_CONTEXTMENU_MSG: u32 = 0x007B;
const HSHELL_FLASH: usize = 0x8006;
const HOTKEY_TOGGLE_TASKBAR: i32 = 9001;
const HOTKEY_SPOTLIGHT: i32 = 9002;
const TIMER_IDLE_POLL: usize = 1;
const IDLE_POLL_MS: u32 = 12;
const WM_APP_WAKE_LOOP: u32 = WM_APP + 30;

const DOCK_CTX_FOCUS: usize = 3001;
const DOCK_CTX_NEW: usize = 3002;
const DOCK_CTX_CLOSE_ALL: usize = 3003;
const DOCK_CTX_PIN: usize = 3004;
const DOCK_CTX_UNPIN: usize = 3005;

const START_CTX_LAUNCHPAD: usize = 3101;
const START_CTX_NATIVE_START: usize = 3102;
const START_CTX_WIN_X: usize = 3103;

thread_local! {
    static PENDING_EVENTS: RefCell<PendingEvents> = RefCell::new(PendingEvents::default());
}

#[derive(Default)]
struct PendingEvents {
    windows_dirty: bool,
    display_dirty: bool,
    theme_dirty: bool,
    devices_dirty: bool,
    pinned_dirty: bool,
    taskbar_created: bool,
    flashed_hwnds: Vec<usize>,
    left_click: Option<(isize, i32, i32)>,
    right_click: Option<(isize, i32, i32)>,
    tray_menu_requested: bool,
    toggle_taskbar_hotkey: bool,
    toggle_spotlight_hotkey: bool,
    quit: bool,
    shell_hook_msg: u32,
    taskbar_created_msg: u32,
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
        effective_config: &DockConfig,
    ) -> Result<Self> {
        let model = DockModel::new(effective_config.clone(), monitor.logical_size());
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
        let menubar = TopMenuBar::new(gfx, hinstance, monitor, &effective_config.menubar)?;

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

    let win_pinned = read_windows_taskbar_pinned_apps();
    let cfg = DockConfig {
        pinned: if win_pinned.is_empty() {
            detect_default_pinned_apps()
        } else {
            Vec::new()
        },
        ..Default::default()
    };
    if let Some(parent) = path.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    if let Ok(toml_text) = cfg.to_toml_string() {
        let header = "# SilkDock v0.7 配置文件 — 修改后可通过托盘菜单「重新加载配置文件」即时生效\n# 快捷键: Ctrl+Alt+Shift+T 切换原生任务栏 | Alt+Space 打开 Spotlight 搜索\n\n";
        let _ = std::fs::write(&path, format!("{header}{toml_text}"));
    }
    (cfg, path)
}

fn menubar_safe_insets(menubar: &MenuBarConfig) -> (f32 /* top */, f32 /* right */) {
    if !menubar.enabled {
        return (0.0, 0.0);
    }
    match menubar.position {
        MenuBarPosition::Right => (8.0, menubar.side_width + 14.0),
        MenuBarPosition::Top => (menubar.height, 0.0),
    }
}

fn build_effective_config_with_win(base: &DockConfig, win_pinned: &[PinnedApp]) -> DockConfig {
    let mut effective = base.clone();
    if base.behavior.sync_windows_pinned && !win_pinned.is_empty() {
        effective.pinned = merge_pinned_apps(win_pinned, &base.pinned, &base.unpinned_keys);
    }
    effective
}

fn build_effective_config(base: &DockConfig) -> DockConfig {
    if base.behavior.sync_windows_pinned {
        let win_pinned = read_windows_taskbar_pinned_apps();
        build_effective_config_with_win(base, &win_pinned)
    } else {
        base.clone()
    }
}

fn sync_desktop_icon_mode(config: &DockConfig) {
    let hide_native = config.widgets.hide_desktop_icons || config.widgets.apple_desktop_icons;
    set_desktop_icons_hidden(hide_native);
}

fn dock_safe_height(config: &DockConfig) -> f32 {
    config.appearance.icon_size + config.appearance.pill_padding_y * 2.0 + config.appearance.bottom_margin + 12.0
}

pub fn run() -> Result<()> {
    let (mut config, config_path) = load_or_create_config();
    let _taskbar_guard = TaskbarGuard::new(
        config.behavior.hide_native_taskbar,
        config.behavior.expand_work_area,
    );
    sync_desktop_icon_mode(&config);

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
    let taskbar_created_msg = unsafe { RegisterWindowMessageW(w!("TaskbarCreated")) };
    PENDING_EVENTS.with(|ev| {
        let mut e = ev.borrow_mut();
        e.shell_hook_msg = shell_hook_msg;
        e.taskbar_created_msg = taskbar_created_msg;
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
    let _pin_watcher = TaskbarPinWatcher::start(host_hwnd);
    let mut tray = TrayIcon::new(host_hwnd);

    let init_win_pinned = read_windows_taskbar_pinned_apps();
    let mut last_win_pinned_keys: Vec<String> = init_win_pinned
        .iter()
        .map(|p| AppKey::from_target(&p.target).0)
        .collect();
    let mut last_pin_fingerprint = taskbar_pin_fingerprint();
    let mut last_pin_poll = Instant::now();
    let mut effective_config = build_effective_config_with_win(&config, &init_win_pinned);

    // Single shared GPU/Composition/Direct2D/DirectWrite device across ALL monitors & overlays.
    let mut gfx = GraphicsCore::new(None)?;
    let monitors = enumerate_all_monitors();
    let mut surfaces =
        build_monitor_surfaces(&gfx, hinstance.into(), dock_class, &monitors, &effective_config)?;
    let primary_mon = surfaces[0].monitor;

    let mut preview = WindowPreviewPopup::new(&gfx, hinstance.into(), primary_mon)?;
    let mut genie = GenieAnimator::new(&gfx, hinstance.into(), primary_mon)?;
    let mut spotlight = SpotlightModal::new(&gfx, hinstance.into(), primary_mon)?;
    let mut launchpad = LaunchpadOverlay::new(&gfx, hinstance.into(), primary_mon)?;
    let mut control_center = ControlCenterPopup::new(&gfx, hinstance.into(), primary_mon)?;
    let (mb_top, mb_right) = menubar_safe_insets(&config.menubar);
    let mut mac_desktop = MacDesktopIcons::new(
        &gfx,
        hinstance.into(),
        primary_mon,
        config.widgets.apple_desktop_icons && !config.widgets.hide_desktop_icons,
        mb_top,
        mb_right,
        dock_safe_height(&config),
    )?;
    let mut widget = DesktopWidget::new(
        &gfx,
        hinstance.into(),
        primary_mon,
        &config.widgets,
        mb_top,
        mb_right,
    )?;
    mac_desktop.set_widget_exclusion_rect(widget.screen_rect_phys());
    let mut hot_corners = HotCornersTracker::new();
    let mut icons = IconCache::new();

    let mut system_is_light = is_system_light_theme();
    let mut last_frame_time = Instant::now();
    let mut last_window_state_check = Instant::now() - Duration::from_secs(1);
    let mut idle_timer_running = false;
    let mut needs_render = true;
    let mut animating = false;
    let mut was_animating = false;

    let mut usb_drives: Vec<RemovableDrive> = devices::list_removable_drives();
    let mut bg_apps: Vec<BackgroundApp> = Vec::new();
    let mut alerts: Vec<NotificationAlert> = Vec::new();
    let mut last_bounce_at: HashMap<AppKey, Instant> = HashMap::new();

    let (mut groups, mut focused_hwnd) = enumerate_running_groups(own_pid);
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
                pinned_dirty: e.pinned_dirty,
                taskbar_created: e.taskbar_created,
                flashed_hwnds: std::mem::take(&mut e.flashed_hwnds),
                left_click: e.left_click.take(),
                right_click: e.right_click.take(),
                tray_menu_requested: e.tray_menu_requested,
                toggle_taskbar_hotkey: e.toggle_taskbar_hotkey,
                toggle_spotlight_hotkey: e.toggle_spotlight_hotkey,
                quit: e.quit,
                shell_hook_msg: e.shell_hook_msg,
                taskbar_created_msg: e.taskbar_created_msg,
            };
            e.windows_dirty = false;
            e.display_dirty = false;
            e.theme_dirty = false;
            e.devices_dirty = false;
            e.pinned_dirty = false;
            e.taskbar_created = false;
            e.tray_menu_requested = false;
            e.toggle_taskbar_hotkey = false;
            e.toggle_spotlight_hotkey = false;
            taken
        });

        if ev.quit {
            break;
        }

        let now = Instant::now();
        let raw_dt = now.duration_since(last_frame_time).as_secs_f32().min(0.05);
        let dt = if !was_animating {
            raw_dt.min(1.0 / 120.0)
        } else {
            raw_dt
        };
        last_frame_time = now;

        let mut cursor_pt = POINT::default();
        let cursor_phys = if unsafe { GetCursorPos(&mut cursor_pt) }.is_ok() {
            (cursor_pt.x, cursor_pt.y)
        } else {
            (-1000, -1000)
        };
        let all_monitors: Vec<MonitorMetrics> = surfaces.iter().map(|s| s.monitor).collect();
        let cursor_mon_idx = monitor_containing_point(&all_monitors, cursor_phys);
        let lbutton_down = (unsafe { GetAsyncKeyState(VK_LBUTTON.0 as i32) } as u16 & 0x8000) != 0;

        if ev.taskbar_created {
            tray.re_add();
            sync_desktop_icon_mode(&config);
            mac_desktop.ensure_desktop_layer();
            if is_native_taskbar_hidden() {
                enforce_native_taskbar_hidden();
            }
        }

        if ev.toggle_taskbar_hotkey {
            let hide = !is_native_taskbar_hidden();
            set_native_taskbar_hidden(hide, config.behavior.expand_work_area);
            needs_render = true;
        }

        if ev.toggle_spotlight_hotkey && config.spotlight.enabled {
            preview.hide_immediately();
            control_center.close();
            launchpad.close();
            spotlight.set_monitor(surfaces[cursor_mon_idx].monitor);
            let rw = collect_window_titles(&groups);
            spotlight.toggle(&config, &rw, now);
            needs_render = true;
        }

        if ev.devices_dirty {
            usb_drives = devices::list_removable_drives();
            needs_render = true;
        }

        let mut manual_sync_pins = false;
        if ev.tray_menu_requested {
            let state = TrayMenuState {
                native_taskbar_hidden: is_native_taskbar_hidden(),
                auto_hide: config.behavior.auto_hide,
                menubar_enabled: config.menubar.enabled,
                desktop_icons_hidden: config.widgets.hide_desktop_icons,
                widget_enabled: config.widgets.enabled,
            };
            if let Some(cmd) = tray.show_context_menu(&state) {
                match cmd {
                    CMD_OPEN_SPOTLIGHT => {
                        launchpad.close();
                        control_center.close();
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
                        effective_config = build_effective_config(&config);
                        apply_config_to_surfaces(&mut surfaces, &effective_config);
                        save_config_quiet(&config, &config_path);
                    }
                    CMD_TOGGLE_MENUBAR => {
                        config.menubar.enabled = !config.menubar.enabled;
                        effective_config = build_effective_config(&config);
                        apply_config_to_surfaces(&mut surfaces, &effective_config);
                        let (mb_top, mb_right) = menubar_safe_insets(&config.menubar);
                        let pm = surfaces[0].monitor;
                        mac_desktop.update_layout(pm, mb_top, mb_right, dock_safe_height(&config));
                        widget.update_layout(pm, &config.widgets, mb_top, mb_right);
                        mac_desktop.set_widget_exclusion_rect(widget.screen_rect_phys());
                        save_config_quiet(&config, &config_path);
                    }
                    CMD_TOGGLE_MENUBAR_POS => {
                        config.menubar.position = match config.menubar.position {
                            MenuBarPosition::Right => MenuBarPosition::Top,
                            MenuBarPosition::Top => MenuBarPosition::Right,
                        };
                        effective_config = build_effective_config(&config);
                        apply_config_to_surfaces(&mut surfaces, &effective_config);
                        for surf in &mut surfaces {
                            surf.update_geometry();
                        }
                        let (mb_top, mb_right) = menubar_safe_insets(&config.menubar);
                        let pm = surfaces[0].monitor;
                        mac_desktop.update_layout(pm, mb_top, mb_right, dock_safe_height(&config));
                        widget.update_layout(pm, &config.widgets, mb_top, mb_right);
                        mac_desktop.set_widget_exclusion_rect(widget.screen_rect_phys());
                        save_config_quiet(&config, &config_path);
                    }
                    CMD_TOGGLE_DESKTOP_ICONS => {
                        config.widgets.hide_desktop_icons = !config.widgets.hide_desktop_icons;
                        sync_desktop_icon_mode(&config);
                        effective_config = build_effective_config(&config);
                        apply_config_to_surfaces(&mut surfaces, &effective_config);
                        save_config_quiet(&config, &config_path);
                    }
                    CMD_TOGGLE_WIDGET => {
                        config.widgets.enabled = !config.widgets.enabled;
                        effective_config = build_effective_config(&config);
                        apply_config_to_surfaces(&mut surfaces, &effective_config);
                        save_config_quiet(&config, &config_path);
                    }
                    CMD_SYNC_TASKBAR_PINS => {
                        icons.clear();
                        launchpad.invalidate_app_cache();
                        manual_sync_pins = true;
                    }
                    CMD_RELOAD_CONFIG => {
                        if let Some((new_base, new_eff)) = reload_config(
                            host_hwnd,
                            &config_path,
                            &gfx,
                            hinstance.into(),
                            dock_class,
                            &mut surfaces,
                            &mut preview,
                            &mut genie,
                            &mut spotlight,
                            &mut launchpad,
                            &mut control_center,
                            &mut mac_desktop,
                            &mut widget,
                            &mut icons,
                        ) {
                            config = new_base;
                            effective_config = new_eff;
                            last_pin_fingerprint = taskbar_pin_fingerprint();
                            last_win_pinned_keys = read_windows_taskbar_pinned_apps()
                                .iter()
                                .map(|p| AppKey::from_target(&p.target).0)
                                .collect();
                            last_pin_poll = now;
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

        if config.behavior.sync_windows_pinned
            && (ev.pinned_dirty
                || ev.taskbar_created
                || manual_sync_pins
                || now.duration_since(last_pin_poll) >= Duration::from_millis(2500))
        {
            last_pin_poll = now;
            let cur_fp = taskbar_pin_fingerprint();
            if ev.pinned_dirty || manual_sync_pins || cur_fp != last_pin_fingerprint {
                last_pin_fingerprint = cur_fp;
                let next_win_pinned = read_windows_taskbar_pinned_apps();
                let next_win_keys: Vec<String> = next_win_pinned
                    .iter()
                    .map(|p| AppKey::from_target(&p.target).0)
                    .collect();
                if reconcile_windows_pin_diff(&mut config, &last_win_pinned_keys, &next_win_keys) {
                    save_config_quiet(&config, &config_path);
                }
                last_win_pinned_keys = next_win_keys;
                effective_config = build_effective_config_with_win(&config, &next_win_pinned);
                apply_config_to_surfaces(&mut surfaces, &effective_config);
                launchpad.invalidate_app_cache();
                sync_all_surfaces(&mut surfaces, &groups, focused_hwnd, &alerts);
                needs_render = true;
            }
        }

        if ev.display_dirty {
            let new_monitors = enumerate_all_monitors();
            if is_native_taskbar_hidden() {
                enforce_native_taskbar_hidden();
                if config.behavior.expand_work_area {
                    crate::taskbar::set_expand_work_area(true);
                }
            }
            if let Ok(rebuilt) = build_monitor_surfaces(
                &gfx,
                hinstance.into(),
                dock_class,
                &new_monitors,
                &effective_config,
            ) {
                surfaces = rebuilt;
                sync_all_surfaces(&mut surfaces, &groups, focused_hwnd, &alerts);
                let pm = surfaces[0].monitor;
                let (mb_top, mb_right) = menubar_safe_insets(&config.menubar);
                preview.set_monitor(pm);
                genie.resize(pm);
                spotlight.set_monitor(pm);
                launchpad.set_monitor(pm);
                control_center.set_monitor(pm);
                mac_desktop.update_layout(pm, mb_top, mb_right, dock_safe_height(&config));
                widget.update_layout(pm, &config.widgets, mb_top, mb_right);
                mac_desktop.set_widget_exclusion_rect(widget.screen_rect_phys());
                icons.clear();
            }
            last_window_state_check = now - Duration::from_secs(1);
            needs_render = true;
        }

        let theme_changed = ev.theme_dirty;
        if theme_changed {
            system_is_light = is_system_light_theme();
            needs_render = true;
        }

        let palette = build_palette(&config, system_is_light);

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

            for g in &new_groups {
                for &raw in &g.hwnds {
                    let (title, _) = get_window_title_and_rect(raw);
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

            if let Some(fh) = new_focus
                && let Some(fg_group) = new_groups.iter().find(|g| g.hwnds.contains(&fh))
            {
                alerts.retain(|a| a.key != fg_group.key);
            }

            groups = new_groups;
            focused_hwnd = new_focus;
            sync_all_surfaces(&mut surfaces, &groups, focused_hwnd, &alerts);
            needs_render = true;
        }

        // Refresh per-monitor fullscreen / maximized flags only on window events or every 120ms.
        let refresh_win_state = ev.windows_dirty
            || ev.display_dirty
            || now.duration_since(last_window_state_check) >= Duration::from_millis(120);
        if refresh_win_state {
            last_window_state_check = now;
            for surf in &mut surfaces {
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
            }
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
                        spotlight.close();
                        control_center.close();
                        launchpad.set_monitor(surf.monitor);
                        launchpad.toggle(&effective_config, now);
                        surf.model.trigger_bounce(pos, BounceMode::Tap);
                    } else if surf.model.items[pos].is_running() {
                        let hwnds = surf.model.items[pos].window_handles.clone();
                        let focused = surf.model.items[pos].focused;
                        let first_hwnd = hwnds[0];
                        let first_h = HWND(first_hwnd as *mut _);
                        let icon_screen_rect =
                            local_to_monitor_rect(item_icon_rect, surf.strip_origin, surf.monitor);
                        let is_iconic = unsafe { IsIconic(first_h) }.as_bool();
                        if config.window_animation.enabled
                            && hwnds.len() == 1
                            && focused
                            && !is_iconic
                        {
                            genie.start_minimize(
                                surf.monitor,
                                first_hwnd,
                                icon_screen_rect,
                                config.window_animation.duration_ms,
                            );
                        } else if config.window_animation.enabled
                            && is_iconic
                            && !is_qt_or_electron_tray_app(&clicked_key.0)
                        {
                            genie.start_restore(
                                surf.monitor,
                                first_hwnd,
                                icon_screen_rect,
                                config.window_animation.duration_ms,
                            );
                        } else if is_iconic && is_qt_or_electron_tray_app(&clicked_key.0) {
                            if unsafe { IsWindowVisible(first_h) }.as_bool()
                                && has_valid_normal_placement(first_h)
                            {
                                restore_minimized_window_safe(first_h);
                            } else {
                                let target = surf.model.items[pos].target.clone();
                                let args = surf.model.items[pos].args.clone();
                                activate_or_safely_launch(
                                    &groups,
                                    &clicked_key.0,
                                    &target,
                                    args.as_deref(),
                                    own_pid,
                                    host_hwnd.0 as isize,
                                    false,
                                );
                            }
                        } else {
                            activate_or_toggle_group(&hwnds, focused);
                        }
                        surf.model.trigger_bounce(pos, BounceMode::Tap);
                    } else {
                        let target = surf.model.items[pos].target.clone();
                        let args = surf.model.items[pos].args.clone();
                        let key_str = surf.model.items[pos].key.0.clone();
                        if !activate_or_safely_launch(
                            &groups,
                            &key_str,
                            &target,
                            args.as_deref(),
                            own_pid,
                            host_hwnd.0 as isize,
                            false,
                        ) {
                            surf.model.trigger_bounce(pos, BounceMode::Launch);
                        } else {
                            surf.model.trigger_bounce(pos, BounceMode::Tap);
                        }
                    }
                    needs_render = true;
                }
            }
        }

        // Handle Dock right clicks (with Start menu options, Pin / Unpin / clean native close).
        if let Some((target_hwnd_raw, sx, sy)) = ev.right_click
            && let Some(surf_idx) = surfaces
                .iter()
                .position(|s| s.dock_hwnd.0 as isize == target_hwnd_raw)
        {
            let surf_mon = surfaces[surf_idx].monitor;
            let surf_origin = surfaces[surf_idx].strip_origin;
            let surf_hwnd = surfaces[surf_idx].dock_hwnd;
            let local_x = (sx - surf_origin.0) as f32 / surf_mon.scale;
            let local_y = (sy - surf_origin.1) as f32 / surf_mon.scale;
            if let Some(layout_idx) = surfaces[surf_idx].model.last_frame().hit_test(local_x, local_y) {
                let item_id = surfaces[surf_idx].model.last_frame().items[layout_idx].id;
                let item_opt = surfaces[surf_idx]
                    .model
                    .items
                    .iter()
                    .find(|i| i.id == item_id)
                    .map(|it| {
                        (
                            it.kind,
                            it.key.0.clone(),
                            it.label.clone(),
                            it.pinned,
                            it.window_handles.clone(),
                            it.target.clone(),
                            it.args.clone(),
                            it.icon_override.clone(),
                            it.focused,
                        )
                    });
                if let Some((kind, key_str, label, pinned, hwnds, target, args, icon_ov, focused)) =
                    item_opt
                {
                    preview.hide_immediately();
                    if kind == DockItemKind::StartButton {
                        if let Some(cmd) = show_start_button_context_menu(surf_hwnd, sx, sy) {
                            match cmd {
                                START_CTX_LAUNCHPAD => {
                                    spotlight.close();
                                    control_center.close();
                                    launchpad.set_monitor(surf_mon);
                                    launchpad.open(&effective_config, now);
                                }
                                START_CTX_NATIVE_START => {
                                    launchpad.hide_immediately();
                                    input_sim::send_win_key();
                                    enforce_native_taskbar_hidden();
                                }
                                START_CTX_WIN_X => {
                                    launchpad.hide_immediately();
                                    input_sim::open_power_user_menu();
                                    enforce_native_taskbar_hidden();
                                }
                                _ => {}
                            }
                        }
                    } else if let Some(ctx_cmd) =
                        show_dock_item_context_menu(surf_hwnd, sx, sy, &hwnds, &target, pinned)
                    {
                        match ctx_cmd {
                            DOCK_CTX_FOCUS => activate_or_toggle_group(&hwnds, focused),
                            DOCK_CTX_NEW => launch_app(&target, args.as_deref()),
                            DOCK_CTX_CLOSE_ALL => {
                                for &raw in &hwnds {
                                    unsafe {
                                        let _ = PostMessageW(
                                            Some(HWND(raw as *mut _)),
                                            WM_CLOSE,
                                            WPARAM(0),
                                            LPARAM(0),
                                        );
                                    }
                                }
                            }
                            DOCK_CTX_PIN => {
                                pin_app_to_config(
                                    &mut config,
                                    PinnedApp {
                                        name: label,
                                        target,
                                        args,
                                        icon: icon_ov,
                                    },
                                );
                                effective_config = build_effective_config(&config);
                                apply_config_to_surfaces(&mut surfaces, &effective_config);
                                launchpad.invalidate_app_cache();
                                sync_all_surfaces(&mut surfaces, &groups, focused_hwnd, &alerts);
                                save_config_quiet(&config, &config_path);
                            }
                            DOCK_CTX_UNPIN => {
                                unpin_key_from_config(&mut config, &key_str);
                                effective_config = build_effective_config(&config);
                                apply_config_to_surfaces(&mut surfaces, &effective_config);
                                launchpad.invalidate_app_cache();
                                sync_all_surfaces(&mut surfaces, &groups, focused_hwnd, &alerts);
                                save_config_quiet(&config, &config_path);
                            }
                            _ => {}
                        }
                    }
                    needs_render = true;
                }
            }
        }

        // Hot Corners evaluated on whichever monitor currently holds the cursor.
        let cursor_mon = surfaces[cursor_mon_idx].monitor;
        let cursor_mon_fs = surfaces[cursor_mon_idx].was_fullscreen;
        if !spotlight.is_open()
            && !launchpad.is_open()
            && !control_center.is_open()
            && let Some(action) = hot_corners.update(
                cursor_phys,
                &cursor_mon,
                &all_monitors,
                &config.hot_corners,
                cursor_mon_fs,
                lbutton_down,
                now,
            )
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
                CornerAction::StartMenu => {
                    spotlight.close();
                    control_center.close();
                    launchpad.set_monitor(cursor_mon);
                    launchpad.toggle(&effective_config, now);
                }
                CornerAction::None => {}
            }
            needs_render = true;
        }

        let top_alert_owned: Option<(String, String, bool)> =
            alerts.iter().max_by_key(|a| a.updated_at).map(|a| {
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

            let in_fs = surf.was_fullscreen;
            let has_max = surf.was_maximized;

            let (mb_anim, mb_act) = surf.menubar.step_and_render(
                dt,
                &config.menubar,
                &palette,
                in_fs,
                has_max,
                cursor_phys,
                config.widgets.hide_desktop_icons,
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

        if let Some((idx, mb_act)) = pending_mb_action {
            let mon = surfaces[idx].monitor;
            let final_act = if matches!(mb_act, MenuBarAction::OpenSystemMenu) {
                surfaces[idx].menubar.show_system_menu(
                    is_native_taskbar_hidden(),
                    config.widgets.hide_desktop_icons,
                    config.widgets.enabled,
                )
            } else {
                Some(mb_act)
            };
            if let Some(act) = final_act {
                match act {
                    MenuBarAction::OpenSpotlight => {
                        control_center.close();
                        launchpad.close();
                        spotlight.set_monitor(mon);
                        let rw = collect_window_titles(&groups);
                        spotlight.open(&config, &rw, now);
                    }
                    MenuBarAction::ToggleControlCenter => {
                        spotlight.close();
                        launchpad.close();
                        usb_drives = devices::list_removable_drives();
                        let vis_keys: HashSet<String> =
                            groups.iter().map(|g| g.key.0.clone()).collect();
                        bg_apps = devices::list_background_tray_apps(&vis_keys);
                        control_center.toggle(mon, &config.menubar, now);
                    }
                    MenuBarAction::FocusNotification(key_str) => {
                        focus_alert(
                            &mut alerts,
                            &mut surfaces,
                            &AppKey(key_str),
                            own_pid,
                            host_hwnd.0 as isize,
                        );
                    }
                    MenuBarAction::ToggleNativeTaskbar => {
                        set_native_taskbar_hidden(
                            !is_native_taskbar_hidden(),
                            config.behavior.expand_work_area,
                        );
                    }
                    MenuBarAction::ToggleDesktopIcons => {
                        config.widgets.hide_desktop_icons = !config.widgets.hide_desktop_icons;
                        sync_desktop_icon_mode(&config);
                        effective_config = build_effective_config(&config);
                        apply_config_to_surfaces(&mut surfaces, &effective_config);
                        save_config_quiet(&config, &config_path);
                    }
                    MenuBarAction::ToggleWidget => {
                        config.widgets.enabled = !config.widgets.enabled;
                        effective_config = build_effective_config(&config);
                        apply_config_to_surfaces(&mut surfaces, &effective_config);
                        save_config_quiet(&config, &config_path);
                    }
                    MenuBarAction::TogglePosition => {
                        config.menubar.position = match config.menubar.position {
                            MenuBarPosition::Right => MenuBarPosition::Top,
                            MenuBarPosition::Top => MenuBarPosition::Right,
                        };
                        effective_config = build_effective_config(&config);
                        apply_config_to_surfaces(&mut surfaces, &effective_config);
                        for surf in &mut surfaces {
                            surf.update_geometry();
                        }
                        let (mb_top, mb_right) = menubar_safe_insets(&config.menubar);
                        let pm = surfaces[0].monitor;
                        mac_desktop.update_layout(pm, mb_top, mb_right, dock_safe_height(&config));
                        widget.update_layout(pm, &config.widgets, mb_top, mb_right);
                        mac_desktop.set_widget_exclusion_rect(widget.screen_rect_phys());
                        save_config_quiet(&config, &config_path);
                    }
                    MenuBarAction::ReloadConfig => {
                        if let Some((new_base, new_eff)) = reload_config(
                            host_hwnd,
                            &config_path,
                            &gfx,
                            hinstance.into(),
                            dock_class,
                            &mut surfaces,
                            &mut preview,
                            &mut genie,
                            &mut spotlight,
                            &mut launchpad,
                            &mut control_center,
                            &mut mac_desktop,
                            &mut widget,
                            &mut icons,
                        ) {
                            config = new_base;
                            effective_config = new_eff;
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

        // Control Center tick (single-instance safe activation for QQ / WeChat / Steam / etc.).
        let (cc_anim, cc_action) = control_center.tick(
            dt,
            now,
            &usb_drives,
            &bg_apps,
            &alerts,
            config.widgets.hide_desktop_icons,
            is_native_taskbar_hidden(),
            &palette,
        );
        if let Some(act) = cc_action {
            match act {
                ControlCenterAction::OpenQuickSettings => {
                    control_center.hide_immediately();
                    input_sim::open_quick_settings();
                }
                ControlCenterAction::OpenSystemTray => {
                    control_center.hide_immediately();
                    spawn_open_system_tray_overflow();
                }
                ControlCenterAction::ToggleDesktopIcons => {
                    config.widgets.hide_desktop_icons = !config.widgets.hide_desktop_icons;
                    sync_desktop_icon_mode(&config);
                    effective_config = build_effective_config(&config);
                    apply_config_to_surfaces(&mut surfaces, &effective_config);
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
                ControlCenterAction::OpenSafeRemoveDialog => {
                    control_center.hide_immediately();
                    input_sim::open_safe_remove_hardware();
                }
                ControlCenterAction::ActivateBackgroundApp { exe_path, exe_name } => {
                    control_center.hide_immediately();
                    activate_or_safely_launch(
                        &groups,
                        &exe_name,
                        &exe_path,
                        None,
                        own_pid,
                        host_hwnd.0 as isize,
                        true,
                    );
                }
                ControlCenterAction::FocusNotification(key) => {
                    control_center.hide_immediately();
                    focus_alert(&mut alerts, &mut surfaces, &key, own_pid, host_hwnd.0 as isize);
                }
            }
            needs_render = true;
        }

        // Apple Desktop Icons tick (wallpaper layer).
        let (desk_anim, desk_action) = mac_desktop.tick(
            dt,
            now,
            config.widgets.apple_desktop_icons && !config.widgets.hide_desktop_icons,
            &mut icons,
        );
        if let Some(d_act) = desk_action {
            match d_act {
                DesktopAction::LaunchItem {
                    path,
                    target_path,
                    args,
                    is_folder,
                    icon_screen_rect,
                    bitmap,
                    is_full_bleed,
                } => {
                    if config.window_animation.enabled {
                        genie.start_icon_launch_burst(
                            surfaces[0].monitor,
                            icon_screen_rect,
                            is_folder,
                            bitmap,
                            is_full_bleed,
                        );
                    }
                    let key_lower = AppKey::from_target(&target_path).0;
                    if !is_folder && !key_lower.is_empty() && !key_lower.ends_with(".lnk") {
                        activate_or_safely_launch(
                            &groups,
                            &key_lower,
                            &path,
                            args.as_deref(),
                            own_pid,
                            host_hwnd.0 as isize,
                            false,
                        );
                    } else {
                        launch_app(&path, None);
                    }
                }
                DesktopAction::PinToDock(pinned) => {
                    pin_app_to_config(&mut config, pinned);
                    effective_config = build_effective_config(&config);
                    apply_config_to_surfaces(&mut surfaces, &effective_config);
                    launchpad.invalidate_app_cache();
                    sync_all_surfaces(&mut surfaces, &groups, focused_hwnd, &alerts);
                    save_config_quiet(&config, &config_path);
                }
                DesktopAction::ToggleHideIcons => {
                    config.widgets.hide_desktop_icons = !config.widgets.hide_desktop_icons;
                    sync_desktop_icon_mode(&config);
                    save_config_quiet(&config, &config_path);
                }
                DesktopAction::SwitchToNativeDesktop => {
                    config.widgets.apple_desktop_icons = false;
                    sync_desktop_icon_mode(&config);
                    save_config_quiet(&config, &config_path);
                }
            }
            needs_render = true;
        }

        // Desktop Widget tick (primary monitor wallpaper layer).
        let prev_widget_rect = widget.screen_rect_phys();
        if let Some((wx, wy)) = widget.tick(&config.widgets, &palette, theme_changed) {
            config.widgets.x = Some(wx);
            config.widgets.y = Some(wy);
            effective_config = build_effective_config(&config);
            apply_config_to_surfaces(&mut surfaces, &effective_config);
            save_config_quiet(&config, &config_path);
        }
        let next_widget_rect = widget.screen_rect_phys();
        if next_widget_rect != prev_widget_rect {
            mac_desktop.set_widget_exclusion_rect(next_widget_rect);
        }

        // Apple Launchpad tick (replaces stiff default Windows Start Menu).
        let (lp_anim, lp_action) =
            launchpad.tick(dt, now, &effective_config, &palette, &mut icons);
        if let Some(l_act) = lp_action {
            match l_act {
                LaunchpadAction::LaunchApp {
                    target,
                    args,
                    exe_key,
                    icon_screen_rect,
                    bitmap,
                    is_full_bleed,
                } => {
                    if config.window_animation.enabled {
                        genie.start_icon_launch_burst(
                            surfaces[cursor_mon_idx].monitor,
                            icon_screen_rect,
                            false,
                            bitmap,
                            is_full_bleed,
                        );
                    }
                    activate_or_safely_launch(
                        &groups,
                        &exe_key,
                        &target,
                        args.as_deref(),
                        own_pid,
                        host_hwnd.0 as isize,
                        false,
                    );
                }
                LaunchpadAction::PinToDock(pinned) => {
                    pin_app_to_config(&mut config, pinned);
                    effective_config = build_effective_config(&config);
                    apply_config_to_surfaces(&mut surfaces, &effective_config);
                    launchpad.invalidate_app_cache();
                    sync_all_surfaces(&mut surfaces, &groups, focused_hwnd, &alerts);
                    save_config_quiet(&config, &config_path);
                }
                LaunchpadAction::RevealInExplorer(path) => input_sim::reveal_in_explorer(&path),
                LaunchpadAction::OpenSettings => input_sim::open_windows_settings(),
                LaunchpadAction::OpenExplorer => input_sim::open_explorer(),
                LaunchpadAction::OpenNativeStart => {
                    input_sim::send_win_key();
                    enforce_native_taskbar_hidden();
                }
                LaunchpadAction::LockScreen => input_sim::lock_workstation(),
                LaunchpadAction::Sleep => input_sim::sleep_workstation(),
                LaunchpadAction::Restart => input_sim::restart_workstation(),
                LaunchpadAction::Shutdown => input_sim::shutdown_workstation(),
            }
            needs_render = true;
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
                SpotlightAction::Launch { target, args } => {
                    let key_lower = AppKey::from_target(&target).0;
                    activate_or_safely_launch(
                        &groups,
                        &key_lower,
                        &target,
                        args.as_deref(),
                        own_pid,
                        host_hwnd.0 as isize,
                        false,
                    );
                }
                SpotlightAction::FocusWindow { hwnd: target_raw } => {
                    let is_tray_sensitive = groups
                        .iter()
                        .find(|g| g.hwnds.contains(&target_raw))
                        .is_some_and(|g| is_qt_or_electron_tray_app(&g.key.0));
                    if config.window_animation.enabled
                        && !is_tray_sensitive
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
                        config.widgets.hide_desktop_icons = !config.widgets.hide_desktop_icons;
                        sync_desktop_icon_mode(&config);
                        effective_config = build_effective_config(&config);
                        apply_config_to_surfaces(&mut surfaces, &effective_config);
                        save_config_quiet(&config, &config_path);
                    }
                    SystemCommand::ToggleWidget => {
                        config.widgets.enabled = !config.widgets.enabled;
                        effective_config = build_effective_config(&config);
                        apply_config_to_surfaces(&mut surfaces, &effective_config);
                        save_config_quiet(&config, &config_path);
                    }
                    SystemCommand::ReloadConfig => {
                        if let Some((new_base, new_eff)) = reload_config(
                            host_hwnd,
                            &config_path,
                            &gfx,
                            hinstance.into(),
                            dock_class,
                            &mut surfaces,
                            &mut preview,
                            &mut genie,
                            &mut spotlight,
                            &mut launchpad,
                            &mut control_center,
                            &mut mac_desktop,
                            &mut widget,
                            &mut icons,
                        ) {
                            config = new_base;
                            effective_config = new_eff;
                            sync_all_surfaces(&mut surfaces, &groups, focused_hwnd, &alerts);
                        }
                    }
                    SystemCommand::OpenSettings => input_sim::open_windows_settings(),
                    SystemCommand::ExitSilkDock => break,
                },
            }
            needs_render = true;
        }

        // Hover live window thumbnail preview tick.
        let pv_arg = if let Some((mon, id, ref hwnds, rect)) = hovered_dock_info {
            preview.ensure_monitor(mon);
            Some((id, hwnds.as_slice(), rect))
        } else {
            None
        };
        let (preview_anim, preview_action) = preview.tick(
            dt,
            now,
            config.preview.enabled
                && !spotlight.is_open()
                && !launchpad.is_open()
                && !control_center.is_open()
                && !genie.is_animating(),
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
                    let is_tray_sensitive = groups
                        .iter()
                        .find(|g| g.hwnds.contains(&target_raw))
                        .is_some_and(|g| is_qt_or_electron_tray_app(&g.key.0));
                    if config.window_animation.enabled
                        && !is_tray_sensitive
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
                        );
                    } else {
                        activate_or_toggle_group(&[target_raw], false);
                    }
                }
                PreviewAction::CloseWindow { hwnd: target_raw } => {
                    unsafe {
                        let _ = PostMessageW(
                            Some(HWND(target_raw as *mut _)),
                            WM_CLOSE,
                            WPARAM(0),
                            LPARAM(0),
                        );
                    }
                    PENDING_EVENTS.with(|c| c.borrow_mut().windows_dirty = true);
                }
            }
            needs_render = true;
        }

        // GPU device lost recovery across shared GraphicsCore and all surfaces.
        if device_lost {
            let dispatcher = gfx.clone_dispatcher();
            icons.clear();
            if let Ok(new_gfx) = GraphicsCore::new(Some(dispatcher)) {
                gfx = new_gfx;
                let mons = enumerate_all_monitors();
                if let Ok(rebuilt) = build_monitor_surfaces(
                    &gfx,
                    hinstance.into(),
                    dock_class,
                    &mons,
                    &effective_config,
                ) {
                    surfaces = rebuilt;
                    sync_all_surfaces(&mut surfaces, &groups, focused_hwnd, &alerts);
                    let pm = surfaces[0].monitor;
                    let (mb_top, mb_right) = menubar_safe_insets(&config.menubar);
                    if let Ok(pv) = WindowPreviewPopup::new(&gfx, hinstance.into(), pm) {
                        preview = pv;
                    }
                    if let Ok(ga) = GenieAnimator::new(&gfx, hinstance.into(), pm) {
                        genie = ga;
                    }
                    if let Ok(sp) = SpotlightModal::new(&gfx, hinstance.into(), pm) {
                        spotlight = sp;
                    }
                    if let Ok(lp) = LaunchpadOverlay::new(&gfx, hinstance.into(), pm) {
                        launchpad = lp;
                    }
                    if let Ok(cc) = ControlCenterPopup::new(&gfx, hinstance.into(), pm) {
                        control_center = cc;
                    }
                    if let Ok(md) = MacDesktopIcons::new(
                        &gfx,
                        hinstance.into(),
                        pm,
                        config.widgets.apple_desktop_icons && !config.widgets.hide_desktop_icons,
                        mb_top,
                        mb_right,
                        dock_safe_height(&config),
                    ) {
                        mac_desktop = md;
                    }
                    if let Ok(wg) = DesktopWidget::new(
                        &gfx,
                        hinstance.into(),
                        pm,
                        &config.widgets,
                        mb_top,
                        mb_right,
                    ) {
                        widget = wg;
                    }
                    mac_desktop.set_widget_exclusion_rect(widget.screen_rect_phys());
                }
            }
        }

        let genie_anim = genie.tick(now);

        animating = any_dock_anim
            || any_menubar_anim
            || preview_anim
            || genie_anim
            || spot_anim
            || lp_anim
            || cc_anim
            || desk_anim
            || any_interactive;
        was_animating = animating;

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

/// Restores already-running visible or tray-hidden apps (QQ/WeChat/Steam/etc.) without
/// spawning duplicate instances; falls back to launching only if not already running.
/// Returns `true` if an existing window was activated, `false` if launched/tray opened.
fn activate_or_safely_launch(
    groups: &[RunningWindowGroup],
    exe_name_lower: &str,
    exe_path: &str,
    args: Option<&str>,
    own_pid: u32,
    host_hwnd_raw: isize,
    from_tray_panel: bool,
) -> bool {
    if let Some(g) = groups
        .iter()
        .find(|g| exe_matches_alias(&g.key.0, exe_name_lower))
        && let Some(&raw) = g.hwnds.first()
    {
        let h = HWND(raw as *mut _);
        let is_iconic = unsafe { IsIconic(h) }.as_bool();
        let tray_im = is_qt_or_electron_tray_app(exe_name_lower);
        if tray_im && is_iconic {
            if unsafe { IsWindowVisible(h) }.as_bool() && has_valid_normal_placement(h) {
                restore_minimized_window_safe(h);
                return true;
            }
        } else {
            activate_or_toggle_group(&g.hwnds, false);
            return true;
        }
    }
    if !exe_name_lower.is_empty()
        && activate_running_app_by_exe(
            exe_name_lower,
            own_pid,
            host_hwnd_raw,
            from_tray_panel,
            (!exe_path.is_empty()).then_some(exe_path),
        )
    {
        return true;
    }
    if is_multi_instance_risk_im(exe_name_lower) && is_process_running_by_exe(exe_name_lower) {
        // Avoid spawning a second QQ/WeChat login window when already running in tray.
        return true;
    }
    if !exe_path.is_empty() {
        launch_app(exe_path, args);
    }
    false
}

fn pin_app_to_config(config: &mut DockConfig, pinned: PinnedApp) {
    let key = AppKey::from_target(&pinned.target).0;
    config.unpinned_keys.retain(|k| !k.eq_ignore_ascii_case(&key));
    if !config
        .pinned
        .iter()
        .any(|p| AppKey::from_target(&p.target).0 == key)
    {
        config.pinned.push(pinned);
    }
}

fn unpin_key_from_config(config: &mut DockConfig, key_lower: &str) {
    config
        .pinned
        .retain(|p| !AppKey::from_target(&p.target).0.eq_ignore_ascii_case(key_lower));
    if !config
        .unpinned_keys
        .iter()
        .any(|k| k.eq_ignore_ascii_case(key_lower))
    {
        config.unpinned_keys.push(key_lower.to_string());
    }
}

fn build_monitor_surfaces(
    gfx: &GraphicsCore,
    hinstance: HINSTANCE,
    dock_class: PCWSTR,
    monitors: &[MonitorMetrics],
    effective_config: &DockConfig,
) -> Result<Vec<MonitorSurface>> {
    let mut out = Vec::with_capacity(monitors.len());
    for &mon in monitors {
        out.push(MonitorSurface::new(gfx, hinstance, dock_class, mon, effective_config)?);
    }
    Ok(out)
}

fn apply_config_to_surfaces(surfaces: &mut [MonitorSurface], effective_config: &DockConfig) {
    for surf in surfaces {
        surf.model.set_config(effective_config.clone());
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

fn focus_alert(
    alerts: &mut Vec<NotificationAlert>,
    surfaces: &mut [MonitorSurface],
    key: &AppKey,
    own_pid: u32,
    host_hwnd_raw: isize,
) {
    let alert_opt = alerts
        .iter()
        .position(|a| a.key == *key)
        .map(|i| alerts.remove(i));
    for surf in surfaces {
        surf.model.clear_unread_badge(key);
    }
    if let Some(alert) = alert_opt {
        if let Some(hwnd_raw) = alert.hwnd {
            let hwnd = HWND(hwnd_raw as *mut _);
            let is_iconic = unsafe { IsIconic(hwnd) }.as_bool();
            let skip_raw_restore = is_qt_or_electron_tray_app(&alert.key.0) && is_iconic;
            if !skip_raw_restore {
                force_activate_window(hwnd);
                return;
            }
            if unsafe { IsWindowVisible(hwnd) }.as_bool() && has_valid_normal_placement(hwnd) {
                restore_minimized_window_safe(hwnd);
                return;
            }
        }
        if activate_running_app_by_exe(
            &alert.key.0,
            own_pid,
            host_hwnd_raw,
            true,
            (!alert.exe_path.is_empty()).then_some(alert.exe_path.as_str()),
        ) {
            return;
        }
        if !is_multi_instance_risk_im(&alert.key.0) && !alert.exe_path.is_empty() {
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
    launchpad: &mut LaunchpadOverlay,
    control_center: &mut ControlCenterPopup,
    mac_desktop: &mut MacDesktopIcons,
    widget: &mut DesktopWidget,
    icons: &mut IconCache,
) -> Option<(DockConfig, DockConfig)> {
    let content = std::fs::read_to_string(config_path).ok()?;
    let new_cfg = DockConfig::from_toml_str(&content).ok()?;
    let new_eff = build_effective_config(&new_cfg);

    set_native_taskbar_hidden(
        new_cfg.behavior.hide_native_taskbar,
        new_cfg.behavior.expand_work_area,
    );
    sync_desktop_icon_mode(&new_cfg);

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
        if let Ok(rebuilt) =
            build_monitor_surfaces(gfx, hinstance, dock_class, &monitors, &new_eff)
        {
            *surfaces = rebuilt;
        }
    } else {
        for (surf, mon) in surfaces.iter_mut().zip(monitors.iter()) {
            surf.monitor = *mon;
            surf.model.set_config(new_eff.clone());
            surf.model.set_monitor_logical_size(mon.logical_size());
            surf.update_geometry();
        }
    }
    let pm = surfaces[0].monitor;
    let (mb_top, mb_right) = menubar_safe_insets(&new_cfg.menubar);
    preview.set_monitor(pm);
    genie.resize(pm);
    spotlight.invalidate_app_cache();
    spotlight.set_monitor(pm);
    launchpad.invalidate_app_cache();
    launchpad.set_monitor(pm);
    control_center.set_monitor(pm);
    mac_desktop.update_layout(pm, mb_top, mb_right, dock_safe_height(&new_cfg));
    widget.update_layout(pm, &new_cfg.widgets, mb_top, mb_right);
    mac_desktop.set_widget_exclusion_rect(widget.screen_rect_phys());
    icons.clear();
    Some((new_cfg, new_eff))
}

fn show_start_button_context_menu(hwnd: HWND, sx: i32, sy: i32) -> Option<usize> {
    let menu = unsafe { CreatePopupMenu() }.ok()?;
    unsafe {
        let _ = AppendMenuW(
            menu,
            MF_STRING,
            START_CTX_LAUNCHPAD,
            w!("打开苹果启动台 (Launchpad)"),
        );
        let _ = AppendMenuW(menu, MF_SEPARATOR, 0, None);
        let _ = AppendMenuW(
            menu,
            MF_STRING,
            START_CTX_NATIVE_START,
            w!("打开 Windows 原生开始菜单"),
        );
        let _ = AppendMenuW(
            menu,
            MF_STRING,
            START_CTX_WIN_X,
            w!("打开 Windows 快捷菜单 (Win+X)"),
        );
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
        (cmd.0 > 0).then_some(cmd.0 as usize)
    }
}

fn show_dock_item_context_menu(
    hwnd: HWND,
    sx: i32,
    sy: i32,
    hwnds: &[usize],
    target: &str,
    pinned: bool,
) -> Option<usize> {
    let menu = unsafe { CreatePopupMenu() }.ok()?;
    unsafe {
        if !hwnds.is_empty() {
            let _ = AppendMenuW(menu, MF_STRING, DOCK_CTX_FOCUS, w!("切换到窗口"));
        }
        if !target.is_empty() {
            let _ = AppendMenuW(menu, MF_STRING, DOCK_CTX_NEW, w!("打开新窗口"));
            let _ = AppendMenuW(menu, MF_SEPARATOR, 0, None);
            if pinned {
                let _ = AppendMenuW(menu, MF_STRING, DOCK_CTX_UNPIN, w!("从 Dock 取消固定"));
            } else {
                let _ = AppendMenuW(menu, MF_STRING, DOCK_CTX_PIN, w!("固定到 Dock"));
            }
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
        (cmd.0 > 0).then_some(cmd.0 as usize)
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
        let _ = DeregisterShellHookWindow(host_hwnd);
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
    let (shell_msg, tb_created_msg) =
        PENDING_EVENTS.with(|c| {
            let e = c.borrow();
            (e.shell_hook_msg, e.taskbar_created_msg)
        });
    if shell_msg != 0 && msg == shell_msg {
        if wparam.0 == HSHELL_FLASH && lparam.0 != 0 {
            PENDING_EVENTS.with(|c| c.borrow_mut().flashed_hwnds.push(lparam.0 as usize));
        }
        PENDING_EVENTS.with(|c| c.borrow_mut().windows_dirty = true);
        return LRESULT(0);
    }
    if tb_created_msg != 0 && msg == tb_created_msg {
        PENDING_EVENTS.with(|c| c.borrow_mut().taskbar_created = true);
        return LRESULT(0);
    }

    match msg {
        WM_APP_WINDOWS_CHANGED => {
            PENDING_EVENTS.with(|c| c.borrow_mut().windows_dirty = true);
            LRESULT(0)
        }
        WM_APP_PINNED_CHANGED => {
            PENDING_EVENTS.with(|c| c.borrow_mut().pinned_dirty = true);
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
