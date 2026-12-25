use std::sync::atomic::{AtomicBool, Ordering};

use windows::Win32::Foundation::{HWND, LPARAM};
use windows::Win32::UI::WindowsAndMessaging::{
    EnumWindows, FindWindowExW, FindWindowW, SW_HIDE, SW_SHOWNA, ShowWindow,
};
use windows::core::{BOOL, w};

static DESKTOP_ICONS_HIDDEN: AtomicBool = AtomicBool::new(false);

pub fn is_desktop_icons_hidden() -> bool {
    DESKTOP_ICONS_HIDDEN.load(Ordering::SeqCst)
}

pub fn set_desktop_icons_hidden(hide: bool) {
    if let Some(listview) = find_desktop_listview() {
        unsafe {
            let _ = ShowWindow(listview, if hide { SW_HIDE } else { SW_SHOWNA });
        }
        DESKTOP_ICONS_HIDDEN.store(hide, Ordering::SeqCst);
    }
}

pub fn restore_desktop_icons_if_hidden() {
    if is_desktop_icons_hidden() {
        set_desktop_icons_hidden(false);
    }
}

fn find_desktop_listview() -> Option<HWND> {
    if let Ok(progman) = unsafe { FindWindowW(w!("Progman"), None) }
        && !progman.is_invalid()
        && let Ok(def_view) = unsafe { FindWindowExW(Some(progman), None, w!("SHELLDLL_DefView"), None) }
        && !def_view.is_invalid()
        && let Ok(lv) = unsafe { FindWindowExW(Some(def_view), None, w!("SysListView32"), None) }
        && !lv.is_invalid()
    {
        return Some(lv);
    }

    let mut found: isize = 0;
    unsafe {
        let _ = EnumWindows(
            Some(enum_workerw_proc),
            LPARAM((&mut found as *mut isize) as isize),
        );
    }
    if found != 0 {
        Some(HWND(found as *mut _))
    } else {
        None
    }
}

unsafe extern "system" fn enum_workerw_proc(hwnd: HWND, lparam: LPARAM) -> BOOL {
    let found = unsafe { &mut *(lparam.0 as *mut isize) };
    if let Ok(def_view) = unsafe { FindWindowExW(Some(hwnd), None, w!("SHELLDLL_DefView"), None) }
        && !def_view.is_invalid()
        && let Ok(lv) = unsafe { FindWindowExW(Some(def_view), None, w!("SysListView32"), None) }
        && !lv.is_invalid()
    {
        *found = lv.0 as isize;
        return BOOL(0);
    }
    BOOL(1)
}
