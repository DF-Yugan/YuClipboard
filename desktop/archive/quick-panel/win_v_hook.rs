//! Archived optional Win+V takeover hook for the YSync Quick panel.

use std::sync::OnceLock;
use std::sync::atomic::{AtomicBool, Ordering};
use tauri::AppHandle;

static ENABLED: AtomicBool = AtomicBool::new(false);
static STARTED: AtomicBool = AtomicBool::new(false);
static COMBO_ACTIVE: AtomicBool = AtomicBool::new(false);
static V_DOWN: AtomicBool = AtomicBool::new(false);
static APP: OnceLock<AppHandle> = OnceLock::new();

pub fn set_enabled(app: &AppHandle, enabled: bool) {
    ENABLED.store(enabled, Ordering::Relaxed);
    if !enabled {
        COMBO_ACTIVE.store(false, Ordering::Relaxed);
        V_DOWN.store(false, Ordering::Relaxed);
    }
    if enabled {
        let _ = APP.set(app.clone());
        ensure_started();
    }
}

#[cfg(windows)]
fn ensure_started() {
    if STARTED.swap(true, Ordering::Relaxed) {
        return;
    }
    std::thread::spawn(|| {
        use windows::Win32::UI::WindowsAndMessaging::{
            DispatchMessageW, GetMessageW, SetWindowsHookExW, TranslateMessage, WH_KEYBOARD_LL,
        };
        let hook = unsafe { SetWindowsHookExW(WH_KEYBOARD_LL, Some(keyboard_proc), None, 0) };
        match hook {
            Ok(_) => crate::log("[win-v] optional takeover hook installed"),
            Err(error) => {
                STARTED.store(false, Ordering::Relaxed);
                crate::log(&format!("[win-v] hook failed: {error}"));
                return;
            }
        }
        let mut message = Default::default();
        unsafe {
            while GetMessageW(&mut message, None, 0, 0).0 > 0 {
                let _ = TranslateMessage(&message);
                DispatchMessageW(&message);
            }
        }
    });
}

#[cfg(not(windows))]
fn ensure_started() {}

#[cfg(windows)]
unsafe extern "system" fn keyboard_proc(
    code: i32,
    wparam: windows::Win32::Foundation::WPARAM,
    lparam: windows::Win32::Foundation::LPARAM,
) -> windows::Win32::Foundation::LRESULT {
    use windows::Win32::UI::Input::KeyboardAndMouse::{
        GetAsyncKeyState, VK_LWIN, VK_RWIN, VK_V,
    };
    use windows::Win32::UI::WindowsAndMessaging::{
        CallNextHookEx, HC_ACTION, KBDLLHOOKSTRUCT, WM_KEYDOWN, WM_KEYUP, WM_SYSKEYDOWN, WM_SYSKEYUP,
    };
    if code == HC_ACTION as i32 && ENABLED.load(Ordering::Relaxed) {
        let event = &*(lparam.0 as *const KBDLLHOOKSTRUCT);
        let vk = event.vkCode as u16;
        let win_down = (GetAsyncKeyState(VK_LWIN.0 as i32) as u16 & 0x8000) != 0
            || (GetAsyncKeyState(VK_RWIN.0 as i32) as u16 & 0x8000) != 0;
        if vk == VK_V.0 && win_down && matches!(wparam.0 as u32, WM_KEYDOWN | WM_SYSKEYDOWN) {
            COMBO_ACTIVE.store(true, Ordering::Relaxed);
            V_DOWN.store(true, Ordering::Relaxed);
            return windows::Win32::Foundation::LRESULT(1);
        }
        if vk == VK_V.0
            && COMBO_ACTIVE.load(Ordering::Relaxed)
            && matches!(wparam.0 as u32, WM_KEYUP | WM_SYSKEYUP)
        {
            V_DOWN.store(false, Ordering::Relaxed);
            if !win_down {
                COMBO_ACTIVE.store(false, Ordering::Relaxed);
                show_quick();
            }
            return windows::Win32::Foundation::LRESULT(1);
        }
        if matches!(vk, 0x5B | 0x5C)
            && COMBO_ACTIVE.load(Ordering::Relaxed)
            && !V_DOWN.load(Ordering::Relaxed)
            && matches!(wparam.0 as u32, WM_KEYUP | WM_SYSKEYUP)
        {
            COMBO_ACTIVE.store(false, Ordering::Relaxed);
            show_quick();
            return windows::Win32::Foundation::LRESULT(1);
        }
    }
    CallNextHookEx(None, code, wparam, lparam)
}

#[cfg(windows)]
fn show_quick() {
    if let Some(app) = APP.get() {
        let app = app.clone();
        let main_app = app.clone();
        let _ = app.run_on_main_thread(move || crate::quick_panel::show(&main_app));
    }
}
