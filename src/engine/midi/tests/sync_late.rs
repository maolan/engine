use super::*;

#[test]
fn spp_and_full_frame_mtc_use_latest_explicit_locate() {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .build()
        .expect("tokio runtime");
    runtime.block_on(async {
        let (_engine_tx, engine_rx) = tokio::sync::mpsc::channel(16);
        let (client_tx, mut client_rx) = tokio::sync::mpsc::channel(16);
        let mut engine = Engine::new(engine_rx, client_tx.clone());
        engine.clients.push(client_tx);
        engine
            .handle_request(Action::SetMidiTimecodeEnabled(true))
            .await;
        engine
            .handle_request(Action::SetMidiClockEnabled(true))
            .await;
        let full_frame = crate::message::HwMidiEvent {
            device: "source".to_string(),
            event: crate::midi::io::MidiEvent::new(
                0,
                vec![0xF0, 0x7F, 0x7F, 0x01, 0x01, 0x60, 0, 2, 0, 0xF7],
            ),
        };
        let spp = crate::message::HwMidiEvent {
            device: "source".to_string(),
            event: crate::midi::io::MidiEvent::new(0, vec![0xF2, 8, 0]),
        };

        let mut events = vec![spp.clone(), full_frame.clone()];
        engine.handle_hw_midi_in_events(&mut events, true).await;
        assert_eq!(engine.transport.transport_sample, 96_000);

        let mut events = vec![full_frame, spp];
        engine.handle_hw_midi_in_events(&mut events, true).await;
        assert_eq!(engine.transport.transport_sample, 48_000);
        let mut notified = false;
        while let Ok(message) = client_rx.try_recv() {
            notified |= matches!(
                message,
                crate::message::Message::Response(Ok(Action::TransportPosition(48_000)))
            );
        }
        assert!(notified);
    });
}

#[test]
fn midi_clock_continue_resumes_paused_transport() {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .build()
        .expect("tokio runtime");
    runtime.block_on(async {
        let (engine_tx, engine_rx) = tokio::sync::mpsc::channel(16);
        let mut engine = Engine::new(engine_rx, engine_tx);
        engine
            .handle_request(Action::SetMidiClockEnabled(true))
            .await;
        engine.handle_play(Action::Play).await;
        engine.handle_pause(Action::Pause).await;
        assert!(engine.transport.playing);
        assert!(!engine.transport.transport_running);

        let mut events = vec![crate::message::HwMidiEvent {
            device: "source".to_string(),
            event: crate::midi::io::MidiEvent::new(0, vec![0xFB]),
        }];
        engine.handle_hw_midi_in_events(&mut events, true).await;

        assert!(engine.transport.playing);
        assert!(engine.transport.transport_running);
    });
}

#[test]
fn external_sync_position_is_not_wrapped_by_session_loop() {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .build()
        .expect("tokio runtime");
    runtime.block_on(async {
        let (engine_tx, engine_rx) = tokio::sync::mpsc::channel(16);
        let mut engine = Engine::new(engine_rx, engine_tx);
        engine.transport.loop_enabled = true;
        engine.transport.loop_range_samples = Some((0, 1_000));
        engine
            .handle_request(Action::SetMidiTimecodeEnabled(true))
            .await;

        let mut events = vec![crate::message::HwMidiEvent {
            device: "source".to_string(),
            event: crate::midi::io::MidiEvent::new(
                0,
                vec![0xF0, 0x7F, 0x7F, 0x01, 0x01, 0x60, 0, 1, 0, 0xF7],
            ),
        }];
        engine.handle_hw_midi_in_events(&mut events, true).await;

        assert_eq!(engine.transport.transport_sample, 48_000);
        assert!(!engine.transport_loop_enabled());
    });
}

#[test]
fn timecode_offset_is_subtracted_from_incoming_position() {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .build()
        .expect("tokio runtime");
    runtime.block_on(async {
        let (engine_tx, engine_rx) = tokio::sync::mpsc::channel(16);
        let mut engine = Engine::new(engine_rx, engine_tx);
        engine
            .handle_request(Action::SetMidiTimecodeEnabled(true))
            .await;
        engine
            .handle_request(Action::SetMidiTimecodeOffset(3_600.0))
            .await;

        let mut events = vec![crate::message::HwMidiEvent {
            device: "source".to_string(),
            event: crate::midi::io::MidiEvent::new(
                0,
                vec![0xF0, 0x7F, 0x7F, 0x01, 0x01, 0x61, 0, 0, 0, 0xF7],
            ),
        }];
        engine.handle_hw_midi_in_events(&mut events, true).await;

        assert_eq!(engine.transport.transport_sample, 0);
    });
}

