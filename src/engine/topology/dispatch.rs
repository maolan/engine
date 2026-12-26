use super::*;

impl Engine {
    pub(crate) async fn handle_topology_request(&mut self, a: Action) -> bool {
        match a {
            Action::AddTrack { .. } => {
                self.handle_add_track(a.clone()).await;
            }
            Action::TrackAddAudioInput(..) => {
                if Self::box_bool(self.handle_track_add_audio_input(a.clone())).await {
                    return true;
                }
            }
            Action::TrackAddAudioOutput(..) => {
                if Self::box_bool(self.handle_track_add_audio_output(a.clone())).await {
                    return true;
                }
            }
            Action::TrackRemoveAudioInput(..) => {
                if Self::box_bool(self.handle_track_remove_audio_input(a.clone())).await {
                    return true;
                }
            }
            Action::TrackRemoveAudioOutput(..) => {
                if Self::box_bool(self.handle_track_remove_audio_output(a.clone())).await {
                    return true;
                }
            }
            Action::RenameTrack { .. } => {
                if Self::box_bool(self.handle_rename_track(a.clone())).await {
                    return true;
                }
            }
            Action::TrackLevel(ref name, level) => {
                if name == "hw:out" {
                    self.meters.hw_out_level_db = level;
                } else if let Some(track) = self.state_snapshot.load_full().tracks.get(name) {
                    track.lock().set_level(level);
                }
            }
            Action::TrackBalance(ref name, balance) => {
                if name == "hw:out" {
                    self.meters.hw_out_balance = balance.clamp(-1.0, 1.0);
                } else if let Some(track) = self.state_snapshot.load_full().tracks.get(name) {
                    track.lock().set_balance(balance);
                }
            }
            Action::TrackToggleMute(ref name) => {
                if name == "hw:out" {
                    self.meters.hw_out_muted = !self.meters.hw_out_muted;
                } else if let Some(track) = self.state_snapshot.load_full().tracks.get(name) {
                    track.lock().mute();
                }
            }
            Action::TrackTogglePhase(ref name) => {
                if let Some(track) = self.state_snapshot.load_full().tracks.get(name) {
                    track.lock().invert_phase();
                }
            }
            Action::TrackToggleSolo(ref name) => {
                if name == "hw:out" {
                    return true;
                }
                if let Some(track) = self.state_snapshot.load_full().tracks.get(name) {
                    track.lock().solo();
                }
            }
            Action::TrackToggleMaster(ref name) => {
                if let Some(track) = self.state_snapshot.load_full().tracks.get(name) {
                    track.lock().toggle_master();
                }
            }
            Action::TrackToggleInputMonitor {
                ref track_name,
                lane,
            } => {
                if let Some(track) = self.state_snapshot.load_full().tracks.get(track_name) {
                    track.lock().toggle_input_monitor(lane);
                }
            }
            Action::TrackToggleDiskMonitor {
                ref track_name,
                lane,
            } => {
                if let Some(track) = self.state_snapshot.load_full().tracks.get(track_name) {
                    track.lock().toggle_disk_monitor(lane);
                }
            }
            Action::TrackToggleMidiInputMonitor {
                ref track_name,
                lane,
            } => {
                if let Some(track) = self.state_snapshot.load_full().tracks.get(track_name) {
                    track.lock().toggle_midi_input_monitor(lane);
                }
            }
            Action::TrackToggleMidiDiskMonitor {
                ref track_name,
                lane,
            } => {
                if let Some(track) = self.state_snapshot.load_full().tracks.get(track_name) {
                    track.lock().toggle_midi_disk_monitor(lane);
                }
            }
            Action::TrackSetColor {
                ref track_name,
                color,
            } => {
                if let Some(track) = self.state_snapshot.load_full().tracks.get(track_name) {
                    track.lock().color = color;
                }
            }
            Action::TrackSetExtraLatency {
                ref track_name,
                input_samples,
                output_samples,
            } => {
                if let Some(track) = self.state_snapshot.load_full().tracks.get(track_name) {
                    let track = track.lock();
                    track.set_extra_input_latency(input_samples);
                    track.set_extra_output_latency(output_samples);
                }
            }
            Action::TrackSetContentKind { .. } => {
                if Self::box_bool(self.handle_track_set_content_kind(a.clone())).await {
                    return true;
                }
            }
            Action::TrackSetFolder { .. } => {
                if Self::box_bool(self.handle_track_set_folder(a.clone())).await {
                    return true;
                }
            }
            Action::TrackSetParent {
                ref track_name,
                ref parent_name,
            } => {
                self.handle_track_set_parent(track_name.as_str(), parent_name.as_deref())
                    .await;
            }
            Action::TrackToggleFolder { .. } => {
                if Self::box_bool(self.handle_track_toggle_folder(a.clone())).await {
                    return true;
                }
            }
            Action::TrackSetMidiLaneChannel { .. } => {
                if Self::box_bool(self.handle_track_set_midi_lane_channel(a.clone())).await {
                    return true;
                }
            }
            Action::TrackSetMpeZone { .. } => {
                if Self::box_bool(self.handle_track_set_mpe_zone(a.clone())).await {
                    return true;
                }
            }
            Action::TrackSetMpePitchBendSensitivity { .. } => {
                if Self::box_bool(self.handle_track_set_mpe_pitch_bend_sensitivity(a.clone())).await
                {
                    return true;
                }
            }
            Action::TrackSetFrozen { .. } => {
                if Self::box_bool(self.handle_track_set_frozen(a.clone())).await {
                    return true;
                }
            }
            Action::TrackClearDefaultPassthrough { .. } => {
                if Self::box_bool(self.handle_track_clear_default_passthrough(a.clone())).await {
                    return true;
                }
            }
            Action::ClipMove { .. } => {
                self.handle_clip_move(a.clone()).await;
            }
            Action::AddClip { .. } => {
                if Self::box_bool(self.handle_add_clip(a.clone())).await {
                    return true;
                }
            }
            Action::AddGroupedClip { .. } => {
                if Self::box_bool(self.handle_add_grouped_clip(a.clone())).await {
                    return true;
                }
            }
            Action::RemoveClip {
                ref track_name,
                kind,
                ref clip_indices,
            } => {
                self.remove_clips_from_track(track_name, kind, clip_indices);
            }
            Action::MoveClipToUnused {
                ref track_name,
                kind,
                ref clip_indices,
            } => {
                self.move_clips_to_unused(track_name, kind, clip_indices);
            }
            Action::DeleteUnusedClips { ref clip_ids } => {
                self.delete_unused_clips(clip_ids);
            }
            Action::SetUnusedClips {
                ref audio,
                ref midi,
            } => {
                self.set_unused_clips(audio.clone(), midi.clone());
            }
            Action::RenameClip {
                ref track_name,
                kind,
                clip_index,
                ref new_name,
            } => {
                self.rename_clip_references(track_name, kind, clip_index, new_name);
            }
            Action::SetClipIdentity {
                ref track_name,
                kind,
                clip_index,
                ref new_id,
                ref new_name,
            } => {
                self.set_clip_identity(track_name, kind, clip_index, new_id, new_name);
            }
            Action::SetClipSourceName {
                ref track_name,
                kind,
                clip_index,
                ref name,
            } => {
                self.set_clip_source_name(track_name, clip_index, kind, name.clone());
            }
            Action::SetClipFade { .. } => {
                if Self::box_bool(self.handle_set_clip_fade(a.clone())).await {
                    return true;
                }
            }
            Action::SetClipBounds {
                ref track_name,
                clip_index,
                kind,
                start,
                length,
                offset,
            } => {
                self.set_clip_bounds(track_name, clip_index, kind, start, length, offset);
            }
            Action::SyncClipBounds {
                ref track_name,
                clip_index,
                kind,
                start,
                length,
                offset,
            } => {
                self.set_clip_bounds(track_name, clip_index, kind, start, length, offset);
            }
            Action::SetClipMuted {
                ref track_name,
                clip_index,
                kind,
                muted,
            } => {
                self.set_clip_muted(track_name, clip_index, kind, muted);
            }
            Action::SetClipReversed {
                ref track_name,
                clip_index,
                kind,
                reversed,
            } => {
                self.set_clip_reversed(track_name, clip_index, kind, reversed);
            }
            Action::SetClipGroove {
                ref track_name,
                clip_index,
                kind,
                ref groove,
            } => {
                self.set_clip_groove(track_name, clip_index, kind, groove.clone());
            }
            Action::SetClipGainDb {
                ref track_name,
                clip_index,
                kind,
                gain_db,
            } => {
                self.set_clip_gain_db(track_name, clip_index, kind, gain_db);
            }
            #[cfg(feature = "plugins")]
            Action::SetClipPluginGraphJson {
                ref track_name,
                clip_index,
                ref plugin_graph_json,
            } => {
                if let Some(track) = self.state_snapshot.load_full().tracks.get(track_name) {
                    let track = track.lock();
                    track.audio.update_clip(clip_index, |clip| {
                        clip.plugin_graph_json = plugin_graph_json.clone();
                    });
                }
            }
            Action::SetClipPitchCorrection { .. } => {
                if Self::box_bool(self.handle_set_clip_pitch_correction(a.clone())).await {
                    return true;
                }
            }
            Action::Connect {
                ref from_track,
                from_port,
                ref to_track,
                to_port,
                kind,
            } => {
                self.handle_connect(
                    from_track.as_str(),
                    from_port,
                    to_track.as_str(),
                    to_port,
                    kind,
                )
                .await;
            }
            Action::Disconnect { .. } => {
                self.handle_disconnect(a.clone()).await;
            }
            _ => {}
        }
        false
    }
}
