//! Archived YSync Quick panel controller. Not part of the main desktop build.

use std::sync::atomic::{AtomicIsize, Ordering};
use std::sync::Mutex;
use std::time::Duration;
use tauri::{AppHandle, Manager, WebviewUrl, WebviewWindowBuilder};

pub const QUICK: &str = "quick";
static RETURN_HWND: AtomicIsize = AtomicIsize::new(0);
static RETURN_FOCUS_HWND: AtomicIsize = AtomicIsize::new(0);
static PASTE_LOCK: Mutex<()> = Mutex::new(());

pub fn show(app: &AppHandle) {
    if let Some(window) = app.get_webview_window(QUICK) {
        if window.is_visible().unwrap_or(false) {
            dismiss_to_previous(app);
            return;
        }
        remember_foreground(app);
        prepare_no_activate(&window);
        let _ = window.show();
        show_no_activate(&window);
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
        .visible(false)
        .center()
        .build();
    match result {
        Ok(window) => {
            prepare_no_activate(&window);
            let _ = window.show();
            show_no_activate(&window);
        }
        Err(error) => {
            eprintln!("[quick] cannot create window: {error}");
            crate::log(&format!("[quick] cannot create window: {error}"));
        }
    }
}

pub fn hide(app: &AppHandle) {
    if let Some(window) = app.get_webview_window(QUICK) {
        let _ = window.hide();
    }
}

pub fn enable_keyboard(app: &AppHandle) -> Result<(), String> {
    let window = app
        .get_webview_window(QUICK)
        .ok_or_else(|| "Quick 面板尚未打开".to_string())?;
    allow_activate(&window)?;
    let _ = window.show();
    let _ = window.set_focus();
    focus_native_window(&window);
    Ok(())
}

#[cfg(windows)]
fn prepare_no_activate(window: &tauri::WebviewWindow) {
    let _ = window.set_focusable(false);
    set_no_activate_style(window, true);
}

#[cfg(not(windows))]
fn prepare_no_activate(_window: &tauri::WebviewWindow) {}

#[cfg(windows)]
fn allow_activate(window: &tauri::WebviewWindow) -> Result<(), String> {
    let _ = window.set_focusable(true);
    set_no_activate_style(window, false);
    Ok(())
}

#[cfg(not(windows))]
fn allow_activate(_window: &tauri::WebviewWindow) -> Result<(), String> {
    Ok(())
}

#[cfg(windows)]
fn set_no_activate_style(window: &tauri::WebviewWindow, no_activate: bool) {
    use windows::Win32::UI::WindowsAndMessaging::{
        GetWindowLongPtrW, SetWindowLongPtrW, GWL_EXSTYLE, WS_EX_NOACTIVATE,
    };
    let Ok(hwnd) = window.hwnd() else {
        return;
    };
    let hwnd = windows::Win32::Foundation::HWND(hwnd.0);
    unsafe {
        let style = GetWindowLongPtrW(hwnd, GWL_EXSTYLE);
        let style = if no_activate {
            style | WS_EX_NOACTIVATE.0 as isize
        } else {
            style & !(WS_EX_NOACTIVATE.0 as isize)
        };
        let _ = SetWindowLongPtrW(hwnd, GWL_EXSTYLE, style);
    }
}

#[cfg(windows)]
fn show_no_activate(window: &tauri::WebviewWindow) {
    use windows::Win32::UI::WindowsAndMessaging::{
        SetWindowPos, ShowWindow, HWND_TOPMOST, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE,
        SWP_SHOWWINDOW, SW_SHOWNA,
    };
    let Ok(hwnd) = window.hwnd() else {
        return;
    };
    let hwnd = windows::Win32::Foundation::HWND(hwnd.0);
    unsafe {
        let _ = ShowWindow(hwnd, SW_SHOWNA);
        let _ = SetWindowPos(
            hwnd,
            Some(HWND_TOPMOST),
            0,
            0,
            0,
            0,
            SWP_NOMOVE | SWP_NOSIZE | SWP_SHOWWINDOW | SWP_NOACTIVATE,
        );
    }
}

#[cfg(not(windows))]
fn show_no_activate(_window: &tauri::WebviewWindow) {}

#[cfg(windows)]
fn focus_native_window(window: &tauri::WebviewWindow) {
    use windows::Win32::UI::WindowsAndMessaging::SetForegroundWindow;
    if let Ok(hwnd) = window.hwnd() {
        unsafe {
            let _ = SetForegroundWindow(windows::Win32::Foundation::HWND(hwnd.0));
        }
    }
}

#[cfg(not(windows))]
fn focus_native_window(_window: &tauri::WebviewWindow) {}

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
            crate::log("[quick] clipboard action failed; target was not pasted");
            return;
        }
        wait_hidden(&app);
        std::thread::sleep(Duration::from_millis(250));
        focus_previous_and_paste();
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
        GetForegroundWindow, GetWindowThreadProcessId, IsWindow, IsWindowVisible,
    };
    let tracked = crate::window_tracker::last_active().filter(|hwnd| unsafe {
        IsWindow(Some(*hwnd)).as_bool() && IsWindowVisible(*hwnd).as_bool()
    });
    let foreground = unsafe { GetForegroundWindow() };
    let mut foreground_pid = 0u32;
    if !foreground.0.is_null() {
        unsafe {
            GetWindowThreadProcessId(foreground, Some(&mut foreground_pid));
        }
    }
    let current_pid = std::process::id();
    let hwnd = tracked
        .filter(|hwnd| {
            let mut pid = 0u32;
            unsafe {
                GetWindowThreadProcessId(*hwnd, Some(&mut pid));
            }
            pid != current_pid
        })
        .or_else(|| (foreground_pid != current_pid).then_some(foreground))
        .unwrap_or(foreground);
    if !hwnd.0.is_null() {
        RETURN_HWND.store(hwnd.0 as isize, Ordering::Relaxed);
        let focus = resolve_focus_window(hwnd);
        RETURN_FOCUS_HWND.store(
            focus.map_or(0, |focus| focus.0 as isize),
            Ordering::Relaxed,
        );
        crate::log(&format!(
            "[quick] remembered target={:?}, focus={:?}",
            window_caption(hwnd),
            focus.map(window_caption)
        ));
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
        let _ = focus_window(hwnd);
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
    let foreground_before = unsafe { GetForegroundWindow() };
    if foreground_before != hwnd && !focus_window(hwnd) {
        eprintln!("[quick] previous window did not regain focus");
        crate::log("[quick] previous window did not regain focus");
        return;
    }
    if foreground_before != hwnd {
        std::thread::sleep(Duration::from_millis(80));
        let stored = RETURN_FOCUS_HWND.load(Ordering::Relaxed);
        let stored_focus = (stored != 0)
            .then(|| windows::Win32::Foundation::HWND(stored as *mut core::ffi::c_void));
        let focus = resolve_focus_window(hwnd).or_else(|| {
            stored_focus.filter(|focus| unsafe {
                windows::Win32::UI::WindowsAndMessaging::IsWindow(Some(*focus)).as_bool()
            })
        });
        if let Some(focus) = focus {
            set_keyboard_focus(hwnd, focus);
        }
        std::thread::sleep(Duration::from_millis(80));
    } else {
        std::thread::sleep(Duration::from_millis(40));
    }
    let foreground = unsafe { GetForegroundWindow() };
    let actual_focus = resolve_focus_window(hwnd);
    eprintln!(
        "[quick] paste target={:?}, foreground={:?}, focus={:?}",
        window_caption(hwnd),
        window_caption(foreground),
        actual_focus.map(window_caption)
    );
    crate::log(&format!(
        "[quick] paste target={:?}, foreground={:?}, focus={:?} class={:?}",
        window_caption(hwnd),
        window_caption(foreground),
        actual_focus.map(window_caption),
        actual_focus.map(window_class)
    ));
    let (down, up) = send_paste();
    eprintln!("[quick] paste events sent down={down}, up={up}");
    crate::log(&format!("[quick] paste events sent down={down}, up={up}"));
}

