use super::*;

impl Engine {
    pub(crate) fn upstream_audio_track_names(
        &self,
        seeds: &std::collections::HashSet<String>,
    ) -> std::collections::HashSet<String> {
        let state = self.state.lock();
        let mut output_to_track: std::collections::HashMap<
            *const crate::audio::io::AudioIO,
            String,
        > = std::collections::HashMap::new();
        for (name, track) in &state.tracks {
            let t = track.lock();
            for out in &t.audio.outs {
                output_to_track.insert(std::sync::Arc::as_ptr(out), name.clone());
            }
        }
        let mut upstream = std::collections::HashSet::new();
        let mut to_process: Vec<String> = seeds.iter().cloned().collect();
        let mut processed = std::collections::HashSet::new();
        while let Some(target_name) = to_process.pop() {
            if !processed.insert(target_name.clone()) {
                continue;
            }
            if let Some(target_track) = state.tracks.get(&target_name) {
                let tt = target_track.lock();
                for input in &tt.audio.ins {
                    for conn in input.connections().iter() {
                        let conn_ptr = std::sync::Arc::as_ptr(conn);
                        if let Some(source_name) = output_to_track.get(&conn_ptr)
                            && source_name != &target_name
                            && !seeds.contains(source_name)
                        {
                            upstream.insert(source_name.clone());
                            to_process.push(source_name.clone());
                        }
                    }
                }
            }
        }
        upstream
    }

    pub(crate) fn is_track_in_soloed_folder(
        &self,
        track: &crate::track::TrackData,
        tracks: &std::collections::HashMap<String, crate::state::TrackHandle>,
    ) -> bool {
        let mut current = track.parent_track.clone();
        while let Some(parent_name) = current {
            if let Some(parent) = tracks.get(&parent_name) {
                let p = parent.lock();
                if p.soloed() {
                    return true;
                }
                current = p.parent_track.clone();
            } else {
                break;
            }
        }
        false
    }

    pub(crate) fn is_track_in_muted_folder(
        &self,
        track: &crate::track::TrackData,
        tracks: &std::collections::HashMap<String, crate::state::TrackHandle>,
    ) -> bool {
        let mut current = track.parent_track.clone();
        while let Some(parent_name) = current {
            if let Some(parent) = tracks.get(&parent_name) {
                let p = parent.lock();
                if p.muted() {
                    return true;
                }
                current = p.parent_track.clone();
            } else {
                break;
            }
        }
        false
    }

    pub(crate) fn folder_has_soloed_descendant(
        &self,
        folder_name: &str,
        tracks: &std::collections::HashMap<String, crate::state::TrackHandle>,
    ) -> bool {
        for track in tracks.values() {
            let t = track.lock();
            if !t.soloed() {
                continue;
            }
            let mut current = t.parent_track.clone();
            while let Some(parent_name) = current {
                if parent_name == folder_name {
                    return true;
                }
                if let Some(parent) = tracks.get(&parent_name) {
                    current = parent.lock().parent_track.clone();
                } else {
                    break;
                }
            }
        }
        false
    }

    pub(crate) fn refresh_realtime_infection(&self) {
        let state = self.state.lock();
        let live_seeds: std::collections::HashSet<String> = state
            .tracks
            .iter()
            .filter_map(|(name, track)| {
                let t = track.lock();
                if t.armed() && t.input_monitor().iter().any(|&m| m) {
                    Some(name.clone())
                } else {
                    None
                }
            })
            .collect();
        let mut output_owner: std::collections::HashMap<*const crate::audio::io::AudioIO, String> =
            std::collections::HashMap::new();
        for (name, track) in state.tracks.iter() {
            let t = track.lock();
            for out in &t.audio.outs {
                output_owner.insert(std::sync::Arc::as_ptr(out), name.clone());
            }
        }

        let mut infected = live_seeds.clone();
        let mut mixed_nodes = std::collections::HashSet::new();
        loop {
            let mut changed = false;
            for (name, track) in state.tracks.iter() {
                let t = track.lock();
                let mut upstream_owners = std::collections::HashSet::new();
                for input in &t.audio.ins {
                    for conn in input.connections().iter() {
                        if let Some(owner) = output_owner.get(&std::sync::Arc::as_ptr(conn)) {
                            upstream_owners.insert(owner.clone());
                        }
                    }
                }
                if upstream_owners.is_empty() {
                    continue;
                }
                let has_realtime = upstream_owners
                    .iter()
                    .any(|owner| infected.contains(owner) || live_seeds.contains(owner));
                let has_playback = upstream_owners
                    .iter()
                    .any(|owner| !infected.contains(owner) && !live_seeds.contains(owner));
                if has_realtime && has_playback {
                    mixed_nodes.insert(name.clone());
                }
                if has_realtime && infected.insert(name.clone()) {
                    changed = true;
                }
            }
            if !changed {
                break;
            }
        }

        for (name, track) in state.tracks.iter() {
            let forced = infected.contains(name) && !live_seeds.contains(name);
            let mut t = track.lock();
            t.set_shared_realtime_mixed(mixed_nodes.contains(name));
            t.set_force_realtime_domain(forced);
        }
    }

    pub(crate) fn apply_mute_solo_policy(&mut self) {
        let mut newly_disabled_tracks: Vec<String> = Vec::new();
        {
            let tracks = &self.state.lock().tracks;
            let soloed: std::collections::HashSet<String> = tracks
                .iter()
                .filter_map(|(name, t)| {
                    if t.lock().soloed() {
                        Some(name.clone())
                    } else {
                        None
                    }
                })
                .collect();
            let any_soloed = !soloed.is_empty();
            let upstream = if any_soloed {
                self.upstream_audio_track_names(&soloed)
            } else {
                std::collections::HashSet::new()
            };
            for track in tracks.values() {
                let t = track.lock();
                let was_enabled = t.output_enabled();
                let in_soloed_folder = self.is_track_in_soloed_folder(&t, tracks);
                let in_muted_folder = self.is_track_in_muted_folder(&t, tracks);
                let folder_with_soloed_child =
                    t.is_folder && self.folder_has_soloed_descendant(&t.name, tracks);
                let enabled = if t.is_master() {
                    !t.muted() && !in_muted_folder
                } else if any_soloed {
                    (t.soloed()
                        || upstream.contains(&t.name)
                        || in_soloed_folder
                        || folder_with_soloed_child)
                        && !t.muted()
                        && !in_muted_folder
                } else {
                    !t.muted() && !in_muted_folder
                };
                t.set_output_enabled(enabled);
                if was_enabled && !enabled {
                    newly_disabled_tracks.push(t.name.clone());
                }
            }
        }
        let mut note_off_events = Vec::new();
        for track_name in newly_disabled_tracks {
            note_off_events.extend(self.note_off_events_for_track(&track_name));
        }
        if !note_off_events.is_empty() {
            self.hw_midi
                .pending_hw_midi_out_events_by_device
                .extend(note_off_events);
        }
    }

    pub(crate) fn track_handle_by_name(
        &self,
        track_name: &str,
    ) -> Option<crate::state::TrackHandle> {
        self.state.lock().tracks.get(track_name).cloned()
    }

    pub(crate) fn track_handle_or_err(
        &self,
        track_name: &str,
    ) -> Result<crate::state::TrackHandle, String> {
        self.track_handle_by_name(track_name)
            .ok_or_else(|| format!("Track not found: {track_name}"))
    }
}
