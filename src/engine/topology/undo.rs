use super::*;

impl Engine {
    pub(super) fn undo_remove_track_extras(&self, track_name: &str, out: &mut Vec<Action>) {
        for route in self
            .hw_midi
            .midi_hw_in_routes
            .iter()
            .filter(|route| route.to_track == track_name)
        {
            out.push(Action::Connect {
                from_track: format!("midi:hw:in:{}", route.device),
                from_port: 0,
                to_track: route.to_track.clone(),
                to_port: route.to_port,
                kind: Kind::MIDI,
            });
        }
        for route in self
            .hw_midi
            .midi_hw_out_routes
            .iter()
            .filter(|route| route.from_track == track_name)
        {
            out.push(Action::Connect {
                from_track: route.from_track.clone(),
                from_port: route.from_port,
                to_track: format!("midi:hw:out:{}", route.device),
                to_port: 0,
                kind: Kind::MIDI,
            });
        }
    }
}
