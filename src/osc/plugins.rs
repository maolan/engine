use super::*;
use crate::message::Action;

#[cfg(feature = "plugins")]
pub(super) fn parse_plugin_load(
    track_name: String,
    format: &str,
    path: String,
) -> Result<Action, String> {
    match format {
        "clap" => Ok(Action::TrackLoadClapPlugin {
            track_name,
            plugin_id: path,
            instance_id: None,
        }),
        "vst3" => Ok(Action::TrackLoadVst3Plugin {
            track_name,
            plugin_id: path,
            instance_id: None,
        }),
        #[cfg(all(target_os = "macos", feature = "plugins"))]
        "au" => Ok(Action::TrackLoadAuPlugin {
            track_name,
            plugin_id: path,
            instance_id: None,
        }),
        #[cfg(all(unix, feature = "plugins"))]
        "lv2" => Ok(Action::TrackLoadLv2Plugin {
            track_name,
            plugin_uri: path,
            instance_id: None,
        }),
        _ => Err(format!("Unsupported plugin format: {format}")),
    }
}

#[cfg(feature = "plugins")]
pub(super) fn parse_plugin_unload(
    track_name: String,
    format: &str,
    path: String,
) -> Result<Action, String> {
    match format {
        "clap" => Ok(Action::TrackUnloadClapPlugin {
            track_name,
            plugin_id: path,
        }),
        "vst3" => Ok(Action::TrackUnloadVst3Plugin {
            track_name,
            plugin_id: path,
        }),
        #[cfg(all(target_os = "macos", feature = "plugins"))]
        "au" => Ok(Action::TrackUnloadAuPlugin {
            track_name,
            plugin_id: path,
        }),
        #[cfg(all(unix, feature = "plugins"))]
        "lv2" => Ok(Action::TrackUnloadLv2Plugin {
            track_name,
            plugin_uri: path,
        }),
        _ => Err(format!("Unsupported plugin format: {format}")),
    }
}

#[cfg(feature = "plugins")]
pub(super) fn parse_plugin_unload_instance(
    track_name: String,
    format: &str,
    instance_id: usize,
) -> Result<Action, String> {
    match format {
        "clap" => Ok(Action::TrackUnloadClapPluginInstance {
            track_name,
            instance_id,
        }),
        "vst3" => Ok(Action::TrackUnloadVst3PluginInstance {
            track_name,
            instance_id,
        }),
        #[cfg(all(target_os = "macos", feature = "plugins"))]
        "au" => Ok(Action::TrackUnloadAuPluginInstance {
            track_name,
            instance_id,
        }),
        #[cfg(all(unix, feature = "plugins"))]
        "lv2" => Ok(Action::TrackUnloadLv2PluginInstance {
            track_name,
            instance_id,
        }),
        _ => Err(format!("Unsupported plugin format: {format}")),
    }
}

#[cfg(feature = "plugins")]
pub(super) fn parse_plugin_parameters_query(
    track_name: String,
    format: &str,
    instance_id: usize,
) -> Result<Action, String> {
    match format {
        "clap" => Ok(Action::TrackGetClapParameters {
            track_name,
            instance_id,
        }),
        "vst3" => Ok(Action::TrackGetVst3Parameters {
            track_name,
            instance_id,
        }),
        #[cfg(all(target_os = "macos", feature = "plugins"))]
        "au" => Ok(Action::TrackGetAuParameters {
            track_name,
            instance_id,
        }),
        #[cfg(all(unix, feature = "plugins"))]
        "lv2" => Ok(Action::TrackGetLv2PluginControls {
            track_name,
            instance_id,
        }),
        _ => Err(format!("Unsupported plugin format: {format}")),
    }
}

