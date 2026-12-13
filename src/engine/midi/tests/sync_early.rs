use super::*;

#[test]
fn midi_learn_monitor_toggle_flips_all_lanes() {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .build()
        .expect("tokio runtime");
    runtime.block_on(async {
        let (engine_tx, engine_rx) = tokio::sync::mpsc::channel(16);
        let mut engine = Engine::new(engine_rx, engine_tx);

        let track = Arc::new(crate::track::Track::new(
            "t1".to_string(),
            2,
            2,
            0,
            0,
            64,
            48_000.0,
        ));
        {
            let state = engine.state();
            let mut state = state.lock();
            state.tracks.insert("t1".to_string(), track.clone());
        }
        engine.publish_state_snapshot();
        track.lock().midi_learn.input_monitor = Some(crate::message::MidiLearnBinding {
            device: None,
            channel: 0,
            cc: 20,
        });
        track.lock().midi_learn.disk_monitor = Some(crate::message::MidiLearnBinding {
            device: None,
            channel: 0,
            cc: 21,
        });

        // Lane 1 of the input monitor starts out of sync with lane 0 to
        // catch single-lane toggles.
        track.lock().set_input_monitor(vec![false, true]);

        engine.handle_incoming_hw_cc("dev", 0, 20, 127).await;
        assert_eq!(
            track.lock().input_monitor().as_slice(),
            &[true, true],
            "input monitor toggle must apply to every lane"
        );

        engine.handle_incoming_hw_cc("dev", 0, 21, 0).await;
        assert_eq!(
            track.lock().disk_monitor().as_slice(),
            &[false, false],
            "disk monitor toggle must apply to every lane"
        );

        // Re-sending a value that matches all lanes must be a no-op.
        engine.handle_incoming_hw_cc("dev", 0, 20, 127).await;
        assert_eq!(track.lock().input_monitor().as_slice(), &[true, true]);
    });
}

#[test]
fn midi_timecode_full_frame_locates_without_starting_transport() {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .build()
        .expect("tokio runtime");
    runtime.block_on(async {
        let (_engine_tx, engine_rx) = tokio::sync::mpsc::channel(16);
        let (client_tx, mut client_rx) = tokio::sync::mpsc::channel(16);
        let mut engine = Engine::new(engine_rx, client_tx.clone());
        engine.clients.push(client_tx);
        engine.hw_midi.timecode_enabled = true;
        let mut events = vec![crate::message::HwMidiEvent {
            device: "mtc-source".to_string(),
            event: crate::midi::io::MidiEvent::new(
                0,
                vec![0xF0, 0x7F, 0x7F, 0x01, 0x01, 0x60, 0, 1, 0, 0xF7],
            ),
        }];

        engine.handle_hw_midi_in_events(&mut events, true).await;

        assert!(!engine.transport.playing);
        assert_eq!(engine.transport.transport_sample, 48_000);
        assert_eq!(
            engine.hw_midi.timecode_active_device.as_deref(),
            Some("mtc-source")
        );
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
fn running_midi_timecode_starts_transport() {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .build()
        .expect("tokio runtime");
    runtime.block_on(async {
        let (engine_tx, engine_rx) = tokio::sync::mpsc::channel(16);
        let mut engine = Engine::new(engine_rx, engine_tx);
        engine.hw_midi.timecode_enabled = true;
        let values = [0, 0, 0, 0, 0, 0, 0, 6];
        let mut events: Vec<_> = values
            .into_iter()
            .enumerate()
            .map(|(piece, value)| crate::message::HwMidiEvent {
                device: "mtc-source".to_string(),
                event: crate::midi::io::MidiEvent::new(0, vec![0xF1, value | ((piece as u8) << 4)]),
            })
            .collect();

        engine.handle_hw_midi_in_events(&mut events, true).await;

        assert!(engine.transport.playing);
        assert!(engine.hw_midi.timecode_running);
        assert_eq!(engine.transport.transport_sample, 3_200);
    });
}

#[test]
fn midi_timecode_master_sends_full_frame_to_every_output_route() {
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
        engine.hw_midi.timecode_output_enabled = true;
        engine.hw_midi.timecode_output_generator = Some(crate::midi::mtc::Generator::new(
            48_000.0,
            crate::midi::mtc::FrameRate::Fps30,
            48_000,
        ));
        engine.transport.transport_sample = 48_000;

        engine.reset_midi_timecode_output(true);

        let events = &engine.hw_midi.pending_hw_midi_out_events_by_device;
        assert_eq!(events.len(), 2);
        assert!(events.iter().all(|event| event.event.data[0] == 0xF0));
        assert!(events.iter().any(|event| event.device == "out-a"));
        assert!(events.iter().any(|event| event.device == "out-b"));
    });
}

#[test]
fn midi_clock_slave_handles_song_position_start_and_stop() {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .build()
        .expect("tokio runtime");
    runtime.block_on(async {
        let (engine_tx, engine_rx) = tokio::sync::mpsc::channel(16);
        let mut engine = Engine::new(engine_rx, engine_tx);
        engine
            .handle_request(Action::SetMidiClockEnabled(true))
            .await;
        let mut events = vec![
            crate::message::HwMidiEvent {
                device: "clock-source".to_string(),
                event: crate::midi::io::MidiEvent::new(0, vec![0xF2, 8, 0]),
            },
            crate::message::HwMidiEvent {
                device: "clock-source".to_string(),
                event: crate::midi::io::MidiEvent::new(0, vec![0xFA]),
            },
        ];

        engine.handle_hw_midi_in_events(&mut events, true).await;
        assert!(engine.transport.playing);
        assert_eq!(engine.transport.transport_sample, 48_000);
        assert!(!engine.hw_midi.midi_clock_position_pending);

        engine.transport.transport_sample = 123;
        let mut events = vec![crate::message::HwMidiEvent {
            device: "clock-source".to_string(),
            event: crate::midi::io::MidiEvent::new(0, vec![0xF2, 8, 0]),
        }];
        engine.handle_hw_midi_in_events(&mut events, true).await;
        assert_eq!(engine.transport.transport_sample, 123);

        let mut events = vec![crate::message::HwMidiEvent {
            device: "clock-source".to_string(),
            event: crate::midi::io::MidiEvent::new(0, vec![0xFC]),
        }];
        engine.handle_hw_midi_in_events(&mut events, true).await;
        assert!(!engine.transport.playing);

        let mut events = vec![crate::message::HwMidiEvent {
            device: "clock-source".to_string(),
            event: crate::midi::io::MidiEvent::new(0, vec![0xF2, 8, 0]),
        }];
        engine.handle_hw_midi_in_events(&mut events, true).await;
        assert_eq!(engine.transport.transport_sample, 48_000);
    });
}

#[test]
fn midi_clock_start_without_song_position_begins_at_zero() {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .build()
        .expect("tokio runtime");
    runtime.block_on(async {
        let (engine_tx, engine_rx) = tokio::sync::mpsc::channel(16);
        let mut engine = Engine::new(engine_rx, engine_tx);
        engine
            .handle_request(Action::SetMidiClockEnabled(true))
            .await;
        engine.transport.transport_sample = 48_000;
        let mut events = vec![crate::message::HwMidiEvent {
            device: "clock-source".to_string(),
            event: crate::midi::io::MidiEvent::new(0, vec![0xFA]),
        }];

        engine.handle_hw_midi_in_events(&mut events, true).await;

        assert!(engine.transport.playing);
        assert_eq!(engine.transport.transport_sample, 0);
    });
}

#[test]
fn clock_start_preserves_full_frame_mtc_position_in_combined_mode() {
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
            .handle_request(Action::SetMidiClockEnabled(true))
            .await;
        assert!(engine.hw_midi.midi_clock_input_enabled);
        assert!(engine.hw_midi.timecode_enabled);

        let mut events = vec![
            crate::message::HwMidiEvent {
                device: "clock-source".to_string(),
                event: crate::midi::io::MidiEvent::new(
                    0,
                    vec![0xF0, 0x7F, 0x7F, 0x01, 0x01, 0x60, 0, 1, 0, 0xF7],
                ),
            },
            crate::message::HwMidiEvent {
                device: "clock-source".to_string(),
                event: crate::midi::io::MidiEvent::new(0, vec![0xFA]),
            },
        ];
        engine.handle_hw_midi_in_events(&mut events, true).await;

        assert!(engine.transport.playing);
        assert_eq!(engine.transport.transport_sample, 48_000);
    });
}

