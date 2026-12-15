use super::*;

impl TrackData {
    #[cfg(all(test, feature = "audio"))]
    pub(super) fn read_clip_window_offline(
        &mut self,
        buffer: &AudioClipBuffer,
        source_from: usize,
        len: usize,
        channels: usize,
    ) {
        let mut window = std::mem::take(&mut self.rt.clip_window_scratch);
        let mut bytes = std::mem::take(&mut self.rt.clip_window_bytes);
        let mut interleaved = std::mem::take(&mut self.rt.clip_window_interleaved);
        let read = clip_sample_window(
            buffer,
            source_from,
            len,
            &mut window,
            &mut bytes,
            &mut interleaved,
        );
        self.rt.clip_window_bytes = bytes;
        self.rt.clip_window_interleaved = interleaved;
        let blocks = &mut self.rt.clip_render_stream_scratch;
        reset_channel_buffers(blocks, channels, len);
        if read.is_some() {
            for (dst, src) in blocks.iter_mut().zip(&window) {
                dst.copy_from_slice(&src[..len]);
            }
        }
        self.rt.clip_window_scratch = window;
    }

    pub(crate) fn invalidate_midi_clip_cache(&mut self, clip_name: &str) {
        self.rt.midi_clip_cache.remove(clip_name);
    }

    #[cfg(feature = "audio")]
    pub(crate) fn load_audio_clip_buffer(path: &Path, engine_rate: u32) -> Option<AudioClipBuffer> {
        let load_started = std::time::Instant::now();
        let info = crate::audio_codec::probe_audio_file(path).ok()?;
        let channels = info.channels.max(1);
        let mut reader = streaming::OfflineReader::new(
            path,
            engine_rate.max(1) as usize,
            info.sample_rate.max(1) as usize,
            channels,
        );
        let samples = reader.read_all().ok()?;
        let elapsed = load_started.elapsed().as_secs_f64() * 1000.0;
        if elapsed > 20.0 {
            tracing::warn!(
                "Slow audio load '{}' took {:.1}ms samples={} channels={}",
                path.display(),
                elapsed,
                samples.len(),
                channels
            );
        }
        if samples.is_empty() {
            return None;
        }
        Some(AudioClipBuffer::Buffered { channels, samples })
    }

    #[cfg(not(feature = "audio"))]
    pub(crate) fn load_audio_clip_buffer(path: &Path, engine_rate: u32) -> Option<AudioClipBuffer> {
        let (samples, channels) = seekable_streaming::decode_wav_pcm(path, engine_rate)
            .map_err(|error| {
                tracing::warn!(
                    "Clip '{}' cannot play without codec support ({error}); enable the `audio` cargo feature",
                    path.display()
                );
            })
            .ok()?;
        Some(AudioClipBuffer::Buffered { channels, samples })
    }

    /// Decode and resample a clip during preload. The cached buffer is immutable,
    /// so timeline seeks and simultaneous references need no shared cursor.
    pub(crate) fn clip_buffer(&mut self, clip_name: &str) -> Option<Arc<AudioClipBuffer>> {
        if let Some(cached) = self.rt.audio_clip_cache.get(clip_name) {
            return Some(cached);
        }
        let path = self.resolve_clip_path(clip_name);
        let engine_rate = self.sample_rate.round().max(1.0) as u32;

        let load_started = std::time::Instant::now();
        let loaded = Self::load_audio_clip_buffer(&path, engine_rate)?;
        let elapsed = load_started.elapsed().as_secs_f64() * 1000.0;
        if elapsed > 20.0 {
            tracing::warn!(
                "Slow clip_buffer load for '{}' ({}) took {:.1}ms",
                clip_name,
                path.display(),
                elapsed
            );
        }
        let loaded = Arc::new(loaded);
        self.rt
            .audio_clip_cache
            .insert(clip_name.to_string(), loaded.clone());
        Some(loaded)
    }

    pub(crate) fn clip_playback_name(clip: &crate::audio::clip::AudioClip) -> &str {
        if let Some(preview_name) = clip.pitch_correction_preview_name.as_deref() {
            preview_name
        } else if !clip.pitch_correction_points.is_empty() {
            clip.pitch_correction_source_name
                .as_deref()
                .unwrap_or(&clip.name)
        } else {
            clip.name.as_str()
        }
    }

    pub(super) fn clip_pitch_shifter(
        &mut self,
        clip: &crate::audio::clip::AudioClip,
        buffer_channels: usize,
        input_count: usize,
        formant: bool,
    ) -> &mut LivePitchShifter {
        let valid = self
            .rt
            .clip_pitch_shifters
            .get(clip.name.as_str())
            .is_some_and(|cached| {
                cached.start == clip.start
                    && cached.end == clip.end
                    && cached.offset == clip.offset
                    && cached.input_channel == clip.input_channel
                    && cached.reversed == clip.reversed
            });
        if !valid {
            self.rt.clip_pitch_shifters.insert(
                clip.name.clone(),
                ClipPitchShifter {
                    start: clip.start,
                    end: clip.end,
                    offset: clip.offset,
                    input_channel: clip.input_channel,
                    reversed: clip.reversed,
                    shifter: LivePitchShifter::new(
                        self.sample_rate.round().max(1.0) as usize,
                        effective_channels_for(buffer_channels, input_count),
                        formant,
                    )
                    .expect("pitch shifter"),
                },
            );
        }
        &mut self
            .rt
            .clip_pitch_shifters
            .get_mut(&clip.name)
            .expect("pitch shifter")
            .shifter
    }

