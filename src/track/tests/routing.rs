use super::*;

#[test]
fn default_audio_passthrough_uses_minimum_port_count() {
    let track = Track::new("t".to_string(), 1, 2, 0, 0, 64, 48_000.0);

    assert_eq!(track.audio.ins.len(), 1);
    assert_eq!(track.audio.outs.len(), 2);
    assert!(
        track.audio.outs[0]
            .connections()
            .iter()
            .any(|conn| Arc::ptr_eq(conn, &track.audio.ins[0]))
    );
    assert!(
        track.audio.outs[1]
            .connections()
            .iter()
            .any(|conn| Arc::ptr_eq(conn, &track.audio.ins[0]))
    );
}

#[test]
fn default_midi_passthrough_uses_minimum_port_count() {
    let track = Track::new("t".to_string(), 0, 0, 1, 2, 64, 48_000.0);

    assert_eq!(track.midi.ins.len(), 1);
    assert_eq!(track.midi.outs.len(), 2);
    assert!(
        track.midi.ins[0]
            .connections()
            .iter()
            .any(|conn| Arc::ptr_eq(conn, &track.midi.outs[0]))
    );
    assert!(
        track.midi.ins[0]
            .connections()
            .iter()
            .all(|conn| !Arc::ptr_eq(conn, &track.midi.outs[1]))
    );
}

#[cfg(feature = "plugins")]
#[test]
fn plugin_graph_includes_default_track_midi_passthrough() {
    let track = Track::new("t".to_string(), 0, 0, 1, 2, 64, 48_000.0);
    let connections = track.plugin_graph_connections();

    assert!(connections.iter().any(|c| {
        c.kind == Kind::MIDI
            && c.from_node == PluginGraphNode::TrackInput
            && c.from_port == 0
            && c.to_node == PluginGraphNode::TrackOutput
            && c.to_port == 0
    }));
    assert!(connections.iter().all(|c| {
        !(c.kind == Kind::MIDI
            && c.from_node == PluginGraphNode::TrackInput
            && c.from_port == 0
            && c.to_node == PluginGraphNode::TrackOutput
            && c.to_port == 1)
    }));
}

#[cfg(feature = "plugins")]
#[test]
fn disconnect_plugin_audio_removes_default_track_passthrough() {
    let mut track = Track::new("t".to_string(), 1, 1, 0, 0, 8, 48_000.0);

    track
        .disconnect_plugin_audio(
            PluginGraphNode::TrackInput,
            0,
            PluginGraphNode::TrackOutput,
            0,
        )
        .unwrap();

    assert!(
        track.audio.outs[0]
            .connections()
            .iter()
            .all(|conn| !Arc::ptr_eq(conn, &track.audio.ins[0]))
    );
    assert!(track.plugin_graph_connections().iter().all(|conn| {
        !(conn.kind == Kind::Audio
            && conn.from_node == PluginGraphNode::TrackInput
            && conn.from_port == 0
            && conn.to_node == PluginGraphNode::TrackOutput
            && conn.to_port == 0)
    }));
}

#[cfg(feature = "plugins")]
#[test]
fn connect_plugin_audio_recreates_default_track_passthrough() {
    let mut track = Track::new("t".to_string(), 1, 1, 0, 0, 8, 48_000.0);
    track
        .disconnect_plugin_audio(
            PluginGraphNode::TrackInput,
            0,
            PluginGraphNode::TrackOutput,
            0,
        )
        .unwrap();

    track
        .connect_plugin_audio(
            PluginGraphNode::TrackInput,
            0,
            PluginGraphNode::TrackOutput,
            0,
        )
        .unwrap();

    assert!(
        track.audio.outs[0]
            .connections()
            .iter()
            .any(|conn| Arc::ptr_eq(conn, &track.audio.ins[0]))
    );
}

#[cfg(feature = "plugins")]
#[test]
fn plugin_cycle_detection_assumes_track_passthrough() {
    let mut track = Track::new("t".to_string(), 1, 1, 1, 1, 8, 48_000.0);
    track.clear_default_passthrough();

    assert!(
        track
            .plugin_connected_neighbors(Kind::Audio, &PluginGraphNode::TrackInput)
            .contains(&PluginGraphNode::TrackOutput)
    );
    assert!(
        track
            .plugin_connected_neighbors(Kind::MIDI, &PluginGraphNode::TrackInput)
            .contains(&PluginGraphNode::TrackOutput)
    );
}

#[cfg(feature = "plugins")]
#[test]
fn disconnect_plugin_midi_removes_default_track_passthrough() {
    let mut track = Track::new("t".to_string(), 0, 0, 1, 1, 8, 48_000.0);

    track
        .disconnect_plugin_midi(
            PluginGraphNode::TrackInput,
            0,
            PluginGraphNode::TrackOutput,
            0,
        )
        .unwrap();

    assert!(
        track.midi.outs[0]
            .sources()
            .iter()
            .all(|source| !Arc::ptr_eq(source, &track.midi.ins[0]))
    );
    assert!(track.plugin_graph_connections().iter().all(|conn| {
        !(conn.kind == Kind::MIDI
            && conn.from_node == PluginGraphNode::TrackInput
            && conn.from_port == 0
            && conn.to_node == PluginGraphNode::TrackOutput
            && conn.to_port == 0)
    }));
}

#[cfg(feature = "plugins")]
#[test]
fn connect_plugin_midi_recreates_default_track_passthrough() {
    let mut track = Track::new("t".to_string(), 0, 0, 1, 1, 8, 48_000.0);
    track
        .disconnect_plugin_midi(
            PluginGraphNode::TrackInput,
            0,
            PluginGraphNode::TrackOutput,
            0,
        )
        .unwrap();

    track
        .connect_plugin_midi(
            PluginGraphNode::TrackInput,
            0,
            PluginGraphNode::TrackOutput,
            0,
        )
        .unwrap();

    assert!(
        track.midi.outs[0]
            .sources()
            .iter()
            .any(|source| Arc::ptr_eq(source, &track.midi.ins[0]))
    );
}
