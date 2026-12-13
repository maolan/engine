use super::*;

#[cfg_attr(
    all(miri, any(target_os = "freebsd", target_os = "macos")),
    ignore = "Tokio runtime uses kqueue, which Miri does not support on FreeBSD or macOS"
)]
#[test]
fn reset_meters_after_stop_decays_to_silence_over_one_second() {
    let (mut engine, _client_rx) = make_engine_with_client();
    insert_track(
        &mut engine,
        Track::new("track".to_string(), 1, 1, 0, 0, 64, 48_000.0),
    );
    engine.meters.hw_out_peak_hold_linear = vec![1.0];
    engine
        .meters
        .track_meter_linear_by_track
        .insert("track".to_string(), vec![1.0]);

    engine.reset_meters_after_stop();

    assert!(engine.meters.meter_decay_after_stop.is_some());
    assert!(engine.meters.latest_hw_out_meter_db[0] > -0.1);
    assert!(engine.meters.latest_track_meter_snapshot[0].1[0] > -0.1);

    engine
        .meters
        .meter_decay_after_stop
        .as_mut()
        .expect("meter decay")
        .started_at = Instant::now() - Duration::from_millis(500);
    engine.update_meter_decay_after_stop();

    assert!(
        engine.meters.latest_hw_out_meter_db[0] < -5.5
            && engine.meters.latest_hw_out_meter_db[0] > -6.5
    );
    assert!(
        engine.meters.latest_track_meter_snapshot[0].1[0] < -5.5
            && engine.meters.latest_track_meter_snapshot[0].1[0] > -6.5
    );

    engine
        .meters
        .meter_decay_after_stop
        .as_mut()
        .expect("meter decay")
        .started_at = Instant::now() - Duration::from_millis(1_100);
    engine.update_meter_decay_after_stop();

    assert!(engine.meters.meter_decay_after_stop.is_none());
    assert_eq!(engine.meters.latest_hw_out_meter_db.as_slice(), &[-90.0]);
    assert_eq!(
        engine.meters.latest_track_meter_snapshot[0].1.as_slice(),
        &[-90.0]
    );
}

#[cfg_attr(
    all(miri, any(target_os = "freebsd", target_os = "macos")),
    ignore = "Tokio runtime uses kqueue, which Miri does not support on FreeBSD or macOS"
)]
#[cfg_attr(
    all(miri, target_os = "windows"),
    ignore = "Tokio runtime uses Windows IOCP, which Miri does not support"
)]
#[tokio::test]
async fn same_track_audio_connect_creates_internal_passthrough() {
    let (mut engine, _client_rx) = make_engine_with_client();
    let mut track = Track::new("Synth".to_string(), 2, 2, 0, 0, 64, 48_000.0);
    track.clear_default_passthrough();
    insert_track(&mut engine, track);

    engine
        .handle_connect("Synth", 0, "Synth", 0, Kind::Audio)
        .await;

    let state = engine.state.lock();
    let track = state.tracks.get("Synth").unwrap().lock();
    assert!(
        track.audio.outs[0]
            .connections()
            .iter()
            .any(|conn| std::sync::Arc::ptr_eq(conn, &track.audio.ins[0]))
    );
}

#[cfg_attr(
    all(miri, any(target_os = "freebsd", target_os = "macos")),
    ignore = "Tokio runtime uses kqueue, which Miri does not support on FreeBSD or macOS"
)]
#[cfg_attr(
    all(miri, target_os = "windows"),
    ignore = "Tokio runtime uses Windows IOCP, which Miri does not support"
)]
#[tokio::test]
async fn same_track_midi_connect_creates_internal_passthrough() {
    let (mut engine, _client_rx) = make_engine_with_client();
    let mut track = Track::new("Synth".to_string(), 0, 0, 1, 1, 64, 48_000.0);
    track.clear_default_passthrough();
    insert_track(&mut engine, track);

    engine
        .handle_connect("Synth", 0, "Synth", 0, Kind::MIDI)
        .await;

    let state = engine.state.lock();
    let track = state.tracks.get("Synth").unwrap().lock();
    assert!(
        track.midi.outs[0]
            .sources()
            .iter()
            .any(|source| std::sync::Arc::ptr_eq(source, &track.midi.ins[0]))
    );
}

