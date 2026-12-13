use super::*;

pub(super) fn parse_open_audio_device(mut args: OscArgs<'_>) -> Result<Action, String> {
    let json = args.next_string()?;
    let value: serde_json::Value = parse_json(&json)?;
    let get_usize = |key: &str| -> Result<usize, String> {
        value
            .get(key)
            .and_then(|v| v.as_u64())
            .ok_or_else(|| format!("Missing or invalid {key}"))
            .map(|v| v as usize)
    };
    let get_i32 = |key: &str| -> Result<i32, String> {
        value
            .get(key)
            .and_then(|v| v.as_i64())
            .or_else(|| value.get(key).and_then(|v| v.as_u64()).map(|v| v as i64))
            .ok_or_else(|| format!("Missing or invalid {key}"))
            .map(|v| v as i32)
    };
    let get_bool = |key: &str| -> Result<bool, String> {
        value
            .get(key)
            .and_then(|v| v.as_bool())
            .ok_or_else(|| format!("Missing or invalid {key}"))
    };
    let get_string = |key: &str| -> Result<String, String> {
        value
            .get(key)
            .and_then(|v| v.as_str())
            .map(String::from)
            .ok_or_else(|| format!("Missing or invalid {key}"))
    };
    let input_device = value
        .get("input_device")
        .and_then(|v| v.as_str())
        .map(String::from);
    let ring_buffer_multiplier = value
        .get("ring_buffer_multiplier")
        .and_then(|v| v.as_u64())
        .map(|v| v as usize)
        .unwrap_or(crate::track::DEFAULT_RING_BUFFER_MULTIPLIER);
    Ok(Action::OpenAudioDevice {
        device: get_string("device")?,
        input_device,
        sample_rate_hz: get_i32("sample_rate_hz")?,
        bits: get_i32("bits")?,
        exclusive: get_bool("exclusive")?,
        period_frames: get_usize("period_frames")?,
        nperiods: get_usize("nperiods")?,
        sync_mode: get_bool("sync_mode")?,
        io_latency_calibration: None,
        actual_period_frames: get_usize("actual_period_frames")?,
        input_channels: get_usize("input_channels")?,
        output_channels: get_usize("output_channels")?,
        bytes_per_frame: get_usize("bytes_per_frame")?,
        ring_buffer_multiplier,
        auto_open_midi_devices: value
            .get("auto_open_midi_devices")
            .and_then(|v| v.as_bool())
            .unwrap_or(true),
    })
}

pub(super) fn parse_offline_bounce(mut args: OscArgs<'_>) -> Result<Action, String> {
    let track_name = args.next_string()?;
    let output_path = args.next_string()?;
    let start_sample = args.next_int()? as usize;
    let length_samples = args.next_int()? as usize;
    let lanes_json = args.next_string()?;
    let apply_fader = args.next_bool()?;
    let automation_lanes: Vec<OfflineAutomationLane> = if lanes_json.is_empty() {
        Vec::new()
    } else {
        serde_json::from_str(&lanes_json)
            .map_err(|e| format!("Invalid automation lanes JSON: {e}"))?
    };
    Ok(Action::TrackOfflineBounce {
        track_name,
        output_path,
        start_sample,
        length_samples,
        automation_lanes,
        apply_fader,
    })
}

pub(super) fn parse_automation_mode(value: &str) -> Result<TrackAutomationMode, String> {
    match value {
        "read" => Ok(TrackAutomationMode::Read),
        "touch" => Ok(TrackAutomationMode::Touch),
        "latch" => Ok(TrackAutomationMode::Latch),
        "write" => Ok(TrackAutomationMode::Write),
        _ => Err(format!("Unknown automation mode: {value}")),
    }
}

pub(super) fn parse_automation_target(value: &str) -> Result<OfflineAutomationTarget, String> {
    match value {
        "volume" => Ok(OfflineAutomationTarget::Volume),
        "balance" => Ok(OfflineAutomationTarget::Balance),
        _ => {
            if let Some(rest) = value.strip_prefix("midi_cc_") {
                let parts: Vec<&str> = rest.split('_').collect();
                if parts.len() == 2 {
                    let channel: u8 = parts[0]
                        .parse()
                        .map_err(|_| format!("Invalid MIDI channel: {}", parts[0]))?;
                    let cc: u8 = parts[1]
                        .parse()
                        .map_err(|_| format!("Invalid MIDI CC: {}", parts[1]))?;
                    if (1..=16).contains(&channel) && cc <= 127 {
                        return Ok(OfflineAutomationTarget::MidiCc {
                            channel: channel - 1,
                            cc,
                        });
                    }
                }
            }
            Err(format!("Unsupported automation target: {value}"))
        }
    }
}
