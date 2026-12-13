use super::*;

#[cfg(feature = "plugins")]
pub(super) fn parse_plugin_graph_node(value: &str) -> Result<PluginGraphNode, String> {
    match value {
        "track_input" => Ok(PluginGraphNode::TrackInput),
        "track_output" => Ok(PluginGraphNode::TrackOutput),
        _ => {
            if let Some(rest) = value.strip_prefix("clap_") {
                let id = rest
                    .parse()
                    .map_err(|_| format!("Invalid clap instance id: {rest}"))?;
                return Ok(PluginGraphNode::ClapPluginInstance(id));
            }
            if let Some(rest) = value.strip_prefix("vst3_") {
                let id = rest
                    .parse()
                    .map_err(|_| format!("Invalid vst3 instance id: {rest}"))?;
                return Ok(PluginGraphNode::Vst3PluginInstance(id));
            }
            #[cfg(target_os = "macos")]
            if let Some(rest) = value.strip_prefix("au_") {
                let id = rest
                    .parse()
                    .map_err(|_| format!("Invalid au instance id: {rest}"))?;
                return Ok(PluginGraphNode::AuPluginInstance(id));
            }
            #[cfg(unix)]
            if let Some(rest) = value.strip_prefix("lv2_") {
                let id = rest
                    .parse()
                    .map_err(|_| format!("Invalid lv2 instance id: {rest}"))?;
                return Ok(PluginGraphNode::Lv2PluginInstance(id));
            }
            Err(format!("Unsupported plugin graph node: {value}"))
        }
    }
}

#[cfg(feature = "plugins")]
pub(super) fn parse_plugin_graph_connection(
    mut args: OscArgs<'_>,
    connect: bool,
    kind: Kind,
) -> Result<Action, String> {
    let track_name = args.next_string()?;
    let from_node = parse_plugin_graph_node(&args.next_string()?)?;
    let from_port = args.next_int()? as usize;
    let to_node = parse_plugin_graph_node(&args.next_string()?)?;
    let to_port = args.next_int()? as usize;
    if connect {
        match kind {
            Kind::Audio => Ok(Action::TrackConnectPluginAudio {
                track_name,
                from_node,
                from_port,
                to_node,
                to_port,
            }),
            Kind::MIDI => Ok(Action::TrackConnectPluginMidi {
                track_name,
                from_node,
                from_port,
                to_node,
                to_port,
            }),
        }
    } else {
        match kind {
            Kind::Audio => Ok(Action::TrackDisconnectPluginAudio {
                track_name,
                from_node,
                from_port,
                to_node,
                to_port,
            }),
            Kind::MIDI => Ok(Action::TrackDisconnectPluginMidi {
                track_name,
                from_node,
                from_port,
                to_node,
                to_port,
            }),
        }
    }
}

pub(super) fn parse_connectable_ref(value: &str) -> Result<ConnectableRef, String> {
    match value {
        "track_input" => Ok(ConnectableRef::TrackInput),
        "track_output" => Ok(ConnectableRef::TrackOutput),
        _ => {
            if let Some(rest) = value.strip_prefix("child:") {
                return Ok(ConnectableRef::ChildTrack(rest.to_string()));
            }
            #[cfg(feature = "plugins")]
            if let Some(rest) = value.strip_prefix("clap_") {
                let id = rest
                    .parse()
                    .map_err(|_| format!("Invalid clap instance id: {rest}"))?;
                return Ok(ConnectableRef::ClapPlugin(id));
            }
            #[cfg(feature = "plugins")]
            if let Some(rest) = value.strip_prefix("vst3_") {
                let id = rest
                    .parse()
                    .map_err(|_| format!("Invalid vst3 instance id: {rest}"))?;
                return Ok(ConnectableRef::Vst3Plugin(id));
            }
            #[cfg(all(unix, feature = "plugins"))]
            if let Some(rest) = value.strip_prefix("lv2_") {
                let id = rest
                    .parse()
                    .map_err(|_| format!("Invalid lv2 instance id: {rest}"))?;
                return Ok(ConnectableRef::Lv2Plugin(id));
            }
            Err(format!("Unsupported connectable ref: {value}"))
        }
    }
}

pub(super) fn parse_track_connectable(
    mut args: OscArgs<'_>,
    connect: bool,
    kind: Kind,
) -> Result<Action, String> {
    let track_name = args.next_string()?;
    let from = parse_connectable_ref(&args.next_string()?)?;
    let from_port = args.next_int()? as usize;
    let to = parse_connectable_ref(&args.next_string()?)?;
    let to_port = args.next_int()? as usize;
    if connect {
        match kind {
            Kind::Audio => Ok(Action::TrackConnectAudio {
                track_name,
                from,
                from_port,
                to,
                to_port,
            }),
            Kind::MIDI => Ok(Action::TrackConnectMidi {
                track_name,
                from,
                from_port,
                to,
                to_port,
            }),
        }
    } else {
        match kind {
            Kind::Audio => Ok(Action::TrackDisconnectAudio {
                track_name,
                from,
                from_port,
                to,
                to_port,
            }),
            Kind::MIDI => Ok(Action::TrackDisconnectMidi {
                track_name,
                from,
                from_port,
                to,
                to_port,
            }),
        }
    }
}

