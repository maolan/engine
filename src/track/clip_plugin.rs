use super::*;

pub(crate) enum AudioClipBuffer {
    /// Whole file decoded into memory (fallback when streaming setup fails,
    /// and used directly by tests/fixtures).
    #[cfg(any(feature = "audio", test))]
    Buffered { channels: usize, samples: Vec<f32> },
    /// Incrementally decoded by a producer thread into per-channel rings.
    #[cfg(feature = "audio")]
    Streaming(Arc<streaming::StreamingClipBuffer>),
    /// Engine-rate PCM/WAV file served by a producer thread that can seek
    /// to any frame in O(1); reads/writes go through per-channel rings.
    SeekableStreaming(Arc<seekable_streaming::SeekableStreamingClipBuffer>),
}

#[derive(Debug)]
pub(crate) struct ClipPitchShifter {
    pub(super) start: usize,
    pub(super) end: usize,
    pub(super) offset: usize,
    pub(super) input_channel: usize,
    pub(super) reversed: bool,
    pub(super) shifter: LivePitchShifter,
}

pub(crate) struct CachedClipGrooveShifter {
    pub(super) start: usize,
    pub(super) end: usize,
    pub(super) offset: usize,
    pub(super) settings: crate::groove::GrooveSettings,
    pub(super) bpm: f64,
    pub(super) shifter: crate::groove::LiveGrooveShifter,
}

#[cfg(feature = "plugins")]
#[derive(Debug)]
pub(crate) struct ClipPluginRuntime {
    pub(super) input_sources: Vec<Arc<AudioIO>>,
    pub(super) outputs: Vec<Arc<AudioIO>>,
    pub(super) clap_plugins: Vec<ClapInstance>,
    pub(super) vst3_plugins: Vec<Vst3Instance>,
    #[cfg(target_os = "macos")]
    pub(super) au_plugins: Vec<AuInstance>,
    #[cfg(unix)]
    pub(super) lv2_plugins: Vec<Lv2Instance>,
    pub(super) plugin_midi_connections: Vec<PluginGraphConnection>,
}

#[cfg(feature = "plugins")]
#[derive(Clone, Copy)]
pub(super) struct ClipRuntimeProcessContext {}

#[cfg(feature = "plugins")]
impl ClipPluginRuntime {
    pub(super) fn setup_ports(&self) {
        for source in &self.input_sources {
            source.setup();
        }
        for output in &self.outputs {
            output.setup();
        }
    }

    pub(super) fn connect_audio(
        &mut self,
        from_node: PluginGraphNode,
        from_port: usize,
        to_node: PluginGraphNode,
        to_port: usize,
    ) -> Result<(), String> {
        let source = self.source_io(&from_node, from_port)?;
        let target = self.target_io(&to_node, to_port)?;
        Track::connect_directed_audio(&source, &target);
        Ok(())
    }

    pub(super) fn connect_midi(
        &mut self,
        from_node: PluginGraphNode,
        from_port: usize,
        to_node: PluginGraphNode,
        to_port: usize,
    ) {
        self.plugin_midi_connections.push(PluginGraphConnection {
            from_node,
            from_port,
            to_node,
            to_port,
            kind: Kind::MIDI,
        });
    }

