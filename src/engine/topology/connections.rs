use super::*;

impl Engine {
    pub(crate) async fn handle_remove_track(&mut self, name: String, record_history: bool) {
        let mut descendant_names = Vec::new();
        self.collect_descendant_track_names(&name, &mut descendant_names);
        let names_to_remove: Vec<String> = descendant_names
            .iter()
            .cloned()
            .chain(std::iter::once(name.clone()))
            .collect();

        let combined_inverse = if record_history && !self.history_suspended {
            let mut inv = Vec::new();
            for n in &names_to_remove {
                if let Some(mut actions) =
                    create_inverse_actions(&Action::RemoveTrack(n.clone()), self.state.as_ref())
                {
                    inv.append(&mut actions);
                }
                for route in self
                    .hw_midi
                    .midi_hw_in_routes
                    .iter()
                    .filter(|r| &r.to_track == n)
                {
                    inv.push(Action::Connect {
                        from_track: format!("midi:hw:in:{}", route.device),
                        from_port: 0,
                        to_track: route.to_track.clone(),
                        to_port: route.to_port,
                        kind: Kind::MIDI,
                    });
                }
                for route in self
                    .hw_midi
                    .midi_hw_out_routes
                    .iter()
                    .filter(|r| &r.from_track == n)
                {
                    inv.push(Action::Connect {
                        from_track: route.from_track.clone(),
                        from_port: route.from_port,
                        to_track: format!("midi:hw:out:{}", route.device),
                        to_port: 0,
                        kind: Kind::MIDI,
                    });
                }
            }

            // Reorder so all AddTrack actions come first, then everything else, then
            // explicit Connect actions. This mirrors EndHistoryGroup and guarantees that
            // tracks are recreated before they are re-parented or reconnected.
            let mut add_tracks = Vec::new();
            let mut connections = Vec::new();
            let mut rest = Vec::new();
            for action in inv {
                match action {
                    Action::AddTrack { .. } => add_tracks.push(action),
                    Action::Connect { .. } => connections.push(action),
                    _ => rest.push(action),
                }
            }
            let mut ordered = add_tracks;
            ordered.extend(rest);
            ordered.extend(connections);
            ordered
        } else {
            Vec::new()
        };

        for n in &descendant_names {
            self.remove_single_track(n).await;
            self.notify_clients(Ok(Action::RemoveTrack(n.clone())))
                .await;
        }
        self.remove_single_track(&name).await;

        if record_history && !self.history_suspended && !combined_inverse.is_empty() {
            self.history.record(UndoEntry {
                forward_actions: vec![Action::RemoveTrack(name.clone())],
                inverse_actions: combined_inverse,
            });
        }
    }

