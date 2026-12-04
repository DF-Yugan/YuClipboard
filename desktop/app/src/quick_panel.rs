use std::sync::atomic::{AtomicIsize, AtomicU64, Ordering};
use std::sync::Mutex;
use std::time::Duration;
use tauri::{AppHandle, Manager, WebviewUrl, WebviewWindowBuilder};

pub const QUICK: &str = "quick";
static RETURN_HWND: AtomicIsize = AtomicIsize::new(0);
static RETURN_FOCUS_HWND: AtomicIsize = AtomicIsize::new(0);
static WINDOW_GENERATION: AtomicU64 = AtomicU64::new(1);
static PASTE_LOCK: Mutex<()> = Mutex::new(());

pub fn show(app: &AppHandle) {
    if let Some(window) = app.get_webview_window(QUICK) {
        if window.is_visible().unwrap_or(false) {
            dismiss_to_previous(app);
            return;
        }
        WINDOW_GENERATION.fetch_add(1, Ordering::Relaxed);
        remember_foreground(app);
        let _ = window.show();
        let _ = window.set_focus();
        return;
    }

    remember_foreground(app);
    let result = WebviewWindowBuilder::new(app, QUICK, WebviewUrl::App("quick.html".into()))
        .title("YSync Quick")
        .inner_size(430.0, 560.0)
        .min_inner_size(340.0, 400.0)
        .decorations(false)
        .shadow(true)
        .always_on_top(true)
        .skip_taskbar(true)
        .center()
        .build();
    if let Err(error) = result {
        eprintln!("[quick] cannot create window: {error}");
    }
}

pub fn hide(app: &AppHandle) {
    if let Some(window) = app.get_webview_window(QUICK) {
        let _ = window.hide();
        schedule_release(app);
    }
}

fn schedule_release(app: &AppHandle) {
    let generation = WINDOW_GENERATION.fetch_add(1, Ordering::Relaxed) + 1;
    let app = app.clone();
    std::thread::spawn(move || {
        std::thread::sleep(Duration::from_secs(15));
        if WINDOW_GENERATION.load(Ordering::Relaxed) != generation {
            return;
        }
        if let Some(window) = app.get_webview_window(QUICK) {
            if !window.is_visible().unwrap_or(false) {
                let _ = window.destroy();
                eprintln!("[quick] released idle WebView");
            }
        }
    });
}

pub fn dismiss_to_previous(app: &AppHandle) {
    let app = app.clone();
    hide(&app);
    std::thread::spawn(move || {
        wait_hidden(&app);
        focus_previous();
    });
}

pub fn paste_into_previous_after(
    app: &AppHandle,
    action: impl FnOnce() -> bool + Send + 'static,
) {
    let app = app.clone();
    hide(&app);
    std::thread::spawn(move || {
        let _guard = PASTE_LOCK.lock().unwrap();
        if !action() {
            eprintln!("[quick] clipboard action failed; target was not pasted");
            return;
        }
        wait_hidden(&app);
        let app = app.clone();
        if let Err(error) = app.run_on_main_thread(move || focus_previous_and_paste()) {
            eprintln!("[quick] cannot queue paste on UI thread: {error}");
        }
    });
}

fn wait_hidden(app: &AppHandle) {
    for _ in 0..40 {
        let visible = app
            .get_webview_window(QUICK)
            .and_then(|window| window.is_visible().ok())
            .unwrap_or(false);
        if !visible {
            return;
        }
        std::thread::sleep(Duration::from_millis(15));
    }
}

#[cfg(windows)]
fn remember_foreground(_app: &AppHandle) {
    use windows::Win32::UI::WindowsAndMessaging::{
        GetForegroundWindow, GetGUIThreadInfo, GetWindowThreadProcessId, IsWindow, IsWindowVisible,
        GUITHREADINFO,
    };
    let tracked = crate::window_tracker::last_active().filter(|hwnd| unsafe {
        IsWindow(Some(*hwnd)).as_bool() && IsWindowVisible(*hwnd).as_bool()
    });
    let hwnd = tracked.unwrap_or_else(|| unsafe { GetForegroundWindow() });
    if !hwnd.0.is_null() {
        RETURN_HWND.store(hwnd.0 as isize, Ordering::Relaxed);
        let thread = unsafe { GetWindowThreadProcessId(hwnd, None) };
        let mut info = GUITHREADINFO {
            cbSize: std::mem::size_of::<GUITHREADINFO>() as u32,
            ..Default::default()
        };
        if unsafe { GetGUIThreadInfo(thread, &mut info) }.is_ok() && !info.hwndFocus.0.is_null() {
            RETURN_FOCUS_HWND.store(info.hwndFocus.0 as isize, Ordering::Relaxed);
            eprintln!(
                "[quick] remembered target={:?}, focus={:?}",
                window_caption(hwnd),
                window_caption(info.hwndFocus)
            );
        } else {
            RETURN_FOCUS_HWND.store(hwnd.0 as isize, Ordering::Relaxed);
            eprintln!(
                "[quick] remembered target={:?}, focus fell back to top-level",
                window_caption(hwnd)
            );
        }
    }
}

