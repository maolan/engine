use super::*;

pub(super) const COREAUDIO_PREFIX: &str = "coreaudio:";
pub(super) const K_AUDIO_OBJECT_SYSTEM_OBJECT: u32 = 1;
pub(super) const K_AUDIO_OBJECT_PROPERTY_SCOPE_GLOBAL: u32 = 0x676C_6F62; // 'glob'
pub(super) const K_AUDIO_OBJECT_PROPERTY_ELEMENT_MAIN: u32 = 0;
pub(super) const K_AUDIO_HARDWARE_PROPERTY_DEVICES: u32 = 0x6465_7623; // 'dev#'
pub(super) const K_AUDIO_HARDWARE_PROPERTY_DEFAULT_OUTPUT_DEVICE: u32 = 0x644F_7574; // 'dOut'
pub(super) const K_AUDIO_HARDWARE_PROPERTY_DEFAULT_INPUT_DEVICE: u32 = 0x6449_6E20; // 'dIn '
pub(super) const K_AUDIO_OBJECT_PROPERTY_NAME: u32 = 0x6C6E_616D; // 'lnam'
pub(super) const K_AUDIO_DEVICE_PROPERTY_DEVICE_UID: u32 = 0x7569_6420; // 'uid '
pub(super) const K_AUDIO_DEVICE_PROPERTY_STREAMS: u32 = 0x7374_6D23; // 'stm#'
pub(super) const K_AUDIO_STREAM_PROPERTY_DIRECTION: u32 = 0x7364_6972; // 'sdir'
pub(super) const K_AUDIO_STREAM_PROPERTY_PHYSICAL_FORMAT: u32 = 0x7066_7420; // 'pft '
pub(super) const K_AUDIO_DEVICE_PROPERTY_NOMINAL_SAMPLE_RATE: u32 = 0x6E73_7274; // 'nsrt'
pub(super) const K_AUDIO_DEVICE_PROPERTY_BUFFER_FRAME_SIZE: u32 = 0x6673_697A; // 'fsiz'
pub(super) const K_AUDIO_DEVICE_PROPERTY_BUFFER_FRAME_SIZE_RANGE: u32 = 0x6673_7A23; // 'fsz#'
pub(super) const K_AUDIO_DEVICE_PROPERTY_LATENCY: u32 = 0x6C74_6E63; // 'ltnc'
pub(super) const K_AUDIO_DEVICE_PROPERTY_SAFETY_OFFSET: u32 = 0x7361_6674; // 'saft'
pub(super) const K_AUDIO_UNIT_TYPE_OUTPUT: u32 = 0x6175_6F75; // 'auou'
pub(super) const K_AUDIO_UNIT_SUBTYPE_HAL_OUTPUT: u32 = 0x6168_616C; // 'ahal'
pub(super) const K_AUDIO_UNIT_MANUFACTURER_APPLE: u32 = 0x6170_706C; // 'appl'
pub(super) const K_AUDIO_UNIT_SCOPE_GLOBAL: u32 = 0;
pub(super) const K_AUDIO_UNIT_SCOPE_INPUT: u32 = 1;
pub(super) const K_AUDIO_UNIT_SCOPE_OUTPUT: u32 = 2;
pub(super) const K_AUDIO_UNIT_PROPERTY_SAMPLE_RATE: u32 = 2;
pub(super) const K_AUDIO_UNIT_PROPERTY_STREAM_FORMAT: u32 = 8;
pub(super) const K_AUDIO_UNIT_PROPERTY_MAXIMUM_FRAMES_PER_SLICE: u32 = 14;
pub(super) const K_AUDIO_UNIT_PROPERTY_SET_RENDER_CALLBACK: u32 = 23;
pub(super) const K_AUDIO_OUTPUT_UNIT_PROPERTY_ENABLE_IO: u32 = 2003;
pub(super) const K_AUDIO_OUTPUT_UNIT_PROPERTY_CURRENT_DEVICE: u32 = 2000;
pub(super) const K_AUDIO_OUTPUT_UNIT_PROPERTY_SET_INPUT_CALLBACK: u32 = 2005;
pub(super) const K_AUDIO_OUTPUT_UNIT_PROPERTY_START_TIMESTAMPS_AT_ZERO: u32 = 2007;
pub(super) const K_AUDIO_FORMAT_LINEAR_PCM: u32 = 0x6C70_636D; // 'lpcm'
pub(super) const K_AUDIO_FORMAT_FLAG_IS_FLOAT: u32 = 0x1;
pub(super) const K_AUDIO_FORMAT_FLAG_IS_PACKED: u32 = 0x8;
pub(super) const K_CF_STRING_ENCODING_UTF8: u32 = 0x0800_0100;

pub(super) type AudioObjectId = u32;
pub(super) type AudioDeviceId = u32;
pub(super) type AudioUnitRef = *mut c_void;
pub(super) type OsStatus = i32;

#[repr(C)]
#[derive(Clone, Copy)]
pub(super) struct AudioObjectPropertyAddress {
    pub(super) m_selector: u32,
    pub(super) m_scope: u32,
    pub(super) m_element: u32,
}

#[repr(C)]
#[derive(Clone, Copy)]
pub(super) struct AudioValueRange {
    pub(super) m_minimum: f64,
    pub(super) m_maximum: f64,
}

