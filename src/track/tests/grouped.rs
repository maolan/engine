use super::*;

#[test]
fn grouped_audio_playback_sums_child_buffers() {
    let mut track = Track::new("t".to_string(), 1, 1, 0, 0, 8, 48_000.0);
    track.set_input_monitor(vec![false]);
    track.set_disk_monitor(vec![true]);

    let mut active_child = AudioClip::new("active".to_string(), 0, 4);
    active_child.fade_enabled = false;
    let mut muted_child = AudioClip::new("muted".to_string(), 0, 4);
    muted_child.fade_enabled = false;
    muted_child.muted = true;

    let mut group = AudioClip::new("group".to_string(), 0, 4);
    group.fade_enabled = false;
    group.grouped_clips = vec![active_child, muted_child];
    track.audio.push_clip(group);
    track.rt.audio_clip_cache.insert(
        "active".to_string(),
        Arc::new(AudioClipBuffer::Buffered {
            channels: 1,
            samples: vec![0.6, 0.0, 0.0, 0.0],
        }),
    );
    track.rt.audio_clip_cache.insert(
        "muted".to_string(),
        Arc::new(AudioClipBuffer::Buffered {
            channels: 1,
            samples: vec![0.9, 0.0, 0.0, 0.0],
        }),
    );

    track.process();

    let out = track.last_audio_outputs()[0].clone();
    assert_eq!(out[0], 1.5);
}

#[cfg(feature = "plugins")]
#[test]
fn direct_clip_graph_ignores_malformed_track_nodes() {
    let graph = serde_json::json!({
        "plugins": [],
        "connections": [
            {
                "from_node": {"type":"track_input"},
                "from_port": 0,
                "to_node": {"type":"unknown"},
                "to_port": 0,
                "kind": "audio"
            }
        ]
    });
    let outputs = Track::process_direct_clip_graph(&graph, &[vec![0.5, -0.25]], 2);
    assert_eq!(outputs, vec![vec![0.0, 0.0]]);
}

fn audio_layer(
    name: &str,
    kind: crate::message::AudioClipLayerKind,
    clip: AudioClip,
) -> crate::audio::clip::AudioClipLayer {
    crate::audio::clip::AudioClipLayer {
        id: name.to_string(),
        name: name.to_string(),
        role: None,
        color: None,
        kind,
        muted: false,
        solo: false,
        donor_point_indices: Vec::new(),
        clip,
    }
}

#[test]
fn layered_audio_playback_sums_all_active_layers() {
    let mut track = Track::new("t".to_string(), 1, 1, 0, 0, 8, 48_000.0);
    track.set_input_monitor(vec![false]);
    track.set_disk_monitor(vec![true]);

    let mut group = AudioClip::new("choir".to_string(), 0, 4);
    group.fade_enabled = false;
    for (name, sample) in [("soprano", 0.6), ("alto", 0.4), ("residual", 0.1)] {
        let mut clip = AudioClip::new(name.to_string(), 0, 4);
        clip.fade_enabled = false;
        let layer = audio_layer(
            name,
            if name == "residual" {
                crate::message::AudioClipLayerKind::Residual
            } else {
                crate::message::AudioClipLayerKind::Separated
            },
            clip,
        );
        group.layers.push(layer);
        track.rt.audio_clip_cache.insert(
            name.to_string(),
            Arc::new(AudioClipBuffer::Buffered {
                channels: 1,
                samples: vec![sample, 0.0, 0.0, 0.0],
            }),
        );
    }
    track.audio.push_clip(group);

    track.process();

    let out = track.last_audio_outputs()[0].clone();
    assert_eq!(out[0], 1.1);
}

#[test]
fn layered_audio_playback_honors_solo_and_mute() {
    let mut track = Track::new("t".to_string(), 1, 1, 0, 0, 8, 48_000.0);
    track.set_input_monitor(vec![false]);
    track.set_disk_monitor(vec![true]);

    let mut group = AudioClip::new("choir".to_string(), 0, 4);
    group.fade_enabled = false;
    for (name, sample) in [("soprano", 0.5), ("alto", 0.7), ("tenor", 0.9)] {
        let mut clip = AudioClip::new(name.to_string(), 0, 4);
        clip.fade_enabled = false;
        let mut layer = audio_layer(name, crate::message::AudioClipLayerKind::Separated, clip);
        layer.muted = name == "alto";
        layer.solo = name == "tenor";
        group.layers.push(layer);
        track.rt.audio_clip_cache.insert(
            name.to_string(),
            Arc::new(AudioClipBuffer::Buffered {
                channels: 1,
                samples: vec![sample, 0.0, 0.0, 0.0],
            }),
        );
    }
    track.audio.push_clip(group);

    track.process();

    let out = track.last_audio_outputs()[0].clone();
    assert_eq!(out[0], 0.9);
}
