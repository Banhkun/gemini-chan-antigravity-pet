#![allow(clippy::cast_possible_truncation)]

use windows::core::PCWSTR;
use windows::Win32::Foundation::{
    CloseHandle, GetLastError, BOOL, ERROR_ALREADY_EXISTS, HANDLE, HGLOBAL, HWND, LPARAM, POINT,
    RECT,
};
use windows::Win32::Graphics::Dwm::{
    DwmSetWindowAttribute, DWMNCRP_DISABLED, DWMWA_BORDER_COLOR, DWMWA_NCRENDERING_POLICY,
    DWMWA_WINDOW_CORNER_PREFERENCE, DWMWCP_DONOTROUND,
};
use windows::Win32::Graphics::Gdi::{
    ClientToScreen, GetMonitorInfoW, MonitorFromPoint, MonitorFromWindow, MONITORINFO,
    MONITOR_DEFAULTTONEAREST, MONITOR_DEFAULTTOPRIMARY,
};
use windows::Win32::System::DataExchange::{
    CloseClipboard, EmptyClipboard, OpenClipboard, SetClipboardData,
};
use windows::Win32::System::Memory::{GlobalAlloc, GlobalLock, GlobalUnlock, GMEM_MOVEABLE};
use windows::Win32::System::StationsAndDesktops::{
    CloseDesktop, GetUserObjectInformationW, OpenInputDesktop, DESKTOP_ACCESS_FLAGS, UOI_NAME,
};
use windows::Win32::System::Threading::{
    CreateMutexW, OpenProcess, QueryFullProcessImageNameW, PROCESS_NAME_WIN32,
    PROCESS_QUERY_LIMITED_INFORMATION,
};
use windows::Win32::UI::HiDpi::{GetDpiForMonitor, MDT_EFFECTIVE_DPI};
use windows::Win32::UI::Input::KeyboardAndMouse::{
    GetAsyncKeyState, SendInput, INPUT, INPUT_0, INPUT_KEYBOARD, KEYBDINPUT, KEYEVENTF_KEYUP,
    VIRTUAL_KEY, VK_CONTROL, VK_DOWN, VK_K, VK_MENU, VK_RETURN, VK_V,
};
use windows::Win32::UI::WindowsAndMessaging::{
    EnumWindows, GetClassNameW, GetCursorPos, GetForegroundWindow, GetGUIThreadInfo,
    GetWindowLongPtrW, GetWindowRect, GetWindowTextW, GetWindowThreadProcessId, IsIconic,
    IsWindowVisible, SetForegroundWindow, SetWindowLongPtrW, SetWindowPos, ShowWindow,
    GUITHREADINFO, GWL_EXSTYLE, GWL_STYLE, HWND_NOTOPMOST, HWND_TOPMOST, SWP_FRAMECHANGED,
    SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE, SWP_NOZORDER, SW_HIDE, SW_RESTORE, SW_SHOWNOACTIVATE,
    WS_BORDER, WS_CAPTION, WS_DLGFRAME, WS_EX_APPWINDOW, WS_EX_LAYERED, WS_EX_NOACTIVATE,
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
            ex &= !WS_EX_APPWINDOW.0;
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

fn is_antigravity_pid(pid: u32) -> bool {
    if pid == 0 {
        return false;
    }
    unsafe {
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

/// Returns true when the foreground window is a fullscreen app/game/video
/// covering its entire monitor (excluding Windows Desktop / Taskbar and our own process).
pub fn is_workstation_locked() -> bool {
    unsafe {
        let Ok(desk) = OpenInputDesktop(Default::default(), false, DESKTOP_ACCESS_FLAGS(0x0001))
        else {
            return true;
        };
        let mut buf = [0u16; 64];
        let mut needed: u32 = 0;
        let ok = GetUserObjectInformationW(
            HANDLE(desk.0),
            UOI_NAME,
            Some(buf.as_mut_ptr() as *mut _),
            (buf.len() * 2) as u32,
            Some(&mut needed),
        );
        let _ = CloseDesktop(desk);
        if ok.is_err() {
            return true;
        }
        let len = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
        let name = String::from_utf16_lossy(&buf[..len]);
        !name.eq_ignore_ascii_case("Default")
    }
}

pub fn is_fullscreen_foreground() -> bool {
    unsafe {
        let hwnd = GetForegroundWindow();
        if hwnd.0.is_null() || IsIconic(hwnd).as_bool() {
            return false;
        }
        let mut pid: u32 = 0;
        let _ = GetWindowThreadProcessId(hwnd, Some(&mut pid));
        if pid == 0 || pid == std::process::id() {
            return false;
        }
        let mut cls_buf = [0u16; 128];
        let cls_len = GetClassNameW(hwnd, &mut cls_buf);
        if cls_len > 0 {
            let cls = String::from_utf16_lossy(&cls_buf[..cls_len as usize]);
            if matches!(
                cls.as_str(),
                "Progman" | "WorkerW" | "Shell_TrayWnd" | "Shell_SecondaryTrayWnd"
            ) {
                return false;
            }
        }
        let mut wr = RECT::default();
        if GetWindowRect(hwnd, &mut wr).is_err() {
            return false;
        }
        let hmon = MonitorFromWindow(hwnd, MONITOR_DEFAULTTONEAREST);
        let mut mi = MONITORINFO {
            cbSize: std::mem::size_of::<MONITORINFO>() as u32,
            ..Default::default()
        };
        if !GetMonitorInfoW(hmon, &mut mi).as_bool() {
            return false;
        }
        let mr = mi.rcMonitor;
        wr.left <= mr.left && wr.top <= mr.top && wr.right >= mr.right && wr.bottom >= mr.bottom
    }
}

/// Returns true if any printable typing key (A-Z, 0-9, Space, Enter, Backspace) is currently pressed.
pub fn is_typing_key_pressed() -> bool {
    unsafe {
        // Backspace (0x08), Enter (0x0D), Space (0x20), 0-9 (0x30..=0x39), A-Z (0x41..=0x5A)
        for vk in [0x08i32, 0x0D, 0x20] {
            if (GetAsyncKeyState(vk) as u16 & 0x8000) != 0 {
                return true;
            }
        }
        for vk in 0x30i32..=0x39 {
            if (GetAsyncKeyState(vk) as u16 & 0x8000) != 0 {
                return true;
            }
        }
        for vk in 0x41i32..=0x5A {
            if (GetAsyncKeyState(vk) as u16 & 0x8000) != 0 {
                return true;
            }
        }
        false
    }
}

/// Returns true if the foreground window (excluding Desktop/Taskbar and our own process)
/// visually overlaps the given pet rectangle (in screen DIPs).
pub fn foreground_window_overlaps(
    x: f64,
    y: f64,
    width: f64,
    height: f64,
    scale_factor: f64,
) -> bool {
    unsafe {
        let hwnd = GetForegroundWindow();
        if hwnd.0.is_null() || IsIconic(hwnd).as_bool() {
            return false;
        }
        let mut pid: u32 = 0;
        let _ = GetWindowThreadProcessId(hwnd, Some(&mut pid));
        if pid == 0 || pid == std::process::id() {
            return false;
        }
        let mut cls_buf = [0u16; 128];
        let cls_len = GetClassNameW(hwnd, &mut cls_buf);
        if cls_len > 0 {
            let cls = String::from_utf16_lossy(&cls_buf[..cls_len as usize]);
            if matches!(
                cls.as_str(),
                "Progman" | "WorkerW" | "Shell_TrayWnd" | "Shell_SecondaryTrayWnd"
            ) {
                return false;
            }
        }
        let mut wr = RECT::default();
        if GetWindowRect(hwnd, &mut wr).is_err() {
            return false;
        }
        let sf = scale_factor.max(0.5);
        let wx1 = wr.left as f64 / sf;
        let wy1 = wr.top as f64 / sf;
        let wx2 = wr.right as f64 / sf;
        let wy2 = wr.bottom as f64 / sf;
        wx1 < x + width && wx2 > x && wy1 < y + height && wy2 > y
    }
}

/// Returns true while the user is holding Alt (enables instant ghost click-through).
pub fn is_alt_pressed() -> bool {
    unsafe { (GetAsyncKeyState(i32::from(VK_MENU.0)) as u16 & 0x8000) != 0 }
}

/// Checks if the foreground window's active text caret / focused input box overlaps
/// the given pet rectangle (in screen DIPs, with a comfort margin).
pub fn foreground_caret_overlaps(
    x: f64,
    y: f64,
    width: f64,
    height: f64,
    scale_factor: f64,
) -> bool {
    unsafe {
        let hwnd = GetForegroundWindow();
        if hwnd.0.is_null() {
            return false;
        }
        let mut pid: u32 = 0;
        let tid = GetWindowThreadProcessId(hwnd, Some(&mut pid));
        if tid == 0 || pid == std::process::id() {
            return false;
        }
        let mut gui = GUITHREADINFO {
            cbSize: std::mem::size_of::<GUITHREADINFO>() as u32,
            ..Default::default()
        };
        if GetGUIThreadInfo(tid, &mut gui).is_err() {
            return false;
        }
        let caret_hwnd = if !gui.hwndCaret.0.is_null() {
            gui.hwndCaret
        } else {
            return false;
        };
        let mut pt = POINT {
            x: (gui.rcCaret.left + gui.rcCaret.right) / 2,
            y: (gui.rcCaret.top + gui.rcCaret.bottom) / 2,
        };
        if !ClientToScreen(caret_hwnd, &mut pt).as_bool() {
            return false;
        }
        let sf = scale_factor.max(0.5);
        let cx = pt.x as f64 / sf;
        let cy = pt.y as f64 / sf;
        let margin = 48.0;
        cx >= x - margin
            && cx <= x + width + margin
            && cy >= y - margin
            && cy <= y + height + margin
    }
}

/// Returns true when Antigravity is the active foreground window (open and on top),
/// or when our own process owns the foreground (e.g. while a right-click context menu is open).
#[allow(dead_code)]
pub fn is_antigravity_in_view() -> bool {
    unsafe {
        let hwnd = GetForegroundWindow();
        if hwnd.0.is_null() || IsIconic(hwnd).as_bool() {
            return false;
        }
        let mut pid: u32 = 0;
        let _ = GetWindowThreadProcessId(hwnd, Some(&mut pid));
        if pid == std::process::id() {
            return true;
        }
        is_antigravity_pid(pid)
    }
}

/// Returns true if the conversation still exists in Antigravity's local storage
/// (`conversations/<id>.db` or `brain/<id>`). Returns true if the base directory itself
/// isn't found (e.g. non-standard data dir) so we never falsely hide sessions.
pub fn conversation_exists(conversation_id: &str) -> bool {
    if conversation_id.is_empty() {
        return true;
    }
    let Some(home) = dirs::home_dir() else {
        return true;
    };
    let agy_dir = home.join(".gemini").join("antigravity");
    let conv_dir = agy_dir.join("conversations");
    let brain_dir = agy_dir.join("brain");
    if !conv_dir.is_dir() && !brain_dir.is_dir() {
        return true;
    }
    conv_dir.join(format!("{conversation_id}.db")).is_file()
        || brain_dir.join(conversation_id).is_dir()
}

/// Looks up the human-readable conversation title from Antigravity's local summaries protobuf,
/// caching parsed titles in memory and only re-reading the file when its mtime changes.
pub fn lookup_conversation_title(conversation_id: &str) -> Option<String> {
    use std::collections::HashMap;
    use std::sync::{Mutex, OnceLock};
    use std::time::SystemTime;

    struct TitleCache {
        mtime: Option<SystemTime>,
        bytes: Vec<u8>,
        titles: HashMap<String, Option<String>>,
    }

    static CACHE: OnceLock<Mutex<TitleCache>> = OnceLock::new();

    if conversation_id.len() < 8 {
        return None;
    }
    let home = dirs::home_dir()?;
    let pb_path = home
        .join(".gemini")
        .join("antigravity")
        .join("agyhub_summaries_proto.pb");
    let mtime = std::fs::metadata(&pb_path).ok()?.modified().ok();

    let lock = CACHE.get_or_init(|| {
        Mutex::new(TitleCache {
            mtime: None,
            bytes: Vec::new(),
            titles: HashMap::new(),
        })
    });
    let mut cache = lock.lock().ok()?;
    if cache.mtime != mtime || cache.bytes.is_empty() {
        cache.bytes = std::fs::read(&pb_path).unwrap_or_default();
        cache.mtime = mtime;
        cache.titles.clear();
    }
    if let Some(cached) = cache.titles.get(conversation_id) {
        return cached.clone();
    }

    let needle = conversation_id.as_bytes();
    let mut found = None;
    if let Some(pos) = cache.bytes.windows(needle.len()).position(|w| w == needle) {
        let start = pos + needle.len();
        let end = (start + 32).min(cache.bytes.len());
        for i in start..end {
            if cache.bytes[i] == 0x0A && i + 2 < cache.bytes.len() {
                let len = cache.bytes[i + 1] as usize;
                if (2..=120).contains(&len) && i + 2 + len <= cache.bytes.len() {
                    if let Ok(s) = std::str::from_utf8(&cache.bytes[i + 2..i + 2 + len]) {
                        let trimmed = s.trim();
                        if !trimmed.is_empty()
                            && !trimmed.starts_with("file://")
                            && trimmed.chars().all(|c| !c.is_control())
                        {
                            found = Some(trimmed.to_string());
                            break;
                        }
                    }
                }
            }
        }
    }
    cache.titles.insert(conversation_id.to_string(), found.clone());
    found
}

struct EnumTarget {
    windows: Vec<(isize, String)>,
}

unsafe extern "system" fn enum_agy_windows(hwnd: HWND, lparam: LPARAM) -> BOOL {
    if !IsWindowVisible(hwnd).as_bool() {
        return BOOL(1);
    }
    let mut pid: u32 = 0;
    let _ = GetWindowThreadProcessId(hwnd, Some(&mut pid));
    if !is_antigravity_pid(pid) {
        return BOOL(1);
    }
    let mut title_buf = [0u16; 512];
    let len = GetWindowTextW(hwnd, &mut title_buf);
    if len > 0 {
        let title = String::from_utf16_lossy(&title_buf[..len as usize]);
        let list = &mut *(lparam.0 as *mut EnumTarget);
        list.windows.push((hwnd.0 as isize, title));
    }
    BOOL(1)
}

fn find_antigravity_windows() -> Vec<(isize, String)> {
    let mut target = EnumTarget {
        windows: Vec::new(),
    };
    unsafe {
        let _ = EnumWindows(
            Some(enum_agy_windows),
            LPARAM(&mut target as *mut EnumTarget as isize),
        );
    }
    target.windows
}

fn focus_hwnd(hwnd_raw: isize) {
    let hwnd = HWND(hwnd_raw as *mut _);
    unsafe {
        if IsIconic(hwnd).as_bool() {
            let _ = ShowWindow(hwnd, SW_RESTORE);
        }
        let _ = SetForegroundWindow(hwnd);
    }
}

fn set_clipboard_text(text: &str) -> bool {
    const CF_UNICODETEXT: u32 = 13;
    let wide: Vec<u16> = text.encode_utf16().chain(std::iter::once(0)).collect();
    let byte_len = wide.len() * std::mem::size_of::<u16>();
    unsafe {
        if OpenClipboard(HWND::default()).is_err() {
            return false;
        }
        let _ = EmptyClipboard();
        let Ok(hmem) = GlobalAlloc(GMEM_MOVEABLE, byte_len) else {
            let _ = CloseClipboard();
            return false;
        };
        let ptr = GlobalLock(hmem) as *mut u16;
        if !ptr.is_null() {
            std::ptr::copy_nonoverlapping(wide.as_ptr(), ptr, wide.len());
            let _ = GlobalUnlock(hmem);
            let _ = SetClipboardData(CF_UNICODETEXT, HANDLE(hmem.0));
        }
        let _ = CloseClipboard();
        true
    }
}

fn key_input(vk: VIRTUAL_KEY, key_up: bool) -> INPUT {
    INPUT {
        r#type: INPUT_KEYBOARD,
        Anonymous: INPUT_0 {
            ki: KEYBDINPUT {
                wVk: vk,
                wScan: 0,
                dwFlags: if key_up {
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

fn send_ctrl_key(vk: VIRTUAL_KEY) {
    let inputs = [
        key_input(VK_CONTROL, false),
        key_input(vk, false),
        key_input(vk, true),
        key_input(VK_CONTROL, true),
    ];
    unsafe {
        let _ = SendInput(&inputs, std::mem::size_of::<INPUT>() as i32);
    }
}

fn send_key(vk: VIRTUAL_KEY) {
    let inputs = [key_input(vk, false), key_input(vk, true)];
    unsafe {
        let _ = SendInput(&inputs, std::mem::size_of::<INPUT>() as i32);
    }
}

/// Navigates to the given conversation:
/// 1. If a separate Antigravity window has a matching title, focuses that window directly.
/// 2. Otherwise focuses the main Antigravity window, copies the title, and triggers
///    Ctrl+K -> Ctrl+V -> Down*dup_index -> Enter.
pub fn jump_to_session(conversation_id: &str, dup_index: usize) -> Option<String> {
    let title = lookup_conversation_title(conversation_id);
    let agy_windows = find_antigravity_windows();
    if agy_windows.is_empty() {
        return title;
    }

    // 1. Multi-window direct match (only when switching to a DIFFERENT Antigravity window)
    let fg_hwnd = unsafe { GetForegroundWindow().0 as isize };
    if agy_windows.len() > 1 {
        if let Some(ref t) = title {
            let needle = t.to_ascii_lowercase();
            let short_needle: String = needle.chars().take(18).collect();
            if let Some((hwnd, _)) = agy_windows.iter().find(|(h, win_title)| {
                if *h == fg_hwnd {
                    return false;
                }
                let wt = win_title.to_ascii_lowercase();
                wt.contains(&needle) || (!short_needle.is_empty() && wt.contains(&short_needle))
            }) {
                focus_hwnd(*hwnd);
                return title;
            }
        }
    }

    // 2. Single-window quick-switcher jump (focus Antigravity -> Ctrl+K -> paste title -> Down*dup_index -> Enter)
    let target_hwnd = agy_windows[0].0;
    let query = title.clone().unwrap_or_else(|| conversation_id.to_string());
    std::thread::spawn(move || {
        focus_hwnd(target_hwnd);
        std::thread::sleep(std::time::Duration::from_millis(80));
        if set_clipboard_text(&query) {
            send_ctrl_key(VK_K);
            std::thread::sleep(std::time::Duration::from_millis(160));
            send_ctrl_key(VK_V);
            std::thread::sleep(std::time::Duration::from_millis(180));
            for _ in 0..dup_index.min(8) {
                send_key(VK_DOWN);
                std::thread::sleep(std::time::Duration::from_millis(50));
            }
            send_key(VK_RETURN);
        }
    });
    title
}
