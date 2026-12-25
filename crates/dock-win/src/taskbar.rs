use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, Ordering};

use windows::Win32::Foundation::{HWND, LPARAM, RECT};
use windows::Win32::Graphics::Gdi::{
    EnumDisplayMonitors, GetMonitorInfoW, HDC, HMONITOR, MONITORINFO,
};
use windows::Win32::UI::WindowsAndMessaging::{
    ANIMATIONINFO, EnumWindows, FindWindowW, GetClassNameW, SPI_GETANIMATION, SPI_SETANIMATION,
    SPI_SETWORKAREA, SPIF_SENDCHANGE, SW_HIDE, SW_SHOWNA, ShowWindow, SystemParametersInfoW,
};
use windows::core::{BOOL, w};

use crate::win_util::{from_wide_slice, primary_monitor_info};

static NATIVE_TASKBAR_HIDDEN: AtomicBool = AtomicBool::new(false);
static WORK_AREA_EXPANDED: AtomicBool = AtomicBool::new(false);
static SAVED_WORK_AREAS: Mutex<Vec<RECT>> = Mutex::new(Vec::new());
static SAVED_OS_MIN_ANIM: Mutex<Option<i32>> = Mutex::new(None);

pub fn is_native_taskbar_hidden() -> bool {
    NATIVE_TASKBAR_HIDDEN.load(Ordering::SeqCst)
}

pub fn set_native_taskbar_hidden(hide: bool, expand_work_area: bool) {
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

    if hide && expand_work_area {
        set_expand_work_area(true);
    } else if !hide {
        set_expand_work_area(false);
    }
}

pub fn set_expand_work_area(expand: bool) {
    if expand {
        let mut monitors: Vec<(RECT, RECT)> = Vec::new();
        unsafe {
            let _ = EnumDisplayMonitors(
                None,
                None,
                Some(collect_monitor_rects_proc),
                LPARAM((&mut monitors as *mut Vec<(RECT, RECT)>) as isize),
            );
        }
        if monitors.is_empty() {
            return;
        }
        if let Ok(mut saved) = SAVED_WORK_AREAS.lock()
            && saved.is_empty()
        {
            for &(_, work) in &monitors {
                saved.push(work);
            }
        }
        for &(full, _) in &monitors {
            let mut target = full;
            unsafe {
                let _ = SystemParametersInfoW(
                    SPI_SETWORKAREA,
                    0,
                    Some((&mut target as *mut RECT).cast()),
                    SPIF_SENDCHANGE,
                );
            }
        }
        WORK_AREA_EXPANDED.store(true, Ordering::SeqCst);
    } else if let Ok(mut saved) = SAVED_WORK_AREAS.lock() {
        if !saved.is_empty() {
            for rect in saved.drain(..) {
                let mut target = rect;
                unsafe {
                    let _ = SystemParametersInfoW(
                        SPI_SETWORKAREA,
                        0,
                        Some((&mut target as *mut RECT).cast()),
                        SPIF_SENDCHANGE,
                    );
                }
            }
        }
        WORK_AREA_EXPANDED.store(false, Ordering::SeqCst);
    }
}

/// Fallback used by `--restore-taskbar` when no saved work area exists in memory.
pub fn restore_work_area_fallback() {
    let mut monitors: Vec<(RECT, RECT)> = Vec::new();
    unsafe {
        let _ = EnumDisplayMonitors(
            None,
            None,
            Some(collect_monitor_rects_proc),
            LPARAM((&mut monitors as *mut Vec<(RECT, RECT)>) as isize),
        );
    }
    let prim = primary_monitor_info();
    let taskbar_h = (48.0 * prim.scale).round() as i32;
    for (full, work) in monitors {
        if work.left == full.left
            && work.top == full.top
            && work.right == full.right
            && work.bottom == full.bottom
        {
            let mut restored = RECT {
                bottom: full.bottom - taskbar_h,
                ..full
            };
            unsafe {
                let _ = SystemParametersInfoW(
                    SPI_SETWORKAREA,
                    0,
                    Some((&mut restored as *mut RECT).cast()),
                    SPIF_SENDCHANGE,
                );
            }
        }
    }
}

pub fn set_os_window_animation_disabled(disable: bool) {
    if disable {
        let mut info = ANIMATIONINFO {
            cbSize: size_of::<ANIMATIONINFO>() as u32,
            iMinAnimate: 0,
        };
        let got = unsafe {
            SystemParametersInfoW(
                SPI_GETANIMATION,
                info.cbSize,
                Some((&mut info as *mut ANIMATIONINFO).cast()),
                Default::default(),
            )
        };
        if got.is_ok() {
            if let Ok(mut saved) = SAVED_OS_MIN_ANIM.lock()
                && saved.is_none()
            {
                *saved = Some(info.iMinAnimate);
            }
            if info.iMinAnimate != 0 {
                let mut disabled = ANIMATIONINFO {
                    cbSize: size_of::<ANIMATIONINFO>() as u32,
                    iMinAnimate: 0,
                };
                unsafe {
                    let _ = SystemParametersInfoW(
                        SPI_SETANIMATION,
                        disabled.cbSize,
                        Some((&mut disabled as *mut ANIMATIONINFO).cast()),
                        SPIF_SENDCHANGE,
                    );
                }
            }
        }
    } else {
        restore_os_window_animation();
    }
}

pub fn restore_os_window_animation() {
    if let Ok(mut saved) = SAVED_OS_MIN_ANIM.lock()
        && let Some(orig) = saved.take()
    {
        let mut restored = ANIMATIONINFO {
            cbSize: size_of::<ANIMATIONINFO>() as u32,
            iMinAnimate: orig,
        };
        unsafe {
            let _ = SystemParametersInfoW(
                SPI_SETANIMATION,
                restored.cbSize,
                Some((&mut restored as *mut ANIMATIONINFO).cast()),
                SPIF_SENDCHANGE,
            );
        }
    }
}

pub fn restore_native_taskbar_always() {
    set_native_taskbar_hidden(false, false);
    if WORK_AREA_EXPANDED.load(Ordering::SeqCst) {
        set_expand_work_area(false);
    }
    restore_os_window_animation();
}

unsafe extern "system" fn collect_monitor_rects_proc(
    hmon: HMONITOR,
    _hdc: HDC,
    _rect: *mut RECT,
    lparam: LPARAM,
) -> BOOL {
    let list = unsafe { &mut *(lparam.0 as *mut Vec<(RECT, RECT)>) };
    let mut info = MONITORINFO {
        cbSize: size_of::<MONITORINFO>() as u32,
        ..Default::default()
    };
    if unsafe { GetMonitorInfoW(hmon, &mut info) }.as_bool() {
        list.push((info.rcMonitor, info.rcWork));
    }
    BOOL(1)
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

/// RAII guard guaranteeing the native Windows taskbar, work areas, and OS window
/// animation settings are always restored on normal exit or panic unwind.
pub struct TaskbarGuard;

impl TaskbarGuard {
    pub fn new(hide_initially: bool, expand_work_area: bool, disable_os_anim: bool) -> Self {
        if hide_initially {
            set_native_taskbar_hidden(true, expand_work_area);
        }
        if disable_os_anim {
            set_os_window_animation_disabled(true);
        }
        Self
    }
}

impl Drop for TaskbarGuard {
    fn drop(&mut self) {
        restore_native_taskbar_always();
    }
}
