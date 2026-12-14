//! Windows-specific shell helpers for the WinIsland island window.

use std::ffi::OsStr;
use std::iter::once;
use std::os::windows::ffi::OsStrExt;
use std::os::windows::process::CommandExt;
use std::process::{Command, Stdio};
use tauri::WebviewWindow;
use windows::core::{BOOL, PCWSTR};
use windows::Win32::Foundation::{HWND, LPARAM};
use windows::Win32::Graphics::Gdi::{GetMonitorInfoW, MonitorFromWindow, MONITORINFO, MONITOR_DEFAULTTONEAREST};
use windows::Win32::UI::Shell::ShellExecuteW;
use windows::Win32::UI::WindowsAndMessaging::{
    EnumWindows, GetClassNameW, GetForegroundWindow, GetWindowLongPtrW, GetWindowRect, GetWindowTextLengthW,
    GetWindowTextW, GetWindowThreadProcessId, IsIconic, IsWindowVisible, SetForegroundWindow,
    SetWindowLongPtrW, SetWindowPos, ShowWindow, GWL_EXSTYLE, HWND_TOPMOST,
    SWP_FRAMECHANGED, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOOWNERZORDER, SWP_NOSIZE, SW_RESTORE,
    SW_SHOWNORMAL, WS_EX_APPWINDOW, WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW, WS_EX_TOPMOST,
};

const CREATE_NO_WINDOW: u32 = 0x0800_0000;

fn wide(s: &str) -> Vec<u16> {
    OsStr::new(s).encode_wide().chain(once(0)).collect()
}

fn hwnd_of(window: &WebviewWindow) -> Option<HWND> {
    window.hwnd().ok().map(|h| HWND(h.0 as *mut core::ffi::c_void))
}

/// Apply the WinIsland window personality:
/// tool window (no taskbar entry), top-most, and `WS_EX_NOACTIVATE` so
/// hovering / clicking buttons never steals focus from the user's app.
/// `no_activate = false` is used temporarily while the user types into a
/// custom answer / feedback field.
pub fn apply_island_styles(window: &WebviewWindow, no_activate: bool) {
    let Some(hwnd) = hwnd_of(window) else { return };
    unsafe {
        let mut ex = GetWindowLongPtrW(hwnd, GWL_EXSTYLE);
        ex |= (WS_EX_TOOLWINDOW.0 | WS_EX_TOPMOST.0) as isize;
        ex &= !(WS_EX_APPWINDOW.0 as isize);
        if no_activate {
            ex |= WS_EX_NOACTIVATE.0 as isize;
        } else {
            ex &= !(WS_EX_NOACTIVATE.0 as isize);
        }
        SetWindowLongPtrW(hwnd, GWL_EXSTYLE, ex);
        let _ = SetWindowPos(
            hwnd,
            Some(HWND_TOPMOST),
            0,
            0,
            0,
            0,
            SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE | SWP_NOOWNERZORDER | SWP_FRAMECHANGED,
        );
    }
}

/// Keep the island glued to the top edge of the primary monitor, horizontally
/// centred. Logical sizes are scaled by the monitor's DPI factor.
pub fn position_island(window: &WebviewWindow, expanded: bool, panel_height: u32, top_offset: i32) {
    let monitor = window
        .primary_monitor()
        .ok()
        .flatten()
        .or_else(|| window.current_monitor().ok().flatten());
    let Some(monitor) = monitor else { return };
    let scale = monitor.scale_factor();
    let mpos = monitor.position();
    let msize = monitor.size();
    let available_logical = msize.height as f64 / scale;
    let (logical_w, logical_h) = if expanded {
        // Leave a small breathing gap at the bottom of the monitor.
        (476.0, (panel_height as f64).min(available_logical - 20.0).max(360.0))
    } else {
        (392.0, 44.0)
    };
    let w = (logical_w * scale).round().max(1.0) as u32;
    let h = (logical_h * scale).round().max(1.0) as u32;
    let x = mpos.x + ((msize.width as i64 - w as i64) / 2) as i32;
    let y = mpos.y + ((top_offset.max(0) as f64) * scale).round() as i32;
    let _ = window.set_size(tauri::Size::Physical(tauri::PhysicalSize::new(w, h)));
    let _ = window.set_position(tauri::Position::Physical(tauri::PhysicalPosition::new(x, y)));
    let _ = window.set_always_on_top(true);
}

/// Open a URL with the user's default handler (codex://, https://, ...).
pub fn shell_open(target: &str) -> bool {
    let op = wide("open");
    let file = wide(target);
    unsafe {
        let result = ShellExecuteW(
            None,
            PCWSTR(op.as_ptr()),
            PCWSTR(file.as_ptr()),
            None,
            None,
            SW_SHOWNORMAL,
        );
        result.0 as isize > 32
    }
}

/// Reveal a directory or file in Explorer.
pub fn open_path(target: &std::path::Path) -> bool {
    shell_open(&target.to_string_lossy())
}

