use super::*;

impl Track {
    pub fn new(
        name: String,
        audio_ins: usize,
        audio_outs: usize,
        midi_ins: usize,
        midi_outs: usize,
        buffer_size: usize,
        sample_rate: f64,
    ) -> Self {
        let data = TrackData::new(
            name,
            audio_ins,
            audio_outs,
            midi_ins,
            midi_outs,
            buffer_size,
            sample_rate,
        );
        Self {
            hardware_input: data.hardware_input.clone(),
            inner: UnsafeCell::new(data),
        }
    }

    pub fn new_folder(
        name: String,
        audio_ins: usize,
        audio_outs: usize,
        midi_ins: usize,
        midi_outs: usize,
        buffer_size: usize,
        sample_rate: f64,
    ) -> Self {
        let data = TrackData::new_folder(
            name,
            audio_ins,
            audio_outs,
            midi_ins,
            midi_outs,
            buffer_size,
            sample_rate,
        );
        Self {
            hardware_input: data.hardware_input.clone(),
            inner: UnsafeCell::new(data),
        }
    }

    pub(crate) fn hardware_midi_input(
        &self,
    ) -> &crossbeam_queue::ArrayQueue<(usize, std::time::Instant, MidiEvent)> {
        self.hardware_input
            .get_or_init(|| crossbeam_queue::ArrayQueue::new(1024))
    }

    pub fn lock(&self) -> TrackGuard<'_> {
        TrackGuard {
            ptr: self.inner.get(),
            _marker: PhantomData,
        }
    }

    pub fn connect_directed_audio(from: &Arc<AudioIO>, to: &Arc<AudioIO>) {
        TrackData::connect_directed_audio(from, to);
    }

    pub fn quantize_sample_to_boundary(
        sample: usize,
        quantization: crate::message::LaunchQuantization,
        bpm: f64,
        tsig_num: u16,
        tsig_denom: u16,
        sample_rate: f64,
    ) -> usize {
        TrackData::quantize_sample_to_boundary(
            sample,
            quantization,
            bpm,
            tsig_num,
            tsig_denom,
            sample_rate,
        )
    }

    #[cfg(feature = "plugins")]
    pub fn process_direct_clip_graph(
        graph: &serde_json::Value,
        track_inputs: &[Vec<f32>],
        block_size: usize,
    ) -> Vec<Vec<f32>> {
        TrackData::process_direct_clip_graph(graph, track_inputs, block_size)
    }

    #[cfg(feature = "plugins")]
    pub fn clip_graph_uses_plugin_runtime(graph: &serde_json::Value) -> bool {
        TrackData::clip_graph_uses_plugin_runtime(graph)
    }

    #[cfg(feature = "plugins")]
    pub fn clip_plugin_runtime_key(
        clip: &crate::audio::clip::AudioClip,
        input_count: usize,
        output_count: usize,
    ) -> String {
        TrackData::clip_plugin_runtime_key(clip, input_count, output_count)
    }
}

unsafe impl Sync for Track {}
unsafe impl Send for Track {}

impl crate::connectable::AudioPorts for TrackData {
    fn audio_inputs(&self) -> Vec<Arc<crate::audio::io::AudioIO>> {
        self.audio.ins.clone()
    }

    fn audio_outputs(&self) -> Vec<Arc<crate::audio::io::AudioIO>> {
        self.audio.outs.clone()
    }
}

impl crate::connectable::MidiPorts for TrackData {
    fn midi_inputs(&self) -> Vec<Arc<crate::midi::io::MIDIIO>> {
        self.midi.ins.clone()
    }

    fn midi_outputs(&self) -> Vec<Arc<crate::midi::io::MIDIIO>> {
        self.midi.outs.clone()
    }
}