#[repr(C)]
#[derive(Clone, Copy)]
pub(super) struct AudioStreamBasicDescription {
    pub(super) m_sample_rate: f64,
    pub(super) m_format_id: u32,
    pub(super) m_format_flags: u32,
    pub(super) m_bytes_per_packet: u32,
    pub(super) m_frames_per_packet: u32,
    pub(super) m_bytes_per_frame: u32,
    pub(super) m_channels_per_frame: u32,
    pub(super) m_bits_per_channel: u32,
    pub(super) m_reserved: u32,
}

impl AudioStreamBasicDescription {
    pub(super) fn float_interleaved(sample_rate: f64, channels: u32) -> Self {
        let bytes_per_frame = channels.saturating_mul(4);
        Self {
            m_sample_rate: sample_rate,
            m_format_id: K_AUDIO_FORMAT_LINEAR_PCM,
            m_format_flags: K_AUDIO_FORMAT_FLAG_IS_FLOAT | K_AUDIO_FORMAT_FLAG_IS_PACKED,
            m_bytes_per_packet: bytes_per_frame,
            m_frames_per_packet: 1,
            m_bytes_per_frame: bytes_per_frame,
            m_channels_per_frame: channels,
            m_bits_per_channel: 32,
            m_reserved: 0,
        }
    }
}

#[repr(C)]
#[derive(Clone, Copy)]
pub(super) struct AudioComponentDescription {
    pub(super) component_type: u32,
    pub(super) component_sub_type: u32,
    pub(super) component_manufacturer: u32,
    pub(super) component_flags: u32,
    pub(super) component_flags_mask: u32,
}

#[repr(C)]
#[derive(Clone, Copy)]
pub(super) struct AudioBuffer {
    pub(super) m_number_channels: u32,
    pub(super) m_data_byte_size: u32,
    pub(super) m_data: *mut c_void,
}

#[repr(C)]
pub(super) struct AudioBufferList {
    pub(super) m_number_buffers: u32,
    pub(super) m_buffers: [AudioBuffer; 1],
}

#[repr(C)]
pub(super) struct AuRenderCallbackStruct {
    pub(super) input_proc: Option<RenderCallbackFn>,
    pub(super) input_proc_ref_con: *mut c_void,
}

pub(super) type RenderCallbackFn = unsafe extern "C" fn(
    *mut c_void,
    *mut u32,
    *const c_void,
    u32,
    u32,
    *mut AudioBufferList,
) -> i32;

#[link(name = "CoreAudio", kind = "framework")]
unsafe extern "C" {
    pub(super) fn AudioObjectGetPropertyDataSize(
        in_object_id: AudioObjectId,
        in_address: *const AudioObjectPropertyAddress,
        in_qualifier_data_size: u32,
        in_qualifier_data: *const c_void,
        out_data_size: *mut u32,
    ) -> OsStatus;
    pub(super) fn AudioObjectGetPropertyData(
        in_object_id: AudioObjectId,
        in_address: *const AudioObjectPropertyAddress,
        in_qualifier_data_size: u32,
        in_qualifier_data: *const c_void,
        io_data_size: *mut u32,
        out_data: *mut c_void,
    ) -> OsStatus;
    pub(super) fn AudioObjectSetPropertyData(
        in_object_id: AudioObjectId,
        in_address: *const AudioObjectPropertyAddress,
        in_qualifier_data_size: u32,
        in_qualifier_data: *const c_void,
        in_data_size: u32,
        in_data: *const c_void,
    ) -> OsStatus;
}

#[link(name = "AudioUnit", kind = "framework")]
unsafe extern "C" {
    pub(super) fn AudioComponentFindNext(
        in_component: *mut c_void,
        in_desc: *const AudioComponentDescription,
    ) -> *mut c_void;
    pub(super) fn AudioComponentInstanceNew(
        in_component: *mut c_void,
        out_instance: *mut AudioUnitRef,
    ) -> OsStatus;
    pub(super) fn AudioComponentInstanceDispose(instance: AudioUnitRef) -> OsStatus;
    pub(super) fn AudioUnitInitialize(unit: AudioUnitRef) -> OsStatus;
    pub(super) fn AudioUnitUninitialize(unit: AudioUnitRef) -> OsStatus;
    pub(super) fn AudioUnitSetProperty(
        unit: AudioUnitRef,
        in_id: u32,
        in_scope: u32,
        in_element: u32,
        in_data: *const c_void,
        in_data_size: u32,
    ) -> OsStatus;
    pub(super) fn AudioUnitGetProperty(
        unit: AudioUnitRef,
        in_id: u32,
        in_scope: u32,
        in_element: u32,
        out_data: *mut c_void,
        io_data_size: *mut u32,
    ) -> OsStatus;
    pub(super) fn AudioOutputUnitStart(unit: AudioUnitRef) -> OsStatus;
    pub(super) fn AudioOutputUnitStop(unit: AudioUnitRef) -> OsStatus;
}

#[link(name = "CoreFoundation", kind = "framework")]
unsafe extern "C" {
    pub(super) fn CFStringGetLength(the_string: *const c_void) -> isize;
    pub(super) fn CFStringGetMaximumSizeForEncoding(length: isize, encoding: u32) -> isize;
    pub(super) fn CFStringGetCString(
        the_string: *const c_void,
        buffer: *mut c_char,
        buffer_size: isize,
        encoding: u32,
    ) -> bool;
    pub(super) fn CFRelease(cf: *const c_void);
}
