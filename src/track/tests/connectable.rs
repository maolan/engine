use super::*;

#[test]
fn connectable_connections_reports_default_audio_passthrough() {
    let track = Track::new("t".to_string(), 1, 1, 0, 0, 8, 48_000.0);
    let connections = track.connectable_connections();

    assert!(connections.iter().any(|c| {
        c.kind == Kind::Audio
            && c.from == crate::connectable::ConnectableRef::TrackInput
            && c.from_port == 0
            && c.to == crate::connectable::ConnectableRef::TrackOutput
            && c.to_port == 0
    }));
}

#[test]
fn connectable_connections_reports_child_to_folder_output() {
    let mut folder = Track::new_folder("Folder".to_string(), 1, 1, 0, 0, 8, 48_000.0);
    let child = Arc::new(Track::new("Child".to_string(), 1, 1, 0, 0, 8, 48_000.0));
    {
        let child_lock = child.lock();
        AudioIO::connect(&child_lock.audio.outs[0], &folder.audio.outs[0]);
    }
    folder.child_tracks.push(child);

    let connections = folder.connectable_connections();
    assert!(connections.iter().any(|c| {
        c.kind == Kind::Audio
            && c.from == crate::connectable::ConnectableRef::ChildTrack("Child".to_string())
            && c.from_port == 0
            && c.to == crate::connectable::ConnectableRef::TrackOutput
            && c.to_port == 0
    }));
}

#[test]
fn connect_audio_connectable_links_child_output_to_track_input() {
    let mut track = Track::new("Parent".to_string(), 1, 1, 0, 0, 8, 48_000.0);
    track.clear_default_passthrough();
    let child = Arc::new(Track::new("Child".to_string(), 1, 1, 0, 0, 8, 48_000.0));
    track.child_tracks.push(child);

    track
        .connect_audio_connectable(
            crate::connectable::ConnectableRef::ChildTrack("Child".to_string()),
            0,
            crate::connectable::ConnectableRef::TrackInput,
            0,
        )
        .unwrap();

    let child_out = track.child_tracks[0].lock().audio.outs[0].clone();
    assert!(
        track.audio.ins[0]
            .connections()
            .iter()
            .any(|c| Arc::ptr_eq(c, &child_out))
    );
}

#[test]
fn connect_midi_connectable_links_child_output_to_track_input() {
    let mut track = Track::new("Parent".to_string(), 0, 0, 1, 1, 8, 48_000.0);
    track.clear_default_passthrough();
    let child = Arc::new(Track::new("Child".to_string(), 0, 0, 1, 1, 8, 48_000.0));
    track.child_tracks.push(child);

    track
        .connect_midi_connectable(
            crate::connectable::ConnectableRef::ChildTrack("Child".to_string()),
            0,
            crate::connectable::ConnectableRef::TrackInput,
            0,
        )
        .unwrap();

    let child_out = track.child_tracks[0].lock().midi.outs[0].clone();
    assert!(
        track.midi.ins[0]
            .sources()
            .iter()
            .any(|s| Arc::ptr_eq(s, &child_out))
    );
}

#[test]
fn connect_audio_connectable_links_track_input_to_child_input() {
    let mut track = Track::new_folder("Parent".to_string(), 1, 1, 0, 0, 8, 48_000.0);
    let child = Arc::new(Track::new("Child".to_string(), 1, 1, 0, 0, 8, 48_000.0));
    track.child_tracks.push(child);

    track
        .connect_audio_connectable(
            crate::connectable::ConnectableRef::TrackInput,
            0,
            crate::connectable::ConnectableRef::ChildTrack("Child".to_string()),
            0,
        )
        .unwrap();

    let parent_in = track.audio.ins[0].clone();
    assert!(
        track.child_tracks[0].lock().audio.ins[0]
            .connections()
            .iter()
            .any(|c| Arc::ptr_eq(c, &parent_in))
    );
}

