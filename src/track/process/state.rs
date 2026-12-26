use super::*;

impl TrackData {
    pub fn name(&self) -> String {
        self.name.clone()
    }
    pub fn set_name(&mut self, name: String) {
        self.name = name;
    }

    pub fn level(&self) -> f32 {
        f32::from_bits(self.level.load(Ordering::Relaxed))
    }
    pub fn set_level(&self, level: f32) {
        self.level.store(level.to_bits(), Ordering::Relaxed);
    }
    pub fn balance(&self) -> f32 {
        f32::from_bits(self.balance.load(Ordering::Relaxed))
    }
    pub fn set_balance(&self, balance: f32) {
        self.balance
            .store(balance.clamp(-1.0, 1.0).to_bits(), Ordering::Relaxed);
    }

    pub fn extra_input_latency(&self) -> usize {
        self.extra_input_latency.load(Ordering::Relaxed)
    }

    pub fn set_extra_input_latency(&self, samples: usize) {
        self.extra_input_latency.store(samples, Ordering::Relaxed);
    }

    pub fn extra_output_latency(&self) -> usize {
        self.extra_output_latency.load(Ordering::Relaxed)
    }

    pub fn set_extra_output_latency(&self, samples: usize) {
        self.extra_output_latency.store(samples, Ordering::Relaxed);
    }

    pub fn output_meter_linear(&self) -> Vec<f32> {
        self.rt.output_meter_linear_cache.clone()
    }

    pub(crate) fn last_audio_outputs(&self) -> &[Vec<f32>] {
        &self.rt.last_audio_outputs
    }

    pub fn clear_output_meters(&self) {
        self.rt.with_rt(|rt| {
            rt.output_meter_linear_cache.fill(0.0);
            rt.meter_peak_hold_linear.fill(0.0);
        });
    }

    /// Clear reusable track-side audio/MIDI state before a new transport run.
    /// Plugin audio buffers live in the render plan and are cleared there.
    /// The engine calls this only between cycles (from `start_plan_cycle`,
    /// with no plan cycle in flight), per `RenderPlan::clear_processing_buffers`.
    pub(crate) fn clear_processing_buffers(&mut self) {
        if let Some(queue) = self.hardware_input.get() {
            while queue.pop().is_some() {}
        }
        self.rt.with_rt(|rt| {
            rt.last_audio_outputs
                .iter_mut()
                .for_each(|buffer| buffer.fill(0.0));
            rt.record_tap_outs
                .iter_mut()
                .for_each(|buffer| buffer.fill(0.0));
            rt.folder_record_tap_input_snapshots
                .iter_mut()
                .for_each(|buffer| buffer.fill(0.0));
            rt.input_delay_lines
                .iter_mut()
                .for_each(crate::render_plan::DelayLine::clear);
            rt.output_delay_lines
                .iter_mut()
                .for_each(crate::render_plan::DelayLine::clear);
            rt.clip_render_scratch
                .iter_mut()
                .for_each(|buffer| buffer.fill(0.0));
            rt.clip_render_group_scratch
                .iter_mut()
                .for_each(|buffer| buffer.fill(0.0));
            rt.clip_render_stream_scratch
                .iter_mut()
                .for_each(|buffer| buffer.fill(0.0));
            rt.pending_hw_midi_out_events.clear();
            rt.pending_modulator_midi_events.clear();
            rt.pending_automation_midi_events.clear();
            rt.record_tap_midi_in.clear();
            rt.folder_input_midi_events.clear();
            #[cfg(feature = "plugins")]
            rt.folder_plugin_midi_node_events.clear();
            #[cfg(feature = "plugins")]
            rt.folder_processed_midi_plugins.clear();
        });
        self.clear_local_midi_inputs();
        for output in &self.midi.outs {
            unsafe { output.buffer_mut() }.clear();
        }
    }

    pub fn arm(&self) {
        self.armed.fetch_not(Ordering::Relaxed);
    }
    pub fn armed(&self) -> bool {
        self.armed.load(Ordering::Relaxed)
    }

    pub fn set_output_enabled(&self, enabled: bool) {
        self.output_enabled.store(enabled, Ordering::Relaxed);
    }
    pub fn output_enabled(&self) -> bool {
        self.output_enabled.load(Ordering::Relaxed)
    }
    pub fn set_transport_sample(&mut self, sample: usize) {
        // Explicit repositioning (offline bounce worker) takes precedence
        // over the shared snapshot until the next dispatch re-attaches it.
        self.transport_sample_snapshot.store(None);
        self.rt.with_rt(|rt| rt.transport_sample = sample);
    }

    pub(crate) fn transport_sample_snapshot(&self) -> Option<Arc<TransportSampleSnapshot>> {
        self.transport_sample_snapshot.load_full()
    }

