//! Remembers the last real application window before YSync panels take focus.

use std::sync::atomic::{AtomicIsize, Ordering};

#[cfg(windows)]
use windows::Win32::Foundation::HWND;

static LAST_ACTIVE: AtomicIsize = AtomicIsize::new(0);

pub fn start() {
    #[cfg(windows)]
    std::thread::spawn(|| unsafe {
        use windows::Win32::UI::Accessibility::SetWinEventHook;
        use windows::Win32::UI::WindowsAndMessaging::{
            DispatchMessageW, GetMessageW, TranslateMessage, EVENT_SYSTEM_FOREGROUND,
            WINEVENT_OUTOFCONTEXT,
        };
        let _hook = SetWinEventHook(
            EVENT_SYSTEM_FOREGROUND,
            EVENT_SYSTEM_FOREGROUND,
            None,
            Some(event_hook),
            0,
            0,
            WINEVENT_OUTOFCONTEXT,
        );
        let mut message = Default::default();
        while GetMessageW(&mut message, None, 0, 0).0 > 0 {
            let _ = TranslateMessage(&message);
            DispatchMessageW(&message);
        }
    });
}

#[cfg(windows)]
pub fn last_active() -> Option<HWND> {
    let raw = LAST_ACTIVE.load(Ordering::Relaxed);
    (raw != 0).then(|| HWND(raw as *mut core::ffi::c_void))
}

#[cfg(not(windows))]
pub fn last_active() -> Option<()> {
    None
}

#[cfg(windows)]
unsafe extern "system" fn event_hook(
    _hook: windows::Win32::UI::Accessibility::HWINEVENTHOOK,
    event: u32,
    hwnd: HWND,
    _object: i32,
    _child: i32,
    _thread: u32,
    _time: u32,
) {
    use windows::Win32::System::Threading::GetCurrentProcessId;
    use windows::Win32::UI::WindowsAndMessaging::{
        GetClassNameW, GetWindowThreadProcessId, IsWindowVisible, EVENT_SYSTEM_FOREGROUND,
    };
    if event != EVENT_SYSTEM_FOREGROUND || hwnd.0.is_null() || !IsWindowVisible(hwnd).as_bool() {
        return;
    }
    let mut pid = 0u32;
    GetWindowThreadProcessId(hwnd, Some(&mut pid));
    if pid == 0 || pid == GetCurrentProcessId() {
        return;
    }
    let mut class = [0u16; 128];
    let len = GetClassNameW(hwnd, &mut class);
    let class = String::from_utf16_lossy(&class[..len.max(0) as usize]);
    if matches!(
        class.as_str(),
        "Shell_TrayWnd"
            | "Shell_SecondaryTrayWnd"
            | "TrayNotifyWnd"
            | "NotifyIconOverflowWindow"
            | "TaskSwitcherWnd"
            | "XamlExplorerHostIslandWindow"
    ) {
        return;
    }
    LAST_ACTIVE.store(hwnd.0 as isize, Ordering::Relaxed);
}
