#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

#[cfg(windows)]
mod app;
#[cfg(windows)]
mod compositor;
#[cfg(windows)]
mod control_center;
#[cfg(windows)]
mod desktop;
#[cfg(windows)]
mod devices;
#[cfg(windows)]
mod fullscreen;
#[cfg(windows)]
mod graphics;
#[cfg(windows)]
mod hot_corners;
#[cfg(windows)]
mod icons;
#[cfg(windows)]
mod input_sim;
#[cfg(windows)]
mod launchpad;
#[cfg(windows)]
mod mac_desktop;
#[cfg(windows)]
mod menubar;
#[cfg(windows)]
mod preview;
#[cfg(windows)]
mod spotlight;
#[cfg(windows)]
mod taskbar;
#[cfg(windows)]
mod tray;
#[cfg(windows)]
mod widgets;
#[cfg(windows)]
mod win_util;
#[cfg(windows)]
mod window_anim;
#[cfg(windows)]
mod windows_tracker;

#[cfg(windows)]
fn main() {
    use windows::Win32::Foundation::{CloseHandle, ERROR_ALREADY_EXISTS, GetLastError};
    use windows::Win32::System::Threading::CreateMutexW;
    use windows::Win32::System::WinRT::{RO_INIT_SINGLETHREADED, RoInitialize, RoUninitialize};
    use windows::Win32::UI::HiDpi::{
        DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2, SetProcessDpiAwarenessContext,
    };
    use windows::core::w;

    // CLI emergency recovery flags.
    let args: Vec<String> = std::env::args().collect();
    if args.iter().any(|a| a == "--restore-taskbar") {
        taskbar::restore_native_taskbar_always();
        taskbar::restore_work_area_fallback();
        if !args.iter().any(|a| a == "--restore-desktop") {
            return;
        }
    }
    if args.iter().any(|a| a == "--restore-desktop") {
        desktop::set_desktop_icons_hidden(false);
        return;
    }

    unsafe {
        let _ = SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
    }

    let mutex = unsafe { CreateMutexW(None, false, w!("Local\\SilkDockSingleInstanceMutex")) };
    let mutex_handle = match mutex {
        Ok(h) => {
            if unsafe { GetLastError() } == ERROR_ALREADY_EXISTS {
                unsafe {
                    let _ = CloseHandle(h);
                }
                return;
            }
            Some(h)
        }
        Err(_) => None,
    };

    // Always restore Windows native taskbar and desktop icons on unexpected panic.
    let default_hook = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        taskbar::restore_native_taskbar_always();
        desktop::restore_desktop_icons_if_hidden();
        default_hook(info);
    }));

    let winrt_inited = unsafe { RoInitialize(RO_INIT_SINGLETHREADED) }.is_ok();
    let _ = app::run();

    taskbar::restore_native_taskbar_always();
    if winrt_inited {
        unsafe {
            RoUninitialize();
        }
    }
    if let Some(h) = mutex_handle {
        unsafe {
            let _ = CloseHandle(h);
        }
    }
}

#[cfg(not(windows))]
fn main() {
    eprintln!(
        "SilkDock targets Windows 11. Build on Windows or check with --target x86_64-pc-windows-msvc."
    );
}
