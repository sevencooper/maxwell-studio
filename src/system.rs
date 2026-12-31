//! Small Windows helpers.

#[cfg(windows)]
pub fn audeze_app_running() -> bool {
    use windows_sys::Win32::Foundation::{CloseHandle, INVALID_HANDLE_VALUE};
    use windows_sys::Win32::System::Diagnostics::ToolHelp::*;
    unsafe {
        let snapshot = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0);
        if snapshot == INVALID_HANDLE_VALUE {
            return false;
        }
        let mut entry: PROCESSENTRY32W = std::mem::zeroed();
        entry.dwSize = size_of::<PROCESSENTRY32W>() as u32;
        let mut found = false;
        let mut more = Process32FirstW(snapshot, &mut entry) != 0;
        while more && !found {
            let len = entry.szExeFile.iter().position(|c| *c == 0).unwrap_or(0);
            let name = String::from_utf16_lossy(&entry.szExeFile[..len]);
            found = name.eq_ignore_ascii_case("audeze.exe") || name.eq_ignore_ascii_case("maxwellpeq.exe");
            more = Process32NextW(snapshot, &mut entry) != 0;
        }
        CloseHandle(snapshot);
        found
    }
}

/// Two copies would steal each other's replies. Brings an open window forward and returns false.
#[cfg(windows)]
pub fn first_instance(title: &str) -> bool {
    use windows_sys::Win32::Foundation::{ERROR_ALREADY_EXISTS, GetLastError};
    use windows_sys::Win32::System::Threading::CreateMutexW;
    use windows_sys::Win32::UI::WindowsAndMessaging::{FindWindowW, SW_RESTORE, SetForegroundWindow, ShowWindow};
    let wide = |s: &str| s.encode_utf16().chain([0]).collect::<Vec<u16>>();
    unsafe {
        // Held until the process exits.
        CreateMutexW(std::ptr::null(), 0, wide("Local\\MaxwellStudio").as_ptr());
        if GetLastError() != ERROR_ALREADY_EXISTS {
            return true;
        }
        let window = FindWindowW(std::ptr::null(), wide(title).as_ptr());
        if !window.is_null() {
            ShowWindow(window, SW_RESTORE);
            SetForegroundWindow(window);
        }
        false
    }
}

#[cfg(not(windows))]
pub fn audeze_app_running() -> bool {
    false
}

/// Paint the title bar the same color as the app. Ignored before Windows 11.
#[cfg(windows)]
pub fn blend_title_bar(hwnd: isize, [r, g, b]: [u8; 3]) {
    use windows_sys::Win32::Graphics::Dwm::{DwmSetWindowAttribute, DWMWA_BORDER_COLOR, DWMWA_CAPTION_COLOR};
    let color = u32::from_le_bytes([r, g, b, 0]);
    for attribute in [DWMWA_CAPTION_COLOR, DWMWA_BORDER_COLOR] {
        unsafe { DwmSetWindowAttribute(hwnd as _, attribute as u32, (&raw const color).cast(), 4) };
    }
}
