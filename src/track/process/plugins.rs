use super::*;

impl TrackData {
    #[cfg(feature = "plugins")]
    pub fn process_plugin_with_audio_buffers(
        &mut self,
        kind: PluginKind,
        index: usize,
        audio_inputs: &[&[f32]],
        audio_outputs: &mut [&mut [f32]],
    ) {
        self.apply_transport_sample_snapshot();
        let frames = self.compute_process_frames();
        // Plugin implementations are allowed to leave an output port
        // untouched. Always present a zeroed destination so an output from a
        // previous cycle cannot leak into the current one.
        for output in audio_outputs.iter_mut() {
            output.fill(0.0);
        }

        match kind {
            PluginKind::Clap => {
                if index >= self.clap_plugins.len() {
                    return;
                }
                let processor = self.clap_plugins[index].processor.clone();
                let node = PluginGraphNode::ClapPluginInstance(self.clap_plugins[index].id);
                if !self.plugin_midi_ready(&node, &self.rt.folder_processed_midi_plugins) {
                    return;
                }
                self.plugin_midi_input_events(
                    &node,
                    processor.midi_input_count(),
                    &self.rt.folder_input_midi_events,
                    &self.rt.folder_plugin_midi_node_events,
                );
                let outputs = processor.process_with_audio_buffers(
                    frames,
                    &[],
                    crate::plugins::types::ClapTransportInfo {
                        transport_sample: self.rt.transport_sample,
                        playing: (self.disk_monitor().iter().any(|&m| m)
                            || self.midi_disk_monitor().iter().any(|&m| m))
                            && self.rt.clip_playback_enabled,
                        loop_enabled: self.rt.loop_enabled,
                        loop_range_samples: self.rt.loop_range_samples,
                        bpm: self.rt.tempo_bpm,
                        tsig_num: self.rt.tsig_num,
                        tsig_denom: self.rt.tsig_denom,
                    },
                    audio_inputs,
                    audio_outputs,
                );
                let track_name = &self.name;
                for ev in processor.drain_echoed_parameters() {
                    self.rt.echoed_parameter_updates.push(
                        crate::message::Action::TrackSetClapParameter {
                            track_name: track_name.clone(),
                            instance_id: self.clap_plugins[index].id,
                            param_id: ev.param_index,
                            value: ev.value as f64,
                        },
                    );
                }
                for evt in outputs {
                    self.rt
                        .folder_plugin_midi_node_events
                        .entry((node.clone(), evt.port))
                        .or_default()
                        .push(evt.event);
                }
                self.rt.folder_processed_midi_plugins.insert(node);
            }
            PluginKind::Vst3 => {
                if index >= self.vst3_plugins.len() {
                    return;
                }
                let processor = self.vst3_plugins[index].processor.clone();
                let node = PluginGraphNode::Vst3PluginInstance(self.vst3_plugins[index].id);
                if !self.plugin_midi_ready(&node, &self.rt.folder_processed_midi_plugins) {
                    return;
                }
                self.plugin_midi_input_events(
                    &node,
                    processor.midi_input_count(),
                    &self.rt.folder_input_midi_events,
                    &self.rt.folder_plugin_midi_node_events,
                );
                let outputs =
                    processor.process_with_audio_buffers(frames, audio_inputs, audio_outputs);
                let track_name = &self.name;
                for ev in processor.drain_echoed_parameters() {
                    self.rt.echoed_parameter_updates.push(
                        crate::message::Action::TrackSetVst3Parameter {
                            track_name: track_name.clone(),
                            instance_id: self.vst3_plugins[index].id,
                            param_id: ev.param_index,
                            value: ev.value,
                        },
                    );
                }
                if !outputs.is_empty() {
                    self.rt
                        .folder_plugin_midi_node_events
                        .insert((node.clone(), 0), outputs);
                }
                self.rt.folder_processed_midi_plugins.insert(node);
            }
            #[cfg(target_os = "macos")]
            PluginKind::Au => {
                if index >= self.au_plugins.len() {
                    return;
                }
                let processor = self.au_plugins[index].processor.clone();
                let node = PluginGraphNode::AuPluginInstance(self.au_plugins[index].id);
                if !self.plugin_midi_ready(&node, &self.rt.folder_processed_midi_plugins) {
                    return;
                }
                self.plugin_midi_input_events(
                    &node,
                    processor.midi_input_count(),
                    &self.rt.folder_input_midi_events,
                    &self.rt.folder_plugin_midi_node_events,
                );
                let outputs =
                    processor.process_with_audio_buffers(frames, audio_inputs, audio_outputs);
                let track_name = &self.name;
                for ev in processor.drain_echoed_parameters() {
                    self.rt.echoed_parameter_updates.push(
                        crate::message::Action::TrackSetAuParameter {
                            track_name: track_name.clone(),
                            instance_id: self.au_plugins[index].id,
                            param_index: ev.param_index,
                            value: ev.value,
                        },
                    );
                }
                if !outputs.is_empty() {
                    self.rt
                        .folder_plugin_midi_node_events
                        .insert((node.clone(), 0), outputs);
                }
                self.rt.folder_processed_midi_plugins.insert(node);
            }
            #[cfg(unix)]
            PluginKind::Lv2 => {
                if index >= self.lv2_plugins.len() {
                    return;
                }
                let processor = self.lv2_plugins[index].processor.clone();
                let node = PluginGraphNode::Lv2PluginInstance(self.lv2_plugins[index].id);
                if !self.plugin_midi_ready(&node, &self.rt.folder_processed_midi_plugins) {
                    return;
                }
                self.plugin_midi_input_events(
                    &node,
                    processor.midi_input_count(),
                    &self.rt.folder_input_midi_events,
                    &self.rt.folder_plugin_midi_node_events,
                );
                let outputs = processor.process_with_audio_buffers(
                    frames,
                    crate::plugins::types::Lv2TransportInfo {
                        transport_sample: self.rt.transport_sample,
                        playing: (self.disk_monitor().iter().any(|&m| m)
                            || self.midi_disk_monitor().iter().any(|&m| m))
                            && self.rt.clip_playback_enabled,
                        bpm: self.rt.tempo_bpm,
                        tsig_num: self.rt.tsig_num,
                        tsig_denom: self.rt.tsig_denom,
                    },
                    audio_inputs,
                    audio_outputs,
                );
                let track_name = &self.name;
                for ev in processor.drain_echoed_parameters() {
                    self.rt.echoed_parameter_updates.push(
                        crate::message::Action::TrackSetLv2ControlValue {
                            track_name: track_name.clone(),
                            instance_id: self.lv2_plugins[index].id,
                            index: ev.param_index,
                            value: ev.value,
                        },
                    );
                }
                if !outputs.is_empty() {
                    self.rt
                        .folder_plugin_midi_node_events
                        .insert((node.clone(), 0), outputs);
                }
                self.rt.folder_processed_midi_plugins.insert(node);
            }
        }
    }

    pub(super) fn arena_source_slice<'a>(
        source_buffers: &'a [(usize, &'a [f32], usize)],
        source: &Arc<AudioIO>,
    ) -> Option<&'a [f32]> {
        let key = Arc::as_ptr(source) as usize;
        source_buffers
            .iter()
            .find_map(|(candidate, buffer, _)| (*candidate == key).then_some(*buffer))
    }

    pub(super) fn arena_source_latency(
        source_buffers: &[(usize, &[f32], usize)],
        source: &Arc<AudioIO>,
    ) -> usize {
        let key = Arc::as_ptr(source) as usize;
        source_buffers
            .iter()
            .find_map(|(candidate, _, latency)| (*candidate == key).then_some(*latency))
            .unwrap_or(0)
    }

    pub(super) fn with_source_buffer<R>(
        source_buffers: &[(usize, &[f32], usize)],
        source: &Arc<AudioIO>,
        f: impl FnOnce(&[f32]) -> R,
    ) -> Option<R> {
        Self::arena_source_slice(source_buffers, source).map(f)
    }
}
