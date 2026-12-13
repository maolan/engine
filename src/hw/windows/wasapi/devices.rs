use super::*;

impl ComApartment {
    pub(super) fn new() -> Result<Self, String> {
        unsafe {
            CoInitializeEx(None, COINIT_MULTITHREADED)
                .ok()
                .map_err(|e| format!("Failed to initialize COM: {e}"))?;
        }
        Ok(Self)
    }
}

impl Drop for ComApartment {
    fn drop(&mut self) {
        unsafe {
            CoUninitialize();
        }
    }
}

pub(super) fn select_device(
    flow: windows::Win32::Media::Audio::EDataFlow,
    requested: &str,
) -> Result<IMMDevice, String> {
    let enumerator = unsafe {
        CoCreateInstance::<_, IMMDeviceEnumerator>(&MMDeviceEnumerator, None, CLSCTX_ALL)
            .map_err(|e| format!("Failed to create WASAPI device enumerator: {e}"))?
    };
    if requested.eq_ignore_ascii_case("default") || requested.is_empty() {
        return unsafe {
            enumerator
                .GetDefaultAudioEndpoint(flow, eConsole)
                .map_err(|e| format!("Failed to get default WASAPI device: {e}"))
        };
    }

    let devices = unsafe {
        enumerator
            .EnumAudioEndpoints(flow, DEVICE_STATE_ACTIVE)
            .map_err(|e| format!("Failed to enumerate WASAPI devices: {e}"))?
    };
    find_device_in_collection(&devices, requested)
        .ok_or_else(|| format!("No matching WASAPI device for '{requested}'"))
}

pub(super) fn find_device_in_collection(
    devices: &IMMDeviceCollection,
    requested: &str,
) -> Option<IMMDevice> {
    let requested_lc = requested.to_lowercase();
    let count = unsafe { devices.GetCount().ok()? };
    let mut fuzzy = None;
    for idx in 0..count {
        let device = unsafe { devices.Item(idx).ok()? };
        let id = device_id(&device).unwrap_or_default();
        let friendly = device_friendly_name(&device).unwrap_or_default();
        if id.eq_ignore_ascii_case(requested) || friendly.eq_ignore_ascii_case(requested) {
            return Some(device);
        }
        if fuzzy.is_none() {
            let id_lc = id.to_lowercase();
            let friendly_lc = friendly.to_lowercase();
            if id_lc.contains(&requested_lc)
                || friendly_lc.contains(&requested_lc)
                || requested_lc.contains(&friendly_lc)
            {
                fuzzy = Some(device);
            }
        }
    }
    fuzzy
}

pub(super) fn strip_wasapi_prefix(device: &str) -> &str {
    device.strip_prefix(WASAPI_PREFIX).unwrap_or(device).trim()
}

pub(super) fn device_id(device: &IMMDevice) -> Option<String> {
    let id = unsafe { device.GetId().ok()? };
    let value = pwstr_to_string(id);
    unsafe {
        CoTaskMemFree(Some(id.0.cast::<c_void>()));
    }
    Some(value)
}

pub(super) fn device_friendly_name(device: &IMMDevice) -> Option<String> {
    let store = unsafe { device.OpenPropertyStore(STGM_READ).ok()? };
    let mut value =
        unsafe { store.GetValue(&DEVPKEY_Device_FriendlyName as *const _ as *const _) }.ok()?;
    let variant = unsafe { &value.Anonymous.Anonymous };
    if variant.vt != VT_LPWSTR {
        unsafe {
            crate::report_error(
                PropVariantClear(&mut value),
                "Failed to clear WASAPI device property",
            );
        }
        return None;
    }
    let text = unsafe { pwstr_to_string(variant.Anonymous.pwszVal) };
    unsafe {
        crate::report_error(
            PropVariantClear(&mut value),
            "Failed to clear WASAPI device property",
        );
    }
    Some(text)
}

pub(super) fn pwstr_to_string(value: PWSTR) -> String {
    if value.is_null() {
        return String::new();
    }
    let mut len = 0usize;
    unsafe {
        while *value.0.add(len) != 0 {
            len += 1;
        }
        String::from_utf16_lossy(std::slice::from_raw_parts(value.0, len))
    }
}

pub fn list_midi_input_devices() -> Vec<String> {
    let Ok(midi_in) = MidiInput::new("maolan-midi-list-in") else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for (idx, port) in midi_in.ports().iter().enumerate() {
        if let Ok(name) = midi_in.port_name(port) {
            out.push(format!("{MIDI_IN_PREFIX}{idx}:{name}"));
        }
    }
    out
}

pub fn list_midi_output_devices() -> Vec<String> {
    let Ok(midi_out) = MidiOutput::new("maolan-midi-list-out") else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for (idx, port) in midi_out.ports().iter().enumerate() {
        if let Ok(name) = midi_out.port_name(port) {
            out.push(format!("{MIDI_OUT_PREFIX}{idx}:{name}"));
        }
    }
    out
}
