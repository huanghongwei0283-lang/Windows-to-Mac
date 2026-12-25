use std::cell::RefCell;
use std::path::PathBuf;
use std::time::Instant;

use dock_core::{BounceMode, DockConfig, DockModel, DockPalette, ResolvedTheme};
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, WPARAM};
use windows::Win32::Graphics::Dwm::{DWMWA_USE_HOSTBACKDROPBRUSH, DwmFlush, DwmSetWindowAttribute};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::Input::KeyboardAndMouse::{
    GetAsyncKeyState, MOD_ALT, MOD_CONTROL, MOD_SHIFT, RegisterHotKey, UnregisterHotKey, VK_LBUTTON,
};
use windows::Win32::UI::Shell::ShellExecuteW;
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW, GWL_EXSTYLE, GetCursorPos,
    GetMessageW, GetWindowLongPtrW, HWND_TOPMOST, KillTimer, LoadCursorW, MSG, PM_REMOVE,
    PeekMessageW, PostQuitMessage, RegisterClassW, RegisterShellHookWindow, RegisterWindowMessageW,
    SW_SHOW, SWP_NOACTIVATE, SWP_SHOWWINDOW, SetTimer, SetWindowLongPtrW, SetWindowPos,
    TranslateMessage, WM_APP, WM_COMMAND, WM_DESTROY, WM_DISPLAYCHANGE, WM_DPICHANGED,
    WM_ENDSESSION, WM_HOTKEY, WM_LBUTTONDOWN, WM_QUERYENDSESSION, WM_QUIT, WM_RBUTTONUP,
    WM_SETTINGCHANGE, WM_TIMER, WNDCLASSW, WS_EX_NOACTIVATE, WS_EX_NOREDIRECTIONBITMAP,
    WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_EX_TRANSPARENT, WS_POPUP, WS_VISIBLE,
};
use windows::core::{BOOL, HSTRING, PCWSTR, Result, w};

use crate::compositor::CompositorRenderer;
use crate::fullscreen::is_foreground_fullscreen;
use crate::icons::IconCache;
use crate::taskbar::{
    TaskbarGuard, is_native_taskbar_hidden, restore_native_taskbar_always,
    set_native_taskbar_hidden,
};
use crate::tray::{
    CMD_EXIT, CMD_OPEN_CONFIG_DIR, CMD_RELOAD_CONFIG, CMD_TOGGLE_AUTO_HIDE, CMD_TOGGLE_TASKBAR,
    TrayIcon, WM_TRAY_CALLBACK,
};
use crate::win_util::{
    MonitorMetrics, default_config_path, detect_default_pinned_apps, is_system_light_theme,
    primary_monitor_info,
};
use crate::windows_tracker::{
    WM_APP_WINDOWS_CHANGED, WindowEventHooks, activate_or_toggle_group, clear_windows_dirty,
    enumerate_running_groups, launch_app,
};

const WM_CONTEXTMENU_MSG: u32 = 0x007B;
const HOTKEY_TOGGLE_TASKBAR: i32 = 9001;
const TIMER_IDLE_POLL: usize = 1;
const IDLE_POLL_MS: u32 = 60;
const WM_APP_WAKE_LOOP: u32 = WM_APP + 30;

thread_local! {
    static PENDING_EVENTS: RefCell<PendingEvents> = RefCell::new(PendingEvents::default());
}

#[derive(Default)]
struct PendingEvents {
    windows_dirty: bool,
    display_dirty: bool,
    theme_dirty: bool,
    click_pos: Option<(i32, i32)>,
    tray_menu_requested: bool,
    toggle_taskbar_hotkey: bool,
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
        let header = "# SilkDock 配置文件 — 修改后可通过托盘菜单「重新加载配置文件」即时生效\n# 紧急恢复原生任务栏快捷键: Ctrl + Alt + Shift + T\n\n";
        let _ = std::fs::write(&path, format!("{header}{toml_text}"));
    }
    (cfg, path)
}

