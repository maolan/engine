use super::*;

pub(super) fn parse_midi_note_data(value: &serde_json::Value) -> Option<MidiNoteData> {
    Some(MidiNoteData {
        start_sample: value.get("start_sample")?.as_u64()? as usize,
        length_samples: value.get("length_samples")?.as_u64()? as usize,
        pitch: value.get("pitch")?.as_u64()? as u8,
        velocity: value.get("velocity")?.as_u64()? as u8,
        channel: value.get("channel")?.as_u64()? as u8,
        mpe: value
            .get("mpe")
            .and_then(parse_mpe_note_expression)
            .unwrap_or_default(),
    })
}

pub(super) fn parse_mpe_note_expression(value: &serde_json::Value) -> Option<MpeNoteExpression> {
    Some(MpeNoteExpression {
        pitch_bend: value
            .get("pitch_bend")
            .and_then(parse_mpe_expression_curve)
            .unwrap_or_default(),
        pressure: value
            .get("pressure")
            .and_then(parse_mpe_expression_curve)
            .unwrap_or_default(),
        timbre: value
            .get("timbre")
            .and_then(parse_mpe_expression_curve)
            .unwrap_or_default(),
    })
}

pub(super) fn parse_mpe_expression_curve(value: &serde_json::Value) -> Option<MpeExpressionCurve> {
    let points = value
        .as_array()?
        .iter()
        .filter_map(|p| {
            Some(MpeExpressionPoint {
                sample_offset: p.get("sample_offset")?.as_u64()? as usize,
                value: p.get("value")?.as_u64()? as u16,
            })
        })
        .collect();
    Some(MpeExpressionCurve { points })
}

pub(super) fn parse_midi_controller_data(value: &serde_json::Value) -> Option<MidiControllerData> {
    Some(MidiControllerData {
        sample: value.get("sample")?.as_u64()? as usize,
        controller: value.get("controller")?.as_u64()? as u8,
        value: value.get("value")?.as_u64()? as u8,
        channel: value.get("channel")?.as_u64()? as u8,
    })
}

pub(super) fn parse_indexed_midi_notes(json: &str) -> Result<Vec<(usize, MidiNoteData)>, String> {
    let value: serde_json::Value = parse_json(json)?;
    let arr = value
        .as_array()
        .ok_or("Expected JSON array of indexed notes")?;
    arr.iter()
        .map(|entry| {
            let index = entry
                .get("index")
                .and_then(|v| v.as_u64())
                .ok_or("Missing note index")? as usize;
            let note = parse_midi_note_data(entry).ok_or("Invalid note data")?;
            Ok((index, note))
        })
        .collect()
}

pub(super) fn parse_indexed_midi_controllers(
    json: &str,
) -> Result<Vec<(usize, MidiControllerData)>, String> {
    let value: serde_json::Value = parse_json(json)?;
    let arr = value
        .as_array()
        .ok_or("Expected JSON array of indexed controllers")?;
    arr.iter()
        .map(|entry| {
            let index = entry
                .get("index")
                .and_then(|v| v.as_u64())
                .ok_or("Missing controller index")? as usize;
            let ctrl = parse_midi_controller_data(entry).ok_or("Invalid controller data")?;
            Ok((index, ctrl))
        })
        .collect()
}

pub(super) fn parse_insert_notes(mut args: OscArgs<'_>) -> Result<Action, String> {
    let track_name = args.next_string()?;
    let clip_index = args.next_int()? as usize;
    let notes = parse_indexed_midi_notes(&args.next_string()?)?;
    Ok(Action::InsertMidiNotes {
        track_name,
        clip_index,
        notes,
    })
}

pub(super) fn parse_delete_notes(mut args: OscArgs<'_>) -> Result<Action, String> {
    let track_name = args.next_string()?;
    let clip_index = args.next_int()? as usize;
    let value: serde_json::Value = parse_json(&args.next_string()?)?;
    let note_indices = value
        .get("indices")
        .and_then(|v| v.as_array())
        .map(|arr| {
            arr.iter()
                .filter_map(|v| v.as_u64())
                .map(|v| v as usize)
                .collect::<Vec<_>>()
        })
        .unwrap_or_default();
    let deleted_notes = value
        .get("deleted")
        .and_then(|v| v.as_array())
        .map(|arr| {
            arr.iter()
                .filter_map(|entry| {
                    let index = entry.get("index")?.as_u64()? as usize;
                    let note = parse_midi_note_data(entry)?;
                    Some((index, note))
                })
                .collect::<Vec<_>>()
        })
        .unwrap_or_default();
    Ok(Action::DeleteMidiNotes {
        track_name,
        clip_index,
        note_indices,
        deleted_notes,
    })
}

