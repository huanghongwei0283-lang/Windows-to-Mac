use std::collections::{HashMap, HashSet};
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use dock_core::{AppKey, RunningWindowGroup};
use windows::Win32::Foundation::{COLORREF, CloseHandle, HANDLE, HWND, LPARAM, RECT, WPARAM};
use windows::Win32::Graphics::Dwm::{DWMWA_CLOAKED, DwmGetWindowAttribute};
use windows::Win32::Graphics::Gdi::{
    RDW_ALLCHILDREN, RDW_FRAME, RDW_INVALIDATE, RDW_UPDATENOW, RedrawWindow,
};
use windows::Win32::System::Com::{
    CLSCTX_INPROC_SERVER, COINIT_MULTITHREADED, CoCreateInstance, CoInitializeEx, CoUninitialize,
};
use windows::Win32::System::Diagnostics::ToolHelp::{
    CreateToolhelp32Snapshot, PROCESSENTRY32W, Process32FirstW, Process32NextW, TH32CS_SNAPPROCESS,
};
use windows::Win32::System::Threading::{
    OpenProcess, PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION, QueryFullProcessImageNameW,
};
use windows::Win32::UI::Accessibility::{
    CUIAutomation, HWINEVENTHOOK, IUIAutomation, IUIAutomationElement,
    IUIAutomationInvokePattern, IUIAutomationLegacyIAccessiblePattern, SetWinEventHook,
    TreeScope_Descendants, UIA_InvokePatternId, UIA_LegacyIAccessiblePatternId, UnhookWinEvent,
};
use windows::Win32::UI::Input::KeyboardAndMouse::{IsWindowEnabled, VK_W, VK_Z};
use windows::Win32::UI::Shell::ShellExecuteW;
use windows::Win32::UI::WindowsAndMessaging::{
    AllowSetForegroundWindow, CHILDID_SELF, EnumChildWindows, EnumWindows, FindWindowW, GW_OWNER,
    GWL_EXSTYLE, GetClassNameW, GetForegroundWindow, GetLastActivePopup, GetWindow,
    GetWindowLongPtrW, GetWindowPlacement, GetWindowRect, GetWindowTextLengthW, GetWindowTextW,
    GetWindowThreadProcessId, HWND_TOP, IsIconic, IsWindow, IsWindowVisible, LWA_ALPHA,
    OBJID_WINDOW, PostMessageW, SC_RESTORE, SW_HIDE, SW_MINIMIZE, SW_RESTORE, SW_SHOW,
    SWP_ASYNCWINDOWPOS, SWP_NOMOVE, SWP_NOSIZE, SetForegroundWindow, SetLayeredWindowAttributes,
    SetWindowLongPtrW, SetWindowPos, ShowWindowAsync, WINDOWPLACEMENT, WINEVENT_OUTOFCONTEXT,
    WINEVENT_SKIPOWNPROCESS, WM_APP, WM_SYSCOMMAND, WS_EX_APPWINDOW, WS_EX_LAYERED,
    WS_EX_TOOLWINDOW, WS_EX_TRANSPARENT,
};
use windows::core::{BOOL, HSTRING, PCWSTR, w};

use crate::input_sim;
use crate::win_util::from_wide_slice;

pub const WM_APP_WINDOWS_CHANGED: u32 = WM_APP + 20;
pub const WM_APP_WINDOW_MINIMIZED: u32 = WM_APP + 21;

const EVENT_SYSTEM_FOREGROUND: u32 = 0x0003;
const EVENT_SYSTEM_MINIMIZESTART: u32 = 0x0016;
const EVENT_SYSTEM_MINIMIZEEND: u32 = 0x0017;
const EVENT_OBJECT_CREATE: u32 = 0x8000;
const EVENT_OBJECT_SHOW: u32 = 0x8002;
const EVENT_OBJECT_HIDE: u32 = 0x8003;
const EVENT_OBJECT_NAMECHANGE: u32 = 0x800C;

static NOTIFY_HWND: AtomicIsize = AtomicIsize::new(0);
static WINDOWS_DIRTY: AtomicBool = AtomicBool::new(false);
static TRAY_WORKER_BUSY: AtomicBool = AtomicBool::new(false);

use std::sync::atomic::AtomicIsize;

struct OwnedHandle(HANDLE);
impl Drop for OwnedHandle {
    fn drop(&mut self) {
        if !self.0.is_invalid() {
            unsafe {
                let _ = CloseHandle(self.0);
            }
        }
    }
}

struct BusyGuard;
impl Drop for BusyGuard {
    fn drop(&mut self) {
        TRAY_WORKER_BUSY.store(false, Ordering::SeqCst);
    }
}

struct ComGuard(bool);
impl Drop for ComGuard {
    fn drop(&mut self) {
        if self.0 {
            unsafe {
                CoUninitialize();
            }
        }
    }
}

