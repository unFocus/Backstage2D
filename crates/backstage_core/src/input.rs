//! Input as `step` sees it: one [`InputFrame`] per logic tick. Serializable,
//! so a recorded replay is a list of frames. See ADR 0008's "The fixed tick
//! and input (M6)" note.

use serde::{Deserialize, Serialize};

/// What the player is doing during one tick.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct InputFrame {}
