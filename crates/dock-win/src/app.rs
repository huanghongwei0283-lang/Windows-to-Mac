use std::cell::RefCell;
use std::path::PathBuf;
use std::time::Instant;

use dock_core::{
    BounceMode, CornerAction, DockConfig, DockItemKind, DockModel, DockPalette, RectF,
    ResolvedTheme, SpotlightAction, SystemCommand,
};
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, WPARAM};
use windows::Win32::Graphics::Dwm::DwmFlush;
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::Input::KeyboardAndMouse::{
    GetAsyncKeyState, MOD_ALT, MOD_CONTROL, MOD_NOREPEAT, MOD_SHIFT, RegisterHotKey,
    UnregisterHotKey, VK_LBUTTON, VK_SPACE,
};
use windows::Win32::UI::WindowsAndMessaging::{
    AppendMenuW, CreatePopupMenu, CreateWindowExW, DefWindowProcW, DestroyMenu, DestroyWindow,
    DispatchMessageW, GWL_EXSTYLE, GetCursorPos, GetMessageW,
    GetWindowLongPtrW, GetWindowTextLengthW, GetWindowTextW, HWND_TOPMOST, IsIconic, KillTimer,
    LoadCursorW, MF_SEPARATOR, MF_STRING, MSG, PM_REMOVE, PeekMessageW, PostMessageW,
    PostQuitMessage, RegisterClassW, RegisterShellHookWindow, RegisterWindowMessageW, SW_SHOW,
    SWP_NOACTIVATE, SWP_SHOWWINDOW, SetForegroundWindow, SetTimer, SetWindowLongPtrW,
    SetWindowPos, TPM_BOTTOMALIGN, TPM_LEFTALIGN, TPM_NONOTIFY, TPM_RETURNCMD, TrackPopupMenu,
    TranslateMessage, WM_APP, WM_CLOSE, WM_COMMAND, WM_DESTROY, WM_DISPLAYCHANGE, WM_DPICHANGED,
    WM_ENDSESSION, WM_HOTKEY, WM_LBUTTONDOWN, WM_QUERYENDSESSION, WM_QUIT, WM_RBUTTONDOWN,
    WM_RBUTTONUP, WM_SETTINGCHANGE, WM_TIMER, WNDCLASSW, WS_EX_NOACTIVATE,
    WS_EX_NOREDIRECTIONBITMAP, WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_EX_TRANSPARENT, WS_POPUP,
    WS_VISIBLE,
};
use windows::core::{HSTRING, PCWSTR, Result, w};

use crate::compositor::CompositorRenderer;
use crate::desktop::{
    is_desktop_icons_hidden, restore_desktop_icons_if_hidden, set_desktop_icons_hidden,
};
use crate::fullscreen::is_foreground_fullscreen;
use crate::graphics::GraphicsCore;
use crate::hot_corners::HotCornersTracker;
use crate::icons::IconCache;
use crate::input_sim;
use crate::menubar::{MenuBarAction, TopMenuBar};
use crate::preview::{PreviewAction, WindowPreviewPopup};
use crate::spotlight::SpotlightModal;
use crate::taskbar::{
    TaskbarGuard, is_native_taskbar_hidden, restore_native_taskbar_always,
    set_native_taskbar_hidden,
};
use crate::tray::{
    CMD_EXIT, CMD_OPEN_CONFIG_DIR, CMD_OPEN_SPOTLIGHT, CMD_RELOAD_CONFIG, CMD_TOGGLE_AUTO_HIDE,
    CMD_TOGGLE_DESKTOP_ICONS, CMD_TOGGLE_MENUBAR, CMD_TOGGLE_TASKBAR, CMD_TOGGLE_WIDGET, TrayIcon,
    TrayMenuState, WM_TRAY_CALLBACK,
};
use crate::widgets::DesktopWidget;
use crate::win_util::{
    MonitorMetrics, default_config_path, detect_default_pinned_apps, is_system_light_theme,
    primary_monitor_info,
};
use crate::window_anim::GenieAnimator;
use crate::windows_tracker::{
    WM_APP_WINDOWS_CHANGED, WindowEventHooks, activate_or_toggle_group, clear_windows_dirty,
    enumerate_running_groups, launch_app,
};

