use super::*;

impl TrackData {
    pub fn set_session_base_dir(&mut self, base_dir: Option<PathBuf>) {
        if self.session_base_dir != base_dir {
            tracing::warn!(
                "Clearing clip caches for track '{}' because session base dir changed from {:?} to {:?}",
                self.name,
                self.session_base_dir,
                base_dir
            );
            self.session_base_dir = base_dir;

            self.rt.audio_clip_cache.clear();
            self.rt.midi_clip_cache.clear();
        }
    }

    pub fn frozen(&self) -> bool {
        self.frozen.load(Ordering::Relaxed)
    }

    pub fn set_frozen(&self, frozen: bool) {
        self.frozen.store(frozen, Ordering::Relaxed);
    }

    pub fn folder_open(&self) -> bool {
        self.folder_open.load(Ordering::Relaxed)
    }

    pub fn automation_mode(&self) -> crate::message::TrackAutomationMode {
        crate::message::TrackAutomationMode::from_u8(self.automation_mode.load(Ordering::Relaxed))
    }

    pub fn set_automation_mode(&self, mode: crate::message::TrackAutomationMode) {
        self.automation_mode.store(mode.as_u8(), Ordering::Relaxed);
    }

    pub fn process_block_size(&self) -> usize {
        self.process_block_size.load(Ordering::Relaxed)
    }
}
