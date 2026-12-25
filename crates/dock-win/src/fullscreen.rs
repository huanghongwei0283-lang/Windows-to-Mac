use windows::Win32::Foundation::{HWND, RECT};
use windows::Win32::UI::Shell::{
    QUNS_BUSY, QUNS_PRESENTATION_MODE, QUNS_RUNNING_D3D_FULL_SCREEN,
    SHQueryUserNotificationState,
};
use windows::Win32::UI::WindowsAndMessaging::{
    GWL_STYLE, GetClassNameW, GetForegroundWindow, GetWindowLongPtrW, GetWindowRect, WS_CAPTION,
};

use crate::win_util::{MonitorMetrics, from_wide_slice};

pub fn is_foreground_fullscreen(dock_hwnd: HWND, monitor: &MonitorMetrics) -> bool {
    if let Ok(state) = unsafe { SHQueryUserNotificationState() }
        && (state == QUNS_BUSY
            || state == QUNS_RUNNING_D3D_FULL_SCREEN
            || state == QUNS_PRESENTATION_MODE)
    {
        return true;
    }

    let fg = unsafe { GetForegroundWindow() };
    if fg.is_invalid() || fg == dock_hwnd {
        return false;
    }

    let mut class_buf = [0u16; 64];
    let len = unsafe { GetClassNameW(fg, &mut class_buf) };
    if len > 0 {
        let class = from_wide_slice(&class_buf[..len as usize]);
        if matches!(
            class.as_str(),
            "Progman" | "WorkerW" | "Shell_TrayWnd" | "Shell_SecondaryTrayWnd"
        ) {
            return false;
        }
    }

    let ex_style = unsafe { GetWindowLongPtrW(fg, windows::Win32::UI::WindowsAndMessaging::GWL_EXSTYLE) } as u32;
    if (ex_style & windows::Win32::UI::WindowsAndMessaging::WS_EX_TOOLWINDOW.0) != 0 {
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

    let style = unsafe { GetWindowLongPtrW(fg, GWL_STYLE) } as u32;
    let has_caption = (style & WS_CAPTION.0) == WS_CAPTION.0;
    let exact_monitor_match = rect.left == monitor.left
        && rect.top == monitor.top
        && rect.right == monitor.left + monitor.width
        && rect.bottom == monitor.top + monitor.height;

    !has_caption || exact_monitor_match
}
