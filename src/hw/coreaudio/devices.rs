use super::*;

impl Default for HwOptions {
    fn default() -> Self {
        Self {
            exclusive: false,
            period_frames: 1024,
            nperiods: 2,
            input_channels: 0,
            output_channels: 0,
            ignore_hwbuf: false,
            sync_mode: false,
            input_latency_frames: 0,
            output_latency_frames: 0,
        }
    }
}

pub(super) fn os_error(context: &str, status: OsStatus) -> String {
    format!("{context} failed with OSStatus {status}")
}

pub(super) fn property_address(selector: u32, scope: u32) -> AudioObjectPropertyAddress {
    AudioObjectPropertyAddress {
        m_selector: selector,
        m_scope: scope,
        m_element: K_AUDIO_OBJECT_PROPERTY_ELEMENT_MAIN,
    }
}

pub(super) fn get_property_data<T>(
    object: AudioObjectId,
    selector: u32,
    scope: u32,
    context: &str,
) -> Result<T, String> {
    let address = property_address(selector, scope);
    let mut size = size_of::<T>() as u32;
    // SAFETY: `T` is only instantiated for plain-old-data property payloads
    // (ints, f64s, structs of them, pointers) below, all valid when zeroed.
    let mut value = unsafe { std::mem::zeroed::<T>() };
    let status = unsafe {
        AudioObjectGetPropertyData(
            object,
            &address,
            0,
            ptr::null(),
            &mut size,
            (&mut value as *mut T).cast::<c_void>(),
        )
    };
    if status != 0 {
        return Err(os_error(context, status));
    }
    Ok(value)
}

pub(super) fn get_property_string(
    object: AudioObjectId,
    selector: u32,
    scope: u32,
    context: &str,
) -> Result<String, String> {
    let raw = get_property_data::<*const c_void>(object, selector, scope, context)?;
    if raw.is_null() {
        return Err(format!("{context} returned a null string"));
    }
    let length = unsafe { CFStringGetLength(raw) };
    let capacity =
        unsafe { CFStringGetMaximumSizeForEncoding(length, K_CF_STRING_ENCODING_UTF8) } + 1;
    let mut buffer = vec![0_u8; capacity.max(1) as usize];
    let converted = unsafe {
        CFStringGetCString(
            raw,
            buffer.as_mut_ptr().cast::<c_char>(),
            buffer.len() as isize,
            K_CF_STRING_ENCODING_UTF8,
        )
    };
    let text = if converted {
        let cstr = unsafe { CStr::from_ptr(buffer.as_ptr().cast::<c_char>()) };
        cstr.to_string_lossy().into_owned()
    } else {
        String::new()
    };
    unsafe {
        CFRelease(raw);
    }
    Ok(text)
}

pub(super) fn audio_device_ids() -> Vec<AudioDeviceId> {
    let address = property_address(
        K_AUDIO_HARDWARE_PROPERTY_DEVICES,
        K_AUDIO_OBJECT_PROPERTY_SCOPE_GLOBAL,
    );
    let mut size = 0_u32;
    let status = unsafe {
        AudioObjectGetPropertyDataSize(
            K_AUDIO_OBJECT_SYSTEM_OBJECT,
            &address,
            0,
            ptr::null(),
            &mut size,
        )
    };
    if status != 0 || size == 0 {
        return Vec::new();
    }
    let count = size as usize / size_of::<AudioDeviceId>();
    let mut ids = vec![0_u32; count];
    let mut used = size;
    let status = unsafe {
        AudioObjectGetPropertyData(
            K_AUDIO_OBJECT_SYSTEM_OBJECT,
            &address,
            0,
            ptr::null(),
            &mut used,
            ids.as_mut_ptr().cast::<c_void>(),
        )
    };
    if status != 0 {
        return Vec::new();
    }
    ids.truncate(used as usize / size_of::<AudioDeviceId>());
    ids
}

pub(super) fn device_uid(device: AudioDeviceId) -> Option<String> {
    get_property_string(
        device,
        K_AUDIO_DEVICE_PROPERTY_DEVICE_UID,
        K_AUDIO_OBJECT_PROPERTY_SCOPE_GLOBAL,
        "kAudioDevicePropertyDeviceUID",
    )
    .ok()
    .filter(|uid| !uid.is_empty())
}

pub(super) fn device_name(device: AudioDeviceId) -> Option<String> {
    get_property_string(
        device,
        K_AUDIO_OBJECT_PROPERTY_NAME,
        K_AUDIO_OBJECT_PROPERTY_SCOPE_GLOBAL,
        "kAudioObjectPropertyName",
    )
    .ok()
}

pub(super) fn device_stream_ids(device: AudioDeviceId) -> Vec<AudioObjectId> {
    let mut streams = device_stream_ids_for_scope(device, u32::from_be_bytes(*b"inpt"));
    streams.extend(device_stream_ids_for_scope(
        device,
        u32::from_be_bytes(*b"outp"),
    ));
    streams.sort_unstable();
    streams.dedup();
    streams
}

