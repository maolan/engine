use super::*;

struct MidiInputDevice {
    pub(super) device: String,
    pub(super) connection: MidiInputConnection,
}

struct MidiOutputDevice {
    pub(super) device: String,
    pub(super) connection: MidiOutputConnection,
}

#[derive(Default)]
pub struct MidiHub {
    inputs: Vec<MidiInputDevice>,
    outputs: Vec<MidiOutputDevice>,
    pub(super) input_events: Arc<Mutex<Vec<HwMidiEvent>>>,
}

impl MidiHub {
    pub fn open_input(&mut self, device: &str) -> Result<(), String> {
        if self.inputs.iter().any(|d| d.device == device) {
            return Ok(());
        }

        let index = parse_prefixed_index(device, MIDI_IN_PREFIX)?;
        let midi_in = MidiInput::new("maolan-midi-in")
            .map_err(|e| format!("Failed to initialize MIDI input: {e}"))?;
        let ports = midi_in.ports();
        let port = ports
            .get(index)
            .ok_or_else(|| format!("MIDI input device index out of range: {index}"))?;

        let event_device = device.to_string();
        let queue = self.input_events.clone();
        let connection = midi_in
            .connect(port, "maolan-midi-input", move |data: &[u8]| {
                if data.is_empty() {
                    return;
                }
                if let Ok(mut events) = queue.lock() {
                    events.push(HwMidiEvent {
                        device: event_device.clone(),
                        event: MidiEvent::from_slice(0, data),
                    });
                }
            })
            .map_err(|e| format!("Failed to open MIDI input '{device}': {e}"))?;

        self.inputs.push(MidiInputDevice {
            device: device.to_string(),
            connection,
        });
        Ok(())
    }

    pub fn open_output(&mut self, device: &str) -> Result<(), String> {
        if self.outputs.iter().any(|d| d.device == device) {
            return Ok(());
        }

        let index = parse_prefixed_index(device, MIDI_OUT_PREFIX)?;
        let midi_out = MidiOutput::new("maolan-midi-out")
            .map_err(|e| format!("Failed to initialize MIDI output: {e}"))?;
        let ports = midi_out.ports();
        let port = ports
            .get(index)
            .ok_or_else(|| format!("MIDI output device index out of range: {index}"))?;
        let connection = midi_out
            .connect(port, "maolan-midi-output")
            .map_err(|e| format!("Failed to open MIDI output '{device}': {e}"))?;

        self.outputs.push(MidiOutputDevice {
            device: device.to_string(),
            connection,
        });
        Ok(())
    }

    pub fn read_events_into(&mut self, out: &mut Vec<HwMidiEvent>) {
        out.clear();
        let Ok(mut queue) = self.input_events.lock() else {
            return;
        };
        out.extend(queue.drain(..));
    }

    pub fn write_events(&mut self, events: &[HwMidiEvent]) {
        if events.is_empty() {
            return;
        }
        for output in &mut self.outputs {
            for event in events {
                if event.device != output.device || event.event.data.is_empty() {
                    continue;
                }
                if let Err(err) = output.connection.send(&event.event.data) {
                    error!("MIDI write error on {}: {}", output.device, err);
                    break;
                }
            }
        }
    }

    pub fn write_events_blocking(&mut self, events: &[HwMidiEvent], _timeout: Duration) {
        self.write_events(events);
    }

    pub fn close_all(&mut self) {
        while let Some(input) = self.inputs.pop() {
            crate::report_error(
                input.connection.close(),
                "Failed to close WASAPI MIDI input",
            );
        }
        while let Some(output) = self.outputs.pop() {
            crate::report_error(
                output.connection.close(),
                "Failed to close WASAPI MIDI output",
            );
        }
    }

    pub fn output_devices(&self) -> Vec<String> {
        self.outputs
            .iter()
            .map(|output| output.device.clone())
            .collect()
    }
}

impl Drop for HwDriver {
    fn drop(&mut self) {
        self.close_fds();
    }
}

impl Drop for MidiHub {
    fn drop(&mut self) {
        while let Some(input) = self.inputs.pop() {
            crate::report_error(
                input.connection.close(),
                "Failed to close WASAPI MIDI input",
            );
        }
        while let Some(output) = self.outputs.pop() {
            crate::report_error(
                output.connection.close(),
                "Failed to close WASAPI MIDI output",
            );
        }
    }
}

pub(super) fn parse_prefixed_index(device: &str, prefix: &str) -> Result<usize, String> {
    let rest = device
        .strip_prefix(prefix)
        .ok_or_else(|| format!("Unsupported MIDI device id '{device}'"))?;
    let index_str = rest.split(':').next().unwrap_or("");
    index_str
        .parse::<usize>()
        .map_err(|_| format!("Invalid MIDI device id '{device}'"))
}
