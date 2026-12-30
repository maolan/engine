use super::*;

impl TrackData {
    #[cfg(feature = "plugins")]
    pub(crate) fn build_clip_plugin_runtime(
        &self,
        clip: &crate::audio::clip::AudioClip,
        channels: usize,
        buffer_size: usize,
    ) -> Result<ClipPluginRuntime, String> {
        let input_sources = (0..channels.max(1))
            .map(|_| Arc::new(AudioIO::new(buffer_size.max(1))))
            .collect::<Vec<_>>();
        let outputs = (0..channels.max(1))
            .map(|_| Arc::new(AudioIO::new(buffer_size.max(1))))
            .collect::<Vec<_>>();
        let mut runtime = ClipPluginRuntime {
            input_sources,
            outputs,
            clap_plugins: Vec::new(),
            vst3_plugins: Vec::new(),
            #[cfg(target_os = "macos")]
            au_plugins: Vec::new(),
            #[cfg(unix)]
            lv2_plugins: Vec::new(),
            plugin_midi_connections: Vec::new(),
        };

        let Some(graph) = clip.plugin_graph_json.as_ref() else {
            return Ok(runtime);
        };

        let mut runtime_nodes = Vec::new();
        let mut next_plugin_instance_id = 0usize;

        if let Some(plugins) = graph.get("plugins").and_then(Value::as_array) {
            for plugin in plugins {
                let Some(uri) = plugin.get("uri").and_then(Value::as_str) else {
                    continue;
                };
                let format = plugin
                    .get("format")
                    .and_then(Value::as_str)
                    .unwrap_or_default();
                let id = next_plugin_instance_id;
                next_plugin_instance_id += 1;
                match format {
                    "CLAP" | "clap" => {
                        let host_binary = match crate::plugins::ipc::find_plugin_host_binary() {
                            Some(b) => b,
                            None => continue,
                        };
                        let plugin_spec = match crate::plugins::resolve_plugin_identifier(
                            PluginKind::Clap,
                            uri,
                        ) {
                            Ok(p) => p,
                            Err(_) => continue,
                        };
                        let processor = match crate::clap_proc::ClapProcessor::new(
                            self.sample_rate,
                            buffer_size,
                            &plugin_spec,
                            channels.max(1),
                            channels.max(1),
                            host_binary,
                            &self.name,
                        ) {
                            Ok(p) => p,
                            Err(_) => continue,
                        };
                        runtime
                            .clap_plugins
                            .push(ClapInstance::new(id, Arc::new(processor)));
                        runtime_nodes.push(PluginGraphNode::ClapPluginInstance(id));
                    }
                    "VST3" | "vst3" => {
                        let host_binary = match crate::plugins::ipc::find_plugin_host_binary() {
                            Some(b) => b,
                            None => continue,
                        };
                        let plugin_path = match crate::plugins::resolve_plugin_identifier(
                            PluginKind::Vst3,
                            uri,
                        ) {
                            Ok(p) => p,
                            Err(_) => continue,
                        };
                        let processor = match crate::vst3_proc::Vst3Processor::new(
                            self.sample_rate,
                            buffer_size,
                            &plugin_path,
                            uri,
                            channels.max(1),
                            channels.max(1),
                            host_binary,
                        ) {
                            Ok(p) => p,
                            Err(_) => continue,
                        };
                        runtime
                            .vst3_plugins
                            .push(Vst3Instance::new(id, Arc::new(processor)));
                        runtime_nodes.push(PluginGraphNode::Vst3PluginInstance(id));
                    }
                    #[cfg(target_os = "macos")]
                    "AU" | "au" => {
                        let host_binary = match crate::plugins::ipc::find_plugin_host_binary() {
                            Some(b) => b,
                            None => continue,
                        };
                        let plugin_spec =
                            match crate::plugins::resolve_plugin_identifier(PluginKind::Au, uri) {
                                Ok(p) => p,
                                Err(_) => continue,
                            };
                        let processor = match crate::au_proc::AuProcessor::new(
                            self.sample_rate,
                            buffer_size,
                            &plugin_spec,
                            uri,
                            channels.max(1),
                            channels.max(1),
                            host_binary,
                        ) {
                            Ok(p) => p,
                            Err(_) => continue,
                        };
                        runtime
                            .au_plugins
                            .push(AuInstance::new(id, Arc::new(processor)));
                        runtime_nodes.push(PluginGraphNode::AuPluginInstance(id));
                    }
                    #[cfg(unix)]
                    "LV2" | "lv2" => {
                        let host_binary = match crate::plugins::ipc::find_plugin_host_binary() {
                            Some(b) => b,
                            None => continue,
                        };
                        let processor = match crate::lv2_proc::Lv2Processor::new(
                            self.sample_rate,
                            buffer_size,
                            uri,
                            channels.max(1),
                            channels.max(1),
                            host_binary,
                        ) {
                            Ok(p) => p,
                            Err(_) => continue,
                        };
                        runtime
                            .lv2_plugins
                            .push(Lv2Instance::new(id, Arc::new(processor)));
                        #[cfg(unix)]
                        runtime_nodes.push(PluginGraphNode::Lv2PluginInstance(id));
                    }
                    _ => {}
                }
            }
        }

        if let Some(connections) = graph.get("connections").and_then(Value::as_array) {
            for connection in connections {
                let Some(from_node) = Self::clip_plugin_runtime_node_from_json(
                    connection.get("from_node").unwrap_or(&Value::Null),
                    &runtime_nodes,
                ) else {
                    continue;
                };
                let Some(to_node) = Self::clip_plugin_runtime_node_from_json(
                    connection.get("to_node").unwrap_or(&Value::Null),
                    &runtime_nodes,
                ) else {
                    continue;
                };
                let from_port = connection
                    .get("from_port")
                    .and_then(Value::as_u64)
                    .unwrap_or(0) as usize;
                let to_port = connection
                    .get("to_port")
                    .and_then(Value::as_u64)
                    .unwrap_or(0) as usize;
                match connection.get("kind").and_then(Value::as_str) {
                    Some("audio") => {
                        runtime.connect_audio(from_node, from_port, to_node, to_port)?;
                    }
                    Some("midi") => {
                        runtime.connect_midi(from_node, from_port, to_node, to_port);
                    }
                    _ => {}
                }
            }
        }

        Ok(runtime)
    }

