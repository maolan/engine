use crate::history::create_inverse_action;
use crate::message::{ClipMoveFrom, ClipMoveTo};
use std::collections::HashSet;

// ---------- Undo/history support (colocated in Phase 4; formerly the crate::history matches) ----------

/// Whether `action` is an undoable command owned by this feature
/// (colocated from `crate::history::should_record` in Phase 4).
mod clips;
mod fade_restores;
mod inverse;
mod inverse_actions;
mod record;

use fade_restores::*;
pub(crate) use inverse::undo_inverse;
pub(crate) use inverse_actions::undo_inverse_actions;
pub(crate) use record::undo_should_record;