#[cfg(feature = "plugins")]
pub(super) fn parse_clip_plugin_parameters_query(
    track_name: String,
    format: &str,
    clip_idx: usize,
    instance_id: usize,
) -> Result<Action, String> {
    #[cfg(not(unix))]
    let _ = (&track_name, clip_idx, instance_id);

    match format {
        #[cfg(all(unix, feature = "plugins"))]
        "lv2" => Ok(Action::ClipGetLv2PluginControls {
            track_name,
            clip_idx,
            instance_id,
        }),
        _ => Err(format!(
            "Unsupported clip plugin parameter query format: {format}"
        )),
    }
}

#[cfg(feature = "plugins")]
pub(super) fn parse_plugin_show_gui(
    track_name: String,
    format: &str,
    instance_id: usize,
) -> Result<Action, String> {
    match format {
        "clap" => Ok(Action::TrackShowClapGui {
            track_name,
            instance_id,
        }),
        "vst3" => Ok(Action::TrackShowVst3Gui {
            track_name,
            instance_id,
        }),
        #[cfg(all(target_os = "macos", feature = "plugins"))]
        "au" => Ok(Action::TrackShowAuGui {
            track_name,
            instance_id,
        }),
        #[cfg(all(unix, feature = "plugins"))]
        "lv2" => Ok(Action::TrackShowLv2Gui {
            track_name,
            instance_id,
        }),
        _ => Err(format!("Unsupported plugin format: {format}")),
    }
}

#[cfg(feature = "plugins")]
pub(super) fn parse_plugin_snapshot_state(
    track_name: String,
    format: &str,
    instance_id: usize,
) -> Result<Action, String> {
    match format {
        "clap" => Ok(Action::TrackClapSnapshotState {
            track_name,
            instance_id,
        }),
        "vst3" => Ok(Action::TrackVst3SnapshotState {
            track_name,
            instance_id,
        }),
        #[cfg(all(target_os = "macos", feature = "plugins"))]
        "au" => Ok(Action::TrackAuSnapshotState {
            track_name,
            instance_id,
        }),
        #[cfg(all(unix, feature = "plugins"))]
        "lv2" => Ok(Action::TrackLv2SnapshotState {
            track_name,
            instance_id,
        }),
        _ => Err(format!("Unsupported plugin format: {format}")),
    }
}

#[cfg(feature = "plugins")]
pub(super) fn parse_plugin_restore_state(
    track_name: String,
    format: &str,
    instance_id: usize,
    state_json: &str,
) -> Result<Action, String> {
    match format {
        "clap" => {
            let state = parse_clap_state(state_json)?;
            Ok(Action::TrackClapRestoreState {
                track_name,
                instance_id,
                state,
            })
        }
        "vst3" => {
            let state = parse_vst3_state(state_json)?;
            Ok(Action::TrackVst3RestoreState {
                track_name,
                instance_id,
                state,
            })
        }
        #[cfg(all(target_os = "macos", feature = "plugins"))]
        "au" => {
            let state = parse_au_state(state_json)?;
            Ok(Action::TrackAuRestoreState {
                track_name,
                instance_id,
                state,
            })
        }
        #[cfg(all(unix, feature = "plugins"))]
        "lv2" => Ok(Action::TrackSetLv2PluginState {
            track_name,
            instance_id,
            state: parse_state_bytes(state_json)?,
        }),
        _ => Err(format!("Unsupported plugin format: {format}")),
    }
}

#[cfg(feature = "plugins")]
pub(super) fn parse_clip_plugin_snapshot_state(
    track_name: String,
    format: &str,
    clip_idx: usize,
    instance_id: usize,
) -> Result<Action, String> {
    match format {
        "clap" => Ok(Action::ClipClapSnapshotState {
            track_name,
            clip_idx,
            instance_id,
        }),
        "vst3" => Ok(Action::ClipVst3SnapshotState {
            track_name,
            clip_idx,
            instance_id,
        }),
        #[cfg(all(target_os = "macos", feature = "plugins"))]
        "au" => Ok(Action::ClipAuSnapshotState {
            track_name,
            clip_idx,
            instance_id,
        }),
        #[cfg(all(unix, feature = "plugins"))]
        "lv2" => Ok(Action::ClipLv2SnapshotState {
            track_name,
            clip_idx,
            instance_id,
        }),
        _ => Err(format!(
            "Unsupported clip plugin state snapshot format: {format}"
        )),
    }
}