struct SilentTrayRevealGuard(bool);
impl Drop for SilentTrayRevealGuard {
    fn drop(&mut self) {
        if self.0 {
            crate::taskbar::recloak_tray_after_uia();
        }
    }
}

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
            let hook =
                unsafe { SetWinEventHook(min_ev, max_ev, None, Some(win_event_proc), 0, 0, flags) };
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
    // Zero-flash guard: asynchronously re-cloak Explorer's taskbar whenever Windows attempts to show it.
    if event == EVENT_OBJECT_SHOW
        && crate::taskbar::is_native_taskbar_hidden()
        && !crate::taskbar::is_taskbar_cloak_paused()
    {
        let cls = window_class_name(hwnd);
        if cls == "Shell_TrayWnd" || cls == "Shell_SecondaryTrayWnd" {
            crate::taskbar::rehide_taskbar_hwnd_if_needed(hwnd);
            return;
        }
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

/// Brings a window to the foreground asynchronously with zero cross-process thread-input deadlock.
pub fn force_activate_window(hwnd: HWND) {
    if hwnd.is_invalid() || !unsafe { IsWindow(Some(hwnd)) }.as_bool() {
        return;
    }
    let popup = unsafe { GetLastActivePopup(hwnd) };
    let target = if !popup.is_invalid()
        && popup != hwnd
        && unsafe { IsWindowVisible(popup) }.as_bool()
        && unsafe { IsWindowEnabled(popup) }.as_bool()
    {
        popup
    } else {
        hwnd
    };
    let target_pid = window_pid(target);
    unsafe {
        let _ = AllowSetForegroundWindow(target_pid);
        if IsIconic(target).as_bool() {
            let _ = ShowWindowAsync(target, SW_RESTORE);
        } else if !IsWindowVisible(target).as_bool() {
            let _ = ShowWindowAsync(target, SW_SHOW);
        }
        let _ = SetWindowPos(
            target,
            Some(HWND_TOP),
            0,
            0,
            0,
            0,
            SWP_NOMOVE | SWP_NOSIZE | SWP_ASYNCWINDOWPOS,
        );
        let _ = SetForegroundWindow(target);
    }
}

pub fn exe_matches_alias(a: &str, b: &str) -> bool {
    let al = a.to_ascii_lowercase();
    let bl = b.to_ascii_lowercase();
    if al == bl {
        return true;
    }
    let is_wechat = |s: &str| matches!(s, "wechat.exe" | "weixin.exe");
    let is_qq = |s: &str| matches!(s, "qq.exe" | "qqsclauncher.exe");
    (is_wechat(&al) && is_wechat(&bl)) || (is_qq(&al) && is_qq(&bl))
}

/// Safely restores a visible minimized (`IsIconic`) window with valid normal bounds.
/// Uses async `WM_SYSCOMMAND(SC_RESTORE)` + `ShowWindowAsync(SW_RESTORE)` with zero `AttachThreadInput`.
pub fn restore_minimized_window_safe(hwnd: HWND) {
    if hwnd.is_invalid() || !unsafe { IsWindow(Some(hwnd)) }.as_bool() {
        return;
    }
    let target_pid = window_pid(hwnd);
    unsafe {
        let _ = AllowSetForegroundWindow(target_pid);
        let _ = PostMessageW(
            Some(hwnd),
            WM_SYSCOMMAND,
            WPARAM(SC_RESTORE as usize),
            LPARAM(0),
        );
        let _ = ShowWindowAsync(hwnd, SW_RESTORE);
        let _ = SetWindowPos(
            hwnd,
            Some(HWND_TOP),
            0,
            0,
            0,
            0,
            SWP_NOMOVE | SWP_NOSIZE | SWP_ASYNCWINDOWPOS,
        );
        let _ = SetForegroundWindow(hwnd);
    }
}

pub fn has_valid_normal_placement(hwnd: HWND) -> bool {
    let mut wp = WINDOWPLACEMENT {
        length: size_of::<WINDOWPLACEMENT>() as u32,
        ..Default::default()
    };
    if unsafe { GetWindowPlacement(hwnd, &mut wp) }.is_err() {
        return false;
    }
    let nw = wp.rcNormalPosition.right - wp.rcNormalPosition.left;
    let nh = wp.rcNormalPosition.bottom - wp.rcNormalPosition.top;
    nw >= 240
        && nh >= 180
        && wp.rcNormalPosition.left > -10000
        && wp.rcNormalPosition.top > -10000
}

fn collect_pids_by_exe(exe_name_lower: &str) -> HashSet<u32> {
    let mut pids = HashSet::new();
    let Ok(snap) = (unsafe { CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) }) else {
        return pids;
    };
    let _guard = OwnedHandle(snap);
    let mut entry = PROCESSENTRY32W {
        dwSize: size_of::<PROCESSENTRY32W>() as u32,
        ..Default::default()
    };
    if unsafe { Process32FirstW(snap, &mut entry) }.is_err() {
        return pids;
    }
    loop {
        let name = from_wide_slice(&entry.szExeFile).to_ascii_lowercase();
        if exe_matches_alias(&name, exe_name_lower) {
            pids.insert(entry.th32ProcessID);
        }
        if unsafe { Process32NextW(snap, &mut entry) }.is_err() {
            break;
        }
    }
    pids
}

