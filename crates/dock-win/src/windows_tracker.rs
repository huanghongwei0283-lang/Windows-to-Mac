use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, AtomicIsize, Ordering};

use dock_core::{AppKey, RunningWindowGroup};
use windows::Win32::Foundation::{CloseHandle, HWND, LPARAM, RECT, WPARAM};
use windows::Win32::Graphics::Dwm::{DWMWA_CLOAKED, DwmGetWindowAttribute};
use windows::Win32::System::Threading::{
    OpenProcess, PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION, QueryFullProcessImageNameW,
};
use windows::Win32::UI::Accessibility::{HWINEVENTHOOK, SetWinEventHook, UnhookWinEvent};
use windows::Win32::UI::Shell::ShellExecuteW;
use windows::Win32::UI::WindowsAndMessaging::{
    CHILDID_SELF, EnumChildWindows, EnumWindows, GW_OWNER, GWL_EXSTYLE, GetClassNameW,
    GetForegroundWindow, GetWindow, GetWindowLongPtrW, GetWindowRect, GetWindowTextLengthW,
    GetWindowTextW, GetWindowThreadProcessId, IsIconic, IsWindowVisible, OBJID_WINDOW,
    PostMessageW, SW_MINIMIZE, SW_RESTORE, SW_SHOW, SetForegroundWindow, ShowWindow, WM_APP,
    WINEVENT_OUTOFCONTEXT, WINEVENT_SKIPOWNPROCESS, WS_EX_APPWINDOW, WS_EX_TOOLWINDOW,
};
use windows::core::{BOOL, HSTRING, PCWSTR, w};

pub const WM_APP_WINDOWS_CHANGED: u32 = WM_APP + 20;
pub const WM_APP_WINDOW_MINIMIZED: u32 = WM_APP + 21;

const EVENT_SYSTEM_FOREGROUND: u32 = 0x0003;
const EVENT_SYSTEM_MINIMIZESTART: u32 = 0x0016;
const EVENT_SYSTEM_MINIMIZEEND: u32 = 0x0017;
const EVENT_OBJECT_CREATE: u32 = 0x8000;
const EVENT_OBJECT_HIDE: u32 = 0x8003;
const EVENT_OBJECT_NAMECHANGE: u32 = 0x800C;

static NOTIFY_HWND: AtomicIsize = AtomicIsize::new(0);
static WINDOWS_DIRTY: AtomicBool = AtomicBool::new(false);

pub fn clear_windows_dirty() {
    WINDOWS_DIRTY.store(false, Ordering::SeqCst);
}

fn mark_windows_dirty() {
    let target = NOTIFY_HWND.load(Ordering::SeqCst);
    if target == 0 {
        return;
    }
    if !WINDOWS_DIRTY.swap(true, Ordering::SeqCst) {
        unsafe {
            let _ = PostMessageW(
                Some(HWND(target as *mut _)),
                WM_APP_WINDOWS_CHANGED,
                WPARAM(0),
                LPARAM(0),
            );
        }
    }
}

pub struct WindowEventHooks {
    hooks: Vec<HWINEVENTHOOK>,
}

impl WindowEventHooks {
    pub fn install(host_hwnd: HWND) -> Self {
        NOTIFY_HWND.store(host_hwnd.0 as isize, Ordering::SeqCst);
        let flags = WINEVENT_OUTOFCONTEXT | WINEVENT_SKIPOWNPROCESS;
        let ranges: &[(u32, u32)] = &[
            (EVENT_SYSTEM_FOREGROUND, EVENT_SYSTEM_FOREGROUND),
            (EVENT_SYSTEM_MINIMIZESTART, EVENT_SYSTEM_MINIMIZEEND),
            (EVENT_OBJECT_CREATE, EVENT_OBJECT_HIDE),
            (EVENT_OBJECT_NAMECHANGE, EVENT_OBJECT_NAMECHANGE),
        ];

        let mut hooks = Vec::with_capacity(ranges.len());
        for &(min_ev, max_ev) in ranges {
            let hook = unsafe {
                SetWinEventHook(min_ev, max_ev, None, Some(win_event_proc), 0, 0, flags)
            };
            if !hook.is_invalid() {
                hooks.push(hook);
            }
        }
        Self { hooks }
    }
}

