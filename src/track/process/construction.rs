use super::*;

impl TrackData {
    pub(super) const METRONOME_DEFAULT_LEVEL_DB: f32 = -10.0;
    pub(crate) fn new_raw(
        name: String,
        io: TrackIoCounts,
        buffer_size: usize,
        sample_rate: f64,
        is_folder: bool,
    ) -> Self {
        Self {
            hardware_input: Arc::new(HardwareMidiQueue::new()),
            rt: TrackRtCell::new(TrackRt::new(io.audio_outs, buffer_size)),
            name,
            level: AtomicU32::new(0.0_f32.to_bits()),
            balance: AtomicU32::new(0.0_f32.to_bits()),
            armed: AtomicBool::new(false),
            muted: AtomicBool::new(false),
            phase_inverted: AtomicBool::new(false),
            soloed: AtomicBool::new(false),
            is_master: AtomicBool::new(false),
            extra_input_latency: AtomicUsize::new(0),
            extra_output_latency: AtomicUsize::new(0),
            offline_random_access: AtomicBool::new(false),
            input_monitor: ArcSwap::from_pointee(vec![false; io.audio_ins]),
            disk_monitor: ArcSwap::from_pointee(vec![true; io.audio_ins]),
            midi_input_monitor: ArcSwap::from_pointee(vec![false; io.midi_ins]),
            midi_disk_monitor: ArcSwap::from_pointee(vec![true; io.midi_ins]),
            color: None,
            content_kind: crate::message::PitchContentKind::Instrument,
            midi_learn: Default::default(),
            is_folder,
            folder_open: AtomicBool::new(true),
            parent_track: None,
            child_tracks: Vec::new(),
            automation_lanes: serde_json::Value::Array(vec![]),
            automation_mode: AtomicU8::new(crate::message::TrackAutomationMode::Read.as_u8()),
            mixosc_addr: None,
            frozen: AtomicBool::new(false),
            midi_lane_channels: ArcSwap::from_pointee(vec![None; io.midi_ins]),
            primary_audio_ins: io.audio_ins,
            primary_audio_outs: io.audio_outs,
            audio: AudioTrack::new(io.audio_ins, io.audio_outs, buffer_size),
            midi: MIDITrack::new(io.midi_ins, io.midi_outs),
            #[cfg(feature = "plugins")]
            clap_plugins: Vec::new(),
            #[cfg(feature = "plugins")]
            vst3_plugins: Vec::new(),
            #[cfg(all(target_os = "macos", feature = "plugins"))]
            au_plugins: Vec::new(),
            #[cfg(all(unix, feature = "plugins"))]
            lv2_plugins: Vec::new(),
            #[cfg(feature = "plugins")]
            plugin_midi_connections: Vec::new(),
            #[cfg(feature = "plugins")]
            next_clap_instance_id: AtomicUsize::new(0),
            #[cfg(feature = "plugins")]
            next_vst3_instance_id: AtomicUsize::new(0),
            #[cfg(all(target_os = "macos", feature = "plugins"))]
            next_au_instance_id: AtomicUsize::new(0),
            #[cfg(all(unix, feature = "plugins"))]
            next_lv2_instance_id: AtomicUsize::new(0),
            #[cfg(feature = "plugins")]
            next_plugin_instance_id: AtomicUsize::new(0),
            mpe_state: MpeState::new(),
            sample_rate,
            process_block_size: AtomicUsize::new(buffer_size.max(1)),
            force_realtime_domain: false,
            shared_realtime_mixed: false,
            output_enabled: AtomicBool::new(true),
            metronome_enabled: AtomicBool::new(false),
            session_base_dir: None,
            metronome_source: ArcSwapOption::empty(),
            last_prepare_generation: AtomicU64::new(0),
            transport_sample_snapshot: ArcSwapOption::empty(),
        }
    }

    pub fn new(
        name: String,
        audio_ins: usize,
        audio_outs: usize,
        midi_ins: usize,
        midi_outs: usize,
        buffer_size: usize,
        sample_rate: f64,
    ) -> Self {
        Self::new_raw(
            name,
            TrackIoCounts {
                audio_ins,
                audio_outs,
                midi_ins,
                midi_outs,
            },
            buffer_size,
            sample_rate,
            false,
        )
        .with_default_passthrough()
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
        Self::new_raw(
            name,
            TrackIoCounts {
                audio_ins,
                audio_outs,
                midi_ins,
                midi_outs,
            },
            buffer_size,
            sample_rate,
            true,
        )
        .with_default_passthrough()
    }

    #[cfg(feature = "plugins")]
    pub(crate) fn alloc_plugin_instance_id(&self) -> usize {
        // Returns the pre-increment value, matching the old read-then-write.
        self.next_plugin_instance_id
            .try_update(Ordering::Relaxed, Ordering::Relaxed, |v| {
                Some(v.saturating_add(1))
            })
            .expect("closure always returns Some")
    }

    pub fn setup(&mut self) -> bool {
        self.audio.setup();
        #[cfg(feature = "plugins")]
        let mut reconfigured = false;
        #[cfg(not(feature = "plugins"))]
        let reconfigured = false;
        #[cfg(feature = "plugins")]
        for instance in &self.clap_plugins {
            instance.processor.run_host_callbacks_main_thread();
            match instance.processor.reconfigure_ports_if_needed() {
                Ok(true) => reconfigured = true,
                Err(e) => {
                    tracing::warn!(
                        "CLAP port reconfiguration failed for '{}': {}",
                        instance.processor.name(),
                        e
                    );
                }
                Ok(false) => {}
            }
        }
        #[cfg(feature = "plugins")]
        for runtime in self.rt.clip_plugin_tracks.values() {
            for instance in &runtime.clap_plugins {
                instance.processor.run_host_callbacks_main_thread();
                match instance.processor.reconfigure_ports_if_needed() {
                    Ok(true) => reconfigured = true,
                    Err(e) => {
                        tracing::warn!(
                            "CLAP port reconfiguration failed for '{}': {}",
                            instance.processor.name(),
                            e
                        );
                    }
                    Ok(false) => {}
                }
            }
        }
        reconfigured
    }
}