    pub(crate) async fn handle_connect(
        &mut self,
        from_track: &str,
        from_port: usize,
        to_track: &str,
        to_port: usize,
        kind: Kind,
    ) {
        match kind {
            Kind::Audio => {
                if from_track == to_track && from_track != "hw:in" && to_track != "hw:out" {
                    let Some(track) = self.state.lock().tracks.get(from_track).cloned() else {
                        self.notify_clients(Err(format!("Track '{from_track}' not found")))
                            .await;
                        return;
                    };
                    let result = {
                        let mut track = track.lock();
                        track.connect_audio_connectable(
                            crate::connectable::ConnectableRef::TrackInput,
                            to_port,
                            crate::connectable::ConnectableRef::TrackOutput,
                            from_port,
                        )
                    };
                    if let Err(e) = result {
                        self.notify_clients(Err(e)).await;
                        return;
                    }
                    self.notify_clients(Ok(Action::TrackConnectAudio {
                        track_name: from_track.to_string(),
                        from: crate::connectable::ConnectableRef::TrackInput,
                        from_port: to_port,
                        to: crate::connectable::ConnectableRef::TrackOutput,
                        to_port: from_port,
                    }))
                    .await;
                    return;
                }
                let (from_audio_io, to_audio_io) =
                    self.resolve_audio_route_ports(from_track, from_port, to_track, to_port);
                match (from_audio_io, to_audio_io) {
                    (Some(source), Some(target)) => {
                        if from_track != "hw:in"
                            && to_track != "hw:out"
                            && self.check_if_leads_to_kind(Kind::Audio, to_track, from_track)
                        {
                            self.notify_clients(Err("Circular routing is not allowed!".into()))
                                .await;
                            return;
                        }
                        crate::audio::io::AudioIO::connect(&source, &target);
                    }
                    (None, _) => {
                        self.notify_clients(Err(format!(
                            "Source track '{}' not found",
                            from_track
                        )))
                        .await;
                    }
                    (_, None) => {
                        self.notify_clients(Err(format!(
                            "Destination track '{}' not found",
                            to_track
                        )))
                        .await;
                    }
                }
            }
            Kind::MIDI => {
                let from_hw_in_device = Self::midi_hw_in_device(from_track);
                let to_hw_out_device = Self::midi_hw_out_device(to_track);
                let from_is_invalid_hw = Self::midi_hw_out_device(from_track).is_some();
                let to_is_invalid_hw = Self::midi_hw_in_device(to_track).is_some();

                if from_is_invalid_hw || to_is_invalid_hw {
                    self.notify_clients(Err(
                        "Invalid MIDI hardware connection direction".to_string()
                    ))
                    .await;
                    return;
                }

                if from_hw_in_device.is_none()
                    && to_hw_out_device.is_none()
                    && from_track != to_track
                    && self.check_if_leads_to_kind(Kind::MIDI, to_track, from_track)
                {
                    self.notify_clients(Err("Circular routing is not allowed!".into()))
                        .await;
                    return;
                }

                if from_track == to_track {
                    let Some(track) = self.state.lock().tracks.get(from_track).cloned() else {
                        self.notify_clients(Err(format!("Track '{from_track}' not found")))
                            .await;
                        return;
                    };
                    let result = {
                        let mut track = track.lock();
                        track.connect_midi_connectable(
                            crate::connectable::ConnectableRef::TrackInput,
                            to_port,
                            crate::connectable::ConnectableRef::TrackOutput,
                            from_port,
                        )
                    };
                    if let Err(e) = result {
                        self.notify_clients(Err(e)).await;
                        return;
                    }
                    self.notify_clients(Ok(Action::TrackConnectMidi {
                        track_name: from_track.to_string(),
                        from: crate::connectable::ConnectableRef::TrackInput,
                        from_port: to_port,
                        to: crate::connectable::ConnectableRef::TrackOutput,
                        to_port: from_port,
                    }))
                    .await;
                    return;
                }

                let state = self.state.lock();
                let from_track_handle = state.tracks.get(from_track);
                let to_track_handle = state.tracks.get(to_track);

                if let (Some(from_device), Some(to_device)) = (from_hw_in_device, to_hw_out_device)
                {
                    let route = MidiHwThruRoute {
                        from_device: from_device.to_string(),
                        to_device: to_device.to_string(),
                    };
                    if !self.hw_midi.midi_hw_thru_routes.iter().any(|r| r == &route) {
                        self.hw_midi.midi_hw_thru_routes.push(route);
                    }
                } else if let Some(device) = from_hw_in_device {
                    if let Some(t_t) = to_track_handle {
                        if t_t.lock().midi.ins.get(to_port).is_none() {
                            self.notify_clients(Err(format!(
                                "MIDI input port {} not found on track '{}'",
                                to_port, to_track
                            )))
                            .await;
                            return;
                        }
                        #[cfg(target_os = "freebsd")]
                        t_t.hardware_midi_input();
                        let route = MidiHwInRoute {
                            device: device.to_string(),
                            to_track: to_track.to_string(),
                            to_port,
                        };
                        if !self.hw_midi.midi_hw_in_routes.iter().any(|r| r == &route) {
                            self.hw_midi.midi_hw_in_routes.push(route);
                        }
                    } else {
                        self.notify_clients(Err(format!(
                            "MIDI destination track not found: {}",
                            to_track
                        )))
                        .await;
                    }
                } else if let Some(device) = to_hw_out_device {
                    if let Some(f_t) = from_track_handle {
                        if f_t.lock().midi.outs.get(from_port).is_none() {
                            self.notify_clients(Err(format!(
                                "MIDI output port {} not found on track '{}'",
                                from_port, from_track
                            )))
                            .await;
                            return;
                        }
                        let route = MidiHwOutRoute {
                            from_track: from_track.to_string(),
                            from_port,
                            device: device.to_string(),
                        };
                        if !self.hw_midi.midi_hw_out_routes.iter().any(|r| r == &route) {
                            self.hw_midi.midi_hw_out_routes.push(route);
                            self.hw_midi.master_routes_dirty = true;
                        }
                    } else {
                        self.notify_clients(Err(format!(
                            "MIDI source track not found: {}",
                            from_track
                        )))
                        .await;
                    }
                } else {
                    match (from_track_handle, to_track_handle) {
                        (Some(f_t), Some(t_t)) => {
                            let to_in_res = t_t.lock().midi.ins.get(to_port).cloned();
                            if let Some(to_in) = to_in_res {
                                let mut from_track = f_t.lock();
                                if let Err(e) = from_track.midi.connect_out(from_port, to_in) {
                                    self.notify_clients(Err(e)).await;
                                    return;
                                }
                                from_track.invalidate_midi_route_cache();
                            } else {
                                self.notify_clients(Err(format!(
                                    "MIDI input port {} not found on track '{}'",
                                    to_port, to_track
                                )))
                                .await;
                            }
                        }
                        _ => {
                            self.notify_clients(Err(format!(
                                "MIDI tracks not found: {} or {}",
                                from_track, to_track
                            )))
                            .await;
                        }
                    }
                }
            }
        };
    }

