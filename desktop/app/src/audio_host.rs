//! Windows audio endpoint discovery and basic endpoint controls.
//!
//! This module deliberately stops at the device/control layer. Real-time audio
//! streaming, virtual audio drivers and routing sessions belong to a later
//! subsystem.

use serde_json::{json, Value};
use std::sync::atomic::{AtomicU64, Ordering};
use tauri::{AppHandle, Emitter};

#[cfg(windows)]
mod windows_impl {
    use super::*;
    use std::sync::{mpsc, Once};
    use std::thread;
    use std::time::{Duration, Instant};
    use windows::core::{PCWSTR, PWSTR};
    use windows::Win32::Devices::FunctionDiscovery::{
        PKEY_Device_DeviceDesc, PKEY_Device_FriendlyName,
    };
    use windows::Win32::Foundation::{PROPERTYKEY, RPC_E_CHANGED_MODE};
    use windows::Win32::Media::Audio::Endpoints::IAudioEndpointVolume;
    use windows::Win32::Media::Audio::{
        eCapture, eCommunications, eConsole, eMultimedia, eRender, EDataFlow, ERole,
        IMMDevice, IMMDeviceEnumerator, IMMNotificationClient, IMMNotificationClient_Impl,
        MMDeviceEnumerator, DEVICE_STATE, DEVICE_STATE_ACTIVE, DEVICE_STATE_DISABLED,
        DEVICE_STATE_NOTPRESENT, DEVICE_STATE_UNPLUGGED, DEVICE_STATEMASK_ALL,
    };
    use windows::Win32::System::Com::StructuredStorage::{
        PropVariantClear, PROPVARIANT,
    };
    use windows::Win32::System::Com::{
        CoCreateInstance, CoInitializeEx, CoTaskMemFree, CoUninitialize, CLSCTX_ALL,
        COINIT_MULTITHREADED, STGM_READ,
    };
    use windows::Win32::System::Variant::VT_LPWSTR;
    use windows::Win32::UI::Shell::PropertiesSystem::IPropertyStore;

    static REVISION: AtomicU64 = AtomicU64::new(1);
    static NOTIFICATIONS_STARTED: Once = Once::new();
    const POLICY_CONFIG_CLSID: windows::core::GUID =
        windows::core::GUID::from_u128(0x870af99c_171d_4f9e_af0d_e63df40c2bc9);
    // Windows' policy interface is not exported by the SDK, but its vtable is
    // stable on Windows 10/11. The first ten methods are intentionally unused.
    windows::core::imp::define_interface!(IPolicyConfig, IPolicyConfig_Vtbl, 0xf8679f50_850a_41cf_9c72_430f290290c8);
    windows::core::imp::interface_hierarchy!(IPolicyConfig, windows::core::IUnknown);

    #[repr(C)]
    pub struct IPolicyConfig_Vtbl {
        base__: windows::core::IUnknown_Vtbl,
        unused0: usize,
        unused1: usize,
        unused2: usize,
        unused3: usize,
        unused4: usize,
        unused5: usize,
        unused6: usize,
        unused7: usize,
        unused8: usize,
        unused9: usize,
        set_default_endpoint: unsafe extern "system" fn(
            *mut std::ffi::c_void,
            PCWSTR,
            ERole,
        ) -> windows::core::HRESULT,
    }

    impl IPolicyConfig {
        unsafe fn set_default(&self, id: PCWSTR, role: ERole) -> windows::core::Result<()> {
            unsafe {
                (windows::core::Interface::vtable(self).set_default_endpoint)(
                    windows::core::Interface::as_raw(self),
                    id,
                    role,
                )
                .ok()
            }
        }
    }

    pub(super) struct ComGuard {
        uninitialize: bool,
    }

