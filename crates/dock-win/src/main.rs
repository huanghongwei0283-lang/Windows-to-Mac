#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

#[cfg(windows)]
mod app;
#[cfg(windows)]
mod compositor;
#[cfg(windows)]
mod fullscreen;
#[cfg(windows)]
mod icons;
#[cfg(windows)]
mod taskbar;
#[cfg(windows)]
mod tray;
#[cfg(windows)]
mod win_util;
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

    // CLI emergency recovery flag.
    if std::env::args().any(|arg| arg == "--restore-taskbar") {
        taskbar::restore_native_taskbar_always();
        return;
    }

    unsafe {
        let _ = SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
    }

    // Ensure single running instance.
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

    // Always restore Windows native taskbar on unexpected panic.
    let default_hook = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        taskbar::restore_native_taskbar_always();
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
    eprintln!("SilkDock targets Windows 11. Build on Windows or check with --target x86_64-pc-windows-msvc.");
}
