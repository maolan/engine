use super::*;

impl Engine {
    pub(crate) async fn handle_track_set_parent(
        &mut self,
        track_name: &str,
        parent_name: Option<&str>,
    ) {
        let track = match self.track_handle_or_err(track_name) {
            Ok(track) => track,
            Err(e) => {
                self.notify_clients(Err(e)).await;
                return;
            }
        };
        if parent_name == Some(track_name) {
            self.notify_clients(Err("Track cannot be its own parent".to_string()))
                .await;
            return;
        }

        // The master track cannot be made part of a folder.
        if parent_name.is_some() && track.lock().is_master() {
            self.notify_clients(Err(format!(
                "Track '{}' is the master track and cannot be made part of a folder",
                track_name
            )))
            .await;
            return;
        }

        // Validate the new parent is a folder (if any).
        if let Some(parent_name) = parent_name {
            let state = self.state.lock();
            let parent = state.tracks.get(parent_name);
            if parent.is_none() {
                self.notify_clients(Err(format!(
                    "Parent track '{}' does not exist",
                    parent_name
                )))
                .await;
                return;
            }
            if !parent.unwrap().lock().is_folder {
                self.notify_clients(Err(format!("Track '{}' is not a folder", parent_name)))
                    .await;
                return;
            }
        }

        // Disconnect from the old parent and update its child list.
        {
            let old_parent_name = track.lock().parent_track.clone();
            if let Some(old_parent_name) = old_parent_name {
                let state = self.state.lock();
                if let (Some(parent_arc), Some(child_arc)) = (
                    state.tracks.get(&old_parent_name).cloned(),
                    state.tracks.get(track_name).cloned(),
                ) {
                    {
                        let mut parent = parent_arc.lock();
                        parent.child_tracks.retain(|c| c.lock().name != *track_name);
                    }
                    {
                        let mut child = child_arc.lock();
                        let parent = parent_arc.lock();
                        child.disconnect_from_parent(&parent);
                    }
                }
            }
        }

        let mut disconnect_actions = Vec::new();

        // Keep routes within the moved subtree, including child-to-folder outputs.
        // Audio output connections are bidirectional, so removing every connection
        // on the folder output would also disconnect its children.
        let mut internal_audio_ports = Vec::new();
        let mut internal_midi_ports = Vec::new();
        let mut internal_tracks = std::collections::HashSet::new();
        let mut pending = vec![track.clone()];
        while let Some(member) = pending.pop() {
            let member = member.lock();
            if !internal_tracks.insert(member.name.clone()) {
                continue;
            }
            internal_audio_ports.extend(member.audio.ins.iter().cloned());
            internal_audio_ports.extend(member.audio.outs.iter().cloned());
            internal_midi_ports.extend(member.midi.ins.iter().cloned());
            internal_midi_ports.extend(member.midi.outs.iter().cloned());
            pending.extend(member.child_tracks.iter().cloned());
        }

        // Remove external audio and MIDI connections involving this track.
        {
            let state = self.state.lock();
            let hw_inputs = self.all_hw_input_audio_ports();
            let hw_outputs = self.all_hw_output_audio_ports();
            if let Some(child_arc) = state.tracks.get(track_name).cloned() {
                let child = child_arc.lock();
                for (port_idx, inp) in child.audio.ins.iter().enumerate() {
                    let sources = inp.connections();
                    for src in sources.iter() {
                        if internal_audio_ports
                            .iter()
                            .any(|port| Arc::ptr_eq(port, src))
                        {
                            continue;
                        }
                        crate::report_error(
                            AudioIO::disconnect(src, inp),
                            "Failed to disconnect removed hardware input",
                        );
                        if let Some((src_name, src_port)) =
                            self.find_audio_io_owner(self.state.as_ref(), src)
                        {
                            disconnect_actions.push(Action::Disconnect {
                                from_track: src_name,
                                from_port: src_port,
                                to_track: track_name.to_string(),
                                to_port: port_idx,
                                kind: Kind::Audio,
                            });
                        } else if let Some(src_port) = hw_inputs
                            .iter()
                            .position(|hw_in| std::sync::Arc::ptr_eq(hw_in, src))
                        {
                            disconnect_actions.push(Action::Disconnect {
                                from_track: "hw:in".to_string(),
                                from_port: src_port,
                                to_track: track_name.to_string(),
                                to_port: port_idx,
                                kind: Kind::Audio,
                            });
                        }
                    }
                }
                for (port_idx, out) in child.audio.outs.iter().enumerate() {
                    let targets = out.connections();
                    for tgt in targets.iter() {
                        if internal_audio_ports
                            .iter()
                            .any(|port| Arc::ptr_eq(port, tgt))
                        {
                            continue;
                        }
                        crate::report_error(
                            AudioIO::disconnect(out, tgt),
                            "Failed to disconnect removed hardware output",
                        );
                        if let Some((tgt_name, tgt_port)) =
                            self.find_audio_io_owner(self.state.as_ref(), tgt)
                        {
                            disconnect_actions.push(Action::Disconnect {
                                from_track: track_name.to_string(),
                                from_port: port_idx,
                                to_track: tgt_name,
                                to_port: tgt_port,
                                kind: Kind::Audio,
                            });
                        } else if let Some(tgt_port) = hw_outputs
                            .iter()
                            .position(|hw_out| std::sync::Arc::ptr_eq(hw_out, tgt))
                        {
                            disconnect_actions.push(Action::Disconnect {
                                from_track: track_name.to_string(),
                                from_port: port_idx,
                                to_track: "hw:out".to_string(),
                                to_port: tgt_port,
                                kind: Kind::Audio,
                            });
                        }
                    }
                }

                // Remove MIDI hardware routes.
                for route in self
                    .hw_midi
                    .midi_hw_in_routes
                    .iter()
                    .filter(|r| r.to_track == track_name)
                {
                    disconnect_actions.push(Action::Disconnect {
                        from_track: format!("midi:hw:in:{}", route.device),
                        from_port: 0,
                        to_track: track_name.to_string(),
                        to_port: route.to_port,
                        kind: Kind::MIDI,
                    });
                }
                self.hw_midi
                    .midi_hw_in_routes
                    .retain(|r| r.to_track != track_name);

                for route in self
                    .hw_midi
                    .midi_hw_out_routes
                    .iter()
                    .filter(|r| r.from_track == track_name)
                {
                    disconnect_actions.push(Action::Disconnect {
                        from_track: track_name.to_string(),
                        from_port: route.from_port,
                        to_track: format!("midi:hw:out:{}", route.device),
                        to_port: 0,
                        kind: Kind::MIDI,
                    });
                }
                self.hw_midi
                    .midi_hw_out_routes
                    .retain(|r| r.from_track != track_name);
                self.hw_midi.master_routes_dirty = true;

                // Remove track-to-track MIDI connections where this track is the source.
                for (port_idx, out) in child.midi.outs.iter().enumerate() {
                    let targets = out.connections();
                    for tgt in targets {
                        if internal_midi_ports
                            .iter()
                            .any(|port| Arc::ptr_eq(port, &tgt))
                        {
                            continue;
                        }
                        if let Some((tgt_name, tgt_port, _)) =
                            self.find_midi_io_owner(self.state.as_ref(), &tgt)
                        {
                            crate::report_error(
                                MIDIIO::disconnect(out, &tgt),
                                "Failed to disconnect removed MIDI input",
                            );
                            disconnect_actions.push(Action::Disconnect {
                                from_track: track_name.to_string(),
                                from_port: port_idx,
                                to_track: tgt_name,
                                to_port: tgt_port,
                                kind: Kind::MIDI,
                            });
                        }
                    }
                }
            }

            // Remove track-to-track MIDI connections where this track is the target.
            let child_input_arcs: Vec<_> =
                if let Some(child_arc) = state.tracks.get(track_name).cloned() {
                    let child = child_arc.lock();
                    child.midi.ins.clone()
                } else {
                    Vec::new()
                };
            for (other_name, other_track) in &state.tracks {
                if internal_tracks.contains(other_name) {
                    continue;
                }
                let other = other_track.lock();
                for (out_port, out) in other.midi.outs.iter().enumerate() {
                    let targets = out.connections();
                    for tgt in targets {
                        if let Some(to_port) = child_input_arcs
                            .iter()
                            .position(|inp| std::sync::Arc::ptr_eq(inp, &tgt))
                        {
                            crate::report_error(
                                MIDIIO::disconnect(out, &tgt),
                                "Failed to disconnect removed MIDI output",
                            );
                            disconnect_actions.push(Action::Disconnect {
                                from_track: other_name.clone(),
                                from_port: out_port,
                                to_track: track_name.to_string(),
                                to_port,
                                kind: Kind::MIDI,
                            });
                        }
                    }
                }
            }
        }

        // Apply the parent change.
        {
            track.lock().parent_track = parent_name.map(str::to_string);
        }

        // Connect to the new parent and add to its child list.
        if let Some(parent_name) = parent_name {
            let state = self.state.lock();
            if let (Some(parent_arc), Some(child_arc)) = (
                state.tracks.get(parent_name).cloned(),
                state.tracks.get(track_name).cloned(),
            ) {
                {
                    let mut parent = parent_arc.lock();
                    parent.child_tracks.push(child_arc.clone());
                }
                {
                    let mut child = child_arc.lock();
                    let mut parent = parent_arc.lock();
                    // Folder input -> child input (one-to-one when counts match).
                    if parent.audio.ins.len() == child.audio.ins.len() {
                        for (parent_in, child_in) in
                            parent.audio.ins.iter().zip(child.audio.ins.iter())
                        {
                            Track::connect_directed_audio(parent_in, child_in);
                        }
                    }
                    // Child output -> folder output (one-to-one when counts match).
                    if parent.audio.outs.len() == child.audio.outs.len() {
                        for (child_out, parent_out) in
                            child.audio.outs.iter().zip(parent.audio.outs.iter())
                        {
                            AudioIO::connect(child_out, parent_out);
                        }
                    }
                    // Folder MIDI input -> child MIDI input (one-to-one when counts match).
                    if parent.midi.ins.len() == child.midi.ins.len() {
                        for (parent_in, child_in) in
                            parent.midi.ins.iter().zip(child.midi.ins.iter())
                        {
                            child_in.add_connection(parent_in);
                        }
                    }
                    // Child MIDI output -> folder MIDI output (one-to-one when counts match).
                    if parent.midi.outs.len() == child.midi.outs.len() {
                        for (child_out, parent_out) in
                            child.midi.outs.iter().zip(parent.midi.outs.iter())
                        {
                            child_out.add_connection(parent_out);
                        }
                    }
                    child.invalidate_audio_route_cache();
                    parent.invalidate_audio_route_cache();
                    child.invalidate_midi_route_cache();
                    parent.invalidate_midi_route_cache();
                }
            }
        }

        // Restore default input->output passthrough so audio/MIDI can flow
        // through the track whether it is a root track or a folder child.
        {
            let state = self.state.lock();
            if let Some(child_arc) = state.tracks.get(track_name).cloned() {
                let mut child = child_arc.lock();
                child.ensure_default_audio_passthrough();
                child.ensure_default_midi_passthrough();
            }
        }

        for action in disconnect_actions {
            self.notify_clients(Ok(action)).await;
        }

        self.notify_clients(Ok(Action::TrackSetParent {
            track_name: track_name.to_string(),
            parent_name: parent_name.map(str::to_string),
        }))
        .await;
    }
}
