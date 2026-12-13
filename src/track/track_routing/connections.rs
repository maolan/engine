use super::*;

impl TrackData {
    pub fn connect_audio_connectable(
        &mut self,
        from: ConnectableRef,
        from_port: usize,
        to: ConnectableRef,
        to_port: usize,
    ) -> Result<(), String> {
        let source = self.connectable_audio_source(&from, from_port, &to)?;
        let target = self.connectable_audio_input(&to, to_port)?;
        if from == to && from_port == to_port {
            return Err("Cannot connect an audio port to itself".to_string());
        }
        if matches!(from, ConnectableRef::TrackInput) && matches!(to, ConnectableRef::TrackOutput) {
            AudioIO::connect_directed(&source, &target);
        } else {
            AudioIO::connect(&source, &target);
        }
        self.invalidate_audio_route_cache();
        Ok(())
    }

    pub fn disconnect_audio_connectable(
        &mut self,
        from: ConnectableRef,
        from_port: usize,
        to: ConnectableRef,
        to_port: usize,
    ) -> Result<(), String> {
        let source = self.disconnectable_audio_source(&from, from_port)?;
        let target = self.connectable_audio_input(&to, to_port)?;
        AudioIO::disconnect(&source, &target)?;
        self.invalidate_audio_route_cache();
        Ok(())
    }

    pub fn connect_midi_connectable(
        &mut self,
        from: ConnectableRef,
        from_port: usize,
        to: ConnectableRef,
        to_port: usize,
    ) -> Result<(), String> {
        let source = self.connectable_midi_source(&from, from_port, &to)?;
        let target = self.connectable_midi_input(&to, to_port)?;
        if from == to && from_port == to_port {
            return Err("Cannot connect a MIDI port to itself".to_string());
        }
        MIDIIO::connect(&source, &target);
        self.invalidate_midi_route_cache();
        Ok(())
    }

    pub fn disconnect_midi_connectable(
        &mut self,
        from: ConnectableRef,
        from_port: usize,
        to: ConnectableRef,
        to_port: usize,
    ) -> Result<(), String> {
        let source = self.disconnectable_midi_source(&from, from_port)?;
        let target = self.connectable_midi_input(&to, to_port)?;
        MIDIIO::disconnect(&source, &target)?;
        self.invalidate_midi_route_cache();
        Ok(())
    }
}