pub(super) fn device_stream_ids_for_scope(device: AudioDeviceId, scope: u32) -> Vec<AudioObjectId> {
    let address = property_address(K_AUDIO_DEVICE_PROPERTY_STREAMS, scope);
    let mut size = 0_u32;
    // SAFETY: pure size query on a device id returned by the HAL.
    let status =
        unsafe { AudioObjectGetPropertyDataSize(device, &address, 0, ptr::null(), &mut size) };
    if status != 0 || size == 0 {
        return Vec::new();
    }
    let count = size as usize / size_of::<AudioObjectId>();
    let mut ids = vec![0_u32; count];
    let mut used = size;
    // SAFETY: `ids` holds `count` u32s, matching the queried property size.
    let status = unsafe {
        AudioObjectGetPropertyData(
            device,
            &address,
            0,
            ptr::null(),
            &mut used,
            ids.as_mut_ptr().cast::<c_void>(),
        )
    };
    if status != 0 {
        return Vec::new();
    }
    ids.truncate(used as usize / size_of::<AudioObjectId>());
    ids
}

/// Channel count for one stream direction (0 = output, 1 = input per
/// kAudioStreamPropertyDirection).
pub(super) fn device_channel_count(device: AudioDeviceId, input: bool) -> usize {
    let wanted_direction = u32::from(input);
    device_stream_ids(device)
        .into_iter()
        .filter_map(|stream| {
            let direction = get_property_data::<u32>(
                stream,
                K_AUDIO_STREAM_PROPERTY_DIRECTION,
                K_AUDIO_OBJECT_PROPERTY_SCOPE_GLOBAL,
                "kAudioStreamPropertyDirection",
            )
            .ok()?;
            if direction != wanted_direction {
                return None;
            }
            let format = get_property_data::<AudioStreamBasicDescription>(
                stream,
                K_AUDIO_STREAM_PROPERTY_PHYSICAL_FORMAT,
                K_AUDIO_OBJECT_PROPERTY_SCOPE_GLOBAL,
                "kAudioStreamPropertyPhysicalFormat",
            )
            .ok()?;
            Some(format.m_channels_per_frame as usize)
        })
        .sum()
}

pub(super) fn device_u32_property(
    device: AudioDeviceId,
    selector: u32,
    context: &str,
) -> Option<u32> {
    get_property_data::<u32>(
        device,
        selector,
        K_AUDIO_OBJECT_PROPERTY_SCOPE_GLOBAL,
        context,
    )
    .ok()
}

pub(super) fn device_nominal_sample_rate(device: AudioDeviceId) -> Option<f64> {
    get_property_data::<f64>(
        device,
        K_AUDIO_DEVICE_PROPERTY_NOMINAL_SAMPLE_RATE,
        K_AUDIO_OBJECT_PROPERTY_SCOPE_GLOBAL,
        "kAudioDevicePropertyNominalSampleRate",
    )
    .ok()
}

/// Device latency contribution: device latency + safety offset (frames).
pub(super) fn device_latency_frames(device: AudioDeviceId) -> usize {
    let latency = device_u32_property(
        device,
        K_AUDIO_DEVICE_PROPERTY_LATENCY,
        "kAudioDevicePropertyLatency",
    )
    .unwrap_or(0) as usize;
    let safety = device_u32_property(
        device,
        K_AUDIO_DEVICE_PROPERTY_SAFETY_OFFSET,
        "kAudioDevicePropertySafetyOffset",
    )
    .unwrap_or(0) as usize;
    latency + safety
}

pub(super) fn device_buffer_frame_size_range(device: AudioDeviceId) -> Option<AudioValueRange> {
    get_property_data::<AudioValueRange>(
        device,
        K_AUDIO_DEVICE_PROPERTY_BUFFER_FRAME_SIZE_RANGE,
        K_AUDIO_OBJECT_PROPERTY_SCOPE_GLOBAL,
        "kAudioDevicePropertyBufferFrameSizeRange",
    )
    .ok()
}

pub(super) fn set_device_buffer_frame_size(device: AudioDeviceId, frames: u32) -> bool {
    let address = property_address(
        K_AUDIO_DEVICE_PROPERTY_BUFFER_FRAME_SIZE,
        K_AUDIO_OBJECT_PROPERTY_SCOPE_GLOBAL,
    );
    let status = unsafe {
        AudioObjectSetPropertyData(
            device,
            &address,
            0,
            ptr::null(),
            size_of::<u32>() as u32,
            (&frames as *const u32).cast::<c_void>(),
        )
    };
    status == 0
}

pub(super) fn actual_buffer_frame_size(device: AudioDeviceId) -> Option<u32> {
    device_u32_property(
        device,
        K_AUDIO_DEVICE_PROPERTY_BUFFER_FRAME_SIZE,
        "kAudioDevicePropertyBufferFrameSize",
    )
}

