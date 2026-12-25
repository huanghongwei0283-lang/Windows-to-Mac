use windows::Win32::Foundation::{HANDLE, HWND};
use windows::Win32::System::DataExchange::{
    CloseClipboard, EmptyClipboard, OpenClipboard, SetClipboardData,
};
use windows::Win32::System::Memory::{GMEM_MOVEABLE, GlobalAlloc, GlobalLock, GlobalUnlock};
use windows::Win32::System::Power::SetSuspendState;
use windows::Win32::System::Shutdown::LockWorkStation;
use windows::Win32::UI::Input::KeyboardAndMouse::{
    INPUT, INPUT_0, INPUT_KEYBOARD, KEYBDINPUT, KEYEVENTF_KEYUP, SendInput, VIRTUAL_KEY, VK_A,
    VK_B, VK_CONTROL, VK_D, VK_I, VK_LWIN, VK_MENU, VK_SPACE, VK_TAB, VK_X,
};
use windows::Win32::UI::Shell::ShellExecuteW;
use windows::Win32::UI::WindowsAndMessaging::{SW_HIDE, SW_SHOW};
use windows::core::{HSTRING, PCWSTR, w};

const CF_UNICODETEXT: u32 = 13;

fn key_input(vk: VIRTUAL_KEY, up: bool) -> INPUT {
    INPUT {
        r#type: INPUT_KEYBOARD,
        Anonymous: INPUT_0 {
            ki: KEYBDINPUT {
                wVk: vk,
                wScan: 0,
                dwFlags: if up {
                    KEYEVENTF_KEYUP
                } else {
                    Default::default()
                },
                time: 0,
                dwExtraInfo: 0,
            },
        },
    }
}

pub fn send_win_key() {
    let inputs = [key_input(VK_LWIN, false), key_input(VK_LWIN, true)];
    unsafe {
        let _ = SendInput(&inputs, size_of::<INPUT>() as i32);
    }
}

pub fn send_win_combo(vk: VIRTUAL_KEY) {
    let inputs = [
        key_input(VK_LWIN, false),
        key_input(vk, false),
        key_input(vk, true),
        key_input(VK_LWIN, true),
    ];
    unsafe {
        let _ = SendInput(&inputs, size_of::<INPUT>() as i32);
    }
}

pub fn send_ctrl_alt_key(vk: VIRTUAL_KEY) {
    let inputs = [
        key_input(VK_CONTROL, false),
        key_input(VK_MENU, false),
        key_input(vk, false),
        key_input(vk, true),
        key_input(VK_MENU, true),
        key_input(VK_CONTROL, true),
    ];
    unsafe {
        let _ = SendInput(&inputs, size_of::<INPUT>() as i32);
    }
}

pub fn open_power_user_menu() {
    send_win_combo(VK_X);
}

pub fn open_mission_control() {
    send_win_combo(VK_TAB);
}

pub fn toggle_show_desktop() {
    send_win_combo(VK_D);
}

pub fn open_windows_settings() {
    send_win_combo(VK_I);
}

pub fn open_quick_settings() {
    send_win_combo(VK_A);
}

pub fn open_system_tray_overflow() {
    send_win_combo(VK_B);
}

pub fn send_space_key() {
    let inputs = [key_input(VK_SPACE, false), key_input(VK_SPACE, true)];
    unsafe {
        let _ = SendInput(&inputs, size_of::<INPUT>() as i32);
    }
}

pub fn open_safe_remove_hardware() {
    unsafe {
        let _ = ShellExecuteW(
            None,
            w!("open"),
            w!("RunDll32.exe"),
            w!("shell32.dll,Control_RunDLL hotplug.dll"),
            None,
            SW_SHOW,
        );
    }
}

pub fn lock_workstation() {
    unsafe {
        let _ = LockWorkStation();
    }
}

pub fn sleep_workstation() {
    unsafe {
        let _ = SetSuspendState(0, 0, 0);
    }
}

pub fn restart_workstation() {
    unsafe {
        let _ = ShellExecuteW(
            None,
            w!("open"),
            w!("shutdown.exe"),
            w!("/r /t 0"),
            None,
            SW_HIDE,
        );
    }
}

pub fn shutdown_workstation() {
    unsafe {
        let _ = ShellExecuteW(
            None,
            w!("open"),
            w!("shutdown.exe"),
            w!("/s /t 0"),
            None,
            SW_HIDE,
        );
    }
}

pub fn open_explorer() {
    unsafe {
        let _ = ShellExecuteW(
            None,
            w!("open"),
            w!("explorer.exe"),
            PCWSTR::null(),
            None,
            SW_SHOW,
        );
    }
}

pub fn reveal_in_explorer(path: &str) {
    let arg = HSTRING::from(format!("/select,\"{path}\""));
    unsafe {
        let _ = ShellExecuteW(
            None,
            w!("open"),
            w!("explorer.exe"),
            PCWSTR(arg.as_ptr()),
            None,
            SW_SHOW,
        );
    }
}

pub fn copy_text_to_clipboard(hwnd: HWND, text: &str) {
    let wide: Vec<u16> = text.encode_utf16().chain(std::iter::once(0)).collect();
    let byte_len = wide.len() * size_of::<u16>();

    unsafe {
        if OpenClipboard(Some(hwnd)).is_err() {
            return;
        }
        let _ = EmptyClipboard();
        if let Ok(hmem) = GlobalAlloc(GMEM_MOVEABLE, byte_len) {
            let ptr = GlobalLock(hmem);
            if !ptr.is_null() {
                std::ptr::copy_nonoverlapping(wide.as_ptr(), ptr.cast::<u16>(), wide.len());
                let _ = GlobalUnlock(hmem);
                let _ = SetClipboardData(CF_UNICODETEXT, Some(HANDLE(hmem.0)));
            }
        }
        let _ = CloseClipboard();
    }
}