pub fn is_process_running_by_exe(exe_name_lower: &str) -> bool {
    !collect_pids_by_exe(exe_name_lower).is_empty()
}

pub fn is_multi_instance_risk_im(exe_name_lower: &str) -> bool {
    matches!(
        exe_name_lower,
        "wechat.exe" | "weixin.exe" | "wxwork.exe" | "qq.exe" | "qqsclauncher.exe" | "tim.exe"
    )
}

/// Identifies Qt / Electron apps whose tray-hidden windows can freeze or turn blank if forced
/// visible via external `ShowWindow` instead of their own notification-icon handler.
pub fn is_qt_or_electron_tray_app(exe_name_lower: &str) -> bool {
    matches!(
        exe_name_lower,
        "weixin.exe"
            | "wechat.exe"
            | "qq.exe"
            | "qqsclauncher.exe"
            | "tim.exe"
            | "wxwork.exe"
            | "dingtalk.exe"
            | "telegram.exe"
            | "discord.exe"
            | "steam.exe"
            | "feishu.exe"
            | "lark.exe"
    )
}

struct WindowCandidateCtx {
    pids: HashSet<u32>,
    own_pid: u32,
    allow_hidden_restore: bool,
    visible_best: Option<(HWND, i32)>,
    minimized_best: Option<(HWND, i32)>,
    safe_restore_best: Option<(HWND, i32)>,
    classic_hidden_im_best: Option<(HWND, i32)>,
}

/// Restores a running app cleanly without ever freezing Qt/Electron tray apps or popping open
/// the Windows 11 system tray overflow flyout on normal Dock app clicks:
/// 1. Priority 1: healthy on-screen visible window -> async foreground activate.
/// 2. Priority 1.5: visible minimized (`IsIconic`) window with valid normal bounds -> safe async restore.
/// 3. Priority 2: safe non-Qt / non-Electron hidden window -> async restore + redraw.
/// 4. Priority 3: tray-hidden Win11 XAML Island UIA invoke (+ classic IM / hotkey fallbacks) when
///    `allow_tray_invoke` is true or for multi-instance-risk IM apps (`WeChat`/`QQ`/etc.).
pub fn activate_running_app_by_exe(
    exe_name_lower: &str,
    own_pid: u32,
    host_hwnd_raw: isize,
    allow_tray_invoke: bool,
    fallback_exe_path: Option<&str>,
) -> bool {
    let pids = collect_pids_by_exe(exe_name_lower);
    if pids.is_empty() {
        return false;
    }
    let mut ctx = WindowCandidateCtx {
        pids,
        own_pid,
        allow_hidden_restore: !is_qt_or_electron_tray_app(exe_name_lower),
        visible_best: None,
        minimized_best: None,
        safe_restore_best: None,
        classic_hidden_im_best: None,
    };
    unsafe {
        let _ = EnumWindows(
            Some(enum_app_candidate_proc),
            LPARAM((&mut ctx as *mut WindowCandidateCtx) as isize),
        );
    }

    if let Some((hwnd, _)) = ctx.visible_best {
        force_activate_window(hwnd);
        return true;
    }

    if let Some((hwnd, _)) = ctx.minimized_best {
        restore_minimized_window_safe(hwnd);
        return true;
    }

    if let Some((hwnd, _)) = ctx.safe_restore_best {
        force_activate_window(hwnd);
        unsafe {
            let _ = RedrawWindow(
                Some(hwnd),
                None,
                None,
                RDW_INVALIDATE | RDW_UPDATENOW | RDW_FRAME | RDW_ALLCHILDREN,
            );
        }
        return true;
    }

    if allow_tray_invoke || is_multi_instance_risk_im(exe_name_lower) {
        let fallback_for_non_im = (!is_multi_instance_risk_im(exe_name_lower))
            .then(|| fallback_exe_path.unwrap_or("").to_string())
            .filter(|s| !s.is_empty());
        spawn_uia_tray_invoke(
            exe_name_lower.to_string(),
            own_pid,
            host_hwnd_raw,
            fallback_for_non_im,
        );
        return true;
    }

    false
}

