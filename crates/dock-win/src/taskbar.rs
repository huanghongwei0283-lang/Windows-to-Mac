use std::collections::HashMap;
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, Ordering};

use windows::Win32::Foundation::{COLORREF, HWND, LPARAM, RECT};
use windows::Win32::Graphics::Gdi::{
    CreateRectRgn, DeleteObject, EnumDisplayMonitors, GetMonitorInfoW, HDC, HMONITOR, MONITORINFO,
    SetWindowRgn,
};
use windows::Win32::UI::WindowsAndMessaging::{
    ANIMATIONINFO, EnumWindows, FindWindowW, GWL_EXSTYLE, GetClassNameW, GetWindowLongPtrW,
    IsWindowVisible, LWA_ALPHA, SPI_GETANIMATION, SPI_SETANIMATION, SPI_SETWORKAREA,
    SPIF_SENDCHANGE, SW_HIDE, SW_SHOWNA, SWP_FRAMECHANGED, SWP_NOACTIVATE, SWP_NOMOVE,
    SWP_NOSIZE, SWP_NOZORDER, SetLayeredWindowAttributes, SetWindowLongPtrW, SetWindowPos,
    ShowWindowAsync, SystemParametersInfoW, WS_EX_LAYERED, WS_EX_TRANSPARENT,
};
use windows::core::{BOOL, w};

use crate::win_util::{from_wide_slice, primary_monitor_info};

static NATIVE_TASKBAR_HIDDEN: AtomicBool = AtomicBool::new(false);
static TASKBAR_CLOAK_PAUSED: AtomicBool = AtomicBool::new(false);
static WORK_AREA_EXPANDED: AtomicBool = AtomicBool::new(false);
static SAVED_WORK_AREAS: Mutex<Vec<RECT>> = Mutex::new(Vec::new());
static SAVED_TRAY_EXSTYLES: Mutex<Option<HashMap<isize, isize>>> = Mutex::new(None);
static SAVED_OS_MIN_ANIM: Mutex<Option<i32>> = Mutex::new(None);

pub fn is_native_taskbar_hidden() -> bool {
    NATIVE_TASKBAR_HIDDEN.load(Ordering::SeqCst)
}

pub fn is_taskbar_cloak_paused() -> bool {
    TASKBAR_CLOAK_PAUSED.load(Ordering::SeqCst)
}

/// Completely cloaks a native taskbar window so Windows 11 cannot flash it
/// for even a single frame when pressing Start or opening an app.
fn cloak_taskbar_hwnd(hwnd: HWND) {
    if hwnd.is_invalid() {
        return;
    }
    let key = hwnd.0 as isize;
    let cur_style = unsafe { GetWindowLongPtrW(hwnd, GWL_EXSTYLE) } as isize;
    if let Ok(mut guard) = SAVED_TRAY_EXSTYLES.lock() {
        let map = guard.get_or_insert_with(HashMap::new);
        map.entry(key).or_insert(cur_style);
    }

    let layered = WS_EX_LAYERED.0 as isize;
    let trans = WS_EX_TRANSPARENT.0 as isize;
    let cloaked_style = cur_style | layered | trans;

    unsafe {
        if cloaked_style != cur_style {
            SetWindowLongPtrW(hwnd, GWL_EXSTYLE, cloaked_style);
        }
        let _ = SetLayeredWindowAttributes(hwnd, COLORREF(0), 0, LWA_ALPHA);
        let rgn = CreateRectRgn(0, 0, 0, 0);
        if SetWindowRgn(hwnd, Some(rgn), true) == 0 {
            let _ = DeleteObject(rgn.into());
        }
        // Use ShowWindowAsync so calls from SetWinEventHook never deadlock Explorer.
        let _ = ShowWindowAsync(hwnd, SW_HIDE);
    }
}

