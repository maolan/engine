use super::*;

impl TrackData {
    pub(super) fn sum_graph_audio_inputs_into(
        &mut self,
        input_ports: &[Arc<AudioIO>],
        frames: usize,
        track_inputs: &[&mut [f32]],
        output_buffers: &HashMap<usize, Vec<f32>>,
        source_latencies: &HashMap<usize, usize>,
        input_buffers: &mut Vec<Vec<f32>>,
    ) {
        input_buffers.resize_with(input_ports.len(), Vec::new);
        for (input, dst) in input_ports.iter().zip(input_buffers.iter_mut()) {
            dst.clear();
            dst.resize(frames, 0.0);
            let mut max_latency = 0;
            input.visit_connections(|source| {
                let key = Arc::as_ptr(source) as usize;
                max_latency = max_latency.max(source_latencies.get(&key).copied().unwrap_or(0));
            });
            let mut source_idx = 0;
            input.visit_connections(|source| {
                let key = Arc::as_ptr(source) as usize;
                let src = Self::source_slice_for_graph_key(
                    &self.audio.ins,
                    key,
                    track_inputs,
                    output_buffers,
                );
                if let Some(src) = src {
                    let latency = source_latencies.get(&key).copied().unwrap_or(0);
                    let delay = max_latency.saturating_sub(latency);
                    let line = self
                        .rt
                        .plugin_delay_lines
                        .entry((Arc::as_ptr(input) as usize, source_idx))
                        .or_default();
                    line.process(src, delay, dst, source_idx != 0);
                }
                source_idx += 1;
            });
        }
    }

