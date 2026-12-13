use super::*;

impl TrackData {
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

    /// Decoding strategy for an audio clip file.
    #[cfg(feature = "audio")]
    pub(crate) fn choose_clip_strategy(
        is_wav: bool,
        probed: Option<&crate::audio_codec::AudioFileInfo>,
        engine_rate: u32,
    ) -> ClipStrategy {
        match probed {
            Some(info) if is_wav && info.sample_rate == engine_rate => ClipStrategy::SeekableWav,
            _ => ClipStrategy::Streaming,
        }
    }

    pub(crate) fn invalidate_midi_clip_cache(&mut self, clip_name: &str) {
        self.rt.midi_clip_cache.remove(clip_name);
    }

    #[cfg(feature = "audio")]
    pub(crate) fn load_audio_clip_buffer(path: &Path) -> Option<AudioClipBuffer> {
        let open_started = std::time::Instant::now();
        let (samples, channels, _sample_rate) =
            crate::audio_codec::decode_audio_to_f32_interleaved_preferring_wav(path).ok()?;
        let open_elapsed = open_started.elapsed().as_secs_f64() * 1000.0;
        let read_started = std::time::Instant::now();
        let read_elapsed = read_started.elapsed().as_secs_f64() * 1000.0;
        if open_elapsed > 20.0 || read_elapsed > 20.0 {
            tracing::warn!(
                "Slow audio load '{}' open={:.1}ms read={:.1}ms samples={} channels={}",
                path.display(),
                open_elapsed,
                read_elapsed,
                samples.len(),
                channels
            );
        }
        if samples.is_empty() {
            return None;
        }
        Some(AudioClipBuffer::Buffered { channels, samples })
    }

    /// Load a clip's audio. Every audio clip streams: engine-rate PCM/WAV
    /// files take the seekable streaming path (O(1) frame seeks, no decode
    /// cost), everything else (mp3/flac/ogg at any rate, or WAV at a foreign
    /// rate) uses the incremental streaming decoder with resampling. If
    /// streaming setup fails, fall back to the whole-file `Buffered` decode
    /// so the clip still plays.
    pub(crate) fn clip_buffer(&mut self, clip_name: &str) -> Option<Arc<AudioClipBuffer>> {
        if let Some(cached) = self.rt.audio_clip_cache.get(clip_name) {
            return Some(cached.clone());
        }
        let path = self.resolve_clip_path(clip_name);
        let engine_rate = self.sample_rate.round().max(1.0) as u32;

        let load_started = std::time::Instant::now();
        #[cfg(feature = "audio")]
        let loaded = {
            let is_wav = path
                .extension()
                .and_then(|e| e.to_str())
                .is_some_and(|ext| ext.eq_ignore_ascii_case("wav"));
            let probed = crate::audio_codec::probe_audio_file(&path).ok();
            match Self::choose_clip_strategy(is_wav, probed.as_ref(), engine_rate) {
                ClipStrategy::SeekableWav => {
                    let period_frames = self.process_block_size().max(1);
                    let multiplier = streaming::ring_buffer_multiplier();
                    match seekable_streaming::SeekableStreamingClipBuffer::start(
                        &path,
                        engine_rate as usize,
                        period_frames,
                        multiplier,
                    ) {
                        Ok(stream) => Some(AudioClipBuffer::SeekableStreaming(Arc::new(stream))),
                        Err(e) => {
                            tracing::warn!(
                                "Seekable streaming setup failed for '{}' ({e}); trying compressed streaming",
                                path.display()
                            );
                            self.start_compressed_stream(&path, engine_rate as usize)
                        }
                    }
                }
                ClipStrategy::Streaming => {
                    self.start_compressed_stream(&path, engine_rate as usize)
                }
            }
        }?;
        #[cfg(not(feature = "audio"))]
        let loaded = {
            // Without codec support only engine-rate PCM/WAV files can play,
            // via the codec-free seekable streaming path.
            let period_frames = self.process_block_size().max(1);
            let multiplier = streaming::ring_buffer_multiplier();
            match seekable_streaming::SeekableStreamingClipBuffer::start(
                &path,
                engine_rate as usize,
                period_frames,
                multiplier,
            ) {
                Ok(stream) => Some(AudioClipBuffer::SeekableStreaming(Arc::new(stream))),
                Err(e) => {
                    tracing::warn!(
                        "Clip '{}' cannot play without codec support ({e}); enable the `audio` cargo feature",
                        path.display()
                    );
                    None
                }
            }
        }?;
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

    /// Whole-file decode fallback used when streaming setup fails.
    #[cfg(feature = "audio")]
    pub(crate) fn start_compressed_stream(
        &self,
        path: &Path,
        engine_rate: usize,
    ) -> Option<AudioClipBuffer> {
        let period_frames = self.process_block_size().max(1);
        let multiplier = streaming::ring_buffer_multiplier();
        match streaming::StreamingClipBuffer::start(path, engine_rate, period_frames, multiplier) {
            Ok(stream) => Some(AudioClipBuffer::Streaming(Arc::new(stream))),
            Err(e) => {
                tracing::warn!(
                    "Streaming setup failed for '{}' ({e}); falling back to buffered decode",
                    path.display()
                );
                Self::load_audio_clip_buffer(path)
            }
        }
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