pub(super) fn parse_modify_notes(mut args: OscArgs<'_>) -> Result<Action, String> {
    let track_name = args.next_string()?;
    let clip_index = args.next_int()? as usize;
    let value: serde_json::Value = parse_json(&args.next_string()?)?;
    let note_indices = value
        .get("indices")
        .and_then(|v| v.as_array())
        .map(|arr| {
            arr.iter()
                .filter_map(|v| v.as_u64())
                .map(|v| v as usize)
                .collect::<Vec<_>>()
        })
        .unwrap_or_default();
    let new_notes = value
        .get("new")
        .and_then(|v| v.as_array())
        .map(|arr| {
            arr.iter()
                .filter_map(parse_midi_note_data)
                .collect::<Vec<_>>()
        })
        .unwrap_or_default();
    let old_notes = value
        .get("old")
        .and_then(|v| v.as_array())
        .map(|arr| {
            arr.iter()
                .filter_map(parse_midi_note_data)
                .collect::<Vec<_>>()
        })
        .unwrap_or_default();
    Ok(Action::ModifyMidiNotes {
        track_name,
        clip_index,
        note_indices,
        new_notes,
        old_notes,
    })
}

pub(super) fn parse_insert_controllers(mut args: OscArgs<'_>) -> Result<Action, String> {
    let track_name = args.next_string()?;
    let clip_index = args.next_int()? as usize;
    let controllers = parse_indexed_midi_controllers(&args.next_string()?)?;
    Ok(Action::InsertMidiControllers {
        track_name,
        clip_index,
        controllers,
    })
}

pub(super) fn parse_delete_controllers(mut args: OscArgs<'_>) -> Result<Action, String> {
    let track_name = args.next_string()?;
    let clip_index = args.next_int()? as usize;
    let value: serde_json::Value = parse_json(&args.next_string()?)?;
    let controller_indices = value
        .get("indices")
        .and_then(|v| v.as_array())
        .map(|arr| {
            arr.iter()
                .filter_map(|v| v.as_u64())
                .map(|v| v as usize)
                .collect::<Vec<_>>()
        })
        .unwrap_or_default();
    let deleted_controllers = value
        .get("deleted")
        .and_then(|v| v.as_array())
        .map(|arr| {
            arr.iter()
                .filter_map(|entry| {
                    let index = entry.get("index")?.as_u64()? as usize;
                    let ctrl = parse_midi_controller_data(entry)?;
                    Some((index, ctrl))
                })
                .collect::<Vec<_>>()
        })
        .unwrap_or_default();
    Ok(Action::DeleteMidiControllers {
        track_name,
        clip_index,
        controller_indices,
        deleted_controllers,
    })
}

pub(super) fn parse_modify_controllers(mut args: OscArgs<'_>) -> Result<Action, String> {
    let track_name = args.next_string()?;
    let clip_index = args.next_int()? as usize;
    let value: serde_json::Value = parse_json(&args.next_string()?)?;
    let controller_indices = value
        .get("indices")
        .and_then(|v| v.as_array())
        .map(|arr| {
            arr.iter()
                .filter_map(|v| v.as_u64())
                .map(|v| v as usize)
                .collect::<Vec<_>>()
        })
        .unwrap_or_default();
    let new_controllers = value
        .get("new")
        .and_then(|v| v.as_array())
        .map(|arr| {
            arr.iter()
                .filter_map(parse_midi_controller_data)
                .collect::<Vec<_>>()
        })
        .unwrap_or_default();
    let old_controllers = value
        .get("old")
        .and_then(|v| v.as_array())
        .map(|arr| {
            arr.iter()
                .filter_map(parse_midi_controller_data)
                .collect::<Vec<_>>()
        })
        .unwrap_or_default();
    Ok(Action::ModifyMidiControllers {
        track_name,
        clip_index,
        controller_indices,
        new_controllers,
        old_controllers,
    })
}

pub(super) fn parse_sysex_events(mut args: OscArgs<'_>) -> Result<Action, String> {
    let track_name = args.next_string()?;
    let clip_index = args.next_int()? as usize;
    let json = args.next_string()?;
    let value: serde_json::Value = parse_json(&json)?;
    let events = value
        .as_array()
        .ok_or("Expected JSON array of SysEx events")?;
    let new_sysex_events = events
        .iter()
        .map(|entry| {
            let sample = entry
                .get("sample")
                .and_then(|v| v.as_u64())
                .ok_or("Missing SysEx sample")? as usize;
            let data = entry
                .get("data")
                .and_then(|v| v.as_array())
                .map(|arr| {
                    arr.iter()
                        .filter_map(|v| v.as_u64())
                        .map(|v| v as u8)
                        .collect::<Vec<_>>()
                })
                .unwrap_or_default();
            Ok(MidiRawEventData { sample, data })
        })
        .collect::<Result<Vec<_>, String>>()?;
    Ok(Action::SetMidiSysExEvents {
        track_name,
        clip_index,
        new_sysex_events,
        old_sysex_events: Vec::new(),
    })
}
