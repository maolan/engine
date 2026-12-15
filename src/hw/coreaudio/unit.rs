use super::*;

pub(super) fn create_hal_output_unit() -> Result<AudioUnitRef, String> {
    let desc = AudioComponentDescription {
        component_type: K_AUDIO_UNIT_TYPE_OUTPUT,
        component_sub_type: K_AUDIO_UNIT_SUBTYPE_HAL_OUTPUT,
        component_manufacturer: K_AUDIO_UNIT_MANUFACTURER_APPLE,
        component_flags: 0,
        component_flags_mask: 0,
    };
    // SAFETY: `desc` is a plain value struct; a null in-component starts the
    // search. The returned component (if any) is borrowed from the system.
    let component = unsafe { AudioComponentFindNext(ptr::null_mut(), &desc) };
    if component.is_null() {
        return Err("HALOutput AudioComponent not found".to_string());
    }
    let mut unit: AudioUnitRef = ptr::null_mut();
    // SAFETY: `unit` outlives the call and is written only by the callee.
    let status = unsafe { AudioComponentInstanceNew(component, &mut unit) };
    if status != 0 || unit.is_null() {
        return Err(os_error("AudioComponentInstanceNew", status));
    }
    Ok(unit)
}

/// Disposes the unit on drop unless disarmed; guarantees cleanup when a
/// multi-step open fails partway.
pub(super) struct UnitGuard {
    pub(super) unit: AudioUnitRef,
    initialized: bool,
}

impl UnitGuard {
    pub(super) fn new(unit: AudioUnitRef) -> Self {
        Self {
            unit,
            initialized: false,
        }
    }

    pub(super) fn mark_initialized(&mut self) {
        self.initialized = true;
    }

    pub(super) fn disarm(mut self) -> AudioUnitRef {
        let unit = self.unit;
        self.unit = ptr::null_mut();
        unit
    }
}

impl Drop for UnitGuard {
    fn drop(&mut self) {
        if self.unit.is_null() {
            return;
        }
        if self.initialized {
            // SAFETY: the unit is still owned by this guard and was
            // successfully initialized; Stop is a no-op if never started.
            unsafe {
                crate::report_status(
                    AudioOutputUnitStop(self.unit),
                    "Failed to stop CoreAudio output unit",
                );
                crate::report_status(
                    AudioUnitUninitialize(self.unit),
                    "Failed to uninitialize CoreAudio unit",
                );
            }
        }
        // SAFETY: the unit handle is unique to this guard.
        unsafe {
            crate::report_status(
                AudioComponentInstanceDispose(self.unit),
                "Failed to dispose CoreAudio unit",
            );
        }
    }
}

pub(super) fn set_unit_property<T>(
    unit: AudioUnitRef,
    property: u32,
    scope: u32,
    element: u32,
    value: &T,
    context: &str,
) -> Result<(), String> {
    // SAFETY: `value` outlives the call; size matches the pointed-to value.
    let status = unsafe {
        AudioUnitSetProperty(
            unit,
            property,
            scope,
            element,
            (value as *const T).cast::<c_void>(),
            size_of::<T>() as u32,
        )
    };
    if status != 0 {
        return Err(os_error(context, status));
    }
    Ok(())
}

pub(super) fn get_unit_property<T>(
    unit: AudioUnitRef,
    property: u32,
    scope: u32,
    element: u32,
    context: &str,
) -> Result<T, String> {
    let mut size = size_of::<T>() as u32;
    // SAFETY: `T` is only instantiated for plain-old-data property payloads
    // (ints, f64s, structs of them) below, all valid when zeroed.
    let mut value = unsafe { std::mem::zeroed::<T>() };
    // SAFETY: `value` outlives the call and is sized per `size`.
    let status = unsafe {
        AudioUnitGetProperty(
            unit,
            property,
            scope,
            element,
            (&mut value as *mut T).cast::<c_void>(),
            &mut size,
        )
    };
    if status != 0 {
        return Err(os_error(context, status));
    }
    Ok(value)
}

pub(super) fn set_enable_io(
    unit: AudioUnitRef,
    scope: u32,
    element: u32,
    enable: bool,
) -> Result<(), String> {
    let flag: u32 = u32::from(enable);
    set_unit_property(
        unit,
        K_AUDIO_OUTPUT_UNIT_PROPERTY_ENABLE_IO,
        scope,
        element,
        &flag,
        "kAudioOutputUnitPropertyEnableIO",
    )
}

pub(super) fn set_current_device(unit: AudioUnitRef, device: AudioDeviceId) -> Result<(), String> {
    set_unit_property(
        unit,
        K_AUDIO_OUTPUT_UNIT_PROPERTY_CURRENT_DEVICE,
        K_AUDIO_UNIT_SCOPE_GLOBAL,
        0,
        &device,
        "kAudioOutputUnitPropertyCurrentDevice",
    )
}

pub(super) fn get_stream_format(
    unit: AudioUnitRef,
    scope: u32,
    element: u32,
    context: &str,
) -> Result<AudioStreamBasicDescription, String> {
    get_unit_property(
        unit,
        K_AUDIO_UNIT_PROPERTY_STREAM_FORMAT,
        scope,
        element,
        context,
    )
}

pub(super) fn set_stream_format(
    unit: AudioUnitRef,
    scope: u32,
    element: u32,
    sample_rate: f64,
    channels: u32,
) -> Result<(), String> {
    let format = AudioStreamBasicDescription::float_interleaved(sample_rate, channels);
    set_unit_property(
        unit,
        K_AUDIO_UNIT_PROPERTY_STREAM_FORMAT,
        scope,
        element,
        &format,
        "kAudioUnitProperty_StreamFormat",
    )
}

