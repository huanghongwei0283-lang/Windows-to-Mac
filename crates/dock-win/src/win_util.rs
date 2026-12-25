use std::path::PathBuf;

use dock_core::PinnedApp;
use windows::Win32::Foundation::{HWND, LPARAM, POINT, RECT};
use windows::Win32::Graphics::Gdi::{
    EnumDisplayMonitors, GetMonitorInfoW, HDC, HMONITOR, MONITOR_DEFAULTTONEAREST,
    MONITOR_DEFAULTTOPRIMARY, MONITORINFO, MonitorFromPoint, MonitorFromWindow,
};
use windows::Win32::System::Registry::{
    HKEY_CURRENT_USER, RRF_RT_REG_DWORD, RegGetValueW,
};
use windows::Win32::UI::HiDpi::{GetDpiForMonitor, MDT_EFFECTIVE_DPI};
use windows::Win32::UI::WindowsAndMessaging::{
    GWL_EXSTYLE, GetWindowLongPtrW, MONITORINFOF_PRIMARY, SWP_FRAMECHANGED, SWP_NOACTIVATE,
    SWP_NOMOVE, SWP_NOSIZE, SWP_NOZORDER, SetWindowLongPtrW, SetWindowPos, WS_EX_LAYERED,
    WS_EX_TRANSPARENT,
};
use windows::core::{BOOL, w};

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct MonitorMetrics {
    pub hmonitor: isize,
    pub is_primary: bool,
    pub left: i32,
    pub top: i32,
    pub width: i32,
    pub height: i32,
    pub dpi: u32,
    pub scale: f32,
}

impl MonitorMetrics {
    pub fn logical_size(&self) -> (f32, f32) {
        let s = self.scale.max(0.5);
        (self.width as f32 / s, self.height as f32 / s)
    }

    pub fn contains_point(&self, pt: (i32, i32)) -> bool {
        pt.0 >= self.left
            && pt.0 < self.left + self.width
            && pt.1 >= self.top
            && pt.1 < self.top + self.height
    }
}

pub fn from_wide_slice(slice: &[u16]) -> String {
    let end = slice.iter().position(|&c| c == 0).unwrap_or(slice.len());
    String::from_utf16_lossy(&slice[..end])
}

/// Toggles click-through cleanly on a `WS_EX_NOREDIRECTIONBITMAP` window.
/// On Windows 10/11, `WS_EX_TRANSPARENT` alone does NOT pass clicks through a
/// redirection-less DirectComposition window — it must be paired with `WS_EX_LAYERED`
/// (WITHOUT calling `SetLayeredWindowAttributes`, which would break per-pixel alpha).
pub fn set_window_click_through(hwnd: HWND, transparent: bool) {
    let cur = unsafe { GetWindowLongPtrW(hwnd, GWL_EXSTYLE) } as isize;
    let layered = WS_EX_LAYERED.0 as isize;
    let trans = WS_EX_TRANSPARENT.0 as isize;
    let next = if transparent {
        cur | layered | trans
    } else {
        (cur | layered) & !trans
    };
    if next != cur {
        unsafe {
            SetWindowLongPtrW(hwnd, GWL_EXSTYLE, next);
            let _ = SetWindowPos(
                hwnd,
                None,
                0,
                0,
                0,
                0,
                SWP_NOMOVE | SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE | SWP_FRAMECHANGED,
            );
        }
    }
}

pub fn metrics_from_hmonitor(hmon: HMONITOR) -> MonitorMetrics {
    let mut info = MONITORINFO {
        cbSize: size_of::<MONITORINFO>() as u32,
        ..Default::default()
    };
    let ok = unsafe { GetMonitorInfoW(hmon, &mut info) }.as_bool();
    let (left, top, width, height, is_primary) = if ok {
        (
            info.rcMonitor.left,
            info.rcMonitor.top,
            (info.rcMonitor.right - info.rcMonitor.left).max(640),
            (info.rcMonitor.bottom - info.rcMonitor.top).max(480),
            (info.dwFlags & MONITORINFOF_PRIMARY) != 0,
        )
    } else {
        (0, 0, 1920, 1080, true)
    };

    let mut dpi_x: u32 = 96;
    let mut dpi_y: u32 = 96;
    let dpi_res = unsafe { GetDpiForMonitor(hmon, MDT_EFFECTIVE_DPI, &mut dpi_x, &mut dpi_y) };
    let dpi = if dpi_res.is_ok() && dpi_x > 0 {
        dpi_x
    } else {
        96
    };
    MonitorMetrics {
        hmonitor: hmon.0 as isize,
        is_primary,
        left,
        top,
        width,
        height,
        dpi,
        scale: dpi as f32 / 96.0,
    }
}

