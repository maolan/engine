use super::*;

fn osc_packet(address: &str) -> Vec<u8> {
    fn push_padded_osc_string(packet: &mut Vec<u8>, value: &str) {
        packet.extend_from_slice(value.as_bytes());
        packet.push(0);
        while !packet.len().is_multiple_of(4) {
            packet.push(0);
        }
    }

    let mut packet = Vec::new();
    push_padded_osc_string(&mut packet, address);
    push_padded_osc_string(&mut packet, ",");
    packet
}

#[cfg_attr(
    all(miri, any(target_os = "freebsd", target_os = "macos")),
    ignore = "Tokio runtime uses kqueue, which Miri does not support on FreeBSD or macOS"
)]
#[cfg_attr(
    all(miri, target_os = "windows"),
    ignore = "Tokio runtime uses Windows IOCP, which Miri does not support"
)]
#[cfg_attr(
    all(miri, target_os = "linux"),
    ignore = "UDP socket syscalls are not supported by Miri isolation"
)]
#[tokio::test]
async fn set_osc_enabled_starts_and_stops_server() {
    let (mut engine, _client_rx) = make_engine_with_client();

    engine
        .set_osc_enabled_with(true, |tx| OscServer::start_on_addr(tx, "127.0.0.1:0"))
        .expect("start osc server on ephemeral port");
    assert!(engine.osc_server.is_some());

    engine
        .set_osc_enabled_with(false, OscServer::start)
        .expect("stop osc server");
    assert!(engine.osc_server.is_none());
}