#[cfg(feature = "plugins")]
pub(super) fn parse_plugin_set_param(mut args: OscArgs<'_>) -> Result<Action, String> {
    let track_name = args.next_string()?;
    let format = args.next_string()?;
    let instance_id = args.next_int()? as usize;
    let param_id = args.next_int()? as u32;
    match format.as_str() {
        "clap" => {
            let value = args.next_double_or_float()?;
            Ok(Action::TrackSetClapParameter {
                track_name,
                instance_id,
                param_id,
                value,
            })
        }
        "vst3" => {
            let value = args.next_float()?;
            Ok(Action::TrackSetVst3Parameter {
                track_name,
                instance_id,
                param_id,
                value,
            })
        }
        #[cfg(all(target_os = "macos", feature = "plugins"))]
        "au" => {
            let value = args.next_float()?;
            Ok(Action::TrackSetAuParameter {
                track_name,
                instance_id,
                param_index: param_id,
                value,
            })
        }
        #[cfg(all(unix, feature = "plugins"))]
        "lv2" => {
            let index = param_id;
            let value = args.next_float()?;
            Ok(Action::TrackSetLv2ControlValue {
                track_name,
                instance_id,
                index,
                value,
            })
        }
        _ => Err(format!("Unsupported plugin format: {format}")),
    }
}

#[cfg(feature = "plugins")]
pub(super) fn parse_plugin_set_param_at(mut args: OscArgs<'_>) -> Result<Action, String> {
    let track_name = args.next_string()?;
    let format = args.next_string()?;
    let instance_id = args.next_int()? as usize;
    let param_id = args.next_int()? as u32;
    let value = args.next_double_or_float()?;
    let frame = args.next_int()? as u32;
    if format != "clap" {
        return Err(format!(
            "set_param_at only supports CLAP plugins, got: {format}"
        ));
    }
    Ok(Action::TrackSetClapParameterAt {
        track_name,
        instance_id,
        param_id,
        value,
        frame,
    })
}

#[cfg(feature = "plugins")]
pub(super) fn parse_clap_param_edit(mut args: OscArgs<'_>, begin: bool) -> Result<Action, String> {
    let track_name = args.next_string()?;
    let format = args.next_string()?;
    let instance_id = args.next_int()? as usize;
    let param_id = args.next_int()? as u32;
    let frame = args.next_int()? as u32;
    if format != "clap" {
        return Err(format!(
            "parameter edit gestures only support CLAP plugins, got: {format}"
        ));
    }
    if begin {
        Ok(Action::TrackBeginClapParameterEdit {
            track_name,
            instance_id,
            param_id,
            frame,
        })
    } else {
        Ok(Action::TrackEndClapParameterEdit {
            track_name,
            instance_id,
            param_id,
            frame,
        })
    }
}

#[cfg(feature = "plugins")]
pub(super) fn parse_vst3_graph_node(value: &str) -> Result<crate::message::Vst3GraphNode, String> {
    match value {
        "track_input" => Ok(crate::message::Vst3GraphNode::TrackInput),
        "track_output" => Ok(crate::message::Vst3GraphNode::TrackOutput),
        _ => {
            if let Some(rest) = value.strip_prefix("vst3_") {
                let id = rest
                    .parse()
                    .map_err(|_| format!("Invalid vst3 instance id: {rest}"))?;
                return Ok(crate::message::Vst3GraphNode::PluginInstance(id));
            }
            Err(format!("Unsupported VST3 graph node: {value}"))
        }
    }
}

#[cfg(feature = "plugins")]
pub(super) fn parse_vst3_graph_connection(
    mut args: OscArgs<'_>,
    connect: bool,
) -> Result<Action, String> {
    let track_name = args.next_string()?;
    let from_node = parse_vst3_graph_node(&args.next_string()?)?;
    let from_port = args.next_int()? as usize;
    let to_node = parse_vst3_graph_node(&args.next_string()?)?;
    let to_port = args.next_int()? as usize;
    if connect {
        Ok(Action::TrackConnectVst3Audio {
            track_name,
            from_node,
            from_port,
            to_node,
            to_port,
        })
    } else {
        Ok(Action::TrackDisconnectVst3Audio {
            track_name,
            from_node,
            from_port,
            to_node,
            to_port,
        })
    }
}

#[cfg(feature = "plugins")]
pub(super) fn parse_clip_plugin_set_param(mut args: OscArgs<'_>) -> Result<Action, String> {
    let track_name = args.next_string()?;
    let format = args.next_string()?;
    let clip_idx = args.next_int()? as usize;
    let instance_id = args.next_int()? as usize;
    let param_id = args.next_int()? as u32;
    match format.as_str() {
        "clap" => {
            let value = args.next_double_or_float()?;
            Ok(Action::ClipSetClapParameter {
                track_name,
                clip_idx,
                instance_id,
                param_id,
                value,
            })
        }
        #[cfg(all(unix, feature = "plugins"))]
        "lv2" => {
            let index = param_id;
            let value = args.next_float()?;
            Ok(Action::ClipSetLv2ControlValue {
                track_name,
                clip_idx,
                instance_id,
                index,
                value,
            })
        }
        _ => Err(format!("Unsupported clip plugin format: {format}")),
    }
}