/// Set the device nominal sample rate via `AudioObjectSetPropertyData`.
/// Returns false (without failing the open) when the device rejects the
/// rate; callers warn and continue.
pub(super) fn set_device_nominal_sample_rate(device: AudioDeviceId, rate: f64) -> bool {
    let address = property_address(
        K_AUDIO_DEVICE_PROPERTY_NOMINAL_SAMPLE_RATE,
        K_AUDIO_OBJECT_PROPERTY_SCOPE_GLOBAL,
    );
    let status = unsafe {
        AudioObjectSetPropertyData(
            device,
            &address,
            0,
            ptr::null(),
            size_of::<f64>() as u32,
            (&rate as *const f64).cast::<c_void>(),
        )
    };
    status == 0
}

pub(super) fn default_device_id(selector: u32, context: &str) -> Result<AudioDeviceId, String> {
    let id = get_property_data::<AudioDeviceId>(
        K_AUDIO_OBJECT_SYSTEM_OBJECT,
        selector,
        K_AUDIO_OBJECT_PROPERTY_SCOPE_GLOBAL,
        context,
    )?;
    if id == 0 {
        return Err(format!("{context} returned no device"));
    }
    Ok(id)
}

/// Public audio device descriptor (mirrors the freebsd/oss discovery shape).
pub struct AudioDeviceDescriptor {
    pub id: String,
    pub label: String,
    pub supports_input: bool,
    pub supports_output: bool,
    pub sample_rates: Vec<i32>,
    /// Supported device buffer (period) frame range advertised by the
    /// device, `None` when the range is unknown or invalid.
    pub min_period_frames: Option<usize>,
    pub max_period_frames: Option<usize>,
}

pub(super) fn device_period_frame_bounds(device: AudioDeviceId) -> (Option<usize>, Option<usize>) {
    match device_buffer_frame_size_range(device) {
        Some(range) => device_period_frame_bounds_from_range(range.m_minimum, range.m_maximum),
        None => (None, None),
    }
}

/// Pure conversion of an `AudioValueRange` into validated period-frame
/// bounds: `None` when the device advertises an empty/invalid range.
pub(super) fn device_period_frame_bounds_from_range(
    m_minimum: f64,
    m_maximum: f64,
) -> (Option<usize>, Option<usize>) {
    let min = m_minimum.floor() as usize;
    let max = m_maximum.ceil() as usize;
    if min > 0 && max >= min {
        (Some(min), Some(max))
    } else {
        (None, None)
    }
}

pub fn discover_coreaudio_audio_devices() -> Vec<AudioDeviceDescriptor> {
    audio_device_ids()
        .into_iter()
        .filter_map(|id| {
            let uid = device_uid(id)?;
            let label = device_name(id).unwrap_or_else(|| uid.clone());
            let supports_input = device_channel_count(id, true) > 0;
            let supports_output = device_channel_count(id, false) > 0;
            let mut sample_rates: Vec<i32> = device_nominal_sample_rate(id)
                .map(|rate| rate.round() as i32)
                .into_iter()
                .filter(|rate| *rate > 0)
                .collect();
            sample_rates.sort_unstable();
            sample_rates.dedup();
            let (min_period_frames, max_period_frames) = device_period_frame_bounds(id);
            Some(AudioDeviceDescriptor {
                id: uid,
                label,
                supports_input,
                supports_output,
                sample_rates,
                min_period_frames,
                max_period_frames,
            })
        })
        .collect()
}

pub fn default_output_device_id() -> Option<String> {
    default_device_id(
        K_AUDIO_HARDWARE_PROPERTY_DEFAULT_OUTPUT_DEVICE,
        "kAudioHardwarePropertyDefaultOutputDevice",
    )
    .ok()
    .and_then(device_uid)
}

pub fn default_input_device_id() -> Option<String> {
    default_device_id(
        K_AUDIO_HARDWARE_PROPERTY_DEFAULT_INPUT_DEVICE,
        "kAudioHardwarePropertyDefaultInputDevice",
    )
    .ok()
    .and_then(device_uid)
}

pub(super) fn strip_coreaudio_prefix(device: &str) -> &str {
    device
        .strip_prefix(COREAUDIO_PREFIX)
        .unwrap_or(device)
        .trim()
}

pub(super) fn find_device_id_by_uid(uid: &str) -> Option<AudioDeviceId> {
    let requested = uid.trim();
    if requested.is_empty() {
        return None;
    }
    let requested_lc = requested.to_lowercase();
    let mut fuzzy = None;
    for id in audio_device_ids() {
        let Some(device_uid) = device_uid(id) else {
            continue;
        };
        if device_uid.eq_ignore_ascii_case(requested) {
            return Some(id);
        }
        if fuzzy.is_none() && device_uid.to_lowercase().contains(&requested_lc) {
            fuzzy = Some(id);
        }
    }
    fuzzy
}

pub(super) fn resolve_device_id(
    requested: &str,
    default_selector: u32,
    context: &str,
) -> Result<AudioDeviceId, String> {
    let requested = strip_coreaudio_prefix(requested);
    if requested.is_empty() || requested.eq_ignore_ascii_case("default") {
        return default_device_id(default_selector, context);
    }
    find_device_id_by_uid(requested)
        .ok_or_else(|| format!("No matching CoreAudio device for '{requested}'"))
}