    impl ComGuard {
        pub(super) fn new() -> Result<Self, String> {
            let hr = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) };
            if hr.is_ok() {
                Ok(Self { uninitialize: true })
            } else if hr == RPC_E_CHANGED_MODE {
                // Another initialized apartment is usable for these synchronous
                // Core Audio calls.
                Ok(Self { uninitialize: false })
            } else {
                Err(format!("AUDIO_WASAPI_ERROR: COM 初始化失败：{hr:?}"))
            }
        }
    }

    impl Drop for ComGuard {
        fn drop(&mut self) {
            if self.uninitialize {
                unsafe { CoUninitialize() };
            }
        }
    }

    pub(super) fn enumerator() -> Result<IMMDeviceEnumerator, String> {
        unsafe {
            CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL)
        }
        .map_err(|e| format!("AUDIO_WASAPI_ERROR: 无法创建音频设备枚举器：{e}"))
    }

    pub(super) unsafe fn take_pwstr(value: PWSTR) -> String {
        let out = unsafe { value.to_string() }.unwrap_or_default();
        unsafe { CoTaskMemFree(Some(value.0 as _)) };
        out
    }

    unsafe fn property_string(store: &IPropertyStore, key: &PROPERTYKEY) -> Option<String> {
        let mut value: PROPVARIANT = unsafe { store.GetValue(key).ok()? };
        let text = unsafe {
            let inner = &*value.Anonymous.Anonymous;
            if inner.vt == VT_LPWSTR {
                inner.Anonymous.pwszVal.to_string().ok()
            } else {
                None
            }
        };
        unsafe {
            let _ = PropVariantClear(&mut value);
        }
        text.filter(|s| !s.trim().is_empty())
    }

    fn state_name(state: u32) -> &'static str {
        if state & DEVICE_STATE_ACTIVE.0 != 0 {
            "active"
        } else if state & DEVICE_STATE_DISABLED.0 != 0 {
            "disabled"
        } else if state & DEVICE_STATE_UNPLUGGED.0 != 0 {
            "unplugged"
        } else if state & DEVICE_STATE_NOTPRESENT.0 != 0 {
            "notPresent"
        } else {
            "notPresent"
        }
    }

    fn is_virtual(name: &str, description: &str) -> bool {
        let text = format!("{name} {description}").to_ascii_lowercase();
        ["virtual", "vb-audio", "cable input", "cable output", "voicemeeter", "ysync"]
            .iter()
            .any(|needle| text.contains(needle))
    }

    pub(super) fn default_id(
        enumerator: &IMMDeviceEnumerator,
        flow: EDataFlow,
        role: ERole,
    ) -> Option<String> {
        unsafe { enumerator.GetDefaultAudioEndpoint(flow, role) }
            .ok()
            .and_then(|device| unsafe { device.GetId() }.ok())
            .map(|id| unsafe { take_pwstr(id) })
    }

    fn default_roles(
        id: &str,
        flow: EDataFlow,
        enumerator: &IMMDeviceEnumerator,
    ) -> Vec<&'static str> {
        let roles = [
            (eConsole, "console"),
            (eMultimedia, "multimedia"),
            (eCommunications, "communications"),
        ];
        roles
            .into_iter()
            .filter_map(|(role, label)| (default_id(enumerator, flow, role)?.as_str() == id).then_some(label))
            .collect()
    }

    fn device_value(device: &IMMDevice, flow: EDataFlow, kind: &str, enumerator: &IMMDeviceEnumerator) -> Option<Value> {
        let id = unsafe { device.GetId() }.ok().map(|p| unsafe { take_pwstr(p) })?;
        let (name, description) = unsafe {
            let store = device.OpenPropertyStore(STGM_READ).ok()?;
            let name = property_string(&store, &PKEY_Device_FriendlyName).unwrap_or_else(|| id.clone());
            let description = property_string(&store, &PKEY_Device_DeviceDesc).unwrap_or_default();
            (name, description)
        };
        let (state, volume_percent, muted, channels, volume_supported) =
            unsafe {
                let state = device.GetState().map(|s| s.0).unwrap_or(0);
                match device.Activate::<IAudioEndpointVolume>(CLSCTX_ALL, None) {
                    Ok(volume) => {
                        let pct = volume
                            .GetMasterVolumeLevelScalar()
                            .map(|v| (v.clamp(0.0, 1.0) * 100.0).round() as u32)
                            .unwrap_or(0);
                        let muted = volume.GetMute().map(|v| v.as_bool()).unwrap_or(false);
                        let channels = volume.GetChannelCount().unwrap_or(0);
                        (state, pct, muted, channels, true)
                    }
                    Err(_) => (state, 0, false, 0, false),
                }
            };
        Some(json!({
            "id": id,
            "name": name,
            "description": description,
            "kind": kind,
            "state": state_name(state),
            "defaultRoles": default_roles(&id, flow, enumerator),
            "volumePercent": volume_percent,
            "muted": muted,
            "volumeSupported": volume_supported,
            "muteSupported": volume_supported,
            "channels": channels,
            "isVirtual": is_virtual(&name, &description),
        }))
    }

    pub fn status() -> Result<Value, String> {
        let _com = ComGuard::new()?;
        let enumerator = enumerator()?;
        let mut devices = Vec::new();
        for (flow, kind) in [(eRender, "output"), (eCapture, "input")] {
            let collection = unsafe {
                enumerator.EnumAudioEndpoints(flow, DEVICE_STATE(DEVICE_STATEMASK_ALL))
            }
            .map_err(|e| format!("AUDIO_WASAPI_ERROR: 枚举音频设备失败：{e}"))?;
            let count = unsafe { collection.GetCount() }
                .map_err(|e| format!("AUDIO_WASAPI_ERROR: 读取设备数量失败：{e}"))?;
            for index in 0..count {
                if let Ok(device) = unsafe { collection.Item(index) } {
                    if let Some(value) = device_value(&device, flow, kind, &enumerator) {
                        devices.push(value);
                    }
                }
            }
        }
        let revision = REVISION.fetch_add(1, Ordering::Relaxed);
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_millis() as u64)
            .unwrap_or(0);
        Ok(json!({
            "supported": true,
            "platform": "windows",
            "backend": "wasapi",
            "revision": revision,
            "updatedAtMs": now,
            "capabilities": {
                "enumerateOutput": true,
                "enumerateInput": true,
                "setDefault": true,
                "setVolume": true,
                "setMute": true,
                "realtimeStream": false,
                "virtualDevice": false
            },
            "devices": devices,
            "error": Value::Null
        }))
    }

    #[windows::core::implement(IMMNotificationClient)]
    struct AudioNotificationClient {
        signals: mpsc::Sender<()>,
    }

    impl AudioNotificationClient {
        fn changed(&self) {
            let _ = self.signals.send(());
        }
    }

    impl IMMNotificationClient_Impl for AudioNotificationClient_Impl {
        fn OnDeviceStateChanged(&self, _: &PCWSTR, _: DEVICE_STATE) -> windows::core::Result<()> {
            self.changed();
            Ok(())
        }

        fn OnDeviceAdded(&self, _: &PCWSTR) -> windows::core::Result<()> {
            self.changed();
            Ok(())
        }

        fn OnDeviceRemoved(&self, _: &PCWSTR) -> windows::core::Result<()> {
            self.changed();
            Ok(())
        }

        fn OnDefaultDeviceChanged(
            &self,
            _: EDataFlow,
            _: ERole,
            _: &PCWSTR,
        ) -> windows::core::Result<()> {
            self.changed();
            Ok(())
        }

        fn OnPropertyValueChanged(
            &self,
            _: &PCWSTR,
            _: &PROPERTYKEY,
        ) -> windows::core::Result<()> {
            self.changed();
            Ok(())
        }
    }

    fn refresh_and_emit(emit: impl FnOnce(Value)) -> Result<(), String> {
        let status = status()?;
        emit(status);
        Ok(())
    }

    fn notification_worker(app: AppHandle, signals: mpsc::Receiver<()>) {
        while signals.recv().is_ok() {
            // Coalesce the burst generated by one endpoint/default transition.
            // A hard deadline guarantees a final snapshot even during a sustained
            // stream of property-change callbacks.
            let deadline = Instant::now() + Duration::from_millis(500);
            loop {
                let remaining = deadline.saturating_duration_since(Instant::now());
                if remaining.is_zero() {
                    break;
                }
                let wait = if remaining < Duration::from_millis(100) {
                    remaining
                } else {
                    Duration::from_millis(100)
                };
                match signals.recv_timeout(wait) {
                    Ok(()) => {}
                    Err(mpsc::RecvTimeoutError::Timeout) => break,
                    Err(mpsc::RecvTimeoutError::Disconnected) => return,
                }
            }
            if let Err(error) = refresh_and_emit(|status| {
                let _ = app.emit("audioState", status);
            }) {
                eprintln!("[audio] endpoint notification refresh failed: {error}");
            }
        }
    }

    fn register_notifications(signals: mpsc::Sender<()>) -> Result<(), String> {
        let _com = ComGuard::new()?;
        let enumerator = enumerator()?;
        let callback: IMMNotificationClient = AudioNotificationClient { signals }.into();
        unsafe { enumerator.RegisterEndpointNotificationCallback(&callback) }
            .map_err(|e| format!("AUDIO_WASAPI_ERROR: 注册音频通知失败：{e}"))?;
        // Registration does not retain this callback. Keep both COM interfaces on
        // this process-lifetime MTA thread.
        loop {
            thread::park();
        }
    }

    pub fn start_notifications(app: AppHandle) {
        NOTIFICATIONS_STARTED.call_once(|| {
            let (signals, receiver) = mpsc::channel();
            if let Err(error) = thread::Builder::new()
                .name("ysync-audio-events".into())
                .spawn(move || {
                    if let Err(error) = register_notifications(signals) {
                        eprintln!("[audio] {error}");
                    }
                })
            {
                eprintln!("[audio] cannot start endpoint notification thread: {error}");
                return;
            }
            if let Err(error) = thread::Builder::new()
                .name("ysync-audio-state".into())
                .spawn(move || notification_worker(app, receiver))
            {
                eprintln!("[audio] cannot start endpoint state worker: {error}");
            }
        });
    }

    fn find_flow(enumerator: &IMMDeviceEnumerator, id: &str) -> Result<EDataFlow, String> {
        for flow in [eRender, eCapture] {
            let collection = unsafe {
                enumerator.EnumAudioEndpoints(flow, DEVICE_STATE(DEVICE_STATEMASK_ALL))
            }
            .map_err(|e| format!("AUDIO_WASAPI_ERROR: {e}"))?;
            let count = unsafe { collection.GetCount() }.unwrap_or(0);
            for index in 0..count {
                let Ok(device) = (unsafe { collection.Item(index) }) else { continue };
                let Ok(device_id) = (unsafe { device.GetId() }) else { continue };
                let current = unsafe { take_pwstr(device_id) };
                if current == id {
                    return Ok(flow);
                }
            }
        }
        Err("AUDIO_DEVICE_NOT_FOUND: 设备不存在或已移除".into())
    }

    pub(super) fn set_default(id: &str, role: &str) -> Result<(), String> {
        let enumerator = enumerator()?;
        let flow = find_flow(&enumerator, id)?;
        let roles: Vec<ERole> = match role {
            "console" => vec![eConsole],
            "multimedia" => vec![eMultimedia],
            "communications" => vec![eCommunications],
            "all" => vec![eConsole, eMultimedia, eCommunications],
            _ => return Err("AUDIO_INVALID_VALUE: 无效的默认角色".into()),
        };
        let policy: IPolicyConfig = unsafe {
            CoCreateInstance(&POLICY_CONFIG_CLSID, None, CLSCTX_ALL)
        }
        .map_err(|e| format!("AUDIO_SET_DEFAULT_FAILED: {e}"))?;
        let wide: Vec<u16> = id.encode_utf16().chain(std::iter::once(0)).collect();
        for role in roles {
            unsafe { policy.set_default(PCWSTR(wide.as_ptr()), role) }
                .map_err(|e| format!("AUDIO_SET_DEFAULT_FAILED: {e}"))?;
        }
        let _ = flow;
        Ok(())
    }

    fn device(id: &str) -> Result<IMMDevice, String> {
        let enumerator = enumerator()?;
        let wide: Vec<u16> = id.encode_utf16().chain(std::iter::once(0)).collect();
        unsafe { enumerator.GetDevice(PCWSTR(wide.as_ptr())) }
            .map_err(|_| "AUDIO_DEVICE_NOT_FOUND: 设备不存在或已移除".to_string())
    }

    fn set_volume(id: &str, percent: i64) -> Result<(), String> {
        if !(0..=100).contains(&percent) {
            return Err("AUDIO_INVALID_VALUE: 音量必须是 0 到 100".into());
        }
        let device = device(id)?;
        let volume: IAudioEndpointVolume = unsafe { device.Activate(CLSCTX_ALL, None) }
            .map_err(|e| format!("AUDIO_SET_VOLUME_FAILED: {e}"))?;
        unsafe {
            volume.SetMasterVolumeLevelScalar(percent as f32 / 100.0, std::ptr::null())
        }
        .map_err(|e| format!("AUDIO_SET_VOLUME_FAILED: {e}"))
    }

    fn set_mute(id: &str, muted: bool) -> Result<(), String> {
        let device = device(id)?;
        let volume: IAudioEndpointVolume = unsafe { device.Activate(CLSCTX_ALL, None) }
            .map_err(|e| format!("AUDIO_SET_MUTE_FAILED: {e}"))?;
        unsafe { volume.SetMute(muted, std::ptr::null()) }
            .map_err(|e| format!("AUDIO_SET_MUTE_FAILED: {e}"))
    }

    pub fn apply(request: &Value) -> Result<(), String> {
        let _com = ComGuard::new()?;
        let op = request.get("op").and_then(Value::as_str)
            .ok_or_else(|| "AUDIO_INVALID_VALUE: 缺少 op".to_string())?;
        let id = request.get("deviceId").and_then(Value::as_str)
            .ok_or_else(|| "AUDIO_INVALID_VALUE: 缺少 deviceId".to_string())?;
        match op {
            "setDefault" => {
                let role = request.get("role").and_then(Value::as_str).unwrap_or("all");
                set_default(id, role)
            }
            "setVolume" => {
                let percent = request.get("volumePercent").and_then(Value::as_i64)
                    .ok_or_else(|| "AUDIO_INVALID_VALUE: 缺少 volumePercent".to_string())?;
                set_volume(id, percent)
            }
            "setMute" => {
                let muted = request.get("muted").and_then(Value::as_bool)
                    .ok_or_else(|| "AUDIO_INVALID_VALUE: 缺少 muted".to_string())?;
                set_mute(id, muted)
            }
            _ => Err("AUDIO_INVALID_VALUE: 不支持的 op".into()),
        }
    }

    #[cfg(test)]
    mod tests {
        use super::*;
        use std::sync::atomic::AtomicBool;

        #[test]
        fn endpoint_callback_signals_the_refresh_worker() {
            let _com = ComGuard::new().expect("COM");
            let (signals, receiver) = mpsc::channel();
            let callback: IMMNotificationClient = AudioNotificationClient { signals }.into();
            unsafe { callback.OnDeviceAdded(PCWSTR::null()) }.expect("callback");
            receiver
                .recv_timeout(Duration::from_secs(1))
                .expect("notification signal");
        }

        #[test]
        fn notification_client_registers_with_core_audio() {
            let _com = ComGuard::new().expect("COM");
            let enumerator = enumerator().expect("enumerator");
            let (signals, _receiver) = mpsc::channel();
            let callback: IMMNotificationClient = AudioNotificationClient { signals }.into();
            unsafe { enumerator.RegisterEndpointNotificationCallback(&callback) }
                .expect("register callback");
            unsafe { enumerator.UnregisterEndpointNotificationCallback(&callback) }
                .expect("unregister callback");
        }

        #[test]
        fn notification_refresh_generates_and_emits_a_full_status() {
            let emitted = std::sync::Arc::new(AtomicBool::new(false));
            let observed = emitted.clone();
            refresh_and_emit(move |status| {
                assert_eq!(status["supported"], true);
                assert!(status["devices"].is_array());
                observed.store(true, Ordering::SeqCst);
            })
            .expect("refresh status");
            assert!(emitted.load(Ordering::SeqCst));
        }
    }
}