impl Drop for WindowEventHooks {
    fn drop(&mut self) {
        NOTIFY_HWND.store(0, Ordering::SeqCst);
        for hook in self.hooks.drain(..) {
            unsafe {
                let _ = UnhookWinEvent(hook);
            }
        }
    }
}

unsafe extern "system" fn win_event_proc(
    _hook: HWINEVENTHOOK,
    event: u32,
    hwnd: HWND,
    id_object: i32,
    id_child: i32,
    _event_thread: u32,
    _event_time: u32,
) {
    if hwnd.is_invalid() {
        return;
    }
    if id_object != OBJID_WINDOW.0 || id_child != CHILDID_SELF as i32 {
        return;
    }
    if event == EVENT_SYSTEM_MINIMIZESTART {
        let target = NOTIFY_HWND.load(Ordering::SeqCst);
        if target != 0 {
            unsafe {
                let _ = PostMessageW(
                    Some(HWND(target as *mut _)),
                    WM_APP_WINDOW_MINIMIZED,
                    WPARAM(hwnd.0 as usize),
                    LPARAM(0),
                );
            }
        }
    }
    mark_windows_dirty();
}

struct EnumContext {
    own_pid: u32,
    groups: Vec<RunningWindowGroup>,
    index_by_key: HashMap<String, usize>,
}

pub fn enumerate_running_groups(own_pid: u32) -> (Vec<RunningWindowGroup>, Option<usize>) {
    let mut ctx = EnumContext {
        own_pid,
        groups: Vec::new(),
        index_by_key: HashMap::new(),
    };

    unsafe {
        let _ = EnumWindows(
            Some(enum_top_window_proc),
            LPARAM((&mut ctx as *mut EnumContext) as isize),
        );
    }

    let fg = unsafe { GetForegroundWindow() };
    let focused_hwnd = if !fg.is_invalid() && window_pid(fg) != own_pid {
        Some(fg.0 as usize)
    } else {
        None
    };

    (ctx.groups, focused_hwnd)
}

pub fn get_window_title_and_rect(hwnd_raw: usize) -> (String, Option<RECT>) {
    let hwnd = HWND(hwnd_raw as *mut _);
    if hwnd.is_invalid() {
        return (String::new(), None);
    }
    let title = window_title(hwnd);
    let mut rect = RECT::default();
    let r = if unsafe { GetWindowRect(hwnd, &mut rect) }.is_ok()
        && rect.right > rect.left
        && rect.bottom > rect.top
    {
        Some(rect)
    } else {
        None
    };
    (title, r)
}

pub fn query_hwnd_exe_and_title(hwnd: HWND) -> Option<(String, String)> {
    if hwnd.is_invalid() {
        return None;
    }
    let class_name = window_class_name(hwnd);
    let pid = if class_name == "ApplicationFrameWindow" {
        find_uwp_child_pid(hwnd).unwrap_or_else(|| window_pid(hwnd))
    } else {
        window_pid(hwnd)
    };
    let exe_path = query_process_exe_path(pid)?;
    let label = friendly_app_label(&exe_path, hwnd);
    Some((exe_path, label))
}

pub fn is_desktop_window(hwnd: HWND) -> bool {
    if hwnd.is_invalid() {
        return false;
    }
    let cls = window_class_name(hwnd);
    matches!(cls.as_str(), "Progman" | "WorkerW")
}

