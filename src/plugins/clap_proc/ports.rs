use super::*;
use crate::audio::io::AudioIO;
use crate::midi::io::MIDIIO;
use maolan_plugin_protocol::protocol::*;
use std::sync::Arc;
use std::sync::atomic::Ordering;

impl ClapProcessor {
    pub fn setup_audio_ports(&self) {
        for port in self.audio_inputs() {
            port.setup();
        }
        for port in self.audio_outputs() {
            port.setup();
        }
    }

    pub(super) fn disconnect_all(port: &Arc<AudioIO>) {
        let connections = port.connections();
        for other in connections.iter() {
            crate::report_error(
                AudioIO::disconnect(other, port),
                "Failed to disconnect CLAP plugin audio port",
            );
        }
    }

    pub(super) fn resize_audio_ports(
        ports: &mut Vec<Arc<AudioIO>>,
        len: usize,
        buffer_size: usize,
    ) {
        if ports.len() > len {
            for port in &ports[len..] {
                Self::disconnect_all(port);
            }
            ports.truncate(len);
        }
        while ports.len() < len {
            ports.push(Arc::new(AudioIO::new(buffer_size)));
        }
    }

    pub(super) fn refresh_audio_ports_from_scratch(&self, ptr: *mut u8) -> bool {
        let Some((audio_in, audio_out, _, _, main_audio_in, main_audio_out)) =
            (unsafe { read_port_counts_with_main_from_scratch(ptr) })
        else {
            return false;
        };
        let audio_in = audio_in as usize;
        let audio_out = audio_out as usize;
        let main_audio_in = main_audio_in as usize;
        let main_audio_out = main_audio_out as usize;
        let mut changed = false;

        let current_inputs = self.audio_inputs.load_full();
        let current_input_len = current_inputs.len();
        drop(current_inputs);
        if current_input_len != audio_in {
            let mut inputs = self.audio_inputs.load_full().as_ref().clone();
            Self::resize_audio_ports(&mut inputs, audio_in, self.buffer_size);
            self.audio_inputs.store(Arc::new(inputs));
            changed = true;
        }
        if self.main_audio_inputs.load(Ordering::Acquire) != main_audio_in {
            self.main_audio_inputs
                .store(main_audio_in, Ordering::Release);
            changed = true;
        }

        let current_outputs = self.audio_outputs.load_full();
        let current_output_len = current_outputs.len();
        drop(current_outputs);
        if current_output_len != audio_out {
            let mut outputs = self.audio_outputs.load_full().as_ref().clone();
            Self::resize_audio_ports(&mut outputs, audio_out, self.buffer_size);
            self.audio_outputs.store(Arc::new(outputs));
            changed = true;
        }
        if self.main_audio_outputs.load(Ordering::Acquire) != main_audio_out {
            self.main_audio_outputs
                .store(main_audio_out, Ordering::Release);
            changed = true;
        }
        changed
    }

    pub fn setup_midi_ports(&self) {
        for port in &self.midi_input_ports {
            // Safety: plan single-writer invariant — this task is the sole
            // writer of its own ports this cycle; sources it reads were
            // produced by earlier plan nodes (LOCKLESS.md Phase 3).
            unsafe { port.setup() };
        }
        for port in &self.midi_output_ports {
            // Safety: as above — sole writer of this port this cycle.
            unsafe { port.setup() };
        }
    }

    pub fn audio_inputs_snapshot(&self) -> Arc<Vec<Arc<AudioIO>>> {
        self.audio_inputs.load_full()
    }

    pub fn audio_outputs_snapshot(&self) -> Arc<Vec<Arc<AudioIO>>> {
        self.audio_outputs.load_full()
    }

    pub fn audio_inputs(&self) -> Vec<Arc<AudioIO>> {
        self.audio_inputs.load_full().as_ref().clone()
    }

    pub fn audio_outputs(&self) -> Vec<Arc<AudioIO>> {
        self.audio_outputs.load_full().as_ref().clone()
    }

    pub fn main_audio_input_count(&self) -> usize {
        self.main_audio_inputs.load(Ordering::Acquire)
    }

    pub fn main_audio_output_count(&self) -> usize {
        self.main_audio_outputs.load(Ordering::Acquire)
    }

    pub fn midi_input_count(&self) -> usize {
        self.midi_input_count
    }

    pub fn midi_output_count(&self) -> usize {
        self.midi_output_count
    }

    pub fn midi_input_ports(&self) -> &[Arc<MIDIIO>] {
        &self.midi_input_ports
    }

    pub fn midi_output_ports(&self) -> &[Arc<MIDIIO>] {
        &self.midi_output_ports
    }

    pub fn set_bypassed(&self, bypassed: bool) {
        let previous = self.bypassed.swap(bypassed, Ordering::Relaxed);
        if previous != bypassed {
            self.latency_changed.store(true, Ordering::Release);
        }
    }

    pub fn is_bypassed(&self) -> bool {
        self.bypassed.load(Ordering::Relaxed)
    }

    pub fn latency_samples(&self) -> usize {
        if self.bypassed.load(Ordering::Relaxed) {
            let previous = self.last_latency_samples.swap(0, Ordering::AcqRel);
            if previous != 0 {
                self.latency_changed.store(true, Ordering::Release);
            }
            return 0;
        }
        let latency = self
            .mapping
            .as_ref()
            .map(|mapping| unsafe {
                latency_samples_atomic(mapping.as_ptr()).load(Ordering::Acquire) as usize
            })
            .unwrap_or(0);
        let previous = self.last_latency_samples.swap(latency, Ordering::AcqRel);
        if previous != latency {
            self.latency_changed.store(true, Ordering::Release);
        }
        latency
    }

    pub fn take_latency_changed(&self) -> bool {
        self.latency_changed.swap(false, Ordering::AcqRel)
    }
}