    #[cfg(feature = "plugins")]
    pub(crate) fn process_clip_plugin_runtime_segment(
        &mut self,
        clip: &crate::audio::clip::AudioClip,
        input_blocks: &[Vec<f32>],
        _absolute_start_sample: usize,
        request_len: usize,
    ) -> Result<Vec<Vec<f32>>, String> {
        if let Some(graph) = clip.plugin_graph_json.as_ref()
            && !Self::clip_graph_uses_plugin_runtime(graph)
        {
            return Ok(Self::process_direct_clip_graph(
                graph,
                input_blocks,
                request_len,
            ));
        }
        let input_count = input_blocks.len().max(1);
        let runtime_key = self.cached_clip_plugin_runtime_key(clip, input_count, input_count);
        if !self
            .rt
            .clip_plugin_tracks
            .contains_key(runtime_key.as_ref())
        {
            let runtime =
                self.build_clip_plugin_runtime(clip, input_count, self.process_block_size())?;
            self.rt
                .clip_plugin_tracks
                .insert(runtime_key.to_string(), runtime);
        }
        let runtime = self
            .rt
            .clip_plugin_tracks
            .get_mut(runtime_key.as_ref())
            .ok_or_else(|| "Missing clip plugin runtime".to_string())?;

        Ok(runtime.process(input_blocks, request_len, ClipRuntimeProcessContext {}))
    }
}