unsafe extern "system" fn enum_top_window_proc(hwnd: HWND, lparam: LPARAM) -> BOOL {
    let ctx = unsafe { &mut *(lparam.0 as *mut EnumContext) };
    if hwnd.is_invalid() || window_pid(hwnd) == ctx.own_pid {
        return BOOL(1);
    }
    if !is_taskbar_window(hwnd) {
        return BOOL(1);
    }

    let class_name = window_class_name(hwnd);
    if matches!(
        class_name.as_str(),
        "Progman"
            | "WorkerW"
            | "Shell_TrayWnd"
            | "Shell_SecondaryTrayWnd"
            | "Windows.UI.Core.CoreWindow"
    ) {
        return BOOL(1);
    }

    let pid = if class_name == "ApplicationFrameWindow" {
        find_uwp_child_pid(hwnd).unwrap_or_else(|| window_pid(hwnd))
    } else {
        window_pid(hwnd)
    };

    let Some(exe_path) = query_process_exe_path(pid) else {
        return BOOL(1);
    };

    let key = AppKey::from_exe_path(&exe_path);
    if key.as_str().is_empty() || key.as_str() == "applicationframehost.exe" {
        return BOOL(1);
    }

    if let Some(&idx) = ctx.index_by_key.get(key.as_str()) {
        ctx.groups[idx].hwnds.push(hwnd.0 as usize);
    } else {
        let label = friendly_app_label(&exe_path, hwnd);
        let idx = ctx.groups.len();
        ctx.index_by_key.insert(key.as_str().to_string(), idx);
        ctx.groups.push(RunningWindowGroup {
            key,
            label,
            exe_path,
            hwnds: vec![hwnd.0 as usize],
        });
    }

    BOOL(1)
}

fn is_taskbar_window(hwnd: HWND) -> bool {
    if !unsafe { IsWindowVisible(hwnd) }.as_bool() {
        return false;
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
        return false;
    }

    let ex_style = unsafe { GetWindowLongPtrW(hwnd, GWL_EXSTYLE) } as u32;
    let is_app_window = (ex_style & WS_EX_APPWINDOW.0) != 0;
    let is_tool_window = (ex_style & WS_EX_TOOLWINDOW.0) != 0;
    if is_tool_window && !is_app_window {
        return false;
    }

    let owner = unsafe { GetWindow(hwnd, GW_OWNER) }.unwrap_or_default();
    if !owner.is_invalid() && !is_app_window {
        return false;
    }

    let mut rect = RECT::default();
    if unsafe { GetWindowRect(hwnd, &mut rect) }.is_err() {
        return false;
    }
    if rect.right <= rect.left || rect.bottom <= rect.top {
        return false;
    }

    let title_len = unsafe { GetWindowTextLengthW(hwnd) };
    title_len > 0 || is_app_window
}

pub fn window_class_name(hwnd: HWND) -> String {
    let mut buf = [0u16; 128];
    let len = unsafe { GetClassNameW(hwnd, &mut buf) };
    if len <= 0 {
        return String::new();
    }
    String::from_utf16_lossy(&buf[..len as usize])
}

fn window_title(hwnd: HWND) -> String {
    let len = unsafe { GetWindowTextLengthW(hwnd) };
    if len <= 0 {
        return String::new();
    }
    let mut buf = vec![0u16; (len as usize) + 1];
    let copied = unsafe { GetWindowTextW(hwnd, &mut buf) };
    if copied <= 0 {
        return String::new();
    }
    String::from_utf16_lossy(&buf[..copied as usize])
}

pub fn window_pid(hwnd: HWND) -> u32 {
    let mut pid: u32 = 0;
    unsafe {
        GetWindowThreadProcessId(hwnd, Some(&mut pid));
    }
    pid
}

struct UwpChildSearch {
    host_pid: u32,
    found_pid: Option<u32>,
}

fn find_uwp_child_pid(host_hwnd: HWND) -> Option<u32> {
    let mut search = UwpChildSearch {
        host_pid: window_pid(host_hwnd),
        found_pid: None,
    };
    unsafe {
        let _ = EnumChildWindows(
            Some(host_hwnd),
            Some(enum_uwp_child_proc),
            LPARAM((&mut search as *mut UwpChildSearch) as isize),
        );
    }
    search.found_pid
}