    pub(super) fn source_io(
        &self,
        node: &PluginGraphNode,
        port: usize,
    ) -> Result<Arc<AudioIO>, String> {
        match node {
            PluginGraphNode::TrackInput => self
                .input_sources
                .get(port)
                .cloned()
                .ok_or_else(|| format!("Invalid clip input port: {port}")),

            PluginGraphNode::ClapPluginInstance(id) => self
                .clap_plugins
                .iter()
                .find(|instance| instance.id == *id)
                .and_then(|instance| instance.processor.audio_outputs().get(port).cloned())
                .ok_or_else(|| format!("Invalid clip CLAP output port: {id}:{port}")),
            PluginGraphNode::Vst3PluginInstance(id) => self
                .vst3_plugins
                .iter()
                .find(|instance| instance.id == *id)
                .and_then(|instance| instance.processor.audio_outputs().get(port).cloned())
                .ok_or_else(|| format!("Invalid clip VST3 output port: {id}:{port}")),
            #[cfg(target_os = "macos")]
            PluginGraphNode::AuPluginInstance(id) => self
                .au_plugins
                .iter()
                .find(|instance| instance.id == *id)
                .and_then(|instance| instance.processor.audio_outputs().get(port).cloned())
                .ok_or_else(|| format!("Invalid clip AU output port: {id}:{port}")),
            #[cfg(unix)]
            PluginGraphNode::Lv2PluginInstance(id) => self
                .lv2_plugins
                .iter()
                .find(|instance| instance.id == *id)
                .and_then(|instance| instance.processor.audio_outputs().get(port).cloned())
                .ok_or_else(|| format!("Invalid clip LV2 output port: {id}:{port}")),
            PluginGraphNode::TrackOutput => Err("Clip output cannot be audio source".to_string()),
        }
    }

    pub(super) fn target_io(
        &self,
        node: &PluginGraphNode,
        port: usize,
    ) -> Result<Arc<AudioIO>, String> {
        match node {
            PluginGraphNode::TrackOutput => self
                .outputs
                .get(port)
                .cloned()
                .ok_or_else(|| format!("Invalid clip output port: {port}")),

            PluginGraphNode::ClapPluginInstance(id) => self
                .clap_plugins
                .iter()
                .find(|instance| instance.id == *id)
                .and_then(|instance| instance.processor.audio_inputs().get(port).cloned())
                .ok_or_else(|| format!("Invalid clip CLAP input port: {id}:{port}")),
            PluginGraphNode::Vst3PluginInstance(id) => self
                .vst3_plugins
                .iter()
                .find(|instance| instance.id == *id)
                .and_then(|instance| instance.processor.audio_inputs().get(port).cloned())
                .ok_or_else(|| format!("Invalid clip VST3 input port: {id}:{port}")),
            #[cfg(target_os = "macos")]
            PluginGraphNode::AuPluginInstance(id) => self
                .au_plugins
                .iter()
                .find(|instance| instance.id == *id)
                .and_then(|instance| instance.processor.audio_inputs().get(port).cloned())
                .ok_or_else(|| format!("Invalid clip AU input port: {id}:{port}")),
            #[cfg(unix)]
            PluginGraphNode::Lv2PluginInstance(id) => self
                .lv2_plugins
                .iter()
                .find(|instance| instance.id == *id)
                .and_then(|instance| instance.processor.audio_inputs().get(port).cloned())
                .ok_or_else(|| format!("Invalid clip LV2 input port: {id}:{port}")),
            PluginGraphNode::TrackInput => Err("Clip input cannot be audio target".to_string()),
        }
    }

    pub(super) fn process(
        &mut self,
        input_blocks: &[Vec<f32>],
        request_len: usize,
        _context: ClipRuntimeProcessContext,
    ) -> Vec<Vec<f32>> {
        self.setup_ports();
        let mut midi_node_events = HashMap::new();
        let plugin_outputs =
            self.process_plugins_in_graph_order(request_len, input_blocks, &mut midi_node_events);

        self.outputs
            .iter()
            .map(|output| {
                Self::sum_clip_audio_port(
                    output,
                    request_len,
                    &self.input_sources,
                    input_blocks,
                    &plugin_outputs,
                )
            })
            .collect()
    }