#[cfg(windows)]
fn window_caption(hwnd: windows::Win32::Foundation::HWND) -> String {
    use windows::Win32::UI::WindowsAndMessaging::GetWindowTextW;
    let mut buf = [0u16; 256];
    let len = unsafe { GetWindowTextW(hwnd, &mut buf) };
    String::from_utf16_lossy(&buf[..len.max(0) as usize])
}

#[cfg(windows)]
fn window_class(hwnd: windows::Win32::Foundation::HWND) -> String {
    use windows::Win32::UI::WindowsAndMessaging::GetClassNameW;
    let mut buf = [0u16; 128];
    let len = unsafe { GetClassNameW(hwnd, &mut buf) };
    String::from_utf16_lossy(&buf[..len.max(0) as usize])
}

#[cfg(windows)]
fn resolve_focus_window(
    hwnd: windows::Win32::Foundation::HWND,
) -> Option<windows::Win32::Foundation::HWND> {
    use windows::core::BOOL;
    use windows::Win32::Foundation::LPARAM;
    use windows::Win32::UI::WindowsAndMessaging::{
        EnumChildWindows, GetGUIThreadInfo, GetWindowThreadProcessId, GUITHREADINFO,
    };

    unsafe extern "system" fn find_focus(
        child: windows::Win32::Foundation::HWND,
        lparam: LPARAM,
    ) -> BOOL {
        let search = &mut *(lparam.0 as *mut FocusSearch);
        if !search.focus.0.is_null() {
            return BOOL(1);
        }
        let thread = GetWindowThreadProcessId(child, None);
        if thread != 0 && !search.threads.contains(&thread) {
            search.threads.push(thread);
            if let Some(focus) = thread_focus(thread) {
                search.focus = focus;
            }
        }
        BOOL(1)
    }

    struct FocusSearch {
        focus: windows::Win32::Foundation::HWND,
        threads: Vec<u32>,
    }

    fn thread_focus(thread: u32) -> Option<windows::Win32::Foundation::HWND> {
        let mut info = GUITHREADINFO {
            cbSize: std::mem::size_of::<GUITHREADINFO>() as u32,
            ..Default::default()
        };
        unsafe {
            if GetGUIThreadInfo(thread, &mut info).is_ok() && !info.hwndFocus.0.is_null() {
                return Some(info.hwndFocus);
            }
        }
        None
    }

    let thread = unsafe { GetWindowThreadProcessId(hwnd, None) };
    if let Some(focus) = thread_focus(thread) {
        return Some(focus);
    }

    let mut search = FocusSearch {
        focus: windows::Win32::Foundation::HWND::default(),
        threads: vec![thread],
    };
    unsafe {
        let _ = EnumChildWindows(
            Some(hwnd),
            Some(find_focus),
            LPARAM((&mut search as *mut FocusSearch) as isize),
        );
    }
    (!search.focus.0.is_null()).then_some(search.focus)
}

