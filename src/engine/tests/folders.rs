use super::*;

#[cfg_attr(
    all(miri, any(target_os = "freebsd", target_os = "macos")),
    ignore = "Tokio runtime uses kqueue, which Miri does not support on FreeBSD or macOS"
)]
#[cfg_attr(
    all(miri, target_os = "windows"),
    ignore = "Tokio runtime uses Windows IOCP, which Miri does not support"
)]
#[tokio::test]
async fn track_set_parent_wires_folder_input_to_child_input_and_child_output_to_folder_output() {
    let (mut engine, mut client_rx) = make_engine_with_client();
    let folder = Track::new_folder("folder".to_string(), 2, 2, 0, 0, 64, 48_000.0);
    let child = Track::new("child".to_string(), 2, 2, 0, 0, 64, 48_000.0);
    insert_track(&mut engine, folder);
    insert_track(&mut engine, child);

    engine
        .handle_request_inner(
            Action::TrackSetParent {
                track_name: "child".to_string(),
                parent_name: Some("folder".to_string()),
            },
            false,
        )
        .await;

    // Drain client messages so the channel does not block later drops.
    while let Ok(Some(_)) =
        tokio::time::timeout(TokioDuration::from_millis(10), client_rx.recv()).await
    {}

    let state = engine.state.lock();
    let folder = state.tracks.get("folder").unwrap().lock();
    let child = state.tracks.get("child").unwrap().lock();

    assert!(folder.child_tracks.iter().any(|c| c.lock().name == "child"));
    assert_eq!(child.parent_track.as_deref(), Some("folder"));

    // Folder input -> child input.
    for (i, (parent_in, child_in)) in folder.audio.ins.iter().zip(&child.audio.ins).enumerate() {
        assert!(
            child_in
                .connections()
                .iter()
                .any(|c| Arc::ptr_eq(c, parent_in)),
            "folder input {i} is not routed to child input {i}"
        );
        assert!(
            !parent_in
                .connections()
                .iter()
                .any(|c| Arc::ptr_eq(c, child_in)),
            "folder input {i} should not read from child input {i}"
        );
    }

    // Child output -> folder output.
    for (i, (child_out, parent_out)) in child.audio.outs.iter().zip(&folder.audio.outs).enumerate()
    {
        assert!(
            parent_out
                .connections()
                .iter()
                .any(|c| Arc::ptr_eq(c, child_out)),
            "child output {i} is not routed to folder output {i}"
        );
    }

    // Child passthrough is restored so audio can flow through.
    for (i, child_out) in child.audio.outs.iter().enumerate() {
        assert!(
            child_out.connections().iter().any(|c| {
                child
                    .audio
                    .ins
                    .get(i)
                    .is_some_and(|inp| Arc::ptr_eq(c, inp))
            }),
            "child output {i} is not connected to child input {i}"
        );
    }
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
async fn track_set_parent_to_none_restores_root_passthrough() {
    let (mut engine, mut client_rx) = make_engine_with_client();
    let folder = Track::new_folder("folder".to_string(), 2, 2, 0, 0, 64, 48_000.0);
    let child = Track::new("child".to_string(), 2, 2, 0, 0, 64, 48_000.0);
    insert_track(&mut engine, folder);
    insert_track(&mut engine, child);

    engine
        .handle_request_inner(
            Action::TrackSetParent {
                track_name: "child".to_string(),
                parent_name: Some("folder".to_string()),
            },
            false,
        )
        .await;
    engine
        .handle_request_inner(
            Action::TrackSetParent {
                track_name: "child".to_string(),
                parent_name: None,
            },
            false,
        )
        .await;

    while let Ok(Some(_)) =
        tokio::time::timeout(TokioDuration::from_millis(10), client_rx.recv()).await
    {}

    let state = engine.state.lock();
    let folder = state.tracks.get("folder").unwrap().lock();
    let child = state.tracks.get("child").unwrap().lock();

    assert!(folder.child_tracks.is_empty());
    assert!(child.parent_track.is_none());

    for (i, child_out) in child.audio.outs.iter().enumerate() {
        assert!(
            child_out.connections().iter().any(|c| {
                child
                    .audio
                    .ins
                    .get(i)
                    .is_some_and(|inp| Arc::ptr_eq(c, inp))
            }),
            "child output {i} should be connected to child input {i} after moving to root"
        );
    }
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
async fn track_set_parent_wires_folder_midi_to_child_midi() {
    let (mut engine, mut client_rx) = make_engine_with_client();
    let folder = Track::new_folder("folder".to_string(), 0, 0, 1, 1, 64, 48_000.0);
    let child = Track::new("child".to_string(), 0, 0, 1, 1, 64, 48_000.0);
    insert_track(&mut engine, folder);
    insert_track(&mut engine, child);

    engine
        .handle_request_inner(
            Action::TrackSetParent {
                track_name: "child".to_string(),
                parent_name: Some("folder".to_string()),
            },
            false,
        )
        .await;

    while let Ok(Some(_)) =
        tokio::time::timeout(TokioDuration::from_millis(10), client_rx.recv()).await
    {}

    let state = engine.state.lock();
    let folder = state.tracks.get("folder").unwrap().lock();
    let child = state.tracks.get("child").unwrap().lock();

    let folder_midi_in = &folder.midi.ins[0];
    let child_midi_in = &child.midi.ins[0];
    assert!(
        child_midi_in
            .connections()
            .iter()
            .any(|c| Arc::ptr_eq(c, folder_midi_in)),
        "folder MIDI input should be routed to child MIDI input"
    );

    let child_midi_out = &child.midi.outs[0];
    let folder_midi_out = &folder.midi.outs[0];
    assert!(
        child_midi_out
            .connections()
            .iter()
            .any(|c| Arc::ptr_eq(c, folder_midi_out)),
        "child MIDI output should be routed to folder MIDI output"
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
async fn moving_nested_folder_preserves_child_routes() {
    let (mut engine, _client_rx) = make_engine_with_client();
    for name in ["outer", "inner"] {
        insert_track(
            &mut engine,
            Track::new_folder(name.to_string(), 2, 2, 1, 1, 64, 48_000.0),
        );
    }
    insert_track(
        &mut engine,
        Track::new("leaf".to_string(), 2, 2, 1, 1, 64, 48_000.0),
    );
    engine.handle_track_set_parent("leaf", Some("inner")).await;
    for parent in [Some("outer"), None, Some("outer")] {
        engine.handle_track_set_parent("inner", parent).await;
        let state = engine.state.lock();
        let inner = state.tracks.get("inner").unwrap().lock();
        let leaf = state.tracks.get("leaf").unwrap().lock();
        assert_eq!(leaf.parent_track.as_deref(), Some("inner"));
        for i in 0..2 {
            assert!(
                leaf.audio.ins[i]
                    .connections()
                    .iter()
                    .any(|port| Arc::ptr_eq(port, &inner.audio.ins[i]))
            );
            assert!(
                leaf.audio.outs[i]
                    .connections()
                    .iter()
                    .any(|port| Arc::ptr_eq(port, &inner.audio.outs[i]))
            );
        }
        assert!(
            leaf.midi.ins[0]
                .connections()
                .iter()
                .any(|port| Arc::ptr_eq(port, &inner.midi.ins[0]))
        );
        assert!(
            leaf.midi.outs[0]
                .connections()
                .iter()
                .any(|port| Arc::ptr_eq(port, &inner.midi.outs[0]))
        );
    }
}

#[test]
fn nested_folder_expands_in_render_plan() {
    use crate::message::ProcessTask;

    let state = crate::state::State::default();
    let outer = Arc::new(Track::new_folder(
        "outer".to_string(),
        2,
        2,
        0,
        0,
        64,
        48_000.0,
    ));
    let inner = Arc::new(Track::new_folder(
        "inner".to_string(),
        2,
        2,
        0,
        0,
        64,
        48_000.0,
    ));
    let leaf = Arc::new(Track::new("leaf".to_string(), 2, 2, 0, 0, 64, 48_000.0));
    outer.lock().child_tracks.push(inner.clone());
    inner.lock().child_tracks.push(leaf.clone());
    inner.lock().parent_track = Some("outer".to_string());
    leaf.lock().parent_track = Some("inner".to_string());
    {
        let mut state = state.lock();
        state.tracks.insert("outer".to_string(), outer);
        state.tracks.insert("inner".to_string(), inner);
        state.tracks.insert("leaf".to_string(), leaf);
    }

    let plan = crate::render_plan::RenderPlan::compile(&state.snapshot(), &[], &[], 64);
    plan.verify().expect("plan invariants");

    let is_fi = |t: &ProcessTask| matches!(t, ProcessTask::FolderInput(_));
    let is_fo = |t: &ProcessTask| matches!(t, ProcessTask::FolderOutput(_));
    let is_track = |t: &ProcessTask| matches!(t, ProcessTask::Track(_));
    let in_outer = plan_task_node(&plan, "outer", is_fi);
    let in_inner = plan_task_node(&plan, "inner", is_fi);
    let track_leaf = plan_task_node(&plan, "leaf", is_track);
    let out_inner = plan_task_node(&plan, "inner", is_fo);
    let out_outer = plan_task_node(&plan, "outer", is_fo);

    assert!(
        in_outer < in_inner
            && in_inner < track_leaf
            && track_leaf < out_inner
            && out_inner < out_outer,
        "nested folder tasks should expand in topological order"
    );
    for (a, b) in [
        (in_outer, in_inner),
        (in_inner, track_leaf),
        (track_leaf, out_inner),
        (out_inner, out_outer),
    ] {
        assert!(plan_reachable(&plan, a, b), "{a} should reach {b}");
    }
    assert!(plan.forced.is_empty(), "no feedback cycle");
}
