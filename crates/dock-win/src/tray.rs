use windows::Win32::Foundation::{HWND, POINT};
use windows::Win32::UI::Shell::{
    NIF_ICON, NIF_MESSAGE, NIF_TIP, NIM_ADD, NIM_DELETE, NOTIFYICONDATAW, Shell_NotifyIconW,
};
use windows::Win32::UI::WindowsAndMessaging::{
    AppendMenuW, CreatePopupMenu, DestroyMenu, GetCursorPos, IDI_APPLICATION, LoadIconW,
    MF_CHECKED, MF_SEPARATOR, MF_STRING, MF_UNCHECKED, SetForegroundWindow, TPM_BOTTOMALIGN,
    TPM_LEFTALIGN, TPM_NONOTIFY, TPM_RETURNCMD, TrackPopupMenu, WM_APP,
};
use windows::core::w;

pub const WM_TRAY_CALLBACK: u32 = WM_APP + 10;

pub const CMD_TOGGLE_TASKBAR: usize = 1001;
pub const CMD_TOGGLE_AUTO_HIDE: usize = 1002;
pub const CMD_RELOAD_CONFIG: usize = 1003;
pub const CMD_OPEN_CONFIG_DIR: usize = 1004;
pub const CMD_EXIT: usize = 1005;

const TRAY_ICON_ID: u32 = 1;

pub struct TrayIcon {
    hwnd: HWND,
    added: bool,
}

impl TrayIcon {
    pub fn new(hwnd: HWND) -> Self {
        let mut nid = NOTIFYICONDATAW {
            cbSize: size_of::<NOTIFYICONDATAW>() as u32,
            hWnd: hwnd,
            uID: TRAY_ICON_ID,
            uFlags: NIF_ICON | NIF_MESSAGE | NIF_TIP,
            uCallbackMessage: WM_TRAY_CALLBACK,
            ..Default::default()
        };

        if let Ok(icon) = unsafe { LoadIconW(None, IDI_APPLICATION) } {
            nid.hIcon = icon;
        }

        let tip: Vec<u16> = "SilkDock — macOS 风格丝滑任务栏".encode_utf16().collect();
        let copy_len = tip.len().min(nid.szTip.len().saturating_sub(1));
        nid.szTip[..copy_len].copy_from_slice(&tip[..copy_len]);

        let added = unsafe { Shell_NotifyIconW(NIM_ADD, &nid) }.as_bool();
        Self { hwnd, added }
    }

    pub fn show_context_menu(
        &self,
        native_taskbar_hidden: bool,
        auto_hide: bool,
    ) -> Option<usize> {
        let menu = unsafe { CreatePopupMenu() }.ok()?;
        let taskbar_flags = MF_STRING | if native_taskbar_hidden { MF_CHECKED } else { MF_UNCHECKED };
        let autohide_flags = MF_STRING | if auto_hide { MF_CHECKED } else { MF_UNCHECKED };

        unsafe {
            let _ = AppendMenuW(
                menu,
                taskbar_flags,
                CMD_TOGGLE_TASKBAR,
                w!("隐藏 Windows 原生任务栏"),
            );
            let _ = AppendMenuW(
                menu,
                autohide_flags,
                CMD_TOGGLE_AUTO_HIDE,
                w!("自动隐藏 Dock"),
            );
            let _ = AppendMenuW(menu, MF_SEPARATOR, 0, None);
            let _ = AppendMenuW(
                menu,
                MF_STRING,
                CMD_RELOAD_CONFIG,
                w!("重新加载配置文件 (config.toml)"),
            );
            let _ = AppendMenuW(menu, MF_STRING, CMD_OPEN_CONFIG_DIR, w!("打开配置目录"));
            let _ = AppendMenuW(menu, MF_SEPARATOR, 0, None);
            let _ = AppendMenuW(
                menu,
                MF_STRING,
                CMD_EXIT,
                w!("退出 SilkDock（恢复原生任务栏）"),
            );

            let mut pt = POINT::default();
            let _ = GetCursorPos(&mut pt);
            let _ = SetForegroundWindow(self.hwnd);
            let cmd = TrackPopupMenu(
                menu,
                TPM_LEFTALIGN | TPM_BOTTOMALIGN | TPM_NONOTIFY | TPM_RETURNCMD,
                pt.x,
                pt.y,
                Some(0),
                self.hwnd,
                None,
            );
            let _ = DestroyMenu(menu);
            if cmd.0 > 0 {
                Some(cmd.0 as usize)
            } else {
                None
            }
        }
    }
}

impl Drop for TrayIcon {
    fn drop(&mut self) {
        if self.added {
            let nid = NOTIFYICONDATAW {
                cbSize: size_of::<NOTIFYICONDATAW>() as u32,
                hWnd: self.hwnd,
                uID: TRAY_ICON_ID,
                ..Default::default()
            };
            unsafe {
                let _ = Shell_NotifyIconW(NIM_DELETE, &nid);
            }
        }
    }
}
