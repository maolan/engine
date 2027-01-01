use super::*;
use crate::history::UndoEntry;
use crate::message::Action;

pub struct History {
    undo_stack: VecDeque<UndoEntry>,
    redo_stack: VecDeque<UndoEntry>,
    max_history: usize,
    save_point: Option<usize>,
}

impl History {
    pub fn new(max_history: usize) -> Self {
        Self {
            undo_stack: VecDeque::new(),
            redo_stack: VecDeque::new(),
            max_history,
            save_point: None,
        }
    }

    pub fn mark_save_point(&mut self) {
        self.save_point = Some(self.undo_stack.len());
    }

    pub fn is_dirty(&self) -> bool {
        match self.save_point {
            Some(point) => self.undo_stack.len() != point,
            None => !self.undo_stack.is_empty(),
        }
    }

    pub fn record(&mut self, entry: UndoEntry) {
        self.undo_stack.push_back(entry);
        self.redo_stack.clear();

        if self.undo_stack.len() > self.max_history {
            self.undo_stack.pop_front();
        }
    }

    pub fn undo(&mut self) -> Option<Vec<Action>> {
        self.undo_stack.pop_back().map(|entry| {
            let inverse = entry.inverse_actions.clone();
            self.redo_stack.push_back(entry);
            inverse
        })
    }

    pub fn redo(&mut self) -> Option<Vec<Action>> {
        self.redo_stack.pop_back().map(|entry| {
            let forward = entry.forward_actions.clone();
            self.undo_stack.push_back(entry);
            forward
        })
    }

    pub fn clear(&mut self) {
        self.undo_stack.clear();
        self.redo_stack.clear();
    }
}

impl Default for History {
    fn default() -> Self {
        Self::new(100)
    }
}
/// Aggregate undo-record predicate across the feature modules (per-variant
/// decisions live next to the handlers they invert; Phase 4).
pub(crate) fn should_record_action(action: &Action) -> bool {
    transport::undo_should_record(action)
        || automation::undo_should_record(action)
        || session::undo_should_record(action)
        || midi::undo_should_record(action)
        || topology::undo_should_record(action)
}

/// Aggregate single inverse constructor across the feature modules.
pub(crate) fn create_inverse_action_for(action: &Action, state: &State) -> Option<Action> {
    automation::undo_inverse(action, state)
        .or_else(|| session::undo_inverse(action, state))
        .or_else(|| midi::undo_inverse(action, state))
        .or_else(|| topology::undo_inverse(action, state))
}

/// Aggregate multi-inverse constructor across the feature modules.
pub(crate) fn create_inverse_actions_for(action: &Action, state: &State) -> Option<Vec<Action>> {
    automation::undo_inverse_actions(action, state)
        .or_else(|| session::undo_inverse_actions(action, state))
        .or_else(|| midi::undo_inverse_actions(action, state))
        .or_else(|| topology::undo_inverse_actions(action, state))
}
/// Reorder a completed history group's inverse actions so track additions
/// undo first, then everything else, and connections last.
pub(crate) fn compress_history_group(group: &mut UndoEntry) {
    let mut add_tracks = Vec::new();
    let mut connections = Vec::new();
    let mut rest = Vec::new();
    for action in std::mem::take(&mut group.inverse_actions) {
        if matches!(action, Action::AddTrack { .. }) {
            add_tracks.push(action);
        } else if matches!(action, Action::Connect { .. }) {
            connections.push(action);
        } else {
            rest.push(action);
        }
    }
    group.inverse_actions = add_tracks;
    group.inverse_actions.extend(rest);
    group.inverse_actions.extend(connections);
}

impl Engine {
    fn finish_history_group(&mut self) {
        if let Some(mut group) = self.history_group.take()
            && !group.forward_actions.is_empty()
            && !group.inverse_actions.is_empty()
        {
            compress_history_group(&mut group);
            self.history.record(group);
        }
    }

    #[cfg(feature = "plugins")]
    pub(crate) fn begin_clap_parameter_gesture(
        &mut self,
        track_name: &str,
        instance_id: usize,
        param_id: u32,
    ) {
        let was_empty = self.clap_parameter_gestures.is_empty();
        self.clap_parameter_gestures
            .insert((track_name.to_string(), instance_id, param_id));
        if was_empty {
            self.clap_parameter_gesture_owns_history_group = self.history_group.is_none();
            if self.clap_parameter_gesture_owns_history_group {
                self.history_group = Some(UndoEntry {
                    forward_actions: vec![],
                    inverse_actions: vec![],
                });
            }
        }
    }

    #[cfg(feature = "plugins")]
    pub(crate) fn end_clap_parameter_gesture(
        &mut self,
        track_name: &str,
        instance_id: usize,
        param_id: u32,
    ) {
        self.clap_parameter_gestures
            .remove(&(track_name.to_string(), instance_id, param_id));
        if self.clap_parameter_gestures.is_empty() && self.clap_parameter_gesture_owns_history_group
        {
            self.clap_parameter_gesture_owns_history_group = false;
            self.finish_history_group();
        }
    }

    /// History and session-restore request arms.
    pub(crate) async fn handle_history_request(&mut self, a: Action) -> bool {
        match a {
            Action::BeginHistoryGroup => {
                if self.history_group.is_none() {
                    self.history_group = Some(UndoEntry {
                        forward_actions: vec![],
                        inverse_actions: vec![],
                    });
                }
            }
            Action::EndHistoryGroup => self.finish_history_group(),
            Action::MarkHistorySavePoint => {
                self.history.mark_save_point();
                self.notify_event(Event::HistoryState {
                    dirty: self.history.is_dirty(),
                })
                .await;
            }
            Action::ClearHistory => {
                self.history.clear();
                self.history.mark_save_point();
            }
            Action::BeginSessionRestore => {
                self.history_suspended = true;
                self.history.clear();
            }
            Action::EndSessionRestore => {
                self.history.clear();
                self.history_suspended = false;
                self.preload_track_clips().await;
                self.publish_state_snapshot();
                if let Err(error) = self.plan_builder.rebuild().await {
                    self.notify_clients(Err(error)).await;
                }
                if !self.transport.playing && self.state.lock().iodelay.is_some() {
                    self.handle_pause(Action::Pause).await;
                }
            }
            Action::Undo | Action::Redo | Action::ApplyGroupedActions(_) => {}
            _ => {}
        }
        false
    }
}

#[cfg(test)]
mod tests;
#[cfg(test)]
mod undo_consistency;
