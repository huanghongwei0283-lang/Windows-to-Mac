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

pub const CMD_OPEN_SPOTLIGHT: usize = 1000;
pub const CMD_TOGGLE_TASKBAR: usize = 1001;
pub const CMD_TOGGLE_AUTO_HIDE: usize = 1002;
pub const CMD_TOGGLE_MENUBAR: usize = 1006;
pub const CMD_TOGGLE_MENUBAR_POS: usize = 1010;
pub const CMD_TOGGLE_DESKTOP_ICONS: usize = 1007;
pub const CMD_TOGGLE_WIDGET: usize = 1008;
pub const CMD_SYNC_TASKBAR_PINS: usize = 1009;
pub const CMD_RELOAD_CONFIG: usize = 1003;
pub const CMD_OPEN_CONFIG_DIR: usize = 1004;
pub const CMD_EXIT: usize = 1005;

const TRAY_ICON_ID: u32 = 1;

pub struct TrayMenuState {
    pub native_taskbar_hidden: bool,
    pub auto_hide: bool,
    pub menubar_enabled: bool,
    pub desktop_icons_hidden: bool,
    pub widget_enabled: bool,
}

pub struct TrayIcon {
    hwnd: HWND,
    added: bool,
}

impl TrayIcon {
    pub fn new(hwnd: HWND) -> Self {
        let mut this = Self { hwnd, added: false };
        this.re_add();
        this
    }

    pub fn re_add(&mut self) {
        let mut nid = NOTIFYICONDATAW {
            cbSize: size_of::<NOTIFYICONDATAW>() as u32,
            hWnd: self.hwnd,
            uID: TRAY_ICON_ID,
            uFlags: NIF_ICON | NIF_MESSAGE | NIF_TIP,
            uCallbackMessage: WM_TRAY_CALLBACK,
            ..Default::default()
        };

        if let Ok(icon) = unsafe { LoadIconW(None, IDI_APPLICATION) } {
            nid.hIcon = icon;
        }

        let tip: Vec<u16> = "SilkDock v0.7 — macOS 风格桌面套件".encode_utf16().collect();
        let copy_len = tip.len().min(nid.szTip.len().saturating_sub(1));
        nid.szTip[..copy_len].copy_from_slice(&tip[..copy_len]);

        self.added = unsafe { Shell_NotifyIconW(NIM_ADD, &nid) }.as_bool();
    }

    pub fn show_context_menu(&self, state: &TrayMenuState) -> Option<usize> {
        let menu = unsafe { CreatePopupMenu() }.ok()?;
        let check = |on: bool| MF_STRING | if on { MF_CHECKED } else { MF_UNCHECKED };

        unsafe {
            let _ = AppendMenuW(
                menu,
                MF_STRING,
                CMD_OPEN_SPOTLIGHT,
                w!("Spotlight 搜索 (Alt + Space)"),
            );
            let _ = AppendMenuW(menu, MF_SEPARATOR, 0, None);
            let _ = AppendMenuW(
                menu,
                check(state.native_taskbar_hidden),
                CMD_TOGGLE_TASKBAR,
                w!("隐藏 Windows 原生任务栏"),
            );
            let _ = AppendMenuW(menu, check(state.auto_hide), CMD_TOGGLE_AUTO_HIDE, w!("自动隐藏 Dock"));
            let _ = AppendMenuW(
                menu,
                check(state.menubar_enabled),
                CMD_TOGGLE_MENUBAR,
                w!("显示 Mac 状态栏"),
            );
            let _ = AppendMenuW(
                menu,
                MF_STRING,
                CMD_TOGGLE_MENUBAR_POS,
                w!("切换状态栏位置（右侧 / 顶部）"),
            );
            let _ = AppendMenuW(
                menu,
                check(state.desktop_icons_hidden),
                CMD_TOGGLE_DESKTOP_ICONS,
                w!("隐藏桌面图标"),
            );
            let _ = AppendMenuW(
                menu,
                check(state.widget_enabled),
                CMD_TOGGLE_WIDGET,
                w!("显示桌面时钟日历组件"),
            );
            let _ = AppendMenuW(menu, MF_SEPARATOR, 0, None);
            let _ = AppendMenuW(
                menu,
                MF_STRING,
                CMD_SYNC_TASKBAR_PINS,
                w!("立即同步 Windows 任务栏固定应用"),
            );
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
                w!("退出 SilkDock（恢复任务栏与桌面）"),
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
