#![allow(clippy::cast_possible_truncation)]

use windows::core::PCWSTR;
use windows::Win32::Foundation::{
    CloseHandle, GetLastError, ERROR_ALREADY_EXISTS, HANDLE, HWND, POINT, RECT,
};
use windows::Win32::Graphics::Dwm::{
    DwmSetWindowAttribute, DWMNCRP_DISABLED, DWMWA_BORDER_COLOR, DWMWA_NCRENDERING_POLICY,
    DWMWA_WINDOW_CORNER_PREFERENCE, DWMWCP_DONOTROUND,
};
use windows::Win32::Graphics::Gdi::{
    GetMonitorInfoW, MonitorFromPoint, MONITORINFO, MONITOR_DEFAULTTONEAREST, MONITOR_DEFAULTTOPRIMARY,
};
use windows::Win32::System::Threading::{
    CreateMutexW, OpenProcess, QueryFullProcessImageNameW, PROCESS_NAME_WIN32,
    PROCESS_QUERY_LIMITED_INFORMATION,
};
use windows::Win32::UI::HiDpi::{GetDpiForMonitor, MDT_EFFECTIVE_DPI};
use windows::Win32::UI::WindowsAndMessaging::{
    GetCursorPos, GetForegroundWindow, GetWindowLongPtrW, GetWindowThreadProcessId, IsIconic,
    SetWindowLongPtrW, SetWindowPos, ShowWindow, GWL_EXSTYLE, GWL_STYLE, HWND_NOTOPMOST,
    HWND_TOPMOST, SWP_FRAMECHANGED, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE, SWP_NOZORDER, SW_HIDE,
    SW_SHOWNOACTIVATE, WS_BORDER, WS_CAPTION, WS_DLGFRAME, WS_EX_LAYERED, WS_EX_NOACTIVATE,
    WS_EX_TOOLWINDOW, WS_EX_TRANSPARENT, WS_POPUP, WS_SYSMENU, WS_THICKFRAME,
};

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ScreenPoint {
    pub x: f64,
    pub y: f64,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct DisplayInfo {
    pub id: isize,
    pub work_area: WorkArea,
    pub scale_factor: f64,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct WorkArea {
    pub x: f64,
    pub y: f64,
    pub width: f64,
    pub height: f64,
}

pub struct SingleInstanceGuard {
    _handle: HANDLE,
}

pub fn acquire_single_instance() -> Option<SingleInstanceGuard> {
    let name: Vec<u16> = "Local\\GeminiChanAntigravityPetRust\0"
        .encode_utf16()
        .collect();
    unsafe {
        let handle = CreateMutexW(None, true, PCWSTR(name.as_ptr())).ok()?;
        if GetLastError() == ERROR_ALREADY_EXISTS {
            return None;
        }
        Some(SingleInstanceGuard { _handle: handle })
    }
}

pub fn cursor_dip() -> Option<ScreenPoint> {
    let mut pt = POINT::default();
    unsafe {
        GetCursorPos(&mut pt).ok()?;
    }
    let display = display_nearest_physical(pt.x, pt.y);
    let sf = display.scale_factor.max(0.5);
    Some(ScreenPoint {
        x: pt.x as f64 / sf,
        y: pt.y as f64 / sf,
    })
}

pub fn cursor_physical() -> Option<(i32, i32)> {
    let mut pt = POINT::default();
    unsafe {
        GetCursorPos(&mut pt).ok()?;
    }
    Some((pt.x, pt.y))
}

fn monitor_info_to_display(hmon: windows::Win32::Graphics::Gdi::HMONITOR) -> DisplayInfo {
    let mut info = MONITORINFO {
        cbSize: std::mem::size_of::<MONITORINFO>() as u32,
        ..Default::default()
    };
    let mut dpi_x: u32 = 96;
    let mut dpi_y: u32 = 96;
    unsafe {
        let _ = GetMonitorInfoW(hmon, &mut info);
        let _ = GetDpiForMonitor(hmon, MDT_EFFECTIVE_DPI, &mut dpi_x, &mut dpi_y);
    }
    let sf = (dpi_x.max(48) as f64) / 96.0;
    let r: RECT = info.rcWork;
    DisplayInfo {
        id: hmon.0 as isize,
        scale_factor: sf,
        work_area: WorkArea {
            x: (r.left as f64 / sf).round(),
            y: (r.top as f64 / sf).round(),
            width: ((r.right - r.left) as f64 / sf).round(),
            height: ((r.bottom - r.top) as f64 / sf).round(),
        },
    }
}

pub fn primary_display() -> DisplayInfo {
    unsafe {
        let hmon = MonitorFromPoint(POINT { x: 0, y: 0 }, MONITOR_DEFAULTTOPRIMARY);
        monitor_info_to_display(hmon)
    }
}

pub fn display_nearest_physical(px: i32, py: i32) -> DisplayInfo {
    unsafe {
        let hmon = MonitorFromPoint(POINT { x: px, y: py }, MONITOR_DEFAULTTONEAREST);
        monitor_info_to_display(hmon)
    }
}

pub fn display_nearest_dip(pt: ScreenPoint) -> DisplayInfo {
    let primary = primary_display();
    let sf = primary.scale_factor;
    display_nearest_physical((pt.x * sf).round() as i32, (pt.y * sf).round() as i32)
}

pub fn configure_overlay_window(hwnd_raw: isize, skip_taskbar: bool, always_on_top: bool) {
    let hwnd = HWND(hwnd_raw as *mut _);
    unsafe {
        // Strip all frame/border styles so Windows 11 draws no 1px border or shadow.
        let mut style = GetWindowLongPtrW(hwnd, GWL_STYLE) as u32;
        style &= !(WS_CAPTION.0 | WS_THICKFRAME.0 | WS_BORDER.0 | WS_DLGFRAME.0 | WS_SYSMENU.0);
        style |= WS_POPUP.0;
        SetWindowLongPtrW(hwnd, GWL_STYLE, style as isize);

        let mut ex = GetWindowLongPtrW(hwnd, GWL_EXSTYLE) as u32;
        ex |= WS_EX_LAYERED.0 | WS_EX_NOACTIVATE.0;
        if skip_taskbar {
            ex |= WS_EX_TOOLWINDOW.0;
        } else {
            ex &= !WS_EX_TOOLWINDOW.0;
        }
        SetWindowLongPtrW(hwnd, GWL_EXSTYLE, ex as isize);

        let ncrp = DWMNCRP_DISABLED.0 as u32;
        let _ = DwmSetWindowAttribute(
            hwnd,
            DWMWA_NCRENDERING_POLICY,
            &ncrp as *const u32 as *const _,
            std::mem::size_of::<u32>() as u32,
        );
        let corner = DWMWCP_DONOTROUND.0 as u32;
        let _ = DwmSetWindowAttribute(
            hwnd,
            DWMWA_WINDOW_CORNER_PREFERENCE,
            &corner as *const u32 as *const _,
            std::mem::size_of::<u32>() as u32,
        );
        let no_border: u32 = 0xFFFF_FFFE; // DWMWA_COLOR_NONE
        let _ = DwmSetWindowAttribute(
            hwnd,
            DWMWA_BORDER_COLOR,
            &no_border as *const u32 as *const _,
            std::mem::size_of::<u32>() as u32,
        );

        let z = if always_on_top {
            HWND_TOPMOST
        } else {
            HWND_NOTOPMOST
        };
        let _ = SetWindowPos(
            hwnd,
            z,
            0,
            0,
            0,
            0,
            SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE | SWP_FRAMECHANGED,
        );
    }
}

pub fn set_click_through(hwnd_raw: isize, ignore: bool) {
    let hwnd = HWND(hwnd_raw as *mut _);
    unsafe {
        let ex = GetWindowLongPtrW(hwnd, GWL_EXSTYLE) as u32;
        let next = if ignore {
            ex | WS_EX_TRANSPARENT.0
        } else {
            ex & !WS_EX_TRANSPARENT.0
        };
        if next != ex {
            SetWindowLongPtrW(hwnd, GWL_EXSTYLE, next as isize);
        }
    }
}

pub fn set_always_on_top(hwnd_raw: isize, top: bool) {
    let hwnd = HWND(hwnd_raw as *mut _);
    unsafe {
        let z = if top { HWND_TOPMOST } else { HWND_NOTOPMOST };
        let _ = SetWindowPos(hwnd, z, 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE);
    }
}

pub fn set_window_bounds_dip(
    hwnd_raw: isize,
    x: f64,
    y: f64,
    width: f64,
    height: f64,
    scale_factor: f64,
) {
    let hwnd = HWND(hwnd_raw as *mut _);
    let px = (x * scale_factor).round() as i32;
    let py = (y * scale_factor).round() as i32;
    let pw = (width * scale_factor).round().max(1.0) as i32;
    let ph = (height * scale_factor).round().max(1.0) as i32;
    unsafe {
        let _ = SetWindowPos(
            hwnd,
            HWND::default(),
            px,
            py,
            pw,
            ph,
            SWP_NOZORDER | SWP_NOACTIVATE,
        );
    }
}

pub fn show_inactive(hwnd_raw: isize) {
    let hwnd = HWND(hwnd_raw as *mut _);
    unsafe {
        let _ = ShowWindow(hwnd, SW_SHOWNOACTIVATE);
    }
}

pub fn hide_window(hwnd_raw: isize) {
    let hwnd = HWND(hwnd_raw as *mut _);
    unsafe {
        let _ = ShowWindow(hwnd, SW_HIDE);
    }
}

/// Returns true when Antigravity is the active foreground window (open and on top),
/// or when our own process owns the foreground (e.g. while a right-click context menu is open).
pub fn is_antigravity_in_view() -> bool {
    unsafe {
        let hwnd = GetForegroundWindow();
        if hwnd.0.is_null() || IsIconic(hwnd).as_bool() {
            return false;
        }
        let mut pid: u32 = 0;
        let _ = GetWindowThreadProcessId(hwnd, Some(&mut pid));
        if pid == 0 {
            return false;
        }
        if pid == std::process::id() {
            return true;
        }
        let Ok(handle) = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid) else {
            return false;
        };
        let mut buf = [0u16; 1024];
        let mut len = buf.len() as u32;
        let ok = QueryFullProcessImageNameW(
            handle,
            PROCESS_NAME_WIN32,
            windows::core::PWSTR(buf.as_mut_ptr()),
            &mut len,
        )
        .is_ok();
        let _ = CloseHandle(handle);
        if !ok || len == 0 {
            return false;
        }
        let path = String::from_utf16_lossy(&buf[..len as usize]);
        let exe = path
            .rsplit(['\\', '/'])
            .next()
            .unwrap_or("")
            .to_ascii_lowercase();
        exe == "antigravity.exe"
    }
}

/// Opens the given conversation in Antigravity via its registered `antigravity://` protocol.
pub fn jump_to_session(conversation_id: &str) {
    if conversation_id.is_empty()
        || conversation_id.len() > 128
        || !conversation_id
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
    {
        return;
    }
    let url = format!("antigravity://conversation/{conversation_id}");
    use std::os::windows::process::CommandExt;
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    let _ = std::process::Command::new("cmd")
        .args(["/C", "start", "", &url])
        .creation_flags(CREATE_NO_WINDOW)
        .spawn();
}