unsafe extern "system" fn enum_app_candidate_proc(hwnd: HWND, lparam: LPARAM) -> BOOL {
    let ctx = unsafe { &mut *(lparam.0 as *mut WindowCandidateCtx) };
    if hwnd.is_invalid() || !unsafe { IsWindowEnabled(hwnd) }.as_bool() {
        return BOOL(1);
    }
    let pid = window_pid(hwnd);
    if pid == ctx.own_pid || !ctx.pids.contains(&pid) {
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

    let cls = window_class_name(hwnd);
    if matches!(
        cls.as_str(),
        "IME"
            | "MSCTFIME UI"
            | "Default IME"
            | "GDI+ Hook Window Class"
            | "CicMarshalWndClass"
            | "OleMainThreadWndClass"
            | "tooltips_class32"
            | "TrayNotifyWnd"
            | "DummyDWMListenerWindow"
            | "Chrome_MessageWindow"
            | "Chrome_SystemMessageWindow"
            | "EdgeUiInputWndClass"
            | "Qt5TrayIconMessageWindowClass"
            | "Qt6TrayIconMessageWindowClass"
            | "WxTrayIconMessageWindow"
            | "Electron_NotifyIconHostWindow"
    ) {
        return BOOL(1);
    }

    let title = window_title(hwnd);
    let visible = unsafe { IsWindowVisible(hwnd) }.as_bool();
    let iconic = unsafe { IsIconic(hwnd) }.as_bool();
    let mut rect = RECT::default();
    let has_rect = unsafe { GetWindowRect(hwnd, &mut rect) }.is_ok();

    let is_qt_or_electron = cls.starts_with("Qt") || cls == "Chrome_WidgetWin_1";
    let is_classic_im = matches!(cls.as_str(), "WeChatMainWndForPC" | "TXGuiFoundation");
    let known_main_class = matches!(
        cls.as_str(),
        "WeChatMainWndForPC"
            | "TXGuiFoundation"
            | "OrpheusBrowserHost"
            | "vguiPopupWindow"
            | "SDL_app"
            | "DingTalk"
            | "StandardFrame"
    ) || (cls.starts_with("Qt") && cls.ends_with("QWindowIcon"))
        || cls == "Chrome_WidgetWin_1";

    let mut score: i32 = 0;
    if known_main_class {
        score += 1000;
    }
    if matches!(
        title.as_str(),
        "微信" | "Weixin" | "WeChat" | "QQ" | "TIM" | "钉钉" | "飞书" | "Steam" | "网易云音乐"
    ) {
        score += 400;
    }
    if !title.is_empty() {
        score += 200;
    }
    let ex_style = unsafe { GetWindowLongPtrW(hwnd, GWL_EXSTYLE) } as u32;
    let is_tool = (ex_style & WS_EX_TOOLWINDOW.0) != 0;
    let owner = unsafe { GetWindow(hwnd, GW_OWNER) }.unwrap_or_default();
    if (!owner.is_invalid() || is_tool) && !known_main_class {
        score -= 500;
    }

    // Priority 1: Healthy on-screen visible window (instant & never freezes).
    if visible
        && !iconic
        && has_rect
        && rect.left > -10000
        && rect.top > -10000
        && rect.left < 30000
        && rect.top < 30000
        && (rect.right - rect.left) >= 120
        && (rect.bottom - rect.top) >= 80
        && score > 0
        && ctx.visible_best.is_none_or(|(_, best)| score > best)
    {
        ctx.visible_best = Some((hwnd, score));
        return BOOL(1);
    }

    // Priority 1.5: Visible minimized window with valid normal bounds (safe for Qt/Electron too).
    if visible
        && iconic
        && score > 0
        && has_valid_normal_placement(hwnd)
        && ctx.minimized_best.is_none_or(|(_, best)| score > best)
    {
        ctx.minimized_best = Some((hwnd, score));
        return BOOL(1);
    }

    // Priority 2: Classic non-Qt/non-Electron hidden IM main windows (for Tier 2A fallback).
    if is_classic_im
        && !is_qt_or_electron
        && has_valid_normal_placement(hwnd)
        && ctx
            .classic_hidden_im_best
            .is_none_or(|(_, best)| score > best)
    {
        ctx.classic_hidden_im_best = Some((hwnd, score));
    }

    // Priority 2b: Safe restore ONLY for non-Qt / non-Electron native Win32 windows with valid normal bounds.
    if ctx.allow_hidden_restore
        && !is_qt_or_electron
        && score > 0
        && has_valid_normal_placement(hwnd)
        && ctx.safe_restore_best.is_none_or(|(_, best)| score > best)
    {
        ctx.safe_restore_best = Some((hwnd, score));
    }

    BOOL(1)
}

fn find_window_candidates_for_pids(pids: &HashSet<u32>, own_pid: u32) -> (Option<HWND>, Option<HWND>) {
    let mut ctx = WindowCandidateCtx {
        pids: pids.clone(),
        own_pid,
        allow_hidden_restore: false,
        visible_best: None,
        minimized_best: None,
        safe_restore_best: None,
        classic_hidden_im_best: None,
    };
    unsafe {
        let _ = EnumWindows(
            Some(enum_app_candidate_proc),
            LPARAM((&mut ctx as *mut WindowCandidateCtx) as isize),
        );
    }
    (
        ctx.visible_best.map(|(h, _)| h),
        ctx.classic_hidden_im_best.map(|(h, _)| h),
    )
}

fn find_visible_onscreen_window_for_pids(pids: &HashSet<u32>, own_pid: u32) -> Option<HWND> {
    find_window_candidates_for_pids(pids, own_pid).0
}

fn poll_visible_window(pids: &HashSet<u32>, own_pid: u32, max_ms: u64) -> Option<HWND> {
    let step = 40u64;
    let mut elapsed = 0u64;
    while elapsed < max_ms {
        std::thread::sleep(Duration::from_millis(step));
        elapsed += step;
        if let Some(hwnd) = find_visible_onscreen_window_for_pids(pids, own_pid) {
            return Some(hwnd);
        }
    }
    None
}

fn tray_keywords_for_exe(exe_name_lower: &str) -> Vec<String> {
    match exe_name_lower {
        "weixin.exe" | "wechat.exe" => vec!["微信".into(), "wechat".into(), "weixin".into()],
        "qq.exe" | "qqsclauncher.exe" => vec!["qq".into()],
        "tim.exe" => vec!["tim".into()],
        "wxwork.exe" => vec!["企业微信".into(), "wxwork".into()],
        "dingtalk.exe" => vec!["钉钉".into(), "dingtalk".into()],
        "feishu.exe" | "lark.exe" => vec!["飞书".into(), "feishu".into(), "lark".into()],
        "steam.exe" => vec!["steam".into()],
        "discord.exe" => vec!["discord".into()],
        "telegram.exe" => vec!["telegram".into()],
        "cloudmusic.exe" => vec!["网易云".into(), "cloudmusic".into()],
        "qqmusic.exe" => vec!["qq音乐".into(), "qqmusic".into()],
        "spotify.exe" => vec!["spotify".into()],
        "onedrive.exe" => vec!["onedrive".into()],
        "everything.exe" => vec!["everything".into()],
        "snipaste.exe" => vec!["snipaste".into()],
        "powertoys.exe" => vec!["powertoys".into()],
        "obs64.exe" => vec!["obs".into()],
        other => {
            let stem = other.strip_suffix(".exe").unwrap_or(other);
            vec![stem.to_string()]
        }
    }
}

fn button_name_matches(name_lower: &str, exe_name_lower: &str, keywords: &[String]) -> bool {
    if name_lower.is_empty() {
        return false;
    }
    if matches!(exe_name_lower, "qq.exe" | "qqsclauncher.exe")
        && (name_lower.contains("qq音乐")
            || name_lower.contains("qqmusic")
            || name_lower.contains("qq浏览器")
            || name_lower.contains("qq邮箱")
            || name_lower.contains("qqmail"))
    {
        return false;
    }
    keywords.iter().any(|kw| !kw.is_empty() && name_lower.contains(kw))
}

unsafe extern "system" fn collect_tray_bridge_children_proc(hwnd: HWND, lparam: LPARAM) -> BOOL {
    let out = unsafe { &mut *(lparam.0 as *mut Vec<HWND>) };
    let cls = window_class_name(hwnd);
    if matches!(
        cls.as_str(),
        "Windows.UI.Composition.DesktopWindowContentBridge" | "ToolbarWindow32" | "TrayNotifyWnd"
    ) && !out.contains(&hwnd)
    {
        out.push(hwnd);
    }
    BOOL(1)
}

/// Collects Win11 XAML Island content bridges (`DesktopWindowContentBridge`) and classic Win10
/// notification-area child HWNDs inside `outer`, followed by `outer` itself (deduplicated).
fn collect_uia_tray_roots(outer: HWND) -> Vec<HWND> {
    let mut roots: Vec<HWND> = Vec::new();
    if outer.is_invalid() {
        return roots;
    }
    unsafe {
        let _ = EnumChildWindows(
            Some(outer),
            Some(collect_tray_bridge_children_proc),
            LPARAM((&mut roots as *mut Vec<HWND>) as isize),
        );
    }
    if !roots.contains(&outer) {
        roots.push(outer);
    }
    roots
}

fn invoke_uia_element(elem: &IUIAutomationElement) -> bool {
    if let Ok(invoke) =
        unsafe { elem.GetCurrentPatternAs::<IUIAutomationInvokePattern>(UIA_InvokePatternId) }
        && unsafe { invoke.Invoke() }.is_ok()
    {
        return true;
    }
    if let Ok(legacy) = unsafe {
        elem.GetCurrentPatternAs::<IUIAutomationLegacyIAccessiblePattern>(
            UIA_LegacyIAccessiblePatternId,
        )
    } && unsafe { legacy.DoDefaultAction() }.is_ok()
    {
        return true;
    }
    false
}

fn find_matching_tray_element(
    uia: &IUIAutomation,
    roots: &[HWND],
    exe_name_lower: &str,
    keywords: &[String],
    exclude_taskbar_app_buttons: bool,
) -> Option<IUIAutomationElement> {
    let Ok(cond) = (unsafe { uia.CreateTrueCondition() }) else {
        return None;
    };
    for &root_hwnd in roots {
        if root_hwnd.is_invalid() {
            continue;
        }
        let Ok(root) = (unsafe { uia.ElementFromHandle(root_hwnd) }) else {
            continue;
        };
        let Ok(arr) = (unsafe { root.FindAll(TreeScope_Descendants, &cond) }) else {
            continue;
        };
        let len = unsafe { arr.Length() }.unwrap_or(0);
        for i in 0..len {
            let Ok(elem) = (unsafe { arr.GetElement(i) }) else {
                continue;
            };
            if exclude_taskbar_app_buttons {
                let auto_id = unsafe { elem.CurrentAutomationId() }
                    .map(|b| String::from_utf16_lossy(&b))
                    .unwrap_or_default();
                if auto_id.starts_with("Appid:")
                    || matches!(
                        auto_id.as_str(),
                        "StartButton" | "WidgetsButton" | "SearchButton" | "TaskViewButton"
                    )
                {
                    continue;
                }
                let cls_name = unsafe { elem.CurrentClassName() }
                    .map(|b| String::from_utf16_lossy(&b))
                    .unwrap_or_default();
                if cls_name.contains("TaskListButton") || cls_name.contains("TaskbarFrame") {
                    continue;
                }
            }

            let name = unsafe { elem.CurrentName() }
                .map(|b| String::from_utf16_lossy(&b).to_lowercase())
                .unwrap_or_default();
            let help_text = unsafe { elem.CurrentHelpText() }
                .map(|b| String::from_utf16_lossy(&b).to_lowercase())
                .unwrap_or_default();
            if button_name_matches(&name, exe_name_lower, keywords)
                || button_name_matches(&help_text, exe_name_lower, keywords)
            {
                return Some(elem);
            }
        }
    }
    None
}

#[derive(Default)]
struct SilentOverflowCloakGuard {
    hwnd: Option<HWND>,
    orig_exstyle: Option<isize>,
}

impl SilentOverflowCloakGuard {
    fn cloak_if_needed(&mut self, hwnd: HWND) {
        if self.hwnd.is_some() || hwnd.is_invalid() {
            return;
        }
        let orig = unsafe { GetWindowLongPtrW(hwnd, GWL_EXSTYLE) } as isize;
        let cloaked = orig | (WS_EX_LAYERED.0 as isize) | (WS_EX_TRANSPARENT.0 as isize);
        unsafe {
            if cloaked != orig {
                SetWindowLongPtrW(hwnd, GWL_EXSTYLE, cloaked);
            }
            // alpha=1 stays invisible while letting Win11 hydrate the XAML Island tree.
            let _ = SetLayeredWindowAttributes(hwnd, COLORREF(0), 1, LWA_ALPHA);
        }
        self.hwnd = Some(hwnd);
        self.orig_exstyle = Some(orig);
    }
}

impl Drop for SilentOverflowCloakGuard {
    fn drop(&mut self) {
        if let Some(hwnd) = self.hwnd.take() {
            if unsafe { IsWindowVisible(hwnd) }.as_bool() {
                unsafe {
                    let _ = ShowWindowAsync(hwnd, SW_HIDE);
                }
                std::thread::sleep(Duration::from_millis(25));
            }
            unsafe {
                let _ = SetLayeredWindowAttributes(hwnd, COLORREF(0), 255, LWA_ALPHA);
                if let Some(orig) = self.orig_exstyle.take() {
                    SetWindowLongPtrW(hwnd, GWL_EXSTYLE, orig);
                }
            }
        }
    }
}

/// Strictly matches ONLY the genuine Windows 11 notification overflow chevron button across
/// `DesktopWindowContentBridge` / `TrayNotifyWnd` roots.
fn try_invoke_overflow_chevron_uia(uia: &IUIAutomation, tray_hwnd: HWND) -> bool {
    let Ok(cond) = (unsafe { uia.CreateTrueCondition() }) else {
        return false;
    };
    for root_hwnd in collect_uia_tray_roots(tray_hwnd) {
        let Ok(root) = (unsafe { uia.ElementFromHandle(root_hwnd) }) else {
            continue;
        };
        let Ok(arr) = (unsafe { root.FindAll(TreeScope_Descendants, &cond) }) else {
            continue;
        };
        let len = unsafe { arr.Length() }.unwrap_or(0);
        for i in 0..len {
            let Ok(elem) = (unsafe { arr.GetElement(i) }) else {
                continue;
            };
            let auto_id = unsafe { elem.CurrentAutomationId() }
                .map(|b| String::from_utf16_lossy(&b))
                .unwrap_or_default();
            let name = unsafe { elem.CurrentName() }
                .map(|b| String::from_utf16_lossy(&b).to_lowercase())
                .unwrap_or_default();
            let is_chevron = auto_id.contains("Chevron")
                || auto_id.contains("Overflow")
                || name.contains("显示隐藏")
                || name.contains("隐藏的图标")
                || name.contains("show hidden")
                || name.contains("hidden icons");
            if is_chevron && invoke_uia_element(&elem) {
                return true;
            }
        }
    }
    false
}

fn find_overflow_window() -> Option<HWND> {
    for cls in [
        w!("TopLevelWindowForOverflowXamlIsland"),
        w!("NotifyIconOverflowWindow"),
    ] {
        if let Ok(h) = unsafe { FindWindowW(cls, None) }
            && !h.is_invalid()
        {
            return Some(h);
        }
    }
    None
}

fn invoke_and_verify_tray_element(
    elem: &IUIAutomationElement,
    pids: &HashSet<u32>,
    own_pid: u32,
) -> Option<HWND> {
    if !invoke_uia_element(elem) {
        return None;
    }
    if let Some(hwnd) = poll_visible_window(pids, own_pid, 200) {
        return Some(hwnd);
    }
    // Second invoke for tray apps expecting double-click semantics.
    let _ = invoke_uia_element(elem);
    poll_visible_window(pids, own_pid, 160)
}

/// Restores a tray-hidden app (WeChat / QQ / Steam / etc.) via Windows 11's XAML Island
/// `DesktopWindowContentBridge` UIA tree while keeping `Shell_TrayWnd` and any overflow flyout
/// visually invisible (`alpha=1`). Falls back through classic IM restore and safe IM global hotkeys.
pub fn spawn_uia_tray_invoke(
    exe_name_lower: String,
    own_pid: u32,
    host_hwnd_raw: isize,
    fallback_launch_path: Option<String>,
) {
    if TRAY_WORKER_BUSY.swap(true, Ordering::SeqCst) {
        return;
    }
    std::thread::spawn(move || {
        let _busy = BusyGuard;
        let hr = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) };
        let _com = ComGuard(hr.is_ok());
        let revealed = crate::taskbar::reveal_tray_invisibly_for_uia();
        let _tray_guard = SilentTrayRevealGuard(revealed);

        std::thread::sleep(Duration::from_millis(65));
        let pids = collect_pids_by_exe(&exe_name_lower);
        let keywords = tray_keywords_for_exe(&exe_name_lower);
        let tray_hwnd = unsafe { FindWindowW(w!("Shell_TrayWnd"), None) }.unwrap_or_default();

        let uia_opt: Option<IUIAutomation> =
            unsafe { CoCreateInstance(&CUIAutomation, None, CLSCTX_INPROC_SERVER) }.ok();

        if let Some(ref uia) = uia_opt {
            // Tier 1A: Visible system tray inside Shell_TrayWnd's DesktopWindowContentBridge.
            for attempt in 0..2 {
                if attempt > 0 {
                    std::thread::sleep(Duration::from_millis(80));
                }
                let tray_roots = collect_uia_tray_roots(tray_hwnd);
                if let Some(elem) =
                    find_matching_tray_element(uia, &tray_roots, &exe_name_lower, &keywords, true)
                {
                    if let Some(hwnd) = invoke_and_verify_tray_element(&elem, &pids, own_pid) {
                        force_activate_window(hwnd);
                    }
                    return;
                }
            }

            // Tier 1B: Existing overflow XAML Island hydrated silently (Seelen-UI trick).
            if let Some(overflow) = find_overflow_window() {
                let mut overflow_guard = SilentOverflowCloakGuard::default();
                overflow_guard.cloak_if_needed(overflow);
                unsafe {
                    let _ = ShowWindowAsync(overflow, SW_SHOW);
                }
                for delay_ms in [70u64, 90u64] {
                    std::thread::sleep(Duration::from_millis(delay_ms));
                    let ov_roots = collect_uia_tray_roots(overflow);
                    if let Some(elem) = find_matching_tray_element(
                        uia,
                        &ov_roots,
                        &exe_name_lower,
                        &keywords,
                        false,
                    ) {
                        let shown = invoke_and_verify_tray_element(&elem, &pids, own_pid);
                        drop(overflow_guard);
                        if let Some(hwnd) = shown {
                            force_activate_window(hwnd);
                        }
                        return;
                    }
                }
            } else {
                // Tier 1C: Overflow window does not exist yet — invoke the strict chevron under cloak.
                let mut overflow_guard = SilentOverflowCloakGuard::default();
                if try_invoke_overflow_chevron_uia(uia, tray_hwnd) {
                    for delay_ms in [90u64, 140u64] {
                        std::thread::sleep(Duration::from_millis(delay_ms));
                        if let Some(overflow) = find_overflow_window() {
                            overflow_guard.cloak_if_needed(overflow);
                            let ov_roots = collect_uia_tray_roots(overflow);
                            if let Some(elem) = find_matching_tray_element(
                                uia,
                                &ov_roots,
                                &exe_name_lower,
                                &keywords,
                                false,
                            ) {
                                let shown = invoke_and_verify_tray_element(&elem, &pids, own_pid);
                                drop(overflow_guard);
                                if let Some(hwnd) = shown {
                                    force_activate_window(hwnd);
                                }
                                return;
                            }
                        }
                    }
                }
            }
        }

        // Check if any visible window appeared before running fallbacks.
        if let Some(hwnd) = find_visible_onscreen_window_for_pids(&pids, own_pid) {
            force_activate_window(hwnd);
            return;
        }

        // Tier 2A: Classic non-Qt / non-hollow hidden IM window (WeChatMainWndForPC / TXGuiFoundation).
        let (_, classic_im) = find_window_candidates_for_pids(&pids, own_pid);
        if let Some(hwnd) = classic_im {
            unsafe {
                let _ = ShowWindowAsync(hwnd, SW_SHOW);
                let _ = PostMessageW(
                    Some(hwnd),
                    WM_SYSCOMMAND,
                    WPARAM(SC_RESTORE as usize),
                    LPARAM(0),
                );
            }
            force_activate_window(hwnd);
            if poll_visible_window(&pids, own_pid, 160).is_some() {
                return;
            }
        }

        // Tier 2B: Safe global hotkey fallback for WeChat (`Ctrl+Alt+W`) / QQ (`Ctrl+Alt+Z`).
        let hotkey_vk = match exe_name_lower.as_str() {
            "wechat.exe" | "weixin.exe" => Some(VK_W),
            "qq.exe" | "qqsclauncher.exe" => Some(VK_Z),
            _ => None,
        };
        if let Some(vk) = hotkey_vk {
            if host_hwnd_raw != 0 {
                unsafe {
                    let _ = SetForegroundWindow(HWND(host_hwnd_raw as *mut _));
                }
                std::thread::sleep(Duration::from_millis(30));
            }
            input_sim::send_ctrl_alt_key(vk);
            if let Some(hwnd) = poll_visible_window(&pids, own_pid, 220) {
                force_activate_window(hwnd);
            }
            return;
        }

        // Tier 2C: Non-IM apps only may fall back to launching the executable.
        if !is_multi_instance_risk_im(&exe_name_lower)
            && let Some(path) = fallback_launch_path
        {
            launch_app(&path, None);
        }
    });
}