    pub(crate) fn attach_transport_sample_snapshot(&self, snapshot: Arc<TransportSampleSnapshot>) {
        self.transport_sample_snapshot.store(Some(snapshot));
    }

    /// RT task entry point: copy the shared transport snapshot into
    /// `rt.transport_sample` for the current cycle. No-op when detached
    /// (explicit per-block repositioning such as freeze render).
    pub(crate) fn apply_transport_sample_snapshot(&self) {
        if let Some(snapshot) = self.transport_sample_snapshot.load_full() {
            let sample = snapshot.load();
            self.rt.with_rt(|rt| rt.transport_sample = sample);
        }
    }
    pub fn set_loop_config(&mut self, enabled: bool, range: Option<(usize, usize)>) {
        self.rt.with_rt(|rt| {
            rt.loop_enabled = enabled;
            rt.loop_range_samples = range;
        });
    }
    pub fn set_transport_timing(&mut self, tempo_bpm: f64, tsig_num: u16, tsig_denom: u16) {
        self.rt.with_rt(|rt| {
            rt.tempo_bpm = tempo_bpm.max(1.0);
            rt.tsig_num = tsig_num.max(1);
            rt.tsig_denom = tsig_denom.max(1);
        });
    }
    pub fn set_clip_playback_enabled(&mut self, enabled: bool) {
        self.rt.with_rt(|rt| rt.clip_playback_enabled = enabled);
    }
    pub fn set_session_clip_playback_enabled(&mut self, enabled: bool) {
        self.rt
            .with_rt(|rt| rt.session_clip_playback_enabled = enabled);
    }
    pub fn set_metronome_enabled(&self, enabled: bool) {
        self.metronome_enabled.store(enabled, Ordering::Relaxed);
    }
    pub fn metronome_enabled(&self) -> bool {
        self.metronome_enabled.load(Ordering::Relaxed)
    }
    pub fn set_record_tap_enabled(&mut self, enabled: bool) {
        self.rt.with_rt(|rt| rt.record_tap_enabled = enabled);
    }

    pub(crate) fn last_prepare_generation(&self) -> u64 {
        self.last_prepare_generation.load(Ordering::Relaxed)
    }

    pub(crate) fn mark_prepare_pushed(&self, generation: u64) {
        self.last_prepare_generation
            .store(generation, Ordering::Relaxed);
    }

    pub fn set_midi_lane_channel(&mut self, lane: usize, channel: Option<u8>) {
        let mut lanes = self.midi_lane_channels();
        if let Some(slot) = Arc::make_mut(&mut lanes).get_mut(lane) {
            *slot = channel.map(|channel| channel.min(15));
            self.midi_lane_channels.store(lanes);
        }
    }

    pub fn mpe_state(&self) -> &MpeState {
        &self.mpe_state
    }

    pub fn mpe_state_mut(&mut self) -> &mut MpeState {
        &mut self.mpe_state
    }

    pub fn set_mpe_zone(&mut self, manager_channel: u8, member_count: u8) {
        self.mpe_state.configure_zone(manager_channel, member_count);
        self.reset_mpe_voice_allocator();
    }

    pub fn set_mpe_pitch_bend_sensitivity(&mut self, channel: u8, semitones: u8) {
        self.mpe_state
            .set_pitch_bend_sensitivity(channel, semitones);
        self.reset_mpe_voice_allocator();
    }

    pub(super) fn reset_mpe_voice_allocator(&mut self) {
        self.rt.mpe_voice_allocator = self
            .mpe_state
            .active_zone()
            .cloned()
            .map(crate::midi::mpe::MpeVoiceAllocator::new);
    }

    pub(crate) fn allocate_mpe_events(&mut self, events: Vec<MidiEvent>) -> Vec<MidiEvent> {
        let Some(ref mut allocator) = self.rt.mpe_voice_allocator else {
            return events;
        };
        events
            .into_iter()
            .flat_map(|event| {
                allocator
                    .feed(&event.data)
                    .into_iter()
                    .map(move |data| MidiEvent::new(event.frame, data))
            })
            .collect()
    }

    pub(crate) fn allocate_mpe_event(&mut self, event: MidiEvent) -> Vec<MidiEvent> {
        let Some(ref mut allocator) = self.rt.mpe_voice_allocator else {
            return vec![event];
        };
        allocator
            .feed(&event.data)
            .into_iter()
            .map(|data| MidiEvent::new(event.frame, data))
            .collect()
    }

    pub fn input_monitor(&self) -> Arc<Vec<bool>> {
        self.input_monitor.load_full()
    }

    pub fn set_input_monitor(&self, monitor: Vec<bool>) {
        self.input_monitor.store(Arc::new(monitor));
    }