#[cfg(feature = "plugins")]
pub(super) fn parse_clip_plugin_restore_state(
    track_name: String,
    format: &str,
    clip_idx: usize,
    instance_id: usize,
    state_json: &str,
) -> Result<Action, String> {
    match format {
        "clap" => {
            let state = parse_clap_state(state_json)?;
            Ok(Action::ClipClapRestoreState {
                track_name,
                clip_idx,
                instance_id,
                state,
            })
        }
        "vst3" => {
            let state = parse_vst3_state(state_json)?;
            Ok(Action::ClipVst3RestoreState {
                track_name,
                clip_idx,
                instance_id,
                state,
            })
        }
        #[cfg(all(target_os = "macos", feature = "plugins"))]
        "au" => {
            let state = parse_au_state(state_json)?;
            Ok(Action::ClipAuRestoreState {
                track_name,
                clip_idx,
                instance_id,
                state,
            })
        }
        #[cfg(all(unix, feature = "plugins"))]
        "lv2" => Ok(Action::ClipSetLv2PluginState {
            track_name,
            clip_idx,
            instance_id,
            state: parse_state_bytes(state_json)?,
        }),
        _ => Err(format!(
            "Unsupported clip plugin state restore format: {format}"
        )),
    }
}

#[cfg(feature = "plugins")]
pub(super) fn parse_state_bytes(json: &str) -> Result<Vec<u8>, String> {
    let value: serde_json::Value = parse_json(json)?;
    Ok(value
        .get("bytes")
        .and_then(|v| v.as_array())
        .map(|arr| {
            arr.iter()
                .filter_map(|v| v.as_u64())
                .map(|v| v as u8)
                .collect::<Vec<_>>()
        })
        .unwrap_or_default())
}

#[cfg(feature = "plugins")]
pub(super) fn parse_clap_state(json: &str) -> Result<crate::clap::ClapPluginState, String> {
    let bytes = parse_state_bytes(json)?;
    Ok(crate::clap::ClapPluginState { bytes })
}

#[cfg(feature = "plugins")]
pub(super) fn parse_vst3_state(json: &str) -> Result<crate::vst3::state::Vst3PluginState, String> {
    let value: serde_json::Value = parse_json(json)?;
    let plugin_id = value
        .get("plugin_id")
        .and_then(|v| v.as_str())
        .unwrap_or_default()
        .to_string();
    let bytes_from_array = |key: &str| -> Result<Vec<u8>, String> {
        value
            .get(key)
            .and_then(|v| v.as_array())
            .map(|arr| {
                arr.iter()
                    .filter_map(|v| v.as_u64())
                    .map(|v| v as u8)
                    .collect::<Vec<_>>()
            })
            .ok_or_else(|| format!("Missing or invalid {key} byte array"))
    };
    let component_state = bytes_from_array("component_state")?;
    let controller_state = bytes_from_array("controller_state")?;
    Ok(crate::vst3::state::Vst3PluginState {
        plugin_id,
        component_state,
        controller_state,
    })
}

#[cfg(target_os = "macos")]
#[cfg(all(target_os = "macos", feature = "plugins"))]
pub(super) fn parse_au_state(json: &str) -> Result<crate::au::AuPluginState, String> {
    let value: serde_json::Value = parse_json(json)?;
    let bytes = value
        .get("bytes")
        .and_then(|v| v.as_array())
        .map(|arr| {
            arr.iter()
                .filter_map(|v| v.as_u64())
                .map(|v| v as u8)
                .collect::<Vec<_>>()
        })
        .ok_or_else(|| "Missing or invalid bytes array".to_string())?;
    Ok(crate::au::AuPluginState { bytes })
}