pub(super) fn set_maximum_frames_per_slice(unit: AudioUnitRef, frames: u32) -> Result<(), String> {
    set_unit_property(
        unit,
        K_AUDIO_UNIT_PROPERTY_MAXIMUM_FRAMES_PER_SLICE,
        K_AUDIO_UNIT_SCOPE_GLOBAL,
        0,
        &frames,
        "kAudioUnitProperty_MaximumFramesPerSlice",
    )
}

pub(super) fn set_sample_rate(unit: AudioUnitRef, sample_rate: f64) -> Result<(), String> {
    set_unit_property(
        unit,
        K_AUDIO_UNIT_PROPERTY_SAMPLE_RATE,
        K_AUDIO_UNIT_SCOPE_GLOBAL,
        0,
        &sample_rate,
        "kAudioUnitProperty_SampleRate",
    )
}

pub(super) fn set_render_callback(unit: AudioUnitRef, context: *mut c_void) -> Result<(), String> {
    let callback = AuRenderCallbackStruct {
        input_proc: Some(render_callback),
        input_proc_ref_con: context,
    };
    set_unit_property(
        unit,
        K_AUDIO_UNIT_PROPERTY_SET_RENDER_CALLBACK,
        K_AUDIO_UNIT_SCOPE_OUTPUT,
        0,
        &callback,
        "kAudioUnitProperty_SetRenderCallback",
    )
}

pub(super) fn set_input_callback(unit: AudioUnitRef, context: *mut c_void) -> Result<(), String> {
    let callback = AuRenderCallbackStruct {
        input_proc: Some(input_callback),
        input_proc_ref_con: context,
    };
    set_unit_property(
        unit,
        K_AUDIO_OUTPUT_UNIT_PROPERTY_SET_INPUT_CALLBACK,
        K_AUDIO_UNIT_SCOPE_GLOBAL,
        0,
        &callback,
        "kAudioOutputUnitPropertySetInputCallback",
    )
}

/// Best-effort: ask the HAL to report sample timestamps starting at zero so
/// the cadence diagnostic sees a sane baseline. Warns and continues on
/// failure (some drivers reject this property).
pub(super) fn set_start_timestamps_at_zero(unit: AudioUnitRef) {
    let flag: u32 = 1;
    if let Err(err) = set_unit_property(
        unit,
        K_AUDIO_OUTPUT_UNIT_PROPERTY_START_TIMESTAMPS_AT_ZERO,
        K_AUDIO_UNIT_SCOPE_GLOBAL,
        0,
        &flag,
        "kAudioOutputUnitPropertyStartTimestampsAtZero",
    ) {
        warn!("CoreAudio: {err}; sample-time cadence diagnostics may be skewed");
    }
}

/// Detect a discontinuity in the HAL-reported sample-time cadence.
///
/// `timestamp` points at an `AudioTimeStamp` whose leading field is the
/// `f64` `mSampleTime`. With `kAudioOutputUnitProperty_StartTimestampsAtZero`
/// set, successive callback timestamps should advance by exactly
/// `frames_per_callback`; a materially different advance means the device
/// dropped/repeated buffers (an xrun-class event). Returns true when a
/// discontinuity is detected (or the sample time is not finite, which is
/// also treated as a cadence break).
pub(super) fn sample_time_discontinuity(
    last: Option<f64>,
    timestamp: *const c_void,
    frames: u32,
) -> (bool, Option<f64>) {
    if timestamp.is_null() || frames == 0 {
        return (false, last);
    }
    // SAFETY: the HAL passes a valid AudioTimeStamp whose first member is
    // the f64 mSampleTime; only that leading field is read, without imposing
    // alignment beyond the pointer's actual storage.
    let sample_time = unsafe { ptr::read_unaligned(timestamp.cast::<f64>()) };
    let Some(last) = last else {
        return (false, Some(sample_time));
    };
    let expected = last + f64::from(frames);
    let threshold = f64::from(frames) * 0.5;
    (
        !sample_time.is_finite() || (sample_time - expected).abs() > threshold,
        Some(sample_time),
    )
}

/// Frames dropped/repeated implied by a sample-time discontinuity, for
/// diagnostics. Returns 0 when the jump is within normal jitter.
#[cfg(test)]
pub(super) fn discontinuity_frames(last: f64, current: f64, frames: u32) -> usize {
    if frames == 0 {
        return 0;
    }
    let delta = (current - last - f64::from(frames)).abs();
    let threshold = f64::from(frames) * 0.5;
    if delta <= threshold {
        0
    } else {
        delta.round() as usize
    }
}

pub(super) fn start_unit(unit: AudioUnitRef, context: &str) -> Result<(), String> {
    // SAFETY: `unit` is a valid, initialized HALOutput instance.
    let status = unsafe { AudioOutputUnitStart(unit) };
    if status != 0 {
        return Err(os_error(context, status));
    }
    Ok(())
}

/// Try to pin the device buffer to `requested` frames when the device
/// advertises a supported range; returns the effective frame count.
pub(super) fn tune_device_buffer(device: AudioDeviceId, requested: u32) -> u32 {
    if let Some(range) = device_buffer_frame_size_range(device)
        && requested >= range.m_minimum.max(1.0) as u32
        && requested <= range.m_maximum as u32
        && set_device_buffer_frame_size(device, requested)
        && let Some(actual) = actual_buffer_frame_size(device)
    {
        return actual.max(1);
    }
    requested.max(1)
}
