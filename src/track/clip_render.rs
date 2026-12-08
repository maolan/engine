#[cfg(feature = "plugins")]
use crate::message::{PluginGraphNode, PluginKind};
use crate::pitch_shift::LivePitchShifter;

use super::*;
#[cfg(feature = "plugins")]
use crate::audio::io::AudioIO;
use crate::midi::io::MidiEvent;
#[cfg(feature = "midi")]
use midly::{MetaMessage, Smf, Timing, TrackEventKind, live::LiveEvent};
#[cfg(feature = "plugins")]
use serde_json::Value;
#[cfg(feature = "plugins")]
use std::collections::HashSet;
use std::{path::Path, sync::Arc};

fn reset_channel_buffers(buffers: &mut Vec<Vec<f32>>, channels: usize, frames: usize) {
    buffers.resize_with(channels, Vec::new);
    for buffer in buffers {
        buffer.clear();
        buffer.resize(frames, 0.0);
    }
}

/// Decoding strategy chosen for an audio clip file (see
/// [`TrackData::choose_clip_strategy`]).
#[cfg(feature = "audio")]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ClipStrategy {
    /// Engine-rate PCM/WAV: O(1)-seekable streaming producer.
    SeekableWav,
    /// Anything else: incremental decode + resample streaming producer.
    Streaming,
}

/// Channel count of any `AudioClipBuffer` variant.
fn buffer_channel_count(buffer: &AudioClipBuffer) -> usize {
    match buffer {
        #[cfg(any(feature = "audio", test))]
        AudioClipBuffer::Buffered { channels, .. } => (*channels).max(1),
        #[cfg(feature = "audio")]
        AudioClipBuffer::Streaming(stream) => stream.channels().max(1),
        AudioClipBuffer::SeekableStreaming(stream) => stream.channels().max(1),
    }
}

/// Effective channel count for clip processing: mono stays mono, otherwise
/// the track input count wins over the buffer channel count.
fn effective_channels_for(buffer_channels: usize, input_count: usize) -> usize {
    if buffer_channels == 1 {
        1
    } else {
        input_count.min(buffer_channels).max(1)
    }
}

/// Read exactly `len` engine-rate frames per channel starting at frame `start`
/// from any clip buffer, silence-padded past EOF. Streaming variants use an
/// independent reader that never disturbs the real-time rings; `Buffered`
/// slices the in-memory samples.
fn clip_sample_window(
    buffer: &AudioClipBuffer,
    start: usize,
    len: usize,
    window: &mut Vec<Vec<f32>>,
    bytes: &mut Vec<u8>,
    interleaved: &mut Vec<f32>,
) -> Option<usize> {
    match buffer {
        #[cfg(any(feature = "audio", test))]
        AudioClipBuffer::Buffered { channels, samples } => {
            let channels = (*channels).max(1);
            let total_frames = samples.len() / channels;
            reset_channel_buffers(window, channels, len);
            for (channel, plane) in window.iter_mut().enumerate() {
                for (i, sample) in plane.iter_mut().enumerate() {
                    let frame = start.saturating_add(i);
                    if frame < total_frames {
                        *sample = samples[frame * channels + channel];
                    }
                }
            }
            Some(channels)
        }
        #[cfg(feature = "audio")]
        AudioClipBuffer::Streaming(stream) => stream
            .read_window_into(start, len, window)
            .ok()
            .map(|()| stream.channels()),
        AudioClipBuffer::SeekableStreaming(stream) => stream
            .read_window_into(start, len, window, bytes, interleaved)
            .ok()
            .map(|()| stream.channels()),
    }
}

