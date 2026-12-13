use super::*;

impl Engine {
    pub fn check_if_leads_to_kind(
        &self,
        kind: Kind,
        current_track_name: &str,
        target_track_name: &str,
    ) -> bool {
        routing::would_create_cycle(
            &target_track_name.to_string(),
            &current_track_name.to_string(),
            |track_name| self.connected_neighbors(kind, track_name),
        )
    }

    pub(crate) fn connected_neighbors(&self, kind: Kind, current_track_name: &str) -> Vec<String> {
        let state = self.state.lock();
        let mut found_neighbors = Vec::new();

        if let Some(current_track_handle) = state.tracks.get(current_track_name) {
            let current_track = current_track_handle.lock();

            match kind {
                Kind::Audio => {
                    for out_port in &current_track.audio.outs {
                        let conns = out_port.connections();
                        for conn in conns.iter() {
                            for (name, next_track_handle) in &state.tracks {
                                let next_track = next_track_handle.lock();
                                let is_connected = next_track
                                    .audio
                                    .ins
                                    .iter()
                                    .any(|ins_port| Arc::ptr_eq(ins_port, conn));

                                if is_connected {
                                    found_neighbors.push(name.clone());
                                }
                            }
                        }
                    }
                }
                Kind::MIDI => {
                    for out_port in &current_track.midi.outs {
                        let conns = out_port.connections();
                        for conn in conns.iter() {
                            for (name, next_track_handle) in &state.tracks {
                                let next_track = next_track_handle.lock();
                                let is_connected = next_track
                                    .midi
                                    .ins
                                    .iter()
                                    .any(|ins_port| Arc::ptr_eq(ins_port, conn));

                                if is_connected {
                                    found_neighbors.push(name.clone());
                                }
                            }
                        }
                    }
                }
            }
        }
        found_neighbors
    }

    pub(crate) fn find_audio_io_owner(
        &self,
        state: &crate::state::State,
        io: &std::sync::Arc<crate::audio::io::AudioIO>,
    ) -> Option<(String, usize)> {
        for (name, track) in &state.tracks {
            let t = track.lock();
            for (i, out) in t.audio.outs.iter().enumerate() {
                if std::sync::Arc::ptr_eq(out, io) {
                    return Some((name.clone(), i));
                }
            }
            for (i, inp) in t.audio.ins.iter().enumerate() {
                if std::sync::Arc::ptr_eq(inp, io) {
                    return Some((name.clone(), i));
                }
            }
        }
        None
    }

    pub(crate) fn find_midi_io_owner(
        &self,
        state: &crate::state::State,
        io: &std::sync::Arc<crate::midi::io::MIDIIO>,
    ) -> Option<(String, usize, bool)> {
        for (name, track) in &state.tracks {
            let t = track.lock();
            for (i, out) in t.midi.outs.iter().enumerate() {
                if std::sync::Arc::ptr_eq(out, io) {
                    return Some((name.clone(), i, false));
                }
            }
            for (i, inp) in t.midi.ins.iter().enumerate() {
                if std::sync::Arc::ptr_eq(inp, io) {
                    return Some((name.clone(), i, true));
                }
            }
        }
        None
    }

    pub(crate) fn collect_descendant_track_names(&self, name: &str, out: &mut Vec<String>) {
        // Clone the child arcs while briefly holding the parent lock, then release it before
        // recursing so we never nest locks on the same thread.
        let child_arcs: Vec<crate::state::TrackHandle> = {
            let state = self.state.lock();
            if let Some(track) = state.tracks.get(name) {
                track.lock().child_tracks.clone()
            } else {
                Vec::new()
            }
        };
        for child in child_arcs {
            let child_name = { child.lock().name.clone() };
            self.collect_descendant_track_names(&child_name, out);
            out.push(child_name);
        }
    }
}
