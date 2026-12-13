use super::*;

pub(super) fn parse_track_midi_learn_target(value: &str) -> Result<TrackMidiLearnTarget, String> {
    match value {
        "volume" => Ok(TrackMidiLearnTarget::Volume),
        "balance" => Ok(TrackMidiLearnTarget::Balance),
        "mute" => Ok(TrackMidiLearnTarget::Mute),
        "solo" => Ok(TrackMidiLearnTarget::Solo),
        "arm" => Ok(TrackMidiLearnTarget::Arm),
        "input_monitor" => Ok(TrackMidiLearnTarget::InputMonitor),
        "disk_monitor" => Ok(TrackMidiLearnTarget::DiskMonitor),
        _ => Err(format!("Unsupported track MIDI learn target: {value}")),
    }
}

pub(super) fn parse_global_midi_learn_target(value: &str) -> Result<GlobalMidiLearnTarget, String> {
    match value {
        "play_pause" => Ok(GlobalMidiLearnTarget::PlayPause),
        "stop" => Ok(GlobalMidiLearnTarget::Stop),
        "record_toggle" => Ok(GlobalMidiLearnTarget::RecordToggle),
        _ => Err(format!("Unsupported global MIDI learn target: {value}")),
    }
}

pub(super) fn parse_session_midi_learn_target(
    value: &str,
) -> Result<SessionMidiLearnTarget, String> {
    if let Some(rest) = value.strip_prefix("slot:") {
        let parts: Vec<&str> = rest.splitn(2, ':').collect();
        if parts.len() == 2 {
            let scene_index = parts[1]
                .parse()
                .map_err(|_| format!("Invalid scene index: {}", parts[1]))?;
            return Ok(SessionMidiLearnTarget::Slot {
                track_name: parts[0].to_string(),
                scene_index,
            });
        }
    } else if let Some(rest) = value.strip_prefix("scene:") {
        let scene_index = rest
            .parse()
            .map_err(|_| format!("Invalid scene index: {rest}"))?;
        return Ok(SessionMidiLearnTarget::Scene(scene_index));
    } else if let Some(rest) = value.strip_prefix("stop_track:") {
        return Ok(SessionMidiLearnTarget::StopTrack(rest.to_string()));
    } else if value == "stop_all" {
        return Ok(SessionMidiLearnTarget::StopAll);
    }
    Err(format!("Unsupported session MIDI learn target: {value}"))
}

pub(super) fn parse_midi_learn_binding(json: &str) -> Result<Option<MidiLearnBinding>, String> {
    if json.is_empty() {
        return Ok(None);
    }
    let value: serde_json::Value = parse_json(json)?;
    let device = value
        .get("device")
        .and_then(|v| v.as_str())
        .map(String::from);
    let channel = value
        .get("channel")
        .and_then(|v| v.as_u64())
        .ok_or("Missing MIDI learn channel")? as u8;
    let cc = value
        .get("cc")
        .and_then(|v| v.as_u64())
        .ok_or("Missing MIDI learn cc")? as u8;
    Ok(Some(MidiLearnBinding {
        device,
        channel,
        cc,
    }))
}