    pub(crate) async fn handle_disconnect(&mut self, action: Action) {
        let Action::Disconnect {
            ref from_track,
            from_port,
            ref to_track,
            to_port,
            kind,
        } = action
        else {
            return;
        };

        if from_track == to_track && from_track != "hw:in" && to_track != "hw:out" {
            let Some(track) = self.state.lock().tracks.get(from_track).cloned() else {
                self.notify_clients(Err(format!("Track '{from_track}' not found")))
                    .await;
                return;
            };
            match kind {
                Kind::Audio => {
                    let result = {
                        let mut track = track.lock();
                        track.disconnect_audio_connectable(
                            crate::connectable::ConnectableRef::TrackInput,
                            to_port,
                            crate::connectable::ConnectableRef::TrackOutput,
                            from_port,
                        )
                    };
                    if let Err(e) = result {
                        self.notify_clients(Err(e)).await;
                        return;
                    }
                    self.notify_clients(Ok(Action::TrackDisconnectAudio {
                        track_name: from_track.clone(),
                        from: crate::connectable::ConnectableRef::TrackInput,
                        from_port: to_port,
                        to: crate::connectable::ConnectableRef::TrackOutput,
                        to_port: from_port,
                    }))
                    .await;
                }
                Kind::MIDI => {
                    let result = {
                        let mut track = track.lock();
                        track.disconnect_midi_connectable(
                            crate::connectable::ConnectableRef::TrackInput,
                            to_port,
                            crate::connectable::ConnectableRef::TrackOutput,
                            from_port,
                        )
                    };
                    if let Err(e) = result {
                        self.notify_clients(Err(e)).await;
                        return;
                    }
                    self.notify_clients(Ok(Action::TrackDisconnectMidi {
                        track_name: from_track.clone(),
                        from: crate::connectable::ConnectableRef::TrackInput,
                        from_port: to_port,
                        to: crate::connectable::ConnectableRef::TrackOutput,
                        to_port: from_port,
                    }))
                    .await;
                }
            }
            return;
        }

        if kind == Kind::Audio {
            if let Err(e) = self.disconnect_audio_route_and_notify(action.clone()).await {
                self.notify_clients(Err(e)).await;
            }
        } else if kind == Kind::MIDI {
            let from_hw_in_device = Self::midi_hw_in_device(from_track);
            let to_hw_out_device = Self::midi_hw_out_device(to_track);

            if let (Some(from_device), Some(to_device)) = (from_hw_in_device, to_hw_out_device) {
                let before = self.hw_midi.midi_hw_thru_routes.len();
                self.hw_midi
                    .midi_hw_thru_routes
                    .retain(|r| !(r.from_device == from_device && r.to_device == to_device));
                if self.hw_midi.midi_hw_thru_routes.len() < before {
                    self.notify_clients(Ok(action.clone())).await;
                } else {
                    self.notify_clients(Err(format!(
                        "Disconnect failed: MIDI route not found ({} -> {})",
                        from_track, to_track
                    )))
                    .await;
                }
                return;
            }

            if let Some(device) = from_hw_in_device {
                let before = self.hw_midi.midi_hw_in_routes.len();
                self.hw_midi.midi_hw_in_routes.retain(|r| {
                    !(r.device == device && r.to_track == *to_track && r.to_port == to_port)
                });
                if self.hw_midi.midi_hw_in_routes.len() < before {
                    self.notify_clients(Ok(action.clone())).await;
                } else {
                    self.notify_clients(Err(format!(
                        "Disconnect failed: MIDI route not found ({} -> {})",
                        from_track, to_track
                    )))
                    .await;
                }
                return;
            }

            if let Some(device) = to_hw_out_device {
                let before = self.hw_midi.midi_hw_out_routes.len();
                self.hw_midi.midi_hw_out_routes.retain(|r| {
                    !(r.from_track == *from_track && r.from_port == from_port && r.device == device)
                });
                if self.hw_midi.midi_hw_out_routes.len() < before {
                    self.hw_midi.master_routes_dirty = true;
                    self.notify_clients(Ok(action.clone())).await;
                } else {
                    self.notify_clients(Err(format!(
                        "Disconnect failed: MIDI route not found ({} -> {})",
                        from_track, to_track
                    )))
                    .await;
                }
                return;
            }

            let state = self.state.lock();
            if let (Some(f_t), Some(t_t)) =
                (state.tracks.get(from_track), state.tracks.get(to_track))
                && let Some(to_in) = t_t.lock().midi.ins.get(to_port).cloned()
            {
                let mut from_track = f_t.lock();
                if let Err(e) = from_track.midi.disconnect_out(from_port, &to_in) {
                    self.notify_clients(Err(e)).await;
                } else {
                    from_track.invalidate_midi_route_cache();
                    self.notify_clients(Ok(action.clone())).await;
                }
            } else {
                self.notify_clients(Err(format!(
                    "Disconnect failed: MIDI ports not found ({} -> {})",
                    from_track, to_track
                )))
                .await;
            }
        }
    }
}