pub fn run() -> Result<()> {
    let (config, config_path) = load_or_create_config();
    let _taskbar_guard = TaskbarGuard::new(config.behavior.hide_native_taskbar);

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

    let ex_style = WS_EX_NOREDIRECTIONBITMAP
        | WS_EX_TOOLWINDOW
        | WS_EX_NOACTIVATE
        | WS_EX_TOPMOST
        | WS_EX_TRANSPARENT;

    let hwnd = unsafe {
        CreateWindowExW(
            ex_style,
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

    // Enable HostBackdropBrush support on Win32 top-level window (Windows 11).
    let use_host_backdrop = BOOL(1);
    unsafe {
        let _ = DwmSetWindowAttribute(
            hwnd,
            DWMWA_USE_HOSTBACKDROPBRUSH,
            (&use_host_backdrop as *const BOOL).cast(),
            size_of::<BOOL>() as u32,
        );
    }

    // Register shell hook + WinEvent hooks for zero-polling window tracking.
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
    }

    let _win_hooks = WindowEventHooks::install(hwnd);
    let tray = TrayIcon::new(hwnd);

    let mut renderer = CompositorRenderer::new(
        hwnd,
        monitor.width as u32,
        strip_h_phys as u32,
        monitor.scale,
        None,
    )?;
    let mut icons = IconCache::new();
    let mut system_is_light = is_system_light_theme();
    let mut is_click_through = true;
    let mut was_fullscreen = false;
    let mut last_frame_time = Instant::now();
    let mut idle_timer_running = false;
    let mut needs_render = true;
    let mut animating = false;
    let mut strip_origin = (monitor.left, strip_top, monitor.width, strip_h_phys);

    // Initial running windows snapshot.
    let (groups, focused_hwnd) = enumerate_running_groups(hwnd);
    model.sync_running_windows(&groups, focused_hwnd);

    // Initial render before entering loop.
    let (initial_frame, _) = model.step(0.0);
    let palette = build_palette(&model.config, system_is_light);
    let sources = collect_item_sources(&model);
    let _ = renderer.render_frame(&initial_frame, &palette, &mut icons, &sources);

    let mut msg = MSG::default();
    let mut last_cursor_local: Option<(f32, f32)> = None;

    loop {
        if animating || needs_render {
            while unsafe { PeekMessageW(&mut msg, None, 0, 0, PM_REMOVE) }.as_bool() {
                if msg.message == WM_QUIT {
                    cleanup_before_exit(hwnd);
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
                cleanup_before_exit(hwnd);
                return Ok(());
            }
            unsafe {
                let _ = TranslateMessage(&msg);
                DispatchMessageW(&msg);
            }
            // Drain any extra queued messages immediately.
            while unsafe { PeekMessageW(&mut msg, None, 0, 0, PM_REMOVE) }.as_bool() {
                if msg.message == WM_QUIT {
                    cleanup_before_exit(hwnd);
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
                click_pos: e.click_pos.take(),
                tray_menu_requested: e.tray_menu_requested,
                toggle_taskbar_hotkey: e.toggle_taskbar_hotkey,
                quit: e.quit,
                shell_hook_msg: e.shell_hook_msg,
            };
            e.windows_dirty = false;
            e.display_dirty = false;
            e.theme_dirty = false;
            e.tray_menu_requested = false;
            e.toggle_taskbar_hotkey = false;
            taken
        });

        if ev.quit {
            break;
        }

        if ev.toggle_taskbar_hotkey {
            let hide = !is_native_taskbar_hidden();
            set_native_taskbar_hidden(hide);
            needs_render = true;
        }

        if ev.tray_menu_requested
            && let Some(cmd) =
                tray.show_context_menu(is_native_taskbar_hidden(), model.config.behavior.auto_hide)
        {
            match cmd {
                CMD_TOGGLE_TASKBAR => {
                    set_native_taskbar_hidden(!is_native_taskbar_hidden());
                }
                CMD_TOGGLE_AUTO_HIDE => {
                    model.config.behavior.auto_hide = !model.config.behavior.auto_hide;
                    save_config_quiet(&model.config, &config_path);
                    needs_render = true;
                }
                CMD_RELOAD_CONFIG => {
                    if let Ok(content) = std::fs::read_to_string(&config_path)
                        && let Ok(new_cfg) = DockConfig::from_toml_str(&content)
                    {
                        let hide_tb = new_cfg.behavior.hide_native_taskbar;
                        model.set_config(new_cfg);
                        set_native_taskbar_hidden(hide_tb);
                        icons.clear();
                        update_strip_geometry(hwnd, &mut monitor, &model, &mut renderer, &mut strip_origin);
                        needs_render = true;
                    }
                }
                CMD_OPEN_CONFIG_DIR => {
                    if let Some(dir) = config_path.parent() {
                        let dir_h = HSTRING::from(dir.to_string_lossy().as_ref());
                        unsafe {
                            let _ = ShellExecuteW(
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
                CMD_EXIT => break,
                _ => {}
            }
        }

        if ev.display_dirty {
            update_strip_geometry(hwnd, &mut monitor, &model, &mut renderer, &mut strip_origin);
            icons.clear();
            needs_render = true;
        }

        if ev.theme_dirty {
            system_is_light = is_system_light_theme();
            needs_render = true;
        }

        if ev.windows_dirty {
            clear_windows_dirty();
            let (groups, focused_hwnd) = enumerate_running_groups(hwnd);
            model.sync_running_windows(&groups, focused_hwnd);
            needs_render = true;
        }

        if let Some((sx, sy)) = ev.click_pos {
            let local_x = (sx - strip_origin.0) as f32 / monitor.scale;
            let local_y = (sy - strip_origin.1) as f32 / monitor.scale;
            if let Some(layout_idx) = model.last_frame().hit_test(local_x, local_y) {
                let item_id = model.last_frame().items[layout_idx].id;
                if let Some(pos) = model.items.iter().position(|i| i.id == item_id) {
                    let is_running = model.items[pos].is_running();
                    if is_running {
                        let hwnds = model.items[pos].window_handles.clone();
                        let focused = model.items[pos].focused;
                        activate_or_toggle_group(&hwnds, focused);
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

        // Query cursor position relative to the overlay strip.
        let cursor_local = read_cursor_in_strip(strip_origin, monitor.scale);
        let cursor_moved = cursor_local != last_cursor_local;
        if cursor_moved {
            last_cursor_local = cursor_local;
            needs_render = true;
        }

        let in_fullscreen = is_foreground_fullscreen(hwnd, &monitor);
        if in_fullscreen != was_fullscreen {
            was_fullscreen = in_fullscreen;
            needs_render = true;
        }

        model.update_cursor(cursor_local, in_fullscreen);

        // Guard click-through against external drag-select operations (mouse already held down).
        let lbutton_down = (unsafe { GetAsyncKeyState(VK_LBUTTON.0 as i32) } as u16 & 0x8000) != 0;
        let want_interactive = model.is_cursor_interactive(cursor_local) && !(lbutton_down && is_click_through);
        if want_interactive == is_click_through {
            is_click_through = !want_interactive;
            set_click_through(hwnd, is_click_through);
        }

        let now = Instant::now();
        let dt = now.duration_since(last_frame_time).as_secs_f32().min(0.05);
        if animating || needs_render {
            last_frame_time = now;
            let (frame, still_active) = model.step(dt);
            let palette = build_palette(&model.config, system_is_light);
            let sources = collect_item_sources(&model);
            match renderer.render_frame(&frame, &palette, &mut icons, &sources) {
                Ok(true) => {}
                Ok(false) => {
                    // Device lost — rebuild swapchain & D2D resources cleanly.
                    let dispatcher = renderer.take_dispatcher();
                    icons.clear();
                    if let Ok(rebuilt) = CompositorRenderer::new(
                        hwnd,
                        strip_origin.2 as u32,
                        strip_origin.3 as u32,
                        monitor.scale,
                        Some(dispatcher),
                    ) {
                        renderer = rebuilt;
                    }
                }
                Err(_) => {}
            }

            // Keep animating while springs move or cursor hovers inside interactive dock zone.
            animating = still_active || want_interactive;
            needs_render = false;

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
    }

    cleanup_before_exit(hwnd);
    Ok(())
}

fn update_strip_geometry(
    hwnd: HWND,
    monitor: &mut MonitorMetrics,
    model: &DockModel,
    renderer: &mut CompositorRenderer,
    strip_origin: &mut (i32, i32, i32, i32),
) {
    *monitor = primary_monitor_info();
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

fn cleanup_before_exit(hwnd: HWND) {
    restore_native_taskbar_always();
    unsafe {
        let _ = KillTimer(Some(hwnd), TIMER_IDLE_POLL);
        let _ = UnregisterHotKey(Some(hwnd), HOTKEY_TOGGLE_TASKBAR);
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
            let icon_path = i
                .icon_override
                .clone()
                .unwrap_or_else(|| i.target.clone());
            (i.id, icon_path, i.window_handles.first().copied())
        })
        .collect()
}

fn read_cursor_in_strip(origin: (i32, i32, i32, i32), scale: f32) -> Option<(f32, f32)> {
    let mut pt = POINT::default();
    if unsafe { GetCursorPos(&mut pt) }.is_err() {
        return None;
    }
    let (ox, oy, ow, oh) = origin;
    // Track cursor slightly above/left/right of strip so hover-out settles smoothly.
    if pt.x >= ox - 24 && pt.x <= ox + ow + 24 && pt.y >= oy - 48 && pt.y <= oy + oh + 8 {
        let s = scale.max(0.5);
        Some(((pt.x - ox) as f32 / s, (pt.y - oy) as f32 / s))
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
                PENDING_EVENTS.with(|c| c.borrow_mut().click_pos = Some((pt.x, pt.y)));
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
            if wparam.0 as i32 == HOTKEY_TOGGLE_TASKBAR {
                PENDING_EVENTS.with(|c| c.borrow_mut().toggle_taskbar_hotkey = true);
            }
            LRESULT(0)
        }
        WM_TIMER => {
            // Wake loop briefly to poll cursor proximity while idle.
            LRESULT(0)
        }
        WM_COMMAND => {
            if wparam.0 == WM_APP_WAKE_LOOP as usize {
                return LRESULT(0);
            }
            unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) }
        }
        WM_QUERYENDSESSION => {
            restore_native_taskbar_always();
            LRESULT(1)
        }
        WM_ENDSESSION => {
            restore_native_taskbar_always();
            LRESULT(0)
        }
        WM_DESTROY => {
            restore_native_taskbar_always();
            PENDING_EVENTS.with(|c| c.borrow_mut().quit = true);
            unsafe { PostQuitMessage(0) };
            LRESULT(0)
        }
        _ => unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) },
    }
}
