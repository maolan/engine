mod audio;
#[cfg(feature = "audio")]
pub mod audio_codec;
mod clip_list;
pub mod preferences;
pub mod wav_stream;
#[cfg(target_os = "linux")]
pub mod audio_devices {
    pub use crate::hw::alsa::{
        AlsaDirection, AudioDeviceDescriptor, discover_alsa_audio_devices, probe_alsa_period_range,
    };
}
#[cfg(target_os = "macos")]
pub mod audio_devices {
    pub use crate::hw::coreaudio::{
        AudioDeviceDescriptor, default_input_device_id, default_output_device_id,
        discover_coreaudio_audio_devices,
    };
}
#[cfg(target_os = "freebsd")]
pub mod audio_devices {
    pub use crate::hw::freebsd::{AudioDeviceDescriptor, discover_freebsd_audio_devices};
}
#[cfg(target_os = "windows")]
pub mod audio_devices {
    pub use crate::hw::asio::{AsioDeviceDescriptor, discover_asio_audio_devices};
    pub use crate::hw::windows::effective_period_frames;
}
pub mod client;
pub mod connectable;
mod cycle_trace;
mod engine;
pub use engine::Engine;
pub mod groove;
pub mod history;
mod hw;
pub mod iodelay;
pub mod kind;
pub mod message;
pub mod meter;
pub mod midi;
pub mod modulator;
mod osc;
mod pitch_shift;
pub mod plan;
#[cfg(feature = "plugins")]
pub mod plugins;
mod routing;
pub mod simd;
pub mod state;
#[cfg(target_os = "freebsd")]
mod timeutil;
mod track;
pub mod triple_buffer;
pub mod workers;
pub use iodelay::{iodelay_node, mtdm};
pub use plan::{executor, render_plan};
pub(crate) use plan::{inline_render, offline_render, parallel_render, plan_builder};
pub use workers::worker;

#[cfg(all(target_os = "macos", feature = "plugins"))]
pub use plugins::au_proc;
#[cfg(feature = "plugins")]
pub use plugins::clap_proc;
#[cfg(all(unix, feature = "plugins"))]
pub use plugins::lv2_proc;
#[cfg(feature = "plugins")]
pub use plugins::vst3_proc;

#[cfg(feature = "plugins")]
pub mod clap {
    pub use crate::plugins::types::is_supported_clap_binary;
    pub use crate::plugins::types::{
        ClapMidiOutputEvent, ClapParameterInfo, ClapPluginInfo, ClapPluginState,
    };
}
#[cfg(feature = "plugins")]
pub mod vst3 {
    pub use crate::plugins::types::{Vst3PluginInfo, Vst3PluginState};
    pub mod interfaces {
        pub use crate::plugins::types::Vst3GuiInfo;
    }
    pub mod port {
        pub use crate::plugins::types::ParameterInfo;
    }
    pub mod state {
        pub use crate::plugins::types::Vst3PluginState;
    }
}
#[cfg(all(unix, feature = "plugins"))]
pub mod lv2 {
    pub use crate::plugins::types::Lv2PluginInfo;
}
#[cfg(all(target_os = "macos", feature = "plugins"))]
pub mod au {
    pub use crate::plugins::types::{AuParamInfo, AuPluginInfo, AuPluginState};
}

use tokio::sync::mpsc::{Sender, channel};
use tokio::task::JoinHandle;

pub(crate) fn report_error<T, E: std::fmt::Debug>(result: Result<T, E>, context: &str) {
    if let Err(error) = result {
        tracing::warn!("{context}: {error:?}");
    }
}

pub fn report_status(status: i32, context: &str) {
    if status != 0 {
        tracing::warn!("{context}: status {status}");
    }
}

#[cfg(target_os = "windows")]
pub fn report_winmm_status(status: u32, context: &str) {
    if status != 0 {
        tracing::warn!("{context}: MMRESULT {status}");
    }
}

pub fn enable_flush_denormals_to_zero() {
    #[cfg(all(any(target_arch = "x86_64", target_arch = "x86"), not(miri)))]
    unsafe {
        let mut mxcsr: u32 = 0;
        std::arch::asm!("stmxcsr [{}]", in(reg) &mut mxcsr);
        mxcsr |= 0x8040;
        std::arch::asm!("ldmxcsr [{}]", in(reg) &mxcsr);
    }

    #[cfg(all(target_arch = "aarch64", not(miri)))]
    unsafe {
        let mut fpcr: u64;
        std::arch::asm!("mrs {0}, fpcr", out(reg) fpcr);
        fpcr |= 1 << 24;
        std::arch::asm!("msr fpcr, {0}", in(reg) fpcr);
    }
}

/// RAII guard that restores the previous Windows timer resolution on drop.
#[cfg(target_os = "windows")]
pub struct WindowsTimerResolutionGuard;

#[cfg(target_os = "windows")]
impl Drop for WindowsTimerResolutionGuard {
    fn drop(&mut self) {
        #[cfg(not(miri))]
        {
            #[link(name = "winmm")]
            unsafe extern "system" {
                fn timeEndPeriod(period: u32) -> u32;
            }
            unsafe {
                timeEndPeriod(1);
            }
        }
    }
}

/// Request a 1 ms Windows timer resolution so that tokio's 1 ms poll interval
/// (and other waits) actually fire near 1 ms instead of being rounded up to
/// the default ~15.6 ms quantum. Without this, the engine's dependent node
/// chain is processed too slowly on Windows and WASAPI output underruns.
#[cfg(target_os = "windows")]
pub fn enable_windows_high_resolution_timer() -> Option<WindowsTimerResolutionGuard> {
    #[cfg(miri)]
    return None;

    #[cfg(not(miri))]
    {
        #[link(name = "winmm")]
        unsafe extern "system" {
            fn timeBeginPeriod(period: u32) -> u32;
        }
        unsafe {
            if timeBeginPeriod(1) == 0 {
                tracing::info!("Windows timer resolution set to 1 ms");
                Some(WindowsTimerResolutionGuard)
            } else {
                tracing::warn!("Failed to set Windows timer resolution to 1 ms");
                None
            }
        }
    }
}

pub type EngineInit = (
    Sender<message::Message>,
    JoinHandle<()>,
    triple_buffer::TripleBufferConsumer<meter::MeterSnapshot>,
    triple_buffer::TripleBufferConsumer<meter::TransportSnapshot>,
    triple_buffer::TripleBufferConsumer<meter::SessionRuntimeSnapshot>,
);

pub fn init() -> EngineInit {
    let command_queue_capacity = num_cpus::get().saturating_mul(4).max(128);
    let (tx, rx) = channel::<message::Message>(command_queue_capacity);
    let (meter_producer, meter_consumer) =
        triple_buffer::triple_buffer(meter::MeterSnapshot::default());
    let (transport_producer, transport_consumer) =
        triple_buffer::triple_buffer(meter::TransportSnapshot::default());
    let (session_runtime_producer, session_runtime_consumer) =
        triple_buffer::triple_buffer(meter::SessionRuntimeSnapshot::default());
    let mut engine = engine::Engine::new_with_snapshots(
        rx,
        tx.clone(),
        meter_producer,
        transport_producer,
        session_runtime_producer,
    );
    let handle = tokio::spawn(async move {
        engine.init().await;
        engine.work().await;
    });
    (
        tx.clone(),
        handle,
        meter_consumer,
        transport_consumer,
        session_runtime_consumer,
    )
}
