#[cfg(feature = "plugins")]
use super::*;
#[cfg(feature = "plugins")]
#[test]
fn disconnecting_one_stereo_internal_channel_mutes_only_that_channel() {
    let mut track = Track::new("t".to_string(), 2, 2, 0, 0, 8, 48_000.0);
    let left = [0.25, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0];
    let right = [0.75, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0];
    track.set_input_monitor(vec![true; 2]);
    track.set_disk_monitor(vec![false; 2]);

    track.process_with_audio_input_blocks(&[&left, &right]);
    let out_l = track.last_audio_outputs()[0].clone();
    let out_r = track.last_audio_outputs()[1].clone();
    assert_eq!(out_l[0], 0.25);
    assert_eq!(out_r[0], 0.75);

    track
        .disconnect_plugin_audio(
            PluginGraphNode::TrackInput,
            1,
            PluginGraphNode::TrackOutput,
            1,
        )
        .unwrap();
    track.process_with_audio_input_blocks(&[&left, &right]);
    let out_l = track.last_audio_outputs()[0].clone();
    let out_r = track.last_audio_outputs()[1].clone();
    assert_eq!(out_l[0], 0.25);
    assert_eq!(out_r[0], 0.0);
}

#[cfg(feature = "plugins")]
#[test]
fn direct_clip_graph_passthrough_is_audible_with_input_monitor_off() {
    let graph = serde_json::json!({
        "plugins": [],
        "connections": [
            {
                "from_node": {"type":"track_input"},
                "from_port": 0,
                "to_node": {"type":"track_output"},
                "to_port": 0,
                "kind": "audio"
            }
        ]
    });
    let outputs = Track::process_direct_clip_graph(&graph, &[vec![0.5, -0.25]], 2);
    assert_eq!(outputs, vec![vec![0.5, -0.25]]);
}

#[cfg(feature = "plugins")]
#[test]
fn direct_clip_graph_accepts_legacy_string_track_nodes() {
    let graph = serde_json::json!({
        "plugins": [],
        "connections": [
            {
                "from_node": "TrackInput",
                "from_port": 0,
                "to_node": "TrackOutput",
                "to_port": 0,
                "kind": "Audio"
            }
        ]
    });
    let outputs = Track::process_direct_clip_graph(&graph, &[vec![0.5, -0.25]], 2);
    assert_eq!(outputs, vec![vec![0.5, -0.25]]);
}

#[cfg(feature = "plugins")]
#[test]
fn direct_clip_graph_empty_connections_produces_silence() {
    let graph = serde_json::json!({
        "plugins": [],
        "connections": []
    });
    let outputs = Track::process_direct_clip_graph(&graph, &[vec![0.5, -0.25]], 2);
    assert_eq!(outputs, vec![vec![0.0, 0.0]]);
}

#[cfg(feature = "plugins")]
#[test]
fn direct_clip_graph_respects_connection_port_fields_for_stereo() {
    let graph = serde_json::json!({
        "plugins": [],
        "connections": [
            {
                "from_node": {"type":"track_input"},
                "from_port": 0,
                "to_node": {"type":"track_output"},
                "to_port": 0,
                "kind": "audio"
            },
            {
                "from_node": {"type":"track_input"},
                "from_port": 1,
                "to_node": {"type":"track_output"},
                "to_port": 1,
                "kind": "audio"
            }
        ]
    });
    let outputs = Track::process_direct_clip_graph(&graph, &[vec![0.25, 0.0], vec![0.75, 0.0]], 2);
    assert_eq!(outputs, vec![vec![0.25, 0.0], vec![0.75, 0.0]]);
}

#[cfg(feature = "plugins")]
#[test]
fn direct_clip_graph_ignores_non_audio_and_non_track_io_connections() {
    let graph = serde_json::json!({
        "plugins": [],
        "connections": [
            {
                "from_node": {"type":"track_input"},
                "from_port": 0,
                "to_node": {"type":"track_output"},
                "to_port": 0,
                "kind": "midi"
            },
            {
                "from_node": {"type":"plugin", "plugin_index": 0},
                "from_port": 0,
                "to_node": {"type":"track_output"},
                "to_port": 0,
                "kind": "audio"
            }
        ]
    });
    let outputs = Track::process_direct_clip_graph(&graph, &[vec![0.5, -0.25]], 2);
    assert_eq!(outputs, vec![vec![0.0, 0.0]]);
}

#[cfg(feature = "plugins")]
#[test]
fn clip_graph_uses_plugin_runtime_only_when_plugins_are_present() {
    let no_plugins = serde_json::json!({
        "plugins": [],
        "connections": []
    });
    let with_plugin = serde_json::json!({
        "plugins": [
            {"format":"LV2","uri":"http://example.test/plugin"}
        ],
        "connections": []
    });

    assert!(!Track::clip_graph_uses_plugin_runtime(&no_plugins));
    assert!(Track::clip_graph_uses_plugin_runtime(&with_plugin));
}

#[cfg(feature = "plugins")]
#[test]
fn clip_plugin_runtime_key_changes_when_graph_changes() {
    let mut clip = crate::audio::clip::AudioClip::new("clip.wav".to_string(), 0, 128);
    clip.plugin_graph_json = Some(serde_json::json!({
        "plugins": [],
        "connections": [
            {
                "from_node": {"type":"track_input"},
                "from_port": 0,
                "to_node": {"type":"track_output"},
                "to_port": 0,
                "kind": "audio"
            }
        ]
    }));
    let key_before = Track::clip_plugin_runtime_key(&clip, 2, 2);

    clip.plugin_graph_json = Some(serde_json::json!({
        "plugins": [],
        "connections": []
    }));
    let key_after = Track::clip_plugin_runtime_key(&clip, 2, 2);

    assert_ne!(key_before, key_after);
}

#[cfg(feature = "plugins")]
#[test]
fn clip_plugin_runtime_key_changes_when_channel_shape_changes() {
    let mut clip = crate::audio::clip::AudioClip::new("clip.wav".to_string(), 0, 128);
    clip.plugin_graph_json = Some(serde_json::json!({
        "plugins": [],
        "connections": []
    }));

    let stereo_key = Track::clip_plugin_runtime_key(&clip, 2, 2);
    let mono_key = Track::clip_plugin_runtime_key(&clip, 1, 1);

    assert_ne!(stereo_key, mono_key);
}