#[test]
fn midi_sync_preserves_wire_order_and_position_across_stop() {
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
            .handle_request(Action::SetMidiClockEnabled(true))
            .await;
        let full_frame = |seconds| crate::message::HwMidiEvent {
            device: "source".to_string(),
            event: crate::midi::io::MidiEvent::new(
                0,
                vec![0xF0, 0x7F, 0x7F, 0x01, 0x01, 0x60, 0, seconds, 0, 0xF7],
            ),
        };
        let clock = |status| crate::message::HwMidiEvent {
            device: "source".to_string(),
            event: crate::midi::io::MidiEvent::new(0, vec![status]),
        };

        let mut events = vec![clock(0xFA), full_frame(1)];
        engine.handle_hw_midi_in_events(&mut events, true).await;
        assert!(engine.transport.playing);
        assert_eq!(engine.transport.transport_sample, 48_000);

        let mut events = vec![full_frame(2), clock(0xFC), clock(0xFA)];
        engine.handle_hw_midi_in_events(&mut events, true).await;
        assert!(engine.transport.playing);
        assert_eq!(engine.transport.transport_sample, 96_000);
    });
}

#[test]
fn full_frame_after_clock_start_locates_and_resumes() {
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
            .handle_request(Action::SetMidiClockEnabled(true))
            .await;
        let full_frame = |seconds, frames| crate::message::HwMidiEvent {
            device: "source".to_string(),
            event: crate::midi::io::MidiEvent::new(
                0,
                vec![0xF0, 0x7F, 0x7F, 0x01, 0x01, 0x20, 0, seconds, frames, 0xF7],
            ),
        };
        let clock = |status| crate::message::HwMidiEvent {
            device: "source".to_string(),
            event: crate::midi::io::MidiEvent::new(0, vec![status]),
        };

        let mut events = vec![clock(0xFA), full_frame(32, 0)];
        engine.handle_hw_midi_in_events(&mut events, true).await;

        assert!(engine.transport.playing);
        assert!(engine.transport.transport_running);
        assert_eq!(engine.transport.transport_sample, 32 * 48_000);

        let mut events = vec![clock(0xFC), full_frame(14, 15)];
        engine.handle_hw_midi_in_events(&mut events, true).await;

        assert!(!engine.transport.playing);
        assert_eq!(
            engine.transport.transport_sample,
            ((14.0 + 15.0 / 25.0) * 48_000.0) as usize
        );
    });
}
