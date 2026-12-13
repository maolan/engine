use super::*;
use crate::{
    message::{
        Message, OfflineAutomationLane, OfflineAutomationTarget, OfflineBounceWork,
        OfflineStemsBounceWork,
    },
    midi::io::MidiEvent,
};

impl Worker {
    pub(super) fn apply_freeze_automation_at_sample(
        track: &mut crate::track::TrackData,
        sample: usize,
        lanes: &[OfflineAutomationLane],
    ) {
        for lane in lanes {
            if matches!(
                lane.target,
                OfflineAutomationTarget::Volume | OfflineAutomationTarget::Balance
            ) {
                continue;
            }
            let Some(value) = lane.value_at(sample) else {
                continue;
            };
            match lane.target {
                OfflineAutomationTarget::Volume | OfflineAutomationTarget::Balance => {}
                OfflineAutomationTarget::MidiCc { channel, cc } => {
                    let cc_value = (value * 127.0).round() as u8;
                    track.rt.pending_automation_midi_events.push(MidiEvent::new(
                        0,
                        vec![0xB0 | channel.min(15), cc.min(127), cc_value],
                    ));
                }
                #[cfg(all(unix, feature = "plugins"))]
                OfflineAutomationTarget::Lv2Parameter {
                    instance_id,
                    index,
                    min,
                    max,
                } => {
                    let lo = min.min(max);
                    let hi = max.max(min);
                    let param_value = (lo + value * (hi - lo)).clamp(lo, hi);
                    if let Err(e) =
                        track.set_lv2_control_value(instance_id, index as usize, param_value as f64)
                    {
                        tracing::warn!("Offline LV2 automation failed: {e}");
                    }
                }
                #[cfg(feature = "plugins")]
                OfflineAutomationTarget::Vst3Parameter {
                    instance_id,
                    param_id,
                } => {
                    if let Err(e) =
                        track.set_vst3_parameter(instance_id, param_id, value.clamp(0.0, 1.0))
                    {
                        tracing::warn!("Offline VST3 automation failed: {e}");
                    }
                }
                #[cfg(all(target_os = "macos", feature = "plugins"))]
                OfflineAutomationTarget::AuParameter {
                    instance_id,
                    param_index,
                } => {
                    if let Err(e) =
                        track.set_au_parameter(instance_id, param_index, value.clamp(0.0, 1.0))
                    {
                        tracing::warn!("Offline Audio Unit automation failed: {e}");
                    }
                }
                #[cfg(feature = "plugins")]
                OfflineAutomationTarget::ClapParameter {
                    instance_id,
                    param_id,
                    min,
                    max,
                } => {
                    let lo = min.min(max);
                    let hi = max.max(min);
                    let param_value = (lo + value as f64 * (hi - lo)).clamp(lo, hi);
                    if let Err(e) =
                        track.set_clap_parameter_at(instance_id, param_id, param_value, 0)
                    {
                        tracing::warn!("Offline CLAP automation failed: {e}");
                    }
                }
                OfflineAutomationTarget::MixOsc { .. } => {
                    // MixOSC values are sent to external hardware in real time,
                    // not rendered into frozen audio.
                }
            }
        }
    }

    pub(super) fn prepare_track_for_freeze_render(
        track: &mut crate::track::TrackData,
    ) -> (f32, f32) {
        let original_level = track.level();
        let original_balance = track.balance();
        track.set_level(0.0);
        track.set_balance(0.0);
        (original_level, original_balance)
    }

    pub(super) fn restore_track_after_freeze_render(
        track: &mut crate::track::TrackData,
        original_level: f32,
        original_balance: f32,
    ) {
        track.set_level(original_level);
        track.set_balance(original_balance);
    }

    /// Run an offline bounce, then return the worker to the pool. `Ready` is
    /// sent only after the render has returned, so everything it held (the
    /// tracks' random-access clip reads in particular) is released before the
    /// engine can start a queued render on another worker.
    pub(super) async fn process_offline_bounce(&self, job: OfflineBounceWork) {
        self.render_offline_bounce(job).await;
        self.return_to_pool().await;
    }

    /// Like `process_offline_bounce`, for a stems render.
    pub(super) async fn process_offline_stems_bounce(&self, job: OfflineStemsBounceWork) {
        self.render_offline_stems_bounce(job).await;
        self.return_to_pool().await;
    }

    pub(super) async fn return_to_pool(&self) {
        crate::report_error(
            self.tx.send(Message::Ready(self.id)).await,
            "Failed to return offline bounce worker",
        );
    }
}