    pub(super) fn clip_source_slice<'a>(
        source: &Arc<AudioIO>,
        input_sources: &'a [Arc<AudioIO>],
        input_blocks: &'a [Vec<f32>],
        output_buffers: &'a HashMap<usize, Vec<f32>>,
    ) -> Option<&'a [f32]> {
        let key = Arc::as_ptr(source) as usize;
        if let Some((idx, _)) = input_sources
            .iter()
            .enumerate()
            .find(|(_, input)| Arc::as_ptr(input) as usize == key)
        {
            return input_blocks.get(idx).map(Vec::as_slice);
        }
        output_buffers.get(&key).map(Vec::as_slice)
    }

    pub(super) fn sum_clip_audio_port(
        port: &Arc<AudioIO>,
        frames: usize,
        input_sources: &[Arc<AudioIO>],
        input_blocks: &[Vec<f32>],
        output_buffers: &HashMap<usize, Vec<f32>>,
    ) -> Vec<f32> {
        let mut dst = vec![0.0; frames];
        let mut seeded = false;
        for source in port.connections().iter() {
            let Some(src) =
                Self::clip_source_slice(source, input_sources, input_blocks, output_buffers)
            else {
                continue;
            };
            if !seeded {
                crate::simd::copy_sanitized_inplace(&mut dst, src);
                seeded = true;
            } else {
                crate::simd::add_sanitized_inplace(&mut dst, src);
            }
        }
        dst
    }

    pub(super) fn clip_audio_inputs_ready(
        input_ports: &[Arc<AudioIO>],
        plugin_output_keys: &HashSet<usize>,
        output_buffers: &HashMap<usize, Vec<f32>>,
    ) -> bool {
        input_ports.iter().all(|input| {
            input.connections().iter().all(|source| {
                let key = Arc::as_ptr(source) as usize;
                !plugin_output_keys.contains(&key) || output_buffers.contains_key(&key)
            })
        })
    }

    pub(super) fn clip_plugin_output_keys(&self) -> HashSet<usize> {
        let mut keys = HashSet::new();
        for instance in &self.clap_plugins {
            keys.extend(
                instance
                    .processor
                    .audio_outputs()
                    .iter()
                    .map(|port| Arc::as_ptr(port) as usize),
            );
        }
        for instance in &self.vst3_plugins {
            keys.extend(
                instance
                    .processor
                    .audio_outputs()
                    .iter()
                    .map(|port| Arc::as_ptr(port) as usize),
            );
        }
        #[cfg(target_os = "macos")]
        for instance in &self.au_plugins {
            keys.extend(
                instance
                    .processor
                    .audio_outputs()
                    .iter()
                    .map(|port| Arc::as_ptr(port) as usize),
            );
        }
        #[cfg(unix)]
        for instance in &self.lv2_plugins {
            keys.extend(
                instance
                    .processor
                    .audio_outputs()
                    .iter()
                    .map(|port| Arc::as_ptr(port) as usize),
            );
        }
        keys
    }

    pub(super) fn process_plugins_in_graph_order(
        &self,
        frames: usize,
        input_blocks: &[Vec<f32>],
        midi_node_events: &mut HashMap<(PluginGraphNode, usize), Vec<MidiEvent>>,
    ) -> HashMap<usize, Vec<f32>> {
        let mut output_buffers = HashMap::<usize, Vec<f32>>::new();
        let plugin_output_keys = self.clip_plugin_output_keys();
        let mut clap_processed = vec![false; self.clap_plugins.len()];
        let mut vst3_processed = vec![false; self.vst3_plugins.len()];
        #[cfg(target_os = "macos")]
        let mut au_processed = vec![false; self.au_plugins.len()];
        #[cfg(unix)]
        let mut lv2_processed = vec![false; self.lv2_plugins.len()];
        #[cfg(target_os = "macos")]
        let mut remaining =
            clap_processed.len() + vst3_processed.len() + au_processed.len() + lv2_processed.len();
        #[cfg(all(unix, not(target_os = "macos")))]
        let mut remaining = clap_processed.len() + vst3_processed.len() + lv2_processed.len();
        #[cfg(not(unix))]
        let mut remaining = clap_processed.len() + vst3_processed.len();

        while remaining > 0 {
            let mut progressed = false;

            for (idx, done) in clap_processed.iter_mut().enumerate() {
                if *done {
                    continue;
                }
                let processor = self.clap_plugins[idx].processor.clone();
                let midi_ready = Self::plugin_midi_inputs_ready(processor.midi_input_ports());
                let node = PluginGraphNode::ClapPluginInstance(self.clap_plugins[idx].id);
                let input_ports = processor.audio_inputs();
                if !midi_ready
                    || !Self::clip_audio_inputs_ready(
                        &input_ports,
                        &plugin_output_keys,
                        &output_buffers,
                    )
                {
                    continue;
                }
                let _midi_inputs = Self::prepare_plugin_midi_inputs(processor.midi_input_ports());
                let input_buffers = input_ports
                    .iter()
                    .map(|input| {
                        Self::sum_clip_audio_port(
                            input,
                            frames,
                            &self.input_sources,
                            input_blocks,
                            &output_buffers,
                        )
                    })
                    .collect::<Vec<_>>();
                let mut output_buffers_for_plugin =
                    vec![vec![0.0; frames]; processor.audio_outputs().len()];
                let inputs = input_buffers.iter().map(Vec::as_slice).collect::<Vec<_>>();
                let mut outputs = output_buffers_for_plugin
                    .iter_mut()
                    .map(Vec::as_mut_slice)
                    .collect::<Vec<_>>();
                let midi_outputs = processor.process_with_audio_buffers(
                    frames,
                    &[],
                    crate::plugins::types::ClapTransportInfo::default(),
                    &inputs,
                    &mut outputs,
                );
                for (port, buffer) in processor
                    .audio_outputs()
                    .iter()
                    .zip(output_buffers_for_plugin)
                {
                    output_buffers.insert(Arc::as_ptr(port) as usize, buffer);
                }
                for evt in midi_outputs {
                    midi_node_events
                        .entry((node.clone(), evt.port))
                        .or_default()
                        .push(evt.event);
                }
                *done = true;
                remaining = remaining.saturating_sub(1);
                progressed = true;
            }

            for (idx, done) in vst3_processed.iter_mut().enumerate() {
                if *done {
                    continue;
                }
                let processor = self.vst3_plugins[idx].processor.clone();
                let midi_ready = Self::plugin_midi_inputs_ready(processor.midi_input_ports());
                let node = PluginGraphNode::Vst3PluginInstance(self.vst3_plugins[idx].id);
                if !midi_ready
                    || !Self::clip_audio_inputs_ready(
                        processor.audio_inputs(),
                        &plugin_output_keys,
                        &output_buffers,
                    )
                {
                    continue;
                }
                let _midi_inputs = Self::prepare_plugin_midi_inputs(processor.midi_input_ports());
                let input_buffers = processor
                    .audio_inputs()
                    .iter()
                    .map(|input| {
                        Self::sum_clip_audio_port(
                            input,
                            frames,
                            &self.input_sources,
                            input_blocks,
                            &output_buffers,
                        )
                    })
                    .collect::<Vec<_>>();
                let mut output_buffers_for_plugin =
                    vec![vec![0.0; frames]; processor.audio_outputs().len()];
                let inputs = input_buffers.iter().map(Vec::as_slice).collect::<Vec<_>>();
                let mut outputs = output_buffers_for_plugin
                    .iter_mut()
                    .map(Vec::as_mut_slice)
                    .collect::<Vec<_>>();
                let midi_outputs =
                    processor.process_with_audio_buffers(frames, &inputs, &mut outputs);
                for (port, buffer) in processor
                    .audio_outputs()
                    .iter()
                    .zip(output_buffers_for_plugin)
                {
                    output_buffers.insert(Arc::as_ptr(port) as usize, buffer);
                }
                if !midi_outputs.is_empty() {
                    midi_node_events.insert((node.clone(), 0), midi_outputs);
                }
                *done = true;
                remaining = remaining.saturating_sub(1);
                progressed = true;
            }

            #[cfg(target_os = "macos")]
            for (idx, done) in au_processed.iter_mut().enumerate() {
                if *done {
                    continue;
                }
                let processor = self.au_plugins[idx].processor.clone();
                let midi_ready = Self::plugin_midi_inputs_ready(processor.midi_input_ports());
                let node = PluginGraphNode::AuPluginInstance(self.au_plugins[idx].id);
                if !midi_ready
                    || !Self::clip_audio_inputs_ready(
                        processor.audio_inputs(),
                        &plugin_output_keys,
                        &output_buffers,
                    )
                {
                    continue;
                }
                let _midi_inputs = Self::prepare_plugin_midi_inputs(processor.midi_input_ports());
                let input_buffers = processor
                    .audio_inputs()
                    .iter()
                    .map(|input| {
                        Self::sum_clip_audio_port(
                            input,
                            frames,
                            &self.input_sources,
                            input_blocks,
                            &output_buffers,
                        )
                    })
                    .collect::<Vec<_>>();
                let mut output_buffers_for_plugin =
                    vec![vec![0.0; frames]; processor.audio_outputs().len()];
                let inputs = input_buffers.iter().map(Vec::as_slice).collect::<Vec<_>>();
                let mut outputs = output_buffers_for_plugin
                    .iter_mut()
                    .map(Vec::as_mut_slice)
                    .collect::<Vec<_>>();
                let midi_outputs =
                    processor.process_with_audio_buffers(frames, &inputs, &mut outputs);
                for (port, buffer) in processor
                    .audio_outputs()
                    .iter()
                    .zip(output_buffers_for_plugin)
                {
                    output_buffers.insert(Arc::as_ptr(port) as usize, buffer);
                }
                if !midi_outputs.is_empty() {
                    midi_node_events.insert((node.clone(), 0), midi_outputs);
                }
                *done = true;
                remaining = remaining.saturating_sub(1);
                progressed = true;
            }

            #[cfg(unix)]
            for (idx, done) in lv2_processed.iter_mut().enumerate() {
                if *done {
                    continue;
                }
                let processor = self.lv2_plugins[idx].processor.clone();
                let midi_ready = Self::plugin_midi_inputs_ready(processor.midi_input_ports());
                let node = PluginGraphNode::Lv2PluginInstance(self.lv2_plugins[idx].id);
                if !midi_ready
                    || !Self::clip_audio_inputs_ready(
                        processor.audio_inputs(),
                        &plugin_output_keys,
                        &output_buffers,
                    )
                {
                    continue;
                }
                let _midi_inputs = Self::prepare_plugin_midi_inputs(processor.midi_input_ports());
                let input_buffers = processor
                    .audio_inputs()
                    .iter()
                    .map(|input| {
                        Self::sum_clip_audio_port(
                            input,
                            frames,
                            &self.input_sources,
                            input_blocks,
                            &output_buffers,
                        )
                    })
                    .collect::<Vec<_>>();
                let mut output_buffers_for_plugin =
                    vec![vec![0.0; frames]; processor.audio_outputs().len()];
                let inputs = input_buffers.iter().map(Vec::as_slice).collect::<Vec<_>>();
                let mut outputs = output_buffers_for_plugin
                    .iter_mut()
                    .map(Vec::as_mut_slice)
                    .collect::<Vec<_>>();
                let midi_outputs = processor.process_with_audio_buffers(
                    frames,
                    crate::plugins::types::Lv2TransportInfo::default(),
                    &inputs,
                    &mut outputs,
                );
                for (port, buffer) in processor
                    .audio_outputs()
                    .iter()
                    .zip(output_buffers_for_plugin)
                {
                    output_buffers.insert(Arc::as_ptr(port) as usize, buffer);
                }
                if !midi_outputs.is_empty() {
                    midi_node_events.insert((node.clone(), 0), midi_outputs);
                }
                *done = true;
                remaining = remaining.saturating_sub(1);
                progressed = true;
            }

            if !progressed {
                break;
            }
        }

        output_buffers
    }

    pub(super) fn plugin_midi_inputs_ready(ports: &[Arc<MIDIIO>]) -> bool {
        ports.iter().all(|port| port.ready())
    }

    pub(super) fn prepare_plugin_midi_inputs(ports: &[Arc<MIDIIO>]) -> Vec<Vec<MidiEvent>> {
        ports
            .iter()
            .map(|port| {
                // Safety: plan single-writer invariant — this task is the sole
                // writer of its own ports this cycle; sources it reads were
                // produced by earlier plan nodes (LOCKLESS.md Phase 3).
                unsafe { port.process() };
                // Safety: as above — this task just produced the buffer.
                unsafe { port.buffer() }.to_vec()
            })
            .collect()
    }
}