#[cfg(not(windows))]
fn remember_foreground(_app: &AppHandle) {}

#[cfg(not(windows))]
fn focus_previous() {}

#[cfg(not(windows))]
fn focus_previous_and_paste() {}

#[cfg(windows)]
fn focus_previous() {
    let raw = RETURN_HWND.load(Ordering::Relaxed);
    if raw != 0 {
        let hwnd = windows::Win32::Foundation::HWND(raw as *mut core::ffi::c_void);
        if let Some(thread) = focus_window(hwnd) {
            detach_input(thread);
        }
    }
}

#[cfg(windows)]
fn focus_previous_and_paste() {
    use windows::Win32::UI::WindowsAndMessaging::GetForegroundWindow;
    let raw = RETURN_HWND.load(Ordering::Relaxed);
    if raw == 0 {
        return;
    }
    let hwnd = windows::Win32::Foundation::HWND(raw as *mut core::ffi::c_void);
    if let Some(thread) = focus_window(hwnd) {
        std::thread::sleep(Duration::from_millis(220));
        let foreground = unsafe { GetForegroundWindow() };
        let focus_raw = RETURN_FOCUS_HWND.load(Ordering::Relaxed);
        let focus = windows::Win32::Foundation::HWND(focus_raw as *mut core::ffi::c_void);
        eprintln!(
            "[quick] paste target={:?}, foreground={:?}, focus={:?}",
            window_caption(hwnd),
            window_caption(foreground),
            window_caption(focus)
        );
        let sent = send_paste();
        eprintln!("[quick] focus restored, paste events sent={sent}");
        detach_input(thread);
    } else {
        eprintln!("[quick] previous window did not regain focus");
    }
}

#[cfg(windows)]
fn window_caption(hwnd: windows::Win32::Foundation::HWND) -> String {
    use windows::Win32::UI::WindowsAndMessaging::GetWindowTextW;
    let mut buf = [0u16; 256];
    let len = unsafe { GetWindowTextW(hwnd, &mut buf) };
    String::from_utf16_lossy(&buf[..len.max(0) as usize])
}

#[cfg(windows)]
fn focus_window(hwnd: windows::Win32::Foundation::HWND) -> Option<u32> {
    use windows::Win32::System::Threading::{AttachThreadInput, GetCurrentThreadId};
    use windows::Win32::UI::Input::KeyboardAndMouse::SetFocus;
    use windows::Win32::UI::WindowsAndMessaging::{
        GetForegroundWindow, GetGUIThreadInfo, GetWindowThreadProcessId, SetForegroundWindow,
        ShowWindowAsync, GUITHREADINFO, SW_RESTORE,
    };
    let thread = unsafe { GetWindowThreadProcessId(hwnd, None) };
    let current = unsafe { GetCurrentThreadId() };
    unsafe {
        let _ = AttachThreadInput(current, thread, true);
        let _ = ShowWindowAsync(hwnd, SW_RESTORE);
        for _ in 0..50 {
            let _ = SetForegroundWindow(hwnd);
            if GetForegroundWindow() == hwnd {
                let mut info = GUITHREADINFO {
                    cbSize: std::mem::size_of::<GUITHREADINFO>() as u32,
                    ..Default::default()
                };
                let current_focus = if GetGUIThreadInfo(thread, &mut info).is_ok()
                    && !info.hwndFocus.0.is_null()
                {
                    info.hwndFocus
                } else {
                    let raw_focus = RETURN_FOCUS_HWND.load(Ordering::Relaxed);
                    if raw_focus == 0 {
                        hwnd
                    } else {
                        windows::Win32::Foundation::HWND(raw_focus as *mut core::ffi::c_void)
                    }
                };
                let focus = current_focus;
                let _ = SetFocus(Some(focus));
                return Some(thread);
            }
            std::thread::sleep(Duration::from_millis(20));
        }
    }
    detach_input(thread);
    None
}

#[cfg(windows)]
fn detach_input(target_thread: u32) {
    use windows::Win32::System::Threading::{AttachThreadInput, GetCurrentThreadId};
    if target_thread != 0 {
        unsafe {
            let _ = AttachThreadInput(GetCurrentThreadId(), target_thread, false);
        }
    }
}

#[cfg(windows)]
fn send_paste() -> u32 {
    use windows::Win32::UI::Input::KeyboardAndMouse::{
        keybd_event, KEYBD_EVENT_FLAGS, VK_LCONTROL, VK_V,
    };
    unsafe {
        keybd_event(VK_LCONTROL.0 as u8, 0, KEYBD_EVENT_FLAGS(0), 0);
    }
    std::thread::sleep(Duration::from_millis(8));
    unsafe {
        keybd_event(VK_V.0 as u8, 0, KEYBD_EVENT_FLAGS(0), 0);
    }
    std::thread::sleep(Duration::from_millis(30));
    unsafe {
        keybd_event(VK_V.0 as u8, 0, KEYBD_EVENT_FLAGS(2), 0);
    }
    std::thread::sleep(Duration::from_millis(8));
    unsafe {
        keybd_event(VK_LCONTROL.0 as u8, 0, KEYBD_EVENT_FLAGS(2), 0);
    }
    4
}