#[test]
fn connect_midi_connectable_links_track_input_to_child_input() {
    let mut track = Track::new_folder("Parent".to_string(), 0, 0, 1, 1, 8, 48_000.0);
    let child = Arc::new(Track::new("Child".to_string(), 0, 0, 1, 1, 8, 48_000.0));
    track.child_tracks.push(child);

    track
        .connect_midi_connectable(
            crate::connectable::ConnectableRef::TrackInput,
            0,
            crate::connectable::ConnectableRef::ChildTrack("Child".to_string()),
            0,
        )
        .unwrap();

    let parent_in = track.midi.ins[0].clone();
    assert!(
        track.child_tracks[0].lock().midi.ins[0]
            .sources()
            .iter()
            .any(|s| Arc::ptr_eq(s, &parent_in))
    );
}

#[cfg(feature = "plugins")]
#[test]
fn connect_audio_connectable_rejects_track_input_as_source() {
    let mut track = Track::new("t".to_string(), 1, 1, 0, 0, 8, 48_000.0);
    let err = track
        .connect_audio_connectable(
            crate::connectable::ConnectableRef::TrackInput,
            0,
            crate::connectable::ConnectableRef::ClapPlugin(0),
            0,
        )
        .unwrap_err();
    assert!(err.contains("cannot be used as an audio source"));
}

#[test]
fn disconnect_audio_connectable_allows_track_input_source() {
    let mut track = Track::new("Parent".to_string(), 1, 1, 0, 0, 8, 48_000.0);
    let child = Arc::new(Track::new("Child".to_string(), 1, 1, 0, 0, 8, 48_000.0));
    {
        let child_lock = child.lock();
        AudioIO::connect(&track.audio.ins[0], &child_lock.audio.ins[0]);
    }
    track.child_tracks.push(child);

    track
        .disconnect_audio_connectable(
            crate::connectable::ConnectableRef::TrackInput,
            0,
            crate::connectable::ConnectableRef::ChildTrack("Child".to_string()),
            0,
        )
        .unwrap();

    assert!(
        track.child_tracks[0].lock().audio.ins[0]
            .connections()
            .is_empty()
    );
}

#[test]
fn connect_audio_connectable_recreates_default_track_passthrough() {
    let mut track = Track::new("Parent".to_string(), 1, 1, 0, 0, 8, 48_000.0);
    track.clear_default_passthrough();

    track
        .connect_audio_connectable(
            crate::connectable::ConnectableRef::TrackInput,
            0,
            crate::connectable::ConnectableRef::TrackOutput,
            0,
        )
        .unwrap();

    assert!(
        track.audio.outs[0]
            .connections()
            .iter()
            .any(|c| Arc::ptr_eq(c, &track.audio.ins[0]))
    );
    assert!(
        track.audio.ins[0]
            .connections()
            .iter()
            .all(|c| !Arc::ptr_eq(c, &track.audio.outs[0]))
    );
}

#[test]
fn disconnect_midi_connectable_allows_track_input_source() {
    let mut track = Track::new("Parent".to_string(), 0, 0, 1, 1, 8, 48_000.0);
    let child = Arc::new(Track::new("Child".to_string(), 0, 0, 1, 1, 8, 48_000.0));
    {
        let child_lock = child.lock();
        MIDIIO::connect(&track.midi.ins[0], &child_lock.midi.ins[0]);
    }
    track.child_tracks.push(child);

    track
        .disconnect_midi_connectable(
            crate::connectable::ConnectableRef::TrackInput,
            0,
            crate::connectable::ConnectableRef::ChildTrack("Child".to_string()),
            0,
        )
        .unwrap();

    assert!(
        track.child_tracks[0].lock().midi.ins[0]
            .sources()
            .is_empty()
    );
}

#[test]
fn connect_midi_connectable_recreates_default_track_passthrough() {
    let mut track = Track::new("Parent".to_string(), 0, 0, 1, 1, 8, 48_000.0);
    track.clear_default_passthrough();

    track
        .connect_midi_connectable(
            crate::connectable::ConnectableRef::TrackInput,
            0,
            crate::connectable::ConnectableRef::TrackOutput,
            0,
        )
        .unwrap();

    assert!(
        track.midi.outs[0]
            .sources()
            .iter()
            .any(|s| Arc::ptr_eq(s, &track.midi.ins[0]))
    );
}