pub fn enumerate_all_monitors() -> Vec<MonitorMetrics> {
    let mut monitors: Vec<MonitorMetrics> = Vec::new();
    unsafe {
        let _ = EnumDisplayMonitors(
            None,
            None,
            Some(enum_monitors_proc),
            LPARAM((&mut monitors as *mut Vec<MonitorMetrics>) as isize),
        );
    }
    if monitors.is_empty() {
        monitors.push(primary_monitor_info());
    } else {
        monitors.sort_by_key(|m| !m.is_primary);
    }
    monitors
}

unsafe extern "system" fn enum_monitors_proc(
    hmon: HMONITOR,
    _hdc: HDC,
    _rect: *mut RECT,
    lparam: LPARAM,
) -> BOOL {
    let list = unsafe { &mut *(lparam.0 as *mut Vec<MonitorMetrics>) };
    list.push(metrics_from_hmonitor(hmon));
    BOOL(1)
}

pub fn primary_monitor_info() -> MonitorMetrics {
    let hmon = unsafe { MonitorFromPoint(POINT { x: 0, y: 0 }, MONITOR_DEFAULTTOPRIMARY) };
    metrics_from_hmonitor(hmon)
}

pub fn monitor_containing_point(monitors: &[MonitorMetrics], pt: (i32, i32)) -> usize {
    monitors
        .iter()
        .position(|m| m.contains_point(pt))
        .unwrap_or(0)
}

pub fn monitor_index_for_hwnd(monitors: &[MonitorMetrics], hwnd: HWND) -> Option<usize> {
    if hwnd.is_invalid() {
        return None;
    }
    let hmon = unsafe { MonitorFromWindow(hwnd, MONITOR_DEFAULTTONEAREST) };
    let raw = hmon.0 as isize;
    monitors.iter().position(|m| m.hmonitor == raw)
}

pub fn is_system_light_theme() -> bool {
    if let Some(v) = read_personalize_dword(w!("AppsUseLightTheme")) {
        return v != 0;
    }
    if let Some(v) = read_personalize_dword(w!("SystemUsesLightTheme")) {
        return v != 0;
    }
    true
}

fn read_personalize_dword(value_name: windows::core::PCWSTR) -> Option<u32> {
    let mut data: u32 = 0;
    let mut size: u32 = size_of::<u32>() as u32;
    let status = unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            w!("Software\\Microsoft\\Windows\\CurrentVersion\\Themes\\Personalize"),
            value_name,
            RRF_RT_REG_DWORD,
            None,
            Some((&mut data as *mut u32).cast()),
            Some(&mut size),
        )
    };
    if status.is_ok() { Some(data) } else { None }
}

pub fn default_config_path() -> PathBuf {
    if let Ok(appdata) = std::env::var("APPDATA")
        && !appdata.trim().is_empty()
    {
        return PathBuf::from(appdata).join("SilkDock").join("config.toml");
    }
    if let Ok(exe) = std::env::current_exe()
        && let Some(dir) = exe.parent()
    {
        return dir.join("config.toml");
    }
    PathBuf::from("config.toml")
}

pub fn detect_default_pinned_apps() -> Vec<PinnedApp> {
    let candidates: &[(&str, &str)] = &[
        ("Explorer", r"C:\Windows\explorer.exe"),
        (
            "Microsoft Edge",
            r"C:\Program Files (x86)\Microsoft\Edge\Application\msedge.exe",
        ),
        (
            "Google Chrome",
            r"C:\Program Files\Google\Chrome\Application\chrome.exe",
        ),
        ("Notepad", r"C:\Windows\System32\notepad.exe"),
        (
            "PowerShell",
            r"C:\Windows\System32\WindowsPowerShell\v1.0\powershell.exe",
        ),
    ];

    let mut pinned = Vec::new();
    for &(name, path) in candidates {
        if PathBuf::from(path).exists() {
            pinned.push(PinnedApp {
                name: name.to_string(),
                target: path.to_string(),
                args: None,
                icon: None,
            });
        }
    }

    if let Ok(local) = std::env::var("LOCALAPPDATA") {
        let wt_path = PathBuf::from(&local)
            .join("Microsoft")
            .join("WindowsApps")
            .join("wt.exe");
        if wt_path.exists() {
            pinned.push(PinnedApp {
                name: "Terminal".to_string(),
                target: wt_path.to_string_lossy().to_string(),
                args: None,
                icon: None,
            });
        }
        let code_path = PathBuf::from(&local)
            .join("Programs")
            .join("Microsoft VS Code")
            .join("Code.exe");
        if code_path.exists() {
            pinned.push(PinnedApp {
                name: "VS Code".to_string(),
                target: code_path.to_string_lossy().to_string(),
                args: None,
                icon: None,
            });
        }
    }

    if pinned.is_empty() {
        pinned.push(PinnedApp {
            name: "Explorer".to_string(),
            target: r"C:\Windows\explorer.exe".to_string(),
            args: None,
            icon: None,
        });
    }

    pinned
}
