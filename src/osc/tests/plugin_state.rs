use super::*;

#[test]
fn parses_plugin_state_and_resource_commands() {
    let packet = osc_packet_with_args(
        "/plugin/show_gui",
        "ssi",
        &[
            OscArg::String("drums".to_string()),
            OscArg::String("clap".to_string()),
            OscArg::Int(0),
        ],
    );
    assert!(matches!(
        parse_osc_request(&packet).unwrap(),
        Action::TrackShowClapGui { track_name, instance_id }
            if track_name == "drums" && instance_id == 0
    ));

    let packet = osc_packet_with_args(
        "/plugin/snapshot_state",
        "ssi",
        &[
            OscArg::String("drums".to_string()),
            OscArg::String("vst3".to_string()),
            OscArg::Int(0),
        ],
    );
    assert!(matches!(
        parse_osc_request(&packet).unwrap(),
        Action::TrackVst3SnapshotState { track_name, instance_id }
            if track_name == "drums" && instance_id == 0
    ));

    let packet = osc_packet_with_args(
        "/plugin/restore_state",
        "ssis",
        &[
            OscArg::String("drums".to_string()),
            OscArg::String("clap".to_string()),
            OscArg::Int(0),
            OscArg::String(r#"{"bytes":[1,2,3]}"#.to_string()),
        ],
    );
    assert!(matches!(
        parse_osc_request(&packet).unwrap(),
        Action::TrackClapRestoreState { track_name, instance_id, .. }
            if track_name == "drums" && instance_id == 0
    ));

    #[cfg(unix)]
    {
        let packet = osc_packet_with_args(
            "/plugin/snapshot_state",
            "ssi",
            &[
                OscArg::String("drums".to_string()),
                OscArg::String("lv2".to_string()),
                OscArg::Int(0),
            ],
        );
        assert!(matches!(
            parse_osc_request(&packet).unwrap(),
            Action::TrackLv2SnapshotState { track_name, instance_id }
                if track_name == "drums" && instance_id == 0
        ));

        let packet = osc_packet_with_args(
            "/plugin/restore_state",
            "ssis",
            &[
                OscArg::String("drums".to_string()),
                OscArg::String("lv2".to_string()),
                OscArg::Int(0),
                OscArg::String(r#"{"bytes":[1,2,3]}"#.to_string()),
            ],
        );
        assert!(matches!(
            parse_osc_request(&packet).unwrap(),
            Action::TrackSetLv2PluginState { track_name, instance_id, state }
                if track_name == "drums" && instance_id == 0 && state == vec![1, 2, 3]
        ));
    }

    let packet = osc_packet_with_args(
        "/plugin/set_resource_dir",
        "ssis",
        &[
            OscArg::String("drums".to_string()),
            OscArg::String("clap".to_string()),
            OscArg::Int(0),
            OscArg::String("/tmp/res".to_string()),
        ],
    );
    assert!(matches!(
        parse_osc_request(&packet).unwrap(),
        Action::TrackSetPluginResourceDir { track_name, instance_id, directory, shared, .. }
            if track_name == "drums" && instance_id == 0 && directory == "/tmp/res" && shared
    ));

    let packet = osc_packet_with_args(
        "/plugin/set_resource_dir",
        "ssisi",
        &[
            OscArg::String("drums".to_string()),
            OscArg::String("clap".to_string()),
            OscArg::Int(0),
            OscArg::String("/tmp/res".to_string()),
            OscArg::Int(0),
        ],
    );
    assert!(matches!(
        parse_osc_request(&packet).unwrap(),
        Action::TrackSetPluginResourceDir { track_name, instance_id, directory, shared, .. }
            if track_name == "drums" && instance_id == 0 && directory == "/tmp/res" && !shared
    ));

    let packet = osc_packet_with_args(
        "/plugin/collect_resources",
        "ssi",
        &[
            OscArg::String("drums".to_string()),
            OscArg::String("clap".to_string()),
            OscArg::Int(0),
        ],
    );
    assert!(matches!(
        parse_osc_request(&packet).unwrap(),
        Action::TrackClapCollectResources { track_name, instance_id }
            if track_name == "drums" && instance_id == 0
    ));
}

#[cfg(feature = "plugins")]
#[test]
fn parses_clip_plugin_state_and_resource_commands() {
    let packet = osc_packet_with_args(
        "/clip_plugin/snapshot_state",
        "ssii",
        &[
            OscArg::String("drums".to_string()),
            OscArg::String("clap".to_string()),
            OscArg::Int(1),
            OscArg::Int(0),
        ],
    );
    assert!(matches!(
        parse_osc_request(&packet).unwrap(),
        Action::ClipClapSnapshotState { track_name, clip_idx, instance_id }
            if track_name == "drums" && clip_idx == 1 && instance_id == 0
    ));

    let packet = osc_packet_with_args(
        "/clip_plugin/restore_state",
        "ssiis",
        &[
            OscArg::String("drums".to_string()),
            OscArg::String("clap".to_string()),
            OscArg::Int(1),
            OscArg::Int(0),
            OscArg::String(r#"{"bytes":[]}"#.to_string()),
        ],
    );
    assert!(matches!(
        parse_osc_request(&packet).unwrap(),
        Action::ClipClapRestoreState { track_name, clip_idx, instance_id, .. }
            if track_name == "drums" && clip_idx == 1 && instance_id == 0
    ));

    let packet = osc_packet_with_args(
        "/clip_plugin/restore_state",
        "ssiis",
        &[
            OscArg::String("drums".to_string()),
            OscArg::String("vst3".to_string()),
            OscArg::Int(1),
            OscArg::Int(0),
            OscArg::String(
                r#"{"plugin_id":"plug","component_state":[1,2],"controller_state":[3]}"#
                    .to_string(),
            ),
        ],
    );
    assert!(matches!(
        parse_osc_request(&packet).unwrap(),
        Action::ClipVst3RestoreState { track_name, clip_idx, instance_id, .. }
            if track_name == "drums" && clip_idx == 1 && instance_id == 0
    ));

    #[cfg(unix)]
    {
        let packet = osc_packet_with_args(
            "/clip_plugin/snapshot_state",
            "ssii",
            &[
                OscArg::String("drums".to_string()),
                OscArg::String("lv2".to_string()),
                OscArg::Int(1),
                OscArg::Int(0),
            ],
        );
        assert!(matches!(
            parse_osc_request(&packet).unwrap(),
            Action::ClipLv2SnapshotState { track_name, clip_idx, instance_id }
                if track_name == "drums" && clip_idx == 1 && instance_id == 0
        ));

        let packet = osc_packet_with_args(
            "/clip_plugin/restore_state",
            "ssiis",
            &[
                OscArg::String("drums".to_string()),
                OscArg::String("lv2".to_string()),
                OscArg::Int(1),
                OscArg::Int(0),
                OscArg::String(r#"{"bytes":[4,5,6]}"#.to_string()),
            ],
        );
        assert!(matches!(
            parse_osc_request(&packet).unwrap(),
            Action::ClipSetLv2PluginState { track_name, clip_idx, instance_id, state }
                if track_name == "drums"
                    && clip_idx == 1
                    && instance_id == 0
                    && state == vec![4, 5, 6]
        ));
    }

    let packet = osc_packet_with_args(
        "/clip_plugin/set_resource_dir",
        "ssiis",
        &[
            OscArg::String("drums".to_string()),
            OscArg::String("clap".to_string()),
            OscArg::Int(1),
            OscArg::Int(0),
            OscArg::String("/tmp/res".to_string()),
        ],
    );
    assert!(matches!(
        parse_osc_request(&packet).unwrap(),
        Action::ClipSetPluginResourceDir { track_name, clip_idx, instance_id, directory, shared, .. }
            if track_name == "drums" && clip_idx == 1 && instance_id == 0 && directory == "/tmp/res" && shared
    ));

    let packet = osc_packet_with_args(
        "/clip_plugin/collect_resources",
        "ssii",
        &[
            OscArg::String("drums".to_string()),
            OscArg::String("clap".to_string()),
            OscArg::Int(1),
            OscArg::Int(0),
        ],
    );
    assert!(matches!(
        parse_osc_request(&packet).unwrap(),
        Action::ClipClapCollectResources { track_name, clip_idx, instance_id }
            if track_name == "drums" && clip_idx == 1 && instance_id == 0
    ));
}