fn uncloak_taskbar_hwnd(hwnd: HWND) {
    if hwnd.is_invalid() {
        return;
    }
    let key = hwnd.0 as isize;
    let saved_style = SAVED_TRAY_EXSTYLES
        .lock()
        .ok()
        .and_then(|mut g| g.as_mut().and_then(|m| m.remove(&key)));

    unsafe {
        let _ = SetWindowRgn(hwnd, None, true);
        let _ = SetLayeredWindowAttributes(hwnd, COLORREF(0), 255, LWA_ALPHA);
        let target_style = match saved_style {
            Some(orig) => orig,
            None => {
                let cur = GetWindowLongPtrW(hwnd, GWL_EXSTYLE) as isize;
                cur & !((WS_EX_LAYERED.0 | WS_EX_TRANSPARENT.0) as isize)
            }
        };
        SetWindowLongPtrW(hwnd, GWL_EXSTYLE, target_style);
        let _ = SetWindowPos(
            hwnd,
            None,
            0,
            0,
            0,
            0,
            SWP_NOMOVE | SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE | SWP_FRAMECHANGED,
        );
        let _ = ShowWindowAsync(hwnd, SW_SHOWNA);
    }
}

/// Fast path invoked by `EVENT_OBJECT_SHOW` hook when Explorer tries to pop the native taskbar back up.
pub fn rehide_taskbar_hwnd_if_needed(hwnd: HWND) {
    if !is_native_taskbar_hidden() || is_taskbar_cloak_paused() || hwnd.is_invalid() {
        return;
    }
    if unsafe { IsWindowVisible(hwnd) }.as_bool() {
        cloak_taskbar_hwnd(hwnd);
    }
}

/// Temporarily shows `Shell_TrayWnd` at 0% opacity (zero flash) so Windows 11 UIA can enumerate
/// and invoke real system tray icons / open the overflow flyout without displaying the taskbar.
/// Returns `true` if cloaking was paused and caller must invoke `recloak_tray_after_uia()`.
pub fn reveal_tray_invisibly_for_uia() -> bool {
    if !is_native_taskbar_hidden() {
        return false;
    }
    TASKBAR_CLOAK_PAUSED.store(true, Ordering::SeqCst);
    if let Ok(main_tray) = unsafe { FindWindowW(w!("Shell_TrayWnd"), None) }
        && !main_tray.is_invalid()
    {
        let key = main_tray.0 as isize;
        let cur_style = unsafe { GetWindowLongPtrW(main_tray, GWL_EXSTYLE) } as isize;
        if let Ok(mut guard) = SAVED_TRAY_EXSTYLES.lock() {
            let map = guard.get_or_insert_with(HashMap::new);
            map.entry(key).or_insert(cur_style);
        }
        let cloaked_style = cur_style | (WS_EX_LAYERED.0 as isize) | (WS_EX_TRANSPARENT.0 as isize);
        unsafe {
            if cloaked_style != cur_style {
                SetWindowLongPtrW(main_tray, GWL_EXSTYLE, cloaked_style);
            }
            // Keep alpha=1 (visually invisible, active to Win11 DWM/XAML UIA).
            let _ = SetLayeredWindowAttributes(main_tray, COLORREF(0), 1, LWA_ALPHA);
            let _ = SetWindowRgn(main_tray, None, true);
            let _ = SetWindowPos(
                main_tray,
                None,
                0,
                0,
                0,
                0,
                SWP_NOMOVE | SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE | SWP_FRAMECHANGED,
            );
            let _ = ShowWindowAsync(main_tray, SW_SHOWNA);
        }
    }
    true
}

pub fn recloak_tray_after_uia() {
    TASKBAR_CLOAK_PAUSED.store(false, Ordering::SeqCst);
    if is_native_taskbar_hidden() {
        enforce_native_taskbar_hidden();
    }
}

