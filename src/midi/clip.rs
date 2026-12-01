#[derive(Default, Clone, Debug)]
pub struct MIDIClip {
    pub id: String,
    pub name: String,
    pub start: usize,
    pub end: usize,
    pub offset: usize,
    pub input_channel: usize,
    pub muted: bool,
    pub reversed: bool,
    pub groove: Option<crate::groove::GrooveSettings>,
    pub grouped_clips: Vec<MIDIClip>,
}

impl MIDIClip {
    pub fn new(name: String, start: usize, end: usize) -> Self {
        Self {
            id: String::new(),
            name,
            start,
            end,
            offset: 0,
            input_channel: 0,
            muted: false,
            reversed: false,
            groove: None,
            grouped_clips: Vec::new(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::MIDIClip;

    #[test]
    fn new_midi_clip_uses_expected_defaults() {
        let clip = MIDIClip::new("clip.mid".to_string(), 8, 64);

        assert_eq!(clip.name, "clip.mid");
        assert_eq!(clip.start, 8);
        assert_eq!(clip.end, 64);
        assert_eq!(clip.offset, 0);
        assert_eq!(clip.input_channel, 0);
        assert!(!clip.muted);
        assert!(!clip.reversed);
        assert!(clip.grouped_clips.is_empty());
    }
}