    #[cfg(feature = "plugins")]
    pub(crate) fn clip_plugin_runtime_key(
        clip: &crate::audio::clip::AudioClip,
        input_count: usize,
        output_count: usize,
    ) -> String {
        let graph = clip
            .plugin_graph_json
            .as_ref()
            .and_then(|value| serde_json::to_string(value).ok())
            .unwrap_or_default();
        format!(
            "{}:{}:{}:{}:{}:{}:{}:{}:{}",
            clip.name,
            clip.start,
            clip.end,
            clip.offset,
            clip.input_channel,
            clip.reversed,
            input_count,
            output_count,
            graph
        )
    }

    #[cfg(feature = "plugins")]
    pub(super) fn cached_clip_plugin_runtime_key(
        &mut self,
        clip: &crate::audio::clip::AudioClip,
        input_count: usize,
        output_count: usize,
    ) -> Arc<str> {
        let valid = self
            .rt
            .clip_plugin_runtime_keys
            .get(clip.name.as_str())
            .is_some_and(|cached| {
                cached.start == clip.start
                    && cached.end == clip.end
                    && cached.offset == clip.offset
                    && cached.input_channel == clip.input_channel
                    && cached.reversed == clip.reversed
                    && cached.input_count == input_count
                    && cached.output_count == output_count
                    && cached.graph == clip.plugin_graph_json
            });
        if !valid {
            let key = Arc::<str>::from(Self::clip_plugin_runtime_key(
                clip,
                input_count,
                output_count,
            ));
            self.rt.clip_plugin_runtime_keys.insert(
                clip.name.clone(),
                CachedClipPluginKey {
                    start: clip.start,
                    end: clip.end,
                    offset: clip.offset,
                    input_channel: clip.input_channel,
                    reversed: clip.reversed,
                    input_count,
                    output_count,
                    graph: clip.plugin_graph_json.clone(),
                    key,
                },
            );
        }
        self.rt.clip_plugin_runtime_keys[&clip.name].key.clone()
    }

    #[cfg(feature = "plugins")]
    pub(crate) fn clip_plugin_runtime_node_from_json(
        value: &Value,
        runtime_nodes: &[PluginGraphNode],
    ) -> Option<PluginGraphNode> {
        let kind = value.get("type")?.as_str()?;
        match kind {
            "track_input" => Some(PluginGraphNode::TrackInput),
            "track_output" => Some(PluginGraphNode::TrackOutput),
            #[cfg(unix)]
            "plugin" => runtime_nodes
                .get(value.get("plugin_index")?.as_u64()? as usize)
                .and_then(|node| {
                    matches!(node, PluginGraphNode::Lv2PluginInstance(_)).then(|| node.clone())
                }),
            #[cfg(not(unix))]
            "plugin" => None,
            "vst3_plugin" => runtime_nodes
                .get(value.get("plugin_index")?.as_u64()? as usize)
                .and_then(|node| {
                    matches!(node, PluginGraphNode::Vst3PluginInstance(_)).then(|| node.clone())
                }),
            #[cfg(target_os = "macos")]
            "au_plugin" => runtime_nodes
                .get(value.get("plugin_index")?.as_u64()? as usize)
                .and_then(|node| {
                    matches!(node, PluginGraphNode::AuPluginInstance(_)).then(|| node.clone())
                }),
            "clap_plugin" => runtime_nodes
                .get(value.get("plugin_index")?.as_u64()? as usize)
                .and_then(|node| {
                    matches!(node, PluginGraphNode::ClapPluginInstance(_)).then(|| node.clone())
                }),
            _ => None,
        }
    }

    #[cfg(feature = "plugins")]
    pub(crate) fn clip_graph_uses_plugin_runtime(graph: &Value) -> bool {
        graph
            .get("plugins")
            .and_then(Value::as_array)
            .is_some_and(|plugins| !plugins.is_empty())
    }

    #[cfg(feature = "plugins")]
    pub(crate) fn clip_graph_track_io_node(value: &Value) -> Option<bool> {
        let kind = if let Some(kind) = value.get("type").and_then(Value::as_str) {
            kind
        } else {
            value.as_str()?
        };
        match kind {
            "track_input" | "TrackInput" => Some(true),
            "track_output" | "TrackOutput" => Some(false),
            _ => None,
        }
    }

    #[cfg(feature = "plugins")]
    pub(crate) fn process_direct_clip_graph(
        graph: &Value,
        input_blocks: &[Vec<f32>],
        request_len: usize,
    ) -> Vec<Vec<f32>> {
        let output_count = input_blocks.len().max(1);
        let mut outputs = vec![vec![0.0; request_len]; output_count];
        let Some(connections) = graph.get("connections").and_then(Value::as_array) else {
            return outputs;
        };
        for connection in connections {
            let Some(from_is_input) =
                Self::clip_graph_track_io_node(connection.get("from_node").unwrap_or(&Value::Null))
            else {
                continue;
            };
            let Some(to_is_input) =
                Self::clip_graph_track_io_node(connection.get("to_node").unwrap_or(&Value::Null))
            else {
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
            if !from_is_input || to_is_input {
                continue;
            }
            match connection.get("kind").and_then(Value::as_str) {
                Some(kind) if kind.eq_ignore_ascii_case("audio") => {}
                _ => continue,
            }
            let Some(source) = input_blocks.get(from_port) else {
                continue;
            };
            let Some(target) = outputs.get_mut(to_port) else {
                continue;
            };
            let len = request_len.min(source.len()).min(target.len());
            crate::simd::add_inplace(&mut target[..len], &source[..len]);
        }
        outputs
    }
}
