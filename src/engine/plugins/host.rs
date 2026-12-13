use super::*;

impl Engine {
    pub(crate) fn spawn_plugin_host_stderr_reader(
        &self,
        stderr: std::process::ChildStderr,
        source: String,
    ) {
        let tx = self.tx.clone();
        std::thread::spawn(move || {
            use std::io::{BufRead, BufReader};
            let reader = BufReader::new(stderr);
            for line in reader.lines() {
                if let Ok(line) = line
                    && !line.is_empty()
                {
                    crate::report_error(
                        tx.blocking_send(Message::Request(Action::Log {
                            source: source.clone(),
                            message: line,
                        })),
                        "Failed to forward plugin log message",
                    );
                }
            }
        });
    }

    pub(crate) async fn publish_clap_state_dirty(&mut self) {
        if !self.dispatch.offline_bounce_jobs.is_empty() {
            return;
        }
        let tracks: Vec<(String, crate::state::TrackHandle)> = self
            .state_snapshot
            .load_full()
            .tracks
            .iter()
            .map(|(name, track)| (name.clone(), track.clone()))
            .collect();
        for (track_name, track) in &tracks {
            let dirty = track.lock().take_dirty_clap_instances();
            for instance_id in dirty {
                self.notify_event(Event::TrackClapStateDirty {
                    track_name: track_name.clone(),
                    instance_id,
                })
                .await;
            }
        }
    }
}