const WM_CONTEXTMENU_MSG: u32 = 0x007B;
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
    left_click_pos: Option<(i32, i32)>,
    right_click_pos: Option<(i32, i32)>,
    tray_menu_requested: bool,
    toggle_taskbar_hotkey: bool,
    toggle_spotlight_hotkey: bool,
    quit: bool,
    shell_hook_msg: u32,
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
        let header = "# SilkDock v0.2 配置文件 — 修改后可通过托盘菜单「重新加载配置文件」即时生效\n# 快捷键: Ctrl+Alt+Shift+T 切换原生任务栏 | Alt+Space 打开 Spotlight 搜索\n\n";
        let _ = std::fs::write(&path, format!("{header}{toml_text}"));
    }
    (cfg, path)
}

pub fn run() -> Result<()> {
    let (config, config_path) = load_or_create_config();
    let _taskbar_guard = TaskbarGuard::new(config.behavior.hide_native_taskbar);
    if config.widgets.hide_desktop_icons {
        set_desktop_icons_hidden(true);
    }

    let mut monitor = primary_monitor_info();
    let mut model = DockModel::new(config.clone(), monitor.logical_size());
    let strip_h_phys = (model.strip_logical_height() * monitor.scale).ceil().max(120.0) as i32;
    let strip_top = monitor.top + monitor.height - strip_h_phys;

    let hinstance = unsafe { GetModuleHandleW(None)? };
    let class_name = w!("SilkDockOverlayClass");
    let wc = WNDCLASSW {
        lpfnWndProc: Some(dock_wnd_proc),
        hInstance: hinstance.into(),
        lpszClassName: class_name,
        hCursor: unsafe { LoadCursorW(None, windows::Win32::UI::WindowsAndMessaging::IDC_ARROW)? },
        ..Default::default()
    };
    unsafe {
        let _ = RegisterClassW(&wc);
    }

    let hwnd = unsafe {
        CreateWindowExW(
            WS_EX_NOREDIRECTIONBITMAP
                | WS_EX_TOOLWINDOW
                | WS_EX_NOACTIVATE
                | WS_EX_TOPMOST
                | WS_EX_TRANSPARENT,
            class_name,
            w!("SilkDock"),
            WS_POPUP | WS_VISIBLE,
            monitor.left,
            strip_top,
            monitor.width,
            strip_h_phys,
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
        let _ = RegisterShellHookWindow(hwnd);
        let _ = RegisterHotKey(
            Some(hwnd),
            HOTKEY_TOGGLE_TASKBAR,
            MOD_CONTROL | MOD_ALT | MOD_SHIFT,
            'T' as u32,
        );
        if config.spotlight.enabled && config.spotlight.hotkey_alt_space {
            let _ = RegisterHotKey(
                Some(hwnd),
                HOTKEY_SPOTLIGHT,
                MOD_ALT | MOD_NOREPEAT,
                VK_SPACE.0 as u32,
            );
        }
    }

    let _win_hooks = WindowEventHooks::install(hwnd);
    let tray = TrayIcon::new(hwnd);

    // Single shared GPU/Composition/Direct2D/DirectWrite core for every SilkDock surface.
    let mut gfx = GraphicsCore::new(None)?;
    let mut dock_renderer = CompositorRenderer::new(
        &gfx,
        hwnd,
        monitor.width as u32,
        strip_h_phys as u32,
        monitor.scale,
    )?;
    let mut menubar = TopMenuBar::new(&gfx, hinstance.into(), monitor, &model.config.menubar)?;
    let mut preview = WindowPreviewPopup::new(&gfx, hinstance.into(), monitor)?;
    let mut genie = GenieAnimator::new(&gfx, hinstance.into(), monitor)?;
    let mut spotlight = SpotlightModal::new(&gfx, hinstance.into(), monitor)?;
    let mut widget = DesktopWidget::new(
        &gfx,
        hinstance.into(),
        monitor,
        &model.config.widgets,
        model.config.menubar.height,
    )?;
    let mut hot_corners = HotCornersTracker::new();
    let mut icons = IconCache::new();

    let mut system_is_light = is_system_light_theme();
    let mut is_click_through = true;
    let mut was_fullscreen = false;
    let mut last_frame_time = Instant::now();
    let mut idle_timer_running = false;
    let mut needs_render = true;
    let mut animating = false;
    let mut strip_origin = (monitor.left, strip_top, monitor.width, strip_h_phys);

    let (mut groups, mut focused_hwnd) = enumerate_running_groups(hwnd);
    model.sync_running_windows(&groups, focused_hwnd);
    update_active_app_name(&mut menubar, &groups, focused_hwnd);

    let (initial_frame, _) = model.step(0.0);
    let init_palette = build_palette(&model.config, system_is_light);
    let init_sources = collect_item_sources(&model);
    let _ = dock_renderer.render_frame(
        &initial_frame,
        &init_palette,
        model.config.appearance.icon_style,
        &mut icons,
        &init_sources,
    );

    let mut msg = MSG::default();
    let mut last_cursor_local: Option<(f32, f32)> = None;

    loop {
        if animating || needs_render {
            while unsafe { PeekMessageW(&mut msg, None, 0, 0, PM_REMOVE) }.as_bool() {
                if msg.message == WM_QUIT {
                    cleanup_before_exit(hwnd, model.config.behavior.restore_desktop_icons_on_exit);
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
                    let _ = SetTimer(Some(hwnd), TIMER_IDLE_POLL, IDLE_POLL_MS, None);
                }
                idle_timer_running = true;
            }
            let got = unsafe { GetMessageW(&mut msg, None, 0, 0) };
            if got.0 <= 0 {
                cleanup_before_exit(hwnd, model.config.behavior.restore_desktop_icons_on_exit);
                return Ok(());
            }
            unsafe {
                let _ = TranslateMessage(&msg);
                DispatchMessageW(&msg);
            }
            while unsafe { PeekMessageW(&mut msg, None, 0, 0, PM_REMOVE) }.as_bool() {
                if msg.message == WM_QUIT {
                    cleanup_before_exit(hwnd, model.config.behavior.restore_desktop_icons_on_exit);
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
                left_click_pos: e.left_click_pos.take(),
                right_click_pos: e.right_click_pos.take(),
                tray_menu_requested: e.tray_menu_requested,
                toggle_taskbar_hotkey: e.toggle_taskbar_hotkey,
                toggle_spotlight_hotkey: e.toggle_spotlight_hotkey,
                quit: e.quit,
                shell_hook_msg: e.shell_hook_msg,
            };
            e.windows_dirty = false;
            e.display_dirty = false;
            e.theme_dirty = false;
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

        if ev.toggle_taskbar_hotkey {
            set_native_taskbar_hidden(!is_native_taskbar_hidden());
            needs_render = true;
        }

        if ev.toggle_spotlight_hotkey && model.config.spotlight.enabled {
            preview.hide_immediately();
            let rw = collect_window_titles(&groups);
            spotlight.toggle(&model.config, &rw, now);
            needs_render = true;
        }

        if ev.tray_menu_requested {
            let state = TrayMenuState {
                native_taskbar_hidden: is_native_taskbar_hidden(),
                auto_hide: model.config.behavior.auto_hide,
                menubar_enabled: model.config.menubar.enabled,
                desktop_icons_hidden: is_desktop_icons_hidden(),
                widget_enabled: model.config.widgets.enabled,
            };
            if let Some(cmd) = tray.show_context_menu(&state) {
                match cmd {
                    CMD_OPEN_SPOTLIGHT => {
                        let rw = collect_window_titles(&groups);
                        spotlight.open(&model.config, &rw, now);
                    }
                    CMD_TOGGLE_TASKBAR => {
                        set_native_taskbar_hidden(!is_native_taskbar_hidden());
                    }
                    CMD_TOGGLE_AUTO_HIDE => {
                        model.config.behavior.auto_hide = !model.config.behavior.auto_hide;
                        save_config_quiet(&model.config, &config_path);
                    }
                    CMD_TOGGLE_MENUBAR => {
                        model.config.menubar.enabled = !model.config.menubar.enabled;
                        save_config_quiet(&model.config, &config_path);
                    }
                    CMD_TOGGLE_DESKTOP_ICONS => {
                        let next = !is_desktop_icons_hidden();
                        set_desktop_icons_hidden(next);
                        model.config.widgets.hide_desktop_icons = next;
                        save_config_quiet(&model.config, &config_path);
                    }
                    CMD_TOGGLE_WIDGET => {
                        model.config.widgets.enabled = !model.config.widgets.enabled;
                        save_config_quiet(&model.config, &config_path);
                    }
                    CMD_RELOAD_CONFIG => {
                        reload_config(
                            hwnd,
                            &config_path,
                            &mut model,
                            &mut monitor,
                            &mut dock_renderer,
                            &mut menubar,
                            &mut preview,
                            &mut genie,
                            &mut spotlight,
                            &mut widget,
                            &mut icons,
                            &mut strip_origin,
                        );
                    }
                    CMD_OPEN_CONFIG_DIR => open_config_dir(&config_path),
                    CMD_EXIT => break,
                    _ => {}
                }
                needs_render = true;
            }
        }

        if ev.display_dirty {
            monitor = primary_monitor_info();
            model.set_monitor_logical_size(monitor.logical_size());
            update_strip_geometry(hwnd, monitor, &model, &mut dock_renderer, &mut strip_origin);
            menubar.resize(monitor, &model.config.menubar);
            preview.set_monitor(monitor);
            genie.resize(monitor);
            spotlight.set_monitor(monitor);
            widget.update_layout(monitor, &model.config.widgets, model.config.menubar.height);
            icons.clear();
            needs_render = true;
        }

        let theme_changed = ev.theme_dirty;
        if theme_changed {
            system_is_light = is_system_light_theme();
            needs_render = true;
        }

        if ev.windows_dirty {
            clear_windows_dirty();
            let (new_groups, new_focus) = enumerate_running_groups(hwnd);
            groups = new_groups;
            focused_hwnd = new_focus;
            model.sync_running_windows(&groups, focused_hwnd);
            update_active_app_name(&mut menubar, &groups, focused_hwnd);
            needs_render = true;
        }

        if let Some((sx, sy)) = ev.left_click_pos {
            let local_x = (sx - strip_origin.0) as f32 / monitor.scale;
            let local_y = (sy - strip_origin.1) as f32 / monitor.scale;
            if let Some(layout_idx) = model.last_frame().hit_test(local_x, local_y) {
                let item_id = model.last_frame().items[layout_idx].id;
                let item_icon_rect = model.last_frame().items[layout_idx].icon_rect;
                if let Some(pos) = model.items.iter().position(|i| i.id == item_id) {
                    preview.hide_immediately();
                    if model.items[pos].kind == DockItemKind::StartButton {
                        input_sim::send_win_key();
                        model.trigger_bounce(pos, BounceMode::Tap);
                    } else if model.items[pos].is_running() {
                        let hwnds = model.items[pos].window_handles.clone();
                        let focused = model.items[pos].focused;
                        let first_hwnd = hwnds[0];
                        let icon_screen_rect = local_to_monitor_rect(
                            item_icon_rect,
                            strip_origin,
                            monitor,
                        );
                        if model.config.window_animation.enabled
                            && hwnds.len() == 1
                            && focused
                            && !unsafe { IsIconic(HWND(first_hwnd as *mut _)) }.as_bool()
                        {
                            genie.start_minimize(
                                first_hwnd,
                                icon_screen_rect,
                                model.config.window_animation.duration_ms,
                                now,
                            );
                        } else if model.config.window_animation.enabled
                            && unsafe { IsIconic(HWND(first_hwnd as *mut _)) }.as_bool()
                        {
                            genie.start_restore(
                                first_hwnd,
                                icon_screen_rect,
                                model.config.window_animation.duration_ms,
                                now,
                            );
                        } else {
                            activate_or_toggle_group(&hwnds, focused);
                        }
                        model.trigger_bounce(pos, BounceMode::Tap);
                    } else {
                        let target = model.items[pos].target.clone();
                        let args = model.items[pos].args.clone();
                        launch_app(&target, args.as_deref());
                        model.trigger_bounce(pos, BounceMode::Launch);
                    }
                    needs_render = true;
                }
            }
        }

        if let Some((sx, sy)) = ev.right_click_pos {
            let local_x = (sx - strip_origin.0) as f32 / monitor.scale;
            let local_y = (sy - strip_origin.1) as f32 / monitor.scale;
            if let Some(layout_idx) = model.last_frame().hit_test(local_x, local_y) {
                let item_id = model.last_frame().items[layout_idx].id;
                if let Some(pos) = model.items.iter().position(|i| i.id == item_id) {
                    preview.hide_immediately();
                    if model.items[pos].kind == DockItemKind::StartButton {
                        input_sim::open_power_user_menu();
                    } else {
                        let hwnds = model.items[pos].window_handles.clone();
                        let target = model.items[pos].target.clone();
                        let args = model.items[pos].args.clone();
                        let focused = model.items[pos].focused;
                        handle_dock_item_context_menu(hwnd, sx, sy, &hwnds, focused, &target, args.as_deref());
                    }
                    needs_render = true;
                }
            }
        }

        let mut cursor_pt = POINT::default();
        let cursor_phys = if unsafe { GetCursorPos(&mut cursor_pt) }.is_ok() {
            (cursor_pt.x, cursor_pt.y)
        } else {
            (-1000, -1000)
        };
        let cursor_local = read_cursor_in_strip(cursor_phys, strip_origin, monitor.scale);
        if cursor_local != last_cursor_local {
            last_cursor_local = cursor_local;
            needs_render = true;
        }

        let in_fullscreen = is_foreground_fullscreen(hwnd, &monitor);
        if in_fullscreen != was_fullscreen {
            was_fullscreen = in_fullscreen;
            needs_render = true;
        }

        // Hot Corners.
        if !spotlight.is_open()
            && let Some(action) =
                hot_corners.update(cursor_phys, &monitor, &model.config.hot_corners, in_fullscreen, now)
        {
            match action {
                CornerAction::MissionControl => input_sim::open_mission_control(),
                CornerAction::ShowDesktop => input_sim::toggle_show_desktop(),
                CornerAction::Spotlight => {
                    if model.config.spotlight.enabled {
                        let rw = collect_window_titles(&groups);
                        spotlight.open(&model.config, &rw, now);
                    }
                }
                CornerAction::LockScreen => input_sim::lock_workstation(),
                CornerAction::StartMenu => input_sim::send_win_key(),
                CornerAction::None => {}
            }
            needs_render = true;
        }

        let palette = build_palette(&model.config, system_is_light);

        // Top Menu Bar tick.
        let (menubar_anim, menubar_action) = menubar.step_and_render(
            dt,
            &model.config.menubar,
            &palette,
            in_fullscreen,
            cursor_phys,
            is_desktop_icons_hidden(),
            needs_render || theme_changed,
        );
        if let Some(mb_act) = menubar_action {
            let final_act = if matches!(mb_act, MenuBarAction::OpenSystemMenu) {
                menubar.show_system_menu(
                    is_native_taskbar_hidden(),
                    is_desktop_icons_hidden(),
                    model.config.widgets.enabled,
                )
            } else {
                Some(mb_act)
            };
            if let Some(act) = final_act {
                match act {
                    MenuBarAction::OpenSpotlight => {
                        let rw = collect_window_titles(&groups);
                        spotlight.open(&model.config, &rw, now);
                    }
                    MenuBarAction::ToggleNativeTaskbar => {
                        set_native_taskbar_hidden(!is_native_taskbar_hidden());
                    }
                    MenuBarAction::ToggleDesktopIcons => {
                        let next = !is_desktop_icons_hidden();
                        set_desktop_icons_hidden(next);
                        model.config.widgets.hide_desktop_icons = next;
                        save_config_quiet(&model.config, &config_path);
                    }
                    MenuBarAction::ToggleWidget => {
                        model.config.widgets.enabled = !model.config.widgets.enabled;
                        save_config_quiet(&model.config, &config_path);
                    }
                    MenuBarAction::ReloadConfig => {
                        reload_config(
                            hwnd,
                            &config_path,
                            &mut model,
                            &mut monitor,
                            &mut dock_renderer,
                            &mut menubar,
                            &mut preview,
                            &mut genie,
                            &mut spotlight,
                            &mut widget,
                            &mut icons,
                            &mut strip_origin,
                        );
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

        // Desktop Widget tick (persists dragged coordinates on drop).
        if let Some((wx, wy)) = widget.tick(&model.config.widgets, &palette, theme_changed) {
            model.config.widgets.x = Some(wx);
            model.config.widgets.y = Some(wy);
            save_config_quiet(&model.config, &config_path);
        }

        // Spotlight tick.
        let rw_for_spotlight = if spotlight.is_open() {
            collect_window_titles(&groups)
        } else {
            Vec::new()
        };
        let (spot_anim, spot_action) =
            spotlight.tick(dt, now, &model.config, &rw_for_spotlight, &palette);
        if let Some(s_act) = spot_action {
            match s_act {
                SpotlightAction::Launch { target, args } => launch_app(&target, args.as_deref()),
                SpotlightAction::FocusWindow { hwnd: target_raw } => {
                    if model.config.window_animation.enabled
                        && unsafe { IsIconic(HWND(target_raw as *mut _)) }.as_bool()
                    {
                        let anchor = model
                            .item_rect_by_hwnd(target_raw)
                            .map(|r| local_to_monitor_rect(r, strip_origin, monitor))
                            .unwrap_or_else(|| {
                                let lw = monitor.width as f32 / monitor.scale;
                                let lh = monitor.height as f32 / monitor.scale;
                                RectF::new(lw * 0.5 - 24.0, lh - 56.0, 48.0, 48.0)
                            });
                        genie.start_restore(
                            target_raw,
                            anchor,
                            model.config.window_animation.duration_ms,
                            now,
                        );
                    } else {
                        activate_or_toggle_group(&[target_raw], false);
                    }
                }
                SpotlightAction::CopyText(text) => input_sim::copy_text_to_clipboard(hwnd, &text),
                SpotlightAction::Command(cmd) => match cmd {
                    SystemCommand::LockScreen => input_sim::lock_workstation(),
                    SystemCommand::ShowDesktop => input_sim::toggle_show_desktop(),
                    SystemCommand::MissionControl => input_sim::open_mission_control(),
                    SystemCommand::ToggleTaskbar => {
                        set_native_taskbar_hidden(!is_native_taskbar_hidden());
                    }
                    SystemCommand::ToggleDesktopIcons => {
                        let next = !is_desktop_icons_hidden();
                        set_desktop_icons_hidden(next);
                        model.config.widgets.hide_desktop_icons = next;
                        save_config_quiet(&model.config, &config_path);
                    }
                    SystemCommand::ToggleWidget => {
                        model.config.widgets.enabled = !model.config.widgets.enabled;
                        save_config_quiet(&model.config, &config_path);
                    }
                    SystemCommand::ReloadConfig => {
                        reload_config(
                            hwnd,
                            &config_path,
                            &mut model,
                            &mut monitor,
                            &mut dock_renderer,
                            &mut menubar,
                            &mut preview,
                            &mut genie,
                            &mut spotlight,
                            &mut widget,
                            &mut icons,
                            &mut strip_origin,
                        );
                    }
                    SystemCommand::OpenSettings => input_sim::open_windows_settings(),
                    SystemCommand::ExitSilkDock => break,
                },
            }
            needs_render = true;
        }

        // Update Dock cursor/visibility and render.
        model.update_cursor(cursor_local, in_fullscreen);

        let lbutton_down = (unsafe { GetAsyncKeyState(VK_LBUTTON.0 as i32) } as u16 & 0x8000) != 0;
        let want_interactive =
            model.is_cursor_interactive(cursor_local) && !(lbutton_down && is_click_through);
        if want_interactive == is_click_through {
            is_click_through = !want_interactive;
            set_click_through(hwnd, is_click_through);
        }

        let mut dock_anim = false;
        if animating || needs_render {
            let (frame, still_active) = model.step(dt);
            let sources = collect_item_sources(&model);
            match dock_renderer.render_frame(
                &frame,
                &palette,
                model.config.appearance.icon_style,
                &mut icons,
                &sources,
            ) {
                Ok(true) => {}
                Ok(false) => {
                    // GPU device lost — recreate shared GraphicsCore and all surfaces cleanly.
                    let dispatcher = gfx.clone_dispatcher();
                    icons.clear();
                    if let Ok(new_gfx) = GraphicsCore::new(Some(dispatcher)) {
                        gfx = new_gfx;
                        if let Ok(r) = CompositorRenderer::new(
                            &gfx,
                            hwnd,
                            strip_origin.2 as u32,
                            strip_origin.3 as u32,
                            monitor.scale,
                        ) {
                            dock_renderer = r;
                        }
                        if let Ok(mb) =
                            TopMenuBar::new(&gfx, hinstance.into(), monitor, &model.config.menubar)
                        {
                            menubar = mb;
                        }
                        if let Ok(pv) = WindowPreviewPopup::new(&gfx, hinstance.into(), monitor) {
                            preview = pv;
                        }
                        if let Ok(ga) = GenieAnimator::new(&gfx, hinstance.into(), monitor) {
                            genie = ga;
                        }
                        if let Ok(sp) = SpotlightModal::new(&gfx, hinstance.into(), monitor) {
                            spotlight = sp;
                        }
                        if let Ok(wg) = DesktopWidget::new(
                            &gfx,
                            hinstance.into(),
                            monitor,
                            &model.config.widgets,
                            model.config.menubar.height,
                        ) {
                            widget = wg;
                        }
                    }
                }
                Err(_) => {}
            }
            dock_anim = still_active;
            needs_render = false;
        }

        // Hover live window thumbnail preview tick.
        let hovered_dock_info = model
            .last_frame()
            .hovered_index
            .and_then(|idx| model.items.get(idx))
            .filter(|item| item.kind == DockItemKind::App && item.is_running())
            .and_then(|item| {
                let rect = model.item_rect_by_id(item.id)?;
                Some((
                    item.id,
                    item.window_handles.as_slice(),
                    local_to_monitor_rect(rect, strip_origin, monitor),
                ))
            });
        let (preview_anim, preview_action) = preview.tick(
            dt,
            now,
            model.config.preview.enabled && !spotlight.is_open() && !genie.is_animating(),
            model.config.preview.hover_delay_ms,
            hovered_dock_info,
            cursor_phys,
            &palette,
        );
        if let Some(p_act) = preview_action {
            match p_act {
                PreviewAction::ActivateWindow {
                    hwnd: target_raw,
                    anchor_rect,
                } => {
                    if model.config.window_animation.enabled
                        && unsafe { IsIconic(HWND(target_raw as *mut _)) }.as_bool()
                    {
                        genie.start_restore(
                            target_raw,
                            anchor_rect,
                            model.config.window_animation.duration_ms,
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

        // Genie minimize/restore animation tick.
        let genie_anim = genie.tick(now, &palette);

        animating = dock_anim
            || menubar_anim
            || preview_anim
            || genie_anim
            || spot_anim
            || want_interactive;

        if animating {
            if idle_timer_running {
                unsafe {
                    let _ = KillTimer(Some(hwnd), TIMER_IDLE_POLL);
                }
                idle_timer_running = false;
            }
            unsafe {
                let _ = DwmFlush();
            }
        }
    }

    cleanup_before_exit(hwnd, model.config.behavior.restore_desktop_icons_on_exit);
    Ok(())
}

#[allow(clippy::too_many_arguments)]
fn reload_config(
    hwnd: HWND,
    config_path: &PathBuf,
    model: &mut DockModel,
    monitor: &mut MonitorMetrics,
    dock_renderer: &mut CompositorRenderer,
    menubar: &mut TopMenuBar,
    preview: &mut WindowPreviewPopup,
    genie: &mut GenieAnimator,
    spotlight: &mut SpotlightModal,
    widget: &mut DesktopWidget,
    icons: &mut IconCache,
    strip_origin: &mut (i32, i32, i32, i32),
) {
    let Ok(content) = std::fs::read_to_string(config_path) else {
        return;
    };
    let Ok(new_cfg) = DockConfig::from_toml_str(&content) else {
        return;
    };
    let hide_tb = new_cfg.behavior.hide_native_taskbar;
    let hide_desk = new_cfg.widgets.hide_desktop_icons;
    let spotlight_hotkey = new_cfg.spotlight.enabled && new_cfg.spotlight.hotkey_alt_space;

    model.set_config(new_cfg);
    set_native_taskbar_hidden(hide_tb);
    set_desktop_icons_hidden(hide_desk);

    unsafe {
        let _ = UnregisterHotKey(Some(hwnd), HOTKEY_SPOTLIGHT);
        if spotlight_hotkey {
            let _ = RegisterHotKey(
                Some(hwnd),
                HOTKEY_SPOTLIGHT,
                MOD_ALT | MOD_NOREPEAT,
                VK_SPACE.0 as u32,
            );
        }
    }

    *monitor = primary_monitor_info();
    update_strip_geometry(hwnd, *monitor, model, dock_renderer, strip_origin);
    menubar.resize(*monitor, &model.config.menubar);
    preview.set_monitor(*monitor);
    genie.resize(*monitor);
    spotlight.invalidate_app_cache();
    spotlight.set_monitor(*monitor);
    widget.update_layout(*monitor, &model.config.widgets, model.config.menubar.height);
    icons.clear();
}

fn update_strip_geometry(
    hwnd: HWND,
    monitor: MonitorMetrics,
    model: &DockModel,
    renderer: &mut CompositorRenderer,
    strip_origin: &mut (i32, i32, i32, i32),
) {
    let strip_h_phys = (model.strip_logical_height() * monitor.scale).ceil().max(120.0) as i32;
    let strip_top = monitor.top + monitor.height - strip_h_phys;
    unsafe {
        let _ = SetWindowPos(
            hwnd,
            Some(HWND_TOPMOST),
            monitor.left,
            strip_top,
            monitor.width,
            strip_h_phys,
            SWP_NOACTIVATE | SWP_SHOWWINDOW,
        );
    }
    *strip_origin = (monitor.left, strip_top, monitor.width, strip_h_phys);
    let _ = renderer.resize(monitor.width as u32, strip_h_phys as u32, monitor.scale);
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

fn update_active_app_name(
    menubar: &mut TopMenuBar,
    groups: &[dock_core::RunningWindowGroup],
    focused_hwnd: Option<usize>,
) {
    if let Some(fh) = focused_hwnd
        && let Some(group) = groups.iter().find(|g| g.hwnds.contains(&fh))
    {
        menubar.set_active_app(group.label.clone());
        return;
    }
    menubar.set_active_app("桌面".to_string());
}

fn collect_window_titles(groups: &[dock_core::RunningWindowGroup]) -> Vec<(String, usize)> {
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

fn cleanup_before_exit(hwnd: HWND, restore_desktop: bool) {
    restore_native_taskbar_always();
    if restore_desktop {
        restore_desktop_icons_if_hidden();
    }
    unsafe {
        let _ = KillTimer(Some(hwnd), TIMER_IDLE_POLL);
        let _ = UnregisterHotKey(Some(hwnd), HOTKEY_TOGGLE_TASKBAR);
        let _ = UnregisterHotKey(Some(hwnd), HOTKEY_SPOTLIGHT);
        let _ = DestroyWindow(hwnd);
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

fn set_click_through(hwnd: HWND, transparent: bool) {
    let cur = unsafe { GetWindowLongPtrW(hwnd, GWL_EXSTYLE) } as isize;
    let next = if transparent {
        cur | (WS_EX_TRANSPARENT.0 as isize)
    } else {
        cur & !(WS_EX_TRANSPARENT.0 as isize)
    };
    if next != cur {
        unsafe {
            SetWindowLongPtrW(hwnd, GWL_EXSTYLE, next);
        }
    }
}

unsafe extern "system" fn dock_wnd_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    let shell_msg = PENDING_EVENTS.with(|c| c.borrow().shell_hook_msg);
    if shell_msg != 0 && msg == shell_msg {
        PENDING_EVENTS.with(|c| c.borrow_mut().windows_dirty = true);
        return LRESULT(0);
    }

    match msg {
        WM_APP_WINDOWS_CHANGED => {
            PENDING_EVENTS.with(|c| c.borrow_mut().windows_dirty = true);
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
        WM_LBUTTONDOWN => {
            let mut pt = POINT::default();
            if unsafe { GetCursorPos(&mut pt) }.is_ok() {
                PENDING_EVENTS.with(|c| c.borrow_mut().left_click_pos = Some((pt.x, pt.y)));
            }
            LRESULT(0)
        }
        WM_RBUTTONDOWN => {
            let mut pt = POINT::default();
            if unsafe { GetCursorPos(&mut pt) }.is_ok() {
                PENDING_EVENTS.with(|c| c.borrow_mut().right_click_pos = Some((pt.x, pt.y)));
            }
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
