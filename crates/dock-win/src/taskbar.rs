use std::sync::atomic::{AtomicBool, Ordering};

use windows::Win32::Foundation::{HWND, LPARAM};
use windows::Win32::UI::WindowsAndMessaging::{
    EnumWindows, FindWindowW, GetClassNameW, SW_HIDE, SW_SHOWNA, ShowWindow,
};
use windows::core::{BOOL, w};

use crate::win_util::from_wide_slice;

static NATIVE_TASKBAR_HIDDEN: AtomicBool = AtomicBool::new(false);

pub fn is_native_taskbar_hidden() -> bool {
    NATIVE_TASKBAR_HIDDEN.load(Ordering::SeqCst)
}

pub fn set_native_taskbar_hidden(hide: bool) {
    let cmd = if hide { SW_HIDE } else { SW_SHOWNA };

    if let Ok(main_tray) = unsafe { FindWindowW(w!("Shell_TrayWnd"), None) }
        && !main_tray.is_invalid()
    {
        unsafe {
            let _ = ShowWindow(main_tray, cmd);
        }
    }

    let show_flag: isize = if hide { 0 } else { 1 };
    unsafe {
        let _ = EnumWindows(Some(enum_secondary_tray_proc), LPARAM(show_flag));
    }

    NATIVE_TASKBAR_HIDDEN.store(hide, Ordering::SeqCst);
}

pub fn restore_native_taskbar_always() {
    set_native_taskbar_hidden(false);
}

unsafe extern "system" fn enum_secondary_tray_proc(hwnd: HWND, lparam: LPARAM) -> BOOL {
    let mut class_buf = [0u16; 64];
    let len = unsafe { GetClassNameW(hwnd, &mut class_buf) };
    if len > 0 {
        let class_name = from_wide_slice(&class_buf[..len as usize]);
        if class_name == "Shell_SecondaryTrayWnd" {
            let cmd = if lparam.0 == 0 { SW_HIDE } else { SW_SHOWNA };
            unsafe {
                let _ = ShowWindow(hwnd, cmd);
            }
        }
    }
    BOOL(1)
}

/// RAII guard guaranteeing the native Windows taskbar is restored on normal exit or unwind.
pub struct TaskbarGuard;

impl TaskbarGuard {
    pub fn new(hide_initially: bool) -> Self {
        if hide_initially {
            set_native_taskbar_hidden(true);
        }
        Self
    }
}

impl Drop for TaskbarGuard {
    fn drop(&mut self) {
        if is_native_taskbar_hidden() {
            restore_native_taskbar_always();
        }
    }
}
