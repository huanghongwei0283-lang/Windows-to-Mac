use std::path::{Path, PathBuf};

use dock_core::PinnedApp;
use windows::Win32::Foundation::{HWND, LPARAM, POINT, RECT};
use windows::Win32::Graphics::Gdi::{
    EnumDisplayMonitors, GetMonitorInfoW, HDC, HMONITOR, MONITOR_DEFAULTTONEAREST,
    MONITOR_DEFAULTTOPRIMARY, MONITORINFO, MonitorFromPoint, MonitorFromWindow,
};
use windows::Win32::System::Com::{
    CLSCTX_INPROC_SERVER, CoCreateInstance, IPersistFile, STGM_READ,
};
use windows::Win32::System::Registry::{
    HKEY_CURRENT_USER, RRF_RT_REG_BINARY, RRF_RT_REG_DWORD, RegGetValueW,
};
use windows::Win32::UI::HiDpi::{GetDpiForMonitor, MDT_EFFECTIVE_DPI};
use windows::Win32::UI::Shell::{IShellLinkW, ShellLink};
use windows::Win32::UI::WindowsAndMessaging::{
    GWL_EXSTYLE, GetWindowLongPtrW, MONITORINFOF_PRIMARY, SWP_FRAMECHANGED, SWP_NOACTIVATE,
    SWP_NOMOVE, SWP_NOSIZE, SWP_NOZORDER, SetWindowLongPtrW, SetWindowPos, WS_EX_LAYERED,
    WS_EX_TRANSPARENT,
};
use windows::core::{BOOL, HSTRING, Interface, PCWSTR, w};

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

fn read_personalize_dword(value_name: PCWSTR) -> Option<u32> {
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

fn read_taskband_favorites() -> Vec<u8> {
    let subkey = w!("Software\\Microsoft\\Windows\\CurrentVersion\\Explorer\\Taskband");
    let value = w!("Favorites");
    let mut size: u32 = 0;
    let probe = unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            subkey,
            value,
            RRF_RT_REG_BINARY,
            None,
            None,
            Some(&mut size),
        )
    };
    if probe.is_err() || size == 0 || size > 4 * 1024 * 1024 {
        return Vec::new();
    }
    let mut buf = vec![0u8; size as usize];
    let ok = unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            subkey,
            value,
            RRF_RT_REG_BINARY,
            None,
            Some(buf.as_mut_ptr().cast()),
            Some(&mut size),
        )
    };
    if ok.is_ok() {
        buf.truncate(size as usize);
        buf
    } else {
        Vec::new()
    }
}

/// Finds the earliest byte offset of `needle` encoded as UTF-16LE (ASCII case-insensitive).
fn find_utf16le_offset(haystack: &[u8], needle: &str) -> Option<usize> {
    let needle_u16: Vec<u16> = needle
        .encode_utf16()
        .map(|u| {
            if u < 128 {
                (u as u8).to_ascii_lowercase() as u16
            } else {
                u
            }
        })
        .collect();
    let n_len = needle_u16.len();
    if n_len == 0 || haystack.len() < n_len * 2 {
        return None;
    }
    for offset in 0..=(haystack.len() - n_len * 2) {
        let mut matched = true;
        for (i, &want) in needle_u16.iter().enumerate() {
            let b0 = haystack[offset + i * 2];
            let b1 = haystack[offset + i * 2 + 1];
            let mut got = u16::from_le_bytes([b0, b1]);
            if got < 128 {
                got = (got as u8).to_ascii_lowercase() as u16;
            }
            if got != want {
                matched = false;
                break;
            }
        }
        if matched {
            return Some(offset);
        }
    }
    None
}

/// Resolves a `.lnk` shortcut via COM `IShellLinkW` into `(target_path, optional_args)`.
pub fn resolve_lnk_target(lnk_path: &Path) -> Option<(String, Option<String>)> {
    let link: IShellLinkW =
        unsafe { CoCreateInstance(&ShellLink, None, CLSCTX_INPROC_SERVER).ok()? };
    let persist: IPersistFile = link.cast().ok()?;
    let lnk_h = HSTRING::from(lnk_path.to_string_lossy().as_ref());
    unsafe {
        persist.Load(PCWSTR(lnk_h.as_ptr()), STGM_READ).ok()?;
    }

    let mut path_buf = [0u16; 1024];
    let got_path = unsafe { link.GetPath(&mut path_buf, std::ptr::null_mut(), 0) }.is_ok();
    let target = if got_path {
        from_wide_slice(&path_buf).trim().to_string()
    } else {
        String::new()
    };
    if target.is_empty() {
        return None;
    }

    let mut args_buf = [0u16; 1024];
    let args = if unsafe { link.GetArguments(&mut args_buf) }.is_ok() {
        let s = from_wide_slice(&args_buf).trim().to_string();
        (!s.is_empty()).then_some(s)
    } else {
        None
    };

    Some((target, args))
}

/// Reads apps pinned to the user's Windows 11 taskbar in exact left-to-right order.
pub fn read_windows_taskbar_pinned_apps() -> Vec<PinnedApp> {
    let Ok(appdata) = std::env::var("APPDATA") else {
        return Vec::new();
    };
    let taskbar_dir = PathBuf::from(appdata)
        .join("Microsoft")
        .join("Internet Explorer")
        .join("Quick Launch")
        .join("User Pinned")
        .join("TaskBar");
    let Ok(entries) = std::fs::read_dir(&taskbar_dir) else {
        return Vec::new();
    };

    let favorites = read_taskband_favorites();
    let mut lnks: Vec<(usize, String, PathBuf)> = Vec::new();
    for entry in entries.flatten() {
        let path = entry.path();
        if !path.is_file() {
            continue;
        }
        let is_lnk = path
            .extension()
            .and_then(|e| e.to_str())
            .is_some_and(|e| e.eq_ignore_ascii_case("lnk"));
        if !is_lnk {
            continue;
        }
        let file_name = entry.file_name().to_string_lossy().to_string();
        let order = find_utf16le_offset(&favorites, &file_name).unwrap_or(usize::MAX);
        lnks.push((order, file_name.to_ascii_lowercase(), path));
    }

    lnks.sort_by(|a, b| a.0.cmp(&b.0).then_with(|| a.1.cmp(&b.1)));

    let mut result = Vec::with_capacity(lnks.len());
    for (_, _, lnk_path) in lnks {
        let name = lnk_path
            .file_stem()
            .and_then(|s| s.to_str())
            .unwrap_or("App")
            .to_string();
        let lnk_str = lnk_path.to_string_lossy().to_string();

        if let Some((target_path, args)) = resolve_lnk_target(&lnk_path)
            && Path::new(&target_path).exists()
        {
            let is_updater = target_path.to_ascii_lowercase().ends_with("update.exe");
            let icon = if is_updater && args.is_some() {
                Some(lnk_str)
            } else {
                None
            };
            result.push(PinnedApp {
                name,
                target: target_path,
                args,
                icon,
            });
        } else {
            // UWP / MSIX pinned shortcut: launch and load icon directly via `.lnk`.
            result.push(PinnedApp {
                name,
                target: lnk_str,
                args: None,
                icon: None,
            });
        }
    }
    result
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
