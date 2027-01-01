use super::*;

impl Engine {
    pub(crate) async fn poll_stopped_plugin_parameter_echoes(&mut self) {
        if self.transport.playing
            || self.transport.transport_running
            || !self.dispatch.offline_bounce_jobs.is_empty()
        {
            return;
        }

        let state = self.state_snapshot.load_full();
        let mut updates = Vec::new();
        for track in state.tracks.values() {
            updates.extend(track.lock().drain_plugin_parameter_echoes());
        }
        drop(state);

        for action in updates {
            self.handle_parameter_echo(action).await;
        }
    }
}
