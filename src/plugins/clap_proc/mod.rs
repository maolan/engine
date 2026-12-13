mod construction;
mod host;
mod parameters;
mod ports;
mod process;
mod state;
mod types;

pub use types::{ClapProcessor, SharedClapProcessor};
#[cfg(test)]
mod tests;

use types::{
    REQUEST_CLAP_AUDIO_PORTS, latency_samples_atomic, response_counter,
    wait_for_host_request_complete,
};

use host::split_plugin_spec;