/// Re-applies cloaking across primary and secondary taskbars (used on Start click, display change, or `TaskbarCreated`).
pub fn enforce_native_taskbar_hidden() {
    if !is_native_taskbar_hidden() || is_taskbar_cloak_paused() {
        return;
    }
    if let Ok(main_tray) = unsafe { FindWindowW(w!("Shell_TrayWnd"), None) }
        && !main_tray.is_invalid()
    {
        cloak_taskbar_hwnd(main_tray);
    }
    unsafe {
        let _ = EnumWindows(Some(enum_secondary_tray_proc), LPARAM(0));
    }
}

pub fn set_native_taskbar_hidden(hide: bool, expand_work_area: bool) {
    // Store desired state first so concurrent EVENT_OBJECT_SHOW hooks stay consistent.
    TASKBAR_CLOAK_PAUSED.store(false, Ordering::SeqCst);
    NATIVE_TASKBAR_HIDDEN.store(hide, Ordering::SeqCst);

    if let Ok(main_tray) = unsafe { FindWindowW(w!("Shell_TrayWnd"), None) }
        && !main_tray.is_invalid()
    {
        if hide {
            cloak_taskbar_hwnd(main_tray);
        } else {
            uncloak_taskbar_hwnd(main_tray);
        }
    }

    let show_flag: isize = if hide { 0 } else { 1 };
    unsafe {
        let _ = EnumWindows(Some(enum_secondary_tray_proc), LPARAM(show_flag));
    }

    if hide && expand_work_area {
        set_expand_work_area(true);
    } else if !hide {
        set_expand_work_area(false);
    }
}

pub fn set_expand_work_area(expand: bool) {
    let mut monitors: Vec<(RECT, RECT)> = Vec::new();
    unsafe {
        let _ = EnumDisplayMonitors(
            None,
            None,
            Some(collect_monitor_rects_proc),
            LPARAM((&mut monitors as *mut Vec<(RECT, RECT)>) as isize),
        );
    }
    if expand {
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
            let topology_matches = saved.len() == monitors.len()
                && saved.iter().all(|s| {
                    monitors.iter().any(|(full, _)| {
                        s.left < full.right
                            && s.right > full.left
                            && s.top < full.bottom
                            && s.bottom > full.top
                    })
                });
            if topology_matches {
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
            } else {
                saved.clear();
                drop(saved);
                restore_work_area_fallback();
            }
        }
        WORK_AREA_EXPANDED.store(false, Ordering::SeqCst);
    }
}

/// Fallback used by `--restore-taskbar` when no saved state exists in memory.
/// Also restores Windows native minimize/restore animations in case v0.3.0 exited abruptly.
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
    ensure_os_window_animation_enabled();
}

pub fn ensure_os_window_animation_enabled() {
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
    if got.is_ok() && info.iMinAnimate == 0 {
        let mut enabled = ANIMATIONINFO {
            cbSize: size_of::<ANIMATIONINFO>() as u32,
            iMinAnimate: 1,
        };
        unsafe {
            let _ = SystemParametersInfoW(
                SPI_SETANIMATION,
                enabled.cbSize,
                Some((&mut enabled as *mut ANIMATIONINFO).cast()),
                SPIF_SENDCHANGE,
            );
        }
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
            if lparam.0 == 0 {
                cloak_taskbar_hwnd(hwnd);
            } else {
                uncloak_taskbar_hwnd(hwnd);
            }
        }
    }
    BOOL(1)
}

/// RAII guard guaranteeing the native Windows taskbar and work areas are always
/// restored on normal exit or panic unwind, while preserving native Windows 11 DWM animations.
pub struct TaskbarGuard;

impl TaskbarGuard {
    pub fn new(hide_initially: bool, expand_work_area: bool) -> Self {
        ensure_os_window_animation_enabled();
        if hide_initially {
            set_native_taskbar_hidden(true, expand_work_area);
        }
        Self
    }
}

impl Drop for TaskbarGuard {
    fn drop(&mut self) {
        restore_native_taskbar_always();
    }
}