    pub fn disk_monitor(&self) -> Arc<Vec<bool>> {
        self.disk_monitor.load_full()
    }

    pub fn set_disk_monitor(&self, monitor: Vec<bool>) {
        self.disk_monitor.store(Arc::new(monitor));
    }

    pub fn midi_input_monitor(&self) -> Arc<Vec<bool>> {
        self.midi_input_monitor.load_full()
    }

    pub fn set_midi_input_monitor(&self, monitor: Vec<bool>) {
        self.midi_input_monitor.store(Arc::new(monitor));
    }

    pub fn midi_disk_monitor(&self) -> Arc<Vec<bool>> {
        self.midi_disk_monitor.load_full()
    }

    pub fn set_midi_disk_monitor(&self, monitor: Vec<bool>) {
        self.midi_disk_monitor.store(Arc::new(monitor));
    }

    pub fn midi_lane_channels(&self) -> Arc<Vec<Option<u8>>> {
        self.midi_lane_channels.load_full()
    }
    pub fn mute(&self) {
        self.muted.fetch_not(Ordering::Relaxed);
    }
    pub fn set_muted(&self, muted: bool) {
        self.muted.store(muted, Ordering::Relaxed);
    }
    pub fn muted(&self) -> bool {
        self.muted.load(Ordering::Relaxed)
    }
    pub fn invert_phase(&self) {
        self.phase_inverted.fetch_not(Ordering::Relaxed);
    }
    pub fn set_phase_inverted(&self, phase_inverted: bool) {
        self.phase_inverted.store(phase_inverted, Ordering::Relaxed);
    }
    pub fn phase_inverted(&self) -> bool {
        self.phase_inverted.load(Ordering::Relaxed)
    }
    pub fn solo(&self) {
        self.soloed.fetch_not(Ordering::Relaxed);
    }
    pub fn soloed(&self) -> bool {
        self.soloed.load(Ordering::Relaxed)
    }
    pub fn toggle_master(&self) {
        // A folder or child track can never become master; an already-master
        // track is allowed to toggle off to recover from invalid legacy states.
        if !self.is_master() && (self.is_folder || self.parent_track.is_some()) {
            return;
        }
        self.is_master.fetch_not(Ordering::Relaxed);
    }
    pub fn set_master(&self, master: bool) {
        if master && (self.is_folder || self.parent_track.is_some()) {
            return;
        }
        self.is_master.store(master, Ordering::Relaxed);
    }
    pub fn is_master(&self) -> bool {
        self.is_master.load(Ordering::Relaxed)
    }
    /// Sets every lane of the given monitor kind to `value` in a single
    /// store, returning the indices of the lanes that actually changed.
    pub fn set_all_monitors(&self, kind: TrackMonitorKind, value: bool) -> Vec<usize> {
        let swap = match kind {
            TrackMonitorKind::Input => &self.input_monitor,
            TrackMonitorKind::Disk => &self.disk_monitor,
            TrackMonitorKind::MidiInput => &self.midi_input_monitor,
            TrackMonitorKind::MidiDisk => &self.midi_disk_monitor,
        };
        let mut monitors = swap.load_full();
        let mut changed = Vec::new();
        for (lane, monitor) in Arc::make_mut(&mut monitors).iter_mut().enumerate() {
            if *monitor != value {
                *monitor = value;
                changed.push(lane);
            }
        }
        swap.store(monitors);
        changed
    }

    pub fn toggle_input_monitor(&mut self, lane: usize) {
        let mut monitors = self.input_monitor();
        if let Some(monitor) = Arc::make_mut(&mut monitors).get_mut(lane) {
            *monitor = !*monitor;
            self.input_monitor.store(monitors);
        }
    }
    pub fn toggle_disk_monitor(&mut self, lane: usize) {
        let mut monitors = self.disk_monitor();
        if let Some(monitor) = Arc::make_mut(&mut monitors).get_mut(lane) {
            *monitor = !*monitor;
            self.disk_monitor.store(monitors);
        }
    }
    pub fn toggle_midi_input_monitor(&mut self, lane: usize) {
        let mut monitors = self.midi_input_monitor();
        if let Some(monitor) = Arc::make_mut(&mut monitors).get_mut(lane) {
            *monitor = !*monitor;
            self.midi_input_monitor.store(monitors);
        }
    }
    pub fn toggle_midi_disk_monitor(&mut self, lane: usize) {
        let mut monitors = self.midi_disk_monitor();
        if let Some(monitor) = Arc::make_mut(&mut monitors).get_mut(lane) {
            *monitor = !*monitor;
            self.midi_disk_monitor.store(monitors);
        }
    }
}
