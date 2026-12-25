use windows::Win32::Foundation::{HWND, LPARAM, RECT};
use windows::Win32::Graphics::Dwm::{DWMWA_CLOAKED, DwmGetWindowAttribute};
use windows::Win32::Graphics::Gdi::{MONITOR_DEFAULTTONEAREST, MonitorFromWindow};
use windows::Win32::UI::Shell::{
    QUNS_PRESENTATION_MODE, QUNS_RUNNING_D3D_FULL_SCREEN, SHQueryUserNotificationState,
};
use windows::Win32::UI::WindowsAndMessaging::{
    EnumWindows, GWL_EXSTYLE, GWL_STYLE, GetClassNameW, GetForegroundWindow, GetWindowLongPtrW,
    GetWindowRect, GetWindowThreadProcessId, IsIconic, IsWindowVisible, IsZoomed, WS_CAPTION,
    WS_EX_APPWINDOW, WS_EX_TOOLWINDOW, WS_MAXIMIZEBOX, WS_THICKFRAME,
};
use windows::core::BOOL;

use crate::win_util::{MonitorMetrics, from_wide_slice};

fn window_pid(hwnd: HWND) -> u32 {
    let mut pid: u32 = 0;
    unsafe {
        GetWindowThreadProcessId(hwnd, Some(&mut pid));
    }
    pid
}

pub fn is_foreground_fullscreen(own_pid: u32, monitor: &MonitorMetrics) -> bool {
    let fg = unsafe { GetForegroundWindow() };
    if fg.is_invalid() || window_pid(fg) == own_pid {
        return false;
    }

    let fg_mon = unsafe { MonitorFromWindow(fg, MONITOR_DEFAULTTONEAREST) }.0 as isize;
    if fg_mon != monitor.hmonitor {
        return false;
    }

    if let Ok(state) = unsafe { SHQueryUserNotificationState() }
        && (state == QUNS_RUNNING_D3D_FULL_SCREEN || state == QUNS_PRESENTATION_MODE)
    {
        return true;
    }

    let mut class_buf = [0u16; 64];
    let len = unsafe { GetClassNameW(fg, &mut class_buf) };
    if len > 0 {
        let class = from_wide_slice(&class_buf[..len as usize]);
        if matches!(
            class.as_str(),
            "Progman"
                | "WorkerW"
                | "Shell_TrayWnd"
                | "Shell_SecondaryTrayWnd"
                | "TopLevelWindowForOverflowXamlIsland"
                | "NotifyIconOverflowWindow"
                | "Windows.UI.Core.CoreWindow"
                | "XamlExplorerHostIslandWindow"
        ) {
            return false;
        }
    }

    let ex_style = unsafe { GetWindowLongPtrW(fg, GWL_EXSTYLE) } as u32;
    if (ex_style & WS_EX_TOOLWINDOW.0) != 0 {
        return false;
    }

    // Maximized normal apps (especially with expand_work_area=true) must NOT trigger fullscreen hiding.
    let style = unsafe { GetWindowLongPtrW(fg, GWL_STYLE) } as u32;
    let has_normal_frame = (style & (WS_CAPTION.0 | WS_MAXIMIZEBOX.0 | WS_THICKFRAME.0)) != 0;
    if unsafe { IsZoomed(fg) }.as_bool() && has_normal_frame {
        return false;
    }

    let mut rect = RECT::default();
    if unsafe { GetWindowRect(fg, &mut rect) }.is_err() {
        return false;
    }

    let covers_monitor = rect.left <= monitor.left
        && rect.top <= monitor.top
        && rect.right >= monitor.left + monitor.width
        && rect.bottom >= monitor.top + monitor.height;
    if !covers_monitor {
        return false;
    }

    let has_caption = (style & WS_CAPTION.0) == WS_CAPTION.0;
    let exact_monitor_match = rect.left == monitor.left
        && rect.top == monitor.top
        && rect.right == monitor.left + monitor.width
        && rect.bottom == monitor.top + monitor.height;

    !has_caption || exact_monitor_match
}

struct MaxSearchCtx {
    own_pid: u32,
    hmonitor: isize,
    found: bool,
}

/// Checks whether the topmost visible normal window on `monitor` is maximized (`IsZoomed`).
/// Stops immediately upon hitting `Progman`/`WorkerW` so Show Desktop (`Win+D`) restores bars.
pub fn is_monitor_window_maximized(own_pid: u32, monitor: &MonitorMetrics) -> bool {
    let mut ctx = MaxSearchCtx {
        own_pid,
        hmonitor: monitor.hmonitor,
        found: false,
    };
    unsafe {
        let _ = EnumWindows(
            Some(enum_top_maximized_proc),
            LPARAM((&mut ctx as *mut MaxSearchCtx) as isize),
        );
    }
    ctx.found
}

unsafe extern "system" fn enum_top_maximized_proc(hwnd: HWND, lparam: LPARAM) -> BOOL {
    let ctx = unsafe { &mut *(lparam.0 as *mut MaxSearchCtx) };
    if hwnd.is_invalid() || !unsafe { IsWindowVisible(hwnd) }.as_bool() {
        return BOOL(1);
    }
    if window_pid(hwnd) == ctx.own_pid || unsafe { IsIconic(hwnd) }.as_bool() {
        return BOOL(1);
    }

    let mut cloaked: u32 = 0;
    let cloak_ok = unsafe {
        DwmGetWindowAttribute(
            hwnd,
            DWMWA_CLOAKED,
            (&mut cloaked as *mut u32).cast(),
            size_of::<u32>() as u32,
        )
    };
    if cloak_ok.is_ok() && cloaked != 0 {
        return BOOL(1);
    }

    let mut class_buf = [0u16; 64];
    let len = unsafe { GetClassNameW(hwnd, &mut class_buf) };
    if len > 0 {
        let class = from_wide_slice(&class_buf[..len as usize]);
        if matches!(class.as_str(), "Progman" | "WorkerW") {
            return BOOL(0);
        }
        if matches!(
            class.as_str(),
            "Shell_TrayWnd" | "Shell_SecondaryTrayWnd" | "Windows.UI.Core.CoreWindow"
        ) {
            return BOOL(1);
        }
    }

    let ex_style = unsafe { GetWindowLongPtrW(hwnd, GWL_EXSTYLE) } as u32;
    let is_tool = (ex_style & WS_EX_TOOLWINDOW.0) != 0;
    let is_app = (ex_style & WS_EX_APPWINDOW.0) != 0;
    if is_tool && !is_app {
        return BOOL(1);
    }

    let win_mon = unsafe { MonitorFromWindow(hwnd, MONITOR_DEFAULTTONEAREST) }.0 as isize;
    if win_mon != ctx.hmonitor {
        return BOOL(1);
    }

    if unsafe { IsZoomed(hwnd) }.as_bool() {
        ctx.found = true;
    }
    // The topmost non-tool window on this monitor decides whether bars should fade.
    BOOL(0)
}