impl TrackData {
    /// Fill `clip_render_stream_scratch` with exactly `len` frames from
    /// `source_from` by a blocking read (`clip_sample_window`), instead of
    /// popping real-time rings, which silence-fill whenever a producer thread
    /// falls behind.
    fn read_clip_window_offline(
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

    fn clip_pitch_shifter(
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
    fn cached_clip_plugin_runtime_key(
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

    pub(crate) fn apply_audio_clip_fades(
        clip: &crate::audio::clip::AudioClip,
        absolute_clip_start: usize,
        clip_len: usize,
        absolute_from: usize,
        samples: &mut [Vec<f32>],
    ) {
        if !clip.fade_enabled {
            return;
        }
        for channel in samples.iter_mut() {
            let channel_len = channel.len();
            let fade_in_start = absolute_clip_start.saturating_sub(absolute_from);
            let fade_in_end = (absolute_clip_start + clip.fade_in_samples)
                .saturating_sub(absolute_from)
                .min(channel_len);
            if fade_in_start < fade_in_end {
                let dt = 1.0 / clip.fade_in_samples.max(1) as f32;
                let start_t =
                    (absolute_from + fade_in_start).saturating_sub(absolute_clip_start) as f32 * dt;
                crate::simd::apply_fade_in_inplace(
                    &mut channel[fade_in_start..fade_in_end],
                    start_t,
                    dt,
                );
            }
            let fade_out_start = (absolute_clip_start
                + clip_len.saturating_sub(clip.fade_out_samples))
            .saturating_sub(absolute_from);
            let fade_out_end = (absolute_clip_start + clip_len)
                .saturating_sub(absolute_from)
                .min(channel_len);
            if fade_out_start < fade_out_end {
                let dt = 1.0 / clip.fade_out_samples.max(1) as f32;
                let start_t = (absolute_from + fade_out_start).saturating_sub(
                    absolute_clip_start + clip_len.saturating_sub(clip.fade_out_samples),
                ) as f32
                    * dt;
                crate::simd::apply_fade_out_inplace(
                    &mut channel[fade_out_start..fade_out_end],
                    start_t,
                    dt,
                );
            }
        }
    }

    fn render_grooved_audio_clip(
        &mut self,
        clip: &crate::audio::clip::AudioClip,
        buffer: &Arc<AudioClipBuffer>,
        clip_start: usize,
        absolute_from: usize,
        request_len: usize,
        out: &mut Vec<Vec<f32>>,
    ) -> Option<()> {
        let settings = clip.groove.clone()?;
        let input_count = self.audio.ins.len().max(1);
        let channels = effective_channels_for(buffer_channel_count(buffer), input_count).min(2);
        let key = format!("{}:{}:{clip_start}", clip.id, clip.name);
        let bpm = self.rt.tempo_bpm;
        let valid = self
            .rt
            .clip_groove_shifters
            .get(&key)
            .is_some_and(|cached| {
                cached.start == clip_start
                    && cached.end == clip.end
                    && cached.offset == clip.offset
                    && cached.settings == settings
                    && cached.bpm == bpm
            });
        let seed = if clip.id.is_empty() {
            clip.name.clone()
        } else {
            clip.id.clone()
        };
        let mut cached = if valid {
            self.rt.clip_groove_shifters.remove(&key)?
        } else {
            CachedClipGrooveShifter {
                start: clip_start,
                end: clip.end,
                offset: clip.offset,
                settings: settings.clone(),
                bpm,
                shifter: crate::groove::LiveGrooveShifter::new(
                    crate::groove::LiveGrooveShifterConfig {
                        sample_rate: self.sample_rate.round().max(1.0) as usize,
                        channels,
                        settings: settings.clone(),
                        bpm,
                        seed: seed.clone(),
                        clip_start,
                        source_offset: clip.offset,
                    },
                    absolute_from,
                )
                .ok()?,
            }
        };
        let mut window = std::mem::take(&mut self.rt.clip_window_scratch);
        let mut bytes = std::mem::take(&mut self.rt.clip_window_bytes);
        let mut window_interleaved = std::mem::take(&mut self.rt.clip_window_interleaved);
        let rendered =
            cached
                .shifter
                .render(absolute_from, request_len, |start, channel, samples| {
                    let source_channels = clip_sample_window(
                        buffer,
                        start,
                        samples.len(),
                        &mut window,
                        &mut bytes,
                        &mut window_interleaved,
                    )
                    .unwrap_or(1);
                    let source_channel = if source_channels == 1 { 0 } else { channel };
                    samples.fill(0.0);
                    if let Some(plane) = window.get(source_channel) {
                        samples.copy_from_slice(plane);
                    }
                });
        self.rt.clip_window_scratch = window;
        self.rt.clip_window_bytes = bytes;
        self.rt.clip_window_interleaved = window_interleaved;
        match rendered {
            Ok(rendered) => {
                reset_channel_buffers(out, input_count, request_len);
                for (channel, block) in out.iter_mut().enumerate().take(channels) {
                    let source_channel = if channels == 1 { 0 } else { channel };
                    block.copy_from_slice(&rendered[source_channel][..request_len]);
                }
                self.rt.clip_groove_shifters.insert(key, cached);
                Some(())
            }
            Err(error) => {
                tracing::warn!("Groove rendering failed for '{}': {error}", clip.name);
                None
            }
        }
    }

    pub(crate) fn render_audio_clip_segment(
        &mut self,
        clip: &crate::audio::clip::AudioClip,
        parent_start: usize,
        absolute_from: usize,
        request_len: usize,
        #[cfg(feature = "plugins")] active_clip_plugin_keys: &mut HashSet<Arc<str>>,
        out: &mut Vec<Vec<f32>>,
    ) -> Option<()> {
        let clip_start = parent_start.saturating_add(clip.start);
        let clip_len = clip.end.saturating_sub(clip.start);
        self.render_audio_clip_segment_range(
            clip,
            (clip_start, clip_len),
            absolute_from,
            request_len,
            #[cfg(feature = "plugins")]
            active_clip_plugin_keys,
            out,
        )
    }

    pub(crate) fn render_audio_clip_segment_range(
        &mut self,
        clip: &crate::audio::clip::AudioClip,
        clip_range: (usize, usize),
        absolute_from: usize,
        request_len: usize,
        #[cfg(feature = "plugins")] active_clip_plugin_keys: &mut HashSet<Arc<str>>,
        out: &mut Vec<Vec<f32>>,
    ) -> Option<()> {
        let (clip_start, clip_len) = clip_range;
        if clip_len == 0 || request_len == 0 {
            return None;
        }
        let clip_end = clip_start.saturating_add(clip_len);
        let absolute_to = absolute_from.saturating_add(request_len);
        if absolute_to <= clip_start || absolute_from >= clip_end {
            return None;
        }

        if !clip.grouped_clips.is_empty() {
            let channel_count = self.audio.ins.len().max(1);
            // Take the group scratch for the duration of this render; nested
            // groups then fall back to a fresh allocation (see `TrackRt`).
            let mut input_blocks = std::mem::take(&mut self.rt.clip_render_group_scratch);
            reset_channel_buffers(&mut input_blocks, channel_count, request_len);
            for child in &clip.grouped_clips {
                let child_start = clip_start.saturating_add(child.start);
                let child_end = child_start.saturating_add(child.end.saturating_sub(child.start));
                if absolute_to <= child_start || absolute_from >= child_end {
                    continue;
                }
                let child_from = absolute_from.max(child_start);
                let child_to = absolute_to.min(child_end);
                let child_len = child_to.saturating_sub(child_from);
                if child_len == 0 {
                    continue;
                }
                if self
                    .render_audio_clip_segment(
                        child,
                        clip_start,
                        child_from,
                        child_len,
                        #[cfg(feature = "plugins")]
                        active_clip_plugin_keys,
                        out,
                    )
                    .is_some()
                {
                    let child_blocks: &[Vec<f32>] = out;
                    let out_offset = child_from.saturating_sub(absolute_from);
                    for (channel_idx, channel) in input_blocks.iter_mut().enumerate() {
                        let source = child_blocks
                            .get(channel_idx)
                            .or_else(|| child_blocks.first());
                        if let Some(source) = source {
                            let dest_len = channel.len().saturating_sub(out_offset);
                            let src_len = source.len();
                            let len = dest_len.min(src_len);
                            crate::simd::add_inplace(
                                &mut channel[out_offset..out_offset + len],
                                &source[..len],
                            );
                        }
                    }
                }
            }
            Self::apply_audio_clip_fades(
                clip,
                clip_start,
                clip_len,
                absolute_from,
                &mut input_blocks,
            );
            #[cfg(feature = "plugins")]
            if clip.plugin_graph_json.is_some() {
                active_clip_plugin_keys.insert(self.cached_clip_plugin_runtime_key(
                    clip,
                    channel_count,
                    channel_count,
                ));
                match self.process_clip_plugin_runtime_segment(
                    clip,
                    &input_blocks,
                    absolute_from,
                    request_len,
                ) {
                    Ok(processed) => {
                        // Keep the grown accumulation buffer for reuse.
                        self.rt.clip_render_group_scratch = input_blocks;
                        *out = processed;
                    }
                    // Keep the raw blocks already accumulated.
                    Err(_) => *out = input_blocks,
                }
                return Some(());
            }
            *out = input_blocks;
            return Some(());
        }

        let playback_name = Self::clip_playback_name(clip);
        let buffer = match self.rt.audio_clip_cache.get(playback_name).cloned() {
            Some(buffer) => buffer,
            None => {
                tracing::warn!(
                    "Audio clip cache miss for '{}' on track '{}'; loading from disk",
                    playback_name,
                    self.name
                );
                self.clip_buffer(playback_name)?
            }
        };
        #[cfg(feature = "plugins")]
        let has_clip_plugins = clip.plugin_graph_json.is_some();
        #[cfg(feature = "plugins")]
        if has_clip_plugins {
            active_clip_plugin_keys.insert(self.cached_clip_plugin_runtime_key(
                clip,
                self.audio.ins.len(),
                self.audio.ins.len(),
            ));
        }

        if !clip.pitch_correction_points.is_empty() {
            // Pitch correction needs random access into the decoded samples;
            // read just the needed window from the clip's buffer instead of
            // decoding the whole file into memory.
            let input_count = self.audio.ins.len().max(1);
            let source_offset = clip.pitch_correction_source_offset.unwrap_or(clip.offset);
            let source_from =
                source_offset.saturating_add(absolute_from.saturating_sub(clip_start));
            let inertia_samples = ((self.sample_rate as u64
                * clip.pitch_correction_inertia_ms.unwrap_or(100) as u64)
                / 1000) as usize;
            let formant = clip.pitch_correction_formant_compensation.unwrap_or(true);
            let buffer_channels = buffer_channel_count(&buffer);
            let block_size = {
                let shifter = self.clip_pitch_shifter(clip, buffer_channels, input_count, formant);
                shifter.set_formant_preserved(formant);
                shifter.block_size()
            };
            // The shifter reads blocks of `block_size` frames starting
            // anywhere in `[source_from, source_from + request_len)`, so a
            // window of `request_len + block_size` frames covers every block.
            let window_len = request_len.saturating_add(block_size);
            let mut window = std::mem::take(&mut self.rt.clip_window_scratch);
            let mut bytes = std::mem::take(&mut self.rt.clip_window_bytes);
            let mut interleaved = std::mem::take(&mut self.rt.clip_window_interleaved);
            let window_channels = clip_sample_window(
                &buffer,
                source_from,
                window_len,
                &mut window,
                &mut bytes,
                &mut interleaved,
            );
            self.rt.clip_window_bytes = bytes;
            self.rt.clip_window_interleaved = interleaved;
            let buffer_channels = window_channels?;
            let effective_channels = effective_channels_for(buffer_channels, input_count);
            let corrected = self
                .clip_pitch_shifter(clip, buffer_channels, input_count, formant)
                .render(source_from, request_len, |block_start, input| {
                    let local_start = block_start.saturating_sub(source_offset);
                    let local_mid = local_start.saturating_add(block_size / 2);
                    let local_end = local_start.saturating_add(block_size.saturating_sub(1));
                    let semitones =
                        (Self::pitch_shift_for_sample(clip, local_start, inertia_samples)
                            + Self::pitch_shift_for_sample(clip, local_mid, inertia_samples)
                            + Self::pitch_shift_for_sample(clip, local_end, inertia_samples))
                            / 3.0;
                    let scale = 2.0_f64.powf((semitones as f64) / 12.0);
                    for (ch, channel_input) in input.iter_mut().enumerate().take(effective_channels)
                    {
                        let source_channel = if buffer_channels == 1 { 0 } else { ch };
                        let plane = window.get(source_channel);
                        for (i, sample) in channel_input.iter_mut().enumerate().take(block_size) {
                            let rel = block_start.saturating_sub(source_from).saturating_add(i);
                            *sample = plane.and_then(|p| p.get(rel)).copied().unwrap_or(0.0);
                        }
                    }
                    scale
                });
            let effective_channels =
                effective_channels_for(buffer_channel_count(&buffer), input_count);
            reset_channel_buffers(out, input_count, request_len);
            let input_blocks: &mut Vec<Vec<f32>> = out;
            for (in_channel, block) in input_blocks.iter_mut().enumerate().take(input_count) {
                let source_channel = if effective_channels == 1 {
                    0
                } else if in_channel < effective_channels {
                    in_channel
                } else {
                    continue;
                };
                block[..request_len].copy_from_slice(&corrected[source_channel][..request_len]);
            }
            self.rt.clip_window_scratch = window;
            Self::apply_audio_clip_fades(clip, clip_start, clip_len, absolute_from, input_blocks);
            #[cfg(feature = "plugins")]
            if has_clip_plugins
                && let Ok(processed) = self.process_clip_plugin_runtime_segment(
                    clip,
                    input_blocks,
                    absolute_from,
                    request_len,
                )
            {
                *input_blocks = processed;
            }
            return Some(());
        }

        if clip.groove.is_some()
            && !clip.reversed
            && self
                .render_grooved_audio_clip(
                    clip,
                    &buffer,
                    clip_start,
                    absolute_from,
                    request_len,
                    out,
                )
                .is_some()
        {
            if clip.gain_db != 0.0 {
                let gain = 10.0f32.powf(clip.gain_db / 20.0);
                for channel in &mut *out {
                    crate::simd::mul_inplace(channel, gain);
                }
            }
            Self::apply_audio_clip_fades(clip, clip_start, clip_len, absolute_from, out);
            #[cfg(feature = "plugins")]
            if has_clip_plugins
                && let Ok(processed) =
                    self.process_clip_plugin_runtime_segment(clip, out, absolute_from, request_len)
            {
                *out = processed;
            }
            return Some(());
        }

        // Reversed playback reads the source backwards, which the streaming
        // rings cannot do; read the needed window and walk it in reverse.
        #[cfg(feature = "audio")]
        if clip.reversed && !matches!(buffer.as_ref(), AudioClipBuffer::Buffered { .. }) {
            let clip_channels = buffer_channel_count(&buffer);
            let total_frames = match buffer.as_ref() {
                #[cfg(feature = "audio")]
                AudioClipBuffer::Streaming(stream) => stream
                    .total_frames()
                    .map(|t| t as usize)
                    .unwrap_or(usize::MAX),
                AudioClipBuffer::SeekableStreaming(stream) => stream
                    .total_frames()
                    .map(|t| t as usize)
                    .unwrap_or(usize::MAX),
                #[cfg(any(feature = "audio", test))]
                AudioClipBuffer::Buffered { .. } => unreachable!(),
            };
            let source_end = clip.offset.saturating_add(clip_len).min(total_frames);
            let local_start = absolute_from.saturating_sub(clip_start);
            reset_channel_buffers(out, self.audio.ins.len().max(1), request_len);
            let input_blocks: &mut Vec<Vec<f32>> = out;
            if source_end > clip.offset && local_start < clip_len {
                // Window covers [clip.offset, source_end); frame k of the
                // window is file frame clip.offset + k, read backwards.
                let mut window = std::mem::take(&mut self.rt.clip_window_scratch);
                let mut bytes = std::mem::take(&mut self.rt.clip_window_bytes);
                let mut interleaved = std::mem::take(&mut self.rt.clip_window_interleaved);
                let channels = clip_sample_window(
                    &buffer,
                    clip.offset,
                    source_end.saturating_sub(clip.offset),
                    &mut window,
                    &mut bytes,
                    &mut interleaved,
                );
                self.rt.clip_window_scratch = window;
                self.rt.clip_window_bytes = bytes;
                self.rt.clip_window_interleaved = interleaved;
                channels?;
                let window = &self.rt.clip_window_scratch;
                let window_frames = window.first().map(|p| p.len()).unwrap_or(0);
                for (in_channel, block) in input_blocks.iter_mut().enumerate() {
                    let source_channel = if clip_channels == 1 {
                        0
                    } else if in_channel < clip_channels {
                        in_channel
                    } else {
                        continue;
                    };
                    let plane = window.get(source_channel);
                    for (i, sample) in block.iter_mut().enumerate().take(request_len) {
                        // Mirror of the Buffered reversed index:
                        // clip_idx = source_end - (local_start + i) - 1.
                        let Some(window_idx) = usize::try_from(
                            (window_frames as i64)
                                .saturating_sub(local_start as i64 + i as i64 + 1),
                        )
                        .ok() else {
                            break;
                        };
                        *sample = plane
                            .and_then(|p| p.get(window_idx))
                            .copied()
                            .unwrap_or(0.0);
                    }
                }
            }
            if clip.gain_db != 0.0 {
                let gain = 10.0f32.powf(clip.gain_db / 20.0);
                for channel in &mut *input_blocks {
                    crate::simd::mul_inplace(channel, gain);
                }
            }
            Self::apply_audio_clip_fades(clip, clip_start, clip_len, absolute_from, input_blocks);
            #[cfg(feature = "plugins")]
            if has_clip_plugins
                && let Ok(processed) = self.process_clip_plugin_runtime_segment(
                    clip,
                    input_blocks,
                    absolute_from,
                    request_len,
                )
            {
                *input_blocks = processed;
            }
            return Some(());
        }

        match buffer.as_ref() {
            #[cfg(feature = "audio")]
            AudioClipBuffer::Streaming(stream) => {
                let clip_channels = stream.channels().max(1);
                let input_count = self.audio.ins.len().max(1);
                let local_start = absolute_from.saturating_sub(clip_start);
                let source_from = clip.offset.saturating_add(local_start);
                if self
                    .offline_random_access
                    .load(std::sync::atomic::Ordering::Relaxed)
                {
                    self.read_clip_window_offline(&buffer, source_from, request_len, clip_channels);
                } else {
                    let stream_blocks = &mut self.rt.clip_render_stream_scratch;
                    reset_channel_buffers(stream_blocks, clip_channels, request_len);
                    stream.read_frames(source_from, request_len, stream_blocks);
                }
                let stream_blocks = &mut self.rt.clip_render_stream_scratch;
                reset_channel_buffers(out, input_count, request_len);
                for (in_channel, block) in out.iter_mut().enumerate() {
                    let source_channel = if clip_channels == 1 {
                        0
                    } else if in_channel < clip_channels {
                        in_channel
                    } else {
                        continue;
                    };
                    block.copy_from_slice(&stream_blocks[source_channel]);
                }
            }
            AudioClipBuffer::SeekableStreaming(stream) => {
                let clip_channels = stream.channels().max(1);
                let input_count = self.audio.ins.len().max(1);
                let local_start = absolute_from.saturating_sub(clip_start);
                let source_from = clip.offset.saturating_add(local_start);
                if self
                    .offline_random_access
                    .load(std::sync::atomic::Ordering::Relaxed)
                {
                    self.read_clip_window_offline(&buffer, source_from, request_len, clip_channels);
                } else {
                    let stream_blocks = &mut self.rt.clip_render_stream_scratch;
                    reset_channel_buffers(stream_blocks, clip_channels, request_len);
                    stream.read_frames(source_from, request_len, stream_blocks);
                }
                let stream_blocks = &mut self.rt.clip_render_stream_scratch;
                reset_channel_buffers(out, input_count, request_len);
                for (in_channel, block) in out.iter_mut().enumerate() {
                    let source_channel = if clip_channels == 1 {
                        0
                    } else if in_channel < clip_channels {
                        in_channel
                    } else {
                        continue;
                    };
                    block.copy_from_slice(&stream_blocks[source_channel]);
                }
            }
            #[cfg(any(feature = "audio", test))]
            AudioClipBuffer::Buffered { channels, samples } => {
                let channels = (*channels).max(1);
                let total_frames = samples.len() / channels;
                tracing::debug!(
                    "render_audio_clip_segment buffer '{}' channels={} total_frames={} first_sample={} max_abs={}",
                    playback_name,
                    channels,
                    total_frames,
                    samples.first().copied().unwrap_or(0.0),
                    samples
                        .iter()
                        .map(|s| s.abs())
                        .fold(0.0_f32, |a, b| a.max(b))
                );
                if total_frames == 0 {
                    return None;
                }
                reset_channel_buffers(out, self.audio.ins.len().max(1), request_len);
                for (in_channel, block) in
                    out.iter_mut().enumerate().take(self.audio.ins.len().max(1))
                {
                    let source_channel = if channels == 1 {
                        0
                    } else if in_channel < channels {
                        in_channel
                    } else {
                        continue;
                    };
                    let local_start = absolute_from.saturating_sub(clip_start);
                    let start_clip_idx = local_start.saturating_add(clip.offset);
                    if !clip.reversed && start_clip_idx >= total_frames {
                        continue;
                    }
                    if clip.reversed {
                        let source_end = clip.offset.saturating_add(clip_len).min(total_frames);
                        if source_end <= clip.offset || local_start >= clip_len {
                            continue;
                        }
                        let len = request_len
                            .min(clip_len.saturating_sub(local_start))
                            .min(source_end)
                            .min(block.len());
                        for (i, sample) in block.iter_mut().enumerate().take(len) {
                            let Some(clip_idx) =
                                source_end.checked_sub(local_start.saturating_add(i) + 1)
                            else {
                                break;
                            };
                            *sample = samples[clip_idx * channels + source_channel];
                        }
                    } else {
                        let max_copy = total_frames.saturating_sub(start_clip_idx);
                        if channels == 1 {
                            let len = request_len.min(max_copy).min(block.len());
                            let src_start = start_clip_idx;
                            block[..len].copy_from_slice(&samples[src_start..src_start + len]);
                        } else {
                            for (i, sample) in
                                block.iter_mut().enumerate().take(request_len.min(max_copy))
                            {
                                let clip_idx = start_clip_idx + i;
                                *sample = samples[clip_idx * channels + source_channel];
                            }
                        }
                    }
                }
            }
        }
        if clip.gain_db != 0.0 {
            let gain = 10.0f32.powf(clip.gain_db / 20.0);
            for channel in &mut *out {
                crate::simd::mul_inplace(channel, gain);
            }
        }
        Self::apply_audio_clip_fades(clip, clip_start, clip_len, absolute_from, out);
        #[cfg(feature = "plugins")]
        if has_clip_plugins
            && let Ok(processed) =
                self.process_clip_plugin_runtime_segment(clip, out, absolute_from, request_len)
        {
            *out = processed;
        }
        Some(())
    }

    pub(crate) fn collect_midi_clip_events_recursive(
        &mut self,
        clip: &crate::midi::clip::MIDIClip,
        parent_start: usize,
        input_events: &mut [Vec<MidiEvent>],
        frames: usize,
        segments: &[(usize, usize, usize)],
    ) {
        let clip_start = parent_start.saturating_add(clip.start);
        // `end` is absolute (see the audio render path); length is `end -
        // start`.
        let clip_len = clip.end.saturating_sub(clip.start);
        if clip_len == 0 || clip.muted {
            return;
        }
        if !clip.grouped_clips.is_empty() {
            for child in &clip.grouped_clips {
                self.collect_midi_clip_events_recursive(
                    child,
                    clip_start,
                    input_events,
                    frames,
                    segments,
                );
            }
            return;
        }
        if input_events.is_empty() {
            return;
        }
        let input_lane = clip.input_channel.min(input_events.len().saturating_sub(1));
        if !self
            .midi_disk_monitor()
            .get(input_lane)
            .copied()
            .unwrap_or(true)
        {
            return;
        }
        let clip_end = clip_start.saturating_add(clip_len);
        let Some(events) = self.rt.midi_clip_cache.get(&clip.name).cloned() else {
            return;
        };
        for (segment_start, segment_end, out_offset) in segments {
            if clip_end <= *segment_start || clip_start >= *segment_end {
                continue;
            }
            let from = (*segment_start).max(clip_start);
            let to = (*segment_end).min(clip_end);
            let local_from = from.saturating_sub(clip_start);
            let local_to = to.saturating_sub(clip_start);
            let (source_from, source_to) = if clip.reversed {
                (
                    clip.offset
                        .saturating_add(clip_len.saturating_sub(local_to)),
                    clip.offset
                        .saturating_add(clip_len.saturating_sub(local_from)),
                )
            } else {
                (
                    local_from.saturating_add(clip.offset),
                    local_to.saturating_add(clip.offset),
                )
            };
            for (source_sample, data) in events.iter() {
                if let Some(groove) = clip.groove.as_ref().filter(|_| !clip.reversed) {
                    let local_sample = source_sample.saturating_sub(clip.offset);
                    if local_sample >= clip_len {
                        continue;
                    }
                    let source_absolute = clip_start.saturating_add(local_sample);
                    let grid_samples = groove.grid_samples(self.sample_rate, self.rt.tempo_bpm);
                    let voice = data.get(1).copied().unwrap_or(0);
                    let absolute_sample =
                        groove.map_midi_sample(source_absolute, grid_samples, &clip.id, voice);
                    if absolute_sample < from || absolute_sample >= to {
                        continue;
                    }
                    let mut data = data.clone();
                    if data.len() >= 3 && data[0] & 0xf0 == 0x90 && data[2] > 0 {
                        let scale = groove.midi_velocity_scale(*source_sample, grid_samples);
                        data[2] = (f32::from(data[2]) * scale).round().clamp(1.0, 127.0) as u8;
                    }
                    let frame_idx =
                        out_offset.saturating_add(absolute_sample.saturating_sub(*segment_start));
                    if frame_idx < frames {
                        input_events[input_lane].extend(
                            self.allocate_mpe_event(MidiEvent::new(frame_idx as u32, data)),
                        );
                    }
                    continue;
                }
                if *source_sample < source_from {
                    continue;
                }
                let at_clip_end = *source_sample == clip.offset.saturating_add(clip_len);
                let boundary_note_off =
                    at_clip_end && *source_sample == source_to && Self::is_midi_note_off(data);
                if *source_sample >= source_to && !boundary_note_off {
                    // Other events at the trim edge can precede a note-off
                    // with the same timestamp in the source file.
                    if at_clip_end && *source_sample == source_to {
                        continue;
                    }
                    break;
                }
                let local_sample = source_sample.saturating_sub(clip.offset);
                let absolute_sample = if clip.reversed {
                    if local_sample >= clip_len {
                        continue;
                    }
                    clip_start.saturating_add(clip_len.saturating_sub(local_sample + 1))
                } else {
                    clip_start.saturating_add(local_sample)
                };
                let mut frame_idx = out_offset.saturating_add(absolute_sample - *segment_start);
                if boundary_note_off {
                    frame_idx = frame_idx.min(frames.saturating_sub(1));
                }
                if frame_idx < frames {
                    input_events[input_lane].extend(
                        self.allocate_mpe_event(MidiEvent::new(frame_idx as u32, data.clone())),
                    );
                }
            }
            let at_loop_end = self.rt.loop_enabled
                && self
                    .rt
                    .loop_range_samples
                    .is_some_and(|(_, loop_end)| loop_end == to);
            if to == clip_end || at_loop_end {
                let frame_idx = out_offset
                    .saturating_add(to.saturating_sub(*segment_start))
                    .min(frames.saturating_sub(1));
                let (synthetic_from, synthetic_to) = if clip.reversed {
                    (source_from, clip.offset.saturating_add(clip_len))
                } else {
                    (clip.offset, source_to)
                };
                for data in Self::synthetic_note_offs_in_range(
                    events.as_ref(),
                    synthetic_from,
                    synthetic_to,
                ) {
                    input_events[input_lane]
                        .extend(self.allocate_mpe_event(MidiEvent::new(frame_idx as u32, data)));
                }
            }
        }
    }

    pub(crate) fn is_midi_note_off(data: &[u8]) -> bool {
        let Some(status) = data.first().copied() else {
            return false;
        };
        match status & 0xF0 {
            0x80 => true,
            0x90 => data.get(2).copied().unwrap_or(0) == 0,
            _ => false,
        }
    }

    pub(crate) fn synthetic_note_offs_in_range(
        events: &[(usize, Vec<u8>)],
        source_start: usize,
        source_end: usize,
    ) -> Vec<Vec<u8>> {
        let mut active = std::collections::BTreeSet::<(u8, u8)>::new();

        for (sample, data) in events {
            if *sample < source_start {
                continue;
            }
            if *sample > source_end {
                break;
            }
            let Some(status) = data.first().copied() else {
                continue;
            };
            let channel = status & 0x0F;
            let Some(note) = data.get(1).copied() else {
                continue;
            };
            match status & 0xF0 {
                0x80 => {
                    active.remove(&(channel, note));
                }
                0x90 => {
                    if data.get(2).copied().unwrap_or(0) == 0 {
                        active.remove(&(channel, note));
                    } else if *sample < source_end {
                        active.insert((channel, note));
                    }
                }
                _ => {}
            }
        }

        active
            .into_iter()
            .map(|(channel, note)| vec![0x80 | channel.min(15), note.min(127), 64])
            .collect()
    }

    pub(crate) fn arrangement_midi_note_offs_at_position(&mut self) -> Vec<MidiEvent> {
        let position = self.rt.transport_sample;
        let mut note_offs = Vec::new();
        for clip in self.midi.clips().iter() {
            self.collect_arrangement_note_offs_recursive(clip, 0, position, &mut note_offs);
        }
        note_offs
    }

    fn collect_arrangement_note_offs_recursive(
        &mut self,
        clip: &crate::midi::clip::MIDIClip,
        parent_start: usize,
        position: usize,
        note_offs: &mut Vec<MidiEvent>,
    ) {
        let clip_start = parent_start.saturating_add(clip.start);
        let clip_len = clip.end.saturating_sub(clip.start);
        if clip_len == 0 || clip.muted {
            return;
        }
        if !clip.grouped_clips.is_empty() {
            for child in &clip.grouped_clips {
                self.collect_arrangement_note_offs_recursive(
                    child, clip_start, position, note_offs,
                );
            }
            return;
        }
        if position < clip_start || position >= clip_start.saturating_add(clip_len) {
            return;
        }
        let input_lane = clip.input_channel;
        if !self
            .midi_disk_monitor()
            .get(input_lane)
            .copied()
            .unwrap_or(true)
        {
            return;
        }
        let Some(events) = self.rt.midi_clip_cache.get(&clip.name).cloned() else {
            return;
        };
        let local_to = position.saturating_sub(clip_start);
        let (source_from, source_to) = if clip.reversed {
            (
                clip.offset
                    .saturating_add(clip_len.saturating_sub(local_to)),
                clip.offset.saturating_add(clip_len),
            )
        } else {
            (clip.offset, clip.offset.saturating_add(local_to))
        };
        for data in Self::synthetic_note_offs_in_range(events.as_ref(), source_from, source_to) {
            note_offs.extend(self.allocate_mpe_event(MidiEvent::new(0, data)));
        }
    }

    #[cfg(feature = "plugins")]
    pub(crate) fn ensure_clip_plugin_runtime(
        &mut self,
        clip_idx: usize,
        channels: usize,
    ) -> Result<&mut ClipPluginRuntime, String> {
        let clip = self.audio.clips().get(clip_idx).cloned().ok_or_else(|| {
            format!(
                "Track '{}' has no audio clip at index {}",
                self.name, clip_idx
            )
        })?;
        if clip.plugin_graph_json.is_none() {
            return Err(format!(
                "Track '{}' clip {} has no plugin graph",
                self.name, clip_idx
            ));
        }
        let runtime_key = Self::clip_plugin_runtime_key(&clip, channels, channels);
        if !self.rt.clip_plugin_tracks.contains_key(&runtime_key) {
            let runtime =
                self.build_clip_plugin_runtime(&clip, channels, self.process_block_size())?;
            self.rt
                .clip_plugin_tracks
                .insert(runtime_key.clone(), runtime);
        }
        let runtime = self
            .rt
            .clip_plugin_tracks
            .get_mut(&runtime_key)
            .ok_or_else(|| "Missing clip plugin runtime".to_string())?;
        Ok(runtime)
    }

    pub(crate) fn pitch_shift_for_sample(
        clip: &crate::audio::clip::AudioClip,
        sample: usize,
        inertia_samples: usize,
    ) -> f32 {
        if clip.pitch_correction_points.is_empty() {
            return 0.0;
        }
        let mut points = clip.pitch_correction_points.iter().collect::<Vec<_>>();
        points.sort_by_key(|point| point.start_sample);
        let mut previous_shift = points[0].target_midi_pitch - points[0].detected_midi_pitch;
        if sample < points[0].start_sample {
            return previous_shift;
        }
        for point in points {
            let target_shift = point.target_midi_pitch - point.detected_midi_pitch;
            if sample < point.start_sample {
                break;
            }
            if inertia_samples > 0
                && sample < point.start_sample.saturating_add(inertia_samples)
                && (target_shift - previous_shift).abs() > f32::EPSILON
            {
                let t = (sample - point.start_sample) as f32 / inertia_samples as f32;
                return previous_shift + (target_shift - previous_shift) * t.clamp(0.0, 1.0);
            }
            previous_shift = target_shift;
        }
        previous_shift
    }

    #[cfg(test)]
    pub(crate) fn insert_audio_clip_buffer_for_test(
        &mut self,
        name: &str,
        buffer: std::sync::Arc<crate::track::AudioClipBuffer>,
    ) {
        self.rt.audio_clip_cache.insert(name.to_string(), buffer);
    }

    pub(crate) fn preload_audio_clip_cache(&mut self) {
        // Every clip now streams, so each preloaded clip spawns a producer
        // thread. A global cap (`streaming::MAX_STREAMING_PRODUCERS`) bounds
        // the total thread count across the engine; clips beyond the cap
        // fall back to a whole-file buffered decode when loaded, trading RAM
        // for thread count rather than spawning unbounded producers.
        let missing: Vec<String> = self
            .audio
            .clips()
            .iter()
            .filter_map(|clip| {
                let clip_name = Self::clip_playback_name(clip);
                if self.rt.audio_clip_cache.contains_key(clip_name) {
                    None
                } else {
                    Some(clip_name.to_string())
                }
            })
            .collect();
        if !missing.is_empty() {
            let started = std::time::Instant::now();
            for clip_name in missing {
                let clip_started = std::time::Instant::now();
                let result = self.clip_buffer(&clip_name);
                let elapsed = clip_started.elapsed().as_secs_f64() * 1000.0;
                tracing::debug!(
                    "Preloaded clip '{}' in {:.1}ms (found={})",
                    clip_name,
                    elapsed,
                    result.is_some()
                );
            }
            let total = started.elapsed().as_secs_f64() * 1000.0;
            if total > 20.0 {
                tracing::warn!(
                    "Slow preload_audio_clip_cache for track '{}' took {:.1}ms for {} clips",
                    self.name,
                    total,
                    self.audio.clips().len()
                );
            }
        }
    }

    #[cfg(not(feature = "midi"))]
    pub(crate) fn load_midi_clip_events(
        path: &Path,
        sample_rate: f64,
    ) -> Option<Vec<(usize, Vec<u8>)>> {
        let _ = (path, sample_rate);
        tracing::warn!("MIDI clip loading requires the `midi` cargo feature");
        None
    }

    #[cfg(feature = "midi")]
    pub(crate) fn load_midi_clip_events(
        path: &Path,
        sample_rate: f64,
    ) -> Option<Vec<(usize, Vec<u8>)>> {
        let bytes = std::fs::read(path).ok()?;
        let smf = Smf::parse(&bytes).ok()?;
        let Timing::Metrical(ppq) = smf.header.timing else {
            return None;
        };
        let ppq = u64::from(ppq.as_int().max(1));

        let mut tempo_changes: Vec<(u64, u32)> = vec![(0, 500_000)];
        for track in &smf.tracks {
            let mut tick = 0_u64;
            for event in track {
                tick = tick.saturating_add(event.delta.as_int() as u64);
                if let TrackEventKind::Meta(MetaMessage::Tempo(us_per_q)) = event.kind {
                    tempo_changes.push((tick, us_per_q.as_int()));
                }
            }
        }
        tempo_changes.sort_by_key(|(tick, _)| *tick);
        let mut normalized_tempos: Vec<(u64, u32)> = Vec::with_capacity(tempo_changes.len());
        for (tick, tempo) in tempo_changes {
            if let Some(last) = normalized_tempos.last_mut()
                && last.0 == tick
            {
                last.1 = tempo;
            } else {
                normalized_tempos.push((tick, tempo));
            }
        }
        let tempo_changes = normalized_tempos;

        let ticks_to_samples = |tick: u64| -> usize {
            let mut total_us: u128 = 0;
            let mut prev_tick = 0_u64;
            let mut current_tempo_us = 500_000_u32;
            for (change_tick, tempo_us) in &tempo_changes {
                if *change_tick > tick {
                    break;
                }
                let seg_ticks = change_tick.saturating_sub(prev_tick);
                total_us = total_us.saturating_add(
                    (seg_ticks as u128).saturating_mul(current_tempo_us as u128) / (ppq as u128),
                );
                prev_tick = *change_tick;
                current_tempo_us = *tempo_us;
            }
            let tail_ticks = tick.saturating_sub(prev_tick);
            total_us = total_us.saturating_add(
                (tail_ticks as u128).saturating_mul(current_tempo_us as u128) / (ppq as u128),
            );
            ((total_us as f64) * (sample_rate / 1_000_000.0)).round() as usize
        };

        let mut out = Vec::<(usize, Vec<u8>)>::new();
        for track in &smf.tracks {
            let mut tick = 0_u64;
            for event in track {
                tick = tick.saturating_add(event.delta.as_int() as u64);
                let data = match event.kind {
                    TrackEventKind::Midi { channel, message } => {
                        let mut data = Vec::with_capacity(3);
                        if (LiveEvent::Midi { channel, message })
                            .write(&mut data)
                            .is_ok()
                        {
                            Some(data)
                        } else {
                            None
                        }
                    }
                    TrackEventKind::SysEx(payload) => {
                        let mut data = Vec::with_capacity(payload.len() + 2);
                        data.push(0xF0);
                        data.extend_from_slice(payload);
                        if data.last().copied() != Some(0xF7) {
                            data.push(0xF7);
                        }
                        Some(data)
                    }

                    TrackEventKind::Escape(payload) => {
                        let mut data = Vec::with_capacity(payload.len() + 1);
                        data.push(0xF7);
                        data.extend_from_slice(payload);
                        Some(data)
                    }
                    _ => None,
                };
                if let Some(data) = data {
                    out.push((ticks_to_samples(tick), data));
                }
            }
        }
        out.sort_by_key(|(sample, _)| *sample);
        Some(out)
    }

    pub(crate) fn midi_clip_events(&mut self, clip_name: &str) -> Option<MidiClipEvents> {
        if let Some(cached) = self.rt.midi_clip_cache.get(clip_name) {
            return Some(cached.clone());
        }
        let path = self.resolve_clip_path(clip_name);
        let loaded = Self::load_midi_clip_events(&path, self.sample_rate)?;
        let loaded = Arc::new(loaded);
        self.rt
            .midi_clip_cache
            .insert(clip_name.to_string(), loaded.clone());
        Some(loaded)
    }

    pub(crate) fn preload_midi_clip_cache(&mut self) {
        let missing: Vec<String> = self
            .midi
            .clips()
            .iter()
            .filter_map(|clip| {
                if self.rt.midi_clip_cache.contains_key(&clip.name) {
                    None
                } else {
                    Some(clip.name.clone())
                }
            })
            .collect();
        if !missing.is_empty() {
            let started = std::time::Instant::now();
            for clip_name in missing {
                let clip_started = std::time::Instant::now();
                let result = self.midi_clip_events(&clip_name);
                let elapsed = clip_started.elapsed().as_secs_f64() * 1000.0;
                tracing::debug!(
                    "Preloaded MIDI clip '{}' in {:.1}ms (found={})",
                    clip_name,
                    elapsed,
                    result.is_some()
                );
            }
            let total = started.elapsed().as_secs_f64() * 1000.0;
            if total > 20.0 {
                tracing::warn!(
                    "Slow preload_midi_clip_cache for track '{}' took {:.1}ms for {} clips",
                    self.name,
                    total,
                    self.midi.clips().len()
                );
            }
        }
    }

    pub fn preload_clips(&mut self) {
        self.preload_audio_clip_cache();
        self.preload_midi_clip_cache();
    }

    pub(crate) fn cycle_segments_into(
        &self,
        frames: usize,
        segments: &mut Vec<(usize, usize, usize)>,
    ) {
        segments.clear();
        if frames == 0 {
            return;
        }
        if !self.rt.loop_enabled {
            segments.push((
                self.rt.transport_sample,
                self.rt.transport_sample.saturating_add(frames),
                0,
            ));
            return;
        }
        let Some((loop_start, loop_end)) = self.rt.loop_range_samples else {
            segments.push((
                self.rt.transport_sample,
                self.rt.transport_sample.saturating_add(frames),
                0,
            ));
            return;
        };
        if loop_end <= loop_start {
            segments.push((
                self.rt.transport_sample,
                self.rt.transport_sample.saturating_add(frames),
                0,
            ));
            return;
        }
        let mut remaining = frames;
        let mut out_offset = 0usize;
        let mut current = self.rt.transport_sample;
        while remaining > 0 {
            let segment_end_limit = loop_end;
            let take = segment_end_limit.saturating_sub(current).min(remaining);
            if take == 0 {
                current = loop_start;
                continue;
            }
            segments.push((current, current.saturating_add(take), out_offset));
            out_offset = out_offset.saturating_add(take);
            remaining -= take;
            current = if remaining > 0 {
                loop_start
            } else {
                current.saturating_add(take)
            };
        }
    }

    #[cfg(test)]
    pub(crate) fn cycle_segments(&self, frames: usize) -> Vec<(usize, usize, usize)> {
        let mut segments = Vec::new();
        self.cycle_segments_into(frames, &mut segments);
        segments
    }

    pub(crate) fn mix_clip_audio_into_input_buffers(&mut self, inputs: &mut [&mut [f32]]) {
        let frames = inputs.first().map(|input| input.len()).unwrap_or(0);
        tracing::debug!(
            "mix_clip_audio_into_inputs for '{}' frames={} clips={}",
            self.name,
            frames,
            self.audio.clips().len()
        );
        if frames == 0 || inputs.is_empty() {
            if !self.audio.clips().is_empty() {
                // Clip (disk) audio is mixed into the track's input lanes; a
                // track with audio clips but no input ports can never sound.
                static NO_INPUT_LANES_WARNED: std::sync::atomic::AtomicBool =
                    std::sync::atomic::AtomicBool::new(false);
                if !NO_INPUT_LANES_WARNED.swap(true, std::sync::atomic::Ordering::Relaxed) {
                    tracing::warn!(
                        "Track '{}' has {} audio clip(s) but no audio input lanes; clip audio is dropped",
                        self.name,
                        self.audio.clips().len()
                    );
                }
            }
            return;
        }

        #[cfg(feature = "plugins")]
        let mut active_clip_plugin_keys = std::mem::take(&mut self.rt.active_clip_plugin_keys);
        #[cfg(feature = "plugins")]
        active_clip_plugin_keys.clear();
        let mut segments = std::mem::take(&mut self.rt.cycle_segments_scratch);
        self.cycle_segments_into(frames, &mut segments);
        // Reusable render target for all clips this cycle; restored to
        // `self.rt` at the end of the loop.
        let mut clip_scratch = std::mem::take(&mut self.rt.clip_render_scratch);
        let clips = self.audio.playback_clips();
        for (segment_start, segment_end, out_offset) in &segments {
            for clip in clips.iter() {
                if clip.muted {
                    continue;
                }
                let clip_start = clip.start;
                // `end` is an absolute timeline position (writers store
                // `start + length`), not a length.
                let clip_end = clip.end;
                tracing::debug!(
                    "mix_clip_audio_into_inputs clip '{}' range={}-{} segment={}-{} transport={}",
                    clip.name,
                    clip_start,
                    clip_end,
                    segment_start,
                    segment_end,
                    self.rt.transport_sample
                );
                if clip_end <= *segment_start || clip_start >= *segment_end {
                    tracing::debug!(
                        "mix_clip_audio_into_inputs clip '{}' skipped (out of range)",
                        clip.name
                    );
                    continue;
                }
                let from = (*segment_start).max(clip_start);
                let to = (*segment_end).min(clip_end);
                let track_idx = out_offset + (from - *segment_start);
                let copy_len = to
                    .saturating_sub(from)
                    .min(inputs[0].len().saturating_sub(track_idx));
                if copy_len == 0 {
                    tracing::debug!("mix_clip_audio_into_inputs clip '{}' copy_len=0", clip.name);
                    continue;
                }
                let render_start = std::time::Instant::now();
                if self
                    .render_audio_clip_segment(
                        clip,
                        0,
                        from,
                        copy_len,
                        #[cfg(feature = "plugins")]
                        &mut active_clip_plugin_keys,
                        &mut clip_scratch,
                    )
                    .is_none()
                {
                    tracing::debug!(
                        "mix_clip_audio_into_inputs clip '{}' render returned None",
                        clip.name
                    );
                    continue;
                }
                let processed_blocks: &[Vec<f32>] = &clip_scratch;
                let render_elapsed = render_start.elapsed().as_secs_f64() * 1000.0;
                if render_elapsed > 1.0 {
                    tracing::warn!(
                        "render_audio_clip_segment for '{}' clip '{}' len={} took {:.2}ms",
                        self.name,
                        clip.name,
                        copy_len,
                        render_elapsed
                    );
                }
                tracing::debug!(
                    "mix_clip_audio_into_inputs clip '{}' rendered {} channels, first sample={:?}",
                    clip.name,
                    processed_blocks.len(),
                    processed_blocks.first().and_then(|b| b.first())
                );
                {
                    static CLIP_RENDER_PEAK_LOG_COUNT: std::sync::atomic::AtomicUsize =
                        std::sync::atomic::AtomicUsize::new(0);
                    let peak = processed_blocks
                        .iter()
                        .map(|block| crate::simd::peak_abs(block))
                        .fold(0.0_f32, f32::max);
                    let count = CLIP_RENDER_PEAK_LOG_COUNT
                        .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                    if count < 32 || peak > 0.0 {
                        tracing::debug!(
                            track = %self.name,
                            clip = %clip.name,
                            from,
                            copy_len,
                            channels = processed_blocks.len(),
                            peak,
                            "clip audio render peak"
                        );
                    }
                }
                for (in_channel, in_samples) in inputs.iter_mut().enumerate() {
                    if !self
                        .disk_monitor()
                        .get(in_channel)
                        .copied()
                        .unwrap_or(false)
                    {
                        continue;
                    }
                    let processed = processed_blocks
                        .get(in_channel)
                        .or_else(|| processed_blocks.first());
                    if let Some(processed) = processed {
                        let dest_len = in_samples.len().saturating_sub(track_idx);
                        let src_len = processed.len();
                        let len = dest_len.min(src_len);
                        crate::simd::add_inplace(
                            &mut in_samples[track_idx..track_idx + len],
                            &processed[..len],
                        );
                    }
                }
            }
        }
        self.rt.clip_render_scratch = clip_scratch;
        self.rt.cycle_segments_scratch = segments;
        #[cfg(feature = "plugins")]
        self.rt
            .clip_plugin_tracks
            .retain(|key, _| active_clip_plugin_keys.contains(key.as_str()));
        #[cfg(feature = "plugins")]
        {
            self.rt.active_clip_plugin_keys = active_clip_plugin_keys;
        }
    }

    pub(crate) fn mix_clip_midi_into_inputs(
        &mut self,
        input_events: &mut [Vec<MidiEvent>],
        frames: usize,
    ) {
        if frames == 0 || input_events.is_empty() {
            return;
        }
        let mut segments = std::mem::take(&mut self.rt.cycle_segments_scratch);
        self.cycle_segments_into(frames, &mut segments);
        let clips = self.midi.playback_clips();
        for segment in &segments {
            for clip in clips.iter() {
                self.collect_midi_clip_events_recursive(
                    clip,
                    0,
                    input_events,
                    frames,
                    std::slice::from_ref(segment),
                );
            }
        }
        for events in input_events.iter_mut() {
            *events = self.allocate_mpe_events(std::mem::take(events));
            events.sort_by_key(|event| event.frame);
        }
        self.rt.cycle_segments_scratch = segments;
    }
}

#[cfg(all(test, feature = "audio"))]
mod tests {
    use super::*;
    use crate::audio_codec::{AudioDither, AudioEncodeFormat, encode_audio_to_file, write_wav_f32};

    fn probe(path: &Path) -> Option<crate::audio_codec::AudioFileInfo> {
        crate::audio_codec::probe_audio_file(path).ok()
    }

    #[test]
    #[cfg_attr(miri, ignore = "Miri isolation does not support filesystem open")]
    fn clip_strategy_engine_rate_wav_uses_seekable_streaming() {
        let path = std::env::temp_dir().join(format!(
            "maolan_strategy_engine_wav_{}.wav",
            std::process::id()
        ));
        let samples: Vec<f32> = (0..4800).map(|i| (i as f32 * 0.01).sin()).collect();
        write_wav_f32(&path, &samples, 1, 48_000).expect("write wav");
        let probed = probe(&path);
        assert_eq!(
            TrackData::choose_clip_strategy(true, probed.as_ref(), 48_000),
            ClipStrategy::SeekableWav
        );
        // A foreign engine rate must not take the seekable path.
        assert_eq!(
            TrackData::choose_clip_strategy(true, probed.as_ref(), 44_100),
            ClipStrategy::Streaming
        );
        std::fs::remove_file(&path).expect("remove temporary test file");
    }

    #[test]
    #[cfg_attr(miri, ignore = "Miri isolation does not support filesystem open")]
    fn clip_strategy_flac_uses_compressed_streaming() {
        let path =
            std::env::temp_dir().join(format!("maolan_strategy_flac_{}.flac", std::process::id()));
        let samples: Vec<f32> = (0..4410).map(|i| (i as f32 * 0.01).sin()).collect();
        encode_audio_to_file(
            &path,
            &samples,
            1,
            48_000,
            AudioEncodeFormat::Flac(16),
            AudioDither::None,
        )
        .expect("write flac");
        let probed = probe(&path);
        assert_eq!(
            TrackData::choose_clip_strategy(false, probed.as_ref(), 48_000),
            ClipStrategy::Streaming
        );
        std::fs::remove_file(&path).expect("remove temporary test file");
    }

    #[test]
    fn clip_strategy_probe_failure_uses_streaming() {
        let path = Path::new("/nonexistent/definitely-missing-file.wav");
        assert_eq!(
            TrackData::choose_clip_strategy(true, None, 48_000),
            ClipStrategy::Streaming
        );
        let _ = path;
    }
}