#[cfg_attr(
    all(miri, any(target_os = "freebsd", target_os = "macos")),
    ignore = "Tokio runtime uses kqueue, which Miri does not support on FreeBSD or macOS"
)]
#[cfg_attr(
    all(miri, target_os = "windows"),
    ignore = "Tokio runtime uses Windows IOCP, which Miri does not support"
)]
#[tokio::test]
async fn folder_inner_connections_restore_like_session_load() {
    use crate::connectable::ConnectableRef;

    let (mut engine, _client_rx) = make_engine_with_client();
    engine.hw_driver_info = Some(HwDriverInfo {
        cycle_samples: 128,
        sample_rate: 48_000,
        input_channels: 1,
        output_channels: 2,
        sample_bits: 32,
        frame_size_bytes: 4,
        capture_buffer_frames: 512,
        fresh_capture: true,
    });

    // The session's track list, in saved order, with saved port counts.
    let tracks = [
        ("metronome", 0, 1, false),
        ("rec", 1, 1, false),
        ("guitar 1", 0, 2, true),
        ("left 1", 1, 1, false),
        ("right 1", 1, 1, false),
        ("left 2", 1, 1, false),
        ("right 2", 1, 1, false),
    ];
    for (name, audio_ins, audio_outs, folder) in tracks {
        engine
            .handle_add_track(Action::AddTrack {
                name: name.to_string(),
                audio_ins,
                audio_outs,
                midi_ins: 0,
                midi_outs: 0,
                folder,
                mixosc_addr: None,
            })
            .await;
    }
    engine
        .handle_track_set_folder(Action::TrackSetFolder {
            track_name: "guitar 1".to_string(),
            is_folder: true,
        })
        .await;
    for child in ["left 1", "right 1", "left 2", "right 2"] {
        engine
            .handle_track_set_parent(child, Some("guitar 1"))
            .await;
    }

    // The folder's saved user (connectable) connections: both left
    // children feed folder output 0, both right children output 1.
    {
        let state = engine.state.lock();
        let folder = state.tracks.get("guitar 1").unwrap().clone();
        let mut folder = folder.lock();
        for (child, to_port) in [("left 1", 0), ("left 2", 0), ("right 1", 1), ("right 2", 1)] {
            folder
                .connect_audio_connectable(
                    ConnectableRef::ChildTrack(child.to_string()),
                    0,
                    ConnectableRef::TrackOutput,
                    to_port,
                )
                .unwrap_or_else(|e| panic!("connect {child} -> folder out {to_port}: {e}"));
        }
        // The saved disabled defaults: right children must not feed the
        // folder's output 0. The default may not exist at all (the
        // folder/child output counts differ), in which case the
        // disconnect is a no-op.
        for child in ["right 1", "right 2"] {
            let _ = folder.disconnect_audio_connectable(
                ConnectableRef::ChildTrack(child.to_string()),
                0,
                ConnectableRef::TrackOutput,
                0,
            );
        }
    }

    let state = engine.state.lock();
    let folder = state.tracks.get("guitar 1").unwrap().lock();
    let reported = folder.connectable_connections();
    for (child, to_port) in [("left 1", 0), ("left 2", 0), ("right 1", 1), ("right 2", 1)] {
        assert!(
            reported.iter().any(|conn| {
                conn.kind == Kind::Audio
                    && conn.from == ConnectableRef::ChildTrack(child.to_string())
                    && conn.from_port == 0
                    && conn.to == ConnectableRef::TrackOutput
                    && conn.to_port == to_port
            }),
            "folder reports {child} -> folder output {to_port}, got {reported:?}"
        );
    }
    for child in ["right 1", "right 2"] {
        assert!(
            !reported.iter().any(|conn| {
                conn.from == ConnectableRef::ChildTrack(child.to_string())
                    && conn.to == ConnectableRef::TrackOutput
                    && conn.to_port == 0
            }),
            "folder does not report the disabled {child} -> output 0, got {reported:?}"
        );
    }
}
