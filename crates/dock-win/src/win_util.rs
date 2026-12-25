use std::path::PathBuf;

use dock_core::PinnedApp;
use windows::Win32::Foundation::POINT;
use windows::Win32::Graphics::Gdi::{
    GetMonitorInfoW, MONITOR_DEFAULTTOPRIMARY, MONITORINFO, MonitorFromPoint,
};
use windows::Win32::System::Registry::{
    HKEY_CURRENT_USER, RRF_RT_REG_DWORD, RegGetValueW,
};
use windows::Win32::UI::HiDpi::{GetDpiForMonitor, MDT_EFFECTIVE_DPI};
use windows::core::w;

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct MonitorMetrics {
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
}

pub fn from_wide_slice(slice: &[u16]) -> String {
    let end = slice.iter().position(|&c| c == 0).unwrap_or(slice.len());
    String::from_utf16_lossy(&slice[..end])
}

pub fn primary_monitor_info() -> MonitorMetrics {
    let hmon = unsafe { MonitorFromPoint(POINT { x: 0, y: 0 }, MONITOR_DEFAULTTOPRIMARY) };
    let mut info = MONITORINFO {
        cbSize: size_of::<MONITORINFO>() as u32,
        ..Default::default()
    };
    let ok = unsafe { GetMonitorInfoW(hmon, &mut info) }.as_bool();
    let (left, top, width, height) = if ok {
        (
            info.rcMonitor.left,
            info.rcMonitor.top,
            (info.rcMonitor.right - info.rcMonitor.left).max(640),
            (info.rcMonitor.bottom - info.rcMonitor.top).max(480),
        )
    } else {
        (0, 0, 1920, 1080)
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
        left,
        top,
        width,
        height,
        dpi,
        scale: dpi as f32 / 96.0,
    }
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
        (
            "Notepad",
            r"C:\Windows\System32\notepad.exe",
        ),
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
