use super::*;

impl TrackData {
    pub(crate) fn internal_audio_sources(&self) -> Vec<Arc<AudioIO>> {
        // Folder tracks aggregate their children; their own inputs must not feed their outputs.
        let mut sources = if self.is_folder {
            Vec::new()
        } else {
            self.audio.ins.clone()
        };
        if let Some(src) = self.metronome_source.load_full() {
            sources.push(src);
        }
        #[cfg(all(unix, feature = "plugins"))]
        for instance in &self.lv2_plugins {
            sources.extend(instance.processor.audio_outputs().iter().cloned());
        }
        #[cfg(feature = "plugins")]
        for instance in &self.vst3_plugins {
            sources.extend(instance.processor.audio_outputs().iter().cloned());
        }
        #[cfg(feature = "plugins")]
        for instance in &self.clap_plugins {
            sources.extend(instance.processor.audio_outputs().iter().cloned());
        }
        for child in &self.child_tracks {
            let child = child.lock();
            sources.extend(child.audio.outs.iter().cloned());
        }
        sources
    }

    pub(crate) fn is_track_input_source(&self, source: &Arc<AudioIO>) -> bool {
        self.audio
            .ins
            .iter()
            .any(|input| Arc::ptr_eq(input, source))
    }

    pub(crate) fn disconnect_all(port: &Arc<AudioIO>) {
        let connections = port.connections();
        for other in connections.iter() {
            crate::report_error(
                AudioIO::disconnect(other, port),
                "Failed to disconnect audio port",
            );
        }
    }
}
