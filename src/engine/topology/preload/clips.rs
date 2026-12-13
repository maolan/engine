use super::super::*;

impl Engine {
    pub(crate) fn preload_track_clips(
        &self,
    ) -> impl std::future::Future<Output = ()> + Send + 'static {
        let tracks: Vec<_> = self
            .state_snapshot
            .load_full()
            .tracks
            .values()
            .cloned()
            .collect();
        Self::preload_track_handles(tracks)
    }

    pub(super) async fn preload_track_handles(tracks: Vec<crate::state::TrackHandle>) {
        if tracks.is_empty() {
            return;
        }
        let mut handles = Vec::with_capacity(tracks.len());
        for track in tracks {
            handles.push(tokio::task::spawn_blocking(move || {
                track.lock().preload_clips();
            }));
        }
        for handle in handles {
            if let Err(e) = handle.await {
                tracing::warn!("Clip preload task panicked: {e}");
            }
        }
    }
}
