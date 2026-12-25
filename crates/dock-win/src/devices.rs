use std::collections::{HashMap, HashSet};
use std::time::Duration;

use windows::Win32::Foundation::{CloseHandle, GENERIC_READ, GENERIC_WRITE, HANDLE};
use windows::Win32::Storage::FileSystem::{
    CreateFileW, FILE_FLAGS_AND_ATTRIBUTES, FILE_SHARE_READ, FILE_SHARE_WRITE, GetDriveTypeW,
    GetLogicalDrives, GetVolumeInformationW, OPEN_EXISTING,
};
use windows::Win32::System::Diagnostics::ToolHelp::{
    CreateToolhelp32Snapshot, PROCESSENTRY32W, Process32FirstW, Process32NextW, TH32CS_SNAPPROCESS,
};
use windows::Win32::System::IO::DeviceIoControl;
use windows::Win32::System::Ioctl::{
    FSCTL_DISMOUNT_VOLUME, FSCTL_LOCK_VOLUME, IOCTL_STORAGE_EJECT_MEDIA,
};
use windows::core::{HSTRING, PCWSTR};

use crate::win_util::from_wide_slice;
use crate::windows_tracker::query_process_exe_path;

const DRIVE_REMOVABLE: u32 = 2;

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

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RemovableDrive {
    pub letter: char,
    pub label: String,
}

#[derive(Debug, Clone)]
pub struct BackgroundApp {
    pub exe_name: String,
    pub display_name: String,
    pub exe_path: String,
    pub has_window: bool,
}

/// Enumerates mounted removable USB/SD drives using `GetLogicalDrives` + `DRIVE_REMOVABLE`.
pub fn list_removable_drives() -> Vec<RemovableDrive> {
    let mask = unsafe { GetLogicalDrives() };
    let mut drives = Vec::new();
    for i in 0..26u8 {
        if (mask & (1 << i)) == 0 {
            continue;
        }
        let letter = (b'A' + i) as char;
        let root = HSTRING::from(format!("{letter}:\\"));
        let dtype = unsafe { GetDriveTypeW(PCWSTR(root.as_ptr())) };
        if dtype != DRIVE_REMOVABLE {
            continue;
        }
        let mut vol_buf = [0u16; 128];
        let got_info = unsafe {
            GetVolumeInformationW(
                PCWSTR(root.as_ptr()),
                Some(&mut vol_buf),
                None,
                None,
                None,
                None,
            )
        };
        let label = if got_info.is_ok() {
            let s = from_wide_slice(&vol_buf).trim().to_string();
            if s.is_empty() {
                "可移动磁盘".to_string()
            } else {
                s
            }
        } else {
            "可移动磁盘".to_string()
        };
        drives.push(RemovableDrive { letter, label });
    }
    drives
}

/// Locks, dismounts, and ejects a removable USB volume safely.
pub fn eject_drive(letter: char) -> Result<String, String> {
    let dev_path = HSTRING::from(format!("\\\\.\\{letter}:"));
    let handle = unsafe {
        CreateFileW(
            PCWSTR(dev_path.as_ptr()),
            GENERIC_READ.0 | GENERIC_WRITE.0,
            FILE_SHARE_READ | FILE_SHARE_WRITE,
            None,
            OPEN_EXISTING,
            FILE_FLAGS_AND_ATTRIBUTES(0),
            None,
        )
    }
    .map_err(|_| format!("无法打开设备 {letter}:（可能正被占用）"))?;
    let _guard = OwnedHandle(handle);

    let mut returned: u32 = 0;
    let mut locked = false;
    for _ in 0..3 {
        let ok = unsafe {
            DeviceIoControl(
                handle,
                FSCTL_LOCK_VOLUME,
                None,
                0,
                None,
                0,
                Some(&mut returned),
                None,
            )
        };
        if ok.is_ok() {
            locked = true;
            break;
        }
        std::thread::sleep(Duration::from_millis(40));
    }
    if !locked {
        return Err(format!("{letter}: 正在使用中，请关闭相关文件后重试"));
    }

    let _ = unsafe {
        DeviceIoControl(
            handle,
            FSCTL_DISMOUNT_VOLUME,
            None,
            0,
            None,
            0,
            Some(&mut returned),
            None,
        )
    };

    unsafe {
        DeviceIoControl(
            handle,
            IOCTL_STORAGE_EJECT_MEDIA,
            None,
            0,
            None,
            0,
            Some(&mut returned),
            None,
        )
    }
    .map_err(|_| format!("无法弹出 {letter}:，请尝试「安全删除硬件」"))?;

    Ok(format!("已安全弹出 {letter}:"))
}