struct WindowSearch {
    needle_lower: String,
    found: Option<HWND>,
}

unsafe extern "system" fn enum_window_proc(hwnd: HWND, lparam: LPARAM) -> BOOL {
    let state = &mut *(lparam.0 as *mut WindowSearch);
    if !IsWindowVisible(hwnd).as_bool() {
        return BOOL(1);
    }
    let len = GetWindowTextLengthW(hwnd);
    if len <= 0 {
        return BOOL(1);
    }
    let mut buf = vec![0u16; len as usize + 1];
    let n = GetWindowTextW(hwnd, &mut buf);
    if n <= 0 {
        return BOOL(1);
    }
    let title = String::from_utf16_lossy(&buf[..n as usize]).to_lowercase();
    if title.contains(&state.needle_lower) {
        state.found = Some(hwnd);
        return BOOL(0);
    }
    BOOL(1)
}

/// Best-effort application-level jump for agents without a deep link:
/// find a visible top-level window whose title contains `needle`, restore it
/// and bring it to the foreground. Returns false when nothing matched.
pub fn focus_window_contains(needle: &str) -> bool {
    let mut search = WindowSearch { needle_lower: needle.to_lowercase(), found: None };
    unsafe {
        let _ = EnumWindows(Some(enum_window_proc), LPARAM(&mut search as *mut _ as isize));
    }
    let Some(hwnd) = search.found else { return false };
    unsafe {
        if IsIconic(hwnd).as_bool() {
            let _ = ShowWindow(hwnd, SW_RESTORE);
        }
        let _ = SetForegroundWindow(hwnd);
    }
    true
}

/// Toggle the current-user开机自启 entry (HKCU Run key). No admin rights needed.
pub fn set_startup(enabled: bool) -> bool {
    let exe = match std::env::current_exe() {
        Ok(p) => p.to_string_lossy().to_string(),
        Err(_) => return false,
    };
    let status = if enabled {
        Command::new("reg")
            .args([
                "add",
                r"HKCU\Software\Microsoft\Windows\CurrentVersion\Run",
                "/v",
                "WinIsland",
                "/t",
                "REG_SZ",
                "/d",
                &format!("\"{exe}\" --autostart"),
                "/f",
            ])
            .creation_flags(CREATE_NO_WINDOW)
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
    } else {
        match Command::new("reg")
            .args([
                "delete",
                r"HKCU\Software\Microsoft\Windows\CurrentVersion\Run",
                "/v",
                "WinIsland",
                "/f",
            ])
            .creation_flags(CREATE_NO_WINDOW)
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
        {
            Ok(_) => return true,
            Err(_) => return false,
        }
    };
    status.map(|s| s.success()).unwrap_or(false)
}

/// Whether the current-user Run entry exists (best-effort query).
pub fn get_startup_enabled() -> bool {
    Command::new("reg")
        .args([
            "query",
            r"HKCU\Software\Microsoft\Windows\CurrentVersion\Run",
            "/v",
            "WinIsland",
        ])
        .creation_flags(CREATE_NO_WINDOW)
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .map(|s| s.success())
        .unwrap_or(false)
}

/// True when the foreground window (of another process) covers its entire
/// monitor — a game, presentation, video or full-screen editor. The island
/// hides itself while that is the case. Desktop shell windows never count.
pub fn is_fullscreen_foreground(own_pid: u32) -> bool {
    unsafe {
        let foreground = GetForegroundWindow();
        if foreground.0.is_null() {
            return false;
        }
        let mut pid: u32 = 0;
        GetWindowThreadProcessId(foreground, Some(&mut pid));
        if pid == own_pid {
            return false;
        }
        let mut rect = std::mem::zeroed();
        if GetWindowRect(foreground, &mut rect).is_err() {
            return false;
        }
        let width = rect.right - rect.left;
        let height = rect.bottom - rect.top;
        if width <= 0 || height <= 0 {
            return false;
        }
        let monitor = MonitorFromWindow(foreground, MONITOR_DEFAULTTONEAREST);
        let mut info: MONITORINFO = std::mem::zeroed();
        info.cbSize = std::mem::size_of::<MONITORINFO>() as u32;
        if !GetMonitorInfoW(monitor, &mut info).as_bool() {
            return false;
        }
        let mon = info.rcMonitor;
        let covers = rect.left <= mon.left && rect.top <= mon.top && rect.right >= mon.right && rect.bottom >= mon.bottom;
        if !covers {
            return false;
        }
        let mut class_buf = [0u16; 64];
        let len = GetClassNameW(foreground, &mut class_buf);
        if len <= 0 {
            return true;
        }
        let class_name = String::from_utf16_lossy(&class_buf[..len as usize]);
        !matches!(class_name.as_str(), "Progman" | "WorkerW" | "Shell_TrayWnd" | "Shell_SecondaryTrayWnd")
    }
}
