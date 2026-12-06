use std::sync::Arc;

/// Editing addresses clips by insertion index. Playback walks the same
/// snapshot in timeline order so adjacent clips hand off in sample order.
#[derive(Debug)]
pub(crate) struct ClipList<T> {
    pub indexed: Arc<Vec<Arc<T>>>,
    pub playback: Arc<Vec<Arc<T>>>,
}

impl<T> ClipList<T> {
    pub fn new(indexed: Arc<Vec<Arc<T>>>, start: impl Fn(&Arc<T>) -> usize) -> Self {
        let mut playback = Arc::clone(&indexed);
        if !indexed.is_sorted_by_key(&start) {
            Arc::make_mut(&mut playback).sort_by_key(start);
        }
        Self { indexed, playback }
    }
}