unsafe extern "system" fn enum_uwp_child_proc(child: HWND, lparam: LPARAM) -> BOOL {
    let search = unsafe { &mut *(lparam.0 as *mut UwpChildSearch) };
    let child_pid = window_pid(child);
    if child_pid != 0 && child_pid != search.host_pid {
        let cls = window_class_name(child);
        if cls == "Windows.UI.Core.CoreWindow" {
            search.found_pid = Some(child_pid);
            return BOOL(0);
        }
    }
    BOOL(1)
}

pub fn query_process_exe_path(pid: u32) -> Option<String> {
    if pid == 0 {
        return None;
    }
    let handle = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid) }.ok()?;
    let mut buf = [0u16; 1024];
    let mut len = buf.len() as u32;
    let ok = unsafe {
        QueryFullProcessImageNameW(
            handle,
            PROCESS_NAME_WIN32,
            windows::core::PWSTR(buf.as_mut_ptr()),
            &mut len,
        )
    };
    unsafe {
        let _ = CloseHandle(handle);
    }
    if ok.is_ok() && len > 0 {
        Some(String::from_utf16_lossy(&buf[..len as usize]))
    } else {
        None
    }
}

fn friendly_app_label(exe_path: &str, hwnd: HWND) -> String {
    let file_name = exe_path.rsplit(['\\', '/']).next().unwrap_or(exe_path);
    let stem = file_name
        .strip_suffix(".exe")
        .or_else(|| file_name.strip_suffix(".EXE"))
        .unwrap_or(file_name);

    match stem.to_ascii_lowercase().as_str() {
        "wechat" | "weixin" => return "微信".to_string(),
        "qq" => return "QQ".to_string(),
        "tim" => return "TIM".to_string(),
        "dingtalk" => return "钉钉".to_string(),
        "feishu" | "lark" => return "飞书".to_string(),
        "explorer" => return "访达".to_string(),
        "notepad" => return "备忘录".to_string(),
        _ => {}
    }

    if !stem.is_empty() && stem.len() <= 24 {
        let mut chars = stem.chars();
        if let Some(first) = chars.next() {
            return first.to_uppercase().collect::<String>() + chars.as_str();
        }
    }
    let title = window_title(hwnd);
    if !title.is_empty() {
        title.chars().take(28).collect()
    } else {
        stem.to_string()
    }
}

pub fn activate_or_toggle_group(hwnds: &[usize], currently_focused: bool) {
    let Some(&first) = hwnds.first() else {
        return;
    };

    if hwnds.len() == 1 {
        let hwnd = HWND(first as *mut _);
        unsafe {
            if currently_focused && !IsIconic(hwnd).as_bool() {
                let _ = ShowWindow(hwnd, SW_MINIMIZE);
            } else {
                if IsIconic(hwnd).as_bool() {
                    let _ = ShowWindow(hwnd, SW_RESTORE);
                } else {
                    let _ = ShowWindow(hwnd, SW_SHOW);
                }
                let _ = SetForegroundWindow(hwnd);
            }
        }
        return;
    }

    let target_raw = if currently_focused {
        let fg = unsafe { GetForegroundWindow() }.0 as usize;
        if let Some(pos) = hwnds.iter().position(|&h| h == fg) {
            hwnds[(pos + 1) % hwnds.len()]
        } else {
            first
        }
    } else {
        first
    };

    let hwnd = HWND(target_raw as *mut _);
    unsafe {
        if IsIconic(hwnd).as_bool() {
            let _ = ShowWindow(hwnd, SW_RESTORE);
        } else {
            let _ = ShowWindow(hwnd, SW_SHOW);
        }
        let _ = SetForegroundWindow(hwnd);
    }
}

pub fn launch_app(target: &str, args: Option<&str>) {
    let target_h = HSTRING::from(target);
    let args_h = args.map(HSTRING::from);
    let args_ptr = args_h.as_ref().map_or(PCWSTR::null(), |s| PCWSTR(s.as_ptr()));
    unsafe {
        let _ = ShellExecuteW(
            None,
            w!("open"),
            PCWSTR(target_h.as_ptr()),
            args_ptr,
            PCWSTR::null(),
            SW_SHOW,
        );
    }
}