/// Opens Windows 11's floating system tray overflow flyout silently without flashing the taskbar.
/// Used ONLY when the user explicitly clicks the Control Center "系统托盘" button.
pub fn spawn_open_system_tray_overflow() {
    if TRAY_WORKER_BUSY.swap(true, Ordering::SeqCst) {
        return;
    }
    std::thread::spawn(move || {
        let _busy = BusyGuard;
        let hr = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) };
        let _com = ComGuard(hr.is_ok());
        let revealed = crate::taskbar::reveal_tray_invisibly_for_uia();
        let _tray_guard = SilentTrayRevealGuard(revealed);

        std::thread::sleep(Duration::from_millis(55));
        let tray_hwnd = unsafe { FindWindowW(w!("Shell_TrayWnd"), None) }.unwrap_or_default();
        let opened_via_uia = unsafe {
            CoCreateInstance::<_, IUIAutomation>(&CUIAutomation, None, CLSCTX_INPROC_SERVER)
        }
        .ok()
        .is_some_and(|uia| try_invoke_overflow_chevron_uia(&uia, tray_hwnd));
        if !opened_via_uia {
            input_sim::open_system_tray_overflow();
            std::thread::sleep(Duration::from_millis(60));
            input_sim::send_space_key();
        }
        std::thread::sleep(Duration::from_millis(180));
        // Keep cloaking paused until the overflow flyout closes (max ~12s) so clicking inside works.
        for _ in 0..100 {
            let still_open =
                find_overflow_window().is_some_and(|h| unsafe { IsWindowVisible(h) }.as_bool());
            if !still_open {
                break;
            }
            std::thread::sleep(Duration::from_millis(120));
        }
    });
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
            | "TopLevelWindowForOverflowXamlIsland"
            | "NotifyIconOverflowWindow"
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

    let iconic = unsafe { IsIconic(hwnd) }.as_bool();
    // Reject QQ NT / Electron hollow shells parked far off-screen when hidden to tray.
    if !iconic
        && (rect.right <= -10000
            || rect.bottom <= -10000
            || rect.left >= 30000
            || rect.top >= 30000)
    {
        return false;
    }

    // Reject tray-hidden Qt IM windows (e.g. WeChat 4.x `Qt51514QWindowIcon` minimized off-screen).
    if iconic {
        let cls = window_class_name(hwnd);
        if cls.starts_with("Qt")
            && cls.ends_with("QWindowIcon")
            && let Some(exe_path) = query_process_exe_path(window_pid(hwnd))
        {
            let key = AppKey::from_exe_path(&exe_path);
            if matches!(
                key.as_str(),
                "weixin.exe" | "wechat.exe" | "wxwork.exe" | "dingtalk.exe" | "telegram.exe"
            ) {
                return false;
            }
        }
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
                let _ = ShowWindowAsync(hwnd, SW_MINIMIZE);
            } else {
                force_activate_window(hwnd);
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

    force_activate_window(HWND(target_raw as *mut _));
}

pub fn launch_app(target: &str, args: Option<&str>) {
    let target_h = HSTRING::from(target);
    let args_h = args.map(HSTRING::from);
    let args_ptr = args_h
        .as_ref()
        .map_or(PCWSTR::null(), |s| PCWSTR(s.as_ptr()));
    let dir_h = Path::new(target)
        .parent()
        .filter(|p| !p.as_os_str().is_empty() && p.is_dir())
        .map(|p| HSTRING::from(p.to_string_lossy().as_ref()));
    let dir_ptr = dir_h
        .as_ref()
        .map_or(PCWSTR::null(), |s| PCWSTR(s.as_ptr()));
    unsafe {
        let _ = ShellExecuteW(
            None,
            w!("open"),
            PCWSTR(target_h.as_ptr()),
            args_ptr,
            dir_ptr,
            SW_SHOW,
        );
    }
}