#[cfg(windows)]
fn set_keyboard_focus(
    top_level: windows::Win32::Foundation::HWND,
    focus: windows::Win32::Foundation::HWND,
) {
    use windows::Win32::System::Threading::{AttachThreadInput, GetCurrentThreadId};
    use windows::Win32::UI::Input::KeyboardAndMouse::{SetActiveWindow, SetFocus};
    use windows::Win32::UI::WindowsAndMessaging::GetWindowThreadProcessId;

    let focus_thread = unsafe { GetWindowThreadProcessId(focus, None) };
    let current = unsafe { GetCurrentThreadId() };
    let attached = focus_thread != 0
        && current != focus_thread
        && unsafe { AttachThreadInput(current, focus_thread, true).as_bool() };
    unsafe {
        let _ = SetActiveWindow(top_level);
        let _ = SetFocus(Some(focus));
    }
    if attached {
        unsafe {
            let _ = AttachThreadInput(current, focus_thread, false);
        }
    }
}

#[cfg(windows)]
fn focus_window(hwnd: windows::Win32::Foundation::HWND) -> bool {
    use windows::Win32::System::Threading::AttachThreadInput;
    use windows::Win32::UI::WindowsAndMessaging::{
        BringWindowToTop, GetForegroundWindow, GetWindowThreadProcessId, SetForegroundWindow,
        ShowWindow, SW_RESTORE,
    };
    unsafe {
        let foreground = GetForegroundWindow();
        if foreground != hwnd {
            let foreground_thread = GetWindowThreadProcessId(foreground, None);
            let target_thread = GetWindowThreadProcessId(hwnd, None);
            if foreground_thread != 0
                && target_thread != 0
                && foreground_thread != target_thread
            {
                let _ = AttachThreadInput(foreground_thread, target_thread, true);
                let _ = SetForegroundWindow(hwnd);
                let _ = ShowWindow(hwnd, SW_RESTORE);
                let _ = BringWindowToTop(hwnd);
                let _ = AttachThreadInput(foreground_thread, target_thread, false);
            } else {
                let _ = SetForegroundWindow(hwnd);
                let _ = ShowWindow(hwnd, SW_RESTORE);
                let _ = BringWindowToTop(hwnd);
            }
        }
        for _ in 0..20 {
            if GetForegroundWindow() == hwnd {
                return true;
            }
            std::thread::sleep(Duration::from_millis(15));
        }
    }
    false
}