fn known_tray_app_label(exe_lower: &str) -> Option<&'static str> {
    match exe_lower {
        "wechat.exe" | "weixin.exe" => Some("微信"),
        "qq.exe" | "qqsclauncher.exe" => Some("QQ"),
        "tim.exe" => Some("TIM"),
        "dingtalk.exe" => Some("钉钉"),
        "feishu.exe" | "lark.exe" => Some("飞书"),
        "discord.exe" => Some("Discord"),
        "telegram.exe" => Some("Telegram"),
        "slack.exe" => Some("Slack"),
        "steam.exe" => Some("Steam"),
        "cloudmusic.exe" => Some("网易云音乐"),
        "qqmusic.exe" => Some("QQ音乐"),
        "spotify.exe" => Some("Spotify"),
        "onedrive.exe" => Some("OneDrive"),
        "everything.exe" => Some("Everything"),
        "snipaste.exe" => Some("Snipaste"),
        "powertoys.exe" => Some("PowerToys"),
        "obs64.exe" => Some("OBS"),
        "clash-verge.exe" | "clash for windows.exe" | "clashn.exe" | "v2rayn.exe"
        | "mihomo.exe" => Some("代理工具"),
        _ => None,
    }
}

/// Enumerates popular running background/tray apps (IM, media, tools) for the Control Center drawer.
pub fn list_background_tray_apps(visible_keys: &HashSet<String>) -> Vec<BackgroundApp> {
    let Ok(snap) = (unsafe { CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) }) else {
        return Vec::new();
    };
    let _guard = OwnedHandle(snap);

    let mut entry = PROCESSENTRY32W {
        dwSize: size_of::<PROCESSENTRY32W>() as u32,
        ..Default::default()
    };
    if unsafe { Process32FirstW(snap, &mut entry) }.is_err() {
        return Vec::new();
    }

    let mut found: HashMap<&'static str, BackgroundApp> = HashMap::new();
    loop {
        let exe_name = from_wide_slice(&entry.szExeFile);
        let exe_lower = exe_name.to_ascii_lowercase();
        if let Some(display_name) = known_tray_app_label(&exe_lower) {
            let prefer_primary_exe = matches!(exe_lower.as_str(), "weixin.exe" | "qq.exe");
            let needs_insert = match found.get(display_name) {
                None => true,
                Some(existing) => {
                    existing.exe_path.is_empty()
                        || (prefer_primary_exe && existing.exe_name != exe_lower)
                }
            };
            if needs_insert {
                let exe_path =
                    query_process_exe_path(entry.th32ProcessID).unwrap_or_default();
                let has_window = visible_keys
                    .iter()
                    .any(|vk| crate::windows_tracker::exe_matches_alias(vk, &exe_lower));
                found.insert(
                    display_name,
                    BackgroundApp {
                        exe_name: exe_lower,
                        display_name: display_name.to_string(),
                        exe_path,
                        has_window,
                    },
                );
            }
        }
        if unsafe { Process32NextW(snap, &mut entry) }.is_err() {
            break;
        }
    }

    let mut list: Vec<BackgroundApp> = found.into_values().collect();
    list.sort_by(|a, b| a.display_name.cmp(&b.display_name));
    list
}
