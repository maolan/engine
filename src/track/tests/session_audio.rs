use super::*;

#[test]
fn session_audio_launch_plays_referenced_clip() {
    let mut track = Track::new("t".to_string(), 1, 1, 0, 0, 8, 48_000.0);
    track.set_input_monitor(vec![false]);
    track.set_disk_monitor(vec![true]);
    track.rt.clip_playback_enabled = true;

    // Place the arrangement clip far after the current transport so only the
    // session playback path contributes audio.
    let mut clip = AudioClip::new("session_clip".to_string(), 1000, 1004);
    clip.id = "clip-1".to_string();
    clip.fade_enabled = false;
    track.audio.push_clip(clip);

    track.rt.audio_clip_cache.insert(
        "session_clip".to_string(),
        Arc::new(AudioClipBuffer::Buffered {
            channels: 1,
            samples: vec![0.8, 0.0, 0.0, 0.0],
        }),
    );

    track.schedule_session_launch(crate::track::PendingSessionLaunch {
        scene_index: 0,
        clip_id: "clip-1".to_string(),
        kind: Kind::Audio,
        launch_at_sample: 0,
        loop_enabled: false,
        loop_start_samples: 0,
        loop_end_samples: 0,
    });

    track.process();

    let out = track.last_audio_outputs()[0].clone();
    assert_eq!(out[0], 0.8);
}

#[test]
fn session_audio_stop_at_boundary_halts_playback() {
    let mut track = Track::new("t".to_string(), 1, 1, 0, 0, 8, 48_000.0);
    track.set_input_monitor(vec![false]);
    track.set_disk_monitor(vec![true]);
    track.rt.clip_playback_enabled = true;

    let mut clip = AudioClip::new("session_clip".to_string(), 1000, 1016);
    clip.id = "clip-1".to_string();
    clip.fade_enabled = false;
    track.audio.push_clip(clip);

    track.rt.audio_clip_cache.insert(
        "session_clip".to_string(),
        Arc::new(AudioClipBuffer::Buffered {
            channels: 1,
            samples: vec![0.5; 16],
        }),
    );

    track.schedule_session_launch(crate::track::PendingSessionLaunch {
        scene_index: 0,
        clip_id: "clip-1".to_string(),
        kind: Kind::Audio,
        launch_at_sample: 0,
        loop_enabled: false,
        loop_start_samples: 0,
        loop_end_samples: 0,
    });

    track.process();
    assert_eq!(track.rt.playing_session_clips.len(), 1);
    assert_eq!(track.rt.playing_session_clips[0].play_position_samples, 8);

    track.rt.transport_sample = 8;
    track.schedule_session_stop(0, 8);
    track.process();

    assert!(track.rt.playing_session_clips.is_empty());
}

#[test]
fn session_audio_loop_repeats_clip_content() {
    let mut track = Track::new("t".to_string(), 1, 1, 0, 0, 8, 48_000.0);
    track.set_input_monitor(vec![false]);
    track.set_disk_monitor(vec![true]);
    track.rt.clip_playback_enabled = true;

    let mut clip = AudioClip::new("session_clip".to_string(), 1000, 1004);
    clip.id = "clip-1".to_string();
    clip.fade_enabled = false;
    track.audio.push_clip(clip);

    track.rt.audio_clip_cache.insert(
        "session_clip".to_string(),
        Arc::new(AudioClipBuffer::Buffered {
            channels: 1,
            samples: vec![0.1, 0.2, 0.3, 0.4],
        }),
    );

    track.schedule_session_launch(crate::track::PendingSessionLaunch {
        scene_index: 0,
        clip_id: "clip-1".to_string(),
        kind: Kind::Audio,
        launch_at_sample: 0,
        loop_enabled: true,
        loop_start_samples: 0,
        loop_end_samples: 4,
    });

    track.process();

    let out = track.last_audio_outputs()[0].clone();
    assert_eq!(out[0], 0.1);
    assert_eq!(out[1], 0.2);
    assert_eq!(out[2], 0.3);
    assert_eq!(out[3], 0.4);
    assert_eq!(out[4], 0.1);
    assert_eq!(out[5], 0.2);
    assert_eq!(out[6], 0.3);
    assert_eq!(out[7], 0.4);
}

#[test]
fn session_audio_loop_with_zero_end_loops_full_clip() {
    let mut track = Track::new("t".to_string(), 1, 1, 0, 0, 8, 48_000.0);
    track.set_input_monitor(vec![false]);
    track.set_disk_monitor(vec![true]);
    track.rt.clip_playback_enabled = true;

    let mut clip = AudioClip::new("session_clip".to_string(), 1000, 1004);
    clip.id = "clip-1".to_string();
    clip.fade_enabled = false;
    track.audio.push_clip(clip);

    track.rt.audio_clip_cache.insert(
        "session_clip".to_string(),
        Arc::new(AudioClipBuffer::Buffered {
            channels: 1,
            samples: vec![0.1, 0.2, 0.3, 0.4],
        }),
    );

    track.schedule_session_launch(crate::track::PendingSessionLaunch {
        scene_index: 0,
        clip_id: "clip-1".to_string(),
        kind: Kind::Audio,
        launch_at_sample: 0,
        loop_enabled: true,
        loop_start_samples: 0,
        loop_end_samples: 0,
    });

    track.process();

    let out = track.last_audio_outputs()[0].clone();
    assert_eq!(out[0], 0.1);
    assert_eq!(out[1], 0.2);
    assert_eq!(out[2], 0.3);
    assert_eq!(out[3], 0.4);
    assert_eq!(out[4], 0.1);
    assert_eq!(out[5], 0.2);
    assert_eq!(out[6], 0.3);
    assert_eq!(out[7], 0.4);
}

#[test]
fn session_multiple_clips_mix_together() {
    let mut track = Track::new("t".to_string(), 1, 1, 0, 0, 8, 48_000.0);
    track.set_input_monitor(vec![false]);
    track.set_disk_monitor(vec![true]);
    track.rt.clip_playback_enabled = true;

    let mut clip1 = AudioClip::new("clip1".to_string(), 1000, 1004);
    clip1.id = "id1".to_string();
    clip1.fade_enabled = false;
    track.audio.push_clip(clip1);

    let mut clip2 = AudioClip::new("clip2".to_string(), 1000, 1004);
    clip2.id = "id2".to_string();
    clip2.fade_enabled = false;
    track.audio.push_clip(clip2);

    track.rt.audio_clip_cache.insert(
        "clip1".to_string(),
        Arc::new(AudioClipBuffer::Buffered {
            channels: 1,
            samples: vec![0.5, 0.0, 0.0, 0.0],
        }),
    );
    track.rt.audio_clip_cache.insert(
        "clip2".to_string(),
        Arc::new(AudioClipBuffer::Buffered {
            channels: 1,
            samples: vec![0.3, 0.0, 0.0, 0.0],
        }),
    );

    track.schedule_session_launch(crate::track::PendingSessionLaunch {
        scene_index: 0,
        clip_id: "id1".to_string(),
        kind: Kind::Audio,
        launch_at_sample: 0,
        loop_enabled: false,
        loop_start_samples: 0,
        loop_end_samples: 0,
    });
    track.schedule_session_launch(crate::track::PendingSessionLaunch {
        scene_index: 1,
        clip_id: "id2".to_string(),
        kind: Kind::Audio,
        launch_at_sample: 0,
        loop_enabled: false,
        loop_start_samples: 0,
        loop_end_samples: 0,
    });

    track.process();

    let out = track.last_audio_outputs()[0].clone();
    assert_eq!(out[0], 0.8);
}
