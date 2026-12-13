use super::*;

#[test]
fn folder_output_passes_child_session_clip_audio() {
    let mut child = Track::new("child".to_string(), 1, 1, 0, 0, 8, 48_000.0);
    child.set_input_monitor(vec![false]);
    child.set_disk_monitor(vec![true]);
    child.rt.clip_playback_enabled = false;
    child.rt.session_clip_playback_enabled = true;

    let mut clip = AudioClip::new("session_clip".to_string(), 1000, 1004);
    clip.id = "clip-1".to_string();
    clip.fade_enabled = false;
    child.audio.push_clip(clip);
    child.rt.audio_clip_cache.insert(
        "session_clip".to_string(),
        Arc::new(AudioClipBuffer::Buffered {
            channels: 1,
            samples: vec![0.1, 0.2, 0.3, 0.4],
        }),
    );
    child.schedule_session_launch(crate::track::PendingSessionLaunch {
        scene_index: 0,
        clip_id: "clip-1".to_string(),
        kind: Kind::Audio,
        launch_at_sample: 0,
        loop_enabled: true,
        loop_start_samples: 0,
        loop_end_samples: 0,
    });

    child.process();
    assert_eq!(child.last_audio_outputs()[0][0], 0.1);
    let child_source = child.last_audio_outputs()[0].clone();

    let mut folder = Track::new_folder("folder".to_string(), 1, 1, 0, 0, 8, 48_000.0);
    folder.rt.clip_playback_enabled = false;
    folder.rt.session_clip_playback_enabled = true;
    let child_arc = Arc::new(child);
    let child_out_key = {
        let child_lock = child_arc.lock();
        AudioIO::connect(&child_lock.audio.outs[0], &folder.audio.outs[0]);
        Arc::as_ptr(&child_lock.audio.outs[0]) as usize
    };
    folder.child_tracks.push(child_arc);
    let mut folder_output_buffers = [vec![0.0_f32; 8]];
    let mut folder_outputs = folder_output_buffers
        .iter_mut()
        .map(|buffer| buffer.as_mut_slice())
        .collect::<Vec<_>>();
    folder.process_folder_output_with_audio_buffers(
        &mut folder_outputs,
        &[(child_out_key, child_source.as_slice(), 0)],
    );

    let folder_out = folder.last_audio_outputs()[0].clone();
    assert!(
        folder_out.iter().any(|&s| s > 0.0),
        "folder output should carry child session clip audio, got {:?}",
        folder_out
    );
}
