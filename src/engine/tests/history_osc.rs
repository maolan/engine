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
