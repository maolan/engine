use super::*;

#[cfg_attr(
    miri,
    ignore = "uses filesystem metadata, which Miri isolation does not support"
)]
#[cfg(feature = "plugins")]
#[test]
fn child_to_plugin_to_folder_output_render_plan_has_no_cycle() {
    use crate::message::{ConnectableRef, ProcessTask};

    let plugin_path = Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .unwrap()
        .join("daw")
        .join("plugin-host")
        .join("tests")
        .join("test_passthrough.clap");
    if !plugin_path.exists() {
        return;
    }
    if crate::plugins::ipc::find_plugin_host_binary().is_none() {
        return;
    }

    let (mut engine, _client_rx) = make_engine_with_client();
    let mut folder = Track::new_folder("folder".to_string(), 2, 2, 0, 0, 64, 48_000.0);
    let child = Track::new("child".to_string(), 2, 2, 0, 0, 64, 48_000.0);

    folder
        .load_clap_plugin(
            &format!("{}::com.maolan.test.passthrough", plugin_path.display()),
            None,
        )
        .expect("should load CLAP plugin on folder");
    folder.clap_plugins[0].processor.setup_audio_ports();
    let plugin_id = folder.clap_plugins[0].id;

    insert_track(&mut engine, folder);
    insert_track(&mut engine, child);

    {
        let state = engine.state.lock();
        let folder = state.tracks.get("folder").unwrap().clone();
        let child = state.tracks.get("child").unwrap().clone();
        folder.lock().child_tracks.push(child.clone());
        child.lock().parent_track = Some("folder".to_string());

        folder
            .lock()
            .connect_audio_connectable(
                ConnectableRef::ChildTrack("child".to_string()),
                0,
                ConnectableRef::ClapPlugin(plugin_id),
                0,
            )
            .expect("connect child L to plugin L");
        folder
            .lock()
            .connect_audio_connectable(
                ConnectableRef::ChildTrack("child".to_string()),
                1,
                ConnectableRef::ClapPlugin(plugin_id),
                1,
            )
            .expect("connect child R to plugin R");
        folder
            .lock()
            .connect_audio_connectable(
                ConnectableRef::ClapPlugin(plugin_id),
                0,
                ConnectableRef::TrackOutput,
                0,
            )
            .expect("connect plugin L to folder output L");
        folder
            .lock()
            .connect_audio_connectable(
                ConnectableRef::ClapPlugin(plugin_id),
                1,
                ConnectableRef::TrackOutput,
                1,
            )
            .expect("connect plugin R to folder output R");
    }

    let plan = {
        let state = engine.state.lock();
        crate::render_plan::RenderPlan::compile(&state.snapshot(), &[], &[], 64)
    };
    plan.verify().expect("plan invariants");

    let folder_in = plan_task_node(&plan, "folder", |t| {
        matches!(t, ProcessTask::FolderInput(_))
    });
    let child_task = plan_task_node(&plan, "child", |t| matches!(t, ProcessTask::Track(_)));
    let plugin = plan_task_node(&plan, "folder", |t| {
        matches!(
            t,
            ProcessTask::Plugin {
                kind: PluginKind::Clap,
                index: 0,
                ..
            }
        )
    });
    let folder_out = plan_task_node(&plan, "folder", |t| {
        matches!(t, ProcessTask::FolderOutput(_))
    });

    assert!(
        plan_reachable(&plan, folder_in, child_task),
        "child task should depend on folder input"
    );
    assert!(
        plan_reachable(&plan, folder_in, plugin) && plan_reachable(&plan, child_task, plugin),
        "plugin task should depend on folder input and child"
    );
    assert!(
        plan_reachable(&plan, folder_in, folder_out)
            && plan_reachable(&plan, plugin, folder_out)
            && plan_reachable(&plan, child_task, folder_out),
        "folder output should depend on folder input, plugin, and child"
    );
    assert!(
        plan.forced.is_empty(),
        "render plan should not contain a cycle when a plugin reads from a child track"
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
async fn track_set_parent_wires_child_io_to_folder_even_after_addtrack() {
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

    while let Ok(Some(_)) =
        tokio::time::timeout(TokioDuration::from_millis(10), client_rx.recv()).await
    {}

    let state = engine.state.lock();
    let folder = state.tracks.get("folder").unwrap().lock();
    let child = state.tracks.get("child").unwrap().lock();

    // Folder input -> child input.
    for (i, (parent_in, child_in)) in folder.audio.ins.iter().zip(&child.audio.ins).enumerate() {
        assert!(
            child_in
                .connections()
                .iter()
                .any(|c| Arc::ptr_eq(c, parent_in)),
            "folder input {i} is not routed to child input {i}"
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
async fn folder_child_audio_passes_through() {
    let (mut engine, mut client_rx) = make_engine_with_client();
    let folder = Track::new_folder("folder".to_string(), 1, 1, 0, 0, 64, 48_000.0);
    let child = Track::new("child".to_string(), 1, 1, 0, 0, 64, 48_000.0);
    insert_track(&mut engine, folder);
    insert_track(&mut engine, child);
    engine
        .plan_builder
        .rebuild()
        .await
        .expect("initial folder render plan rebuild");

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

    {
        let state = engine.state.lock();
        let folder = state.tracks.get("folder").unwrap().clone();
        let child = state.tracks.get("child").unwrap().clone();

        folder.lock().set_input_monitor(vec![true]);
        child.lock().set_input_monitor(vec![true]);

        // Feed a signal into the folder input from a fake hardware source
        // and execute the compiled render plan once.
        let source = Arc::new(crate::audio::io::AudioIO::new(64));
        crate::audio::io::AudioIO::connect(&source, &folder.lock().audio.ins[0]);
        let plan = crate::render_plan::RenderPlan::compile(&state.snapshot(), &[source], &[], 64);
        plan.verify().expect("plan invariants");
        let (_, hw_buf) = plan.hw_in_map[0];
        // Safety: test thread, no node is running yet; the fake driver owns
        // the hardware-input buffer before the cycle starts.
        unsafe { (&mut *plan.buffer_ptr(hw_buf)).fill(0.75) };
        let mut collector = basedrop::Collector::new();
        let shared = Arc::new(basedrop::Owned::new(&collector.handle(), plan));
        for node in 0..shared.nodes.len() {
            crate::workers::worker::Worker::process_node_job_result(
                0,
                crate::executor::NodeJob {
                    epoch: 0,
                    plan: shared.clone(),
                    node: node as u32,
                },
            );
        }

        let folder_lock = folder.lock();
        let output = folder_lock.last_audio_outputs()[0].clone();
        assert!(
            output.iter().any(|s| (*s - 0.75).abs() < 1e-5),
            "folder output should contain the child-processed folder input signal, got {:?}",
            output.iter().take(8).collect::<Vec<_>>()
        );
        drop(shared);
        collector.collect();
        assert!(collector.try_cleanup().is_ok());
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
async fn remove_folder_track_deletes_descendants_recursively() {
    let (mut engine, mut client_rx) = make_engine_with_client();
    let folder = Track::new_folder("folder".to_string(), 1, 1, 0, 0, 64, 48_000.0);
    let child = Track::new_folder("child".to_string(), 1, 1, 0, 0, 64, 48_000.0);
    let grandchild = Track::new("grandchild".to_string(), 1, 1, 0, 0, 64, 48_000.0);
    insert_track(&mut engine, folder);
    insert_track(&mut engine, child);
    insert_track(&mut engine, grandchild);

    engine
        .handle_request(Action::TrackSetParent {
            track_name: "child".to_string(),
            parent_name: Some("folder".to_string()),
        })
        .await;
    engine
        .handle_request(Action::TrackSetParent {
            track_name: "grandchild".to_string(),
            parent_name: Some("child".to_string()),
        })
        .await;

    // Drain TrackSetParent notifications so we can inspect the removal notifications.
    while let Ok(Some(_)) =
        tokio::time::timeout(TokioDuration::from_millis(10), client_rx.recv()).await
    {}

    engine
        .handle_request(Action::RemoveTrack("folder".to_string()))
        .await;

    {
        let state = engine.state.lock();
        assert!(
            !state.tracks.contains_key("folder"),
            "folder should have been removed"
        );
        assert!(
            !state.tracks.contains_key("child"),
            "child should have been removed"
        );
        assert!(
            !state.tracks.contains_key("grandchild"),
            "grandchild should have been removed"
        );
    }

    let mut removed_names = Vec::new();
    for _ in 0..3 {
        let msg = tokio::time::timeout(TokioDuration::from_millis(100), client_rx.recv()).await;
        if let Ok(Some(Message::Response(Ok(Action::RemoveTrack(name))))) = msg {
            removed_names.push(name);
        }
    }
    assert_eq!(
        removed_names,
        vec!["grandchild", "child", "folder"],
        "descendants should be removed before the folder and clients notified"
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
async fn track_set_folder_rejects_master_track() {
    let (mut engine, mut client_rx) = make_engine_with_client();
    let track = Track::new("master".to_string(), 2, 2, 0, 0, 64, 48_000.0);
    track.is_master.store(true, Ordering::Relaxed);
    insert_track(&mut engine, track);

    engine
        .handle_request_inner(
            Action::TrackSetFolder {
                track_name: "master".to_string(),
                is_folder: true,
            },
            false,
        )
        .await;

    {
        let state = engine.state.lock();
        assert!(!state.tracks.get("master").unwrap().lock().is_folder);
    }

    let msg = tokio::time::timeout(TokioDuration::from_millis(100), client_rx.recv()).await;
    assert!(
        matches!(msg, Ok(Some(Message::Response(Err(_))))),
        "master track folder conversion should report an error"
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
async fn track_toggle_master_ignored_for_folder_track() {
    let (mut engine, mut client_rx) = make_engine_with_client();
    let folder = Track::new_folder("folder".to_string(), 2, 2, 0, 0, 64, 48_000.0);
    insert_track(&mut engine, folder);

    engine
        .handle_request_inner(Action::TrackToggleMaster("folder".to_string()), false)
        .await;

    {
        let state = engine.state.lock();
        assert!(!state.tracks.get("folder").unwrap().lock().is_master());
    }

    let msg = tokio::time::timeout(TokioDuration::from_millis(100), client_rx.recv()).await;
    assert!(
        matches!(
            msg,
            Ok(Some(Message::Response(Ok(Action::TrackToggleMaster(ref name)))))
                if name == "folder"
        ),
        "folder track master toggle should still be echoed to clients: {msg:?}"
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
async fn track_toggle_master_ignored_for_child_track() {
    let (mut engine, mut client_rx) = make_engine_with_client();
    let mut child = Track::new("child".to_string(), 2, 2, 0, 0, 64, 48_000.0);
    child.parent_track = Some("folder".to_string());
    insert_track(&mut engine, child);

    engine
        .handle_request_inner(Action::TrackToggleMaster("child".to_string()), false)
        .await;

    {
        let state = engine.state.lock();
        assert!(!state.tracks.get("child").unwrap().lock().is_master());
    }

    let msg = tokio::time::timeout(TokioDuration::from_millis(100), client_rx.recv()).await;
    assert!(
        matches!(
            msg,
            Ok(Some(Message::Response(Ok(Action::TrackToggleMaster(ref name)))))
                if name == "child"
        ),
        "child track master toggle should still be echoed to clients: {msg:?}"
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
async fn track_set_parent_rejects_master_track() {
    let (mut engine, mut client_rx) = make_engine_with_client();
    let folder = Track::new_folder("folder".to_string(), 2, 2, 0, 0, 64, 48_000.0);
    insert_track(&mut engine, folder);
    let track = Track::new("master".to_string(), 2, 2, 0, 0, 64, 48_000.0);
    track.is_master.store(true, Ordering::Relaxed);
    insert_track(&mut engine, track);

    engine
        .handle_request_inner(
            Action::TrackSetParent {
                track_name: "master".to_string(),
                parent_name: Some("folder".to_string()),
            },
            false,
        )
        .await;

    {
        let state = engine.state.lock();
        assert!(
            state
                .tracks
                .get("master")
                .unwrap()
                .lock()
                .parent_track
                .is_none()
        );
    }

    let msg = tokio::time::timeout(TokioDuration::from_millis(100), client_rx.recv()).await;
    assert!(
        matches!(msg, Ok(Some(Message::Response(Err(_))))),
        "setting master track as folder child should report an error"
    );
}
