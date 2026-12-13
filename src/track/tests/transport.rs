use super::*;

#[test]
fn transport_timing_and_loop_config_clamp_invalid_values() {
    let mut track = Track::new("t".to_string(), 1, 1, 0, 0, 8, 48_000.0);

    track.set_transport_timing(0.0, 0, 0);
    assert_eq!(track.rt.tempo_bpm, 1.0);
    assert_eq!(track.rt.tsig_num, 1);
    assert_eq!(track.rt.tsig_denom, 1);

    track.set_loop_config(true, Some((128, 256)));
    assert!(track.rt.loop_enabled);
    assert_eq!(track.rt.loop_range_samples, Some((128, 256)));
}

#[test]
fn metronome_synthesis_reaches_track_output_port() {
    let mut track = Track::new("metronome".to_string(), 0, 1, 0, 0, 512, 48_000.0);
    track.set_metronome_enabled(true);
    track.set_transport_timing(120.0, 4, 4);
    track.set_clip_playback_enabled(true);
    track.rt.transport_sample = 0;
    let (source, _) = track.ensure_metronome_source(512);
    assert!(source.is_some());

    // Mirror the worker's Track-task seeding: `sources` holds only the
    // audio-input placeholders (none here) — the metronome side-output is
    // passed separately.
    let mut side = vec![0.0_f32; 512];
    let mut out = vec![0.0_f32; 512];
    let mut inputs: Vec<&mut [f32]> = Vec::new();
    let mut outputs: Vec<&mut [f32]> = vec![&mut out];
    let mut sources: Vec<(usize, &[f32], usize)> = Vec::new();
    track.process_render_block_with_audio_buffers_and_metronome(
        &mut inputs,
        &mut outputs,
        &mut sources,
        Some(&mut side),
    );

    let side_peak = side.iter().fold(0.0_f32, |acc, s| acc.max(s.abs()));
    let out_peak = out.iter().fold(0.0_f32, |acc, s| acc.max(s.abs()));
    assert!(side_peak > 0.0, "metronome side buffer is silent");
    assert!(out_peak > 0.0, "metronome output port is silent");
}

#[test]
fn cycle_segments_wrap_across_loop_boundary() {
    let mut track = Track::new("t".to_string(), 1, 1, 0, 0, 8, 48_000.0);
    track.rt.transport_sample = 14;
    track.rt.loop_enabled = true;
    track.rt.loop_range_samples = Some((10, 16));

    let segments = track.cycle_segments(6);
    assert_eq!(segments, vec![(14, 16, 0), (10, 14, 2)]);
}

#[test]
fn offline_bounce_restores_transport_and_monitor_state() {
    let mut track = Track::new("t".to_string(), 1, 1, 0, 0, 8, 48_000.0);
    track.rt.transport_sample = 123;
    track.set_disk_monitor(vec![false]);
    track.set_input_monitor(vec![true]);
    track.rt.clip_playback_enabled = false;
    track.set_output_enabled(false);
    track.rt.loop_enabled = true;
    track.rt.loop_range_samples = Some((32, 64));
    track.armed.store(true, Ordering::Relaxed);
    track.rt.pending_hw_midi_out_events.push(HwMidiOutEvent {
        port: 0,
        event: crate::midi::io::MidiEvent::new(0, vec![0x90, 60, 100]),
    });

    let (channels, rendered) = track.offline_bounce_interleaved(0, 4);
    assert_eq!(channels, 1);
    assert_eq!(rendered.len(), 4);

    assert_eq!(track.rt.transport_sample, 123);
    assert!(!track.disk_monitor().first().copied().unwrap_or(false));
    assert!(track.input_monitor().first().copied().unwrap_or(false));
    assert!(!track.rt.clip_playback_enabled);
    assert!(!track.output_enabled());
    assert!(track.rt.loop_enabled);
    assert_eq!(track.rt.loop_range_samples, Some((32, 64)));
    assert!(track.armed());
    assert_eq!(track.rt.pending_hw_midi_out_events.len(), 1);
}

#[test]
fn midi_only_track_clip_playback_generates_hw_midi_events() {
    let mut track = Track::new("t".to_string(), 0, 0, 1, 1, 8, 48_000.0);
    track.set_disk_monitor(vec![true]);
    track.rt.clip_playback_enabled = true;
    track.midi.push_clip(crate::midi::clip::MIDIClip::new(
        "clip.mid".to_string(),
        0,
        8,
    ));
    track.rt.midi_clip_cache.insert(
        "clip.mid".to_string(),
        Arc::new(vec![(0, vec![0x90, 60, 100])]),
    );

    track.process();

    assert_eq!(track.rt.pending_hw_midi_out_events.len(), 2);
    assert_eq!(track.rt.pending_hw_midi_out_events[0].port, 0);
    assert_eq!(
        track.rt.pending_hw_midi_out_events[0].event,
        crate::midi::io::MidiEvent::new(0, vec![0x90, 60, 100])
    );
    assert_eq!(
        track.rt.pending_hw_midi_out_events[1].event,
        crate::midi::io::MidiEvent::new(7, vec![0x80, 60, 64])
    );
}
