use super::*;

impl TrackData {
    pub(super) fn zero_plugin_output_buffers_into(
        frames: usize,
        output_keys: &HashSet<usize>,
        ready_outputs: &HashSet<usize>,
        output_buffers: &mut HashMap<usize, Vec<f32>>,
    ) {
        for &key in output_keys {
            let buffer = output_buffers.entry(key).or_default();
            if !ready_outputs.contains(&key) {
                buffer.clear();
            }
            buffer.resize(frames, 0.0);
        }
    }

    pub(super) fn graph_audio_inputs_ready(
        input_ports: &[Arc<AudioIO>],
        plugin_output_keys: &HashSet<usize>,
        ready_outputs: &HashSet<usize>,
    ) -> bool {
        let mut ready = true;
        for input in input_ports {
            input.visit_connections(|source| {
                let key = Arc::as_ptr(source) as usize;
                if plugin_output_keys.contains(&key) && !ready_outputs.contains(&key) {
                    ready = false;
                }
            });
            if !ready {
                return false;
            }
        }
        true
    }

    pub(super) fn source_slice_for_graph_key<'a>(
        audio_inputs: &[Arc<AudioIO>],
        key: usize,
        track_inputs: &'a [&mut [f32]],
        output_buffers: &'a HashMap<usize, Vec<f32>>,
    ) -> Option<&'a [f32]> {
        if let Some((idx, _)) = audio_inputs
            .iter()
            .enumerate()
            .find(|(_, input)| Arc::as_ptr(input) as usize == key)
        {
            return track_inputs.get(idx).map(|input| &input[..]);
        }
        output_buffers.get(&key).map(Vec::as_slice)
    }

    pub(super) fn plugin_node_input_latency(
        &self,
        node: &PluginGraphNode,
        source_latencies: &HashMap<usize, usize>,
    ) -> usize {
        let mut max_latency = 0;
        let mut visit_ports = |ports: &[Arc<AudioIO>]| {
            for input in ports {
                input.visit_connections(|source| {
                    let key = Arc::as_ptr(source) as usize;
                    max_latency = max_latency.max(source_latencies.get(&key).copied().unwrap_or(0));
                });
            }
        };
        match node {
            PluginGraphNode::ClapPluginInstance(instance_id) => {
                if let Some(instance) = self
                    .clap_plugins
                    .iter()
                    .find(|instance| instance.id == *instance_id)
                {
                    let ports = instance.processor.audio_inputs_snapshot();
                    visit_ports(&ports);
                }
            }
            PluginGraphNode::Vst3PluginInstance(instance_id) => {
                if let Some(instance) = self
                    .vst3_plugins
                    .iter()
                    .find(|instance| instance.id == *instance_id)
                {
                    visit_ports(instance.processor.audio_inputs());
                }
            }
            #[cfg(target_os = "macos")]
            PluginGraphNode::AuPluginInstance(instance_id) => {
                if let Some(instance) = self
                    .au_plugins
                    .iter()
                    .find(|instance| instance.id == *instance_id)
                {
                    visit_ports(instance.processor.audio_inputs());
                }
            }
            #[cfg(unix)]
            PluginGraphNode::Lv2PluginInstance(instance_id) => {
                if let Some(instance) = self
                    .lv2_plugins
                    .iter()
                    .find(|instance| instance.id == *instance_id)
                {
                    visit_ports(instance.processor.audio_inputs());
                }
            }
            _ => {}
        }
        max_latency
    }

    pub(crate) fn plugin_latency_samples(&self, kind: PluginKind, index: usize) -> usize {
        match kind {
            PluginKind::Clap => self
                .clap_plugins
                .get(index)
                .map(|instance| instance.processor.latency_samples())
                .unwrap_or(0),
            PluginKind::Vst3 => self
                .vst3_plugins
                .get(index)
                .map(|instance| instance.processor.latency_samples())
                .unwrap_or(0),
            #[cfg(target_os = "macos")]
            PluginKind::Au => self
                .au_plugins
                .get(index)
                .map(|instance| instance.processor.latency_samples())
                .unwrap_or(0),
            #[cfg(unix)]
            PluginKind::Lv2 => self
                .lv2_plugins
                .get(index)
                .map(|instance| instance.processor.latency_samples())
                .unwrap_or(0),
        }
    }

    pub(crate) fn take_plugin_latency_changed(&self) -> bool {
        let clap_changed = self
            .clap_plugins
            .iter()
            .any(|instance| instance.processor.take_latency_changed());
        let vst3_changed = self
            .vst3_plugins
            .iter()
            .any(|instance| instance.processor.take_latency_changed());
        #[cfg(target_os = "macos")]
        let au_changed = self
            .au_plugins
            .iter()
            .any(|instance| instance.processor.take_latency_changed());
        #[cfg(not(target_os = "macos"))]
        let au_changed = false;
        #[cfg(unix)]
        let lv2_changed = self
            .lv2_plugins
            .iter()
            .any(|instance| instance.processor.take_latency_changed());
        #[cfg(not(unix))]
        let lv2_changed = false;

        clap_changed || vst3_changed || lv2_changed || au_changed
    }

    pub(crate) fn output_latency_from_plan(&self, plan: &crate::render_plan::RenderPlan) -> usize {
        self.rt
            .internal_output_routes_cache
            .iter()
            .flatten()
            .filter_map(|source| plan.port_map.get(&(Arc::as_ptr(source) as usize)))
            .map(|&buffer| plan.buffer_latency(buffer))
            .max()
            .unwrap_or(0)
    }
}