#[cfg(windows)]
fn send_paste() -> (u32, u32) {
    use windows::Win32::UI::Input::KeyboardAndMouse::{
        MapVirtualKeyW, SendInput, INPUT, INPUT_0, INPUT_KEYBOARD, KEYBDINPUT, KEYEVENTF_KEYUP,
        KEYEVENTF_SCANCODE, MAPVK_VK_TO_VSC, VIRTUAL_KEY, VK_CONTROL, VK_LWIN, VK_MENU, VK_RWIN,
        VK_SHIFT, VK_V,
    };
    unsafe {
        let release = [VK_LWIN, VK_RWIN, VK_MENU, VK_SHIFT, VK_CONTROL].map(|vk| INPUT {
            r#type: INPUT_KEYBOARD,
            Anonymous: INPUT_0 {
                ki: KEYBDINPUT {
                    wVk: vk,
                    dwFlags: KEYEVENTF_KEYUP,
                    ..Default::default()
                },
            },
        });
        let released = SendInput(&release, std::mem::size_of::<INPUT>() as i32);
        std::thread::sleep(Duration::from_millis(50));
        let scan_key = |vk: VIRTUAL_KEY, flags| INPUT {
            r#type: INPUT_KEYBOARD,
            Anonymous: INPUT_0 {
                ki: KEYBDINPUT {
                    wVk: VIRTUAL_KEY(0),
                    wScan: MapVirtualKeyW(vk.0 as u32, MAPVK_VK_TO_VSC) as u16,
                    dwFlags: flags,
                    ..Default::default()
                },
            },
        };
        let down = [
            scan_key(VK_CONTROL, KEYEVENTF_SCANCODE),
            scan_key(VK_V, KEYEVENTF_SCANCODE),
        ];
        let down_sent = SendInput(&down, std::mem::size_of::<INPUT>() as i32);
        std::thread::sleep(Duration::from_millis(50));
        let up = [
            scan_key(VK_V, KEYEVENTF_SCANCODE | KEYEVENTF_KEYUP),
            scan_key(VK_CONTROL, KEYEVENTF_SCANCODE | KEYEVENTF_KEYUP),
        ];
        let up_sent = SendInput(&up, std::mem::size_of::<INPUT>() as i32);
        crate::log(&format!(
            "[quick] modifier release events={released}, paste down={down_sent}, paste up={up_sent}"
        ));
        (down_sent, up_sent)
    }
}
