use super::super::*;

pub(super) fn append_audio_clip_fade_restores(
    actions: &mut Vec<Action>,
    track_name: &str,
    clips: &[Arc<crate::audio::clip::AudioClip>],
) {
    actions.extend(
        clips
            .iter()
            .enumerate()
            .map(|(clip_index, clip)| Action::SetClipFade {
                track_name: track_name.to_string(),
                clip_index,
                kind: Kind::Audio,
                fade_enabled: clip.fade_enabled,
                fade_in_samples: clip.fade_in_samples,
                fade_out_samples: clip.fade_out_samples,
            }),
    );
}
