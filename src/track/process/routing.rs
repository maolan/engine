use super::*;

impl TrackData {
    pub fn connect_directed_audio(from: &Arc<AudioIO>, to: &Arc<AudioIO>) {
        AudioIO::connect_directed(from, to);
    }

    pub fn invalidate_audio_route_cache(&mut self) {
        self.rt.audio_route_cache_dirty = true;
        #[cfg(feature = "plugins")]
        self.rt.plugin_graph_scratch.order.clear();
    }

    pub fn primary_audio_ins(&self) -> usize {
        self.primary_audio_ins.min(self.audio.ins.len())
    }

    pub fn primary_audio_outs(&self) -> usize {
        self.primary_audio_outs.min(self.audio.outs.len())
    }

    pub(crate) fn ensure_audio_route_cache(&mut self) {
        if !self.rt.audio_route_cache_dirty
            && self.rt.internal_output_routes_cache.len() == self.audio.outs.len()
        {
            return;
        }
        let internal_sources = self.internal_audio_sources();
        let mut routes = Vec::with_capacity(self.audio.outs.len());
        for audio_out in &self.audio.outs {
            let connections = audio_out.connections();
            let mut route_sources = Vec::new();
            for source in connections.iter() {
                if internal_sources
                    .iter()
                    .any(|candidate| Arc::ptr_eq(candidate, source))
                {
                    route_sources.push(source.clone());
                }
            }
            routes.push(route_sources);
        }
        self.rt.internal_output_routes_cache = routes;
        self.rt.audio_route_cache_dirty = false;
    }

    pub fn invalidate_midi_route_cache(&mut self) {
        self.rt.midi_route_cache_dirty = true;
        #[cfg(feature = "plugins")]
        self.rt.plugin_graph_scratch.order.clear();
    }

    pub(crate) fn ensure_midi_route_cache(&mut self) {
        if !self.rt.midi_route_cache_dirty
            && self.rt.midi_input_to_out_routes_cache.len() == self.midi.ins.len()
            && self.rt.midi_out_external_targets_cache.len() == self.midi.outs.len()
        {
            return;
        }

        let mut input_to_out = vec![Vec::<usize>::new(); self.midi.ins.len()];
        let mut out_external_targets = vec![Vec::<Arc<MIDIIO>>::new(); self.midi.outs.len()];

        for (out_idx, out) in self.midi.outs.iter().enumerate() {
            for source in out.sources() {
                if let Some(input_idx) = self
                    .midi
                    .ins
                    .iter()
                    .position(|input| Arc::ptr_eq(input, &source))
                {
                    input_to_out[input_idx].push(out_idx);
                }
            }
            for target in out.connections() {
                out_external_targets[out_idx].push(target);
            }
        }

        self.rt.midi_input_to_out_routes_cache = input_to_out;
        self.rt.midi_out_external_targets_cache = out_external_targets;
        self.rt.midi_route_cache_dirty = false;
    }

    #[inline(always)]
    pub(crate) fn copy_unity_with_zero_tail(dst: &mut [f32], src: &[f32]) {
        let len = dst.len().min(src.len());
        unsafe {
            std::ptr::copy_nonoverlapping(src.as_ptr(), dst.as_mut_ptr(), len);
        }
        if len < dst.len() {
            dst[len..].fill(0.0);
        }
    }

    #[inline(always)]
    pub(crate) fn copy_scaled_with_zero_tail(dst: &mut [f32], src: &[f32], gain: f32) {
        let len = dst.len().min(src.len());
        crate::simd::copy_scaled_inplace(&mut dst[..len], &src[..len], gain);
        if len < dst.len() {
            dst[len..].fill(0.0);
        }
    }

    #[inline(always)]
    pub(crate) fn add_unity(dst: &mut [f32], src: &[f32]) {
        crate::simd::add_inplace(dst, src);
    }

    #[inline(always)]
    pub(crate) fn add_scaled(dst: &mut [f32], src: &[f32], gain: f32) {
        crate::simd::add_scaled_inplace(dst, src, gain);
    }
}