#[test]
fn external_position_correction_is_bounded_and_does_not_restart_transport() {
    let (engine_tx, engine_rx) = tokio::sync::mpsc::channel(16);
    let mut engine = Engine::new(engine_rx, engine_tx);
    engine.hw_driver_info = Some(super::super::HwDriverInfo {
        cycle_samples: 64,
        sample_rate: 48_000,
        input_channels: 0,
        output_channels: 2,
        sample_bits: 32,
        frame_size_bytes: 4,
        capture_buffer_frames: 0,
        fresh_capture: true,
    });
    engine.transport.transport_sample = 10_000;
    engine.transport.transport_running = true;
    engine.transport.playing = true;
    engine.transport.render_clock = Some((10_000, 0));

    engine.correct_external_transport_position(10_128);

    assert_eq!(engine.transport.transport_sample, 10_064);
    assert_eq!(engine.transport.render_clock, Some((10_064, 0)));
    assert!(!engine.transport.transport_restart_pending);
}

#[test]
fn midi_clock_master_sends_clocks_to_every_output_route() {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .build()
        .expect("tokio runtime");
    runtime.block_on(async {
        let (engine_tx, engine_rx) = tokio::sync::mpsc::channel(16);
        let mut engine = Engine::new(engine_rx, engine_tx);
        let (worker_tx, _worker_rx) = tokio::sync::mpsc::channel(16);
        engine.hw_worker = Some(super::super::WorkerData::new(
            worker_tx,
            tokio::spawn(async {}),
        ));
        for device in ["out-a", "out-b"] {
            engine
                .hw_midi
                .midi_hw_out_routes
                .push(super::super::MidiHwOutRoute {
                    from_track: "track".to_string(),
                    from_port: 0,
                    device: device.to_string(),
                });
        }
        engine
            .handle_request(Action::SetMidiClockOutput(true))
            .await;
        engine.hw_midi.pending_hw_midi_out_events_by_device.clear();
        engine.transport.transport_running = true;
        engine.hw_driver_info = Some(super::super::HwDriverInfo {
            cycle_samples: 24_000,
            sample_rate: 48_000,
            input_channels: 0,
            output_channels: 2,
            sample_bits: 32,
            frame_size_bytes: 4,
            capture_buffer_frames: 0,
            fresh_capture: true,
        });

        let events = engine.generate_midi_clock_cycle();
        engine.queue_midi_timecode_events(events);

        let events = &engine.hw_midi.pending_hw_midi_out_events_by_device;
        assert!(events.iter().any(|event| event.event.data[0] == 0xF8));
        assert!(events.iter().any(|event| event.event.data[0] == 0xFE));
        for device in ["out-a", "out-b"] {
            assert_eq!(
                events.iter().filter(|event| event.device == device).count(),
                events.len() / 2
            );
        }
    });
}

#[test]
fn midi_clock_transport_sends_start_continue_stop_and_song_position() {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .build()
        .expect("tokio runtime");
    runtime.block_on(async {
        let (engine_tx, engine_rx) = tokio::sync::mpsc::channel(16);
        let mut engine = Engine::new(engine_rx, engine_tx);
        engine
            .handle_request(Action::SetMidiClockOutput(true))
            .await;
        engine.hw_midi.pending_hw_midi_out_events.clear();

        engine.handle_play(Action::Play).await;
        let statuses: Vec<_> = engine
            .hw_midi
            .pending_hw_midi_out_events
            .iter()
            .map(|event| event.data.to_vec())
            .collect();
        assert_eq!(statuses, vec![vec![0xF2, 0, 0], vec![0xFA]]);

        engine
            .handle_transport_position(Action::TransportPosition(48_000))
            .await;
        let statuses: Vec<_> = engine
            .hw_midi
            .pending_hw_midi_out_events
            .iter()
            .map(|event| event.data.to_vec())
            .collect();
        assert_eq!(statuses, vec![vec![0xFC], vec![0xF2, 8, 0], vec![0xFB]]);

        engine.handle_stop(Action::Stop).await;
        assert!(
            engine
                .hw_midi
                .pending_hw_midi_out_events
                .iter()
                .any(|event| event.data.as_ref() == [0xFC])
        );
    });
}

#[test]
fn midi_timecode_is_ignored_when_disabled() {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .build()
        .expect("tokio runtime");
    runtime.block_on(async {
        let (engine_tx, engine_rx) = tokio::sync::mpsc::channel(16);
        let mut engine = Engine::new(engine_rx, engine_tx);
        let mut events = vec![crate::message::HwMidiEvent {
            device: "mtc-source".to_string(),
            event: crate::midi::io::MidiEvent::new(
                0,
                vec![0xF0, 0x7F, 0x7F, 0x01, 0x01, 0x60, 0, 1, 0, 0xF7],
            ),
        }];

        engine.handle_hw_midi_in_events(&mut events, true).await;

        assert!(!engine.transport.playing);
        assert_eq!(engine.transport.transport_sample, 0);
        assert_eq!(
            engine.hw_midi.pending_hw_midi_events_by_device["mtc-source"].len(),
            1
        );
    });
}
