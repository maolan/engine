use super::*;

#[test]
#[cfg_attr(miri, ignore = "Timestretch DSP uses platform FFI unsupported by Miri")]
fn audio_groove_renders_buffered_clip() {
    check_buffered_audio_groove(1);
    check_buffered_audio_groove(2);
}

fn check_buffered_audio_groove(channels: usize) {
    let mut track = Track::new("t".to_string(), channels, channels, 0, 0, 256, 48_000.0);
    let samples = (0..24_000)
        .flat_map(|index| {
            let sample = (index as f32 * 0.01).sin();
            [sample, -sample].into_iter().take(channels)
        })
        .collect();
    track.insert_audio_clip_buffer_for_test(
        "clip.wav",
        Arc::new(AudioClipBuffer::Buffered { channels, samples }),
    );
    let mut clip = AudioClip::new("clip.wav".to_string(), 0, 12_000);
    clip.id = "grooved".to_string();
    clip.fade_enabled = false;
    clip.groove = Some(crate::groove::GrooveSettings::default());
    let mut out = Vec::new();
    #[cfg(feature = "plugins")]
    let mut active_clip_plugin_keys = std::collections::HashSet::new();

    track
        .render_audio_clip_segment(
            &clip,
            0,
            0,
            256,
            #[cfg(feature = "plugins")]
            &mut active_clip_plugin_keys,
            &mut out,
        )
        .expect("first grooved block");
    track
        .render_audio_clip_segment(
            &clip,
            0,
            256,
            256,
            #[cfg(feature = "plugins")]
            &mut active_clip_plugin_keys,
            &mut out,
        )
        .expect("second grooved block");

    assert_eq!(out.len(), channels);
    if channels == 2 {
        assert_eq!(out[1].len(), 256);
        assert!(
            out[0]
                .iter()
                .zip(&out[1])
                .all(|(left, right)| *left == -*right)
        );
    }
    assert_eq!(out[0].len(), 256);
    assert!(out[0].iter().all(|sample| sample.is_finite()));
    assert!(out[0].iter().any(|sample| sample.abs() > f32::EPSILON));
}

#[test]
fn midi_groove_delays_events_into_later_render_blocks() {
    let mut track = Track::new("t".to_string(), 0, 0, 1, 1, 1024, 48_000.0);
    track.set_disk_monitor(vec![true]);
    let mut clip = crate::midi::clip::MIDIClip::new("clip.mid".to_string(), 0, 12_000);
    clip.id = "grooved".to_string();
    clip.groove = Some(crate::groove::GrooveSettings {
        template: Some(Box::new(crate::groove::GrooveTemplate {
            name: "Test".to_string(),
            length_beats: 1.0,
            notes: [0.0, 0.36, 0.5, 0.75]
                .into_iter()
                .map(|time_beats| crate::groove::GrooveNote {
                    time_beats,
                    velocity: 100.0,
                })
                .collect(),
        })),
        ..crate::groove::GrooveSettings::default()
    });
    track.rt.midi_clip_cache.insert(
        "clip.mid".to_string(),
        Arc::new(vec![
            (6_000, vec![0x90, 60, 100]),
            (6_100, vec![0x80, 60, 64]),
        ]),
    );
    let mut events = vec![Vec::new()];

    track.collect_midi_clip_events_recursive(&clip, 0, &mut events, 1024, &[(8_192, 9_216, 0)]);

    assert_eq!(events[0].len(), 2);
    assert_eq!(events[0][0].frame, 448);
    assert_eq!(events[0][1].frame, 504);
}