    pub(crate) fn process_track_plugins_in_graph_order_with_audio_buffers(
        &mut self,
        frames: usize,
        track_inputs: &[&mut [f32]],
        scratch: &mut PluginGraphScratch,
    ) {
        self.apply_transport_sample_snapshot();
        let mut order = std::mem::take(&mut scratch.order);
        self.plugin_process_order_into(&mut order);
        let mut processed = std::mem::take(&mut scratch.processed);
        processed.clear();
        let mut output_buffers = std::mem::take(&mut scratch.output_buffers);
        let mut source_latencies = std::mem::take(&mut scratch.source_latencies);
        source_latencies.clear();
        source_latencies.extend(
            self.audio
                .ins
                .iter()
                .map(|input| (Arc::as_ptr(input) as usize, 0)),
        );
        let mut plugin_output_keys = std::mem::take(&mut scratch.output_keys);
        self.plugin_output_keys_into(&mut plugin_output_keys);
        output_buffers.retain(|key, _| plugin_output_keys.contains(key));
        let mut ready_outputs = std::mem::take(&mut scratch.ready_outputs);
        ready_outputs.clear();
        self.rt.folder_processed_midi_plugins.clear();
        self.rt.folder_plugin_midi_node_events.clear();
        self.rt.echoed_parameter_updates.clear();

        let can_skip_plugins = !self.is_realtime_domain()
            && self.rt.last_render_block_silent
            && self.rt.folder_input_midi_events.is_empty()
            && track_inputs
                .iter()
                .all(|input| input.iter().all(|&sample| sample == 0.0));
        if !can_skip_plugins {
            while processed.len() < order.len() {
                let mut progressed = false;
                for &(kind, idx) in &order {
                    if processed.contains(&(kind, idx)) {
                        continue;
                    }
                    match kind {
                        PluginKind::Clap => {
                            let processor = self.clap_plugins[idx].processor.clone();
                            let input_ports = processor.audio_inputs_snapshot();
                            if !Self::graph_audio_inputs_ready(
                                &input_ports,
                                &plugin_output_keys,
                                &ready_outputs,
                            ) {
                                continue;
                            }
                            let node =
                                PluginGraphNode::ClapPluginInstance(self.clap_plugins[idx].id);
                            self.plugin_midi_input_events(
                                &node,
                                processor.midi_input_count(),
                                &self.rt.folder_input_midi_events,
                                &self.rt.folder_plugin_midi_node_events,
                            );
                            scratch.input_slices.clear();
                            self.sum_graph_audio_inputs_into(
                                &input_ports,
                                frames,
                                track_inputs,
                                &output_buffers,
                                &source_latencies,
                                &mut scratch.input_buffers,
                            );
                            scratch
                                .input_slices
                                .extend(scratch.input_buffers.iter().map(|buffer| unsafe {
                                    std::slice::from_raw_parts(buffer.as_ptr(), buffer.len())
                                }));
                            scratch.output_ptrs.clear();
                            scratch.output_slices.clear();
                            let output_ports = processor.audio_outputs_snapshot();
                            // Reserve first: inserting below must not grow the map,
                            // which would move buffers already pointed to in output_ptrs.
                            output_buffers.reserve(output_ports.len());
                            for port in output_ports.iter() {
                                let key = Arc::as_ptr(port) as usize;
                                let buffer = output_buffers.entry(key).or_default();
                                buffer.clear();
                                buffer.resize(frames, 0.0);
                                scratch.output_ptrs.push(buffer);
                            }
                            scratch.output_slices.extend(
                                scratch
                                    .output_ptrs
                                    .iter()
                                    .map(|ptr| unsafe { (&mut **ptr).as_mut_slice() }),
                            );
                            let midi_outputs = processor.process_with_audio_buffers(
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
                                &scratch.input_slices,
                                &mut scratch.output_slices,
                            );
                            for port in processor.audio_outputs_snapshot().iter() {
                                let key = Arc::as_ptr(port) as usize;
                                ready_outputs.insert(key);
                                source_latencies.insert(
                                    key,
                                    self.plugin_node_input_latency(&node, &source_latencies)
                                        .saturating_add(processor.latency_samples()),
                                );
                            }
                            for ev in processor.drain_echoed_parameters() {
                                self.rt.echoed_parameter_updates.push(
                                    crate::track::clap_parameter_event_action(
                                        &self.name,
                                        self.clap_plugins[idx].id,
                                        ev,
                                    ),
                                );
                            }
                            for evt in midi_outputs {
                                self.rt
                                    .folder_plugin_midi_node_events
                                    .entry((node.clone(), evt.port))
                                    .or_default()
                                    .push(evt.event);
                            }
                            self.rt.folder_processed_midi_plugins.insert(node);
                        }
                        PluginKind::Vst3 => {
                            let processor = self.vst3_plugins[idx].processor.clone();
                            let input_ports = processor.audio_inputs_snapshot();
                            if !Self::graph_audio_inputs_ready(
                                input_ports,
                                &plugin_output_keys,
                                &ready_outputs,
                            ) {
                                continue;
                            }
                            let node =
                                PluginGraphNode::Vst3PluginInstance(self.vst3_plugins[idx].id);
                            self.plugin_midi_input_events(
                                &node,
                                processor.midi_input_count(),
                                &self.rt.folder_input_midi_events,
                                &self.rt.folder_plugin_midi_node_events,
                            );
                            scratch.input_slices.clear();
                            self.sum_graph_audio_inputs_into(
                                input_ports,
                                frames,
                                track_inputs,
                                &output_buffers,
                                &source_latencies,
                                &mut scratch.input_buffers,
                            );
                            scratch
                                .input_slices
                                .extend(scratch.input_buffers.iter().map(|buffer| unsafe {
                                    std::slice::from_raw_parts(buffer.as_ptr(), buffer.len())
                                }));
                            scratch.output_ptrs.clear();
                            scratch.output_slices.clear();
                            let output_ports = processor.audio_outputs_snapshot();
                            // Reserve first: inserting below must not grow the map,
                            // which would move buffers already pointed to in output_ptrs.
                            output_buffers.reserve(output_ports.len());
                            for port in output_ports.iter() {
                                let key = Arc::as_ptr(port) as usize;
                                let buffer = output_buffers.entry(key).or_default();
                                buffer.clear();
                                buffer.resize(frames, 0.0);
                                scratch.output_ptrs.push(buffer);
                            }
                            scratch.output_slices.extend(
                                scratch
                                    .output_ptrs
                                    .iter()
                                    .map(|ptr| unsafe { (&mut **ptr).as_mut_slice() }),
                            );
                            let midi_outputs = processor.process_with_audio_buffers(
                                frames,
                                &scratch.input_slices,
                                &mut scratch.output_slices,
                            );
                            for port in processor.audio_outputs_snapshot().iter() {
                                let key = Arc::as_ptr(port) as usize;
                                ready_outputs.insert(key);
                                source_latencies.insert(
                                    key,
                                    self.plugin_node_input_latency(&node, &source_latencies)
                                        .saturating_add(processor.latency_samples()),
                                );
                            }
                            for ev in processor.drain_echoed_parameters() {
                                self.rt.echoed_parameter_updates.push(
                                    crate::message::Action::TrackSetVst3Parameter {
                                        track_name: self.name.clone(),
                                        instance_id: self.vst3_plugins[idx].id,
                                        param_id: ev.param_index,
                                        value: ev.value,
                                    },
                                );
                            }
                            if !midi_outputs.is_empty() {
                                self.rt
                                    .folder_plugin_midi_node_events
                                    .insert((node.clone(), 0), midi_outputs);
                            }
                            self.rt.folder_processed_midi_plugins.insert(node);
                        }
                        #[cfg(target_os = "macos")]
                        PluginKind::Au => {
                            let processor = self.au_plugins[idx].processor.clone();
                            let input_ports = processor.audio_inputs_snapshot();
                            if !Self::graph_audio_inputs_ready(
                                input_ports,
                                &plugin_output_keys,
                                &ready_outputs,
                            ) {
                                continue;
                            }
                            let node = PluginGraphNode::AuPluginInstance(self.au_plugins[idx].id);
                            self.plugin_midi_input_events(
                                &node,
                                processor.midi_input_count(),
                                &self.rt.folder_input_midi_events,
                                &self.rt.folder_plugin_midi_node_events,
                            );
                            scratch.input_slices.clear();
                            self.sum_graph_audio_inputs_into(
                                input_ports,
                                frames,
                                track_inputs,
                                &output_buffers,
                                &source_latencies,
                                &mut scratch.input_buffers,
                            );
                            scratch
                                .input_slices
                                .extend(scratch.input_buffers.iter().map(|buffer| unsafe {
                                    std::slice::from_raw_parts(buffer.as_ptr(), buffer.len())
                                }));
                            scratch.output_ptrs.clear();
                            scratch.output_slices.clear();
                            let output_ports = processor.audio_outputs_snapshot();
                            // Reserve first: inserting below must not grow the map,
                            // which would move buffers already pointed to in output_ptrs.
                            output_buffers.reserve(output_ports.len());
                            for port in output_ports.iter() {
                                let key = Arc::as_ptr(port) as usize;
                                let buffer = output_buffers.entry(key).or_default();
                                buffer.clear();
                                buffer.resize(frames, 0.0);
                                scratch.output_ptrs.push(buffer);
                            }
                            scratch.output_slices.extend(
                                scratch
                                    .output_ptrs
                                    .iter()
                                    .map(|ptr| unsafe { (&mut **ptr).as_mut_slice() }),
                            );
                            let midi_outputs = processor.process_with_audio_buffers(
                                frames,
                                &scratch.input_slices,
                                &mut scratch.output_slices,
                            );
                            for port in processor.audio_outputs_snapshot().iter() {
                                let key = Arc::as_ptr(port) as usize;
                                ready_outputs.insert(key);
                                source_latencies.insert(
                                    key,
                                    self.plugin_node_input_latency(&node, &source_latencies)
                                        .saturating_add(processor.latency_samples()),
                                );
                            }
                            for ev in processor.drain_echoed_parameters() {
                                self.rt.echoed_parameter_updates.push(
                                    crate::message::Action::TrackSetAuParameter {
                                        track_name: self.name.clone(),
                                        instance_id: self.au_plugins[idx].id,
                                        param_index: ev.param_index,
                                        value: ev.value,
                                    },
                                );
                            }
                            if !midi_outputs.is_empty() {
                                self.rt
                                    .folder_plugin_midi_node_events
                                    .insert((node.clone(), 0), midi_outputs);
                            }
                            self.rt.folder_processed_midi_plugins.insert(node);
                        }
                        #[cfg(unix)]
                        PluginKind::Lv2 => {
                            let processor = self.lv2_plugins[idx].processor.clone();
                            let input_ports = processor.audio_inputs_snapshot();
                            if !Self::graph_audio_inputs_ready(
                                input_ports,
                                &plugin_output_keys,
                                &ready_outputs,
                            ) {
                                continue;
                            }
                            let node = PluginGraphNode::Lv2PluginInstance(self.lv2_plugins[idx].id);
                            self.plugin_midi_input_events(
                                &node,
                                processor.midi_input_count(),
                                &self.rt.folder_input_midi_events,
                                &self.rt.folder_plugin_midi_node_events,
                            );
                            scratch.input_slices.clear();
                            self.sum_graph_audio_inputs_into(
                                input_ports,
                                frames,
                                track_inputs,
                                &output_buffers,
                                &source_latencies,
                                &mut scratch.input_buffers,
                            );
                            scratch
                                .input_slices
                                .extend(scratch.input_buffers.iter().map(|buffer| unsafe {
                                    std::slice::from_raw_parts(buffer.as_ptr(), buffer.len())
                                }));
                            scratch.output_ptrs.clear();
                            scratch.output_slices.clear();
                            let output_ports = processor.audio_outputs_snapshot();
                            // Reserve first: inserting below must not grow the map,
                            // which would move buffers already pointed to in output_ptrs.
                            output_buffers.reserve(output_ports.len());
                            for port in output_ports.iter() {
                                let key = Arc::as_ptr(port) as usize;
                                let buffer = output_buffers.entry(key).or_default();
                                buffer.clear();
                                buffer.resize(frames, 0.0);
                                scratch.output_ptrs.push(buffer);
                            }
                            scratch.output_slices.extend(
                                scratch
                                    .output_ptrs
                                    .iter()
                                    .map(|ptr| unsafe { (&mut **ptr).as_mut_slice() }),
                            );
                            let midi_outputs = processor.process_with_audio_buffers(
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
                                &scratch.input_slices,
                                &mut scratch.output_slices,
                            );
                            for port in processor.audio_outputs_snapshot().iter() {
                                let key = Arc::as_ptr(port) as usize;
                                ready_outputs.insert(key);
                                source_latencies.insert(
                                    key,
                                    self.plugin_node_input_latency(&node, &source_latencies)
                                        .saturating_add(processor.latency_samples()),
                                );
                            }
                            for ev in processor.drain_echoed_parameters() {
                                self.rt.echoed_parameter_updates.push(
                                    crate::message::Action::TrackSetLv2ControlValue {
                                        track_name: self.name.clone(),
                                        instance_id: self.lv2_plugins[idx].id,
                                        index: ev.param_index,
                                        value: ev.value,
                                    },
                                );
                            }
                            if !midi_outputs.is_empty() {
                                self.rt
                                    .folder_plugin_midi_node_events
                                    .insert((node.clone(), 0), midi_outputs);
                            }
                            self.rt.folder_processed_midi_plugins.insert(node);
                        }
                    }
                    processed.insert((kind, idx));
                    progressed = true;
                }
                if !progressed {
                    break;
                }
            }
        }

        Self::zero_plugin_output_buffers_into(
            frames,
            &plugin_output_keys,
            &ready_outputs,
            &mut output_buffers,
        );
        scratch.order = order;
        scratch.processed = processed;
        scratch.output_buffers = output_buffers;
        scratch.source_latencies = source_latencies;
        scratch.output_keys = plugin_output_keys;
        scratch.ready_outputs = ready_outputs;
    }
}