#[cfg(feature = "plugins")]
#[cfg_attr(
    miri,
    ignore = "plugin host integration requires child processes and OS facilities unavailable under Miri"
)]
#[tokio::test]
async fn undo_restores_deleted_eq_band_while_stopped() {
    let root = std::path::Path::new(&std::env::var("CARGO_MANIFEST_DIR").unwrap())
        .parent()
        .unwrap()
        .to_path_buf();
    let host = root.join("maolan/target/debug/maolan-plugin-host");
    let plugin = root.join("plugins/target/debug/libmaolan_plugins.so");
    if !host.exists() || !plugin.exists() {
        return;
    }
    let processor = Arc::new(
        crate::clap_proc::ClapProcessor::new(
            48_000.0,
            256,
            &format!("{}::rs.maolan.equalizer", plugin.display()),
            2,
            2,
            host,
            "test",
        )
        .expect("EQ processor"),
    );
    let parameter = processor
        .parameter_infos()
        .into_iter()
        .find(|parameter| parameter.name == "P1 On")
        .expect("P1 On parameter");
    let mut track = Track::new("track".to_string(), 2, 2, 0, 0, 256, 48_000.0);
    track
        .clap_plugins
        .push(crate::track::ClapInstance::new(7, processor.clone()));
    let (mut engine, _client_rx) = make_engine_with_client();
    insert_track(&mut engine, track);

    let band_enabled = || {
        let state = processor.snapshot_state().unwrap();
        let text = std::str::from_utf8(&state.bytes).unwrap();
        let json = text.split_once('\n').unwrap().1;
        let value: serde_json::Value = serde_json::from_str(json).unwrap();
        value["params"]["P1 On"].as_f64().unwrap() == 1.0
    };
    processor.set_parameter(parameter.id, 1.0).unwrap();
    processor.flush_parameter_update().unwrap();
    let enabled = processor.snapshot_state().unwrap();
    processor.set_parameter(parameter.id, 0.0).unwrap();
    processor.flush_parameter_update().unwrap();
    let disabled = processor.snapshot_state().unwrap();
    processor.restore_state(&enabled).unwrap();
    assert_eq!(processor.parameter_value(parameter.id), Some(1.0));

    // The editor changes the plugin before it reports the gesture. Simulate
    // that change without updating the engine's cached pre-edit value.
    processor.restore_state(&disabled).unwrap();
    processor.accept_parameter_echo(parameter.id, 1.0);
    assert!(!band_enabled());
    for event_kind in [
        maolan_plugin_protocol::PARAM_EVENT_GESTURE_BEGIN,
        maolan_plugin_protocol::PARAM_EVENT_VALUE,
        maolan_plugin_protocol::PARAM_EVENT_GESTURE_END,
    ] {
        processor.push_test_parameter_echo(maolan_plugin_protocol::protocol::ParameterEvent {
            param_index: parameter.id,
            value: 0.0,
            sample_offset: 0,
            event_kind,
        });
    }
    engine.poll_stopped_plugin_parameter_echoes().await;
    assert!(engine.history.is_dirty());
    assert_eq!(processor.parameter_value(parameter.id), Some(0.0));
    engine.handle_request(Action::Undo).await;
    assert!(band_enabled());
    assert!(!engine.history.is_dirty());
    engine.handle_request(Action::Redo).await;
    assert!(!band_enabled());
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
async fn set_tempo_map_is_recorded_and_undone() {
    let (mut engine, _client_rx) = make_engine_with_client();
    let original_tempo_points = engine.transport.tempo_points.clone();
    let original_time_signature_points = engine.transport.time_signature_points.clone();

    let new_tempo_points = vec![crate::message::TempoPoint {
        sample: 0,
        bpm: 140.0,
    }];
    let new_time_signature_points = vec![crate::message::TimeSignaturePoint {
        sample: 0,
        numerator: 3,
        denominator: 4,
    }];

    engine
        .handle_request(Action::SetTempoMap {
            tempo_points: new_tempo_points.clone(),
            time_signature_points: new_time_signature_points.clone(),
        })
        .await;

    assert_eq!(engine.transport.tempo_points, new_tempo_points);
    assert_eq!(
        engine.transport.time_signature_points,
        new_time_signature_points
    );
    assert_eq!(engine.transport.tempo_bpm, 140.0);
    assert_eq!(engine.transport.tsig_num, 3);
    assert_eq!(engine.transport.tsig_denom, 4);
    assert!(engine.history.is_dirty());

    engine.handle_request(Action::Undo).await;

    assert_eq!(engine.transport.tempo_points, original_tempo_points);
    assert_eq!(
        engine.transport.time_signature_points,
        original_time_signature_points
    );
    assert_eq!(engine.transport.tempo_bpm, 120.0);
    assert_eq!(engine.transport.tsig_num, 4);
    assert_eq!(engine.transport.tsig_denom, 4);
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
async fn apply_grouped_actions_undoes_as_one_history_entry() {
    let (mut engine, _client_rx) = make_engine_with_client();

    engine
        .handle_request(Action::ApplyGroupedActions(vec![
            Action::SetTempo(130.0),
            Action::SetTempo(140.0),
        ]))
        .await;
    assert_eq!(engine.transport.tempo_bpm, 140.0);

    // A single undo must revert the whole group, not just the last
    // inner action.
    engine.handle_request(Action::Undo).await;
    assert_eq!(
        engine.transport.tempo_bpm, 120.0,
        "one undo restores every action of the group"
    );

    engine.handle_request(Action::Redo).await;
    assert_eq!(engine.transport.tempo_bpm, 140.0);
}

#[cfg_attr(
    all(miri, any(target_os = "freebsd", target_os = "macos")),
    ignore = "Tokio runtime uses kqueue, which Miri does not support on FreeBSD or macOS"
)]
#[cfg_attr(
    all(miri, target_os = "windows"),
    ignore = "Tokio runtime uses Windows IOCP, which Miri does not support"
)]
#[cfg_attr(
    all(miri, target_os = "linux"),
    ignore = "UDP socket syscalls are not supported by Miri isolation"
)]
#[tokio::test]
async fn osc_server_forwards_transport_packets_to_engine_channel() {
    let (tx, mut rx) = channel(4);
    let mut server = OscServer::start_on_addr(tx, "127.0.0.1:0").expect("start osc test server");
    let socket = std::net::UdpSocket::bind("127.0.0.1:0").expect("bind sender socket");
    let packet = osc_packet("/transport/play");
    socket
        .send_to(&packet, server.listen_addr())
        .expect("send osc packet");

    let message = timeout(TokioDuration::from_secs(1), rx.recv())
        .await
        .expect("packet delivery timeout")
        .expect("osc message");
    match message {
        Message::OscRequest {
            action: Action::Play,
            ..
        } => {}
        other => panic!("unexpected osc message: {other:?}"),
    }

    server.stop();
}