#[tauri::command]
pub fn audio_status(app: AppHandle) -> Result<Value, String> {
    #[cfg(windows)]
    {
        windows_impl::start_notifications(app);
        return windows_impl::status();
    }
    #[cfg(not(windows))]
    {
        let _ = app;
        Err("AUDIO_UNSUPPORTED_PLATFORM: 当前系统不支持音频设备控制".into())
    }
}

#[tauri::command]
pub fn audio_set(app: AppHandle, request: Value) -> Result<Value, String> {
    #[cfg(windows)]
    {
        windows_impl::apply(&request)?;
        let status = windows_impl::status()?;
        let _ = app.emit("audioState", status.clone());
        return Ok(status);
    }
    #[cfg(not(windows))]
    {
        let _ = (app, request);
        Err("AUDIO_UNSUPPORTED_PLATFORM: 当前系统不支持音频设备控制".into())
    }
}

#[cfg(all(test, windows))]
mod tests {
    use super::*;

    #[test]
    fn audio_status_reads_real_wasapi_endpoints() {
        let status = windows_impl::status().expect("audio status");
        assert_eq!(status["supported"], true);
        assert_eq!(status["backend"], "wasapi");
        assert_eq!(status["capabilities"]["realtimeStream"], false);
        assert_eq!(status["devices"].is_array(), true);
    }

    #[test]
    fn setting_the_current_default_is_supported() {
        let _com = windows_impl::ComGuard::new().expect("COM");
        let enumerator = windows_impl::enumerator().expect("enumerator");
        let device = unsafe {
            enumerator.GetDefaultAudioEndpoint(
                windows::Win32::Media::Audio::eRender,
                windows::Win32::Media::Audio::eMultimedia,
            )
        }
        .expect("default output");
        let id = unsafe { device.GetId() }.expect("default output id");
        let id = unsafe { windows_impl::take_pwstr(id) };
        windows_impl::set_default(&id, "multimedia").expect("set current default");
        let after = windows_impl::default_id(
            &enumerator,
            windows::Win32::Media::Audio::eRender,
            windows::Win32::Media::Audio::eMultimedia,
        )
        .expect("default output after set");
        assert_eq!(after, id);
    }
}
