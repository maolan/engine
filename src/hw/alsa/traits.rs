use super::*;

impl crate::hw::traits::HwWorkerDriver for HwDriver {
    fn xrun_count(&self) -> Option<u64> {
        Some(self.xrun_count)
    }
    fn cycle_samples(&self) -> usize {
        self.cycle_samples()
    }

    fn sample_rate(&self) -> i32 {
        self.sample_rate()
    }

    fn close_fds(&mut self) {
        self.close_fds()
    }

    fn set_playing(&mut self, playing: bool) {
        self.set_playing(playing)
    }

    fn set_output_gain_balance(&mut self, gain: f32, balance: f32) {
        self.set_output_gain_balance(gain, balance)
    }

    fn request_stop(&mut self) {
        self.stop_requested.store(true, Ordering::Release);
        crate::report_error(
            self.capture.drop(),
            "Failed to drop ALSA capture device during shutdown",
        );
        crate::report_error(
            self.playback.drop(),
            "Failed to drop ALSA playback device during shutdown",
        );
    }

    fn stop_signaller(&self) -> Option<std::sync::Arc<std::sync::atomic::AtomicBool>> {
        Some(self.stop_requested.clone())
    }

    fn run_cycle_for_worker(&mut self) -> Result<(), String> {
        self.channel().run_cycle().map_err(|e| e.to_string())
    }

    fn run_assist_step_for_worker(&mut self) -> Result<bool, String> {
        self.channel().run_assist_step().map_err(|e| e.to_string())
    }
}

crate::impl_hw_device_for_driver!(HwDriver);
crate::impl_hw_midi_hub_traits!(MidiHub);
